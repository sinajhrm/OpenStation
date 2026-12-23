//! The session cookies of a controller.
//!
//! "A session is maintained using cookies (-http-session- and ABBCX)"
//! (Application manual - Robot Web Services, 3HAC050973-001 rev M, index,
//! "Session"), and a request without them is answered 503 (same page,
//! "Cookie Management"). The jar keeps the `name=value` of every
//! `Set-Cookie` and gives them back as one `Cookie` header, the way the
//! manual's own sample client does (`RWPanelSubscriber.py`).
//!
//! It is not a browser's cookie store: one jar belongs to one controller,
//! so the attributes (`path`, `domain`, `expires`, `httponly`) are not
//! kept. Cookie values are session keys; `Debug` prints the names only.

use std::fmt;

/// The most cookies a jar holds; more names than this are left out.
pub const MAX_COOKIES: usize = 16;

/// The longest cookie (name and value together, in bytes) a jar keeps.
pub const MAX_COOKIE_BYTES: usize = 4096;

/// The cookies of one session with one controller.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct CookieJar {
    cookies: Vec<(String, String)>,
}

impl CookieJar {
    /// An empty jar.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes in the `Set-Cookie` header values of an answer.
    ///
    /// Of each value, the text before the first `;` is the cookie, split
    /// at its first `=` (RFC 6265 section 5.2); the attributes after it are
    /// not kept. A cookie of the same name replaces the earlier one. Left
    /// out without an error: a value without `=`, a name that is not a
    /// token (RFC 6265 section 4.1.1), a value with a control character, a
    /// cookie over [`MAX_COOKIE_BYTES`], and a new name once the jar holds
    /// [`MAX_COOKIES`].
    pub fn store<'a>(&mut self, set_cookie: impl IntoIterator<Item = &'a str>) {
        for header in set_cookie {
            let pair = header.split_once(';').map_or(header, |(pair, _)| pair);
            let Some((name, value)) = pair.split_once('=') else {
                continue;
            };
            let (name, value) = (name.trim(), value.trim());
            let fits = name.len() + value.len() <= MAX_COOKIE_BYTES;
            if !is_token(name) || value.chars().any(char::is_control) || !fits {
                continue;
            }
            if let Some(held) = self.cookies.iter_mut().find(|(n, _)| n == name) {
                held.1 = value.to_string();
            } else if self.cookies.len() < MAX_COOKIES {
                self.cookies.push((name.to_string(), value.to_string()));
            }
        }
    }

    /// The value of the `Cookie` request header, `a=b; c=d`, in the order
    /// the cookies first arrived; `None` for an empty jar.
    #[must_use]
    pub fn header(&self) -> Option<String> {
        if self.cookies.is_empty() {
            return None;
        }
        let pairs: Vec<String> = self
            .cookies
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        Some(pairs.join("; "))
    }

    /// The value of the cookie `name`. Names are compared exactly.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&str> {
        self.cookies
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.as_str())
    }

    /// The cookie names, in the order they first arrived.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.cookies.iter().map(|(name, _)| name.as_str())
    }

    /// How many cookies the jar holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.cookies.len()
    }

    /// Whether the jar holds no cookie.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    /// Forgets every cookie: the session is over.
    pub fn clear(&mut self) {
        self.cookies.clear();
    }
}

impl fmt::Debug for CookieJar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.names()).finish()
    }
}

/// Whether `text` is an HTTP token (RFC 9110 section 5.6.2): one or more
/// visible ASCII characters, none of them a separator.
pub(crate) fn is_token(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(is_token_byte)
}

/// Whether `byte` may stand in an HTTP token (RFC 9110 section 5.6.2,
/// `tchar`).
pub(crate) fn is_token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The two cookies the manual names, as `Set-Cookie` headers with
    /// attributes. The values and attributes are invented for the test: the
    /// manual shows the cookie names only.
    #[test]
    fn cookie_jar_from_set_cookie() {
        let mut jar = CookieJar::new();
        assert_eq!(jar.header(), None);
        jar.store([
            "-http-session-=15::http.session::0f1e2d3c4b5a69788796a5b4c3d2e1f0; path=/; \
             domain=192.168.125.1; httponly",
            "ABBCX=1234; path=/; domain=192.168.125.1; httponly",
        ]);
        assert_eq!(
            jar.header().as_deref(),
            Some("-http-session-=15::http.session::0f1e2d3c4b5a69788796a5b4c3d2e1f0; ABBCX=1234")
        );
        assert_eq!(jar.get("ABBCX"), Some("1234"));
        assert_eq!(jar.get("abbcx"), None, "names are compared exactly");
        assert_eq!(jar.len(), 2);

        // A cookie of the same name replaces the value and keeps its place.
        jar.store(["-http-session-=16::next ; path=/"]);
        assert_eq!(
            jar.header().as_deref(),
            Some("-http-session-=16::next; ABBCX=1234")
        );

        jar.clear();
        assert!(jar.is_empty());
        assert_eq!(jar.header(), None);
    }

    #[test]
    fn cookie_jar_leaves_out_what_it_cannot_send_back() {
        let mut jar = CookieJar::new();
        jar.store([
            "no-equals-sign; path=/",
            "=value-without-name",
            "bad name=1",
            "bad;name=1",
            "ctl=a\u{7}b",
            "ok = spaced ; Secure",
            "empty=",
        ]);
        assert_eq!(jar.header().as_deref(), Some("ok=spaced; empty="));

        // Too long: left out. Exactly at the limit: kept.
        let mut jar = CookieJar::new();
        let long = "x".repeat(MAX_COOKIE_BYTES);
        jar.store([format!("a={long}").as_str()]);
        assert!(jar.is_empty());
        let fits = "x".repeat(MAX_COOKIE_BYTES - 1);
        jar.store([format!("a={fits}").as_str()]);
        assert_eq!(jar.get("a"), Some(fits.as_str()));
    }

    #[test]
    fn cookie_jar_holds_sixteen() {
        let mut jar = CookieJar::new();
        let headers: Vec<String> = (0..20).map(|i| format!("c{i}=v{i}; path=/")).collect();
        jar.store(headers.iter().map(String::as_str));
        assert_eq!(jar.len(), MAX_COOKIES);
        assert_eq!(jar.get("c15"), Some("v15"));
        assert_eq!(jar.get("c16"), None);
        // A full jar still takes a new value for a name it holds.
        jar.store(["c3=changed", "c19=late"]);
        assert_eq!(jar.get("c3"), Some("changed"));
        assert_eq!(jar.get("c19"), None);
        assert_eq!(jar.len(), MAX_COOKIES);
    }

    /// The values are session keys: `Debug` shows the names only.
    #[test]
    fn cookie_jar_debug_has_no_value() {
        let mut jar = CookieJar::new();
        jar.store(["ABBCX=planted-session-key"]);
        let shown = format!("{jar:?}");
        assert_eq!(shown, r#"["ABBCX"]"#);
        assert!(!shown.contains("planted-session-key"));
    }

    #[test]
    fn token_characters() {
        assert!(is_token("-http-session-"));
        assert!(is_token("Content-Type"));
        for bad in ["", "a b", "a;b", "a=b", "a\"b", "a,b", "a/b", "é", "a\tb"] {
            assert!(!is_token(bad), "{bad:?}");
        }
    }
}
