//! The virtual controller behind the controller services trait
//! (`controller-api`): what the application, and a mock of a real
//! controller's web services, reach of it.
//!
//! The programs are RAPID text built by a `ProgramBuilder` the tests
//! supply (the frontend is a dev-dependency of this crate; the engine
//! itself takes IR only). Times of programs without motion are sums of
//! short decimal numbers and are asserted exactly; a run with a move is
//! compared with another run made in the same test.
//!
//! Run: `cargo test -p virtual-controller --test controller`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use controller_api::{
    ControllerEvent, ErrorKind, ExecState, ModuleSource, OperatingMode, ProgramSource,
    RobotController, RunMode, SourcePos, StartMode, StepMode, StopCause, StopMode, SymbolRef,
};
use kine::model::RobotModel;
use rapid_core::diag::Severity;
use station_model::scene::Pose;
use virtual_controller::controller::{
    BuiltProgram, MANUAL_REDUCED_MAX_PCT, MAX_PACE_SLICE_US, Pace, ProgramBuilder, SourceMap,
    VirtualController,
};
use virtual_controller::exec::{ExecOptions, execute};
use virtual_controller::io::{IoRule, IoSetup, IoSource, Occurrence, Trigger};

// ---- Helpers -----------------------------------------------------------------

/// Builds one module of RAPID text for RobotWare 6, with the simulated
/// cell it was given.
struct RapidBuilder {
    io: IoSetup,
}

impl ProgramBuilder for RapidBuilder {
    fn build(&self, program: &ProgramSource) -> Result<BuiltProgram, Vec<String>> {
        let [source] = program.modules.as_slice() else {
            return Err(vec!["these tests load one module".to_owned()]);
        };
        let target = rapid_core::target::Target::parse("6.10.01").expect("RobotWare 6");
        let parsed = rapid_core::parser::parse_module_for(&source.text, &target);
        let mut problems: Vec<String> = parsed
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| d.message.clone())
            .collect();
        let Some(ast) = parsed.module else {
            return Err(problems);
        };
        problems.extend(
            rapid_core::check::check_module_for(&ast, &target)
                .into_iter()
                .filter(|d| d.severity == Severity::Error)
                .map(|d| d.message),
        );
        if !problems.is_empty() {
            return Err(problems);
        }
        let Some(module) = rapid_core::lower::lower_module(&ast).module else {
            return Err(vec!["the module does not lower".to_owned()]);
        };
        Ok(BuiltProgram {
            module: Arc::new(module),
            map: SourceMap::single(&source.name, &source.text),
            robotware: Some("6.10.01".to_owned()),
            options: ExecOptions {
                io: self.io.clone(),
                ..ExecOptions::default()
            },
            source_hash: [0; 32],
        })
    }
}

fn robot() -> RobotModel {
    RobotModel::irb4600_40_255()
}

/// Where the robot of these tests stands.
const START: [f64; 6] = [0.1, 0.2, -0.1, 0.0, 0.5, 0.0];

/// A controller with a builder for the cell `io`, run on request only.
fn controller(io: IoSetup) -> VirtualController {
    let mut c = VirtualController::new(robot(), Pose::IDENTITY, START)
        .with_builder(Box::new(RapidBuilder { io }));
    c.set_pace(Pace::Manual);
    c
}

/// `text` as the one module `MainModule` of a program.
fn source(text: &str) -> ProgramSource {
    ProgramSource {
        task: "T_ROB1".to_owned(),
        modules: vec![ModuleSource {
            name: "MainModule".to_owned(),
            text: text.to_owned(),
        }],
    }
}

/// The line (from 1) of `text` that holds `needle`.
fn line_of(text: &str, needle: &str) -> u32 {
    let at = text
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} is not in the program"));
    u32::try_from(text[..at].matches('\n').count() + 1).unwrap()
}

/// A gripper handshake without motion: every time is a sum of short
/// decimals.
const GRIP: &str = "MODULE MainModule\n  VAR num nCount := 0;\n  PROC main()\n    SetDO doGrip, 1;\n    \
                    WaitTime 0.5;\n    nCount := nCount + 1;\n    WaitDI diClosed, 1;\n    SetDO \
                    doGrip, 0;\n    TPWrite \"done\";\n  ENDPROC\nENDMODULE\n";

/// The cell of [`GRIP`]: 0.75 s after the gripper is told to close, it
/// reports closed.
fn grip_cell() -> IoSetup {
    IoSetup {
        rules: vec![IoRule {
            id: 1,
            trigger: Trigger::When {
                signal: "doGrip".to_owned(),
                becomes: 1.0,
                after_s: 0.75,
                occurrence: Occurrence::Every,
            },
            signal: "diClosed".to_owned(),
            value: 1.0,
        }],
        ..IoSetup::default()
    }
}

/// One long wait.
const WAITS: &str = "MODULE MainModule\n  VAR num n := 0;\n  PROC main()\n    n := n + 1;\n    WaitTime \
                     5;\n    TPWrite \"over\";\n  ENDPROC\nENDMODULE\n";

/// Two joint moves.
const MOVES: &str = "MODULE MainModule\n  CONST jointtarget jA := [[30,10,0,0,40,0],[9E9,9E9,9E9,9E9,9E9,9E9]];\n  \
                     CONST jointtarget jB := [[-20,20,10,0,30,0],[9E9,9E9,9E9,9E9,9E9,9E9]];\n  PROC \
                     main()\n    MoveAbsJ jA, v500, fine, tool0;\n    MoveAbsJ jB, v500, fine, \
                     tool0;\n  ENDPROC\nENDMODULE\n";

/// The virtual time of a state, in whole microseconds.
fn now_us(c: &dyn RobotController) -> u64 {
    let s = c.state().virtual_time_s.expect("a virtual time");
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let us = (s * 1e6).round() as u64;
    us
}

// ---- The brief's five --------------------------------------------------------------

#[test]
fn start_without_load_is_not_loaded() {
    let mut c = controller(IoSetup::default());
    let state = c.state();
    assert!(!state.loaded);
    assert_eq!((state.exec, state.cause), (ExecState::Stopped, None));
    assert_eq!(state.program_pointer, None);
    assert_eq!(
        state.joints_deg,
        Some(START.map(f64::to_degrees)),
        "the robot stands where it was put"
    );
    let refused = c
        .start(StartMode::Continue, RunMode::Once)
        .expect_err("nothing to start");
    assert_eq!(refused.kind, ErrorKind::NotLoaded);
    assert!(refused.message.contains("load one first"), "{refused}");
    // Every call that needs a program says the same.
    assert_eq!(
        c.stop(StopMode::Stop).unwrap_err().kind,
        ErrorKind::NotLoaded
    );
    assert_eq!(c.pp_to_main().unwrap_err().kind, ErrorKind::NotLoaded);
    assert_eq!(c.signals().unwrap_err().kind, ErrorKind::NotLoaded);
    assert_eq!(
        c.set_signal("di", 1.0).unwrap_err().kind,
        ErrorKind::NotLoaded
    );
    assert_eq!(
        c.watch(&[SymbolRef::named("n")]).unwrap_err().kind,
        ErrorKind::NotLoaded
    );
    assert_eq!(c.run_to_end().unwrap_err().kind, ErrorKind::NotLoaded);
    assert!(c.report().is_none() && c.exec_log_text().is_none());
    // What needs no program works: the override, the motors, the mode.
    c.set_speed_override(40).unwrap();
    assert_eq!(c.state().speed_override_pct, 40);
}

#[test]
fn start_with_motors_off_is_invalid_state() {
    let mut c = controller(IoSetup::default());
    c.load(&source(WAITS)).unwrap();
    c.set_motors(false).unwrap();
    assert!(!c.state().motors_on);
    let refused = c
        .start(StartMode::Continue, RunMode::Once)
        .expect_err("the motors are off");
    assert_eq!(refused.kind, ErrorKind::InvalidState);
    assert!(refused.message.contains("the motors are off"), "{refused}");
    assert_eq!(c.state().exec, ExecState::Stopped);
    c.set_motors(true).unwrap();
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    assert_eq!(c.state().exec, ExecState::Running);
}

#[test]
fn step_back_is_unsupported() {
    let mut c = controller(IoSetup::default());
    c.load(&source(WAITS)).unwrap();
    for mode in [StepMode::Back, StepMode::Last] {
        let refused = c
            .start(StartMode::Step(mode), RunMode::Once)
            .expect_err("not offered");
        assert_eq!(refused.kind, ErrorKind::Unsupported, "{mode:?}");
        assert!(
            refused
                .message
                .contains("into, over, out and to the next move"),
            "{refused}"
        );
        assert!(!c.capabilities().steps.contains(&mode));
    }
    // Nothing started.
    assert_eq!(c.state().exec, ExecState::Stopped);
    assert_eq!(c.state().cause, None);
    // The steps it does offer are the ones it lists.
    assert_eq!(
        c.capabilities().steps,
        [
            StepMode::Into,
            StepMode::Over,
            StepMode::Out,
            StepMode::Motion
        ]
    );
    c.start(StartMode::Step(StepMode::Into), RunMode::Once)
        .unwrap();
}

#[test]
fn virtual_controller_runs_through_the_trait_object_alone() {
    // What a mock of a real controller's web services holds: the trait
    // object, nothing of the virtual controller's own.
    let mut built = VirtualController::new(robot(), Pose::IDENTITY, START)
        .with_builder(Box::new(RapidBuilder { io: grip_cell() }));
    built.set_pace(Pace::Max);
    let mut c: Box<dyn RobotController + Send> = Box::new(built);

    let loaded = c.load(&source(GRIP)).unwrap();
    assert_eq!(loaded.modules, ["MainModule"]);
    assert!(c.state().loaded);
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    let mut events = Vec::new();
    let mut updates = 0;
    while c.state().exec == ExecState::Running {
        // The wall time given does not matter at this pace.
        events.extend(c.update(Duration::from_millis(3)).unwrap());
        updates += 1;
        assert!(updates < 100, "the run does not end");
    }
    events.extend(c.update(Duration::ZERO).unwrap());
    assert_eq!(c.state().cause, Some(StopCause::ProgramEnd));

    // The same module and options run plainly.
    let module = RapidBuilder { io: grip_cell() }
        .build(&source(GRIP))
        .unwrap();
    let opts = ExecOptions {
        start_joints: START,
        ..module.options.clone()
    };
    let plain = execute(&module.module, &robot(), &opts);
    assert!(plain.error.is_none(), "{:?}", plain.error);
    let want: Vec<(String, f64, f64)> = plain
        .io_trace
        .iter()
        .map(|e| (e.name.clone(), e.value, e.t))
        .collect();
    assert_eq!(
        want,
        [
            ("doGrip".to_owned(), 1.0, 0.0),
            ("diClosed".to_owned(), 1.0, 0.75),
            ("doGrip".to_owned(), 0.0, 0.75),
        ]
    );
    // The signal events are that trace, in order, with their times.
    let signals: Vec<(String, f64, f64)> = events
        .iter()
        .filter_map(|e| match e {
            ControllerEvent::Signal {
                name,
                value,
                virtual_time_s,
            } => Some((name.clone(), *value, virtual_time_s.expect("a time"))),
            _ => None,
        })
        .collect();
    assert_eq!(signals, want);
    // The values now, sorted by name.
    let now: Vec<(String, String, f64)> = c
        .signals()
        .unwrap()
        .into_iter()
        .map(|s| (s.name, s.kind, s.value))
        .collect();
    assert_eq!(
        now,
        [
            ("diClosed".to_owned(), String::new(), 1.0),
            ("doGrip".to_owned(), String::new(), 0.0),
        ]
    );
    // What the program said, and its end.
    let messages: Vec<(bool, &str)> = events
        .iter()
        .filter_map(|e| match e {
            ControllerEvent::Message { error, text } => Some((*error, text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        messages,
        [
            (false, "program started: main"),
            (false, "TPWrite: done"),
            (false, "program ended: cycle time 0.750 s"),
        ]
    );
    // The watch and the state, through the trait.
    let watch = c
        .watch(&[SymbolRef::named("nCount"), SymbolRef::named("nNothing")])
        .unwrap();
    assert_eq!(watch[0].type_name, "num");
    assert_eq!(watch[0].value, Ok("1".to_owned()));
    assert_eq!(
        watch[1].value,
        Err("the program has no data named 'nNothing'".to_owned())
    );
    assert_eq!(now_us(c.as_ref()), 750_000);
    // A signal set through the trait reaches the run's trace.
    c.set_signal("diClosed", 0.0).unwrap();
    let after = c.update(Duration::ZERO).unwrap();
    assert!(
        after.iter().any(|e| matches!(
            e,
            ControllerEvent::Signal { name, value, .. } if name == "diClosed" && *value == 0.0
        )),
        "{after:?}"
    );
    assert_eq!(
        c.set_signal("diNothing", 1.0).unwrap_err().kind,
        ErrorKind::NotFound
    );
}

#[test]
fn pace_manual_advances_only_on_request() {
    let mut c = controller(IoSetup::default());
    assert_eq!(c.pace(), Pace::Manual);
    c.load(&source(WAITS)).unwrap();
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    // Wall time passes, virtual time does not.
    for _ in 0..3 {
        c.update(Duration::from_secs(1)).unwrap();
    }
    assert_eq!(now_us(&c), 0);
    assert_eq!(c.state().exec, ExecState::Running);
    c.advance_virtual_us(300_000);
    assert_eq!(now_us(&c), 300_000);
    c.advance_to_us(700_000);
    assert_eq!(now_us(&c), 700_000);
    c.update(Duration::from_secs(60)).unwrap();
    assert_eq!(now_us(&c), 700_000);
    c.run_to_end().unwrap();
    assert_eq!(c.state().cause, Some(StopCause::ProgramEnd));
    assert_eq!(now_us(&c), 5_000_000);
    // Stopped, a request moves nothing.
    c.advance_virtual_us(1_000_000);
    assert_eq!(now_us(&c), 5_000_000);
}

// ---- Time ----------------------------------------------------------------------------

#[test]
fn real_time_pace_carries_what_is_left_of_a_microsecond() {
    let mut c = controller(IoSetup::default());
    c.set_pace(Pace::RealTime(1.0));
    c.load(&source(WAITS)).unwrap();
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    // Three frames of a 60 Hz display: 16 666 667 ns each. Nothing is
    // lost to rounding: 50 000 001 ns are 50 000 whole microseconds.
    for _ in 0..3 {
        c.update(Duration::from_nanos(16_666_667)).unwrap();
    }
    assert_eq!(now_us(&c), 50_000);
    // Twice as fast as real time.
    c.set_pace(Pace::RealTime(2.0));
    c.update(Duration::from_millis(10)).unwrap();
    assert_eq!(now_us(&c), 70_000);
    // As fast as it can be computed: one update goes on for a slice of
    // virtual time (10 s, more than is left of this program), whatever
    // wall time it is given, and ends at the program's end.
    c.set_pace(Pace::Max);
    assert_eq!(MAX_PACE_SLICE_US, 10_000_000);
    c.update(Duration::ZERO).unwrap();
    assert_eq!(now_us(&c), 5_000_000);
    assert_eq!(c.state().exec, ExecState::Stopped);
}

#[test]
fn a_run_is_the_same_however_its_wall_time_was_cut() {
    // Frames of irregular lengths against one run to the end: the same
    // canonical log, bytes for bytes (both made here, on one machine).
    let run = |frames_ms: &[f64]| {
        let mut c = controller(IoSetup::default());
        c.load(&source(MOVES)).unwrap();
        c.start(StartMode::Continue, RunMode::Once).unwrap();
        if frames_ms.is_empty() {
            c.run_to_end().unwrap();
        } else {
            c.set_pace(Pace::RealTime(1.0));
            let mut i = 0;
            while c.state().exec == ExecState::Running {
                c.update(Duration::from_secs_f64(
                    frames_ms[i % frames_ms.len()] / 1000.0,
                ))
                .unwrap();
                i += 1;
                assert!(i < 100_000, "the run does not end");
            }
        }
        (c.exec_log_text().unwrap(), c.report().unwrap().final_joints)
    };
    let whole = run(&[]);
    assert_eq!(run(&[7.0, 16.667, 33.333, 250.0]), whole);
    assert_eq!(run(&[1.0]), whole);
    assert!(whole.0.contains(" move main MainModule:"), "{}", whole.0);
}

// ---- State, pointers and events -------------------------------------------------------

#[test]
fn the_state_gives_the_pointers_as_module_line_and_column() {
    let mut c = controller(IoSetup::default());
    c.load(&source(MOVES)).unwrap();
    let first = line_of(MOVES, "MoveAbsJ jA");
    let second = line_of(MOVES, "MoveAbsJ jB");
    // Loaded: the program pointer is on main's first statement, no motion
    // pointer yet.
    let state = c.state();
    let pp = state.program_pointer.expect("a program pointer");
    assert_eq!(
        (pp.module.as_str(), pp.routine.as_str(), pp.begin),
        ("MainModule", "main", (first, 5))
    );
    assert!(pp.end.0 == first && pp.end.1 > pp.begin.1, "{pp:?}");
    assert_eq!(state.motion_pointer, None);
    assert_eq!(state.cause, None);

    // The first step starts the program and stops before its first
    // statement; the second makes the first move: the program pointer is
    // on the second move, the motion pointer on the first.
    c.start(StartMode::Step(StepMode::Into), RunMode::Once)
        .unwrap();
    c.run_to_end().unwrap();
    c.start(StartMode::Step(StepMode::Into), RunMode::Once)
        .unwrap();
    c.run_to_end().unwrap();
    let state = c.state();
    assert_eq!(state.cause, Some(StopCause::StepDone));
    assert_eq!(
        state.program_pointer.as_ref().map(|p| p.begin),
        Some((second, 5))
    );
    let mp = state.motion_pointer.expect("a motion pointer");
    assert_eq!((mp.routine.as_str(), mp.begin), ("main", (first, 5)));
    // The robot stands at the first target (degrees).
    let joints = state.joints_deg.expect("joints");
    for (got, want) in joints.iter().zip([30.0, 10.0, 0.0, 0.0, 40.0, 0.0]) {
        assert!((got - want).abs() < 1e-9, "{joints:?}");
    }

    // Run on: at the end the program pointer is back on main's first
    // statement and the motion pointer stays on the last move.
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    c.run_to_end().unwrap();
    let state = c.state();
    assert_eq!(state.cause, Some(StopCause::ProgramEnd));
    assert_eq!(
        state.program_pointer.as_ref().map(|p| p.begin),
        Some((first, 5))
    );
    assert_eq!(
        state.motion_pointer.as_ref().map(|p| p.begin),
        Some((second, 5))
    );
}

#[test]
fn a_state_event_comes_when_what_it_shows_changes() {
    let mut c = controller(IoSetup::default());
    let states = |events: &[ControllerEvent]| {
        events
            .iter()
            .filter(|e| matches!(e, ControllerEvent::State(_)))
            .count()
    };
    // The first update says what there is; the next, nothing new.
    assert_eq!(states(&c.update(Duration::ZERO).unwrap()), 1);
    assert_eq!(states(&c.update(Duration::ZERO).unwrap()), 0);
    c.load(&source(WAITS)).unwrap();
    let events = c.update(Duration::ZERO).unwrap();
    let Some(ControllerEvent::State(state)) = events.last() else {
        panic!("{events:?}");
    };
    assert!(state.loaded);
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    assert_eq!(states(&c.update(Duration::ZERO).unwrap()), 1);
    // Time passes inside the wait: the joints and the time change, the
    // state event does not come again.
    c.advance_virtual_us(1_000_000);
    c.update(Duration::ZERO).unwrap();
    c.advance_virtual_us(1_000_000);
    assert_eq!(states(&c.update(Duration::ZERO).unwrap()), 0);
    // The override, the mode and the motors are part of it.
    c.set_speed_override(50).unwrap();
    assert_eq!(states(&c.update(Duration::ZERO).unwrap()), 1);
    c.set_operating_mode(OperatingMode::ManualFull).unwrap();
    assert_eq!(states(&c.update(Duration::ZERO).unwrap()), 1);
    c.stop(StopMode::Stop).unwrap();
    let events = c.update(Duration::ZERO).unwrap();
    let Some(ControllerEvent::State(state)) = events.last() else {
        panic!("{events:?}");
    };
    assert_eq!(state.cause, Some(StopCause::User));
    assert_eq!(now_us(&c), 2_000_000);
}

#[test]
fn an_error_of_the_program_is_the_cause_and_a_message() {
    let text = "MODULE MainModule\n  VAR num n := 0;\n  PROC main()\n    WaitTime 1;\n    n := 1 / \
                n;\n  ENDPROC\nENDMODULE\n";
    let mut c = controller(IoSetup::default());
    c.load(&source(text)).unwrap();
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    c.run_to_end().unwrap();
    let events = c.update(Duration::ZERO).unwrap();
    let state = c.state();
    let Some(StopCause::Error(why)) = &state.cause else {
        panic!("{:?}", state.cause);
    };
    assert!(why.contains("ERR_DIVZERO"), "{why}");
    assert!(
        events.iter().any(|e| matches!(
            e,
            ControllerEvent::Message { error: true, text } if text.contains("ERR_DIVZERO")
        )),
        "{events:?}"
    );
    // The program pointer stays on the failing instruction; a start needs
    // it moved.
    assert_eq!(
        state.program_pointer.as_ref().map(|p| p.begin.0),
        Some(line_of(text, "n := 1 / n"))
    );
    let refused = c
        .start(StartMode::Continue, RunMode::Once)
        .expect_err("stopped with an error");
    assert_eq!(refused.kind, ErrorKind::InvalidState);
    c.pp_to_main().unwrap();
    assert_eq!(c.state().cause, None);
    c.start(StartMode::Continue, RunMode::Once).unwrap();
}

// ---- Programs and the program pointer -----------------------------------------------

#[test]
fn a_program_that_does_not_build_is_a_program_error() {
    let mut c = controller(IoSetup::default());
    let broken = "MODULE MainModule\n  PROC main()\n    WaitTime 1 +;\n  ENDPROC\nENDMODULE\n";
    let refused = c.load(&source(broken)).expect_err("it does not build");
    assert_eq!(refused.kind, ErrorKind::Program);
    assert!(
        refused.message.starts_with("the program does not build: "),
        "{refused}"
    );
    assert!(!c.state().loaded);
    // Without a builder, text cannot be loaded at all; a built program can.
    let mut bare = VirtualController::new(robot(), Pose::IDENTITY, START);
    assert_eq!(
        bare.load(&source(WAITS)).unwrap_err().kind,
        ErrorKind::Unsupported
    );
    let built = RapidBuilder {
        io: IoSetup::default(),
    }
    .build(&source(WAITS))
    .unwrap();
    bare.load_built(built.clone()).unwrap();
    assert!(bare.state().loaded);
    assert_eq!(bare.identity().robotware.as_deref(), Some("6.10.01"));
    // Loading while a program runs is refused; a restart is not.
    bare.start(StartMode::Continue, RunMode::Once).unwrap();
    assert_eq!(
        bare.load_built(built).unwrap_err().kind,
        ErrorKind::InvalidState
    );
    bare.set_pace(Pace::Manual);
    bare.advance_virtual_us(1_000_000);
    bare.restart().unwrap();
    assert_eq!(bare.state().exec, ExecState::Stopped);
    assert_eq!(bare.state().virtual_time_s, Some(0.0));
    let n = bare.watch(&[SymbolRef::named("n")]).unwrap();
    assert!(
        n[0].value
            .as_ref()
            .is_err_and(|why| why.contains("has no value yet")),
        "{n:?}"
    );
}

#[test]
fn the_program_pointer_goes_to_a_routine_and_to_a_cursor() {
    let text = "MODULE MainModule\n  VAR num n := 0;\n  PROC main()\n    n := 1;\n    PathA;\n  \
                ENDPROC\n  PROC PathA()\n    n := 10;\n    n := 20;\n    WaitTime 1;\n  \
                ENDPROC\nENDMODULE\n";
    let mut c = controller(IoSetup::default());
    c.load(&source(text)).unwrap();
    c.pp_to_routine(None, "PathA").unwrap();
    assert_eq!(
        c.state().program_pointer.map(|p| (p.routine, p.begin.0)),
        Some(("PathA".to_owned(), line_of(text, "n := 10;")))
    );
    // The module, when given, must be the routine's.
    let elsewhere = c
        .pp_to_routine(Some("Other"), "PathA")
        .expect_err("not in that module");
    assert_eq!(elsewhere.kind, ErrorKind::NotFound);
    assert_eq!(
        elsewhere.message,
        "the routine PathA is in module MainModule, not in Other"
    );
    assert_eq!(
        c.pp_to_routine(None, "PathZ").unwrap_err().kind,
        ErrorKind::NotFound
    );
    // To the cursor: the statement of that line, in the routine named.
    let line = line_of(text, "n := 20;");
    let cursor = SourcePos {
        module: "MainModule".to_owned(),
        line,
        column: 1,
    };
    c.pp_to_cursor("PathA", &cursor).unwrap();
    assert_eq!(
        c.state().program_pointer.map(|p| (p.routine, p.begin)),
        Some(("PathA".to_owned(), (line, 5)))
    );
    let wrong = c.pp_to_cursor("main", &cursor).expect_err("not in main");
    assert_eq!(wrong.kind, ErrorKind::NotFound);
    assert!(wrong.message.ends_with("(it is in PathA)"), "{wrong}");
    let nowhere = SourcePos {
        line: 999,
        ..cursor.clone()
    };
    assert_eq!(
        c.pp_to_cursor("PathA", &nowhere).unwrap_err().kind,
        ErrorKind::NotFound
    );
    // From there the program runs on: n is 20, never 10.
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    c.run_to_end().unwrap();
    assert_eq!(
        c.watch(&[SymbolRef::named("n")]).unwrap()[0].value,
        Ok("20".to_owned())
    );
    // While it runs the pointer does not move.
    c.pp_to_main().unwrap();
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    assert_eq!(c.pp_to_main().unwrap_err().kind, ErrorKind::InvalidState);
}

// ---- Override, mode, motors -----------------------------------------------------------

#[test]
fn manual_reduced_speed_holds_the_override_at_25_percent() {
    // OpenStation's stand-in for manual reduced speed (not the 250 mm/s
    // of a controller): the override in force is 25 % at the most.
    let mut c = controller(IoSetup::default());
    assert_eq!(c.state().speed_override_pct, 100);
    c.set_operating_mode(OperatingMode::ManualReduced).unwrap();
    assert_eq!(c.state().speed_override_pct, MANUAL_REDUCED_MAX_PCT);
    c.set_speed_override(10).unwrap();
    assert_eq!(c.state().speed_override_pct, 10);
    c.set_speed_override(100).unwrap();
    assert_eq!(c.state().speed_override_pct, 25);
    c.set_operating_mode(OperatingMode::ManualFull).unwrap();
    assert_eq!(c.state().speed_override_pct, 100);
    for refused in [0, 101] {
        assert_eq!(
            c.set_speed_override(refused).unwrap_err().kind,
            ErrorKind::Refused
        );
    }
    // A run in manual reduced speed at 100 % is the run in automatic at
    // 25 % (both made here).
    let run = |mode: OperatingMode, pct: u8| {
        let mut c = controller(IoSetup::default());
        c.set_operating_mode(mode).unwrap();
        c.set_speed_override(pct).unwrap();
        c.load(&source(MOVES)).unwrap();
        c.start(StartMode::Continue, RunMode::Once).unwrap();
        c.run_to_end().unwrap();
        (c.report().unwrap().cycle_time_s, c.started_with_pct())
    };
    let (manual, with) = run(OperatingMode::ManualReduced, 100);
    assert_eq!(with, Some(25));
    assert_eq!(manual, run(OperatingMode::Auto, 25).0);
    let (full, with) = run(OperatingMode::Auto, 100);
    assert_eq!(with, Some(100));
    assert!(manual > full * 1.5, "{manual} s against {full} s");
}

#[test]
fn motors_off_stops_a_running_program_and_says_so() {
    let mut c = controller(IoSetup::default());
    c.load(&source(WAITS)).unwrap();
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    c.advance_virtual_us(300_000);
    c.set_motors(false).unwrap();
    let state = c.state();
    assert_eq!(
        (state.exec, state.cause, state.motors_on),
        (ExecState::Stopped, Some(StopCause::User), false)
    );
    assert_eq!(
        c.start(StartMode::Continue, RunMode::Once)
            .unwrap_err()
            .kind,
        ErrorKind::InvalidState
    );
    c.set_motors(true).unwrap();
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    c.run_to_end().unwrap();
    let log = c.exec_log_text().unwrap();
    let controls: Vec<&str> = log.lines().filter(|l| l.contains(" control - ")).collect();
    assert_eq!(controls.len(), 1, "{log}");
    assert!(
        controls[0].starts_with("0.300000 ")
            && controls[0].ends_with("motors off: the program stopped (t=0.300 s)"),
        "{}",
        controls[0]
    );
    // The run itself is what it would have been.
    assert_eq!(now_us(&c), 5_000_000);
    // Off while nothing runs: no record.
    c.set_motors(false).unwrap();
    assert_eq!(c.exec_log_text().unwrap(), log);
}

// ---- Cycles and the program's own stop ---------------------------------------------------

#[test]
fn a_program_runs_in_cycles_until_a_cycle_stop() {
    let text = "MODULE MainModule\n  VAR num n := 0;\n  PROC main()\n    n := n + 1;\n    WaitTime \
                1;\n  ENDPROC\nENDMODULE\n";
    let mut c = controller(IoSetup::default());
    c.load(&source(text)).unwrap();
    c.start(StartMode::Continue, RunMode::Forever).unwrap();
    c.advance_to_us(2_500_000);
    assert_eq!(c.state().run_mode, RunMode::Forever);
    assert_eq!(c.state().exec, ExecState::Running);
    c.stop(StopMode::Cycle).unwrap();
    c.advance_to_us(60_000_000);
    let state = c.state();
    assert_eq!(
        (state.exec, state.cause.clone()),
        (ExecState::Stopped, Some(StopCause::Cycle))
    );
    assert_eq!(now_us(&c), 3_000_000);
    assert_eq!(
        c.watch(&[SymbolRef::named("n")]).unwrap()[0].value,
        Ok("3".to_owned())
    );
    // A run to the end of a program in cycles goes to the end of the
    // cycle.
    c.start(StartMode::Continue, RunMode::Forever).unwrap();
    c.run_to_end().unwrap();
    assert_eq!(c.state().cause, Some(StopCause::Cycle));
    assert_eq!(now_us(&c), 4_000_000);
}

/// One second a cycle, counted in module data.
const CYCLES: &str = "MODULE MainModule\n  VAR num n := 0;\n  PROC main()\n    n := n + 1;\n    WaitTime \
                      1;\n  ENDPROC\nENDMODULE\n";

#[test]
fn a_refused_start_leaves_the_run_mode_as_it_was() {
    // The run mode comes with a start; a start that is refused changes
    // neither what the state says nor what the machine does.
    for (first, refused_with) in [
        (RunMode::Forever, RunMode::Once),
        (RunMode::Once, RunMode::Forever),
    ] {
        let mut c = controller(IoSetup::default());
        c.load(&source(CYCLES)).unwrap();
        c.start(StartMode::Continue, first).unwrap();
        c.advance_to_us(500_000);
        c.stop(StopMode::Stop).unwrap();
        // Main has no caller to step out to.
        let refused = c
            .start(StartMode::Step(StepMode::Out), refused_with)
            .expect_err("a step out of main");
        assert_eq!(refused.kind, ErrorKind::Refused, "{refused}");
        assert_eq!(c.state().run_mode, first);
        assert_eq!(
            c.machine().unwrap().run_forever(),
            first == RunMode::Forever,
            "the machine after a refused start with {refused_with:?}"
        );
        // So is a start while the program runs.
        c.start(StartMode::Continue, first).unwrap();
        let running = c
            .start(StartMode::Continue, refused_with)
            .expect_err("it runs already");
        assert_eq!(running.kind, ErrorKind::InvalidState);
        assert_eq!(c.state().run_mode, first);
        // What the state says is what happens: in cycles the program is
        // still running after its first cycle, run once it has ended.
        c.advance_to_us(1_500_000);
        let state = c.state();
        if first == RunMode::Forever {
            assert_eq!(state.exec, ExecState::Running);
            assert_eq!(now_us(&c), 1_500_000);
        } else {
            assert_eq!(state.cause, Some(StopCause::ProgramEnd));
            assert_eq!(now_us(&c), 1_000_000);
        }
    }
}

#[test]
fn one_update_goes_on_for_a_slice_at_the_most_whatever_the_rate() {
    // A minute, run once: one update stops at the slice, not at its end.
    let minute = "MODULE MainModule\n  PROC main()\n    WaitTime 60;\n  ENDPROC\nENDMODULE\n";
    for rate in [1e17, f64::MAX] {
        let mut c = controller(IoSetup::default());
        c.set_pace(Pace::RealTime(rate));
        c.load(&source(minute)).unwrap();
        c.start(StartMode::Continue, RunMode::Once).unwrap();
        c.update(Duration::from_millis(16)).unwrap();
        assert_eq!(now_us(&c), MAX_PACE_SLICE_US, "rate {rate:e}");
        assert_eq!(c.state().exec, ExecState::Running);
    }
    // A program in cycles has no end: an update that asked for more time
    // than a number of microseconds holds would never come back.
    for rate in [1e17, f64::MAX] {
        let mut c = controller(IoSetup::default());
        c.set_pace(Pace::RealTime(rate));
        c.load(&source(CYCLES)).unwrap();
        c.start(StartMode::Continue, RunMode::Forever).unwrap();
        c.update(Duration::from_millis(16)).unwrap();
        assert_eq!(now_us(&c), MAX_PACE_SLICE_US, "rate {rate:e}");
        // And the next update moves time again (nothing that is not a
        // number was carried over).
        c.update(Duration::from_millis(16)).unwrap();
        assert_eq!(now_us(&c), 2 * MAX_PACE_SLICE_US, "rate {rate:e}");
        assert_eq!(c.state().exec, ExecState::Running);
        // A stall at real time is not made up for in one update either,
        // and the clock is followed again after it.
        c.set_pace(Pace::RealTime(1.0));
        c.update(Duration::from_secs(3600)).unwrap();
        assert_eq!(now_us(&c), 3 * MAX_PACE_SLICE_US);
        c.update(Duration::from_millis(10)).unwrap();
        assert_eq!(now_us(&c), 3 * MAX_PACE_SLICE_US + 10_000);
    }
    // A rate that is no rate moves nothing.
    for rate in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let mut c = controller(IoSetup::default());
        c.set_pace(Pace::RealTime(rate));
        c.load(&source(CYCLES)).unwrap();
        c.start(StartMode::Continue, RunMode::Forever).unwrap();
        c.update(Duration::from_millis(16)).unwrap();
        assert_eq!(now_us(&c), 0, "rate {rate}");
    }
}

#[test]
fn a_break_stops_the_program_with_the_instruction_as_the_cause() {
    let text = "MODULE MainModule\n  VAR num n := 0;\n  PROC main()\n    n := 1;\n    Break;\n    n \
                := 2;\n  ENDPROC\nENDMODULE\n";
    let mut c = controller(IoSetup::default());
    c.load(&source(text)).unwrap();
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    c.run_to_end().unwrap();
    let state = c.state();
    assert_eq!(state.cause, Some(StopCause::Instruction));
    assert_eq!(
        state.program_pointer.map(|p| p.begin.0),
        Some(line_of(text, "n := 2;"))
    );
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    c.run_to_end().unwrap();
    assert_eq!(c.state().cause, Some(StopCause::ProgramEnd));
    assert_eq!(
        c.watch(&[SymbolRef::named("n")]).unwrap()[0].value,
        Ok("2".to_owned())
    );
}

#[test]
fn a_signal_set_by_hand_ends_the_wait_of_a_stopped_program_at_the_start() {
    // Through the trait: stop inside the wait, set the input, start.
    let mut c = controller(IoSetup {
        rules: vec![IoRule {
            id: 1,
            trigger: Trigger::At { t: 10.0 },
            signal: "diGo".to_owned(),
            value: 1.0,
        }],
        ..IoSetup::default()
    });
    let text = "MODULE MainModule\n  PROC main()\n    WaitDI diGo, 1;\n    TPWrite \"go\";\n  \
                ENDPROC\nENDMODULE\n";
    c.load(&source(text)).unwrap();
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    c.advance_to_us(400_000);
    c.stop(StopMode::Stop).unwrap();
    c.set_signal("diGo", 1.0).unwrap();
    c.start(StartMode::Continue, RunMode::Once).unwrap();
    c.run_to_end().unwrap();
    assert_eq!(c.state().cause, Some(StopCause::ProgramEnd));
    assert_eq!(now_us(&c), 400_000);
    let report = c.report().unwrap();
    assert_eq!(report.io_trace.len(), 1);
    assert_eq!(report.io_trace[0].source, IoSource::Forced);
    assert!(report.io_trace[0].simulated);
}
