//! The diagnostics bundle: one UTF-8 text file a user reads before sending
//! it for support (Help, Save diagnostics; `diagnostics`,
//! `diagnostics.save`). It is made only when the user asks and is a file
//! on this computer: OpenStation never sends it anywhere.
//!
//! What it holds, in order: when it was made; the version and build; the
//! system; the settings (no ports, no paths; only a count of AI providers,
//! and the key store is never read); the network guard's switches and the
//! counts of its attempts (no hosts, ports or programs); what is open
//! (counts; names only when asked, a file only by its name, never a full
//! path or a coordinate); crash reports; the log's tail of this run and of
//! the run before, its named text (the status bar's lines, failed
//! commands' details, routines and task labels) only when asked and then
//! with its numbers masked ([`shown_log_line`]). Every line passes
//! [`super::redact::line`] once more, which also cuts every path to its
//! base name.

use super::log::{Logger, file_tail, level_word, run_files};
use super::{redact, run_summary, utc_text};
use crate::hook::AppAutomation;
use crate::settings::Settings;
use rapid_core::diag::Severity;
use station_model::scene::ObjectKind;

/// The lines of the previous run's log the bundle shows.
pub const PREVIOUS_RUN_LINES: usize = 100;

/// Names shown per kind when names are asked for.
const MOST_NAMES: usize = 50;

/// What a bundle is made from.
pub struct BundleInput<'a> {
    /// The station or backup, the last run, the diagnostics folders.
    pub app: &'a AppAutomation,
    /// The window's settings (`None` without a window: read from the
    /// settings folder when the run has one).
    pub settings: Option<&'a Settings>,
    /// The graphics adapter, when a window named it.
    pub gpu: Option<String>,
    /// Names of parts, paths, modules and the file are shown.
    pub names: bool,
    /// Lines of this run's log.
    pub log_lines: usize,
    /// When it is made (ms since 1970).
    pub now_ms: u64,
}

fn on(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}

/// The settings section's lines.
fn settings_lines(input: &BundleInput<'_>) -> Vec<String> {
    let read;
    let (s, from_file): (&Settings, bool) = match input.settings {
        Some(s) => (s, false),
        None => {
            // Without a window: the settings file of this run's folder,
            // only read (never the user's when the run keeps none).
            let Some(dirs) = &input.app.diag else {
                return vec!["not read: this run keeps its settings in memory".to_owned()];
            };
            let text = std::fs::read_to_string(dirs.root.join("settings.txt")).unwrap_or_default();
            let mut parsed = Settings::parse(&text);
            parsed.ai = crate::assistant::AiSettings::load(Some(dirs.root.clone()));
            read = parsed;
            (&read, true)
        }
    };
    let mut rows = vec![
        format!("theme: {}", s.theme().id()),
        format!("interface size: {:.0} %", s.scale() * 100.0),
        format!("mouse: {}", s.nav().id()),
        format!("local API: {}", on(s.api_server())),
        format!("MCP for AI applications: {}", on(s.mcp_server())),
        format!("use the assistant: {}", on(s.ai_enabled())),
        format!("AI clients may: {}", s.ai_mode().id()),
        format!("log detail: {}", level_word(s.log_level())),
        // Only how many: the key store is never asked.
        format!("AI providers set up: {}", s.ai.providers.len()),
    ];
    if from_file {
        rows.push("(read from the settings file; no window in this run)".to_owned());
    }
    rows
}

/// The network section's lines.
fn network_lines() -> Vec<String> {
    let p = netguard::policy();
    let list = netguard::attempts();
    let allowed = list.iter().filter(|a| a.allowed).count();
    vec![
        format!(
            "switches: assistant {}, local API {}, MCP {}, MCP bridge {}, extensions {}",
            on(p.assistant),
            on(p.local_api),
            on(p.mcp),
            on(p.mcp_process),
            on(p.extensions)
        ),
        format!(
            "attempts this run: {allowed} allowed, {} refused (net.report lists them)",
            list.len() - allowed
        ),
    ]
}

/// Up to [`MOST_NAMES`] names, comma-separated, with how many more.
fn name_list(names: &[String]) -> String {
    let shown: Vec<&str> = names.iter().take(MOST_NAMES).map(String::as_str).collect();
    let more = names.len().saturating_sub(MOST_NAMES);
    if more == 0 {
        shown.join(", ")
    } else {
        format!("{} and {more} more", shown.join(", "))
    }
}

/// The section about what is open.
fn open_lines(input: &BundleInput<'_>) -> Vec<String> {
    let app = input.app;
    let s = &app.state;
    let mut rows = Vec::new();
    let what = if s.cell.is_some() {
        "a controller backup"
    } else if s.station_path.is_some() {
        "a station file (.ostation)"
    } else if s.station_name.is_some() {
        "a new station, not saved yet"
    } else if s.robot.is_some() {
        "the built-in demo station"
    } else {
        "an empty station"
    };
    rows.push(format!("what: {what}"));
    rows.push(format!(
        "robot: {}",
        s.robot
            .as_ref()
            .map_or_else(|| "none".to_owned(), |r| r.model.name.clone())
    ));
    let objects = s.station.objects();
    let parts: Vec<String> = objects
        .iter()
        .filter(|o| {
            matches!(
                o.kind,
                ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle
            )
        })
        .map(|o| o.name.clone())
        .collect();
    let mut names: Vec<(&str, Vec<String>)> = vec![("parts", parts.clone())];
    if let Some(cell) = &s.cell {
        let moves: usize = cell.build.routines.iter().map(|r| r.moves.len()).sum();
        rows.push(format!(
            "backup: RobotWare {}, {} modules ({} edited), {} routines, {} targets, {} work \
             objects, {moves} moves",
            cell.robotware.as_deref().unwrap_or("unknown"),
            cell.modules.len(),
            cell.modules.iter().filter(|m| m.is_changed()).count(),
            cell.build.routines.len(),
            cell.build.targets.len(),
            cell.build.frames.len(),
        ));
        rows.push(format!("parts in the cell: {}", parts.len()));
        let warnings = cell
            .build
            .diagnostics
            .iter()
            .filter(|d| d.severity != Severity::Error)
            .count();
        rows.push(format!(
            "program: {}, {} error(s), {warnings} other note(s)",
            if cell.build.is_clean() {
                "builds"
            } else {
                "does not build"
            },
            cell.build.errors()
        ));
        names.push((
            "routines",
            cell.build.routines.iter().map(|r| r.name.clone()).collect(),
        ));
        names.push((
            "modules",
            cell.modules.iter().map(|m| m.file_name.clone()).collect(),
        ));
        names.push((
            "work objects",
            cell.build.frames.iter().map(|f| f.name.clone()).collect(),
        ));
    } else {
        let wobjs: Vec<String> = objects
            .iter()
            .filter(|o| o.kind == ObjectKind::WorkObject)
            .map(|o| o.name.clone())
            .collect();
        let moves: usize = s.program.paths.iter().map(|p| p.rows.len()).sum();
        rows.push(format!(
            "station: {} parts, {} work objects, {} targets, {} paths, {moves} moves",
            parts.len(),
            wobjs.len(),
            s.station.targets().len(),
            s.program.paths.len(),
        ));
        // What the station runs (its paths' text, or its code as written),
        // as every station run and `program.check` build it.
        let runs = match s.program.runs {
            crate::program::RunsFrom::Code => "its RAPID code as written",
            crate::program::RunsFrom::Paths => "the code its paths generate",
        };
        rows.push(match crate::program::build_station(s) {
            Ok(b) => {
                let errors = b
                    .diagnostics
                    .iter()
                    .filter(|d| d.severity == Severity::Error)
                    .count();
                format!(
                    "program: {}, {errors} error(s), {} other note(s); runs {runs}",
                    if b.is_clean() {
                        "builds"
                    } else {
                        "does not build"
                    },
                    b.diagnostics.len() - errors
                )
            }
            // The reason can name things: only that it failed.
            Err(_) => format!(
                "program: cannot be written (no robot, a path the robot cannot take, or no \
                 code yet); runs {runs}"
            ),
        });
        names.push((
            "paths",
            s.program.paths.iter().map(|p| p.name.clone()).collect(),
        ));
        names.push(("work objects", wobjs));
    }
    rows.push(match &app.last_sim {
        Some(sim) => format!(
            "last simulation: {}, {} build note(s)",
            run_summary(&sim.report),
            sim.diagnostics.len()
        ),
        None => "last simulation: none in this run".to_owned(),
    });
    if input.names {
        if let Some(n) = &s.station_name {
            rows.push(format!("station name: {n}"));
        }
        let file = s
            .cell
            .as_ref()
            .map(|c| c.origin.as_path())
            .or(s.station_path.as_deref())
            .and_then(std::path::Path::file_name)
            .map(|n| n.to_string_lossy().into_owned());
        if let Some(f) = file {
            rows.push(format!("file: {f}"));
        }
        for (kind, list) in &names {
            if !list.is_empty() {
                rows.push(format!("{kind}: {}", name_list(list)));
            }
        }
    } else {
        rows.push("names left out (names=true adds them)".to_owned());
    }
    rows
}

/// The crash reports section: how many, and the newest one's time, thread,
/// first line (its numbers written `#`, as named text is: a message can
/// carry a value) and place. `crash.list` and `crash.show` show them
/// whole.
fn crash_lines(input: &BundleInput<'_>) -> Vec<String> {
    let Some(folder) = input.app.crash_folder() else {
        return vec!["not looked for: this run has no diagnostics folder".to_owned()];
    };
    let reports = super::crash::list(&folder);
    match reports.first() {
        None => vec!["none".to_owned()],
        Some(newest) => vec![
            format!(
                "{} report(s), the newest written {} UTC",
                reports.len(),
                utc_text(newest.when_s.saturating_mul(1000))
            ),
            format!(
                "newest: thread {}, {} (at {}){}",
                newest.thread,
                mask_numbers(&newest.first_line),
                newest.location,
                if newest.stopped_openstation() {
                    "; it stopped OpenStation"
                } else {
                    "; OpenStation went on"
                }
            ),
            format!(
                "{} of them stopped OpenStation (crash.list lists them, crash.show name= shows one)",
                reports.iter().filter(|r| r.stopped_openstation()).count()
            ),
        ],
    }
}

/// What a left-out message says.
pub const LEFT_OUT: &str = "(left out: names=true shows it)";

/// What a number in a named text becomes.
const NUMBER_MASK: char = '#';

/// `text` with every number that stands on its own (not part of a name
/// such as `Target_10` or `v1000`) written as `#`: a coordinate never
/// reaches the bundle.
fn mask_numbers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev: Option<char> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let starts = c.is_ascii_digit() && prev.is_none_or(|p| !(p.is_alphanumeric() || p == '_'));
        if !starts {
            out.push(c);
            prev = Some(c);
            continue;
        }
        // The digits, and a decimal part when a digit follows the point.
        let mut last = c;
        loop {
            match chars.peek() {
                Some(d) if d.is_ascii_digit() => {
                    last = *d;
                    chars.next();
                }
                Some('.') => {
                    let mut ahead = chars.clone();
                    ahead.next();
                    if ahead.peek().is_some_and(char::is_ascii_digit) {
                        chars.next();
                        last = '.';
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        out.push(NUMBER_MASK);
        prev = Some(last);
    }
    out
}

/// A log line as the bundle shows it. Named text is the whole message of
/// a line from one of [`super::NAMED_TARGETS`] (the status bar, a failed
/// command's details) and whatever stands between the
/// [`super::NAME_MARKS`] (a routine, a task's label, a provider's error):
/// without `names` it is left out; with `names` it stays, its numbers
/// written as `#`. The time, the level and the target always stay, so the
/// order of what happened can still be read.
#[must_use]
pub fn shown_log_line(line: &str, names: bool) -> String {
    // `YYYY-MM-DD HH:MM:SS.mmm LEVEL target: message`.
    let head_len = "YYYY-MM-DD HH:MM:SS.mmm ".len();
    let parsed = line.get(head_len..).and_then(|rest| {
        let level_end = rest.find(' ')?;
        let after_level = rest.get(level_end..)?;
        let target_at = level_end + (after_level.len() - after_level.trim_start().len());
        let colon = rest.get(target_at..)?.find(": ")? + target_at;
        let target = rest.get(target_at..colon)?;
        (!target.is_empty() && !target.contains(' ')).then_some((head_len + colon + 2, target))
    });
    let Some((message_at, target)) = parsed else {
        return line.to_owned();
    };
    let (head, message) = line.split_at(message_at);
    let message = if super::NAMED_TARGETS.contains(&target) {
        if names {
            mask_numbers(message)
        } else {
            LEFT_OUT.to_owned()
        }
    } else {
        named_spans(message, names)
    };
    format!("{head}{message}")
}

/// `message` with each span between the name marks left out (`‹…›`), or
/// with its numbers masked when names are shown.
fn named_spans(message: &str, names: bool) -> String {
    let (open, close) = super::NAME_MARKS;
    let mut out = String::with_capacity(message.len());
    let mut rest = message;
    while let Some(start) = rest.find(open) {
        let inner_at = start + open.len_utf8();
        let (before, after) = rest.split_at(inner_at);
        out.push_str(before);
        // An unclosed mark hides the rest of the line.
        let (inner, tail) = match after.find(close) {
            Some(end) => after.split_at(end),
            None => (after, ""),
        };
        if names {
            out.push_str(&mask_numbers(inner));
        } else {
            out.push('…');
        }
        out.push(close);
        rest = tail.get(close.len_utf8()..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// The bundle's text.
#[must_use]
pub fn bundle_text(input: &BundleInput<'_>, logger: &Logger) -> String {
    let mut out: Vec<String> = vec![
        "OpenStation diagnostics".to_owned(),
        format!("made {} UTC", utc_text(input.now_ms)),
        "Read it before you send it: it holds no keys, no full paths (files by their names \
         only) and no coordinates. Names of your things, the status bar's lines and the \
         details of failed commands only with names=true, and their numbers then show as #."
            .to_owned(),
    ];
    let mut section = |title: &str, rows: Vec<String>| {
        out.push(String::new());
        out.push(format!("[{title}]"));
        out.extend(rows);
    };
    section(
        "versions",
        vec![
            super::version_line(),
            format!("build: {}, {}", super::profile(), super::target_text()),
        ],
    );
    section(
        "system",
        vec![
            format!(
                "system: {} {}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
            format!(
                "processors: {}",
                std::thread::available_parallelism().map_or(0, std::num::NonZero::get)
            ),
            format!(
                "graphics: {}",
                input
                    .gpu
                    .as_deref()
                    .unwrap_or("not known (no window in this run)")
            ),
        ],
    );
    section("settings", settings_lines(input));
    section("network", network_lines());
    section("open", open_lines(input));
    section("crash reports", crash_lines(input));
    let shown = |lines: Vec<String>| -> Vec<String> {
        lines
            .iter()
            .map(|l| shown_log_line(l, input.names))
            .collect()
    };
    let tail = shown(logger.tail(input.log_lines));
    section(
        "log of this run",
        if tail.is_empty() {
            vec!["(no lines)".to_owned()]
        } else {
            tail
        },
    );
    if let Some(dirs) = &input.app.diag {
        let logs = dirs.logs();
        let previous = logger.previous_file(&logs).or_else(|| {
            run_files(&logs)
                .pop()
                .filter(|_| logger.file_path().is_none())
        });
        if let Some(prev) = previous {
            let lines = shown(file_tail(&prev, PREVIOUS_RUN_LINES));
            section(
                "log of the run before",
                if lines.is_empty() {
                    vec!["(no lines)".to_owned()]
                } else {
                    lines
                },
            );
        }
    }
    let mut text: String = out
        .iter()
        .map(|l| redact::line(l))
        .collect::<Vec<_>>()
        .join("\n");
    text.push('\n');
    text
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::api::{self, Call, Ctx};
    use crate::diag::DiagDirs;
    use crate::state::AppState;
    use ::log::Level;
    use ai_core::secrets::{MemoryStore, SecretStore};
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fixed instant: 2026-12-21 09:05:07.042 UTC.
    const T: u64 = (20_808 * 86_400 + 9 * 3600 + 5 * 60 + 7) * 1000 + 42;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-bundle-{name}-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run(app: &mut AppAutomation, settings: Option<&mut Settings>, line: &str) {
        let mut ctx = Ctx { app, settings };
        api::run(&mut ctx, &Call::parse(line).unwrap()).unwrap_or_else(|e| panic!("{line}: {e}"));
    }

    fn input<'a>(
        app: &'a AppAutomation,
        settings: Option<&'a Settings>,
        names: bool,
    ) -> BundleInput<'a> {
        BundleInput {
            app,
            settings,
            gpu: Some("Test adapter (Vulkan)".to_owned()),
            names,
            log_lines: 400,
            now_ms: T,
        }
    }

    /// The program row describes what the station runs: for a station that
    /// runs its code as written, that code's build (M4-d1a), not the text
    /// its paths generate.
    #[test]
    fn bundle_program_row_is_what_the_station_runs() {
        let program_row = |app: &AppAutomation| {
            let text = bundle_text(&input(app, None, false), &Logger::with_caps(10, 1024));
            text.lines()
                .find(|l| l.starts_with("program: "))
                .map(str::to_owned)
                .unwrap_or_else(|| panic!("no program row in\n{text}"))
        };
        let mut app = AppAutomation::new(AppState::demo());
        app.state.sync_to_rapid().unwrap();
        {
            let code = app.state.rapid.as_mut().unwrap();
            code.text = code
                .text
                .replacen("PROC main()\n", "PROC main()\n        ) := ;\n", 1);
        }
        // The paths' text builds.
        let row = program_row(&app);
        assert!(row.starts_with("program: builds, 0 error(s)"), "{row}");
        assert!(row.ends_with("runs the code its paths generate"), "{row}");
        // The code as written does not, and the row says so.
        run(&mut app, None, "program.runs from=code");
        let row = program_row(&app);
        assert!(row.starts_with("program: does not build, "), "{row}");
        assert!(
            !row.starts_with("program: does not build, 0 error(s)"),
            "{row}"
        );
        assert!(row.ends_with("runs its RAPID code as written"), "{row}");
        // With no code yet it cannot be written.
        app.state.rapid = None;
        let row = program_row(&app);
        assert!(row.starts_with("program: cannot be written"), "{row}");
    }

    #[test]
    fn bundle_has_versions_station_counts_and_log_tail() {
        let mut app = AppAutomation::new(AppState::demo());
        run(&mut app, None, "simulate");
        let settings = Settings::in_memory();
        let logger = Logger::with_caps(100, 1024);
        logger.write_at(T, Level::Info, "status", "Simulated main");
        logger.write_at(T + 1, Level::Warn, "api", "move (targets) failed");
        logger.write_at(
            T + 1,
            Level::Warn,
            "api.detail",
            "move targets=Nothing failed: no such target",
        );
        let text = bundle_text(&input(&app, Some(&settings), false), &logger);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "OpenStation diagnostics");
        assert_eq!(lines[1], "made 2026-12-21 09:05:07.042 UTC");
        for want in [
            "[versions]",
            &crate::diag::version_line(),
            "graphics: Test adapter (Vulkan)",
            "[settings]",
            "use the assistant: off",
            "log detail: info",
            "AI providers set up: 0",
            "[network]",
            "[open]",
            "what: the built-in demo station",
            "[crash reports]",
            "[log of this run]",
            // The status bar's line and a failure's details: left out
            // without names=true; the command's outline stays.
            "2026-12-21 09:05:07.042 INFO  status: (left out: names=true shows it)",
            "2026-12-21 09:05:07.043 WARN  api: move (targets) failed",
            "2026-12-21 09:05:07.043 WARN  api.detail: (left out: names=true shows it)",
        ] {
            assert!(lines.contains(&want), "missing {want:?} in\n{text}");
        }
        let robot = app.state.robot.as_ref().unwrap().model.name.clone();
        assert!(
            lines.contains(&format!("robot: {robot}").as_str()),
            "{text}"
        );
        // The demo station: Table and Plate, wobj_plate, Target_10 … 40 and
        // Path_10.
        let s = &app.state;
        let moves: usize = s.program.paths.iter().map(|p| p.rows.len()).sum();
        assert!(moves >= 3, "{moves}");
        let counts = format!("station: 2 parts, 1 work objects, 4 targets, 1 paths, {moves} moves");
        assert!(
            lines.contains(&counts.as_str()),
            "missing {counts:?} in\n{text}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("program: builds, 0 error(s)")),
            "{text}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("last simulation: ok, ") && l.contains("s of robot time")),
            "{text}"
        );
        assert!(!text.contains("Simulated main"), "{text}");
        assert!(!text.contains("no such target"), "{text}");
        // The tail's length is the caller's (with names, the lines whole).
        let short = bundle_text(
            &BundleInput {
                log_lines: 2,
                ..input(&app, Some(&settings), true)
            },
            &logger,
        );
        assert!(!short.contains("Simulated main"), "{short}");
        assert!(short.contains("api: move (targets) failed"), "{short}");
        assert!(
            short.contains("api.detail: move targets=Nothing failed: no such target"),
            "{short}"
        );
    }

    #[test]
    fn named_log_text_only_when_asked() {
        let cases = [
            // A status line: left out, or whole with its numbers masked.
            (
                "2026-12-21 09:05:07.042 INFO  status: Created target Target_10 at (1200.000, \
                 -300.5, 500) mm.",
                "2026-12-21 09:05:07.042 INFO  status: (left out: names=true shows it)",
                "2026-12-21 09:05:07.042 INFO  status: Created target Target_10 at (#, -#, #) mm.",
            ),
            // A failed command's details.
            (
                "2026-12-21 09:05:07.042 WARN  api.detail: target.create name=T1 x=1200 y=3.5: \
                 no work object wobj9",
                "2026-12-21 09:05:07.042 WARN  api.detail: (left out: names=true shows it)",
                "2026-12-21 09:05:07.042 WARN  api.detail: target.create name=T1 x=# y=#: no \
                 work object wobj9",
            ),
            // A run: its routine between the marks; the summary stays.
            (
                "2026-12-21 09:05:07.042 INFO  sim: run of ‹PickPart_2› ended: ok, 12.500 s of \
                 robot time, 0 error(s), 42 instructions",
                "2026-12-21 09:05:07.042 INFO  sim: run of ‹…› ended: ok, 12.500 s of robot \
                 time, 0 error(s), 42 instructions",
                "2026-12-21 09:05:07.042 INFO  sim: run of ‹PickPart_2› ended: ok, 12.500 s of \
                 robot time, 0 error(s), 42 instructions",
            ),
            // A task's label with a number in it; an unclosed mark hides the
            // rest of the line.
            (
                "2026-12-21 09:05:07.042 INFO  task: finished after 1.5 s: ‹Moving 3 target(s) \
                 by 25 mm›",
                "2026-12-21 09:05:07.042 INFO  task: finished after 1.5 s: ‹…›",
                "2026-12-21 09:05:07.042 INFO  task: finished after 1.5 s: ‹Moving # target(s) \
                 by # mm›",
            ),
            (
                "2026-12-21 09:05:07.042 WARN  ai: assistant request failed: ‹no reply from 10.0",
                "2026-12-21 09:05:07.042 WARN  ai: assistant request failed: ‹…›",
                "2026-12-21 09:05:07.042 WARN  ai: assistant request failed: ‹no reply from #›",
            ),
            // Lines with nothing named, and lines that are not log lines.
            (
                "2026-12-21 09:05:07.042 DEBUG api: target.create (name, x, y)",
                "2026-12-21 09:05:07.042 DEBUG api: target.create (name, x, y)",
                "2026-12-21 09:05:07.042 DEBUG api: target.create (name, x, y)",
            ),
            ("(no lines)", "(no lines)", "(no lines)"),
        ];
        for (line, without, with) in cases {
            assert_eq!(shown_log_line(line, false), without, "{line}");
            assert_eq!(shown_log_line(line, true), with, "{line}");
        }
    }

    #[test]
    fn a_close_mark_inside_a_name_does_not_end_its_span() {
        // A task's label that holds the close mark, then a word the user
        // typed: without names the whole label is left out.
        let label = format!("Cell {} Planted_Q7 folder", super::super::NAME_MARKS.1);
        let line = format!(
            "2026-12-21 09:05:07.042 INFO  task: started: {}",
            super::super::named(&label)
        );
        let without = shown_log_line(&line, false);
        assert_eq!(
            without, "2026-12-21 09:05:07.042 INFO  task: started: ‹…›",
            "{line}"
        );
        assert!(!without.contains("Planted_Q7"), "{without}");
        // With names: the label, its marks shown as plain angle brackets.
        let with = shown_log_line(&line, true);
        assert!(with.contains("‹Cell > Planted_Q7 folder›"), "{with}");
    }

    #[test]
    fn names_only_when_asked() {
        let app = AppAutomation::new(AppState::demo());
        let settings = Settings::in_memory();
        let logger = Logger::with_caps(10, 1024);
        let without = bundle_text(&input(&app, Some(&settings), false), &logger);
        let with = bundle_text(&input(&app, Some(&settings), true), &logger);
        for name in ["Table", "Plate", "Path_10", "wobj_plate"] {
            assert!(
                !without.contains(name),
                "{name} without names=true:\n{without}"
            );
            assert!(with.contains(name), "{name} with names=true:\n{with}");
        }
        assert!(without.contains("names left out (names=true adds them)"));
        // No coordinates either way: no target's position is written.
        assert!(!with.contains("Target_10 at"), "{with}");
    }

    #[test]
    fn no_full_paths_in_bundle() {
        let dir = scratch("paths");
        let station = dir.join("cell-under-test.ostation");
        crate::archive::save_file(&AppState::demo(), &station).unwrap();
        let mut app = AppAutomation::new(AppState::demo());
        app.state.station_path = Some(station.clone());
        app.diag = Some(DiagDirs::new(dir.clone()));
        let settings = Settings::in_memory();
        let logger = Logger::with_caps(10, 1024);
        // A status line with the whole path, as the window writes them.
        logger.write_at(
            T,
            Level::Info,
            "status",
            &format!("Saved {}", station.display()),
        );
        // Paths outside the home, settings and temporary folders (a drive,
        // a server share, a leading slash), a status line with a target's
        // coordinates, and a failed call with a path and numbers.
        for (n, line) in (1u64..).zip([
            r"Cannot open Z:\Robots\Customer Q\cell-z.ostation: not found",
            r"Cannot open \\fileserver-q\cells\cell-unc.ostation",
            "Saved /srv/customer-q/cells/cell-root.ostation.",
            "Created target Target_10 at (86420.975, 300.000, 500.000) mm.",
        ]) {
            logger.write_at(T + n, Level::Warn, "status", line);
        }
        logger.write_at(
            T + 9,
            Level::Warn,
            "api.detail",
            r"open path=Y:\Customer Q\other.ostation x=75310.5: cannot read",
        );
        let text = bundle_text(&input(&app, Some(&settings), true), &logger);
        let folder = dir.display().to_string();
        assert!(!text.contains(&folder), "{folder} in\n{text}");
        // No folder, server or coordinate, with names or without.
        let without = bundle_text(&input(&app, Some(&settings), false), &logger);
        for t in [&text, &without] {
            for leak in [
                "Z:",
                "Y:",
                "Robots",
                "Customer",
                "customer-q",
                "fileserver",
                "/srv",
                "86420",
                "75310",
            ] {
                assert!(!t.contains(leak), "{leak} in\n{t}");
            }
        }
        // The file by its name only, and the log lines by base names.
        assert!(text.contains("file: cell-under-test.ostation"), "{text}");
        assert!(text.contains("what: a station file (.ostation)"), "{text}");
        assert!(
            text.lines().any(|l| l.contains("status: Saved <temp>")
                && (l.ends_with("…\\cell-under-test.ostation")
                    || l.ends_with("…/cell-under-test.ostation"))),
            "{text}"
        );
        for want in [
            "status: Cannot open cell-z.ostation: not found",
            "status: Cannot open cell-unc.ostation",
            "status: Saved cell-root.ostation.",
            "status: Created target Target_10 at (#, #, #) mm.",
            "api.detail: open path=other.ostation x=#: cannot read",
        ] {
            assert!(text.contains(want), "missing {want:?} in\n{text}");
        }
        // Without names=true: neither the files' nor the target's names.
        for name in [
            "cell-z",
            "cell-unc",
            "cell-root",
            "other.ostation",
            "Target_10",
        ] {
            assert!(!without.contains(name), "{name} in\n{without}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bundle_reports_the_assistant_switch_and_network_counts() {
        let app = AppAutomation::new(AppState::demo());
        let mut settings = Settings::in_memory();
        settings.set_ai_enabled(true).unwrap();
        // One program start this run, always allowed and recorded.
        netguard::check(
            netguard::Purpose::Spawn,
            netguard::Reach::Spawn {
                program: "bundle-test".to_owned(),
            },
        )
        .unwrap();
        let logger = Logger::with_caps(10, 1024);
        let text = bundle_text(&input(&app, Some(&settings), false), &logger);
        assert!(text.contains("\nuse the assistant: on\n"), "{text}");
        let switches = text
            .lines()
            .find(|l| l.starts_with("switches: assistant "))
            .unwrap_or_else(|| panic!("{text}"));
        assert!(switches.contains(", extensions "), "{switches}");
        let attempts = text
            .lines()
            .find_map(|l| l.strip_prefix("attempts this run: "))
            .unwrap_or_else(|| panic!("{text}"));
        let allowed: usize = attempts
            .split(' ')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("{attempts}"));
        assert!(allowed >= 1, "{attempts}");
        // No program's name, host or port.
        assert!(!text.contains("bundle-test"), "{text}");
    }

    /// A key store that counts every read.
    struct Counting {
        inner: MemoryStore,
        reads: Arc<AtomicUsize>,
    }

    impl SecretStore for Counting {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.inner.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), String> {
            self.inner.set(name, value)
        }
        fn delete(&self, name: &str) -> Result<(), String> {
            self.inner.delete(name)
        }
    }

    #[test]
    fn bundle_never_reads_the_key_store() {
        let dir = scratch("keys");
        let reads = Arc::new(AtomicUsize::new(0));
        let store = Arc::new(Counting {
            inner: MemoryStore::default(),
            reads: Arc::clone(&reads),
        });
        let mut settings = Settings::in_memory();
        settings.ai = crate::assistant::AiSettings::with_store(Some(dir.clone()), store);
        let mut app = AppAutomation::new(AppState::demo());
        run(
            &mut app,
            Some(&mut settings),
            "ai.provider.add id=x kind=anthropic url=http://127.0.0.1:9 model=m",
        );
        run(
            &mut app,
            Some(&mut settings),
            "ai.key provider=x key=osk-bundle-keystore-5e4d3c2b",
        );
        // The store works and counts (the test can fail).
        let before = reads.load(Ordering::SeqCst);
        assert!(settings.ai.secrets().get("probe").unwrap().is_none());
        assert_eq!(reads.load(Ordering::SeqCst), before + 1);
        let before = reads.load(Ordering::SeqCst);
        let logger = Logger::with_caps(10, 1024);
        let text = bundle_text(&input(&app, Some(&settings), true), &logger);
        assert_eq!(
            reads.load(Ordering::SeqCst),
            before,
            "the bundle read the key store"
        );
        assert!(text.contains("AI providers set up: 1"), "{text}");
        assert!(!text.contains("osk-bundle-keystore-5e4d3c2b"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn headless_bundle_reads_settings_and_logs_of_its_folder_only() {
        let dir = scratch("headless");
        std::fs::write(
            dir.join("settings.txt"),
            "theme = light\nlog_level = debug\n",
        )
        .unwrap();
        let logs = dir.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("openstation-20261220-080000-11.log"),
            "2026-12-20 08:00:00.000 INFO  openstation: the run before\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("crashes")).unwrap();
        std::fs::write(dir.join("crashes").join("crash-1798000000-9.txt"), "x").unwrap();
        let mut app = AppAutomation::new(AppState::demo());
        app.diag = Some(DiagDirs::new(dir.clone()));
        let logger = Logger::with_caps(10, 1024);
        let text = bundle_text(&input(&app, None, false), &logger);
        assert!(text.contains("\ntheme: light\n"), "{text}");
        assert!(text.contains("\nlog detail: debug\n"), "{text}");
        assert!(text.contains("(read from the settings file"), "{text}");
        assert!(text.contains("[log of the run before]"), "{text}");
        assert!(text.contains("openstation: the run before"), "{text}");
        assert!(
            // 1 798 000 000 s is 16 000 s into day 20 810 (2026-12-23).
            text.contains("1 report(s), the newest written 2026-12-23 04:26:40.000 UTC"),
            "{text}"
        );
        // A report as the hook writes it: its thread, first line (numbers
        // as `#`) and place.
        let tail: Vec<String> = Vec::new();
        crate::diag::crash::write_report(
            &dir.join("crashes"),
            &crate::diag::crash::PanicFacts {
                message: "index out of bounds: the len is 3 but the index is 7\nmore",
                location: "crates/openstation-app/src/ui.rs:12:5",
                thread: "main",
                backtrace: "",
                tail: &tail,
            },
            &crate::diag::crash::CrashInfo::of_this_build(),
            1_798_000_060,
            9,
        )
        .unwrap();
        let text = bundle_text(&input(&app, None, false), &logger);
        for want in [
            "\n2 report(s), the newest written 2026-12-23 04:27:40.000 UTC\n",
            "\nnewest: thread main, index out of bounds: the len is # but the index is # (at \
             crates/openstation-app/src/ui.rs:12:5); it stopped OpenStation\n",
            "\n1 of them stopped OpenStation (crash.list lists them",
        ] {
            assert!(text.contains(want), "missing {want:?} in\n{text}");
        }
        // Without a folder nothing is read at all.
        let bare = AppAutomation::new(AppState::demo());
        let text = bundle_text(&input(&bare, None, false), &logger);
        assert!(
            text.contains("not read: this run keeps its settings in memory"),
            "{text}"
        );
        assert!(!text.contains("[log of the run before]"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
