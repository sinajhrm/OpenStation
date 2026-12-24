//! The claims of an identity token (a JWT, RFC 7519) and the checks OpenID
//! Connect Core §3.1.3.7 asks of them, and the check of its signature for
//! the providers that ask for one.
//!
//! # The claims
//!
//! **[`claims`] and [`check_claims`] do not check the token's signature.**
//! OpenID Connect Core §3.1.3.7 step 6: "If the ID Token is received via
//! direct communication between the Client and the Token Endpoint (which it
//! is in this flow), the TLS server validation MAY be used to validate the
//! issuer in place of checking the token signature." So these functions are
//! only for a token that came straight from the token endpoint over HTTPS.
//!
//! The checks, with the step of §3.1.3.7 they come from:
//! - step 2: the issuer "MUST exactly match the value of the iss (issuer)
//!   Claim";
//! - step 3: "The ID Token MUST be rejected if the ID Token does not list
//!   the Client as a valid audience, or if it contains additional audiences
//!   not trusted by the Client" (OpenStation trusts only its own client id);
//! - step 5: "when an azp (authorized party) Claim is present, the Client
//!   SHOULD verify that its client_id is the Claim Value";
//! - step 9: "The current time MUST be before the time represented by the
//!   exp Claim";
//! - step 11: "If a nonce value was sent in the Authentication Request, a
//!   nonce Claim MUST be present and its value checked".
//!
//! # The signature
//!
//! [`verify_signature`] (and [`verify_rs256`], the same check on a key set
//! already at hand) is the separate step for a provider whose own
//! documentation asks the client to check the signature even though the
//! token came straight from the token endpoint. Sign in with ChatGPT does;
//! OpenAI's guide: "Verify its signature against OpenAI's published JWKS."
//! Its tokens are signed with RS256 (RSASSA-PKCS1-v1_5 using SHA-256, RFC
//! 7518 §3.3), and that is the only algorithm accepted here.
//!
//! What is checked, and from where:
//! - The token is a JWS in its compact form, and what was signed is "the
//!   initial substring of the JWS Compact Serialization representation up
//!   until but not including the second period character" (RFC 7515
//!   Appendix A.2.2): the text as it was received, never encoded again.
//! - `alg` has to be exactly `RS256` (RFC 7515 §4.1.1: "a case-sensitive
//!   ASCII string"; "MUST be present and MUST be understood and processed").
//!   A token that names `none`, a key-less algorithm, is refused before any
//!   key is asked for.
//! - `crit`: this code knows no extension, and RFC 7515 §4.1.11 says "If
//!   any of the listed extension Header Parameters are not understood and
//!   supported by the recipient, then the JWS is invalid".
//! - The key comes from the address the provider's settings give, and from
//!   nowhere else. OpenAI's guide: "Never use a key URL supplied in the
//!   token." So the `jku`, `jwk` and `x5u` members of a token's header are
//!   not read.
//! - The key is the one the token names (`kid`; RFC 7517 §4.5: "used to
//!   match a specific key ... for instance, to choose among a set of keys
//!   within a JWK Set during key rollover"). It has to be an RSA key that
//!   is not marked for another use (`use`, `key_ops`, `alg`; RFC 7517
//!   §4.2-4.4), with a modulus of 2048 to 4096 bits and the exponent 65537
//!   (see `rsa.rs`).
//! - The signature itself: RFC 8017 §8.2.2, in `rsa.rs`.
//!
//! What a key set may cost is bounded: [`JWKS_MAX_BYTES`] of text,
//! [`JWKS_MAX_KEYS`] keys, one key tried per token, and the bounds on that
//! key.

use super::discovery::may_carry_secrets;
use super::{OAuthError, one_line, request, rsa};
use crate::crypto::b64url_decode;
use crate::http::{self, Transport, Url};
use serde_json::Value;
use std::sync::atomic::AtomicBool;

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
    // Step 3 goes on: "or if it contains additional audiences not trusted
    // by the Client." OpenStation trusts no audience but its own client id
    // (no provider's documentation names another), so a list with any other
    // is refused (lead note L18; docs/decisions.md, package M8-3a5).
    if let Some(Value::Array(all)) = claims.get("aud")
        && all.iter().any(|aud| aud.as_str() != Some(client_id))
    {
        return Err(refused(
            "it is meant for other applications as well, which OpenStation does not trust (aud)",
        ));
    }
    // Step 5: "when an azp (authorized party) Claim is present, the Client
    // SHOULD verify that its client_id is the Claim Value."
    match claims.get("azp") {
        None => {}
        Some(Value::String(azp)) if azp == client_id => {}
        Some(_) => return Err(refused("it was given to another application (azp)")),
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

/// The longest key set read (1 MiB, the limit of [`http::fetch`]). A real
/// one is a few kilobytes.
pub const JWKS_MAX_BYTES: usize = http::FETCH_LIMIT;

/// The most keys a key set may hold: an OpenStation limit. A longer list
/// is refused, not cut.
pub const JWKS_MAX_KEYS: usize = 32;

/// The most characters of a key's name shown in an error.
const KID_SHOWN: usize = 60;

/// A key's name as an error shows it: in quotes, one line, cut when long.
fn quoted(kid: &str) -> String {
    format!("\"{}\"", one_line(kid, KID_SHOWN))
}

/// The parts of a token a signature check needs.
struct Signed<'a> {
    /// What was signed: the header, a period and the claims, as received.
    input: &'a str,
    /// The key the header names, if it names one.
    kid: Option<String>,
    /// The signature's octets.
    signature: Vec<u8>,
}

/// Read a token as a JWS signed with RS256.
///
/// # Errors
/// [`OAuthError::IdToken`] when it is not three parts, its header is not a
/// JSON object, its algorithm is anything but `RS256`, it asks for an
/// extension (`crit`), or its key name or signature cannot be read.
fn signed(id_token: &str) -> Result<Signed<'_>, OAuthError> {
    let mut parts = id_token.split('.');
    let (Some(header), Some(payload), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(refused("it is not made of three parts"));
    };
    let fields: Value = b64url_decode(header)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .filter(Value::is_object)
        .ok_or_else(|| refused("its header is not a JSON object in base64url text"))?;
    match fields.get("alg").and_then(Value::as_str) {
        Some("RS256") => {}
        Some("none") => {
            return Err(refused(
                "it is not signed (alg none), and this provider's tokens have to be signed \
                 with RS256",
            ));
        }
        Some(other) if !other.trim().is_empty() => {
            return Err(refused(format!(
                "it is signed with {}, and only RS256 is accepted",
                quoted(other)
            )));
        }
        _ => return Err(refused("its header names no signature algorithm (alg)")),
    }
    if fields.get("crit").is_some() {
        return Err(refused(
            "its header asks for an extension OpenStation does not know (crit)",
        ));
    }
    let kid = match fields.get("kid") {
        None => None,
        // An empty name is text, so it gets its own sentence. It is refused
        // and not read as "names no key": a token that carries the member
        // has to carry a name a key can be found by.
        Some(Value::String(kid)) if kid.is_empty() => {
            return Err(refused("the name of its key (kid) is empty"));
        }
        Some(Value::String(kid)) => Some(kid.clone()),
        Some(_) => return Err(refused("the name of its key (kid) is not text")),
    };
    let signature =
        b64url_decode(signature).ok_or_else(|| refused("its signature is not base64url text"))?;
    Ok(Signed {
        input: &id_token[..header.len() + 1 + payload.len()],
        kid,
        signature,
    })
}

/// Why a signature was not accepted.
#[derive(Debug, PartialEq, Eq)]
enum Unverified {
    /// The key set has no key with the name the token gives; holds the
    /// name as an error shows it. The one case worth asking for the keys
    /// again: the server may have changed its keys.
    UnknownKey(String),
    /// Anything else: the words.
    Refused(String),
}

impl Unverified {
    fn into_error(self) -> OAuthError {
        match self {
            Self::UnknownKey(name) => {
                refused(format!("the server's key set has no key named {name}"))
            }
            Self::Refused(why) => refused(why),
        }
    }
}

/// `key` is an RSA key (`kty`, RFC 7517 §4.1).
fn is_rsa(key: &Value) -> bool {
    key.get("kty").and_then(Value::as_str) == Some("RSA")
}

/// The public key of a JWK that may check an RS256 signature.
///
/// # Errors
/// What is wrong with the key, as the end of a sentence about it: marked
/// for another use (`use` other than `sig`, RFC 7517 §4.2; `key_ops`
/// without `verify`, §4.3; `alg` other than `RS256`, §4.4), a modulus or
/// exponent that is not base64url text (RFC 7518 §6.3.1), or a key outside
/// the bounds of `rsa.rs`.
fn public_key(key: &Value) -> Result<rsa::PublicKey, String> {
    if let Some(usage) = key.get("use")
        && usage.as_str() != Some("sig")
    {
        return Err("it is not a signing key (use)".to_owned());
    }
    if let Some(ops) = key.get("key_ops")
        && !ops
            .as_array()
            .is_some_and(|ops| ops.iter().any(|op| op.as_str() == Some("verify")))
    {
        return Err("it is not for checking signatures (key_ops)".to_owned());
    }
    if let Some(alg) = key.get("alg")
        && alg.as_str() != Some("RS256")
    {
        return Err("it is not an RS256 key (alg)".to_owned());
    }
    let part = |name: &str, what: &str| {
        key.get(name)
            .and_then(Value::as_str)
            .and_then(b64url_decode)
            .ok_or_else(|| format!("its {what} ({name}) is not base64url text"))
    };
    rsa::PublicKey::new(&part("n", "modulus")?, &part("e", "exponent")?)
}

/// Check the signature of `token` against a key set (RFC 7517 §5: "a JSON
/// object that represents a set of JWKs. The JSON object MUST have a
/// "keys" member, with its value being an array of JWKs").
fn check_signature(token: &Signed, jwks_json: &[u8]) -> Result<(), Unverified> {
    let no = |why: String| Unverified::Refused(why);
    if jwks_json.len() > JWKS_MAX_BYTES {
        return Err(no("the server's key set is longer than 1 MiB".to_owned()));
    }
    let set: Value = serde_json::from_slice(jwks_json).unwrap_or(Value::Null);
    let Some(keys) = set.get("keys").and_then(Value::as_array) else {
        return Err(no(
            "the server's key set is not a JSON object with a list of keys".to_owned(),
        ));
    };
    if keys.len() > JWKS_MAX_KEYS {
        return Err(no(format!(
            "the server's key set holds {} keys, and at most {JWKS_MAX_KEYS} are read",
            keys.len()
        )));
    }
    // The one key the token is checked against: no key is ever tried after
    // another.
    let (key, label) = match &token.kid {
        Some(kid) => {
            let name = quoted(kid);
            let named: Vec<&Value> = keys
                .iter()
                .filter(|key| key.get("kid").and_then(Value::as_str) == Some(kid.as_str()))
                .collect();
            if named.is_empty() {
                return Err(Unverified::UnknownKey(name));
            }
            // RFC 7517 §4.5 lets keys of different types share a name; two
            // RSA keys under one name leave no way to tell which is meant.
            let rsa_keys: Vec<&Value> = named.into_iter().filter(|key| is_rsa(key)).collect();
            match rsa_keys.as_slice() {
                [one] => (*one, format!("key {name}")),
                [] => return Err(no(format!("the server's key {name} is not an RSA key"))),
                several => {
                    return Err(no(format!(
                        "the server's key set holds {} RSA keys named {name}",
                        several.len()
                    )));
                }
            }
        }
        None => match keys.as_slice() {
            [one] if is_rsa(one) => (one, "only key".to_owned()),
            [_] => return Err(no("the server's only key is not an RSA key".to_owned())),
            _ => {
                return Err(no(format!(
                    "it does not name its key (kid), and the server's key set holds {} keys",
                    keys.len()
                )));
            }
        },
    };
    let public =
        public_key(key).map_err(|why| no(format!("the server's {label} cannot be used: {why}")))?;
    if public.verify_sha256(token.input.as_bytes(), &token.signature) {
        Ok(())
    } else {
        Err(no(format!(
            "its signature is not valid for the server's {label}"
        )))
    }
}

/// Check the RS256 signature of an identity token against a key set that
/// is already at hand: the JSON text of the server's JWK Set.
///
/// The token has to be signed with RS256 by the key it names (`kid`); a
/// token that names no key is checked only against a key set of exactly one
/// key. Nothing but the signature is checked: the claims are
/// [`check_claims`]'s.
///
/// # Errors
/// [`OAuthError::IdToken`] that says what was wrong: with the token (not
/// three parts, an algorithm other than RS256, an extension, a signature
/// that is not valid), with the key set (longer than [`JWKS_MAX_BYTES`],
/// not a key set, more than [`JWKS_MAX_KEYS`] keys, no key of that name)
/// or with the key (not an RSA signing key, a modulus outside 2048 to 4096
/// bits, an exponent other than 65537).
pub fn verify_rs256(id_token: &str, jwks_json: &[u8]) -> Result<(), OAuthError> {
    check_signature(&signed(id_token)?, jwks_json).map_err(Unverified::into_error)
}

/// The key set at `jwks_uri`. `fresh` asks the caches on the way not to
/// answer from what they hold (RFC 9111 §5.2.1.4: "The no-cache request
/// directive indicates that the client prefers a stored response not be
/// used to satisfy the request without successful validation on the origin
/// server").
fn fetch_keys(
    t: &dyn Transport,
    jwks_uri: &str,
    fresh: bool,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, OAuthError> {
    let mut req = request::get(jwks_uri);
    if fresh {
        req = req.header("Cache-Control", "no-cache");
    }
    let (head, body) = http::fetch(t, &req, cancel)?;
    if head.status != 200 {
        let host = Url::parse(jwks_uri).map_or_else(|_| "the server".to_owned(), |u| u.host);
        return Err(refused(format!(
            "the server's signing keys could not be read (HTTP {} from {host})",
            head.status
        )));
    }
    Ok(body)
}

/// Check the RS256 signature of an identity token against the keys the
/// sign-in server publishes at `jwks_uri` (the `jwks` of fixed endpoints,
/// or the `jwks_uri` of a server's published settings).
///
/// The token is read first, so one that is not signed with RS256 costs no
/// request. The keys are asked for once; when the token names a key the
/// answer does not hold, they are asked for once more, past the caches
/// (OpenAI's guide: "Fetch signing keys from the configured OpenAI JWKS
/// endpoint ... and support key rotation"), and never a third time: a token
/// with an invented key name costs two requests. Nothing but the signature
/// is checked: the claims are [`check_claims`]'s.
///
/// # Errors
/// [`OAuthError::Cancelled`]; [`OAuthError::Network`] when the keys cannot
/// be reached or their answer is longer than [`JWKS_MAX_BYTES`];
/// [`OAuthError::IdToken`] for everything [`verify_rs256`] refuses, for a
/// `jwks_uri` that is neither `https://` nor on this computer (keys read in
/// clear text could be replaced on the way), and for an answer other than
/// 200.
pub fn verify_signature(
    t: &dyn Transport,
    jwks_uri: &str,
    id_token: &str,
    cancel: &AtomicBool,
) -> Result<(), OAuthError> {
    let token = signed(id_token)?;
    if !may_carry_secrets(jwks_uri) {
        return Err(refused(
            "the server's signing keys are not at an https:// address, so its signature \
             cannot be checked",
        ));
    }
    let keys = fetch_keys(t, jwks_uri, false, cancel)?;
    match check_signature(&token, &keys) {
        Err(Unverified::UnknownKey(_)) => {
            let keys = fetch_keys(t, jwks_uri, true, cancel)?;
            check_signature(&token, &keys).map_err(Unverified::into_error)
        }
        other => other.map_err(Unverified::into_error),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::crypto::b64url_encode;
    use crate::http::{HttpError, HttpHead, HttpRequest};
    use crate::oauth::rsa::rfc7515_a2;
    use serde_json::json;
    use std::sync::Mutex;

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
        check(&with("aud", json!([CLIENT]))).unwrap();
        check(&with("aud", json!([CLIENT, CLIENT]))).unwrap();
        // A list that names other applications too: refused (step 3, "or
        // if it contains additional audiences not trusted by the Client").
        for aud in [
            json!(["another-app", CLIENT]),
            json!([CLIENT, "another-app"]),
            json!([CLIENT, 7]),
        ] {
            assert_eq!(
                refusal(&with("aud", aud.clone())),
                "it is meant for other applications as well, which OpenStation does not trust \
                 (aud)",
                "{aud}"
            );
        }

        // azp: absent, or this application; anything else is refused.
        check(&with("azp", json!(CLIENT))).unwrap();
        for azp in [json!("another-app"), json!(""), json!(5), json!([CLIENT])] {
            assert_eq!(
                refusal(&with("azp", azp.clone())),
                "it was given to another application (azp)",
                "{azp}"
            );
        }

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

    // ---- The signature ----

    /// The complete JWS of RFC 7515 Appendix A.2.
    fn a2_jws() -> String {
        format!(
            "{}.{}.{}",
            rfc7515_a2::HEADER,
            rfc7515_a2::PAYLOAD,
            rfc7515_a2::SIGNATURE
        )
    }

    /// The public part of the JWK of RFC 7515 Appendix A.2, with these
    /// members added or replaced (`null` takes one out).
    fn jwk(more: Value) -> Value {
        let mut key = json!({
            "kty": "RSA",
            "n": rsa::RFC7515_A2_N,
            "e": rsa::RFC7515_A2_E,
        });
        let object = key.as_object_mut().unwrap();
        for (name, value) in more.as_object().unwrap() {
            if value.is_null() {
                object.remove(name);
            } else {
                object.insert(name.clone(), value.clone());
            }
        }
        key
    }

    /// A key set of these keys, as the text a server sends.
    fn key_set(keys: &[Value]) -> Vec<u8> {
        json!({ "keys": keys }).to_string().into_bytes()
    }

    /// `header.claims` signed with the published key of RFC 7515 Appendix
    /// A.2 (whatever the header says about the algorithm).
    fn signed_with_a2(header: &Value, claims: &Value) -> String {
        let input = format!(
            "{}.{}",
            b64url_encode(header.to_string().as_bytes()),
            b64url_encode(claims.to_string().as_bytes())
        );
        let n = b64url_decode(rsa::RFC7515_A2_N).unwrap();
        let d = b64url_decode(rsa::RFC7515_A2_D).unwrap();
        let signature = rsa::sign_sha256(&n, &d, input.as_bytes()).unwrap();
        format!("{input}.{}", b64url_encode(&signature))
    }

    /// The good claims in a token signed with RS256 by the key `kid`.
    fn rs256(kid: &str) -> String {
        signed_with_a2(&json!({"alg": "RS256", "typ": "JWT", "kid": kid}), &good())
    }

    /// Why the signature check refused, as the words after "was refused:".
    fn unverified(id_token: &str, jwks: &[u8]) -> String {
        match verify_rs256(id_token, jwks) {
            Err(OAuthError::IdToken(why)) => why,
            other => panic!("expected a refused token, got {other:?}"),
        }
    }

    #[test]
    fn rfc7515_a2_jws_verifies_against_its_jwk() {
        // The complete JWS against a key set of its JWK. It names no key
        // and the set holds one.
        let jws = a2_jws();
        let set = key_set(&[jwk(json!({}))]);
        verify_rs256(&jws, &set).unwrap();
        // Also when the key says what it is for, and when the JWK carries
        // members this check does not know.
        verify_rs256(
            &jws,
            &key_set(&[jwk(json!({
                "use": "sig",
                "alg": "RS256",
                "key_ops": ["verify"],
                "kid": "2011-04-29",
                "x5t": "ignored",
            }))]),
        )
        .unwrap();

        // What was signed is the text as received: another payload, one
        // character of the header's encoding, or the signature changed.
        let other = b64url_encode(br#"{"iss":"moe","exp":1300819380}"#);
        for changed in [
            format!("{}.{other}.{}", rfc7515_a2::HEADER, rfc7515_a2::SIGNATURE),
            format!(
                "{}.{}.{}",
                rfc7515_a2::HEADER,
                rfc7515_a2::PAYLOAD,
                rfc7515_a2::SIGNATURE.replacen("cC4h", "cC4i", 1)
            ),
            // The same header as JSON with a space: other text, so another
            // signing input.
            format!(
                "{}.{}.{}",
                b64url_encode(br#"{"alg": "RS256"}"#),
                rfc7515_a2::PAYLOAD,
                rfc7515_a2::SIGNATURE
            ),
        ] {
            assert_eq!(
                unverified(&changed, &set),
                "its signature is not valid for the server's only key"
            );
        }
        // A signature of another length is no signature of this key.
        let short = format!("{}.{}.c2ln", rfc7515_a2::HEADER, rfc7515_a2::PAYLOAD);
        assert_eq!(
            unverified(&short, &set),
            "its signature is not valid for the server's only key"
        );
        let unsigned = format!("{}.{}.", rfc7515_a2::HEADER, rfc7515_a2::PAYLOAD);
        assert_eq!(
            unverified(&unsigned, &set),
            "its signature is not valid for the server's only key"
        );

        // A token that names no key is never tried against several.
        assert_eq!(
            unverified(&jws, &key_set(&[jwk(json!({})), jwk(json!({}))])),
            "it does not name its key (kid), and the server's key set holds 2 keys"
        );
        assert_eq!(
            unverified(&jws, &key_set(&[])),
            "it does not name its key (kid), and the server's key set holds 0 keys"
        );
        assert_eq!(
            unverified(&jws, &key_set(&[json!({"kty": "EC", "crv": "P-256"})])),
            "the server's only key is not an RSA key"
        );

        // The whole sentence a user reads.
        assert_eq!(
            verify_rs256(&unsigned, &set).unwrap_err().to_string(),
            "The identity token of the sign-in was refused: its signature is not valid for \
             the server's only key."
        );
    }

    #[test]
    fn alg_none_refused() {
        let set = key_set(&[jwk(json!({}))]);
        let not_signed = "it is not signed (alg none), and this provider's tokens have to be \
                          signed with RS256";

        // An unsigned token with claims every other check accepts.
        check_claims(&token(&good()), Some(ISSUER), CLIENT, Some(NONCE), NOW).unwrap();
        assert_eq!(unverified(&token(&good()), &set), not_signed);

        // The classic downgrade: a valid RS256 token whose header is
        // replaced by one that says "none", with or without its signature.
        let jws = a2_jws();
        verify_rs256(&jws, &set).unwrap();
        let none = b64url_encode(br#"{"alg":"none"}"#);
        for forged in [
            format!("{none}.{}.{}", rfc7515_a2::PAYLOAD, rfc7515_a2::SIGNATURE),
            format!("{none}.{}.", rfc7515_a2::PAYLOAD),
        ] {
            assert_eq!(unverified(&forged, &set), not_signed);
        }

        // Every other algorithm, even with a signature the key made: the
        // name has to be RS256, letter for letter.
        for (alg, why) in [
            (
                json!("HS256"),
                "it is signed with \"HS256\", and only RS256 is accepted",
            ),
            (
                json!("RS384"),
                "it is signed with \"RS384\", and only RS256 is accepted",
            ),
            (
                json!("PS256"),
                "it is signed with \"PS256\", and only RS256 is accepted",
            ),
            (
                json!("rs256"),
                "it is signed with \"rs256\", and only RS256 is accepted",
            ),
            (
                json!("None"),
                "it is signed with \"None\", and only RS256 is accepted",
            ),
            (json!(""), "its header names no signature algorithm (alg)"),
            (json!(256), "its header names no signature algorithm (alg)"),
            (
                json!(["RS256"]),
                "its header names no signature algorithm (alg)",
            ),
            (Value::Null, "its header names no signature algorithm (alg)"),
        ] {
            let mut header = json!({"typ": "JWT"});
            if !alg.is_null() {
                header["alg"] = alg.clone();
            }
            assert_eq!(
                unverified(&signed_with_a2(&header, &good()), &set),
                why,
                "{alg}"
            );
        }

        // RFC 7515 Appendix E, the JWS "that must be rejected by all
        // implementations" (an extension nobody knows), and the same
        // extension on a token that is otherwise signed correctly.
        let appendix_e = "eyJhbGciOiJub25lIiwNCiAiY3JpdCI6WyJodHRwOi8vZXhhbXBsZS5jb20vVU5ERU\
                          ZJTkVEIl0sDQogImh0dHA6Ly9leGFtcGxlLmNvbS9VTkRFRklORUQiOnRydWUNCn0.\
                          RkFJTA.";
        assert_eq!(unverified(appendix_e, &set), not_signed);
        let critical = signed_with_a2(
            &json!({
                "alg": "RS256",
                "crit": ["http://example.invalid/UNDEFINED"],
                "http://example.invalid/UNDEFINED": true,
            }),
            &good(),
        );
        assert_eq!(
            unverified(&critical, &set),
            "its header asks for an extension OpenStation does not know (crit)"
        );
        // Without the extension the same token passes: the refusals above
        // are the header's doing.
        verify_rs256(&signed_with_a2(&json!({"alg": "RS256"}), &good()), &set).unwrap();

        // Text that is no signed token at all.
        for (text, why) in [
            ("", "it is not made of three parts"),
            ("a.b", "it is not made of three parts"),
            ("a.b.c.d", "it is not made of three parts"),
            (
                "not base64!.b.c",
                "its header is not a JSON object in base64url text",
            ),
            (
                "bm90IGpzb24.b.c",
                "its header is not a JSON object in base64url text",
            ),
            (
                "WzEsMl0.b.c",
                "its header is not a JSON object in base64url text",
            ),
        ] {
            assert_eq!(unverified(text, &set), why, "{text}");
        }
        let bad_signature = format!("{}.{}.not base64!", rfc7515_a2::HEADER, rfc7515_a2::PAYLOAD);
        assert_eq!(
            unverified(&bad_signature, &set),
            "its signature is not base64url text"
        );
        // A key name that cannot be used, each with the sentence that says
        // what is wrong with it: an empty name is text, a number is not.
        for (kid, why) in [
            (json!(""), "the name of its key (kid) is empty"),
            (json!(7), "the name of its key (kid) is not text"),
            (json!(["k"]), "the name of its key (kid) is not text"),
            (Value::Null, "the name of its key (kid) is not text"),
        ] {
            let bad_kid = signed_with_a2(&json!({"alg": "RS256", "kid": kid}), &good());
            assert_eq!(unverified(&bad_kid, &set), why, "{kid}");
        }
    }

    #[test]
    fn the_key_is_the_one_the_token_names() {
        let id_token = rs256("key-2");
        let other = json!({"kty": "EC", "kid": "key-0", "crv": "P-256", "x": "AA", "y": "AA"});

        // Found among others, wherever it stands.
        let named = jwk(json!({"kid": "key-2", "use": "sig", "alg": "RS256"}));
        verify_rs256(&id_token, &key_set(&[other.clone(), named.clone()])).unwrap();
        verify_rs256(&id_token, &key_set(&[named.clone(), other.clone()])).unwrap();
        // A key of another type may share the name (RFC 7517 §4.5).
        let twin = json!({"kty": "EC", "kid": "key-2", "crv": "P-256"});
        verify_rs256(&id_token, &key_set(&[twin.clone(), named.clone()])).unwrap();

        // No key of that name: said by name. Names match letter for
        // letter, and a key without a name is not it.
        for keys in [
            vec![],
            vec![other.clone()],
            vec![jwk(json!({"kid": "key-1"}))],
            vec![jwk(json!({"kid": "KEY-2"}))],
            vec![jwk(json!({"kid": "key-2 "}))],
            vec![jwk(json!({}))],
            vec![jwk(json!({"kid": 2}))],
        ] {
            assert_eq!(
                unverified(&id_token, &key_set(&keys)),
                "the server's key set has no key named \"key-2\"",
                "{keys:?}"
            );
            assert_eq!(
                check_signature(&signed(&id_token).unwrap(), &key_set(&keys)),
                Err(Unverified::UnknownKey("\"key-2\"".to_owned()))
            );
        }

        // The name is there, but not on an RSA key; or on two.
        assert_eq!(
            unverified(&id_token, &key_set(&[twin])),
            "the server's key \"key-2\" is not an RSA key"
        );
        assert_eq!(
            unverified(&id_token, &key_set(&[named.clone(), named.clone()])),
            "the server's key set holds 2 RSA keys named \"key-2\""
        );

        // The right name on a key that did not sign it: the modulus of the
        // example key with one octet changed (still odd, still 2048 bits).
        let mut n = b64url_decode(rsa::RFC7515_A2_N).unwrap();
        n[100] ^= 0x10;
        let wrong = jwk(json!({"kid": "key-2", "n": b64url_encode(&n)}));
        assert_eq!(
            unverified(&id_token, &key_set(&[wrong])),
            "its signature is not valid for the server's key \"key-2\""
        );

        // A name a server would not choose is shown on one line, cut.
        let only_named = key_set(&[named]);
        let odd = rs256("first line. Second sentence\nsecond line");
        assert_eq!(
            unverified(&odd, &only_named),
            "the server's key set has no key named \"first line [...]\""
        );
        let long = rs256(&"k".repeat(500));
        let why = unverified(&long, &only_named);
        assert_eq!(
            why,
            format!(
                "the server's key set has no key named \"{} [...]\"",
                "k".repeat(60)
            )
        );
        // And the sentence around it stays one sentence.
        let sentence = OAuthError::IdToken(why).to_string();
        assert!(sentence.ends_with("[...]\"."), "{sentence}");
        assert!(!sentence.contains('\n'));
    }

    #[test]
    fn keys_that_may_not_check_rs256_are_refused() {
        let id_token = rs256("k");
        let refusal = |more: Value| {
            let mut members = more;
            members["kid"] = json!("k");
            unverified(&id_token, &key_set(&[jwk(members)]))
        };
        let cannot = |why: &str| format!("the server's key \"k\" cannot be used: {why}");

        // Marked for another use.
        assert_eq!(
            refusal(json!({"use": "enc"})),
            cannot("it is not a signing key (use)")
        );
        assert_eq!(
            refusal(json!({"use": 1})),
            cannot("it is not a signing key (use)")
        );
        assert_eq!(
            refusal(json!({"key_ops": ["encrypt", "wrapKey"]})),
            cannot("it is not for checking signatures (key_ops)")
        );
        assert_eq!(
            refusal(json!({"key_ops": "verify"})),
            cannot("it is not for checking signatures (key_ops)")
        );
        for alg in ["RS384", "PS256", "RSA-OAEP", "rs256"] {
            assert_eq!(
                refusal(json!({"alg": alg})),
                cannot("it is not an RS256 key (alg)")
            );
        }
        // Marked for this use: accepted.
        for more in [
            json!({"use": "sig"}),
            json!({"key_ops": ["sign", "verify"]}),
            json!({"alg": "RS256"}),
        ] {
            let mut members = more;
            members["kid"] = json!("k");
            verify_rs256(&id_token, &key_set(&[jwk(members)])).unwrap();
        }

        // The numbers of the key: not base64url text, or missing.
        assert_eq!(
            refusal(json!({"n": "not base64!"})),
            cannot("its modulus (n) is not base64url text")
        );
        assert_eq!(
            refusal(json!({"n": Value::Null})),
            cannot("its modulus (n) is not base64url text")
        );
        assert_eq!(
            refusal(json!({"e": 65537})),
            cannot("its exponent (e) is not base64url text")
        );

        // Outside the bounds: a 1024-bit modulus, a 4104-bit one, an even
        // one, the exponents 3 and 65539.
        let mut small = vec![0xc3u8; 128];
        small[127] = 0x01;
        assert_eq!(
            refusal(json!({"n": b64url_encode(&small)})),
            cannot("its modulus has 1024 bits, and only 2048 to 4096 are accepted")
        );
        let large = vec![0xc3u8; 513];
        assert_eq!(
            refusal(json!({"n": b64url_encode(&large)})),
            cannot("its modulus has 4104 bits, and only 2048 to 4096 are accepted")
        );
        let mut even = b64url_decode(rsa::RFC7515_A2_N).unwrap();
        even[255] &= 0xfe;
        assert_eq!(
            refusal(json!({"n": b64url_encode(&even)})),
            cannot("its modulus is an even number, so it is not an RSA modulus")
        );
        for e in [&[3u8][..], &[1, 0, 3]] {
            assert_eq!(
                refusal(json!({"e": b64url_encode(e)})),
                cannot("its exponent is not 65537, the only one accepted")
            );
        }
        // A zero octet in front of the modulus (RFC 7518 §6.3.1.1 names
        // libraries that write one) is the same key.
        let mut padded = vec![0u8];
        padded.extend_from_slice(&b64url_decode(rsa::RFC7515_A2_N).unwrap());
        let mut members = json!({"n": b64url_encode(&padded)});
        members["kid"] = json!("k");
        verify_rs256(&id_token, &key_set(&[jwk(members)])).unwrap();

        // The sentences stay within what an error shows whole.
        let longest = cannot("its modulus has 1024 bits, and only 2048 to 4096 are accepted");
        assert_eq!(
            OAuthError::IdToken(longest.clone()).to_string(),
            format!("The identity token of the sign-in was refused: {longest}.")
        );
    }

    #[test]
    fn key_sets_are_bounded() {
        let id_token = rs256("k");
        let named = jwk(json!({"kid": "k"}));

        // Not a key set.
        for text in [
            &b""[..],
            b"<html>keys</html>",
            b"[]",
            b"{}",
            br#"{"keys": {"k": 1}}"#,
            br#"{"keys": "k"}"#,
        ] {
            assert_eq!(
                unverified(&id_token, text),
                "the server's key set is not a JSON object with a list of keys"
            );
        }

        // As many keys as are read: accepted, the named one last.
        let mut keys: Vec<Value> = (0..JWKS_MAX_KEYS - 1)
            .map(|i| jwk(json!({"kid": format!("other-{i}")})))
            .collect();
        keys.push(named.clone());
        assert_eq!(keys.len(), JWKS_MAX_KEYS);
        verify_rs256(&id_token, &key_set(&keys)).unwrap();
        // One more: refused, whatever it is, and although the named key
        // is among them.
        keys.push(json!(null));
        assert_eq!(
            unverified(&id_token, &key_set(&keys)),
            "the server's key set holds 33 keys, and at most 32 are read"
        );

        // Longer than is read: refused by its length, before it is parsed
        // (a valid key set with a megabyte of white space after it).
        let mut long = key_set(&[named]);
        verify_rs256(&id_token, &long).unwrap();
        long.resize(JWKS_MAX_BYTES, b' ');
        verify_rs256(&id_token, &long).unwrap();
        long.push(b' ');
        assert_eq!(
            unverified(&id_token, &long),
            "the server's key set is longer than 1 MiB"
        );
        assert_eq!(JWKS_MAX_BYTES, 1 << 20);
    }

    /// A transport that answers each request with the next of its answers
    /// and keeps the requests.
    struct Served {
        answers: Mutex<Vec<(u16, Vec<u8>)>>,
        asked: Mutex<Vec<HttpRequest>>,
    }

    impl Served {
        fn new(answers: Vec<(u16, Vec<u8>)>) -> Self {
            Self {
                answers: Mutex::new(answers),
                asked: Mutex::new(Vec::new()),
            }
        }

        fn asked(&self) -> Vec<HttpRequest> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Transport for Served {
        fn send(
            &self,
            req: &HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            _: &AtomicBool,
        ) -> Result<HttpHead, HttpError> {
            self.asked.lock().unwrap().push(req.clone());
            let mut answers = self.answers.lock().unwrap();
            if answers.is_empty() {
                return Err(HttpError::Io(
                    "the keys were asked for too often".to_owned(),
                ));
            }
            let (status, body) = answers.remove(0);
            sink(&body);
            Ok(HttpHead {
                status,
                headers: Vec::new(),
            })
        }
    }

    const KEYS_AT: &str = "https://auth.example/.well-known/jwks.json";

    #[test]
    fn keys_are_fetched_once_and_once_more_for_an_unknown_name() {
        let idle = AtomicBool::new(false);
        let id_token = rs256("new");
        let old = key_set(&[jwk(json!({"kid": "old"}))]);
        let new = key_set(&[jwk(json!({"kid": "old"})), jwk(json!({"kid": "new"}))]);
        let cache_control = |r: &HttpRequest| {
            r.headers
                .iter()
                .find(|(k, _)| k == "Cache-Control")
                .map(|(_, v)| v.clone())
        };

        // The key is there: one request, a plain GET for JSON.
        let t = Served::new(vec![(200, new.clone())]);
        verify_signature(&t, KEYS_AT, &id_token, &idle).unwrap();
        let asked = t.asked();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].method, "GET");
        assert_eq!(asked[0].url, KEYS_AT);
        assert_eq!(
            asked[0].headers,
            [("Accept".to_owned(), "application/json".to_owned())]
        );
        assert!(asked[0].body.is_empty());

        // The keys were changed since the first answer: asked once more,
        // past the caches, and the token passes.
        let t = Served::new(vec![(200, old.clone()), (200, new.clone())]);
        verify_signature(&t, KEYS_AT, &id_token, &idle).unwrap();
        let asked = t.asked();
        assert_eq!(asked.len(), 2);
        assert_eq!(cache_control(&asked[0]), None);
        assert_eq!(cache_control(&asked[1]).as_deref(), Some("no-cache"));
        assert_eq!(asked[1].url, KEYS_AT);

        // A name no answer holds: two requests, never a third (the third
        // answer here would pass).
        let t = Served::new(vec![(200, old.clone()), (200, old.clone()), (200, new)]);
        assert_eq!(
            verify_signature(&t, KEYS_AT, &id_token, &idle),
            Err(OAuthError::IdToken(
                "the server's key set has no key named \"new\"".to_owned()
            ))
        );
        assert_eq!(t.asked().len(), 2);

        // Anything else that is wrong is not asked about twice: a
        // signature that is not valid, a key set that is none.
        let signed_old = rs256("old");
        let (rest, signature) = signed_old.rsplit_once('.').unwrap();
        let (header, _) = rest.split_once('.').unwrap();
        let forged = format!(
            "{header}.{}.{signature}",
            b64url_encode(br#"{"sub":"intruder"}"#)
        );
        let t = Served::new(vec![(200, old.clone()), (200, old.clone())]);
        assert_eq!(
            verify_signature(&t, KEYS_AT, &forged, &idle),
            Err(OAuthError::IdToken(
                "its signature is not valid for the server's key \"old\"".to_owned()
            ))
        );
        assert_eq!(t.asked().len(), 1);
        let t = Served::new(vec![(200, b"<html>".to_vec()), (200, old.clone())]);
        assert_eq!(
            verify_signature(&t, KEYS_AT, &id_token, &idle),
            Err(OAuthError::IdToken(
                "the server's key set is not a JSON object with a list of keys".to_owned()
            ))
        );
        assert_eq!(t.asked().len(), 1);

        // An answer that is not 200, first or second: said with the status
        // and the host, never the body.
        let t = Served::new(vec![(404, b"SECRET-BODY".to_vec())]);
        assert_eq!(
            verify_signature(&t, KEYS_AT, &id_token, &idle),
            Err(OAuthError::IdToken(
                "the server's signing keys could not be read (HTTP 404 from auth.example)"
                    .to_owned()
            ))
        );
        let t = Served::new(vec![(200, old.clone()), (503, Vec::new())]);
        assert_eq!(
            verify_signature(&t, KEYS_AT, &id_token, &idle),
            Err(OAuthError::IdToken(
                "the server's signing keys could not be read (HTTP 503 from auth.example)"
                    .to_owned()
            ))
        );
        assert_eq!(t.asked().len(), 2);

        // No answer at all, and an answer longer than is read.
        let t = Served::new(Vec::new());
        assert_eq!(
            verify_signature(&t, KEYS_AT, &id_token, &idle),
            Err(OAuthError::Network(
                "the keys were asked for too often".to_owned()
            ))
        );
        let t = Served::new(vec![(200, vec![b' '; JWKS_MAX_BYTES + 1])]);
        assert_eq!(
            verify_signature(&t, KEYS_AT, &id_token, &idle),
            Err(OAuthError::Network(
                "the answer from auth.example is longer than 1 MiB and was not read".to_owned()
            ))
        );
    }

    #[test]
    fn keys_are_not_asked_for_in_clear_text_or_for_a_token_without_rs256() {
        let idle = AtomicBool::new(false);
        let set = key_set(&[jwk(json!({"kid": "k"}))]);
        let id_token = rs256("k");

        // Keys in clear text from another computer could be replaced on
        // the way: not asked for.
        for url in [
            "http://auth.example/jwks.json",
            "http://127.evil.example/jwks.json",
            "ftp://auth.example/jwks.json",
            "not an address",
            "",
        ] {
            let t = Served::new(vec![(200, set.clone())]);
            assert_eq!(
                verify_signature(&t, url, &id_token, &idle),
                Err(OAuthError::IdToken(
                    "the server's signing keys are not at an https:// address, so its \
                     signature cannot be checked"
                        .to_owned()
                )),
                "{url}"
            );
            assert!(t.asked().is_empty(), "{url}");
        }
        // On this computer (the mock server) clear text is allowed.
        let t = Served::new(vec![(200, set.clone())]);
        verify_signature(&t, "http://127.0.0.1:9/jwks.json", &id_token, &idle).unwrap();
        assert_eq!(t.asked().len(), 1);

        // A token that is not signed with RS256 costs no request.
        for id_token in [token(&good()), "nonsense".to_owned()] {
            let t = Served::new(vec![(200, set.clone())]);
            assert!(matches!(
                verify_signature(&t, KEYS_AT, &id_token, &idle),
                Err(OAuthError::IdToken(_))
            ));
            assert!(t.asked().is_empty());
        }
    }
}
