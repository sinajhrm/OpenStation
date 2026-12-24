//! E2E SC-M7-15: another program drives OpenStation through the local API
//! (found through its connection file, refused without the key), and
//! simulations stop when asked — the station's and a backup's.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use openstation_app::api::Ctx;
use openstation_app::hook::AppAutomation;
use openstation_app::imported::{ImportedCell, RunSettings, write_sample_backup};
use openstation_app::program::{self, RunControls};
use openstation_app::server::{self, Server};
use openstation_app::state::AppState;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("openstation-r4-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The local API on a free port of this computer, its connection file at
/// `file` when given. The local API and MCP are allowed in this test
/// process (the network guard; the refusal is tested in a process of its
/// own).
fn start_server(file: Option<std::path::PathBuf>) -> Server {
    netguard::allow(|p| {
        p.local_api = true;
        p.mcp = true;
    });
    Server::start(0, file, Arc::new(|| {}), netguard::Purpose::LocalApi).unwrap()
}

/// What a client reads from the connection file.
fn read_api_file(path: &std::path::Path) -> (u16, String) {
    let text = std::fs::read_to_string(path).unwrap();
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{k} = ")))
            .unwrap()
            .to_owned()
    };
    (get("port").parse().unwrap(), get("token"))
}

#[test]
fn a_program_finds_the_api_through_its_file_and_builds_a_path() {
    let dir = scratch("api");
    let file = dir.join("api.txt");
    let server = start_server(Some(file.clone()));
    let (port, token) = read_api_file(&file);
    assert_eq!(port, server.port());

    // The window's side.
    let worker = std::thread::spawn(move || {
        let mut app = AppAutomation::new(AppState::demo());
        while let Some(r) = server.next_timeout(Duration::from_secs(10)) {
            let done = r.text.starts_with("program.check");
            let mut ctx = Ctx {
                app: &mut app,
                settings: None,
            };
            server::answer_with(&mut ctx, r);
            if done {
                break;
            }
        }
        drop(server);
        app
    });

    let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut w = s;
    let mut ask = |line: &str| -> String {
        w.write_all(format!("{line}\n").as_bytes()).unwrap();
        let mut a = String::new();
        r.read_line(&mut a).unwrap();
        a
    };
    assert!(ask(&format!("token {token}")).contains("ready"));
    // Several commands on one line: the last one's answer.
    let a = ask(
        "target.create name=pA at=1500,0,800; target.create name=pB at=1550,0,800; \
         path.new name=FromApi",
    );
    assert!(a.contains("\"ok\":true") && a.contains("FromApi"), "{a}");
    assert!(ask("path.add path=FromApi target=pA").contains("\"ok\":true"));
    assert!(ask("path.add path=FromApi target=pB kind=j").contains("\"ok\":true"));
    let a = ask("path.add path=FromApi target=nope");
    assert!(
        a.contains("\"ok\":false") && a.contains("no target nope"),
        "{a}"
    );
    let a = ask("program.check");
    assert!(a.contains("builds"), "{a}");
    let app = worker.join().unwrap();
    let i = app.state.program.path_index("FromApi").unwrap();
    assert_eq!(app.state.program.paths[i].rows.len(), 2);
    // The file goes with the server.
    assert!(!file.exists(), "api.txt removed when the server stops");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_wrong_key_gets_nothing_done() {
    let server = start_server(None);
    let s = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut r = BufReader::new(s.try_clone().unwrap());
    let mut w = s;
    // A browser's request to localhost: its first line is not the key.
    // The port speaks HTTP only for MCP (`/mcp`, M8): anything else is
    // refused with an error status.
    w.write_all(b"POST / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\nobject.delete objects=*\n")
        .unwrap();
    let mut a = String::new();
    r.read_line(&mut a).unwrap();
    assert!(a.starts_with("HTTP/1.1 404"), "{a}");
    // Nothing reached the window.
    assert!(server.next_timeout(Duration::from_millis(300)).is_none());
    assert!(server.try_next_job().is_none());
    // With MCP on, the same request is still refused, and `/mcp` without
    // the key too.
    server.set_mcp(true);
    for req in [
        &b"POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n"[..],
        &b"POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\n\r\n{}"[..],
    ] {
        let s = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut w = s;
        w.write_all(req).unwrap();
        let mut a = String::new();
        r.read_line(&mut a).unwrap();
        assert!(
            a.starts_with("HTTP/1.1 404") || a.starts_with("HTTP/1.1 401"),
            "{a}"
        );
    }
    assert!(server.next_timeout(Duration::from_millis(300)).is_none());
    assert!(server.try_next_job().is_none());
}

#[test]
fn simulations_stop_when_asked() {
    // The station's: a stop asked before the first instruction.
    let state = AppState::demo();
    let robot = state.robot.as_ref().unwrap();
    let source = program::generate_source(&state.station, Some(robot), &state.program).unwrap();
    let base = state.station.world_pose(robot.base).unwrap();
    let stop = Arc::new(AtomicBool::new(true));
    let controls = RunControls {
        stop: Some(Arc::clone(&stop)),
        progress_ms: None,
        ..RunControls::default()
    };
    let sim = program::run_source(
        &robot.model,
        base,
        robot.joints,
        source.clone(),
        &state.program.robotware,
        "main",
        &controls,
    )
    .unwrap();
    assert_eq!(
        sim.report.error.unwrap().message,
        virtual_controller::exec::STOPPED
    );
    // Not stopped: it runs to the end.
    stop.store(false, Ordering::Relaxed);
    let sim = program::run_source(
        &robot.model,
        base,
        robot.joints,
        source,
        &state.program.robotware,
        "main",
        &controls,
    )
    .unwrap();
    assert!(sim.report.error.is_none(), "{:?}", sim.report.error);

    // A backup's job: its stop flag ends it.
    let dir = scratch("stop");
    let cell_dir = dir.join("cell");
    write_sample_backup(&cell_dir).unwrap();
    let cell = ImportedCell::open(&cell_dir).unwrap();
    let job = cell.job(&RunSettings::default()).unwrap();
    let flag = job.stop_flag().unwrap();
    flag.store(true, Ordering::Relaxed);
    let (report, _) = job.run();
    assert_eq!(
        report.error.unwrap().message,
        virtual_controller::exec::STOPPED
    );
    let _ = std::fs::remove_dir_all(&dir);
}
