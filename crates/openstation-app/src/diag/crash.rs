//! Crash reports: a panic hook that writes what happened to a text file on
//! this computer, and the readers behind `crash.list`, `crash.show`, the
//! diagnostics bundle and the next start's card.
//!
//! - [`install`] is the first thing `main` does. The hook runs on the
//!   thread that panicked, before the panic unwinds: it writes
//!   `crash-<unix seconds>-<pid>.txt` into the run's crash folder (the
//!   message, where it happened, the thread, the version, a backtrace and
//!   the log's last lines, every line through [`super::redact::line`]),
//!   keeps the ten newest reports, then hands the panic to the hook that
//!   was there before (the default one prints it to standard error), so
//!   the process ends as it always did.
//! - The hook never panics itself, never waits on the log's lock (the
//!   panicking thread may hold it: [`super::log::Logger::try_tail`]), calls
//!   no `log::` macro, starts no program and opens no connection. A report
//!   is never sent anywhere.
//! - A panic on the window's thread (`main`) ends OpenStation: the next
//!   start offers those reports ([`pending_stops`]) until the user has
//!   seen them ([`mark_seen`]). Background tasks and parallel chunks
//!   survive their panics (the status bar says so), so their reports are
//!   listed but never offered as a stop.
//! - Not covered: a stack overflow and a failed allocation end the process
//!   without a panic, so no report is written for them.
//!
//! The full story: docs/decisions.md, package REL-a2.

use super::{DiagError, log::LOGGER, redact, utc_text};
use std::cell::Cell;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Reports kept in a crash folder (the newest).
pub const KEPT_REPORTS: usize = 10;

/// Log lines a report holds (the newest).
pub const TAIL_LINES: usize = 100;

/// Lines of a panic's message a report holds.
const MESSAGE_LINES: usize = 200;

/// Lines of a backtrace a report holds.
const BACKTRACE_LINES: usize = 400;

/// What a panic without a text payload shows as its message.
pub const NO_MESSAGE: &str = "a panic without a message";

/// The thread name of a thread that has none.
pub const UNNAMED: &str = "<unnamed>";

/// The window's thread: a panic there ends OpenStation.
pub const MAIN_THREAD: &str = "main";

/// The file in a crash folder that says until when the reports were seen.
const SEEN_FILE: &str = "seen";

/// The start of every report's file name.
const PREFIX: &str = "crash-";

/// What a report says about the program that wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashInfo {
    /// `openstation 0.0.1 (dev)` ([`super::version_line`]).
    pub version: String,
    /// `debug, x86_64-windows-msvc` (build kind and target).
    pub build: String,
}

impl CrashInfo {
    /// This program's version and build.
    #[must_use]
    pub fn of_this_build() -> Self {
        Self {
            version: super::version_line(),
            build: format!("{}, {}", super::profile(), super::target_text()),
        }
    }
}

/// What happened, as the hook gathered it.
#[derive(Debug, Clone, Copy)]
pub struct PanicFacts<'a> {
    /// The panic's message (all its lines).
    pub message: &'a str,
    /// Where it happened: `file:line:column`.
    pub location: &'a str,
    /// The thread's name ([`UNNAMED`] when it has none).
    pub thread: &'a str,
    /// The backtrace, as the standard library writes it.
    pub backtrace: &'a str,
    /// The log's last lines before it.
    pub tail: &'a [String],
}

/// One report, as `crash.list` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashReport {
    /// Its file name (`crash-1798000000-4242.txt`).
    pub file: String,
    /// When it was written (seconds since 1970, from its name).
    pub when_s: u64,
    /// The thread that panicked.
    pub thread: String,
    /// The first line of the message.
    pub first_line: String,
    /// Where it happened.
    pub location: String,
}

impl CrashReport {
    /// It ended OpenStation (the window's thread, or the only thread of a
    /// run without a window).
    #[must_use]
    pub fn stopped_openstation(&self) -> bool {
        self.thread == MAIN_THREAD
    }

    /// When it was written, as the bundle and the card show it:
    /// `2026-12-23 04:26:40` (UTC).
    #[must_use]
    pub fn when_text(&self) -> String {
        when_text(self.when_s)
    }
}

/// A report's time to the second, as the bundle, `crash.list` and the card
/// show it: `2026-12-23 04:26:40` (UTC).
#[must_use]
pub fn when_text(when_s: u64) -> String {
    let t = utc_text(when_s.saturating_mul(1000));
    t.split('.').next().unwrap_or(&t).to_owned()
}

/// The seconds a report's file name carries (`crash-<s>-<pid>.txt`, or
/// `crash-<s>-<pid>-<n>.txt` for a second report of one process in one
/// second); `None` for any other name.
#[must_use]
pub fn when_of(name: &str) -> Option<u64> {
    order_of(name).map(|(when, _, _)| when)
}

/// Where a report's name puts it among the others, oldest first: its
/// seconds, then its number in that second (0 for none: the first report
/// of a process in a second has no number), then its process. Compared as
/// numbers, never as text (`-10` after `-2`, no number before `-1`).
fn order_of(name: &str) -> Option<(u64, u32, u32)> {
    let stem = name.strip_prefix(PREFIX)?.strip_suffix(".txt")?;
    let mut parts = stem.split('-');
    let when = parts.next()?.parse::<u64>().ok()?;
    let pid = parts.next()?.parse::<u32>().ok()?;
    let n = match parts.next() {
        Some(n) => n.parse::<u32>().ok()?,
        None => 0,
    };
    parts.next().is_none().then_some((when, n, pid))
}

/// `items` (at most `cap` of them, and how many were left out), or
/// `empty` when there are none.
fn push_section(lines: &mut Vec<String>, items: Vec<&str>, cap: usize, empty: &str) {
    let more = items.len().saturating_sub(cap);
    if items.is_empty() {
        lines.push(empty.to_owned());
    }
    lines.extend(items.into_iter().take(cap).map(str::to_owned));
    if more > 0 {
        lines.push(format!("({more} more lines left out)"));
    }
}

/// The report's text: a header of `name: value` lines (the reader's), a
/// note, then the message, the backtrace and the log's tail. Every line is
/// redacted.
fn report_text(facts: &PanicFacts<'_>, info: &CrashInfo, now_s: u64, pid: u32) -> String {
    let message = if facts.message.trim().is_empty() {
        NO_MESSAGE
    } else {
        facts.message
    };
    let first = message.lines().next().unwrap_or(NO_MESSAGE);
    let mut lines = vec![
        "OpenStation crash report".to_owned(),
        format!("written: {} UTC", utc_text(now_s.saturating_mul(1000))),
        format!("version: {}", info.version),
        format!("build: {}", info.build),
        format!("process: {pid}"),
        format!("thread: {}", facts.thread),
        format!("message: {first}"),
        format!("place: {}", facts.location),
        String::new(),
        "This file stays on this computer: OpenStation never sends it anywhere. Keys, tokens \
         and folder names are left out of it."
            .to_owned(),
        String::new(),
        "[message]".to_owned(),
    ];
    push_section(
        &mut lines,
        message.lines().collect(),
        MESSAGE_LINES,
        NO_MESSAGE,
    );
    lines.push(String::new());
    lines.push("[backtrace]".to_owned());
    push_section(
        &mut lines,
        facts.backtrace.lines().collect(),
        BACKTRACE_LINES,
        "(no backtrace)",
    );
    lines.push(String::new());
    lines.push("[log, the last lines before it]".to_owned());
    push_section(
        &mut lines,
        facts.tail.iter().map(String::as_str).collect(),
        TAIL_LINES,
        "(no lines: the log was busy or empty)",
    );
    let mut text: String = lines
        .iter()
        .map(|l| redact::line(l))
        .collect::<Vec<_>>()
        .join("\n");
    text.push('\n');
    text
}

/// Write a report into `dir` (made when missing) and keep the
/// [`KEPT_REPORTS`] newest. The hook calls it; tests call it directly.
///
/// # Errors
/// [`DiagError`] when the folder or the file cannot be written.
pub fn write_report(
    dir: &Path,
    facts: &PanicFacts<'_>,
    info: &CrashInfo,
    now_s: u64,
    pid: u32,
) -> Result<PathBuf, DiagError> {
    std::fs::create_dir_all(dir)
        .map_err(|e| DiagError(format!("the crash folder cannot be made: {e}")))?;
    let text = report_text(facts, info, now_s, pid);
    // A second panic of this process in the same second gets a number:
    // a report is never overwritten.
    for n in 0..100u32 {
        let name = if n == 0 {
            format!("{PREFIX}{now_s}-{pid}.txt")
        } else {
            format!("{PREFIX}{now_s}-{pid}-{n}.txt")
        };
        let path = dir.join(&name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                f.write_all(text.as_bytes())
                    .and_then(|()| f.flush())
                    .map_err(|e| {
                        DiagError(format!("the crash report {name} cannot be written: {e}"))
                    })?;
                prune(dir, &path);
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                return Err(DiagError(format!(
                    "the crash report {name} cannot be written: {e}"
                )));
            }
        }
    }
    Err(DiagError(
        "no free name for a crash report in this second".to_owned(),
    ))
}

/// The report files in `dir` with their seconds, oldest first
/// ([`order_of`]).
fn report_files(dir: &Path) -> Vec<(u64, String)> {
    let mut files: Vec<((u64, u32, u32), String)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_owned();
            Some((order_of(&name)?, name))
        })
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|((when, _, _), name)| (when, name))
        .collect()
}

/// Remove the oldest reports beyond [`KEPT_REPORTS`], never `keep`.
fn prune(dir: &Path, keep: &Path) {
    let keep_name = keep.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let others: Vec<String> = report_files(dir)
        .into_iter()
        .map(|(_, n)| n)
        .filter(|n| n != keep_name)
        .collect();
    let extra = (others.len() + 1).saturating_sub(KEPT_REPORTS);
    for old in others.iter().take(extra) {
        let _ = std::fs::remove_file(dir.join(old));
    }
}

/// The header's thread, first line and place.
fn header(text: &str) -> (String, String, String) {
    let mut thread = None;
    let mut first = None;
    let mut place = None;
    for line in text.lines().take_while(|l| !l.is_empty()) {
        if let Some((key, value)) = line.split_once(": ") {
            match key {
                "thread" => thread = Some(value.to_owned()),
                "message" => first = Some(value.to_owned()),
                "place" => place = Some(value.to_owned()),
                _ => {}
            }
        }
    }
    let unknown = || "(not in the report)".to_owned();
    (
        thread.unwrap_or_else(unknown),
        first.unwrap_or_else(unknown),
        place.unwrap_or_else(unknown),
    )
}

/// Every report in `dir`, newest first (empty when there is no folder).
#[must_use]
pub fn list(dir: &Path) -> Vec<CrashReport> {
    let mut out: Vec<CrashReport> = report_files(dir)
        .into_iter()
        .map(|(when_s, file)| {
            let text = std::fs::read(dir.join(&file))
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .unwrap_or_default();
            let (thread, first_line, location) = header(&text);
            CrashReport {
                file,
                when_s,
                thread,
                first_line,
                location,
            }
        })
        .collect();
    out.reverse();
    out
}

/// Until when the reports in `dir` were seen (0 when never).
fn seen_until(dir: &Path) -> u64 {
    std::fs::read_to_string(dir.join(SEEN_FILE))
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0)
}

/// The reports the next start offers: OpenStation stopped (the thread
/// `main`) after the user last saw the reports. Newest first.
#[must_use]
pub fn pending_stops(dir: &Path) -> Vec<CrashReport> {
    let seen = seen_until(dir);
    list(dir)
        .into_iter()
        .filter(|r| r.stopped_openstation() && r.when_s > seen)
        .collect()
}

/// The user has seen the reports written until `until_s` (the card's OK
/// passes the newest stop it offered, so a stop written while the card was
/// up is still offered at the next start). The mark never moves back: an
/// older `until_s` than the folder's leaves it as it is (another window
/// may have marked later reports seen).
///
/// # Errors
/// [`DiagError`] when the folder cannot be written.
pub fn mark_seen(dir: &Path, until_s: u64) -> Result<(), DiagError> {
    let until_s = until_s.max(seen_until(dir));
    std::fs::create_dir_all(dir)
        .and_then(|()| {
            crate::fsutil::write_atomic(&dir.join(SEEN_FILE), format!("{until_s}\n").as_bytes())
        })
        .map_err(|e| {
            DiagError(format!(
                "the crash reports could not be marked as seen: {e}"
            ))
        })
}

/// The text of the report `name` in `dir`, for `crash.show`: only a
/// report's own file name, as `crash.list` shows it, is read.
///
/// # Errors
/// [`DiagError`] for a path, a name that is no report's, or a report that
/// is not there.
pub fn read_report(dir: &Path, name: &str) -> Result<String, DiagError> {
    let name = name.trim();
    if name.contains(['/', '\\']) || name.contains("..") || name.contains(':') {
        return Err(DiagError(
            "name= is a report's file name as crash.list shows it (crash-<time>-<process>.txt), \
             not a path"
                .to_owned(),
        ));
    }
    if when_of(name).is_none() {
        return Err(DiagError(format!(
            "{name} is not a crash report's name: crash.list lists them \
             (crash-<time>-<process>.txt)"
        )));
    }
    std::fs::read(dir.join(name))
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                DiagError(format!(
                    "there is no crash report {name} (crash.list lists them)"
                ))
            } else {
                DiagError(format!("the crash report {name} cannot be read: {e}"))
            }
        })
}

/// The hook is installed (once per process).
static INSTALLED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// This thread is inside the hook already (a panic while reporting a
    /// panic writes no second report).
    static IN_HOOK: Cell<bool> = const { Cell::new(false) };
}

/// The panic's message: a `&str` or `String` payload, else
/// [`NO_MESSAGE`].
fn message_of(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| NO_MESSAGE.to_owned())
}

/// What the hook does on the panicking thread before the previous hook:
/// gather the facts and write the report. Every failure is ignored.
fn report_panic(dir: &Path, info: &CrashInfo, p: &std::panic::PanicHookInfo<'_>) {
    let message = message_of(p.payload());
    let location = p.location().map_or_else(
        || "an unknown place".to_owned(),
        |l| format!("{}:{}:{}", l.file(), l.line(), l.column()),
    );
    let current = std::thread::current();
    let thread = current.name().unwrap_or(UNNAMED);
    let backtrace = std::backtrace::Backtrace::force_capture().to_string();
    // Never `tail`: the panicking thread may hold the log's lock.
    let tail = LOGGER.try_tail(TAIL_LINES);
    let now_s = super::now_ms() / 1000;
    let facts = PanicFacts {
        message: &message,
        location: &location,
        thread,
        backtrace: &backtrace,
        tail: &tail,
    };
    let _ = write_report(dir, &facts, info, now_s, std::process::id());
}

/// Install the crash hook: reports go to `dir` (the run's crash folder).
/// `None` (smoke runs, `--script`, `--exec`: they keep their diagnostics
/// in memory) leaves the standard hook alone. Only the first call in a
/// process installs; it returns whether this call did.
pub fn install(dir: Option<PathBuf>, info: CrashInfo) -> bool {
    let Some(dir) = dir else {
        return false;
    };
    if INSTALLED.swap(true, Ordering::SeqCst) {
        return false;
    }
    // Made now, so the hook never builds them while a panic is running:
    // the folders of the redaction and the Redactor's list.
    let _ = redact::Folders::of_this_process();
    let _ = redact::line("");
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        // A thread whose own storage is gone writes nothing (it cannot
        // tell whether it is already reporting).
        let first = IN_HOOK
            .try_with(|busy| !busy.replace(true))
            .unwrap_or(false);
        if first {
            report_panic(&dir, &info, p);
            let _ = IN_HOOK.try_with(|busy| busy.set(false));
        }
        // The standard behaviour stays: the message on standard error and
        // the process's usual end.
        previous(p);
    }));
    true
}

/// The documented `--crash-test` flag: stop OpenStation on purpose, to
/// check that a crash report is written (and, in an optimized build, that
/// its backtrace names functions). Tests use it for a panicking
/// background task.
#[allow(clippy::panic)] // a panic on purpose: what the flag is for (docs/decisions.md, package REL-a2)
pub fn crash_test(what: &str) -> ! {
    panic!("crash test ({what}): OpenStation stops here on purpose to check its crash report")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// 2026-12-23 04:26:40 UTC.
    const T: u64 = 1_798_000_000;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-crash-{name}-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn info() -> CrashInfo {
        CrashInfo {
            version: "openstation 9.9.9 (test)".to_owned(),
            build: "debug, test".to_owned(),
        }
    }

    fn write(dir: &Path, thread: &str, message: &str, at: u64, pid: u32) -> PathBuf {
        let tail = vec!["2026-12-23 04:26:39.000 INFO  api: simulate".to_owned()];
        let facts = PanicFacts {
            message,
            location: "crates/openstation-app/src/ui.rs:12:5",
            thread,
            backtrace: "   0: openstation_app::ui::frame\n             at ./src/ui.rs:12:5",
            tail: &tail,
        };
        write_report(dir, &facts, &info(), at, pid).unwrap()
    }

    #[test]
    fn a_report_holds_what_happened_and_reads_back() {
        let dir = scratch("format");
        let path = write(&dir, "main", "index out of bounds\nsecond line", T, 42);
        assert_eq!(
            path.file_name().unwrap().to_str().unwrap(),
            "crash-1798000000-42.txt"
        );
        let text = std::fs::read_to_string(&path).unwrap();
        for want in [
            "OpenStation crash report\n",
            "\nwritten: 2026-12-23 04:26:40.000 UTC\n",
            "\nversion: openstation 9.9.9 (test)\n",
            "\nthread: main\n",
            "\nmessage: index out of bounds\n",
            "\nplace: crates/openstation-app/src/ui.rs:12:5\n",
            "\n[message]\nindex out of bounds\nsecond line\n",
            "\n[backtrace]\n   0: openstation_app::ui::frame\n",
            "\n[log, the last lines before it]\n2026-12-23 04:26:39.000 INFO  api: simulate\n",
            "never sends it anywhere",
        ] {
            assert!(text.contains(want), "missing {want:?} in\n{text}");
        }
        let all = list(&dir);
        assert_eq!(
            all,
            [CrashReport {
                file: "crash-1798000000-42.txt".to_owned(),
                when_s: T,
                thread: "main".to_owned(),
                first_line: "index out of bounds".to_owned(),
                location: "crates/openstation-app/src/ui.rs:12:5".to_owned(),
            }]
        );
        assert_eq!(all[0].when_text(), "2026-12-23 04:26:40");
        // A second report in the same second of the same process gets a
        // number; an empty message says there was none.
        let again = write(&dir, "worker", "  ", T, 42);
        assert_eq!(
            again.file_name().unwrap().to_str().unwrap(),
            "crash-1798000000-42-1.txt"
        );
        let all = list(&dir);
        assert_eq!(all.len(), 2);
        // Newest first: the numbered report came later in that second.
        assert_eq!(all[0].file, "crash-1798000000-42-1.txt");
        assert_eq!(all[0].first_line, NO_MESSAGE);
        assert_eq!(all[1].file, "crash-1798000000-42.txt");
        // Secrets and folders never reach a report.
        let secret = "osk-crash-report-9f8e7d6c5b-planted";
        ai_core::secrets::Redactor::register(secret);
        let leaky = write(
            &dir,
            "main",
            &format!("cannot read Z:\\Customer Q\\cells\\cell.ostation with key={secret}"),
            T + 1,
            42,
        );
        let text = std::fs::read_to_string(&leaky).unwrap();
        assert!(!text.contains(secret), "{text}");
        assert!(!text.contains("Customer"), "{text}");
        assert!(
            text.contains("message: cannot read cell.ostation with key=••••"),
            "{text}"
        );
        // Names the reader does not know are not reports.
        for name in [
            "crash-1.txt",
            "crash-x-1.txt",
            "crash-1-2-3-4.txt",
            "crash-1-2.log",
            "seen",
        ] {
            assert_eq!(when_of(name), None, "{name}");
        }
        assert_eq!(when_of("crash-5-6-7.txt"), Some(5));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_ten_reports_are_kept() {
        let dir = scratch("kept");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "not a report").unwrap();
        for i in 0..12u64 {
            write(&dir, "worker", &format!("panic {i}"), T + i, 7);
        }
        let all = list(&dir);
        assert_eq!(all.len(), KEPT_REPORTS);
        // Newest first; the two oldest went.
        assert_eq!(all[0].first_line, "panic 11");
        assert_eq!(all[KEPT_REPORTS - 1].first_line, "panic 2");
        assert!(dir.join("notes.txt").exists());
        // The report just written stays, even when its clock is older.
        let early = write(&dir, "worker", "clock set back", 1, 7);
        assert!(early.exists());
        assert_eq!(list(&dir).len(), KEPT_REPORTS);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_of_one_second_keep_their_order() {
        // Numbers compare as numbers: no number first, then 1, 2, …, 10.
        assert_eq!(order_of("crash-5-6.txt"), Some((5, 0, 6)));
        assert_eq!(order_of("crash-5-6-10.txt"), Some((5, 10, 6)));
        assert!(order_of("crash-5-6-2.txt") < order_of("crash-5-6-10.txt"));
        assert!(order_of("crash-5-6.txt") < order_of("crash-5-6-1.txt"));
        assert!(order_of("crash-5-90.txt") < order_of("crash-6-1.txt"));
        // Eleven reports of one process in one second: the newest is the
        // last written, and the one dropped is the first (no number).
        let dir = scratch("second");
        for i in 0..=KEPT_REPORTS {
            write(&dir, "worker", &format!("panic {i}"), T, 9);
        }
        let all = list(&dir);
        assert_eq!(all.len(), KEPT_REPORTS);
        assert_eq!(all[0].file, "crash-1798000000-9-10.txt");
        assert_eq!(all[0].first_line, format!("panic {KEPT_REPORTS}"));
        assert_eq!(all[1].file, "crash-1798000000-9-9.txt");
        assert_eq!(all[KEPT_REPORTS - 1].file, "crash-1798000000-9-1.txt");
        assert!(!dir.join("crash-1798000000-9.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_main_thread_reports_are_pending_stops() {
        let dir = scratch("main");
        write(&dir, "main", "the window stopped", T, 1);
        write(&dir, "<unnamed>", "a task stopped", T + 1, 1);
        write(&dir, "worker", "a chunk stopped", T + 2, 1);
        assert_eq!(list(&dir).len(), 3);
        let pending = pending_stops(&dir);
        assert_eq!(pending.len(), 1, "{pending:?}");
        assert_eq!(pending[0].first_line, "the window stopped");
        assert!(pending[0].stopped_openstation());
        // No folder: nothing, and no error.
        assert!(pending_stops(&dir.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pending_until_marked_seen() {
        let dir = scratch("seen");
        write(&dir, "main", "first stop", T, 1);
        assert_eq!(pending_stops(&dir).len(), 1);
        // Asking again changes nothing.
        assert_eq!(pending_stops(&dir).len(), 1);
        mark_seen(&dir, T + 10).unwrap();
        assert!(pending_stops(&dir).is_empty());
        // The report itself stays listed.
        assert_eq!(list(&dir).len(), 1);
        // A later stop is offered again, the seen one not.
        write(&dir, "main", "second stop", T + 20, 1);
        let pending = pending_stops(&dir);
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].first_line, "second stop");
        // The mark never moves back: an older mark (a window that offered
        // an earlier stop) leaves the later one.
        mark_seen(&dir, T + 30).unwrap();
        mark_seen(&dir, T + 5).unwrap();
        assert!(pending_stops(&dir).is_empty());
        assert_eq!(seen_until(&dir), T + 30);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_show_refuses_paths() {
        let dir = scratch("show");
        let path = write(&dir, "main", "shown", T, 3);
        let name = path.file_name().unwrap().to_str().unwrap().to_owned();
        assert!(read_report(&dir, &name).unwrap().contains("message: shown"));
        assert!(read_report(&dir, &format!(" {name} ")).is_ok());
        for bad in [
            "../crash-1798000000-3.txt",
            "..\\crash-1798000000-3.txt",
            "sub/crash-1798000000-3.txt",
            "C:crash-1798000000-3.txt",
            "/etc/passwd",
        ] {
            let e = read_report(&dir, bad).unwrap_err();
            assert!(e.0.contains("not a path"), "{bad}: {e}");
        }
        let e = read_report(&dir, "settings.txt").unwrap_err();
        assert!(e.0.contains("not a crash report's name"), "{e}");
        let e = read_report(&dir, "crash-1-2.txt").unwrap_err();
        assert!(
            e.0.starts_with("there is no crash report crash-1-2.txt"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
