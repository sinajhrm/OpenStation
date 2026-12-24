//! The options of the waits and `WaitUntil` (M4-a2b), from RAPID text to a
//! run: `\MaxTime` and what running out of time does (`ERR_WAIT_MAXTIME`
//! for the error handler, `\TimeFlag`, `\ErrorNumber`, `\TimeOutSignal`,
//! `\TimeOutGOSignal` / `\TimeOutGOValue`), conditional arguments, and
//! `WaitUntil` evaluating its condition at poll instants.
//!
//! The rules come from the RAPID instructions manual 3HAC050917-001 rev AC:
//! WaitDI pp. 1036-1041 (WaitDO pp. 1042-1047 has the same text), WaitUntil
//! pp. 1082-1089, and the errnum table p. 1672 for ERR_WAIT_MAXTIME. Times
//! are sums or products of short decimal numbers, so they are asserted
//! exactly where the arithmetic is exact and to 1e-9 s elsewhere.
//!
//! Run: `cargo test -p virtual-controller --test waits`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::golden::assert_same_report;
use kine::model::RobotModel;
use program_ir::ir::ModuleIr;
use rapid_core::diag::Severity;
use virtual_controller::exec::{ExecOptions, RunReport, execute};
use virtual_controller::io::{IoRule, IoSetup, IoSource, SignalDef, SignalKind, Trigger};
use virtual_controller::machine::{Machine, MachineState};

// ---- Helpers -----------------------------------------------------------------

/// Parse, check and lower RAPID text the way a program is built.
fn build(source: &str) -> ModuleIr {
    let parsed = rapid_core::parser::parse_module(source);
    let ast = parsed
        .module
        .unwrap_or_else(|| panic!("does not parse: {:?}", parsed.diagnostics));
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

/// A module `MainModule` whose `main` runs `body` (which may end in an
/// `ERROR` handler), with `decls` before it.
fn program(decls: &str, body: &str) -> ModuleIr {
    build(&format!(
        "MODULE MainModule\n{decls}\nPROC main()\n{body}\nENDPROC\nENDMODULE\n"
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

#[track_caller]
fn assert_near(got: f64, want: f64) {
    assert!((got - want).abs() < 1e-9, "{got} is not {want}");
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

/// The trace as (t, name, value, source).
fn trace(report: &RunReport) -> Vec<(f64, &str, f64, IoSource)> {
    report
        .io_trace
        .iter()
        .map(|e| (e.t, e.name.as_str(), e.value, e.source))
        .collect()
}

/// The reports of a run in steps of the observer's time of `step_us`
/// (1 µs to 50 ms from a fixed xorshift seed when `step_us` is 0).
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

// ---- \MaxTime and the time-out error -------------------------------------------

#[test]
fn waitdi_maxtime_raises_err_wait_maxtime() {
    // p. 1037: "If this time runs out before the condition is met and the
    // TimeFlag argument or ErrorNumber argument is not used then the error
    // handler can be called with the error code ERR_WAIT_MAXTIME."
    let m = program(
        "VAR num caught := 0;",
        r#"  WaitDI diReady, 1 \MaxTime:=0.5;
  TPWrite "after";
ERROR
  IF ERRNO = ERR_WAIT_MAXTIME THEN
    caught := caught + 1;
    TPWrite "caught "\Num:=caught;
    TRYNEXT;
  ENDIF
  RAISE;"#,
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["caught 1", "after"]);
    assert_eq!(report.cycle_time_s, 0.5);
    assert_logged(
        &report,
        "WaitSignal diReady = 1: timed out after 0.5 s, error ERR_WAIT_MAXTIME (t=0.500 s)",
    );
    assert_logged(
        &report,
        "error ERR_WAIT_MAXTIME handled in main (t=0.500 s)",
    );
    // The wait took its time: a mark over it and a hold sample at its end.
    assert_eq!(report.marks.len(), 1);
    assert_eq!((report.marks[0].t_start, report.marks[0].t_end), (0.0, 0.5));
    assert_eq!(report.trajectory.last().map(|s| s.t), Some(0.5));

    // An input before the deadline ends the wait at the input, without an
    // error.
    let report = run(&m, inputs(&[(0.3, "diReady", 1.0)]));
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["after"]);
    assert_eq!(report.cycle_time_s, 0.3);
    assert_eq!(count_lines(&report, "timed out"), 0);
    // An input at the very deadline is in time (the value first).
    let report = run(&m, inputs(&[(0.5, "diReady", 1.0)]));
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["after"]);

    // Without a handler the run ends with the error, at the deadline.
    let m = program("", r"  WaitDO doClamp, 1 \MaxTime:=0.25;");
    let report = run(&m, IoSetup::default());
    assert_eq!(
        error_of(&report),
        "unhandled error ERR_WAIT_MAXTIME (the maximum waiting time ran out)"
    );
    assert_eq!(report.cycle_time_s, 0.25);

    // \MaxTime must be a time.
    let m = program("", r"  WaitDI diReady, 1 \MaxTime:=-1;");
    assert_eq!(
        error_of(&run(&m, IoSetup::default())),
        r"WaitDI/WaitDO \MaxTime must be a time of 0 s or more, got -1"
    );
}

#[test]
fn waitdi_timeflag_true_on_timeout_no_error() {
    // p. 1037: "If this parameter is included in the instruction then it
    // is not considered to be an error if the maximum time runs out."
    let m = program(
        "VAR bool late := FALSE;",
        r#"  WaitDI diReady, 1 \MaxTime:=0.4 \TimeFlag:=late;
  IF late THEN
    TPWrite "late";
  ENDIF
  WaitDI diReady, 1 \MaxTime:=1 \TimeFlag:=late;
  IF NOT late THEN
    TPWrite "in time";
  ENDIF
  late := TRUE;
  WaitDI diReady, 1 \MaxTime:=1 \TimeFlag:=late;
  IF NOT late THEN
    TPWrite "already there";
  ENDIF"#,
    );
    let report = run(&m, inputs(&[(0.6, "diReady", 1.0)]));
    assert_clean(&report);
    // A-M4-U9: the flag is FALSE when the value comes in time, also when
    // it is there at once.
    assert_eq!(tp_lines(&report), ["late", "in time", "already there"]);
    assert_eq!(report.cycle_time_s, 0.6);
    assert_logged(
        &report,
        r"WaitSignal diReady = 1: timed out after 0.4 s, \TimeFlag := TRUE (t=0.400 s)",
    );
    assert_eq!(count_lines(&report, "handled in"), 0);
}

#[test]
fn waitdi_errornumber_wins_over_timeflag() {
    // p. 1037: "If both TimeFlag and ErrorNumber are used, then the
    // TimeFlag is ignored. The boolean variable is not set if the
    // instruction times out." p. 1039: the variable is "set to 0 by the
    // system" before it is used.
    let m = program(
        "VAR bool late := FALSE;\nVAR errnum err := 7;",
        r#"  WaitDI diReady, 1 \MaxTime:=0.2 \TimeFlag:=late \ErrorNumber:=err;
  IF err = ERR_WAIT_MAXTIME THEN
    TPWrite "maxtime";
  ENDIF
  IF NOT late THEN
    TPWrite "flag untouched";
  ENDIF
  late := TRUE;
  err := 7;
  WaitDI diReady, 1 \MaxTime:=1 \TimeFlag:=late \ErrorNumber:=err;
  TPWrite "err="\Num:=err;
  IF late THEN
    TPWrite "flag still untouched";
  ENDIF"#,
    );
    let report = run(&m, inputs(&[(0.5, "diReady", 1.0)]));
    assert_clean(&report);
    assert_eq!(
        tp_lines(&report),
        ["maxtime", "flag untouched", "err=0", "flag still untouched"]
    );
    assert_logged(
        &report,
        r"WaitSignal diReady = 1: timed out after 0.2 s, ERR_WAIT_MAXTIME in \ErrorNumber (t=0.200 s)",
    );
    assert_eq!(count_lines(&report, "handled in"), 0);
    assert_eq!(report.cycle_time_s, 0.5);
}

#[test]
fn waitdi_timeoutsignal_set_on_timeout() {
    // p. 1039: "the signal is set to 0 when entering the Wait instruction.
    // It is set to 1 if the instruction times out after waiting."
    let m = program(
        "VAR bool late := FALSE;",
        r"  WaitDI diReady, 1 \MaxTime:=0.3 \TimeFlag:=late \TimeOutSignal:=doTimeout;
  WaitDI diReady, 1 \MaxTime:=1 \TimeOutSignal:=doTimeout;",
    );
    let setup = IoSetup {
        signals: vec![
            SignalDef::new("diReady", SignalKind::Di),
            SignalDef::new("doTimeout", SignalKind::Do),
        ],
        ..inputs(&[(0.8, "diReady", 1.0)])
    };
    let report = run(&m, setup.clone());
    assert_clean(&report);
    assert_eq!(
        trace(&report),
        [
            (0.0, "doTimeout", 0.0, IoSource::Program),
            (0.3, "doTimeout", 1.0, IoSource::Program),
            (0.3, "doTimeout", 0.0, IoSource::Program),
            (0.8, "diReady", 1.0, IoSource::Rule(1)),
        ]
    );
    assert_eq!(report.cycle_time_s, 0.8);

    // The time-out signal is a digital output (the program writes it).
    let m = program(
        "",
        r"  WaitDI diReady, 1 \MaxTime:=0.3 \TimeOutSignal:=diReady;",
    );
    let error = error_of(&run(&m, setup));
    assert!(
        error
            .starts_with(r"WaitDI/WaitDO \TimeOutSignal cannot use diReady: it is a digital input"),
        "{error}"
    );
}

#[test]
fn timeout_group_signal_takes_its_value_and_its_limits() {
    let setup = IoSetup {
        signals: vec![
            SignalDef::new("diReady", SignalKind::Di),
            SignalDef {
                bits: Some(4),
                initial: 9.0,
                ..SignalDef::new("goCode", SignalKind::Go)
            },
        ],
        ..IoSetup::default()
    };
    // 0 when the wait begins, the value when it times out.
    let m = program(
        "VAR bool late := FALSE;",
        r"  WaitDI diReady, 1 \MaxTime:=0.2 \TimeFlag:=late \TimeOutGOSignal:=goCode \TimeOutGOValue:=5;",
    );
    let report = run(&m, setup.clone());
    assert_clean(&report);
    assert_eq!(
        trace(&report),
        [
            (0.0, "goCode", 0.0, IoSource::Program),
            (0.2, "goCode", 5.0, IoSource::Program),
        ]
    );
    // A value the group cannot hold: ERR_GO_LIM (p. 1039 lists it among
    // the constants of \ErrorNumber), before any wait.
    let m = program(
        "VAR errnum err := 0;",
        r#"  WaitDI diReady, 1 \MaxTime:=0.2 \ErrorNumber:=err \TimeOutGOSignal:=goCode \TimeOutGOValue:=16;
  IF err = ERR_GO_LIM THEN
    TPWrite "go lim";
  ENDIF"#,
    );
    let report = run(&m, setup.clone());
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["go lim"]);
    assert_eq!(report.cycle_time_s, 0.0);
    assert!(report.io_trace.is_empty(), "{:?}", report.io_trace);
    let m = program(
        "",
        r"  WaitDI diReady, 1 \MaxTime:=0.2 \TimeOutGOSignal:=goCode \TimeOutGOValue:=16;",
    );
    assert_eq!(
        error_of(&run(&m, setup.clone())),
        "unhandled error ERR_GO_LIM (the group output value is outside its limits)"
    );
    // The two go together.
    let m = program(
        "",
        r"  WaitDI diReady, 1 \MaxTime:=0.2 \TimeOutGOSignal:=goCode;",
    );
    assert_eq!(
        error_of(&run(&m, setup)),
        r"WaitDI/WaitDO takes \TimeOutGOSignal and \TimeOutGOValue together"
    );
}

#[test]
fn auto_answer_slower_than_maxtime_times_out() {
    // The automatic answer (A30) comes after 0.5 s; a \MaxTime of 0.2 s
    // runs out first, and the answer of the ended wait never comes.
    let m = program(
        "",
        r#"  WaitDI diPart, 1 \MaxTime:=0.2;
  WaitTime 1;
  TPWrite "on";
ERROR
  TPWrite "timed out";
  TRYNEXT;"#,
    );
    let setup = IoSetup {
        auto_answer_s: Some(0.5),
        ..IoSetup::default()
    };
    let report = run(&m, setup.clone());
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["timed out", "on"]);
    assert!(report.io_trace.is_empty(), "{:?}", report.io_trace);
    assert_eq!(report.cycle_time_s, 1.2);
    // A longer \MaxTime: the answer comes in time.
    let m = program("", r"  WaitDI diPart, 1 \MaxTime:=0.8;");
    let report = run(&m, setup);
    assert_clean(&report);
    assert_eq!(trace(&report), [(0.5, "diPart", 1.0, IoSource::Answer)]);
}

#[test]
fn timeoutsignal_without_maxtime_is_refused() {
    // p. 1039: "This argument can only be used if the argument MaxTime is
    // used."
    for (body, option) in [
        (
            r"  WaitDI diReady, 1 \TimeOutSignal:=doTimeout;",
            r"WaitDI/WaitDO \TimeOutSignal",
        ),
        (
            r"  WaitUntil diReady = 1 \TimeOutSignal:=doTimeout;",
            r"WaitUntil \TimeOutSignal",
        ),
        (
            r"  WaitDI diReady, 1 \TimeOutGOSignal:=goCode \TimeOutGOValue:=1;",
            r"WaitDI/WaitDO \TimeOutGOSignal",
        ),
    ] {
        let report = run(&program("", body), inputs(&[(0.1, "diReady", 1.0)]));
        assert_eq!(
            error_of(&report),
            format!(
                r"{option} needs \MaxTime (the signal shows that the maximum waiting time ran out)"
            )
        );
        // Refused before anything happens.
        assert!(report.io_trace.is_empty());
        assert_eq!(report.cycle_time_s, 0.0);
    }
}

#[test]
fn timeflag_without_maxtime_is_ignored() {
    // p. 1037: "This argument is ignored if the MaxTime argument is not
    // included": the flag keeps its value.
    let m = program(
        "VAR bool late := TRUE;",
        r#"  WaitDI diReady, 1 \TimeFlag:=late;
  WaitDI diReady, 1 \TimeFlag:=late;
  IF late THEN
    TPWrite "untouched";
  ENDIF"#,
    );
    let report = run(&m, inputs(&[(0.3, "diReady", 1.0)]));
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["untouched"]);
    assert_eq!(report.cycle_time_s, 0.3);
    assert_eq!(
        count_lines(
            &report,
            r"note: WaitDI/WaitDO \TimeFlag without \MaxTime is ignored"
        ),
        1
    );
}

#[test]
fn conditional_maxtime_follows_the_callers_optional_parameter() {
    // `\MaxTime ? maxT` counts only when the caller passed maxT; a
    // conditional \TimeFlag writes the caller's variable through the
    // parameter.
    let m = build(
        r#"MODULE MainModule
VAR bool late := FALSE;
PROC WaitReady(\num maxT)
  WaitDI diReady, 1 \MaxTime?maxT;
ENDPROC
PROC WaitFlag(\num maxT, \VAR bool flag)
  WaitDI diReady, 1 \MaxTime?maxT \TimeFlag?flag;
ENDPROC
PROC main()
  WaitFlag \maxT:=0.25, \flag:=late;
  IF late THEN
    TPWrite "flag";
  ENDIF
  WaitReady \maxT:=0.5;
  WaitReady;
  TPWrite "ready";
ERROR
  IF ERRNO = ERR_WAIT_MAXTIME THEN
    TPWrite "timed out";
    TRYNEXT;
  ENDIF
  RAISE;
ENDPROC
ENDMODULE
"#,
    );
    let report = run(&m, inputs(&[(2.0, "diReady", 1.0)]));
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["flag", "timed out", "ready"]);
    // 0.25 s with the flag, 0.5 s to the time-out of the first WaitReady,
    // then the second (without \MaxTime) waits for the input at 2 s.
    assert_logged(
        &report,
        "error ERR_WAIT_MAXTIME handled in main (t=0.750 s)",
    );
    assert_eq!(report.cycle_time_s, 2.0);
}

#[test]
fn retry_after_a_timeout_restarts_the_wait_with_a_new_deadline() {
    let m = program(
        "VAR num tries := 0;",
        r#"  WaitDI diReady, 1 \MaxTime:=0.5;
  TPWrite "ready after "\Num:=tries;
ERROR
  tries := tries + 1;
  RETRY;"#,
    );
    // Two time-outs (0.5 s, 1 s), then the third wait gets the input.
    let report = run(&m, inputs(&[(1.2, "diReady", 1.0)]));
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["ready after 2"]);
    assert_logged(
        &report,
        "WaitSignal diReady = 1: timed out after 0.5 s, error ERR_WAIT_MAXTIME (t=0.500 s)",
    );
    assert_logged(
        &report,
        "WaitSignal diReady = 1: timed out after 0.5 s, error ERR_WAIT_MAXTIME (t=1.000 s)",
    );
    assert_eq!(count_lines(&report, "handled in main"), 2);
    let waits: Vec<(f64, f64)> = report.marks.iter().map(|k| (k.t_start, k.t_end)).collect();
    assert_eq!(waits, [(0.0, 0.5), (0.5, 1.0), (1.0, 1.2)]);
    assert_eq!(report.cycle_time_s, 1.2);

    // No input: four retries (the manual's limit, p. 624), then
    // ERR_EXCRTYMAX comes into the same handler, whose RETRY stops the
    // run.
    let report = run(&m, IoSetup::default());
    let error = error_of(&report);
    assert!(
        error.starts_with("more than 4 RETRYs (ERR_EXCRTYMAX)"),
        "{error}"
    );
    assert_eq!(count_lines(&report, "timed out after 0.5 s"), 5);
    assert_logged(&report, "error ERR_EXCRTYMAX handled in main (t=2.500 s)");
}

// ---- WaitUntil -------------------------------------------------------------------

#[test]
fn waituntil_polls_every_0_1_s_by_default() {
    // p. 1085: "If the programmed condition is not met on execution of a
    // WaitUntil instruction then condition is checked again every 100 ms".
    let m = program("", "  WaitUntil diReady = 1;\n  TPWrite \"go\";");
    // An input at 0.25 s is seen at the third poll instant.
    let report = run(&m, inputs(&[(0.25, "diReady", 1.0)]));
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["go"]);
    assert_eq!(report.cycle_time_s, 3.0 * 0.1);
    assert_logged(&report, "WaitUntil: 0.300 s (t=0.300 s)");
    assert_eq!(report.marks.len(), 1);
    assert_eq!(report.marks[0].t_end, 3.0 * 0.1);
    // One at a poll instant is seen then.
    let report = run(&m, inputs(&[(0.2, "diReady", 1.0)]));
    assert_eq!(report.cycle_time_s, 0.2);
    // The instants are counted, not added up: after 101 periods the
    // instant is 101 * 0.1 s, not a sum of 101 times 0.1 s.
    let report = run(&m, inputs(&[(10.05, "diReady", 1.0)]));
    assert_clean(&report);
    let mut summed = 0.0_f64;
    for _ in 0..101 {
        summed += 0.1;
    }
    assert_eq!(report.cycle_time_s, 101.0 * 0.1);
    assert_ne!(report.cycle_time_s, summed, "the instants must not drift");
    // A condition that holds at once takes no time and writes no line.
    let report = run(&m, inputs(&[(0.0, "diReady", 1.0)]));
    assert_clean(&report);
    assert_eq!(report.cycle_time_s, 0.0);
    assert_eq!(count_lines(&report, "WaitUntil:"), 0);
    // The automatic answer never answers a condition. (A name read in a
    // condition is a signal when the signal list or a scripted input
    // names it; a misspelt variable stays an error.)
    let report = run(
        &program(
            "",
            "  WaitUntil diReady = 1 \\MaxTime:=1 \\PollRate:=0.25;\nERROR\n  TRYNEXT;",
        ),
        IoSetup {
            signals: vec![SignalDef::new("diReady", SignalKind::Di)],
            auto_answer_s: Some(0.1),
            ..IoSetup::default()
        },
    );
    assert_clean(&report);
    assert!(report.io_trace.is_empty(), "{:?}", report.io_trace);
    assert_eq!(report.cycle_time_s, 1.0);
}

#[test]
fn waituntil_pollrate_and_maxtime() {
    let m = program(
        "VAR bool late := FALSE;",
        r#"  WaitUntil diReady = 1 \MaxTime:=0.5 \PollRate:=0.04 \TimeFlag:=late;
  IF NOT late THEN
    TPWrite "ready";
  ENDIF
  WaitUntil diOther = 1 \MaxTime:=0.5 \PollRate:=0.04 \TimeFlag:=late;
  IF late THEN
    TPWrite "late";
  ENDIF"#,
    );
    // The input at 0.25 s is seen at 7 * 0.04 s; the second wait (begun
    // there) looks every 0.04 s and once more at its deadline 0.28 + 0.5,
    // which lies between two poll instants.
    let setup = IoSetup {
        signals: vec![
            SignalDef::new("diReady", SignalKind::Di),
            SignalDef::new("diOther", SignalKind::Di),
        ],
        ..inputs(&[(0.25, "diReady", 1.0)])
    };
    let report = run(&m, setup);
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["ready", "late"]);
    let first_end = 7.0 * 0.04;
    assert_near(report.marks[0].t_end, first_end);
    assert_near(report.cycle_time_s, first_end + 0.5);
    assert_eq!(
        count_lines(&report, r"timed out after 0.5 s, \TimeFlag := TRUE"),
        1
    );

    // A condition that becomes true after the last poll instant before the
    // deadline is seen at the deadline: "evaluated once more" there.
    let m = program(
        "VAR bool late := FALSE;",
        r#"  WaitUntil diReady = 1 \MaxTime:=0.5 \PollRate:=0.3 \TimeFlag:=late;
  IF NOT late THEN
    TPWrite "in time";
  ENDIF"#,
    );
    let report = run(&m, inputs(&[(0.45, "diReady", 1.0)]));
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["in time"]);
    assert_eq!(report.cycle_time_s, 0.5);
}

#[test]
fn pollrate_below_0_004_is_refused() {
    // p. 1082-1089: "Min. polling rate value 0.004 s."
    let m = program("", r"  WaitUntil diReady = 1 \PollRate:=0.003;");
    assert_eq!(
        error_of(&run(&m, inputs(&[(0.01, "diReady", 1.0)]))),
        r"WaitUntil \PollRate must be at least 0.004 s, got 0.003"
    );
    // 0.004 s itself is allowed.
    let m = program("", r"  WaitUntil diReady = 1 \PollRate:=0.004;");
    let report = run(&m, inputs(&[(0.01, "diReady", 1.0)]));
    assert_clean(&report);
    assert_eq!(report.cycle_time_s, 3.0 * 0.004);
    // WaitDI has no \PollRate: its change is "not polled".
    let m = program("", r"  WaitDI diReady, 1 \PollRate:=0.01;");
    let error = error_of(&run(&m, inputs(&[(0.01, "diReady", 1.0)])));
    assert!(
        error.starts_with(r"WaitDI/WaitDO has no argument \PollRate"),
        "{error}"
    );
}

#[test]
fn waituntil_errornumber_gets_err_wait_maxtime() {
    // WaitUntil's \ErrorNumber has the same text as WaitDI's
    // (pp. 1084-1085).
    let m = program(
        "VAR errnum err := 5;",
        r#"  WaitUntil diReady = 1 \MaxTime:=0.3 \ErrorNumber:=err;
  IF err = ERR_WAIT_MAXTIME THEN
    TPWrite "maxtime";
  ENDIF
  WaitUntil diReady = 1 \MaxTime:=0.3 \ErrorNumber:=err;
  TPWrite "err="\Num:=err;"#,
    );
    let report = run(&m, inputs(&[(0.45, "diReady", 1.0)]));
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["maxtime", "err=0"]);
    assert_logged(
        &report,
        r"WaitUntil: timed out after 0.3 s, ERR_WAIT_MAXTIME in \ErrorNumber (t=0.300 s)",
    );
    // The second wait began at 0.3 s and looks at 0.4 s and 0.5 s.
    assert_near(report.cycle_time_s, 0.5);
    assert_eq!(count_lines(&report, "handled in"), 0);
}

#[test]
fn waituntil_cond_error_goes_to_the_handler_not_errornumber() {
    // p. 1085: errors in the condition "must be handled in an error
    // handler. It can not be handled with use of the ErrorNumber optional
    // argument." Here the condition fails at its second evaluation, the
    // first poll instant.
    let m = build(
        r#"MODULE MainModule
VAR num zero := 0;
VAR num n := 0;
VAR errnum err := 5;
FUNC bool Check()
  n := n + 1;
  IF n >= 2 THEN
    RETURN 1 / zero > 0;
  ENDIF
  RETURN FALSE;
ENDFUNC
PROC main()
  WaitUntil Check() \MaxTime:=1 \ErrorNumber:=err;
  TPWrite "next";
ERROR
  IF ERRNO = ERR_DIVZERO THEN
    TPWrite "divzero, err="\Num:=err;
    TRYNEXT;
  ENDIF
  RAISE;
ENDPROC
ENDMODULE
"#,
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    // TRYNEXT goes on after the wait.
    assert_eq!(tp_lines(&report), ["divzero, err=0", "next"]);
    assert_logged(&report, "error ERR_DIVZERO handled in main (t=0.100 s)");
    assert_eq!(count_lines(&report, "timed out"), 0);
    assert_near(report.cycle_time_s, 0.1);
}

#[test]
fn a_waituntil_that_polls_forever_ends_at_the_time_limit() {
    let m = program("", "  WaitUntil diNever = 1;");
    let opts = ExecOptions {
        max_virtual_s: 2.0,
        ..opts_with(IoSetup {
            signals: vec![SignalDef::new("diNever", SignalKind::Di)],
            ..IoSetup::default()
        })
    };
    let report = execute(&m, &robot(), &opts);
    assert_eq!(error_of(&report), "virtual time limit exceeded (2 s)");
    // The last look was at the last poll instant within the limit.
    assert_near(report.cycle_time_s, 2.0);
}

#[test]
fn a_stop_during_a_long_waituntil_ends_it_at_a_poll_instant() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let m = program("", "  WaitUntil diReady = 1;");
    let stop = Arc::new(AtomicBool::new(false));
    let opts = ExecOptions {
        stop: Some(Arc::clone(&stop)),
        ..opts_with(IoSetup {
            signals: vec![SignalDef::new("diReady", SignalKind::Di)],
            ..IoSetup::default()
        })
    };
    let mut machine = Machine::new(Arc::new(m), Arc::new(robot()), opts);
    machine.advance_to_us(1_000_000);
    assert_eq!(*machine.state(), MachineState::Running);
    stop.store(true, Ordering::Relaxed);
    machine.advance_to_us(1_050_000);
    assert_eq!(
        *machine.state(),
        MachineState::Running,
        "no poll instant before 1.1 s"
    );
    machine.advance_to_us(2_000_000);
    let MachineState::Ended { error: Some(error) } = machine.state().clone() else {
        panic!("the run must have stopped: {:?}", machine.state());
    };
    assert_eq!(error.message, "stopped");
    assert_near(machine.into_report().cycle_time_s, 1.1);
}

#[test]
fn display_options_are_noted_once_and_inpos_holds() {
    let m = program(
        "CONST jointtarget jA := [[30,10,0,0,40,0],[9E9,9E9,9E9,9E9,9E9,9E9]];",
        r#"  WaitDI diReady, 1 \Visualize \Header:="Waiting" \UIActiveSignal:=doUi;
  WaitUntil diReady = 1 \Visualize \Message:="Still waiting";
  MoveAbsJ jA, v1000, z50, tool0;
  WaitUntil \InPos, diReady = 1;
  WaitTime \InPos, 0.1;"#,
    );
    let report = run(&m, inputs(&[(0.2, "diReady", 1.0)]));
    assert_clean(&report);
    assert_eq!(
        count_lines(&report, "note: the display options of the waits"),
        1
    );
    // A-M4-U19: \UIActiveSignal is not driven.
    assert!(report.io_trace.iter().all(|e| e.name != "doUi"));
    // \InPos is no "ignored" option: the robot stands still at the waits.
    assert_eq!(count_lines(&report, "ignored"), 0, "{:#?}", report.log);
    // Marks: the WaitDI (0 to 0.2 s), the move, the WaitTime; the
    // WaitUntil after the move holds at once, when the robot has arrived,
    // and the WaitTime starts there.
    assert_eq!(report.marks.len(), 3, "{:?}", report.marks);
    let (mov, wait) = (report.marks[1], report.marks[2]);
    assert!(mov.t_start == 0.2 && mov.t_end > 0.3, "{mov:?}");
    assert_eq!(wait.t_start, mov.t_end);
    assert_near(report.cycle_time_s, mov.t_end + 0.1);
}

// ---- Determinism -----------------------------------------------------------------

#[test]
fn timed_out_wait_is_identical_across_chunkings() {
    let m = program(
        "CONST jointtarget jA := [[30,10,0,0,40,0],[9E9,9E9,9E9,9E9,9E9,9E9]];\n\
         VAR num tries := 0;\nVAR bool late := FALSE;",
        r#"  SetDO doTorch, 1;
  WaitDI diArcOk, 1 \MaxTime:=0.35 \TimeOutSignal:=doTimeout;
  MoveAbsJ jA, v1000, fine, tool0;
  WaitUntil diReady = 1 \MaxTime:=0.5 \PollRate:=0.07 \TimeFlag:=late;
  WaitUntil diReady = 1 \PollRate:=0.03;
  TPWrite "tries="\Num:=tries;
ERROR
  tries := tries + 1;
  RETRY;"#,
    );
    let opts = opts_with(inputs(&[(0.9, "diArcOk", 1.0), (5.0, "diReady", 1.0)]));
    let whole = execute(&m, &robot(), &opts);
    assert_clean(&whole);
    // Two time-outs of the WaitDI (0.35 s, 0.7 s), the input at 0.9 s; the
    // first WaitUntil times out after the move, the second sees the input
    // at a poll instant.
    assert_eq!(tp_lines(&whole), ["tries=2"]);
    assert_eq!(count_lines(&whole, "timed out"), 3, "{:#?}", whole.log);
    assert!(whole.cycle_time_s >= 5.0 && whole.cycle_time_s < 5.03);
    let canonical = whole.exec_log.canonical_text(&m, None);
    for step_us in [1_000, 16_667, 33_333, 0] {
        let stepped = run_in_steps(&m, &opts, step_us);
        assert_same_report(&stepped, &whole, &format!("in steps of {step_us} µs"));
        assert_eq!(stepped.io_trace, whole.io_trace);
        assert_eq!(stepped.exec_log.canonical_text(&m, None), canonical);
    }
}
