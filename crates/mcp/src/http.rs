//! Streamable HTTP on the loopback address: one JSON-RPC message per
//! `POST /mcp`, answered with one JSON object.
//!
//! - Every request needs `Authorization: Bearer <key>` (the local-API key,
//!   from the connection file only programs of this user can read). An
//!   `Origin` header, when present, must be a page of this computer
//!   (`localhost`, `127.0.0.1`, `[::1]`): another site in a browser is
//!   refused with 403 (DNS rebinding).
//! - A **2026-07-28** request (its `_meta` names the version) stands
//!   alone; its `MCP-Protocol-Version`, `Mcp-Method` and (for
//!   `tools/call`, `prompts/get`, `resources/read`) `Mcp-Name` headers
//!   must agree with the body (`-32020`, HTTP 400 otherwise).
//! - A **2025** client starts with `initialize` and gets an
//!   `Mcp-Session-Id` that its next requests carry (400 without it, 404
//!   for one this server does not know).
//! - Notifications and responses get 202. `GET` and `DELETE` get 405: no
//!   stream from the server (questions to a 2025 client over HTTP are not
//!   carried; the application asks in its window or as text instead).
//!
//! Requests are read and answers written by `codec::http1`, by its rule set
//! [`Rules::LooseLf`]: the rules this server has always read by (a bare LF
//! or CRLF ends a line, UTF-8, any header name, lines without a colon left
//! out), so that it takes exactly what it took. The body comes by
//! `Content-Length` alone. The table in `codec::http1` puts these rules
//! beside the others; docs/decisions.md, package ENG-2d, has the full
//! story.

use crate::rpc::{self, Incoming};
use crate::session::{Handler, NoPeer, Session};
use crate::{MODERN, code, meta};
use codec::http1::{self, Connection, Framing, Limits, Rules};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::sync::Mutex;

/// The rules requests are read by.
const RULES: Rules = Rules::LooseLf;
/// Longest header block read (bytes): the header lines and the empty line
/// behind them, and the part of a request line read here over
/// [`REQUEST_LINE_FREE`].
const MAX_HEAD: usize = 64 * 1024;
/// The bytes of a request line read here that the head's limit does not
/// count. The reader before `codec::http1` read the request line in a piece
/// of at most 8 KiB and took the rest of a longer line as header lines,
/// counted in [`MAX_HEAD`] with them; the limits keep exactly that bound.
const REQUEST_LINE_FREE: usize = 8 * 1024;
/// Longest request line read here (bytes, its line end included), when the
/// caller has not read it already: 8 KiB, and the rest within the head with
/// room for its empty line (2 bytes).
const MAX_REQUEST_LINE: usize = REQUEST_LINE_FREE + MAX_HEAD - 2;
/// Longest body read (bytes).
const MAX_BODY: usize = 16 * 1024 * 1024;
/// 2025 sessions kept at most.
const MAX_SESSIONS: usize = 64;

/// One HTTP request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// `POST`, `GET` …
    pub method: String,
    /// The path asked (`/mcp`).
    pub target: String,
    /// Header names and values, as sent.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl HttpRequest {
    /// A header's value (names ignore case).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// The client keeps the connection open for another request.
    #[must_use]
    pub fn keep_alive(&self) -> bool {
        !self
            .header("connection")
            .is_some_and(|c| c.eq_ignore_ascii_case("close"))
    }
}

/// One HTTP response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// The status code.
    pub status: u16,
    /// Headers besides the length and the connection.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// A JSON body.
    #[must_use]
    pub fn json(status: u16, v: &Value) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: serde_json::to_vec(v).unwrap_or_default(),
        }
    }

    /// No body.
    #[must_use]
    pub fn empty(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// Write it: the status line, the headers in their order,
    /// `Content-Length`, then `Connection: keep-alive` or
    /// `Connection: close` (`codec::http1::response_with`).
    ///
    /// # Errors
    /// Writing failed.
    pub fn write_to<W: Write>(&self, w: &mut W, keep_alive: bool) -> std::io::Result<()> {
        let headers: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let connection = if keep_alive {
            Connection::KeepAlive
        } else {
            Connection::Close
        };
        w.write_all(&http1::response_with(
            self.status,
            &headers,
            &self.body,
            connection,
        ))?;
        w.flush()
    }
}

/// The line starts an HTTP request (`POST /mcp HTTP/1.1`).
#[must_use]
pub fn is_request_line(line: &str) -> bool {
    let mut words = line.split(' ');
    matches!(
        words.next(),
        Some("POST" | "GET" | "DELETE" | "OPTIONS" | "PUT" | "HEAD" | "PATCH")
    ) && words.nth(1).is_some_and(|v| v.starts_with("HTTP/1."))
}

/// Read one request. `first` is its request line when it was read
/// already. `None` at the end of the connection.
///
/// # Errors
/// Reading failed, or the request is malformed or too large.
pub fn read_request<R: BufRead>(
    reader: &mut R,
    first: Option<String>,
) -> std::io::Result<Option<HttpRequest>> {
    // The bytes of the request line the head's limit counts.
    let mut line_over = 0;
    let line = match first {
        Some(l) => l,
        None => {
            if at_end(reader)? {
                return Ok(None);
            }
            let limits = Limits {
                head_bytes: MAX_REQUEST_LINE,
                ..Limits::default()
            };
            let mut counted = Counted {
                inner: &mut *reader,
                taken: 0,
            };
            let line =
                http1::read_start_line(&mut counted, &limits, RULES).map_err(head_refusal)?;
            line_over = counted.taken.saturating_sub(REQUEST_LINE_FREE);
            line
        }
    };
    // The method and the target are the first two words; the rest of the
    // line is not looked at (as before the move to `codec::http1`, whose
    // `Head::request_line` wants exactly three).
    let mut words = line.trim_end().split(' ');
    let (Some(method), Some(target)) = (words.next(), words.next()) else {
        return Err(bad("not an HTTP request line"));
    };
    let limits = Limits {
        head_bytes: MAX_HEAD.saturating_sub(line_over),
        headers: Limits::default().headers,
        body_bytes: MAX_BODY,
    };
    let head = http1::Head {
        start: String::new(),
        headers: http1::read_header_lines(reader, &limits, RULES).map_err(head_refusal)?,
    };
    // A transfer coding is refused whatever `Content-Length` says beside
    // it: this server reads no chunked body.
    if head
        .header("transfer-encoding")
        .is_some_and(|t| !t.eq_ignore_ascii_case("identity"))
    {
        return Err(bad(
            "chunked request bodies are not read; send Content-Length",
        ));
    }
    let len = head
        .content_length(RULES)
        .map_err(|_| bad("a bad Content-Length"))?
        .unwrap_or(0);
    let body = http1::read_body(reader, Framing::Length(len), &limits).map_err(body_refusal)?;
    Ok(Some(HttpRequest {
        method: method.to_owned(),
        target: target.to_owned(),
        headers: head.headers,
        body,
    }))
}

/// The connection has ended: no byte waits. A read interrupted by a signal
/// is tried again, as std's `read_line`, which this reader used before,
/// does.
fn at_end<R: BufRead>(reader: &mut R) -> io::Result<bool> {
    loop {
        match reader.fill_buf() {
            Ok(seen) => return Ok(seen.is_empty()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// A reader that counts the bytes taken from it.
struct Counted<'a, R> {
    inner: &'a mut R,
    taken: usize,
}

impl<R: BufRead> io::Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.taken = self.taken.saturating_add(n);
        Ok(n)
    }
}

impl<R: BufRead> BufRead for Counted<'_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.inner.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.taken = self.taken.saturating_add(amount);
        self.inner.consume(amount);
    }
}

/// A refusal with its sentence.
fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
}

/// What `codec::http1` found in a request line or the header lines, as the
/// sentence this reader has always answered with (the application sends
/// it back in a 400 answer).
fn head_refusal(error: http1::Error) -> io::Error {
    match error {
        http1::Error::Io(e) => e,
        // The words of std's `read_line`, which this reader used before.
        http1::Error::NotText => bad("stream did not contain valid UTF-8"),
        http1::Error::NoStartLine => bad("not an HTTP request line"),
        // The connection ended inside the head, or the head is too long.
        // Nothing else comes from a head read by the loose rules, which
        // refuse nothing more in a line.
        _ => bad("the headers do not end"),
    }
}

/// What `codec::http1` found while it read a body of `Content-Length`
/// bytes, as the sentence this reader has always answered with.
fn body_refusal(error: http1::Error) -> io::Error {
    match error {
        http1::Error::Io(e) => e,
        http1::Error::BodyTooLarge { .. } => bad("the body is larger than 16 MB"),
        // The connection ended inside the body (nothing else comes from a
        // body read by its length): the words of std's `read_exact`, which
        // this reader used before.
        _ => io::Error::new(io::ErrorKind::UnexpectedEof, "failed to fill whole buffer"),
    }
}

/// An `Origin` of this computer's own pages.
#[must_use]
pub fn origin_allowed(origin: &str) -> bool {
    let Some((scheme, rest)) = origin.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "http" | "https") {
        return false;
    }
    let host = if let Some(r) = rest.strip_prefix('[') {
        r.split(']').next().map(|h| format!("[{h}]"))
    } else {
        rest.split([':', '/']).next().map(str::to_owned)
    };
    matches!(host.as_deref(), Some("localhost" | "127.0.0.1" | "[::1]"))
}

/// The MCP endpoint: the key and the 2025 sessions. Shared by the
/// connections (each brings its own [`Handler`]).
#[derive(Debug)]
pub struct Endpoint {
    token: String,
    sessions: Mutex<HashMap<String, Session>>,
}

impl Endpoint {
    /// An endpoint taking this key.
    #[must_use]
    pub fn new(token: impl Into<String>) -> Self {
        Self {
            token: token.into(),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// Answer one request.
    pub fn handle(&self, req: &HttpRequest, handler: &mut dyn Handler) -> HttpResponse {
        let path = req.target.split('?').next().unwrap_or("");
        if path != "/mcp" && path != "/mcp/" {
            return HttpResponse::json(404, &json!({"error": "the MCP endpoint is /mcp"}));
        }
        if let Some(o) = req.header("origin")
            && !origin_allowed(o)
        {
            return rpc_error(403, code::INVALID_REQUEST, "Forbidden origin");
        }
        let given = req
            .header("authorization")
            .and_then(|a| {
                let (scheme, key) = a.split_once(' ')?;
                scheme.eq_ignore_ascii_case("bearer").then_some(key.trim())
            })
            .unwrap_or("");
        if !constant_time_eq(given.as_bytes(), self.token.as_bytes()) {
            return rpc_error(
                401,
                code::INVALID_REQUEST,
                "send Authorization: Bearer <key> (the key is in api.txt beside OpenStation's settings)",
            )
            .with_header("WWW-Authenticate", "Bearer realm=\"OpenStation\"");
        }
        if req.method != "POST" {
            return HttpResponse::empty(405).with_header("Allow", "POST");
        }
        let msg = match std::str::from_utf8(&req.body)
            .map_err(|_| rpc::error(&Value::Null, code::PARSE, "the body is not UTF-8", None))
            .and_then(rpc::parse)
        {
            Ok(m) => m,
            Err(e) => return HttpResponse::json(400, &e),
        };
        let (id, method, params) = match msg {
            Incoming::Request { id, method, params } => (id, method, params),
            Incoming::Notification { .. } | Incoming::Response { .. } => {
                return HttpResponse::empty(202);
            }
        };
        let version = params
            .get("_meta")
            .and_then(|m| m.get(meta::VERSION))
            .and_then(Value::as_str);
        if version.is_some() {
            return Self::modern(req, &id, &method, &params, handler);
        }
        self.legacy(req, &id, &method, &params, handler)
    }

    fn modern(
        req: &HttpRequest,
        id: &Value,
        method: &str,
        params: &Value,
        handler: &mut dyn Handler,
    ) -> HttpResponse {
        let version = params
            .get("_meta")
            .and_then(|m| m.get(meta::VERSION))
            .and_then(Value::as_str)
            .unwrap_or("");
        if version != MODERN {
            // The session reports the unsupported version itself.
            return answer(
                id,
                Session::new().request(method, params, handler, &mut NoPeer),
                true,
            );
        }
        let mismatch = |what: &str| {
            HttpResponse::json(
                400,
                &rpc::error(
                    id,
                    code::HEADER_MISMATCH,
                    &format!("Header mismatch: {what}"),
                    None,
                ),
            )
        };
        if req.header("mcp-protocol-version") != Some(version) {
            return mismatch("MCP-Protocol-Version differs from the body's protocol version");
        }
        if req.header("mcp-method") != Some(method) {
            return mismatch("Mcp-Method differs from the body's method");
        }
        let name_key = match method {
            "tools/call" | "prompts/get" => Some("name"),
            "resources/read" => Some("uri"),
            _ => None,
        };
        if let Some(k) = name_key {
            let body_name = params.get(k).and_then(Value::as_str);
            let header = req.header("mcp-name").map(decode_header_value);
            if header.as_deref() != body_name {
                return mismatch("Mcp-Name differs from the body");
            }
        }
        answer(
            id,
            Session::new().request(method, params, handler, &mut NoPeer),
            true,
        )
    }

    fn legacy(
        &self,
        req: &HttpRequest,
        id: &Value,
        method: &str,
        params: &Value,
        handler: &mut dyn Handler,
    ) -> HttpResponse {
        let Ok(mut sessions) = self.sessions.lock() else {
            return HttpResponse::empty(503);
        };
        if method == "initialize" {
            let mut s = Session::new();
            let r = s.request(method, params, handler, &mut NoPeer);
            let sid = crate::random_hex();
            if sessions.len() >= MAX_SESSIONS
                && let Some(k) = sessions.keys().next().cloned()
            {
                sessions.remove(&k);
            }
            sessions.insert(sid.clone(), s);
            return answer(id, r, false).with_header("Mcp-Session-Id", &sid);
        }
        let Some(sid) = req.header("mcp-session-id") else {
            return rpc_error(
                400,
                code::INVALID_REQUEST,
                "start with initialize (2025) or put the protocol version in _meta (2026-07-28)",
            );
        };
        let Some(session) = sessions.get_mut(sid) else {
            return rpc_error(
                404,
                code::INVALID_REQUEST,
                "this session is not known (initialize again)",
            );
        };
        let r = session.request(method, params, handler, &mut NoPeer);
        answer(id, r, false)
    }
}

/// A JSON-RPC answer as HTTP: errors of 2026-07-28 requests carry an
/// error status (404 for a method not found, 400 otherwise).
fn answer(id: &Value, r: Result<Value, crate::session::RpcError>, modern: bool) -> HttpResponse {
    match r {
        Ok(v) => HttpResponse::json(200, &rpc::result(id, v)),
        Err(e) => {
            let status = if !modern {
                200
            } else if e.code == code::METHOD_NOT_FOUND {
                404
            } else {
                400
            };
            HttpResponse::json(status, &rpc::error(id, e.code, &e.message, e.data))
        }
    }
}

fn rpc_error(status: u16, c: i64, message: &str) -> HttpResponse {
    HttpResponse::json(status, &rpc::error(&Value::Null, c, message, None))
}

/// A header value, decoded when it is `=?base64?…?=` (2026-07-28: values
/// that are not plain ASCII).
fn decode_header_value(v: &str) -> String {
    v.strip_prefix("=?base64?")
        .and_then(|r| r.strip_suffix("?="))
        .and_then(crate::b64::decode)
        .and_then(|b| String::from_utf8(b).ok())
        .unwrap_or_else(|| v.to_owned())
}

/// Equal keys, compared without stopping at the first difference.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::session::{ServerInfo, ToolCall, ToolReply, ToolResult};

    struct One;

    impl Handler for One {
        fn info(&self) -> ServerInfo {
            ServerInfo {
                name: "one".into(),
                title: "One".into(),
                version: "1".into(),
                description: String::new(),
                instructions: String::new(),
            }
        }
        fn tools(&mut self) -> Vec<Value> {
            vec![json!({"name": "hi", "inputSchema": {"type": "object"}})]
        }
        fn call_tool(&mut self, call: &ToolCall) -> ToolReply {
            if call.name == "hi" {
                ToolReply::Done(ToolResult::text("hello"))
            } else {
                ToolReply::Unknown
            }
        }
    }

    fn post(headers: &[(&str, &str)], body: &Value) -> HttpRequest {
        let mut h: Vec<(String, String)> = vec![
            ("Authorization".into(), "Bearer k".into()),
            ("Content-Type".into(), "application/json".into()),
            (
                "Accept".into(),
                "application/json, text/event-stream".into(),
            ),
        ];
        h.extend(
            headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
        );
        HttpRequest {
            method: "POST".into(),
            target: "/mcp".into(),
            headers: h,
            body: serde_json::to_vec(body).unwrap(),
        }
    }

    fn body(r: &HttpResponse) -> Value {
        serde_json::from_slice(&r.body).unwrap()
    }

    fn modern_call(name: &str) -> Value {
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": name,
            "_meta": {meta::VERSION: MODERN, meta::CAPABILITIES: {}}
        }})
    }

    #[test]
    fn key_origin_and_methods_are_checked() {
        let ep = Endpoint::new("k");
        let ok = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        let mut r = post(&[], &ok);
        r.headers[0].1 = "Bearer wrong".into();
        assert_eq!(ep.handle(&r, &mut One).status, 401);
        let r = post(&[("Origin", "https://evil.example")], &ok);
        assert_eq!(ep.handle(&r, &mut One).status, 403);
        let r = post(&[("Origin", "http://localhost:6274")], &ok);
        assert_eq!(
            ep.handle(&r, &mut One).status,
            400,
            "a 2025 request without a session"
        );
        let mut g = post(&[], &ok);
        g.method = "GET".into();
        assert_eq!(ep.handle(&g, &mut One).status, 405);
        let n = post(
            &[],
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        );
        assert_eq!(ep.handle(&n, &mut One).status, 202);
        let mut p = post(&[], &ok);
        p.target = "/other".into();
        assert_eq!(ep.handle(&p, &mut One).status, 404);
        assert!(origin_allowed("http://127.0.0.1:8080"));
        assert!(origin_allowed("http://[::1]:3000"));
        assert!(!origin_allowed("null"));
        assert!(!origin_allowed("http://localhost.evil.example"));
    }

    #[test]
    fn a_2026_request_needs_headers_that_agree() {
        let ep = Endpoint::new("k");
        let good = [
            ("MCP-Protocol-Version", MODERN),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "hi"),
        ];
        let r = ep.handle(&post(&good, &modern_call("hi")), &mut One);
        assert_eq!(r.status, 200);
        assert_eq!(body(&r)["result"]["content"][0]["text"], "hello");
        assert_eq!(body(&r)["result"]["resultType"], "complete");
        // Base64-encoded name.
        let enc = format!("=?base64?{}?=", crate::b64::encode(b"hi"));
        let r = ep.handle(
            &post(
                &[
                    ("MCP-Protocol-Version", MODERN),
                    ("Mcp-Method", "tools/call"),
                    ("Mcp-Name", &enc),
                ],
                &modern_call("hi"),
            ),
            &mut One,
        );
        assert_eq!(r.status, 200);
        let r = ep.handle(
            &post(
                &[
                    ("MCP-Protocol-Version", MODERN),
                    ("Mcp-Method", "tools/call"),
                    ("Mcp-Name", "other"),
                ],
                &modern_call("hi"),
            ),
            &mut One,
        );
        assert_eq!(r.status, 400);
        assert_eq!(body(&r)["error"]["code"], code::HEADER_MISMATCH);
        let r = ep.handle(
            &post(&[("Mcp-Method", "tools/call")], &modern_call("hi")),
            &mut One,
        );
        assert_eq!(body(&r)["error"]["code"], code::HEADER_MISMATCH);
        // An unknown method: 404.
        let m = json!({"jsonrpc": "2.0", "id": 2, "method": "x/y", "params": {"_meta": {meta::VERSION: MODERN, meta::CAPABILITIES: {}}}});
        let r = ep.handle(
            &post(
                &[("MCP-Protocol-Version", MODERN), ("Mcp-Method", "x/y")],
                &m,
            ),
            &mut One,
        );
        assert_eq!(r.status, 404);
    }

    #[test]
    fn a_2025_client_gets_a_session() {
        let ep = Endpoint::new("k");
        let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "c"}}});
        let r = ep.handle(&post(&[], &init), &mut One);
        assert_eq!(r.status, 200);
        let sid = r
            .headers
            .iter()
            .find(|(k, _)| k == "Mcp-Session-Id")
            .map(|(_, v)| v.clone())
            .unwrap();
        let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
        let r = ep.handle(
            &post(
                &[
                    ("Mcp-Session-Id", &sid),
                    ("MCP-Protocol-Version", "2025-11-25"),
                ],
                &list,
            ),
            &mut One,
        );
        assert_eq!(body(&r)["result"]["tools"][0]["name"], "hi");
        let r = ep.handle(&post(&[("Mcp-Session-Id", "gone")], &list), &mut One);
        assert_eq!(r.status, 404);
    }

    #[test]
    fn requests_are_read_and_responses_written() {
        let raw = "POST /mcp HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\n\r\n{}";
        let mut reader = std::io::BufReader::new(raw.as_bytes());
        let req = read_request(&mut reader, None).unwrap().unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.header("host"), Some("x"));
        assert_eq!(req.body, b"{}");
        assert!(read_request(&mut reader, None).unwrap().is_none());
        assert!(is_request_line("POST /mcp HTTP/1.1"));
        assert!(!is_request_line("token abc"));
        let mut out = Vec::new();
        HttpResponse::json(200, &json!({"a": 1}))
            .write_to(&mut out, false)
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(text.contains("Content-Length: 7\r\n"));
        assert!(text.ends_with("{\"a\":1}"));
    }

    // ---- What the reader takes, pinned before it moved to `codec` ------------
    //
    // These tests were written against the reader of this file as it was
    // before it moved to `codec::http1` (docs/decisions.md, package ENG-2d),
    // passed there, and pass unchanged after the move.

    fn read_raw(raw: &[u8], first: Option<&str>) -> std::io::Result<Option<HttpRequest>> {
        let mut reader = std::io::BufReader::new(raw);
        read_request(&mut reader, first.map(str::to_owned))
    }

    fn read_ok(raw: &[u8]) -> HttpRequest {
        read_raw(raw, None).unwrap().unwrap()
    }

    fn refusal(raw: &[u8]) -> String {
        match read_raw(raw, None) {
            Err(e) => e.to_string(),
            Ok(r) => panic!("read, not refused: {r:?}"),
        }
    }

    fn fields(req: &HttpRequest) -> Vec<(&str, &str)> {
        req.headers
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect()
    }

    /// A head of exactly `total` bytes of header lines (the empty line
    /// included; the request line is not counted), in lines shorter than
    /// 8 KiB.
    fn header_bytes(total: usize) -> String {
        let mut text = String::new();
        let mut left = total - 2;
        while left > 0 {
            // "X: " + filler + CRLF; never leave less than a whole line.
            let line = if left > 8000 {
                4000.min(left - 1000)
            } else {
                left
            };
            text.push_str("X: ");
            text.push_str(&"a".repeat(line - 5));
            text.push_str("\r\n");
            left -= line;
        }
        text.push_str("\r\n");
        assert_eq!(text.len(), total);
        text
    }

    #[test]
    fn request_lines_and_line_ends_are_read_as_pinned() {
        // CRLF, a bare LF, and every CR in front of the LF go with the end
        // of the line; a line of CRs alone is the empty line.
        let req = read_ok(b"POST /mcp HTTP/1.1\nHost: a\r\nX: 1\r\r\n\r\r\nrest");
        assert_eq!(req.method, "POST");
        assert_eq!(req.target, "/mcp");
        assert_eq!(fields(&req), [("Host", "a"), ("X", "1")]);
        assert!(req.body.is_empty());
        // The method and the target are the first two words; the rest of
        // the line is not looked at.
        let req = read_ok(b"PUT /x?q=1 HTTP/1.1 extra\r\n\r\n");
        assert_eq!(
            (req.method.as_str(), req.target.as_str()),
            ("PUT", "/x?q=1")
        );
        let req = read_ok(b"FOO /mcp\r\n\r\n");
        assert_eq!((req.method.as_str(), req.target.as_str()), ("FOO", "/mcp"));
        let req = read_ok(b"POST /mcp HTTP/1.1  \t\r\n\r\n");
        assert_eq!(req.target, "/mcp");
        // A request line handed in by the caller (the app reads the first
        // line itself to tell its line protocol from HTTP).
        let req = read_raw(b"Host: b\r\n\r\n", Some("POST /mcp/ HTTP/1.1"))
            .unwrap()
            .unwrap();
        assert_eq!(
            (req.method.as_str(), req.target.as_str()),
            ("POST", "/mcp/")
        );
        assert_eq!(fields(&req), [("Host", "b")]);
        // The end of the connection before a request: no request.
        assert!(read_raw(b"", None).unwrap().is_none());
    }

    #[test]
    fn header_lines_are_read_as_pinned() {
        let raw = "POST /mcp HTTP/1.1\r\n\
                   X-Name: Bj\u{f6}rn\r\n\
                   Bad Name : 1\r\n\
                   : 2\r\n\
                   no colon here\r\n\
                   A: one\r\n two\r\n  B: three\r\n\
                   C: b\u{1}c\td\r\n\
                   D: \u{a0}e\u{a0}\r\n\
                   E: [::1]:80\r\n\
                   \r\n";
        let req = read_ok(raw.as_bytes());
        assert_eq!(
            fields(&req),
            [
                ("X-Name", "Bj\u{f6}rn"),
                ("Bad Name", "1"),
                ("", "2"),
                ("A", "one"),
                ("B", "three"),
                ("C", "b\u{1}c\td"),
                ("D", "e"),
                ("E", "[::1]:80"),
            ]
        );
        // Header lines are not counted.
        let mut many = "POST /mcp HTTP/1.1\r\n".to_owned();
        for n in 0..300 {
            many.push_str(&format!("X-{n}: {n}\r\n"));
        }
        many.push_str("\r\n");
        assert_eq!(read_ok(many.as_bytes()).headers.len(), 300);
    }

    #[test]
    fn bodies_are_read_as_pinned() {
        // The first Content-Length, as Rust reads a number; the reader
        // stops behind the body, so a kept connection reads on.
        let raw: &[u8] = b"POST /mcp HTTP/1.1\r\nContent-Length: +2\r\ncontent-length: 9\r\n\r\n{}\
                           POST /mcp HTTP/1.1\r\nTransfer-Encoding: IDENTITY\r\nContent-Length:  3 \r\n\r\nabc\
                           GET /mcp HTTP/1.1\r\n\r\n";
        let mut reader = std::io::BufReader::new(raw);
        let one = read_request(&mut reader, None).unwrap().unwrap();
        assert_eq!(one.body, b"{}");
        let two = read_request(&mut reader, None).unwrap().unwrap();
        assert_eq!(two.body, b"abc");
        let three = read_request(&mut reader, None).unwrap().unwrap();
        assert_eq!(three.method, "GET");
        assert!(three.body.is_empty(), "no Content-Length: no body");
        assert!(read_request(&mut reader, None).unwrap().is_none());
    }

    #[test]
    fn refusals_keep_their_messages() {
        assert_eq!(
            refusal(b"POST /mcp HTTP/1.1\r\nX: \xff\r\n\r\n"),
            "stream did not contain valid UTF-8"
        );
        assert_eq!(
            refusal(b"POST /\xffmcp HTTP/1.1\r\n\r\n"),
            "stream did not contain valid UTF-8"
        );
        for raw in [&b"\r\nHost: a\r\n\r\n"[..], b"POST\r\n\r\n", b"   \r\n\r\n"] {
            assert_eq!(refusal(raw), "not an HTTP request line", "{raw:?}");
        }
        for coding in ["chunked", "gzip", "identity, chunked"] {
            let raw = format!(
                "POST /mcp HTTP/1.1\r\nTransfer-Encoding: {coding}\r\nContent-Length: 2\r\n\r\n{{}}"
            );
            assert_eq!(
                refusal(raw.as_bytes()),
                "chunked request bodies are not read; send Content-Length",
                "{coding}"
            );
        }
        for length in ["x", "-1", "1 2", ""] {
            let raw = format!("POST /mcp HTTP/1.1\r\nContent-Length: {length}\r\n\r\n");
            assert_eq!(
                refusal(raw.as_bytes()),
                "a bad Content-Length",
                "{length:?}"
            );
        }
        assert_eq!(
            refusal(b"POST /mcp HTTP/1.1\r\nContent-Length: 16777217\r\n\r\n{}"),
            "the body is larger than 16 MB"
        );
        // At the limit the length is taken, and a body that stops short
        // is refused.
        assert_eq!(
            refusal(b"POST /mcp HTTP/1.1\r\nContent-Length: 16777216\r\n\r\n{}"),
            "failed to fill whole buffer"
        );
        for raw in [
            &b"POST /mcp HTTP/1.1\r\nHost: a\r\n"[..],
            b"POST /mcp HTTP/1.1\r\n",
            b"POST /mcp HTTP/1.1",
            b"POST /mcp HTTP/1.1\r\nHost: a",
        ] {
            assert_eq!(refusal(raw), "the headers do not end", "{raw:?}");
        }
    }

    #[test]
    fn the_head_limit_holds_to_the_byte() {
        let at = |total: usize| format!("POST /mcp HTTP/1.1\r\n{}", header_bytes(total));
        assert!(read_ok(at(MAX_HEAD).as_bytes()).headers.len() > 8);
        assert_eq!(
            refusal(at(MAX_HEAD + 1).as_bytes()),
            "the headers do not end"
        );
        // The request line is not counted in the head's bytes.
        let long_target = format!(
            "POST /mcp?{} HTTP/1.1\r\n{}",
            "q".repeat(5000),
            header_bytes(MAX_HEAD)
        );
        assert_eq!(read_ok(long_target.as_bytes()).target.len(), 5005);
    }

    // ---- Pinned at the review of ENG-2d; they pass on the old reader too ----

    /// The bound of the old reader, to the byte: a request line read here
    /// has 8 KiB that the head does not count, and the rest of it counts in
    /// the head's 64 KiB with the header lines and the empty line. So it
    /// may have 8 KiB + 64 KiB - 2 bytes, its line end included, when only
    /// the empty line follows. This test passes on the old reader too (run
    /// there for the review of ENG-2d): the first two words of a longer
    /// line are what that reader saw, so only the method is compared.
    #[test]
    fn a_request_line_read_here_holds_the_old_bound_to_the_byte() {
        let line = |total: usize| {
            let filler = "q".repeat(total - "POST /mcp? HTTP/1.1\r\n".len());
            format!("POST /mcp?{filler} HTTP/1.1\r\n")
        };
        assert_eq!(MAX_REQUEST_LINE, 8 * 1024 + 64 * 1024 - 2);
        let at = format!("{}\r\n", line(MAX_REQUEST_LINE));
        assert_eq!(at.len(), MAX_REQUEST_LINE + 2);
        assert_eq!(read_ok(at.as_bytes()).method, "POST");
        assert_eq!(
            refusal(format!("{}\r\n", line(MAX_REQUEST_LINE + 1)).as_bytes()),
            "the headers do not end"
        );
        // A line of 8 KiB + 20 000 bytes leaves 64 KiB - 20 000 bytes for
        // the header lines and the empty line; one byte more is refused.
        let long = 8 * 1024 + 20_000;
        let room = MAX_HEAD - 20_000;
        let req = read_ok(format!("{}{}", line(long), header_bytes(room)).as_bytes());
        assert_eq!(req.method, "POST");
        assert_eq!(
            req.headers.iter().filter(|(k, _)| k == "X").count(),
            req.headers.len()
        );
        assert!(req.headers.len() > 8);
        assert_eq!(
            refusal(format!("{}{}", line(long), header_bytes(room + 1)).as_bytes()),
            "the headers do not end"
        );
        // A line of 8 KiB, its end included, takes nothing from the head; a
        // longer one takes its bytes over 8 KiB. (Three over: the old
        // reader's second piece was then "1\r\n"; with one over it was the
        // lone LF, which that reader took for the empty line.)
        let req = read_ok(format!("{}{}", line(8 * 1024), header_bytes(MAX_HEAD)).as_bytes());
        assert_eq!(req.method, "POST");
        assert_eq!(
            refusal(format!("{}{}", line(8 * 1024 + 3), header_bytes(MAX_HEAD)).as_bytes()),
            "the headers do not end"
        );
        let req =
            read_ok(format!("{}{}", line(8 * 1024 + 3), header_bytes(MAX_HEAD - 3)).as_bytes());
        assert_eq!(req.method, "POST");
    }

    /// A line the caller read itself is not measured here, and the head
    /// keeps its whole 64 KiB.
    #[test]
    fn a_request_line_handed_in_is_not_measured() {
        let given = format!("POST /mcp?{} HTTP/1.1", "q".repeat(200_000));
        let req = read_raw(b"\r\n", Some(&given)).unwrap().unwrap();
        assert_eq!(req.target.len(), 200_005);
        let req = read_raw(header_bytes(MAX_HEAD).as_bytes(), Some(&given))
            .unwrap()
            .unwrap();
        assert!(req.headers.len() > 8);
        assert_eq!(
            read_raw(header_bytes(MAX_HEAD + 1).as_bytes(), Some(&given))
                .unwrap_err()
                .to_string(),
            "the headers do not end"
        );
    }

    /// A read interrupted by a signal is tried again, in the request line,
    /// the header lines and the body, as std's readers did in the old
    /// reader.
    #[test]
    fn an_interrupted_read_is_tried_again() {
        struct Interrupting<'a> {
            bytes: &'a [u8],
            interrupt: bool,
        }
        impl io::Read for Interrupting<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                self.interrupt = !self.interrupt;
                if self.interrupt {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let Some((first, rest)) = self.bytes.split_first() else {
                    return Ok(0);
                };
                buf[0] = *first;
                self.bytes = rest;
                Ok(1)
            }
        }
        let raw = b"POST /mcp HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\n\r\n{}";
        let mut reader = io::BufReader::new(Interrupting {
            bytes: raw,
            interrupt: false,
        });
        let req = read_request(&mut reader, None).unwrap().unwrap();
        assert_eq!((req.method.as_str(), req.target.as_str()), ("POST", "/mcp"));
        assert_eq!(fields(&req), [("Host", "a"), ("Content-Length", "2")]);
        assert_eq!(req.body, b"{}");
        assert!(read_request(&mut reader, None).unwrap().is_none());
    }

    // ---- What reads differently since the move (docs/decisions.md, ENG-2d) --

    /// A line over 8 KiB is read whole. The old reader cut it into 8 KiB
    /// pieces and read each piece as a line of its own, so the value was
    /// cut short and its rest became a header of its own or was dropped.
    #[test]
    fn a_line_over_8_kib_is_read_whole() {
        let value = format!("{}:{}", "v".repeat(9000), "w".repeat(9000));
        let raw = format!("POST /mcp HTTP/1.1\r\nX-Long: {value}\r\nHost: a\r\n\r\n");
        let req = read_ok(raw.as_bytes());
        assert_eq!(fields(&req), [("X-Long", value.as_str()), ("Host", "a")]);
        // A request line over 8 KiB on a kept connection: the whole target.
        let target = format!("/mcp?{}", "q".repeat(20_000));
        let raw = format!("POST {target} HTTP/1.1\r\nHost: a\r\n\r\n");
        let req = read_ok(raw.as_bytes());
        assert_eq!(req.target, target);
        assert_eq!(fields(&req), [("Host", "a")]);
    }

    /// A head whose last line is a lone CR and then the end of the
    /// connection, without the LF, is refused now; the old reader took the
    /// CR for the empty line. No client sends it: "A sender MUST NOT
    /// generate a bare CR (a CR character not immediately followed by LF)
    /// within any protocol elements other than the content." (RFC 9112
    /// section 2.2).
    #[test]
    fn a_head_that_ends_in_a_lone_cr_is_refused() {
        assert_eq!(
            refusal(b"POST /mcp HTTP/1.1\r\nContent-Length: 0\r\n\r"),
            "the headers do not end"
        );
        // With its LF it is the empty line, as before.
        assert!(
            read_ok(b"POST /mcp HTTP/1.1\r\nContent-Length: 0\r\n\r\n")
                .body
                .is_empty()
        );
    }

    #[test]
    fn answers_are_written_byte_for_byte() {
        let written = |r: &HttpResponse, keep: bool| {
            let mut out = Vec::new();
            r.write_to(&mut out, keep).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert_eq!(
            written(&HttpResponse::json(200, &json!({"a": 1})), false),
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 7\r\n\
             Connection: close\r\n\r\n{\"a\":1}"
        );
        assert_eq!(
            written(&HttpResponse::json(200, &json!({"a": 1})), true),
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 7\r\n\
             Connection: keep-alive\r\n\r\n{\"a\":1}"
        );
        // Every status the server and the app send, without a body.
        for (status, phrase) in [
            (200, "OK"),
            (202, "Accepted"),
            (400, "Bad Request"),
            (401, "Unauthorized"),
            (403, "Forbidden"),
            (404, "Not Found"),
            (405, "Method Not Allowed"),
            (415, "Unsupported Media Type"),
            (503, "Service Unavailable"),
        ] {
            assert_eq!(
                written(&HttpResponse::empty(status), true),
                format!(
                    "HTTP/1.1 {status} {phrase}\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n"
                )
            );
        }
        // The endpoint's own answers, headers in their order.
        let ep = Endpoint::new("k");
        let ok = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
        let mut g = post(&[], &ok);
        g.method = "GET".into();
        assert_eq!(
            written(&ep.handle(&g, &mut One), false),
            "HTTP/1.1 405 Method Not Allowed\r\nAllow: POST\r\nContent-Length: 0\r\n\
             Connection: close\r\n\r\n"
        );
        let mut r = post(&[], &ok);
        r.headers[0].1 = "Bearer wrong".into();
        let denied = ep.handle(&r, &mut One);
        let body = String::from_utf8(denied.body.clone()).unwrap();
        assert_eq!(
            written(&denied, true),
            format!(
                "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\n\
                 WWW-Authenticate: Bearer realm=\"OpenStation\"\r\nContent-Length: {}\r\n\
                 Connection: keep-alive\r\n\r\n{body}",
                body.len()
            )
        );
        let n = post(
            &[],
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        );
        assert_eq!(
            written(&ep.handle(&n, &mut One), true),
            "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: keep-alive\r\n\r\n"
        );
    }
}
