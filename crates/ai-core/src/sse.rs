//! Server-Sent Events (the WHATWG HTML "event stream" format): `event:`,
//! `data:` (several lines joined with newlines), `id:` and comments (`:`),
//! an empty line ending each event; `\n`, `\r\n` and `\r` all end lines.
//! Fed with chunks as they arrive, split anywhere.

/// One event.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Event {
    /// Its type (`message` when none was given).
    pub event: String,
    /// Its data.
    pub data: String,
}

/// Reads events from chunks.
#[derive(Debug, Default)]
pub struct Parser {
    buf: Vec<u8>,
    event: String,
    data: Vec<String>,
    /// The last byte was a `\r` (a `\n` right after it ends nothing).
    after_cr: bool,
}

impl Parser {
    /// A parser at the start of a stream.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed bytes; the events they complete.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut out = Vec::new();
        for &b in bytes {
            if self.after_cr && b == b'\n' {
                self.after_cr = false;
                continue;
            }
            self.after_cr = b == b'\r';
            if b == b'\n' || b == b'\r' {
                let line = String::from_utf8_lossy(&self.buf).into_owned();
                self.buf.clear();
                if let Some(e) = self.line(&line) {
                    out.push(e);
                }
            } else {
                self.buf.push(b);
            }
        }
        out
    }

    /// The event still open when the stream ends (a last event without
    /// its empty line).
    pub fn finish(&mut self) -> Option<Event> {
        if !self.buf.is_empty() {
            let line = String::from_utf8_lossy(&self.buf).into_owned();
            self.buf.clear();
            if let Some(e) = self.line(&line) {
                return Some(e);
            }
        }
        self.dispatch()
    }

    fn line(&mut self, line: &str) -> Option<Event> {
        if line.is_empty() {
            return self.dispatch();
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = value.to_owned(),
            "data" => self.data.push(value.to_owned()),
            _ => {}
        }
        None
    }

    fn dispatch(&mut self) -> Option<Event> {
        if self.data.is_empty() {
            self.event.clear();
            return None;
        }
        let e = Event {
            event: if self.event.is_empty() {
                "message".to_owned()
            } else {
                std::mem::take(&mut self.event)
            },
            data: self.data.join("\n"),
        };
        self.data.clear();
        Some(e)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn events_split_anywhere_and_any_line_ending() {
        let text = "event: message_start\r\ndata: {\"a\":1}\r\n\r\n: ping\n\ndata: line1\ndata: line2\n\nevent: x\rdata: y\r\r";
        let mut all = Vec::new();
        let mut p = Parser::new();
        for chunk in text.as_bytes().chunks(3) {
            all.extend(p.feed(chunk));
        }
        assert_eq!(all.len(), 3, "{all:?}");
        assert_eq!(all[0].event, "message_start");
        assert_eq!(all[0].data, "{\"a\":1}");
        assert_eq!(all[1].event, "message");
        assert_eq!(all[1].data, "line1\nline2");
        assert_eq!((all[2].event.as_str(), all[2].data.as_str()), ("x", "y"));
        let mut p = Parser::new();
        assert!(p.feed(b"data: [DONE]").is_empty());
        assert_eq!(p.finish().unwrap().data, "[DONE]");
    }
}
