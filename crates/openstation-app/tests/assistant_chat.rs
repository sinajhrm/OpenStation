//! E2E SC-M8-02: the built-in assistant works in the station — a scripted
//! provider (Anthropic's documented stream format, no network) asks for
//! tools, OpenStation runs them through the same tool layer as MCP clients,
//! and the answers go back as tool results, the model's turns replayed
//! exactly; Auto changes the station, Plan only proposes; a budget stops
//! it; compaction summarizes a full context. The window's session: a
//! stop in the middle of a tool round, going on past a budget, Compact,
//! and an earlier chat resumed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::http::{HttpError, HttpHead, HttpRequest, Transport};
use mcp::{Value, json};
use openstation_app::assistant::{self, AiSettings, Phase, Session, Step};
use openstation_app::hook::AppAutomation;
use openstation_app::settings::PermissionMode;
use openstation_app::state::AppState;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// Answers in turn, recording each request.
struct Scripted {
    answers: Mutex<Vec<String>>,
    seen: Mutex<Vec<Value>>,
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
        let body = self.answers.lock().unwrap().remove(0);
        for c in body.as_bytes().chunks(11) {
            sink(c);
        }
        Ok(HttpHead {
            status: 200,
            headers: Vec::new(),
        })
    }
}

/// An Anthropic stream: optional text, optional tool call, the stop.
fn turn(text: &str, tool: Option<(&str, &str, Value)>) -> String {
    let mut s = String::from(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":1000,\"output_tokens\":1}}}\n\n",
    );
    let mut i = 0;
    if !text.is_empty() {
        s.push_str(&format!("event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":{i},\"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n"));
        s.push_str(&format!("event: content_block_delta\ndata: {}\n\n", json!({"type": "content_block_delta", "index": i, "delta": {"type": "text_delta", "text": text}})));
        s.push_str(&format!(
            "event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":{i}}}\n\n"
        ));
        i += 1;
    }
    let stop = if let Some((id, name, input)) = &tool {
        s.push_str(&format!("event: content_block_start\ndata: {}\n\n", json!({"type": "content_block_start", "index": i, "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}})));
        s.push_str(&format!("event: content_block_delta\ndata: {}\n\n", json!({"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": input.to_string()}})));
        s.push_str(&format!(
            "event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":{i}}}\n\n"
        ));
        "tool_use"
    } else {
        "end_turn"
    };
    s.push_str(&format!("event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{stop}\"}},\"usage\":{{\"output_tokens\":40}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"));
    s
}

fn setup() -> (AiSettings, ai_core::Provider) {
    let mut ai = AiSettings::in_memory();
    let mut p = ai_core::providers::presets().remove(0).provider;
    p.base_url = "http://127.0.0.1:9".into();
    ai.providers.push(p.clone());
    ai.secrets()
        .set(&ai_core::secrets::key_name(&p.id), "sk-test")
        .unwrap();
    (ai, p)
}

fn target(app: &AppAutomation, name: &str) -> glam::DVec3 {
    let id = app.state.target_by_name(name).unwrap();
    app.state.station.target_world_pose(id).unwrap().translation
}

fn script() -> Vec<String> {
    vec![
        turn(
            "Let me find the table.",
            Some(("toolu_1", "find", json!({"text": "the table"}))),
        ),
        turn(
            "",
            Some((
                "toolu_2",
                "align",
                json!({"paths": "Path_10", "to": "Table.top", "from": "wobj_plate", "offset": 50}),
            )),
        ),
        turn("Path_10 now sits 50 mm above the table's top.", None),
    ]
}

#[test]
fn the_assistant_finds_the_table_and_moves_the_program_in_auto() {
    let (ai, p) = setup();
    let t = Arc::new(Scripted {
        answers: Mutex::new(script()),
        seen: Mutex::new(Vec::new()),
    });
    let mut app = AppAutomation::new(AppState::demo());
    let before = target(&app, "Target_10");
    let chat = assistant::ask_headless(
        &mut app,
        &ai,
        t.clone(),
        &p,
        "Put @Path_10 on the table, 50 mm above it.",
        PermissionMode::Auto,
        8,
        &mut |_| {},
    )
    .unwrap();
    let after = target(&app, "Target_10");
    assert!(
        (after - before - glam::DVec3::new(150.0, 100.0, 40.0)).length() < 1e-6,
        "{before} -> {after}"
    );
    // What the user sees.
    let tools: Vec<&str> = chat
        .transcript
        .iter()
        .filter_map(|s| match s {
            assistant::Shown::Tool { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(tools, ["find", "align"]);
    assert!(
        matches!(chat.transcript.last(), Some(assistant::Shown::Assistant { text, .. }) if text.contains("50 mm above"))
    );
    assert_eq!(chat.usage.output, 120);
    assert!(chat.cost > 0.0, "priced from the dated table");
    // What the provider got.
    let seen = t.seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    let first = seen[0]["messages"][0]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(
        first.contains("<station>") && first.contains("Table — fixture"),
        "the station comes first"
    );
    assert!(
        first.contains("<about name=\"Path_10\">"),
        "@ mentions are described"
    );
    assert_eq!(
        seen[0]["system"], seen[2]["system"],
        "the system prompt is fixed for the chat"
    );
    assert_eq!(seen[0]["tools"], seen[2]["tools"], "so are the tools");
    let msgs = seen[2]["messages"].as_array().unwrap();
    assert_eq!(
        msgs.len(),
        5,
        "append-only: user, call, result, call, result"
    );
    assert_eq!(
        msgs[1]["content"], seen[1]["messages"][1]["content"],
        "turns replayed exactly"
    );
    assert_eq!(msgs[2]["content"][0]["type"], "tool_result");
    assert_eq!(msgs[2]["content"][0]["tool_use_id"], "toolu_1");
    assert!(
        msgs[4]["content"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("move by (150.0, 100.0, 40.0)")
    );
    assert!(
        seen[0]["tools"].as_array().unwrap().len() > 60,
        "the full tool set"
    );
}

#[test]
fn plan_proposes_and_a_budget_stops() {
    let (mut ai, p) = setup();
    let t = Arc::new(Scripted {
        answers: Mutex::new(script()),
        seen: Mutex::new(Vec::new()),
    });
    let mut app = AppAutomation::new(AppState::demo());
    let before = target(&app, "Target_10");
    // Ask without a window works as Plan.
    let chat = assistant::ask_headless(
        &mut app,
        &ai,
        t.clone(),
        &p,
        "Put Path_10 on the table.",
        PermissionMode::Ask,
        8,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(target(&app, "Target_10"), before, "nothing changed");
    let align = chat
        .transcript
        .iter()
        .find_map(|s| match s {
            assistant::Shown::Tool { name, result, .. } if name == "align" => Some(result.clone()),
            _ => None,
        })
        .unwrap();
    assert!(align.contains("Plan mode: not applied"), "{align}");
    // A chat budget of 1 000 tokens: the first turn spends 1 040, so the
    // second is never sent.
    ai.budget.chat_tokens = Some(1_000);
    let t2 = Arc::new(Scripted {
        answers: Mutex::new(script()),
        seen: Mutex::new(Vec::new()),
    });
    let err = assistant::ask_headless(
        &mut app,
        &ai,
        t2.clone(),
        &p,
        "Put Path_10 on the table.",
        PermissionMode::Auto,
        8,
        &mut |_| {},
    )
    .unwrap_err();
    assert!(err.contains("budget"), "{err}");
    assert_eq!(
        t2.seen.lock().unwrap().len(),
        1,
        "stopped before the second request"
    );
    assert_eq!(target(&app, "Target_10"), before, "the align never ran");
}

#[test]
fn the_small_tool_set_runs_any_command_by_its_text() {
    let (ai, mut p) = setup();
    p.compact_tools = true;
    let t = Arc::new(Scripted {
        answers: Mutex::new(vec![
            turn(
                "",
                Some((
                    "toolu_1",
                    "command",
                    json!({"text": "move paths=Path_10 d=0,0,20"}),
                )),
            ),
            turn("Raised by 20 mm.", None),
        ]),
        seen: Mutex::new(Vec::new()),
    });
    let mut app = AppAutomation::new(AppState::demo());
    let before = target(&app, "Target_10");
    let chat = assistant::ask_headless(
        &mut app,
        &ai,
        t.clone(),
        &p,
        "Raise Path_10 by 20 mm.",
        PermissionMode::Auto,
        4,
        &mut |_| {},
    )
    .unwrap();
    assert!((target(&app, "Target_10").z - before.z - 20.0).abs() < 1e-9);
    let seen = t.seen.lock().unwrap();
    assert_eq!(
        seen[0]["tools"].as_array().unwrap().len(),
        6,
        "command + five"
    );
    assert!(matches!(
        chat.transcript.last(),
        Some(assistant::Shown::Assistant { .. })
    ));
}

#[test]
fn a_full_context_is_summarized_between_rounds() {
    let (mut ai, mut p) = setup();
    // A tiny window: full after the first tool round.
    p.context_window = Some(2_000);
    ai.compact_at = Some(0.5);
    let t = Arc::new(Scripted {
        answers: Mutex::new(vec![
            turn("", Some(("toolu_1", "find", json!({"text": "Path_10"})))),
            turn("Goal: raise Path_10. Found it; nothing changed yet.", None),
            turn("Done.", None),
        ]),
        seen: Mutex::new(Vec::new()),
    });
    let mut app = AppAutomation::new(AppState::demo());
    let chat = assistant::ask_headless(
        &mut app,
        &ai,
        t.clone(),
        &p,
        "Raise Path_10.",
        PermissionMode::Plan,
        4,
        &mut |_| {},
    )
    .unwrap();
    let seen = t.seen.lock().unwrap();
    assert_eq!(seen.len(), 3, "turn, summary, turn");
    assert!(
        seen[0].get("tools").is_some(),
        "the first request is not summarized: nothing to summarize yet"
    );
    assert!(
        seen[1].get("tools").is_none(),
        "the summary request has no tools"
    );
    assert!(
        seen[1]["system"][0]["text"]
            .as_str()
            .unwrap()
            .contains("You summarize a working session")
    );
    let asked = seen[1]["messages"][0]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(
        asked.contains("Assistant ran find"),
        "the summarizer sees the tool round"
    );
    let resumed = seen[2]["messages"].as_array().unwrap();
    assert_eq!(resumed.len(), 1, "the chat goes on from the summary alone");
    let text = resumed[0]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("continues from a summary") && text.contains("Goal: raise Path_10"));
    assert!(
        chat.transcript
            .iter()
            .any(|s| matches!(s, assistant::Shown::Compacted { .. }))
    );
}

/// A session as the window drives it, polling until it needs the caller.
fn session(ai: &AiSettings, p: &ai_core::Provider, t: &Arc<Scripted>) -> Session {
    Session::new(ai, p.clone(), t.clone(), Arc::new(|| {}))
}

fn until_still(s: &mut Session) -> Step {
    loop {
        match s.poll(true, &mut |_| {}) {
            Step::Progress => {}
            Step::Nothing if s.busy() => {}
            other => return other,
        }
    }
}

#[test]
fn a_stop_in_a_tool_round_closes_it_and_the_chat_goes_on() {
    let (ai, p) = setup();
    let t = Arc::new(Scripted {
        answers: Mutex::new(vec![
            turn(
                "",
                Some((
                    "toolu_1",
                    "align",
                    json!({"paths": "Path_10", "to": "Table.top", "offset": 50}),
                )),
            ),
            turn("Understood, nothing moved.", None),
        ]),
        seen: Mutex::new(Vec::new()),
    });
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &p, &t);
    s.send(&mut app, "Put Path_10 on the table.").unwrap();
    let Step::Tools(calls) = until_still(&mut s) else {
        panic!("tools expected")
    };
    assert_eq!(calls.len(), 1);
    assert_eq!(s.phase, Phase::Tools);
    // The user stops while the change card waits.
    s.stop();
    assert_eq!(s.phase, Phase::Idle);
    assert!(!s.chat.waiting_for_tools(), "the round is closed");
    s.send(&mut app, "Leave it where it is.").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    let seen = t.seen.lock().unwrap();
    let last = seen[1]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["role"], "user");
    assert_eq!(
        last["content"][0]["type"], "tool_result",
        "the stopped call is answered first"
    );
    assert!(
        last["content"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("stopped")
    );
    assert_eq!(
        last["content"][1]["text"], "Leave it where it is.",
        "then the user's words, one message"
    );
}

#[test]
fn a_reached_budget_waits_for_go_on() {
    let (mut ai, p) = setup();
    ai.budget.chat_tokens = Some(1_000);
    let t = Arc::new(Scripted {
        answers: Mutex::new(script()),
        seen: Mutex::new(Vec::new()),
    });
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &p, &t);
    s.send(&mut app, "Put Path_10 on the table.").unwrap();
    let Step::Tools(calls) = until_still(&mut s) else {
        panic!("tools expected")
    };
    for (i, tc) in calls {
        let r = assistant::run_tool_headless(&mut app, PermissionMode::Auto, &tc);
        s.give(i, r);
    }
    assert!(matches!(s.phase, Phase::Budget(_)), "{:?}", s.phase);
    assert!(matches!(s.poll(false, &mut |_| {}), Step::Budget(_)));
    assert_eq!(
        t.seen.lock().unwrap().len(),
        1,
        "nothing sent past the budget"
    );
    s.go_on();
    assert!(
        matches!(until_still(&mut s), Step::Tools(_)),
        "it goes on when the user says so"
    );
    assert_eq!(t.seen.lock().unwrap().len(), 2);
}

#[test]
fn compact_now_then_resume_a_kept_chat() {
    let (ai, p) = setup();
    let t = Arc::new(Scripted {
        answers: Mutex::new(vec![
            turn("The station has a robot, a table and a plate.", None),
            turn(
                "Goal: understand the station. Seen: robot, table, plate.",
                None,
            ),
            turn("Path_10 has three moves.", None),
        ]),
        seen: Mutex::new(Vec::new()),
    });
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &p, &t);
    assert!(s.compact(None).is_err(), "nothing to summarize yet");
    s.send(&mut app, "What is in this station?").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    s.chat.pins.push("Units: mm".to_owned());
    s.compact(Some("the parts")).unwrap();
    assert_eq!(s.phase, Phase::Compacting);
    assert!(matches!(until_still(&mut s), Step::Finished));
    assert_eq!(s.chat.history.len(), 1, "the summary alone");
    // Kept and opened again (as ai.chat.open does), the chat goes on.
    let kept = assistant::Chat::from_json(&s.chat.to_json()).unwrap();
    let mut again = Session::resume(&ai, kept, p.clone(), t.clone(), Arc::new(|| {}));
    again.send(&mut app, "And Path_10?").unwrap();
    assert!(matches!(until_still(&mut again), Step::Finished));
    let seen = t.seen.lock().unwrap();
    assert!(
        seen[1]["messages"][0]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Keep in particular: the parts")
    );
    let msgs = seen[2]["messages"].as_array().unwrap();
    assert_eq!(
        msgs.len(),
        1,
        "summary and the new words in one user message"
    );
    let first = msgs[0]["content"][0]["text"].as_str().unwrap();
    assert!(first.contains("Goal: understand the station") && first.contains("- Units: mm"));
    assert!(
        first.contains(
            "word for word:\nUser: What is in this station?\nAssistant: The station has a robot"
        ),
        "the last turns stay verbatim: {first}"
    );
    assert_eq!(msgs[0]["content"][1]["text"], "And Path_10?");
    assert!(
        matches!(again.chat.transcript.last(), Some(assistant::Shown::Assistant { text, .. }) if text.contains("three moves"))
    );
}

#[test]
fn tool_arguments_read_as_commands() {
    assert_eq!(
        assistant::args_text(&json!({"paths": "Path_10", "offset": 50, "to": "the table"})),
        "offset=50 paths=Path_10 to=\"the table\""
    );
}
#[test]
fn the_ai_commands_set_up_providers_keys_modes_and_budgets() {
    use openstation_app::api::{self, Call, Ctx};
    let mut settings = openstation_app::settings::Settings::in_memory();
    let mut app = AppAutomation::new(AppState::demo());
    let mut run = |line: &str| {
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
    };
    // Its own id: the in-memory key store is shared by the tests running at once.
    run("ai.provider.add preset=anthropic id=claude-cmd").unwrap();
    let local = run("ai.provider.add preset=ollama").unwrap();
    assert!(
        local.message.contains("nothing leaves it"),
        "{}",
        local.message
    );
    run("ai.key provider=claude-cmd key=sk-test-123").unwrap();
    let list = run("ai.provider.list").unwrap();
    assert!(
        list.rows
            .iter()
            .any(|r| r.starts_with("claude-cmd (default)") && r.contains("key kept")),
        "{:?}",
        list.rows
    );
    assert!(
        list.rows
            .iter()
            .any(|r| r.starts_with("ollama") && r.contains("local"))
    );
    run("ai.mode mode=auto").unwrap();
    assert!(run("ai.mode mode=sometimes").is_err());
    run("ai.budget day_usd=5 chat_tokens=200000 compact_at=70").unwrap();
    for window_only in [
        "ai.compact",
        "ai.stop",
        "ai.new",
        "ai.pin text=x",
        "ai.chat.open id=x",
        "ai.continue",
    ] {
        let e = run(window_only).unwrap_err();
        assert!(
            e.message.contains("Assistant panel"),
            "{window_only}: {}",
            e.message
        );
    }
    run("ai.provider.remove id=claude-cmd").unwrap();
    assert!(
        run("ai.provider.list")
            .unwrap()
            .rows
            .iter()
            .all(|r| !r.starts_with("claude-cmd"))
    );
    // What was set.
    assert_eq!(settings.ai.mode, PermissionMode::Auto);
    assert_eq!(settings.ai.budget.day_usd, Some(5.0));
    assert_eq!(settings.ai.budget.chat_tokens, Some(200_000));
    assert!((settings.ai.compact_share() - 0.7).abs() < 1e-9);
    assert_eq!(
        settings.ai.default.as_deref(),
        Some("ollama"),
        "the default moves to what is left"
    );
    assert!(
        settings
            .ai
            .secrets()
            .get(&ai_core::secrets::key_name("claude-cmd"))
            .unwrap()
            .is_none(),
        "a removed provider's key goes too"
    );
    // Keys never show in the Command line or its history.
    let c = Call::parse("ai.key provider=openai key=sk-live-abc").unwrap();
    assert_eq!(c.masked(), "ai.key provider=openai key=••••");
    assert_eq!(
        api::masked_line("ai.key provider=openai key=sk-live-abc"),
        "ai.key provider=openai key=••••"
    );
    assert_eq!(api::masked_line("ai.mode mode=ask"), "ai.mode mode=ask");
}

#[test]
fn parallel_tool_calls_come_back_together_in_their_order() {
    let (ai, p) = setup();
    // One turn calling two tools (Anthropic's documented parallel tool use).
    let two = {
        let block = |i: usize, id: &str, name: &str, input: Value| {
            format!(
                "event: content_block_start\ndata: {}\n\nevent: content_block_delta\ndata: {}\n\nevent: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":{i}}}\n\n",
                json!({"type": "content_block_start", "index": i, "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}}),
                json!({"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": input.to_string()}}),
            )
        };
        format!(
            "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"model\":\"claude-opus-5-5\",\"usage\":{{\"input_tokens\":900,\"output_tokens\":1}}}}}}\n\n{}{}event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"tool_use\"}},\"usage\":{{\"output_tokens\":30}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
            block(0, "toolu_a", "find", json!({"text": "table"})),
            block(1, "toolu_b", "describe", json!({"name": "Path_10"})),
        )
    };
    let t = Arc::new(Scripted {
        answers: Mutex::new(vec![two, turn("Both looked up.", None)]),
        seen: Mutex::new(Vec::new()),
    });
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &p, &t);
    s.send(&mut app, "Find the table and describe Path_10.")
        .unwrap();
    let Step::Tools(calls) = until_still(&mut s) else {
        panic!("tools expected")
    };
    assert_eq!(
        calls
            .iter()
            .map(|(i, c)| (*i, c.name.as_str()))
            .collect::<Vec<_>>(),
        [(0, "find"), (1, "describe")]
    );
    // Answers arriving out of order still go back in the model's order.
    let mut rs: Vec<_> = calls
        .iter()
        .map(|(i, tc)| {
            (
                *i,
                assistant::run_tool_headless(&mut app, PermissionMode::Plan, tc),
            )
        })
        .collect();
    rs.reverse();
    for (i, r) in rs {
        s.give(i, r);
    }
    assert!(matches!(until_still(&mut s), Step::Finished));
    let seen = t.seen.lock().unwrap();
    let results = &seen[1]["messages"][2]["content"];
    assert_eq!(results[0]["tool_use_id"], "toolu_a");
    assert_eq!(results[1]["tool_use_id"], "toolu_b");
    assert!(
        results[1]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Path_10")
    );
}
/// Answers forever: a summary when asked for one (no tools), else a tool
/// call per turn until `rounds`, then the answer.
struct Endless {
    rounds: usize,
    turns: Mutex<usize>,
    seen: Mutex<Vec<Value>>,
}

impl Transport for Endless {
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        _: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let summary = body.get("tools").is_none();
        self.seen.lock().unwrap().push(body);
        let answer = if summary {
            turn(
                "Goal: look at Path_10 many times. Done so far: several looks.",
                None,
            )
        } else {
            let mut n = self.turns.lock().unwrap();
            *n += 1;
            if *n <= self.rounds {
                let id = format!("toolu_{n}");
                turn(
                    &format!("Look {n}."),
                    Some((id.as_str(), "describe", json!({"name": "Path_10"}))),
                )
            } else {
                turn("All looks done.", None)
            }
        };
        for c in answer.as_bytes().chunks(64) {
            sink(c);
        }
        Ok(HttpHead {
            status: 200,
            headers: Vec::new(),
        })
    }
}

#[test]
fn a_long_chat_is_summarized_again_and_again_with_tool_pairs_intact() {
    let (mut ai, mut p) = setup();
    p.compact_tools = true;
    // A window whose half holds the instructions and tools and about 1 200
    // tokens of messages: a few rounds fill it.
    let fixed = assistant::estimate(&assistant::Chat::new(&p));
    p.context_window = Some((fixed + 1_200) * 2);
    ai.compact_at = Some(0.5);
    let t = Arc::new(Endless {
        rounds: 30,
        turns: Mutex::new(0),
        seen: Mutex::new(Vec::new()),
    });
    let mut app = AppAutomation::new(AppState::demo());
    let chat = assistant::ask_headless(
        &mut app,
        &ai,
        t.clone(),
        &p,
        "Describe Path_10, thirty times.",
        PermissionMode::Plan,
        60,
        &mut |_| {},
    )
    .unwrap();
    let seen = t.seen.lock().unwrap();
    let summaries = seen.iter().filter(|r| r.get("tools").is_none()).count();
    assert!(
        summaries >= 2,
        "summarized {summaries} time(s) in {} requests",
        seen.len()
    );
    assert_eq!(
        chat.transcript
            .iter()
            .filter(|s| matches!(s, assistant::Shown::Compacted { .. }))
            .count(),
        summaries
    );
    for (n, r) in seen
        .iter()
        .enumerate()
        .filter(|(_, r)| r.get("tools").is_some())
    {
        let msgs = r["messages"].as_array().unwrap();
        assert_eq!(msgs[0]["role"], "user", "request {n} starts with the user");
        for (i, m) in msgs.iter().enumerate() {
            let uses: Vec<&str> = m["content"]
                .as_array()
                .map(|c| {
                    c.iter()
                        .filter(|b| b["type"] == "tool_use")
                        .filter_map(|b| b["id"].as_str())
                        .collect()
                })
                .unwrap_or_default();
            if uses.is_empty() {
                continue;
            }
            let next = msgs
                .get(i + 1)
                .unwrap_or_else(|| panic!("request {n}: a tool call without its result"));
            let answered: Vec<&str> = next["content"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|b| b["type"] == "tool_result")
                .filter_map(|b| b["tool_use_id"].as_str())
                .collect();
            assert_eq!(
                uses, answered,
                "request {n}: each call answered right after it"
            );
        }
    }
    assert!(
        matches!(chat.transcript.last(), Some(assistant::Shown::Assistant { text, .. }) if text == "All looks done.")
    );
    // The whole conversation stays in the transcript.
    let looks = chat
        .transcript
        .iter()
        .filter(|s| matches!(s, assistant::Shown::Tool { name, .. } if name == "describe"))
        .count();
    assert_eq!(looks, 30);
}
