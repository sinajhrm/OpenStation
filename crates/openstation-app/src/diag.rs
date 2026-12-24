//! Diagnostics: the log of every run, the diagnostics bundle a user reads
//! and saves for support, and the redaction both go through. No egui here.
//!
//! - [`log`]: OpenStation's own logger behind the `log` facade (decision
//!   D17): the last lines in memory, and one file per run under the
//!   settings folder (`logs/openstation-<yyyymmdd-hhmmss>-<pid>.log`, the
//!   ten newest kept). Every line is redacted before it is kept.
//! - [`redact`]: what a line loses before it is kept or shown: registered
//!   secrets (`ai_core::secrets::Redactor` first), the home, settings and
//!   temporary folders, every other folder of a path (base names only),
//!   secret arguments and bearer tokens.
//! - [`bundle`]: the diagnostics text (`diagnostics`, `diagnostics.save`):
//!   versions, system, settings, network counts, what is open (counts, names
//!   only when asked), crash reports, the log's tail. A plain text file the
//!   user can read before sending it anywhere; OpenStation never sends it.
//! - [`crash`]: the panic hook that writes a crash report (a file on this
//!   computer, redacted as the log is), and the readers behind
//!   `crash.list`, `crash.show` and the next start's card.
//!
//! The window, `--serve` and `--mcp` write their log and their crash
//! reports into the settings folder ([`DiagDirs::user_default`]); smoke
//! runs, `--script` / `--exec` and tests keep their log in memory and
//! write no crash report, as they keep their settings (`--script` and
//! `--exec` only read the settings folder's crash reports, for
//! `crash.list` and `crash.show`). The full story:
//! docs/decisions.md, packages REL-a1 and REL-a2.

pub mod bundle;
pub mod crash;
pub mod log;
pub mod redact;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Where the diagnostics of a run live: the settings folder, with `logs/`
/// and `crashes/` below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagDirs {
    /// The settings folder (or a scratch folder in tests).
    pub root: PathBuf,
    /// The window, run normally: `log.folder` may show the folder in the
    /// system's file manager. Everywhere else it only names the folder.
    pub window: bool,
}

impl DiagDirs {
    /// The folders under `root`, for a run without a window.
    #[must_use]
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            window: false,
        }
    }

    /// The log files' folder.
    #[must_use]
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// The crash reports' folder.
    #[must_use]
    pub fn crashes(&self) -> PathBuf {
        self.root.join("crashes")
    }

    /// The user's settings folder (beside `settings.txt`,
    /// [`crate::recent::default_store`]); `None` when the environment names
    /// none.
    #[must_use]
    pub fn user_default() -> Option<Self> {
        crate::recent::default_store()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .map(Self::new)
    }
}

/// Why a log file or a bundle could not be written: one sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagError(pub String);

impl std::fmt::Display for DiagError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DiagError {}

/// Year, month, day, hour, minute, second and millisecond (UTC) of a time
/// in milliseconds since 1970 (the day count through
/// `ai_core::timefmt::civil_from_days`).
fn utc_fields(unix_ms: u64) -> (i64, u32, u32, u64, u64, u64, u64) {
    let secs = unix_ms / 1000;
    let days = i64::try_from(secs / 86_400).unwrap_or(i64::MAX);
    let (year, month, day) = ai_core::timefmt::civil_from_days(days);
    let of_day = secs % 86_400;
    (
        year,
        month,
        day,
        of_day / 3600,
        of_day / 60 % 60,
        of_day % 60,
        unix_ms % 1000,
    )
}

/// A time as the log and the bundle write it, in UTC:
/// `YYYY-MM-DD HH:MM:SS.mmm`.
#[must_use]
pub fn utc_text(unix_ms: u64) -> String {
    let (y, mo, d, h, mi, s, ms) = utc_fields(unix_ms);
    format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}.{ms:03}")
}

/// A time as file names carry it, in UTC: `YYYYMMDD-HHMMSS` (sorts by
/// time).
#[must_use]
pub fn file_stamp(unix_ms: u64) -> String {
    let (y, mo, d, h, mi, s, _) = utc_fields(unix_ms);
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

/// Milliseconds since 1970 by this computer's clock (0 before 1970).
#[must_use]
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The program's version as `--version`, About, the diagnostics bundle,
/// crash reports and the log's first line show it: `openstation 0.1.0
/// (abc1234)`, or `openstation 0.1.0 (dev)` for a build that was not given
/// its commit.
///
/// The commit comes only from `OPENSTATION_COMMIT` at build time, which the
/// launchers' `pack` (and the release builds) set and nothing else does: a
/// value that changed with every commit would make every everyday build
/// compile this crate again (docs/decisions.md, package REL-b4).
#[must_use]
pub fn version_line() -> String {
    version_text(option_env!("OPENSTATION_COMMIT"))
}

/// [`version_line`] for a given commit: `None`, or one that is empty or only
/// spaces, reads `dev`; the commit is shown trimmed.
#[must_use]
pub fn version_text(commit: Option<&str>) -> String {
    let commit = commit.map(str::trim).filter(|c| !c.is_empty());
    format!(
        "openstation {} ({})",
        env!("CARGO_PKG_VERSION"),
        commit.unwrap_or("dev")
    )
}

/// The build kind: `debug` or `release`.
#[must_use]
pub fn profile() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    }
}

/// The system the program was built for: `x86_64-windows-msvc`.
#[must_use]
pub fn target_text() -> String {
    let env = if cfg!(target_env = "msvc") {
        "-msvc"
    } else if cfg!(target_env = "gnu") {
        "-gnu"
    } else if cfg!(target_env = "musl") {
        "-musl"
    } else {
        ""
    };
    format!("{}-{}{env}", std::env::consts::ARCH, std::env::consts::OS)
}

/// The graphics adapter the window draws with, once the window knows it.
static GPU: OnceLock<String> = OnceLock::new();

/// Remember the graphics adapter (the window, at its start); the first
/// call wins.
pub fn set_gpu(text: String) {
    let _ = GPU.set(text);
}

/// The graphics adapter, when a window of this run named it.
#[must_use]
pub fn gpu() -> Option<String> {
    GPU.get().cloned()
}

/// The environment variable that sets the log's detail for one run
/// (`error`, `warn`, `info`, `debug`, `trace`, `off`), over the
/// preference.
pub const LEVEL_VAR: &str = "OPENSTATION_LOG";

/// The detail a run starts with: [`LEVEL_VAR`] when it names one, else the
/// preference, else `info`.
#[must_use]
pub fn start_level(saved: Option<::log::LevelFilter>) -> ::log::LevelFilter {
    std::env::var(LEVEL_VAR)
        .ok()
        .and_then(|v| log::level_from(&v))
        .or(saved)
        .unwrap_or(::log::LevelFilter::Info)
}

/// The first line of a run's log: version, build, system and how it runs
/// (`window`, `serve`, `mcp`, `script`).
pub fn banner(mode: &str) {
    ::log::info!(
        target: "openstation",
        "{} started ({mode}): {} build for {}, running on {} {}",
        version_line(),
        profile(),
        target_text(),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
}

/// One line about a finished run, with no names in it: `ok, 12.345 s of
/// robot time, 0 errors, 42 instructions`.
#[must_use]
pub fn run_summary(report: &virtual_controller::exec::RunReport) -> String {
    let errors = usize::from(report.error.is_some());
    format!(
        "{}, {:.3} s of robot time, {errors} error(s), {} instructions",
        if errors == 0 { "ok" } else { "failed" },
        report.cycle_time_s,
        report.instructions
    )
}

/// The marks around a name inside a log line (a routine, a task's label, a
/// provider's error text): the bundle leaves out what is between them
/// unless names are asked for ([`bundle::shown_log_line`]).
pub const NAME_MARKS: (char, char) = ('‹', '›');

/// `text` between [`NAME_MARKS`]. A mark inside `text` (a name or a typed
/// value that holds one) becomes `<` or `>` first: a close mark there would
/// end the span early, and what follows it would reach a bundle made
/// without names (docs/decisions.md, package ENG-3).
#[must_use]
pub fn named(text: &str) -> String {
    let inner = text.replace(NAME_MARKS.0, "<").replace(NAME_MARKS.1, ">");
    format!("{}{inner}{}", NAME_MARKS.0, NAME_MARKS.1)
}

/// The log targets whose whole message may name the user's things or hold
/// their numbers: the status bar's lines and the details of a failed
/// command. The bundle leaves their messages out unless names are asked
/// for.
pub const NAMED_TARGETS: [&str; 2] = ["status", "api.detail"];

/// Log the start of a run (the window's runs and the engine's
/// `simulate`): a run that never ends still shows in the log.
pub fn log_run_start(label: &str) {
    ::log::info!(target: "sim", "run of {} started", named(label));
}

/// Log the end of a run (the window's runs and the engine's `simulate`).
pub fn log_run(label: &str, report: &virtual_controller::exec::RunReport) {
    let label = named(label);
    if report.error.is_some() {
        ::log::warn!(target: "sim", "run of {label} ended: {}", run_summary(report));
    } else {
        ::log::info!(target: "sim", "run of {label} ended: {}", run_summary(report));
    }
}

/// Show `folder` in the system's file manager (`log.folder` and
/// `ai.skill.folder` in the window): `explorer` on Windows, `open` on
/// macOS, `xdg-open` elsewhere. The one program this module starts, and the
/// app's one way to show a folder; the network guard records it (a program
/// that opens no connection, always allowed).
///
/// # Errors
/// A sentence: the guard refused, or the program could not start.
pub fn open_folder(folder: &Path) -> Result<(), String> {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::fs::create_dir_all(folder)
        .map_err(|e| format!("the folder {} cannot be made: {e}", folder.display()))?;
    netguard::check(
        netguard::Purpose::Spawn,
        netguard::Reach::Spawn {
            program: program.to_owned(),
        },
    )
    .map_err(|d| d.to_string())?;
    let mut child = std::process::Command::new(program)
        .arg(folder)
        .spawn()
        .map_err(|e| format!("{program} could not start to show the folder: {e}"))?;
    // Waited for on a thread of its own, so no finished child is left
    // behind; the file manager's exit code says nothing about success.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// Milliseconds of a UTC day count and time of day.
    fn at(days: u64, h: u64, m: u64, s: u64, ms: u64) -> u64 {
        ((days * 86_400 + h * 3600 + m * 60 + s) * 1000) + ms
    }

    #[test]
    fn utc_text_formats_known_instants() {
        assert_eq!(utc_text(0), "1970-01-01 00:00:00.000");
        assert_eq!(file_stamp(0), "19700101-000000");
        // 2026-12-21 is day 20 808 (the ledger's own test date).
        assert_eq!(utc_text(at(20_808, 9, 5, 7, 42)), "2026-12-21 09:05:07.042");
        assert_eq!(file_stamp(at(20_808, 9, 5, 7, 42)), "20261221-090507");
        // A leap day: 2028-02-29 is day 21 243; its last millisecond and
        // the first of 1 March.
        assert_eq!(
            utc_text(at(21_243, 23, 59, 59, 999)),
            "2028-02-29 23:59:59.999"
        );
        assert_eq!(
            utc_text(at(21_243, 23, 59, 59, 999) + 1),
            "2028-03-01 00:00:00.000"
        );
        // The last day of 2026 and the first of 2027.
        assert_eq!(utc_text(at(20_818, 0, 0, 0, 0)), "2026-12-31 00:00:00.000");
        assert_eq!(utc_text(at(20_819, 12, 0, 0, 5)), "2027-01-01 12:00:00.005");
    }

    #[test]
    fn version_line_names_the_version_and_the_build() {
        let v = version_line();
        assert!(
            v.starts_with(&format!("openstation {} (", env!("CARGO_PKG_VERSION"))),
            "{v}"
        );
        assert!(v.ends_with(')'), "{v}");
        // In the brackets: `dev`, or a commit that is not empty and has no
        // spaces or line breaks (the launchers' value is trimmed).
        let inside = v
            .strip_prefix(&format!("openstation {} (", env!("CARGO_PKG_VERSION")))
            .and_then(|rest| rest.strip_suffix(')'))
            .unwrap_or_default();
        assert!(!inside.is_empty(), "{v}");
        assert!(!inside.contains(char::is_whitespace), "{v}");
        assert!(target_text().contains(std::env::consts::OS));
        assert!(["debug", "release"].contains(&profile()));
    }

    #[test]
    fn version_line_includes_commit_when_set() {
        let v = env!("CARGO_PKG_VERSION");
        assert_eq!(
            version_text(Some("abc1234")),
            format!("openstation {v} (abc1234)")
        );
        // The launchers' value may end with a line break.
        assert_eq!(
            version_text(Some(" abc1234\n")),
            format!("openstation {v} (abc1234)")
        );
    }

    #[test]
    fn version_line_says_dev_when_unset() {
        let dev = format!("openstation {} (dev)", env!("CARGO_PKG_VERSION"));
        assert_eq!(version_text(None), dev);
        assert_eq!(version_text(Some("")), dev);
        assert_eq!(version_text(Some("  \t")), dev);
    }

    #[test]
    fn diag_dirs_put_logs_and_crashes_below_the_root() {
        let d = DiagDirs::new(PathBuf::from("root"));
        assert_eq!(d.logs(), Path::new("root").join("logs"));
        assert_eq!(d.crashes(), Path::new("root").join("crashes"));
        assert!(!d.window);
    }
}
