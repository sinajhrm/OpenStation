//! The crash hook as `main` installs it (E2E SC-M0-03, the crash-report
//! half), with the terminal attach `main` puts around it (REL-b1a). The
//! hook is global to the process, so it lives in this test binary of its
//! own: no other test binary has it.
//!
//! The reports go to a scratch folder: nothing of this computer's settings
//! or crash folder is read or written. The tests take turns (one lock), so
//! one test's held log lock never meets another's panic.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use openstation_app::diag::crash::{self, CrashInfo, PanicFacts};
use openstation_app::diag::log::LOGGER;
use openstation_app::diag::{self, DiagDirs};
use openstation_app::osconsole::{self, Attach};
use openstation_app::ui::Startup;
use openstation_app::ui::testkit::Headless;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Panics the hook that was there before the crash hook saw: the crash
/// hook must hand every panic on (the message on standard error, the
/// process's usual end).
static PREVIOUS_SAW: AtomicUsize = AtomicUsize::new(0);

/// Of those, the panics whose message came after the terminal attach
/// (`osconsole::attached` already set when the previous hook ran).
static PREVIOUS_SAW_ATTACHED: AtomicUsize = AtomicUsize::new(0);

/// The scratch folder of this test binary (its `crashes` folder holds the
/// hook's reports), with the hook installed into it once, after a counting
/// hook (which then calls the standard one) that it takes as its previous,
/// and the terminal attach around both, as `main` installs them.
fn root() -> &'static Path {
    static ROOT: OnceLock<PathBuf> = OnceLock::new();
    ROOT.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!(
            "openstation-crash-hook-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let standard = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |p| {
            PREVIOUS_SAW.fetch_add(1, Ordering::SeqCst);
            if osconsole::attached().is_some() {
                PREVIOUS_SAW_ATTACHED.fetch_add(1, Ordering::SeqCst);
            }
            standard(p);
        }));
        let installed = crash::install(
            Some(DiagDirs::new(dir.clone()).crashes()),
            CrashInfo::of_this_build(),
        );
        assert!(installed, "the hook was installed before");
        // A second install changes nothing (no report twice).
        assert!(!crash::install(
            Some(dir.join("elsewhere")),
            CrashInfo::of_this_build()
        ));
        // Right after the crash hook, as in `main` (REL-b1a).
        osconsole::attach_before_panic_message();
        dir
    })
}

fn crashes() -> PathBuf {
    DiagDirs::new(root().to_path_buf()).crashes()
}

/// One test at a time.
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The reports whose text holds `needle`: (file, text).
fn reports_holding(needle: &str) -> Vec<(String, String)> {
    crash::list(&crashes())
        .into_iter()
        .filter_map(|r| {
            let text = std::fs::read_to_string(crashes().join(&r.file)).ok()?;
            text.contains(needle).then_some((r.file, text))
        })
        .collect()
}

/// The lines of a report's section `[title]`, up to the next blank line.
fn section<'a>(text: &'a str, title: &str) -> Vec<&'a str> {
    text.lines()
        .skip_while(|l| *l != title)
        .skip(1)
        .take_while(|l| !l.is_empty())
        .collect()
}

/// Run `f` on a thread named `name`, which panics; wait at most 60 s for it
/// to end (a hook that waits on a lock never ends: the test fails).
fn panic_on_thread(name: &str, f: impl FnOnce() + Send + 'static) {
    let handle = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(f)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !handle.is_finished() {
        assert!(
            Instant::now() < deadline,
            "the panicking thread {name} did not end: the hook waits"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(handle.join().is_err(), "the thread {name} did not panic");
}

#[test]
fn a_panic_on_another_thread_writes_one_report() {
    let _turn = turn();
    let _ = root();
    let marker = format!("crash-hook-marker-{}", mcp::random_hex());
    // A line in the log before it: the report holds the log's tail.
    LOGGER.write_at(
        diag::now_ms(),
        log::Level::Info,
        "api",
        &format!("simulate before the {marker}"),
    );
    let message = format!("worker failed on purpose: {marker}");
    let m = message.clone();
    let saw_before = PREVIOUS_SAW.load(Ordering::SeqCst);
    panic_on_thread("worker", move || panic!("{m}"));
    // The hook that was there before got the panic too, once.
    assert_eq!(
        PREVIOUS_SAW.load(Ordering::SeqCst),
        saw_before + 1,
        "the crash hook did not hand the panic to the previous hook"
    );
    let found = reports_holding(&message);
    assert_eq!(found.len(), 1, "{found:?}");
    let (file, text) = &found[0];
    // The message, the place, the version, the thread and a backtrace.
    for want in [
        format!("\nmessage: {message}\n"),
        format!("\nversion: {}\n", diag::version_line()),
        "\nthread: worker\n".to_owned(),
    ] {
        assert!(text.contains(&want), "missing {want:?} in\n{text}");
    }
    let place = text
        .lines()
        .find_map(|l| l.strip_prefix("place: "))
        .unwrap_or_else(|| panic!("no place in\n{text}"));
    assert!(place.contains("crash_hook.rs:"), "{place}");
    let backtrace = section(text, "[backtrace]");
    assert!(
        backtrace.iter().any(|l| {
            let t = l.trim_start();
            t.split(':')
                .next()
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
        }),
        "no backtrace frame in\n{text}"
    );
    let tail = section(text, "[log, the last lines before it]");
    assert!(
        tail.iter()
            .any(|l| l.ends_with(&format!("INFO  api: simulate before the {marker}"))),
        "{tail:?}"
    );
    // Listed: not a stop of OpenStation.
    let listed = crash::list(&crashes());
    let r = listed.iter().find(|r| &r.file == file).unwrap();
    assert_eq!(r.thread, "worker");
    assert_eq!(r.first_line, message);
    assert!(!r.stopped_openstation());
    assert!(
        !crash::pending_stops(&crashes())
            .iter()
            .any(|p| &p.file == file)
    );
}

/// A panic's message (the hook before the crash hook stands for the
/// standard one that prints it) comes after the terminal attach `main`
/// puts around the hooks, so it reaches the terminal that started the
/// optimized Windows program, which has no console of its own (REL-b1a).
/// Nothing else in this test binary attaches.
#[test]
fn a_panic_attaches_the_terminal_before_its_message() {
    let _turn = turn();
    let _ = root();
    let saw_before = PREVIOUS_SAW.load(Ordering::SeqCst);
    let attached_before = PREVIOUS_SAW_ATTACHED.load(Ordering::SeqCst);
    panic_on_thread("attach", || panic!("a panic to check the terminal attach"));
    assert_eq!(PREVIOUS_SAW.load(Ordering::SeqCst), saw_before + 1);
    assert_eq!(
        PREVIOUS_SAW_ATTACHED.load(Ordering::SeqCst),
        attached_before + 1,
        "the panic's message came before the terminal attach"
    );
    // This process has standard output (cargo's pipe or a console), so the
    // attach left it alone.
    let want = if cfg!(windows) {
        Attach::AlreadyHasStdout
    } else {
        Attach::NotNeeded
    };
    assert_eq!(osconsole::attached(), Some(want));
}

#[test]
fn hook_survives_a_locked_log() {
    let _turn = turn();
    let _ = root();
    let marker = format!("locked-log-marker-{}", mcp::random_hex());
    LOGGER.write_at(diag::now_ms(), log::Level::Info, "api", "a line before");
    // This thread holds the log's lock while another thread panics, as a
    // thread inside the logger would: the hook must not wait for it.
    let held = LOGGER.hold_lines();
    let m = marker.clone();
    let handle = std::thread::Builder::new()
        .name("locked".to_owned())
        .spawn(move || panic!("panic while the log is held: {m}"))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !handle.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let waited = !handle.is_finished();
    // Let go first, so a hook that waits can end and this test fails
    // instead of hanging.
    drop(held);
    assert!(handle.join().is_err(), "the thread did not panic");
    assert!(!waited, "the hook waited for the log's lock");
    let found = reports_holding(&marker);
    assert_eq!(found.len(), 1, "{found:?}");
    let text = &found[0].1;
    assert!(text.contains("\nthread: locked\n"), "{text}");
    // The log's tail is left out, said so.
    assert_eq!(
        section(text, "[log, the last lines before it]"),
        ["(no lines: the log was busy or empty)"]
    );
}

#[test]
fn sc_m0_03_task_panics_are_reported_not_offered_as_stops() {
    let _turn = turn();
    let root = root().to_path_buf();
    // GIVEN the window with this binary's diagnostics folder.
    let mut h = Headless::new(Startup::default());
    h.offer_crash_reports(root.clone());
    h.frames(2);
    let label = format!("Panicking task {}", mcp::random_hex());
    // WHEN a background task panics ...
    h.spawn_panicking_task(&label);
    assert!(h.settle(), "the task did not end");
    h.frames(1);
    // ... THEN the window goes on and says that a report was saved,
    assert!(h.status().starts_with(&label), "{}", h.status());
    assert!(
        h.status().contains("A crash report was saved (crash.list"),
        "{}",
        h.status()
    );
    // a report exists, crash.list shows it with its thread,
    let found = reports_holding("crash test (a background task)");
    assert!(!found.is_empty(), "no report of the task");
    let listed = h.run("crash.list").unwrap();
    let row = listed
        .rows
        .iter()
        .find(|r| r.contains("crash test (a background task)"))
        .unwrap_or_else(|| panic!("{:#?}", listed.rows));
    assert!(row.contains("  thread <unnamed>  "), "{row}");
    // AND it is not offered as a stop: no card, not pending.
    let pending = h.run("crash.list pending=true").unwrap();
    assert!(
        !pending.rows.iter().any(|r| r.contains("a background task")),
        "{:#?}",
        pending.rows
    );
    h.offer_crash_reports(root.clone());
    assert!(!h.crash_card_open());
    // crash.show gives its text, through the engine as typed.
    let file = row.split("  ").next().unwrap();
    let shown = h.run(&format!("crash.show name={file}")).unwrap();
    assert!(
        shown.rows.iter().any(|r| r == "thread: <unnamed>"),
        "{:#?}",
        shown.rows
    );

    // WHEN a main-thread report written with write_report is in a folder,
    // THEN pending_stops returns it once, and not after mark_seen.
    let other = root.join("stops");
    let tail: Vec<String> = Vec::new();
    let facts = PanicFacts {
        message: "the window stopped",
        location: "crates/openstation-app/src/ui.rs:1:1",
        thread: "main",
        backtrace: "",
        tail: &tail,
    };
    let now_s = diag::now_ms() / 1000;
    let path = crash::write_report(&other, &facts, &CrashInfo::of_this_build(), now_s, 7).unwrap();
    let pending = crash::pending_stops(&other);
    assert_eq!(pending.len(), 1);
    assert_eq!(
        Some(pending[0].file.as_str()),
        path.file_name().and_then(|n| n.to_str())
    );
    crash::mark_seen(&other, now_s + 1).unwrap();
    assert!(crash::pending_stops(&other).is_empty());
    assert_eq!(crash::list(&other).len(), 1);
}
