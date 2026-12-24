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
//!
//! E2E SC-M8-05, the memory part: the user's and the station's memory go
//! in a chat's first message (after the instructions, before the station)
//! and survive a summary word for word; a change reaches the model once;
//! the model's `memory_write` follows the mode, and in Ask in the window a
//! Remember card waits for the user's Keep.
//!
//! E2E SC-M8-07: the subagents part (read-only helpers on copies of the
//! station) and the hooks part (a blocking `export.before` hook stops an
//! export of a program that does not build; a `simulation.finished` hook's
//! line follows a run; each moment fires once, from the engine and from the
//! window's own paths).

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

// ---- Memory (M8-5a2) --------------------------------------------------------

/// Run an engine command with `ai` as the settings (the window's way).
fn engine(app: &mut AppAutomation, ai: &AiSettings, line: &str) -> api::Outcome {
    let mut settings = openstation_app::settings::Settings::in_memory();
    settings.ai = ai.clone();
    let mut ctx = Ctx {
        app,
        settings: Some(&mut settings),
    };
    api::run(&mut ctx, &Call::parse(line).unwrap()).unwrap_or_else(|e| panic!("{line}: {e}"))
}

/// The text of a request's last message.
fn last_message_text(request: &Value) -> String {
    let last = request["messages"].as_array().unwrap().last().unwrap();
    last["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// E2E SC-M8-05, the memory part (first half): GIVEN the user's memory
/// "lead-in 5 mm on plates" and the saved station's memory, WHEN a chat
/// starts, THEN the first request carries `<memory scope="user">` with it
/// and the station's block, after the chat's instructions and before the
/// station; `ai.context`'s station part counts them; after a forced
/// compaction the next request's summary keeps both word for word.
#[test]
fn memory_goes_in_the_first_message_and_after_compaction() {
    let profile = scratch("memory-first");
    let (ai, p) = settings(&profile);
    let mut app = AppAutomation::new(AppState::demo());
    // The station saved (its memory is keyed by its file), and the memory
    // written through the engine.
    app.state.station_path = Some(profile.join("cell.ostation"));
    engine(
        &mut app,
        &ai,
        "ai.memory.add scope=user text=\"lead-in 5 mm on plates\"",
    );
    engine(
        &mut app,
        &ai,
        "ai.memory.add scope=station text=\"the table top is at 600 mm\"",
    );
    let t = Scripted::new(vec![
        turn("Holes first, 5 mm lead-ins.", None),
        // The summary a compaction asks for.
        turn("Goal: program the plate with 5 mm lead-ins.", None),
        turn("Going on.", None),
    ]);
    let mut s = Session::new(&ai, p, t.clone(), Arc::new(|| {}));
    s.set_instructions("answer in millimetres");
    s.send(&mut app, "Program the plate.").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    let seen = t.seen();
    let first = seen[0]["messages"][0]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    let user = "<memory scope=\"user\">\n- lead-in 5 mm on plates\n</memory>";
    let station =
        "<memory scope=\"station\" of=\"cell.ostation\">\n- the table top is at 600 mm\n</memory>";
    let at = |what: &str| {
        first
            .find(what)
            .unwrap_or_else(|| panic!("no {what} in {first}"))
    };
    assert!(at("<instructions>") < at(user), "{first}");
    assert!(at(user) < at(station), "{first}");
    assert!(at(station) < at("<station>"), "{first}");
    assert!(first.ends_with("Program the plate."), "{first}");
    // The system prompt holds no memory.
    assert!(!seen[0]["system"].to_string().contains("lead-in 5 mm"));
    // `ai.context` counts the memory with the station.
    let (_, _, b) = s.context();
    let mem = (user.chars().count() + station.chars().count()) as u64;
    assert!(b.station * 4 >= mem, "{b:?}");
    // A forced compaction: the next request's summary keeps both blocks
    // word for word, apart from the user's pins.
    s.chat.pins.push("use v200".to_owned());
    s.compact(None).unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    s.send(&mut app, "Go on.").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    let seen = t.seen();
    assert_eq!(seen.len(), 3);
    let summary = seen[2]["messages"][0]["content"][0]["text"]
        .as_str()
        .unwrap();
    let kept = summary
        .find("Kept word for word through the summary")
        .unwrap_or_else(|| panic!("{summary}"));
    let pinned = summary
        .find("Pinned by the user")
        .unwrap_or_else(|| panic!("{summary}"));
    for block in [user, station] {
        let b = summary
            .find(block)
            .unwrap_or_else(|| panic!("{block} in {summary}"));
        assert!(kept < b && b < pinned, "{summary}");
    }
    // Nothing changed since: no note in the request after the summary.
    assert!(!seen[2].to_string().contains("memory-changed"));
    let _ = std::fs::remove_dir_all(&profile);
}

/// A memory write follows the user's mode: Plan proposes, Auto writes,
/// Ask without the window works as Plan; Ask in the window waits for the
/// user's Keep (the Remember card's logic: the session hands the change to
/// the window and writes nothing until the answer says keep).
#[test]
fn memory_write_follows_the_mode() {
    let profile = scratch("memory-mode");
    let (ai, p) = settings(&profile);
    let user_file = profile.join("ai-memory").join("user.md");
    let write = json!({"scope": "user", "op": "add", "text": "pierce delay 0.5 s"});
    let run_headless = |mode: PermissionMode| {
        let t = Scripted::new(vec![
            turn("", Some(("m1", "memory_write", write.clone()))),
            turn("Done.", None),
        ]);
        let mut app = AppAutomation::new(AppState::demo());
        let chat = assistant::ask_headless(
            &mut app,
            &ai,
            t.clone(),
            &p,
            "Remember the pierce delay.",
            mode,
            10,
            &mut |_| {},
        )
        .unwrap();
        let result = last_results(&t.seen()[1])[0].clone();
        // The tool row the panel shows.
        assert!(
            chat.transcript
                .iter()
                .any(|x| matches!(x, Shown::Tool { name, .. } if name == "memory_write")),
            "{mode:?}"
        );
        result
    };
    // Plan: proposed only.
    let r = run_headless(PermissionMode::Plan);
    assert!(r.starts_with("Plan mode: not written"), "{r}");
    assert!(r.contains("add to your memory: pierce delay 0.5 s"), "{r}");
    assert!(!user_file.exists());
    // Ask without the window: as Plan.
    let r = run_headless(PermissionMode::Ask);
    assert!(
        r.starts_with("Not written: without the OpenStation window"),
        "{r}"
    );
    assert!(!user_file.exists());
    // Auto: written.
    let r = run_headless(PermissionMode::Auto);
    assert!(r.starts_with("Written: added to your memory"), "{r}");
    assert_eq!(
        std::fs::read_to_string(&user_file).unwrap(),
        "- pierce delay 0.5 s\n"
    );
    // A change that cannot be made is refused at once, in every mode.
    let again = run_headless(PermissionMode::Auto);
    assert!(
        again.contains("not written: the memory holds that already"),
        "{again}"
    );

    // Ask in the window, the station's memory: the change waits for the
    // user; nothing is written until the answer says keep.
    let station = profile.join("cell.ostation");
    let station_write = json!({"scope": "station", "text": "the table top is at 600 mm"});
    for keep in [false, true] {
        let t = Scripted::new(vec![
            turn("", Some(("m2", "memory_write", station_write.clone()))),
            turn("Noted.", None),
        ]);
        let mut app = AppAutomation::new(AppState::demo());
        app.state.station_path = Some(station.clone());
        let mut s = Session::new(&ai, p.clone(), t.clone(), Arc::new(|| {}));
        s.set_mode(PermissionMode::Ask, true);
        s.send(&mut app, "Remember where the table top is.")
            .unwrap();
        let Step::Tools(calls) = until_still(&mut s) else {
            panic!("the round waits for the user")
        };
        assert!(calls.is_empty(), "no engine call: {calls:?}");
        let waiting = s.take_remember();
        assert_eq!(waiting.len(), 1);
        assert!(s.take_remember().is_empty(), "taken once");
        let (i, proposal) = waiting.into_iter().next().unwrap();
        assert_eq!(proposal.station.as_deref(), Some(station.as_path()));
        assert_eq!(s.waiting(), 1);
        assert_eq!(t.seen().len(), 1, "nothing sent while the card waits");
        let shown = engine(&mut app, &ai, "ai.memory.show scope=station");
        assert_eq!(shown.rows[1], "  (nothing remembered)", "{keep}");
        // The card's answer: Keep runs the engine's command the proposal
        // names (the window's way), Skip writes nothing.
        let answer = if keep {
            let call = proposal.call();
            assert_eq!(
                call.to_text(),
                "ai.memory.add scope=station text=\"the table top is at 600 mm\""
            );
            let mut settings = openstation_app::settings::Settings::in_memory();
            settings.ai = ai.clone();
            let mut ctx = Ctx {
                app: &mut app,
                settings: Some(&mut settings),
            };
            api::run(&mut ctx, &call).unwrap();
            s.memory_known(proposal.scope);
            mcp::ToolResult::text(format!("Written: {}.", proposal.did()))
        } else {
            mcp::ToolResult::text("The user chose not to remember this; nothing was written.")
        };
        s.give(i, answer);
        assert!(matches!(until_still(&mut s), Step::Finished));
        let seen = t.seen();
        assert_eq!(seen.len(), 2);
        let result = &last_results(&seen[1])[0];
        let shown = engine(&mut app, &ai, "ai.memory.show scope=station");
        if keep {
            assert!(
                result.starts_with("Written: added to this station's memory"),
                "{result}"
            );
            assert_eq!(shown.rows[1], "  1: - the table top is at 600 mm");
            // The model wrote it itself: the next message carries no note.
            assert_eq!(
                s.chat.memory_sent.station,
                "<memory scope=\"station\" of=\"cell.ostation\">\n- the table top is at 600 mm\n</memory>"
            );
        } else {
            assert!(result.contains("not to remember"), "{result}");
            assert_eq!(shown.rows[1], "  (nothing remembered)");
        }
    }
    let _ = std::fs::remove_dir_all(&profile);
}

/// The user edits the memory during a chat: the next message carries the
/// change as a `<memory-changed>` note before the words, once.
#[test]
fn edited_memory_is_announced_once() {
    let profile = scratch("memory-changed");
    let (ai, p) = settings(&profile);
    let mut app = AppAutomation::new(AppState::demo());
    engine(
        &mut app,
        &ai,
        "ai.memory.add scope=user text=\"lead-in 5 mm\"",
    );
    let t = Scripted::new(vec![
        turn("First.", None),
        turn("Second.", None),
        turn("Third.", None),
    ]);
    let mut s = Session::new(&ai, p, t.clone(), Arc::new(|| {}));
    s.send(&mut app, "Program the plate.").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    // The user changes it (the Memory editor's Save runs ai.memory.set).
    engine(
        &mut app,
        &ai,
        "ai.memory.set scope=user text=\"- lead-in 4 mm\"",
    );
    s.send(&mut app, "And the next plate?").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    s.send(&mut app, "And the third?").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    let seen = t.seen();
    assert_eq!(seen.len(), 3);
    assert!(!last_message_text(&seen[0]).contains("memory-changed"));
    assert_eq!(
        last_message_text(&seen[1]),
        "<memory-changed scope=\"user\">\n- lead-in 4 mm\n</memory-changed>\nAnd the next plate?"
    );
    // Once: the third request holds the one note (its two tags), in the
    // second message, and its own last message none.
    assert_eq!(last_message_text(&seen[2]), "And the third?");
    assert_eq!(
        seen[2].to_string().matches("memory-changed").count(),
        2,
        "one note"
    );
    // The first message still carries the memory as it was sent.
    assert!(
        seen[2]["messages"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("- lead-in 5 mm")
    );
    let _ = std::fs::remove_dir_all(&profile);
}

/// E2E SC-M8-05, the memory part (second half), in the window driven frame
/// by frame (no GPU): the `airemember` scene's model asks in Ask mode to
/// remember a rule; a Remember card waits and nothing is written; Keep runs
/// `ai.memory.add` (shown in the Command line) and the memory holds it.
#[test]
fn sc_m8_05_the_window_asks_to_remember_and_keep_writes_it() {
    use openstation_app::ui::{Startup, testkit::Headless};
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    h.start_memory_demo();
    let mut titles = Vec::new();
    for _ in 0..600 {
        h.frames(1);
        titles = h.ai_card_titles();
        if !titles.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(
        titles,
        ["Remember this?"],
        "{} cards; {:?}",
        h.ai_cards_waiting(),
        h.texts()
    );
    // The chat waits for the user (the card itself is drawn over the 3D
    // view, which a window without a renderer does not reach: the
    // `airemember` screenshot shows it); nothing is written yet.
    assert!(
        h.texts()
            .iter()
            .any(|t| t == "Waiting for you: 1 to apply or skip (the card over the 3D view)"),
        "{:?}",
        h.texts()
    );
    let shown = h.run("ai.memory.show scope=user").unwrap();
    assert_eq!(shown.rows[1], "  (nothing remembered)");
    // Keep.
    h.answer_ai_card(true);
    for _ in 0..600 {
        h.frames(1);
        if !h.assistant_settling() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(h.ai_card_titles().is_empty());
    assert!(
        h.status().starts_with("remembered: added to your memory"),
        "{}",
        h.status()
    );
    let commands = h.console_commands();
    assert!(
        commands
            .iter()
            .any(|c| c == "ai.memory.add scope=user text=\"Lead-ins on plates are 5 mm.\""),
        "{commands:?}"
    );
    let shown = h.run("ai.memory.show scope=user").unwrap();
    assert_eq!(shown.rows[1], "  1: - Lead-ins on plates are 5 mm.");
}

// ---- Subagents (M8-5b1) -----------------------------------------------------
//
// E2E SC-M8-07, the subagents part: read-only helpers on copies of the
// station, their spending in the one shared ledger under the chat that
// asked, several at once, the chat's Stop ending them.

/// An Anthropic turn with several tool calls (the documented event shapes).
fn turn_calls(calls: &[(&str, &str, Value)]) -> String {
    let mut s = String::from(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":1000,\"output_tokens\":1}}}\n\n",
    );
    for (i, (id, name, input)) in calls.iter().enumerate() {
        s.push_str(&format!("event: content_block_start\ndata: {}\n\n", json!({"type": "content_block_start", "index": i, "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}})));
        s.push_str(&format!("event: content_block_delta\ndata: {}\n\n", json!({"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": input.to_string()}})));
        s.push_str(&format!(
            "event: content_block_stop\ndata: {}\n\n",
            json!({"type": "content_block_stop", "index": i})
        ));
    }
    s.push_str("event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":40}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
    s
}

/// One request a [`Router`] answered: whose (a subagent's marker, or
/// `main`), when it began and ended, and its body.
#[derive(Clone)]
struct Served {
    who: String,
    start: std::time::Instant,
    end: std::time::Instant,
    body: Value,
}

/// A scripted provider for a chat and its subagents: a subagent's request
/// (its system prompt says it is one) holding a marker gets that marker's
/// next answer after `delay`; every other request the chat's next answer.
/// A delay ends early when the request is cancelled.
struct Router {
    main: Mutex<Vec<String>>,
    helpers: Mutex<Vec<(String, Vec<String>)>>,
    delay: std::time::Duration,
    served: Mutex<Vec<Served>>,
    cancelled: AtomicBool,
}

impl Router {
    fn new(main: Vec<String>, helpers: Vec<(&str, Vec<String>)>, delay_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            main: Mutex::new(main),
            helpers: Mutex::new(
                helpers
                    .into_iter()
                    .map(|(m, a)| (m.to_owned(), a))
                    .collect(),
            ),
            delay: std::time::Duration::from_millis(delay_ms),
            served: Mutex::new(Vec::new()),
            cancelled: AtomicBool::new(false),
        })
    }

    fn served(&self) -> Vec<Served> {
        self.served.lock().unwrap().clone()
    }

    fn of(&self, who: &str) -> Vec<Served> {
        self.served().into_iter().filter(|s| s.who == who).collect()
    }
}

impl Transport for Router {
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        use std::sync::atomic::Ordering;
        let start = std::time::Instant::now();
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let text = String::from_utf8_lossy(&req.body).into_owned();
        let helper = body["system"]
            .to_string()
            .contains(assistant::agents::HELPER_INTRO);
        let (who, answer) = if helper {
            let mut h = self.helpers.lock().unwrap();
            let Some((m, answers)) = h.iter_mut().find(|(m, _)| text.contains(m.as_str())) else {
                return Err(HttpError::Io("no script for this subagent".to_owned()));
            };
            if answers.is_empty() {
                return Err(HttpError::Io("the subagent's script has ended".to_owned()));
            }
            (m.clone(), answers.remove(0))
        } else {
            let mut q = self.main.lock().unwrap();
            if q.is_empty() {
                return Err(HttpError::Io("the script has ended".to_owned()));
            }
            ("main".to_owned(), q.remove(0))
        };
        if helper {
            let until = start + self.delay;
            while std::time::Instant::now() < until {
                if cancel.load(Ordering::Relaxed) {
                    self.cancelled.store(true, Ordering::Relaxed);
                    return Err(HttpError::Cancelled);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        sink(answer.as_bytes());
        self.served.lock().unwrap().push(Served {
            who,
            start,
            end: std::time::Instant::now(),
            body,
        });
        Ok(HttpHead {
            status: 200,
            headers: Vec::new(),
        })
    }
}

/// Run a session's exchange without a window, as `ai.ask` does: the round's
/// subagents started, every engine call run in `mode`; until it waits for
/// the user (the step that ended it).
fn drive(s: &mut Session, app: &mut AppAutomation, mode: PermissionMode) -> Step {
    loop {
        match s.poll(true, &mut |_| {}) {
            Step::Tools(calls) => {
                s.start_agents(app);
                for (i, tc) in calls {
                    let r = assistant::run_tool_headless(app, mode, &tc);
                    s.give(i, r);
                }
            }
            Step::Progress => {}
            Step::Nothing if s.busy() => {}
            other => return other,
        }
    }
}

/// The subagent rows of a transcript: (kind, steps, summary, failed).
fn agent_rows(chat: &assistant::Chat) -> Vec<(String, Vec<String>, String, bool)> {
    chat.transcript
        .iter()
        .filter_map(|x| match x {
            Shown::Agent {
                kind,
                steps,
                summary,
                failed,
                ..
            } => Some((kind.clone(), steps.clone(), summary.clone(), *failed)),
            _ => None,
        })
        .collect()
}

/// The ledger's entries kept in `profile` (read from its file).
fn ledger_entries(profile: &Path) -> Vec<ai_core::usage::Entry> {
    ai_core::usage::Ledger::load(Some(profile.join("ai-usage.jsonl")))
        .entries()
        .to_vec()
}

#[test]
fn helper_chats_are_not_saved_and_bill_the_parent() {
    let profile = scratch("helper-bills-parent");
    let (ai, p) = settings(&profile);
    let t = Router::new(
        vec![
            turn(
                "",
                Some((
                    "t1",
                    "agent",
                    json!({"kind": "explore", "task": "LOOKUP-1: which paths are there?"}),
                )),
            ),
            turn("There is one path, Path_10.", None),
        ],
        vec![("LOOKUP-1", vec![turn("One path: Path_10.", None)])],
        0,
    );
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = Session::new(&ai, p, t.clone(), Arc::new(|| {}));
    s.send(&mut app, "Which paths are there?").unwrap();
    assert!(matches!(
        drive(&mut s, &mut app, PermissionMode::Ask),
        Step::Finished
    ));
    // The subagent's answer went back to the chat's model, marked.
    let main = t.of("main");
    assert_eq!(main.len(), 2);
    let result = &last_results(&main[1].body)[0];
    assert!(result.starts_with("One path: Path_10."), "{result}");
    assert!(
        result.contains("worked on a copy; changed nothing"),
        "{result}"
    );
    // Its row: kind, answer, not failed.
    let rows = agent_rows(&s.chat);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "explore");
    assert_eq!(rows[0].2, "One path: Path_10.");
    assert!(!rows[0].3);
    // No chat of its own in ai-chats: the chat's file and its sent-data log
    // only.
    let mut files: Vec<String> = std::fs::read_dir(profile.join("ai-chats"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    assert_eq!(
        files,
        [
            format!("{}.json", s.chat.id),
            format!("{}.sent.jsonl", s.chat.id)
        ]
    );
    assert_eq!(
        assistant::load_chats(&profile.join("ai-chats")).len(),
        1,
        "only the chat is kept"
    );
    // Every ledger entry is the chat's: its two turns and the subagent's.
    let entries = ledger_entries(&profile);
    assert_eq!(entries.len(), 3, "{entries:?}");
    assert!(entries.iter().all(|e| e.chat == s.chat.id), "{entries:?}");
    // The subagent's request is a line of the chat's sent-data log.
    let sent = s.sent_lines();
    assert_eq!(sent.len(), 3, "{sent:?}");
    assert_eq!(
        sent.iter()
            .filter(|l| l.contains("\"job\":\"subagent\""))
            .count(),
        1,
        "{sent:?}"
    );
    let _ = std::fs::remove_dir_all(&profile);
}

#[test]
fn subagent_tools_pass_is_reading() {
    let profile = scratch("helper-tools");
    let (ai, p) = settings(&profile);
    // The subagent tries a file, a save, a setting and a command not given
    // to it; then answers.
    let t = Router::new(
        Vec::new(),
        vec![(
            "TOOLS-1",
            vec![
                turn("", Some(("s1", "simulate", json!({"log": "run-log.txt"})))),
                turn("", Some(("s2", "save", json!({})))),
                turn("", Some(("s3", "settings_trace", json!({"mode": "stays"})))),
                turn("", Some(("s4", "simulate", json!({})))),
                // The file argument named in another case: the same rule
                // (the tool layer reads argument names in any case).
                turn("", Some(("s5", "simulate", json!({"LOG": "run-log.txt"})))),
                turn("Ran main once.", None),
            ],
        )],
        0,
    );
    let c = ai.agent_catalog();
    let def = c.find("reach-check").unwrap();
    let mut copy = assistant::agents::station_copy(&AppAutomation::new(AppState::demo()));
    let mut steps = Vec::new();
    let h = assistant::Helper {
        system: assistant::agents::system_for(def),
        tools: assistant::agents::helper_specs(def),
        bill_to: "chat-parent",
        ledger: ai.shared_ledger(),
        cancel: Arc::new(AtomicBool::new(false)),
        max_turns: def.max_turns,
        sent: assistant::sent_log::SentLog::default(),
    };
    let answer = assistant::run_helper(
        &mut copy,
        &ai,
        t.clone(),
        &p,
        "TOOLS-1: run main.",
        h,
        &mut |s| steps.push(s.to_owned()),
    )
    .unwrap();
    assert_eq!(answer, "Ran main once.");
    assert_eq!(steps.len(), 5, "{steps:?}");
    let served = t.of("TOOLS-1");
    assert_eq!(served.len(), 6);
    // Its tools: the definition's and read_more, nothing that writes.
    let tools: Vec<&str> = served[0].body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    for never in [
        "save",
        "export_program",
        "export_backup",
        "settings_trace",
        "view",
        "agent",
    ] {
        assert!(!tools.contains(&never), "{never} in {tools:?}");
    }
    assert!(tools.contains(&"simulate") && tools.contains(&"reach_check"));
    let said = |i: usize| last_results(&served[i].body)[0].clone();
    assert!(
        said(1).contains("a read-only run cannot write files"),
        "{}",
        said(1)
    );
    assert!(!profile.join("run-log.txt").exists());
    assert!(
        said(2).contains("a subagent may only read: save"),
        "{}",
        said(2)
    );
    assert!(
        said(3).contains("a subagent may only read: settings_trace"),
        "{}",
        said(3)
    );
    // `simulate` itself runs, on the copy.
    assert!(!said(4).contains("may only read"), "{}", said(4));
    assert!(copy.last_sim.is_some(), "the copy ran main");
    assert!(
        said(5).contains("a read-only run cannot write files"),
        "{}",
        said(5)
    );
    assert!(!profile.join("run-log.txt").exists());
    // Billed to the parent chat.
    assert!(
        ledger_entries(&profile)
            .iter()
            .all(|e| e.chat == "chat-parent")
    );
    let _ = std::fs::remove_dir_all(&profile);
}

#[test]
fn subagent_works_on_a_copy_and_changes_nothing() {
    let profile = scratch("helper-copy");
    let (ai, p) = settings(&profile);
    let t = Router::new(
        vec![
            turn(
                "",
                Some((
                    "t1",
                    "agent",
                    json!({"kind": "explore", "task": "COPY-1: align Target_10 onto wobj_plate"}),
                )),
            ),
            turn("The helper could not change anything.", None),
        ],
        vec![(
            "COPY-1",
            vec![
                turn(
                    "",
                    Some((
                        "m1",
                        "align",
                        json!({"targets": "Target_10", "to": "wobj_plate", "offset": 50}),
                    )),
                ),
                turn("It was not applied: I only read.", None),
            ],
        )],
        0,
    );
    let mut app = AppAutomation::new(AppState::demo());
    let before = openstation_app::agent::Snapshot::take(&app.state);
    let undo = app.state.journal.undo_len();
    let mut s = Session::new(&ai, p, t.clone(), Arc::new(|| {}));
    s.send(&mut app, "Align Target_10 onto the plate.").unwrap();
    // Auto: the chat may change the station, its subagent never.
    assert!(matches!(
        drive(&mut s, &mut app, PermissionMode::Auto),
        Step::Finished
    ));
    let helper = t.of("COPY-1");
    assert_eq!(helper.len(), 2);
    let tried = &last_results(&helper[1].body)[0];
    assert!(tried.contains("Plan mode: not applied"), "{tried}");
    // The user's station, and its undo history, are as they were.
    assert_eq!(openstation_app::agent::Snapshot::take(&app.state), before);
    assert_eq!(app.state.journal.undo_len(), undo);
    let result = &last_results(&t.of("main")[1].body)[0];
    assert!(
        result.contains("worked on a copy; changed nothing"),
        "{result}"
    );
    let rows = agent_rows(&s.chat);
    assert_eq!(rows[0].1.len(), 1, "{:?}", rows[0].1);
    assert!(rows[0].1[0].starts_with("align "), "{:?}", rows[0].1);
    let _ = std::fs::remove_dir_all(&profile);
}

#[test]
fn two_subagents_run_at_once_and_share_the_budget() {
    let profile = scratch("helpers-budget");
    let (mut ai, p) = settings(&profile);
    // Each turn of the script uses a little over 1 000 tokens: the chat's
    // first turn and the two subagents' together pass 3 000, none alone
    // and no two together do.
    ai.budgets.total.chat_tokens = Some(3_000);
    let t = Router::new(
        vec![
            turn_calls(&[
                (
                    "a1",
                    "agent",
                    json!({"kind": "reach-check", "task": "BUDGET-A: check Path_10"}),
                ),
                (
                    "a2",
                    "agent",
                    json!({"kind": "rapid-draft", "task": "BUDGET-B: draft a routine"}),
                ),
            ]),
            turn("Never asked: the budget is reached.", None),
        ],
        vec![
            ("BUDGET-A", vec![turn("Path_10 is reachable.", None)]),
            ("BUDGET-B", vec![turn("PROC Main() ENDPROC", None)]),
        ],
        300,
    );
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = Session::new(&ai, p, t.clone(), Arc::new(|| {}));
    s.send(&mut app, "Check and draft.").unwrap();
    let end = drive(&mut s, &mut app, PermissionMode::Auto);
    // Both ran at the same time: their requests overlap.
    let (a, b) = (t.of("BUDGET-A"), t.of("BUDGET-B"));
    assert_eq!((a.len(), b.len()), (1, 1));
    assert!(
        a[0].start < b[0].end && b[0].start < a[0].end,
        "the two subagents ran one after the other"
    );
    // The chat's budget counted its subagents: its next request waits.
    assert!(matches!(end, Step::Budget(_)), "{end:?}");
    assert_eq!(t.of("main").len(), 1, "the third request of the chat went");
    let entries = ledger_entries(&profile);
    assert_eq!(entries.len(), 3);
    assert!(entries.iter().all(|e| e.chat == s.chat.id));
    // Without the subagents' spending the chat alone stays far below.
    let one = entries[0].usage.total();
    assert!(one < 3_000 / 2, "{one}");
    let _ = std::fs::remove_dir_all(&profile);
}

#[test]
fn stop_cancels_subagents() {
    let profile = scratch("helpers-stop");
    let (ai, p) = settings(&profile);
    let t = Router::new(
        vec![turn(
            "",
            Some((
                "t1",
                "agent",
                json!({"kind": "explore", "task": "SLOW-1: look at everything"}),
            )),
        )],
        vec![("SLOW-1", vec![turn("Never seen.", None)])],
        20_000,
    );
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = Session::new(&ai, p, t.clone(), Arc::new(|| {}));
    s.send(&mut app, "Look at everything.").unwrap();
    let Step::Tools(calls) = until_still(&mut s) else {
        panic!("no round");
    };
    assert!(calls.is_empty(), "the agent call is the session's own");
    s.start_agents(&app);
    assert!(s.agents_busy());
    std::thread::sleep(std::time::Duration::from_millis(200));
    s.stop();
    assert!(!s.busy() && !s.agents_busy());
    let rows = agent_rows(&s.chat);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].2, "stopped by the user");
    assert!(rows[0].3);
    // The call is answered "stopped" in the history.
    let last = s.chat.history.last().unwrap();
    assert!(
        last.parts
            .iter()
            .any(|p| matches!(p, ai_core::chat::Part::ToolResult { is_error: true, .. })),
        "{last:?}"
    );
    // The subagent's own request ends too.
    let mut ended = false;
    for _ in 0..200 {
        if t.cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            ended = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(ended, "the subagent's request was not cancelled");
    let _ = std::fs::remove_dir_all(&profile);
}

/// E2E SC-M8-07 (e2e/scenarios/SC-M8-07-subagents-hooks.md), the subagents
/// part: GIVEN Auto mode, WHEN the model calls `agent kind=reach-check` and
/// `agent kind=rapid-draft` in one turn, THEN both run at once, each returns
/// a summary, the station's undo history is unchanged, and the ledger has
/// both runs under the chat's id.
#[test]
fn sc_m8_07_two_subagents_in_one_turn_summarize_on_copies() {
    let profile = scratch("sc-m8-07");
    let (ai, p) = settings(&profile);
    let t = Router::new(
        vec![
            turn_calls(&[
                (
                    "a1",
                    "agent",
                    json!({"kind": "reach-check", "task": "SC-A: is every target of Path_10 reachable?"}),
                ),
                (
                    "a2",
                    "agent",
                    json!({"kind": "rapid-draft", "task": "SC-B: draft a routine calling Path_10 twice"}),
                ),
            ]),
            turn("Reachable, and the draft is ready.", None),
        ],
        vec![
            (
                "SC-A",
                vec![turn("Every target of Path_10 is reachable.", None)],
            ),
            (
                "SC-B",
                vec![turn("PROC Twice() Path_10; Path_10; ENDPROC", None)],
            ),
        ],
        250,
    );
    let mut app = AppAutomation::new(AppState::demo());
    let undo = app.state.journal.undo_len();
    let chat = assistant::ask_headless(
        &mut app,
        &ai,
        t.clone(),
        &p,
        "Check Path_10 and draft a routine.",
        PermissionMode::Auto,
        10,
        &mut |_| {},
    )
    .unwrap();
    let (a, b) = (t.of("SC-A"), t.of("SC-B"));
    assert!(
        a[0].start < b[0].end && b[0].start < a[0].end,
        "not at once"
    );
    let rows = agent_rows(&chat);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
        ["reach-check", "rapid-draft"]
    );
    assert_eq!(rows[0].2, "Every target of Path_10 is reachable.");
    assert_eq!(rows[1].2, "PROC Twice() Path_10; Path_10; ENDPROC");
    assert!(rows.iter().all(|r| !r.3));
    // Both summaries went back to the chat's model in one round.
    let results = last_results(&t.of("main")[1].body);
    assert_eq!(results.len(), 2);
    assert!(results[0].starts_with("Every target of Path_10 is reachable."));
    assert!(results[1].starts_with("PROC Twice()"));
    assert_eq!(app.state.journal.undo_len(), undo, "the station changed");
    let entries = ledger_entries(&profile);
    assert_eq!(entries.len(), 4, "two chat turns and two subagents");
    assert!(entries.iter().all(|e| e.chat == chat.id));
    // The chat's export shows the subagents.
    let md = assistant::markdown(&chat);
    assert!(md.contains("> helper `reach-check`"), "{md}");
    // A kept chat reads its rows back.
    let kept = assistant::Chat::from_json(&chat.to_json()).unwrap();
    assert_eq!(agent_rows(&kept), rows);
    let _ = std::fs::remove_dir_all(&profile);
}

/// E2E SC-M8-07, the window half (the real window driven frame by frame, no
/// GPU): the `aiagents` scene shows two subagent rows working at once, each
/// with its answer, and the chat going on; `ai.agent.run` asks one in the
/// chat, a third row with its answer.
#[test]
fn a_subagent_row_stays_inside_a_narrow_assistant_panel() {
    // A subagent's row never makes the Assistant panel wider than its dock:
    // its title is one line cut with "…" to the panel's width (the
    // `aiagents` scene once drew the panel's content past its left edge).
    use openstation_app::ui::{Startup, testkit::Headless};
    let mut h = Headless::new(Startup::default());
    // Tall enough that the whole transcript is on screen (a row scrolled
    // out of view is not drawn at all).
    h.set_size(eframe::egui::vec2(1280.0, 2400.0));
    h.set_right_dock_width(320.0);
    h.frames(3);
    h.start_agents_demo();
    for _ in 0..1500 {
        h.frames(1);
        let rows = h.agent_rows();
        if rows.len() == 2
            && rows.iter().all(|r| !r.contains("working on a copy"))
            && !h.assistant_settling()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    h.frames(3);
    let rows = h.agent_rows();
    assert_eq!(rows.len(), 2, "{rows:?}");
    for row in &rows {
        let title = row.split(" | ").next().unwrap();
        let rects = h.text_rects(title);
        assert!(!rects.is_empty(), "{title:?} not drawn");
        for r in rects {
            assert!(
                r.width() <= 320.0,
                "{title:?} drawn {} wide in a 320-point dock",
                r.width()
            );
        }
    }
}

#[test]
fn sc_m8_07_the_window_shows_two_subagent_rows() {
    use openstation_app::ui::{Startup, testkit::Headless};
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    h.start_agents_demo();
    let mut both = false;
    let mut at_once = false;
    for _ in 0..1500 {
        h.frames(1);
        let rows = h.agent_rows();
        // Both rows working and both threads running (a subagent waiting
        // for a place shows the same text, so the threads are counted).
        if rows.len() == 2
            && rows
                .iter()
                .all(|r| r.ends_with("| working on a copy of the station"))
            && h.agents_running() == 2
        {
            at_once = true;
        }
        both = rows.len() == 2 && rows.iter().all(|r| !r.contains("working on a copy"));
        if both && !h.assistant_settling() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let rows = h.agent_rows();
    assert!(both, "{rows:?}");
    assert!(at_once, "the two rows never worked at the same time");
    assert!(
        rows[0].starts_with("Subagent reach-check: Is every target of Path_10 reachable"),
        "{rows:?}"
    );
    assert!(
        rows[0].ends_with("| All targets of Path_10 are reachable; main runs without errors."),
        "{rows:?}"
    );
    assert!(rows[1].starts_with("Subagent rapid-draft:"), "{rows:?}");
    // The panel draws them.
    let texts = h.texts();
    assert!(
        texts.iter().any(|t| t.starts_with("Subagent reach-check:")),
        "{texts:?}"
    );
    // A kind that does not exist is refused in words.
    let e = h.run("ai.agent.run kind=nope task=x").unwrap_err();
    assert!(
        e.message.contains("there is no subagent nope"),
        "{}",
        e.message
    );
    // ai.agent.run in the chat: a third row, its answer shown there and
    // never sent to the model (the scene's model has no turn left: asking
    // it would end in "the script has ended").
    let said = h
        .run("ai.agent.run kind=explore task=\"Is every target of Path_10 reachable? Asked by the user.\"")
        .unwrap();
    assert!(
        said.message.starts_with("subagent explore started"),
        "{}",
        said.message
    );
    assert_eq!(h.agent_rows().len(), 3);
    let mut answered = false;
    for _ in 0..1500 {
        h.frames(1);
        let rows = h.agent_rows();
        answered = rows.len() == 3 && !rows[2].contains("working on a copy");
        if answered && !h.assistant_settling() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let rows = h.agent_rows();
    assert!(answered, "{rows:?}");
    assert!(
        rows[2].starts_with(
            "Subagent explore: Is every target of Path_10 reachable? Asked by the user."
        ),
        "{rows:?}"
    );
    assert!(
        rows[2].ends_with("| All targets of Path_10 are reachable; main runs without errors."),
        "{rows:?}"
    );
    let texts = h.texts();
    assert!(
        !texts.iter().any(|t| t.contains("the script has ended")),
        "the model was asked again: {texts:?}"
    );
}

/// "At most 3; a 4th waits" (the brief): four `agent` calls in one turn,
/// slow answers; three requests overlap, never four, and the fourth starts
/// only once one of the first three has ended.
#[test]
fn at_most_three_subagents_run_at_once() {
    let profile = scratch("helpers-cap");
    let (ai, p) = settings(&profile);
    let calls: Vec<(String, Value)> = (1..=4)
        .map(|n| {
            (
                format!("c{n}"),
                json!({"kind": "explore", "task": format!("CAP-{n}: look at Path_10")}),
            )
        })
        .collect();
    let refs: Vec<(&str, &str, Value)> = calls
        .iter()
        .map(|(id, input)| (id.as_str(), "agent", input.clone()))
        .collect();
    let t = Router::new(
        vec![turn_calls(&refs), turn("All four looked.", None)],
        (1..=4)
            .map(|n| {
                let m: &'static str = ["CAP-1", "CAP-2", "CAP-3", "CAP-4"][n - 1];
                (m, vec![turn(&format!("Answer {n}."), None)])
            })
            .collect(),
        300,
    );
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = Session::new(&ai, p, t.clone(), Arc::new(|| {}));
    s.send(&mut app, "Look four times.").unwrap();
    let mut most = 0;
    let end = loop {
        match s.poll(true, &mut |_| {}) {
            Step::Tools(calls) => {
                s.start_agents(&app);
                for (i, tc) in calls {
                    let r = assistant::run_tool_headless(&mut app, PermissionMode::Auto, &tc);
                    s.give(i, r);
                }
            }
            Step::Progress => {}
            Step::Nothing if s.busy() => {}
            other => break other,
        }
        most = most.max(s.agents_running());
    };
    assert!(matches!(end, Step::Finished), "{end:?}");
    assert_eq!(most, 3, "threads at once");
    let helpers: Vec<Served> = t.served().into_iter().filter(|x| x.who != "main").collect();
    assert_eq!(helpers.len(), 4);
    // The most requests in flight at one moment (each request's start).
    let overlap = helpers
        .iter()
        .map(|a| {
            helpers
                .iter()
                .filter(|b| b.start <= a.start && a.start < b.end)
                .count()
        })
        .max()
        .unwrap();
    assert_eq!(overlap, 3, "requests in flight at once");
    let last = helpers.iter().max_by_key(|x| x.start).unwrap();
    let first_end = helpers
        .iter()
        .filter(|x| x.who != last.who)
        .map(|x| x.end)
        .min()
        .unwrap();
    assert!(last.start >= first_end, "the fourth did not wait");
    // Every answer went back in one round.
    let results = last_results(&t.of("main")[1].body);
    assert_eq!(results.len(), 4);
    for (n, r) in results.iter().enumerate() {
        assert!(r.starts_with(&format!("Answer {}.", n + 1)), "{r}");
    }
    assert_eq!(assistant::agents::MAX_AT_ONCE, 3);
    let _ = std::fs::remove_dir_all(&profile);
}

/// "Budget Over inside a subagent ends it with 'budget reached' as its
/// result" (the brief): the chat's budget is passed while its subagent
/// works; the subagent's next request does not go, its row and its call's
/// result say why.
#[test]
fn a_budget_reached_inside_a_subagent_ends_it() {
    let profile = scratch("helper-budget-over");
    let (mut ai, p) = settings(&profile);
    // Each turn uses a little over 1 000 tokens: the chat's turn and the
    // subagent's first stay below 1 500, its second would not.
    ai.budgets.total.chat_tokens = Some(1_500);
    let t = Router::new(
        vec![
            turn(
                "",
                Some((
                    "t1",
                    "agent",
                    json!({"kind": "explore", "task": "OVER-1: look at everything"}),
                )),
            ),
            turn("Never asked.", None),
        ],
        vec![(
            "OVER-1",
            vec![
                turn("", Some(("o1", "overview", json!({})))),
                turn("Never asked either.", None),
            ],
        )],
        0,
    );
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = Session::new(&ai, p, t.clone(), Arc::new(|| {}));
    s.send(&mut app, "Look at everything.").unwrap();
    let end = drive(&mut s, &mut app, PermissionMode::Auto);
    assert!(matches!(end, Step::Budget(_)), "{end:?}");
    assert_eq!(
        t.of("OVER-1").len(),
        1,
        "the subagent's second request went"
    );
    assert_eq!(t.of("main").len(), 1);
    let rows = agent_rows(&s.chat);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].3, "{rows:?}");
    assert!(rows[0].2.starts_with("budget reached"), "{rows:?}");
    // The call's result, kept in the history for the chat's next request.
    let result = s
        .chat
        .history
        .iter()
        .flat_map(|m| m.parts.iter())
        .find_map(|p| match p {
            ai_core::chat::Part::ToolResult {
                parts, is_error, ..
            } => Some((parts.clone(), *is_error)),
            _ => None,
        })
        .unwrap();
    assert!(result.1);
    let text = match result.0.first() {
        Some(ai_core::chat::Part::Text(t)) => t.clone(),
        other => panic!("{other:?}"),
    };
    assert!(
        text.starts_with("the subagent explore did not finish: budget reached"),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&profile);
}

/// `ai.agent.run` without a window (`agents::run_detached`): the subagent
/// answers from a copy of the station, its spending billed to a fresh
/// `agent-<time>-<hex>` id that is no chat, its requests in that id's
/// sent-data log.
#[test]
fn a_subagent_asked_without_a_window_bills_a_fresh_id() {
    let profile = scratch("helper-detached");
    let (ai, p) = settings(&profile);
    let t = Router::new(
        Vec::new(),
        vec![(
            "ALONE-1",
            vec![
                turn("", Some(("d1", "overview", json!({})))),
                turn("One path, Path_10.", None),
            ],
        )],
        0,
    );
    let app = AppAutomation::new(AppState::demo());
    let undo = app.state.journal.undo_len();
    let mut steps = Vec::new();
    let (id, answer) = assistant::agents::run_detached(
        &app,
        &ai,
        t.clone(),
        &p,
        "explore",
        "ALONE-1: which paths are there?",
        &mut |s| steps.push(s.to_owned()),
    )
    .unwrap();
    assert_eq!(answer, "One path, Path_10.");
    assert_eq!(steps, ["overview"]);
    // agent-<seconds>-<six hex digits>
    let parts: Vec<&str> = id.split('-').collect();
    assert_eq!(parts.len(), 3, "{id}");
    assert_eq!(parts[0], "agent", "{id}");
    assert!(
        !parts[1].is_empty() && parts[1].chars().all(|c| c.is_ascii_digit()),
        "{id}"
    );
    assert!(
        parts[2].len() == 6 && parts[2].chars().all(|c| c.is_ascii_hexdigit()),
        "{id}"
    );
    let entries = ledger_entries(&profile);
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert!(entries.iter().all(|e| e.chat == id), "{entries:?}");
    // Its requests are lines of its own sent-data log; no chat is kept.
    let chats = profile.join("ai-chats");
    assert!(chats.join(format!("{id}.sent.jsonl")).is_file());
    assert!(assistant::load_chats(&chats).is_empty());
    assert_eq!(app.state.journal.undo_len(), undo);
    // Another run, another id.
    let t2 = Router::new(Vec::new(), vec![("ALONE-2", vec![turn("Again.", None)])], 0);
    let (id2, _) = assistant::agents::run_detached(
        &app,
        &ai,
        t2,
        &p,
        "explore",
        "ALONE-2: again",
        &mut |_| {},
    )
    .unwrap();
    assert_ne!(id, id2);
    let _ = std::fs::remove_dir_all(&profile);
}

/// A chat kept while one of its subagents still ran (the window closed, the
/// program ended) reads that row back as not finished, never as working.
#[test]
fn a_row_kept_while_its_subagent_ran_reads_back_as_not_finished() {
    let profile = scratch("helper-reopened");
    let (ai, p) = settings(&profile);
    let t = Router::new(
        vec![turn(
            "",
            Some((
                "t1",
                "agent",
                json!({"kind": "explore", "task": "OPEN-1: look slowly"}),
            )),
        )],
        vec![("OPEN-1", vec![turn("Never seen.", None)])],
        20_000,
    );
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = Session::new(&ai, p.clone(), t.clone(), Arc::new(|| {}));
    s.send(&mut app, "Look slowly.").unwrap();
    let Step::Tools(_) = until_still(&mut s) else {
        panic!("no round");
    };
    s.start_agents(&app);
    assert!(s.agents_busy());
    // Kept now, as the window keeps it, then closed.
    s.save();
    let id = s.chat.id.clone();
    let running = agent_rows(&s.chat);
    assert_eq!(running[0].2, "", "the row is still working");
    drop(s);
    let kept = assistant::load_chats(&profile.join("ai-chats"))
        .into_iter()
        .find(|c| c.id == id)
        .unwrap();
    let rows = agent_rows(&kept);
    assert_eq!(rows.len(), 1);
    assert!(rows[0].3, "{rows:?}");
    assert_eq!(rows[0].2, assistant::agents::CLOSED);
    // Opened again: the same, and the chat is not busy.
    let again = Session::resume(&ai, kept, p, t.clone(), Arc::new(|| {}));
    assert!(!again.agents_busy());
    assert_eq!(agent_rows(&again.chat)[0].2, assistant::agents::CLOSED);
    // A finished row reads back as it was.
    let done = Shown::Agent {
        kind: "explore".to_owned(),
        task: "t".to_owned(),
        steps: Vec::new(),
        summary: "Done.".to_owned(),
        failed: false,
    };
    let mut chat = again.chat.clone();
    chat.transcript = vec![done.clone()];
    let back = assistant::Chat::from_json(&chat.to_json()).unwrap();
    assert_eq!(back.transcript, vec![done]);
    let _ = std::fs::remove_dir_all(&profile);
}

// ---- SC-M8-07, the hooks part (M8-5b2) -----------------------------------

/// Run one command through the engine with the user's hooks around it.
fn hooked(app: &mut AppAutomation, line: &str) -> Result<api::Outcome, api::ApiError> {
    let mut ctx = Ctx {
        app,
        settings: None,
    };
    api::run_hooked(&mut ctx, &Call::parse(line).unwrap())
}

/// The demo station running its code, which holds a RETRY outside an error
/// handler: a program that does not build.
fn broken_station() -> AppAutomation {
    let mut app = AppAutomation::new(AppState::demo());
    app.state.sync_to_rapid().unwrap();
    {
        let code = app.state.rapid.as_mut().unwrap();
        code.text = code.text.replacen("ENDPROC", "    RETRY;\n    ENDPROC", 1);
    }
    hooked(&mut app, "program.runs from=code").unwrap();
    app
}

/// The lines of one hook in the Command line.
fn hook_lines(h: &openstation_app::ui::testkit::Headless, hook: &str) -> Vec<String> {
    let start = format!("hook {hook}: ");
    h.console_lines()
        .into_iter()
        .filter(|l| l.starts_with(&start))
        .collect()
}

/// A hook's last line comes after the last line of the command that caused
/// it (the Command line shows the command first).
fn assert_hook_after(h: &openstation_app::ui::testkit::Headless, command: &str, hook: &str) {
    let lines = h.console_lines();
    let start = format!("hook {hook}: ");
    let cmd = lines.iter().rposition(|l| l == command);
    let hk = lines.iter().rposition(|l| l.starts_with(&start));
    assert!(
        matches!((cmd, hk), (Some(c), Some(k)) if c < k),
        "{command} / {hook}: {lines:?}"
    );
}

/// E2E SC-M8-07 (e2e/scenarios/SC-M8-07-subagents-hooks.md), the hooks
/// part, through the engine: a blocking export check, a hook after a run.
#[test]
fn sc_m8_07_a_blocking_hook_stops_an_export_and_a_run_runs_a_hook() {
    let dir = scratch("sc-hooks");
    let tar = dir.join("program.tar");
    let export = format!("export.program path=\"{}\"", tar.display());
    // GIVEN a hook `export.before: program.check strict=true` that blocks,
    // and a program that does not build.
    let mut app = broken_station();
    hooked(
        &mut app,
        "hook.add name=check event=export.before run=\"program.check strict=true\" blocks=true",
    )
    .unwrap();
    // WHEN the program is exported, THEN the export is stopped with the
    // hook's reason and no file is written.
    let e = hooked(&mut app, &export).unwrap_err();
    assert!(
        e.message
            .starts_with("export stopped by hook check: program.check: does not build: "),
        "{}",
        e.message
    );
    assert!(!tar.exists());
    // Without strict the hook passes: what refuses then is the export's own
    // rule (a program that does not build is never written), not the hook.
    hooked(
        &mut app,
        "hook.add name=check event=export.before run=\"program.check\" blocks=true",
    )
    .unwrap();
    let e = hooked(&mut app, &export).unwrap_err();
    assert!(!e.message.contains("stopped by hook"), "{}", e.message);
    assert!(!tar.exists());
    // With a program that builds, the blocking check lets the export go
    // on: the file is written.
    let mut good = AppAutomation::new(AppState::demo());
    hooked(
        &mut good,
        "hook.add name=check event=export.before run=\"program.check strict=true\" blocks=true",
    )
    .unwrap();
    hooked(&mut good, &export).unwrap();
    assert!(tar.exists());
    // GIVEN `simulation.finished: measure.list`, WHEN a run ends, THEN the
    // hook's line comes with the answer.
    hooked(
        &mut good,
        "hook.add name=after-run event=simulation.finished run=measure.list",
    )
    .unwrap();
    let said = hooked(&mut good, "simulate collisions=false").unwrap();
    let lines: Vec<&String> = said
        .rows
        .iter()
        .filter(|r| r.starts_with("hook after-run: measure.list - "))
        .collect();
    assert_eq!(lines.len(), 1, "{:?}", said.rows);
    // Hooks belong to this run of OpenStation, never to the station: a
    // station saved and opened again carries none.
    let file = dir.join("with-hooks.ostation");
    hooked(&mut good, &format!("save path=\"{}\"", file.display())).unwrap();
    let mut fresh = AppAutomation::new(AppState::demo());
    hooked(&mut fresh, &format!("open path=\"{}\"", file.display())).unwrap();
    assert!(fresh.hooks.hooks().is_empty());
    assert!(
        !std::fs::read_to_string(&file)
            .unwrap()
            .contains("after-run")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn simulation_finished_fires_from_engine_and_window() {
    use openstation_app::ui::{Startup, testkit::Headless};
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    h.run("hook.add name=after-run event=simulation.finished run=measure.list")
        .unwrap();
    // The window's own Simulate (the station's run kept by the window): one
    // line.
    h.run("simulate").unwrap();
    h.settle();
    assert_eq!(
        hook_lines(&h, "after-run").len(),
        1,
        "{:?}",
        h.console_lines()
    );
    // ... shown under the command that ran the program.
    assert_hook_after(&h, "simulate", "after-run");
    // A run the window leaves to the engine (another speed): one more.
    h.run("simulate speed=50").unwrap();
    h.settle();
    assert_eq!(
        hook_lines(&h, "after-run").len(),
        2,
        "{:?}",
        h.console_lines()
    );
    assert_hook_after(&h, "simulate speed=50", "after-run");
    // The same typed in the Command line: one each, never twice.
    h.type_line("simulate");
    assert_eq!(
        hook_lines(&h, "after-run").len(),
        3,
        "{:?}",
        h.console_lines()
    );
    assert_hook_after(&h, "simulate", "after-run");
    // An opened backup's run, kept by the window when it ends.
    let dir = scratch("window-cell-run");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    h.run(&format!("open path=\"{}\"", backup.display()))
        .unwrap();
    h.run("simulate").unwrap();
    for _ in 0..2000 {
        h.frames(1);
        if hook_lines(&h, "after-run").len() == 4 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    h.frames(5);
    assert_eq!(
        hook_lines(&h, "after-run").len(),
        4,
        "{:?}",
        h.console_lines()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opened_fires_after_a_background_backup_load() {
    use openstation_app::ui::{Startup, testkit::Headless};
    let dir = scratch("window-opened");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let file = dir.join("demo.ostation");
    openstation_app::archive::save_file(&AppState::demo(), &file).unwrap();
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    h.run("hook.add name=opened event=station.opened run=\"find text=${source}\"")
        .unwrap();
    h.run("hook.add name=saved event=station.saved run=\"find text=${path}\"")
        .unwrap();
    // File, New station, Create (the window's own new station), once.
    h.type_line("ui.file.new");
    h.frames(2);
    assert!(h.click_text("Create"), "{:?}", h.texts());
    let lines = hook_lines(&h, "opened");
    assert_eq!(lines.len(), 1, "{:?}", h.console_lines());
    assert!(
        lines[0].starts_with("hook opened: find text=new - "),
        "{lines:?}"
    );
    // A backup read in the background, as the window run normally reads
    // one: installed by a frame when it is read, once.
    h.open_backup_in_background(&backup);
    assert!(h.settle());
    let lines = hook_lines(&h, "opened");
    assert_eq!(lines.len(), 2, "{:?}", h.console_lines());
    assert!(
        lines[1].starts_with("hook opened: find text=backup - "),
        "{lines:?}"
    );
    // A backup read at once (`open` in a verification run), once.
    h.run(&format!("open path=\"{}\"", backup.display()))
        .unwrap();
    h.settle();
    let lines = hook_lines(&h, "opened");
    assert_eq!(lines.len(), 3, "{:?}", h.console_lines());
    assert!(
        lines[2].starts_with("hook opened: find text=backup - "),
        "{lines:?}"
    );
    // A station file, once.
    h.run(&format!("open path=\"{}\"", file.display())).unwrap();
    h.settle();
    let lines = hook_lines(&h, "opened");
    assert_eq!(lines.len(), 4, "{:?}", h.console_lines());
    assert!(
        lines[3].starts_with("hook opened: find text=ostation - "),
        "{lines:?}"
    );
    // A new station through the engine, once.
    h.run("station.new").unwrap();
    let lines = hook_lines(&h, "opened");
    assert_eq!(lines.len(), 5, "{:?}", h.console_lines());
    assert!(
        lines[4].starts_with("hook opened: find text=new - "),
        "{lines:?}"
    );
    // File, Save (the window's own save), once.
    let saved = dir.join("saved.ostation");
    h.save_station_as(&saved);
    assert!(saved.exists());
    let lines = hook_lines(&h, "saved");
    assert_eq!(lines.len(), 1, "{:?}", h.console_lines());
    assert!(lines[0].contains("saved.ostation"), "{lines:?}");
    // An export the window runs through the engine is stopped by a
    // blocking hook, and writes nothing.
    h.run("hook.add name=no event=export.before run=\"get name=NoSuchThing\" blocks=true")
        .unwrap();
    let stl = dir.join("parts.stl");
    let e = h
        .run(&format!("export.geometry path=\"{}\"", stl.display()))
        .unwrap_err();
    assert!(
        e.message.starts_with("export stopped by hook no: get: "),
        "{}",
        e.message
    );
    assert!(!stl.exists());
    assert_eq!(hook_lines(&h, "no").len(), 1, "{:?}", h.console_lines());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_hook_that_edits_brings_the_backup_views_up_to_date() {
    use openstation_app::ui::{Startup, testkit::Headless};
    let dir = scratch("window-hook-edit");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    // Opened without a hook: the reach colours show the backup as read.
    h.open_backup_in_background(&backup);
    assert!(h.settle());
    let (read, checked) = h.backup_reach_revisions().unwrap();
    assert_eq!(checked, Some(read));
    // A hook that changes the backup as soon as it is open: the window
    // catches up after it (the reach colours are checked again for the
    // backup as the hook left it), as after a backup edit of its own.
    h.run("hook.add name=flip event=station.opened run=\"target.flip targets=pBack\"")
        .unwrap();
    h.open_backup_in_background(&backup);
    assert!(h.settle());
    let lines = hook_lines(&h, "flip");
    assert_eq!(lines.len(), 1, "{:?}", h.console_lines());
    let (now, checked) = h.backup_reach_revisions().unwrap();
    assert_ne!(now, read, "the hook changed nothing: {lines:?}");
    assert_eq!(checked, Some(now), "{lines:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn write_backup_runs_through_the_engine_with_its_hooks() {
    use openstation_app::ui::{Startup, testkit::Headless};
    let dir = scratch("window-write-backup");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let out = dir.join("written.tar");
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    h.run(&format!("open path=\"{}\"", backup.display()))
        .unwrap();
    h.settle();
    h.run("hook.add name=before event=export.before run=\"find text=${command}\"")
        .unwrap();
    // Write backup's call (the button runs `export.backup path=` through
    // the engine): the backup is written, the window shows the change
    // report's sentence, and the Command line shows the call, then the
    // hook's line.
    h.run(&format!("export.backup path=\"{}\"", out.display()))
        .unwrap();
    assert!(out.exists());
    assert!(
        h.status().starts_with("Backup written to "),
        "{}",
        h.status()
    );
    let lines = h.console_lines();
    let call = lines.iter().rposition(|l| l.starts_with("export.backup "));
    let hook = lines
        .iter()
        .rposition(|l| l.starts_with("hook before: find text=export.backup - "));
    assert!(
        matches!((call, hook), (Some(c), Some(k)) if c < k),
        "{lines:?}"
    );
    // A blocking hook stops it before anything is written.
    h.run("hook.add name=before event=export.before run=\"get name=NoSuchThing\" blocks=true")
        .unwrap();
    let stopped = dir.join("stopped.tar");
    let e = h
        .run(&format!("export.backup path=\"{}\"", stopped.display()))
        .unwrap_err();
    assert!(
        e.message
            .starts_with("export stopped by hook before: get: "),
        "{}",
        e.message
    );
    assert!(!stopped.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sc_m8_07_the_window_shows_the_hook_line_and_the_hooks_preferences() {
    use openstation_app::ui::{Startup, testkit::Headless};
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    h.start_hooks_demo();
    h.settle();
    h.frames(5);
    // The run's hook line in the Command line.
    let lines = hook_lines(&h, "after-run");
    assert_eq!(lines.len(), 1, "{:?}", h.console_lines());
    assert!(
        lines[0].starts_with("hook after-run: measure.list - "),
        "{lines:?}"
    );
    // ... under the run's command, as the screenshot shows it.
    assert_hook_after(&h, "simulate", "after-run");
    // Preferences, Hooks lists both (what the section drew in its last
    // frame; the window without a renderer does not scroll Preferences, so
    // the rows are read from the section, as the skills' are) and its form
    // is on the screen, set to the event a new hook starts with.
    assert_eq!(
        h.hook_rows(),
        [
            "check-before-export  export.before  blocks  run: program.check strict=true",
            "after-run  simulation.finished  run: measure.list",
        ]
    );
    let texts = h.texts();
    assert!(
        texts.iter().any(|t| t == "commands, ; between them"),
        "{texts:?}"
    );
    // Test from the window: the answer is kept for the section.
    h.run("hook.test name=check-before-export").unwrap();
    h.frames(3);
    let (tested, said) = h.hook_test_shown().unwrap();
    assert_eq!(tested, "check-before-export");
    assert!(
        said[0].ends_with("it would let the export.before go on"),
        "{said:?}"
    );
    // Off from the window, through the engine.
    h.run("hook.disable name=after-run").unwrap();
    h.frames(2);
    assert!(h.hook_rows()[1].contains("  off  "), "{:?}", h.hook_rows());
    h.run("simulate").unwrap();
    h.settle();
    assert_eq!(hook_lines(&h, "after-run").len(), 1, "an off hook ran");
    // Only the user sets hooks: no AI client sees them.
    assert!(openstation_app::agent::spec_of("hook_add").is_none());
}
