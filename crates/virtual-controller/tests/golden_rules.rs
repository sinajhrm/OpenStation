//! The rules by which a run is held against its golden file
//! (`fuzzkit::golden`, in `crates/fuzzkit/src/golden.rs`, which this
//! crate's tests reach as `common::golden`): character for character on
//! the machine that wrote the files, within a tolerance on every other
//! machine.
//!
//! Run: `cargo test -p virtual-controller --test golden_rules`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use common::golden::{
    CLOSE_ABS, CLOSE_REL, Hold, close_difference, closeness, decide_hold, deviation_line,
    difference_under, golden_difference, math_fingerprint, may_bless, missing_runs, report_text,
    test_outcomes,
};
use glam::DVec3;
use virtual_controller::exec::{RunReport, TcpSample, TrajSample};

/// A golden text and another machine's output that differ in `want` and
/// `got` only, as a whole report would hold them.
fn around(line: &str) -> String {
    format!("error: none\n{line}\ninstructions: 2\n")
}

#[track_caller]
fn agrees(want: &str, got: &str) {
    if let Some(difference) = close_difference(&around(want), &around(got)) {
        panic!("`{want}` and `{got}` should agree on another machine: {difference}");
    }
}

#[track_caller]
fn differs(want: &str, got: &str) -> String {
    close_difference(&around(want), &around(got))
        .unwrap_or_else(|| panic!("`{want}` and `{got}` should differ on another machine"))
}

#[test]
fn numbers_that_another_machine_rounds_differently_agree() {
    // Differences CI has shown between Windows and Linux: a last bit, a
    // few bits near a singularity, the seventh digit of a cycle time, and
    // a zero that is 3.6e-15 elsewhere.
    agrees(
        "cycle_time_s: 1.1006384771867426",
        "cycle_time_s: 1.1006384771867428",
    );
    agrees(
        "cycle_time_s: 2.622363537803407",
        "cycle_time_s: 2.6223635378033983",
    );
    agrees(
        "cycle_time_s: 3.105425265145147",
        "cycle_time_s: 3.105424999470314",
    );
    agrees(
        "final_joints: [0.0, -0.07950826512438924, 0.1278235558660672, 0.0, -0.04831529074167901, \
         0.5235987755982991]",
        "final_joints: [0.0, -0.07950826512438924, 0.1278235558660672, -3.552713678800501e-15, \
         -0.04831529074167671, 0.5235987755983018]",
    );
    // A number may be written with an exponent on one side only.
    agrees("  1e-7 to 0.5 (at 0..4)", "  0.0 to 0.5 (at 0..4)");
    // The same text needs no tolerance.
    assert_eq!(close_difference("a 1.5\n", "a 1.5\n"), None);
}

#[test]
fn a_number_beyond_the_tolerance_differs() {
    // 2 ms and 0.1 % of 3.1 s are 5.1 ms.
    agrees("cycle_time_s: 3.1", "cycle_time_s: 3.105");
    let message = differs("cycle_time_s: 3.1", "cycle_time_s: 3.106");
    assert!(message.contains("line 2"), "{message}");
    assert!(message.contains("3.1 and 3.106 differ by"), "{message}");
    assert!(message.contains("want: cycle_time_s: 3.1"), "{message}");
    assert!(message.contains("got:  cycle_time_s: 3.106"), "{message}");
    // The limit is the sum of the two parts, on a small and on a large
    // number.
    let limit = |size: f64| CLOSE_ABS + CLOSE_REL * size;
    assert!(limit(0.0) < 0.0021 && limit(1000.0) > 1.0);
    agrees("  travel: [0.0, 1000.0]", "  travel: [0.0019, 1000.9]");
    differs("  travel: [0.0, 1000.0]", "  travel: [0.0021, 1000.0]");
    differs("  travel: [0.0, 1000.0]", "  travel: [0.0, 1001.1]");
    // A sign is part of its number.
    differs("final_joints: [0.5]", "final_joints: [-0.5]");
    agrees("final_joints: [-0.0]", "final_joints: [0.0]");
    // Not a number at all.
    differs("cycle_time_s: 3.1", "cycle_time_s: NaN");
    differs("cycle_time_s: 3.1", "cycle_time_s: inf");
}

#[test]
fn whole_numbers_and_text_must_agree() {
    let message = differs("marks: 2", "marks: 3");
    assert!(
        message.contains("whole numbers and must agree"),
        "{message}"
    );
    differs("  0.5 to 1.5 (at 10..24)", "  0.5 to 1.5 (at 10..25)");
    differs(
        "  MoveL p10 (at 0..0): wrist (0.5, 2.2)",
        "  MoveL p11 (at 0..0): wrist (0.5, 2.2)",
    );
    differs("  1.5 do1 = 1.0 (program)", "  1.5 do1 = 1.0 (simulated)");
    // A number printed without decimals is a whole number.
    differs(
        "  note: wrist centre 30 mm from axis 1",
        "  note: wrist centre 31 mm from axis 1",
    );
    // Digits that belong to a name are text: the tolerance is not for
    // them.
    differs("  MoveL p1.5 done", "  MoveL p1.6 done");
    // More or fewer numbers on a line.
    differs("final_joints: [0.5, 0.5]", "final_joints: [0.5]");
}

#[test]
fn a_trace_agrees_by_its_length_and_its_summary_not_its_fingerprint() {
    agrees(
        "trajectory: 658 samples, fingerprint 99e359fd15213b13",
        "trajectory: 658 samples, fingerprint ef0bf4306aebf95d",
    );
    // A run that is a last bit longer can have one sample more.
    agrees(
        "tcp_trace: 196 samples, fingerprint 7e3fb90963ab34c0",
        "tcp_trace: 197 samples, fingerprint b4a008bd0226c9d3",
    );
    agrees(
        "tcp_trace: 196 samples, fingerprint 7e3fb90963ab34c0",
        "tcp_trace: 195 samples, fingerprint b4a008bd0226c9d3",
    );
    let message = differs(
        "tcp_trace: 196 samples, fingerprint 7e3fb90963ab34c0",
        "tcp_trace: 198 samples, fingerprint 7e3fb90963ab34c0",
    );
    assert!(message.contains("196 samples and 198"), "{message}");
    differs(
        "trajectory: 196 samples, fingerprint 7e3fb90963ab34c0",
        "tcp_trace: 196 samples, fingerprint 7e3fb90963ab34c0",
    );
    // One sample apart is the limit, and the two lengths are what is
    // noted for it.
    let (label, one_apart) = closeness(
        "tcp_trace: 196 samples, fingerprint 7e3fb90963ab34c0\n",
        "tcp_trace: 197 samples, fingerprint b4a008bd0226c9d3\n",
    )
    .widest
    .expect("the lengths differ");
    assert_eq!(label, "tcp_trace: 196 samples, ");
    assert_eq!(
        (
            one_apart.used.to_bits(),
            one_apart.want.to_bits(),
            one_apart.got.to_bits()
        ),
        (1.0_f64.to_bits(), 196.0_f64.to_bits(), 197.0_f64.to_bits())
    );
    // The summary under it is held like every other number.
    differs(
        "  highest: [1580.0, 60.0, 2908.644109753149]",
        "  highest: [1580.0, 66.0, 2908.644109753149]",
    );
    // The exact hold sees the fingerprint.
    assert!(
        golden_difference(
            "trajectory: 658 samples, fingerprint 99e359fd15213b13\n",
            "trajectory: 658 samples, fingerprint ef0bf4306aebf95d\n"
        )
        .is_some()
    );
}

/// A golden log of one line against another machine's.
fn log_lines_differ(want: &str, got: &str) -> Option<String> {
    let log = |line: &str| format!("error: none\nmarks: 0\nlog: 1\n  {line}\n");
    close_difference(&log(want), &log(got))
}

#[test]
fn a_number_the_engine_rounded_may_differ_by_one_of_its_last_place() {
    // 0.495 s is "+0.49 s" on one machine and "+0.50 s" on the next.
    assert_eq!(
        log_lines_differ(
            "MoveL pX: 0.770 s (t=2.622 s), held back by joint speed +0.49 s",
            "MoveL pX: 0.770 s (t=2.622 s), held back by joint speed +0.50 s"
        ),
        None
    );
    // An angle of a singularity note, one place.
    assert_eq!(
        log_lines_differ(
            "note: MoveL pX: near the wrist singularity (axis 5 at -0.3°)",
            "note: MoveL pX: near the wrist singularity (axis 5 at -0.4°)"
        ),
        None
    );
    assert_eq!(
        log_lines_differ(
            "note: MoveL pX: near the elbow singularity (arm nearly stretched, 0.4° from straight)",
            "note: MoveL pX: near the elbow singularity (arm nearly stretched, 0.5° from straight)"
        ),
        None
    );
    // A position, one place each.
    assert_eq!(
        log_lines_differ(
            "MoveL p1: target (0.4, -0.1, 0.5) mm is out of reach",
            "MoveL p1: target (0.5, 0.0, 0.4) mm is out of reach"
        ),
        None
    );
    // A distance in whole millimetres.
    assert_eq!(
        log_lines_differ(
            "note: MoveL pX: near the shoulder singularity (wrist centre 30 mm from axis 1) at \
             t=2.236 s",
            "note: MoveL pX: near the shoulder singularity (wrist centre 31 mm from axis 1) at \
             t=2.237 s"
        ),
        None
    );
    // A time with three places needs no more than every number gets.
    assert_eq!(
        log_lines_differ("MoveL pX: 0.770 s", "MoveL pX: 0.771 s"),
        None
    );

    // Two of the last place is more than rounding.
    let message = log_lines_differ(
        "note: MoveL pX: near the wrist singularity (axis 5 at -0.3°)",
        "note: MoveL pX: near the wrist singularity (axis 5 at -0.6°)",
    )
    .expect("0.3° more is not rounding");
    assert!(message.contains("line 4"), "{message}");
    for (want, got) in [
        (
            "held back by joint speed +0.49 s",
            "held back by joint speed +0.52 s",
        ),
        (
            "target (0.4, -0.1, 0.5) mm is out of reach",
            "target (0.7, -0.1, 0.5) mm is out of reach",
        ),
        (
            "(wrist centre 30 mm from axis 1)",
            "(wrist centre 32 mm from axis 1)",
        ),
        ("MoveL pX: 0.770 s", "MoveL pX: 0.775 s"),
    ] {
        assert!(log_lines_differ(want, got).is_some(), "{want} / {got}");
    }
    // The error line is text the run printed, as the log is.
    assert_eq!(
        close_difference(
            "error: MoveL p1: the wrist centre is 0.4° past its limit (at 0..4)\n",
            "error: MoveL p1: the wrist centre is 0.5° past its limit (at 0..4)\n"
        ),
        None
    );
    // Outside the text the run printed a number is written in full, and
    // its last place means nothing: 0.49 and 0.50 differ by more than 2 ms
    // and 0.1 %, also with a plus sign and a unit behind them.
    assert!(
        close_difference(
            "error: none\n  +0.49 s to 1.5 (at 0..4)\n",
            "error: none\n  +0.50 s to 1.5 (at 0..4)\n"
        )
        .is_some()
    );
}

#[test]
fn a_number_printed_in_full_is_held_in_the_log_as_everywhere() {
    // What a program printed, the length of a wait and a signal's value
    // are written in full (`fmt_num`), not rounded: no machine turns 0.5
    // into 0.6, and the close hold must not either.
    for (want, got) in [
        ("TPWrite: x=0.5", "TPWrite: x=0.6"),
        ("TPWrite: 0.25", "TPWrite: 0.26"),
        ("TPWrite: 2.5", "TPWrite: 2.6"),
        ("TPWrite: 0.05", "TPWrite: 0.06"),
        ("WaitTime 0.5 s (t=0.500 s)", "WaitTime 0.6 s (t=0.500 s)"),
        // Two places and a unit, but no plus sign: not the held-back time.
        ("WaitTime 0.25 s (t=0.250 s)", "WaitTime 0.26 s (t=0.250 s)"),
        ("Set ao1 := 0.5 (t=0.000 s)", "Set ao1 := 0.6 (t=0.000 s)"),
        // Whole numbers that are not the one rounded distance.
        ("zone 30 mm", "zone 31 mm"),
        (
            "wrist centre 30 mm past the stop",
            "wrist centre 31 mm past the stop",
        ),
        // One place, but neither an angle nor a position.
        ("gain 0.4 (set)", "gain 0.5 (set)"),
        ("(0.4, -0.1) gain", "(0.5, -0.1) gain"),
    ] {
        assert!(
            log_lines_differ(want, got).is_some(),
            "`{want}` and `{got}` must differ"
        );
    }
    let message = close_difference(
        "error: \\V must be a TCP speed above 0 mm/s, got 0.5 (at 0..4)\n",
        "error: \\V must be a TCP speed above 0 mm/s, got 0.6 (at 0..4)\n",
    )
    .expect("another speed");
    assert!(message.contains("0.5 and 0.6 differ by"), "{message}");
    // Within the tolerance they agree, as everywhere.
    assert_eq!(log_lines_differ("TPWrite: 0.25", "TPWrite: 0.2501"), None);
}

#[test]
fn a_tpwrite_number_at_a_rounding_edge_agrees() {
    // TPWrite's `\Num` value is printed to six significant digits, whole
    // from 100 000 on and within 0.000005 of a whole number: values a last
    // bit apart print as these pairs on two machines.
    for (want, got) in [
        // 123456.49999999999 and 123456.5.
        ("TPWrite: x=123456", "TPWrite: x=123457"),
        ("TPWrite: 123456", "TPWrite: 123457"),
        ("TPWrite: x=-123457", "TPWrite: x=-123456"),
        // 2.0000049999999 and 2.0000050000001.
        ("TPWrite: x=2", "TPWrite: x=2.00001"),
        // 99999.9499999 and 99999.9500001.
        ("TPWrite: x=99999.9", "TPWrite: x=100000"),
        // 4.9e-6 and 5.1e-6.
        ("TPWrite: x=0", "TPWrite: x=0.0000051"),
        // A sixth digit with a point.
        ("TPWrite: x=1.23456", "TPWrite: x=1.23457"),
    ] {
        assert_eq!(
            log_lines_differ(want, got),
            None,
            "`{want}` and `{got}` should agree"
        );
        assert_eq!(log_lines_differ(got, want), None, "`{got}` and `{want}`");
    }
    // Two units of the last digit, or a tenth, is a real difference.
    for (want, got) in [
        ("TPWrite: x=123456", "TPWrite: x=123458"),
        ("TPWrite: 123456", "TPWrite: 123458"),
        ("TPWrite: x=0.5", "TPWrite: x=0.6"),
        ("TPWrite: x=2", "TPWrite: x=3"),
        ("TPWrite: x=1000", "TPWrite: x=1001"),
    ] {
        let message = log_lines_differ(want, got)
            .unwrap_or_else(|| panic!("`{want}` and `{got}` should differ"));
        assert!(message.contains("line 4"), "{message}");
    }
    // The message names the unit they were given: of the last digit from
    // 100 000 on, of the sixth significant digit below (`2` is 2.00000).
    let message = log_lines_differ("TPWrite: x=123456", "TPWrite: x=123458").unwrap_or_default();
    assert!(
        message.contains(
            "123456 and 123458 are TPWrite numbers 2 apart, more than one unit of their last \
             digit (1)"
        ),
        "{message}"
    );
    let message = log_lines_differ("TPWrite: x=2", "TPWrite: x=3").unwrap_or_default();
    assert!(
        message.contains(
            "2 and 3 are TPWrite numbers 1 apart, more than one unit of their sixth significant \
             digit (1e-5)"
        ),
        "{message}"
    );
    // Only the number that ends the line: a whole number before it is
    // held as before.
    assert!(log_lines_differ("TPWrite: 123456 and 1", "TPWrite: 123457 and 1").is_some());
    // A line that is not TPWrite's gets nothing of this.
    assert!(log_lines_differ("count 123456", "count 123457").is_some());
}

#[test]
fn a_whole_number_against_one_with_a_point_is_a_number_in_a_printed_line() {
    // `fmt_num` prints 3.0 as `3` and 3.0 + 2 ulp in full: the same value
    // on two machines.
    for (want, got) in [
        (
            "WaitTime 3 s (t=3.000 s)",
            "WaitTime 3.0000000000000004 s (t=3.000 s)",
        ),
        (
            "Set ao1 := 2 (t=0.000 s)",
            "Set ao1 := 1.9999999999999998 (t=0.000 s)",
        ),
    ] {
        assert_eq!(log_lines_differ(want, got), None, "`{want}` / `{got}`");
        assert_eq!(log_lines_differ(got, want), None, "`{got}` / `{want}`");
    }
    // The error line is printed text too.
    assert_eq!(
        close_difference(
            "error: \\V must be above 0 mm/s, got 3 (at 0..4)\n",
            "error: \\V must be above 0 mm/s, got 3.0000000000000004 (at 0..4)\n"
        ),
        None
    );
    // A real difference is still one.
    for (want, got) in [
        ("WaitTime 0.5 s (t=0.500 s)", "WaitTime 1 s (t=0.500 s)"),
        ("Set ao1 := 3 (t=0.000 s)", "Set ao1 := 3.5 (t=0.000 s)"),
        ("zone 30 mm", "zone 30.5 mm"),
    ] {
        let message = log_lines_differ(want, got)
            .unwrap_or_else(|| panic!("`{want}` and `{got}` should differ"));
        assert!(message.contains("differ by"), "{message}");
    }
    // In a line of numbers printed in full, the two are different text,
    // as before.
    for (want, got) in [
        ("instructions: 2", "instructions: 2.0000000000000004"),
        ("final_joints: [0.5, 2]", "final_joints: [0.5, 2.0]"),
        (
            "  3 to 9.0 (at 0..4)",
            "  3.0000000000000004 to 9.0 (at 0..4)",
        ),
    ] {
        let message = differs(want, got);
        assert!(message.contains("the text differs"), "{message}");
    }
}

/// The digits after the point of a format whose precision the scan cannot
/// read (`{:.2e}`, `{:.*}`, a placeholder split over two lines): never
/// one the close hold knows.
const UNREADABLE: u32 = u32::MAX;

/// A fixed-place format in the code of the engine.
#[derive(Debug)]
struct Format {
    /// File and line (`exec.rs:376`).
    at: String,
    /// The file's name.
    file: String,
    /// The source line, trimmed.
    line: String,
    /// Digits after the point, or [`UNREADABLE`].
    places: u32,
    /// The text of the line before the placeholder's opening brace.
    before: String,
    /// The text of the line after its closing brace.
    after: String,
}

impl Format {
    /// The format as a reader of a failure finds it.
    fn shown(&self) -> String {
        let before: String = self.before.chars().rev().take(16).collect();
        let before: String = before.chars().rev().collect();
        let after: String = self.after.chars().take(16).collect();
        if self.places == UNREADABLE {
            format!(
                "{}: `{before}{{..}}{after}`, a precision the scan cannot read",
                self.at
            )
        } else {
            format!("{}: `{before}{{:.{}}}{after}`", self.at, self.places)
        }
    }
}

/// What the scan of the engine's sources found: the fixed-place formats
/// of its code (not its tests), and the places where the scan would skip
/// code (each one a reason for the test to fail).
#[derive(Debug, Default)]
struct Scan {
    formats: Vec<Format>,
    problems: Vec<String>,
}

/// The scan of this crate's `src`.
fn engine_scan() -> Scan {
    scan_folder(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"))
}

/// The scan of the folder `src`: every `.rs` file in it. Any other entry
/// (a folder of modules among them) is a problem, since the scan does not
/// read it.
fn scan_folder(src: &Path) -> Scan {
    let mut scan = Scan::default();
    let mut entries: Vec<_> = std::fs::read_dir(src)
        .unwrap_or_else(|e| panic!("{}: {e}", src.display()))
        .map(|entry| entry.expect("an entry of src").path())
        .collect();
    entries.sort();
    for path in entries {
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        if !path.is_file() || path.extension().is_none_or(|ext| ext != "rs") {
            scan.problems.push(format!(
                "{name}: not a .rs file of src, and the scan reads only those (a module in a \
                 folder would go unchecked: teach the scan to read the folder)"
            ));
            continue;
        }
        let text =
            std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        scan_file(&name, &text, &mut scan);
    }
    scan
}

/// Whether an attribute names `test` as a word (`#[cfg(any(test, ..))]`,
/// not `#[cfg(feature = "testing")]`).
fn mentions_test(attribute: &str) -> bool {
    attribute
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| word == "test")
}

/// Scan the source `text` of the file `name` into `scan`.
fn scan_file(name: &str, text: &str, scan: &mut Scan) {
    // The tests of a file follow its code, and their module starts at an
    // attribute in the first column: the scan stops there. An indented one
    // marks a field or a block of the code that exists only under test:
    // the code goes on after it (stopping there once hid every format of
    // exec.rs below a test-only field).
    let mut stop = None;
    // After the stop: whether the next item is under `#[cfg(test)]`.
    let mut gated = false;
    for (n, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        // Any other spelling of a test-only attribute would end the scan
        // too late, or hide code from it too early.
        if trimmed.starts_with("#[cfg(") && mentions_test(trimmed) && trimmed != "#[cfg(test)]" {
            scan.problems.push(format!(
                "{name}:{}: `{trimmed}` is not `#[cfg(test)]` on a line of its own, the one form \
                 the scan knows test code by",
                n + 1
            ));
        }
        if let Some(stop) = stop {
            // Only test items follow the stop: each item in the first
            // column sits directly under `#[cfg(test)]` (other attributes
            // between them are fine).
            if line == "#[cfg(test)]" {
                gated = true;
            } else if !(trimmed.is_empty()
                || line.starts_with(char::is_whitespace)
                || line.starts_with("//")
                || line.starts_with("#[")
                || line.starts_with(['}', ')', ']'])
                || std::mem::take(&mut gated))
            {
                scan.problems.push(format!(
                    "{name}:{}: `{line}` is engine code after the scan's stop at line {stop}: put \
                     it before the tests, or directly under #[cfg(test)] when it is test code",
                    n + 1
                ));
            }
            continue;
        }
        if line == "#[cfg(test)]" {
            stop = Some(n + 1);
            gated = true;
            continue;
        }
        // A comment is not code (`//`, `///`, `//!`).
        if trimmed.starts_with("//") {
            continue;
        }
        scan_line(name, n + 1, line, scan);
    }
}

/// The fixed-place formats of one line of code.
fn scan_line(name: &str, n: usize, line: &str, scan: &mut Scan) {
    let mut found = |at: usize, places: u32, after: &str| {
        scan.formats.push(Format {
            at: format!("{name}:{n}"),
            file: name.to_owned(),
            line: line.trim().to_owned(),
            places,
            before: line[..at].to_owned(),
            after: after.to_owned(),
        });
    };
    let mut rest = line;
    let mut at = 0;
    while let Some(open) = rest.find('{') {
        let Some(len) = rest[open..].find('}') else {
            // A placeholder that goes on on the next line, split anywhere by
            // a string continuation (`"{\`, `"{x\`, `"{:\`, `"{x:.\`): its
            // precision cannot be read here. A continuation drops the next
            // line's leading whitespace, so its rest (`:.2}`) has no brace
            // of its own to be found by.
            let unclosed = &rest[open..];
            for (i, _) in unclosed.match_indices('{') {
                // A literal brace (`{{`) opens nothing: only the last brace
                // of a run of odd length opens a placeholder (`{{{x\`).
                let run = unclosed[..=i].len() - unclosed[..=i].trim_end_matches('{').len();
                if unclosed[i + 1..].starts_with('{') || run.is_multiple_of(2) {
                    continue;
                }
                let tail = &unclosed[i + 1..];
                let name_end = tail
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(tail.len());
                let past_name = &tail[name_end..];
                if past_name.starts_with(':') || past_name.trim_end() == "\\" {
                    found(at + open + i, UNREADABLE, tail);
                }
            }
            break;
        };
        let close = open + len;
        // The placeholder's own brace is the last one before its closing
        // brace: a code brace earlier on the line is not part of it.
        let own = rest[open..close].rfind('{').map_or(open, |i| open + i);
        let inside = &rest[own + 1..close];
        let spec = inside.rsplit_once(':').map_or("", |(_, spec)| spec);
        // A fill character, which may be a space (`{: >8.2}`), stands only
        // before an alignment: past it, whitespace in a spec means a struct
        // literal (`Point { x: a.b, y: 0.5 }`), not a format.
        let mut chars = spec.chars();
        let unfilled = match (chars.next(), chars.next()) {
            (Some(_), Some('<' | '^' | '>')) => chars.as_str(),
            _ => spec,
        };
        if let Some((flags, precision)) = unfilled.split_once('.')
            && !unfilled.contains(char::is_whitespace)
            && !precision.is_empty()
        {
            // A precision in digits after plain flags and a plain width;
            // anything else (`.2e`, `.2?`, `.*`, `.p$`, a width taken from
            // an argument) cannot be read.
            let places = if flags.chars().all(|c| "<^>+-#0123456789".contains(c)) {
                precision.parse::<u32>().unwrap_or(UNREADABLE)
            } else {
                UNREADABLE
            };
            found(at + own, places, &rest[close + 1..]);
        }
        at += close + 1;
        rest = &rest[close + 1..];
    }
}

/// The formats the close hold knows by the text of their source line, as
/// (file, trimmed line): each prints a whole value, or gets its unit on a
/// later line, so what stands around its placeholder says nothing.
const KNOWN_LINES: &[(&str, &str)] = &[
    // The magnitude of the wrist note: its `°` follows where the note is
    // put together, a few lines below.
    ("exec.rs", "let magnitude = format!(\"{deg:.1}\");"),
    // `fmt_num`: only a value whose fraction is 0.
    ("exec.rs", "format!(\"{n:.0}\")"),
    // `fmt_rapid_num`: a value rounded to a whole number already. The
    // number it prints is the TPWrite number the close hold gives one unit
    // of its last digit to (its other branch rounds by hand, in
    // `round_half_away`, with a precision no format shows).
    ("rapid_sys.rs", "format!(\"{:.0}\", n.round())"),
];

/// Whether what follows a one-place placeholder ends a position printed
/// as `(x, y, z) mm`, one place each.
fn ends_a_position(after: &str) -> bool {
    let mut rest = after;
    loop {
        if rest.starts_with(") mm") {
            return true;
        }
        let Some(next) = rest.strip_prefix(", {") else {
            return false;
        };
        let Some(close) = next.find('}') else {
            return false;
        };
        if next[..close].rsplit_once(':').map(|(_, spec)| spec) != Some(".1") {
            return false;
        }
        rest = &next[close + 1..];
    }
}

/// Whether the close hold of the golden files knows `format`: it gives a
/// rounded number one of its last printed place, and knows such a number
/// by what stands around it (`rounding_slack` in
/// crates/fuzzkit/src/golden.rs). These are the formats it gives that
/// slack to, and the time with three places that needs none.
fn known(format: &Format) -> bool {
    let (before, after) = (format.before.as_str(), format.after.as_str());
    KNOWN_LINES
        .iter()
        .any(|(file, line)| *file == format.file && *line == format.line)
        || match format.places {
            // `1.852 s`: a time; one of its last place is within the
            // tolerance.
            3 => after.starts_with(" s"),
            // `+0.50 s`: how long a move was held back.
            2 => before.ends_with('+') && after.starts_with(" s"),
            // `12.3°`, an angle of a singularity note, and `(x, y, z) mm`.
            1 => after.starts_with('°') || ends_a_position(after),
            // `wrist centre 30 mm from axis 1`.
            0 => before.ends_with("wrist centre ") && after.starts_with(" mm from axis 1"),
            _ => false,
        }
}

/// The formats of `scan` the close hold does not know, as a reader finds
/// them.
fn unknown_formats(scan: &Scan) -> Vec<String> {
    scan.formats
        .iter()
        .filter(|format| !known(format))
        .map(Format::shown)
        .collect()
}

/// The scan of one file's source, given as text.
fn scan_text(name: &str, text: &str) -> Scan {
    let mut scan = Scan::default();
    scan_file(name, text, &mut scan);
    scan
}

#[test]
fn the_engine_rounds_numbers_only_in_the_formats_the_close_hold_knows() {
    // The close hold gives one of the last printed place to a number the
    // engine rounded for a reader, and knows such a number by what stands
    // around it (`rounding_slack` in crates/fuzzkit/src/golden.rs). A new
    // rounded format in the engine would be held too strictly on another
    // machine, or not at all, without anyone deciding it: so every
    // fixed-place format of the engine's code is one of these.
    let scan = engine_scan();
    // The scan reads all of the engine's code: nothing after a file's
    // stop but tests, no folder it does not read.
    assert!(
        scan.problems.is_empty(),
        "the scan of the engine's number formats would skip code:\n  {}",
        scan.problems.join("\n  ")
    );
    let formats = &scan.formats;
    // The scan sees the formats it is about (were it blind, it would pass
    // with nothing checked).
    for places in [0, 1, 2, 3] {
        assert!(
            formats.iter().any(|format| format.places == places),
            "no format with {places} place(s) found in the engine: {formats:#?}"
        );
    }
    let unknown = unknown_formats(&scan);
    assert!(
        unknown.is_empty(),
        "the engine prints a number in a fixed-place format the close hold of the golden files \
         does not know:\n  {}\nteach `rounding_slack` in crates/fuzzkit/src/golden.rs what another \
         machine may round differently there, and add the format to this test",
        unknown.join("\n  ")
    );
}

#[test]
fn a_code_brace_before_a_placeholder_is_not_its_own() {
    // A one-line `if` that rustfmt leaves as it is: the placeholder's text
    // before it is `+`, not the code before the first brace.
    let scan = scan_text(
        "engine.rs",
        "fn f(a: bool, d: f64, s: String) -> String {\n    if a { format!(\"+{d:.2} s\") } else \
         { s }\n}\n",
    );
    assert_eq!(scan.formats.len(), 1, "{scan:#?}");
    assert_eq!(scan.formats[0].places, 2);
    assert!(scan.formats[0].before.ends_with("format!(\"+"), "{scan:#?}");
    assert_eq!(unknown_formats(&scan), Vec::<String>::new());
}

#[test]
fn a_precision_the_scan_cannot_read_is_reported_not_dropped() {
    let shapes = [
        "    let a = format!(\"g {:.2e} kg\", x);",
        "    let b = format!(\"h {:.2?} kg\", x);",
        "    let c = format!(\"i {x:.2?} kg\");",
        "    let d = format!(\"j {:.*} kg\", 2, x);",
        "    let e = format!(\"k {:.p$} kg\", x);",
        "    let f = format!(\"l {:.1$} kg\", x, 2);",
        "    let g = format!(\"m {:w$.2} kg\", x);",
        // A placeholder split over two lines by a string continuation,
        // wherever the split falls: the next line has no brace of its own.
        "    let h = format!(\"n {:\\",
        "    let i = format!(\"o {x:\\",
        "    let j = format!(\"t {\\\n        :.2} s\", d);",
        "    let k = format!(\"t {d\\\n        :.2} s\");",
        "    let l = format!(\"t {{{d\\\n        :.2} s\");",
    ];
    for shape in shapes {
        let scan = scan_text("engine.rs", &format!("fn f() {{\n{shape}\n}}\n"));
        let unknown = unknown_formats(&scan);
        assert_eq!(unknown.len(), 1, "`{shape}`: {scan:#?}");
        assert!(
            unknown[0].contains("a precision the scan cannot read"),
            "{unknown:?}"
        );
    }
    // A literal brace before a continuation opens nothing, nor does a
    // code brace that ends a line.
    let scan = scan_text(
        "engine.rs",
        "fn f() {\n    let m = format!(\"set {{\\\n        a }}\");\n    if a {\n}\n",
    );
    assert!(scan.formats.is_empty(), "{scan:#?}");
    // Plain forms are read as before: named, positional, a width, flags,
    // and a fill character before an alignment, a space among them.
    let scan = scan_text(
        "engine.rs",
        "    format!(\"{x:.3} s {0:.3} s {:>8.3} s {y:+.2} s {: >8.2} kg {:*^9.1} kg\")\n",
    );
    let places: Vec<u32> = scan.formats.iter().map(|f| f.places).collect();
    assert_eq!(places, [3, 3, 3, 2, 2, 1], "{scan:#?}");
    // A space as the fill hides no format from the check.
    let scan = scan_text(
        "engine.rs",
        "fn f(x: f64) -> String {\n    format!(\"load {: >8.2} kg\", x)\n}\n",
    );
    let unknown = unknown_formats(&scan);
    assert_eq!(unknown.len(), 1, "{scan:#?}");
    assert!(unknown[0].contains("{:.2} kg"), "{unknown:?}");
    // Braces of code, a struct literal and a closure hold no format.
    let scan = scan_text(
        "engine.rs",
        "    let p = Point { x: a.b, y: 0.5 };\n    let q = Foo {\n    v.iter().map(|x| { x.0 \
         });\n",
    );
    assert!(scan.formats.is_empty(), "{scan:#?}");
}

#[test]
fn a_comment_is_not_code() {
    let scan = scan_text(
        "engine.rs",
        "// held back +{:.2} s\n/// prints `{:.4}`\n    //! a module comment: {x:.4}\n    // \
         indented: {:.2e}\nfn f() {}\n",
    );
    assert!(scan.formats.is_empty(), "{scan:#?}");
    assert!(scan.problems.is_empty(), "{scan:#?}");
}

#[test]
fn only_the_formats_the_close_hold_gives_slack_to_are_known() {
    // Formats that once passed for known although the close hold gives
    // their number no slack: one place ending a string that is used
    // elsewhere, a whole number ending a string, a list of one-place
    // numbers that is not a position.
    let lines = [
        "    let s = format!(\"{v:.1}\");",
        "    let z = format!(\"zone {:.0}\", z);",
        "    let l = format!(\"{:.1}, {} parts\", g, n);",
        "    let m = format!(\"({:.1}, {:.1}) gain\", a, b);",
        "    let w = format!(\"{n:.0}\", n = 2.5);",
    ];
    for line in lines {
        let scan = scan_text("engine.rs", &format!("fn f() {{\n{line}\n}}\n"));
        assert!(!scan.formats.is_empty(), "`{line}`");
        assert!(
            !unknown_formats(&scan).is_empty(),
            "`{line}` should not be known: {scan:#?}"
        );
    }
    // The three known by their line are known in their own file only.
    for (file, line) in KNOWN_LINES {
        let text = format!("fn f() {{\n    {line}\n}}\n");
        assert_eq!(
            unknown_formats(&scan_text(file, &text)),
            Vec::<String>::new(),
            "{file}: {line}"
        );
        assert!(
            !unknown_formats(&scan_text("other.rs", &text)).is_empty(),
            "{line} in another file"
        );
    }
    // What the close hold does give slack to stays known.
    let scan = scan_text(
        "engine.rs",
        "    a(format!(\"axis 5 at {deg:.1}° x\"));\n    b(format!(\"at ({:.1}, {:.1}, {:.1}) \
         mm\", x, y, z));\n    c(format!(\"(wrist centre {d:.0} mm from axis 1)\"));\n    \
         d(format!(\", held back by joint speed +{delay:.2} s\"));\n    e(format!(\"{:.3} s\", \
         t));\n",
    );
    assert_eq!(scan.formats.len(), 7, "{scan:#?}");
    assert_eq!(unknown_formats(&scan), Vec::<String>::new());
}

#[test]
fn the_scan_fails_where_it_would_skip_engine_code() {
    // Code in the first column after the stop that is not under
    // `#[cfg(test)]`: a test-only `use` or helper stopped the scan once
    // and hid everything below it.
    let scan = scan_text(
        "engine.rs",
        "use a::b;\n#[cfg(test)]\nuse std::fmt::Write as _;\n\npub fn hidden(x: f64) -> String \
         {\n    format!(\"gain {x:.2} kg\")\n}\n#[cfg(test)]\nfn helper_only_in_tests() {}\n",
    );
    assert_eq!(scan.problems.len(), 1, "{scan:#?}");
    assert!(
        scan.problems[0].starts_with("engine.rs:5: `pub fn hidden"),
        "{scan:#?}"
    );
    // Any other spelling of a test-only attribute.
    for attribute in [
        "#[cfg(any(test, feature = \"x\"))]",
        "#[cfg(test)] mod tests {",
        "    #[cfg(not(test))]",
    ] {
        let scan = scan_text("engine.rs", &format!("fn f() {{}}\n{attribute}\n"));
        assert_eq!(scan.problems.len(), 1, "`{attribute}`: {scan:#?}");
        assert!(
            scan.problems[0].contains("is not `#[cfg(test)]`"),
            "{scan:#?}"
        );
    }
    // A word that only contains `test` is not one.
    assert!(
        scan_text("engine.rs", "#[cfg(feature = \"testing\")]\nfn f() {}\n")
            .problems
            .is_empty()
    );
    // The test module as the engine's files write it, with an attribute
    // between, and a test-only module after a `#[path]`: nothing to report.
    let scan = scan_text(
        "engine.rs",
        "fn f() {}\n\n#[cfg(test)]\n#[path = \"../tests/common/x.rs\"]\nmod x;\n\n#[cfg(test)]\n\
         #[allow(clippy::panic)]\nmod tests {\n    use super::*;\nfn at_the_margin() {}\n}\n",
    );
    // A first-column line inside the test module (a raw string's line)
    // is held too: it could be code just as well.
    assert_eq!(scan.problems.len(), 1, "{scan:#?}");
    assert!(scan.problems[0].starts_with("engine.rs:11:"), "{scan:#?}");
    let scan = scan_text(
        "engine.rs",
        "fn f() {}\n\n#[cfg(test)]\n#[path = \"../tests/common/x.rs\"]\nmod x;\n\n#[cfg(test)]\n\
         #[allow(clippy::panic)]\nmod tests {\n    use super::*;\n}\n",
    );
    assert!(scan.problems.is_empty(), "{scan:#?}");

    // A folder in src: the scan does not read it, so the test fails.
    let dir = std::env::temp_dir().join(format!("golden-rules-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("inner")).expect("a scratch folder");
    std::fs::write(dir.join("lib.rs"), "mod inner;\n").expect("a scratch file");
    std::fs::write(
        dir.join("inner").join("mod.rs"),
        "pub fn f(x: f64) -> String {\n    format!(\"load {x:.2} kg\")\n}\n",
    )
    .expect("a scratch file");
    let scan = scan_folder(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(scan.problems.len(), 1, "{scan:#?}");
    assert!(
        scan.problems[0].starts_with("inner: not a .rs file of src"),
        "{scan:#?}"
    );
}

#[test]
fn only_the_machine_that_wrote_the_files_may_bless_in_a_debug_build() {
    let (wrote, other) = (0x1111_u64, 0x2222_u64);
    // The machine that wrote the files, in a debug build: yes, and the
    // record stays.
    assert_eq!(may_bless(true, Some(wrote), wrote), Ok(false));
    // The first machine to write any: yes, and it is recorded.
    assert_eq!(may_bless(true, None, wrote), Ok(true));
    // Another machine: no, and the message names both.
    let why = may_bless(true, Some(wrote), other).expect_err("another machine");
    assert!(
        why.contains("0000000000001111") && why.contains("0000000000002222"),
        "{why}"
    );
    // An optimized build: no, wherever.
    for recorded in [Some(wrote), Some(other), None] {
        let why = may_bless(false, recorded, wrote).expect_err("an optimized build");
        assert!(why.contains("debug builds"), "{why}");
    }
}

#[test]
fn the_exact_hold_sees_a_last_bit_and_the_close_hold_does_not() {
    let want = "error: none\ncycle_time_s: 1.1006384771867426\ninstructions: 2\n";
    let last_bit = "error: none\ncycle_time_s: 1.1006384771867428\ninstructions: 2\n";
    let message = difference_under(Hold::Exact, want, last_bit).expect("a last bit is seen");
    assert!(
        message.starts_with("first difference at line 2:"),
        "{message}"
    );
    assert_eq!(difference_under(Hold::Close, want, last_bit), None);
    // The same text passes both; a millisecond more fails both.
    assert_eq!(difference_under(Hold::Exact, want, want), None);
    assert_eq!(difference_under(Hold::Close, want, want), None);
    let slower = "error: none\ncycle_time_s: 1.11\ninstructions: 2\n";
    assert!(difference_under(Hold::Exact, want, slower).is_some());
    let message = difference_under(Hold::Close, want, slower).expect("9 ms slower");
    assert!(message.starts_with("1 line(s) differ"), "{message}");
}

#[test]
fn a_line_of_the_deviations_file_is_what_the_ci_step_reads() {
    // The CI step sorts the file by its first field as a number and
    // counts the lines whose third tab-separated field is `same`.
    let want = "error: none\ncycle_time_s: 3.105425265145147\ninstructions: 2\n";
    assert_eq!(
        deviation_line("exec/a_run#1", want, want),
        "0.000e0\texec/a_run#1\tsame\n"
    );
    let line = deviation_line(
        "exec/a_run#1",
        want,
        "error: none\ncycle_time_s: 3.105424999470314\ninstructions: 2\n",
    );
    let fields: Vec<&str> = line
        .strip_suffix('\n')
        .expect("a whole line")
        .split('\t')
        .collect();
    assert_eq!(fields.len(), 5, "{line:?}");
    let used: f64 = fields[0].parse().expect("the share of the tolerance");
    assert!(used > 4e-5 && used < 6e-5, "{line:?}");
    assert_eq!(
        fields[1..],
        [
            "exec/a_run#1",
            "cycle_time_s: 3.10542526",
            "3.105425265145147",
            "3.105424999470314"
        ]
    );
    // Only fingerprints differ: no number to name.
    assert_eq!(
        deviation_line(
            "programs/p",
            "trajectory: 2 samples, fingerprint 99e359fd15213b13\n",
            "trajectory: 2 samples, fingerprint ef0bf4306aebf95d\n"
        ),
        "0.000e0\tprograms/p\tfingerprints only\n"
    );
    // Beyond the tolerance: sorted to the top.
    let line = deviation_line("exec/a_run#2", want, "error: none\ncycle_time_s: 4.0\n");
    assert_eq!(
        line,
        "9.999e0\texec/a_run#2\t2 line(s) beyond the tolerance\n"
    );
    let first: f64 = line
        .split('\t')
        .next()
        .unwrap_or("")
        .parse()
        .expect("a number");
    assert!(first > 1.0);
}

#[test]
fn a_test_left_out_does_not_count_as_having_run() {
    let outcomes = test_outcomes(
        "running 4 tests\n\
         test exec::tests::made ... ok\n\
         test exec::tests::left_out ... ignored\n\
         test exec::tests::left_out_with_a_reason ... ignored, waits for a fix\n\
         test exec::tests::broken ... FAILED\n",
    );
    assert_eq!(
        outcomes,
        BTreeMap::from([("broken".to_owned(), false), ("made".to_owned(), true)])
    );
    // A golden file whose test was left out pins nothing: it is reported,
    // like a file without its test. A failing test is not (it fails on
    // its own).
    let wanted = BTreeMap::from([
        ("broken".to_owned(), 2),
        ("left_out".to_owned(), 3),
        ("left_out_with_a_reason".to_owned(), 1),
        ("made".to_owned(), 1),
    ]);
    let made = BTreeMap::from([("made".to_owned(), 1)]);
    let problems = missing_runs(&wanted, &made, &outcomes);
    assert_eq!(problems.len(), 2, "{problems:#?}");
    assert!(
        problems[0].starts_with("left_out.txt: no test of that name ran"),
        "{problems:#?}"
    );
    assert!(
        problems[1].starts_with("left_out_with_a_reason.txt: no test of that name ran"),
        "{problems:#?}"
    );
}

#[test]
fn of_a_singularity_minimum_the_distance_and_the_time_are_held() {
    let report = |line: &str| format!("error: none\nmarks: 0\nclosest: 1\n  {line}\nio_trace: 0\n");
    let want = "MoveL pC (at 0..0): wrist (0.16515134494419037, 2.931732917167099), shoulder \
                (1364.999999999999, 1.997970972993851), elbow (1.2997648549105723, \
                1.733970972993851)";
    // Last bits of the distances and the times agree.
    let close = "MoveL pC (at 0..0): wrist (0.16515134494419037, 2.9317329171671), shoulder \
                 (1364.9999999999993, 1.9979709729938512), elbow (1.2997648549105723, \
                 1.733970972993851)";
    assert_eq!(close_difference(&report(want), &report(close)), None);
    // The machine that wrote the files holds every bit.
    assert!(golden_difference(&report(want), &report(close)).is_some());

    // The time of a minimum is held like every other number. A debug and
    // an optimized build once reported this move's shoulder minimum 0.37 s
    // apart, when the time was that of whichever sample of a held minimum
    // rounded lowest; it is the first moment of the hold now
    // (docs/decisions.md, package M3-c11).
    let later = close.replace("1.9979709729938512", "2.369970972993851");
    let message = close_difference(&report(want), &report(&later)).expect("0.37 s later");
    assert!(
        message.contains("1.997970972993851 and 2.369970972993851 differ by"),
        "{message}"
    );
    // A distance that differs is seen ...
    let nearer = close.replace("1364.9999999999993", "1360.5");
    let message =
        close_difference(&report(want), &report(&nearer)).expect("4.5 mm nearer to axis 1");
    assert!(
        message.contains("1364.999999999999 and 1360.5 differ by"),
        "{message}"
    );
    // ... and so are another instruction, another target and another
    // place in the source.
    for other in [
        close.replace("MoveL", "MoveC"),
        close.replace("pC", "pD"),
        close.replace("0..0", "0..4"),
    ] {
        assert!(
            close_difference(&report(want), &report(&other)).is_some(),
            "{other}"
        );
    }
}

#[test]
fn a_missing_line_and_every_differing_line_are_reported() {
    let want = "error: none\ncycle_time_s: 1.0\ninstructions: 2\nmarks: 0\n";
    let message = close_difference(want, "error: none\ncycle_time_s: 1.0\ninstructions: 2\n")
        .expect("a line is missing");
    assert!(
        message.contains("the golden text has 4 line(s), the output 3"),
        "{message}"
    );
    let message = close_difference(
        want,
        "error: stopped (at 0..0)\ncycle_time_s: 2.0\ninstructions: 3\nmarks: 0\n",
    )
    .expect("three lines differ");
    assert!(message.starts_with("3 line(s) differ"), "{message}");
    for line in ["line 1", "line 2", "line 3"] {
        assert!(message.contains(line), "{line} is not in: {message}");
    }
    // Only the first six are shown; all are counted.
    let many_want: String = (0..9).map(|i| format!("  {i}.0 to 9.0\n")).collect();
    let many_got: String = (0..9).map(|i| format!("  {i}.5 to 9.0\n")).collect();
    let message = close_difference(&many_want, &many_got).expect("nine lines differ");
    assert!(message.starts_with("9 line(s) differ"), "{message}");
    assert!(message.contains("(and 3 more)"), "{message}");
}

#[test]
fn the_most_different_number_of_a_run_is_found() {
    let want = "error: none\ncycle_time_s: 3.105425265145147\nfinal_joints: [0.5, 0.25]\n";
    let got = "error: none\ncycle_time_s: 3.105424999470314\nfinal_joints: [0.5, 0.25]\n";
    let closeness = closeness(want, got);
    assert!(closeness.problems.is_empty(), "{closeness:?}");
    let (label, widest) = closeness.widest.expect("one number differs");
    assert_eq!(label, "cycle_time_s: 3.10542526");
    assert_eq!(widest.want.to_bits(), 3.105_425_265_145_147_f64.to_bits());
    assert_eq!(widest.got.to_bits(), 3.105_424_999_470_314_f64.to_bits());
    // 2.7e-7 s of the 5.1 ms such a time may differ by.
    assert!(widest.used > 4e-5 && widest.used < 6e-5, "{widest:?}");
    // Nothing differs: no number is named.
    assert_eq!(common::golden::closeness(want, want).widest, None);
}

#[test]
fn only_the_machine_that_wrote_the_files_holds_them_exactly() {
    let (wrote, other) = (0x1111_u64, 0x2222_u64);
    // Nothing set: the fingerprint and the build decide.
    assert_eq!(decide_hold(None, true, Some(wrote), wrote), Ok(Hold::Exact));
    assert_eq!(decide_hold(None, true, Some(wrote), other), Ok(Hold::Close));
    assert_eq!(
        decide_hold(None, false, Some(wrote), wrote),
        Ok(Hold::Close)
    );
    assert_eq!(decide_hold(None, true, None, wrote), Ok(Hold::Close));
    // 0 takes the close hold anywhere.
    assert_eq!(
        decide_hold(Some("0"), true, Some(wrote), wrote),
        Ok(Hold::Close)
    );
    // 1 demands the exact hold and says why it cannot be had.
    assert_eq!(
        decide_hold(Some("1"), true, Some(wrote), wrote),
        Ok(Hold::Exact)
    );
    let why = decide_hold(Some("1"), true, Some(wrote), other).expect_err("another machine");
    assert!(
        why.contains("0000000000001111") && why.contains("0000000000002222"),
        "{why}"
    );
    let why = decide_hold(Some("1"), true, None, other).expect_err("no record");
    assert!(why.contains("recorded nothing"), "{why}");
    let why = decide_hold(Some("1"), false, Some(wrote), wrote).expect_err("an optimized build");
    assert!(why.contains("debug builds only"), "{why}");
    // Any other value is as good as none.
    assert_eq!(
        decide_hold(Some("yes"), true, Some(wrote), wrote),
        Ok(Hold::Exact)
    );
}

#[test]
fn the_fingerprint_of_this_machine_is_steady() {
    let first = math_fingerprint();
    assert_eq!(first, math_fingerprint());
    // Not the fingerprint of nothing (FNV-1a's start value).
    assert_ne!(first, 0xcbf2_9ce4_8422_2325);
}

#[test]
fn a_report_text_holds_the_summary_of_each_trace() {
    let joints = |first: f64, second: f64| [first, second, 0.0, 0.0, 0.0, 0.0];
    let report = RunReport {
        cycle_time_s: 1.0,
        trajectory: vec![
            TrajSample {
                t: 0.0,
                joints: joints(0.0, -1.0),
            },
            TrajSample {
                t: 0.5,
                joints: joints(1.0, -1.0),
            },
            TrajSample {
                t: 1.0,
                joints: joints(0.5, 0.25),
            },
        ],
        tcp_trace: vec![TcpSample {
            t: 0.0,
            pos: DVec3::new(1500.0, -250.0, 1300.0),
        }],
        ..RunReport::default()
    };
    let text = report_text(&report);
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[4].starts_with("trajectory: 3 samples, fingerprint "),
        "{text}"
    );
    assert_eq!(lines[5], "  lowest: [0.0, -1.0, 0.0, 0.0, 0.0, 0.0]");
    assert_eq!(lines[6], "  highest: [1.0, 0.25, 0.0, 0.0, 0.0, 0.0]");
    // Axis 1 went 1.0 up and 0.5 back, axis 2 went 1.25.
    assert_eq!(lines[7], "  travel: [1.5, 1.25, 0.0, 0.0, 0.0, 0.0]");
    assert!(
        lines[8].starts_with("tcp_trace: 1 samples, fingerprint "),
        "{text}"
    );
    assert_eq!(lines[9], "  lowest: [1500.0, -250.0, 1300.0]");
    assert_eq!(lines[10], "  highest: [1500.0, -250.0, 1300.0]");
    assert_eq!(lines[11], "  travel: [0.0, 0.0, 0.0]");
    assert_eq!(lines[12], "marks: 0");

    // A trace without samples has no summary.
    let empty = report_text(&RunReport::default());
    assert!(
        empty.contains("trajectory: 0 samples, fingerprint cbf29ce484222325\ntcp_trace: 0 samples"),
        "{empty}"
    );

    // One sample moved by a hair: the exact hold sees it, another machine
    // does not; moved by a degree, both see it.
    let mut hair = report.clone();
    hair.trajectory[1].joints[0] = 1.000_000_000_000_000_2;
    assert!(golden_difference(&text, &report_text(&hair)).is_some());
    assert_eq!(close_difference(&text, &report_text(&hair)), None);
    let mut degree = report.clone();
    degree.trajectory[1].joints[0] = 1.0 + 1.0_f64.to_radians();
    assert!(golden_difference(&text, &report_text(&degree)).is_some());
    let message = close_difference(&text, &report_text(&degree)).expect("a degree is seen");
    assert!(message.contains("highest"), "{message}");
}
