//! Golden files of run reports (docs/testing.md "Golden / regression
//! fixtures"; plan decision D18).
//!
//! A run report is written as text: the error, the cycle time and the
//! final joints printed so that they read back exactly, the marks, the
//! singularity minima, the I/O trace and the log in full, and the two
//! sampled traces as their length, a fingerprint over every bit of every
//! sample, and a summary a reader can check (per axis the lowest and the
//! highest value and how far the axis went).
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
//!   numbers those are is a short list ([`rounding_slack`]), and every
//!   other printed number is held like the rest. This finds a robot that
//!   does something else on another system; it does not find a changed
//!   last bit.
//!
//! Which machine wrote the files is recorded in `tests/golden/machine.txt`
//! as the fingerprint of its floating-point library ([`math_fingerprint`]:
//! the results of those functions over a few thousand fixed inputs). A
//! machine whose fingerprint is the recorded one holds the files exactly;
//! nothing has to be set for that, here or in CI.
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
//! `tests/golden/machine.txt` and bless every test of this crate in one
//! run (`cargo test -p virtual-controller`); then read the difference: it
//! may touch last digits, fingerprints and `machine.txt`, nothing else.
//!
//! # One source, two test crates
//!
//! The unit tests of `src/exec.rs` include this file with `#[path]`, the
//! integration tests reach it through `tests/common/mod.rs`. Both name the
//! report type as `super::RunReport`.
//!
//! A unit test's file holds one report per run the test makes
//! ([`check_unit_run`]). That each test still makes every run its file
//! holds is checked apart from the tests, by running them once more and
//! counting ([`assert_every_golden_run_is_made`]).

#![allow(dead_code, reason = "each test crate uses its own part of this file")]
#![allow(clippy::panic)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::hint::black_box;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::RunReport;

/// `tests/golden` of this crate.
pub fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
}

/// Whether this run rewrites golden files instead of comparing with them.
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
struct Fingerprint(u64);

impl Fingerprint {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn number(&mut self, v: f64) {
        self.bytes(&v.to_bits().to_le_bytes());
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
        fp.0
    })
}

/// The file that says which machine wrote the golden files.
fn machine_file() -> PathBuf {
    golden_dir().join("machine.txt")
}

/// The recorded fingerprint of the machine that wrote the golden files;
/// `None` without the record.
fn recorded_math() -> Option<u64> {
    let text = fs::read_to_string(machine_file()).ok()?;
    text.lines()
        .find_map(|line| line.strip_prefix("math: "))
        .and_then(|hex| u64::from_str_radix(hex.trim(), 16).ok())
}

/// Record this machine as the one that wrote the golden files.
fn record_math(here: u64) {
    let text = format!(
        "# The golden files of this folder were written by a debug build on a\n\
         # machine whose floating-point library has this fingerprint. Only such\n\
         # a machine holds them character for character; every other machine\n\
         # compares numbers within a tolerance. tests/common/golden.rs says how\n\
         # the fingerprint is made and how the files are moved to another\n\
         # machine.\n\
         math: {here:016x}\n"
    );
    write_golden(&machine_file(), &text);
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
            recorded_math(),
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
             library has changed: tests/common/golden.rs says how to move the files.",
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
             tests/common/golden.rs says how."
        )),
        None => Ok(true),
    }
}

/// Before the first file of a blessing run is written: [`may_bless`], and
/// the record of the first machine to write any.
fn ready_to_bless() {
    static READY: OnceLock<()> = OnceLock::new();
    READY.get_or_init(|| {
        let here = math_fingerprint();
        match may_bless(pinned_build(), recorded_math(), here) {
            Ok(true) => record_math(here),
            Ok(false) => {}
            Err(why) => panic!("{why}"),
        }
    });
}

// ---- A report as text ------------------------------------------------------

/// A run report as golden text. Floats are printed with `{:?}`, which
/// reads back as the same number.
pub fn report_text(report: &RunReport) -> String {
    let mut out = String::new();
    match &report.error {
        Some(e) => {
            let _ = writeln!(
                out,
                "error: {} (at {}..{})",
                one_line(&e.message),
                e.span.start,
                e.span.end
            );
        }
        None => out.push_str("error: none\n"),
    }
    let _ = writeln!(out, "cycle_time_s: {:?}", report.cycle_time_s);
    let _ = writeln!(out, "final_joints: {:?}", report.final_joints);
    let _ = writeln!(out, "instructions: {}", report.instructions);

    let mut fp = Fingerprint::new();
    for s in &report.trajectory {
        fp.number(s.t);
        for j in s.joints {
            fp.number(j);
        }
    }
    let _ = writeln!(
        out,
        "trajectory: {} samples, fingerprint {:016x}",
        report.trajectory.len(),
        fp.0
    );
    trace_summary(&mut out, report.trajectory.iter().map(|s| s.joints));
    let mut fp = Fingerprint::new();
    for s in &report.tcp_trace {
        fp.number(s.t);
        for v in s.pos.to_array() {
            fp.number(v);
        }
    }
    let _ = writeln!(
        out,
        "tcp_trace: {} samples, fingerprint {:016x}",
        report.tcp_trace.len(),
        fp.0
    );
    trace_summary(&mut out, report.tcp_trace.iter().map(|s| s.pos.to_array()));

    let _ = writeln!(out, "marks: {}", report.marks.len());
    for m in &report.marks {
        let _ = writeln!(
            out,
            "  {:?} to {:?} (at {}..{})",
            m.t_start, m.t_end, m.span.start, m.span.end
        );
    }
    let _ = writeln!(out, "closest: {}", report.closest.len());
    for c in &report.closest {
        let _ = writeln!(
            out,
            "  {} {} (at {}..{}): wrist {:?}, shoulder {:?}, elbow {:?}",
            c.label,
            one_line(&c.target),
            c.span.start,
            c.span.end,
            c.wrist,
            c.shoulder,
            c.elbow
        );
    }
    let _ = writeln!(out, "io_trace: {}", report.io_trace.len());
    for e in &report.io_trace {
        let _ = writeln!(
            out,
            "  {:?} {} = {:?} ({})",
            e.t,
            one_line(&e.name),
            e.value,
            if e.simulated { "simulated" } else { "program" }
        );
    }
    let _ = writeln!(out, "log: {}", report.log.len());
    for line in &report.log {
        let _ = writeln!(out, "  {}", one_line(line));
    }
    out
}

/// The summary of a sampled trace, three lines under its fingerprint: per
/// axis (or coordinate) the lowest and the highest value over the samples
/// and how far it went (the sum of its steps from sample to sample).
/// These hardly move when a run takes a last bit longer or has one sample
/// more, which is why another machine can be held to them. A trace
/// without samples has no summary.
fn trace_summary<const N: usize>(out: &mut String, samples: impl Iterator<Item = [f64; N]>) {
    let mut lowest = [f64::INFINITY; N];
    let mut highest = [f64::NEG_INFINITY; N];
    let mut travel = [0.0; N];
    let mut before: Option<[f64; N]> = None;
    for sample in samples {
        for i in 0..N {
            lowest[i] = lowest[i].min(sample[i]);
            highest[i] = highest[i].max(sample[i]);
            if let Some(before) = before {
                travel[i] += (sample[i] - before[i]).abs();
            }
        }
        before = Some(sample);
    }
    if before.is_none() {
        return;
    }
    let _ = writeln!(out, "  lowest: {lowest:?}");
    let _ = writeln!(out, "  highest: {highest:?}");
    let _ = writeln!(out, "  travel: {travel:?}");
}

/// Text that may hold line breaks (a string a program printed), on one
/// line.
fn one_line(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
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

/// Fail unless two reports are the same in every field, bit for bit.
/// `what` says which two runs are compared. Both come from this test run,
/// so this holds on every machine.
pub fn assert_same_report(got: &RunReport, want: &RunReport, what: &str) {
    // The text holds every field; the two sampled traces are in it as
    // fingerprints, so they are compared sample by sample as well.
    if let Some(difference) = golden_difference(&report_text(want), &report_text(got)) {
        panic!("{what}: the reports differ: {difference}");
    }
    assert!(
        got.trajectory == want.trajectory,
        "{what}: the trajectories differ"
    );
    assert!(
        got.tcp_trace == want.tcp_trace,
        "{what}: the TCP traces differ"
    );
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
/// (`trajectory: 658 samples, fingerprint 99e359fd15213b13`).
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
/// "+0.50 s" and 0.4949999999 s is "+0.49 s". The engine's rounded
/// formats are few, and each is known by what stands around it:
///
/// - `+0.50 s`, two places with a plus sign: how long a move was held
///   back;
/// - `12.3°`, one place: an angle of a singularity note;
/// - `(1500.0, -200.0, 1300.0) mm`, one place each: a position;
/// - `wrist centre 30 mm from axis 1`, no place: a distance in whole
///   millimetres.
///
/// A time with three places (`1.852 s`) needs nothing: one of its last
/// place is less than [`CLOSE_ABS`]. Every other number of a printed line
/// (a value a program printed, a wait's length, a signal's value) is
/// printed in full by `fmt_num` or to six significant digits, and gets no
/// slack: `TPWrite: 0.5` is not `TPWrite: 0.6` on any machine.
///
/// `tests/golden_rules.rs` reads the engine's source and fails when it
/// prints a number in a fixed-place format that is not one of these.
fn rounding_slack(line: &[Token<'_>], k: usize) -> f64 {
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
    let mut widest: Option<Deviation> = None;
    for (k, pair) in want_tokens.iter().zip(&got_tokens).enumerate() {
        match pair {
            (Token::Text(w), Token::Text(g)) if w == g => {}
            (Token::Whole(w), Token::Whole(g)) if w == g => {}
            (Token::Whole(w), Token::Whole(g)) => {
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
const DEVIATIONS_FILE: &str = "OPENSTATION_GOLDEN_DEVIATIONS";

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
/// with.
fn held_difference(name: &str, want: &str, got: &str) -> Option<String> {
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

fn write_golden(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)
            .unwrap_or_else(|e| panic!("{}: cannot create the folder: {e}", dir.display()));
    }
    fs::write(path, text.replace("\r\n", "\n"))
        .unwrap_or_else(|e| panic!("{}: cannot write the golden file: {e}", path.display()));
}

fn read_golden(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| {
        panic!(
            "{}: cannot read the golden file: {e}\n(rerun with OPENSTATION_BLESS=1 to create it)",
            path.display()
        )
    })
}

/// Runs of unit tests that have no golden text, as (test, run); run 0
/// stands for every run of the test. The tests themselves run and assert
/// as always. An entry is for a run whose numbers another package is
/// changing on purpose at the same time; it names that package, and it
/// goes, with the test's file blessed, once that change has landed.
///
/// None at present. Two runs with a zoned point where the path of linear
/// moves turns by more than 150 degrees stood here while the planner's
/// treatment of such a corner was changed (plan package M3-c10); they are
/// pinned since 2026-12-24.
const NOT_PINNED: &[(&str, usize)] = &[];

fn not_pinned(test: &str, run: usize) -> bool {
    NOT_PINNED
        .iter()
        .any(|(t, r)| *t == test && (*r == 0 || *r == run))
}

/// The header of the `n`th report of a unit test's golden file.
fn run_header(n: usize) -> String {
    format!("== run {n} ==")
}

/// The reports one unit test has produced so far, and its golden file.
struct UnitRuns {
    test: String,
    path: PathBuf,
    /// The golden file's reports by run number (empty when blessing).
    want: BTreeMap<usize, String>,
    /// The text of the reports produced so far (blessing only).
    produced: String,
    count: usize,
}

thread_local! {
    static UNIT_RUNS: RefCell<Option<UnitRuns>> = const { RefCell::new(None) };
}

/// The name of the test this thread runs: the test harness names each
/// test's thread after the test (`exec::tests::a_test`). `None` on a
/// thread a test spawned itself, and on the main thread.
pub fn current_test() -> Option<String> {
    let thread = std::thread::current();
    let name = thread.name()?;
    let (_, test) = name.rsplit_once("::")?;
    Some(test.to_owned())
}

/// Pin one report of a unit test: the `n`th report the running test
/// produces is compared with the `n`th of `tests/golden/exec/<test>.txt`
/// (or written there when blessing). Reports produced on a thread that is
/// not a test's own are not pinned: they have no name to file them under.
///
/// A report the file does not have fails the test. A report of the file
/// that the test does not make (any more) cannot fail it here, where
/// nothing knows that the test is over: that is
/// [`assert_every_golden_run_is_made`]'s to find.
pub fn check_unit_run(report: &RunReport) {
    let Some(test) = current_test() else {
        return;
    };
    UNIT_RUNS.with_borrow_mut(|slot| {
        let runs = slot.get_or_insert_with(|| UnitRuns {
            path: golden_dir().join("exec").join(format!("{test}.txt")),
            test,
            want: BTreeMap::new(),
            produced: String::new(),
            count: 0,
        });
        runs.count += 1;
        let n = runs.count;
        note_run_made(&runs.test, n);
        if not_pinned(&runs.test, n) {
            return;
        }
        let text = report_text(report);
        if blessing() {
            ready_to_bless();
            let _ = writeln!(runs.produced, "{}", run_header(n));
            runs.produced.push_str(&text);
            write_golden(&runs.path, &runs.produced);
            return;
        }
        if runs.want.is_empty() {
            runs.want = split_runs(&read_golden(&runs.path));
        }
        let Some(want) = runs.want.get(&n) else {
            panic!(
                "{}: the test produced report {n}, which the golden file does not have\n(rerun \
                 with OPENSTATION_BLESS=1 after a deliberate change)",
                runs.path.display()
            );
        };
        let name = format!("exec/{}#{n}", runs.test);
        if let Some(difference) = held_difference(&name, want, &text) {
            panic!("{}, run {n}: {difference}", runs.path.display());
        }
    });
}

/// The reports of a unit test's golden file by run number, without their
/// headers.
fn split_runs(text: &str) -> BTreeMap<usize, String> {
    let mut runs = BTreeMap::new();
    let mut current = None;
    for line in text.lines() {
        let header = line
            .strip_prefix("== run ")
            .and_then(|rest| rest.strip_suffix(" =="))
            .and_then(|n| n.parse::<usize>().ok());
        if let Some(n) = header {
            current = Some(n);
            runs.insert(n, String::new());
        } else if let Some(run) = current.and_then(|n| runs.get_mut(&n)) {
            run.push_str(line);
            run.push('\n');
        }
    }
    runs
}

/// The environment variable of a counting run
/// ([`assert_every_golden_run_is_made`]): the file the run numbers go to.
const RUNS_MADE_FILE: &str = "OPENSTATION_GOLDEN_RUNS_MADE";

/// In a counting run: note that `test` has made its `n`th run, as one
/// line appended to the counting file.
fn note_run_made(test: &str, n: usize) {
    let Some(path) = std::env::var_os(RUNS_MADE_FILE) else {
        return;
    };
    let line = format!("{test} {n}\n");
    let noted = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(line.as_bytes()));
    if let Err(e) = noted {
        panic!("{}: cannot note a run: {e}", Path::new(&path).display());
    }
}

/// Fail unless every unit test makes every run its golden file holds.
///
/// [`check_unit_run`] compares the runs a test makes. A test that stopped
/// making one of its later runs would still pass, and that run of its
/// file would pin nothing. Whether a test has made all its runs is known
/// only when the test is over, and the test harness has no place for a
/// check then. So this runs the unit tests once more in a process of
/// their own (this test program again: the tests whose names contain
/// `filter`, without `this_test`, the test that calls this), has every
/// run noted in a file, and compares the notes with the golden files when
/// that process has ended.
///
/// A test that fails in the counting run is left out here: it fails on
/// its own. A golden file whose test did not run at all is reported, and
/// so is one whose test is left out with `#[ignore]`: its file would pin
/// nothing. Nothing is checked while blessing.
pub fn assert_every_golden_run_is_made(filter: &str, this_test: &str) {
    if std::env::var_os(RUNS_MADE_FILE).is_some() || blessing() {
        return;
    }
    let notes = std::env::temp_dir().join(format!(
        "openstation-golden-runs-{}.txt",
        std::process::id()
    ));
    // A file an earlier process with this number left behind.
    let _ = fs::remove_file(&notes);
    let program = std::env::current_exe()
        .unwrap_or_else(|e| panic!("this test program does not know its own file: {e}"));
    let output = std::process::Command::new(&program)
        .arg(filter)
        .args(["--skip", this_test])
        .env(RUNS_MADE_FILE, &notes)
        // The first run of the tests has noted the deviations already.
        .env_remove(DEVIATIONS_FILE)
        .output()
        .unwrap_or_else(|e| panic!("{}: cannot run the tests once more: {e}", program.display()));
    // No file: no test made a run.
    let made = runs_made(&fs::read_to_string(&notes).unwrap_or_default());
    let _ = fs::remove_file(&notes);
    let outcomes = test_outcomes(&String::from_utf8_lossy(&output.stdout));
    let problems = missing_runs(&golden_runs_of_unit_tests(), &made, &outcomes);
    assert!(
        problems.is_empty(),
        "runs of golden files that no test makes ({} tests in the counting run, which ended with \
         {}):\n  {}\n(a run a test no longer makes: take it out of the file by blessing that \
         test, and say why in the change)",
        outcomes.len(),
        output.status,
        problems.join("\n  ")
    );
}

/// The last run number in each golden file of the unit tests, by test.
fn golden_runs_of_unit_tests() -> BTreeMap<String, usize> {
    let dir = golden_dir().join("exec");
    let entries = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: cannot list the golden files: {e}", dir.display()));
    let mut wanted = BTreeMap::new();
    for entry in entries {
        let path = entry
            .unwrap_or_else(|e| panic!("{}: cannot list the golden files: {e}", dir.display()))
            .path();
        if path.extension().is_none_or(|ext| ext != "txt") {
            continue;
        }
        let Some(test) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let last = split_runs(&read_golden(&path))
            .keys()
            .next_back()
            .copied()
            .unwrap_or(0);
        wanted.insert(test.to_owned(), last);
    }
    wanted
}

/// The highest run number each test noted in a counting file (lines of
/// `<test> <n>`).
pub fn runs_made(notes: &str) -> BTreeMap<String, usize> {
    let mut made = BTreeMap::new();
    for line in notes.lines() {
        let Some((test, n)) = line.rsplit_once(' ') else {
            continue;
        };
        let Ok(n) = n.parse::<usize>() else {
            continue;
        };
        let highest = made.entry(test.to_owned()).or_insert(0);
        *highest = n.max(*highest);
    }
    made
}

/// The outcome of each test that ran in the output of a test program, by
/// the test's own name (the last part of its path): `true` for a test
/// that passed. The harness prints one line a test, `test <path> ... ok`.
/// A test the harness left out (`... ignored`) did not run and is not in
/// the result, so that its golden file is reported as one no test made.
pub fn test_outcomes(output: &str) -> BTreeMap<String, bool> {
    let mut outcomes = BTreeMap::new();
    for line in output.lines() {
        let Some((test, outcome)) = line
            .strip_prefix("test ")
            .and_then(|rest| rest.rsplit_once(" ... "))
        else {
            continue;
        };
        let outcome = outcome.trim();
        // `ignored` or `ignored, <reason>`.
        if outcome == "ignored" || outcome.starts_with("ignored,") {
            continue;
        }
        // `<path>` or `<path> - should panic`.
        let path = test.split(' ').next().unwrap_or(test);
        let name = path.rsplit_once("::").map_or(path, |(_, name)| name);
        outcomes.insert(name.to_owned(), outcome == "ok");
    }
    outcomes
}

/// The golden files whose runs were not all made, one line each. `wanted`
/// is the last run number of each test's file, `made` the highest run
/// number each test made, `outcomes` whether each test passed.
pub fn missing_runs(
    wanted: &BTreeMap<String, usize>,
    made: &BTreeMap<String, usize>,
    outcomes: &BTreeMap<String, bool>,
) -> Vec<String> {
    let mut problems = Vec::new();
    for (test, last) in wanted {
        match outcomes.get(test) {
            // A failing test says so itself, and may have stopped early.
            Some(false) => {}
            None => problems.push(format!(
                "{test}.txt: no test of that name ran (a test left out with #[ignore], or a \
                 golden file without its test?)"
            )),
            Some(true) => {
                let n = made.get(test).copied().unwrap_or(0);
                if n < *last {
                    problems.push(format!(
                        "{test}.txt: the test made {n} of the file's {last} run(s); nothing was \
                         compared with the rest"
                    ));
                }
            }
        }
    }
    problems
}
