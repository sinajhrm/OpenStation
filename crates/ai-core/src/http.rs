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
}
