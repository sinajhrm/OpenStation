//! AWS binary event streams (`application/vnd.amazon.eventstream`): the
//! framing Amazon Bedrock streams its answers in, read from chunks as they
//! arrive, split anywhere.
//!
//! A message (Smithy "Amazon Event Stream Specification"; the "Event stream
//! encoding" section of the Amazon Transcribe guide):
//!
//! ```text
//! total length (4) | headers length (4) | prelude CRC (4)
//! headers (headers length bytes) | payload | message CRC (4)
//! ```
//!
//! Every integer is big-endian. The total length counts the whole message,
//! its own four bytes included; the overhead without headers and payload is
//! 16 bytes. The prelude CRC covers the first 8 bytes, the message CRC
//! everything before it; both are CRC-32 (the gzip one). A header is a name
//! length (1 byte, at least 1), the UTF-8 name, a type byte and the value
//! of that type (see [`Value`]); a name appears once per message.
//!
//! These bytes come from the network, so nothing in them is trusted: the
//! prelude CRC is checked before either length is used, a length is checked
//! against what holds it before anything is read through it, the buffer
//! grows only with the bytes that actually arrived (never by a length the
//! stream announced), and every malformed message is a [`FrameError`] that
//! says what was wrong and where. Smithy: "If either checksum is invalid,
//! the stream MUST be terminated", so after the first error the parser
//! gives the same error for good.
//!
//! The service limits (24 MiB of payload, 128 KiB of headers) are not
//! checked: Smithy, "Services MUST validate these additional size
//! restrictions. Clients MUST NOT validate them." The one size guard is
//! OpenStation's own, against memory exhaustion: [`MAX_MESSAGE`].
//!
//! [`to_sse`] turns a message into the [`sse::Event`] the wire-format
//! decoders already read, so a decoder does not care which framing its
//! stream came in; the client picks the framing per provider
//! ([`crate::client::Framing`]).

use crate::client::Framing;
use crate::providers::WireError;
use crate::sse;
use serde_json::Value as Json;

/// The largest message read (64 MiB): an OpenStation guard against a
/// stream that announces a huge message, not a protocol rule. It is above
/// both service limits together (24 MiB of payload and 128 KiB of
/// headers), so no message a service may send is refused.
pub const MAX_MESSAGE: u32 = 64 * 1024 * 1024;

/// Total length, headers length, prelude CRC.
const PRELUDE: usize = 12;
/// The prelude and the message CRC.
const OVERHEAD: u32 = 16;

/// The value of a header, by its type byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// Type 0: true (no value bytes).
    True,
    /// Type 1: false (no value bytes).
    False,
    /// Type 2: a signed byte.
    Byte(i8),
    /// Type 3: a signed 16-bit integer.
    Short(i16),
    /// Type 4: a signed 32-bit integer.
    Int(i32),
    /// Type 5: a signed 64-bit integer.
    Long(i64),
    /// Type 6: bytes (a 2-byte length, then the bytes).
    Bytes(Vec<u8>),
    /// Type 7: UTF-8 text (a 2-byte length, then the text).
    Str(String),
    /// Type 8: milliseconds since 1970 (8 bytes; Smithy's message structure
    /// declares it `int64`).
    Time(i64),
    /// Type 9: a UUID (16 bytes).
    Uuid([u8; 16]),
}

impl Value {
    fn type_byte(&self) -> u8 {
        match self {
            Self::True => 0,
            Self::False => 1,
            Self::Byte(_) => 2,
            Self::Short(_) => 3,
            Self::Int(_) => 4,
            Self::Long(_) => 5,
            Self::Bytes(_) => 6,
            Self::Str(_) => 7,
            Self::Time(_) => 8,
            Self::Uuid(_) => 9,
        }
    }
}

/// One message: its headers in the order they came, and its payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Name and value of each header.
    pub headers: Vec<(String, Value)>,
    /// The payload (JSON in every stream OpenStation reads).
    pub payload: Vec<u8>,
}

impl Message {
    /// The value of a text header (`:message-type`, `:event-type`, ...);
    /// `None` when the header is missing or not text.
    #[must_use]
    pub fn header_str(&self, name: &str) -> Option<&str> {
        self.headers.iter().find_map(|(n, v)| match v {
            Value::Str(s) if n == name => Some(s.as_str()),
            _ => None,
        })
    }
}

/// Why an event stream could not be read. Each carries `offset`: where the
/// message it is about starts, in bytes from the start of the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    /// The prelude's checksum does not match its first 8 bytes.
    PreludeChecksum {
        /// Where the message starts.
        offset: u64,
        /// The checksum the message carries.
        stated: u32,
        /// The checksum of the bytes it covers.
        computed: u32,
    },
    /// The message's checksum does not match the message.
    MessageChecksum {
        /// Where the message starts.
        offset: u64,
        /// The checksum the message carries.
        stated: u32,
        /// The checksum of the bytes it covers.
        computed: u32,
    },
    /// The total length is under the 16 bytes every message needs.
    TooShort {
        /// Where the message starts.
        offset: u64,
        /// The total length announced.
        total: u32,
    },
    /// The headers would not fit in the message.
    HeadersTooLong {
        /// Where the message starts.
        offset: u64,
        /// The headers length announced.
        headers: u32,
        /// The total length announced.
        total: u32,
    },
    /// The message is larger than [`MAX_MESSAGE`].
    TooLarge {
        /// Where the message starts.
        offset: u64,
        /// The total length announced.
        total: u32,
    },
    /// A header could not be read.
    BadHeader {
        /// Where the message starts.
        offset: u64,
        /// What was wrong with it.
        why: String,
    },
    /// The stream ended inside a message.
    Truncated {
        /// Where the unfinished message starts.
        offset: u64,
        /// The bytes of it that arrived.
        have: usize,
        /// Its total length, when the whole prelude arrived and its
        /// checksum held; `None` below the 12 prelude bytes.
        need: Option<u32>,
    },
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let at = |offset: &u64| format!("the event-stream message at byte {offset}");
        match self {
            Self::PreludeChecksum {
                offset,
                stated,
                computed,
            } => write!(
                f,
                "{} is damaged: its length checksum is {stated:#010x}, but its length bytes give \
                 {computed:#010x}",
                at(offset)
            ),
            Self::MessageChecksum {
                offset,
                stated,
                computed,
            } => write!(
                f,
                "{} is damaged: its checksum is {stated:#010x}, but its bytes give {computed:#010x}",
                at(offset)
            ),
            Self::TooShort { offset, total } => write!(
                f,
                "{} is damaged: it says it is {total} bytes long, but a message needs at least \
                 {OVERHEAD}",
                at(offset)
            ),
            Self::HeadersTooLong {
                offset,
                headers,
                total,
            } => write!(
                f,
                "{} is damaged: {headers} bytes of headers do not fit in a {total}-byte message",
                at(offset)
            ),
            Self::TooLarge { offset, total } => write!(
                f,
                "{} says it is {total} bytes long; OpenStation reads messages of at most \
                 {MAX_MESSAGE} bytes",
                at(offset)
            ),
            Self::BadHeader { offset, why } => {
                write!(f, "{} has a header that cannot be read: {why}", at(offset))
            }
            Self::Truncated {
                offset,
                have,
                need: Some(need),
            } => write!(
                f,
                "the event stream ended inside {}: {have} of its {need} bytes arrived",
                at(offset)
            ),
            Self::Truncated {
                offset,
                have,
                need: None,
            } => write!(
                f,
                "the event stream ended inside {}: {have} bytes arrived, fewer than the \
                 {PRELUDE} its lengths take",
                at(offset)
            ),
        }
    }
}

impl std::error::Error for FrameError {}

/// Reads messages from chunks of a stream.
#[derive(Debug, Default)]
pub struct Parser {
    /// Bytes of messages not complete yet.
    buf: Vec<u8>,
    /// Where `buf` starts in the stream.
    offset: u64,
    /// Messages read so far.
    read: u64,
    /// The error that ended the stream.
    failed: Option<FrameError>,
}

impl Parser {
    /// A parser at the start of a stream.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many messages were read so far.
    #[must_use]
    pub fn messages_read(&self) -> u64 {
        self.read
    }

    /// Feed bytes; the messages they complete.
    ///
    /// Messages complete before a damaged one in the same chunk are still
    /// returned; the error comes with the next call (`feed` or
    /// [`Parser::finish`]).
    ///
    /// # Errors
    /// A damaged message (see [`FrameError`]); the stream has ended, and
    /// every later call gives the same error.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<Message>, FrameError> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        let mut pos = 0;
        let ended = loop {
            let offset = self.offset + pos as u64;
            match next_message(self.buf.get(pos..).unwrap_or_default(), offset) {
                Ok(Some((message, len))) => {
                    out.push(message);
                    pos += len;
                    self.read += 1;
                }
                Ok(None) => break None,
                Err(e) => break Some(e),
            }
        };
        self.buf.drain(..pos);
        self.offset += pos as u64;
        match ended {
            None => Ok(out),
            Some(e) => {
                self.buf = Vec::new();
                self.failed = Some(e.clone());
                if out.is_empty() { Err(e) } else { Ok(out) }
            }
        }
    }

    /// The stream ended: fine when no message was left unfinished.
    ///
    /// # Errors
    /// A damaged message seen earlier, or bytes of an unfinished message
    /// ([`FrameError::Truncated`]).
    pub fn finish(&self) -> Result<(), FrameError> {
        if let Some(e) = &self.failed {
            return Err(e.clone());
        }
        if self.buf.is_empty() {
            return Ok(());
        }
        // The total length only when the whole prelude is here: `feed`
        // has then checked its checksum (a bad one would have ended the
        // stream above). Fewer bytes give no length worth reporting.
        let need = if self.buf.len() >= PRELUDE {
            be32(&self.buf, 0)
        } else {
            None
        };
        Err(FrameError::Truncated {
            offset: self.offset,
            have: self.buf.len(),
            need,
        })
    }
}

/// The big-endian `u32` at `at`, when four bytes are there.
fn be32(b: &[u8], at: usize) -> Option<u32> {
    let bytes = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

/// The message at the start of `b` and its length; `None` while it has not
/// all arrived. `offset` is where `b` starts in the stream.
fn next_message(b: &[u8], offset: u64) -> Result<Option<(Message, usize)>, FrameError> {
    let (Some(total), Some(headers_len), Some(stated)) = (be32(b, 0), be32(b, 4), be32(b, 8))
    else {
        return Ok(None);
    };
    // The prelude's checksum first: no length is used before it holds.
    let computed = crate::crypto::crc32(b.get(..8).unwrap_or_default());
    if stated != computed {
        return Err(FrameError::PreludeChecksum {
            offset,
            stated,
            computed,
        });
    }
    if total < OVERHEAD {
        return Err(FrameError::TooShort { offset, total });
    }
    if headers_len > total - OVERHEAD {
        return Err(FrameError::HeadersTooLong {
            offset,
            headers: headers_len,
            total,
        });
    }
    if total > MAX_MESSAGE {
        return Err(FrameError::TooLarge { offset, total });
    }
    // Both fit: at most MAX_MESSAGE, which fits a usize on every target.
    let (Ok(total_n), Ok(headers_n)) = (usize::try_from(total), usize::try_from(headers_len))
    else {
        return Err(FrameError::TooLarge { offset, total });
    };
    let Some(message) = b.get(..total_n) else {
        return Ok(None);
    };
    let body_end = total_n - 4;
    let stated = be32(message, body_end).unwrap_or_default();
    let computed = crate::crypto::crc32(message.get(..body_end).unwrap_or_default());
    if stated != computed {
        return Err(FrameError::MessageChecksum {
            offset,
            stated,
            computed,
        });
    }
    let headers_end = PRELUDE + headers_n;
    let headers = read_headers(message.get(PRELUDE..headers_end).unwrap_or_default())
        .map_err(|why| FrameError::BadHeader { offset, why })?;
    let payload = message
        .get(headers_end..body_end)
        .unwrap_or_default()
        .to_vec();
    Ok(Some((Message { headers, payload }, total_n)))
}

/// Reads a header block without stepping past its end.
struct Cursor<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize, what: &str) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.b.len());
        let Some(end) = end else {
            return Err(format!(
                "{what} needs {n} bytes at byte {} of the headers, but only {} are left",
                self.pos,
                self.b.len() - self.pos
            ));
        };
        let s = self.b.get(self.pos..end).unwrap_or_default();
        self.pos = end;
        Ok(s)
    }

    fn array<const N: usize>(&mut self, what: &str) -> Result<[u8; N], String> {
        let s = self.take(N, what)?;
        s.try_into().map_err(|_| format!("{what} needs {N} bytes"))
    }

    fn u16_len(&mut self, what: &str) -> Result<usize, String> {
        Ok(usize::from(u16::from_be_bytes(self.array(what)?)))
    }
}

fn read_headers(block: &[u8]) -> Result<Vec<(String, Value)>, String> {
    let mut c = Cursor { b: block, pos: 0 };
    let mut out: Vec<(String, Value)> = Vec::new();
    // Names seen so far, borrowed from the block: the repeated-name check
    // stays linear in the number of headers (a scan over `out` would be
    // quadratic, and a header block can hold hundreds of thousands).
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    while c.pos < block.len() {
        let [name_len] = c.array::<1>("a header name length")?;
        if name_len == 0 {
            return Err(format!("the header at byte {} has no name", c.pos - 1));
        }
        let name = c.take(usize::from(name_len), "a header name")?;
        let name =
            std::str::from_utf8(name).map_err(|_| "a header name is not UTF-8 text".to_owned())?;
        // A name from the stream is shown quoted, without control
        // characters, and by its start when long (docs/decisions.md,
        // package REL-a3b).
        let shown = crate::http::shown_text(name);
        if !seen.insert(name) {
            return Err(format!("the header {shown} appears twice"));
        }
        let name = name.to_owned();
        let what = format!("the value of header {shown}");
        let [kind] = c.array::<1>(&what)?;
        let value = match kind {
            0 => Value::True,
            1 => Value::False,
            2 => Value::Byte(i8::from_be_bytes(c.array(&what)?)),
            3 => Value::Short(i16::from_be_bytes(c.array(&what)?)),
            4 => Value::Int(i32::from_be_bytes(c.array(&what)?)),
            5 => Value::Long(i64::from_be_bytes(c.array(&what)?)),
            6 => {
                let n = c.u16_len(&what)?;
                Value::Bytes(c.take(n, &what)?.to_vec())
            }
            7 => {
                let n = c.u16_len(&what)?;
                let text = c.take(n, &what)?;
                Value::Str(
                    std::str::from_utf8(text)
                        .map_err(|_| format!("{what} is not UTF-8 text"))?
                        .to_owned(),
                )
            }
            8 => Value::Time(i64::from_be_bytes(c.array(&what)?)),
            9 => Value::Uuid(c.array(&what)?),
            other => return Err(format!("header {shown} has the unknown type {other}")),
        };
        out.push((name, value));
    }
    Ok(out)
}

/// A message as the event the wire-format decoders read:
///
/// - `:message-type` `event`: the event named by `:event-type`, with the
///   payload as its data;
/// - `exception`: an `exception` event whose data is the payload object
///   with `"__type"` set to `:exception-type` (a payload that is not a JSON
///   object becomes the `"message"`);
/// - `error`: an `exception` event with data
///   `{"__type": <:error-code>, "message": <:error-message>}`;
/// - any other or no message type: an event with an empty name, which no
///   decoder reads.
///
/// A payload that is not UTF-8 is read with each bad sequence replaced.
#[must_use]
pub fn to_sse(m: &Message) -> sse::Event {
    let text = || String::from_utf8_lossy(&m.payload).into_owned();
    let header = |name: &str| m.header_str(name).unwrap_or_default().to_owned();
    match m.header_str(":message-type") {
        Some("event") => sse::Event {
            event: header(":event-type"),
            data: text(),
        },
        Some("exception") => {
            let kind = Json::String(header(":exception-type"));
            let data = match serde_json::from_slice::<Json>(&m.payload) {
                Ok(Json::Object(mut o)) => {
                    o.insert("__type".to_owned(), kind);
                    Json::Object(o)
                }
                _ => serde_json::json!({"__type": kind, "message": text()}),
            };
            sse::Event {
                event: "exception".to_owned(),
                data: data.to_string(),
            }
        }
        Some("error") => sse::Event {
            event: "exception".to_owned(),
            data: serde_json::json!({
                "__type": header(":error-code"),
                "message": header(":error-message"),
            })
            .to_string(),
        },
        _ => sse::Event {
            event: String::new(),
            data: text(),
        },
    }
}

/// Why a message could not be encoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodeError(pub String);

impl std::fmt::Display for EncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EncodeError {}

/// A message in the wire form, checksums included: for tests and for the
/// recorded streams of end-to-end scenarios.
///
/// # Errors
/// A header name empty or longer than 255 bytes, a name twice, a text or
/// byte value longer than 65,535 bytes, or a message longer than
/// [`MAX_MESSAGE`] (which [`Parser`] would refuse).
pub fn encode(headers: &[(&str, Value)], payload: &[u8]) -> Result<Vec<u8>, EncodeError> {
    let mut block = Vec::new();
    for (i, (name, value)) in headers.iter().enumerate() {
        let name_len = u8::try_from(name.len())
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| {
                EncodeError(format!(
                    "a header name must be 1 to 255 bytes long, not {}",
                    name.len()
                ))
            })?;
        if headers.iter().take(i).any(|(n, _)| n == name) {
            return Err(EncodeError(format!("the header {name} is given twice")));
        }
        block.push(name_len);
        block.extend_from_slice(name.as_bytes());
        block.push(value.type_byte());
        let mut sized = |bytes: &[u8]| -> Result<(), EncodeError> {
            let n = u16::try_from(bytes.len()).map_err(|_| {
                EncodeError(format!(
                    "the value of header {name} is {} bytes long; at most 65535 fit",
                    bytes.len()
                ))
            })?;
            block.extend_from_slice(&n.to_be_bytes());
            block.extend_from_slice(bytes);
            Ok(())
        };
        match value {
            Value::True | Value::False => {}
            Value::Bytes(b) => sized(b)?,
            Value::Str(s) => sized(s.as_bytes())?,
            Value::Byte(v) => block.extend_from_slice(&v.to_be_bytes()),
            Value::Short(v) => block.extend_from_slice(&v.to_be_bytes()),
            Value::Int(v) => block.extend_from_slice(&v.to_be_bytes()),
            Value::Long(v) | Value::Time(v) => block.extend_from_slice(&v.to_be_bytes()),
            Value::Uuid(v) => block.extend_from_slice(v),
        }
    }
    let total = (PRELUDE + block.len() + payload.len() + 4) as u64;
    let (Ok(total), Ok(headers_len)) = (u32::try_from(total), u32::try_from(block.len())) else {
        return Err(EncodeError(format!(
            "a {total}-byte message is larger than {MAX_MESSAGE} bytes"
        )));
    };
    if total > MAX_MESSAGE {
        return Err(EncodeError(format!(
            "a {total}-byte message is larger than {MAX_MESSAGE} bytes"
        )));
    }
    let mut out = Vec::with_capacity(total as usize);
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&headers_len.to_be_bytes());
    out.extend_from_slice(&crate::crypto::crc32(&out).to_be_bytes());
    out.extend_from_slice(&block);
    out.extend_from_slice(payload);
    let crc = crate::crypto::crc32(&out);
    out.extend_from_slice(&crc.to_be_bytes());
    Ok(out)
}

/// The reader of one answer's body in the framing its provider streams in;
/// both framings give the events the wire-format decoders read.
pub(crate) enum Frames {
    /// Server-Sent Events.
    Sse(sse::Parser),
    /// AWS binary event stream.
    EventStream(Parser),
}

impl Frames {
    pub(crate) fn new(framing: Framing) -> Self {
        match framing {
            Framing::Sse => Self::Sse(sse::Parser::new()),
            Framing::EventStream => Self::EventStream(Parser::new()),
        }
    }

    /// At least one event or message was read (so the bytes are a stream,
    /// not an error body sent instead of one).
    pub(crate) fn read_any(&self) -> bool {
        match self {
            Self::Sse(_) => true,
            Self::EventStream(p) => p.messages_read() > 0,
        }
    }

    /// Feed bytes; the events they complete.
    ///
    /// # Errors
    /// A damaged event-stream message: the stream has ended. Retryable (a
    /// new request may come through whole); the client retries only when
    /// nothing was shown yet.
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> Result<Vec<sse::Event>, WireError> {
        match self {
            Self::Sse(p) => Ok(p.feed(chunk)),
            Self::EventStream(p) => p
                .feed(chunk)
                .map(|ms| ms.iter().map(to_sse).collect())
                .map_err(damaged),
        }
    }

    /// The stream ended: the last event, if one was still open.
    ///
    /// # Errors
    /// An event stream that ended damaged or inside a message.
    pub(crate) fn finish(&mut self) -> Result<Option<sse::Event>, WireError> {
        match self {
            Self::Sse(p) => Ok(p.finish()),
            Self::EventStream(p) => p.finish().map(|()| None).map_err(damaged),
        }
    }
}

fn damaged(e: FrameError) -> WireError {
    WireError {
        message: format!("the answer could not be read: {e}"),
        retryable: true,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn event(kind: &str, payload: &str) -> Vec<u8> {
        encode(
            &[
                (":message-type", Value::Str("event".into())),
                (":event-type", Value::Str(kind.into())),
                (":content-type", Value::Str("application/json".into())),
            ],
            payload.as_bytes(),
        )
        .unwrap()
    }

    fn all(p: &mut Parser, bytes: &[u8]) -> Vec<Message> {
        let out = p.feed(bytes).unwrap();
        p.finish().unwrap();
        out
    }

    #[test]
    fn aws_published_message_decodes() {
        // The response message printed in the Amazon Transcribe guide
        // ("Event stream encoding"): 83 bytes, two headers, no payload.
        let bytes = crate::crypto::b64_decode(
            "AAAAUwAAAEP1RHpYBTpkYXRlCAAAAWiXUkMLEDpjaHVuay1zaWduYXR1cmUGACCt6Zy+uymwEK2SrLp/\
             zVBI5eGn83jdBwCaRUBJA+eaDafqjqI=",
        )
        .unwrap();
        assert_eq!(bytes.len(), 83);
        let ms = all(&mut Parser::new(), &bytes);
        assert_eq!(ms.len(), 1);
        let m = &ms[0];
        assert_eq!(m.headers.len(), 2);
        assert_eq!(
            m.headers[0],
            (":date".to_owned(), Value::Time(1_548_726_977_291))
        );
        assert_eq!(m.headers[1].0, ":chunk-signature");
        let Value::Bytes(sig) = &m.headers[1].1 else {
            panic!("{:?}", m.headers[1]);
        };
        assert_eq!(sig.len(), 32);
        assert_eq!(sig[..3], [0xad, 0xe9, 0x9c]);
        assert!(m.payload.is_empty());
        // Encoding the decoded message gives the published bytes back.
        let again: Vec<(&str, Value)> = m
            .headers
            .iter()
            .map(|(n, v)| (n.as_str(), v.clone()))
            .collect();
        assert_eq!(encode(&again, &m.payload).unwrap(), bytes);
    }

    #[test]
    fn messages_split_at_every_byte() {
        let mut stream = event("messageStart", r#"{"role":"assistant"}"#);
        stream.extend(event(
            "contentBlockDelta",
            r#"{"contentBlockIndex":0,"delta":{"text":"Hi"}}"#,
        ));
        stream.extend(encode(&[], b"").unwrap());
        stream.extend(event("messageStop", r#"{"stopReason":"end_turn"}"#));
        let whole = all(&mut Parser::new(), &stream);
        assert_eq!(whole.len(), 4);
        assert_eq!(
            whole[1].header_str(":event-type"),
            Some("contentBlockDelta")
        );
        assert_eq!(
            whole[2],
            Message {
                headers: Vec::new(),
                payload: Vec::new()
            }
        );
        // One byte at a time.
        let mut p = Parser::new();
        let mut got = Vec::new();
        for b in &stream {
            got.extend(p.feed(std::slice::from_ref(b)).unwrap());
        }
        p.finish().unwrap();
        assert_eq!(got, whole);
        // Two chunks, split at every byte.
        for cut in 0..=stream.len() {
            let mut p = Parser::new();
            let mut got = p.feed(&stream[..cut]).unwrap();
            got.extend(p.feed(&stream[cut..]).unwrap());
            p.finish().unwrap();
            assert_eq!(got, whole, "cut at {cut}");
        }
        assert_eq!(p_read(&stream), 4);
    }

    fn p_read(stream: &[u8]) -> u64 {
        let mut p = Parser::new();
        p.feed(stream).unwrap();
        p.messages_read()
    }

    #[test]
    fn header_values_of_every_type_round_trip() {
        let headers = [
            ("t", Value::True),
            ("f", Value::False),
            ("b", Value::Byte(-2)),
            ("s", Value::Short(-300)),
            ("i", Value::Int(-70_000)),
            ("l", Value::Long(-5_000_000_000)),
            ("y", Value::Bytes(vec![0, 255, 7])),
            ("x", Value::Str("grüße".into())),
            ("d", Value::Time(1_548_726_977_291)),
            ("u", Value::Uuid(*b"0123456789abcdef")),
        ];
        let bytes = encode(&headers, b"{}").unwrap();
        let ms = all(&mut Parser::new(), &bytes);
        let want: Vec<(String, Value)> = headers
            .iter()
            .map(|(n, v)| ((*n).to_owned(), v.clone()))
            .collect();
        assert_eq!(ms[0].headers, want);
        assert_eq!(ms[0].payload, b"{}");
        assert_eq!(ms[0].header_str("x"), Some("grüße"));
        assert_eq!(ms[0].header_str("i"), None, "not text");
        assert_eq!(ms[0].header_str("missing"), None);
    }

    #[test]
    fn bad_prelude_crc_ends_the_stream() {
        let good = event("a", "{}");
        // A changed length: the prelude checksum no longer holds, and the
        // length is never used.
        let mut bad = good.clone();
        bad[2] ^= 0x01;
        let mut p = Parser::new();
        let e = p.feed(&bad).unwrap_err();
        assert!(
            matches!(e, FrameError::PreludeChecksum { offset: 0, stated, computed } if stated != computed),
            "{e:?}"
        );
        assert!(e.to_string().contains("at byte 0 is damaged"), "{e}");
        // Ended for good: a good message after it is not read.
        assert_eq!(p.feed(&good).unwrap_err(), e);
        assert_eq!(p.finish().unwrap_err(), e);
        // A damaged checksum byte, after a good message in the same chunk:
        // the good one comes back, the error with the next call.
        let mut stream = good.clone();
        let mut second = good.clone();
        second[9] ^= 0x80;
        stream.extend(&second);
        let mut p = Parser::new();
        assert_eq!(p.feed(&stream).unwrap().len(), 1);
        let e = p.finish().unwrap_err();
        assert!(
            matches!(e, FrameError::PreludeChecksum { offset, .. } if offset == good.len() as u64),
            "{e:?}"
        );
        assert!(p.feed(&good).is_err());
    }

    #[test]
    fn bad_message_crc_ends_the_stream() {
        for at in [12, 20, 30] {
            let mut bad = event("contentBlockDelta", r#"{"delta":{"text":"Hi"}}"#);
            let last = bad.len() - 1;
            bad[at.min(last)] ^= 0x04;
            let mut p = Parser::new();
            let e = p.feed(&bad).unwrap_err();
            assert!(
                matches!(e, FrameError::MessageChecksum { offset: 0, .. }),
                "{e:?}"
            );
            assert!(e.to_string().contains("its checksum is"), "{e}");
            assert!(p.feed(&event("a", "{}")).is_err());
        }
        // The checksum itself damaged.
        let mut bad = event("a", "{}");
        let last = bad.len() - 1;
        bad[last] ^= 0x01;
        assert!(matches!(
            Parser::new().feed(&bad),
            Err(FrameError::MessageChecksum { .. })
        ));
    }

    #[test]
    fn truncated_stream_is_an_error() {
        let m = event("a", r#"{"x":1}"#);
        // Cut inside the prelude, inside the headers, before the checksum.
        for cut in [1, 11, 12, 20, m.len() - 1] {
            let mut p = Parser::new();
            assert!(p.feed(&m[..cut]).unwrap().is_empty());
            let e = p.finish().unwrap_err();
            // The total length is reported only once the prelude checksum
            // vouched for it (12 bytes); below that it is unverified.
            let need = (cut >= PRELUDE).then_some(m.len() as u32);
            assert_eq!(
                e,
                FrameError::Truncated {
                    offset: 0,
                    have: cut,
                    need
                },
                "cut at {cut}"
            );
            assert!(
                e.to_string().starts_with("the event stream ended inside"),
                "{e}"
            );
        }
        // A short text body instead of frames: no length is made up from
        // its bytes.
        let mut p = Parser::new();
        assert!(p.feed(br#"{"mes"#).unwrap().is_empty());
        let e = p.finish().unwrap_err();
        assert_eq!(
            e,
            FrameError::Truncated {
                offset: 0,
                have: 5,
                need: None
            }
        );
        assert!(
            e.to_string().contains("5 bytes arrived, fewer than the 12"),
            "{e}"
        );
        // After a whole message: the offset of the cut one.
        let mut two = m.clone();
        two.extend(&m[..5]);
        let mut p = Parser::new();
        assert_eq!(p.feed(&two).unwrap().len(), 1);
        assert!(matches!(
            p.finish(),
            Err(FrameError::Truncated { offset, have: 5, .. }) if offset == m.len() as u64
        ));
        // Nothing left over: a clean end, also for an empty stream.
        assert!(Parser::new().finish().is_ok());
        let mut p = Parser::new();
        p.feed(&m).unwrap();
        assert!(p.finish().is_ok());
    }

    /// A prelude with a valid checksum.
    fn prelude(total: u32, headers: u32) -> Vec<u8> {
        let mut b = total.to_be_bytes().to_vec();
        b.extend(headers.to_be_bytes());
        let crc = crate::crypto::crc32(&b);
        b.extend(crc.to_be_bytes());
        b
    }

    #[test]
    fn impossible_lengths_are_refused() {
        let e = Parser::new().feed(&prelude(15, 0)).unwrap_err();
        assert_eq!(
            e,
            FrameError::TooShort {
                offset: 0,
                total: 15
            }
        );
        let e = Parser::new().feed(&prelude(40, 25)).unwrap_err();
        assert_eq!(
            e,
            FrameError::HeadersTooLong {
                offset: 0,
                headers: 25,
                total: 40
            }
        );
        assert!(
            e.to_string().contains("25 bytes of headers do not fit"),
            "{e}"
        );
        // 24 bytes of headers fit exactly in a 40-byte message.
        assert!(Parser::new().feed(&prelude(40, 24)).unwrap().is_empty());
    }

    /// A message with `block` as its header bytes, checksums right.
    fn with_header_block(block: &[u8]) -> Vec<u8> {
        let total = (16 + block.len()) as u32;
        let mut b = prelude(total, block.len() as u32);
        b.extend(block);
        let crc = crate::crypto::crc32(&b);
        b.extend(crc.to_be_bytes());
        b
    }

    #[test]
    fn bad_headers_are_refused() {
        let cases: [(&[u8], &str); 7] = [
            (b"\x00", "has no name"),
            (b"\x05:da", "a header name needs 5 bytes"),
            (b"\x01a", "the value of header \"a\" needs 1 bytes"),
            (b"\x01a\x0a", "unknown type 10"),
            (b"\x01a\x07\x00\x09abc", "needs 9 bytes"),
            (b"\x01a\x07\x00\x02\xff\xfe", "is not UTF-8"),
            (b"\x01a\x00\x01a\x01", "appears twice"),
        ];
        for (block, want) in cases {
            let e = Parser::new().feed(&with_header_block(block)).unwrap_err();
            assert!(
                matches!(e, FrameError::BadHeader { offset: 0, .. }),
                "{e:?}"
            );
            assert!(e.to_string().contains(want), "{block:?}: {e}");
        }
        assert!(matches!(
            Parser::new().feed(&with_header_block(b"\x01\xff\x00")),
            Err(FrameError::BadHeader { .. })
        ));
        // A value running exactly to the end is fine.
        let ok = Parser::new()
            .feed(&with_header_block(b"\x01a\x07\x00\x03abc"))
            .unwrap();
        assert_eq!(ok[0].header_str("a"), Some("abc"));
    }

    #[test]
    fn many_distinct_headers_are_read_in_linear_time() {
        // 200,000 distinct 3-byte names of type 0 (5 bytes each, a 1 MB
        // block): checking each name against every earlier one would take
        // about 2e10 comparisons inside one `feed`, where nothing can stop
        // it; the repeated-name check must stay linear.
        const ALNUM: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        let n = 200_000;
        let mut block = Vec::with_capacity(n * 5 + 5);
        for i in 0..n {
            let name = [
                ALNUM[i % 62],
                ALNUM[(i / 62) % 62],
                ALNUM[(i / (62 * 62)) % 62],
            ];
            block.push(3);
            block.extend_from_slice(&name);
            block.push(0);
        }
        let started = std::time::Instant::now();
        let ms = Parser::new().feed(&with_header_block(&block)).unwrap();
        assert_eq!(ms[0].headers.len(), n);
        assert_eq!(ms[0].headers[n - 1].0, "n1q");
        // The same block with the first name again at the end: refused.
        block.extend_from_slice(b"\x03000\x00");
        let e = Parser::new().feed(&with_header_block(&block)).unwrap_err();
        assert!(
            e.to_string().contains("the header \"000\" appears twice"),
            "{e}"
        );
        // Generous (a linear check takes well under a second in a debug
        // build); the quadratic one takes minutes.
        assert!(
            started.elapsed() < std::time::Duration::from_secs(30),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn headers_over_the_service_limit_are_accepted() {
        // 131,073 bytes of headers, one more than a service may send:
        // clients must not check it. Three byte arrays of 43,686 bytes,
        // 5 bytes of name, type and length each.
        let value = |b: u8| Value::Bytes(vec![b; 43_686]);
        let headers = [("a", value(1)), ("b", value(2)), ("c", value(3))];
        let bytes = encode(&headers, br#"{"ok":true}"#).unwrap();
        assert_eq!(u32::from_be_bytes(bytes[4..8].try_into().unwrap()), 131_073);
        let ms = all(&mut Parser::new(), &bytes);
        assert_eq!(ms.len(), 1);
        assert_eq!(ms[0].headers.len(), 3);
        assert_eq!(ms[0].headers[2].1, value(3));
    }

    #[test]
    fn payload_over_the_service_limit_is_accepted() {
        // 25,165,825 bytes: one over the 24 MiB a service may send.
        let payload = vec![b'x'; 25_165_825];
        let bytes = encode(&[(":event-type", Value::Str("big".into()))], &payload).unwrap();
        let ms = all(&mut Parser::new(), &bytes);
        assert_eq!(ms[0].payload.len(), 25_165_825);
    }

    #[test]
    fn absurd_lengths_are_refused_before_allocating() {
        let mut p = Parser::new();
        let e = p.feed(&prelude(0xFFFF_FFF0, 0)).unwrap_err();
        assert_eq!(
            e,
            FrameError::TooLarge {
                offset: 0,
                total: 0xFFFF_FFF0
            }
        );
        assert!(e.to_string().contains("at most 67108864 bytes"), "{e}");
        // Nothing was reserved for the announced length, and the buffer is
        // let go.
        assert_eq!(p.buf.capacity(), 0);
        // One byte over the guard is refused; the guard itself is not
        // (the parser waits for the bytes, holding only those that came).
        let mut p = Parser::new();
        assert!(matches!(
            p.feed(&prelude(MAX_MESSAGE + 1, 0)),
            Err(FrameError::TooLarge { .. })
        ));
        let mut p = Parser::new();
        assert!(p.feed(&prelude(MAX_MESSAGE, 0)).unwrap().is_empty());
        assert!(p.buf.capacity() < 1024, "{}", p.buf.capacity());
        // A damaged prelude announcing a huge length: the checksum fails
        // first, so the length is never trusted.
        let mut b = prelude(0xFFFF_FFF0, 0);
        b[11] ^= 1;
        assert!(matches!(
            Parser::new().feed(&b),
            Err(FrameError::PreludeChecksum { .. })
        ));
    }

    #[test]
    fn exception_and_error_become_exception_events() {
        let m = |headers: &[(&str, Value)], payload: &str| {
            let bytes = encode(headers, payload.as_bytes()).unwrap();
            to_sse(&all(&mut Parser::new(), &bytes)[0])
        };
        let s = |t: &str| Value::Str(t.into());
        let e = m(
            &[
                (":message-type", s("exception")),
                (":exception-type", s("throttlingException")),
                (":content-type", s("application/json")),
            ],
            r#"{"message":"Too many requests, please wait before trying again."}"#,
        );
        assert_eq!(e.event, "exception");
        let v: Json = serde_json::from_str(&e.data).unwrap();
        assert_eq!(v["__type"], "throttlingException");
        assert_eq!(
            v["message"],
            "Too many requests, please wait before trying again."
        );
        // A payload that is not a JSON object becomes the message.
        let e = m(
            &[
                (":message-type", s("exception")),
                (":exception-type", s("internalServerException")),
            ],
            "boom",
        );
        let v: Json = serde_json::from_str(&e.data).unwrap();
        assert_eq!(
            (v["__type"].as_str(), v["message"].as_str()),
            (Some("internalServerException"), Some("boom"))
        );
        let e = m(
            &[
                (":message-type", s("error")),
                (":error-code", s("InternalFailure")),
                (":error-message", s("An internal error occurred")),
            ],
            "",
        );
        assert_eq!(e.event, "exception");
        let v: Json = serde_json::from_str(&e.data).unwrap();
        assert_eq!(v["__type"], "InternalFailure");
        assert_eq!(v["message"], "An internal error occurred");
        // An event: its type and its payload.
        let e = m(
            &[
                (":message-type", s("event")),
                (":event-type", s("messageStop")),
            ],
            r#"{"stopReason":"end_turn"}"#,
        );
        assert_eq!(
            e,
            sse::Event {
                event: "messageStop".into(),
                data: r#"{"stopReason":"end_turn"}"#.into()
            }
        );
        // No message type: a nameless event no decoder reads.
        assert_eq!(m(&[], "x").event, "");
    }

    // The client's framing: an event stream reaches the decoder of the
    // provider's wire format through `Client::turn_framed`.

    mod client_framing {
        use super::*;
        use crate::auth::MapEnv;
        use crate::chat::{ChatRequest, Event, Message as ChatMessage, Turn};
        use crate::client::{Client, TurnError};
        use crate::http::{HttpError, HttpHead, HttpRequest, Transport};
        use crate::secrets::{Helpers, MemoryStore, SecretStore};
        use std::sync::Mutex;
        use std::sync::atomic::AtomicBool;

        /// Binary answers in turn: status and body, sent in chunks of 7
        /// bytes; how many bytes of each body the client read.
        struct Script(Mutex<Vec<(u16, Vec<u8>)>>, Mutex<Vec<usize>>);

        impl Transport for Script {
            fn send(
                &self,
                _: &HttpRequest,
                sink: &mut dyn FnMut(&[u8]) -> bool,
                _: &AtomicBool,
            ) -> Result<HttpHead, HttpError> {
                let (status, body) = self.0.lock().unwrap().remove(0);
                let mut read = 0;
                for c in body.chunks(7) {
                    read += c.len();
                    if !sink(c) {
                        self.1.lock().unwrap().push(read);
                        return Err(HttpError::Cancelled);
                    }
                }
                self.1.lock().unwrap().push(read);
                Ok(HttpHead {
                    status,
                    headers: Vec::new(),
                })
            }
        }

        /// The Anthropic stream of "Hi" (the client tests' `OK`), each
        /// event in an event-stream message.
        fn anthropic_hi() -> Vec<Vec<u8>> {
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
            .map(|(kind, data)| event(kind, data))
            .collect()
        }

        /// One turn read as an event stream: the result, the events and
        /// how many bytes of each answer were read.
        fn turn(answers: Vec<(u16, Vec<u8>)>) -> (Result<Turn, TurnError>, Vec<Event>, Vec<usize>) {
            let t = Script(Mutex::new(answers), Mutex::new(Vec::new()));
            let store = MemoryStore::default();
            let p = crate::providers::presets().remove(0).provider;
            store.set(&crate::secrets::key_name(&p.id), "sk").unwrap();
            let helpers = Helpers::default();
            let env = MapEnv::empty();
            let c = Client {
                transport: &t,
                secrets: &store,
                helpers: &helpers,
                env: &env,
            };
            let msgs = [ChatMessage::user("hi")];
            let mut events = Vec::new();
            let r = c.turn_framed(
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
                &mut |e| events.push(e),
            );
            let read = t.1.lock().unwrap().clone();
            (r, events, read)
        }

        #[test]
        fn event_stream_answers_reach_the_decoder() {
            let (r, events, _) = turn(vec![(200, anthropic_hi().concat())]);
            let t = r.unwrap();
            assert_eq!(t.message.text(), "Hi");
            assert_eq!(t.usage.output, 2);
            assert!(
                events
                    .iter()
                    .any(|e| matches!(e, Event::Text(s) if s == "Hi"))
            );
            // Amazon Bedrock's presets answer in the event stream, every
            // other one in Server-Sent Events.
            for preset in crate::providers::presets() {
                let bedrock = preset.provider.id.starts_with("bedrock-");
                assert_eq!(
                    crate::providers::framing(&preset.provider),
                    if bedrock {
                        Framing::EventStream
                    } else {
                        Framing::Sse
                    },
                    "{}",
                    preset.title
                );
            }
        }

        #[test]
        fn damaged_streams_are_tried_again_only_before_anything_was_shown() {
            // Damaged at the first message: nothing shown, tried again.
            let mut first = anthropic_hi().concat();
            first[20] ^= 0x10;
            let (r, events, read) = turn(vec![(200, first), (200, anthropic_hi().concat())]);
            assert_eq!(r.unwrap().message.text(), "Hi");
            assert!(
                matches!(&events[0], Event::Notice(n)
                    if n.starts_with("the answer could not be read: the event-stream message at byte 0 is damaged")
                        && n.ends_with("; trying again")),
                "{events:?}"
            );
            assert_eq!(read.len(), 2);
            // Damaged after "Hi" was shown: the turn ends with the reason,
            // and reading stops at the damaged message.
            let parts = anthropic_hi();
            let mut late = parts[..3].concat();
            let mut bad = parts[3].clone();
            bad[30] ^= 0x01;
            let at = late.len();
            late.extend(&bad);
            late.extend(vec![0u8; 4096]);
            let (r, _, read) = turn(vec![(200, late.clone()), (200, anthropic_hi().concat())]);
            let Err(TurnError::Stream(why)) = r else {
                panic!("{r:?}");
            };
            assert!(
                why.contains(&format!("the event-stream message at byte {at} is damaged")),
                "{why}"
            );
            assert_eq!(read.len(), 1, "not tried again");
            assert!(
                read[0] < late.len(),
                "stopped at the damage, read {}",
                read[0]
            );
            // Cut off after "Hi": the same, from the end of the stream.
            let cut = parts[..3].concat();
            let mut short = cut.clone();
            short.extend(&parts[3][..20]);
            let (r, _, _) = turn(vec![(200, short)]);
            let Err(TurnError::Stream(why)) = r else {
                panic!("{r:?}");
            };
            assert!(
                why.contains(&format!(
                    "the event stream ended inside the event-stream message at byte {}: 20 of its {} \
                     bytes arrived",
                    cut.len(),
                    parts[3].len()
                )),
                "{why}"
            );
        }

        #[test]
        fn refusals_keep_their_json_error_body() {
            // A request refused before the stream: the body is JSON, not
            // frames, and its message is what the user sees.
            let body = br#"{"message":"The provided model identifier is invalid."}"#.to_vec();
            let (r, events, read) = turn(vec![(400, body.clone())]);
            assert_eq!(
                r.unwrap_err(),
                TurnError::Status {
                    code: 400,
                    message: "The provided model identifier is invalid.".into()
                }
            );
            assert!(events.is_empty(), "{events:?}");
            assert_eq!(read, [body.len()], "the whole body was read");
        }
    }

    #[test]
    fn encode_refuses_what_cannot_be_framed() {
        let long = "n".repeat(256);
        assert!(encode(&[(long.as_str(), Value::True)], b"").is_err());
        assert!(encode(&[("", Value::True)], b"").is_err());
        assert!(encode(&[("a", Value::True), ("a", Value::False)], b"").is_err());
        let e = encode(&[("a", Value::Bytes(vec![0; 65_536]))], b"").unwrap_err();
        assert!(e.to_string().contains("at most 65535 fit"), "{e}");
        assert!(encode(&[("a", Value::Bytes(vec![0; 65_535]))], b"").is_ok());
        let e = encode(&[], &vec![0; MAX_MESSAGE as usize]).unwrap_err();
        assert!(e.to_string().contains("larger than"), "{e}");
    }
}
