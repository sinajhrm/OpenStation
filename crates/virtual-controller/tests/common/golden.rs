//! Golden files of run reports (docs/testing.md "Golden / regression
//! fixtures"; plan decision D18).
//!
//! A run report is written as text: the error, the cycle time and the
//! final joints printed so that they read back exactly, the marks, the
//! singularity minima, the I/O trace and the log in full, and the two
//! sampled traces as their length plus a fingerprint over every bit of
//! every sample. A report that differs from its golden file in any of
//! these fails the test, and the message names the first differing line.
//!
//! One source, two test crates: the unit tests of `src/exec.rs` include
//! this file with `#[path]`, the integration tests reach it through
//! `tests/common/mod.rs`. Both name the report type as `super::RunReport`.
//!
//! `OPENSTATION_BLESS=1` rewrites the files of the tests that run. The
//! files pin what the engine does; a difference after a change to the
//! engine is looked into before anything is blessed.
//!
//! The files hold for debug builds, the build `cargo test` makes. An
//! optimized build computes some motion a last bit differently (seen on
//! Windows x86-64: a move of 1.1006384771867426 s takes
//! 1.1006384771867428 s; the standard library leaves the precision of
//! `f64` functions such as `powi`, `sin` and `cos` unspecified, and the
//! motion code uses them), and near a singularity that bit grows into
//! the fifth digit of a move's time. So an optimized test run
//! (`cargo test --release`) compares nothing with the files, and does not
//! bless ([`pinned_build`]).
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

use super::RunReport;

/// `tests/golden` of this crate.
pub fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
}

/// Whether this run rewrites golden files instead of comparing with them.
pub fn blessing() -> bool {
    std::env::var_os("OPENSTATION_BLESS").is_some_and(|v| v == "1")
}

/// Whether this build is the kind the golden files were written by and
/// hold for: a debug build (see the module comment).
pub fn pinned_build() -> bool {
    cfg!(debug_assertions)
}

/// Refuse to write golden files from an optimized build.
fn bless_only_in_a_pinned_build() {
    assert!(
        pinned_build(),
        "the golden files hold for debug builds: bless with `cargo test`, not with `--release`"
    );
}

/// A 64-bit FNV-1a fingerprint, fed with the exact bits of the numbers.
struct Fingerprint(u64);

impl Fingerprint {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn number(&mut self, v: f64) {
        self.bytes(&v.to_bits().to_le_bytes());
    }
}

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
        fp.0
    );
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
        fp.0
    );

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

/// Text that may hold line breaks (a string a program printed), on one
/// line.
fn one_line(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

/// The first difference between a golden text and what a test produced, as
/// the message to fail with; `None` when they agree. Compared line by line,
/// so a checkout with other line endings still agrees.
pub fn golden_difference(want: &str, got: &str) -> Option<String> {
    let (mut want_lines, mut got_lines) = (want.lines(), got.lines());
    let mut n = 0;
    loop {
        n += 1;
        match (want_lines.next(), got_lines.next()) {
            (None, None) => return None,
            (Some(w), Some(g)) if w == g => {}
            (Some(w), Some(g)) => {
                return Some(format!(
                    "first difference at line {n}:\n  want: {w}\n  got:  {g}"
                ));
            }
            (Some(w), None) => {
                return Some(format!(
                    "the golden file has {} more line(s), from line {n}:\n  want: {w}\n  got:  \
                     (nothing)",
                    1 + want_lines.count()
                ));
            }
            (None, Some(g)) => {
                return Some(format!(
                    "the output has {} more line(s), from line {n}:\n  want: (nothing)\n  got:  \
                     {g}",
                    1 + got_lines.count()
                ));
            }
        }
    }
}

/// Fail unless two reports are the same in every field, bit for bit.
/// `what` says which two runs are compared.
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

/// Compare `text` with the golden file at `path`, or rewrite the file when
/// the run opts in with `OPENSTATION_BLESS=1` (docs/testing.md: regenerating
/// a fixture is an explicit choice for that run, and the change says why).
/// A difference fails the test and names the first differing line.
pub fn compare_or_bless(path: &Path, text: &str) {
    if blessing() {
        bless_only_in_a_pinned_build();
        write_golden(path, text);
        return;
    }
    if !pinned_build() {
        return;
    }
    let want = read_golden(path);
    if let Some(difference) = golden_difference(&want, text) {
        panic!(
            "{}: {difference}\n(the golden files pin what the engine does: look into the \
             difference first; OPENSTATION_BLESS=1 rewrites the file after a deliberate change)",
            path.display()
        );
    }
}

fn write_golden(path: &Path, text: &str) {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)
            .unwrap_or_else(|e| panic!("{}: cannot create the folder: {e}", dir.display()));
    }
    fs::write(path, text.replace("\r\n", "\n"))
        .unwrap_or_else(|e| panic!("{}: cannot write the golden file: {e}", path.display()));
}

fn read_golden(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| {
        panic!(
            "{}: cannot read the golden file: {e}\n(rerun with OPENSTATION_BLESS=1 to create it)",
            path.display()
        )
    })
}

/// Runs of unit tests that have no golden text, as (test, run); run 0
/// stands for every run of the test. The tests themselves run and assert
/// as always.
///
/// Both programs have a zoned point where the path of linear moves turns
/// by more than 150 degrees. How the path planner treats such a corner is
/// being changed (plan package M3-c10), so their numbers are not pinned
/// here. Pin them once that change has landed: remove the entry and bless
/// the test's file.
const NOT_PINNED: &[(&str, usize)] = &[
    // MoveL p1, z20 and straight back: a turn of 180 degrees.
    ("a_zone_on_a_straight_reversal_is_logged_as_a_stop", 0),
    // Its fourth program: MoveL pD, z50 and then MoveL pA, a turn of 153
    // degrees.
    ("movej_then_movel_corner_is_a_stop_point_with_a_note", 4),
];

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
            bless_only_in_a_pinned_build();
            let _ = writeln!(runs.produced, "{}", run_header(n));
            runs.produced.push_str(&text);
            write_golden(&runs.path, &runs.produced);
            return;
        }
        if !pinned_build() {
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
        if let Some(difference) = golden_difference(want, &text) {
            panic!(
                "{}, run {n}: {difference}\n(the golden files pin what the engine does: look \
                 into the difference first; OPENSTATION_BLESS=1 rewrites the file after a \
                 deliberate change)",
                runs.path.display()
            );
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
/// its own. A golden file whose test did not run at all is reported.
/// Nothing is checked while blessing or in a build the files do not hold
/// for.
pub fn assert_every_golden_run_is_made(filter: &str, this_test: &str) {
    if std::env::var_os(RUNS_MADE_FILE).is_some() || blessing() || !pinned_build() {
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

/// The outcome of each test in the output of a test program, by the
/// test's own name (the last part of its path): `true` for a test that
/// passed. The harness prints one line a test, `test <path> ... ok`.
pub fn test_outcomes(output: &str) -> BTreeMap<String, bool> {
    let mut outcomes = BTreeMap::new();
    for line in output.lines() {
        let Some((test, outcome)) = line
            .strip_prefix("test ")
            .and_then(|rest| rest.rsplit_once(" ... "))
        else {
            continue;
        };
        // `<path>` or `<path> - should panic`.
        let path = test.split(' ').next().unwrap_or(test);
        let name = path.rsplit_once("::").map_or(path, |(_, name)| name);
        outcomes.insert(name.to_owned(), outcome.trim() == "ok");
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
                "{test}.txt: no test of that name ran (a golden file without its test?)"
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
