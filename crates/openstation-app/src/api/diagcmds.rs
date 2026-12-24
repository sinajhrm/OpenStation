//! Diagnostics and the log (docs/decisions.md, package REL-a1):
//!
//! - `diagnostics names= lines=`: the diagnostics bundle as rows (works
//!   without a window);
//! - `diagnostics.save path= names= lines=`: the same text written to a
//!   file the user names (an AI client is always asked first: a `File`
//!   command);
//! - `log.level level=`: how much the log keeps, live, and in the
//!   preferences when there is a window;
//! - `log.folder`: the window shows the log folder in the system's file
//!   manager; everywhere else it names the folder (`<config>/logs`);
//! - `crash.list pending=`: the crash reports of this run's diagnostics
//!   folder (in `--script` / `--exec`, the settings folder's, read only:
//!   `AppAutomation::crash_folder`), newest first (docs/decisions.md,
//!   package REL-a2); with
//!   `pending=true` only those the next start offers (OpenStation stopped,
//!   not seen yet);
//! - `crash.show name=`: one report's text (a report's file name only,
//!   never a path).

use super::{ApiError, Args, Ctx, Outcome};
use crate::diag::{self, bundle, crash, log as dlog};

/// The most log lines a bundle shows.
const MOST_LINES: usize = 2_000;

/// The log lines a bundle shows by default.
const DEFAULT_LINES: usize = 400;

/// The bundle's text for `names=` and `lines=`.
fn text(ctx: &Ctx<'_>, a: &Args<'_>) -> Result<String, ApiError> {
    let names = a.flag_or("names", false)?;
    let lines = a.count_or("lines", DEFAULT_LINES)?;
    if lines > MOST_LINES {
        return Err(ApiError::new(format!(
            "lines={lines} is more than a bundle shows (0 to {MOST_LINES})"
        )));
    }
    let input = bundle::BundleInput {
        app: ctx.app,
        settings: ctx.settings.as_deref(),
        gpu: diag::gpu(),
        names,
        log_lines: lines,
        now_ms: diag::now_ms(),
    };
    Ok(bundle::bundle_text(&input, &dlog::LOGGER))
}

/// `diagnostics`.
pub(super) fn diagnostics(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let text = text(ctx, a)?;
    let rows: Vec<String> = text.lines().map(str::to_owned).collect();
    Ok(Outcome {
        message: format!(
            "diagnostics: {} lines (nothing is sent anywhere; diagnostics.save writes them to a file)",
            rows.len()
        ),
        rows,
        reloaded: false,
    })
}

/// `diagnostics.save`.
pub(super) fn diagnostics_save(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let path = std::path::PathBuf::from(a.need("path")?);
    let text = text(ctx, a)?;
    let name = path.file_name().map_or_else(
        || "the file".to_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    crate::fsutil::write_atomic(&path, text.as_bytes()).map_err(|e| {
        ApiError::new(format!(
            "the diagnostics could not be written to {name}: {e} (choose a folder you can write to)"
        ))
    })?;
    // The file's name is the user's: between the name marks, so a bundle
    // made without names leaves it out.
    log::info!(target: "openstation", "diagnostics saved ({})", diag::named(&name));
    Ok(Outcome::say(format!(
        "diagnostics saved to {name} ({} lines): read it before you send it to anyone",
        text.lines().count()
    )))
}

/// `log.level`.
pub(super) fn log_level(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let word = a.need("level")?;
    let level = dlog::level_from(word).ok_or_else(|| {
        ApiError::new(format!(
            "level={word} is not one of {}",
            dlog::LEVEL_WORDS.join(", ")
        ))
    })?;
    // The preference first: when it cannot be saved nothing changes, the
    // live detail included.
    let kept = match ctx.settings.as_deref_mut() {
        Some(s) => {
            s.set_log_level(level).map_err(ApiError::new)?;
            "kept in the preferences"
        }
        None => "this run only",
    };
    dlog::set_level(level);
    Ok(Outcome::say(format!(
        "log detail: {} ({kept})",
        dlog::level_word(level)
    )))
}

/// `log.folder`.
pub(super) fn log_folder(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let Some(dirs) = ctx.app.diag.as_ref() else {
        return Ok(Outcome::say(
            "this run keeps its log in memory only (no log folder); diagnostics shows its lines",
        ));
    };
    let folder = dirs.logs();
    let shown = diag::redact::line(&folder.display().to_string());
    if dirs.window && ctx.settings.is_some() {
        diag::open_folder(&folder).map_err(ApiError::new)?;
        Ok(Outcome::say(format!("opened the log folder ({shown})")))
    } else {
        Ok(Outcome::say(format!("the log folder is {shown}")))
    }
}

/// What the crash commands say in a run with no crash folder to read
/// (verification runs and tests; `--script` and `--exec` read the settings
/// folder's).
const NO_CRASH_FOLDER: &str = "this run has no crash folder: verification runs keep their \
                               diagnostics in memory (the window, --serve and --mcp keep crash \
                               reports in the settings folder; --script and --exec read them \
                               there)";

/// One report as a row of `crash.list`: its file, when, the thread, the
/// first line and the place.
fn crash_row(r: &crash::CrashReport) -> String {
    format!(
        "{}  {} UTC  thread {}  {}  (at {})",
        r.file,
        r.when_text(),
        r.thread,
        r.first_line,
        r.location
    )
}

/// `crash.list`.
pub(super) fn crash_list(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let pending = a.flag_or("pending", false)?;
    let Some(folder) = ctx.app.crash_folder() else {
        return Ok(Outcome::say(NO_CRASH_FOLDER));
    };
    let reports = if pending {
        crash::pending_stops(&folder)
    } else {
        crash::list(&folder)
    };
    let rows: Vec<String> = reports.iter().map(crash_row).collect();
    let message = match (rows.len(), pending) {
        (0, false) => "no crash reports".to_owned(),
        (0, true) => "no stop of OpenStation since the reports were last seen".to_owned(),
        (n, false) => format!(
            "{n} crash report(s), newest first; {} stopped OpenStation (crash.show name= shows \
             one; they stay on this computer)",
            reports.iter().filter(|r| r.stopped_openstation()).count()
        ),
        (n, true) => format!(
            "OpenStation stopped {n} time(s) since the reports were last seen, newest first \
             (crash.show name= shows one)"
        ),
    };
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

/// `crash.show`.
pub(super) fn crash_show(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let name = a.need("name")?;
    let Some(folder) = ctx.app.crash_folder() else {
        return Err(ApiError::new(NO_CRASH_FOLDER));
    };
    let text = crash::read_report(&folder, name).map_err(|e| ApiError::new(e.0))?;
    let rows: Vec<String> = text.lines().map(str::to_owned).collect();
    Ok(Outcome {
        message: format!(
            "crash report {}: {} lines (a file on this computer; never sent anywhere)",
            name.trim(),
            rows.len()
        ),
        rows,
        reloaded: false,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use crate::agent::{always_asks, is_reading, spec_of, tool_name};
    use crate::api::{self, Call, CmdKind, Ctx};
    use crate::diag::DiagDirs;
    use crate::hook::AppAutomation;
    use crate::settings::Settings;
    use crate::state::AppState;

    fn run(ctx: &mut Ctx<'_>, line: &str) -> Result<api::Outcome, api::ApiError> {
        api::run(ctx, &Call::parse(line).unwrap())
    }

    #[test]
    fn diagnostics_commands_have_their_kinds() {
        for (name, kind) in [
            ("diagnostics", CmdKind::Read),
            ("diagnostics.save", CmdKind::File),
            ("log.level", CmdKind::Setting),
            ("log.folder", CmdKind::Setting),
            ("crash.list", CmdKind::Read),
            ("crash.show", CmdKind::Read),
        ] {
            let spec = api::find(name).unwrap_or_else(|| panic!("there is no {name}"));
            assert_eq!(spec.kind, kind, "{name}");
            assert!(!spec.edits, "{name}");
        }
    }

    #[test]
    fn diagnostics_save_always_asks() {
        // Through the kind alone (ENG-1's derived rule): no name list.
        let save = spec_of(&tool_name("diagnostics.save")).unwrap();
        assert!(always_asks(save));
        assert!(!is_reading(save));
        // The bundle itself only reads; the log switches are not reads.
        let read = spec_of(&tool_name("diagnostics")).unwrap();
        assert!(is_reading(read) && !always_asks(read));
        for name in ["log.level", "log.folder"] {
            let s = spec_of(&tool_name(name)).unwrap();
            assert!(!is_reading(s) && !always_asks(s), "{name}");
        }
        // The crash reports are read without a question.
        for name in ["crash.list", "crash.show"] {
            let s = spec_of(&tool_name(name)).unwrap();
            assert!(is_reading(s) && !always_asks(s), "{name}");
        }
    }

    #[test]
    fn crash_commands_read_this_runs_folder_only() {
        use crate::diag::crash::{CrashInfo, PanicFacts, mark_seen, write_report};
        let dir = std::env::temp_dir().join(format!(
            "openstation-crashcmds-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut app = AppAutomation::new(AppState::demo());
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        // No folder (a verification run): an answer that says so, no error
        // for the list; the report cannot be shown.
        let o = run(&mut ctx, "crash.list").unwrap();
        assert!(o.message.contains("no crash folder"), "{}", o.message);
        assert!(o.rows.is_empty());
        let e = run(&mut ctx, "crash.show name=crash-1-2.txt").unwrap_err();
        assert!(e.message.contains("no crash folder"), "{}", e.message);
        // A folder with two reports: a stop and a task's panic.
        ctx.app.diag = Some(DiagDirs::new(dir.clone()));
        let crashes = dir.join("crashes");
        let o = run(&mut ctx, "crash.list").unwrap();
        assert_eq!(o.message, "no crash reports");
        let tail: Vec<String> = Vec::new();
        for (thread, message, at) in [
            ("main", "the window stopped", 1_798_000_000),
            ("<unnamed>", "a task stopped", 1_798_000_100),
        ] {
            let facts = PanicFacts {
                message,
                location: "src/ui.rs:1:2",
                thread,
                backtrace: "",
                tail: &tail,
            };
            write_report(&crashes, &facts, &CrashInfo::of_this_build(), at, 5).unwrap();
        }
        let o = run(&mut ctx, "crash.list").unwrap();
        assert_eq!(
            o.rows,
            [
                "crash-1798000100-5.txt  2026-12-23 04:28:20 UTC  thread <unnamed>  a task \
                 stopped  (at src/ui.rs:1:2)",
                "crash-1798000000-5.txt  2026-12-23 04:26:40 UTC  thread main  the window \
                 stopped  (at src/ui.rs:1:2)",
            ]
        );
        assert!(
            o.message
                .starts_with("2 crash report(s), newest first; 1 stopped")
        );
        // Only the stop is pending, until it is seen.
        let o = run(&mut ctx, "crash.list pending=true").unwrap();
        assert_eq!(o.rows.len(), 1);
        assert!(
            o.rows[0].starts_with("crash-1798000000-5.txt"),
            "{:?}",
            o.rows
        );
        mark_seen(&crashes, 1_798_000_200).unwrap();
        let o = run(&mut ctx, "crash.list pending=true").unwrap();
        assert!(o.rows.is_empty());
        assert!(
            o.message.starts_with("no stop of OpenStation"),
            "{}",
            o.message
        );
        // crash.show: the report's lines; a path is refused.
        let o = run(&mut ctx, "crash.show name=crash-1798000000-5.txt").unwrap();
        assert_eq!(
            o.rows.first().map(String::as_str),
            Some("OpenStation crash report")
        );
        assert!(o.rows.iter().any(|r| r == "message: the window stopped"));
        assert!(
            o.message
                .starts_with("crash report crash-1798000000-5.txt: ")
        );
        let e = run(&mut ctx, "crash.show name=../crash-1798000000-5.txt").unwrap_err();
        assert!(e.message.contains("not a path"), "{}", e.message);
        assert!(run(&mut ctx, "crash.list pending=perhaps").is_err());
        // A run without a diagnostics folder that was given the crash
        // folder to read (--script, --exec) lists and shows the same.
        ctx.app.diag = None;
        ctx.app.crash_reports = Some(crashes.clone());
        let o = run(&mut ctx, "crash.list").unwrap();
        assert_eq!(o.rows.len(), 2, "{:?}", o.rows);
        assert!(o.rows[0].starts_with("crash-1798000100-5.txt"));
        let o = run(&mut ctx, "crash.show name=crash-1798000000-5.txt").unwrap();
        assert!(o.rows.iter().any(|r| r == "message: the window stopped"));
        // A copy an AI change is tried on reads none.
        assert_eq!(ctx.app.trial_copy().crash_folder(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_commands_work_without_a_window_and_check_their_values() {
        let dir = std::env::temp_dir().join(format!(
            "openstation-diagcmds-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = AppAutomation::new(AppState::demo());
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        let o = run(&mut ctx, "diagnostics lines=0").unwrap();
        assert_eq!(
            o.rows.first().map(String::as_str),
            Some("OpenStation diagnostics")
        );
        assert!(o.message.starts_with("diagnostics: "), "{}", o.message);
        assert!(run(&mut ctx, "diagnostics lines=2001").is_err());
        assert!(run(&mut ctx, "diagnostics names=maybe").is_err());
        // Saved where asked; the reply names the file only.
        let file = dir.join("bundle.txt");
        let o = run(
            &mut ctx,
            &format!("diagnostics.save path=\"{}\"", file.display()),
        )
        .unwrap();
        assert!(
            o.message.starts_with("diagnostics saved to bundle.txt ("),
            "{}",
            o.message
        );
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("OpenStation diagnostics\n"), "{text}");
        assert!(text.contains("\n[open]\n"), "{text}");
        // A file that cannot be written says so in a sentence.
        let e = run(
            &mut ctx,
            &format!("diagnostics.save path=\"{}\"", dir.display()),
        )
        .unwrap_err();
        assert!(e.message.contains("could not be written"), "{}", e.message);
        // log.level: live, this run only without a window.
        let o = run(&mut ctx, "log.level level=debug").unwrap();
        assert_eq!(o.message, "log detail: debug (this run only)");
        let e = run(&mut ctx, "log.level level=loud").unwrap_err();
        assert!(
            e.message
                .starts_with("level=loud is not one of error, warn"),
            "{}",
            e.message
        );
        // log.folder without a folder, and with one but no window: it names
        // the folder and starts nothing.
        let o = run(&mut ctx, "log.folder").unwrap();
        assert!(o.message.contains("memory only"), "{}", o.message);
        ctx.app.diag = Some(DiagDirs::new(dir.clone()));
        let o = run(&mut ctx, "log.folder").unwrap();
        assert!(o.message.starts_with("the log folder is "), "{}", o.message);
        assert!(o.message.ends_with("logs"), "{}", o.message);
        assert!(
            !o.message.contains(&dir.display().to_string()),
            "{}",
            o.message
        );
        // With the window's settings: the preference follows.
        let mut s = Settings::in_memory();
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut s),
        };
        let o = run(&mut ctx, "log.level level=warn").unwrap();
        assert_eq!(o.message, "log detail: warn (kept in the preferences)");
        assert_eq!(s.log_level(), log::LevelFilter::Warn);
        assert_eq!(crate::diag::log::LOGGER.level(), log::LevelFilter::Warn);
        // A preference that cannot be saved (its folder is a file): an
        // error, and neither the preference nor the live detail changed.
        let blocker = dir.join("not-a-folder");
        std::fs::write(&blocker, "x").unwrap();
        let mut stuck = Settings::load(blocker.join("settings.txt"));
        stuck.set_log_level(log::LevelFilter::Warn).unwrap_err();
        assert_eq!(stuck.log_level(), log::LevelFilter::Info);
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut stuck),
        };
        let e = run(&mut ctx, "log.level level=trace").unwrap_err();
        assert!(!e.message.is_empty());
        assert_eq!(stuck.log_level(), log::LevelFilter::Info);
        assert_eq!(crate::diag::log::LOGGER.level(), log::LevelFilter::Warn);
        crate::diag::log::set_level(log::LevelFilter::Info);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
