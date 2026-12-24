//! A sign-in server, a plain-HTTP transport and a browser stand-in, all on
//! this computer, for the tests and the verification scenes. Always
//! compiled (the release program's verification scene uses them), std
//! only, listening on `127.0.0.1` alone, and started only by a test or a
//! scene that runs with settings kept in memory.
//!
//! - [`MockAuth`]: an authorization server with the routes the flows need
//!   so far: the published settings at both well-known addresses (OpenID
//!   Connect Discovery §4 and RFC 8414 §3), `GET /authorize`, the
//!   `authorization_code` grant on `POST /token`, and the sign-in with a
//!   code: `POST /device` (RFC 8628 §3.1-3.2) and the device-code grant on
//!   `POST /token` (§3.4-3.5), which answers `authorization_pending` and
//!   `slow_down` as often as it is told to, and the keys its identity
//!   tokens are signed with at `GET /jwks.json` (a JWK Set, RFC 7517 §5);
//!   the `refresh_token` grant on `POST /token` (RFC 6749 §6), which hands
//!   out a new refresh token each time and refuses one used before
//!   (`invalid_grant`, as a server with rotating refresh tokens does);
//!   `POST /revoke` (RFC 7009: an empty 200); and a minimal chat at
//!   `POST /v1/chat/completions` and `POST /v1/responses`, which answers
//!   only `Authorization: Bearer <an access token it handed out and still
//!   accepts>` and 401 otherwise; with the same rule, the model list of a
//!   ChatGPT sign-in at `GET /v1/models`; and OpenRouter's sign-in, which
//!   ends with a key: its authorization page `GET /auth` and the key
//!   exchange `POST /api/v1/auth/keys`.
//!   It checks what a real server checks (RFC 7636 §4.6:
//!   `BASE64URL-ENCODE(SHA256(ASCII(code_verifier))) == code_challenge`;
//!   RFC 6749 §4.1.3: the same `redirect_uri`; RFC 8252 §8.5: no client
//!   secret from a native app) and can be told to misbehave ([`MockFail`]).
//! - [`PlainHttp`]: a [`Transport`] for `http://` on this computer, so the
//!   flows run without WinHTTP or curl.
//! - [`MockBrowser`]: an [`Opener`] that does what a browser does with the
//!   sign-in page, without one: it asks for the page, follows the redirect
//!   to the loopback address, and records what it saw.
//!
//! Its access and refresh tokens are random text, and its identity tokens
//! are signed (RS256) with the RSA key that RFC 7515 Appendix A.2 prints in
//! full, private part included. Anyone can sign with that key: nothing
//! here is a real credential.

use super::browser::{Opener, check_url};
use super::discovery::on_this_computer;
use super::flow::DEVICE_GRANT;
use super::http1;
use super::random;
use super::rsa;
use crate::crypto::{b64url_decode, b64url_encode, sha256};
use crate::http::{self, HttpError, HttpHead, Transport, Url};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How the mock sign-in server behaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockConfig {
    /// The client id it accepts (besides [`MockConfig::issued_client_id`]).
    pub client_id: String,
    /// A client id it hands out, as a server with dynamic registration does
    /// (Sign in with ChatGPT): when set, its answer to the browser carries
    /// it as `client_id`, and `/authorize` and `/token` accept it as well
    /// as [`MockConfig::client_id`].
    pub issued_client_id: Option<String>,
    /// A path after the server's address that makes up its issuer
    /// (`/realm`), or empty.
    pub issuer_path: String,
    /// The lifetime of an access token (`expires_in`, seconds).
    pub access_ttl: u64,
    /// It names itself (`iss`) in its answer to the browser and says so in
    /// its settings (RFC 9207).
    pub iss_param: bool,
    /// Its settings are at the OpenID Connect address; when not, that
    /// address answers 404 and only the RFC 8414 one answers.
    pub oidc_discovery: bool,
    /// Its settings list the PKCE methods (`code_challenge_methods_supported`).
    pub list_pkce_methods: bool,
    /// Its token answers carry `scope`.
    pub scope_in_response: bool,
    /// The account's email in the identity token.
    pub account: String,
    /// A sign-in with a code: how many polls (counted from 0, by device
    /// code) answer `authorization_pending` before the tokens come. A poll
    /// that answers `slow_down` counts among them.
    pub device_pending: u32,
    /// A sign-in with a code: the numbers of the polls (from 0) that answer
    /// `slow_down` instead; none by default.
    pub device_slow_down_on: Vec<u32>,
    /// A sign-in with a code: the codes' lifetime (`expires_in`, seconds).
    pub device_expires_in: u64,
    /// A sign-in with a code: the answer carries `verification_uri_complete`
    /// (Microsoft Entra ID's does not).
    pub device_complete: bool,
    /// Its identity tokens are signed with RS256 by the key at
    /// `/jwks.json`, as a real server's are. When not, they are unsigned
    /// (`alg` none, an empty signature).
    pub sign_id_token: bool,
    /// The name (`kid`) of its signing key, in its tokens and in its key
    /// set.
    pub key_id: String,
    /// A renewal hands out a new refresh token and refuses the old one from
    /// then on; when not, the answer carries no refresh token and the old
    /// one stays good.
    pub rotate_refresh: bool,
    /// How it misbehaves, if it does.
    pub fail: Option<MockFail>,
}

impl Default for MockConfig {
    fn default() -> Self {
        Self {
            client_id: "openstation-test".to_owned(),
            issued_client_id: None,
            issuer_path: String::new(),
            access_ttl: 3600,
            iss_param: false,
            oidc_discovery: true,
            list_pkce_methods: true,
            scope_in_response: false,
            account: "test@example.invalid".to_owned(),
            device_pending: 0,
            device_slow_down_on: Vec::new(),
            device_expires_in: 900,
            device_complete: true,
            sign_id_token: true,
            key_id: MOCK_KEY_ID.to_owned(),
            rotate_refresh: true,
            fail: None,
        }
    }
}

/// What the mock's chat answers say.
pub const MOCK_ANSWER: &str = "Hi from the mock";

/// The one model the mock's model list offers (`GET /v1/models`).
pub const MOCK_MODEL: &str = "mock-model";

/// The code a user types in a sign-in with a code on the mock server.
pub const MOCK_USER_CODE: &str = "WDJB-MJHT";

/// The name (`kid`) of the mock server's signing key, unless
/// [`MockConfig::key_id`] gives another.
pub const MOCK_KEY_ID: &str = "mock-key-1";

/// The account an identity token names after it was changed
/// ([`MockFail::BadSignature`]).
pub const MOCK_INTRUDER: &str = "intruder@example.invalid";

/// One way for the mock server to misbehave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockFail {
    /// The user refuses on the sign-in page (`error=access_denied`).
    DenyConsent,
    /// The answer to the browser carries another `state`.
    WrongState,
    /// The answer to the browser names another issuer (`iss`).
    WrongIss,
    /// The answer to the browser leaves `iss` out, even when its settings
    /// say it is sent.
    DropIss,
    /// The answer to the browser leaves `client_id` out, even when a client
    /// id is issued.
    DropClientId,
    /// The answer to the browser carries a client id other than the issued
    /// one ([`OTHER_CLIENT_ID`]), whether one is issued or not.
    OtherClientId,
    /// The code exchange answers `invalid_grant`.
    InvalidGrantExchange,
    /// The token endpoint answers 500.
    Server500,
    /// Its settings name another issuer.
    IssuerMismatch,
    /// Its settings list only the `plain` PKCE method.
    NoS256,
    /// The sign-in page waits this long before it sends the browser back.
    SlowCallback(Duration),
    /// A device-code poll answers `expired_token`.
    DeviceExpired,
    /// A device-code poll answers `access_denied`.
    DeviceDenied,
    /// A device-code poll answers `authorization_declined` (Microsoft Entra
    /// ID's word for a refusal).
    DeviceDeclined,
    /// A device-code poll answers `bad_verification_code` (Microsoft Entra
    /// ID's; a code the flow does not know).
    DeviceBadCode,
    /// The identity token was changed after it was signed: it names the
    /// account [`MOCK_INTRUDER`] under the signature made for
    /// [`MockConfig::account`].
    BadSignature,
    /// The first answer of `/jwks.json` is a key set from before the keys
    /// were changed: it holds the signing key under another name (the name
    /// with `-old` appended). Every later answer is the current one.
    StaleKeys,
    /// A renewal (the `refresh_token` grant) answers `invalid_grant`.
    InvalidGrantRefresh,
    /// `/revoke` answers 503.
    RevokeFails,
    /// The chat answers 401 to every token.
    ApiRefuses,
    /// Its token answers carry a `scope` without the ChatGPT plan scope
    /// (`chatgpt.tokens.use.direct`), whatever was asked: the user did not
    /// allow plan use.
    NoPlanScope,
}

/// The client id the answer to the browser carries with
/// [`MockFail::OtherClientId`]; `/token` does not accept it.
pub const OTHER_CLIENT_ID: &str = "mock-other-client";

/// A request the mock server received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// `GET`, `POST` ...
    pub method: String,
    /// The path, without the query.
    pub path: String,
    /// The query's names and values.
    pub query: Vec<(String, String)>,
    /// The names and values of a form body, or the text members of a JSON
    /// object body (OpenRouter's key exchange).
    pub form: Vec<(String, String)>,
    /// The headers, as sent.
    pub headers: Vec<(String, String)>,
    /// When the whole request had arrived.
    pub at: Instant,
}

impl Seen {
    /// The first value of `name` in the query or the form.
    #[must_use]
    pub fn param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .chain(&self.form)
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// A code handed out by `/authorize`, waiting for its exchange.
#[derive(Debug)]
struct Grant {
    challenge: String,
    redirect_uri: String,
    client_id: String,
    nonce: Option<String>,
    resource: Option<String>,
    scope: String,
    used: bool,
}

/// A device code handed out by `/device`, waiting for its polls.
#[derive(Debug)]
struct DeviceGrant {
    client_id: String,
    scope: String,
    /// Polls answered so far.
    polls: u32,
    /// The tokens were given: the code is spent.
    done: bool,
}

/// A refresh token handed out, waiting for a renewal.
#[derive(Debug)]
struct RefreshGrant {
    client_id: String,
    scope: String,
    /// Renewed or revoked: refused from then on.
    used: bool,
}

/// What the server thread and the test share.
#[derive(Debug)]
struct Shared {
    config: MockConfig,
    base: String,
    seen: Mutex<Vec<Seen>>,
    grants: Mutex<HashMap<String, Grant>>,
    devices: Mutex<HashMap<String, DeviceGrant>>,
    refreshes: Mutex<HashMap<String, RefreshGrant>>,
    /// The access tokens the chat accepts.
    access: Mutex<Vec<String>>,
    stop: AtomicBool,
}

/// A running mock sign-in server. Dropping it stops the server.
#[derive(Debug)]
pub struct MockAuth {
    /// The server's address: `http://127.0.0.1:<port>`.
    pub base: String,
    shared: Arc<Shared>,
    addr: SocketAddr,
    thread: Option<JoinHandle<()>>,
}

/// A lock that a panicked holder left behind is still usable here: the
/// data are a test's records.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Now, in unix seconds.
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl MockAuth {
    /// Start a server with `config` on a free port of `127.0.0.1`.
    ///
    /// # Errors
    /// No port could be opened.
    pub fn start(config: MockConfig) -> Result<Self, String> {
        // The mock stands in for a sign-in server, so it is a sign-in for
        // the network guard: allowed only while the assistant is on (tests
        // switch it on with `netguard::allow`).
        netguard::check(
            netguard::Purpose::SignIn,
            netguard::Reach::Listen { port: 0 },
        )
        .map_err(|d| d.to_string())?;
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .map_err(|e| format!("the mock sign-in server could not open a port ({e})"))?;
        let addr = listener
            .local_addr()
            .map_err(|e| format!("the mock sign-in server's port is unknown ({e})"))?;
        let base = format!("http://127.0.0.1:{}", addr.port());
        let shared = Arc::new(Shared {
            config,
            base: base.clone(),
            seen: Mutex::new(Vec::new()),
            grants: Mutex::new(HashMap::new()),
            devices: Mutex::new(HashMap::new()),
            refreshes: Mutex::new(HashMap::new()),
            access: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
        });
        let server = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("mock-auth".to_owned())
            .spawn(move || {
                for stream in listener.incoming() {
                    if server.stop.load(Ordering::Relaxed) {
                        break;
                    }
                    if let Ok(stream) = stream {
                        server.serve(stream);
                    }
                }
            })
            .map_err(|e| format!("the mock sign-in server could not start ({e})"))?;
        Ok(Self {
            base,
            shared,
            addr,
            thread: Some(thread),
        })
    }

    /// The issuer: the address and the configured path.
    #[must_use]
    pub fn issuer(&self) -> String {
        self.shared.issuer()
    }

    /// Where the keys that sign its identity tokens are published.
    #[must_use]
    pub fn jwks_uri(&self) -> String {
        self.shared.jwks_uri()
    }

    /// Every request received so far, in order.
    #[must_use]
    pub fn requests(&self) -> Vec<Seen> {
        lock(&self.shared.seen).clone()
    }

    /// How many renewals (`refresh_token` grants on `/token`) it was asked
    /// for, answered or refused.
    #[must_use]
    pub fn refresh_count(&self) -> usize {
        lock(&self.shared.seen)
            .iter()
            .filter(|s| s.path == "/token" && s.param("grant_type") == Some("refresh_token"))
            .count()
    }

    /// Stop accepting every access token handed out so far (as after the
    /// account's password changed): the chat answers them 401. Refresh
    /// tokens stay good.
    pub fn refuse_access_tokens(&self) {
        lock(&self.shared.access).clear();
    }
}

impl Drop for MockAuth {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // Wake the blocked accept.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_secs(1));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Shared {
    fn issuer(&self) -> String {
        format!("{}{}", self.base, self.config.issuer_path)
    }

    fn jwks_uri(&self) -> String {
        format!("{}/jwks.json", self.base)
    }

    fn fails(&self, f: MockFail) -> bool {
        self.config.fail == Some(f)
    }

    /// `id` is the configured client id or the issued one.
    fn knows_client(&self, id: &str) -> bool {
        id == self.config.client_id || self.config.issued_client_id.as_deref() == Some(id)
    }

    /// Answer one connection.
    fn serve(&self, mut stream: TcpStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
        let stop = || self.stop.load(Ordering::Relaxed);
        let Ok((head, rest)) =
            http1::read_head(&mut stream, 64 * 1024, Duration::from_secs(5), &stop)
        else {
            return;
        };
        let Some((method, target)) = head.request_line() else {
            return;
        };
        let len = head.content_length().ok().flatten().unwrap_or(0);
        if len > http::FETCH_LIMIT {
            return;
        }
        let Ok(body) = http1::read_body(&mut stream, rest, len, Duration::from_secs(5), &stop)
        else {
            return;
        };
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let content_type = head.header("Content-Type").unwrap_or_default();
        let form = if content_type.starts_with("application/x-www-form-urlencoded") {
            http::parse_query(&String::from_utf8_lossy(&body))
        } else if content_type.starts_with("application/json") {
            json_text_members(&body)
        } else {
            Vec::new()
        };
        let seen = Seen {
            method: method.to_owned(),
            path: path.to_owned(),
            query: http::parse_query(query),
            form,
            headers: head.headers().to_vec(),
            at: Instant::now(),
        };
        lock(&self.seen).push(seen.clone());
        let reply = self.route(&seen);
        let _ = stream.write_all(&reply);
        let _ = stream.flush();
        let _ = stream.shutdown(std::net::Shutdown::Write);
    }

    fn route(&self, r: &Seen) -> Vec<u8> {
        let ip = &self.config.issuer_path;
        let oidc = format!("{ip}/.well-known/openid-configuration");
        let rfc8414 = format!("/.well-known/oauth-authorization-server{ip}");
        match (r.method.as_str(), r.path.as_str()) {
            ("GET", p) if p == oidc && self.config.oidc_discovery => {
                json_reply(200, &self.settings())
            }
            ("GET", p) if p == rfc8414 => json_reply(200, &self.settings()),
            ("GET", "/jwks.json") => json_reply(200, &self.keys()),
            ("GET", "/authorize") => self.authorize(r),
            ("POST", "/device") => self.device(r),
            ("POST", "/token") => self.token(r),
            ("POST", "/revoke") => self.revoke(r),
            ("POST", "/v1/chat/completions" | "/v1/responses") => self.chat(r),
            ("GET", "/v1/models") => self.models(r),
            ("GET", "/auth") => self.openrouter_authorize(r),
            ("POST", "/api/v1/auth/keys") => self.openrouter_keys(r),
            _ => http1::response(404, &[("Content-Type", "text/plain")], b"not found"),
        }
    }

    /// The request carries `Authorization: Bearer <an access token handed
    /// out and still accepted>`.
    fn bearer_accepted(&self, r: &Seen) -> bool {
        let bearer = r
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("Authorization"))
            .and_then(|(_, v)| v.strip_prefix("Bearer "))
            .unwrap_or_default();
        !self.fails(MockFail::ApiRefuses) && lock(&self.access).iter().any(|t| t == bearer)
    }

    /// `GET /v1/models`: the model list of a ChatGPT sign-in (Sign in with
    /// ChatGPT: "a `models` array" of entries with `slug`, `display_name`
    /// and `visibility`), for an accepted access token: [`MOCK_MODEL`],
    /// listed, and one entry that is not listed.
    fn models(&self, r: &Seen) -> Vec<u8> {
        if !self.bearer_accepted(r) {
            return json_reply(
                401,
                &json!({"error": {"message": "The access token is not valid",
                    "code": "invalid_token"}}),
            );
        }
        json_reply(
            200,
            &json!({"models": [
                {"slug": MOCK_MODEL, "display_name": "Mock", "visibility": "list"},
                {"slug": "mock-unlisted", "display_name": "Unlisted", "visibility": "hide"},
            ]}),
        )
    }

    /// `GET /auth`: OpenRouter's authorization page (OpenRouter's PKCE
    /// page): `callback_url` (a loopback `http://` address here),
    /// `code_challenge` and `code_challenge_method=S256`; the browser is
    /// sent back with `code` and the `state` it brought.
    fn openrouter_authorize(&self, r: &Seen) -> Vec<u8> {
        let refuse =
            |why: &str| http1::response(400, &[("Content-Type", "text/plain")], why.as_bytes());
        let p = |name| r.param(name).unwrap_or_default();
        let callback = p("callback_url");
        if !Url::parse(callback).is_ok_and(|u| !u.secure && on_this_computer(&u)) {
            return refuse("callback_url must be a loopback http:// address");
        }
        if p("code_challenge_method") != "S256" || p("code_challenge").is_empty() {
            return refuse("Invalid code_challenge_method");
        }
        let code = format!("mock-or-code-{}", random::token(18).unwrap_or_default());
        lock(&self.grants).insert(
            code.clone(),
            Grant {
                challenge: p("code_challenge").to_owned(),
                redirect_uri: callback.to_owned(),
                client_id: String::new(),
                nonce: None,
                resource: None,
                scope: String::new(),
                used: false,
            },
        );
        let mut back = vec![("code", code.as_str())];
        if let Some(state) = r.param("state") {
            back.push(("state", state));
        }
        let joiner = if callback.contains('?') { '&' } else { '?' };
        let location = format!("{callback}{joiner}{}", http::form_urlencode(&back));
        http1::response(302, &[("Location", &location)], b"")
    }

    /// `POST /api/v1/auth/keys`: OpenRouter's exchange of a code for a key
    /// (a JSON body of `code`, `code_verifier` and `code_challenge_method`;
    /// it "returns `{ key }`"). The page's errors: "400 Invalid
    /// code_challenge_method", "403 Invalid code or code_verifier" (also
    /// with [`MockFail::InvalidGrantExchange`]).
    fn openrouter_keys(&self, r: &Seen) -> Vec<u8> {
        let refuse = |status: u16, why: &str| {
            json_reply(status, &json!({"error": {"code": status, "message": why}}))
        };
        let p = |name| r.param(name).unwrap_or_default();
        if p("code_challenge_method") != "S256" {
            return refuse(400, "Invalid code_challenge_method");
        }
        if self.fails(MockFail::InvalidGrantExchange) {
            return refuse(403, "Invalid code or code_verifier");
        }
        let mut grants = lock(&self.grants);
        let Some(grant) = grants.get_mut(p("code")).filter(|g| !g.used) else {
            return refuse(403, "Invalid code or code_verifier");
        };
        grant.used = true;
        if b64url_encode(&sha256(p("code_verifier").as_bytes())) != grant.challenge {
            return refuse(403, "Invalid code or code_verifier");
        }
        drop(grants);
        let key = format!("mock-or-key-{}", random::token(24).unwrap_or_default());
        // The key works for the mock's chat, as OpenRouter's works for its
        // API.
        lock(&self.access).push(key.clone());
        json_reply(200, &json!({"key": key}))
    }

    /// `POST /revoke` (RFC 7009 §2): the refresh token is refused from now
    /// on; an empty 200, also for a token it does not know (§2.2).
    fn revoke(&self, r: &Seen) -> Vec<u8> {
        if self.fails(MockFail::RevokeFails) {
            return error_reply(503, "temporarily_unavailable", "The mock fails on purpose");
        }
        if r.param("client_secret").is_some() {
            return error_reply(401, "invalid_client", "A native app sends no client secret");
        }
        if let Some(grant) = lock(&self.refreshes).get_mut(r.param("token").unwrap_or_default()) {
            grant.used = true;
        }
        http1::response(200, &[("Cache-Control", "no-store")], b"")
    }

    /// The chat: one short answer in the shape of the format asked for,
    /// when the request carries an access token it accepts.
    fn chat(&self, r: &Seen) -> Vec<u8> {
        if !self.bearer_accepted(r) {
            return json_reply(
                401,
                &json!({"error": {"message": "The access token is not valid",
                    "type": "invalid_request_error", "code": "invalid_token"}}),
            );
        }
        let text = json!(MOCK_ANSWER);
        let body = if r.path == "/v1/responses" {
            format!(
                "data: {}\n\n",
                json!({"type": "response.completed", "response": {"status": "completed",
                    "output": [{"type": "message", "content": [{"type": "output_text",
                    "text": text}]}], "usage": {"input_tokens": 1, "output_tokens": 1}}})
            )
        } else {
            format!(
                "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                json!({"choices": [{"index": 0, "delta": {"role": "assistant",
                    "content": text}, "finish_reason": null}]}),
                json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]})
            )
        };
        http1::response(
            200,
            &[
                ("Content-Type", "text/event-stream"),
                ("Cache-Control", "no-store"),
            ],
            body.as_bytes(),
        )
    }

    /// The published settings.
    fn settings(&self) -> Value {
        let issuer = if self.fails(MockFail::IssuerMismatch) {
            format!("{}/someone-else", self.issuer())
        } else {
            self.issuer()
        };
        let mut doc = json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{}/authorize", self.base),
            "token_endpoint": format!("{}/token", self.base),
            "device_authorization_endpoint": format!("{}/device", self.base),
            "revocation_endpoint": format!("{}/revoke", self.base),
            "jwks_uri": self.jwks_uri(),
            "id_token_signing_alg_values_supported": [
                if self.config.sign_id_token { "RS256" } else { "none" }
            ],
            "response_types_supported": ["code"],
            "grant_types_supported": [
                "authorization_code",
                "refresh_token",
                DEVICE_GRANT
            ],
            "token_endpoint_auth_methods_supported": ["none"],
            "authorization_response_iss_parameter_supported": self.config.iss_param,
        });
        if self.config.list_pkce_methods {
            let methods = if self.fails(MockFail::NoS256) {
                json!(["plain"])
            } else {
                json!(["S256"])
            };
            doc["code_challenge_methods_supported"] = methods;
        }
        doc
    }

    /// `GET /jwks.json`: the key set (RFC 7517 §5), with the public part
    /// of the signing key as the JWK that RFC 7515 Appendix A.2 prints,
    /// marked as an RS256 signing key and named.
    fn keys(&self) -> Value {
        // The request being answered is already among the ones seen.
        let asked = lock(&self.seen)
            .iter()
            .filter(|seen| seen.method == "GET" && seen.path == "/jwks.json")
            .count();
        let kid = if self.fails(MockFail::StaleKeys) && asked <= 1 {
            format!("{}-old", self.config.key_id)
        } else {
            self.config.key_id.clone()
        };
        json!({
            "keys": [{
                "kty": "RSA",
                "use": "sig",
                "alg": "RS256",
                "kid": kid,
                "n": rsa::RFC7515_A2_N,
                "e": rsa::RFC7515_A2_E,
            }]
        })
    }

    /// `GET /authorize`: check the request, hand out a code, send the
    /// browser back.
    fn authorize(&self, r: &Seen) -> Vec<u8> {
        let refuse =
            |why: &str| http1::response(400, &[("Content-Type", "text/plain")], why.as_bytes());
        let p = |name| r.param(name).unwrap_or_default();
        if p("response_type") != "code" {
            return refuse("response_type must be code");
        }
        if !self.knows_client(p("client_id")) {
            return refuse("unknown client_id");
        }
        let redirect_uri = p("redirect_uri");
        if !Url::parse(redirect_uri).is_ok_and(|u| !u.secure && on_this_computer(&u)) {
            return refuse("redirect_uri must be a loopback http:// address");
        }
        if p("code_challenge_method") != "S256" || p("code_challenge").is_empty() {
            return refuse("PKCE with S256 is required");
        }
        if p("state").is_empty() {
            return refuse("state is required");
        }
        if let Some(MockFail::SlowCallback(wait)) = self.config.fail {
            let started = Instant::now();
            while started.elapsed() < wait && !self.stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        let code = format!("mock-code-{}", random::token(18).unwrap_or_default());
        lock(&self.grants).insert(
            code.clone(),
            Grant {
                challenge: p("code_challenge").to_owned(),
                redirect_uri: redirect_uri.to_owned(),
                client_id: p("client_id").to_owned(),
                nonce: r.param("nonce").map(str::to_owned),
                resource: r.param("resource").map(str::to_owned),
                scope: p("scope").to_owned(),
                used: false,
            },
        );
        let state = if self.fails(MockFail::WrongState) {
            "not-the-state-of-this-sign-in"
        } else {
            p("state")
        };
        let issuer = self.issuer();
        let mut back: Vec<(&str, &str)> = if self.fails(MockFail::DenyConsent) {
            vec![
                ("error", "access_denied"),
                ("error_description", "The user declined"),
                ("state", state),
            ]
        } else {
            vec![("code", &code), ("state", state)]
        };
        // A code comes with the issued client id; a refusal without one.
        if self.fails(MockFail::OtherClientId) {
            back.push(("client_id", OTHER_CLIENT_ID));
        } else if let Some(issued) = &self.config.issued_client_id
            && !self.fails(MockFail::DropClientId)
            && !self.fails(MockFail::DenyConsent)
        {
            back.push(("client_id", issued));
        }
        if self.fails(MockFail::WrongIss) {
            back.push(("iss", "https://evil.example.invalid"));
        } else if self.config.iss_param && !self.fails(MockFail::DropIss) {
            back.push(("iss", &issuer));
        }
        let joiner = if redirect_uri.contains('?') { '&' } else { '?' };
        let location = format!("{redirect_uri}{joiner}{}", http::form_urlencode(&back));
        http1::response(302, &[("Location", &location)], b"")
    }

    /// `POST /device`: hand out a device code and a user code (RFC 8628
    /// §3.1-3.2).
    fn device(&self, r: &Seen) -> Vec<u8> {
        if r.param("client_secret").is_some() {
            return error_reply(401, "invalid_client", "A native app sends no client secret");
        }
        let client_id = r.param("client_id").unwrap_or_default();
        if !self.knows_client(client_id) {
            return error_reply(401, "invalid_client", "Unknown client_id");
        }
        let device_code = format!("mock-dc-{}", random::token(24).unwrap_or_default());
        lock(&self.devices).insert(
            device_code.clone(),
            DeviceGrant {
                client_id: client_id.to_owned(),
                scope: r.param("scope").unwrap_or_default().to_owned(),
                polls: 0,
                done: false,
            },
        );
        let page = format!("{}/device-page", self.base);
        let mut answer = json!({
            "device_code": device_code,
            "user_code": MOCK_USER_CODE,
            "verification_uri": page,
            "expires_in": self.config.device_expires_in,
            "interval": 0,
            "message": format!("To sign in, open {page} and enter the code {MOCK_USER_CODE}."),
        });
        if self.config.device_complete {
            answer["verification_uri_complete"] =
                json!(format!("{page}?user_code={MOCK_USER_CODE}"));
        }
        json_reply(200, &answer)
    }

    /// `POST /token`.
    fn token(&self, r: &Seen) -> Vec<u8> {
        if self.fails(MockFail::Server500) {
            return error_reply(500, "server_error", "The mock server fails on purpose");
        }
        if r.param("client_secret").is_some() {
            return error_reply(401, "invalid_client", "A native app sends no client secret");
        }
        match r.param("grant_type") {
            Some("authorization_code") => self.exchange_code(r),
            Some(DEVICE_GRANT) => self.poll_device(r),
            Some("refresh_token") => self.renew(r),
            _ => error_reply(
                400,
                "unsupported_grant_type",
                "Only authorization_code, refresh_token and the device code are served",
            ),
        }
    }

    /// The `refresh_token` grant on `/token` (RFC 6749 §6): new tokens for
    /// a refresh token it handed out and that was not used before, to the
    /// client it was handed to.
    fn renew(&self, r: &Seen) -> Vec<u8> {
        if self.fails(MockFail::InvalidGrantRefresh) {
            return error_reply(400, "invalid_grant", "The refresh token is no longer valid");
        }
        let p = |name| r.param(name).unwrap_or_default();
        let mut refreshes = lock(&self.refreshes);
        let Some(grant) = refreshes.get_mut(p("refresh_token")) else {
            return error_reply(400, "invalid_grant", "Unknown refresh token");
        };
        if grant.used {
            return error_reply(
                400,
                "invalid_grant",
                "The refresh token was used before (refresh_token_reused)",
            );
        }
        if p("client_id") != grant.client_id {
            return error_reply(
                400,
                "invalid_grant",
                "The refresh token was issued to another client",
            );
        }
        let rotate = self.config.rotate_refresh;
        if rotate {
            grant.used = true;
        }
        let (client_id, scope) = (grant.client_id.clone(), grant.scope.clone());
        drop(refreshes);
        let mut answer = self.issue(&client_id, &scope, None);
        if !rotate && let Some(o) = answer.as_object_mut() {
            o.remove("refresh_token");
        }
        // A renewal sends no identity token here.
        if let Some(o) = answer.as_object_mut() {
            o.remove("id_token");
        }
        json_reply(200, &answer)
    }

    /// The device-code grant on `/token` (RFC 8628 §3.4-3.5): pending,
    /// slowing down or failing as configured, then the tokens once.
    fn poll_device(&self, r: &Seen) -> Vec<u8> {
        let p = |name| r.param(name).unwrap_or_default();
        let mut devices = lock(&self.devices);
        let Some(grant) = devices.get_mut(p("device_code")) else {
            return error_reply(400, "invalid_grant", "Unknown device code");
        };
        if grant.done {
            return error_reply(400, "invalid_grant", "The device code was used before");
        }
        if p("client_id") != grant.client_id {
            return error_reply(
                400,
                "invalid_grant",
                "The device code was issued to another client",
            );
        }
        let number = grant.polls;
        grant.polls = grant.polls.saturating_add(1);
        for (fail, code, description) in [
            (MockFail::DeviceExpired, "expired_token", "The code ran out"),
            (MockFail::DeviceDenied, "access_denied", "The user declined"),
            (
                MockFail::DeviceDeclined,
                "authorization_declined",
                "The user declined",
            ),
            (
                MockFail::DeviceBadCode,
                "bad_verification_code",
                "The code is not known",
            ),
        ] {
            if self.fails(fail) {
                return error_reply(400, code, description);
            }
        }
        if self.config.device_slow_down_on.contains(&number) {
            return error_reply(400, "slow_down", "Poll less often");
        }
        if number < self.config.device_pending {
            return error_reply(400, "authorization_pending", "The user has not finished");
        }
        grant.done = true;
        let (client_id, scope) = (grant.client_id.clone(), grant.scope.clone());
        drop(devices);
        json_reply(200, &self.issue(&client_id, &scope, None))
    }

    /// The `authorization_code` grant on `/token`.
    fn exchange_code(&self, r: &Seen) -> Vec<u8> {
        let error = error_reply;
        if self.fails(MockFail::InvalidGrantExchange) {
            return error(400, "invalid_grant", "The code is no longer valid");
        }
        let p = |name| r.param(name).unwrap_or_default();
        let mut grants = lock(&self.grants);
        let Some(grant) = grants.get_mut(p("code")) else {
            return error(400, "invalid_grant", "Unknown code");
        };
        if grant.used {
            return error(400, "invalid_grant", "The code was used before");
        }
        grant.used = true;
        if p("redirect_uri") != grant.redirect_uri {
            return error(400, "invalid_grant", "redirect_uri does not match");
        }
        // The client the code was asked for, or the client id issued with
        // it.
        let client_id = p("client_id");
        if client_id != grant.client_id
            && self.config.issued_client_id.as_deref() != Some(client_id)
        {
            return error(
                400,
                "invalid_grant",
                "The code was issued to another client",
            );
        }
        if b64url_encode(&sha256(p("code_verifier").as_bytes())) != grant.challenge {
            return error(400, "invalid_grant", "code_verifier does not match");
        }
        if r.param("resource") != grant.resource.as_deref() {
            // RFC 8707 §2: "invalid_target  The requested resource is
            // invalid, missing, unknown, or malformed."
            return error(400, "invalid_target", "resource does not match");
        }
        json_reply(
            200,
            &self.issue(client_id, &grant.scope, grant.nonce.as_deref()),
        )
    }

    /// A token answer for `client_id`: random access and refresh tokens,
    /// and an identity token when `scope` holds `openid` (with `nonce`
    /// when one was sent), signed unless the configuration says not.
    fn issue(&self, client_id: &str, scope: &str, nonce: Option<&str>) -> Value {
        let now = unix_now();
        let access = format!("mock-at-{}", random::token(24).unwrap_or_default());
        let refresh = format!("mock-rt-{}", random::token(24).unwrap_or_default());
        lock(&self.access).push(access.clone());
        lock(&self.refreshes).insert(
            refresh.clone(),
            RefreshGrant {
                client_id: client_id.to_owned(),
                scope: scope.to_owned(),
                used: false,
            },
        );
        let mut answer = json!({
            "access_token": access,
            "token_type": "Bearer",
            "expires_in": self.config.access_ttl,
            "refresh_token": refresh,
        });
        if scope.split(' ').any(|s| s == "openid") {
            let mut claims = json!({
                "iss": self.issuer(),
                "sub": "mock-user-1",
                "aud": client_id,
                "iat": now,
                "exp": now + self.config.access_ttl,
                "email": self.config.account,
            });
            if let Some(nonce) = nonce {
                claims["nonce"] = json!(nonce);
            }
            let id_token = if !self.config.sign_id_token {
                unsigned_jwt(&claims)
            } else if self.fails(MockFail::BadSignature) {
                // Signed for the account, then changed to name another.
                let signed = signed_jwt(&claims, &self.config.key_id);
                let signature = signed.rsplit('.').next().unwrap_or_default();
                claims["email"] = json!(MOCK_INTRUDER);
                let changed = unsigned_jwt_parts(&rs256_header(&self.config.key_id), &claims);
                format!("{changed}.{signature}")
            } else {
                signed_jwt(&claims, &self.config.key_id)
            };
            answer["id_token"] = json!(id_token);
        }
        if self.fails(MockFail::NoPlanScope) {
            let granted: Vec<&str> = scope
                .split(' ')
                .filter(|s| !s.is_empty() && *s != super::profiles::CHATGPT_PLAN_SCOPE)
                .collect();
            answer["scope"] = json!(granted.join(" "));
        } else if self.config.scope_in_response {
            answer["scope"] = json!(scope);
        }
        answer
    }
}

/// The text members of a JSON object body, as names and values.
fn json_text_members(body: &[u8]) -> Vec<(String, String)> {
    let json: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    json.as_object()
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}

/// An error answer of a token or device endpoint (RFC 6749 §5.2).
fn error_reply(status: u16, code: &str, description: &str) -> Vec<u8> {
    json_reply(
        status,
        &json!({"error": code, "error_description": description}),
    )
}

/// The first two parts of a JWT, joined by a period: the header and the
/// claims, each as base64url text. It is what a signature is made over
/// (the JWS Signing Input of RFC 7515).
fn unsigned_jwt_parts(header: &Value, claims: &Value) -> String {
    format!(
        "{}.{}",
        b64url_encode(header.to_string().as_bytes()),
        b64url_encode(claims.to_string().as_bytes())
    )
}

/// An unsigned JWT (`alg` none, an empty signature) with these claims.
fn unsigned_jwt(claims: &Value) -> String {
    let header = json!({"alg": "none", "typ": "JWT"});
    format!("{}.", unsigned_jwt_parts(&header, claims))
}

/// The header of a JWT signed with RS256 by the key named `kid`.
fn rs256_header(kid: &str) -> Value {
    json!({"alg": "RS256", "typ": "JWT", "kid": kid})
}

/// A JWT with these claims, signed with RS256 by the published key of RFC
/// 7515 Appendix A.2 under the name `kid`.
fn signed_jwt(claims: &Value, kid: &str) -> String {
    let input = unsigned_jwt_parts(&rs256_header(kid), claims);
    // The key's parts are constants of this crate and decode; were they
    // ever not to, the token would carry an empty signature and be refused.
    let signature = b64url_decode(rsa::RFC7515_A2_N)
        .zip(b64url_decode(rsa::RFC7515_A2_D))
        .and_then(|(n, d)| rsa::sign_sha256(&n, &d, input.as_bytes()))
        .unwrap_or_default();
    format!("{input}.{}", b64url_encode(&signature))
}

/// A JSON answer that must not be cached.
fn json_reply(status: u16, body: &Value) -> Vec<u8> {
    http1::response(
        status,
        &[
            ("Content-Type", "application/json"),
            ("Cache-Control", "no-store"),
        ],
        body.to_string().as_bytes(),
    )
}

/// Connect to the host of `url` on this computer: the one place this file
/// opens a connection. It is reached from [`PlainHttp::send`] (the guarded
/// site, which has the request's purpose) and from [`MockBrowser`]'s
/// visits (a browser's own connections, which the network guard does not
/// check one by one: the real browser is guarded where it is started,
/// [`SystemBrowser::open`](super::browser::SystemBrowser)).
fn connect(url: &Url) -> Result<TcpStream, HttpError> {
    let addrs = (url.host.as_str(), url.port)
        .to_socket_addrs()
        .map_err(|e| HttpError::Io(format!("cannot find {} ({e})", url.host)))?;
    let mut last = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, Duration::from_secs(5)) {
            Ok(s) => return Ok(s),
            Err(e) => last = Some(e),
        }
    }
    Err(HttpError::Io(match last {
        Some(e) => format!("cannot reach {}:{} ({e})", url.host, url.port),
        None => format!("cannot find {}", url.host),
    }))
}

/// How long an answer may stay silent before [`PlainHttp`] gives up.
const SILENCE: Duration = Duration::from_secs(30);

/// One request over plain HTTP/1.1 on this computer, the answer's body
/// streamed to `sink`.
fn exchange(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
    sink: &mut dyn FnMut(&[u8]) -> bool,
    cancel: &AtomicBool,
) -> Result<HttpHead, HttpError> {
    let u = Url::parse(url)?;
    if u.secure {
        return Err(HttpError::Unsupported(
            "the plain transport speaks http:// only".to_owned(),
        ));
    }
    if !on_this_computer(&u) {
        return Err(HttpError::Unsupported(
            "the plain transport talks to this computer only".to_owned(),
        ));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(HttpError::Cancelled);
    }
    let mut stream = connect(&u)?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let host = if u.host.contains(':') {
        format!("[{}]:{}", u.host, u.port)
    } else {
        format!("{}:{}", u.host, u.port)
    };
    let mut head = format!("{method} {} HTTP/1.1\r\nHost: {host}\r\n", u.path);
    for (k, v) in headers {
        if ["host", "content-length", "connection"]
            .iter()
            .any(|own| k.eq_ignore_ascii_case(own))
        {
            continue;
        }
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    ));
    let io = |e: std::io::Error| HttpError::Io(format!("cannot send to {} ({e})", u.host));
    stream.write_all(head.as_bytes()).map_err(io)?;
    stream.write_all(body).map_err(io)?;
    stream.flush().map_err(io)?;

    let stopped = || cancel.load(Ordering::Relaxed);
    let (answer, rest) =
        http1::read_head(&mut stream, 64 * 1024, SILENCE, &stopped).map_err(|e| {
            if http1::is_stopped(&e) {
                HttpError::Cancelled
            } else {
                HttpError::Io(format!("no answer from {} ({e})", u.host))
            }
        })?;
    let status = answer
        .status()
        .ok_or_else(|| HttpError::Io(format!("the answer from {} has no status line", u.host)))?;
    if answer
        .header("Transfer-Encoding")
        .is_some_and(|t| t.to_ascii_lowercase().contains("chunked"))
    {
        return Err(HttpError::Unsupported(
            "the plain transport reads no chunked answers".to_owned(),
        ));
    }
    let length = answer
        .content_length()
        .map_err(|e| HttpError::Io(format!("the answer from {}: {e}", u.host)))?;
    let mut got = 0usize;
    let mut deliver = |bytes: &[u8], got: &mut usize| -> Result<bool, HttpError> {
        let take = match length {
            Some(n) => bytes.len().min(n.saturating_sub(*got)),
            None => bytes.len(),
        };
        *got += take;
        if take > 0 && !sink(&bytes[..take]) {
            return Err(HttpError::Cancelled);
        }
        Ok(length.is_some_and(|n| *got >= n))
    };
    let mut done = length == Some(0) || deliver(&rest, &mut got)?;
    let mut chunk = [0u8; 16 * 1024];
    let mut quiet_since = Instant::now();
    while !done {
        if stopped() {
            return Err(HttpError::Cancelled);
        }
        match stream.read(&mut chunk) {
            Ok(0) => {
                if length.is_some() {
                    return Err(HttpError::Io(format!(
                        "the answer from {} stopped early",
                        u.host
                    )));
                }
                done = true;
            }
            Ok(n) => {
                quiet_since = Instant::now();
                done = deliver(&chunk[..n], &mut got)?;
            }
            Err(e) if http1::is_retry(e.kind()) => {
                if quiet_since.elapsed() > SILENCE {
                    return Err(HttpError::Io(format!(
                        "the answer from {} went silent",
                        u.host
                    )));
                }
            }
            Err(e) => {
                return Err(HttpError::Io(format!(
                    "reading from {} failed ({e})",
                    u.host
                )));
            }
        }
    }
    Ok(HttpHead {
        status,
        headers: answer.into_headers(),
    })
}

/// A transport for `http://` addresses on this computer: plain HTTP/1.1,
/// one connection per request, the body read by `Content-Length` or to the
/// end of the connection. Refuses `https://` and other computers.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlainHttp;

impl Transport for PlainHttp {
    /// The network guard is asked about the purpose `req` carries before
    /// the connection, as the real transports do.
    fn send(
        &self,
        req: &crate::http::HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        let url = Url::parse(&req.url)?;
        netguard::check(req.purpose, crate::http::reach(&url))?;
        exchange(&req.method, &req.url, &req.headers, &req.body, sink, cancel)
    }
}

/// One page the browser stand-in asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visit {
    /// The address asked for.
    pub url: String,
    /// The answer's status (0 when there was none).
    pub status: u16,
    /// The answer's body as text, or the error when there was no answer.
    pub body: String,
}

/// What the browser stand-in's threads share.
#[derive(Debug, Default)]
struct Visits {
    pages: Mutex<Vec<Visit>>,
    running: Mutex<Vec<JoinHandle<()>>>,
}

/// A stand-in for the browser: it asks for the sign-in page, follows the
/// redirects (to the loopback address in the end) and records each page.
/// Each `open` runs on a thread of its own and returns at once, as a real
/// browser does, so the sign-in can listen meanwhile.
#[derive(Debug, Clone, Default)]
pub struct MockBrowser {
    first: Vec<String>,
    refuse: bool,
    shared: Arc<Visits>,
}

/// The most redirects followed for one page.
const MOST_REDIRECTS: usize = 5;

impl MockBrowser {
    /// A browser that follows every redirect.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Before it follows a redirect, it also asks the redirect's host for
    /// `path` (a browser asks for `/favicon.ico`).
    #[must_use]
    pub fn fetching_first(mut self, path: &str) -> Self {
        self.first.push(path.to_owned());
        self
    }

    /// A browser that cannot be opened: `open` fails.
    #[must_use]
    pub fn refusing() -> Self {
        Self {
            refuse: true,
            ..Self::default()
        }
    }

    /// Every page asked for so far, in order.
    #[must_use]
    pub fn visits(&self) -> Vec<Visit> {
        lock(&self.shared.pages).clone()
    }

    /// Wait until every `open` so far has finished its pages.
    pub fn wait_idle(&self) {
        let running: Vec<JoinHandle<()>> = lock(&self.shared.running).drain(..).collect();
        for t in running {
            let _ = t.join();
        }
    }
}

/// Ask for one page; give its status, its `Location` and the visit.
fn visit(url: &str) -> (u16, Option<String>, Visit) {
    let mut body = Vec::new();
    let result = exchange(
        "GET",
        url,
        &[],
        &[],
        &mut |chunk| {
            body.extend_from_slice(chunk);
            true
        },
        &AtomicBool::new(false),
    );
    match result {
        Ok(head) => {
            let location = head
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("Location"))
                .map(|(_, v)| v.clone());
            let v = Visit {
                url: url.to_owned(),
                status: head.status,
                body: String::from_utf8_lossy(&body).into_owned(),
            };
            (head.status, location, v)
        }
        Err(e) => (
            0,
            None,
            Visit {
                url: url.to_owned(),
                status: 0,
                body: e.to_string(),
            },
        ),
    }
}

/// `scheme://authority` of an address.
fn origin(url: &str) -> Option<&str> {
    let start = url.find("://")? + 3;
    let end = url[start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| start + i);
    Some(&url[..end])
}

impl Opener for MockBrowser {
    fn open(&self, url: &str) -> Result<(), String> {
        if self.refuse {
            return Err("the stand-in browser does not open".to_owned());
        }
        check_url(url)?;
        let first = self.first.clone();
        let shared = Arc::clone(&self.shared);
        let start = url.to_owned();
        let spawned = std::thread::Builder::new()
            .name("mock-browser".to_owned())
            .spawn(move || {
                let mut next = start;
                for _ in 0..=MOST_REDIRECTS {
                    let (status, location, page) = visit(&next);
                    lock(&shared.pages).push(page);
                    let Some(location) = location.filter(|_| (300..400).contains(&status)) else {
                        break;
                    };
                    if let Some(o) = origin(&location) {
                        for path in &first {
                            let (_, _, page) = visit(&format!("{o}{path}"));
                            lock(&shared.pages).push(page);
                        }
                    }
                    next = location;
                }
            });
        let t = spawned.map_err(|e| format!("the stand-in browser could not start ({e})"))?;
        lock(&self.shared.running).push(t);
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_refuses_https_and_other_computers() {
        let idle = AtomicBool::new(false);
        for (url, want) in [
            (
                "https://127.0.0.1:1/x",
                "the plain transport speaks http:// only",
            ),
            (
                "http://example.com/x",
                "the plain transport talks to this computer only",
            ),
            (
                "http://127.evil.example/x",
                "the plain transport talks to this computer only",
            ),
        ] {
            assert_eq!(
                exchange("GET", url, &[], &[], &mut |_| true, &idle),
                Err(HttpError::Unsupported(want.to_owned()))
            );
        }
        assert_eq!(
            exchange(
                "GET",
                "http://127.0.0.1:1/x",
                &[],
                &[],
                &mut |_| true,
                &AtomicBool::new(true)
            ),
            Err(HttpError::Cancelled)
        );
    }

    #[test]
    fn the_mock_serves_its_settings_and_counts_requests() {
        crate::assistant_on();
        let mock = MockAuth::start(MockConfig {
            issuer_path: "/realm".to_owned(),
            ..MockConfig::default()
        })
        .unwrap();
        let mut body = Vec::new();
        let head = PlainHttp
            .send(
                &super::super::request::get(&format!(
                    "{}/realm/.well-known/openid-configuration",
                    mock.base
                )),
                &mut |c| {
                    body.extend_from_slice(c);
                    true
                },
                &AtomicBool::new(false),
            )
            .unwrap();
        assert_eq!(head.status, 200);
        let doc: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(doc["issuer"], mock.issuer());
        assert_eq!(doc["code_challenge_methods_supported"], json!(["S256"]));
        let seen = mock.requests();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].path, "/realm/.well-known/openid-configuration");
        assert!(
            seen[0]
                .headers
                .iter()
                .any(|(k, v)| k == "Accept" && v == "application/json")
        );
        // Anything else is not found.
        let (status, _, _) = visit(&format!("{}/favicon.ico", mock.base));
        assert_eq!(status, 404);
    }

    #[test]
    fn origins_are_cut_from_addresses() {
        assert_eq!(
            origin("http://127.0.0.1:5/cb?x=1"),
            Some("http://127.0.0.1:5")
        );
        assert_eq!(
            origin("http://localhost:5?code=1"),
            Some("http://localhost:5")
        );
        assert_eq!(origin("http://[::1]:5"), Some("http://[::1]:5"));
        assert_eq!(origin("nothing"), None);
    }
}
