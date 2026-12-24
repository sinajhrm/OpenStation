//! One turn: sign in, send, stream the answer, retry when it may help.
//!
//! Retries (at most [`MAX_RETRIES`]) for 408, 409, 429, 500, 502, 503, 504
//! and 529 and for a dropped connection or an "overloaded" error inside the
//! stream — but only before anything was shown (text already on the screen
//! is not taken back). The wait is the provider's `Retry-After` when it
//! gives one (at most a minute), else 1, 2, 4, 8 s; Stop ends it at once.
//!
//! The order of a request: the wire format builds it with the provider's
//! own headers ([`providers::request`]), the sign-in step signs it in
//! ([`auth::apply`]: an AWS signature covers every header, so it comes
//! last), then it is sent. When the provider refuses the credential (401,
//! or 403 from AWS, where an expired token answers 403) and the credential
//! came from a cache that can give a fresh one ([`auth::forget`]), it is
//! dropped and the request is signed and sent once more, without counting
//! as a retry; a key the user keeps or sets is never tried again.

use crate::auth::{self, AuthCtx, Env};
use crate::chat::{ChatRequest, Event, Limit, RateLimits, Turn};
use crate::eventstream::Frames;
use crate::http::{HttpError, Transport};
use crate::providers::{self, Auth, Provider};
use crate::secrets::{Helpers, SecretStore};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Most retries of one turn.
pub const MAX_RETRIES: u32 = 4;

/// How an answer's stream is framed ([`providers::framing`] picks it per
/// provider). Both give the wire-format decoders the same events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// Server-Sent Events (`text/event-stream`).
    Sse,
    /// The AWS binary event stream (`application/vnd.amazon.eventstream`,
    /// [`crate::eventstream`]). A damaged or cut-off stream ends the
    /// reading; the turn is tried again only when nothing was shown yet.
    EventStream,
}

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

/// The wait a `Retry-After` header asks for, at most a minute: seconds, or
/// an HTTP-date read against this computer's clock.
#[must_use]
pub fn retry_after(value: Option<&str>) -> Option<Duration> {
    retry_after_at(value, crate::usage::now())
}

/// The wait a `Retry-After` header asks for at `now` (seconds since 1970),
/// at most a minute. OpenAI: "prefer a valid `retry-after-ms` in
/// milliseconds, then `Retry-After` in seconds or as an HTTP date" (rate
/// limits guide, read 2026-12-23). A date at or before now, and anything
/// else, is `None` (the caller backs off by itself).
#[must_use]
pub fn retry_after_at(value: Option<&str>, now: u64) -> Option<Duration> {
    let v = value?.trim();
    if let Ok(s) = v.parse::<f64>() {
        return (s.is_finite() && s >= 0.0).then(|| Duration::from_secs_f64(s.min(60.0)));
    }
    let at = crate::timefmt::parse_http_date_at(v, now)?;
    // ASSUMPTION: a date at or before now is read as this computer's clock
    // running ahead of the server's (no page read says what a past date
    // asks for), so it asks for nothing and the caller's own backoff
    // applies; retrying at once would send every retry back to back.
    (at > now).then(|| Duration::from_secs((at - now).min(60)))
}

/// The rate limits an answer's headers report, per wire format: Anthropic
/// `anthropic-ratelimit-{requests,tokens,input-tokens,output-tokens}-
/// {limit,remaining,reset}` (resets in RFC 3339; Anthropic's rate limits
/// page), OpenAI and servers that copy it (both of its formats)
/// `x-ratelimit-{limit,remaining,reset}-{requests,tokens}` (OpenAI's rate
/// limits guide); Gemini documents none. `None` when none came. A limit is
/// read only when both its limit and what remains are whole numbers.
#[must_use]
pub fn rate_limits(kind: providers::Kind, head: &crate::http::HttpHead) -> Option<RateLimits> {
    let num = |name: &str| head.header(name).and_then(|v| v.trim().parse::<u64>().ok());
    let limit = |l: String, r: String, reset: String| {
        Some(Limit {
            limit: num(&l)?,
            remaining: num(&r)?,
            reset: head
                .header(&reset)
                .map(|v| v.trim().to_owned())
                .unwrap_or_default(),
        })
    };
    let found = match kind {
        providers::Kind::Anthropic => {
            let a = |what: &str| {
                limit(
                    format!("anthropic-ratelimit-{what}-limit"),
                    format!("anthropic-ratelimit-{what}-remaining"),
                    format!("anthropic-ratelimit-{what}-reset"),
                )
            };
            RateLimits {
                requests: a("requests"),
                tokens: a("tokens"),
                input: a("input-tokens"),
                output: a("output-tokens"),
            }
        }
        providers::Kind::OpenAiResponses | providers::Kind::OpenAiChat => {
            let o = |what: &str| {
                limit(
                    format!("x-ratelimit-limit-{what}"),
                    format!("x-ratelimit-remaining-{what}"),
                    format!("x-ratelimit-reset-{what}"),
                )
            };
            RateLimits {
                requests: o("requests"),
                tokens: o("tokens"),
                input: None,
                output: None,
            }
        }
        // ASSUMPTION: A6 of docs/plan/m8-s2.md (Gemini documents no
        // rate-limit headers on the pages read).
        providers::Kind::Gemini => return None,
    };
    (found != RateLimits::default()).then_some(found)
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
    /// Token commands and cached cloud credentials.
    pub helpers: &'a Helpers,
    /// The environment the sign-in step reads (variables, files, other
    /// programs): [`auth::SystemEnv`], or [`auth::MapEnv`] in tests and
    /// verification runs.
    pub env: &'a dyn Env,
}

impl Client<'_> {
    /// What the sign-in step may use, at this moment.
    fn auth_ctx<'s>(&'s self, cancel: &'s AtomicBool) -> AuthCtx<'s> {
        AuthCtx {
            secrets: self.secrets,
            helpers: self.helpers,
            transport: self.transport,
            env: self.env,
            now: crate::usage::now(),
            cancel,
        }
    }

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
        self.turn_framed(p, providers::framing(p), req, cancel, on_event)
    }

    /// [`Client::turn`] with the answer read in `framing` (tests pick the
    /// framing a provider does not use yet).
    pub(crate) fn turn_framed(
        &self,
        p: &Provider,
        framing: Framing,
        req: &ChatRequest<'_>,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Turn, TurnError> {
        let mut attempt = 0;
        let mut signed_in_again = false;
        loop {
            let mut http = providers::request(p, req);
            // A sign-in source that runs a program (the Azure CLI) gives up
            // when Stop is pressed: that is a stop, not a sign-in failure.
            auth::apply(p, &mut http, &self.auth_ctx(cancel)).map_err(|e| {
                if cancel.load(Ordering::Relaxed) {
                    TurnError::Cancelled
                } else {
                    TurnError::SignIn(e.to_string())
                }
            })?;
            let mut decoder = providers::decoder(p);
            let mut parser = Frames::new(framing);
            let mut raw: Vec<u8> = Vec::new();
            let mut shown = false;
            let mut stream_err: Option<providers::WireError> = None;
            let mut out = Vec::new();
            let result = {
                let mut sink = |chunk: &[u8]| -> bool {
                    if raw.len() < 1 << 20 {
                        raw.extend_from_slice(chunk);
                    }
                    // After a damaged frame nothing more is parsed. The
                    // body is still read when no frame came through (it may
                    // be the JSON error body of a refused request, whose
                    // status is known only at the end), up to the 1 MiB
                    // kept of it.
                    if stream_err.is_some() {
                        return raw.len() < 1 << 20;
                    }
                    let events = match parser.feed(chunk) {
                        Ok(events) => events,
                        Err(e) => {
                            stream_err = Some(e);
                            return !parser.read_any() && raw.len() < 1 << 20;
                        }
                    };
                    for ev in events {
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
                    // A damaged or cut-off frame ends the stream like an
                    // error inside it.
                    let last = match stream_err.map_or_else(|| parser.finish(), Err) {
                        Ok(last) => last,
                        Err(e) if e.retryable && can_retry => {
                            on_event(Event::Notice(format!("{}; trying again", e.message)));
                            attempt += 1;
                            if !wait(backoff, cancel) {
                                return Err(TurnError::Cancelled);
                            }
                            continue;
                        }
                        Err(e) => return Err(TurnError::Stream(e.message)),
                    };
                    if let Some(ev) = last {
                        out.clear();
                        if let Err(e) = decoder.on_event(&ev, &mut out) {
                            return Err(TurnError::Stream(e.message));
                        }
                        for e in out.drain(..) {
                            on_event(e);
                        }
                    }
                    match decoder.finish() {
                        Ok(mut t) => {
                            t.settle(&p.id, req.model);
                            t.limits = rate_limits(p.kind, &head);
                            return Ok(t);
                        }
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
                    let mut message = providers::error_message(&raw);
                    // A rate limit says which limit ran out, when the
                    // headers tell.
                    if head.status == 429 {
                        let out = rate_limits(p.kind, &head)
                            .map(|l| l.ran_out())
                            .unwrap_or_default();
                        if !out.is_empty() {
                            message.push_str(&format!("; used up: {}", out.join(", ")));
                        }
                    }
                    let refused = head.status == 401
                        || (head.status == 403 && matches!(p.auth, Auth::AwsSigV4 { .. }));
                    // A refused cached credential is always dropped (also
                    // after the one sign-in again, so it does not outlive
                    // the failed turn); the request is sent once more only
                    // the first time.
                    if refused && auth::forget(p, &self.auth_ctx(cancel)) && !signed_in_again {
                        signed_in_again = true;
                        on_event(Event::Notice(format!(
                            "{message} (HTTP {}); signing in again",
                            head.status
                        )));
                        continue;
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
    use crate::auth::MapEnv;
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

    /// One turn of `p` against the script: the result, the events and the
    /// requests sent.
    fn turn_with(
        p: &Provider,
        script: Vec<Answer>,
        store: &MemoryStore,
        helpers: &Helpers,
        env: &dyn Env,
    ) -> (Result<Turn, TurnError>, Vec<Event>, Vec<HttpRequest>) {
        let t = Script(Mutex::new(script), Mutex::new(Vec::new()));
        let c = Client {
            transport: &t,
            secrets: store,
            helpers,
            env,
        };
        let msgs = [Message::user("hi")];
        let mut events = Vec::new();
        let r = c.turn(
            p,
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
        let sent = t.1.lock().unwrap().clone();
        (r, events, sent)
    }

    fn run(script: Vec<Answer>) -> (Result<Turn, TurnError>, Vec<Event>, usize) {
        let store = MemoryStore::default();
        let p = crate::providers::presets().remove(0).provider;
        store.set(&crate::secrets::key_name(&p.id), "sk").unwrap();
        let (r, events, sent) =
            turn_with(&p, script, &store, &Helpers::default(), &MapEnv::empty());
        assert!(
            sent[0]
                .headers
                .iter()
                .any(|(k, v)| k == "x-api-key" && v == "sk")
        );
        (r, events, sent.len())
    }

    fn header<'r>(r: &'r HttpRequest, name: &str) -> Option<&'r str> {
        r.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// A provider signed for AWS with the keys of the environment.
    fn aws_provider() -> Provider {
        let mut p = crate::providers::presets().remove(0).provider;
        p.id = "aws-test".to_owned();
        p.base_url = "https://bedrock-runtime.us-east-1.amazonaws.com".to_owned();
        p.auth = Auth::AwsSigV4 {
            source: crate::providers::AwsSource::Env,
            region: "us-east-1".to_owned(),
            service: "bedrock".to_owned(),
        };
        p
    }

    fn aws_env(key_id: &str) -> MapEnv {
        MapEnv::empty()
            .with_var("AWS_ACCESS_KEY_ID", key_id)
            .with_var("AWS_SECRET_ACCESS_KEY", "secret")
    }

    #[test]
    fn client_signs_after_custom_headers() {
        let mut p = aws_provider();
        p.headers = vec![("X-Gateway-Route".to_owned(), "team-a".to_owned())];
        let (r, _, sent) = turn_with(
            &p,
            vec![(200, Vec::new(), OK.into())],
            &MemoryStore::default(),
            &Helpers::default(),
            &aws_env("AKIDENV"),
        );
        r.unwrap();
        let req = &sent[0];
        let auth = header(req, "authorization").unwrap();
        // Every header of the format and the provider is signed, the
        // custom one included; the signature is the last header added.
        assert!(
            auth.contains(
                "SignedHeaders=anthropic-version;content-type;host;x-amz-date;x-gateway-route,"
            ),
            "{auth}"
        );
        assert!(
            auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIDENV/"),
            "{auth}"
        );
        assert_eq!(
            req.headers.last().map(|(k, _)| k.as_str()),
            Some("Authorization")
        );
        // Signing the request as it went out again gives the same signature.
        let mut again = req.clone();
        let date = header(req, "x-amz-date").unwrap().to_owned();
        let unix = crate::timefmt::parse_rfc3339(&format!(
            "{}-{}-{}T{}:{}:{}Z",
            &date[0..4],
            &date[4..6],
            &date[6..8],
            &date[9..11],
            &date[11..13],
            &date[13..15]
        ))
        .unwrap();
        let creds = auth::sigv4::AwsCredentials {
            access_key_id: "AKIDENV".to_owned(),
            secret_access_key: "secret".to_owned(),
            session_token: None,
            expires_at: None,
        };
        let s = auth::sigv4::sign(
            &mut again,
            &creds,
            "us-east-1",
            "bedrock",
            unix,
            auth::sigv4::SignOptions::default(),
        )
        .unwrap();
        assert!(auth.ends_with(&format!("Signature={}", s.signature)));
    }

    #[test]
    fn refused_cached_credentials_are_forgotten_and_tried_once_more() {
        let p = aws_provider();
        let helpers = Helpers::default();
        let store = MemoryStore::default();
        let env = aws_env("AKIDFRESH");
        let expired = r#"{"message":"The security token included in the request is expired"}"#;
        let seed = || {
            helpers.creds.put(
                "aws:aws-test:env",
                auth::Cached {
                    value: auth::Cred::Aws(auth::sigv4::AwsCredentials {
                        access_key_id: "AKIDCACHED".to_owned(),
                        secret_access_key: "old".to_owned(),
                        session_token: Some("old-token".to_owned()),
                        expires_at: Some(u64::MAX),
                    }),
                    expires_at: Some(u64::MAX),
                    from_cache_source: true,
                },
            );
        };
        // AWS answers 403 to the cached keys: they are dropped, and the
        // request is signed again with fresh ones and sent once more.
        seed();
        let (r, events, sent) = turn_with(
            &p,
            vec![
                (403, Vec::new(), expired.into()),
                (200, Vec::new(), OK.into()),
            ],
            &store,
            &helpers,
            &env,
        );
        assert_eq!(r.unwrap().message.text(), "Hi");
        assert_eq!(sent.len(), 2);
        assert!(
            header(&sent[0], "authorization")
                .unwrap()
                .contains("Credential=AKIDCACHED/")
        );
        assert_eq!(header(&sent[0], "x-amz-security-token"), Some("old-token"));
        assert!(
            header(&sent[1], "authorization")
                .unwrap()
                .contains("Credential=AKIDFRESH/")
        );
        assert_eq!(header(&sent[1], "x-amz-security-token"), None);
        assert!(
            matches!(&events[0], Event::Notice(n) if n.contains("(HTTP 403); signing in again")),
            "{events:?}"
        );
        // Refused again: only once more, then the refusal stands.
        seed();
        let (r, _, sent) = turn_with(
            &p,
            vec![
                (403, Vec::new(), expired.into()),
                (403, Vec::new(), expired.into()),
                (200, Vec::new(), OK.into()),
            ],
            &store,
            &helpers,
            &env,
        );
        assert_eq!(sent.len(), 2);
        assert_eq!(
            r.unwrap_err(),
            TurnError::Status {
                code: 403,
                message: "The security token included in the request is expired".into()
            }
        );
        // A token command: its token is dropped after a 401 and the command
        // asked again, once; a second 401 stands, and the second token is
        // dropped too, so it does not outlive the failed turn.
        let mut helper = crate::providers::presets().remove(0).provider;
        helper.auth = Auth::Helper {
            command: "echo tok-from-command".to_owned(),
            place: crate::providers::KeyPlace::Bearer,
            ttl_s: 300,
        };
        let refused =
            r#"{"type":"error","error":{"type":"authentication_error","message":"token expired"}}"#;
        let (r, _, sent) = turn_with(
            &helper,
            vec![
                (401, Vec::new(), refused.into()),
                (401, Vec::new(), refused.into()),
                (200, Vec::new(), OK.into()),
            ],
            &store,
            &helpers,
            &env,
        );
        assert_eq!(sent.len(), 2);
        assert_eq!(
            header(&sent[1], "authorization"),
            Some("Bearer tok-from-command")
        );
        assert!(matches!(r, Err(TurnError::Status { code: 401, .. })));
        assert!(
            !helpers.forget("echo tok-from-command"),
            "the refused token is not cached"
        );
        // A 403 to a token is a refusal of the request, not of the token.
        let (r, _, sent) = turn_with(
            &helper,
            vec![
                (403, Vec::new(), refused.into()),
                (200, Vec::new(), OK.into()),
            ],
            &store,
            &helpers,
            &env,
        );
        assert_eq!(sent.len(), 1);
        assert!(matches!(r, Err(TurnError::Status { code: 403, .. })));
        // Keys read from the environment are not cached: a 403 is not
        // tried again (asking again would give the same keys).
        let (r, _, sent) = turn_with(
            &p,
            vec![
                (403, Vec::new(), expired.into()),
                (200, Vec::new(), OK.into()),
            ],
            &store,
            &helpers,
            &env,
        );
        assert_eq!(sent.len(), 1);
        assert!(matches!(r, Err(TurnError::Status { code: 403, .. })));
    }

    #[test]
    fn stored_keys_are_not_retried_after_401() {
        let store = MemoryStore::default();
        let p = crate::providers::presets().remove(0).provider;
        store
            .set(&crate::secrets::key_name(&p.id), "sk-revoked")
            .unwrap();
        let refused = r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#;
        let (r, events, sent) = turn_with(
            &p,
            vec![
                (401, Vec::new(), refused.into()),
                (200, Vec::new(), OK.into()),
            ],
            &store,
            &Helpers::default(),
            &MapEnv::empty(),
        );
        assert_eq!(sent.len(), 1);
        assert!(events.is_empty());
        assert_eq!(
            r.unwrap_err(),
            TurnError::Status {
                code: 401,
                message: "invalid x-api-key".into()
            }
        );
        // A key from the environment: the same.
        let mut p = p;
        p.auth = Auth::EnvKey(crate::providers::KeyPlace::XApiKey, "ANY_KEY_VAR".into());
        let (r, _, sent) = turn_with(
            &p,
            vec![
                (401, Vec::new(), refused.into()),
                (200, Vec::new(), OK.into()),
            ],
            &store,
            &Helpers::default(),
            &MapEnv::empty().with_var("ANY_KEY_VAR", "k"),
        );
        assert_eq!(sent.len(), 1);
        assert!(matches!(r, Err(TurnError::Status { code: 401, .. })));
        // A missing key stops before anything is sent.
        let (r, _, sent) = turn_with(
            &p,
            vec![(200, Vec::new(), OK.into())],
            &store,
            &Helpers::default(),
            &MapEnv::empty(),
        );
        assert!(sent.is_empty());
        assert_eq!(
            r.unwrap_err(),
            TurnError::SignIn("the environment variable ANY_KEY_VAR is not set".into())
        );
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
        assert!(retryable(529) && !retryable(400));
    }

    #[test]
    fn retry_after_http_date_is_honoured() {
        let now = crate::timefmt::parse_rfc3339("2026-12-23T10:00:00Z").unwrap();
        let at = |v: &str| retry_after_at(Some(v), now);
        // A date 5 s after now: a 5 s wait, in each HTTP-date form.
        assert_eq!(
            at("Wed, 23 Dec 2026 10:00:05 GMT"),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            at("Wednesday, 23-Dec-26 10:00:05 GMT"),
            Some(Duration::from_secs(5))
        );
        assert_eq!(at("Wed Dec 23 10:00:05 2026"), Some(Duration::from_secs(5)));
        // Capped at a minute like seconds.
        assert_eq!(
            at("Wed, 23 Dec 2026 11:00:00 GMT"),
            Some(Duration::from_secs(60))
        );
        // A date at or before now (this clock ahead of the server's): no
        // wait asked, so the caller's backoff applies instead of 0 s.
        assert_eq!(at("Wed, 23 Dec 2026 09:59:00 GMT"), None);
        assert_eq!(at("Wed, 23 Dec 2026 10:00:00 GMT"), None);
        assert_eq!(at("120"), Some(Duration::from_secs(60)));
        assert_eq!(at(" 3 "), Some(Duration::from_secs(3)));
        // Garbage, negative seconds, nothing: no wait asked.
        for bad in ["soon", "-1", "NaN", "Wed, 23 Dec 2026 10:00:05", ""] {
            assert_eq!(at(bad), None, "{bad:?}");
        }
        assert_eq!(retry_after_at(None, now), None);
    }

    #[test]
    fn past_retry_after_date_leaves_the_backoff() {
        // A date long gone by this computer's clock asks for no wait, so
        // the retry uses the 1/2/4/8 s backoff (`wait_asked(..).unwrap_or
        // (backoff)`), not an immediate resend; a millisecond header still
        // wins over it.
        let past = "Mon, 01 Jan 1990 00:00:00 GMT";
        assert_eq!(wait_asked(&head(&[("retry-after", past)])), None);
        assert_eq!(
            wait_asked(&head(&[("retry-after", past), ("retry-after-ms", "1500")])),
            Some(Duration::from_millis(1500))
        );
        assert_eq!(
            wait_asked(&head(&[("retry-after", "4")])),
            Some(Duration::from_secs(4))
        );
    }

    fn head(headers: &[(&str, &str)]) -> HttpHead {
        HttpHead {
            status: 200,
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        }
    }

    #[test]
    fn rate_limit_headers_are_read_per_kind() {
        use crate::providers::Kind;
        let limit = |limit, remaining, reset: &str| {
            Some(Limit {
                limit,
                remaining,
                reset: reset.to_owned(),
            })
        };
        // Anthropic's names (resets in RFC 3339).
        let anthropic = head(&[
            ("anthropic-ratelimit-requests-limit", "4000"),
            ("anthropic-ratelimit-requests-remaining", "3990"),
            ("anthropic-ratelimit-requests-reset", "2026-12-23T10:03:10Z"),
            ("anthropic-ratelimit-tokens-limit", "2400000"),
            ("anthropic-ratelimit-tokens-remaining", "2380000"),
            ("anthropic-ratelimit-tokens-reset", "2026-12-23T10:03:11Z"),
            ("anthropic-ratelimit-input-tokens-limit", "2000000"),
            ("anthropic-ratelimit-input-tokens-remaining", "1990000"),
            (
                "anthropic-ratelimit-input-tokens-reset",
                "2026-12-23T10:03:12Z",
            ),
            ("anthropic-ratelimit-output-tokens-limit", "400000"),
            ("anthropic-ratelimit-output-tokens-remaining", "0"),
            (
                "anthropic-ratelimit-output-tokens-reset",
                "2026-12-23T10:03:13Z",
            ),
        ]);
        let a = rate_limits(Kind::Anthropic, &anthropic).unwrap();
        assert_eq!(
            a,
            RateLimits {
                requests: limit(4000, 3990, "2026-12-23T10:03:10Z"),
                tokens: limit(2_400_000, 2_380_000, "2026-12-23T10:03:11Z"),
                input: limit(2_000_000, 1_990_000, "2026-12-23T10:03:12Z"),
                output: limit(400_000, 0, "2026-12-23T10:03:13Z"),
            }
        );
        assert_eq!(
            a.describe(),
            "requests 3990 of 4000, tokens 2380000 of 2400000, input tokens 1990000 of \
             2000000, output tokens 0 of 400000, resets 2026-12-23T10:03:10Z"
        );
        assert_eq!(a.ran_out(), ["output tokens (resets 2026-12-23T10:03:13Z)"]);
        // The other format's names are not read for Anthropic.
        let openai = head(&[
            ("x-ratelimit-limit-requests", "60"),
            ("x-ratelimit-remaining-requests", "59"),
            ("x-ratelimit-reset-requests", "1s"),
            ("x-ratelimit-limit-tokens", "150000"),
            ("x-ratelimit-remaining-tokens", "149984"),
            ("x-ratelimit-reset-tokens", "6m0s"),
        ]);
        assert_eq!(rate_limits(Kind::Anthropic, &openai), None);
        // OpenAI's names, for both of its formats (resets as sent).
        let want = RateLimits {
            requests: limit(60, 59, "1s"),
            tokens: limit(150_000, 149_984, "6m0s"),
            input: None,
            output: None,
        };
        assert_eq!(
            rate_limits(Kind::OpenAiResponses, &openai),
            Some(want.clone())
        );
        assert_eq!(rate_limits(Kind::OpenAiChat, &openai), Some(want));
        assert_eq!(rate_limits(Kind::OpenAiChat, &anthropic), None);
        // Gemini documents none: nothing, whatever comes.
        assert_eq!(rate_limits(Kind::Gemini, &openai), None);
        assert_eq!(rate_limits(Kind::Gemini, &anthropic), None);
        // A limit needs both numbers; the reset may be missing.
        let partial = head(&[
            ("x-ratelimit-limit-requests", "60"),
            ("x-ratelimit-remaining-tokens", "5"),
            ("x-ratelimit-limit-tokens", "lots"),
        ]);
        assert_eq!(rate_limits(Kind::OpenAiChat, &partial), None);
        let no_reset = head(&[
            ("x-ratelimit-limit-requests", "60"),
            ("x-ratelimit-remaining-requests", "0"),
        ]);
        let l = rate_limits(Kind::OpenAiChat, &no_reset).unwrap();
        assert_eq!(l.requests, limit(60, 0, ""));
        assert_eq!(l.ran_out(), ["requests"]);
        assert_eq!(l.describe(), "requests 0 of 60");
    }

    #[test]
    fn turns_carry_their_provider_limits_and_429s_say_what_ran_out() {
        let limits = vec![
            (
                "anthropic-ratelimit-requests-limit".to_owned(),
                "4000".to_owned(),
            ),
            (
                "anthropic-ratelimit-requests-remaining".to_owned(),
                "3999".to_owned(),
            ),
        ];
        let (r, _, _) = run(vec![(200, limits, OK.into())]);
        let t = r.unwrap();
        assert_eq!(t.served.provider, "anthropic");
        assert_eq!(t.served.model, "claude-opus-5-5");
        assert_eq!(t.attempts.len(), 1);
        assert_eq!(t.attempts[0].provider, "anthropic");
        assert_eq!(t.attempts[0].usage, t.usage);
        assert_eq!(
            t.limits.unwrap().requests.map(|l| (l.limit, l.remaining)),
            Some((4000, 3999))
        );
        // A 429 whose headers show input tokens used up says so, in the
        // retry notice and in the error that ends the turn.
        let out = vec![
            ("retry-after-ms".to_owned(), "0".to_owned()),
            (
                "anthropic-ratelimit-input-tokens-limit".to_owned(),
                "2000000".to_owned(),
            ),
            (
                "anthropic-ratelimit-input-tokens-remaining".to_owned(),
                "0".to_owned(),
            ),
            (
                "anthropic-ratelimit-input-tokens-reset".to_owned(),
                "2026-12-23T10:03:10Z".to_owned(),
            ),
        ];
        let body =
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"Rate limited"}}"#;
        let (r, events, sent) = run(vec![(429, out.clone(), body.into()); 5]);
        assert_eq!(sent, 5);
        assert!(
            matches!(&events[0], Event::Notice(n) if n.contains("used up: input tokens (resets 2026-12-23T10:03:10Z)")),
            "{events:?}"
        );
        assert_eq!(
            r.unwrap_err(),
            TurnError::Status {
                code: 429,
                message: "Rate limited; used up: input tokens (resets 2026-12-23T10:03:10Z)".into()
            }
        );
    }
}
