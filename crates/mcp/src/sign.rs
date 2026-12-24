//! Signed request state (2026-07-28): a tool that asks several questions
//! in turn hands the client the answers so far as `requestState`, and the
//! client sends it back with the next answers. The spec says the server
//! must check it, so it is signed with HMAC-SHA-256 (RFC 2104, FIPS 180-4)
//! under a key made fresh for each run of the program.
//!
//! The hashes come from the `codec` crate (decision D11); [`sha256`] and
//! [`hmac_sha256`] stay here as thin wrappers so callers of `mcp::sign`
//! keep their names.

use codec::hash;
use serde_json::{Map, Value};
use std::sync::OnceLock;

/// SHA-256 of the bytes (FIPS 180-4; `codec::hash::sha256`).
#[must_use]
pub fn sha256(data: &[u8]) -> [u8; 32] {
    hash::sha256(data)
}

/// HMAC-SHA-256 of `data` under `key` (RFC 2104; `codec::hash::hmac_sha256`).
#[must_use]
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    hash::hmac_sha256(key, data)
}

/// This run's key.
fn key() -> &'static [u8] {
    static KEY: OnceLock<Vec<u8>> = OnceLock::new();
    KEY.get_or_init(|| format!("{}{}", crate::random_hex(), crate::random_hex()).into_bytes())
}

/// The answers so far, signed: `<base64 JSON>.<base64 MAC>`.
#[must_use]
pub fn seal(answers: &Map<String, Value>) -> String {
    let body = crate::b64::encode(&serde_json::to_vec(answers).unwrap_or_default());
    let mac = crate::b64::encode(&hash::hmac_sha256(key(), body.as_bytes()));
    format!("{body}.{mac}")
}

/// The answers a request state holds, when it was signed in this run.
#[must_use]
pub fn open(state: &str) -> Option<Map<String, Value>> {
    let (body, mac) = state.split_once('.')?;
    let want = hash::hmac_sha256(key(), body.as_bytes());
    let got = crate::b64::decode(mac)?;
    if got.len() != want.len() || got.iter().zip(want).fold(0u8, |a, (x, y)| a | (x ^ y)) != 0 {
        return None;
    }
    serde_json::from_slice(&crate::b64::decode(body)?).ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use codec::hex::encode as hex;

    #[test]
    fn published_test_vectors() {
        // FIPS 180-4 examples.
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // RFC 4231 test case 2.
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // RFC 4231 test case 6 (a key longer than a block).
        assert_eq!(
            hex(&hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn a_sealed_state_opens_and_a_changed_one_does_not() {
        let mut m = Map::new();
        m.insert("pick".into(), serde_json::json!({"action": "accept"}));
        let s = seal(&m);
        assert_eq!(open(&s).unwrap(), m);
        let forged = format!("{}x", s);
        assert!(open(&forged).is_none());
        let (body, _) = s.split_once('.').unwrap();
        assert!(open(&format!("{body}.AAAA")).is_none());
    }
}
