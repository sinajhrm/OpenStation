//! What a token endpoint answers (RFC 6749 §5): the tokens of a sign-in,
//! or an error with a code.
//!
//! §5.1: `access_token` and `token_type` are required, `expires_in` is
//! recommended ("The lifetime in seconds of the access token"),
//! `refresh_token` is optional, `scope` is "OPTIONAL, if identical to the
//! scope requested by the client; otherwise, REQUIRED", and "The client
//! MUST ignore unrecognized value names in the response". §5.2: an error
//! answer has an `error` code and may have an `error_description`.

use super::{DESCRIPTION_MAX, OAuthError, one_line, request};
use crate::http::{self, Transport};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

/// The tokens of a sign-in, as a token endpoint gave them.
#[derive(Clone, PartialEq, Eq)]
pub struct TokenSet {
    /// The token a chat request carries.
    pub access_token: String,
    /// Its type as the server wrote it (`Bearer`; case does not matter).
    /// Empty when the answer had none.
    pub token_type: String,
    /// When the answer arrived (unix seconds).
    pub saved_at: u64,
    /// When the access token runs out (unix seconds): `saved_at` plus the
    /// answer's `expires_in`. `None` when the answer did not say.
    pub expires_at: Option<u64>,
    /// The token that renews the sign-in.
    pub refresh_token: Option<String>,
    /// The identity token (OpenID Connect).
    pub id_token: Option<String>,
    /// What was granted. `None` when the answer did not say, which means
    /// what was asked for (RFC 6749 §5.1).
    pub scope: Option<Vec<String>>,
    /// Not to be renewed before this time (unix seconds), where the server
    /// says so.
    pub earliest_refresh_at: Option<u64>,
}

impl std::fmt::Debug for TokenSet {
    /// The tokens themselves are not printed, only whether they are there.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let hidden = |token: &Option<String>| token.as_ref().map(|_| "<hidden>");
        f.debug_struct("TokenSet")
            .field("access_token", &"<hidden>")
            .field("token_type", &self.token_type)
            .field("saved_at", &self.saved_at)
            .field("expires_at", &self.expires_at)
            .field("refresh_token", &hidden(&self.refresh_token))
            .field("id_token", &hidden(&self.id_token))
            .field("scope", &self.scope)
            .field("earliest_refresh_at", &self.earliest_refresh_at)
            .finish()
    }
}

/// A member that is text and not empty.
pub(crate) fn text<'a>(v: &'a Value, name: &str) -> Option<&'a str> {
    v.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// A member that is a whole number of seconds: a JSON number, or the same
/// written as text. Reading the text form is this code's own leniency (the
/// RFC's example writes a number); a negative or broken value is `None`.
pub(crate) fn seconds(v: &Value, name: &str) -> Option<u64> {
    match v.get(name)? {
        Value::Number(n) => n.as_u64().or_else(|| {
            n.as_f64()
                .filter(|f| f.is_finite() && *f >= 0.0)
                .map(|f| f as u64)
        }),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// The error an answer of a token endpoint stands for (RFC 6749 §5.2).
///
/// - `invalid_grant` is [`OAuthError::InvalidGrant`]: the code or the
///   refresh token "is invalid, expired, revoked, does not match the
///   redirection URI used in the authorization request, or was issued to
///   another client".
/// - `invalid_client` and `unauthorized_client` are
///   [`OAuthError::InvalidClient`].
/// - Every other code stays in [`OAuthError::Server`] with its `error`
///   text, for the flow that knows it (`authorization_pending` and
///   `slow_down` of a device code, a provider's own codes).
///
/// The server's description is kept as one short line; the body itself is
/// never kept, so an error cannot carry a token or a whole page.
#[must_use]
pub fn token_error(status: u16, body: &[u8]) -> OAuthError {
    let json: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let description = text(&json, "error_description")
        .map(|d| one_line(d, DESCRIPTION_MAX))
        .filter(|d| !d.is_empty());
    let error = text(&json, "error")
        .map(|e| one_line(e, 80))
        .filter(|e| !e.is_empty());
    match error.as_deref() {
        Some("invalid_grant") => OAuthError::InvalidGrant(description.unwrap_or_default()),
        Some("invalid_client" | "unauthorized_client") => {
            OAuthError::InvalidClient(description.unwrap_or_default())
        }
        _ => OAuthError::Server {
            status,
            error,
            description,
        },
    }
}

/// Read the answer of a token endpoint that arrived at `now` (unix
/// seconds).
///
/// An answer is the tokens when its status is 2xx, it is a JSON object
/// without an `error` member and it holds an `access_token`. Members this
/// code does not know are ignored.
///
/// # Errors
/// Anything else, as [`token_error`] reads it. A 2xx answer without an
/// access token is an [`OAuthError::Server`] that says so.
pub fn parse_token_response(status: u16, body: &[u8], now: u64) -> Result<TokenSet, OAuthError> {
    let json: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let ok = (200..300).contains(&status);
    if !ok || json.get("error").is_some_and(|e| !e.is_null()) {
        return Err(token_error(status, body));
    }
    let Some(access_token) = text(&json, "access_token") else {
        return Err(OAuthError::Server {
            status,
            error: None,
            description: Some("the answer holds no access token".to_owned()),
        });
    };
    // ASSUMPTION: `earliest_refresh_at` (Sign in with ChatGPT) is listed in
    // OpenAI's guide without its meaning or its form. A JSON number is read
    // as unix seconds; any other form is ignored. Logged for
    // docs/decisions.md (M8 stage 3, sign-in flows).
    let earliest_refresh_at = json
        .get("earliest_refresh_at")
        .filter(|v| v.is_number())
        .and_then(|_| seconds(&json, "earliest_refresh_at"));
    Ok(TokenSet {
        access_token: access_token.to_owned(),
        token_type: text(&json, "token_type").unwrap_or_default().to_owned(),
        saved_at: now,
        expires_at: seconds(&json, "expires_in").map(|s| now.saturating_add(s)),
        refresh_token: text(&json, "refresh_token").map(str::to_owned),
        id_token: text(&json, "id_token").map(str::to_owned),
        // RFC 6749 §3.3: "a list of space-delimited, case-sensitive
        // strings".
        scope: json
            .get("scope")
            .and_then(Value::as_str)
            .map(|s| s.split_whitespace().map(str::to_owned).collect()),
        earliest_refresh_at,
    })
}

/// Ask a token endpoint: a form `POST` of `form` to `endpoint` (a code
/// exchange, a renewal, a device-code poll), and the answer read by
/// [`parse_token_response`] with `now` (unix seconds) as its arrival time.
///
/// The request is built by [`request::form`], and never carries a client
/// secret unless the caller puts one in `form`.
///
/// # Errors
/// [`OAuthError::Cancelled`] when `cancel` was set,
/// [`OAuthError::Network`] when there was no answer, and the errors of
/// [`parse_token_response`].
pub fn token_request(
    t: &dyn Transport,
    endpoint: &str,
    form: &[(&str, &str)],
    now: u64,
    cancel: &AtomicBool,
) -> Result<TokenSet, OAuthError> {
    let (head, body) = http::fetch(t, &request::form(endpoint, form), cancel)?;
    parse_token_response(head.status, &body, now)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::http::{HttpError, HttpHead};
    use std::sync::Mutex;
    use std::sync::atomic::Ordering;

    const NOW: u64 = 1_800_000_000;

    #[test]
    fn parses_rfc6749_and_entra_and_openai_shapes() {
        // RFC 6749 §5.1, the example answer as printed there.
        let rfc = br#"{
            "access_token":"2YotnFZFEjr1zCsicMWpAA",
            "token_type":"example",
            "expires_in":3600,
            "refresh_token":"tGzv3JOkF0XG5Qx2TlKWIA",
            "example_parameter":"example_value"
        }"#;
        assert_eq!(
            parse_token_response(200, rfc, NOW).unwrap(),
            TokenSet {
                access_token: "2YotnFZFEjr1zCsicMWpAA".to_owned(),
                token_type: "example".to_owned(),
                saved_at: NOW,
                expires_at: Some(NOW + 3600),
                refresh_token: Some("tGzv3JOkF0XG5Qx2TlKWIA".to_owned()),
                id_token: None,
                scope: None,
                earliest_refresh_at: None,
            }
        );

        // The members the Entra pages of the plan name (a refresh token
        // because `offline_access` was asked, an identity token because
        // `openid` was). The values are made up for this test.
        let entra = br#"{
            "token_type": "Bearer",
            "scope": "https://ai.azure.com/.default openid profile",
            "expires_in": 3599,
            "access_token": "entra-access",
            "refresh_token": "entra-refresh",
            "id_token": "entra.id.token"
        }"#;
        assert_eq!(
            parse_token_response(200, entra, NOW).unwrap(),
            TokenSet {
                access_token: "entra-access".to_owned(),
                token_type: "Bearer".to_owned(),
                saved_at: NOW,
                expires_at: Some(NOW + 3599),
                refresh_token: Some("entra-refresh".to_owned()),
                id_token: Some("entra.id.token".to_owned()),
                scope: Some(vec![
                    "https://ai.azure.com/.default".to_owned(),
                    "openid".to_owned(),
                    "profile".to_owned(),
                ]),
                earliest_refresh_at: None,
            }
        );

        // The members OpenAI's guide lists for Sign in with ChatGPT
        // ("access_token, refresh_token, id_token, token_type, expires_in,
        // scope, and earliest_refresh_at"; `expires_in: 3600`). The values
        // are made up; the form of `earliest_refresh_at` is this code's
        // assumption.
        let openai = br#"{
            "access_token": "openai-access",
            "refresh_token": "openai-refresh",
            "id_token": "openai.id.token",
            "token_type": "bearer",
            "expires_in": 3600,
            "scope": "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
            "earliest_refresh_at": 1800001800
        }"#;
        let t = parse_token_response(200, openai, NOW).unwrap();
        assert_eq!(t.access_token, "openai-access");
        assert_eq!(t.refresh_token.as_deref(), Some("openai-refresh"));
        assert_eq!(t.id_token.as_deref(), Some("openai.id.token"));
        assert_eq!(t.token_type, "bearer");
        assert_eq!(t.expires_at, Some(NOW + 3600));
        assert_eq!(t.earliest_refresh_at, Some(1_800_001_800));
        let scope = t.scope.unwrap();
        assert_eq!(scope.len(), 6);
        assert!(scope.iter().any(|s| s == "chatgpt.tokens.use.direct"));

        // `earliest_refresh_at` in any form but a number is ignored, and
        // does not stop the sign-in.
        for other in [r#""2027-01-15T08:00:00Z""#, r#""1800001800""#, "null", "{}"] {
            let body = format!(r#"{{"access_token":"a","earliest_refresh_at":{other}}}"#);
            let t = parse_token_response(200, body.as_bytes(), NOW).unwrap();
            assert_eq!(t.earliest_refresh_at, None, "{other}");
        }
    }

    #[test]
    fn missing_expires_in_is_none() {
        let t = parse_token_response(200, br#"{"access_token":"a","token_type":"Bearer"}"#, NOW)
            .unwrap();
        assert_eq!(t.expires_at, None);
        assert_eq!(t.saved_at, NOW);
        // A lifetime that is not a count of seconds is no lifetime.
        for broken in ["null", "-5", r#""soon""#, "[3600]"] {
            let body = format!(r#"{{"access_token":"a","expires_in":{broken}}}"#);
            let t = parse_token_response(200, body.as_bytes(), NOW).unwrap();
            assert_eq!(t.expires_at, None, "{broken}");
        }
        // Seconds written as text, or with a fraction, are read (leniency).
        for (written, want) in [(r#""3599""#, 3599), ("3599.7", 3599), ("0", 0)] {
            let body = format!(r#"{{"access_token":"a","expires_in":{written}}}"#);
            let t = parse_token_response(200, body.as_bytes(), NOW).unwrap();
            assert_eq!(t.expires_at, Some(NOW + want), "{written}");
        }
        // A lifetime beyond the end of time does not overflow.
        let body = format!(r#"{{"access_token":"a","expires_in":{}}}"#, u64::MAX);
        let t = parse_token_response(200, body.as_bytes(), NOW).unwrap();
        assert_eq!(t.expires_at, Some(u64::MAX));
    }

    #[test]
    fn missing_scope_is_none() {
        // Not in the answer: `None`, which means "as asked" (RFC 6749 §5.1).
        let t = parse_token_response(200, br#"{"access_token":"a"}"#, NOW).unwrap();
        assert_eq!(t.scope, None);
        // In the answer: what was granted, split at white space; an empty
        // text is a grant of nothing, not "as asked".
        let t =
            parse_token_response(200, br#"{"access_token":"a","scope":"x  y\tz"}"#, NOW).unwrap();
        assert_eq!(
            t.scope,
            Some(vec!["x".to_owned(), "y".to_owned(), "z".to_owned()])
        );
        let t = parse_token_response(200, br#"{"access_token":"a","scope":""}"#, NOW).unwrap();
        assert_eq!(t.scope, Some(Vec::new()));
        // Missing or empty optional tokens and type are `None` / empty.
        let t = parse_token_response(
            200,
            br#"{"access_token":"a","refresh_token":"","id_token":null}"#,
            NOW,
        )
        .unwrap();
        assert_eq!((t.refresh_token, t.id_token), (None, None));
        assert_eq!(t.token_type, "");
    }

    #[test]
    fn error_body_maps_invalid_grant() {
        // RFC 6749 §5.2: status 400 with an error code.
        assert_eq!(
            parse_token_response(
                400,
                br#"{"error":"invalid_grant","error_description":"The code has expired."}"#,
                NOW
            ),
            Err(OAuthError::InvalidGrant("The code has expired".to_owned()))
        );
        assert_eq!(
            parse_token_response(400, br#"{"error":"invalid_grant"}"#, NOW),
            Err(OAuthError::InvalidGrant(String::new()))
        );
        for code in ["invalid_client", "unauthorized_client"] {
            let body = format!(r#"{{"error":"{code}","error_description":"no such app"}}"#);
            assert_eq!(
                parse_token_response(401, body.as_bytes(), NOW),
                Err(OAuthError::InvalidClient("no such app".to_owned())),
                "{code}"
            );
        }
        // Every other code keeps its text for the flow that knows it.
        for code in [
            "invalid_request",
            "unsupported_grant_type",
            "invalid_scope",
            "authorization_pending",
            "slow_down",
            "expired_token",
            "access_denied",
        ] {
            let body = format!(r#"{{"error":"{code}"}}"#);
            assert_eq!(
                parse_token_response(400, body.as_bytes(), NOW),
                Err(OAuthError::Server {
                    status: 400,
                    error: Some(code.to_owned()),
                    description: None,
                }),
                "{code}"
            );
        }
        // An error member wins over a 200 status and over tokens beside it.
        assert_eq!(
            parse_token_response(200, br#"{"error":"invalid_grant","access_token":"a"}"#, NOW),
            Err(OAuthError::InvalidGrant(String::new()))
        );
        // An error member that is null is no error.
        assert_eq!(
            parse_token_response(200, br#"{"error":null,"access_token":"a"}"#, NOW)
                .unwrap()
                .access_token,
            "a"
        );
        // An error status wins over tokens in the body.
        assert_eq!(
            parse_token_response(500, br#"{"access_token":"a"}"#, NOW),
            Err(OAuthError::Server {
                status: 500,
                error: None,
                description: None,
            })
        );
        // A body that is not JSON (a proxy's page) is not shown or kept.
        let page = b"<html><body>Bad gateway SECRET-IN-PAGE</body></html>";
        let e = parse_token_response(502, page, NOW).unwrap_err();
        assert_eq!(
            e,
            OAuthError::Server {
                status: 502,
                error: None,
                description: None,
            }
        );
        assert_eq!(
            e.to_string(),
            "The sign-in server answered with an error (HTTP 502)."
        );
        // A long description over several lines is kept as one short line.
        let body = serde_json::json!({
            "error": "invalid_grant",
            "error_description": format!("First line.\r\nTrace: {}", "x".repeat(5000)),
        });
        assert_eq!(
            parse_token_response(400, body.to_string().as_bytes(), NOW),
            Err(OAuthError::InvalidGrant("First line".to_owned()))
        );
        // 200 without an access token: an error that says so.
        for body in [
            &br#"{"token_type":"Bearer"}"#[..],
            b"{}",
            b"",
            b"[1]",
            b"\"a\"",
        ] {
            assert_eq!(
                parse_token_response(200, body, NOW),
                Err(OAuthError::Server {
                    status: 200,
                    error: None,
                    description: Some("the answer holds no access token".to_owned()),
                })
            );
        }
    }

    /// A transport that keeps the request and gives one fixed answer.
    struct Canned {
        status: u16,
        body: &'static [u8],
        seen: Mutex<Vec<crate::http::HttpRequest>>,
    }

    impl Canned {
        fn new(status: u16, body: &'static [u8]) -> Self {
            Self {
                status,
                body,
                seen: Mutex::new(Vec::new()),
            }
        }
    }

    impl Transport for Canned {
        fn send(
            &self,
            req: &crate::http::HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            cancel: &AtomicBool,
        ) -> Result<HttpHead, HttpError> {
            self.seen.lock().unwrap().push(req.clone());
            if cancel.load(Ordering::Relaxed) {
                return Err(HttpError::Cancelled);
            }
            if self.status == 0 {
                return Err(HttpError::Io("the connection was reset".to_owned()));
            }
            // In two pieces, as a network delivers it.
            let (a, b) = self.body.split_at(self.body.len() / 2);
            if !sink(a) || !sink(b) {
                return Err(HttpError::Cancelled);
            }
            Ok(HttpHead {
                status: self.status,
                headers: Vec::new(),
            })
        }
    }

    #[test]
    fn token_request_posts_the_form_and_reads_the_answer() {
        let idle = AtomicBool::new(false);
        let form = [
            ("grant_type", "authorization_code"),
            ("code", "c/1"),
            ("redirect_uri", "http://127.0.0.1:1455/auth/callback"),
            ("client_id", "app-1"),
            ("code_verifier", "v"),
        ];
        let t = Canned::new(
            200,
            br#"{"access_token":"at","token_type":"Bearer","expires_in":60}"#,
        );
        let tokens = token_request(&t, "https://auth.example/token", &form, NOW, &idle).unwrap();
        assert_eq!(tokens.access_token, "at");
        assert_eq!(tokens.expires_at, Some(NOW + 60));
        // What went out: one form POST that asks for JSON, with exactly
        // the pairs given and nothing added (no client secret).
        let seen = t.seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].url, "https://auth.example/token");
        assert_eq!(
            seen[0].headers,
            [
                (
                    "Content-Type".to_owned(),
                    "application/x-www-form-urlencoded".to_owned()
                ),
                ("Accept".to_owned(), "application/json".to_owned()),
            ]
        );
        assert_eq!(
            http::parse_query(std::str::from_utf8(&seen[0].body).unwrap()),
            form.map(|(k, v)| (k.to_owned(), v.to_owned()))
        );
        drop(seen);

        // An error answer, no answer, and a stop.
        let t = Canned::new(400, br#"{"error":"invalid_grant"}"#);
        assert_eq!(
            token_request(&t, "https://auth.example/token", &form, NOW, &idle),
            Err(OAuthError::InvalidGrant(String::new()))
        );
        let t = Canned::new(0, b"");
        assert_eq!(
            token_request(&t, "https://auth.example/token", &form, NOW, &idle),
            Err(OAuthError::Network("the connection was reset".to_owned()))
        );
        let t = Canned::new(200, br#"{"access_token":"at"}"#);
        let stopped = AtomicBool::new(true);
        assert_eq!(
            token_request(&t, "https://auth.example/token", &form, NOW, &stopped),
            Err(OAuthError::Cancelled)
        );
    }

    #[test]
    fn debug_text_hides_the_tokens() {
        let t = parse_token_response(
            200,
            br#"{"access_token":"SECRET-AT","refresh_token":"SECRET-RT","id_token":"SECRET-ID",
                "token_type":"Bearer","expires_in":60,"scope":"openid"}"#,
            NOW,
        )
        .unwrap();
        let text = format!("{t:?}");
        assert!(!text.contains("SECRET"), "{text}");
        assert!(text.contains("Bearer") && text.contains("openid"), "{text}");
    }
}
