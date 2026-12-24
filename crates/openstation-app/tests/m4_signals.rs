//! M4 simulated I/O and interrupts end to end: the golden traces of the
//! RAPID-to-trace path (programs built by the app's RAPID build and run on
//! the virtual controller with a scripted cell), the scenarios SC-M4-02
//! and SC-M4-03 driven through the engine commands on a station and on an
//! opened backup, and the same io.* edits typed in the window's Command
//! line.
//!
//! The golden traces are held by the workspace's one golden helper
//! (`fuzzkit::golden`): exactly, character for character, on the machine
//! that wrote them in a debug build, and closely everywhere else, since a
//! move's times pass through the platform's math library (`sensor_trap`
//! holds one). The traces without a move are also pinned exactly on every
//! system by their tests' own checks of each signal change, whose times are
//! sums of the numbers written in the programs and the rules. Fixtures are
//! written only with `OPENSTATION_BLESS=1`, on the machine that wrote them
//! (docs/decisions.md, package M4-b2).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fuzzkit::golden;
use openstation_app::api::{self, Call, Ctx, Outcome};
use openstation_app::hook::AppAutomation;
use openstation_app::imported::write_sample_backup;
use openstation_app::program;
use std::path::{Path, PathBuf};
use virtual_controller::exec::{self, ExecMark, ExecOptions, IoEvent, RunReport};
use virtual_controller::execlog::{SourceMap, micros_of};
use virtual_controller::io::{
    IoRule, IoSetup, IoSource, Occurrence, SignalDef, SignalKind, Trigger, UnknownSignals,
};

// ---- Golden traces ---------------------------------------------------------

/// The folder of the golden fixtures.
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("vc")
}

/// Seconds as the canonical log prints them: from integer microseconds.
fn time(t: f64) -> String {
    let us = micros_of(t);
    format!("{}.{:06}", us / 1_000_000, us % 1_000_000)
}

/// Where a change came from, as the traces write it.
fn source(s: IoSource) -> String {
    openstation_app::io::source_word(s)
}

fn di(name: &str) -> SignalDef {
    SignalDef::new(name, SignalKind::Di)
}

fn dout(name: &str) -> SignalDef {
    SignalDef::new(name, SignalKind::Do)
}

fn when(id: u32, watched: &str, becomes: f64, after_s: f64, set: &str, value: f64) -> IoRule {
    IoRule {
        id,
        trigger: Trigger::When {
            signal: watched.to_owned(),
            becomes,
            after_s,
            occurrence: Occurrence::Every,
        },
        signal: set.to_owned(),
        value,
    }
}

fn at(id: u32, t: f64, set: &str, value: f64) -> IoRule {
    IoRule {
        id,
        trigger: Trigger::At { t },
        signal: set.to_owned(),
        value,
    }
}

/// The scripted cell of each fixture.
fn setup_of(name: &str) -> IoSetup {
    let strict = |signals: Vec<SignalDef>, rules: Vec<IoRule>| IoSetup {
        signals,
        rules,
        unknown: UnknownSignals::Refuse,
        auto_answer_s: None,
    };
    match name {
        "handshake" => strict(
            vec![dout("doGrip"), di("diGripClosed")],
            vec![
                when(1, "doGrip", 1.0, 0.15, "diGripClosed", 1.0),
                when(2, "doGrip", 0.0, 0.1, "diGripClosed", 0.0),
            ],
        ),
        "timeout_retry" => strict(
            vec![dout("doStart"), di("diDone")],
            vec![IoRule {
                trigger: Trigger::When {
                    signal: "doStart".to_owned(),
                    becomes: 1.0,
                    after_s: 0.3,
                    occurrence: Occurrence::Nth(3),
                },
                ..when(1, "", 0.0, 0.0, "diDone", 1.0)
            }],
        ),
        "pulses" => strict(
            vec![
                dout("doBeep"),
                dout("doFlash"),
                dout("doLater"),
                SignalDef {
                    bits: Some(4),
                    ..SignalDef::new("goJob", SignalKind::Go)
                },
                SignalDef {
                    min: Some(0.0),
                    max: Some(10.0),
                    ..SignalDef::new("aoSpeed", SignalKind::Ao)
                },
            ],
            Vec::new(),
        ),
        "waituntil" => strict(
            vec![di("diReady"), di("diPart"), dout("doGo")],
            vec![at(1, 0.6, "diReady", 1.0), at(2, 1.3, "diReady", 0.0)],
        ),
        // The eye sees a part for 50 ms during the linear move.
        "sensor_trap" => strict(
            vec![di("diPhotoEye"), dout("doLamp")],
            vec![
                at(1, SENSOR_EYE_S, "diPhotoEye", 1.0),
                at(2, SENSOR_EYE_S + 0.05, "diPhotoEye", 0.0),
            ],
        ),
        // Two parts while interrupts are disabled, one while the interrupt
        // sleeps, one after it is watched again.
        "disable_window" => strict(
            vec![
                di("diEye"),
                SignalDef {
                    bits: Some(4),
                    ..SignalDef::new("goHits", SignalKind::Go)
                },
            ],
            vec![
                at(1, 0.2, "diEye", 1.0),
                at(2, 0.4, "diEye", 0.0),
                at(3, 0.6, "diEye", 1.0),
                at(4, 0.8, "diEye", 0.0),
                at(5, 2.0, "diEye", 1.0),
                at(6, 2.2, "diEye", 0.0),
                at(7, 3.0, "diEye", 1.0),
                at(8, 3.05, "diEye", 0.0),
            ],
        ),
        "timer" => strict(vec![dout("doTick"), dout("doOnce")], Vec::new()),
        other => panic!("no setup for fixture {other}"),
    }
}

/// When the photo eye of `sensor_trap` sees its part (s): inside the linear
/// move, which the first run of the fixture showed from about 0.94 s to
/// 3.78 s (the test checks that it is still inside).
const SENSOR_EYE_S: f64 = 1.5;

/// Build a fixture's module with the app's RAPID build and run it.
fn run_fixture(name: &str) -> (String, RunReport) {
    let mod_path = fixtures().join(format!("{name}.mod"));
    let text = std::fs::read_to_string(&mod_path)
        .unwrap()
        .replace("\r\n", "\n");
    let built = program::build_source(text.clone(), "6.10.01").unwrap();
    let module = built
        .module
        .clone()
        .unwrap_or_else(|| panic!("{name} does not build: {:#?}", built.diagnostics));
    let robot = kine::model::RobotModel::irb4600_40_255();
    let opts = ExecOptions {
        io: setup_of(name),
        ..ExecOptions::default()
    };
    let report = exec::execute(&module, &robot, &opts);
    let map = SourceMap::single(&module.name.display, &text);
    let mut out = report.exec_log.canonical_text(&module, Some(&map));
    out.push_str("-- io trace --\n");
    for e in &report.io_trace {
        out.push_str(&format!(
            "{} {} {} {}\n",
            time(e.t),
            e.name,
            openstation_app::io::fmt_value(e.value),
            source(e.source)
        ));
    }
    out.push_str(&format!(
        "-- cycle {} {} --\n",
        time(report.cycle_time_s),
        match &report.error {
            None => "clean".to_owned(),
            Some(e) => format!("error: {}", e.message),
        }
    ));
    (out, report)
}

/// Each fixture's run matches its golden trace as this machine holds it
/// (`fuzzkit::golden`), and a second run in the same test gives the same
/// bytes.
fn golden(name: &str) -> RunReport {
    let (first, report) = run_fixture(name);
    let (second, _) = run_fixture(name);
    assert_eq!(first, second, "{name}: two runs differ");
    golden::compare_or_bless(&fixtures().join(format!("{name}.trace")), &first);
    report
}

/// (t, name, value, source) of a trace, for exact checks of the shape.
fn shape(report: &RunReport) -> Vec<(String, String, String, String)> {
    report
        .io_trace
        .iter()
        .map(|e| {
            (
                time(e.t),
                e.name.clone(),
                openstation_app::io::fmt_value(e.value),
                source(e.source),
            )
        })
        .collect()
}

fn row(t: &str, name: &str, value: &str, source: &str) -> (String, String, String, String) {
    (
        t.to_owned(),
        name.to_owned(),
        value.to_owned(),
        source.to_owned(),
    )
}

#[test]
fn golden_handshake() {
    let report = golden("handshake");
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(
        shape(&report),
        [
            row("0.000000", "doGrip", "1", "program"),
            row("0.150000", "diGripClosed", "1", "rule 1"),
            row("0.400000", "doGrip", "0", "program"),
            row("0.500000", "diGripClosed", "0", "rule 2"),
        ]
    );
    assert_eq!(time(report.cycle_time_s), "0.500000");
}

#[test]
fn golden_timeout_retry() {
    let report = golden("timeout_retry");
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(
        shape(&report),
        [
            row("0.000000", "doStart", "1", "program"),
            row("0.500000", "doStart", "0", "program"),
            row("0.600000", "doStart", "1", "program"),
            row("1.100000", "doStart", "0", "program"),
            row("1.200000", "doStart", "1", "program"),
            row("1.500000", "diDone", "1", "rule 1"),
            row("1.500000", "doStart", "0", "program"),
        ]
    );
    let handled = report
        .log
        .iter()
        .filter(|l| l.contains("error ERR_WAIT_MAXTIME handled in main"))
        .count();
    assert_eq!(handled, 2, "{:#?}", report.log);
}

#[test]
fn golden_pulses() {
    let report = golden("pulses");
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(
        shape(&report),
        [
            row("0.000000", "doBeep", "1", "pulse"),
            row("0.000000", "doFlash", "1", "pulse"),
            row("0.200000", "doBeep", "0", "pulse"),
            row("0.300000", "doLater", "1", "delayed"),
            row("0.500000", "doFlash", "0", "pulse"),
            row("1.000000", "doFlash", "1", "pulse"),
            row("1.000000", "goJob", "5", "program"),
            row("1.000000", "aoSpeed", "2.5", "program"),
            row("1.250000", "doFlash", "0", "pulse"),
        ]
    );
    assert_eq!(time(report.cycle_time_s), "1.500000");
}

#[test]
fn golden_waituntil() {
    let report = golden("waituntil");
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(
        shape(&report),
        [
            row("0.600000", "diReady", "1", "rule 1"),
            row("0.750000", "doGo", "1", "program"),
            row("1.300000", "diReady", "0", "rule 2"),
            row("1.350000", "doGo", "0", "program"),
        ]
    );
    assert!(
        report.log.iter().any(|l| l.contains("no part in time")),
        "{:#?}",
        report.log
    );
}

/// The motion marks of a run (moves carry the override they were planned
/// with; nothing else does), in order.
fn moves(report: &RunReport) -> Vec<ExecMark> {
    report
        .marks
        .iter()
        .filter(|m| m.speed_override.is_some())
        .copied()
        .collect()
}

/// The marks of the waits of a run that took time and are not moves, in
/// order of their start.
fn waits(report: &RunReport) -> Vec<ExecMark> {
    report
        .marks
        .iter()
        .filter(|m| m.speed_override.is_none() && m.t_end > m.t_start)
        .copied()
        .collect()
}

/// The log lines that hold `needle`.
fn log_with<'a>(report: &'a RunReport, needle: &str) -> Vec<&'a str> {
    report
        .log
        .iter()
        .filter(|l| l.contains(needle))
        .map(String::as_str)
        .collect()
}

#[test]
fn golden_sensor_trap() {
    let report = golden("sensor_trap");
    assert!(report.error.is_none(), "{:?}", report.error);
    // The trap routine ran once, at the eye's time, strictly inside the
    // linear move (the second move), and took no time.
    let mv = moves(&report);
    assert_eq!(mv.len(), 2, "{:?}", report.marks);
    let linear = mv[1];
    assert!(
        linear.t_start < SENSOR_EYE_S && SENSOR_EYE_S < linear.t_end,
        "the eye at {SENSOR_EYE_S} s is not inside the linear move {linear:?}"
    );
    assert_eq!(report.traps.len(), 1, "{:?}", report.traps);
    let trap = &report.traps[0];
    assert_eq!((trap.trap.as_str(), trap.intno), ("trEye", 1));
    assert!((trap.t_start - SENSOR_EYE_S).abs() < 1e-9, "{trap:?}");
    assert!((trap.t_end - SENSOR_EYE_S).abs() < 1e-9, "{trap:?}");
    // The lamp went on at that time, in the middle of the move.
    let names: Vec<(String, String, String)> = shape(&report)
        .into_iter()
        .map(|(_, n, v, s)| (n, v, s))
        .collect();
    assert_eq!(
        names,
        [
            ("diPhotoEye".to_owned(), "1".to_owned(), "rule 1".to_owned()),
            ("doLamp".to_owned(), "1".to_owned(), "program".to_owned()),
            ("diPhotoEye".to_owned(), "0".to_owned(), "rule 2".to_owned()),
        ]
    );
    let lamp = &report.io_trace[1];
    assert!((lamp.t - SENSOR_EYE_S).abs() < 1e-9, "{lamp:?}");
    assert_eq!(
        log_with(&report, "TPWrite: eye 1").len(),
        1,
        "{:#?}",
        report.log
    );
    assert_eq!(
        log_with(&report, "TPWrite: traps 1").len(),
        1,
        "{:#?}",
        report.log
    );
    // The move ends the cycle's motion; the trap took nothing from it.
    assert!(
        (report.cycle_time_s - linear.t_end).abs() < 1e-9,
        "{} against {linear:?}",
        report.cycle_time_s
    );
}

#[test]
fn golden_disable_window() {
    let report = golden("disable_window");
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(
        shape(&report),
        [
            row("0.200000", "diEye", "1", "rule 1"),
            row("0.400000", "diEye", "0", "rule 2"),
            row("0.600000", "diEye", "1", "rule 3"),
            row("0.800000", "diEye", "0", "rule 4"),
            // IEnable at 1 s: the two queued interrupts, first in first
            // out; the first trap routine's wait keeps the second queued.
            row("1.000000", "goHits", "1", "program"),
            row("1.100000", "goHits", "2", "program"),
            // Asleep: the part at 2 s is dropped.
            row("2.000000", "diEye", "1", "rule 5"),
            row("2.200000", "diEye", "0", "rule 6"),
            // Watched again: the part at 3 s runs it during the wait.
            row("3.000000", "diEye", "1", "rule 7"),
            row("3.000000", "goHits", "3", "program"),
            row("3.050000", "diEye", "0", "rule 8"),
        ]
    );
    let starts: Vec<String> = report.traps.iter().map(|t| time(t.t_start)).collect();
    assert_eq!(starts, ["1.000000", "1.100000", "3.000000"]);
    assert_eq!(log_with(&report, "interrupt 1 queued").len(), 2);
    assert_eq!(log_with(&report, "interrupt 1 ignored: ISleep").len(), 1);
    // The I/O tab's and io.trace's counts: two queued, one ignored.
    assert_eq!(
        openstation_app::io::interrupt_counts(&report),
        openstation_app::io::InterruptCounts {
            queued: 2,
            ignored: 1
        }
    );
    assert_eq!(log_with(&report, "TPWrite: hits 3").len(), 1);
    // The main wait's time limit is its own: the trap at 3 s ran inside it.
    assert_eq!(time(report.cycle_time_s), "3.200000");
}

#[test]
fn golden_timer() {
    let report = golden("timer");
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(
        shape(&report),
        [
            row("0.100000", "doOnce", "1", "program"),
            row("0.250000", "doTick", "1", "pulse"),
            row("0.300000", "doTick", "0", "pulse"),
            row("0.500000", "doTick", "1", "pulse"),
            row("0.550000", "doTick", "0", "pulse"),
            row("0.750000", "doTick", "1", "pulse"),
            row("0.800000", "doTick", "0", "pulse"),
        ]
    );
    let traps: Vec<(String, u32, String)> = report
        .traps
        .iter()
        .map(|t| (t.trap.clone(), t.intno, time(t.t_start)))
        .collect();
    assert_eq!(
        traps,
        [
            ("trOnce".to_owned(), 2, "0.100000".to_owned()),
            ("trTick".to_owned(), 1, "0.250000".to_owned()),
            ("trTick".to_owned(), 1, "0.500000".to_owned()),
            ("trTick".to_owned(), 1, "0.750000".to_owned()),
        ]
    );
    assert_eq!(log_with(&report, "TPWrite: once 2").len(), 1);
    assert_eq!(log_with(&report, "TPWrite: ticks 3").len(), 1);
    assert_eq!(time(report.cycle_time_s), "1.400000");
}

// ---- SC-M4-02 --------------------------------------------------------------

/// The module of SC-M4-02 (docs/plan/m4-signals-interrupts.md, M4-a3a).
const SC_MODULE: &str = "MODULE MainModule
  VAR num nTry := 0;
  PROC main()
    FOR i FROM 1 TO 2 DO
      SetDO doTorch, 1;
      WaitDI diArcOk, 1 \\MaxTime:=1;
      SetDO doTorch, 0;
    ENDFOR
  ERROR
    IF ERRNO = ERR_WAIT_MAXTIME AND nTry < 1 THEN
      nTry := nTry + 1;
      SetDO doTorch, 0;
      WaitTime 0.5;
      SetDO doTorch, 1;
      RETRY;
    ENDIF
    RAISE;
  ENDPROC
ENDMODULE
";

/// A fresh folder of this test's own under the system temp folder.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openstation-m4-signals-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(app: &mut AppAutomation, call: Call) -> Outcome {
    let shown = call.to_text();
    let mut ctx = Ctx {
        app,
        settings: None,
    };
    api::run(&mut ctx, &call).unwrap_or_else(|e| panic!("{shown}: {}", e.message))
}

fn line(app: &mut AppAutomation, text: &str) -> Outcome {
    run(app, Call::parse(text).unwrap())
}

/// The two rules of the scenario.
const RULES: [&str; 2] = [
    "io.react when=doTorch becomes=1 after=0.2 signal=diArcOk value=1 from=2",
    "io.react when=doTorch becomes=0 after=0 signal=diArcOk value=0",
];

/// The station of the scenario: the robot, the RAPID, the two signals and
/// the two rules, all through the engine.
fn sc_station() -> AppAutomation {
    let mut app = AppAutomation::default();
    line(&mut app, "station.new robot=irb4600-40-2.55");
    run(&mut app, Call::new("rapid.write").with("text", SC_MODULE));
    line(&mut app, "io.signal.add names=doTorch type=do");
    line(&mut app, "io.signal.add names=diArcOk type=di");
    for r in RULES {
        line(&mut app, r);
    }
    app
}

/// Run the station's RAPID code with the station's I/O, as the window's
/// RAPID tab runs it, and keep the run as the last simulation.
///
/// A station's `simulate` runs the code its paths generate unless the
/// station is set to run its code (`program.runs from=code`,
/// docs/decisions.md, package M4-d1a); this helper runs the code as the
/// RAPID tab's own button does (docs/decisions.md, package M4-a3a).
fn run_station_code(app: &mut AppAutomation) -> &RunReport {
    let state = &app.state;
    let robot = state.robot.as_ref().unwrap();
    let text = state.rapid.as_ref().unwrap().text.clone();
    let sim = program::simulate_source_with(
        &state.station,
        robot,
        text,
        &state.program.robotware,
        "main",
        &program::RunControls {
            io: state.io.setup_for_run(None),
            ..program::RunControls::default()
        },
    )
    .unwrap();
    app.last_sim = Some(sim);
    &app.last_sim.as_ref().unwrap().report
}

/// The trace the scenario expects: (t, name, value, source).
const SC_TRACE: [(f64, &str, f64, &str); 10] = [
    (0.0, "doTorch", 1.0, "program"),
    (1.0, "doTorch", 0.0, "program"),
    (1.5, "doTorch", 1.0, "program"),
    (1.7, "diArcOk", 1.0, "rule 1"),
    (1.7, "doTorch", 0.0, "program"),
    (1.7, "diArcOk", 0.0, "rule 2"),
    (1.7, "doTorch", 1.0, "program"),
    (1.9, "diArcOk", 1.0, "rule 1"),
    (1.9, "doTorch", 0.0, "program"),
    (1.9, "diArcOk", 0.0, "rule 2"),
];

fn assert_sc_trace(trace: &[IoEvent], with_sources: bool) {
    assert_eq!(trace.len(), SC_TRACE.len(), "{trace:#?}");
    for (e, (t, name, value, src)) in trace.iter().zip(SC_TRACE) {
        assert!((e.t - t).abs() < 1e-9, "{e:?} is not at {t} s");
        assert_eq!((e.name.as_str(), e.value), (name, value), "{e:?}");
        if with_sources {
            assert_eq!(source(e.source), src, "{e:?}");
        }
    }
}

/// The text two runs must give byte for byte: the canonical execution log
/// and the trace.
fn run_text(report: &RunReport, app: &AppAutomation) -> String {
    let source = &app.last_sim.as_ref().unwrap().source;
    let built = program::build_source(source.clone(), "6.10.01").unwrap();
    let module = built.module.unwrap();
    let mut out = report.exec_log.canonical_text(&module, None);
    for e in &report.io_trace {
        out.push_str(&format!(
            "{:?} {} {:?} {}\n",
            e.t,
            e.name,
            e.value,
            source_word(e.source)
        ));
    }
    out
}

fn source_word(s: IoSource) -> String {
    openstation_app::io::source_word(s)
}

#[test]
fn sc_m4_02_scripted_inputs_timeouts_and_retry() {
    // GIVEN the station, WHEN the signals and rules are set and it runs.
    let mut app = sc_station();
    let report = run_station_code(&mut app).clone();
    // THEN the trace is exactly this, in order.
    assert_sc_trace(&report.io_trace, true);
    assert!(
        report
            .log
            .iter()
            .any(|l| l.contains("error ERR_WAIT_MAXTIME handled in main (t=1.000 s)")),
        "{:#?}",
        report.log
    );
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(
        (report.cycle_time_s - 1.9).abs() < 1e-9,
        "{}",
        report.cycle_time_s
    );
    // The engine reads the same run.
    let trace = line(&mut app, "io.trace");
    assert_eq!(trace.rows.len(), 10, "{:#?}", trace.rows);
    assert_eq!(trace.rows[3], "1.700 s  diArcOk = 1  (rule 1)");
    let v = line(&mut app, "io.value signal=diArcOk t=1.8");
    assert!(
        v.message.starts_with("diArcOk was 0 at 1.800 s"),
        "{}",
        v.message
    );

    // A second run in a fresh AppAutomation: the same bytes.
    let mut again = sc_station();
    let second = run_station_code(&mut again).clone();
    assert_eq!(run_text(&report, &app), run_text(&second, &again));
    assert_eq!(report.log, second.log);

    // Save and open: the two signals and the two rules, the same numbers.
    let dir = scratch("sc");
    let file = dir.join("sc.ostation");
    line(&mut app, &format!("save path=\"{}\"", file.display()));
    let rules_before = line(&mut app, "io.rules").rows;
    let signals_before = line(&mut app, "io.signals").rows;
    let mut opened = AppAutomation::default();
    line(&mut opened, &format!("open path=\"{}\"", file.display()));
    assert_eq!(line(&mut opened, "io.rules").rows, rules_before);
    assert_eq!(
        rules_before,
        [
            "1  when doTorch becomes 1, 0.200 s later set diArcOk to 1 (from the 2nd time)",
            "2  when doTorch becomes 0, 0.000 s later set diArcOk to 0",
        ]
    );
    let names = |rows: &[String]| -> Vec<String> {
        rows.iter()
            .map(|r| r.split_whitespace().next().unwrap_or_default().to_owned())
            .collect()
    };
    assert_eq!(
        names(&line(&mut opened, "io.signals").rows),
        names(&signals_before)
    );
    assert_eq!(names(&signals_before), ["doTorch", "diArcOk"]);
    assert_eq!(opened.state.io, app.state.io);

    // The same module in a backup, the same two rules: the same sequence
    // (a rule drives diArcOk, so the backup's 0.5 s answer does not).
    let cell = dir.join("cell");
    write_sample_backup(&cell).unwrap();
    let mut backup = AppAutomation::default();
    line(&mut backup, &format!("open path=\"{}\"", cell.display()));
    // The backup's other modules use its tool and work object, declared in
    // its MainModule: they stay, around the scenario's program.
    let text = SC_MODULE.replacen(
        "  VAR num nTry := 0;\n",
        "  PERS tooldata tTorch:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];\n  \
         TASK PERS wobjdata wTable:=[FALSE,TRUE,\"\",[[1300,-250,500],[1,0,0,0]],[[0,0,0],\
         [1,0,0,0]]];\n  VAR num nTry := 0;\n",
        1,
    );
    run(
        &mut backup,
        Call::new("rapid.write")
            .with("module", "MainModule")
            .with("text", &text),
    );
    for r in RULES {
        line(&mut backup, r);
    }
    line(&mut backup, "simulate entry=main");
    let in_backup = backup.last_sim.as_ref().unwrap().report.clone();
    assert!(in_backup.error.is_none(), "{:?}", in_backup.error);
    assert_sc_trace(&in_backup.io_trace, true);
    assert!(
        !in_backup
            .io_trace
            .iter()
            .any(|e| e.source == IoSource::Answer)
    );

    // Without the rule that answers from the 2nd time, the second attempt
    // times out too and the code-less RAISE reaches the system.
    line(&mut app, "io.rule.delete ids=1");
    let failed = run_station_code(&mut app).clone();
    let err = failed.error.expect("the run must fail").message;
    assert!(err.contains("ERR_WAIT_MAXTIME"), "{err}");
}

// ---- SC-M4-03 --------------------------------------------------------------

/// The module of SC-M4-03 (docs/plan/m4-signals-interrupts.md, M4-b2). The
/// tool, the work object and the two targets are copied from the sample
/// backup and its tests (`tests/controller_services.rs`), where the IRB
/// 4600-40/2.55 reaches them; the station and the backup run the same text.
const SC3_MODULE: &str = "MODULE MainModule
  PERS tooldata tTorch:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];
  TASK PERS wobjdata wTable:=[FALSE,TRUE,\"\",[[1300,-250,500],[1,0,0,0]],[[0,0,0],[1,0,0,0]]];
  CONST robtarget pA:=[[100,100,50],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  CONST robtarget pB:=[[300,300,50],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  VAR intnum irEye;
  VAR num nTrap := 0;
  PROC main()
    MoveJ pA,v1000,fine,tTorch\\WObj:=wTable;
    CONNECT irEye WITH trEye;
    ISignalDI diPhotoEye, 1, irEye;
    MoveL pB,v100,fine,tTorch\\WObj:=wTable;
    ISleep irEye;
    WaitTime 1;
    IWatch irEye;
    IDisable;
    WaitTime 1;
    IEnable;
    WaitTime 0.5;
  ENDPROC
  TRAP trEye
    nTrap := nTrap + 1;
    SetDO doLamp, 1;
    TPWrite \"eye \"\\Num:=INTNO;
  ENDTRAP
ENDMODULE
";

/// What the scenario reads from a first run without rules: the linear
/// move's mark [m0, m1], the starts of the two one-second waits (s0, d0),
/// and the cycle time.
#[derive(Debug, Clone, Copy)]
struct Sc3Times {
    m0: f64,
    m1: f64,
    s0: f64,
    d0: f64,
    cycle: f64,
}

impl Sc3Times {
    /// The middle of the linear move, where the eye sees its first part.
    fn mid(&self) -> f64 {
        (self.m0 + self.m1) / 2.0
    }
}

/// The times of a run of [`SC3_MODULE`]: two moves, then the waits of 1,
/// 1 and 0.5 s.
fn sc3_times(report: &RunReport, what: &str) -> Sc3Times {
    assert!(report.error.is_none(), "{what}: {:?}", report.error);
    let mv = moves(report);
    assert_eq!(mv.len(), 2, "{what}: {:?}", report.marks);
    let w = waits(report);
    let lengths: Vec<f64> = w.iter().map(|m| m.t_end - m.t_start).collect();
    assert_eq!(lengths.len(), 3, "{what}: {:?}", report.marks);
    for (got, want) in lengths.iter().zip([1.0, 1.0, 0.5]) {
        assert!((got - want).abs() < 1e-9, "{what}: waits {lengths:?}");
    }
    Sc3Times {
        m0: mv[1].t_start,
        m1: mv[1].t_end,
        s0: w[0].t_start,
        d0: w[1].t_start,
        cycle: report.cycle_time_s,
    }
}

/// The scenario's six timed inputs on the photo eye, at times of `t`.
fn sc3_rules(t: &Sc3Times) -> Vec<String> {
    let mid = t.mid();
    [
        (mid, 1),
        (mid + 0.05, 0),
        (t.s0 + 0.5, 1),
        (t.s0 + 0.55, 0),
        (t.d0 + 0.5, 1),
        (t.d0 + 0.55, 0),
    ]
    .iter()
    .map(|(at, v)| format!("io.at t={at:?} signal=diPhotoEye value={v}"))
    .collect()
}

/// The log record of the interrupt line `starts` that a scripted input
/// at `at` (s, within 1e-9 s) caused: the record right after the input's.
fn interrupt_record_after(report: &RunReport, at: f64, starts: &str, what: &str) {
    let event = report
        .io_trace
        .iter()
        .find(|e| e.name == "diPhotoEye" && e.value == 1.0 && (e.t - at).abs() < 1e-9)
        .unwrap_or_else(|| {
            panic!(
                "{what}: no rise of the eye at {at} s: {:#?}",
                report.io_trace
            )
        });
    let records = report.exec_log.records();
    let line = records
        .iter()
        .position(|r| r.text.starts_with(starts))
        .unwrap_or_else(|| panic!("{what}: no \"{starts}\" in {:#?}", report.log));
    assert_eq!(records[line].t_us, micros_of(event.t), "{what}: {starts}");
    assert!(
        line > 0 && records[line - 1].text.starts_with("Input diPhotoEye := 1"),
        "{what}: \"{starts}\" does not follow the eye's input"
    );
}

/// Everything SC-M4-03 says of a run with the rules, against the first
/// run's times `t` of the same source.
fn assert_sc3(report: &RunReport, t: &Sc3Times, what: &str) {
    assert!(report.error.is_none(), "{what}: {:?}", report.error);
    // Two trap routines: the first at the eye's time, strictly inside the
    // linear move, with the lamp set then.
    assert_eq!(
        report.traps.len(),
        2,
        "{what}: {:?} against {t:?}\n{:#?}",
        report.traps,
        report.log
    );
    let first = &report.traps[0];
    assert!((first.t_start - t.mid()).abs() < 1e-9, "{what}: {first:?}");
    assert!(t.m0 < first.t_start && first.t_start < t.m1, "{what}");
    let lamp = report
        .io_trace
        .iter()
        .find(|e| e.name == "doLamp")
        .unwrap_or_else(|| panic!("{what}: the lamp never went on"));
    assert_eq!(
        (lamp.value, lamp.source),
        (1.0, IoSource::Program),
        "{what}"
    );
    assert!((lamp.t - first.t_start).abs() < 1e-9, "{what}: {lamp:?}");
    // Asleep: the part at s0 + 0.5 is ignored, no trap routine in the
    // first one-second wait.
    interrupt_record_after(report, t.s0 + 0.5, "interrupt 1 ignored: ISleep", what);
    assert!(
        report
            .traps
            .iter()
            .all(|r| r.t_start < t.s0 || r.t_start > t.s0 + 1.0),
        "{what}: {:?}",
        report.traps
    );
    // Disabled: the part at d0 + 0.5 waits in the queue until IEnable.
    interrupt_record_after(report, t.d0 + 0.5, "interrupt 1 queued", what);
    let second = &report.traps[1];
    assert!(
        (second.t_start - (t.d0 + 1.0)).abs() < 1e-9,
        "{what}: {second:?}"
    );
    let lamp_again = report
        .io_trace
        .iter()
        .rfind(|e| e.name == "doLamp")
        .unwrap_or_else(|| panic!("{what}: no lamp"));
    assert!(
        (lamp_again.t - second.t_start).abs() < 1e-9,
        "{what}: {lamp_again:?}"
    );
    // INTNO is irEye's number, 1, both times.
    let eyes = report
        .log
        .iter()
        .filter(|l| l.as_str() == "TPWrite: eye 1")
        .count();
    assert_eq!(eyes, 2, "{what}: {:#?}", report.log);
    // The trap routines took no time: the move and the cycle as before.
    let linear = moves(report)[1];
    assert!(
        (linear.t_start - t.m0).abs() < 1e-9 && (linear.t_end - t.m1).abs() < 1e-9,
        "{what}: {linear:?} against {t:?}"
    );
    assert!((report.cycle_time_s - t.cycle).abs() < 1e-9, "{what}");
}

/// (name, value, source) of a run's trace.
fn names_values_sources(report: &RunReport) -> Vec<(String, String, String)> {
    shape(report)
        .into_iter()
        .map(|(_, n, v, s)| (n, v, s))
        .collect()
}

/// The station of SC-M4-03 with its two signals, and the times of its
/// first run.
fn sc3_station() -> (AppAutomation, Sc3Times) {
    let mut app = AppAutomation::default();
    line(&mut app, "station.new robot=irb4600-40-2.55");
    run(&mut app, Call::new("rapid.write").with("text", SC3_MODULE));
    line(&mut app, "io.signal.add names=diPhotoEye type=di");
    line(&mut app, "io.signal.add names=doLamp type=do");
    let times = sc3_times(run_station_code(&mut app), "station, first run");
    (app, times)
}

#[test]
fn sc_m4_03_sensor_trap_during_motion_and_disable_window() {
    // GIVEN the station, its signals and a first run without rules.
    let (mut app, t) = sc3_station();
    assert!(t.m0 < t.m1 && t.m1 <= t.s0 && t.s0 + 1.0 <= t.d0, "{t:?}");
    // WHEN the eye sees a part in the middle of the move, in the ISleep
    // window and in the IDisable window.
    for r in sc3_rules(&t) {
        line(&mut app, &r);
    }
    let report = run_station_code(&mut app).clone();
    // THEN the trap routines run as the scenario says.
    assert_sc3(&report, &t, "station");
    let sequence = names_values_sources(&report);
    let want: Vec<(String, String, String)> = [
        ("diPhotoEye", "1", "rule 1"),
        ("doLamp", "1", "program"),
        ("diPhotoEye", "0", "rule 2"),
        ("diPhotoEye", "1", "rule 3"),
        ("diPhotoEye", "0", "rule 4"),
        ("diPhotoEye", "1", "rule 5"),
        ("diPhotoEye", "0", "rule 6"),
        // The second trap routine's SetDO, at IEnable: every write of the
        // program is traced, also one that leaves the value as it was.
        ("doLamp", "1", "program"),
    ]
    .iter()
    .map(|(n, v, s)| ((*n).to_owned(), (*v).to_owned(), (*s).to_owned()))
    .collect();
    assert_eq!(sequence, want);
    // The engine's io.trace lists both trap routines and the two
    // interrupts that did not run one at once.
    let trace = line(&mut app, "io.trace");
    assert!(
        trace.message.contains("2 trap routine runs")
            && trace.message.contains("1 interrupt queued")
            && trace.message.contains("1 interrupt ignored"),
        "{}",
        trace.message
    );
    let traps: Vec<&String> = trace
        .rows
        .iter()
        .filter(|r| r.contains("TRAP trEye"))
        .collect();
    assert_eq!(traps.len(), 2, "{:#?}", trace.rows);
    assert!(trace.rows.iter().any(|r| r.ends_with("interrupt 1 queued")));
    assert!(
        trace
            .rows
            .iter()
            .any(|r| r.ends_with("interrupt 1 ignored: ISleep"))
    );

    // A second run of the same station: the same log and trace, byte for
    // byte.
    let (mut again, t2) = sc3_station();
    for r in sc3_rules(&t2) {
        line(&mut again, &r);
    }
    let second = run_station_code(&mut again).clone();
    assert_eq!(run_text(&report, &app), run_text(&second, &again));
    assert_eq!(report.log, second.log);

    // The same module in the sample backup, with the rules at the times of
    // that backup's own first run: the same sequence, the trap routines at
    // the same places of its own run; the two signals are not in its
    // EIO.cfg and are taken with a note each.
    let dir = scratch("sc3");
    let cell = dir.join("cell");
    write_sample_backup(&cell).unwrap();
    let mut backup = AppAutomation::default();
    line(&mut backup, &format!("open path=\"{}\"", cell.display()));
    run(
        &mut backup,
        Call::new("rapid.write")
            .with("module", "MainModule")
            .with("text", SC3_MODULE),
    );
    // A backup's run starts where its robot stands, and a run leaves the
    // robot at its end: both runs start from the all-zero pose.
    line(&mut backup, "robot.home");
    line(&mut backup, "simulate entry=main");
    let first = backup.last_sim.as_ref().unwrap().report.clone();
    let tb = sc3_times(&first, "backup, first run");
    for r in sc3_rules(&tb) {
        line(&mut backup, &r);
    }
    line(&mut backup, "robot.home");
    line(&mut backup, "simulate entry=main");
    let in_backup = backup.last_sim.as_ref().unwrap().report.clone();
    assert_sc3(&in_backup, &tb, "backup");
    assert_eq!(names_values_sources(&in_backup), want);
    for name in ["diphotoeye", "dolamp"] {
        let notes = in_backup
            .log
            .iter()
            .filter(|l| {
                l.to_ascii_lowercase()
                    .contains(&format!("signal {name} is not in the signal list"))
            })
            .count();
        assert_eq!(notes, 1, "{name}: {:#?}", in_backup.log);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A trap routine that waits while the robot is still on the move it
/// interrupted: the time of that wait was spent once, on the move. The
/// backup's time per routine counts it for the move's routine and not a
/// second time for the trap routine, so the times never add up to more
/// than the cycle (the run's trap list says which instructions ran in a
/// trap routine).
#[test]
fn a_trap_routines_wait_inside_a_move_is_counted_once_in_the_time_per_routine() {
    let dir = scratch("trap-time");
    let cell = dir.join("cell");
    write_sample_backup(&cell).unwrap();
    let mut backup = AppAutomation::default();
    line(&mut backup, &format!("open path=\"{}\"", cell.display()));
    // The sample's main module with a timer interrupt 0.2 s into the run,
    // whose trap routine waits 0.3 s; its tool and work object stay.
    let text = "MODULE MainModule\n  PERS tooldata \
                tTorch:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];\n  TASK PERS \
                wobjdata \
                wTable:=[FALSE,TRUE,\"\",[[1300,-250,500],[1,0,0,0]],[[0,0,0],[1,0,0,0]]];\n  VAR \
                intnum iTick;\n  PROC main()\n    CONNECT iTick WITH trTick;\n    ITimer \\Single, \
                0.2, iTick;\n    GoHome;\n    Seam_1;\n    IDelete iTick;\n  ENDPROC\n  TRAP \
                trTick\n    WaitTime 0.3;\n  ENDTRAP\nENDMODULE\n";
    run(
        &mut backup,
        Call::new("rapid.write")
            .with("module", "MainModule")
            .with("text", text),
    );
    line(&mut backup, "simulate entry=main");
    let report = backup.last_sim.as_ref().unwrap().report.clone();
    assert!(report.error.is_none(), "{:?}", report.error);
    // The trap routine ran once, from 0.2 s to 0.5 s.
    assert_eq!(report.traps.len(), 1, "{:?}", report.traps);
    let trap = &report.traps[0];
    assert!((trap.t_start - 0.2).abs() < 1e-9 && (trap.t_end - 0.5).abs() < 1e-9);
    let cell = backup.state.cell.as_ref().unwrap();
    let insights = cell.insights.as_ref().expect("the run's insights");
    let tick = cell.build.routine_by_name("trTick").expect("trTick");
    // How much of the trap routine's wait fell inside moves of other
    // routines (the robot was moving all that while).
    let on_moves: f64 = insights
        .marks
        .iter()
        .filter(|m| m.mv.is_some() && m.routine != Some(tick))
        .map(|m| (m.t_end.min(trap.t_end) - m.t_start.max(trap.t_start)).max(0.0))
        .sum();
    assert!(
        on_moves > 0.1,
        "the wait is to overlap a move, but only {on_moves} s of it does"
    );
    let counted = insights
        .stats
        .routines
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("trTick"))
        .map_or(0.0, |(_, t)| *t);
    assert!(
        (counted - (0.3 - on_moves)).abs() < 1e-9,
        "trTick is counted {counted} s; {on_moves} s of its 0.3 s wait were on a move"
    );
    let total: f64 = insights.stats.routines.iter().map(|(_, t)| *t).sum();
    assert!(
        total <= insights.stats.cycle_s + 1e-9,
        "the routines add up to {total} s of a cycle of {} s",
        insights.stats.cycle_s
    );
    // The time not counted twice is the wait's, not a move's: the moves'
    // own times are whole.
    let moving: f64 = insights
        .marks
        .iter()
        .filter(|m| m.mv.is_some())
        .map(|m| m.t_end - m.t_start)
        .sum();
    assert!(
        total >= moving - 1e-9,
        "{total} s against {moving} s of moves"
    );
}

/// The window's Command line: the io.* edits change the window's own I/O
/// model and history, for a station and for an opened backup alike (a
/// backup's program edits run on a copy of it in the background; the
/// io.* commands must not, or their change and undo step stay in the copy).
#[test]
fn window_command_line_io_edits_are_one_undo_step_for_station_and_backup() {
    use openstation_app::ui::Startup;
    use openstation_app::ui::testkit::Headless;
    let dir = scratch("window");
    let cell = dir.join("cell");
    write_sample_backup(&cell).unwrap();
    for with_backup in [false, true] {
        let what = if with_backup { "backup" } else { "station" };
        let mut h = Headless::new(Startup::default());
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", cell.display())).unwrap();
            h.frames(2);
            assert!(h.app.automation.state.cell.is_some());
        }
        let io = |h: &Headless| h.app.automation.state.io.clone();
        let before = io(&h);
        h.type_line("io.signal.add names=diExtra,diMore type=di");
        let added = io(&h);
        assert_eq!(added.signals.len(), before.signals.len() + 2, "{what}");
        h.type_line("io.at t=1 signal=diExtra value=1");
        assert_eq!(io(&h).rules.len(), 1, "{what}: {}", h.status());
        h.type_line("io.signals");
        h.type_line("io.rule.delete ids=1");
        assert!(io(&h).rules.is_empty(), "{what}: {}", h.status());
        h.type_line("io.answer s=1.5");
        let answer = |h: &Headless| match &h.app.automation.state.cell {
            Some(c) => c.response_s,
            None => h.app.automation.state.io.answer_s,
        };
        assert_eq!(answer(&h), Some(1.5), "{what}");
        // Each was one step of the window's history.
        h.type_line("undo");
        assert_ne!(answer(&h), Some(1.5), "{what}");
        h.type_line("undo");
        assert_eq!(io(&h).rules.len(), 1, "{what}");
        h.type_line("undo");
        assert!(io(&h).rules.is_empty(), "{what}");
        h.type_line("undo");
        assert_eq!(io(&h), before, "{what}");
    }
}
