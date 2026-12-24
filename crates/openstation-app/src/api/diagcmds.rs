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
//!   manager; everywhere else it names the folder (`<config>/logs`).

use super::{ApiError, Args, Ctx, Outcome};
use crate::diag::{self, bundle, log as dlog};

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
    log::info!(target: "openstation", "diagnostics saved ({name})");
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
