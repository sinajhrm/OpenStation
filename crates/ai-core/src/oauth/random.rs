//! Random bytes from the operating system's own generator: the source for
//! everything in a sign-in that must not be guessable (the PKCE verifier,
//! the `state` and `nonce` values, a host id).
//!
//! - Windows: `BCryptGenRandom` with the system-preferred generator.
//! - Other systems: `/dev/urandom`.
//!
//! A failure is returned as an error. There is no fallback to anything
//! weaker (clock, process id, hash seeds): a sign-in that cannot draw
//! random bytes does not start.

use crate::crypto::b64url_encode;

/// The bytes of a `state` or `nonce` value: 16 (128 bits), 22 characters
/// as text.
pub const STATE_BYTES: usize = 16;

/// Fill `buf` with random bytes.
///
/// # Errors
/// The operating system gave none; the text says which source failed.
pub fn fill(buf: &mut [u8]) -> Result<(), String> {
    fill_os(buf)
}

/// `n_bytes` random bytes as base64url text without padding (for 16 bytes,
/// 22 characters): a `state`, a `nonce`, any value that only has to be
/// unguessable and safe in an address.
///
/// # Errors
/// As [`fill`].
pub fn token(n_bytes: usize) -> Result<String, String> {
    let mut bytes = vec![0u8; n_bytes];
    fill(&mut bytes)?;
    Ok(b64url_encode(&bytes))
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn fill_os(buf: &mut [u8]) -> Result<(), String> {
    use windows_sys::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };

    /// The most bytes asked for in one call: the length is passed as 32
    /// bits.
    const MOST: usize = 1 << 30;

    for part in buf.chunks_mut(MOST) {
        let len = u32::try_from(part.len())
            .map_err(|_| "Windows gave no random bytes (the request was too long)".to_owned())?;
        // SAFETY: `part` is a live, writable buffer of exactly `len` bytes
        // for the whole call, and the function writes nothing beyond them.
        // With BCRYPT_USE_SYSTEM_PREFERRED_RNG the algorithm handle has to
        // be null, as Microsoft's page for BCryptGenRandom says.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                part.as_mut_ptr(),
                len,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        // STATUS_SUCCESS is 0.
        if status != 0 {
            return Err(format!(
                "Windows gave no random bytes (BCryptGenRandom, status 0x{status:08X})"
            ));
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn fill_os(buf: &mut [u8]) -> Result<(), String> {
    use std::io::Read;

    let mut source = std::fs::File::open("/dev/urandom").map_err(|e| {
        format!("this system gave no random bytes (/dev/urandom cannot be opened: {e})")
    })?;
    source
        .read_exact(buf)
        .map_err(|e| format!("this system gave no random bytes (/dev/urandom cannot be read: {e})"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn two_draws_differ_and_fill_whole_buffer() {
        // Two draws of 32 bytes are not the same (they would be once in
        // 2^256 runs).
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        fill(&mut a).unwrap();
        fill(&mut b).unwrap();
        assert_ne!(a, b);

        // A buffer that starts as zeros is filled to its last byte: no
        // stretch of 32 bytes is left all zero (a filled stretch is all
        // zero once in 2^256), the first and the last stretch included,
        // also when the length is not a round number.
        let mut big = vec![0u8; 4096 + 37];
        fill(&mut big).unwrap();
        for (i, stretch) in big.chunks(32).enumerate() {
            if stretch.len() == 32 {
                assert!(stretch.iter().any(|&x| x != 0), "stretch {i} is untouched");
            }
        }
        assert!(big[big.len() - 32..].iter().any(|&x| x != 0));
        // The bytes look random, not like a pattern: nearly every byte
        // value turns up in 4 KiB (about 256 of 256 are expected).
        let mut seen = [false; 256];
        for &x in &big {
            seen[usize::from(x)] = true;
        }
        assert!(seen.iter().filter(|&&s| s).count() > 200);

        // An empty buffer is nothing to do, not an error.
        fill(&mut []).unwrap();
    }

    #[test]
    fn tokens_are_url_safe_text_of_the_right_length_and_differ() {
        let a = token(STATE_BYTES).unwrap();
        let b = token(STATE_BYTES).unwrap();
        assert_eq!(a.len(), 22);
        assert!(
            a.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "{a}"
        );
        assert_ne!(a, b);
        assert_eq!(token(32).unwrap().len(), 43);
        assert_eq!(token(0).unwrap(), "");
    }
}
