//! Checksums that catch accidental damage: CRC-32 (gzip, zip, PNG, binary
//! event streams) and Adler-32 (the zlib stream inside a PNG).
//!
//! Neither resists a deliberate change: never use them to protect anything.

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
pub fn crc32(data: &[u8]) -> u32 {
    crc32_iter(data.iter().copied())
}

/// [`crc32`] of bytes that are not in one slice, for example a PNG chunk's
/// type followed by its data (`a.iter().chain(b).copied()`).
#[must_use]
pub fn crc32_iter(data: impl IntoIterator<Item = u8>) -> u32 {
    let mut c = 0xffff_ffff_u32;
    for byte in data {
        c = CRC32_TABLE[((c ^ u32::from(byte)) & 0xff) as usize] ^ (c >> 8);
    }
    c ^ 0xffff_ffff
}

/// Adler-32 of the bytes (RFC 1950 section 8.2): the checksum at the end of
/// a zlib stream.
#[must_use]
pub fn adler32(data: &[u8]) -> u32 {
    /// The largest prime below 2^16.
    const MOD: u32 = 65_521;
    /// The most bytes after which `b` still fits in 32 bits before the
    /// modulo has to be taken (the bound zlib uses).
    const RUN: usize = 5552;
    let mut a = 1u32;
    let mut b = 0u32;
    for run in data.chunks(RUN) {
        for &byte in run {
            a += u32::from(byte);
            b += a;
        }
        a %= MOD;
        b %= MOD;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_check_value() {
        // The check value every CRC-32 catalogue lists for "123456789".
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(crc32(b""), 0);
        // One changed bit changes the sum.
        assert_ne!(crc32(b"123456788"), 0xcbf4_3926);
    }

    /// A slow bit-at-a-time CRC-32 (the form of the app's PNG writer), to
    /// pin the table against the rule that defines it.
    fn crc32_bitwise(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffff_u32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let low = crc & 1;
                crc >>= 1;
                if low != 0 {
                    crc ^= 0xedb8_8320;
                }
            }
        }
        !crc
    }

    #[test]
    fn crc32_table_agrees_with_the_bitwise_rule() {
        let all: Vec<u8> = (0..=255).collect();
        for len in 0..=all.len() {
            assert_eq!(crc32(&all[..len]), crc32_bitwise(&all[..len]), "{len}");
        }
    }

    #[test]
    fn crc32_iter_equals_crc32_over_every_split() {
        let data = b"123456789 the quick brown fox";
        let whole = crc32(data);
        assert_eq!(crc32_iter(data.iter().copied()), whole);
        for at in 0..=data.len() {
            let (a, b) = data.split_at(at);
            assert_eq!(crc32_iter(a.iter().chain(b).copied()), whole, "split {at}");
        }
        assert_eq!(crc32_iter(std::iter::empty()), 0);
    }

    #[test]
    fn adler32_check_value() {
        // RFC 1950 section 8.2's start value: the empty input sums to 1.
        assert_eq!(adler32(b""), 1);
        // "123456789": a = 1 + 477 = 0x1de, b = the sum of the nine running
        // values of a = 2334 = 0x91e (the value docs/plan/eng-2.md lists).
        assert_eq!(adler32(b"123456789"), 0x091e_01de);
        assert_ne!(adler32(b"123456788"), 0x091e_01de);
    }

    #[test]
    fn adler32_long_input_agrees_with_the_plain_rule() {
        // Long runs of 0xFF are the worst case for the deferred modulo: the
        // result must equal the sum taken modulo 65521 after every byte.
        let data = vec![0xffu8; 100_000];
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in &data {
            a = (a + u32::from(byte)) % 65_521;
            b = (b + a) % 65_521;
        }
        assert_eq!(adler32(&data), (b << 16) | a);
    }
}
