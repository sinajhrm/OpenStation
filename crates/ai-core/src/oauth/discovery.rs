//! A sign-in server's published settings: OpenID Connect Discovery 1.0,
//! and RFC 8414 (OAuth 2.0 Authorization Server Metadata) when the first is
//! not there.
//!
//! - OpenID Connect Discovery §4: "If the Issuer value contains a path
//!   component, any terminating / MUST be removed before appending
//!   /.well-known/openid-configuration." §4.3: "The issuer value returned
//!   MUST be identical to the Issuer URL that was used as the prefix to
//!   /.well-known/openid-configuration".
//! - RFC 8414 §3.1: "any terminating "/" MUST be removed before inserting
//!   "/.well-known/" and the well-known URI suffix between the host
//!   component and the path component" (issuer `https://example.com/issuer1`
//!   gives `/.well-known/oauth-authorization-server/issuer1`). §3.2: "A
//!   successful response MUST use the 200 OK HTTP status code". §3.3: "The
//!   "issuer" value returned MUST be identical to the authorization server's
//!   issuer identifier value into which the well-known URI string was
//!   inserted".
//! - RFC 8414 §2: `code_challenge_methods_supported`, "If omitted, the
//!   authorization server does not support PKCE". A real server (Microsoft
//!   Entra ID) supports S256 without listing it, so only a list that is
//!   there and lacks `S256` stops a sign-in.
//! - RFC 9207 §3: `authorization_response_iss_parameter_supported`, "If
//!   omitted, the default value is false."

use super::{OAuthError, Pkce, one_line, request};
use crate::http::{self, Transport, Url};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

/// What a sign-in needs from a server's published settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    /// The server's own name for itself; equal to the issuer asked.
    pub issuer: String,
    /// Where the browser is sent to sign in.
    pub authorization_endpoint: String,
    /// Where a code or a refresh token is exchanged.
    pub token_endpoint: String,
    /// Where a sign-in with a device code starts (RFC 8628 §4).
    pub device_authorization_endpoint: Option<String>,
    /// Where a sign-in is ended on the server (RFC 7009).
    pub revocation_endpoint: Option<String>,
    /// Where the keys that sign identity tokens are published.
    pub jwks_uri: Option<String>,
    /// The PKCE methods listed; `None` when the settings list none.
    pub code_challenge_methods: Option<Vec<String>>,
    /// The server names itself in its answer to the browser (RFC 9207).
    pub iss_param: bool,
}

impl Metadata {
    /// Whether a PKCE sign-in with S256 may go ahead: refused only when the
    /// settings list PKCE methods and S256 is not among them.
    ///
    /// # Errors
    /// [`OAuthError::Discovery`] that says the server does not offer S256.
    pub fn check_s256(&self) -> Result<(), OAuthError> {
        match &self.code_challenge_methods {
            Some(methods) if !methods.iter().any(|m| m == Pkce::METHOD) => Err(
                OAuthError::Discovery("this server does not offer PKCE with S256".to_owned()),
            ),
            _ => Ok(()),
        }
    }
}

/// The issuer without one terminating `/`, when it has a path (`/`
/// included).
fn trimmed(issuer: &str) -> &str {
    issuer.strip_suffix('/').unwrap_or(issuer)
}

/// The OpenID Connect address of the settings:
/// `<issuer>/.well-known/openid-configuration`.
#[must_use]
pub fn oidc_url(issuer: &str) -> String {
    format!("{}/.well-known/openid-configuration", trimmed(issuer))
}

/// The RFC 8414 address of the settings: the well-known part inserted
/// between the host and the issuer's path. `None` when the issuer is not an
/// `http(s)://` address.
#[must_use]
pub fn rfc8414_url(issuer: &str) -> Option<String> {
    let issuer = trimmed(issuer);
    let scheme_end = issuer.find("://")? + 3;
    let after = &issuer[scheme_end..];
    let (authority, path) = match after.find('/') {
        Some(i) => after.split_at(i),
        None => (after, ""),
    };
    if authority.is_empty() {
        return None;
    }
    Some(format!(
        "{}{authority}/.well-known/oauth-authorization-server{path}",
        &issuer[..scheme_end]
    ))
}

/// The host of `u` is this computer: `localhost`, or a loopback address
/// written as one (`127.x.y.z`, `::1`). Stricter than [`Url::is_local`],
/// which takes any host that starts with `127.` (a name such as
/// `127.example.com` among them).
pub(crate) fn on_this_computer(u: &Url) -> bool {
    u.host.eq_ignore_ascii_case("localhost")
        || u.host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|a| a.is_loopback())
}

/// `url` may carry a sign-in's secrets: an `https://` address, or an
/// `http://` one on this computer ([`on_this_computer`]).
// OpenStation's rule, not quoted from a specification: a sign-in never sends
// a code or a token over plain HTTP to another computer, and never reads the
// addresses it sends them to over plain HTTP from another computer either.
#[must_use]
pub fn may_carry_secrets(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| u.secure || on_this_computer(&u))
}

/// An endpoint a server named: an `https://` address, or an `http://` one
/// on this computer ([`may_carry_secrets`]).
fn endpoint(json: &Value, name: &str, required: bool) -> Result<Option<String>, OAuthError> {
    let Some(text) = json
        .get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        return if required {
            Err(OAuthError::Discovery(format!("they name no {name}")))
        } else {
            Ok(None)
        };
    };
    if may_carry_secrets(text) {
        Ok(Some(text.to_owned()))
    } else {
        Err(OAuthError::Discovery(format!(
            "their {name} is not an https:// address"
        )))
    }
}

/// Read a settings document fetched for `issuer`.
///
/// # Errors
/// [`OAuthError::Discovery`] when it is not a JSON object, names another
/// issuer, or lacks the authorization or token endpoint (both required for
/// a code sign-in, RFC 8414 §2).
pub fn from_json(body: &[u8], issuer: &str) -> Result<Metadata, OAuthError> {
    let json: Value = serde_json::from_slice(body)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| OAuthError::Discovery("they are not a JSON object".to_owned()))?;
    let named = json
        .get("issuer")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if named != issuer {
        return Err(OAuthError::Discovery(format!(
            "they name the issuer {}, not {issuer}",
            if named.is_empty() {
                "nobody".to_owned()
            } else {
                one_line(named, 120)
            }
        )));
    }
    let required = |name| endpoint(&json, name, true).map(Option::unwrap_or_default);
    Ok(Metadata {
        issuer: issuer.to_owned(),
        authorization_endpoint: required("authorization_endpoint")?,
        token_endpoint: required("token_endpoint")?,
        device_authorization_endpoint: endpoint(&json, "device_authorization_endpoint", false)?,
        revocation_endpoint: endpoint(&json, "revocation_endpoint", false)?,
        jwks_uri: endpoint(&json, "jwks_uri", false)?,
        code_challenge_methods: json
            .get("code_challenge_methods_supported")
            .and_then(Value::as_array)
            .map(|all| {
                all.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            }),
        iss_param: json
            .get("authorization_response_iss_parameter_supported")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

/// Fetch and read the settings of `issuer`: the OpenID Connect address
/// first and, when it answers 404, the RFC 8414 one.
///
/// # Errors
/// [`OAuthError::Cancelled`], [`OAuthError::Network`] when the server
/// cannot be reached, [`OAuthError::Discovery`] for an issuer that is
/// neither `https://` nor on this computer (settings read in clear text
/// could be rewritten on the way), an answer that is not 200 or settings
/// that cannot be used.
pub fn discover(
    t: &dyn Transport,
    issuer: &str,
    cancel: &AtomicBool,
) -> Result<Metadata, OAuthError> {
    let host = Url::parse(issuer)
        .map_err(|_| {
            OAuthError::Discovery(format!(
                "the issuer {} is not an address",
                one_line(issuer, 120)
            ))
        })?
        .host;
    if !may_carry_secrets(issuer) {
        return Err(OAuthError::Discovery(format!(
            "the issuer {} is not an https:// address",
            one_line(issuer, 120)
        )));
    }
    let (head, body) = http::fetch(t, &request::get(&oidc_url(issuer)), cancel)?;
    let (head, body) = if head.status == 404 {
        let Some(url) = rfc8414_url(issuer) else {
            return Err(OAuthError::Discovery(format!("HTTP 404 from {host}")));
        };
        let (head, body) = http::fetch(t, &request::get(&url), cancel)?;
        if head.status == 404 {
            return Err(OAuthError::Discovery(format!(
                "{host} publishes them at neither well-known address (HTTP 404)"
            )));
        }
        (head, body)
    } else {
        (head, body)
    };
    if head.status != 200 {
        return Err(OAuthError::Discovery(format!(
            "HTTP {} from {host}",
            head.status
        )));
    }
    from_json(&body, issuer)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn well_known_addresses_follow_both_specifications() {
        assert_eq!(
            oidc_url("https://auth.example"),
            "https://auth.example/.well-known/openid-configuration"
        );
        assert_eq!(
            oidc_url("https://sso.example/realm/"),
            "https://sso.example/realm/.well-known/openid-configuration"
        );
        // RFC 8414 §3.1's example.
        assert_eq!(
            rfc8414_url("https://example.com/issuer1").unwrap(),
            "https://example.com/.well-known/oauth-authorization-server/issuer1"
        );
        assert_eq!(
            rfc8414_url("https://example.com/issuer1/").unwrap(),
            "https://example.com/.well-known/oauth-authorization-server/issuer1"
        );
        assert_eq!(
            rfc8414_url("http://127.0.0.1:5000").unwrap(),
            "http://127.0.0.1:5000/.well-known/oauth-authorization-server"
        );
        assert_eq!(rfc8414_url("not an address"), None);
        assert_eq!(rfc8414_url("https://"), None);
    }

    #[test]
    fn settings_are_read_and_checked() {
        let doc = br#"{
            "issuer": "https://auth.example",
            "authorization_endpoint": "https://auth.example/authorize",
            "token_endpoint": "https://auth.example/token",
            "revocation_endpoint": "https://auth.example/revoke",
            "jwks_uri": "https://auth.example/jwks.json",
            "code_challenge_methods_supported": ["S256"],
            "authorization_response_iss_parameter_supported": true
        }"#;
        let m = from_json(doc, "https://auth.example").unwrap();
        assert_eq!(m.token_endpoint, "https://auth.example/token");
        assert_eq!(
            m.revocation_endpoint.as_deref(),
            Some("https://auth.example/revoke")
        );
        assert_eq!(m.device_authorization_endpoint, None);
        assert!(m.iss_param);
        assert_eq!(m.check_s256(), Ok(()));
        // Another issuer, even by a trailing slash, is refused.
        assert!(matches!(
            from_json(doc, "https://auth.example/"),
            Err(OAuthError::Discovery(_))
        ));
        // A missing token endpoint, a plain-HTTP endpoint elsewhere, not JSON.
        for (body, why) in [
            (
                &br#"{"issuer":"https://a.example","authorization_endpoint":"https://a.example/x"}"#[..],
                "they name no token_endpoint",
            ),
            (
                br#"{"issuer":"https://a.example","authorization_endpoint":"http://a.example/x","token_endpoint":"https://a.example/t"}"#,
                "their authorization_endpoint is not an https:// address",
            ),
            (b"<html>", "they are not a JSON object"),
        ] {
            assert_eq!(
                from_json(body, "https://a.example"),
                Err(OAuthError::Discovery(why.to_owned()))
            );
        }
        // PKCE methods: a list without S256 stops; no list, or a list with
        // it, goes ahead; `iss` support defaults to false.
        let m = from_json(
            br#"{"issuer":"https://a.example","authorization_endpoint":"https://a.example/x",
                 "token_endpoint":"https://a.example/t","code_challenge_methods_supported":["plain"]}"#,
            "https://a.example",
        )
        .unwrap();
        assert!(!m.iss_param);
        assert_eq!(
            m.check_s256(),
            Err(OAuthError::Discovery(
                "this server does not offer PKCE with S256".to_owned()
            ))
        );
        let none = Metadata {
            code_challenge_methods: None,
            ..m.clone()
        };
        assert_eq!(none.check_s256(), Ok(()));
    }

    #[test]
    fn secrets_go_only_over_https_or_to_this_computer() {
        for url in [
            "https://auth.example/token",
            "https://127.example.com/token",
            "http://127.0.0.1:5000/token",
            "http://127.0.0.2/token",
            "http://localhost/token",
            "http://LocalHost:80/token",
            "http://[::1]:9/token",
        ] {
            assert!(may_carry_secrets(url), "{url}");
        }
        for url in [
            "http://auth.example/token",
            // Names that start like a loopback address are other computers.
            "http://127.evil.example/token",
            "http://127.0.0.1.evil.example/token",
            "http://127.0.0.1@evil.example/token",
            "http://localhost.evil.example/token",
            "http://[::2]/token",
            "http://10.0.0.1/token",
            "ftp://auth.example/token",
            "not an address",
        ] {
            assert!(!may_carry_secrets(url), "{url}");
        }
        // An endpoint on a host that only starts with `127.` is refused.
        assert_eq!(
            from_json(
                br#"{"issuer":"https://a.example","authorization_endpoint":"https://a.example/x",
                     "token_endpoint":"http://127.evil.example/token"}"#,
                "https://a.example"
            ),
            Err(OAuthError::Discovery(
                "their token_endpoint is not an https:// address".to_owned()
            ))
        );
    }

    #[test]
    fn an_issuer_in_clear_text_elsewhere_is_not_asked() {
        /// A transport that must not be used.
        struct Unused;
        impl Transport for Unused {
            fn send(
                &self,
                _: &crate::http::HttpRequest,
                _: &mut dyn FnMut(&[u8]) -> bool,
                _: &AtomicBool,
            ) -> Result<crate::http::HttpHead, crate::http::HttpError> {
                Err(crate::http::HttpError::Io(
                    "the settings were asked for".to_owned(),
                ))
            }
        }
        let idle = AtomicBool::new(false);
        assert_eq!(
            discover(&Unused, "http://sso.corp.example", &idle),
            Err(OAuthError::Discovery(
                "the issuer http://sso.corp.example is not an https:// address".to_owned()
            ))
        );
        assert_eq!(
            discover(&Unused, "http://127.evil.example/realm", &idle),
            Err(OAuthError::Discovery(
                "the issuer http://127.evil.example/realm is not an https:// address".to_owned()
            ))
        );
        // An https:// issuer is asked (and here the transport fails).
        assert!(matches!(
            discover(&Unused, "https://sso.example", &idle),
            Err(OAuthError::Network(_))
        ));
    }
}
