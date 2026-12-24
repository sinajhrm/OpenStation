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

// ---- Truncations, hostile numbers, deep nesting (REL-a3a) -------------------
//
// The generic part of the malformed-input tests: inputs cut short, numbers
// swapped for the values that break readers, and nesting far deeper than any
// real file. Which numbers matter and where a count sits in a binary header
// is format knowledge; it stays in each format's own test.

/// The lengths [`truncations`] cuts an input of `len` bytes to: at most `max`
/// distinct lengths, each shorter than `len`, in increasing order, spread
/// evenly from `0` (the empty input) to `len - 1` (the last byte missing).
///
/// Every length below `len` when `max >= len`; only `0` when `max` is 1;
/// none when `len` or `max` is 0.
pub fn truncation_lengths(len: usize, max: usize) -> Vec<usize> {
    let n = max.min(len);
    if n == 0 {
        return Vec::new();
    }
    // k * len / n rises strictly for k < n because n <= len; u128 keeps the
    // product exact for any usize.
    let mut out: Vec<usize> = (0..n)
        .map(|k| ((k as u128 * len as u128) / n as u128) as usize)
        .collect();
    if n >= 2
        && let Some(last) = out.last_mut()
    {
        // (n-1)·len/n ≤ len-1 and the one before is smaller still, so the
        // order and the distinctness survive.
        *last = len - 1;
    }
    out
}

/// Prefixes of `seed` at the [`truncation_lengths`]: at most `max` inputs
/// cut short, from the empty input to all but the last byte.
pub fn truncations(seed: &[u8], max: usize) -> Vec<&[u8]> {
    truncation_lengths(seed.len(), max)
        .into_iter()
        .filter_map(|n| seed.get(..n))
        .collect()
}

/// Numbers, written as text, that break readers: zero and one, both signs,
/// the edges of every integer width (`u8` up to `u64` and one past each),
/// a value past `u128`, a real too large and too small for `f64` (`1e400`,
/// `1e-400`), the `f64` extremes, negative zero, the spellings of NaN and
/// infinity, and malformed numbers (`1e`, `1.2.3`, `--1`, `0x10`).
pub const HOSTILE_NUMBERS: &[&str] = &[
    "0",
    "-0",
    "1",
    "-1",
    "127",
    "128",
    "-129",
    "255",
    "256",
    "32767",
    "32768",
    "65535",
    "65536",
    "2147483647",
    "2147483648",
    "-2147483648",
    "-2147483649",
    "4294967295",
    "4294967296",
    "9223372036854775807",
    "9223372036854775808",
    "-9223372036854775808",
    "-9223372036854775809",
    "18446744073709551615",
    "18446744073709551616",
    "340282366920938463463374607431768211456",
    "1e400",
    "-1e400",
    "1e-400",
    "1e308",
    "1.7976931348623157e308",
    "4.9e-324",
    "-0.0",
    "0.5",
    "-1.5",
    "NaN",
    "nan",
    "inf",
    "-inf",
    "Infinity",
    "1e",
    "1.2.3",
    "--1",
    "0x10",
];

/// `u32` counts and lengths that break binary readers: zero, one, the
/// signed edge, and the top of the range.
pub const HOSTILE_U32: &[u32] = &[0, 1, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFE, u32::MAX];

/// `f32` values that break geometry readers: NaN, both infinities, the
/// extremes, the smallest subnormal and negative zero.
pub const HOSTILE_F32: &[f32] = &[
    f32::NAN,
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::MAX,
    f32::MIN,
    f32::MIN_POSITIVE,
    f32::from_bits(1),
    -0.0,
];

/// The byte ranges of the numbers written in `data` as text: an optional
/// sign, digits with at most the dots they hold, and an optional exponent
/// (`12`, `-3.5`, `.5`, `2.E+01`, `1e-6`). A number glued to a letter, digit,
/// `_` or `.` before it is part of a name (`TASK1`, `x2`) and does not count;
/// one after a sigil does (`#12`, `$7`, `@5`), so instance references and
/// counts are found as well.
pub fn number_spans(data: &[u8]) -> Vec<Range<usize>> {
    let at = |i: usize| data.get(i).copied();
    let digit = |i: usize| at(i).is_some_and(|b| b.is_ascii_digit());
    let mut spans = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let glued =
            i > 0 && at(i - 1).is_some_and(|p| p.is_ascii_alphanumeric() || p == b'_' || p == b'.');
        let starts = !glued
            && match at(i) {
                Some(b'0'..=b'9') => true,
                Some(b'.') => digit(i + 1),
                Some(b'+' | b'-') => digit(i + 1) || (at(i + 1) == Some(b'.') && digit(i + 2)),
                _ => false,
            };
        if !starts {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while at(i).is_some_and(|b| b.is_ascii_digit() || b == b'.') {
            i += 1;
        }
        if matches!(at(i), Some(b'e' | b'E')) {
            let sign = usize::from(matches!(at(i + 1), Some(b'+' | b'-')));
            if digit(i + 1 + sign) {
                i += 1 + sign;
                while digit(i) {
                    i += 1;
                }
            }
        }
        spans.push(start..i);
    }
    spans
}

/// Replace one number of `data` (see [`number_spans`]) with one of
/// `numbers`, both chosen at random; afterwards `data` is never longer than
/// `max_len`. Returns `false`, leaving `data` as it was, when `data` holds no
/// number or `numbers` is empty.
pub fn replace_number<N: AsRef<[u8]>>(
    rng: &mut SplitMix64,
    data: &mut Vec<u8>,
    numbers: &[N],
    max_len: usize,
) -> bool {
    let spans = number_spans(data);
    let (Some(span), Some(number)) = (rng.pick(&spans), rng.pick(numbers)) else {
        return false;
    };
    data.splice(span.clone(), number.as_ref().iter().copied());
    data.truncate(max_len);
    true
}

/// `depth` copies of `open`, then `inner`, then `depth` copies of `close`:
/// nesting far deeper than any real file (`(((…)))`, `[[[…]]]`).
pub fn deep_nesting(open: &str, inner: &str, close: &str, depth: usize) -> String {
    let mut out = String::with_capacity(
        (open.len() + close.len())
            .saturating_mul(depth)
            .saturating_add(inner.len()),
    );
    for _ in 0..depth {
        out.push_str(open);
    }
    out.push_str(inner);
    for _ in 0..depth {
        out.push_str(close);
    }
    out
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

    #[test]
    fn truncations_are_prefixes_and_capped() {
        let seed: Vec<u8> = (0..100).collect();
        for max in [1_usize, 2, 7, 16, 99, 100, 500] {
            let cuts = truncations(&seed, max);
            assert_eq!(cuts.len(), max.min(seed.len()), "max {max}");
            for cut in &cuts {
                assert!(cut.len() < seed.len(), "a truncation must be shorter");
                assert_eq!(*cut, &seed[..cut.len()], "a truncation is a prefix");
            }
            // Distinct and increasing, starting with the empty input.
            assert!(cuts.windows(2).all(|w| w[0].len() < w[1].len()));
            assert_eq!(cuts[0].len(), 0);
            if max >= 2 {
                assert_eq!(cuts.last().unwrap().len(), 99, "the last byte cut");
            }
        }
        // Enough room: every length below the seed's.
        assert_eq!(truncation_lengths(5, 5), [0, 1, 2, 3, 4]);
        assert_eq!(truncation_lengths(5, 50), [0, 1, 2, 3, 4]);
        // Spread evenly, not bunched at the start.
        assert_eq!(truncation_lengths(1000, 4), [0, 250, 500, 999]);
        assert!(truncations(b"", 16).is_empty());
        assert!(truncations(b"abc", 0).is_empty());
        assert_eq!(truncations(b"abc", 1), [&b""[..]]);
        // Huge lengths do not overflow.
        let big = truncation_lengths(usize::MAX, 3);
        assert_eq!(big, [0, usize::MAX / 3, usize::MAX - 1]);
    }

    #[test]
    fn hostile_numbers_cover_the_edges() {
        let has = |s: &str| HOSTILE_NUMBERS.contains(&s);
        // Zero, the top of u32, a negative value, NaN and a real past f64.
        for edge in ["0", "4294967295", "-1", "NaN", "1e400"] {
            assert!(has(edge), "{edge} missing");
        }
        // One past each integer width does not fit it; the edge itself does.
        assert_eq!("255".parse::<u8>(), Ok(u8::MAX));
        assert!(has("255") && has("256") && "256".parse::<u8>().is_err());
        assert!(has("65536") && "65536".parse::<u16>().is_err());
        assert!(has("4294967296") && "4294967296".parse::<u32>().is_err());
        assert!(has("2147483648") && "2147483648".parse::<i32>().is_err());
        assert!(has("-2147483649") && "-2147483649".parse::<i32>().is_err());
        assert!(has("9223372036854775808") && "9223372036854775808".parse::<i64>().is_err());
        assert!(has("18446744073709551616") && "18446744073709551616".parse::<u64>().is_err());
        // Reals beyond f64 read as infinity or zero; NaN reads as NaN.
        assert_eq!("1e400".parse::<f64>(), Ok(f64::INFINITY));
        assert_eq!("-1e400".parse::<f64>(), Ok(f64::NEG_INFINITY));
        assert_eq!("1e-400".parse::<f64>(), Ok(0.0));
        assert!("NaN".parse::<f64>().unwrap().is_nan());
        // And some are not numbers at all.
        for broken in ["1e", "1.2.3", "--1", "0x10"] {
            assert!(has(broken) && broken.parse::<f64>().is_err(), "{broken}");
        }
        // The binary lists hold the edges too.
        assert!(HOSTILE_U32.contains(&0) && HOSTILE_U32.contains(&u32::MAX));
        assert!(HOSTILE_F32.iter().any(|v| v.is_nan()));
        assert!(HOSTILE_F32.contains(&f32::INFINITY));
        assert!(HOSTILE_F32.contains(&f32::NEG_INFINITY));
        assert!(HOSTILE_F32.iter().any(|v| v.is_subnormal()));
    }

    #[test]
    fn number_spans_find_numbers_not_names() {
        let text = b"#12=POINT('',(0.,-1.5,2.E+01)); TASK1 x2 $7 1e-6 .5 -.5 a.5";
        let found: Vec<&str> = number_spans(text)
            .into_iter()
            .map(|r| std::str::from_utf8(&text[r]).unwrap())
            .collect();
        assert_eq!(
            found,
            ["12", "0.", "-1.5", "2.E+01", "7", "1e-6", ".5", "-.5"]
        );
        assert!(number_spans(b"").is_empty());
        assert!(number_spans(b"no numbers - here + . e").is_empty());
        // An exponent without digits is not part of the number.
        let text = b"3e+";
        let spans = number_spans(text);
        assert_eq!(spans, vec![Range { start: 0, end: 1 }]);
    }

    #[test]
    fn replace_number_swaps_exactly_one_number() {
        let mut rng = SplitMix64::new(13);
        let seed = b"count 12 of 345 items".to_vec();
        for _ in 0..200 {
            let mut d = seed.clone();
            assert!(replace_number(&mut rng, &mut d, &["X"], 1000));
            let text = String::from_utf8(d).unwrap();
            assert!(
                text == "count X of 345 items" || text == "count 12 of X items",
                "{text}"
            );
        }
        // Hostile numbers go in whole.
        let mut d = b"n=1".to_vec();
        assert!(replace_number(&mut rng, &mut d, &["4294967296"], 1000));
        assert_eq!(d, b"n=4294967296");
        // The cap holds.
        let mut d = b"n=1".to_vec();
        assert!(replace_number(&mut rng, &mut d, HOSTILE_NUMBERS, 4));
        assert!(d.len() <= 4);
        // Nothing to replace, or nothing to replace it with.
        let mut d = b"none".to_vec();
        assert!(!replace_number(&mut rng, &mut d, HOSTILE_NUMBERS, 100));
        assert_eq!(d, b"none");
        let mut d = b"7".to_vec();
        let empty: &[&str] = &[];
        assert!(!replace_number(&mut rng, &mut d, empty, 100));
        assert_eq!(d, b"7");
    }

    #[test]
    fn deep_nesting_is_balanced() {
        let s = deep_nesting("(", "x", ")", 3);
        assert_eq!(s, "(((x)))");
        let deep = deep_nesting("[", "", "]", 10_000);
        assert_eq!(deep.len(), 20_000);
        assert!(deep.starts_with("[[[") && deep.ends_with("]]]"));
        assert_eq!(deep_nesting("(", "x", ")", 0), "x");
    }
}
