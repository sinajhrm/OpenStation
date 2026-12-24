//! Hashes, checksums and text encodings the sign-in code needs: SHA-256 and
//! HMAC-SHA-256 (request signing, PKCE), SHA-1 (the file names of a sign-in
//! cache), CRC-32 (binary event streams), hex, base64 and base64url (PKCE,
//! identity tokens).
//!
//! The door to the `codec` crate (decision D11): the code and its published
//! test vectors live there; this module keeps the names the sign-in code
//! calls, so no call site changes. Each name is a one-line function rather
//! than a `use`, so that a name nobody calls yet stays dead code, which
//! the `expect(dead_code)` on `mod crypto` in `lib.rs` waits for.
//!
//! Private to this crate on purpose: no other crate may come to depend on
//! `ai-core` for hashing; take it from `codec`.
//!
//! None of this is constant-time, and none of it has to be: nothing here
//! compares a secret with text an attacker chooses.
#![cfg_attr(
    test,
    allow(
        dead_code,
        reason = "the tests here cover only the protocol-level checks; the names \
                  without a caller yet are pinned by codec's own tests"
    )
)]

/// SHA-256 of the bytes (FIPS 180-4).
#[must_use]
pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    codec::hash::sha256(data)
}

/// HMAC-SHA-256 of `data` under `key` (RFC 2104).
#[must_use]
pub(crate) fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    codec::hash::hmac_sha256(key, data)
}

/// SHA-1 of the bytes (FIPS 180-4 section 6.1). Only for names that other
/// programs chose to build with it (a sign-in cache's file names); never
/// for anything that has to resist forgery.
#[must_use]
pub(crate) fn sha1(data: &[u8]) -> [u8; 20] {
    codec::hash::sha1(data)
}

/// CRC-32 of the bytes: the checksum of gzip, zip and PNG (polynomial
/// `0xEDB88320`, start value and final XOR `0xFFFFFFFF`).
#[must_use]
pub(crate) fn crc32(data: &[u8]) -> u32 {
    codec::checksum::crc32(data)
}

/// The bytes as hexadecimal text: two lowercase digits each.
#[must_use]
pub(crate) fn hex(bytes: &[u8]) -> String {
    codec::hex::encode(bytes)
}

/// The bytes as base64 text (RFC 4648 section 4: standard alphabet,
/// padded).
#[must_use]
pub(crate) fn b64_encode(bytes: &[u8]) -> String {
    codec::base64::encode(bytes)
}

/// The bytes of base64 text in the standard alphabet; `None` when the text
/// is not base64.
///
/// The padding may be left out. When it is there it has to be the right
/// one. Any other character outside the alphabet (white space too) is
/// refused; the unused bits of the last character are not checked
/// (`codec::base64::decode_lenient`).
#[must_use]
pub(crate) fn b64_decode(text: &str) -> Option<Vec<u8>> {
    codec::base64::decode_lenient(text)
}

/// The bytes as base64url text without padding (RFC 4648 section 5; RFC
/// 7636 section 3 and Appendix A for a PKCE verifier and challenge).
#[must_use]
pub(crate) fn b64url_encode(bytes: &[u8]) -> String {
    codec::base64::encode_url(bytes)
}

/// The bytes of base64url text; `None` when the text is not base64url.
///
/// The rules of [`b64_decode`] with the URL-safe alphabet: the padding is
/// normally left out, and when it is there it has to be the right one. The
/// standard alphabet's `+` and `/` are refused.
#[must_use]
pub(crate) fn b64url_decode(text: &str) -> Option<Vec<u8>> {
    codec::base64::decode_url(text)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn sha1_names_of_a_sign_in_cache() {
        // The names a sign-in cache file is built from (an IAM Identity
        // Center session name, a start address).
        assert_eq!(
            hex(&sha1(b"my-sso")),
            "0ad374308c5a4e22f723adf10145eafad7c4031c"
        );
        assert_eq!(
            hex(&sha1(b"corp")),
            "ee0bfd2552fbd840c02cc48b6e823320543c450f"
        );
        assert_eq!(
            hex(&sha1(b"https://my-sso-portal.awsapps.com/start")),
            "c7aaaf71fcc8777ae2475525ed049d39fe16c484"
        );
    }

    #[test]
    fn crc32_matches_the_published_event_stream_message() {
        // The response message AWS prints in the Amazon Transcribe guide
        // ("Event stream encoding"): 83 bytes; bytes 8..12 are the CRC of
        // the first 8, the last 4 the CRC of everything before them.
        let message = b64_decode(
            "AAAAUwAAAEP1RHpYBTpkYXRlCAAAAWiXUkMLEDpjaHVuay1zaWduYXR1cmUGACCt6Zy+uymwEK2SrLp/\
             zVBI5eGn83jdBwCaRUBJA+eaDafqjqI=",
        )
        .unwrap();
        assert_eq!(message.len(), 83);
        assert_eq!(message[..4], 83u32.to_be_bytes());
        assert_eq!(crc32(&message[..8]), 0xf544_7a58);
        assert_eq!(message[8..12], 0xf544_7a58_u32.to_be_bytes());
        assert_eq!(crc32(&message[..79]), 0xa7ea_8ea2);
        assert_eq!(message[79..], 0xa7ea_8ea2_u32.to_be_bytes());
    }
}
