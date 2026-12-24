//! A provider on this computer for the app's tests that need a real
//! connection: a scripted HTTP/1.1 server on `127.0.0.1` that serves one
//! connection per scripted reply, in order, and keeps what each request
//! carried. It is the one test server of the app's tests (SC-M8-30 uses it;
//! a later test that needs a provider on a socket includes this file rather
//! than writing a server of its own).
//!
//! - It binds `127.0.0.1` only: nothing reaches beyond this computer.
//! - It never redirects: no transport follows a redirect, and a provider
//!   that answers with one is refused (docs/decisions.md, package M8-3c5).
//! - Every wait is bounded, so a test that goes wrong fails with a sentence
//!   instead of hanging.
//! - The answers are built from Anthropic's documented Messages stream
//!   events and error shape ([`anthropic_stream`], [`anthropic_error`]), as
//!   the app's other assistant tests build them; they are not captured
//!   streams.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

/// How long the server waits for each connection.
const ACCEPT_LIMIT: Duration = Duration::from_secs(30);

/// How long the server waits for a request's head and body.
const READ_LIMIT: Duration = Duration::from_secs(10);

/// What the server answers to one connection.
pub enum Reply {
    /// A whole answer: the status and content type, then each piece written
    /// after `gap`; the answer ends when the server closes the connection.
    Answer {
        status: u16,
        content_type: &'static str,
        pieces: Vec<String>,
        gap: Duration,
    },
    /// A stream that never ends: status 200, then each piece written after
    /// `gap`, then nothing more. The server waits for the client to go away
    /// (close or reset its connection), at most `limit`, and keeps when it
    /// went ([`Seen::gone_at`]).
    Held {
        pieces: Vec<String>,
        gap: Duration,
        limit: Duration,
    },
}

/// What one request carried.
#[derive(Debug)]
pub struct Seen {
    /// `POST /v1/messages HTTP/1.1`.
    pub request_line: String,
    /// The headers, names as sent.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
    /// For a [`Reply::Held`] answer: when the client went away, if it did
    /// within the limit.
    pub gone_at: Option<Instant>,
}

impl Seen {
    /// The value of the header `name` (any letter case).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// The server, running until it has served every reply.
pub struct FakeProvider {
    port: u16,
    server: std::thread::JoinHandle<Result<Vec<Seen>, String>>,
}

impl FakeProvider {
    /// Start serving `replies`, one connection each, in order.
    ///
    /// # Panics
    /// No port on `127.0.0.1` can be had.
    #[must_use]
    pub fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port on 127.0.0.1");
        let port = listener.local_addr().expect("the port bound").port();
        let server = std::thread::Builder::new()
            .name("fake-provider".to_owned())
            .spawn(move || serve(&listener, replies))
            .expect("the server's thread");
        Self { port, server }
    }

    /// The provider's base address (`http://127.0.0.1:<port>`).
    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Wait until every reply was served; what each request carried.
    ///
    /// # Panics
    /// The server failed (with its reason).
    #[must_use]
    pub fn finish(self) -> Vec<Seen> {
        match self.server.join() {
            Ok(Ok(seen)) => seen,
            Ok(Err(why)) => panic!("the fake provider failed: {why}"),
            Err(_) => panic!("the fake provider's thread panicked"),
        }
    }
}

fn serve(listener: &TcpListener, replies: Vec<Reply>) -> Result<Vec<Seen>, String> {
    let mut seen = Vec::new();
    for (i, reply) in replies.into_iter().enumerate() {
        let stream = accept(listener).map_err(|e| format!("connection {}: {e}", i + 1))?;
        let mut one = read_request(&stream).map_err(|e| format!("request {}: {e}", i + 1))?;
        one.gone_at = answer(stream, reply);
        seen.push(one);
    }
    Ok(seen)
}

/// The next connection, waited for at most [`ACCEPT_LIMIT`].
fn accept(listener: &TcpListener) -> Result<TcpStream, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + ACCEPT_LIMIT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).map_err(|e| e.to_string())?;
                return Ok(stream);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    return Err(format!("no client came in {ACCEPT_LIMIT:?}"));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// A request's head and its body (by `Content-Length`).
fn read_request(stream: &TcpStream) -> Result<Seen, String> {
    stream
        .set_read_timeout(Some(READ_LIMIT))
        .map_err(|e| e.to_string())?;
    let mut r = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut line = String::new();
    r.read_line(&mut line).map_err(|e| e.to_string())?;
    let request_line = line.trim_end().to_owned();
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("the head ended early".to_owned());
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| format!("not a header: {line:?}"))?;
        headers.push((name.trim().to_owned(), value.trim().to_owned()));
    }
    let length = headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
        .map_or(Ok(0), |(_, v)| v.parse::<usize>())
        .map_err(|e| format!("Content-Length: {e}"))?;
    if headers
        .iter()
        .any(|(n, _)| n.eq_ignore_ascii_case("transfer-encoding"))
    {
        return Err("a chunked request body is not read here".to_owned());
    }
    let mut body = vec![0u8; length];
    r.read_exact(&mut body).map_err(|e| e.to_string())?;
    Ok(Seen {
        request_line,
        headers,
        body,
        gone_at: None,
    })
}

/// Write `reply`; for a held stream, when the client went away.
fn answer(mut w: TcpStream, reply: Reply) -> Option<Instant> {
    let (status, content_type, pieces, gap, held) = match reply {
        Reply::Answer {
            status,
            content_type,
            pieces,
            gap,
        } => (status, content_type, pieces, gap, None),
        Reply::Held { pieces, gap, limit } => (200, "text/event-stream", pieces, gap, Some(limit)),
    };
    let reason = match status {
        200 => "OK",
        401 => "Unauthorized",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n"
    );
    if w.write_all(head.as_bytes())
        .and_then(|()| w.flush())
        .is_err()
    {
        return None;
    }
    for piece in pieces {
        std::thread::sleep(gap);
        if w.write_all(piece.as_bytes())
            .and_then(|()| w.flush())
            .is_err()
        {
            return None;
        }
    }
    match held {
        None => {
            close_after_answer(w);
            None
        }
        Some(limit) => wait_until_gone(&mut w, limit),
    }
}

/// End an answer politely: no more writing, then read until the client
/// closes (at most 5 s). Closing a socket at once can reset the connection
/// before the client has read the end of the answer.
fn close_after_answer(mut w: TcpStream) {
    let _ = w.flush();
    let _ = w.shutdown(std::net::Shutdown::Write);
    let _ = w.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 4096];
    while matches!(w.read(&mut buf), Ok(n) if n > 0) {}
}

/// Wait, at most `limit`, until the client closes or resets the
/// connection; when it did.
fn wait_until_gone(w: &mut TcpStream, limit: Duration) -> Option<Instant> {
    let deadline = Instant::now() + limit;
    let mut buf = [0u8; 4096];
    loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        if w.set_read_timeout(Some(left.max(Duration::from_millis(1))))
            .is_err()
        {
            return None;
        }
        match w.read(&mut buf) {
            // The client sent more (it never should after its request):
            // keep waiting.
            Ok(n) if n > 0 => {}
            Ok(_) => return Some(Instant::now()),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return None;
            }
            Err(_) => return Some(Instant::now()),
        }
    }
}

/// The start of an Anthropic stream: `message_start` (with `model`) and
/// the start of a text block.
#[must_use]
pub fn anthropic_start(model: &str) -> String {
    format!(
        "event: message_start\ndata: {}\n\nevent: content_block_start\ndata: {}\n\n",
        serde_json::json!({"type": "message_start", "message": {"model": model, "usage": {"input_tokens": 1000, "output_tokens": 1}}}),
        serde_json::json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
    )
}

/// One piece of the answer's text (`content_block_delta`, `text_delta`).
#[must_use]
pub fn anthropic_text(text: &str) -> String {
    format!(
        "event: content_block_delta\ndata: {}\n\n",
        serde_json::json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}}),
    )
}

/// The end of an Anthropic stream: the text block's stop, the stop reason
/// `end_turn` and `message_stop`.
#[must_use]
pub fn anthropic_end() -> String {
    format!(
        "event: content_block_stop\ndata: {}\n\nevent: message_delta\ndata: {}\n\nevent: message_stop\ndata: {}\n\n",
        serde_json::json!({"type": "content_block_stop", "index": 0}),
        serde_json::json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 40}}),
        serde_json::json!({"type": "message_stop"}),
    )
}

/// A whole Anthropic stream whose text arrives in `pieces`, one write per
/// piece: the start with the first piece, each further piece alone, the
/// end alone.
#[must_use]
pub fn anthropic_stream(model: &str, pieces: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, piece) in pieces.iter().enumerate() {
        if i == 0 {
            out.push(anthropic_start(model) + &anthropic_text(piece));
        } else {
            out.push(anthropic_text(piece));
        }
    }
    out.push(anthropic_end());
    out
}

/// An Anthropic error body (`{"type":"error","error":{...}}`).
#[must_use]
pub fn anthropic_error(kind: &str, message: &str) -> String {
    serde_json::json!({"type": "error", "error": {"type": kind, "message": message}}).to_string()
}
