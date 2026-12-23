//! PKCE, the proof key of an authorization-code sign-in (RFC 7636): a
//! random verifier kept here, and its SHA-256 sent ahead as the challenge,
//! so that only the program that started a sign-in can finish it.
//!
//! RFC 7636 §4.1: the verifier is 43 to 128 unreserved characters. §4.2:
//! `code_challenge = BASE64URL-ENCODE(SHA256(ASCII(code_verifier)))`, and a
//! client that can use `S256` must use it. Only `S256` is built.

use crate::crypto::{b64url_encode, sha256};

/// The verifier and challenge of one sign-in.
#[derive(Clone, PartialEq, Eq)]
pub struct Pkce {
    /// The secret half (`code_verifier`): sent only with the code, to the
    /// token endpoint.
    pub verifier: String,
    /// The public half (`code_challenge`): sent with the browser.
    pub challenge: String,
}

impl Pkce {
    /// The `code_challenge_method` this challenge is made with.
    pub const METHOD: &'static str = "S256";

    /// A fresh pair from 32 random bytes: a verifier of 43 characters.
    ///
    /// # Errors
    /// The operating system gave no random bytes (see
    /// [`random::fill`](super::random::fill)).
    pub fn new() -> Result<Self, String> {
        let mut bytes = [0u8; 32];
        super::random::fill(&mut bytes)?;
        Ok(Self::from_bytes(&bytes))
    }

    /// The pair these 32 bytes give: the verifier is their base64url text,
    /// the challenge the base64url text of the verifier's SHA-256. For the
    /// published example; a sign-in uses [`Pkce::new`].
    #[must_use]
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        let verifier = b64url_encode(bytes);
        let challenge = b64url_encode(&sha256(verifier.as_bytes()));
        Self {
            verifier,
            challenge,
        }
    }
}

impl std::fmt::Debug for Pkce {
    /// The verifier is a secret while its sign-in runs: it is not printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pkce")
            .field("verifier", &"<hidden>")
            .field("challenge", &self.challenge)
            .finish()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::crypto::b64url_decode;

    /// RFC 7636 Appendix B: the 32 octets of the example.
    const APPENDIX_B_OCTETS: [u8; 32] = [
        116, 24, 223, 180, 151, 153, 224, 37, 79, 250, 96, 125, 216, 173, 187, 186, 22, 212, 37,
        77, 105, 214, 191, 240, 91, 88, 5, 88, 83, 132, 141, 121,
    ];

    #[test]
    fn pkce_matches_rfc7636_appendix_b() {
        let pkce = Pkce::from_bytes(&APPENDIX_B_OCTETS);
        assert_eq!(pkce.verifier, "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk");
        assert_eq!(
            pkce.challenge,
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(Pkce::METHOD, "S256");
        // One changed bit in the bytes changes both halves.
        let mut other = APPENDIX_B_OCTETS;
        other[31] ^= 1;
        let other = Pkce::from_bytes(&other);
        assert_ne!(other.verifier, pkce.verifier);
        assert_ne!(other.challenge, pkce.challenge);
    }

    #[test]
    fn verifier_is_43_unreserved_chars() {
        // RFC 7636 §4.1: 43 to 128 characters of
        // ALPHA / DIGIT / "-" / "." / "_" / "~".
        let unreserved = |c: char| c.is_ascii_alphanumeric() || "-._~".contains(c);
        let a = Pkce::new().unwrap();
        assert_eq!(a.verifier.len(), 43);
        assert!(a.verifier.chars().all(unreserved), "{}", a.verifier);
        // The challenge is the SHA-256 of the verifier's text: 32 bytes,
        // 43 characters, and not the verifier itself.
        assert_eq!(a.challenge.len(), 43);
        assert_eq!(
            b64url_decode(&a.challenge).unwrap(),
            sha256(a.verifier.as_bytes())
        );
        assert_ne!(a.challenge, a.verifier);
        // Every sign-in has its own pair.
        let b = Pkce::new().unwrap();
        assert_ne!(a.verifier, b.verifier);
        assert_ne!(a.challenge, b.challenge);
    }

    #[test]
    fn debug_text_hides_the_verifier() {
        let pkce = Pkce::from_bytes(&APPENDIX_B_OCTETS);
        let text = format!("{pkce:?}");
        assert!(!text.contains(&pkce.verifier), "{text}");
        assert!(text.contains(&pkce.challenge), "{text}");
    }
}
