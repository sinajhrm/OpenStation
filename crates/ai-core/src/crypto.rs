// Shared-primitive candidate: see docs/completion-plan.md (codec)
//! Hashes, checksums and text encodings the sign-in code needs: SHA-256 and
//! HMAC-SHA-256 (request signing, PKCE), SHA-1 (the file names of a sign-in
//! cache), CRC-32 (binary event streams), hex, base64 and base64url (PKCE,
//! identity tokens).
//!
//! Private to this crate on purpose: no other crate may come to depend on
//! `ai-core` for hashing. SHA-256 and HMAC-SHA-256 are the code of
//! `mcp/src/sign.rs`, written again here because a provider crate does not
//! depend on the protocol crate. Every function is pinned by its published
//! test vectors below.
//!
//! None of this is constant-time, and none of it has to be: nothing here
//! compares a secret with text an attacker chooses.

/// SHA-256's round constants (FIPS 180-4 §4.2.2).
const K256: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// The message with the padding SHA-1 and SHA-256 share (FIPS 180-4
/// §5.1.1): a `1` bit, zeros up to 56 bytes past a 64-byte block, then the
/// length in bits as 64 bits, big-endian.
fn padded(data: &[u8]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&(data.len() as u64).wrapping_mul(8).to_be_bytes());
    msg
}

/// SHA-256 of the bytes (FIPS 180-4).
#[must_use]
pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let msg = padded(data);
    let (blocks, _) = msg.as_chunks::<64>();
    for block in blocks {
        let mut w = [0u32; 64];
        let (words, _) = block.as_chunks::<4>();
        for (i, word) in words.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K256[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

/// HMAC-SHA-256 of `data` under `key` (RFC 2104).
#[must_use]
pub(crate) fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&sha256(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    inner.extend_from_slice(data);
    let mut outer: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&sha256(&inner));
    sha256(&outer)
}

/// SHA-1 of the bytes (FIPS 180-4 §6.1). Only for names that other
/// programs chose to build with it (a sign-in cache's file names); never
/// for anything that has to resist forgery.
#[must_use]
pub(crate) fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    let msg = padded(data);
    let (blocks, _) = msg.as_chunks::<64>();
    for block in blocks {
        let mut w = [0u32; 80];
        let (words, _) = block.as_chunks::<4>();
        for (i, word) in words.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, word) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5a827999),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

/// The table of CRC-32's reflected polynomial `0xEDB88320`, one entry per
/// byte value.
const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut bit = 0;
        while bit < 8 {
            c = if c & 1 == 1 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            bit += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
};

/// CRC-32 of the bytes: the checksum of gzip, zip and PNG (polynomial
/// `0xEDB88320`, start value and final XOR `0xFFFFFFFF`).
#[must_use]
pub(crate) fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xffff_ffff_u32;
    for &byte in data {
        c = CRC32_TABLE[((c ^ u32::from(byte)) & 0xff) as usize] ^ (c >> 8);
    }
    c ^ 0xffff_ffff
}

/// The bytes as hexadecimal text: two lowercase digits each.
#[must_use]
pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

/// Base64's standard alphabet (RFC 4648 §4).
const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Base64's URL-safe alphabet (RFC 4648 §5): the standard one with `-` and
/// `_` as its 62nd and 63rd characters.
const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// "Not a base64 character" in [`B64_VALUES`] and [`B64URL_VALUES`].
const NOT_B64: u8 = 0xff;

/// The value of each byte as a character of `alphabet`, [`NOT_B64`] for the
/// rest.
const fn b64_values(alphabet: &[u8; 64]) -> [u8; 256] {
    let mut values = [NOT_B64; 256];
    let mut n = 0;
    while n < 64 {
        values[alphabet[n] as usize] = n as u8;
        n += 1;
    }
    values
}

/// The value of each byte as a base64 character, [`NOT_B64`] for the rest.
const B64_VALUES: [u8; 256] = b64_values(B64);

/// The same for the URL-safe alphabet.
const B64URL_VALUES: [u8; 256] = b64_values(B64URL);

/// The bytes as base64 text in `alphabet`, with or without the `=` that
/// fill the last group of four.
fn b64_encode_with(alphabet: &[u8; 64], padded: bool, bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (i, shift) in [18u32, 12, 6, 0].iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(alphabet[((n >> shift) & 63) as usize]));
            } else if padded {
                out.push('=');
            }
        }
    }
    out
}

/// The bytes as base64 text (RFC 4648 §4: standard alphabet, padded).
#[must_use]
pub(crate) fn b64_encode(bytes: &[u8]) -> String {
    b64_encode_with(B64, true, bytes)
}

/// The bytes of base64 text in the standard alphabet; `None` when the text
/// is not base64.
///
/// The padding may be left out. When it is there it has to be the right
/// one: one or two `=` that fill the last group of four. Any other
/// character outside the alphabet (white space too) is refused, as RFC 4648
/// §3.3 asks. The unused bits of the last character are not checked, like
/// the project's other decoder (`mcp/src/b64.rs`).
#[must_use]
pub(crate) fn b64_decode(text: &str) -> Option<Vec<u8>> {
    b64_decode_with(&B64_VALUES, text)
}

/// The bytes as base64url text without padding (RFC 4648 §5: the URL-safe
/// alphabet; the trailing `=` left out, as RFC 7636 §3 and Appendix A ask
/// for a PKCE verifier and challenge). Every character of the result is
/// safe in an address, a form and a file name.
#[must_use]
pub(crate) fn b64url_encode(bytes: &[u8]) -> String {
    b64_encode_with(B64URL, false, bytes)
}

/// The bytes of base64url text; `None` when the text is not base64url.
///
/// The rules of [`b64_decode`] with the URL-safe alphabet: the padding is
/// normally left out, and when it is there it has to be the right one. The
/// standard alphabet's `+` and `/` are refused.
#[must_use]
pub(crate) fn b64url_decode(text: &str) -> Option<Vec<u8>> {
    b64_decode_with(&B64URL_VALUES, text)
}

/// The bytes of base64 text whose characters have the values `values`;
/// `None` when the text is not base64 in that alphabet.
fn b64_decode_with(values: &[u8; 256], text: &str) -> Option<Vec<u8>> {
    let all = text.as_bytes();
    let data = match all {
        [rest @ .., b'=', b'='] | [rest @ .., b'='] => rest,
        _ => all,
    };
    let is_padded = data.len() != all.len();
    if (is_padded && !all.len().is_multiple_of(4)) || data.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(data.len() / 4 * 3 + 2);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for &c in data {
        let value = values[usize::from(c)];
        if value == NOT_B64 {
            return None;
        }
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// `len` bytes counting 0, 1, … 250, 0, 1, …: the messages of the
    /// block-edge checks.
    fn counting(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn sha256_fips_vectors() {
        // FIPS 180-4 examples (as in mcp/src/sign.rs).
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
        // The long example: one million times "a".
        assert_eq!(
            hex(&sha256(&vec![b'a'; 1_000_000])),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn sha256_at_the_block_edges() {
        // Lengths around the padding's turning points (55/56 and 119/120
        // bytes) and around one block. Reference values computed with
        // .NET's SHA256 over the same bytes: checks of this code, not facts
        // about anything.
        for (len, want) in [
            (
                55,
                "463eb28e72f82e0a96c0a4cc53690c571281131f672aa229e0d45ae59b598b59",
            ),
            (
                56,
                "da2ae4d6b36748f2a318f23e7ab1dfdf45acdc9d049bd80e59de82a60895f562",
            ),
            (
                63,
                "29af2686fd53374a36b0846694cc342177e428d1647515f078784d69cdb9e488",
            ),
            (
                64,
                "fdeab9acf3710362bd2658cdc9a29e8f9c757fcf9811603a8c447cd1d9151108",
            ),
            (
                65,
                "4bfd2c8b6f1eec7a2afeb48b934ee4b2694182027e6d0fc075074f2fabb31781",
            ),
            (
                119,
                "da18797ed7c3a777f0847f429724a2d8cd5138e6ed2895c3fa1a6d39d18f7ec6",
            ),
            (
                120,
                "f52b23db1fbb6ded89ef42a23ce0c8922c45f25c50b568a93bf1c075420bbb7c",
            ),
        ] {
            assert_eq!(hex(&sha256(&counting(len))), want, "{len} bytes");
        }
    }

    #[test]
    fn hmac_sha256_rfc4231_vectors() {
        // RFC 4231 §4.2, test case 1.
        assert_eq!(
            hex(&hmac_sha256(&[0x0b; 20], b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        // Test case 2 (a key shorter than the hash).
        assert_eq!(
            hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // Test case 3.
        assert_eq!(
            hex(&hmac_sha256(&[0xaa; 20], &[0xdd; 50])),
            "773ea91e36800e46854db8ebd09181a72959098b3ef8c122d9635514ced565fe"
        );
        // Test case 4 (the key 01, 02, … 19 hex).
        let key: Vec<u8> = (1..=25).collect();
        assert_eq!(
            hex(&hmac_sha256(&key, &[0xcd; 50])),
            "82558a389a443c0ea4cc819899f2083a85f0faa3e578f8077a2e3ff46729665b"
        );
        // Test case 6 (a key longer than a block).
        assert_eq!(
            hex(&hmac_sha256(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
        // Test case 7 (key and data longer than a block).
        assert_eq!(
            hex(&hmac_sha256(
                &[0xaa; 131],
                b"This is a test using a larger than block-size key and a larger than \
                  block-size data. The key needs to be hashed before being used by the \
                  HMAC algorithm."
            )),
            "9b09ffa71b942fcb27635fbcd5b0e944bfdc63644f0713938a7f51535c3a35e2"
        );
    }

    #[test]
    fn sha1_known_values() {
        // FIPS 180-4 / RFC 3174 examples: "abc", the 448-bit message, one
        // million times "a"; and the empty message.
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(&sha1(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        assert_eq!(
            hex(&sha1(&vec![b'a'; 1_000_000])),
            "34aa973cd4c4daa4f61eeb2bdbad27316534016f"
        );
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
    fn sha1_at_the_block_edges() {
        // As `sha256_at_the_block_edges`; reference values from .NET's SHA1.
        for (len, want) in [
            (55, "8ae2d46729cfe68ff927af5eec9c7d1b66d65ac2"),
            (56, "636e2ec698dac903498e648bd2f3af641d3c88cb"),
            (63, "6d942da0c4392b123528f2905c713a3ce28364bd"),
            (64, "c6138d514ffa2135bfce0ed0b8fac65669917ec7"),
            (65, "69bd728ad6e13cd76ff19751fde427b00e395746"),
            (119, "41c89d06001bab4ab78736b44efe7ce18ce6ae08"),
            (120, "d3dbd653bd8597b7475321b60a36891278e6a04a"),
        ] {
            assert_eq!(hex(&sha1(&counting(len))), want, "{len} bytes");
        }
    }

    #[test]
    fn crc32_check_value() {
        // The check value every CRC-32 catalogue lists for "123456789".
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
        // One changed bit changes the sum.
        assert_ne!(crc32(b"123456788"), 0xcbf4_3926);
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

    #[test]
    fn hex_is_two_lowercase_digits_a_byte() {
        assert_eq!(hex(&[]), "");
        assert_eq!(hex(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
        assert_eq!(hex(&[0xde, 0xad, 0xbe, 0xef]), "deadbeef");
    }

    #[test]
    fn base64_round_trip_and_rfc4648_vectors() {
        // RFC 4648 §10.
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(b64_encode(plain.as_bytes()), coded);
            assert_eq!(b64_decode(coded).unwrap(), plain.as_bytes());
            // The same text without its padding.
            assert_eq!(
                b64_decode(coded.trim_end_matches('=')).unwrap(),
                plain.as_bytes()
            );
        }
        // Every byte value, at every length up to 256: both `+` and `/`
        // come up, and all three paddings.
        let all: Vec<u8> = (0..=255).collect();
        for len in 0..=all.len() {
            let coded = b64_encode(&all[..len]);
            assert_eq!(coded.len(), len.div_ceil(3) * 4);
            assert_eq!(b64_decode(&coded).unwrap(), &all[..len], "{len} bytes");
        }
        let coded = b64_encode(&all);
        assert!(coded.starts_with("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8gISIj"));
        assert!(coded.ends_with("8PHy8/T19vf4+fr7/P3+/w=="));
    }

    #[test]
    fn base64_refuses_what_is_not_base64() {
        // Characters outside the alphabet: white space, the URL-safe
        // alphabet's "-" and "_", a letter that is not ASCII.
        let outside = ["not base64!", "Zm9v\n", "Zm9v Zm9v", "Zm-_", "Zm9v\u{e9}"];
        // A lone character carries no byte.
        let too_short = ["Z", "Zm9vY"];
        // Padding that does not fill the last group, more than two "=",
        // and "=" in the middle.
        let bad_padding = ["Zg=", "Zm8==", "Zm9v=", "Zg===", "====", "Zg==Zg==", "Z=9v"];
        for bad in outside.iter().chain(&too_short).chain(&bad_padding) {
            assert_eq!(b64_decode(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn b64url_rfc4648_vectors() {
        // RFC 4648 §10, written in the URL-safe alphabet of §5 without the
        // padding. None of these seven uses the 62nd or 63rd character, so
        // only the padding differs from the standard form.
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg"),
            ("fo", "Zm8"),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg"),
            ("fooba", "Zm9vYmE"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(b64url_encode(plain.as_bytes()), coded);
            assert_eq!(b64url_decode(coded).unwrap(), plain.as_bytes());
        }
        // The two characters that differ: values 62 and 63 are "-" and "_"
        // where the standard alphabet has "+" and "/".
        assert_eq!(b64_encode(&[0xfb, 0xff]), "+/8=");
        assert_eq!(b64url_encode(&[0xfb, 0xff]), "-_8");
        assert_eq!(b64url_decode("-_8").unwrap(), [0xfb, 0xff]);
        // RFC 7636 Appendix B: the 32 octets of its example and the
        // verifier they encode to.
        let octets = [
            116, 24, 223, 180, 151, 153, 224, 37, 79, 250, 96, 125, 216, 173, 187, 186, 22, 212,
            37, 77, 105, 214, 191, 240, 91, 88, 5, 88, 83, 132, 141, 121,
        ];
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(b64url_encode(&octets), verifier);
        assert_eq!(b64url_decode(verifier).unwrap(), octets);
    }

    #[test]
    fn b64url_round_trip_no_padding() {
        // Every byte value, at every length up to 256: the text is the
        // standard form with "-" for "+", "_" for "/" and no "=", it holds
        // nothing but the URL-safe alphabet, and it reads back.
        let all: Vec<u8> = (0..=255).collect();
        let mut seen_minus = false;
        let mut seen_underscore = false;
        for len in 0..=all.len() {
            let coded = b64url_encode(&all[..len]);
            assert_eq!(coded.len(), (len * 4).div_ceil(3), "{len} bytes");
            assert!(
                coded
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
                "{coded}"
            );
            let standard = b64_encode(&all[..len]);
            assert_eq!(
                coded,
                standard
                    .trim_end_matches('=')
                    .replace('+', "-")
                    .replace('/', "_")
            );
            seen_minus |= coded.contains('-');
            seen_underscore |= coded.contains('_');
            assert_eq!(b64url_decode(&coded).unwrap(), &all[..len], "{len} bytes");
        }
        assert!(seen_minus && seen_underscore);
    }

    #[test]
    fn b64url_refuses_what_is_not_base64url() {
        // The standard alphabet's "+" and "/", white space, a lone
        // character, and padding that does not fill the last group.
        for bad in [
            "+/8",
            "Zm+_",
            "Zm9v\n",
            "Zm9v Zm9v",
            "Z",
            "Zm9vY",
            "Zg=",
            "Zm9v=",
            "Z=9v",
        ] {
            assert_eq!(b64url_decode(bad), None, "{bad:?}");
        }
        // The right padding is accepted, as in the standard decoder.
        assert_eq!(b64url_decode("Zg==").unwrap(), b"f");
        assert_eq!(b64url_decode("-_8=").unwrap(), [0xfb, 0xff]);
    }
}
