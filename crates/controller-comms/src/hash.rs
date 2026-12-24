//! Hashes and base64 for the RWS client: MD5 and SHA-256 for HTTP digest
//! sign-in (RFC 7616), SHA-1 and base64 for the WebSocket handshake (RFC
//! 6455) and for Basic sign-in.
//!
//! The door to the `codec` crate (decision D11): the code and its standards'
//! test vectors live there; this module keeps the names the client and the
//! mock call, so no call site changes. `codec` is std only, so this crate
//! still pulls in no third-party code.
//!
//! MD5 and SHA-1 are used only because those protocols name them. Neither
//! may be used to protect anything.

/// MD5 (RFC 1321), for HTTP digest sign-in only; SHA-1 (RFC 3174), for the
/// WebSocket handshake only; SHA-256 (FIPS 180-4).
pub(crate) use codec::hash::{md5, sha1, sha256};

/// `bytes` as lowercase hex, the form HTTP digest uses for hashes.
pub(crate) use codec::hex::encode as hex;

/// `bytes` as base64 with padding (RFC 4648 section 4).
pub(crate) use codec::base64::encode as base64_encode;

/// The bytes of padded base64 text (RFC 4648 section 4). `None` when the
/// text is not exactly that: a character outside the alphabet, a length
/// that is not a multiple of four, padding anywhere but the end, or
/// padding bits that are not zero.
pub(crate) use codec::base64::decode as base64_decode;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// RFC 6455 section 1.3: the handshake answer is base64(SHA-1(key +
    /// GUID)); the sample key gives the sample accept value.
    #[test]
    fn ws_accept_rfc6455_sample() {
        let key = "dGhlIHNhbXBsZSBub25jZQ==";
        let joined = format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
        assert_eq!(
            base64_encode(&sha1(joined.as_bytes())),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
        // The sample key itself is base64 of "the sample nonce".
        assert_eq!(base64_decode(key).unwrap(), b"the sample nonce");
    }
}
