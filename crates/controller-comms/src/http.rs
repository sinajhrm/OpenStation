//! HTTP/1.1 for the Robot Web Services client: a request, its answer, and
//! a connection that is kept between requests.
//!
//! [`TcpTransport`] speaks plain HTTP over a TCP socket of the standard
//! library. HTTPS is not written here: the application supplies its own
//! [`Transport`] for an `https://` controller, so this crate stays free of
//! TLS and of any foreign code.
//!
//! What a controller sends is network input. The head, the number of
//! header lines and the body each have a limit ([`Limits`]), every wait has
//! an end, and bytes that are not HTTP are an error with a sentence that
//! says what was wrong, never a crash.

use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use crate::cookies::{is_token, is_token_byte};
use crate::error::{NotAllowed, RwsError, tidy};
use crate::net::{self, Gate, io_reason, is_timeout};

/// What stands in for a secret wherever a request or an answer is shown.
pub(crate) const MASK: &str = "••••";

/// Whether a header's value is a secret: credentials and session cookies.
fn is_secret_header(name: &str) -> bool {
    [
        "authorization",
        "proxy-authorization",
        "cookie",
        "set-cookie",
    ]
    .iter()
    .any(|secret| name.eq_ignore_ascii_case(secret))
}

/// Header names for a log line, with `: ••••` after each secret one.
fn shown_headers(headers: &[(String, String)]) -> String {
    let names: Vec<String> = headers
        .iter()
        .map(|(name, _)| {
            let name = tidy(name, 60).unwrap_or_default();
            if is_secret_header(&name) {
                format!("{name}: {MASK}")
            } else {
                name
            }
        })
        .collect();
    names.join(", ")
}

/// One HTTP request.
///
/// The transport writes `Host`, `Content-Length` and `Connection` itself;
/// a copy of those among `headers` (or a `Transfer-Encoding`) is left out.
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    /// The method: `GET`, `POST`, `PUT`, `DELETE`.
    pub method: &'static str,
    /// The path with its query, already encoded
    /// (`/rw/rapid/execution?action=start`). Digest sign-in signs exactly
    /// this text.
    pub target: String,
    /// Header names and values, in the order they are sent.
    pub headers: Vec<(String, String)>,
    /// The body; empty for none.
    pub body: Vec<u8>,
}

impl Request {
    /// A request without headers or body.
    #[must_use]
    pub fn new(method: &'static str, target: impl Into<String>) -> Self {
        Self {
            method,
            target: target.into(),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// The same request with one more header.
    #[must_use]
    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// The same request with `body`.
    #[must_use]
    pub fn with_body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    /// The request as one line for a log: the method, the target and the
    /// header names. No header value is shown, and the names of
    /// `Authorization` and `Cookie` are followed by `••••` to show that
    /// something was sent. The body is never shown.
    #[must_use]
    pub fn redacted(&self) -> String {
        let target = tidy(&self.target, 400).unwrap_or_default();
        if self.headers.is_empty() {
            format!("{} {target}", self.method)
        } else {
            format!(
                "{} {target} ({})",
                self.method,
                shown_headers(&self.headers)
            )
        }
    }
}

/// `Debug` is the redacted line, so a `{:?}` in a log cannot leak a
/// password or a session cookie.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Request {{ {} }}", self.redacted())
    }
}

/// One HTTP answer, with its whole body.
#[derive(Clone, PartialEq, Eq)]
pub struct Response {
    /// The status code, 200 to 599.
    pub status: u16,
    /// Header names and values as received. A name may come more than
    /// once.
    pub headers: Vec<(String, String)>,
    /// The body; empty for none.
    pub body: Vec<u8>,
}

impl Response {
    /// The first header called `name`; the case of the name does not
    /// matter.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Every header called `name`, in order. A controller may send several
    /// `WWW-Authenticate` or `Set-Cookie` lines.
    pub fn headers_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.headers
            .iter()
            .filter(move |(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// Every `Set-Cookie` value, for the cookie jar.
    pub fn set_cookies(&self) -> impl Iterator<Item = &str> {
        self.headers_named("Set-Cookie")
    }
}

/// `Debug` shows the status, the header names and the size of the body:
/// `Set-Cookie` values are session keys.
impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Response {{ {} ({}), {} bytes }}",
            self.status,
            shown_headers(&self.headers),
            self.body.len()
        )
    }
}

/// The part of an exchange that ran out of time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Making the connection.
    Connect,
    /// Writing the request.
    Send,
    /// Waiting for the answer's status line and headers.
    Head,
    /// Reading the answer's body.
    Body,
}

/// Why a transport could not bring an answer back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    /// Nothing accepted the connection; the text is the reason as a short
    /// phrase.
    Refused(String),
    /// A phase took longer than the time given to it.
    Timeout {
        /// Which phase.
        phase: Phase,
        /// The time it was given.
        after: Duration,
    },
    /// The connection failed after it was made; the text is a short
    /// phrase.
    Io(String),
    /// The secure connection could not be set up; the text says why.
    Tls(String),
    /// The user cancelled.
    Cancelled,
    /// The answer was not HTTP as RFC 9112 writes it, or went over a
    /// limit; the text is a whole sentence.
    Protocol(String),
    /// The host name has only IPv6 addresses.
    Ipv6Only {
        /// The host name that was looked up.
        host: String,
    },
    /// OpenStation's network guard refused the connection; the text is the
    /// guard's sentence.
    Denied(String),
    /// The request was held back before anything was sent; the text is a
    /// whole sentence that starts "Not sent:".
    NotSent(String),
}

impl TransportError {
    /// The error of [`net::connect`] or [`net::reconnect`] as a transport
    /// error.
    fn from_connect(error: RwsError) -> Self {
        match error {
            RwsError::Refused { detail, .. } => Self::Refused(detail),
            RwsError::Timeout { after, .. } => Self::Timeout {
                phase: Phase::Connect,
                after,
            },
            RwsError::Ipv6Only { host } => Self::Ipv6Only { host },
            RwsError::Denied { why } => Self::Denied(why),
            other => Self::Io(other.to_string()),
        }
    }

    /// The error as the message for the user. `addr` is the controller's
    /// address as `host:port`; `doing` finishes "did not answer within ...
    /// while ...": `starting the program`, `reading the state`.
    #[must_use]
    pub fn into_rws(self, addr: &str, doing: &'static str) -> RwsError {
        let addr = addr.to_string();
        match self {
            // A connection that broke half way is, for the person at the
            // screen, the same as nothing answering: the same things are
            // to be checked.
            Self::Refused(detail) | Self::Io(detail) => RwsError::Refused { addr, detail },
            Self::Timeout { phase, after } => RwsError::Timeout {
                addr,
                doing: if phase == Phase::Connect {
                    "connecting"
                } else {
                    doing
                },
                after,
            },
            Self::Tls(why) => RwsError::Tls(why),
            Self::Cancelled => RwsError::Cancelled,
            Self::Protocol(what) => RwsError::Protocol(what),
            Self::Ipv6Only { host } => RwsError::Ipv6Only { host },
            Self::Denied(why) => RwsError::Denied { why },
            Self::NotSent(why) => RwsError::NotAllowed {
                reason: NotAllowed::NotSent(why),
            },
        }
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(detail) => write!(f, "nothing answers: {detail}"),
            Self::Timeout { phase, after } => {
                let phase = match phase {
                    Phase::Connect => "connecting",
                    Phase::Send => "sending the request",
                    Phase::Head => "waiting for the answer",
                    Phase::Body => "reading the answer",
                };
                write!(f, "no answer within {after:?} while {phase}")
            }
            Self::Io(detail) => write!(f, "the connection failed: {detail}"),
            Self::Tls(why) => write!(f, "the secure connection failed: {why}"),
            Self::Cancelled => f.write_str("cancelled"),
            Self::Protocol(what) => write!(f, "unexpected answer: {what}"),
            Self::Ipv6Only { host } => write!(f, "{host} has only IPv6 addresses"),
            Self::Denied(why) | Self::NotSent(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for TransportError {}

/// What carries a request to a controller and brings the answer back.
///
/// [`TcpTransport`] is the one for plain HTTP. The application supplies
/// another for HTTPS.
pub trait Transport: Send {
    /// One request on a kept connection. `timeout` is given to each phase
    /// ([`Phase`]) on its own: to connect, to each write of the request,
    /// to the head of the answer, and to its body. A kept connection that
    /// turns out to be dead before any byte of the answer arrived is
    /// replaced once.
    ///
    /// # Errors
    ///
    /// [`TransportError`], when no complete answer came back. An answer
    /// with a status outside 2xx is not an error here.
    fn send(&mut self, req: &Request, timeout: Duration) -> Result<Response, TransportError>;

    /// `http` or `https`. A password is sent in the clear (Basic sign-in)
    /// only over `https`.
    fn scheme(&self) -> &'static str;

    /// SHA-256 of the server's certificate (DER) when the transport is
    /// TLS, for pinning; `None` otherwise.
    fn peer_cert_sha256(&self) -> Option<[u8; 32]> {
        None
    }
}

/// How much of an answer is read before it is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The status line and the header lines together, in bytes.
    pub head_bytes: usize,
    /// The number of header lines.
    pub headers: usize,
    /// The body, in bytes.
    pub body_bytes: usize,
}

impl Default for Limits {
    /// 64 KiB of head, 100 header lines, 32 MiB of body.
    fn default() -> Self {
        Self {
            head_bytes: 64 * 1024,
            headers: 100,
            body_bytes: 32 * 1024 * 1024,
        }
    }
}

// ---- Reading an answer ------------------------------------------------------

/// Why an answer could not be read.
#[derive(Debug)]
pub(crate) enum Broken {
    /// The connection ended where more was due.
    Closed,
    /// Reading failed; a wait that ran out is among these.
    Io(io::Error),
    /// The bytes are not HTTP, or went over a limit; a whole sentence.
    Protocol(String),
}

fn protocol(what: impl Into<String>) -> Broken {
    Broken::Protocol(what.into())
}

/// The bytes a part of the answer may still use.
struct Budget {
    left: usize,
    limit: usize,
    part: &'static str,
}

impl Budget {
    fn new(limit: usize, part: &'static str) -> Self {
        Self {
            left: limit,
            limit,
            part,
        }
    }

    fn spend(&mut self, bytes: usize) -> Result<(), Broken> {
        if bytes > self.left {
            return Err(protocol(format!(
                "{} is larger than the {} bytes OpenStation reads.",
                self.part, self.limit
            )));
        }
        self.left -= bytes;
        Ok(())
    }
}

/// A chunk-size line, with its extensions, may be this long.
const MAX_CHUNK_LINE: usize = 1024;

/// Interim answers (1xx) skipped before the real one.
const MAX_INTERIM: usize = 5;

/// A request body up to this size goes out in one write with its head.
const ONE_WRITE: usize = 16 * 1024;

/// No phase waits longer than this, whatever time is asked for. It is
/// well past the controller's own limit for one request ("RequestTimeout
/// is 25 minutes", 3HAC050973-001 rev M, index), and it keeps a deadline
/// inside what the clock can count.
const LONGEST_WAIT: Duration = Duration::from_secs(60 * 60);

/// One line without its end: CRLF, or a bare LF, which a reader may accept
/// (RFC 9112 section 2.2). Never holds more than the budget allows.
fn read_line<R: BufRead>(reader: &mut R, budget: &mut Budget) -> Result<Vec<u8>, Broken> {
    let mut line = Vec::new();
    loop {
        let seen = reader.fill_buf().map_err(Broken::Io)?;
        if seen.is_empty() {
            return Err(Broken::Closed);
        }
        let (take, ended) = match seen.iter().position(|b| *b == b'\n') {
            Some(at) => (at + 1, true),
            None => (seen.len(), false),
        };
        budget.spend(take)?;
        line.extend_from_slice(&seen[..take]);
        reader.consume(take);
        if ended {
            break;
        }
    }
    line.pop();
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Ok(line)
}

/// Header bytes as text. HTTP headers are bytes; each is taken as the
/// character of the same number (ISO Latin-1), so a value goes back out
/// byte for byte.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char::from(*b)).collect()
}

fn trim_blanks(mut bytes: &[u8]) -> &[u8] {
    while let [b' ' | b'\t', rest @ ..] = bytes {
        bytes = rest;
    }
    while let [rest @ .., b' ' | b'\t'] = bytes {
        bytes = rest;
    }
    bytes
}

/// A header value as text; a control character in it is refused.
fn field_text(bytes: &[u8]) -> Result<String, Broken> {
    let bytes = trim_blanks(bytes);
    if bytes.iter().any(|b| b.is_ascii_control() && *b != b'\t') {
        return Err(protocol("a header line has a control character."));
    }
    Ok(latin1(bytes))
}

/// The start line and the header lines of an HTTP message.
pub(crate) struct Head {
    /// The first line: the status line of an answer.
    pub start: String,
    /// The header names and values, in order.
    pub headers: Vec<(String, String)>,
}

/// Reads a message head: the start line, then header lines up to the
/// empty line (RFC 9112 sections 2.1 and 5).
// Shared-primitive candidate: see docs/completion-plan.md (codec)
pub(crate) fn read_head<R: BufRead>(reader: &mut R, limits: &Limits) -> Result<Head, Broken> {
    let mut budget = Budget::new(limits.head_bytes, "the head of the answer");
    let start = latin1(&read_line(reader, &mut budget)?);
    let headers = read_fields(reader, &mut budget, limits.headers)?;
    Ok(Head { start, headers })
}

/// Header lines up to the empty line. A line that starts with a blank
/// continues the value of the line before it (RFC 9112 section 5.2 has a
/// reader join such a line with a space).
fn read_fields<R: BufRead>(
    reader: &mut R,
    budget: &mut Budget,
    most: usize,
) -> Result<Vec<(String, String)>, Broken> {
    let mut fields: Vec<(String, String)> = Vec::new();
    loop {
        let line = read_line(reader, budget)?;
        if line.is_empty() {
            return Ok(fields);
        }
        if matches!(line[0], b' ' | b'\t') {
            let Some((_, value)) = fields.last_mut() else {
                return Err(protocol("its first header line starts with a blank."));
            };
            let more = field_text(&line)?;
            if !more.is_empty() {
                if !value.is_empty() {
                    value.push(' ');
                }
                value.push_str(&more);
            }
            continue;
        }
        if fields.len() >= most {
            return Err(protocol(format!(
                "{} has more than the {most} header lines OpenStation reads.",
                budget.part
            )));
        }
        let Some(colon) = line.iter().position(|b| *b == b':') else {
            return Err(protocol("a header line has no colon."));
        };
        let name = &line[..colon];
        if name.is_empty() || !name.iter().all(|b| is_token_byte(*b)) {
            return Err(protocol("a header line has a name HTTP does not allow."));
        }
        fields.push((latin1(name), field_text(&line[colon + 1..])?));
    }
}

/// The status of a status line, and whether it is HTTP/1.1
/// (`HTTP/1.1 200 OK`, RFC 9112 section 4).
fn status_line(start: &str) -> Result<(u16, bool), Broken> {
    let parsed = (|| {
        let rest = start.strip_prefix("HTTP/1.")?;
        let http11 = match rest.as_bytes().first()? {
            b'1' => true,
            b'0' => false,
            _ => return None,
        };
        let rest = rest.get(1..)?.strip_prefix(' ')?;
        let code = rest.get(..3)?;
        let after = rest.get(3..)?;
        if !code.bytes().all(|b| b.is_ascii_digit())
            || !(after.is_empty() || after.starts_with(' '))
        {
            return None;
        }
        let status: u16 = code.parse().ok()?;
        (100..600).contains(&status).then_some((status, http11))
    })();
    parsed.ok_or_else(|| {
        let shown = tidy(start, 40).unwrap_or_default();
        protocol(format!(
            "the answer is not HTTP (it starts with \"{shown}\"). Check that the address and \
             the port are those of the controller's Robot Web Services."
        ))
    })
}

/// The comma-separated items of every header called `name`, trimmed.
fn list_items<'a>(headers: &'a [(String, String)], name: &str) -> Vec<&'a str> {
    headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case(name))
        .flat_map(|(_, value)| value.split(','))
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .collect()
}

/// How the body of an answer ends (RFC 9112 section 6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    /// The answer has no body.
    None,
    /// `Content-Length` bytes.
    Length(u64),
    /// Chunks (RFC 9112 section 7.1).
    Chunked,
    /// Everything up to the end of the connection.
    ToClose,
}

/// The framing of an answer, and whether the connection can carry another
/// request after it.
fn plan(
    method: &str,
    status: u16,
    http11: bool,
    headers: &[(String, String)],
) -> Result<(Framing, bool), Broken> {
    let connection = list_items(headers, "Connection");
    let says = |word: &str| {
        connection
            .iter()
            .any(|item| item.eq_ignore_ascii_case(word))
    };
    let mut keep = if http11 {
        !says("close")
    } else {
        says("keep-alive")
    };

    let codings = list_items(headers, "Transfer-Encoding");
    let lengths = list_items(headers, "Content-Length");
    let length = match lengths.split_first() {
        None => None,
        Some((first, rest)) => {
            let digits = first.len() <= 19 && first.bytes().all(|b| b.is_ascii_digit());
            let Some(value) = first.parse::<u64>().ok().filter(|_| digits) else {
                return Err(protocol("the answer's Content-Length is not a number."));
            };
            if rest.iter().any(|other| other != first) {
                return Err(protocol("the answer gives two different lengths."));
            }
            Some(value)
        }
    };

    let no_body = method.eq_ignore_ascii_case("HEAD")
        || (100..200).contains(&status)
        || status == 204
        || status == 304;
    let framing = if no_body {
        Framing::None
    } else if !codings.is_empty() {
        if !(codings.len() == 1 && codings[0].eq_ignore_ascii_case("chunked")) {
            let shown = tidy(&codings.join(", "), 60).unwrap_or_default();
            return Err(protocol(format!(
                "the answer uses a transfer coding OpenStation does not read ({shown})."
            )));
        }
        // Chunks win over a length (RFC 9112 section 6.3, rule 3), and a
        // message that carries both is not trusted with a second request.
        if length.is_some() {
            keep = false;
        }
        Framing::Chunked
    } else if let Some(length) = length {
        Framing::Length(length)
    } else {
        keep = false;
        Framing::ToClose
    };
    Ok((framing, keep))
}

fn too_large(limits: &Limits) -> Broken {
    protocol(format!(
        "the answer's body is larger than the {} bytes OpenStation reads.",
        limits.body_bytes
    ))
}

/// Appends exactly `count` bytes to `body`.
fn read_exactly<R: BufRead>(reader: &mut R, count: u64, body: &mut Vec<u8>) -> Result<(), Broken> {
    let before = body.len();
    Read::take(&mut *reader, count)
        .read_to_end(body)
        .map_err(Broken::Io)?;
    if u64::try_from(body.len() - before).ok() == Some(count) {
        Ok(())
    } else {
        Err(Broken::Closed)
    }
}

fn read_body<R: BufRead>(
    reader: &mut R,
    framing: Framing,
    limits: &Limits,
) -> Result<Vec<u8>, Broken> {
    let most = u64::try_from(limits.body_bytes).unwrap_or(u64::MAX);
    let mut body = Vec::new();
    match framing {
        Framing::None => {}
        Framing::Length(length) => {
            if length > most {
                return Err(too_large(limits));
            }
            read_exactly(reader, length, &mut body)?;
        }
        Framing::Chunked => read_chunked(reader, limits, &mut body)?,
        Framing::ToClose => {
            Read::take(&mut *reader, most.saturating_add(1))
                .read_to_end(&mut body)
                .map_err(Broken::Io)?;
            if body.len() > limits.body_bytes {
                return Err(too_large(limits));
            }
        }
    }
    Ok(body)
}

/// A chunked body: "chunked-body = *chunk last-chunk trailer-section
/// CRLF", "chunk-size = 1*HEXDIG" (RFC 9112 section 7.1). Chunk
/// extensions and trailer lines are read and dropped.
// Shared-primitive candidate: see docs/completion-plan.md (codec)
fn read_chunked<R: BufRead>(
    reader: &mut R,
    limits: &Limits,
    body: &mut Vec<u8>,
) -> Result<(), Broken> {
    loop {
        let mut budget = Budget::new(MAX_CHUNK_LINE, "a chunk-size line of the answer");
        let line = read_line(reader, &mut budget)?;
        let size = chunk_size(&line)?;
        if size == 0 {
            break;
        }
        let room = u64::try_from(limits.body_bytes.saturating_sub(body.len())).unwrap_or(u64::MAX);
        if size > room {
            return Err(too_large(limits));
        }
        read_exactly(reader, size, body)?;
        let mut budget = Budget::new(MAX_CHUNK_LINE, "the end of a chunk of the answer");
        if !read_line(reader, &mut budget)?.is_empty() {
            return Err(protocol(
                "a chunk of the answer is longer than its size says.",
            ));
        }
    }
    let mut budget = Budget::new(limits.head_bytes, "the trailer of the answer");
    read_fields(reader, &mut budget, limits.headers)?;
    Ok(())
}

/// The size of a chunk from its size line: hex digits, then an optional
/// `;extension`.
fn chunk_size(line: &[u8]) -> Result<u64, Broken> {
    let digits = line.split(|b| *b == b';').next().unwrap_or(line);
    let digits = trim_blanks(digits);
    if digits.is_empty() || digits.len() > 16 {
        return Err(protocol("a chunk of the answer has no valid size."));
    }
    let mut size = 0u64;
    for digit in digits {
        let Some(value) = char::from(*digit).to_digit(16) else {
            return Err(protocol("a chunk of the answer has no valid size."));
        };
        size = size * 16 + u64::from(value);
    }
    Ok(size)
}

/// An answer, and whether its connection can carry another request.
pub(crate) struct Answer {
    /// The answer.
    pub response: Response,
    /// The connection is still in step and was not told to close.
    pub reusable: bool,
}

/// Reads one answer to a `method` request. `head_done` is called between
/// the head and the body, for a caller that times the two apart.
pub(crate) fn read_response<R: BufRead>(
    reader: &mut R,
    method: &str,
    limits: &Limits,
    mut head_done: impl FnMut(&mut R),
) -> Result<Answer, Broken> {
    let mut interim = 0;
    let (status, http11, headers) = loop {
        let head = read_head(reader, limits)?;
        let (status, http11) = status_line(&head.start)?;
        if status >= 200 {
            break (status, http11, head.headers);
        }
        // An interim answer (1xx) comes before the real one.
        interim += 1;
        if interim > MAX_INTERIM {
            return Err(protocol(
                "the controller keeps sending interim answers (1xx) and no result.",
            ));
        }
    };
    let (framing, reusable) = plan(method, status, http11, &headers)?;
    head_done(reader);
    let body = read_body(reader, framing, limits)?;
    Ok(Answer {
        response: Response {
            status,
            headers,
            body,
        },
        reusable,
    })
}

// ---- Writing a request ------------------------------------------------------

fn not_sent(why: impl fmt::Display) -> TransportError {
    TransportError::NotSent(format!("Not sent: {why}"))
}

/// The request line and the headers, ready to write. Everything that
/// could break the framing of the request (a line break in a header, a
/// space in the path) holds the request back, so no text can add a second
/// request to the first.
fn encode_head(req: &Request, host: &str, port: u16) -> Result<Vec<u8>, TransportError> {
    if !is_token(req.method) {
        return Err(not_sent(format_args!(
            "\"{}\" is not an HTTP method.",
            tidy(req.method, 20).unwrap_or_default()
        )));
    }
    let target = req.target.as_bytes();
    if !(target.starts_with(b"/") && target.iter().all(u8::is_ascii_graphic)) {
        return Err(not_sent(
            "the request path must start with \"/\" and have no space, no control character \
             and nothing outside ASCII.",
        ));
    }
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(not_sent(
            "the controller address is empty or has a space or a character an address cannot \
             have.",
        ));
    }

    let mut head = Vec::with_capacity(256 + req.target.len());
    head.extend_from_slice(req.method.as_bytes());
    head.push(b' ');
    head.extend_from_slice(target);
    head.extend_from_slice(b" HTTP/1.1\r\nHost: ");
    head.extend_from_slice(host.as_bytes());
    if port != 80 {
        head.extend_from_slice(format!(":{port}").as_bytes());
    }
    head.extend_from_slice(b"\r\n");
    for (name, value) in &req.headers {
        let written_here = ["host", "content-length", "connection", "transfer-encoding"]
            .iter()
            .any(|own| name.eq_ignore_ascii_case(own));
        if written_here {
            continue;
        }
        if !is_token(name) {
            return Err(not_sent(format_args!(
                "\"{}\" is not a header name HTTP allows.",
                tidy(name, 40).unwrap_or_default()
            )));
        }
        head.extend_from_slice(name.as_bytes());
        head.extend_from_slice(b": ");
        for c in value.chars() {
            // One byte per character (ISO Latin-1), the reverse of how a
            // received header is read.
            match u8::try_from(u32::from(c)) {
                Ok(byte) if !(byte.is_ascii_control() && byte != b'\t') => head.push(byte),
                _ => {
                    return Err(not_sent(format_args!(
                        "the header {name} has a character HTTP cannot carry (a line break, \
                         a control character, or one outside ISO Latin-1)."
                    )));
                }
            }
        }
        head.extend_from_slice(b"\r\n");
    }
    let has_body_by_method = matches!(req.method, "POST" | "PUT" | "PATCH");
    if has_body_by_method || !req.body.is_empty() {
        head.extend_from_slice(format!("Content-Length: {}\r\n", req.body.len()).as_bytes());
    }
    head.extend_from_slice(b"Connection: keep-alive\r\n\r\n");
    Ok(head)
}

// ---- The TCP transport ------------------------------------------------------

/// A socket whose reads end at a deadline, and that counts what it
/// receives.
struct Timed {
    stream: TcpStream,
    deadline: Instant,
    received: u64,
}

impl Timed {
    fn give(&mut self, time: Duration) {
        self.deadline = Instant::now() + time;
    }
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let left = self.deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left))?;
            match self.stream.read(buf) {
                Ok(count) => {
                    self.received = self
                        .received
                        .saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
                    return Ok(count);
                }
                // Interrupted, or a wait the system ended a moment early:
                // the loop looks at the clock again.
                Err(e) if e.kind() == io::ErrorKind::Interrupted || is_timeout(&e) => {}
                Err(e) => return Err(e),
            }
        }
    }
}

/// Whether a kept connection can carry another request: nothing unread is
/// waiting on it and the other side has not closed it.
fn kept_is_alive(conn: &BufReader<Timed>) -> bool {
    if !conn.buffer().is_empty() {
        return false;
    }
    let stream = &conn.get_ref().stream;
    if stream.set_nonblocking(true).is_err() {
        return false;
    }
    let mut probe = [0u8; 1];
    // Quiet and open reads as "would block". An end of stream, a stray
    // byte or an error all mean the connection is of no more use.
    let quiet = matches!(stream.peek(&mut probe), Err(e) if e.kind() == io::ErrorKind::WouldBlock);
    stream.set_nonblocking(false).is_ok() && quiet
}

/// Whether a socket error means the other side has gone.
fn is_gone(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::NotConnected
            | io::ErrorKind::UnexpectedEof
    )
}

/// How one try of a request failed.
enum Failure {
    /// The connection died before any byte of the answer arrived.
    NoAnswer,
    /// Anything else.
    Other(TransportError),
}

impl Failure {
    fn into_error(self) -> TransportError {
        match self {
            Self::NoAnswer => TransportError::Io(
                "the controller closed the connection without answering".to_string(),
            ),
            Self::Other(error) => error,
        }
    }
}

/// Plain HTTP/1.1 to a controller over one kept TCP connection.
///
/// Nothing is connected until the first request. The connection is then
/// kept (`Connection: keep-alive`) and used again. The first connection
/// fixes the controller's IPv4 address: a later reconnect goes to that
/// address and does not look the name up again, so a session stays with
/// one machine. The gate ([`TcpTransport::with_gate`]) is asked before
/// every connection, the first and each later one, and always about the
/// host as it was given here.
///
/// A kept connection that the controller closed in the meantime is found
/// out before the next request is written and replaced. If it dies after
/// the request went out and before any byte of the answer came back, the
/// request is sent once more on a new connection; a wait that runs out is
/// never repeated.
pub struct TcpTransport {
    host: String,
    port: u16,
    reached: Option<Ipv4Addr>,
    conn: Option<BufReader<Timed>>,
    limits: Limits,
    gate: Option<Gate>,
}

impl TcpTransport {
    /// A transport to `host` (a name or an IPv4 address) on `port`, with
    /// the default [`Limits`]. Nothing is connected yet.
    #[must_use]
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: host.into(),
            port,
            reached: None,
            conn: None,
            limits: Limits::default(),
            gate: None,
        }
    }

    /// The same transport with other limits.
    #[must_use]
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// The same transport with a gate that is asked before every
    /// connection, about the host and port given to [`TcpTransport::new`]
    /// (never about the IPv4 address a name resolved to).
    #[must_use]
    pub fn with_gate(mut self, gate: Gate) -> Self {
        self.gate = Some(gate);
        self
    }

    /// The controller's address as `host:port`, for messages.
    #[must_use]
    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }

    /// Whether a connection is being kept for the next request.
    #[must_use]
    pub fn is_connected(&self) -> bool {
        self.conn.is_some()
    }

    /// Closes the kept connection, if any. The next request connects
    /// again.
    pub fn close(&mut self) {
        self.conn = None;
    }

    /// A new connection. The gate is asked about the host as it was given
    /// every time; only the name lookup is left out once an address has
    /// been reached.
    fn open(&mut self, timeout: Duration) -> Result<BufReader<Timed>, TransportError> {
        let gate = self.gate.as_ref();
        let stream = match self.reached {
            Some(reached) => net::reconnect(&self.host, self.port, reached, timeout, gate),
            None => net::connect(&self.host, self.port, timeout, gate),
        }
        .map_err(TransportError::from_connect)?;
        if let Ok(SocketAddr::V4(peer)) = stream.peer_addr() {
            self.reached = Some(*peer.ip());
        }
        Ok(BufReader::new(Timed {
            stream,
            deadline: Instant::now() + timeout,
            received: 0,
        }))
    }

    /// One try: on `kept` when there is one, else on a new connection.
    fn exchange(
        &mut self,
        kept: Option<BufReader<Timed>>,
        head: &[u8],
        body: &[u8],
        method: &str,
        timeout: Duration,
    ) -> Result<Response, Failure> {
        let mut conn = match kept {
            Some(conn) => conn,
            None => self.open(timeout).map_err(Failure::Other)?,
        };

        let stream = &mut conn.get_mut().stream;
        let sent = stream
            .set_write_timeout(Some(timeout))
            .and_then(|()| stream.write_all(head))
            .and_then(|()| stream.write_all(body))
            .and_then(|()| stream.flush());
        if let Err(e) = sent {
            return Err(if is_timeout(&e) {
                Failure::Other(TransportError::Timeout {
                    phase: Phase::Send,
                    after: timeout,
                })
            } else if is_gone(&e) {
                Failure::NoAnswer
            } else {
                Failure::Other(TransportError::Io(format!(
                    "the request could not be sent ({})",
                    io_reason(&e)
                )))
            });
        }

        conn.get_mut().received = 0;
        conn.get_mut().give(timeout);
        let mut phase = Phase::Head;
        let answer = read_response(
            &mut conn,
            method,
            &self.limits,
            |conn: &mut BufReader<Timed>| {
                phase = Phase::Body;
                conn.get_mut().give(timeout);
            },
        );
        match answer {
            Ok(answer) => {
                if answer.reusable && conn.buffer().is_empty() {
                    self.conn = Some(conn);
                }
                Ok(answer.response)
            }
            Err(broken) => {
                let nothing_came = conn.get_ref().received == 0;
                Err(match broken {
                    Broken::Closed if nothing_came => Failure::NoAnswer,
                    Broken::Io(e) if nothing_came && is_gone(&e) => Failure::NoAnswer,
                    Broken::Io(e) if is_timeout(&e) => Failure::Other(TransportError::Timeout {
                        phase,
                        after: timeout,
                    }),
                    Broken::Closed => Failure::Other(TransportError::Io(
                        "the connection closed before the answer was complete".to_string(),
                    )),
                    Broken::Io(e) => Failure::Other(TransportError::Io(format!(
                        "the answer could not be read ({})",
                        io_reason(&e)
                    ))),
                    Broken::Protocol(what) => Failure::Other(TransportError::Protocol(what)),
                })
            }
        }
    }
}

impl Transport for TcpTransport {
    fn send(&mut self, req: &Request, timeout: Duration) -> Result<Response, TransportError> {
        let mut head = encode_head(req, &self.host, self.port)?;
        // A small body goes out in the same write as its head.
        let body: &[u8] = if req.body.len() <= ONE_WRITE {
            head.extend_from_slice(&req.body);
            &[]
        } else {
            &req.body
        };
        let timeout = timeout.clamp(Duration::from_millis(1), LONGEST_WAIT);

        // A kept connection the controller has closed since the last
        // answer is dropped here, before anything is written.
        let kept = self.conn.take().filter(kept_is_alive);
        let reused = kept.is_some();
        match self.exchange(kept, &head, body, req.method, timeout) {
            // The kept connection died under this request before any byte
            // of an answer: once more, on a new connection.
            Err(Failure::NoAnswer) if reused => {}
            other => return other.map_err(Failure::into_error),
        }
        self.exchange(None, &head, body, req.method, timeout)
            .map_err(Failure::into_error)
    }

    fn scheme(&self) -> &'static str {
        "http"
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::net::{Shutdown, TcpListener};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread;

    const PLANTED: &str = "planted-password-73";

    // ---- A scripted server on the loopback address ---------------------------

    /// A request as the scripted server saw it.
    struct Seen {
        start: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    impl Seen {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        }
    }

    /// The next request on a server-side connection; `None` when the
    /// client has closed it.
    fn read_request(conn: &mut BufReader<TcpStream>) -> Option<Seen> {
        let head = read_head(conn, &Limits::default()).ok()?;
        let length = head
            .headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
            .map_or(0, |(_, v)| v.parse::<u64>().unwrap());
        let mut body = Vec::new();
        read_exactly(conn, length, &mut body).ok()?;
        Some(Seen {
            start: head.start,
            headers: head.headers,
            body,
        })
    }

    fn reply(conn: &mut BufReader<TcpStream>, bytes: &[u8]) {
        conn.get_mut().write_all(bytes).unwrap();
    }

    fn ok(body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn accept_within(listener: &TcpListener, wait: Duration) -> Option<TcpStream> {
        let until = Instant::now() + wait;
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(20)))
                        .unwrap();
                    return Some(stream);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= until {
                        return None;
                    }
                    thread::sleep(Duration::from_millis(2));
                }
                Err(e) => panic!("accept failed: {e}"),
            }
        }
    }

    /// A server that hands each of `planned` connections, in turn, to
    /// `script`. `finish` tells how many more connections arrived.
    struct Server {
        port: u16,
        done: mpsc::Sender<()>,
        thread: thread::JoinHandle<usize>,
    }

    impl Server {
        fn start<F>(planned: usize, script: F) -> Self
        where
            F: Fn(usize, &mut BufReader<TcpStream>) + Send + 'static,
        {
            let listener = net::listen_loopback(0, None).unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let (done, wait) = mpsc::channel::<()>();
            let thread = thread::spawn(move || {
                for index in 0..planned {
                    let stream = accept_within(&listener, Duration::from_secs(20))
                        .unwrap_or_else(|| panic!("connection {index} never came"));
                    script(index, &mut BufReader::new(stream));
                }
                let _ = wait.recv_timeout(Duration::from_secs(20));
                let mut extra = 0;
                while accept_within(&listener, Duration::from_millis(50)).is_some() {
                    extra += 1;
                }
                extra
            });
            Self { port, done, thread }
        }

        /// Ends the server; the number of connections beyond the planned.
        fn finish(self) -> usize {
            let _ = self.done.send(());
            self.thread.join().unwrap()
        }

        fn transport(&self) -> TcpTransport {
            TcpTransport::new("127.0.0.1", self.port)
        }
    }

    const WAIT: Duration = Duration::from_secs(10);

    // ---- Reading -------------------------------------------------------------

    fn parse(bytes: &[u8], method: &str, limits: &Limits) -> Result<Answer, Broken> {
        let mut reader = bytes;
        read_response(&mut reader, method, limits, |_| {})
    }

    fn parse_ok(bytes: &[u8]) -> Response {
        parse(bytes, "GET", &Limits::default()).unwrap().response
    }

    fn protocol_text(result: Result<Answer, Broken>) -> String {
        match result {
            Err(Broken::Protocol(text)) => text,
            Err(other) => panic!("not a protocol error: {other:?}"),
            Ok(answer) => panic!("read as an answer: {:?}", answer.response),
        }
    }

    /// Bytes handed out in the pieces a test chooses, one piece per read.
    struct Pieces<'a> {
        pieces: Vec<&'a [u8]>,
        next: usize,
    }

    impl Read for Pieces<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            // An empty piece is not the end of the stream.
            while self.pieces.get(self.next).is_some_and(|p| p.is_empty()) {
                self.next += 1;
            }
            let Some(piece) = self.pieces.get_mut(self.next) else {
                return Ok(0);
            };
            let count = piece.len().min(buf.len());
            buf[..count].copy_from_slice(&piece[..count]);
            *piece = &piece[count..];
            if piece.is_empty() {
                self.next += 1;
            }
            Ok(count)
        }
    }

    /// A chunked answer (RFC 9112 section 7.1: sizes in hex, a chunk
    /// extension, a last chunk written "000", a trailer line) reads the
    /// same wherever the network cuts it: at every single cut, and one
    /// byte at a time. The bytes after it are left for the next answer.
    #[test]
    fn chunked_body_any_split() {
        let wire: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: application/xhtml+xml\r\n\
            Transfer-Encoding: chunked\r\n\r\n\
            4\r\nWiki\r\n\
            6;note=\"a;b\"\r\npedia \r\n\
            E\r\nin \r\n\r\nchunks.\r\n\
            000\r\nExpires: never\r\n\r\n";
        let want = b"Wikipedia in \r\n\r\nchunks.";
        let next = b"HTTP/1.1 204 No Content\r\n\r\n";
        let mut both = wire.to_vec();
        both.extend_from_slice(next);

        let check = |pieces: Vec<&[u8]>, what: &str| {
            let mut reader = BufReader::with_capacity(7, Pieces { pieces, next: 0 });
            let first = read_response(&mut reader, "GET", &Limits::default(), |_| {})
                .unwrap_or_else(|e| panic!("{what}: {e:?}"));
            assert_eq!(first.response.status, 200, "{what}");
            assert_eq!(first.response.body, want, "{what}");
            assert!(first.reusable, "{what}");
            assert!(
                first.response.header("Expires").is_none(),
                "trailer lines are dropped"
            );
            // The reader stands exactly at the next answer.
            let second = read_response(&mut reader, "GET", &Limits::default(), |_| {})
                .unwrap_or_else(|e| panic!("{what}, second answer: {e:?}"));
            assert_eq!(second.response.status, 204, "{what}");
        };
        for cut in 0..=both.len() {
            check(vec![&both[..cut], &both[cut..]], &format!("cut at {cut}"));
        }
        check(both.chunks(1).collect(), "one byte at a time");

        // A chunked answer that stops early is an error at every cut, never
        // a shorter body.
        for cut in 0..wire.len() {
            assert!(
                parse(&wire[..cut], "GET", &Limits::default()).is_err(),
                "cut at {cut} read as a whole answer"
            );
        }
        // Broken chunk framing is named.
        for (bad, want) in [
            (
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nxyz\r\n",
                "a chunk of the answer has no valid size.",
            ),
            (
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\r\n",
                "a chunk of the answer has no valid size.",
            ),
            (
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n11111111111111111\r\n",
                "a chunk of the answer has no valid size.",
            ),
            (
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nabc\r\n0\r\n\r\n",
                "a chunk of the answer is longer than its size says.",
            ),
        ] {
            assert_eq!(
                protocol_text(parse(bad.as_bytes(), "GET", &Limits::default())),
                want
            );
        }
    }

    /// The limits hold: a head, a header count or a body over its limit is
    /// refused with the limit named, and the same answer just inside the
    /// limit is read.
    #[test]
    fn head_limits_refuse_oversize() {
        let limits = Limits {
            head_bytes: 200,
            headers: 3,
            body_bytes: 10,
        };
        // Head bytes: 17 for the status line, 2 for the empty line, the
        // rest in one header line.
        let head_of = |total: usize| {
            let filler = "x".repeat(total - 17 - 2 - "X-Fill: \r\n".len());
            format!("HTTP/1.1 204 OK\r\nX-Fill: {filler}\r\n\r\n")
        };
        assert_eq!(head_of(200).len(), 200);
        assert_eq!(
            parse(head_of(200).as_bytes(), "GET", &limits)
                .unwrap()
                .response
                .status,
            204
        );
        assert_eq!(
            protocol_text(parse(head_of(201).as_bytes(), "GET", &limits)),
            "the head of the answer is larger than the 200 bytes OpenStation reads."
        );
        // A head that never ends is cut off at the limit, not read on.
        let endless = format!("HTTP/1.1 200 OK\r\nX: {}", "y".repeat(100_000));
        assert_eq!(
            protocol_text(parse(endless.as_bytes(), "GET", &limits)),
            "the head of the answer is larger than the 200 bytes OpenStation reads."
        );

        let three = "HTTP/1.1 204 OK\r\nA: 1\r\nB: 2\r\nC: 3\r\n\r\n";
        assert_eq!(
            parse(three.as_bytes(), "GET", &limits)
                .unwrap()
                .response
                .headers
                .len(),
            3
        );
        let four = "HTTP/1.1 204 OK\r\nA: 1\r\nB: 2\r\nC: 3\r\nD: 4\r\n\r\n";
        assert_eq!(
            protocol_text(parse(four.as_bytes(), "GET", &limits)),
            "the head of the answer has more than the 3 header lines OpenStation reads."
        );

        // The body, by each of the three framings.
        let body_text = "the answer's body is larger than the 10 bytes OpenStation reads.";
        let by_length = |n: usize| {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {n}\r\n\r\n{}",
                "b".repeat(n)
            )
        };
        assert_eq!(
            parse(by_length(10).as_bytes(), "GET", &limits)
                .unwrap()
                .response
                .body
                .len(),
            10
        );
        assert_eq!(
            protocol_text(parse(by_length(11).as_bytes(), "GET", &limits)),
            body_text
        );
        // A length that only claims to be huge is refused before any read.
        let claim = "HTTP/1.1 200 OK\r\nContent-Length: 9999999999999999999\r\n\r\n";
        assert_eq!(
            protocol_text(parse(claim.as_bytes(), "GET", &limits)),
            body_text
        );

        let chunked = |sizes: &[usize]| {
            let mut text = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_string();
            for size in sizes {
                text.push_str(&format!("{size:x}\r\n{}\r\n", "c".repeat(*size)));
            }
            text.push_str("0\r\n\r\n");
            text
        };
        assert_eq!(
            parse(chunked(&[6, 4]).as_bytes(), "GET", &limits)
                .unwrap()
                .response
                .body
                .len(),
            10
        );
        assert_eq!(
            protocol_text(parse(chunked(&[6, 5]).as_bytes(), "GET", &limits)),
            body_text
        );
        let trailer_flood = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\nT: {}\r\n\r\n",
            "t".repeat(300)
        );
        assert_eq!(
            protocol_text(parse(trailer_flood.as_bytes(), "GET", &limits)),
            "the trailer of the answer is larger than the 200 bytes OpenStation reads."
        );
        let long_size_line = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1;{}\r\nz\r\n0\r\n\r\n",
            "e".repeat(2000)
        );
        assert_eq!(
            protocol_text(parse(long_size_line.as_bytes(), "GET", &limits)),
            "a chunk-size line of the answer is larger than the 1024 bytes OpenStation reads."
        );

        let to_close = |n: usize| format!("HTTP/1.1 200 OK\r\n\r\n{}", "d".repeat(n));
        let read = parse(to_close(10).as_bytes(), "GET", &limits).unwrap();
        assert_eq!(read.response.body.len(), 10);
        assert!(
            !read.reusable,
            "a body that ends with the connection ends it"
        );
        assert_eq!(
            protocol_text(parse(to_close(11).as_bytes(), "GET", &limits)),
            body_text
        );
    }

    /// An answer cut anywhere is an error and never a shorter answer, and
    /// no cut makes the reader fail in any other way. The whole answer
    /// reads.
    #[test]
    fn head_every_prefix_is_a_head_or_an_error() {
        let with_length: &[u8] = b"HTTP/1.1 401 Unauthorized\r\n\
            WWW-Authenticate: Digest realm=\"validusers@robapi.abb\", nonce=\"abc\", qop=\"auth\"\r\n\
            Set-Cookie: ABBCX=1; path=/\r\n\
            X-Folded: one\r\n\ttwo\r\n\
            Content-Length: 12\r\n\r\nUnauthorized";
        let interim: &[u8] =
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\nok";
        let bare_lf: &[u8] = b"HTTP/1.1 200 OK\nContent-Length: 1\n\nx";
        for wire in [with_length, interim, bare_lf] {
            for cut in 0..wire.len() {
                // The head alone, then the whole answer.
                let mut reader = &wire[..cut];
                let head = read_head(&mut reader, &Limits::default());
                let head_end = wire.windows(4).position(|w| w == b"\r\n\r\n").map_or_else(
                    || wire.windows(2).position(|w| w == b"\n\n").unwrap() + 2,
                    |at| at + 4,
                );
                assert_eq!(head.is_ok(), cut >= head_end, "head cut at {cut}");
                match parse(&wire[..cut], "GET", &Limits::default()) {
                    Err(Broken::Closed) => {}
                    other => panic!(
                        "cut at {cut} of {}: {:?}",
                        wire.len(),
                        other.map(|a| a.response)
                    ),
                }
            }
            assert!(parse(wire, "GET", &Limits::default()).is_ok());
        }

        let read = parse_ok(with_length);
        assert_eq!(read.status, 401);
        assert_eq!(read.body, b"Unauthorized");
        assert_eq!(read.header("set-cookie"), Some("ABBCX=1; path=/"));
        assert_eq!(read.header("X-Folded"), Some("one two"));
        assert_eq!(read.set_cookies().count(), 1);
        assert_eq!(parse_ok(interim).body, b"ok");
        assert_eq!(parse_ok(bare_lf).body, b"x");

        // Bytes that are not HTTP are named, with what to check.
        assert_eq!(
            protocol_text(parse(
                b"SSH-2.0-OpenSSH_9.6\r\n\r\n",
                "GET",
                &Limits::default()
            )),
            "the answer is not HTTP (it starts with \"SSH-2.0-OpenSSH_9.6\"). Check that the \
             address and the port are those of the controller's Robot Web Services."
        );
        for bad in [
            "HTTP/2 200\r\n\r\n",
            "HTTP/1.1 20 OK\r\n\r\n",
            "HTTP/1.1 2000 OK\r\n\r\n",
            "HTTP/1.1 099 Low\r\n\r\n",
            "HTTP/1.1  200 OK\r\n\r\n",
            "\r\n\r\n",
        ] {
            let text = protocol_text(parse(bad.as_bytes(), "GET", &Limits::default()));
            assert!(
                text.starts_with("the answer is not HTTP"),
                "{bad:?}: {text}"
            );
        }
        for (bad, want) in [
            (
                "HTTP/1.1 200 OK\r\nno colon here\r\n\r\n",
                "a header line has no colon.",
            ),
            (
                "HTTP/1.1 200 OK\r\nBad Name: 1\r\n\r\n",
                "a header line has a name HTTP does not allow.",
            ),
            (
                "HTTP/1.1 200 OK\r\n: 1\r\n\r\n",
                "a header line has a name HTTP does not allow.",
            ),
            (
                "HTTP/1.1 200 OK\r\n folded first\r\n\r\n",
                "its first header line starts with a blank.",
            ),
            (
                "HTTP/1.1 200 OK\r\nA: b\u{0}c\r\n\r\n",
                "a header line has a control character.",
            ),
            (
                "HTTP/1.1 200 OK\r\nA: b\rc\r\n\r\n",
                "a header line has a control character.",
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nxx",
                "the answer gives two different lengths.",
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n",
                "the answer's Content-Length is not a number.",
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 1e3\r\n\r\n",
                "the answer's Content-Length is not a number.",
            ),
            (
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n",
                "the answer uses a transfer coding OpenStation does not read (gzip, chunked).",
            ),
        ] {
            assert_eq!(
                protocol_text(parse(bad.as_bytes(), "GET", &Limits::default())),
                want,
                "{bad:?}"
            );
        }
        let endless_interim = "HTTP/1.1 100 Continue\r\n\r\n".repeat(MAX_INTERIM + 1);
        assert_eq!(
            protocol_text(parse(endless_interim.as_bytes(), "GET", &Limits::default())),
            "the controller keeps sending interim answers (1xx) and no result."
        );
    }

    /// Which answers have a body, how it ends, and whether the connection
    /// stays (RFC 9112 section 6.3 and 9.3).
    #[test]
    fn body_framing_and_connection_reuse() {
        let read = |wire: &str, method: &str| {
            let answer = parse(wire.as_bytes(), method, &Limits::default()).unwrap();
            (answer.response.body, answer.reusable)
        };
        // No body: 204, 304 and any answer to HEAD, whatever length is named.
        assert_eq!(
            read("HTTP/1.1 204 No Content\r\n\r\n", "POST"),
            (vec![], true)
        );
        assert_eq!(
            read(
                "HTTP/1.1 304 Not Modified\r\nContent-Length: 5\r\n\r\n",
                "GET"
            ),
            (vec![], true)
        );
        assert_eq!(
            read("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n", "HEAD"),
            (vec![], true)
        );
        // A length: exactly that many bytes, the rest belongs to the next answer.
        assert_eq!(
            read("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nabNEXT", "GET"),
            (b"ab".to_vec(), true)
        );
        assert_eq!(
            read(
                "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\nab",
                "GET"
            ),
            (b"ab".to_vec(), true)
        );
        assert_eq!(
            read("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", "GET"),
            (vec![], true)
        );
        // "Connection: close" and HTTP/1.0 end the connection.
        assert_eq!(
            read(
                "HTTP/1.1 200 OK\r\nConnection: Close\r\nContent-Length: 1\r\n\r\na",
                "GET"
            ),
            (b"a".to_vec(), false)
        );
        assert_eq!(
            read("HTTP/1.0 200 OK\r\nContent-Length: 1\r\n\r\na", "GET"),
            (b"a".to_vec(), false)
        );
        assert_eq!(
            read(
                "HTTP/1.0 200 OK\r\nConnection: keep-alive\r\nContent-Length: 1\r\n\r\na",
                "GET"
            ),
            (b"a".to_vec(), true)
        );
        // Chunks win over a length, and such a connection is not used again.
        assert_eq!(
            read(
                "HTTP/1.1 200 OK\r\nContent-Length: 99\r\nTransfer-Encoding: Chunked\r\n\r\n1\r\na\r\n0\r\n\r\n",
                "GET"
            ),
            (b"a".to_vec(), false)
        );
        // Neither: everything up to the end of the connection.
        assert_eq!(
            read("HTTP/1.1 200 OK\r\n\r\nall of it", "GET"),
            (b"all of it".to_vec(), false)
        );
    }

    // ---- Writing -------------------------------------------------------------

    /// The bytes that go out, exactly: the request line, `Host`, the
    /// caller's headers in order, `Content-Length`, `Connection`.
    #[test]
    fn request_is_written_as_http11() {
        let form = Request::new("POST", "/rw/rapid/execution?action=start")
            .with_header("Content-Type", "application/x-www-form-urlencoded")
            .with_header("Cookie", "ABBCX=1")
            // The transport's own headers are not taken from the caller.
            .with_header("content-length", "999")
            .with_header("Host", "elsewhere")
            .with_header("Connection", "close")
            .with_body("regain=continue");
        assert_eq!(
            String::from_utf8(encode_head(&form, "192.168.125.1", 80).unwrap()).unwrap(),
            "POST /rw/rapid/execution?action=start HTTP/1.1\r\n\
             Host: 192.168.125.1\r\n\
             Content-Type: application/x-www-form-urlencoded\r\n\
             Cookie: ABBCX=1\r\n\
             Content-Length: 15\r\n\
             Connection: keep-alive\r\n\r\n"
        );
        // Another port is named in Host; a GET has no length; an empty
        // POST says 0.
        assert_eq!(
            String::from_utf8(
                encode_head(&Request::new("GET", "/rw/system"), "robot", 8080).unwrap()
            )
            .unwrap(),
            "GET /rw/system HTTP/1.1\r\nHost: robot:8080\r\nConnection: keep-alive\r\n\r\n"
        );
        assert!(
            String::from_utf8(encode_head(&Request::new("POST", "/x"), "robot", 80).unwrap())
                .unwrap()
                .contains("\r\nContent-Length: 0\r\n")
        );
        // A header value goes out one byte per character (ISO Latin-1).
        let latin = Request::new("GET", "/").with_header("X-Name", "Bj\u{f6}rn");
        let head = encode_head(&latin, "robot", 80).unwrap();
        assert!(head.windows(11).any(|w| w == b"X-Name: Bj\xf6"));
    }

    /// Text that would break the request apart holds the request back:
    /// nothing is sent and nothing is connected.
    #[test]
    fn broken_request_is_not_sent() {
        let server = Server::start(0, |_, _| {});
        let mut transport = server.transport();
        let cases = [
            (
                Request::new("GET", "/rw/system HTTP/1.1\r\nX: y"),
                "Not sent: the request path must start with \"/\" and have no space, no \
                 control character and nothing outside ASCII.",
            ),
            (
                Request::new("GET", "rw/system"),
                "Not sent: the request path must start with \"/\" and have no space, no \
                 control character and nothing outside ASCII.",
            ),
            (
                Request::new("GET", "/rw/s\u{f6}"),
                "Not sent: the request path must start with \"/\" and have no space, no \
                 control character and nothing outside ASCII.",
            ),
            (
                Request::new("GE T", "/"),
                "Not sent: \"GE T\" is not an HTTP method.",
            ),
            (
                Request::new("GET", "/").with_header("X-A", "one\r\nX-B: two"),
                "Not sent: the header X-A has a character HTTP cannot carry (a line break, a \
                 control character, or one outside ISO Latin-1).",
            ),
            (
                Request::new("GET", "/").with_header("X-A", "snow \u{2603}"),
                "Not sent: the header X-A has a character HTTP cannot carry (a line break, a \
                 control character, or one outside ISO Latin-1).",
            ),
            (
                Request::new("GET", "/").with_header("X A", "1"),
                "Not sent: \"X A\" is not a header name HTTP allows.",
            ),
        ];
        for (request, want) in cases {
            let error = transport.send(&request, WAIT).unwrap_err();
            assert_eq!(error, TransportError::NotSent(want.to_string()));
            assert_eq!(
                error.into_rws("127.0.0.1:80", "testing").to_string(),
                want,
                "the message is the sentence itself"
            );
        }
        let mut odd_host = TcpTransport::new("ro bot\r\n", server.port);
        assert_eq!(
            odd_host.send(&Request::new("GET", "/"), WAIT).unwrap_err(),
            TransportError::NotSent(
                "Not sent: the controller address is empty or has a space or a character an \
                 address cannot have."
                    .to_string()
            )
        );
        assert!(!transport.is_connected());
        assert_eq!(server.finish(), 0, "a connection was made");
    }

    /// No log line of a request or an answer carries a password, a digest
    /// answer or a session cookie: not `redacted()`, and not `{:?}`.
    #[test]
    fn redacted_has_no_secret() {
        let basic = crate::hash::base64_encode(format!("Default User:{PLANTED}").as_bytes());
        let request = Request::new("POST", "/rw/rapid/execution?action=start")
            .with_header("Content-Type", "application/x-www-form-urlencoded")
            .with_header("Authorization", format!("Basic {basic}"))
            .with_header(
                "cookie",
                format!("-http-session-={PLANTED}; ABBCX={PLANTED}"),
            )
            .with_header(
                "Proxy-Authorization",
                format!("Digest response=\"{PLANTED}\""),
            )
            .with_body(format!("password={PLANTED}"));
        let line = request.redacted();
        assert_eq!(
            line,
            "POST /rw/rapid/execution?action=start (Content-Type, Authorization: ••••, \
             cookie: ••••, Proxy-Authorization: ••••)"
        );
        let response = Response {
            status: 200,
            headers: vec![
                ("Set-Cookie".to_string(), format!("ABBCX={PLANTED}; path=/")),
                ("Content-Type".to_string(), "text/plain".to_string()),
            ],
            body: PLANTED.as_bytes().to_vec(),
        };
        assert_eq!(
            format!("{response:?}"),
            "Response { 200 (Set-Cookie: ••••, Content-Type), 19 bytes }"
        );
        for shown in [line, format!("{request:?}"), format!("{response:?}")] {
            assert!(!shown.contains(PLANTED), "{shown}");
            assert!(!shown.contains(&basic), "{shown}");
        }
        assert_eq!(
            format!("{request:?}"),
            format!("Request {{ {} }}", request.redacted())
        );
        // Without headers there is nothing in brackets; a line break in a
        // target cannot start a second log line.
        assert_eq!(
            Request::new("GET", "/rw/system").redacted(),
            "GET /rw/system"
        );
        assert_eq!(
            Request::new("GET", "/a\r\nGET /b").redacted(),
            "GET /a GET /b"
        );
    }

    // ---- Over a socket -------------------------------------------------------

    /// A kept connection that dies under a request, before any byte of the
    /// answer, is replaced once and the request is sent again. Then the
    /// same on a new connection is an error: once means once.
    #[test]
    fn keepalive_reconnects_once() {
        let server = Server::start(2, |index, conn| {
            if index == 0 {
                let first = read_request(conn).unwrap();
                assert_eq!(first.start, "GET /one HTTP/1.1");
                reply(conn, &ok("one"));
                // The second request arrives on the kept connection and
                // the connection is dropped without a byte of answer.
                let second = read_request(conn).unwrap();
                assert_eq!(second.start, "POST /two HTTP/1.1");
            } else {
                // It comes again, whole, on a new connection.
                let again = read_request(conn).unwrap();
                assert_eq!(again.start, "POST /two HTTP/1.1");
                assert_eq!(again.body, b"k=v");
                reply(conn, &ok("two"));
                // And the new connection is kept in turn.
                let third = read_request(conn).unwrap();
                assert_eq!(third.start, "GET /three HTTP/1.1");
                reply(conn, &ok("three"));
            }
        });
        let mut transport = server.transport();
        assert!(!transport.is_connected());
        let one = transport.send(&Request::new("GET", "/one"), WAIT).unwrap();
        assert_eq!(one.body, b"one");
        assert!(transport.is_connected());
        let two = transport
            .send(&Request::new("POST", "/two").with_body("k=v"), WAIT)
            .unwrap();
        assert_eq!(two.body, b"two");
        let three = transport
            .send(&Request::new("GET", "/three"), WAIT)
            .unwrap();
        assert_eq!(three.body, b"three");
        assert_eq!(server.finish(), 0, "more than the one reconnect");

        // The new connection dies the same way: no third try.
        let server = Server::start(2, |index, conn| {
            if index == 0 {
                read_request(conn).unwrap();
                reply(conn, &ok("one"));
            }
            read_request(conn).unwrap();
        });
        let mut transport = server.transport();
        transport.send(&Request::new("GET", "/one"), WAIT).unwrap();
        let error = transport
            .send(&Request::new("GET", "/two"), WAIT)
            .unwrap_err();
        assert_eq!(
            error,
            TransportError::Io(
                "the controller closed the connection without answering".to_string()
            )
        );
        assert!(!transport.is_connected());
        assert_eq!(server.finish(), 0, "a third connection was made");

        // A first connection that dies is not retried at all.
        let server = Server::start(1, |_, conn| {
            read_request(conn).unwrap();
        });
        let mut transport = server.transport();
        assert_eq!(
            transport.send(&Request::new("GET", "/"), WAIT).unwrap_err(),
            TransportError::Io(
                "the controller closed the connection without answering".to_string()
            )
        );
        assert_eq!(server.finish(), 0, "a new connection was retried");
    }

    /// A connection the controller closed while it was idle is replaced
    /// before the next request is written, so that request goes out once.
    /// "Connection: close" is honoured, and a large body arrives whole.
    #[test]
    fn closed_idle_connection_is_replaced_before_sending() {
        let (close, may_close) = mpsc::channel::<()>();
        let (stray, counted) = mpsc::channel::<u64>();
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let expect = big.clone();
        let server = Server::start(3, move |index, conn| match index {
            0 => {
                read_request(conn).unwrap();
                reply(conn, &ok("one"));
                // Open and quiet until the test has looked at it.
                may_close.recv_timeout(WAIT).unwrap();
                // Closed by the server while idle, but only its sending
                // half: whatever the client still writes on this
                // connection arrives here and is counted, up to the
                // client's own close.
                conn.get_ref().shutdown(Shutdown::Write).unwrap();
                let after_close = io::copy(conn, &mut io::sink()).unwrap();
                stray.send(after_close).unwrap();
            }
            1 => {
                let second = read_request(conn).unwrap();
                assert_eq!(second.start, "PUT /fileservice/$home/big.mod HTTP/1.1");
                assert_eq!(second.header("content-length"), Some("200000"));
                assert_eq!(second.body, expect);
                reply(
                    conn,
                    b"HTTP/1.1 201 Created\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                );
                assert!(read_request(conn).is_none(), "used after Connection: close");
            }
            _ => {
                read_request(conn).unwrap();
                reply(conn, &ok("three"));
            }
        });
        let mut transport = server.transport();
        transport.send(&Request::new("GET", "/one"), WAIT).unwrap();
        // Open and quiet: the kept connection can carry the next request.
        let kept = |transport: &TcpTransport| kept_is_alive(transport.conn.as_ref().unwrap());
        assert!(kept(&transport), "an open, quiet connection reads as dead");
        close.send(()).unwrap();
        // The close arrives a moment later; from then on the look at the
        // socket tells it.
        let until = Instant::now() + WAIT;
        while kept(&transport) {
            assert!(
                Instant::now() < until,
                "the controller's close was never noticed"
            );
            thread::sleep(Duration::from_millis(2));
        }
        let put = Request::new("PUT", "/fileservice/$home/big.mod").with_body(big);
        assert_eq!(transport.send(&put, WAIT).unwrap().status, 201);
        // Not one byte of the PUT went to the connection the controller
        // had closed: it was sent once, on the new connection.
        assert_eq!(
            counted.recv_timeout(WAIT).unwrap(),
            0,
            "the request was written to the closed connection first"
        );
        assert!(!transport.is_connected(), "kept after Connection: close");
        assert_eq!(
            transport
                .send(&Request::new("GET", "/three"), WAIT)
                .unwrap()
                .body,
            b"three"
        );
        assert_eq!(server.finish(), 0);
    }

    /// The look at a kept connection before it carries another request:
    /// open and quiet is usable; closed by the other side, or with a byte
    /// nobody asked for, is not.
    #[test]
    fn kept_connection_is_looked_at_before_use() {
        let listener = net::listen_loopback(0, None).unwrap();
        let port = listener.local_addr().unwrap().port();
        let pair = || {
            let stream = net::connect("127.0.0.1", port, WAIT, None).unwrap();
            let (theirs, _) = listener.accept().unwrap();
            let ours = BufReader::new(Timed {
                stream,
                deadline: Instant::now() + WAIT,
                received: 0,
            });
            (ours, theirs)
        };
        // Whether the look turns to "not usable" within the wait: what the
        // other side did takes a moment to arrive.
        let turns_dead = |conn: &BufReader<Timed>| {
            let until = Instant::now() + WAIT;
            while kept_is_alive(conn) {
                if Instant::now() >= until {
                    return false;
                }
                thread::sleep(Duration::from_millis(2));
            }
            true
        };

        // Closed by the other side.
        let (ours, theirs) = pair();
        assert!(kept_is_alive(&ours));
        // Looking twice changes nothing.
        assert!(kept_is_alive(&ours));
        drop(theirs);
        assert!(turns_dead(&ours), "a closed connection reads as usable");

        // Half closed: the other side will send no more.
        let (ours, theirs) = pair();
        assert!(kept_is_alive(&ours));
        theirs.shutdown(Shutdown::Write).unwrap();
        assert!(
            turns_dead(&ours),
            "a half-closed connection reads as usable"
        );

        // A byte that belongs to no answer.
        let (ours, mut theirs) = pair();
        assert!(kept_is_alive(&ours));
        theirs.write_all(b"x").unwrap();
        assert!(turns_dead(&ours), "a stray byte was overlooked");

        // The look leaves the connection as it was: an answer can still be
        // read from one that is alive.
        let (mut ours, mut theirs) = pair();
        assert!(kept_is_alive(&ours));
        theirs.write_all(&ok("still here")).unwrap();
        let answer = read_response(&mut ours, "GET", &Limits::default(), |_| {}).unwrap();
        assert_eq!(answer.response.body, b"still here");
    }

    /// A controller that takes the request and says nothing: the wait ends
    /// after the given time, the error names the phase, and the request is
    /// not sent a second time.
    #[test]
    fn silent_server_times_out() {
        let (release, hold) = mpsc::channel::<()>();
        let (release_body, hold_body) = (release.clone(), hold);
        let server = Server::start(2, move |index, conn| {
            read_request(conn).unwrap();
            if index == 1 {
                // A head, then a body that never comes.
                reply(conn, b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc");
            }
            let _ = hold_body.recv_timeout(Duration::from_secs(20));
        });
        let wait = Duration::from_millis(300);
        let mut transport = server.transport();
        let started = Instant::now();
        let error = transport
            .send(&Request::new("GET", "/rw/system"), wait)
            .unwrap_err();
        assert_eq!(
            error,
            TransportError::Timeout {
                phase: Phase::Head,
                after: wait
            }
        );
        assert!(started.elapsed() >= wait, "gave up early");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "waited far too long"
        );
        assert_eq!(
            error
                .into_rws(&transport.address(), "reading the system")
                .to_string(),
            format!(
                "The controller at 127.0.0.1:{} did not answer within 300 ms while reading the \
                 system. Check the address, the cable and that the controller is on, then try \
                 again.",
                server.port
            )
        );
        release.send(()).unwrap();

        let error = transport
            .send(&Request::new("GET", "/rw/system"), wait)
            .unwrap_err();
        assert_eq!(
            error,
            TransportError::Timeout {
                phase: Phase::Body,
                after: wait
            }
        );
        release_body.send(()).unwrap();
        assert_eq!(server.finish(), 0, "a timed-out request was sent again");

        // "As long as it takes" is a time like any other: the longest wait
        // a caller can name is cut to an hour and counts without a failure.
        let server = Server::start(1, |_, conn| {
            read_request(conn).unwrap();
            reply(conn, &ok("ok"));
        });
        let answer = server
            .transport()
            .send(&Request::new("GET", "/"), Duration::MAX)
            .unwrap();
        assert_eq!(answer.body, b"ok");
        assert_eq!(server.finish(), 0);
    }

    /// A controller's answer over a real socket: status, headers and body
    /// arrive, and an answer outside 2xx is an answer, not an error.
    #[test]
    fn answer_arrives_over_a_socket() {
        let server = Server::start(1, |_, conn| {
            let seen = read_request(conn).unwrap();
            assert_eq!(seen.start, "GET /rw/panel/ctrlstate HTTP/1.1");
            assert_eq!(
                seen.header("host").map(str::to_string),
                Some(format!(
                    "127.0.0.1:{}",
                    conn.get_ref().local_addr().unwrap().port()
                ))
            );
            assert_eq!(seen.header("connection"), Some("keep-alive"));
            reply(
                conn,
                b"HTTP/1.1 401 Unauthorized\r\n\
                  WWW-Authenticate: Digest realm=\"a\", nonce=\"n1\"\r\n\
                  WWW-Authenticate: Digest realm=\"a\", nonce=\"n2\", algorithm=SHA-256\r\n\
                  Transfer-Encoding: chunked\r\n\r\n3\r\nNo.\r\n0\r\n\r\n",
            );
        });
        let mut transport = server.transport();
        assert_eq!(transport.scheme(), "http");
        assert_eq!(transport.peer_cert_sha256(), None);
        let answer = transport
            .send(&Request::new("GET", "/rw/panel/ctrlstate"), WAIT)
            .unwrap();
        assert_eq!(answer.status, 401);
        assert_eq!(answer.body, b"No.");
        assert_eq!(answer.headers_named("www-authenticate").count(), 2);
        assert_eq!(
            answer.header("WWW-Authenticate"),
            Some("Digest realm=\"a\", nonce=\"n1\"")
        );
        assert_eq!(server.finish(), 0);
    }

    /// The gate of the transport stands before its connections.
    #[test]
    fn transport_asks_its_gate() {
        let server = Server::start(0, |_, _| {});
        let gate: Gate = Arc::new(|_: &str, _: u16| Err("The network is off.".to_string()));
        let mut transport = server.transport().with_gate(gate);
        let error = transport.send(&Request::new("GET", "/"), WAIT).unwrap_err();
        assert_eq!(
            error,
            TransportError::Denied("The network is off.".to_string())
        );
        assert_eq!(
            error.into_rws("x:80", "testing"),
            RwsError::Denied {
                why: "The network is off.".to_string()
            }
        );
        assert_eq!(server.finish(), 0, "connected past the gate");
    }

    /// Every connection asks the gate about the host as it was given. A
    /// reconnect goes to the IPv4 address the first connection reached, but
    /// a gate that allows the controller's name and nothing else lets it
    /// through, and the name is not looked up again.
    #[test]
    fn reconnect_asks_the_gate_about_the_given_host() {
        const NAME: &str = "controller.invalid";
        let server = Server::start(3, |index, conn| {
            let seen = read_request(conn).unwrap();
            let port = conn.get_ref().local_addr().unwrap().port();
            assert_eq!(
                seen.header("host").map(str::to_string),
                Some(format!("{NAME}:{port}"))
            );
            match index {
                // Each request finds its connection gone or closing.
                0 => reply(
                    conn,
                    b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 0\r\n\r\n",
                ),
                1 => {
                    reply(conn, &ok("kept"));
                    // The next request arrives here and gets no answer:
                    // the one retry is a reconnect too.
                    read_request(conn).unwrap();
                }
                _ => reply(conn, &ok("again")),
            }
        });
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        let gate: Gate = Arc::new(move |host: &str, port: u16| {
            seen.lock().unwrap().push(format!("{host}:{port}"));
            if host == NAME {
                Ok(())
            } else {
                Err(format!("{host} is not an allowed controller."))
            }
        });
        let mut transport = TcpTransport::new(NAME, server.port).with_gate(gate);
        // As after a first connection through a name that stands for the
        // loopback address. `.invalid` never resolves (RFC 2606), so a new
        // lookup would fail the request.
        transport.reached = Some(Ipv4Addr::LOCALHOST);

        let get = Request::new("GET", "/");
        assert_eq!(transport.send(&get, WAIT).unwrap().status, 200);
        assert!(!transport.is_connected(), "kept after Connection: close");
        assert_eq!(transport.send(&get, WAIT).unwrap().body, b"kept");
        assert!(transport.is_connected());
        assert_eq!(transport.send(&get, WAIT).unwrap().body, b"again");
        assert_eq!(
            *asked.lock().unwrap(),
            vec![format!("{NAME}:{}", server.port); 3],
            "the gate was asked about another address"
        );
        assert_eq!(transport.address(), format!("{NAME}:{}", server.port));
        assert_eq!(server.finish(), 0);
    }

    /// Every transport error becomes the message a user can act on.
    #[test]
    fn transport_errors_become_messages() {
        let addr = "192.168.125.1:80";
        let wait = Duration::from_secs(10);
        assert_eq!(
            TransportError::Refused("the connection was refused".to_string()).into_rws(addr, "x"),
            RwsError::Refused {
                addr: addr.to_string(),
                detail: "the connection was refused".to_string()
            }
        );
        assert_eq!(
            TransportError::Io("the connection closed before the answer was complete".to_string())
                .into_rws(addr, "x")
                .to_string(),
            "Nothing answers at 192.168.125.1:80: the connection closed before the answer was \
             complete. Check the address and that Robot Web Services is reachable on port 80."
        );
        assert_eq!(
            TransportError::Timeout {
                phase: Phase::Connect,
                after: wait
            }
            .into_rws(addr, "starting the program"),
            RwsError::Timeout {
                addr: addr.to_string(),
                doing: "connecting",
                after: wait
            }
        );
        for phase in [Phase::Send, Phase::Head, Phase::Body] {
            assert_eq!(
                TransportError::Timeout { phase, after: wait }
                    .into_rws(addr, "starting the program"),
                RwsError::Timeout {
                    addr: addr.to_string(),
                    doing: "starting the program",
                    after: wait
                }
            );
        }
        assert_eq!(
            TransportError::Tls("t".to_string()).into_rws(addr, "x"),
            RwsError::Tls("t".to_string())
        );
        assert_eq!(
            TransportError::Cancelled.into_rws(addr, "x"),
            RwsError::Cancelled
        );
        assert_eq!(
            TransportError::Protocol("p".to_string()).into_rws(addr, "x"),
            RwsError::Protocol("p".to_string())
        );
        assert_eq!(
            TransportError::Ipv6Only {
                host: "robot.local".to_string()
            }
            .into_rws(addr, "x"),
            RwsError::Ipv6Only {
                host: "robot.local".to_string()
            }
        );
        // What net::connect reports comes through unchanged in meaning.
        assert_eq!(
            TransportError::from_connect(RwsError::Ipv6Only {
                host: "h".to_string()
            }),
            TransportError::Ipv6Only {
                host: "h".to_string()
            }
        );
        assert_eq!(
            TransportError::from_connect(RwsError::Timeout {
                addr: addr.to_string(),
                doing: "connecting",
                after: wait
            }),
            TransportError::Timeout {
                phase: Phase::Connect,
                after: wait
            }
        );
        assert_eq!(
            TransportError::Timeout {
                phase: Phase::Head,
                after: wait
            }
            .to_string(),
            "no answer within 10s while waiting for the answer"
        );
    }
}
