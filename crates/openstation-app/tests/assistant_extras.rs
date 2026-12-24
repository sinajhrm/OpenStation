//! The assistant's harness extras (M8 stage 5), with a scripted provider
//! (Anthropic's documented stream format, no network) and settings in temp
//! folders of the tests' own (never the user's profile or home).
//!
//! E2E SC-M8-05, the skills part: a skill of the user's is offered to the
//! model, loaded by it and listed as theirs; other assistants' skills stay
//! out until switched on; a skill loaded once is not loaded again and
//! survives a summary of the chat word for word. In the window (driven
//! frame by frame): the skill's tool row in the Assistant panel, the
//! Preferences list, and `/name` in the panel's input sending the skill's
//! instructions with the message.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::http::{HttpError, HttpHead, HttpRequest, Transport};
use mcp::{Value, json};
use openstation_app::api::{self, Call, Ctx};
use openstation_app::assistant::{self, AiSettings, Session, Shown, Step};
use openstation_app::hook::AppAutomation;
use openstation_app::settings::PermissionMode;
use openstation_app::state::AppState;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// Answers in turn (status 200), keeping each request's body.
struct Scripted {
    answers: Mutex<Vec<String>>,
    seen: Mutex<Vec<Value>>,
}

impl Scripted {
    fn new(answers: Vec<String>) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers),
            seen: Mutex::new(Vec::new()),
        })
    }

    fn seen(&self) -> Vec<Value> {
        self.seen.lock().unwrap().clone()
    }
}

impl Transport for Scripted {
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        _: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        self.seen
            .lock()
            .unwrap()
            .push(serde_json::from_slice(&req.body).unwrap());
        let body = {
            let mut a = self.answers.lock().unwrap();
            if a.is_empty() {
                return Err(HttpError::Io("the script has ended".to_owned()));
            }
            a.remove(0)
        };
        for c in body.as_bytes().chunks(11) {
            sink(c);
        }
        Ok(HttpHead {
            status: 200,
            headers: Vec::new(),
        })
    }
}

/// An Anthropic stream (the documented event shapes, as the app's other
/// assistant tests build them; not a captured stream): optional text,
/// optional tool call, the stop.
fn turn(text: &str, tool: Option<(&str, &str, Value)>) -> String {
    let mut s = String::from(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":1000,\"output_tokens\":1}}}\n\n",
    );
    let mut i = 0;
    if !text.is_empty() {
        s.push_str(&format!("event: content_block_start\ndata: {}\n\n", json!({"type": "content_block_start", "index": i, "content_block": {"type": "text", "text": ""}})));
        s.push_str(&format!("event: content_block_delta\ndata: {}\n\n", json!({"type": "content_block_delta", "index": i, "delta": {"type": "text_delta", "text": text}})));
        s.push_str(&format!(
            "event: content_block_stop\ndata: {}\n\n",
            json!({"type": "content_block_stop", "index": i})
        ));
        i += 1;
    }
    let stop = if let Some((id, name, input)) = &tool {
        s.push_str(&format!("event: content_block_start\ndata: {}\n\n", json!({"type": "content_block_start", "index": i, "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}})));
        s.push_str(&format!("event: content_block_delta\ndata: {}\n\n", json!({"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": input.to_string()}})));
        s.push_str(&format!(
            "event: content_block_stop\ndata: {}\n\n",
            json!({"type": "content_block_stop", "index": i})
        ));
        "tool_use"
    } else {
        "end_turn"
    };
    s.push_str(&format!("event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{stop}\"}},\"usage\":{{\"output_tokens\":40}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"));
    s
}

/// A fresh temp folder for one test.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openstation-extras-{test}-{}-{}",
        std::process::id(),
        mcp::random_hex()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Write `<root>/<name>/SKILL.md`.
fn write_skill(root: &Path, name: &str, description: &str, body: &str) {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\n{body}\n"),
    )
    .unwrap();
}

/// Settings in `profile` (a temp folder) with their keys in memory, and the
/// Anthropic preset pointed at this computer (nothing is sent: the
/// transport is scripted).
fn settings(profile: &Path) -> (AiSettings, ai_core::Provider) {
    let mut ai = AiSettings::with_store(
        Some(profile.to_path_buf()),
        Arc::new(ai_core::secrets::MemoryStore::default()),
    );
    let mut p = ai_core::providers::presets().remove(0).provider;
    p.base_url = "http://127.0.0.1:9".into();
    p.compact_tools = false;
    ai.providers.push(p.clone());
    ai.secrets()
        .set(&ai_core::secrets::key_name(&p.id), "sk-test")
        .unwrap();
    (ai, p)
}

/// Poll a session until it needs the caller.
fn until_still(s: &mut Session) -> Step {
    loop {
        match s.poll(true, &mut |_| {}) {
            Step::Progress => {}
            Step::Nothing if s.busy() => {}
            other => return other,
        }
    }
}

/// The `skill` tool of a request, and the skill names its enum offers.
fn skill_enum(request: &Value) -> Vec<String> {
    let tools = request["tools"].as_array().unwrap();
    let skill = tools
        .iter()
        .find(|t| t["name"] == "skill")
        .unwrap_or_else(|| panic!("no skill tool in {tools:?}"));
    skill["input_schema"]["properties"]["name"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap().to_owned())
        .collect()
}

/// The text of the tool results of a request's last message.
fn last_results(request: &Value) -> Vec<String> {
    let last = request["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    last["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["type"] == "tool_result")
        .map(|c| c["content"][0]["text"].as_str().unwrap().to_owned())
        .collect()
}

/// Every text block of a request's messages, joined.
fn all_text(request: &Value) -> String {
    let mut out = String::new();
    for m in request["messages"].as_array().unwrap() {
        for c in m["content"].as_array().into_iter().flatten() {
            if let Some(t) = c["text"].as_str() {
                out.push_str(t);
                out.push('\n');
            }
        }
    }
    out
}

#[test]
fn the_model_loads_a_skill_once_and_it_survives_compaction() {
    let profile = scratch("loads-once");
    let (ai, p) = settings(&profile);
    let t = Scripted::new(vec![
        turn(
            "",
            Some(("t1", "skill", json!({"name": "openstation-plate"}))),
        ),
        turn(
            "",
            Some(("t2", "skill", json!({"name": "openstation-plate"}))),
        ),
        turn("The plate skill is loaded.", None),
        // The summary a compaction asks for.
        turn("Goal: program the plate. The plate skill was loaded.", None),
        turn("Going on with the plate.", None),
    ]);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = Session::new(&ai, p, t.clone(), Arc::new(|| {}));
    s.send(&mut app, "Program the plate.").unwrap();
    // The skill tools are the assistant's own: nothing for the caller.
    assert!(matches!(until_still(&mut s), Step::Finished));
    let seen = t.seen();
    assert_eq!(seen.len(), 3);
    // The request's tools hold `skill`, its enum naming the skill.
    assert!(skill_enum(&seen[0]).contains(&"openstation-plate".to_owned()));
    assert_eq!(seen[0]["tools"], seen[2]["tools"], "the tools never change");
    let first = last_results(&seen[1]);
    assert!(
        first[0].starts_with("<skill_content name=\"openstation-plate\">"),
        "{}",
        first[0]
    );
    assert!(first[0].contains("plate.program"));
    // The second activation says it is loaded already, and sends nothing
    // again.
    let second = last_results(&seen[2]);
    assert!(second[0].contains("loaded already"), "{}", second[0]);
    assert!(!second[0].contains("<skill_content"), "{}", second[0]);
    assert_eq!(s.chat.skills, ["openstation-plate"]);
    // The panel's rows: two calls of `skill`.
    let rows = s
        .chat
        .transcript
        .iter()
        .filter(|x| matches!(x, Shown::Tool { name, .. } if name == "skill"))
        .count();
    assert_eq!(rows, 2);
    // A forced compaction, then the next request still carries the skill.
    s.compact(None).unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    s.send(&mut app, "Go on.").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    let seen = t.seen();
    assert_eq!(seen.len(), 5);
    let after = &seen[4];
    let messages = after["messages"].as_array().unwrap();
    let summary = messages[0]["content"][0]["text"].as_str().unwrap();
    assert!(summary.contains("continues from a summary"), "{summary}");
    assert!(
        summary.contains("<skill_content name=\"openstation-plate\">"),
        "{summary}"
    );
    assert!(summary.contains("Kept word for word through the summary"));
    // Word for word, as the model first got it.
    assert!(all_text(after).contains(&first[0]));
    let _ = std::fs::remove_dir_all(&profile);
}

/// E2E SC-M8-05 (e2e/scenarios/SC-M8-05-skills-memory-slash.md), the
/// skills part: GIVEN a skill of the user's, "how we program plates", in
/// a temp profile folder and another assistant's skill in a temp home,
/// WHEN the user asks to program the plate, THEN the scripted model calls
/// `skill name=how-we-program-plates`, its content comes back, the chat
/// shows the tool row, and `ai.skill.list` lists it as the user's.
#[test]
fn sc_m8_05_a_skill_of_yours_is_offered_loaded_and_listed() {
    let profile = scratch("sc-m8-05-profile");
    let home = scratch("sc-m8-05-home");
    write_skill(
        &profile.join("skills"),
        "how-we-program-plates",
        "How we program plates in this shop. Use when the user asks to program a plate.",
        "1. Run `describe` for the plate.\n2. Holes first, lead-ins of 5 mm.",
    );
    write_skill(
        &home.join(".agents/skills"),
        "other-skill",
        "Another assistant's skill.",
        "Not for OpenStation.",
    );
    let (mut ai, p) = settings(&profile);
    ai.skills.home = Some(home.clone());
    let t = Scripted::new(vec![
        turn(
            "I will load your plate skill.",
            Some(("t1", "skill", json!({"name": "how-we-program-plates"}))),
        ),
        turn("Loaded: holes first, 5 mm lead-ins.", None),
    ]);
    let mut app = AppAutomation::new(AppState::demo());
    let chat = assistant::ask_headless(
        &mut app,
        &ai,
        t.clone(),
        &p,
        "Program the plate.",
        PermissionMode::Ask,
        10,
        &mut |_| {},
    )
    .unwrap();
    let seen = t.seen();
    let offered = skill_enum(&seen[0]);
    assert!(
        offered.contains(&"how-we-program-plates".to_owned()),
        "{offered:?}"
    );
    assert!(!offered.contains(&"other-skill".to_owned()), "{offered:?}");
    // The skill's description is in the tool's catalog, not in the system
    // prompt (which stays the same for every chat).
    let tools = seen[0]["tools"].as_array().unwrap();
    let skill = tools.iter().find(|x| x["name"] == "skill").unwrap();
    assert!(
        skill["description"]
            .as_str()
            .unwrap()
            .contains("<name>how-we-program-plates</name>")
    );
    assert_eq!(seen[0]["system"], seen[1]["system"]);
    let result = &last_results(&seen[1])[0];
    assert!(
        result.starts_with("<skill_content name=\"how-we-program-plates\">"),
        "{result}"
    );
    assert!(result.contains("lead-ins of 5 mm"));
    assert!(result.contains("Skill directory: the user's skills folder"));
    assert!(!result.contains(&*profile.to_string_lossy()), "{result}");
    // The tool row the panel shows.
    assert!(chat.transcript.iter().any(|x| matches!(
        x,
        Shown::Tool { name, result, failed: false, .. }
            if name == "skill" && result.starts_with("<skill_content name=\"how-we-program-plates\">")
    )));
    // Listed as the user's, on.
    let mut settings = openstation_app::settings::Settings::in_memory();
    settings.ai = ai.clone();
    let mut ctx = Ctx {
        app: &mut app,
        settings: Some(&mut settings),
    };
    let list = api::run(&mut ctx, &Call::parse("ai.skill.list").unwrap()).unwrap();
    assert!(
        list.rows
            .iter()
            .any(|r| r.starts_with("how-we-program-plates  yours  on  How we program plates")),
        "{:?}",
        list.rows
    );
    assert!(!list.rows.iter().any(|r| r.starts_with("other-skill")));
    // Other assistants' skills, switched on: offered to new chats, by
    // their place.
    api::run(
        &mut ctx,
        &Call::parse("ai.skill.reload others=true").unwrap(),
    )
    .unwrap();
    let list = api::run(&mut ctx, &Call::parse("ai.skill.list").unwrap()).unwrap();
    assert!(
        list.rows
            .iter()
            .any(|r| r.starts_with("other-skill  other assistants (.agents/skills)  on")),
        "{:?}",
        list.rows
    );
    let s = Session::new(&settings.ai, p, t.clone(), Arc::new(|| {}));
    let offered: Vec<&str> = s.skills().offered().map(|x| x.name.as_str()).collect();
    assert!(offered.contains(&"other-skill"), "{offered:?}");
    let _ = std::fs::remove_dir_all(&profile);
    let _ = std::fs::remove_dir_all(&home);
}

/// E2E SC-M8-05, the window half (the real window driven frame by frame,
/// no GPU): the `aiskills` scene shows the `skill` tool row in the
/// Assistant panel and Preferences, AI, Skills lists the built-in skills;
/// then `/openstation-reach Path_10` typed in the panel's input runs
/// `ai.skill.use`, and the skill's instructions go with the message.
#[test]
fn sc_m8_05_the_window_shows_the_skill_row_the_list_and_slash_use() {
    use openstation_app::ui::{Startup, testkit::Headless};
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    h.start_skills_demo();
    let mut row = false;
    for _ in 0..600 {
        h.frames(1);
        row = h
            .texts()
            .iter()
            .any(|t| t.starts_with("+ skill  <skill_content"));
        if row && !h.assistant_settling() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(row, "no skill row in {:?}", h.texts());
    let rows = h.skill_rows();
    assert!(
        rows.iter()
            .any(|r| r.starts_with("openstation-plate  built in  on  Program a plate")),
        "{rows:?}"
    );
    assert_eq!(
        rows.iter().filter(|r| r.contains("  built in  ")).count(),
        5,
        "{rows:?}"
    );
    assert!(
        h.console_commands()
            .iter()
            .any(|c| c.starts_with("ai.ask "))
    );
    // `/name args` in the input: the skill, used in a new chat.
    let t = Scripted::new(vec![turn("Path_10 is in reach.", None)]);
    h.use_assistant_transport(t.clone());
    h.run("ai.chat.new").unwrap();
    h.frames(2);
    assert!(h.type_into(
        Headless::assistant_input_field(),
        "/openstation-reach Path_10"
    ));
    for _ in 0..600 {
        h.frames(1);
        if !t.seen().is_empty() && !h.assistant_settling() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        h.console_commands()
            .iter()
            .any(|c| c == "ai.skill.use name=openstation-reach args=Path_10"),
        "{:?}",
        h.console_commands()
    );
    let seen = t.seen();
    assert_eq!(seen.len(), 1);
    let text = all_text(&seen[0]);
    assert!(
        text.contains("<skill_content name=\"openstation-reach\">"),
        "{text}"
    );
    assert!(text.contains("ARGUMENTS: Path_10"), "{text}");
    assert!(text.contains("/openstation-reach Path_10"), "{text}");
    // A skill that does not exist is refused in words.
    let e = h.run("ai.skill.use name=no-such-skill").unwrap_err();
    assert!(
        e.message.contains("there is no skill no-such-skill"),
        "{}",
        e.message
    );
}

/// E2E SC-M8-05, `/name` in a fresh window: the assistant on and a
/// provider set, no chat yet. The Assistant panel opens a chat before it
/// shows its input, so `/openstation-reach Path_10` typed there runs
/// `ai.skill.use` and the skill's instructions go with the message (not the
/// words alone to the model through `ai.ask`).
#[test]
fn sc_m8_05_slash_uses_a_skill_with_no_chat_open() {
    use openstation_app::ui::{Startup, testkit::Headless};
    let mut h = Headless::new(Startup::default());
    let t = Scripted::new(vec![turn("Path_10 is in reach.", None)]);
    h.use_assistant_transport(t.clone());
    h.frames(2);
    h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9 auth=none")
        .unwrap();
    h.run("ai.enable").unwrap();
    h.frames(2);
    assert!(h.assistant_open_chat().is_none(), "a chat is open already");
    // Typed in the panel's input and Enter (the panel shown as Ctrl+L
    // shows it, when it is not on screen yet).
    let line = "/openstation-reach Path_10";
    if !h.type_into(Headless::assistant_input_field(), line) {
        h.type_line("view.assistant");
        h.frames(2);
        assert!(
            h.type_into(Headless::assistant_input_field(), line),
            "no Assistant input in {:?}",
            h.texts()
        );
    }
    for _ in 0..600 {
        h.frames(1);
        if !t.seen().is_empty() && !h.assistant_settling() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let commands = h.console_commands();
    assert!(
        commands
            .iter()
            .any(|c| c == "ai.skill.use name=openstation-reach args=Path_10"),
        "{commands:?}"
    );
    assert!(
        !commands.iter().any(|c| c.starts_with("ai.ask ")),
        "{commands:?}"
    );
    let seen = t.seen();
    assert_eq!(seen.len(), 1);
    let text = all_text(&seen[0]);
    assert!(
        text.contains("<skill_content name=\"openstation-reach\">"),
        "{text}"
    );
    assert!(text.contains("ARGUMENTS: Path_10"), "{text}");
}
