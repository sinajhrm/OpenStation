//! Routine starts of extensions never reach the network (M8-4a2-1): starting
//! an extension, running its command and starting it again ask the network
//! guard only for local program starts (`Purpose::Spawn`), never for Python
//! setup, and no `uv` runs online.
//!
//! One test in its own binary: it asserts an absence on the network guard's
//! list of attempts, which is global to the process. It needs a Python as
//! `ext_runtime.rs` does (`OPENSTATION_PYTHON`, else `python` on PATH;
//! `OPENSTATION_TEST_SKIP_PYTHON=1` skips it and says so).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use netguard::{Purpose, Reach};
use openstation_app::api::{self, Call, Ctx};
use openstation_app::ext::{ExtPaths, Sandbox};
use openstation_app::hook::AppAutomation;
use openstation_app::settings::Settings;
use openstation_app::state::AppState;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

fn resolved(program: &str) -> Option<PathBuf> {
    let out = Command::new(program)
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .ok()?;
    let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    (out.status.success() && p.is_file()).then_some(p)
}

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
        "this test needs Python 3.10 or newer: set OPENSTATION_PYTHON to a python program, or \
         put python on PATH (OPENSTATION_TEST_SKIP_PYTHON=1 skips it)"
    );
}

const HELLO: &str = "# /// script\n# dependencies = []\n# ///\n\
from openstation import command, station\n\n\
@command\ndef hello():\n    \"\"\"Count the parts.\"\"\"\n    return '%d parts' % len(station.parts())\n";

#[test]
fn routine_starts_are_offline() {
    let Some(py) = python() else { return };
    let root = std::env::temp_dir().join(format!(
        "openstation-extoffline-{}-{}",
        std::process::id(),
        mcp::random_hex()
    ));
    let paths = ExtPaths::temp(&root);
    std::fs::create_dir_all(&paths.extensions).unwrap();
    std::fs::write(paths.extensions.join("hello.py"), HELLO).unwrap();
    let mut settings = Settings::in_memory();
    settings.set_ext_sandbox(Some(Sandbox {
        paths,
        env: BTreeMap::from([("OPENSTATION_PYTHON".to_owned(), py.display().to_string())]),
    }));
    settings.set_dev_enabled(true).unwrap();
    // The switches as the settings give them: the Developer section on, so
    // Python setup would be possible with a permit; nothing else.
    netguard::set_policy(settings.net_policy());
    let mut app = AppAutomation::new(AppState::demo());
    let before = netguard::attempts().len();
    for line in [
        "ext.run line=x.hello.hello",
        "ext.reload name=hello",
        "ext.run line=x.hello.hello",
    ] {
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        let o = api::run(&mut ctx, &Call::parse(line).unwrap()).unwrap();
        assert!(!o.message.is_empty(), "{line}");
    }
    if let Some(h) = app.ext.take() {
        h.stop_all();
    }
    let seen: Vec<netguard::Attempt> = netguard::attempts().into_iter().skip(before).collect();
    // The extension's Python was started (twice: before and after the
    // reload), each start a local one.
    let starts = seen
        .iter()
        .filter(|a| matches!(&a.reach, Reach::Spawn { program } if program.to_ascii_lowercase().starts_with("python")))
        .count();
    assert!(
        starts >= 2,
        "{:#?}",
        seen.iter().map(netguard::Attempt::row).collect::<Vec<_>>()
    );
    for a in &seen {
        assert_ne!(a.purpose, Purpose::PythonSetup, "{}", a.row());
        assert!(
            matches!(a.reach, Reach::Spawn { .. }),
            "a connection or listener: {}",
            a.row()
        );
        assert!(a.allowed, "{}", a.row());
        assert_eq!(a.purpose, Purpose::Spawn, "{}", a.row());
    }
    let _ = std::fs::remove_dir_all(&root);
}
