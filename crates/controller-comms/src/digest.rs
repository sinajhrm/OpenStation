//! Signing in to a controller.
//!
//! "The Robot Web Services uses digest as the default authentication
//! method": the controller answers a request without credentials with
//! "Unauthorized (401)", the client sends the request again with its
//! credentials, and "the server also sends a cookie" that keeps the
//! session (Application manual - Robot Web Services, 3HAC050973-001 rev M,
//! index, "Authentication"). The digest answer itself is RFC 7616 (MD5 or
//! SHA-256 with `qop=auth`) or, for a challenge without `qop`, RFC 2617.
//!
//! RobotWare 7 uses Basic sign-in over HTTPS instead (3HAC073675-001 rev
//! L, Introduction); a password is never sent that way over plain HTTP.
//!
//! [`Session`] is the exchange as a whole: the cookies on every request, a
//! 401 answered once, the session renewed once after a 503.

use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::cookies::{CookieJar, is_token_byte};
use crate::error::{NotAllowed, RwsError, tidy};
use crate::hash::{base64_encode, hex, md5, sha256};
use crate::http::{MASK, Request, Response, Transport};

// ---- The password -----------------------------------------------------------

/// A password. `Debug` and `Display` print `••••`, and the text is
/// overwritten when the value is dropped.
///
/// The overwrite is a best effort without foreign code: it clears this
/// value's own bytes, not copies the system or an allocator made earlier.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    /// Wraps a password.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The password itself, for the moment it is needed.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Whether the password is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<String> for Secret {
    fn from(text: String) -> Self {
        Self(text)
    }
}

impl From<&str> for Secret {
    fn from(text: &str) -> Self {
        Self(text.to_string())
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(MASK)
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(MASK)
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(std::mem::take(&mut self.0).into_bytes());
    }
}

/// Overwrites bytes that held a password before they are given back.
fn wipe(mut bytes: Vec<u8>) {
    bytes.fill(0);
    // Keeps the overwrite from being dropped as a write nobody reads.
    std::hint::black_box(&bytes);
}

// ---- Challenges -------------------------------------------------------------

/// One challenge of a `WWW-Authenticate` header: a scheme and its
/// parameters, names in lower case. An `Authorization` value has the same
/// form, which is how the mock controller reads a client's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Challenge {
    pub(crate) scheme: String,
    params: Vec<(String, String)>,
}

impl Challenge {
    pub(crate) fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.as_str())
    }
}

fn is_token_char(c: char) -> bool {
    u8::try_from(u32::from(c)).is_ok_and(is_token_byte)
}

/// The challenges of one `WWW-Authenticate` value (RFC 9110 section
/// 11.6.1). One value may hold several, separated by commas like their own
/// parameters: a word followed by `=` is a parameter of the challenge in
/// hand, any other word starts a new challenge. Text that fits neither is
/// skipped up to the next comma.
pub(crate) fn challenges(header: &str) -> Vec<Challenge> {
    let text: Vec<char> = header.chars().collect();
    let blank = |c: char| c == ' ' || c == '\t';
    let skip_blanks = |mut at: usize| {
        while text.get(at).copied().is_some_and(blank) {
            at += 1;
        }
        at
    };
    let mut found: Vec<Challenge> = Vec::new();
    let mut at = 0;
    while at < text.len() {
        if text[at] == ',' || blank(text[at]) {
            at += 1;
            continue;
        }
        let start = at;
        while text.get(at).copied().is_some_and(is_token_char) {
            at += 1;
        }
        let word: String = text[start..at].iter().collect();
        let after = skip_blanks(at);
        if word.is_empty() || text.get(after) != Some(&'=') {
            if !word.is_empty() {
                found.push(Challenge {
                    scheme: word,
                    params: Vec::new(),
                });
                at = after;
                continue;
            }
        } else {
            at = skip_blanks(after + 1);
            let mut value = String::new();
            if text.get(at) == Some(&'"') {
                at += 1;
                while let Some(c) = text.get(at).copied() {
                    at += 1;
                    match c {
                        '"' => break,
                        // A quoted pair: the next character as itself.
                        '\\' => {
                            if let Some(escaped) = text.get(at).copied() {
                                value.push(escaped);
                                at += 1;
                            }
                        }
                        other => value.push(other),
                    }
                }
            } else {
                while let Some(c) = text.get(at).copied().filter(|c| is_token_char(*c)) {
                    value.push(c);
                    at += 1;
                }
            }
            if let Some(current) = found.last_mut() {
                current.params.push((word.to_ascii_lowercase(), value));
            }
        }
        // Whatever else stands before the next comma is not understood.
        while text.get(at).is_some_and(|c| *c != ',') {
            at += 1;
        }
    }
    found
}

/// The hash a digest challenge names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Algorithm {
    Md5,
    Sha256,
}

impl Algorithm {
    fn name(self) -> &'static str {
        match self {
            Self::Md5 => "MD5",
            Self::Sha256 => "SHA-256",
        }
    }

    fn hex_of(self, data: &[u8]) -> String {
        match self {
            Self::Md5 => hex(&md5(data)),
            Self::Sha256 => hex(&sha256(data)),
        }
    }
}

/// The digest challenge a controller sent, and how many answers were made
/// to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DigestState {
    realm: String,
    nonce: String,
    opaque: Option<String>,
    qop_auth: bool,
    nc: u32,
    algorithm: Algorithm,
    algorithm_named: bool,
    utf8: bool,
    stale: bool,
}

impl DigestState {
    /// Picks the challenge to answer from every `WWW-Authenticate` value
    /// of a 401 answer.
    ///
    /// A controller may send several headers and several challenges in one
    /// (RFC 7616 section 3.9.1 shows two). `qop` is a comma list. The
    /// order of choice is: MD5 with `qop=auth`, then SHA-256 with
    /// `qop=auth`, then MD5 without `qop` (RFC 2617). That order is
    /// OpenStation's: the manual shows no challenge of a controller.
    ///
    /// # Errors
    ///
    /// [`RwsError::Protocol`] when nothing usable is offered (no header,
    /// another scheme only, `MD5-sess`, `auth-int` only, `userhash=true`);
    /// the text names what was offered.
    // ASSUMPTION: a controller's digest challenge is one of the three
    // shapes above. The RWS manual says "digest" and shows no
    // `WWW-Authenticate` value (docs/plan/m6-rws.md, R3). A controller that
    // sends another shape gets the error that names it, so the live
    // controller checklist settles this without a guess going unnoticed.
    pub fn choose<'a>(
        www_authenticate: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, RwsError> {
        let mut offered: Vec<String> = Vec::new();
        let mut best: Option<(u8, Self)> = None;
        for challenge in www_authenticate.into_iter().flat_map(challenges) {
            let shown = describe(&challenge);
            if !challenge.scheme.eq_ignore_ascii_case("Digest") {
                offered.push(shown);
                continue;
            }
            let algorithm = match challenge.param("algorithm") {
                None => Some(Algorithm::Md5),
                Some(name) if name.eq_ignore_ascii_case("MD5") => Some(Algorithm::Md5),
                Some(name) if name.eq_ignore_ascii_case("SHA-256") => Some(Algorithm::Sha256),
                Some(_) => None,
            };
            let qop_auth = challenge.param("qop").map(|list| {
                list.split(',')
                    .any(|item| item.trim().eq_ignore_ascii_case("auth"))
            });
            let rank = match (algorithm, qop_auth) {
                (Some(Algorithm::Md5), Some(true)) => 0,
                (Some(Algorithm::Sha256), Some(true)) => 1,
                (Some(Algorithm::Md5), None) => 2,
                _ => {
                    offered.push(shown);
                    continue;
                }
            };
            let is_true = |name: &str| {
                challenge
                    .param(name)
                    .is_some_and(|v| v.eq_ignore_ascii_case("true"))
            };
            let (Some(algorithm), Some(realm), Some(nonce), false) = (
                algorithm,
                challenge.param("realm"),
                challenge.param("nonce"),
                is_true("userhash"),
            ) else {
                offered.push(shown);
                continue;
            };
            if best.as_ref().is_none_or(|(held, _)| rank < *held) {
                let state = Self {
                    realm: realm.to_string(),
                    nonce: nonce.to_string(),
                    opaque: challenge.param("opaque").map(str::to_string),
                    qop_auth: qop_auth == Some(true),
                    nc: 0,
                    algorithm,
                    algorithm_named: challenge.param("algorithm").is_some(),
                    utf8: challenge
                        .param("charset")
                        .is_some_and(|v| v.eq_ignore_ascii_case("UTF-8")),
                    stale: is_true("stale"),
                };
                best = Some((rank, state));
            }
        }
        match best {
            Some((_, state)) => Ok(state),
            None if offered.is_empty() => Err(RwsError::Protocol(
                "it asks to sign in (HTTP 401) without saying how: the answer has no \
                 WWW-Authenticate challenge."
                    .to_string(),
            )),
            None => {
                offered.truncate(4);
                Err(RwsError::Protocol(format!(
                    "it asks for a sign-in OpenStation does not have ({}). OpenStation signs in \
                     with Digest: MD5 or SHA-256 with qop \"auth\", or MD5 without qop.",
                    offered.join("; ")
                )))
            }
        }
    }

    /// Whether the challenge said `stale=true`: the nonce of the last
    /// answer had run out, and the password was not the problem (RFC 7616
    /// section 3.3).
    #[must_use]
    pub fn stale(&self) -> bool {
        self.stale
    }

    /// The realm the controller named.
    #[must_use]
    pub fn realm(&self) -> &str {
        &self.realm
    }

    /// Whether `next` is the same challenge again, so that the count of
    /// answers (`nc`) goes on.
    fn continues(&self, next: &Self) -> bool {
        self.realm == next.realm
            && self.nonce == next.nonce
            && self.opaque == next.opaque
            && self.qop_auth == next.qop_auth
            && self.algorithm == next.algorithm
    }
}

/// A challenge as a few words for an error message. It is network input:
/// tidied and cut.
fn describe(challenge: &Challenge) -> String {
    let mut text = challenge.scheme.clone();
    for name in ["algorithm", "qop", "userhash"] {
        if let Some(value) = challenge.param(name) {
            text.push_str(&format!(" {name}={value}"));
        }
    }
    if challenge.scheme.eq_ignore_ascii_case("Digest")
        && (challenge.param("realm").is_none() || challenge.param("nonce").is_none())
    {
        text.push_str(" without a realm or a nonce");
    }
    tidy(&text, 80).unwrap_or_default()
}

// ---- The answer -------------------------------------------------------------

/// The bytes of a user name or password that go into the hash.
// ASSUMPTION: without `charset=UTF-8` in the challenge, a user name or
// password is hashed as ISO Latin-1 when it fits there, and as UTF-8 when
// it does not. The RWS manual does not say how a controller reads them; it
// says only that the controller's text is ISO Latin-1 (docs/plan/m6-rws.md,
// Fact 10). With `charset=UTF-8` the bytes are UTF-8, as RFC 7616 section
// 3.4 defines. Plain ASCII, the usual case, is the same either way.
pub(crate) fn credential_bytes(text: &str, utf8: bool) -> Vec<u8> {
    let latin1: Option<Vec<u8>> = text
        .chars()
        .map(|c| u8::try_from(u32::from(c)).ok())
        .collect();
    match latin1 {
        Some(bytes) if !utf8 => bytes,
        _ => text.as_bytes().to_vec(),
    }
}

/// Header text as the bytes it stands for: one byte per character, the
/// reverse of how a received header is read. A character past U+00FF (not
/// possible in a received header) goes in as UTF-8.
fn header_bytes(text: &str) -> Vec<u8> {
    credential_bytes(text, false)
}

/// Bytes as header text, one character per byte.
fn header_text(bytes: &[u8]) -> String {
    bytes.iter().map(|b| char::from(*b)).collect()
}

/// `text` between double quotes, with `"` and `\` escaped (RFC 9110
/// section 5.6.4).
fn quoted(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn joined(parts: &[&[u8]]) -> Vec<u8> {
    parts.join(&b':')
}

/// The value of the `Authorization` header that answers a digest
/// challenge.
///
/// `uri` must be the request target exactly as it is sent, path and query
/// (`/rw/rapid/execution?action=start`): the controller hashes what it
/// received. Each call counts `nc` up by one. `cnonce` is the client's own
/// random text ([`cnonce`]).
///
/// With `qop=auth` (RFC 7616 section 3.4.1): `response = H(H(A1) ":" nonce
/// ":" nc ":" cnonce ":" qop ":" H(A2))`, `A1 = user ":" realm ":"
/// password`, `A2 = method ":" uri`. Without `qop` (RFC 2617 section
/// 3.2.2.1): `response = H(H(A1) ":" nonce ":" H(A2))`.
#[must_use]
pub fn digest_header(
    user: &str,
    pass: &Secret,
    method: &str,
    uri: &str,
    st: &mut DigestState,
    cnonce: &str,
) -> String {
    st.nc = st.nc.wrapping_add(1);
    let nc = format!("{:08x}", st.nc);
    let user_bytes = credential_bytes(user, st.utf8);
    let nonce = header_bytes(&st.nonce);

    let pass_bytes = credential_bytes(pass.expose(), st.utf8);
    let a1 = joined(&[&user_bytes, &header_bytes(&st.realm), &pass_bytes]);
    let ha1 = st.algorithm.hex_of(&a1);
    wipe(a1);
    wipe(pass_bytes);
    let ha2 = st
        .algorithm
        .hex_of(&joined(&[method.as_bytes(), uri.as_bytes()]));
    let response = if st.qop_auth {
        st.algorithm.hex_of(&joined(&[
            ha1.as_bytes(),
            &nonce,
            nc.as_bytes(),
            cnonce.as_bytes(),
            b"auth",
            ha2.as_bytes(),
        ]))
    } else {
        st.algorithm
            .hex_of(&joined(&[ha1.as_bytes(), &nonce, ha2.as_bytes()]))
    };

    let mut header = format!(
        "Digest username={}, realm={}, nonce={}, uri={}, response=\"{response}\"",
        quoted(&header_text(&user_bytes)),
        quoted(&st.realm),
        quoted(&st.nonce),
        quoted(uri),
    );
    if st.algorithm_named {
        header.push_str(&format!(", algorithm={}", st.algorithm.name()));
    }
    if let Some(opaque) = &st.opaque {
        header.push_str(&format!(", opaque={}", quoted(opaque)));
    }
    if st.qop_auth {
        header.push_str(&format!(", qop=auth, nc={nc}, cnonce={}", quoted(cnonce)));
    }
    header
}

/// The client's random text for one digest answer: 32 hex digits.
///
/// The bytes come from the standard library's hasher keys, which the
/// system seeds at random for each process, mixed with the clock and a
/// counter. That is not a cryptographic generator. A cnonce only has to
/// differ from answer to answer so that a recorded answer is of no use for
/// another request; the password's protection is the hash, and on a
/// controller's own network that is the level HTTP digest offers at all.
#[must_use]
pub fn cnonce() -> String {
    hex(&random_bytes())
}

/// Sixteen bytes that differ from call to call, made as [`cnonce`]
/// describes. The WebSocket handshake takes its key and its frame masks
/// from here too: RFC 6455 asks for a key picked at random and a mask the
/// other side cannot foresee, against caches between the two, and a
/// controller is reached without any.
pub(crate) fn random_bytes() -> [u8; 16] {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let mut bytes = [0u8; 16];
    for (half, salt) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(0u8..) {
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(count);
        hasher.write_u128(now);
        hasher.write_u8(salt);
        *half = hasher.finish().to_be_bytes();
    }
    bytes
}

fn not_sent(why: &str) -> RwsError {
    RwsError::NotAllowed {
        reason: NotAllowed::NotSent(format!("Not sent: {why}")),
    }
}

/// The value of the `Authorization` header for Basic sign-in:
/// `Basic base64(user:password)` (RFC 7617 section 2).
///
/// It carries the password itself, so it may go out over HTTPS only;
/// [`Session`] sees to that.
///
/// # Errors
///
/// A user name with a colon cannot be sent this way (RFC 7617 section 2)
/// and is refused.
// ASSUMPTION: the user name and the password go in as UTF-8. RFC 7617
// leaves the character set open unless the server names one, and the
// RobotWare 7 documentation (3HAC073675-001 rev L, Introduction) says only
// "Basic". Unverified until an OmniCore controller answers.
pub fn basic_header(user: &str, pass: &Secret) -> Result<String, RwsError> {
    if user.contains(':') {
        return Err(not_sent(
            "a user name with a colon cannot sign in to this controller (Basic sign-in \
             separates the name from the password by a colon).",
        ));
    }
    let pair = joined(&[user.as_bytes(), pass.expose().as_bytes()]);
    let header = format!("Basic {}", base64_encode(&pair));
    wipe(pair);
    Ok(header)
}

// ---- The exchange -----------------------------------------------------------

/// How a session signs in.
#[derive(Debug, Clone)]
pub enum Auth {
    /// HTTP digest (RobotWare 6). The state is the challenge in hand;
    /// `None` until the controller has sent one.
    Digest(Option<DigestState>),
    /// Basic, over HTTPS only (RobotWare 7).
    Basic,
}

/// One signed-in conversation with a controller: who signs in, how, and
/// the session cookies.
///
/// [`Session::send`] is the only way a request goes out:
///
/// - the cookies go with every request, and the cookies of every answer
///   are kept;
/// - a 401 is answered once with the credentials, and a second 401 is
///   [`RwsError::Auth`]. Only a challenge that says `stale=true` gets one
///   more answer, with its new nonce. So a wrong password is tried once
///   per request and never in a loop;
/// - a 503 in a session that had answers before means the controller has
///   dropped the session (a request without its cookie is answered 503,
///   and so is a controller with no free session): the cookies are
///   dropped, the request signs in anew, once. A second 503, or a 503
///   before any answer, is [`RwsError::SessionLimit`].
///
/// No `Authorization` is sent ahead of a challenge under digest sign-in:
/// the cookie keeps the session.
// ASSUMPTION: the cookie alone keeps a session, so that only a 401 needs
// the credentials again (docs/plan/m6-rws.md, R4). The manual says a
// session "is maintained using cookies" and that a missing cookie is
// answered 503; it shows no request sequence. To be settled by the live
// controller checklist.
// ASSUMPTION: a 503 inside a running session is treated as "the session
// is gone" and answered by one new sign-in (docs/plan/m6-rws.md, R19). The
// manual gives 503 both for a missing cookie and for a controller with no
// free session, and does not say how a client tells them apart.
#[derive(Debug)]
pub struct Session {
    addr: String,
    user: String,
    password: Secret,
    auth: Auth,
    jar: CookieJar,
    answered: bool,
}

impl Session {
    /// A session that signs in by HTTP digest. `addr` is the controller's
    /// address as `host:port`, for messages.
    #[must_use]
    pub fn digest(addr: impl Into<String>, user: impl Into<String>, password: Secret) -> Self {
        Self::new(addr.into(), user.into(), password, Auth::Digest(None))
    }

    /// A session that signs in by Basic. Its requests are refused unless
    /// the transport is `https`.
    #[must_use]
    pub fn basic(addr: impl Into<String>, user: impl Into<String>, password: Secret) -> Self {
        Self::new(addr.into(), user.into(), password, Auth::Basic)
    }

    fn new(addr: String, user: String, password: Secret, auth: Auth) -> Self {
        Self {
            addr,
            user,
            password,
            auth,
            jar: CookieJar::new(),
            answered: false,
        }
    }

    /// The controller's address as `host:port`.
    #[must_use]
    pub fn address(&self) -> &str {
        &self.addr
    }

    /// The user who signs in.
    #[must_use]
    pub fn user(&self) -> &str {
        &self.user
    }

    /// How the session signs in, with the digest challenge in hand.
    #[must_use]
    pub fn auth(&self) -> &Auth {
        &self.auth
    }

    /// The session cookies.
    #[must_use]
    pub fn cookies(&self) -> &CookieJar {
        &self.jar
    }

    /// Whether the controller has answered a request of this session
    /// (with anything but 401 or 503).
    #[must_use]
    pub fn is_signed_in(&self) -> bool {
        self.answered
    }

    /// Forgets the cookies and the challenge: after a logout, or when the
    /// controller has dropped the session. The next request signs in anew.
    pub fn forget(&mut self) {
        self.jar.clear();
        if let Auth::Digest(held) = &mut self.auth {
            *held = None;
        }
        self.answered = false;
    }

    /// Takes over the cookies of the session another connection of the
    /// same client signed in ("A single session can accommodate ... two
    /// HTTP connections", manual, index, "Session"): the next request of
    /// this value then belongs to that session without a sign-in of its
    /// own. With cookies in hand the session counts as answered, so a 503
    /// is read as "that session is gone" and answered by one new sign-in.
    pub(crate) fn adopt_cookies(&mut self, jar: CookieJar) {
        self.answered = !jar.is_empty();
        self.jar = jar;
    }

    /// Sends `req` and returns the controller's answer, signing in on the
    /// way as the type's description says. A `Cookie` or `Authorization`
    /// header on `req` itself is replaced by the session's own. The
    /// request is taken whole so that a large body (a file to upload) is
    /// never copied, however many times it has to go out.
    ///
    /// `doing` finishes "did not answer within ... while ...".
    ///
    /// # Errors
    ///
    /// [`RwsError::Auth`] for a refused user name or password,
    /// [`RwsError::SessionLimit`] for a 503, [`RwsError::Protocol`] for a
    /// challenge OpenStation cannot answer, and the transport's failure as
    /// its message. Any other status, 2xx or not, is returned as the
    /// answer.
    pub fn send(
        &mut self,
        transport: &mut dyn Transport,
        req: Request,
        doing: &'static str,
        timeout: Duration,
    ) -> Result<Response, RwsError> {
        let mut out = req;
        out.headers.retain(|(name, _)| {
            !name.eq_ignore_ascii_case("Cookie") && !name.eq_ignore_ascii_case("Authorization")
        });
        let own_headers = out.headers.len();
        let is_basic = matches!(self.auth, Auth::Basic);
        // Basic has no challenge to wait for: the first request of a
        // session carries the credentials.
        let mut authorization = if is_basic && !self.answered {
            Some(basic_over(transport, &self.user, &self.password)?)
        } else {
            None
        };
        let mut stale_answered = false;
        let mut signed_in_again = false;
        loop {
            out.headers.truncate(own_headers);
            if let Some(cookies) = self.jar.header() {
                out.headers.push(("Cookie".to_string(), cookies));
            }
            if let Some(value) = &authorization {
                out.headers
                    .push(("Authorization".to_string(), value.clone()));
            }
            let answer = transport
                .send(&out, timeout)
                .map_err(|e| e.into_rws(&self.addr, doing))?;
            self.jar.store(answer.set_cookies());

            match answer.status {
                401 => {
                    let refused = || RwsError::Auth {
                        addr: self.addr.clone(),
                    };
                    let credentials_went = authorization.is_some();
                    let next = match &mut self.auth {
                        Auth::Basic => {
                            if credentials_went {
                                return Err(refused());
                            }
                            // The cookie has run out: the credentials again.
                            basic_over(transport, &self.user, &self.password)?
                        }
                        Auth::Digest(held) => {
                            let offered =
                                DigestState::choose(answer.headers_named("WWW-Authenticate"))?;
                            if credentials_went {
                                if !offered.stale() || stale_answered {
                                    return Err(refused());
                                }
                                stale_answered = true;
                            }
                            let state = match held.take() {
                                Some(kept) if kept.continues(&offered) => held.insert(kept),
                                _ => held.insert(offered),
                            };
                            digest_header(
                                &self.user,
                                &self.password,
                                out.method,
                                &out.target,
                                state,
                                &cnonce(),
                            )
                        }
                    };
                    authorization = Some(next);
                }
                503 => {
                    if !self.answered || signed_in_again {
                        return Err(RwsError::SessionLimit {
                            addr: self.addr.clone(),
                        });
                    }
                    signed_in_again = true;
                    stale_answered = false;
                    self.forget();
                    authorization = if is_basic {
                        Some(basic_over(transport, &self.user, &self.password)?)
                    } else {
                        None
                    };
                }
                _ => {
                    self.answered = true;
                    return Ok(answer);
                }
            }
        }
    }
}

/// The Basic header, only when the transport is HTTPS.
fn basic_over(transport: &dyn Transport, user: &str, pass: &Secret) -> Result<String, RwsError> {
    if transport.scheme() != "https" {
        return Err(not_sent(
            "the address is plain http, and OpenStation sends a user name and password by \
             Basic sign-in only over https. Use the controller's https:// address.",
        ));
    }
    basic_header(user, pass)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::http::TransportError;

    // RFC 7616 section 3.9.1, "Example with SHA-256 and MD5": the two
    // challenges the server sends, SHA-256 first.
    const RFC7616_SHA256: &str = "Digest realm=\"http-auth@example.org\", \
        qop=\"auth, auth-int\", algorithm=SHA-256, \
        nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", \
        opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\"";
    const RFC7616_MD5: &str = "Digest realm=\"http-auth@example.org\", \
        qop=\"auth, auth-int\", algorithm=MD5, \
        nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", \
        opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\"";
    const RFC7616_CNONCE: &str = "f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ";

    // RFC 2617 section 3.5: the example challenge.
    const RFC2617: &str = "Digest realm=\"testrealm@host.com\", qop=\"auth,auth-int\", \
        nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\", \
        opaque=\"5ccc069c403ebaf9f0171e9517f40e41\"";

    fn mufasa() -> Secret {
        Secret::new("Circle of Life")
    }

    fn param(header: &str, name: &str) -> String {
        let list = challenges(header);
        assert_eq!(list.len(), 1, "{header}");
        assert_eq!(list[0].scheme, "Digest");
        list[0]
            .param(name)
            .unwrap_or_else(|| panic!("no {name} in {header}"))
            .to_string()
    }

    /// RFC 7616 section 3.9.1: user Mufasa, password "Circle of Life", GET
    /// /dir/index.html, the MD5 challenge, the example's cnonce.
    #[test]
    fn digest_rfc7616_mufasa_md5() {
        let mut state = DigestState::choose([RFC7616_MD5]).unwrap();
        let header = digest_header(
            "Mufasa",
            &mufasa(),
            "GET",
            "/dir/index.html",
            &mut state,
            RFC7616_CNONCE,
        );
        assert_eq!(
            header,
            "Digest username=\"Mufasa\", realm=\"http-auth@example.org\", \
             nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", uri=\"/dir/index.html\", \
             response=\"8ca523f5e9506fed4657c9700eebdbec\", algorithm=MD5, \
             opaque=\"FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS\", qop=auth, nc=00000001, \
             cnonce=\"f2/wE4q74E6zIJEtWaHKaf5wv/H5QzzpXusqGemxURZJ\""
        );
        // The next answer to the same challenge counts up, and so differs.
        // (Value from a second implementation, .NET's MD5, with nc=2.)
        let again = digest_header(
            "Mufasa",
            &mufasa(),
            "GET",
            "/dir/index.html",
            &mut state,
            RFC7616_CNONCE,
        );
        assert_eq!(param(&again, "nc"), "00000002");
        assert_eq!(
            param(&again, "response"),
            "4b5d595ecf2db9df612ea5b45cd97101"
        );
        // A wrong password gives another answer.
        let mut fresh = DigestState::choose([RFC7616_MD5]).unwrap();
        let wrong = digest_header(
            "Mufasa",
            &Secret::new("Circle of life"),
            "GET",
            "/dir/index.html",
            &mut fresh,
            RFC7616_CNONCE,
        );
        assert_ne!(
            param(&wrong, "response"),
            "8ca523f5e9506fed4657c9700eebdbec"
        );
    }

    /// The same example with the SHA-256 challenge.
    #[test]
    fn digest_rfc7616_mufasa_sha256() {
        let mut state = DigestState::choose([RFC7616_SHA256]).unwrap();
        let header = digest_header(
            "Mufasa",
            &mufasa(),
            "GET",
            "/dir/index.html",
            &mut state,
            RFC7616_CNONCE,
        );
        assert_eq!(
            param(&header, "response"),
            "753927fa0e85d155564e2e272a28d1802ca10daf4496794697cf8db5856cb6c1"
        );
        assert_eq!(param(&header, "algorithm"), "SHA-256");
        assert_eq!(param(&header, "qop"), "auth");
    }

    /// The challenge pair of RFC 7616 section 3.9.1, SHA-256 first: MD5 is
    /// picked, `qop="auth, auth-int"` is read as a list, and `opaque` goes
    /// back as it came.
    #[test]
    fn digest_picks_md5_from_two_challenges() {
        let answer = |headers: &[&str]| {
            let mut state = DigestState::choose(headers.iter().copied()).unwrap();
            digest_header(
                "Mufasa",
                &mufasa(),
                "GET",
                "/dir/index.html",
                &mut state,
                RFC7616_CNONCE,
            )
        };
        let both_in_one = format!("{RFC7616_SHA256}, {RFC7616_MD5}");
        for headers in [
            vec![RFC7616_SHA256, RFC7616_MD5],
            vec![RFC7616_MD5, RFC7616_SHA256],
            vec![both_in_one.as_str()],
        ] {
            let header = answer(&headers);
            assert_eq!(param(&header, "algorithm"), "MD5", "{headers:?}");
            assert_eq!(
                param(&header, "response"),
                "8ca523f5e9506fed4657c9700eebdbec"
            );
            assert_eq!(
                param(&header, "opaque"),
                "FQhe/qaU925kfnzjCev0ciny7QMkPqMAFRtzCUYo5tdS"
            );
            assert_eq!(param(&header, "qop"), "auth");
        }
        // SHA-256 is used when it is the only one with qop=auth: the rank
        // is MD5 with auth, SHA-256 with auth, MD5 without qop.
        let old_md5 = "Digest realm=\"http-auth@example.org\", nonce=\"old\"";
        let header = answer(&[old_md5, RFC7616_SHA256, "Basic realm=\"x\""]);
        assert_eq!(param(&header, "algorithm"), "SHA-256");
        let header = answer(&[old_md5, "Digest realm=\"r\", nonce=\"n\", qop=auth-int"]);
        assert_eq!(param(&header, "nonce"), "old");
    }

    /// A challenge without `qop` is answered the RFC 2617 way: no `qop`,
    /// `nc` or `cnonce`, and `response = H(H(A1):nonce:H(A2))`. The inputs
    /// are RFC 2617 section 3.5's example; the value without qop was
    /// computed with a second implementation (.NET's MD5), the value with
    /// qop is the one the RFC prints.
    #[test]
    fn digest_without_qop_rfc2617() {
        let pass = Secret::new("Circle Of Life");
        let no_qop = "Digest realm=\"testrealm@host.com\", \
            nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\", \
            opaque=\"5ccc069c403ebaf9f0171e9517f40e41\"";
        let mut state = DigestState::choose([no_qop]).unwrap();
        let header = digest_header(
            "Mufasa",
            &pass,
            "GET",
            "/dir/index.html",
            &mut state,
            "0a4f113b",
        );
        assert_eq!(
            header,
            "Digest username=\"Mufasa\", realm=\"testrealm@host.com\", \
             nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\", uri=\"/dir/index.html\", \
             response=\"670fd8c2df070c60b045671b8b24ff02\", \
             opaque=\"5ccc069c403ebaf9f0171e9517f40e41\""
        );

        let mut state = DigestState::choose([RFC2617]).unwrap();
        let header = digest_header(
            "Mufasa",
            &pass,
            "GET",
            "/dir/index.html",
            &mut state,
            "0a4f113b",
        );
        assert_eq!(
            param(&header, "response"),
            "6629fae49393a05397450978507c4ef1"
        );
        assert_eq!(param(&header, "cnonce"), "0a4f113b");
        assert!(
            !header.contains("algorithm"),
            "no algorithm is named back when the challenge named none"
        );
    }

    /// What OpenStation cannot answer is refused, and the message names
    /// what the controller offered.
    #[test]
    fn digest_refuses_md5_sess() {
        let refused = |headers: &[&str]| {
            DigestState::choose(headers.iter().copied())
                .unwrap_err()
                .to_string()
        };
        let can = "OpenStation signs in with Digest: MD5 or SHA-256 with qop \"auth\", or MD5 \
                   without qop.";
        assert_eq!(
            refused(&["Digest realm=\"r\", nonce=\"n\", qop=\"auth\", algorithm=MD5-sess"]),
            format!(
                "Unexpected answer from the controller: it asks for a sign-in OpenStation does \
                 not have (Digest algorithm=MD5-sess qop=auth). {can}"
            )
        );
        assert_eq!(
            refused(&[
                "Digest realm=\"r\", nonce=\"n\", qop=\"auth\", algorithm=SHA-256-sess",
                "Digest realm=\"r\", nonce=\"n\", qop=\"auth-int\"",
                "Digest realm=\"r\", nonce=\"n\", qop=\"auth\", userhash=true",
                "Negotiate, Basic realm=\"r\"",
            ]),
            format!(
                "Unexpected answer from the controller: it asks for a sign-in OpenStation does \
                 not have (Digest algorithm=SHA-256-sess qop=auth; Digest qop=auth-int; Digest \
                 qop=auth userhash=true; Negotiate). {can}"
            )
        );
        // SHA-256 needs qop (RFC 7616); a challenge without realm or nonce
        // cannot be answered.
        assert!(
            refused(&["Digest realm=\"r\", nonce=\"n\", algorithm=SHA-256"])
                .contains("(Digest algorithm=SHA-256)")
        );
        assert!(
            refused(&["Digest qop=\"auth\""])
                .contains("(Digest qop=auth without a realm or a nonce)")
        );
        assert_eq!(
            refused(&[]),
            "Unexpected answer from the controller: it asks to sign in (HTTP 401) without \
             saying how: the answer has no WWW-Authenticate challenge."
        );
        assert_eq!(refused(&["", " , "]), refused(&[]));
        // The controller's words are network input: one line, cut short.
        let noisy = format!(
            "Digest realm=\"r\", nonce=\"n\", algorithm=\"X\r\n{}\"",
            "y".repeat(500)
        );
        let text = refused(&[noisy.as_str()]);
        assert!(!text.contains('\n') && !text.contains('\r'));
        assert!(text.len() < 320, "{}", text.len());
    }

    /// The `uri` of the answer is the request target as it is sent, byte
    /// for byte, with its query, and it is what the hash covers.
    #[test]
    fn digest_uri_is_exact_request_target() {
        let pass = Secret::new("Circle Of Life");
        let no_qop = "Digest realm=\"testrealm@host.com\", \
            nonce=\"dcd98b7102dd2f0e8b11d0f600bfb0c093\"";
        let ha1 = hex(&md5(b"Mufasa:testrealm@host.com:Circle Of Life"));
        for target in [
            "/rw/rapid/execution?action=start",
            "/fileservice/$home/Station.mod",
            "/rw/iosystem/signals/Local/DRV_1/DRV1K1?action=set",
            "/subscription/1/rw/iosystem/signals/Virtual1/Board1/di1;state",
            "/rw/rapid/tasks/T_ROB1/pcp?action=set-pp-routine",
        ] {
            let mut state = DigestState::choose([no_qop]).unwrap();
            let header = digest_header("Mufasa", &pass, "POST", target, &mut state, "c");
            assert!(
                header.contains(&format!(", uri=\"{target}\", ")),
                "{header}"
            );
            let ha2 = hex(&md5(format!("POST:{target}").as_bytes()));
            let want = hex(&md5(format!(
                "{ha1}:dcd98b7102dd2f0e8b11d0f600bfb0c093:{ha2}"
            )
            .as_bytes()));
            assert_eq!(param(&header, "response"), want, "{target}");
        }
        // The first of them against a second implementation (.NET's MD5).
        let mut state = DigestState::choose([no_qop]).unwrap();
        let header = digest_header(
            "Mufasa",
            &pass,
            "POST",
            "/rw/rapid/execution?action=start",
            &mut state,
            "c",
        );
        assert_eq!(
            param(&header, "response"),
            "4a6fac91e679e7c67cba8d37087bfe44"
        );
        // The query is part of it: another action, another answer.
        let mut state = DigestState::choose([no_qop]).unwrap();
        let other = digest_header(
            "Mufasa",
            &pass,
            "POST",
            "/rw/rapid/execution?action=stop",
            &mut state,
            "c",
        );
        assert_ne!(param(&other, "response"), param(&header, "response"));
    }

    /// `WWW-Authenticate` values as servers write them: several challenges
    /// in one value, quoted commas and escapes, loose spacing, upper-case
    /// names. No text makes the reader fail or loop.
    #[test]
    fn challenge_lists_are_read() {
        let list = challenges(
            "Newauth realm=\"apps\", type=1, title=\"Login to \\\"apps\\\"\", \
             Basic realm=\"simple\",Digest REALM = \"a, b\" ,nonce=abc, Negotiate",
        );
        let shown: Vec<(String, Vec<(String, String)>)> =
            list.into_iter().map(|c| (c.scheme, c.params)).collect();
        let pair = |n: &str, v: &str| (n.to_string(), v.to_string());
        assert_eq!(
            shown,
            vec![
                (
                    "Newauth".to_string(),
                    vec![
                        pair("realm", "apps"),
                        pair("type", "1"),
                        pair("title", "Login to \"apps\"")
                    ]
                ),
                ("Basic".to_string(), vec![pair("realm", "simple")]),
                (
                    "Digest".to_string(),
                    vec![pair("realm", "a, b"), pair("nonce", "abc")]
                ),
                ("Negotiate".to_string(), vec![]),
            ]
        );
        assert!(challenges("").is_empty());
        assert!(challenges(" , ,, ").is_empty());
        // The scheme's name is matched without regard to case, and the
        // stale flag is read.
        let state =
            DigestState::choose(["dIGEST Realm=\"r\", NONCE=\"n\", Stale=TRUE, QOP=\"AUTH\""])
                .unwrap();
        assert!(state.stale());
        assert_eq!(state.realm(), "r");
        assert!(!DigestState::choose([RFC7616_MD5]).unwrap().stale());

        // Every cut of a header, and odd bytes, read without a failure.
        let odd = "Digest realm=\"a\\\"b\\\\\", =x, \"loose\", nonce=\"n\" junk, é=1, q=\"open";
        for cut in 0..=odd.len() {
            if odd.is_char_boundary(cut) {
                let _ = challenges(&odd[..cut]);
                let _ = DigestState::choose([&odd[..cut]]);
            }
        }
        let read = challenges(odd);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].param("realm"), Some("a\"b\\"));
        assert_eq!(read[0].param("nonce"), Some("n"));
        assert_eq!(read[0].param("q"), Some("open"));
    }

    /// A realm or user name with a quote goes back escaped, and the hash
    /// covers the text without the escapes.
    #[test]
    fn quotes_are_escaped_in_the_answer() {
        let mut state =
            DigestState::choose(["Digest realm=\"a \\\"b\\\"\", nonce=\"n\", qop=\"auth\""])
                .unwrap();
        assert_eq!(state.realm(), "a \"b\"");
        let header = digest_header("o\"hara", &Secret::new("pw"), "GET", "/", &mut state, "c");
        assert!(header.starts_with("Digest username=\"o\\\"hara\", realm=\"a \\\"b\\\"\", "));
        let ha1 = hex(&md5(b"o\"hara:a \"b\":pw"));
        let ha2 = hex(&md5(b"GET:/"));
        let want = hex(&md5(format!("{ha1}:n:00000001:c:auth:{ha2}").as_bytes()));
        assert_eq!(param(&header, "response"), want);
        assert_eq!(param(&header, "username"), "o\"hara");
    }

    /// A user name and password outside ASCII: ISO Latin-1 bytes unless
    /// the challenge says `charset=UTF-8`. Both values were computed with
    /// a second implementation (.NET's MD5 over the Latin-1 and the UTF-8
    /// bytes).
    #[test]
    fn credentials_outside_ascii() {
        let user = "Bj\u{f6}rn";
        let pass = Secret::new("l\u{f6}sen");
        let challenge = "Digest realm=\"validusers@robapi.abb\", nonce=\"abc123\", qop=\"auth\"";
        let mut state = DigestState::choose([challenge]).unwrap();
        let header = digest_header(
            user,
            &pass,
            "GET",
            "/rw/system",
            &mut state,
            "0011223344556677",
        );
        assert_eq!(
            param(&header, "response"),
            "3cd7db295e06ac13028c43acf5f2e0b4"
        );
        assert_eq!(param(&header, "username"), "Bj\u{f6}rn");

        let utf8 = format!("{challenge}, charset=UTF-8");
        let mut state = DigestState::choose([utf8.as_str()]).unwrap();
        let header = digest_header(
            user,
            &pass,
            "GET",
            "/rw/system",
            &mut state,
            "0011223344556677",
        );
        assert_eq!(
            param(&header, "response"),
            "90309516858b95f9efc11a88fad16845"
        );
        // The name goes out as its UTF-8 bytes, one header character each.
        assert_eq!(param(&header, "username"), "Bj\u{c3}\u{b6}rn");
    }

    #[test]
    fn cnonce_is_fresh_each_time() {
        let many: Vec<String> = (0..200).map(|_| cnonce()).collect();
        for text in &many {
            assert_eq!(text.len(), 32);
            assert!(text.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        let mut unique = many.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), many.len(), "a cnonce came twice");
    }

    /// A password never prints, whatever formats it.
    #[test]
    fn secret_is_never_printed() {
        let secret = Secret::new("planted-password-73");
        let session = Session::digest("192.168.125.1:80", "Default User", secret.clone());
        for shown in [
            format!("{secret}"),
            format!("{secret:?}"),
            format!("{secret:#?}"),
            format!("{session:?}"),
            format!("{:?}", Some(&secret)),
        ] {
            assert!(!shown.contains("planted"), "{shown}");
            assert!(shown.contains("••••"), "{shown}");
        }
        assert_eq!(secret.expose(), "planted-password-73");
        assert!(!secret.is_empty());
        assert!(Secret::from("").is_empty());
    }

    /// RFC 7617 section 2's example, and the documentation's sample user.
    #[test]
    fn basic_header_is_base64_of_user_and_password() {
        assert_eq!(
            basic_header("Aladdin", &Secret::new("open sesame")).unwrap(),
            "Basic QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
        assert_eq!(
            basic_header("Default User", &Secret::new("robotics")).unwrap(),
            "Basic RGVmYXVsdCBVc2VyOnJvYm90aWNz"
        );
        // UTF-8 bytes (value from .NET's Convert.ToBase64String).
        assert_eq!(
            basic_header("Bj\u{f6}rn", &Secret::new("l\u{f6}sen")).unwrap(),
            "Basic QmrDtnJuOmzDtnNlbg=="
        );
        assert_eq!(
            basic_header("a:b", &Secret::new("c"))
                .unwrap_err()
                .to_string(),
            "Not sent: a user name with a colon cannot sign in to this controller (Basic \
             sign-in separates the name from the password by a colon)."
        );
    }

    // ---- The exchange, against a scripted controller --------------------------

    const USER: &str = "Default User";
    const PASSWORD: &str = "robotics";
    const ADDR: &str = "192.168.125.1:80";
    const WAIT: Duration = Duration::from_secs(10);

    /// A transport that hands every request to a closure.
    struct Scripted<F> {
        scheme: &'static str,
        seen: Vec<Request>,
        answer: F,
    }

    impl<F> Scripted<F>
    where
        F: FnMut(&Request, usize) -> Result<Response, TransportError> + Send,
    {
        fn new(scheme: &'static str, answer: F) -> Self {
            Self {
                scheme,
                seen: Vec::new(),
                answer,
            }
        }
    }

    impl<F> Transport for Scripted<F>
    where
        F: FnMut(&Request, usize) -> Result<Response, TransportError> + Send,
    {
        fn send(&mut self, req: &Request, _timeout: Duration) -> Result<Response, TransportError> {
            let index = self.seen.len();
            self.seen.push(req.clone());
            (self.answer)(req, index)
        }

        fn scheme(&self) -> &'static str {
            self.scheme
        }
    }

    fn header_of<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
        req.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn answer(status: u16, headers: &[(&str, &str)]) -> Result<Response, TransportError> {
        Ok(Response {
            status,
            headers: headers
                .iter()
                .map(|(n, v)| ((*n).to_string(), (*v).to_string()))
                .collect(),
            body: Vec::new(),
        })
    }

    /// The challenge the mock controller of this crate will send (the
    /// realm text is invented; the manual shows no challenge).
    fn challenge(nonce: &str, stale: bool) -> Result<Response, TransportError> {
        let stale = if stale { ", stale=true" } else { "" };
        let value = format!(
            "Digest realm=\"validusers@robapi.abb\", nonce=\"{nonce}\", qop=\"auth\", \
             algorithm=MD5{stale}"
        );
        answer(401, &[("WWW-Authenticate", value.as_str())])
    }

    /// The server's side of digest, written out here on its own: whether
    /// the request's `Authorization` is the right answer to `nonce` for
    /// the sample user.
    fn signed(req: &Request, nonce: &str) -> bool {
        let Some(value) = header_of(req, "Authorization") else {
            return false;
        };
        let p = |name: &str| param(value, name);
        let ha1 = hex(&md5(
            format!("{USER}:validusers@robapi.abb:{PASSWORD}").as_bytes()
        ));
        let ha2 = hex(&md5(format!("{}:{}", req.method, req.target).as_bytes()));
        let want = hex(&md5(format!(
            "{ha1}:{nonce}:{}:{}:auth:{ha2}",
            p("nc"),
            p("cnonce")
        )
        .as_bytes()));
        p("username") == USER
            && p("nonce") == nonce
            && p("uri") == req.target
            && p("qop") == "auth"
            && p("response") == want
    }

    fn sample_session() -> Session {
        Session::digest(ADDR, USER, Secret::new(PASSWORD))
    }

    /// The whole sign-in: a 401, one answer with the credentials, the two
    /// cookies kept, and the next request carried by the cookies alone.
    #[test]
    fn session_answers_a_challenge_and_keeps_the_cookies() {
        let mut controller = Scripted::new("http", |req: &Request, _| {
            if header_of(req, "Cookie") == Some("-http-session-=s1; ABBCX=7") {
                answer(204, &[])
            } else if signed(req, "n-1") {
                answer(
                    200,
                    &[
                        ("Set-Cookie", "-http-session-=s1; path=/; httponly"),
                        ("Set-Cookie", "ABBCX=7; path=/; httponly"),
                    ],
                )
            } else {
                challenge("n-1", false)
            }
        });
        let mut session = sample_session();
        assert!(!session.is_signed_in());
        let first = session
            .send(
                &mut controller,
                Request::new("GET", "/rw/system"),
                "reading the system",
                WAIT,
            )
            .unwrap();
        assert_eq!(first.status, 200);
        assert!(session.is_signed_in());
        assert_eq!(session.cookies().get("ABBCX"), Some("7"));
        assert_eq!(controller.seen.len(), 2);
        assert_eq!(header_of(&controller.seen[0], "Authorization"), None);
        assert_eq!(header_of(&controller.seen[0], "Cookie"), None);
        assert!(signed(&controller.seen[1], "n-1"));
        assert!(matches!(session.auth(), Auth::Digest(Some(_))));

        // The start request of the manual: one request, the cookies, no
        // credentials. A cookie or credentials the caller put on the
        // request do not go out.
        let start = Request::new("POST", "/rw/rapid/execution?action=start")
            .with_header("Content-Type", "application/x-www-form-urlencoded")
            .with_header("cookie", "stolen=1")
            .with_header("AUTHORIZATION", "Basic eDp5")
            .with_body("regain=continue&execmode=continue&cycle=once");
        let second = session
            .send(&mut controller, start.clone(), "starting the program", WAIT)
            .unwrap();
        assert_eq!(second.status, 204);
        assert_eq!(controller.seen.len(), 3);
        let sent = &controller.seen[2];
        assert_eq!(header_of(sent, "Authorization"), None);
        assert_eq!(
            header_of(sent, "Cookie"),
            Some("-http-session-=s1; ABBCX=7")
        );
        assert_eq!(sent.headers.len(), 2, "{sent:?}");
        assert_eq!(sent.body, start.body);

        // After forget (a logout) the next request signs in anew.
        session.forget();
        assert!(!session.is_signed_in());
        assert!(session.cookies().is_empty());
        session
            .send(
                &mut controller,
                Request::new("GET", "/rw/system"),
                "x",
                WAIT,
            )
            .unwrap();
        assert_eq!(controller.seen.len(), 5);
    }

    /// A wrong password: the credentials go out once, then the message.
    /// The controller's fresh nonce on its second 401 is not a reason to
    /// try again.
    #[test]
    fn wrong_password_is_tried_once() {
        let mut controller = Scripted::new("http", |_: &Request, index| {
            challenge(&format!("n-{index}"), false)
        });
        let mut session = Session::digest(ADDR, USER, Secret::new("wrong"));
        let error = session
            .send(
                &mut controller,
                Request::new("GET", "/rw/system"),
                "reading the system",
                WAIT,
            )
            .unwrap_err();
        assert_eq!(
            error,
            RwsError::Auth {
                addr: ADDR.to_string()
            }
        );
        assert_eq!(
            error.to_string(),
            "The controller at 192.168.125.1:80 refused the user name or password (HTTP 401). \
             Check the user and password in the controller's user list (UAS) and connect again."
        );
        assert_eq!(
            controller.seen.len(),
            2,
            "the password went out more than once"
        );
        assert!(!session.is_signed_in());
        // A challenge OpenStation cannot answer is named, and no
        // credentials go out at all.
        let mut controller = Scripted::new("http", |_: &Request, _| {
            answer(
                401,
                &[(
                    "WWW-Authenticate",
                    "Digest realm=\"r\", nonce=\"n\", algorithm=MD5-sess",
                )],
            )
        });
        let error = sample_session()
            .send(
                &mut controller,
                Request::new("GET", "/rw/system"),
                "x",
                WAIT,
            )
            .unwrap_err();
        assert!(
            matches!(&error, RwsError::Protocol(text) if text.contains("MD5-sess")),
            "{error:?}"
        );
        assert_eq!(controller.seen.len(), 1);
    }

    /// `stale=true` gets exactly one more answer, with the new nonce.
    #[test]
    fn stale_nonce_gets_one_more_answer() {
        let mut controller = Scripted::new("http", |req: &Request, _| {
            if signed(req, "n-2") {
                answer(200, &[])
            } else if signed(req, "n-1") {
                challenge("n-2", true)
            } else {
                challenge("n-1", false)
            }
        });
        let mut session = sample_session();
        let load = Request::new("POST", "/rw/rapid/tasks/T_ROB1?action=loadmod")
            .with_header("Content-Type", "application/x-www-form-urlencoded")
            .with_body("modulepath=$HOME/Station.mod&replace=true");
        session
            .send(&mut controller, load.clone(), "x", WAIT)
            .unwrap();
        assert_eq!(controller.seen.len(), 3);
        // Every time the request goes out it is the whole request: the
        // same line, body and own header, with only the sign-in added.
        for (index, sent) in controller.seen.iter().enumerate() {
            assert_eq!((sent.method, &sent.target), (load.method, &load.target));
            assert_eq!(sent.body, load.body, "attempt {index}");
            assert_eq!(sent.headers[0], load.headers[0], "attempt {index}");
            assert_eq!(sent.headers.len(), if index == 0 { 1 } else { 2 });
        }

        // A controller that says stale every time is not answered for ever.
        let mut controller = Scripted::new("http", |_: &Request, index| {
            challenge(&format!("n-{index}"), true)
        });
        let error = sample_session()
            .send(
                &mut controller,
                Request::new("GET", "/rw/system"),
                "x",
                WAIT,
            )
            .unwrap_err();
        assert_eq!(
            error,
            RwsError::Auth {
                addr: ADDR.to_string()
            }
        );
        assert_eq!(controller.seen.len(), 3);
    }

    /// `nc` counts up while the controller keeps its nonce, and starts
    /// again at 1 with a new one.
    #[test]
    fn nc_counts_per_nonce() {
        let mut controller = Scripted::new("http", |req: &Request, index| {
            let nonce = if index < 4 { "kept" } else { "new" };
            if signed(req, nonce) {
                answer(200, &[])
            } else {
                challenge(nonce, false)
            }
        });
        let mut session = sample_session();
        for _ in 0..3 {
            session
                .send(
                    &mut controller,
                    Request::new("GET", "/rw/system"),
                    "x",
                    WAIT,
                )
                .unwrap();
        }
        let counts: Vec<String> = controller
            .seen
            .iter()
            .filter_map(|req| header_of(req, "Authorization"))
            .map(|value| param(value, "nc"))
            .collect();
        assert_eq!(counts, ["00000001", "00000002", "00000001"]);
    }

    /// A 503 in a running session: the cookies are dropped and the request
    /// signs in once more (R19). A second 503, or a 503 before any answer,
    /// is the session-limit message.
    #[test]
    fn dropped_session_signs_in_again_once() {
        // The controller knows session s1 until it "restarts", then s2.
        let mut live = "s1";
        let mut controller = Scripted::new("http", move |req: &Request, index| {
            if index == 2 {
                live = "s2";
            }
            let cookie = header_of(req, "Cookie");
            if cookie == Some(format!("-http-session-={live}").as_str()) {
                answer(200, &[])
            } else if cookie.is_some() {
                answer(503, &[])
            } else if signed(req, "n") {
                let set = format!("-http-session-={live}; path=/");
                answer(200, &[("Set-Cookie", set.as_str())])
            } else {
                challenge("n", false)
            }
        });
        let mut session = sample_session();
        let get = Request::new("GET", "/rw/panel/ctrlstate");
        session
            .send(&mut controller, get.clone(), "x", WAIT)
            .unwrap();
        assert_eq!(session.cookies().get("-http-session-"), Some("s1"));
        // Request 2 carries s1 and gets 503; then no cookie, 401; then the
        // credentials, 200 and s2.
        session
            .send(&mut controller, get.clone(), "x", WAIT)
            .unwrap();
        assert_eq!(controller.seen.len(), 5);
        assert_eq!(
            header_of(&controller.seen[2], "Cookie"),
            Some("-http-session-=s1")
        );
        assert_eq!(header_of(&controller.seen[3], "Cookie"), None);
        assert_eq!(header_of(&controller.seen[3], "Authorization"), None);
        assert_eq!(session.cookies().get("-http-session-"), Some("s2"));

        // 503 again after the new sign-in: the message, after two requests.
        let mut controller = Scripted::new("http", |_: &Request, index| {
            if index == 0 {
                answer(200, &[("Set-Cookie", "ABBCX=1")])
            } else {
                answer(503, &[])
            }
        });
        let mut session = sample_session();
        session
            .send(&mut controller, get.clone(), "x", WAIT)
            .unwrap();
        let error = session
            .send(&mut controller, get.clone(), "x", WAIT)
            .unwrap_err();
        assert_eq!(
            error,
            RwsError::SessionLimit {
                addr: ADDR.to_string()
            }
        );
        assert_eq!(
            error.to_string(),
            "The controller has no free Robot Web Services session (HTTP 503). Close other RWS \
             clients or wait 5 minutes for idle sessions to end."
        );
        assert_eq!(controller.seen.len(), 3);
        assert_eq!(header_of(&controller.seen[2], "Cookie"), None);

        // 503 at the first request of a session: no second try.
        let mut controller = Scripted::new("http", |_: &Request, _| answer(503, &[]));
        let error = sample_session()
            .send(&mut controller, get.clone(), "x", WAIT)
            .unwrap_err();
        assert_eq!(
            error,
            RwsError::SessionLimit {
                addr: ADDR.to_string()
            }
        );
        assert_eq!(controller.seen.len(), 1);
    }

    /// Basic sign-in: never over plain http; over https the credentials go
    /// with the first request, then the cookie carries the session.
    #[test]
    fn basic_goes_over_https_only() {
        const BASIC: &str = "Basic RGVmYXVsdCBVc2VyOnJvYm90aWNz";
        let mut plain = Scripted::new("http", |_: &Request, _| answer(200, &[]));
        let mut session = Session::basic(ADDR, USER, Secret::new(PASSWORD));
        let error = session
            .send(&mut plain, Request::new("GET", "/rw/system"), "x", WAIT)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Not sent: the address is plain http, and OpenStation sends a user name and \
             password by Basic sign-in only over https. Use the controller's https:// address."
        );
        assert!(plain.seen.is_empty(), "something was sent over plain http");

        let mut expired = false;
        let mut secure = Scripted::new("https", move |req: &Request, index| {
            if index == 2 {
                expired = true;
            }
            match (header_of(req, "Authorization"), header_of(req, "Cookie")) {
                (Some(BASIC), _) => answer(200, &[("Set-Cookie", "http-session=h1; path=/")]),
                (None, Some("http-session=h1")) if !expired => answer(200, &[]),
                _ => answer(401, &[("WWW-Authenticate", "Basic realm=\"r\"")]),
            }
        });
        let get = Request::new("GET", "/rw/system");
        session.send(&mut secure, get.clone(), "x", WAIT).unwrap();
        assert_eq!(secure.seen.len(), 1);
        assert_eq!(header_of(&secure.seen[0], "Authorization"), Some(BASIC));
        session.send(&mut secure, get.clone(), "x", WAIT).unwrap();
        assert_eq!(header_of(&secure.seen[1], "Authorization"), None);
        assert_eq!(
            header_of(&secure.seen[1], "Cookie"),
            Some("http-session=h1")
        );
        // The cookie runs out: a 401, then the credentials once more.
        session.send(&mut secure, get.clone(), "x", WAIT).unwrap();
        assert_eq!(secure.seen.len(), 4);
        assert_eq!(header_of(&secure.seen[2], "Authorization"), None);
        assert_eq!(header_of(&secure.seen[3], "Authorization"), Some(BASIC));

        // A wrong password over https: one request, then the message.
        let mut secure = Scripted::new("https", |_: &Request, _| {
            answer(401, &[("WWW-Authenticate", "Basic realm=\"r\"")])
        });
        let mut session = Session::basic(ADDR, USER, Secret::new("wrong"));
        let error = session
            .send(&mut secure, get.clone(), "x", WAIT)
            .unwrap_err();
        assert_eq!(
            error,
            RwsError::Auth {
                addr: ADDR.to_string()
            }
        );
        assert_eq!(secure.seen.len(), 1);
    }

    /// A transport failure comes back as its message, with the session's
    /// address and what was going on; an answer outside 2xx is an answer.
    #[test]
    fn session_passes_failures_and_refusals_on() {
        let mut silent = Scripted::new("http", |_: &Request, _| {
            Err(TransportError::Timeout {
                phase: crate::http::Phase::Head,
                after: WAIT,
            })
        });
        let error = sample_session()
            .send(
                &mut silent,
                Request::new("POST", "/rw/rapid/execution?action=start"),
                "starting the program",
                WAIT,
            )
            .unwrap_err();
        assert_eq!(
            error,
            RwsError::Timeout {
                addr: ADDR.to_string(),
                doing: "starting the program",
                after: WAIT
            }
        );
        let mut refusing = Scripted::new("http", |_: &Request, _| answer(403, &[]));
        let mut session = sample_session();
        let refused = session
            .send(
                &mut refusing,
                Request::new("POST", "/rw/mastership/rapid?action=request"),
                "x",
                WAIT,
            )
            .unwrap();
        assert_eq!(refused.status, 403);
        assert!(session.is_signed_in());
    }
}
