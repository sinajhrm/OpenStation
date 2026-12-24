//! The sign-in flows. This file holds the browser sign-in: the
//! authorization code with PKCE and a loopback redirect.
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
//! The device-code flow, renewing and signing out come with the next
//! packages.

use super::browser::Opener;
use super::discovery::{self, Metadata};
use super::loopback::{Expect, Loopback, Pages};
use super::token::{self, TokenSet};
use super::{Endpoints, OAuth, OAuthError, Pkce, Profile, jwt, random};
use crate::http::{self, Transport};
use serde_json::Value;
use std::sync::atomic::AtomicBool;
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
    /// An API key (OpenRouter's sign-in ends with one; that profile comes
    /// with a later package).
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

/// Sign in in the browser: authorization code with PKCE, the answer on a
/// loopback address (see the top of this file).
///
/// `on` hears each [`Step`]; when the browser cannot be opened the step
/// carries the address and the sign-in keeps waiting, so the user can open
/// it by hand.
///
/// # Errors
/// Every [`OAuthError`] a step can give: the endpoints, the listener
/// ([`OAuthError::Local`]), the browser's answer (see [`Loopback::wait`]),
/// the exchange (see [`token::token_request`]), a token type other than
/// bearer, a refused identity token. Sign in with ChatGPT and OpenRouter
/// need rules of their own that come with a later package; for them this
/// is an [`OAuthError::Local`] that says so.
pub fn sign_in_browser(
    cx: &Ctx,
    o: &OAuth,
    opts: &BrowserOpts,
    on: &mut dyn FnMut(Step),
) -> Result<SignedIn, OAuthError> {
    let started = Instant::now();
    if matches!(o.profile, Profile::ChatGpt | Profile::OpenRouterKey) {
        return Err(OAuthError::Local(
            "signing in to this provider in the browser is not built yet".to_owned(),
        ));
    }
    let (ends, _) = resolve(cx, o, on)?;
    let listener = Loopback::bind(o.redirect.host, o.redirect.preferred_port, &o.redirect.path)?;
    let redirect_uri = listener.redirect_uri();
    let pkce = Pkce::new().map_err(OAuthError::Local)?;
    let state = random_value()?;
    let nonce = if wants_openid(o) {
        Some(random_value()?)
    } else {
        None
    };
    let url = authorize_url(
        &ends.authorize,
        o,
        &redirect_uri,
        &pkce,
        &state,
        nonce.as_deref(),
    );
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

    on(Step::Exchanging);
    let now = cx.now.saturating_add(started.elapsed().as_secs());
    let mut form: Vec<(&str, &str)> = vec![
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("redirect_uri", &redirect_uri),
        ("client_id", &o.client_id),
        ("code_verifier", &pkce.verifier),
    ];
    if let Some(resource) = &o.resource {
        form.push(("resource", resource));
    }
    let tokens = token::token_request(cx.transport, &ends.token, &form, now, cx.cancel)?;
    check_token_type(&tokens)?;

    let mut record = Record::default();
    if wants_openid(o)
        && let Some(id_token) = &tokens.id_token
    {
        let claims = jwt::check_claims(
            id_token,
            ends.issuer.as_deref(),
            &o.client_id,
            nonce.as_deref(),
            now,
        )?;
        (record.account, record.subject) = account_of(&claims);
    }
    record.tokens = Some(tokens);
    Ok(SignedIn::Tokens(Box::new(record)))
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
}
