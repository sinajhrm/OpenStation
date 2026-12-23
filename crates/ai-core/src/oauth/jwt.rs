//! The claims of an identity token (a JWT, RFC 7519) and the checks OpenID
//! Connect Core §3.1.3.7 asks of them.
//!
//! **Nothing here checks the token's signature.** OpenID Connect Core
//! §3.1.3.7 step 6: "If the ID Token is received via direct communication
//! between the Client and the Token Endpoint (which it is in this flow),
//! the TLS server validation MAY be used to validate the issuer in place
//! of checking the token signature." So these functions are only for a
//! token that came straight from the token endpoint over HTTPS. Where a
//! provider asks for the signature check as well, it is a separate step on
//! top of these.
//!
//! The checks, with the step of §3.1.3.7 they come from:
//! - step 2: the issuer "MUST exactly match the value of the iss (issuer)
//!   Claim";
//! - step 3: "The ID Token MUST be rejected if the ID Token does not list
//!   the Client as a valid audience";
//! - step 9: "The current time MUST be before the time represented by the
//!   exp Claim";
//! - step 11: "If a nonce value was sent in the Authentication Request, a
//!   nonce Claim MUST be present and its value checked".

use super::{OAuthError, one_line};
use crate::crypto::b64url_decode;
use serde_json::Value;

/// How long after its `exp` time a token is still accepted (seconds), for
/// clocks that do not agree. An OpenStation choice; RFC 7519 §4.1.4 allows
/// "some small leeway, usually no more than a few minutes".
pub const CLOCK_LEEWAY_S: u64 = 60;

fn refused(why: impl Into<String>) -> OAuthError {
    OAuthError::IdToken(why.into())
}

/// The claims of an identity token: the JSON object in its middle part.
/// The signature is not checked (see the top of this file).
///
/// A JWT in its compact form is three base64url parts joined by `.`:
/// header, claims, signature (RFC 7519 §3, RFC 7515 §7.1).
///
/// # Errors
/// [`OAuthError::IdToken`] when the text is not such a token.
pub fn claims(id_token: &str) -> Result<Value, OAuthError> {
    let mut parts = id_token.split('.');
    let (Some(_header), Some(payload), Some(_signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(refused("it is not made of three parts"));
    };
    let bytes =
        b64url_decode(payload).ok_or_else(|| refused("its claims are not base64url text"))?;
    let claims: Value =
        serde_json::from_slice(&bytes).map_err(|_| refused("its claims are not JSON"))?;
    if !claims.is_object() {
        return Err(refused("its claims are not a JSON object"));
    }
    Ok(claims)
}

/// Check an identity token that came straight from the token endpoint, and
/// give its claims.
///
/// - `expected_issuer`: the issuer the token has to name, exactly; `None`
///   skips the check (for a server whose published issuer is a template).
/// - `client_id`: has to be the audience, or one of the audiences.
/// - `nonce`: the value sent with the sign-in; `None` when none was sent
///   (then a `nonce` claim in the token is not looked at).
/// - `now`: the time (unix seconds). The token is accepted until
///   [`CLOCK_LEEWAY_S`] after its `exp`.
///
/// The signature is not checked (see the top of this file).
///
/// # Errors
/// [`OAuthError::IdToken`] with the claim that failed.
pub fn check_claims(
    id_token: &str,
    expected_issuer: Option<&str>,
    client_id: &str,
    nonce: Option<&str>,
    now: u64,
) -> Result<Value, OAuthError> {
    let claims = claims(id_token)?;

    if let Some(expected) = expected_issuer {
        match claims.get("iss").and_then(Value::as_str) {
            Some(iss) if iss == expected => {}
            Some(iss) => {
                return Err(refused(format!(
                    "it was issued by {}, not by {expected} (iss)",
                    one_line(iss, 120)
                )));
            }
            None => return Err(refused("it does not say who issued it (iss)")),
        }
    }

    // RFC 7519 §4.1.3: "In the general case, the "aud" value is an array of
    // case-sensitive strings ... In the special case when the JWT has one
    // audience, the "aud" value MAY be a single case-sensitive string".
    let listed = !client_id.is_empty()
        && match claims.get("aud") {
            Some(Value::String(aud)) => aud == client_id,
            Some(Value::Array(all)) => all.iter().any(|aud| aud.as_str() == Some(client_id)),
            _ => false,
        };
    if !listed {
        return Err(refused("it is not meant for this application (aud)"));
    }

    // RFC 7519 §2: a NumericDate is "A JSON numeric value representing the
    // number of seconds from 1970-01-01T00:00:00Z UTC".
    let Some(exp) = claims.get("exp").and_then(Value::as_f64) else {
        return Err(refused("it does not say when it runs out (exp)"));
    };
    if exp + CLOCK_LEEWAY_S as f64 <= now as f64 {
        return Err(refused("it has run out (exp)"));
    }

    if let Some(sent) = nonce {
        match claims.get("nonce").and_then(Value::as_str) {
            Some(got) if got == sent => {}
            Some(_) => return Err(refused("it belongs to another sign-in (nonce)")),
            None => return Err(refused("it does not name this sign-in (nonce)")),
        }
    }

    Ok(claims)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::crypto::b64url_encode;
    use serde_json::json;

    const ISSUER: &str = "https://sso.example/realm";
    const CLIENT: &str = "station-app";
    const NONCE: &str = "n-0S6_WzA2Mj";
    const NOW: u64 = 1_800_000_000;

    /// An unsigned token with these claims (`alg` none, an empty
    /// signature): what the checks here read is only the middle part.
    fn token(claims: &Value) -> String {
        format!(
            "{}.{}.",
            b64url_encode(br#"{"alg":"none"}"#),
            b64url_encode(claims.to_string().as_bytes())
        )
    }

    /// Claims every check accepts.
    fn good() -> Value {
        json!({
            "iss": ISSUER,
            "sub": "user-1",
            "aud": CLIENT,
            "exp": NOW + 300,
            "iat": NOW - 5,
            "nonce": NONCE,
            "email": "test@example.invalid",
        })
    }

    /// The good claims with one member replaced (`null` takes it out).
    fn with(name: &str, value: Value) -> Value {
        let mut claims = good();
        let object = claims.as_object_mut().unwrap();
        if value.is_null() {
            object.remove(name);
        } else {
            object.insert(name.to_owned(), value);
        }
        claims
    }

    fn check(claims: &Value) -> Result<Value, OAuthError> {
        check_claims(&token(claims), Some(ISSUER), CLIENT, Some(NONCE), NOW)
    }

    fn refusal(claims: &Value) -> String {
        match check(claims) {
            Err(OAuthError::IdToken(why)) => why,
            other => panic!("expected a refused token, got {other:?}"),
        }
    }

    #[test]
    fn claims_checked_iss_aud_exp_nonce() {
        // The good token passes and gives its claims.
        let claims = check(&good()).unwrap();
        assert_eq!(claims["sub"], "user-1");
        assert_eq!(claims["email"], "test@example.invalid");

        // iss: another issuer (also one that differs only by a trailing
        // slash or by case: the match is exact), not text, or missing.
        assert_eq!(
            refusal(&with("iss", json!("https://evil.example"))),
            "it was issued by https://evil.example, not by https://sso.example/realm (iss)"
        );
        assert!(refusal(&with("iss", json!("https://sso.example/realm/"))).ends_with("(iss)"));
        assert!(refusal(&with("iss", json!("https://SSO.example/realm"))).ends_with("(iss)"));
        assert_eq!(
            refusal(&with("iss", json!(7))),
            "it does not say who issued it (iss)"
        );
        assert_eq!(
            refusal(&with("iss", Value::Null)),
            "it does not say who issued it (iss)"
        );

        // aud: another application, a list without this one, not text, or
        // missing; a list with this one passes.
        for aud in [
            json!("another-app"),
            json!("station-app2"),
            json!(["another-app", "third-app"]),
            json!([]),
            json!(42),
            json!({"station-app": true}),
            Value::Null,
        ] {
            assert_eq!(
                refusal(&with("aud", aud.clone())),
                "it is not meant for this application (aud)",
                "{aud}"
            );
        }
        check(&with("aud", json!(["another-app", CLIENT]))).unwrap();
        check(&with("aud", json!([CLIENT]))).unwrap();

        // exp: run out by more than the leeway, not a number, or missing;
        // inside the leeway it still passes.
        assert_eq!(
            refusal(&with("exp", json!(NOW - CLOCK_LEEWAY_S))),
            "it has run out (exp)"
        );
        assert_eq!(
            refusal(&with("exp", json!(NOW - 3600))),
            "it has run out (exp)"
        );
        check(&with("exp", json!(NOW - CLOCK_LEEWAY_S + 1))).unwrap();
        check(&with("exp", json!(NOW))).unwrap();
        check(&with("exp", json!(NOW as f64 + 0.5))).unwrap();
        assert_eq!(
            refusal(&with("exp", json!("1800000300"))),
            "it does not say when it runs out (exp)"
        );
        assert_eq!(
            refusal(&with("exp", Value::Null)),
            "it does not say when it runs out (exp)"
        );

        // nonce: another sign-in's, not text, or missing.
        assert_eq!(
            refusal(&with("nonce", json!("other-nonce"))),
            "it belongs to another sign-in (nonce)"
        );
        assert_eq!(
            refusal(&with("nonce", json!(5))),
            "it does not name this sign-in (nonce)"
        );
        assert_eq!(
            refusal(&with("nonce", Value::Null)),
            "it does not name this sign-in (nonce)"
        );
    }

    #[test]
    fn checks_that_were_not_asked_for_are_skipped() {
        // No expected issuer (a server whose issuer is a template): any
        // issuer passes, the other checks still run.
        let other = token(&with("iss", json!("https://login.example/tenant-9/v2.0")));
        check_claims(&other, None, CLIENT, Some(NONCE), NOW).unwrap();
        assert!(check_claims(&other, None, "another-app", Some(NONCE), NOW).is_err());
        assert!(check_claims(&other, Some(ISSUER), CLIENT, Some(NONCE), NOW).is_err());
        // No nonce sent (a device-code sign-in): a token without one, or
        // with any, passes.
        let without = token(&with("nonce", Value::Null));
        check_claims(&without, Some(ISSUER), CLIENT, None, NOW).unwrap();
        check_claims(&token(&good()), Some(ISSUER), CLIENT, None, NOW).unwrap();
        assert!(check_claims(&without, Some(ISSUER), CLIENT, Some(NONCE), NOW).is_err());
        // An empty client id is never an audience.
        let empty = token(&with("aud", json!("")));
        assert!(check_claims(&empty, Some(ISSUER), "", Some(NONCE), NOW).is_err());
        // A later clock: the same token has run out.
        assert!(
            check_claims(
                &token(&good()),
                Some(ISSUER),
                CLIENT,
                Some(NONCE),
                NOW + 360
            )
            .is_err()
        );
        check_claims(
            &token(&good()),
            Some(ISSUER),
            CLIENT,
            Some(NONCE),
            NOW + 359,
        )
        .unwrap();
    }

    #[test]
    fn claims_come_from_the_middle_part_or_the_token_is_refused() {
        let t = token(&good());
        assert_eq!(claims(&t).unwrap(), good());
        // A signed token has text in its third part: read the same way.
        let signed = format!("{t}c2lnbmF0dXJl");
        assert_eq!(claims(&signed).unwrap(), good());

        let why = |text: &str| match claims(text) {
            Err(OAuthError::IdToken(why)) => why,
            other => panic!("expected a refused token, got {other:?}"),
        };
        let payload = b64url_encode(good().to_string().as_bytes());
        // Two parts, four parts, no parts.
        assert_eq!(
            why(&format!("x.{payload}")),
            "it is not made of three parts"
        );
        assert_eq!(
            why(&format!("x.{payload}.s.more")),
            "it is not made of three parts"
        );
        assert_eq!(why(""), "it is not made of three parts");
        // The middle part is not base64url, not JSON, or not an object.
        assert_eq!(why("x.not base64!.s"), "its claims are not base64url text");
        assert_eq!(
            why(&format!("x.{}.s", b64url_encode(b"plain text"))),
            "its claims are not JSON"
        );
        assert_eq!(
            why(&format!("x.{}.s", b64url_encode(b"[1,2]"))),
            "its claims are not a JSON object"
        );
        // Whatever fails, the sentence names the identity token and never
        // prints it.
        let e = claims("x.not base64!.SECRET-SIGNATURE").unwrap_err();
        assert_eq!(
            e.to_string(),
            "The identity token of the sign-in was refused: its claims are not base64url text."
        );
    }
}
