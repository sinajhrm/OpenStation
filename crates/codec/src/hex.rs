//! Bytes as hexadecimal text: two lowercase digits a byte, the form HTTP
//! digest sign-in, signed requests and file names use for hashes.
//!
//! No decoder: nothing in the workspace reads hex back yet. The first
//! caller that needs one adds it here.

/// The bytes as hexadecimal text: two lowercase digits each.
#[must_use]
pub fn encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_is_two_lowercase_digits_a_byte() {
        assert_eq!(encode(&[]), "");
        assert_eq!(encode(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
        assert_eq!(encode(&[0xde, 0xad, 0xbe, 0xef]), "deadbeef");
    }

    #[test]
    fn hex_equals_the_formatter_for_every_byte() {
        // The test helper `mcp::sign` used: `format!("{x:02x}")` per byte.
        let all: Vec<u8> = (0..=255).collect();
        let want: String = all.iter().map(|x| format!("{x:02x}")).collect();
        assert_eq!(encode(&all), want);
    }
}
