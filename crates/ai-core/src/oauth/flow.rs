//! The sign-in flows: the browser sign-in (the authorization code with PKCE
//! and a loopback redirect, [`sign_in_browser`]) and the sign-in with a
//! code typed on another device (the device authorization grant of RFC
//! 8628, [`sign_in_device`]).
//!
//! The browser sign-in:
//!
//! 1. The server's endpoints: as given, or read from its published settings
//!    ([`discovery`](super::discovery)).
//! 2. The listener on this computer, before the browser opens (OpenAI's
//!    guide: "Start the listener before opening the browser"), and a fresh
//!    PKCE pair, `state` and `nonce`.
//! 3. The browser, sent to the authorization endpoint with
//!    `response_type=code`, `client_id`, `redirect_uri`, `scope`, `state`,
//!    `code_challenge`, `code_challenge_method=S256` (RFC 7636 §4.3; §4.2:
//!    "If the client is capable of using "S256", it MUST use "S256""),
//!    `nonce` when `openid` is asked, and `resource` when set.
//! 4. The answer on the listener ([`Loopback::wait`]).
//! 5. The code exchanged at the token endpoint (RFC 6749 §4.1.3:
//!    `grant_type=authorization_code`, `code`, `redirect_uri`, `client_id`;
//!    RFC 7636 §4.5: `code_verifier`), never with a client secret (RFC 8252
//!    §8.5), and the redirect address byte for byte as sent in step 3.
//! 6. The identity token's claims checked (OpenID Connect Core §3.1.3.7,
//!    [`jwt::check_claims`]).
//!
//! The sign-in with a code (RFC 8628):
//!
//! 1. The device authorization endpoint: as given, or read from the
//!    server's published settings (`device_authorization_endpoint`, §4).
//! 2. A form `POST` there with `client_id` and `scope` (§3.1); the answer
//!    holds `device_code`, `user_code`, `verification_uri`, optionally
//!    `verification_uri_complete`, `expires_in` and optionally `interval`
//!    (§3.2). The code and the address are shown to the user
//!    ([`Step::Device`]; §3.3: the client "displays or otherwise
//!    communicates the "user_code" and the "verification_uri"").
//! 3. The token endpoint polled with `grant_type` set to
//!    [`DEVICE_GRANT`], `device_code` and `client_id` (§3.4), after a wait
//!    of `interval` seconds (5 when the answer names none, §3.2), in steps
//!    of 50 ms so that Stop is seen at once.
//! 4. The answers (§3.5): `authorization_pending` polls again; `slow_down`
//!    makes the wait 5 seconds longer "for this and all subsequent
//!    requests"; `access_denied` (and Microsoft Entra ID's
//!    `authorization_declined`) and `expired_token` stop; "If the client
//!    receives an error response with any other error code, it MUST stop
//!    polling". The code's lifetime (`expires_in`) ending stops it too.
//!
//! Renewing ([`refresh`], RFC 6749 §6) and ending a sign-in on the server
//! ([`revoke`], RFC 7009) are single requests; when they run, and keeping
//! the tokens, is [`cache`](super::cache)'s.

use super::browser::Opener;
use super::discovery::{self, Metadata};
use super::loopback::{Expect, Loopback, Pages};
use super::token::{self, TokenSet};
use super::{Endpoints, OAuth, OAuthError, Pkce, Profile, jwt, profiles, random, request};
use crate::http::{self, Transport};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// What a sign-in leaves behind for a provider: its tokens and what is
/// known about the account. Holds secrets: it is kept only in the
/// computer's credential store, never in a settings file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Record {
    /// The tokens; `None` after a sign-out or an ended sign-in.
    pub tokens: Option<TokenSet>,
    /// The client id the server issued (Sign in with ChatGPT), kept across
    /// sign-outs.
    pub client_id: Option<String>,
    /// A label for the account, from the identity token: its email,
    /// preferred user name or name.
    pub account: Option<String>,
    /// The account's subject (`sub`) from a checked identity token.
    pub subject: Option<String>,
    /// Sign in with ChatGPT: plan usage was granted.
    pub plan_usage: Option<bool>,
}

/// What a finished sign-in gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignedIn {
    /// Tokens, with what is known about the account.
    Tokens(Box<Record>),
    /// An API key: OpenRouter's sign-in ends with one, kept like a pasted
    /// key under the provider's id.
    Key(String),
}

/// How far a sign-in has come, for the window's card and the command
/// line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Reading the server's published settings.
    Discovering,
    /// The sign-in page was handed to the browser.
    BrowserOpened {
        /// The address with its secret parameters hidden, for a log.
        url_redacted: String,
        /// The whole address, to show with a Copy button (never to log).
        url: String,
        /// Why the browser did not open, if it did not: the address then
        /// has to be opened by hand, and the sign-in still waits.
        failed: Option<String>,
    },
    /// Waiting for the browser; whole seconds left.
    Waiting {
        /// Seconds left before the sign-in gives up.
        left_s: u64,
    },
    /// The code came back and is being exchanged for tokens.
    Exchanging,
    /// A sign-in with a code: what the user has to type, and where.
    Device {
        /// The code the user types on the sign-in page (`user_code`).
        user_code: String,
        /// The sign-in page (`verification_uri`).
        verification_uri: String,
        /// The sign-in page with the code already filled in
        /// (`verification_uri_complete`), when the server gives one.
        complete: Option<String>,
        /// The server's own sentence for the user (Microsoft Entra ID's
        /// `message`), when it gives one: one line, at most
        /// [`MESSAGE_MAX`] characters.
        message: Option<String>,
        /// Seconds until the code runs out (`expires_in`).
        expires_in: u64,
    },
    /// Waiting for the user to finish on the other device; whole seconds
    /// left before the code runs out.
    Polling {
        /// Seconds left before the code runs out.
        left_s: u64,
    },
}

/// What every flow is run with.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    /// Sends the requests to the sign-in server.
    pub transport: &'a dyn Transport,
    /// The time the flow starts (unix seconds). The flow adds the seconds
    /// it has run to it, so the arrival of the tokens and the identity
    /// token's checks use the same clock as the caller.
    pub now: u64,
    /// Set to stop the flow.
    pub cancel: &'a AtomicBool,
}

impl std::fmt::Debug for Ctx<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ctx")
            .field("now", &self.now)
            .field("cancel", &self.cancel)
            .finish_non_exhaustive()
    }
}

/// What a browser sign-in needs beyond [`Ctx`].
#[derive(Clone, Copy)]
pub struct BrowserOpts<'a> {
    /// Opens the sign-in page.
    pub opener: &'a dyn Opener,
    /// The pages the browser is shown when it comes back.
    pub pages: &'a Pages,
    /// How long to wait for the browser
    /// ([`DEFAULT_DEADLINE`](super::loopback::DEFAULT_DEADLINE): 5
    /// minutes); a longer wait than [`MOST_WAIT`] is cut to it.
    pub deadline: Duration,
}

impl std::fmt::Debug for BrowserOpts<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserOpts")
            .field("pages", self.pages)
            .field("deadline", &self.deadline)
            .finish_non_exhaustive()
    }
}

/// The endpoints a sign-in uses, wherever they came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// Where the browser is sent.
    pub authorize: String,
    /// Where the code is exchanged.
    pub token: String,
    /// The issuer answers and identity tokens have to name, when known.
    pub issuer: Option<String>,
    /// The server sends `iss` with its answer to the browser (RFC 9207).
    pub iss_param: bool,
}

/// The endpoints of `o`: as given, or read from the server's settings
/// (which also have to offer S256 when they list PKCE methods).
///
/// # Errors
/// The errors of [`discovery::discover`] and [`Metadata::check_s256`];
/// [`OAuthError::Discovery`] when a given authorization or token endpoint
/// is neither `https://` nor on this computer
/// ([`discovery::may_carry_secrets`]).
pub fn resolve(
    cx: &Ctx,
    o: &OAuth,
    on: &mut dyn FnMut(Step),
) -> Result<(Resolved, Option<Metadata>), OAuthError> {
    match &o.endpoints {
        Endpoints::Fixed {
            authorize,
            token,
            issuer,
            iss_param,
            ..
        } => {
            for (name, url) in [
                ("authorization endpoint", authorize),
                ("token endpoint", token),
            ] {
                if !discovery::may_carry_secrets(url) {
                    return Err(OAuthError::Discovery(format!(
                        "the {name} is not an https:// address"
                    )));
                }
            }
            Ok((
                Resolved {
                    authorize: authorize.clone(),
                    token: token.clone(),
                    issuer: issuer.clone(),
                    iss_param: *iss_param,
                },
                None,
            ))
        }
        Endpoints::Discover { issuer } => {
            on(Step::Discovering);
            let m = discovery::discover(cx.transport, issuer, cx.cancel)?;
            m.check_s256()?;
            Ok((
                Resolved {
                    authorize: m.authorization_endpoint.clone(),
                    token: m.token_endpoint.clone(),
                    issuer: Some(m.issuer.clone()),
                    iss_param: m.iss_param,
                },
                Some(m),
            ))
        }
    }
}

/// The address the browser is sent to: the authorization endpoint with the
/// parameters of a PKCE sign-in appended (after `&` when the endpoint has a
/// query already).
#[must_use]
pub fn authorize_url(
    authorize: &str,
    o: &OAuth,
    redirect_uri: &str,
    pkce: &Pkce,
    state: &str,
    nonce: Option<&str>,
) -> String {
    let scope = o.scopes.join(" ");
    let mut pairs: Vec<(&str, &str)> = vec![
        ("response_type", "code"),
        ("client_id", &o.client_id),
        ("redirect_uri", redirect_uri),
    ];
    if !scope.is_empty() {
        pairs.push(("scope", &scope));
    }
    pairs.push(("state", state));
    pairs.push(("code_challenge", &pkce.challenge));
    pairs.push(("code_challenge_method", Pkce::METHOD));
    if let Some(nonce) = nonce {
        pairs.push(("nonce", nonce));
    }
    if let Some(resource) = &o.resource {
        pairs.push(("resource", resource));
    }
    let joiner = if authorize.contains('?') { '&' } else { '?' };
    format!("{authorize}{joiner}{}", http::form_urlencode(&pairs))
}

/// `openid` is among the scopes: an OpenID Connect sign-in, with a nonce
/// and an identity token.
fn wants_openid(o: &OAuth) -> bool {
    o.scopes.iter().any(|s| s == "openid")
}

/// A random value, or the error that the computer gave none.
fn random_value() -> Result<String, OAuthError> {
    random::token(random::STATE_BYTES).map_err(OAuthError::Local)
}

/// RFC 6749 §7.1: "The client MUST NOT use an access token if it does not
/// understand the token type." Every profile puts the token in a bearer
/// header; an answer that names no type is taken as bearer.
fn check_token_type(t: &TokenSet) -> Result<(), OAuthError> {
    if t.token_type.is_empty() || t.token_type.eq_ignore_ascii_case("bearer") {
        Ok(())
    } else {
        Err(OAuthError::Server {
            status: 200,
            error: None,
            description: Some(format!(
                "the token is of type {}, and only bearer tokens can be used",
                super::one_line(&t.token_type, 40)
            )),
        })
    }
}

/// What the identity token tells about the account: a label (its email,
/// preferred user name or name) and its subject.
fn account_of(claims: &Value) -> (Option<String>, Option<String>) {
    let text = |name: &str| {
        claims
            .get(name)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let label = text("email")
        .or_else(|| text("preferred_username"))
        .or_else(|| text("name"));
    (label, text("sub"))
}

/// The longest a browser sign-in waits, whatever was asked (a day).
pub const MOST_WAIT: Duration = Duration::from_secs(24 * 3600);

/// The moment `wait` after `started`, never more than [`MOST_WAIT`]: a
/// huge wait (`Duration::MAX`, a mistyped timeout) cannot overflow the
/// clock.
fn deadline_after(started: Instant, wait: Duration) -> Instant {
    started
        .checked_add(wait.min(MOST_WAIT))
        .or_else(|| started.checked_add(super::loopback::DEFAULT_DEADLINE))
        .unwrap_or(started)
}

/// What is known from a provider's earlier sign-ins, for a browser sign-in
/// that needs it: Sign in with ChatGPT. Every other profile ignores it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Earlier<'a> {
    /// The record kept from the last sign-in: its issued client id (a later
    /// sign-in starts from it, without the name hint) and its last identity
    /// token (sent as `id_token_hint`; there is none after a sign-out).
    pub record: Option<&'a Record>,
    /// This computer's host id (`ext_agent_host_id`, see
    /// [`profiles::host_id`]), which Sign in with ChatGPT needs.
    pub host_id: Option<&'a str>,
}

/// Sign in in the browser: authorization code with PKCE, the answer on a
/// loopback address (see the top of this file). The same as
/// [`sign_in_browser_with`] with nothing known from earlier sign-ins, so
/// Sign in with ChatGPT, which needs the host id, is refused here.
///
/// # Errors
/// As [`sign_in_browser_with`].
pub fn sign_in_browser(
    cx: &Ctx,
    o: &OAuth,
    opts: &BrowserOpts,
    on: &mut dyn FnMut(Step),
) -> Result<SignedIn, OAuthError> {
    sign_in_browser_with(cx, o, opts, &Earlier::default(), on)
}

/// What a sign-in with ChatGPT sends beyond plain PKCE, and how its answer
/// is read (OpenAI's guide for open-source apps):
/// - a first sign-in starts from `client_id=dynamic_agent_client` with
///   `agent_name_hint` ("include it only on initial dynamic-registration
///   requests") and the host id; the answer has to carry the issued
///   `client_id` ("A successful new registration returns `code`, `state`,
///   and the issued `client_id`");
/// - a later one starts from the issued client id, with the same host id
///   and the last identity token as `id_token_hint` when one is kept; its
///   answer "may omit `client_id`", and "If the callback supplies a
///   different client ID, reject the result".
struct ChatGptAsk<'a> {
    host_id: &'a str,
    issued: Option<&'a str>,
    id_token_hint: Option<&'a str>,
}

impl<'a> ChatGptAsk<'a> {
    fn new(earlier: &Earlier<'a>) -> Result<Self, OAuthError> {
        let host_id = earlier
            .host_id
            .map(str::trim)
            .filter(|h| profiles::is_host_id(h))
            .ok_or_else(|| {
                OAuthError::Local(
                    "Sign in with ChatGPT needs this computer's host id (urn:uuid:..., kept in \
                     the credential store), and none was given"
                        .to_owned(),
                )
            })?;
        let issued = earlier
            .record
            .and_then(|r| r.client_id.as_deref())
            .map(str::trim)
            .filter(|c| !c.is_empty());
        let id_token_hint = earlier
            .record
            .and_then(|r| r.tokens.as_ref())
            .and_then(|t| t.id_token.as_deref())
            .filter(|_| issued.is_some());
        Ok(Self {
            host_id,
            issued,
            id_token_hint,
        })
    }

    /// The client id the browser is sent with.
    fn client_id<'b>(&'b self, o: &'b OAuth) -> &'b str {
        self.issued.unwrap_or(&o.client_id)
    }

    /// The parameters added to the authorization address.
    fn extras(&self) -> Vec<(&'a str, &'a str)> {
        let mut v = Vec::new();
        if self.issued.is_none() {
            v.push(("agent_name_hint", profiles::AGENT_NAME));
        }
        v.push(("ext_agent_host_id", self.host_id));
        if let Some(hint) = self.id_token_hint {
            v.push(("id_token_hint", hint));
        }
        v
    }

    /// The client id the code is exchanged with, from the browser's answer.
    fn after(&self, params: &[(String, String)]) -> Result<String, OAuthError> {
        let back = params
            .iter()
            .find(|(k, v)| k == "client_id" && !v.is_empty())
            .map(|(_, v)| v.as_str());
        let refused = |why: &str| OAuthError::Server {
            status: 0,
            error: None,
            description: Some(why.to_owned()),
        };
        match (self.issued, back) {
            (None, Some(issued)) => Ok(issued.to_owned()),
            (None, None) => Err(refused(
                "the registration is incomplete: the answer from the sign-in page carries no \
                 client id",
            )),
            (Some(saved), Some(back)) if back != saved => Err(refused(
                "the answer from the sign-in page names another client id than the one this \
                 computer registered, so it was refused",
            )),
            (Some(saved), _) => Ok(saved.to_owned()),
        }
    }
}

/// Sign in in the browser: authorization code with PKCE, the answer on a
/// loopback address (see the top of this file), with what is known from
/// earlier sign-ins (`earlier`, which only Sign in with ChatGPT reads).
///
/// The profiles' own rules (package M8-3a5):
/// - Sign in with ChatGPT: see `ChatGptAsk` above; the identity token's
///   RS256 signature is checked against the server's keys (OpenAI's guide:
///   "Verify its signature against OpenAI's published JWKS"), its audience
///   is the issued client id, and the record keeps that id and whether the
///   plan may be used ([`profiles::plan_usage`]);
/// - OpenRouter: its own authorization address and key exchange (see
///   `sign_in_openrouter`), ending with [`SignedIn::Key`];
/// - Microsoft Entra ID and any other server: plain PKCE; the identity
///   token's claims are checked, its signature is not (OpenID Connect Core
///   §3.1.3.7 step 6: "the TLS server validation MAY be used to validate the
///   issuer in place of checking the token signature").
///
/// `on` hears each [`Step`]; when the browser cannot be opened the step
/// carries the address and the sign-in keeps waiting, so the user can open
/// it by hand.
///
/// # Errors
/// Every [`OAuthError`] a step can give: the endpoints, the listener
/// ([`OAuthError::Local`]), the browser's answer (see [`Loopback::wait`]),
/// the exchange (see [`token::token_request`]), a token type other than
/// bearer, a refused identity token; for Sign in with ChatGPT also a
/// missing host id ([`OAuthError::Local`]) and an answer without the issued
/// client id, or with another one ([`OAuthError::Server`]).
pub fn sign_in_browser_with(
    cx: &Ctx,
    o: &OAuth,
    opts: &BrowserOpts,
    earlier: &Earlier,
    on: &mut dyn FnMut(Step),
) -> Result<SignedIn, OAuthError> {
    let started = Instant::now();
    if o.profile == Profile::OpenRouterKey {
        return sign_in_openrouter(cx, o, opts, started, on);
    }
    let chatgpt = if o.profile == Profile::ChatGpt {
        Some(ChatGptAsk::new(earlier)?)
    } else {
        None
    };
    let (ends, meta) = resolve(cx, o, on)?;
    let jwks = match &o.endpoints {
        Endpoints::Fixed { jwks, .. } => jwks.clone(),
        Endpoints::Discover { .. } => meta.and_then(|m| m.jwks_uri),
    };
    let listener = Loopback::bind(o.redirect.host, o.redirect.preferred_port, &o.redirect.path)?;
    let redirect_uri = listener.redirect_uri();
    let pkce = Pkce::new().map_err(OAuthError::Local)?;
    let state = random_value()?;
    let nonce = if wants_openid(o) {
        Some(random_value()?)
    } else {
        None
    };
    let asked = match &chatgpt {
        Some(c) => OAuth {
            client_id: c.client_id(o).to_owned(),
            ..o.clone()
        },
        None => o.clone(),
    };
    let mut url = authorize_url(
        &ends.authorize,
        &asked,
        &redirect_uri,
        &pkce,
        &state,
        nonce.as_deref(),
    );
    if let Some(c) = &chatgpt {
        url.push('&');
        url.push_str(&http::form_urlencode(&c.extras()));
    }
    let failed = opts.opener.open(&url).err();
    on(Step::BrowserOpened {
        url_redacted: http::redact_url(&url),
        url,
        failed,
    });
    let expect = Expect {
        state,
        issuer: ends.issuer.clone(),
        iss_required: ends.iss_param,
    };
    let params = listener.wait_with(
        &expect,
        opts.pages,
        deadline_after(started, opts.deadline),
        cx.cancel,
        &mut |left_s| on(Step::Waiting { left_s }),
    )?;
    drop(listener);
    let code = params
        .iter()
        .find(|(k, _)| k == "code")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let client_id = match &chatgpt {
        Some(c) => c.after(&params)?,
        None => o.client_id.clone(),
    };

    on(Step::Exchanging);
    let now = cx.now.saturating_add(started.elapsed().as_secs());
    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &redirect_uri),
        ("client_id", &client_id),
        ("code_verifier", &pkce.verifier),
    ];
    if let Some(resource) = &o.resource {
        form.push(("resource", resource));
    }
    let tokens = token::token_request(cx.transport, &ends.token, &form, now, cx.cancel)?;
    finish(
        cx,
        o,
        tokens,
        &Claims {
            issuer: ends.issuer.as_deref(),
            client_id: &client_id,
            nonce: nonce.as_deref(),
            jwks: jwks.as_deref(),
            now,
        },
    )
}

/// What an identity token is checked against.
struct Claims<'a> {
    /// The issuer it has to name, when known.
    issuer: Option<&'a str>,
    /// The audience it has to name: the client id the code was exchanged
    /// with.
    client_id: &'a str,
    /// The nonce sent with the sign-in, if one was.
    nonce: Option<&'a str>,
    /// Where the keys of its signature are published, when known (read
    /// only for Sign in with ChatGPT).
    jwks: Option<&'a str>,
    /// The time the tokens arrived (unix seconds).
    now: u64,
}

/// The tokens a flow got, checked and turned into a [`Record`]: a bearer
/// token, and, when `openid` was asked and an identity token came, its
/// claims checked ([`jwt::check_claims`]) and the account read from it.
///
/// Sign in with ChatGPT also needs the identity token, and its signature
/// checked against the server's keys first ([`jwt::verify_signature`]); its
/// record keeps the issued client id and whether the plan may be used.
fn finish(cx: &Ctx, o: &OAuth, tokens: TokenSet, want: &Claims) -> Result<SignedIn, OAuthError> {
    check_token_type(&tokens)?;
    let mut record = Record::default();
    if o.profile == Profile::ChatGpt {
        let id_token = tokens.id_token.as_deref().ok_or_else(|| {
            OAuthError::IdToken(
                "the sign-in gave none, and Sign in with ChatGPT's has to be checked".to_owned(),
            )
        })?;
        let jwks = want.jwks.ok_or_else(|| {
            OAuthError::IdToken(
                "no address of the server's signing keys is set, so its signature cannot be \
                 checked"
                    .to_owned(),
            )
        })?;
        jwt::verify_signature(cx.transport, jwks, id_token, cx.cancel)?;
        record.client_id = Some(want.client_id.to_owned());
        record.plan_usage = Some(profiles::plan_usage(&tokens, &o.scopes));
    }
    if wants_openid(o)
        && let Some(id_token) = &tokens.id_token
    {
        let claims =
            jwt::check_claims(id_token, want.issuer, want.client_id, want.nonce, want.now)?;
        (record.account, record.subject) = account_of(&claims);
    }
    record.tokens = Some(tokens);
    Ok(SignedIn::Tokens(Box::new(record)))
}

/// The error of OpenRouter's key exchange: OpenRouter's page lists "400
/// Invalid code_challenge_method", "403 Invalid code or code_verifier" and
/// "403 Authorization code expired". A 403 means the code cannot be used
/// any more ([`OAuthError::InvalidGrant`]: sign in again); anything else is
/// an [`OAuthError::Server`] with the provider's words, cut to one line.
// ASSUMPTION: the page shows the error texts, not the shape of the error
// body; the words are read wherever `providers::error_message` finds them
// (docs/decisions.md, package M8-3a5).
fn openrouter_error(status: u16, body: &[u8]) -> OAuthError {
    let words = super::one_line(
        &crate::providers::error_message(body),
        super::DESCRIPTION_MAX,
    );
    if status == 403 {
        OAuthError::InvalidGrant(words)
    } else {
        OAuthError::Server {
            status,
            error: None,
            description: (!words.is_empty()).then_some(words),
        }
    }
}

/// OpenRouter's sign-in, which ends with an API key (OpenRouter's PKCE
/// page): the browser sent to the authorization address with
/// `callback_url` (OpenRouter's name for the redirect address),
/// `code_challenge`, `code_challenge_method=S256` ("The `code_challenge`
/// and `code_challenge_method` parameters are required"), `state`
/// ("Returned unchanged as a `state` query parameter on the callback URL")
/// and `key_label`; then a JSON `POST` of `code`, `code_verifier` and
/// `code_challenge_method` to the key address, which "returns `{ key }`".
/// No client id, no scope, no identity token.
fn sign_in_openrouter(
    cx: &Ctx,
    o: &OAuth,
    opts: &BrowserOpts,
    started: Instant,
    on: &mut dyn FnMut(Step),
) -> Result<SignedIn, OAuthError> {
    let Endpoints::Fixed {
        authorize,
        token: keys,
        ..
    } = &o.endpoints
    else {
        return Err(OAuthError::Discovery(
            "OpenRouter's sign-in takes its two addresses as given, and none are given".to_owned(),
        ));
    };
    for (name, url) in [("authorization address", authorize), ("key address", keys)] {
        if !discovery::may_carry_secrets(url) {
            return Err(OAuthError::Discovery(format!(
                "the {name} is not an https:// address"
            )));
        }
    }
    let listener = Loopback::bind(o.redirect.host, o.redirect.preferred_port, &o.redirect.path)?;
    let callback = listener.redirect_uri();
    let pkce = Pkce::new().map_err(OAuthError::Local)?;
    let state = random_value()?;
    let pairs = [
        ("callback_url", callback.as_str()),
        ("code_challenge", pkce.challenge.as_str()),
        ("code_challenge_method", Pkce::METHOD),
        ("state", state.as_str()),
        ("key_label", profiles::OPENROUTER_KEY_LABEL),
    ];
    let joiner = if authorize.contains('?') { '&' } else { '?' };
    let url = format!("{authorize}{joiner}{}", http::form_urlencode(&pairs));
    let failed = opts.opener.open(&url).err();
    on(Step::BrowserOpened {
        url_redacted: http::redact_url(&url),
        url,
        failed,
    });
    // ASSUMPTION: OpenRouter's page says `state` is not returned "if the
    // user denies access", and does not show that answer; such an answer
    // is not this sign-in's, so the wait goes on until Cancel or the
    // deadline (docs/decisions.md, package M8-3a5).
    let expect = Expect {
        state,
        issuer: None,
        iss_required: false,
    };
    let params = listener.wait_with(
        &expect,
        opts.pages,
        deadline_after(started, opts.deadline),
        cx.cancel,
        &mut |left_s| on(Step::Waiting { left_s }),
    )?;
    drop(listener);
    let code = params
        .iter()
        .find(|(k, _)| k == "code")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();

    on(Step::Exchanging);
    let body = serde_json::json!({
        "code": code,
        "code_verifier": pkce.verifier,
        "code_challenge_method": Pkce::METHOD,
    });
    let (head, answer) = http::fetch(cx.transport, &request::json(keys, &body), cx.cancel)?;
    if !(200..300).contains(&head.status) {
        return Err(openrouter_error(head.status, &answer));
    }
    let json: Value = serde_json::from_slice(&answer).unwrap_or(Value::Null);
    let key = token::text(&json, "key")
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| OAuthError::Server {
            status: head.status,
            error: None,
            description: Some("the answer holds no key".to_owned()),
        })?;
    crate::secrets::Redactor::register(key);
    Ok(SignedIn::Key(key.to_owned()))
}

/// The grant type of a device-code poll (RFC 8628 §3.4: "Value MUST be set
/// to "urn:ietf:params:oauth:grant-type:device_code"").
pub const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// The wait between polls when the server names none (RFC 8628 §3.2: "If
/// no value is provided, clients MUST use 5 as the default").
pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(5);

/// What the wait grows by after each `slow_down` (RFC 8628 §3.5: "the
/// interval MUST be increased by 5 seconds for this and all subsequent
/// requests").
pub const SLOW_DOWN_STEP: Duration = Duration::from_secs(5);

/// The most characters of the server's own sentence kept for the user.
pub const MESSAGE_MAX: usize = 500;

/// How often a wait between polls looks at Stop and at the code's end.
const PAUSE_STEP: Duration = Duration::from_millis(50);

/// How a sign-in with a code waits between polls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceOpts {
    /// What the wait grows by after a `slow_down` answer:
    /// [`SLOW_DOWN_STEP`] (5 s, RFC 8628 §3.5). Only tests shorten it.
    pub slow_down_step: Duration,
    /// The shortest wait between polls, whatever the server says: none by
    /// default.
    pub min_interval: Duration,
}

impl Default for DeviceOpts {
    fn default() -> Self {
        Self {
            slow_down_step: SLOW_DOWN_STEP,
            min_interval: Duration::ZERO,
        }
    }
}

/// The first wait between polls: the server's `interval` in seconds, or
/// [`DEFAULT_INTERVAL`] (5 s) when it names none, and never less than
/// `opts.min_interval`.
#[must_use]
pub fn device_wait(interval: Option<u64>, opts: &DeviceOpts) -> Duration {
    interval
        .map_or(DEFAULT_INTERVAL, Duration::from_secs)
        .max(opts.min_interval)
}

/// What a device authorization endpoint answered (RFC 8628 §3.2).
#[derive(Clone, PartialEq, Eq)]
pub struct DeviceAuth {
    /// The code the polls carry; never shown.
    pub device_code: String,
    /// The code the user types.
    pub user_code: String,
    /// The page the user types it on.
    pub verification_uri: String,
    /// The page with the code filled in, when given.
    pub verification_uri_complete: Option<String>,
    /// The codes' lifetime in seconds.
    pub expires_in: u64,
    /// The wait between polls in seconds, when given.
    pub interval: Option<u64>,
    /// The server's own sentence for the user, when given: one line, at
    /// most [`MESSAGE_MAX`] characters.
    pub message: Option<String>,
}

impl std::fmt::Debug for DeviceAuth {
    /// As a derived `Debug`, but without the device code: it is what a
    /// poll trades for the tokens.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceAuth")
            .field("device_code", &"<hidden>")
            .field("user_code", &self.user_code)
            .field("verification_uri", &self.verification_uri)
            .field("verification_uri_complete", &self.verification_uri_complete)
            .field("expires_in", &self.expires_in)
            .field("interval", &self.interval)
            .field("message", &self.message)
            .finish()
    }
}

/// A server's sentence for the user, safe to show: control characters as
/// spaces, trimmed, at most [`MESSAGE_MAX`] characters; `None` when
/// nothing is left.
fn shown_text(text: &str) -> Option<String> {
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let kept: String = line.trim().chars().take(MESSAGE_MAX).collect();
    let kept = kept.trim_end().to_owned();
    (!kept.is_empty()).then_some(kept)
}

/// Read the answer of a device authorization endpoint.
///
/// # Errors
/// An error answer (RFC 8628 §3.2 refers to RFC 6749 §5.2) as
/// [`token::token_error`] reads it: so `invalid_client` and
/// `unauthorized_client` are [`OAuthError::InvalidClient`]. A 2xx answer
/// that lacks `device_code`, `user_code`, `verification_uri` or
/// `expires_in` (all "REQUIRED" in §3.2) is an [`OAuthError::Server`] that
/// names the missing member.
pub fn parse_device_response(status: u16, body: &[u8]) -> Result<DeviceAuth, OAuthError> {
    let json: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    if !(200..300).contains(&status) || json.get("error").is_some_and(|e| !e.is_null()) {
        return Err(token::token_error(status, body));
    }
    let missing = |name: &str| OAuthError::Server {
        status,
        error: None,
        description: Some(format!("the answer holds no {name}")),
    };
    let required = |name: &str| {
        token::text(&json, name)
            .map(str::to_owned)
            .ok_or_else(|| missing(name))
    };
    Ok(DeviceAuth {
        device_code: required("device_code")?,
        user_code: required("user_code")?,
        verification_uri: required("verification_uri")?,
        verification_uri_complete: token::text(&json, "verification_uri_complete")
            .map(str::to_owned),
        expires_in: token::seconds(&json, "expires_in").ok_or_else(|| missing("expires_in"))?,
        interval: token::seconds(&json, "interval"),
        message: token::text(&json, "message").and_then(shown_text),
    })
}

/// The endpoints a sign-in with a code uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceEnds {
    /// Where the codes are asked for.
    pub device: String,
    /// Where the polls go.
    pub token: String,
    /// The issuer identity tokens have to name, when known.
    pub issuer: Option<String>,
}

/// The endpoints of a sign-in with a code for `o`: as given, or read from
/// the server's settings. Unlike [`resolve`], the PKCE methods a server
/// lists do not matter here: a code sign-in sends no PKCE.
///
/// # Errors
/// The errors of [`discovery::discover`]; [`OAuthError::Discovery`] when
/// there is no device authorization endpoint, or a given device or token
/// endpoint is neither `https://` nor on this computer
/// ([`discovery::may_carry_secrets`]).
pub fn resolve_device(
    cx: &Ctx,
    o: &OAuth,
    on: &mut dyn FnMut(Step),
) -> Result<DeviceEnds, OAuthError> {
    match &o.endpoints {
        Endpoints::Fixed {
            token,
            device,
            issuer,
            ..
        } => {
            let Some(device) = device else {
                return Err(OAuthError::Discovery(
                    "no device code endpoint is given for a sign-in with a code".to_owned(),
                ));
            };
            for (name, url) in [("device code endpoint", device), ("token endpoint", token)] {
                if !discovery::may_carry_secrets(url) {
                    return Err(OAuthError::Discovery(format!(
                        "the {name} is not an https:// address"
                    )));
                }
            }
            Ok(DeviceEnds {
                device: device.clone(),
                token: token.clone(),
                issuer: issuer.clone(),
            })
        }
        Endpoints::Discover { issuer } => {
            on(Step::Discovering);
            // `from_json` has checked every endpoint it read.
            let m = discovery::discover(cx.transport, issuer, cx.cancel)?;
            let device = m.device_authorization_endpoint.ok_or_else(|| {
                OAuthError::Discovery(
                    "they name no device_authorization_endpoint, so this server offers no \
                     sign-in with a code"
                        .to_owned(),
                )
            })?;
            Ok(DeviceEnds {
                device,
                token: m.token_endpoint,
                issuer: Some(m.issuer),
            })
        }
    }
}

/// What to do after a poll that did not give the tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PollNext {
    /// Poll again after the same wait (`authorization_pending`).
    Again,
    /// Poll again after a wait longer by the slow-down step (`slow_down`).
    Slower,
    /// Stop with this error.
    Stop(OAuthError),
}

/// What a poll's error means (RFC 8628 §3.5; Microsoft Entra ID's
/// `authorization_declined`: "Stop polling and revert to an
/// unauthenticated state"):
///
/// - `authorization_pending`: [`PollNext::Again`];
/// - `slow_down`: [`PollNext::Slower`];
/// - `access_denied`, `authorization_declined`: stop with
///   [`OAuthError::Denied`];
/// - `expired_token`: stop with [`OAuthError::Expired`];
/// - any other code (Entra's `bad_verification_code` among them), and
///   every error that is not a code (no answer, Stop): stop with it as it
///   is.
#[must_use]
pub fn poll_next(e: OAuthError) -> PollNext {
    let OAuthError::Server {
        error: Some(code),
        description,
        ..
    } = &e
    else {
        return PollNext::Stop(e);
    };
    match code.as_str() {
        "authorization_pending" => PollNext::Again,
        "slow_down" => PollNext::Slower,
        "access_denied" | "authorization_declined" => {
            PollNext::Stop(OAuthError::Denied(description.clone().unwrap_or_default()))
        }
        "expired_token" => PollNext::Stop(OAuthError::Expired),
        _ => PollNext::Stop(e),
    }
}

/// Wait `wait`, looking at Stop and at the code's end (`expires`) every
/// [`PAUSE_STEP`], and telling `tick` the whole seconds left before the
/// code runs out.
///
/// # Errors
/// [`OAuthError::Cancelled`] when `cancel` is set, [`OAuthError::Expired`]
/// when `expires` comes first.
fn pause(
    wait: Duration,
    expires: Instant,
    cancel: &AtomicBool,
    tick: &mut dyn FnMut(u64),
) -> Result<(), OAuthError> {
    // A wait too long for the clock ends with the code.
    let until = Instant::now().checked_add(wait).unwrap_or(expires);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(OAuthError::Cancelled);
        }
        let now = Instant::now();
        if now >= expires {
            return Err(OAuthError::Expired);
        }
        tick(expires.duration_since(now).as_secs());
        if now >= until {
            return Ok(());
        }
        let left = until.min(expires).duration_since(now);
        std::thread::sleep(PAUSE_STEP.min(left));
    }
}

/// Sign in with a code typed on another device: the device authorization
/// grant (RFC 8628; see the top of this file).
///
/// `on` hears each [`Step`]: [`Step::Discovering`] when the settings are
/// read, [`Step::Device`] once with the code and the page to show, then
/// [`Step::Polling`] each time the whole seconds left change.
///
/// # Errors
/// - the endpoints (see [`resolve_device`]); an error answer of the device
///   authorization endpoint (see [`parse_device_response`]);
/// - [`OAuthError::Cancelled`] when `cx.cancel` is set (seen within 50 ms
///   while waiting between polls);
/// - [`OAuthError::Expired`] when the code runs out (its lifetime ends, or
///   the server answers `expired_token`);
/// - [`OAuthError::Denied`] for `access_denied` and
///   `authorization_declined`; any other error answer as it is (see
///   [`poll_next`]); no answer ([`OAuthError::Network`]);
/// - a token type other than bearer, a refused identity token;
/// - [`OAuthError::Local`] for Sign in with ChatGPT and OpenRouter, whose
///   documentation describes no sign-in with a code.
pub fn sign_in_device(
    cx: &Ctx,
    o: &OAuth,
    opts: &DeviceOpts,
    on: &mut dyn FnMut(Step),
) -> Result<SignedIn, OAuthError> {
    let started = Instant::now();
    if matches!(o.profile, Profile::ChatGpt | Profile::OpenRouterKey) {
        return Err(OAuthError::Local(
            "this provider offers no sign-in with a code".to_owned(),
        ));
    }
    let ends = resolve_device(cx, o, on)?;
    let scope = o.scopes.join(" ");
    let mut form: Vec<(&str, &str)> = vec![("client_id", &o.client_id)];
    if !scope.is_empty() {
        form.push(("scope", &scope));
    }
    let (head, body) = http::fetch(cx.transport, &request::form(&ends.device, &form), cx.cancel)?;
    let auth = parse_device_response(head.status, &body)?;
    on(Step::Device {
        user_code: auth.user_code.clone(),
        verification_uri: auth.verification_uri.clone(),
        complete: auth.verification_uri_complete.clone(),
        message: auth.message.clone(),
        expires_in: auth.expires_in,
    });

    let expires = deadline_after(started, Duration::from_secs(auth.expires_in));
    let mut wait = device_wait(auth.interval, opts);
    let mut last_left = None;
    let poll = [
        ("grant_type", DEVICE_GRANT),
        ("device_code", auth.device_code.as_str()),
        ("client_id", o.client_id.as_str()),
    ];
    let (tokens, now) = loop {
        pause(wait, expires, cx.cancel, &mut |left_s| {
            if last_left != Some(left_s) {
                last_left = Some(left_s);
                on(Step::Polling { left_s });
            }
        })?;
        let now = cx.now.saturating_add(started.elapsed().as_secs());
        match token::token_request(cx.transport, &ends.token, &poll, now, cx.cancel) {
            Ok(tokens) => break (tokens, now),
            Err(e) => match poll_next(e) {
                PollNext::Again => {}
                PollNext::Slower => wait = wait.saturating_add(opts.slow_down_step),
                PollNext::Stop(e) => return Err(e),
            },
        }
    };
    // A code sign-in sends no nonce (OpenID Connect Core §3.1.3.7 step 11
    // asks for one only "If a nonce value was sent"); the issuer, the
    // audience and the expiry are checked as after a browser sign-in.
    finish(
        cx,
        o,
        tokens,
        &Claims {
            issuer: ends.issuer.as_deref(),
            client_id: &o.client_id,
            nonce: None,
            jwks: None,
            now,
        },
    )
}

/// The error codes after which a kept refresh token is of no more use,
/// beside RFC 6749's `invalid_grant` (§5.2: the grant "is invalid, expired,
/// revoked, does not match the redirection URI used in the authorization
/// request, or was issued to another client"): the ones OpenAI's Sign in
/// with ChatGPT guide lists for a refresh token that cannot be used.
pub const REFRESH_ENDED: [&str; 5] = [
    "invalid_refresh_token",
    "token_expired",
    "refresh_token_expired",
    "refresh_token_invalidated",
    "refresh_token_reused",
];

/// The token endpoint of `o`, for a renewal: as given (`https://` or on
/// this computer), or read from the server's settings.
fn token_endpoint(cx: &Ctx, o: &OAuth) -> Result<String, OAuthError> {
    match &o.endpoints {
        Endpoints::Fixed { token, .. } => {
            if discovery::may_carry_secrets(token) {
                Ok(token.clone())
            } else {
                Err(OAuthError::Discovery(
                    "the token endpoint is not an https:// address".to_owned(),
                ))
            }
        }
        Endpoints::Discover { issuer } => {
            Ok(discovery::discover(cx.transport, issuer, cx.cancel)?.token_endpoint)
        }
    }
}

/// Renew a sign-in: a `refresh_token` grant at the token endpoint (RFC 6749
/// §6: `grant_type` "Value MUST be set to "refresh_token"", with
/// `refresh_token`), with the client id (the one the server issued, when it
/// did: [`Record::client_id`]) and `resource` when the provider sets one.
/// `scope` is left out (§6: "if omitted is treated as equal to the scope
/// originally granted"), except for Microsoft Entra ID, which gets the
/// scopes first asked, so the new token is for the same resource ("The
/// scopes requested in this leg must be equivalent to or a subset of the
/// scopes requested in the original authorization_code request leg").
///
/// The answer's refresh token replaces the kept one (§6: "the client MUST
/// discard the old refresh token and replace it with the new refresh
/// token"); when the answer has none, or no identity token, or no scope,
/// the kept one stays.
///
/// # Errors
/// - [`OAuthError::InvalidGrant`] when the kept refresh token is of no more
///   use (`invalid_grant` or one of [`REFRESH_ENDED`]), or there is none;
/// - a token type other than bearer; the other errors of
///   [`token::token_request`]; the endpoint's errors (a server's settings
///   that cannot be read, a given endpoint that is not `https://`);
/// - [`OAuthError::Local`] for OpenRouter, whose sign-in ends with a key
///   that is not renewed.
pub fn refresh(cx: &Ctx, o: &OAuth, rec: &Record) -> Result<TokenSet, OAuthError> {
    if o.profile == Profile::OpenRouterKey {
        return Err(OAuthError::Local(
            "this provider's sign-in gives a key, which is not renewed".to_owned(),
        ));
    }
    let Some(old) = &rec.tokens else {
        return Err(OAuthError::InvalidGrant(
            "no sign-in is kept to renew".to_owned(),
        ));
    };
    let Some(refresh_token) = old.refresh_token.as_deref() else {
        return Err(OAuthError::InvalidGrant(
            "the sign-in keeps no refresh token".to_owned(),
        ));
    };
    let endpoint = token_endpoint(cx, o)?;
    let client_id = rec.client_id.as_deref().unwrap_or(&o.client_id);
    let scope = o.scopes.join(" ");
    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", client_id),
    ];
    if let Some(resource) = &o.resource {
        form.push(("resource", resource));
    }
    if matches!(o.profile, Profile::Entra { .. }) && !scope.is_empty() {
        form.push(("scope", &scope));
    }
    let new = match token::token_request(cx.transport, &endpoint, &form, cx.now, cx.cancel) {
        Ok(new) => new,
        Err(OAuthError::Server {
            error: Some(code),
            description,
            ..
        }) if REFRESH_ENDED.contains(&code.as_str()) => {
            return Err(OAuthError::InvalidGrant(description.unwrap_or(code)));
        }
        Err(e) => return Err(e),
    };
    check_token_type(&new)?;
    Ok(TokenSet {
        refresh_token: new.refresh_token.or_else(|| old.refresh_token.clone()),
        id_token: new.id_token.or_else(|| old.id_token.clone()),
        scope: new.scope.or_else(|| old.scope.clone()),
        ..new
    })
}

/// What [`revoke`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revoked {
    /// The server ended the sign-in (or says the token was no longer valid:
    /// RFC 7009 §2.2 answers 200 "if the client submitted an invalid token"
    /// too).
    Done,
    /// Nothing was sent: the server has no revocation endpoint, or nothing
    /// that could be revoked is kept.
    NotOffered,
}

/// End a sign-in on the server (RFC 7009 §2.1): a form `POST` of
/// `token=<refresh token>`, `token_type_hint=refresh_token` and the client
/// id to the revocation endpoint, when the server has one (given, or
/// `revocation_endpoint` in its settings). An answer of 200 is success
/// (§2.2: "The authorization server responds with HTTP status code 200 if
/// the token has been revoked successfully or if the client submitted an
/// invalid token").
///
/// # Errors
/// No answer, or any other status (as [`token::token_error`] reads it); the
/// errors of reading the server's settings.
pub fn revoke(cx: &Ctx, o: &OAuth, rec: &Record) -> Result<Revoked, OAuthError> {
    let Some(refresh_token) = rec.tokens.as_ref().and_then(|t| t.refresh_token.as_deref()) else {
        return Ok(Revoked::NotOffered);
    };
    let endpoint = match &o.endpoints {
        Endpoints::Fixed { revoke, .. } => revoke.clone(),
        Endpoints::Discover { issuer } => {
            discovery::discover(cx.transport, issuer, cx.cancel)?.revocation_endpoint
        }
    };
    let Some(endpoint) = endpoint else {
        return Ok(Revoked::NotOffered);
    };
    if !discovery::may_carry_secrets(&endpoint) {
        return Err(OAuthError::Discovery(
            "the revocation endpoint is not an https:// address".to_owned(),
        ));
    }
    let client_id = rec.client_id.as_deref().unwrap_or(&o.client_id);
    let form = [
        ("token", refresh_token),
        ("token_type_hint", "refresh_token"),
        ("client_id", client_id),
    ];
    let (head, body) = http::fetch(cx.transport, &request::form(&endpoint, &form), cx.cancel)?;
    if head.status == 200 {
        Ok(Revoked::Done)
    } else {
        Err(token::token_error(head.status, &body))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::oauth::{LoopHost, Redirect};
    use crate::providers::KeyPlace;

    fn oidc() -> OAuth {
        OAuth {
            profile: Profile::Oidc,
            client_id: "station app".to_owned(),
            scopes: vec!["openid".to_owned(), "offline_access".to_owned()],
            resource: Some("https://api.example/v1".to_owned()),
            endpoints: Endpoints::Discover {
                issuer: "https://sso.example".to_owned(),
            },
            redirect: Redirect {
                host: LoopHost::Ip4,
                path: "/callback".to_owned(),
                preferred_port: 0,
            },
            place: KeyPlace::Bearer,
            device: false,
        }
    }

    #[test]
    fn the_authorize_address_carries_every_pkce_parameter() {
        let pkce = Pkce::from_bytes(&[7; 32]);
        let url = authorize_url(
            "https://sso.example/authorize",
            &oidc(),
            "http://127.0.0.1:5000/callback",
            &pkce,
            "st-1",
            Some("n-1"),
        );
        let (base, query) = url.split_once('?').unwrap();
        assert_eq!(base, "https://sso.example/authorize");
        let owned = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        assert_eq!(
            http::parse_query(query),
            [
                owned("response_type", "code"),
                owned("client_id", "station app"),
                owned("redirect_uri", "http://127.0.0.1:5000/callback"),
                owned("scope", "openid offline_access"),
                owned("state", "st-1"),
                owned("code_challenge", &pkce.challenge),
                owned("code_challenge_method", "S256"),
                owned("nonce", "n-1"),
                owned("resource", "https://api.example/v1"),
            ]
        );
        // The verifier never leaves in the address.
        assert!(!url.contains(&pkce.verifier));
        // An endpoint with a query of its own, no scope, no nonce, no
        // resource.
        let bare = OAuth {
            scopes: Vec::new(),
            resource: None,
            ..oidc()
        };
        let url = authorize_url(
            "https://sso.example/authorize?p=x",
            &bare,
            "http://localhost:1",
            &pkce,
            "s",
            None,
        );
        assert!(url.starts_with("https://sso.example/authorize?p=x&response_type=code&"));
        for absent in ["scope=", "nonce=", "resource="] {
            assert!(!url.contains(absent), "{url}");
        }
    }

    #[test]
    fn a_huge_wait_is_cut_and_never_overflows() {
        let now = Instant::now();
        assert_eq!(deadline_after(now, Duration::MAX), now + MOST_WAIT);
        assert_eq!(
            deadline_after(now, Duration::from_secs(u64::MAX)),
            now + MOST_WAIT
        );
        assert_eq!(
            deadline_after(now, Duration::from_secs(90)),
            now + Duration::from_secs(90)
        );
        assert_eq!(deadline_after(now, Duration::ZERO), now);
    }

    #[test]
    fn given_endpoints_in_clear_text_elsewhere_are_refused() {
        /// A transport that must not be used.
        struct Unused;
        impl Transport for Unused {
            fn send(
                &self,
                _: &crate::http::HttpRequest,
                _: &mut dyn FnMut(&[u8]) -> bool,
                _: &AtomicBool,
            ) -> Result<crate::http::HttpHead, crate::http::HttpError> {
                Err(crate::http::HttpError::Io("used".to_owned()))
            }
        }
        let cancel = AtomicBool::new(false);
        let cx = Ctx {
            transport: &Unused,
            now: 0,
            cancel: &cancel,
        };
        let fixed = |authorize: &str, token: &str| OAuth {
            endpoints: Endpoints::Fixed {
                authorize: authorize.to_owned(),
                token: token.to_owned(),
                device: None,
                revoke: None,
                issuer: None,
                jwks: None,
                iss_param: false,
            },
            ..oidc()
        };
        for (o, want) in [
            (
                fixed("http://sso.example/authorize", "https://sso.example/token"),
                "the authorization endpoint is not an https:// address",
            ),
            (
                fixed(
                    "https://sso.example/authorize",
                    "http://127.evil.example/token",
                ),
                "the token endpoint is not an https:// address",
            ),
        ] {
            assert_eq!(
                resolve(&cx, &o, &mut |_| {}),
                Err(OAuthError::Discovery(want.to_owned()))
            );
        }
        let (r, m) = resolve(
            &cx,
            &fixed("https://sso.example/authorize", "http://127.0.0.1:9/token"),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(r.token, "http://127.0.0.1:9/token");
        assert!(m.is_none());
    }

    #[test]
    fn only_bearer_tokens_are_used() {
        let mut t = token::parse_token_response(200, br#"{"access_token":"a"}"#, 0).unwrap();
        assert_eq!(check_token_type(&t), Ok(()));
        for kind in ["Bearer", "bearer", "BEARER"] {
            t.token_type = kind.to_owned();
            assert_eq!(check_token_type(&t), Ok(()), "{kind}");
        }
        t.token_type = "mac".to_owned();
        let e = check_token_type(&t).unwrap_err();
        assert_eq!(
            e.to_string(),
            "The sign-in server answered with an error (HTTP 200, the token is of type mac, and \
             only bearer tokens can be used)."
        );
    }

    #[test]
    fn the_account_label_prefers_email_then_user_name_then_name() {
        let claims = serde_json::json!({"sub":"s1","email":"a@example.invalid",
            "preferred_username":"pu","name":"N"});
        assert_eq!(
            account_of(&claims),
            (Some("a@example.invalid".to_owned()), Some("s1".to_owned()))
        );
        let claims = serde_json::json!({"preferred_username":"pu","name":"N","email":""});
        assert_eq!(account_of(&claims), (Some("pu".to_owned()), None));
        let claims = serde_json::json!({"name":"N"});
        assert_eq!(account_of(&claims).0.as_deref(), Some("N"));
        assert_eq!(account_of(&serde_json::json!({})), (None, None));
    }

    #[test]
    fn device_waits_follow_the_interval_or_five_seconds() {
        let default = DeviceOpts::default();
        assert_eq!(default.slow_down_step, Duration::from_secs(5));
        assert_eq!(default.min_interval, Duration::ZERO);
        assert_eq!(device_wait(None, &default), Duration::from_secs(5));
        assert_eq!(device_wait(Some(7), &default), Duration::from_secs(7));
        assert_eq!(device_wait(Some(0), &default), Duration::ZERO);
        let floor = DeviceOpts {
            min_interval: Duration::from_millis(20),
            ..default
        };
        assert_eq!(device_wait(Some(0), &floor), Duration::from_millis(20));
        assert_eq!(device_wait(Some(1), &floor), Duration::from_secs(1));
        assert_eq!(
            device_wait(Some(u64::MAX), &default),
            Duration::from_secs(u64::MAX)
        );
    }

    #[test]
    fn device_answers_are_read_and_checked() {
        // The members of RFC 8628 §3.2 (values made up for this test).
        let full = br#"{
            "device_code": "dc-1",
            "user_code": "WDJB-MJHT",
            "verification_uri": "https://sso.example/device",
            "verification_uri_complete": "https://sso.example/device?user_code=WDJB-MJHT",
            "expires_in": 1800,
            "interval": 5
        }"#;
        let a = parse_device_response(200, full).unwrap();
        assert_eq!(
            a,
            DeviceAuth {
                device_code: "dc-1".to_owned(),
                user_code: "WDJB-MJHT".to_owned(),
                verification_uri: "https://sso.example/device".to_owned(),
                verification_uri_complete: Some(
                    "https://sso.example/device?user_code=WDJB-MJHT".to_owned()
                ),
                expires_in: 1800,
                interval: Some(5),
                message: None,
            }
        );
        // The device code stays out of the debug text.
        let debug = format!("{a:?}");
        assert!(
            !debug.contains("dc-1") && debug.contains("WDJB-MJHT"),
            "{debug}"
        );

        // Microsoft Entra ID's members (no complete address, a message;
        // values made up), and no interval: `None`, so 5 s are waited.
        let entra = br#"{"device_code":"dc-2","user_code":"ABC","verification_uri":
            "https://login.example/device","expires_in":900,
            "message":"To sign in, open the page\r\nand enter ABC.\u0007"}"#;
        let a = parse_device_response(200, entra).unwrap();
        assert_eq!(a.verification_uri_complete, None);
        assert_eq!(a.interval, None);
        assert_eq!(
            a.message.as_deref(),
            Some("To sign in, open the page  and enter ABC.")
        );
        let long = format!(
            r#"{{"device_code":"d","user_code":"u","verification_uri":"https://x.example",
                "expires_in":1,"message":"{}"}}"#,
            "m".repeat(2000)
        );
        let a = parse_device_response(200, long.as_bytes()).unwrap();
        assert_eq!(a.message.unwrap().chars().count(), MESSAGE_MAX);

        // Each required member missing: an error that names it.
        for name in ["device_code", "user_code", "verification_uri", "expires_in"] {
            let mut doc: Value = serde_json::from_slice(full).unwrap();
            doc.as_object_mut().unwrap().remove(name);
            assert_eq!(
                parse_device_response(200, doc.to_string().as_bytes()),
                Err(OAuthError::Server {
                    status: 200,
                    error: None,
                    description: Some(format!("the answer holds no {name}")),
                }),
                "{name}"
            );
        }
        // Error answers as a token endpoint's.
        assert_eq!(
            parse_device_response(400, br#"{"error":"invalid_client"}"#),
            Err(OAuthError::InvalidClient(String::new()))
        );
        assert_eq!(
            parse_device_response(200, br#"{"error":"invalid_scope","device_code":"d"}"#),
            Err(OAuthError::Server {
                status: 200,
                error: Some("invalid_scope".to_owned()),
                description: None,
            })
        );
        assert!(matches!(
            parse_device_response(503, b"<html>down</html>"),
            Err(OAuthError::Server { status: 503, .. })
        ));
    }

    #[test]
    fn poll_answers_follow_rfc8628() {
        let server = |code: &str, description: Option<&str>| OAuthError::Server {
            status: 400,
            error: Some(code.to_owned()),
            description: description.map(str::to_owned),
        };
        assert_eq!(
            poll_next(server("authorization_pending", None)),
            PollNext::Again
        );
        assert_eq!(poll_next(server("slow_down", None)), PollNext::Slower);
        assert_eq!(
            poll_next(server("access_denied", Some("The user said no"))),
            PollNext::Stop(OAuthError::Denied("The user said no".to_owned()))
        );
        assert_eq!(
            poll_next(server("authorization_declined", None)),
            PollNext::Stop(OAuthError::Denied(String::new()))
        );
        assert_eq!(
            poll_next(server("expired_token", None)),
            PollNext::Stop(OAuthError::Expired)
        );
        // Any other code, and anything that is not a code, stops as it is.
        for e in [
            server("bad_verification_code", Some("bad")),
            server("invalid_request", None),
            OAuthError::Server {
                status: 500,
                error: None,
                description: None,
            },
            OAuthError::InvalidGrant(String::new()),
            OAuthError::InvalidClient(String::new()),
            OAuthError::Network("reset".to_owned()),
            OAuthError::Cancelled,
        ] {
            assert_eq!(poll_next(e.clone()), PollNext::Stop(e));
        }
    }

    #[test]
    fn pauses_end_on_time_on_stop_and_at_the_codes_end() {
        let idle = AtomicBool::new(false);
        let far = Instant::now() + Duration::from_secs(600);
        // A short wait ends after it, with ticks of the seconds left.
        let started = Instant::now();
        let mut ticks = Vec::new();
        pause(Duration::from_millis(60), far, &idle, &mut |s| {
            ticks.push(s)
        })
        .unwrap();
        assert!(started.elapsed() >= Duration::from_millis(60));
        assert!(!ticks.is_empty() && ticks.iter().all(|s| (598..=600).contains(s)));
        // No wait: at once.
        pause(Duration::ZERO, far, &idle, &mut |_| {}).unwrap();
        // Stop: at once, however long the wait.
        let stopped = AtomicBool::new(true);
        assert_eq!(
            pause(Duration::from_secs(600), far, &stopped, &mut |_| {}),
            Err(OAuthError::Cancelled)
        );
        // The code ends during the wait: expired when it ends, not after
        // the wait.
        let started = Instant::now();
        let soon = started + Duration::from_millis(80);
        assert_eq!(
            pause(Duration::from_secs(600), soon, &idle, &mut |_| {}),
            Err(OAuthError::Expired)
        );
        let took = started.elapsed();
        assert!(
            took >= Duration::from_millis(80) && took < Duration::from_secs(2),
            "{took:?}"
        );
        // Already over: expired at once; a wait too long for the clock too.
        assert_eq!(
            pause(Duration::ZERO, started, &idle, &mut |_| {}),
            Err(OAuthError::Expired)
        );
        assert_eq!(
            pause(Duration::MAX, started, &idle, &mut |_| {}),
            Err(OAuthError::Expired)
        );
    }

    #[test]
    fn device_endpoints_given_or_missing() {
        /// A transport that must not be used.
        struct Unused;
        impl Transport for Unused {
            fn send(
                &self,
                _: &crate::http::HttpRequest,
                _: &mut dyn FnMut(&[u8]) -> bool,
                _: &AtomicBool,
            ) -> Result<crate::http::HttpHead, crate::http::HttpError> {
                Err(crate::http::HttpError::Io("used".to_owned()))
            }
        }
        let cancel = AtomicBool::new(false);
        let cx = Ctx {
            transport: &Unused,
            now: 0,
            cancel: &cancel,
        };
        let fixed = |device: Option<&str>, token: &str| OAuth {
            endpoints: Endpoints::Fixed {
                authorize: "https://sso.example/authorize".to_owned(),
                token: token.to_owned(),
                device: device.map(str::to_owned),
                revoke: None,
                issuer: Some("https://sso.example".to_owned()),
                jwks: None,
                iss_param: false,
            },
            ..oidc()
        };
        for (o, want) in [
            (
                fixed(None, "https://sso.example/token"),
                "no device code endpoint is given for a sign-in with a code",
            ),
            (
                fixed(
                    Some("http://sso.example/device"),
                    "https://sso.example/token",
                ),
                "the device code endpoint is not an https:// address",
            ),
            (
                fixed(
                    Some("https://sso.example/device"),
                    "http://sso.example/token",
                ),
                "the token endpoint is not an https:// address",
            ),
        ] {
            assert_eq!(
                resolve_device(&cx, &o, &mut |_| {}),
                Err(OAuthError::Discovery(want.to_owned()))
            );
            // The whole flow stops there too, before any request.
            assert_eq!(
                sign_in_device(&cx, &o, &DeviceOpts::default(), &mut |_| {}),
                Err(OAuthError::Discovery(want.to_owned()))
            );
        }
        let ends = resolve_device(
            &cx,
            &fixed(
                Some("https://sso.example/device"),
                "https://sso.example/token",
            ),
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(
            ends,
            DeviceEnds {
                device: "https://sso.example/device".to_owned(),
                token: "https://sso.example/token".to_owned(),
                issuer: Some("https://sso.example".to_owned()),
            }
        );
        // No sign-in with a code for the two providers that document none.
        for profile in [Profile::ChatGpt, Profile::OpenRouterKey] {
            let o = OAuth {
                profile,
                ..fixed(
                    Some("https://sso.example/device"),
                    "https://sso.example/token",
                )
            };
            assert_eq!(
                sign_in_device(&cx, &o, &DeviceOpts::default(), &mut |_| {}),
                Err(OAuthError::Local(
                    "this provider offers no sign-in with a code".to_owned()
                ))
            );
        }
    }
}
