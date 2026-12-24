//! E2E SC-M8-01: OpenStation's MCP server, driven as AI applications drive
//! it — JSON-RPC requests of both spec generations, over the protocol layer
//! a stdio client reaches, over real sockets (HTTP and the window's line
//! bridge), on the demo station and on a controller backup.
//!
//! The worked example (M8 acceptance): "align the program onto the top of
//! the table, offset it 50 mm, and give me the RAPID" through MCP calls
//! only — the name the client gets wrong becomes a question, the change is
//! tried on a copy and waits for the user's approval, then it is one undo
//! step, the RAPID builds and the program simulates.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use mcp::{Handler, Map, NoPeer, Peer, Session, Value, json};
use openstation_app::hook::AppAutomation;
use openstation_app::mcpserve::Headless;
use openstation_app::settings::PermissionMode;
use openstation_app::state::AppState;
use std::io::{BufRead, BufReader, Read, Write};

fn headless(mode: PermissionMode) -> Headless {
    Headless {
        app: AppAutomation::new(AppState::demo()),
        mode,
    }
}

/// A 2026-07-28 request's parameters: `_meta` with the version and the
/// client's capabilities.
fn modern(mut params: Value, elicitation: bool) -> Value {
    let caps = if elicitation {
        json!({"elicitation": {"form": {}}})
    } else {
        json!({})
    };
    params["_meta"] = json!({
        "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
        "io.modelcontextprotocol/clientCapabilities": caps,
        "io.modelcontextprotocol/clientInfo": {"name": "Test client", "version": "1"},
    });
    params
}

fn text(result: &Value) -> String {
    result["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn call(h: &mut Headless, name: &str, args: Value, elicitation: bool) -> Value {
    Session::new()
        .request(
            "tools/call",
            &modern(json!({"name": name, "arguments": args}), elicitation),
            h,
            &mut NoPeer,
        )
        .unwrap()
}

fn target_world(app: &AppAutomation, name: &str) -> glam::DVec3 {
    let id = app.state.target_by_name(name).unwrap();
    app.state.station.target_world_pose(id).unwrap().translation
}

#[test]
fn the_worked_example_through_mcp_calls_only_on_the_demo_station() {
    let mut h = headless(PermissionMode::Ask);
    // What the server is and how to use it.
    let d = Session::new()
        .request(
            "server/discover",
            &modern(json!({}), true),
            &mut h,
            &mut NoPeer,
        )
        .unwrap();
    assert_eq!(d["supportedVersions"][0], mcp::MODERN);
    assert!(d["instructions"].as_str().unwrap().contains("Part.top"));
    // The tools: every engine command (not mcp.*) and view, in a fixed
    // order.
    let l1 = Session::new()
        .request("tools/list", &modern(json!({}), true), &mut h, &mut NoPeer)
        .unwrap();
    let l2 = Session::new()
        .request("tools/list", &modern(json!({}), true), &mut h, &mut NoPeer)
        .unwrap();
    assert_eq!(l1["tools"], l2["tools"]);
    let names: Vec<&str> = l1["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for want in [
        "overview",
        "find",
        "describe",
        "align",
        "move",
        "rapid_read",
        "simulate",
        "reach_check",
        "program_check",
        "view",
        "apply",
    ] {
        assert!(names.contains(&want), "{want} missing");
    }
    assert!(!names.iter().any(|n| n.starts_with("mcp_")));

    // 1. Look.
    let o = call(&mut h, "overview", json!({}), true);
    assert!(text(&o).contains("Table — fixture"), "{}", text(&o));
    let f = call(&mut h, "find", json!({"text": "the table"}), true);
    assert!(text(&f).contains("best: fixture Table"), "{}", text(&f));
    let t = call(&mut h, "describe", json!({"name": "Table"}), true);
    assert!(text(&t).contains("frame Table.top at (1600.0, 0.0, 720.0)"));
    let before = target_world(&h.app, "Target_10");

    // 2. Change: the client misspells the table.
    let args = json!({"paths": "Path_10", "to": "tabel.top", "from": "wobj_plate", "offset": 50});
    let r1 = call(&mut h, "align", args.clone(), true);
    assert_eq!(r1["resultType"], "input_required");
    let (key, q) = r1["inputRequests"]
        .as_object()
        .unwrap()
        .iter()
        .next()
        .unwrap();
    assert_eq!(key, "pick:to:tabel");
    assert_eq!(q["method"], "elicitation/create");
    assert_eq!(
        q["params"]["requestedSchema"]["properties"]["choice"]["enum"][0],
        "Table"
    );
    // The user picks Table; now the change waits for approval.
    let mut p = json!({"name": "align", "arguments": args.clone(), "inputResponses": {
        key.clone(): {"action": "accept", "content": {"choice": "Table"}}
    }});
    let r2 = Session::new()
        .request("tools/call", &modern(p.clone(), true), &mut h, &mut NoPeer)
        .unwrap();
    assert_eq!(r2["resultType"], "input_required");
    let approve = &r2["inputRequests"]["approve"]["params"];
    assert!(
        approve["message"]
            .as_str()
            .unwrap()
            .contains("move by (150.0, 100.0, 40.0) mm"),
        "{approve}"
    );
    assert_eq!(
        target_world(&h.app, "Target_10"),
        before,
        "nothing changed yet"
    );
    // The user applies (the client sends this round's answer and the
    // state the server signed).
    p["requestState"] = r2["requestState"].clone();
    p["inputResponses"] = json!({"approve": {"action": "accept", "content": {"approve": "Apply"}}});
    let r3 = Session::new()
        .request("tools/call", &modern(p, true), &mut h, &mut NoPeer)
        .unwrap();
    assert_eq!(r3["resultType"], "complete");
    assert_eq!(r3["isError"], false, "{}", text(&r3));
    assert_eq!(r3["structuredContent"]["applied"], true);
    let after = target_world(&h.app, "Target_10");
    assert!((after - before - glam::DVec3::new(150.0, 100.0, 40.0)).length() < 1e-6);
    // One undo step.
    assert_eq!(h.app.state.journal.undo_label(), Some("Align"));

    // 3. Check and show.
    let c = call(&mut h, "program_check", json!({}), true);
    assert!(text(&c).starts_with("builds"), "{}", text(&c));
    let s = call(&mut h, "simulate", json!({}), true);
    assert!(text(&s).contains("ran main"), "{}", text(&s));
    let rc = call(&mut h, "reach_check", json!({}), true);
    assert_eq!(rc["isError"], false, "{}", text(&rc));
    let rapid = call(&mut h, "rapid_read", json!({}), true);
    assert!(text(&rapid).contains("MODULE"));
    // Undo takes it back.
    let u = call(&mut h, "undo", json!({}), true);
    assert_eq!(u["resultType"], "input_required", "undo is a change too");
}

/// A 2025 client that answers questions like a person would.
struct Person {
    answers: Vec<Value>,
    asked: Vec<Value>,
}

impl Peer for Person {
    fn can_request(&self) -> bool {
        true
    }
    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        assert_eq!(method, "elicitation/create");
        self.asked.push(params);
        if self.answers.is_empty() {
            Ok(json!({"action": "cancel"}))
        } else {
            Ok(self.answers.remove(0))
        }
    }
}

#[test]
fn questions_reach_the_user_in_every_way() {
    // 2025, the client asks the user: the missing frame, then approval.
    let mut h = headless(PermissionMode::Ask);
    let mut s = Session::new();
    let init = s
        .request(
            "initialize",
            &json!({"protocolVersion": "2025-11-25", "capabilities": {"elicitation": {"form": {}}}, "clientInfo": {"name": "Older client"}}),
            &mut h,
            &mut NoPeer,
        )
        .unwrap();
    assert_eq!(init["protocolVersion"], "2025-11-25");
    let mut person = Person {
        answers: vec![
            json!({"action": "accept", "content": {"to": "Table.top"}}),
            json!({"action": "accept", "content": {"approve": "Apply"}}),
        ],
        asked: Vec::new(),
    };
    let before = target_world(&h.app, "Target_20");
    let r = s
        .request(
            "tools/call",
            &json!({"name": "align", "arguments": {"paths": "Path_10", "from": "wobj_plate", "offset": 50}}),
            &mut h,
            &mut person,
        )
        .unwrap();
    assert_eq!(r["isError"], false, "{}", text(&r));
    assert_eq!(person.asked.len(), 2);
    let to = &person.asked[0]["requestedSchema"]["properties"]["to"]["enum"];
    assert!(
        to.as_array().unwrap().iter().any(|v| v == "Table.top"),
        "{to}"
    );
    assert!(
        person.asked[1]["message"]
            .as_str()
            .unwrap()
            .contains("Older client wants to run")
    );
    assert_ne!(target_world(&h.app, "Target_20"), before);

    // The user cancels: nothing changes.
    let mut nobody = Person {
        answers: Vec::new(),
        asked: Vec::new(),
    };
    let r = s
        .request(
            "tools/call",
            &json!({"name": "move", "arguments": {"paths": "Path_10", "d": [0, 0, 10]}}),
            &mut h,
            &mut nobody,
        )
        .unwrap();
    assert!(text(&r).contains("chose not to apply"), "{}", text(&r));

    // No way to ask (2026 without elicitation, no window): a missing
    // value is said as text, and a change comes back as a preview the
    // client applies once the user agrees.
    let mut h = headless(PermissionMode::Ask);
    let r = call(&mut h, "align", json!({"paths": "Path_10"}), false);
    assert_eq!(r["isError"], true);
    assert!(text(&r).contains("needs to"), "{}", text(&r));
    let before = target_world(&h.app, "Target_10");
    let r = call(
        &mut h,
        "move",
        json!({"paths": "Path_10", "d": [0, 0, 25]}),
        false,
    );
    let id = r["structuredContent"]["preview"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(target_world(&h.app, "Target_10"), before);
    let a = call(&mut h, "apply", json!({"id": id}), false);
    assert_eq!(a["isError"], false, "{}", text(&a));
    assert!((target_world(&h.app, "Target_10").z - before.z - 25.0).abs() < 1e-9);
    // A preview of a station that changed since is refused.
    let r = call(
        &mut h,
        "move",
        json!({"paths": "Path_10", "d": [0, 0, 5]}),
        false,
    );
    let id = r["structuredContent"]["preview"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut ctx = openstation_app::api::Ctx {
        app: &mut h.app,
        settings: None,
    };
    openstation_app::api::run(
        &mut ctx,
        &openstation_app::api::Call::parse("move paths=Path_10 d=1,0,0").unwrap(),
    )
    .unwrap();
    let a = call(&mut h, "apply", json!({"id": id}), false);
    assert!(text(&a).contains("changed since"), "{}", text(&a));

    // Plan mode: proposed, never applied.
    let mut h = headless(PermissionMode::Plan);
    let before = target_world(&h.app, "Target_10");
    let r = call(
        &mut h,
        "move",
        json!({"paths": "Path_10", "d": [0, 0, 25]}),
        true,
    );
    assert_eq!(r["structuredContent"]["applied"], false);
    assert_eq!(target_world(&h.app, "Target_10"), before);
    // Files always ask, even in Auto.
    let mut h = headless(PermissionMode::Auto);
    let r = call(&mut h, "save", json!({"path": "nowhere.ostation"}), true);
    assert_eq!(r["resultType"], "input_required");
}

#[test]
fn resources_and_prompts_over_mcp() {
    let mut h = headless(PermissionMode::Ask);
    let mut s = Session::new();
    let l = s
        .request(
            "resources/list",
            &modern(json!({}), false),
            &mut h,
            &mut NoPeer,
        )
        .unwrap();
    assert!(l["resources"].as_array().unwrap().len() >= 3);
    let r = s
        .request(
            "resources/read",
            &modern(json!({"uri": "openstation://describe/Table"}), false),
            &mut h,
            &mut NoPeer,
        )
        .unwrap();
    assert!(
        r["contents"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Table.top")
    );
    let missing = s
        .request(
            "resources/read",
            &modern(json!({"uri": "openstation://nothing"}), false),
            &mut h,
            &mut NoPeer,
        )
        .unwrap_err();
    assert_eq!(missing.code, mcp::code::INVALID_PARAMS);
    let p = s
        .request(
            "prompts/get",
            &modern(json!({"name": "align_program_to_fixture", "arguments": {"path": "Path_10", "fixture": "Table", "offset_mm": "50"}}), false),
            &mut h,
            &mut NoPeer,
        )
        .unwrap();
    assert!(
        p["messages"][0]["content"]["text"]
            .as_str()
            .unwrap()
            .contains("Table.top")
    );
    assert_eq!(h.tools().len(), openstation_app::agent::tools().len());
}

#[test]
fn a_backups_routine_goes_onto_a_part_too() {
    let dir = std::env::temp_dir().join(format!("openstation-mcp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let cell = dir.join("cell");
    openstation_app::imported::write_sample_backup(&cell).unwrap();
    let mut h = headless(PermissionMode::Auto);
    let o = call(
        &mut h,
        "open",
        json!({"path": cell.display().to_string()}),
        true,
    );
    // Opening reads a file: asked even in Auto.
    assert_eq!(o["resultType"], "input_required");
    let mut p = json!({"name": "open", "arguments": {"path": cell.display().to_string()},
        "inputResponses": {"approve": {"action": "accept", "content": {"approve": "Apply"}}}});
    let o = Session::new()
        .request("tools/call", &modern(p.take(), true), &mut h, &mut NoPeer)
        .unwrap();
    assert_eq!(o["isError"], false, "{}", text(&o));
    assert!(h.app.state.cell.is_some());
    // A box to put it on.
    let b = call(
        &mut h,
        "shape",
        json!({"kind": "box", "size": [600, 400, 300], "at": [1300, 0, 0]}),
        true,
    );
    assert_eq!(b["isError"], false, "{}", text(&b));
    let part = h
        .app
        .state
        .station
        .objects()
        .iter()
        .rev()
        .find(|o| o.kind == station_model::scene::ObjectKind::Part)
        .map(|o| o.name.clone())
        .unwrap();
    let ov = call(&mut h, "overview", json!({}), true);
    assert!(text(&ov).contains("backup open"), "{}", text(&ov));
    let seam = |h: &Headless| {
        let c = h.app.state.cell.as_ref().unwrap();
        let r = c
            .build
            .routines
            .iter()
            .find(|r| r.name == "Seam_1")
            .unwrap();
        // The first move that names a target (the frame align carries).
        let t = c.build.moves[r.moves.clone()]
            .iter()
            .find_map(|m| m.target)
            .unwrap();
        c.build.targets[t].world.unwrap().translation
    };
    let before = seam(&h);
    let a = call(
        &mut h,
        "align",
        json!({"paths": "Seam_1", "to": format!("{part}.top"), "orientation": false, "offset": 50}),
        true,
    );
    assert_eq!(a["isError"], false, "{}", text(&a));
    let after = seam(&h);
    // The first target (the default frame carried) lands 50 mm above the
    // box's top face centre.
    let id = h.app.state.object_by_name(&part).unwrap();
    let top = openstation_app::faces::face_frame(
        &h.app.state.station,
        id,
        openstation_app::faces::Side::Top,
    )
    .unwrap()
    .translation
        + glam::DVec3::new(0.0, 0.0, 50.0);
    assert!((after - top).length() < 1e-6, "{before} -> {after}");
    let rapid = call(&mut h, "rapid_read", json!({}), true);
    assert!(text(&rapid).contains("modules"), "{}", text(&rapid));
    let s = call(&mut h, "simulate", json!({"entry": "Seam_1"}), true);
    assert!(text(&s).contains("ran Seam_1"), "{}", text(&s));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- Over real sockets: the window's local API -------------------------

/// A window that answers MCP jobs (Auto mode) and plain commands.
fn window(server: openstation_app::server::Server, jobs: usize) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut h = headless(PermissionMode::Auto);
        let mut served = 0;
        let started = std::time::Instant::now();
        while served < jobs && started.elapsed().as_secs() < 30 {
            if let Some(j) = server.next_job_timeout(std::time::Duration::from_millis(50)) {
                openstation_app::mcpserve::answer_job(&mut h, j);
                served += 1;
            }
        }
        drop(server);
    })
}

/// AI clients may read what the network guard saw (`net_report`, in Plan
/// mode too: it reads only), but never get the switches: no tool opens a
/// listener or turns the assistant on.
#[test]
fn net_report_is_a_tool_and_the_network_switches_are_not() {
    let mut h = headless(PermissionMode::Plan);
    let list = Session::new()
        .request("tools/list", &modern(json!({}), false), &mut h, &mut NoPeer)
        .unwrap();
    let names: Vec<&str> = list["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"net_report"), "{names:?}");
    for hidden in ["api_serve", "ai_enable"] {
        assert!(!names.contains(&hidden), "{hidden} offered");
    }
    let r = call(&mut h, "net_report", json!({}), false);
    let said = text(&r);
    assert!(said.contains("in this session"), "{said}");
    assert!(said.contains("switches: assistant "), "{said}");
}

fn http(port: u16, headers: &[(&str, &str)], body: &Value) -> (u16, Value) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .unwrap();
    let body = serde_json::to_vec(body).unwrap();
    let mut req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).unwrap();
    s.write_all(&body).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status: u16 = text.split(' ').nth(1).unwrap().parse().unwrap();
    let json = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| serde_json::from_str(b).unwrap_or(Value::Null))
        .unwrap_or(Value::Null);
    (status, json)
}

#[test]
fn the_window_takes_mcp_over_its_local_api_port() {
    // The local API and MCP are allowed in this test process (the network
    // guard; the refusal is tested in a process of its own).
    netguard::allow(|p| {
        p.local_api = true;
        p.mcp = true;
    });
    let server = openstation_app::server::Server::start(
        0,
        None,
        std::sync::Arc::new(|| {}),
        netguard::Purpose::LocalApi,
    )
    .unwrap();
    let (port, token) = (server.port(), server.token().to_owned());
    let bearer = format!("Bearer {token}");
    // Off: refused.
    let (status, _) = http(
        port,
        &[("Authorization", &bearer)],
        &json!({"jsonrpc": "2.0", "id": 1, "method": "ping"}),
    );
    assert_eq!(status, 503);
    server.set_mcp(true);
    let w = window(server, 2);
    // HTTP, 2026-07-28: a tool call with the headers that agree.
    let body = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": modern(json!({"name": "find", "arguments": {"text": "plate"}}), false)});
    let (status, r) = http(
        port,
        &[
            ("Authorization", &bearer),
            ("MCP-Protocol-Version", mcp::MODERN),
            ("Mcp-Method", "tools/call"),
            ("Mcp-Name", "find"),
        ],
        &body,
    );
    assert_eq!(status, 200, "{r}");
    assert!(text(&r["result"]).contains("Plate"), "{r}");
    // Without the key: 401; another site's page: 403.
    let (status, _) = http(port, &[], &body);
    assert_eq!(status, 401);
    let (status, _) = http(
        port,
        &[
            ("Authorization", &bearer),
            ("Origin", "https://example.com"),
        ],
        &body,
    );
    assert_eq!(status, 403);
    // The line bridge (what `--mcp` forwards): key, `mcp`, then a 2025
    // conversation.
    let s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .unwrap();
    let mut out = s.try_clone().unwrap();
    let mut r = BufReader::new(s);
    let mut line = String::new();
    out.write_all(format!("token {token}\nmcp\n").as_bytes())
        .unwrap();
    r.read_line(&mut line).unwrap();
    assert!(line.contains("ready"), "{line}");
    line.clear();
    r.read_line(&mut line).unwrap();
    assert!(line.contains("\"ok\":true"), "{line}");
    let msgs = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "Bridge"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "overview"}}),
    ];
    for m in &msgs {
        out.write_all(serde_json::to_string(m).unwrap().as_bytes())
            .unwrap();
        out.write_all(b"\n").unwrap();
    }
    line.clear();
    r.read_line(&mut line).unwrap();
    let init: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    line.clear();
    r.read_line(&mut line).unwrap();
    let ov: Value = serde_json::from_str(&line).unwrap();
    assert!(text(&ov["result"]).contains("Table"), "{line}");
    w.join().unwrap();
}

/// The program itself, started as an AI application starts it
/// (`openstation-app --mcp`), headless: lines in, lines out.
#[test]
fn the_program_serves_mcp_on_its_standard_input_and_output() {
    // A temporary profile (settings, home and local folders of every
    // system), so the child reads and writes none of this computer's
    // settings.
    let profile = std::env::temp_dir().join(format!(
        "openstation-mcp-stdio-{}-{}",
        std::process::id(),
        mcp::random_hex()
    ));
    let home = profile.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_openstation-app"))
        .args(["--mcp", "--headless"])
        .env("APPDATA", &profile)
        .env("LOCALAPPDATA", profile.join("local"))
        .env("XDG_CONFIG_HOME", &profile)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let msgs = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "Process test"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": modern(json!({"name": "station_new", "arguments": {"table": true}}), false)}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "overview"}}),
    ];
    for m in &msgs {
        stdin
            .write_all(format!("{}\n", serde_json::to_string(m).unwrap()).as_bytes())
            .unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 4, "one answer per request");
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "openstation");
    assert!(lines[1]["result"]["tools"].as_array().unwrap().len() > 60);
    // A new station replaces the open one: never done without the user (a
    // client that cannot ask gets it as a preview or a plan).
    assert_eq!(lines[2]["result"]["resultType"], "complete");
    assert_ne!(lines[2]["result"]["structuredContent"]["applied"], true);
    assert!(
        text(&lines[3]["result"]).contains("parts and fixtures"),
        "{}",
        lines[3]
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("headless"));
    let _ = std::fs::remove_dir_all(&profile);
}

/// SC-M8-01: a headless `--mcp --headless` session's `view` returns a
/// picture of the 3D view, drawn offscreen (M8-2a11). Where
/// `OPENSTATION_TEST_GPU=1` is set a picture is required; a computer
/// without a graphics adapter answers the no-adapter sentence instead, and
/// the test says which it saw.
#[test]
#[allow(clippy::print_stdout)] // "picture" or "no adapter", for the CI log
fn headless_mcp_view_returns_a_picture() {
    let profile = std::env::temp_dir().join(format!(
        "openstation-mcp-view-{}-{}",
        std::process::id(),
        mcp::random_hex()
    ));
    let home = profile.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_openstation-app"))
        .args(["--mcp", "--headless"])
        .env("APPDATA", &profile)
        .env("LOCALAPPDATA", profile.join("local"))
        .env("XDG_CONFIG_HOME", &profile)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let msgs = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "Process test"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "view", "arguments": {"view": "iso"}}}),
    ];
    for m in &msgs {
        stdin
            .write_all(format!("{}\n", serde_json::to_string(m).unwrap()).as_bytes())
            .unwrap();
    }
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines: Vec<Value> = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "one answer per request");
    let r = &lines[1]["result"];
    let said = text(r);
    if r["isError"] == true {
        assert_eq!(
            said,
            openstation_app::i18n::tw(openstation_app::i18n::WorkText::ViewNoAdapter)
        );
        assert!(
            !std::env::var("OPENSTATION_TEST_GPU").is_ok_and(|v| v == "1"),
            "OPENSTATION_TEST_GPU=1 needs a picture: {said}"
        );
        println!("no adapter: {said}");
    } else {
        // The picture: a PNG of the size the window's pictures have.
        let image = r["content"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["type"] == "image")
            .unwrap_or_else(|| panic!("no picture in {r}"));
        assert_eq!(image["mimeType"], "image/png");
        let png = codec::base64::decode(image["data"].as_str().unwrap()).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[12..16], b"IHDR");
        let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
        assert_eq!((w, h), (1024, 640));
        assert_eq!(said, "The 3D view (1024 × 640 px)");
        println!("picture");
    }
    let _ = std::fs::remove_dir_all(&profile);
}

#[test]
fn every_tool_schema_is_an_object_with_known_types() {
    let tools = openstation_app::agent::tools();
    let ok_types = ["string", "number", "integer", "boolean", "array"];
    for t in &tools {
        let schema = &t["inputSchema"];
        assert_eq!(schema["type"], "object", "{}", t["name"]);
        let props: &Map<String, Value> = schema["properties"].as_object().unwrap();
        for (k, p) in props {
            let ty = p["type"].as_str().unwrap();
            assert!(ok_types.contains(&ty), "{}.{k}: {ty}", t["name"]);
            assert!(
                p["description"].as_str().is_some_and(|d| !d.is_empty()),
                "{}.{k}",
                t["name"]
            );
        }
        if let Some(req) = schema.get("required") {
            for r in req.as_array().unwrap() {
                assert!(props.contains_key(r.as_str().unwrap()));
            }
        }
    }
}
