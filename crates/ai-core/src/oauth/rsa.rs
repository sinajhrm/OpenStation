// Shared-primitive candidate: see docs/completion-plan.md (codec)
//! Checking an RSA signature over SHA-256 (RSASSA-PKCS1-v1_5, the `RS256`
//! of an identity token), with whole numbers written here: no RSA crate.
//!
//! **Only public values pass through this code**: a server's published key,
//! a token's signature, and, for the mock sign-in server and the tests, the
//! key that RFC 7515 Appendix A.2 prints in full. So nothing here runs in
//! constant time, and nothing has to: there is no secret whose bits the
//! running time could give away. For the same reason **this code must never
//! be given a real private key**: [`sign_sha256`] takes as long as the bits
//! of the exponent make it take, and it has none of the protections a real
//! signer needs.
//!
//! The check is RFC 8017 §8.2.2 (RSASSA-PKCS1-V1_5-VERIFY), step by step:
//!
//! 1. "Length checking: If the length of the signature S is not k octets,
//!    output "invalid signature" and stop", where k is "the length in
//!    octets of the RSA modulus n".
//! 2. `s = OS2IP (S)`, then `m = RSAVP1 ((n, e), s)`, which is
//!    `m = s^e mod n` and fails when "the signature representative s is not
//!    between 0 and n - 1" (§5.2.2), then `EM = I2OSP (m, k)`.
//! 3. `EM' = EMSA-PKCS1-V1_5-ENCODE (M, k)`: the encoding of the message
//!    this side builds itself (§9.2): "EM = 0x00 || 0x01 || PS || 0x00 ||
//!    T", where PS is "emLen - tLen - 3 octets with hexadecimal value 0xff"
//!    ("The length of PS will be at least 8 octets") and T is, for SHA-256,
//!    "(0x)30 31 30 0d 06 09 60 86 48 01 65 03 04 02 01 05 00 04 20 || H".
//! 4. "Compare the encoded message EM and the second encoded message EM'.
//!    If they are the same, output "valid signature"; otherwise, output
//!    "invalid signature"."
//!
//! Step 4 compares the two encoded messages whole. The padding of the
//! signer's encoded message is never read apart, so there is no reader of
//! padding to fool with a short padding and bytes after the hash.
//!
//! What a key may cost is bounded before any arithmetic: the modulus has
//! [`MIN_MODULUS_BITS`] to [`MAX_MODULUS_BITS`] bits and the public
//! exponent is 65537, so a check is about thirty multiplications of numbers
//! of at most 4096 bits (and, to set a key up, some thousand doublings).
//!
//! The arithmetic is Montgomery multiplication on 64-bit limbs (the limbs
//! of a number are kept lowest first), which needs an odd modulus; an RSA
//! modulus is the product of two odd primes.

use crate::crypto::sha256;
use std::cmp::Ordering;

/// The smallest modulus accepted, in bits. RFC 7518 §3.3, for RS256: "A
/// key of size 2048 bits or larger MUST be used with these algorithms."
pub(crate) const MIN_MODULUS_BITS: usize = 2048;

/// The largest modulus accepted, in bits: an OpenStation limit, so that a
/// key set cannot make a check slow.
pub(crate) const MAX_MODULUS_BITS: usize = 4096;

/// The public exponent 65537 as octets (RFC 7518 §6.3.1.2: "the three
/// octets [1, 0, 1]"). The only one accepted.
const F4: [u8; 3] = [1, 0, 1];

/// What comes before the hash in T for SHA-256 (RFC 8017 §9.2, note 1).
const SHA256_PREFIX: [u8; 19] = [
    0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05,
    0x00, 0x04, 0x20,
];

/// The modulus of the RSA key that RFC 7515 Appendix A.2 prints (base64url,
/// 2048 bits). Its private exponent is printed there too, so anyone can
/// sign with this key: it is for the mock sign-in server and for tests,
/// and no real server's key.
pub(crate) const RFC7515_A2_N: &str = "ofgWCuLjybRlzo0tZWJjNiuSfb4p4fAkd_wWJcyQoTbji9k0l8W26mPddx\
     HmfHQp-Vaw-4qPCJrcS2mJPMEzP1Pt0Bm4d4QlL-yRT-SFd2lZS-pCgNMs\
     D1W_YpRPEwOWvG6b32690r2jZ47soMZo9wGzjb_7OMg0LOL-bSf63kpaSH\
     SXndS5z5rexMdbBYUsLA9e-KXBdQOS-UTo7WTBEMa2R2CapHg665xsmtdV\
     MTBQY4uDZlxvb3qCo5ZwKh9kG4LT6_I5IhlJH7aGhyxXFvUK-DWNmoudF8\
     NAco9_h9iaGNj8q2ethFkMLs91kzk2PAcDTW9gb54h4FRWyuXpoQ";

/// The public exponent of the RFC 7515 Appendix A.2 key (base64url).
pub(crate) const RFC7515_A2_E: &str = "AQAB";

/// The private exponent of the RFC 7515 Appendix A.2 key (base64url), as
/// published: see [`RFC7515_A2_N`].
pub(crate) const RFC7515_A2_D: &str = "Eq5xpGnNCivDflJsRQBXHx1hdR1k6Ulwe2JZD50LpXyWPEAeP88vLNO97I\
     jlA7_GQ5sLKMgvfTeXZx9SE-7YwVol2NXOoAJe46sui395IW_GO-pWJ1O0\
     BkTGoVEn2bKVRUCgu-GjBVaYLU6f3l9kJfFNS3E0QbVdxzubSu3Mkqzjkn\
     439X0M_V51gfpRLI9JYanrC4D4qAdGcopV_0ZHHzQlBjudU2QvXt4ehNYT\
     CBr6XCLQUShb1juUO1ZdiYoFaFQT5Tw8bGUl_x_jTj3ccPDVZFD9pIuhLh\
     BOneufuBiB4cS98l2SR_RQyGWSeWjnczT0QU91p1DhOVRuOopznQ";

/// The octets without the zero octets in front.
fn without_leading_zeros(bytes: &[u8]) -> &[u8] {
    let zeros = bytes.iter().take_while(|b| **b == 0).count();
    &bytes[zeros..]
}

/// How many bits the number written by these octets has (the octets
/// without zero octets in front).
fn bit_length(bytes: &[u8]) -> usize {
    match bytes.first() {
        Some(first) => (bytes.len() - 1) * 8 + (8 - first.leading_zeros() as usize),
        None => 0,
    }
}

/// The number these octets write, most significant first (OS2IP, RFC 8017
/// §4.2), as `width` limbs. The callers pass at most `8 * width` octets;
/// octets beyond that are not read.
fn limbs(bytes: &[u8], width: usize) -> Vec<u64> {
    let mut out = vec![0u64; width];
    for (i, byte) in bytes.iter().rev().enumerate() {
        if let Some(limb) = out.get_mut(i / 8) {
            *limb |= u64::from(*byte) << (8 * (i % 8));
        }
    }
    out
}

/// The number as `len` octets, most significant first (I2OSP, RFC 8017
/// §4.1). The callers pass a number below a modulus of `len` octets, so it
/// fits.
fn octets(limbs: &[u64], len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    for (i, byte) in out.iter_mut().rev().enumerate() {
        if let Some(limb) = limbs.get(i / 8) {
            *byte = (limb >> (8 * (i % 8))) as u8;
        }
    }
    out
}

/// Compare two numbers of the same width.
fn compare(a: &[u64], b: &[u64]) -> Ordering {
    a.iter().rev().cmp(b.iter().rev())
}

/// `a -= b` for numbers of the same width, wrapping at that width.
fn subtract(a: &mut [u64], b: &[u64]) {
    let mut borrow = false;
    for (x, y) in a.iter_mut().zip(b) {
        let (d, under) = x.overflowing_sub(*y);
        let (d, under_too) = d.overflowing_sub(u64::from(borrow));
        *x = d;
        borrow = under || under_too;
    }
}

/// `x = 2x mod n`, for `x < n`.
fn double(x: &mut [u64], n: &[u64]) {
    let mut carry = 0u64;
    for limb in x.iter_mut() {
        let next = *limb >> 63;
        *limb = (*limb << 1) | carry;
        carry = next;
    }
    // 2x < 2n: one subtraction brings it below n, also when the doubling
    // ran over the width.
    if carry == 1 || compare(x, n) != Ordering::Less {
        subtract(x, n);
    }
}

/// An odd modulus with what Montgomery multiplication needs.
///
/// With `R = 2^(64 * width)`, the Montgomery form of `a` is `aR mod n`;
/// [`Modulus::mul`] gives `abR^-1 mod n`, so the product of two numbers in
/// that form is again in that form.
#[derive(Debug)]
struct Modulus {
    /// The modulus.
    n: Vec<u64>,
    /// `-n^-1 mod 2^64`.
    n0_inv: u64,
    /// `R^2 mod n`: multiplying by it brings a number into Montgomery form.
    r2: Vec<u64>,
}

impl Modulus {
    /// The modulus these octets write (most significant first); `None`
    /// when it is even or below 3.
    fn new(n: &[u8]) -> Option<Self> {
        let n = without_leading_zeros(n);
        if n.last()? & 1 == 0 || n == [1] {
            return None;
        }
        let width = n.len().div_ceil(8);
        let n = limbs(n, width);
        let n0 = *n.first()?;
        // Newton's iteration for the inverse of an odd number modulo 2^64:
        // `n0 * n0 = 1 (mod 8)`, and each round doubles the bits that are
        // right (3, 6, 12, 24, 48, 96).
        let mut inv = n0;
        for _ in 0..5 {
            inv = inv.wrapping_mul(2u64.wrapping_sub(n0.wrapping_mul(inv)));
        }
        // R^2 mod n: 1, doubled 2 * 64 * width times.
        let mut r2 = limbs(&[1], width);
        for _ in 0..2 * 64 * width {
            double(&mut r2, &n);
        }
        Some(Self {
            n,
            n0_inv: inv.wrapping_neg(),
            r2,
        })
    }

    /// `a * b * R^-1 mod n`, for numbers of its width of which at least
    /// one is below `n` (Montgomery multiplication, one limb of `b` at a
    /// time). The answer is below `n`.
    fn mul(&self, a: &[u64], b: &[u64]) -> Vec<u64> {
        // The running sum is `t` with one more limb, `top`, above it.
        let mut t = vec![0u64; self.n.len()];
        let mut top = 0u64;
        for &limb in b {
            // t += a * limb
            let mut carry = 0u64;
            for (tj, &aj) in t.iter_mut().zip(a) {
                let sum = u128::from(*tj) + u128::from(aj) * u128::from(limb) + u128::from(carry);
                *tj = sum as u64;
                carry = (sum >> 64) as u64;
            }
            let sum = u128::from(top) + u128::from(carry);
            let (high, over) = (sum as u64, (sum >> 64) as u64);
            // t += m * n, with the m that makes the lowest limb zero ...
            let m = t
                .first()
                .copied()
                .unwrap_or_default()
                .wrapping_mul(self.n0_inv);
            let mut carry = 0u64;
            for (tj, &nj) in t.iter_mut().zip(&self.n) {
                let sum = u128::from(*tj) + u128::from(m) * u128::from(nj) + u128::from(carry);
                *tj = sum as u64;
                carry = (sum >> 64) as u64;
            }
            let sum = u128::from(high) + u128::from(carry);
            // ... and that zero limb dropped: t /= 2^64.
            t.copy_within(1.., 0);
            if let Some(last) = t.last_mut() {
                *last = sum as u64;
            }
            top = over + (sum >> 64) as u64;
        }
        // The sum is below 2n.
        if top != 0 || compare(&t, &self.n) != Ordering::Less {
            subtract(&mut t, &self.n);
        }
        t
    }

    /// `base^exponent mod n`, for `base` of its width; the exponent as
    /// octets, most significant first.
    fn pow(&self, base: &[u64], exponent: &[u8]) -> Vec<u64> {
        let one = limbs(&[1], self.n.len());
        // Into Montgomery form (and below n, whatever the base was).
        let base = self.mul(base, &self.r2);
        // 1 in Montgomery form, then square and multiply, bit by bit.
        let mut acc = self.mul(&one, &self.r2);
        for byte in without_leading_zeros(exponent) {
            for bit in (0..8).rev() {
                acc = self.mul(&acc, &acc);
                if (byte >> bit) & 1 == 1 {
                    acc = self.mul(&acc, &base);
                }
            }
        }
        // Out of Montgomery form.
        self.mul(&acc, &one)
    }
}

/// The encoded message of `message` for a modulus of `em_len` octets:
/// EMSA-PKCS1-v1_5 with SHA-256 (RFC 8017 §9.2). `None` when `em_len` is
/// too short for it (step 3: "If emLen < tLen + 11, output "intended
/// encoded message length too short"").
fn encoded(message: &[u8], em_len: usize) -> Option<Vec<u8>> {
    let hash = sha256(message);
    let t_len = SHA256_PREFIX.len() + hash.len();
    if em_len < t_len + 11 {
        return None;
    }
    let mut em = Vec::with_capacity(em_len);
    em.extend_from_slice(&[0x00, 0x01]);
    // PS: emLen - tLen - 3 octets of 0xff.
    em.resize(em_len - t_len - 1, 0xff);
    em.push(0x00);
    em.extend_from_slice(&SHA256_PREFIX);
    em.extend_from_slice(&hash);
    Some(em)
}

/// An RSA public key that may check an RS256 signature.
#[derive(Debug)]
pub(crate) struct PublicKey {
    modulus: Modulus,
    /// The length of the modulus in octets (the k of RFC 8017).
    k: usize,
}

impl PublicKey {
    /// The key with modulus `n` and public exponent `e`, each as octets,
    /// most significant first. Zero octets in front are not counted (RFC
    /// 7518 §6.3.1.1 notes that "some cryptographic libraries prefix an
    /// extra zero-valued octet to the modulus representations they
    /// return").
    ///
    /// # Errors
    /// What is wrong with the key, as the end of a sentence about it: a
    /// modulus of fewer than [`MIN_MODULUS_BITS`] or more than
    /// [`MAX_MODULUS_BITS`] bits, an exponent other than 65537, an even
    /// modulus. The size is looked at first, so a huge modulus costs
    /// nothing.
    pub(crate) fn new(n: &[u8], e: &[u8]) -> Result<Self, String> {
        let n = without_leading_zeros(n);
        let bits = bit_length(n);
        if !(MIN_MODULUS_BITS..=MAX_MODULUS_BITS).contains(&bits) {
            return Err(format!(
                "its modulus has {bits} bits, and only {MIN_MODULUS_BITS} to \
                 {MAX_MODULUS_BITS} are accepted"
            ));
        }
        if without_leading_zeros(e) != F4 {
            return Err("its exponent is not 65537, the only one accepted".to_owned());
        }
        let modulus = Modulus::new(n).ok_or_else(|| {
            "its modulus is an even number, so it is not an RSA modulus".to_owned()
        })?;
        Ok(Self {
            modulus,
            k: n.len(),
        })
    }

    /// Whether `signature` is this key's RS256 signature of `message`
    /// (RFC 8017 §8.2.2; the steps are at the top of this file).
    pub(crate) fn verify_sha256(&self, message: &[u8], signature: &[u8]) -> bool {
        // Step 1: the length.
        if signature.len() != self.k {
            return false;
        }
        // Step 2: s, which has to be below n, then m = s^e mod n, then EM.
        let s = limbs(signature, self.modulus.n.len());
        if compare(&s, &self.modulus.n) != Ordering::Less {
            return false;
        }
        let em = octets(&self.modulus.pow(&s, &F4), self.k);
        // Steps 3 and 4: the encoded message built here, compared whole.
        // (Public values on both sides: `==` may stop at the first octet
        // that differs.)
        encoded(message, self.k).is_some_and(|expected| expected == em)
    }
}

/// The RS256 signature of `message` with the private exponent `d` of the
/// key with modulus `n` (octets, most significant first): RFC 8017 §8.2.1,
/// `s = m^d mod n` of the encoded message. `None` for a modulus that is
/// even or too short for the encoding.
///
/// **For the mock sign-in server and the tests, with the published key of
/// RFC 7515 Appendix A.2 only.** Never give it a real private key: see the
/// top of this file.
pub(crate) fn sign_sha256(n: &[u8], d: &[u8], message: &[u8]) -> Option<Vec<u8>> {
    let n = without_leading_zeros(n);
    let modulus = Modulus::new(n)?;
    // The encoded message starts with a zero octet and the modulus does
    // not, so it is below the modulus.
    let em = encoded(message, n.len())?;
    let m = limbs(&em, modulus.n.len());
    Some(octets(&modulus.pow(&m, d), n.len()))
}

/// The JWS of RFC 7515 Appendix A.2 ("Example JWS Using RSASSA-PKCS1-v1_5
/// SHA-256"), signed with the key above, for the tests of this folder. The
/// line breaks are the ones the RFC prints "for display purposes only".
#[cfg(test)]
pub(crate) mod rfc7515_a2 {
    /// The JWS Protected Header, `{"alg":"RS256"}`, encoded.
    pub(crate) const HEADER: &str = "eyJhbGciOiJSUzI1NiJ9";

    /// The JWS Payload, encoded.
    pub(crate) const PAYLOAD: &str = "eyJpc3MiOiJqb2UiLA0KICJleHAiOjEzMDA4MTkzODAsDQogImh0dHA6Ly9leGFt\
         cGxlLmNvbS9pc19yb290Ijp0cnVlfQ";

    /// The JWS Signature, encoded.
    pub(crate) const SIGNATURE: &str = "cC4hiUPoj9Eetdgtv3hF80EGrhuB__dzERat0XF9g2VtQgr9PJbu3XOiZj5RZmh7\
         AAuHIm4Bh-0Qc_lF5YKt_O8W2Fp5jujGbds9uJdbF9CUAr7t1dnZcAcQjbKBYNX4\
         BAynRFdiuB--f_nZLgrnbyTyWzO75vRK5h6xBArLIARNPvkSjtQBMHlb1L07Qe7K\
         0GarZRmB_eSN9383LcOLn6_dO--xi12jzDwusC-eOkHWEsqtFZESc6BfI7noOPqv\
         hJ1phCnvWh6IeYI2w9QOYEUipUTI8np6LbgGY9Fs98rqVt5AXLIhWkWywlVmtVrB\
         p0igcN_IoypGlUPQGe77Rw";
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::rfc7515_a2::{
        HEADER as A2_HEADER, PAYLOAD as A2_PAYLOAD, SIGNATURE as A2_SIGNATURE,
    };
    use super::*;
    use crate::crypto::{b64url_decode, b64url_encode};

    /// The JWS Signature as the RFC prints its octets.
    const A2_SIGNATURE_OCTETS: [u8; 256] = [
        112, 46, 33, 137, 67, 232, 143, 209, 30, 181, 216, 45, 191, 120, 69, 243, 65, 6, 174, 27,
        129, 255, 247, 115, 17, 22, 173, 209, 113, 125, 131, 101, 109, 66, 10, 253, 60, 150, 238,
        221, 115, 162, 102, 62, 81, 102, 104, 123, 0, 11, 135, 34, 110, 1, 135, 237, 16, 115, 249,
        69, 229, 130, 173, 252, 239, 22, 216, 90, 121, 142, 232, 198, 109, 219, 61, 184, 151, 91,
        23, 208, 148, 2, 190, 237, 213, 217, 217, 112, 7, 16, 141, 178, 129, 96, 213, 248, 4, 12,
        167, 68, 87, 98, 184, 31, 190, 127, 249, 217, 46, 10, 231, 111, 36, 242, 91, 51, 187, 230,
        244, 74, 230, 30, 177, 4, 10, 203, 32, 4, 77, 62, 249, 18, 142, 212, 1, 48, 121, 91, 212,
        189, 59, 65, 238, 202, 208, 102, 171, 101, 25, 129, 253, 228, 141, 247, 127, 55, 45, 195,
        139, 159, 175, 221, 59, 239, 177, 139, 93, 163, 204, 60, 46, 176, 47, 158, 58, 65, 214, 18,
        202, 173, 21, 145, 18, 115, 160, 95, 35, 185, 232, 56, 250, 175, 132, 157, 105, 132, 41,
        239, 90, 30, 136, 121, 130, 54, 195, 212, 14, 96, 69, 34, 165, 68, 200, 242, 122, 122, 45,
        184, 6, 99, 209, 108, 247, 202, 234, 86, 222, 64, 92, 178, 33, 90, 69, 178, 194, 85, 102,
        181, 90, 193, 167, 72, 160, 112, 223, 200, 163, 42, 70, 149, 67, 208, 25, 238, 251, 71,
    ];

    /// The JWS Signing Input as the RFC prints its octets.
    const A2_INPUT_OCTETS: [u8; 115] = [
        101, 121, 74, 104, 98, 71, 99, 105, 79, 105, 74, 83, 85, 122, 73, 49, 78, 105, 74, 57, 46,
        101, 121, 74, 112, 99, 51, 77, 105, 79, 105, 74, 113, 98, 50, 85, 105, 76, 65, 48, 75, 73,
        67, 74, 108, 101, 72, 65, 105, 79, 106, 69, 122, 77, 68, 65, 52, 77, 84, 107, 122, 79, 68,
        65, 115, 68, 81, 111, 103, 73, 109, 104, 48, 100, 72, 65, 54, 76, 121, 57, 108, 101, 71,
        70, 116, 99, 71, 120, 108, 76, 109, 78, 118, 98, 83, 57, 112, 99, 49, 57, 121, 98, 50, 57,
        48, 73, 106, 112, 48, 99, 110, 86, 108, 102, 81,
    ];

    fn n() -> Vec<u8> {
        b64url_decode(RFC7515_A2_N).unwrap()
    }

    fn e() -> Vec<u8> {
        b64url_decode(RFC7515_A2_E).unwrap()
    }

    fn d() -> Vec<u8> {
        b64url_decode(RFC7515_A2_D).unwrap()
    }

    fn key() -> PublicKey {
        PublicKey::new(&n(), &e()).unwrap()
    }

    /// The JWS Signing Input: header, a period, payload.
    fn input() -> String {
        format!("{A2_HEADER}.{A2_PAYLOAD}")
    }

    fn signature() -> Vec<u8> {
        b64url_decode(A2_SIGNATURE).unwrap()
    }

    /// `m^exponent mod n` with the example key, as 256 octets: the raw RSA
    /// operation, for encoded messages a signer would never make.
    fn raw(m: &[u8], exponent: &[u8]) -> Vec<u8> {
        let modulus = Modulus::new(&n()).unwrap();
        let m = limbs(m, modulus.n.len());
        octets(&modulus.pow(&m, exponent), 256)
    }

    #[test]
    fn rfc7515_a2_verifies() {
        // The values are the RFC's: the key is 2048 bits with e = 65537,
        // the signature and the signing input are the octets printed.
        assert_eq!(n().len(), 256);
        assert_eq!(bit_length(&n()), 2048);
        assert_eq!(e(), [1, 0, 1]);
        assert_eq!(signature(), A2_SIGNATURE_OCTETS);
        assert_eq!(input().as_bytes(), A2_INPUT_OCTETS);

        // The complete JWS verifies against its JWK.
        assert!(key().verify_sha256(input().as_bytes(), &signature()));

        // The encoded message the signature holds is the one of RFC 8017
        // §9.2, whole: 00 01, 202 octets of ff, 00, T, the hash.
        let em = raw(&signature(), &e());
        assert_eq!(em, encoded(input().as_bytes(), 256).unwrap());
        assert_eq!(em[..2], [0x00, 0x01]);
        assert!(em[2..204].iter().all(|b| *b == 0xff));
        assert_eq!(em[204], 0x00);
        assert_eq!(em[205..224], SHA256_PREFIX);
        assert_eq!(em[224..], sha256(input().as_bytes()));

        // Signing is deterministic: the published private exponent gives
        // the RFC's signature, octet for octet.
        assert_eq!(
            sign_sha256(&n(), &d(), input().as_bytes()).unwrap(),
            A2_SIGNATURE_OCTETS
        );
        assert_eq!(
            b64url_encode(&sign_sha256(&n(), &d(), input().as_bytes()).unwrap()),
            A2_SIGNATURE
        );
    }

    #[test]
    fn tampered_payload_fails() {
        let key = key();
        let good = signature();
        assert!(key.verify_sha256(input().as_bytes(), &good));

        // Another payload under the same signature: the issuer changed
        // from "joe" to "moe", one character changed, one dropped, one
        // added, and nothing at all.
        let payload = String::from_utf8(b64url_decode(A2_PAYLOAD).unwrap()).unwrap();
        assert!(payload.contains(r#""iss":"joe""#));
        let forged = b64url_encode(payload.replace("joe", "moe").as_bytes());
        assert_ne!(forged, A2_PAYLOAD);
        let mut flipped = input().into_bytes();
        let last = flipped.len() - 1;
        flipped[last] ^= 1;
        for message in [
            format!("{A2_HEADER}.{forged}").into_bytes(),
            flipped,
            input().as_bytes()[..last].to_vec(),
            format!("{}x", input()).into_bytes(),
            // The header changed (another algorithm named).
            format!("eyJhbGciOiJub25lIn0.{A2_PAYLOAD}").into_bytes(),
            Vec::new(),
        ] {
            assert!(!key.verify_sha256(&message, &good));
        }

        // The same payload under a changed signature: every single bit of
        // the first, a middle and the last octet.
        for at in [0, 100, 255] {
            for bit in 0..8 {
                let mut bad = good.clone();
                bad[at] ^= 1 << bit;
                assert!(!key.verify_sha256(input().as_bytes(), &bad), "{at}/{bit}");
            }
        }

        // A signature of another message, valid for that one only.
        let other = sign_sha256(&n(), &d(), b"another message").unwrap();
        assert!(key.verify_sha256(b"another message", &other));
        assert!(!key.verify_sha256(input().as_bytes(), &other));
    }

    #[test]
    fn short_padding_fails() {
        let key = key();
        let message = input();
        let message = message.as_bytes();
        let hash = sha256(message);
        let good = encoded(message, 256).unwrap();

        // The forgery a reader of padding accepts: 00 01, only eight ff
        // octets, 00, T, the right hash, and then free octets where the
        // rest of the padding should have been. "Signed" with the
        // published private exponent, so the signature really holds it.
        let mut short = vec![0x00, 0x01];
        short.extend_from_slice(&[0xff; 8]);
        short.push(0x00);
        short.extend_from_slice(&SHA256_PREFIX);
        short.extend_from_slice(&hash);
        short.resize(256, 0x5a);
        let forged = raw(&short, &d());
        // It is what it is meant to be: the public operation gives the
        // short encoding back, with the right hash right after T ...
        let em = raw(&forged, &e());
        assert_eq!(em, short);
        assert_eq!(em[11..30], SHA256_PREFIX);
        assert_eq!(em[30..62], hash);
        // ... and it is refused, because the whole encoding is compared.
        assert!(!key.verify_sha256(message, &forged));

        // Other encodings that are not the one of §9.2, each signed the
        // same way and each differing from the good one in one place.
        let with = |change: &dyn Fn(&mut Vec<u8>)| {
            let mut em = good.clone();
            change(&mut em);
            assert_eq!(em.len(), 256);
            assert_ne!(em, good);
            raw(&em, &d())
        };
        for (what, forged) in [
            // One octet of the padding is not ff.
            ("padding octet", with(&|em| em[100] = 0xfe)),
            // The block type is 02 (encryption padding).
            ("block type", with(&|em| em[1] = 0x02)),
            // The separator after the padding is not 00.
            ("separator", with(&|em| em[204] = 0xff)),
            // T names another hash function (the last octet of the
            // identifier: 01 is SHA-256, 02 is SHA-384).
            ("digest info", with(&|em| em[219] = 0x02)),
            // One padding octet fewer and a free octet after the hash.
            (
                "one short",
                with(&|em| {
                    em.remove(2);
                    em.push(0x00);
                }),
            ),
            // The hash of another message.
            (
                "hash",
                with(&|em| em[224..].copy_from_slice(&sha256(b"another message"))),
            ),
        ] {
            assert!(!key.verify_sha256(message, &forged), "{what}");
        }
        // The check can pass: the good encoding, signed the same way.
        assert!(key.verify_sha256(message, &raw(&good, &d())));

        // Step 1, the length: one octet fewer (the first dropped), one more
        // (a zero octet in front: the same number, which only the length
        // check refuses), none.
        let valid = raw(&good, &d());
        assert!(!key.verify_sha256(message, &valid[1..]));
        let mut longer = vec![0u8];
        longer.extend_from_slice(&valid);
        assert!(!key.verify_sha256(message, &longer));
        assert!(!key.verify_sha256(message, &[]));

        // Step 2, the range: the modulus itself, the largest number of
        // that length, and zero are no signatures.
        assert!(!key.verify_sha256(message, &n()));
        assert!(!key.verify_sha256(message, &[0xff; 256]));
        assert!(!key.verify_sha256(message, &[0u8; 256]));
        // And a valid signature with the modulus added to it: the same
        // number modulo n, so the public operation gives the good encoding
        // back, and only the range check refuses it. (The first of these
        // messages whose signature leaves room for the sum in 256 octets.)
        let (text, valid) = (0..64)
            .map(|i| format!("message {i}"))
            .map(|text| {
                let signature = sign_sha256(&n(), &d(), text.as_bytes()).unwrap();
                (text, signature)
            })
            .find(|(_, signature)| signature[0] < 0x5e)
            .unwrap();
        assert!(key.verify_sha256(text.as_bytes(), &valid));
        let mut sum = valid.clone();
        let mut carry = 0u16;
        for (s, n) in sum.iter_mut().rev().zip(n().iter().rev()) {
            let total = u16::from(*s) + u16::from(*n) + carry;
            *s = total as u8;
            carry = total >> 8;
        }
        assert_eq!(carry, 0);
        assert_eq!(
            raw(&sum, &e()),
            encoded(text.as_bytes(), 256).unwrap(),
            "the sum stands for the same number modulo n"
        );
        assert!(!key.verify_sha256(text.as_bytes(), &sum));
    }

    #[test]
    fn keys_outside_the_bounds_are_refused() {
        let why = |n: &[u8], e: &[u8]| PublicKey::new(n, e).unwrap_err();
        let f4 = [1u8, 0, 1];

        // Too small: 1024 bits, 2047 bits (the example key with the top
        // bit of its first octet cleared), nothing.
        let mut small = vec![0x80u8; 128];
        small[127] = 0x01;
        assert_eq!(
            why(&small, &f4),
            "its modulus has 1024 bits, and only 2048 to 4096 are accepted"
        );
        let mut just_under = n();
        just_under[0] = 0x7f;
        assert_eq!(
            why(&just_under, &f4),
            "its modulus has 2047 bits, and only 2048 to 4096 are accepted"
        );
        assert_eq!(
            why(&[], &f4),
            "its modulus has 0 bits, and only 2048 to 4096 are accepted"
        );
        assert_eq!(
            why(&[0, 0, 0], &f4),
            "its modulus has 0 bits, and only 2048 to 4096 are accepted"
        );

        // Too large: 4097 bits, and a megabyte (refused by its length,
        // before any arithmetic).
        let mut large = vec![0xffu8; 513];
        large[0] = 0x01;
        assert_eq!(
            why(&large, &f4),
            "its modulus has 4097 bits, and only 2048 to 4096 are accepted"
        );
        let huge = vec![0xffu8; 1 << 20];
        assert_eq!(
            why(&huge, &f4),
            "its modulus has 8388608 bits, and only 2048 to 4096 are accepted"
        );

        // The bounds themselves are accepted: 2048 and 4096 bits.
        PublicKey::new(&n(), &f4).unwrap();
        PublicKey::new(&[0xffu8; 512], &f4).unwrap();

        // Any exponent but 65537: 3, 65539, nothing, 65537 with more above.
        for e in [&[3u8][..], &[1, 0, 3], &[], &[0], &[1, 1, 0, 1]] {
            assert_eq!(
                why(&n(), e),
                "its exponent is not 65537, the only one accepted",
                "{e:?}"
            );
        }

        // An even modulus.
        let mut even = n();
        even[255] &= 0xfe;
        assert_eq!(
            why(&even, &f4),
            "its modulus is an even number, so it is not an RSA modulus"
        );

        // Zero octets in front change nothing: the key is the same, and
        // its signatures are still 256 octets.
        let mut padded_n = vec![0u8];
        padded_n.extend_from_slice(&n());
        let key = PublicKey::new(&padded_n, &[0, 0, 1, 0, 1]).unwrap();
        assert_eq!(key.k, 256);
        assert!(key.verify_sha256(input().as_bytes(), &signature()));
    }

    #[test]
    fn a_larger_key_checks_only_signatures_of_its_own_length() {
        // A 4096-bit odd number as the modulus (not a real key: nobody can
        // sign for it): the check runs at the largest size accepted and
        // refuses, also the 256-octet signature of the example key.
        let mut n = vec![0xa5u8; 512];
        n[511] = 0x01;
        let key = PublicKey::new(&n, &[1, 0, 1]).unwrap();
        assert_eq!(key.k, 512);
        assert!(!key.verify_sha256(input().as_bytes(), &signature()));
        assert!(!key.verify_sha256(input().as_bytes(), &[0x11; 512]));
        // The encoding for it has 458 octets of padding.
        let em = encoded(b"m", 512).unwrap();
        assert_eq!(em.len(), 512);
        assert!(em[2..460].iter().all(|b| *b == 0xff));
        assert_eq!(em[460], 0x00);
    }

    #[test]
    fn encoding_needs_room_for_eight_padding_octets() {
        // tLen is 51: 62 octets is the shortest encoding, with exactly
        // eight octets of padding.
        assert_eq!(encoded(b"m", 61), None);
        let em = encoded(b"m", 62).unwrap();
        assert_eq!(em[..2], [0x00, 0x01]);
        assert_eq!(em[2..10], [0xff; 8]);
        assert_eq!(em[10], 0x00);
        assert_eq!(em[11..30], SHA256_PREFIX);
        assert_eq!(em[30..], sha256(b"m"));
        // A modulus too short for it signs nothing.
        assert_eq!(sign_sha256(&[0xff; 32], &[3], b"m"), None);
        assert_eq!(sign_sha256(&[0xfe; 256], &[3], b"m"), None);
    }

    /// `base^exponent mod n` for numbers below 2^64, by plain arithmetic.
    fn pow_plain(base: u64, exponent: u64, n: u64) -> u64 {
        let mut result = 1u128 % u128::from(n);
        for bit in (0..64).rev() {
            result = result * result % u128::from(n);
            if (exponent >> bit) & 1 == 1 {
                result = result * u128::from(base) % u128::from(n);
            }
        }
        result as u64
    }

    #[test]
    fn powers_match_plain_arithmetic_on_one_limb() {
        // A textbook value first: 4^13 mod 497 = 445.
        assert_eq!(pow_plain(4, 13, 497), 445);
        let modulus = Modulus::new(&[0x01, 0xf1]).unwrap();
        assert_eq!(modulus.pow(&[4], &[13]), [445]);

        // Then odd moduli of every size up to 64 bits, against the plain
        // computation: bases at both ends, exponents 0, 1, 65537 and
        // large.
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            // A fixed sequence (xorshift): the same numbers on every run.
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for bits in [2u32, 3, 8, 17, 31, 32, 33, 63, 64] {
            for _ in 0..20 {
                let n = (next() >> (64 - bits)) | 1 | (1 << (bits - 1));
                let modulus = Modulus::new(&n.to_be_bytes()).unwrap();
                for base in [0, 1, 2, n - 1, next() % n] {
                    for exponent in [0u64, 1, 2, 65537, next()] {
                        assert_eq!(
                            modulus.pow(&[base], &exponent.to_be_bytes()),
                            [pow_plain(base, exponent, n)],
                            "{base}^{exponent} mod {n}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn powers_hold_on_several_limbs() {
        // Fermat: a^(p-1) = 1 (mod p) for a prime p and a not a multiple
        // of it; the Mersenne primes 2^127 - 1 (2 limbs) and 2^521 - 1 (9
        // limbs, the top one partly used).
        for bits in [127usize, 521] {
            let mut p = vec![0xffu8; bits.div_ceil(8)];
            p[0] = 0xff >> (p.len() * 8 - bits);
            let modulus = Modulus::new(&p).unwrap();
            let width = modulus.n.len();
            let mut p_minus_1 = p.clone();
            *p_minus_1.last_mut().unwrap() -= 1;
            for a in [2u8, 3, 250] {
                let a = limbs(&[a, 7, 9], width);
                assert_eq!(modulus.pow(&a, &p_minus_1), limbs(&[1], width), "{bits}");
                // And a^p = a.
                assert_eq!(modulus.pow(&a, &p), a, "{bits}");
            }
            // 2^bits = 1 (mod 2^bits - 1): a carry over every limb.
            let two = limbs(&[2], width);
            assert_eq!(
                modulus.pow(&two, &(bits as u64).to_be_bytes()),
                limbs(&[1], width)
            );
        }

        // RSA with the example key undoes itself both ways, for numbers at
        // both ends of the range.
        let n = n();
        let mut below_n = n.clone();
        below_n[255] -= 1;
        let mut one = vec![0u8; 256];
        one[255] = 1;
        let mut two = vec![0u8; 256];
        two[255] = 2;
        for m in [one, two, below_n, vec![0x42; 256]] {
            assert_eq!(raw(&raw(&m, &d()), &e()), m);
            assert_eq!(raw(&raw(&m, &e()), &d()), m);
        }
        // 0^d = 0, and anything to the power 0 is 1.
        assert_eq!(raw(&[0u8; 256], &d()), [0u8; 256]);
        assert_eq!(raw(&[0x42; 256], &[])[255], 1);
        assert_eq!(raw(&[0x42; 256], &[0, 0])[..255], [0u8; 255]);
    }

    #[test]
    fn numbers_and_octets_convert_both_ways() {
        // RFC 8017 §4: the first octet is the most significant.
        assert_eq!(limbs(&[0x01, 0x02], 1), [0x0102]);
        assert_eq!(limbs(&[0x01, 0, 0, 0, 0, 0, 0, 0, 0x02], 2), [0x02, 0x01]);
        assert_eq!(limbs(&[], 2), [0, 0]);
        assert_eq!(octets(&[0x0102], 3), [0x00, 0x01, 0x02]);
        assert_eq!(octets(&[0x02, 0x01], 9), [0x01, 0, 0, 0, 0, 0, 0, 0, 0x02]);
        let bytes: Vec<u8> = (1..=40).collect();
        assert_eq!(octets(&limbs(&bytes, 5), 40), bytes);

        assert_eq!(without_leading_zeros(&[0, 0, 5, 0]), [5, 0]);
        assert_eq!(without_leading_zeros(&[0, 0]), [0u8; 0]);
        assert_eq!(bit_length(&[0x01]), 1);
        assert_eq!(bit_length(&[0x80]), 8);
        assert_eq!(bit_length(&[0x01, 0x00]), 9);
        assert_eq!(bit_length(&[]), 0);

        // Comparing looks at the high limbs first.
        assert_eq!(compare(&[9, 1], &[0, 2]), Ordering::Less);
        assert_eq!(compare(&[9, 2], &[0, 2]), Ordering::Greater);
        assert_eq!(compare(&[9, 2], &[9, 2]), Ordering::Equal);

        // Subtracting borrows across limbs.
        let mut a = vec![0u64, 0, 1];
        subtract(&mut a, &[1, 0, 0]);
        assert_eq!(a, [u64::MAX, u64::MAX, 0]);

        // No modulus that is even, 1 or nothing.
        assert!(Modulus::new(&[4]).is_none());
        assert!(Modulus::new(&[1]).is_none());
        assert!(Modulus::new(&[0, 1]).is_none());
        assert!(Modulus::new(&[]).is_none());
        assert!(Modulus::new(&[3]).is_some());
    }
}
