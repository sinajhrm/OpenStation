//! M4 simulated I/O end to end: the golden traces of the RAPID-to-trace
//! path (programs built by the app's RAPID build and run on the virtual
//! controller with a scripted cell), the scenario SC-M4-02 driven through
//! the engine commands on a station and on an opened backup, and the same
//! io.* edits typed in the window's Command line.
//!
//! The golden traces hold no move instruction: their times are sums of the
//! decimal numbers written in the programs and the rules, with no math
//! library call, so they are compared exactly on every system. A fixture
//! whose run logs a move is refused (lead note L32 in docs/plan/README.md:
//! traces with moves go through the shared golden helper, which compares
//! within a tolerance off the machine that wrote them). Fixtures are
//! written only with `OPENSTATION_BLESS=1`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use openstation_app::api::{self, Call, Ctx, Outcome};
use openstation_app::hook::AppAutomation;
use openstation_app::imported::write_sample_backup;
use openstation_app::program;
use std::path::{Path, PathBuf};
use virtual_controller::exec::{self, ExecOptions, IoEvent, RunReport};
use virtual_controller::execlog::{LogKind, SourceMap, micros_of};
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

/// Compare `text` with the golden file `path`, or write it when
/// `OPENSTATION_BLESS=1`. A difference names the first line that differs.
fn compare_or_bless(path: &Path, text: &str) {
    if std::env::var("OPENSTATION_BLESS").is_ok_and(|v| v == "1") {
        std::fs::write(path, text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(path)
        .unwrap_or_else(|e| {
            panic!(
                "{}: {e}; write it with OPENSTATION_BLESS=1 cargo test -p openstation-app --test \
                 m4_signals",
                path.display()
            )
        })
        .replace("\r\n", "\n");
    if want == text {
        return;
    }
    let (w, g): (Vec<&str>, Vec<&str>) = (want.lines().collect(), text.lines().collect());
    let n = w.len().max(g.len());
    for i in 0..n {
        let (a, b) = (w.get(i), g.get(i));
        if a != b {
            panic!(
                "{} differs at line {}:\n  golden: {}\n  run:    {}\n(re-bless with \
                 OPENSTATION_BLESS=1 only when the change is meant)",
                path.display(),
                i + 1,
                a.unwrap_or(&"<end of file>"),
                b.unwrap_or(&"<end of file>")
            );
        }
    }
    panic!("{} differs (line ends)", path.display());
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
        other => panic!("no setup for fixture {other}"),
    }
}

/// A fixture compared exactly must log no move.
fn no_moves(name: &str, report: &RunReport) -> Result<(), String> {
    match report
        .exec_log
        .records()
        .iter()
        .find(|r| r.kind == LogKind::Move)
    {
        None => Ok(()),
        Some(r) => Err(format!(
            "{name} logs a move ({}): a golden trace compared exactly holds no move, since a \
             move's times pass through the math library; see lead note L32 in \
             docs/plan/README.md",
            r.text
        )),
    }
}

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
    if let Err(why) = no_moves(name, &report) {
        panic!("{why}");
    }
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

/// Each fixture's run matches its golden trace, and a second run in the
/// same test gives the same bytes.
fn golden(name: &str) -> RunReport {
    let (first, report) = run_fixture(name);
    let (second, _) = run_fixture(name);
    assert_eq!(first, second, "{name}: two runs differ");
    compare_or_bless(&fixtures().join(format!("{name}.trace")), &first);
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

#[test]
fn a_fixture_with_a_move_is_refused() {
    // The guard itself: a module with a move is not a golden trace.
    let text = "MODULE WithMove\n    PROC main()\n        MoveAbsJ [[0,0,0,0,30,0],\
                [9E9,9E9,9E9,9E9,9E9,9E9]],v100,fine,tool0;\n    ENDPROC\nENDMODULE\n";
    let built = program::build_source(text.to_owned(), "6.10.01").unwrap();
    let module = built.module.clone().unwrap();
    let report = exec::execute(
        &module,
        &kine::model::RobotModel::irb4600_40_255(),
        &ExecOptions::default(),
    );
    let why = no_moves("with_move", &report).expect_err("a run with a move must be refused");
    assert!(why.contains("L32") && why.contains("with_move"), "{why}");
    // And a fixture without one passes the guard.
    let (_, handshake) = run_fixture("handshake");
    assert_eq!(no_moves("handshake", &handshake), Ok(()));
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
/// A station's `simulate` runs the code its paths generate; running the
/// RAPID code itself through `simulate` comes with the code-run stations
/// of M4-d1a (docs/decisions.md, package M4-a3a).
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
