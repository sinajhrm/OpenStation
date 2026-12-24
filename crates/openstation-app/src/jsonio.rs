//! A minimal JSON reader/writer for the `.ostation` archive — written
//! here, like the PNG writer in [`crate::shot`], so the archive needs no
//! new external dependency (CLAUDE.md's dependency gate; revisit serde
//! with the user when the format grows).
//!
//! Covers exactly JSON (RFC 8259): objects, arrays, strings with escapes,
//! finite numbers, booleans, null. Objects preserve insertion order, so a
//! save → load → save round trip is byte-identical. Numbers are written
//! with Rust's shortest round-trip `f64` formatting and parsed with the
//! matching exact parser.

/// A JSON value. Object members keep their insertion order.
#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    /// `null`.
    Null,
    /// `true` / `false`.
    Bool(bool),
    /// A finite number.
    Num(f64),
    /// A string.
    Str(String),
    /// An array.
    Arr(Vec<Json>),
    /// An object (ordered members).
    Obj(Vec<(String, Json)>),
}

impl Json {
    /// Member of an object, by key.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Self::Obj(members) => members.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The string inside, if this is a string.
    #[must_use]
    pub fn str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }

    /// The number inside, if this is a number.
    #[must_use]
    pub fn num(&self) -> Option<f64> {
        match self {
            Self::Num(n) => Some(*n),
            _ => None,
        }
    }

    /// The bool inside, if this is a bool.
    #[must_use]
    pub fn boolean(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// The elements, if this is an array.
    #[must_use]
    pub fn arr(&self) -> Option<&[Json]> {
        match self {
            Self::Arr(items) => Some(items),
            _ => None,
        }
    }

    /// True for `null`.
    #[must_use]
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }
}

/// A parse or write failure, with the byte offset for parse errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    /// Byte offset into the input (0 for write errors).
    pub offset: usize,
    /// What went wrong.
    pub message: String,
}

impl std::fmt::Display for JsonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "at byte {}: {}", self.offset, self.message)
    }
}

impl std::error::Error for JsonError {}

/// Parse one JSON document; trailing non-whitespace is an error.
///
/// # Errors
/// [`JsonError`] with the byte offset of the problem.
pub fn parse(text: &str) -> Result<Json, JsonError> {
    let bytes = text.as_bytes();
    let mut p = Parser { bytes, pos: 0 };
    p.skip_ws();
    let v = p.value(0)?;
    p.skip_ws();
    if p.pos != bytes.len() {
        return Err(p.err("unexpected data after the document"));
    }
    Ok(v)
}

/// Serialize a value. Compact (no whitespace), stable member order.
///
/// # Errors
/// [`JsonError`] when a number is not finite.
pub fn write(v: &Json) -> Result<String, JsonError> {
    let mut out = String::new();
    write_value(v, &mut out)?;
    Ok(out)
}

fn write_value(v: &Json, out: &mut String) -> Result<(), JsonError> {
    match v {
        Json::Null => out.push_str("null"),
        Json::Bool(true) => out.push_str("true"),
        Json::Bool(false) => out.push_str("false"),
        Json::Num(n) => {
            if !n.is_finite() {
                return Err(JsonError {
                    offset: 0,
                    message: format!("cannot write a non-finite number ({n})"),
                });
            }
            // Shortest round-trip formatting; JSON has no Infinity/NaN.
            let s = format!("{n}");
            out.push_str(&s);
        }
        Json::Str(s) => write_string(s, out),
        Json::Arr(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(item, out)?;
            }
            out.push(']');
        }
        Json::Obj(members) => {
            out.push('{');
            for (i, (k, val)) in members.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_string(k, out);
                out.push(':');
                write_value(val, out)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

const MAX_DEPTH: usize = 128;

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn err(&self, message: impl Into<String>) -> JsonError {
        JsonError {
            offset: self.pos,
            message: message.into(),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    /// The character at the read position as an error names it: `'x'`, or
    /// `U+0001` for a control character or a space (copied as it is, a
    /// control character garbles the line the message is shown on; found by
    /// the malformed-input harness, docs/decisions.md, package REL-a3b).
    fn char_here(&self) -> String {
        let first = self.peek().unwrap_or_default();
        let len = utf8_len(first).unwrap_or(1);
        let c = self
            .bytes
            .get(self.pos..self.pos + len)
            .and_then(|b| std::str::from_utf8(b).ok())
            .and_then(|s| s.chars().next());
        match c {
            Some(c) if !c.is_control() && !c.is_whitespace() => format!("'{c}'"),
            Some(c) => format!("U+{:04X}", u32::from(c)),
            None => format!("byte 0x{first:02X}"),
        }
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, b: u8) -> Result<(), JsonError> {
        if self.peek() == Some(b) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.err(format!("expected '{}'", b as char)))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, JsonError> {
        if depth > MAX_DEPTH {
            return Err(self.err("nesting is deeper than 128 levels"));
        }
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.keyword("true", Json::Bool(true)),
            Some(b'f') => self.keyword("false", Json::Bool(false)),
            Some(b'n') => self.keyword("null", Json::Null),
            Some(c) if c == b'-' || c.is_ascii_digit() => self.number(),
            Some(_) => Err(self.err(format!("unexpected character {}", self.char_here()))),
            None => Err(self.err("unexpected end of input")),
        }
    }

    fn keyword(&mut self, word: &str, v: Json) -> Result<Json, JsonError> {
        if self.bytes[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(v)
        } else {
            Err(self.err(format!("expected '{word}'")))
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, JsonError> {
        self.expect(b'{')?;
        let mut members = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Obj(members));
        }
        loop {
            self.skip_ws();
            let key = self.string()?;
            self.skip_ws();
            self.expect(b':')?;
            self.skip_ws();
            let value = self.value(depth + 1)?;
            members.push((key, value));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Obj(members));
                }
                _ => return Err(self.err("expected ',' or '}' in object")),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Json, JsonError> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            self.skip_ws();
            items.push(self.value(depth + 1)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(self.err("expected ',' or ']' in array")),
            }
        }
    }

    fn string(&mut self) -> Result<String, JsonError> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            let Some(c) = self.peek() else {
                return Err(self.err("unterminated string"));
            };
            self.pos += 1;
            match c {
                b'"' => return Ok(out),
                b'\\' => {
                    let Some(esc) = self.peek() else {
                        return Err(self.err("unterminated escape"));
                    };
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000C}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&hi) {
                                // Surrogate pair.
                                if self.peek() == Some(b'\\') {
                                    self.pos += 1;
                                    self.expect(b'u')?;
                                    let lo = self.hex4()?;
                                    if !(0xDC00..0xE000).contains(&lo) {
                                        return Err(self.err("invalid low surrogate"));
                                    }
                                    0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                                } else {
                                    return Err(self.err("lone high surrogate"));
                                }
                            } else if (0xDC00..0xE000).contains(&hi) {
                                return Err(self.err("lone low surrogate"));
                            } else {
                                hi
                            };
                            match char::from_u32(code) {
                                Some(ch) => out.push(ch),
                                None => return Err(self.err("invalid \\u escape")),
                            }
                        }
                        _ => {
                            self.pos -= 1;
                            return Err(self.err(format!(
                                "unknown escape: a backslash before {}",
                                self.char_here()
                            )));
                        }
                    }
                }
                _ => {
                    // Collect the full UTF-8 sequence starting at c.
                    let start = self.pos - 1;
                    let len = utf8_len(c).ok_or_else(|| self.err("invalid UTF-8 byte"))?;
                    let end = start + len;
                    let Some(slice) = self.bytes.get(start..end) else {
                        return Err(self.err("truncated UTF-8 sequence"));
                    };
                    let Ok(s) = std::str::from_utf8(slice) else {
                        return Err(self.err("invalid UTF-8 sequence"));
                    };
                    out.push_str(s);
                    self.pos = end;
                }
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        let Some(slice) = self.bytes.get(self.pos..self.pos + 4) else {
            return Err(self.err("truncated \\u escape"));
        };
        let Ok(s) = std::str::from_utf8(slice) else {
            return Err(self.err("invalid \\u escape"));
        };
        let v = u32::from_str_radix(s, 16).map_err(|_| self.err("invalid \\u escape"))?;
        self.pos += 4;
        Ok(v)
    }

    fn number(&mut self) -> Result<Json, JsonError> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        let Some(slice) = self.bytes.get(start..self.pos) else {
            return Err(self.err("internal: number slice out of range"));
        };
        let Ok(text) = std::str::from_utf8(slice) else {
            return Err(self.err("invalid number"));
        };
        match text.parse::<f64>() {
            Ok(n) if n.is_finite() => Ok(Json::Num(n)),
            _ => Err(self.err(format!("invalid number {}", shown(text)))),
        }
    }
}

/// How many characters of a piece of input an error message shows.
const SHOWN_CHARS: usize = 96;

/// A piece of a file or of typed text as an error message shows it: in
/// double quotes, each control character as `?` and a double quote inside
/// as `'` (so the quotes around it stay a pair), and when it is longer than
/// 96 characters its first 96 followed by `... (<n> bytes long)` — the rule
/// of the backup crate's `safe_path::shown`, without Rust's escapes. The
/// readers' errors used to copy such text whole or as a debug print (found
/// by the malformed-input harness; docs/decisions.md, package REL-a3b).
#[must_use]
pub fn shown(text: &str) -> String {
    match text.char_indices().nth(SHOWN_CHARS) {
        None => format!("\"{}\"", clean(text)),
        Some((cut, _)) => format!(
            "\"{}\"... ({} bytes long)",
            clean(text.get(..cut).unwrap_or_default()),
            text.len()
        ),
    }
}

/// [`shown`] without the quotes and cut at `chars` characters, for a
/// message that has its own quotes and whose own words are long.
#[must_use]
pub fn clipped_to(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        None => clean(text),
        Some((cut, _)) => format!(
            "{}... ({} bytes long)",
            clean(text.get(..cut).unwrap_or_default()),
            text.len()
        ),
    }
}

fn clean(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '"' => '\'',
            c if c.is_control() => '?',
            c => c,
        })
        .collect()
}

/// Length of a UTF-8 sequence from its first byte; `None` for a
/// continuation or invalid byte.
fn utf8_len(first: u8) -> Option<usize> {
    match first {
        0x00..=0x7F => Some(1),
        0xC2..=0xDF => Some(2),
        0xE0..=0xEF => Some(3),
        0xF0..=0xF4 => Some(4),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_preserve_structure_and_bytes() {
        let doc = Json::Obj(vec![
            ("format".to_owned(), Json::Str("ostation".to_owned())),
            ("version".to_owned(), Json::Num(1.0)),
            (
                "values".to_owned(),
                Json::Arr(vec![
                    Json::Num(-100.5),
                    Json::Num(0.1),
                    Json::Bool(true),
                    Json::Null,
                    Json::Str("a \"quoted\" name\nwith lines".to_owned()),
                ]),
            ),
        ]);
        let text = write(&doc).unwrap();
        let back = parse(&text).unwrap();
        assert_eq!(back, doc);
        // Stable: writing again gives the same bytes.
        assert_eq!(write(&back).unwrap(), text);
    }

    #[test]
    fn exact_f64_round_trip() {
        for v in [
            0.1,
            1.0 / 3.0,
            -1e-300,
            6.02e23,
            1234567890.123_456_7,
            f64::MIN_POSITIVE,
        ] {
            let text = write(&Json::Num(v)).unwrap();
            let back = parse(&text).unwrap();
            assert_eq!(back.num().unwrap().to_bits(), v.to_bits(), "{v}");
        }
    }

    #[test]
    fn escapes_and_unicode() {
        let parsed = parse(r#""a\u0041\n\t\\\" \u00e9 \ud83d\ude00""#).unwrap();
        assert_eq!(parsed.str().unwrap(), "aA\n\t\\\" é 😀");
        let text = write(&Json::Str("é 😀 \u{0007}".to_owned())).unwrap();
        assert_eq!(text, "\"é 😀 \\u0007\"");
        assert_eq!(parse(&text).unwrap().str().unwrap(), "é 😀 \u{0007}");
    }

    #[test]
    fn errors_carry_offsets() {
        let err = parse("{\"a\": }").unwrap_err();
        assert_eq!(err.offset, 6);
        let err = parse("[1, 2] trailing").unwrap_err();
        assert!(err.message.contains("after the document"));
        let err = parse("1e999").unwrap_err();
        assert!(err.message.contains("invalid number"), "{err}");
        assert!(parse("\"lone \\ud800\"").is_err());
        let deep = "[".repeat(200) + &"]".repeat(200);
        assert!(parse(&deep).unwrap_err().message.contains("128"));
    }

    #[test]
    fn non_finite_numbers_cannot_be_written() {
        assert!(write(&Json::Num(f64::NAN)).is_err());
        assert!(write(&Json::Num(f64::INFINITY)).is_err());
    }
}
