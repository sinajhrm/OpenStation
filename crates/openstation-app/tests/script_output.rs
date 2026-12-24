//! What OpenStation prints when it runs commands without a window
//! (`--script` / `--exec`, and the request log of `--serve`) never shows a
//! key: the calls are shown masked and every line is scrubbed of the
//! secrets registered in the run.
//!
//! The child process gets a temporary profile (its settings folder, home
//! and local folders all inside it) and `OPENSTATION_SECRET_STORE=memory`,
//! so it keeps the key in its own memory: nothing of this computer's
//! settings or credential store is read or written. This test never
//! changes its own environment.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;

/// A fresh, empty folder for this test.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openstation-script-{test}-{}-{}",
        std::process::id(),
        mcp::random_hex()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Every file under `dir` whose bytes hold `needle`.
fn files_holding(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else if std::fs::read(&p)
                .is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle.as_bytes()))
            {
                found.push(p);
            }
        }
    }
    found
}

/// The settings folder `recent::default_store` names for this temporary
/// profile on this system.
fn settings_folder(profile: &Path, home: &Path) -> PathBuf {
    if cfg!(windows) {
        profile.join("OpenStation")
    } else if cfg!(target_os = "macos") {
        home.join("Library")
            .join("Application Support")
            .join("OpenStation")
    } else {
        profile.join("openstation")
    }
}

#[test]
fn script_output_never_shows_a_key() {
    let planted = format!("osk-{}-planted", mcp::random_hex());
    let profile = scratch("profile");
    let home = profile.join("home");
    std::fs::create_dir_all(&home).unwrap();
    // The diagnostics bundle written at the end of the run (REL-a1): the
    // scan below finds the key in it if the redaction lets it through.
    let bundle = profile.join("diag.txt");
    let commands = format!(
        "ai.provider.add id=x kind=anthropic url=http://127.0.0.1:9 model=m; \
         ai.key provider=x key={planted}; ai.provider.list; \
         diagnostics.save path=\"{}\" names=true",
        bundle.display()
    );
    let out = Command::new(env!("CARGO_BIN_EXE_openstation-app"))
        .args(["--exec", &commands])
        // The settings folder of every system, and the home folders, in
        // the temporary profile.
        .env("APPDATA", &profile)
        .env("LOCALAPPDATA", profile.join("local"))
        .env("XDG_CONFIG_HOME", &profile)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("OPENSTATION_SECRET_STORE", "memory")
        // Every call in the log (detail debug), so the bundle's lines
        // hold the call with the key.
        .env("OPENSTATION_LOG", "debug")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "exit {:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status.code()
    );
    // The key is in neither output.
    assert!(!stdout.contains(&planted), "stdout:\n{stdout}");
    assert!(!stderr.contains(&planted), "stderr:\n{stderr}");
    // The call is shown masked, and the key was kept (in memory: the
    // variable kept it out of the system's credential store).
    assert!(
        stdout.contains("> ai.key provider=x key=••••"),
        "stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("the key of x is kept in memory (this run only)"),
        "stdout:\n{stdout}"
    );
    assert!(stdout.contains("key kept"), "stdout:\n{stdout}");
    // The settings were kept in the temporary profile, and no file there
    // holds the key.
    let ai_json = settings_folder(&profile, &home).join("ai.json");
    let json = std::fs::read_to_string(&ai_json).unwrap();
    assert!(json.contains("\"x\""), "{json}");
    // The bundle was written, with the call's outline (no values) in its
    // log lines.
    let text = std::fs::read_to_string(&bundle).unwrap();
    assert!(text.starts_with("OpenStation diagnostics\n"), "{text}");
    assert!(text.contains("DEBUG api: ai.key (provider, key)"), "{text}");
    assert!(stdout.contains("diagnostics saved to diag.txt"), "{stdout}");
    assert_eq!(files_holding(&profile, &planted), Vec::<PathBuf>::new());
    let _ = std::fs::remove_dir_all(&profile);
}

/// `--exec` in a temporary profile (as above), with the network report
/// written to `report`: (exit code, stdout, stderr).
fn exec_in(profile: &Path, commands: &str, report: &Path) -> (Option<i32>, String, String) {
    let home = profile.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_openstation-app"))
        .args(["--exec", commands])
        .env("APPDATA", profile)
        .env("LOCALAPPDATA", profile.join("local"))
        .env("XDG_CONFIG_HOME", profile)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("OPENSTATION_SECRET_STORE", "memory")
        .env("OPENSTATION_NET_REPORT", report)
        .output()
        .unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// "Use the assistant" without a window: off by default, so `ai.test` is
/// refused before any transport; `ai.enable` switches it on in the same
/// run (and keeps it in the profile's settings); `net.report` shows the
/// switches; the report file of every run lists no network attempt.
#[test]
fn the_assistant_switch_works_without_a_window_and_net_report_shows_it() {
    let profile = scratch("switch");
    let report = profile.join("net.json");
    let off = netguard::ASSISTANT_OFF;

    // Off: the provider is set up, the test is refused (the last line, as
    // the run stops at the first failure).
    let (code, stdout, stderr) = exec_in(
        &profile,
        "net.report; ai.provider.add id=x kind=anthropic url=http://127.0.0.1:9 model=m \
         auth=none; ai.test",
        &report,
    );
    assert_eq!(code, Some(1), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stdout.contains("switches: assistant off, local API off, MCP off"),
        "stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("no network attempt in this session"),
        "{stdout}"
    );
    assert!(
        stderr.contains(&format!("ai.test: {off}")),
        "stderr:\n{stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(&report).unwrap(),
        "{\"attempts\":[]}"
    );

    // On, in the same run; then off again, and the test is refused again.
    std::fs::remove_file(&report).unwrap();
    let (code, stdout, stderr) = exec_in(
        &profile,
        "ai.enable; net.report; ai.enable on=false; ai.test",
        &report,
    );
    assert_eq!(code, Some(1), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("the assistant is on"), "{stdout}");
    assert!(
        stdout.contains("switches: assistant on, local API off, MCP off"),
        "stdout:\n{stdout}"
    );
    assert!(stderr.contains(&format!("ai.test: {off}")), "{stderr}");
    assert_eq!(
        std::fs::read_to_string(&report).unwrap(),
        "{\"attempts\":[]}"
    );

    // Kept in the profile: a later run starts with it on.
    let (code, stdout, stderr) = exec_in(&profile, "ai.enable; ai.provider.list", &report);
    assert_eq!(code, Some(0), "stdout:\n{stdout}\nstderr:\n{stderr}");
    let (code, stdout, _) = exec_in(&profile, "net.report", &report);
    assert_eq!(code, Some(0));
    assert!(
        stdout.contains("switches: assistant on, local API off, MCP off"),
        "stdout:\n{stdout}"
    );
    let _ = std::fs::remove_dir_all(&profile);
}

/// The crash commands from `--exec` (REL-a2): a run without a window keeps
/// its log in memory and writes no crash report, but `crash.list` and
/// `crash.show` read the reports of the profile's settings folder (a
/// support script after the window stopped), and only read: no crash
/// folder is made where there was none, and no report is added.
#[test]
fn crash_commands_answer_from_exec() {
    use openstation_app::diag::crash::{CrashInfo, PanicFacts, write_report};
    let profile = scratch("crash");
    let home = profile.join("home");
    let crashes = settings_folder(&profile, &home).join("crashes");
    let report = profile.join("net.json");
    // No reports yet: the answer says so, and nothing is made.
    let (code, stdout, stderr) = exec_in(&profile, "crash.list", &report);
    assert_eq!(code, Some(0), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(stdout.contains("> crash.list"), "{stdout}");
    assert!(stdout.contains("  no crash reports"), "{stdout}");
    let (code, stdout, stderr) = exec_in(&profile, "crash.show name=crash-1-2.txt", &report);
    assert_eq!(code, Some(1), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stderr.contains("crash.show: there is no crash report crash-1-2.txt"),
        "{stderr}"
    );
    assert!(!crashes.exists());
    // A stop of the window in the profile: listed, pending, shown.
    let tail: Vec<String> = Vec::new();
    let facts = PanicFacts {
        message: "the window stopped",
        location: "src/ui.rs:1:2",
        thread: "main",
        backtrace: "",
        tail: &tail,
    };
    write_report(
        &crashes,
        &facts,
        &CrashInfo::of_this_build(),
        1_798_000_000,
        5,
    )
    .unwrap();
    let (code, stdout, stderr) = exec_in(
        &profile,
        "crash.list; crash.list pending=true; crash.show name=crash-1798000000-5.txt",
        &report,
    );
    assert_eq!(code, Some(0), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stdout.contains("1 crash report(s), newest first; 1 stopped OpenStation"),
        "{stdout}"
    );
    assert!(
        stdout.contains("    crash-1798000000-5.txt  2026-12-23 04:26:40 UTC  thread main"),
        "{stdout}"
    );
    assert!(
        stdout.contains("OpenStation stopped 1 time(s) since the reports were last seen"),
        "{stdout}"
    );
    assert!(
        stdout.contains("    message: the window stopped"),
        "{stdout}"
    );
    // Only read: the one report, no `seen` mark.
    let names: Vec<String> = std::fs::read_dir(&crashes)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["crash-1798000000-5.txt"]);
    let _ = std::fs::remove_dir_all(&profile);
}

/// The `--serve` child this test started; ended when the test ends, also
/// when it fails.
struct Served(std::process::Child);

impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn serve_log_never_shows_a_key() {
    use std::io::{BufRead, BufReader, Read, Write};

    let planted = format!("osk-{}-served", mcp::random_hex());
    let profile = scratch("serve");
    let home = profile.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let api_file = profile.join("api.txt");
    let child = Command::new(env!("CARGO_BIN_EXE_openstation-app"))
        // Any free port; the connection file in the temporary profile.
        .args(["--serve", "0", "--api-file"])
        .arg(&api_file)
        .env("APPDATA", &profile)
        .env("LOCALAPPDATA", profile.join("local"))
        .env("XDG_CONFIG_HOME", &profile)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("OPENSTATION_SECRET_STORE", "memory")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut served = Served(child);

    // The port and key, once the server wrote them (30 s at most).
    let started = std::time::Instant::now();
    let (port, token) = loop {
        let text = std::fs::read_to_string(&api_file).unwrap_or_default();
        let field = |name: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(name)?.strip_prefix(" = "))
                .map(str::to_owned)
        };
        if let (Some(p), Some(t)) = (field("port"), field("token")) {
            break (p.parse::<u16>().unwrap(), t);
        }
        assert!(
            started.elapsed() < std::time::Duration::from_secs(30),
            "the server wrote no connection file"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    };

    // A line with a secret argument; the provider does not exist, so the
    // call fails before anything keeps or registers the key.
    let stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(30)))
        .unwrap();
    let mut out = stream.try_clone().unwrap();
    let mut answers = BufReader::new(stream);
    let mut answer = String::new();
    writeln!(out, "token {token}").unwrap();
    answers.read_line(&mut answer).unwrap();
    assert!(answer.contains("\"ok\":true"), "{answer}");
    answer.clear();
    writeln!(out, "ai.key provider=nobody key={planted}").unwrap();
    answers.read_line(&mut answer).unwrap();
    assert!(answer.contains("\"ok\":false"), "{answer}");
    assert!(!answer.contains(&planted), "{answer}");

    // The log line of the request was printed before the answer was sent.
    let _ = served.0.kill();
    let _ = served.0.wait();
    let mut stdout = String::new();
    let mut stderr = String::new();
    if let Some(mut s) = served.0.stdout.take() {
        let _ = s.read_to_string(&mut stdout);
    }
    if let Some(mut s) = served.0.stderr.take() {
        let _ = s.read_to_string(&mut stderr);
    }
    assert!(
        stdout.contains("> ai.key provider=nobody key=••••"),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(!stdout.contains(&planted), "stdout:\n{stdout}");
    assert!(!stderr.contains(&planted), "stderr:\n{stderr}");
    // Nor the local API's own key (registered when the server started).
    assert!(!stdout.contains(&token), "stdout:\n{stdout}");
    drop(served);
    // The run's log file in the profile's settings folder (REL-a1): the
    // failed call is there by its outline and, in its details, masked; no
    // file of the profile holds the planted key or the local API's key.
    let logs = settings_folder(&profile, &home).join("logs");
    let files: Vec<PathBuf> = std::fs::read_dir(&logs)
        .unwrap_or_else(|e| panic!("no log folder {}: {e}", logs.display()))
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    let log = std::fs::read_to_string(&files[0]).unwrap();
    assert!(log.contains("started (serve)"), "{log}");
    assert!(
        log.contains("WARN  api: ai.key (provider, key) failed"),
        "{log}"
    );
    assert!(
        log.contains("WARN  api.detail: ai.key provider=nobody key=•••• failed: "),
        "{log}"
    );
    assert_eq!(files_holding(&profile, &planted), Vec::<PathBuf>::new());
    assert_eq!(files_holding(&logs, &token), Vec::<PathBuf>::new());
    let _ = std::fs::remove_dir_all(&profile);
}

/// `--version` prints exactly the line the About window, the diagnostics
/// bundle and crash reports show (one function builds it), on a line of its
/// own, and nothing else.
#[test]
fn version_flag_prints_the_version_line() {
    let out = Command::new(env!("CARGO_BIN_EXE_openstation-app"))
        .arg("--version")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "exit {:?}", out.status.code());
    assert_eq!(
        stdout.trim_end_matches(['\r', '\n']),
        openstation_app::diag::version_line(),
        "stdout:\n{stdout}"
    );
    assert!(
        stdout.starts_with(&format!("openstation {} (", env!("CARGO_PKG_VERSION"))),
        "{stdout}"
    );
}
