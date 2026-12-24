//! SHA-256 (FIPS 180-4) for the transfer package's manifest
//! (`MANIFEST.sha256`) and for the callers that take their hashes from
//! this crate.
//!
//! The door to the `codec` crate (decision D11): the code and its NIST
//! known-answer vectors live in `codec::hash`; this module keeps the two
//! names its callers use, so no call site changes.

/// SHA-256 of `data`, as 32 bytes (`codec::hash::sha256`).
#[must_use]
pub fn digest(data: &[u8]) -> [u8; 32] {
    codec::hash::sha256(data)
}

/// SHA-256 of `data` as lowercase hex: the 64 digits a manifest line
/// starts with.
#[must_use]
pub fn hex_digest(data: &[u8]) -> String {
    codec::hex::encode(&digest(data))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The form the manifest writes: 64 lowercase hex digits of the digest.
    /// The full set of published vectors is `codec`'s.
    #[test]
    fn hex_digest_is_the_manifest_form() {
        assert_eq!(
            hex_digest(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex_digest(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        let d = digest(b"abc");
        assert_eq!((d[0], d[31]), (0xba, 0xad));
    }
}
