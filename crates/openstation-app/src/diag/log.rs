//! OpenStation's own logger behind the `log` facade (decision D17).
//!
//! - Every record becomes one line, `YYYY-MM-DD HH:MM:SS.mmm LEVEL target:
//!   message` (UTC), redacted ([`super::redact::line`]) before it is kept.
//! - The last [`RING_LINES`] lines stay in memory (the bundle's tail).
//! - With a folder, each run writes its own file
//!   `openstation-<yyyymmdd-hhmmss>-<pid>.log` (a window and an AI client's
//!   `--mcp` never share one, and the file of a run that crashed is kept);
//!   the ten newest files are kept. A file stops at [`FILE_CAP`] bytes with
//!   one last line that says so.
//! - OpenStation's own targets are kept at the chosen detail (default
//!   info); other libraries' (wgpu, naga, egui, eframe, rfd …) at most at
//!   warn, so their warnings land here and their chatter does not.
//!
//! Library crates log nothing: they return errors and the application logs
//! them. Unit tests build a [`Logger`] of their own and never call [`init`].

use super::{DiagError, file_stamp, now_ms, redact, utc_text};
use ::log::{Level, LevelFilter, Log, Metadata, Record};
use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Lines kept in memory.
pub const RING_LINES: usize = 2_000;

/// The most a run's file grows to (5 MiB).
pub const FILE_CAP: u64 = 5 * 1024 * 1024;

/// Run files kept in the logs folder (the newest).
pub const KEPT_FILES: usize = 10;

/// The last line of a full file.
pub const FULL_LINE: &str = "the log file is full; later lines are only in memory";

/// The start of every run file's name.
const PREFIX: &str = "openstation-";

/// The last lines, in memory.
struct Ring {
    lines: VecDeque<String>,
    cap: usize,
}

/// The run's file.
struct LogFile {
    path: PathBuf,
    out: BufWriter<File>,
    bytes: u64,
    full: bool,
}

/// The logger: a ring of lines and, with a folder, the run's file.
pub struct Logger {
    ring: Mutex<Ring>,
    file: Mutex<Option<LogFile>>,
    /// The chosen detail ([`LevelFilter`] as a number).
    level: AtomicUsize,
    file_cap: u64,
}

/// The process's logger, installed by [`init`].
pub static LOGGER: Logger = Logger::new();

/// A held lock whose holder panicked: the ring and the file stay usable
/// (every change is one push or one write).
fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn level_number(level: LevelFilter) -> usize {
    level as usize
}

fn level_of(n: usize) -> LevelFilter {
    match n {
        0 => LevelFilter::Off,
        1 => LevelFilter::Error,
        2 => LevelFilter::Warn,
        3 => LevelFilter::Info,
        4 => LevelFilter::Debug,
        _ => LevelFilter::Trace,
    }
}

/// OpenStation's own targets (the default target of a `log::info!` in this
/// crate is its module path, `openstation_app::…`).
fn is_ours(target: &str) -> bool {
    target.starts_with("openstation")
        || matches!(
            target,
            "status" | "api" | "api.detail" | "task" | "import" | "sim" | "mcp" | "ai"
        )
}

impl Logger {
    /// A logger with the usual sizes, at `info`.
    #[must_use]
    pub const fn new() -> Self {
        Self::with_caps(RING_LINES, FILE_CAP)
    }

    /// A logger that keeps `ring` lines in memory and lets a file grow to
    /// `file_cap` bytes (tests use small ones).
    #[must_use]
    pub const fn with_caps(ring: usize, file_cap: u64) -> Self {
        Self {
            ring: Mutex::new(Ring {
                lines: VecDeque::new(),
                cap: ring,
            }),
            file: Mutex::new(None),
            level: AtomicUsize::new(LevelFilter::Info as usize),
            file_cap,
        }
    }

    /// The chosen detail.
    #[must_use]
    pub fn level(&self) -> LevelFilter {
        level_of(self.level.load(Ordering::Relaxed))
    }

    /// Choose the detail (this logger only; [`set_level`] also tells the
    /// facade).
    pub fn set_level(&self, level: LevelFilter) {
        self.level.store(level_number(level), Ordering::Relaxed);
    }

    /// A record of `level` from `target` is kept: ours at the chosen
    /// detail, other libraries' at most at warn.
    #[must_use]
    pub fn keeps(&self, target: &str, level: Level) -> bool {
        let chosen = self.level();
        let limit = if is_ours(target) {
            chosen
        } else {
            chosen.min(LevelFilter::Warn)
        };
        level <= limit
    }

    /// The last `n` lines, oldest first.
    #[must_use]
    pub fn tail(&self, n: usize) -> Vec<String> {
        let ring = held(&self.ring);
        let skip = ring.lines.len().saturating_sub(n);
        ring.lines.iter().skip(skip).cloned().collect()
    }

    /// [`Logger::tail`] without waiting: empty when another thread holds
    /// the lock (a panic hook must never wait on it).
    #[must_use]
    pub fn try_tail(&self, n: usize) -> Vec<String> {
        match self.ring.try_lock() {
            Ok(ring) => {
                let skip = ring.lines.len().saturating_sub(n);
                ring.lines.iter().skip(skip).cloned().collect()
            }
            Err(std::sync::TryLockError::Poisoned(p)) => {
                let ring = p.into_inner();
                let skip = ring.lines.len().saturating_sub(n);
                ring.lines.iter().skip(skip).cloned().collect()
            }
            Err(std::sync::TryLockError::WouldBlock) => Vec::new(),
        }
    }

    /// Hold the lock of the lines in memory until the returned guard is
    /// dropped, as a thread inside [`Logger::write_at`] does: the crash
    /// hook's test shows that a report is still written then.
    #[doc(hidden)]
    #[must_use]
    pub fn hold_lines(&self) -> impl Sized + '_ {
        held(&self.ring)
    }

    /// The run's file, when it has one.
    #[must_use]
    pub fn file_path(&self) -> Option<PathBuf> {
        held(&self.file).as_ref().map(|f| f.path.clone())
    }

    /// Keep one record, made at `unix_ms`: formatted, redacted, into the
    /// ring and the file. The level filter is the caller's
    /// ([`Logger::keeps`]).
    pub fn write_at(&self, unix_ms: u64, level: Level, target: &str, message: &str) {
        // One record, one line.
        let message = message.replace("\r\n", " | ").replace(['\n', '\r'], " | ");
        let line = redact::line(&format!(
            "{} {:<5} {target}: {message}",
            utc_text(unix_ms),
            level.as_str()
        ));
        {
            let mut ring = held(&self.ring);
            if ring.cap > 0 {
                while ring.lines.len() >= ring.cap {
                    ring.lines.pop_front();
                }
                ring.lines.push_back(line.clone());
            }
        }
        let mut file = held(&self.file);
        if let Some(f) = file.as_mut()
            && !f.full
        {
            let len = u64::try_from(line.len())
                .unwrap_or(u64::MAX)
                .saturating_add(1);
            if f.bytes.saturating_add(len) > self.file_cap {
                let last = format!(
                    "{} {:<5} openstation: {FULL_LINE}",
                    utc_text(unix_ms),
                    "WARN"
                );
                let _ = writeln!(f.out, "{last}");
                f.full = true;
            } else {
                let _ = writeln!(f.out, "{line}");
                f.bytes = f.bytes.saturating_add(len);
            }
            // A crash must find the lines before it on disk.
            let _ = f.out.flush();
        }
    }

    /// Start this run's file in `folder` (made when missing), named by
    /// `unix_ms` and `pid`; the oldest run files beyond [`KEPT_FILES`] are
    /// removed (never this run's).
    ///
    /// # Errors
    /// [`DiagError`] when the folder or the file cannot be made.
    pub fn open_run_file(
        &self,
        folder: &Path,
        unix_ms: u64,
        pid: u32,
    ) -> Result<PathBuf, DiagError> {
        std::fs::create_dir_all(folder).map_err(|e| {
            DiagError(format!(
                "the log folder cannot be made ({}): {e}",
                redact::line(&folder.display().to_string())
            ))
        })?;
        let path = folder.join(format!("{PREFIX}{}-{pid}.log", file_stamp(unix_ms)));
        let f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| {
                DiagError(format!(
                    "the log file cannot be written ({}): {e}",
                    redact::line(&path.display().to_string())
                ))
            })?;
        let bytes = f.metadata().map_or(0, |m| m.len());
        *held(&self.file) = Some(LogFile {
            path: path.clone(),
            out: BufWriter::new(f),
            bytes,
            full: false,
        });
        prune(folder, &path);
        Ok(path)
    }

    /// The previous run's file in `folder`: the newest run file that is not
    /// this run's.
    #[must_use]
    pub fn previous_file(&self, folder: &Path) -> Option<PathBuf> {
        let mine = self.file_path();
        run_files(folder)
            .into_iter()
            .rev()
            .find(|p| Some(p) != mine.as_ref())
    }
}

impl Default for Logger {
    fn default() -> Self {
        Self::new()
    }
}

/// The run files in `folder`, oldest first (their names sort by time).
#[must_use]
pub fn run_files(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                    n.starts_with(PREFIX)
                        && std::path::Path::new(n)
                            .extension()
                            .is_some_and(|x| x.eq_ignore_ascii_case("log"))
                })
        })
        .collect();
    files.sort();
    files
}

/// Remove the oldest run files beyond [`KEPT_FILES`], never `keep`.
fn prune(folder: &Path, keep: &Path) {
    let others: Vec<PathBuf> = run_files(folder)
        .into_iter()
        .filter(|p| p != keep)
        .collect();
    let extra = (others.len() + 1).saturating_sub(KEPT_FILES);
    for old in others.iter().take(extra) {
        let _ = std::fs::remove_file(old);
    }
}

/// The last `n` lines of a file (empty when it cannot be read).
#[must_use]
pub fn file_tail(path: &Path, n: usize) -> Vec<String> {
    let text = std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let skip = lines.len().saturating_sub(n);
    lines.iter().skip(skip).map(|l| (*l).to_owned()).collect()
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        self.keeps(metadata.target(), metadata.level())
    }

    fn log(&self, record: &Record<'_>) {
        if self.keeps(record.target(), record.level()) {
            self.write_at(
                now_ms(),
                record.level(),
                record.target(),
                &record.args().to_string(),
            );
        }
    }

    fn flush(&self) {
        if let Some(f) = held(&self.file).as_mut() {
            let _ = f.out.flush();
        }
    }
}

/// The detail a word names: `error`, `warn`, `info`, `debug`, `trace` or
/// `off` (any letter case).
#[must_use]
pub fn level_from(text: &str) -> Option<LevelFilter> {
    match text.trim().to_ascii_lowercase().as_str() {
        "off" => Some(LevelFilter::Off),
        "error" => Some(LevelFilter::Error),
        "warn" => Some(LevelFilter::Warn),
        "info" => Some(LevelFilter::Info),
        "debug" => Some(LevelFilter::Debug),
        "trace" => Some(LevelFilter::Trace),
        _ => None,
    }
}

/// The word of a detail (`info`), as [`level_from`] reads it.
#[must_use]
pub fn level_word(level: LevelFilter) -> &'static str {
    match level {
        LevelFilter::Off => "off",
        LevelFilter::Error => "error",
        LevelFilter::Warn => "warn",
        LevelFilter::Info => "info",
        LevelFilter::Debug => "debug",
        LevelFilter::Trace => "trace",
    }
}

/// The words [`level_from`] reads, in order of detail.
pub const LEVEL_WORDS: [&str; 6] = ["error", "warn", "info", "debug", "trace", "off"];

/// Choose the process's detail: [`LOGGER`] and the facade's own filter.
pub fn set_level(level: LevelFilter) {
    LOGGER.set_level(level);
    ::log::set_max_level(level);
}

/// Install [`LOGGER`] as the process's logger at `level`, writing a run
/// file under `dirs` (`None`: memory only). A second call changes only the
/// detail and, with a folder, the file. Returns the file.
///
/// # Errors
/// [`DiagError`] when the file cannot be made; the logger still keeps its
/// lines in memory then.
pub fn init(
    dirs: Option<&super::DiagDirs>,
    level: LevelFilter,
) -> Result<Option<PathBuf>, DiagError> {
    // Only the first call installs it; a later one finds it there.
    let _ = ::log::set_logger(&LOGGER);
    set_level(level);
    match dirs {
        Some(d) => LOGGER
            .open_run_file(&d.logs(), now_ms(), std::process::id())
            .map(Some),
        None => Ok(None),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A fixed instant: 2026-12-21 09:05:07.042 UTC.
    const T: u64 = (20_808 * 86_400 + 9 * 3600 + 5 * 60 + 7) * 1000 + 42;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-diaglog-{name}-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn ring_keeps_the_newest_lines() {
        let l = Logger::with_caps(3, FILE_CAP);
        for i in 0..5 {
            l.write_at(T + i, Level::Info, "api", &format!("line {i}"));
        }
        let tail = l.tail(10);
        assert_eq!(tail.len(), 3, "{tail:?}");
        assert_eq!(tail[0], "2026-12-21 09:05:07.044 INFO  api: line 2");
        assert_eq!(tail[2], "2026-12-21 09:05:07.046 INFO  api: line 4");
        assert_eq!(l.tail(1), [tail[2].clone()]);
        assert_eq!(l.try_tail(2), tail[1..]);
        // One record is one line, and every line is redacted.
        l.write_at(T, Level::Warn, "status", "two\nlines key=abc123");
        assert_eq!(
            l.tail(1),
            ["2026-12-21 09:05:07.042 WARN  status: two | lines key=••••"]
        );
        // A held lock: the hook's tail is empty instead of waiting.
        let guard = l.ring.lock().unwrap();
        assert!(l.try_tail(5).is_empty());
        drop(guard);
        assert_eq!(l.try_tail(5).len(), 3);
    }

    #[test]
    fn log_file_stops_at_its_cap_with_a_last_line() {
        let dir = scratch("cap");
        // Room for exactly four lines (each with its newline).
        let one = "2026-12-21 09:05:07.042 INFO  api: message number 00".len() + 1;
        let l = Logger::with_caps(100, u64::try_from(4 * one).unwrap());
        let path = l.open_run_file(&dir, T, 4242).unwrap();
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            "openstation-20261221-090507-4242.log"
        );
        assert_eq!(l.file_path().as_deref(), Some(path.as_path()));
        for i in 0..20 {
            l.write_at(T, Level::Info, "api", &format!("message number {i:02}"));
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        // Four lines fit, then the last line, then nothing.
        assert_eq!(lines.len(), 5, "{text}");
        assert_eq!(
            lines[0],
            "2026-12-21 09:05:07.042 INFO  api: message number 00"
        );
        assert!(lines[3].ends_with("message number 03"), "{text}");
        assert!(lines[4].ends_with(FULL_LINE), "{text}");
        // The ring still has every line.
        assert_eq!(l.tail(100).len(), 20);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_ten_run_logs_are_kept() {
        let dir = scratch("kept");
        std::fs::create_dir_all(&dir).unwrap();
        // Twelve earlier runs, and a file that is not a run's log.
        for i in 0..12u64 {
            let name = format!("openstation-{}-{}.log", file_stamp(T + i * 1000), 100 + i);
            std::fs::write(dir.join(name), format!("run {i}\n")).unwrap();
        }
        std::fs::write(dir.join("notes.txt"), "kept").unwrap();
        let l = Logger::with_caps(10, FILE_CAP);
        let mine = l.open_run_file(&dir, T + 60_000, 7).unwrap();
        let files = run_files(&dir);
        assert_eq!(files.len(), KEPT_FILES, "{files:?}");
        assert_eq!(files.last(), Some(&mine));
        // The oldest three went; the newest earlier one is the previous run.
        let names: Vec<String> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert!(!names.iter().any(|n| n.ends_with("-102.log")), "{names:?}");
        assert!(names.iter().any(|n| n.ends_with("-103.log")), "{names:?}");
        assert!(dir.join("notes.txt").exists());
        let prev = l.previous_file(&dir).unwrap();
        assert!(prev.to_string_lossy().ends_with("-111.log"), "{prev:?}");
        assert_eq!(file_tail(&prev, 5), ["run 11"]);
        // This run's file is never removed, even when its time is older
        // than the others' (a clock set back).
        let early = Logger::with_caps(10, FILE_CAP);
        let old = early.open_run_file(&dir, 0, 1).unwrap();
        assert!(old.exists());
        assert_eq!(run_files(&dir).len(), KEPT_FILES);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn external_targets_filtered_to_warn() {
        let l = Logger::new();
        l.set_level(LevelFilter::Debug);
        // Ours at the chosen detail.
        assert!(l.keeps("api", Level::Debug));
        assert!(l.keeps("api.detail", Level::Debug));
        assert!(l.keeps("openstation_app::ui", Level::Debug));
        assert!(!l.keeps("api", Level::Trace));
        // Other libraries at most at warn.
        for target in ["wgpu_core::device", "naga", "egui_winit", "eframe", "rfd"] {
            assert!(l.keeps(target, Level::Warn), "{target}");
            assert!(l.keeps(target, Level::Error), "{target}");
            assert!(!l.keeps(target, Level::Info), "{target}");
        }
        // A lower detail lowers both; off keeps nothing.
        l.set_level(LevelFilter::Error);
        assert!(!l.keeps("wgpu_core", Level::Warn));
        assert!(!l.keeps("api", Level::Warn));
        l.set_level(LevelFilter::Off);
        assert!(!l.keeps("api", Level::Error));
        // Through the facade's trait.
        l.set_level(LevelFilter::Info);
        let r = Record::builder()
            .level(Level::Info)
            .target("wgpu_hal")
            .args(format_args!("adapter chatter"))
            .build();
        l.log(&r);
        assert!(l.tail(5).is_empty());
        let r = Record::builder()
            .level(Level::Warn)
            .target("wgpu_hal")
            .args(format_args!("device lost"))
            .build();
        l.log(&r);
        let tail = l.tail(5);
        assert_eq!(tail.len(), 1);
        assert!(tail[0].ends_with("WARN  wgpu_hal: device lost"), "{tail:?}");
    }

    #[test]
    fn levels_read_and_write_their_words() {
        for w in LEVEL_WORDS {
            assert_eq!(level_word(level_from(w).unwrap()), w);
        }
        assert_eq!(level_from(" DEBUG "), Some(LevelFilter::Debug));
        assert_eq!(level_from("verbose"), None);
        for n in 0..6 {
            assert_eq!(level_number(level_of(n)), n);
        }
    }
}
