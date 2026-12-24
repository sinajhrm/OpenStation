//! Base64 (RFC 4648): the standard alphabet with padding (section 4) and
//! the URL-safe alphabet without padding (section 5; PKCE, identity
//! tokens).
//!
//! The encoders agree with every copy this crate replaced. The decoders
//! differ in what they forgive, because the copies did and their callers
//! rely on it (docs/decisions.md, package ENG-2a, the difference list):
//!
//! | Input | [`decode`] | [`decode_lenient`] | [`decode_url`] |
//! |---|---|---|---|
//! | alphabet | `+` `/` | `+` `/` | `-` `_` |
//! | padding left out (`Zg`) | refused | accepted | accepted |
//! | padding present | must fill the last group of four | the same | the same |
//! | unused bits of the last character not zero (`Zh==`) | refused | accepted | accepted |
//! | white space, any other character | refused | refused | refused |
//! | a lone character in the last group (`Z`) | refused | refused | refused |

/// Base64's standard alphabet (RFC 4648 section 4).
const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Base64's URL-safe alphabet (RFC 4648 section 5): the standard one with
/// `-` and `_` as its 62nd and 63rd characters.
const URL_SAFE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// "Not a character of the alphabet" in the value tables.
const NOT_B64: u8 = 0xff;

/// The value of each byte as a character of `alphabet`, [`NOT_B64`] for the
/// rest.
const fn values_of(alphabet: &[u8; 64]) -> [u8; 256] {
    let mut values = [NOT_B64; 256];
    let mut n = 0;
    while n < 64 {
        values[alphabet[n] as usize] = n as u8;
        n += 1;
    }
    values
}

/// The value of each byte as a standard base64 character.
const STANDARD_VALUES: [u8; 256] = values_of(STANDARD);

/// The same for the URL-safe alphabet.
const URL_SAFE_VALUES: [u8; 256] = values_of(URL_SAFE);

/// The bytes as base64 text in `alphabet`, with or without the `=` that
/// fill the last group of four.
fn encode_with(alphabet: &[u8; 64], padded: bool, bytes: &[u8]) -> String {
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

/// The bytes as base64 text (RFC 4648 section 4: standard alphabet,
/// padded).
#[must_use]
pub fn encode(bytes: &[u8]) -> String {
    encode_with(STANDARD, true, bytes)
}

/// The bytes as base64url text without padding (RFC 4648 section 5: the
/// URL-safe alphabet; the trailing `=` left out, as RFC 7636 section 3 and
/// Appendix A ask for a PKCE verifier and challenge). Every character of
/// the result is safe in an address, a form and a file name.
#[must_use]
pub fn encode_url(bytes: &[u8]) -> String {
    encode_with(URL_SAFE, false, bytes)
}

/// The bytes of `digits` (no `=`) read in the alphabet `values`, and the
/// bits left over after the last whole byte: `(bytes, leftover value,
/// leftover bit count)`. `None` at a character outside the alphabet.
fn read_digits(values: &[u8; 256], digits: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut out = Vec::with_capacity(digits.len() / 4 * 3 + 2);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for &c in digits {
        let value = values[usize::from(c)];
        if value == NOT_B64 {
            return None;
        }
        acc = ((acc << 6) | u32::from(value)) & 0x00ff_ffff;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
        }
    }
    Some((out, acc & ((1 << bits) - 1), bits))
}

/// The bytes of padded base64 text in the standard alphabet (RFC 4648
/// section 4), read strictly. `None` when the text is not exactly that: a
/// character outside the alphabet (white space too), a length that is not
/// a multiple of four, more than two `=`, `=` anywhere but the end, or
/// unused bits of the last character that are not zero (RFC 4648 section
/// 3.5 lets a decoder refuse those).
///
/// The rules of the RWS client's decoder (`controller-comms`).
#[must_use]
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let raw = text.as_bytes();
    if !raw.len().is_multiple_of(4) {
        return None;
    }
    let padding = raw.iter().rev().take_while(|b| **b == b'=').count();
    if padding > 2 {
        return None;
    }
    let (out, leftover, _) = read_digits(&STANDARD_VALUES, &raw[..raw.len() - padding])?;
    // What is left over must be the zero bits the last digit pads with.
    (leftover == 0).then_some(out)
}

/// The bytes of base64 text in the standard alphabet, forgiving what
/// [`decode`] refuses where no information is lost; `None` when the text is
/// not base64.
///
/// The padding may be left out. When it is there it has to be the right
/// one: one or two `=` that fill the last group of four. Any other
/// character outside the alphabet (white space too) is refused, as RFC 4648
/// section 3.3 asks, and so is a lone character in the last group. The
/// unused bits of the last character are not checked.
///
/// The rules of the sign-in code's decoder (`ai-core`).
#[must_use]
pub fn decode_lenient(text: &str) -> Option<Vec<u8>> {
    decode_optional_padding(&STANDARD_VALUES, text)
}

/// The bytes of base64url text (RFC 4648 section 5); `None` when the text
/// is not base64url.
///
/// The rules of [`decode_lenient`] with the URL-safe alphabet: the padding
/// is normally left out, and when it is there it has to be the right one.
/// The standard alphabet's `+` and `/` are refused.
#[must_use]
pub fn decode_url(text: &str) -> Option<Vec<u8>> {
    decode_optional_padding(&URL_SAFE_VALUES, text)
}

/// The bytes of base64 text whose characters have the values `values`, the
/// padding optional but right when present; `None` when the text is not
/// base64 in that alphabet.
fn decode_optional_padding(values: &[u8; 256], text: &str) -> Option<Vec<u8>> {
    let all = text.as_bytes();
    let data = match all {
        [rest @ .., b'=', b'='] | [rest @ .., b'='] => rest,
        _ => all,
    };
    let is_padded = data.len() != all.len();
    if (is_padded && !all.len().is_multiple_of(4)) || data.len() % 4 == 1 {
        return None;
    }
    read_digits(values, data).map(|(out, _, _)| out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 4648 section 10.
    const RFC4648: [(&str, &str); 7] = [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        ("fooba", "Zm9vYmE="),
        ("foobar", "Zm9vYmFy"),
    ];

    #[test]
    fn base64_rfc4648_vectors() {
        for (plain, coded) in RFC4648 {
            assert_eq!(encode(plain.as_bytes()), coded);
            assert_eq!(decode(coded).as_deref(), Some(plain.as_bytes()));
            assert_eq!(decode_lenient(coded).as_deref(), Some(plain.as_bytes()));
            // The same text without its padding: only the lenient reader.
            let bare = coded.trim_end_matches('=');
            assert_eq!(decode_lenient(bare).as_deref(), Some(plain.as_bytes()));
            if bare.len() != coded.len() {
                assert_eq!(decode(bare), None, "{bare:?}");
            }
        }
    }

    #[test]
    fn b64url_rfc4648_vectors() {
        // RFC 4648 section 10, written in the URL-safe alphabet of section 5
        // without the padding. None of these seven uses the 62nd or 63rd
        // character, so only the padding differs from the standard form.
        for (plain, coded) in RFC4648 {
            let bare = coded.trim_end_matches('=');
            assert_eq!(encode_url(plain.as_bytes()), bare);
            assert_eq!(decode_url(bare).as_deref(), Some(plain.as_bytes()));
        }
        // The two characters that differ: values 62 and 63 are "-" and "_"
        // where the standard alphabet has "+" and "/".
        assert_eq!(encode(&[0xfb, 0xff]), "+/8=");
        assert_eq!(encode_url(&[0xfb, 0xff]), "-_8");
        assert_eq!(decode_url("-_8").as_deref(), Some(&[0xfb, 0xff][..]));
        // RFC 7636 Appendix B: the 32 octets of its example and the
        // verifier they encode to.
        let octets = [
            116, 24, 223, 180, 151, 153, 224, 37, 79, 250, 96, 125, 216, 173, 187, 186, 22, 212,
            37, 77, 105, 214, 191, 240, 91, 88, 5, 88, 83, 132, 141, 121,
        ];
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(encode_url(&octets), verifier);
        assert_eq!(decode_url(verifier).as_deref(), Some(&octets[..]));
    }

    #[test]
    fn round_trips_at_every_length() {
        // Every byte value, at every length up to 256: both "+" and "/"
        // come up, and all three paddings. Each decoder reads back what
        // its encoder wrote.
        let all: Vec<u8> = (0..=255).collect();
        let mut seen_minus = false;
        let mut seen_underscore = false;
        for len in 0..=all.len() {
            let bytes = &all[..len];
            let coded = encode(bytes);
            assert_eq!(coded.len(), len.div_ceil(3) * 4);
            assert_eq!(decode(&coded).as_deref(), Some(bytes), "{len} bytes");
            assert_eq!(decode_lenient(&coded).as_deref(), Some(bytes), "{len}");
            let url = encode_url(bytes);
            assert_eq!(url.len(), (len * 4).div_ceil(3), "{len} bytes");
            assert!(
                url.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
                "{url}"
            );
            assert_eq!(
                url,
                coded
                    .trim_end_matches('=')
                    .replace('+', "-")
                    .replace('/', "_")
            );
            seen_minus |= url.contains('-');
            seen_underscore |= url.contains('_');
            assert_eq!(decode_url(&url).as_deref(), Some(bytes), "{len} bytes");
        }
        assert!(seen_minus && seen_underscore);
        let coded = encode(&all);
        assert!(coded.starts_with("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8gISIj"));
        assert!(coded.ends_with("8PHy8/T19vf4+fr7/P3+/w=="));
    }

    #[test]
    fn round_trips_from_every_start_byte_up_to_64() {
        // Lengths 0..=64 of a window that starts at every byte value, so
        // every value lands in every position of a group of three.
        for start in 0..=255u8 {
            let bytes: Vec<u8> = (0..64u8).map(|i| start.wrapping_add(i)).collect();
            for len in 0..=bytes.len() {
                let part = &bytes[..len];
                assert_eq!(decode(&encode(part)).as_deref(), Some(part));
                assert_eq!(decode_lenient(&encode(part)).as_deref(), Some(part));
                assert_eq!(decode_url(&encode_url(part)).as_deref(), Some(part));
            }
        }
    }

    /// What both standard decoders refuse: the union of the refusal lists
    /// of the two replaced copies, less the inputs only the strict one
    /// refuses (`decode_refuses_what_decode_lenient_forgives`), plus two
    /// more placements of a stray `=`.
    const REFUSED_BY_ALL_STANDARD: [&str; 19] = [
        // Characters outside the alphabet: white space, the URL-safe
        // alphabet's "-" and "_", a letter that is not ASCII, "!".
        "not base64!",
        "Zm9v\n",
        "Zm9v Zm9v",
        "Zm-_",
        "Zm9v\u{e9}",
        "Zm9v!A==",
        " Zg==",
        // A lone character carries no byte.
        "Z",
        "Zm9vY",
        // Padding that does not fill the last group, more than two "=",
        // and "=" in the middle.
        "Zg=",
        "Zm8==",
        "Zm9v=",
        "Zg===",
        "====",
        "Zg==Zg==",
        "Z=9v",
        "Z===",
        "Zm9v=Zm9",
        "=",
    ];

    #[test]
    fn standard_decoders_refuse_what_is_not_base64() {
        for bad in REFUSED_BY_ALL_STANDARD {
            assert_eq!(decode(bad), None, "decode {bad:?}");
            assert_eq!(decode_lenient(bad), None, "decode_lenient {bad:?}");
        }
    }

    #[test]
    fn decode_refuses_what_decode_lenient_forgives() {
        // Missing padding and unused bits that are not zero: the strict
        // reader refuses, the lenient one reads the same bytes it would
        // read from the canonical text.
        for (text, bytes) in [
            ("Zg", &b"f"[..]),
            ("Zm8", b"fo"),
            ("Zm9vYg", b"foob"),
            ("Zm9", b"fo"),
            ("Zh==", b"f"),
            ("Zh", b"f"),
            ("Zm9=", b"fo"),
            ("Zm9vYh==", b"foob"),
        ] {
            assert_eq!(decode(text), None, "decode {text:?}");
            assert_eq!(decode_lenient(text).as_deref(), Some(bytes), "{text:?}");
        }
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
            assert_eq!(decode_url(bad), None, "{bad:?}");
        }
        // The right padding is accepted, as in the lenient standard
        // decoder.
        assert_eq!(decode_url("Zg==").as_deref(), Some(&b"f"[..]));
        assert_eq!(decode_url("-_8=").as_deref(), Some(&[0xfb, 0xff][..]));
        // The standard decoders refuse the URL-safe characters.
        assert_eq!(decode("-_8="), None);
        assert_eq!(decode_lenient("-_8"), None);
    }
}
