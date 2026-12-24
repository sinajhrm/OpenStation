//! The rules by which a run is held against its golden file
//! (`tests/common/golden.rs`): character for character on the machine that
//! wrote the files, within a tolerance on every other machine.
//!
//! Run: `cargo test -p virtual-controller --test golden_rules`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::golden::{
    CLOSE_ABS, CLOSE_REL, Hold, close_difference, closeness, decide_hold, golden_difference,
    math_fingerprint, report_text,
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

#[test]
fn a_rounded_number_of_the_log_may_differ_by_one_of_its_last_place() {
    let log = |line: &str| format!("error: none\nmarks: 0\nlog: 1\n  {line}\n");
    let close = |want: &str, got: &str| close_difference(&log(want), &log(got));
    // 0.495 s is "+0.49 s" on one machine and "+0.50 s" on the next.
    assert_eq!(
        close(
            "MoveL pX: 0.770 s (t=2.622 s), held back by joint speed +0.49 s",
            "MoveL pX: 0.770 s (t=2.622 s), held back by joint speed +0.50 s"
        ),
        None
    );
    assert_eq!(
        close(
            "note: MoveL pX: near the wrist singularity (axis 5 at -0.3°)",
            "note: MoveL pX: near the wrist singularity (axis 5 at -0.4°)"
        ),
        None
    );
    // Two of the last place is more than rounding.
    let message = close(
        "note: MoveL pX: near the wrist singularity (axis 5 at -0.3°)",
        "note: MoveL pX: near the wrist singularity (axis 5 at -0.6°)",
    )
    .expect("0.3° more is not rounding");
    assert!(message.contains("line 4"), "{message}");
    // Outside the log a number is printed in full, and its last place
    // means nothing: 0.49 and 0.50 differ by more than 2 ms and 0.1 %.
    assert!(
        close_difference(
            "error: none\n  0.49 to 1.5 (at 0..4)\n",
            "error: none\n  0.50 to 1.5 (at 0..4)\n"
        )
        .is_some()
    );
    // The error line is text the run printed, as the log is.
    assert_eq!(
        close_difference(
            "error: MoveL p1: 2734.4 mm is out of reach (at 0..4)\n",
            "error: MoveL p1: 2734.5 mm is out of reach (at 0..4)\n"
        ),
        None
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
