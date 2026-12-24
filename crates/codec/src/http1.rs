//! HTTP/1.1 messages, as far as OpenStation speaks HTTP itself: the head of
//! a message (its start line and header lines), how its body ends, the body
//! (by length, in chunks, or to the end of the connection), and a writer
//! for the answers of servers on this computer.
//!
//! The callers are the Robot Web Services transport, its mock controller
//! and the WebSocket handshake (`controller-comms`), the sign-in's loopback
//! listener and mock sign-in server (`ai-core`), and the MCP server on the
//! loopback address (`mcp`). Before this module each had a reader of its
//! own, and they differed in what they took. None took everything another
//! did, so the one reader here has three named sets of rules and each
//! caller says which it reads by ([`Rules`]):
//!
//! | In a head | [`Rules::Strict`] | [`Rules::Loose`] | [`Rules::LooseLf`] |
//! |---|---|---|---|
//! | a line ends with | CRLF, or a bare LF | CRLF only (a bare LF is part of its line) | a bare LF; every CR right in front of it goes with it |
//! | bytes become text as | ISO Latin-1, any byte | UTF-8, else [`Error::NotText`] | as loose |
//! | an empty start line | handed to the caller as it is | [`Error::NoStartLine`] | as loose |
//! | a field name | token characters, the colon right behind, else [`Error::FieldName`] | anything before the first colon, trimmed | as loose |
//! | a line without a colon | [`Error::NoColon`] | left out | as loose |
//! | a line that starts with a blank | continues the value before it ([`Error::FoldedFirst`] when there is none) | a line like any other | as loose |
//! | a control character in a value | [`Error::ControlCharacter`], except the tab | kept | as loose |
//! | a value is trimmed of | spaces and tabs | every Unicode white space | as loose |
//! | the number of header lines | at most [`Limits::headers`], else [`Error::TooManyFields`] | not counted (the bytes of the head are the only bound) | as loose |
//! | the status line ([`Head::status_line`]) | `HTTP/1.0` or `HTTP/1.1`, three digits, 100 to 599 | `HTTP/1.` and any three characters that read as a number | as loose |
//! | `Content-Length` ([`Head::content_length`]) | every line and list item, digits only, all the same | the first line, a number by Rust's rule | as loose |
//!
//! **A new caller reads by [`Rules::Strict`].** [`Rules::Loose`] is what the
//! sign-in's listener and its mock server have read by since they were
//! written, and [`Rules::LooseLf`] what the MCP server has read by; they are
//! kept so that those servers take exactly what they took, and they are for
//! peers on this computer only.
//!
//! How each caller reads, beyond the head:
//!
//! - The Robot Web Services transport: strict, the framing of [`plan`]
//!   (chunks, a length, or to the end of the connection), 64 KiB of head,
//!   100 header lines, 32 MiB of body ([`Limits::default`]).
//! - The sign-in's servers: loose, a body by its `Content-Length` alone,
//!   their own byte limits counted between reads.
//! - The MCP server: by [`Rules::LooseLf`]. It reads the request line on
//!   its own ([`read_start_line`]; the application reads the first one
//!   itself, to tell its line protocol from HTTP), then the header lines
//!   ([`read_header_lines`]): 8 KiB of a request line it reads are free,
//!   and the rest of that line, the header lines and the empty line share
//!   64 KiB, as its reader before `codec` counted them; then a body of `Content-Length` bytes, at most 16 MiB
//!   (none without a length). It refuses a `Transfer-Encoding` other than
//!   `identity` itself, so it reads no chunked body, whatever
//!   `Content-Length` is beside it; a second `Content-Length` is not looked
//!   at. Its answers carry `Connection: keep-alive` or `Connection: close`
//!   ([`response_with`]).
//!
//! What is wrong with the bytes comes back as an [`Error`]: a small list of
//! findings without sentences. Each crate turns a finding into the message
//! its user reads.
//!
//! Network input is never trusted here: every part has a limit
//! ([`Limits`]), nothing is read past the end of a head or a body, and no
//! input makes these functions panic.

use std::fmt;
use std::io::{self, BufRead, Read};

/// How much of a message is read before it is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The start line and the header lines together, in bytes, their line
    /// ends included.
    pub head_bytes: usize,
    /// The number of header lines. Counted under [`Rules::Strict`] only
    /// (a head, and the trailer of a chunked body): the loose rules (both
    /// sets) have never counted lines, and a head read by them is bounded
    /// by `head_bytes` alone.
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

/// No limits: for a head whose bytes are in memory already
/// ([`parse_head`]).
const UNLIMITED: Limits = Limits {
    head_bytes: usize::MAX,
    headers: usize::MAX,
    body_bytes: usize::MAX,
};

/// A chunk-size line, with its extensions, may be this long.
pub const MAX_CHUNK_LINE: usize = 1024;

/// By which rules a head is read; the table at the top of this module puts
/// the two side by side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rules {
    /// RFC 9112 as a careful reader applies it, with the two allowances the
    /// RFC gives a reader: a bare LF ends a line ("a recipient MAY recognize
    /// a single LF as a line terminator and ignore any preceding CR",
    /// section 2.2) and a folded header line is joined to the one before it
    /// (section 5.2). A new caller takes these.
    #[default]
    Strict,
    /// The reading of the sign-in's loopback listener and mock server:
    /// CRLF only and UTF-8 only, and otherwise nothing in a header line is
    /// refused. For peers on this computer; not for a new caller.
    Loose,
    /// The reading of the MCP server on the loopback address: as
    /// [`Rules::Loose`], except that a bare LF ends a line and every CR
    /// right in front of the LF goes with the line end (so a line of CRs
    /// alone is the empty line that ends a head). For peers on this
    /// computer; not for a new caller.
    LooseLf,
}

/// The part of a message a limit was counted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The start line and the header lines.
    Head,
    /// The line that gives a chunk's size.
    ChunkSize,
    /// The line end behind a chunk's data.
    ChunkEnd,
    /// The trailer lines behind the last chunk.
    Trailer,
}

/// What was wrong with the bytes of a message, or with reading them.
///
/// The variants carry no sentence for a user: the crate that reads writes
/// its own (`Display` here is a plain description for logs).
#[derive(Debug)]
pub enum Error {
    /// The connection ended where more was due.
    Closed,
    /// Reading failed; a wait that ran out is among these.
    Io(io::Error),
    /// A part is longer than the bytes allowed for it.
    TooLong {
        /// Which part.
        part: Part,
        /// The bytes allowed.
        limit: usize,
    },
    /// A part has more header lines than allowed.
    TooManyFields {
        /// Which part: the head or the trailer.
        part: Part,
        /// The lines allowed.
        limit: usize,
    },
    /// A header line has no colon.
    NoColon,
    /// A header line's name is empty or has a character that is not a
    /// token character (RFC 9110 section 5.6.2); a blank before the colon
    /// is among these.
    FieldName,
    /// The first header line starts with a blank: a continuation with
    /// nothing to continue.
    FoldedFirst,
    /// A header value has a control character other than the tab.
    ControlCharacter,
    /// The head is not UTF-8 ([`Rules::Loose`] and [`Rules::LooseLf`]
    /// only).
    NotText,
    /// The start line is empty ([`Rules::Loose`] and [`Rules::LooseLf`]
    /// only).
    NoStartLine,
    /// `Content-Length` is not a number.
    LengthNotANumber,
    /// `Content-Length` is given more than once, with different values.
    TwoLengths,
    /// `Transfer-Encoding` names something other than `chunked` alone; the
    /// text is the list as it was sent, its items joined with ", ".
    Coding(String),
    /// The body is longer than the bytes allowed.
    BodyTooLarge {
        /// The bytes allowed.
        limit: usize,
    },
    /// A chunk's size is not 1 to 16 hexadecimal digits.
    ChunkSize,
    /// A chunk's data is not followed by a line end: the chunk is longer
    /// than its size says.
    ChunkOverrun,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let part = |part: &Part| match part {
            Part::Head => "the head",
            Part::ChunkSize => "a chunk-size line",
            Part::ChunkEnd => "the end of a chunk",
            Part::Trailer => "the trailer",
        };
        match self {
            Self::Closed => f.write_str("the connection ended inside the message"),
            Self::Io(error) => write!(f, "reading failed: {error}"),
            Self::TooLong { part: p, limit } => {
                write!(f, "{} is longer than {limit} bytes", part(p))
            }
            Self::TooManyFields { part: p, limit } => {
                write!(f, "{} has more than {limit} header lines", part(p))
            }
            Self::NoColon => f.write_str("a header line has no colon"),
            Self::FieldName => f.write_str("a header line's name is not a token"),
            Self::FoldedFirst => f.write_str("the first header line starts with a blank"),
            Self::ControlCharacter => f.write_str("a header value has a control character"),
            Self::NotText => f.write_str("the head is not UTF-8"),
            Self::NoStartLine => f.write_str("the start line is empty"),
            Self::LengthNotANumber => f.write_str("Content-Length is not a number"),
            Self::TwoLengths => f.write_str("Content-Length is given twice, differently"),
            Self::Coding(_) => f.write_str("a transfer coding other than chunked"),
            Self::BodyTooLarge { limit } => write!(f, "the body is longer than {limit} bytes"),
            Self::ChunkSize => f.write_str("a chunk has no valid size"),
            Self::ChunkOverrun => f.write_str("a chunk is longer than its size says"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

// ---- Lines ------------------------------------------------------------------

/// The bytes a part of a message may still use.
struct Budget {
    left: usize,
    limit: usize,
    part: Part,
}

impl Budget {
    fn new(limit: usize, part: Part) -> Self {
        Self {
            left: limit,
            limit,
            part,
        }
    }

    fn spend(&mut self, bytes: usize) -> Result<(), Error> {
        if bytes > self.left {
            return Err(Error::TooLong {
                part: self.part,
                limit: self.limit,
            });
        }
        self.left -= bytes;
        Ok(())
    }
}

/// Where the LF that ends a line stands in `seen`, if it is there.
/// `before` is the byte in front of `seen` (the last byte of the line so
/// far), for a CRLF that arrived in two pieces.
fn line_end(seen: &[u8], before: Option<u8>, rules: Rules) -> Option<usize> {
    match rules {
        Rules::Strict | Rules::LooseLf => seen.iter().position(|byte| *byte == b'\n'),
        Rules::Loose => {
            let mut before = before;
            for (at, byte) in seen.iter().enumerate() {
                if *byte == b'\n' && before == Some(b'\r') {
                    return Some(at);
                }
                before = Some(*byte);
            }
            None
        }
    }
}

/// One line without its end. Never holds more than the budget allows, and
/// takes nothing from the reader past the line's end. A read interrupted
/// by a signal ([`std::io::ErrorKind::Interrupted`]) is tried again, as
/// std's own `read_line` does.
fn read_line<R: BufRead>(
    reader: &mut R,
    budget: &mut Budget,
    rules: Rules,
) -> Result<Vec<u8>, Error> {
    let mut line = Vec::new();
    loop {
        let seen = match reader.fill_buf() {
            Ok(seen) => seen,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Error::Io(e)),
        };
        if seen.is_empty() {
            return Err(Error::Closed);
        }
        let (take, ended) = match line_end(seen, line.last().copied(), rules) {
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
    match rules {
        Rules::Strict | Rules::Loose => {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
        }
        Rules::LooseLf => {
            while line.last() == Some(&b'\r') {
                line.pop();
            }
        }
    }
    Ok(line)
}

/// Header bytes as text. HTTP headers are bytes; each is taken as the
/// character of the same number (ISO Latin-1), so a value goes back out
/// byte for byte.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| char::from(*byte)).collect()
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

/// Whether `byte` may stand in an HTTP token (RFC 9110 section 5.6.2,
/// `tchar`).
fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

/// A header value as text; a control character in it is refused.
fn field_text(bytes: &[u8]) -> Result<String, Error> {
    let bytes = trim_blanks(bytes);
    if bytes
        .iter()
        .any(|byte| byte.is_ascii_control() && *byte != b'\t')
    {
        return Err(Error::ControlCharacter);
    }
    Ok(latin1(bytes))
}

// ---- The head ---------------------------------------------------------------

/// The start line and the header lines of an HTTP message.
#[derive(Clone, PartialEq, Eq)]
pub struct Head {
    /// The first line: `GET /x HTTP/1.1` or `HTTP/1.1 200 OK`.
    pub start: String,
    /// The header names and values, in the order they came. A name may
    /// come more than once.
    pub headers: Vec<(String, String)>,
}

/// `Debug` shows the size of the start line and the header names, never a
/// value: a request's target and its `Authorization` and `Cookie` lines
/// carry secrets, and a `{:?}` in a log must not leak them.
impl fmt::Debug for Head {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<&str> = self.headers.iter().map(|(name, _)| name.as_str()).collect();
        write!(
            f,
            "Head {{ start: {} bytes, headers: {names:?} }}",
            self.start.len()
        )
    }
}

/// A status line: `HTTP/1.1 200 OK`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusLine {
    /// The status code.
    pub status: u16,
    /// The version is `HTTP/1.1` (and not `HTTP/1.0` or another `1.x`).
    pub http11: bool,
}

impl Head {
    /// The value of the first header called `name`; the case of the name
    /// does not matter.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    /// The method and the target of a request line (`GET /cb?code=x
    /// HTTP/1.1`, RFC 9112 section 3: "request-line = method SP
    /// request-target SP HTTP-version"): exactly three words with one space
    /// between them, the first two not empty, the third starting with
    /// `HTTP/1.`. `None` when the start line is not one.
    #[must_use]
    pub fn request_line(&self) -> Option<(&str, &str)> {
        let mut parts = self.start.split(' ');
        match (parts.next(), parts.next(), parts.next(), parts.next()) {
            (Some(method), Some(target), Some(version), None)
                if !method.is_empty() && !target.is_empty() && version.starts_with("HTTP/1.") =>
            {
                Some((method, target))
            }
            _ => None,
        }
    }

    /// The start line as a status line (RFC 9112 section 4: "status-line =
    /// HTTP-version SP status-code SP \[ reason-phrase \]"); `None` when it
    /// is not one.
    ///
    /// - [`Rules::Strict`]: `HTTP/1.0` or `HTTP/1.1`, one space, three
    ///   digits, then the end or a space; a status from 100 to 599.
    /// - [`Rules::Loose`] and [`Rules::LooseLf`]: a first word that starts
    ///   with `HTTP/1.`, one space, a second word of three characters that
    ///   reads as a number by Rust's rule (`+12` is 12); no range.
    #[must_use]
    pub fn status_line(&self, rules: Rules) -> Option<StatusLine> {
        match rules {
            Rules::Strict => {
                let rest = self.start.strip_prefix("HTTP/1.")?;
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
                (100..600)
                    .contains(&status)
                    .then_some(StatusLine { status, http11 })
            }
            Rules::Loose | Rules::LooseLf => {
                let mut parts = self.start.splitn(3, ' ');
                let version = parts.next()?;
                if !version.starts_with("HTTP/1.") {
                    return None;
                }
                let code = parts.next()?;
                if code.len() != 3 {
                    return None;
                }
                Some(StatusLine {
                    status: code.parse().ok()?,
                    http11: version == "HTTP/1.1",
                })
            }
        }
    }

    /// The body length the head names; `Ok(None)` without a
    /// `Content-Length`.
    ///
    /// - [`Rules::Strict`]: every `Content-Length` line and every item of
    ///   its comma list is looked at. The first must be digits alone (at
    ///   most 19) and the others must be the same text.
    /// - [`Rules::Loose`] and [`Rules::LooseLf`]: the first
    ///   `Content-Length` line alone, with white space trimmed, as a number
    ///   by Rust's rule (a leading `+` passes). Later lines are not looked
    ///   at.
    ///
    /// # Errors
    ///
    /// [`Error::LengthNotANumber`]; under the strict rules also
    /// [`Error::TwoLengths`].
    pub fn content_length(&self, rules: Rules) -> Result<Option<u64>, Error> {
        match rules {
            Rules::Strict => {
                let lengths = list_items(&self.headers, "Content-Length");
                let Some((first, rest)) = lengths.split_first() else {
                    return Ok(None);
                };
                let digits = first.len() <= 19 && first.bytes().all(|b| b.is_ascii_digit());
                let Some(value) = first.parse::<u64>().ok().filter(|_| digits) else {
                    return Err(Error::LengthNotANumber);
                };
                if rest.iter().any(|other| other != first) {
                    return Err(Error::TwoLengths);
                }
                Ok(Some(value))
            }
            Rules::Loose | Rules::LooseLf => match self.header("Content-Length") {
                None => Ok(None),
                Some(text) => text
                    .trim()
                    .parse()
                    .map(Some)
                    .map_err(|_| Error::LengthNotANumber),
            },
        }
    }
}

/// Reads a message head: the start line, then header lines up to the
/// empty line (RFC 9112 sections 2.1 and 5). Nothing behind the empty line
/// is taken from the reader.
///
/// # Errors
///
/// [`Error::Closed`] when the reader ends before the empty line,
/// [`Error::Io`] when it fails, [`Error::TooLong`] (with [`Part::Head`])
/// over `limits.head_bytes`, and what the rules refuse in a line: see the
/// table at the top of this module.
///
/// [`Error::TooManyFields`] (with [`Part::Head`]) over `limits.headers`
/// comes under [`Rules::Strict`] only. Under the loose rules (both sets)
/// `limits.headers` is not looked at, because they have never counted
/// lines: such a head may hold as many header lines as fit in
/// `limits.head_bytes`.
pub fn read_head<R: BufRead>(reader: &mut R, limits: &Limits, rules: Rules) -> Result<Head, Error> {
    let mut budget = Budget::new(limits.head_bytes, Part::Head);
    let start = start_line(reader, &mut budget, rules)?;
    let headers = read_fields(reader, &mut budget, limits.headers, rules)?;
    Ok(Head { start, headers })
}

/// Reads the start line of a message alone, for a caller that reads the
/// header lines next with [`read_header_lines`]. The line, its end
/// included, may have `limits.head_bytes` bytes; nothing behind its end is
/// taken from the reader.
///
/// # Errors
///
/// As [`read_head`] for its first line: [`Error::Closed`], [`Error::Io`],
/// [`Error::TooLong`] (with [`Part::Head`]), and under the loose rules
/// [`Error::NotText`] and [`Error::NoStartLine`].
pub fn read_start_line<R: BufRead>(
    reader: &mut R,
    limits: &Limits,
    rules: Rules,
) -> Result<String, Error> {
    let mut budget = Budget::new(limits.head_bytes, Part::Head);
    start_line(reader, &mut budget, rules)
}

/// Reads the header lines of a message up to its empty line, for a caller
/// that has read the start line already: the MCP server's host reads the
/// first line of a connection itself, to tell its line protocol from HTTP.
/// The header lines, the empty line included, may have `limits.head_bytes`
/// bytes (the start line is not counted); nothing behind the empty line is
/// taken from the reader.
///
/// # Errors
///
/// As [`read_head`] for the lines behind the start line.
pub fn read_header_lines<R: BufRead>(
    reader: &mut R,
    limits: &Limits,
    rules: Rules,
) -> Result<Vec<(String, String)>, Error> {
    let mut budget = Budget::new(limits.head_bytes, Part::Head);
    read_fields(reader, &mut budget, limits.headers, rules)
}

/// The start line, as text by the rules.
fn start_line<R: BufRead>(
    reader: &mut R,
    budget: &mut Budget,
    rules: Rules,
) -> Result<String, Error> {
    let line = read_line(reader, budget, rules)?;
    match rules {
        Rules::Strict => Ok(latin1(&line)),
        Rules::Loose | Rules::LooseLf => {
            let text = std::str::from_utf8(&line).map_err(|_| Error::NotText)?;
            if text.is_empty() {
                return Err(Error::NoStartLine);
            }
            Ok(text.to_owned())
        }
    }
}

/// Where the head of a message ends in `bytes`: the index just behind its
/// empty line, or `None` when the empty line has not arrived. Under
/// [`Rules::Loose`] that is just behind the first `\r\n\r\n`; under
/// [`Rules::LooseLf`] a line of CRs alone is an empty line.
///
/// For a caller that gathers bytes itself, from a socket that does not
/// wait: it looks here after each read, and gives the bytes up to the index
/// to [`parse_head`]. Such a caller counts its own limit.
#[must_use]
pub fn head_end(bytes: &[u8], rules: Rules) -> Option<usize> {
    let mut at = 0;
    let mut first = true;
    loop {
        let rest = bytes.get(at..)?;
        let end = line_end(rest, None, rules)?;
        let line = rest.get(..end)?;
        let empty = match rules {
            Rules::Strict | Rules::Loose => matches!(line, [] | [b'\r']),
            Rules::LooseLf => line.iter().all(|byte| *byte == b'\r'),
        };
        at += end + 1;
        if empty && !first {
            return Some(at);
        }
        first = false;
    }
}

/// Reads a head whose bytes are in memory. No limit is counted (the caller
/// bounded the bytes when it gathered them), and bytes behind the empty
/// line are not looked at.
///
/// # Errors
///
/// As [`read_head`]; [`Error::Closed`] when `bytes` has no empty line.
pub fn parse_head(bytes: &[u8], rules: Rules) -> Result<Head, Error> {
    let mut reader = bytes;
    read_head(&mut reader, &UNLIMITED, rules)
}

/// Header lines up to the empty line.
fn read_fields<R: BufRead>(
    reader: &mut R,
    budget: &mut Budget,
    most: usize,
    rules: Rules,
) -> Result<Vec<(String, String)>, Error> {
    let mut fields: Vec<(String, String)> = Vec::new();
    loop {
        let line = read_line(reader, budget, rules)?;
        if line.is_empty() {
            return Ok(fields);
        }
        match rules {
            Rules::Strict => strict_field(&line, &mut fields, most, budget.part)?,
            Rules::Loose | Rules::LooseLf => {
                let text = std::str::from_utf8(&line).map_err(|_| Error::NotText)?;
                if let Some((name, value)) = text.split_once(':') {
                    fields.push((name.trim().to_owned(), value.trim().to_owned()));
                }
            }
        }
    }
}

/// One header line by the strict rules. A line that starts with a blank
/// continues the value of the line before it (RFC 9112 section 5.2 has a
/// reader join such a line with a space).
fn strict_field(
    line: &[u8],
    fields: &mut Vec<(String, String)>,
    most: usize,
    part: Part,
) -> Result<(), Error> {
    if matches!(line.first(), Some(b' ' | b'\t')) {
        let Some((_, value)) = fields.last_mut() else {
            return Err(Error::FoldedFirst);
        };
        let more = field_text(line)?;
        if !more.is_empty() {
            if !value.is_empty() {
                value.push(' ');
            }
            value.push_str(&more);
        }
        return Ok(());
    }
    if fields.len() >= most {
        return Err(Error::TooManyFields { part, limit: most });
    }
    let Some(colon) = line.iter().position(|byte| *byte == b':') else {
        return Err(Error::NoColon);
    };
    let (name, value) = line.split_at(colon);
    if name.is_empty() || !name.iter().all(|byte| is_token_byte(*byte)) {
        return Err(Error::FieldName);
    }
    fields.push((
        latin1(name),
        field_text(value.get(1..).unwrap_or_default())?,
    ));
    Ok(())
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

// ---- The body of an answer --------------------------------------------------

/// How the body of an answer ends (RFC 9112 section 6.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Framing {
    /// The answer has no body.
    None,
    /// `Content-Length` bytes.
    Length(u64),
    /// Chunks (RFC 9112 section 7.1).
    Chunked,
    /// Everything up to the end of the connection.
    ToClose,
}

/// What the head of an answer says about what follows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// How the body ends.
    pub framing: Framing,
    /// The connection can carry another request after this answer.
    pub keep_alive: bool,
}

/// The framing of the answer to a `method` request, and whether the
/// connection can carry another request after it (RFC 9112 sections 6.3
/// and 9.3), by the strict rules:
///
/// - no body for an answer to `HEAD` and for 1xx, 204 and 304, whatever
///   length is named;
/// - `Transfer-Encoding: chunked` gives chunks. With a `Content-Length`
///   beside it the chunks win ("the Transfer-Encoding overrides the
///   Content-Length", section 6.3) and the connection is not kept;
/// - else `Content-Length` bytes;
/// - else everything up to the end of the connection, which is not kept.
///
/// The connection is kept unless the answer says `Connection: close`
/// (HTTP/1.1) or does not say `Connection: keep-alive` (HTTP/1.0).
///
/// # Errors
///
/// [`Error::LengthNotANumber`] and [`Error::TwoLengths`], also for an
/// answer without a body; [`Error::Coding`] when the answer has a body and
/// its transfer coding is not `chunked` alone.
pub fn plan(method: &str, line: StatusLine, head: &Head) -> Result<Plan, Error> {
    let connection = list_items(&head.headers, "Connection");
    let says = |word: &str| {
        connection
            .iter()
            .any(|item| item.eq_ignore_ascii_case(word))
    };
    let mut keep_alive = if line.http11 {
        !says("close")
    } else {
        says("keep-alive")
    };

    let codings = list_items(&head.headers, "Transfer-Encoding");
    let length = head.content_length(Rules::Strict)?;

    let no_body = method.eq_ignore_ascii_case("HEAD")
        || (100..200).contains(&line.status)
        || line.status == 204
        || line.status == 304;
    let framing = if no_body {
        Framing::None
    } else if let Some(first) = codings.first() {
        if !(codings.len() == 1 && first.eq_ignore_ascii_case("chunked")) {
            return Err(Error::Coding(codings.join(", ")));
        }
        // A message that carries both is not trusted with a second request.
        if length.is_some() {
            keep_alive = false;
        }
        Framing::Chunked
    } else if let Some(length) = length {
        Framing::Length(length)
    } else {
        keep_alive = false;
        Framing::ToClose
    };
    Ok(Plan {
        framing,
        keep_alive,
    })
}

/// Appends exactly `count` bytes to `body`.
///
/// # Errors
///
/// [`Error::Closed`] when the reader ends first, [`Error::Io`] when it
/// fails.
pub fn read_exactly<R: BufRead>(
    reader: &mut R,
    count: u64,
    body: &mut Vec<u8>,
) -> Result<(), Error> {
    let before = body.len();
    Read::take(&mut *reader, count)
        .read_to_end(body)
        .map_err(Error::Io)?;
    if u64::try_from(body.len() - before).ok() == Some(count) {
        Ok(())
    } else {
        Err(Error::Closed)
    }
}

/// Reads the body the framing announces, up to `limits.body_bytes`.
///
/// # Errors
///
/// [`Error::BodyTooLarge`] over the limit (for a length, before a byte of
/// it is read), [`Error::Closed`] when the reader ends inside a body that
/// has a length or chunks, [`Error::Io`], and the errors of
/// [`read_chunked`].
pub fn read_body<R: BufRead>(
    reader: &mut R,
    framing: Framing,
    limits: &Limits,
) -> Result<Vec<u8>, Error> {
    let too_large = Error::BodyTooLarge {
        limit: limits.body_bytes,
    };
    let most = u64::try_from(limits.body_bytes).unwrap_or(u64::MAX);
    let mut body = Vec::new();
    match framing {
        Framing::None => {}
        Framing::Length(length) => {
            if length > most {
                return Err(too_large);
            }
            read_exactly(reader, length, &mut body)?;
        }
        Framing::Chunked => read_chunked(reader, limits, &mut body)?,
        Framing::ToClose => {
            Read::take(&mut *reader, most.saturating_add(1))
                .read_to_end(&mut body)
                .map_err(Error::Io)?;
            if body.len() > limits.body_bytes {
                return Err(too_large);
            }
        }
    }
    Ok(body)
}

/// Appends a chunked body to `body`: "chunked-body = *chunk last-chunk
/// trailer-section CRLF", "chunk-size = 1*HEXDIG" (RFC 9112 section 7.1).
/// Chunk extensions are read and dropped ("A recipient MUST ignore
/// unrecognized chunk extensions", section 7.1.1), and so are the trailer
/// lines, which are read by the strict rules.
///
/// # Errors
///
/// [`Error::ChunkSize`], [`Error::ChunkOverrun`], [`Error::BodyTooLarge`]
/// when the chunks together pass `limits.body_bytes`, [`Error::TooLong`]
/// for a chunk-size line over [`MAX_CHUNK_LINE`] or a trailer over
/// `limits.head_bytes`, [`Error::TooManyFields`] for a trailer of more than
/// `limits.headers` lines, the strict rules' refusals of a trailer line,
/// [`Error::Closed`] and [`Error::Io`].
pub fn read_chunked<R: BufRead>(
    reader: &mut R,
    limits: &Limits,
    body: &mut Vec<u8>,
) -> Result<(), Error> {
    loop {
        let mut budget = Budget::new(MAX_CHUNK_LINE, Part::ChunkSize);
        let line = read_line(reader, &mut budget, Rules::Strict)?;
        let size = chunk_size(&line)?;
        if size == 0 {
            break;
        }
        let room = u64::try_from(limits.body_bytes.saturating_sub(body.len())).unwrap_or(u64::MAX);
        if size > room {
            return Err(Error::BodyTooLarge {
                limit: limits.body_bytes,
            });
        }
        read_exactly(reader, size, body)?;
        let mut budget = Budget::new(MAX_CHUNK_LINE, Part::ChunkEnd);
        if !read_line(reader, &mut budget, Rules::Strict)?.is_empty() {
            return Err(Error::ChunkOverrun);
        }
    }
    let mut budget = Budget::new(limits.head_bytes, Part::Trailer);
    read_fields(reader, &mut budget, limits.headers, Rules::Strict)?;
    Ok(())
}

/// The size of a chunk from its size line: hex digits, then an optional
/// `;extension`.
fn chunk_size(line: &[u8]) -> Result<u64, Error> {
    let digits = line.split(|byte| *byte == b';').next().unwrap_or(line);
    let digits = trim_blanks(digits);
    if digits.is_empty() || digits.len() > 16 {
        return Err(Error::ChunkSize);
    }
    let mut size = 0u64;
    for digit in digits {
        let Some(value) = char::from(*digit).to_digit(16) else {
            return Err(Error::ChunkSize);
        };
        size = size * 16 + u64::from(value);
    }
    Ok(size)
}

// ---- Writing an answer ------------------------------------------------------

/// The reason phrase written behind a status code (RFC 9110 section 15).
/// The phrase carries no meaning, so a code that is not listed here is
/// written as `Status`.
#[must_use]
pub fn reason(status: u16) -> &'static str {
    match status {
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        426 => "Upgrade Required",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

/// Whether an answer with this status has neither a body nor a
/// `Content-Length`: 1xx and 204 ("A server MUST NOT send a Content-Length
/// header field in any response with a status code of 1xx (Informational)
/// or 204 (No Content)", RFC 9110 section 8.6).
#[must_use]
pub fn is_bodiless(status: u16) -> bool {
    (100..200).contains(&status) || status == 204
}

/// A whole answer, ready to write: the status line, the given headers in
/// their order, `Content-Length`, `Connection: close` when `close` is set,
/// the empty line and the body. A status that has no body
/// ([`is_bodiless`]) gets neither the length nor the body.
///
/// For the servers OpenStation runs on this computer (the mock controller,
/// the mock sign-in server, the sign-in's loopback listener), which write
/// headers of their own making. Names and values go out as they are given:
/// a caller that puts foreign text into a header checks it for line breaks
/// first.
#[must_use]
pub fn response(status: u16, headers: &[(&str, &str)], body: &[u8], close: bool) -> Vec<u8> {
    let connection = if close {
        Connection::Close
    } else {
        Connection::Unsaid
    };
    response_with(status, headers, body, connection)
}

/// What an answer says about its connection, in a `Connection` line
/// behind its `Content-Length`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connection {
    /// No `Connection` line.
    Unsaid,
    /// `Connection: close`.
    Close,
    /// `Connection: keep-alive` (the MCP server's answers have always said
    /// it when the connection stays).
    KeepAlive,
}

/// As [`response`], with the `Connection` line chosen: none,
/// `Connection: close` or `Connection: keep-alive`.
#[must_use]
pub fn response_with(
    status: u16,
    headers: &[(&str, &str)],
    body: &[u8],
    connection: Connection,
) -> Vec<u8> {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason(status));
    for (name, value) in headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    let bodiless = is_bodiless(status);
    if !bodiless {
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    match connection {
        Connection::Unsaid => {}
        Connection::Close => head.push_str("Connection: close\r\n"),
        Connection::KeepAlive => head.push_str("Connection: keep-alive\r\n"),
    }
    head.push_str("\r\n");
    let mut out = head.into_bytes();
    if !bodiless {
        out.extend_from_slice(body);
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::io::BufReader;

    const BOTH: [Rules; 2] = [Rules::Strict, Rules::Loose];

    fn strict(bytes: &[u8]) -> Result<Head, Error> {
        parse_head(bytes, Rules::Strict)
    }

    fn loose(bytes: &[u8]) -> Result<Head, Error> {
        parse_head(bytes, Rules::Loose)
    }

    fn fields(head: &Head) -> Vec<(&str, &str)> {
        head.headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect()
    }

    fn head_with(start: &str) -> Head {
        Head {
            start: start.to_string(),
            headers: Vec::new(),
        }
    }

    fn head_of(headers: &[(&str, &str)]) -> Head {
        Head {
            start: "HTTP/1.1 200 OK".to_string(),
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect(),
        }
    }

    const OK11: StatusLine = StatusLine {
        status: 200,
        http11: true,
    };

    /// Bytes handed out in the pieces a test chooses, one piece per read.
    struct Pieces<'a> {
        pieces: Vec<&'a [u8]>,
        next: usize,
    }

    impl<'a> Pieces<'a> {
        fn of(pieces: Vec<&'a [u8]>) -> BufReader<Self> {
            BufReader::new(Self { pieces, next: 0 })
        }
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

    /// A whole answer through the functions a transport calls in turn.
    fn answer(bytes: &[u8], method: &str, limits: &Limits) -> Result<(Vec<u8>, Plan), Error> {
        let mut reader = bytes;
        let head = read_head(&mut reader, limits, Rules::Strict)?;
        let line = head.status_line(Rules::Strict).expect("a status line");
        let plan = plan(method, line, &head)?;
        let body = read_body(&mut reader, plan.framing, limits)?;
        Ok((body, plan))
    }

    // ---- The rows of the table, one test each --------------------------------

    /// Row 2. Strict: CRLF or a bare LF ends a line, and the two may be
    /// mixed. Loose: CRLF only; a bare LF is part of its line, and a head
    /// written with bare LF has no end.
    #[test]
    fn line_ends_are_crlf_or_lf_when_strict_and_crlf_alone_when_loose() {
        let crlf = b"GET / HTTP/1.1\r\nHost: a\r\nX: 1\r\n\r\nbody";
        let lf = b"GET / HTTP/1.1\nHost: a\nX: 1\n\nbody";
        let mixed = b"GET / HTTP/1.1\nHost: a\r\nX: 1\n\r\nbody";
        for wire in [&crlf[..], &lf[..], &mixed[..]] {
            let head = strict(wire).unwrap();
            assert_eq!(head.start, "GET / HTTP/1.1");
            assert_eq!(fields(&head), [("Host", "a"), ("X", "1")]);
        }
        let head = loose(crlf).unwrap();
        assert_eq!(head.start, "GET / HTTP/1.1");
        assert_eq!(fields(&head), [("Host", "a"), ("X", "1")]);

        // Loose: no CRLF, no line; the head never ends.
        assert!(matches!(loose(lf), Err(Error::Closed)));
        assert_eq!(head_end(lf, Rules::Loose), None);
        // Loose: a bare LF (and a bare CR) inside a line stays in it.
        let head = loose(b"GET / HTTP/1.1\r\nA: one\ntwo\rthree\r\n\r\n").unwrap();
        assert_eq!(fields(&head), [("A", "one\ntwo\rthree")]);
        // Strict: a CR that is not in front of the LF stays in its line,
        // where a value refuses it and the start line keeps it.
        assert!(matches!(
            strict(b"HTTP/1.1 200 OK\r\nA: one\rtwo\r\n\r\n"),
            Err(Error::ControlCharacter)
        ));
        assert_eq!(
            strict(b"HTTP/1.1 200\rOK\r\n\r\n").unwrap().start,
            "HTTP/1.1 200\rOK"
        );
        // Strict: only one CR goes with the line end.
        assert_eq!(strict(b"a\r\r\n\r\n").unwrap().start, "a\r");
    }

    /// Row 3. Strict: every byte is the character of its number. Loose:
    /// the head is UTF-8 or it is refused.
    #[test]
    fn bytes_are_latin1_when_strict_and_utf8_when_loose() {
        let latin = b"HTTP/1.1 200 \xd6K\r\nX-Name: Bj\xf6rn\r\n\r\n";
        let head = strict(latin).unwrap();
        assert_eq!(head.start, "HTTP/1.1 200 \u{d6}K");
        assert_eq!(head.header("x-name"), Some("Bj\u{f6}rn"));
        assert!(matches!(loose(latin), Err(Error::NotText)));
        // Not UTF-8 in a header line alone.
        assert!(matches!(
            loose(b"GET / HTTP/1.1\r\nX: \xff\r\n\r\n"),
            Err(Error::NotText)
        ));

        let utf8 = "GET /caf\u{e9} HTTP/1.1\r\nX-Name: Bj\u{f6}rn \u{2603}\r\n\r\n";
        let head = loose(utf8.as_bytes()).unwrap();
        assert_eq!(head.start, "GET /caf\u{e9} HTTP/1.1");
        assert_eq!(head.header("X-Name"), Some("Bj\u{f6}rn \u{2603}"));
        // The same bytes by the strict rules: two characters for each
        // UTF-8 pair, nothing refused.
        assert_eq!(
            strict(utf8.as_bytes()).unwrap().start,
            "GET /caf\u{c3}\u{a9} HTTP/1.1"
        );
    }

    /// Row 4. Strict hands an empty start line to its caller, whose
    /// start-line reading then says no; loose refuses it.
    #[test]
    fn an_empty_start_line_is_the_callers_when_strict_and_refused_when_loose() {
        let head = strict(b"\r\n\r\n").unwrap();
        assert_eq!(head.start, "");
        assert!(head.headers.is_empty());
        assert_eq!(head.status_line(Rules::Strict), None);
        assert_eq!(head.request_line(), None);
        assert!(matches!(loose(b"\r\n\r\n"), Err(Error::NoStartLine)));
        assert!(matches!(
            loose(b"\r\nHost: a\r\n\r\n"),
            Err(Error::NoStartLine)
        ));
    }

    /// Row 5. A request line is three words with one space between them.
    #[test]
    fn a_request_line_is_method_target_and_version() {
        assert_eq!(
            head_with("GET /cb?code=a HTTP/1.1").request_line(),
            Some(("GET", "/cb?code=a"))
        );
        // Any target that is not empty, and any HTTP/1.x.
        assert_eq!(
            head_with("OPTIONS * HTTP/1.0").request_line(),
            Some(("OPTIONS", "*"))
        );
        for start in [
            "",
            "GET",
            "GET /",
            "GET / HTTP/2",
            "GET  HTTP/1.1",
            " / HTTP/1.1",
            "GET / HTTP/1.1 x",
            "GET  / HTTP/1.1",
            "GET /\tHTTP/1.1",
            "HTTP/1.1 200 OK",
        ] {
            assert_eq!(head_with(start).request_line(), None, "{start:?}");
        }
    }

    /// Row 6. The strict status line and the loose one.
    #[test]
    fn a_status_line_by_the_strict_and_the_loose_rules() {
        let status = |start: &str, rules: Rules| head_with(start).status_line(rules);
        let line = |status: u16, http11: bool| Some(StatusLine { status, http11 });
        // Read alike by both.
        for (start, want) in [
            ("HTTP/1.1 200 OK", line(200, true)),
            ("HTTP/1.1 200", line(200, true)),
            ("HTTP/1.1 200 ", line(200, true)),
            ("HTTP/1.0 404 Not Found", line(404, false)),
            ("HTTP/1.1 599 Odd", line(599, true)),
            ("HTTP/1.1 100 Continue", line(100, true)),
        ] {
            for rules in BOTH {
                assert_eq!(status(start, rules), want, "{start:?} {rules:?}");
            }
        }
        // Refused by both.
        for start in [
            "",
            "HTTP/1.1",
            "HTTP/2 200",
            "SSH-2.0-OpenSSH_9.6",
            "HTTP/1.1 20 OK",
            "HTTP/1.1 2000 OK",
            "HTTP/1.1  200 OK",
            "HTTP/1.1 abc OK",
            "GET / HTTP/1.1",
        ] {
            for rules in BOTH {
                assert_eq!(status(start, rules), None, "{start:?} {rules:?}");
            }
        }
        // Strict refuses, loose reads: a status under 100 or over 599, a
        // sign in front of the digits, another 1.x version, text right
        // behind the version's digit.
        for (start, loosely) in [
            ("HTTP/1.1 099 Low", line(99, true)),
            ("HTTP/1.1 600 High", line(600, true)),
            ("HTTP/1.1 999", line(999, true)),
            ("HTTP/1.1 +12 Plus", line(12, true)),
            ("HTTP/1.9 200 OK", line(200, false)),
            ("HTTP/1.1x 200 OK", line(200, false)),
            ("HTTP/1. 200 OK", line(200, false)),
        ] {
            assert_eq!(status(start, Rules::Strict), None, "{start:?}");
            assert_eq!(status(start, Rules::Loose), loosely, "{start:?}");
        }
        // A tab is no space, and a character of several bytes does not
        // split.
        assert_eq!(status("HTTP/1.1 200\tOK", Rules::Strict), None);
        assert_eq!(status("HTTP/1.1 2\u{e9} OK", Rules::Strict), None);
        assert_eq!(status("HTTP/1.1 2\u{e9} OK", Rules::Loose), None);
    }

    /// Row 7. Strict: a name is token characters with the colon right
    /// behind. Loose: anything before the first colon, trimmed.
    #[test]
    fn a_field_name_is_a_token_when_strict_and_anything_when_loose() {
        let head = strict(b"HTTP/1.1 200 OK\r\nX-a_b.c~!#$%&'*+^`|9: v\r\n\r\n").unwrap();
        assert_eq!(fields(&head), [("X-a_b.c~!#$%&'*+^`|9", "v")]);
        for (bad, name) in [
            ("Bad Name: 1", "Bad Name"),
            ("Name : 1", "Name"),
            (": 1", ""),
            ("N\u{e4}me: 1", "N\u{e4}me"),
            ("(x): 1", "(x)"),
            ("a\"b: 1", "a\"b"),
        ] {
            let wire = format!("HTTP/1.1 200 OK\r\n{bad}\r\n\r\n");
            assert!(
                matches!(strict(wire.as_bytes()), Err(Error::FieldName)),
                "{bad:?}"
            );
            let head = loose(wire.as_bytes()).unwrap();
            assert_eq!(fields(&head), [(name, "1")], "{bad:?}");
        }
        // The name ends at the first colon; later colons are the value's.
        for rules in BOTH {
            let head = parse_head(b"GET / HTTP/1.1\r\nHost: [::1]:80\r\n\r\n", rules).unwrap();
            assert_eq!(fields(&head), [("Host", "[::1]:80")]);
        }
    }

    /// Row 8. A line without a colon is refused when strict and left out
    /// when loose.
    #[test]
    fn a_line_without_a_colon_is_refused_when_strict_and_left_out_when_loose() {
        let wire = b"HTTP/1.1 200 OK\r\nA: 1\r\nno colon here\r\nB: 2\r\n\r\n";
        assert!(matches!(strict(wire), Err(Error::NoColon)));
        assert_eq!(fields(&loose(wire).unwrap()), [("A", "1"), ("B", "2")]);
    }

    /// Row 9. Strict joins a folded line to the value before it and does
    /// not count it as a line; loose knows no folding.
    #[test]
    fn a_folded_line_joins_when_strict_and_stands_alone_when_loose() {
        let wire = b"HTTP/1.1 200 OK\r\nX-Folded: one\r\n\ttwo\r\n  three  \r\n \r\nB: 2\r\n\r\n";
        let head = strict(wire).unwrap();
        assert_eq!(fields(&head), [("X-Folded", "one two three"), ("B", "2")]);
        // Loose: the folded lines have no colon, so they are left out.
        assert_eq!(
            fields(&loose(wire).unwrap()),
            [("X-Folded", "one"), ("B", "2")]
        );
        // Loose: a folded line with a colon is a field of its own.
        let with_colon = b"HTTP/1.1 200 OK\r\nA: one\r\n  B: two\r\n\r\n";
        assert_eq!(
            fields(&loose(with_colon).unwrap()),
            [("A", "one"), ("B", "two")]
        );
        assert_eq!(fields(&strict(with_colon).unwrap()), [("A", "one B: two")]);
        // A folded line fills an empty value without a space in front.
        let head = strict(b"HTTP/1.1 200 OK\r\nA:\r\n one\r\n\r\n").unwrap();
        assert_eq!(fields(&head), [("A", "one")]);

        // Nothing to continue.
        let first = b"HTTP/1.1 200 OK\r\n folded first\r\n\r\n";
        assert!(matches!(strict(first), Err(Error::FoldedFirst)));
        assert!(loose(first).unwrap().headers.is_empty());
        // A control character in the continuation is refused like any
        // other.
        assert!(matches!(
            strict(b"HTTP/1.1 200 OK\r\nA: 1\r\n b\x00c\r\n\r\n"),
            Err(Error::ControlCharacter)
        ));
        // Folded lines are not header lines for the limit.
        let limits = Limits {
            headers: 1,
            ..Limits::default()
        };
        let one_line: &[u8] = b"HTTP/1.1 200 OK\r\nX-Folded: one\r\n\ttwo\r\n  three  \r\n\r\n";
        let head = read_head(&mut &*one_line, &limits, Rules::Strict).unwrap();
        assert_eq!(fields(&head), [("X-Folded", "one two three")]);
        assert!(matches!(
            read_head(&mut &wire[..], &limits, Rules::Strict),
            Err(Error::TooManyFields { limit: 1, .. })
        ));
    }

    /// Row 10. A control character in a value: refused when strict (the
    /// tab is none), kept when loose.
    #[test]
    fn a_control_character_in_a_value_is_refused_when_strict_and_kept_when_loose() {
        for control in [0x00u8, 0x01, 0x08, 0x0b, 0x0c, 0x0d, 0x1b, 0x1f, 0x7f] {
            let mut wire = b"HTTP/1.1 200 OK\r\nA: b".to_vec();
            wire.push(control);
            wire.extend_from_slice(b"c\r\n\r\n");
            assert!(
                matches!(strict(&wire), Err(Error::ControlCharacter)),
                "{control:#04x}"
            );
            let kept = format!("b{}c", char::from(control));
            assert_eq!(
                loose(&wire).unwrap().header("A"),
                Some(kept.as_str()),
                "{control:#04x}"
            );
        }
        let tab = b"HTTP/1.1 200 OK\r\nA: b\tc\r\n\r\n";
        assert_eq!(strict(tab).unwrap().header("A"), Some("b\tc"));
        assert_eq!(loose(tab).unwrap().header("A"), Some("b\tc"));
    }

    /// Row 11. Strict trims spaces and tabs; loose trims every Unicode
    /// white space.
    #[test]
    fn a_value_is_trimmed_of_blanks_when_strict_and_of_white_space_when_loose() {
        for rules in BOTH {
            let head = parse_head(
                b"GET / HTTP/1.1\r\nA: \t b c \t \r\nB:d\r\nC:\r\n\r\n",
                rules,
            );
            assert_eq!(
                fields(&head.unwrap()),
                [("A", "b c"), ("B", "d"), ("C", "")],
                "{rules:?}"
            );
        }
        // A no-break space (U+00A0) at the ends: white space to the loose
        // rules, a character like any other to the strict ones (which see
        // its two UTF-8 bytes as two characters).
        let wire = "GET / HTTP/1.1\r\nA: \u{a0}b\u{a0}\r\n\r\n";
        assert_eq!(loose(wire.as_bytes()).unwrap().header("A"), Some("b"));
        assert_eq!(
            strict(wire.as_bytes()).unwrap().header("A"),
            Some("\u{c2}\u{a0}b\u{c2}\u{a0}")
        );
        // Loose trims a name the same way.
        let head = loose(b"GET / HTTP/1.1\r\n\tX-A \x0b:  b \r\n\r\n").unwrap();
        assert_eq!(fields(&head), [("X-A", "b")]);
    }

    /// Row 12. A name that comes twice is kept twice, in order, and a
    /// lookup gives the first whatever the case.
    #[test]
    fn a_repeated_name_is_kept_in_order_and_the_first_is_found() {
        for rules in BOTH {
            let head = parse_head(
                b"HTTP/1.1 401 No\r\nWWW-Authenticate: one\r\nX: y\r\nwww-authenticate: two\r\n\r\n",
                rules,
            )
            .unwrap();
            assert_eq!(
                fields(&head),
                [
                    ("WWW-Authenticate", "one"),
                    ("X", "y"),
                    ("www-authenticate", "two")
                ]
            );
            assert_eq!(head.header("WWW-AUTHENTICATE"), Some("one"));
            assert_eq!(head.header("x"), Some("y"));
            assert_eq!(head.header("missing"), None);
        }
    }

    /// Row 13. `Content-Length`: strict looks at every line and item and
    /// takes digits alone; loose takes the first line as Rust reads a
    /// number.
    #[test]
    fn content_length_is_compared_when_strict_and_the_first_when_loose() {
        let length =
            |headers: &[(&str, &str)], rules: Rules| head_of(headers).content_length(rules);
        for rules in BOTH {
            assert!(matches!(length(&[], rules), Ok(None)));
            assert!(matches!(
                length(&[("content-length", "12")], rules),
                Ok(Some(12))
            ));
            assert!(matches!(
                length(&[("Content-Length", "0")], rules),
                Ok(Some(0))
            ));
            for bad in ["x", "-1", "1e3", "1 2", "0x10", "18446744073709551616"] {
                assert!(
                    matches!(
                        length(&[("Content-Length", bad)], rules),
                        Err(Error::LengthNotANumber)
                    ),
                    "{bad:?} {rules:?}"
                );
            }
        }
        // A line without a value: no length named to the strict rules (an
        // empty list), not a number to the loose ones.
        let empty = [("Content-Length", "")];
        assert!(matches!(length(&empty, Rules::Strict), Ok(None)));
        assert!(matches!(
            length(&empty, Rules::Loose),
            Err(Error::LengthNotANumber)
        ));
        // The same length twice is one length; two different ones are
        // refused by the strict rules, and the loose ones never look at the
        // second.
        let same = [("Content-Length", "2"), ("Content-Length", "2")];
        assert!(matches!(length(&same, Rules::Strict), Ok(Some(2))));
        let list = [("Content-Length", "2, 2")];
        assert!(matches!(length(&list, Rules::Strict), Ok(Some(2))));
        assert!(matches!(
            length(&list, Rules::Loose),
            Err(Error::LengthNotANumber)
        ));
        for differ in [
            &[("Content-Length", "1"), ("Content-Length", "2")][..],
            &[("Content-Length", "1, 2")][..],
            &[("Content-Length", "5"), ("content-length", "05")][..],
            &[("Content-Length", "5"), ("Content-Length", "x")][..],
        ] {
            assert!(matches!(
                length(differ, Rules::Strict),
                Err(Error::TwoLengths)
            ));
        }
        assert!(matches!(
            length(
                &[("Content-Length", "1"), ("Content-Length", "2")],
                Rules::Loose
            ),
            Ok(Some(1))
        ));
        // A sign: a number to Rust, not to the strict rules.
        let plus = [("Content-Length", "+5")];
        assert!(matches!(
            length(&plus, Rules::Strict),
            Err(Error::LengthNotANumber)
        ));
        assert!(matches!(length(&plus, Rules::Loose), Ok(Some(5))));
        // Twenty digits are refused by the strict rules whatever they
        // say; nineteen pass.
        assert!(matches!(
            length(&[("Content-Length", "00000000000000000001")], Rules::Strict),
            Err(Error::LengthNotANumber)
        ));
        assert!(matches!(
            length(&[("Content-Length", "0000000000000000001")], Rules::Strict),
            Ok(Some(1))
        ));
        assert!(matches!(
            length(&[("Content-Length", "9999999999999999999")], Rules::Strict),
            Ok(Some(9_999_999_999_999_999_999))
        ));
        // Loose trims white space the head reading left (a no-break space
        // read by the strict rules is one).
        assert!(matches!(
            length(&[("Content-Length", "7\u{a0}")], Rules::Loose),
            Ok(Some(7))
        ));
    }

    /// Row 14. `Transfer-Encoding`: `chunked` alone, in any case, gives
    /// chunks; anything else is refused with the list as it was sent.
    #[test]
    fn a_transfer_coding_other_than_chunked_is_refused() {
        for chunked in ["chunked", "Chunked", "CHUNKED", " chunked ,"] {
            let head = head_of(&[("Transfer-Encoding", chunked)]);
            assert_eq!(
                plan("GET", OK11, &head).unwrap(),
                Plan {
                    framing: Framing::Chunked,
                    keep_alive: true
                },
                "{chunked:?}"
            );
        }
        for (headers, shown) in [
            (
                &[("Transfer-Encoding", "gzip, chunked")][..],
                "gzip, chunked",
            ),
            (&[("Transfer-Encoding", "gzip")][..], "gzip"),
            (
                &[
                    ("Transfer-Encoding", "chunked"),
                    ("transfer-encoding", "chunked"),
                ][..],
                "chunked, chunked",
            ),
            (&[("Transfer-Encoding", "identity")][..], "identity"),
        ] {
            match plan("GET", OK11, &head_of(headers)) {
                Err(Error::Coding(sent)) => assert_eq!(sent, shown),
                other => panic!("{shown}: {other:?}"),
            }
        }
        // An answer without a body is not asked how its body is coded.
        let head = head_of(&[("Transfer-Encoding", "gzip")]);
        assert_eq!(plan("HEAD", OK11, &head).unwrap().framing, Framing::None);
        // An empty Transfer-Encoding names no coding.
        let head = head_of(&[("Transfer-Encoding", " , "), ("Content-Length", "3")]);
        assert_eq!(
            plan("GET", OK11, &head).unwrap().framing,
            Framing::Length(3)
        );
    }

    /// Row 15. Chunks beside a length: the chunks win and the connection
    /// is not kept.
    #[test]
    fn chunks_win_over_a_length_and_end_the_connection() {
        let wire = b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\nTransfer-Encoding: Chunked\r\n\r\n\
                     1\r\na\r\n0\r\n\r\n";
        let (body, plan) = answer(wire, "GET", &Limits::default()).unwrap();
        assert_eq!(body, b"a");
        assert_eq!(
            plan,
            Plan {
                framing: Framing::Chunked,
                keep_alive: false
            }
        );
        // A length that is no number is refused even though the chunks
        // would win.
        let head = head_of(&[("Content-Length", "x"), ("Transfer-Encoding", "chunked")]);
        assert!(matches!(
            plan_of("GET", &head),
            Err(Error::LengthNotANumber)
        ));
    }

    fn plan_of(method: &str, head: &Head) -> Result<Plan, Error> {
        plan(method, OK11, head)
    }

    /// Row 16. Chunk sizes are hex, extensions are dropped, and broken
    /// chunk framing is named.
    #[test]
    fn chunk_sizes_are_hex_and_extensions_are_dropped() {
        let read = |wire: &[u8]| {
            let mut reader = wire;
            let mut body = Vec::new();
            read_chunked(&mut reader, &Limits::default(), &mut body).map(|()| (body, reader.len()))
        };
        // Sizes in hex of either case, an extension with a quoted
        // semicolon, blanks around the size, a last chunk written "000",
        // bare LF line ends; the bytes behind the body are left alone.
        let wire = b"4\r\nWiki\r\n6;note=\"a;b\"\r\npedia \r\n E \r\nin \r\n\r\nchunks.\n\
                     a\n0123456789\r\n000;last\r\n\r\nNEXT";
        let (body, left) = read(wire).unwrap();
        assert_eq!(body, b"Wikipedia in \r\n\r\nchunks.0123456789");
        assert_eq!(left, 4, "the reader stands behind the body");
        // Appended to what the body already holds.
        let mut reader: &[u8] = b"1\r\nb\r\n0\r\n\r\n";
        let mut body = b"a".to_vec();
        read_chunked(&mut reader, &Limits::default(), &mut body).unwrap();
        assert_eq!(body, b"ab");

        for bad in [
            &b"xyz\r\n"[..],
            b"\r\n",
            b";ext\r\n",
            b"-1\r\n",
            b"0x1\r\n",
            b"1 2\r\n",
            // Seventeen digits.
            b"11111111111111111\r\n",
        ] {
            assert!(matches!(read(bad), Err(Error::ChunkSize)), "{bad:?}");
        }
        // Sixteen digits are a size (here: far more than the body may be).
        assert!(matches!(
            read(b"ffffffffffffffff\r\n"),
            Err(Error::BodyTooLarge { .. })
        ));
        assert!(matches!(
            read(b"2\r\nabc\r\n0\r\n\r\n"),
            Err(Error::ChunkOverrun)
        ));
        // A chunked body that stops early is an error at every cut, never
        // a shorter body.
        for cut in 0..wire.len() - 4 {
            assert!(
                matches!(read(&wire[..cut]), Err(Error::Closed)),
                "cut at {cut}"
            );
        }
    }

    /// Row 17. Trailer lines are read by the strict rules and dropped.
    #[test]
    fn trailers_are_read_by_the_strict_rules_and_dropped() {
        let read = |wire: &[u8], limits: &Limits| {
            let mut reader = wire;
            let mut body = Vec::new();
            read_chunked(&mut reader, limits, &mut body).map(|()| (body, reader.len()))
        };
        let limits = Limits::default();
        let (body, left) = read(
            b"1\r\na\r\n0\r\nExpires: never\r\nX: y\r\n z\r\n\r\nNEXT",
            &limits,
        )
        .unwrap();
        assert_eq!(body, b"a");
        assert_eq!(left, 4);
        assert!(matches!(
            read(b"0\r\nno colon\r\n\r\n", &limits),
            Err(Error::NoColon)
        ));
        assert!(matches!(
            read(b"0\r\nBad Name: 1\r\n\r\n", &limits),
            Err(Error::FieldName)
        ));
        assert!(matches!(
            read(b"0\r\n folded\r\n\r\n", &limits),
            Err(Error::FoldedFirst)
        ));
        assert!(matches!(
            read(b"0\r\nA: \x00\r\n\r\n", &limits),
            Err(Error::ControlCharacter)
        ));
        // A trailer without its empty line is not a whole body.
        assert!(matches!(
            read(b"0\r\nA: 1\r\n", &limits),
            Err(Error::Closed)
        ));
    }

    /// Row 18. Which answers have a body, how it ends, and whether the
    /// connection stays.
    #[test]
    fn body_framing_and_keeping_the_connection() {
        let read = |wire: &str, method: &str| {
            let (body, plan) = answer(wire.as_bytes(), method, &Limits::default()).unwrap();
            (body, plan.framing, plan.keep_alive)
        };
        // No body: an answer to HEAD, 1xx, 204 and 304, whatever is named.
        for (wire, method) in [
            ("HTTP/1.1 204 No Content\r\n\r\nNEXT", "POST"),
            (
                "HTTP/1.1 304 Not Modified\r\nContent-Length: 5\r\n\r\nNEXT",
                "GET",
            ),
            ("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nNEXT", "HEAD"),
            ("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nNEXT", "head"),
            (
                "HTTP/1.1 101 Switching Protocols\r\nContent-Length: 5\r\n\r\nNEXT",
                "GET",
            ),
            (
                "HTTP/1.1 204 No Content\r\nTransfer-Encoding: chunked\r\n\r\nNEXT",
                "GET",
            ),
        ] {
            assert_eq!(read(wire, method), (vec![], Framing::None, true), "{wire}");
        }
        // A length: exactly that many bytes.
        assert_eq!(
            read("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nabNEXT", "GET"),
            (b"ab".to_vec(), Framing::Length(2), true)
        );
        assert_eq!(
            read("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\nNEXT", "GET"),
            (vec![], Framing::Length(0), true)
        );
        // Neither a length nor chunks: to the end of the connection, which
        // then is of no more use.
        assert_eq!(
            read("HTTP/1.1 200 OK\r\n\r\nall of it", "GET"),
            (b"all of it".to_vec(), Framing::ToClose, false)
        );
        // "Connection: close" and HTTP/1.0 end the connection; HTTP/1.0
        // keeps it only when it says so. The words are a comma list in any
        // case, over every Connection line.
        assert!(
            !read(
                "HTTP/1.1 200 OK\r\nConnection: Close\r\nContent-Length: 1\r\n\r\na",
                "GET"
            )
            .2
        );
        assert!(
            !read(
                "HTTP/1.1 200 OK\r\nConnection: x\r\nConnection: y, CLOSE\r\nContent-Length: 1\r\n\r\na",
                "GET"
            )
            .2
        );
        assert!(!read("HTTP/1.0 200 OK\r\nContent-Length: 1\r\n\r\na", "GET").2);
        assert!(
            read(
                "HTTP/1.0 200 OK\r\nConnection: Keep-Alive\r\nContent-Length: 1\r\n\r\na",
                "GET"
            )
            .2
        );
        // A body that has a length and stops early is not a shorter body.
        assert!(matches!(
            answer(
                b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nab",
                "GET",
                &Limits::default()
            ),
            Err(Error::Closed)
        ));
    }

    // ---- The limits, each at its boundary ------------------------------------

    /// Row 19. The head: read at the limit, refused one byte over, by
    /// either rules; a head that never ends is cut off at the limit.
    #[test]
    fn the_head_limit_holds_to_the_byte() {
        // 17 bytes of start line, 2 of empty line, the rest one header.
        let sized_head = |total: usize| {
            let filler = "x".repeat(total - 17 - 2 - "X-Fill: \r\n".len());
            format!("HTTP/1.1 204 OK\r\nX-Fill: {filler}\r\n\r\n")
        };
        assert_eq!(sized_head(200).len(), 200);
        for rules in BOTH {
            for limit in [200usize, 64] {
                let limits = Limits {
                    head_bytes: limit,
                    ..Limits::default()
                };
                let read = |wire: &str| read_head(&mut wire.as_bytes(), &limits, rules);
                assert_eq!(read(&sized_head(limit)).unwrap().headers.len(), 1);
                match read(&sized_head(limit + 1)) {
                    Err(Error::TooLong {
                        part: Part::Head,
                        limit: named,
                    }) => assert_eq!(named, limit),
                    other => panic!("{limit} {rules:?}: {other:?}"),
                }
                let endless = format!("HTTP/1.1 200 OK\r\nX: {}", "y".repeat(100_000));
                assert!(matches!(
                    read(&endless),
                    Err(Error::TooLong {
                        part: Part::Head,
                        ..
                    })
                ));
            }
        }
        // A head cut short of its end below the limit is closed, not too
        // long; at the limit without its last byte it is closed too.
        let limits = Limits {
            head_bytes: 200,
            ..Limits::default()
        };
        let whole = sized_head(200);
        assert!(matches!(
            read_head(&mut &whole.as_bytes()[..199], &limits, Rules::Strict),
            Err(Error::Closed)
        ));
        // With bare LF every line is a byte shorter: the limit counts the
        // bytes that came, not the bytes CRLF would have had.
        let lf = whole.replace("\r\n", "\n");
        let limits = Limits {
            head_bytes: lf.len(),
            ..Limits::default()
        };
        assert!(read_head(&mut lf.as_bytes(), &limits, Rules::Strict).is_ok());
        let limits = Limits {
            head_bytes: lf.len() - 1,
            ..Limits::default()
        };
        assert!(matches!(
            read_head(&mut lf.as_bytes(), &limits, Rules::Strict),
            Err(Error::TooLong { .. })
        ));
    }

    /// Row 19. The number of header lines: read at the limit, refused one
    /// over.
    #[test]
    fn the_header_count_limit_holds_to_the_line() {
        let limits = Limits {
            headers: 3,
            ..Limits::default()
        };
        let three = b"HTTP/1.1 204 OK\r\nA: 1\r\nB: 2\r\nC: 3\r\n\r\n";
        let four = b"HTTP/1.1 204 OK\r\nA: 1\r\nB: 2\r\nC: 3\r\nD: 4\r\n\r\n";
        assert_eq!(
            read_head(&mut &three[..], &limits, Rules::Strict)
                .unwrap()
                .headers
                .len(),
            3
        );
        assert!(matches!(
            read_head(&mut &four[..], &limits, Rules::Strict),
            Err(Error::TooManyFields {
                part: Part::Head,
                limit: 3
            })
        ));
        // The count is looked at before the line: a fourth line that is
        // broken is one line too many, not a broken line.
        let fourth_broken = b"HTTP/1.1 204 OK\r\nA: 1\r\nB: 2\r\nC: 3\r\nno colon\r\n\r\n";
        assert!(matches!(
            read_head(&mut &fourth_broken[..], &limits, Rules::Strict),
            Err(Error::TooManyFields { .. })
        ));
        // The loose rules count no lines: their callers bound the bytes.
        assert_eq!(
            read_head(&mut &four[..], &limits, Rules::Loose)
                .unwrap()
                .headers
                .len(),
            4
        );
        // None allowed: a head without header lines still reads.
        let none = Limits {
            headers: 0,
            ..Limits::default()
        };
        assert!(read_head(&mut &b"HTTP/1.1 204 OK\r\n\r\n"[..], &none, Rules::Strict).is_ok());
        assert!(matches!(
            read_head(&mut &three[..], &none, Rules::Strict),
            Err(Error::TooManyFields { limit: 0, .. })
        ));
    }

    /// Row 19. The body, by each of the three framings: read at the
    /// limit, refused one byte over.
    #[test]
    fn the_body_limit_holds_to_the_byte_by_each_framing() {
        let limits = Limits {
            body_bytes: 10,
            ..Limits::default()
        };
        let too_large = |result: Result<(Vec<u8>, Plan), Error>| match result {
            Err(Error::BodyTooLarge { limit }) => limit == 10,
            _ => false,
        };
        let by_length = |n: usize| {
            format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {n}\r\n\r\n{}",
                "b".repeat(n)
            )
        };
        assert_eq!(
            answer(by_length(10).as_bytes(), "GET", &limits)
                .unwrap()
                .0
                .len(),
            10
        );
        assert!(too_large(answer(by_length(11).as_bytes(), "GET", &limits)));
        // A length that only claims to be huge is refused before any read.
        let claim = b"HTTP/1.1 200 OK\r\nContent-Length: 9999999999999999999\r\n\r\n";
        assert!(too_large(answer(claim, "GET", &limits)));

        let chunked = |sizes: &[usize]| {
            let mut text = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_string();
            for size in sizes {
                text.push_str(&format!("{size:x}\r\n{}\r\n", "c".repeat(*size)));
            }
            text.push_str("0\r\n\r\n");
            text
        };
        assert_eq!(
            answer(chunked(&[6, 4]).as_bytes(), "GET", &limits)
                .unwrap()
                .0
                .len(),
            10
        );
        assert_eq!(
            answer(chunked(&[10]).as_bytes(), "GET", &limits)
                .unwrap()
                .0
                .len(),
            10
        );
        assert!(too_large(answer(
            chunked(&[6, 5]).as_bytes(),
            "GET",
            &limits
        )));
        assert!(too_large(answer(chunked(&[11]).as_bytes(), "GET", &limits)));

        let to_close = |n: usize| format!("HTTP/1.1 200 OK\r\n\r\n{}", "d".repeat(n));
        assert_eq!(
            answer(to_close(10).as_bytes(), "GET", &limits)
                .unwrap()
                .0
                .len(),
            10
        );
        assert!(too_large(answer(to_close(11).as_bytes(), "GET", &limits)));
        // An endless body is cut off one byte past the limit, not read on.
        let mut endless = io::repeat(b'e');
        let mut reader = BufReader::new(&mut endless);
        assert!(matches!(
            read_body(&mut reader, Framing::ToClose, &limits),
            Err(Error::BodyTooLarge { limit: 10 })
        ));
        // No body allowed at all: an empty one still reads.
        let none = Limits {
            body_bytes: 0,
            ..Limits::default()
        };
        assert!(answer(by_length(0).as_bytes(), "GET", &none).is_ok());
        assert!(answer(chunked(&[]).as_bytes(), "GET", &none).is_ok());
        assert!(answer(to_close(0).as_bytes(), "GET", &none).is_ok());
        assert!(matches!(
            answer(by_length(1).as_bytes(), "GET", &none),
            Err(Error::BodyTooLarge { limit: 0 })
        ));
    }

    /// Row 19. The lines of a chunked body: the size line and the line
    /// end behind a chunk at [`MAX_CHUNK_LINE`], the trailer at the head's
    /// limits.
    #[test]
    fn the_chunk_line_and_trailer_limits_hold_to_the_byte() {
        let read = |wire: &str, limits: &Limits| {
            let mut reader = wire.as_bytes();
            let mut body = Vec::new();
            read_chunked(&mut reader, limits, &mut body).map(|()| body)
        };
        let limits = Limits::default();
        // "1;" + extension + CRLF is the size line.
        let size_line =
            |total: usize| format!("1;{}\r\nz\r\n0\r\n\r\n", "e".repeat(total - "1;\r\n".len()));
        assert_eq!(read(&size_line(MAX_CHUNK_LINE), &limits).unwrap(), b"z");
        assert!(matches!(
            read(&size_line(MAX_CHUNK_LINE + 1), &limits),
            Err(Error::TooLong {
                part: Part::ChunkSize,
                limit: MAX_CHUNK_LINE
            })
        ));
        // The line end behind a chunk. Data that runs on behind its size
        // is an overrun while its line, line end included, fits the limit,
        // and a line too long one byte over.
        let run_on =
            |total: usize| format!("1\r\nz{}\r\n0\r\n\r\n", "z".repeat(total - "\r\n".len()));
        assert!(matches!(
            read(&run_on(MAX_CHUNK_LINE), &limits),
            Err(Error::ChunkOverrun)
        ));
        assert!(matches!(
            read(&run_on(MAX_CHUNK_LINE + 1), &limits),
            Err(Error::TooLong {
                part: Part::ChunkEnd,
                limit: MAX_CHUNK_LINE
            })
        ));
        // The same with bare LF: the limit counts the bytes that came.
        let run_on_lf = |total: usize| format!("1\nz{}\n0\n\n", "z".repeat(total - "\n".len()));
        assert!(matches!(
            read(&run_on_lf(MAX_CHUNK_LINE), &limits),
            Err(Error::ChunkOverrun)
        ));
        assert!(matches!(
            read(&run_on_lf(MAX_CHUNK_LINE + 1), &limits),
            Err(Error::TooLong {
                part: Part::ChunkEnd,
                limit: MAX_CHUNK_LINE
            })
        ));
        // Without a line end in reach at all.
        let overrun = format!("1\r\nz{}", "z".repeat(5000));
        assert!(matches!(
            read(&overrun, &limits),
            Err(Error::TooLong {
                part: Part::ChunkEnd,
                limit: MAX_CHUNK_LINE
            })
        ));

        // The trailer: bytes, then lines.
        let small = Limits {
            head_bytes: 50,
            headers: 2,
            ..Limits::default()
        };
        // "T: " + filler + CRLF, then the empty line.
        let trailer = |total: usize| {
            format!(
                "0\r\nT: {}\r\n\r\n",
                "t".repeat(total - "T: \r\n".len() - 2)
            )
        };
        assert!(read(&trailer(50), &small).is_ok());
        assert!(matches!(
            read(&trailer(51), &small),
            Err(Error::TooLong {
                part: Part::Trailer,
                limit: 50
            })
        ));
        assert!(read("0\r\nA: 1\r\nB: 2\r\n\r\n", &small).is_ok());
        assert!(matches!(
            read("0\r\nA: 1\r\nB: 2\r\nC: 3\r\n\r\n", &small),
            Err(Error::TooManyFields {
                part: Part::Trailer,
                limit: 2
            })
        ));
    }

    // ---- Cut anywhere --------------------------------------------------------

    const HEADS: [&[u8]; 4] = [
        b"HTTP/1.1 401 Unauthorized\r\n\
          WWW-Authenticate: Digest realm=\"validusers@robapi.abb\", nonce=\"abc\", qop=\"auth\"\r\n\
          Set-Cookie: ABBCX=1; path=/\r\n\
          Content-Length: 12\r\n\r\n",
        b"GET /cb?code=c%2F1&state=st-1 HTTP/1.1\r\nHost: 127.0.0.1:49152\r\nAccept: */*\r\n\r\n",
        b"POST /token HTTP/1.1\r\nContent-Type: application/x-www-form-urlencoded\r\n\
          Content-Length: 5\r\n\r\n",
        b"HTTP/1.1 204 No Content\r\n\r\n",
    ];

    /// A head reads the same wherever the network cuts it in two, and one
    /// byte at a time; the reader takes nothing behind it.
    #[test]
    fn a_head_split_at_every_byte_reads_the_same() {
        for rules in BOTH {
            for wire in HEADS {
                let want = parse_head(wire, rules).unwrap();
                let mut both = wire.to_vec();
                both.extend_from_slice(b"BODY and more");
                let check = |pieces: Vec<&[u8]>, what: &str| {
                    let mut reader = Pieces::of(pieces);
                    let head = read_head(&mut reader, &Limits::default(), rules)
                        .unwrap_or_else(|e| panic!("{what} {rules:?}: {e:?}"));
                    assert_eq!(head, want, "{what} {rules:?}");
                    let mut rest = Vec::new();
                    reader.read_to_end(&mut rest).unwrap();
                    assert_eq!(rest, b"BODY and more", "{what} {rules:?}");
                };
                for cut in 0..=both.len() {
                    check(vec![&both[..cut], &both[cut..]], &format!("cut at {cut}"));
                }
                check(both.chunks(1).collect(), "one byte at a time");
                check(both.chunks(3).collect(), "three bytes at a time");
            }
        }
        // The same for a head with bare LF and a folded line, which only
        // the strict rules read.
        let wire: &[u8] = b"HTTP/1.1 200 OK\nX-Folded: one\n\ttwo\r\nContent-Length: 1\n\nx";
        for cut in 0..=wire.len() {
            let mut reader = Pieces::of(vec![&wire[..cut], &wire[cut..]]);
            let head = read_head(&mut reader, &Limits::default(), Rules::Strict).unwrap();
            assert_eq!(
                fields(&head),
                [("X-Folded", "one two"), ("Content-Length", "1")],
                "cut at {cut}"
            );
            let mut rest = Vec::new();
            reader.read_to_end(&mut rest).unwrap();
            assert_eq!(rest, b"x");
        }
    }

    /// Row 20. A head cut anywhere before its end is `Closed`, never a
    /// shorter head, by either rules.
    #[test]
    fn a_head_cut_short_is_closed_and_never_a_shorter_head() {
        for rules in BOTH {
            for wire in HEADS {
                for cut in 0..wire.len() {
                    assert!(
                        matches!(
                            read_head(&mut &wire[..cut], &Limits::default(), rules),
                            Err(Error::Closed)
                        ),
                        "cut at {cut} {rules:?}"
                    );
                    assert_eq!(
                        head_end(&wire[..cut], rules),
                        None,
                        "cut at {cut} {rules:?}"
                    );
                }
                assert_eq!(head_end(wire, rules), Some(wire.len()));
            }
        }
    }

    /// A chunked body whose size lines, data, extensions and trailer are
    /// cut across reads reads the same: at every single cut, and a byte at
    /// a time. The bytes behind it are left for the next message.
    #[test]
    fn a_chunk_size_line_split_across_reads_reads_the_same() {
        let wire: &[u8] = b"1a;name=\"v;w\"\r\nabcdefghijklmnopqrstuvwxyz\r\n\
                            4\r\nWiki\r\n\
                            000\r\nExpires: never\r\n\r\nNEXT";
        let want = b"abcdefghijklmnopqrstuvwxyzWiki";
        let check = |pieces: Vec<&[u8]>, what: &str| {
            // A small buffer, so that a line also crosses the reader's own
            // refills.
            let mut reader = BufReader::with_capacity(5, Pieces { pieces, next: 0 });
            let mut body = Vec::new();
            read_chunked(&mut reader, &Limits::default(), &mut body)
                .unwrap_or_else(|e| panic!("{what}: {e:?}"));
            assert_eq!(body, want, "{what}");
            let mut rest = Vec::new();
            reader.read_to_end(&mut rest).unwrap();
            assert_eq!(rest, b"NEXT", "{what}");
        };
        for cut in 0..=wire.len() {
            check(vec![&wire[..cut], &wire[cut..]], &format!("cut at {cut}"));
        }
        // The size line "1a;name=..." cut inside its digits, in front of
        // its CR, and between its CR and LF.
        assert_eq!(&wire[13..15], b"\r\n");
        check(vec![&wire[..1], &wire[1..]], "inside the size");
        check(vec![&wire[..13], &wire[13..]], "in front of the CR");
        check(vec![&wire[..14], &wire[14..]], "between CR and LF");
        check(wire.chunks(1).collect(), "one byte at a time");
    }

    // ---- The rest ------------------------------------------------------------

    /// Where the reader's own line reading finds the end of a head: behind
    /// the first empty line after the start line. What a line holds plays no
    /// part.
    fn lines_stop_at(bytes: &[u8], rules: Rules) -> Option<usize> {
        let mut reader = bytes;
        let mut budget = Budget::new(usize::MAX, Part::Head);
        read_line(&mut reader, &mut budget, rules).ok()?;
        loop {
            if read_line(&mut reader, &mut budget, rules).ok()?.is_empty() {
                return Some(bytes.len() - reader.len());
            }
        }
    }

    /// `head_end` stands where the reader stops, by either rules, and by
    /// the loose rules that is just behind the first `\r\n\r\n`.
    #[test]
    fn head_end_is_where_the_reader_stops() {
        let samples: [&[u8]; 12] = [
            b"GET / HTTP/1.1\r\nHost: x\r\n\r\nbody",
            b"GET / HTTP/1.1\r\nHost: x\r\n",
            b"\r\n\r\n",
            b"\r\nA: b\r\n\r\nrest",
            b"\n\n",
            b"a\n\nrest",
            b"a\r\n\nrest",
            b"a\n\r\nrest",
            b"a\r\n\r\r\n\r\nrest",
            b"a\r\r\n\r\nrest",
            b"",
            b"\r\n",
        ];
        for bytes in samples {
            // Loose: the first CRLF CRLF, as the reader this replaced
            // searched for it.
            let searched = bytes
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|at| at + 4);
            assert_eq!(head_end(bytes, Rules::Loose), searched, "{bytes:?}");
            for rules in BOTH {
                assert_eq!(
                    head_end(bytes, rules),
                    lines_stop_at(bytes, rules),
                    "{bytes:?} {rules:?}"
                );
            }
        }
        assert_eq!(
            head_end(b"GET / HTTP/1.1\r\nHost: x\r\n\r\nbody", Rules::Loose),
            Some(27)
        );
        assert_eq!(head_end(b"a\n\nrest", Rules::Strict), Some(3));
        assert_eq!(head_end(b"a\n\nrest", Rules::Loose), None);
    }

    /// `parse_head` reads a head in memory without a limit and does not
    /// look behind it.
    #[test]
    fn a_head_in_memory_is_read_without_a_limit() {
        let mut wire = b"POST /token HTTP/1.1\r\n".to_vec();
        for n in 0..500 {
            wire.extend_from_slice(format!("X-{n}: {}\r\n", "v".repeat(300)).as_bytes());
        }
        wire.extend_from_slice(b"\r\n\xff\xfe not a head");
        for rules in BOTH {
            let head = parse_head(&wire, rules).unwrap();
            assert_eq!(head.request_line(), Some(("POST", "/token")));
            assert_eq!(head.headers.len(), 500);
        }
        // The same head is too much for the default limits of a reader.
        assert!(matches!(
            read_head(&mut &wire[..], &Limits::default(), Rules::Strict),
            Err(Error::TooManyFields { .. } | Error::TooLong { .. })
        ));
        assert!(matches!(
            parse_head(b"GET / HTTP/1.1\r\nHost: x\r\n", Rules::Strict),
            Err(Error::Closed)
        ));
    }

    /// A reader that fails is reported as it failed, and a wait that ran
    /// out is among these.
    #[test]
    fn a_failing_reader_is_an_io_error() {
        struct Failing(bool);
        impl Read for Failing {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.0 {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                self.0 = true;
                let start = b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nab";
                buf[..start.len()].copy_from_slice(start);
                Ok(start.len())
            }
        }
        let timed_out =
            |error: Error| matches!(error, Error::Io(e) if e.kind() == io::ErrorKind::TimedOut);
        let mut reader = BufReader::new(Failing(true));
        assert!(timed_out(
            read_head(&mut reader, &Limits::default(), Rules::Strict).unwrap_err()
        ));
        // The head arrives, the body does not.
        let mut reader = BufReader::new(Failing(false));
        let head = read_head(&mut reader, &Limits::default(), Rules::Strict).unwrap();
        assert_eq!(head.header("Content-Length"), Some("4"));
        assert!(timed_out(
            read_body(&mut reader, Framing::Length(4), &Limits::default()).unwrap_err()
        ));
        let mut reader = BufReader::new(Failing(true));
        let mut body = Vec::new();
        assert!(timed_out(
            read_chunked(&mut reader, &Limits::default(), &mut body).unwrap_err()
        ));
        let mut reader = BufReader::new(Failing(true));
        assert!(timed_out(
            read_body(&mut reader, Framing::ToClose, &Limits::default()).unwrap_err()
        ));
    }

    /// A read interrupted by a signal is tried again, as std's `read_line`
    /// does, in every line: the start line, the header lines, a chunk-size
    /// line and a trailer, by all three rule sets.
    #[test]
    fn an_interrupted_read_is_tried_again() {
        /// Hands out one byte per read, with an interruption before each.
        struct Interrupting<'a> {
            bytes: &'a [u8],
            interrupt: bool,
        }
        impl Read for Interrupting<'_> {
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
        let interrupting = |bytes| {
            BufReader::new(Interrupting {
                bytes,
                interrupt: false,
            })
        };
        let raw = b"POST /mcp HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n\
                    2;x=y\r\n{}\r\n0\r\nT: 1\r\n\r\nnext";
        for rules in [Rules::Strict, Rules::Loose, Rules::LooseLf] {
            let mut reader = interrupting(raw);
            let head = read_head(&mut reader, &Limits::default(), rules).unwrap();
            assert_eq!(head.start, "POST /mcp HTTP/1.1", "{rules:?}");
            assert_eq!(head.header("host"), Some("a"), "{rules:?}");
            let body = read_body(&mut reader, Framing::Chunked, &Limits::default()).unwrap();
            assert_eq!(body, b"{}", "{rules:?}");
            let mut rest = Vec::new();
            reader.read_to_end(&mut rest).unwrap();
            assert_eq!(rest, b"next", "{rules:?}");
            // The start line and the header lines read alone.
            let mut reader = interrupting(raw);
            let start = read_start_line(&mut reader, &Limits::default(), rules).unwrap();
            assert_eq!(start, "POST /mcp HTTP/1.1", "{rules:?}");
            let headers = read_header_lines(&mut reader, &Limits::default(), rules).unwrap();
            assert_eq!(headers.len(), 2, "{rules:?}");
        }
    }

    /// Row 23. An answer as it is written: the status line with its
    /// phrase, the headers in order, the length, `Connection: close` when
    /// asked for, the body; no length and no body for 1xx and 204.
    #[test]
    fn answers_are_written_with_their_length() {
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        assert_eq!(
            text(response(
                404,
                &[("Content-Type", "text/plain")],
                b"nothing",
                true
            )),
            "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: 7\r\n\
             Connection: close\r\n\r\nnothing"
        );
        assert_eq!(
            text(response(
                200,
                &[("Set-Cookie", "a=1"), ("Set-Cookie", "b=2")],
                b"<html/>",
                false
            )),
            "HTTP/1.1 200 OK\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nContent-Length: 7\r\n\r\n\
             <html/>"
        );
        assert_eq!(
            text(response(302, &[("Location", "http://x/")], b"", true)),
            "HTTP/1.1 302 Found\r\nLocation: http://x/\r\nContent-Length: 0\r\n\
             Connection: close\r\n\r\n"
        );
        // 1xx and 204: neither a length nor a body, whatever is given.
        assert_eq!(
            text(response(204, &[], b"ignored", false)),
            "HTTP/1.1 204 No Content\r\n\r\n"
        );
        assert_eq!(
            text(response(101, &[("Upgrade", "websocket")], b"", false)),
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n"
        );
        assert_eq!(
            text(response(204, &[], b"", true)),
            "HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"
        );
        for status in [100, 101, 199, 204] {
            assert!(is_bodiless(status), "{status}");
        }
        for status in [99, 200, 201, 205, 304, 404] {
            assert!(!is_bodiless(status), "{status}");
        }
        // What is written is read back by the strict rules.
        let wire = response(503, &[("Retry-After", "1")], b"busy", true);
        let (body, plan) = answer(&wire, "GET", &Limits::default()).unwrap();
        assert_eq!(body, b"busy");
        assert_eq!(
            plan,
            Plan {
                framing: Framing::Length(4),
                keep_alive: false
            }
        );
    }

    /// The phrases are those of RFC 9110 section 15 for the codes the
    /// local servers send; any other code is written as `Status`.
    #[test]
    fn reason_phrases() {
        for (status, phrase) in [
            (101, "Switching Protocols"),
            (200, "OK"),
            (201, "Created"),
            (202, "Accepted"),
            (204, "No Content"),
            (302, "Found"),
            (400, "Bad Request"),
            (401, "Unauthorized"),
            (403, "Forbidden"),
            (404, "Not Found"),
            (405, "Method Not Allowed"),
            (415, "Unsupported Media Type"),
            (426, "Upgrade Required"),
            (500, "Internal Server Error"),
            (501, "Not Implemented"),
            (503, "Service Unavailable"),
            (299, "Status"),
            (418, "Status"),
            (0, "Status"),
        ] {
            assert_eq!(reason(status), phrase, "{status}");
        }
    }

    // ---- The MCP server's rules (`LooseLf`), one test per cell ------------

    const ALL: [Rules; 3] = [Rules::Strict, Rules::Loose, Rules::LooseLf];

    fn loose_lf(bytes: &[u8]) -> Result<Head, Error> {
        parse_head(bytes, Rules::LooseLf)
    }

    /// Line ends: a bare LF ends a line, CRLF too, and every CR right in
    /// front of the LF goes with it; a line of CRs alone is the empty line.
    #[test]
    fn loose_lf_lines_end_with_lf_and_the_crs_in_front_of_it() {
        for wire in [
            &b"GET / HTTP/1.1\r\nHost: a\r\nX: 1\r\n\r\nbody"[..],
            b"GET / HTTP/1.1\nHost: a\nX: 1\n\nbody",
            b"GET / HTTP/1.1\nHost: a\r\nX: 1\n\r\nbody",
        ] {
            let head = loose_lf(wire).unwrap();
            assert_eq!(head.start, "GET / HTTP/1.1");
            assert_eq!(fields(&head), [("Host", "a"), ("X", "1")]);
        }
        // Several CRs in front of the LF: all go with the line end, and a
        // line of CRs alone ends the head.
        let wire: &[u8] = b"GET / HTTP/1.1\r\r\nA: 1\r\r\r\n\r\r\nrest";
        let head = loose_lf(wire).unwrap();
        assert_eq!(head.start, "GET / HTTP/1.1");
        assert_eq!(fields(&head), [("A", "1")]);
        assert_eq!(head_end(wire, Rules::LooseLf), Some(wire.len() - 4));
        // The strict rules take one CR with the LF, so "\r\r\n" is no
        // empty line to them.
        let crs: &[u8] = b"GET / HTTP/1.1\nA: 1\n\r\r\nrest";
        assert_eq!(fields(&loose_lf(crs).unwrap()), [("A", "1")]);
        assert!(matches!(strict(crs), Err(Error::NoColon)));
        // A CR that is not in front of the LF stays in its line.
        let head = loose_lf(b"GET /\r/ HTTP/1.1\nA: one\rtwo\r\n\r\n").unwrap();
        assert_eq!(head.start, "GET /\r/ HTTP/1.1");
        assert_eq!(head.header("A"), Some("one\rtwo"));
        // The loose rules would not end a line at a bare LF.
        assert!(matches!(
            loose(b"GET / HTTP/1.1\nA: 1\n\n"),
            Err(Error::Closed)
        ));
    }

    /// Bytes become text as UTF-8, or the head is refused.
    #[test]
    fn loose_lf_reads_utf8_alone() {
        assert!(matches!(
            loose_lf(b"HTTP/1.1 200 \xd6K\r\n\r\n"),
            Err(Error::NotText)
        ));
        assert!(matches!(
            loose_lf(b"GET / HTTP/1.1\nX: \xff\n\n"),
            Err(Error::NotText)
        ));
        let utf8 = "GET /caf\u{e9} HTTP/1.1\nX-Name: Bj\u{f6}rn \u{2603}\n\n";
        let head = loose_lf(utf8.as_bytes()).unwrap();
        assert_eq!(head.start, "GET /caf\u{e9} HTTP/1.1");
        assert_eq!(head.header("X-Name"), Some("Bj\u{f6}rn \u{2603}"));
    }

    /// An empty start line is refused, and CRs alone make it empty.
    #[test]
    fn loose_lf_refuses_an_empty_start_line() {
        for wire in [&b"\r\n\r\n"[..], b"\n\n", b"\r\r\n\r\n", b"\nHost: a\n\n"] {
            assert!(
                matches!(loose_lf(wire), Err(Error::NoStartLine)),
                "{wire:?}"
            );
        }
        // Blanks are no empty line: the caller sees them.
        assert_eq!(loose_lf(b" \r\n\r\n").unwrap().start, " ");
    }

    /// Field names, lines without a colon, folded lines, control
    /// characters, trimming and repeated names: as the loose rules, line
    /// for line.
    #[test]
    fn loose_lf_reads_header_lines_as_the_loose_rules() {
        let wire = "GET / HTTP/1.1\r\n\
                    X-a_b.c~!#$%&'*+^`|9: v\r\n\
                    Bad Name : 1\r\n\
                    : 2\r\n\
                    N\u{e4}me: 3\r\n\
                    no colon here\r\n\
                    X-Folded: one\r\n\ttwo\r\n  B: three\r\n\
                    C: b\u{0}c\u{1b}d\u{7f}\tf\r\n\
                    D: \u{a0} e \t\r\n\
                    \tX-A \u{b}:  g \r\n\
                    Host: [::1]:80\r\n\
                    www-authenticate: one\r\nWWW-Authenticate: two\r\n\
                    \r\n";
        let want = [
            ("X-a_b.c~!#$%&'*+^`|9", "v"),
            ("Bad Name", "1"),
            ("", "2"),
            ("N\u{e4}me", "3"),
            ("X-Folded", "one"),
            ("B", "three"),
            ("C", "b\u{0}c\u{1b}d\u{7f}\tf"),
            ("D", "e"),
            ("X-A", "g"),
            ("Host", "[::1]:80"),
            ("www-authenticate", "one"),
            ("WWW-Authenticate", "two"),
        ];
        let head = loose_lf(wire.as_bytes()).unwrap();
        assert_eq!(fields(&head), want);
        assert_eq!(head.header("WWW-AUTHENTICATE"), Some("one"));
        assert_eq!(head, loose(wire.as_bytes()).unwrap());
        // The same lines ended by bare LF read the same.
        let lf = wire.replace("\r\n", "\n");
        assert_eq!(fields(&loose_lf(lf.as_bytes()).unwrap()), want);
        // A folded first line is a line like any other.
        assert!(
            loose_lf(b"GET / HTTP/1.1\n folded first\n\n")
                .unwrap()
                .headers
                .is_empty()
        );
    }

    /// Header lines are not counted.
    #[test]
    fn loose_lf_counts_no_header_lines() {
        let limits = Limits {
            headers: 3,
            ..Limits::default()
        };
        let four: &[u8] = b"GET / HTTP/1.1\nA: 1\nB: 2\nC: 3\nD: 4\n\n";
        let head = read_head(&mut &four[..], &limits, Rules::LooseLf).unwrap();
        assert_eq!(head.headers.len(), 4);
        let lines = read_header_lines(&mut &four[15..], &limits, Rules::LooseLf).unwrap();
        assert_eq!(lines.len(), 4);
        assert!(matches!(
            read_head(&mut &four[..], &limits, Rules::Strict),
            Err(Error::TooManyFields { .. })
        ));
    }

    /// The status line and `Content-Length`: as the loose rules.
    #[test]
    fn loose_lf_reads_status_lines_and_lengths_as_the_loose_rules() {
        for start in [
            "HTTP/1.1 200 OK",
            "HTTP/1.0 404 Not Found",
            "HTTP/1.1 099 Low",
            "HTTP/1.1 999",
            "HTTP/1.1 +12 Plus",
            "HTTP/1.9 200 OK",
            "HTTP/1. 200 OK",
            "HTTP/1.1 20 OK",
            "HTTP/2 200",
            "GET / HTTP/1.1",
            "",
        ] {
            let head = head_with(start);
            assert_eq!(
                head.status_line(Rules::LooseLf),
                head.status_line(Rules::Loose),
                "{start:?}"
            );
        }
        assert_eq!(
            head_with("HTTP/1.1 +12 Plus").status_line(Rules::LooseLf),
            Some(StatusLine {
                status: 12,
                http11: true
            })
        );
        let length = |headers: &[(&str, &str)]| head_of(headers).content_length(Rules::LooseLf);
        assert!(matches!(length(&[]), Ok(None)));
        assert!(matches!(length(&[("content-length", " +5 ")]), Ok(Some(5))));
        assert!(matches!(
            length(&[("Content-Length", "1"), ("Content-Length", "2")]),
            Ok(Some(1))
        ));
        for bad in ["", "x", "-1", "1 2", "2, 2", "18446744073709551616"] {
            assert!(
                matches!(
                    length(&[("Content-Length", bad)]),
                    Err(Error::LengthNotANumber)
                ),
                "{bad:?}"
            );
        }
    }

    /// The head's bytes: read at the limit, refused one byte over, by the
    /// bytes that came (a bare LF is one byte, extra CRs count).
    #[test]
    fn loose_lf_head_limit_holds_to_the_byte() {
        let wire: &[u8] = b"GET / HTTP/1.1\nA: 1\r\r\n\n";
        let at = |limit: usize| Limits {
            head_bytes: limit,
            ..Limits::default()
        };
        assert!(read_head(&mut &wire[..], &at(wire.len()), Rules::LooseLf).is_ok());
        assert!(matches!(
            read_head(&mut &wire[..], &at(wire.len() - 1), Rules::LooseLf),
            Err(Error::TooLong {
                part: Part::Head,
                ..
            })
        ));
    }

    /// The start line alone: its own limit, nothing taken behind it, and
    /// the refusals of the first line of a head.
    #[test]
    fn a_start_line_is_read_alone_with_its_own_limit() {
        let at = |limit: usize| Limits {
            head_bytes: limit,
            ..Limits::default()
        };
        let line = "POST /mcp HTTP/1.1\r\n";
        let wire = format!("{line}Host: a\r\n\r\n");
        for rules in ALL {
            let mut reader = wire.as_bytes();
            let start = read_start_line(&mut reader, &at(line.len()), rules).unwrap();
            assert_eq!(start, "POST /mcp HTTP/1.1", "{rules:?}");
            assert_eq!(reader, b"Host: a\r\n\r\n", "{rules:?}");
            assert!(
                matches!(
                    read_start_line(&mut wire.as_bytes(), &at(line.len() - 1), rules),
                    Err(Error::TooLong {
                        part: Part::Head,
                        ..
                    })
                ),
                "{rules:?}"
            );
            for cut in 0..line.len() {
                assert!(
                    matches!(
                        read_start_line(&mut &line.as_bytes()[..cut], &Limits::default(), rules),
                        Err(Error::Closed)
                    ),
                    "cut at {cut} {rules:?}"
                );
            }
        }
        let limits = Limits::default();
        let first = |wire: &[u8], rules: Rules| read_start_line(&mut &wire[..], &limits, rules);
        assert_eq!(
            first(b"POST /mcp HTTP/1.1\r\r\nX", Rules::LooseLf).unwrap(),
            "POST /mcp HTTP/1.1"
        );
        assert_eq!(
            first(b"POST /mcp HTTP/1.1\nX", Rules::Strict).unwrap(),
            "POST /mcp HTTP/1.1"
        );
        assert!(matches!(
            first(b"POST /mcp HTTP/1.1\nX", Rules::Loose),
            Err(Error::Closed)
        ));
        assert!(matches!(
            first(b"\r\r\n", Rules::LooseLf),
            Err(Error::NoStartLine)
        ));
        assert!(matches!(
            first(b"P\xffST /\n", Rules::LooseLf),
            Err(Error::NotText)
        ));
        assert_eq!(first(b"\r\n", Rules::Strict).unwrap(), "");
    }

    /// The header lines alone: the start line is not counted, the limit
    /// holds to the byte, and nothing behind the empty line is taken.
    #[test]
    fn header_lines_are_read_alone_with_their_own_limit() {
        let lines: &[u8] = b"Host: a\r\nX: 1\n\r\r\n";
        let at = |limit: usize| Limits {
            head_bytes: limit,
            ..Limits::default()
        };
        let mut wire = lines.to_vec();
        wire.extend_from_slice(b"BODY");
        let mut reader = &wire[..];
        let read = read_header_lines(&mut reader, &at(lines.len()), Rules::LooseLf).unwrap();
        assert_eq!(
            read,
            [
                ("Host".to_owned(), "a".to_owned()),
                ("X".to_owned(), "1".to_owned())
            ]
        );
        assert_eq!(reader, b"BODY");
        assert!(matches!(
            read_header_lines(&mut &wire[..], &at(lines.len() - 1), Rules::LooseLf),
            Err(Error::TooLong {
                part: Part::Head,
                ..
            })
        ));
        for cut in 0..lines.len() {
            assert!(
                matches!(
                    read_header_lines(&mut &lines[..cut], &Limits::default(), Rules::LooseLf),
                    Err(Error::Closed)
                ),
                "cut at {cut}"
            );
        }
        // No header lines at all: the empty line alone.
        assert!(
            read_header_lines(&mut &b"\r\n"[..], &Limits::default(), Rules::LooseLf)
                .unwrap()
                .is_empty()
        );
        // By the other rules, what read_head reads behind its start line.
        for rules in ALL {
            let head = b"GET / HTTP/1.1\r\nA: 1\r\nB: 2\r\n\r\n";
            let whole = parse_head(head, rules).unwrap();
            let alone = read_header_lines(&mut &head[16..], &Limits::default(), rules).unwrap();
            assert_eq!(alone, whole.headers, "{rules:?}");
        }
    }

    /// A head by the MCP server's rules reads the same wherever the network
    /// cuts it, through `read_head` and through the start line and header
    /// lines read one after the other; nothing behind it is taken.
    #[test]
    fn a_loose_lf_head_split_at_every_byte_reads_the_same() {
        let mut wires: Vec<&[u8]> = HEADS.to_vec();
        wires.push(b"POST /mcp HTTP/1.1\nHost: a\r\r\nContent-Length: 2\n\r\r\n");
        for wire in wires {
            let want = loose_lf(wire).unwrap();
            let mut both = wire.to_vec();
            both.extend_from_slice(b"BODY and more");
            let check = |pieces: Vec<&[u8]>, what: &str| {
                let mut reader = Pieces::of(pieces.clone());
                let head = read_head(&mut reader, &Limits::default(), Rules::LooseLf)
                    .unwrap_or_else(|e| panic!("{what}: {e:?}"));
                assert_eq!(head, want, "{what}");
                let mut rest = Vec::new();
                reader.read_to_end(&mut rest).unwrap();
                assert_eq!(rest, b"BODY and more", "{what}");

                let mut reader = Pieces::of(pieces);
                let start = read_start_line(&mut reader, &Limits::default(), Rules::LooseLf)
                    .unwrap_or_else(|e| panic!("{what}: {e:?}"));
                let headers = read_header_lines(&mut reader, &Limits::default(), Rules::LooseLf)
                    .unwrap_or_else(|e| panic!("{what}: {e:?}"));
                assert_eq!(Head { start, headers }, want, "{what}");
                let mut rest = Vec::new();
                reader.read_to_end(&mut rest).unwrap();
                assert_eq!(rest, b"BODY and more", "{what}");
            };
            for cut in 0..=both.len() {
                check(vec![&both[..cut], &both[cut..]], &format!("cut at {cut}"));
            }
            check(both.chunks(1).collect(), "one byte at a time");
        }
    }

    /// A head cut short is `Closed`, and `head_end` stands where the reader
    /// stops, by every rule set.
    #[test]
    fn a_loose_lf_head_cut_short_is_closed_and_head_end_agrees() {
        let mut wires: Vec<&[u8]> = HEADS.to_vec();
        wires.push(b"POST /mcp HTTP/1.1\nHost: a\r\r\n\r\r\n");
        for wire in wires {
            for cut in 0..wire.len() {
                assert!(
                    matches!(
                        read_head(&mut &wire[..cut], &Limits::default(), Rules::LooseLf),
                        Err(Error::Closed)
                    ),
                    "cut at {cut}"
                );
                assert_eq!(head_end(&wire[..cut], Rules::LooseLf), None, "cut at {cut}");
            }
            assert_eq!(head_end(wire, Rules::LooseLf), Some(wire.len()));
        }
        let samples: [&[u8]; 10] = [
            b"GET / HTTP/1.1\r\nHost: x\r\n\r\nbody",
            b"\r\n\r\n",
            b"\n\n",
            b"a\n\nrest",
            b"a\r\n\nrest",
            b"a\r\n\r\r\n\r\nrest",
            b"a\r\r\n\r\r\r\nrest",
            b"a\nb\r\r\r",
            b"",
            b"\r\n",
        ];
        for bytes in samples {
            for rules in ALL {
                assert_eq!(
                    head_end(bytes, rules),
                    lines_stop_at(bytes, rules),
                    "{bytes:?} {rules:?}"
                );
            }
        }
        assert_eq!(head_end(b"a\r\n\r\r\n\r\nrest", Rules::LooseLf), Some(6));
        assert_eq!(head_end(b"a\r\n\r\r\n\r\nrest", Rules::Strict), Some(8));
    }

    /// The `Connection` line an answer says, and the phrases of 411 and
    /// 413 (RFC 9110 sections 15.5.12 and 15.5.14).
    #[test]
    fn answers_say_keep_alive_close_or_nothing() {
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        let headers = [("Content-Type", "application/json")];
        assert_eq!(
            text(response_with(200, &headers, b"{}", Connection::KeepAlive)),
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\
             Connection: keep-alive\r\n\r\n{}"
        );
        assert_eq!(
            text(response_with(202, &[], b"", Connection::Close)),
            "HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        for (connection, close) in [(Connection::Close, true), (Connection::Unsaid, false)] {
            assert_eq!(
                response_with(404, &headers, b"x", connection),
                response(404, &headers, b"x", close)
            );
        }
        // No length and no body for 204, whatever the connection.
        assert_eq!(
            text(response_with(204, &[], b"x", Connection::KeepAlive)),
            "HTTP/1.1 204 No Content\r\nConnection: keep-alive\r\n\r\n"
        );
        assert_eq!(reason(411), "Length Required");
        assert_eq!(reason(413), "Content Too Large");
    }

    /// `{:?}` of a head shows no value and no target, and an error says
    /// what it is.
    #[test]
    fn debug_of_a_head_shows_names_alone_and_errors_describe_themselves() {
        let head = strict(
            b"GET /cb?code=planted-code HTTP/1.1\r\nAuthorization: Basic planted-pass\r\n\
              Cookie: session=planted-cookie\r\n\r\n",
        )
        .unwrap();
        let shown = format!("{head:?}");
        assert_eq!(
            shown,
            "Head { start: 34 bytes, headers: [\"Authorization\", \"Cookie\"] }"
        );
        assert!(!shown.contains("planted"), "{shown}");

        assert_eq!(
            Error::TooLong {
                part: Part::Trailer,
                limit: 9
            }
            .to_string(),
            "the trailer is longer than 9 bytes"
        );
        assert_eq!(
            Error::TooManyFields {
                part: Part::Head,
                limit: 3
            }
            .to_string(),
            "the head has more than 3 header lines"
        );
        // The codings a peer sent are not repeated in the description.
        assert_eq!(
            Error::Coding("gzip, planted".to_string()).to_string(),
            "a transfer coding other than chunked"
        );
        let io = Error::Io(io::ErrorKind::TimedOut.into());
        assert!(io.to_string().starts_with("reading failed: "));
        assert!(std::error::Error::source(&io).is_some());
        assert!(std::error::Error::source(&Error::Closed).is_none());
    }
}
