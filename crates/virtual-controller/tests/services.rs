//! The services of the resumable machine (M4-c4), from RAPID text to a
//! run somebody acts on: stop and start, steps, moves of the program
//! pointer with everything they take back, the speed override, and the
//! program and motion pointers.
//!
//! Sources of the rules: the operating manual 3HAC050941-001 rev G (steps
//! p. 86, program and motion pointer p. 167), the RAPID kernel manual
//! 3HAC050946-001 rev L (UNDO handlers p. 14) and the instructions manual
//! 3HAC050917-001 rev AC (speed override pp. 785, 1239; waits on signals
//! pp. 1027-1045). What they do not state is OpenStation's own choice
//! (docs/decisions.md, package M4-c4).
//!
//! Times of runs without motion are sums of short decimal numbers and are
//! asserted exactly; times inside a move come from another run of the same
//! test, and what is compared with them is computed the same way.
//!
//! Run: `cargo test -p virtual-controller --test services`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;

use common::golden::assert_same_report;
use kine::model::RobotModel;
use program_ir::ir::ModuleIr;
use rapid_core::diag::Severity;
use virtual_controller::exec::{ExecMark, ExecOptions, RunReport, execute};
use virtual_controller::execlog::{ExecLog, LogKind, SourceMap};
use virtual_controller::io::{IoRule, IoSetup, Occurrence, Trigger};
use virtual_controller::machine::{
    Machine, MachineEvent, MachineSnapshot, MachineState, ServiceErrorKind, StepMode, StopMode,
    StopReason,
};

// ---- Helpers -----------------------------------------------------------------

/// A program: its text and what the frontend makes of it.
struct Prog {
    text: String,
    module: Arc<ModuleIr>,
}

impl Prog {
    /// A module `MainModule` with `decls`, a `main` that runs `body`, and
    /// the routines `rest` after it; built the way a program is built.
    fn new(decls: &str, body: &str, rest: &str) -> Self {
        let text = format!(
            "MODULE MainModule\n{decls}\nPROC main()\n{body}\nENDPROC\n{rest}\nENDMODULE\n"
        );
        let parsed = rapid_core::parser::parse_module(&text);
        let ast = parsed
            .module
            .unwrap_or_else(|| panic!("does not parse: {:?}\n{text}", parsed.diagnostics));
        let problems: Vec<_> = rapid_core::check::check_module(&ast)
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(problems.is_empty(), "{problems:?}\n{text}");
        let lowered = rapid_core::lower::lower_module(&ast);
        let module = lowered
            .module
            .unwrap_or_else(|| panic!("does not lower: {:?}", lowered.diagnostics));
        Self {
            text,
            module: Arc::new(module),
        }
    }

    fn opts(io: IoSetup) -> ExecOptions {
        ExecOptions {
            io,
            ..ExecOptions::default()
        }
    }

    /// A machine for the program that knows its lines.
    fn machine_with(&self, opts: ExecOptions) -> Machine {
        let mut machine = Machine::new(
            Arc::clone(&self.module),
            Arc::new(RobotModel::irb4600_40_255()),
            opts,
        );
        machine.set_source_map(SourceMap::single("MainModule", &self.text));
        machine
    }

    fn machine(&self, io: IoSetup) -> Machine {
        self.machine_with(Self::opts(io))
    }

    /// The whole run, nobody acting on it.
    fn run(&self, io: IoSetup) -> RunReport {
        execute(&self.module, &RobotModel::irb4600_40_255(), &Self::opts(io))
    }

    /// The line of the text that holds byte `offset`, without its indent.
    fn line_at(&self, offset: usize) -> &str {
        let start = self.text[..offset].rfind('\n').map_or(0, |i| i + 1);
        let end = self.text[offset..]
            .find('\n')
            .map_or(self.text.len(), |i| offset + i);
        self.text[start..end].trim()
    }

    /// The byte offset of the first place `needle` stands in the text.
    fn offset(&self, needle: &str) -> usize {
        self.text
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} is not in the program"))
    }

    /// The byte offset where the line that holds `needle` starts.
    fn line_start(&self, needle: &str) -> usize {
        let at = self.offset(needle);
        self.text[..at].rfind('\n').map_or(0, |i| i + 1)
    }

    /// The line the program pointer is on ("<end of NAME>" past a
    /// routine's last instruction).
    fn pp(&self, machine: &Machine) -> String {
        let at = machine.program_pointer().expect("a program pointer");
        if at.at_end {
            format!("<end of {}>", self.module.routines[at.routine].name.display)
        } else {
            self.line_at(at.span.start).to_owned()
        }
    }

    /// The line the motion pointer is on.
    fn mp(&self, machine: &Machine) -> Option<String> {
        machine
            .motion_pointer()
            .map(|mark| self.line_at(mark.span.start).to_owned())
    }

    /// The canonical execution log.
    fn canonical(&self, log: &ExecLog) -> String {
        log.canonical_text(&self.module, None)
    }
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

/// An observer time in seconds, as the machine reads it.
fn seconds(us: u64) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let s = us as f64 * 1e-6;
    s
}

/// The whole microsecond nearest to a time in seconds.
fn micros(s: f64) -> u64 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let us = (s * 1e6).round() as u64;
    us
}

fn ended_cleanly(machine: &Machine) -> bool {
    *machine.state() == MachineState::Ended { error: None }
}

fn stopped(machine: &Machine, reason: StopReason) -> bool {
    *machine.state() == MachineState::Stopped(reason)
}

/// One step: start it and let it run to its stop.
#[track_caller]
fn step(machine: &mut Machine, mode: StepMode) {
    machine.start(Some(mode)).expect("the step starts");
    machine.advance_to_end();
}

fn tp_lines(log: &[String]) -> Vec<&str> {
    log.iter()
        .filter_map(|l| l.strip_prefix("TPWrite: "))
        .collect()
}

/// The texts of the records of `kind`, in order, each with its time.
fn records_of(log: &ExecLog, kind: LogKind) -> Vec<(u64, String)> {
    log.records()
        .iter()
        .filter(|r| r.kind == kind)
        .map(|r| (r.t_us, r.text.to_string()))
        .collect()
}

/// What a reader of an execution log may rely on (the module comment of
/// `execlog.rs`): the executed statements never go back in time, and no
/// record the program wrote is earlier than the executed statement before
/// it. (A `Control` record carries the observer's time.) And the report
/// log is the text of the records that are not executed statements.
#[track_caller]
fn assert_log_rules(log: &ExecLog, report_log: &[String]) {
    let mut last_exec = 0;
    for (i, r) in log.records().iter().enumerate() {
        if r.kind == LogKind::Control {
            continue;
        }
        assert!(
            r.t_us >= last_exec,
            "record {i} ({:?} at {} µs) is earlier than the statement before it ({last_exec} µs)",
            r.kind,
            r.t_us
        );
        if r.kind == LogKind::Exec {
            last_exec = r.t_us;
        }
    }
    let texts: Vec<&str> = log
        .records()
        .iter()
        .filter(|r| r.kind != LogKind::Exec)
        .map(|r| &*r.text)
        .collect();
    assert_eq!(texts, report_log, "the report log and the execution log");
}

/// Two joint targets the demo robot reaches (the second move takes about
/// a second at v500).
const JOINTS: &str = "CONST jointtarget jA := [[30,10,0,0,40,0],[9E9,9E9,9E9,9E9,9E9,9E9]];\n\
                      CONST jointtarget jB := [[-20,0,10,0,30,0],[9E9,9E9,9E9,9E9,9E9,9E9]];";

/// Six points of the plane x = 1500 mm in front of the robot, 100 mm
/// apart, with the tool's Z along the base frame's +X.
fn targets() -> String {
    let q = std::f64::consts::FRAC_1_SQRT_2;
    [
        ("p0", -250, 1300),
        ("p1", -250, 1400),
        ("p2", -150, 1400),
        ("p3", -150, 1300),
        ("p4", -50, 1300),
        ("p5", -50, 1400),
    ]
    .iter()
    .map(|(name, y, z)| {
        format!(
            "CONST robtarget {name} := [[1500,{y},{z}],[{q:?},0,{q:?},0],[0,0,0,0],\
             [9E9,9E9,9E9,9E9,9E9,9E9]];\n"
        )
    })
    .collect()
}

/// A joint move to the start, three linear moves of which the first two
/// have a zone, then an output.
fn zoned_chain() -> Prog {
    Prog::new(
        &targets(),
        "  MoveJ p0, v1000, fine, tool0;\n  MoveL p1, v500, z10, tool0;\n  MoveL p2, v500, z10, \
         tool0;\n  MoveL p3, v500, fine, tool0;\n  SetDO doDone, 1;",
        "",
    )
}

/// The mark of the move to `target` in a run of `prog`.
fn mark_of(prog: &Prog, marks: &[ExecMark], target: &str) -> ExecMark {
    *marks
        .iter()
        .find(|m| prog.line_at(m.span.start).contains(target))
        .unwrap_or_else(|| panic!("no move to {target}"))
}

/// The middle of a mark, as a whole microsecond.
fn middle_us(mark: &ExecMark) -> u64 {
    micros((mark.t_start + mark.t_end) / 2.0)
}

// ---- Stop and start ------------------------------------------------------------

#[test]
fn pp_runs_ahead_of_mp_in_a_zoned_chain() {
    // "The Motion Pointer (MP) indicates the instruction that the robot is
    // currently executing. This is normally one or more instructions after
    // the Program Pointer, as the system executes and calculates the robot
    // path faster than the robot moves" (3HAC050941-001 rev G p. 167).
    let prog = zoned_chain();
    let mut plain = prog.machine(IoSetup::default());
    plain.advance_to_end();
    assert!(ended_cleanly(&plain));
    let marks = plain.motion_marks().to_vec();
    assert_eq!(marks.len(), 4);

    let mut machine = prog.machine(IoSetup::default());
    assert_eq!(prog.pp(&machine), "MoveJ p0, v1000, fine, tool0;");
    assert_eq!(prog.mp(&machine), None, "no move has started");
    // While the robot is on the first move of the chain, the interpreter
    // has run all three (the stop point played the queue) and waits before
    // the output.
    machine.advance_to_us(middle_us(&mark_of(&prog, &marks, "MoveL p1")));
    assert_eq!(*machine.state(), MachineState::Running);
    assert_eq!(prog.pp(&machine), "SetDO doDone, 1;");
    assert_eq!(
        prog.mp(&machine).as_deref(),
        Some("MoveL p1, v500, z10, tool0;")
    );
    assert_eq!(machine.signal("doDone"), Some(0.0));
    // Two moves later the motion pointer has moved on; the program pointer
    // has not.
    machine.advance_to_us(middle_us(&mark_of(&prog, &marks, "MoveL p3")));
    assert_eq!(prog.pp(&machine), "SetDO doDone, 1;");
    assert_eq!(
        prog.mp(&machine).as_deref(),
        Some("MoveL p3, v500, fine, tool0;")
    );
    machine.advance_to_end();
    assert_eq!(machine.signal("doDone"), Some(1.0));
    assert_eq!(prog.pp(&machine), "MoveJ p0, v1000, fine, tool0;");
}

#[test]
fn stop_mid_motion_and_resume_gives_the_uninterrupted_log() {
    let prog = zoned_chain();
    let mut plain = prog.machine(IoSetup::default());
    plain.advance_to_end();
    let marks = plain.motion_marks().to_vec();
    let plain_text = prog.canonical(plain.exec_log());
    let plain = plain.into_report();
    assert!(plain.overrides.is_empty());

    let mut machine = prog.machine(IoSetup::default());
    // A stop needs a running program.
    let refused = machine.stop(StopMode::Stop).expect_err("nothing runs yet");
    assert_eq!(refused.kind, ServiceErrorKind::InvalidState);
    let at = middle_us(&mark_of(&prog, &marks, "MoveL p2"));
    machine.advance_to_us(at);
    let records = machine.exec_log().len();
    let joints = machine.joints_now();
    // The robot is on its path: neither where the run began nor where it
    // ends.
    assert_ne!(joints, ExecOptions::default().start_joints);
    assert_ne!(joints, plain.final_joints);
    machine
        .stop(StopMode::Stop)
        .expect("a running program stops");
    assert!(stopped(&machine, StopReason::User));
    // Virtual time stands still, the robot stands, nothing is written.
    machine.advance_to_us(at + 5_000_000);
    machine.advance_to_end();
    assert!(stopped(&machine, StopReason::User));
    assert_eq!(machine.now_us(), at);
    assert_eq!(machine.joints_now(), joints);
    assert_eq!(machine.exec_log().len(), records);
    let again = machine.start(None).and_then(|()| machine.start(None));
    assert_eq!(
        again.expect_err("it runs already").kind,
        ServiceErrorKind::InvalidState
    );
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    // A stop and a start are not in the log, and nothing was planned again.
    assert_eq!(prog.canonical(machine.exec_log()), plain_text);
    assert_same_report(&machine.into_report(), &plain, "stopped in a move");
}

#[test]
fn resumed_run_after_stop_mid_wait_matches_uninterrupted() {
    let prog = Prog::new(
        "",
        "  WaitTime 2;\n  TPWrite \"a\";\n  WaitTime 1;\n  TPWrite \"b\";",
        "",
    );
    let plain = prog.run(IoSetup::default());
    assert_eq!(plain.cycle_time_s, 3.0);
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(700_000);
    machine.stop(StopMode::Quick).expect("stops");
    assert_eq!(prog.pp(&machine), "WaitTime 2;");
    assert_eq!(machine.clock_s(), 2.0, "the wait keeps its end");
    machine.advance_to_us(60_000_000);
    assert_eq!(machine.now_us(), 700_000);
    machine.start(None).expect("goes on");
    machine.advance_to_end();
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Wait),
        [
            (2_000_000, "WaitTime 2 s (t=2.000 s)".to_owned()),
            (3_000_000, "WaitTime 1 s (t=3.000 s)".to_owned()),
        ]
    );
    assert_eq!(
        prog.canonical(machine.exec_log()),
        prog.canonical(&plain.exec_log)
    );
    assert_same_report(&machine.into_report(), &plain, "stopped in a wait");
}

#[test]
fn stop_after_the_instruction_lets_the_robot_finish_its_path() {
    let prog = zoned_chain();
    let mut plain = prog.machine(IoSetup::default());
    plain.advance_to_end();
    let marks = plain.motion_marks().to_vec();
    let chain_end = mark_of(&prog, &marks, "MoveL p3").t_end;

    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(middle_us(&mark_of(&prog, &marks, "MoveL p1")));
    machine.stop(StopMode::Instruction).expect("asked");
    assert_eq!(*machine.state(), MachineState::Running, "not yet");
    machine.advance_to_end();
    // The robot has finished the path it was on; the output after it has
    // not been set.
    assert!(stopped(&machine, StopReason::Instruction));
    assert_eq!(prog.pp(&machine), "SetDO doDone, 1;");
    assert_eq!(machine.signal("doDone"), Some(0.0));
    assert_eq!(machine.clock_s(), chain_end);
    assert!(seconds(machine.now_us()) >= chain_end);
    assert!(seconds(machine.now_us() - 1) < chain_end);
    machine.start(None).expect("goes on");
    machine.advance_to_end();
    assert_eq!(
        prog.canonical(machine.exec_log()),
        prog.canonical(plain.exec_log())
    );
}

#[test]
fn a_stopped_machine_keeps_a_blocked_waitdi_and_it_ends_at_the_inputs_time() {
    // "If program execution is stopped, and later restarted, the
    // instruction evaluates the current value of the signal"
    // (3HAC050917-001 rev AC pp. 1027, 1033). What can be shown before a
    // signal can be set by hand (M4-c5): the stopped machine keeps the
    // wait, not a time to wake at, and the wait ends at the input's own
    // time after the start. That a change made during the stop is read at
    // the start is M4-c5's `blocked_waitdi_is_reevaluated_on_resume`.
    let prog = Prog::new("", "  WaitDI diGo, 1;\n  TPWrite \"go\";", "");
    let io = || inputs(&[(2.0, "diGo", 1.0)]);
    let plain = prog.run(io());
    let mut machine = prog.machine(io());
    machine.advance_to_us(500_000);
    machine.stop(StopMode::Stop).expect("stops");
    assert_eq!(prog.pp(&machine), "WaitDI diGo, 1;");
    assert_eq!(machine.signal("diGo"), Some(0.0));
    // Stopped, the input does not come: virtual time stands still.
    machine.advance_to_us(10_000_000);
    assert_eq!(machine.signal("diGo"), Some(0.0));
    assert!(machine.io_trace().is_empty());
    machine.start(None).expect("goes on");
    // Still waiting just before the input, over at its time.
    machine.advance_to_us(1_999_999);
    assert_eq!(prog.pp(&machine), "WaitDI diGo, 1;");
    machine.advance_to_us(2_000_000);
    assert_eq!(machine.signal("diGo"), Some(1.0));
    machine.advance_to_end();
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Wait),
        [(
            2_000_000,
            "WaitSignal diGo = 1: 2.000 s (t=2.000 s)".to_owned()
        )]
    );
    assert_eq!(
        prog.canonical(machine.exec_log()),
        prog.canonical(&plain.exec_log)
    );
}

// ---- Steps -----------------------------------------------------------------------

/// `main` calls `PathA` between two statements of its own.
fn calls() -> Prog {
    Prog::new(
        "VAR num n := 0;",
        "  n := 1;\n  PathA;\n  n := n + 10;\n  TPWrite \"n \"\\Num:=n;",
        "PROC PathA()\n  n := n + 1;\n  TPWrite \"in A\";\nENDPROC",
    )
}

#[test]
fn step_into_enters_a_call_and_stops_at_its_first_statement() {
    // "Steps into called routines and executes them step-by-step"
    // (3HAC050941-001 rev G p. 86).
    let prog = calls();
    let mut machine = prog.machine(IoSetup::default());
    // The first step starts the program and stops before its first
    // statement.
    step(&mut machine, StepMode::Into);
    assert!(stopped(&machine, StopReason::StepDone));
    assert_eq!(prog.pp(&machine), "n := 1;");
    assert_eq!(machine.instructions(), 0);
    assert_eq!(machine.log(), ["program started: main"]);
    step(&mut machine, StepMode::Into);
    assert_eq!(prog.pp(&machine), "PathA;");
    assert_eq!((machine.instructions(), machine.call_depth()), (1, 1));
    step(&mut machine, StepMode::Into);
    assert!(stopped(&machine, StopReason::StepDone));
    assert_eq!(prog.pp(&machine), "n := n + 1;");
    assert_eq!((machine.instructions(), machine.call_depth()), (2, 2));
    step(&mut machine, StepMode::Into);
    assert_eq!(prog.pp(&machine), "TPWrite \"in A\";");
    assert!(tp_lines(machine.log()).is_empty());
    // Out of the routine's last statement: the caller's next one.
    step(&mut machine, StepMode::Into);
    assert_eq!(prog.pp(&machine), "n := n + 10;");
    assert_eq!(machine.call_depth(), 1);
    assert_eq!(tp_lines(machine.log()), ["in A"]);
    step(&mut machine, StepMode::Into);
    assert_eq!(prog.pp(&machine), "TPWrite \"n \"\\Num:=n;");
    // The last statement: the program ends.
    step(&mut machine, StepMode::Into);
    assert!(ended_cleanly(&machine));
    assert_eq!(tp_lines(machine.log()), ["in A", "n 12"]);
    // Stepped, the program did what it does in one go.
    let plain = prog.run(IoSetup::default());
    assert_eq!(
        prog.canonical(machine.exec_log()),
        prog.canonical(&plain.exec_log)
    );
}

#[test]
fn step_over_runs_a_call_in_one_step() {
    // "Called routines are executed in one single step" (p. 86).
    let prog = calls();
    let mut machine = prog.machine(IoSetup::default());
    step(&mut machine, StepMode::Over);
    step(&mut machine, StepMode::Over);
    assert_eq!(prog.pp(&machine), "PathA;");
    step(&mut machine, StepMode::Over);
    assert!(stopped(&machine, StopReason::StepDone));
    assert_eq!(prog.pp(&machine), "n := n + 10;");
    assert_eq!(machine.call_depth(), 1);
    assert_eq!(tp_lines(machine.log()), ["in A"]);
    // main's first statement, the call, and the routine's two statements.
    assert_eq!(machine.instructions(), 4);
}

#[test]
fn step_out_returns_to_the_callers_next_statement() {
    // "Executes the remains of the current routine and then stops at the
    // next instruction in the routine from which the current routine was
    // called" (p. 86).
    let prog = calls();
    let mut machine = prog.machine(IoSetup::default());
    for _ in 0..3 {
        step(&mut machine, StepMode::Into);
    }
    assert_eq!(prog.pp(&machine), "n := n + 1;");
    step(&mut machine, StepMode::Out);
    assert!(stopped(&machine, StopReason::StepDone));
    assert_eq!(prog.pp(&machine), "n := n + 10;");
    assert_eq!(machine.call_depth(), 1);
    assert_eq!(tp_lines(machine.log()), ["in A"]);
}

#[test]
fn step_out_in_main_is_refused() {
    // "Not possible to use in the Main routine" (p. 86).
    let prog = calls();
    let mut machine = prog.machine(IoSetup::default());
    let refused = machine.start(Some(StepMode::Out)).expect_err("not started");
    assert_eq!(refused.kind, ServiceErrorKind::Refused);
    assert_eq!(*machine.state(), MachineState::Ready);
    step(&mut machine, StepMode::Into);
    step(&mut machine, StepMode::Into);
    let refused = machine.start(Some(StepMode::Out)).expect_err("in main");
    assert_eq!(refused.kind, ServiceErrorKind::Refused);
    assert_eq!(
        refused.message,
        "a step out is not possible in the main routine: no routine called it"
    );
    // Nothing changed: the machine is where the last step left it.
    assert!(stopped(&machine, StopReason::StepDone));
    assert_eq!(prog.pp(&machine), "PathA;");
    assert_eq!(machine.instructions(), 1);
}

#[test]
fn step_motion_stops_before_and_after_a_move() {
    // "Steps to the next move instruction. Stops before and after movement
    // instructions" (p. 86).
    let prog = Prog::new(
        &format!("VAR num n := 0;\n{JOINTS}"),
        "  n := 1;\n  MoveAbsJ jA, v500, fine, tool0;\n  n := 2;\n  MoveAbsJ jB, v500, fine, \
         tool0;\n  n := 3;",
        "",
    );
    let plain = prog.run(IoSetup::default());
    let first_end = plain.marks[0].t_end;
    let mut machine = prog.machine(IoSetup::default());
    // Before the first move: the statement before it has run, the robot
    // has not moved.
    step(&mut machine, StepMode::Motion);
    assert!(stopped(&machine, StopReason::StepDone));
    assert_eq!(prog.pp(&machine), "MoveAbsJ jA, v500, fine, tool0;");
    assert_eq!(machine.instructions(), 1);
    assert_eq!(machine.now_us(), 0);
    assert_eq!(machine.joints_now(), ExecOptions::default().start_joints);
    // On a move: it runs, and the step ends when the robot has arrived.
    step(&mut machine, StepMode::Motion);
    assert!(stopped(&machine, StopReason::StepDone));
    assert_eq!(prog.pp(&machine), "n := 2;");
    assert_eq!(machine.instructions(), 2);
    assert_eq!(machine.clock_s(), first_end);
    assert!(seconds(machine.now_us()) >= first_end && seconds(machine.now_us() - 1) < first_end);
    let want = [30.0_f64, 10.0, 0.0, 0.0, 40.0, 0.0].map(f64::to_radians);
    for (got, want) in machine.joints_now().iter().zip(want) {
        assert!((got - want).abs() < 1e-9, "{got} rad for {want} rad");
    }
    // Then to before the next move.
    step(&mut machine, StepMode::Motion);
    assert_eq!(prog.pp(&machine), "MoveAbsJ jB, v500, fine, tool0;");
    assert_eq!(machine.instructions(), 3);
    assert_eq!(
        prog.mp(&machine).as_deref(),
        Some("MoveAbsJ jA, v500, fine, tool0;")
    );
    step(&mut machine, StepMode::Motion);
    assert_eq!(prog.pp(&machine), "n := 3;");
    // No further move: the program runs to its end.
    step(&mut machine, StepMode::Motion);
    assert!(ended_cleanly(&machine));
    assert_eq!(
        prog.canonical(machine.exec_log()),
        prog.canonical(&plain.exec_log)
    );
}

#[test]
fn stepping_runs_zoned_moves_as_stop_points() {
    let prog = zoned_chain();
    let plain = prog.run(IoSetup::default());
    let fly_bys = |log: &[String]| log.iter().filter(|l| l.ends_with(", fly-by")).count();
    assert_eq!(fly_bys(&plain.log), 2);

    let mut machine = prog.machine(IoSetup::default());
    step(&mut machine, StepMode::Over);
    step(&mut machine, StepMode::Over);
    assert_eq!(prog.pp(&machine), "MoveL p1, v500, z10, tool0;");
    step(&mut machine, StepMode::Over);
    // The zoned move was played on its own and the robot stands at its
    // point: the interpreter is not ahead, and the log has the move's line.
    assert!(stopped(&machine, StopReason::StepDone));
    assert_eq!(prog.pp(&machine), "MoveL p2, v500, z10, tool0;");
    assert_eq!(
        prog.mp(&machine).as_deref(),
        Some("MoveL p1, v500, z10, tool0;")
    );
    assert_eq!(machine.motion_marks().len(), 2);
    assert_eq!(machine.clock_s(), machine.motion_marks()[1].t_end);
    assert_eq!(
        machine.joints_now(),
        machine.trajectory().last().expect("a sample").joints
    );
    while !ended_cleanly(&machine) {
        step(&mut machine, StepMode::Over);
    }
    let stepped = machine.into_report();
    assert_eq!(fly_bys(&stepped.log), 0, "{:#?}", stepped.log);
    assert_eq!(
        stepped
            .log
            .iter()
            .filter(|l| l.starts_with("MoveL"))
            .count(),
        3
    );
    // Stopping at both corners takes longer than flying by them.
    assert!(
        stepped.cycle_time_s > plain.cycle_time_s + 0.01,
        "{} s stepped, {} s in one go",
        stepped.cycle_time_s,
        plain.cycle_time_s
    );
    // A run that goes on without steps blends again.
    let mut machine = prog.machine(IoSetup::default());
    step(&mut machine, StepMode::Into);
    machine.start(None).expect("goes on");
    machine.advance_to_end();
    assert_eq!(
        prog.canonical(machine.exec_log()),
        prog.canonical(&plain.exec_log)
    );
}

#[test]
fn a_statement_a_loop_runs_again_is_a_step() {
    // A loop on one line: each pass is a step, not the whole loop.
    let prog = Prog::new(
        "VAR num n := 0;",
        "  WHILE n < 3 DO n := n + 1; ENDWHILE\n  TPWrite \"n \"\\Num:=n;",
        "",
    );
    let mut machine = prog.machine(IoSetup::default());
    step(&mut machine, StepMode::Into);
    assert_eq!(machine.instructions(), 0);
    let mut passes = 0;
    while prog.pp(&machine).starts_with("WHILE") {
        step(&mut machine, StepMode::Into);
        passes += 1;
        assert!(passes < 10, "the loop is stepped pass by pass");
    }
    // Three passes, and the look at the condition that ends the loop.
    assert_eq!(passes, 4);
    assert_eq!(prog.pp(&machine), "TPWrite \"n \"\\Num:=n;");
}

#[test]
fn a_loop_over_several_lines_is_stepped_line_by_line() {
    let prog = Prog::new(
        "VAR num n := 0;",
        "  FOR i FROM 1 TO 2 DO\n    n := n + i;\n  ENDFOR\n  TPWrite \"n \"\\Num:=n;",
        "",
    );
    let mut machine = prog.machine(IoSetup::default());
    let mut seen = Vec::new();
    loop {
        step(&mut machine, StepMode::Into);
        if ended_cleanly(&machine) {
            break;
        }
        seen.push(prog.pp(&machine));
        assert!(seen.len() < 20, "{seen:#?}");
    }
    // The loop's line once for each look at its condition, its body once
    // for each pass.
    assert_eq!(
        seen,
        [
            "FOR i FROM 1 TO 2 DO",
            "n := n + i;",
            "FOR i FROM 1 TO 2 DO",
            "n := n + i;",
            "FOR i FROM 1 TO 2 DO",
            "TPWrite \"n \"\\Num:=n;",
        ]
    );
    assert_eq!(tp_lines(machine.log()), ["n 3"]);
}

#[test]
fn a_step_from_the_middle_of_a_move_lets_the_robot_finish_it() {
    let prog = Prog::new(
        JOINTS,
        "  MoveAbsJ jA, v500, fine, tool0;\n  MoveAbsJ jB, v500, fine, tool0;\n  TPWrite \"done\";",
        "",
    );
    let plain = prog.run(IoSetup::default());
    let first_end = plain.marks[0].t_end;
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(micros(first_end / 2.0));
    machine.stop(StopMode::Stop).expect("stops");
    // The interpreter is ahead of the robot: on the next move.
    assert_eq!(prog.pp(&machine), "MoveAbsJ jB, v500, fine, tool0;");
    // To the next move: the robot finishes the move it is on, and the run
    // stops before the one that follows.
    step(&mut machine, StepMode::Motion);
    assert!(stopped(&machine, StopReason::StepDone));
    assert_eq!(prog.pp(&machine), "MoveAbsJ jB, v500, fine, tool0;");
    assert_eq!(machine.instructions(), 1);
    assert_eq!(machine.clock_s(), first_end);
    assert_eq!(machine.motion_marks().len(), 1);
    // A step into from the middle of a move finishes it and runs the
    // statement the program pointer is on.
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(micros(first_end / 2.0));
    machine.stop(StopMode::Stop).expect("stops");
    step(&mut machine, StepMode::Into);
    assert_eq!(prog.pp(&machine), "TPWrite \"done\";");
    assert_eq!(machine.motion_marks().len(), 2);
    assert_eq!(machine.clock_s(), plain.marks[1].t_end);
}

#[test]
fn step_never_stops_inside_a_trap() {
    let prog = Prog::new(
        "VAR intnum t1;",
        "  CONNECT t1 WITH tr;\n  ITimer \\Single, 0.5, t1;\n  WaitTime 1;\n  TPWrite \"after\";",
        "TRAP tr\n  TPWrite \"trap 1\";\n  TPWrite \"trap 2\";\nENDTRAP",
    );
    let plain = prog.run(IoSetup::default());
    let mut machine = prog.machine(IoSetup::default());
    for _ in 0..3 {
        step(&mut machine, StepMode::Into);
    }
    assert_eq!(prog.pp(&machine), "WaitTime 1;");
    assert!(machine.report().traps.is_empty());
    // The trap routine starts during the step that waits, and runs whole
    // as a part of it.
    step(&mut machine, StepMode::Into);
    assert!(stopped(&machine, StopReason::StepDone));
    assert_eq!(prog.pp(&machine), "TPWrite \"after\";");
    assert_eq!(machine.now_us(), 1_000_000);
    assert_eq!(machine.call_depth(), 1);
    assert_eq!(tp_lines(machine.log()), ["trap 1", "trap 2"]);
    let traps = machine.report().traps;
    assert_eq!(traps.len(), 1);
    assert_eq!((traps[0].t_start, traps[0].t_end), (0.5, 0.5));
    step(&mut machine, StepMode::Into);
    assert!(ended_cleanly(&machine));
    assert_eq!(
        prog.canonical(machine.exec_log()),
        prog.canonical(&plain.exec_log)
    );
}

/// `main` orders a timer and waits; the trap routine waits a second
/// between two lines.
fn waiting_trap() -> Prog {
    Prog::new(
        "VAR intnum t1;",
        "  CONNECT t1 WITH tr;\n  ITimer \\Single, 0.5, t1;\n  WaitTime 3;\n  TPWrite \"after\";",
        "TRAP tr\n  TPWrite \"trap 1\";\n  WaitTime 1;\n  TPWrite \"trap 2\";\nENDTRAP",
    )
}

#[test]
fn stop_inside_a_trap_resumes_the_trap() {
    let prog = waiting_trap();
    let plain = prog.run(IoSetup::default());
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(1_000_000);
    machine.stop(StopMode::Stop).expect("stops");
    // The trap routine is on top, in its wait.
    assert_eq!(machine.call_depth(), 2);
    let at = machine.program_pointer().expect("a pointer");
    assert_eq!(prog.module.routines[at.routine].name.display, "tr");
    assert_eq!(prog.pp(&machine), "WaitTime 1;");
    assert_eq!(tp_lines(machine.log()), ["trap 1"]);
    let running = machine.report().traps;
    assert_eq!(running.len(), 1);
    assert!(running[0].t_end.is_nan(), "it still runs");
    machine.start(None).expect("goes on");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    let report = machine.into_report();
    assert_eq!(tp_lines(&report.log), ["trap 1", "trap 2", "after"]);
    assert_eq!(
        (
            report.traps[0].intno,
            report.traps[0].t_start,
            report.traps[0].t_end
        ),
        (1, 0.5, 1.5)
    );
    assert_eq!(
        prog.canonical(&report.exec_log),
        prog.canonical(&plain.exec_log)
    );
}

// ---- The program pointer -------------------------------------------------------

#[test]
fn pp_to_main_resets_the_stack_and_keeps_module_data() {
    let prog = Prog::new(
        "VAR num n := 0;",
        "  n := n + 1;\n  TPWrite \"n \"\\Num:=n;\n  Deep;",
        "PROC Deep()\n  WaitTime 5;\nENDPROC",
    );
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(1_000_000);
    assert_eq!(machine.call_depth(), 2);
    // Not while it runs.
    let refused = machine.pp_to_main().expect_err("it runs");
    assert_eq!(refused.kind, ServiceErrorKind::InvalidState);
    machine.stop(StopMode::Stop).expect("stops");
    machine.pp_to_main().expect("the pointer moves");
    assert!(stopped(&machine, StopReason::PpMoved));
    assert_eq!(machine.call_depth(), 1);
    assert_eq!(prog.pp(&machine), "n := n + 1;");
    assert_eq!(machine.now_us(), 1_000_000);
    assert_eq!(
        machine.clock_s(),
        1.0,
        "the wait of the aborted routine is gone"
    );
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Control),
        [(
            1_000_000,
            "pp moved to main (t=1.000 s, 0 record(s) after it abandoned)".to_owned()
        )]
    );
    // Stopped, it does not run on its own.
    machine.advance_to_us(2_000_000);
    assert_eq!(machine.now_us(), 1_000_000);
    machine.start(None).expect("starts at main");
    machine.advance_to_us(1_500_000);
    // The module's data kept its value: the second pass counts on.
    assert_eq!(tp_lines(machine.log()), ["n 1", "n 2"]);
    assert_eq!(machine.call_depth(), 2);
    assert_eq!(
        machine.clock_s(),
        6.0,
        "the new wait began at the move's time"
    );
    assert_log_rules(machine.exec_log(), machine.log());
    // The run that began with the move of the pointer took five seconds.
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(
        machine.log().last().map(String::as_str),
        Some("program ended: cycle time 5.000 s")
    );
    assert_eq!(machine.report().cycle_time_s, 6.0, "the whole time");
}

#[test]
fn pp_to_routine_refuses_required_parameters() {
    let prog = Prog::new(
        "VAR num n := 0;",
        "  n := 1;",
        "PROC Needs(num k)\n  n := k;\nENDPROC\nFUNC num Twice(num k)\n  RETURN 2 * k;\nENDFUNC\n\
         TRAP tr\n  n := 9;\nENDTRAP\nPROC PathA()\n  TPWrite \"in A\";\nENDPROC",
    );
    let mut machine = prog.machine(IoSetup::default());
    let needs = machine.pp_to_routine("Needs").expect_err("parameters");
    assert_eq!(needs.kind, ServiceErrorKind::Refused);
    assert_eq!(
        needs.message,
        "'Needs' takes required parameters and cannot be an entry point"
    );
    for name in ["Twice", "tr"] {
        let refused = machine.pp_to_routine(name).expect_err("not a procedure");
        assert_eq!(refused.kind, ServiceErrorKind::Refused, "{name}");
        assert!(refused.message.ends_with("is not a procedure"), "{refused}");
    }
    let unknown = machine.pp_to_routine("PathB").expect_err("no such routine");
    assert_eq!(unknown.kind, ServiceErrorKind::NotFound);
    assert_eq!(unknown.message, "no routine named 'PathB' in the module");
    // A refusal changes nothing.
    assert_eq!(*machine.state(), MachineState::Ready);
    assert!(machine.exec_log().is_empty());
    // A procedure without parameters is where the program then starts
    // (names are matched without regard to case).
    machine.pp_to_routine("patha").expect("the pointer moves");
    assert!(stopped(&machine, StopReason::PpMoved));
    assert_eq!(prog.pp(&machine), "TPWrite \"in A\";");
    machine.start(None).expect("starts");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(
        machine.log(),
        [
            "pp moved to PathA (t=0.000 s, 0 record(s) after it abandoned)",
            "program started: PathA",
            "TPWrite: in A",
            "program ended: cycle time 0.000 s",
        ]
    );
}

/// Four lines to put the cursor on, and an error handler.
fn lines() -> Prog {
    Prog::new(
        "VAR num n := 0;",
        "  TPWrite \"a\";\n  TPWrite \"b\";\n  TPWrite \"c\";\n  TPWrite \"d\";\nERROR\n  TPWrite \
         \"handler\";\n  RETURN;",
        "",
    )
}

#[test]
fn pp_to_cursor_lands_on_the_statement_of_that_line() {
    let prog = lines();
    let mut machine = prog.machine(IoSetup::default());
    // The cursor at the start of the line (before its indent): the
    // statement of that line.
    machine
        .pp_to_cursor(prog.line_start("TPWrite \"c\""))
        .expect("the pointer moves");
    assert!(stopped(&machine, StopReason::PpMoved));
    assert_eq!(prog.pp(&machine), "TPWrite \"c\";");
    machine.start(None).expect("starts");
    machine.advance_to_end();
    assert_eq!(tp_lines(machine.log()), ["c", "d"]);
    // After the program's end, to the cursor again, at the statement
    // itself.
    machine
        .pp_to_cursor(prog.offset("TPWrite \"d\""))
        .expect("the pointer moves");
    machine.start(None).expect("starts");
    machine.advance_to_end();
    assert_eq!(tp_lines(machine.log()), ["c", "d", "d"]);
    // Past the start of the line's statement nothing starts on that line.
    let inside = machine
        .pp_to_cursor(prog.offset("TPWrite \"b\"") + 3)
        .expect_err("inside a statement");
    assert_eq!(inside.kind, ServiceErrorKind::NotFound);
    assert_eq!(
        inside.message,
        "no statement of main starts at or after that position on its line"
    );
    // A handler is not where a program starts.
    let handler = machine
        .pp_to_cursor(prog.line_start("TPWrite \"handler\""))
        .expect_err("in the error handler");
    assert_eq!(handler.kind, ServiceErrorKind::Refused);
    assert!(handler.message.contains("handler of main"), "{handler}");
    assert!(ended_cleanly(&machine), "a refusal changes nothing");
}

#[test]
fn pp_to_cursor_outside_a_routine_body_is_not_found() {
    let prog = lines();
    let mut machine = prog.machine(IoSetup::default());
    for offset in [
        0,
        prog.offset("VAR num n"),
        prog.offset("ENDMODULE"),
        prog.text.len() + 100,
    ] {
        let refused = machine.pp_to_cursor(offset).expect_err("no routine there");
        assert_eq!(refused.kind, ServiceErrorKind::NotFound, "offset {offset}");
        assert_eq!(
            refused.message,
            "that position is in no routine: the program pointer goes to a statement of a \
             procedure"
        );
    }
    assert_eq!(*machine.state(), MachineState::Ready);
    assert!(machine.exec_log().is_empty());
}

#[test]
fn pp_move_mid_path_truncates_the_trajectory_and_logs_it() {
    let prog = zoned_chain();
    let mut plain = prog.machine(IoSetup::default());
    plain.advance_to_end();
    let marks = plain.motion_marks().to_vec();
    let on_p2 = mark_of(&prog, &marks, "MoveL p2");

    let mut machine = prog.machine(IoSetup::default());
    let at = middle_us(&on_p2);
    machine.advance_to_us(at);
    machine.stop(StopMode::Stop).expect("stops");
    let now = seconds(at);
    let joints = machine.joints_now();
    let later = machine
        .exec_log()
        .records()
        .iter()
        .filter(|r| r.t_us > at)
        .count();
    // The lines of the two moves the robot has not finished.
    assert_eq!(later, 2);
    assert!(machine.clock_s() > now, "the path is planned to its end");
    machine.pp_to_main().expect("the pointer moves");

    // The robot stands where its path had it; nothing is planned past now.
    assert_eq!(machine.clock_s(), now);
    assert_eq!(machine.joints_now(), joints);
    let last = *machine.trajectory().last().expect("a sample");
    assert_eq!((last.t, last.joints), (now, joints));
    assert!(machine.trajectory().iter().all(|s| s.t <= now));
    let report = machine.report();
    assert_eq!(report.final_joints, joints);
    assert_eq!(report.cycle_time_s, now);
    assert!(report.tcp_trace.iter().all(|s| s.t <= now));
    assert_eq!(report.tcp_trace.last().map(|s| s.t), Some(now));
    // The move that was cut short ends now; the one after it never began.
    assert_eq!(machine.motion_marks().len(), 3);
    assert_eq!(machine.motion_marks()[2].t_start, on_p2.t_start);
    assert_eq!(machine.motion_marks()[2].t_end, now);
    assert!(report.marks.iter().all(|m| m.t_end <= now));
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Control),
        [(
            at,
            format!("pp moved to main (t={now:.3} s, 2 record(s) after it abandoned)")
        )]
    );
    assert_eq!(prog.pp(&machine), "MoveJ p0, v1000, fine, tool0;");

    // The program starts again from where the robot stands.
    machine.start(None).expect("starts");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    let report = machine.into_report();
    assert!(report.trajectory.windows(2).all(|w| w[0].t <= w[1].t));
    assert_eq!(report.final_joints, plain.report().final_joints);
    assert_eq!(
        report
            .log
            .iter()
            .filter(|l| l.starts_with("MoveJ p0"))
            .count(),
        2
    );
    assert_log_rules(&report.exec_log, &report.log);
}

#[test]
fn pp_move_removes_move_records_of_the_abandoned_chain_and_numbers_lines_without_gaps() {
    let prog = zoned_chain();
    let mut plain = prog.machine(IoSetup::default());
    plain.advance_to_end();
    let marks = plain.motion_marks().to_vec();

    let mut machine = prog.machine(IoSetup::default());
    let at = middle_us(&mark_of(&prog, &marks, "MoveL p2"));
    machine.advance_to_us(at);
    machine.stop(StopMode::Stop).expect("stops");
    let moves = |m: &Machine| -> Vec<String> {
        records_of(m.exec_log(), LogKind::Move)
            .into_iter()
            .map(|(_, text)| text.split(':').next().unwrap_or_default().to_owned())
            .collect()
    };
    assert_eq!(
        moves(&machine),
        ["MoveJ p0", "MoveL p1", "MoveL p2", "MoveL p3"]
    );
    let before = machine.exec_log().len();
    machine.pp_to_main().expect("the pointer moves");
    // The moves the robot will not make are out of the log.
    assert_eq!(moves(&machine), ["MoveJ p0", "MoveL p1"]);
    assert!(machine.exec_log().records().iter().all(|r| r.t_us <= at));
    // Two records out, the record of the move in.
    assert_eq!(machine.exec_log().len(), before - 2 + 1);
    // Lines are numbered by position: 1, 2, 3, ... without a gap.
    let lines = machine.exec_log().canonical_lines(&prog.module, None);
    for (i, line) in lines.iter().enumerate() {
        let seq = line.split(' ').nth(1).expect("a sequence number");
        assert_eq!(seq, (i + 1).to_string(), "{line}");
    }
    assert_log_rules(machine.exec_log(), machine.log());
    assert_eq!(machine.report().log.len(), machine.log().len());
}

#[test]
fn pp_move_removes_later_records_wherever_they_stand() {
    // The times of a log are not sorted: an input that comes while the
    // robot moves is written after the line of that move, with an earlier
    // time. A move of the program pointer between the two takes the move's
    // line out and leaves the input's.
    let prog = Prog::new(
        JOINTS,
        "  MoveAbsJ jB, v500, fine, tool0;\n  TPWrite \"arrived\";",
        "",
    );
    let io = || inputs(&[(0.3, "diEye", 1.0)]);
    let plain = prog.run(io());
    let arrival = plain.marks[0].t_end;
    assert!(arrival > 0.6, "the move takes {arrival} s");
    assert_log_rules(&plain.exec_log, &plain.log);

    let mut machine = prog.machine(io());
    machine.advance_to_us(500_000);
    machine.stop(StopMode::Stop).expect("stops");
    let kinds = |m: &Machine| -> Vec<(LogKind, u64)> {
        m.exec_log()
            .records()
            .iter()
            .map(|r| (r.kind, r.t_us))
            .collect()
    };
    // In the order of execution: the move's line (at the move's end), then
    // the input (at its own, earlier time).
    assert_eq!(
        kinds(&machine),
        [
            (LogKind::Start, 0),
            (LogKind::Exec, 0),
            (LogKind::Move, micros(arrival)),
            (LogKind::Io, 300_000),
        ]
    );
    machine.pp_to_main().expect("the pointer moves");
    // A cut at the first later record would have taken the input along.
    assert_eq!(
        kinds(&machine),
        [
            (LogKind::Start, 0),
            (LogKind::Exec, 0),
            (LogKind::Io, 300_000),
            (LogKind::Control, 500_000),
        ]
    );
    assert_eq!(
        machine.log(),
        [
            "program started: main",
            "Input diEye := 1 (rule 1, t=0.300 s)",
            "pp moved to main (t=0.500 s, 1 record(s) after it abandoned)",
        ]
    );
    // The input happened: its value and its place in the trace stay.
    assert_eq!(machine.signal("diEye"), Some(1.0));
    assert_eq!(machine.io_trace().len(), 1);
    machine.start(None).expect("starts");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_log_rules(machine.exec_log(), machine.log());
}

#[test]
fn start_after_error_needs_a_pp_move() {
    let prog = Prog::new(
        "VAR num pass := 0;",
        "  pass := pass + 1;\n  IF pass = 1 THEN\n    RAISE 5;\n  ENDIF\n  TPWrite \"pass \
         \"\\Num:=pass;",
        "",
    );
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_end();
    let MachineState::Ended { error: Some(error) } = machine.state().clone() else {
        panic!("the run must fail: {:?}", machine.state());
    };
    assert_eq!(error.message, "unhandled error 5");
    // The pointer stays on the failing instruction, and a start is
    // refused.
    assert_eq!(prog.pp(&machine), "RAISE 5;");
    let refused = machine.start(None).expect_err("after an error");
    assert_eq!(refused.kind, ServiceErrorKind::InvalidState);
    assert_eq!(
        refused.message,
        "the program stopped with an error (unhandled error 5); move the program pointer (to \
         main, to a routine or to the cursor) before starting again"
    );
    assert!(machine.start(Some(StepMode::Into)).is_err());
    machine.pp_to_main().expect("the pointer moves");
    assert!(stopped(&machine, StopReason::PpMoved));
    assert!(machine.report().error.is_none());
    machine.start(None).expect("starts again");
    machine.advance_to_end();
    // The module's data was kept: the second pass does not fail.
    assert!(ended_cleanly(&machine));
    assert_eq!(tp_lines(machine.log()), ["pass 2"]);
    // After the clean end the pointer is on main's first statement.
    assert_eq!(prog.pp(&machine), "pass := pass + 1;");
}

#[test]
fn start_after_a_clean_end_runs_the_program_again() {
    // S6: at the end the program pointer is on the first statement of
    // main, and a start runs the program from there, on the data as it is.
    let prog = Prog::new(
        "VAR num n := 0;",
        "  n := n + 1;\n  WaitTime 0.5;\n  TPWrite \"n \"\\Num:=n;",
        "",
    );
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(machine.now_us(), 500_000);
    assert_eq!(prog.pp(&machine), "n := n + 1;");
    let first = machine.log().to_vec();
    assert_eq!(first.len(), 4, "{first:#?}");
    assert_eq!(first[3], "program ended: cycle time 0.500 s");
    // A step out of main is refused, and nothing has changed.
    let refused = machine
        .start(Some(StepMode::Out))
        .expect_err("main has no caller");
    assert_eq!(refused.kind, ServiceErrorKind::Refused);
    assert!(ended_cleanly(&machine));
    assert_eq!(machine.log(), first);

    machine.start(None).expect("the program runs again");
    assert_eq!(*machine.state(), MachineState::Running);
    assert_eq!(machine.call_depth(), 1);
    machine.advance_to_us(700_000);
    assert_eq!(prog.pp(&machine), "WaitTime 0.5;");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(machine.now_us(), 1_000_000);
    // The log goes on: the second run starts where the first ended, the
    // module's data kept its value, and each end gives its run's own time.
    let log = machine.log().to_vec();
    assert_eq!(log.len(), 8, "{log:#?}");
    assert_eq!(log[..4], first[..]);
    assert_eq!(log[4], "program started: main");
    assert_eq!(tp_lines(&log), ["n 1", "n 2"]);
    assert_eq!(log[7], "program ended: cycle time 0.500 s");
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Start),
        [
            (0, "program started: main".to_owned()),
            (500_000, "program started: main".to_owned())
        ]
    );
    // A start is no action that changes a run: no Control record.
    assert!(records_of(machine.exec_log(), LogKind::Control).is_empty());
    assert_eq!(machine.report().cycle_time_s, 1.0, "the whole time");
    assert_log_rules(machine.exec_log(), machine.log());

    // With a step: the first statement runs, and the run stops before the
    // second.
    step(&mut machine, StepMode::Into);
    assert!(stopped(&machine, StopReason::StepDone));
    assert_eq!(prog.pp(&machine), "WaitTime 0.5;");
    assert_eq!(machine.log().len(), 9);
}

#[test]
fn what_an_ended_run_ordered_for_later_comes_in_the_run_after_it() {
    // Nothing is aborted by a clean end, so nothing is taken back at the
    // start that follows: virtual time stood still, and the delayed output
    // comes one second after it was ordered.
    let prog = Prog::new(
        "VAR num pass := 0;",
        "  pass := pass + 1;\n  IF pass = 1 THEN\n    SetDO \\SDelay:=1, doLate, 1;\n  ELSE\n    \
         WaitTime 2;\n  ENDIF",
        "",
    );
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(machine.now_us(), 0);
    assert!(machine.io_trace().is_empty());
    machine.start(None).expect("the program runs again");
    machine.advance_to_us(999_999);
    assert_eq!(machine.signal("doLate"), Some(0.0));
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(machine.signal("doLate"), Some(1.0));
    let trace: Vec<(f64, &str, f64)> = machine
        .io_trace()
        .iter()
        .map(|e| (e.t, e.name.as_str(), e.value))
        .collect();
    assert_eq!(trace, [(1.0, "doLate", 1.0)]);
}

#[test]
fn a_failed_load_is_not_run_on_after_a_pp_move() {
    #[track_caller]
    fn still_refused(machine: &mut Machine, message: &str) {
        let log = machine.log().to_vec();
        assert_eq!(log, [format!("error: {message}")]);
        for _ in 0..2 {
            // The load is tried again and fails again: no program pointer,
            // no start, and the error is not written a second time.
            let refused = machine.pp_to_main().expect_err("the load fails again");
            assert_eq!(refused.kind, ServiceErrorKind::Program);
            assert_eq!(refused.message, message);
            let MachineState::Ended { error: Some(e) } = machine.state() else {
                panic!("still ended with the error: {:?}", machine.state());
            };
            assert_eq!(e.message, message);
            assert_eq!(machine.log(), log);
            let refused = machine.start(None).expect_err("nothing to start");
            assert_eq!(refused.kind, ServiceErrorKind::InvalidState);
        }
        machine.advance_to_end();
        // Nothing ran without the setup.
        assert_eq!(machine.instructions(), 0);
        assert_eq!(machine.log(), log);
        assert_eq!(machine.signal("diA"), None);
    }

    // Two scripted inputs with one number: the I/O setup is refused when
    // the program is loaded.
    let prog = Prog::new("VAR num n := 5;", "  TPWrite \"n \"\\Num:=n;", "");
    let bad = || {
        let mut io = inputs(&[(0.1, "diA", 1.0), (0.2, "diB", 1.0)]);
        io.rules[1].id = 1;
        io
    };
    let message = "the I/O setup cannot be used: two scripted inputs have the number 1: each \
                   needs its own";

    // The load of the first advance fails.
    let mut machine = prog.machine(bad());
    machine.advance_to_end();
    let MachineState::Ended { error: Some(e) } = machine.state().clone() else {
        panic!("the load must fail: {:?}", machine.state());
    };
    assert_eq!(e.message, message);
    still_refused(&mut machine, message);

    // The load of a move of the pointer on a machine that has not run.
    let mut machine = prog.machine(bad());
    let refused = machine.pp_to_main().expect_err("the load fails");
    assert_eq!(
        (refused.kind, refused.message.as_str()),
        (ServiceErrorKind::Program, message)
    );
    still_refused(&mut machine, message);

    // With a setup that can be used the same calls run the program.
    let mut machine = prog.machine(inputs(&[(0.1, "diA", 1.0)]));
    machine.pp_to_main().expect("the pointer moves");
    machine.start(None).expect("starts");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(tp_lines(machine.log()), ["n 5"]);

    // The module's data cannot be given its values: the same, whichever
    // way the load was asked for.
    let prog = Prog::new(
        "CONST num zero := 0;\nVAR num n := 1 / zero;",
        "  TPWrite \"n \"\\Num:=n;",
        "",
    );
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_end();
    let MachineState::Ended { error: Some(e) } = machine.state().clone() else {
        panic!("the load must fail: {:?}", machine.state());
    };
    still_refused(&mut machine, &e.message);
    let mut machine = prog.machine(IoSetup::default());
    let refused = machine.pp_to_main().expect_err("the load fails");
    assert_eq!(
        (refused.kind, refused.message.as_str()),
        (ServiceErrorKind::Program, e.message.as_str())
    );
    still_refused(&mut machine, &e.message);
}

#[test]
fn a_routine_that_ran_no_statement_is_not_aborted() {
    // Whether a routine is aborted is a matter of what ran, not of what
    // was started, stopped or stepped.
    let prog = Prog::new(
        "VAR num n := 0;",
        "  n := 1;\n  n := 2;\nUNDO\n  TPWrite \"undo main\";",
        "",
    );
    let controls = |m: &Machine| -> Vec<String> {
        records_of(m.exec_log(), LogKind::Control)
            .into_iter()
            .map(|(_, text)| text)
            .collect()
    };
    let moved = "pp moved to main (t=0.000 s, 0 record(s) after it abandoned)";
    let mut machine = prog.machine(IoSetup::default());
    // The first step of a machine that has not run stops before the first
    // statement: main is on the stack and has run nothing.
    step(&mut machine, StepMode::Into);
    assert!(stopped(&machine, StopReason::StepDone));
    assert_eq!(machine.instructions(), 0);
    machine.pp_to_main().expect("the pointer moves");
    assert_eq!(controls(&machine), [moved]);
    // Started and stopped with no time between: nothing ran either.
    machine.start(None).expect("starts");
    machine.stop(StopMode::Stop).expect("stops");
    assert!(stopped(&machine, StopReason::User));
    machine.pp_to_main().expect("the pointer moves");
    assert_eq!(controls(&machine), [moved, moved]);
    assert!(tp_lines(machine.log()).is_empty());
    // One statement later main is a routine that ran: its handler runs.
    step(&mut machine, StepMode::Into);
    assert_eq!(prog.pp(&machine), "n := 2;");
    assert_eq!(machine.instructions(), 1);
    machine.pp_to_main().expect("the pointer moves");
    assert_eq!(tp_lines(machine.log()), ["undo main"]);
    assert_eq!(
        controls(&machine)[2],
        "pp moved to main (t=0.000 s, 0 record(s) after it abandoned, UNDO handlers run: main)"
    );
    // And the new activation has run nothing again.
    machine.pp_to_main().expect("the pointer moves");
    assert_eq!(tp_lines(machine.log()), ["undo main"]);
}

#[test]
fn pp_move_runs_undo_handlers_innermost_first() {
    // "The UNDO handler is executed automatically if the routine is
    // aborted" (kernel 3HAC050946-001 rev L p. 14).
    let prog = Prog::new(
        "",
        "  A;\nUNDO\n  TPWrite \"undo main\";",
        "PROC A()\n  B;\nUNDO\n  TPWrite \"undo A\";\nENDPROC\n\
         PROC B()\n  WaitTime 5;\nUNDO\n  TPWrite \"undo B\";\nENDPROC",
    );
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(1_000_000);
    machine.stop(StopMode::Stop).expect("stops");
    assert_eq!(machine.call_depth(), 3);
    machine.pp_to_main().expect("the pointer moves");
    // B's handler, then A's, then main's, each in its own routine and at
    // the time of the move; then the record of the move.
    let tail: Vec<(u64, LogKind, &str, String)> = machine
        .exec_log()
        .records()
        .iter()
        .filter(|r| r.kind != LogKind::Exec)
        .skip(1)
        .map(|r| {
            let routine = r.routine.map_or("-", |i| {
                prog.module.routines[i as usize].name.display.as_str()
            });
            (r.t_us, r.kind, routine, r.text.to_string())
        })
        .collect();
    assert_eq!(
        tail,
        [
            (1_000_000, LogKind::Print, "B", "TPWrite: undo B".to_owned()),
            (1_000_000, LogKind::Print, "A", "TPWrite: undo A".to_owned()),
            (
                1_000_000,
                LogKind::Print,
                "main",
                "TPWrite: undo main".to_owned()
            ),
            (
                1_000_000,
                LogKind::Control,
                "-",
                "pp moved to main (t=1.000 s, 0 record(s) after it abandoned, UNDO handlers \
                 run: B, A, main)"
                    .to_owned()
            ),
        ]
    );
    assert_eq!(machine.call_depth(), 1);
    assert_eq!(prog.pp(&machine), "A;");
    // The new activation of main has not run: moving the pointer again
    // aborts nothing.
    machine.pp_to_main().expect("the pointer moves");
    assert_eq!(
        tp_lines(machine.log()),
        ["undo B", "undo A", "undo main"],
        "no handler runs for a routine that never started"
    );
    assert_log_rules(machine.exec_log(), machine.log());
}

#[test]
fn an_undo_handler_may_not_move_the_robot_and_the_others_still_run() {
    let prog = Prog::new(
        JOINTS,
        "  Inner;\nUNDO\n  TPWrite \"undo main\";",
        "PROC Inner()\n  WaitTime 5;\nUNDO\n  TPWrite \"undo Inner\";\n  MoveAbsJ jA, v500, fine, \
         tool0;\n  TPWrite \"not reached\";\nENDPROC",
    );
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(1_000_000);
    machine.stop(StopMode::Stop).expect("stops");
    machine.pp_to_main().expect("the pointer moves");
    assert_eq!(
        machine.log()[1..],
        [
            "TPWrite: undo Inner",
            "error in the UNDO handler of Inner: a move inside an UNDO handler is not run: the \
             handler runs while the program pointer is moved, and the robot stands",
            "TPWrite: undo main",
            "pp moved to main (t=1.000 s, 0 record(s) after it abandoned, UNDO handlers run: \
             Inner, main)",
        ]
    );
    // The robot did not move, and the program can start again.
    assert_eq!(machine.joints_now(), ExecOptions::default().start_joints);
    assert!(machine.motion_marks().is_empty());
    assert!(stopped(&machine, StopReason::PpMoved));
}

#[test]
fn a_wait_in_an_undo_handler_takes_its_time() {
    // An UNDO handler runs to its end in one go, without a point to stop
    // at; a wait in it takes virtual time, and the program starts after it.
    let prog = Prog::new(
        "",
        "  WaitTime 5;\n  TPWrite \"not reached\";\nUNDO\n  WaitTime 2;\n  TPWrite \"undone\";",
        "PROC Next()\n  TPWrite \"next\";\nENDPROC",
    );
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(1_000_000);
    machine.stop(StopMode::Stop).expect("stops");
    machine.pp_to_routine("Next").expect("the pointer moves");
    assert_eq!(machine.now_us(), 1_000_000);
    assert_eq!(machine.clock_s(), 3.0);
    assert_eq!(
        machine.log()[1..],
        [
            "WaitTime 2 s (t=3.000 s)",
            "TPWrite: undone",
            "pp moved to Next (t=1.000 s, 0 record(s) after it abandoned, UNDO handlers run: main)",
        ]
    );
    machine.start(None).expect("starts");
    // The observer has to get to the end of the handler's wait first.
    machine.advance_to_us(2_999_999);
    assert_eq!(tp_lines(machine.log()), ["undone"]);
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(tp_lines(machine.log()), ["undone", "next"]);
    assert_eq!(machine.now_us(), 3_000_000);
    assert_log_rules(machine.exec_log(), machine.log());
}

#[test]
fn an_aborted_routine_gives_back_its_reference_parameters() {
    // By-reference parameters are copies written back at the return (A22).
    // A routine that is aborted writes them back too, the innermost first
    // and after its UNDO handler, so data changed through them keeps the
    // change, as it would through a real reference.
    let prog = Prog::new(
        "VAR num n := 0;",
        "  Outer n;",
        "PROC Outer(INOUT num a)\n  a := a + 1;\n  Inner a;\nENDPROC\n\
         PROC Inner(INOUT num b)\n  b := b + 10;\n  WaitTime 5;\nUNDO\n  b := b + 100;\nENDPROC\n\
         PROC Show()\n  TPWrite \"n \"\\Num:=n;\nENDPROC",
    );
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(1_000_000);
    machine.stop(StopMode::Stop).expect("stops");
    assert_eq!(machine.call_depth(), 3);
    machine.pp_to_routine("Show").expect("the pointer moves");
    machine.start(None).expect("starts");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(tp_lines(machine.log()), ["n 111"]);
}

#[test]
fn pp_move_rolls_back_a_future_input_event() {
    // An input that is still to come when the pointer is moved stays to
    // come.
    let prog = Prog::new("", "  WaitDI diGo, 1;\n  TPWrite \"go\";", "");
    let mut machine = prog.machine(inputs(&[(2.0, "diGo", 1.0)]));
    machine.advance_to_us(500_000);
    machine.stop(StopMode::Stop).expect("stops");
    machine.pp_to_main().expect("the pointer moves");
    assert_eq!(machine.signal("diGo"), Some(0.0));
    assert!(machine.io_trace().is_empty());
    assert!(
        machine
            .exec_log()
            .records()
            .iter()
            .all(|r| r.t_us <= 500_000)
    );
    machine.start(None).expect("starts");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Wait),
        [(
            2_000_000,
            "WaitSignal diGo = 1: 1.500 s (t=2.000 s)".to_owned()
        )]
    );

    // A function called in an expression runs to its return in one step,
    // ahead of the observer: the input at 1 s and the output at 2 s have
    // happened already when the observer is at 0.5 s. A move of the
    // pointer there takes both back; the input, which is the cell's, is
    // still to come.
    let prog = Prog::new(
        "VAR num x := 0;",
        "  x := Slow();\n  TPWrite \"x \"\\Num:=x;\n  WaitTime 1;",
        "FUNC num Slow()\n  WaitTime 2;\n  SetDO doMark, 1;\n  RETURN 7;\nENDFUNC",
    );
    let io = IoSetup {
        rules: vec![
            IoRule {
                id: 1,
                trigger: Trigger::At { t: 1.0 },
                signal: "diGo".to_owned(),
                value: 1.0,
            },
            IoRule {
                id: 2,
                trigger: Trigger::When {
                    signal: "doMark".to_owned(),
                    becomes: 1.0,
                    after_s: 0.25,
                    occurrence: Occurrence::Nth(1),
                },
                signal: "diAck".to_owned(),
                value: 1.0,
            },
        ],
        ..IoSetup::default()
    };
    let mut machine = prog.machine(io);
    machine.advance_to_us(500_000);
    assert_eq!(machine.clock_s(), 2.0, "the function has run to its return");
    assert_eq!(machine.signal("diGo"), Some(1.0));
    assert_eq!(machine.signal("doMark"), Some(1.0));
    assert_eq!(machine.io_trace().len(), 2);
    machine.stop(StopMode::Stop).expect("stops");
    machine.pp_to_main().expect("the pointer moves");
    assert_eq!(machine.signal("diGo"), Some(0.0));
    assert_eq!(machine.signal("doMark"), Some(0.0));
    assert!(machine.io_trace().is_empty());
    assert!(
        machine
            .exec_log()
            .records()
            .iter()
            .all(|r| r.t_us <= 500_000)
    );
    assert_eq!(machine.clock_s(), 0.5);
    assert_eq!(
        machine.log(),
        [
            "program started: main",
            "pp moved to main (t=0.500 s, 5 record(s) after it abandoned)",
        ]
    );
    machine.start(None).expect("starts");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    // Each change once: the input at its own time, the output two seconds
    // after the new start, and the cell's answer to it (the first
    // occurrence again: the count went back with the output).
    let trace: Vec<(f64, &str, f64)> = machine
        .io_trace()
        .iter()
        .map(|e| (e.t, e.name.as_str(), e.value))
        .collect();
    assert_eq!(
        trace,
        [
            (1.0, "diGo", 1.0),
            (2.5, "doMark", 1.0),
            (2.75, "diAck", 1.0)
        ]
    );
    assert_eq!(tp_lines(machine.log()), ["x 7"]);
    assert_log_rules(machine.exec_log(), machine.log());
}

#[test]
fn pp_move_cancels_a_pending_delayed_set_and_ends_a_pulse() {
    let prog = Prog::new(
        "",
        "  SetDO \\SDelay:=3, doLate, 1;\n  PulseDO \\PLength:=2, doPulse;\n  WaitTime 10;",
        "PROC Idle()\n  WaitTime 10;\nENDPROC",
    );
    // Left alone, the pulse ends at 2 s and the delayed change comes at 3 s.
    let plain = prog.run(IoSetup::default());
    let plain_trace: Vec<(f64, &str, f64)> = plain
        .io_trace
        .iter()
        .map(|e| (e.t, e.name.as_str(), e.value))
        .collect();
    assert_eq!(
        plain_trace,
        [
            (0.0, "doPulse", 1.0),
            (2.0, "doPulse", 0.0),
            (3.0, "doLate", 1.0)
        ]
    );

    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(1_000_000);
    assert_eq!(machine.signal("doPulse"), Some(1.0));
    machine.stop(StopMode::Stop).expect("stops");
    machine.pp_to_routine("Idle").expect("the pointer moves");
    // The pulse that was running ended with the move, and the log says so.
    assert_eq!(machine.signal("doPulse"), Some(0.0));
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Io),
        [
            (0, "SetDO doLate := 1 in 3.000 s (t=0.000 s)".to_owned()),
            (0, "Set doPulse := 1 (pulse of 2 s, t=0.000 s)".to_owned()),
            (
                1_000_000,
                "Set doPulse := 0 (pulse ended by the program pointer move, t=1.000 s)".to_owned()
            ),
        ]
    );
    machine.start(None).expect("starts");
    machine.advance_to_us(8_000_000);
    // The delayed change never comes, and the pulse has no second end.
    assert_eq!(machine.signal("doLate"), Some(0.0));
    let trace: Vec<(f64, &str, f64)> = machine
        .io_trace()
        .iter()
        .map(|e| (e.t, e.name.as_str(), e.value))
        .collect();
    assert_eq!(trace, [(0.0, "doPulse", 1.0), (1.0, "doPulse", 0.0)]);
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert!(
        !machine
            .log()
            .iter()
            .any(|l| l.contains("come after the end of the run")),
        "nothing the program ordered is left over: {:#?}",
        machine.log()
    );
}

#[test]
fn pp_move_deletes_interrupt_connections() {
    let prog = Prog::new(
        "VAR intnum tick;\nVAR num ticks := 0;",
        "  CONNECT tick WITH trTick;\n  ITimer 1, tick;\n  WaitTime 10;",
        "PROC Idle()\n  WaitTime 10;\nENDPROC\n\
         PROC Again()\n  CONNECT tick WITH trTick;\n  ITimer 1, tick;\n  WaitTime 3.5;\nENDPROC\n\
         TRAP trTick\n  ticks := ticks + 1;\n  TPWrite \"tick \"\\Num:=ticks;\nENDTRAP",
    );
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(2_500_000);
    assert_eq!(tp_lines(machine.log()), ["tick 1", "tick 2"]);
    machine.stop(StopMode::Stop).expect("stops");
    machine.pp_to_routine("Idle").expect("the pointer moves");
    machine.start(None).expect("starts");
    machine.advance_to_us(8_000_000);
    // No timer ran out in the 5.5 s Idle has waited: the order is gone.
    assert_eq!(*machine.state(), MachineState::Running);
    assert_eq!(tp_lines(machine.log()), ["tick 1", "tick 2"]);
    assert_eq!(machine.report().traps.len(), 2);
    // So is the connection: the program connects and orders the interrupt
    // again, with a new number. (The variable still holds the old one,
    // which names nothing any more; were it still connected, CONNECT
    // would fail with ERR_ALRDYCNT.)
    machine.stop(StopMode::Stop).expect("stops");
    machine.pp_to_routine("Again").expect("the pointer moves");
    machine.start(None).expect("starts");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(
        tp_lines(machine.log()),
        ["tick 1", "tick 2", "tick 3", "tick 4", "tick 5"]
    );
    let traps: Vec<(u32, f64)> = machine
        .report()
        .traps
        .iter()
        .map(|run| (run.intno, run.t_start))
        .collect();
    assert_eq!(traps, [(1, 1.0), (1, 2.0), (2, 9.0), (2, 10.0), (2, 11.0)]);
}

#[test]
fn a_trap_abandoned_by_a_pp_move_stays_in_the_list_and_ends_there() {
    let prog = waiting_trap();
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(1_000_000);
    machine.stop(StopMode::Stop).expect("stops");
    assert_eq!(machine.call_depth(), 2, "the trap routine runs");
    machine.pp_to_main().expect("the pointer moves");
    // The run of the trap routine stays in the list and ends at the time
    // of the move; it never returned, so the log has no such line.
    let traps = |m: &Machine| -> Vec<(u32, String, f64, f64)> {
        m.report()
            .traps
            .iter()
            .map(|run| (run.intno, run.trap.clone(), run.t_start, run.t_end))
            .collect()
    };
    assert_eq!(traps(&machine), [(1, "tr".to_owned(), 0.5, 1.0)]);
    let returned = |m: &Machine| m.log().iter().filter(|l| l.contains("returned")).count();
    assert_eq!(returned(&machine), 0);
    assert_eq!(machine.call_depth(), 1);
    // The program runs again: its timer is ordered anew and the trap
    // routine runs to its return this time.
    machine.start(None).expect("starts");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(
        traps(&machine),
        [
            (1, "tr".to_owned(), 0.5, 1.0),
            (2, "tr".to_owned(), 1.5, 2.5)
        ]
    );
    assert_eq!(returned(&machine), 1);
    assert_eq!(
        tp_lines(machine.log()),
        ["trap 1", "trap 1", "trap 2", "after"]
    );
    assert_log_rules(machine.exec_log(), machine.log());
}

// ---- The motion pointer ----------------------------------------------------------

#[test]
fn motion_pointer_stays_on_the_last_move_during_a_wait() {
    let prog = Prog::new(
        JOINTS,
        "  MoveAbsJ jA, v500, fine, tool0;\n  WaitTime 2;\n  MoveAbsJ jB, v500, fine, tool0;",
        "",
    );
    let plain = prog.run(IoSetup::default());
    let first_end = plain.marks[0].t_end;
    let mut machine = prog.machine(IoSetup::default());
    assert_eq!(machine.motion_pointer(), None);
    machine.advance_to_us(micros(first_end / 2.0));
    assert_eq!(
        prog.mp(&machine).as_deref(),
        Some("MoveAbsJ jA, v500, fine, tool0;")
    );
    // In the wait after the move the robot stands, and the motion pointer
    // stays where it was; the program pointer is on the wait.
    machine.advance_to_us(micros(first_end + 1.0));
    assert_eq!(prog.pp(&machine), "WaitTime 2;");
    assert_eq!(
        prog.mp(&machine).as_deref(),
        Some("MoveAbsJ jA, v500, fine, tool0;")
    );
    let on_first = machine.motion_pointer().expect("a pointer");
    assert_eq!((on_first.t_start, on_first.t_end), (0.0, first_end));
    machine.advance_to_us(micros(first_end + 2.0) + 100_000);
    assert_eq!(
        prog.mp(&machine).as_deref(),
        Some("MoveAbsJ jB, v500, fine, tool0;")
    );
    machine.advance_to_end();
    assert_eq!(
        prog.mp(&machine).as_deref(),
        Some("MoveAbsJ jB, v500, fine, tool0;")
    );
}

#[test]
fn motion_pointer_ignores_signal_and_wait_marks() {
    let prog = Prog::new(
        JOINTS,
        "  MoveAbsJ jA, v500, fine, tool0;\n  SetDO doLamp, 1;\n  WaitTime 1;\n  SetDO doLamp, \
         0;\n  WaitTime 1;",
        "",
    );
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    // Five instructions left a mark; one of them is a move.
    assert_eq!(machine.marks().len(), 5);
    assert_eq!(machine.motion_marks().len(), 1);
    assert_eq!(
        prog.mp(&machine).as_deref(),
        Some("MoveAbsJ jA, v500, fine, tool0;")
    );
    assert_eq!(
        machine.motion_pointer(),
        machine.motion_marks().first().copied()
    );
}

// ---- The speed override ------------------------------------------------------------

/// Two joint moves with a wait between them.
fn two_moves() -> Prog {
    Prog::new(
        JOINTS,
        "  MoveAbsJ jA, v500, fine, tool0;\n  WaitTime 0.5;\n  MoveAbsJ jB, v500, fine, tool0;\n  \
         TPWrite \"done\";",
        "",
    )
}

/// How long each mark of a report lasts.
fn durations(report: &RunReport) -> Vec<f64> {
    report.marks.iter().map(|m| m.t_end - m.t_start).collect()
}

#[test]
fn speed_override_50_changes_motion_times_only() {
    let prog = two_moves();
    let full = prog.run(IoSetup::default());
    let half = execute(
        &prog.module,
        &RobotModel::irb4600_40_255(),
        &ExecOptions {
            speed_override: 0.5,
            ..ExecOptions::default()
        },
    );
    // The same statements and events, in the same order and places.
    let shape = |log: &ExecLog| -> Vec<(LogKind, Option<u32>, usize)> {
        log.records()
            .iter()
            .map(|r| (r.kind, r.routine, r.span.start))
            .collect()
    };
    assert_eq!(shape(&half.exec_log), shape(&full.exec_log));
    // Both moves take longer; the wait takes its 0.5 s in both.
    let (full_d, half_d) = (durations(&full), durations(&half));
    assert_eq!(full_d.len(), 3);
    assert!(half_d[0] > 1.5 * full_d[0], "{half_d:?} against {full_d:?}");
    assert!(half_d[2] > 1.5 * full_d[2], "{half_d:?} against {full_d:?}");
    assert!((full_d[1] - 0.5).abs() < 1e-9 && (half_d[1] - 0.5).abs() < 1e-9);
    assert!(half.overrides.is_empty() && full.overrides.is_empty());

    // Changed during the wait: the first move as at 100 %, the second as
    // at 50 %, and one record of the change.
    let mut machine = prog.machine(IoSetup::default());
    let in_wait = micros(full.marks[0].t_end + 0.25);
    machine.advance_to_us(in_wait);
    assert_eq!(prog.pp(&machine), "WaitTime 0.5;");
    machine.set_speed_override(50).expect("50 % is allowed");
    assert_eq!(machine.speed_override_pct(), 50);
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    let changed = machine.into_report();
    let changed_d = durations(&changed);
    assert_eq!(changed.marks[0], full.marks[0]);
    assert!((changed_d[1] - 0.5).abs() < 1e-9);
    // The same move planned at the same speed: the same duration, to the
    // rounding of the sums of its start time.
    assert!(
        (changed_d[2] - half_d[2]).abs() < 1e-9,
        "{} s against {} s",
        changed_d[2],
        half_d[2]
    );
    assert_eq!(
        records_of(&changed.exec_log, LogKind::Control),
        [(
            in_wait,
            format!("speed override 50 % (t={:.3} s)", seconds(in_wait))
        )]
    );
    // But for that record, the same statements and events again.
    let mut without = shape(&changed.exec_log);
    without.retain(|(kind, ..)| *kind != LogKind::Control);
    assert_eq!(without, shape(&full.exec_log));
    assert_log_rules(&changed.exec_log, &changed.log);
}

#[test]
fn override_change_applies_to_the_next_planned_motion() {
    let prog = Prog::new(
        JOINTS,
        "  MoveAbsJ jA, v500, fine, tool0;\n  MoveAbsJ jB, v500, fine, tool0;",
        "",
    );
    let full = prog.run(IoSetup::default());
    let mut machine = prog.machine(IoSetup::default());
    // While the robot is on the first move.
    machine.advance_to_us(micros(full.marks[0].t_end / 2.0));
    machine.set_speed_override(50).expect("allowed");
    machine.advance_to_end();
    let changed = machine.into_report();
    // The move that was planned keeps its time; the next one is slower.
    assert_eq!(changed.marks[0], full.marks[0]);
    assert_eq!(changed.marks[1].t_start, full.marks[1].t_start);
    let (slow, fast) = (durations(&changed)[1], durations(&full)[1]);
    assert!(slow > 1.5 * fast, "{slow} s against {fast} s");
}

#[test]
fn override_change_inside_a_flushed_chain_waits_for_the_next_plan() {
    // Five zoned moves planned as one path, then a move of its own.
    let prog = Prog::new(
        &targets(),
        "  MoveJ p0, v1000, fine, tool0;\n  MoveL p1, v500, z10, tool0;\n  MoveL p2, v500, z10, \
         tool0;\n  MoveL p3, v500, z10, tool0;\n  MoveL p4, v500, z10, tool0;\n  MoveL p5, v500, \
         fine, tool0;\n  MoveL p4, v500, fine, tool0;",
        "",
    );
    let full = prog.run(IoSetup::default());
    assert_eq!(full.marks.len(), 7);
    let mut machine = prog.machine(IoSetup::default());
    // On the second move of the chain.
    machine.advance_to_us(middle_us(&full.marks[2]));
    machine.set_speed_override(25).expect("allowed");
    machine.advance_to_end();
    let changed = machine.into_report();
    // The whole chain was planned before the change: all of its five
    // moves keep their times.
    assert_eq!(changed.marks[..6], full.marks[..6]);
    // The move after it was executed after the change.
    let (slow, fast) = (durations(&changed)[6], durations(&full)[6]);
    assert!(slow > 2.0 * fast, "{slow} s against {fast} s");
    // Each move's mark carries the override it was planned with: 100 %
    // for the chain, also for the three moves the robot began after the
    // change, and 25 % for the move that was executed after it.
    let planned = |report: &RunReport| -> Vec<Option<f64>> {
        report.marks.iter().map(|m| m.speed_override).collect()
    };
    let at = seconds(middle_us(&full.marks[2]));
    assert!(changed.marks[3..6].iter().all(|m| m.t_start > at));
    assert_eq!(planned(&changed)[..6], [Some(1.0); 6]);
    assert_eq!(planned(&changed)[6], Some(0.25));
    assert_eq!(planned(&full), [Some(1.0); 7]);
}

#[test]
fn a_mark_carries_the_override_its_move_was_planned_with() {
    // What is not a move has none; a run started at an override carries
    // that one; a change reaches the moves executed after it.
    let prog = two_moves();
    let planned = |report: &RunReport| -> Vec<Option<f64>> {
        report.marks.iter().map(|m| m.speed_override).collect()
    };
    let full = prog.run(IoSetup::default());
    assert_eq!(planned(&full), [Some(1.0), None, Some(1.0)]);
    let half = execute(
        &prog.module,
        &RobotModel::irb4600_40_255(),
        &ExecOptions {
            speed_override: 0.5,
            ..ExecOptions::default()
        },
    );
    assert_eq!(planned(&half), [Some(0.5), None, Some(0.5)]);
    // Set before the first start (not among the report's changes), then
    // changed during the wait.
    let mut machine = prog.machine(IoSetup::default());
    machine.set_speed_override(50).expect("allowed");
    machine.advance_to_us(micros(half.marks[0].t_end + 0.25));
    assert_eq!(prog.pp(&machine), "WaitTime 0.5;");
    machine.set_speed_override(20).expect("allowed");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    let changed = machine.into_report();
    assert_eq!(planned(&changed), [Some(0.5), None, Some(0.2)]);
    assert_eq!(changed.overrides.len(), 1);
}

#[test]
fn override_zero_is_refused() {
    let prog = two_moves();
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(100_000);
    for pct in [0, 101, 255] {
        let refused = machine.set_speed_override(pct).expect_err("out of range");
        assert_eq!(refused.kind, ServiceErrorKind::Refused, "{pct}");
        assert!(refused.message.contains("give 1 to 100"), "{refused}");
    }
    // The value it has changes nothing either.
    machine
        .set_speed_override(100)
        .expect("it is 100 % already");
    assert_eq!(machine.speed_override_pct(), 100);
    assert!(machine.overrides().is_empty());
    assert!(records_of(machine.exec_log(), LogKind::Control).is_empty());
    machine.advance_to_end();
    let plain = prog.run(IoSetup::default());
    assert_same_report(&machine.into_report(), &plain, "refused overrides");
}

#[test]
fn override_replay_at_the_same_microsecond_is_byte_identical() {
    let prog = two_moves();
    // In steps of a display frame: the change lands on whatever time the
    // first frame at or after 0.4 s ends at.
    let mut framed = prog.machine(IoSetup::default());
    let mut t_us = 0;
    while framed.now_us() < 400_000 {
        t_us += 16_667;
        framed.advance_to_us(t_us);
    }
    let at = framed.now_us();
    assert_eq!(at, 24 * 16_667);
    framed.set_speed_override(50).expect("allowed");
    while !matches!(framed.state(), MachineState::Ended { .. }) {
        t_us += 16_667;
        framed.advance_to_us(t_us);
    }
    // Replayed: straight to that microsecond, the same change, to the end.
    let mut replay = prog.machine(IoSetup::default());
    replay.advance_to_us(at);
    replay.set_speed_override(50).expect("allowed");
    replay.advance_to_end();
    assert_eq!(
        prog.canonical(replay.exec_log()),
        prog.canonical(framed.exec_log())
    );
    assert_eq!(replay.overrides(), framed.overrides());
    assert_eq!(replay.overrides(), [(at, 50)]);
    assert_same_report(&replay.into_report(), &framed.into_report(), "the replay");
    // One microsecond later is another run: the record says so.
    let mut later = prog.machine(IoSetup::default());
    later.advance_to_us(at + 1);
    later.set_speed_override(50).expect("allowed");
    later.advance_to_end();
    assert_eq!(later.overrides(), [(at + 1, 50)]);
}

#[test]
fn report_overrides_list_each_change() {
    let prog = two_moves();
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(100_000);
    machine.set_speed_override(50).expect("allowed");
    machine.advance_to_us(200_000);
    machine.set_speed_override(25).expect("allowed");
    machine.stop(StopMode::Stop).expect("stops");
    // Also while the run is stopped.
    machine.set_speed_override(100).expect("allowed");
    machine.start(None).expect("goes on");
    machine.advance_to_end();
    let want = [(100_000, 50), (200_000, 25), (200_000, 100)];
    assert_eq!(machine.overrides(), want);
    assert_eq!(machine.report().overrides, want);
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Control),
        [
            (100_000, "speed override 50 % (t=0.100 s)".to_owned()),
            (200_000, "speed override 25 % (t=0.200 s)".to_owned()),
            (200_000, "speed override 100 % (t=0.200 s)".to_owned()),
        ]
    );
    assert_eq!(machine.into_report().overrides, want);
    assert!(prog.run(IoSetup::default()).overrides.is_empty());
}

#[test]
fn an_override_set_before_the_first_start_is_the_one_the_run_starts_with() {
    let prog = two_moves();
    let half = execute(
        &prog.module,
        &RobotModel::irb4600_40_255(),
        &ExecOptions {
            speed_override: 0.5,
            ..ExecOptions::default()
        },
    );
    // Before the start: stored, not written and not listed, so the run is
    // the run of the option, and its log begins with the program's start.
    let mut machine = prog.machine(IoSetup::default());
    machine.set_speed_override(50).expect("allowed");
    assert_eq!(machine.speed_override_pct(), 50);
    assert!(machine.overrides().is_empty());
    assert!(machine.exec_log().records().is_empty());
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(machine.log()[0], "program started: main");
    assert!(records_of(machine.exec_log(), LogKind::Control).is_empty());
    assert!(machine.overrides().is_empty());
    assert_same_report(&machine.report(), &half, "the override of before the start");

    // After the end: written and listed at the time of the end, and in
    // force for the run that a start begins then.
    let end = machine.now_us();
    machine.set_speed_override(100).expect("allowed");
    assert_eq!(machine.overrides(), [(end, 100)]);
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Control),
        [(
            end,
            format!("speed override 100 % (t={:.3} s)", seconds(end))
        )]
    );
    machine.start(None).expect("the program runs again");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    let report = machine.into_report();
    // The move from jA to jB, at 50 % in the first run and at 100 % now.
    let d = durations(&report);
    assert_eq!(d.len(), 6);
    assert!(d[2] > 1.5 * d[5], "{} s against {} s", d[2], d[5]);
    assert_log_rules(&report.exec_log, &report.log);
}

#[test]
fn pp_move_keeps_the_closest_approach_of_the_path_the_robot_made() {
    let prog = zoned_chain();
    let plain = prog.run(IoSetup::default());
    assert_eq!(plain.closest.len(), 3);
    let on_p2 = mark_of(&prog, &plain.marks, "MoveL p2");
    let whole = &plain.closest[1];
    assert_eq!(whole.target, "p2");
    // In the middle of the move to p2, before it comes closest to any of
    // the three singularities (it does so near its end).
    let at = middle_us(&on_p2);
    let now = seconds(at);
    for (_, when) in [whole.wrist, whole.shoulder, whole.elbow] {
        assert!(when > now, "planned for {when} s, cut at {now} s");
    }
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(at);
    machine.stop(StopMode::Stop).expect("stops");
    assert_eq!(machine.report().closest, plain.closest);
    machine.pp_to_main().expect("the pointer moves");
    let report = machine.report();
    // The moves the robot began: p1 as it was, p2 cut short; p3 is gone.
    assert_eq!(report.closest.len(), 2, "{:#?}", report.closest);
    assert_eq!(report.closest[0], plain.closest[0]);
    let made = &report.closest[1];
    assert_eq!((made.target.as_str(), made.span), ("p2", whole.span));
    let robot = RobotModel::irb4600_40_255();
    for kind in kine::ik::SingularityKind::ALL {
        let (distance, when) = made.of(kind);
        // Nothing of the part of the path the robot did not make: no time
        // after the cut, and no distance smaller than the path's own.
        assert!(on_p2.t_start <= when && when <= now, "{kind:?} at {when} s");
        assert!(distance >= whole.of(kind).0, "{kind:?}: {distance}");
        // The smallest reading of the joints the robot went through (the
        // same function on the same samples, so the same number).
        let lowest = report
            .trajectory
            .iter()
            .filter(|s| s.t >= on_p2.t_start)
            .filter_map(|s| kine::ik::singularity_distance(&robot, &s.joints))
            .map(|d| d.of(kind))
            .fold(f64::INFINITY, f64::min);
        assert_eq!(distance, lowest, "{kind:?}");
    }
}

/// The events a machine gives out, sorted into their three kinds.
#[derive(Default)]
struct Events {
    signals: Vec<(f64, String, f64)>,
    lines: Vec<String>,
    states: Vec<MachineSnapshot>,
}

impl Events {
    fn take(&mut self, machine: &mut Machine) {
        for event in machine.take_events() {
            match event {
                MachineEvent::Signal(e) => self.signals.push((e.t, e.name, e.value)),
                MachineEvent::Record(r) => self.lines.push(r.text.to_string()),
                MachineEvent::State(s) => self.states.push(s),
                other => panic!("an event this test does not know: {other:?}"),
            }
        }
    }
}

fn sorted(lines: &[String]) -> Vec<String> {
    let mut lines = lines.to_vec();
    lines.sort();
    lines
}

/// A move of about a second, an input that comes while the robot is on
/// it, and a line when it has arrived.
fn move_with_an_input() -> (Prog, IoSetup) {
    let prog = Prog::new(
        JOINTS,
        "  MoveAbsJ jB, v500, fine, tool0;\n  TPWrite \"arrived\";",
        "",
    );
    (prog, inputs(&[(0.3, "diEye", 1.0)]))
}

#[test]
fn events_are_given_out_once_when_the_observer_has_got_to_them() {
    let (prog, io) = move_with_an_input();
    let plain = prog.run(io.clone());
    assert!(plain.marks[0].t_end > 0.6);
    let mut machine = prog.machine(io);
    // Before anything has run: what the machine shows, once.
    let first = machine.take_events();
    assert_eq!(first, [MachineEvent::State(machine.snapshot())]);
    let shown = machine.snapshot();
    assert_eq!(shown.state, MachineState::Ready);
    assert_eq!((shown.now_us, shown.call_depth), (0, 0));
    assert_eq!(shown.motion_pointer, None);
    assert_eq!(shown.speed_override_pct, 100);
    assert!(machine.take_events().is_empty());

    let mut events = Events::default();
    machine.advance_to_us(200_000);
    events.take(&mut machine);
    // The move is planned and its line is in the log, stamped with its
    // end: it is no event before the robot has arrived.
    assert!(machine.log().iter().any(|l| l.starts_with("MoveAbsJ jB")));
    assert_eq!(events.lines, ["program started: main"]);
    assert!(events.signals.is_empty());
    assert_eq!(events.states.len(), 1);
    let running = &events.states[0];
    assert_eq!(running.state, MachineState::Running);
    assert_eq!(running.now_us, 200_000);
    assert_eq!(running.joints, machine.joints_now());
    assert_eq!(running.motion_pointer, machine.motion_pointer());
    assert!(running.motion_pointer.is_some());
    assert_eq!(running.program_pointer, machine.program_pointer());
    assert_eq!(prog.pp(&machine), "TPWrite \"arrived\";");

    machine.advance_to_us(500_000);
    events.take(&mut machine);
    // The input came at 0.3 s. Nothing a state event tells has changed.
    assert_eq!(events.signals, [(0.3, "diEye".to_owned(), 1.0)]);
    assert_eq!(events.lines[1..], ["Input diEye := 1 (rule 1, t=0.300 s)"]);
    assert_eq!(events.states.len(), 1);

    machine.advance_to_end();
    events.take(&mut machine);
    assert!(machine.take_events().is_empty());
    // Every line of the log and every entry of the trace, each once.
    assert_eq!(sorted(&events.lines), sorted(&plain.log));
    assert_eq!(events.signals.len(), plain.io_trace.len());
    assert_eq!(events.lines.last(), plain.log.last());
    let last = events.states.last().expect("a state at the end");
    assert_eq!(last.state, MachineState::Ended { error: None });
    assert_eq!(last.now_us, machine.now_us());
}

#[test]
fn what_a_pp_move_takes_back_was_never_an_event() {
    let (prog, io) = move_with_an_input();
    let mut machine = prog.machine(io);
    let mut events = Events::default();
    machine.advance_to_us(200_000);
    // The move's line is looked at here and held back: it is later than
    // the observer.
    events.take(&mut machine);
    machine.advance_to_us(500_000);
    // The input's line stands after it in the log and is given out.
    events.take(&mut machine);
    assert_eq!(events.lines.len(), 2);
    machine.stop(StopMode::Stop).expect("stops");
    machine.pp_to_main().expect("the pointer moves");
    // The move's line is gone from the middle of the log: what stands
    // after it is neither given out again nor left out.
    events.take(&mut machine);
    assert_eq!(
        events.lines,
        [
            "program started: main",
            "Input diEye := 1 (rule 1, t=0.300 s)",
            "pp moved to main (t=0.500 s, 1 record(s) after it abandoned)",
        ]
    );
    assert_eq!(events.signals, [(0.3, "diEye".to_owned(), 1.0)]);
    let moved = events.states.last().expect("a state");
    assert_eq!(moved.state, MachineState::Stopped(StopReason::PpMoved));
    assert_eq!(prog.pp(&machine), "MoveAbsJ jB, v500, fine, tool0;");
    assert_eq!(moved.program_pointer, machine.program_pointer());

    machine.start(None).expect("starts");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    events.take(&mut machine);
    // The log as it is now, each line once: the line of the move that was
    // cut short never was an event, the line of the move made after is.
    assert_eq!(sorted(&events.lines), sorted(machine.log()));
    assert_eq!(
        events
            .lines
            .iter()
            .filter(|l| l.starts_with("MoveAbsJ jB"))
            .count(),
        1
    );
    assert_eq!(events.signals.len(), machine.io_trace().len());
}

// ---- What a controller needs of the machine (M4-c5) ------------------------------
//
// The variable watch, running in cycles, a signal set by hand, a stop at
// the program's own stop instruction, and limits that count for each run.

/// What the watch reads of `name`: its type and its literal.
#[track_caller]
fn watched(machine: &Machine, name: &str) -> (String, Option<String>) {
    let w = machine
        .watch(name, None)
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    (w.type_name, w.value)
}

#[test]
fn watch_returns_rapid_literals() {
    // "A string literal is a sequence of zero or more characters enclosed
    // by the double quote character"; a double quote inside "must be
    // written twice" (kernel 3HAC050946-001 rev L p. 25).
    let prog = Prog::new(
        "VAR num nCount := 3;\nVAR num nHalf := 0.5;\nVAR bool bDone := TRUE;\n\
         VAR string sName := \"a \"\"quoted\"\" name\";\n\
         CONST robtarget pHome := [[1100,0,1300.5],[0,0,1,0],[0,-1,0,0],\
         [9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];\n\
         VAR num aTable{3} := [1,2,3];\nVAR num nLater;",
        "  nCount := nCount + 1;\n  WaitTime 1;\n  bDone := FALSE;",
        "",
    );
    let mut machine = prog.machine(IoSetup::default());
    // Before the program is loaded its data has no values.
    assert_eq!(watched(&machine, "nCount"), ("num".to_owned(), None));
    // Module data is read while the program runs.
    machine.advance_to_us(500_000);
    assert_eq!(*machine.state(), MachineState::Running);
    let lit = |s: &str| Some(s.to_owned());
    assert_eq!(watched(&machine, "nCount"), ("num".to_owned(), lit("4")));
    assert_eq!(watched(&machine, "NCOUNT"), ("num".to_owned(), lit("4")));
    assert_eq!(watched(&machine, "nHalf"), ("num".to_owned(), lit("0.5")));
    assert_eq!(watched(&machine, "bDone"), ("bool".to_owned(), lit("TRUE")));
    assert_eq!(
        watched(&machine, "sName"),
        ("string".to_owned(), lit("\"a \"\"quoted\"\" name\""))
    );
    assert_eq!(
        watched(&machine, "pHome"),
        (
            "robtarget".to_owned(),
            lit(
                "[[1100,0,1300.5],[0,0,1,0],[0,-1,0,0],[9000000000,9000000000,9000000000,\
                 9000000000,9000000000,9000000000]]"
            )
        )
    );
    assert_eq!(
        watched(&machine, "aTable"),
        ("num".to_owned(), lit("[1,2,3]"))
    );
    assert_eq!(watched(&machine, "nLater"), ("num".to_owned(), lit("0")));
    let home = machine.watch("pHome", None).expect("pHome");
    assert_eq!(home.routine, None);
    assert_eq!(
        prog.line_at(home.declared.start).get(..21),
        Some("CONST robtarget pHome")
    );
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(
        watched(&machine, "bDone"),
        ("bool".to_owned(), lit("FALSE"))
    );
}

#[test]
fn watch_unknown_symbol_is_not_found() {
    let prog = Prog::new("VAR num nCount := 3;", "  nCount := 4;", "");
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_end();
    let missing = machine.watch("nNothing", None).expect_err("no such data");
    assert_eq!(missing.kind, ServiceErrorKind::NotFound);
    assert_eq!(missing.message, "the program has no data named 'nNothing'");
    // Module data is not a routine's.
    let in_main = machine
        .watch("nCount", Some("main"))
        .expect_err("not data of main");
    assert_eq!(in_main.kind, ServiceErrorKind::NotFound);
    assert_eq!(
        in_main.message,
        "the routine main has no data named 'nCount'"
    );
    assert_eq!(watched(&machine, "nCount").1.as_deref(), Some("4"));
}

#[test]
fn watch_locals_when_stopped() {
    let prog = Prog::new(
        "VAR num nLocal := 100;",
        "  PathA 7;",
        "PROC PathA(num nTimes)\n  VAR num nLocal := 2;\n  nLocal := nLocal + nTimes;\n  \
         WaitTime 1;\n  nLocal := 0;\nENDPROC",
    );
    let path_a = prog
        .module
        .routines
        .iter()
        .position(|r| r.name.identity == "patha")
        .expect("PathA");
    let mut machine = prog.machine(IoSetup::default());
    machine.advance_to_us(500_000);
    // While the program runs: module data only; a routine's data is not
    // read from a program in motion.
    assert_eq!(watched(&machine, "nLocal").1.as_deref(), Some("100"));
    let running = machine.watch("nTimes", None).expect_err("it runs");
    assert_eq!(running.kind, ServiceErrorKind::InvalidState);
    assert!(running.message.contains("not while it runs"), "{running}");

    machine.stop(StopMode::Stop).expect("stops");
    // Stopped inside PathA: its parameter and its own data, which come
    // before module data of the same name.
    let local = machine.watch("nLocal", None).expect("nLocal");
    assert_eq!(local.value.as_deref(), Some("9"));
    assert_eq!(local.routine, Some(path_a));
    let param = machine.watch("nTimes", Some("PathA")).expect("nTimes");
    assert_eq!(
        (param.type_name.as_str(), param.value.as_deref()),
        ("num", Some("7"))
    );
    assert_eq!(param.routine, Some(path_a));
    // Asked for in another routine: not there.
    let in_main = machine
        .watch("nLocal", Some("main"))
        .expect_err("not in main");
    assert_eq!(in_main.kind, ServiceErrorKind::NotFound);

    // With the program pointer in main, PathA's data does not exist.
    machine.pp_to_main().expect("the pointer moves");
    let gone = machine
        .watch("nTimes", None)
        .expect_err("PathA is not running");
    assert_eq!(gone.kind, ServiceErrorKind::InvalidState);
    assert!(
        gone.message.contains("the program pointer is not in it"),
        "{gone}"
    );
    assert_eq!(watched(&machine, "nLocal").1.as_deref(), Some("100"));
}

/// A program of one second a cycle that counts its cycles in module data.
fn counting_cycles() -> Prog {
    Prog::new(
        "VAR num n := 0;",
        "  n := n + 1;\n  WaitTime 1;\n  TPWrite \"cycle \"\\Num:=n;",
        "",
    )
}

#[test]
fn forever_cycle_restarts_main_until_cycle_stop() {
    let prog = counting_cycles();
    let mut machine = prog.machine(IoSetup::default());
    assert!(!machine.run_forever());
    machine.set_run_forever(true);
    machine.advance_to_us(2_500_000);
    // Two cycles are over and the third runs: module data keeps counting.
    assert_eq!(*machine.state(), MachineState::Running);
    assert_eq!(machine.cycle(), 3);
    assert_eq!(watched(&machine, "n").1.as_deref(), Some("3"));
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Control),
        [
            (1_000_000, "cycle 2 started (t=1.000 s)".to_owned()),
            (2_000_000, "cycle 3 started (t=2.000 s)".to_owned()),
        ]
    );
    // Each cycle ends with its own time and starts with its own line.
    assert_eq!(
        records_of(machine.exec_log(), LogKind::End),
        [
            (1_000_000, "program ended: cycle time 1.000 s".to_owned()),
            (2_000_000, "program ended: cycle time 1.000 s".to_owned()),
        ]
    );
    assert_eq!(records_of(machine.exec_log(), LogKind::Start).len(), 3);

    // A stop at the end of the cycle: the third cycle ends, no fourth
    // starts, and the program pointer is on main's first statement.
    machine.stop(StopMode::Cycle).expect("asked for");
    machine.advance_to_end();
    assert!(
        stopped(&machine, StopReason::Cycle),
        "{:?}",
        machine.state()
    );
    assert_eq!(machine.now_us(), 3_000_000);
    assert_eq!(machine.cycle(), 3);
    assert_eq!(prog.pp(&machine), "n := n + 1;");
    assert_eq!(records_of(machine.exec_log(), LogKind::End).len(), 3);
    assert_eq!(records_of(machine.exec_log(), LogKind::Control).len(), 2);
    assert_eq!(tp_lines(machine.log()), ["cycle 1", "cycle 2", "cycle 3"]);
    // Stopped, nothing runs.
    machine.advance_to_us(9_000_000);
    assert_eq!(machine.now_us(), 3_000_000);

    // A start runs the program again; run once, it ends.
    machine.set_run_forever(false);
    machine.start(None).expect("starts again");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(machine.now_us(), 4_000_000);
    assert_eq!(
        tp_lines(machine.log()),
        ["cycle 1", "cycle 2", "cycle 3", "cycle 4"]
    );
    assert_log_rules(machine.exec_log(), machine.log());

    // The cycles do not depend on how the time is cut.
    let run = |chunk_us: u64| {
        let mut m = prog.machine(IoSetup::default());
        m.set_run_forever(true);
        let mut t = 0;
        while t < 2_500_000 {
            t = (t + chunk_us).min(2_500_000);
            m.advance_to_us(t);
        }
        prog.canonical(m.exec_log())
    };
    let whole = run(2_500_000);
    assert_eq!(run(300_000), whole);
    assert_eq!(run(16_667), whole);
    assert_eq!(whole.matches(" control - ").count(), 2, "{whole}");
}

#[test]
fn a_cycle_that_takes_no_time_ends_with_an_error() {
    // Nothing outside the program could ever happen at one instant: a
    // program that ends where it began is not started again for ever.
    let prog = Prog::new("VAR num n := 0;", "  n := n + 1;", "");
    let mut machine = prog.machine(IoSetup::default());
    machine.set_run_forever(true);
    machine.advance_to_end();
    let MachineState::Ended { error: Some(error) } = machine.state() else {
        panic!("{:?}", machine.state());
    };
    assert!(
        error
            .message
            .starts_with("the program ended at the time it began (t=0.000 s)"),
        "{}",
        error.message
    );
    assert_eq!(watched(&machine, "n").1.as_deref(), Some("1"));
    assert_eq!(machine.cycle(), 1);
    // A program that ends itself is not started again either.
    let stops = Prog::new("", "  WaitTime 1;\n  Stop;", "");
    let mut machine = stops.machine(IoSetup::default());
    machine.set_run_forever(true);
    machine.advance_to_end();
    assert!(ended_cleanly(&machine), "{:?}", machine.state());
    assert_eq!(machine.cycle(), 1);
}

/// A program made to run in cycles: `main` connects its interrupt once (a
/// guarded initialization: `init`, with the order of the interrupt in it,
/// runs in the first cycle only), then waits a second; the trap routine
/// counts in module data.
fn connects_once(init: &str) -> Prog {
    Prog::new(
        "VAR intnum irPart;\nVAR bool bInit := FALSE;\nVAR num parts := 0;",
        &format!(
            "  IF NOT bInit THEN\n    CONNECT irPart WITH trPart;\n{init}    bInit := TRUE;\n  \
             ENDIF\n  WaitTime 1;"
        ),
        "TRAP trPart\n  parts := parts + 1;\n  TPWrite \"part \"\\Num:=parts;\nENDTRAP",
    )
}

/// The start times of the trap routines that ran so far.
fn trap_starts(machine: &Machine) -> Vec<f64> {
    machine.report().traps.iter().map(|t| t.t_start).collect()
}

/// A part passes the eye in the middle of each of the first three seconds.
fn a_part_each_second() -> IoSetup {
    inputs(&[
        (0.5, "diPart", 1.0),
        (0.75, "diPart", 0.0),
        (1.5, "diPart", 1.0),
        (1.75, "diPart", 0.0),
        (2.5, "diPart", 1.0),
        (2.75, "diPart", 0.0),
    ])
}

#[test]
fn interrupt_connections_survive_passing_main() {
    // A cycle is not a start from the beginning (A-M4-c5-4): the manual
    // erases interrupts when "the program is restarted from the beginning"
    // (3HAC050917-001 rev AC p. 255) and names "after executing one cycle
    // (passing main)" only where interrupts are permitted again (p. 256).
    // The connection of the first cycle serves every cycle.
    let prog = connects_once("    ISignalDI diPart, 1, irPart;\n");
    let mut machine = prog.machine(a_part_each_second());
    machine.set_run_forever(true);
    machine.advance_to_us(2_900_000);
    assert_eq!(*machine.state(), MachineState::Running);
    assert_eq!(machine.cycle(), 3);
    assert_eq!(tp_lines(machine.log()), ["part 1", "part 2", "part 3"]);
    assert_eq!(trap_starts(&machine), [0.5, 1.5, 2.5]);
    // Nothing was dropped where a cycle ended.
    assert!(
        !machine.log().iter().any(|l| l.contains("dropped")),
        "{:#?}",
        machine.log()
    );
    assert_log_rules(machine.exec_log(), machine.log());

    // A stop at the end of the cycle and a start: the next cycle, on the
    // same connection.
    let mut machine = prog.machine(a_part_each_second());
    machine.set_run_forever(true);
    machine.advance_to_us(600_000);
    machine.stop(StopMode::Cycle).expect("asked for");
    machine.advance_to_end();
    assert!(stopped(&machine, StopReason::Cycle));
    assert_eq!(machine.now_us(), 1_000_000);
    machine.set_run_forever(false);
    machine.start(None).expect("the next cycle");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine), "{:?}", machine.state());
    assert_eq!(machine.now_us(), 2_000_000);
    assert_eq!(trap_starts(&machine), [0.5, 1.5]);
    // The program has ended now (it ran once): a start after that is a
    // start from the beginning, its interrupts are erased, and since the
    // guard in module data still says "connected", nothing answers the
    // third part.
    machine.start(None).expect("from the beginning");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(machine.now_us(), 3_000_000);
    assert_eq!(tp_lines(machine.log()), ["part 1", "part 2"]);
}

#[test]
fn passing_main_permits_interrupts_again() {
    // "IEnable is automatically set ... after executing one cycle (passing
    // main)" (3HAC050917-001 rev AC p. 256). The first cycle disables
    // interrupts and never enables them: the timer that runs out at 0.5 s
    // waits, and its trap routine runs where the second cycle begins.
    let prog = connects_once("    ITimer \\Single, 0.5, irPart;\n    IDisable;\n");
    let mut machine = prog.machine(IoSetup::default());
    machine.set_run_forever(true);
    machine.advance_to_us(900_000);
    assert!(trap_starts(&machine).is_empty());
    machine.advance_to_us(1_500_000);
    assert_eq!(machine.cycle(), 2);
    assert_eq!(trap_starts(&machine), [1.0]);
    assert_eq!(tp_lines(machine.log()), ["part 1"]);
    // Run once, the same program ends with the interrupt still waiting:
    // it is dropped, with its note.
    let mut once = prog.machine(IoSetup::default());
    once.advance_to_end();
    assert!(ended_cleanly(&once));
    assert!(trap_starts(&once).is_empty());
    assert!(
        once.log()
            .iter()
            .any(|l| l.starts_with("note: 1 interrupt(s) still waiting")),
        "{:#?}",
        once.log()
    );
}

#[test]
fn connecting_again_in_the_next_cycle_needs_the_interrupt_deleted() {
    // The other side of the same rule: a program that connects its
    // interrupt variable in every cycle finds it still connected in the
    // second one (ERR_ALRDYCNT), unless it deletes the interrupt first, as
    // programs made for cycles do.
    let body = |first: &str| {
        format!("{first}  CONNECT irTick WITH trTick;\n  ITimer 0.4, irTick;\n  WaitTime 1;")
    };
    let trap = "TRAP trTick\n  ticks := ticks + 1;\nENDTRAP";
    let decls = "VAR intnum irTick;\nVAR num ticks := 0;";
    let again = Prog::new(decls, &body(""), trap);
    let mut machine = again.machine(IoSetup::default());
    machine.set_run_forever(true);
    // (To a time, not to the end: a machine that let the second cycle
    // connect again would run in cycles for ever.)
    machine.advance_to_us(5_000_000);
    let MachineState::Ended { error: Some(error) } = machine.state() else {
        panic!("{:?}", machine.state());
    };
    assert!(error.message.contains("ERR_ALRDYCNT"), "{}", error.message);
    assert_eq!(machine.now_us(), 1_000_000);
    assert_eq!(machine.cycle(), 2);
    // Run once it is sound, and so is a start after its end (from the
    // beginning: the interrupts were erased).
    let mut once = again.machine(IoSetup::default());
    once.advance_to_end();
    assert!(ended_cleanly(&once), "{:?}", once.state());
    once.start(None).expect("from the beginning");
    once.advance_to_end();
    assert!(ended_cleanly(&once), "{:?}", once.state());

    let deletes = Prog::new(decls, &body("  IDelete irTick;\n"), trap);
    let mut machine = deletes.machine(IoSetup::default());
    machine.set_run_forever(true);
    machine.advance_to_us(2_500_000);
    assert_eq!(*machine.state(), MachineState::Running);
    assert_eq!(machine.cycle(), 3);
    // The timer of each cycle: at 0.4 and 0.8 s after the cycle began.
    assert_eq!(watched(&machine, "ticks").1.as_deref(), Some("5"));
}

#[test]
fn motion_settings_start_anew_at_each_cycle() {
    // The acceleration is set once, in the first cycle. The motion
    // settings are at their defaults at every cycle (A-M4-c5-5, an
    // assumption: the manual's list of when AccSet's defaults are set,
    // 3HAC050917-001 rev AC p. 28, does not name passing main), so the
    // second cycle's move to jB is the move of a program that never set
    // it. The move to jB is the same move in every cycle: from jA.
    let decls = format!("{JOINTS}\nVAR bool bInit := FALSE;");
    let body = |init: &str| {
        format!(
            "  IF NOT bInit THEN\n{init}    bInit := TRUE;\n  ENDIF\n  MoveAbsJ jA, v7000, fine, \
             tool0;\n  MoveAbsJ jB, v7000, fine, tool0;"
        )
    };
    // How long the move to jB took in the first two cycles.
    let to_jb = |prog: &Prog| -> [f64; 2] {
        let mut machine = prog.machine(IoSetup::default());
        machine.set_run_forever(true);
        let mut t_us = 0;
        while machine.cycle() < 3 {
            t_us += 100_000;
            machine.advance_to_us(t_us);
            assert!(t_us < 120_000_000, "{:?}", machine.state());
        }
        let took: Vec<f64> = machine
            .motion_marks()
            .iter()
            .filter(|m| prog.line_at(m.span.start).contains("jB"))
            .map(|m| m.t_end - m.t_start)
            .collect();
        [took[0], took[1]]
    };
    let slowed = to_jb(&Prog::new(&decls, &body("    AccSet 20, 20;\n"), ""));
    let plain = to_jb(&Prog::new(&decls, &body(""), ""));
    // In the first cycle the setting makes the move slower; in the second
    // the move takes what it takes without it, to the rounding of the sums
    // of its start time.
    assert!(
        slowed[0] > plain[0] * 1.05,
        "{} s with the acceleration set, {} s without",
        slowed[0],
        plain[0]
    );
    assert!(
        (slowed[1] - plain[1]).abs() < 1e-9,
        "{} s in the second cycle after the first set the acceleration, {} s without",
        slowed[1],
        plain[1]
    );
    assert!((plain[0] - plain[1]).abs() < 1e-9, "{plain:?}");
}

/// The entries of the I/O trace that were set by hand: time, name, value.
fn set_by_hand(machine: &Machine) -> Vec<(f64, String, f64)> {
    machine
        .io_trace()
        .iter()
        .filter(|e| e.source == virtual_controller::io::IoSource::Forced)
        .map(|e| (e.t, e.name.clone(), e.value))
        .collect()
}

#[test]
fn blocked_waitdi_is_reevaluated_on_resume() {
    // "If program execution is stopped, and later restarted, the
    // instruction evaluates the current value of the signal. Any change
    // during program stop is rejected" (3HAC050917-001 rev AC pp. 1027,
    // 1033).
    let prog = Prog::new("", "  WaitDI diGo, 1;\n  TPWrite \"go\";", "");
    // The cell would set the input at 10 s.
    let mut machine = prog.machine(inputs(&[(10.0, "diGo", 1.0)]));
    machine.advance_to_us(500_000);
    machine.stop(StopMode::Stop).expect("stops");

    // Set and taken back while the program is stopped: the wait does not
    // see it.
    assert_eq!(machine.set_signal("diGo", 1.0), Ok(true));
    assert_eq!(machine.signal("diGo"), Some(1.0));
    assert_eq!(machine.set_signal("DIGO", 0.0), Ok(true));
    machine.start(None).expect("goes on");
    machine.advance_to_us(600_000);
    assert_eq!(*machine.state(), MachineState::Running);
    assert_eq!(prog.pp(&machine), "WaitDI diGo, 1;");
    assert!(records_of(machine.exec_log(), LogKind::Wait).is_empty());

    // Set while the program is stopped and left: the wait reads it at the
    // start and is over there, 9.4 s before the cell's own input.
    machine.stop(StopMode::Stop).expect("stops");
    assert_eq!(machine.set_signal("diGo", 1.0), Ok(true));
    // The value it has already: nothing happens and nothing is written.
    assert_eq!(machine.set_signal("diGo", 1.0), Ok(false));
    machine.start(None).expect("goes on");
    machine.advance_to_us(600_000);
    assert!(ended_cleanly(&machine), "{:?}", machine.state());
    assert_eq!(machine.now_us(), 600_000);
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Wait),
        [(
            600_000,
            "WaitSignal diGo = 1: 0.600 s (t=0.600 s)".to_owned()
        )]
    );
    assert_eq!(tp_lines(machine.log()), ["go"]);
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Control),
        [
            (
                500_000,
                "signal diGo set to 1 by hand (t=0.500 s)".to_owned()
            ),
            (
                500_000,
                "signal diGo set to 0 by hand (t=0.500 s)".to_owned()
            ),
            (
                600_000,
                "signal diGo set to 1 by hand (t=0.600 s)".to_owned()
            ),
        ]
    );
    assert_eq!(
        set_by_hand(&machine),
        [
            (0.5, "diGo".to_owned(), 1.0),
            (0.5, "diGo".to_owned(), 0.0),
            (0.6, "diGo".to_owned(), 1.0),
        ]
    );
    // The cell's input at 10 s never came: the run was over.
    assert_eq!(machine.io_trace().len(), 3);
    assert_log_rules(machine.exec_log(), machine.log());

    // What cannot be set is refused with its reason, and changes nothing.
    let unknown = machine.set_signal("diNothing", 1.0).expect_err("unknown");
    assert_eq!(unknown.kind, ServiceErrorKind::NotFound);
    let two = machine
        .set_signal("diGo", 2.0)
        .expect_err("not a digital value");
    assert_eq!(two.kind, ServiceErrorKind::Refused);
    assert!(two.message.contains("a digital signal is 0 or 1"), "{two}");
    assert_eq!(machine.io_trace().len(), 3);
}

#[test]
fn a_signal_set_by_hand_is_answered_by_the_cell() {
    // The cell reacts to a value set by hand as to any change: 0.2 s after
    // doFeed becomes 1 it sets diPart.
    let io = IoSetup {
        rules: vec![IoRule {
            id: 1,
            trigger: Trigger::When {
                signal: "doFeed".to_owned(),
                becomes: 1.0,
                after_s: 0.2,
                occurrence: Occurrence::Every,
            },
            signal: "diPart".to_owned(),
            value: 1.0,
        }],
        ..IoSetup::default()
    };
    let prog = Prog::new(
        "",
        "  WaitTime 1;\n  WaitDI diPart, 1;\n  TPWrite \"part\";",
        "",
    );
    let mut machine = prog.machine(io);
    // Before the first start the program is loaded for it; the signals
    // are listed with their values, sorted by name.
    assert!(machine.signals().is_empty());
    assert_eq!(machine.set_signal("diPart", 0.0), Ok(false));
    let names: Vec<(String, f64)> = machine
        .signals()
        .into_iter()
        .map(|s| (s.name, s.value))
        .collect();
    assert_eq!(
        names,
        [("diPart".to_owned(), 0.0), ("doFeed".to_owned(), 0.0)]
    );
    assert!(machine.log().is_empty());

    machine.advance_to_us(500_000);
    // While it runs.
    assert_eq!(machine.set_signal("doFeed", 1.0), Ok(true));
    machine.advance_to_end();
    assert!(ended_cleanly(&machine), "{:?}", machine.state());
    let trace: Vec<(f64, &str, f64)> = machine
        .io_trace()
        .iter()
        .map(|e| (e.t, e.name.as_str(), e.value))
        .collect();
    assert_eq!(trace, [(0.5, "doFeed", 1.0), (0.7, "diPart", 1.0)]);
    assert_eq!(
        machine.io_trace()[1].source,
        virtual_controller::io::IoSource::Rule(1)
    );
    // The wait began at 1 s with the input already there.
    assert_eq!(
        records_of(machine.exec_log(), LogKind::Wait)
            .last()
            .map(|(t, _)| *t),
        Some(1_000_000)
    );
    assert_eq!(
        machine.log().first().map(String::as_str),
        Some("program started: main")
    );
}

/// [`Prog::new`] for RobotWare 6, where `Break` is the instruction that
/// stops execution (the frontend's default target reads it as the loop
/// keyword).
fn rw6_prog(decls: &str, body: &str) -> Prog {
    let text = format!("MODULE MainModule\n{decls}\nPROC main()\n{body}\nENDPROC\nENDMODULE\n");
    let target = rapid_core::target::Target::parse("6.10.01").expect("a RobotWare 6 target");
    let parsed = rapid_core::parser::parse_module_for(&text, &target);
    let ast = parsed
        .module
        .unwrap_or_else(|| panic!("does not parse: {:?}\n{text}", parsed.diagnostics));
    let problems: Vec<_> = rapid_core::check::check_module_for(&ast, &target)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(problems.is_empty(), "{problems:?}\n{text}");
    let lowered = rapid_core::lower::lower_module(&ast);
    let module = lowered
        .module
        .unwrap_or_else(|| panic!("does not lower: {:?}", lowered.diagnostics));
    Prog {
        text,
        module: Arc::new(module),
    }
}

#[test]
fn a_break_stops_a_machine_somebody_can_start_again() {
    let prog = rw6_prog("VAR num n := 0;", "  n := 1;\n  Break;\n  n := 2;");
    // A run nobody acts on writes its note and goes on.
    let plain = prog.run(IoSetup::default());
    assert!(plain.error.is_none());
    assert!(plain.log.contains(&"Break (t=0.000 s)".to_owned()));

    let mut machine = prog.machine(IoSetup::default());
    assert!(!machine.program_stops());
    machine.set_program_stops(true);
    machine.advance_to_end();
    assert!(
        stopped(&machine, StopReason::Program),
        "{:?}",
        machine.state()
    );
    assert_eq!(prog.pp(&machine), "n := 2;");
    assert_eq!(watched(&machine, "n").1.as_deref(), Some("1"));
    machine.start(None).expect("goes on");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine));
    assert_eq!(watched(&machine, "n").1.as_deref(), Some("2"));
    // The stop wrote nothing: the log is the plain run's.
    assert_eq!(
        prog.canonical(machine.exec_log()),
        prog.canonical(&plain.exec_log)
    );
}

#[test]
fn the_limits_count_for_each_run_of_the_program() {
    // Each run waits one second longer than the one before. The limits
    // (2.5 s of virtual time, 5 instructions) hold for one run each: the
    // second run, which ends at 3 s after 6 instructions in all, is
    // sound; the third, of 3 s, is not.
    let prog = Prog::new(
        "VAR num n := 0;",
        "  n := n + 1;\n  WaitTime n;\n  TPWrite \"ran\";",
        "",
    );
    let opts = ExecOptions {
        max_virtual_s: 2.5,
        max_instructions: 5,
        ..ExecOptions::default()
    };
    let mut machine = prog.machine_with(opts);
    machine.advance_to_end();
    assert!(ended_cleanly(&machine), "{:?}", machine.state());
    assert_eq!(machine.now_us(), 1_000_000);
    machine.start(None).expect("the second run");
    machine.advance_to_end();
    assert!(ended_cleanly(&machine), "{:?}", machine.state());
    assert_eq!(machine.now_us(), 3_000_000);
    assert_eq!(machine.instructions(), 6);
    machine.start(None).expect("the third run");
    machine.advance_to_end();
    let MachineState::Ended { error: Some(error) } = machine.state() else {
        panic!("{:?}", machine.state());
    };
    assert_eq!(error.message, "virtual time limit exceeded (2.5 s)");
    assert_eq!(tp_lines(machine.log()), ["ran", "ran"]);
}
