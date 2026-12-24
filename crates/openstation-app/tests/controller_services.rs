//! The controller's execution services through the engine commands
//! (`controller.*`) and through its host: the scenarios SC-M4-20 (steps,
//! stops and the pointers on the virtual controller) and SC-M4-21 (the
//! execution log of a run through the host is the log of a headless run),
//! and the rules of the commands themselves.
//!
//! The backup of these tests is the synthetic sample
//! (`write_sample_backup`) with its main module replaced by a program
//! written here; nothing comes from a real cell.
//!
//! "The same log" and "equal hashes" compare runs made here, in one test
//! run on one machine: no number of a run is compared with stored digits.
//! Times inside moves come from another run of the same test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use automation_api::{AutomationHook, Probe, ProbeValue, SimulationRequest};
use controller_api::{ControllerError, ErrorKind, ExecState, RobotController, RunMode, StartMode};
use openstation_app::api::{self, Call, CmdKind, Ctx, Outcome};
use openstation_app::controller_host::{
    ControllerHandle, HostCmd, HostCore, HostView, MAX_KEPT_EVENTS,
};
use openstation_app::hook::AppAutomation;
use openstation_app::imported::write_sample_backup;
use openstation_app::state::AppState;
use openstation_app::{agent, program, vcbuild};
use virtual_controller::controller::{Pace, VirtualController};
use virtual_controller::exec::RunReport;

// ---- Helpers -----------------------------------------------------------------

/// A fresh folder of this test's own under the system temp folder.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openstation-controller-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run a command without a window.
fn try_run(app: &mut AppAutomation, text: &str) -> Result<Outcome, String> {
    let call = Call::parse(text).unwrap();
    let mut ctx = Ctx {
        app,
        settings: None,
    };
    api::run(&mut ctx, &call).map_err(|e| e.message)
}

#[track_caller]
fn run(app: &mut AppAutomation, text: &str) -> Outcome {
    try_run(app, text).unwrap_or_else(|e| panic!("{text}: {e}"))
}

#[track_caller]
fn fails(app: &mut AppAutomation, text: &str) -> String {
    match try_run(app, text) {
        Ok(o) => panic!("{text} should be refused, but: {}", o.message),
        Err(e) => e,
    }
}

/// The row of a listing that starts with `label`, without the label.
#[track_caller]
fn row<'a>(outcome: &'a Outcome, label: &str) -> &'a str {
    outcome
        .rows
        .iter()
        .find_map(|r| r.strip_prefix(label))
        .unwrap_or_else(|| panic!("no row {label:?} in {:#?}", outcome.rows))
}

/// A pointer row `Module:line:col in Routine` as (module, line, routine).
#[track_caller]
fn pointer(text: &str) -> (String, u32, String) {
    let (place, routine) = text
        .split_once(" in ")
        .unwrap_or_else(|| panic!("not a pointer: {text:?}"));
    let mut parts = place.split(':');
    let module = parts.next().unwrap().to_owned();
    let line = parts.next().unwrap().parse().unwrap();
    (module, line, routine.to_owned())
}

/// The program pointer of a `controller.state` listing.
#[track_caller]
fn pp(state: &Outcome) -> (String, u32, String) {
    pointer(row(state, "program pointer: "))
}

/// The line (from 1) of the program below that holds `needle`.
#[track_caller]
fn line_of(needle: &str) -> u32 {
    let at = MAIN
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} is not in the program"));
    u32::try_from(MAIN[..at].matches('\n').count() + 1).unwrap()
}

/// The main module of the scenarios, in the sample backup's place: `main`
/// calls `PathA` and `PathB` (three zoned linear moves and one to a stop
/// point each), adds 1 to the module variable `nCount` after each, sets a
/// digital output of the sample's EIO.cfg, waits half a second, and goes
/// home (a joint move of the sample's system module: the one move planned
/// after the change of the speed override in SC-M4-20). The tool and the
/// work object are the sample's, which its other modules use.
const MAIN: &str = "MODULE MainModule
  PERS tooldata tTorch:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];
  TASK PERS wobjdata wTable:=[FALSE,TRUE,\"\",[[1300,-250,500],[1,0,0,0]],[[0,0,0],[1,0,0,0]]];
  CONST robtarget pA1:=[[100,100,50],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  CONST robtarget pA2:=[[300,100,50],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  CONST robtarget pA3:=[[300,300,50],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  CONST robtarget pA4:=[[100,300,50],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  CONST robtarget pB1:=[[100,100,120],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  CONST robtarget pB2:=[[300,100,120],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  CONST robtarget pB3:=[[300,300,120],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  CONST robtarget pB4:=[[100,300,120],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];
  VAR num nCount := 0;
  PROC main()
    PathA;
    nCount := nCount + 1;
    PathB;
    nCount := nCount + 1;
    SetDO doTorch, 1;
    WaitTime 0.5;
    GoHome;
  ENDPROC
  PROC PathA()
    MoveL pA1,v200,z10,tTorch\\WObj:=wTable;
    MoveL pA2,v200,z10,tTorch\\WObj:=wTable;
    MoveL pA3,v200,z10,tTorch\\WObj:=wTable;
    MoveL pA4,v200,fine,tTorch\\WObj:=wTable;
  ENDPROC
  PROC PathB()
    MoveL pB1,v200,z10,tTorch\\WObj:=wTable;
    MoveL pB2,v200,z10,tTorch\\WObj:=wTable;
    MoveL pB3,v200,z10,tTorch\\WObj:=wTable;
    MoveL pB4,v200,fine,tTorch\\WObj:=wTable;
  ENDPROC
ENDMODULE
";

/// The synthetic backup in the new folder `dir/name`: the sample backup
/// with [`MAIN`] as its main module (written with CRLF line ends, as the
/// sample's files are).
fn backup_folder(dir: &Path, name: &str) -> PathBuf {
    let cell = dir.join(name);
    write_sample_backup(&cell).unwrap();
    let main = cell
        .join("RAPID")
        .join("TASK1")
        .join("PROGMOD")
        .join("MainModule.mod");
    assert!(main.is_file(), "the sample's main module");
    std::fs::write(&main, MAIN.replace('\n', "\r\n")).unwrap();
    cell
}

/// That backup opened.
fn backup_app(dir: &Path, name: &str) -> AppAutomation {
    let cell = backup_folder(dir, name);
    let mut app = AppAutomation::default();
    run(&mut app, &format!("open path=\"{}\"", cell.display()));
    let opened = app.state.cell.as_ref().expect("the backup is open");
    assert!(opened.build.is_clean(), "{:#?}", opened.build.diagnostics);
    app
}

/// The demo station.
fn demo() -> AppAutomation {
    AppAutomation::new(AppState::demo())
}

/// The canonical execution log of the program loaded in the controller.
fn execlog(app: &mut AppAutomation) -> Vec<String> {
    run(app, "controller.execlog").rows
}

/// The SHA-256 of that log.
fn execlog_hash(app: &mut AppAutomation) -> String {
    let hash = run(app, "controller.execlog hash=true");
    assert_eq!(hash.rows.len(), 1);
    assert_eq!(hash.rows[0].len(), 64, "{}", hash.rows[0]);
    hash.rows[0].clone()
}

/// A virtual time in whole microseconds as `controller.wait until=` takes
/// it.
fn seconds(us: u64) -> String {
    format!("{}.{:06}", us / 1_000_000, us % 1_000_000)
}

/// The last run's timed instructions of the main module, as (line,
/// start, end).
fn marks_of_main(app: &AppAutomation) -> Vec<(u32, f64, f64)> {
    let cell = app.state.cell.as_ref().expect("a backup");
    let main = cell
        .modules
        .iter()
        .position(|m| m.file_name == "MainModule.mod")
        .expect("MainModule");
    cell.insights
        .as_ref()
        .expect("the run's insights")
        .marks
        .iter()
        .filter_map(|m| {
            let at = m.at?;
            (at.module == main).then(|| (u32::try_from(at.line).unwrap(), m.t_start, m.t_end))
        })
        .collect()
}

/// The mark of the instruction on the line that holds `needle`.
#[track_caller]
fn mark(marks: &[(u32, f64, f64)], needle: &str) -> (f64, f64) {
    let line = line_of(needle);
    marks
        .iter()
        .find(|(l, _, _)| *l == line)
        .map(|(_, a, b)| (*a, *b))
        .unwrap_or_else(|| panic!("no mark on the line of {needle:?}: {marks:?}"))
}

// ---- SC-M4-20 ------------------------------------------------------------------

/// The steps of the scenario up to the watch: load, three steps into.
fn load_and_step(app: &mut AppAutomation) {
    let loaded = run(app, "controller.load");
    assert!(
        loaded.message.starts_with("loaded the backup's task ("),
        "{}",
        loaded.message
    );
    for _ in 0..3 {
        run(app, "controller.start step=into");
    }
}

/// SC-M4-20: step, stop and the program pointer on the virtual controller.
#[test]
fn sc_m4_20_step_pause_and_pointers_on_the_virtual_controller() {
    let dir = scratch("sc-m4-20");

    // GIVEN the synthetic backup; WHEN controller.load and three steps
    // into; THEN after each step the robot stands and the program pointer
    // is on the line the scenario names.
    let mut app = backup_app(&dir, "a");
    run(&mut app, "controller.load");
    let not_started = run(&mut app, "controller.state");
    assert_eq!(row(&not_started, "state: "), "stopped: not started");
    assert_eq!(row(&not_started, "motion pointer: "), "none");
    let want = [
        ("    PathA;", "main"),
        ("MoveL pA1", "PathA"),
        ("MoveL pA2", "PathA"),
    ];
    let mut joints = Vec::new();
    for (needle, routine) in want {
        let stepped = run(&mut app, "controller.start step=into");
        assert!(
            stepped.message.starts_with("stepped"),
            "{}",
            stepped.message
        );
        let state = run(&mut app, "controller.state");
        assert_eq!(row(&state, "state: "), "stopped: the step is done");
        assert_eq!(
            pp(&state),
            ("MainModule".to_owned(), line_of(needle), routine.to_owned()),
            "after the step to {needle}"
        );
        // The robot stands: the same joints and the same virtual time at
        // two later states.
        let later = run(&mut app, "controller.state");
        assert_eq!(row(&state, "joints (deg): "), row(&later, "joints (deg): "));
        assert_eq!(row(&state, "virtual time: "), row(&later, "virtual time: "));
        joints.push(row(&state, "joints (deg): ").to_owned());
    }
    // The third step made PathA's first move: the robot is elsewhere, and
    // the motion pointer is on that move.
    assert_eq!(joints[0], joints[1]);
    assert_ne!(joints[1], joints[2]);
    let state = run(&mut app, "controller.state");
    assert_eq!(
        pointer(row(&state, "motion pointer: ")),
        (
            "MainModule".to_owned(),
            line_of("MoveL pA1"),
            "PathA".to_owned()
        )
    );
    let watched = run(&mut app, "controller.watch add=nCount");
    assert_eq!(watched.rows, ["nCount = 0 (num)"]);

    // The same steps on a second copy of the backup, run to the end at
    // 100 %: where PathB's moves are in time, and the log to compare with.
    let mut full = backup_app(&dir, "full");
    load_and_step(&mut full);
    run(&mut full, "controller.start");
    let ended = run(&mut full, "controller.wait");
    assert_eq!(row(&ended, "state: "), "stopped: the program ended");
    let full_marks = marks_of_main(&full);
    let (b2_start, b2_end) = mark(&full_marks, "MoveL pB2");
    assert!(b2_end > b2_start);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let inside_b = ((b2_start + b2_end) / 2.0 * 1e6) as u64;
    let full_log = execlog(&mut full);

    // WHEN controller.start; controller.wait until=<a time inside PathB's
    // chain>; THEN the program pointer is on PathB's last line (the move
    // to the stop point played the whole chain, so the interpreter is
    // past it) while the motion pointer is on one of PathB's moves, and
    // nCount reads 1.
    let started = run(&mut app, "controller.start");
    assert!(
        started.message.starts_with("started"),
        "{}",
        started.message
    );
    let at = run(
        &mut app,
        &format!("controller.wait until={}", seconds(inside_b)),
    );
    assert_eq!(row(&at, "state: "), "stopped");
    assert_eq!(
        row(&at, "virtual time: "),
        format!("{} s", seconds(inside_b))
    );
    assert_eq!(
        pp(&at),
        (
            "MainModule".to_owned(),
            line_of("PROC PathB()") + 5,
            "PathB".to_owned()
        )
    );
    assert_eq!(
        pointer(row(&at, "motion pointer: ")),
        (
            "MainModule".to_owned(),
            line_of("MoveL pB2"),
            "PathB".to_owned()
        )
    );
    assert_eq!(run(&mut app, "controller.watch").rows, ["nCount = 1 (num)"]);

    // WHEN controller.speed pct=50; controller.start; controller.wait;
    // THEN the run ends with nCount 2.
    let slower = run(&mut app, "controller.speed pct=50");
    assert!(
        slower.message.starts_with("speed override 50 %"),
        "{}",
        slower.message
    );
    run(&mut app, "controller.start");
    let ended = run(&mut app, "controller.wait");
    assert_eq!(row(&ended, "state: "), "stopped: the program ended");
    assert_eq!(row(&ended, "speed override: "), "50 %");
    assert_eq!(run(&mut app, "controller.watch").rows, ["nCount = 2 (num)"]);
    let log = execlog(&mut app);
    let hash = execlog_hash(&mut app);

    // The canonical log equals that of another headless run that sets
    // 50 % at the same microsecond, however its time was cut.
    let mut replay = backup_app(&dir, "replay");
    load_and_step(&mut replay);
    run(&mut replay, "controller.start");
    run(
        &mut replay,
        &format!("controller.wait until={}", seconds(inside_b / 2)),
    );
    run(&mut replay, "controller.start");
    run(
        &mut replay,
        &format!("controller.wait until={}", seconds(inside_b)),
    );
    run(&mut replay, "controller.speed pct=50");
    run(&mut replay, "controller.start");
    run(&mut replay, "controller.wait");
    assert_eq!(execlog(&mut replay), log);
    assert_eq!(execlog_hash(&mut replay), hash);

    // One Control record names the change, at that microsecond; the run
    // at 100 % has none, and is the same log up to there.
    let controls: Vec<usize> = (0..log.len())
        .filter(|i| log[*i].contains(" control - "))
        .collect();
    assert_eq!(controls.len(), 1, "{log:#?}");
    let change = &log[controls[0]];
    assert!(
        change.starts_with(&format!("{} ", seconds(inside_b)))
            && change.contains("speed override 50 %"),
        "{change}"
    );
    assert!(!full_log.iter().any(|l| l.contains(" control - ")));
    assert_eq!(log[..controls[0]], full_log[..controls[0]]);
    assert_ne!(hash, execlog_hash(&mut full));

    // The moves planned before the change keep their times (PathB's whole
    // chain was planned when its last move ran); the move planned after
    // it takes longer than at 100 %; the wait takes its 0.5 s in both.
    let marks = marks_of_main(&app);
    for needle in ["MoveL pB1", "MoveL pB2", "MoveL pB3", "MoveL pB4"] {
        assert_eq!(mark(&marks, needle), mark(&full_marks, needle), "{needle}");
    }
    let duration = |marks: &[(u32, f64, f64)], needle: &str| {
        let (a, b) = mark(marks, needle);
        b - a
    };
    for marks in [&marks, &full_marks] {
        let wait = duration(marks, "WaitTime 0.5");
        assert!((wait - 0.5).abs() < 1e-9, "the wait took {wait} s");
    }
    let home = |app: &AppAutomation| {
        let report = &app.last_sim.as_ref().expect("the last run").report;
        let last = report.marks.last().expect("marks");
        last.t_end - last.t_start
    };
    assert!(
        home(&app) > home(&full) * 1.2,
        "going home took {} s at 50 % and {} s at 100 %",
        home(&app),
        home(&full)
    );
    assert!(
        log.iter().any(|l| l.contains("WaitTime 0.5 s"))
            && full_log.iter().any(|l| l.contains("WaitTime 0.5 s"))
    );
}

// ---- Run insights of a hosted run -------------------------------------------------

/// The lines of the main module whose moves the last run's insights list
/// as slower than their speed data.
fn slow_lines(app: &AppAutomation) -> Vec<u32> {
    let insights = app
        .state
        .cell
        .as_ref()
        .and_then(|c| c.insights.as_ref())
        .expect("the run's insights");
    insights
        .slow
        .iter()
        .filter_map(|s| insights.marks.get(s.mark)?.at)
        .map(|at| u32::try_from(at.line).unwrap())
        .collect()
}

/// The speed override the last run's move on the line of `needle` was
/// planned with.
#[track_caller]
fn planned_with(app: &AppAutomation, needle: &str) -> Option<f64> {
    let line = usize::try_from(line_of(needle)).unwrap();
    let cell = app.state.cell.as_ref().expect("a backup");
    let main = cell
        .modules
        .iter()
        .position(|m| m.file_name == "MainModule.mod")
        .expect("MainModule");
    let insights = cell.insights.as_ref().expect("the run's insights");
    let report = &app.last_sim.as_ref().expect("the last run").report;
    assert_eq!(insights.marks.len(), report.marks.len());
    let i = insights
        .marks
        .iter()
        .position(|m| m.at.is_some_and(|at| at.module == main && at.line == line))
        .unwrap_or_else(|| panic!("no mark on the line of {needle:?}"));
    report.marks[i].speed_override
}

/// A run of the scenario's backup whose speed override is `first` up to
/// the middle of the move on the line of `inside`, and `then` from there.
fn run_with_a_change(dir: &Path, name: &str, first: u8, inside: &str, then: u8) -> AppAutomation {
    // Where that move is in time, from a run at `first` all the way.
    let mut whole = backup_app(dir, &format!("{name}-whole"));
    run(&mut whole, &format!("controller.speed pct={first}"));
    run(&mut whole, "controller.load");
    run(&mut whole, "controller.start");
    run(&mut whole, "controller.wait");
    // Nothing of the program is slower than its speed data at one
    // override for the whole run.
    assert_eq!(
        slow_lines(&whole),
        Vec::<u32>::new(),
        "{first} % all the way"
    );
    let (start, end) = mark(&marks_of_main(&whole), inside);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let at = ((start + end) / 2.0 * 1e6) as u64;

    let mut app = backup_app(dir, name);
    run(&mut app, &format!("controller.speed pct={first}"));
    run(&mut app, "controller.load");
    run(&mut app, "controller.start");
    run(&mut app, &format!("controller.wait until={}", seconds(at)));
    run(&mut app, &format!("controller.speed pct={then}"));
    run(&mut app, "controller.start");
    let ended = run(&mut app, "controller.wait");
    assert_eq!(row(&ended, "state: "), "stopped: the program ended");
    app
}

/// "Slower than their speed data" judges each move by the speed override
/// it was planned with. A chain of fly-by points is planned as a whole, so
/// a change of the override while the robot is on it does not reach its
/// later moves, although they begin after the change.
#[test]
fn a_move_is_judged_by_the_override_it_was_planned_with() {
    let dir = scratch("planned-override");
    let duration = |app: &AppAutomation, needle: &str| {
        let (a, b) = mark(&marks_of_main(app), needle);
        b - a
    };

    // From 25 % to 100 % while the robot is on PathB's second move: the
    // rest of that chain was planned at 25 % and runs at 25 %, which is
    // not slow for a move planned at 25 %.
    let up = run_with_a_change(&dir, "up", 25, "MoveL pB2", 100);
    for needle in [
        "MoveL pA1",
        "MoveL pA4",
        "MoveL pB1",
        "MoveL pB3",
        "MoveL pB4",
    ] {
        assert_eq!(planned_with(&up, needle), Some(0.25), "{needle}");
    }
    // (They did run at a quarter of their speed: four times a move of the
    // same length at 100 %, which the run below has.)
    assert_eq!(slow_lines(&up), Vec::<u32>::new());
    // The run's settings name the override it started with, in the cell's
    // insights as for playback.
    let cell = up.state.cell.as_ref().unwrap();
    assert_eq!(
        cell.insights.as_ref().unwrap().settings.speed_override,
        0.25
    );
    assert_eq!(
        up.last_sim
            .as_ref()
            .and_then(|s| s.run())
            .map(|r| r.speed_override),
        Some(0.25)
    );
    // Going home was planned after the change: at 100 %.
    let report = &up.last_sim.as_ref().unwrap().report;
    assert_eq!(
        report.marks.last().and_then(|m| m.speed_override),
        Some(1.0)
    );

    // From 100 % to 25 % while the robot is on PathA's second move: PathA
    // keeps its 100 %, and PathB, planned after the change, is judged at
    // the 25 % it ran at.
    let down = run_with_a_change(&dir, "down", 100, "MoveL pA2", 25);
    for needle in ["MoveL pA1", "MoveL pA3", "MoveL pA4"] {
        assert_eq!(planned_with(&down, needle), Some(1.0), "{needle}");
    }
    for needle in ["MoveL pB1", "MoveL pB2", "MoveL pB4"] {
        assert_eq!(planned_with(&down, needle), Some(0.25), "{needle}");
    }
    assert_eq!(slow_lines(&down), Vec::<u32>::new());
    // The two runs' moves of the same length, the one at a quarter of the
    // other's speed: far enough apart that a move judged by the wrong
    // override is listed (more than twice its time, and half a second).
    let (quarter, full) = (duration(&up, "MoveL pB3"), duration(&down, "MoveL pA3"));
    assert!(
        quarter > 3.0 * full && quarter - full > 1.0,
        "{quarter} s at 25 % against {full} s at 100 %"
    );
    let (quarter, full) = (duration(&down, "MoveL pB3"), duration(&down, "MoveL pA3"));
    assert!(
        quarter > 3.0 * full && quarter - full > 1.0,
        "{quarter} s at 25 % against {full} s at 100 %"
    );
}

/// `controller.wait` (until the program stops) has no end for a program
/// that runs in cycles: it is refused, and a time or a stop at the end of
/// the cycle gives it one.
#[test]
fn controller_wait_needs_an_end_for_a_program_in_cycles() {
    let mut app = demo();
    run(&mut app, "controller.load");
    run(&mut app, "controller.start cycle=forever");
    // (A short wall time limit: a wait that took the program on would give
    // up after it with another sentence, not run for an hour.)
    let said = fails(&mut app, "controller.wait timeout=5");
    assert_eq!(
        said,
        "the program runs in cycles and has no end to wait for: give controller.wait a time \
         (until=<seconds>), or ask for a stop at the end of the cycle first (controller.stop \
         mode=cycle)"
    );
    assert_eq!(
        fails(&mut app, "controller.wait until=stopped timeout=5"),
        said
    );
    // Nothing ran meanwhile.
    let state = run(&mut app, "controller.state");
    assert_eq!(row(&state, "state: "), "running");
    assert_eq!(row(&state, "virtual time: "), "0.000000 s");
    assert_eq!(row(&state, "cycle: "), "forever");
    // To a time: the program is stopped there, in a later cycle.
    let once = {
        let mut one = demo();
        run(&mut one, "controller.load");
        run(&mut one, "controller.start");
        let ended = run(&mut one, "controller.wait");
        assert_eq!(row(&ended, "state: "), "stopped: the program ended");
        one.last_sim.as_ref().unwrap().report.cycle_time_s
    };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let later = (once * 2.5 * 1e6) as u64;
    let at = run(
        &mut app,
        &format!("controller.wait until={}", seconds(later)),
    );
    assert_eq!(row(&at, "state: "), "stopped");
    assert_eq!(row(&at, "virtual time: "), format!("{} s", seconds(later)));
    // (Which cycle that is depends on how long the later cycles take: the
    // robot begins them where the program left it.)
    let cycles_started = |app: &mut AppAutomation| {
        execlog(app)
            .iter()
            .filter(|l| l.contains(" control - ") && l.contains("cycle "))
            .count()
    };
    let before = cycles_started(&mut app);
    assert!(before >= 2, "{:#?}", execlog(&mut app));
    // With a stop at the end of the cycle asked for, the wait has its end:
    // the cycle in progress, and no other after it.
    run(&mut app, "controller.start cycle=forever");
    run(&mut app, "controller.stop mode=cycle");
    let ended = run(&mut app, "controller.wait");
    assert_eq!(row(&ended, "state: "), "stopped at the end of the cycle");
    assert_eq!(cycles_started(&mut app), before);
    // A program that runs once has its end, as before.
    run(&mut app, "controller.start");
    let ended = run(&mut app, "controller.wait");
    assert_eq!(row(&ended, "state: "), "stopped: the program ended");
    assert_eq!(cycles_started(&mut app), before);
}

/// A window's host follows the clock also while commands keep coming: the
/// wall time up to a command is the running program's.
#[test]
fn commands_sent_while_a_program_runs_cost_it_no_time() {
    let dir = scratch("host-clock");
    let app = backup_app(&dir, "a");
    let program = vcbuild::open_program(&app.state, "main").unwrap();
    let mut controller = VirtualController::new(program.robot, program.base, program.start_joints);
    controller.load_built(program.built).unwrap();
    let handle = ControllerHandle::threaded(controller).unwrap();
    // The wall clock and the virtual time, both read on the host's thread:
    // where the program is started, and after the last command.
    let (tx, rx) = mpsc::channel::<(Instant, u64)>();
    let at_start = tx.clone();
    handle
        .call_virtual(move |vc| {
            vc.start(StartMode::Continue, RunMode::Once)?;
            let _ = at_start.send((Instant::now(), vc.now_us()));
            Ok(String::new())
        })
        .unwrap();
    // A client that asks for the state without a pause (a window that
    // syncs its watch list, an AI client that polls).
    let asking = Instant::now();
    let mut asked = 0_u32;
    while asking.elapsed() < Duration::from_millis(300) {
        let exec = handle
            .call(|c| Ok(format!("{:?}", c.state().exec)))
            .unwrap();
        assert_eq!(exec, "Running", "the program is over after {asked} calls");
        asked += 1;
    }
    handle
        .call_virtual(move |vc| {
            let _ = tx.send((Instant::now(), vc.now_us()));
            Ok(String::new())
        })
        .unwrap();
    let (wall_0, virtual_0) = rx.recv().unwrap();
    let (wall_1, virtual_1) = rx.recv().unwrap();
    assert!(asked > 20, "{asked} calls");
    let wall_us = wall_1.duration_since(wall_0).as_secs_f64() * 1e6;
    #[allow(clippy::cast_precision_loss)]
    let virtual_us = (virtual_1 - virtual_0) as f64;
    // At real-time pace the program got the wall time that passed: never
    // more, and all but what lies between the readings and the pumps next
    // to them (a host that gave a running program no time across a
    // command gets next to none here).
    assert!(
        virtual_us <= wall_us + 1.0 && virtual_us > 0.8 * wall_us,
        "{virtual_us} µs of virtual time in {wall_us} µs of wall time, {asked} calls"
    );
}

// ---- SC-M4-21 ------------------------------------------------------------------

/// A run of the open source through a host that is pumped with scripted
/// wall times.
struct HostRun {
    /// The canonical execution log.
    log: String,
    report: RunReport,
    /// How many times the host was pumped, and what one pump cost (wall
    /// microseconds).
    pumps: usize,
    median_us: f64,
    max_us: f64,
    /// The median of the last tenth of the pumps over the median of the
    /// first tenth: a pump late in the run against one early in it.
    late_over_early: f64,
}

/// Run the open source of `app` through a [`HostCore`] at real-time pace,
/// pumped with frames of 7, 16.667 and 33.333 ms and one stall of 250 ms.
/// At every pump the joints the host publishes are those of the finished
/// run at the same virtual time.
fn host_run(app: &AppAutomation) -> HostRun {
    let program = vcbuild::open_program(&app.state, "main").unwrap();
    let mut controller = VirtualController::new(program.robot, program.base, program.start_joints);
    controller.load_built(program.built).unwrap();
    let mut core = HostCore::new(controller);
    core.apply(HostCmd::SetPace(Pace::RealTime(1.0)));
    let (tx, rx) = mpsc::channel();
    core.apply(HostCmd::Call(
        Box::new(|c| {
            c.start(StartMode::Continue, RunMode::Once)
                .map(|()| String::new())
        }),
        tx,
    ));
    rx.try_recv().unwrap().unwrap();
    let frames_ms = [7.0, 16.667, 33.333];
    let mut published = Vec::new();
    let mut costs = Vec::new();
    while core.view().state.exec == ExecState::Running {
        let i = published.len();
        let ms = if i == 40 { 250.0 } else { frames_ms[i % 3] };
        let before = Instant::now();
        core.pump(Duration::from_secs_f64(ms / 1000.0));
        costs.push(before.elapsed().as_secs_f64() * 1e6);
        // Of the rule that a pump does no work that grows with the run,
        // what holds without a clock, field by field of the view: no report
        // of the run while it goes on (it is copied once, at the end), the
        // events within their fixed number, nothing watched (none was
        // asked for), the log's length and not the log. The pattern names
        // every field, so a field added to the view does not compile here
        // until it is weighed too.
        let HostView {
            state,
            joints_rad,
            watch,
            events,
            finished,
            log_len: _,
            started_with_pct: _,
            pace: _,
            starts: _,
            signals,
        } = core.view();
        if state.exec == ExecState::Running {
            assert!(finished.is_none(), "a report at pump {i}");
        }
        assert!(events.len() <= MAX_KEPT_EVENTS, "{} events", events.len());
        // One value per signal of the program, however long the run.
        assert!(signals.len() <= 64, "{} signal values", signals.len());
        assert!(watch.is_empty(), "{} watched values", watch.len());
        published.push((state.virtual_time_s.unwrap(), *joints_rad));
        assert!(i < 1_000_000, "the run does not end");
    }
    let report = core
        .view_mut()
        .finished
        .take()
        .expect("the report of the run that ended");
    assert!(report.error.is_none(), "{:?}", report.error);
    // The view holds no copy of the run: only the length of its log.
    assert_eq!(core.view().log_len, report.exec_log.len());
    for (t, joints) in &published {
        assert_eq!(
            program::joints_at(&report.trajectory, *t),
            Some(*joints),
            "the joints published at {t} s"
        );
    }
    let (tx, rx) = mpsc::channel();
    core.apply(HostCmd::Virtual(
        Box::new(|vc| {
            vc.exec_log_text()
                .ok_or_else(|| ControllerError::new(ErrorKind::NotLoaded, "nothing loaded"))
        }),
        tx,
    ));
    let log = rx.try_recv().unwrap().unwrap();
    // The median: what a pump costs when it only moves time. The few that
    // plan a path cost what the planning costs, whatever ran before.
    let median = |c: &[f64]| {
        let mut sorted = c.to_vec();
        sorted.sort_by(f64::total_cmp);
        sorted[sorted.len() / 2]
    };
    let tenth = (costs.len() / 10).max(1);
    HostRun {
        log,
        report,
        pumps: costs.len(),
        median_us: median(&costs),
        max_us: costs.iter().copied().fold(0.0, f64::max),
        late_over_early: median(&costs[costs.len() - tenth..]) / median(&costs[..tenth]).max(1e-3),
    }
}

/// A headless run of the open source: its log and the log's hash.
fn headless_run(app: &mut AppAutomation) -> (String, String) {
    run(app, "controller.load");
    run(app, "controller.start");
    let ended = run(app, "controller.wait");
    assert_eq!(row(&ended, "state: "), "stopped: the program ended");
    let mut log = execlog(app).join("\n");
    log.push('\n');
    (log, execlog_hash(app))
}

/// SC-M4-21: the log of a run through the host equals the headless log.
#[test]
#[allow(clippy::print_stdout)] // what one pump cost, for the progress notes
fn sc_m4_21_host_run_log_equals_headless_log() {
    let dir = scratch("sc-m4-21");
    for what in ["the synthetic backup", "the demo station"] {
        let make = |name: &str| {
            if what == "the demo station" {
                demo()
            } else {
                backup_app(&dir, name)
            }
        };
        // GIVEN the source; WHEN it runs through the host's pump with
        // irregular frames and headless.
        let mut app = make("one");
        let host = host_run(&app);
        let (log, hash) = headless_run(&mut app);
        // THEN the canonical logs are the same bytes and their hashes
        // equal (two runs of this test, on this machine).
        assert_eq!(host.log, log, "{what}");
        assert_eq!(
            backup::sha256::hex_digest(host.log.as_bytes()),
            hash,
            "{what}"
        );
        // A run with moves, cut into many pumps.
        assert!(host.log.contains(" move "), "{what}:\n{}", host.log);
        assert!(host.pumps > 50, "{what}: {} pumps", host.pumps);
        // The headless run is kept as the last run, the same run.
        let last = &app.last_sim.as_ref().expect("the last run").report;
        assert_eq!(last.log, host.report.log, "{what}");
        assert_eq!(last.final_joints, host.report.final_joints, "{what}");
        assert_eq!(
            app.last_exec_log_text().as_deref(),
            Some(log.as_str()),
            "{what}"
        );
        // A second headless run from the same start: the same hash.
        let mut again = make("two");
        assert_eq!(headless_run(&mut again).1, hash, "{what}");
        // What one pump costs (wall time on this machine, for the notes;
        // not a pass mark: the rule is that it does not grow with the run).
        println!(
            "pump cost, {what}: {} pumps of a run of {:.1} s with {} log records, median {:.1} \
             us, max {:.1} us, late over early {:.2}",
            host.pumps,
            host.report.cycle_time_s,
            host.report.exec_log.len(),
            host.median_us,
            host.max_us,
            host.late_over_early
        );
    }
}

// ---- The commands' rules ---------------------------------------------------------

#[test]
fn controller_commands_refuse_without_a_program() {
    let needs_one = "no program is loaded in the controller — run controller.load first";
    let mut app = demo();
    let export = scratch("no-program").join("log.txt");
    for call in [
        "controller.start".to_owned(),
        "controller.start step=into".to_owned(),
        "controller.stop".to_owned(),
        "controller.pp".to_owned(),
        "controller.pp to=main line=3".to_owned(),
        "controller.restart".to_owned(),
        "controller.watch".to_owned(),
        "controller.watch add=nCount".to_owned(),
        "controller.execlog".to_owned(),
        "controller.execlog hash=true".to_owned(),
        format!("controller.execlog.export path=\"{}\"", export.display()),
        "controller.wait".to_owned(),
    ] {
        assert_eq!(fails(&mut app, &call), needs_one, "{call}");
    }
    assert!(!export.exists());
    // What needs no program works, and says so.
    let state = run(&mut app, "controller.state");
    assert_eq!(row(&state, "state: "), "no program loaded");
    run(&mut app, "controller.speed pct=40");
    run(&mut app, "controller.opmode mode=manual");
    let state = run(&mut app, "controller.state");
    assert_eq!(row(&state, "speed override: "), "25 %");
    assert_eq!(row(&state, "mode: "), "manual");
    run(&mut app, "controller.opmode mode=auto");
    assert_eq!(
        row(&run(&mut app, "controller.state"), "speed override: "),
        "40 %"
    );
    run(&mut app, "controller.motors on=false");
    assert_eq!(row(&run(&mut app, "controller.state"), "motors: "), "off");
    // Values that are none are refused by name.
    for (call, why) in [
        ("controller.speed pct=0", "is not a speed override"),
        ("controller.speed pct=101", "is not a speed override"),
        (
            "controller.start step=back",
            "is not one of into, over, out, motion",
        ),
        (
            "controller.stop mode=now",
            "is not one of stop, instr, cycle, qstop",
        ),
        (
            "controller.opmode mode=fast",
            "is not one of auto, manual, manual-full",
        ),
        ("controller.pace rate=never", "is not a pace"),
        ("controller.pace rate=0", "is not a pace"),
        (
            "controller.pace rate=1000.5",
            "is faster than a pace that follows the clock can be (at most 1000 robot seconds",
        ),
        (
            "controller.pace rate=100000000000000000",
            "give max to run the program as fast as it can be computed",
        ),
        ("controller.wait until=soon", "is not a virtual time"),
        ("controller.wait until=1.2345678", "is not a virtual time"),
    ] {
        let said = fails(&mut app, call);
        assert!(said.contains(why), "{call}: {said}");
    }
    // The pace is the window's.
    assert!(fails(&mut app, "controller.pace rate=max").starts_with("the pace is for the window"),);
    // A station without a robot has nothing to load.
    let mut empty = AppAutomation::default();
    let said = fails(&mut empty, "controller.load");
    assert!(said.starts_with("the station has no robot"), "{said}");
    // With the motors off a loaded program does not start.
    run(&mut app, "controller.load");
    let said = fails(&mut app, "controller.start");
    assert!(said.starts_with("the motors are off"), "{said}");
    run(&mut app, "controller.motors on=true");
    run(&mut app, "controller.start");
    // An entry that is no routine is refused at the load.
    let said = fails(&mut demo(), "controller.load entry=Nowhere");
    assert!(said.contains("no path named 'Nowhere'"), "{said}");
}

#[test]
fn controller_wait_is_refused_with_a_window() {
    use openstation_app::ui::Startup;
    use openstation_app::ui::testkit::Headless;
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    let said = h.run("controller.wait").unwrap_err().message;
    assert_eq!(
        said,
        "controller.wait is for scripts; the window shows the run live (controller.state says \
         where it is)"
    );
    // Also with a program loaded and started.
    h.run("controller.load").unwrap();
    h.run("controller.pace rate=0.001").unwrap();
    h.run("controller.start").unwrap();
    assert!(h.run("controller.wait until=1").is_err());
    h.run("controller.stop").unwrap();
}

/// `controller.pace` answers when the window's controller has the new
/// pace, as the other `controller.*` commands answer when their change is
/// made: the pace read right after the command is the one it set (CI run
/// 51679027901 once read the pace before it on Windows).
#[test]
fn controller_pace_answers_when_the_window_controller_has_it() {
    use openstation_app::ui::Startup;
    use openstation_app::ui::testkit::Headless;
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    h.run("controller.load").unwrap();
    let paces = [
        ("0.1", Pace::RealTime(0.1)),
        ("max", Pace::Max),
        ("2", Pace::RealTime(2.0)),
        ("realtime", Pace::RealTime(1.0)),
    ];
    for (rate, want) in paces.into_iter().cycle().take(40) {
        h.run(&format!("controller.pace rate={rate}")).unwrap();
        let handle = h.app.automation.controller.handle().unwrap().clone();
        assert_eq!(handle.pace(), Some(want), "rate={rate}");
    }
}

/// Every `controller.*` command, with arguments that pass the engine's
/// own checks.
fn every_controller_call(export: &Path) -> Vec<String> {
    let calls: Vec<String> = [
        "controller.load",
        "controller.restart",
        "controller.start",
        "controller.stop",
        "controller.pp",
        "controller.speed pct=50",
        "controller.motors on=true",
        "controller.opmode mode=auto",
        "controller.pace rate=max",
        "controller.state",
        "controller.watch",
        "controller.execlog",
        "controller.wait",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain([format!(
        "controller.execlog.export path=\"{}\"",
        export.display()
    )])
    .collect();
    // The list is the engine's.
    let mut listed: Vec<&str> = calls.iter().map(|c| c.split(' ').next().unwrap()).collect();
    let mut specs: Vec<&str> = api::specs()
        .iter()
        .map(|s| s.name)
        .filter(|n| n.starts_with("controller."))
        .collect();
    listed.sort_unstable();
    specs.sort_unstable();
    assert_eq!(listed, specs);
    calls
}

#[test]
fn controller_commands_refused_on_a_trial_copy() {
    let on_a_copy = "controller commands do not run on a trial copy: the controller is one thing \
                     beside the station, not a part of it that can be tried out";
    let export = scratch("copy").join("log.txt");
    let mut app = demo();
    // Also when the station's own controller has a program loaded.
    run(&mut app, "controller.load");
    let mut copy = app.trial_copy();
    for call in every_controller_call(&export) {
        assert_eq!(fails(&mut copy, &call), on_a_copy, "{call}");
    }
    assert!(!export.exists());
    // A change tried on a copy for an AI client ends the same way.
    let tried = agent::try_on_copy(&app, &Call::parse("controller.state").unwrap());
    assert_eq!(tried.err().map(|e| e.message).as_deref(), Some(on_a_copy));
    // The station's own controller is untouched.
    assert_eq!(
        row(&run(&mut app, "controller.state"), "state: "),
        "stopped: not started"
    );
}

#[test]
fn controller_specs_have_their_kind() {
    let kinds = [
        ("controller.load", CmdKind::Controller),
        ("controller.restart", CmdKind::Controller),
        ("controller.start", CmdKind::Controller),
        ("controller.stop", CmdKind::Controller),
        ("controller.pp", CmdKind::Controller),
        ("controller.speed", CmdKind::Controller),
        ("controller.motors", CmdKind::Controller),
        ("controller.opmode", CmdKind::Controller),
        ("controller.pace", CmdKind::Controller),
        ("controller.state", CmdKind::Read),
        ("controller.watch", CmdKind::Read),
        ("controller.execlog", CmdKind::Read),
        ("controller.execlog.export", CmdKind::File),
        // Without a window the program runs inside it.
        ("controller.wait", CmdKind::Controller),
    ];
    let named: Vec<&str> = api::specs()
        .iter()
        .map(|s| s.name)
        .filter(|n| n.starts_with("controller."))
        .collect();
    assert_eq!(named.len(), kinds.len(), "{named:?}");
    for (name, kind) in kinds {
        let spec = api::find(name).unwrap_or_else(|| panic!("no command {name}"));
        assert_eq!(spec.kind, kind, "{name}");
        // None is an undo step, and none is tried on a copy first.
        assert!(!spec.edits, "{name}");
        assert!(!agent::tried_on_copy(spec), "{name}");
        // Only what reads is reading; only the export asks as a file does.
        assert_eq!(agent::is_reading(spec), kind == CmdKind::Read, "{name}");
        assert_eq!(agent::always_asks(spec), kind == CmdKind::File, "{name}");
    }
    // simulate runs the program too, and takes its own speed.
    let simulate = api::find("simulate").unwrap();
    assert_eq!(simulate.kind, CmdKind::Controller);
    assert!(simulate.params.iter().any(|p| p.key == "speed"));
}

#[test]
fn host_options_equal_simulate_options() {
    let mut app = demo();
    // A station with a cell of its own, so that the options are not the
    // defaults.
    run(&mut app, "io.signal.add names=doGrip type=do");
    run(&mut app, "io.signal.add names=diPart type=di");
    run(&mut app, "io.at t=0.25 signal=diPart value=1");
    let controls = program::RunControls::default();
    let hosted = vcbuild::station_program(&app.state, "main", &controls).unwrap();
    let simulated = program::station_run_options(&app.state, "main", 100, &controls);
    let host = &hosted.built.options;
    assert_eq!(host.entry, simulated.entry);
    assert_eq!(host.max_instructions, simulated.max_instructions);
    assert_eq!(
        host.max_virtual_s.to_bits(),
        simulated.max_virtual_s.to_bits()
    );
    assert_eq!(host.sample_dt.to_bits(), simulated.sample_dt.to_bits());
    assert_eq!(
        host.speed_override.to_bits(),
        simulated.speed_override.to_bits()
    );
    assert_eq!(host.base_pose, simulated.base_pose);
    assert_eq!(host.start_joints, simulated.start_joints);
    assert_eq!(host.io, simulated.io);
    assert_eq!(host.max_retries, simulated.max_retries);
    assert_eq!(host.max_exec_records, simulated.max_exec_records);
    assert!(host.stop.is_none() && simulated.stop.is_none());
    assert!(host.progress_ms.is_none() && simulated.progress_ms.is_none());
    // They are the station's: its signals, its rule, its robot's joints.
    assert_eq!(host.io.signals.len(), 2);
    assert_eq!(host.io.rules.len(), 1);
    assert_eq!(host.start_joints, app.state.robot.as_ref().unwrap().joints);
    assert_eq!(hosted.start_joints, host.start_joints);
    // And so a run through the controller is the run simulate makes.
    let mut plain = AppAutomation::new(app.state.scratch());
    run(&mut plain, "simulate");
    let (log, _) = headless_run(&mut app);
    let hosted_run = &app.last_sim.as_ref().unwrap().report;
    let simulated_run = &plain.last_sim.as_ref().unwrap().report;
    assert_eq!(hosted_run.log, simulated_run.log);
    assert_eq!(
        hosted_run.cycle_time_s.to_bits(),
        simulated_run.cycle_time_s.to_bits()
    );
    assert_eq!(hosted_run.io_trace, simulated_run.io_trace);
    assert_eq!(plain.last_exec_log_text().as_deref(), Some(log.as_str()));
}

/// How many moves a report log lists.
fn moves(log: &[String]) -> usize {
    log.iter().filter(|l| l.starts_with("Move")).count()
}

#[test]
fn simulate_honours_speed_for_station_runs() {
    let mut full = demo();
    let said = run(&mut full, "simulate");
    assert!(said.message.starts_with("ran main: "), "{}", said.message);
    let at_100 = full.last_sim.as_ref().unwrap().report.clone();
    assert!(at_100.error.is_none());

    let mut half = demo();
    let said = run(&mut half, "simulate speed=50");
    assert!(
        said.message.starts_with("ran main at 50 % speed: "),
        "{}",
        said.message
    );
    let at_50 = half.last_sim.as_ref().unwrap();
    assert!(at_50.report.error.is_none());
    // Slower, and the same moves.
    assert!(
        at_50.report.cycle_time_s > at_100.cycle_time_s * 1.2,
        "{} s at 50 % against {} s",
        at_50.report.cycle_time_s,
        at_100.cycle_time_s
    );
    assert!(moves(&at_100.log) > 0);
    assert_eq!(moves(&at_50.report.log), moves(&at_100.log));
    assert_eq!(at_50.run().map(|r| r.speed_override), Some(0.5));
    // The override is this run's alone: it is not written into the log.
    assert!(at_50.report.overrides.is_empty());

    // speed=100 is the plain run; the automation API's simulate too.
    let mut same = demo();
    run(&mut same, "simulate speed=100");
    let report = &same.last_sim.as_ref().unwrap().report;
    assert_eq!(report.log, at_100.log);
    let mut through_api = demo();
    let out = through_api
        .simulate(&SimulationRequest {
            entry: "main".to_owned(),
            timeout_s: 600.0,
        })
        .unwrap();
    assert_eq!(out.log, at_100.log);
    assert_eq!(out.cycle_time_s.to_bits(), at_100.cycle_time_s.to_bits());

    for refused in [
        "simulate speed=0",
        "simulate speed=101",
        "simulate speed=fast",
    ] {
        let said = fails(&mut demo(), refused);
        assert!(
            said.contains("is not a speed override"),
            "{refused}: {said}"
        );
    }
    // A backup's run takes it too.
    let dir = scratch("speed");
    let mut backup = backup_app(&dir, "full");
    run(&mut backup, "simulate entry=main");
    let cycle = backup.last_sim.as_ref().unwrap().report.cycle_time_s;
    let mut slow = backup_app(&dir, "half");
    run(&mut slow, "simulate entry=main speed=50");
    assert!(slow.last_sim.as_ref().unwrap().report.cycle_time_s > cycle * 1.2);
}

/// The calls of the test below in a window, and what each answered: the
/// first row of the state after it.
fn window_calls(h: &mut openstation_app::ui::testkit::Headless) -> Vec<String> {
    let mut answers = Vec::new();
    let state = |h: &mut openstation_app::ui::testkit::Headless| {
        let state = h.run("controller.state").unwrap();
        row(&state, "state: ").to_owned()
    };
    h.run("controller.load").unwrap();
    answers.push(state(h));
    // Nearly standing still against the clock, so that the stop lands
    // while the program runs.
    h.run("controller.pace rate=0.001").unwrap();
    let started = h.run("controller.start").unwrap();
    assert!(
        started.message.starts_with("started"),
        "{}",
        started.message
    );
    answers.push(state(h));
    h.run("controller.stop").unwrap();
    answers.push(state(h));
    assert!(h.run("controller.wait").is_err());
    // As fast as it can be computed, to the end.
    h.run("controller.pace rate=max").unwrap();
    h.run("controller.start").unwrap();
    let waiting = Instant::now();
    loop {
        let now = state(h);
        if now != "running" {
            answers.push(now);
            break;
        }
        assert!(
            waiting.elapsed() < Duration::from_secs(120),
            "the program does not end in the window"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    answers
}

/// One window for every source: the Controller tab of a station's window
/// and of a backup's window are to use the same calls, so the same calls
/// must do the same on both. A window's run is also the headless run: a
/// stop and a start, and the pace, write nothing.
#[test]
fn the_backup_window_and_the_station_window_use_the_same_controller_calls() {
    use openstation_app::ui::Startup;
    use openstation_app::ui::testkit::Headless;
    let dir = scratch("windows");
    let cell = backup_folder(&dir, "cell");
    let mut answers = Vec::new();
    for with_backup in [false, true] {
        let what = if with_backup { "backup" } else { "station" };
        let mut h = Headless::new(Startup::default());
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", cell.display())).unwrap();
            h.frames(2);
            assert!(h.app.automation.state.cell.is_some());
        }
        // The same source without a window, from the same robot posture.
        let mut headless = AppAutomation::new(h.app.automation.state.scratch());
        let (log, hash) = headless_run(&mut headless);

        let said = window_calls(&mut h);
        assert_eq!(
            said,
            [
                "stopped: not started",
                "running",
                "stopped",
                "stopped: the program ended"
            ],
            "{what}"
        );
        let in_window = h.run("controller.execlog").unwrap().rows;
        assert_eq!(in_window.join("\n") + "\n", log, "{what}");
        assert_eq!(
            h.run("controller.execlog hash=true").unwrap().rows,
            [hash],
            "{what}"
        );
        let first = h.run("controller.execlog from=1 count=1").unwrap();
        assert_eq!(first.rows.len(), 1, "{what}");
        assert!(
            first.rows[0].starts_with("0.000000 1 start main "),
            "{what}: {}",
            first.rows[0]
        );
        // The run that ended is the window's last run: the frame keeps it
        // (and lists it in the Simulations manager).
        h.frames(1);
        let last = h.app.automation.last_sim.as_ref().expect("the last run");
        assert_eq!(
            last.report.log,
            headless.last_sim.as_ref().unwrap().report.log,
            "{what}"
        );
        answers.push(said);
    }
    assert_eq!(answers[0], answers[1]);
}

#[test]
fn report_log_and_probe_are_unchanged() {
    // The demo program through simulate, as before this package.
    let mut plain = demo();
    let report = plain
        .simulate(&SimulationRequest {
            entry: "main".to_owned(),
            timeout_s: 600.0,
        })
        .unwrap();
    assert!(moves(&report.log) > 0);
    assert_eq!(
        report.log.first().map(String::as_str),
        Some("program started: main")
    );

    // The same program through the controller commands.
    let mut hosted = demo();
    let (canonical, _) = headless_run(&mut hosted);
    // The execution-log probe serves the report log of that run: the
    // same lines simulate reports, none of the canonical log's.
    let ProbeValue::Log(log) = hosted.probe(&Probe::ExecutionLog).unwrap() else {
        panic!("ExecutionLog answered with the wrong variant");
    };
    assert_eq!(log, report.log);
    assert_eq!(
        hosted
            .last_sim
            .as_ref()
            .unwrap()
            .report
            .cycle_time_s
            .to_bits(),
        report.cycle_time_s.to_bits()
    );
    assert_ne!(canonical.lines().count(), log.len());
    assert!(canonical.lines().all(|l| !l.is_empty()));
    // A second simulate gives the same log again, and the probe that log.
    let mut again = demo();
    let second = again
        .simulate(&SimulationRequest {
            entry: "main".to_owned(),
            timeout_s: 600.0,
        })
        .unwrap();
    assert_eq!(second.log, report.log);
    assert_eq!(second.cycle_time_s.to_bits(), report.cycle_time_s.to_bits());
    let ProbeValue::Log(log) = again.probe(&Probe::ExecutionLog).unwrap() else {
        panic!("ExecutionLog answered with the wrong variant");
    };
    assert_eq!(log, second.log);
    // The robot stands where the run ended, and playback shows its end.
    let end = hosted.last_sim.as_ref().unwrap().report.final_joints;
    assert_eq!(hosted.state.robot.as_ref().unwrap().joints, end);
    assert_eq!(hosted.playback.t.to_bits(), report.cycle_time_s.to_bits());
}

#[test]
fn the_program_pointer_goes_to_a_line_of_the_loaded_text() {
    let dir = scratch("pp");
    let mut app = backup_app(&dir, "a");
    run(&mut app, "controller.load");
    // To a routine, to main, to a line of a routine.
    let said = run(&mut app, "controller.pp to=PathB");
    assert!(
        said.message.starts_with("the program pointer is on PathB"),
        "{}",
        said.message
    );
    assert_eq!(
        pp(&run(&mut app, "controller.state")),
        (
            "MainModule".to_owned(),
            line_of("MoveL pB1"),
            "PathB".to_owned()
        )
    );
    run(&mut app, "controller.pp");
    assert_eq!(pp(&run(&mut app, "controller.state")).2, "main");
    let line = line_of("MoveL pA3");
    run(&mut app, &format!("controller.pp to=PathA line={line}"));
    assert_eq!(
        pp(&run(&mut app, "controller.state")),
        ("MainModule".to_owned(), line, "PathA".to_owned())
    );
    // A line outside the routine named, and a routine that is none.
    let said = fails(&mut app, &format!("controller.pp to=PathB line={line}"));
    assert!(said.contains("is not in the routine PathB"), "{said}");
    let said = fails(&mut app, "controller.pp to=PathZ");
    assert!(said.contains("PathZ"), "{said}");
    assert!(fails(&mut app, "controller.pp column=3").contains("goes with line="));
    // From there the program runs to PathA's end and stops (PathA is the
    // entry now): two moves were made.
    run(&mut app, "controller.start");
    let ended = run(&mut app, "controller.wait");
    assert_eq!(row(&ended, "state: "), "stopped: the program ended");
    assert_eq!(moves(&app.last_sim.as_ref().unwrap().report.log), 2);

    // The text changes: a line of it no longer names a line of what is
    // loaded, until it is loaded again.
    let mut ctx = Ctx {
        app: &mut app,
        settings: None,
    };
    api::run(
        &mut ctx,
        &Call::new("rapid.write")
            .with("module", "MainModule")
            .with("text", MAIN.replace("WaitTime 0.5;", "WaitTime 0.25;")),
    )
    .unwrap();
    let said = fails(&mut app, &format!("controller.pp to=PathA line={line}"));
    assert!(
        said.starts_with("the program changed since it was loaded"),
        "{said}"
    );
    // The program that is loaded still runs (it is the controller's), but
    // its run is not kept as the last run of a text it was not made from.
    let kept = app.last_sim.as_ref().map(program::Simulation::run_id);
    run(&mut app, "controller.pp to=PathB");
    run(&mut app, "controller.start");
    let ended = run(&mut app, "controller.wait");
    assert_eq!(row(&ended, "state: "), "stopped: the program ended");
    assert_eq!(app.last_sim.as_ref().map(program::Simulation::run_id), kept);
    run(&mut app, "controller.load");
    run(&mut app, &format!("controller.pp to=PathA line={line}"));
}

/// The commands as an AI client's tools (the MCP tool layer): each is a
/// tool; what acts on the controller or reads it runs without a card, as
/// `simulate` does (the station does not change), and the export asks as
/// every command that writes a file.
#[test]
fn controller_commands_are_tools_of_the_mcp_layer() {
    use mcp::{Map, ToolCall, Value, json};
    use openstation_app::agent::{Env, Next};
    use openstation_app::settings::PermissionMode;
    let tool = |command: &str, args: Value| ToolCall {
        name: agent::tool_name(command),
        arguments: args.as_object().cloned().unwrap_or_default(),
        answers: Map::new(),
        can_ask: false,
        client: "test".to_owned(),
    };
    let offered: Vec<String> = agent::tools()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    for spec in api::specs()
        .iter()
        .filter(|s| s.name.starts_with("controller."))
    {
        assert!(
            offered.contains(&agent::tool_name(spec.name)),
            "{} is not offered as a tool",
            spec.name
        );
    }
    let mut app = demo();
    let env = Env {
        mode: PermissionMode::Ask,
        window: false,
    };
    let mut said = Vec::new();
    for (command, args) in [
        ("controller.load", json!({})),
        ("controller.speed", json!({"pct": 50})),
        ("controller.start", json!({})),
        ("controller.wait", json!({})),
        ("controller.watch", json!({})),
        ("controller.state", json!({})),
    ] {
        let Next::Run { call, changes } = agent::call(&mut app, &env, &tool(command, args)) else {
            panic!("{command} is not run at once");
        };
        assert!(changes.is_empty(), "{command}");
        let result = agent::run_live(&mut app, &call, &changes);
        assert!(!result.is_error, "{command}: {:?}", result.content);
        said.push(format!("{:?}", result.content));
    }
    assert!(
        said.last().is_some_and(|s| s.contains("the program ended")),
        "{said:#?}"
    );
    assert!(app.last_sim.is_some());
    // A file is the user's to decide: not run at once.
    let export = agent::call(
        &mut app,
        &env,
        &tool("controller.execlog.export", json!({"path": "run.log"})),
    );
    assert!(!matches!(export, Next::Run { .. }), "{export:?}");
}

#[test]
fn the_execution_log_is_listed_hashed_and_exported() {
    let mut app = demo();
    let (log, hash) = headless_run(&mut app);
    let lines: Vec<&str> = log.lines().collect();
    // A stretch of it.
    let some = run(&mut app, "controller.execlog from=3 count=4");
    assert_eq!(some.rows, lines[2..6]);
    assert_eq!(
        some.message,
        format!("4 of {} records from line 3", lines.len())
    );
    assert!(fails(&mut app, "controller.execlog from=0").contains("lines count from 1"));
    // Every line: time, number, kind, routine, place.
    for (i, line) in lines.iter().enumerate() {
        let mut parts = line.split(' ');
        let time = parts.next().unwrap();
        assert!(
            time.split_once('.').is_some_and(|(_, us)| us.len() == 6),
            "{line}"
        );
        assert_eq!(parts.next().unwrap(), (i + 1).to_string(), "{line}");
    }
    // Exported: the same bytes, whose hash is the log's.
    let file = scratch("export").join("run.log");
    let said = run(
        &mut app,
        &format!("controller.execlog.export path=\"{}\"", file.display()),
    );
    assert!(
        said.message.starts_with("wrote the execution log ("),
        "{}",
        said.message
    );
    let written = std::fs::read(&file).unwrap();
    assert_eq!(written, log.as_bytes());
    assert_eq!(backup::sha256::hex_digest(&written), hash);
    // Restarted, the controller holds the program afresh: an empty log.
    run(&mut app, "controller.restart");
    assert!(execlog(&mut app).is_empty());
    assert_eq!(
        row(&run(&mut app, "controller.state"), "state: "),
        "stopped: not started"
    );
}

/// `controller.pp line=` without `to=` goes to the routine whose text
/// holds the line (what the Code tab's "Move the program pointer here"
/// sends); a line in no routine is refused with a sentence.
#[test]
fn the_program_pointer_goes_to_the_routine_that_holds_a_line() {
    let dir = scratch("pp-line");
    let mut app = backup_app(&dir, "a");
    run(&mut app, "controller.load");
    let line = line_of("MoveL pB3");
    let said = run(&mut app, &format!("controller.pp line={line}"));
    assert_eq!(
        said.message.split(" — ").next(),
        Some(format!("the program pointer is on line {line} of PathB").as_str())
    );
    assert_eq!(
        pp(&run(&mut app, "controller.state")),
        ("MainModule".to_owned(), line, "PathB".to_owned())
    );
    // With the module named, the same.
    let line = line_of("MoveL pA2");
    run(
        &mut app,
        &format!("controller.pp module=MainModule line={line}"),
    );
    assert_eq!(
        pp(&run(&mut app, "controller.state")),
        ("MainModule".to_owned(), line, "PathA".to_owned())
    );
    // A line of the module's data is in no routine.
    let data = line_of("VAR num nCount");
    let said = fails(
        &mut app,
        &format!("controller.pp module=MainModule line={data}"),
    );
    assert_eq!(
        said,
        format!("line {data} of MainModule is in no routine of the loaded program")
    );
    // A module the program does not have holds no routine either.
    let said = fails(
        &mut app,
        &format!("controller.pp module=Nowhere line={line}"),
    );
    assert!(said.contains("is in no routine"), "{said}");
}

// ---- The window (M4-c6): Controller tab, Code tab markers, watch card ----

use controller_api::{ControllerState, OperatingMode, StopCause};
use openstation_app::i18n::{WorkText as W, fill, tw};
use openstation_app::ui::Startup;
use openstation_app::ui::testkit::Headless;

/// The three kinds of source the window opens: the same window for each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// The demo station.
    Station,
    /// The synthetic backup.
    Backup,
    /// A station file that links the synthetic backup.
    StationFile,
}

const SOURCES: [Source; 3] = [Source::Station, Source::Backup, Source::StationFile];

/// A window with `source` open, tall enough that the Controller tab's
/// cards are laid out whole.
fn window(source: Source, dir: &Path) -> Headless {
    let mut h = Headless::new(Startup::default());
    h.set_size(eframe::egui::vec2(1280.0, 3200.0));
    h.set_right_dock_width(560.0);
    h.frames(2);
    let open = match source {
        Source::Station => None,
        Source::Backup => Some(backup_folder(dir, "cell")),
        Source::StationFile => {
            // Saved from a window-less app with the backup open: the file
            // links it.
            let file = dir.join("linked.ostation");
            let mut app = backup_app(dir, "linked");
            run(&mut app, &format!("save path=\"{}\"", file.display()));
            Some(file)
        }
    };
    if let Some(path) = open {
        h.run(&format!("open path=\"{}\"", path.display())).unwrap();
        h.frames(2);
        assert!(h.app.automation.state.cell.is_some(), "{source:?}");
    }
    if source == Source::StationFile {
        assert!(h.app.automation.state.station_path.is_some());
    }
    h
}

/// The controller's state as the window reads it.
#[track_caller]
fn shown_state(h: &Headless) -> ControllerState {
    h.app
        .automation
        .controller
        .handle()
        .expect("a controller")
        .state()
}

/// The robot's joints in the window's station.
fn robot_joints(h: &Headless) -> [f64; 6] {
    h.app
        .automation
        .state
        .robot
        .as_ref()
        .expect("a robot")
        .joints
}

/// Frames until `done`, at most two minutes of wall time.
#[track_caller]
fn wait_for(h: &mut Headless, what: &str, mut done: impl FnMut(&mut Headless) -> bool) {
    let start = Instant::now();
    loop {
        h.frames(1);
        if done(h) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "{what} did not happen in the window"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Click, as a user does, the text `text` in the dock's panel (below the
/// ribbon; the last one drawn there when the panel shows it twice).
#[track_caller]
fn press(h: &mut Headless, text: &str) {
    let at = h
        .text_centres(text)
        .into_iter()
        .rfind(|p| p.y > 150.0)
        .unwrap_or_else(|| panic!("no {text:?} in the panel: {:#?}", h.texts()));
    h.click_at(at);
    h.frames(1);
}

/// Click, as a user does, the text `text` in the right dock (the
/// Controller panel's column; the last one drawn there, so an open list's
/// entry before the text it was opened from).
#[track_caller]
fn press_in_dock(h: &mut Headless, text: &str) {
    let at = h
        .text_centres(text)
        .into_iter()
        .rfind(|p| p.y > 150.0 && p.x > 1280.0 - 560.0)
        .unwrap_or_else(|| panic!("no {text:?} in the dock: {:#?}", h.texts()));
    h.click_at(at);
    h.frames(1);
}

/// Click the Controller panel's speed override slider on its rail, between
/// its caption and the value it shows: the override becomes the value
/// under the pointer.
#[track_caller]
fn press_speed_slider(h: &mut Headless) {
    let caption = h
        .text_centres(tw(W::VcSpeed))
        .into_iter()
        .rfind(|p| p.y > 150.0)
        .unwrap_or_else(|| panic!("no speed caption: {:#?}", h.texts()));
    let pct = shown_state(h).speed_override_pct;
    // The slider's own value, on the caption's row (the preset buttons
    // after it show the same words further right).
    let value = h
        .text_centres(&format!("{pct} %"))
        .into_iter()
        .find(|p| (p.y - caption.y).abs() < 8.0 && p.x > caption.x)
        .unwrap_or_else(|| panic!("no slider value {pct} %: {:#?}", h.texts()));
    h.click_at(eframe::egui::pos2(
        f32::midpoint(caption.x, value.x) + 20.0,
        caption.y,
    ));
    h.frames(1);
}

/// Click the ribbon's button `text` (above the panels).
#[track_caller]
fn press_ribbon(h: &mut Headless, text: &str) {
    let at = h
        .text_centres(text)
        .into_iter()
        .find(|p| p.y <= 150.0)
        .unwrap_or_else(|| panic!("no {text:?} in the ribbon: {:#?}", h.texts()));
    h.click_at(at);
    h.frames(1);
}

/// The last command the Command line shows.
fn last_command(h: &Headless) -> String {
    h.console_commands().last().cloned().unwrap_or_default()
}

/// A pointer as the Controller tab shows it.
fn shown_pointer(p: &controller_api::PointerPos) -> String {
    format!("{}:{} in {}", p.module, p.begin.0, p.routine)
}

/// The window shows `text` somewhere.
#[track_caller]
fn shows(h: &Headless, text: &str) -> bool {
    h.texts().iter().any(|t| t == text)
}

/// Every button of the Controller tab, clicked as a user clicks it, in
/// one window: each runs its `controller.*` command (the Command line
/// shows it) and the tab then shows the controller's new state. Returns
/// the commands in order.
#[allow(clippy::too_many_lines)]
fn drive_the_tab(h: &mut Headless, what: &str) -> Vec<String> {
    h.show_controller_tab();
    h.frames(3);
    let mut ran = Vec::new();
    let mut click = |h: &mut Headless, button: &str, command: &str| {
        press(h, button);
        assert_eq!(last_command(h), command, "{what}: {button}");
        ran.push(command.to_owned());
    };
    // Load: stopped, not started, the program pointer shown.
    click(h, tw(W::VcLoad), "controller.load");
    h.frames(1);
    let state = shown_state(h);
    assert!(state.loaded, "{what}");
    assert!(shows(h, tw(W::VcNotStarted)), "{what}");
    assert!(
        shows(h, &shown_pointer(state.program_pointer.as_ref().unwrap())),
        "{what}: {:#?}",
        h.texts()
    );
    // A step: when it is done the tab says so, with the new pointer.
    click(h, tw(W::VcStepInto), "controller.start step=into");
    wait_for(h, "the step", |h| {
        shown_state(h).cause == Some(StopCause::StepDone)
    });
    h.frames(1);
    let state = shown_state(h);
    assert!(shows(h, tw(W::VcStepDone)), "{what}");
    assert!(
        shows(h, &shown_pointer(state.program_pointer.as_ref().unwrap())),
        "{what}"
    );
    // The other steps, as fast as the program can be computed: into the
    // routine called, out of it again, over one statement, to the next
    // move. (Step out where the program pointer is in main is refused by
    // the engine; the button still runs its command.)
    click(h, tw(W::VcPaceMax), "controller.pace rate=max");
    for (button, command) in [
        (tw(W::VcStepInto), "controller.start step=into"),
        (tw(W::VcStepOut), "controller.start step=out"),
        (tw(W::VcStepOver), "controller.start step=over"),
        (tw(W::VcNextMove), "controller.start step=motion"),
    ] {
        click(h, button, command);
        wait_for(h, button, |h| shown_state(h).exec != ExecState::Running);
        // Each step shows its pointer, and the robot stands where the
        // controller has it.
        h.frames(1);
        let state = shown_state(h);
        if let Some(pp) = state.program_pointer.as_ref() {
            assert!(shows(h, &shown_pointer(pp)), "{what}: {button}");
        }
        let handle = h.app.automation.controller.handle().unwrap().clone();
        assert_eq!(robot_joints(h), handle.joints_rad(), "{what}: {button}");
    }
    // The speed override: the slider (set where it is let go) and the
    // presets.
    press_speed_slider(h);
    let sent = last_command(h);
    let pct: u8 = sent
        .strip_prefix("controller.speed pct=")
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("{what}: the slider ran {sent:?}"));
    assert!((2..100).contains(&pct), "{what}: {pct} %");
    assert_eq!(shown_state(h).speed_override_pct, pct, "{what}");
    // The operating modes.
    click(h, "50 %", "controller.speed pct=50");
    assert_eq!(shown_state(h).speed_override_pct, 50, "{what}");
    click(h, tw(W::BtnManual), "controller.opmode mode=manual");
    h.frames(1);
    let state = shown_state(h);
    assert_eq!(state.operating_mode, OperatingMode::ManualReduced);
    // The 25 % rule as it is (the 250 mm/s cap waits for the owner).
    assert_eq!(state.speed_override_pct, 25, "{what}");
    assert!(shows(h, tw(W::VcManualCap)), "{what}");
    assert!(shows(h, tw(W::VcManualMode)), "{what}");
    click(
        h,
        tw(W::BtnManualFull),
        "controller.opmode mode=manual-full",
    );
    assert_eq!(shown_state(h).speed_override_pct, 50, "{what}");
    click(h, tw(W::BtnAuto), "controller.opmode mode=auto");
    assert_eq!(shown_state(h).operating_mode, OperatingMode::Auto);
    // A tenth of real time: the program is still running a moment later.
    click(h, "0.1x", "controller.pace rate=0.1");
    let pace = h.app.automation.controller.handle().unwrap().pace();
    assert_eq!(pace, Some(Pace::RealTime(0.1)), "{what}");
    let before = robot_joints(h);
    click(h, tw(W::BtnStart), "controller.start");
    wait_for(h, "a live run that moves the robot", |h| {
        let s = shown_state(h);
        s.exec == ExecState::Running && s.virtual_time_s.unwrap_or(0.0) > 0.05
    });
    h.frames(1);
    assert!(shows(h, tw(W::VcRunning)), "{what}");
    // Stopped: the robot stands where the controller has it, to the bit.
    click(h, tw(W::BtnStop), "controller.stop");
    wait_for(h, "the stop", |h| shown_state(h).exec == ExecState::Stopped);
    h.frames(2);
    let handle = h.app.automation.controller.handle().unwrap().clone();
    assert_eq!(shown_state(h).cause, Some(StopCause::User), "{what}");
    assert!(shows(h, tw(W::VcStoppedUser)), "{what}");
    assert_eq!(robot_joints(h), handle.joints_rad(), "{what}");
    assert_ne!(robot_joints(h), before, "{what}: the robot did not move");
    // The motors.
    click(h, tw(W::VcMotorsTurnOff), "controller.motors on=false");
    h.frames(1);
    assert!(!shown_state(h).motors_on, "{what}");
    assert!(shows(h, tw(W::VcMotorsOffState)), "{what}");
    click(h, tw(W::VcMotorsTurnOn), "controller.motors on=true");
    assert!(shown_state(h).motors_on, "{what}");
    // The program pointer back to main.
    click(h, tw(W::BtnPpMain), "controller.pp");
    let state = shown_state(h);
    assert!(
        state
            .program_pointer
            .as_ref()
            .is_some_and(|p| p.routine.eq_ignore_ascii_case("main")),
        "{what}"
    );
    // The program pointer to a routine, from the list (it shows the
    // routine the pointer is in).
    h.frames(1);
    let routine = if h.app.automation.state.cell.is_some() {
        "PathB".to_owned()
    } else {
        h.app.automation.state.program.paths[0].name.clone()
    };
    let at = state.program_pointer.as_ref().unwrap().routine.clone();
    press_in_dock(h, &at);
    press_in_dock(h, &routine);
    assert_eq!(
        last_command(h),
        format!("controller.pp to={routine}"),
        "{what}"
    );
    assert_eq!(
        shown_state(h).program_pointer.map(|p| p.routine),
        Some(routine.clone()),
        "{what}"
    );
    click(h, tw(W::BtnPpMain), "controller.pp");
    // As fast as it can be computed, to the end: the run is the last run,
    // listed in the Simulations manager, the robot where it ended.
    click(h, tw(W::VcPaceMax), "controller.pace rate=max");
    click(h, tw(W::BtnStart), "controller.start");
    wait_for(h, "the end of the run", |h| {
        h.simulations()
            .0
            .is_some_and(|l| l.starts_with("Controller: "))
    });
    let last = h.app.automation.last_sim.as_ref().expect("the last run");
    assert!(last.report.error.is_none(), "{what}");
    let end = last.report.final_joints;
    let cycle = last.report.cycle_time_s;
    assert_eq!(robot_joints(h), end, "{what}");
    assert_eq!(h.app.automation.playback.t.to_bits(), cycle.to_bits());
    assert!(!h.app.automation.playback.playing, "{what}");
    let said = fill(tw(W::VcLiveEnded), &["main"]);
    let before_time = said.split("{}").next().unwrap_or_default();
    assert!(
        h.status().starts_with(before_time),
        "{what}: {}",
        h.status()
    );
    h.frames(1);
    assert!(shows(h, tw(W::VcEnded)), "{what}");
    // Restart, and the ribbon's step (the same command as the tab's).
    click(h, tw(W::BtnRestart), "controller.restart");
    press_ribbon(h, tw(W::BtnStep));
    assert_eq!(last_command(h), "controller.start step=into", "{what}");
    ran.push(last_command(h));
    wait_for(h, "the ribbon's step", |h| {
        shown_state(h).exec != ExecState::Running
    });
    // The ribbon's other Controller buttons run the same commands as the
    // tab's: Start and Stop (at a tenth of real time, so that the stop
    // lands while the program runs), the motors, the mode round.
    let mut ribbon = |h: &mut Headless, button: &str, command: &str| {
        press_ribbon(h, button);
        assert_eq!(last_command(h), command, "{what}: the ribbon's {button}");
        ran.push(command.to_owned());
    };
    press(h, "0.1x");
    ribbon(h, tw(W::BtnStart), "controller.start");
    wait_for(h, "the ribbon's start", |h| {
        shown_state(h).exec == ExecState::Running
    });
    ribbon(h, tw(W::BtnStop), "controller.stop");
    wait_for(h, "the ribbon's stop", |h| {
        shown_state(h).exec == ExecState::Stopped
    });
    assert_eq!(shown_state(h).cause, Some(StopCause::User), "{what}");
    ribbon(h, tw(W::BtnMotorsOn), "controller.motors on=false");
    assert!(!shown_state(h).motors_on, "{what}");
    ribbon(h, tw(W::BtnMotorsOff), "controller.motors on=true");
    assert!(shown_state(h).motors_on, "{what}");
    ribbon(h, tw(W::BtnAuto), "controller.opmode mode=manual");
    ribbon(h, tw(W::BtnManual), "controller.opmode mode=manual-full");
    ribbon(h, tw(W::BtnManualFull), "controller.opmode mode=auto");
    assert_eq!(shown_state(h).operating_mode, OperatingMode::Auto, "{what}");
    ran
}

/// M4-c6: every button of the Controller tab runs its engine command and
/// the tab shows the state that follows, the same in a station's window,
/// an opened backup's and a linked station file's.
#[test]
fn controller_tab_buttons_run_engine_commands() {
    let mut ran = Vec::new();
    for source in SOURCES {
        let dir = scratch(&format!("tab-{source:?}"));
        let mut h = window(source, &dir);
        ran.push(drive_the_tab(&mut h, &format!("{source:?}")));
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert_eq!(ran[0], ran[1]);
    assert_eq!(ran[1], ran[2]);
}

/// The line the Code tab's module `file` text holds `needle` on, from 1.
#[track_caller]
fn code_line(h: &mut Headless, needle: &str) -> u32 {
    let text = h.code_text_mut().expect("a module in the Code tab").clone();
    let at = text
        .find(needle)
        .unwrap_or_else(|| panic!("{needle:?} is not in the Code tab"));
    u32::try_from(text[..at].matches('\n').count() + 1).unwrap()
}

/// The Code tab with the main module of `source` shown.
fn code_tab(h: &mut Headless, source: Source) {
    h.show_code_tab();
    if source != Source::Station {
        assert!(h.show_code_module("MainModule"));
    }
    h.frames(2);
}

/// M4-c6: the Code tab marks the program pointer and the motion pointer on
/// the lines the controller's state names, and none on a text that is not
/// the loaded one; in each kind of window.
#[test]
fn code_tab_shows_pp_and_mp_markers() {
    for source in SOURCES {
        let what = format!("{source:?}");
        let dir = scratch(&format!("marks-{source:?}"));
        let mut h = window(source, &dir);
        code_tab(&mut h, source);
        // Nothing loaded: nothing marked.
        assert_eq!(h.code_markers().1, None, "{what}");
        h.run("controller.load").unwrap();
        h.run("controller.pace rate=max").unwrap();
        h.frames(1);
        let state = shown_state(&h);
        let (_, pp, mp, stale) = h.code_markers();
        assert!(!stale, "{what}");
        assert_eq!(
            pp,
            state.program_pointer.as_ref().map(|p| p.begin.0),
            "{what}"
        );
        assert_eq!(mp, None, "{what}: no move has started");
        // Steps until a move has run: both pointers marked, each on the
        // line the state names.
        let mut steps = 0;
        while shown_state(&h).motion_pointer.is_none() {
            h.run("controller.start step=into").unwrap();
            wait_for(&mut h, "the step", |h| {
                shown_state(h).cause == Some(StopCause::StepDone)
            });
            steps += 1;
            assert!(steps < 20, "{what}: no move in 20 steps");
        }
        h.frames(1);
        let state = shown_state(&h);
        let (_, pp, mp, stale) = h.code_markers();
        assert!(!stale, "{what}");
        let pp_line = state.program_pointer.as_ref().map(|p| p.begin.0);
        let mp_line = state.motion_pointer.as_ref().map(|p| p.begin.0);
        assert!(pp_line.is_some() && mp_line.is_some(), "{what}");
        assert_eq!((pp, mp), (pp_line, mp_line), "{what}");
        // The program runs ahead of the robot: after the step the program
        // pointer is past the move the robot made.
        assert_ne!(pp, mp, "{what}");
        if source != Source::Station {
            assert_eq!(pp, Some(line_of("MoveL pA2")), "{what}");
            assert_eq!(mp, Some(line_of("MoveL pA1")), "{what}");
        }
        // Text typed into the module: its lines are not the loaded
        // program's, so nothing is marked and the tab says why.
        h.code_text_mut().unwrap().insert_str(0, "! typed\n");
        h.frames(1);
        let (_, pp, mp, stale) = h.code_markers();
        assert!(stale, "{what}");
        assert_eq!((pp, mp), (None, None), "{what}");
        assert!(shows(&h, tw(W::CodeMarkersStale)), "{what}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// M4-c6: the Watch card shows the watched data's values as the program
/// runs (a typed name, or the Code tab's Watch), and Remove takes one off;
/// in each kind of window.
#[test]
fn watch_card_refreshes_live_values() {
    for source in SOURCES {
        let what = format!("{source:?}");
        let dir = scratch(&format!("watch-{source:?}"));
        let mut h = window(source, &dir);
        h.show_controller_tab();
        h.frames(2);
        // The name to watch: the backup's counter, or the station
        // program's first piece of data.
        let name = if source == Source::Station {
            h.run("controller.load").unwrap();
            let handle = h.app.automation.controller.handle().unwrap().clone();
            handle
                .call_virtual(|vc| {
                    Ok(vc
                        .program()
                        .and_then(|p| p.module.data.first())
                        .map(|d| d.name.display.clone())
                        .unwrap_or_default())
                })
                .unwrap()
        } else {
            "nCount".to_owned()
        };
        assert!(!name.is_empty(), "{what}");
        // Typed into the card: the open program is loaded first when it
        // has to be, then watched.
        assert!(h.type_into(Headless::watch_field(), &name), "{what}");
        assert_eq!(
            last_command(&h),
            format!("controller.watch add={name}"),
            "{what}"
        );
        h.frames(1);
        assert!(shows(&h, &name), "{what}");
        let values = h.app.automation.controller.handle().unwrap().watch_values();
        assert_eq!(values.len(), 1, "{what}");
        // Module data has a value once the program has started.
        assert!(values[0].value.is_err(), "{what}: {values:?}");
        if source == Source::Station {
            h.run("controller.pace rate=max").unwrap();
            h.run("controller.start").unwrap();
            wait_for(&mut h, "the end of the run", |h| {
                shown_state(h).cause == Some(StopCause::ProgramEnd)
            });
            let values = h.app.automation.controller.handle().unwrap().watch_values();
            assert!(values[0].value.is_ok(), "{what}: {values:?}");
            h.frames(1);
            let shown = format!(
                "{} ({})",
                values[0].value.as_ref().unwrap(),
                values[0].type_name
            );
            assert!(shows(&h, &shown), "{what}: {shown} not in {:#?}", h.texts());
        } else {
            // Live: the values the program gives it while it runs, then at
            // its end.
            h.run("controller.pace rate=4").unwrap();
            h.run("controller.start").unwrap();
            wait_for(&mut h, "nCount 0 while running", |h| {
                shown_state(h).exec == ExecState::Running && shows(h, "0 (num)")
            });
            wait_for(&mut h, "nCount 1 while running", |h| {
                shown_state(h).exec == ExecState::Running && shows(h, "1 (num)")
            });
            wait_for(&mut h, "nCount 2 at the end", |h| {
                shown_state(h).exec == ExecState::Stopped && shows(h, "2 (num)")
            });
        }
        // The Code tab's Watch runs the same command.
        h.code_menu_watch(&name);
        assert_eq!(
            last_command(&h),
            format!("controller.watch add={name}"),
            "{what}"
        );
        // Remove takes it off the card.
        h.show_controller_tab();
        h.frames(2);
        press(&mut h, tw(W::VcWatchRemove));
        assert_eq!(
            last_command(&h),
            format!("controller.watch remove={name}"),
            "{what}"
        );
        h.frames(1);
        assert!(
            h.app
                .automation
                .controller
                .handle()
                .unwrap()
                .watch_values()
                .is_empty(),
            "{what}"
        );
        assert!(shows(&h, tw(W::VcWatchHint)), "{what}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// M4-c6: the Code tab's "Move the program pointer here" moves it to the
/// line under the pointer; once the Code tab's text is no longer the
/// program's (typed and not applied), it is refused before any command
/// runs, with a sentence; in each kind of window.
#[test]
fn pp_to_cursor_refused_when_the_code_tab_text_changed() {
    for source in SOURCES {
        let what = format!("{source:?}");
        let dir = scratch(&format!("cursor-{source:?}"));
        let mut h = window(source, &dir);
        code_tab(&mut h, source);
        // A line inside a routine other than main.
        let (line, routine) = if source == Source::Station {
            let path = h.app.automation.state.program.paths[0].name.clone();
            let line = code_line(&mut h, &format!("PROC {path}(")) + 1;
            (line, path)
        } else {
            (line_of("MoveL pA3"), "PathA".to_owned())
        };
        code_line_count(&mut h, line);
        h.code_menu_pp_here(line);
        let sent = last_command(&h);
        assert!(
            sent.starts_with("controller.pp ") && sent.contains(&format!("line={line}")),
            "{what}: {sent}"
        );
        let state = shown_state(&h);
        let at = state.program_pointer.as_ref().unwrap();
        assert_eq!(at.begin.0, line, "{what}");
        assert_eq!(at.routine, routine, "{what}");
        // Back to main; then text typed into the module and not applied.
        h.run("controller.pp").unwrap();
        let file = h.app.automation.state.cell.as_ref().map_or_else(
            || format!("{}.mod", h.app.automation.state.program.module_name),
            |_| "MainModule.mod".to_owned(),
        );
        h.code_text_mut().unwrap().insert_str(0, "! typed\n");
        let commands = h.console_commands().len();
        h.code_menu_pp_here(line);
        assert_eq!(
            h.console_commands().len(),
            commands,
            "{what}: a command ran"
        );
        assert_eq!(
            h.status(),
            fill(tw(W::CodeNotLoadedText), &[file.as_str()]),
            "{what}"
        );
        let state = shown_state(&h);
        assert!(
            state
                .program_pointer
                .as_ref()
                .is_some_and(|p| p.routine.eq_ignore_ascii_case("main")),
            "{what}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// `line` is a line of the Code tab's module (a check of the test's own
/// line numbers).
fn code_line_count(h: &mut Headless, line: u32) {
    let text = h.code_text_mut().unwrap().clone();
    assert!(
        usize::try_from(line).unwrap() <= text.lines().count(),
        "line {line} of {} lines",
        text.lines().count()
    );
}

/// A run that ends while no frame runs, read by a command first, is still
/// the frame's to keep: it is the last run and the Simulations manager
/// lists it (a command in the window leaves an ended run to the frame).
#[test]
fn a_run_that_ends_between_frames_is_listed_by_the_frame() {
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    h.run("controller.load").unwrap();
    h.run("controller.pace rate=max").unwrap();
    h.run("controller.start").unwrap();
    let start = Instant::now();
    while shown_state(&h).cause != Some(StopCause::ProgramEnd) {
        assert!(start.elapsed() < Duration::from_secs(120), "no end");
        std::thread::sleep(Duration::from_millis(5));
    }
    // A command before the next frame: it reads the state and keeps
    // nothing.
    let said = h.run("controller.state").unwrap();
    assert!(said.message.starts_with("stopped: the program ended"));
    assert!(h.app.automation.last_sim.is_none());
    h.frames(1);
    assert_eq!(h.simulations().0, Some(fill(tw(W::VcRunLabel), &["main"])));
    let last = h.app.automation.last_sim.as_ref().expect("the last run");
    assert_eq!(robot_joints(&h), last.report.final_joints);
}

/// The verification scene of the Controller tab during a live run
/// (`--demo-menu controller`): the tab shown, the program running at a
/// tenth of real time, a value watched, the robot following the run.
#[test]
fn the_controller_scene_shows_a_live_run() {
    let mut h = Headless::new(Startup {
        demo_menu: Some("controller".to_owned()),
        ..Startup::default()
    });
    h.set_size(eframe::egui::vec2(1280.0, 3200.0));
    h.frames(3);
    let state = shown_state(&h);
    assert_eq!(state.exec, ExecState::Running);
    assert_eq!(
        h.app.automation.controller.handle().unwrap().pace(),
        Some(Pace::RealTime(0.1))
    );
    assert_eq!(
        h.app
            .automation
            .controller
            .handle()
            .unwrap()
            .watch_values()
            .len(),
        1
    );
    let watched = format!(
        "controller.watch add={}",
        h.app.automation.controller.handle().unwrap().watch_values()[0]
            .symbol
            .name
    );
    assert_eq!(
        h.console_commands(),
        [
            "controller.load",
            watched.as_str(),
            "controller.pace rate=0.1",
            "controller.start",
        ]
    );
    assert!(shows(&h, tw(W::VcRunning)));
    assert!(shows(&h, tw(W::VcWatchTitle).to_uppercase().as_str()));
    // Stopped, so the test leaves no program running.
    h.run("controller.stop").unwrap();
}

/// Wait, without running a frame, until the controller's program stands.
#[track_caller]
fn wait_standing(handle: &ControllerHandle, what: &str) {
    let waiting = Instant::now();
    while handle.state().exec == ExecState::Running {
        assert!(
            waiting.elapsed() < Duration::from_secs(120),
            "{what}: the program does not stop"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// A step that starts and ends between two frames (at pace max the host
/// does a step with a move within one pump) still moves the robot: the
/// frame follows the host's joints whenever they changed, not only while
/// it sees the program run; in each kind of window.
#[test]
fn a_step_done_between_frames_moves_the_robot() {
    for source in SOURCES {
        let what = format!("{source:?}");
        let dir = scratch(&format!("step-frames-{source:?}"));
        let mut h = window(source, &dir);
        h.show_controller_tab();
        h.run("controller.load").unwrap();
        h.run("controller.pace rate=max").unwrap();
        h.frames(2);
        let handle = h.app.automation.controller.handle().unwrap().clone();
        let start = robot_joints(&h);
        assert_eq!(start, handle.joints_rad(), "{what}");
        // Steps with no frame between them, until one has made a move.
        let mut steps = 0;
        while handle.state().motion_pointer.is_none() {
            h.run("controller.start step=into").unwrap();
            wait_standing(&handle, &what);
            steps += 1;
            assert!(steps < 20, "{what}: no move in 20 steps");
        }
        assert_eq!(handle.state().cause, Some(StopCause::StepDone), "{what}");
        assert_ne!(handle.joints_rad(), start, "{what}: the step made no move");
        // The frame after them never saw the program run.
        h.frames(1);
        assert_eq!(robot_joints(&h), handle.joints_rad(), "{what}");
        // Next move, between frames too.
        h.run("controller.start step=motion").unwrap();
        wait_standing(&handle, &what);
        h.frames(1);
        assert_eq!(robot_joints(&h), handle.joints_rad(), "{what}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Run the loaded program to its end at pace max, and the frame after.
fn run_to_the_end(h: &mut Headless, what: &str) {
    h.run("controller.pace rate=max").unwrap();
    h.run("controller.start").unwrap();
    wait_for(h, what, |h| {
        shown_state(h).cause == Some(StopCause::ProgramEnd)
    });
    h.frames(1);
}

/// The Execution log card shows a digest only while the log is the one
/// hashed: a later run with as many records (another speed override,
/// other times) is another log, and its digest is not the first one's;
/// in each kind of window.
#[test]
fn the_log_hash_shown_is_the_hash_of_the_log_shown() {
    let digest_shown = |h: &Headless| -> Vec<String> {
        h.texts()
            .into_iter()
            .filter(|t| t.starts_with("SHA-256 "))
            .collect()
    };
    for source in SOURCES {
        let what = format!("{source:?}");
        let dir = scratch(&format!("hash-{source:?}"));
        let mut h = window(source, &dir);
        h.show_controller_tab();
        h.frames(2);
        h.run("controller.load").unwrap();
        run_to_the_end(&mut h, &what);
        press_in_dock(&mut h, tw(W::VcExecLogHash));
        assert_eq!(last_command(&h), "controller.execlog hash=true", "{what}");
        h.frames(1);
        let first = h.run("controller.execlog hash=true").unwrap().rows[0].clone();
        assert_eq!(digest_shown(&h), [format!("SHA-256 {first}")], "{what}");
        let handle = h.app.automation.controller.handle().unwrap().clone();
        let records = handle.log_len();
        // The same program again from its start, at half the speed.
        h.run("controller.speed pct=50").unwrap();
        h.run("controller.restart").unwrap();
        run_to_the_end(&mut h, &what);
        let second = h.run("controller.execlog hash=true").unwrap().rows[0].clone();
        // The demo station's program has as many records at half the
        // speed (the case a digest kept by the log's length alone shows
        // wrongly); the backup's waits and chains give it another number.
        if source == Source::Station {
            assert_eq!(handle.log_len(), records, "{what}: not as many records");
        }
        assert_ne!(second, first, "{what}");
        h.frames(1);
        assert_eq!(digest_shown(&h), Vec::<String>::new(), "{what}");
        // Asked again: this log's digest.
        press_in_dock(&mut h, tw(W::VcExecLogHash));
        h.frames(1);
        assert_eq!(digest_shown(&h), [format!("SHA-256 {second}")], "{what}");
        // Loaded again: an empty log, no digest of a run shown.
        h.run("controller.load").unwrap();
        h.frames(1);
        assert_eq!(digest_shown(&h), Vec::<String>::new(), "{what}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Copy puts the execution log on the clipboard and leaves its rows out
/// of the Command line: the command and its sentence are shown, the
/// user's earlier commands stay.
#[test]
fn copy_keeps_the_log_out_of_the_command_line() {
    let mut h = Headless::new(Startup::default());
    h.set_size(eframe::egui::vec2(1280.0, 3200.0));
    h.set_right_dock_width(560.0);
    h.show_controller_tab();
    h.show_console();
    h.frames(2);
    h.run("controller.load").unwrap();
    run_to_the_end(&mut h, "the run");
    let handle = h.app.automation.controller.handle().unwrap().clone();
    let log = handle
        .call_virtual(|vc| {
            vc.exec_log_text()
                .ok_or_else(|| ControllerError::new(ErrorKind::NotLoaded, "nothing loaded"))
        })
        .unwrap();
    let rows: Vec<&str> = log.lines().collect();
    assert!(rows.len() > 3, "{log}");
    press_in_dock(&mut h, tw(W::VcExecLogCopy));
    h.frames(2);
    assert_eq!(last_command(&h), "controller.execlog");
    assert_eq!(
        h.status(),
        fill(tw(W::VcExecLogCopied), &[rows.len().to_string().as_str()])
    );
    // The Command line shows the command, and no row of the log (its
    // last line would be at the bottom of the Command line).
    let texts = h.texts();
    assert!(
        texts.iter().any(|t| t == "> controller.execlog"),
        "{texts:#?}"
    );
    let last = rows.last().unwrap().trim();
    assert!(
        !texts.iter().any(|t| t.trim() == last),
        "the log's last row is in the Command line: {last}"
    );
    assert!(h.console_commands().contains(&"controller.load".to_owned()));
}

/// A program still running when another source is opened is stopped
/// (`controller.stop` follows the `open` in the Command line); its run is
/// not the new source's last run, also once the pace would let it end.
#[test]
fn opening_another_source_stops_the_running_program() {
    let dir = scratch("replaced");
    let cell = backup_folder(&dir, "cell");
    let mut h = window(Source::Station, &dir);
    h.show_controller_tab();
    h.frames(2);
    h.run("controller.load").unwrap();
    h.run("controller.pace rate=0.01").unwrap();
    h.run("controller.start").unwrap();
    wait_for(&mut h, "the run", |h| {
        shown_state(h).exec == ExecState::Running
    });
    h.run(&format!("open path=\"{}\"", cell.display())).unwrap();
    h.frames(2);
    assert!(h.app.automation.state.cell.is_some());
    // (The stop is run while the backup is put in place, so the Command
    // line shows it just before the `open` it belongs to.)
    let commands = h.console_commands();
    let started = commands
        .iter()
        .rposition(|c| c == "controller.start")
        .expect("the start");
    assert_eq!(
        commands[started + 1..]
            .iter()
            .map(|c| c.split(' ').next().unwrap_or_default())
            .collect::<Vec<_>>(),
        ["controller.stop", "open"],
        "{commands:#?}"
    );
    assert_eq!(shown_state(&h).exec, ExecState::Stopped);
    // Whatever the controller does with it now, nothing of it is kept for
    // the backup, and the backup's robot does not follow it.
    h.run("controller.pace rate=max").unwrap();
    h.run("controller.start").unwrap();
    wait_for(&mut h, "the old program's end", |h| {
        shown_state(h).cause == Some(StopCause::ProgramEnd)
    });
    h.frames(3);
    assert_eq!(h.simulations().0, None);
    assert!(h.app.automation.last_sim.is_none());
    let handle = h.app.automation.controller.handle().unwrap().clone();
    assert_ne!(robot_joints(&h), handle.joints_rad());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A run of a program edited while it runs ends on the controller, but is
/// not kept as the last run (its text is not the open program's), nor
/// listed in the Simulations manager; in a station's window and a
/// backup's.
#[test]
fn a_run_of_a_program_edited_meanwhile_is_not_kept() {
    for source in [Source::Station, Source::Backup] {
        let what = format!("{source:?}");
        let dir = scratch(&format!("edited-{source:?}"));
        let mut h = window(source, &dir);
        h.show_controller_tab();
        h.frames(2);
        h.run("controller.load").unwrap();
        h.run("controller.pace rate=0.01").unwrap();
        h.run("controller.start").unwrap();
        wait_for(&mut h, "the run", |h| {
            shown_state(h).exec == ExecState::Running
        });
        let kept = h
            .app
            .automation
            .last_sim
            .as_ref()
            .map(program::Simulation::run_id);
        h.run("path.new name=Extra").unwrap();
        assert!(h.settle(), "{what}");
        let handle = h.app.automation.controller.handle().unwrap().clone();
        assert_ne!(
            vcbuild::open_source_hash(&h.app.automation.state),
            handle.source().map(|s| s.hash),
            "{what}: the edit did not change the program"
        );
        h.run("controller.pace rate=max").unwrap();
        wait_for(&mut h, "the end of the run", |h| {
            shown_state(h).cause == Some(StopCause::ProgramEnd)
        });
        h.frames(3);
        assert_ne!(
            h.simulations().0,
            Some(fill(tw(W::VcRunLabel), &["main"])),
            "{what}"
        );
        assert_eq!(
            h.app
                .automation
                .last_sim
                .as_ref()
                .map(program::Simulation::run_id),
            kept,
            "{what}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The station's Run tab has a speed override, as an opened backup's Run
/// tab has: Simulate main runs at it, the run `simulate speed=` makes from
/// the same posture.
#[test]
fn the_station_run_tab_simulates_at_its_speed_override() {
    use openstation_app::i18n::{CellText, tc};
    let mut cycles = Vec::new();
    for pct in [100_u8, 50] {
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 3200.0));
        h.set_right_dock_width(560.0);
        h.show_run_tab();
        h.frames(2);
        assert!(shows(&h, tc(CellText::SpeedOverride)), "{:#?}", h.texts());
        let mut headless = AppAutomation::new(h.app.automation.state.scratch());
        run(&mut headless, &format!("simulate speed={pct}"));
        h.set_station_run_speed(f64::from(pct));
        h.frames(1);
        press(&mut h, tw(W::SimulateMain));
        assert!(h.settle(), "the run at {pct} %");
        let sim = h
            .app
            .automation
            .last_sim
            .as_ref()
            .expect("the window's run");
        let want = headless.last_sim.as_ref().unwrap();
        assert!(sim.report.error.is_none(), "{pct} %");
        assert_eq!(
            sim.run().map(|r| r.speed_override),
            Some(f64::from(pct) / 100.0),
            "{pct} %"
        );
        // The same run, in this test run on this machine.
        assert_eq!(sim.report.log, want.report.log, "{pct} %");
        assert_eq!(
            sim.report.cycle_time_s.to_bits(),
            want.report.cycle_time_s.to_bits(),
            "{pct} %"
        );
        cycles.push(sim.report.cycle_time_s);
    }
    assert!(
        cycles[1] > cycles[0] * 1.2,
        "{} s at 50 % against {} s",
        cycles[1],
        cycles[0]
    );
}

/// What a window frame costs with a live run on the demo station against
/// one with nothing running, early and late in the run (wall time of this
/// test machine, printed for the package's notes; not a pass mark: the
/// frame's controller work is one read of the host's view and of the
/// joints, argued in `ui::controller`'s `controller_tick`).
#[test]
#[allow(clippy::print_stdout, clippy::cast_precision_loss)]
fn a_live_run_frame_costs_what_a_still_frame_costs() {
    let mut h = Headless::new(Startup::default());
    h.show_controller_tab();
    h.frames(5);
    let time = |h: &mut Headless| {
        let t = Instant::now();
        h.frames(1);
        t.elapsed().as_secs_f64() * 1e3
    };
    let median = |v: &mut Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or(0.0)
    };
    let mut still: Vec<f64> = (0..120).map(|_| time(&mut h)).collect();
    h.run("controller.load").unwrap();
    h.run("controller.pace rate=0.25").unwrap();
    let before = robot_joints(&h);
    h.run("controller.start").unwrap();
    let mut live = Vec::new();
    while shown_state(&h).exec == ExecState::Running && live.len() < 100_000 {
        live.push(time(&mut h));
    }
    h.frames(2);
    assert!(live.len() > 20, "{} frames of a live run", live.len());
    assert_ne!(robot_joints(&h), before, "the robot did not move");
    let tenth = live.len() / 10;
    let mut early: Vec<f64> = live[..tenth].to_vec();
    let mut late: Vec<f64> = live[live.len() - tenth..].to_vec();
    let largest = live.iter().copied().fold(0.0, f64::max);
    println!(
        "frame cost: still median {:.3} ms; live run {} frames, median {:.3} ms, largest {:.3} \
         ms, first tenth median {:.3} ms, last tenth median {:.3} ms",
        median(&mut still),
        live.len(),
        median(&mut live.clone()),
        largest,
        median(&mut early),
        median(&mut late),
    );
}
