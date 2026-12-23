//! Form bodies and URL paths, spelled the way the Robot Web Services
//! manual's own sample calls spell them.
//!
//! The samples (Application manual - Robot Web Services, 3HAC050973-001
//! rev M) are `curl -d` calls, and `curl -d` sends its text as it is:
//!
//! - `-d "modulepath=$HOME/mymod.mod"` (load a module),
//! - `-d "resources=1&1=/rw/rapid/execution;ctrlexecstate&1-p=0"`
//!   (subscribe),
//! - `"http://localhost/fileservice/$home/test.txt"` (upload).
//!
//! So `/`, `;` and `$` reach the controller as themselves. The manual does
//! not say whether the controller would also accept them percent-encoded,
//! which is why this module does not use the stricter textbook encoding.

use std::fmt::Write as _;

/// One form name or value.
///
/// Percent-encoded: `%`, `&`, `=`, `+`, the space, control characters and
/// everything outside ASCII. Everything else stays as written, among it
/// `/ ; $ : , - . _ ~`, letters and digits.
// ASSUMPTION: only the characters that would break the form itself are
// encoded, copying `curl -d` in the manual's samples; that the controller
// decodes `%XX` in a form value is not stated in the manual. To be settled
// by the live controller checklist (docs/plan/m6-rws.md, R13).
// ASSUMPTION: a character outside ASCII is sent as the percent-encoded
// bytes of its UTF-8 form. The manual says only that the controller's text
// is ISO Latin-1 and that a character it cannot hold becomes '?'
// (docs/plan/m6-rws.md, Fact 10).
#[must_use]
pub fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        let breaks_the_form = matches!(byte, b'%' | b'&' | b'=' | b'+' | b' ');
        if breaks_the_form || byte.is_ascii_control() || !byte.is_ascii() {
            push_percent(&mut out, byte);
        } else {
            out.push(char::from(byte));
        }
    }
    out
}

/// A form body: `name=value` pairs joined by `&`, each side through
/// [`encode_component`].
#[must_use]
pub fn encode(pairs: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for (i, (name, value)) in pairs.iter().enumerate() {
        if i > 0 {
            out.push('&');
        }
        out.push_str(&encode_component(name));
        out.push('=');
        out.push_str(&encode_component(value));
    }
    out
}

/// The pairs of a form body, in order: the reverse of [`encode`], for the
/// mock controller and for tests. `+` reads as a space, as form decoding
/// has it. `None` when a `%` escape is broken or the decoded bytes are not
/// UTF-8.
#[must_use]
pub fn decode(body: &str) -> Option<Vec<(String, String)>> {
    let mut pairs = Vec::new();
    for pair in body.split('&').filter(|p| !p.is_empty()) {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        pairs.push((decode_component(name)?, decode_component(value)?));
    }
    Some(pairs)
}

fn decode_component(text: &str) -> Option<String> {
    let raw = text.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            b'%' => {
                let high = hex_value(*raw.get(i + 1)?)?;
                let low = hex_value(*raw.get(i + 2)?)?;
                out.push(high * 16 + low);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn hex_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

/// One segment of a URL path.
///
/// Letters, digits, `- . _ ~` and `$` stay as written; every other byte is
/// percent-encoded, among them `/`, `?`, `#`, `;` and the space, so the
/// text stays one segment and never reaches into the query. `$` stays
/// because the manual's file paths are written `$home/...` (RFC 3986
/// allows it in a path segment).
///
/// A segment that is exactly `.` or `..` (a dot segment, RFC 3986 section
/// 5.2.4, which names the level itself or the one above) is written `%2E`
/// or `%2E%2E`, so the path never holds a literal dot segment. That is not
/// a guarantee: a server that decodes before it resolves the path still
/// sees `..`.
///
/// This only spells the segment. Whether a name is acceptable at all (a
/// task, a module, a file) is the caller's check, and the caller must
/// refuse `.` and `..` as names.
// ASSUMPTION: that the controller decodes `%XX` in a path is not stated in
// the manual (docs/plan/m6-rws.md, R13). The client is to send only names
// it has checked to be plain (task, module, file), so an escape should be
// rare.
#[must_use]
pub fn path_segment(text: &str) -> String {
    if text == "." || text == ".." {
        return text.replace('.', "%2E");
    }
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'$') {
            out.push(char::from(byte));
        } else {
            push_percent(&mut out, byte);
        }
    }
    out
}

/// An absolute path from its segments: `["fileservice", "$home", "a.mod"]`
/// gives `/fileservice/$home/a.mod`. Each segment goes through
/// [`path_segment`].
#[must_use]
pub fn path(segments: &[&str]) -> String {
    let mut out = String::new();
    for segment in segments {
        out.push('/');
        out.push_str(&path_segment(segment));
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

fn push_percent(out: &mut String, byte: u8) {
    // Writing to a String cannot fail.
    let _ = write!(out, "%{byte:02X}");
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The manual's sample bodies come out byte for byte (3HAC050973-001
    /// rev M: load a module, subscribe, set the program pointer, set a
    /// signal).
    #[test]
    fn form_keeps_dollar_slash_semicolon() {
        assert_eq!(
            encode(&[("modulepath", "$HOME/a.mod")]),
            "modulepath=$HOME/a.mod"
        );
        assert_eq!(
            encode(&[
                ("resources", "1"),
                ("1", "/rw/rapid/execution;ctrlexecstate"),
                ("1-p", "0"),
            ]),
            "resources=1&1=/rw/rapid/execution;ctrlexecstate&1-p=0"
        );
        assert_eq!(
            encode(&[
                ("module", "modulename"),
                ("routine", "routinename"),
                ("userlevel", "true"),
            ]),
            "module=modulename&routine=routinename&userlevel=true"
        );
        assert_eq!(encode(&[("lvalue", "1")]), "lvalue=1");
        assert_eq!(encode_component("/;$:,-._~aZ09"), "/;$:,-._~aZ09");
        assert_eq!(encode(&[]), "");
    }

    #[test]
    fn form_encodes_ampersand_equals_space_non_ascii() {
        assert_eq!(encode_component("a&b"), "a%26b");
        assert_eq!(encode_component("a=b"), "a%3Db");
        assert_eq!(encode_component("a b"), "a%20b");
        assert_eq!(encode_component("a+b"), "a%2Bb");
        assert_eq!(encode_component("100%"), "100%25");
        assert_eq!(
            encode_component("line\r\nnext\ttab\u{7f}"),
            "line%0D%0Anext%09tab%7F"
        );
        // U+00E9 is C3 A9 in UTF-8; U+20AC is E2 82 AC.
        assert_eq!(encode_component("caf\u{e9}"), "caf%C3%A9");
        assert_eq!(encode_component("\u{20ac}"), "%E2%82%AC");
        // A value that would otherwise split the body into three pairs
        // stays one pair, and comes back whole.
        let body = encode(&[("username", "Jo & Co = 1+1 \u{e9}"), ("application", "x")]);
        assert_eq!(
            body,
            "username=Jo%20%26%20Co%20%3D%201%2B1%20%C3%A9&application=x"
        );
        assert_eq!(
            decode(&body).unwrap(),
            vec![
                ("username".to_string(), "Jo & Co = 1+1 \u{e9}".to_string()),
                ("application".to_string(), "x".to_string()),
            ]
        );
    }

    #[test]
    fn form_decodes_what_curl_would_send() {
        // The sample bodies, unencoded as curl -d sends them.
        assert_eq!(
            decode("resources=1&1=/rw/rapid/execution;ctrlexecstate&1-p=0").unwrap(),
            vec![
                ("resources".to_string(), "1".to_string()),
                (
                    "1".to_string(),
                    "/rw/rapid/execution;ctrlexecstate".to_string()
                ),
                ("1-p".to_string(), "0".to_string()),
            ]
        );
        assert_eq!(
            decode("a+b=c%2bd&flag&&e=").unwrap(),
            vec![
                ("a b".to_string(), "c+d".to_string()),
                ("flag".to_string(), String::new()),
                ("e".to_string(), String::new()),
            ]
        );
        assert_eq!(decode("").unwrap(), vec![]);
        // Broken escapes and bytes that are not UTF-8 are refused.
        for bad in ["a=%", "a=%4", "a=%zz", "a=%C3", "%ff=1"] {
            assert_eq!(decode(bad), None, "{bad:?}");
        }
    }

    /// Every byte value survives encode then decode, on both sides of the
    /// `=`.
    #[test]
    fn form_roundtrips_every_character() {
        let all: String = (0u32..0x250).filter_map(char::from_u32).collect();
        let body = encode(&[(all.as_str(), all.as_str())]);
        assert!(body.is_ascii());
        assert_eq!(body.matches('&').count(), 0);
        assert_eq!(body.matches('=').count(), 1);
        assert_eq!(decode(&body).unwrap(), vec![(all.clone(), all)]);
    }

    /// The manual's upload URL: `/fileservice/$home/test.txt`.
    #[test]
    fn path_keeps_dollar_home() {
        assert_eq!(path_segment("$home"), "$home");
        assert_eq!(path_segment("$HOME"), "$HOME");
        assert_eq!(
            path(&["fileservice", "$home", "test.txt"]),
            "/fileservice/$home/test.txt"
        );
        assert_eq!(
            path(&["rw", "iosystem", "signals", "Local", "DRV_1", "DRV1K1"]),
            "/rw/iosystem/signals/Local/DRV_1/DRV1K1"
        );
        assert_eq!(path(&[]), "/");
    }

    /// A segment cannot add a path level, a query, a fragment or a
    /// parameter, and is never written as a literal dot segment.
    #[test]
    fn path_segment_stays_one_segment() {
        assert_eq!(path_segment("a/b"), "a%2Fb");
        assert_eq!(path_segment("a?b=c"), "a%3Fb%3Dc");
        assert_eq!(path_segment("a#b"), "a%23b");
        assert_eq!(path_segment("do1;state"), "do1%3Bstate");
        assert_eq!(path_segment("a b%"), "a%20b%25");
        assert_eq!(path_segment("\u{e9}"), "%C3%A9");
        assert_eq!(path(&["x", "../y"]), "/x/..%2Fy");
        // Exactly `.` or `..` would name another path level.
        assert_eq!(path_segment(".."), "%2E%2E");
        assert_eq!(path_segment("."), "%2E");
        assert_eq!(
            path(&["fileservice", "$home", ".."]),
            "/fileservice/$home/%2E%2E"
        );
        assert_eq!(path(&[".", "a"]), "/%2E/a");
        // Dots inside a name are not dot segments and stay.
        assert_eq!(path_segment("..."), "...");
        assert_eq!(path_segment("a..b"), "a..b");
        assert_eq!(path_segment(".mod"), ".mod");
        assert_eq!(path_segment("test.txt"), "test.txt");
    }
}
