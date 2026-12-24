//! Base64 (RFC 4648, standard alphabet, with padding): images in tool
//! results, signed request state ([`crate::sign`]), and header values the
//! 2026-07-28 HTTP transport encodes as `=?base64?…?=`.
//!
//! The door to the `codec` crate (decision D11): the encoder is
//! `codec::base64::encode`, and [`decode`] is built on
//! `codec::base64::decode_lenient`. The module stays, with its names,
//! because it is public and this crate's transports, sessions and
//! signatures call it.

/// The bytes as base64 text (RFC 4648 section 4: standard alphabet,
/// padded; `codec::base64::encode`).
#[must_use]
pub fn encode(bytes: &[u8]) -> String {
    codec::base64::encode(bytes)
}

/// The bytes of base64 text in the standard alphabet; `None` when it is
/// not base64.
///
/// More forgiving than `codec::base64::decode_lenient`, because this
/// crate's reader always was and [`crate::sign::open`] and the header
/// values must read exactly as before (docs/decisions.md, package ENG-2c):
/// any number of `=` at the end is dropped (none, too few, too many), and
/// a lone character in the last group, which carries no whole byte, is
/// dropped once it is checked to be a base64 character. Everything else
/// is `decode_lenient`'s rule: any other character outside the alphabet
/// (white space too) is refused, and the unused bits of the last character
/// are not checked.
#[must_use]
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let digits = text.trim_end_matches('=');
    if digits.len() % 4 == 1 {
        // `digits` is not empty here. Its last byte, when it is ASCII, is a
        // whole character, so what comes before it is still text. An `=`
        // before that character is not padding: `decode_lenient` would
        // take one at the end of `head` for padding, so it is refused here.
        let (&last, head) = digits.as_bytes().split_last()?;
        if !(last.is_ascii_alphanumeric() || last == b'+' || last == b'/') || head.contains(&b'=') {
            return None;
        }
        return codec::base64::decode_lenient(std::str::from_utf8(head).ok()?);
    }
    codec::base64::decode_lenient(digits)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn rfc_4648_test_vectors() {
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
            assert_eq!(encode(plain.as_bytes()), coded);
            assert_eq!(decode(coded).unwrap(), plain.as_bytes());
        }
        assert!(decode("not base64!").is_none());
    }

    #[test]
    fn decode_forgives_what_it_always_forgave() {
        // What this reader accepted before it was built on `codec`, kept
        // so that `sign::open` and the HTTP header values read exactly as
        // they did: any number of `=` at the end (none, too few, too
        // many), unused bits of the last character that are not zero, and
        // a lone character in the last group (it carries no whole byte and
        // is dropped).
        for (text, bytes) in [
            ("Zg", &b"f"[..]),
            ("Zg=", b"f"),
            ("Zg==", b"f"),
            ("Zg===", b"f"),
            ("Zm8==", b"fo"),
            ("Zm9v=", b"foo"),
            ("Zh==", b"f"),
            ("Zm9", b"fo"),
            ("Z", b""),
            ("Z=", b""),
            ("+", b""),
            ("Zm9vY", b"foo"),
            ("Zm9vY===", b"foo"),
            ("=", b""),
            ("====", b""),
        ] {
            assert_eq!(decode(text).as_deref(), Some(bytes), "{text:?}");
        }
    }

    #[test]
    fn decode_refuses_what_it_always_refused() {
        // Any character outside the standard alphabet before the closing
        // `=` run: white space, the URL-safe "-" and "_", a letter that is
        // not ASCII (also as the lone last character), and "=" in the
        // middle.
        for text in [
            "Zm9v\n",
            "Zm9v Zm9v",
            " Zg==",
            "Zm-_",
            "-",
            "Zm9v\u{e9}",
            "Zm9\u{e9}",
            "\u{e9}",
            "Zm9v!",
            "Zm9v!A==",
            "Z=9v",
            "Zg==Zg==",
            "Zm9v=Zm9",
            "Zm9v=\n",
            // An "=" just before a lone last character is not padding.
            "Zm9=v",
            "AAA=A",
        ] {
            assert_eq!(decode(text), None, "{text:?}");
        }
    }

    #[test]
    fn decode_reads_every_short_text_as_it_always_did() {
        // Every text of up to five characters drawn from ten that matter
        // (letters with zero and non-zero low bits, both extra characters,
        // "=", the URL-safe "-", a space and a letter that is not ASCII),
        // and what `decode` made of each, folded into one SHA-256. The
        // digest was taken from the reader as it stood before it was built
        // on `codec` (docs/decisions.md, package ENG-2c); any input it now
        // reads differently changes it. No floating point is involved.
        const CHARS: [&str; 10] = ["A", "Z", "g", "h", "+", "/", "=", "-", " ", "\u{e9}"];
        let mut log = Vec::new();
        let mut texts = vec![String::new()];
        let mut count = 0usize;
        for _ in 0..=5 {
            let mut longer = Vec::with_capacity(texts.len() * CHARS.len());
            for text in &texts {
                log.extend_from_slice(text.as_bytes());
                log.push(0xff);
                match decode(text) {
                    None => log.push(0),
                    Some(bytes) => {
                        log.push(1);
                        log.push(u8::try_from(bytes.len()).unwrap());
                        log.extend_from_slice(&bytes);
                    }
                }
                count += 1;
                for c in CHARS {
                    longer.push(format!("{text}{c}"));
                }
            }
            texts = longer;
        }
        assert_eq!(count, 111_111);
        assert_eq!(
            codec::hex::encode(&codec::hash::sha256(&log)),
            "a52a8aa97d0d73f0ddd9f077b806ea4d977508d6dfbfd2718cbba95b72d6d923"
        );
    }
}
