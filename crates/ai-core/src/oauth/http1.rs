//! The few pieces of plain HTTP/1.1 the sign-in code speaks itself, on
//! this computer only: the loopback listener that receives the browser's
//! answer, the mock sign-in server and its plain transport.
//!
//! The bytes of a head are read by `codec::http1`, the one HTTP/1.1 reader
//! of the workspace, by its loose rules ([`Rules::Loose`]): what this
//! module's own reader took before the readers were joined, and nothing
//! more or less. CRLF ends a line and `\r\n\r\n` the head, the head is
//! UTF-8, a line without a colon is left out, `Content-Length` is the first
//! one. No chunked bodies, no continuation lines, no pipelining.
//!
//! What stays here is not about the bytes of one message: the waiting
//! (patience, a stop flag) on sockets that do not wait, the limit counted
//! between reads, and the pages the browser is shown.

use codec::http1::{self, Rules};
use std::io::{ErrorKind, Read};
use std::time::{Duration, Instant};

/// Where the head of a message ends: the index just after its empty line
/// (`\r\n\r\n`), if it has arrived.
pub(super) fn head_end(buf: &[u8]) -> Option<usize> {
    http1::head_end(buf, Rules::Loose)
}

/// A message head, its start line and its header lines, read by the loose
/// rules. `Debug` shows the header names and no value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Head(http1::Head);

impl Head {
    /// A header's value (names ignore case).
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.0.header(name)
    }

    /// Names and values as written, both trimmed.
    pub(super) fn headers(&self) -> &[(String, String)] {
        &self.0.headers
    }

    /// The names and values, for a caller that keeps them.
    pub(super) fn into_headers(self) -> Vec<(String, String)> {
        self.0.headers
    }

    /// The method and target of a request line (`GET /cb?code=x
    /// HTTP/1.1`); `None` when the start line is not one.
    pub(super) fn request_line(&self) -> Option<(&str, &str)> {
        self.0.request_line()
    }

    /// The status of a status line (`HTTP/1.1 302 Found`).
    pub(super) fn status(&self) -> Option<u16> {
        self.0.status_line(Rules::Loose).map(|line| line.status)
    }

    /// The body length the head announces: `Ok(None)` without
    /// `Content-Length`, an error when it cannot be read.
    pub(super) fn content_length(&self) -> Result<Option<usize>, String> {
        let not_a_number = || "the Content-Length header is not a number".to_owned();
        match self.0.content_length(Rules::Loose) {
            Ok(None) => Ok(None),
            Ok(Some(length)) => usize::try_from(length)
                .map(Some)
                .map_err(|_| not_a_number()),
            Err(_) => Err(not_a_number()),
        }
    }
}

/// Read the head bytes (the empty line included) as a [`Head`]. `None`
/// when the bytes are not text, have no start line or no empty line.
pub(super) fn parse_head(bytes: &[u8]) -> Option<Head> {
    http1::parse_head(bytes, Rules::Loose).ok().map(Head)
}

/// A whole response: the status line, the given headers, `Content-Length`,
/// `Connection: close`, the body.
pub(super) fn response(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    http1::response(status, headers, body, true)
}

/// Text made safe inside HTML: `&`, `<`, `>`, `"` and `'` as entities.
pub(super) fn html_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

/// A one-paragraph HTML page that shows `text` (escaped), also as its title.
pub(super) fn page(text: &str) -> String {
    let text = html_escape(text);
    format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"><title>{text}</title></head>\
         <body><p>{text}</p></body></html>\n"
    )
}

/// The read went nowhere this time (a timeout of the socket, or nothing
/// there yet on a socket that does not wait): try again.
pub(super) fn is_retry(kind: ErrorKind) -> bool {
    matches!(
        kind,
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

/// Read from a socket whose read timeout is short until a head has
/// arrived. Returns the head and the bytes read after it (the start of the
/// body).
///
/// `give_up` is asked after every read that timed out; reading stops with
/// an error when it says so, when the peer closes before the head, when
/// `limit` bytes came without an empty line, or after `patience`.
pub(super) fn read_head(
    r: &mut impl Read,
    limit: usize,
    patience: Duration,
    give_up: &dyn Fn() -> bool,
) -> Result<(Head, Vec<u8>), String> {
    let started = Instant::now();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(end) = head_end(&buf) {
            let head =
                parse_head(&buf[..end]).ok_or_else(|| "the message head is broken".to_owned())?;
            return Ok((head, buf[end..].to_vec()));
        }
        if buf.len() > limit {
            return Err(format!("the message head is longer than {limit} bytes"));
        }
        match r.read(&mut chunk) {
            Ok(0) => return Err("the connection closed before the message head".to_owned()),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if is_retry(e.kind()) => {
                if give_up() {
                    return Err("stopped".to_owned());
                }
                if started.elapsed() > patience {
                    return Err("no message head arrived in time".to_owned());
                }
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Read exactly `len` body bytes after `start` (the bytes that came with
/// the head), under the same rules as [`read_head`].
pub(super) fn read_body(
    r: &mut impl Read,
    mut start: Vec<u8>,
    len: usize,
    patience: Duration,
    give_up: &dyn Fn() -> bool,
) -> Result<Vec<u8>, String> {
    let started = Instant::now();
    let mut chunk = [0u8; 4096];
    while start.len() < len {
        match r.read(&mut chunk) {
            Ok(0) => return Err("the connection closed inside the body".to_owned()),
            Ok(n) => start.extend_from_slice(&chunk[..n]),
            Err(e) if is_retry(e.kind()) => {
                if give_up() {
                    return Err("stopped".to_owned());
                }
                if started.elapsed() > patience {
                    return Err("the body did not arrive in time".to_owned());
                }
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    start.truncate(len);
    Ok(start)
}

/// Whether an error of [`read_head`] or [`read_body`] means "stopped".
pub(super) fn is_stopped(e: &str) -> bool {
    e == "stopped"
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn heads_are_found_and_read() {
        assert_eq!(head_end(b"GET / HTTP/1.1\r\nHost: x\r\n\r\nbody"), Some(27));
        assert_eq!(head_end(b"GET / HTTP/1.1\r\nHost: x\r\n"), None);
        let h =
            parse_head(b"GET /cb?code=a HTTP/1.1\r\nHost: 127.0.0.1\r\nX-A:  b \r\n\r\n").unwrap();
        assert_eq!(h.request_line(), Some(("GET", "/cb?code=a")));
        assert_eq!(h.header("host"), Some("127.0.0.1"));
        assert_eq!(h.header("x-a"), Some("b"));
        assert_eq!(h.status(), None);
        // Not a request line: missing parts, another protocol, extra words.
        for start in ["GET /", "GET / HTTP/2", "GET  HTTP/1.1", "GET / HTTP/1.1 x"] {
            let h = parse_head(format!("{start}\r\n\r\n").as_bytes()).unwrap();
            assert_eq!(h.request_line(), None, "{start}");
        }
        let h =
            parse_head(b"HTTP/1.1 302 Found\r\nLocation: http://x/\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
        assert_eq!(h.status(), Some(302));
        assert_eq!(h.content_length(), Ok(Some(0)));
        assert_eq!(
            parse_head(b"HTTP/1.1 20 OK\r\n\r\n").unwrap().status(),
            None
        );
        assert!(
            parse_head(b"HTTP/1.1 200 OK\r\nContent-Length: x\r\n\r\n")
                .unwrap()
                .content_length()
                .is_err()
        );
        assert_eq!(parse_head(b"\r\n\r\n"), None);
        assert_eq!(parse_head(&[0xff, 0xfe, b'\r', b'\n']), None);
    }

    #[test]
    fn responses_carry_length_and_close_and_pages_are_escaped() {
        let r = response(404, &[("Content-Type", "text/plain")], b"nothing");
        assert_eq!(
            String::from_utf8(r).unwrap(),
            "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: 7\r\n\
             Connection: close\r\n\r\nnothing"
        );
        assert_eq!(
            html_escape(r#"<a href="x">&'</a>"#),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;&lt;/a&gt;"
        );
        let p = page("Done <b>");
        assert!(p.contains("<p>Done &lt;b&gt;</p>"), "{p}");
        assert!(!p.contains("<b>"), "{p}");
    }

    #[test]
    fn heads_and_bodies_are_read_in_pieces() {
        let mut input: &[u8] = b"POST /token HTTP/1.1\r\nContent-Length: 5\r\n\r\nab";
        let (head, rest) = read_head(&mut input, 1024, Duration::from_secs(1), &|| false).unwrap();
        assert_eq!(head.request_line(), Some(("POST", "/token")));
        assert_eq!(rest, b"ab");
        // The body is short: the reader runs out and says so.
        assert!(
            read_body(&mut input, rest.clone(), 5, Duration::from_secs(1), &|| {
                false
            })
            .is_err()
        );
        let mut more: &[u8] = b"cdeEXTRA";
        assert_eq!(
            read_body(&mut more, rest, 5, Duration::from_secs(1), &|| false).unwrap(),
            b"abcde"
        );
        // Too long a head, and a head cut by the peer.
        let long = vec![b'a'; 5000];
        assert!(read_head(&mut &long[..], 1024, Duration::from_secs(1), &|| false).is_err());
        assert!(
            read_head(
                &mut &b"GET / HTTP/1.1\r\n"[..],
                1024,
                Duration::from_secs(1),
                &|| false
            )
            .is_err()
        );
    }
}
