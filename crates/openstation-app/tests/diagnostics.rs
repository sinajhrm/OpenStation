//! E2E SC-M0-03 (diagnostics and crash report): the diagnostics bundle,
//! and the crash reports as `crash.list`, `crash.show`, the MCP tool layer
//! and the bundle read them (the hook itself is in `crash_hook.rs`, its
//! own test binary).
//!
//! This is the one test binary that installs the process's logger (in
//! memory: no log file), so the bundle's tail holds what the run logged.
//! The diagnostics folder is a scratch folder and the AI settings have a
//! key store of their own: nothing of this computer's settings, logs or
//! credential store is read or written.
//!
//! Its tests share that logger, so they run one at a time ([`turn`]): the
//! newest lines of the log are then the running test's own.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::secrets::MemoryStore;
use openstation_app::api::{self, Call, Ctx};
use openstation_app::assistant::AiSettings;
use openstation_app::diag::{self, DiagDirs};
use openstation_app::hook::AppAutomation;
use openstation_app::settings::Settings;
use openstation_app::state::AppState;
use openstation_app::ui::Startup;
use openstation_app::ui::testkit::Headless;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
// REL-c3b's Cancel step.
use std::sync::atomic::Ordering::SeqCst;

/// One test of this binary at a time (they share the process's logger).
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every line the logger holds, oldest first.
fn log_lines() -> Vec<String> {
    diag::log::LOGGER.tail(diag::log::RING_LINES)
}

/// The bundle as `diagnostics.save` writes it, without names and with.
fn saved_bundles(
    app: &mut AppAutomation,
    settings: &mut Settings,
    dir: &std::path::Path,
) -> (String, String) {
    let plain = dir.join("typed.txt");
    let named = dir.join("typed-named.txt");
    run(
        app,
        settings,
        &format!("diagnostics.save path=\"{}\"", plain.display()),
    )
    .unwrap();
    run(
        app,
        settings,
        &format!("diagnostics.save path=\"{}\" names=true", named.display()),
    )
    .unwrap();
    (
        std::fs::read_to_string(&plain).unwrap(),
        std::fs::read_to_string(&named).unwrap(),
    )
}

/// A fresh, empty folder for this test.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openstation-diagnostics-{test}-{}-{}",
        std::process::id(),
        mcp::random_hex()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(
    app: &mut AppAutomation,
    settings: &mut Settings,
    line: &str,
) -> Result<api::Outcome, api::ApiError> {
    let mut ctx = Ctx {
        app,
        settings: Some(settings),
    };
    api::run(&mut ctx, &Call::parse(line).unwrap())
}

/// The home folder as the redaction reads it (the variable only; no
/// folder of the user is opened).
fn home() -> Option<String> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var(var)
        .ok()
        .map(|h| h.trim_end_matches(['/', '\\']).to_owned())
        .filter(|h| h.chars().count() >= 4)
}

#[test]
fn sc_m0_03_diagnostics_bundle_is_complete_and_redacted() {
    // GIVEN the demo station, a simulation run and an engine call that
    // carries a key; the run's logger in memory, every call logged.
    let _turn = turn();
    let file = diag::log::init(None, log::LevelFilter::Debug).unwrap();
    assert_eq!(file, None, "memory only: no log file");
    let dir = scratch("sc");
    let mut app = AppAutomation::new(AppState::demo());
    app.diag = Some(DiagDirs::new(dir.clone()));
    let mut settings = Settings::in_memory();
    settings.ai = AiSettings::with_store(None, Arc::new(MemoryStore::default()));
    run(&mut app, &mut settings, "simulate").unwrap();
    let e = run(
        &mut app,
        &mut settings,
        "ai.key provider=nobody key=sk-planted-123",
    )
    .unwrap_err();
    assert!(!e.message.contains("sk-planted-123"), "{}", e.message);
    // Status lines as the window writes them: the home folder, a path
    // outside every known folder, a target's coordinates.
    let home = home();
    if let Some(h) = &home {
        log::warn!(target: "status", "Cannot open {h}/Documents/cell.ostation");
    }
    log::warn!(target: "status", r"Cannot open Z:\Robots\Customer Q\far.ostation: not found");
    log::info!(target: "status", "Created target Target_10 at (86420.975, 300.000, 500.000) mm.");

    // WHEN diagnostics and diagnostics.save (without names, and with).
    let shown = run(&mut app, &mut settings, "diagnostics").unwrap();
    let path = dir.join("d.txt");
    run(
        &mut app,
        &mut settings,
        &format!("diagnostics.save path=\"{}\"", path.display()),
    )
    .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let named_path = dir.join("named.txt");
    run(
        &mut app,
        &mut settings,
        &format!(
            "diagnostics.save path=\"{}\" names=true",
            named_path.display()
        ),
    )
    .unwrap();
    let named = std::fs::read_to_string(&named_path).unwrap();

    // THEN the file holds the version line, the robot and the counts, the
    // simulation line and the last log lines ...
    let lines: Vec<&str> = text.lines().collect();
    let robot = app.state.robot.as_ref().unwrap().model.name.clone();
    for want in [
        "OpenStation diagnostics",
        diag::version_line().as_str(),
        format!("robot: {robot}").as_str(),
        "what: the built-in demo station",
        "[log of this run]",
    ] {
        assert!(lines.contains(&want), "missing {want:?} in\n{text}");
    }
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("station: 2 parts, 1 work objects, 4 targets, 1 paths, ")),
        "{text}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("last simulation: ok, ")),
        "{text}"
    );
    // The run's start and end (its routine left out without names), the
    // call by its outline, its failure; its details and the status bar's
    // lines left out.
    for want in [
        "INFO  sim: run of ‹…› started",
        "INFO  sim: run of ‹…› ended: ok, ",
        "DEBUG api: ai.key (provider, key)",
        "WARN  api: ai.key (provider, key) failed",
        "WARN  api.detail: (left out: names=true shows it)",
        "WARN  status: (left out: names=true shows it)",
    ] {
        assert!(
            lines.iter().any(|l| l.contains(want)),
            "missing {want:?} in\n{text}"
        );
    }
    // With names=true: the routine, the call masked with why it failed,
    // the status bar's lines with base names and no coordinates.
    for want in [
        "INFO  sim: run of ‹main› ended: ok, ",
        "WARN  api.detail: ai.key provider=nobody key=•••• failed: ",
        "WARN  status: Cannot open far.ostation: not found",
        "INFO  status: Created target Target_10 at (#, #, #) mm.",
    ] {
        assert!(named.contains(want), "missing {want:?} in\n{named}");
    }
    // The bundle shown is the same text (made a moment earlier).
    assert_eq!(
        shown.rows.first().map(String::as_str),
        Some("OpenStation diagnostics")
    );
    assert!(shown.rows.iter().any(|r| r == &diag::version_line()));

    // ... AND neither holds the home folder, the planted key, a folder
    // outside the known ones or a coordinate.
    for t in [&text, &named] {
        assert!(!t.contains("sk-planted-123"), "{t}");
        for leak in ["Robots", "Customer", "Z:", "86420"] {
            assert!(!t.contains(leak), "{leak} in\n{t}");
        }
        if let Some(h) = &home {
            assert!(!t.contains(h.as_str()), "the home folder in\n{t}");
        }
        assert!(!t.contains(&dir.display().to_string()), "{t}");
    }
    assert!(!text.contains("Target_10"), "{text}");
    if home.is_some() {
        assert!(
            named.contains("WARN  status: Cannot open ~/…/cell.ostation"),
            "{named}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A line in the log that later lines can be told from ([`lines_since`]).
fn mark(word: &str) -> String {
    let mark = format!("test mark {word}");
    log::info!(target: "openstation", "{mark}");
    mark
}

/// The log's lines written after the last `mark`.
fn lines_since(mark: &str) -> Vec<String> {
    let all = log_lines();
    let from = all
        .iter()
        .rposition(|l| l.contains(mark))
        .map_or(0, |i| i + 1);
    all[from..].to_vec()
}

/// A word typed where a command's or an argument's name belongs (a key
/// pasted alone, a key with `key=` forgotten, a number, a part's name) is
/// written nowhere: its refusal quotes it for the person who typed it, the
/// log keeps the outline of what the engine knows, and no bundle holds it,
/// with names or without. The key here was never stored, so nothing has
/// registered it: only what the lines are made of keeps it out.
#[test]
fn a_word_typed_where_a_name_belongs_is_in_no_log_line_and_no_bundle() {
    let _turn = turn();
    diag::log::init(None, log::LevelFilter::Debug).unwrap();
    let dir = scratch("typed");
    let mut app = AppAutomation::new(AppState::demo());
    app.diag = Some(DiagDirs::new(dir.clone()));
    let mut settings = Settings::in_memory();
    settings.ai = AiSettings::with_store(None, Arc::new(MemoryStore::default()));
    let pasted = "sk-typed-0f1e2d3c4b5a69788796";
    let typed = [pasted, "Typed_Cell_Q", "86421"];
    let start = mark("typed words");

    // WHEN lines with such a word are run.
    for line in [
        pasted.to_owned(),
        format!("ai.key provider=nobody {pasted}"),
        format!("collision.check {pasted}=pose"),
        "target.create Typed_Cell_Q 86421.5".to_owned(),
    ] {
        let e = run(&mut app, &mut settings, &line).unwrap_err();
        assert!(
            typed.iter().any(|t| e.message.contains(t)),
            "the refusal names the word: {}",
            e.message
        );
    }
    // A refusal in the engine's own words (a value is missing) is a call
    // made of known words: its details are kept, as before.
    run(&mut app, &mut settings, "ai.key").unwrap_err();
    let (text, named) = saved_bundles(&mut app, &mut settings, &dir);

    // THEN no line of the log and neither bundle holds a typed word ...
    let lines = log_lines();
    for t in typed {
        assert!(
            !lines.iter().any(|l| l.contains(t)),
            "{t} in the log:\n{}",
            lines.join("\n")
        );
        assert!(!text.contains(t), "{t} in\n{text}");
        assert!(!named.contains(t), "{t} in\n{named}");
    }
    // ... AND the log keeps what the engine knows of each call.
    let since = lines_since(&start);
    for want in [
        "DEBUG api: (unknown command)",
        "WARN  api: (unknown command) failed",
        "WARN  api: ai.key (provider, ?) failed",
        "WARN  api: collision.check (?) failed",
        "WARN  api: target.create (?, ?) failed",
        "WARN  api: ai.key failed",
    ] {
        assert!(
            since.iter().any(|l| l.ends_with(want)),
            "missing {want:?} in\n{}",
            since.join("\n")
        );
        assert!(
            text.lines().any(|l| l.ends_with(want)),
            "missing {want:?} in\n{text}"
        );
    }
    for want in [
        format!(
            "WARN  api.detail: ai.key (provider, ?) {}",
            api::REFUSED_WORD
        ),
        format!("WARN  api.detail: (unknown command) {}", api::REFUSED_WORD),
        "WARN  api.detail: ai.key failed: ai.key needs provider=".to_owned(),
    ] {
        assert!(named.contains(&want), "missing {want:?} in\n{named}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The same in the window, with the demo station and with a backup open:
/// the status bar shows the refusal with the typed word, the run's log
/// keeps a fixed sentence in its place, and a command that would run in
/// the background on a backup is refused at once (no task is named after
/// what was typed). The window's own paths (a collision check planned on
/// the window's thread, Python's install asked first, an extension run in
/// the background) write the engine's
/// log lines, and give the engine's refusals first.
#[test]
fn the_window_logs_its_own_paths_and_keeps_typed_words_out_for_every_source() {
    use openstation_app::i18n::{WorkText as W, tw};
    let _turn = turn();
    diag::log::init(None, log::LevelFilter::Debug).unwrap();
    let dir = scratch("typed-window");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let pasted = "sk-window-7a6b5c4d3e2f10918273";
    for with_backup in [false, true] {
        let what = if with_backup { "backup" } else { "station" };
        let mut h = Headless::new(Startup::default());
        h.frames(3);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            h.frames(2);
            assert!(h.app.automation.state.cell.is_some());
        }
        let start = mark(what);

        // WHEN lines with a typed word where a name belongs are typed.
        for line in [
            pasted.to_owned(),
            format!("ai.key provider=nobody {pasted}"),
            // With a backup open this command runs in the background.
            format!("target.delete {pasted}"),
            format!("collision.check {pasted}=pose"),
        ] {
            h.type_line_without_waiting(&line);
            // THEN each is refused at once, in the status bar, with the
            // word (the person who typed it sees what was wrong) ...
            assert!(
                h.status().contains(pasted),
                "{what}: {line}: {}",
                h.status()
            );
            h.frames(2);
            assert!(h.status().contains(pasted), "{what}: {}", h.status());
        }
        // ... AND no line of the log holds it; the status bar's line is a
        // fixed sentence there.
        let lines = log_lines();
        assert!(
            !lines.iter().any(|l| l.contains(pasted)),
            "{what}: the typed word in the log:\n{}",
            lines.join("\n")
        );
        let since = lines_since(&start);
        let fixed = format!("WARN  status: a typed line {}", api::REFUSED_WORD);
        for want in [
            "WARN  api: (unknown command) failed",
            "WARN  api: ai.key (provider, ?) failed",
            "WARN  api: target.delete (?) failed",
            "WARN  api: collision.check (?) failed",
            fixed.as_str(),
        ] {
            assert!(
                since.iter().any(|l| l.ends_with(want)),
                "{what}: missing {want:?} in\n{}",
                since.join("\n")
            );
        }
        assert!(
            !since.iter().any(|l| l.contains(" task: ")),
            "{what}: a task was started:\n{}",
            since.join("\n")
        );

        // WHEN a collision check is asked for with nothing run, THEN the
        // window refuses it in its own words and the log has the engine's
        // lines for it, the details with the reason.
        let start = mark("collision");
        h.type_line_without_waiting("collision.check");
        assert_eq!(h.status(), tw(W::CollisionNeedsRun), "{what}");
        h.frames(2);
        let since = lines_since(&start);
        for want in [
            "DEBUG api: collision.check".to_owned(),
            "WARN  api: collision.check failed".to_owned(),
            format!(
                "WARN  api.detail: collision.check failed: {}",
                tw(W::CollisionNeedsRun)
            ),
        ] {
            assert!(
                since.iter().any(|l| l.ends_with(&want)),
                "{what}: missing {want:?} in\n{}",
                since.join("\n")
            );
        }
        // A misspelt argument gets the engine's refusal, before the
        // window's own (nothing is run yet here either).
        h.type_line_without_waiting("collision.check wht=pose");
        assert_eq!(
            h.status(),
            "collision.check has no argument wht= (it takes what, clearance, tip, bodies)",
            "{what}"
        );
        h.frames(2);
        // A check that starts and ends well: its call, no failure.
        let start = mark("pose");
        h.type_line("collision.check what=pose");
        let since = lines_since(&start);
        assert!(
            since
                .iter()
                .any(|l| l.ends_with("DEBUG api: collision.check (what)")),
            "{what}:\n{}",
            since.join("\n")
        );
        assert!(
            !since.iter().any(|l| l.contains("failed")),
            "{what}:\n{}",
            since.join("\n")
        );

        // WHEN Python's install is asked for with the Developer section
        // off, THEN the engine's refusal, and the engine's lines for it.
        let start = mark("python");
        let e = h.run("ext.python action=install yes=true").unwrap_err();
        assert_eq!(e.message, api::DEV_OFF, "{what}");
        h.frames(2);
        let since = lines_since(&start);
        for want in [
            "DEBUG api: ext.python (action, yes)".to_owned(),
            "WARN  api: ext.python (action, yes) failed".to_owned(),
            format!(
                "WARN  api.detail: ext.python action=install yes=true failed: {}",
                api::DEV_OFF
            ),
        ] {
            assert!(
                since.iter().any(|l| l.ends_with(&want)),
                "{what}: missing {want:?} in\n{}",
                since.join("\n")
            );
        }
        assert_eq!(
            since
                .iter()
                .filter(|l| l.contains(" api: ext.python"))
                .count(),
            2,
            "{what}: once started, once failed:\n{}",
            since.join("\n")
        );

        // WHEN a station backup command is typed (the window runs its file
        // work in the background), THEN the same: the engine's refusal of a
        // misspelt argument first, and the engine's lines for a call that
        // fails, once each.
        let start = mark("backup");
        h.type_line_without_waiting("backup.verify pth=nowhere.osbackup");
        assert_eq!(
            h.status(),
            "backup.verify has no argument pth= (it takes path)",
            "{what}"
        );
        h.frames(2);
        let missing = dir.join(format!("no-such-{what}.osbackup"));
        h.type_line(&format!("backup.verify path=\"{}\"", missing.display()));
        let since = lines_since(&start);
        for want in [
            "DEBUG api: backup.verify (?)",
            "WARN  api: backup.verify (?) failed",
            "DEBUG api: backup.verify (path)",
            "WARN  api: backup.verify (path) failed",
        ] {
            assert_eq!(
                since.iter().filter(|l| l.ends_with(want)).count(),
                1,
                "{what}: {want:?} once in\n{}",
                since.join("\n")
            );
        }

        // WHEN an extension run is typed (the window runs `ext.run` in the
        // background, M8-4a2-1), THEN the engine's refusal of a misspelt
        // argument first, and for a call the window refuses at its plan (the
        // Developer section is off) the engine's lines, once each, the
        // reason in the details; no task is started for either.
        let start = mark("extension");
        h.type_line_without_waiting("ext.run lin=x.demo.hello");
        assert_eq!(
            h.status(),
            "ext.run has no argument lin= (it takes line)",
            "{what}"
        );
        h.frames(2);
        h.type_line_without_waiting("ext.run line=x.demo.hello");
        assert_eq!(h.status(), api::DEV_OFF_RUN, "{what}");
        h.frames(2);
        let since = lines_since(&start);
        let detail = format!(
            "WARN  api.detail: ext.run line=x.demo.hello failed: {}",
            api::DEV_OFF_RUN
        );
        for want in [
            "DEBUG api: ext.run (?)",
            "WARN  api: ext.run (?) failed",
            "DEBUG api: ext.run (line)",
            "WARN  api: ext.run (line) failed",
            detail.as_str(),
        ] {
            assert_eq!(
                count_ending(&since, want),
                1,
                "{what}: {want:?} once in\n{}",
                since.join("\n")
            );
        }
        assert!(
            !since.iter().any(|l| l.contains(" task: ")),
            "{what}: a task was started:\n{}",
            since.join("\n")
        );

        // WHEN a key is kept, forgotten with its provider, and refused by
        // the store at its end (the window asks the key store in the
        // background, REL-c3b), THEN the engine's lines, once each, the
        // store's reason in the details, and the key in no line.
        let kept = format!("osk-diag-{what}-5d4c3b2a1f0e9d8c");
        let start = mark("keys");
        h.use_key_store(Arc::new(MemoryStore::default()));
        h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9")
            .unwrap();
        h.type_line(&format!("ai.key provider=anthropic key={kept}"));
        h.type_line("ai.provider.remove id=anthropic");
        h.use_key_store(Arc::new(LockedKeys));
        h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9")
            .unwrap();
        h.type_line(&format!("ai.key provider=anthropic key={kept}"));
        let since = lines_since(&start);
        for (want, times) in [
            ("DEBUG api: ai.key (provider, key)", 2),
            ("WARN  api: ai.key (provider, key) failed", 1),
            (
                "WARN  api.detail: ai.key provider=anthropic key=•••• failed: the key ring is locked",
                1,
            ),
            ("DEBUG api: ai.provider.remove (id)", 1),
        ] {
            assert_eq!(
                count_ending(&since, want),
                times,
                "{what}: {want:?} {times} times in\n{}",
                since.join("\n")
            );
        }
        assert!(
            !since
                .iter()
                .any(|l| l.contains("ai.provider.remove (id) failed")),
            "{what}:\n{}",
            since.join("\n")
        );
        // Each ran as a task of its own, named after the provider.
        assert_eq!(
            since
                .iter()
                .filter(|l| l.contains(" task: started: ") && l.contains("anthropic"))
                .count(),
            3,
            "{what}:\n{}",
            since.join("\n")
        );
        assert!(
            !log_lines().iter().any(|l| l.contains(&kept)),
            "{what}: the key in the log"
        );

        // WHEN a key is kept while a read of the key store still runs and
        // Cancel is pressed in the status bar before its turn (REL-c3b),
        // THEN the call's line and one failure line, the cancelled sentence
        // in the details, the store never asked to write, the key in no
        // line.
        let held = HeldReads::default();
        h.use_key_store(Arc::new(held.clone()));
        h.type_line("ai.provider.remove id=anthropic");
        h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9")
            .unwrap();
        let start = mark("key-cancel");
        held.0.hold.store(true, SeqCst);
        let reads = held.0.reads.load(SeqCst);
        h.prime_keys();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while held.0.reads.load(SeqCst) == reads && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(held.0.reads.load(SeqCst) > reads, "{what}: no read ran");
        let writes = held.0.writes.load(SeqCst);
        h.type_line_without_waiting(&format!("ai.key provider=anthropic key={kept}"));
        h.frames(3);
        assert!(h.click_text(tw(W::TaskCancel)), "{what}");
        assert!(h.settle(), "{what}: the cancelled task never ended");
        held.0.hold.store(false, SeqCst);
        h.frames(2);
        assert_eq!(
            held.0.writes.load(SeqCst),
            writes,
            "{what}: the store was asked"
        );
        let since = lines_since(&start);
        for want in [
            "DEBUG api: ai.key (provider, key)",
            "WARN  api: ai.key (provider, key) failed",
            "WARN  api.detail: ai.key provider=anthropic key=•••• failed: Keeping the key of anthropic: cancelled before the key store was asked; nothing changed",
        ] {
            assert_eq!(
                count_ending(&since, want),
                1,
                "{what}: {want:?} once in\n{}",
                since.join("\n")
            );
        }
        assert!(
            !log_lines().iter().any(|l| l.contains(&kept)),
            "{what}: the key in the log"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A key store whose reads wait while `hold` is set (at most 10 s each),
/// counting reads and writes: a read of the store still running when a
/// key is kept (REL-c3b's Cancel step).
#[derive(Clone, Default)]
struct HeldReads(Arc<HeldState>);

#[derive(Default)]
struct HeldState {
    store: MemoryStore,
    hold: std::sync::atomic::AtomicBool,
    reads: std::sync::atomic::AtomicUsize,
    writes: std::sync::atomic::AtomicUsize,
}

impl ai_core::secrets::SecretStore for HeldReads {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        self.0.reads.fetch_add(1, SeqCst);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while self.0.hold.load(SeqCst) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        self.0.store.get(name)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.0.writes.fetch_add(1, SeqCst);
        self.0.store.set(name, value)
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        self.0.writes.fetch_add(1, SeqCst);
        self.0.store.delete(name)
    }
}

/// A key store whose key ring is locked: every write fails (reads find
/// nothing).
struct LockedKeys;

impl ai_core::secrets::SecretStore for LockedKeys {
    fn get(&self, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        Err("the key ring is locked".to_owned())
    }
    fn delete(&self, _: &str) -> Result<(), String> {
        Err("the key ring is locked".to_owned())
    }
}

/// A provider whose models endpoint is not there (404): a reading of its
/// models list that fails at its end (M8-2a10). No network.
struct NoModels;

impl ai_core::http::Transport for NoModels {
    fn send(
        &self,
        _: &ai_core::http::HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        _: &std::sync::atomic::AtomicBool,
    ) -> Result<ai_core::http::HttpHead, ai_core::http::HttpError> {
        sink(br#"{"type":"error","error":{"type":"not_found_error","message":"not here"}}"#);
        Ok(ai_core::http::HttpHead {
            status: 404,
            headers: Vec::new(),
        })
    }
}

/// How many lines of `lines` end with `want`.
fn count_ending(lines: &[String], want: &str) -> usize {
    lines.iter().filter(|l| l.ends_with(want)).count()
}

/// The window's own branches of a command (open, a run of main, the
/// assistant's commands) give the engine's refusals first and write the
/// engine's log lines, each call once, with a station and with a backup
/// open; so does a menu's command refused while a backup edit runs.
#[test]
fn the_windows_own_branches_refuse_and_log_as_the_engine_does() {
    use openstation_app::i18n::{WorkText as W, tw};
    use openstation_app::ui::testkit::PathEntry;
    let _turn = turn();
    diag::log::init(None, log::LevelFilter::Debug).unwrap();
    let dir = scratch("own-branches");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let what = if with_backup { "backup" } else { "station" };
        let mut h = Headless::new(Startup::default());
        h.frames(3);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            h.frames(2);
            assert!(h.app.automation.state.cell.is_some());
        }
        let start = mark(&format!("own {what}"));
        // WHEN a run is typed with a misspelt argument: the engine's
        // sentence, and nothing runs.
        h.type_line_without_waiting("simulate colisions=false");
        assert!(
            h.status()
                .starts_with("simulate has no argument colisions= (it takes "),
            "{what}: {}",
            h.status()
        );
        assert!(h.app.automation.last_sim.is_none(), "{what}: it ran");
        h.frames(2);
        // A value that is not true or false: refused, and logged.
        h.type_line_without_waiting("simulate collisions=maybe");
        assert!(h.status().contains("collisions=maybe"), "{what}");
        h.frames(2);
        // The same for a run whose program may stop with an error (the
        // engine's run, as one at another speed): nothing runs.
        h.type_line_without_waiting("simulate allow_failure=maybe");
        assert!(h.status().contains("allow_failure=maybe"), "{what}");
        assert!(h.app.automation.last_sim.is_none(), "{what}: it ran");
        h.frames(2);
        // `open` with a misspelt argument: the engine's sentence.
        h.type_line_without_waiting("open pth=x");
        assert_eq!(
            h.status(),
            "open has no argument pth= (it takes path)",
            "{what}"
        );
        h.frames(2);
        // The assistant's question to a misspelt provider argument.
        h.type_line_without_waiting("ai.ask text=hello providr=B");
        assert!(
            h.status()
                .starts_with("ai.ask has no argument providr= (it takes "),
            "{what}: {}",
            h.status()
        );
        assert_ne!(h.status(), tw(W::AiOff), "{what}");
        h.frames(2);
        // A kept result of a chat that is not open: the window hands the
        // call to the engine, which refuses it (M8-2a6's branch).
        h.type_line_without_waiting("ai.result id=nochat handle=r1 path=result.txt");
        assert!(h.status().contains("chat"), "{what}: {}", h.status());
        h.frames(2);
        // A models list read in the background (M8-2a10): a misspelt
        // argument gets the engine's refusal first; a reading the provider
        // refuses at its end writes the engine's failure line, once.
        h.use_assistant_transport(Arc::new(NoModels));
        h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9 auth=none")
            .unwrap();
        h.run("ai.enable").unwrap();
        h.type_line_without_waiting("ai.models refrsh=true");
        assert!(
            h.status()
                .starts_with("ai.models has no argument refrsh= (it takes "),
            "{what}: {}",
            h.status()
        );
        h.frames(2);
        h.type_line_without_waiting("ai.models refresh=true");
        let mut frames = 0;
        while !h.status().starts_with("anthropic: ") && frames < 2000 {
            h.frames(1);
            frames += 1;
        }
        assert_eq!(h.status(), "anthropic: not here (HTTP 404)", "{what}");
        let since = lines_since(&start);
        for (want, n) in [
            ("DEBUG api: simulate (?)", 1),
            ("WARN  api: simulate (?) failed", 1),
            ("DEBUG api: simulate (collisions)", 1),
            ("WARN  api: simulate (collisions) failed", 1),
            ("DEBUG api: simulate (allow_failure)", 1),
            ("WARN  api: simulate (allow_failure) failed", 1),
            ("DEBUG api: open (?)", 1),
            ("WARN  api: open (?) failed", 1),
            ("DEBUG api: ai.ask (text, ?)", 1),
            ("WARN  api: ai.ask (text, ?) failed", 1),
            ("DEBUG api: ai.result (id, handle, path)", 1),
            ("WARN  api: ai.result (id, handle, path) failed", 1),
            ("DEBUG api: ai.models (?)", 1),
            ("WARN  api: ai.models (?) failed", 1),
            ("DEBUG api: ai.models (refresh)", 1),
            ("WARN  api: ai.models (refresh) failed", 1),
        ] {
            assert_eq!(
                count_ending(&since, want),
                n,
                "{what}: {want:?} in\n{}",
                since.join("\n")
            );
        }
        assert!(
            !since.iter().any(|l| l.contains(" task: ")),
            "{what}: a task was started:\n{}",
            since.join("\n")
        );

        // WHEN a run that writes its execution log is typed: the engine's
        // run, so the file is there when the call returns, and its log
        // lines once (a station's collision check follows in the
        // background, as after every run).
        let start = mark(&format!("log file {what}"));
        let log = dir.join(format!("{what}.log"));
        h.type_line_without_waiting(&format!("simulate log=\"{}\"", log.display()));
        assert!(
            h.status().contains("log written to"),
            "{what}: {}",
            h.status()
        );
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            h.app.automation.last_exec_log_text().unwrap(),
            "{what}"
        );
        assert!(h.settle());
        let since = lines_since(&start);
        for (want, n) in [
            ("DEBUG api: simulate (log)", 1),
            ("WARN  api: simulate (log) failed", 0),
        ] {
            assert_eq!(
                count_ending(&since, want),
                n,
                "{what}: {want:?} in\n{}",
                since.join("\n")
            );
        }

        // WHEN a menu's command comes while a backup edit runs, THEN it is
        // refused, and logged as the engine logs a refusal: once each.
        if with_backup {
            let start = mark("busy");
            h.type_line_without_waiting("path.reverse paths=Seam_1");
            assert!(
                h.task_running("path.reverse paths=Seam_1"),
                "{}",
                h.status()
            );
            h.choose_path_entry(&["Seam_1"], PathEntry::Reverse)
                .unwrap();
            let since = lines_since(&start);
            // The edit running and the menu's call: two calls, one refused.
            assert_eq!(
                count_ending(&since, "DEBUG api: path.reverse (paths)"),
                2,
                "{}",
                since.join("\n")
            );
            assert_eq!(
                count_ending(&since, "WARN  api: path.reverse (paths) failed"),
                1,
                "{}",
                since.join("\n")
            );
            // WHEN the backup changes on the window's thread while an edit
            // runs on its copy, THEN the edit's result is dropped, and that
            // is logged as a failure: once.
            assert!(h.settle());
            let start = mark("stale");
            h.type_line_without_waiting("path.reverse paths=Seam_1");
            assert!(
                h.task_running("path.reverse paths=Seam_1"),
                "{}",
                h.status()
            );
            // The revision moves (no frame runs between, so the edit cannot
            // have ended yet).
            h.app.automation.state.cell.as_mut().unwrap().revert_all();
            assert!(h.settle());
            let since = lines_since(&start);
            for want in [
                "DEBUG api: path.reverse (paths)",
                "WARN  api: path.reverse (paths) failed",
            ] {
                assert_eq!(
                    count_ending(&since, want),
                    1,
                    "{want:?} in\n{}",
                    since.join("\n")
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A key typed alone, then the reach card's Recheck: the status bar no
/// longer starts with the refusal, and no log line holds the key (the key
/// was never stored, so nothing has registered it with the redactor).
#[test]
fn the_reach_cards_recheck_keeps_a_typed_key_out_of_the_log() {
    use openstation_app::i18n::{WorkText as W, tw};
    let _turn = turn();
    diag::log::init(None, log::LevelFilter::Debug).unwrap();
    let pasted = "sk-recheck-5e4d3c2b1a0f9e8d7c6b";
    let mut h = Headless::new(Startup::default());
    // A tall window: the Run tab's cards whole.
    h.set_size(eframe::egui::vec2(1280.0, 4000.0));
    h.frames(3);
    // GIVEN the demo station with a target out of reach in its path, run:
    // the reach card shows and is not clean.
    h.run("target.create name=Far_Away at=9000,0,500").unwrap();
    h.run("path.add path=Path_10 target=Far_Away").unwrap();
    h.run("simulate").unwrap();
    assert!(h.settle());
    // WHEN the key is typed alone (refused, the status bar quotes it).
    h.type_line_without_waiting(pasted);
    assert!(h.status().contains(pasted), "{}", h.status());
    h.frames(2);
    // AND Recheck is clicked on the reach card.
    h.show_run_tab();
    h.frames(3);
    assert!(h.click_text(tw(W::ReachRecheck)), "{:#?}", h.texts());
    h.frames(2);
    // THEN the status line is the check's own ...
    assert!(!h.status().contains(pasted), "{}", h.status());
    // ... AND no log line holds the key.
    let lines = log_lines();
    assert!(
        !lines.iter().any(|l| l.contains(pasted)),
        "the typed key in the log:\n{}",
        lines.join("\n")
    );
}

/// `diagnostics.save` logs the file's name between the name marks: a
/// bundle made without names leaves it out, one with names shows it.
#[test]
fn the_saved_files_name_is_in_a_bundle_only_with_names() {
    let _turn = turn();
    diag::log::init(None, log::LevelFilter::Debug).unwrap();
    let dir = scratch("saved-name");
    let mut app = AppAutomation::new(AppState::demo());
    app.diag = Some(DiagDirs::new(dir.clone()));
    let mut settings = Settings::in_memory();
    settings.ai = AiSettings::with_store(None, Arc::new(MemoryStore::default()));
    // (Not a word the other tests of this file look for in their bundles:
    // they share the log.)
    let planted = "Planted_Filename_Q9";
    let file = dir.join(format!("{planted}.txt"));
    run(
        &mut app,
        &mut settings,
        &format!("diagnostics.save path=\"{}\"", file.display()),
    )
    .unwrap();
    let without = run(&mut app, &mut settings, "diagnostics")
        .unwrap()
        .rows
        .join("\n");
    assert!(!without.contains(planted), "{without}");
    assert!(without.contains("diagnostics saved (‹…›)"), "{without}");
    let with = run(&mut app, &mut settings, "diagnostics names=true")
        .unwrap()
        .rows
        .join("\n");
    assert!(with.contains(planted), "{with}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Simulate path in the window logs the run's start before its end, as
/// every other run of the window does.
#[test]
fn simulate_path_logs_its_start_before_its_end() {
    let _turn = turn();
    diag::log::init(None, log::LevelFilter::Debug).unwrap();
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    let start = mark("simulate path");
    h.type_line("sim.run_path");
    let since = lines_since(&start);
    let at = |word: &str| {
        since
            .iter()
            .position(|l| l.contains(" sim: run of ‹") && l.contains(word))
    };
    let started = at("› started");
    let ended = at("› ended: ");
    assert!(ended.is_some(), "no end:\n{}", since.join("\n"));
    assert!(
        started.is_some_and(|s| ended.is_some_and(|e| s < e)),
        "the start before the end:\n{}",
        since.join("\n")
    );
}

/// What a command shows: its message and rows.
fn shown(app: &mut AppAutomation, line: &str) -> (String, Vec<String>) {
    let mut ctx = Ctx {
        app,
        settings: None,
    };
    let o =
        api::run(&mut ctx, &Call::parse(line).unwrap()).unwrap_or_else(|e| panic!("{line}: {e}"));
    (o.message, o.rows)
}

/// The text an MCP client gets for a reading tool.
fn mcp_text(app: &mut AppAutomation, command: &str, args: serde_json::Value) -> String {
    use openstation_app::agent::{self, Env, Next};
    use openstation_app::settings::PermissionMode;
    let tc = mcp::session::ToolCall {
        name: agent::tool_name(command),
        arguments: args.as_object().cloned().unwrap_or_default(),
        answers: serde_json::Map::new(),
        can_ask: false,
        client: "test".to_owned(),
    };
    let env = Env {
        mode: PermissionMode::Ask,
        window: false,
    };
    // A read runs at once, without a question.
    let Next::Run { call, changes } = agent::call(app, &env, &tc) else {
        panic!("{command} is not run at once");
    };
    let result = agent::run_live(app, &call, &changes);
    assert!(!result.is_error, "{command}: {result:?}");
    serde_json::to_string(&result.content).unwrap()
}

#[test]
fn sc_m0_03_crash_reports_read_the_same_for_a_station_and_a_backup() {
    use openstation_app::diag::crash::{self, CrashInfo, PanicFacts};
    // GIVEN a diagnostics folder with a stop of the window (its message
    // holding a planted key and a folder of the home) and a task's panic.
    let _turn = turn();
    let dir = scratch("crash");
    let crashes = DiagDirs::new(dir.clone()).crashes();
    let planted = format!("osk-{}-crash-planted", mcp::random_hex());
    ai_core::secrets::Redactor::register(&planted);
    let home = home().unwrap_or_else(|| "/srv/people/someone".to_owned());
    let message = format!(
        "index out of bounds: the len is 3 but the index is 7 in {home}/Documents/cell.ostation \
         key={planted}"
    );
    let tail = vec![format!(
        "2026-12-23 04:26:39.000 WARN  status: opened {home}/x.ostation"
    )];
    let stop = PanicFacts {
        message: &message,
        location: "crates/openstation-app/src/ui.rs:12:5",
        thread: "main",
        backtrace: "   0: openstation_app::ui::frame",
        tail: &tail,
    };
    let task = PanicFacts {
        message: "a task stopped",
        thread: "<unnamed>",
        ..stop
    };
    let info = CrashInfo::of_this_build();
    crash::write_report(&crashes, &stop, &info, 1_798_000_000, 11).unwrap();
    crash::write_report(&crashes, &task, &info, 1_798_000_100, 11).unwrap();
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();

    let mut seen: Vec<(String, Vec<String>, String, Vec<String>)> = Vec::new();
    for with_backup in [false, true] {
        let mut app = AppAutomation::new(AppState::demo());
        app.diag = Some(DiagDirs::new(dir.clone()));
        if with_backup {
            shown(&mut app, &format!("open path=\"{}\"", backup.display()));
            assert!(app.state.cell.is_some());
        }
        // WHEN crash.list, crash.show and the bundle read them ...
        let (message, rows) = shown(&mut app, "crash.list");
        assert_eq!(rows.len(), 2, "{rows:#?}");
        assert!(
            rows[0].starts_with("crash-1798000100-11.txt  "),
            "{rows:#?}"
        );
        assert!(
            rows[1].starts_with("crash-1798000000-11.txt  2026-12-23 04:26:40 UTC  thread main  "),
            "{rows:#?}"
        );
        let (_, report) = shown(&mut app, "crash.show name=crash-1798000000-11.txt");
        let (_, bundle) = shown(&mut app, "diagnostics");
        let text = report.join("\n");
        // ... THEN the report holds what happened,
        for want in [
            "thread: main",
            "place: crates/openstation-app/src/ui.rs:12:5",
            "   0: openstation_app::ui::frame",
        ] {
            assert!(
                report.iter().any(|l| l == want),
                "missing {want:?} in\n{text}"
            );
        }
        // AND no key, no folder of the home: base names only.
        assert!(!text.contains(&planted), "{text}");
        assert!(!text.contains(&home), "{text}");
        assert!(text.contains("cell.ostation key=••••"), "{text}");
        // The home folder is `~` (one name below it stays), any other
        // folder is cut to the base name.
        assert!(
            text.contains("status: opened ~/x.ostation")
                || text.contains("status: opened x.ostation"),
            "{text}"
        );
        // The bundle names the newest report's thread, first line and
        // place (numbers as #) and how many stopped OpenStation.
        let b = bundle.join("\n");
        assert!(
            b.contains("\n2 report(s), the newest written 2026-12-23 04:28:20.000 UTC\n"),
            "{b}"
        );
        assert!(
            b.contains("\nnewest: thread <unnamed>, a task stopped (at crates/openstation-app/src/ui.rs:12:5); OpenStation went on\n"),
            "{b}"
        );
        assert!(b.contains("\n1 of them stopped OpenStation"), "{b}");
        assert!(!b.contains(&planted), "{b}");
        // An AI client reads the same through the MCP tool layer.
        let listed = mcp_text(&mut app, "crash.list", serde_json::json!({}));
        assert!(listed.contains("crash-1798000000-11.txt"), "{listed}");
        let via_mcp = mcp_text(
            &mut app,
            "crash.show",
            serde_json::json!({"name": "crash-1798000000-11.txt"}),
        );
        assert!(via_mcp.contains("thread: main"), "{via_mcp}");
        assert!(!via_mcp.contains(&planted), "{via_mcp}");
        // A path is refused.
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        let e = api::run(
            &mut ctx,
            &Call::parse("crash.show name=../settings.txt").unwrap(),
        )
        .unwrap_err();
        assert!(e.message.contains("not a path"), "{}", e.message);
        let crash_section: Vec<String> = bundle
            .iter()
            .skip_while(|l| *l != "[crash reports]")
            .take_while(|l| !l.is_empty())
            .cloned()
            .collect();
        seen.push((message, rows, text, crash_section));
    }
    // The same with a station and with an opened backup.
    assert_eq!(seen[0], seen[1]);
    let _ = std::fs::remove_dir_all(&dir);
}
