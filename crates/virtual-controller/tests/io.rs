//! Simulated I/O on the resumable machine (M4-a2a), from RAPID text to a
//! run: the signal list, scripted inputs, outputs (`Set`, `SetDO`,
//! `PulseDO`, `SetAO`, `SetGO`), signal reads, and waits and the robot's
//! paths as blocked states, with the clock moving from one event to the
//! next.
//!
//! The programs go through the frontend (parse, check, lower) the way a
//! program is built, so they also prove that the I/O instructions arrive
//! at the engine in the shape it reads. Times are asserted exactly where
//! the run has no motion (they are sums of decimal numbers).
//!
//! Run: `cargo test -p virtual-controller --test io`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::golden::{assert_same_report, compare, golden_dir, report_text};
use kine::model::RobotModel;
use program_ir::ir::ModuleIr;
use rapid_core::diag::Severity;
use virtual_controller::exec::{ExecOptions, IoEvent, RunReport, execute};
use virtual_controller::execlog::LogKind;
use virtual_controller::io::{
    IoRule, IoSetup, IoSource, Occurrence, SignalDef, SignalKind, Trigger, UnknownSignals,
};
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

/// A module `MainModule` whose `main` runs `body`, with `decls` before it.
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

fn sig(name: &str, kind: SignalKind) -> SignalDef {
    SignalDef::new(name, kind)
}

fn listed(signals: Vec<SignalDef>, rules: Vec<IoRule>) -> IoSetup {
    IoSetup {
        signals,
        rules,
        ..IoSetup::default()
    }
}

fn at(id: u32, t: f64, signal: &str, value: f64) -> IoRule {
    IoRule {
        id,
        trigger: Trigger::At { t },
        signal: signal.to_owned(),
        value,
    }
}

fn when(
    id: u32,
    watch: &str,
    becomes: f64,
    after_s: f64,
    occurrence: Occurrence,
    signal: &str,
    value: f64,
) -> IoRule {
    IoRule {
        id,
        trigger: Trigger::When {
            signal: watch.to_owned(),
            becomes,
            after_s,
            occurrence,
        },
        signal: signal.to_owned(),
        value,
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

/// The trace as (t, name, value, source).
fn trace(report: &RunReport) -> Vec<(f64, &str, f64, IoSource)> {
    report
        .io_trace
        .iter()
        .map(|e| (e.t, e.name.as_str(), e.value, e.source))
        .collect()
}

fn tp_lines(report: &RunReport) -> Vec<&str> {
    report
        .log
        .iter()
        .filter_map(|l| l.strip_prefix("TPWrite: "))
        .collect()
}

fn notes_containing(report: &RunReport, part: &str) -> usize {
    report
        .log
        .iter()
        .filter(|l| l.starts_with("note:") && l.contains(part))
        .count()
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

// ---- A busy program: motion, waits, rules, delayed outputs, pulses --------

const JOINTS: &str = "CONST jointtarget jA := [[30,10,0,0,40,0],[9E9,9E9,9E9,9E9,9E9,9E9]];\n\
                      CONST jointtarget jB := [[-20,0,10,0,30,0],[9E9,9E9,9E9,9E9,9E9,9E9]];";

fn busy_program() -> ModuleIr {
    program(
        JOINTS,
        "  SetDO doTorch, 1;\n\
           WaitDI diArcOk, 1;\n\
           SetDO \\SDelay:=0.25, doLamp, 1;\n\
           MoveAbsJ jA, v1000, fine, tool0;\n\
           PulseDO \\PLength:=0.4, doHorn;\n\
           WaitTime 0.1;\n\
           SetDO doTorch, 0;\n\
           MoveAbsJ jB, v1000, fine, tool0;\n\
           WaitDI diReady, 1;\n\
           TPWrite \"done\";",
    )
}

fn busy_setup() -> IoSetup {
    listed(
        vec![
            sig("doTorch", SignalKind::Do),
            sig("doLamp", SignalKind::Do),
            sig("doHorn", SignalKind::Do),
            sig("diArcOk", SignalKind::Di),
            sig("diReady", SignalKind::Di),
            sig("diEye", SignalKind::Di),
        ],
        vec![
            when(1, "doTorch", 1.0, 0.2, Occurrence::Every, "diArcOk", 1.0),
            when(2, "doTorch", 0.0, 0.0, Occurrence::Every, "diArcOk", 0.0),
            at(3, 0.7, "diEye", 1.0),
            at(4, 0.75, "diEye", 0.0),
            at(5, 2.5, "diReady", 1.0),
        ],
    )
}

// ---- The signal list ---------------------------------------------------------

#[test]
fn signal_list_rejects_unknown_names() {
    let m = program("", "  SetDO doLamp, 1;\n  SetDO doTypo, 1;");
    let setup = IoSetup {
        unknown: UnknownSignals::Refuse,
        ..listed(vec![sig("doLamp", SignalKind::Do)], Vec::new())
    };
    let report = run(&m, setup);
    let error = error_of(&report);
    assert!(
        error.starts_with("signal doTypo is not in the signal list"),
        "{error}"
    );
    // The listed one ran first.
    assert_eq!(trace(&report), [(0.0, "doLamp", 1.0, IoSource::Program)]);

    // A rule on a name outside a list that refuses is refused before the
    // run starts.
    let setup = IoSetup {
        unknown: UnknownSignals::Refuse,
        ..listed(
            vec![sig("doLamp", SignalKind::Do)],
            vec![at(1, 0.0, "diGhost", 1.0)],
        )
    };
    let error = error_of(&run(&m, setup));
    assert!(
        error.starts_with("the I/O setup cannot be used:"),
        "{error}"
    );
    assert!(
        error.contains("diGhost, which is not in the signal list"),
        "{error}"
    );
}

#[test]
fn permissive_mode_accepts_any_name_once_noted() {
    let m = program("", "  Set doExtra;\n  Reset doExtra;\n  Set doLamp;");
    let report = run(&m, listed(vec![sig("doLamp", SignalKind::Do)], Vec::new()));
    assert_clean(&report);
    assert_eq!(
        notes_containing(&report, "not in the signal list"),
        1,
        "{:#?}",
        report.log
    );
    assert!(
        report.log.contains(
            &"note: signal doExtra is not in the signal list: taken as a digital signal starting \
          at 0"
                .to_owned()
        )
    );
    assert_eq!(report.io_trace.len(), 3);
    // Without any list every name is a signal, and nothing is noted.
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(notes_containing(&report, "signal list"), 0);
}

#[test]
fn backup_mode_accepts_unknown_names_with_one_note() {
    // A backup's list comes from its EIO.cfg; a program that waits on a
    // signal the list does not have keeps running (A-M4-U20), and the
    // automatic answer still answers it.
    let m = program(
        "",
        "  SetDO doTorch, 1;\n  WaitDI diMissing, 1;\n  WaitDI diMissing, 1;\n  SetDO doTorch, 0;",
    );
    let setup = IoSetup {
        auto_answer_s: Some(0.5),
        ..listed(vec![sig("doTorch", SignalKind::Do)], Vec::new())
    };
    let report = run(&m, setup);
    assert_clean(&report);
    assert_eq!(
        notes_containing(&report, "diMissing is not in the signal list"),
        1
    );
    assert_eq!(
        trace(&report),
        [
            (0.0, "doTorch", 1.0, IoSource::Program),
            (0.5, "diMissing", 1.0, IoSource::Answer),
            (0.5, "doTorch", 0.0, IoSource::Program),
        ]
    );
    assert!(report.io_trace[1].simulated);
}

#[test]
fn program_cannot_write_an_input() {
    let setup = || listed(vec![sig("diPart", SignalKind::Di)], Vec::new());
    for (body, op) in [
        ("  Set diPart;", "Set/Reset"),
        ("  SetDO diPart, 1;", "SetDO"),
        ("  PulseDO diPart;", "PulseDO"),
        ("  InvertDO diPart;", "InvertDO"),
    ] {
        let report = run(&program("", body), setup());
        let error = error_of(&report);
        assert_eq!(
            error,
            format!(
                "{op} cannot use diPart: it is a digital input (signaldi), and a program cannot \
                 write an input; {op} takes a digital output (signaldo)"
            )
        );
        assert!(report.io_trace.is_empty());
    }
    // SetAO on a group output names the kinds.
    let report = run(
        &program("", "  SetAO goCode, 2;"),
        listed(vec![sig("goCode", SignalKind::Go)], Vec::new()),
    );
    assert_eq!(
        error_of(&report),
        "SetAO cannot use goCode: it is a group output (signalgo); SetAO takes an analog output \
         (signalao)"
    );
}

// ---- Reading signals --------------------------------------------------------

#[test]
fn di_reads_in_if_and_assignment() {
    let m = program(
        "VAR num n := 0;",
        "  n := diPart;\n\
           TPWrite \"n=\"\\Num:=n;\n\
           WaitTime 1;\n\
           IF diPart = 1 THEN\n    TPWrite \"part\";\n  ELSE\n    TPWrite \"none\";\n  ENDIF\n\
           n := diPart + 10;\n\
           TPWrite \"n=\"\\Num:=n;",
    );
    let report = run(
        &m,
        listed(
            vec![sig("diPart", SignalKind::Di)],
            vec![at(1, 0.5, "diPart", 1.0)],
        ),
    );
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["n=0", "part", "n=11"]);
    assert_eq!(trace(&report), [(0.5, "diPart", 1.0, IoSource::Rule(1))]);
    assert!(
        report
            .log
            .contains(&"Input diPart := 1 (rule 1, t=0.500 s)".to_owned())
    );
}

#[test]
fn signal_read_before_any_signal_instruction_is_known() {
    // diStart is read before anything writes it, and no list names it:
    // the walk over the program finds it in the WaitDI further down.
    let m = program(
        "",
        "  IF diStart = 0 THEN\n    TPWrite \"not yet\";\n  ENDIF\n  WaitDI diStart, 1;",
    );
    let report = run(&m, listed(Vec::new(), vec![at(1, 0.25, "diStart", 1.0)]));
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["not yet"]);
    assert_eq!(report.cycle_time_s, 0.25);
}

#[test]
fn misspelt_variable_is_still_an_unknown_name_error() {
    // diStart is a signal (it is waited on); diStrat is no signal and no
    // data: reading it is the honest unknown-name error, never a 0.
    let m = program(
        "",
        "  WaitDI diStart, 0;\n  IF diStrat = 1 THEN\n    TPWrite \"x\";\n  ENDIF",
    );
    let error = error_of(&run(&m, IoSetup::default()));
    assert!(error.starts_with("unknown name 'diStrat'"), "{error}");
}

#[test]
fn predefined_data_wins_over_a_signal_of_the_same_name() {
    // A signal named `high` (a dionum constant, value 1): in an
    // expression the name is the constant, and the run says so once.
    let m = program("VAR num n := 0;", "  n := high;\n  TPWrite \"n=\"\\Num:=n;");
    let report = run(&m, listed(vec![sig("high", SignalKind::Di)], Vec::new()));
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["n=1"]);
    assert_eq!(
        notes_containing(&report, "signal high has the name of predefined data"),
        1
    );
}

#[test]
fn dinput_and_doutput_return_values() {
    let m = program(
        "VAR num a := 0;\nVAR num b := 0;\nVAR num c := 0;",
        "  a := DInput(diPart);\n\
           SetDO doLamp, 1;\n\
           b := DOutput(doLamp);\n\
           SetAO aoSpeed, 2.5;\n\
           SetGO goCode, 9;\n\
           c := AOutput(aoSpeed) + GOutput(goCode) + AInput(aiTemp) + GInput(giCount);\n\
           TPWrite \"a=\"\\Num:=a;\n\
           TPWrite \"b=\"\\Num:=b;\n\
           TPWrite \"c=\"\\Num:=c;\n\
           c := DInput(doLamp);",
    );
    let setup = listed(
        vec![
            SignalDef {
                initial: 1.0,
                ..sig("diPart", SignalKind::Di)
            },
            sig("doLamp", SignalKind::Do),
            sig("aoSpeed", SignalKind::Ao),
            sig("goCode", SignalKind::Go),
            SignalDef {
                initial: 20.5,
                ..sig("aiTemp", SignalKind::Ai)
            },
            SignalDef {
                initial: 3.0,
                ..sig("giCount", SignalKind::Gi)
            },
        ],
        Vec::new(),
    );
    let report = run(&m, setup);
    assert_eq!(tp_lines(&report), ["a=1", "b=1", "c=35"]);
    // DInput reads digital inputs only.
    assert_eq!(
        error_of(&report),
        "DInput cannot use doLamp: it is a digital output (signaldo); DInput takes a digital \
         input (signaldi)"
    );
}

#[test]
fn aliasio_signal_variable_is_an_honest_error() {
    let m = program("VAR signaldo sigOut;", "  SetDO sigOut, 1;");
    let error = error_of(&run(&m, IoSetup::default()));
    assert_eq!(
        error,
        "SetDO: signals declared in RAPID (AliasIO) are not supported yet"
    );
}

// ---- Outputs ---------------------------------------------------------------

#[test]
fn setdo_sdelay_changes_later_and_execution_continues() {
    let m = program(
        "",
        "  SetDO \\SDelay:=0.5, doLamp, 1;\n  TPWrite \"right away\";\n  WaitTime 1;",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(trace(&report), [(0.5, "doLamp", 1.0, IoSource::Delayed)]);
    let lines: Vec<&str> = report.log.iter().map(String::as_str).collect();
    assert_eq!(
        lines,
        [
            "program started: main",
            "SetDO doLamp := 1 in 0.500 s (t=0.000 s)",
            "TPWrite: right away",
            "Set doLamp := 1 (delayed, t=0.500 s)",
            "WaitTime 1 s (t=1.000 s)",
            "program ended: cycle time 1.000 s",
        ]
    );
    // Any value but 0 is 1 (p. 708).
    let m = program("", "  SetDO doLamp, 7;");
    assert_eq!(
        trace(&run(&m, IoSetup::default())),
        [(0.0, "doLamp", 1.0, IoSource::Program)]
    );
}

#[test]
fn second_setdo_cancels_a_pending_delay() {
    let m = program(
        "",
        "  SetDO \\SDelay:=0.5, doLamp, 1;\n  WaitTime 0.2;\n  SetDO doLamp, 0;\n  WaitTime 1;",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    // The delayed 1 never comes; the plain 0 is the only change.
    assert_eq!(trace(&report), [(0.2, "doLamp", 0.0, IoSource::Program)]);
    // A second delayed SetDO replaces the first one's change.
    let m = program(
        "",
        "  SetDO \\SDelay:=0.5, doLamp, 1;\n  SetDO \\SDelay:=0.8, doLamp, 1;\n  WaitTime 1;",
    );
    assert_eq!(
        trace(&run(&m, IoSetup::default())),
        [(0.8, "doLamp", 1.0, IoSource::Delayed)]
    );
    // Reset is not a SetDO: the delayed change still comes (A-M4-U6).
    let m = program(
        "",
        "  SetDO \\SDelay:=0.5, doLamp, 1;\n  Reset doLamp;\n  WaitTime 1;",
    );
    assert_eq!(
        trace(&run(&m, IoSetup::default())),
        [
            (0.0, "doLamp", 0.0, IoSource::Program),
            (0.5, "doLamp", 1.0, IoSource::Delayed),
        ]
    );
}

#[test]
fn setdo_sdelay_over_2000_raises_err_argvalerr() {
    let m = build(
        "MODULE MainModule\n\
         PROC main()\n  SetDO \\SDelay:=2001, doLamp, 1;\n  TPWrite \"after\";\n\
         ERROR\n  IF ERRNO = ERR_ARGVALERR THEN\n    TPWrite \"argvalerr\";\n    TRYNEXT;\n  ENDIF\n\
         ENDPROC\nENDMODULE\n",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(tp_lines(&report), ["argvalerr", "after"]);
    assert!(report.io_trace.is_empty());
    assert!(
        report
            .log
            .iter()
            .any(|l| l.starts_with("error ERR_ARGVALERR handled in main"))
    );
    // Exactly 2000 s is allowed.
    let m = program("", "  SetDO \\SDelay:=2000, doLamp, 1;");
    assert_clean(&run(&m, IoSetup::default()));
}

#[test]
fn pulsedo_default_length_is_0_2_s() {
    let m = program("", "  PulseDO doHorn;\n  WaitTime 1;");
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(
        trace(&report),
        [
            (0.0, "doHorn", 1.0, IoSource::Pulse),
            (0.2, "doHorn", 0.0, IoSource::Pulse),
        ]
    );
    let m = program("", "  PulseDO \\PLength:=0.35, doHorn;\n  WaitTime 1;");
    assert_eq!(trace(&run(&m, IoSetup::default()))[1].0, 0.35);
    let m = program("", "  PulseDO \\PLength:=0.0005, doHorn;");
    let error = error_of(&run(&m, IoSetup::default()));
    assert!(
        error.starts_with("PulseDO \\PLength must be from 0.001 s to 2000 s"),
        "{error}"
    );
}

#[test]
fn pulsedo_high_on_a_high_signal_ends_low() {
    let m = program(
        "",
        "  SetDO doHorn, 1;\n  PulseDO \\High, \\PLength:=0.3, doHorn;\n  WaitTime 1;",
    );
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    // No edge at the start (already 1), back to 0 after the length.
    assert_eq!(
        trace(&report),
        [
            (0.0, "doHorn", 1.0, IoSource::Program),
            (0.3, "doHorn", 0.0, IoSource::Pulse),
        ]
    );
    assert!(
        report
            .log
            .contains(&"PulseDO doHorn: already 1, back to 0 in 0.3 s (t=0.000 s)".to_owned())
    );
    // A Set during the pulse cancels its end (A-M4-U5).
    let m = program(
        "",
        "  PulseDO \\PLength:=0.5, doHorn;\n  WaitTime 0.1;\n  Set doHorn;\n  WaitTime 1;",
    );
    assert_eq!(
        trace(&run(&m, IoSetup::default())),
        [
            (0.0, "doHorn", 1.0, IoSource::Pulse),
            (0.1, "doHorn", 1.0, IoSource::Program),
        ]
    );
}

#[test]
fn output_changes_after_the_end_of_the_run_are_noted() {
    // The pulse ends 0.2 s after the last instruction: the run is over by
    // then, and the log says the change is not in the trace.
    let m = program("", "  PulseDO doHorn;");
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    assert_eq!(trace(&report), [(0.0, "doHorn", 1.0, IoSource::Pulse)]);
    assert_eq!(report.cycle_time_s, 0.0);
    assert_eq!(
        notes_containing(&report, "1 output change(s) the program ordered for later"),
        1
    );
    // A pulse that ends inside the run leaves no such note.
    let m = program("", "  PulseDO doHorn;\n  WaitTime 0.5;");
    assert_eq!(
        notes_containing(&run(&m, IoSetup::default()), "output change"),
        0
    );
}

#[test]
fn pulsedo_without_high_on_a_high_signal_is_an_honest_error() {
    let m = program("", "  Set doHorn;\n  PulseDO doHorn;");
    let error = error_of(&run(&m, IoSetup::default()));
    assert_eq!(
        error,
        "PulseDO on a signal that is already 1 (doHorn) needs \\High here (the manual's figure \
         is not modelled)"
    );
}

#[test]
fn setgo_outside_bits_raises_err_go_lim() {
    let source = |value: &str| {
        build(&format!(
            "MODULE MainModule\n\
             PROC main()\n  SetGO goCode, {value};\n  TPWrite \"set\";\n\
             ERROR\n  IF ERRNO = ERR_GO_LIM THEN\n    TPWrite \"go_lim\";\n    TRYNEXT;\n  ENDIF\n\
             ENDPROC\nENDMODULE\n"
        ))
    };
    let setup = || {
        listed(
            vec![SignalDef {
                bits: Some(4),
                ..sig("goCode", SignalKind::Go)
            }],
            Vec::new(),
        )
    };
    let ok = run(&source("15"), setup());
    assert_eq!(tp_lines(&ok), ["set"]);
    assert_eq!(trace(&ok), [(0.0, "goCode", 15.0, IoSource::Program)]);
    for bad in ["16", "-1", "2.5"] {
        let report = run(&source(bad), setup());
        assert_clean(&report);
        assert_eq!(tp_lines(&report), ["go_lim", "set"], "{bad}");
        assert!(report.io_trace.is_empty(), "{bad}");
    }
    // Without a width a group has 23 bits.
    let wide = listed(vec![sig("goCode", SignalKind::Go)], Vec::new());
    assert_eq!(tp_lines(&run(&source("8388607"), wide.clone())), ["set"]);
    assert_eq!(tp_lines(&run(&source("8388608"), wide)), ["go_lim", "set"]);
}

#[test]
fn setao_outside_limits_raises_err_ao_lim() {
    let source = |value: &str| {
        build(&format!(
            "MODULE MainModule\n\
             PROC main()\n  SetAO aoSpeed, {value};\n  TPWrite \"set\";\n\
             ERROR\n  IF ERRNO = ERR_AO_LIM THEN\n    TPWrite \"ao_lim\";\n    TRYNEXT;\n  ENDIF\n\
             ENDPROC\nENDMODULE\n"
        ))
    };
    let setup = || {
        listed(
            vec![SignalDef {
                min: Some(0.0),
                max: Some(10.0),
                ..sig("aoSpeed", SignalKind::Ao)
            }],
            Vec::new(),
        )
    };
    assert_eq!(tp_lines(&run(&source("10"), setup())), ["set"]);
    assert_eq!(tp_lines(&run(&source("10.5"), setup())), ["ao_lim", "set"]);
    assert_eq!(tp_lines(&run(&source("-0.1"), setup())), ["ao_lim", "set"]);
}

#[test]
fn errwrite_logs_its_number_and_break_goes_on() {
    let mut m = program(
        "",
        "  ErrWrite \"Gripper\", \"no part\" \\RL2:=\"check\";\n\
           ErrWrite \\W, \"Low air\", \"5 bar\";\n\
           ErrWrite \\I, \"Cycle\", \"done\";",
    );
    // `Break` is put in as IR: the frontend's default target reads BREAK
    // as the loop statement of RobotWare 7, while RobotWare 6 has the
    // instruction (it says so itself).
    m.routines[0]
        .body
        .instrs
        .insert(2, common::sys_call("Break", Vec::new()));
    let report = run(&m, IoSetup::default());
    assert_clean(&report);
    let lines: Vec<&str> = report
        .log
        .iter()
        .map(String::as_str)
        .filter(|l| l.starts_with("ErrWrite") || l.starts_with("Break"))
        .collect();
    assert_eq!(
        lines,
        [
            "ErrWrite 80001: Gripper: no part check",
            "ErrWrite 80002: Low air: 5 bar",
            "Break (t=0.000 s)",
            "ErrWrite 80003: Cycle: done",
        ]
    );
}

// ---- Scripted inputs -----------------------------------------------------

#[test]
fn at_rule_sets_an_input_at_its_time() {
    let m = program("", "  WaitTime 2;");
    let report = run(
        &m,
        listed(
            vec![sig("diReady", SignalKind::Di)],
            vec![at(7, 1.25, "diReady", 1.0), at(8, 1.5, "diReady", 1.0)],
        ),
    );
    assert_clean(&report);
    // The second sets the value it already has: no change, no event.
    assert_eq!(trace(&report), [(1.25, "diReady", 1.0, IoSource::Rule(7))]);
    assert!(report.io_trace[0].simulated);
    // Its record is an I/O record at its time, inside the wait.
    let input = report
        .exec_log
        .records()
        .iter()
        .find(|r| r.kind == LogKind::Io)
        .expect("the input's record");
    assert_eq!(input.t_us, 1_250_000);
    assert_eq!(&*input.text, "Input diReady := 1 (rule 7, t=1.250 s)");
}

#[test]
fn when_rule_answers_an_output_after_its_delay() {
    let m = program(
        "",
        "  SetDO doTorch, 1;\n  WaitDI diArcOk, 1;\n  SetDO doTorch, 0;",
    );
    let setup = listed(
        vec![
            sig("doTorch", SignalKind::Do),
            sig("diArcOk", SignalKind::Di),
        ],
        vec![when(
            1,
            "doTorch",
            1.0,
            0.2,
            Occurrence::Every,
            "diArcOk",
            1.0,
        )],
    );
    let report = run(&m, setup);
    assert_clean(&report);
    assert_eq!(
        trace(&report),
        [
            (0.0, "doTorch", 1.0, IoSource::Program),
            (0.2, "diArcOk", 1.0, IoSource::Rule(1)),
            (0.2, "doTorch", 0.0, IoSource::Program),
        ]
    );
    assert_eq!(report.cycle_time_s, 0.2);
    assert!(
        report
            .log
            .contains(&"WaitSignal diArcOk = 1: 0.200 s (t=0.200 s)".to_owned())
    );
}

#[test]
fn nth_occurrence_rule_skips_the_others() {
    let m = program(
        "",
        "  FOR i FROM 1 TO 4 DO\n    PulseDO \\PLength:=0.1, doCycle;\n    WaitTime 0.5;\n  ENDFOR",
    );
    let setup = |occurrence| {
        listed(
            vec![
                sig("doCycle", SignalKind::Do),
                sig("diAlarm", SignalKind::Di),
            ],
            vec![when(1, "doCycle", 1.0, 0.05, occurrence, "diAlarm", 1.0)],
        )
    };
    let alarm_times = |report: &RunReport| -> Vec<f64> {
        report
            .io_trace
            .iter()
            .filter(|e| e.name == "diAlarm")
            .map(|e| e.t)
            .collect()
    };
    // Only the third pulse is answered.
    let report = run(&m, setup(Occurrence::Nth(3)));
    assert_clean(&report);
    assert_eq!(alarm_times(&report), [1.05]);
    // From the second on: the second sets it; the others find it set.
    let report = run(&m, setup(Occurrence::FromNth(2)));
    assert_eq!(alarm_times(&report), [0.55]);
    let rule_inputs = report
        .log
        .iter()
        .filter(|l| l.starts_with("Input diAlarm"))
        .count();
    assert_eq!(rule_inputs, 1, "no event when the value does not change");
}

#[test]
fn zero_delay_rule_loop_is_reported() {
    // Four rules that answer each other at once, forever.
    let m = program("", "  WaitTime 1;");
    let setup = listed(
        vec![sig("diA", SignalKind::Di), sig("diB", SignalKind::Di)],
        vec![
            at(1, 0.5, "diA", 1.0),
            when(2, "diA", 1.0, 0.0, Occurrence::Every, "diB", 1.0),
            when(3, "diB", 1.0, 0.0, Occurrence::Every, "diA", 0.0),
            when(4, "diA", 0.0, 0.0, Occurrence::Every, "diB", 0.0),
            when(5, "diB", 0.0, 0.0, Occurrence::Every, "diA", 1.0),
        ],
    );
    let report = run(&m, setup);
    let error = error_of(&report);
    assert!(
        error.starts_with("scripted inputs loop at t=0.500 s: more than 10000 signal changes"),
        "{error}"
    );
    assert_eq!(report.io_trace.len(), 10_000);
    assert!(report.io_trace.iter().all(|e| e.t == 0.5));
}

// ---- Waits ------------------------------------------------------------------

#[test]
fn waitdi_already_true_takes_no_time() {
    let m = program("", "  WaitDI diReady, 1;\n  TPWrite \"go\";");
    let setup = listed(
        vec![SignalDef {
            initial: 1.0,
            ..sig("diReady", SignalKind::Di)
        }],
        Vec::new(),
    );
    let report = run(&m, setup);
    assert_clean(&report);
    assert_eq!(report.cycle_time_s, 0.0);
    assert!(
        report.marks.is_empty(),
        "a wait that does not wait has no mark"
    );
    assert!(!report.log.iter().any(|l| l.starts_with("WaitSignal")));
}

#[test]
fn waitdi_ends_at_the_input_event_time_not_polled() {
    // An input at an odd time: the wait ends exactly then (the change is
    // "detected with an interrupt ... (not polled)", p. 1036).
    let m = program("", "  WaitDI diReady, 1;");
    let report = run(
        &m,
        listed(
            vec![sig("diReady", SignalKind::Di)],
            vec![at(1, 0.337_123, "diReady", 1.0)],
        ),
    );
    assert_clean(&report);
    assert_eq!(report.cycle_time_s, 0.337_123);
    assert_eq!(report.marks.len(), 1);
    assert_eq!(
        (report.marks[0].t_start, report.marks[0].t_end),
        (0.0, 0.337_123)
    );
    // Its hold sample is at that time.
    assert_eq!(report.trajectory.last().map(|s| s.t), Some(0.337_123));
}

#[test]
fn waitdi_forever_without_events_is_an_honest_error() {
    let m = program("", "  WaitDI diReady, 1;");
    let report = run(&m, IoSetup::default());
    assert_eq!(
        error_of(&report),
        "signal diReady is 0 and nothing in this run can make it 1 — the program would wait \
         forever (give it a scripted input in the I/O tab or with io.at or io.react, or turn on \
         the automatic answer)"
    );
    // An event that never sets the value: the wait goes on past it and
    // then fails, at the time of the last event.
    let report = run(
        &m,
        listed(
            vec![sig("diReady", SignalKind::Di)],
            vec![at(1, 0.4, "diReady", 0.0), at(2, 0.9, "diOther", 1.0)],
        ),
    );
    assert!(error_of(&report).contains("would wait forever"));
    assert_eq!(report.cycle_time_s, 0.9);
    // An event past the time limit ends the wait there.
    let report = execute(
        &m,
        &robot(),
        &ExecOptions {
            max_virtual_s: 10.0,
            ..opts_with(listed(Vec::new(), vec![at(1, 20.0, "diReady", 1.0)]))
        },
    );
    assert_eq!(error_of(&report), "virtual time limit exceeded (10 s)");
}

#[test]
fn auto_answer_still_answers_undriven_inputs() {
    // diArcOk is set by a rule (no answer for it); diPart is not (the
    // answer gives it after 0.25 s).
    let m = program(
        "",
        "  SetDO doTorch, 1;\n  WaitDI diArcOk, 1;\n  WaitDI diPart, 1;\n  TPWrite \"done\";",
    );
    let setup = IoSetup {
        auto_answer_s: Some(0.25),
        ..listed(
            Vec::new(),
            vec![when(
                1,
                "doTorch",
                1.0,
                0.5,
                Occurrence::Every,
                "diArcOk",
                1.0,
            )],
        )
    };
    let report = run(&m, setup);
    assert_clean(&report);
    assert_eq!(
        trace(&report),
        [
            (0.0, "doTorch", 1.0, IoSource::Program),
            (0.5, "diArcOk", 1.0, IoSource::Rule(1)),
            (0.75, "diPart", 1.0, IoSource::Answer),
        ]
    );
    assert!(
        report.log.contains(
            &"WaitSignal diPart = 1: simulated input after 0.25 s (t=0.750 s)".to_owned()
        )
    );
    assert_eq!(notes_containing(&report, "(A30)"), 1);
}

#[test]
fn waitdo_is_still_auto_answered() {
    // WaitDO on an output nothing sets: the automatic answer gives it, as
    // before the signal list (A30).
    let m = program("", "  WaitDO doClamp, 1;");
    let setup = IoSetup {
        auto_answer_s: Some(0.5),
        ..listed(vec![sig("doClamp", SignalKind::Do)], Vec::new())
    };
    let report = run(&m, setup);
    assert_clean(&report);
    assert_eq!(trace(&report), [(0.5, "doClamp", 1.0, IoSource::Answer)]);
}

/// The automatic answer on after 0.5 s, with these signals listed.
fn answered_after_half_a_second(signals: Vec<SignalDef>) -> IoSetup {
    IoSetup {
        auto_answer_s: Some(0.5),
        ..listed(signals, Vec::new())
    }
}

#[test]
fn a_wait_ended_by_a_delayed_output_gets_no_late_answer() {
    // The program's own delayed SetDO ends the wait at 0.1 s; the answer
    // queued for 0.5 s must not write the output after the program has
    // reset it (review of M4-a2a: it did, and the run ended with 1).
    let setup = || answered_after_half_a_second(vec![sig("doClamp", SignalKind::Do)]);
    let m = program(
        "",
        "  SetDO \\SDelay:=0.1, doClamp, 1;\n  WaitDO doClamp, 1;\n  Reset doClamp;\n  WaitTime 1;",
    );
    let report = run(&m, setup());
    assert_clean(&report);
    assert_eq!(
        trace(&report),
        [
            (0.1, "doClamp", 1.0, IoSource::Delayed),
            (0.1, "doClamp", 0.0, IoSource::Program),
        ]
    );
    assert!(
        report
            .log
            .contains(&"WaitSignal doClamp = 1: 0.100 s (t=0.100 s)".to_owned()),
        "{:#?}",
        report.log
    );
    assert_eq!(notes_containing(&report, "(A30)"), 0);
    assert!(report.io_trace.iter().all(|e| !e.simulated));

    // A second wait on the same signal right after: the first wait's
    // answer (0.5 s) does not end it; its own answer does, 0.5 s after it
    // began.
    let m = program(
        "",
        "  SetDO \\SDelay:=0.1, doClamp, 1;\n  WaitDO doClamp, 1;\n  Reset doClamp;\n  \
         WaitDO doClamp, 1;",
    );
    let report = run(&m, setup());
    assert_clean(&report);
    assert_eq!(
        trace(&report),
        [
            (0.1, "doClamp", 1.0, IoSource::Delayed),
            (0.1, "doClamp", 0.0, IoSource::Program),
            (0.6, "doClamp", 1.0, IoSource::Answer),
        ]
    );
    assert!(
        report.log.contains(
            &"WaitSignal doClamp = 1: simulated input after 0.5 s (t=0.600 s)".to_owned()
        ),
        "{:#?}",
        report.log
    );
    // The machine, sent in small steps, gives the same run.
    let stepped = run_in_steps(&m, &opts_with(setup()), 70_000);
    assert_eq!(stepped.io_trace, report.io_trace);
}

#[test]
fn a_wait_ended_by_a_pulse_end_gets_no_late_answer() {
    let m = program(
        "",
        "  PulseDO \\PLength:=0.1, doX;\n  WaitDO doX, 0;\n  Set doX;\n  WaitTime 1;",
    );
    let report = run(
        &m,
        answered_after_half_a_second(vec![sig("doX", SignalKind::Do)]),
    );
    assert_clean(&report);
    assert_eq!(
        trace(&report),
        [
            (0.0, "doX", 1.0, IoSource::Pulse),
            (0.1, "doX", 0.0, IoSource::Pulse),
            (0.1, "doX", 1.0, IoSource::Program),
        ]
    );
    assert_eq!(notes_containing(&report, "(A30)"), 0);
}

#[test]
fn a_wait_for_a_value_a_digital_signal_cannot_hold_gets_no_answer() {
    // WaitDI on 2: the simulated cell does not write 2 into a digital
    // input (review of M4-a2a: it did); the wait has nothing to end it.
    let m = program("", "  WaitDI diA, 2;");
    let report = run(
        &m,
        answered_after_half_a_second(vec![sig("diA", SignalKind::Di)]),
    );
    assert!(error_of(&report).contains("would wait forever"));
    assert!(report.io_trace.is_empty(), "{:?}", report.io_trace);
    assert_eq!(
        notes_containing(
            &report,
            "the wait on diA for 2 gets no simulated answer: a digital signal is 0 or 1"
        ),
        1,
        "{:#?}",
        report.log
    );
}

#[test]
fn events_past_the_time_limit_do_not_flood_a_long_wait() {
    // Scripted inputs that answer each other every 0.05 s, forever, and a
    // wait far longer than the run's time limit (600 s). The wait still
    // ends at its own time and the next instruction reports the limit, as
    // before events existed; the inputs stop at the limit (review of
    // M4-a2a: they went on to the end of the wait, 400 001 trace entries
    // for WaitTime 20000).
    let m = program("", "  WaitTime 20000;\n  TPWrite \"after\";");
    let setup = listed(
        vec![sig("diA", SignalKind::Di), sig("diB", SignalKind::Di)],
        vec![
            at(1, 0.0, "diA", 1.0),
            when(2, "diA", 1.0, 0.05, Occurrence::Every, "diB", 1.0),
            when(3, "diB", 1.0, 0.05, Occurrence::Every, "diA", 0.0),
            when(4, "diA", 0.0, 0.05, Occurrence::Every, "diB", 0.0),
            when(5, "diB", 0.0, 0.05, Occurrence::Every, "diA", 1.0),
        ],
    );
    let report = run(&m, setup.clone());
    assert_eq!(error_of(&report), "virtual time limit exceeded (600 s)");
    assert_eq!(report.cycle_time_s, 20_000.0);
    assert!(tp_lines(&report).is_empty());
    assert!(report.io_trace.iter().all(|e| e.t <= 600.0));
    // One change every 0.05 s up to the limit, the first at 0 s.
    let n = report.io_trace.len();
    assert!((11_990..=12_001).contains(&n), "{n} trace entries");
    let stepped = run_in_steps(&m, &opts_with(setup), 1_000_000_000);
    assert_eq!(stepped.io_trace, report.io_trace);
    assert_eq!(stepped.error, report.error);
}

// ---- The clock and the robot -------------------------------------------------

#[test]
fn input_during_a_motion_is_stamped_inside_the_motion() {
    let m = program(
        JOINTS,
        "  MoveAbsJ jA, v1000, fine, tool0;\n  MoveAbsJ jB, v500, fine, tool0;\n  Set doDone;",
    );
    let plain = run(&m, IoSetup::default());
    assert_clean(&plain);
    let (m0, m1) = (plain.marks[1].t_start, plain.marks[1].t_end);
    assert!(m1 - m0 > 0.5, "the second move takes time: {m0}..{m1}");
    let mid = f64::midpoint(m0, m1);
    let with_input = run(&m, listed(Vec::new(), vec![at(1, mid, "diEye", 1.0)]));
    assert_clean(&with_input);
    // The input is at its own time, strictly inside the move, before the
    // output the program sets when the robot has arrived.
    assert_eq!(
        trace(&with_input),
        [
            (mid, "diEye", 1.0, IoSource::Rule(1)),
            (m1, "doDone", 1.0, IoSource::Program),
        ]
    );
    assert!(m0 < mid && mid < m1);
    // The robot does not notice: the same path, marks and cycle time.
    assert!(with_input.trajectory == plain.trajectory);
    assert_eq!(with_input.marks, plain.marks);
    assert_eq!(with_input.cycle_time_s, plain.cycle_time_s);
    // The move's record was written when the path was planned (at the
    // move's end); the input's record comes after it with its own, earlier
    // time: the execution log keeps the order things were done in.
    let records = with_input.exec_log.records();
    let input = records
        .iter()
        .position(|r| r.kind == LogKind::Io && r.text.starts_with("Input diEye"))
        .expect("the input's record");
    let second_move = records
        .iter()
        .position(|r| r.kind == LogKind::Move && r.text.starts_with("MoveAbsJ jB"))
        .expect("the move's record");
    assert!(second_move < input);
    assert!(records[input].t_us < records[second_move].t_us);
}

#[test]
fn marks_and_trace_are_sorted_by_time() {
    let report = run(&busy_program(), busy_setup());
    assert_clean(&report);
    assert!(
        report.io_trace.is_sorted_by(|a, b| a.t <= b.t),
        "{:#?}",
        report.io_trace
    );
    assert!(report.marks.is_sorted_by(|a, b| a.t_start <= b.t_start));
    // Equal times keep the order they happened in: the program's output,
    // then the rule that answers it without delay.
    let at_torch_off: Vec<(&str, IoSource)> = report
        .io_trace
        .iter()
        .filter(|e| e.name == "doTorch" || e.name == "diArcOk")
        .skip(2)
        .map(|e| (e.name.as_str(), e.source))
        .collect();
    assert_eq!(
        at_torch_off,
        [
            ("doTorch", IoSource::Program),
            ("diArcOk", IoSource::Rule(2))
        ]
    );
    // Events during the first move: the delayed lamp and the eye flicker.
    let lamp = report.io_trace.iter().find(|e| e.name == "doLamp").unwrap();
    assert_eq!((lamp.t, lamp.source), (0.45, IoSource::Delayed));
    let move_a = report
        .marks
        .iter()
        .find(|m| m.t_end - m.t_start > 0.3)
        .expect("the first move's mark");
    assert!(move_a.t_start < lamp.t && lamp.t < move_a.t_end);
}

#[test]
fn same_setup_gives_byte_identical_log_and_trace() {
    let m = busy_program();
    let first = run(&m, busy_setup());
    let second = run(&m, busy_setup());
    assert_clean(&first);
    assert_eq!(first.log, second.log);
    assert_eq!(
        format!("{:?}", first.io_trace),
        format!("{:?}", second.io_trace)
    );
    assert_eq!(
        first.exec_log.canonical_text(&m, None),
        second.exec_log.canonical_text(&m, None)
    );
    assert_same_report(&second, &first, "the same setup twice");
}

#[test]
fn io_runs_are_identical_across_chunkings() {
    let m = busy_program();
    let opts = opts_with(busy_setup());
    let whole = execute(&m, &robot(), &opts);
    assert_clean(&whole);
    assert!(whole.io_trace.len() >= 10, "{:#?}", whole.io_trace);
    let canonical = whole.exec_log.canonical_text(&m, None);
    for step_us in [1_000, 16_667, 33_333, 0] {
        let stepped = run_in_steps(&m, &opts, step_us);
        assert_same_report(&stepped, &whole, &format!("in steps of {step_us} µs"));
        assert_eq!(stepped.io_trace, whole.io_trace);
        assert_eq!(stepped.exec_log.canonical_text(&m, None), canonical);
    }
}

#[test]
fn a_stop_during_a_long_wait_on_events_ends_it_there() {
    // A wait woken by many inputs that never satisfy it: the stop flag is
    // looked at between them.
    use std::sync::atomic::{AtomicBool, Ordering};
    let m = program("", "  WaitDI diReady, 1;");
    let rules = (0..50_u32)
        .map(|i| at(i + 1, f64::from(i) / 10.0, "diNoise", f64::from(i % 2)))
        .collect();
    let stop = Arc::new(AtomicBool::new(false));
    let opts = ExecOptions {
        stop: Some(Arc::clone(&stop)),
        ..opts_with(listed(Vec::new(), rules))
    };
    let mut machine = Machine::new(Arc::new(m), Arc::new(robot()), opts);
    machine.advance_to_us(1_000_000);
    assert_eq!(*machine.state(), MachineState::Running);
    stop.store(true, Ordering::Relaxed);
    machine.advance_to_us(1_050_000);
    assert_eq!(
        *machine.state(),
        MachineState::Running,
        "no instant before 1.1 s"
    );
    machine.advance_to_us(2_000_000);
    let MachineState::Ended { error: Some(error) } = machine.state().clone() else {
        panic!("the run must have stopped: {:?}", machine.state());
    };
    assert_eq!(error.message, "stopped");
    let report = machine.into_report();
    assert_eq!(report.cycle_time_s, 1.1);
}

// ---- The M4-c2 golden files ------------------------------------------------------

/// Run `test` on a thread with a 512 KiB stack, in every build: one golden
/// program nests 128 function calls, and the nest has to leave this
/// thread's stack for one of its own to get there (docs/decisions.md,
/// package M4-c7).
fn on_a_small_stack(test: impl FnOnce() + Send + 'static) {
    let outcome = std::thread::Builder::new()
        .stack_size(512 << 10)
        .spawn(test)
        .expect("a thread for the test")
        .join();
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

#[test]
fn motion_and_waittime_without_events_keep_the_m4_c2_goldens() {
    on_a_small_stack(|| {
        // Every golden program, with a scripted input queued for a time
        // after its end: the queue is never empty while it waits or moves,
        // so every wait and every path is ended by the time step choosing
        // between the queue and the wait's own end. The reports are the
        // golden files, as this machine holds them: to the last bit on
        // the machine that wrote them, within the tolerance elsewhere
        // (they were written by the engine before waits were states;
        // M4-a2a changed only the files that its new marks and messages
        // change, see docs/decisions.md, package M4-a2a).
        let robot = Arc::new(common::robot());
        for program in common::programs() {
            let mut opts = program.opts.clone();
            opts.io.rules.push(at(999, 1.0e9, "diNeverSeen", 1.0));
            let report = execute(&program.module, &robot, &opts);
            assert!(
                report.io_trace.iter().all(|e| e.name != "diNeverSeen"),
                "{}",
                program.name
            );
            let path = golden_dir()
                .join("programs")
                .join(format!("{}.txt", program.name));
            compare(&path, &report_text(&report));
            // And the same run without the queued input.
            let plain = execute(&program.module, &robot, &program.opts);
            assert_same_report(&report, &plain, program.name);
        }
    });
}

/// The I/O events of a report that came from the simulated cell.
fn simulated(report: &RunReport) -> Vec<&IoEvent> {
    report.io_trace.iter().filter(|e| e.simulated).collect()
}

#[test]
fn simulated_is_rule_or_answer() {
    let report = run(&busy_program(), busy_setup());
    for e in &report.io_trace {
        assert_eq!(e.simulated, e.source.is_simulated(), "{e:?}");
    }
    assert!(
        simulated(&report)
            .iter()
            .all(|e| matches!(e.source, IoSource::Rule(_) | IoSource::Answer))
    );
    assert!(!simulated(&report).is_empty());
}
