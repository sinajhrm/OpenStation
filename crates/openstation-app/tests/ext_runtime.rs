//! Python extensions as real processes (M8-4a2-1): the handshake, runs
//! through the engine and through `--exec`, a raise and a crash with their
//! tracebacks, three crashes, Cancel of a hang, secrets kept out of an
//! extension's log, and the job objects that end a process tree (Windows).
//!
//! These tests need a Python 3.10 or newer: the one `OPENSTATION_PYTHON`
//! names, else `python` (or `python3`) on PATH, resolved to the real
//! interpreter (`sys.executable`) first. Without one they fail with a
//! sentence naming `OPENSTATION_PYTHON`, unless `OPENSTATION_TEST_SKIP_PYTHON=1`
//! is set: then they say that they did not run (docs/decisions.md, package
//! M8-4a2-1). Everything happens in temporary folders; no network is used.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use openstation_app::api::{self, ApiError, Call, Ctx, Outcome};
use openstation_app::ext::{ExtPaths, Sandbox};
use openstation_app::hook::AppAutomation;
use openstation_app::jobs::Progress;
use openstation_app::settings::Settings;
use openstation_app::state::AppState;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The real interpreter of `program -c "import sys; print(sys.executable)"`.
fn resolved(program: &str) -> Option<PathBuf> {
    let out = Command::new(program)
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    p.is_file().then_some(p)
}

/// The Python these tests use (see the module comment); `None` only when
/// skipping is asked for.
fn python() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("OPENSTATION_PYTHON")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return resolved(&p.to_string_lossy()).or(Some(p));
    }
    if let Some(p) = resolved("python").or_else(|| resolved("python3")) {
        return Some(p);
    }
    if std::env::var("OPENSTATION_TEST_SKIP_PYTHON").as_deref() == Ok("1") {
        eprintln!("not run: no Python (OPENSTATION_TEST_SKIP_PYTHON=1)");
        return None;
    }
    panic!(
        "these tests need Python 3.10 or newer: set OPENSTATION_PYTHON to a python program, or \
         put python on PATH (OPENSTATION_TEST_SKIP_PYTHON=1 skips them, and progress.md must \
         then say so)"
    );
}

/// The demo extension: every kind of behaviour the tests need.
const DEMO: &str = r#"# /// script
# requires-python = ">=3.10"
# dependencies = []
# [tool.openstation]
# access = "edit"
# title = "Demo"
# ///
import os
import sys
import time
from typing import Annotated

from openstation import Cancelled, cancelled, command, on, station, test, ui


@command(ribbon=("home", "Demo", "Hello", "target"), menus=["part"])
def hello(count: Annotated[int, "how many times"] = 1):
    """Say how many parts the station has."""
    ui.progress(1, 1, "counting")
    return "hello x%d: %d parts, pid %d" % (count, len(station.parts()), os.getpid())


@command(edits=False)
def boom():
    """Raise."""
    return 1 / 0


@command(edits=False)
def die():
    """End the process."""
    print("simulated crash: about to end", file=sys.stderr, flush=True)
    os._exit(3)


@command(edits=False)
def hang():
    """Never end."""
    while True:
        time.sleep(0.05)


@command(edits=False)
def polite():
    """Stop when cancelled."""
    while not cancelled():
        time.sleep(0.02)
    raise Cancelled()


@command(edits=False)
def shout(text: str):
    """Print a text to the log."""
    print("the text is " + text, flush=True)
    return "said"


@command
def flip_all():
    """Flip every target."""
    station.run("target.flip targets=@all")
    return "flipped"


@on("selection")
def seen(data):
    pass


@test
def counts():
    assert len(station.parts()) > 0
"#;

/// A read-only extension that tries an edit.
const READER: &str = r#"# /// script
# dependencies = []
# ///
from openstation import command, station


@command
def flip():
    """Try to flip every target."""
    station.run("target.flip targets=@all")
    return "flipped"
"#;

/// A station, settings with the Developer section on, and a temporary
/// extensions folder with the demo extensions.
struct Lab {
    root: PathBuf,
    paths: ExtPaths,
    settings: Settings,
    app: AppAutomation,
}

impl Lab {
    fn new(tag: &str, python: &Path) -> Self {
        let root = std::env::temp_dir().join(format!(
            "openstation-extrt-{tag}-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let paths = ExtPaths::temp(&root);
        std::fs::create_dir_all(&paths.extensions).unwrap();
        std::fs::write(paths.extensions.join("demo.py"), DEMO).unwrap();
        std::fs::write(paths.extensions.join("reader.py"), READER).unwrap();
        let mut settings = Settings::in_memory();
        settings.set_ext_sandbox(Some(Sandbox {
            paths: paths.clone(),
            env: BTreeMap::from([(
                "OPENSTATION_PYTHON".to_owned(),
                python.display().to_string(),
            )]),
        }));
        settings.set_dev_enabled(true).unwrap();
        Self {
            root,
            paths,
            settings,
            app: AppAutomation::new(AppState::demo()),
        }
    }

    fn run(&mut self, line: &str) -> Result<Outcome, ApiError> {
        let mut ctx = Ctx {
            app: &mut self.app,
            settings: Some(&mut self.settings),
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
    }

    fn pid(&self, name: &str) -> Option<u32> {
        let host = self.app.ext.as_ref()?;
        host.process(name).map(|p| p.process().pid())
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        if let Some(h) = self.app.ext.take() {
            h.stop_all();
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn handshake_reports_contributions_and_a_run_reads_and_edits_the_station() {
    let Some(py) = python() else { return };
    let mut lab = Lab::new("handshake", &py);
    let listed = lab.run("ext.list").unwrap();
    assert!(
        listed
            .rows
            .iter()
            .any(|r| r.starts_with("demo - not started, access edit")),
        "{listed:?}"
    );
    // The first run starts the process: its handshake reports the commands.
    let o = lab.run("ext.run line=\"x.demo.hello count=2\"").unwrap();
    assert!(o.message.starts_with("hello x2: "), "{o:?}");
    let parts = lab.app.state.station.objects().len();
    assert!(parts > 0);
    let reg = lab.app.ext.as_ref().unwrap().registry();
    let demo = reg.ext("demo").unwrap();
    let names: Vec<&str> = demo
        .contributions
        .commands
        .iter()
        .map(|d| d.name.as_str())
        .collect();
    for want in [
        "x.demo.hello",
        "x.demo.boom",
        "x.demo.die",
        "x.demo.hang",
        "x.demo.polite",
        "x.demo.shout",
        "x.demo.flip-all",
    ] {
        assert!(names.contains(&want), "{want} in {names:?}");
    }
    let hello = reg.command("x.demo.hello").unwrap();
    assert_eq!(hello.summary, "Say how many parts the station has.");
    assert_eq!(hello.params[0].key, "count");
    assert_eq!(hello.params[0].help, "how many times");
    assert_eq!(hello.ribbon.as_ref().unwrap().group, "Demo");
    assert_eq!(hello.menus, ["part"]);
    assert!(hello.edits, "access edit: commands edit by default");
    assert_eq!(demo.contributions.events.len(), 1);
    assert_eq!(demo.contributions.tests, ["counts"]);
    assert!(
        demo.contributions.problems.is_empty(),
        "{:?}",
        demo.contributions.problems
    );
    let listed = lab.run("ext.list").unwrap();
    assert!(
        listed
            .rows
            .iter()
            .any(|r| r.starts_with("demo - running, access edit, commands x.demo.hello")),
        "{listed:?}"
    );
    // The same process serves the next run.
    let pid = lab.pid("demo").unwrap();
    lab.run("ext.run line=x.demo.hello").unwrap();
    assert_eq!(lab.pid("demo"), Some(pid));
    // The engine's refusals of its arguments, in its words.
    let e = lab
        .run("ext.run line=\"x.demo.hello cuont=2\"")
        .unwrap_err();
    assert_eq!(
        e.message,
        "x.demo.hello has no argument cuont= (it takes count)"
    );
    let e = lab
        .run("ext.run line=\"x.demo.hello count=many\"")
        .unwrap_err();
    assert_eq!(e.message, "count=many is not a whole number");
    let e = lab.run("ext.run line=x.demo.nothing").unwrap_err();
    assert!(
        e.message
            .starts_with("demo has no command nothing (it has x.demo.hello"),
        "{e}"
    );
    // An edit through the extension: one undo step per engine command.
    let before = lab.app.state.journal.undo_len();
    let o = lab.run("ext.run line=x.demo.flip-all").unwrap();
    assert_eq!(o.message, "flipped");
    assert_eq!(lab.app.state.journal.undo_len(), before + 1);
    // A read-only extension cannot edit: its call is refused, nothing changes.
    let e = lab.run("ext.run line=x.reader.flip").unwrap_err();
    assert!(
        e.message
            .contains("AccessDenied: reader declared read access: it cannot run target.flip"),
        "{e}"
    );
    assert_eq!(lab.app.state.journal.undo_len(), before + 1);
    // Switched off: its process ends, its commands are refused; on again:
    // it starts on the next use.
    let pid = lab.pid("demo").unwrap();
    lab.run("ext.disable name=demo").unwrap();
    assert_eq!(lab.pid("demo"), None);
    assert!(
        !alive(pid),
        "the switched-off extension's process {pid} runs on"
    );
    let e = lab.run("ext.run line=x.demo.hello").unwrap_err();
    assert_eq!(e.message, "demo is switched off (ext.enable name=demo)");
    let listed = lab.run("ext.list").unwrap();
    assert!(
        listed
            .rows
            .iter()
            .any(|r| r.starts_with("demo - switched off")),
        "{listed:?}"
    );
    lab.run("ext.enable name=demo").unwrap();
    lab.run("ext.run line=x.demo.hello").unwrap();
    // The Developer section switched off: every extension process ends.
    // (This test binary runs in its own process: the network guard's
    // switches it sets reach no other test.)
    let pid = lab.pid("demo").unwrap();
    lab.run("dev.enable on=false").unwrap();
    assert!(lab.app.ext.is_none());
    assert!(
        !alive(pid),
        "the extension's process {pid} outlived the switch"
    );
    let e = lab.run("ext.list").unwrap_err();
    assert_eq!(e.message, api::DEV_OFF_RUN);
}

#[test]
fn a_raise_and_a_crash_show_the_traceback_and_openstation_goes_on() {
    let Some(py) = python() else { return };
    let mut lab = Lab::new("crash", &py);
    lab.run("ext.run line=x.demo.hello").unwrap();
    let pid = lab.pid("demo").unwrap();
    // A raise: the traceback comes back, the process goes on.
    let e = lab.run("ext.run line=x.demo.boom").unwrap_err();
    assert!(e.message.starts_with("demo: ZeroDivisionError"), "{e}");
    assert!(
        e.message.contains("Traceback (most recent call last)"),
        "{e}"
    );
    assert_eq!(lab.pid("demo"), Some(pid));
    // A crash: the end of its error stream, then the next call starts it.
    let e = lab.run("ext.run line=x.demo.die").unwrap_err();
    assert!(e.message.starts_with("demo stopped unexpectedly"), "{e}");
    assert!(e.message.contains("simulated crash: about to end"), "{e}");
    assert_eq!(lab.pid("demo"), None);
    let o = lab.run("ext.run line=x.demo.hello").unwrap();
    assert!(o.message.starts_with("hello x1"), "{o:?}");
    assert_ne!(lab.pid("demo"), Some(pid));
    // The log keeps the traceback.
    let log = lab.run("ext.log name=demo lines=200").unwrap();
    assert!(
        log.rows.iter().any(|r| r.contains("ZeroDivisionError")),
        "{log:?}"
    );
}

#[test]
fn three_crashes_stop_an_extension_until_it_is_reloaded() {
    let Some(py) = python() else { return };
    let mut lab = Lab::new("three", &py);
    for _ in 0..3 {
        let e = lab.run("ext.run line=x.demo.die").unwrap_err();
        assert!(e.message.starts_with("demo stopped unexpectedly"), "{e}");
    }
    let e = lab.run("ext.run line=x.demo.hello").unwrap_err();
    assert!(
        e.message
            .starts_with("demo was stopped after 3 crashes within 60 s"),
        "{e}"
    );
    let listed = lab.run("ext.list").unwrap();
    assert!(
        listed
            .rows
            .iter()
            .any(|r| r.starts_with("demo - stopped after crashes")),
        "{listed:?}"
    );
    let o = lab.run("ext.reload name=demo").unwrap();
    assert!(
        o.rows.iter().any(|r| r.starts_with("Reloaded demo: ")),
        "{o:?}"
    );
    lab.run("ext.run line=x.demo.hello").unwrap();
}

/// Run `line` while another thread presses Cancel after `after`; how long
/// the run went on after the press, and its result.
fn cancelled_run(
    lab: &mut Lab,
    line: &str,
    after: Duration,
) -> (Duration, Result<Outcome, ApiError>) {
    let progress = Arc::new(Progress::new());
    let p = Arc::clone(&progress);
    let pressed = Arc::new(std::sync::Mutex::new(None::<Instant>));
    let at = Arc::clone(&pressed);
    let presser = std::thread::spawn(move || {
        std::thread::sleep(after);
        *at.lock().unwrap() = Some(Instant::now());
        p.cancel();
    });
    let result = openstation_app::ext::with_progress(progress, || lab.run(line));
    let ended = Instant::now();
    presser.join().unwrap();
    let pressed = pressed.lock().unwrap().unwrap();
    (ended.duration_since(pressed), result)
}

#[test]
fn cancel_ends_a_hang_within_four_seconds_and_a_polite_extension_at_once() {
    let Some(py) = python() else { return };
    let mut lab = Lab::new("cancel", &py);
    lab.run("ext.run line=x.demo.hello").unwrap();
    let pid = lab.pid("demo").unwrap();
    // A hang: killed after the grace time, the station unchanged.
    let before = lab.app.state.journal.undo_len();
    let (took, r) = cancelled_run(
        &mut lab,
        "ext.run line=x.demo.hang",
        Duration::from_millis(500),
    );
    assert_eq!(r.unwrap_err().message, api::RUN_CANCELLED);
    assert!(took < Duration::from_secs(4), "{took:?}");
    assert_eq!(lab.pid("demo"), None, "the hanging process was ended");
    assert_eq!(lab.app.state.journal.undo_len(), before);
    // It starts again on the next use.
    lab.run("ext.run line=x.demo.hello").unwrap();
    assert_ne!(lab.pid("demo"), Some(pid));
    // An extension that checks cancelled() stops by itself, and lives on.
    let pid = lab.pid("demo").unwrap();
    let (took, r) = cancelled_run(
        &mut lab,
        "ext.run line=x.demo.polite",
        Duration::from_millis(300),
    );
    assert_eq!(r.unwrap_err().message, api::RUN_CANCELLED);
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert_eq!(lab.pid("demo"), Some(pid));
}

#[test]
fn a_secret_printed_by_an_extension_is_masked_in_its_log() {
    let Some(py) = python() else { return };
    let mut lab = Lab::new("secret", &py);
    let secret = format!("osk-ext-{}", mcp::random_hex());
    ai_core::secrets::Redactor::register(&secret);
    let o = lab
        .run(&format!("ext.run line=\"x.demo.shout text={secret}\""))
        .unwrap();
    assert_eq!(o.message, "said");
    // The line reaches the log (the extension's print), masked.
    let deadline = Instant::now() + Duration::from_secs(10);
    let file = lab.paths.logs.join("demo.log");
    let mask = ai_core::secrets::Redactor::MASK;
    let text = loop {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        if text.contains("the text is") || Instant::now() > deadline {
            break text;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(text.contains(&format!("the text is {mask}")), "{text}");
    assert!(!text.contains(&secret), "the secret is in the log file");
    let log = lab.run("ext.log name=demo").unwrap();
    assert!(!log.rows.iter().any(|r| r.contains(&secret)));
    assert!(log.rows.iter().any(|r| r.contains(mask)), "{log:?}");
}

#[test]
fn exec_runs_an_extension_headless_and_leaves_no_process_behind() {
    let Some(py) = python() else { return };
    let profile = std::env::temp_dir().join(format!(
        "openstation-extrt-exec-{}-{}",
        std::process::id(),
        mcp::random_hex()
    ));
    let home = profile.join("home");
    std::fs::create_dir_all(&home).unwrap();
    // The settings folder and the extensions folder of every system in the
    // temporary profile (Windows: APPDATA; Linux: XDG_CONFIG_HOME; macOS:
    // HOME), the Developer section on.
    let folders = if cfg!(target_os = "macos") {
        vec![
            home.join("Library")
                .join("Application Support")
                .join("OpenStation"),
        ]
    } else if cfg!(windows) {
        vec![profile.join("OpenStation")]
    } else {
        vec![profile.join("openstation")]
    };
    for f in &folders {
        std::fs::create_dir_all(f.join("extensions")).unwrap();
        std::fs::write(f.join("settings.txt"), "dev_enabled = on\n").unwrap();
        std::fs::write(f.join("extensions").join("demo.py"), DEMO).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_openstation-app"))
        .args(["--exec", "ext.run line=\"x.demo.hello count=3\""])
        .env("APPDATA", &profile)
        .env("LOCALAPPDATA", profile.join("local"))
        .env("XDG_CONFIG_HOME", &profile)
        .env("XDG_DATA_HOME", profile.join("local"))
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("OPENSTATION_PYTHON", &py)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stdout:\n{stdout}\nstderr:\n{stderr}");
    let line = stdout
        .lines()
        .find(|l| l.contains("hello x3: "))
        .unwrap_or_else(|| panic!("stdout:\n{stdout}\nstderr:\n{stderr}"));
    // The extension's process ended with OpenStation's.
    let pid: u32 = line.rsplit("pid ").next().unwrap().trim().parse().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        !alive(pid),
        "the extension's process {pid} outlived OpenStation"
    );
    let _ = std::fs::remove_dir_all(&profile);
}

/// Whether a process with this id runs (asked of the system's own tools).
fn alive(pid: u32) -> bool {
    if cfg!(windows) {
        let out = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
    } else {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .status()
            .is_ok_and(|s| s.success())
    }
}

#[cfg(windows)]
mod jobs {
    use super::*;
    use openstation_app::procjob::ProcJob;
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;

    #[test]
    fn job_object_kills_the_child_on_close() {
        let Some(py) = python() else { return };
        let mut child = Command::new(&py)
            .args(["-c", "import time; time.sleep(60)"])
            .spawn()
            .unwrap();
        let job = ProcJob::attach(&child).unwrap();
        assert!(job.holds(&child));
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut ended = None;
        while Instant::now() < deadline {
            if let Some(s) = child.try_wait().unwrap() {
                ended = Some(s);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if ended.is_none() {
            let _ = child.kill();
        }
        let _ = child.wait();
        assert!(ended.is_some(), "the child outlived its job");
    }

    #[test]
    fn job_object_kills_grandchildren() {
        let Some(py) = python() else { return };
        let grandchild = "import subprocess, sys, time; \
             p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)']); \
             print(p.pid, flush=True); time.sleep(60)";
        let mut child = Command::new(&py)
            .args(["-c", grandchild])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let job = ProcJob::attach(&child).unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let grand: u32 = line.trim().parse().unwrap();
        let own = child.id();
        assert!(alive(grand) && alive(own));
        drop(job);
        let deadline = Instant::now() + Duration::from_secs(5);
        while (alive(grand) || alive(own)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!alive(own), "the child outlived its job");
        assert!(!alive(grand), "the grandchild outlived the job");
        let _ = child.wait();
    }

    #[test]
    fn killing_one_extension_leaves_the_other() {
        let Some(py) = python() else { return };
        let echo = "import sys\nfor line in sys.stdin:\n    print(line.strip(), flush=True)";
        let start = || {
            let child = Command::new(&py)
                .args(["-c", echo])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let job = ProcJob::attach(&child).unwrap();
            (child, job)
        };
        let (mut one, job_one) = start();
        let (mut two, job_two) = start();
        job_one.terminate().unwrap();
        let _ = one.wait();
        let mut input = two.stdin.take().unwrap();
        writeln!(input, "still here").unwrap();
        let mut line = String::new();
        BufReader::new(two.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "still here");
        drop(input);
        drop(job_two);
        let _ = two.wait();
    }

    #[test]
    fn an_extension_process_runs_in_its_job() {
        let Some(py) = python() else { return };
        let mut lab = Lab::new("injob", &py);
        lab.run("ext.run line=x.demo.hello").unwrap();
        let host = lab.app.ext.clone().unwrap();
        assert!(host.process("demo").unwrap().process().in_job());
    }
}
