//! Signing in to a provider with OAuth 2.0 (M8 stage 3): the parts every
//! flow shares.
//!
//! - this file: how a provider is signed in to ([`OAuth`] and its
//!   [`Profile`], [`Endpoints`] and [`Redirect`]) and what can go wrong
//!   ([`OAuthError`]);
//! - [`random`]: random bytes from the operating system, the only source
//!   for anything that has to be unguessable;
//! - [`pkce`]: the proof key of an authorization-code sign-in (RFC 7636);
//! - [`request`]: the one place a sign-in request is built;
//! - [`token`]: what a token endpoint answers (RFC 6749 §5);
//! - [`jwt`]: the claims of an identity token and their checks (OpenID
//!   Connect Core §3.1.3.7), and the check of its RS256 signature against
//!   the keys a server publishes, for the providers that ask for it;
//! - `rsa` (private): the RSA arithmetic of that signature check, written
//!   here, for public values only;
//! - [`discovery`]: a server's published settings (OpenID Connect
//!   Discovery, RFC 8414);
//! - [`loopback`]: the address on this computer the browser comes back to;
//! - [`browser`]: opening the sign-in page in the user's browser;
//! - [`flow`]: the browser sign-in (authorization code with PKCE) and the
//!   sign-in with a code typed on another device (RFC 8628);
//! - [`profiles`]: Sign in with ChatGPT, OpenRouter's key, Microsoft Entra
//!   ID and any OpenID Connect server, each as the provider's page
//!   describes it (endpoints, scopes, the ChatGPT host id, plan use and
//!   model list);
//! - [`mock`]: a sign-in server, a plain transport and a browser stand-in
//!   on this computer, for tests and verification scenes;
//! - [`store`]: a sign-in kept in the computer's credential store, in parts
//!   when it is longer than one entry takes;
//! - [`cache`]: the tokens while OpenStation runs, renewed before they run
//!   out by one thread and one program at a time, and the sign-out.
//!
//! Nothing here holds interface text for the
//! window: errors are plain English sentences, like every other error of
//! this crate, and the pages the browser is shown are given by the caller.

pub mod browser;
pub mod cache;
pub mod discovery;
pub mod flow;
mod http1;
pub mod jwt;
pub mod loopback;
pub mod mock;
pub mod pkce;
pub mod profiles;
pub mod random;
pub mod request;
// Crate-private on purpose: see the top of `rsa.rs` (public values only,
// never a real private key).
mod rsa;
pub mod store;
pub mod token;

pub use browser::{Opener, SystemBrowser};
pub use cache::{SignedOut, TokenCache};
pub use flow::{
    BrowserOpts, Ctx, DeviceOpts, Record, Revoked, SignedIn, Step, device_wait, refresh, revoke,
    sign_in_browser, sign_in_device,
};
pub use flow::{Earlier, sign_in_browser_with};
pub use loopback::{Expect, Loopback, Pages};
pub use pkce::Pkce;
pub use token::TokenSet;

use crate::http::HttpError;
use crate::providers::KeyPlace;

/// How a provider is signed in to with OAuth: who asks, for what, where,
/// and how the answer comes back. Saved with the provider; it holds no
/// secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OAuth {
    /// Which rules beyond plain OAuth apply.
    pub profile: Profile,
    /// The application's id at the sign-in server: the organisation's app
    /// registration ([`Profile::Entra`], [`Profile::Oidc`]), the id a first
    /// sign-in starts from ([`Profile::ChatGpt`]), empty where there is
    /// none ([`Profile::OpenRouterKey`]).
    pub client_id: String,
    /// What is asked for (`openid`, `offline_access`, a resource's scope).
    pub scopes: Vec<String>,
    /// The resource the token is for, where the server takes the
    /// `resource` parameter.
    pub resource: Option<String>,
    /// Where the sign-in server's endpoints are.
    pub endpoints: Endpoints,
    /// The address on this computer the browser is sent back to.
    pub redirect: Redirect,
    /// Where the token goes in a chat request.
    pub place: KeyPlace,
    /// A sign-in with a code typed on another device is offered too.
    pub device: bool,
}

/// The kind of sign-in server, for the few rules that differ between them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Profile {
    /// Any server that speaks OpenID Connect or plain OAuth 2.0.
    Oidc,
    /// Microsoft Entra ID.
    Entra {
        /// The tenant: its id, or `organizations` / `common`.
        tenant: String,
    },
    /// Sign in with ChatGPT.
    ChatGpt,
    /// OpenRouter: the sign-in ends with an API key, not with tokens.
    OpenRouterKey,
}

/// Where a sign-in server's endpoints are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoints {
    /// Read from the server's published settings (OpenID Connect
    /// Discovery, RFC 8414).
    Discover {
        /// The issuer: the address the settings are found under.
        issuer: String,
    },
    /// Given one by one.
    Fixed {
        /// Where the browser is sent to sign in.
        authorize: String,
        /// Where a code or a refresh token is exchanged for tokens.
        token: String,
        /// Where a sign-in with a device code starts.
        device: Option<String>,
        /// Where a sign-in is ended on the server (RFC 7009).
        revoke: Option<String>,
        /// The issuer the server's answers have to name.
        issuer: Option<String>,
        /// Where the keys that sign identity tokens are published.
        jwks: Option<String>,
        /// The server names itself in its answer to the browser (the `iss`
        /// parameter of RFC 9207), so an answer without it is refused.
        iss_param: bool,
    },
}

/// The address on this computer a sign-in comes back to:
/// `http://<host>:<port><path>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redirect {
    /// How the address names this computer.
    pub host: LoopHost,
    /// The path (`/callback`); may be empty.
    pub path: String,
    /// The port to try first; 0 for any free port.
    pub preferred_port: u16,
}

/// How a redirect address names this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopHost {
    /// `127.0.0.1`.
    Ip4,
    /// `localhost`.
    Localhost,
}

impl LoopHost {
    /// The host as written in the redirect address.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Ip4 => "127.0.0.1",
            Self::Localhost => "localhost",
        }
    }
}

/// Why a sign-in, a renewal or a sign-out did not work.
///
/// [`Display`](std::fmt::Display) gives one plain sentence that needs no
/// provider; [`OAuthError::what_to_do`] gives the fuller one the window and
/// the commands show.
#[derive(Clone, PartialEq, Eq)]
pub enum OAuthError {
    /// Stopped by the user.
    Cancelled,
    /// The browser never came back.
    TimedOut,
    /// The browser could not be opened; holds the address to open by hand.
    Browser(String),
    /// Refused on the sign-in page; holds the server's words, if any.
    Denied(String),
    /// An answer came back without this sign-in's `state` value.
    StateMismatch,
    /// An answer named another sign-in server than the one asked, or none
    /// where it had to.
    IssuerMismatch,
    /// The code ran out before it was used (a device code, mostly).
    Expired,
    /// The server no longer accepts the code or the saved sign-in
    /// (`invalid_grant`); holds the server's words, if any.
    InvalidGrant(String),
    /// The server does not accept this application (`invalid_client`,
    /// `unauthorized_client`); holds the server's words, if any.
    InvalidClient(String),
    /// Any other error answer of the server.
    Server {
        /// The HTTP status (0 when the error came through the browser).
        status: u16,
        /// The error code (`invalid_scope`, `authorization_pending` …).
        error: Option<String>,
        /// The server's description.
        description: Option<String>,
    },
    /// The server could not be reached.
    Network(String),
    /// The server's published settings could not be used.
    Discovery(String),
    /// The identity token was refused.
    IdToken(String),
    /// Nobody is signed in; holds the whole sentence, with how to sign in.
    NotSignedIn(String),
    /// The credential store of this computer failed.
    Store(String),
    /// A saved sign-in could not be renewed any more and was ended.
    RefreshEnded {
        /// The provider's id.
        provider: String,
    },
    /// This computer could not do its part of a sign-in (no random bytes,
    /// no port for the browser's answer, a provider whose sign-in is not
    /// built); holds why.
    Local(String),
}

/// One sentence of a server's words, short enough for a sentence of
/// OpenStation's: the first line that is not empty, a space for every
/// control character, up to its first sentence end (`.`, `!` or `?`
/// followed by white space), at most `max` characters, without a full stop
/// at its end. Words left out are marked ` [...]`. An error never carries
/// or shows a whole answer, and its sentence stays one sentence.
pub(crate) fn one_line(text: &str, max: usize) -> String {
    let line: String = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let line = line.trim();
    // The end of the first sentence: a mark followed by white space.
    let mut first = line;
    let mut chars = line.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if matches!(c, '.' | '!' | '?')
            && chars.peek().is_some_and(|(_, next)| next.is_whitespace())
        {
            first = &line[..i];
            break;
        }
    }
    let kept: String = first.chars().take(max).collect();
    let mut out = kept.trim_end_matches(['.', ' ']).to_owned();
    // Nothing before the first sentence end: no words worth showing, so
    // the sentence uses its own fallback.
    if !out.is_empty() && (first.len() < line.len() || first.chars().count() > max) {
        out.push_str(" [...]");
    }
    out
}

/// The text with its first letter as a capital.
fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The most characters of a server's description kept in an error.
pub(crate) const DESCRIPTION_MAX: usize = 200;

/// ` (the server's words)`, or nothing when there are none.
fn aside(detail: &str) -> String {
    let detail = one_line(detail, DESCRIPTION_MAX);
    if detail.is_empty() {
        String::new()
    } else {
        format!(" ({detail})")
    }
}

/// `text` as the last part of a sentence: one line, or `fallback`.
fn tail(detail: &str, fallback: &str) -> String {
    let detail = one_line(detail, DESCRIPTION_MAX);
    if detail.is_empty() {
        fallback.to_owned()
    } else {
        detail
    }
}

impl std::fmt::Display for OAuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("The sign-in was cancelled."),
            Self::TimedOut => {
                f.write_str("No answer came back from the browser in time: sign in again.")
            }
            // The address is left out on purpose: it is long, and it can
            // hold a hint that names the account. `what_to_do` gives it.
            Self::Browser(_) => {
                f.write_str("The browser did not open: open the sign-in address yourself.")
            }
            Self::Denied(detail) => write!(
                f,
                "The sign-in was refused on the sign-in page{}.",
                aside(detail)
            ),
            Self::StateMismatch => f.write_str(
                "The answer from the browser did not belong to this sign-in (its state value \
                 was missing or wrong): sign in again.",
            ),
            Self::IssuerMismatch => f.write_str(
                "The answer did not come from the sign-in server that was asked (the issuer \
                 did not match), so the sign-in was stopped.",
            ),
            Self::Expired => f.write_str(
                "The sign-in code ran out before the sign-in was finished: sign in again.",
            ),
            Self::InvalidGrant(detail) => write!(
                f,
                "The sign-in server no longer accepts this sign-in{}: sign in again.",
                aside(detail)
            ),
            Self::InvalidClient(detail) => write!(
                f,
                "The sign-in server does not accept this application for the sign-in{}.",
                aside(detail)
            ),
            Self::Server {
                status,
                error,
                description,
            } => {
                let mut parts = Vec::new();
                if *status != 0 {
                    parts.push(format!("HTTP {status}"));
                }
                let error = one_line(error.as_deref().unwrap_or_default(), 80);
                let description =
                    one_line(description.as_deref().unwrap_or_default(), DESCRIPTION_MAX);
                match (error.is_empty(), description.is_empty()) {
                    (false, false) => parts.push(format!("{error}: {description}")),
                    (false, true) => parts.push(error),
                    (true, false) => parts.push(description),
                    (true, true) => {}
                }
                if parts.is_empty() {
                    f.write_str("The sign-in server answered with an error.")
                } else {
                    write!(
                        f,
                        "The sign-in server answered with an error ({}).",
                        parts.join(", ")
                    )
                }
            }
            Self::Network(detail) => write!(
                f,
                "The sign-in server could not be reached: {}.",
                tail(detail, "no answer")
            ),
            Self::Discovery(detail) => write!(
                f,
                "The sign-in server's settings could not be used: {}.",
                tail(detail, "they could not be read")
            ),
            Self::IdToken(detail) => write!(
                f,
                "The identity token of the sign-in was refused: {}.",
                tail(detail, "it could not be read")
            ),
            Self::NotSignedIn(text) => {
                write!(f, "{}.", capitalised(&tail(text, "Not signed in")))
            }
            Self::Store(detail) => write!(
                f,
                "The sign-in could not be read from or kept in this computer's credential \
                 store: {}.",
                tail(detail, "the store failed")
            ),
            Self::RefreshEnded { provider } => write!(
                f,
                "The sign-in to {provider} has ended and could not be renewed: sign in again \
                 (Preferences, AI providers, Sign in, or ai.provider.signin id={provider})."
            ),
            Self::Local(detail) => write!(
                f,
                "The sign-in could not be started on this computer: {}.",
                tail(detail, "it failed")
            ),
        }
    }
}

impl std::fmt::Debug for OAuthError {
    /// As a derived `Debug`, but the address of [`OAuthError::Browser`] is
    /// written without its secret parameters, so an error that reaches a
    /// log by `{:?}` shows no sign-in hint.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Cancelled"),
            Self::TimedOut => f.write_str("TimedOut"),
            Self::Browser(url) => f
                .debug_tuple("Browser")
                .field(&crate::http::redact_url(url))
                .finish(),
            Self::Denied(detail) => f.debug_tuple("Denied").field(detail).finish(),
            Self::StateMismatch => f.write_str("StateMismatch"),
            Self::IssuerMismatch => f.write_str("IssuerMismatch"),
            Self::Expired => f.write_str("Expired"),
            Self::InvalidGrant(detail) => f.debug_tuple("InvalidGrant").field(detail).finish(),
            Self::InvalidClient(detail) => f.debug_tuple("InvalidClient").field(detail).finish(),
            Self::Server {
                status,
                error,
                description,
            } => f
                .debug_struct("Server")
                .field("status", status)
                .field("error", error)
                .field("description", description)
                .finish(),
            Self::Network(detail) => f.debug_tuple("Network").field(detail).finish(),
            Self::Discovery(detail) => f.debug_tuple("Discovery").field(detail).finish(),
            Self::IdToken(detail) => f.debug_tuple("IdToken").field(detail).finish(),
            Self::NotSignedIn(text) => f.debug_tuple("NotSignedIn").field(text).finish(),
            Self::Store(detail) => f.debug_tuple("Store").field(detail).finish(),
            Self::RefreshEnded { provider } => f
                .debug_struct("RefreshEnded")
                .field("provider", provider)
                .finish(),
            Self::Local(detail) => f.debug_tuple("Local").field(detail).finish(),
        }
    }
}

impl std::error::Error for OAuthError {}

impl From<HttpError> for OAuthError {
    /// A request that got no answer: stopped by the user, or the network.
    fn from(e: HttpError) -> Self {
        match e {
            HttpError::Cancelled => Self::Cancelled,
            other => Self::Network(other.to_string()),
        }
    }
}

impl OAuthError {
    /// What to tell the user: one sentence that says what happened and,
    /// where the provider's settings decide it, what to change. `provider`
    /// is the provider's id and `o` its sign-in settings.
    ///
    /// For [`OAuthError::Browser`] the sentence ends with the whole
    /// address, with no full stop after it, so that it can be copied as it
    /// stands: show this text to the user and never write it to a log.
    #[must_use]
    pub fn what_to_do(&self, provider: &str, o: &OAuth) -> String {
        let again = format!(
            "sign in to {provider} again (Preferences, AI providers, Sign in, or \
             ai.provider.signin id={provider})"
        );
        match self {
            Self::Browser(url) => {
                format!("The browser did not open: open this address yourself: {url}")
            }
            Self::TimedOut => format!("No answer came back from the browser in time: {again}."),
            Self::StateMismatch => format!(
                "The answer from the browser did not belong to this sign-in (its state value \
                 was missing or wrong): {again}."
            ),
            Self::Expired => {
                format!("The sign-in code ran out before the sign-in was finished: {again}.")
            }
            Self::InvalidGrant(detail) => format!(
                "The sign-in server no longer accepts this sign-in{}: {again}.",
                aside(detail)
            ),
            Self::InvalidClient(detail) => match &o.profile {
                // The two settings are the ones Microsoft's pages name for
                // a desktop application: the platform with
                // http://localhost, and public client flows for a code
                // sign-in (the brief's Entra facts).
                Profile::Entra { tenant } => format!(
                    "The app registration (client {}, tenant {tenant}) refuses this \
                     sign-in{}: in the Entra admin center, App registrations, \
                     Authentication, add the platform Mobile and desktop applications with \
                     http://localhost, and for a code sign-in set Allow public client flows \
                     to Yes.",
                    o.client_id,
                    aside(detail)
                ),
                Profile::Oidc => format!(
                    "The sign-in server does not accept client {} of provider \
                     {provider}{}: check the client id, and that the application is \
                     registered there as a public client (no client secret) with the \
                     redirect address http://{}{} on any port.",
                    o.client_id,
                    aside(detail),
                    o.redirect.host.name(),
                    o.redirect.path
                ),
                Profile::ChatGpt | Profile::OpenRouterKey => self.to_string(),
            },
            Self::Discovery(detail) => match &o.endpoints {
                Endpoints::Discover { issuer } => format!(
                    "The sign-in server's settings could not be used ({}): check the issuer \
                     address {issuer} of provider {provider}.",
                    tail(detail, "they could not be read")
                ),
                Endpoints::Fixed { .. } => self.to_string(),
            },
            Self::Cancelled
            | Self::Denied(_)
            | Self::IssuerMismatch
            | Self::Server { .. }
            | Self::Network(_)
            | Self::IdToken(_)
            | Self::NotSignedIn(_)
            | Self::Store(_)
            | Self::RefreshEnded { .. }
            | Self::Local(_) => self.to_string(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// One error of every variant, with words a server could send.
    fn every_variant() -> Vec<OAuthError> {
        vec![
            OAuthError::Cancelled,
            OAuthError::TimedOut,
            OAuthError::Browser(
                "https://auth.example/authorize?client_id=app-1&id_token_hint=HINT.JWT".to_owned(),
            ),
            OAuthError::Denied("the user said no".to_owned()),
            OAuthError::StateMismatch,
            OAuthError::IssuerMismatch,
            OAuthError::Expired,
            OAuthError::InvalidGrant("the code was used before".to_owned()),
            OAuthError::InvalidClient("unknown client".to_owned()),
            OAuthError::Server {
                status: 400,
                error: Some("invalid_scope".to_owned()),
                description: Some("scope x is not known".to_owned()),
            },
            OAuthError::Network("the connection was reset".to_owned()),
            OAuthError::Discovery("the issuer is another one".to_owned()),
            OAuthError::IdToken("it has expired (exp)".to_owned()),
            OAuthError::NotSignedIn(
                "not signed in to work: Preferences, AI providers, Sign in".to_owned(),
            ),
            OAuthError::Store("access was refused".to_owned()),
            OAuthError::RefreshEnded {
                provider: "work".to_owned(),
            },
            OAuthError::Local("no port could be opened".to_owned()),
        ]
    }

    /// The place of a variant in the enum. No `_` arm: a new variant does
    /// not compile until it has a number here, and the test below then
    /// fails until `every_variant` holds it.
    fn number(e: &OAuthError) -> usize {
        match e {
            OAuthError::Cancelled => 0,
            OAuthError::TimedOut => 1,
            OAuthError::Browser(_) => 2,
            OAuthError::Denied(_) => 3,
            OAuthError::StateMismatch => 4,
            OAuthError::IssuerMismatch => 5,
            OAuthError::Expired => 6,
            OAuthError::InvalidGrant(_) => 7,
            OAuthError::InvalidClient(_) => 8,
            OAuthError::Server { .. } => 9,
            OAuthError::Network(_) => 10,
            OAuthError::Discovery(_) => 11,
            OAuthError::IdToken(_) => 12,
            OAuthError::NotSignedIn(_) => 13,
            OAuthError::Store(_) => 14,
            OAuthError::RefreshEnded { .. } => 15,
            OAuthError::Local(_) => 16,
        }
    }

    /// The text is one sentence: one line, a capital first, a full stop
    /// last and no other sentence end inside.
    fn is_one_sentence(text: &str) -> bool {
        let inside = &text[..text.len().saturating_sub(1)];
        !text.contains(['\n', '\r'])
            && text.ends_with('.')
            && !text.ends_with("..")
            && text.chars().next().is_some_and(char::is_uppercase)
            && !inside.contains(". ")
            && !inside.contains("! ")
            && !inside.contains("? ")
    }

    #[test]
    fn oauth_error_display_is_one_sentence_per_variant() {
        let all = every_variant();
        let numbers: Vec<usize> = all.iter().map(number).collect();
        assert_eq!(numbers, (0..17).collect::<Vec<_>>(), "a variant is missing");
        let texts: Vec<String> = all.iter().map(ToString::to_string).collect();
        for (e, text) in all.iter().zip(&texts) {
            assert!(is_one_sentence(text), "{e:?}: {text}");
            // Each variant has its own sentence.
            assert_eq!(
                texts.iter().filter(|other| *other == text).count(),
                1,
                "{text}"
            );
        }
        // The sentence check can fail.
        assert!(!is_one_sentence("One. Two."));
        assert!(!is_one_sentence("No full stop"));
        assert!(!is_one_sentence("Two\nlines."));
        assert!(!is_one_sentence("no capital."));
        // The words a variant carries are in its sentence.
        assert_eq!(
            texts[3],
            "The sign-in was refused on the sign-in page (the user said no)."
        );
        assert_eq!(
            texts[9],
            "The sign-in server answered with an error (HTTP 400, invalid_scope: scope x is \
             not known)."
        );
        assert_eq!(
            texts[10],
            "The sign-in server could not be reached: the connection was reset."
        );
        assert_eq!(
            texts[13],
            "Not signed in to work: Preferences, AI providers, Sign in."
        );
        assert!(texts[15].contains("ai.provider.signin id=work"));
        assert_eq!(
            texts[16],
            "The sign-in could not be started on this computer: no port could be opened."
        );
        // The address of a browser that did not open stays out of the
        // sentence and its hint out of the debug text.
        assert!(!texts[2].contains("http"));
        let debug = format!("{:?}", all[2]);
        assert!(debug.contains("client_id=app-1"), "{debug}");
        assert!(!debug.contains("HINT.JWT"), "{debug}");
    }

    #[test]
    fn oauth_error_sentences_survive_a_servers_words() {
        // No words at all: still a sentence, without empty brackets.
        for e in [
            OAuthError::Denied(String::new()),
            OAuthError::InvalidGrant(String::new()),
            OAuthError::InvalidClient("  ".to_owned()),
            OAuthError::Server {
                status: 502,
                error: None,
                description: None,
            },
            OAuthError::Server {
                status: 0,
                error: None,
                description: None,
            },
            OAuthError::Network(String::new()),
            OAuthError::Discovery(String::new()),
            OAuthError::IdToken(String::new()),
            OAuthError::NotSignedIn(String::new()),
            OAuthError::Store(String::new()),
            OAuthError::Local(String::new()),
        ] {
            let text = e.to_string();
            assert!(is_one_sentence(&text), "{text}");
            assert!(!text.contains("()") && !text.contains(": ."), "{text}");
        }
        assert_eq!(
            OAuthError::Server {
                status: 502,
                error: None,
                description: None,
            }
            .to_string(),
            "The sign-in server answered with an error (HTTP 502)."
        );
        // Words over several lines, with a full stop, a tab and a very long
        // tail: the first line only, cut, one full stop.
        let long = format!(
            "\r\nAADSTS-style code: the grant\tis gone.\r\nTrace: {}\r\n",
            "x".repeat(500)
        );
        assert_eq!(
            OAuthError::InvalidGrant(long).to_string(),
            "The sign-in server no longer accepts this sign-in (AADSTS-style code: the \
             grant is gone): sign in again."
        );
        let text = OAuthError::Network("y".repeat(1000)).to_string();
        assert!(text.ends_with(" [...]."), "{text}");
        assert!(text.len() < 300, "{}", text.len());
        assert_eq!(one_line("  first.  \nsecond", 80), "first");
        assert_eq!(one_line("abcdef", 3), "abc [...]");
        assert_eq!(one_line("", 3), "");
    }

    #[test]
    fn oauth_error_sentences_stay_one_when_the_server_writes_several() {
        // Entra's shape: several sentences on one line. Only the first is
        // kept, and the cut is marked.
        let words = "AADSTS90014: The required field 'code' is missing. Trace ID: abc \
                     Correlation ID: def";
        let e = OAuthError::Server {
            status: 400,
            error: Some("invalid_request".to_owned()),
            description: Some(words.to_owned()),
        };
        assert_eq!(
            e.to_string(),
            "The sign-in server answered with an error (HTTP 400, invalid_request: \
             AADSTS90014: The required field 'code' is missing [...])."
        );
        // Every variant that carries words, with sentences ending in `.`,
        // `!` and `?`, still gives one sentence (and so does `what_to_do`).
        for words in [
            "First one. Second one.",
            "Stop! Then more",
            "Why? Because.",
            "One.\tTab after the end",
        ] {
            for e in [
                OAuthError::Denied(words.to_owned()),
                OAuthError::InvalidGrant(words.to_owned()),
                OAuthError::InvalidClient(words.to_owned()),
                OAuthError::Server {
                    status: 400,
                    error: Some(words.to_owned()),
                    description: Some(words.to_owned()),
                },
                OAuthError::Network(words.to_owned()),
                OAuthError::Discovery(words.to_owned()),
                OAuthError::IdToken(words.to_owned()),
                OAuthError::NotSignedIn(words.to_owned()),
                OAuthError::Store(words.to_owned()),
                OAuthError::Local(words.to_owned()),
            ] {
                let text = e.to_string();
                assert!(is_one_sentence(&text), "{words:?}: {text}");
                assert!(text.contains("[...]"), "{words:?}: {text}");
                for o in [entra(), oidc()] {
                    let text = e.what_to_do("work", &o);
                    assert!(is_one_sentence(&text), "{words:?}: {text}");
                }
            }
        }
        // A mark not followed by white space is no sentence end.
        assert_eq!(one_line("v1.2 of the issuer", 80), "v1.2 of the issuer");
        assert_eq!(one_line("Why?", 80), "Why?");
        assert_eq!(one_line("a. b", 80), "a [...]");
        // Nothing before the first end: no words, so the fallback shows.
        assert_eq!(one_line(". b", 80), "");
        assert_eq!(
            OAuthError::Network(". b".to_owned()).to_string(),
            "The sign-in server could not be reached: no answer."
        );
    }

    fn entra() -> OAuth {
        OAuth {
            profile: Profile::Entra {
                tenant: "organizations".to_owned(),
            },
            client_id: "11111111-2222-3333-4444-555555555555".to_owned(),
            scopes: vec!["openid".to_owned(), "offline_access".to_owned()],
            resource: None,
            endpoints: Endpoints::Fixed {
                authorize: "https://login.example/authorize".to_owned(),
                token: "https://login.example/token".to_owned(),
                device: Some("https://login.example/devicecode".to_owned()),
                revoke: None,
                issuer: None,
                jwks: None,
                iss_param: false,
            },
            redirect: Redirect {
                host: LoopHost::Localhost,
                path: String::new(),
                preferred_port: 0,
            },
            place: KeyPlace::Bearer,
            device: true,
        }
    }

    fn oidc() -> OAuth {
        OAuth {
            profile: Profile::Oidc,
            client_id: "station-app".to_owned(),
            scopes: vec!["openid".to_owned()],
            resource: None,
            endpoints: Endpoints::Discover {
                issuer: "https://sso.example/realm".to_owned(),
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
    fn what_to_do_adds_what_the_provider_settings_know() {
        // Entra: the registration, by client and tenant, and the two
        // settings to change.
        let text =
            OAuthError::InvalidClient("AADSTS7000218".to_owned()).what_to_do("work", &entra());
        assert_eq!(
            text,
            "The app registration (client 11111111-2222-3333-4444-555555555555, tenant \
             organizations) refuses this sign-in (AADSTS7000218): in the Entra admin \
             center, App registrations, Authentication, add the platform Mobile and desktop \
             applications with http://localhost, and for a code sign-in set Allow public \
             client flows to Yes."
        );
        // Any other server: the client id and the redirect address it has
        // to allow.
        let text = OAuthError::InvalidClient(String::new()).what_to_do("gateway", &oidc());
        assert_eq!(
            text,
            "The sign-in server does not accept client station-app of provider gateway: \
             check the client id, and that the application is registered there as a public \
             client (no client secret) with the redirect address http://127.0.0.1/callback \
             on any port."
        );
        // The address to open by hand, whole and last.
        let url = "https://auth.example/authorize?client_id=app-1&state=s";
        assert_eq!(
            OAuthError::Browser(url.to_owned()).what_to_do("work", &entra()),
            format!("The browser did not open: open this address yourself: {url}")
        );
        // Signing in again names the provider and the command.
        for e in [
            OAuthError::TimedOut,
            OAuthError::StateMismatch,
            OAuthError::Expired,
            OAuthError::InvalidGrant("gone".to_owned()),
            OAuthError::RefreshEnded {
                provider: "work".to_owned(),
            },
        ] {
            let text = e.what_to_do("work", &entra());
            assert!(text.contains("ai.provider.signin id=work"), "{text}");
            assert!(is_one_sentence(&text), "{text}");
        }
        // Settings read from an issuer: the issuer to check.
        assert_eq!(
            OAuthError::Discovery("HTTP 404".to_owned()).what_to_do("gateway", &oidc()),
            "The sign-in server's settings could not be used (HTTP 404): check the issuer \
             address https://sso.example/realm of provider gateway."
        );
        // Everything else is the plain sentence (also the settings error of
        // a provider whose endpoints are given one by one, like this one).
        for e in every_variant() {
            let plain = matches!(
                e,
                OAuthError::Cancelled
                    | OAuthError::Denied(_)
                    | OAuthError::IssuerMismatch
                    | OAuthError::Server { .. }
                    | OAuthError::Network(_)
                    | OAuthError::Discovery(_)
                    | OAuthError::IdToken(_)
                    | OAuthError::NotSignedIn(_)
                    | OAuthError::Store(_)
                    | OAuthError::RefreshEnded { .. }
                    | OAuthError::Local(_)
            );
            assert_eq!(
                e.what_to_do("work", &entra()) == e.to_string(),
                plain,
                "{e:?}"
            );
        }
    }

    #[test]
    fn a_request_without_an_answer_becomes_cancelled_or_network() {
        assert_eq!(
            OAuthError::from(HttpError::Cancelled),
            OAuthError::Cancelled
        );
        assert_eq!(
            OAuthError::from(HttpError::Io("the connection was reset".to_owned())),
            OAuthError::Network("the connection was reset".to_owned())
        );
        assert_eq!(
            OAuthError::from(HttpError::BadUrl("nonsense".to_owned())),
            OAuthError::Network("cannot read the address nonsense".to_owned())
        );
    }

    #[test]
    fn loop_hosts_are_written_as_the_redirect_address_needs_them() {
        assert_eq!(LoopHost::Ip4.name(), "127.0.0.1");
        assert_eq!(LoopHost::Localhost.name(), "localhost");
    }
}
