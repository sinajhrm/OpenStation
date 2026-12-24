//! Golden files of the virtual controller's runs, held exactly on the
//! machine that wrote them and closely everywhere else (docs/testing.md
//! "Golden / regression fixtures"; plan decision D18).
//!
//! This is the part of the golden-file helper that does not know the
//! virtual controller's report type: which machine wrote the files, which
//! of the two holds applies, the two comparisons, blessing, and the file of
//! deviations. Turning a run report into text, and the bookkeeping of the
//! runs a unit test makes, stay with the report in
//! `crates/virtual-controller/tests/common/golden.rs`, which re-exports
//! every name of this module its tests use. Other golden logs of the same
//! engine (the app's traces) are held by the same rules and the same
//! record, so that there is one set of tolerances in the workspace. The
//! full story: docs/decisions.md, package ENG-2e.
//!
//! A golden text is a report the engine wrote: lines at the left margin
//! start a part, the lines of a part are indented under it, numbers are
//! printed so that they read back exactly, and the parts `error:` and
//! `log:` hold text the run printed for a reader.
//!
//! # Two ways to hold a run against its file
//!
//! The numbers of a run depend on more than the engine. The standard
//! library leaves the rounding of `sin`, `cos`, `atan2`, `powi` and their
//! like to the platform, and the motion code uses them: another operating
//! system, another version of the same system's C library, and an
//! optimized build each compute some results a last bit differently. Most
//! such bits stay where they are (a cycle time of 1.1006384771867426 s
//! becomes 1.1006384771867428 s); a planner that divides a path into
//! steps can turn one into the seventh digit of a move's time (seen
//! between Windows and Linux: 3.105425265 s and 3.105424999 s).
//!
//! So a file is held in one of two ways ([`Hold`]):
//!
//! - **Exact**, on the machine the files were written on, in a debug
//!   build: every character must agree. This is what pins the engine
//!   through a change that must not move anything, to the last bit of
//!   every sample.
//! - **Close**, everywhere else (another system, another C library, an
//!   optimized build): text and whole numbers must agree, a number with a
//!   decimal point may differ by [`CLOSE_ABS`] plus [`CLOSE_REL`] of its
//!   size, a trace may be one sample longer or shorter, and the
//!   fingerprints are not compared (the summaries are). In the text the
//!   run printed (the error and the log), a number the engine rounded for
//!   a reader may also differ by one of its last printed place; which
//!   numbers those are is a short list ([`rounding_slack`]: a few
//!   fixed-place formats, and the `\Num` value that ends a `TPWrite: `
//!   line, printed to six significant digits), and every other printed
//!   number is held like the rest. Because the engine prints a whole value
//!   without a point and a value a last bit off it with one (`3` and
//!   `3.0000000000000004`, `2` and `2.00001`), a whole number on one side
//!   of a printed line and a number with a point on the other are compared
//!   as numbers; in a line of numbers printed in full they are different
//!   text. This finds a robot that does something else on another system;
//!   it does not find a changed last bit.
//!
//! Which machine wrote the files is recorded in one file for the whole
//! workspace, `crates/virtual-controller/tests/golden/machine.txt`
//! ([`machine_record_path`]), as the fingerprint of its floating-point
//! library ([`math_fingerprint`]: the results of those functions over a
//! few thousand fixed inputs). A machine whose fingerprint is the recorded
//! one holds the files exactly; nothing has to be set for that, here or in
//! CI.
//!
//! The fingerprint and the build kind are this crate's, compiled in the
//! same profile as the test that calls it: the workspace sets no profile
//! of its own for any one package, so a debug test build compiles this
//! module as a debug build too.
//!
//! `OPENSTATION_GOLDEN_EXACT=1` demands the exact hold: the run fails with
//! the reason when this machine or this build cannot give it (the check
//! for the development machine, whose C library a system update can
//! change without notice). `OPENSTATION_GOLDEN_EXACT=0` takes the close
//! hold even on the machine that wrote the files.
//!
//! `OPENSTATION_GOLDEN_DEVIATIONS=<file>` appends one line per compared
//! run to that file: how much of the tolerance the run's most different
//! number used, and that number on both sides. CI prints the file after
//! the tests, so a system that drifts towards the tolerance is seen before
//! it fails.
//!
//! # Writing the files
//!
//! `OPENSTATION_BLESS=1` rewrites the files of the tests that run. The
//! files pin what the engine does; a difference after a change to the
//! engine is looked into before anything is blessed. Blessing takes a
//! debug build on the machine that wrote the files: a few files written
//! elsewhere would mix two machines' numbers, and the exact hold would
//! then fail on both. Never bless from a CI result.
//!
//! To move the files to another machine (the first one is gone, or its C
//! library has changed): run the tests there first, so that the close hold
//! shows that nothing but last bits differs; then delete
//! `crates/virtual-controller/tests/golden/machine.txt` and bless every
//! test of the virtual controller in one run
//! (`cargo test -p virtual-controller`), and every other test crate whose
//! golden files this module holds; then read the difference: it may touch
//! last digits, fingerprints and `machine.txt`, nothing else.

// A test helper: a difference, a refused blessing or a file it cannot
// read or write fails the running test, and a test fails by panicking.
#![allow(clippy::panic)]

use std::fmt::Write as _;
use std::fs;
use std::hint::black_box;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Whether this run rewrites golden files instead of comparing with them
/// (`OPENSTATION_BLESS=1`).
pub fn blessing() -> bool {
    std::env::var_os("OPENSTATION_BLESS").is_some_and(|v| v == "1")
}

/// Whether this build is the kind the golden files were written by: a
/// debug build, the build `cargo test` makes (see the module comment).
pub fn pinned_build() -> bool {
    cfg!(debug_assertions)
}

// ---- The machine the files were written on ---------------------------------

/// A 64-bit FNV-1a fingerprint, fed with the exact bits of the numbers.
/// The trace fingerprints of a report and [`math_fingerprint`] are made
/// with it.
#[derive(Clone, Debug)]
pub struct Fingerprint(u64);

impl Default for Fingerprint {
    fn default() -> Self {
        Self::new()
    }
}

impl Fingerprint {
    /// The fingerprint of nothing (FNV-1a's start value).
    pub fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    /// Feed `bytes`.
    pub fn bytes(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    /// Feed the exact bits of `v`.
    pub fn number(&mut self, v: f64) {
        self.bytes(&v.to_bits().to_le_bytes());
    }

    /// The fingerprint of what was fed so far.
    pub fn value(&self) -> u64 {
        self.0
    }
}

/// The fingerprint of this machine's floating-point library in this
/// build: the results, bit for bit, of the functions whose rounding the
/// standard library leaves to the platform, over 4 096 rounds of fixed
/// inputs in the ranges the motion code uses (angles, small angles,
/// ratios, lengths in millimetres). Addition, multiplication, division
/// and the square root are the same everywhere and are not in it.
///
/// Two machines with the same fingerprint compute a run to the same bits
/// as far as anyone can tell without running it; the engine's own code
/// has no part in the fingerprint, so a change to the engine cannot move
/// it.
pub fn math_fingerprint() -> u64 {
    static FINGERPRINT: OnceLock<u64> = OnceLock::new();
    *FINGERPRINT.get_or_init(|| {
        let mut fp = Fingerprint::new();
        // SplitMix64 (Vigna's reference generator), as numbers in [0, 1).
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move || {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            // 52 random bits as the fraction of a number in [1, 2).
            f64::from_bits(0x3FF0_0000_0000_0000 | (z >> 12)) - 1.0
        };
        for _ in 0..4096 {
            let (u, v) = (next(), next());
            // `black_box`: the calls are made when the test runs, not
            // worked out by the compiler.
            let angle = black_box((u * 2.0 - 1.0) * 4.0 * std::f64::consts::PI);
            let small = black_box((v * 2.0 - 1.0) * 1e-3);
            let ratio = black_box(v * 2.0 - 1.0);
            let length = black_box(u * 4000.0 - 2000.0);
            let other = black_box(v * 4000.0 - 2000.0);
            let positive = black_box(u * 100.0 + 1e-6);
            let (sin, cos) = angle.sin_cos();
            for result in [
                angle.sin(),
                angle.cos(),
                angle.tan(),
                sin,
                cos,
                small.sin(),
                small.cos(),
                small.tan(),
                ratio.asin(),
                ratio.acos(),
                ratio.atan(),
                length.atan(),
                other.atan2(length),
                ratio.atan2(small),
                length.hypot(other),
                positive.ln(),
                positive.log10(),
                ratio.exp(),
                (ratio * 20.0).exp(),
                positive.powf(ratio),
                positive.powf(1.5),
                positive.cbrt(),
                angle.powi(2),
                angle.powi(3),
                angle.powi(5),
                ratio.powi(7),
            ] {
                fp.number(result);
            }
        }
        fp.value()
    })
}

/// Where the record of the machine that wrote the golden files is, or is
/// to be written: `crates/virtual-controller/tests/golden/machine.txt` of
/// the workspace, the one record for every golden file this module holds.
/// Found from this crate's own folder (`crates/fuzzkit`), so it is the
/// same path from every crate of the workspace. The file need not exist
/// (see [`machine_record`]).
pub fn machine_record_path() -> PathBuf {
    let fuzzkit = Path::new(env!("CARGO_MANIFEST_DIR"));
    fuzzkit
        .parent()
        .unwrap_or(fuzzkit)
        .join("virtual-controller")
        .join("tests")
        .join("golden")
        .join("machine.txt")
}

/// The record of the machine that wrote the golden files
/// ([`machine_record_path`]), or what is wrong when it is not there, as
/// the message to fail with.
pub fn machine_record() -> Result<PathBuf, String> {
    existing_record(machine_record_path())
}

/// `path` when it is a file, else why the record is missing.
fn existing_record(path: PathBuf) -> Result<PathBuf, String> {
    if path.is_file() {
        return Ok(path);
    }
    Err(format!(
        "{}: the record of the machine that wrote the golden files is not there. It belongs at \
         crates/virtual-controller/tests/golden/machine.txt of the OpenStation workspace, and \
         fuzzkit finds it from its own folder, so fuzzkit must be the workspace's crates/fuzzkit. \
         Without the record every golden file is held closely, never exactly; a blessing run in \
         a debug build on the machine that writes the files records that machine \
         (crates/fuzzkit/src/golden.rs, \"Writing the files\").",
        path.display()
    ))
}

/// The fingerprint recorded in the machine record at `path`, or why there
/// is none, as a message: the file cannot be read, or its first line that
/// starts with `math: ` holds no hexadecimal number.
pub fn read_record(path: &Path) -> Result<u64, String> {
    let text = fs::read_to_string(path).map_err(|e| {
        format!(
            "{}: cannot read the record of the machine that wrote the golden files: {e}",
            path.display()
        )
    })?;
    let Some(hex) = text.lines().find_map(|line| line.strip_prefix("math: ")) else {
        return Err(format!(
            "{}: no line `math: <fingerprint>`, so it records no machine",
            path.display()
        ));
    };
    u64::from_str_radix(hex.trim(), 16).map_err(|e| {
        format!(
            "{}: `math: {}` is not a fingerprint in hexadecimal digits: {e}",
            path.display(),
            hex.trim()
        )
    })
}

/// The fingerprint recorded in the machine record at `path`; `None`
/// without a readable record ([`read_record`] says why).
pub fn recorded_math(path: &Path) -> Option<u64> {
    read_record(path).ok()
}

/// Record the machine of fingerprint `here` as the one that wrote the
/// golden files, in the machine record at `path` (its folder is made when
/// missing).
pub fn record_math(path: &Path, here: u64) {
    let text = format!(
        "# The golden files of this folder were written by a debug build on a\n\
         # machine whose floating-point library has this fingerprint. Only such\n\
         # a machine holds them character for character; every other machine\n\
         # compares numbers within a tolerance. crates/fuzzkit/src/golden.rs\n\
         # says how the fingerprint is made and how the files are moved to\n\
         # another machine.\n\
         math: {here:016x}\n"
    );
    write_golden(path, &text);
}

/// How a run is held against its golden text (see the module comment).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    /// Character for character: the machine that wrote the files, in a
    /// debug build.
    Exact,
    /// Text and whole numbers as they are, other numbers within
    /// [`CLOSE_ABS`] plus [`CLOSE_REL`] of their size: every other machine
    /// and build.
    Close,
}

/// How this test program holds the golden files. Fails with the reason
/// when `OPENSTATION_GOLDEN_EXACT=1` demands a hold this machine or this
/// build cannot give.
pub fn hold() -> Hold {
    static HOLD: OnceLock<Hold> = OnceLock::new();
    *HOLD.get_or_init(|| {
        let wish = std::env::var("OPENSTATION_GOLDEN_EXACT").ok();
        decide_hold(
            wish.as_deref(),
            pinned_build(),
            recorded_math(&machine_record_path()),
            math_fingerprint(),
        )
        .unwrap_or_else(|why| panic!("{why}"))
    })
}

/// The rule of [`hold`], without the environment: `wish` is the value of
/// `OPENSTATION_GOLDEN_EXACT`, `debug_build` whether this is a debug
/// build, `recorded` the fingerprint in `machine.txt`, `here` this
/// machine's.
pub fn decide_hold(
    wish: Option<&str>,
    debug_build: bool,
    recorded: Option<u64>,
    here: u64,
) -> Result<Hold, String> {
    let wrote_the_files = debug_build && recorded == Some(here);
    match wish {
        Some("0") => Ok(Hold::Close),
        Some("1") if wrote_the_files => Ok(Hold::Exact),
        Some("1") if !debug_build => Err(
            "OPENSTATION_GOLDEN_EXACT=1: the golden files hold exactly for debug builds only \
             (`cargo test`, not `--release`)"
                .to_owned(),
        ),
        Some("1") => Err(format!(
            "OPENSTATION_GOLDEN_EXACT=1: this machine's floating-point library is not the one the \
             golden files were written with (recorded {}, here {here:016x}), so they cannot be \
             held character for character here. If this is the machine that wrote them, its C \
             library has changed: crates/fuzzkit/src/golden.rs says how to move the files.",
            recorded.map_or_else(|| "nothing".to_owned(), |r| format!("{r:016x}")),
        )),
        _ if wrote_the_files => Ok(Hold::Exact),
        _ => Ok(Hold::Close),
    }
}

/// Whether a blessing run may write golden files: only a debug build, on
/// the machine that wrote the files (`recorded` is the fingerprint in
/// `machine.txt`, `here` this machine's) or on the first machine to write
/// any. `Ok(true)` says that this machine is the first and is to be
/// recorded; `Err` is the refusal, as the message to fail with.
pub fn may_bless(debug_build: bool, recorded: Option<u64>, here: u64) -> Result<bool, String> {
    if !debug_build {
        return Err(
            "the golden files hold exactly for debug builds: bless with `cargo test`, not with \
             `--release`"
                .to_owned(),
        );
    }
    match recorded {
        Some(recorded) if recorded == here => Ok(false),
        Some(recorded) => Err(format!(
            "the golden files were written on a machine with another floating-point library \
             (recorded {recorded:016x}, here {here:016x}); a few files blessed here would mix two \
             machines' numbers. Bless on that machine, or move every file here: \
             crates/fuzzkit/src/golden.rs says how."
        )),
        None => Ok(true),
    }
}

/// Before the first file of a blessing run is written: [`may_bless`]
/// (failing the test with its refusal), and the record of the first
/// machine to write any.
pub fn ready_to_bless() {
    static READY: OnceLock<()> = OnceLock::new();
    READY.get_or_init(|| {
        let here = math_fingerprint();
        let record = machine_record_path();
        match may_bless(pinned_build(), recorded_math(&record), here) {
            Ok(true) => record_math(&record, here),
            Ok(false) => {}
            Err(why) => panic!("{why}"),
        }
    });
}

// ---- The exact hold --------------------------------------------------------

/// The first difference between a golden text and what a test produced, as
/// the message to fail with; `None` when they agree character for
/// character. Compared line by line, so a checkout with other line endings
/// still agrees.
pub fn golden_difference(want: &str, got: &str) -> Option<String> {
    let (mut want_lines, mut got_lines) = (want.lines(), got.lines());
    let mut n = 0;
    loop {
        n += 1;
        match (want_lines.next(), got_lines.next()) {
            (None, None) => return None,
            (Some(w), Some(g)) if w == g => {}
            (Some(w), Some(g)) => {
                return Some(format!(
                    "first difference at line {n}:\n  want: {w}\n  got:  {g}"
                ));
            }
            (Some(w), None) => {
                return Some(format!(
                    "the golden file has {} more line(s), from line {n}:\n  want: {w}\n  got:  \
                     (nothing)",
                    1 + want_lines.count()
                ));
            }
            (None, Some(g)) => {
                return Some(format!(
                    "the output has {} more line(s), from line {n}:\n  want: (nothing)\n  got:  \
                     {g}",
                    1 + got_lines.count()
                ));
            }
        }
    }
}

// ---- The close hold --------------------------------------------------------

/// What a number with a decimal point may differ by on a machine that did
/// not write the files, whatever its size...
pub const CLOSE_ABS: f64 = 2e-3;
/// ...plus this share of its size. Together: 2 ms and 0.1 % of a time,
/// 0.002 rad and 0.1 % of an angle, 0.002 mm and 0.1 % of a position.
///
/// The largest difference seen between machines so far is 2.7e-7 s in a
/// cycle time of 3.1 s (Linux against Windows; most are a last bit). The
/// tolerance is far above that on purpose: a run that takes another path
/// or another time on some system differs by much more, and a tolerance
/// near the seen differences would fail CI whenever a system's C library
/// changes.
pub const CLOSE_REL: f64 = 1e-3;

/// The number of a line that differs most between two machines.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Deviation {
    /// The difference as a share of what the line allows (1 is the limit).
    pub used: f64,
    /// The golden number.
    pub want: f64,
    /// The number of this run.
    pub got: f64,
}

/// A golden text against another machine's output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Closeness {
    /// What differs beyond the tolerance, one entry per line, in order.
    pub problems: Vec<String>,
    /// The number that used most of its tolerance, with the start of its
    /// line; `None` when no number differs at all.
    pub widest: Option<(String, Deviation)>,
}

/// One piece of a line.
#[derive(Debug, PartialEq)]
enum Token<'a> {
    /// Anything that is not a number.
    Text(&'a str),
    /// A number without a decimal point or an exponent: a count, a place
    /// in the source, a value printed without decimals. It must agree.
    Whole(&'a str),
    /// A number with a decimal point or an exponent, how many digits
    /// follow the point (`None` with an exponent), and whether it is
    /// written with a plus sign.
    Number(f64, Option<u32>, bool),
}

/// A line as text and numbers. A number starts at a digit that does not
/// continue a word (`p10` and `v1000` are text), takes the sign right
/// before it unless the sign follows a word or a number (`t=-0.5` holds
/// -0.5, `5-3` holds 5 and 3), and a decimal point only with a digit
/// after it (`0..0` holds two whole numbers).
fn tokens(line: &str) -> Vec<Token<'_>> {
    let bytes = line.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let digit = |at: usize| bytes.get(at).is_some_and(u8::is_ascii_digit);
    let mut out = Vec::new();
    let mut text_from = 0;
    let mut i = 0;
    while i < bytes.len() {
        let continues = i > 0 && word(bytes[i - 1]);
        if !digit(i) || continues {
            i += 1;
            continue;
        }
        let signed = i > 0
            && matches!(bytes[i - 1], b'-' | b'+')
            && !(i > 1 && (word(bytes[i - 2]) || matches!(bytes[i - 2], b')' | b']' | b'.')));
        let start = if signed { i - 1 } else { i };
        let mut end = i;
        while digit(end) {
            end += 1;
        }
        let mut places = None;
        if bytes.get(end) == Some(&b'.') && digit(end + 1) {
            let point = end;
            end += 1;
            while digit(end) {
                end += 1;
            }
            places = u32::try_from(end - point - 1).ok();
        }
        let mut exponent = false;
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let mut at = end + 1;
            if matches!(bytes.get(at), Some(b'-' | b'+')) {
                at += 1;
            }
            if digit(at) {
                while digit(at) {
                    at += 1;
                }
                end = at;
                exponent = true;
            }
        }
        // Digits are ASCII, so every cut is between characters.
        if text_from < start {
            out.push(Token::Text(&line[text_from..start]));
        }
        let number = &line[start..end];
        let plus = number.starts_with('+');
        match number.parse::<f64>() {
            Ok(value) if exponent => out.push(Token::Number(value, None, plus)),
            Ok(value) if places.is_some() => out.push(Token::Number(value, places, plus)),
            _ => out.push(Token::Whole(number)),
        }
        text_from = end;
        i = end;
    }
    if text_from < line.len() {
        out.push(Token::Text(&line[text_from..]));
    }
    out
}

/// The name and the length of a trace from its line
/// (`trajectory: 658 samples, fingerprint 99e359fd15213b13`). The two
/// names are the sampled traces of the virtual controller's report.
fn trace_header(line: &str) -> Option<(&str, usize)> {
    let (name, rest) = line.split_once(": ")?;
    if name != "trajectory" && name != "tcp_trace" {
        return None;
    }
    let (count, fingerprint) = rest.split_once(" samples, fingerprint ")?;
    if fingerprint.len() != 16 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((name, count.parse().ok()?))
}

/// What a line of a report holds, for the close hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Numbers printed in full.
    Full,
    /// Text a run printed (the error and the log). Some of its numbers
    /// the engine rounded for a reader, and such a number may also differ
    /// by one of its last printed place ([`rounding_slack`]); the others
    /// are printed in full and are held like every number.
    Printed,
}

/// What one of the last printed place is worth for the `k`th piece of a
/// line the run printed, where the engine rounded that number for a
/// reader; 0 for every other piece.
///
/// A rounded number can differ by a whole unit of its last place between
/// two machines whose numbers differ by a last bit: 0.4950000001 s is
/// "+0.50 s" and 0.4949999999 s is "+0.49 s". The formats below are the
/// virtual controller's (the engine in `crates/virtual-controller/src`);
/// they are few, and each is known by what stands around it:
///
/// - `+0.50 s`, two places with a plus sign: how long a move was held
///   back;
/// - `12.3°`, one place: an angle of a singularity note;
/// - `(1500.0, -200.0, 1300.0) mm`, one place each: a position;
/// - `wrist centre 30 mm from axis 1`, no place: a distance in whole
///   millimetres;
/// - the number that ends a `TPWrite: ` line ([`tpwrite_unit`]): the
///   `\Num` value, which `fmt_rapid_num` prints to six significant digits
///   with a precision it works out when the program runs (no fixed-place
///   format shows it in the source), and as a whole number from 100 000
///   on or within 0.000005 of a whole number; one unit of its sixth
///   significant digit (of its last digit, from 100 000 on). Two whole
///   numbers there may differ by that one unit and no more (`123456` and
///   `123457` agree, `123456` and `123458` do not).
///
/// A time with three places (`1.852 s`) needs nothing: one of its last
/// place is less than [`CLOSE_ABS`]. Every other number of a printed line
/// (a wait's length, a signal's value, a value a program printed in any
/// other way) is printed in full by `fmt_num`, and gets no slack:
/// `WaitTime 0.5 s` is not `WaitTime 0.6 s` on any machine, nor is
/// `TPWrite: 0.5` against `TPWrite: 0.6` (one unit of its sixth digit is
/// 0.000001). The log cannot tell a `\Num` value from digits that end the
/// program's own string, so those get the same unit.
///
/// The virtual controller's `tests/golden_rules.rs` reads the engine's
/// source and fails when it prints a number in a fixed-place format that
/// is not one of these, or in one the scan cannot read. A golden log of
/// another program that rounds numbers in formats of its own needs them
/// taught here first.
fn rounding_slack(line: &[Token<'_>], k: usize) -> f64 {
    if let Some(unit) = tpwrite_unit(line, k) {
        return unit;
    }
    let text = |at: usize| match line.get(at) {
        Some(Token::Text(t)) => *t,
        _ => "",
    };
    let after = text(k + 1);
    let before = if k > 0 { text(k - 1) } else { "" };
    match line.get(k) {
        Some(Token::Number(_, Some(2), true)) if after.starts_with(" s") => 0.01,
        Some(Token::Number(_, Some(1), _)) if after.starts_with('°') || in_position(line, k) => {
            0.1
        }
        // The axis number that follows is a piece of its own.
        Some(Token::Whole(_))
            if before.ends_with("wrist centre ") && after.starts_with(" mm from axis") =>
        {
            1.0
        }
        _ => 0.0,
    }
}

/// Whether the `k`th piece is a coordinate of a position printed as
/// `(x, y, z) mm`, one place each.
fn in_position(line: &[Token<'_>], k: usize) -> bool {
    let mut at = k;
    loop {
        match (line.get(at), line.get(at + 1)) {
            (Some(Token::Number(_, Some(1), _)), Some(Token::Text(t))) if t.starts_with(") mm") => {
                return true;
            }
            (Some(Token::Number(_, Some(1), _)), Some(Token::Text(", "))) => at += 2,
            _ => return false,
        }
    }
}

/// One unit of the last digit `fmt_rapid_num` prints, when the `k`th
/// piece is the number that ends a `TPWrite: ` line; `None` for every
/// other piece. Six significant digits: a unit of the sixth below 100 000,
/// a unit of the last digit (1) from there on, where the number is printed
/// whole. This follows the engine's `fmt_rapid_num` (its reading of the
/// manual is assumption A-M4-U21 in docs/decisions.md): the two change
/// together.
fn tpwrite_unit(line: &[Token<'_>], k: usize) -> Option<f64> {
    let tpwrite =
        matches!(line.first(), Some(Token::Text(t)) if t.trim_start().starts_with("TPWrite: "));
    if !tpwrite || k + 1 != line.len() {
        return None;
    }
    let value = match line.get(k)? {
        Token::Whole(w) => w.parse::<f64>().ok()?,
        Token::Number(v, ..) => *v,
        Token::Text(_) => return None,
    };
    // Zero has no last digit to speak of; it gets the tolerance of every
    // number.
    if !value.is_normal() {
        return None;
    }
    let digits_before_the_point = value.abs().log10().floor() + 1.0;
    Some(10f64.powf(digits_before_the_point.min(6.0) - 6.0))
}

/// Two whole numbers that are the same rounded number on two machines:
/// they may differ by one `unit` ([`tpwrite_unit`]: of their sixth
/// significant digit, of their last digit from 100 000 on), and by no
/// more.
fn within_one_unit(want: &str, got: &str, unit: f64) -> Result<Deviation, String> {
    let (Ok(w), Ok(g)) = (want.parse::<f64>(), got.parse::<f64>()) else {
        return Err(format!("{want} and {got} are whole numbers and must agree"));
    };
    // A hair over one unit: a power of ten below 1 is not exact in binary.
    let allowed = unit * (1.0 + 1e-9);
    let off = (w - g).abs();
    if off.is_nan() || off > allowed {
        // Below 100 000 a whole number stands for six significant digits
        // (`2` is 2.00000): its unit is that of the sixth, not of the last
        // digit printed.
        let digit = if unit < 0.5 {
            format!("their sixth significant digit ({unit:.0e})")
        } else {
            "their last digit (1)".to_owned()
        };
        return Err(format!(
            "{want} and {got} are TPWrite numbers {off} apart, more than one unit of {digit}"
        ));
    }
    Ok(Deviation {
        used: off / allowed,
        want: w,
        got: g,
    })
}

/// Two numbers of another machine against each other: how much of the
/// tolerance they use, or that they differ by more. `last_place` is what
/// one of the last printed place is worth for a rounded number, else 0.
fn close_number(want: f64, got: f64, last_place: f64) -> Result<Deviation, String> {
    let allowed = CLOSE_ABS + CLOSE_REL * want.abs().max(got.abs()) + last_place;
    let off = (want - got).abs();
    if off.is_nan() || off > allowed {
        return Err(format!(
            "{want:?} and {got:?} differ by {off:.3e}, more than {allowed:.3e}"
        ));
    }
    Ok(Deviation {
        used: off / allowed,
        want,
        got,
    })
}

/// The wider of two deviations.
fn wider(a: Option<Deviation>, b: Option<Deviation>) -> Option<Deviation> {
    match (a, b) {
        (Some(a), Some(b)) => Some(if b.used > a.used { b } else { a }),
        (a, b) => a.or(b),
    }
}

/// One golden line against the same line of another machine's output:
/// the number that differs most, or why the lines do not agree.
fn close_line(want: &str, got: &str, kind: Kind) -> Result<Option<Deviation>, String> {
    if want == got {
        return Ok(None);
    }
    if let (Some((want_name, want_len)), Some((got_name, got_len))) =
        (trace_header(want), trace_header(got))
    {
        if want_name != got_name {
            return Err("another trace".to_owned());
        }
        // A run that takes a last bit longer can end just past a sample
        // time instead of just before it.
        return match want_len.abs_diff(got_len) {
            0 => Ok(None),
            // The limit: one sample is all a trace may differ by. The two
            // lengths are the numbers on both sides.
            1 => Ok(Some(Deviation {
                used: 1.0,
                want: count(want_len),
                got: count(got_len),
            })),
            _ => Err(format!("{want_len} samples and {got_len}")),
        };
    }
    let (want_tokens, got_tokens) = (tokens(want), tokens(got));
    if want_tokens.len() != got_tokens.len() {
        return Err("the text differs".to_owned());
    }
    // What a rounded number of a printed line may differ by on top.
    let slack = |k: usize| match kind {
        Kind::Printed => rounding_slack(&want_tokens, k).max(rounding_slack(&got_tokens, k)),
        Kind::Full => 0.0,
    };
    // One unit of the last digit of a TPWrite number, on either side.
    let tpwrite = |k: usize| match kind {
        Kind::Printed => match (tpwrite_unit(&want_tokens, k), tpwrite_unit(&got_tokens, k)) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        },
        Kind::Full => None,
    };
    let mut widest: Option<Deviation> = None;
    for (k, pair) in want_tokens.iter().zip(&got_tokens).enumerate() {
        match pair {
            (Token::Text(w), Token::Text(g)) if w == g => {}
            (Token::Whole(w), Token::Whole(g)) if w == g => {}
            (Token::Whole(w), Token::Whole(g)) => {
                // The TPWrite number, printed whole: one unit, no more.
                if let Some(unit) = tpwrite(k) {
                    widest = wider(widest, Some(within_one_unit(w, g, unit)?));
                    continue;
                }
                // A distance in whole millimetres is a rounded number too.
                let rounded = slack(k);
                match (w.parse::<f64>(), g.parse::<f64>()) {
                    (Ok(w), Ok(g)) if rounded > 0.0 => {
                        widest = wider(widest, Some(close_number(w, g, rounded)?));
                    }
                    _ => return Err(format!("{w} and {g} are whole numbers and must agree")),
                }
            }
            (Token::Number(w, ..), Token::Number(g, ..)) => {
                widest = wider(widest, Some(close_number(*w, *g, slack(k))?));
            }
            // `fmt_num` and `fmt_rapid_num` print a whole value without a
            // point and a value a last bit off it with one; in a line of
            // numbers printed in full, the two are different text.
            (Token::Whole(w), Token::Number(g, ..)) if kind == Kind::Printed => {
                let w = w
                    .parse::<f64>()
                    .map_err(|_| "the text differs".to_owned())?;
                widest = wider(widest, Some(close_number(w, *g, slack(k))?));
            }
            (Token::Number(w, ..), Token::Whole(g)) if kind == Kind::Printed => {
                let g = g
                    .parse::<f64>()
                    .map_err(|_| "the text differs".to_owned())?;
                widest = wider(widest, Some(close_number(*w, g, slack(k))?));
            }
            _ => return Err("the text differs".to_owned()),
        }
    }
    Ok(widest)
}

/// A number of samples as the number a [`Deviation`] holds.
fn count(samples: usize) -> f64 {
    u32::try_from(samples).map_or(f64::INFINITY, f64::from)
}

/// A golden text against the output of a machine that did not write it
/// (the close hold of the module comment).
pub fn closeness(want: &str, got: &str) -> Closeness {
    let want_lines: Vec<&str> = want.lines().collect();
    let got_lines: Vec<&str> = got.lines().collect();
    let mut result = Closeness::default();
    // A line at the left margin starts a part of the report; the lines
    // under it are indented.
    let mut part = Kind::Full;
    for (i, (w, g)) in want_lines.iter().zip(&got_lines).enumerate() {
        let kind = if w.starts_with(' ') {
            part
        } else {
            part = if w.starts_with("log: ") {
                Kind::Printed
            } else {
                Kind::Full
            };
            // The error is text the run printed; every other heading
            // holds a count or numbers in full.
            if w.starts_with("error: ") {
                Kind::Printed
            } else {
                Kind::Full
            }
        };
        match close_line(w, g, kind) {
            Ok(None) => {}
            Ok(Some(deviation)) => {
                if result
                    .widest
                    .as_ref()
                    .is_none_or(|(_, d)| deviation.used > d.used)
                {
                    let label: String = w.trim_start().chars().take(24).collect();
                    result.widest = Some((label, deviation));
                }
            }
            Err(why) => result
                .problems
                .push(format!("line {}: {why}\n  want: {w}\n  got:  {g}", i + 1)),
        }
    }
    if want_lines.len() != got_lines.len() {
        result.problems.push(format!(
            "the golden text has {} line(s), the output {}",
            want_lines.len(),
            got_lines.len()
        ));
    }
    result
}

/// What differs between a golden text and the output of a machine that did
/// not write it, as the message to fail with; `None` when they agree
/// within the tolerance. Every differing line is counted, the first six
/// are shown.
pub fn close_difference(want: &str, got: &str) -> Option<String> {
    const SHOWN: usize = 6;
    let problems = closeness(want, got).problems;
    if problems.is_empty() {
        return None;
    }
    let mut message = format!(
        "{} line(s) differ by more than another machine may (text and whole numbers must agree, \
         other numbers within {CLOSE_ABS} + {CLOSE_REL} of their size):",
        problems.len()
    );
    for problem in problems.iter().take(SHOWN) {
        let _ = write!(message, "\n{problem}");
    }
    if problems.len() > SHOWN {
        let _ = write!(message, "\n(and {} more)", problems.len() - SHOWN);
    }
    Some(message)
}

/// The environment variable that names the file the deviations go to
/// (see the module comment).
pub const DEVIATIONS_FILE: &str = "OPENSTATION_GOLDEN_DEVIATIONS";

/// The line of the deviations file for the run `name`, with its line
/// break. Tab-separated: the share of the tolerance its most different
/// number used, the name, the start of that number's line and the number
/// on both sides. The third field is `same` for a run that agrees
/// character for character and `fingerprints only` for one whose numbers
/// all agree; a run beyond the tolerance starts with 9.999 and says how
/// many lines differ.
///
/// The CI step that prints the file sorts it by the first field as a
/// number and counts the lines whose third field is `same`
/// (`.github/workflows/ci.yml`), so the form of this line is part of what
/// the tests pin.
pub fn deviation_line(name: &str, want: &str, got: &str) -> String {
    if golden_difference(want, got).is_none() {
        return format!("{:.3e}\t{name}\tsame\n", 0.0);
    }
    let closeness = closeness(want, got);
    match (closeness.problems.len(), closeness.widest) {
        (0, Some((label, d))) => format!(
            "{:.3e}\t{name}\t{label}\t{:?}\t{:?}\n",
            d.used, d.want, d.got
        ),
        (0, None) => format!("{:.3e}\t{name}\tfingerprints only\n", 0.0),
        (n, _) => format!("{:.3e}\t{name}\t{n} line(s) beyond the tolerance\n", 9.999),
    }
}

/// With `OPENSTATION_GOLDEN_DEVIATIONS` set: append the run's
/// [`deviation_line`] to that file.
fn note_deviation(name: &str, want: &str, got: &str) {
    let Some(path) = std::env::var_os(DEVIATIONS_FILE) else {
        return;
    };
    let line = deviation_line(name, want, got);
    let noted = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(line.as_bytes()));
    if let Err(e) = noted {
        panic!(
            "{}: cannot note a deviation: {e}",
            Path::new(&path).display()
        );
    }
}

// ---- Comparing and blessing ------------------------------------------------

/// What differs between the golden text of the run `name` and what this
/// machine produced, under this machine's hold, as the message to fail
/// with. Notes the run's deviation first, when the run asks for it.
pub fn held_difference(name: &str, want: &str, got: &str) -> Option<String> {
    note_deviation(name, want, got);
    difference_under(hold(), want, got)
}

/// What differs between a golden text and a run's text under `hold`, as
/// the message to fail with: every character under the exact hold, the
/// rules of the close hold under the close hold.
pub fn difference_under(hold: Hold, want: &str, got: &str) -> Option<String> {
    match hold {
        Hold::Exact => golden_difference(want, got).map(|difference| {
            format!(
                "{difference}\n(the golden files pin what the engine does, on this machine to \
                 the last bit: look into the difference first; OPENSTATION_BLESS=1 rewrites the \
                 file after a deliberate change)"
            )
        }),
        Hold::Close => close_difference(want, got).map(|difference| {
            format!(
                "{difference}\n(this machine or build did not write the golden files, so numbers \
                 may differ a little; this is more. Never bless from here: look into the \
                 difference on the machine that wrote the files)"
            )
        }),
    }
}

/// Compare `text` with the golden file at `path`, or rewrite the file when
/// the run opts in with `OPENSTATION_BLESS=1` (docs/testing.md: regenerating
/// a fixture is an explicit choice for that run, and the change says why).
/// A difference fails the test and names the differing lines.
pub fn compare_or_bless(path: &Path, text: &str) {
    if blessing() {
        ready_to_bless();
        write_golden(path, text);
        return;
    }
    compare(path, text);
}

/// Compare `text` with the golden file at `path` as this machine holds it
/// (exactly where the files were written, closely elsewhere), for a test
/// that makes a run another test's golden file already pins: the same
/// program with something added that must not change its report. The file
/// is never written from here, and a blessing run compares nothing: the
/// test that owns the file may be about to rewrite it.
pub fn compare(path: &Path, text: &str) {
    if blessing() {
        return;
    }
    let want = read_golden(path);
    let name = format!(
        "{}/{}",
        path.parent()
            .and_then(Path::file_name)
            .map_or_else(String::new, |d| d.to_string_lossy().into_owned()),
        path.file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned()),
    );
    if let Some(difference) = held_difference(&name, &want, text) {
        panic!("{}: {difference}", path.display());
    }
}

/// Write the golden file at `path` with LF line endings, making its folder
/// when missing; a failure fails the test.
pub fn write_golden(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)
            .unwrap_or_else(|e| panic!("{}: cannot create the folder: {e}", dir.display()));
    }
    fs::write(path, text.replace("\r\n", "\n"))
        .unwrap_or_else(|e| panic!("{}: cannot write the golden file: {e}", path.display()));
}

/// Read the golden file at `path`; a failure fails the test and says how
/// to create the file.
pub fn read_golden(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| {
        panic!(
            "{}: cannot read the golden file: {e}\n(rerun with OPENSTATION_BLESS=1 to create it)",
            path.display()
        )
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// A folder of its own for one test, empty.
    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("fuzzkit-golden-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn the_record_of_the_workspace_is_the_virtual_controllers() {
        // Found from this crate, not from the virtual controller: the same
        // path whichever crate of the workspace asks.
        let path = machine_record_path();
        let tail: Vec<String> = path
            .components()
            .rev()
            .take(5)
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            tail,
            [
                "machine.txt",
                "golden",
                "tests",
                "virtual-controller",
                "crates"
            ],
            "{}",
            path.display()
        );
        assert_eq!(machine_record(), Ok(path.clone()));
        // The committed record names a machine.
        let recorded = read_record(&path).unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(recorded_math(&path), Some(recorded));
    }

    #[test]
    fn a_missing_record_says_where_it_belongs() {
        let dir = scratch("missing");
        let path = dir.join("machine.txt");
        let why = existing_record(path.clone()).expect_err("no file there");
        assert!(why.starts_with(&path.display().to_string()), "{why}");
        assert!(
            why.contains("crates/virtual-controller/tests/golden/machine.txt"),
            "{why}"
        );
        assert!(why.contains("held closely"), "{why}");
        let why = read_record(&path).expect_err("no file there");
        assert!(why.contains("cannot read the record"), "{why}");
        assert_eq!(recorded_math(&path), None);
        // A folder is not a record either.
        fs::create_dir_all(&path).unwrap();
        assert!(existing_record(path.clone()).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_record_is_read_and_written_where_the_caller_says() {
        let dir = scratch("record");
        // The folder is made when missing.
        let path = dir.join("nested").join("machine.txt");
        record_math(&path, 0x0123_4567_89ab_cdef);
        assert_eq!(existing_record(path.clone()), Ok(path.clone()));
        assert_eq!(read_record(&path), Ok(0x0123_4567_89ab_cdef));
        assert_eq!(recorded_math(&path), Some(0x0123_4567_89ab_cdef));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.ends_with("\nmath: 0123456789abcdef\n"), "{text}");
        assert!(
            text.lines()
                .all(|l| l.starts_with('#') || l.starts_with("math: "))
        );

        // A record without a fingerprint, or with something else in its
        // place, records no machine and says why.
        fs::write(&path, "# nothing here\n").unwrap();
        let why = read_record(&path).expect_err("no math line");
        assert!(why.contains("no line `math: <fingerprint>`"), "{why}");
        assert_eq!(recorded_math(&path), None);
        fs::write(&path, "math: not-hex\nmath: 00ff\n").unwrap();
        let why = read_record(&path).expect_err("not hexadecimal");
        assert!(why.contains("`math: not-hex`"), "{why}");
        assert_eq!(recorded_math(&path), None);
        // CRLF line endings and spaces around the number read as before.
        fs::write(&path, "# a\r\nmath:  00ff \r\n").unwrap();
        assert_eq!(recorded_math(&path), Some(0xff));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_golden_file_is_written_with_lf_in_a_folder_made_for_it() {
        let dir = scratch("write");
        let path = dir.join("a").join("b.txt");
        write_golden(&path, "one\r\ntwo\n");
        assert_eq!(fs::read(&path).unwrap(), b"one\ntwo\n");
        assert_eq!(read_golden(&path), "one\ntwo\n");
        let _ = fs::remove_dir_all(&dir);
    }
}
