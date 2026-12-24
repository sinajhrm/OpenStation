//! The Streamable HTTP form of [`Conn`]: [`HttpConn`].
//!
//! The crate has no HTTP client of its own. The application hands over a
//! [`Poster`] (over its own transport, under its own rules for what may
//! reach the network), and `HttpConn` speaks MCP through it: every
//! message is one POST to the server's address, and the answer comes back
//! as one JSON object or as an event stream.
//!
//! What it does for each generation:
//!
//! - **2026-07-28**: each request carries `MCP-Protocol-Version`,
//!   `Mcp-Method` and, for `tools/call`, `resources/read` and
//!   `prompts/get`, `Mcp-Name`, in base64 sentinel form
//!   (`=?base64?…?=`) when the value cannot travel as it is. Tools whose
//!   schema marks parameters with `x-mcp-header` get them mirrored as
//!   `Mcp-Param-{name}` headers; a tool whose marks break the rules is
//!   left out of the list. There are no sessions. A stream that breaks
//!   before the answer loses the request: it is sent once more with a new
//!   id. Closing the stream is how a request is cancelled.
//! - **2025**: the `Mcp-Session-Id` the server gives with its answer to
//!   `initialize` and the agreed `MCP-Protocol-Version` go with every
//!   later message. A 404 to a message that carried the session means the
//!   server forgot it: the handshake is done again once and the message
//!   sent again. A server may close a stream after an event with an id;
//!   the rest is then asked for with a GET and `Last-Event-ID`, never by
//!   sending the request again (a tool must not run twice). Answers to
//!   the server's questions and cancellations are POSTs of their own.
//!   Closing sends DELETE with the session.
//! - **Which generation**: the answer to the first POST, `server/discover`,
//!   decides (an OpenStation reading of the 2026-07-28 rules): a
//!   description of the server, or a 400 whose JSON-RPC error is
//!   "unsupported protocol version", "header mismatch" or "missing
//!   capability", is a 2026 server; anything else (another error, a 200
//!   carrying an error, a 404 or 405, a body that is not JSON) is a 2025
//!   server, and the client falls back to `initialize`.
//!
//! [`Conn::send`] never waits for the server: messages are posted by a
//! thread of the connection's own, one after the other, and each request
//! reads its answer on a thread of its own, so the client's time limit
//! and stop flag work while a server is slow.

use super::{ClientError, Conn, ServerTool, TAIL_LINES, sse};
use crate::rpc::{self, Incoming};
use crate::{LEGACY, b64, code, meta};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How the application sends HTTP requests for the client.
///
/// Every call streams the answer's body to `on_data` piece by piece as it
/// arrives (returning `false` stops reading); the status and the headers
/// come back when the body has ended or reading stopped. `cancel` is the
/// connection's: when it is set the request should end soon (closing the
/// stream), and what it returns is not looked at.
///
/// A transport may instead return an error once the body has begun: when
/// `on_data` returned `false` (the answer was read, or the body is too
/// long) and when the body broke off. `ai_core::http::Transport::send`
/// does both (`HttpError::Cancelled`, and an error for a broken body).
/// The connection copes: what was read before still counts (an answer is
/// used, a stream that broke before the answer is sent again or resumed),
/// and only an error before any byte of the body ends the request. The
/// status and headers are then unknown, so a `Poster` should return them
/// whenever it has them; without them a 2025 server's `Mcp-Session-Id`
/// on the answer to `initialize` is lost (the connection says so in
/// [`Conn::output_tail`]).
pub trait Poster: Send + Sync {
    /// POST `body` to `url` with `headers`.
    ///
    /// # Errors
    /// No answer (the server cannot be reached, the request was stopped):
    /// the reason, in words for the user.
    fn post(
        &self,
        url: &str,
        headers: &[(String, String)],
        body: &[u8],
        on_data: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &AtomicBool,
    ) -> Result<(u16, Vec<(String, String)>), String>;

    /// GET `url` with `headers` (a 2025 server's stream asked for again).
    ///
    /// # Errors
    /// As [`Poster::post`].
    fn get(
        &self,
        url: &str,
        headers: &[(String, String)],
        on_data: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &AtomicBool,
    ) -> Result<(u16, Vec<(String, String)>), String>;

    /// DELETE `url` with `headers` (ending a 2025 session); the status.
    ///
    /// # Errors
    /// As [`Poster::post`].
    fn delete(&self, url: &str, headers: &[(String, String)]) -> Result<u16, String>;
}

/// Both answer forms a client must take (2025-11-25 and 2026-07-28).
const ACCEPT_BOTH: &str = "application/json, text/event-stream";
/// The version header.
const VERSION_HEADER: &str = "MCP-Protocol-Version";
/// The 2025 session header.
const SESSION_HEADER: &str = "Mcp-Session-Id";
/// The headers this connection sets itself; the caller's own headers of
/// these names are left out.
const OWN_HEADERS: [&str; 8] = [
    "Accept",
    "Content-Type",
    VERSION_HEADER,
    SESSION_HEADER,
    "Mcp-Method",
    "Mcp-Name",
    "Last-Event-ID",
    "Content-Length",
];
/// Mirrored parameters are sent as `Mcp-Param-{name}`.
const PARAM_PREFIX: &str = "Mcp-Param-";
/// Longest answer body read (bytes), the same as the stdio side reads.
const MAX_BODY: usize = 32 * 1024 * 1024;
/// Bytes of a body kept to quote in an error.
const QUOTE_BYTES: usize = 2048;
/// Characters of a body quoted in an error.
const QUOTE_CHARS: usize = 300;
/// Messages that may wait to be posted. More than that waiting means the
/// server is not taking them, and sending fails.
const OUT_QUEUE: usize = 64;
/// How long closing waits for the DELETE to be answered.
const GRACE: Duration = Duration::from_secs(2);
/// How long to wait before asking for the rest of a stream when the
/// server gave no `retry` (the event-stream standard's usual default).
/// An OpenStation choice.
const DEFAULT_RETRY_MS: u64 = 1_000;
/// The longest `retry` honoured. An OpenStation choice: a server asking
/// for longer still gets an answer within the call's time limit.
const MAX_RETRY_MS: u64 = 60_000;
/// How many times the rest of a broken stream is asked for.
const RESUME_TRIES: usize = 3;
/// How often a wait looks at the stop flag.
const POLL: Duration = Duration::from_millis(50);
/// The largest integer JavaScript holds exactly (2^53 - 1).
const SAFE_INTEGER: u64 = (1 << 53) - 1;

/// A header value as it may travel: as it is when it is visible ASCII,
/// spaces and tabs with none at either end, otherwise (and when it looks
/// like the encoded form itself) as `=?base64?…?=` (2026-07-28 Streamable
/// HTTP).
#[must_use]
pub(crate) fn header_value(value: &str) -> String {
    let plain = value
        .bytes()
        .all(|b| b == b'\t' || (0x20..=0x7e).contains(&b));
    let edges = value.starts_with([' ', '\t']) || value.ends_with([' ', '\t']);
    let lower = value.to_ascii_lowercase();
    let looks_encoded = lower.starts_with("=?base64?") && lower.ends_with("?=");
    if plain && !edges && !looks_encoded {
        value.to_owned()
    } else {
        format!("=?base64?{}?=", b64::encode(value.as_bytes()))
    }
}

/// A parameter mirrored into a header.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mirror {
    /// The `x-mcp-header` name (the header is `Mcp-Param-{header}`).
    header: String,
    /// The property names from the arguments' root to the parameter.
    path: Vec<String>,
}

/// A character of an HTTP field name (`tchar`, RFC 9110 §5.6.2).
fn is_tchar(c: char) -> bool {
    c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c)
}

/// The mirrored parameters of a tool's input schema.
///
/// # Errors
/// Why the `x-mcp-header` marks break the 2026-07-28 rules: empty, not a
/// header name, on a parameter that is not a string, integer or boolean,
/// used twice (case ignored), or not reached from the root through
/// `properties` alone.
fn mirrors_of(schema: &Value) -> Result<Vec<Mirror>, String> {
    let mut out = Vec::new();
    walk(schema, &mut Vec::new(), true, &mut out)?;
    for (i, m) in out.iter().enumerate() {
        if out[..i]
            .iter()
            .any(|o| o.header.eq_ignore_ascii_case(&m.header))
        {
            return Err(format!("the header name {} is used twice", m.header));
        }
    }
    Ok(out)
}

/// Look through one schema object. `reach`: it is reached from the root
/// through `properties` alone.
fn walk(
    node: &Value,
    path: &mut Vec<String>,
    reach: bool,
    out: &mut Vec<Mirror>,
) -> Result<(), String> {
    let obj = match node {
        Value::Object(obj) => obj,
        Value::Array(items) => {
            for item in items {
                walk(item, path, false, out)?;
            }
            return Ok(());
        }
        _ => return Ok(()),
    };
    for (key, value) in obj {
        match key.as_str() {
            "x-mcp-header" => out.push(mirror(obj, value, path, reach)?),
            "properties" => {
                if let Some(props) = value.as_object() {
                    for (name, sub) in props {
                        path.push(name.clone());
                        walk(sub, path, reach, out)?;
                        path.pop();
                    }
                }
            }
            // Values, not schemas.
            "enum" | "const" | "default" | "examples" => {}
            // Maps of named schemas, never reached through properties.
            "$defs" | "definitions" | "patternProperties" | "dependentSchemas" => {
                if let Some(map) = value.as_object() {
                    for sub in map.values() {
                        walk(sub, path, false, out)?;
                    }
                }
            }
            // items, anyOf, oneOf, allOf, not, if/then/else,
            // additionalProperties …: schemas, but not statically
            // reachable.
            _ => walk(value, path, false, out)?,
        }
    }
    Ok(())
}

/// One `x-mcp-header` mark, checked.
fn mirror(
    schema: &Map<String, Value>,
    value: &Value,
    path: &[String],
    reach: bool,
) -> Result<Mirror, String> {
    let at = if path.is_empty() {
        "the schema's root".to_owned()
    } else {
        format!("the parameter {}", path.join("."))
    };
    if !reach || path.is_empty() {
        return Err(format!(
            "an x-mcp-header mark at {at} is not reached from the root through properties alone"
        ));
    }
    let Some(header) = value.as_str() else {
        return Err(format!("the x-mcp-header mark of {at} is not text"));
    };
    if header.is_empty() {
        return Err(format!("the x-mcp-header mark of {at} is empty"));
    }
    if !header.chars().all(is_tchar) {
        return Err(format!(
            "the x-mcp-header mark of {at} is not a header name: {header:?}"
        ));
    }
    // ASSUMPTION: the parameter's `type` must be exactly one of the three
    // names. A list of types (["string", "null"]) or no type is refused,
    // as the rule names primitive types and nothing else.
    let kind = schema.get("type").and_then(Value::as_str).unwrap_or("");
    if !matches!(kind, "string" | "integer" | "boolean") {
        let kind = if kind.is_empty() {
            "an untyped".to_owned()
        } else {
            format!("a {kind}")
        };
        return Err(format!(
            "the x-mcp-header mark of {at} is on {kind} parameter; only string, integer and boolean parameters may be mirrored"
        ));
    }
    Ok(Mirror {
        header: header.to_owned(),
        path: path.to_vec(),
    })
}

/// The header value of a mirrored parameter; `None` (no header) when the
/// argument is absent, `null` or not a value a header can carry.
fn mirror_value(args: &Map<String, Value>, path: &[String]) -> Option<String> {
    let (last, parents) = path.split_last()?;
    let mut at = args;
    for p in parents {
        at = at.get(p)?.as_object()?;
    }
    match at.get(last)? {
        Value::String(s) => Some(header_value(s)),
        Value::Bool(b) => Some(b.to_string()),
        // ASSUMPTION: an integer outside JavaScript's safe range, or a
        // number with a fraction, is not mirrored (the rules allow only
        // safe integers; the arguments still carry the value).
        Value::Number(n) => n
            .as_i64()
            .filter(|i| i.unsigned_abs() <= SAFE_INTEGER)
            .map(|i| i.to_string())
            .or_else(|| {
                n.as_u64()
                    .filter(|u| *u <= SAFE_INTEGER)
                    .map(|u| u.to_string())
            }),
        _ => None,
    }
}

/// A header's value in an answer (names ignore case).
fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// The text of a body, short and on one line, for an error.
fn quote(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let line: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = line.chars().take(QUOTE_CHARS).collect();
    if line.chars().count() > QUOTE_CHARS {
        out.push('…');
    }
    out
}

/// What the connection's threads tell the client.
enum Arrival {
    /// A message from the server.
    Message(Incoming),
    /// A request failed without an answer from the server.
    Failed {
        /// The request's id, as the client sent it.
        id: Value,
        error: ClientError,
    },
}

/// What the 2025 handshake left, and what the tool list said.
#[derive(Debug, Default)]
struct State {
    /// The session the server gave (2025).
    session: Option<String>,
    /// The version agreed by `initialize` (2025).
    version: Option<String>,
    /// The parameters of the client's `initialize`, to do it again when
    /// the server forgets the session.
    hello: Option<Value>,
    /// The mirrored parameters of each tool, by its name.
    mirrors: HashMap<String, Vec<Mirror>>,
}

/// What the connection and its threads share.
struct Shared {
    poster: Arc<dyn Poster>,
    url: String,
    /// The caller's own headers (sign-in, the user's extra headers).
    extra: Vec<(String, String)>,
    state: Mutex<State>,
    arrivals: Sender<Arrival>,
    /// Notes for the user (what the server did not take, events that were
    /// not messages), newest last.
    notes: Mutex<VecDeque<String>>,
    /// The ids of requests the connection sends by itself.
    own_ids: AtomicU64,
    /// The connection is closed or dropped: POSTs still going end.
    closing: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn note(&self, text: String) {
        let mut notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        if notes.len() == TAIL_LINES {
            notes.pop_front();
        }
        notes.push_back(text);
    }

    fn push(&self, arrival: Arrival) {
        // Nobody listening means the connection is gone; nothing to do.
        let _ = self.arrivals.send(arrival);
    }

    /// An id for a request the connection sends by itself (a new
    /// handshake, a request sent again); never one of the client's, which
    /// are numbers.
    fn own_id(&self) -> Value {
        let n = self.own_ids.fetch_add(1, Ordering::Relaxed) + 1;
        json!(format!("openstation-{n}"))
    }

    /// The caller's headers without the ones this connection sets.
    fn base_headers(&self) -> Vec<(String, String)> {
        self.extra
            .iter()
            .filter(|(k, _)| {
                !OWN_HEADERS.iter().any(|o| o.eq_ignore_ascii_case(k))
                    && !k
                        .to_ascii_lowercase()
                        .starts_with(&PARAM_PREFIX.to_ascii_lowercase())
            })
            .cloned()
            .collect()
    }

    /// The headers of a POST of `msg`.
    fn headers(&self, msg: &Value) -> Vec<(String, String)> {
        let mut h = self.base_headers();
        h.push(("Accept".to_owned(), ACCEPT_BOTH.to_owned()));
        h.push(("Content-Type".to_owned(), "application/json".to_owned()));
        let method = msg.get("method").and_then(Value::as_str);
        let params = msg.get("params");
        let modern = params
            .and_then(|p| p.get("_meta"))
            .and_then(|m| m.get(meta::VERSION))
            .and_then(Value::as_str);
        if let Some(version) = modern {
            h.push((VERSION_HEADER.to_owned(), version.to_owned()));
            let Some(method) = method else { return h };
            h.push(("Mcp-Method".to_owned(), method.to_owned()));
            if matches!(method, "tools/call" | "resources/read" | "prompts/get")
                && let Some(name) = params
                    .and_then(|p| p.get("name").or_else(|| p.get("uri")))
                    .and_then(Value::as_str)
            {
                h.push(("Mcp-Name".to_owned(), header_value(name)));
                let args = params
                    .and_then(|p| p.get("arguments"))
                    .and_then(Value::as_object);
                if method == "tools/call"
                    && let Some(args) = args
                {
                    let state = self.lock();
                    for m in state.mirrors.get(name).into_iter().flatten() {
                        if let Some(v) = mirror_value(args, &m.path) {
                            h.push((format!("{PARAM_PREFIX}{}", m.header), v));
                        }
                    }
                }
            }
        } else if method != Some("initialize") {
            let state = self.lock();
            if let Some(v) = &state.version {
                h.push((VERSION_HEADER.to_owned(), v.clone()));
            }
            if let Some(s) = &state.session {
                h.push((SESSION_HEADER.to_owned(), s.clone()));
            }
        }
        h
    }

    /// POST a notification, or an answer to the server's question; the
    /// server takes it with 202 and no body.
    ///
    /// # Errors
    /// It was not taken.
    fn post_alone(&self, msg: &Value) -> Result<(), ClientError> {
        let body = serde_json::to_vec(msg)
            .map_err(|e| ClientError::Io(format!("the message could not be written: {e}")))?;
        let mut kept = Vec::new();
        let (status, _) = self
            .poster
            .post(
                &self.url,
                &self.headers(msg),
                &body,
                &mut |chunk| {
                    if kept.len() < QUOTE_BYTES {
                        kept.extend_from_slice(chunk);
                    }
                    true
                },
                &self.closing,
            )
            .map_err(ClientError::Io)?;
        if (200..300).contains(&status) {
            Ok(())
        } else {
            Err(ClientError::Http {
                status,
                said: quote(&kept),
            })
        }
    }
}

/// A request on its way, as the thread that posts it sees it.
struct Job {
    msg: Value,
    /// Its id, as the client sent it.
    id: Value,
    method: String,
    /// Sent in the 2026-07-28 way (its `_meta` names the version).
    modern: bool,
    cancel: Arc<AtomicBool>,
}

/// What the posting thread does next, in order.
enum Work {
    /// Start a request (its answer is read on a thread of its own).
    Request(Job),
    /// Post a notification or an answer to the server's question.
    Alone {
        msg: Value,
        /// For an answer: the request that waited on it when it was
        /// handed over, which fails when the answer is not taken.
        waiting: Option<Value>,
    },
    /// End the 2025 session, then say so.
    Close(Sender<()>),
}

/// How a request ended.
enum Outcome {
    /// The server's answer.
    Answer(Result<Value, Value>),
    /// No answer.
    Failed(ClientError),
    /// The request was stopped or given up; nobody waits for it.
    Quiet,
}

/// How an answer's body is being read.
enum Body {
    /// Nothing but blanks yet.
    Unknown,
    /// One JSON object, read whole.
    Json(Vec<u8>),
    /// An event stream, read as it comes.
    Stream(sse::Parser),
}

/// Reads one answer: the client's messages go on as they arrive, the
/// answer to the request is kept.
struct Reader<'a> {
    sh: &'a Shared,
    /// The id the request went out with.
    wire_id: Value,
    body: Body,
    /// The start of the body, to quote.
    kept: Vec<u8>,
    answer: Option<Result<Value, Value>>,
    /// An error object with no id, or another (in a JSON body).
    stray: Option<Value>,
    too_big: bool,
}

impl<'a> Reader<'a> {
    fn new(sh: &'a Shared, wire_id: Value) -> Self {
        Self {
            sh,
            wire_id,
            body: Body::Unknown,
            kept: Vec::new(),
            answer: None,
            stray: None,
            too_big: false,
        }
    }

    /// One piece of the body; `false`: stop reading (the answer is
    /// here, or the body is too long).
    ///
    /// ASSUMPTION: the answer's head (status, content type) is known only
    /// when the body has ended, so the form is told from the first
    /// character: `{` (or `[`) is JSON, anything else an event stream,
    /// read as it arrives so the server's questions reach the user while
    /// the request stays open.
    fn feed(&mut self, chunk: &[u8]) -> bool {
        if self.answer.is_some() || self.too_big {
            return false;
        }
        if self.kept.len() < QUOTE_BYTES {
            let room = QUOTE_BYTES - self.kept.len();
            self.kept.extend_from_slice(&chunk[..chunk.len().min(room)]);
        }
        let mut chunk = chunk;
        if matches!(self.body, Body::Unknown) {
            let Some(i) = chunk.iter().position(|b| !b.is_ascii_whitespace()) else {
                return true;
            };
            self.body = if matches!(chunk[i], b'{' | b'[') {
                Body::Json(Vec::new())
            } else {
                Body::Stream(sse::Parser::default())
            };
            chunk = &chunk[i..];
        }
        let events = match &mut self.body {
            Body::Json(buf) => {
                if buf.len() + chunk.len() > MAX_BODY {
                    self.too_big = true;
                    return false;
                }
                buf.extend_from_slice(chunk);
                return true;
            }
            Body::Stream(parser) => parser.feed(chunk),
            Body::Unknown => return true,
        };
        for event in events {
            self.event(&event.data);
            if self.answer.is_some() {
                return false;
            }
        }
        true
    }

    fn event(&mut self, data: &str) {
        // An event without data primes the stream with an id.
        if data.trim().is_empty() {
            return;
        }
        match rpc::parse(data) {
            Ok(msg) => self.message(msg),
            Err(_) => self.sh.note(format!(
                "(an event that is not an MCP message) {}",
                quote(data.as_bytes())
            )),
        }
    }

    fn message(&mut self, msg: Incoming) {
        match msg {
            Incoming::Response { id, outcome } if id == self.wire_id => self.answer = Some(outcome),
            other => self.sh.push(Arrival::Message(other)),
        }
    }

    /// The body has ended: read a JSON body.
    fn finish(&mut self) {
        let Body::Json(buf) = &self.body else { return };
        if self.answer.is_some() || self.too_big {
            return;
        }
        let Ok(value) = serde_json::from_slice::<Value>(buf) else {
            return;
        };
        match rpc::from_value(value) {
            Ok(Incoming::Response { id, outcome }) if id == self.wire_id => {
                self.answer = Some(outcome);
            }
            Ok(Incoming::Response {
                outcome: Err(e), ..
            }) => self.stray = Some(e),
            Ok(other) => self.sh.push(Arrival::Message(other)),
            Err(_) => {}
        }
    }

    /// The answer came as an event stream.
    fn is_stream(&self, headers: &[(String, String)]) -> bool {
        matches!(self.body, Body::Stream(_))
            || header(headers, "Content-Type").is_some_and(|t| {
                t.trim()
                    .to_ascii_lowercase()
                    .starts_with("text/event-stream")
            })
    }

    /// The transport ended with `why`: what was read still counts when
    /// the answer is here, the body is too long, or an event stream had
    /// begun (it broke, or this reader stopped it). The status and headers
    /// are then unknown: an event stream comes only with a 200, so 200
    /// stands in, with no headers. Anything else (nothing read, a JSON
    /// body cut short) is no answer.
    ///
    /// # Errors
    /// `why`, when nothing read can be used.
    fn salvage(&self, why: String) -> Result<(u16, Vec<(String, String)>), String> {
        if self.answer.is_some() || self.too_big || matches!(self.body, Body::Stream(_)) {
            Ok((200, Vec::new()))
        } else {
            Err(why)
        }
    }

    fn last_id(&self) -> Option<&str> {
        match &self.body {
            Body::Stream(p) => p.last_id(),
            _ => None,
        }
    }

    fn retry(&self) -> Option<u64> {
        match &self.body {
            Body::Stream(p) => p.retry(),
            _ => None,
        }
    }

    /// What the body said, for an error.
    fn said(&self) -> String {
        match self
            .answer
            .as_ref()
            .and_then(|a| a.as_ref().err())
            .or(self.stray.as_ref())
        {
            Some(e) => error_text(e),
            None => quote(&self.kept),
        }
    }
}

/// A JSON-RPC error object in words.
fn error_text(e: &Value) -> String {
    let message = e
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("no reason given");
    match e.get("code").and_then(Value::as_i64) {
        Some(c) => format!("{message} (code {c})"),
        None => message.to_owned(),
    }
}

/// The answer to `initialize` was read but the transport kept its head.
fn headless_note(why: &str) -> String {
    format!(
        "(the answer to initialize was read, but the transport ended with \"{why}\" without its headers: a session id the server gave is not known)"
    )
}

/// Wait `d`, looking at the stop flag; `false` when it was set.
fn pause(d: Duration, cancel: &AtomicBool) -> bool {
    let until = Instant::now() + d;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(POLL));
    }
}

/// Post one request and read its answer.
fn run(sh: &Shared, job: &Job) -> Outcome {
    let cancel = &*job.cancel;
    let mut wire = job.msg.clone();
    let mut wire_id = job.id.clone();
    let mut sent_again = false;
    let mut renewed = false;
    loop {
        let headers = sh.headers(&wire);
        let had_session = header(&headers, SESSION_HEADER).is_some();
        let body = match serde_json::to_vec(&wire) {
            Ok(b) => b,
            Err(e) => {
                return Outcome::Failed(ClientError::Io(format!(
                    "the message could not be written: {e}"
                )));
            }
        };
        let mut reader = Reader::new(sh, wire_id.clone());
        let got = sh
            .poster
            .post(&sh.url, &headers, &body, &mut |c| reader.feed(c), cancel);
        if cancel.load(Ordering::Relaxed) {
            return Outcome::Quiet;
        }
        // The transport may report an error after the body began (it
        // stopped because this reader did, or the stream broke).
        let mut broke = None;
        let (status, head) = match got {
            Ok(answer) => answer,
            Err(why) => match reader.salvage(why.clone()) {
                Ok(answer) => {
                    broke = Some(why);
                    answer
                }
                Err(why) => return Outcome::Failed(ClientError::Io(why)),
            },
        };
        reader.finish();
        if job.method == "server/discover" {
            return probe(status, &reader);
        }
        if status == 404 && had_session && !renewed && job.method != "initialize" {
            renewed = true;
            if let Err(outcome) = renew(sh, cancel) {
                return outcome;
            }
            continue;
        }
        let ok = (200..300).contains(&status);
        if job.method == "initialize"
            && ok
            && let Some(Ok(result)) = &reader.answer
        {
            let mut state = sh.lock();
            state.session = header(&head, SESSION_HEADER).map(str::to_owned);
            state.version = result
                .get("protocolVersion")
                .and_then(Value::as_str)
                .map(str::to_owned);
            drop(state);
            if let Some(why) = &broke {
                sh.note(headless_note(why));
            }
        }
        if let Some(answer) = reader.answer.take() {
            return Outcome::Answer(answer);
        }
        if !ok {
            return Outcome::Failed(ClientError::Http {
                status,
                said: reader.said(),
            });
        }
        if reader.too_big {
            return Outcome::Failed(ClientError::Protocol(format!(
                "the server's answer to {} is longer than 32 MB; it was given up",
                job.method
            )));
        }
        if !reader.is_stream(&head) {
            return Outcome::Failed(ClientError::Protocol(format!(
                "the server answered {} with HTTP {status} but sent no answer",
                job.method
            )));
        }
        // The stream ended before the answer.
        if let Some(why) = &broke {
            sh.note(format!("(the stream of {} broke: {why})", job.method));
        }
        if job.modern {
            // 2026-07-28: the request is lost; it is sent again, once,
            // as a new request with a new id.
            if sent_again {
                return Outcome::Failed(ClientError::Lost {
                    method: job.method.clone(),
                });
            }
            sent_again = true;
            wire_id = sh.own_id();
            if let Some(obj) = wire.as_object_mut() {
                obj.insert("id".to_owned(), wire_id.clone());
            }
            continue;
        }
        // 2025: never sent again (a tool could run twice); the rest of
        // the stream is asked for.
        return resume(sh, job, &wire_id, reader.last_id(), reader.retry());
    }
}

/// The answer to `server/discover` (the OpenStation reading of the
/// 2026-07-28 rules: only a description, or a 400 with one of the three
/// 2026 errors, is a 2026 server).
fn probe(status: u16, reader: &Reader<'_>) -> Outcome {
    if status == 200
        && let Some(Ok(result)) = &reader.answer
        && result.get("supportedVersions").is_some_and(Value::is_array)
    {
        return Outcome::Answer(Ok(result.clone()));
    }
    let error = reader
        .answer
        .as_ref()
        .and_then(|a| a.as_ref().err())
        .or(reader.stray.as_ref());
    if status == 400
        && let Some(e) = error
    {
        match e.get("code").and_then(Value::as_i64) {
            Some(code::UNSUPPORTED_VERSION) => return Outcome::Answer(Err(e.clone())),
            Some(code::HEADER_MISMATCH | code::MISSING_CAPABILITY) => {
                return Outcome::Failed(ClientError::Protocol(format!(
                    "the server speaks MCP 2026-07-28 but refused OpenStation's first question: {}",
                    error_text(e)
                )));
            }
            _ => {}
        }
    }
    let said = match &reader.answer {
        Some(Ok(_)) => "an answer that does not describe a 2026-07-28 server".to_owned(),
        _ => reader.said(),
    };
    Outcome::Failed(ClientError::Http { status, said })
}

/// The server forgot the 2025 session: the handshake again.
///
/// # Errors
/// How the request ends when a new session cannot be had.
fn renew(sh: &Shared, cancel: &AtomicBool) -> Result<(), Outcome> {
    let hello = {
        let mut state = sh.lock();
        state.session = None;
        state.hello.clone()
    };
    let gone = |said: String| Outcome::Failed(ClientError::Http { status: 404, said });
    let Some(params) = hello else {
        return Err(gone(
            "the server ended the session, and there is no handshake to repeat".to_owned(),
        ));
    };
    let id = sh.own_id();
    let msg = rpc::request(&id, "initialize", params);
    let body = serde_json::to_vec(&msg).map_err(|e| {
        Outcome::Failed(ClientError::Io(format!(
            "the message could not be written: {e}"
        )))
    })?;
    let mut reader = Reader::new(sh, id);
    let got = sh.poster.post(
        &sh.url,
        &sh.headers(&msg),
        &body,
        &mut |c| reader.feed(c),
        cancel,
    );
    if cancel.load(Ordering::Relaxed) {
        return Err(Outcome::Quiet);
    }
    let (status, head) = match got {
        Ok(answer) => answer,
        Err(why) => {
            let answer = reader
                .salvage(why.clone())
                .map_err(|why| Outcome::Failed(ClientError::Io(why)))?;
            if reader.answer.is_some() {
                sh.note(headless_note(&why));
            }
            answer
        }
    };
    reader.finish();
    let result = match (&reader.answer, (200..300).contains(&status)) {
        (Some(Ok(result)), true) => result.clone(),
        _ => {
            return Err(gone(format!(
                "the server ended the session, and a new one could not be started (HTTP {status}: {})",
                reader.said()
            )));
        }
    };
    let version = result
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !LEGACY.contains(&version) {
        return Err(Outcome::Failed(ClientError::Protocol(format!(
            "the server ended the session and, starting a new one, chose the protocol version {version:?}; OpenStation speaks {}",
            crate::supported_versions().join(", ")
        ))));
    }
    {
        let mut state = sh.lock();
        state.session = header(&head, SESSION_HEADER).map(str::to_owned);
        state.version = Some(version.to_owned());
    }
    if let Err(e) = sh.post_alone(&rpc::notification("notifications/initialized", json!({}))) {
        sh.note(format!("(notifications/initialized was not taken: {e})"));
    }
    Ok(())
}

/// A 2025 stream ended before the answer: ask for the rest with
/// `Last-Event-ID`, after the server's `retry` time, a few times.
fn resume(
    sh: &Shared,
    job: &Job,
    wire_id: &Value,
    last_id: Option<&str>,
    retry: Option<u64>,
) -> Outcome {
    let lost = || {
        Outcome::Failed(ClientError::Lost {
            method: job.method.clone(),
        })
    };
    let cancel = &*job.cancel;
    let Some(mut last) = last_id.map(str::to_owned) else {
        return lost();
    };
    let mut wait = retry.unwrap_or(DEFAULT_RETRY_MS).min(MAX_RETRY_MS);
    for _ in 0..RESUME_TRIES {
        if !pause(Duration::from_millis(wait), cancel) {
            return Outcome::Quiet;
        }
        let mut headers = sh.base_headers();
        headers.push(("Accept".to_owned(), "text/event-stream".to_owned()));
        {
            let state = sh.lock();
            if let Some(v) = &state.version {
                headers.push((VERSION_HEADER.to_owned(), v.clone()));
            }
            if let Some(s) = &state.session {
                headers.push((SESSION_HEADER.to_owned(), s.clone()));
            }
        }
        headers.push(("Last-Event-ID".to_owned(), last.clone()));
        let mut reader = Reader::new(sh, wire_id.clone());
        let got = sh
            .poster
            .get(&sh.url, &headers, &mut |c| reader.feed(c), cancel);
        if cancel.load(Ordering::Relaxed) {
            return Outcome::Quiet;
        }
        // As in `run`: an error after the stream began still leaves what
        // was read (the answer, or later event ids).
        match got.or_else(|why| reader.salvage(why)) {
            Err(why) => sh.note(format!(
                "(asking again for the answer to {} failed: {why})",
                job.method
            )),
            // No stream to come back to.
            Ok((404 | 405, _)) => return lost(),
            Ok(_) => {
                reader.finish();
                if let Some(answer) = reader.answer.take() {
                    return Outcome::Answer(answer);
                }
                if let Some(id) = reader.last_id() {
                    id.clone_into(&mut last);
                }
                if let Some(r) = reader.retry() {
                    wait = r.min(MAX_RETRY_MS);
                }
            }
        }
    }
    lost()
}

/// The thread that posts the client's messages, one after the other.
fn post_in_order(sh: &Arc<Shared>, work: &Receiver<Work>) {
    while let Ok(next) = work.recv() {
        match next {
            Work::Request(job) => {
                let id = job.id.clone();
                let method = job.method.clone();
                let shared = Arc::clone(sh);
                let started = std::thread::Builder::new()
                    .name("mcp-client-http".to_owned())
                    .spawn(move || {
                        let arrival = match run(&shared, &job) {
                            Outcome::Answer(outcome) => Arrival::Message(Incoming::Response {
                                id: job.id.clone(),
                                outcome,
                            }),
                            Outcome::Failed(error) => Arrival::Failed {
                                id: job.id.clone(),
                                error,
                            },
                            Outcome::Quiet => return,
                        };
                        shared.push(arrival);
                    });
                if let Err(e) = started {
                    sh.push(Arrival::Failed {
                        id,
                        error: ClientError::Io(format!(
                            "could not start a thread for {method}: {e}"
                        )),
                    });
                }
            }
            Work::Alone { msg, waiting } => {
                let Err(e) = sh.post_alone(&msg) else {
                    continue;
                };
                match msg.get("method").and_then(Value::as_str) {
                    Some(method) => sh.note(format!("({method} was not taken by the server: {e})")),
                    None => {
                        // The answer to the server's question did not
                        // arrive, so the request that waited on it never
                        // ends: it fails now. Only that one: the client
                        // may have moved on to another request since.
                        if let Some(id) = waiting {
                            sh.push(Arrival::Failed {
                                id,
                                error: ClientError::Protocol(format!(
                                    "the server did not take OpenStation's answer to its question: {e}"
                                )),
                            });
                        }
                    }
                }
            }
            Work::Close(done) => {
                let session = sh.lock().session.take();
                if let Some(session) = session {
                    let mut headers = sh.base_headers();
                    if let Some(v) = &sh.lock().version {
                        headers.push((VERSION_HEADER.to_owned(), v.clone()));
                    }
                    headers.push((SESSION_HEADER.to_owned(), session));
                    // 405: the server does not let clients end sessions,
                    // which is allowed.
                    match sh.poster.delete(&sh.url, &headers) {
                        Ok(s) if (200..300).contains(&s) || s == 405 || s == 404 => {}
                        Ok(s) => sh.note(format!("(ending the session got HTTP {s})")),
                        Err(why) => sh.note(format!("(ending the session failed: {why})")),
                    }
                }
                let _ = done.send(());
            }
        }
    }
}

/// A request the client has sent.
struct Flight {
    id: Value,
    modern: bool,
    cancel: Arc<AtomicBool>,
}

/// A server reached over Streamable HTTP, through the application's
/// [`Poster`].
///
/// The `Mcp-Param-*` headers of a `tools/call` come from the tools this
/// connection was told about: [`crate::Client::list_tools`] on it, or
/// [`crate::Client::know_tools`] with a list kept from an earlier
/// connection. A tool it was not told about is called without them.
pub struct HttpConn {
    shared: Arc<Shared>,
    /// The way to the posting thread; `None` once closed.
    work: Option<SyncSender<Work>>,
    arrivals: Receiver<Arrival>,
    /// The requests sent and not given up; only the newest is waited for.
    flights: Vec<Flight>,
    /// The request the client waits for.
    current: Option<Value>,
}

impl std::fmt::Debug for HttpConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpConn")
            .field("url", &self.shared.url)
            .field("open", &self.work.is_some())
            .finish_non_exhaustive()
    }
}

impl HttpConn {
    /// Talk to the MCP endpoint at `url` through `poster`. `headers` go
    /// with every request (sign-in, the user's own headers); the
    /// protocol's own headers are this connection's to set, so caller
    /// headers of those names are left out.
    ///
    /// Which addresses may be reached (`https://` only, except this
    /// computer) is the application's rule, kept by its `Poster`.
    ///
    /// # Errors
    /// `url` is not an `http://` or `https://` address, or the posting
    /// thread could not be started.
    pub fn new(
        poster: Arc<dyn Poster>,
        url: impl Into<String>,
        headers: Vec<(String, String)>,
    ) -> Result<Self, ClientError> {
        let url = url.into();
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("https://") || lower.starts_with("http://")) {
            return Err(ClientError::Io(format!(
                "{url} is not a web address (it starts with https:// or http://)"
            )));
        }
        let (arrivals_in, arrivals) = mpsc::channel();
        let shared = Arc::new(Shared {
            poster,
            url,
            extra: headers,
            state: Mutex::new(State::default()),
            arrivals: arrivals_in,
            notes: Mutex::new(VecDeque::new()),
            own_ids: AtomicU64::new(0),
            closing: AtomicBool::new(false),
        });
        let (work, todo) = mpsc::sync_channel(OUT_QUEUE);
        let sh = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("mcp-client-post".to_owned())
            .spawn(move || post_in_order(&sh, &todo))
            .map_err(|e| {
                ClientError::Io(format!("could not start a thread for the connection: {e}"))
            })?;
        Ok(Self {
            shared,
            work: Some(work),
            arrivals,
            flights: Vec::new(),
            current: None,
        })
    }

    fn queue(&self, work: Work) -> Result<(), ClientError> {
        let Some(sender) = &self.work else {
            return Err(ClientError::Exited(String::new()));
        };
        match sender.try_send(work) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(ClientError::Io(format!(
                "the server is not taking messages: {OUT_QUEUE} wait to be posted"
            ))),
            Err(TrySendError::Disconnected(_)) => Err(ClientError::Io(
                "the connection's posting thread has stopped".to_owned(),
            )),
        }
    }

    fn stop_flights(&mut self) {
        for f in self.flights.drain(..) {
            f.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl Conn for HttpConn {
    /// Hand the message to the posting thread; this never waits for the
    /// server.
    fn send(&mut self, msg: &Value) -> Result<(), ClientError> {
        if self.work.is_none() {
            return Err(ClientError::Exited(String::new()));
        }
        let method = msg.get("method").and_then(Value::as_str);
        let id = msg.get("id").filter(|i| !i.is_null());
        match (method, id) {
            (Some(method), Some(id)) => {
                // The client waits for one request at a time: one sent
                // before is given up, and its stream closed.
                self.stop_flights();
                let modern = msg
                    .get("params")
                    .and_then(|p| p.get("_meta"))
                    .and_then(|m| m.get(meta::VERSION))
                    .is_some();
                if method == "initialize" {
                    self.shared.lock().hello = msg.get("params").cloned();
                }
                let cancel = Arc::new(AtomicBool::new(false));
                self.flights.push(Flight {
                    id: id.clone(),
                    modern,
                    cancel: Arc::clone(&cancel),
                });
                self.current = Some(id.clone());
                self.queue(Work::Request(Job {
                    msg: msg.clone(),
                    id: id.clone(),
                    method: method.to_owned(),
                    modern,
                    cancel,
                }))
            }
            (Some("notifications/cancelled"), None) => {
                let of = msg.get("params").and_then(|p| p.get("requestId"));
                let flight = of.and_then(|r| self.flights.iter().find(|f| &f.id == r));
                let legacy = match flight {
                    Some(f) => {
                        f.cancel.store(true, Ordering::Relaxed);
                        !f.modern
                    }
                    None => self.shared.lock().version.is_some(),
                };
                // 2026-07-28: closing the stream is the cancellation, and
                // the notification is for stdio only. 2025: a closed
                // stream is not a cancellation, so it is posted.
                if legacy {
                    self.queue(Work::Alone {
                        msg: msg.clone(),
                        waiting: None,
                    })
                } else {
                    Ok(())
                }
            }
            // A notification, or an answer to the server's question (no
            // method), which the request waited for now depends on.
            _ => self.queue(Work::Alone {
                msg: msg.clone(),
                waiting: method.is_none().then(|| self.current.clone()).flatten(),
            }),
        }
    }

    fn recv(&mut self, timeout: Duration) -> Result<Option<Incoming>, ClientError> {
        let started = Instant::now();
        let deadline = started.checked_add(timeout);
        loop {
            let left = deadline.map_or(Duration::from_secs(86_400), |d| {
                d.saturating_duration_since(Instant::now())
            });
            match self.arrivals.recv_timeout(left) {
                Ok(Arrival::Message(msg)) => return Ok(Some(msg)),
                Ok(Arrival::Failed { id, error }) => {
                    if self.current.as_ref() == Some(&id) {
                        self.current = None;
                        return Err(error);
                    }
                    // A request given up on earlier: nobody waits for it.
                }
                Err(RecvTimeoutError::Timeout) => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(ClientError::Exited(String::new()));
                }
            }
        }
    }

    fn close(&mut self) {
        self.stop_flights();
        let Some(work) = self.work.take() else { return };
        if self.shared.lock().session.is_some() {
            let (done, wait) = mpsc::channel();
            if work.try_send(Work::Close(done)).is_ok() {
                let _ = wait.recv_timeout(GRACE);
            }
        }
        // A POST the server still holds ends now; the posting thread
        // ends when it has nothing left to do.
        self.shared.closing.store(true, Ordering::Relaxed);
    }

    fn output_tail(&self) -> Vec<String> {
        self.shared
            .notes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .cloned()
            .collect()
    }

    fn session(&self) -> Option<String> {
        self.shared.lock().session.clone()
    }

    fn check_tool(&mut self, tool: &ServerTool) -> Result<(), String> {
        let mut state = self.shared.lock();
        match mirrors_of(&tool.input_schema) {
            Ok(mirrors) => {
                if mirrors.is_empty() {
                    state.mirrors.remove(&tool.name);
                } else {
                    state.mirrors.insert(tool.name.clone(), mirrors);
                }
                Ok(())
            }
            Err(why) => {
                state.mirrors.remove(&tool.name);
                Err(format!(
                    "the tool {} was left out: {why} (x-mcp-header rules of 2026-07-28)",
                    tool.name
                ))
            }
        }
    }
}

impl Drop for HttpConn {
    /// Requests still being read are stopped; no DELETE (that is
    /// [`Conn::close`]).
    fn drop(&mut self) {
        self.stop_flights();
        self.shared.closing.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::client::{AskUser, Client, ClientInfo, Era, ServerAsk};
    use crate::{MODERN, session::ToolResult};
    use std::collections::VecDeque;

    /// Long enough for a busy computer; only a failing test waits it out.
    const PATIENT: Duration = Duration::from_secs(30);
    /// For the tests where the server says nothing on purpose.
    const SHORT: Duration = Duration::from_millis(200);
    const URL: &str = "https://mcp.example/mcp";

    /// One HTTP request the fake server got.
    #[derive(Debug, Clone)]
    struct Req {
        verb: &'static str,
        url: String,
        headers: Vec<(String, String)>,
        body: Value,
    }

    impl Req {
        fn header(&self, name: &str) -> Option<&str> {
            header(&self.headers, name)
        }
        fn method(&self) -> &str {
            self.body["method"].as_str().unwrap_or("")
        }
        /// The headers of this name (case ignored), to see none is sent
        /// twice.
        fn count(&self, name: &str) -> usize {
            self.headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case(name))
                .count()
        }
        /// The mirrored parameters, sorted (the schema's key order is
        /// the JSON map's).
        fn params(&self) -> Vec<(String, String)> {
            let mut p: Vec<(String, String)> = self
                .headers
                .iter()
                .filter(|(k, _)| k.starts_with(PARAM_PREFIX))
                .cloned()
                .collect();
            p.sort();
            p
        }
    }

    type Log = Arc<Mutex<Vec<Req>>>;

    /// A test on the requests the fake server got so far.
    type Until = Box<dyn Fn(&[Req]) -> bool + Send>;

    /// What the fake server does while it answers.
    enum Step {
        /// Write these bytes.
        Data(Vec<u8>),
        /// Wait until the requests so far pass the test.
        WaitFor(Until),
        /// Keep the stream open until the client closes it.
        Hold,
        /// Wait this long.
        Pause(Duration),
        /// The connection breaks: the transport reports an error.
        Break,
    }

    struct Reply {
        status: u16,
        headers: Vec<(String, String)>,
        steps: Vec<Step>,
    }

    impl Reply {
        fn with_header(mut self, name: &str, value: &str) -> Self {
            self.headers.push((name.to_owned(), value.to_owned()));
            self
        }
    }

    type Script = Box<dyn FnMut(&Req) -> Reply + Send>;

    /// A Streamable HTTP server played by a script, in the place of the
    /// application's transport.
    struct Fake {
        script: Mutex<Script>,
        log: Log,
        /// Streams the client closed while the server held them.
        closed: AtomicU64,
        delete_status: u16,
        /// Reading stopped by the client is reported as an error, without
        /// the status and headers, as `ai_core`'s WinHTTP transport does.
        strict: AtomicBool,
    }

    impl Fake {
        fn new<F>(script: F) -> Arc<Self>
        where
            F: FnMut(&Req) -> Reply + Send + 'static,
        {
            Self::with_delete(405, script)
        }

        fn with_delete<F>(delete_status: u16, script: F) -> Arc<Self>
        where
            F: FnMut(&Req) -> Reply + Send + 'static,
        {
            Arc::new(Self {
                script: Mutex::new(Box::new(script)),
                log: Log::default(),
                closed: AtomicU64::new(0),
                delete_status,
                strict: AtomicBool::new(false),
            })
        }

        /// From here on, as `ai_core`'s WinHTTP transport: an error when
        /// the client stops reading.
        fn strict(self: Arc<Self>) -> Arc<Self> {
            self.strict.store(true, Ordering::Relaxed);
            self
        }

        fn log(&self) -> Vec<Req> {
            self.log.lock().unwrap().clone()
        }

        /// The POSTs of one method.
        fn posts(&self, method: &str) -> Vec<Req> {
            self.log()
                .into_iter()
                .filter(|r| r.verb == "POST" && r.method() == method)
                .collect()
        }

        /// What was asked, in order: `POST method`, `GET`, `DELETE`.
        fn trail(&self) -> Vec<String> {
            self.log()
                .iter()
                .map(|r| match r.verb {
                    "POST" if r.method().is_empty() => "POST answer".to_owned(),
                    "POST" => format!("POST {}", r.method()),
                    verb => verb.to_owned(),
                })
                .collect()
        }

        /// Wait until the requests so far pass `test`.
        fn wait_for(&self, test: impl Fn(&[Req]) -> bool) {
            let patience = Instant::now() + PATIENT;
            while !test(&self.log.lock().unwrap()) {
                assert!(
                    Instant::now() < patience,
                    "waited in vain: {:?}",
                    self.trail()
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn answer(
            &self,
            verb: &'static str,
            url: &str,
            headers: &[(String, String)],
            body: &[u8],
            on_data: &mut dyn FnMut(&[u8]) -> bool,
            cancel: &AtomicBool,
        ) -> Result<(u16, Vec<(String, String)>), String> {
            let req = Req {
                verb,
                url: url.to_owned(),
                headers: headers.to_vec(),
                body: serde_json::from_slice(body).unwrap_or(Value::Null),
            };
            self.log.lock().unwrap().push(req.clone());
            let reply = {
                let mut script = self.script.lock().unwrap();
                (*script)(&req)
            };
            for step in reply.steps {
                match step {
                    Step::Data(bytes) => {
                        if !on_data(&bytes) {
                            if self.strict.load(Ordering::Relaxed) {
                                return Err("stopped".to_owned());
                            }
                            break;
                        }
                    }
                    Step::Pause(d) => std::thread::sleep(d),
                    Step::Break => return Err("the answer stopped".to_owned()),
                    Step::WaitFor(test) => {
                        let patience = Instant::now() + PATIENT;
                        while !test(&self.log.lock().unwrap()) {
                            if cancel.load(Ordering::Relaxed) {
                                return Err("stopped".to_owned());
                            }
                            assert!(Instant::now() < patience, "the server waited in vain");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    }
                    Step::Hold => {
                        let patience = Instant::now() + PATIENT;
                        while !cancel.load(Ordering::Relaxed) {
                            assert!(Instant::now() < patience, "the stream was never closed");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        self.closed.fetch_add(1, Ordering::Relaxed);
                        return Err("stopped".to_owned());
                    }
                }
            }
            Ok((reply.status, reply.headers))
        }
    }

    impl Poster for Fake {
        fn post(
            &self,
            url: &str,
            headers: &[(String, String)],
            body: &[u8],
            on_data: &mut dyn FnMut(&[u8]) -> bool,
            cancel: &AtomicBool,
        ) -> Result<(u16, Vec<(String, String)>), String> {
            self.answer("POST", url, headers, body, on_data, cancel)
        }

        fn get(
            &self,
            url: &str,
            headers: &[(String, String)],
            on_data: &mut dyn FnMut(&[u8]) -> bool,
            cancel: &AtomicBool,
        ) -> Result<(u16, Vec<(String, String)>), String> {
            self.answer("GET", url, headers, &[], on_data, cancel)
        }

        fn delete(&self, url: &str, headers: &[(String, String)]) -> Result<u16, String> {
            self.log.lock().unwrap().push(Req {
                verb: "DELETE",
                url: url.to_owned(),
                headers: headers.to_vec(),
                body: Value::Null,
            });
            Ok(self.delete_status)
        }
    }

    fn json_reply(status: u16, body: &Value) -> Reply {
        Reply {
            status,
            headers: vec![("Content-Type".into(), "application/json".into())],
            steps: vec![Step::Data(body.to_string().into_bytes())],
        }
    }

    fn text_reply(status: u16, text: &str) -> Reply {
        Reply {
            status,
            headers: vec![("Content-Type".into(), "text/plain".into())],
            steps: vec![Step::Data(text.as_bytes().to_vec())],
        }
    }

    fn accepted() -> Reply {
        Reply {
            status: 202,
            headers: Vec::new(),
            steps: Vec::new(),
        }
    }

    fn stream(steps: Vec<Step>) -> Reply {
        Reply {
            status: 200,
            headers: vec![("Content-Type".into(), "text/event-stream".into())],
            steps,
        }
    }

    /// One event carrying a message.
    fn event(msg: &Value) -> Step {
        Step::Data(format!("event: message\ndata: {msg}\n\n").into_bytes())
    }

    fn ok(req: &Req, result: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": req.body["id"], "result": result})
    }

    fn fail(req: &Req, code: i64, message: &str) -> Value {
        json!({"jsonrpc": "2.0", "id": req.body["id"], "error": {"code": code, "message": message}})
    }

    fn said(text: &str) -> Value {
        json!({"content": [{"type": "text", "text": text}]})
    }

    fn text(result: &ToolResult) -> &str {
        result.content[0]["text"].as_str().unwrap()
    }

    fn info() -> ClientInfo {
        ClientInfo {
            name: "OpenStation".into(),
            version: "0.0.1".into(),
        }
    }

    fn discover_result() -> Value {
        json!({
            "resultType": "complete",
            "supportedVersions": [MODERN],
            "capabilities": {"tools": {}},
            "_meta": {meta::SERVER_INFO: {"name": "new", "version": "9"}},
        })
    }

    fn initialize_result() -> Value {
        json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {"tools": {"listChanged": true}},
            "serverInfo": {"name": "old", "version": "3"},
        })
    }

    fn progress() -> Value {
        json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progress": 1}})
    }

    fn conn(fake: &Arc<Fake>) -> Box<dyn Conn> {
        Box::new(HttpConn::new(fake.clone(), URL, Vec::new()).unwrap())
    }

    /// A 2026-07-28 server; `rest` answers everything but the probe.
    fn modern<F>(mut rest: F) -> Arc<Fake>
    where
        F: FnMut(&Req) -> Reply + Send + 'static,
    {
        Fake::new(move |req| match req.method() {
            "server/discover" => json_reply(200, &ok(req, discover_result())),
            _ => rest(req),
        })
    }

    /// A 2025 server with the session `s1`; `rest` answers everything but
    /// the probe and the handshake.
    fn legacy<F>(mut rest: F) -> Arc<Fake>
    where
        F: FnMut(&Req) -> Reply + Send + 'static,
    {
        Fake::new(move |req| match req.method() {
            "server/discover" => text_reply(404, "Not Found"),
            "initialize" => {
                json_reply(200, &ok(req, initialize_result())).with_header("Mcp-Session-Id", "s1")
            }
            "notifications/initialized" | "notifications/cancelled" => accepted(),
            _ => rest(req),
        })
    }

    fn connect(fake: &Arc<Fake>) -> Client {
        Client::connect(conn(fake), info(), PATIENT).unwrap()
    }

    /// The user, with answers prepared.
    #[derive(Default)]
    struct User {
        answers: VecDeque<Value>,
        asked: Vec<String>,
    }

    impl AskUser for User {
        fn ask(&mut self, _server: &str, q: &ServerAsk) -> Value {
            let ServerAsk::Form { message, .. } = q;
            self.asked.push(message.clone());
            self.answers.pop_front().expect("an unexpected question")
        }
    }

    fn go() -> AtomicBool {
        AtomicBool::new(false)
    }

    /// The 2025 headers every message after the handshake carries.
    fn assert_session(req: &Req, session: &str) {
        assert_eq!(req.header(SESSION_HEADER), Some(session), "{req:?}");
        assert_eq!(req.header(VERSION_HEADER), Some("2025-11-25"), "{req:?}");
    }

    #[test]
    fn base64_rule_encodes_edges_not_inner_spaces() {
        // The 2026-07-28 Streamable HTTP examples.
        for (value, sent) in [
            (" padded ", "=?base64?IHBhZGRlZCA=?="),
            ("Hello, 世界", "=?base64?SGVsbG8sIOS4lueVjA==?="),
            ("=?base64?literal?=", "=?base64?PT9iYXNlNjQ/bGl0ZXJhbD89?="),
            ("a b", "a b"),
        ] {
            assert_eq!(header_value(value), sent, "{value:?}");
            if sent != value {
                let inner = &sent["=?base64?".len()..sent.len() - 2];
                assert_eq!(b64::decode(inner).unwrap(), value.as_bytes());
            }
        }
        // Plain visible ASCII, inner tabs and an empty value stay as they
        // are; control characters, edge tabs and the sentinel in capitals
        // are encoded.
        for plain in ["get_weather", "a\tb", "", "x=?base64?y"] {
            assert_eq!(header_value(plain), plain);
        }
        for coded in ["line\nbreak", "\ttab", "tab\t", "=?BASE64?x?="] {
            assert!(header_value(coded).starts_with("=?base64?"), "{coded:?}");
        }
    }

    #[test]
    fn http_modern_headers_and_base64_name() {
        let fake = modern(|req| match req.method() {
            "tools/call" => stream(vec![
                event(&progress()),
                event(&ok(
                    req,
                    said(&format!("ran {}", req.body["params"]["name"])),
                )),
            ]),
            _ => text_reply(500, "unexpected"),
        });
        let extra = vec![
            ("X-Team".to_owned(), "robotics".to_owned()),
            ("accept".to_owned(), "*/*".to_owned()),
            ("Mcp-Session-Id".to_owned(), "mine".to_owned()),
        ];
        let conn = HttpConn::new(fake.clone(), URL, extra).unwrap();
        let mut client = Client::connect(Box::new(conn), info(), PATIENT).unwrap();
        assert_eq!(client.era(), &Era::Modern(MODERN.to_owned()));
        assert_eq!(client.name(), "new");

        let r = client
            .call_tool("echo", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&r), "ran \"echo\"");
        let r = client
            .call_tool("天气", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&r), "ran \"天气\"");
        client.shutdown();

        let log = fake.log();
        assert_eq!(
            fake.trail(),
            ["POST server/discover", "POST tools/call", "POST tools/call"],
            "no session, so no DELETE on close"
        );
        for req in &log {
            assert_eq!(req.url, URL);
            assert_eq!(req.header("Accept"), Some(ACCEPT_BOTH));
            assert_eq!(req.count("Accept"), 1, "the caller's Accept is left out");
            assert_eq!(req.header("Content-Type"), Some("application/json"));
            assert_eq!(req.header("MCP-Protocol-Version"), Some(MODERN));
            assert_eq!(req.header("X-Team"), Some("robotics"));
            assert_eq!(
                req.header(SESSION_HEADER),
                None,
                "2026-07-28 has no sessions"
            );
            assert_eq!(req.header("Mcp-Method"), Some(req.method()));
        }
        assert_eq!(log[0].header("Mcp-Name"), None);
        assert_eq!(log[1].header("Mcp-Name"), Some("echo"));
        assert_eq!(log[2].header("Mcp-Name"), Some("=?base64?5aSp5rCU?="));
        assert_eq!(b64::decode("5aSp5rCU").unwrap(), "天气".as_bytes());
    }

    #[test]
    fn http_session_id_kept_404_reinitializes_delete_on_close() {
        let mut hellos = 0;
        let fake = Fake::new(move |req| match req.method() {
            "server/discover" => text_reply(404, "Not Found"),
            "initialize" => {
                hellos += 1;
                let session = if hellos == 1 { "s1" } else { "s2" };
                json_reply(200, &ok(req, initialize_result()))
                    .with_header("mcp-session-id", session)
            }
            "notifications/initialized" => accepted(),
            // The server forgets the first session.
            "tools/list" if req.header(SESSION_HEADER) == Some("s1") => {
                text_reply(404, "no such session")
            }
            "tools/list" => json_reply(200, &ok(req, json!({"tools": [{"name": "a"}]}))),
            _ => text_reply(500, "unexpected"),
        });
        let mut client = connect(&fake);
        let Era::Legacy {
            session, version, ..
        } = client.era()
        else {
            panic!("a 2025 server");
        };
        assert_eq!(session.as_deref(), Some("s1"));
        assert_eq!(version, "2025-11-25");

        let tools = client.list_tools().unwrap();
        assert_eq!(tools.len(), 1);
        let Era::Legacy { session, .. } = client.era() else {
            panic!("a 2025 server");
        };
        assert_eq!(session.as_deref(), Some("s2"), "the new session is kept");
        client.shutdown();

        assert_eq!(
            fake.trail(),
            [
                "POST server/discover",
                "POST initialize",
                "POST notifications/initialized",
                "POST tools/list",
                "POST initialize",
                "POST notifications/initialized",
                "POST tools/list",
                "DELETE",
            ]
        );
        let log = fake.log();
        // The handshake carries neither session nor version; everything
        // after it carries both.
        for hello in [&log[1], &log[4]] {
            assert_eq!(hello.header(SESSION_HEADER), None);
            assert_eq!(hello.header(VERSION_HEADER), None);
        }
        assert_eq!(
            log[4].body["params"], log[1].body["params"],
            "the same handshake"
        );
        assert_ne!(log[4].body["id"], log[1].body["id"]);
        assert_session(&log[2], "s1");
        assert_session(&log[3], "s1");
        assert_session(&log[5], "s2");
        assert_session(&log[6], "s2");
        assert_eq!(log[6].body, log[3].body, "the same request, sent again");
        assert_session(&log[7], "s2");

        // A server that forgets the new session too: the request fails
        // (renewed once, not for ever).
        let fake = Fake::new(move |req| match req.method() {
            "server/discover" => text_reply(404, ""),
            "initialize" => {
                json_reply(200, &ok(req, initialize_result())).with_header("Mcp-Session-Id", "s")
            }
            "notifications/initialized" => accepted(),
            _ => text_reply(404, "no such session"),
        });
        let mut client = connect(&fake);
        let e = client.list_tools().unwrap_err();
        assert_eq!(
            e,
            ClientError::Http {
                status: 404,
                said: "no such session".to_owned()
            }
        );
        assert_eq!(fake.posts("tools/list").len(), 2);
        assert_eq!(fake.posts("initialize").len(), 2);
    }

    #[test]
    fn http_400_without_modern_body_falls_back() {
        for (status, body) in [
            (400, "Bad Request"),
            (400, ""),
            (405, ""),
            (
                400,
                r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"no session"}}"#,
            ),
        ] {
            let fake = Fake::new(move |req| match req.method() {
                "server/discover" => text_reply(status, body),
                "initialize" => json_reply(200, &ok(req, initialize_result())),
                _ => accepted(),
            });
            let client = connect(&fake);
            assert!(!client.era().is_modern(), "{status} {body}");
            // `initialized` is posted by the connection's own thread.
            fake.wait_for(|log| log.len() == 3);
            assert_eq!(
                fake.trail(),
                [
                    "POST server/discover",
                    "POST initialize",
                    "POST notifications/initialized"
                ]
            );
            // The probe went with the 2026 headers.
            let probe = &fake.log()[0];
            assert_eq!(probe.header("MCP-Protocol-Version"), Some(MODERN));
            assert_eq!(probe.header("Mcp-Method"), Some("server/discover"));
        }

        // A 400 with "unsupported protocol version" is a 2026 server: no
        // handshake, and the error names its versions.
        let fake = Fake::new(|req| match req.method() {
            "server/discover" => json_reply(
                400,
                &json!({"jsonrpc": "2.0", "id": req.body["id"], "error": {
                    "code": code::UNSUPPORTED_VERSION, "message": "Unsupported protocol version",
                    "data": {"supported": ["2027-03-01"], "requested": MODERN},
                }}),
            ),
            _ => accepted(),
        });
        let e = Client::connect(conn(&fake), info(), PATIENT).unwrap_err();
        assert!(
            e.to_string().contains("this server speaks MCP 2027-03-01"),
            "{e}"
        );
        assert_eq!(fake.trail(), ["POST server/discover"]);

        // So is a 400 with a header error, which is then OpenStation's to
        // fix: said, never a fall-back.
        let fake = Fake::new(|req| match req.method() {
            "server/discover" => json_reply(
                400,
                &json!({"jsonrpc": "2.0", "id": null, "error": {
                    "code": code::HEADER_MISMATCH, "message": "Mcp-Method differs from the body",
                }}),
            ),
            _ => accepted(),
        });
        let e = Client::connect(conn(&fake), info(), PATIENT).unwrap_err();
        assert_eq!(
            e.to_string(),
            "the server speaks MCP 2026-07-28 but refused OpenStation's first question: Mcp-Method differs from the body (code -32020)"
        );
        assert_eq!(fake.trail(), ["POST server/discover"]);

        // Neither generation: both answers are quoted, with a word on
        // the deprecated HTTP+SSE transport.
        let fake = Fake::new(|_| text_reply(405, "Method Not Allowed"));
        let e = Client::connect(conn(&fake), info(), PATIENT).unwrap_err();
        assert_eq!(
            e.to_string(),
            "this does not answer as an MCP server OpenStation can use. As a 2026-07-28 server: the server answered HTTP 405: Method Not Allowed. As a 2025 server: the server answered HTTP 405: Method Not Allowed. If this is a server of the older HTTP+SSE transport (2024-11-05), OpenStation does not support that deprecated transport."
        );
    }

    #[test]
    fn http_200_with_method_not_found_falls_back() {
        // A 2025 server without sessions may answer the probe with an
        // error inside a 200; whatever its code, that is a 2025 server.
        for code in [code::METHOD_NOT_FOUND, code::UNSUPPORTED_VERSION] {
            let fake = Fake::new(move |req| match req.method() {
                "server/discover" => json_reply(200, &fail(req, code, "Method not found")),
                "initialize" => json_reply(200, &ok(req, initialize_result())),
                _ => accepted(),
            });
            let client = connect(&fake);
            assert_eq!(client.era().version(), "2025-11-25", "code {code}");
            assert_eq!(
                client.era(),
                &Era::Legacy {
                    version: "2025-11-25".to_owned(),
                    caps: json!({"tools": {"listChanged": true}}),
                    session: None,
                },
                "a server without sessions"
            );
            assert_eq!(fake.posts("initialize").len(), 1);
        }
        // A 200 result that does not describe a server is a 2025 one too.
        let fake = Fake::new(|req| match req.method() {
            "server/discover" => json_reply(200, &ok(req, json!({}))),
            "initialize" => json_reply(200, &ok(req, initialize_result())),
            _ => accepted(),
        });
        assert!(!connect(&fake).era().is_modern());

        // The description may come as an event stream.
        let fake = Fake::new(|req| match req.method() {
            "server/discover" => stream(vec![event(&ok(req, discover_result()))]),
            _ => accepted(),
        });
        assert!(connect(&fake).era().is_modern());
        assert_eq!(fake.trail(), ["POST server/discover"]);
    }

    #[test]
    fn x_mcp_header_valid_mirrored_invalid_tool_dropped() {
        let fake = modern(|req| match req.method() {
            "tools/list" => json_reply(
                200,
                &ok(
                    req,
                    json!({"tools": [
                        {"name": "deploy", "inputSchema": {"type": "object", "properties": {
                            "region": {"type": "string", "x-mcp-header": "Region"},
                            "count": {"type": "integer", "x-mcp-header": "Count"},
                            "dry": {"type": "boolean", "x-mcp-header": "Dry-Run"},
                            "target": {"type": "object", "properties": {
                                "zone": {"type": "string", "x-mcp-header": "Zone"},
                            }},
                            "note": {"type": "string", "x-mcp-header": "Note"},
                            "plain": {"type": "string", "default": {"x-mcp-header": "data, not a mark"}},
                        }}},
                        {"name": "plain", "inputSchema": {"type": "object"}},
                        // A parameter merely named like the mark.
                        {"name": "named", "inputSchema": {"properties": {
                            "x-mcp-header": {"type": "string"},
                        }}},
                        {"name": "empty", "inputSchema": {"properties": {
                            "a": {"type": "string", "x-mcp-header": ""},
                        }}},
                        {"name": "spaced", "inputSchema": {"properties": {
                            "a": {"type": "string", "x-mcp-header": "Bad Name"},
                        }}},
                        {"name": "ratio", "inputSchema": {"properties": {
                            "a": {"type": "number", "x-mcp-header": "Ratio"},
                        }}},
                        {"name": "listed", "inputSchema": {"properties": {
                            "a": {"type": "array", "items": {"type": "string", "x-mcp-header": "Item"}},
                        }}},
                        {"name": "either", "inputSchema": {"properties": {
                            "a": {"anyOf": [{"type": "string", "x-mcp-header": "A"}]},
                        }}},
                        {"name": "twice", "inputSchema": {"properties": {
                            "a": {"type": "string", "x-mcp-header": "Region"},
                            "b": {"type": "string", "x-mcp-header": "region"},
                        }}},
                        {"name": "numbered", "inputSchema": {"properties": {
                            "a": {"type": "string", "x-mcp-header": 5},
                        }}},
                        {"name": "referenced", "inputSchema": {
                            "properties": {"a": {"$ref": "#/$defs/r"}},
                            "$defs": {"r": {"type": "string", "x-mcp-header": "R"}},
                        }},
                        {"name": "rooted", "inputSchema": {"type": "object", "x-mcp-header": "Root"}},
                    ]}),
                ),
            ),
            "tools/call" => json_reply(200, &ok(req, said("done"))),
            _ => text_reply(500, "unexpected"),
        });
        let mut client = connect(&fake);
        let tools = client.list_tools().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["deploy", "plain", "named"]);
        let warnings = client.take_warnings();
        let left_out = [
            "empty",
            "spaced",
            "ratio",
            "listed",
            "either",
            "twice",
            "numbered",
            "referenced",
            "rooted",
        ];
        assert_eq!(warnings.len(), left_out.len(), "{warnings:#?}");
        for (w, name) in warnings.iter().zip(left_out) {
            assert!(
                w.starts_with(&format!("the tool {name} was left out: ")),
                "{w}"
            );
        }
        assert!(warnings[1].contains("not a header name"), "{}", warnings[1]);
        assert!(
            warnings[2].contains("on a number parameter"),
            "{}",
            warnings[2]
        );
        assert!(
            warnings[3].contains("not reached from the root"),
            "{}",
            warnings[3]
        );
        assert!(warnings[5].contains("used twice"), "{}", warnings[5]);

        let args = json!({
            "region": "eu-west", "count": 3, "dry": true,
            "target": {"zone": "Zürich"}, "note": null, "plain": "x",
        });
        let args = args.as_object().unwrap().clone();
        client
            .call_tool("deploy", &args, &mut User::default(), &go(), PATIENT)
            .unwrap();
        let mut big = args.clone();
        big.insert("count".to_owned(), json!(SAFE_INTEGER + 1));
        big.insert("dry".to_owned(), json!("yes"));
        client
            .call_tool("deploy", &big, &mut User::default(), &go(), PATIENT)
            .unwrap();
        client
            .call_tool("plain", &args, &mut User::default(), &go(), PATIENT)
            .unwrap();

        let calls = fake.posts("tools/call");
        let mirrored = |k: &str, v: &str| (format!("{PARAM_PREFIX}{k}"), v.to_owned());
        // A null parameter is not sent; the values still travel in the
        // arguments.
        assert_eq!(
            calls[0].params(),
            [
                mirrored("Count", "3"),
                mirrored("Dry-Run", "true"),
                mirrored("Region", "eu-west"),
                mirrored("Zone", "=?base64?WsO8cmljaA==?="),
            ]
        );
        assert_eq!(b64::decode("WsO8cmljaA==").unwrap(), "Zürich".as_bytes());
        assert_eq!(
            calls[0].body["params"]["arguments"],
            Value::Object(args.clone())
        );
        // An integer past 2^53 - 1 is not mirrored; a string is sent as
        // it is, whatever the schema said.
        assert_eq!(
            calls[1].params(),
            [
                mirrored("Dry-Run", "yes"),
                mirrored("Region", "eu-west"),
                mirrored("Zone", "=?base64?WsO8cmljaA==?="),
            ]
        );
        assert!(calls[2].params().is_empty(), "a tool without marks");

        // A new connection knows no tools until it is told: a list kept
        // from the first one is handed over without asking the server.
        let mut again = connect(&fake);
        again
            .call_tool("deploy", &args, &mut User::default(), &go(), PATIENT)
            .unwrap();
        let mut kept = tools.clone();
        kept.push(ServerTool {
            name: "spaced".to_owned(),
            title: None,
            description: String::new(),
            input_schema: json!({"properties": {"a": {"type": "string", "x-mcp-header": "Bad Name"}}}),
            read_only: None,
            destructive: None,
            raw: Value::Null,
        });
        let known: Vec<String> = again
            .know_tools(&kept)
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(known, ["deploy", "plain", "named"]);
        let warnings = again.take_warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("the tool spaced was left out: "));
        again
            .call_tool("deploy", &args, &mut User::default(), &go(), PATIENT)
            .unwrap();
        let calls = fake.posts("tools/call");
        assert_eq!(calls.len(), 5);
        assert!(calls[3].params().is_empty(), "not told yet: {calls:?}");
        assert_eq!(calls[4].params(), calls[0].params());
        assert_eq!(
            fake.posts("tools/list").len(),
            1,
            "the second connection did not list"
        );
    }

    #[test]
    fn legacy_stream_closed_early_resumes_with_last_event_id_without_resending() {
        let call_id = Arc::new(Mutex::new(Value::Null));
        let id = call_id.clone();
        let fake = legacy(move |req| match (req.verb, req.method()) {
            ("POST", "tools/call") => {
                *id.lock().unwrap() = req.body["id"].clone();
                // A priming event with an id, progress, then the server
                // closes the connection without the answer.
                stream(vec![Step::Data(
                    format!(
                        "id: ev-1\nretry: 10\ndata:\n\nid: ev-2\ndata: {}\n\n",
                        progress()
                    )
                    .into_bytes(),
                )])
            }
            ("GET", _) => {
                let answer =
                    json!({"jsonrpc": "2.0", "id": *id.lock().unwrap(), "result": said("done")});
                stream(vec![Step::Data(
                    format!("id: ev-3\ndata: {answer}\n\n").into_bytes(),
                )])
            }
            _ => text_reply(500, "unexpected"),
        });
        let mut client = connect(&fake);
        let started = Instant::now();
        let r = client
            .call_tool("slow", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&r), "done");
        assert!(
            started.elapsed() >= Duration::from_millis(10),
            "the retry time was waited"
        );
        assert_eq!(
            fake.trail()[3..],
            ["POST tools/call", "GET"],
            "the call was posted once"
        );
        let get = &fake.log()[4];
        assert_eq!(get.header("Last-Event-ID"), Some("ev-2"));
        assert_eq!(get.header("Accept"), Some("text/event-stream"));
        assert_session(get, "s1");

        // No stream to come back to (405): the answer is lost, and the
        // error says the tool may have run.
        let fake = legacy(|req| match req.verb {
            "POST" => stream(vec![Step::Data(b"id: 1\nretry: 0\ndata:\n\n".to_vec())]),
            _ => text_reply(405, ""),
        });
        let mut client = connect(&fake);
        let e = client
            .call_tool("slow", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap_err();
        assert_eq!(
            e,
            ClientError::Lost {
                method: "tools/call".to_owned()
            }
        );
        assert_eq!(
            e.to_string(),
            "the server dropped the answer to tools/call; it may or may not have run"
        );
        assert_eq!(fake.trail()[3..], ["POST tools/call", "GET"]);

        // A stream without an event id cannot be asked for again.
        let fake = legacy(|_| stream(vec![event(&progress())]));
        let mut client = connect(&fake);
        let e = client
            .call_tool("slow", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap_err();
        assert!(matches!(e, ClientError::Lost { .. }), "{e}");
        assert_eq!(fake.trail()[3..], ["POST tools/call"]);

        // Three tries at most.
        let fake = legacy(|req| match req.verb {
            "POST" => stream(vec![Step::Data(b"id: 1\nretry: 0\ndata:\n\n".to_vec())]),
            _ => stream(vec![Step::Data(b"retry: 1\ndata:\n\n".to_vec())]),
        });
        let mut client = connect(&fake);
        let e = client
            .call_tool("slow", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap_err();
        assert!(matches!(e, ClientError::Lost { .. }), "{e}");
        assert_eq!(fake.trail()[3..], ["POST tools/call", "GET", "GET", "GET"]);
    }

    #[test]
    fn modern_stream_closed_early_is_sent_again_once_with_a_new_id() {
        let mut calls = 0;
        let fake = modern(move |req| {
            calls += 1;
            if calls == 1 {
                stream(vec![event(&progress())])
            } else {
                stream(vec![event(&ok(req, said("second time")))])
            }
        });
        let mut client = connect(&fake);
        let r = client
            .call_tool("t", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&r), "second time");
        let posts = fake.posts("tools/call");
        assert_eq!(posts.len(), 2);
        assert_ne!(posts[0].body["id"], posts[1].body["id"], "a new id");
        assert_eq!(posts[0].body["params"], posts[1].body["params"]);

        // Broken twice: lost.
        let fake = modern(|_| stream(vec![event(&progress())]));
        let mut client = connect(&fake);
        let e = client
            .call_tool("t", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap_err();
        assert!(matches!(e, ClientError::Lost { .. }), "{e}");
        assert_eq!(fake.posts("tools/call").len(), 2);
    }

    #[test]
    fn an_answer_read_before_the_transport_errs_still_counts() {
        // 2026-07-28: the probe and the call answered in event streams;
        // the transport reports "stopped" when the client stops reading
        // at the answer, as ai_core's WinHTTP does.
        let fake = Fake::new(|req| match req.method() {
            "server/discover" => stream(vec![event(&ok(req, discover_result())), Step::Hold]),
            _ => stream(vec![event(&ok(req, said("streamed"))), Step::Hold]),
        })
        .strict();
        let mut client = connect(&fake);
        assert!(matches!(client.era(), Era::Modern(_)), "{:?}", client.era());
        let r = client
            .call_tool("t", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&r), "streamed");
        assert_eq!(fake.posts("tools/call").len(), 1);

        // 2025: the answer to initialize in a stream. It counts, but its
        // session id went with the headers the transport kept, and the
        // connection says so.
        let fake = Fake::new(|req| match req.method() {
            "server/discover" => text_reply(404, "Not Found"),
            "initialize" => stream(vec![event(&ok(req, initialize_result())), Step::Hold])
                .with_header(SESSION_HEADER, "s1"),
            "notifications/initialized" => accepted(),
            _ => stream(vec![event(&ok(req, said("old streamed"))), Step::Hold]),
        })
        .strict();
        let mut client = connect(&fake);
        assert!(
            matches!(client.era(), Era::Legacy { session: None, .. }),
            "{:?}",
            client.era()
        );
        let tail = client.output_tail();
        assert!(
            tail.iter()
                .any(|l| l.contains("a session id the server gave is not known")),
            "{tail:?}"
        );
        let r = client
            .call_tool("t", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&r), "old streamed");
    }

    #[test]
    fn a_broken_stream_reported_as_an_error_is_resumed_or_sent_again() {
        // 2025: an event with an id, then the connection breaks; the rest
        // is asked for with Last-Event-ID, and the call is posted once.
        let call_id = Arc::new(Mutex::new(Value::Null));
        let id = call_id.clone();
        let fake = legacy(move |req| match (req.verb, req.method()) {
            ("POST", "tools/call") => {
                *id.lock().unwrap() = req.body["id"].clone();
                stream(vec![
                    Step::Data(
                        format!(
                            "id: ev-1\nretry: 10\ndata:\n\nid: ev-2\ndata: {}\n\n",
                            progress()
                        )
                        .into_bytes(),
                    ),
                    Step::Break,
                ])
            }
            ("GET", _) => {
                let answer =
                    json!({"jsonrpc": "2.0", "id": *id.lock().unwrap(), "result": said("done")});
                stream(vec![
                    Step::Data(format!("id: ev-3\ndata: {answer}\n\n").into_bytes()),
                    Step::Hold,
                ])
            }
            _ => text_reply(500, "unexpected"),
        })
        .strict();
        let mut client = connect(&fake);
        let r = client
            .call_tool("slow", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&r), "done");
        assert_eq!(fake.trail()[3..], ["POST tools/call", "GET"]);
        assert_eq!(fake.log()[4].header("Last-Event-ID"), Some("ev-2"));
        let tail = client.output_tail();
        assert!(
            tail.iter()
                .any(|l| l == "(the stream of tools/call broke: the answer stopped)"),
            "{tail:?}"
        );

        // 2026-07-28: the broken stream is sent again once, with a new id.
        let mut calls = 0;
        let fake = modern(move |req| {
            calls += 1;
            if calls == 1 {
                stream(vec![event(&progress()), Step::Break])
            } else {
                stream(vec![event(&ok(req, said("second time"))), Step::Hold])
            }
        })
        .strict();
        let mut client = connect(&fake);
        let r = client
            .call_tool("t", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&r), "second time");
        let posts = fake.posts("tools/call");
        assert_eq!(posts.len(), 2);
        assert_ne!(posts[0].body["id"], posts[1].body["id"]);

        // Nothing of the body arrived, or a JSON body broke off: no
        // answer, and nothing is sent again.
        for steps in [
            vec![Step::Break],
            vec![Step::Data(b"{\"jsonrpc\": \"2.0\"".to_vec()), Step::Break],
        ] {
            let mut steps = Some(steps);
            let fake = modern(move |_| Reply {
                status: 200,
                headers: Vec::new(),
                steps: steps.take().unwrap_or_default(),
            });
            let mut client = connect(&fake);
            let e = client
                .call_tool("t", &Map::new(), &mut User::default(), &go(), PATIENT)
                .unwrap_err();
            assert_eq!(e, ClientError::Io("the answer stopped".to_owned()));
            assert_eq!(fake.posts("tools/call").len(), 1);
        }
    }

    #[test]
    fn a_refused_answer_fails_only_the_request_that_waited_on_it() {
        let mut calls = 0;
        let fake = legacy(move |req| match req.method() {
            "tools/call" => {
                calls += 1;
                if calls == 1 {
                    stream(vec![
                        event(&json!({"jsonrpc": "2.0", "id": "p1", "method": "ping"})),
                        event(&ok(req, said("first"))),
                    ])
                } else {
                    json_reply(200, &ok(req, said("second")))
                }
            }
            // The answer to the ping is refused late, when the client has
            // moved on to its next call.
            "" => Reply {
                status: 500,
                headers: Vec::new(),
                steps: vec![
                    Step::Pause(Duration::from_millis(300)),
                    Step::Data(b"the server broke".to_vec()),
                ],
            },
            _ => text_reply(500, "unexpected"),
        });
        let mut client = connect(&fake);
        let r = client
            .call_tool("a", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&r), "first");
        let r = client
            .call_tool("b", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&r), "second");
        assert_eq!(
            fake.trail()[3..],
            ["POST tools/call", "POST answer", "POST tools/call"]
        );
    }

    /// A call answered with progress for it, progress for another token,
    /// and the result.
    fn with_progress(req: &Req) -> Reply {
        let token = req.body["params"]["_meta"]["progressToken"].clone();
        let note = |token: Value, n: u64| {
            json!({"jsonrpc": "2.0", "method": "notifications/progress",
                "params": {"progressToken": token, "progress": n, "total": 2, "message": "half"}})
        };
        stream(vec![
            event(&note(token, 1)),
            event(&note(json!("someone-else"), 5)),
            event(&ok(req, said("done"))),
        ])
    }

    #[test]
    fn the_calls_progress_reaches_the_callback() {
        for old in [false, true] {
            let fake = if old {
                legacy(|req| match req.method() {
                    "tools/call" => with_progress(req),
                    _ => text_reply(500, "unexpected"),
                })
            } else {
                modern(with_progress)
            };
            let mut client = connect(&fake);
            let seen = Arc::new(Mutex::new(Vec::new()));
            let s = seen.clone();
            client.set_progress(Some(Box::new(move |p: &Value| {
                s.lock().unwrap().push(p.clone());
            })));
            let r = client
                .call_tool("t", &Map::new(), &mut User::default(), &go(), PATIENT)
                .unwrap();
            assert_eq!(text(&r), "done");
            let call = &fake.posts("tools/call")[0];
            let sent = &call.body["params"]["_meta"];
            assert_eq!(sent["progressToken"], call.body["id"], "{call:?}");
            assert_eq!(sent.get(meta::VERSION).is_some(), !old, "{call:?}");
            assert_eq!(
                *seen.lock().unwrap(),
                [
                    json!({"progressToken": call.body["id"], "progress": 1, "total": 2, "message": "half"})
                ]
            );

            // No callback: progress is not asked for.
            client.set_progress(None);
            client
                .call_tool("t", &Map::new(), &mut User::default(), &go(), PATIENT)
                .unwrap();
            let call = &fake.posts("tools/call")[1];
            assert!(
                call.body["params"]["_meta"].get("progressToken").is_none(),
                "{call:?}"
            );
            assert_eq!(seen.lock().unwrap().len(), 1);
        }
    }

    #[test]
    fn legacy_http_server_request_answered_by_second_post() {
        let fake = legacy(|req| match req.method() {
            "tools/call" => stream(vec![
                event(&json!({"jsonrpc": "2.0", "id": "p1", "method": "ping"})),
                event(
                    &json!({"jsonrpc": "2.0", "id": "q1", "method": "elicitation/create",
                    "params": {"message": "Which colour?", "requestedSchema": {"type": "object",
                        "properties": {"colour": {"type": "string"}}}}}),
                ),
                Step::WaitFor(Box::new(|log| {
                    log.iter()
                        .any(|r| r.body["id"] == "q1" && r.body.get("result").is_some())
                })),
                event(&ok(req, said("painted blue"))),
            ]),
            // The answers to the server's requests.
            "" => accepted(),
            _ => text_reply(500, "unexpected"),
        });
        let mut client = connect(&fake);
        let mut user = User {
            answers: VecDeque::from([json!({"action": "accept", "content": {"colour": "blue"}})]),
            ..User::default()
        };
        let r = client
            .call_tool("paint", &Map::new(), &mut user, &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&r), "painted blue");
        assert_eq!(user.asked, ["Which colour?"]);
        assert_eq!(fake.posts("tools/call").len(), 1);
        let answers = fake.posts("");
        assert_eq!(answers.len(), 2);
        assert_eq!(
            answers[0].body,
            json!({"jsonrpc": "2.0", "id": "p1", "result": {}})
        );
        assert_eq!(
            answers[1].body,
            json!({"jsonrpc": "2.0", "id": "q1", "result": {"action": "accept", "content": {"colour": "blue"}}})
        );
        for a in &answers {
            assert_session(a, "s1");
            assert_eq!(a.header("Mcp-Method"), None);
        }

        // An answer the server does not take ends the call with the
        // reason, instead of waiting for the time limit.
        let fake = legacy(|req| match req.method() {
            "tools/call" => stream(vec![
                event(&json!({"jsonrpc": "2.0", "id": "p1", "method": "ping"})),
                Step::Hold,
            ]),
            _ => text_reply(500, "the server broke"),
        });
        let mut client = connect(&fake);
        let started = Instant::now();
        let e = client
            .call_tool("paint", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(
            e.to_string(),
            "the server did not take OpenStation's answer to its question: the server answered HTTP 500: the server broke"
        );
    }

    #[test]
    fn legacy_http_cancel_is_its_own_post() {
        let fake = legacy(|req| match req.method() {
            "tools/call" => stream(vec![Step::Hold]),
            _ => text_reply(500, "unexpected"),
        });
        let mut client = connect(&fake);
        let e = client
            .call_tool("slow", &Map::new(), &mut User::default(), &go(), SHORT)
            .unwrap_err();
        assert!(matches!(e, ClientError::Timeout { .. }), "{e}");
        fake.wait_for(|log| log.iter().any(|r| r.method() == "notifications/cancelled"));
        let call = &fake.posts("tools/call")[0];
        let cancel = &fake.posts("notifications/cancelled")[0];
        assert_eq!(
            cancel.body["params"],
            json!({"requestId": call.body["id"], "reason": "no answer in time"})
        );
        assert_session(cancel, "s1");
        assert_eq!(fake.posts("tools/call").len(), 1);

        // The user's Stop too.
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let pressed = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            flag.store(true, Ordering::Relaxed);
        });
        let e = client
            .call_tool("slow", &Map::new(), &mut User::default(), &stop, PATIENT)
            .unwrap_err();
        pressed.join().unwrap();
        assert_eq!(e, ClientError::Cancelled);
        fake.wait_for(|log| {
            log.iter()
                .filter(|r| r.method() == "notifications/cancelled")
                .count()
                == 2
        });
        let cancel = &fake.posts("notifications/cancelled")[1];
        assert_eq!(cancel.body["params"]["reason"], "the user stopped the call");
        assert_eq!(
            cancel.body["params"]["requestId"],
            fake.posts("tools/call")[1].body["id"]
        );
    }

    #[test]
    fn modern_http_cancel_closes_the_stream_and_posts_nothing() {
        let fake = modern(|req| match req.method() {
            "tools/call" => stream(vec![Step::Hold]),
            _ => text_reply(500, "unexpected"),
        });
        let mut client = connect(&fake);
        let started = Instant::now();
        let e = client
            .call_tool("slow", &Map::new(), &mut User::default(), &go(), SHORT)
            .unwrap_err();
        assert!(matches!(e, ClientError::Timeout { .. }), "{e}");
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "the slow server held nothing"
        );
        let patience = Instant::now() + PATIENT;
        while fake.closed.load(Ordering::Relaxed) == 0 {
            assert!(Instant::now() < patience, "the stream was not closed");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(fake.trail(), ["POST server/discover", "POST tools/call"]);
    }

    #[test]
    fn sending_does_not_wait_for_a_slow_server() {
        // Requests are held open; a notification is taken at once.
        let fake = Fake::new(|req| {
            if req.body.get("id").is_some() {
                stream(vec![Step::Hold])
            } else {
                accepted()
            }
        });
        let mut conn = HttpConn::new(fake.clone(), URL, Vec::new()).unwrap();
        let started = Instant::now();
        for n in 1..=5 {
            conn.send(&rpc::request(&json!(n), "tools/list", json!({})))
                .unwrap();
            conn.send(&rpc::notification("notifications/x", json!({})))
                .unwrap();
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "send did not wait"
        );
        assert_eq!(conn.recv(Duration::from_millis(20)).unwrap(), None);
        // Each new request gave the one before up: its stream is closed.
        let patience = Instant::now() + PATIENT;
        while fake.closed.load(Ordering::Relaxed) < 4 {
            assert!(Instant::now() < patience, "older streams were not closed");
            std::thread::sleep(Duration::from_millis(5));
        }
        conn.close();
        assert!(conn.send(&rpc::notification("x", json!({}))).is_err());
        let patience = Instant::now() + PATIENT;
        while fake.closed.load(Ordering::Relaxed) < 5 {
            assert!(Instant::now() < patience, "closing closed the last stream");
            std::thread::sleep(Duration::from_millis(5));
        }

        // A notification the server holds on to does not outlive the
        // connection either.
        let held = Fake::new(|_| stream(vec![Step::Hold]));
        let mut conn = HttpConn::new(held.clone(), URL, Vec::new()).unwrap();
        conn.send(&rpc::notification("notifications/x", json!({})))
            .unwrap();
        held.wait_for(|log| !log.is_empty());
        conn.close();
        let patience = Instant::now() + PATIENT;
        while held.closed.load(Ordering::Relaxed) < 1 {
            assert!(Instant::now() < patience, "the held POST was not ended");
            std::thread::sleep(Duration::from_millis(5));
        }

        // Only web addresses.
        let e = HttpConn::new(fake, "file:///mcp", Vec::new()).unwrap_err();
        assert!(e.to_string().contains("not a web address"), "{e}");
    }

    #[test]
    fn an_http_connection_can_move_to_a_worker_thread() {
        fn sendable<T: Send>() {}
        sendable::<HttpConn>();
        fn shareable<T: Send + Sync + ?Sized>() {}
        shareable::<dyn Poster>();
    }
}
