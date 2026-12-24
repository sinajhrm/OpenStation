//! Interrupts and trap routines on the resumable machine (M4-b1a), from
//! RAPID text to a run: `CONNECT`, `ISignalDI`, `ISignalDO`, `ITimer`,
//! `IDelete`, `INTNO`, and a trap routine as an activation pushed on top of
//! the one it interrupts, at the time of the interrupt, also while the
//! robot moves or the program waits; and interrupt control (M4-b1b):
//! `IDisable`, `IEnable`, `ISleep`, `IWatch`, the queue's limit, the
//! interrupts dropped at the program's end and the "not supported yet"
//! list.
//!
//! The rules come from the RAPID kernel manual 3HAC050946-001 rev L
//! (interrupts pp. 115-117, the connect statement p. 78, errors from a trap
//! routine p. 98) and the instructions manual 3HAC050917-001 rev AC
//! (CONNECT pp. 163-164, ISignalDI pp. 322-324, ISignalDO pp. 325-326,
//! ITimer pp. 336-337, IDelete p. 255, IDisable p. 256, IEnable p. 257,
//! ISleep pp. 334-335, IWatch p. 342, ISignalAI p. 310, RAISE p. 581,
//! intnum p. 1688). Times
//! of runs without motion are sums of short decimal numbers and are
//! asserted exactly; times inside a move are compared with values computed
//! from the same run.
//!
//! Run: `cargo test -p virtual-controller --test interrupts`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::golden::assert_same_report;
use kine::model::RobotModel;
use program_ir::ir::ModuleIr;
use rapid_core::diag::Severity;
use virtual_controller::exec::{ExecOptions, RunReport, execute};
use virtual_controller::execlog::{LogKind, micros_of};
use virtual_controller::io::{IoRule, IoSetup, IoSource, Occurrence, Trigger};
use virtual_controller::machine::{Machine, MachineState};

// ---- Helpers -----------------------------------------------------------------

/// Parse, check and lower RAPID text the way a program is built.
fn build(source: &str) -> ModuleIr {
    let parsed = rapid_core::parser::parse_module(source);
    let ast = parsed
        .module
        .unwrap_or_else(|| panic!("does not parse: {:?}\n{source}", parsed.diagnostics));
    let problems: Vec<_> = rapid_core::check::check_module(&ast)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(problems.is_empty(), "{problems:?}\n{source}");
    let lowered = rapid_core::lower::lower_module(&ast);
    lowered
        .module
        .unwrap_or_else(|| panic!("does not lower: {:?}", lowered.diagnostics))
}

/// A module `MainModule` with `decls`, a `main` that runs `body`, and the
/// routines `rest` (the trap routines) after it.
fn program(decls: &str, body: &str, rest: &str) -> ModuleIr {
    build(&format!(
        "MODULE MainModule\n{decls}\nPROC main()\n{body}\nENDPROC\n{rest}\nENDMODULE\n"
    ))
}

fn robot() -> RobotModel {
    RobotModel::irb4600_40_255()
}

fn opts_with(io: IoSetup) -> ExecOptions {
    ExecOptions {
        io,
        ..ExecOptions::default()
    }
}

fn run(module: &ModuleIr, io: IoSetup) -> RunReport {
    execute(module, &robot(), &opts_with(io))
}

/// Inputs set at given times (rules numbered from 1), no signal list.
fn inputs(at: &[(f64, &str, f64)]) -> IoSetup {
    IoSetup {
        rules: at
            .iter()
            .zip(1..)
            .map(|(&(t, signal, value), id)| IoRule {
                id,
                trigger: Trigger::At { t },
                signal: signal.to_owned(),
                value,
            })
            .collect(),
        ..IoSetup::default()
    }
}

#[track_caller]
fn assert_clean(report: &RunReport) {
    assert!(
        report.error.is_none(),
        "run failed: {:?}\nlog: {:#?}",
        report.error,
        report.log
    );
}

#[track_caller]
fn error_of(report: &RunReport) -> String {
    report
        .error
        .as_ref()
        .unwrap_or_else(|| panic!("the run must fail; log: {:#?}", report.log))
        .message
        .clone()
}

#[track_caller]
fn assert_logged(report: &RunReport, line: &str) {
    assert!(
        report.log.iter().any(|l| l == line),
        "missing {line:?} in {:#?}",
        report.log
    );
}

fn position(report: &RunReport, line: &str) -> usize {
    report
        .log
        .iter()
        .position(|l| l == line)
        .unwrap_or_else(|| panic!("no log line {line:?} in {:#?}", report.log))
}

fn tp_lines(report: &RunReport) -> Vec<&str> {
    report
        .log
        .iter()
        .filter_map(|l| l.strip_prefix("TPWrite: "))
        .collect()
}

fn count_lines(report: &RunReport, part: &str) -> usize {
    report.log.iter().filter(|l| l.contains(part)).count()
}

/// The trap routines that ran, as (interrupt number, start, end).
fn traps(report: &RunReport) -> Vec<(u32, f64, f64)> {
    report
        .traps
        .iter()
        .map(|r| (r.intno, r.t_start, r.t_end))
        .collect()
}

/// The trace as (t, name, value, source).
fn trace(report: &RunReport) -> Vec<(f64, &str, f64, IoSource)> {
    report
        .io_trace
        .iter()
        .map(|e| (e.t, e.name.as_str(), e.value, e.source))
        .collect()
}

/// Two joint targets the demo robot reaches (the second move takes about
/// a second at v500).
const JOINTS: &str = "CONST jointtarget jA := [[30,10,0,0,40,0],[9E9,9E9,9E9,9E9,9E9,9E9]];\n\
                      CONST jointtarget jB := [[-20,0,10,0,30,0],[9E9,9E9,9E9,9E9,9E9,9E9]];";

/// The report of a run in steps of the observer's time of `step_us` (1 µs
/// to 50 ms from a fixed xorshift seed when `step_us` is 0).
fn run_in_steps(module: &ModuleIr, opts: &ExecOptions, step_us: u64) -> RunReport {
    let mut machine = Machine::new(Arc::new(module.clone()), Arc::new(robot()), opts.clone());
    let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
    let mut t_us = 0_u64;
    let mut advances = 0_u32;
    while !matches!(machine.state(), MachineState::Ended { .. }) {
        let step = if step_us == 0 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            1 + seed % 50_000
        } else {
            step_us
        };
        t_us += step;
        machine.advance_to_us(t_us);
        // Nothing the observer can see lies in its future.
        #[allow(clippy::cast_precision_loss)]
        let now = machine.now_us() as f64 * 1e-6;
        for e in machine.io_trace() {
            assert!(e.t <= now + 1e-9, "{} at {} s seen at {now} s", e.name, e.t);
        }
        advances += 1;
        assert!(advances < 2_000_000, "the run does not end");
    }
    machine.into_report()
}

// ---- CONNECT -------------------------------------------------------------------

#[test]
fn connect_writes_a_new_interrupt_number() {
    // Kernel p. 78: "The connect statement allocates an interrupt number,
    // assigns it to a variable or parameter (connect target) and connects
    // it to a trap routine." OpenStation numbers them 1, 2, ... (A-M4-U8).
    let m = program(
        "VAR intnum ir1;\nVAR intnum ir2;",
        r#"  TPWrite "before "\Num:=ir1;
  CONNECT ir1 WITH tr;
  CONNECT ir2 WITH tr;
  TPWrite "ir1 "\Num:=ir1;
  TPWrite "ir2 "\Num:=ir2;"#,
        "TRAP tr\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["before 0", "ir1 1", "ir2 2"]);
    // The old "interrupts never fire" note is gone; no trap ran.
    assert_eq!(count_lines(&report, "CONNECT"), 0, "{:#?}", report.log);
    assert!(report.traps.is_empty());
}

#[test]
fn connect_twice_raises_err_alrdycnt() {
    // Instr pp. 163-164: ERR_ALRDYCNT "The interrupt variable is already
    // connected to a trap routine."
    let m = program(
        "VAR intnum ir1;",
        r#"  CONNECT ir1 WITH tr;
  CONNECT ir1 WITH tr;
  TPWrite "after "\Num:=ir1;
ERROR
  IF ERRNO = ERR_ALRDYCNT THEN
    TPWrite "caught";
    TRYNEXT;
  ENDIF
  RAISE;"#,
        "TRAP tr\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["caught", "after 1"]);
    assert_logged(&report, "error ERR_ALRDYCNT handled in main (t=0.000 s)");
}

#[test]
fn connect_in_a_loop_raises_err_alrdycnt_the_second_time() {
    // Kernel p. 78: "the same connect statement may not be executed more
    // than once".
    let m = program(
        "VAR intnum ir1;\nVAR num pass := 0;",
        r#"  FOR k FROM 1 TO 2 DO
    pass := k;
    CONNECT ir1 WITH tr;
  ENDFOR
  TPWrite "done";
ERROR
  IF ERRNO = ERR_ALRDYCNT THEN
    TPWrite "caught in pass "\Num:=pass;
    TRYNEXT;
  ENDIF
  RAISE;"#,
        "TRAP tr\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["caught in pass 2", "done"]);
}

#[test]
fn connect_101_raises_err_inomax() {
    // intnum p. 1688: "The maximum number of active variables of type
    // intnum at any one time (between CONNECT and IDelete) is limited to
    // 100." CONNECT pp. 163-164: ERR_INOMAX "No more interrupt numbers are
    // available."
    let m = program(
        "VAR intnum irs{101};\nVAR num n := 0;",
        r#"  FOR k FROM 1 TO 101 DO
    n := k;
    CONNECT irs{k} WITH tr;
  ENDFOR
  TPWrite "irs{100} "\Num:=irs{100};
  TPWrite "irs{101} "\Num:=irs{101};
ERROR
  IF ERRNO = ERR_INOMAX THEN
    TPWrite "no more at "\Num:=n;
    TRYNEXT;
  ENDIF
  RAISE;"#,
        "TRAP tr\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(
        tp_lines(&report),
        ["no more at 101", "irs{100} 100", "irs{101} 0"]
    );

    // After an IDelete there is room again.
    let m = program(
        "VAR intnum irs{101};",
        r#"  FOR k FROM 1 TO 100 DO
    CONNECT irs{k} WITH tr;
  ENDFOR
  IDelete irs{1};
  CONNECT irs{101} WITH tr;
  TPWrite "irs{101} "\Num:=irs{101};"#,
        "TRAP tr\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["irs{101} 101"]);
}

// ---- ISignalDI / ISignalDO -----------------------------------------------------

/// `main` connects `irEye` to `trEye`, orders `order` (an `ISignalDI` or
/// `ISignalDO` line without its interrupt variable) and waits `wait` s;
/// `trEye` counts its runs and writes `INTNO`.
fn eye_program(order: &str, wait: f64) -> ModuleIr {
    program(
        "VAR intnum irEye;\nVAR num hits := 0;",
        &format!(
            "  CONNECT irEye WITH trEye;\n  {order}, irEye;\n  WaitTime {wait};\n  TPWrite \
             \"hits \"\\Num:=hits;"
        ),
        "TRAP trEye\n  hits := hits + 1;\n  TPWrite \"trap \"\\Num:=INTNO;\nENDTRAP",
    )
}

/// diEye up at 0.2 s, down at 0.4 s, up again at 0.6 s.
fn flicker() -> IoSetup {
    inputs(&[
        (0.2, "diEye", 1.0),
        (0.4, "diEye", 0.0),
        (0.6, "diEye", 1.0),
    ])
}

#[test]
fn isignaldi_fires_on_rising_edge_only() {
    // Instr pp. 322-324: "The signal is edge-triggered upon changeover to 0 or
    // 1" (TriggValue 1: the change to 1).
    let report = run(&eye_program("ISignalDI diEye, 1", 1.0), flicker());
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.2, 0.2), (1, 0.6, 0.6)]);
    assert_eq!(tp_lines(&report), ["trap 1", "trap 1", "hits 2"]);
    assert_logged(&report, "TRAP trEye for interrupt 1 (t=0.200 s)");
    assert_logged(&report, "TRAP trEye returned (t=0.600 s)");
    // The trap takes no time: the wait ends at its own end.
    assert_eq!(report.cycle_time_s, 1.0);
}

#[test]
fn isignaldi_edge_fires_on_both_flanks() {
    // Instr pp. 322-324: "TriggValue 2 or symbolic value edge can be used for
    // generation of interrupts on both positive flank (0 -> 1) and
    // negative flank (1 -> 0)"; low is 0, high 1, edge 2 (p. 1659).
    let report = run(&eye_program("ISignalDI diEye, edge", 1.0), flicker());
    assert_clean(&report);
    assert_eq!(
        traps(&report),
        [(1, 0.2, 0.2), (1, 0.4, 0.4), (1, 0.6, 0.6)]
    );
    let report = run(&eye_program("ISignalDI diEye, low", 1.0), flicker());
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.4, 0.4)]);
    let report = run(&eye_program("ISignalDI diEye, high", 1.0), flicker());
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.2, 0.2), (1, 0.6, 0.6)]);
}

#[test]
fn isignaldi_ignores_a_change_before_the_order() {
    // Instr pp. 322-324: "If the signal changes to the specified value before
    // the interrupt is ordered no interrupt occurs."
    let m = program(
        "VAR intnum irEye;",
        "  WaitTime 0.5;\n  CONNECT irEye WITH trEye;\n  ISignalDI diEye, 1, irEye;\n  WaitTime \
         1;",
        "TRAP trEye\n  TPWrite \"trap\";\nENDTRAP",
    );
    let report = run(
        &m,
        inputs(&[
            (0.2, "diEye", 1.0),
            (0.8, "diEye", 0.0),
            (1.0, "diEye", 1.0),
        ]),
    );
    assert_clean(&report);
    // Already 1 when ordered: only the change after the fall counts.
    assert_eq!(traps(&report), [(1, 1.0, 1.0)]);
}

#[test]
fn isignaldi_single_fires_once() {
    // Instr pp. 322-324: "If the argument Single is set, the interrupt occurs
    // once at the most."
    let report = run(&eye_program("ISignalDI \\Single, diEye, 1", 1.0), flicker());
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.2, 0.2)]);
    // \SingleSafe is a single interrupt too.
    let report = run(
        &eye_program("ISignalDI \\SingleSafe, diEye, 1", 1.0),
        flicker(),
    );
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.2, 0.2)]);
}

#[test]
fn isignaldo_fires_on_program_output_at_next_statement() {
    // Kernel p. 115: the trap routine is called "at the entry of next
    // (after interrupt recognition) statement".
    let m = program(
        "VAR intnum irLamp;",
        r#"  CONNECT irLamp WITH trLamp;
  ISignalDO doLamp, 1, irLamp;
  TPWrite "a";
  SetDO doLamp, 1;
  TPWrite "b";"#,
        "TRAP trLamp\n  TPWrite \"trap\";\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["a", "trap", "b"]);
    let set = position(&report, "Set doLamp := 1 (t=0.000 s)");
    assert_eq!(
        report.log.get(set + 1).map(String::as_str),
        Some("TRAP trLamp for interrupt 1 (t=0.000 s)")
    );
    // An ISignalDO takes a digital output, an ISignalDI a digital input.
    let wrong = program(
        "VAR intnum ir;",
        "  CONNECT ir WITH tr;\n  ISignalDO diPart, 1, ir;",
        "TRAP tr\nENDTRAP",
    );
    let setup = IoSetup {
        signals: vec![virtual_controller::io::SignalDef::new(
            "diPart",
            virtual_controller::io::SignalKind::Di,
        )],
        ..IoSetup::default()
    };
    let message = error_of(&run(&wrong, setup));
    assert!(
        message.starts_with("ISignalDO cannot use diPart: it is a digital input (signaldi)"),
        "{message}"
    );
}

#[test]
fn trap_runs_at_statement_entry_after_zero_time_output() {
    // A scripted input answers doGo at once; its interrupt's trap routine
    // runs before the next statement, at the same instant.
    let m = program(
        "VAR intnum irAck;",
        r#"  CONNECT irAck WITH trAck;
  ISignalDI diAck, 1, irAck;
  SetDO doGo, 1;
  TPWrite "next";"#,
        "TRAP trAck\n  TPWrite \"trap\";\nENDTRAP",
    );
    let setup = IoSetup {
        rules: vec![IoRule {
            id: 1,
            trigger: Trigger::When {
                signal: "doGo".to_owned(),
                becomes: 1.0,
                after_s: 0.0,
                occurrence: Occurrence::Every,
            },
            signal: "diAck".to_owned(),
            value: 1.0,
        }],
        ..IoSetup::default()
    };
    let report = run(&m, setup);
    assert_clean(&report);
    let at = position(&report, "Set doGo := 1 (t=0.000 s)");
    assert_eq!(
        report.log[at..at + 6],
        [
            "Set doGo := 1 (t=0.000 s)",
            "Input diAck := 1 (rule 1, t=0.000 s)",
            "TRAP trAck for interrupt 1 (t=0.000 s)",
            "TPWrite: trap",
            "TRAP trAck returned (t=0.000 s)",
            "TPWrite: next",
        ]
    );
}

#[test]
fn isignaldi_twice_without_idelete_is_an_honest_error() {
    // Instr pp. 322-324: "The same variable for interrupt identity cannot be
    // used more than once without first deleting it." (A-M4-U11)
    let m = program(
        "VAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI diEye, 1, irEye;\n  ISignalDI diEye, 0, irEye;",
        "TRAP trEye\nENDTRAP",
    );
    let message = error_of(&run(&m, IoSetup::default()));
    assert_eq!(
        message,
        "ISignalDI: interrupt 1 is ordered already (the same interrupt variable cannot be used \
         more than once without first deleting it with IDelete)"
    );
    // An interrupt variable that is not connected cannot be ordered.
    let m = program(
        "VAR intnum irEye;",
        "  ISignalDI diEye, 1, irEye;",
        "TRAP trEye\nENDTRAP",
    );
    let message = error_of(&run(&m, IoSetup::default()));
    assert!(
        message.starts_with(
            "ISignalDI: the interrupt variable holds 0, which is no connected interrupt"
        ),
        "{message}"
    );
}

#[test]
fn isignaldi_trigger_value_is_low_high_or_edge() {
    let m = program(
        "VAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI diEye, 3, irEye;",
        "TRAP trEye\nENDTRAP",
    );
    assert_eq!(
        error_of(&run(&m, IoSetup::default())),
        "ISignalDI TriggValue must be 0 (low), 1 (high) or 2 (edge), not 3"
    );
}

// ---- Trap routines during waits and moves ---------------------------------------

#[test]
fn trap_runs_during_waittime_at_the_event_time() {
    // Kernel p. 115: "any time during the execution of a waiting routine
    // (for example WaitTime)"; WaitTime p. 1080: "Interrupt handling and
    // other similar functions, nevertheless, are still active."
    let m = program(
        "VAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI diEye, 1, irEye;\n  WaitTime 2;\n  TPWrite \
         \"done\";",
        "TRAP trEye\n  TPWrite \"trap\";\nENDTRAP",
    );
    let report = run(&m, inputs(&[(0.5, "diEye", 1.0)]));
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.5, 0.5)]);
    assert_eq!(tp_lines(&report), ["trap", "done"]);
    // The wait keeps its end (A-M4-U3).
    assert_eq!(report.cycle_time_s, 2.0);
    assert_logged(&report, "WaitTime 2 s (t=2.000 s)");
    let print = report
        .exec_log
        .records()
        .iter()
        .find(|r| &*r.text == "TPWrite: trap")
        .expect("the trap's TPWrite record");
    assert_eq!(print.t_us, 500_000);
}

#[test]
fn trap_runs_during_a_motion_and_stamps_its_io_there() {
    let rest = "TRAP trEye\n  SetDO doLamp, 1;\n  WaitTime 0.1;\n  SetDO doLamp, 0;\nENDTRAP";
    let body = "  MoveAbsJ jA, v1000, fine, tool0;\n  CONNECT irEye WITH trEye;\n  ISignalDI \
                diEye, 1, irEye;\n  MoveAbsJ jB, v500, fine, tool0;\n  Set doDone;";
    let decls = format!("{JOINTS}\nVAR intnum irEye;");
    let m = program(&decls, body, rest);
    let plain = run(&m, IoSetup::default());
    assert_clean(&plain);
    let (m0, m1) = (plain.marks[1].t_start, plain.marks[1].t_end);
    assert!(m1 - m0 > 0.5, "the second move takes time: {m0}..{m1}");
    let mid = f64::midpoint(m0, m1);
    let report = run(&m, inputs(&[(mid, "diEye", 1.0)]));
    assert_clean(&report);
    // The trap routine ran at the input's time, strictly inside the move
    // (its wait too), and its outputs are stamped there.
    let off = mid + 0.1;
    assert!(m0 < mid && off < m1);
    assert_eq!(traps(&report), [(1, mid, off)]);
    assert_eq!(
        trace(&report),
        [
            (mid, "diEye", 1.0, IoSource::Rule(1)),
            (mid, "doLamp", 1.0, IoSource::Program),
            (off, "doLamp", 0.0, IoSource::Program),
            (m1, "doDone", 1.0, IoSource::Program),
        ]
    );
    // The robot does not notice: the same path (the trap routine's wait
    // adds no hold sample inside the move) and cycle time; the marks gain
    // the trap routine's two outputs and its wait, in time order.
    assert!(report.trajectory == plain.trajectory);
    assert_eq!(report.cycle_time_s, plain.cycle_time_s);
    assert_eq!(report.marks.len(), plain.marks.len() + 3);
    assert!(report.marks.is_sorted_by(|a, b| a.t_start <= b.t_start));
    assert!(
        report
            .marks
            .iter()
            .any(|k| k.t_start == mid && k.t_end == off)
    );
}

#[test]
fn trap_records_during_a_motion_keep_execution_order_at_their_own_times() {
    // The order and times of a trap routine's records when it runs while
    // the robot moves (docs/decisions.md, package M4-b1a): the move's
    // record was written when its path was planned, at the move's end; the
    // input, the trap routine's start, its statements and its return come
    // after it, each at the time of the interrupt (earlier); the next
    // statement of main comes when the robot has arrived. The execution
    // log keeps the order things were done in, so its times go back once
    // here.
    let rest = "TRAP trEye\n  SetDO doLamp, 1;\n  TPWrite \"lamp\";\nENDTRAP";
    let body = "  MoveAbsJ jA, v1000, fine, tool0;\n  CONNECT irEye WITH trEye;\n  ISignalDI \
                diEye, 1, irEye;\n  MoveAbsJ jB, v500, fine, tool0;\n  Set doDone;";
    let decls = format!("{JOINTS}\nVAR intnum irEye;");
    let m = program(&decls, body, rest);
    let plain = run(&m, IoSetup::default());
    let (m0, m1) = (plain.marks[1].t_start, plain.marks[1].t_end);
    let mid = f64::midpoint(m0, m1);
    let report = run(&m, inputs(&[(mid, "diEye", 1.0)]));
    assert_clean(&report);
    let records = report.exec_log.records();
    let start = records
        .iter()
        .position(|r| r.kind == LogKind::Move && r.text.starts_with("MoveAbsJ jB"))
        .expect("the second move's record");
    let (at_m0, at_mid, at_m1) = (micros_of(m0), micros_of(mid), micros_of(m1));
    let tail: Vec<(LogKind, u64, &str)> = records[start - 1..]
        .iter()
        .map(|r| (r.kind, r.t_us, r.text.split(' ').next().unwrap_or("")))
        .collect();
    assert_eq!(
        tail,
        [
            (LogKind::Exec, at_m0, ""),           // MoveAbsJ jB starts
            (LogKind::Move, at_m1, "MoveAbsJ"),   // written when planned
            (LogKind::Io, at_mid, "Input"),       // diEye during the move
            (LogKind::Interrupt, at_mid, "TRAP"), // trEye starts
            (LogKind::Exec, at_mid, ""),          // SetDO doLamp, 1
            (LogKind::Io, at_mid, "Set"),         // doLamp := 1
            (LogKind::Exec, at_mid, ""),          // TPWrite "lamp"
            (LogKind::Print, at_mid, "TPWrite:"), // lamp
            (LogKind::Interrupt, at_mid, "TRAP"), // trEye returns
            (LogKind::Exec, at_m1, ""),           // Set doDone, robot there
            (LogKind::Io, at_m1, "Set"),          // doDone := 1
            (LogKind::End, at_m1, "program"),     // program ended
        ],
        "{:#?}",
        &records[start - 1..]
    );
    // Each record's text names the same time as its stamp.
    let mid_text = format!("t={mid:.3} s)");
    for r in &records[start + 1..start + 8] {
        if r.kind != LogKind::Exec && r.kind != LogKind::Print {
            assert!(
                r.text.ends_with(&mid_text),
                "{:?} does not end in {mid_text}",
                r.text
            );
        }
    }
}

/// The index of routine `name` in `m`, as the execution log names it.
fn routine_index(m: &ModuleIr, name: &str) -> Option<u32> {
    let i = m.routines.iter().position(|r| r.name.display == name)?;
    u32::try_from(i).ok()
}

/// The execution log's record whose text starts with `start`.
#[track_caller]
fn record_of<'r>(report: &'r RunReport, start: &str) -> &'r virtual_controller::execlog::LogRecord {
    report
        .exec_log
        .records()
        .iter()
        .find(|r| r.text.starts_with(start))
        .unwrap_or_else(|| panic!("no record {start:?} in {:#?}", report.log))
}

#[test]
fn events_after_a_trap_returns_belong_to_the_interrupted_wait() {
    // Kernel p. 117: after a trap routine "The execution continues at the
    // point of the interrupt." An event that comes after the return while
    // main still waits (a scripted input, the end of a pulse the trap
    // routine started) is main's, at its WaitTime, not the trap routine's
    // (docs/decisions.md, package M4-c8).
    let m = program(
        "VAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI diEye, 1, irEye;\n  WaitTime 2;\n  TPWrite \
         \"done\";",
        "TRAP trEye\n  PulseDO \\PLength:=0.1, doLamp;\n  TPWrite \"trap\";\nENDTRAP",
    );
    let report = run(&m, inputs(&[(0.5, "diEye", 1.0), (0.8, "diEye", 0.0)]));
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.5, 0.5)]);
    let main = routine_index(&m, "main");
    let trap = routine_index(&m, "trEye");
    assert!(main.is_some() && trap.is_some() && main != trap);
    // The place of the wait: its own record, and the input that started
    // the trap routine, written while main waited.
    let wait = record_of(&report, "WaitTime 2 s");
    let first = record_of(&report, "Input diEye := 1 (rule 1");
    assert_eq!((wait.routine, first.routine), (main, main));
    assert_eq!(first.span, wait.span);
    // The trap routine's own records stay its own.
    let print = record_of(&report, "TPWrite: trap");
    let back = record_of(&report, "TRAP trEye returned");
    assert_eq!((print.routine, back.routine), (trap, trap));
    assert_ne!(print.span, wait.span);
    // After the return: the end of the pulse (0.6 s) and the next input
    // (0.8 s) are main's, at the wait, and keep their times and order.
    let pulse_end = record_of(&report, "Set doLamp := 0 (pulse end");
    let second = record_of(&report, "Input diEye := 0 (rule 2");
    for (record, t_us) in [(pulse_end, 600_000), (second, 800_000)] {
        assert_eq!(
            (record.routine, record.span, record.t_us),
            (main, wait.span, t_us),
            "{:?}",
            record.text
        );
    }
    let at = |text: &str| position(&report, text);
    assert!(
        at("TRAP trEye returned (t=0.500 s)") < at("Set doLamp := 0 (pulse end, t=0.600 s)")
            && at("Set doLamp := 0 (pulse end, t=0.600 s)")
                < at("Input diEye := 0 (rule 2, t=0.800 s)")
            && at("Input diEye := 0 (rule 2, t=0.800 s)") < at("WaitTime 2 s (t=2.000 s)")
    );
}

#[test]
fn events_after_a_trap_returns_belong_to_the_interrupted_move() {
    // The same during a move: the input that comes after the trap routine
    // returned, while the robot is still on its path, is main's, at the
    // move the trap routine interrupted (docs/decisions.md, package M4-c8).
    let rest = "TRAP trEye\n  SetDO doLamp, 1;\nENDTRAP";
    let body = "  MoveAbsJ jA, v1000, fine, tool0;\n  CONNECT irEye WITH trEye;\n  ISignalDI \
                diEye, 1, irEye;\n  MoveAbsJ jB, v500, fine, tool0;\n  Set doDone;";
    let decls = format!("{JOINTS}\nVAR intnum irEye;");
    let m = program(&decls, body, rest);
    let plain = run(&m, IoSetup::default());
    assert_clean(&plain);
    let (m0, m1) = (plain.marks[1].t_start, plain.marks[1].t_end);
    let mid = f64::midpoint(m0, m1);
    let off = mid + 0.05;
    assert!(
        m0 < mid && off < m1,
        "both inputs inside the move: {m0}..{m1}"
    );
    let report = run(&m, inputs(&[(mid, "diEye", 1.0), (off, "diEye", 0.0)]));
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, mid, mid)]);
    let main = routine_index(&m, "main");
    let trap = routine_index(&m, "trEye");
    let moved = record_of(&report, "MoveAbsJ jB");
    let first = record_of(&report, "Input diEye := 1 (rule 1");
    assert_eq!((moved.routine, first.routine), (main, main));
    assert_eq!(first.span, moved.span);
    let back = record_of(&report, "TRAP trEye returned");
    assert_eq!(back.routine, trap);
    let second = record_of(&report, "Input diEye := 0 (rule 2");
    assert_eq!(
        (second.routine, second.span, second.t_us),
        (main, moved.span, micros_of(off))
    );
    // The robot and the cycle time do not notice.
    assert!(report.trajectory == plain.trajectory);
    assert_eq!(report.cycle_time_s, plain.cycle_time_s);
}

#[test]
fn trap_waiting_past_the_motion_end_keeps_the_clock_monotonic() {
    let rest = "TRAP trEye\n  WaitTime 1.5;\nENDTRAP";
    let body = "  MoveAbsJ jA, v1000, fine, tool0;\n  CONNECT irEye WITH trEye;\n  ISignalDI \
                diEye, 1, irEye;\n  MoveAbsJ jB, v500, fine, tool0;\n  Set doDone;";
    let decls = format!("{JOINTS}\nVAR intnum irEye;");
    let m = program(&decls, body, rest);
    let plain = run(&m, IoSetup::default());
    let (m0, m1) = (plain.marks[1].t_start, plain.marks[1].t_end);
    let mid = f64::midpoint(m0, m1);
    assert!(mid + 1.5 > m1, "the trap outlasts the move");
    let report = run(&m, inputs(&[(mid, "diEye", 1.0)]));
    assert_clean(&report);
    let end = mid + 1.5;
    assert_eq!(traps(&report), [(1, mid, end)]);
    // main goes on when the trap routine has returned, past the move.
    assert_eq!(
        trace(&report),
        [
            (mid, "diEye", 1.0, IoSource::Rule(1)),
            (end, "doDone", 1.0, IoSource::Program),
        ]
    );
    assert_eq!(report.cycle_time_s, end);
    // The trajectory never goes back: the trap's wait ended after the
    // move, with a hold sample there.
    assert!(report.trajectory.is_sorted_by(|a, b| a.t <= b.t));
    let last = report.trajectory.last().expect("samples");
    assert_eq!(last.t, end);
    assert_eq!(last.joints, report.final_joints);
    assert!(report.marks.is_sorted_by(|a, b| a.t_start <= b.t_start));
    assert_logged(&report, &format!("WaitTime 1.5 s (t={end:.3} s)"));
}

#[test]
fn trap_is_a_pushed_activation_and_the_interrupted_wait_resumes() {
    let m = program(
        "VAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI diEye, 1, irEye;\n  WaitDI diGo, 1;\n  \
         TPWrite \"go\";",
        "TRAP trEye\n  WaitTime 0.5;\n  TPWrite \"trap done\";\nENDTRAP",
    );
    let opts = opts_with(inputs(&[(0.3, "diEye", 1.0), (1.2, "diGo", 1.0)]));
    let mut machine = Machine::new(Arc::new(m.clone()), Arc::new(robot()), opts.clone());
    machine.advance_to_us(100_000);
    assert_eq!(machine.call_depth(), 1, "main waits on diGo");
    // During the trap routine: one activation more, on top of main.
    machine.advance_to_us(500_000);
    assert_eq!(machine.call_depth(), 2);
    assert_eq!(
        machine.log().last().map(String::as_str),
        Some("TRAP trEye for interrupt 1 (t=0.300 s)")
    );
    // Back in main's wait, which still waits for diGo.
    machine.advance_to_us(1_000_000);
    assert_eq!(machine.call_depth(), 1);
    assert_eq!(
        machine.log().last().map(String::as_str),
        Some("TRAP trEye returned (t=0.800 s)")
    );
    machine.advance_to_end();
    let report = machine.into_report();
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["trap done", "go"]);
    // The wait on diGo ends at its own input, after the return.
    assert_logged(&report, "WaitSignal diGo = 1: 1.200 s (t=1.200 s)");
    assert_eq!(report.cycle_time_s, 1.2);
    assert_eq!(traps(&report), [(1, 0.3, 0.8)]);

    // diGo comes during the trap routine: main's wait ends when the trap
    // routine returns (it looks at the signal at once, A-M4-U3).
    let report = run(&m, inputs(&[(0.3, "diEye", 1.0), (0.6, "diGo", 1.0)]));
    assert_clean(&report);
    assert_logged(&report, "WaitSignal diGo = 1: 0.800 s (t=0.800 s)");
    assert_eq!(report.cycle_time_s, 0.8);
}

#[test]
fn interrupts_are_disabled_inside_a_trap_and_queued() {
    // Kernel p. 116: "Interrupts are always disabled during the evaluation
    // of a trap routine"; queued interrupts "are raised in fifo order".
    let m = program(
        "VAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI diEye, 1, irEye;\n  WaitTime 3;",
        "TRAP trEye\n  WaitTime 1;\nENDTRAP",
    );
    let report = run(
        &m,
        inputs(&[
            (0.5, "diEye", 1.0),
            (0.6, "diEye", 0.0),
            (0.8, "diEye", 1.0),
        ]),
    );
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.5, 1.5), (1, 1.5, 2.5)]);
    let queued = position(&report, "interrupt 1 queued (t=0.800 s)");
    let returned = position(&report, "TRAP trEye returned (t=1.500 s)");
    let again = position(&report, "TRAP trEye for interrupt 1 (t=1.500 s)");
    assert!(
        queued < returned && returned + 1 == again,
        "{:#?}",
        report.log
    );
    assert_eq!(report.cycle_time_s, 3.0);
}

#[test]
fn intno_identifies_the_interrupt_in_a_shared_trap() {
    // Kernel p. 117: "The predefined (readonly) variable INTNO contains the
    // interrupt number and can be used by a trap routine to identify the
    // interrupt."
    let m = program(
        "VAR intnum irA;\nVAR intnum irB;",
        r#"  CONNECT irA WITH trShared;
  CONNECT irB WITH trShared;
  ISignalDI diA, 1, irA;
  ISignalDI diB, 1, irB;
  WaitTime 1;"#,
        r#"TRAP trShared
  TPWrite "intno "\Num:=INTNO;
  IF INTNO = irA THEN
    TPWrite "A";
  ELSEIF INTNO = irB THEN
    TPWrite "B";
  ENDIF
ENDTRAP"#,
    );
    let report = run(&m, inputs(&[(0.2, "diB", 1.0), (0.4, "diA", 1.0)]));
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["intno 2", "B", "intno 1", "A"]);
    assert_eq!(traps(&report), [(2, 0.2, 0.2), (1, 0.4, 0.4)]);
}

#[test]
fn intno_before_any_interrupt_is_an_honest_error() {
    let m = program("", "  TPWrite \"n \"\\Num:=INTNO;", "");
    let message = error_of(&run(&m, IoSetup::default()));
    assert!(
        message.starts_with("INTNO is read before any interrupt"),
        "{message}"
    );
}

// ---- Errors in trap routines -----------------------------------------------------

#[test]
fn error_in_a_trap_reaches_the_system_error_handler() {
    // Kernel p. 98: "any propagation of an error from a trap routine is
    // made to the system error handler": main's handler is not asked.
    let m = program(
        "VAR intnum irEye;\nVAR num zero := 0;\nVAR num x := 0;",
        r#"  CONNECT irEye WITH trEye;
  ISignalDI diEye, 1, irEye;
  WaitTime 1;
ERROR
  TPWrite "main caught";
  TRYNEXT;"#,
        "TRAP trEye\n  x := 1 / zero;\n  TPWrite \"after\";\nENDTRAP",
    );
    let report = run(&m, inputs(&[(0.5, "diEye", 1.0)]));
    assert_eq!(
        error_of(&report),
        "error ERR_DIVZERO (division by zero) in TRAP trEye reached the system error handler \
         (an error is never passed on from a TRAP)"
    );
    assert!(tp_lines(&report).is_empty(), "{:#?}", report.log);
    assert_eq!(traps(&report), [(1, 0.5, 0.5)]);
    // The run ends at the error.
    assert_eq!(report.cycle_time_s, 0.5);
}

#[test]
fn raise_in_a_trap_reaches_the_system_error_handler() {
    // Instr p. 581: "If the RAISE instruction is present in a trap
    // routine, the error is dealt with by the system's error handler", so
    // the trap routine's own handler is not asked either.
    let m = program(
        "VAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI diEye, 1, irEye;\n  WaitTime 1;",
        "TRAP trEye\n  RAISE 12;\nERROR\n  TPWrite \"trap caught\";\n  TRYNEXT;\nENDTRAP",
    );
    let report = run(&m, inputs(&[(0.5, "diEye", 1.0)]));
    assert_eq!(
        error_of(&report),
        "RAISE of error 12 in TRAP trEye reached the system error handler (a RAISE in a TRAP is \
         dealt with by the system error handler)"
    );
    assert!(tp_lines(&report).is_empty(), "{:#?}", report.log);
}

#[test]
fn trap_with_its_own_error_handler_recovers_inside_the_trap() {
    // An error inside the trap routine that its own handler recovers stays
    // there; an error from a procedure the trap routine calls is caught by
    // the trap routine's handler like any caller's.
    let m = program(
        "VAR intnum irEye;\nVAR num zero := 0;\nVAR num x := 0;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI diEye, 1, irEye;\n  WaitTime 1;\n  TPWrite \
         \"x \"\\Num:=x;",
        r#"PROC divide()
  x := 4 / zero;
ENDPROC
TRAP trEye
  divide;
  TPWrite "after";
ERROR
  IF ERRNO = ERR_DIVZERO THEN
    zero := 2;
    RETRY;
  ENDIF
ENDTRAP"#,
    );
    let report = run(&m, inputs(&[(0.5, "diEye", 1.0)]));
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["after", "x 2"]);
    assert_logged(&report, "error ERR_DIVZERO handled in trEye (t=0.500 s)");
    assert_eq!(traps(&report), [(1, 0.5, 0.5)]);
}

#[test]
fn move_in_a_trap_while_moving_is_an_honest_error() {
    let decls = format!("{JOINTS}\nVAR intnum irEye;");
    let body = "  MoveAbsJ jA, v1000, fine, tool0;\n  CONNECT irEye WITH trEye;\n  ISignalDI \
                diEye, 1, irEye;\n  MoveAbsJ jB, v500, fine, tool0;\n  WaitTime 1;";
    let m = program(
        &decls,
        body,
        "TRAP trEye\n  MoveAbsJ jA, v1000, fine, tool0;\nENDTRAP",
    );
    let plain = run(&m, IoSetup::default());
    assert_clean(&plain);
    let (m0, m1) = (plain.marks[1].t_start, plain.marks[1].t_end);
    let during = run(&m, inputs(&[(f64::midpoint(m0, m1), "diEye", 1.0)]));
    assert_eq!(
        error_of(&during),
        "a move inside a TRAP while the robot is still on its path is not supported \
         (StorePath/RestoPath)"
    );
    // While the robot stands still (during the WaitTime after the move), a
    // trap routine may move it; main goes on when it has returned.
    let still = run(&m, inputs(&[(m1 + 0.5, "diEye", 1.0)]));
    assert_clean(&still);
    let [(1, start, end)] = traps(&still)[..] else {
        panic!("one trap routine: {:?}", still.traps);
    };
    assert_eq!(start, m1 + 0.5);
    assert!(end > start, "the trap routine's move takes time: {end}");
    // main's WaitTime keeps its end; the run ends when both are over.
    assert_eq!(still.cycle_time_s, end.max(m1 + 1.0));
    assert!(still.trajectory.is_sorted_by(|a, b| a.t <= b.t));
}

/// One run of a trap routine that ends on a zoned move while the robot
/// stands still: (the trap routine's start, its end, the time of main's
/// next output doX, the run).
fn trap_ending_on_a_zone(trap_end: &str, waiting: bool) -> (f64, f64, f64, RunReport) {
    let decls = format!("{JOINTS}\nVAR intnum irEye;");
    let rest = format!("TRAP trEye\n  MoveAbsJ jB, v500, z50, tool0;\n{trap_end}ENDTRAP");
    let head = "  MoveAbsJ jA, v1000, fine, tool0;\n  CONNECT irEye WITH trEye;\n  ISignalDI \
                diEye, 1, irEye;\n";
    let (m, io) = if waiting {
        // The interrupt comes during main's WaitTime.
        let m = program(
            &decls,
            &format!("{head}  WaitTime 0.5;\n  SetDO doX, 1;"),
            &rest,
        );
        let plain = run(&m, IoSetup::default());
        assert_clean(&plain);
        let still = plain.marks[0].t_end;
        (m, inputs(&[(still + 0.2, "diEye", 1.0)]))
    } else {
        // The interrupt comes between two statements of main: doGo is
        // answered at once on diEye.
        let m = program(
            &decls,
            &format!("{head}  SetDO doGo, 1;\n  SetDO doX, 1;"),
            &rest,
        );
        let io = IoSetup {
            rules: vec![IoRule {
                id: 1,
                trigger: Trigger::When {
                    signal: "doGo".to_owned(),
                    becomes: 1.0,
                    after_s: 0.0,
                    occurrence: Occurrence::Every,
                },
                signal: "diEye".to_owned(),
                value: 1.0,
            }],
            ..IoSetup::default()
        };
        (m, io)
    };
    let report = run(&m, io);
    assert_clean(&report);
    let [(1, start, end)] = traps(&report)[..] else {
        panic!("one trap routine: {:?}", report.traps);
    };
    let x = report
        .io_trace
        .iter()
        .find(|e| e.name == "doX")
        .map(|e| e.t)
        .unwrap_or_else(|| panic!("doX was set: {:#?}", report.log));
    (start, end, x, report)
}

#[test]
fn trap_ending_on_a_zoned_move_returns_when_the_robot_has_finished() {
    // A trap routine that ends (or RETURNs) with a zoned move still queued
    // plays it as a step of its own, like any flushing instruction (A28),
    // and returns when the robot has finished it. The interrupted routine
    // then goes on: its next output comes after the trap routine's move,
    // whether it was interrupted in a WaitTime or between two statements
    // (before this was fixed, the WaitTime case set doX while the robot was
    // still on the trap routine's path, and the trap routine's end time and
    // "returned" line came before its move).
    let mut durations = Vec::new();
    for trap_end in ["", "  RETURN;\n"] {
        for waiting in [true, false] {
            let case = format!("trap end {trap_end:?}, interrupting a wait: {waiting}");
            let (start, end, x, report) = trap_ending_on_a_zone(trap_end, waiting);
            assert!(end > start + 0.5, "{case}: the trap's move takes time");
            // main's next output comes when the trap routine has returned,
            // with the robot at the end of the trap routine's path.
            assert_eq!(x, end, "{case}: {:#?}", report.log);
            assert_eq!(report.cycle_time_s, end, "{case}");
            assert!(report.trajectory.is_sorted_by(|a, b| a.t <= b.t), "{case}");
            let last = report.trajectory.last().expect("samples");
            assert!(last.t <= end, "{case}: the robot moves after doX");
            // The log: the trap routine's move, then its return at its end
            // time, then main's next instruction.
            let moved = report
                .log
                .iter()
                .position(|l| l.starts_with("MoveAbsJ jB"))
                .unwrap_or_else(|| panic!("{case}: {:#?}", report.log));
            let returned = position(&report, &format!("TRAP trEye returned (t={end:.3} s)"));
            let set = position(&report, &format!("Set doX := 1 (t={end:.3} s)"));
            assert!(
                moved < returned && returned < set,
                "{case}: {:#?}",
                report.log
            );
            if waiting {
                // The WaitTime ended during the trap routine; it is over
                // when the trap routine returns.
                let waited = report
                    .log
                    .iter()
                    .position(|l| l.starts_with("WaitTime 0.5 s"))
                    .unwrap_or_else(|| panic!("{case}: {:#?}", report.log));
                assert!(
                    returned < waited && waited < set,
                    "{case}: {:#?}",
                    report.log
                );
            }
            durations.push(end - start);
        }
    }
    // The same move every time (the robot stood at jA): the same duration
    // from the trap routine's start to main's next output.
    for d in &durations {
        assert!((d - durations[0]).abs() < 1e-9, "{durations:?}");
    }
}

// ---- Functions nested deep inside a trap routine (M4-c7) ---------------------------

/// Run `module` with no I/O setup on a thread with a 512 KiB stack, in
/// every build: deeper than a few levels, a nest of functions called in
/// expressions continues on a thread of its own (docs/decisions.md,
/// package M4-c7).
fn run_on_a_small_stack(module: ModuleIr) -> RunReport {
    std::thread::Builder::new()
        .stack_size(512 << 10)
        .spawn(move || run(&module, IoSetup::default()))
        .expect("a thread for the run")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[test]
fn a_trap_routine_computes_a_deep_recursion_on_a_small_stack() {
    // A trap routine is an activation pushed on the machine's stack; a
    // function it calls in an expression nests like any other, here 101
    // functions inside one another, and the value comes back to the trap
    // routine, which returns into main's wait.
    let m = program(
        "VAR intnum ir;\nVAR num x := 0;",
        r#"  CONNECT ir WITH tr;
  ITimer \Single, 0.1, ir;
  WaitTime 0.5;
  TPWrite "after "\Num:=x;"#,
        r#"TRAP tr
  x := Down(100);
  TPWrite "trap "\Num:=x;
ENDTRAP
FUNC num Down(num k)
  IF k > 0 THEN
    RETURN Down(k - 1) + 1;
  ENDIF
  RETURN 0;
ENDFUNC"#,
    );
    let report = run_on_a_small_stack(m);
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["trap 100", "after 100"]);
    assert_eq!(traps(&report), [(1, 0.1, 0.1)]);
    assert_eq!(report.cycle_time_s, 0.5);
}

#[test]
fn a_deep_recursion_in_a_trap_routine_ends_with_the_depth_error() {
    // The depth limit counts the trap routine like a call: under main (0)
    // and the trap routine (1), 127 activations of Deeper fit (2 to 128),
    // and the next call is refused with the limit's error, which ends the
    // run (it is no error a handler can take).
    let m = program(
        "VAR intnum ir;\nVAR num x := 0;",
        r#"  CONNECT ir WITH tr;
  ITimer \Single, 0.1, ir;
  WaitTime 0.5;
  TPWrite "not reached";"#,
        r"TRAP tr
  x := Deeper(0);
ENDTRAP
FUNC num Deeper(num k)
  RETURN Deeper(k + 1);
ENDFUNC",
    );
    let report = run_on_a_small_stack(m);
    assert_eq!(
        error_of(&report),
        "call depth exceeded 128 — unbounded recursion?"
    );
    assert!(tp_lines(&report).is_empty(), "{:#?}", report.log);
    assert_eq!(traps(&report), [(1, 0.1, 0.1)]);
    // main's CONNECT, ITimer and WaitTime, the trap routine's assignment
    // and the RETURN of each of the 127 activations of Deeper.
    assert_eq!(report.instructions, 3 + 1 + 127);
}

// ---- IDelete and ITimer ------------------------------------------------------------

#[test]
fn idelete_then_reconnect_works() {
    // Instr p. 255: "The definition of the interrupt is completely erased.
    // To define it again it must first be re-connected to the trap
    // routine."
    let m = program(
        "VAR intnum irEye;",
        r#"  CONNECT irEye WITH trEye;
  ISignalDI diEye, 1, irEye;
  IDelete irEye;
  WaitTime 0.5;
  CONNECT irEye WITH trEye;
  ISignalDI diEye, 1, irEye;
  WaitTime 1;"#,
        "TRAP trEye\n  TPWrite \"intno \"\\Num:=INTNO;\nENDTRAP",
    );
    let report = run(
        &m,
        inputs(&[
            (0.2, "diEye", 1.0),
            (0.7, "diEye", 0.0),
            (0.9, "diEye", 1.0),
        ]),
    );
    assert_clean(&report);
    assert_eq!(traps(&report), [(2, 0.9, 0.9)]);
    assert_eq!(tp_lines(&report), ["intno 2"]);
}

#[test]
fn idelete_of_an_unknown_interrupt_is_a_note() {
    // No error is documented for it (A-M4-U17).
    let m = program(
        "VAR intnum irEye;",
        "  IDelete irEye;\n  IDelete irEye;\n  TPWrite \"on\";",
        "",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["on"]);
    assert_eq!(
        count_lines(
            &report,
            "note: IDelete of an interrupt that is not connected does nothing (no error is \
             documented for it)"
        ),
        1
    );
}

#[test]
fn itimer_single_and_cyclic_timing() {
    // Instr pp. 336-337: with \Single the interrupt occurs once; "If the
    // interrupt occurs cyclically a new computation of time is started from
    // when the interrupt occurs."
    let m = program(
        "VAR intnum irOnce;\nVAR intnum irTick;",
        r#"  CONNECT irOnce WITH trOnce;
  ITimer \Single, 0.25, irOnce;
  CONNECT irTick WITH trTick;
  ITimer 0.5, irTick;
  WaitTime 2.2;"#,
        "TRAP trOnce\n  TPWrite \"once\";\nENDTRAP\nTRAP trTick\n  TPWrite \"tick\";\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(
        traps(&report),
        [
            (1, 0.25, 0.25),
            (2, 0.5, 0.5),
            (2, 1.0, 1.0),
            (2, 1.5, 1.5),
            (2, 2.0, 2.0)
        ]
    );
    assert_eq!(tp_lines(&report), ["once", "tick", "tick", "tick", "tick"]);
    // The timer does not hold the program: it ends after its wait.
    assert_eq!(report.cycle_time_s, 2.2);

    // An IDelete stops the timer.
    let m = program(
        "VAR intnum irTick;",
        "  CONNECT irTick WITH trTick;\n  ITimer 0.5, irTick;\n  WaitTime 1.2;\n  IDelete \
         irTick;\n  WaitTime 1;",
        "TRAP trTick\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.5, 0.5), (1, 1.0, 1.0)]);
}

#[test]
fn itimer_shorter_than_its_least_time_is_refused() {
    // Instr pp. 336-337: "If Single or SingleSafe is set this time may not be
    // less than 0.01 seconds. The corresponding time for cyclical
    // interrupts is 0.1 seconds."
    let refused = |order: &str| {
        let m = program(
            "VAR intnum ir;",
            &format!("  CONNECT ir WITH tr;\n  {order}, ir;"),
            "TRAP tr\nENDTRAP",
        );
        error_of(&run(&m, IoSetup::default()))
    };
    assert_eq!(
        refused("ITimer 0.05"),
        "ITimer Time for a cyclic interrupt may not be less than 0.1 s (got 0.05)"
    );
    assert_eq!(
        refused("ITimer \\Single, 0.005"),
        "ITimer Time with \\Single or \\SingleSafe may not be less than 0.01 s (got 0.005)"
    );
    // The least times themselves are allowed.
    let m = program(
        "VAR intnum ir1;\nVAR intnum ir2;",
        "  CONNECT ir1 WITH tr;\n  ITimer \\Single, 0.01, ir1;\n  CONNECT ir2 WITH tr;\n  \
         ITimer 0.1, ir2;\n  WaitTime 0.15;",
        "TRAP tr\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.01, 0.01), (2, 0.1, 0.1)]);
}

#[test]
fn cyclic_timer_wait_ends_at_the_virtual_time_limit() {
    // A wait that only a cyclic timer keeps from being "wait forever"
    // ends at the run's virtual time limit.
    let m = program(
        "VAR intnum irTick;",
        "  CONNECT irTick WITH trTick;\n  ITimer 1, irTick;\n  WaitDI diNever, 1;",
        "TRAP trTick\nENDTRAP",
    );
    let opts = ExecOptions {
        max_virtual_s: 5.0,
        ..ExecOptions::default()
    };
    let report = execute(&m, &robot(), &opts);
    assert_eq!(error_of(&report), "virtual time limit exceeded (5 s)");
    let starts: Vec<f64> = report.traps.iter().map(|r| r.t_start).collect();
    assert_eq!(starts, [1.0, 2.0, 3.0, 4.0, 5.0]);
}

#[test]
fn interrupts_after_the_program_ended_are_neglected() {
    // CONNECT pp. 163-164: "Interrupts that come or have not been handled when
    // program execution is stopped will be neglected." The program ends
    // with a zoned move still queued; the robot finishes it after the end,
    // and the timer's interrupts on the way neither run a trap routine nor
    // fill the queue.
    let decls = format!("{JOINTS}\nVAR intnum irTick;");
    let m = program(
        &decls,
        "  CONNECT irTick WITH trTick;\n  ITimer 0.1, irTick;\n  MoveAbsJ jA, v100, z50, tool0;",
        "TRAP trTick\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert!(report.traps.is_empty(), "{:#?}", report.traps);
    assert!(
        report.cycle_time_s > 3.5,
        "the last move outlasts 30 timer periods: {}",
        report.cycle_time_s
    );
}

#[test]
fn a_full_interrupt_queue_ends_the_run() {
    // intnum p. 1688: "The maximum number of interrupts, in the queue for
    // execution of trap routine at any one time, is limited to 30." A
    // cyclic timer of 0.1 s while its trap routine waits 4 s.
    let m = program(
        "VAR intnum irTick;",
        "  CONNECT irTick WITH trTick;\n  ITimer 0.1, irTick;\n  WaitTime 10;",
        "TRAP trTick\n  WaitTime 4;\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_eq!(
        error_of(&report),
        "interrupt queue full (30): interrupt 1 at t=3.200 s found no room (a TRAP runs too \
         long, or interrupts come too fast)"
    );
    assert_eq!(count_lines(&report, "interrupt 1 queued"), 30);
}

// ---- Interrupt control: IDisable, IEnable, ISleep, IWatch (M4-b1b) ----------------

#[test]
fn idisable_queues_and_ienable_delivers_fifo() {
    // Instr p. 256 (IDisable): "Interrupts that occur during the time in
    // which an IDisable instruction is in effect are placed in a queue. When
    // interrupts are permitted once more, then the interrupt(s) immediately
    // begin generating, executed in 'first in - first out' order in the
    // queue." Kernel p. 115: the response comes "at the entry of next ...
    // statement", so the queued trap routines run before the statement
    // after IEnable.
    let m = program(
        "VAR intnum irA;\nVAR intnum irB;",
        r#"  CONNECT irA WITH trA;
  CONNECT irB WITH trB;
  ISignalDI diA, 1, irA;
  ISignalDI diB, 1, irB;
  IDisable;
  WaitTime 1;
  TPWrite "enable";
  IEnable;
  TPWrite "after";
  WaitTime 1;"#,
        "TRAP trA\n  TPWrite \"A \"\\Num:=INTNO;\nENDTRAP\nTRAP trB\n  TPWrite \"B \
         \"\\Num:=INTNO;\nENDTRAP",
    );
    let report = run(
        &m,
        inputs(&[
            (0.2, "diB", 1.0),
            (0.4, "diA", 1.0),
            (0.5, "diB", 0.0),
            (0.6, "diB", 1.0),
            (1.2, "diA", 0.0),
            (1.5, "diA", 1.0),
        ]),
    );
    assert_clean(&report);
    assert_eq!(
        tp_lines(&report),
        ["enable", "B 2", "A 1", "B 2", "after", "A 1"]
    );
    assert_eq!(
        traps(&report),
        [(2, 1.0, 1.0), (1, 1.0, 1.0), (2, 1.0, 1.0), (1, 1.5, 1.5)]
    );
    // Each one is logged as queued at its own time, and none after IEnable.
    assert_logged(&report, "interrupt 2 queued (t=0.200 s)");
    assert_logged(&report, "interrupt 1 queued (t=0.400 s)");
    assert_logged(&report, "interrupt 2 queued (t=0.600 s)");
    assert_eq!(count_lines(&report, "queued"), 3, "{:#?}", report.log);
    assert_eq!(report.cycle_time_s, 2.0);
}

#[test]
fn idisable_holds_timer_interrupts_too() {
    // A cyclic timer goes on counting while interrupts are disabled; its
    // occurrences wait in the queue.
    let m = program(
        "VAR intnum irTick;",
        "  CONNECT irTick WITH trTick;\n  ITimer 0.25, irTick;\n  IDisable;\n  WaitTime 0.6;\n  \
         IEnable;\n  WaitTime 0.3;",
        "TRAP trTick\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    let starts: Vec<f64> = report.traps.iter().map(|r| r.t_start).collect();
    assert_eq!(starts, [0.6, 0.6, 0.75]);
    assert_eq!(count_lines(&report, "queued"), 2, "{:#?}", report.log);
}

#[test]
fn ienable_inside_a_trap_does_not_start_the_next_trap_before_the_return() {
    // Kernel p. 116: "Interrupts are always disabled during the evaluation
    // of a trap routine". An IEnable in the running trap routine permits
    // interrupts, but the interrupt that comes meanwhile waits in the queue
    // and its trap routine starts when the running one returns.
    let m = program(
        "VAR intnum irA;\nVAR intnum irB;",
        "  CONNECT irA WITH trA;\n  CONNECT irB WITH trB;\n  ISignalDI diA, 1, irA;\n  \
         ISignalDI diB, 1, irB;\n  WaitTime 2;",
        "TRAP trA\n  IEnable;\n  WaitTime 1;\n  TPWrite \"A done\";\nENDTRAP\nTRAP trB\n  \
         TPWrite \"B\";\nENDTRAP",
    );
    let report = run(&m, inputs(&[(0.2, "diA", 1.0), (0.5, "diB", 1.0)]));
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.2, 1.2), (2, 1.2, 1.2)]);
    assert_eq!(tp_lines(&report), ["A done", "B"]);
    let queued = position(&report, "interrupt 2 queued (t=0.500 s)");
    let returned = position(&report, "TRAP trA returned (t=1.200 s)");
    let next = position(&report, "TRAP trB for interrupt 2 (t=1.200 s)");
    assert!(queued < returned && returned < next, "{:#?}", report.log);
    assert_eq!(report.cycle_time_s, 2.0);
}

#[test]
fn idisable_inside_a_trap_stays_in_force_after_the_return() {
    // A-M4-b1b-2: a trap routine's return does not permit interrupts
    // again; the interrupt that comes after it waits for main's IEnable.
    let m = program(
        "VAR intnum irA;\nVAR intnum irB;",
        "  CONNECT irA WITH trA;\n  CONNECT irB WITH trB;\n  ISignalDI diA, 1, irA;\n  \
         ISignalDI diB, 1, irB;\n  WaitTime 1;\n  TPWrite \"enable\";\n  IEnable;\n  WaitTime \
         1;",
        "TRAP trA\n  IDisable;\nENDTRAP\nTRAP trB\n  TPWrite \"B\";\nENDTRAP",
    );
    let report = run(&m, inputs(&[(0.2, "diA", 1.0), (0.5, "diB", 1.0)]));
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.2, 0.2), (2, 1.0, 1.0)]);
    assert_eq!(tp_lines(&report), ["enable", "B"]);
    assert_logged(&report, "interrupt 2 queued (t=0.500 s)");
    assert_eq!(report.cycle_time_s, 2.0);
}

#[test]
fn isleep_discards_and_iwatch_resumes() {
    // Instr p. 334 (ISleep): "Any generated interrupts of the specified type
    // are discarded without any trap execution until the interrupt has been
    // re-activated by means of the instruction IWatch." p. 342 (IWatch):
    // "Interrupts generated during the time the ISleep instruction was in
    // effect are ignored."
    let m = program(
        "VAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI diEye, 1, irEye;\n  ISleep irEye;\n  WaitTime \
         1;\n  IWatch irEye;\n  WaitTime 1;",
        "TRAP trEye\n  TPWrite \"trap\";\nENDTRAP",
    );
    let report = run(
        &m,
        inputs(&[
            (0.2, "diEye", 1.0),
            (0.4, "diEye", 0.0),
            (1.5, "diEye", 1.0),
        ]),
    );
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 1.5, 1.5)]);
    assert_logged(&report, "interrupt 1 ignored: ISleep (t=0.200 s)");
    assert_eq!(count_lines(&report, "ignored"), 1);
    assert_eq!(count_lines(&report, "queued"), 0);
    assert_eq!(report.cycle_time_s, 2.0);

    // A cyclic timer goes on counting while its interrupt sleeps.
    let m = program(
        "VAR intnum irTick;",
        "  CONNECT irTick WITH trTick;\n  ITimer 0.4, irTick;\n  ISleep irTick;\n  WaitTime \
         1;\n  IWatch irTick;\n  WaitTime 0.5;",
        "TRAP trTick\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(count_lines(&report, "interrupt 1 ignored: ISleep"), 2);
    let starts: Vec<f64> = report.traps.iter().map(|r| r.t_start).collect();
    assert_eq!(starts.len(), 1, "{starts:?}");
    // The third period ends at 0.4 + 0.4 + 0.4 (a sum, compared within a
    // tolerance stated here).
    assert!((starts[0] - 1.2).abs() < 1e-9, "{starts:?}");

    // A-M4-b1b-1: a single timer runs out once; when that falls while its
    // interrupt sleeps, nothing comes after IWatch.
    let m = program(
        "VAR intnum irOnce;",
        "  CONNECT irOnce WITH trOnce;\n  ITimer \\Single, 0.5, irOnce;\n  ISleep irOnce;\n  \
         WaitTime 1;\n  IWatch irOnce;\n  WaitTime 5;",
        "TRAP trOnce\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert!(report.traps.is_empty(), "{:#?}", report.log);
    assert_logged(&report, "interrupt 1 ignored: ISleep (t=0.500 s)");
    assert_eq!(report.cycle_time_s, 6.0);
}

#[test]
fn isleep_on_a_safe_interrupt_raises_err_inoissafe() {
    // Instr pp. 322-324: "A safe interrupt cannot be put in sleep with
    // instruction ISleep"; p. 334: ERR_INOISSAFE "If trying to deactivate a
    // safe interrupt temporarily with ISleep."
    let m = program(
        "VAR intnum irEye;",
        r#"  CONNECT irEye WITH trEye;
  ISignalDI \SingleSafe, diEye, 1, irEye;
  ISleep irEye;
  TPWrite "after";
  WaitTime 1;
ERROR
  IF ERRNO = ERR_INOISSAFE THEN
    TPWrite "safe";
    TRYNEXT;
  ENDIF
  RAISE;"#,
        "TRAP trEye\n  TPWrite \"trap\";\nENDTRAP",
    );
    let report = run(&m, inputs(&[(0.5, "diEye", 1.0)]));
    assert_clean(&report);
    // The interrupt did not go to sleep: its trap routine runs.
    assert_eq!(tp_lines(&report), ["safe", "after", "trap"]);
    assert_eq!(traps(&report), [(1, 0.5, 0.5)]);
    assert_logged(&report, "error ERR_INOISSAFE handled in main (t=0.000 s)");

    // Without a handler the run stops with the error.
    let m = program(
        "VAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI \\SingleSafe, diEye, 1, irEye;\n  ISleep irEye;",
        "TRAP trEye\nENDTRAP",
    );
    assert_eq!(
        error_of(&run(&m, IoSetup::default())),
        "unhandled error ERR_INOISSAFE (a safe interrupt cannot be put to sleep with ISleep)"
    );

    // A plain \Single interrupt can be put to sleep.
    let m = program(
        "VAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI \\Single, diEye, 1, irEye;\n  ISleep irEye;\n  \
         WaitTime 1;",
        "TRAP trEye\nENDTRAP",
    );
    let report = run(&m, inputs(&[(0.5, "diEye", 1.0)]));
    assert_clean(&report);
    assert!(report.traps.is_empty(), "{:#?}", report.traps);
    assert_logged(&report, "interrupt 1 ignored: ISleep (t=0.500 s)");
}

#[test]
fn iwatch_unknown_raises_err_unkino() {
    // Instr p. 342 (IWatch): ERR_UNKINO "The interrupt number is unknown."
    // Here: a variable never connected, and one whose interrupt was
    // deleted.
    let m = program(
        "VAR intnum irX;\nVAR intnum irY;\nVAR num n := 0;",
        r#"  IWatch irX;
  CONNECT irY WITH tr;
  ISignalDI diY, 1, irY;
  IDelete irY;
  IWatch irY;
  ISleep irY;
  TPWrite "caught "\Num:=n;
ERROR
  IF ERRNO = ERR_UNKINO THEN
    n := n + 1;
    TRYNEXT;
  ENDIF
  RAISE;"#,
        "TRAP tr\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["caught 3"]);
    assert_eq!(
        count_lines(&report, "error ERR_UNKINO handled in main"),
        3,
        "{:#?}",
        report.log
    );

    let m = program("VAR intnum irX;", "  IWatch irX;", "");
    assert_eq!(
        error_of(&run(&m, IoSetup::default())),
        "unhandled error ERR_UNKINO (the interrupt number is unknown)"
    );
}

#[test]
fn isleep_on_a_connected_unordered_interrupt_raises_err_unkino() {
    // A-M4-U18: connected, but not ordered by ISignalDI, ISignalDO or ITimer
    // (Instr p. 335: "Interrupts which have neither been ordered nor enabled
    // are not permitted").
    let m = program(
        "VAR intnum irX;",
        r#"  CONNECT irX WITH tr;
  ISleep irX;
  IWatch irX;
  TPWrite "done";
ERROR
  IF ERRNO = ERR_UNKINO THEN
    TPWrite "unknown";
    TRYNEXT;
  ENDIF
  RAISE;"#,
        "TRAP tr\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["unknown", "unknown", "done"]);
}

#[test]
fn queue_overflow_at_30_is_reported() {
    // intnum p. 1688: "The maximum number of interrupts, in the queue for
    // execution of trap routine at any one time, is limited to 30." With
    // interrupts disabled, a cyclic timer of 0.1 s fills the queue in 3 s;
    // the 31st occurrence ends the run.
    let m = program(
        "VAR intnum irTick;",
        "  CONNECT irTick WITH trTick;\n  ITimer 0.1, irTick;\n  IDisable;\n  WaitTime 10;",
        "TRAP trTick\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_eq!(
        error_of(&report),
        "interrupt queue full (30): interrupt 1 at t=3.100 s found no room (a TRAP runs too \
         long, or interrupts come too fast)"
    );
    assert_eq!(count_lines(&report, "interrupt 1 queued"), 30);
    assert!(report.traps.is_empty(), "{:#?}", report.traps);

    // A full queue found after a program output (not an event) ends the run
    // at the next statement, also while interrupts are disabled.
    let m = program(
        "VAR intnum irLamp;",
        r#"  CONNECT irLamp WITH trLamp;
  ISignalDO doLamp, edge, irLamp;
  IDisable;
  FOR i FROM 1 TO 40 DO
    InvertDO doLamp;
  ENDFOR
  TPWrite "never";"#,
        "TRAP trLamp\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_eq!(
        error_of(&report),
        "interrupt queue full (30): interrupt 1 at t=0.000 s found no room (a TRAP runs too \
         long, or interrupts come too fast)"
    );
    assert!(tp_lines(&report).is_empty(), "{:#?}", report.log);
}

#[test]
fn queued_interrupts_at_program_end_are_dropped_with_a_note() {
    // CONNECT pp. 163-164: "Interrupts that come or have not been handled
    // when program execution is stopped will be neglected."
    let m = program(
        "VAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI diEye, edge, irEye;\n  IDisable;\n  WaitTime \
         1;",
        "TRAP trEye\n  TPWrite \"trap\";\nENDTRAP",
    );
    let report = run(&m, inputs(&[(0.2, "diEye", 1.0), (0.4, "diEye", 0.0)]));
    assert_clean(&report);
    assert!(report.traps.is_empty(), "{:#?}", report.traps);
    assert!(tp_lines(&report).is_empty());
    let note = position(
        &report,
        "note: 2 interrupt(s) still waiting for their TRAP when the program ended were dropped \
         (t=1.000 s; interrupts not handled when execution stops are neglected)",
    );
    let end = position(&report, "program ended: cycle time 1.000 s");
    assert!(note < end, "{:#?}", report.log);

    // Nothing queued: no note.
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(count_lines(&report, "were dropped"), 0);
}

#[test]
fn queued_items_survive_isleep() {
    // A-M4-U10: an occurrence already queued when ISleep runs stays queued
    // and starts its trap routine; only what is generated while asleep is
    // discarded. Instr p. 257 (IEnable): "Interrupts disabled by the ISleep
    // instruction are not affected by the IEnable instruction."
    let m = program(
        "VAR intnum irEye;",
        r#"  CONNECT irEye WITH trEye;
  ISignalDI diEye, 1, irEye;
  IDisable;
  WaitTime 0.5;
  ISleep irEye;
  WaitTime 0.5;
  IEnable;
  WaitTime 0.5;"#,
        "TRAP trEye\n  TPWrite \"trap\";\nENDTRAP",
    );
    let report = run(
        &m,
        inputs(&[
            (0.2, "diEye", 1.0),
            (0.3, "diEye", 0.0),
            (0.7, "diEye", 1.0),
            (1.1, "diEye", 0.0),
            (1.2, "diEye", 1.0),
        ]),
    );
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 1.0, 1.0)]);
    assert_logged(&report, "interrupt 1 queued (t=0.200 s)");
    assert_logged(&report, "interrupt 1 ignored: ISleep (t=0.700 s)");
    assert_logged(&report, "interrupt 1 ignored: ISleep (t=1.200 s)");
    assert_eq!(report.cycle_time_s, 1.5);
}

#[test]
fn a22_copy_out_overwrites_a_trap_write_documented() {
    // A22 / A-M4-U15: by-reference arguments are copy-in / copy-out. A trap
    // routine that writes module data the interrupted routine holds as an
    // INOUT argument loses that write when the routine returns: the copy
    // out writes the routine's own copy back. What a controller does here
    // is not known (no source); this test documents OpenStation's
    // behaviour so that a change to it is seen.
    let m = program(
        "VAR num g := 1;\nVAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  ISignalDI diEye, 1, irEye;\n  hold g;\n  TPWrite \"g \
         \"\\Num:=g;",
        "PROC hold(INOUT num v)\n  WaitTime 1;\n  TPWrite \"v \"\\Num:=v;\nENDPROC\nTRAP trEye\n  \
         g := 5;\n  TPWrite \"trap g \"\\Num:=g;\nENDTRAP",
    );
    let report = run(&m, inputs(&[(0.5, "diEye", 1.0)]));
    assert_clean(&report);
    assert_eq!(traps(&report), [(1, 0.5, 0.5)]);
    assert_eq!(tp_lines(&report), ["trap g 5", "v 1", "g 1"]);
}

#[test]
fn isignalai_is_an_honest_not_yet_error() {
    // Instr p. 310 (ISignalAI): "At the interrupt subscription time if
    // specified DeltaValue = 0 and after the interrupt subscription time,
    // the signal is sampled"; no sample period is given.
    let m = program(
        "VAR intnum irA;",
        "  CONNECT irA WITH tr;\n  ISignalAI aiLevel, 1, 5, 1, 0, irA;\n  TPWrite \"never\";",
        "TRAP tr\nENDTRAP",
    );
    let report = run(&m, IoSetup::default());
    assert_eq!(
        error_of(&report),
        "ISignalAI is not supported yet (the analog input is sampled, and the manual gives no \
         sample period); the virtual controller orders interrupts with ISignalDI, ISignalDO \
         and ITimer"
    );
    assert!(tp_lines(&report).is_empty());

    // The rest of the not-yet list.
    for (name, line) in [
        ("ISignalAO", "ISignalAO aoLevel, 1, 5, 1, 0, irA;"),
        ("ISignalGI", "ISignalGI giCount, irA;"),
        ("ISignalGO", "ISignalGO goCount, irA;"),
        ("IError", "IError 1, 2, irA;"),
        ("IPers", "IPers nWatched, irA;"),
        ("IVarValue", "IVarValue \"dev\", 1, nWatched, irA;"),
    ] {
        let m = program(
            "VAR intnum irA;\nPERS num nWatched := 0;",
            &format!("  CONNECT irA WITH tr;\n  {line}"),
            "TRAP tr\nENDTRAP",
        );
        assert_eq!(
            error_of(&run(&m, IoSetup::default())),
            format!(
                "{name} is not supported yet; the virtual controller orders interrupts with \
                 ISignalDI, ISignalDO and ITimer"
            )
        );
    }
}

#[test]
fn isignaldi_on_a_signal_parameter_is_an_honest_not_yet_error() {
    // A signal passed to a routine as a parameter is not modelled.
    let m = program(
        "VAR intnum irEye;",
        "  CONNECT irEye WITH trEye;\n  WaitDI diEye, 0;\n  arm diEye;",
        "PROC arm(signaldi s)\n  ISignalDI s, 1, irEye;\nENDPROC\nTRAP trEye\nENDTRAP",
    );
    assert_eq!(
        error_of(&run(&m, IoSetup::default())),
        "ISignalDI: a signal passed as a routine parameter is not supported yet (name the \
         signal itself in the instruction)"
    );
}

#[test]
fn interrupt_control_runs_are_identical_across_chunkings() {
    // Disabled, asleep and queued interrupts during a move and during
    // waits: the same run however the observer's time is cut.
    let decls = format!("{JOINTS}\nVAR intnum irEye;\nVAR intnum irTick;");
    let body = r#"  MoveAbsJ jA, v1000, fine, tool0;
  CONNECT irEye WITH trEye;
  ISignalDI diEye, edge, irEye;
  CONNECT irTick WITH trTick;
  ITimer 0.2, irTick;
  IDisable;
  MoveAbsJ jB, v500, fine, tool0;
  ISleep irTick;
  IEnable;
  WaitTime 0.5;
  IWatch irTick;
  WaitTime 0.5;
  IDisable;
  WaitTime 0.3;"#;
    let rest = "TRAP trEye\n  SetDO doLamp, 1;\n  WaitTime 0.1;\n  SetDO doLamp, \
                0;\nENDTRAP\nTRAP trTick\n  TPWrite \"tick \"\\Num:=INTNO;\nENDTRAP";
    let m = program(&decls, body, rest);
    let plain = run(&m, IoSetup::default());
    let (m0, m1) = (plain.marks[1].t_start, plain.marks[1].t_end);
    let mid = f64::midpoint(m0, m1);
    let setup = inputs(&[
        (mid, "diEye", 1.0),
        (m1 + 0.2, "diEye", 0.0),
        (m1 + 1.1, "diEye", 1.0),
    ]);
    let opts = opts_with(setup);
    let whole = execute(&m, &robot(), &opts);
    assert_clean(&whole);
    // The run does what the test is about.
    assert!(count_lines(&whole, "queued") >= 2, "{:#?}", whole.log);
    assert!(
        count_lines(&whole, "ignored: ISleep") >= 1,
        "{:#?}",
        whole.log
    );
    assert_eq!(count_lines(&whole, "were dropped"), 1, "{:#?}", whole.log);
    assert!(!whole.traps.is_empty());
    let want_log = whole.exec_log.canonical_text(&m, None);
    for step_us in [1_000, 16_667, 33_333, 0] {
        let stepped = run_in_steps(&m, &opts, step_us);
        let what = format!("steps of {step_us} µs");
        assert_same_report(&stepped, &whole, &what);
        assert_eq!(stepped.traps, whole.traps, "{what}");
        assert_eq!(
            stepped.exec_log.canonical_text(&m, None),
            want_log,
            "{what}"
        );
    }
}

// ---- Determinism ------------------------------------------------------------------

#[test]
fn trap_runs_are_identical_across_chunkings() {
    // Traps during a move, during a wait, queued behind a running trap
    // routine, and from a cyclic timer: the same run however the
    // observer's time is cut.
    let decls = format!("{JOINTS}\nVAR intnum irEye;\nVAR intnum irTick;\nVAR num n := 0;");
    let body = r#"  MoveAbsJ jA, v1000, fine, tool0;
  CONNECT irEye WITH trEye;
  ISignalDI diEye, 1, irEye;
  CONNECT irTick WITH trTick;
  ITimer 0.25, irTick;
  MoveAbsJ jB, v500, fine, tool0;
  WaitTime 0.7;
  IDelete irTick;
  WaitDI diGo, 1;
  SetDO doDone, 1;"#;
    let rest = r#"TRAP trEye
  n := n + 1;
  SetDO doLamp, 1;
  WaitTime 0.3;
  SetDO doLamp, 0;
ENDTRAP
TRAP trTick
  TPWrite "tick "\Num:=INTNO;
ENDTRAP"#;
    let m = program(&decls, body, rest);
    let plain = run(&m, IoSetup::default());
    let (m0, m1) = (plain.marks[1].t_start, plain.marks[1].t_end);
    let mid = f64::midpoint(m0, m1);
    let setup = inputs(&[
        (mid, "diEye", 1.0),
        (mid + 0.05, "diEye", 0.0),
        (mid + 0.1, "diEye", 1.0),
        (m1 + 0.4, "diEye", 0.0),
        (m1 + 0.5, "diEye", 1.0),
        (m1 + 2.0, "diGo", 1.0),
    ]);
    let opts = opts_with(setup);
    let whole = execute(&m, &robot(), &opts);
    assert_clean(&whole);
    // The run does what the test is about.
    assert!(whole.traps.len() >= 5, "{:#?}", whole.traps);
    assert!(count_lines(&whole, "queued") >= 1, "{:#?}", whole.log);
    assert!(whole.traps.iter().any(|r| r.t_start > m0 && r.t_start < m1));
    assert!(whole.trajectory.is_sorted_by(|a, b| a.t <= b.t));
    assert!(whole.io_trace.is_sorted_by(|a, b| a.t <= b.t));
    let want_log = whole.exec_log.canonical_text(&m, None);
    for step_us in [1_000, 16_667, 33_333, 0] {
        let stepped = run_in_steps(&m, &opts, step_us);
        let what = format!("steps of {step_us} µs");
        assert_same_report(&stepped, &whole, &what);
        assert_eq!(stepped.traps, whole.traps, "{what}");
        assert_eq!(
            stepped.exec_log.canonical_text(&m, None),
            want_log,
            "{what}"
        );
    }
    // And twice the same.
    let again = execute(&m, &robot(), &opts);
    assert_same_report(&again, &whole, "a second run");
    assert_eq!(again.exec_log.canonical_text(&m, None), want_log);
}
