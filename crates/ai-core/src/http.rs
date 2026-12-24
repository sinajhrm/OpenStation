//! HTTP for the providers: a request, the head of the answer, and a
//! [`Transport`] that streams the body in chunks (Server-Sent Events arrive
//! as they are written).
//!
//! On Windows the transport is WinHTTP (`crate::winhttp`): the system's
//! proxy settings (automatic configuration, PAC, proxies that ask Windows to
//! sign in) and the company's root certificates work as in the browser.
//! On macOS and Linux it is the system's `curl` program ([`crate::curl`],
//! decision D8): the proxies of the environment and the system's
//! certificates. Both are behind [`system`].

use std::sync::atomic::AtomicBool;

/// A request.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HttpRequest {
    /// `POST`, `GET` …
    pub method: String,
    /// `https://host[:port]/path?query` (or `http://` for this computer).
    pub url: String,
    /// Headers (names as written).
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
    /// Why it is sent: the network guard ([`netguard::check`]) is asked
    /// about this purpose by the transport, immediately before it connects.
    /// A provider call by default; sign-in requests say
    /// [`netguard::Purpose::SignIn`].
    pub purpose: netguard::Purpose,
    /// How long the answer may keep the transport waiting, in
    /// milliseconds: for its head, and for the next piece of a streamed
    /// body (WinHTTP's receive time-out, which it was seen to end up to
    /// about 4 s late). Past it the request ends as
    /// [`HttpError::Unreachable`] with [`Reach::TimedOut`]. `None` (or 0):
    /// the transport's own default ([`DEFAULT_TIMEOUT_MS`]). A provider's
    /// turn sets it from the provider ([`crate::providers::timeout_ms`]).
    pub timeout_ms: Option<u32>,
}

/// How long a request with no [`HttpRequest::timeout_ms`] waits for its
/// answer: 5 minutes, since a streamed answer may be silent that long while
/// the model thinks.
pub const DEFAULT_TIMEOUT_MS: u32 = 300_000;

impl HttpRequest {
    /// A JSON `POST`.
    #[must_use]
    pub fn post_json(url: impl Into<String>, body: &serde_json::Value) -> Self {
        Self {
            method: "POST".to_owned(),
            url: url.into(),
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: serde_json::to_vec(body).unwrap_or_default(),
            purpose: netguard::Purpose::AiProvider,
            timeout_ms: None,
        }
    }

    /// A form `POST`: the names and values as
    /// `application/x-www-form-urlencoded` text (see [`form_urlencode`]),
    /// which is how a token endpoint is asked (RFC 6749 §4.1.3, §6).
    #[must_use]
    pub fn post_form(url: impl Into<String>, pairs: &[(&str, &str)]) -> Self {
        Self {
            method: "POST".to_owned(),
            url: url.into(),
            headers: vec![("Content-Type".to_owned(), FORM_TYPE.to_owned())],
            body: form_urlencode(pairs).into_bytes(),
            purpose: netguard::Purpose::AiProvider,
            timeout_ms: None,
        }
    }

    /// With one more header.
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// The request with its secrets hidden (for logs): the values of
    /// headers that sign in, and the values of secret parameters in the
    /// address and in a form body (keys, tokens, sign-in codes and hints:
    /// `key`, `code`, `refresh_token`, `id_token_hint`, `login_hint`,
    /// `code_verifier`, `client_secret` …).
    ///
    /// A body that is not a form (JSON) is left as it is, so a body must
    /// still never be logged: a chat holds the user's text, and a JSON
    /// sign-in body can hold a code.
    #[must_use]
    pub fn redacted(&self) -> Self {
        let mut r = self.clone();
        let mut is_form = false;
        for (k, v) in &mut r.headers {
            if k.eq_ignore_ascii_case("content-type") {
                is_form = v.trim().to_ascii_lowercase().starts_with(FORM_TYPE);
            }
            if is_secret_header(k) {
                *v = HIDDEN.to_owned();
            }
        }
        r.url = redact_url(&r.url);
        if is_form && let Ok(text) = std::str::from_utf8(&r.body) {
            r.body = redact_params(text).into_bytes();
        }
        r
    }
}

/// The content type of a form body.
pub(crate) const FORM_TYPE: &str = "application/x-www-form-urlencoded";

/// What stands in the place of a hidden value.
const HIDDEN: &str = "••••";

/// A header of this name carries a secret: `Authorization`, and every name
/// with `key` or `token` in it (`x-api-key`, `x-goog-api-key`,
/// `x-amz-security-token` …), names compared without case. The one rule
/// for both [`HttpRequest::redacted`] (which hides their values) and
/// [`send_following`] (which refuses a request that has one).
pub(crate) fn is_secret_header(name: &str) -> bool {
    let k = name.to_ascii_lowercase();
    k == "authorization" || k.contains("key") || k.contains("token")
}

/// A parameter of this name holds a secret: a key, a token, a password, a
/// sign-in code (`code`, `device_code`, `user_code`), a PKCE verifier, or a
/// hint that names the account (`id_token_hint`, `login_hint`). The public
/// half of PKCE (`code_challenge`) is not one.
fn is_secret_param(name: &str) -> bool {
    let name = pct_decode(name).to_ascii_lowercase();
    name == "code"
        || name == "code_verifier"
        || name.ends_with("_code")
        || name.ends_with("_hint")
        || ["key", "token", "secret", "password"]
            .iter()
            .any(|word| name.contains(word))
}

/// `name=value` parameters (joined by `&`, as in a query or a form body)
/// with the values of the secret ones hidden.
fn redact_params(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    // A "#" starts the fragment, which can hold parameters too.
    for piece in text.split_inclusive(['&', '#']) {
        let (part, separator) = if piece.ends_with(['&', '#']) {
            piece.split_at(piece.len() - 1)
        } else {
            (piece, "")
        };
        match part.split_once('=') {
            Some((name, _)) if is_secret_param(name) => {
                out.push_str(name);
                out.push('=');
                out.push_str(HIDDEN);
            }
            _ => out.push_str(part),
        }
        out.push_str(separator);
    }
    out
}

/// The address with the values of its secret parameters hidden.
pub(crate) fn redact_url(url: &str) -> String {
    let mut out = match url.find(['?', '#']) {
        Some(i) => format!("{}{}", &url[..=i], redact_params(&url[i + 1..])),
        None => url.to_owned(),
    };
    // A "key=" that is not a parameter of the query (inside the path, say):
    // nothing after it is kept.
    if let Some(i) = out.find("key=")
        && !out[i + 4..].starts_with(HIDDEN)
    {
        out.truncate(i + 4);
        out.push_str(HIDDEN);
    }
    out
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

/// Why a server could not be reached: the same few cases on every
/// transport (WinHTTP maps its error codes to them in `winhttp.rs`; a
/// transport for another system maps its own), so the client and the
/// window can tell "offline" apart from every other failure.
///
/// Not to be confused with [`netguard::Reach`], which says what a request
/// is about to do (for the network guard), not why it failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reach {
    /// The host name does not resolve (no network, no DNS, a wrong name).
    NoName,
    /// Connecting to the server failed (nothing listens there, or no
    /// route to it).
    NoConnection,
    /// The server did not answer within the request's time-out.
    TimedOut,
    /// The connection was reset or closed before the answer was complete.
    Reset,
    /// The secure connection could not be set up (the server's
    /// certificate, or the encryption, was not accepted).
    Certificate,
}

impl Reach {
    /// Every case, in a fixed order.
    pub const ALL: [Self; 5] = [
        Self::NoName,
        Self::NoConnection,
        Self::TimedOut,
        Self::Reset,
        Self::Certificate,
    ];

    /// What happened, as the end of "Cannot reach <host>: ...".
    #[must_use]
    pub fn sentence(self) -> &'static str {
        match self {
            Self::NoName => "the name does not resolve",
            Self::NoConnection => "the connection to the server failed",
            Self::TimedOut => "the server did not answer in time",
            Self::Reset => "the connection was reset or closed",
            Self::Certificate => {
                "the secure connection failed (its certificate or encryption was not accepted)"
            }
        }
    }

    /// What the user can do about it.
    #[must_use]
    pub fn advice(self) -> &'static str {
        match self {
            Self::NoName => {
                "check the network connection or the proxy; providers on this computer still work"
            }
            Self::NoConnection => "check the address and the port, and that the server is running",
            Self::TimedOut => {
                "the network or the server may be slow; try again, or give the provider a longer time-out"
            }
            Self::Reset => "the network or a proxy closed it; try again",
            Self::Certificate => {
                "check this computer's clock and, behind a company proxy, that its root certificate is installed"
            }
        }
    }

    /// The whole message for `host`: "cannot reach api.example.com: the
    /// name does not resolve; check the network connection or the proxy;
    /// providers on this computer still work".
    #[must_use]
    pub fn message(self, host: &str) -> String {
        format!(
            "cannot reach {host}: {}; {}",
            self.sentence(),
            self.advice()
        )
    }
}

/// The host of `url` as an error may name it: the host alone, from the
/// address with its secrets hidden (as [`HttpRequest::redacted`] hides
/// them), never the path, the query or a user name and password written
/// before an `@`. "the server" when the address cannot be read.
#[must_use]
pub fn error_host(url: &str) -> String {
    match Url::parse(&redact_url(url)) {
        Ok(u) => u
            .host
            .rsplit_once('@')
            .map_or(u.host.as_str(), |(_, host)| host)
            .to_owned(),
        Err(_) => "the server".to_owned(),
    }
}

/// Why a request got no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    /// The address cannot be read.
    BadUrl(String),
    /// Connecting, sending or reading failed (with the system's words).
    Io(String),
    /// The server could not be reached (see [`Reach`]).
    Unreachable {
        /// The host alone ([`error_host`]): never the path or the query,
        /// which can hold a key.
        host: String,
        /// Why.
        why: Reach,
    },
    /// Stopped by the user.
    Cancelled,
    /// No HTTPS on this system yet, or a request the sender does not send
    /// (one [`send_following`] refuses, a redirect from `https` to `http`).
    Unsupported(String),
    /// The network guard refused the request before anything was sent
    /// (the assistant is off, say); the text is its sentence.
    Denied(String),
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadUrl(u) => write!(f, "cannot read the address {u}"),
            Self::Io(e) => f.write_str(e),
            Self::Unreachable { host, why } => f.write_str(&why.message(host)),
            Self::Cancelled => f.write_str("stopped"),
            Self::Unsupported(e) | Self::Denied(e) => f.write_str(e),
        }
    }
}

impl From<netguard::Denied> for HttpError {
    fn from(d: netguard::Denied) -> Self {
        Self::Denied(d.why.to_owned())
    }
}

/// What a transport tells the network guard it is about to do for a
/// request to `url`: connect to its host and port.
#[must_use]
pub fn reach(url: &Url) -> netguard::Reach {
    netguard::Reach::Connect {
        host: url.host.clone(),
        port: url.port,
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
        // The address as an error shows it, with why it cannot be read: its
        // secret parameters hidden and a long one shown by its start (the
        // malformed-input harness found the whole address, keys and control
        // characters included, copied into the message; docs/decisions.md,
        // package REL-a3b).
        let refuse =
            |why: &str| HttpError::BadUrl(format!("{} ({why})", shown_text(&redact_url(url))));
        let (secure, rest) = if let Some(r) = url.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = url.strip_prefix("http://") {
            (false, r)
        } else {
            return Err(refuse("it does not start with http:// or https://"));
        };
        let (authority, path) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => match rest.find('?') {
                Some(i) => (&rest[..i], &rest[i..]),
                None => (rest, "/"),
            },
        };
        let (host, port) = if let Some(h) = authority.strip_prefix('[') {
            let (h, p) = h
                .split_once(']')
                .ok_or_else(|| refuse("its IPv6 address has no closing ]"))?;
            (h.to_owned(), p.strip_prefix(':'))
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) => (h.to_owned(), Some(p)),
                None => (authority.to_owned(), None),
            }
        };
        if host.is_empty() {
            return Err(refuse("it names no host"));
        }
        let port = match port {
            Some(p) => p
                .parse()
                .map_err(|_| refuse("its port is not a whole number from 0 to 65535"))?,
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

/// How many characters of a piece of input an error message shows.
const SHOWN_CHARS: usize = 96;

/// A piece of received or typed text as an error message shows it: in
/// double quotes, each control character as `?` (copied as it is, a NUL or
/// an escape sequence garbles the line it is shown on) and a double quote
/// inside as `'` (so the quotes around it stay a pair), and when it is
/// longer than 96 characters its first 96 followed by `... (<n> bytes
/// long)` — the rule of the backup crate's `safe_path::shown`, without
/// Rust's escapes.
pub(crate) fn shown_text(text: &str) -> String {
    let clean = |s: &str| -> String {
        s.chars()
            .map(|c| match c {
                '"' => '\'',
                c if c.is_control() => '?',
                c => c,
            })
            .collect()
    };
    if text.chars().count() <= SHOWN_CHARS {
        return format!("\"{}\"", clean(text));
    }
    let start: String = text.chars().take(SHOWN_CHARS).collect();
    format!("\"{}\"... ({} bytes long)", clean(&start), text.len())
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

/// The value of a hexadecimal digit.
fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The text with every `%XX` turned back into its byte.
///
/// Written as the URL Standard's percent-decode
/// (<https://url.spec.whatwg.org/#percent-decode>): a `%` that is not
/// followed by two hexadecimal digits stays as it is. The bytes are then
/// read as UTF-8; bytes that are not UTF-8 become U+FFFD, so the result is
/// always text. A `+` stays a `+`: only a form or a query writes a space
/// that way (see [`parse_query`]).
// ASSUMPTION: the M8 stage 3 plan names `pct_decode` and `parse_query` and
// quotes no decoding rule for them. The rules here are the URL Standard's
// "percent-decode" and "application/x-www-form-urlencoded parsing" (read
// 2026-12-23), the reading side of `form_urlencode` above. Logged for
// docs/decisions.md (M8 stage 3, sign-in flows).
#[must_use]
pub fn pct_decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        if *first == b'%'
            && let [high, low, after @ ..] = tail
            && let (Some(high), Some(low)) = (hex_digit(*high), hex_digit(*low))
        {
            bytes.push((high << 4) | low);
            rest = after;
        } else {
            bytes.push(*first);
            rest = tail;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The names and values of a query or a form body
/// (`code=a%2Fb&state=x+y` gives `code` = `a/b` and `state` = `x y`), in
/// the order written. A name may come more than once.
///
/// Read as the URL Standard's form parser reads it
/// (<https://url.spec.whatwg.org/#urlencoded-parsing>): the text is split
/// on `&` and empty pieces are skipped; a piece is split at its first `=`
/// (without one, the whole piece is the name and the value is empty); `+`
/// is a space; then [`pct_decode`]. One `?` at the start is dropped, so the
/// query can be passed as it stands in an address. A `#fragment` is not
/// looked for: cut it off first.
#[must_use]
pub fn parse_query(query: &str) -> Vec<(String, String)> {
    let decode = |text: &str| pct_decode(&text.replace('+', " "));
    query
        .strip_prefix('?')
        .unwrap_or(query)
        .split('&')
        .filter(|piece| !piece.is_empty())
        .map(|piece| {
            let (name, value) = piece.split_once('=').unwrap_or((piece, ""));
            (decode(name), decode(value))
        })
        .collect()
}

/// The longest answer [`fetch`] reads (1 MiB): sign-in answers (tokens,
/// a server's settings, its keys) are a few kilobytes.
pub const FETCH_LIMIT: usize = 1 << 20;

/// Send `req` and collect the whole answer: its head and its body. For the
/// short answers of a sign-in; a chat is streamed with [`Transport::send`].
///
/// The status is not looked at: an answer with an error status is returned
/// like any other, with its body.
///
/// # Errors
/// No answer (see [`HttpError`]), or a body longer than [`FETCH_LIMIT`]:
/// reading stops there and the error names the host, never the whole
/// address (it can hold a secret).
pub fn fetch(
    t: &dyn Transport,
    req: &HttpRequest,
    cancel: &AtomicBool,
) -> Result<(HttpHead, Vec<u8>), HttpError> {
    let mut body = Vec::new();
    let mut too_long = false;
    let result = t.send(
        req,
        &mut |chunk| {
            if body.len() + chunk.len() > FETCH_LIMIT {
                too_long = true;
                return false;
            }
            body.extend_from_slice(chunk);
            true
        },
        cancel,
    );
    if too_long {
        let host = Url::parse(&req.url).map_or_else(|_| "the server".to_owned(), |u| u.host);
        return Err(HttpError::Io(format!(
            "the answer from {host} is longer than 1 MiB and was not read"
        )));
    }
    result.map(|head| (head, body))
}

/// A status that asks the client to go to the address in `Location`: 301,
/// 302, 303, 307 and 308 (RFC 9110 §15.4, "Redirection 3xx"). The other
/// codes of that section are not followed: 300 Multiple Choices, 304 Not
/// Modified, 305 Use Proxy and 306 (Unused).
#[must_use]
pub fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// How much of a redirect's own body [`send_following`] holds back from
/// its sink (64 KiB): a redirect's body is a line of HTML at most.
const REDIRECT_BODY_KEEP: usize = 64 * 1024;

/// Where a `Location` answered to a request for `base` points, as an
/// absolute `http(s)://` address; `None` when it does not point anywhere
/// this client goes (empty, holding a space or a control character, only a
/// fragment, or with another scheme such as `ftp:`).
///
/// An absolute `http://` or `https://` address is taken as it is (the
/// scheme in lowercase); `//host/path` takes the scheme of `base`; `/path`
/// its scheme, host and port; `?query` its path too; any other text is
/// resolved against the folder of `base`'s path, and `.` and `..` segments
/// are removed (RFC 3986 §5.2). A fragment is dropped: it is never sent.
pub(crate) fn resolve_location(base: &str, location: &str) -> Option<String> {
    let loc = location.trim();
    if loc.chars().any(|c| c.is_control() || c == ' ') {
        return None;
    }
    let loc = loc.split('#').next().unwrap_or_default();
    if loc.is_empty() {
        return None;
    }
    if let Some((scheme, rest)) = loc.split_once("://")
        && (scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https"))
    {
        let absolute = format!("{}://{rest}", scheme.to_ascii_lowercase());
        return Url::parse(&absolute).is_ok().then_some(absolute);
    }
    // Another scheme ("ftp:", "file:", "mailto:"): letters, digits, "+",
    // "-" or "." before the first ":", ahead of any "/" or "?".
    let first_stop = loc.find(['/', '?']).unwrap_or(loc.len());
    if let Some(colon) = loc[..first_stop].find(':') {
        let scheme = &loc[..colon];
        if scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        {
            return None;
        }
    }
    let b = Url::parse(base).ok()?;
    let scheme = if b.secure { "https" } else { "http" };
    if let Some(rest) = loc.strip_prefix("//") {
        let absolute = format!("{scheme}://{rest}");
        return Url::parse(&absolute).is_ok().then_some(absolute);
    }
    let host = if b.host.contains(':') {
        format!("[{}]", b.host)
    } else {
        b.host.clone()
    };
    let default_port = if b.secure { 443 } else { 80 };
    let authority = if b.port == default_port {
        host
    } else {
        format!("{host}:{}", b.port)
    };
    let base_path = b.path.split('?').next().unwrap_or("/");
    let merged = if loc.starts_with('/') {
        loc.to_owned()
    } else if loc.starts_with('?') {
        format!("{base_path}{loc}")
    } else {
        let folder = base_path.rfind('/').map_or("/", |i| &base_path[..=i]);
        format!("{folder}{loc}")
    };
    let (path, query) = match merged.find('?') {
        Some(i) => merged.split_at(i),
        None => (merged.as_str(), ""),
    };
    let absolute = format!("{scheme}://{authority}{}{query}", remove_dot_segments(path));
    Url::parse(&absolute).is_ok().then_some(absolute)
}

/// A path (starting with `/`) without its `.` and `..` segments, as RFC
/// 3986 §5.2.4 removes them: `/a/b/../c/./d` is `/a/c/d`; a `..` above the
/// root stays at the root.
fn remove_dot_segments(path: &str) -> String {
    let segments: Vec<&str> = path.split('/').collect();
    let last = segments.len().saturating_sub(1);
    let mut out: Vec<&str> = Vec::new();
    for (i, s) in segments.iter().enumerate().skip(1) {
        match *s {
            "." | ".." => {
                if *s == ".." {
                    out.pop();
                }
                // "/a/b/.." names the folder "/a/", with its slash.
                if i == last {
                    out.push("");
                }
            }
            s => out.push(s),
        }
    }
    format!("/{}", out.join("/"))
}

/// Why [`send_following`] will not send `req`: it carries something a
/// redirect must not take elsewhere, or asks for something a fresh `GET`
/// would not repeat.
fn refuse_to_follow(req: &HttpRequest) -> Result<(), HttpError> {
    let refuse = |why: String| {
        Err(HttpError::Unsupported(format!(
            "{why}, so it is not sent through redirects (each next address gets a plain GET \
             with no headers); the request was not sent"
        )))
    };
    if !req.method.eq_ignore_ascii_case("GET") {
        return refuse(format!(
            "the request is a {} and not a GET",
            shown_text(&req.method)
        ));
    }
    if !req.body.is_empty() {
        return refuse("the request has a body".to_owned());
    }
    if let Some((name, _)) = req.headers.iter().find(|(k, _)| is_secret_header(k)) {
        return refuse(format!(
            "the request has the header {}, which can carry a secret",
            shown_text(name)
        ));
    }
    Ok(())
}

/// Send a `GET` and follow its redirects, one request per hop, at most
/// `hops` of them; the first answer that is not a redirect
/// ([`is_redirect`]) is returned, its body given to `sink` as with
/// [`Transport::send`].
///
/// No transport follows a redirect by itself: every hop goes through
/// `transport.send`, so the network guard is asked (and records) every
/// host the chain reaches, with the request's own purpose. Only a request
/// that carries nothing secret may be followed: a `GET` with no body and no
/// header that [`HttpRequest::redacted`] would hide; any other is refused
/// before anything is sent. Each next request is built from scratch: a
/// `GET` of the address the `Location` names (resolved against the address
/// just asked when it is relative), with no headers and no body, the same
/// purpose and the same time-out. A `Location` on another host or port is
/// followed (the guard checks it); one from `https` to `http` is not.
///
/// Up to 64 KiB of each answer's body is held back until its status is
/// known, so the body of a redirect is not given to `sink`. A longer body
/// goes on to `sink` as it arrives (the held bytes first, once, then each
/// piece in order): when such an answer turns out to be a redirect, its
/// body, from the first byte, has already reached `sink` by the time the
/// [`HttpError::Io`] below is returned.
///
/// # Errors
/// What [`Transport::send`] gives for a hop; [`HttpError::Unsupported`]
/// for a request that may not be followed and for a redirect from `https`
/// to `http`; [`HttpError::Io`] for a chain longer than `hops`, a redirect
/// with no usable `Location`, or one whose body is longer than 64 KiB.
/// Each sentence names the address the chain stopped at, with its secret
/// parameters hidden.
pub fn send_following(
    transport: &dyn Transport,
    req: &HttpRequest,
    hops: u32,
    sink: &mut dyn FnMut(&[u8]) -> bool,
    cancel: &AtomicBool,
) -> Result<HttpHead, HttpError> {
    refuse_to_follow(req)?;
    let mut current = req.clone();
    let mut followed = 0u32;
    loop {
        if followed > 0 && cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(HttpError::Cancelled);
        }
        // The body is held back until it is known not to be a redirect's
        // (the status comes with the end of the answer); past 64 KiB it is
        // not a redirect's, and goes on to the sink as it arrives.
        let mut held: Vec<u8> = Vec::new();
        let mut passed = false;
        let head = transport.send(
            &current,
            &mut |chunk| {
                if passed {
                    return sink(chunk);
                }
                if held.len() + chunk.len() <= REDIRECT_BODY_KEEP {
                    held.extend_from_slice(chunk);
                    return true;
                }
                passed = true;
                let earlier = std::mem::take(&mut held);
                (earlier.is_empty() || sink(&earlier)) && sink(chunk)
            },
            cancel,
        )?;
        if !is_redirect(head.status) {
            if !passed && !held.is_empty() && !sink(&held) {
                return Err(HttpError::Cancelled);
            }
            return Ok(head);
        }
        let here = shown_text(&redact_url(&current.url));
        if passed {
            return Err(HttpError::Io(format!(
                "{here} answered HTTP {} with a body longer than 64 KiB; the redirect was \
                 not followed",
                head.status
            )));
        }
        if followed >= hops {
            return Err(HttpError::Io(format!(
                "{here} redirects again after {hops} redirects; stopped there"
            )));
        }
        let next = head
            .header("location")
            .and_then(|l| resolve_location(&current.url, l))
            .ok_or_else(|| {
                HttpError::Io(format!(
                    "{here} answered HTTP {} without an address OpenStation can follow",
                    head.status
                ))
            })?;
        if Url::parse(&current.url)?.secure && !Url::parse(&next)?.secure {
            return Err(HttpError::Unsupported(format!(
                "{here} redirects from https to http ({}); OpenStation does not follow that",
                shown_text(&redact_url(&next))
            )));
        }
        current = HttpRequest {
            method: "GET".to_owned(),
            url: next,
            headers: Vec::new(),
            body: Vec::new(),
            purpose: req.purpose,
            timeout_ms: req.timeout_ms,
        };
        followed += 1;
    }
}

/// The transport of this system: WinHTTP on Windows, the system's `curl`
/// program elsewhere ([`crate::curl::Curl::system`], which starts nothing
/// until a request is sent).
#[must_use]
pub fn system() -> Box<dyn Transport> {
    #[cfg(windows)]
    {
        Box::new(crate::winhttp::WinHttp)
    }
    #[cfg(not(windows))]
    {
        Box::new(crate::curl::Curl::system())
    }
}

/// A transport that sends nothing: every request fails at once. For tests
/// that must not reach any server.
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
            "no HTTPS transport here: this request was not sent".to_owned(),
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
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

    #[test]
    fn an_error_names_the_host_alone() {
        for (url, want) in [
            ("https://api.anthropic.com/v1/messages", "api.anthropic.com"),
            // A key in the query or the path never reaches the host.
            (
                "https://generativelanguage.googleapis.com/v1beta/models/m:streamGenerateContent?alt=sse&key=SECRET-KEY",
                "generativelanguage.googleapis.com",
            ),
            ("https://gw.example.com?key=SECRET-KEY", "gw.example.com"),
            (
                "https://gw.example.com/a;key=SECRET-KEY/b",
                "gw.example.com",
            ),
            // A port is not part of the host; nor is a user and password.
            ("http://127.0.0.1:11434/v1/chat/completions", "127.0.0.1"),
            (
                "https://user:SECRET-PW@gw.example.com:8443/v1",
                "gw.example.com",
            ),
            ("http://[::1]:8080/x", "::1"),
            // Not an address: no part of it is repeated.
            ("ftp://SECRET-KEY@x", "the server"),
            ("not an address SECRET-KEY", "the server"),
        ] {
            let host = error_host(url);
            assert_eq!(host, want, "{url}");
            assert!(!host.contains("SECRET"), "{url}");
        }
        // As redacted() hides a query's key, so does the host it gives.
        let r = HttpRequest::post_json(
            "https://x.example/v1?key=SECRET-KEY",
            &serde_json::json!({}),
        );
        assert_eq!(error_host(&r.redacted().url), error_host(&r.url));
    }

    #[test]
    fn reach_has_one_sentence_each_and_the_error_says_what_to_do() {
        let sentences: Vec<&str> = Reach::ALL.iter().map(|r| r.sentence()).collect();
        assert_eq!(
            sentences,
            [
                "the name does not resolve",
                "the connection to the server failed",
                "the server did not answer in time",
                "the connection was reset or closed",
                "the secure connection failed (its certificate or encryption was not accepted)",
            ]
        );
        // Every case has its own words and its own advice.
        for (i, a) in Reach::ALL.iter().enumerate() {
            for b in &Reach::ALL[i + 1..] {
                assert_ne!(a.sentence(), b.sentence());
                assert_ne!(a.advice(), b.advice());
            }
        }
        let e = HttpError::Unreachable {
            host: "api.example.com".to_owned(),
            why: Reach::NoName,
        };
        assert_eq!(
            e.to_string(),
            "cannot reach api.example.com: the name does not resolve; check the network \
             connection or the proxy; providers on this computer still work"
        );
        assert_eq!(
            HttpError::Unreachable {
                host: "127.0.0.1".to_owned(),
                why: Reach::TimedOut,
            }
            .to_string(),
            "cannot reach 127.0.0.1: the server did not answer in time; the network or the \
             server may be slow; try again, or give the provider a longer time-out"
        );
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

    #[test]
    fn form_encode_reserved_and_space() {
        // A code exchange as a form POST (RFC 6749 §4.1.3): the method, the
        // content type, and the body with ":", "/", "+", "=", "&" encoded
        // and a space as "+".
        let r = HttpRequest::post_form(
            "https://login.example/token",
            &[
                ("grant_type", "authorization_code"),
                ("code", "a/b+c=d&e"),
                ("redirect_uri", "http://127.0.0.1:51004/cb"),
                ("scope", "openid offline_access"),
            ],
        );
        assert_eq!(r.method, "POST");
        assert_eq!(r.url, "https://login.example/token");
        assert_eq!(
            r.headers,
            [(
                "Content-Type".to_owned(),
                "application/x-www-form-urlencoded".to_owned()
            )]
        );
        assert_eq!(
            String::from_utf8(r.body).unwrap(),
            "grant_type=authorization_code&code=a%2Fb%2Bc%3Dd%26e\
             &redirect_uri=http%3A%2F%2F127.0.0.1%3A51004%2Fcb&scope=openid+offline_access"
        );
        // No pairs: an empty body, still a form.
        let r = HttpRequest::post_form("https://login.example/token", &[]);
        assert!(r.body.is_empty());
        assert_eq!(r.headers.len(), 1);
    }

    #[test]
    fn parse_query_plus_and_percent() {
        let pairs = |q: &str| parse_query(q);
        let owned = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect()
        };
        // "+" is a space, "%XX" a byte, in names and in values; "%2B" is a
        // real plus and "%26" / "%3D" do not split.
        assert_eq!(
            pairs("code=a%2Fb%2Bc&state=x+y&re+direct=1%262%3D3"),
            owned(&[("code", "a/b+c"), ("state", "x y"), ("re direct", "1&2=3")])
        );
        // A leading "?" is dropped; empty pieces are skipped; a piece
        // without "=" is a name with an empty value; only the first "="
        // splits; a name may repeat and the order is kept.
        assert_eq!(
            pairs("?a=1&&flag&b=x=y&a=2&=lonely&"),
            owned(&[
                ("a", "1"),
                ("flag", ""),
                ("b", "x=y"),
                ("a", "2"),
                ("", "lonely")
            ])
        );
        assert_eq!(pairs(""), owned(&[]));
        assert_eq!(pairs("?"), owned(&[]));
        // Text beyond ASCII comes back from its UTF-8 bytes.
        assert_eq!(
            pairs("caf%C3%A9=%E2%82%AC+5"),
            owned(&[("caf\u{e9}", "\u{20ac} 5")])
        );
        // What `form_urlencode` writes reads back, for every ASCII
        // character and some beyond.
        let samples: String = (0u8..=0x7f)
            .map(char::from)
            .chain(['\u{e9}', '\u{20ac}', '\u{1f916}'])
            .collect();
        let written = form_urlencode(&[("all", &samples), (&samples, "x y")]);
        assert_eq!(
            pairs(&written),
            owned(&[("all", &samples), (&samples, "x y")])
        );
    }

    #[test]
    fn pct_decode_keeps_what_is_not_an_escape() {
        assert_eq!(pct_decode("a%2Fb%2fc"), "a/b/c");
        // A "+" is not a space here.
        assert_eq!(pct_decode("x+y%20z"), "x+y z");
        // "%" without two hexadecimal digits stays as written.
        assert_eq!(pct_decode("100%"), "100%");
        assert_eq!(pct_decode("%4"), "%4");
        assert_eq!(pct_decode("%zz%4g%"), "%zz%4g%");
        assert_eq!(pct_decode("%%41"), "%A");
        // Bytes that are not UTF-8 become U+FFFD instead of an error.
        assert_eq!(pct_decode("a%FFb"), "a\u{fffd}b");
        assert_eq!(pct_decode(""), "");
    }

    #[test]
    fn redacted_hides_hints_and_codes() {
        // An authorization address for a second sign-in: the hints and
        // everything secret are hidden, the rest stays readable.
        let r = HttpRequest {
            method: "GET".to_owned(),
            url: "https://auth.example/authorize?response_type=code&client_id=app-1\
                  &code_challenge=CHALLENGE&code_challenge_method=S256&state=st-1\
                  &id_token_hint=HINT.JWT.TEXT&login_hint=user%40example.invalid\
                  &scope=openid+profile"
                .to_owned(),
            ..HttpRequest::default()
        }
        .redacted();
        assert_eq!(
            r.url,
            "https://auth.example/authorize?response_type=code&client_id=app-1\
             &code_challenge=CHALLENGE&code_challenge_method=S256&state=st-1\
             &id_token_hint=••••&login_hint=••••&scope=openid+profile"
        );
        // A callback address and a refresh in a query: the code and the
        // token are hidden wherever they stand, also last and in a
        // fragment; a name written with an escape is still recognised.
        for (url, want) in [
            (
                "http://127.0.0.1:1455/auth/callback?code=SECRET-CODE&state=st-1",
                "http://127.0.0.1:1455/auth/callback?code=••••&state=st-1",
            ),
            (
                "http://127.0.0.1:1455/cb?state=st-1&code=SECRET-CODE",
                "http://127.0.0.1:1455/cb?state=st-1&code=••••",
            ),
            (
                "https://x.example/t?grant_type=refresh_token&refresh_token=SECRET-RT&a=1",
                "https://x.example/t?grant_type=refresh_token&refresh_token=••••&a=1",
            ),
            (
                "https://x.example/cb?a=1#access_token=SECRET-AT&token_type=bearer",
                "https://x.example/cb?a=1#access_token=••••&token_type=••••",
            ),
            (
                "https://x.example/cb?refresh%5Ftoken=SECRET-RT",
                "https://x.example/cb?refresh%5Ftoken=••••",
            ),
            (
                "https://x.example/d?device_code=SECRET-DC&user_code=WDJB-MJHT&alt=sse",
                "https://x.example/d?device_code=••••&user_code=••••&alt=sse",
            ),
            // The rule that was there before: a key in the query, and
            // nothing kept after a "key=" outside it.
            (
                "https://x.example/y?alt=sse&key=SECRET-KEY",
                "https://x.example/y?alt=sse&key=••••",
            ),
            (
                "https://x.example/y;key=SECRET-KEY/more",
                "https://x.example/y;key=••••",
            ),
            // Nothing secret: unchanged.
            (
                "https://x.example/v1/models?limit=5",
                "https://x.example/v1/models?limit=5",
            ),
        ] {
            let r = HttpRequest {
                method: "GET".to_owned(),
                url: url.to_owned(),
                ..HttpRequest::default()
            }
            .redacted();
            assert_eq!(r.url, want);
            assert!(!r.url.contains("SECRET"), "{}", r.url);
        }
        // A form body: the code, the verifier, the tokens and a client
        // secret are hidden; the grant type and the client id stay.
        let r = HttpRequest::post_form(
            "https://auth.example/token",
            &[
                ("grant_type", "authorization_code"),
                ("code", "SECRET-CODE"),
                ("code_verifier", "SECRET-VERIFIER"),
                ("client_id", "app-1"),
                ("client_secret", "SECRET-CS"),
                ("refresh_token", "SECRET-RT"),
                ("token", "SECRET-T"),
            ],
        )
        .redacted();
        assert_eq!(
            String::from_utf8(r.body).unwrap(),
            "grant_type=authorization_code&code=••••&code_verifier=••••&client_id=app-1\
             &client_secret=••••&refresh_token=••••&token=••••"
        );
        // A JSON body is not touched (and so must never be logged).
        let json = serde_json::json!({"code": "SECRET-CODE"});
        let r = HttpRequest::post_json("https://x.example/keys", &json).redacted();
        assert_eq!(r.body, serde_json::to_vec(&json).unwrap());
    }

    #[test]
    fn redirect_statuses_are_the_five_that_point_somewhere() {
        let followed: Vec<u16> = (100..600).filter(|&s| is_redirect(s)).collect();
        assert_eq!(followed, [301, 302, 303, 307, 308]);
    }

    #[test]
    fn a_location_is_resolved_against_the_address_asked() {
        let base = "https://github.com/astral-sh/uv/releases/download/0.14.0/uv.zip?x=1";
        for (location, want) in [
            // Absolute: as it is, the scheme in lowercase; another host or
            // port is allowed here (the guard checks it).
            (
                "https://release-assets.example/a/b?sig=1",
                Some("https://release-assets.example/a/b?sig=1"),
            ),
            (
                "HTTPS://Other.example:8443/f",
                Some("https://Other.example:8443/f"),
            ),
            ("http://plain.example/f", Some("http://plain.example/f")),
            // Scheme-relative, absolute path, query only, relative path.
            ("//cdn.example/f.zip", Some("https://cdn.example/f.zip")),
            (
                "/elsewhere/f.zip",
                Some("https://github.com/elsewhere/f.zip"),
            ),
            (
                "?y=2",
                Some("https://github.com/astral-sh/uv/releases/download/0.14.0/uv.zip?y=2"),
            ),
            (
                "next.zip",
                Some("https://github.com/astral-sh/uv/releases/download/0.14.0/next.zip"),
            ),
            (
                "../../latest/./f.zip?a=b",
                Some("https://github.com/astral-sh/uv/releases/latest/f.zip?a=b"),
            ),
            ("../../../../../../../f", Some("https://github.com/f")),
            (
                "sub/..",
                Some("https://github.com/astral-sh/uv/releases/download/0.14.0/"),
            ),
            // The fragment is dropped; surrounding spaces are trimmed.
            ("  /f#part  ", Some("https://github.com/f")),
            // Nowhere this client goes.
            ("", None),
            ("   ", None),
            ("#only-a-fragment", None),
            ("/with space", None),
            ("/line\r\nX-Injected: 1", None),
            ("ftp://files.example/f", None),
            ("file:///etc/passwd", None),
            ("mailto:a@example.com", None),
            ("https://", None),
        ] {
            assert_eq!(
                resolve_location(base, location).as_deref(),
                want,
                "{location:?}"
            );
        }
        // A port that is not the default, and an IPv6 host, are kept.
        assert_eq!(
            resolve_location("http://127.0.0.1:8123/a/b", "c").as_deref(),
            Some("http://127.0.0.1:8123/a/c")
        );
        assert_eq!(
            resolve_location("http://[::1]:9000/a", "/z").as_deref(),
            Some("http://[::1]:9000/z")
        );
        // A colon after the first "/" is part of a path, not a scheme.
        assert_eq!(
            resolve_location("http://h.example/a/", "b/c:d").as_deref(),
            Some("http://h.example/a/b/c:d")
        );
    }

    #[test]
    fn only_a_request_with_nothing_secret_is_followed() {
        let get = HttpRequest {
            method: "GET".to_owned(),
            url: "https://x.example/f".to_owned(),
            ..HttpRequest::default()
        };
        assert_eq!(refuse_to_follow(&get), Ok(()));
        // Harmless headers are fine.
        assert_eq!(
            refuse_to_follow(&get.clone().header("Accept", "*/*")),
            Ok(())
        );
        let refused = |r: &HttpRequest| match refuse_to_follow(r) {
            Err(HttpError::Unsupported(why)) => why,
            other => panic!("expected a refusal, got {other:?}"),
        };
        // Every header the redaction hides (the same rule), with its value
        // never shown.
        for name in [
            "Authorization",
            "x-api-key",
            "X-Goog-Api-Key",
            "x-amz-security-token",
            "api-key",
        ] {
            assert!(is_secret_header(name), "{name}");
            let why = refused(&get.clone().header(name, "SECRET-VALUE"));
            assert!(why.contains(name), "{why}");
            assert!(!why.contains("SECRET"), "{why}");
            assert!(why.ends_with("the request was not sent"), "{why}");
        }
        assert!(!is_secret_header("Accept"));
        assert!(!is_secret_header("Content-Type"));
        // A body, and any method but GET.
        let with_body = HttpRequest {
            body: b"x".to_vec(),
            ..get.clone()
        };
        assert!(refused(&with_body).starts_with("the request has a body"));
        for method in ["POST", "HEAD", ""] {
            let r = HttpRequest {
                method: method.to_owned(),
                ..get.clone()
            };
            assert!(refused(&r).contains("not a GET"), "{method:?}");
        }
    }

    /// A transport that answers with fixed chunks and counts how many the
    /// reader took.
    struct Chunks {
        status: u16,
        chunks: Vec<Vec<u8>>,
        taken: std::sync::atomic::AtomicUsize,
    }

    impl Chunks {
        fn new(status: u16, chunks: Vec<Vec<u8>>) -> Self {
            Self {
                status,
                chunks,
                taken: std::sync::atomic::AtomicUsize::new(0),
            }
        }
    }

    impl Transport for Chunks {
        fn send(
            &self,
            _: &HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            cancel: &AtomicBool,
        ) -> Result<HttpHead, HttpError> {
            use std::sync::atomic::Ordering;
            for chunk in &self.chunks {
                if cancel.load(Ordering::Relaxed) {
                    return Err(HttpError::Cancelled);
                }
                self.taken.fetch_add(1, Ordering::Relaxed);
                if !sink(chunk) {
                    return Err(HttpError::Cancelled);
                }
            }
            Ok(HttpHead {
                status: self.status,
                headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            })
        }
    }

    #[test]
    fn fetch_collects_the_body_up_to_the_limit() {
        use std::sync::atomic::Ordering;
        let get = |url: &str| HttpRequest {
            method: "GET".to_owned(),
            url: url.to_owned(),
            ..HttpRequest::default()
        };
        let idle = AtomicBool::new(false);
        // Chunks are joined in order; an error status is an answer like
        // any other.
        let t = Chunks::new(400, vec![b"{\"error\":".to_vec(), b"\"x\"}".to_vec()]);
        let (head, body) = fetch(&t, &get("https://x.example/token"), &idle).unwrap();
        assert_eq!(head.status, 400);
        assert_eq!(head.header("content-type"), Some("application/json"));
        assert_eq!(body, b"{\"error\":\"x\"}");
        // Exactly the limit is read.
        let t = Chunks::new(200, vec![vec![b'a'; FETCH_LIMIT - 1], vec![b'b']]);
        let (_, body) = fetch(&t, &get("https://x.example/"), &idle).unwrap();
        assert_eq!(body.len(), FETCH_LIMIT);
        // One byte more: reading stops at that chunk (the third is never
        // taken), and the error names the host but not the address.
        let t = Chunks::new(
            200,
            vec![vec![b'a'; FETCH_LIMIT], vec![b'b'], b"never read".to_vec()],
        );
        let err = fetch(&t, &get("https://big.example/jwks?code=SECRET-CODE"), &idle).unwrap_err();
        assert_eq!(
            err,
            HttpError::Io(
                "the answer from big.example is longer than 1 MiB and was not read".to_owned()
            )
        );
        assert_eq!(t.taken.load(Ordering::Relaxed), 2);
        // No answer: the transport's error comes through, and a stop
        // before the first chunk is a stop.
        let t = Chunks::new(200, vec![b"x".to_vec()]);
        let stopped = AtomicBool::new(true);
        assert_eq!(
            fetch(&t, &get("https://x.example/"), &stopped),
            Err(HttpError::Cancelled)
        );
        assert_eq!(t.taken.load(Ordering::Relaxed), 0);
    }
}
