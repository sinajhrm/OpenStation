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

use crate::rpc::{self, Incoming};
use crate::session::{Handler, NoPeer, Session};
use crate::{MODERN, code, meta};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::sync::Mutex;

/// Longest header block read (bytes).
const MAX_HEAD: usize = 64 * 1024;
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

    /// Write it.
    ///
    /// # Errors
    /// Writing failed.
    pub fn write_to<W: Write>(&self, w: &mut W, keep_alive: bool) -> std::io::Result<()> {
        let mut head = format!("HTTP/1.1 {} {}\r\n", self.status, reason(self.status));
        for (k, v) in &self.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str(&format!("Content-Length: {}\r\n", self.body.len()));
        head.push_str(if keep_alive {
            "Connection: keep-alive\r\n\r\n"
        } else {
            "Connection: close\r\n\r\n"
        });
        w.write_all(head.as_bytes())?;
        w.write_all(&self.body)?;
        w.flush()
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        503 => "Service Unavailable",
        _ => "Status",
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
    let bad = |why: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, why.to_owned());
    let line = match first {
        Some(l) => l,
        None => {
            let mut l = String::new();
            if reader.by_ref().take(8192).read_line(&mut l)? == 0 {
                return Ok(None);
            }
            l
        }
    };
    let mut words = line.trim_end().split(' ');
    let (Some(method), Some(target)) = (words.next(), words.next()) else {
        return Err(bad("not an HTTP request line"));
    };
    let mut headers = Vec::new();
    let mut size = 0;
    loop {
        let mut h = String::new();
        let n = reader.by_ref().take(8192).read_line(&mut h)?;
        size += n;
        if n == 0 || size > MAX_HEAD {
            return Err(bad("the headers do not end"));
        }
        let h = h.trim_end_matches(['\r', '\n']);
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    let mut req = HttpRequest {
        method: method.to_owned(),
        target: target.to_owned(),
        headers,
        body: Vec::new(),
    };
    if req
        .header("transfer-encoding")
        .is_some_and(|t| !t.eq_ignore_ascii_case("identity"))
    {
        return Err(bad(
            "chunked request bodies are not read; send Content-Length",
        ));
    }
    let len = req
        .header("content-length")
        .map(|v| v.parse::<usize>().map_err(|_| bad("a bad Content-Length")))
        .transpose()?
        .unwrap_or(0);
    if len > MAX_BODY {
        return Err(bad("the body is larger than 16 MB"));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    req.body = body;
    Ok(Some(req))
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
}
