//! The resumable machine against the golden programs of `tests/common`:
//! it gives the reports the engine gave before it was made resumable
//! (the golden files were written by that engine), and it gives the same
//! report however the observer's time is cut into advances.
//!
//! Run: `cargo test -p virtual-controller --test machine`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use common::golden::{assert_same_report, compare_or_bless, golden_dir, report_text};
use common::{CHAIN_DONE, Program, SWEPT};
use glam::DVec3;
use kine::model::RobotModel;
use program_ir::ir::{ModuleIr, MotionKind, Span};
use virtual_controller::exec::{ExecOptions, RunReport, STOPPED, execute, execute_shared};
use virtual_controller::machine::{Machine, MachineState};

/// How a run's observer time is cut into advances.
#[derive(Clone, Copy, Debug)]
enum Chunking {
    /// Advances of this many microseconds.
    Every(u64),
    /// Advances of 1 to 50 000 µs from a xorshift generator with this
    /// seed.
    Random(u64),
    /// One advance to the end.
    ToEnd,
}

/// The cuts the brief names: a millisecond, 7 ms, a 60 Hz frame, a 30 Hz
/// frame, irregular steps, and all at once.
const CHUNKINGS: [Chunking; 6] = [
    Chunking::Every(1_000),
    Chunking::Every(7_000),
    Chunking::Every(16_667),
    Chunking::Every(33_333),
    Chunking::Random(0x9E37_79B9_7F4A_7C15),
    Chunking::ToEnd,
];

/// The next value of a xorshift64 generator (never 0 for a seed that is
/// not 0).
fn xorshift(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// An observer time in seconds.
fn seconds(us: u64) -> f64 {
    #[allow(clippy::cast_precision_loss)]
    let s = us as f64 * 1e-6;
    s
}

/// The first whole microsecond at or after a time in seconds.
fn micros_up(s: f64) -> u64 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let us = (s * 1e6).ceil() as u64;
    us
}

/// The stack the deep-recursion tests and the tests that run every golden
/// program use, in every build: `recursion-in-a-function` nests 128
/// function calls, and only the first few of them may stay on the
/// caller's stack (see `deep_function_recursion_ends_with_an_error`).
const SMALL_STACK: usize = 512 << 10;

/// Run `test` on a thread with a [`SMALL_STACK`] and pass its failure on.
fn on_a_small_stack(test: impl FnOnce() + Send + 'static) {
    let outcome = std::thread::Builder::new()
        .stack_size(SMALL_STACK)
        .spawn(test)
        .expect("a thread for the test")
        .join();
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

fn ended(machine: &Machine) -> bool {
    matches!(machine.state(), MachineState::Ended { .. })
}

fn machine_for(module: &ModuleIr, robot: &Arc<RobotModel>, opts: &ExecOptions) -> Machine {
    Machine::new(Arc::new(module.clone()), Arc::clone(robot), opts.clone())
}

/// Run a program to its end with the observer's time cut as `chunking`
/// says. `after_each` sees the machine after every advance.
fn run_chunked(
    module: &ModuleIr,
    robot: &Arc<RobotModel>,
    opts: &ExecOptions,
    chunking: Chunking,
    mut after_each: impl FnMut(&Machine),
) -> RunReport {
    let mut machine = machine_for(module, robot, opts);
    let mut seed = match chunking {
        Chunking::Random(seed) => seed,
        _ => 1,
    };
    let mut t_us = 0;
    let mut advances = 0_u64;
    while !ended(&machine) {
        match chunking {
            Chunking::Every(step) => t_us += step,
            Chunking::Random(_) => t_us += 1 + xorshift(&mut seed) % 50_000,
            Chunking::ToEnd => {}
        }
        let before = machine.now_us();
        match chunking {
            Chunking::ToEnd => machine.advance_to_end(),
            _ => machine.advance_to_us(t_us),
        }
        assert!(machine.now_us() >= before, "the observer's time went back");
        if !ended(&machine) {
            assert_eq!(
                machine.now_us(),
                t_us,
                "a running machine is where it was told to go"
            );
        }
        after_each(&machine);
        advances += 1;
        assert!(
            advances < 5_000_000,
            "{chunking:?}: the run does not end (now {} µs)",
            machine.now_us()
        );
    }
    machine.into_report()
}

fn golden_path(program: &Program) -> std::path::PathBuf {
    golden_dir()
        .join("programs")
        .join(format!("{}.txt", program.name))
}

fn program(name: &str) -> Program {
    common::programs()
        .into_iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("no golden program named {name}"))
}

#[test]
fn machine_matches_golden_for_every_program() {
    on_a_small_stack(every_program_matches_its_golden_file);
}

fn every_program_matches_its_golden_file() {
    let robot = Arc::new(common::robot());
    let programs = common::programs();
    assert_eq!(programs.len(), 16);
    for program in &programs {
        // What `execute` reports is what the engine reported before it
        // became a machine (the golden files are that engine's).
        let report = execute(&program.module, &robot, &program.opts);
        let text = report_text(&report);
        compare_or_bless(&golden_path(program), &text);

        // The machine, driven by hand, is the same run.
        let mut machine = machine_for(&program.module, &robot, &program.opts);
        assert_eq!(*machine.state(), MachineState::Ready);
        assert_eq!(machine.now_us(), 0);
        assert!(machine.log().is_empty(), "nothing runs before an advance");
        machine.advance_to_end();
        assert_eq!(
            *machine.state(),
            MachineState::Ended {
                error: report.error.clone()
            },
            "{}",
            program.name
        );
        // The observer ends where the run ends: at the first whole
        // microsecond that is not before the run's last instant.
        let end_us = machine.now_us();
        assert!(seconds(end_us) >= report.cycle_time_s, "{}", program.name);
        assert!(
            end_us == 0 || seconds(end_us - 1) < report.cycle_time_s,
            "{}: {end_us} µs for a run of {} s",
            program.name,
            report.cycle_time_s
        );
        assert_same_report(&machine.report(), &report, program.name);
        assert_same_report(&machine.into_report(), &report, program.name);
    }
}

#[test]
fn the_golden_programs_do_what_their_names_say() {
    on_a_small_stack(every_program_does_what_its_name_says);
}

fn every_program_does_what_its_name_says() {
    // The golden files pin numbers; this pins that the programs still
    // exercise what they were written for.
    let robot = common::robot();
    let run = |name: &str| {
        let p = program(name);
        execute(&p.module, &robot, &p.opts)
    };
    let has = |report: &RunReport, line: &str| report.log.iter().any(|l| l == line);

    let chain = run("zoned-chain");
    assert!(chain.error.is_none(), "{:?}", chain.error);
    let fly_bys = chain.log.iter().filter(|l| l.ends_with(", fly-by")).count();
    assert_eq!(fly_bys, 19, "{:#?}", chain.log);
    assert_eq!(
        chain.log.iter().filter(|l| l.starts_with("MoveC")).count(),
        2
    );
    assert!(
        !chain.log.iter().any(|l| l.contains("stop point")),
        "{:#?}",
        chain.log
    );

    let calls = run("calls-and-handlers");
    assert!(calls.error.is_none(), "{:?}", calls.error);
    assert!(has(
        &calls,
        "error ERR_DIVZERO handled in Outer (t=0.000 s)"
    ));
    assert!(has(
        &calls,
        "error ERR_EXCRTYMAX handled in Always (t=0.000 s)"
    ));
    assert!(has(&calls, "error 7 handled in PassUp (t=0.000 s)"));
    assert!(has(&calls, "TPWrite: result=25"));
    assert!(has(&calls, "TPWrite: final=52"));
    assert!(has(&calls, "Stop"));
    assert!(!calls.log.iter().any(|l| l.contains("not reached")));

    let sweep = run("function-with-motion");
    assert!(sweep.error.is_none(), "{:?}", sweep.error);
    assert!(has(&sweep, "TPWrite: n=13"));
    assert_eq!(
        sweep.log.iter().filter(|l| l.starts_with("MoveL")).count(),
        13
    );

    let waits = run("waits-loop-and-joints");
    assert!(waits.error.is_none(), "{:?}", waits.error);
    assert!(has(&waits, "TPWrite: total=6"));
    assert!(has(&waits, "EXIT"));
    assert!(waits.io_trace.iter().any(|e| e.simulated));
    assert_eq!(
        waits.log.iter().filter(|l| l.ends_with(", fly-by")).count(),
        2
    );

    let failed = run("error-with-queued-moves");
    assert_eq!(
        failed.error.as_ref().map(|e| e.message.as_str()),
        Some("unhandled error ERR_DIVZERO (division by zero)")
    );
    assert!(has(
        &failed,
        "note: 2 queued move(s) were not executed because the run ended first"
    ));

    let logic = run("logic-loop");
    assert!(logic.error.is_none(), "{:?}", logic.error);
    assert_eq!(logic.instructions, 500 * 8 + 2);

    let half = run("zoned-chain-half-speed");
    assert!(half.cycle_time_s > 1.5 * chain.cycle_time_s);

    // The programs about calls, errors and limits.
    let error_of = |report: &RunReport| report.error.as_ref().map(|e| e.message.clone());
    let recovered = run("calls-that-fail");
    assert!(recovered.error.is_none(), "{:?}", recovered.error);
    for line in [
        "TPWrite: case1 hits=2",
        "TPWrite: case2 x=4",
        // The filter's own error, not the 7 that was being filtered.
        "TPWrite: case3 caught 1050",
        "TPWrite: case4 x=-1",
        "TPWrite: case5 x=3",
        "TPWrite: case6 done",
        "TPWrite: case7 x=42",
        "TPWrite: case8 acc=210",
        "TPWrite: case9 x=3628800",
        "TPWrite: done",
    ] {
        assert!(
            has(&recovered, line),
            "missing {line:?} in {:#?}",
            recovered.log
        );
    }
    assert!(!recovered.log.iter().any(|l| l.contains("not reached")));

    let stopped = run("stop-inside-a-function");
    assert!(stopped.error.is_none(), "{:?}", stopped.error);
    assert_eq!(
        stopped.log[3..],
        [
            "MoveL pB: 0.433 s (t=0.946 s)",
            "TPWrite: stopping inside a function",
            "Stop",
            "program ended: cycle time 0.946 s"
        ]
    );

    assert_eq!(
        error_of(&run("error-in-a-handler-call")).as_deref(),
        Some(
            "error 12 inside the error handler of A reached the system error handler (an \
             error in an error handler cannot be recovered)"
        )
    );
    assert_eq!(
        error_of(&run("handler-end-in-a-callee")).as_deref(),
        Some(
            "error 5 not recovered: the error handler reached its end (system error handler \
             stops execution)"
        )
    );
    // A call that is run again: the retry counter starts again when the
    // call has returned, never when its routine is entered. The first
    // call fails twice and returns at its third try; the second call
    // fails every time and still gets four retries, not two and not
    // more. The fifth RETRY makes the call fail with the limit's own
    // error, and the RETRY of that ends the run. (An engine that started
    // the counter again at every entry would retry until the instruction
    // budget of 400 ended the run.)
    let retried = run("retry-of-a-call-that-fails");
    assert_eq!(
        error_of(&retried).as_deref(),
        Some("more than 4 RETRYs (ERR_EXCRTYMAX): the system error handler stops execution")
    );
    assert_eq!(retried.instructions, 47);
    assert!(has(&retried, "TPWrite: flaky returned after tries=3"));
    let handled = |error: &str| {
        let line = format!("error {error} handled in main (t=0.000 s)");
        retried.log.iter().filter(|l| **l == line).count()
    };
    assert_eq!(handled("7"), 2, "{:#?}", retried.log);
    assert_eq!(handled("8"), 5, "{:#?}", retried.log);
    assert_eq!(handled("ERR_EXCRTYMAX"), 1, "{:#?}", retried.log);
    assert!(has(&retried, "TPWrite: handled=8"));
    assert!(!retried.log.iter().any(|l| l.contains("not reached")));

    let depth = "call depth exceeded 128 — unbounded recursion?";
    let down = run("recursion-in-a-procedure");
    assert_eq!(error_of(&down).as_deref(), Some(depth));
    assert_eq!(down.instructions, 1 + 2 * 128);
    let deeper = run("recursion-in-a-function");
    assert_eq!(error_of(&deeper).as_deref(), Some(depth));
    assert_eq!(deeper.instructions, 1 + 128);
    let limit = run("time-limit");
    assert_eq!(
        error_of(&limit).as_deref(),
        Some("virtual time limit exceeded (2 s)")
    );
    assert_eq!(limit.cycle_time_s, 2.25);
    let spin = run("budget-in-a-function");
    assert_eq!(
        error_of(&spin).as_deref(),
        Some("instruction budget exceeded (200 instructions) — runaway loop?")
    );
    assert_eq!(spin.instructions, 201);
}

#[test]
fn advance_in_chunks_gives_identical_results() {
    on_a_small_stack(every_program_in_every_chunking);
}

fn every_program_in_every_chunking() {
    let robot = Arc::new(common::robot());
    for program in common::programs() {
        let whole = execute(&program.module, &robot, &program.opts);
        for chunking in CHUNKINGS {
            let mut advances = 0_u64;
            let report = run_chunked(&program.module, &robot, &program.opts, chunking, |_| {
                advances += 1;
            });
            let what = format!("{} with {chunking:?}", program.name);
            // The brief's list, field by field, then everything else.
            assert_eq!(report.log, whole.log, "{what}: log");
            assert_eq!(report.io_trace, whole.io_trace, "{what}: io_trace");
            assert_eq!(
                report.final_joints, whole.final_joints,
                "{what}: final_joints"
            );
            assert!(report.trajectory == whole.trajectory, "{what}: trajectory");
            assert_eq!(report.marks, whole.marks, "{what}: marks");
            assert_same_report(&report, &whole, &what);
            // A run that takes time was really cut into pieces.
            if let Chunking::Every(step) = chunking
                && whole.cycle_time_s > 1.0
            {
                let least = micros_up(whole.cycle_time_s) / step;
                assert!(advances >= least, "{what}: only {advances} advances");
            }
        }
    }
}

#[test]
fn set_after_zoned_chain_happens_at_arrival_for_every_chunking() {
    let robot = Arc::new(common::robot());
    let chain = program("zoned-chain");
    let whole = execute(&chain.module, &robot, &chain.opts);
    // The output is set when the robot arrives at the end of the chain:
    // the end of the twentieth zoned move's mark.
    let arrival = whole.io_trace[0].t;
    assert_eq!(whole.io_trace[0].name, CHAIN_DONE);
    assert_eq!(arrival, whole.marks[20].t_end);
    assert!(arrival > 5.0, "the chain takes seconds: {arrival}");
    let last_of_chain = "MoveL p20: ";

    for chunking in CHUNKINGS {
        // How often the run was seen with the chain planned and the
        // output not yet set (the interpreter waiting for the robot).
        let mut seen_waiting = 0_u64;
        let mut seen_set_at: Option<u64> = None;
        let report = run_chunked(&chain.module, &robot, &chain.opts, chunking, |machine| {
            let now = seconds(machine.now_us());
            // Nothing the observer can see has happened in its future.
            for event in machine.io_trace() {
                assert!(
                    event.t <= now,
                    "{chunking:?}: {} set at {} s is visible at {now} s",
                    event.name,
                    event.t
                );
            }
            let chain_planned = machine.log().iter().any(|l| l.starts_with(last_of_chain));
            if now < arrival {
                assert!(
                    machine.io_trace().is_empty(),
                    "{chunking:?}: the output is set at {now} s, before the robot arrives"
                );
                assert!(
                    !machine.log().iter().any(|l| l.starts_with("Set ")),
                    "{chunking:?}"
                );
                if chain_planned {
                    // The chain is planned to its end, so the
                    // interpreter's clock is at the arrival; the Set
                    // waits for the observer.
                    assert_eq!(machine.clock_s(), arrival, "{chunking:?}");
                    assert_eq!(*machine.state(), MachineState::Running);
                    seen_waiting += 1;
                }
            } else if seen_set_at.is_none() {
                // The first look at or after the arrival: the output is
                // set, stamped with the arrival. (No step here is as long
                // as the move back to the start, after which it is reset;
                // one advance to the end shows both.)
                let events = if matches!(chunking, Chunking::ToEnd) {
                    2
                } else {
                    1
                };
                assert_eq!(machine.io_trace().len(), events, "{chunking:?} at {now} s");
                assert_eq!(machine.io_trace()[0].t, arrival);
                assert_eq!(machine.io_trace()[0].value, 1.0);
                seen_set_at = Some(machine.now_us());
            }
        });
        assert_eq!(report.io_trace, whole.io_trace, "{chunking:?}");
        match chunking {
            // One advance to the end shows nothing on the way.
            Chunking::ToEnd => assert_eq!(seen_waiting, 0),
            _ => {
                assert!(
                    seen_waiting > 50,
                    "{chunking:?}: the run was seen waiting for the robot only {seen_waiting} times"
                );
                let first_seen = seconds(seen_set_at.expect("the output was seen set"));
                assert!(
                    first_seen >= arrival && first_seen < arrival + 0.05,
                    "{chunking:?}: first seen set at {first_seen} s, arrival {arrival} s"
                );
            }
        }
    }
}

#[test]
fn nested_function_with_motion_completes_atomically() {
    let robot = Arc::new(common::robot());
    let sweep = program("function-with-motion");
    let whole = execute(&sweep.module, &robot, &sweep.opts);
    assert!(whole.error.is_none(), "{:?}", whole.error);
    let move_lines = |machine: &Machine| {
        machine
            .log()
            .iter()
            .filter(|l| l.starts_with("MoveL"))
            .count()
    };

    // The MoveJ to the start plays at once; the assignment after it waits
    // until the robot is there.
    let mut machine = machine_for(&sweep.module, &robot, &sweep.opts);
    machine.advance_to_us(0);
    let at_start = whole.marks[0].t_end;
    assert_eq!(machine.clock_s(), at_start);
    assert_eq!(machine.instructions(), 1);
    assert_eq!(move_lines(&machine), 0);
    let just_before = micros_up(at_start) - 1;
    machine.advance_to_us(just_before);
    assert_eq!(machine.instructions(), 1, "the robot has not arrived yet");

    // One microsecond later the assignment `n := Sweep(1) + Sweep(10)`
    // runs, and with it both calls of the function to their returns: ten
    // instructions of the function and six of its moves are done in this
    // one advance, although those moves end two seconds later.
    machine.advance_to_us(just_before + 1);
    assert_eq!(machine.instructions(), 12);
    assert_eq!(move_lines(&machine), 6);
    assert_eq!(
        machine.log().last().map(String::as_str),
        Some("MoveL pC: 0.310 s (t=2.428 s)")
    );
    assert!(
        machine.clock_s() > at_start + 1.9,
        "the function's moves are planned: clock {} s",
        machine.clock_s()
    );
    assert_eq!(*machine.state(), MachineState::Running);
    // The function's activations are never on the machine's stack.
    assert_eq!(machine.call_depth(), 1);
    // Its last two moves wait in the queue; the Set after the assignment
    // has not happened.
    assert!(machine.io_trace().is_empty());

    // Nothing more happens until the robot has made those moves.
    let before_moves_end = micros_up(machine.clock_s()) - 1;
    machine.advance_to_us(before_moves_end);
    assert_eq!(machine.instructions(), 12);
    assert_eq!(move_lines(&machine), 6);
    machine.advance_to_end();
    assert_same_report(&machine.into_report(), &whole, "after the looks on the way");

    // In steps of a millisecond the run is never seen inside the
    // function: the instruction count is always one of the counts between
    // two instructions of `main`.
    let between_main_instructions = [1, 12, 13, 19, 20, 21];
    let mut seen = std::collections::BTreeSet::new();
    let report = run_chunked(
        &sweep.module,
        &robot,
        &sweep.opts,
        Chunking::Every(1_000),
        |machine| {
            assert!(
                between_main_instructions.contains(&machine.instructions()),
                "seen after {} instructions, inside the function",
                machine.instructions()
            );
            assert!(machine.call_depth() <= 1);
            seen.insert(machine.instructions());
        },
    );
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        between_main_instructions
    );
    assert_eq!(report.io_trace[0].name, SWEPT);
    assert_same_report(&report, &whole, "in steps of a millisecond");
}

#[test]
fn stop_flag_still_stops() {
    let robot = Arc::new(common::robot());
    let waits = program("waits-loop-and-joints");

    // Set before the run: it ends at its first instruction.
    let stop = Arc::new(AtomicBool::new(true));
    let opts = ExecOptions {
        stop: Some(Arc::clone(&stop)),
        ..waits.opts.clone()
    };
    let report = execute(&waits.module, &robot, &opts);
    let error = report.error.expect("the run was stopped");
    assert_eq!(error.message, STOPPED);
    assert_eq!(error.span, Span::new(100, 112), "the first instruction");
    assert_eq!(report.instructions, 1);
    assert_eq!(report.log, ["program started: main", "error: stopped"]);
    assert_eq!(report.cycle_time_s, 0.0);

    // Set while the run waits for the robot: it ends at its next
    // instruction, and what ran so far is in the report.
    stop.store(false, Ordering::Relaxed);
    let mut machine = machine_for(&waits.module, &robot, &opts);
    machine.advance_to_us(1_000_000);
    assert_eq!(*machine.state(), MachineState::Running);
    assert_eq!(machine.io_trace().len(), 2, "two blinks so far");
    // The third wait of the loop is running: it ends at 1.1385 s.
    assert_eq!(machine.instructions(), 17);
    stop.store(true, Ordering::Relaxed);
    // The flag is looked at between instructions, and no instruction's
    // turn comes before the wait is over.
    machine.advance_to_us(1_100_000);
    assert_eq!(*machine.state(), MachineState::Running);
    machine.advance_to_us(1_200_000);
    let MachineState::Ended { error: Some(error) } = machine.state().clone() else {
        panic!("the run must have stopped: {:?}", machine.state());
    };
    assert_eq!(error.message, STOPPED);
    // The instruction it stopped at: the third InvertDO of the loop
    // (the sixth instruction of main), counted and not run.
    assert_eq!(error.span, Span::new(200, 212));
    assert_eq!(machine.instructions(), 18);
    assert_eq!(
        machine.io_trace().len(),
        2,
        "the third blink did not happen"
    );
    assert_eq!(machine.now_us(), 1_138_547, "the end of the third wait");
    let report = machine.into_report();
    assert_eq!(
        report.log.last().map(String::as_str),
        Some("error: stopped")
    );
    assert_eq!(report.cycle_time_s, 1.138_546_476_433_632);

    // A flag that is never set changes nothing.
    stop.store(false, Ordering::Relaxed);
    let unstopped = execute(&waits.module, &robot, &opts);
    assert_same_report(
        &unstopped,
        &execute(&waits.module, &robot, &waits.opts),
        "with a stop flag that is not set",
    );
}

#[test]
fn progress_still_reported() {
    let robot = Arc::new(common::robot());
    let waits = program("waits-loop-and-joints");
    let progress = Arc::new(AtomicU64::new(u64::MAX));
    let opts = ExecOptions {
        progress_ms: Some(Arc::clone(&progress)),
        ..waits.opts.clone()
    };
    let mut machine = machine_for(&waits.module, &robot, &opts);
    assert_eq!(progress.load(Ordering::Relaxed), u64::MAX, "nothing ran");

    // The progress is the clock at the last instruction that was counted.
    // At 1 s that is the loop's third WaitTime, which started at 0.8885 s.
    machine.advance_to_us(1_000_000);
    assert_eq!(progress.load(Ordering::Relaxed), 888);
    // The instructions after that wait are counted at 1.1385 s.
    machine.advance_to_us(1_138_547);
    assert_eq!(progress.load(Ordering::Relaxed), 1138);
    machine.advance_to_end();
    assert_eq!(*machine.state(), MachineState::Ended { error: None });
    // The last counted instruction is the EXIT, after the last wait.
    assert_eq!(progress.load(Ordering::Relaxed), 4703);
    let stepped = machine.into_report();

    // The same through `execute`, and with nothing else changed.
    progress.store(u64::MAX, Ordering::Relaxed);
    let whole = execute(&waits.module, &robot, &opts);
    assert_eq!(progress.load(Ordering::Relaxed), 4703);
    assert_same_report(&stepped, &whole, "with a progress cell");
    assert_same_report(
        &whole,
        &execute(&waits.module, &robot, &waits.opts),
        "with and without a progress cell",
    );
}

#[test]
fn the_run_ends_when_the_robot_has_finished() {
    let robot = Arc::new(common::robot());
    let chain = program("zoned-chain");
    let whole = execute(&chain.module, &robot, &chain.opts);
    let end_us = micros_up(whole.cycle_time_s);

    let mut machine = machine_for(&chain.module, &robot, &chain.opts);
    // The last instruction of the program runs when the robot is back at
    // the start; until the observer is there the run is not over.
    machine.advance_to_us(end_us - 2);
    assert_eq!(*machine.state(), MachineState::Running);
    assert!(!machine.log().iter().any(|l| l.starts_with("program ended")));
    assert!(machine.report().error.is_none());
    assert_eq!(machine.now_us(), end_us - 2);

    // Time does not go back.
    machine.advance_to_us(1_000);
    assert_eq!(machine.now_us(), end_us - 2);
    assert_eq!(*machine.state(), MachineState::Running);

    // Past the end: the run is over, and the observer's time stays at
    // the end of the run however far it is advanced.
    machine.advance_to_us(end_us + 5_000_000);
    assert_eq!(*machine.state(), MachineState::Ended { error: None });
    assert_eq!(machine.now_us(), end_us);
    let ended_log = machine.log().to_vec();
    machine.advance_to_us(end_us + 60_000_000);
    machine.advance_to_end();
    assert_eq!(machine.now_us(), end_us);
    assert_eq!(machine.log(), ended_log.as_slice());
    assert_same_report(&machine.into_report(), &whole, "advanced past its end");
}

#[test]
fn a_failed_run_ends_when_the_robot_has_finished_its_planned_moves() {
    // MoveJ pA, fine; MoveL pB, z20; MoveJ pFar, fine. The MoveJ plays
    // the queued MoveL first and then finds its own target out of reach:
    // the program has failed, and the robot is still on its way to pB.
    use common::{at, load, module, move_to, procedure, target_data};
    let program = module(
        vec![
            target_data("pA", at(-200.0, 1300.0)),
            target_data("pB", at(0.0, 1300.0)),
            target_data("pFar", DVec3::new(9000.0, 0.0, 1000.0)),
        ],
        vec![procedure(
            "main",
            vec![
                move_to(MotionKind::Joint, load(common::data(0)), "v1000", "fine"),
                move_to(MotionKind::Linear, load(common::data(1)), "v500", "z20"),
                move_to(MotionKind::Joint, load(common::data(2)), "v1000", "fine"),
            ],
        )],
    );
    let robot = Arc::new(common::robot());
    let opts = ExecOptions::default();
    let whole = execute(&program, &robot, &opts);
    let error = whole.error.clone().expect("pFar is out of reach");
    assert!(
        error.message.starts_with("pFar: out of reach"),
        "{}",
        error.message
    );
    assert_eq!(error.span, Span::default(), "the target expression");
    let at_a = whole.marks[0].t_end;
    let at_b = whole.marks[1].t_end;
    assert_eq!(whole.cycle_time_s, at_b);

    let mut machine = machine_for(&program, &robot, &opts);
    let after_a = micros_up(at_a);
    machine.advance_to_us(after_a);
    // All three instructions have run and the program has failed, but the
    // run is not over: the robot is on the MoveL that was planned.
    assert_eq!(machine.instructions(), 3);
    assert_eq!(machine.clock_s(), at_b);
    assert_eq!(*machine.state(), MachineState::Running);
    assert!(!machine.log().iter().any(|l| l.starts_with("error")));
    assert_eq!(machine.now_us(), after_a);
    // When the robot has arrived at pB the run ends with the error.
    let before_b = micros_up(at_b) - 1;
    machine.advance_to_us(before_b);
    assert_eq!(*machine.state(), MachineState::Running);
    machine.advance_to_us(before_b + 1);
    assert_eq!(*machine.state(), MachineState::Ended { error: Some(error) });
    assert_same_report(&machine.into_report(), &whole, "seen on the way");

    for chunking in CHUNKINGS {
        let report = run_chunked(&program, &robot, &opts, chunking, |_| {});
        assert_same_report(&report, &whole, &format!("{chunking:?}"));
    }
}

#[test]
fn a_wait_longer_than_the_observer_can_count_does_not_hold_the_run() {
    // The observer's clock counts microseconds in 64 bits: its last
    // instant is about 1.8e13 s. A wait of 1e14 s (a number a program can
    // hold) puts the interpreter's clock past it. A run that is sent to
    // its end still ends, with the report the engine gave before it was a
    // machine (the lines below are that engine's, 2026-12-23).
    use common::{add_to, data, module, procedure, var_num, wait_time};
    const LONG: f64 = 1e14;
    let robot = Arc::new(common::robot());
    let opts = ExecOptions::default();
    let wait_line = "WaitTime 100000000000000 s (t=100000000000000.000 s)";

    // An instruction after the wait: the time limit ends the run there.
    let then_more = module(
        vec![var_num("n", 0.0)],
        vec![procedure(
            "main",
            vec![wait_time(LONG), add_to(data(0), 1.0)],
        )],
    );
    let limit = "virtual time limit exceeded (600 s)";
    let whole = execute(&then_more, &robot, &opts);
    let error = whole.error.clone().expect("the time limit ends the run");
    assert_eq!(error.message, limit);
    assert_eq!(error.span, Span::new(120, 132), "the instruction after");
    assert_eq!(whole.instructions, 2);
    assert_eq!(whole.cycle_time_s, LONG);
    assert_eq!(
        whole.log,
        [
            "program started: main",
            wait_line,
            "error: virtual time limit exceeded (600 s)"
        ]
    );
    let mut machine = machine_for(&then_more, &robot, &opts);
    machine.advance_to_end();
    assert_eq!(
        *machine.state(),
        MachineState::Ended {
            error: Some(error.clone())
        }
    );
    assert_eq!(machine.now_us(), u64::MAX, "the end is past the clock");
    assert_same_report(&machine.into_report(), &whole, "a long wait, then more");

    // The wait as the last instruction: the program ends cleanly.
    let last = module(Vec::new(), vec![procedure("main", vec![wait_time(LONG)])]);
    let whole = execute(&last, &robot, &opts);
    assert!(whole.error.is_none(), "{:?}", whole.error);
    assert_eq!(whole.instructions, 1);
    assert_eq!(whole.cycle_time_s, LONG);
    assert_eq!(
        whole.log,
        [
            "program started: main",
            wait_line,
            "program ended: cycle time 100000000000000.000 s"
        ]
    );
    // An observer on the way sees the wait running at every instant its
    // clock can count; sent to the end, the run is over.
    let mut machine = machine_for(&last, &robot, &opts);
    for t_us in [0, 1_000_000, 86_400_000_000, u64::MAX - 1] {
        machine.advance_to_us(t_us);
        assert_eq!(*machine.state(), MachineState::Running, "at {t_us} µs");
        assert_eq!(machine.now_us(), t_us);
        assert_eq!(machine.instructions(), 1);
        // The wait writes its line when it is over (M4-a2a: a wait is a
        // state of the run, and nothing the observer sees lies in its
        // future); before that the log ends with the start.
        assert_eq!(
            machine.log().last().map(String::as_str),
            Some("program started: main"),
            "at {t_us} µs"
        );
    }
    machine.advance_to_end();
    assert_eq!(*machine.state(), MachineState::Ended { error: None });
    assert_eq!(machine.now_us(), u64::MAX);
    assert_same_report(
        &machine.into_report(),
        &whole,
        "a long wait, seen on the way",
    );

    // The last observer time, given by its number, is "to the end" too.
    for program in [&then_more, &last] {
        let mut machine = machine_for(program, &robot, &opts);
        machine.advance_to_us(u64::MAX);
        assert!(ended(&machine), "{:?}", machine.state());
        assert_same_report(
            &machine.into_report(),
            &execute(program, &robot, &opts),
            "sent to the last observer time",
        );
    }
}

#[test]
fn motion_marks_hold_the_moves_alone() {
    let robot = Arc::new(common::robot());
    let waits = program("waits-loop-and-joints");
    let mut machine = machine_for(&waits.module, &robot, &waits.opts);
    assert!(machine.motion_marks().is_empty());
    machine.advance_to_end();
    // Sixteen marks (moves, waits, signals: the three InvertDO of the loop
    // mark too since M4-a2a); six of them are moves.
    assert_eq!(machine.marks().len(), 16);
    let moves = machine.motion_marks();
    assert_eq!(moves.len(), 6);
    let move_spans: Vec<Span> = moves.iter().map(|m| m.span).collect();
    // MoveAbsJ (instruction 1 of main), the three MoveJ of the chain
    // (10 to 12), the MoveJ and the MoveL after AccSet (14 and 15).
    let instruction = |n: usize| Span::new(100 + 20 * (n - 1), 112 + 20 * (n - 1));
    assert_eq!(
        move_spans,
        [1, 10, 11, 12, 14, 15].map(instruction),
        "the motion instructions, in order"
    );
    for (i, mark) in moves.iter().enumerate() {
        assert!(machine.marks().contains(mark), "move {i} is a mark too");
        assert!(mark.t_end > mark.t_start, "a move takes time");
        if i > 0 {
            assert!(
                mark.t_start >= moves[i - 1].t_end,
                "in the order they start"
            );
        }
    }
    // One per move line of the log.
    let move_lines = machine
        .log()
        .iter()
        .filter(|l| l.starts_with("Move"))
        .count();
    assert_eq!(move_lines, 6);

    // A program without motion has none.
    let logic = program("logic-loop");
    let mut machine = machine_for(&logic.module, &robot, &logic.opts);
    machine.advance_to_end();
    assert!(machine.motion_marks().is_empty());
    assert!(machine.marks().is_empty());
}

#[test]
fn execute_shared_gives_the_report_of_execute() {
    on_a_small_stack(every_program_shared);
}

fn every_program_shared() {
    let robot = Arc::new(common::robot());
    for program in common::programs() {
        let module = Arc::new(program.module.clone());
        let shared = execute_shared(
            Arc::clone(&module),
            Arc::clone(&robot),
            program.opts.clone(),
        );
        assert_same_report(
            &shared,
            &execute(&program.module, &robot, &program.opts),
            program.name,
        );
        // Nothing was copied and nothing is kept: the caller's handles are
        // the only ones left.
        assert_eq!(Arc::strong_count(&module), 1);
    }
    assert_eq!(Arc::strong_count(&robot), 1);
}

#[test]
fn a_machine_can_run_on_another_thread() {
    fn assert_send_and_static<T: Send + 'static>() {}
    assert_send_and_static::<Machine>();

    let robot = Arc::new(common::robot());
    let waits = program("waits-loop-and-joints");
    let whole = execute(&waits.module, &robot, &waits.opts);
    let mut machine = machine_for(&waits.module, &robot, &waits.opts);
    machine.advance_to_us(2_000_000);
    let report = std::thread::spawn(move || {
        machine.advance_to_end();
        machine.into_report()
    })
    .join()
    .expect("the run returns");
    assert_same_report(&report, &whole, "finished on another thread");
}

/// Run `module` with the default options on a thread with `stack` bytes of
/// stack, through `execute` and through a machine advanced in 16 667 µs
/// steps; the two reports must be the same run. Returns the report.
fn run_on_a_stack(module: ModuleIr, stack: usize) -> RunReport {
    std::thread::Builder::new()
        .stack_size(stack)
        .spawn(move || {
            let robot = Arc::new(common::robot());
            let opts = ExecOptions::default();
            let whole = execute(&module, &robot, &opts);
            let chunked = run_chunked(&module, &robot, &opts, Chunking::Every(16_667), |_| {});
            assert_same_report(&chunked, &whole, "advanced in steps");
            whole
        })
        .expect("a thread for the run")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[test]
fn deep_function_recursion_ends_with_an_error() {
    // A function that calls itself in its return expression nests the
    // interpreter once per call (a function in an expression runs to its
    // return inside the instruction that holds the expression), up to the
    // call depth limit of 128. The whole depth needs about 2.6 MiB of
    // stack in a debug build and 0.74 MiB in an optimized one (Windows
    // x86-64, 2026-12-24): more than this 512 KiB thread has, in both
    // (without the move below, both builds overflow it). Only the first
    // levels stay on it; the rest of the nest continues on a thread of its
    // own, and the limit ends the run with its error here, in every build
    // (docs/decisions.md, package M4-c7).
    let report = run_on_a_stack(common::recursion_in_a_function(), SMALL_STACK);
    let error = report.error.expect("the recursion has no end");
    assert_eq!(
        error.message,
        "call depth exceeded 128 — unbounded recursion?"
    );
    // main's assignment and the RETURN of each of the 128 activations of
    // Deeper; the 129th call is refused.
    assert_eq!(report.instructions, 129);
    assert_eq!(
        report.log,
        [
            "program started: main",
            "error: call depth exceeded 128 — unbounded recursion?"
        ]
    );

    // Procedures that call themselves do not nest the interpreter at all:
    // their activations are on the machine's stack. A smaller stack is
    // enough in every build.
    let report = run_on_a_stack(common::recursion_in_a_procedure(), 256 << 10);
    assert_eq!(
        report.error.map(|e| e.message).as_deref(),
        Some("call depth exceeded 128 — unbounded recursion?")
    );
    assert_eq!(report.instructions, 257);
}

#[test]
fn a_returning_recursion_of_depth_100_computes_its_result_on_a_small_stack() {
    // x := Down(100), Down(k) = Down(k - 1) + 1: 101 functions inside one
    // another, deeper than the caller's stack holds; the value comes back
    // from the thread the nest continued on.
    let report = run_on_a_stack(common::recursion_that_returns(100.0), SMALL_STACK);
    assert!(report.error.is_none(), "{:#?}", report.log);
    assert_eq!(
        report.log,
        [
            "program started: main",
            "TPWrite: x=100",
            "program ended: cycle time 0.000 s"
        ]
    );
    // main's two instructions, and the test and the RETURN of each of the
    // 101 activations of Down.
    assert_eq!(report.instructions, 2 + 2 * 101);
    // The same program at depths around the point where the nest leaves
    // the caller's stack (4 levels in a debug build, 16 in an optimized
    // one) and at the call depth limit: Down(127) is the deepest that
    // fits under main.
    for depth in [3_u32, 4, 5, 15, 16, 17, 127] {
        let report = run_on_a_stack(
            common::recursion_that_returns(f64::from(depth)),
            SMALL_STACK,
        );
        assert!(report.error.is_none(), "depth {depth}: {:#?}", report.log);
        assert_eq!(
            report.log.get(1).map(String::as_str),
            Some(format!("TPWrite: x={depth}").as_str())
        );
        assert_eq!(report.instructions, u64::from(2 + 2 * (depth + 1)));
    }
    let report = run_on_a_stack(common::recursion_that_returns(128.0), SMALL_STACK);
    assert_eq!(
        report.error.map(|e| e.message).as_deref(),
        Some("call depth exceeded 128 — unbounded recursion?")
    );
}

#[test]
fn a_recursion_inside_error_handlers_fails_at_depth_128_on_a_small_stack() {
    // Each activation of Deeper raises error 5 and its handler returns
    // Deeper(k + 1): the nest grows through the error handlers. The 128
    // activations the limit allows each handle their error; the 129th
    // call is refused, and an error of the depth limit is no error a
    // handler can take (it ends the run).
    let report = run_on_a_stack(common::recursion_in_a_handler(), SMALL_STACK);
    assert_eq!(
        report.error.map(|e| e.message).as_deref(),
        Some("call depth exceeded 128 — unbounded recursion?")
    );
    let handled = report
        .log
        .iter()
        .filter(|l| *l == "error 5 handled in Deeper (t=0.000 s)")
        .count();
    assert_eq!(handled, 128, "{:#?}", report.log);
    assert_eq!(report.log.len(), 1 + 128 + 1, "{:#?}", report.log);
    // main's assignment, and the RAISE and the handler's RETURN of each
    // of the 128 activations.
    assert_eq!(report.instructions, 1 + 2 * 128);
}

#[test]
fn a_recursion_inside_operators_ends_with_the_depth_error() {
    // The recursive call inside 24 additions of its own return expression:
    // each operator around it makes a level's frames larger (about 9 KiB
    // in a debug build and 0.9 KiB in an optimized one, Windows x86-64),
    // so the whole depth needs about 30 MiB and 3.6 MiB. The thread the
    // nest moves to holds that (with 8 MiB and 2 MiB, the sizes before,
    // it overflowed in both builds). The caller's share of a debug build
    // is 4 such levels, about 1 MiB: this test's thread has 2 MiB, the
    // stack of a thread the standard library starts.
    let report = run_on_a_stack(common::recursion_inside_operators(24), 2 << 20);
    assert_eq!(
        report.log,
        [
            "program started: main",
            "error: call depth exceeded 128 — unbounded recursion?"
        ]
    );
    assert_eq!(report.instructions, 129);
}

#[test]
fn a_branching_recursion_computes_its_result_on_a_small_stack() {
    // Tree(k) = Tree(k - 1) + Tree(k - 1) + 1: many calls past the
    // caller's share of the nest (4 levels in a debug build, 16 in an
    // optimized one), each moved to a thread or run on one; the value is
    // the same as without any move.
    for depth in [5_u32, 10, 17] {
        let report = run_on_a_stack(common::branching_recursion(f64::from(depth)), SMALL_STACK);
        assert!(report.error.is_none(), "depth {depth}: {:#?}", report.log);
        let want = (1_u64 << depth) - 1;
        assert_eq!(
            report.log.get(1).map(String::as_str),
            Some(format!("TPWrite: x={want}").as_str())
        );
        // main's two instructions; the test of each call and the RETURN.
        let calls = (1_u64 << (depth + 1)) - 1;
        assert_eq!(report.instructions, 2 + 2 * calls);
    }
}
