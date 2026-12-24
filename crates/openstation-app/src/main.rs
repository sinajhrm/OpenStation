//! OpenStation entry point.
//!
//! Flags:
//! - `--version` prints the version line (`openstation 0.1.0 (abc1234)`,
//!   `(dev)` for a build not given its commit; `diag::version_line`) and
//!   exits;
//! - `--script <file.oscmd>` runs the file's commands of the OpenStation
//!   API (`openstation_app::api`) without a window, printing what each
//!   did, and exits (1 at the first that fails); `--exec "<commands>"`
//!   runs commands given on the line (`;` between them; `help` lists
//!   them);
//! - `--smoke` opens the window, renders two frames, prints the marker and
//!   exits (E2E scenario SC-M0-01);
//! - `--smoke-shot <file.png>` is `--smoke` plus a screenshot of the last
//!   frame, for headless visual verification;
//! - `--demo-sim [fraction]` (dev) simulates the station program at
//!   startup and parks playback at the fraction (default 0.6), so smoke
//!   screenshots show the TCP trace and a mid-path robot;
//! - `--open <path>` opens a controller backup (folder or `.tar`) or a
//!   `.ostation` at startup (with `--demo-sim`, the backup's entry routine
//!   is simulated), or imports a part (`.step`/`.stp`, `.stl`, `.obj`);
//!   it repeats, in order: a backup, then parts into its cell;
//! - `--sample-cell` opens the synthetic sample backup first (the
//!   toolbar's "Sample cell");
//! - `--place x,y,z` (dev) puts the just-imported part at that world
//!   position (mm);
//! - `--select <name>` (dev) selects a target of the opened backup, so
//!   a screenshot shows its editor, or else a station object, framed;
//! - `--speed-colors` (dev) starts with the TCP trace colored by speed;
//! - `--warm-start` makes runs of the opened backup start where a cycle
//!   ends (the Run tab's "Start from");
//! - `--tab <properties|run|rapid|io|export|robot>` (dev) opens that tab of
//!   the panels (a station's too; `export` is a backup's only), for
//!   verification shots (`edit` = `properties`);
//! - `--tool <select|move|rotate|scale|place>` (dev) starts with that
//!   viewport tool (the toolbar's Q/W/E/R/T);
//! - `--shortcuts` (dev) opens the keyboard-shortcuts window (F1);
//! - `--preferences` (dev) opens the Preferences window (Ctrl+,);
//! - `--theme <dark|light|contrast>` (dev) starts with that theme, kept in
//!   memory only;
//! - `--demo-drag` (dev) drags the selection's gizmo (X arrow, X box or Z
//!   ring, per `--tool`) with scripted mouse events before a
//!   `--smoke-shot`, to verify the mouse path end to end;
//! - `--auto-conf` (dev) opens Auto-configure for the selected routine
//!   (Tools ▸ Auto-configure routine, Ctrl+K), its preview computed;
//! - `--demo-menu <context|recent|hover|hide>` (dev) drives scripted
//!   pointer events before a `--smoke-shot`: the right-click menu on the
//!   selection, File ▸ Open recent, the hover highlight on another part,
//!   or right-click ▸ Hide;
//! - --demo-work <new|newlist|geometry|edges|path|calls|reach|…> (dev) sets
//!   up a scene of the station-building features for a --smoke-shot: the
//!   New station window (newlist: with its robot list open), the Geometry tab on a new station with shapes, edges
//!   picked with the path previewed, that path made and simulated, a
//!   second path to drop it on (calls), or main run with its reach check
//!   (reach); --demo-menu dragcall drags the next-to-last path onto the
//!   last with real pointer events, unsaved / recover show those
//!   questions, clip copies and pastes the demo plate;
//! - `--serve [port]` serves the OpenStation API to programs on this
//!   computer without a window (`openstation_app::server`), until stopped;
//!   MCP too (`POST /mcp`), with the headless rules;
//! - `--mcp` is the MCP server an AI application starts (stdio): it works
//!   in the open window when that takes MCP (Preferences, AI
//!   applications), else in a headless OpenStation (`--open` a station or
//!   backup); `--headless` never uses the window; `--api-file` names the
//!   window's connection file (default: `api.txt` beside the settings);
//! - `--mcp-window` (dev) takes MCP in this window for this run, the
//!   preference unchanged;
//! - `--api <port>` (`--api-file <path>`) serves the local API for this
//!   run (the preference unchanged); with `--smoke-shot` the shot waits for
//!   a client's commands (at most 30 s);
//! - `--perf-log <file>` times every frame's parts and writes the slow
//!   frames (and long edits) to the file; with `--smoke-shot` the window
//!   runs 60 frames first;
//! - `--perf-check` writes the generated test torus (`--triangles N`,
//!   default 1000000; `--unindexed` for three vertices per triangle) to the
//!   temporary folder, imports it as File ▸ Import does, turns the 3D view
//!   in every display mode with vsync off, prints the load time and the
//!   frame intervals per mode with the adapter, then opens the sample
//!   stations (the demo, the demo linked to the sample backup, the demo
//!   with an indexed torus of the same size, at most 1000000 triangles asked
//!   for) as File ▸ Open does and prints
//!   each one's load time until it is drawn with its own verdict (budget
//!   under 1 s), writes everything as JSON to `--perf-out <file>` when
//!   given, and exits 0 when every glTF figure is within its budget and
//!   every station could be measured, else 1 (the launcher's `perf`);
//! - `--run-live` (dev) runs the station opened with `--open` live on the
//!   window's controller, at the pace of the clock, as the Controller
//!   tab's Start does (`controller.load`, `controller.start`); `--speed
//!   <pct>` sets its speed override first, as the tab's slider does
//!   (`controller.speed pct=`); `--run-log <file>` writes the run's
//!   execution log when it ends (`controller.execlog.export`); `--pace-log
//!   <file>` writes one line per frame (wall seconds, virtual seconds since
//!   the start); `--exit-after-run` closes the window when the run has
//!   ended and exits with 0, or 1 when the program stopped with an error or
//!   a file could not be written. Settings stay in memory, as in the other
//!   verification runs;
//! - `--crash-test` (support) stops the window on purpose on its first
//!   frame, to check that a crash report is written into the settings
//!   folder's `crashes` folder (the next start offers it; `crash.list`
//!   lists it). Every run of the window, `--serve` and `--mcp` installs the
//!   crash hook first; `--script`, `--exec` and verification runs write no
//!   report (`--script` and `--exec` read the settings folder's reports in
//!   `crash.list` / `crash.show`).
//!
//! On Windows the optimized program is built for the GUI subsystem: started
//! from Explorer or a shortcut it opens no console window. Before it prints
//! its first line (every line, the window's error and a panic's message
//! included) it attaches to the console of the terminal that started it
//! when its output is not already redirected (`osconsole`), so every flag
//! above prints where it did before; pipes and files (MCP clients, scripts,
//! CI) are used as they are. The debug build keeps its console. To build the
//! optimized program with a console again, remove the `windows_subsystem`
//! attribute below (docs/decisions.md, package REL-b1a).

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use eframe::egui;
use openstation_app::ui::{OpenStationApp, SmokeMode, Startup, TAB_FLAGS, TOOL_FLAGS};
use station_model::scene::DisplayMode;

/// Marker returned by `--smoke` runs for log scraping in CI.
const SMOKE_OK: &str = "smoke: window opened and closed cleanly";

/// Give this run the terminal that started it, once, before its first
/// line: the optimized Windows program has no console of its own
/// (`osconsole`). A window that prints nothing never attaches, so it stays
/// apart from the terminal (closing that does not close the window). A
/// panic's message attaches through the hook `main` installs.
fn terminal() {
    let _ = openstation_app::osconsole::attach_once();
}

/// Print a line to standard output, scrubbed of every secret registered
/// in this run (`ai_core::secrets::Redactor`): every line this program
/// prints goes through here or [`say_err`], so a key typed in a script or
/// sent to `--serve` never shows in its output.
#[allow(clippy::print_stdout)] // the CLI's output
fn say(line: &str) {
    terminal();
    println!("{}", ai_core::secrets::Redactor::scrub(line));
}

/// [`say`] for standard error (errors; the `--mcp` log).
#[allow(clippy::print_stderr)] // the CLI's output
fn say_err(line: &str) {
    terminal();
    eprintln!("{}", ai_core::secrets::Redactor::scrub(line));
}

/// `println!` through [`say`].
macro_rules! say {
    ($($t:tt)*) => {
        say(&format!($($t)*))
    };
}

/// `eprintln!` through [`say_err`].
macro_rules! say_err {
    ($($t:tt)*) => {
        say_err(&format!($($t)*))
    };
}

/// A test hook: with this variable naming a file, the network guard's
/// record of this run (every connection, listener and program start,
/// allowed or refused) is written there as JSON at every exit, and by
/// `--serve` after every request (it is ended by Ctrl+C, which runs no
/// code). It writes only that list, so it is harmless in production.
const NET_REPORT_VAR: &str = "OPENSTATION_NET_REPORT";

/// Write the network report when [`NET_REPORT_VAR`] asks for it.
fn write_net_report() {
    if let Some(path) = std::env::var_os(NET_REPORT_VAR)
        && let Err(e) = std::fs::write(&path, netguard::report_json())
    {
        say_err!(
            "{NET_REPORT_VAR}: cannot write {}: {e}",
            std::path::Path::new(&path).display()
        );
    }
}

/// End the program with `code`, after the network report.
fn exit_with(code: i32) -> ! {
    write_net_report();
    std::process::exit(code)
}

/// The log's detail the preferences on disk name (read only; `None` when
/// there are none).
fn saved_log_level() -> Option<log::LevelFilter> {
    let text = std::fs::read_to_string(openstation_app::settings::default_store()?).ok()?;
    Some(openstation_app::settings::Settings::parse(&text).log_level())
}

/// Start the run's log: in the settings folder when `to_folder` (the
/// window, `--serve`, `--mcp`), else in memory only (smoke runs,
/// `--script` / `--exec`); the first line says how the program runs. A
/// file that cannot be made leaves the log in memory, with a line that
/// says why.
fn start_log(to_folder: bool, mode: &str) {
    use openstation_app::diag;
    let dirs = if to_folder {
        diag::DiagDirs::user_default()
    } else {
        None
    };
    let level = diag::start_level(saved_log_level());
    let started = diag::log::init(dirs.as_ref(), level);
    diag::banner(mode);
    if let Err(e) = started {
        log::warn!(target: "openstation", "{e}; the log is kept in memory only");
    }
}

/// The network guard's switches as the settings on disk set them (all off
/// when there are none): the start of every run without a window.
fn policy_from_settings() {
    netguard::set_policy(
        openstation_app::settings::default_store()
            .map(openstation_app::settings::Settings::load)
            .map_or_else(netguard::Policy::default, |s| s.net_policy()),
    );
}

/// The crash folder of this run, from its flags: the settings folder's
/// `crashes` for the window run normally, `--serve` and `--mcp`; none for
/// `--version`, `--script`, `--exec` and verification runs (they keep
/// their diagnostics in memory, as their log). Read without `env::args`,
/// which would panic on a flag that is not Unicode before the hook exists.
fn crash_folder() -> Option<std::path::PathBuf> {
    let args: Vec<String> = std::env::args_os()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let in_memory = [
        "--version",
        "--script",
        "--exec",
        "--smoke",
        "--smoke-shot",
        "--perf-check",
        "--run-live",
    ];
    if in_memory.iter().any(|f| has(f)) {
        return None;
    }
    openstation_app::diag::DiagDirs::user_default().map(|d| d.crashes())
}

fn main() -> eframe::Result {
    // First of all: a panic from here on leaves a crash report (a file on
    // this computer, never sent), then ends the program as before.
    openstation_app::diag::crash::install(
        crash_folder(),
        openstation_app::diag::crash::CrashInfo::of_this_build(),
    );
    // Then: a panic's message on standard error reaches the terminal that
    // started the optimized Windows program (with or without the crash
    // hook; `osconsole`).
    openstation_app::osconsole::attach_before_panic_message();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version") {
        say(&openstation_app::diag::version_line());
        return Ok(());
    }
    // The OpenStation API without a window: a script file, or commands.
    let script = args
        .iter()
        .position(|a| a == "--script")
        .map(|i| args.get(i + 1).cloned());
    let exec = args
        .iter()
        .position(|a| a == "--exec")
        .map(|i| args.get(i + 1).cloned());
    if script.is_some() || exec.is_some() {
        let text = match (script, exec) {
            (Some(Some(path)), _) => match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    say_err!("{path}: {e}");
                    exit_with(2);
                }
            },
            (_, Some(Some(commands))) => commands,
            _ => {
                say_err!(
                    "--script needs a file of commands, --exec the commands (\"help\" lists \
                     them)"
                );
                exit_with(2);
            }
        };
        start_log(false, "script");
        exit_with(run_headless(&text));
    }
    // MCP for AI applications (they start this): the open window's
    // station when it takes MCP, else a headless one (`--open` a file).
    if args.iter().any(|a| a == "--mcp") {
        // Speaks over standard input and output: an AI application gives
        // pipes (kept as they are); typed into a terminal, it takes that
        // terminal before reading.
        terminal();
        let open = args
            .iter()
            .position(|a| a == "--open")
            .and_then(|i| args.get(i + 1))
            .map(std::path::PathBuf::from);
        let api_file = args
            .iter()
            .position(|a| a == "--api-file")
            .and_then(|i| args.get(i + 1))
            .map(std::path::PathBuf::from);
        start_log(true, "mcp");
        let log = |line: &str| say_err(line);
        match openstation_app::mcpserve::run_stdio(
            open.as_deref(),
            args.iter().any(|a| a == "--headless"),
            api_file.as_deref(),
            &log,
        ) {
            Ok(_) => exit_with(0),
            Err(e) => {
                say_err!("OpenStation MCP: {e}");
                exit_with(1);
            }
        }
    }
    // The OpenStation API for other programs, without a window.
    if let Some(i) = args.iter().position(|a| a == "--serve") {
        let port = match args.get(i + 1).filter(|s| !s.starts_with("--")) {
            Some(p) => match p.parse::<u16>() {
                Ok(p) => p,
                Err(_) => {
                    say_err!(
                        "--serve takes a port number (default {})",
                        openstation_app::server::DEFAULT_PORT
                    );
                    exit_with(2);
                }
            },
            None => openstation_app::server::DEFAULT_PORT,
        };
        let file = args
            .iter()
            .position(|a| a == "--api-file")
            .and_then(|k| args.get(k + 1))
            .map(std::path::PathBuf::from)
            .or_else(openstation_app::server::default_file);
        start_log(true, "serve");
        exit_with(run_server(port, file));
    }
    // Timing of every frame's parts, slow frames written to the file.
    if let Some(i) = args.iter().position(|a| a == "--perf-log") {
        let started = args
            .get(i + 1)
            .map(|p| openstation_app::perf::start(std::path::Path::new(p)));
        if !matches!(started, Some(Ok(()))) {
            say_err!("--perf-log needs a file it can write, e.g. --perf-log frames.txt");
            exit_with(2);
        }
    }
    // Dev/verification: serve the local API for this run (`--api PORT`,
    // its connection file at `--api-file PATH`).
    let api = args.iter().position(|a| a == "--api").map(|i| {
        let port = args
            .get(i + 1)
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(openstation_app::server::DEFAULT_PORT);
        let file = args
            .iter()
            .position(|a| a == "--api-file")
            .and_then(|k| args.get(k + 1))
            .map(std::path::PathBuf::from);
        (port, file)
    });
    let mut smoke = if args.iter().any(|a| a == "--smoke") {
        SmokeMode::Smoke
    } else {
        SmokeMode::Off
    };
    if let Some(i) = args.iter().position(|a| a == "--smoke-shot") {
        match args.get(i + 1) {
            Some(path) => smoke = SmokeMode::Shot(path.into()),
            None => {
                say_err!("--smoke-shot needs a file path, e.g. --smoke-shot shot.png");
                exit_with(2);
            }
        }
    }
    // The perf check: a verification run of its own (the launcher's `perf`).
    let perf_check = if args.iter().any(|a| a == "--perf-check") {
        smoke = SmokeMode::PerfCheck;
        use openstation_app::perf::{TRIANGLES_MAX, TRIANGLES_MIN};
        let triangles = match args.iter().position(|a| a == "--triangles") {
            None => 1_000_000,
            Some(i) => match args.get(i + 1).and_then(|s| s.parse::<u64>().ok()) {
                Some(t) if (TRIANGLES_MIN..=TRIANGLES_MAX).contains(&t) => t,
                _ => {
                    say_err!(
                        "--triangles needs a whole number from {TRIANGLES_MIN} to \
                         {TRIANGLES_MAX}, e.g. --triangles 1000000"
                    );
                    exit_with(2);
                }
            },
        };
        let out = match args.iter().position(|a| a == "--perf-out") {
            None => None,
            Some(i) => match args.get(i + 1) {
                Some(p) if !p.starts_with("--") => Some(std::path::PathBuf::from(p)),
                _ => {
                    say_err!("--perf-out needs a file path, e.g. --perf-out perf.json");
                    exit_with(2);
                }
            },
        };
        Some(openstation_app::perf::CheckSpec {
            triangles,
            indexed: !args.iter().any(|a| a == "--unindexed"),
            out,
        })
    } else {
        None
    };
    // Dev/verification: the opened station run live on the window's
    // controller, as the Controller tab's slider and Start run it.
    let run_live = live_run_flags(&args);
    if run_live.is_some() && smoke == SmokeMode::Off {
        // A verification run: settings in memory, nothing of the user's
        // changed, no question when it closes.
        smoke = SmokeMode::Headless;
    }
    let exit_after_run = run_live.as_ref().is_some_and(|f| f.exit_after_run);
    let is_smoke = matches!(smoke, SmokeMode::Smoke | SmokeMode::Shot(_));
    let is_perf_check = perf_check.is_some();
    // Verification runs keep their log in memory, as their settings.
    start_log(smoke == SmokeMode::Off, "window");
    // Dev/verification flag: preset the global display override so smoke
    // screenshots can exercise each draw path.
    let mut demo_mode = None;
    if let Some(i) = args.iter().position(|a| a == "--demo-mode") {
        demo_mode = match args.get(i + 1).map(String::as_str) {
            Some("shaded") => Some(DisplayMode::Shaded),
            Some("shaded-edges") => Some(DisplayMode::ShadedEdges),
            Some("wireframe") => Some(DisplayMode::Wireframe),
            Some("points") => Some(DisplayMode::Points),
            Some("bbox") => Some(DisplayMode::BoundingBox),
            other => {
                say_err!(
                    "--demo-mode needs one of: shaded, shaded-edges, wireframe, points, bbox \
                     (got {other:?})"
                );
                exit_with(2);
            }
        };
    }
    // Dev/verification flag: simulate at startup so screenshots show the
    // TCP trace without any clicking.
    let mut demo_sim = None;
    if let Some(i) = args.iter().position(|a| a == "--demo-sim") {
        demo_sim = Some(match args.get(i + 1) {
            Some(s) if !s.starts_with("--") => match s.parse::<f64>() {
                Ok(f) if (0.0..=1.0).contains(&f) => f,
                _ => {
                    say_err!("--demo-sim takes an optional playback fraction in 0..=1 (got {s:?})");
                    exit_with(2);
                }
            },
            _ => 0.6,
        });
    }

    // `--open` repeats: a backup or station first, then parts into it.
    let mut open = Vec::new();
    for (i, _) in args.iter().enumerate().filter(|(_, a)| *a == "--open") {
        match args.get(i + 1) {
            Some(path) if !path.starts_with("--") => open.push(std::path::PathBuf::from(path)),
            _ => {
                say_err!(
                    "--open needs a backup folder, .tar, .ostation, or a part file \
                     (.step, .stp, .sat, .stl, .obj, .gltf, .glb)"
                );
                exit_with(2);
            }
        }
    }
    // Dev/verification flag: where to put the just-imported part.
    let mut place = None;
    if let Some(i) = args.iter().position(|a| a == "--place") {
        let parsed: Option<Vec<f64>> = args.get(i + 1).map(|s| {
            s.split(',')
                .map(|v| v.trim().parse::<f64>().unwrap_or(f64::NAN))
                .collect()
        });
        match parsed.as_deref() {
            Some(&[x, y, z]) if x.is_finite() && y.is_finite() && z.is_finite() => {
                place = Some(glam::DVec3::new(x, y, z));
            }
            _ => {
                say_err!("--place needs x,y,z in millimetres, e.g. --place 1340.8,-205.3,490");
                exit_with(2);
            }
        }
    }

    // Dev/verification flag: select a target of the opened backup, so a
    // screenshot shows its editor (or a station object, framed).
    let select = args
        .iter()
        .position(|a| a == "--select")
        .and_then(|i| args.get(i + 1))
        .cloned();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("OpenStation")
            // OpenStation's own icon (drawn by `appicon`), for the title
            // bar, the taskbar and the other windows it opens.
            .with_icon(openstation_app::appicon::window_icon())
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([640.0, 400.0]),
        renderer: eframe::Renderer::Wgpu,
        // The scene renderer depth-tests inside egui's render pass; 32 must
        // match `render::DEPTH_FORMAT` (Depth32Float).
        depth_buffer: 32,
        // Sample count 1; `SceneRenderer::new` in ui.rs matches it.
        multisampling: 0,
        ..Default::default()
    };
    // Dev/verification flag: the cell panel tab to show.
    let mut tab = None;
    if let Some(i) = args.iter().position(|a| a == "--tab") {
        match args.get(i + 1) {
            Some(t) if TAB_FLAGS.contains(&t.as_str()) => tab = Some(t.clone()),
            other => {
                say_err!(
                    "--tab needs one of: {} (got {other:?})",
                    TAB_FLAGS.join(", ")
                );
                exit_with(2);
            }
        }
    }

    // Dev/verification flag: the viewport tool to start with.
    let mut tool = None;
    if let Some(i) = args.iter().position(|a| a == "--tool") {
        match args.get(i + 1) {
            Some(t) if TOOL_FLAGS.contains(&t.as_str()) => tool = Some(t.clone()),
            other => {
                say_err!(
                    "--tool needs one of: {} (got {other:?})",
                    TOOL_FLAGS.join(", ")
                );
                exit_with(2);
            }
        }
    }

    // Dev/verification flag: a scene of the station-building features.
    // Dev/verification flag: the theme to start with (in memory only).
    let mut theme = None;
    if let Some(i) = args.iter().position(|a| a == "--theme") {
        match args.get(i + 1) {
            Some(t) if ["dark", "light", "contrast"].contains(&t.as_str()) => {
                theme = Some(t.clone());
            }
            other => {
                say_err!("--theme needs one of: dark, light, contrast (got {other:?})");
                exit_with(2);
            }
        }
    }
    let mut demo_work = None;
    if let Some(i) = args.iter().position(|a| a == "--demo-work") {
        match args.get(i + 1) {
            Some(m) if openstation_app::ui::DEMO_WORK.contains(&m.as_str()) => {
                demo_work = Some(m.clone());
            }
            other => {
                say_err!(
                    "--demo-work needs one of: {} (got {other:?})",
                    openstation_app::ui::DEMO_WORK.join(", ")
                );
                exit_with(2);
            }
        }
    }

    // Dev/verification flag: open a menu with scripted pointer events.
    let mut demo_menu = None;
    if let Some(i) = args.iter().position(|a| a == "--demo-menu") {
        match args.get(i + 1) {
            Some(m) if openstation_app::ui::DEMO_MENUS.contains(&m.as_str()) => {
                demo_menu = Some(m.clone());
            }
            other => {
                say_err!(
                    "--demo-menu needs one of: {} (got {other:?})",
                    openstation_app::ui::DEMO_MENUS.join(", ")
                );
                exit_with(2);
            }
        }
    }

    let startup = Startup {
        smoke,
        demo_mode,
        demo_sim,
        open,
        place,
        select,
        tool,
        // Dev/verification flag: open the keyboard-shortcuts window.
        shortcuts: args.iter().any(|a| a == "--shortcuts"),
        // Dev/verification flag: open the Preferences window.
        preferences: args
            .iter()
            .any(|a| a == "--preferences" || a == "--preferences-ai"),
        // Dev/verification flag: Preferences scrolled to AI applications.
        preferences_ai: args.iter().any(|a| a == "--preferences-ai"),
        // Dev/verification flag: the ribbon tab to start on.
        ribbon: args
            .iter()
            .position(|a| a == "--ribbon")
            .and_then(|i| args.get(i + 1))
            .cloned(),
        theme,
        // Dev/verification flag: drag the selection's gizmo with scripted
        // mouse events.
        demo_drag: args.iter().any(|a| a == "--demo-drag"),
        // Dev/verification flag: open Auto-configure for the selection's
        // routine.
        auto_conf: args.iter().any(|a| a == "--auto-conf"),
        // Dev/verification flag: start with the speed-colored TCP trace.
        speed_colors: args.iter().any(|a| a == "--speed-colors"),
        // Runs of the opened backup start where a cycle ends.
        warm_start: args.iter().any(|a| a == "--warm-start"),
        tab,
        sample_cell: args.iter().any(|a| a == "--sample-cell"),
        demo_menu,
        demo_work,
        api,
        // MCP on for this run (verification), the preference unchanged.
        mcp: args.iter().any(|a| a == "--mcp-window"),
        perf_check,
        // Stop on purpose on the first frame, to check the crash report.
        crash_test: args.iter().any(|a| a == "--crash-test"),
        run_live,
    };
    let ran = eframe::run_native(
        "OpenStation",
        options,
        Box::new(move |cc| Ok(Box::new(OpenStationApp::new(cc, startup)))),
    );
    // The window closed: what it tried on the network.
    write_net_report();
    // Printed here, not by returning it (std would print it without the
    // terminal attach of the optimized Windows program).
    if let Err(e) = ran {
        say_err!("Error: {e}");
        exit_with(1);
    }
    if is_smoke {
        say!("{SMOKE_OK}");
    }
    if exit_after_run {
        match openstation_app::ui::take_live_run_end() {
            Some(end) => {
                for line in &end.lines {
                    say!("{line}");
                }
                exit_with(i32::from(end.failed));
            }
            None => {
                say_err!("run-live: FAIL - the window closed before the run ended");
                exit_with(1);
            }
        }
    }
    if is_perf_check {
        match openstation_app::perf::take_check_outcome() {
            Some(outcome) => {
                for line in &outcome.lines {
                    say!("{line}");
                }
                exit_with(if outcome.passed { 0 } else { 1 });
            }
            None => {
                say_err!("perf: FAIL - the window closed before the check finished");
                exit_with(1);
            }
        }
    }
    Ok(())
}

/// The flags of a live run (`--run-live`, `--speed <pct>`,
/// `--run-log <file>`, `--pace-log <file>`, `--exit-after-run`); `None`
/// without `--run-live`. A wrong value, or a companion flag without
/// `--run-live`, ends the program with 2 and says what is wrong.
fn live_run_flags(args: &[String]) -> Option<openstation_app::ui::LiveRunFlags> {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let value = |flag: &str| -> Option<String> {
        let i = args.iter().position(|a| a == flag)?;
        match args.get(i + 1) {
            Some(v) if !v.starts_with("--") => Some(v.clone()),
            _ => {
                say_err!("{flag} needs a value, e.g. {flag} {}", flag_example(flag));
                exit_with(2);
            }
        }
    };
    let speed = value("--speed").map(|v| match v.parse::<u8>() {
        Ok(p) if (1..=100).contains(&p) => p,
        _ => {
            say_err!("--speed takes a whole number of percent from 1 to 100 (got {v:?})");
            exit_with(2);
        }
    });
    let flags = openstation_app::ui::LiveRunFlags {
        speed,
        run_log: value("--run-log").map(std::path::PathBuf::from),
        pace_log: value("--pace-log").map(std::path::PathBuf::from),
        exit_after_run: has("--exit-after-run"),
    };
    if has("--run-live") {
        return Some(flags);
    }
    if flags != openstation_app::ui::LiveRunFlags::default() {
        say_err!(
            "--speed, --run-log, --pace-log and --exit-after-run go with --run-live (and --open \
             a station)"
        );
        exit_with(2);
    }
    None
}

/// An example value of a live-run flag, for its message.
fn flag_example(flag: &str) -> &'static str {
    match flag {
        "--speed" => "50",
        "--run-log" => "run.log",
        _ => "pace.txt",
    }
}

/// Serve the OpenStation API to programs on this computer without a
/// window, on an empty station, until the process is stopped (Ctrl+C).
fn run_server(port: u16, file: Option<std::path::PathBuf>) -> i32 {
    use openstation_app::server::{self, Server};
    // The settings' switches, and this run's purpose: the local API and
    // MCP for as long as it runs.
    policy_from_settings();
    netguard::allow(|p| {
        p.local_api = true;
        p.mcp = true;
    });
    let srv = match Server::start(
        port,
        file,
        std::sync::Arc::new(|| {}),
        netguard::Purpose::LocalApi,
    ) {
        Ok(s) => s,
        Err(e) => {
            say_err!("cannot serve on 127.0.0.1:{port}: {e}");
            return 1;
        }
    };
    say!(
        "OpenStation API on 127.0.0.1:{} (send `token <key>` first; the key is in {}). Ctrl+C stops.",
        srv.port(),
        srv.file()
            .map_or_else(|| "memory only".to_owned(), |p| p.display().to_string())
    );
    // MCP too (`POST /mcp`, or `mcp` after the key), headless rules: in
    // Ask mode a change comes back as a preview the client applies.
    srv.set_mcp(true);
    let saved =
        openstation_app::settings::default_store().map(openstation_app::settings::Settings::load);
    // Pictures of the 3D view (`view`) take the saved look.
    if let Some(s) = &saved {
        openstation_app::render::offscreen::use_settings(s);
    }
    let mode = saved.map_or(openstation_app::settings::PermissionMode::Ask, |s| {
        s.ai_mode()
    });
    log::info!(
        target: "openstation",
        "serving the local API and MCP on 127.0.0.1:{}",
        srv.port()
    );
    let mut headless = openstation_app::mcpserve::Headless {
        app: openstation_app::hook::AppAutomation {
            // `diagnostics` reads this run's log and crash folders.
            diag: openstation_app::diag::DiagDirs::user_default(),
            // The user's hooks (`hooks.json` beside the settings).
            hooks: openstation_app::hooks::HookSet::user(),
            // The user's Python extensions, with the Developer section on.
            ext: openstation_app::ext::ExtHost::for_user(),
            ..openstation_app::hook::AppAutomation::default()
        },
        mode,
    };
    // Ctrl+C ends this loop without running any code: the report is kept
    // up to date as it goes.
    write_net_report();
    loop {
        let mut served = false;
        if let Some(request) = srv.next_timeout(std::time::Duration::from_millis(50)) {
            // Secret arguments masked, as the Command line shows them.
            say!("> {}", openstation_app::api::masked_line(&request.text));
            let mut ctx = openstation_app::api::Ctx {
                app: &mut headless.app,
                settings: None,
            };
            server::answer_with(&mut ctx, request);
            served = true;
        }
        while let Some(job) = srv.try_next_job() {
            openstation_app::mcpserve::answer_job(&mut headless, job);
            served = true;
        }
        if served {
            write_net_report();
        }
    }
}

/// Run commands of the OpenStation API on an empty station without a
/// window, printing what each did; 0 when all ran, 1 at the first that
/// failed (the ones before it stay done), 2 when the text cannot be read.
fn run_headless(text: &str) -> i32 {
    use openstation_app::api::{self, Ctx};
    let calls = match api::parse_script(text) {
        Ok(c) => c,
        Err(e) => {
            say_err!("{e}");
            return 2;
        }
    };
    // The network guard follows the settings on disk from the first
    // command (`ai.enable` changes both).
    policy_from_settings();
    // Pictures of the 3D view (`view`, the assistant's `ai.ask`) take the
    // saved look, as under `--mcp` and `--serve`.
    if let Some(s) =
        openstation_app::settings::default_store().map(openstation_app::settings::Settings::load)
    {
        openstation_app::render::offscreen::use_settings(&s);
    }
    let mut app = openstation_app::hook::AppAutomation {
        // `crash.list` / `crash.show` read the settings folder's crash
        // reports (read only: this run installed no hook and writes none).
        crash_reports: openstation_app::diag::DiagDirs::user_default().map(|d| d.crashes()),
        // Source mode's commands work in the user's source folders.
        source: openstation_app::source::Place::User,
        // The user's hooks (`hooks.json` beside the settings).
        hooks: openstation_app::hooks::HookSet::user(),
        // The user's Python extensions, with the Developer section on.
        ext: openstation_app::ext::ExtHost::for_user(),
        ..openstation_app::hook::AppAutomation::default()
    };
    let mut ctx = Ctx {
        app: &mut app,
        settings: None,
    };
    for (line, call) in calls {
        // A call shows masked (`key=••••`).
        say!("> {call}");
        // The user's hooks run around each command (`hook.*`).
        match api::run_hooked(&mut ctx, &call) {
            Ok(outcome) => {
                if !outcome.message.is_empty() {
                    say!("  {}", outcome.message);
                }
                for row in outcome.rows {
                    say!("    {row}");
                }
            }
            Err(e) => {
                say_err!("line {line}: {}: {e}", call.name);
                return 1;
            }
        }
    }
    0
}
