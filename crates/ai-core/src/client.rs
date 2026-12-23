//! One turn: sign in, send, stream the answer, retry when it may help.
//!
//! Retries (at most [`MAX_RETRIES`]) for 408, 409, 429, 500, 502, 503, 504
//! and 529 and for a dropped connection or an "overloaded" error inside the
//! stream — but only before anything was shown (text already on the screen
//! is not taken back). The wait is the provider's `Retry-After` when it
//! gives one (at most a minute), else 1, 2, 4, 8 s; Stop ends it at once.

use crate::chat::{ChatRequest, Event, Turn};
use crate::http::{HttpError, Transport};
use crate::providers::{self, Provider};
use crate::secrets::{self, Helpers, SecretStore};
use crate::sse;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Most retries of one turn.
pub const MAX_RETRIES: u32 = 4;

/// Why a turn failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnError {
    /// No key or token.
    SignIn(String),
    /// No connection.
    Network(String),
    /// The provider refused (status and its words).
    Status {
        /// The HTTP status.
        code: u16,
        /// What the provider said.
        message: String,
    },
    /// The stream broke.
    Stream(String),
    /// Stopped by the user.
    Cancelled,
}

impl std::fmt::Display for TurnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SignIn(m) | Self::Network(m) | Self::Stream(m) => f.write_str(m),
            Self::Status { code, message } => write!(f, "{message} (HTTP {code})"),
            Self::Cancelled => f.write_str("stopped"),
        }
    }
}

/// Statuses worth another try.
#[must_use]
pub fn retryable(code: u16) -> bool {
    matches!(code, 408 | 409 | 429 | 500 | 502 | 503 | 504 | 529)
}

/// The wait a `Retry-After` header asks for (seconds; a date is ignored).
#[must_use]
pub fn retry_after(value: Option<&str>) -> Option<Duration> {
    let s = value?.trim().parse::<f64>().ok()?;
    (s.is_finite() && s >= 0.0).then(|| Duration::from_secs_f64(s.min(60.0)))
}

/// The wait an answer asks for: OpenAI's `Retry-After-Ms` first, then
/// `Retry-After`.
fn wait_asked(head: &crate::http::HttpHead) -> Option<Duration> {
    head.header("retry-after-ms")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map(|ms| Duration::from_secs_f64((ms / 1000.0).min(60.0)))
        .or_else(|| retry_after(head.header("retry-after")))
}

/// A 429 that is about money, not speed (billing, spend or usage limits,
/// exhausted credit): trying again will not help.
fn quota(body: &[u8]) -> bool {
    let t = String::from_utf8_lossy(body).to_ascii_lowercase();
    [
        "insufficient_quota",
        "spend_limit",
        "credit_balance",
        "usage_limit_exceeded",
        "billing",
        "quota_exceeded",
    ]
    .iter()
    .any(|k| t.contains(k))
}

/// Wait, stopping early when cancelled. `false` when cancelled.
fn wait(d: Duration, cancel: &AtomicBool) -> bool {
    let step = Duration::from_millis(50);
    let mut left = d;
    while left > Duration::ZERO {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let s = left.min(step);
        std::thread::sleep(s);
        left = left.saturating_sub(s);
    }
    !cancel.load(Ordering::Relaxed)
}

/// What a turn needs.
pub struct Client<'a> {
    /// HTTP.
    pub transport: &'a dyn Transport,
    /// Keys.
    pub secrets: &'a dyn SecretStore,
    /// Token commands.
    pub helpers: &'a Helpers,
}

impl Client<'_> {
    /// Run one turn: events as they arrive, then the turn.
    ///
    /// # Errors
    /// See [`TurnError`].
    pub fn turn(
        &self,
        p: &Provider,
        req: &ChatRequest<'_>,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Turn, TurnError> {
        let mut attempt = 0;
        loop {
            let auth =
                secrets::headers(p, self.secrets, self.helpers).map_err(TurnError::SignIn)?;
            let mut http = providers::request(p, req);
            for (k, v) in auth {
                http = http.header(&k, &v);
            }
            let mut decoder = providers::decoder(p);
            let mut parser = sse::Parser::new();
            let mut raw: Vec<u8> = Vec::new();
            let mut shown = false;
            let mut stream_err: Option<providers::WireError> = None;
            let mut out = Vec::new();
            let result = {
                let mut sink = |chunk: &[u8]| -> bool {
                    if raw.len() < 1 << 20 {
                        raw.extend_from_slice(chunk);
                    }
                    for ev in parser.feed(chunk) {
                        out.clear();
                        if let Err(e) = decoder.on_event(&ev, &mut out) {
                            stream_err = Some(e);
                            return false;
                        }
                        for e in out.drain(..) {
                            if !matches!(e, Event::Notice(_)) {
                                shown = true;
                            }
                            on_event(e);
                        }
                    }
                    true
                };
                self.transport.send(&http, &mut sink, cancel)
            };
            if cancel.load(Ordering::Relaxed) {
                return Err(TurnError::Cancelled);
            }
            let can_retry = !shown && attempt < MAX_RETRIES;
            let backoff = Duration::from_secs(1 << attempt.min(5));
            match result {
                Err(HttpError::Cancelled) => {
                    if let Some(e) = stream_err {
                        if e.retryable && can_retry {
                            on_event(Event::Notice(format!("{}; trying again", e.message)));
                            attempt += 1;
                            if !wait(backoff, cancel) {
                                return Err(TurnError::Cancelled);
                            }
                            continue;
                        }
                        return Err(TurnError::Stream(e.message));
                    }
                    return Err(TurnError::Cancelled);
                }
                Err(HttpError::Io(e)) => {
                    if can_retry {
                        on_event(Event::Notice(format!("{e}; trying again")));
                        attempt += 1;
                        if !wait(backoff, cancel) {
                            return Err(TurnError::Cancelled);
                        }
                        continue;
                    }
                    return Err(TurnError::Network(e));
                }
                Err(e) => return Err(TurnError::Network(e.to_string())),
                Ok(head) if head.status == 200 => {
                    if let Some(ev) = parser.finish() {
                        out.clear();
                        if let Err(e) = decoder.on_event(&ev, &mut out) {
                            return Err(TurnError::Stream(e.message));
                        }
                        for e in out.drain(..) {
                            on_event(e);
                        }
                    }
                    match decoder.finish() {
                        Ok(t) => return Ok(t),
                        Err(e) if e.retryable && can_retry => {
                            on_event(Event::Notice(format!("{}; trying again", e.message)));
                            attempt += 1;
                            if !wait(backoff, cancel) {
                                return Err(TurnError::Cancelled);
                            }
                        }
                        Err(e) => return Err(TurnError::Stream(e.message)),
                    }
                }
                Ok(head) => {
                    let message = providers::error_message(&raw);
                    if (head.status == 401 || head.status == 403)
                        && let providers::Auth::Helper { command, .. } = &p.auth
                    {
                        self.helpers.forget(command);
                    }
                    let refused_retry = head
                        .header("x-should-retry")
                        .is_some_and(|v| v.trim().eq_ignore_ascii_case("false"))
                        || (head.status == 429 && quota(&raw));
                    if retryable(head.status) && can_retry && !refused_retry {
                        let d = wait_asked(&head).unwrap_or(backoff);
                        on_event(Event::Notice(format!(
                            "{message} (HTTP {}); trying again in {:.0} s",
                            head.status,
                            d.as_secs_f64().ceil()
                        )));
                        attempt += 1;
                        if !wait(d, cancel) {
                            return Err(TurnError::Cancelled);
                        }
                        continue;
                    }
                    return Err(TurnError::Status {
                        code: head.status,
                        message,
                    });
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::chat::{Message, Stop};
    use crate::http::{HttpHead, HttpRequest};
    use crate::secrets::MemoryStore;
    use std::sync::Mutex;

    /// One scripted answer: a status (0: the connection drops), headers
    /// and a body.
    type Answer = (u16, Vec<(String, String)>, String);

    /// Answers in turn.
    struct Script(Mutex<Vec<Answer>>, Mutex<Vec<HttpRequest>>);

    impl Transport for Script {
        fn send(
            &self,
            req: &HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            _: &AtomicBool,
        ) -> Result<HttpHead, HttpError> {
            self.1.lock().unwrap().push(req.clone());
            let (status, headers, body) = self.0.lock().unwrap().remove(0);
            if status == 0 {
                return Err(HttpError::Io("connection reset".into()));
            }
            for c in body.as_bytes().chunks(7) {
                if !sink(c) {
                    return Err(HttpError::Cancelled);
                }
            }
            Ok(HttpHead { status, headers })
        }
    }

    const OK: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n";

    fn run(script: Vec<Answer>) -> (Result<Turn, TurnError>, Vec<Event>, usize) {
        let t = Script(Mutex::new(script), Mutex::new(Vec::new()));
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let p = crate::providers::presets().remove(0).provider;
        store.set(&crate::secrets::key_name(&p.id), "sk").unwrap();
        let c = Client {
            transport: &t,
            secrets: &store,
            helpers: &helpers,
        };
        let msgs = [Message::user("hi")];
        let mut events = Vec::new();
        let r = c.turn(
            &p,
            &ChatRequest {
                model: "claude-opus-5-5",
                system: "",
                messages: &msgs,
                tools: &[],
                max_output: 100,
                effort: None,
            },
            &AtomicBool::new(false),
            &mut |e| events.push(e),
        );
        let sent = t.1.lock().unwrap().len();
        let first = t.1.lock().unwrap()[0].clone();
        assert!(
            first
                .headers
                .iter()
                .any(|(k, v)| k == "x-api-key" && v == "sk")
        );
        (r, events, sent)
    }

    #[test]
    fn overloads_and_drops_are_tried_again_and_refusals_are_not() {
        let ra = vec![("retry-after".to_owned(), "0".to_owned())];
        let (r, events, sent) = run(vec![
            (
                529,
                ra.clone(),
                r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#
                    .into(),
            ),
            (0, Vec::new(), String::new()),
            (200, Vec::new(), OK.into()),
        ]);
        let t = r.unwrap();
        assert_eq!(sent, 3);
        assert_eq!(t.message.text(), "Hi");
        assert_eq!(t.stop, Stop::EndTurn);
        assert!(matches!(&events[0], Event::Notice(n) if n.contains("Overloaded (HTTP 529)")));
        let (r, _, sent) = run(vec![(401, Vec::new(), r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#.into())]);
        assert_eq!(sent, 1);
        assert_eq!(
            r.unwrap_err(),
            TurnError::Status {
                code: 401,
                message: "invalid x-api-key".into()
            }
        );
        assert_eq!(retry_after(Some("2.5")), Some(Duration::from_millis(2500)));
        assert_eq!(retry_after(Some("Wed, 21 Oct 2026 07:28:00 GMT")), None);
        assert!(retryable(529) && !retryable(400));
    }
}
