//! A minimal reader of Server-Sent Events, the form a Streamable HTTP
//! server's answers can take (`Content-Type: text/event-stream`).
//!
//! It follows the WHATWG "event stream" parsing rules as far as the MCP
//! client needs them: lines end in CRLF, LF or a lone CR (also when the
//! two halves of a CRLF arrive in different pieces); a line starting with
//! `:` is a comment; `data:` lines of one event are joined with newlines;
//! a blank line ends an event, and an event without data is not handed
//! out. Unlike a provider's stream, the `id:` and `retry:` fields are
//! kept: a 2025 server may close the stream after an event with an id,
//! and the client then asks for the rest with `Last-Event-ID`, waiting
//! the `retry` time first.

/// One event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Event {
    /// Its `event:` type (empty when none was given, which means
    /// `message`).
    pub event: String,
    /// Its data, the `data:` lines joined with newlines.
    pub data: String,
    /// The last event id at the time of this event (ids carry over from
    /// one event to the next until a new one is given).
    pub id: Option<String>,
}

/// Longest line kept (bytes). A longer one is cut there; the message it
/// held then fails to parse and is reported as such. An OpenStation
/// choice, the size of the longest message the stdio side reads.
const MAX_LINE: usize = 32 * 1024 * 1024;

/// The UTF-8 byte order mark.
const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// Reads an event stream piece by piece.
#[derive(Debug, Default)]
pub(crate) struct Parser {
    /// The line read so far.
    line: Vec<u8>,
    /// The last piece ended in a CR: an LF at the start of the next is
    /// the second half of the same line end.
    after_cr: bool,
    /// The start is behind (a byte order mark only counts there).
    started: bool,
    /// Bytes of a byte order mark matched so far at the start.
    bom: usize,
    /// The event read so far.
    event: String,
    data: Vec<String>,
    /// The last event id given (`None`: none, or an empty one).
    last_id: Option<String>,
    /// The reconnection time the server asked for, in milliseconds.
    retry: Option<u64>,
}

impl Parser {
    /// Read the next piece; the events it completes.
    pub(crate) fn feed(&mut self, chunk: &[u8]) -> Vec<Event> {
        let mut out = Vec::new();
        for &b in chunk {
            if !self.started {
                // A byte order mark at the very start is skipped, also
                // when it arrives in pieces.
                if b == BOM[self.bom] {
                    self.bom += 1;
                    if self.bom == BOM.len() {
                        self.started = true;
                    }
                    continue;
                }
                self.started = true;
                for &m in &BOM[..self.bom] {
                    self.byte(m, &mut out);
                }
            }
            self.byte(b, &mut out);
        }
        out
    }

    fn byte(&mut self, b: u8, out: &mut Vec<Event>) {
        if self.after_cr {
            self.after_cr = false;
            if b == b'\n' {
                return;
            }
        }
        match b {
            b'\r' => {
                self.after_cr = true;
                self.end_line(out);
            }
            b'\n' => self.end_line(out),
            _ => {
                if self.line.len() < MAX_LINE {
                    self.line.push(b);
                }
            }
        }
    }

    /// The last event id the server gave, if any.
    pub(crate) fn last_id(&self) -> Option<&str> {
        self.last_id.as_deref()
    }

    /// The reconnection time the server asked for (milliseconds).
    pub(crate) fn retry(&self) -> Option<u64> {
        self.retry
    }

    fn end_line(&mut self, out: &mut Vec<Event>) {
        let line = std::mem::take(&mut self.line);
        if line.is_empty() {
            self.dispatch(out);
            return;
        }
        if line[0] == b':' {
            return;
        }
        let text = String::from_utf8_lossy(&line);
        let (field, value) = match text.split_once(':') {
            Some((field, value)) => (field, value.strip_prefix(' ').unwrap_or(value)),
            None => (text.as_ref(), ""),
        };
        match field {
            "event" => value.clone_into(&mut self.event),
            "data" => self.data.push(value.to_owned()),
            // An id holding NUL is ignored; an empty one clears it.
            "id" if !value.contains('\0') => {
                self.last_id = (!value.is_empty()).then(|| value.to_owned());
            }
            "retry" if !value.is_empty() && value.bytes().all(|c| c.is_ascii_digit()) => {
                // Digits too many for a number of milliseconds: the
                // longest wait there is.
                self.retry = Some(value.parse().unwrap_or(u64::MAX));
            }
            _ => {}
        }
    }

    fn dispatch(&mut self, out: &mut Vec<Event>) {
        let event = std::mem::take(&mut self.event);
        if self.data.is_empty() {
            return;
        }
        let data = std::mem::take(&mut self.data).join("\n");
        out.push(Event {
            event,
            data,
            id: self.last_id.clone(),
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn ev(event: &str, data: &str, id: Option<&str>) -> Event {
        Event {
            event: event.to_owned(),
            data: data.to_owned(),
            id: id.map(str::to_owned),
        }
    }

    #[test]
    fn sse_reader_handles_split_chunks_comments_and_crlf() {
        let stream: &[u8] = b"\xEF\xBB\xBF: a comment, then a priming event with an id only\r\n\
id: e1\r\n\
retry: 2500\r\n\
data:\r\n\
\r\n\
: the event above had an empty data line, so it counts\r\n\
event: message\n\
data: {\"a\":\n\
data:  1}\n\
\n\
retry: soon\r\
data:no space\r\
id: e2\r\
\r\
nofield\n\
id: bad\0id\n\
data: last\n\
\n\
id\n\
data: no id\n\
\n\
data: never ended";
        let want = vec![
            ev("", "", Some("e1")),
            ev("message", "{\"a\":\n 1}", Some("e1")),
            ev("", "no space", Some("e2")),
            ev("", "last", Some("e2")),
            ev("", "no id", None),
        ];

        // In one piece.
        let mut whole = Parser::default();
        assert_eq!(whole.feed(stream), want);
        assert_eq!(whole.retry(), Some(2500), "\"soon\" is not a number");
        assert_eq!(whole.last_id(), None, "an empty id clears it");

        // Split at every place, CRLF halves and the byte order mark
        // included: the same events.
        for cut in 0..=stream.len() {
            let mut p = Parser::default();
            let mut got = p.feed(&stream[..cut]);
            got.extend(p.feed(&stream[cut..]));
            assert_eq!(got, want, "cut at {cut}");
        }

        // One byte at a time.
        let mut p = Parser::default();
        let got: Vec<Event> = stream.iter().flat_map(|b| p.feed(&[*b])).collect();
        assert_eq!(got, want);

        // The id and the retry time are known as soon as their lines are
        // read, before any event is handed out.
        let mut p = Parser::default();
        assert!(p.feed(b"id: 7\nretry: 10\n").is_empty());
        assert_eq!(p.last_id(), Some("7"));
        assert_eq!(p.retry(), Some(10));
        // Without data nothing is handed out, but the id holds.
        assert!(p.feed(b"\n").is_empty());
        assert_eq!(p.feed(b"data: x\n\n"), vec![ev("", "x", Some("7"))]);
    }
}
