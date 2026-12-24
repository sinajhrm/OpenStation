//! The WebSocket that carries a subscription's events, from the client's
//! side (RFC 6455).
//!
//! "The client must send the http-session and the ABBCX cookie as headers,
//! while creating the Websocket connection ... the Websocket subprotocol
//! should be configured as robapi2_subscription" (Application manual -
//! Robot Web Services, 3HAC050973-001 rev M, index, "Subscriptions"). The
//! connection is a socket of its own, opened through this crate's one
//! place for sockets, to the address the session was made with.
//!
//! What is checked, because everything that arrives is network input:
//!
//! - the answer to the handshake must be `101` with the
//!   `Sec-WebSocket-Accept` that belongs to this request's key (RFC 6455
//!   section 4.1);
//! - "A server MUST NOT mask any frames that it sends to the client" (RFC
//!   6455 section 5.1): a masked frame ends the stream;
//! - a message, whole or put together from fragments, is at most
//!   [`MAX_MESSAGE`] bytes, and a control frame at most 125 (section 5.5).
//!
//! What goes out is masked, as "a client MUST mask all frames that it sends
//! to the server" (section 5.1).

use std::fmt;
use std::io::{BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::Duration;

use crate::digest::random_bytes;
use crate::error::{Doing, RwsError};
use crate::hash::{base64_encode, sha1};
use crate::http::{self, Broken, Limits};
use crate::net::{self, Gate};

/// The largest message read, whole or reassembled: 1 MiB. An event
/// document is a few hundred bytes.
pub(crate) const MAX_MESSAGE: usize = 1024 * 1024;

/// The largest payload of a control frame (RFC 6455 section 5.5).
const MAX_CONTROL: usize = 125;

/// The text every handshake key is joined with (RFC 6455 section 1.3).
const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

const CONTINUATION: u8 = 0x0;
const TEXT: u8 = 0x1;
const BINARY: u8 = 0x2;
const CLOSE: u8 = 0x8;
const PING: u8 = 0x9;
const PONG: u8 = 0xA;

/// Status 1000, "normal closure" (RFC 6455 section 7.4.1).
const NORMAL: u16 = 1000;

/// Why an open event stream is of no more use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WsError {
    /// The connection ended without a closing frame.
    Ended,
    /// Reading or writing failed; the text is a short phrase.
    Io(String),
    /// The bytes are not WebSocket frames a server may send; the text
    /// says what was wrong.
    Protocol(String),
}

impl fmt::Display for WsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ended => f.write_str("the connection ended without a goodbye"),
            Self::Io(what) => write!(f, "the connection broke ({what})"),
            Self::Protocol(what) => write!(f, "it sent something that is not a WebSocket: {what}"),
        }
    }
}

fn protocol(what: &str) -> WsError {
    WsError::Protocol(what.to_string())
}

/// What arrived on the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Incoming {
    /// A whole message: one event document.
    Message(Vec<u8>),
    /// "Are you there?", to be answered with a pong of the same payload.
    Ping(Vec<u8>),
    /// The answer to a ping.
    Pong(Vec<u8>),
    /// The server is closing the stream, with its status code if it gave
    /// one.
    Close(Option<u16>),
}

/// One frame as it arrived.
struct Frame {
    fin: bool,
    opcode: u8,
    payload: Vec<u8>,
}

/// The first frame in `buffer` and the bytes it took; `None` while it is
/// not all there. `held` is the size of the message being put together,
/// so that a frame which would take it over [`MAX_MESSAGE`] is refused
/// from its header alone.
fn parse(buffer: &[u8], held: usize) -> Result<Option<(Frame, usize)>, WsError> {
    let [first, second, rest @ ..] = buffer else {
        return Ok(None);
    };
    if first & 0x70 != 0 {
        return Err(protocol(
            "a frame has a reserved bit set, and no extension was agreed.",
        ));
    }
    if second & 0x80 != 0 {
        return Err(protocol(
            "a frame from the server is masked, which a server must not do.",
        ));
    }
    let (fin, opcode) = (first & 0x80 != 0, first & 0x0f);
    let is_control = opcode & 0x08 != 0;
    let (length, rest) = match second & 0x7f {
        126 => {
            let Some((bytes, rest)) = rest.split_first_chunk::<2>() else {
                return Ok(None);
            };
            (u64::from(u16::from_be_bytes(*bytes)), rest)
        }
        127 => {
            let Some((bytes, rest)) = rest.split_first_chunk::<8>() else {
                return Ok(None);
            };
            (u64::from_be_bytes(*bytes), rest)
        }
        short => (u64::from(short), rest),
    };
    let limit = if is_control {
        MAX_CONTROL
    } else {
        MAX_MESSAGE.saturating_sub(held)
    };
    let Some(length) = usize::try_from(length).ok().filter(|l| *l <= limit) else {
        return Err(protocol(if is_control {
            "a control frame is longer than 125 bytes."
        } else {
            "a message is larger than the 1 MiB OpenStation reads."
        }));
    };
    if is_control && !fin {
        return Err(protocol("a control frame is split into fragments."));
    }
    let Some(payload) = rest.get(..length) else {
        return Ok(None);
    };
    let used = buffer.len() - rest.len() + length;
    Ok(Some((
        Frame {
            fin,
            opcode,
            payload: payload.to_vec(),
        },
        used,
    )))
}

/// Turns the bytes of the stream into messages and control frames,
/// putting a fragmented message together (RFC 6455 section 5.4).
#[derive(Default)]
pub(crate) struct Decoder {
    unread: Vec<u8>,
    /// The fragments so far of a message that is not finished.
    message: Option<Vec<u8>>,
}

impl Decoder {
    /// Takes in bytes as they arrived.
    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        self.unread.extend_from_slice(bytes);
    }

    /// The next whole message or control frame; `None` while more bytes
    /// are needed.
    // The manual does not say whether an event is a text or a binary
    // message, so both are read as the bytes of an event document.
    pub(crate) fn next(&mut self) -> Result<Option<Incoming>, WsError> {
        loop {
            let held = self.message.as_ref().map_or(0, Vec::len);
            let Some((frame, used)) = parse(&self.unread, held)? else {
                return Ok(None);
            };
            self.unread.drain(..used);
            match frame.opcode {
                CONTINUATION => {
                    let Some(message) = &mut self.message else {
                        return Err(protocol(
                            "a continuation frame arrived with no message to continue.",
                        ));
                    };
                    message.extend_from_slice(&frame.payload);
                    if frame.fin {
                        return Ok(self.message.take().map(Incoming::Message));
                    }
                }
                TEXT | BINARY => {
                    if self.message.is_some() {
                        return Err(protocol(
                            "a new message began before the one before it was finished.",
                        ));
                    }
                    if frame.fin {
                        return Ok(Some(Incoming::Message(frame.payload)));
                    }
                    self.message = Some(frame.payload);
                }
                CLOSE => {
                    let status = frame
                        .payload
                        .first_chunk::<2>()
                        .map(|bytes| u16::from_be_bytes(*bytes));
                    return Ok(Some(Incoming::Close(status)));
                }
                PING => return Ok(Some(Incoming::Ping(frame.payload))),
                PONG => return Ok(Some(Incoming::Pong(frame.payload))),
                _ => return Err(protocol("a frame has an opcode RFC 6455 does not define.")),
            }
        }
    }
}

/// One whole frame from the client: the FIN bit, the opcode, the mask bit
/// with the length in its shortest form, the mask, then the payload with
/// the mask applied (RFC 6455 section 5.2 and 5.3).
pub(crate) fn client_frame(opcode: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | (opcode & 0x0f));
    match (u8::try_from(payload.len()), u16::try_from(payload.len())) {
        (Ok(short), _) if short < 126 => out.push(0x80 | short),
        (_, Ok(medium)) => {
            out.push(0x80 | 126);
            out.extend_from_slice(&medium.to_be_bytes());
        }
        _ => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(&mask);
    out.extend(
        payload
            .iter()
            .zip(mask.iter().cycle())
            .map(|(byte, key)| byte ^ key),
    );
    out
}

/// The `Sec-WebSocket-Accept` a server must answer `key` with: the key
/// joined with the RFC's fixed text, hashed with SHA-1, in base64 (RFC
/// 6455 section 1.3).
pub(crate) fn accept_for(key: &str) -> String {
    base64_encode(&sha1(format!("{key}{GUID}").as_bytes()))
}

/// The opening request (RFC 6455 section 4.1) with the subscription's
/// subprotocol and the session's cookies.
fn handshake(target: &WsTarget<'_>, key: &str) -> String {
    let mut request = format!(
        "GET {} HTTP/1.1\r\nHost: {}:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: {}\r\n",
        target.path, target.host, target.port, target.protocol
    );
    if let Some(cookies) = target.cookies {
        request.push_str(&format!("Cookie: {cookies}\r\n"));
    }
    request.push_str("\r\n");
    request
}

/// Where a subscription's WebSocket is and what its handshake carries.
pub(crate) struct WsTarget<'a> {
    /// The controller's host, as the session was made with it.
    pub host: &'a str,
    /// The controller's port.
    pub port: u16,
    /// The path of the subscription's `Location`.
    pub path: &'a str,
    /// The subprotocol ([`crate::Dialect::ws_protocol`]).
    pub protocol: &'a str,
    /// The session's cookies as a `Cookie` header value.
    pub cookies: Option<&'a str>,
    /// The check asked before the socket is opened.
    pub gate: Option<&'a Gate>,
}

/// An open event stream.
pub(crate) struct WsClient {
    stream: TcpStream,
    decoder: Decoder,
}

impl WsClient {
    /// Connects and shakes hands, each step within `timeout`.
    ///
    /// # Errors
    ///
    /// The failure to connect; a refusal when the answer is not `101`;
    /// [`RwsError::Protocol`] when the answer is not the one to this
    /// request (a wrong `Sec-WebSocket-Accept`, another subprotocol).
    pub(crate) fn open(target: &WsTarget<'_>, timeout: Duration) -> Result<Self, RwsError> {
        let stream = net::connect(target.host, target.port, timeout, target.gate)?;
        let key = base64_encode(&random_bytes());
        Self::upgrade(stream, target, &key, timeout)
    }

    fn upgrade(
        stream: TcpStream,
        target: &WsTarget<'_>,
        key: &str,
        timeout: Duration,
    ) -> Result<Self, RwsError> {
        let addr = format!("{}:{}", target.host, target.port);
        let failed = |error: &std::io::Error| {
            if net::is_timeout(error) {
                RwsError::Timeout {
                    addr: addr.clone(),
                    doing: "opening the event stream",
                    after: timeout,
                }
            } else {
                RwsError::Refused {
                    addr: addr.clone(),
                    detail: format!(
                        "the event stream could not be opened ({})",
                        net::io_reason(error)
                    ),
                }
            }
        };
        let timeout = timeout.max(Duration::from_millis(1));
        stream
            .set_write_timeout(Some(timeout))
            .and_then(|()| stream.set_read_timeout(Some(timeout)))
            .and_then(|()| (&stream).write_all(handshake(target, key).as_bytes()))
            .map_err(|e| failed(&e))?;

        let mut reader = BufReader::new(&stream);
        let head =
            http::read_head(&mut reader, &Limits::default()).map_err(|broken| match broken {
                Broken::Closed => RwsError::Refused {
                    addr: addr.clone(),
                    detail: "the connection closed before the event stream was open".to_string(),
                },
                Broken::Io(e) => failed(&e),
                Broken::Protocol(what) => RwsError::Protocol(what),
            })?;
        // What the server sent right behind its answer is the first frames.
        let early = reader.buffer().to_vec();
        drop(reader);

        let status = head
            .start
            .split(' ')
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(|| {
                RwsError::Protocol(
                    "the answer to the request for the event stream is not HTTP.".to_string(),
                )
            })?;
        if status != 101 {
            return Err(RwsError::controller(
                status,
                target.path,
                Doing::Request("to open its event stream".to_string()),
                None,
            ));
        }
        let header = |name: &str| {
            head.headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.trim())
        };
        if header("Sec-WebSocket-Accept") != Some(accept_for(key).as_str()) {
            return Err(RwsError::Protocol(
                "the answer that opens the event stream does not carry the Sec-WebSocket-Accept \
                 of this request, so it is not an answer to it."
                    .to_string(),
            ));
        }
        let upgraded = header("Upgrade").is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
        let other_protocol = header("Sec-WebSocket-Protocol")
            .is_some_and(|sent| !sent.eq_ignore_ascii_case(target.protocol));
        if !upgraded || other_protocol {
            return Err(RwsError::Protocol(format!(
                "the answer that opens the event stream is not a WebSocket of the subprotocol {}.",
                target.protocol
            )));
        }
        let mut decoder = Decoder::default();
        decoder.feed(&early);
        Ok(Self { stream, decoder })
    }

    /// The next message or control frame, waiting at most `wait` for
    /// bytes; `None` when nothing whole arrived in that time.
    pub(crate) fn read(&mut self, wait: Duration) -> Result<Option<Incoming>, WsError> {
        if let Some(found) = self.decoder.next()? {
            return Ok(Some(found));
        }
        let wait = wait.max(Duration::from_millis(1));
        self.stream
            .set_read_timeout(Some(wait))
            .map_err(|e| WsError::Io(net::io_reason(&e)))?;
        let mut piece = [0u8; 4096];
        match self.stream.read(&mut piece) {
            Ok(0) => Err(WsError::Ended),
            Ok(count) => {
                self.decoder.feed(&piece[..count]);
                self.decoder.next()
            }
            Err(e) if net::is_timeout(&e) || e.kind() == std::io::ErrorKind::Interrupted => {
                Ok(None)
            }
            Err(e) => Err(WsError::Io(net::io_reason(&e))),
        }
    }

    fn send(&mut self, opcode: u8, payload: &[u8]) -> Result<(), WsError> {
        let [a, b, c, d, ..] = random_bytes();
        self.stream
            .write_all(&client_frame(opcode, payload, [a, b, c, d]))
            .map_err(|e| WsError::Io(net::io_reason(&e)))
    }

    /// Asks the server whether it is there.
    pub(crate) fn ping(&mut self, payload: &[u8]) -> Result<(), WsError> {
        self.send(PING, payload)
    }

    /// Answers the server's ping, with its payload.
    pub(crate) fn pong(&mut self, payload: &[u8]) -> Result<(), WsError> {
        self.send(PONG, payload)
    }

    /// Says goodbye (status 1000) and closes the connection. Nothing is
    /// reported: the stream is of no more use either way.
    pub(crate) fn close(mut self) {
        let _ = self.send(CLOSE, &NORMAL.to_be_bytes());
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::client::{Config, Priority, Rws};
    use crate::digest::Secret;
    use crate::http::TcpTransport;
    use crate::mock::{MockController, MockOptions};
    use std::thread;

    const WAIT: Duration = Duration::from_secs(10);
    const PROTOCOL: &str = "robapi2_subscription";

    /// A frame as a server sends it: not masked.
    fn server_frame(first: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![first];
        if payload.len() < 126 {
            out.push(payload.len() as u8);
        } else {
            out.push(126);
            out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        out.extend_from_slice(payload);
        out
    }

    fn protocol_text(result: Result<Option<Incoming>, WsError>) -> String {
        match result {
            Err(WsError::Protocol(text)) => text,
            other => panic!("not a protocol error: {other:?}"),
        }
    }

    /// The head of a request up to its empty line, read from `stream`.
    fn read_request(stream: &mut TcpStream) -> String {
        let mut seen = Vec::new();
        while !seen.ends_with(b"\r\n\r\n") {
            let mut byte = [0u8; 1];
            assert_eq!(
                stream.read(&mut byte).unwrap(),
                1,
                "the request ended early"
            );
            seen.push(byte[0]);
        }
        String::from_utf8(seen).unwrap()
    }

    fn header_of<'a>(request: &'a str, name: &str) -> Option<&'a str> {
        request
            .lines()
            .filter_map(|line| line.split_once(": "))
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    }

    /// A server for one connection: it reads the handshake, answers with
    /// what `answer` makes of the request, then writes `frames` and hands
    /// the connection and the request back.
    fn scripted(
        answer: impl FnOnce(&str) -> String + Send + 'static,
        frames: Vec<u8>,
    ) -> (u16, thread::JoinHandle<(TcpStream, String)>) {
        let listener = net::listen_loopback(0, None).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(WAIT)).unwrap();
            let request = read_request(&mut stream);
            stream.write_all(answer(&request).as_bytes()).unwrap();
            stream.write_all(&frames).unwrap();
            (stream, request)
        });
        (port, server)
    }

    fn switching(accept: &str) -> String {
        format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\nSec-WebSocket-Protocol: {PROTOCOL}\r\n\r\n"
        )
    }

    fn right_answer(request: &str) -> String {
        switching(&accept_for(
            header_of(request, "Sec-WebSocket-Key").unwrap(),
        ))
    }

    fn target(port: u16) -> WsTarget<'static> {
        WsTarget {
            host: "127.0.0.1",
            port,
            path: "/poll/7",
            protocol: PROTOCOL,
            cookies: Some("-http-session-=abc; ABBCX=7"),
            gate: None,
        }
    }

    /// The handshake carries what the manual and RFC 6455 ask for, and the
    /// answer is taken only with the `Sec-WebSocket-Accept` of this
    /// request's key: the RFC's own sample key and accept value, a right
    /// answer, a wrong one, and a refusal.
    #[test]
    fn ws_handshake_checks_accept() {
        // RFC 6455 section 1.3.
        assert_eq!(
            accept_for("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );

        let (port, server) = scripted(right_answer, server_frame(0x81, b"<li/>"));
        let mut ws = WsClient::open(&target(port), WAIT).unwrap();
        let (_stream, request) = server.join().unwrap();
        assert!(request.starts_with("GET /poll/7 HTTP/1.1\r\n"), "{request}");
        assert_eq!(
            header_of(&request, "Host"),
            Some(&*format!("127.0.0.1:{port}"))
        );
        assert_eq!(header_of(&request, "Upgrade"), Some("websocket"));
        assert_eq!(header_of(&request, "Connection"), Some("Upgrade"));
        assert_eq!(header_of(&request, "Sec-WebSocket-Version"), Some("13"));
        assert_eq!(
            header_of(&request, "Sec-WebSocket-Protocol"),
            Some(PROTOCOL)
        );
        assert_eq!(
            header_of(&request, "Cookie"),
            Some("-http-session-=abc; ABBCX=7")
        );
        // The key is 16 bytes in base64, and new for each connection.
        let key = header_of(&request, "Sec-WebSocket-Key")
            .unwrap()
            .to_string();
        assert_eq!(crate::hash::base64_decode(&key).map(|b| b.len()), Some(16));
        // A frame sent right behind the answer is not lost.
        assert_eq!(
            ws.read(WAIT).unwrap(),
            Some(Incoming::Message(b"<li/>".to_vec()))
        );

        // The accept value of another key: not an answer to this request.
        let (port, server) = scripted(|_| switching("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="), Vec::new());
        let error = WsClient::open(&target(port), WAIT).err().unwrap();
        let (_stream, second) = server.join().unwrap();
        assert_ne!(header_of(&second, "Sec-WebSocket-Key"), Some(key.as_str()));
        assert_eq!(
            error.to_string(),
            "Unexpected answer from the controller: the answer that opens the event stream does \
             not carry the Sec-WebSocket-Accept of this request, so it is not an answer to it."
        );

        // Another subprotocol than the one asked for.
        let (port, server) = scripted(
            |request| right_answer(request).replace(PROTOCOL, "chat"),
            Vec::new(),
        );
        let error = WsClient::open(&target(port), WAIT).err().unwrap();
        drop(server.join().unwrap());
        assert_eq!(
            error.to_string(),
            "Unexpected answer from the controller: the answer that opens the event stream is \
             not a WebSocket of the subprotocol robapi2_subscription."
        );

        // No upgrade at all: the controller's refusal, with its status.
        let (port, server) = scripted(
            |_| "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n".to_string(),
            Vec::new(),
        );
        let error = WsClient::open(&target(port), WAIT).err().unwrap();
        drop(server.join().unwrap());
        assert_eq!(
            error.to_string(),
            "The controller refused to open its event stream (HTTP 503)."
        );
    }

    /// "A server MUST NOT mask any frames that it sends to the client": a
    /// masked frame is refused, as are the other things a server may not
    /// send.
    #[test]
    fn ws_refuses_masked_server_frame() {
        // RFC 6455 section 5.7, "A single-frame masked text message".
        let masked = [
            0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58,
        ];
        let mut decoder = Decoder::default();
        decoder.feed(&masked);
        assert_eq!(
            protocol_text(decoder.next()),
            "a frame from the server is masked, which a server must not do."
        );
        // The same message unmasked is read (section 5.7, "A single-frame
        // unmasked text message").
        let mut decoder = Decoder::default();
        decoder.feed(&[0x81, 0x05, 0x48, 0x65, 0x6c, 0x6c, 0x6f]);
        assert_eq!(
            decoder.next(),
            Ok(Some(Incoming::Message(b"Hello".to_vec())))
        );

        let refused = |bytes: &[u8]| {
            let mut decoder = Decoder::default();
            decoder.feed(bytes);
            protocol_text(decoder.next())
        };
        assert_eq!(
            refused(&server_frame(0xc1, b"x")),
            "a frame has a reserved bit set, and no extension was agreed."
        );
        assert_eq!(
            refused(&server_frame(0x83, b"x")),
            "a frame has an opcode RFC 6455 does not define."
        );
        assert_eq!(
            refused(&server_frame(0x09, b"x")),
            "a control frame is split into fragments."
        );
        assert_eq!(
            refused(&server_frame(0x89, &[b'x'; 126])),
            "a control frame is longer than 125 bytes."
        );
        // A message of 1 MiB + 1, refused from its header alone.
        let mut huge = vec![0x81, 127];
        huge.extend_from_slice(&(MAX_MESSAGE as u64 + 1).to_be_bytes());
        assert_eq!(
            refused(&huge),
            "a message is larger than the 1 MiB OpenStation reads."
        );
        // Over a real connection the stream ends with that reason.
        let (port, server) = scripted(right_answer, masked.to_vec());
        let mut ws = WsClient::open(&target(port), WAIT).unwrap();
        assert_eq!(
            ws.read(WAIT).unwrap_err().to_string(),
            "it sent something that is not a WebSocket: a frame from the server is masked, \
             which a server must not do."
        );
        drop(server.join().unwrap());
    }

    /// A message in fragments is put together, a control frame between
    /// the fragments is delivered at once, and the bytes may arrive in any
    /// pieces (RFC 6455 section 5.4 and its section 5.7 example "Hel" +
    /// "lo").
    #[test]
    fn ws_fragmented_text() {
        let mut wire = server_frame(0x01, b"Hel");
        wire.extend(server_frame(0x89, b"mid"));
        wire.extend(server_frame(0x80, b"lo"));
        wire.extend(server_frame(0x81, b"next"));
        let expected = [
            Incoming::Ping(b"mid".to_vec()),
            Incoming::Message(b"Hello".to_vec()),
            Incoming::Message(b"next".to_vec()),
        ];

        let mut decoder = Decoder::default();
        decoder.feed(&wire);
        let mut all = Vec::new();
        while let Some(found) = decoder.next().unwrap() {
            all.push(found);
        }
        assert_eq!(all, expected);

        // Byte by byte: the same, and never a shorter message.
        let mut decoder = Decoder::default();
        let mut all = Vec::new();
        for byte in &wire {
            decoder.feed(&[*byte]);
            while let Some(found) = decoder.next().unwrap() {
                all.push(found);
            }
        }
        assert_eq!(all, expected);

        // A continuation of nothing, and a new message inside another.
        let mut decoder = Decoder::default();
        decoder.feed(&server_frame(0x80, b"lo"));
        assert_eq!(
            protocol_text(decoder.next()),
            "a continuation frame arrived with no message to continue."
        );
        let mut decoder = Decoder::default();
        decoder.feed(&server_frame(0x01, b"Hel"));
        decoder.feed(&server_frame(0x81, b"again"));
        assert_eq!(
            protocol_text(decoder.next()),
            "a new message began before the one before it was finished."
        );

        // Fragments that add up to more than the limit are refused when
        // the frame that passes it announces itself.
        let mut decoder = Decoder::default();
        let half = vec![b'a'; MAX_MESSAGE / 2 + 1];
        let mut first = vec![0x01, 127];
        first.extend_from_slice(&(half.len() as u64).to_be_bytes());
        first.extend_from_slice(&half);
        decoder.feed(&first);
        assert_eq!(decoder.next(), Ok(None));
        let mut second = vec![0x80, 127];
        second.extend_from_slice(&(half.len() as u64).to_be_bytes());
        decoder.feed(&second);
        assert_eq!(
            protocol_text(decoder.next()),
            "a message is larger than the 1 MiB OpenStation reads."
        );

        // A close frame carries its status.
        let mut decoder = Decoder::default();
        decoder.feed(&server_frame(0x88, &1000u16.to_be_bytes()));
        assert_eq!(decoder.next(), Ok(Some(Incoming::Close(Some(1000)))));
    }

    /// Both directions of the keep-alive: the client's frames are masked
    /// and carry their payload (RFC 6455 section 5.7's masked example),
    /// a server's ping is answered with a pong of the same payload, and
    /// the mock controller answers the client's ping.
    #[test]
    fn ws_ping_pong() {
        assert_eq!(
            client_frame(TEXT, b"Hello", [0x37, 0xfa, 0x21, 0x3d]),
            [
                0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58
            ]
        );
        let long = client_frame(PING, &[7u8; 200], [1, 2, 3, 4]);
        assert_eq!(long[..4], [0x89, 0x80 | 126, 0, 200]);
        assert_eq!(long.len(), 4 + 4 + 200);

        // A server's ping, answered.
        let (port, server) = scripted(right_answer, server_frame(0x89, b"are you there"));
        let mut ws = WsClient::open(&target(port), WAIT).unwrap();
        let Some(Incoming::Ping(payload)) = ws.read(WAIT).unwrap() else {
            panic!("no ping arrived");
        };
        ws.pong(&payload).unwrap();
        let (mut stream, _) = server.join().unwrap();
        let mut answer = [0u8; 2 + 4 + 13];
        stream.read_exact(&mut answer).unwrap();
        assert_eq!(answer[0], 0x80 | PONG);
        assert_eq!(answer[1], 0x80 | 13, "a client's frame is masked");
        let unmasked: Vec<u8> = answer[6..]
            .iter()
            .zip(answer[2..6].iter().cycle())
            .map(|(byte, key)| byte ^ key)
            .collect();
        assert_eq!(unmasked, b"are you there");
        // The goodbye is a masked close frame with status 1000.
        ws.close();
        let mut goodbye = [0u8; 2 + 4 + 2];
        stream.read_exact(&mut goodbye).unwrap();
        assert_eq!(goodbye[..2], [0x80 | CLOSE, 0x80 | 2]);
        assert_eq!(
            [goodbye[6] ^ goodbye[2], goodbye[7] ^ goodbye[3]],
            1000u16.to_be_bytes()
        );

        // The client's ping, answered by the mock controller on the
        // WebSocket of a real subscription.
        let mock = MockController::start(MockOptions::default()).unwrap();
        let config = Config::new(
            format!("127.0.0.1:{}", mock.port()),
            "Default User",
            Secret::new("robotics"),
        );
        let transport = TcpTransport::new("127.0.0.1", mock.port());
        let (mut rws, _) = Rws::connect(config, Box::new(transport)).unwrap();
        let subscription = rws
            .subscribe(&[("/rw/panel/speedratio".to_string(), Priority::Medium)])
            .unwrap();
        let cookies = rws.session().cookies().header().unwrap();
        let mut ws = WsClient::open(
            &WsTarget {
                host: "127.0.0.1",
                port: mock.port(),
                path: &subscription.ws_path,
                protocol: rws.dialect().ws_protocol(),
                cookies: Some(&cookies),
                gate: None,
            },
            WAIT,
        )
        .unwrap();
        ws.ping(b"openstation").unwrap();
        assert_eq!(
            ws.read(WAIT).unwrap(),
            Some(Incoming::Pong(b"openstation".to_vec()))
        );
        // Without the session's cookies the mock does not open the stream.
        let refused = WsClient::open(
            &WsTarget {
                host: "127.0.0.1",
                port: mock.port(),
                path: &subscription.ws_path,
                protocol: rws.dialect().ws_protocol(),
                cookies: None,
                gate: None,
            },
            WAIT,
        );
        assert!(
            matches!(refused, Err(RwsError::Controller { status: 401, .. })),
            "{:?}",
            refused.err()
        );
        ws.close();
        rws.logout().unwrap();
    }
}
