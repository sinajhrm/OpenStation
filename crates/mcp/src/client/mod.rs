//! The client side: OpenStation's assistant using the tools of other MCP
//! servers (M8 stage 5).
//!
//! A [`Client`] talks to one server over a [`Conn`]. This module holds
//! what is the same for every transport, the stdio transport
//! ([`StdioConn`]) and the Streamable HTTP transport ([`HttpConn`]); it
//! never starts a program and opens no connection of its own (HTTP goes
//! through the application's [`Poster`]).
//!
//! - **Which generation the server speaks** is found by asking
//!   `server/discover` first (2026-07-28 stdio rules). A description of
//!   the server means 2026-07-28. An "unsupported protocol version" error
//!   (`-32022`) also means a 2026 server: another of this client's 2026
//!   versions it lists is tried, and `initialize` is not. Any other
//!   error, or no answer in time, means a 2025 server: the `initialize`
//!   handshake follows, then `notifications/initialized`.
//! - **2026-07-28** requests each carry the protocol version, this
//!   client's capabilities (form elicitation) and its name in `_meta`. A
//!   tool that needs the user's input answers `input_required`; the
//!   questions go to [`AskUser`], and the call is sent again with a new
//!   id, the answers under the server's own keys, and the server's
//!   `requestState` word for word (or none when it sent none).
//! - **2025** servers ask by sending requests while a call is open:
//!   `elicitation/create` in form mode goes to [`AskUser`], `ping` is
//!   answered, and everything this client did not declare (sampling,
//!   roots, URL-mode elicitation) is refused with an error answer.
//! - A call that takes too long, or that the user stops, is given up
//!   with `notifications/cancelled` naming its request.
//!
//! - Over **Streamable HTTP** the transport adds what HTTP needs (see
//!   [`HttpConn`]): the protocol headers, the 2025 session, reading event
//!   streams, asking a 2025 server for the rest of a broken stream, and
//!   mirroring `x-mcp-header` parameters. Which generation an HTTP server
//!   speaks is read from the HTTP answer to `server/discover`.
//!
//! Left for later: listening for 2026-07-28 change notifications
//! (`subscriptions/listen`); a caller lists the tools again when the
//! list's `ttlMs` has run out ([`Client::tools_ttl_ms`]).

mod conn;
mod http;
mod sse;

pub use conn::{Conn, StdioConn, TAIL_LINES};
pub use http::{HttpConn, Poster};

use crate::rpc::{self, Incoming};
use crate::session::ToolResult;
use crate::{LEGACY, MODERN, code, meta};
use serde_json::{Map, Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long a server gets to answer the first question
/// (`server/discover`), and then `initialize`, unless the caller says
/// otherwise. An OpenStation choice.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a tool call gets unless the caller says otherwise. An
/// OpenStation choice.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// Most times one tool call is sent again with the user's answers (the
/// same number of rounds OpenStation's own server asks at most).
const MAX_INPUT_ROUNDS: usize = 6;

/// Most pages of one tool list. An OpenStation choice: a guard against a
/// server whose cursors never end.
const MAX_PAGES: usize = 500;

/// How often a waiting call looks at its stop flag.
const POLL: Duration = Duration::from_millis(50);

/// The 2026 versions this client speaks, the preferred one first.
const MODERN_VERSIONS: [&str; 1] = [MODERN];

/// Who the client is, as told to the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInfo {
    /// The program's name (`OpenStation`).
    pub name: String,
    /// The program's version.
    pub version: String,
}

/// Which generation of the protocol a server speaks.
#[derive(Debug, Clone, PartialEq)]
pub enum Era {
    /// 2026-07-28, stateless: the version every request names.
    Modern(String),
    /// A 2025 version, agreed by `initialize`.
    Legacy {
        /// The version the server chose.
        version: String,
        /// The server's capabilities, as it gave them.
        caps: Value,
        /// The session id of a Streamable HTTP server; none on stdio.
        session: Option<String>,
    },
}

impl Era {
    /// A 2026-07-28 server.
    #[must_use]
    pub fn is_modern(&self) -> bool {
        matches!(self, Self::Modern(_))
    }

    /// The protocol version in use.
    #[must_use]
    pub fn version(&self) -> &str {
        match self {
            Self::Modern(version) | Self::Legacy { version, .. } => version,
        }
    }
}

/// A tool a server offers.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerTool {
    /// Its name, as the server calls it.
    pub name: String,
    /// A display name, when the server gives one.
    pub title: Option<String>,
    /// What it does (empty when the server does not say).
    pub description: String,
    /// The JSON Schema of its arguments.
    pub input_schema: Value,
    /// The server's `readOnlyHint`, when given. A hint from the server,
    /// to be believed only for a server the user trusts.
    pub read_only: Option<bool>,
    /// The server's `destructiveHint`, when given. Also only a hint.
    pub destructive: Option<bool>,
    /// The whole `Tool` object as the server sent it.
    pub raw: Value,
}

/// A question a server puts to the user.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ServerAsk {
    /// A form to fill in (form-mode elicitation).
    Form {
        /// What is asked.
        message: String,
        /// The form: a flat JSON Schema object (`requestedSchema`).
        schema: Value,
    },
}

/// Whoever answers a server's questions: the user, through the window.
pub trait AskUser: Send {
    /// Put the question of the server named `server` to the user. The
    /// answer is an elicitation result: `{"action": "accept", "content":
    /// {…}}`, `{"action": "decline"}` or `{"action": "cancel"}`. Anything
    /// else is sent on as `cancel`.
    fn ask(&mut self, server: &str, q: &ServerAsk) -> Value;
}

/// Nobody to ask: every question counts as dismissed.
struct NoAsk;

impl AskUser for NoAsk {
    fn ask(&mut self, _: &str, _: &ServerAsk) -> Value {
        json!({"action": "cancel"})
    }
}

/// Why a client could not do what was asked.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ClientError {
    /// The server stopped or closed the connection. Holds the last lines
    /// of its error output (empty when it wrote none).
    Exited(String),
    /// A message could not be sent, or the connection could not be set
    /// up.
    Io(String),
    /// No answer in time. The request was given up (and, after the
    /// handshake, cancelled at the server).
    Timeout {
        /// The method that was not answered.
        method: String,
        /// How long was waited.
        after: Duration,
        /// Requests the server sent meanwhile that 2026-07-28 does not
        /// allow on this connection; they were not answered.
        unanswered: Vec<String>,
    },
    /// The caller's stop flag was set.
    Cancelled,
    /// The server answered with a JSON-RPC error.
    Rpc {
        /// The method that was refused.
        method: String,
        /// The error's code ([`crate::code`]).
        code: i64,
        /// The server's sentence.
        message: String,
        /// More, when the server sent it.
        data: Option<Value>,
    },
    /// The server did something the protocol, or what this client
    /// offers, does not allow. The text says what.
    Protocol(String),
    /// A Streamable HTTP server answered with an HTTP status and no
    /// JSON-RPC answer to the request.
    Http {
        /// The status code.
        status: u16,
        /// What the body said (short, on one line; empty when nothing).
        said: String,
    },
    /// The server dropped the answer: a Streamable HTTP stream ended
    /// before it, and it could not be had another way. The request may
    /// or may not have been carried out.
    Lost {
        /// The method whose answer was lost.
        method: String,
    },
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exited(tail) => {
                f.write_str("the server stopped or closed the connection")?;
                let last: Vec<&str> = tail.lines().rev().take(5).collect();
                if !last.is_empty() {
                    let last: Vec<&str> = last.into_iter().rev().collect();
                    write!(f, "; the last it wrote: {}", last.join(" | "))?;
                }
                Ok(())
            }
            Self::Io(why) => write!(f, "the server could not be reached: {why}"),
            Self::Timeout {
                method,
                after,
                unanswered,
            } => {
                write!(
                    f,
                    "the server did not answer {method} within {}",
                    seconds(*after)
                )?;
                if !unanswered.is_empty() {
                    write!(
                        f,
                        "; meanwhile it sent {} as a request, which a 2026-07-28 server may not do on this connection, so it got no answer",
                        unanswered.join(", ")
                    )?;
                }
                Ok(())
            }
            Self::Cancelled => f.write_str("the call was stopped before the server answered"),
            Self::Rpc {
                method,
                code,
                message,
                ..
            } => write!(f, "the server refused {method}: {message} (code {code})"),
            Self::Protocol(why) => f.write_str(why),
            Self::Http { status, said } => {
                write!(f, "the server answered HTTP {status}")?;
                if said.is_empty() {
                    Ok(())
                } else {
                    write!(f, ": {said}")
                }
            }
            Self::Lost { method } => write!(
                f,
                "the server dropped the answer to {method}; it may or may not have run"
            ),
        }
    }
}

impl std::error::Error for ClientError {}

/// A duration as text: `10 s`, `0.2 s`.
fn seconds(d: Duration) -> String {
    if d.subsec_millis() == 0 {
        format!("{} s", d.as_secs())
    } else {
        format!("{:.1} s", d.as_secs_f64())
    }
}

/// How requests the server sends are treated while this side waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rules {
    /// Before the generation is known: a ping is answered, everything
    /// else refused. A request given up here is not cancelled (a 2025
    /// client must not cancel `initialize`, and a server that stays
    /// silent to `server/discover` is a 2025 server that has not been
    /// greeted yet).
    Handshake,
    /// 2025: form elicitation goes to the user, a ping is answered,
    /// everything else is refused.
    Legacy,
    /// 2026-07-28: the server must not send requests on stdio and the
    /// client must not write responses, so they are only counted.
    Modern,
}

/// What one request-and-answer needs besides the request.
struct Turn<'a> {
    rules: Rules,
    ask: &'a mut dyn AskUser,
    /// The server's name, for the user.
    server: &'a str,
    cancel: Option<&'a AtomicBool>,
    timeout: Duration,
    /// Set when the server says its tool list changed.
    changed: &'a mut bool,
    /// Where the request's progress goes; when there is one the request
    /// asks for progress.
    progress: Option<ProgressRef<'a>>,
}

/// A borrowed [`Progress`].
type ProgressRef<'a> = &'a mut (dyn FnMut(&Value) + Send);

impl Turn<'_> {
    fn stopped(&self) -> bool {
        self.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    }
}

/// The connection and the request ids used on it.
struct Link {
    conn: Box<dyn Conn>,
    next_id: u64,
}

impl Link {
    /// Send a request and wait for its answer, handling what the server
    /// sends meanwhile. Every request gets an id never used before on
    /// this connection.
    fn exchange(
        &mut self,
        method: &str,
        params: Value,
        turn: &mut Turn<'_>,
    ) -> Result<Value, ClientError> {
        if turn.stopped() {
            return Err(ClientError::Cancelled);
        }
        let id = json!(self.next_id);
        self.next_id += 1;
        let mut params = params;
        if turn.progress.is_some()
            && let Some(obj) = params.as_object_mut()
        {
            // Progress is asked for with a token in `_meta`, unique among
            // the requests in flight (2025-11-25 and 2026-07-28, Progress):
            // the request's own id, never used twice on a connection.
            let meta = obj.entry("_meta").or_insert_with(|| json!({}));
            if let Some(meta) = meta.as_object_mut() {
                meta.insert("progressToken".to_owned(), id.clone());
            }
        }
        self.conn.send(&rpc::request(&id, method, params))?;
        let started = Instant::now();
        // A wait too long to be added to the clock is, in practice, no
        // limit: a day stands in for it.
        let mut deadline = started
            .checked_add(turn.timeout)
            .or_else(|| started.checked_add(Duration::from_secs(86_400)))
            .unwrap_or(started);
        let mut unanswered = Vec::new();
        loop {
            if turn.stopped() {
                self.give_up(&id, turn.rules, "the user stopped the call");
                return Err(ClientError::Cancelled);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.give_up(&id, turn.rules, "no answer in time");
                return Err(ClientError::Timeout {
                    method: method.to_owned(),
                    after: turn.timeout,
                    unanswered,
                });
            }
            let wait = if turn.cancel.is_some() {
                left.min(POLL)
            } else {
                left
            };
            match self.conn.recv(wait)? {
                None => {}
                Some(Incoming::Response { id: rid, outcome }) => {
                    if rid == id {
                        return outcome.map_err(|e| rpc_error(method, &e));
                    }
                    // The late answer to a request given up on earlier.
                }
                Some(Incoming::Notification { method: m, params }) => {
                    if m == "notifications/tools/list_changed" {
                        *turn.changed = true;
                    } else if m == "notifications/progress"
                        && params.get("progressToken") == Some(&id)
                        && let Some(progress) = turn.progress.as_deref_mut()
                    {
                        progress(&params);
                    }
                    // Log lines, progress of other requests and the
                    // like: nothing to do.
                }
                Some(Incoming::Request {
                    id: rid,
                    method: m,
                    params,
                }) => {
                    if turn.rules == Rules::Modern {
                        unanswered.push(m);
                        continue;
                    }
                    let asked = Instant::now();
                    let reply = answer(&rid, &m, &params, turn);
                    // The time the user took over a form is not the
                    // server's: the call gets it back.
                    deadline = deadline.checked_add(asked.elapsed()).unwrap_or(deadline);
                    self.conn.send(&reply)?;
                }
            }
        }
    }

    /// Tell the server a request is no longer waited for.
    fn give_up(&mut self, id: &Value, rules: Rules, reason: &str) {
        if rules == Rules::Handshake {
            return;
        }
        // If this cannot be sent the server is gone, which the next
        // request will say.
        let _ = self.conn.send(&rpc::notification(
            "notifications/cancelled",
            json!({"requestId": id, "reason": reason}),
        ));
    }
}

/// The answer to a request the server sent (2025, or before the
/// generation is known).
fn answer(id: &Value, method: &str, params: &Value, turn: &mut Turn<'_>) -> Value {
    match method {
        "ping" => rpc::result(id, json!({})),
        "elicitation/create" if turn.rules == Rules::Legacy => match form_of(params) {
            Ok(q) => rpc::result(id, elicit_result(turn.ask.ask(turn.server, &q))),
            Err(mode) => rpc::error(
                id,
                code::INVALID_PARAMS,
                &format!("this client declared form elicitation only, not the mode {mode}"),
                None,
            ),
        },
        // Sampling, roots and the rest were never declared.
        _ => rpc::error(
            id,
            code::METHOD_NOT_FOUND,
            &format!("Method not found: {method}"),
            None,
        ),
    }
}

/// The form of an `elicitation/create` request.
///
/// # Errors
/// The mode it names, when that is not the form mode (a request without
/// a mode is a form).
fn form_of(params: &Value) -> Result<ServerAsk, String> {
    match params.get("mode") {
        None | Some(Value::Null) => {}
        Some(Value::String(mode)) if mode == "form" => {}
        Some(Value::String(mode)) => return Err(mode.clone()),
        Some(other) => return Err(other.to_string()),
    }
    Ok(ServerAsk::Form {
        message: params
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        schema: params
            .get("requestedSchema")
            .cloned()
            .unwrap_or_else(|| json!({"type": "object", "properties": {}})),
    })
}

/// What [`AskUser`] answered, as an elicitation result: anything that
/// names none of the three actions counts as dismissed.
fn elicit_result(answer: Value) -> Value {
    let known = answer
        .get("action")
        .and_then(Value::as_str)
        .is_some_and(|a| matches!(a, "accept" | "decline" | "cancel"));
    if known {
        answer
    } else {
        json!({"action": "cancel"})
    }
}

/// A JSON-RPC error object as a [`ClientError`].
fn rpc_error(method: &str, e: &Value) -> ClientError {
    ClientError::Rpc {
        method: method.to_owned(),
        code: e.get("code").and_then(Value::as_i64).unwrap_or(0),
        message: e
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("no reason given")
            .to_owned(),
        data: e.get("data").cloned(),
    }
}

/// The `_meta` every 2026-07-28 request carries.
fn meta_of(version: &str, info: &ClientInfo) -> Value {
    json!({
        meta::VERSION: version,
        meta::CAPABILITIES: {"elicitation": {"form": {}}},
        meta::CLIENT_INFO: {"name": info.name, "version": info.version},
    })
}

/// The strings of a JSON list; `None` when it is not a list.
fn strings(v: Option<&Value>) -> Option<Vec<String>> {
    Some(
        v?.as_array()?
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
    )
}

/// What a server said about itself when the connection was made.
struct Hello {
    era: Era,
    server_info: Value,
    instructions: Option<String>,
    capabilities: Value,
}

impl Hello {
    fn new(era: Era, server_info: Option<&Value>, result: &Value) -> Self {
        Self {
            era,
            server_info: server_info.cloned().unwrap_or(Value::Null),
            instructions: result
                .get("instructions")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            capabilities: result
                .get("capabilities")
                .cloned()
                .unwrap_or_else(|| json!({})),
        }
    }
}

/// What `server/discover` found.
enum Probed {
    /// A 2026-07-28 server.
    Modern(Hello),
    /// A 2025 server; holds what the probe got, when it was sent.
    Legacy(Option<String>),
}

/// One request before the generation is known.
fn handshake(
    link: &mut Link,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, ClientError> {
    let mut changed = false;
    link.exchange(
        method,
        params,
        &mut Turn {
            rules: Rules::Handshake,
            ask: &mut NoAsk,
            server: "",
            cancel: None,
            timeout,
            changed: &mut changed,
            progress: None,
        },
    )
}

/// Ask `server/discover`, in the 2026 versions `ours` (the preferred one
/// first; none: do not ask).
fn discover(
    link: &mut Link,
    info: &ClientInfo,
    timeout: Duration,
    ours: &[&str],
) -> Result<Probed, ClientError> {
    let Some(mut version) = ours.first().copied() else {
        return Ok(Probed::Legacy(None));
    };
    let mut tried = Vec::new();
    loop {
        tried.push(version);
        let params = json!({"_meta": meta_of(version, info)});
        match handshake(link, "server/discover", params, timeout) {
            Ok(result) => {
                // Only a description that lists versions is a 2026
                // server's; any other result is treated like an error.
                let Some(speaks) = strings(result.get("supportedVersions")) else {
                    return Ok(Probed::Legacy(Some(
                        "an answer that does not describe a 2026-07-28 server".to_owned(),
                    )));
                };
                let Some(agreed) = ours.iter().copied().find(|v| speaks.iter().any(|s| s == v))
                else {
                    return Err(no_common_version(&speaks));
                };
                let server_info = result.get("_meta").and_then(|m| m.get(meta::SERVER_INFO));
                return Ok(Probed::Modern(Hello::new(
                    Era::Modern(agreed.to_owned()),
                    server_info,
                    &result,
                )));
            }
            // A 2026 server that does not speak this version: never the
            // older handshake. Another version of ours it lists is tried.
            Err(ClientError::Rpc {
                code: code::UNSUPPORTED_VERSION,
                data,
                ..
            }) => {
                let speaks =
                    strings(data.as_ref().and_then(|d| d.get("supported"))).unwrap_or_default();
                match ours
                    .iter()
                    .copied()
                    .find(|v| !tried.contains(v) && speaks.iter().any(|s| s == v))
                {
                    Some(next) => version = next,
                    None => return Err(no_common_version(&speaks)),
                }
            }
            // Any other error, whatever its code, or no answer: 2025. Over
            // HTTP the transport turns every answer that is not a 2026
            // server's into an HTTP error.
            Err(
                e @ (ClientError::Rpc { .. }
                | ClientError::Timeout { .. }
                | ClientError::Http { .. }),
            ) => {
                return Ok(Probed::Legacy(Some(e.to_string())));
            }
            Err(e) => return Err(e),
        }
    }
}

/// A 2026 server and this client share no version.
fn no_common_version(speaks: &[String]) -> ClientError {
    let theirs = if speaks.is_empty() {
        "versions it did not name".to_owned()
    } else {
        speaks.join(", ")
    };
    let mut text = format!(
        "this server speaks MCP {theirs}; OpenStation speaks {}",
        crate::supported_versions().join(", ")
    );
    if speaks.iter().any(|s| LEGACY.contains(&s.as_str())) {
        text.push_str(
            " (the server answered as a 2026 server, so the 2025 handshake was not tried)",
        );
    }
    ClientError::Protocol(text)
}

/// The 2025 handshake: `initialize`, then `notifications/initialized`.
fn initialize(
    link: &mut Link,
    info: &ClientInfo,
    timeout: Duration,
    probe: Option<&str>,
) -> Result<Hello, ClientError> {
    let params = json!({
        "protocolVersion": LEGACY[0],
        // An empty object declares form elicitation in every 2025
        // version that has elicitation.
        "capabilities": {"elicitation": {}},
        "clientInfo": {"name": info.name, "version": info.version},
    });
    let result = handshake(link, "initialize", params, timeout).map_err(|e| {
        // ASSUMPTION: a server of the deprecated HTTP+SSE transport
        // (2024-11-05) refuses a POSTed initialize with a 4xx status (the
        // 2025 specifications' backwards-compatibility notes). OpenStation
        // does not speak that transport, and says so.
        let old_transport = if matches!(e, ClientError::Http { status: 400..=499, .. }) {
            " If this is a server of the older HTTP+SSE transport (2024-11-05), OpenStation does not support that deprecated transport."
        } else {
            ""
        };
        match (&e, probe) {
            (
                ClientError::Rpc { .. } | ClientError::Timeout { .. } | ClientError::Http { .. },
                Some(probe),
            ) => ClientError::Protocol(format!(
                "this does not answer as an MCP server OpenStation can use. As a 2026-07-28 server: {probe}. As a 2025 server: {e}.{old_transport}"
            )),
            (ClientError::Http { .. }, None) if !old_transport.is_empty() => {
                ClientError::Protocol(format!("{e}.{old_transport}"))
            }
            _ => e,
        }
    })?;
    let version = result
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or("");
    if !LEGACY.contains(&version) {
        let chose = if version.is_empty() {
            "no protocol version".to_owned()
        } else {
            format!("the protocol version {version}")
        };
        // Returning drops the connection: a client that does not speak
        // the server's version disconnects.
        return Err(ClientError::Protocol(format!(
            "the server chose {chose} in initialize; OpenStation speaks {}",
            crate::supported_versions().join(", ")
        )));
    }
    link.conn
        .send(&rpc::notification("notifications/initialized", json!({})))?;
    let caps = result
        .get("capabilities")
        .cloned()
        .unwrap_or_else(|| json!({}));
    Ok(Hello::new(
        Era::Legacy {
            version: version.to_owned(),
            caps,
            session: link.conn.session(),
        },
        result.get("serverInfo"),
        &result,
    ))
}

/// One `Tool` object of a tool list.
///
/// # Errors
/// Why the tool is left out, for the user.
fn tool_of(raw: &Value) -> Result<ServerTool, String> {
    let name = raw
        .get("name")
        .and_then(Value::as_str)
        .filter(|n| !n.is_empty())
        .ok_or("a tool without a name was left out")?;
    // OpenStation does not offer tasks, so a tool that only runs as one
    // could never be called.
    let task = raw
        .get("execution")
        .and_then(|e| e.get("taskSupport"))
        .and_then(Value::as_str);
    if task == Some("required") {
        return Err(format!(
            "the tool {name} was left out: it only runs as a task, which OpenStation does not offer"
        ));
    }
    let annotations = raw.get("annotations");
    let hint = |key: &str| {
        annotations
            .and_then(|a| a.get(key))
            .and_then(Value::as_bool)
    };
    Ok(ServerTool {
        name: name.to_owned(),
        title: raw
            .get("title")
            .or_else(|| annotations.and_then(|a| a.get("title")))
            .and_then(Value::as_str)
            .map(str::to_owned),
        description: raw
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        input_schema: raw
            .get("inputSchema")
            .filter(|s| s.is_object())
            .cloned()
            .unwrap_or_else(|| json!({"type": "object"})),
        read_only: hint("readOnlyHint"),
        destructive: hint("destructiveHint"),
        raw: raw.clone(),
    })
}

/// A `CallToolResult` object.
fn tool_result(result: &Map<String, Value>) -> ToolResult {
    ToolResult {
        content: result
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        structured: result
            .get("structuredContent")
            .filter(|s| !s.is_null())
            .cloned(),
        is_error: result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

/// Answer the requests of an `input_required` result (2026-07-28): the
/// answers under the server's own keys.
///
/// # Errors
/// The server asked for something this client never declared; the user
/// is then asked nothing.
fn answer_inputs(
    requests: &Map<String, Value>,
    ask: &mut dyn AskUser,
    server: &str,
) -> Result<Map<String, Value>, ClientError> {
    let not_offered = |what: &str| {
        ClientError::Protocol(format!(
            "the server {server} asked for {what}, which OpenStation does not offer"
        ))
    };
    let mut forms = Vec::new();
    for (key, request) in requests {
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        if method != "elicitation/create" {
            return Err(not_offered(if method.is_empty() {
                "something without a method"
            } else {
                method
            }));
        }
        match form_of(request.get("params").unwrap_or(&Value::Null)) {
            Ok(q) => forms.push((key, q)),
            Err(mode) => return Err(not_offered(&format!("elicitation in the mode {mode}"))),
        }
    }
    let mut answers = Map::new();
    for (key, q) in forms {
        answers.insert(key.clone(), elicit_result(ask.ask(server, &q)));
    }
    Ok(answers)
}

/// Where the progress of tool calls goes: each `notifications/progress`
/// for the call in flight, as its `params` ([`Client::set_progress`]).
pub type Progress = Box<dyn FnMut(&Value) + Send>;

/// A connection to one MCP server, past the handshake.
pub struct Client {
    link: Link,
    era: Era,
    info: ClientInfo,
    name: String,
    server_info: Value,
    instructions: Option<String>,
    capabilities: Value,
    /// How long a page of the tool list may take.
    list_timeout: Duration,
    warnings: Vec<String>,
    tools_ttl_ms: Option<u64>,
    /// The server said its tool list changed since [`Client::list_tools`]
    /// was last called (2025 servers; see the module text for 2026).
    pub tools_changed: bool,
    /// Where the progress of tool calls goes ([`Client::set_progress`]).
    progress: Option<Progress>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("name", &self.name)
            .field("era", &self.era)
            .field("tools_changed", &self.tools_changed)
            .field("progress", &self.progress.is_some())
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Connect: find out which generation the server speaks and, for a
    /// 2025 server, do the handshake. `timeout` is how long each of the
    /// two questions may take ([`CONNECT_TIMEOUT`]), and afterwards how
    /// long a page of the tool list may take, until
    /// [`Client::set_list_timeout`] gives that its own time.
    ///
    /// # Errors
    /// The server is gone, speaks no version this client speaks, or
    /// answers neither question. The connection is closed.
    pub fn connect(
        conn: Box<dyn Conn>,
        info: ClientInfo,
        timeout: Duration,
    ) -> Result<Self, ClientError> {
        Self::open(conn, info, timeout, &MODERN_VERSIONS)
    }

    /// Connect to a server already known to be a 2025 one (the caller
    /// remembers it from an earlier [`Client::era`]): `initialize` is
    /// sent at once, without the `server/discover` question such a
    /// server may take the whole timeout not to answer.
    ///
    /// # Errors
    /// As [`Client::connect`].
    pub fn connect_legacy(
        conn: Box<dyn Conn>,
        info: ClientInfo,
        timeout: Duration,
    ) -> Result<Self, ClientError> {
        Self::open(conn, info, timeout, &[])
    }

    fn open(
        conn: Box<dyn Conn>,
        info: ClientInfo,
        timeout: Duration,
        modern: &[&str],
    ) -> Result<Self, ClientError> {
        let mut link = Link { conn, next_id: 1 };
        let hello = match discover(&mut link, &info, timeout, modern)? {
            Probed::Modern(hello) => hello,
            Probed::Legacy(probe) => initialize(&mut link, &info, timeout, probe.as_deref())?,
        };
        let name = hello
            .server_info
            .get("name")
            .and_then(Value::as_str)
            .filter(|n| !n.is_empty())
            .unwrap_or("the MCP server")
            .to_owned();
        Ok(Self {
            link,
            era: hello.era,
            info,
            name,
            server_info: hello.server_info,
            instructions: hello.instructions,
            capabilities: hello.capabilities,
            list_timeout: timeout,
            warnings: Vec::new(),
            tools_ttl_ms: None,
            tools_changed: false,
            progress: None,
        })
    }

    /// Where the progress of tool calls goes from here on (`None`: no
    /// longer asked for). While there is one, every `tools/call` asks the
    /// server for progress (a `progressToken` in its `_meta`), and each
    /// `notifications/progress` for the call in flight is handed over as
    /// its `params` (`progressToken`, `progress`, and `total` and
    /// `message` when the server gives them). A server may send none.
    pub fn set_progress(&mut self, progress: Option<Progress>) {
        self.progress = progress;
    }

    /// The generation the server speaks. It holds for as long as the
    /// server runs, so a caller may remember it for
    /// [`Client::connect_legacy`].
    #[must_use]
    pub fn era(&self) -> &Era {
        &self.era
    }

    /// The server's name and version as it gave them (`null` when it
    /// gave none).
    #[must_use]
    pub fn server_info(&self) -> &Value {
        &self.server_info
    }

    /// How to use the server, in its own words, when it says.
    #[must_use]
    pub fn instructions(&self) -> Option<&str> {
        self.instructions.as_deref()
    }

    /// What the server offers (its `capabilities`).
    #[must_use]
    pub fn capabilities(&self) -> &Value {
        &self.capabilities
    }

    /// The name the user is shown when the server asks something: the
    /// server's own, until [`Client::set_name`] gives another.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Call the server by the name the user gave it.
    pub fn set_name(&mut self, name: impl Into<String>) {
        self.name = name.into();
    }

    /// How long the server may take over each page of its tool list
    /// from here on. Until this is called it is the time given to
    /// [`Client::connect`]; a server that is slow to put its list
    /// together (one that loads its tools when first asked) needs more
    /// than a server needs to say hello.
    pub fn set_list_timeout(&mut self, timeout: Duration) {
        self.list_timeout = timeout;
    }

    /// Tools left out of the last lists, each with the reason, for the
    /// user. Taking them empties the list.
    pub fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.warnings)
    }

    /// How long the last tool list may be kept before asking again, in
    /// milliseconds (2026-07-28 `ttlMs`; the shortest of its pages).
    /// `None`: the server did not say, so ask again when it matters.
    #[must_use]
    pub fn tools_ttl_ms(&self) -> Option<u64> {
        self.tools_ttl_ms
    }

    /// What the server wrote besides its messages (its error output),
    /// newest last.
    #[must_use]
    pub fn output_tail(&self) -> Vec<String> {
        self.link.conn.output_tail()
    }

    /// One request in the server's generation.
    fn request(
        &mut self,
        method: &str,
        mut params: Map<String, Value>,
        ask: &mut dyn AskUser,
        cancel: Option<&AtomicBool>,
        timeout: Duration,
    ) -> Result<Value, ClientError> {
        let rules = match &self.era {
            Era::Modern(version) => {
                params.insert("_meta".to_owned(), meta_of(version, &self.info));
                Rules::Modern
            }
            Era::Legacy { .. } => Rules::Legacy,
        };
        let progress = if method == "tools/call" {
            self.progress.as_deref_mut().map(|p| p as ProgressRef<'_>)
        } else {
            None
        };
        let answer = self.link.exchange(
            method,
            Value::Object(params),
            &mut Turn {
                rules,
                ask,
                server: &self.name,
                cancel,
                timeout,
                changed: &mut self.tools_changed,
                progress,
            },
        );
        // A Streamable HTTP server that forgot its session got a new one.
        if let Era::Legacy { session, .. } = &mut self.era {
            *session = self.link.conn.session();
        }
        answer
    }

    /// Every tool the server offers, following its pages. Tools this
    /// client cannot call are left out, with a line in
    /// [`Client::take_warnings`]. Clears [`Client::tools_changed`].
    ///
    /// On stdio an `x-mcp-header` annotation in a tool's schema means
    /// nothing and is left as it is. Over Streamable HTTP a tool whose
    /// annotations break the rules is left out (2026-07-28: clients must
    /// reject such tools), and the others' marked parameters travel as
    /// headers too.
    ///
    /// # Errors
    /// The server is gone, refused, took too long, or its pages never
    /// end.
    pub fn list_tools(&mut self) -> Result<Vec<ServerTool>, ClientError> {
        self.tools_changed = false;
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen: Vec<String> = Vec::new();
        let mut ttl = Some(u64::MAX);
        for _ in 0..MAX_PAGES {
            let mut params = Map::new();
            if let Some(c) = &cursor {
                params.insert("cursor".to_owned(), json!(c));
            }
            let result = self.request("tools/list", params, &mut NoAsk, None, self.list_timeout)?;
            let Some(page) = result.get("tools").and_then(Value::as_array) else {
                return Err(ClientError::Protocol(
                    "the server answered tools/list without a list of tools".to_owned(),
                ));
            };
            for raw in page {
                match tool_of(raw).and_then(|tool| {
                    self.link.conn.check_tool(&tool)?;
                    Ok(tool)
                }) {
                    Ok(tool) => tools.push(tool),
                    Err(why) => self.warnings.push(why),
                }
            }
            ttl = match (ttl, result.get("ttlMs").and_then(Value::as_u64)) {
                (Some(a), Some(b)) => Some(a.min(b)),
                _ => None,
            };
            // ASSUMPTION: an empty `nextCursor` ends the list like a
            // missing one. The specifications only say a missing one
            // does; some servers send "" on the last page.
            let next = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty());
            let Some(next) = next else {
                self.tools_ttl_ms = ttl;
                return Ok(tools);
            };
            if seen.iter().any(|c| c == next) {
                return Err(ClientError::Protocol(format!(
                    "the server's tool list does not end: it gave the page cursor {next} twice"
                )));
            }
            seen.push(next.to_owned());
            cursor = Some(next.to_owned());
        }
        Err(ClientError::Protocol(format!(
            "the server's tool list has more than {MAX_PAGES} pages; it was given up"
        )))
    }

    /// Tell this connection about tools listed on an earlier one (a list
    /// kept with a chat), without asking the server again. Over
    /// Streamable HTTP the parameters marked with `x-mcp-header` travel
    /// as headers only for tools the connection knows, from
    /// [`Client::list_tools`] or from here. Returns the tools that may be
    /// called; one whose marks break the rules is left out, with a line
    /// in [`Client::take_warnings`], as `list_tools` does.
    pub fn know_tools(&mut self, tools: &[ServerTool]) -> Vec<ServerTool> {
        let mut kept = Vec::new();
        for tool in tools {
            match self.link.conn.check_tool(tool) {
                Ok(()) => kept.push(tool.clone()),
                Err(why) => self.warnings.push(why),
            }
        }
        kept
    }

    /// Call a tool. A 2026-07-28 server's questions (`input_required`)
    /// and a 2025 server's (`elicitation/create`) go to `ask`. `cancel`
    /// is the user's Stop; `timeout` is how long the server may take
    /// over each request ([`CALL_TIMEOUT`]), not counting the time the
    /// user takes to answer.
    ///
    /// A tool that fails comes back as a result with
    /// [`ToolResult::is_error`], not as an error.
    ///
    /// Over Streamable HTTP, call [`Client::list_tools`] (or
    /// [`Client::know_tools`] with a kept list) on this connection first:
    /// a tool the connection was not told about is called without its
    /// `Mcp-Param-*` headers, and a 2026-07-28 server that checks them may
    /// refuse the call.
    ///
    /// # Errors
    /// The server is gone, refused the call, took too long (the call is
    /// then cancelled at the server), the user stopped it, or the server
    /// asked for something OpenStation does not offer.
    pub fn call_tool(
        &mut self,
        name: &str,
        args: &Map<String, Value>,
        ask: &mut dyn AskUser,
        cancel: &AtomicBool,
        timeout: Duration,
    ) -> Result<ToolResult, ClientError> {
        let mut call = Map::new();
        call.insert("name".to_owned(), json!(name));
        call.insert("arguments".to_owned(), Value::Object(args.clone()));
        let modern = self.era.is_modern();
        // What the next request adds to the call: the answers to the
        // server's last questions, and its state word for word. Both
        // live in this call only and never reach another request.
        let mut responses: Option<Map<String, Value>> = None;
        let mut state: Option<Value> = None;
        let mut rounds = 0;
        loop {
            let mut params = call.clone();
            if let Some(r) = responses.take() {
                params.insert("inputResponses".to_owned(), Value::Object(r));
            }
            if let Some(s) = state.take() {
                params.insert("requestState".to_owned(), s);
            }
            let result = self.request("tools/call", params, ask, Some(cancel), timeout)?;
            let Value::Object(result) = result else {
                return Err(ClientError::Protocol(format!(
                    "the server answered the call of {name} with something that is not a result"
                )));
            };
            // A result without a type is complete; 2025 results have
            // none.
            let kind = match result.get("resultType") {
                Some(kind) if modern => kind.as_str().unwrap_or("one that is not text"),
                _ => "complete",
            };
            match kind {
                "complete" => return Ok(tool_result(&result)),
                "input_required" => {
                    if rounds == MAX_INPUT_ROUNDS {
                        return Err(ClientError::Protocol(format!(
                            "the server asked for more input {} times for one call of {name}; the call was given up",
                            MAX_INPUT_ROUNDS + 1
                        )));
                    }
                    rounds += 1;
                    // The state is not looked into; a missing (or null)
                    // one means the next request carries none.
                    state = result.get("requestState").filter(|s| !s.is_null()).cloned();
                    responses = match result.get("inputRequests") {
                        // Nothing asked: the call may go again at once.
                        None | Some(Value::Null) => None,
                        Some(Value::Object(requests)) => {
                            Some(answer_inputs(requests, ask, &self.name)?)
                        }
                        Some(_) => {
                            return Err(ClientError::Protocol(format!(
                                "the server's questions for the call of {name} are not a map of requests"
                            )));
                        }
                    };
                }
                other => {
                    return Err(ClientError::Protocol(format!(
                        "the server answered the call of {name} with the result type {other}, which OpenStation does not know"
                    )));
                }
            }
        }
    }

    /// End the connection: for a process, close its input, give it a
    /// moment, then end it.
    pub fn shutdown(mut self) {
        self.link.conn.close();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::session::{Handler, Question, ServerInfo, ToolCall, ToolReply};
    use std::collections::VecDeque;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::{Arc, Mutex};

    /// Long enough for a busy computer; only a failing test waits it out.
    const PATIENT: Duration = Duration::from_secs(30);
    /// For the tests where the server says nothing on purpose.
    const SHORT: Duration = Duration::from_millis(200);

    /// What the client wrote, message by message.
    type Log = Arc<Mutex<Vec<Value>>>;

    /// A stdio connection that keeps what the client sends, as the
    /// client hands it over (so the log is complete as soon as a client
    /// call returns; the writing itself is another thread's).
    struct Logged {
        inner: StdioConn,
        log: Log,
    }

    impl Conn for Logged {
        fn send(&mut self, msg: &Value) -> Result<(), ClientError> {
            self.log.lock().unwrap().push(msg.clone());
            self.inner.send(msg)
        }
        fn recv(&mut self, timeout: Duration) -> Result<Option<Incoming>, ClientError> {
            self.inner.recv(timeout)
        }
        fn close(&mut self) {
            self.inner.close();
        }
        fn output_tail(&self) -> Vec<String> {
            self.inner.output_tail()
        }
    }

    /// A connection to a server written as a function: for each message
    /// the client sends, the messages to write back. A `null` among them
    /// makes the server hang up.
    fn wire<F>(script: F) -> (Box<dyn Conn>, Log)
    where
        F: FnMut(&Value) -> Vec<Value> + Send + 'static,
    {
        let (server_in, client_out) = std::io::pipe().unwrap();
        let (client_in, mut server_out) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            let mut script = script;
            for line in BufReader::new(server_in).lines() {
                let Ok(line) = line else { return };
                let msg: Value = serde_json::from_str(&line).unwrap();
                for out in script(&msg) {
                    if out.is_null() || writeln!(server_out, "{out}").is_err() {
                        return;
                    }
                }
            }
        });
        recorded(client_in, client_out)
    }

    /// A connection to OpenStation's own server code (both generations).
    fn wire_to_own_server() -> (Box<dyn Conn>, Log) {
        let (server_in, client_out) = std::io::pipe().unwrap();
        let (client_in, server_out) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            let _ = crate::stdio::serve(BufReader::new(server_in), server_out, &mut Toy);
        });
        recorded(client_in, client_out)
    }

    fn recorded(
        client_in: std::io::PipeReader,
        client_out: std::io::PipeWriter,
    ) -> (Box<dyn Conn>, Log) {
        let log = Log::default();
        let conn = Logged {
            inner: StdioConn::from_pipes(client_in, client_out).unwrap(),
            log: log.clone(),
        };
        (Box::new(conn), log)
    }

    /// The server side of the tests against OpenStation's own server.
    struct Toy;

    impl Handler for Toy {
        fn info(&self) -> ServerInfo {
            ServerInfo {
                name: "toy".into(),
                title: "Toy".into(),
                version: "1".into(),
                description: "a test".into(),
                instructions: "use it".into(),
            }
        }
        fn tools(&mut self) -> Vec<Value> {
            vec![
                json!({"name": "echo", "description": "Says echo.", "inputSchema": {"type": "object"}}),
                json!({"name": "paint", "inputSchema": {"type": "object"}}),
                json!({"name": "two", "inputSchema": {"type": "object"}}),
            ]
        }
        fn call_tool(&mut self, call: &ToolCall) -> ToolReply {
            let ask = |key: &str, message: &str| {
                ToolReply::Ask(vec![Question {
                    key: key.into(),
                    message: message.into(),
                    schema: json!({"type": "object", "properties": {"v": {"type": "string"}}}),
                }])
            };
            match call.name.as_str() {
                "echo" => ToolReply::Done(ToolResult::text("echo")),
                // One question.
                "paint" => match call.accepted("colour") {
                    Some(c) => ToolReply::Done(ToolResult::text(format!(
                        "painted {}",
                        c["v"].as_str().unwrap_or("?")
                    ))),
                    None if call.refused("colour") => {
                        ToolReply::Done(ToolResult::error("not painted"))
                    }
                    None => ask("colour", "Which colour?"),
                },
                // Two questions, one after the other.
                "two" => match (call.accepted("a"), call.accepted("b")) {
                    (Some(a), Some(b)) => ToolReply::Done(ToolResult::text(format!(
                        "{}{}",
                        a["v"].as_str().unwrap_or("?"),
                        b["v"].as_str().unwrap_or("?")
                    ))),
                    (None, _) => ask("a", "A?"),
                    (Some(_), None) => ask("b", "B?"),
                },
                _ => ToolReply::Unknown,
            }
        }
    }

    /// The user, with answers prepared; remembers what was asked.
    #[derive(Default)]
    struct User {
        answers: VecDeque<Value>,
        /// (server, message) of each question.
        asked: Vec<(String, String)>,
        schemas: Vec<Value>,
    }

    impl User {
        fn with(answers: &[Value]) -> Self {
            Self {
                answers: answers.iter().cloned().collect(),
                ..Self::default()
            }
        }
    }

    impl AskUser for User {
        fn ask(&mut self, server: &str, q: &ServerAsk) -> Value {
            let ServerAsk::Form { message, schema } = q;
            self.asked.push((server.to_owned(), message.clone()));
            self.schemas.push(schema.clone());
            self.answers
                .pop_front()
                .expect("a question nobody prepared an answer for")
        }
    }

    fn accept(content: Value) -> Value {
        json!({"action": "accept", "content": content})
    }

    fn info() -> ClientInfo {
        ClientInfo {
            name: "OpenStation".into(),
            version: "0.0.1".into(),
        }
    }

    fn method(msg: &Value) -> &str {
        msg["method"].as_str().unwrap_or("")
    }

    fn ok(msg: &Value, result: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": msg["id"], "result": result})
    }

    fn fail(msg: &Value, code: i64, message: &str) -> Value {
        json!({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": code, "message": message}})
    }

    fn said(text: &str) -> Value {
        json!({"content": [{"type": "text", "text": text}]})
    }

    fn text(result: &ToolResult) -> &str {
        result.content[0]["text"].as_str().unwrap()
    }

    fn sent(log: &Log) -> Vec<Value> {
        log.lock().unwrap().clone()
    }

    /// The methods the client sent, in order (`""` for an answer).
    fn methods(log: &Log) -> Vec<String> {
        sent(log).iter().map(|m| method(m).to_owned()).collect()
    }

    fn sent_of(log: &Log, wanted: &str) -> Vec<Value> {
        sent(log)
            .into_iter()
            .filter(|m| method(m) == wanted)
            .collect()
    }

    fn initialize_result(version: &str) -> Value {
        json!({
            "protocolVersion": version,
            "capabilities": {"tools": {"listChanged": true}},
            "serverInfo": {"name": "old", "version": "3"},
            "instructions": "be kind",
        })
    }

    fn discover_result() -> Value {
        json!({
            "resultType": "complete",
            "supportedVersions": [MODERN],
            "capabilities": {"tools": {}},
            "_meta": {meta::SERVER_INFO: {"name": "new", "version": "9"}},
        })
    }

    /// A client of a 2025 server: `server/discover` is an unknown method
    /// to it, `initialize` works, `rest` answers everything else.
    fn old_client<F>(mut rest: F) -> (Client, Log)
    where
        F: FnMut(&Value) -> Vec<Value> + Send + 'static,
    {
        let (conn, log) = wire(move |msg| match method(msg) {
            "server/discover" => vec![fail(msg, code::METHOD_NOT_FOUND, "Method not found")],
            "initialize" => vec![ok(msg, initialize_result("2025-11-25"))],
            _ => rest(msg),
        });
        let client = Client::connect(conn, info(), PATIENT).unwrap();
        assert!(!client.era().is_modern());
        (client, log)
    }

    /// A client of a 2026-07-28 server; `rest` answers everything but
    /// `server/discover`.
    fn new_client<F>(mut rest: F) -> (Client, Log)
    where
        F: FnMut(&Value) -> Vec<Value> + Send + 'static,
    {
        let (conn, log) = wire(move |msg| match method(msg) {
            "server/discover" => vec![ok(msg, discover_result())],
            _ => rest(msg),
        });
        let client = Client::connect(conn, info(), PATIENT).unwrap();
        assert!(client.era().is_modern());
        (client, log)
    }

    fn go() -> AtomicBool {
        AtomicBool::new(false)
    }

    #[test]
    fn stdio_probe_picks_modern_on_a_dual_era_server() {
        let (conn, log) = wire_to_own_server();
        let mut client = Client::connect(conn, info(), PATIENT).unwrap();
        assert_eq!(client.era(), &Era::Modern(MODERN.to_owned()));
        assert_eq!(client.era().version(), MODERN);
        assert_eq!(client.server_info()["name"], "toy");
        assert_eq!(client.name(), "toy");
        assert_eq!(client.instructions(), Some("use it"));
        assert_eq!(client.capabilities()["tools"]["listChanged"], false);

        let tools = client.list_tools().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["echo", "paint", "two"]);
        assert_eq!(tools[0].description, "Says echo.");
        assert_eq!(client.tools_ttl_ms(), Some(30_000));
        let result = client
            .call_tool("echo", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&result), "echo");
        assert!(!result.is_error);

        // No handshake, and every request stands alone: version,
        // capabilities and name in its _meta, and an id of its own.
        assert_eq!(
            methods(&log),
            ["server/discover", "tools/list", "tools/call"]
        );
        let all = sent(&log);
        for msg in &all {
            let m = &msg["params"]["_meta"];
            assert_eq!(m[meta::VERSION], MODERN, "{msg}");
            assert_eq!(m[meta::CAPABILITIES], json!({"elicitation": {"form": {}}}));
            assert_eq!(
                m[meta::CLIENT_INFO],
                json!({"name": "OpenStation", "version": "0.0.1"})
            );
        }
        assert_ne!(all[0]["id"], all[1]["id"]);
        assert_ne!(all[1]["id"], all[2]["id"]);
        client.shutdown();
    }

    #[test]
    fn probe_falls_back_on_method_not_found_and_on_silence() {
        // Whatever the error's code, the server is a 2025 one.
        for refusal in [-32601, -32602, -32000] {
            let (conn, log) = wire(move |msg| match method(msg) {
                "server/discover" => vec![fail(msg, refusal, "what?")],
                "initialize" => vec![ok(msg, initialize_result("2025-11-25"))],
                _ => vec![],
            });
            let client = Client::connect(conn, info(), PATIENT).unwrap();
            assert_eq!(
                client.era(),
                &Era::Legacy {
                    version: "2025-11-25".to_owned(),
                    caps: json!({"tools": {"listChanged": true}}),
                    session: None,
                },
                "code {refusal}"
            );
            assert_eq!(client.server_info()["name"], "old");
            assert_eq!(client.instructions(), Some("be kind"));
            assert_eq!(
                methods(&log),
                ["server/discover", "initialize", "notifications/initialized"]
            );
            let hello = sent_of(&log, "initialize");
            assert_eq!(
                &hello[0]["params"],
                &json!({
                    "protocolVersion": "2025-11-25",
                    "capabilities": {"elicitation": {}},
                    "clientInfo": {"name": "OpenStation", "version": "0.0.1"},
                })
            );
        }

        // No answer at all within the time: also a 2025 server. Its late
        // answer to the first question, when it comes, is passed over.
        let mut first = Value::Null;
        let (conn, log) = wire(move |msg| match method(msg) {
            "server/discover" => {
                first = msg["id"].clone();
                vec![]
            }
            "initialize" => vec![
                json!({"jsonrpc": "2.0", "id": first, "error": {"code": -32601, "message": "late"}}),
                ok(msg, initialize_result("2025-11-25")),
            ],
            _ => vec![],
        });
        let started = Instant::now();
        let client = Client::connect(conn, info(), SHORT).unwrap();
        assert!(started.elapsed() >= SHORT, "the silence was waited out");
        assert_eq!(client.era().version(), "2025-11-25");
        // The unanswered question is not cancelled: only the handshake
        // follows.
        assert_eq!(
            methods(&log),
            ["server/discover", "initialize", "notifications/initialized"]
        );

        // A result that describes no 2026 server is no 2026 server.
        let (conn, _) = wire(|msg| match method(msg) {
            "server/discover" => vec![ok(msg, json!({}))],
            "initialize" => vec![ok(msg, initialize_result("2025-11-25"))],
            _ => vec![],
        });
        assert!(
            !Client::connect(conn, info(), PATIENT)
                .unwrap()
                .era()
                .is_modern()
        );
    }

    #[test]
    fn unsupported_version_error_stays_modern() {
        let unsupported = |msg: &Value, supported: Value| {
            json!({"jsonrpc": "2.0", "id": msg["id"], "error": {
                "code": code::UNSUPPORTED_VERSION,
                "message": "Unsupported protocol version",
                "data": supported,
            }})
        };
        // A 2026 server without a version of ours: an error that names
        // its versions, and never the older handshake (which this server
        // would even take).
        for (data, named) in [
            (json!({"supported": ["2027-01-01"]}), "2027-01-01"),
            (
                json!({"supported": ["2027-01-01", "2025-11-25"]}),
                "the 2025 handshake was not tried",
            ),
            (Value::Null, "versions it did not name"),
        ] {
            let (conn, log) = wire(move |msg| match method(msg) {
                "server/discover" => vec![unsupported(msg, data.clone())],
                "initialize" => vec![ok(msg, initialize_result("2025-11-25"))],
                _ => vec![],
            });
            let Err(ClientError::Protocol(why)) = Client::connect(conn, info(), PATIENT) else {
                panic!("no common version is an error");
            };
            assert!(why.contains(named), "{why}");
            assert!(why.contains("OpenStation speaks 2026-07-28"), "{why}");
            assert_eq!(methods(&log), ["server/discover"]);
        }

        // With a version of ours in its list, the question is asked
        // again in that version (here OpenStation's own server refuses a
        // version it does not know and lists the ones it does).
        let (conn, log) = wire_to_own_server();
        let mut client = Client::open(conn, info(), PATIENT, &["2099-01-01", MODERN]).unwrap();
        assert_eq!(client.era(), &Era::Modern(MODERN.to_owned()));
        assert_eq!(client.list_tools().unwrap().len(), 3);
        assert_eq!(
            methods(&log),
            ["server/discover", "server/discover", "tools/list"]
        );
        let all = sent(&log);
        assert_eq!(all[0]["params"]["_meta"][meta::VERSION], "2099-01-01");
        assert_eq!(all[1]["params"]["_meta"][meta::VERSION], MODERN);
        assert_eq!(all[2]["params"]["_meta"][meta::VERSION], MODERN);
        assert_ne!(all[0]["id"], all[1]["id"]);

        // A description that lists several versions: ours is picked.
        let (conn, _) = wire(|msg| match method(msg) {
            "server/discover" => {
                let mut d = discover_result();
                d["supportedVersions"] = json!(["2027-01-01", MODERN]);
                vec![ok(msg, d)]
            }
            _ => vec![],
        });
        let client = Client::connect(conn, info(), PATIENT).unwrap();
        assert_eq!(client.era(), &Era::Modern(MODERN.to_owned()));
        // One that lists none of ours: the same error as above.
        let (conn, log) = wire(|msg| match method(msg) {
            "server/discover" => {
                let mut d = discover_result();
                d["supportedVersions"] = json!(["2027-01-01"]);
                vec![ok(msg, d)]
            }
            _ => vec![],
        });
        let e = Client::connect(conn, info(), PATIENT).unwrap_err();
        assert!(e.to_string().contains("speaks MCP 2027-01-01"), "{e}");
        assert_eq!(methods(&log), ["server/discover"]);
    }

    #[test]
    fn legacy_handshake_sends_initialized_and_rejects_unknown_version() {
        // An older 2025 version the server chooses is taken.
        let (conn, log) = wire(|msg| match method(msg) {
            "server/discover" => vec![fail(msg, -32601, "Method not found")],
            "initialize" => vec![ok(msg, initialize_result("2025-06-18"))],
            "tools/list" => vec![ok(msg, json!({"tools": []}))],
            _ => vec![],
        });
        let mut client = Client::connect(conn, info(), PATIENT).unwrap();
        assert_eq!(client.era().version(), "2025-06-18");
        assert!(client.list_tools().unwrap().is_empty());
        assert_eq!(
            methods(&log),
            [
                "server/discover",
                "initialize",
                "notifications/initialized",
                "tools/list"
            ]
        );
        let all = sent(&log);
        assert!(all[2].get("id").is_none(), "a notification has no id");
        assert!(
            all[3]["params"].get("_meta").is_none(),
            "2025 requests carry no _meta"
        );

        // A version this client does not speak: an error, the
        // connection is dropped, and initialized is never sent.
        let (conn, log) = wire(|msg| match method(msg) {
            "server/discover" => vec![fail(msg, -32601, "Method not found")],
            "initialize" => vec![ok(msg, initialize_result("2024-11-05"))],
            _ => vec![],
        });
        let Err(ClientError::Protocol(why)) = Client::connect(conn, info(), PATIENT) else {
            panic!("an unknown version is an error");
        };
        assert!(why.contains("2024-11-05"), "{why}");
        assert!(why.contains("2025-11-25"), "{why}");
        assert_eq!(methods(&log), ["server/discover", "initialize"]);

        // A server known to be a 2025 one is greeted at once.
        let (conn, log) = wire(|msg| match method(msg) {
            "initialize" => vec![ok(msg, initialize_result("2025-11-25"))],
            _ => vec![],
        });
        let client = Client::connect_legacy(conn, info(), PATIENT).unwrap();
        assert_eq!(client.era().version(), "2025-11-25");
        assert_eq!(methods(&log), ["initialize", "notifications/initialized"]);

        // Neither question answered: the error says what each got.
        let (conn, _) = wire(|msg| match method(msg) {
            "server/discover" => vec![fail(msg, -32601, "Method not found")],
            "initialize" => vec![fail(msg, -32000, "licence expired")],
            _ => vec![],
        });
        let Err(ClientError::Protocol(why)) = Client::connect(conn, info(), PATIENT) else {
            panic!("a server that answers neither is an error");
        };
        assert!(why.contains("server/discover: Method not found"), "{why}");
        assert!(why.contains("initialize: licence expired"), "{why}");
    }

    #[test]
    fn tools_list_follows_cursors() {
        let (mut client, log) = old_client(|msg| {
            if method(msg) != "tools/list" {
                return vec![];
            }
            let page = match msg["params"]["cursor"].as_str() {
                None => json!({"tools": [{"name": "a"}, {"name": "b"}], "nextCursor": "page-2"}),
                Some("page-2") => json!({"tools": [{"name": "c"}], "nextCursor": "page-3"}),
                Some("page-3") => json!({"tools": [{"name": "d"}]}),
                Some(other) => panic!("a cursor the server never gave: {other}"),
            };
            vec![ok(msg, page)]
        });
        let tools = client.list_tools().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c", "d"]);
        let cursors: Vec<Value> = sent_of(&log, "tools/list")
            .iter()
            .map(|m| m["params"]["cursor"].clone())
            .collect();
        assert_eq!(cursors, [Value::Null, json!("page-2"), json!("page-3")]);
        assert_eq!(client.tools_ttl_ms(), None, "a 2025 list has no ttl");

        // A list whose cursor comes round again is given up, not
        // followed for ever.
        let (mut client, log) = old_client(|msg| match method(msg) {
            "tools/list" => vec![ok(
                msg,
                json!({"tools": [{"name": "a"}], "nextCursor": "again"}),
            )],
            _ => vec![],
        });
        let Err(ClientError::Protocol(why)) = client.list_tools() else {
            panic!("an endless list is an error");
        };
        assert!(why.contains("again"), "{why}");
        assert_eq!(sent_of(&log, "tools/list").len(), 2);

        // An empty cursor ends the list.
        let (mut client, log) = old_client(|msg| match method(msg) {
            "tools/list" => vec![ok(msg, json!({"tools": [{"name": "a"}], "nextCursor": ""}))],
            _ => vec![],
        });
        assert_eq!(client.list_tools().unwrap().len(), 1);
        assert_eq!(sent_of(&log, "tools/list").len(), 1);
    }

    #[test]
    fn the_tool_list_has_a_time_limit_of_its_own() {
        // A server that says hello at once and then takes its time over
        // the list (it loads its tools when first asked).
        const LOADING: Duration = Duration::from_millis(400);
        let slow_list = || {
            old_client(|msg| match method(msg) {
                "tools/list" => {
                    std::thread::sleep(LOADING);
                    vec![ok(msg, json!({"tools": [{"name": "late"}]}))]
                }
                _ => vec![],
            })
        };
        // Given the time, the list comes.
        let (mut client, _) = slow_list();
        assert_eq!(client.list_tools().unwrap().len(), 1);

        // A shorter limit for the list alone: it is the one that counts,
        // not the time the connection was given.
        let (mut client, log) = slow_list();
        client.set_list_timeout(SHORT);
        let started = Instant::now();
        let e = client.list_tools().unwrap_err();
        assert_eq!(
            e,
            ClientError::Timeout {
                method: "tools/list".to_owned(),
                after: SHORT,
                unanswered: Vec::new(),
            }
        );
        assert!(started.elapsed() < PATIENT);
        assert_eq!(
            methods(&log).last().map(String::as_str),
            Some("notifications/cancelled")
        );

        // Given more time again, the same server's list is read (the
        // late answer to the first request is passed over).
        client.set_list_timeout(PATIENT);
        let tools = client.list_tools().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "late");
    }

    /// A server state no client could have made up.
    const STATE: &str = "st\u{e4}te {\"n\": 1}  +/=\n\u{1F916}";

    #[test]
    fn mrtr_retries_with_new_id_same_state_and_answers() {
        let form = |message: &str| {
            json!({"method": "elicitation/create", "params": {
                "mode": "form",
                "message": message,
                "requestedSchema": {"type": "object", "properties": {"v": {"type": "string"}}},
            }})
        };
        let (mut client, log) = new_client(move |msg| {
            if method(msg) != "tools/call" {
                return vec![];
            }
            let p = &msg["params"];
            let reply = if p.get("inputResponses").is_none() {
                // First: two questions, one without a mode (a form
                // too), and no state.
                let mut size = form("Which size?");
                size["params"].as_object_mut().unwrap().remove("mode");
                json!({"resultType": "input_required", "inputRequests": {
                    "q-colour": form("Which colour?"),
                    "q-size": size,
                }})
            } else if p.get("requestState").is_none() {
                // Then: one more question, with a state.
                json!({
                    "resultType": "input_required",
                    "requestState": STATE,
                    "inputRequests": {"q-sure": form("Sure?")},
                })
            } else {
                json!({"resultType": "complete", "content": [{"type": "text", "text": "done"}]})
            };
            vec![ok(msg, reply)]
        });
        client.set_name("paint-shop");
        let mut user = User::with(&[
            accept(json!({"v": "red"})),
            json!({"action": "decline"}),
            accept(json!({"v": "yes"})),
        ]);
        let mut args = Map::new();
        args.insert("part".to_owned(), json!("door"));
        let result = client
            .call_tool("paint", &args, &mut user, &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&result), "done");

        // The user saw who asks, and each question once.
        assert_eq!(
            user.asked,
            [
                ("paint-shop".to_owned(), "Which colour?".to_owned()),
                ("paint-shop".to_owned(), "Which size?".to_owned()),
                ("paint-shop".to_owned(), "Sure?".to_owned()),
            ]
        );
        assert_eq!(user.schemas[0]["properties"]["v"]["type"], "string");

        let calls = sent_of(&log, "tools/call");
        assert_eq!(calls.len(), 3);
        // A new id every time.
        assert_ne!(calls[0]["id"], calls[1]["id"]);
        assert_ne!(calls[1]["id"], calls[2]["id"]);
        assert_ne!(calls[0]["id"], calls[2]["id"]);
        // The call itself is repeated whole, with its _meta.
        for call in &calls {
            assert_eq!(call["params"]["name"], "paint");
            assert_eq!(call["params"]["arguments"], json!({"part": "door"}));
            assert_eq!(call["params"]["_meta"][meta::VERSION], MODERN);
        }
        // First: nothing extra.
        assert!(calls[0]["params"].get("inputResponses").is_none());
        assert!(calls[0]["params"].get("requestState").is_none());
        // Second: the answers under the server's keys, a decline
        // included, and no state because none was given.
        assert_eq!(
            calls[1]["params"]["inputResponses"],
            json!({
                "q-colour": {"action": "accept", "content": {"v": "red"}},
                "q-size": {"action": "decline"},
            })
        );
        assert!(calls[1]["params"].get("requestState").is_none());
        // Third: only this round's answer, and the state word for word.
        assert_eq!(
            calls[2]["params"]["inputResponses"],
            json!({"q-sure": {"action": "accept", "content": {"v": "yes"}}})
        );
        assert_eq!(calls[2]["params"]["requestState"], STATE);

        // The state belongs to that call: the next one starts clean.
        let mut user = User::with(&[
            accept(json!({"v": "blue"})),
            accept(json!({"v": "small"})),
            accept(json!({"v": "yes"})),
        ]);
        client
            .call_tool("paint", &Map::new(), &mut user, &go(), PATIENT)
            .unwrap();
        let calls = sent_of(&log, "tools/call");
        let next = &calls[3]["params"];
        assert!(next.get("requestState").is_none());
        assert!(next.get("inputResponses").is_none());
    }

    #[test]
    fn mrtr_without_request_state_retries_without_one() {
        // OpenStation's own server sends its first input_required
        // without a state, and signs the later ones: it refuses a state
        // that is not exactly its own.
        let (conn, log) = wire_to_own_server();
        let mut client = Client::connect(conn, info(), PATIENT).unwrap();
        let mut user = User::with(&[accept(json!({"v": "blue"}))]);
        let result = client
            .call_tool("paint", &Map::new(), &mut user, &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&result), "painted blue");
        assert_eq!(user.asked, [("toy".to_owned(), "Which colour?".to_owned())]);
        let calls = sent_of(&log, "tools/call");
        assert_eq!(calls.len(), 2);
        assert!(calls[1]["params"].get("requestState").is_none());
        assert_eq!(
            calls[1]["params"]["inputResponses"],
            json!({"colour": {"action": "accept", "content": {"v": "blue"}}})
        );

        // Two rounds: the second retry carries the server's signed
        // state, and the server takes it.
        let mut user = User::with(&[accept(json!({"v": "x"})), accept(json!({"v": "y"}))]);
        let result = client
            .call_tool("two", &Map::new(), &mut user, &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&result), "xy");
        let calls = sent_of(&log, "tools/call");
        assert_eq!(calls.len(), 5);
        assert!(calls[3]["params"].get("requestState").is_none());
        assert!(calls[4]["params"]["requestState"].is_string());

        // A user who declines: the answer reaches the server, which
        // decides what that means.
        let mut user = User::with(&[json!({"action": "decline"})]);
        let result = client
            .call_tool("paint", &Map::new(), &mut user, &go(), PATIENT)
            .unwrap();
        assert!(result.is_error);
        assert_eq!(text(&result), "not painted");
        // An answer that is no elicitation result is sent as a cancel.
        let mut user = User::with(&[json!("whatever")]);
        client
            .call_tool("paint", &Map::new(), &mut user, &go(), PATIENT)
            .unwrap();
        let last = sent_of(&log, "tools/call").pop().unwrap();
        assert_eq!(
            last["params"]["inputResponses"],
            json!({"colour": {"action": "cancel"}})
        );
    }

    #[test]
    fn mrtr_stops_on_requests_never_declared_and_on_endless_rounds() {
        let (mut client, log) = new_client(|msg| {
            if method(msg) != "tools/call" {
                return vec![];
            }
            let form = json!({"method": "elicitation/create", "params": {"message": "Name?"}});
            let requests = match msg["params"]["name"].as_str().unwrap() {
                "samples" => json!({
                    "a": form,
                    "b": {"method": "sampling/createMessage", "params": {"messages": []}},
                }),
                "roots" => json!({"r": {"method": "roots/list"}}),
                "signs-in" => json!({"u": {"method": "elicitation/create", "params": {
                    "mode": "url", "message": "Sign in", "url": "https://example.com/",
                }}}),
                // Asks for nothing, for ever.
                _ => return vec![ok(msg, json!({"resultType": "input_required"}))],
            };
            vec![ok(
                msg,
                json!({"resultType": "input_required", "inputRequests": requests}),
            )]
        });
        client.set_name("lab");
        for (tool, named) in [
            ("samples", "the server lab asked for sampling/createMessage"),
            ("roots", "the server lab asked for roots/list"),
            (
                "signs-in",
                "the server lab asked for elicitation in the mode url",
            ),
        ] {
            // The user is asked nothing, not even the form beside the
            // request that stops the call, and nothing is sent again.
            let mut user = User::default();
            let before = sent_of(&log, "tools/call").len();
            let Err(ClientError::Protocol(why)) =
                client.call_tool(tool, &Map::new(), &mut user, &go(), PATIENT)
            else {
                panic!("{tool}: a request never declared stops the call");
            };
            assert!(why.contains(named), "{why}");
            assert!(why.contains("OpenStation does not offer"), "{why}");
            assert!(user.asked.is_empty());
            assert_eq!(sent_of(&log, "tools/call").len(), before + 1);
        }

        // Input required with nothing asked: sent again at once, without
        // answers, six times; then given up.
        let before = sent_of(&log, "tools/call").len();
        let Err(ClientError::Protocol(why)) =
            client.call_tool("loop", &Map::new(), &mut User::default(), &go(), PATIENT)
        else {
            panic!("an endless call is an error");
        };
        assert!(why.contains("7 times"), "{why}");
        let calls = sent_of(&log, "tools/call").split_off(before);
        assert_eq!(calls.len(), 1 + MAX_INPUT_ROUNDS);
        let mut ids: Vec<String> = calls.iter().map(|c| c["id"].to_string()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), calls.len(), "a new id each time");
        assert!(
            calls
                .iter()
                .all(|c| c["params"].get("inputResponses").is_none())
        );
    }

    #[test]
    fn legacy_elicitation_ping_and_undeclared_requests_mid_call() {
        let mut call = Value::Null;
        let mut answers: Vec<Value> = Vec::new();
        let (mut client, log) = old_client(move |msg| {
            let ask = |id: Value, m: &str, params: Value| json!({"jsonrpc": "2.0", "id": id, "method": m, "params": params});
            if method(msg) == "tools/call" {
                call = msg["id"].clone();
                return vec![
                    // A form without a mode is a form.
                    ask(
                        json!("s-1"),
                        "elicitation/create",
                        json!({"message": "Which name?", "requestedSchema": {
                            "type": "object", "properties": {"name": {"type": "string"}},
                        }}),
                    ),
                    json!({"jsonrpc": "2.0", "id": "s-2", "method": "ping"}),
                    ask(
                        json!("s-3"),
                        "sampling/createMessage",
                        json!({"messages": []}),
                    ),
                    ask(
                        json!("s-4"),
                        "elicitation/create",
                        json!({"mode": "url", "message": "Sign in", "url": "https://example.com/"}),
                    ),
                    json!({"jsonrpc": "2.0", "id": 5, "method": "roots/list"}),
                ];
            }
            if msg.get("method").is_none() {
                // An answer from the client; the call ends after all five.
                answers.push(msg.clone());
                if answers.len() == 5 {
                    let name = answers
                        .iter()
                        .find(|a| a["id"] == "s-1")
                        .and_then(|a| a["result"]["content"]["name"].as_str())
                        .unwrap_or("nobody")
                        .to_owned();
                    return vec![
                        json!({"jsonrpc": "2.0", "id": call, "result": said(&format!("hello {name}"))}),
                    ];
                }
            }
            vec![]
        });
        let mut user = User::with(&[accept(json!({"name": "Ada"}))]);
        let result = client
            .call_tool("greet", &Map::new(), &mut user, &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&result), "hello Ada");
        // Only the form reached the user, under the server's name.
        assert_eq!(user.asked, [("old".to_owned(), "Which name?".to_owned())]);
        assert_eq!(user.schemas[0]["properties"]["name"]["type"], "string");

        let answers: Vec<Value> = sent(&log)
            .into_iter()
            .filter(|m| m.get("method").is_none())
            .collect();
        let of = |id: Value| answers.iter().find(|a| a["id"] == id).unwrap().clone();
        assert_eq!(
            of(json!("s-1"))["result"],
            json!({"action": "accept", "content": {"name": "Ada"}})
        );
        assert_eq!(of(json!("s-2"))["result"], json!({}));
        assert_eq!(of(json!("s-3"))["error"]["code"], code::METHOD_NOT_FOUND);
        assert_eq!(of(json!("s-4"))["error"]["code"], code::INVALID_PARAMS);
        assert_eq!(of(json!(5))["error"]["code"], code::METHOD_NOT_FOUND);
        assert_eq!(answers.len(), 5);

        // While listing tools there is nobody to ask: a form counts as
        // dismissed, and the list still arrives.
        let (mut client, log) = old_client(|msg| match method(msg) {
            "tools/list" => vec![
                json!({"jsonrpc": "2.0", "id": "q", "method": "elicitation/create", "params": {"message": "Who?"}}),
                ok(msg, json!({"tools": [{"name": "a"}]})),
            ],
            _ => vec![],
        });
        assert_eq!(client.list_tools().unwrap().len(), 1);
        let dismissed = sent(&log).into_iter().find(|m| m["id"] == "q").unwrap();
        assert_eq!(dismissed["result"], json!({"action": "cancel"}));
    }

    #[test]
    fn list_changed_sets_flag() {
        let (mut client, _) = old_client(|msg| match method(msg) {
            "tools/call" => {
                let note = match msg["params"]["name"].as_str().unwrap() {
                    "plain" => "notifications/progress",
                    _ => "notifications/tools/list_changed",
                };
                vec![
                    json!({"jsonrpc": "2.0", "method": note, "params": {}}),
                    ok(msg, said("ok")),
                ]
            }
            "tools/list" => vec![ok(msg, json!({"tools": [{"name": "a"}]}))],
            _ => vec![],
        });
        assert!(!client.tools_changed);
        client
            .call_tool("plain", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert!(!client.tools_changed, "other notifications change nothing");
        client
            .call_tool("grows", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert!(client.tools_changed);
        // Listing again brings the list up to date.
        client.list_tools().unwrap();
        assert!(!client.tools_changed);
    }

    #[test]
    fn timeout_sends_cancelled() {
        let cancelled_last = |log: &Log, name: &str| {
            let all = sent(log);
            let call = all
                .iter()
                .rfind(|m| m["params"]["name"] == name)
                .unwrap()
                .clone();
            let last = all.last().unwrap().clone();
            assert_eq!(method(&last), "notifications/cancelled", "{last}");
            assert!(last.get("id").is_none());
            assert_eq!(last["params"]["requestId"], call["id"]);
            assert!(
                last["params"]["reason"]
                    .as_str()
                    .is_some_and(|r| !r.is_empty())
            );
        };
        // A 2025 server that never answers "slow"; its answer to it
        // arrives late, in front of the answer to the next call.
        let mut slow = Value::Null;
        let (mut client, log) = old_client(move |msg| {
            if method(msg) != "tools/call" {
                return vec![];
            }
            if msg["params"]["name"] == "slow" {
                slow = msg["id"].clone();
                return vec![];
            }
            vec![
                json!({"jsonrpc": "2.0", "id": slow, "result": said("too late")}),
                ok(msg, said("quick")),
            ]
        });
        let started = Instant::now();
        let e = client
            .call_tool("slow", &Map::new(), &mut User::default(), &go(), SHORT)
            .unwrap_err();
        assert!(started.elapsed() >= SHORT);
        assert_eq!(
            e,
            ClientError::Timeout {
                method: "tools/call".to_owned(),
                after: SHORT,
                unanswered: Vec::new(),
            }
        );
        assert_eq!(
            e.to_string(),
            "the server did not answer tools/call within 0.2 s"
        );
        cancelled_last(&log, "slow");

        // The connection is still good, and the late answer is not
        // taken for the next call's.
        let result = client
            .call_tool("quick", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&result), "quick");

        // Stop: the same notification, long before the time is up.
        let stop = Arc::new(AtomicBool::new(false));
        let press = stop.clone();
        let presser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            press.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        let e = client
            .call_tool("slow", &Map::new(), &mut User::default(), &stop, PATIENT)
            .unwrap_err();
        presser.join().unwrap();
        assert_eq!(e, ClientError::Cancelled);
        assert!(started.elapsed() < PATIENT);
        cancelled_last(&log, "slow");
        // A call stopped before it starts is not sent at all.
        let before = sent(&log).len();
        let e = client
            .call_tool("slow", &Map::new(), &mut User::default(), &stop, PATIENT)
            .unwrap_err();
        assert_eq!(e, ClientError::Cancelled);
        assert_eq!(sent(&log).len(), before);

        // The same on a 2026-07-28 server.
        let (mut client, log) = new_client(|_| vec![]);
        let e = client
            .call_tool("slow", &Map::new(), &mut User::default(), &go(), SHORT)
            .unwrap_err();
        assert!(matches!(e, ClientError::Timeout { .. }));
        cancelled_last(&log, "slow");
    }

    #[test]
    fn a_server_that_is_not_reading_cannot_hold_up_the_time_limit_or_stop() {
        // A server that says hello and is then busy: it reads nothing
        // more, with both pipes open, until it is let go.
        let (server_in, client_out) = std::io::pipe().unwrap();
        let (client_in, mut server_out) = std::io::pipe().unwrap();
        let (let_go, busy) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let mut lines = BufReader::new(server_in).lines();
            let hello: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
            writeln!(server_out, "{}", ok(&hello, discover_result())).unwrap();
            let _ = busy.recv();
        });
        let (conn, log) = recorded(client_in, client_out);
        let mut client = Client::connect(conn, info(), PATIENT).unwrap();

        // A call far larger than a pipe holds: writing it cannot finish
        // while the server is busy. The calls run on a worker thread so
        // that a client held by the write fails this test, not hangs it.
        let mut args = Map::new();
        args.insert("text".to_owned(), json!("x".repeat(1 << 20)));
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (report, results) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let e = client.call_tool("big", &args, &mut User::default(), &go(), SHORT);
            let _ = report.send(e);
            let e = client.call_tool("big", &args, &mut User::default(), &flag, PATIENT);
            let _ = report.send(e);
            client
        });
        let e = results
            .recv_timeout(PATIENT)
            .expect("the time limit did not end the call")
            .unwrap_err();
        assert_eq!(
            e,
            ClientError::Timeout {
                method: "tools/call".to_owned(),
                after: SHORT,
                unanswered: Vec::new(),
            }
        );
        // Stop, pressed once the second call is on its way.
        let patience = Instant::now() + PATIENT;
        while sent_of(&log, "tools/call").len() < 2 {
            assert!(Instant::now() < patience, "the second call was not sent");
            std::thread::sleep(Duration::from_millis(5));
        }
        let pressed = Instant::now();
        stop.store(true, Ordering::Relaxed);
        let e = results
            .recv_timeout(PATIENT)
            .expect("Stop did not end the call")
            .unwrap_err();
        assert_eq!(e, ClientError::Cancelled);
        assert!(pressed.elapsed() < PATIENT / 2);
        let mut client = worker.join().unwrap();
        assert_eq!(
            methods(&log),
            [
                "server/discover",
                "tools/call",
                "notifications/cancelled",
                "tools/call",
                "notifications/cancelled",
            ]
        );

        // The server goes away without reading any of it: that is what
        // the next call says.
        drop(let_go);
        server.join().unwrap();
        let e = client
            .call_tool("big", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap_err();
        assert!(matches!(e, ClientError::Exited(_)), "{e}");
        client.shutdown();
    }

    #[test]
    fn result_without_result_type_is_complete() {
        let (mut client, _) = new_client(|msg| match method(msg) {
            "tools/list" => vec![ok(msg, json!({"tools": [{"name": "t"}]}))],
            "tools/call" => {
                let result = match msg["params"]["name"].as_str().unwrap() {
                    "plain" => said("fine"),
                    "fails" => json!({
                        "content": [{"type": "text", "text": "no such part"}],
                        "structuredContent": {"n": 1},
                        "isError": true,
                    }),
                    _ => json!({"resultType": "streaming"}),
                };
                vec![ok(msg, result)]
            }
            _ => vec![],
        });
        assert_eq!(client.list_tools().unwrap().len(), 1);
        assert_eq!(client.tools_ttl_ms(), None);
        let mut call =
            |name: &str| client.call_tool(name, &Map::new(), &mut User::default(), &go(), PATIENT);
        let result = call("plain").unwrap();
        assert_eq!(text(&result), "fine");
        assert!(!result.is_error);
        assert_eq!(result.structured, None);
        // A tool's own failure is a result, not an error.
        let result = call("fails").unwrap();
        assert!(result.is_error);
        assert_eq!(result.structured, Some(json!({"n": 1})));
        // A type this client does not know is not taken for complete.
        let Err(ClientError::Protocol(why)) = call("odd") else {
            panic!("an unknown result type is an error");
        };
        assert!(why.contains("streaming"), "{why}");

        // 2025 results have no type at all; a field of that name there
        // means nothing.
        let (mut client, _) = old_client(|msg| match method(msg) {
            "tools/call" => vec![ok(
                msg,
                json!({"resultType": "input_required", "content": [{"type": "text", "text": "old"}]}),
            )],
            _ => vec![],
        });
        let result = client
            .call_tool("x", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&result), "old");
    }

    #[test]
    fn task_required_tools_are_left_out() {
        let (mut client, _) = old_client(|msg| match method(msg) {
            "tools/list" => vec![ok(
                msg,
                json!({"tools": [
                    {"name": "batch", "execution": {"taskSupport": "required"}},
                    {"name": "maybe", "execution": {"taskSupport": "optional"}},
                    {"name": "never", "execution": {"taskSupport": "forbidden"}},
                    {"description": "nameless"},
                    {"name": "plain", "title": "Plain", "description": "Does it.",
                     "inputSchema": {"type": "object", "properties": {"n": {"type": "integer"}}},
                     "annotations": {"readOnlyHint": true, "destructiveHint": false}},
                    {"name": "bare", "annotations": {"title": "Bare tool"}},
                ]}),
            )],
            _ => vec![],
        });
        let tools = client.list_tools().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["maybe", "never", "plain", "bare"]);
        let warnings = client.take_warnings();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(warnings[0].contains("batch") && warnings[0].contains("task"));
        assert!(warnings[1].contains("without a name"));
        assert!(client.take_warnings().is_empty(), "taken once");

        // What a tool says about itself is read; what it leaves out is
        // not made up.
        let plain = &tools[2];
        assert_eq!(plain.title.as_deref(), Some("Plain"));
        assert_eq!(plain.description, "Does it.");
        assert_eq!(plain.input_schema["properties"]["n"]["type"], "integer");
        assert_eq!(plain.read_only, Some(true));
        assert_eq!(plain.destructive, Some(false));
        assert_eq!(plain.raw["annotations"]["readOnlyHint"], true);
        let bare = &tools[3];
        assert_eq!(bare.title.as_deref(), Some("Bare tool"));
        assert_eq!(bare.description, "");
        assert_eq!(bare.input_schema, json!({"type": "object"}));
        assert_eq!(bare.read_only, None);
        assert_eq!(bare.destructive, None);
    }

    #[test]
    fn stdio_ignores_x_mcp_header() {
        let (mut client, log) = new_client(|msg| match method(msg) {
            "tools/list" => vec![ok(
                msg,
                json!({"tools": [
                    {"name": "good", "inputSchema": {"type": "object", "properties": {
                        "region": {"type": "string", "x-mcp-header": "Region"},
                    }}},
                    // Not allowed over HTTP: empty, and on a number.
                    {"name": "bad", "inputSchema": {"type": "object", "properties": {
                        "ratio": {"type": "number", "x-mcp-header": ""},
                    }}},
                ]}),
            )],
            "tools/call" => vec![ok(msg, said("ran"))],
            _ => vec![],
        });
        let tools = client.list_tools().unwrap();
        let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["good", "bad"], "nothing is left out on stdio");
        assert!(client.take_warnings().is_empty());
        // The annotation stays in the schema for whoever needs it.
        assert_eq!(
            tools[0].input_schema["properties"]["region"]["x-mcp-header"],
            "Region"
        );
        let mut args = Map::new();
        args.insert("ratio".to_owned(), json!(0.5));
        let result = client
            .call_tool("bad", &args, &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&result), "ran");
        // The value travels in the arguments only.
        let calls = sent_of(&log, "tools/call");
        assert_eq!(calls[0]["params"]["arguments"], json!({"ratio": 0.5}));
    }

    #[test]
    fn a_2026_server_that_sends_requests_gets_no_answer() {
        let (mut client, log) = new_client(|msg| {
            if method(msg) != "tools/call" {
                return vec![];
            }
            if msg["params"]["name"] == "chatty" {
                return vec![
                    json!({"jsonrpc": "2.0", "id": "p", "method": "ping"}),
                    ok(msg, said("ok")),
                ];
            }
            vec![
                json!({"jsonrpc": "2.0", "id": "e", "method": "elicitation/create", "params": {"message": "Who?"}}),
            ]
        });
        // The call still succeeds, and the client wrote no response
        // (2026-07-28 stdio: it must not).
        let result = client
            .call_tool("chatty", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap();
        assert_eq!(text(&result), "ok");
        assert!(sent(&log).iter().all(|m| m.get("method").is_some()));
        // When the server waits for the answer it will not get, the
        // error says why nothing came.
        let e = client
            .call_tool("stuck", &Map::new(), &mut User::default(), &go(), SHORT)
            .unwrap_err();
        let ClientError::Timeout { unanswered, .. } = &e else {
            panic!("{e}");
        };
        assert_eq!(unanswered, &["elicitation/create"]);
        assert!(e.to_string().contains("it sent elicitation/create"), "{e}");
        assert!(sent(&log).iter().all(|m| m.get("method").is_some()));
    }

    #[test]
    fn a_server_that_stops_is_reported_as_exited() {
        let (mut client, _) = old_client(|msg| match method(msg) {
            "tools/call" => vec![Value::Null],
            _ => vec![],
        });
        let e = client
            .call_tool("x", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap_err();
        assert_eq!(e, ClientError::Exited(String::new()));
        assert_eq!(e.to_string(), "the server stopped or closed the connection");
        // It stays that way: the caller starts the server again.
        let e = client.list_tools().unwrap_err();
        assert!(matches!(e, ClientError::Exited(_)), "{e}");

        // One that stops during the handshake.
        let (conn, _) = wire(|_| vec![Value::Null]);
        let e = Client::connect(conn, info(), PATIENT).unwrap_err();
        assert!(matches!(e, ClientError::Exited(_)), "{e}");
    }

    #[test]
    fn a_refused_call_is_an_error_with_the_servers_words() {
        let (mut client, _) = old_client(|msg| match method(msg) {
            "tools/call" => vec![json!({"jsonrpc": "2.0", "id": msg["id"], "error": {
                "code": code::INVALID_PARAMS, "message": "Unknown tool: nope", "data": {"tool": "nope"},
            }})],
            _ => vec![],
        });
        let e = client
            .call_tool("nope", &Map::new(), &mut User::default(), &go(), PATIENT)
            .unwrap_err();
        assert_eq!(
            e,
            ClientError::Rpc {
                method: "tools/call".to_owned(),
                code: code::INVALID_PARAMS,
                message: "Unknown tool: nope".to_owned(),
                data: Some(json!({"tool": "nope"})),
            }
        );
        assert_eq!(
            e.to_string(),
            "the server refused tools/call: Unknown tool: nope (code -32602)"
        );
    }

    #[test]
    fn errors_read_as_sentences() {
        let exited = ClientError::Exited("a\nb\nc\nd\ne\nf: no licence".to_owned());
        assert_eq!(
            exited.to_string(),
            "the server stopped or closed the connection; the last it wrote: b | c | d | e | f: no licence"
        );
        assert_eq!(seconds(Duration::from_secs(120)), "120 s");
        assert_eq!(seconds(Duration::from_millis(1500)), "1.5 s");
        assert_eq!(CONNECT_TIMEOUT, Duration::from_secs(10));
        assert_eq!(CALL_TIMEOUT, Duration::from_secs(120));
    }

    #[test]
    fn a_client_can_move_to_a_worker_thread() {
        fn sendable<T: Send>() {}
        sendable::<Client>();
        sendable::<StdioConn>();
        sendable::<ClientError>();
    }

    #[test]
    fn crate_spawns_no_process() {
        // Put together from pieces, so that this file does not hold the
        // text it looks for.
        let needle = ["Command", "::", "new"].concat();
        let mut checked = Vec::new();
        let mut folders = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(&folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let source = std::fs::read_to_string(&path).unwrap();
                    assert!(
                        !source.contains(&needle),
                        "{} starts a program; the application does that, under its own rules",
                        path.display()
                    );
                    checked.push(path);
                }
            }
        }
        // The check looked at the client's own files, among the others.
        for name in ["mod.rs", "conn.rs", "stdio.rs", "http.rs"] {
            assert!(
                checked.iter().any(|p| p.ends_with(name)),
                "{name} was not checked"
            );
        }
    }
}
