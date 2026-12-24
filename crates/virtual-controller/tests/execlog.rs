//! The execution log (M4-c3): a record for every executed statement and
//! every event, with integer-microsecond virtual times, and a canonical
//! text that is the same bytes however a run's time was cut, whatever the
//! wall clock did and wherever the program ran from.
//!
//! Run: `cargo test -p virtual-controller --test execlog`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{
    Program, assign, at, bin, call, call_fn, data, instr, jointtarget, jump, jump_if_not, load,
    module, move_to, num, num_param, procedure, raise, ret, set_do, target_data, text, tpwrite,
    tpwrite_num, var_num, wait_time, with_handler,
};
use kine::model::RobotModel;
use program_ir::ir::{
    BinOpIr, InstrKind, ModuleIr, MotionKind, PassMode, RoutineIr, RoutineKindIr, SlotRef, Span,
    TypeRef,
};
use virtual_controller::exec::{ExecOptions, RunReport, execute};
use virtual_controller::execlog::{
    DEFAULT_MAX_EXEC_RECORDS, LogKind, LogRecord, MapModule, MapSegment, SourceMap, line_starts,
    micros_of,
};
use virtual_controller::machine::{Machine, MachineState};

/// Run `test` on a thread with a 512 KiB stack, in every build:
/// `recursion-in-a-function` nests 128 function calls, and the nest has to
/// leave this thread's stack for one of its own to get there
/// (docs/decisions.md, package M4-c7).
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

/// The span of instruction `i` of the first routine of a [`module`]: the
/// builder numbers instructions from byte 100, 20 apart, 12 long.
fn span_of(i: usize) -> Span {
    Span::new(100 + 20 * i, 112 + 20 * i)
}

/// The texts of the records that are not executed statements.
fn event_texts(report: &RunReport) -> Vec<&str> {
    report
        .exec_log
        .records()
        .iter()
        .filter(|r| r.kind != LogKind::Exec)
        .map(|r| &*r.text)
        .collect()
}

fn exec_count(report: &RunReport) -> usize {
    report
        .exec_log
        .records()
        .iter()
        .filter(|r| r.kind == LogKind::Exec)
        .count()
}

/// Run a program with the observer's time advanced in steps of `step_us`,
/// sleeping `pause` of wall time after each of the first `pauses` steps.
fn run_in_steps(
    module: &ModuleIr,
    robot: &Arc<RobotModel>,
    opts: &ExecOptions,
    step_us: u64,
    pause: Duration,
    pauses: usize,
) -> RunReport {
    let mut machine = Machine::new(Arc::new(module.clone()), Arc::clone(robot), opts.clone());
    let mut t_us = 0_u64;
    let mut steps = 0_usize;
    while !matches!(machine.state(), MachineState::Ended { .. }) {
        t_us += step_us;
        machine.advance_to_us(t_us);
        if steps < pauses {
            std::thread::sleep(pause);
        }
        steps += 1;
        assert!(steps < 10_000_000, "the run does not end");
    }
    machine.into_report()
}

/// A program of known shape: an assignment, a wait, an IF with its jumps,
/// a print, a signal, a joint move and a last print.
fn known_program() -> ModuleIr {
    module(
        vec![var_num("x", 0.0)],
        vec![procedure(
            "main",
            vec![
                assign(data(0), num(1.0)),                                 // 0
                wait_time(0.5),                                            // 1
                jump_if_not(bin(BinOpIr::Eq, load(data(0)), num(1.0)), 5), // 2
                tpwrite(text("yes")),                                      // 3
                jump(6),                                                   // 4
                tpwrite(text("no")),                                       // 5
                set_do("do1", 1.0),                                        // 6
                move_to(
                    MotionKind::JointAbsolute,
                    jointtarget([10.0, 0.0, 0.0, 0.0, 30.0, 0.0]),
                    "v1000",
                    "fine",
                ), // 7
                tpwrite(text("end")),                                      // 8
            ],
        )],
    )
}

#[test]
fn every_executed_statement_is_recorded_with_its_virtual_time() {
    let robot = common::robot();
    let m = known_program();
    let report = execute(&m, &robot, &ExecOptions::default());
    assert!(report.error.is_none(), "{:?}", report.error);
    // The move's end, from its execution mark.
    let mark = report
        .marks
        .iter()
        .find(|m| m.span == span_of(7))
        .unwrap_or_else(|| panic!("no mark of the move: {:#?}", report.marks));
    let half = 500_000;
    let arrived = micros_of(mark.t_end);
    assert!(arrived > half, "the move takes time: {arrived} µs");
    assert_eq!(micros_of(report.cycle_time_s), arrived);

    let got: Vec<(LogKind, u64, Option<u32>, Span)> = report
        .exec_log
        .records()
        .iter()
        .map(|r| (r.kind, r.t_us, r.routine, r.span))
        .collect();
    let main = Some(0);
    let routine_span = Span::new(100, 280);
    let want = vec![
        (LogKind::Start, 0, main, routine_span),
        (LogKind::Exec, 0, main, span_of(0)),
        // The wait starts at 0 and ends at 0.5 s.
        (LogKind::Exec, 0, main, span_of(1)),
        (LogKind::Wait, half, main, span_of(1)),
        // The IF's condition is a statement; the jump over the ELSE is not.
        (LogKind::Exec, half, main, span_of(2)),
        (LogKind::Exec, half, main, span_of(3)),
        (LogKind::Print, half, main, span_of(3)),
        (LogKind::Exec, half, main, span_of(6)),
        (LogKind::Io, half, main, span_of(6)),
        // The move starts at 0.5 s; its record is at its end.
        (LogKind::Exec, half, main, span_of(7)),
        (LogKind::Move, arrived, main, span_of(7)),
        (LogKind::Exec, arrived, main, span_of(8)),
        (LogKind::Print, arrived, main, span_of(8)),
        // The program ends where main returns: at the routine.
        (LogKind::End, arrived, main, routine_span),
    ];
    assert_eq!(got, want, "{:#?}", report.exec_log.records());
    // One record per executed instruction but the one jump.
    assert_eq!(report.instructions, 8);
    assert_eq!(exec_count(&report), 7);
    assert!(
        report
            .exec_log
            .records()
            .iter()
            .filter(|r| r.kind == LogKind::Exec)
            .all(|r| r.text.is_empty()),
        "an executed statement has no text of its own"
    );
    assert_eq!(report.exec_log.exec_dropped(), 0);
}

/// A program of several routines: main calls a procedure that leaves a
/// zoned move in the queue, writes a function's result, calls a procedure
/// whose handler catches an error raised one call deeper, and ends on an
/// error raised in a function.
fn routines_program() -> ModuleIr {
    const P: usize = 1;
    const F: usize = 2;
    const Q: usize = 3;
    const R: usize = 4;
    const G: usize = 5;
    let main = procedure(
        "main",
        vec![
            move_to(MotionKind::Joint, load(data(0)), "v1000", "fine"), // @100
            call(P, Vec::new()),                                        // @120
            tpwrite_num("f=", call_fn(F, vec![num(2.0)])),              // @140
            call(Q, Vec::new()),                                        // @160
            assign(data(2), call_fn(G, Vec::new())),                    // @180
        ],
    );
    // PROC P: MoveL pB, v500, z20; (still queued when P returns)
    let p = procedure(
        "P",
        vec![move_to(MotionKind::Linear, load(data(1)), "v500", "z20")], // @220
    );
    // FUNC num F(num k): RETURN k + 1;
    let f = RoutineIr {
        kind: RoutineKindIr::Function(TypeRef::Num),
        params: vec![num_param("k", PassMode::ByValue)],
        ..procedure(
            "F",
            vec![ret(Some(bin(
                BinOpIr::Add,
                load(SlotRef::Param(0)),
                num(1.0),
            )))], // @260
        )
    };
    // PROC Q: R; TPWrite "Q goes on"; ERROR TRYNEXT;
    let q = with_handler(
        procedure(
            "Q",
            vec![
                call(R, Vec::new()),        // @300
                tpwrite(text("Q goes on")), // @320
            ],
        ),
        Vec::new(),
        vec![instr(InstrKind::SkipFailed)], // @340
    );
    // PROC R: RAISE 7; (no handler: the error goes up to Q)
    let r = procedure("R", vec![raise(Some(num(7.0)))]); // @380
    // FUNC num G(): RAISE 9; (nothing handles it: the run ends)
    let g = RoutineIr {
        kind: RoutineKindIr::Function(TypeRef::Num),
        ..procedure("G", vec![raise(Some(num(9.0)))]) // @420
    };
    module(
        vec![
            target_data("pA", at(-200.0, 1300.0)),
            target_data("pB", at(0.0, 1300.0)),
            var_num("x", 0.0),
        ],
        vec![main, p, f, q, r, g],
    )
}

#[test]
fn records_name_the_routine_and_instruction_they_belong_to() {
    let robot = common::robot();
    let m = routines_program();
    let report = execute(&m, &robot, &ExecOptions::default());
    let error = report.error.as_ref().expect("G's error ends the run");
    let span_at = |start: usize| Span::new(start, start + 12);
    assert_eq!(error.span, span_at(420), "{error:?}");
    let end_of = |span: Span| {
        let mark = report
            .marks
            .iter()
            .find(|m| m.span == span)
            .unwrap_or_else(|| panic!("no mark at {span:?}: {:#?}", report.marks));
        micros_of(mark.t_end)
    };
    let joint_end = end_of(span_at(100));
    let linear_end = end_of(span_at(220));
    assert!(0 < joint_end && joint_end < linear_end);

    let (main, p, f, q, r, g) = (Some(0), Some(1), Some(2), Some(3), Some(4), Some(5));
    let got: Vec<(LogKind, u64, Option<u32>, Span)> = report
        .exec_log
        .records()
        .iter()
        .map(|r| (r.kind, r.t_us, r.routine, r.span))
        .collect();
    let want = vec![
        (LogKind::Start, 0, main, Span::new(100, 200)),
        (LogKind::Exec, 0, main, span_at(100)),
        // The MoveJ's note on its target's configuration, written when the
        // instruction runs.
        (LogKind::Note, 0, main, span_at(100)),
        (LogKind::Move, joint_end, main, span_at(100)),
        (LogKind::Exec, joint_end, main, span_at(120)),
        (LogKind::Exec, joint_end, p, span_at(220)),
        // P has returned when TPWrite plays the queue: the move is still
        // P's, at its own instruction.
        (LogKind::Move, linear_end, p, span_at(220)),
        (LogKind::Exec, linear_end, main, span_at(140)),
        (LogKind::Exec, linear_end, f, span_at(260)),
        // What TPWrite writes after the function returned is its own.
        (LogKind::Print, linear_end, main, span_at(140)),
        (LogKind::Exec, linear_end, main, span_at(160)),
        (LogKind::Exec, linear_end, q, span_at(300)),
        (LogKind::Exec, linear_end, r, span_at(380)),
        // R's error is handled by its caller, at the call.
        (LogKind::Error, linear_end, q, span_at(300)),
        (LogKind::Exec, linear_end, q, span_at(340)),
        (LogKind::Exec, linear_end, q, span_at(320)),
        (LogKind::Print, linear_end, q, span_at(320)),
        (LogKind::Exec, linear_end, main, span_at(180)),
        (LogKind::Exec, linear_end, g, span_at(420)),
        // The error that ended the run, where it was raised.
        (LogKind::Error, linear_end, g, span_at(420)),
    ];
    assert_eq!(got, want, "{:#?}", report.exec_log.records());
    let texts = event_texts(&report);
    assert_eq!(texts.len(), 8, "{texts:#?}");
    assert!(texts[3].starts_with("MoveL "), "{texts:#?}");
    assert_eq!(texts[4], "TPWrite: f=3", "{texts:#?}");
    assert!(texts[5].starts_with("error 7 handled in Q "), "{texts:#?}");
    assert_eq!(texts[6], "TPWrite: Q goes on", "{texts:#?}");
    assert_eq!(texts[7], "error: unhandled error 9", "{texts:#?}");
    // The canonical lines name the routines.
    let lines = report.exec_log.canonical_lines(&m, None);
    assert!(lines[6].contains(" move P @220 MoveL "), "{lines:#?}");
    assert!(lines[13].contains(" error Q @300 error 7 "), "{lines:#?}");
    assert!(
        lines[19].ends_with(" error G @420 error: unhandled error 9"),
        "{lines:#?}"
    );
}

#[test]
fn report_log_is_the_non_exec_records_in_order() {
    on_a_small_stack(|| {
        let robot = common::robot();
        let mut programs = common::programs();
        programs.push(Program {
            name: "known",
            module: known_program(),
            opts: ExecOptions::default(),
        });
        for program in &programs {
            let report = execute(&program.module, &robot, &program.opts);
            assert!(!report.log.is_empty(), "{}", program.name);
            assert_eq!(event_texts(&report), report.log, "{}", program.name);
            // Every program here runs statements. In these programs
            // nothing happens while the robot is on a path, so no record's
            // time goes back (where something does, the times go back
            // after the lines of that path's moves: the module comment of
            // `execlog.rs` has the rule).
            assert!(exec_count(&report) > 0, "{}", program.name);
            let times: Vec<u64> = report.exec_log.records().iter().map(|r| r.t_us).collect();
            assert!(times.is_sorted(), "{}: times go back", program.name);
            // The kinds name the lines they stand for.
            for r in report.exec_log.records() {
                let ok = match r.kind {
                    LogKind::Exec => r.text.is_empty(),
                    LogKind::Start => r.text.starts_with("program started: "),
                    LogKind::Move => r.text.starts_with("Move"),
                    LogKind::Io => r.text.starts_with("Set "),
                    LogKind::Wait => r.text.starts_with("Wait"),
                    LogKind::Print => r.text.starts_with("TPWrite: "),
                    LogKind::Note => r.text.starts_with("note: "),
                    LogKind::Error => r.text.starts_with("error"),
                    LogKind::End => {
                        r.text.starts_with("program ended: ")
                            || &*r.text == "EXIT"
                            || &*r.text == "Stop"
                    }
                    other => panic!("{}: no run writes {other:?} records yet", program.name),
                };
                assert!(ok, "{}: {:?} record {:?}", program.name, r.kind, r.text);
            }
        }
    });
}

#[test]
fn canonical_text_is_identical_across_chunkings_and_wall_delays() {
    on_a_small_stack(|| {
        let robot = Arc::new(common::robot());
        for program in common::main_programs() {
            let whole = execute(&program.module, &robot, &program.opts);
            let want = whole.exec_log.canonical_text(&program.module, None);
            assert!(want.lines().count() > 10, "{}", program.name);
            for (step_us, pauses) in [(1_000, 0), (7_000, 3), (16_667, 5), (33_333, 0)] {
                let stepped = run_in_steps(
                    &program.module,
                    &robot,
                    &program.opts,
                    step_us,
                    Duration::from_millis(3),
                    pauses,
                );
                assert_eq!(
                    stepped.exec_log.canonical_text(&program.module, None),
                    want,
                    "{} in steps of {step_us} µs",
                    program.name
                );
                assert_eq!(stepped.exec_log, whole.exec_log, "{}", program.name);
            }
        }
    });
}

#[test]
fn canonical_time_is_integer_microseconds() {
    let robot = common::robot();
    let m = module(
        Vec::new(),
        vec![procedure(
            "main",
            vec![
                wait_time(0.000_001_6),
                wait_time(2.5),
                wait_time(1_234_567.000_002),
            ],
        )],
    );
    let opts = ExecOptions {
        max_virtual_s: 1e7,
        ..ExecOptions::default()
    };
    let report = execute(&m, &robot, &opts);
    assert!(report.error.is_none(), "{:?}", report.error);
    let waits: Vec<u64> = report
        .exec_log
        .records()
        .iter()
        .filter(|r| r.kind == LogKind::Wait)
        .map(|r| r.t_us)
        .collect();
    // Rounded to the nearest microsecond, not cut: 1.6 µs is 2, 2.5000016
    // s is 2 500 002 µs.
    assert_eq!(waits, [2, 2_500_002, 1_234_569_500_004]);
    let lines = report.exec_log.canonical_lines(&m, None);
    let waits: Vec<&str> = lines
        .iter()
        .filter(|l| l.contains(" wait "))
        .map(String::as_str)
        .collect();
    assert_eq!(
        waits,
        [
            "0.000002 3 wait main @100 WaitTime 0.0000016 s (t=0.000 s)",
            "2.500002 5 wait main @120 WaitTime 2.5 s (t=2.500 s)",
            "1234569.500004 7 wait main @140 WaitTime 1234567.000002 s (t=1234569.500 s)",
        ]
    );
    // Every line's time is its record's microseconds, printed whole.
    for (line, r) in lines.iter().zip(report.exec_log.records()) {
        let time = line.split(' ').next().unwrap();
        let (secs, micros) = time.split_once('.').unwrap();
        assert_eq!(micros.len(), 6, "{line}");
        let back = secs.parse::<u64>().unwrap() * 1_000_000 + micros.parse::<u64>().unwrap();
        assert_eq!(back, r.t_us, "{line}");
    }
}

#[test]
fn exec_record_cap_is_deterministic() {
    let robot = Arc::new(common::robot());
    let m = common::logic_loop(50.0);
    let full = execute(&m, &robot, &ExecOptions::default());
    let total = exec_count(&full);
    assert!(total > 300, "{total}");
    assert_eq!(full.exec_log.exec_dropped(), 0);
    assert_eq!(DEFAULT_MAX_EXEC_RECORDS, 1_000_000);
    assert_eq!(ExecOptions::default().max_exec_records, 1_000_000);

    for cap in [0_u64, 1, 100] {
        let opts = ExecOptions {
            max_exec_records: cap,
            ..ExecOptions::default()
        };
        let capped = execute(&m, &robot, &opts);
        let cap_usize = usize::try_from(cap).unwrap();
        assert_eq!(exec_count(&capped), cap_usize);
        assert_eq!(capped.exec_log.exec_dropped(), (total - cap_usize) as u64);
        // The run itself is the same: the report log does not change.
        assert_eq!(capped.log, full.log);
        assert_eq!(capped.instructions, full.instructions);
        // One note, right where the first statement was left out, and the
        // other records as before.
        let notes: Vec<(usize, &LogRecord)> = capped
            .exec_log
            .records()
            .iter()
            .enumerate()
            .filter(|(_, r)| r.text.contains("the execution log keeps"))
            .collect();
        let [(at, note)] = notes.as_slice() else {
            panic!("cap {cap}: {notes:#?}");
        };
        assert_eq!(note.kind, LogKind::Note);
        assert_eq!(
            &*note.text,
            format!(
                "note: the execution log keeps {cap} executed statements; from here on it \
                 records only the other events"
            )
        );
        let first_left_out = full
            .exec_log
            .records()
            .iter()
            .filter(|r| r.kind == LogKind::Exec)
            .nth(cap_usize)
            .unwrap();
        assert_eq!(
            (note.t_us, note.routine, note.span),
            (
                first_left_out.t_us,
                first_left_out.routine,
                first_left_out.span
            )
        );
        let kept_before = capped.exec_log.records()[..*at]
            .iter()
            .filter(|r| r.kind == LogKind::Exec)
            .count();
        assert_eq!(kept_before, cap_usize);
        let mut events = event_texts(&capped);
        events.retain(|t| !t.contains("the execution log keeps"));
        assert_eq!(events, full.log);
        // The same cut every time, and however the time was cut.
        let again = run_in_steps(&m, &robot, &opts, 16_667, Duration::ZERO, 0);
        assert_eq!(
            again.exec_log.canonical_text(&m, None),
            capped.exec_log.canonical_text(&m, None)
        );
    }
}

/// A source text for a [`module`] program: line 1 fills bytes 0 to 99, and
/// each line after it is 20 bytes, so instruction `i` of the first routine
/// (byte 100 + 20 i) starts line `i + 2`.
fn source_for(m: &ModuleIr) -> String {
    let mut text = String::new();
    text.push_str(&"!".repeat(99));
    text.push('\n');
    while text.len() < m.span.end + 20 {
        text.push_str(&" ".repeat(19));
        text.push('\n');
    }
    text
}

#[test]
fn canonical_text_uses_module_line_with_a_source_map() {
    let robot = common::robot();
    let m = module(
        Vec::new(),
        vec![procedure(
            "main",
            vec![tpwrite(text("hi")), set_do("do1", 1.0)],
        )],
    );
    let report = execute(&m, &robot, &ExecOptions::default());
    assert!(report.error.is_none(), "{:?}", report.error);
    let map = SourceMap::single("MainModule", &source_for(&m));
    assert_eq!(
        report.exec_log.canonical_text(&m, Some(&map)),
        "0.000000 1 start main MainModule:2:1 program started: main\n\
         0.000000 2 exec main MainModule:2:1\n\
         0.000000 3 print main MainModule:2:1 TPWrite: hi\n\
         0.000000 4 exec main MainModule:3:1\n\
         0.000000 5 io main MainModule:3:1 Set do1 := 1 (t=0.000 s)\n\
         0.000000 6 end main MainModule:2:1 program ended: cycle time 0.000 s\n"
    );
    // Without a map, byte offsets.
    assert_eq!(
        report.exec_log.canonical_lines(&m, None),
        [
            "0.000000 1 start main @100 program started: main",
            "0.000000 2 exec main @100",
            "0.000000 3 print main @100 TPWrite: hi",
            "0.000000 4 exec main @120",
            "0.000000 5 io main @120 Set do1 := 1 (t=0.000 s)",
            "0.000000 6 end main @100 program ended: cycle time 0.000 s",
        ]
    );
    // An offset the map does not cover stays a byte offset.
    let short = SourceMap::single("MainModule", "MODULE MainModule\n");
    assert!(
        report
            .exec_log
            .canonical_lines(&m, Some(&short))
            .iter()
            .all(|l| l.contains(" @1")),
        "{:#?}",
        report.exec_log.canonical_lines(&m, Some(&short))
    );
}

#[test]
fn source_map_locates_and_inverts() {
    let a = "MODULE A\n  x := 1;\nENDMODULE\n";
    let b = "MODULE B\r\nPROC p()\r\n  TPWrite \"é\";\r\nENDPROC\r\nENDMODULE";
    // The image: A, two bytes that belong to no module, then B.
    let b_at = a.len() + 2;
    let map = SourceMap {
        modules: vec![
            MapModule {
                name: "A".to_owned(),
                line_starts: line_starts(a),
            },
            MapModule {
                name: "B".to_owned(),
                line_starts: line_starts(b),
            },
        ],
        segments: vec![
            MapSegment {
                module: 0,
                merged: 0..a.len(),
                local_start: 0,
            },
            MapSegment {
                module: 1,
                merged: b_at..b_at + b.len(),
                local_start: 0,
            },
        ],
    };
    assert_eq!(map.locate(0), Some((0, 1, 1)));
    assert_eq!(map.locate(11), Some((0, 2, 3)), "`x` on line 2");
    assert_eq!(map.locate(b_at), Some((1, 1, 1)));
    // Line 2 of B starts after the CR LF.
    assert_eq!(map.locate(b_at + 10), Some((1, 2, 1)));
    // The carriage return is the last byte of its line.
    assert_eq!(map.locate(b_at + 8), Some((1, 1, 9)));
    // The end of A counts as in A; the gap belongs to nothing.
    assert_eq!(map.locate(a.len()), Some((0, 4, 1)));
    assert_eq!(map.locate(a.len() + 1), None);
    assert_eq!(map.locate(b_at + b.len() + 1), None);

    // Every byte of both modules finds its way back.
    for offset in (0..a.len()).chain(b_at..b_at + b.len()) {
        let (module, line, column) = map.locate(offset).unwrap();
        let name = &map.modules[module].name;
        assert_eq!(
            map.offset_of(name, line, column),
            Some(offset),
            "{name}:{line}:{column}"
        );
    }
    // Module names compare without regard to case.
    assert_eq!(map.offset_of("b", 2, 1), Some(b_at + 10));
    // Columns count bytes: the é takes two.
    let quote = b.find('é').unwrap();
    assert_eq!(map.locate(b_at + quote + 2), Some((1, 3, 14)));
    // Positions that are not there.
    assert_eq!(map.offset_of("C", 1, 1), None);
    assert_eq!(map.offset_of("A", 0, 1), None);
    assert_eq!(map.offset_of("A", 1, 0), None);
    assert_eq!(map.offset_of("A", 1, 10), None, "past the end of line 1");
    assert_eq!(map.offset_of("A", 9, 1), None, "no line 9");

    // A map of part of a module: the lines that are not in the image have
    // no offset.
    let part = SourceMap {
        modules: vec![MapModule {
            name: "B".to_owned(),
            line_starts: line_starts(b),
        }],
        segments: vec![MapSegment {
            module: 0,
            merged: 0..b.len() - 10,
            local_start: 10,
        }],
    };
    assert_eq!(part.offset_of("B", 1, 1), None);
    assert_eq!(part.offset_of("B", 2, 1), Some(0));
    assert_eq!(part.locate(0), Some((0, 2, 1)));

    // One module's own text.
    let single = SourceMap::single("Main", "a\nbc\n");
    assert_eq!(single.locate(3), Some((0, 2, 2)));
    assert_eq!(single.offset_of("MAIN", 2, 2), Some(3));
}

#[test]
fn canonical_text_has_no_wall_clock_path_or_address() {
    on_a_small_stack(|| {
        let robot = Arc::new(common::robot());
        let start_folder = std::env::current_dir().unwrap();
        let folders = [
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")),
            std::env::temp_dir(),
        ];
        assert_ne!(folders[0], folders[1]);
        for program in common::main_programs() {
            let map = SourceMap::single("GoldenModule", &source_for(&program.module));
            let mut texts = Vec::new();
            for (i, folder) in folders.iter().enumerate() {
                std::env::set_current_dir(folder).unwrap();
                // The second run also has the wall clock stand still now
                // and then.
                let report = run_in_steps(
                    &program.module,
                    &robot,
                    &program.opts,
                    50_000,
                    Duration::from_millis(15),
                    i * 4,
                );
                texts.push(report.exec_log.canonical_text(&program.module, Some(&map)));
            }
            std::env::set_current_dir(&start_folder).unwrap();
            assert_eq!(texts[0], texts[1], "{}", program.name);
            let folder_texts: Vec<String> = folders
                .iter()
                .map(|f| f.to_string_lossy().into_owned())
                .collect();
            for line in texts[0].lines() {
                for forbidden in [":\\", "/home", "/Users", "0x"] {
                    assert!(!line.contains(forbidden), "{}: {line}", program.name);
                }
                for folder in &folder_texts {
                    assert!(!line.contains(folder.as_str()), "{}: {line}", program.name);
                }
            }
        }
    });
}
