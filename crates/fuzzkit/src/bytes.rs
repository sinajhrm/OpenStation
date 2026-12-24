//! Generic byte and line mutators, and the lossy text decoding fuzzers use.
//!
//! These know nothing about any file format. A format's own mutators (tokens,
//! structure) live with the format, for example RAPID's in rapid-core's
//! tests; they call these for the byte- and line-level part.

use std::ops::Range;

use crate::rng::SplitMix64;

/// Bytes that often break readers: NUL, tab, line ends, space, quote,
/// backslash, DEL, a lone continuation byte, the lead byte of a two-byte
/// UTF-8 sequence, and 0xFF (never valid in UTF-8).
pub const INTERESTING_BYTES: &[u8] = &[
    0x00, b'\t', b'\n', b'\r', b' ', b'"', b'\\', 0x7F, 0x80, 0xC3, 0xFF,
];

/// The longest range [`Mutation::DeleteRange`] and [`Mutation::DuplicateRange`]
/// touch at once.
pub const MAX_RANGE: usize = 64;

/// One kind of byte- or line-level change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mutation {
    /// Flip one bit of one byte.
    FlipBit,
    /// Overwrite one byte.
    SetByte,
    /// Insert one byte anywhere (also at the end).
    InsertByte,
    /// Delete one byte.
    DeleteByte,
    /// Delete a range of up to [`MAX_RANGE`] bytes.
    DeleteRange,
    /// Copy a range of up to [`MAX_RANGE`] bytes to a random position.
    DuplicateRange,
    /// Insert a token from the caller's dictionary at a random byte.
    InsertToken,
    /// Delete one line (with its line end).
    DeleteLine,
    /// Repeat one line right after itself.
    DuplicateLine,
    /// Swap two different lines.
    SwapLines,
}

impl Mutation {
    /// Every mutation, in declaration order.
    pub const ALL: [Mutation; 10] = [
        Mutation::FlipBit,
        Mutation::SetByte,
        Mutation::InsertByte,
        Mutation::DeleteByte,
        Mutation::DeleteRange,
        Mutation::DuplicateRange,
        Mutation::InsertToken,
        Mutation::DeleteLine,
        Mutation::DuplicateLine,
        Mutation::SwapLines,
    ];

    /// A short name for logs and crash descriptions.
    pub fn name(self) -> &'static str {
        match self {
            Mutation::FlipBit => "flip-bit",
            Mutation::SetByte => "set-byte",
            Mutation::InsertByte => "insert-byte",
            Mutation::DeleteByte => "delete-byte",
            Mutation::DeleteRange => "delete-range",
            Mutation::DuplicateRange => "duplicate-range",
            Mutation::InsertToken => "insert-token",
            Mutation::DeleteLine => "delete-line",
            Mutation::DuplicateLine => "duplicate-line",
            Mutation::SwapLines => "swap-lines",
        }
    }
}

/// Apply `mutation` to `data` once.
///
/// Returns `false` when the mutation does not apply (deleting from an empty
/// input, an empty dictionary, swapping lines in a one-line input); `data` is
/// then unchanged. Afterwards `data` is never longer than `max_len`: an input
/// that grows past it is cut at `max_len`. With `max_len` 0 nothing applies
/// and `data` is left empty.
pub fn apply<D: AsRef<[u8]>>(
    mutation: Mutation,
    rng: &mut SplitMix64,
    data: &mut Vec<u8>,
    dict: &[D],
    max_len: usize,
) -> bool {
    data.truncate(max_len);
    if max_len == 0 {
        return false;
    }
    let applied = match mutation {
        Mutation::FlipBit => match data.len() {
            0 => false,
            len => {
                let bit = rng.below(8) as u32;
                if let Some(b) = data.get_mut(rng.index(len)) {
                    *b ^= 1 << bit;
                }
                true
            }
        },
        Mutation::SetByte => match data.len() {
            0 => false,
            len => {
                let value = random_byte(rng);
                if let Some(b) = data.get_mut(rng.index(len)) {
                    *b = value;
                }
                true
            }
        },
        Mutation::InsertByte => {
            let at = rng.index(data.len() + 1);
            let value = random_byte(rng);
            data.insert(at, value);
            true
        }
        Mutation::DeleteByte => match data.len() {
            0 => false,
            len => {
                data.remove(rng.index(len));
                true
            }
        },
        Mutation::DeleteRange => match random_range(rng, data.len()) {
            None => false,
            Some(r) => {
                data.drain(r);
                true
            }
        },
        Mutation::DuplicateRange => match random_range(rng, data.len()) {
            None => false,
            Some(r) => {
                let copy = data.get(r).map(<[u8]>::to_vec).unwrap_or_default();
                let at = rng.index(data.len() + 1);
                data.splice(at..at, copy);
                true
            }
        },
        Mutation::InsertToken => match rng.pick(dict).map(AsRef::as_ref) {
            None | Some([]) => false,
            Some(token) => {
                let at = rng.index(data.len() + 1);
                data.splice(at..at, token.iter().copied());
                true
            }
        },
        Mutation::DeleteLine => {
            let lines = line_ranges(data);
            match rng.pick(&lines) {
                None => false,
                Some(r) => {
                    data.drain(r.clone());
                    true
                }
            }
        }
        Mutation::DuplicateLine => {
            let lines = line_ranges(data);
            match rng.pick(&lines) {
                None => false,
                Some(r) => {
                    let mut copy = data.get(r.clone()).map(<[u8]>::to_vec).unwrap_or_default();
                    if copy.last() != Some(&b'\n') {
                        // The last line has no line end: keep the copy on a
                        // line of its own.
                        copy.insert(0, b'\n');
                    }
                    data.splice(r.end..r.end, copy);
                    true
                }
            }
        }
        Mutation::SwapLines => {
            let lines = line_ranges(data);
            if lines.len() < 2 {
                false
            } else {
                let i = rng.index(lines.len());
                let mut j = rng.index(lines.len() - 1);
                if j >= i {
                    j += 1;
                }
                let (first, second) = if i < j { (i, j) } else { (j, i) };
                match (lines.get(first), lines.get(second)) {
                    (Some(a), Some(b)) => {
                        swap_ranges(data, a.clone(), b.clone());
                        true
                    }
                    _ => false,
                }
            }
        }
    };
    data.truncate(max_len);
    applied
}

/// Apply one randomly chosen mutation that applies to `data`; returns which,
/// or `None` when none applied in 32 draws (always when `max_len` is 0; for
/// an empty input only when neither insertion was drawn 32 times in a row).
pub fn mutate<D: AsRef<[u8]>>(
    rng: &mut SplitMix64,
    data: &mut Vec<u8>,
    dict: &[D],
    max_len: usize,
) -> Option<Mutation> {
    for _ in 0..32 {
        let mutation = *rng.pick(&Mutation::ALL)?;
        if apply(mutation, rng, data, dict, max_len) {
            return Some(mutation);
        }
    }
    None
}

/// The byte ranges of the lines of `data`, each with its `\n` if it has one.
/// An empty input has no lines; a final line without `\n` counts.
pub fn line_ranges(data: &[u8]) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (i, &b) in data.iter().enumerate() {
        if b == b'\n' {
            lines.push(start..i + 1);
            start = i + 1;
        }
    }
    if start < data.len() {
        lines.push(start..data.len());
    }
    lines
}

/// Text from bytes the way OpenStation's tools read files they check: UTF-8
/// when the bytes are valid UTF-8, otherwise every byte as the ISO-8859-1
/// character of the same value (as `rapid_check` does), so any byte string
/// gives a string and nothing is dropped.
pub fn decode_lossy_latin1(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
    }
}

fn random_byte(rng: &mut SplitMix64) -> u8 {
    if rng.chance(1, 4) {
        rng.pick(INTERESTING_BYTES).copied().unwrap_or(0)
    } else {
        rng.byte()
    }
}

/// A non-empty range of at most [`MAX_RANGE`] bytes inside `0..len`.
fn random_range(rng: &mut SplitMix64, len: usize) -> Option<Range<usize>> {
    if len == 0 {
        return None;
    }
    let start = rng.index(len);
    let n = 1 + rng.index((len - start).min(MAX_RANGE));
    Some(start..start + n)
}

/// Swap two non-overlapping ranges, `a` before `b`.
fn swap_ranges(data: &mut Vec<u8>, a: Range<usize>, b: Range<usize>) {
    let mut out = Vec::with_capacity(data.len());
    out.extend_from_slice(data.get(..a.start).unwrap_or_default());
    out.extend_from_slice(data.get(b.clone()).unwrap_or_default());
    out.extend_from_slice(data.get(a.end..b.start).unwrap_or_default());
    out.extend_from_slice(data.get(a).unwrap_or_default());
    out.extend_from_slice(data.get(b.end..).unwrap_or_default());
    *data = out;
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    const DICT: &[&str] = &["MODULE", "ENDMODULE", ":=", "\"", "a much longer token"];

    #[test]
    fn byte_mutations_respect_the_cap() {
        let mut rng = SplitMix64::new(3);
        for cap in [0_usize, 1, 16, 100] {
            let mut data = vec![b'x'; cap];
            for _ in 0..5_000 {
                mutate(&mut rng, &mut data, DICT, cap);
                assert!(data.len() <= cap, "{} bytes over the cap {cap}", data.len());
            }
        }
        // An input that starts over the cap is cut to it.
        let mut long = vec![b'y'; 50];
        assert!(apply(Mutation::FlipBit, &mut rng, &mut long, DICT, 10));
        assert_eq!(long.len(), 10);
    }

    #[test]
    fn every_mutation_happens_and_changes_the_input() {
        let mut rng = SplitMix64::new(11);
        let seed = b"line one\nline two\nline three\n".to_vec();
        for m in Mutation::ALL {
            let mut changed = false;
            for _ in 0..20 {
                let mut data = seed.clone();
                assert!(
                    apply(m, &mut rng, &mut data, DICT, 4096),
                    "{} did not apply",
                    m.name()
                );
                changed |= data != seed;
            }
            assert!(changed, "{} never changed the input", m.name());
        }
    }

    #[test]
    fn mutations_that_cannot_apply_say_so() {
        let mut rng = SplitMix64::new(5);
        let none: &[&str] = &[];
        for m in [
            Mutation::FlipBit,
            Mutation::SetByte,
            Mutation::DeleteByte,
            Mutation::DeleteRange,
            Mutation::DuplicateRange,
            Mutation::DeleteLine,
            Mutation::DuplicateLine,
            Mutation::SwapLines,
        ] {
            let mut empty = Vec::new();
            assert!(!apply(m, &mut rng, &mut empty, DICT, 64), "{}", m.name());
            assert!(empty.is_empty());
        }
        let mut one_line = b"only\n".to_vec();
        assert!(!apply(
            Mutation::SwapLines,
            &mut rng,
            &mut one_line,
            DICT,
            64
        ));
        assert_eq!(one_line, b"only\n");
        let mut data = b"abc".to_vec();
        assert!(!apply(Mutation::InsertToken, &mut rng, &mut data, none, 64));
        assert_eq!(data, b"abc");
        assert_eq!(mutate(&mut rng, &mut Vec::new(), DICT, 0), None);
    }

    #[test]
    fn line_mutations_work_on_whole_lines() {
        let mut rng = SplitMix64::new(21);
        let seed = b"a\nbb\nccc\n".to_vec();
        for _ in 0..50 {
            let mut d = seed.clone();
            apply(Mutation::DeleteLine, &mut rng, &mut d, DICT, 64);
            assert!(
                [&b"bb\nccc\n"[..], b"a\nccc\n", b"a\nbb\n"].contains(&&d[..]),
                "{d:?}"
            );

            let mut d = seed.clone();
            apply(Mutation::SwapLines, &mut rng, &mut d, DICT, 64);
            let mut lines: Vec<&[u8]> = d.split_inclusive(|&b| b == b'\n').collect();
            assert_ne!(d, seed);
            lines.sort();
            assert_eq!(lines, [&b"a\n"[..], b"bb\n", b"ccc\n"]);

            let mut d = b"x\ny".to_vec();
            apply(Mutation::DuplicateLine, &mut rng, &mut d, DICT, 64);
            assert!(d == b"x\nx\ny" || d == b"x\ny\ny", "{d:?}");
        }
    }

    #[test]
    fn insert_token_inserts_a_dictionary_entry() {
        let mut rng = SplitMix64::new(8);
        let dict = ["TOKEN"];
        let mut d = b"ab".to_vec();
        assert!(apply(Mutation::InsertToken, &mut rng, &mut d, &dict, 64));
        assert_eq!(d.len(), 7);
        let text = String::from_utf8(d).unwrap();
        assert_eq!(text.replace("TOKEN", ""), "ab");
    }

    #[test]
    fn line_ranges_cover_the_input() {
        assert!(line_ranges(b"").is_empty());
        assert_eq!(line_ranges(b"\n"), vec![Range { start: 0, end: 1 }]);
        assert_eq!(line_ranges(b"a\nbc"), [0..2, 2..4]);
        assert_eq!(line_ranges(b"a\r\n\nb\n"), [0..3, 3..4, 4..6]);
    }

    #[test]
    fn latin1_fallback_decodes_every_byte() {
        // Valid UTF-8 is read as UTF-8.
        assert_eq!(decode_lossy_latin1("åäö".as_bytes()), "åäö");
        // Every byte value, which is not valid UTF-8, maps to the character
        // of the same code point: nothing is lost or replaced.
        let all: Vec<u8> = (0..=255).collect();
        let text = decode_lossy_latin1(&all);
        assert_eq!(text.chars().count(), 256);
        for (b, c) in all.iter().zip(text.chars()) {
            assert_eq!(u32::from(*b), u32::from(c));
        }
        assert!(!text.contains('\u{FFFD}'));
        // A lone 0xE5 (ISO-8859-1 'å') is not UTF-8.
        assert_eq!(decode_lossy_latin1(b"p\xE5"), "på");
    }
}
