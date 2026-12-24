//! Golden files of run reports (docs/testing.md "Golden / regression
//! fixtures"; plan decision D18).
//!
//! A run report is written as text: the error, the cycle time and the
//! final joints printed so that they read back exactly, the marks, the
//! singularity minima, the I/O trace and the log in full, and the two
//! sampled traces as their length, a fingerprint over every bit of every
//! sample, and a summary a reader can check (per axis the lowest and the
//! highest value and how far the axis went).
//!
//! # How a run is held against its file
//!
//! Exactly on the machine that wrote the files, in a debug build, and
//! closely (within a stated tolerance) everywhere else. Those rules, the
//! record of the machine that wrote the files
//! (`tests/golden/machine.txt`), blessing with `OPENSTATION_BLESS=1`,
//! `OPENSTATION_GOLDEN_EXACT`, `OPENSTATION_GOLDEN_DEVIATIONS` and how the
//! files move to another machine are `fuzzkit::golden`
//! (`crates/fuzzkit/src/golden.rs`, whose module comment is the full
//! rule), shared with every crate of the workspace that keeps golden logs
//! of this engine. This file keeps what knows [`RunReport`]: the report as
//! text, two reports compared, and the runs of the unit tests; it
//! re-exports the rest under the names the tests have always used
//! (docs/decisions.md, package ENG-2e).
//!
//! # One source, two test crates
//!
//! The unit tests of `src/exec.rs` include this file with `#[path]`, the
//! integration tests reach it through `tests/common/mod.rs`. Both name the
//! report type as `super::RunReport`.
//!
//! A unit test's file holds one report per run the test makes
//! ([`check_unit_run`]). That each test still makes every run its file
//! holds is checked apart from the tests, by running them once more and
//! counting ([`assert_every_golden_run_is_made`]).

#![allow(dead_code, reason = "each test crate uses its own part of this file")]
#![allow(clippy::panic)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

#[allow(
    unused_imports,
    reason = "the names every test crate may use; each uses its own part"
)]
pub use fuzzkit::golden::{
    CLOSE_ABS, CLOSE_REL, Closeness, Deviation, Hold, blessing, close_difference, closeness,
    compare, compare_or_bless, decide_hold, deviation_line, difference_under, golden_difference,
    hold, math_fingerprint, may_bless, pinned_build,
};
use fuzzkit::golden::{
    DEVIATIONS_FILE, Fingerprint, held_difference, read_golden, ready_to_bless, write_golden,
};

use super::RunReport;

/// `tests/golden` of this crate.
pub fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
}

// ---- A report as text ------------------------------------------------------

/// A run report as golden text. Floats are printed with `{:?}`, which
/// reads back as the same number.
pub fn report_text(report: &RunReport) -> String {
    let mut out = String::new();
    match &report.error {
        Some(e) => {
            let _ = writeln!(
                out,
                "error: {} (at {}..{})",
                one_line(&e.message),
                e.span.start,
                e.span.end
            );
        }
        None => out.push_str("error: none\n"),
    }
    let _ = writeln!(out, "cycle_time_s: {:?}", report.cycle_time_s);
    let _ = writeln!(out, "final_joints: {:?}", report.final_joints);
    let _ = writeln!(out, "instructions: {}", report.instructions);

    let mut fp = Fingerprint::new();
    for s in &report.trajectory {
        fp.number(s.t);
        for j in s.joints {
            fp.number(j);
        }
    }
    let _ = writeln!(
        out,
        "trajectory: {} samples, fingerprint {:016x}",
        report.trajectory.len(),
        fp.value()
    );
    trace_summary(&mut out, report.trajectory.iter().map(|s| s.joints));
    let mut fp = Fingerprint::new();
    for s in &report.tcp_trace {
        fp.number(s.t);
        for v in s.pos.to_array() {
            fp.number(v);
        }
    }
    let _ = writeln!(
        out,
        "tcp_trace: {} samples, fingerprint {:016x}",
        report.tcp_trace.len(),
        fp.value()
    );
    trace_summary(&mut out, report.tcp_trace.iter().map(|s| s.pos.to_array()));

    let _ = writeln!(out, "marks: {}", report.marks.len());
    for m in &report.marks {
        let _ = writeln!(
            out,
            "  {:?} to {:?} (at {}..{})",
            m.t_start, m.t_end, m.span.start, m.span.end
        );
    }
    let _ = writeln!(out, "closest: {}", report.closest.len());
    for c in &report.closest {
        let _ = writeln!(
            out,
            "  {} {} (at {}..{}): wrist {:?}, shoulder {:?}, elbow {:?}",
            c.label,
            one_line(&c.target),
            c.span.start,
            c.span.end,
            c.wrist,
            c.shoulder,
            c.elbow
        );
    }
    let _ = writeln!(out, "io_trace: {}", report.io_trace.len());
    for e in &report.io_trace {
        let _ = writeln!(
            out,
            "  {:?} {} = {:?} ({})",
            e.t,
            one_line(&e.name),
            e.value,
            if e.simulated { "simulated" } else { "program" }
        );
    }
    let _ = writeln!(out, "log: {}", report.log.len());
    for line in &report.log {
        let _ = writeln!(out, "  {}", one_line(line));
    }
    out
}

/// The summary of a sampled trace, three lines under its fingerprint: per
/// axis (or coordinate) the lowest and the highest value over the samples
/// and how far it went (the sum of its steps from sample to sample).
/// These hardly move when a run takes a last bit longer or has one sample
/// more, which is why another machine can be held to them. A trace
/// without samples has no summary.
fn trace_summary<const N: usize>(out: &mut String, samples: impl Iterator<Item = [f64; N]>) {
    let mut lowest = [f64::INFINITY; N];
    let mut highest = [f64::NEG_INFINITY; N];
    let mut travel = [0.0; N];
    let mut before: Option<[f64; N]> = None;
    for sample in samples {
        for i in 0..N {
            lowest[i] = lowest[i].min(sample[i]);
            highest[i] = highest[i].max(sample[i]);
            if let Some(before) = before {
                travel[i] += (sample[i] - before[i]).abs();
            }
        }
        before = Some(sample);
    }
    if before.is_none() {
        return;
    }
    let _ = writeln!(out, "  lowest: {lowest:?}");
    let _ = writeln!(out, "  highest: {highest:?}");
    let _ = writeln!(out, "  travel: {travel:?}");
}

/// Text that may hold line breaks (a string a program printed), on one
/// line.
fn one_line(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

// ---- Two reports of one test run -------------------------------------------

/// Fail unless two reports are the same in every field, bit for bit.
/// `what` says which two runs are compared. Both come from this test run,
/// so this holds on every machine.
pub fn assert_same_report(got: &RunReport, want: &RunReport, what: &str) {
    // The text holds every field; the two sampled traces are in it as
    // fingerprints, so they are compared sample by sample as well.
    if let Some(difference) = golden_difference(&report_text(want), &report_text(got)) {
        panic!("{what}: the reports differ: {difference}");
    }
    assert!(
        got.trajectory == want.trajectory,
        "{what}: the trajectories differ"
    );
    assert!(
        got.tcp_trace == want.tcp_trace,
        "{what}: the TCP traces differ"
    );
}

// ---- The runs of the unit tests --------------------------------------------

/// Runs of unit tests that have no golden text, as (test, run); run 0
/// stands for every run of the test. The tests themselves run and assert
/// as always. An entry is for a run whose numbers another package is
/// changing on purpose at the same time; it names that package, and it
/// goes, with the test's file blessed, once that change has landed.
///
/// None at present. Two runs with a zoned point where the path of linear
/// moves turns by more than 150 degrees stood here while the planner's
/// treatment of such a corner was changed (plan package M3-c10); they are
/// pinned since 2026-12-24.
const NOT_PINNED: &[(&str, usize)] = &[];

fn not_pinned(test: &str, run: usize) -> bool {
    NOT_PINNED
        .iter()
        .any(|(t, r)| *t == test && (*r == 0 || *r == run))
}

/// The header of the `n`th report of a unit test's golden file.
fn run_header(n: usize) -> String {
    format!("== run {n} ==")
}

/// The reports one unit test has produced so far, and its golden file.
struct UnitRuns {
    test: String,
    path: PathBuf,
    /// The golden file's reports by run number (empty when blessing).
    want: BTreeMap<usize, String>,
    /// The text of the reports produced so far (blessing only).
    produced: String,
    count: usize,
}

thread_local! {
    static UNIT_RUNS: RefCell<Option<UnitRuns>> = const { RefCell::new(None) };
}

/// The name of the test this thread runs: the test harness names each
/// test's thread after the test (`exec::tests::a_test`). `None` on a
/// thread a test spawned itself, and on the main thread.
pub fn current_test() -> Option<String> {
    let thread = std::thread::current();
    let name = thread.name()?;
    let (_, test) = name.rsplit_once("::")?;
    Some(test.to_owned())
}

/// Pin one report of a unit test: the `n`th report the running test
/// produces is compared with the `n`th of `tests/golden/exec/<test>.txt`
/// (or written there when blessing). Reports produced on a thread that is
/// not a test's own are not pinned: they have no name to file them under.
///
/// A report the file does not have fails the test. A report of the file
/// that the test does not make (any more) cannot fail it here, where
/// nothing knows that the test is over: that is
/// [`assert_every_golden_run_is_made`]'s to find.
pub fn check_unit_run(report: &RunReport) {
    let Some(test) = current_test() else {
        return;
    };
    UNIT_RUNS.with_borrow_mut(|slot| {
        let runs = slot.get_or_insert_with(|| UnitRuns {
            path: golden_dir().join("exec").join(format!("{test}.txt")),
            test,
            want: BTreeMap::new(),
            produced: String::new(),
            count: 0,
        });
        runs.count += 1;
        let n = runs.count;
        note_run_made(&runs.test, n);
        if not_pinned(&runs.test, n) {
            return;
        }
        let text = report_text(report);
        if blessing() {
            ready_to_bless();
            let _ = writeln!(runs.produced, "{}", run_header(n));
            runs.produced.push_str(&text);
            write_golden(&runs.path, &runs.produced);
            return;
        }
        if runs.want.is_empty() {
            runs.want = split_runs(&read_golden(&runs.path));
        }
        let Some(want) = runs.want.get(&n) else {
            panic!(
                "{}: the test produced report {n}, which the golden file does not have\n(rerun \
                 with OPENSTATION_BLESS=1 after a deliberate change)",
                runs.path.display()
            );
        };
        let name = format!("exec/{}#{n}", runs.test);
        if let Some(difference) = held_difference(&name, want, &text) {
            panic!("{}, run {n}: {difference}", runs.path.display());
        }
    });
}

/// The reports of a unit test's golden file by run number, without their
/// headers.
fn split_runs(text: &str) -> BTreeMap<usize, String> {
    let mut runs = BTreeMap::new();
    let mut current = None;
    for line in text.lines() {
        let header = line
            .strip_prefix("== run ")
            .and_then(|rest| rest.strip_suffix(" =="))
            .and_then(|n| n.parse::<usize>().ok());
        if let Some(n) = header {
            current = Some(n);
            runs.insert(n, String::new());
        } else if let Some(run) = current.and_then(|n| runs.get_mut(&n)) {
            run.push_str(line);
            run.push('\n');
        }
    }
    runs
}

/// The environment variable of a counting run
/// ([`assert_every_golden_run_is_made`]): the file the run numbers go to.
const RUNS_MADE_FILE: &str = "OPENSTATION_GOLDEN_RUNS_MADE";

/// In a counting run: note that `test` has made its `n`th run, as one
/// line appended to the counting file.
fn note_run_made(test: &str, n: usize) {
    let Some(path) = std::env::var_os(RUNS_MADE_FILE) else {
        return;
    };
    let line = format!("{test} {n}\n");
    let noted = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| file.write_all(line.as_bytes()));
    if let Err(e) = noted {
        panic!("{}: cannot note a run: {e}", Path::new(&path).display());
    }
}

/// Fail unless every unit test makes every run its golden file holds.
///
/// [`check_unit_run`] compares the runs a test makes. A test that stopped
/// making one of its later runs would still pass, and that run of its
/// file would pin nothing. Whether a test has made all its runs is known
/// only when the test is over, and the test harness has no place for a
/// check then. So this runs the unit tests once more in a process of
/// their own (this test program again: the tests whose names contain
/// `filter`, without `this_test`, the test that calls this), has every
/// run noted in a file, and compares the notes with the golden files when
/// that process has ended.
///
/// A test that fails in the counting run is left out here: it fails on
/// its own. A golden file whose test did not run at all is reported, and
/// so is one whose test is left out with `#[ignore]`: its file would pin
/// nothing. Nothing is checked while blessing.
pub fn assert_every_golden_run_is_made(filter: &str, this_test: &str) {
    if std::env::var_os(RUNS_MADE_FILE).is_some() || blessing() {
        return;
    }
    let notes = std::env::temp_dir().join(format!(
        "openstation-golden-runs-{}.txt",
        std::process::id()
    ));
    // A file an earlier process with this number left behind.
    let _ = fs::remove_file(&notes);
    let program = std::env::current_exe()
        .unwrap_or_else(|e| panic!("this test program does not know its own file: {e}"));
    let output = std::process::Command::new(&program)
        .arg(filter)
        .args(["--skip", this_test])
        .env(RUNS_MADE_FILE, &notes)
        // The first run of the tests has noted the deviations already.
        .env_remove(DEVIATIONS_FILE)
        .output()
        .unwrap_or_else(|e| panic!("{}: cannot run the tests once more: {e}", program.display()));
    // No file: no test made a run.
    let made = runs_made(&fs::read_to_string(&notes).unwrap_or_default());
    let _ = fs::remove_file(&notes);
    let outcomes = test_outcomes(&String::from_utf8_lossy(&output.stdout));
    let problems = missing_runs(&golden_runs_of_unit_tests(), &made, &outcomes);
    assert!(
        problems.is_empty(),
        "runs of golden files that no test makes ({} tests in the counting run, which ended with \
         {}):\n  {}\n(a run a test no longer makes: take it out of the file by blessing that \
         test, and say why in the change)",
        outcomes.len(),
        output.status,
        problems.join("\n  ")
    );
}

/// The last run number in each golden file of the unit tests, by test.
fn golden_runs_of_unit_tests() -> BTreeMap<String, usize> {
    let dir = golden_dir().join("exec");
    let entries = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: cannot list the golden files: {e}", dir.display()));
    let mut wanted = BTreeMap::new();
    for entry in entries {
        let path = entry
            .unwrap_or_else(|e| panic!("{}: cannot list the golden files: {e}", dir.display()))
            .path();
        if path.extension().is_none_or(|ext| ext != "txt") {
            continue;
        }
        let Some(test) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let last = split_runs(&read_golden(&path))
            .keys()
            .next_back()
            .copied()
            .unwrap_or(0);
        wanted.insert(test.to_owned(), last);
    }
    wanted
}

/// The highest run number each test noted in a counting file (lines of
/// `<test> <n>`).
pub fn runs_made(notes: &str) -> BTreeMap<String, usize> {
    let mut made = BTreeMap::new();
    for line in notes.lines() {
        let Some((test, n)) = line.rsplit_once(' ') else {
            continue;
        };
        let Ok(n) = n.parse::<usize>() else {
            continue;
        };
        let highest = made.entry(test.to_owned()).or_insert(0);
        *highest = n.max(*highest);
    }
    made
}

/// The outcome of each test that ran in the output of a test program, by
/// the test's own name (the last part of its path): `true` for a test
/// that passed. The harness prints one line a test, `test <path> ... ok`.
/// A test the harness left out (`... ignored`) did not run and is not in
/// the result, so that its golden file is reported as one no test made.
pub fn test_outcomes(output: &str) -> BTreeMap<String, bool> {
    let mut outcomes = BTreeMap::new();
    for line in output.lines() {
        let Some((test, outcome)) = line
            .strip_prefix("test ")
            .and_then(|rest| rest.rsplit_once(" ... "))
        else {
            continue;
        };
        let outcome = outcome.trim();
        // `ignored` or `ignored, <reason>`.
        if outcome == "ignored" || outcome.starts_with("ignored,") {
            continue;
        }
        // `<path>` or `<path> - should panic`.
        let path = test.split(' ').next().unwrap_or(test);
        let name = path.rsplit_once("::").map_or(path, |(_, name)| name);
        outcomes.insert(name.to_owned(), outcome == "ok");
    }
    outcomes
}

/// The golden files whose runs were not all made, one line each. `wanted`
/// is the last run number of each test's file, `made` the highest run
/// number each test made, `outcomes` whether each test passed.
pub fn missing_runs(
    wanted: &BTreeMap<String, usize>,
    made: &BTreeMap<String, usize>,
    outcomes: &BTreeMap<String, bool>,
) -> Vec<String> {
    let mut problems = Vec::new();
    for (test, last) in wanted {
        match outcomes.get(test) {
            // A failing test says so itself, and may have stopped early.
            Some(false) => {}
            None => problems.push(format!(
                "{test}.txt: no test of that name ran (a test left out with #[ignore], or a \
                 golden file without its test?)"
            )),
            Some(true) => {
                let n = made.get(test).copied().unwrap_or(0);
                if n < *last {
                    problems.push(format!(
                        "{test}.txt: the test made {n} of the file's {last} run(s); nothing was \
                         compared with the rest"
                    ));
                }
            }
        }
    }
    problems
}
