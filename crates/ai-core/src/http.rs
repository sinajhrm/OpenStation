//! HTTP for the providers: a request, the head of the answer, and a
//! [`Transport`] that streams the body in chunks (Server-Sent Events arrive
//! as they are written).
//!
//! On Windows the transport is WinHTTP ([`crate::winhttp`]): the system's
//! proxy settings (automatic configuration, PAC, proxies that ask Windows to
//! sign in) and the company's root certificates work as in the browser.
//! Other systems have no transport yet (ADR-013: `ureq` + `rustls` there,
//! [UNVERIFIED] until built on them).

use std::sync::atomic::AtomicBool;

/// A request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// `POST`, `GET` …
    pub method: String,
    /// `https://host[:port]/path?query` (or `http://` for this computer).
    pub url: String,
    /// Headers (names as written).
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl HttpRequest {
    /// A JSON `POST`.
    #[must_use]
    pub fn post_json(url: impl Into<String>, body: &serde_json::Value) -> Self {
        Self {
            method: "POST".to_owned(),
            url: url.into(),
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: serde_json::to_vec(body).unwrap_or_default(),
        }
    }

    /// With one more header.
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// The request with secret header values hidden (for logs).
    #[must_use]
    pub fn redacted(&self) -> Self {
        let mut r = self.clone();
        for (k, v) in &mut r.headers {
            let k = k.to_ascii_lowercase();
            if k == "authorization" || k.contains("key") || k.contains("token") {
                *v = "••••".to_owned();
            }
        }
        if let Some(i) = r.url.find("key=") {
            r.url.truncate(i + 4);
            r.url.push_str("••••");
        }
        r
    }
}

/// The head of an answer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HttpHead {
    /// The status code.
    pub status: u16,
    /// Headers (names as sent).
    pub headers: Vec<(String, String)>,
}

impl HttpHead {
    /// A header's value (names ignore case).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Why a request got no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    /// The address cannot be read.
    BadUrl(String),
    /// Connecting, sending or reading failed (with the system's words).
    Io(String),
    /// Stopped by the user.
    Cancelled,
    /// No HTTPS on this system yet.
    Unsupported(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadUrl(u) => write!(f, "cannot read the address {u}"),
            Self::Io(e) => f.write_str(e),
            Self::Cancelled => f.write_str("stopped"),
            Self::Unsupported(e) => f.write_str(e),
        }
    }
}

/// Sends requests and streams the answers.
pub trait Transport: Send + Sync {
    /// Send `req`. Body chunks go to `sink` as they arrive (it returns
    /// `false` to stop reading); `cancel` is checked between chunks.
    ///
    /// # Errors
    /// No answer: see [`HttpError`].
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &AtomicBool,
    ) -> Result<HttpHead, HttpError>;
}

/// The parts of an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    /// `https` (or `http`).
    pub secure: bool,
    /// The host name or address.
    pub host: String,
    /// The port.
    pub port: u16,
    /// Path and query (`/v1/messages?x=1`).
    pub path: String,
}

impl Url {
    /// Read an `http(s)://` address.
    ///
    /// # Errors
    /// Not an `http` or `https` address.
    pub fn parse(url: &str) -> Result<Self, HttpError> {
        let bad = || HttpError::BadUrl(url.to_owned());
        let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = url.strip_prefix("http://") {
            (false, r)
        } else {
            return Err(bad());
        };
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => match rest.find('?') {
                Some(i) => (&rest[..i], &rest[i..]),
                None => (rest, "/"),
            },
        };
        let (host, port) = if let Some(h) = authority.strip_prefix('[') {
            let (h, p) = h.split_once(']').ok_or_else(bad)?;
            (h.to_owned(), p.strip_prefix(':'))
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) => (h.to_owned(), Some(p)),
                None => (authority.to_owned(), None),
            }
        };
        if host.is_empty() {
            return Err(bad());
        }
        let port = match port {
            Some(p) => p.parse().map_err(|_| bad())?,
            None if secure => 443,
            None => 80,
        };
        let path = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        };
        Ok(Self {
            secure,
            host,
            port,
            path,
        })
    }

    /// The host is this computer.
    #[must_use]
    pub fn is_local(&self) -> bool {
        self.host.eq_ignore_ascii_case("localhost")
            || self.host.starts_with("127.")
            || self.host == "::1"
    }
}

/// Names and values as `application/x-www-form-urlencoded` text
/// (`grant_type=refresh_token&scope=a+b`): the body of a form `POST` to a
/// token endpoint, or the query of an address built from parameters. The
/// pairs stay in the order given; a name may come more than once.
///
/// Written as the URL Standard's form serializer writes it
/// (<https://url.spec.whatwg.org/#urlencoded-serializing>): ASCII letters
/// and digits and `*`, `-`, `.`, `_` stay as they are, a space becomes
/// `+`, and every other byte of the UTF-8 text becomes `%XX` with
/// uppercase hexadecimal digits.
// ASSUMPTION: the M8 stage 3 plan names this function and quotes no encoding
// rule for it. The rule above is the URL Standard's "urlencoded serializing"
// (the address above, read 2026-12-23): its form percent-encode set and
// space as `+`. Logged for docs/decisions.md (M8 stage 3, primitives).
#[must_use]
pub fn form_urlencode(pairs: &[(&str, &str)]) -> String {
    fn push(out: &mut String, text: &str) {
        const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
        for &byte in text.as_bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                    out.push(char::from(byte));
                }
                b' ' => out.push('+'),
                _ => {
                    out.push('%');
                    out.push(char::from(DIGITS[usize::from(byte >> 4)]));
                    out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
                }
            }
        }
    }
    let mut out = String::new();
    for (i, (name, value)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        push(&mut out, name);
        out.push('=');
        push(&mut out, value);
    }
    out
}

/// The transport of this system.
#[must_use]
pub fn system() -> Box<dyn Transport> {
    #[cfg(windows)]
    {
        Box::new(crate::winhttp::WinHttp)
    }
    #[cfg(not(windows))]
    {
        Box::new(Unavailable)
    }
}

/// No transport (systems without one yet).
#[derive(Debug, Clone, Copy, Default)]
pub struct Unavailable;

impl Transport for Unavailable {
    fn send(
        &self,
        _: &HttpRequest,
        _: &mut dyn FnMut(&[u8]) -> bool,
        _: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        Err(HttpError::Unsupported(
            "AI providers over HTTPS are not built for this system yet (Windows only for now)"
                .to_owned(),
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read() {
        let u = Url::parse("https://api.anthropic.com/v1/messages").unwrap();
        assert!(u.secure);
        assert_eq!(
            (u.host.as_str(), u.port, u.path.as_str()),
            ("api.anthropic.com", 443, "/v1/messages")
        );
        let u = Url::parse("http://localhost:11434/v1/chat/completions?x=1").unwrap();
        assert_eq!(
            (u.port, u.path.as_str()),
            (11434, "/v1/chat/completions?x=1")
        );
        assert!(u.is_local());
        let u = Url::parse("http://[::1]:8080").unwrap();
        assert_eq!(
            (u.host.as_str(), u.port, u.path.as_str()),
            ("::1", 8080, "/")
        );
        assert!(Url::parse("ftp://x").is_err());
        assert!(Url::parse("https://:443/").is_err());
        let r = HttpRequest::post_json("https://x/y?key=secret", &serde_json::json!({}))
            .header("x-api-key", "sk-1")
            .header("Authorization", "Bearer t")
            .redacted();
        assert!(
            r.headers
                .iter()
                .all(|(k, v)| k == "Content-Type" || v == "••••")
        );
        assert!(!r.url.contains("secret"));
    }

    /// What a form reader makes of one encoded name or value: `+` is a
    /// space, `%XX` a byte.
    fn form_decode(text: &str) -> String {
        let mut bytes = Vec::new();
        let mut rest = text.as_bytes();
        while let [first, tail @ ..] = rest {
            rest = tail;
            match first {
                b'+' => bytes.push(b' '),
                b'%' => {
                    let digits = std::str::from_utf8(&rest[..2]).unwrap();
                    bytes.push(u8::from_str_radix(digits, 16).unwrap());
                    rest = &rest[2..];
                }
                other => bytes.push(*other),
            }
        }
        String::from_utf8(bytes).unwrap()
    }

    #[test]
    fn form_urlencode_follows_the_form_serializer() {
        assert_eq!(form_urlencode(&[]), "");
        assert_eq!(form_urlencode(&[("a", "")]), "a=");
        // A token endpoint's refresh form: the pairs in order, joined by
        // "&"; "/", "+" and "=" inside a value encoded, a space as "+".
        assert_eq!(
            form_urlencode(&[
                ("client_id", "id-1.apps.example.com"),
                ("client_secret", "s/e+c=r t"),
                ("refresh_token", "1//0abc-_~"),
                ("grant_type", "refresh_token"),
            ]),
            "client_id=id-1.apps.example.com&client_secret=s%2Fe%2Bc%3Dr+t\
             &refresh_token=1%2F%2F0abc-_%7E&grant_type=refresh_token"
        );
        // The characters that stay: letters, digits, "*", "-", ".", "_".
        assert_eq!(form_urlencode(&[("AZaz09", "*-._")]), "AZaz09=*-._");
        // Everything else is encoded, "~" and "!'()" included, with
        // uppercase digits; text beyond ASCII byte by byte as UTF-8.
        assert_eq!(
            form_urlencode(&[("x", "~!'()&=%#?:@,;$\"<>[]{}|\\^`\r\n")]),
            "x=%7E%21%27%28%29%26%3D%25%23%3F%3A%40%2C%3B%24%22%3C%3E%5B%5D%7B%7D%7C%5C%5E%60%0D%0A"
        );
        assert_eq!(
            form_urlencode(&[("caf\u{e9}", "\u{20ac} 5")]),
            "caf%C3%A9=%E2%82%AC+5"
        );
        // Names are encoded like values; a name may repeat.
        assert_eq!(
            form_urlencode(&[
                ("redirect uri", "http://127.0.0.1:8080/cb"),
                ("scope", "openid"),
                ("scope", "offline_access"),
            ]),
            "redirect+uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&scope=openid&scope=offline_access"
        );
    }

    #[test]
    fn form_urlencode_reads_back_for_every_character() {
        // Every ASCII character and some beyond, each alone and inside
        // text: the encoded form holds only characters that are safe in a
        // form body or a query, and a form reader gets the text back.
        let safe = |c: char| c.is_ascii_alphanumeric() || "*-._+%".contains(c);
        let samples = (0u8..=0x7f)
            .map(char::from)
            .chain(['\u{e9}', '\u{20ac}', '\u{1f916}']);
        for c in samples {
            for text in [c.to_string(), format!("a{c} {c}z")] {
                let coded = form_urlencode(&[(&text, &text)]);
                assert!(coded.chars().all(|x| safe(x) || x == '='), "{coded}");
                let (name, value) = coded.split_once('=').unwrap();
                assert_eq!(form_decode(name), text, "{coded}");
                assert_eq!(form_decode(value), text, "{coded}");
            }
        }
    }
}
