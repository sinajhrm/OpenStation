//! Motion settings and motion arguments, from RAPID text to a run.
//!
//! The unit tests in `exec.rs` build their programs as IR by hand. These
//! tests go through the frontend instead (parse, check, lower), so they
//! also prove that the instructions arrive at the engine in the shape it
//! reads: `AccSet`, `VelSet`, `PathAccLim`, `SingArea`, `ConfJ` and
//! `ConfL` as calls with their optional arguments by name, and `\V`, `\T`
//! and `\Z` among a move's options.
//!
//! Three corpus programs of the frontend use these instructions:
//! `04-motion-basic`, `19-pick-place-cell` and `38-whole-cell-demo`
//! (`crates/rapid-core/tests/corpus/valid/`). They were written to test
//! the parser, not to be run: when this was written each one stopped on
//! the virtual controller at something that has nothing to do with motion
//! settings (a circle point equal to the start point, data the module does
//! not declare, an interrupt instruction that is not built yet). What is
//! asserted for them is therefore only what the motion settings answer
//! for: the settings were executed, with their notes, and if the run
//! stops, it stops at a later instruction. Where each run ends is not
//! pinned, so these tests keep passing when the virtual controller learns
//! the instructions further down. A program made of the same lines of
//! `04-motion-basic` with the circle point moved runs to its end below.
//!
//! Run: `cargo test -p virtual-controller --test corpus_motion_settings`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use kine::model::RobotModel;
use program_ir::ir::ModuleIr;
use rapid_core::diag::Severity;
use virtual_controller::exec::{ExecOptions, RunReport, execute};

const NOTE_SING_WRIST: &str = "note: SingArea \\Wrist is recorded; linear and circular moves are \
                               interpolated as \\Off (A-M3-7)";
const NOTE_RAMP: &str = "note: AccSet Ramp / FinePointRamp are recorded but not modelled (no \
                         jerk limit, A-M3-4)";
const NOTE_VELSET: &str = "note: VelSet is recorded but not modelled: speeds run as programmed";
const NOTE_PATHACCLIM: &str = "note: PathAccLim is recorded but not modelled: path acceleration \
                               runs at the planning value";

/// Parse, check and lower RAPID text the way a program is built.
fn build(name: &str, source: &str) -> ModuleIr {
    let parsed = rapid_core::parser::parse_module(source);
    let ast = parsed
        .module
        .unwrap_or_else(|| panic!("{name} does not parse: {:?}", parsed.diagnostics));
    let problems: Vec<_> = rapid_core::check::check_module(&ast)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(problems.is_empty(), "{name}: {problems:?}");
    let lowered = rapid_core::lower::lower_module(&ast);
    lowered
        .module
        .unwrap_or_else(|| panic!("{name} does not lower: {:?}", lowered.diagnostics))
}

fn run_source(name: &str, source: &str) -> RunReport {
    let robot = RobotModel::irb4600_40_255();
    execute(&build(name, source), &robot, &ExecOptions::default())
}

/// Run a file of the frontend's corpus on the demo robot. Returns its
/// text with the run.
fn run_corpus(file: &str) -> (String, RunReport) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../rapid-core/tests/corpus/valid")
        .join(file);
    let source =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {file}: {e}"));
    let report = run_source(file, &source);
    (source, report)
}

#[track_caller]
fn assert_logged(report: &RunReport, line: &str) {
    assert!(
        report.log.iter().any(|l| l == line),
        "missing {line:?} in {:#?}",
        report.log
    );
}

fn position(report: &RunReport, prefix: &str) -> usize {
    report
        .log
        .iter()
        .position(|l| l.starts_with(prefix))
        .unwrap_or_else(|| panic!("no log line {prefix:?} in {:#?}", report.log))
}

/// The run got past its motion settings: if it stopped, the instruction
/// or expression at fault lies after `last_setting` (a line of `source`,
/// the last motion setting the program executes) in the text.
#[track_caller]
fn assert_ran_past(source: &str, report: &RunReport, last_setting: &str) {
    let end_of_settings = source
        .find(last_setting)
        .unwrap_or_else(|| panic!("the corpus file has no line {last_setting:?}"))
        + last_setting.len();
    if let Some(error) = &report.error {
        assert!(
            error.span.start >= end_of_settings,
            "the run ended at or before {last_setting:?}: {}\nlog: {:#?}",
            error.message,
            report.log
        );
    }
}

#[test]
fn corpus_04_motion_basic_runs_past_its_settings() {
    // ConfJ \On; ConfL \Off; SingArea \Wrist; AccSet 70, 70; VelSet 50, 800;
    // then MoveAbsJ, MoveJ, MoveL and a MoveC whose circle point is its
    // start point (which is where the run stops today).
    let (source, report) = run_corpus("04-motion-basic.mod");
    assert_logged(&report, NOTE_SING_WRIST);
    assert_logged(&report, NOTE_RAMP);
    assert_logged(&report, NOTE_VELSET);
    assert_ran_past(&source, &report, "VelSet 50, 800;");
    // The settings came before the first move, and three moves ran.
    let first_move = position(&report, "MoveAbsJ j_home:");
    for note in [NOTE_SING_WRIST, NOTE_RAMP, NOTE_VELSET] {
        assert!(position(&report, note) < first_move, "{:#?}", report.log);
    }
    assert!(first_move < position(&report, "MoveJ p10:"));
    assert!(position(&report, "MoveJ p10:") < position(&report, "MoveL p20:"));
}

#[test]
fn corpus_19_pick_place_cell_runs_past_its_settings() {
    // init_cell: ConfJ \On; SingArea \Wrist; AccSet 80, 80; Reset
    // do_gripper; then a MoveAbsJ to a jointtarget the module does not
    // declare (which is where the run stops today).
    let (source, report) = run_corpus("19-pick-place-cell.mod");
    assert_logged(&report, NOTE_SING_WRIST);
    assert_logged(&report, NOTE_RAMP);
    assert_ran_past(&source, &report, "AccSet 80, 80;");
}

#[test]
fn corpus_38_whole_cell_demo_runs_past_its_settings() {
    // configure: ConfL \Off; AccSet 90, 90; CONNECT; ISignalDI. Since the
    // interrupt instructions run (M4-b1a) the run goes on into the cell's
    // cycle, where today it stops at a wait the program's handlers do not
    // recover.
    let (source, report) = run_corpus("38-whole-cell-demo.mod");
    assert_logged(&report, NOTE_RAMP);
    assert_ran_past(&source, &report, "AccSet 90, 90;");
    assert_ran_past(&source, &report, "ISignalDI di_guard, 0, guard_int;");
}

/// The data and the lines of `04-motion-basic`, with the circle point of
/// the MoveC moved off its start point, the two instructions the virtual
/// controller does not have yet (StopMove, StartMove) left out, and the
/// remaining setting forms added.
const MOTION_SETTINGS_PROGRAM: &str = r#"MODULE MotionSettings
    CONST robtarget p10 := [[600, 100, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p15 := [[650, 0, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p20 := [[600, -100, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget p30 := [[700, 0, 500], [0, 0, 1, 0], [0, 0, 0, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST jointtarget j_home := [[0, 0, 0, 0, 30, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    PERS tooldata gripper := [TRUE, [[0, 0, 115], [1, 0, 0, 0]], [0.8, [0, 0, 50], [1, 0, 0, 0], 0, 0, 0]];
    PERS wobjdata fixture1 := [FALSE, TRUE, "", [[800, 0, 600], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];
    PERS loaddata part_load := [2.5, [0, 0, 40], [1, 0, 0, 0], 0, 0, 0];

    PROC main()
        ConfJ \On;
        ConfL \Off;
        SingArea \Wrist;
        AccSet 70, 70;
        VelSet 50, 800;
        PathAccLim TRUE \AccMax:=3, TRUE \DecelMax:=4;

        MoveAbsJ j_home, v1000, z50, gripper;
        MoveJ p10, v1000, z50, gripper \WObj:=fixture1;
        MoveL p20, v500, fine, gripper \WObj:=fixture1;
        MoveC p15, p30, v300, z10, gripper \WObj:=fixture1;

        SingArea \LockAxis4;
        SingArea \Off;
        ConfJ \Off;
        AccSet 100, 100 \FinePointRamp:=50;
        PathAccLim FALSE, FALSE;
        MoveJ \Conc, p10, v1000 \V:=1200, z50 \Z:=60, gripper \WObj:=fixture1;
        MoveL p20 \ID:=11, v500 \T:=4, fine, gripper \WObj:=fixture1 \TLoad:=part_load;
        MoveL p10, v500 \V:=100, fine, gripper \WObj:=fixture1;
        Stop;
    ENDPROC
ENDMODULE
"#;

#[test]
fn a_program_with_every_setting_and_motion_argument_runs_to_its_end() {
    let report = run_source("MotionSettings", MOTION_SETTINGS_PROGRAM);
    assert!(
        report.error.is_none(),
        "run failed: {:?}\nlog: {:#?}",
        report.error,
        report.log
    );
    assert_logged(&report, "Stop");
    for note in [
        NOTE_SING_WRIST,
        NOTE_RAMP,
        NOTE_VELSET,
        NOTE_PATHACCLIM,
        "note: SingArea \\LockAxis4 is recorded; linear and circular moves are interpolated \
         as \\Off (A-M3-7)",
        // Options that stay unused keep their note.
        "note: motion option \\Conc is ignored (v1)",
        "note: motion option \\ID is ignored (v1)",
        "note: motion option \\TLoad is ignored (v1)",
    ] {
        assert_logged(&report, note);
    }
    // \V, \T and \Z are used, not passed over.
    for option in ["\\V", "\\T", "\\Z"] {
        let ignored = format!("note: motion option {option} is ignored (v1)");
        assert!(!report.log.contains(&ignored), "{:#?}", report.log);
    }
    // Seven moves, in order.
    let lines: Vec<&String> = report
        .log
        .iter()
        .filter(|l| l.starts_with("Move"))
        .collect();
    let names: Vec<&str> = lines.iter().map(|l| l.split(':').next().unwrap()).collect();
    assert_eq!(
        names,
        [
            "MoveAbsJ j_home",
            "MoveJ p10",
            "MoveL p20",
            "MoveC p30",
            "MoveJ p10",
            "MoveL p20",
            "MoveL p10",
        ],
        "{:#?}",
        report.log
    );
    // The marks carry the times of the seven moves.
    assert_eq!(report.marks.len(), 7, "{:#?}", report.marks);
    let time = |i: usize| report.marks[i].t_end - report.marks[i].t_start;
    // MoveL p20 … \T:=4 over its 200 mm: 4 s and its ramps.
    assert!((4.0..4.05).contains(&time(5)), "timed move: {} s", time(5));
    // MoveL p10, v500 \V:=100 over the same 200 mm: 2 s and its ramp,
    // where v500 would take under half a second (as the third move did,
    // over the same distance, at AccSet 70).
    assert!((2.0..2.05).contains(&time(6)), "\\V move: {} s", time(6));
    assert!(time(2) < 0.6, "v500 move: {} s", time(2));
    // AccSet 70 was in force for that third move: its ramp time is
    // 500 mm/s over 70 % of the planning acceleration.
    let ramp = time(2) - 200.0 / 500.0;
    let expect = 500.0 / (0.7 * kine::path::PLANNING_TCP_ACCEL);
    assert!(
        (ramp / expect - 1.0).abs() < 0.05,
        "ramp {ramp} s, expected {expect} s"
    );
}
