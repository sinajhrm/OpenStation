//! E2E SC-M0-03 (diagnostics and crash report): the diagnostics half.
//!
//! This is the one test binary that installs the process's logger (in
//! memory: no log file), so the bundle's tail holds what the run logged.
//! The diagnostics folder is a scratch folder and the AI settings have a
//! key store of their own: nothing of this computer's settings, logs or
//! credential store is read or written.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::secrets::MemoryStore;
use openstation_app::api::{self, Call, Ctx};
use openstation_app::assistant::AiSettings;
use openstation_app::diag::{self, DiagDirs};
use openstation_app::hook::AppAutomation;
use openstation_app::settings::Settings;
use openstation_app::state::AppState;
use std::path::PathBuf;
use std::sync::Arc;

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
