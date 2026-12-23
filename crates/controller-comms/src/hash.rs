//! Hashes and base64 for the RWS client, written here so the crate needs
//! no dependency: MD5 and SHA-256 for HTTP digest sign-in (RFC 7616),
//! SHA-1 and base64 for the WebSocket handshake (RFC 6455) and for Basic
//! sign-in. Each is pinned by its standard's own test vectors below; a
//! slip in a constant or in the schedule fails them.
//!
//! MD5 and SHA-1 are used only because those protocols name them. Neither
//! may be used to protect anything.
// Shared-primitive candidate: see docs/completion-plan.md (codec)
#![cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "digest.rs uses MD5, SHA-256, hex and base64; SHA-1 and the base64 reader wait for ws.rs (M6-a3) and the mock"
    )
)]

/// Feeds `data` to `each` as 64-byte blocks, padded as MD5, SHA-1 and
/// SHA-256 all pad: a 0x80 byte, zeros, then the bit length in the last
/// eight bytes (RFC 1321 section 3.1-3.2, RFC 3174 section 4, FIPS 180-4
/// section 5.1.1). MD5 writes the length low byte first, the SHA family
/// high byte first.
fn padded_blocks(data: &[u8], length_big_endian: bool, mut each: impl FnMut(&[u8; 64])) {
    let (blocks, rem) = data.as_chunks::<64>();
    for block in blocks {
        each(block);
    }
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut tail = [0u8; 128];
    tail[..rem.len()].copy_from_slice(rem);
    tail[rem.len()] = 0x80;
    // One block when the 0x80 byte and the length still fit, else two.
    let end = if rem.len() + 1 + 8 <= 64 { 64 } else { 128 };
    let length = if length_big_endian {
        bit_len.to_be_bytes()
    } else {
        bit_len.to_le_bytes()
    };
    tail[end - 8..end].copy_from_slice(&length);
    let (tail_blocks, _) = tail[..end].as_chunks::<64>();
    for block in tail_blocks {
        each(block);
    }
}

/// The 32-bit words of a block, low byte first (MD5) or high byte first.
fn words<const N: usize>(block: &[u8; 64], big_endian: bool) -> [u32; N] {
    let mut out = [0u32; N];
    for (word, bytes) in out.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = if big_endian {
            u32::from_be_bytes(*bytes)
        } else {
            u32::from_le_bytes(*bytes)
        };
    }
    out
}

// ---- MD5 (RFC 1321) ---------------------------------------------------------

/// RFC 1321 section 3.4: `T[i]` is the integer part of 4294967296 times
/// abs(sin(i)), i in radians. A test recomputes the table from that rule.
#[rustfmt::skip] // four per line, like the reference code's rounds
const MD5_T: [u32; 64] = [
    0xd76a_a478, 0xe8c7_b756, 0x2420_70db, 0xc1bd_ceee,
    0xf57c_0faf, 0x4787_c62a, 0xa830_4613, 0xfd46_9501,
    0x6980_98d8, 0x8b44_f7af, 0xffff_5bb1, 0x895c_d7be,
    0x6b90_1122, 0xfd98_7193, 0xa679_438e, 0x49b4_0821,
    0xf61e_2562, 0xc040_b340, 0x265e_5a51, 0xe9b6_c7aa,
    0xd62f_105d, 0x0244_1453, 0xd8a1_e681, 0xe7d3_fbc8,
    0x21e1_cde6, 0xc337_07d6, 0xf4d5_0d87, 0x455a_14ed,
    0xa9e3_e905, 0xfcef_a3f8, 0x676f_02d9, 0x8d2a_4c8a,
    0xfffa_3942, 0x8771_f681, 0x6d9d_6122, 0xfde5_380c,
    0xa4be_ea44, 0x4bde_cfa9, 0xf6bb_4b60, 0xbebf_bc70,
    0x289b_7ec6, 0xeaa1_27fa, 0xd4ef_3085, 0x0488_1d05,
    0xd9d4_d039, 0xe6db_99e5, 0x1fa2_7cf8, 0xc4ac_5665,
    0xf429_2244, 0x432a_ff97, 0xab94_23a7, 0xfc93_a039,
    0x655b_59c3, 0x8f0c_cc92, 0xffef_f47d, 0x8584_5dd1,
    0x6fa8_7e4f, 0xfe2c_e6e0, 0xa301_4314, 0x4e08_11a1,
    0xf753_7e82, 0xbd3a_f235, 0x2ad7_d2bb, 0xeb86_d391,
];

/// Left-rotation amounts of the four rounds (RFC 1321 section 3.4).
const MD5_S: [[u32; 4]; 4] = [
    [7, 12, 17, 22],
    [5, 9, 14, 20],
    [4, 11, 16, 23],
    [6, 10, 15, 21],
];

/// MD5 of `data` (RFC 1321). For HTTP digest sign-in only.
#[must_use]
pub(crate) fn md5(data: &[u8]) -> [u8; 16] {
    let mut h: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    padded_blocks(data, false, |block| md5_block(&mut h, block));
    let mut out = [0u8; 16];
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *bytes = word.to_le_bytes();
    }
    out
}

fn md5_block(h: &mut [u32; 4], block: &[u8; 64]) {
    let m: [u32; 16] = words(block, false);
    let [mut a, mut b, mut c, mut d] = *h;
    for i in 0..64 {
        let round = i / 16;
        let (f, g) = match round {
            0 => ((b & c) | (!b & d), i),
            1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
            2 => (b ^ c ^ d, (3 * i + 5) % 16),
            _ => (c ^ (b | !d), (7 * i) % 16),
        };
        let sum = a.wrapping_add(f).wrapping_add(MD5_T[i]).wrapping_add(m[g]);
        a = d;
        d = c;
        c = b;
        b = b.wrapping_add(sum.rotate_left(MD5_S[round][i % 4]));
    }
    h[0] = h[0].wrapping_add(a);
    h[1] = h[1].wrapping_add(b);
    h[2] = h[2].wrapping_add(c);
    h[3] = h[3].wrapping_add(d);
}

// ---- SHA-1 (RFC 3174) -------------------------------------------------------

/// SHA-1 of `data` (RFC 3174). For the WebSocket handshake only.
#[must_use]
pub(crate) fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xefcd_ab89,
        0x98ba_dcfe,
        0x1032_5476,
        0xc3d2_e1f0,
    ];
    padded_blocks(data, true, |block| sha1_block(&mut h, block));
    let mut out = [0u8; 20];
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *bytes = word.to_be_bytes();
    }
    out
}

fn sha1_block(h: &mut [u32; 5], block: &[u8; 64]) {
    let mut w = [0u32; 80];
    let first: [u32; 16] = words(block, true);
    w[..16].copy_from_slice(&first);
    for t in 16..80 {
        w[t] = (w[t - 3] ^ w[t - 8] ^ w[t - 14] ^ w[t - 16]).rotate_left(1);
    }
    let [mut a, mut b, mut c, mut d, mut e] = *h;
    for (t, word) in w.iter().enumerate() {
        // RFC 3174 section 5: the function and constant of each 20 rounds.
        let (f, k) = match t / 20 {
            0 => ((b & c) | (!b & d), 0x5a82_7999),
            1 => (b ^ c ^ d, 0x6ed9_eba1),
            2 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
            _ => (b ^ c ^ d, 0xca62_c1d6_u32),
        };
        let temp = a
            .rotate_left(5)
            .wrapping_add(f)
            .wrapping_add(e)
            .wrapping_add(*word)
            .wrapping_add(k);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = temp;
    }
    h[0] = h[0].wrapping_add(a);
    h[1] = h[1].wrapping_add(b);
    h[2] = h[2].wrapping_add(c);
    h[3] = h[3].wrapping_add(d);
    h[4] = h[4].wrapping_add(e);
}

// ---- SHA-256 (FIPS 180-4) ---------------------------------------------------
//
// The tables and the compression round are a copy of `backup::sha256`:
// this crate must not depend on `backup`.

/// First 32 bits of the fractional parts of the cube roots of the first
/// 64 primes (FIPS 180-4 section 4.2.2).
#[rustfmt::skip] // keep the table compact so it reads like the spec's
const SHA256_K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
    0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
    0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
    0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
    0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
    0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
    0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
    0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
    0xc671_78f2,
];

/// Initial hash value (FIPS 180-4 section 5.3.3).
#[rustfmt::skip] // keep the table compact so it reads like the spec's
const SHA256_H0: [u32; 8] = [
    0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab,
    0x5be0_cd19,
];

/// SHA-256 of `data` (FIPS 180-4).
#[must_use]
pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h = SHA256_H0;
    padded_blocks(data, true, |block| sha256_block(&mut h, block));
    let mut out = [0u8; 32];
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *bytes = word.to_be_bytes();
    }
    out
}

/// One compression round over a 64-byte block (FIPS 180-4 section 6.2.2).
fn sha256_block(h: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    let first: [u32; 16] = words(block, true);
    w[..16].copy_from_slice(&first);
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let t1 = hh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[i])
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
    h[0] = h[0].wrapping_add(a);
    h[1] = h[1].wrapping_add(b);
    h[2] = h[2].wrapping_add(c);
    h[3] = h[3].wrapping_add(d);
    h[4] = h[4].wrapping_add(e);
    h[5] = h[5].wrapping_add(f);
    h[6] = h[6].wrapping_add(g);
    h[7] = h[7].wrapping_add(hh);
}

// ---- Text forms -------------------------------------------------------------

/// `bytes` as lowercase hex, the form HTTP digest uses for hashes.
#[must_use]
pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

/// The base64 alphabet of RFC 4648 section 4 (the standard one).
const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `bytes` as base64 with padding (RFC 4648 section 4).
#[must_use]
pub(crate) fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        let group = (u32::from(b0) << 16) | (u32::from(b1) << 8) | u32::from(b2);
        for (i, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
            if i <= chunk.len() {
                out.push(char::from(BASE64[((group >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The bytes of padded base64 text (RFC 4648 section 4). `None` when the
/// text is not exactly that: a character outside the alphabet, a length
/// that is not a multiple of four, padding anywhere but the end, or
/// padding bits that are not zero.
#[must_use]
pub(crate) fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let raw = text.as_bytes();
    if !raw.len().is_multiple_of(4) {
        return None;
    }
    let padding = raw.iter().rev().take_while(|b| **b == b'=').count();
    if padding > 2 {
        return None;
    }
    let digits = &raw[..raw.len() - padding];
    let mut out = Vec::with_capacity(digits.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for byte in digits {
        let value = BASE64.iter().position(|a| a == byte)?;
        acc = ((acc << 6) | u32::try_from(value).ok()?) & 0x00ff_ffff;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((acc >> bits) & 0xff).ok()?);
        }
    }
    // What is left over must be the zero bits the last digit pads with.
    if acc & ((1 << bits) - 1) != 0 {
        return None;
    }
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// RFC 1321 appendix A.5, the whole test suite.
    #[test]
    fn md5_rfc1321_vectors() {
        let digits = "1234567890".repeat(8);
        for (text, want) in [
            ("", "d41d8cd98f00b204e9800998ecf8427e"),
            ("a", "0cc175b9c0f1b6a831c399e269772661"),
            ("abc", "900150983cd24fb0d6963f7d28e17f72"),
            ("message digest", "f96b697d7cb7938d525a2f31aaf161d0"),
            (
                "abcdefghijklmnopqrstuvwxyz",
                "c3fcd3d76192e4007dfb496cca67e13b",
            ),
            (
                "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
                "d174ab98d277d9f5a5611c2c9f419d9f",
            ),
            (digits.as_str(), "57edf4a22be3c955ac49da2e2107b67a"),
        ] {
            assert_eq!(hex(&md5(text.as_bytes())), want, "MD5 of {text:?}");
        }
    }

    /// The constant table against the rule that defines it (RFC 1321
    /// section 3.4), so a mistyped entry cannot hide behind the vectors.
    #[test]
    fn md5_table_follows_the_sine_rule() {
        for (i, entry) in MD5_T.iter().enumerate() {
            let x = ((i + 1) as f64).sin().abs() * 4_294_967_296.0;
            assert_eq!(*entry, x.floor() as u32, "T[{}]", i + 1);
        }
    }

    /// RFC 3174 section 7.3: TEST1 ("abc") and TEST2, and the empty
    /// message.
    #[test]
    fn sha1_rfc3174_abc() {
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&sha1(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
    }

    /// FIPS 180-4 examples: "abc", the empty message, the two-block
    /// message and one million 'a'.
    #[test]
    fn sha256_abc() {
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
        assert_eq!(
            hex(&sha256(&vec![b'a'; 1_000_000])),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    /// Lengths around the 55/56/64-byte edges take the one-block and the
    /// two-block padding paths; every length must give its own digest in
    /// every hash, and a longer input must not read like a shorter one.
    #[test]
    fn padding_edges_give_distinct_digests() {
        let data = [0x61u8; 130];
        let mut seen = std::collections::BTreeSet::new();
        for len in [0, 1, 54, 55, 56, 57, 63, 64, 65, 119, 120, 127, 128, 129] {
            assert!(seen.insert(hex(&md5(&data[..len]))), "MD5, {len} bytes");
            assert!(seen.insert(hex(&sha1(&data[..len]))), "SHA-1, {len} bytes");
            assert!(
                seen.insert(hex(&sha256(&data[..len]))),
                "SHA-256, {len} bytes"
            );
        }
        // Known answers at the two-block edge (56 bytes of 'a'), computed
        // with an independent implementation (.NET's HashAlgorithm).
        assert_eq!(hex(&md5(&data[..56])), "3b0c8ac703f828b04c6c197006d17218");
        assert_eq!(
            hex(&sha1(&data[..56])),
            "c2db330f6083854c99d4b5bfb6e8f29f201be699"
        );
        assert_eq!(
            hex(&sha256(&data[..56])),
            "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a"
        );
    }

    /// RFC 4648 section 10.
    #[test]
    fn base64_rfc4648_vectors() {
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64_encode(plain.as_bytes()), coded);
            assert_eq!(base64_decode(coded).unwrap(), plain.as_bytes());
        }
    }

    #[test]
    fn base64_roundtrip() {
        // Every byte value, at every length from 0 to 67 (all three
        // padding cases, many times over).
        let bytes: Vec<u8> = (0..=255u8).cycle().skip(3).take(67).collect();
        let all: Vec<u8> = (0..=255u8).collect();
        assert_eq!(base64_decode(&base64_encode(&all)).unwrap(), all);
        for len in 0..=bytes.len() {
            let coded = base64_encode(&bytes[..len]);
            assert_eq!(coded.len(), len.div_ceil(3) * 4);
            assert_eq!(base64_decode(&coded).unwrap(), &bytes[..len], "{len} bytes");
        }
        // Not base64: a foreign character, a short group, padding in the
        // middle, too much padding, and non-zero padding bits ("Zh==").
        for bad in [
            "Zm9v!A==", "Zm9", "Zg==Zg==", "Z===", "Zh==", "Zm9=", " Zg==",
        ] {
            assert_eq!(base64_decode(bad), None, "{bad:?}");
        }
    }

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
