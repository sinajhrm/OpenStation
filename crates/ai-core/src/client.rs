//! One turn: sign in, send, stream the answer, retry when it may help.
//!
//! Retries (at most [`MAX_RETRIES`]) for 408, 409, 429, 500, 502, 503, 504
//! and 529 and for a dropped connection or an "overloaded" error inside the
//! stream — but only before anything was shown (text already on the screen
//! is not taken back). The wait is the provider's `Retry-After` when it
//! gives one (at most a minute), else 1, 2, 4, 8 s; Stop ends it at once.
//! A server that cannot be reached ([`crate::http::Reach`]) is tried again
//! the same way, except a name that does not resolve, which is tried again
//! once ([`NO_NAME_RETRIES`]); then the turn is [`TurnError::Offline`].
//!
//! The order of a request: the wire format builds it with the provider's
//! own headers ([`providers::request`]), the sign-in step signs it in
//! ([`auth::apply`]: an AWS signature covers every header, so it comes
//! last), then it is sent. When the provider refuses the credential (401,
//! or 403 from AWS, where an expired token answers 403) and the credential
//! came from a cache that can give a fresh one ([`auth::forget`]), it is
//! dropped and the request is signed and sent once more, without counting
//! as a retry; a key the user keeps or sets is never tried again.
//!
//! A fallback chain ([`Client::turn_chain`]) sits above all that: when a
//! provider still cannot answer after its own retries, or its model
//! declines, the next model of the chain is asked with the same
//! conversation ([`FallbackReason`] says when). Each entry is one
//! [`Client::turn`] with its own sign-in; the chain adds no retry and no
//! sign-in of its own.
//!
//! Everything a turn hands out (events, the finished turn, errors) is
//! scrubbed of every secret registered with [`Redactor`], so a provider
//! that echoes a key cannot put it into a chat.

use crate::auth::{self, AuthCtx, Env};
use crate::chat::{
    Attempt, AttemptOutcome, ChatRequest, Event, Limit, Part, RateLimits, Stop, Turn, Usage,
};
use crate::eventstream::Frames;
use crate::http::{HttpError, Reach, Transport};
use crate::providers::{self, Auth, Provider};
use crate::secrets::{Helpers, Redactor, ScrubStream, SecretStore};
use std::borrow::Cow;
use std::collections::VecDeque;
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
    /// The provider could not be reached (its name does not resolve,
    /// nothing answers, no answer in time, the connection was reset, or
    /// the secure connection failed), after the retries that may help.
    Offline {
        /// The provider's host alone ([`crate::http::error_host`]): never
        /// the path or the query of its address, which can hold a key.
        host: String,
        /// Why.
        why: Reach,
    },
    /// Stopped by the user.
    Cancelled,
}

impl std::fmt::Display for TurnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SignIn(m) | Self::Network(m) | Self::Stream(m) => f.write_str(m),
            Self::Status { code, message } => write!(f, "{message} (HTTP {code})"),
            Self::Offline { host, why } => f.write_str(&why.message(host)),
            Self::Cancelled => f.write_str("stopped"),
        }
    }
}

/// Most retries of a turn whose provider's name does not resolve: one
/// (a resolver that has just woken up may answer the second time; more
/// would only delay the message that the network is down).
pub const NO_NAME_RETRIES: u32 = 1;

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
        // ASSUMPTION: AWS's Converse pages read for the M8 stage 3 brief
        // name no rate-limit headers (docs/decisions.md, package M8-3b-4).
        providers::Kind::BedrockConverse => return None,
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

/// How Anthropic's error for an account's own spending limit begins: "HTTP
/// 400 with error type `invalid_request_error`. The message starts with
/// `You have reached your specified API usage limits`" (Anthropic's rate
/// limits page, read 2026-12-23 for the M8 stage 2 brief).
const OWN_USAGE_LIMIT: &str = "You have reached your specified API usage limits";

/// Why a turn moves on to the next model of a fallback chain
/// ([`Client::turn_chain`]). Errors count only once the provider's own
/// retries are spent and nothing of the answer was shown; a decline counts
/// even after its words were shown (they are not an answer).
///
/// Never a reason: other 400s, 401, 403 and the other statuses (setup
/// errors a fallback would hide), a failed sign-in, Stop, an unreadable
/// address, an address answered with a redirect (a wrong address, like an
/// unreadable one; docs/decisions.md, package M8-3c5) or a system without
/// HTTPS, and a decline of the categories `reasoning_extraction` or
/// `general_harms`. Rules and sources: docs/decisions.md, package M8-2a4a.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FallbackReason {
    /// Rate limited (429, a ramp limit included).
    RateLimited,
    /// Out of credit or over a spending limit: a 429 about money (a spend
    /// cap's `enforced_spend_limit_reached`, `insufficient_quota`, …), or
    /// Anthropic's 400 for the account's own usage limit. Only another
    /// provider can help.
    Quota {
        /// The HTTP status.
        code: u16,
    },
    /// Overloaded or a server error (500, 502, 503, 504, 529), or an
    /// "overloaded" error inside the stream (`None`).
    Overloaded {
        /// The HTTP status, when it came as one.
        code: Option<u16>,
    },
    /// The provider could not be reached (no connection, a dropped one, a
    /// time-out). Only another provider can help.
    ///
    /// This is where [`TurnError::Offline`] belongs, for every [`Reach`]:
    /// the M8 stage 2 plan's fallback table puts "network: name not resolved, cannot connect,
    /// timeout" at "only to a different provider, or a local one", so the
    /// chain leaves out the provider's id and its address and may go on to
    /// another provider (one on this computer included). A connection
    /// reset and a failed secure connection were dropped connections
    /// ([`TurnError::Network`]) before they had words of their own and
    /// stay here. Only before anything of the answer was shown; Stop is
    /// never this (docs/decisions.md, package M8-2a6a).
    Network,
    /// 404: the provider has no such model (or no such address).
    NotFound,
    /// The model declined.
    Refused {
        /// The provider's category, when it named one.
        category: Option<String>,
    },
}

impl FallbackReason {
    /// Only a different provider can help: the same account or server
    /// would fail the same way with any model.
    #[must_use]
    pub fn other_provider_only(&self) -> bool {
        matches!(self, Self::Quota { .. } | Self::Network)
    }

    /// The reason in words, after the model's name: "was overloaded (HTTP
    /// 529)".
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::RateLimited => "was rate limited (HTTP 429)".to_owned(),
            Self::Quota { code } => {
                format!("is out of credit or over its spending limit (HTTP {code})")
            }
            Self::Overloaded { code: Some(c) } => format!("was overloaded (HTTP {c})"),
            Self::Overloaded { code: None } => {
                "broke off (overloaded or a server error in the stream)".to_owned()
            }
            Self::Network => "could not be reached".to_owned(),
            Self::NotFound => "was not found (HTTP 404)".to_owned(),
            Self::Refused { category } => format!(
                "declined ({})",
                category.as_deref().unwrap_or("no category")
            ),
        }
    }

    /// The reason a declined turn gives to ask the next model; `None` when
    /// the turn was not declined, or when no other model may be asked:
    /// `reasoning_extraction` ("A `reasoning_extraction` refusal takes the
    /// first option only": remove or rephrase the declined turn) and
    /// `general_harms` (Anthropic's own fallback "never retries a
    /// `general_harms` or `reasoning_extraction` refusal" on its 5.6
    /// models, and OpenStation does not route around that). Sources:
    /// Anthropic's refusal reference and server-side fallback pages, read
    /// 2026-12-23 for the M8 stage 2 brief.
    #[must_use]
    pub fn of_refusal(stop: &Stop) -> Option<Self> {
        let Stop::Refusal { category, .. } = stop else {
            return None;
        };
        match category.as_deref() {
            Some("reasoning_extraction" | "general_harms") => None,
            _ => Some(Self::Refused {
                category: category.clone(),
            }),
        }
    }

    /// The reason a provider's error answer gives, from its status, its
    /// body and the message read from it.
    fn of_status(code: u16, body: &[u8], message: &str) -> Option<Self> {
        match code {
            429 if quota(body) => Some(Self::Quota { code }),
            429 => Some(Self::RateLimited),
            400 if message.trim_start().starts_with(OWN_USAGE_LIMIT) => Some(Self::Quota { code }),
            404 => Some(Self::NotFound),
            500 | 502 | 503 | 504 | 529 => Some(Self::Overloaded { code: Some(code) }),
            _ => None,
        }
    }
}

/// The words of a switch to the next model: "claude-opus-5-5 (anthropic)
/// was overloaded (HTTP 529); asking gpt-6.2-sol (openai) instead".
/// `from` and `to` are (provider id, model), as [`Event::Fallback`] has
/// them.
#[must_use]
pub fn fallback_words(from: &(String, String), to: &(String, String), reason: &str) -> String {
    format!(
        "{} ({}) {reason}; asking {} ({}) instead",
        from.1, from.0, to.1, to.0
    )
}

/// What a provider turn answered with a redirect says (before " (HTTP
/// 302)"): the host the redirect points to, never its path or query (they
/// can hold a key), and what to do. `from` is the address asked, against
/// which a relative `Location` is read.
pub(crate) fn redirect_words(from: &str, location: Option<&str>) -> String {
    let fix = "correct the provider's address in Preferences";
    let Some(to) = location.and_then(|l| crate::http::resolve_location(from, l)) else {
        return format!(
            "the provider's address answers with a redirect that names no address; \
             nothing more was sent; {fix}"
        );
    };
    let host = crate::http::error_host(&to);
    let place = if host == crate::http::error_host(from) {
        format!("another address on {host}")
    } else {
        host
    };
    format!("the provider's address redirects to {place}; nothing was sent there; {fix}")
}

/// A turn of one provider that failed, and whether the chain may go on.
struct Failed {
    error: TurnError,
    reason: Option<FallbackReason>,
}

impl Failed {
    /// A failure that ends the chain.
    fn end(error: TurnError) -> Self {
        Self {
            error,
            reason: None,
        }
    }
}

/// An entry of a fallback chain may be asked: not asked already for the
/// same model, and its provider (or, for an unreachable one, its address)
/// not left out.
fn may_ask(
    p: &Provider,
    tried: &[(String, String)],
    ruled_out: &[(String, Option<String>)],
) -> bool {
    !tried.iter().any(|(id, m)| *id == p.id && *m == p.model)
        && !ruled_out
            .iter()
            .any(|(id, url)| *id == p.id || url.as_deref() == Some(p.base_url.as_str()))
}

/// `turn` with the attempts of the entries asked before it in front of its
/// own.
fn after(mut earlier: Vec<Attempt>, mut turn: Turn) -> Turn {
    earlier.append(&mut turn.attempts);
    turn.attempts = earlier;
    turn
}

/// The end of a fallback chain in which no entry answered: Stop stays a
/// stop; else the last decline (its words were shown and it carries tokens
/// to bill), with every attempt and the last error as a notice; else the
/// last error.
fn chain_end(
    error: Option<TurnError>,
    declined: Option<Turn>,
    attempts: Vec<Attempt>,
    on_event: &mut dyn FnMut(Event),
) -> Result<Turn, TurnError> {
    if error == Some(TurnError::Cancelled) {
        return Err(TurnError::Cancelled);
    }
    match (declined, error) {
        (Some(mut turn), error) => {
            if let Some(e) = error {
                on_event(Event::Notice(format!(
                    "the next model could not answer either: {e}"
                )));
            }
            turn.attempts = attempts;
            Ok(turn)
        }
        (None, Some(e)) => Err(e),
        (None, None) => Err(TurnError::Stream(
            "no model of the fallback chain answered".to_owned(),
        )),
    }
}

/// What a failed entry leaves out for the rest of a fallback chain: out of
/// credit its provider id, unreachable its id and its address too (another
/// id at the same address cannot be reached either); `None` for the other
/// reasons.
fn ruled_out_by(reason: &FallbackReason, p: &Provider) -> Option<(String, Option<String>)> {
    match reason {
        FallbackReason::Network => Some((p.id.clone(), Some(p.base_url.clone()))),
        FallbackReason::Quota { .. } => Some((p.id.clone(), None)),
        _ => None,
    }
}

/// The wait before retry `attempt` (from 0) when the provider asks for
/// none: 1, 2, 4, 8 s. A unit test may turn it off for its own thread
/// (`tests::no_backoff`) to script dropped connections without waiting.
fn backoff(attempt: u32) -> Duration {
    #[cfg(test)]
    if tests::NO_BACKOFF.with(std::cell::Cell::get) {
        return Duration::ZERO;
    }
    Duration::from_secs(1 << attempt.min(5))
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

/// A provider's words, scrubbed of every registered secret before they
/// leave the client (docs/decisions.md, package M8-3c3): a provider that
/// echoes a key, in its answer, its thinking, a tool call's arguments or an
/// error, never puts it into the session, its cards, the transcript or a
/// saved chat. Streamed text and thinking go through a [`ScrubStream`]
/// each, so a key split across two deltas is caught too; what one holds
/// back comes out before the next event of another kind, and at the end.
struct Scrubbed<'f> {
    out: &'f mut dyn FnMut(Event),
    text: ScrubStream,
    thinking: ScrubStream,
}

impl<'f> Scrubbed<'f> {
    fn new(out: &'f mut dyn FnMut(Event)) -> Self {
        Self {
            out,
            text: ScrubStream::default(),
            thinking: ScrubStream::default(),
        }
    }

    fn flush_text(&mut self) {
        let rest = self.text.finish();
        if !rest.is_empty() {
            (self.out)(Event::Text(rest));
        }
    }

    fn flush_thinking(&mut self) {
        let rest = self.thinking.finish();
        if !rest.is_empty() {
            (self.out)(Event::Thinking(rest));
        }
    }

    fn event(&mut self, e: Event) {
        match e {
            Event::Text(t) => {
                self.flush_thinking();
                let now = self.text.push(&t);
                if !now.is_empty() {
                    (self.out)(Event::Text(now));
                }
            }
            Event::Thinking(t) => {
                self.flush_text();
                let now = self.thinking.push(&t);
                if !now.is_empty() {
                    (self.out)(Event::Thinking(now));
                }
            }
            other => {
                self.flush_thinking();
                self.flush_text();
                (self.out)(scrub_event(other));
            }
        }
    }

    /// The turn is over: what is held back comes out, then the result,
    /// scrubbed.
    fn end(mut self, r: Result<Turn, TurnError>) -> Result<Turn, TurnError> {
        self.flush_thinking();
        self.flush_text();
        r.map(scrub_turn).map_err(scrub_error)
    }
}

fn scrub_string(s: &mut String) {
    if let Cow::Owned(clean) = Redactor::scrub(s) {
        *s = clean;
    }
}

fn scrub_event(e: Event) -> Event {
    match e {
        Event::Text(mut t) => {
            scrub_string(&mut t);
            Event::Text(t)
        }
        Event::Thinking(mut t) => {
            scrub_string(&mut t);
            Event::Thinking(t)
        }
        Event::Notice(mut n) => {
            scrub_string(&mut n);
            Event::Notice(n)
        }
        Event::ToolCall { mut id, mut name } => {
            scrub_string(&mut id);
            scrub_string(&mut name);
            Event::ToolCall { id, name }
        }
        Event::Fallback {
            from,
            to,
            mut reason,
        } => {
            scrub_string(&mut reason);
            Event::Fallback { from, to, reason }
        }
    }
}

fn scrub_part(p: &mut Part) {
    match p {
        Part::Text(t) | Part::Thinking(t) => scrub_string(t),
        Part::ToolCall { id, name, input } => {
            scrub_string(id);
            scrub_string(name);
            Redactor::scrub_json(input);
        }
        Part::ToolResult { parts, .. } => parts.iter_mut().for_each(scrub_part),
        // The names of tools a search found are text like any other.
        Part::ToolRefs(names) => names.iter_mut().for_each(scrub_string),
        Part::Image { .. } => {}
    }
}

/// The turn's message (its parts and the provider's own form of it, which
/// is saved with the chat and replayed) and its stop words, scrubbed.
fn scrub_turn(mut t: Turn) -> Turn {
    t.message.parts.iter_mut().for_each(scrub_part);
    if let Some(n) = &mut t.message.native {
        Redactor::scrub_json(&mut n.value);
    }
    match &mut t.stop {
        Stop::Refusal { category, .. } => {
            if let Some(c) = category {
                scrub_string(c);
            }
        }
        Stop::Other(w) => scrub_string(w),
        Stop::EndTurn | Stop::ToolUse | Stop::MaxTokens => {}
    }
    t
}

pub(crate) fn scrub_error(e: TurnError) -> TurnError {
    match e {
        TurnError::SignIn(mut m) => {
            scrub_string(&mut m);
            TurnError::SignIn(m)
        }
        TurnError::Network(mut m) => {
            scrub_string(&mut m);
            TurnError::Network(m)
        }
        TurnError::Stream(mut m) => {
            scrub_string(&mut m);
            TurnError::Stream(m)
        }
        TurnError::Status { code, mut message } => {
            scrub_string(&mut message);
            TurnError::Status { code, message }
        }
        TurnError::Offline { mut host, why } => {
            scrub_string(&mut host);
            TurnError::Offline { host, why }
        }
        TurnError::Cancelled => TurnError::Cancelled,
    }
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
    pub(crate) fn auth_ctx<'s>(&'s self, cancel: &'s AtomicBool) -> AuthCtx<'s> {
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
        let mut scrub = Scrubbed::new(on_event);
        let r = self
            .turn_of(p, framing, req, cancel, &mut |e| scrub.event(e))
            .map_err(|f| f.error);
        scrub.end(r)
    }

    /// Run one turn on the first provider of `chain` that answers: the
    /// first entry is the primary, the others its fallbacks in order (each
    /// with its own model, output limit and effort; the primary as `req`
    /// asks). The next entry is asked, with the same conversation, only
    /// for a [`FallbackReason`]; for out of credit and for an unreachable
    /// provider, only an entry of another provider (and, when unreachable,
    /// at another address). An entry already asked for the same model is
    /// not asked again.
    ///
    /// A decline on a request that carried Anthropic's server-side
    /// fallbacks was already retried by the server: the chain goes on only
    /// when the decline recommends a model (the server's fallback model
    /// was rate limited or overloaded), and asks that model on the same
    /// provider first.
    ///
    /// Each switch sends [`Event::Fallback`], then an [`Event::Notice`]
    /// with its words. The turn returned carries every entry's attempts in
    /// order (a failed entry as a [`AttemptOutcome::Failed`] attempt with
    /// no tokens). When no entry answers, the last decline is returned as
    /// it came (its words stay, the caller keeps it out of the
    /// conversation), else the last error.
    ///
    /// # Errors
    /// See [`TurnError`]; an empty chain is a [`TurnError::SignIn`].
    pub fn turn_chain(
        &self,
        chain: &[Provider],
        req: &ChatRequest<'_>,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Turn, TurnError> {
        let mut scrub = Scrubbed::new(on_event);
        let r = self.chain_of(chain, req, cancel, &mut |e| scrub.event(e));
        scrub.end(r)
    }

    /// [`Client::turn_chain`] before its events, turn and error are
    /// scrubbed.
    fn chain_of(
        &self,
        chain: &[Provider],
        req: &ChatRequest<'_>,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Turn, TurnError> {
        let mut queue: VecDeque<Provider> = chain.iter().cloned().collect();
        let Some(mut p) = queue.pop_front() else {
            return Err(TurnError::SignIn(
                "no provider is set up for the assistant".to_owned(),
            ));
        };
        let mut primary = true;
        // (provider id, model) already asked.
        let mut tried: Vec<(String, String)> = Vec::new();
        // Providers left out for the rest of the chain: the id, and for an
        // unreachable one its address too.
        let mut ruled_out: Vec<(String, Option<String>)> = Vec::new();
        // Every attempt so far, in order.
        let mut attempts: Vec<Attempt> = Vec::new();
        let mut declined: Option<Turn> = None;
        loop {
            let entry_req = if primary {
                *req
            } else {
                ChatRequest {
                    model: &p.model,
                    max_output: p.max_output,
                    effort: p.effort,
                    ..*req
                }
            };
            let model = entry_req.model.to_owned();
            tried.push((p.id.clone(), model.clone()));
            // The reason to go on, and the error when this entry failed
            // (`None`: it declined).
            let answered = self.turn_of(
                &p,
                providers::framing(&p),
                &entry_req,
                cancel,
                &mut *on_event,
            );
            let (reason, error) = match answered {
                Ok(turn) => {
                    let Some(reason) = FallbackReason::of_refusal(&turn.stop) else {
                        return Ok(after(attempts, turn));
                    };
                    if providers::anthropic::server_fallbacks(&p, &model) {
                        // The server already tried its recommended model.
                        let recommended = match &turn.stop {
                            Stop::Refusal {
                                recommended: Some(m),
                                ..
                            } if !m.trim().is_empty() => m.trim().to_owned(),
                            _ => return Ok(after(attempts, turn)),
                        };
                        queue.push_front(Provider {
                            model: recommended,
                            ..p.clone()
                        });
                    }
                    attempts.extend(turn.attempts.iter().cloned());
                    declined = Some(turn);
                    (reason, None)
                }
                Err(f) => match f.reason {
                    Some(reason) => {
                        attempts.push(Attempt {
                            provider: p.id.clone(),
                            model: model.clone(),
                            usage: Usage::default(),
                            outcome: AttemptOutcome::Failed,
                        });
                        ruled_out.extend(ruled_out_by(&reason, &p));
                        (reason, Some(f.error))
                    }
                    None => return chain_end(Some(f.error), declined, attempts, on_event),
                },
            };
            let next = loop {
                match queue.pop_front() {
                    None => break None,
                    Some(n) if may_ask(&n, &tried, &ruled_out) => break Some(n),
                    Some(_) => {}
                }
            };
            let Some(next) = next else {
                return chain_end(error, declined, attempts, on_event);
            };
            let from = (p.id.clone(), model);
            let to = (next.id.clone(), next.model.clone());
            let words = reason.words();
            let notice = fallback_words(&from, &to, &words);
            on_event(Event::Fallback {
                from,
                to,
                reason: words,
            });
            on_event(Event::Notice(notice));
            p = next;
            primary = false;
        }
    }

    /// One turn of one provider, with its retries and its one sign-in
    /// again; a failure says whether a fallback chain may go on.
    fn turn_of(
        &self,
        p: &Provider,
        framing: Framing,
        req: &ChatRequest<'_>,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(Event),
    ) -> Result<Turn, Failed> {
        let mut attempt = 0;
        let mut signed_in_again = false;
        // Retries spent on a name that does not resolve.
        let mut no_name_retries = 0;
        loop {
            let mut http = providers::request(p, req);
            // A sign-in source that runs a program (the Azure CLI) gives up
            // when Stop is pressed: that is a stop, not a sign-in failure.
            auth::apply(p, &mut http, &self.auth_ctx(cancel)).map_err(|e| {
                Failed::end(if cancel.load(Ordering::Relaxed) {
                    TurnError::Cancelled
                } else {
                    TurnError::SignIn(e.to_string())
                })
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
            let cancelled = || Failed::end(TurnError::Cancelled);
            if cancel.load(Ordering::Relaxed) {
                return Err(cancelled());
            }
            let can_retry = !shown && attempt < MAX_RETRIES;
            let backoff = backoff(attempt);
            // A stream error that retries could not cure: another model
            // may answer, unless part of this answer was shown.
            let broke = |e: providers::WireError| Failed {
                reason: (e.retryable && !shown)
                    .then_some(FallbackReason::Overloaded { code: None }),
                error: TurnError::Stream(e.message),
            };
            match result {
                Err(HttpError::Cancelled) => {
                    if let Some(e) = stream_err {
                        if e.retryable && can_retry {
                            on_event(Event::Notice(format!("{}; trying again", e.message)));
                            attempt += 1;
                            if !wait(backoff, cancel) {
                                return Err(cancelled());
                            }
                            continue;
                        }
                        return Err(broke(e));
                    }
                    return Err(cancelled());
                }
                Err(HttpError::Io(e)) => {
                    if can_retry {
                        on_event(Event::Notice(format!("{e}; trying again")));
                        attempt += 1;
                        if !wait(backoff, cancel) {
                            return Err(cancelled());
                        }
                        continue;
                    }
                    return Err(Failed {
                        error: TurnError::Network(e),
                        reason: (!shown).then_some(FallbackReason::Network),
                    });
                }
                // The server could not be reached: tried again like a
                // dropped connection, except a name that does not resolve
                // (at most `NO_NAME_RETRIES` times). Then the turn is
                // offline, and a fallback chain may go on to another
                // provider (`FallbackReason::Network`, as the M8 stage 2
                // plan's fallback table says) when nothing was shown. Stop was looked at above,
                // so a stopped request is never offline.
                Err(HttpError::Unreachable { host, why }) => {
                    let name_spent = why == Reach::NoName && no_name_retries >= NO_NAME_RETRIES;
                    if can_retry && !name_spent {
                        if why == Reach::NoName {
                            no_name_retries += 1;
                        }
                        on_event(Event::Notice(format!(
                            "cannot reach {host}: {}; trying again",
                            why.sentence()
                        )));
                        attempt += 1;
                        if !wait(backoff, cancel) {
                            return Err(cancelled());
                        }
                        continue;
                    }
                    return Err(Failed {
                        error: TurnError::Offline { host, why },
                        reason: (!shown).then_some(FallbackReason::Network),
                    });
                }
                // An address that cannot be read, or no HTTPS on this
                // system: a setup error, never hidden by a fallback.
                Err(e) => return Err(Failed::end(TurnError::Network(e.to_string()))),
                Ok(head) if head.status == 200 => {
                    // A damaged or cut-off frame ends the stream like an
                    // error inside it.
                    let last = match stream_err.map_or_else(|| parser.finish(), Err) {
                        Ok(last) => last,
                        Err(e) if e.retryable && can_retry => {
                            on_event(Event::Notice(format!("{}; trying again", e.message)));
                            attempt += 1;
                            if !wait(backoff, cancel) {
                                return Err(cancelled());
                            }
                            continue;
                        }
                        Err(e) => return Err(broke(e)),
                    };
                    // An event the server did not close with its empty
                    // line is read here, after the stream; its words are
                    // on the screen like every other event's.
                    let mut shown_last = false;
                    if let Some(ev) = last {
                        out.clear();
                        if let Err(e) = decoder.on_event(&ev, &mut out) {
                            return Err(broke(e));
                        }
                        for e in out.drain(..) {
                            if !matches!(e, Event::Notice(_)) {
                                shown_last = true;
                            }
                            on_event(e);
                        }
                    }
                    match decoder.finish() {
                        Ok(mut t) => {
                            t.settle(&p.id, req.model);
                            t.limits = rate_limits(p.kind, &head);
                            return Ok(t);
                        }
                        // Words already shown are not asked for again, and
                        // no other model continues them.
                        Err(e) if shown_last => {
                            return Err(Failed::end(TurnError::Stream(e.message)));
                        }
                        Err(e) if e.retryable && can_retry => {
                            on_event(Event::Notice(format!("{}; trying again", e.message)));
                            attempt += 1;
                            if !wait(backoff, cancel) {
                                return Err(cancelled());
                            }
                        }
                        Err(e) => return Err(broke(e)),
                    }
                }
                // A redirect: nothing is sent where it points (no transport
                // follows one), and the chain ends here like an address
                // that cannot be read: the provider's address is wrong for
                // every model, and only the user can correct it.
                Ok(head) if crate::http::is_redirect(head.status) => {
                    return Err(Failed::end(TurnError::Status {
                        code: head.status,
                        message: redirect_words(&http.url, head.header("location")),
                    }));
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
                            return Err(cancelled());
                        }
                        continue;
                    }
                    let reason = if shown {
                        None
                    } else {
                        FallbackReason::of_status(head.status, &raw, &message)
                    };
                    return Err(Failed {
                        error: TurnError::Status {
                            code: head.status,
                            message,
                        },
                        reason,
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

    thread_local! {
        /// The backoff of this test's thread is off (`backoff`).
        pub(super) static NO_BACKOFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Turn the 1, 2, 4, 8 s backoff off for the rest of this test (its
    /// own thread only).
    pub(super) fn no_backoff() {
        NO_BACKOFF.with(|b| b.set(true));
    }

    /// One scripted answer: a status (0: the connection drops; 1, 2, 3:
    /// the server cannot be reached, see [`UNREACHABLE`]), headers and a
    /// body.
    type Answer = (u16, Vec<(String, String)>, String);

    /// The scripted statuses that stand for a server that cannot be
    /// reached, and why.
    const UNREACHABLE: [(u16, Reach); 3] = [
        (1, Reach::NoName),
        (2, Reach::NoConnection),
        (3, Reach::TimedOut),
    ];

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
            if let Some((_, why)) = UNREACHABLE.iter().find(|(s, _)| *s == status) {
                // As a transport names the host: the host alone.
                return Err(HttpError::Unreachable {
                    host: crate::http::error_host(&req.url),
                    why: *why,
                });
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

    /// One server-sent event of Anthropic's stream.
    fn sse(v: &serde_json::Value) -> String {
        format!("event: {}\ndata: {v}\n\n", v["type"].as_str().unwrap())
    }

    #[test]
    fn every_kind_of_part_is_scrubbed_also_inside_a_tool_result() {
        use serde_json::json;
        // A value of this test alone (the list of secrets is shared by the
        // whole test binary).
        let secret = "osk-parts-7c1e9a40b2d3-planted";
        Redactor::register(secret);
        let with = |what: &str| format!("{what} {secret}");
        let mut part = Part::ToolResult {
            id: "call_1".to_owned(),
            name: "tool_search".to_owned(),
            parts: vec![
                Part::Text(with("text")),
                Part::Thinking(with("thought")),
                Part::ToolCall {
                    id: with("id"),
                    name: with("name"),
                    input: json!({"q": with("argument")}),
                },
                // The names a tool search found (deferred tools).
                Part::ToolRefs(vec!["align".to_owned(), with("found")]),
                Part::Image {
                    media_type: "image/png".to_owned(),
                    data: "AAAA".to_owned(),
                },
            ],
            is_error: false,
        };
        scrub_part(&mut part);
        let shown = format!("{part:?}");
        assert!(!shown.contains(secret), "{shown}");
        let Part::ToolResult { parts, .. } = &part else {
            panic!("still a tool result");
        };
        assert_eq!(parts[0], Part::Text("text ••••".to_owned()));
        assert_eq!(parts[1], Part::Thinking("thought ••••".to_owned()));
        assert_eq!(
            parts[2],
            Part::ToolCall {
                id: "id ••••".to_owned(),
                name: "name ••••".to_owned(),
                input: json!({"q": "argument ••••"}),
            }
        );
        // A name without the value stays as it is.
        assert_eq!(
            parts[3],
            Part::ToolRefs(vec!["align".to_owned(), "found ••••".to_owned()])
        );
    }

    #[test]
    fn client_scrubs_an_echoed_key_from_text_errors_and_tool_arguments() {
        use serde_json::json;
        // The key is never registered by this test: the sign-in step does
        // it when it hands the key out.
        let key = "osk-client-echo-5a4b3c2d1e0f-planted";
        let (head, tail) = key.split_at(15);
        let store = MemoryStore::default();
        let p = crate::providers::presets().remove(0).provider;
        store.set(&crate::secrets::key_name(&p.id), key).unwrap();
        // A provider that echoes the key: in its thinking, in its text
        // (split across two deltas), in a tool call's arguments.
        let delta = |i: u32, d: serde_json::Value| {
            sse(&json!({"type": "content_block_delta", "index": i, "delta": d}))
        };
        let start = |i: u32, b: serde_json::Value| {
            sse(&json!({"type": "content_block_start", "index": i, "content_block": b}))
        };
        let stop = |i: u32| sse(&json!({"type": "content_block_stop", "index": i}));
        let body = [
            sse(
                &json!({"type": "message_start", "message": {"model": "claude-opus-5-5",
                "usage": {"input_tokens": 5, "output_tokens": 1}}}),
            ),
            start(
                0,
                json!({"type": "thinking", "thinking": "", "signature": ""}),
            ),
            delta(
                0,
                json!({"type": "thinking_delta", "thinking": format!("They sent {key}.")}),
            ),
            delta(0, json!({"type": "signature_delta", "signature": "sig"})),
            stop(0),
            start(1, json!({"type": "text", "text": ""})),
            delta(
                1,
                json!({"type": "text_delta", "text": format!("Your key is {head}")}),
            ),
            delta(
                1,
                json!({"type": "text_delta", "text": format!("{tail}, keep it.")}),
            ),
            stop(1),
            start(
                2,
                json!({"type": "tool_use", "id": "toolu_1", "name": "find", "input": {}}),
            ),
            delta(
                2,
                json!({"type": "input_json_delta",
                    "partial_json": json!({"text": format!("the key {key}")}).to_string()}),
            ),
            stop(2),
            sse(
                &json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"},
                "usage": {"output_tokens": 9}}),
            ),
        ]
        .concat();
        let (r, events, sent) = turn_with(
            &p,
            vec![(200, Vec::new(), body)],
            &store,
            &Helpers::default(),
            &MapEnv::empty(),
        );
        // The key went to the provider as it is.
        assert_eq!(header(&sent[0], "x-api-key"), Some(key));
        let turn = r.unwrap();
        // Nothing handed out holds it: the events, the message, the tool
        // call's arguments, the provider's own form saved with the chat.
        let shown: String = events
            .iter()
            .map(|e| match e {
                Event::Text(t) => t.clone(),
                _ => String::new(),
            })
            .collect();
        assert_eq!(shown, "Your key is ••••, keep it.");
        let thought: String = events
            .iter()
            .map(|e| match e {
                Event::Thinking(t) => t.clone(),
                _ => String::new(),
            })
            .collect();
        assert_eq!(thought, "They sent ••••.");
        for e in &events {
            assert!(!format!("{e:?}").contains(head), "{e:?}");
        }
        assert_eq!(turn.message.text(), "Your key is ••••, keep it.");
        let (_, name, input) = turn.message.tool_calls().next().unwrap();
        assert_eq!(name, "find");
        assert_eq!(input["text"], "the key ••••");
        let saved = turn.message.to_json().to_string();
        assert!(!saved.contains(key), "{saved}");
        assert!(saved.contains("Your key is ••••"), "{saved}");
        // An error body that echoes it: the error says what went wrong,
        // without the key.
        let refused = json!({"type": "error", "error": {"type": "authentication_error",
            "message": format!("invalid x-api-key: {key}")}})
        .to_string();
        let (r, _, _) = turn_with(
            &p,
            vec![(401, Vec::new(), refused)],
            &store,
            &Helpers::default(),
            &MapEnv::empty(),
        );
        let e = r.unwrap_err();
        assert!(matches!(e, TurnError::Status { code: 401, .. }), "{e:?}");
        let text = e.to_string();
        assert!(!text.contains(key), "{text}");
        assert!(text.contains("invalid x-api-key: ••••"), "{text}");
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
        crate::assistant_on();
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

    // ---- The fallback chain. Every retryable scripted answer carries
    // `retry-after-ms: 0`, so no test waits through the backoff.

    fn no_wait() -> Vec<(String, String)> {
        vec![("retry-after-ms".to_owned(), "0".to_owned())]
    }

    const OVERLOADED: &str =
        r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#;

    /// A finished OpenAI Responses answer.
    const OPENAI_OK: &str = "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hi from OpenAI\"}]}],\"usage\":{\"input_tokens\":7,\"output_tokens\":3}}}\n\n";

    /// An OpenAI Responses answer that declines (a `refusal` part; the
    /// stream names no category).
    const OPENAI_REFUSAL: &str = "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"refusal\",\"refusal\":\"I can't help with that.\"}]}],\"usage\":{\"input_tokens\":5,\"output_tokens\":9}}}\n\n";

    /// An Anthropic answer that declines after some text, with the
    /// refusal's `stop_details` in the final `message_delta`'s `delta`.
    fn anthropic_refusal(category: Option<&str>, recommended: Option<&str>) -> String {
        let mut details =
            serde_json::json!({"type": "refusal", "category": category, "explanation": null});
        if let Some(m) = recommended {
            details["recommended_model"] = serde_json::json!(m);
        }
        let delta = serde_json::json!({"type": "message_delta",
            "delta": {"stop_reason": "refusal", "stop_details": details},
            "usage": {"output_tokens": 4}});
        format!(
            "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"model\":\"claude-opus-5-5\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":1}}}}}}\n\n\
             event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n\
             event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\"text\":\"I can\"}}}}\n\n\
             event: message_delta\ndata: {delta}\n\n"
        )
    }

    /// Preset `i` with a key in `store`.
    fn keyed(i: usize, store: &MemoryStore) -> Provider {
        let p = crate::providers::presets().remove(i).provider;
        store
            .set(&crate::secrets::key_name(&p.id), &format!("sk-{}", p.id))
            .unwrap();
        p
    }

    /// Anthropic (on its own API), with a key.
    fn anthropic(store: &MemoryStore) -> Provider {
        keyed(0, store)
    }

    /// OpenAI (Responses), with a key.
    fn openai(store: &MemoryStore) -> Provider {
        keyed(2, store)
    }

    /// The same provider with another model.
    fn with_model(p: &Provider, model: &str) -> Provider {
        Provider {
            model: model.to_owned(),
            ..p.clone()
        }
    }

    /// One chained turn against the script (asked with the primary's
    /// model): the result, the events and the requests sent.
    fn chain_with(
        chain: &[Provider],
        script: Vec<Answer>,
        store: &MemoryStore,
        env: &dyn Env,
    ) -> (Result<Turn, TurnError>, Vec<Event>, Vec<HttpRequest>) {
        let t = Script(Mutex::new(script), Mutex::new(Vec::new()));
        let helpers = Helpers::default();
        let c = Client {
            transport: &t,
            secrets: store,
            helpers: &helpers,
            env,
        };
        let msgs = [Message::user("hi")];
        let mut events = Vec::new();
        let r = c.turn_chain(
            chain,
            &ChatRequest {
                model: chain.first().map_or("", |p| p.model.as_str()),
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

    fn chain(
        chain: &[Provider],
        script: Vec<Answer>,
        store: &MemoryStore,
    ) -> (Result<Turn, TurnError>, Vec<Event>, Vec<HttpRequest>) {
        chain_with(chain, script, store, &MapEnv::empty())
    }

    /// The switches the events report: (from, to, reason).
    fn switches(events: &[Event]) -> Vec<(String, String, String)> {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Fallback { from, to, reason } => Some((
                    format!("{}/{}", from.0, from.1),
                    format!("{}/{}", to.0, to.1),
                    reason.clone(),
                )),
                _ => None,
            })
            .collect()
    }

    fn body(r: &HttpRequest) -> serde_json::Value {
        serde_json::from_slice(&r.body).unwrap()
    }

    fn outcomes(t: &Turn) -> Vec<(String, String, AttemptOutcome)> {
        t.attempts
            .iter()
            .map(|a| (a.provider.clone(), a.model.clone(), a.outcome))
            .collect()
    }

    #[test]
    fn overload_after_retries_falls_back() {
        let store = MemoryStore::default();
        let (a, o) = (anthropic(&store), openai(&store));
        let mut script = vec![(529, no_wait(), OVERLOADED.to_owned()); 5];
        script.push((200, Vec::new(), OPENAI_OK.to_owned()));
        let (r, events, sent) = chain(&[a, o], script, &store);
        let t = r.unwrap();
        // The primary's own retries first (1 + MAX_RETRIES), then OpenAI.
        assert_eq!(sent.len(), 6);
        assert!(sent[..5].iter().all(|r| r.url.ends_with("/v1/messages")));
        assert!(sent[5].url.ends_with("/responses"), "{}", sent[5].url);
        assert_eq!(body(&sent[5])["model"], "gpt-6.2-sol");
        // OpenAI signed with its own key.
        assert_eq!(header(&sent[5], "authorization"), Some("Bearer sk-openai"));
        assert_eq!(t.message.text(), "Hi from OpenAI");
        assert_eq!(t.served.provider, "openai");
        assert_eq!(
            switches(&events),
            [(
                "anthropic/claude-opus-5-5".to_owned(),
                "openai/gpt-6.2-sol".to_owned(),
                "was overloaded (HTTP 529)".to_owned()
            )]
        );
        // The notice with the words follows the switch.
        let at = events
            .iter()
            .position(|e| matches!(e, Event::Fallback { .. }))
            .unwrap();
        assert_eq!(
            events[at + 1],
            Event::Notice(
                "claude-opus-5-5 (anthropic) was overloaded (HTTP 529); asking gpt-6.2-sol \
                 (openai) instead"
                    .to_owned()
            )
        );
        // Every entry's attempt, the failed one without tokens.
        assert_eq!(
            outcomes(&t),
            [
                (
                    "anthropic".to_owned(),
                    "claude-opus-5-5".to_owned(),
                    AttemptOutcome::Failed
                ),
                (
                    "openai".to_owned(),
                    "gpt-6.2-sol".to_owned(),
                    AttemptOutcome::Answered
                ),
            ]
        );
        assert_eq!(t.attempts[0].usage.total(), 0);
        assert_eq!(t.billed().input, 7);
        // Without a fallback, the same answers end in the error.
        let mut script = vec![(529, no_wait(), OVERLOADED.to_owned()); 5];
        script.push((200, Vec::new(), OPENAI_OK.to_owned()));
        let (r, events, sent) = chain(&[anthropic(&store)], script, &store);
        assert_eq!(sent.len(), 5);
        assert!(switches(&events).is_empty());
        assert!(matches!(r, Err(TurnError::Status { code: 529, .. })));
        // A missing model (404) is not retried, and falls back at once,
        // also to the same provider.
        let a = anthropic(&store);
        let (r, events, sent) = chain(
            &[a.clone(), with_model(&a, "claude-sonnet-5-6")],
            vec![
                (
                    404,
                    Vec::new(),
                    r#"{"type":"error","error":{"type":"not_found_error","message":"model: claude-opus-5-5"}}"#.to_owned(),
                ),
                (200, Vec::new(), OK.to_owned()),
            ],
            &store,
        );
        assert_eq!(sent.len(), 2);
        assert_eq!(body(&sent[1])["model"], "claude-sonnet-5-6");
        assert_eq!(switches(&events)[0].2, "was not found (HTTP 404)");
        assert_eq!(r.unwrap().served.model, "claude-sonnet-5-6");
    }

    #[test]
    fn quota_falls_back_only_to_another_provider() {
        let store = MemoryStore::default();
        let a = anthropic(&store);
        let o = openai(&store);
        let money = r#"{"error":{"type":"insufficient_quota","code":"insufficient_quota","message":"You exceeded your current quota"}}"#;
        // The same provider's other model is skipped: the account is the
        // same. The 429 about money is not retried.
        let (r, events, sent) = chain(
            &[a.clone(), with_model(&a, "claude-sonnet-5-6"), o.clone()],
            vec![
                (429, no_wait(), money.to_owned()),
                (200, Vec::new(), OPENAI_OK.to_owned()),
            ],
            &store,
        );
        assert_eq!(sent.len(), 2);
        assert!(sent[1].url.ends_with("/responses"));
        assert_eq!(
            switches(&events),
            [(
                "anthropic/claude-opus-5-5".to_owned(),
                "openai/gpt-6.2-sol".to_owned(),
                "is out of credit or over its spending limit (HTTP 429)".to_owned()
            )]
        );
        assert_eq!(r.unwrap().served.provider, "openai");
        // Anthropic's own usage limit is a 400 that names it: money too.
        let own = r#"{"type":"error","error":{"type":"invalid_request_error","message":"You have reached your specified API usage limits. You will regain access on 2027-01-01 at 00:00 UTC."}}"#;
        let (r, events, sent) = chain(
            &[a.clone(), with_model(&a, "claude-sonnet-5-6"), o.clone()],
            vec![
                (400, Vec::new(), own.to_owned()),
                (200, Vec::new(), OPENAI_OK.to_owned()),
            ],
            &store,
        );
        assert_eq!(sent.len(), 2);
        assert_eq!(switches(&events)[0].1, "openai/gpt-6.2-sol");
        assert!(switches(&events)[0].2.contains("(HTTP 400)"));
        assert_eq!(r.unwrap().served.provider, "openai");
        // With only the same provider behind it, the error stands.
        let (r, events, sent) = chain(
            &[a.clone(), with_model(&a, "claude-sonnet-5-6")],
            vec![
                (429, no_wait(), money.to_owned()),
                (200, Vec::new(), OK.to_owned()),
            ],
            &store,
        );
        assert_eq!(sent.len(), 1);
        assert!(switches(&events).is_empty());
        assert!(matches!(r, Err(TurnError::Status { code: 429, .. })));
        // A plain rate limit (after its retries) may go to the same
        // provider's other model.
        let limited =
            r#"{"type":"error","error":{"type":"rate_limit_error","message":"Rate limited"}}"#;
        let mut script = vec![(429, no_wait(), limited.to_owned()); 5];
        script.push((200, Vec::new(), OK.to_owned()));
        let (r, events, sent) = chain(
            &[a.clone(), with_model(&a, "claude-sonnet-5-6")],
            script,
            &store,
        );
        assert_eq!(sent.len(), 6);
        assert_eq!(switches(&events)[0].2, "was rate limited (HTTP 429)");
        assert_eq!(r.unwrap().served.model, "claude-sonnet-5-6");
    }

    #[test]
    fn spend_cap_429_is_quota() {
        // "The error type is `rate_limit_error`, the same as for a rate
        // limit, but the response has no `retry-after` header" and
        // "`error.details.error_code` is `enforced_spend_limit_reached`".
        let cap = r#"{"type":"error","error":{"type":"rate_limit_error","message":"Your organization has reached its spend limit.","details":{"error_code":"enforced_spend_limit_reached"}}}"#;
        assert_eq!(
            FallbackReason::of_status(
                429,
                cap.as_bytes(),
                "Your organization has reached its spend limit."
            ),
            Some(FallbackReason::Quota { code: 429 })
        );
        // A ramp limit is a rate limit, not money.
        let ramp = r#"{"type":"error","error":{"type":"rate_limit_error","message":"Slow down","details":{"error_code":"ramp_limit_exceeded"}}}"#;
        assert_eq!(
            FallbackReason::of_status(429, ramp.as_bytes(), "Slow down"),
            Some(FallbackReason::RateLimited)
        );
        // Through the chain: not retried, the same provider skipped.
        let store = MemoryStore::default();
        let a = anthropic(&store);
        let (r, events, sent) = chain(
            &[
                a.clone(),
                with_model(&a, "claude-sonnet-5-6"),
                openai(&store),
            ],
            vec![
                (429, Vec::new(), cap.to_owned()),
                (200, Vec::new(), OPENAI_OK.to_owned()),
            ],
            &store,
        );
        assert_eq!(sent.len(), 2);
        assert_eq!(switches(&events)[0].1, "openai/gpt-6.2-sol");
        assert_eq!(r.unwrap().served.provider, "openai");
    }

    #[test]
    fn bad_request_never_falls_back() {
        let store = MemoryStore::default();
        let a = anthropic(&store);
        for (code, body) in [
            (
                400,
                r#"{"type":"error","error":{"type":"invalid_request_error","message":"max_tokens: too large"}}"#,
            ),
            (
                401,
                r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
            ),
            (
                403,
                r#"{"type":"error","error":{"type":"permission_error","message":"not allowed"}}"#,
            ),
            (
                413,
                r#"{"type":"error","error":{"type":"request_too_large","message":"too large"}}"#,
            ),
        ] {
            let (r, events, sent) = chain(
                &[a.clone(), openai(&store)],
                vec![
                    (code, Vec::new(), body.to_owned()),
                    (200, Vec::new(), OPENAI_OK.to_owned()),
                ],
                &store,
            );
            assert_eq!(sent.len(), 1, "{code}");
            assert!(switches(&events).is_empty(), "{code}");
            assert!(
                matches!(&r, Err(TurnError::Status { code: c, .. }) if *c == code),
                "{code}: {r:?}"
            );
        }
    }

    #[test]
    fn sign_in_error_never_falls_back() {
        // The primary's sign-in step fails (its key variable is not set):
        // nothing is sent and the chain does not hide the sentence.
        let store = MemoryStore::default();
        let mut a = anthropic(&store);
        a.auth = Auth::EnvKey(
            crate::providers::KeyPlace::XApiKey,
            "NO_SUCH_KEY_VAR".into(),
        );
        let (r, events, sent) = chain(
            &[a, openai(&store)],
            vec![(200, Vec::new(), OPENAI_OK.to_owned())],
            &store,
        );
        assert!(sent.is_empty());
        assert!(switches(&events).is_empty());
        assert_eq!(
            r.unwrap_err(),
            TurnError::SignIn("the environment variable NO_SUCH_KEY_VAR is not set".into())
        );
        // A fallback whose sign-in fails ends the chain with its sentence.
        let mut o = openai(&store);
        o.auth = Auth::EnvKey(crate::providers::KeyPlace::Bearer, "NO_OPENAI_VAR".into());
        let mut script = vec![(529, no_wait(), OVERLOADED.to_owned()); 5];
        script.push((200, Vec::new(), OPENAI_OK.to_owned()));
        let (r, events, sent) = chain(&[anthropic(&store), o], script, &store);
        assert_eq!(sent.len(), 5);
        assert_eq!(switches(&events).len(), 1);
        assert_eq!(
            r.unwrap_err(),
            TurnError::SignIn("the environment variable NO_OPENAI_VAR is not set".into())
        );
        // An empty chain says so.
        let (r, _, sent) = chain(&[], Vec::new(), &store);
        assert!(sent.is_empty());
        assert!(matches!(r, Err(TurnError::SignIn(_))));
    }

    #[test]
    fn refusal_on_openai_falls_back_to_next() {
        let store = MemoryStore::default();
        let o = openai(&store);
        // An Anthropic-format server elsewhere: no server-side fallbacks.
        let mut local = anthropic(&store);
        local.id = "gateway".to_owned();
        local.base_url = "http://127.0.0.1:9".to_owned();
        // The fallback asks with its own output limit and effort, not the
        // request's (100, none).
        local.max_output = 777;
        local.effort = Some(crate::chat::Effort::Low);
        store
            .set(&crate::secrets::key_name("gateway"), "sk-gateway")
            .unwrap();
        let (r, events, sent) = chain(
            &[o, local],
            vec![
                (200, Vec::new(), OPENAI_REFUSAL.to_owned()),
                (200, Vec::new(), OK.to_owned()),
            ],
            &store,
        );
        let t = r.unwrap();
        assert_eq!(sent.len(), 2);
        assert!(sent[1].url.starts_with("http://127.0.0.1:9/v1/messages"));
        // The primary as the request asks; the fallback as its entry says.
        assert_eq!(body(&sent[0])["max_output_tokens"], 100);
        assert!(body(&sent[0])["reasoning"].get("effort").is_none());
        assert_eq!(body(&sent[1])["max_tokens"], 777);
        assert_eq!(body(&sent[1])["output_config"]["effort"], "low");
        // The same conversation goes to the next model: the declined turn
        // is not in it.
        let msgs = &body(&sent[1])["messages"];
        assert_eq!(msgs.as_array().unwrap().len(), 1);
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(t.message.text(), "Hi");
        assert_eq!(t.stop, Stop::EndTurn);
        assert_eq!(t.served.provider, "gateway");
        assert_eq!(
            switches(&events),
            [(
                "openai/gpt-6.2-sol".to_owned(),
                "gateway/claude-opus-5-5".to_owned(),
                "declined (no category)".to_owned()
            )]
        );
        // The declined attempt is billed with its tokens.
        assert_eq!(
            outcomes(&t),
            [
                (
                    "openai".to_owned(),
                    "gpt-6.2-sol".to_owned(),
                    AttemptOutcome::Refused
                ),
                (
                    "gateway".to_owned(),
                    "claude-opus-5-5".to_owned(),
                    AttemptOutcome::Answered
                ),
            ]
        );
        assert_eq!(t.attempts[0].usage.output, 9);
        // When nothing answers after the decline, the decline comes back
        // as it was (with every attempt) and the error is a notice.
        let mut script = vec![(200, Vec::new(), OPENAI_REFUSAL.to_owned())];
        script.extend(vec![(529, no_wait(), OVERLOADED.to_owned()); 5]);
        let mut local = anthropic(&store);
        local.id = "gateway".to_owned();
        local.base_url = "http://127.0.0.1:9".to_owned();
        let (r, events, sent) = chain(&[openai(&store), local], script, &store);
        assert_eq!(sent.len(), 6);
        let t = r.unwrap();
        assert!(matches!(t.stop, Stop::Refusal { .. }));
        assert_eq!(t.message.text(), "I can't help with that.");
        assert_eq!(t.served.provider, "openai");
        assert_eq!(
            t.attempts.iter().map(|a| a.outcome).collect::<Vec<_>>(),
            [AttemptOutcome::Refused, AttemptOutcome::Failed]
        );
        assert!(events.iter().any(|e| matches!(e, Event::Notice(n)
            if n.starts_with("the next model could not answer either: Overloaded (HTTP 529)"))));
    }

    #[test]
    fn reasoning_extraction_never_falls_back() {
        let store = MemoryStore::default();
        let (r, events, sent) = chain(
            &[anthropic(&store), openai(&store)],
            vec![
                (
                    200,
                    Vec::new(),
                    anthropic_refusal(Some("reasoning_extraction"), Some("claude-opus-5")),
                ),
                (200, Vec::new(), OPENAI_OK.to_owned()),
            ],
            &store,
        );
        assert_eq!(sent.len(), 1);
        assert!(switches(&events).is_empty());
        let t = r.unwrap();
        assert_eq!(
            t.stop,
            Stop::Refusal {
                category: Some("reasoning_extraction".into()),
                recommended: Some("claude-opus-5".into())
            }
        );
        assert_eq!(
            FallbackReason::of_refusal(&t.stop),
            None,
            "only a different prompt helps"
        );
    }

    #[test]
    fn general_harms_never_falls_back() {
        let store = MemoryStore::default();
        // Also where no server-side fallback ran (an Anthropic-format
        // server elsewhere).
        let mut local = anthropic(&store);
        local.base_url = "http://127.0.0.1:9".to_owned();
        for primary in [anthropic(&store), local] {
            let (r, events, sent) = chain(
                &[primary, openai(&store)],
                vec![
                    (
                        200,
                        Vec::new(),
                        anthropic_refusal(Some("general_harms"), None),
                    ),
                    (200, Vec::new(), OPENAI_OK.to_owned()),
                ],
                &store,
            );
            assert_eq!(sent.len(), 1);
            assert!(switches(&events).is_empty());
            assert!(matches!(
                r.unwrap().stop,
                Stop::Refusal { category: Some(ref c), .. } if c == "general_harms"
            ));
        }
        // Other categories, and none, may go on.
        for stop in [
            Stop::Refusal {
                category: Some("cyber".into()),
                recommended: None,
            },
            Stop::Refusal {
                category: None,
                recommended: None,
            },
        ] {
            assert!(FallbackReason::of_refusal(&stop).is_some(), "{stop:?}");
        }
        assert_eq!(FallbackReason::of_refusal(&Stop::EndTurn), None);
    }

    #[test]
    fn anthropic_server_side_fallback_is_not_repeated_client_side() {
        let store = MemoryStore::default();
        let a = anthropic(&store);
        let (r, events, sent) = chain(
            &[
                a.clone(),
                with_model(&a, "claude-sonnet-5-6"),
                openai(&store),
            ],
            vec![
                (200, Vec::new(), anthropic_refusal(Some("cyber"), None)),
                (200, Vec::new(), OPENAI_OK.to_owned()),
            ],
            &store,
        );
        // The request carried the server-side fallbacks...
        assert_eq!(body(&sent[0])["fallbacks"], "default");
        // ...so the server already tried; no client switch.
        assert_eq!(sent.len(), 1);
        assert!(switches(&events).is_empty());
        let t = r.unwrap();
        assert!(matches!(t.stop, Stop::Refusal { .. }));
        assert_eq!(outcomes(&t).len(), 1);
        // The same decline from a model without server-side fallbacks goes
        // on to the chain.
        let haiku = with_model(&a, "claude-haiku-5-5");
        let (r, events, sent) = chain(
            &[haiku, openai(&store)],
            vec![
                (200, Vec::new(), anthropic_refusal(Some("cyber"), None)),
                (200, Vec::new(), OPENAI_OK.to_owned()),
            ],
            &store,
        );
        assert!(body(&sent[0]).get("fallbacks").is_none());
        assert_eq!(sent.len(), 2);
        assert_eq!(switches(&events)[0].2, "declined (cyber)");
        assert_eq!(r.unwrap().served.provider, "openai");
    }

    #[test]
    fn recommended_model_is_tried_first() {
        let store = MemoryStore::default();
        let a = anthropic(&store);
        let (r, events, sent) = chain(
            &[a, openai(&store)],
            vec![
                (
                    200,
                    Vec::new(),
                    anthropic_refusal(Some("cyber"), Some("claude-opus-5")),
                ),
                (200, Vec::new(), OK.to_owned()),
            ],
            &store,
        );
        assert_eq!(sent.len(), 2);
        // The same provider, the recommended model.
        assert!(sent[1].url.ends_with("/v1/messages"));
        assert_eq!(body(&sent[1])["model"], "claude-opus-5");
        assert_eq!(
            switches(&events),
            [(
                "anthropic/claude-opus-5-5".to_owned(),
                "anthropic/claude-opus-5".to_owned(),
                "declined (cyber)".to_owned()
            )]
        );
        let t = r.unwrap();
        assert_eq!(t.served.model, "claude-opus-5");
        assert_eq!(
            t.attempts.iter().map(|a| a.outcome).collect::<Vec<_>>(),
            [AttemptOutcome::Refused, AttemptOutcome::Answered]
        );
        // When the recommended model is overloaded too, the configured
        // chain comes next.
        let mut script = vec![(
            200,
            Vec::new(),
            anthropic_refusal(Some("cyber"), Some("claude-opus-5")),
        )];
        script.extend(vec![(529, no_wait(), OVERLOADED.to_owned()); 5]);
        script.push((200, Vec::new(), OPENAI_OK.to_owned()));
        let (r, events, sent) = chain(&[anthropic(&store), openai(&store)], script, &store);
        assert_eq!(sent.len(), 7);
        assert_eq!(
            switches(&events)
                .iter()
                .map(|s| s.1.as_str())
                .collect::<Vec<_>>(),
            ["anthropic/claude-opus-5", "openai/gpt-6.2-sol"]
        );
        assert_eq!(r.unwrap().served.provider, "openai");
    }

    #[test]
    fn unreachable_providers_are_left_out_by_id_and_address() {
        // The rule of the chain on its own (through the client:
        // `unreachable_provider_falls_back_past_its_address`).
        let store = MemoryStore::default();
        let a = anthropic(&store);
        let ruled = vec![(a.id.clone(), Some(a.base_url.clone()))];
        // The same provider, and another id at the same address: no.
        assert!(!may_ask(&with_model(&a, "claude-sonnet-5-6"), &[], &ruled));
        let mut twin = a.clone();
        twin.id = "anthropic-team".to_owned();
        assert!(!may_ask(&twin, &[], &ruled));
        // Another provider, and one on this computer: yes.
        assert!(may_ask(&openai(&store), &[], &ruled));
        let ollama = crate::providers::presets().remove(4).provider;
        assert!(ollama.is_local() && may_ask(&ollama, &[], &ruled));
        // Out of credit leaves out the id only.
        let quota = vec![(a.id.clone(), None)];
        assert!(!may_ask(&with_model(&a, "claude-sonnet-5-6"), &[], &quota));
        assert!(may_ask(&twin, &[], &quota));
        // An entry already asked for the same model is not asked again.
        let tried = vec![(a.id.clone(), a.model.clone())];
        assert!(!may_ask(&a, &tried, &[]));
        assert!(may_ask(&with_model(&a, "claude-sonnet-5-6"), &tried, &[]));
        // What each reason leaves out: unreachable the id and the address,
        // out of credit the id, the others nothing.
        assert_eq!(
            ruled_out_by(&FallbackReason::Network, &a),
            Some((a.id.clone(), Some(a.base_url.clone())))
        );
        assert_eq!(
            ruled_out_by(&FallbackReason::Quota { code: 400 }, &a),
            Some((a.id.clone(), None))
        );
        for other in [
            FallbackReason::RateLimited,
            FallbackReason::Overloaded { code: None },
            FallbackReason::NotFound,
            FallbackReason::Refused { category: None },
        ] {
            assert_eq!(ruled_out_by(&other, &a), None, "{other:?}");
        }
        assert!(FallbackReason::Network.other_provider_only());
        assert!(FallbackReason::Quota { code: 429 }.other_provider_only());
        assert!(!FallbackReason::Overloaded { code: Some(529) }.other_provider_only());
        assert!(!FallbackReason::RateLimited.other_provider_only());
        assert!(!FallbackReason::NotFound.other_provider_only());
    }

    #[test]
    fn a_redirected_provider_turn_names_the_host_and_sends_nothing_there() {
        let store = MemoryStore::default();
        let (a, o) = (anthropic(&store), openai(&store));
        let at = |location: Option<&str>, status: u16| -> Vec<Answer> {
            let headers = location
                .map(|l| vec![("Location".to_owned(), l.to_owned())])
                .unwrap_or_default();
            vec![
                (status, headers, "<html>moved</html>".to_owned()),
                // What a client that followed, retried or fell back would
                // be given next.
                (200, Vec::new(), OPENAI_OK.to_owned()),
                (200, Vec::new(), OK.to_owned()),
            ]
        };
        // Another host, its key in the query: the host alone is named,
        // nothing goes there, and the chain ends with the first provider.
        let (r, events, sent) = chain(
            &[a.clone(), o.clone()],
            at(
                Some("https://elsewhere.example/v1/messages?key=SECRET-IN-LOCATION"),
                302,
            ),
            &store,
        );
        let e = r.unwrap_err();
        let TurnError::Status { code, message } = &e else {
            panic!("expected the redirect's status, got {e:?}");
        };
        assert_eq!(*code, 302);
        assert_eq!(
            message,
            "the provider's address redirects to elsewhere.example; nothing was sent there; \
             correct the provider's address in Preferences"
        );
        assert!(e.to_string().ends_with("(HTTP 302)"), "{e}");
        assert!(!e.to_string().contains("SECRET"), "{e}");
        assert_eq!(sent.len(), 1, "one request, to the provider's own address");
        assert!(sent[0].url.starts_with(&a.base_url), "{}", sent[0].url);
        assert!(switches(&events).is_empty(), "no other model is asked");
        // A relative address (a 307) points at the same host.
        let (r, _, sent) = chain(
            &[a.clone(), o.clone()],
            at(Some("/v2/messages"), 307),
            &store,
        );
        assert_eq!(
            r.unwrap_err(),
            TurnError::Status {
                code: 307,
                message: "the provider's address redirects to another address on \
                          api.anthropic.com; nothing was sent there; correct the provider's \
                          address in Preferences"
                    .to_owned(),
            }
        );
        assert_eq!(sent.len(), 1);
        // No Location at all (a 301): said so, still one request.
        let (r, _, sent) = chain(&[a, o], at(None, 301), &store);
        let e = r.unwrap_err();
        assert!(
            matches!(&e, TurnError::Status { code: 301, message }
                if message.contains("names no address") && message.contains("Preferences")),
            "{e:?}"
        );
        assert_eq!(sent.len(), 1);
    }

    #[test]
    fn fallback_statuses_follow_the_table() {
        let none = |code| FallbackReason::of_status(code, b"{}", "");
        for code in [500, 502, 503, 504, 529] {
            assert_eq!(
                none(code),
                Some(FallbackReason::Overloaded { code: Some(code) })
            );
        }
        assert_eq!(none(429), Some(FallbackReason::RateLimited));
        assert_eq!(none(404), Some(FallbackReason::NotFound));
        for code in [400, 401, 403, 408, 409, 413, 422, 501] {
            assert_eq!(none(code), None, "{code}");
        }
    }

    /// A chained turn that the user stops as soon as a retry is announced:
    /// the result, the switches made and the requests sent.
    fn chain_stopped_at_retry(
        chain: &[Provider],
        script: Vec<Answer>,
        store: &MemoryStore,
    ) -> (Result<Turn, TurnError>, usize, usize) {
        let t = Script(Mutex::new(script), Mutex::new(Vec::new()));
        let helpers = Helpers::default();
        let c = Client {
            transport: &t,
            secrets: store,
            helpers: &helpers,
            env: &MapEnv::empty(),
        };
        let msgs = [Message::user("hi")];
        let cancel = AtomicBool::new(false);
        let mut switched = 0;
        let r = c.turn_chain(
            chain,
            &ChatRequest {
                model: chain.first().map_or("", |p| p.model.as_str()),
                system: "",
                messages: &msgs,
                tools: &[],
                max_output: 100,
                effort: None,
            },
            &cancel,
            &mut |e| {
                if matches!(&e, Event::Notice(n) if n.contains("trying again")) {
                    cancel.store(true, Ordering::Relaxed);
                }
                if matches!(e, Event::Fallback { .. }) {
                    switched += 1;
                }
            },
        );
        let sent = t.1.lock().unwrap().len();
        (r, switched, sent)
    }

    #[test]
    fn stop_during_a_chain_stays_a_stop() {
        let store = MemoryStore::default();
        let (r, switched, sent) = chain_stopped_at_retry(
            &[anthropic(&store), openai(&store)],
            vec![(529, no_wait(), OVERLOADED.to_owned()); 6],
            &store,
        );
        assert_eq!(r.unwrap_err(), TurnError::Cancelled);
        assert_eq!(switched, 0);
        assert_eq!(sent, 1);
        // Stop while the fallback after a decline is retrying: still a
        // stop, not the earlier decline with a notice.
        let mut local = anthropic(&store);
        local.id = "gateway".to_owned();
        local.base_url = "http://127.0.0.1:9".to_owned();
        store
            .set(&crate::secrets::key_name("gateway"), "sk-gateway")
            .unwrap();
        let mut script = vec![(200, Vec::new(), OPENAI_REFUSAL.to_owned())];
        script.extend(vec![(529, no_wait(), OVERLOADED.to_owned()); 5]);
        let (r, switched, sent) = chain_stopped_at_retry(&[openai(&store), local], script, &store);
        assert_eq!(r.unwrap_err(), TurnError::Cancelled);
        assert_eq!(switched, 1);
        assert_eq!(sent, 2);
    }

    /// The text the events showed, put together.
    fn shown_text(events: &[Event]) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Text(s) => Some(s.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn text_in_the_last_open_event_counts_as_shown() {
        no_backoff();
        let store = MemoryStore::default();
        // The answer's only event is not closed with its empty line, and
        // the stream ends there without `response.completed`: the event is
        // read after the stream, and its word is on the screen. The turn
        // is not asked again and no other model takes over (before, it was
        // sent five times and then handed to the fallback, which answered
        // under the word already shown).
        let open = "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hello\"}";
        for body in [open.to_owned(), format!("{open}\n")] {
            let mut script = vec![(200, Vec::new(), body); 5];
            script.push((200, Vec::new(), OK.to_owned()));
            let (r, events, sent) = chain(&[openai(&store), anthropic(&store)], script, &store);
            assert_eq!(sent.len(), 1, "asked once");
            assert!(switches(&events).is_empty(), "{events:?}");
            assert_eq!(
                r.unwrap_err(),
                TurnError::Stream("the answer ended before it was complete".into())
            );
            // The word was shown once (in whatever pieces the stream's
            // scrubbing lets it through).
            assert_eq!(shown_text(&events), "Hello", "{events:?}");
        }
        // The same word in an event that was closed: the same end (this
        // path counted its words before).
        let script = vec![(200, Vec::new(), format!("{open}\n\n")); 2];
        let (r, events, sent) = chain(&[openai(&store), anthropic(&store)], script, &store);
        assert_eq!(sent.len(), 1);
        assert!(switches(&events).is_empty(), "{events:?}");
        assert_eq!(
            r.unwrap_err(),
            TurnError::Stream("the answer ended before it was complete".into())
        );
        // Nothing shown at all (the stream ends before any event): the
        // turn is asked again, and after the retries another model may
        // answer.
        let mut script = vec![(200, Vec::new(), String::new()); 5];
        script.push((200, Vec::new(), OK.to_owned()));
        let (r, events, sent) = chain(&[openai(&store), anthropic(&store)], script, &store);
        assert_eq!(r.unwrap().message.text(), "Hi");
        assert_eq!(sent.len(), 6);
        assert_eq!(switches(&events).len(), 1, "{events:?}");
    }

    /// Binary answers in turn (status and body, in pieces of 7 bytes), and
    /// how many requests were sent.
    struct Binary(Mutex<Vec<(u16, Vec<u8>)>>, Mutex<usize>);

    impl Transport for Binary {
        fn send(
            &self,
            _: &HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            _: &AtomicBool,
        ) -> Result<HttpHead, HttpError> {
            *self.1.lock().unwrap() += 1;
            let (status, body) = self.0.lock().unwrap().remove(0);
            for piece in body.chunks(7) {
                if !sink(piece) {
                    return Err(HttpError::Cancelled);
                }
            }
            Ok(HttpHead {
                status,
                headers: Vec::new(),
            })
        }
    }

    /// The Anthropic stream of "Hi" (`OK`), each event in a message of the
    /// AWS binary event stream.
    fn hi_as_event_stream() -> Vec<Vec<u8>> {
        use crate::eventstream::{Value, encode};
        [
            (
                "message_start",
                r#"{"type":"message_start","message":{"usage":{"input_tokens":5,"output_tokens":1}}}"#,
            ),
            (
                "content_block_start",
                r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
            ),
            (
                "content_block_delta",
                r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}"#,
            ),
            (
                "message_delta",
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}"#,
            ),
        ]
        .iter()
        .map(|(kind, data)| {
            encode(
                &[
                    (":message-type", Value::Str("event".into())),
                    (":event-type", Value::Str((*kind).into())),
                    (":content-type", Value::Str("application/json".into())),
                ],
                data.as_bytes(),
            )
            .unwrap()
        })
        .collect()
    }

    /// One turn of Anthropic read as an event stream, as an entry of a
    /// chain is asked: the answer's text, or the error with what it says
    /// about a fallback; and how many requests were sent.
    #[allow(clippy::type_complexity)]
    fn event_stream_turn(
        answers: Vec<(u16, Vec<u8>)>,
    ) -> (Result<String, (TurnError, Option<FallbackReason>)>, usize) {
        no_backoff();
        let t = Binary(Mutex::new(answers), Mutex::new(0));
        let store = MemoryStore::default();
        let p = anthropic(&store);
        let helpers = Helpers::default();
        let c = Client {
            transport: &t,
            secrets: &store,
            helpers: &helpers,
            env: &MapEnv::empty(),
        };
        let msgs = [Message::user("hi")];
        let r = c.turn_of(
            &p,
            Framing::EventStream,
            &ChatRequest {
                model: "claude-opus-5-5",
                system: "",
                messages: &msgs,
                tools: &[],
                max_output: 100,
                effort: None,
            },
            &AtomicBool::new(false),
            &mut |_| {},
        );
        let sent = *t.1.lock().unwrap();
        (
            r.map(|t| t.message.text()).map_err(|f| (f.error, f.reason)),
            sent,
        )
    }

    #[test]
    fn a_broken_event_stream_says_whether_another_model_may_answer() {
        let whole = || hi_as_event_stream().concat();
        let parts = hi_as_event_stream();
        let before_text = parts[..3].concat().len();
        // Damaged at the first message, on the first try and every retry:
        // nothing was shown, so another model may answer.
        let mut damaged = whole();
        damaged[20] ^= 0x10;
        let (r, sent) = event_stream_turn(vec![(200, damaged); 5]);
        let (error, reason) = r.unwrap_err();
        assert!(
            matches!(&error, TurnError::Stream(why) if why.contains("message at byte 0 is damaged")),
            "{error:?}"
        );
        assert_eq!(reason, Some(FallbackReason::Overloaded { code: None }));
        assert_eq!(sent, 5);
        // Cut off before any word, then a whole answer: tried again.
        let (r, sent) = event_stream_turn(vec![(200, whole()[..10].to_vec()), (200, whole())]);
        assert_eq!(r, Ok("Hi".to_owned()));
        assert_eq!(sent, 2);
        // Cut off before any word every time: another model may answer.
        let (r, sent) = event_stream_turn(vec![(200, whole()[..10].to_vec()); 5]);
        let (error, reason) = r.unwrap_err();
        assert!(
            matches!(&error, TurnError::Stream(why)
                if why.contains("ended inside the event-stream message at byte 0")),
            "{error:?}"
        );
        assert_eq!(reason, Some(FallbackReason::Overloaded { code: None }));
        assert_eq!(sent, 5);
        // Cut off after "Hi" was shown: the turn ends there, asked once,
        // and no other model continues it.
        let mut cut = parts[..3].concat();
        cut.extend(&parts[3][..20]);
        let (r, sent) = event_stream_turn(vec![(200, cut), (200, whole())]);
        let (error, reason) = r.unwrap_err();
        assert!(
            matches!(&error, TurnError::Stream(why)
                if why.contains(&format!("at byte {before_text}: 20 of its"))),
            "{error:?}"
        );
        assert_eq!(reason, None);
        assert_eq!(sent, 1);
        // Damaged after "Hi" was shown: the same.
        let mut late = parts[..3].concat();
        let mut bad = parts[3].clone();
        bad[30] ^= 0x01;
        late.extend(&bad);
        late.extend(vec![0_u8; 4096]);
        let (r, sent) = event_stream_turn(vec![(200, late), (200, whole())]);
        let (error, reason) = r.unwrap_err();
        assert!(
            matches!(&error, TurnError::Stream(why)
                if why.contains(&format!("message at byte {before_text} is damaged"))),
            "{error:?}"
        );
        assert_eq!(reason, None);
        assert_eq!(sent, 1);
    }

    /// Claude on Amazon Bedrock with an API key: the first provider whose
    /// answers arrive as an event stream.
    fn bedrock(store: &MemoryStore) -> Provider {
        let p = crate::providers::presets()
            .into_iter()
            .map(|p| p.provider)
            .find(|p| p.id == "bedrock-claude-key")
            .unwrap();
        store
            .set(&crate::secrets::key_name(&p.id), "bedrock-key")
            .unwrap();
        p
    }

    /// The answer "Hi" as Bedrock streams it for Claude: each event of the
    /// Anthropic stream as base64 in a `chunk` message.
    fn hi_from_bedrock() -> Vec<Vec<u8>> {
        use crate::eventstream::{Value, encode};
        [
            r#"{"type":"message_start","message":{"model":"claude-opus-5-5","usage":{"input_tokens":5,"output_tokens":1}}}"#,
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}"#,
            r#"{"type":"message_stop"}"#,
        ]
        .iter()
        .map(|event| {
            let payload =
                serde_json::json!({"bytes": crate::crypto::b64_encode(event.as_bytes())});
            encode(
                &[
                    (":message-type", Value::Str("event".into())),
                    (":event-type", Value::Str("chunk".into())),
                    (":content-type", Value::Str("application/json".into())),
                ],
                payload.to_string().as_bytes(),
            )
            .unwrap()
        })
        .collect()
    }

    /// One chained turn against binary answers: the result, the events
    /// and how many requests were sent.
    fn chain_of_bytes(
        chain: &[Provider],
        answers: Vec<(u16, Vec<u8>)>,
        store: &MemoryStore,
    ) -> (Result<Turn, TurnError>, Vec<Event>, usize) {
        let t = Binary(Mutex::new(answers), Mutex::new(0));
        let helpers = Helpers::default();
        let c = Client {
            transport: &t,
            secrets: store,
            helpers: &helpers,
            env: &MapEnv::empty(),
        };
        let msgs = [Message::user("hi")];
        let mut events = Vec::new();
        let r = c.turn_chain(
            chain,
            &ChatRequest {
                model: chain.first().map_or("", |p| p.model.as_str()),
                system: "",
                messages: &msgs,
                tools: &[],
                max_output: 100,
                effort: None,
            },
            &AtomicBool::new(false),
            &mut |e| events.push(e),
        );
        let sent = *t.1.lock().unwrap();
        (r, events, sent)
    }

    #[test]
    fn an_event_stream_entry_of_a_chain_falls_back_only_before_any_word() {
        no_backoff();
        let store = MemoryStore::default();
        let primary = bedrock(&store);
        assert_eq!(providers::framing(&primary), Framing::EventStream);
        let fallback = anthropic(&store);
        assert_eq!(providers::framing(&fallback), Framing::Sse);
        let whole = || hi_from_bedrock().concat();
        let sse = || OK.as_bytes().to_vec();
        // The primary answers whole: read as an event stream, no switch.
        let (r, events, sent) = chain_of_bytes(
            &[primary.clone(), fallback.clone()],
            vec![(200, whole())],
            &store,
        );
        assert_eq!(r.unwrap().message.text(), "Hi");
        assert_eq!(sent, 1);
        assert!(switches(&events).is_empty(), "{events:?}");
        // Its stream is damaged at the first message, on the first try and
        // every retry: nothing was shown, so the next entry is asked, and
        // that one is read as server-sent events.
        let mut damaged = whole();
        damaged[20] ^= 0x10;
        let mut answers = vec![(200, damaged); 5];
        answers.push((200, sse()));
        let (r, events, sent) =
            chain_of_bytes(&[primary.clone(), fallback.clone()], answers, &store);
        assert_eq!(r.unwrap().message.text(), "Hi");
        assert_eq!(sent, 6);
        let switched = switches(&events);
        assert_eq!(switched.len(), 1, "{events:?}");
        assert!(
            switched[0].0.starts_with("bedrock-claude-key/"),
            "{switched:?}"
        );
        assert!(switched[0].1.starts_with("anthropic/"), "{switched:?}");
        // Cut off after "Hi" was shown: the turn ends there, and the next
        // entry is not asked.
        let parts = hi_from_bedrock();
        let mut cut = parts[..3].concat();
        cut.extend(&parts[3][..20]);
        let (r, events, sent) =
            chain_of_bytes(&[primary, fallback], vec![(200, cut), (200, sse())], &store);
        assert!(matches!(r, Err(TurnError::Stream(_))), "{r:?}");
        assert_eq!(sent, 1);
        assert!(switches(&events).is_empty(), "{events:?}");
        assert_eq!(shown_text(&events), "Hi", "{events:?}");
    }

    #[test]
    fn unreachable_provider_falls_back_past_its_address() {
        no_backoff();
        let store = MemoryStore::default();
        let a = anthropic(&store);
        // Another id at the same address cannot be reached either.
        let mut twin = a.clone();
        twin.id = "anthropic-team".to_owned();
        store
            .set(&crate::secrets::key_name("anthropic-team"), "sk-team")
            .unwrap();
        // The connection drops on the first try and every retry.
        let mut script = vec![(0, Vec::new(), String::new()); 5];
        script.push((200, Vec::new(), OPENAI_OK.to_owned()));
        let (r, events, sent) = chain(
            &[
                a.clone(),
                with_model(&a, "claude-sonnet-5-6"),
                twin,
                openai(&store),
            ],
            script,
            &store,
        );
        assert_eq!(sent.len(), 6);
        assert!(sent[..5].iter().all(|r| r.url.ends_with("/v1/messages")));
        assert!(sent[5].url.ends_with("/responses"), "{}", sent[5].url);
        assert_eq!(
            switches(&events),
            [(
                "anthropic/claude-opus-5-5".to_owned(),
                "openai/gpt-6.2-sol".to_owned(),
                "could not be reached".to_owned()
            )]
        );
        let t = r.unwrap();
        assert_eq!(t.served.provider, "openai");
        assert_eq!(
            t.attempts.iter().map(|a| a.outcome).collect::<Vec<_>>(),
            [AttemptOutcome::Failed, AttemptOutcome::Answered]
        );
        // With only that address behind it, the error stands.
        let (r, events, sent) = chain(
            &[a.clone(), with_model(&a, "claude-sonnet-5-6")],
            vec![(0, Vec::new(), String::new()); 6],
            &store,
        );
        assert_eq!(sent.len(), 5);
        assert!(switches(&events).is_empty());
        assert_eq!(
            r.unwrap_err(),
            TurnError::Network("connection reset".into())
        );
    }

    #[test]
    fn an_unresolved_name_is_retried_once() {
        no_backoff();
        let store = MemoryStore::default();
        // The name never resolves: asked twice (one retry), then offline,
        // with the host alone and the words that say what to do.
        let (r, events, sent) = chain(
            &[anthropic(&store)],
            vec![(1, Vec::new(), String::new()); 6],
            &store,
        );
        assert_eq!(sent.len(), 1 + NO_NAME_RETRIES as usize);
        assert_eq!(sent.len(), 2);
        let e = r.unwrap_err();
        assert_eq!(
            e,
            TurnError::Offline {
                host: "api.anthropic.com".to_owned(),
                why: Reach::NoName
            }
        );
        assert_eq!(
            e.to_string(),
            "cannot reach api.anthropic.com: the name does not resolve; check the network \
             connection or the proxy; providers on this computer still work"
        );
        let retries: Vec<&Event> = events
            .iter()
            .filter(|e| matches!(e, Event::Notice(n) if n.contains("trying again")))
            .collect();
        assert_eq!(
            retries,
            [&Event::Notice(
                "cannot reach api.anthropic.com: the name does not resolve; trying again"
                    .to_owned()
            )]
        );
        // The second try resolves: the answer comes.
        let (r, _, sent) = chain(
            &[anthropic(&store)],
            vec![
                (1, Vec::new(), String::new()),
                (200, Vec::new(), OK.to_owned()),
            ],
            &store,
        );
        assert_eq!(sent.len(), 2);
        assert_eq!(r.unwrap().message.text(), "Hi");
        // The other reasons are tried again as often as a dropped
        // connection (1 + MAX_RETRIES).
        for (status, why) in &UNREACHABLE[1..] {
            let (r, _, sent) = chain(
                &[anthropic(&store)],
                vec![(*status, Vec::new(), String::new()); 6],
                &store,
            );
            assert_eq!(sent.len(), 1 + MAX_RETRIES as usize, "{why:?}");
            assert_eq!(
                r.unwrap_err(),
                TurnError::Offline {
                    host: "api.anthropic.com".to_owned(),
                    why: *why
                }
            );
        }
    }

    #[test]
    fn offline_falls_back_to_another_provider_only() {
        // `TurnError::Offline` is `FallbackReason::Network`: "only to a
        // different provider, or a local one". The same provider's other
        // model and another id at the same address are skipped; another
        // provider, and one on this computer, are asked.
        no_backoff();
        let store = MemoryStore::default();
        let a = anthropic(&store);
        let mut twin = a.clone();
        twin.id = "anthropic-team".to_owned();
        store
            .set(&crate::secrets::key_name("anthropic-team"), "sk-team")
            .unwrap();
        for (status, why) in UNREACHABLE {
            let tries = if why == Reach::NoName {
                1 + NO_NAME_RETRIES
            } else {
                1 + MAX_RETRIES
            } as usize;
            let mut script = vec![(status, Vec::new(), String::new()); tries];
            script.push((200, Vec::new(), OPENAI_OK.to_owned()));
            let (r, events, sent) = chain(
                &[
                    a.clone(),
                    with_model(&a, "claude-sonnet-5-6"),
                    twin.clone(),
                    openai(&store),
                ],
                script,
                &store,
            );
            assert_eq!(sent.len(), tries + 1, "{why:?}");
            assert!(sent[tries].url.ends_with("/responses"), "{why:?}");
            assert_eq!(
                switches(&events),
                [(
                    "anthropic/claude-opus-5-5".to_owned(),
                    "openai/gpt-6.2-sol".to_owned(),
                    "could not be reached".to_owned()
                )],
                "{why:?}"
            );
            let t = r.unwrap();
            assert_eq!(t.served.provider, "openai");
            assert_eq!(
                t.attempts.iter().map(|a| a.outcome).collect::<Vec<_>>(),
                [AttemptOutcome::Failed, AttemptOutcome::Answered]
            );
        }
        // A provider on this computer is another provider: asked.
        let mut local = crate::providers::presets()
            .into_iter()
            .find(|x| x.provider.id == "ollama")
            .unwrap()
            .provider;
        local.base_url = "http://127.0.0.1:11434/v1".to_owned();
        let mut script = vec![(2, Vec::new(), String::new()); 1 + MAX_RETRIES as usize];
        script.push((
            200,
            Vec::new(),
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hi here\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
                .to_owned(),
        ));
        let (r, events, sent) = chain(&[a.clone(), local], script, &store);
        assert!(
            sent.last()
                .unwrap()
                .url
                .starts_with("http://127.0.0.1:11434/")
        );
        assert_eq!(switches(&events)[0].1, "ollama/qwen3");
        assert_eq!(r.unwrap().served.provider, "ollama");
        // With only the same provider behind it, the offline error stands.
        let (r, events, sent) = chain(
            &[a.clone(), with_model(&a, "claude-sonnet-5-6")],
            vec![(1, Vec::new(), String::new()); 6],
            &store,
        );
        assert_eq!(sent.len(), 2);
        assert!(switches(&events).is_empty());
        assert!(
            matches!(
                r,
                Err(TurnError::Offline {
                    why: Reach::NoName,
                    ..
                })
            ),
            "{r:?}"
        );
    }

    #[test]
    fn a_stop_while_unreachable_stays_a_stop() {
        // Stop pressed while a retry after "cannot reach" is announced:
        // Cancelled, never Offline, and no fallback is asked.
        let store = MemoryStore::default();
        for (status, why) in UNREACHABLE {
            let (r, switched, sent) = chain_stopped_at_retry(
                &[anthropic(&store), openai(&store)],
                vec![(status, Vec::new(), String::new()); 6],
                &store,
            );
            assert_eq!(r.unwrap_err(), TurnError::Cancelled, "{why:?}");
            assert_eq!(switched, 0);
            assert_eq!(sent, 1);
        }
        // A transport that reports "cannot reach" after Stop was pressed
        // (the stop broke its wait): still a stop.
        struct StoppedThenUnreachable;
        impl Transport for StoppedThenUnreachable {
            fn send(
                &self,
                _: &HttpRequest,
                _: &mut dyn FnMut(&[u8]) -> bool,
                cancel: &AtomicBool,
            ) -> Result<HttpHead, HttpError> {
                cancel.store(true, Ordering::Relaxed);
                Err(HttpError::Unreachable {
                    host: "api.anthropic.com".to_owned(),
                    why: Reach::TimedOut,
                })
            }
        }
        let helpers = Helpers::default();
        let c = Client {
            transport: &StoppedThenUnreachable,
            secrets: &store,
            helpers: &helpers,
            env: &MapEnv::empty(),
        };
        let msgs = [Message::user("hi")];
        let mut events = Vec::new();
        let r = c.turn_chain(
            &[anthropic(&store), openai(&store)],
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
        assert_eq!(r.unwrap_err(), TurnError::Cancelled);
        assert!(switches(&events).is_empty());
    }

    #[test]
    fn an_offline_error_names_the_host_alone_and_hides_secrets() {
        no_backoff();
        let store = MemoryStore::default();
        // An address with a key in its query: the error names the host,
        // never the path or the query.
        let mut p = anthropic(&store);
        p.base_url = "https://gw.example.com/proxy?key=SECRET-IN-QUERY".to_owned();
        let (r, _, sent) = chain(&[p], vec![(2, Vec::new(), String::new()); 6], &store);
        assert!(sent[0].url.contains("SECRET-IN-QUERY"));
        let e = r.unwrap_err();
        assert_eq!(
            e,
            TurnError::Offline {
                host: "gw.example.com".to_owned(),
                why: Reach::NoConnection
            }
        );
        assert!(!e.to_string().contains("SECRET"), "{e}");
        // A key registered by the sign-in step is scrubbed from the host
        // too (a provider address that holds it, say).
        let key = "osk-offline-host-9f8e7d6c5b4a-planted";
        let mut p = anthropic(&store);
        store.set(&crate::secrets::key_name(&p.id), key).unwrap();
        p.base_url = format!("https://{key}.example.com");
        let (r, _, _) = chain(&[p], vec![(3, Vec::new(), String::new()); 6], &store);
        let e = r.unwrap_err();
        assert!(
            matches!(
                e,
                TurnError::Offline {
                    why: Reach::TimedOut,
                    ..
                }
            ),
            "{e:?}"
        );
        assert!(!format!("{e:?}").contains(key), "{e:?}");
        assert!(!e.to_string().contains(key), "{e}");
    }

    /// An "overloaded" error inside an Anthropic stream.
    const STREAM_OVERLOADED: &str = "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n";

    #[test]
    fn overload_in_the_stream_falls_back_only_before_text() {
        no_backoff();
        let store = MemoryStore::default();
        let mut script = vec![(200, Vec::new(), STREAM_OVERLOADED.to_owned()); 5];
        script.push((200, Vec::new(), OPENAI_OK.to_owned()));
        let (r, events, sent) = chain(&[anthropic(&store), openai(&store)], script, &store);
        // The primary's own retries first, then OpenAI.
        assert_eq!(sent.len(), 6);
        assert!(sent[5].url.ends_with("/responses"), "{}", sent[5].url);
        assert_eq!(
            switches(&events),
            [(
                "anthropic/claude-opus-5-5".to_owned(),
                "openai/gpt-6.2-sol".to_owned(),
                "broke off (overloaded or a server error in the stream)".to_owned()
            )]
        );
        assert_eq!(r.unwrap().served.provider, "openai");
        // Once text was shown, the break is neither retried nor sent to
        // another model: the shown words are not taken back.
        let before_end = OK.split("event: message_delta").next().unwrap();
        let (r, events, sent) = chain(
            &[anthropic(&store), openai(&store)],
            vec![
                (200, Vec::new(), format!("{before_end}{STREAM_OVERLOADED}")),
                (200, Vec::new(), OPENAI_OK.to_owned()),
            ],
            &store,
        );
        assert_eq!(sent.len(), 1);
        assert!(switches(&events).is_empty());
        assert!(
            events
                .iter()
                .any(|e| matches!(e, Event::Text(t) if t == "Hi"))
        );
        assert_eq!(r.unwrap_err(), TurnError::Stream("Overloaded".into()));
    }

    #[test]
    fn quota_covers_chatgpt_usage_limit() {
        // OpenAI's Sign in with ChatGPT guide: a 429 with the code
        // `subscription_sharing_usage_limit_exceeded` means "Pause new
        // requests"; the existing `usage_limit_exceeded` keyword covers it,
        // so it is not retried.
        assert!(quota(
            br#"{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}"#
        ));
        assert!(!quota(br#"{"error":{"code":"rate_limit_exceeded"}}"#));
    }

    #[test]
    fn backoff_is_one_two_four_eight_seconds() {
        let secs: Vec<u64> = (0..MAX_RETRIES).map(|a| backoff(a).as_secs()).collect();
        assert_eq!(secs, [1, 2, 4, 8]);
        no_backoff();
        assert_eq!(backoff(3), Duration::ZERO);
    }
}
