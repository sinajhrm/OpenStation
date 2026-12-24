//! E2E SC-M8-02: the built-in assistant works in the station — a scripted
//! provider (Anthropic's documented stream format, no network) asks for
//! tools, OpenStation runs them through the same tool layer as MCP clients,
//! and the answers go back as tool results, the model's turns replayed
//! exactly; Auto changes the station, Plan only proposes; a budget stops
//! it; compaction summarizes a full context. The window's session: a
//! stop in the middle of a tool round, going on past a budget, Compact,
//! and an earlier chat resumed. A declined turn runs no tool and is not
//! kept; a tool call from before a server-side fallback handover is not
//! run either. Two tool calls in one turn run and go back in their order on
//! every wire format (Anthropic, OpenAI Responses, OpenAI Chat Completions,
//! Gemini). Tool search: in the deferred tool mode the model finds a tool
//! by words and calls it (by name on Anthropic's own API, through
//! `call_tool` elsewhere), the tools the same bytes in every request, a
//! hidden command never reached and a file command still asking. Per-chat
//! instructions (`ai.instructions`, in the window): in the chat's first
//! message, a change as a note with the next one, the system prompt never
//! changed; the documented names `ai.chat.new` and `ai.provider.test` run
//! the same commands as `ai.new` and `ai.test`. A long tool result goes to
//! the model cut, with a handle, and the model reads on with `read_more`
//! (`ai.result` writes it to a file); a provider's `timeout=` reaches its
//! requests; a provider that cannot be reached is said in words, and the
//! panel offers a provider on this computer, which answers the same request
//! in the same chat.
//!
//! E2E SC-M8-03 (the tests at the end): a provider's fallback models. An
//! overloaded provider hands the request to its fallback, the rest of the
//! request stays there and the next message tries the provider first again;
//! a decline moves the whole chat to the fallback that answered until
//! `ai.fallback reset=true`; a fallback over its budget is left out; the
//! `ai.fallback` command.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::chat::{Part, Role};
use ai_core::http::{HttpError, HttpHead, HttpRequest, Transport};
use ai_core::providers::Kind;
use mcp::{Value, json};
use openstation_app::assistant::{self, AiSettings, Phase, Session, Step};
use openstation_app::hook::AppAutomation;
use openstation_app::settings::PermissionMode;
use openstation_app::state::AppState;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// One scripted answer: its status, its headers and its body. An answer
/// that asks for another try (429, 5xx, 529) carries `retry-after-ms: 0`
/// ([`busy`]) so that no test waits through the real backoff.
type Answer = (u16, Vec<(String, String)>, String);

/// Answers in turn, recording each request: its body, where it went and how
/// long it may wait.
struct Scripted {
    answers: Mutex<Vec<Answer>>,
    seen: Mutex<Vec<Value>>,
    urls: Mutex<Vec<String>>,
    timeouts: Mutex<Vec<Option<u32>>>,
}

impl Scripted {
    /// These answers, in turn.
    fn new(answers: Vec<Answer>) -> Arc<Self> {
        Arc::new(Self {
            answers: Mutex::new(answers),
            seen: Mutex::new(Vec::new()),
            urls: Mutex::new(Vec::new()),
            timeouts: Mutex::new(Vec::new()),
        })
    }

    /// These streams, each answered with status 200 and no headers.
    fn ok(bodies: Vec<String>) -> Arc<Self> {
        Self::new(bodies.into_iter().map(answer).collect())
    }
}

/// A stream answered with status 200 and no headers.
fn answer(body: String) -> Answer {
    (200, Vec::new(), body)
}

/// "Overloaded" (HTTP 529) asking for another try at once.
fn busy() -> Answer {
    (
        529,
        vec![("retry-after-ms".to_owned(), "0".to_owned())],
        r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#.to_owned(),
    )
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
        self.urls.lock().unwrap().push(req.url.clone());
        self.timeouts.lock().unwrap().push(req.timeout_ms);
        let (status, headers, body) = self.answers.lock().unwrap().remove(0);
        for c in body.as_bytes().chunks(11) {
            sink(c);
        }
        Ok(HttpHead { status, headers })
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

// The refusal and fallback streams below are built from the event shapes of
// Anthropic's refusal and server-side fallback pages (read 2026-12-23; the
// fallback feature is in beta). They are not captured streams.

fn stream_start(model: &str) -> String {
    format!(
        "event: message_start\ndata: {}\n\n",
        json!({"type": "message_start", "message": {"model": model, "usage": {"input_tokens": 1000, "output_tokens": 1}}})
    )
}

fn text_block(i: usize, text: &str) -> String {
    format!(
        "event: content_block_start\ndata: {}\n\nevent: content_block_delta\ndata: {}\n\nevent: content_block_stop\ndata: {}\n\n",
        json!({"type": "content_block_start", "index": i, "content_block": {"type": "text", "text": ""}}),
        json!({"type": "content_block_delta", "index": i, "delta": {"type": "text_delta", "text": text}}),
        json!({"type": "content_block_stop", "index": i}),
    )
}

/// A complete tool call: its arguments arrive and the block closes.
fn tool_block(i: usize, id: &str, name: &str, input: &Value) -> String {
    format!(
        "event: content_block_start\ndata: {}\n\nevent: content_block_delta\ndata: {}\n\nevent: content_block_stop\ndata: {}\n\n",
        json!({"type": "content_block_start", "index": i, "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}}),
        json!({"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": input.to_string()}}),
        json!({"type": "content_block_stop", "index": i}),
    )
}

/// The end of a stream: `delta` holds the stop reason.
fn stream_end(delta: &Value) -> String {
    format!(
        "event: message_delta\ndata: {}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        json!({"type": "message_delta", "delta": delta, "usage": {"output_tokens": 40}})
    )
}

/// An Anthropic stream the provider declines after `text` and (when given)
/// a complete tool call: the refusal replaces `stop_reason: "tool_use"`,
/// and `stop_details` comes beside it in the `delta` of `message_delta`.
fn turn_refused(text: &str, tool: Option<(&str, &str, Value)>, category: Option<&str>) -> String {
    let mut s = stream_start("claude-opus-5-5");
    let mut i = 0;
    if !text.is_empty() {
        s.push_str(&text_block(i, text));
        i += 1;
    }
    if let Some((id, name, input)) = &tool {
        s.push_str(&tool_block(i, id, name, input));
    }
    s.push_str(&stream_end(&json!({
        "stop_reason": "refusal",
        "stop_details": {"type": "refusal", "category": category, "explanation": null}
    })));
    s
}

/// An Anthropic stream a fallback model takes over partway (server-side
/// fallback): the requested model writes `before` and a complete tool
/// call, the `fallback` block (a start and a stop, no deltas) marks the
/// handover, and the model `to` writes `after` and ends the turn.
fn turn_fallback_partway(before: &str, tool: (&str, &str, Value), to: &str, after: &str) -> String {
    let (id, name, input) = &tool;
    let mut s = stream_start("claude-opus-5-5");
    s.push_str(&text_block(0, before));
    s.push_str(&tool_block(1, id, name, input));
    s.push_str(&format!(
        "event: content_block_start\ndata: {}\n\nevent: content_block_stop\ndata: {}\n\n",
        json!({"type": "content_block_start", "index": 2, "content_block": {
            "type": "fallback", "from": {"model": "claude-opus-5-5"}, "to": {"model": to},
            "trigger": {"type": "refusal", "category": "cyber"}}}),
        json!({"type": "content_block_stop", "index": 2}),
    ));
    s.push_str(&text_block(3, after));
    s.push_str(&stream_end(&json!({"stop_reason": "end_turn"})));
    s
}

// The OpenAI and Gemini streams below are built from the documented event
// and chunk shapes (the fixtures in crates/ai-core/tests/fixtures name the
// pages); none of the providers shows a stream with two calls, so these are
// constructed, not captured streams.

/// An OpenAI Responses stream: optional text, then each call as its own
/// output item, then `response.completed` holding every item.
fn turn_responses(text: &str, calls: &[(&str, &str, Value)]) -> String {
    let mut s = format!(
        "data: {}\n\n",
        json!({"type": "response.created", "response": {"id": "resp_1", "status": "in_progress", "output": [], "usage": null}})
    );
    let mut items = Vec::new();
    if !text.is_empty() {
        let item = json!({"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
            "content": [{"type": "output_text", "text": text, "annotations": []}]});
        s.push_str(&format!(
            "data: {}\n\ndata: {}\n\n",
            json!({"type": "response.output_text.delta", "item_id": "msg_1", "output_index": 0, "content_index": 0, "delta": text}),
            json!({"type": "response.output_item.done", "output_index": 0, "item": item}),
        ));
        items.push(item);
    }
    for (id, name, input) in calls {
        let at = items.len();
        let fc = format!("fc_{id}");
        let args = input.to_string();
        s.push_str(&format!(
            "data: {}\n\ndata: {}\n\n",
            json!({"type": "response.output_item.added", "output_index": at,
                "item": {"type": "function_call", "id": fc, "call_id": id, "name": name, "arguments": "", "status": "in_progress"}}),
            json!({"type": "response.function_call_arguments.delta", "item_id": fc, "output_index": at, "delta": args}),
        ));
        let item = json!({"type": "function_call", "id": fc, "call_id": id, "name": name, "arguments": args, "status": "completed"});
        s.push_str(&format!(
            "data: {}\n\n",
            json!({"type": "response.output_item.done", "output_index": at, "item": item})
        ));
        items.push(item);
    }
    s.push_str(&format!(
        "data: {}\n\n",
        json!({"type": "response.completed", "response": {"id": "resp_1", "status": "completed", "output": items,
            "usage": {"input_tokens": 1000, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 40, "total_tokens": 1040}}})
    ));
    s
}

/// An OpenAI Chat Completions stream: optional text, then the calls'
/// pieces joined by `index`, the finish reason and the usage chunk.
fn turn_chat(text: &str, calls: &[(&str, &str, Value)]) -> String {
    let chunk = |delta: Value, finish: Value| {
        format!(
            "data: {}\n\n",
            json!({"object": "chat.completion.chunk", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]})
        )
    };
    let mut s = chunk(json!({"role": "assistant", "content": text}), Value::Null);
    for (i, (id, name, _)) in calls.iter().enumerate() {
        s.push_str(&chunk(
            json!({"tool_calls": [{"index": i, "id": id, "type": "function", "function": {"name": name, "arguments": ""}}]}),
            Value::Null,
        ));
    }
    for (i, (_, _, input)) in calls.iter().enumerate() {
        s.push_str(&chunk(
            json!({"tool_calls": [{"index": i, "function": {"arguments": input.to_string()}}]}),
            Value::Null,
        ));
    }
    let finish = if calls.is_empty() {
        "stop"
    } else {
        "tool_calls"
    };
    s.push_str(&chunk(json!({}), json!(finish)));
    s.push_str(&format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"object": "chat.completion.chunk", "choices": [], "usage": {"prompt_tokens": 1000, "completion_tokens": 40, "total_tokens": 1040}})
    ));
    s
}

/// A Gemini stream: optional text, then the calls as `functionCall` parts
/// without ids, a thought signature on the first call only.
fn turn_gemini(text: &str, calls: &[(&str, &str, Value)]) -> String {
    let mut parts = Vec::new();
    if !text.is_empty() {
        parts.push(json!({"text": text}));
    }
    for (k, (_, name, input)) in calls.iter().enumerate() {
        let mut part = json!({"functionCall": {"name": name, "args": input}});
        if k == 0 {
            part["thoughtSignature"] = json!("U2lnbmF0dXJlX0E=");
        }
        parts.push(part);
    }
    format!(
        "data: {}\n\n",
        json!({"candidates": [{"content": {"parts": parts, "role": "model"}, "finishReason": "STOP", "index": 0}],
            "usageMetadata": {"promptTokenCount": 1000, "candidatesTokenCount": 40, "totalTokenCount": 1040},
            "modelVersion": "gemini-helium"})
    )
}

/// The wire formats these tests script: server-sent events from a provider
/// with a key. Bedrock Converse arrives as an AWS event stream and is signed
/// for AWS; its turns and its parallel tool calls are tested in ai-core
/// (`providers::bedrock`), not through a scripted provider here.
const SCRIPTED_KINDS: [Kind; 4] = [
    Kind::Anthropic,
    Kind::OpenAiResponses,
    Kind::OpenAiChat,
    Kind::Gemini,
];

/// For the arm of a wire format these tests do not script.
fn not_scripted_here(kind: Kind) -> ! {
    panic!("{kind:?} is not scripted in these tests (see SCRIPTED_KINDS)")
}

/// A turn in the wire format of `kind`.
fn turn_in(kind: Kind, text: &str, calls: &[(&str, &str, Value)]) -> String {
    match kind {
        Kind::Anthropic => {
            let mut s = stream_start("claude-opus-5-5");
            let mut i = 0;
            if !text.is_empty() {
                s.push_str(&text_block(i, text));
                i += 1;
            }
            for (id, name, input) in calls {
                s.push_str(&tool_block(i, id, name, input));
                i += 1;
            }
            let stop = if calls.is_empty() {
                "end_turn"
            } else {
                "tool_use"
            };
            s.push_str(&stream_end(&json!({ "stop_reason": stop })));
            s
        }
        Kind::OpenAiResponses => turn_responses(text, calls),
        Kind::OpenAiChat => turn_chat(text, calls),
        Kind::Gemini => turn_gemini(text, calls),
        Kind::BedrockConverse => not_scripted_here(kind),
    }
}

/// Settings with a key store of their own (`AiSettings::with_store`): keys
/// never reach the system's credential store, and two tests running at once
/// never share one. `folder`: where the settings, chats and ledger are kept
/// (`None`: in memory).
fn own_store(folder: Option<std::path::PathBuf>) -> AiSettings {
    AiSettings::with_store(folder, Arc::new(ai_core::secrets::MemoryStore::default()))
}

/// Keep the test key of `p` in `ai`'s store (a provider made by another
/// `setup_kind` call has its key in that call's store).
fn keep_key(ai: &AiSettings, p: &ai_core::Provider) {
    ai.secrets()
        .set(&ai_core::secrets::key_name(&p.id), "sk-test")
        .unwrap();
}

/// A provider of this wire format (its preset) at a local address that is
/// never reached, with a key and the full tool set.
fn setup_kind(kind: Kind) -> (AiSettings, ai_core::Provider) {
    let mut ai = own_store(None);
    let mut p = ai_core::providers::presets()
        .into_iter()
        .map(|x| x.provider)
        .find(|x| x.kind == kind)
        .unwrap();
    p.base_url = if kind == Kind::Anthropic {
        "http://127.0.0.1:9".into()
    } else {
        "http://127.0.0.1:9/v1".into()
    };
    p.compact_tools = false;
    ai.providers.push(p.clone());
    ai.secrets()
        .set(&ai_core::secrets::key_name(&p.id), "sk-test")
        .unwrap();
    (ai, p)
}

fn setup() -> (AiSettings, ai_core::Provider) {
    let mut ai = own_store(None);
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
    let t = Scripted::ok(script());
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
    let t = Scripted::ok(script());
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
    ai.budgets.total.chat_tokens = Some(1_000);
    let t2 = Scripted::ok(script());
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
    let t = Scripted::ok(vec![
        turn(
            "",
            Some((
                "toolu_1",
                "command",
                json!({"text": "move paths=Path_10 d=0,0,20"}),
            )),
        ),
        turn("Raised by 20 mm.", None),
    ]);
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
        11,
        "command + five + read_more + skill + agent + memory_read + memory_write"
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
    let t = Scripted::ok(vec![
        turn("", Some(("toolu_1", "find", json!({"text": "Path_10"})))),
        turn("Goal: raise Path_10. Found it; nothing changed yet.", None),
        turn("Done.", None),
    ]);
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
    let t = Scripted::ok(vec![
        turn(
            "",
            Some((
                "toolu_1",
                "align",
                json!({"paths": "Path_10", "to": "Table.top", "offset": 50}),
            )),
        ),
        turn("Understood, nothing moved.", None),
    ]);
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
    ai.budgets.total.chat_tokens = Some(1_000);
    let t = Scripted::ok(script());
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

/// A ledger holding one earlier turn of `provider` today, costing `usd`.
fn spent_today(provider: &str, usd: f64) -> ai_core::usage::Ledger {
    let mut l = ai_core::usage::Ledger::load(None);
    l.record(ai_core::usage::Entry {
        at: ai_core::usage::now(),
        provider: provider.to_owned(),
        model: "claude-opus-5-5".to_owned(),
        chat: "an earlier chat".to_owned(),
        usage: ai_core::Usage {
            input: 2_000,
            output: 100,
            ..Default::default()
        },
        cost: Some(usd),
    })
    .unwrap();
    l
}

#[test]
fn a_provider_budget_waits_for_go_on() {
    use openstation_app::api::{self, Call, Ctx};
    // GIVEN Anthropic and OpenAI set up, and a day limit of $0.01 for
    // Anthropic alone, set through the engine as Preferences does.
    let (ai, anthropic) = setup();
    let (_, openai) = setup_kind(Kind::OpenAiResponses);
    let mut settings = openstation_app::settings::Settings::in_memory();
    settings.ai = ai;
    settings.ai.providers.push(openai.clone());
    keep_key(&settings.ai, &openai);
    let mut app = AppAutomation::new(AppState::demo());
    fn run(
        app: &mut AppAutomation,
        settings: &mut openstation_app::settings::Settings,
        line: &str,
    ) -> Result<api::Outcome, api::ApiError> {
        let mut ctx = Ctx {
            app,
            settings: Some(settings),
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
    }
    let set = run(
        &mut app,
        &mut settings,
        &format!("ai.budget provider={} day_usd=0.01", anthropic.id),
    )
    .unwrap();
    assert!(set.message.contains(&anthropic.id), "{}", set.message);
    assert_eq!(
        settings.ai.budgets.of(&anthropic.id).unwrap().day_usd,
        Some(0.01)
    );
    assert!(
        settings.ai.budgets.total.is_empty(),
        "the total is untouched"
    );
    let e = run(
        &mut app,
        &mut settings,
        "ai.budget provider=nobody day_usd=1",
    )
    .unwrap_err();
    assert!(
        e.message.contains("there is no provider nobody"),
        "{}",
        e.message
    );
    // AND Anthropic already spent $0.02 today.
    let t = Scripted::ok(script());
    let mut s = session(&settings.ai, &anthropic, &t).with_ledger(spent_today(&anthropic.id, 0.02));
    // WHEN the user asks.
    s.send(&mut app, "Put Path_10 on the table.").unwrap();
    // THEN nothing is sent, and the chat waits, naming the provider's day
    // (the preset's id is "anthropic").
    assert_eq!(anthropic.id, "anthropic");
    let Phase::Budget(why) = s.phase.clone() else {
        panic!("{:?}", s.phase)
    };
    assert_eq!(
        why,
        format!("{} today: $0.02 of $0.01", anthropic.id),
        "the provider's own limit, by name"
    );
    assert!(matches!(s.poll(false, &mut |_| {}), Step::Budget(_)));
    assert!(t.seen.lock().unwrap().is_empty(), "nothing sent past it");
    assert!(
        matches!(s.chat.transcript.last(), Some(assistant::Shown::Notice(n)) if n.contains(why.as_str())),
        "{:?}",
        s.chat.transcript.last()
    );
    // AND OpenAI, with the same spending on record, still answers: its
    // turns are measured against the total only (none set).
    let o = Scripted::ok(vec![turn_in(Kind::OpenAiResponses, "Hello.", &[])]);
    let mut other =
        session(&settings.ai, &openai, &o).with_ledger(spent_today(&anthropic.id, 0.02));
    other.send(&mut app, "Say hello.").unwrap();
    assert!(matches!(until_still(&mut other), Step::Finished));
    assert_eq!(o.seen.lock().unwrap().len(), 1);
    assert!(o.urls.lock().unwrap()[0].ends_with("/responses"));
    // AND a total limit counts every provider's spending: Anthropic's $0.02
    // against a total of $0.01 stops OpenAI too, with the total's words.
    run(&mut app, &mut settings, "ai.budget day_usd=0.01").unwrap();
    other.retune(&settings.ai);
    assert_eq!(
        other.budget_state(),
        ai_core::usage::BudgetState::Over("today: $0.02 of $0.01".to_owned())
    );
    // WHEN the user clears Anthropic's limits (and the total), THEN the
    // first chat is within its budget again and goes on.
    run(
        &mut app,
        &mut settings,
        &format!("ai.budget provider={} clear=true", anthropic.id),
    )
    .unwrap();
    run(&mut app, &mut settings, "ai.budget clear=true").unwrap();
    assert!(settings.ai.budgets.of(&anthropic.id).is_none());
    s.retune(&settings.ai);
    assert_eq!(s.budget_state(), ai_core::usage::BudgetState::Fine);
    s.go_on();
    assert!(matches!(until_still(&mut s), Step::Tools(_)));
    assert_eq!(t.seen.lock().unwrap().len(), 1);
}

#[test]
fn compact_now_then_resume_a_kept_chat() {
    let (ai, p) = setup();
    let t = Scripted::ok(vec![
        turn("The station has a robot, a table and a plate.", None),
        turn(
            "Goal: understand the station. Seen: robot, table, plate.",
            None,
        ),
        turn("Path_10 has three moves.", None),
    ]);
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
    settings.ai = own_store(None);
    let mut app = AppAutomation::new(AppState::demo());
    let mut run = |line: &str| {
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
    };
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
        "ai.chat.new",
        "ai.new",
        "ai.pin text=x",
        "ai.instructions text=x",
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
    // A provider with limits of its own gets a row of its own in ai.usage
    // (no provider= given), beside the total's.
    run("ai.budget provider=claude-cmd day_usd=3").unwrap();
    let usage = run("ai.usage days=0").unwrap();
    assert!(
        usage.rows.iter().any(|r| r == "within the budget"),
        "the total's row: {:?}",
        usage.rows
    );
    assert!(
        usage
            .rows
            .iter()
            .any(|r| r == "claude-cmd: within its own budget"),
        "the provider's own row: {:?}",
        usage.rows
    );
    // Removing the provider removes its own limits too, and says so.
    let removed = run("ai.provider.remove id=claude-cmd").unwrap();
    assert!(
        removed.message.contains("its spending limits removed"),
        "{}",
        removed.message
    );
    assert!(
        run("ai.usage days=0")
            .unwrap()
            .rows
            .iter()
            .all(|r| !r.starts_with("claude-cmd")),
        "no row for a removed provider's limits"
    );
    assert!(
        run("ai.provider.list")
            .unwrap()
            .rows
            .iter()
            .all(|r| !r.starts_with("claude-cmd"))
    );
    // What was set.
    assert_eq!(settings.ai.mode, PermissionMode::Auto);
    assert_eq!(settings.ai.budgets.total.day_usd, Some(5.0));
    assert_eq!(settings.ai.budgets.total.chat_tokens, Some(200_000));
    assert!(
        settings.ai.budgets.of("claude-cmd").is_none(),
        "a removed provider's own limits go too"
    );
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
    let t = Scripted::ok(vec![two, turn("Both looked up.", None)]);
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

/// The results the second request of a two-call round carries, read in the
/// provider's own form: (call id, result text), in the order sent.
fn results_sent(kind: Kind, body: &Value) -> Vec<(String, String)> {
    let s = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    match kind {
        Kind::Anthropic => body["messages"][2]["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|b| b["type"] == "tool_result")
            .map(|b| (s(&b["tool_use_id"]), s(&b["content"][0]["text"])))
            .collect(),
        Kind::OpenAiResponses => body["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["type"] == "function_call_output")
            .map(|i| (s(&i["call_id"]), s(&i["output"][0]["text"])))
            .collect(),
        Kind::OpenAiChat => body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "tool")
            .map(|m| (s(&m["tool_call_id"]), s(&m["content"])))
            .collect(),
        // Gemini answers by name: the ids are OpenStation's own.
        Kind::Gemini => body["contents"][2]["parts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                let r = &p["functionResponse"];
                (s(&r["name"]), s(&r["response"]["result"]))
            })
            .collect(),
        Kind::BedrockConverse => not_scripted_here(kind),
    }
}

#[test]
fn parallel_calls_from_every_wire_format_come_back_in_order() {
    let calls = [
        ("call_a", "find", json!({"text": "the table"})),
        ("call_b", "describe", json!({"name": "Path_10"})),
    ];
    for kind in SCRIPTED_KINDS {
        // GIVEN a provider of this kind whose first answer calls two tools.
        let (ai, p) = setup_kind(kind);
        let t = Scripted::ok(vec![
            turn_in(kind, "Looking both up.", &calls),
            turn_in(kind, "Both looked up.", &[]),
        ]);
        let mut app = AppAutomation::new(AppState::demo());
        let mut s = session(&ai, &p, &t);
        // WHEN the user asks.
        s.send(&mut app, "Find the table and describe Path_10.")
            .unwrap();
        let Step::Tools(handed) = until_still(&mut s) else {
            panic!("{kind:?}: tools expected")
        };
        // THEN both tools are handed out, in the model's order ...
        assert_eq!(
            handed
                .iter()
                .map(|(i, c)| (*i, c.name.as_str()))
                .collect::<Vec<_>>(),
            [(0, "find"), (1, "describe")],
            "{kind:?}"
        );
        // ... run (answers arriving in the other order) ...
        let mut rs: Vec<_> = handed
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
        assert!(matches!(until_still(&mut s), Step::Finished), "{kind:?}");
        let tools: Vec<&str> = s
            .chat
            .transcript
            .iter()
            .filter_map(|x| match x {
                assistant::Shown::Tool { name, .. } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(tools, ["find", "describe"], "{kind:?}");
        // ... and their results are kept in one message, in call order.
        let ids: Vec<String> = s.chat.history[1]
            .tool_calls()
            .map(|(id, _, _)| id.to_owned())
            .collect();
        assert_eq!(ids.len(), 2, "{kind:?}");
        let kept: Vec<&str> = s.chat.history[2]
            .parts
            .iter()
            .filter_map(|x| match x {
                Part::ToolResult { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(kept, [ids[0].as_str(), ids[1].as_str()], "{kind:?}");
        assert!(
            matches!(s.chat.transcript.last(), Some(assistant::Shown::Assistant { text, .. }) if text == "Both looked up."),
            "{kind:?}: {:?}",
            s.chat.transcript.last()
        );
        // The next request carries them in the provider's own form.
        let seen = t.seen.lock().unwrap();
        assert_eq!(seen.len(), 2, "{kind:?}");
        let sent = results_sent(kind, &seen[1]);
        let keys: Vec<&str> = sent.iter().map(|(k, _)| k.as_str()).collect();
        let want: [&str; 2] = if kind == Kind::Gemini {
            ["find", "describe"]
        } else {
            ["call_a", "call_b"]
        };
        assert_eq!(keys, want, "{kind:?}: {sent:?}");
        assert!(
            sent[1].1.contains("Path_10"),
            "{kind:?}: the describe result: {sent:?}"
        );
        match kind {
            Kind::OpenAiResponses => {
                let shape: Vec<&str> = seen[1]["input"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|i| i["type"].as_str().or_else(|| i["role"].as_str()).unwrap())
                    .collect();
                assert_eq!(
                    shape,
                    [
                        "user",
                        "message",
                        "function_call",
                        "function_call",
                        "function_call_output",
                        "function_call_output"
                    ],
                    "the turn's items as they came, then the results"
                );
            }
            Kind::OpenAiChat => {
                let m = seen[1]["messages"].as_array().unwrap();
                let roles: Vec<&str> = m.iter().map(|x| x["role"].as_str().unwrap()).collect();
                assert_eq!(roles, ["system", "user", "assistant", "tool", "tool"]);
                assert_eq!(m[2]["tool_calls"][0]["id"], "call_a");
                assert_eq!(m[2]["tool_calls"][1]["id"], "call_b");
            }
            Kind::Gemini => {
                let c = seen[1]["contents"].as_array().unwrap();
                assert_eq!(c.len(), 3, "question, the model's turn, the two answers");
                let parts = c[1]["parts"].as_array().unwrap();
                assert_eq!(parts[1]["thoughtSignature"], "U2lnbmF0dXJlX0E=");
                assert!(parts[2].get("thoughtSignature").is_none());
            }
            Kind::Anthropic => {
                let m = &seen[1]["messages"][1]["content"];
                assert_eq!(m[1]["id"], "call_a");
                assert_eq!(m[2]["id"], "call_b");
            }
            Kind::BedrockConverse => not_scripted_here(kind),
        }
        let url = t.urls.lock().unwrap()[1].clone();
        let tail = match kind {
            Kind::Anthropic => "/v1/messages",
            Kind::OpenAiResponses => "/v1/responses",
            Kind::OpenAiChat => "/v1/chat/completions",
            Kind::Gemini => ":streamGenerateContent?alt=sse",
            Kind::BedrockConverse => not_scripted_here(kind),
        };
        assert!(url.ends_with(tail), "{kind:?}: {url}");
    }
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

/// Drive a session as a caller in Auto does: every tool call it hands out
/// is run, until the chat waits for the user.
fn drive(s: &mut Session, app: &mut AppAutomation) -> Step {
    loop {
        match until_still(s) {
            Step::Tools(calls) => {
                for (i, tc) in calls {
                    let r = assistant::run_tool_headless(app, PermissionMode::Auto, &tc);
                    s.give(i, r);
                }
            }
            other => return other,
        }
    }
}

/// The arguments of a `target.create` that adds the target `name`.
fn new_target(name: &str) -> Value {
    json!({"name": name, "at": "1500,0,800"})
}

fn last_notice(s: &Session) -> &str {
    match s.chat.transcript.last() {
        Some(assistant::Shown::Notice(n)) => n,
        other => panic!("a notice should end the transcript, not {other:?}"),
    }
}

#[test]
fn a_refused_turn_runs_no_tool_and_leaves_no_trace() {
    let (ai, p) = setup();
    let mut app = AppAutomation::new(AppState::demo());

    // The call these streams carry is a real one: in a turn that is not
    // declined it runs and adds its target.
    let t = Scripted::ok(vec![
        turn(
            "",
            Some(("toolu_0", "target_create", new_target("p_control"))),
        ),
        turn("Added.", None),
    ]);
    let mut s = session(&ai, &p, &t);
    s.send(&mut app, "Make a target called p_control.").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    assert!(
        app.state.target_by_name("p_control").is_some(),
        "the same call, not declined, adds its target"
    );

    // GIVEN text, a complete tool call, then a refusal in place of
    // `stop_reason: "tool_use"`, as the first answer to a request.
    let words = "Make a target called p_declined.";
    let t = Scripted::ok(vec![
        turn_refused(
            "I will add the target.",
            Some(("toolu_1", "target_create", new_target("p_declined"))),
            Some("cyber"),
        ),
        turn("The table is a fixture.", None),
    ]);
    let mut s = session(&ai, &p, &t);
    let before = s.chat.history.len();
    // WHEN the user asks.
    s.send(&mut app, words).unwrap();
    let step = drive(&mut s, &mut app);
    // THEN nothing ran.
    assert!(matches!(step, Step::Finished), "{step:?}");
    assert!(
        app.state.target_by_name("p_declined").is_none(),
        "a declined turn's tool call never runs"
    );
    assert_eq!(s.phase, Phase::Idle);
    // The declined words are out of the history and back with the user.
    assert_eq!(s.chat.history.len(), before);
    assert_eq!(s.declined.as_deref(), Some(words));
    // The transcript keeps what the user wrote and says what happened; it
    // shows no answer and no tool row.
    assert_eq!(
        s.chat.transcript.first(),
        Some(&assistant::Shown::user(words))
    );
    assert_eq!(s.chat.transcript.len(), 2, "{:?}", s.chat.transcript);
    let n = last_notice(&s);
    assert!(
        n.contains("declined") && n.contains("cyber") && n.contains("I will add the target."),
        "{n}"
    );
    assert!(n.contains("rephrase"), "it says what to do: {n}");
    assert_eq!(
        s.chat.usage.total(),
        1_040,
        "a declined turn is still paid for"
    );
    // A later summary does not bring the declined words back either.
    assert!(
        !assistant::summary_request(&s.chat, None)[0]
            .text()
            .contains("p_declined")
    );
    // A following request holds neither the refused answer nor the
    // declined words.
    s.send(&mut app, "Where is the table?").unwrap();
    assert!(s.declined.is_none(), "a new request: nothing to give back");
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    {
        let seen = t.seen.lock().unwrap();
        assert_eq!(seen.len(), 2);
        let msgs = seen[1]["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 1, "one user message: {msgs:?}");
        let sent = seen[1]["messages"].to_string();
        assert!(sent.contains("<station>") && sent.contains("Where is the table?"));
        for gone in ["p_declined", "toolu_1", "I will add the target"] {
            assert!(!sent.contains(gone), "{gone} was sent again: {sent}");
        }
        let urls = t.urls.lock().unwrap();
        assert_eq!(urls.len(), 2);
        assert!(urls.iter().all(|u| u.ends_with("/v1/messages")), "{urls:?}");
    }
    assert!(
        matches!(s.chat.transcript.last(), Some(assistant::Shown::Assistant { text, .. }) if text == "The table is a fixture.")
    );

    // Second case. GIVEN a tool round done, then (after an overloaded try
    // that is tried again at once) a declined turn with no category.
    let t = Scripted::new(vec![
        answer(turn(
            "Let me look.",
            Some(("toolu_2", "find", json!({"text": "the table"}))),
        )),
        busy(),
        answer(turn_refused(
            "",
            Some(("toolu_3", "target_create", new_target("p_declined"))),
            None,
        )),
        answer(turn("The table is a fixture.", None)),
    ]);
    let mut s = session(&ai, &p, &t);
    s.send(&mut app, "Find the table, then put a target on it.")
        .unwrap();
    let step = drive(&mut s, &mut app);
    assert!(matches!(step, Step::Finished), "{step:?}");
    assert_eq!(
        t.seen.lock().unwrap().len(),
        3,
        "the first turn, the overloaded try, the declined turn"
    );
    // THEN nothing of the declined turn ran, and the history still ends
    // with the tool result of the round before it.
    assert!(app.state.target_by_name("p_declined").is_none());
    assert!(
        s.declined.is_none(),
        "the work so far stays, so nothing is given back"
    );
    assert_eq!(s.chat.history.len(), 3, "the request, the call, its result");
    let last = s.chat.history.last().unwrap();
    assert_eq!(last.role, Role::User);
    assert!(
        matches!(last.parts.as_slice(), [Part::ToolResult { id, .. }] if id == "toolu_2"),
        "{:?}",
        last.parts
    );
    let tools: Vec<&str> = s
        .chat
        .transcript
        .iter()
        .filter_map(|x| match x {
            assistant::Shown::Tool { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(tools, ["find"]);
    let n = last_notice(&s);
    assert!(
        n.contains("declined") && n.contains("no category") && n.contains("say how to go on"),
        "{n}"
    );
    // The chat goes on from the tool result.
    s.send(&mut app, "Just tell me what the table is.").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    let seen = t.seen.lock().unwrap();
    let msgs = seen[3]["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 3);
    assert_eq!(msgs[2]["content"][0]["type"], "tool_result");
    assert_eq!(msgs[2]["content"][0]["tool_use_id"], "toolu_2");
    assert_eq!(
        msgs[2]["content"][1]["text"],
        "Just tell me what the table is."
    );
    let sent = seen[3]["messages"].to_string();
    assert!(!sent.contains("toolu_3") && !sent.contains("p_declined"));
}

#[test]
fn a_tool_call_before_a_server_side_handover_is_not_run() {
    let (ai, p) = setup();
    let mut app = AppAutomation::new(AppState::demo());
    // GIVEN a turn the requested model began (text, a complete tool call)
    // and a fallback model took over and finished.
    let t = Scripted::ok(vec![
        turn_fallback_partway(
            "I will add the target.",
            ("toolu_1", "target_create", new_target("p_handover")),
            "claude-sonnet-5-6",
            " Where should it go?",
        ),
        turn("On the table, then.", None),
    ]);
    let mut s = session(&ai, &p, &t);
    s.send(&mut app, "Make a target called p_handover.")
        .unwrap();
    let step = drive(&mut s, &mut app);
    // THEN the call from before the handover is not run or shown.
    assert!(matches!(step, Step::Finished), "{step:?}");
    assert!(app.state.target_by_name("p_handover").is_none());
    assert!(
        !s.chat
            .transcript
            .iter()
            .any(|x| matches!(x, assistant::Shown::Tool { .. }))
    );
    // The turn is an answer, so it is kept: the text of both models, the
    // handover block between them, under the model that answered.
    assert!(s.declined.is_none());
    assert_eq!(s.chat.history.len(), 2);
    let kept = s.chat.history[1].native.as_ref().unwrap();
    assert_eq!(kept.model, "claude-sonnet-5-6");
    let kinds = |v: &Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|b| b["type"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(kinds(&kept.value), ["text", "fallback", "text"]);
    assert!(
        matches!(s.chat.transcript.last(), Some(assistant::Shown::Assistant { text, .. }) if text == "I will add the target. Where should it go?")
    );
    // WHEN the chat goes on, the turn goes back without the call. This
    // provider is a local address, not Anthropic's own API: the fallback
    // beta is not sent there, so the handover block is left out too.
    s.send(&mut app, "On the table.").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    let seen = t.seen.lock().unwrap();
    assert_eq!(kinds(&seen[1]["messages"][1]["content"]), ["text", "text"]);
    assert!(seen[1].get("fallbacks").is_none());
    assert!(!seen[1]["messages"].to_string().contains("toolu_1"));
}

#[test]
fn a_declined_summary_keeps_the_history() {
    let (ai, p) = setup();
    let t = Scripted::ok(vec![
        turn("The station has a robot, a table and a plate.", None),
        // The summary request is declined after it began to write.
        turn_refused("Goal: under", None, Some("cyber")),
    ]);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &p, &t);
    s.send(&mut app, "What is in this station?").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    let before = s.chat.history.clone();
    s.compact(None).unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    assert_eq!(
        s.chat.history, before,
        "a declined summary replaces nothing"
    );
    assert!(
        !s.chat
            .transcript
            .iter()
            .any(|x| matches!(x, assistant::Shown::Compacted { .. }))
    );
    let n = last_notice(&s);
    assert!(
        n.contains("summary was declined") && n.contains("cyber"),
        "{n}"
    );
    assert_eq!(s.phase, Phase::Idle);
}

/// The requests of a run that were summary requests (they carry no tools).
fn summary_requests(t: &Scripted) -> Vec<usize> {
    t.seen
        .lock()
        .unwrap()
        .iter()
        .enumerate()
        .filter(|(_, b)| b.get("tools").is_none())
        .map(|(i, _)| i)
        .collect()
}

#[test]
fn a_declined_summary_is_not_asked_for_again_every_round() {
    let (mut ai, p) = setup();
    ai.compact_at = Some(0.5);
    let t = Scripted::ok(vec![
        turn("The station has a robot, a table and a plate.", None),
        // From here the context is full: the summary is declined ...
        turn_refused("Goal:", None, Some("cyber")),
        // ... and the tool loop goes on without another summary request.
        turn("", Some(("toolu_1", "find", json!({"text": "the table"})))),
        turn("", Some(("toolu_2", "find", json!({"text": "the plate"})))),
        turn("Both found.", None),
    ]);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &p, &t);
    s.send(&mut app, "What is in this station?").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    // GIVEN a context that is full at every request from now on.
    s.provider.context_window = Some(200);
    // WHEN the summary of it is declined and two tool rounds follow.
    s.send(&mut app, "Find the table, then the plate.").unwrap();
    let step = drive(&mut s, &mut app);
    // THEN one summary request was sent, not one per round.
    assert!(matches!(step, Step::Finished), "{step:?}");
    assert_eq!(t.seen.lock().unwrap().len(), 5);
    assert_eq!(summary_requests(&t), [1], "one summary request only");
    let notices = s
        .chat
        .transcript
        .iter()
        .filter(|x| matches!(x, assistant::Shown::Notice(n) if n.contains("summary was declined")))
        .count();
    assert_eq!(notices, 1);
    assert!(
        matches!(s.chat.transcript.last(), Some(assistant::Shown::Assistant { text, .. }) if text == "Both found.")
    );
}

#[test]
fn a_request_declined_right_after_a_summary_comes_back() {
    let (mut ai, p) = setup();
    ai.compact_at = Some(0.5);
    let words = "Make a target called p_declined.";
    let t = Scripted::ok(vec![
        turn("The station has a robot, a table and a plate.", None),
        // The context is full when the user writes: a summary first ...
        turn(
            "Goal: look at the station. It has a robot, a table and a plate.",
            None,
        ),
        // ... then the request's first answer is declined.
        turn_refused(
            "I will add the target.",
            Some(("toolu_1", "target_create", new_target("p_declined"))),
            Some("cyber"),
        ),
        turn("The table is a fixture.", None),
    ]);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &p, &t);
    s.send(&mut app, "What is in this station?").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    s.provider.context_window = Some(200);
    s.send(&mut app, words).unwrap();
    let step = drive(&mut s, &mut app);
    assert!(matches!(step, Step::Finished), "{step:?}");
    assert!(app.state.target_by_name("p_declined").is_none());
    {
        let seen = t.seen.lock().unwrap();
        assert_eq!(seen.len(), 3, "turn, summary, declined turn");
        // The summarizer did not get the waiting request ...
        assert!(seen[1].get("tools").is_none());
        assert!(!seen[1].to_string().contains("p_declined"));
        // ... it followed the summary word for word.
        let msgs = seen[2]["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 1, "{msgs:?}");
        let content = msgs[0]["content"].as_array().unwrap();
        assert!(
            content[0]["text"]
                .as_str()
                .unwrap()
                .contains("continues from a summary")
        );
        assert_eq!(content.last().unwrap()["text"], words);
    }
    // The words are out of the history (the summary stays), back with the
    // user, and left out of later summaries.
    assert_eq!(s.declined.as_deref(), Some(words));
    assert_eq!(s.chat.history.len(), 1);
    assert!(!format!("{:?}", s.chat.history).contains("p_declined"));
    let shown = s
        .chat
        .transcript
        .iter()
        .position(|x| *x == assistant::Shown::user(words))
        .unwrap();
    assert!(s.chat.excluded.contains(&shown));
    assert!(
        !assistant::summary_request(&s.chat, None)[0]
            .text()
            .contains("p_declined")
    );
    let n = last_notice(&s);
    assert!(n.contains("declined") && n.contains("rephrase"), "{n}");
    // The chat goes on from the summary, without the declined words.
    s.provider.context_window = None;
    s.send(&mut app, "Where is the table?").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    let seen = t.seen.lock().unwrap();
    let sent = seen[3]["messages"].to_string();
    assert!(sent.contains("continues from a summary") && sent.contains("Where is the table?"));
    assert!(!sent.contains("p_declined") && !sent.contains("toolu_1"));
}

/// Anthropic's rate-limit headers (the names of its rate limits page) with
/// `requests` and `input` requests left.
fn limit_headers(requests: u64, input: u64) -> Vec<(String, String)> {
    [
        ("anthropic-ratelimit-requests-limit", "4000".to_owned()),
        (
            "anthropic-ratelimit-requests-remaining",
            requests.to_string(),
        ),
        (
            "anthropic-ratelimit-requests-reset",
            "2026-12-23T10:03:10Z".to_owned(),
        ),
        (
            "anthropic-ratelimit-input-tokens-limit",
            "2000000".to_owned(),
        ),
        (
            "anthropic-ratelimit-input-tokens-remaining",
            input.to_string(),
        ),
        (
            "anthropic-ratelimit-input-tokens-reset",
            "2026-12-23T10:03:12Z".to_owned(),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect()
}

#[test]
fn each_answer_shows_its_cost_and_the_limits() {
    use openstation_app::api::{self, Call, Ctx};
    // Settings in a folder of their own (the ledger, the chats and the
    // limits are files there) with a key store of their own; the provider
    // signs in with nothing.
    let dir = std::env::temp_dir().join(format!(
        "openstation-cost-{}-{}",
        std::process::id(),
        mcp::random_hex()
    ));
    let mut ai = own_store(Some(dir.clone()));
    let mut p = ai_core::providers::presets().remove(0).provider;
    p.base_url = "http://127.0.0.1:9".into();
    p.auth = ai_core::Auth::None;
    ai.providers.push(p.clone());
    // Each scripted turn: 1 000 tokens in, 40 out, by claude-opus-5-5.
    let price = ai
        .prices()
        .lookup("claude-opus-5-5")
        .unwrap()
        .price
        .unwrap();
    let per_turn = price.cost(&ai_core::Usage {
        input: 1000,
        output: 40,
        ..Default::default()
    });
    assert!((per_turn - (1000.0 * 4.0 + 40.0 * 20.0) / 1e6).abs() < 1e-12);
    // The same exchange with the demo station and with a backup opened:
    // one window, the same lines.
    let backup = dir.join("cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let mut with_backup = AppAutomation::default();
    {
        let mut ctx = Ctx {
            app: &mut with_backup,
            settings: None,
        };
        api::run(
            &mut ctx,
            &Call::parse(&format!("open path=\"{}\"", backup.display())).unwrap(),
        )
        .unwrap();
    }
    let mut lines = Vec::new();
    for (round, mut app) in [AppAutomation::new(AppState::demo()), with_backup]
        .into_iter()
        .enumerate()
    {
        let base = 3990 - 10 * round as u64;
        let t = Scripted::new(vec![
            (
                200,
                limit_headers(base + 1, 1_990_000),
                turn("Let me look.", Some(("toolu_1", "overview", json!({})))),
            ),
            (
                200,
                limit_headers(base, 1_989_000),
                turn("It holds what you see.", None),
            ),
        ]);
        let mut s = session(&ai, &p, &t);
        s.send(&mut app, "What is in this station?").unwrap();
        assert!(matches!(drive(&mut s, &mut app), Step::Finished));
        // Each answer (the tool call's too) carries its tokens and cost,
        // equal to the catalogue price.
        let metas: Vec<&assistant::TurnMeta> = s
            .chat
            .transcript
            .iter()
            .filter_map(|x| match x {
                assistant::Shown::Assistant { meta, .. } => meta.as_ref(),
                _ => None,
            })
            .collect();
        assert_eq!(metas.len(), 2, "{:?}", s.chat.transcript);
        for m in &metas {
            assert_eq!(
                (m.provider.as_str(), m.model.as_str()),
                ("anthropic", "claude-opus-5-5")
            );
            assert_eq!((m.usage.input, m.usage.output), (1000, 40));
            assert!((m.cost.unwrap() - per_turn).abs() < 1e-12);
            assert_eq!(
                m.line(),
                format!("1.0k in, 0 cached, 40 out, ${per_turn:.4}, claude-opus-5-5")
            );
        }
        assert!((s.chat.cost - 2.0 * per_turn).abs() < 1e-12);
        // The first answer's line comes before its tool row.
        assert!(matches!(
            &s.chat.transcript[1],
            assistant::Shown::Assistant { meta: Some(_), .. }
        ));
        assert!(matches!(
            &s.chat.transcript[2],
            assistant::Shown::Tool { .. }
        ));
        // The header's limits: the last answer's.
        let l = s.limits("anthropic").unwrap();
        assert_eq!(
            l.requests.as_ref().map(|x| (x.limit, x.remaining)),
            Some((4000, base))
        );
        assert_eq!(l.input.as_ref().map(|x| x.remaining), Some(1_989_000));
        // The kept chat has the lines too, and its Markdown.
        let kept = assistant::load_chats(&ai.chats_dir().unwrap());
        let c = kept.iter().find(|c| c.id == s.chat.id).unwrap();
        assert_eq!(c.transcript, s.chat.transcript);
        assert!(assistant::markdown(c).contains(&format!("_{}_", metas[0].line())));
        lines.push(metas.iter().map(|m| m.line()).collect::<Vec<_>>());
    }
    assert_eq!(lines[0], lines[1], "the same lines with a backup open");
    // ai.usage: the day's spending and the last limits.
    let mut settings = openstation_app::settings::Settings::in_memory();
    settings.ai = ai.clone();
    let mut app = AppAutomation::new(AppState::demo());
    let mut run = |line: &str| {
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
    };
    let u = run("ai.usage").unwrap();
    assert!(u.message.starts_with("today 4160 tokens"), "{}", u.message);
    assert!(
        u.rows.iter().any(|r| r.starts_with(
            "anthropic: requests 3980 of 4000, input tokens 1989000 of 2000000, resets \
             2026-12-23T10:03:10Z (reported "
        )),
        "{:?}",
        u.rows
    );
    let day_row = format!(": 4160 tokens, ${:.4}", 4.0 * per_turn);
    assert!(u.rows.iter().any(|r| r.ends_with(&day_row)), "{:?}", u.rows);
    let only = run("ai.usage provider=anthropic days=1").unwrap();
    assert!(only.message.starts_with("anthropic: today 4160 tokens"));
    assert!(run("ai.usage provider=nobody").is_err());
    let e = run("ai.usage days=401").unwrap_err();
    assert!(e.message.contains("at most 400"), "{}", e.message);
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------
// SC-M8-03: fallback models.

/// SC-M8-03's two providers, both at local addresses never reached with
/// keys in memory: Anthropic (the default), whose fallback is OpenAI's
/// `gpt-6.2-sol`, and OpenAI (Responses).
fn with_fallback() -> (AiSettings, ai_core::Provider, ai_core::Provider) {
    let (mut ai, mut anthropic) = setup();
    let (_, openai) = setup_kind(Kind::OpenAiResponses);
    anthropic.fallbacks = vec![ai_core::providers::FallbackTarget {
        provider: Some(openai.id.clone()),
        model: "gpt-6.2-sol".into(),
    }];
    ai.providers = vec![anthropic.clone(), openai.clone()];
    keep_key(&ai, &openai);
    (ai, anthropic, openai)
}

/// Where each request went, in order.
fn urls(t: &Scripted) -> Vec<String> {
    t.urls.lock().unwrap().clone()
}

/// The transcript's notices.
fn notices(s: &Session) -> Vec<String> {
    s.chat
        .transcript
        .iter()
        .filter_map(|x| match x {
            assistant::Shown::Notice(n) => Some(n.clone()),
            _ => None,
        })
        .collect()
}

/// The meta lines of the transcript's answers, in order.
fn metas(s: &Session) -> Vec<assistant::TurnMeta> {
    s.chat
        .transcript
        .iter()
        .filter_map(|x| match x {
            assistant::Shown::Assistant { meta, .. } => meta.clone(),
            _ => None,
        })
        .collect()
}

#[test]
fn overload_falls_back_for_the_request() {
    // GIVEN Anthropic with the fallback openai:gpt-6.2-sol, Anthropic
    // overloaded for its first try and every retry (529, `retry-after-ms:
    // 0`), then OpenAI calling a tool and answering, then Anthropic again.
    let (ai, anthropic, openai) = with_fallback();
    let mut answers = vec![busy(); 5];
    answers.push(answer(turn_responses(
        "",
        &[("call_a", "find", json!({"text": "the table"}))],
    )));
    answers.push(answer(turn_responses("The table is a fixture.", &[])));
    answers.push(answer(turn("Claude again: the plate is on it.", None)));
    let t = Scripted::new(answers);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &anthropic, &t);
    // WHEN the user asks.
    s.send(&mut app, "Where is the table?").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    // THEN Anthropic was asked five times (the first try and four retries),
    // then OpenAI for the first round and, without asking Anthropic again,
    // for the round after the tool.
    let u = urls(&t);
    assert_eq!(u.len(), 7, "{u:?}");
    assert!(u[..5].iter().all(|x| x.ends_with("/v1/messages")), "{u:?}");
    assert!(u[5..].iter().all(|x| x.ends_with("/responses")), "{u:?}");
    // A notice names both models and why.
    let n = notices(&s);
    assert!(
        n.iter().any(|x| x.contains("claude-opus-5-5 (anthropic)")
            && x.contains("overloaded (HTTP 529)")
            && x.contains("gpt-6.2-sol (openai)")
            && x.contains("cache starts cold")),
        "{n:?}"
    );
    // The tool ran and its result went to OpenAI.
    assert!(s.chat.transcript.iter().any(
        |x| matches!(x, assistant::Shown::Tool { name, result, .. } if name == "find" && !result.is_empty())
    ));
    let seen = t.seen.lock().unwrap().clone();
    assert!(seen[6]["input"].to_string().contains("call_a"));
    assert!(matches!(s.chat.transcript.last(),
        Some(assistant::Shown::Assistant { text, .. }) if text == "The table is a fixture."));
    // The answers name OpenAI and the model that could not answer; the
    // ledger has OpenAI's attempts.
    let m = metas(&s);
    assert_eq!(m.len(), 2, "{m:?}");
    assert_eq!(
        (m[0].provider.as_str(), m[0].model.as_str()),
        ("openai", "gpt-6.2-sol")
    );
    assert_eq!(m[0].fallback_from.as_deref(), Some("claude-opus-5-5"));
    assert!(m[0].fallback_failed);
    assert!(
        m[0].line()
            .ends_with("gpt-6.2-sol (fallback from claude-opus-5-5: could not answer)"),
        "{}",
        m[0].line()
    );
    assert_eq!(
        m[1].fallback_from, None,
        "the second round asked OpenAI first"
    );
    let openai_entries = s
        .ledger()
        .entries()
        .iter()
        .filter(|e| e.provider == openai.id && e.model == "gpt-6.2-sol")
        .count();
    assert_eq!(openai_entries, 2);
    // The request stayed on OpenAI; the chat itself did not move.
    assert_eq!(s.serving(), (openai.id.clone(), "gpt-6.2-sol".to_owned()));
    assert_eq!(s.chat.sticky, None);
    // WHEN the user writes again, THEN Anthropic is asked first.
    s.send(&mut app, "And the plate?").unwrap();
    assert_eq!(s.serving().0, anthropic.id);
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    let u = urls(&t);
    assert_eq!(u.len(), 8);
    assert!(u[7].ends_with("/v1/messages"), "{u:?}");
    assert!(matches!(s.chat.transcript.last(),
        Some(assistant::Shown::Assistant { text, .. }) if text.starts_with("Claude again")));
}

#[test]
fn sticky_for_the_request_then_primary_again() {
    // GIVEN Anthropic answering the first round with a tool call, then
    // overloaded: OpenAI takes the second round (another tool call) and,
    // without Anthropic being asked again, the third.
    let (ai, anthropic, _) = with_fallback();
    let mut answers = vec![answer(turn(
        "Let me look.",
        Some(("toolu_1", "find", json!({"text": "the table"}))),
    ))];
    answers.extend(vec![busy(); 5]);
    answers.push(answer(turn_responses(
        "",
        &[("call_b", "describe", json!({"name": "Table"}))],
    )));
    answers.push(answer(turn_responses("Done.", &[])));
    answers.push(answer(turn("Hello again.", None)));
    let t = Scripted::new(answers);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &anthropic, &t);
    s.send(&mut app, "Look at the table, then describe it.")
        .unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    let u = urls(&t);
    let kinds: Vec<&str> = u
        .iter()
        .map(|x| {
            if x.ends_with("/responses") {
                "openai"
            } else {
                "anthropic"
            }
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "anthropic",
            "anthropic",
            "anthropic",
            "anthropic",
            "anthropic",
            "anthropic",
            "openai",
            "openai"
        ]
    );
    // The fallback got the whole history so far: the request, Anthropic's
    // tool call and its result.
    let seen = t.seen.lock().unwrap().clone();
    let input = seen[6]["input"].to_string();
    assert!(
        input.contains("toolu_1") && input.contains("Look at the table"),
        "{input}"
    );
    // THEN the next message goes to Anthropic again.
    s.send(&mut app, "Thanks.").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    assert!(urls(&t)[8].ends_with("/v1/messages"));
    assert_eq!(s.chat.sticky, None);
}

#[test]
fn a_decline_moves_the_chat_to_the_fallback() {
    // GIVEN the same chain and an Anthropic decline (category `cyber`; no
    // server-side fallbacks: the address is local, not the Claude API).
    let (ai, anthropic, openai) = with_fallback();
    let t = Scripted::new(vec![
        answer(turn_refused("I will look", None, Some("cyber"))),
        answer(turn_responses("The table is a fixture.", &[])),
        answer(turn_responses("The plate is on it.", &[])),
        answer(turn("Claude here again.", None)),
    ]);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &anthropic, &t);
    // WHEN the user asks.
    s.send(&mut app, "Where is the table?").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    // THEN OpenAI got the request without the declined turn.
    let u = urls(&t);
    assert!(
        u[0].ends_with("/v1/messages") && u[1].ends_with("/responses"),
        "{u:?}"
    );
    let seen = t.seen.lock().unwrap().clone();
    let input = seen[1]["input"].to_string();
    assert!(input.contains("Where is the table?"), "{input}");
    assert!(
        !input.contains("I will look"),
        "the declined turn was sent: {input}"
    );
    // The answer is in the history, the user's words stay (nothing to give
    // back), and the transcript says what happened, with the start of the
    // declined answer, which is not kept.
    assert_eq!(s.chat.history.len(), 2);
    assert_eq!(s.chat.history[1].text(), "The table is a fixture.");
    assert_eq!(s.declined, None);
    let n = notices(&s);
    assert!(
        n.iter().any(|x| x.contains("declined (cyber)")
            && x.contains("gpt-6.2-sol (openai)")
            && x.contains("not kept from the first answer: I will look")),
        "{n:?}"
    );
    let m = metas(&s);
    assert_eq!(m[0].fallback_from.as_deref(), Some("claude-opus-5-5"));
    assert!(!m[0].fallback_failed, "it declined");
    // The declined attempt is paid for: one ledger entry per provider.
    // (The ledger is shared with the process's other sessions: held while
    // read.)
    let ledger = s.ledger();
    let providers: Vec<&str> = ledger
        .entries()
        .iter()
        .map(|e| e.provider.as_str())
        .collect();
    assert_eq!(providers, [anthropic.id.as_str(), openai.id.as_str()]);
    drop(providers);
    drop(ledger);
    // The chat stays on the model that answered.
    assert_eq!(
        s.chat.sticky,
        Some(assistant::Sticky {
            provider: openai.id.clone(),
            model: "gpt-6.2-sol".into()
        })
    );
    // WHEN the user writes again, THEN OpenAI is asked first.
    s.send(&mut app, "And the plate?").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    assert!(urls(&t)[2].ends_with("/responses"));
    assert_eq!(
        s.chat.sticky.as_ref().map(|x| x.provider.as_str()),
        Some("openai")
    );
    // UNTIL the user goes back (ai.fallback reset=true in the window).
    assert!(s.reset_fallback());
    assert!(!s.reset_fallback(), "nothing left to reset");
    assert!(
        notices(&s)
            .iter()
            .any(|x| x == "back to claude-opus-5-5 (anthropic)")
    );
    s.send(&mut app, "Who is this?").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    assert!(urls(&t)[3].ends_with("/v1/messages"));
}

#[test]
fn refusal_switch_sticks_for_the_chat_until_reset() {
    // Settings in a folder of their own (the chats are saved there) with a
    // key store of their own; both providers sign in with nothing.
    let dir = std::env::temp_dir().join(format!(
        "openstation-fallback-{}-{}",
        std::process::id(),
        mcp::random_hex()
    ));
    let mut ai = own_store(Some(dir.clone()));
    let (_, mut anthropic, openai) = with_fallback();
    anthropic.auth = ai_core::Auth::None;
    let mut openai = openai;
    openai.auth = ai_core::Auth::None;
    ai.providers = vec![anthropic.clone(), openai.clone()];
    let t = Scripted::new(vec![
        answer(turn_refused("", None, Some("cyber"))),
        answer(turn_responses("The table is a fixture.", &[])),
    ]);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &anthropic, &t);
    s.send(&mut app, "Where is the table?").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    let id = s.chat.id.clone();
    drop(s);
    // The kept chat holds where it stays, and opened again it goes on
    // there.
    let load = || {
        assistant::load_chats(&ai.chats_dir().unwrap())
            .into_iter()
            .find(|c| c.id == id)
            .unwrap()
    };
    let kept = load();
    assert_eq!(
        kept.sticky,
        Some(assistant::Sticky {
            provider: openai.id.clone(),
            model: "gpt-6.2-sol".into()
        })
    );
    let t2 = Scripted::new(vec![
        answer(turn_responses("Still OpenAI.", &[])),
        answer(turn("Claude again.", None)),
    ]);
    let mut again = Session::resume(&ai, kept, anthropic.clone(), t2.clone(), Arc::new(|| {}));
    assert_eq!(again.serving().0, openai.id);
    again.send(&mut app, "And the plate?").unwrap();
    assert!(matches!(drive(&mut again, &mut app), Step::Finished));
    assert!(urls(&t2)[0].ends_with("/responses"));
    // Going back is saved too.
    assert!(again.reset_fallback());
    assert_eq!(load().sticky, None);
    again.send(&mut app, "Who is this?").unwrap();
    assert!(matches!(drive(&mut again, &mut app), Step::Finished));
    assert!(urls(&t2)[1].ends_with("/v1/messages"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn over_budget_provider_is_left_out_of_the_chain() {
    use openstation_app::api::{self, Call, Ctx};
    // GIVEN the chain, an OpenAI day limit of $0.01 set through the engine
    // and $0.02 of OpenAI spending today, and Anthropic overloaded.
    let (ai, anthropic, openai) = with_fallback();
    let mut settings = openstation_app::settings::Settings::in_memory();
    settings.ai = ai;
    let mut app = AppAutomation::new(AppState::demo());
    {
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        api::run(
            &mut ctx,
            &Call::parse(&format!("ai.budget provider={} day_usd=0.01", openai.id)).unwrap(),
        )
        .unwrap();
    }
    let t = Scripted::new(vec![busy(); 5]);
    let mut s = session(&settings.ai, &anthropic, &t).with_ledger(spent_today(&openai.id, 0.02));
    // WHEN the user asks.
    s.send(&mut app, "Where is the table?").unwrap();
    // THEN OpenAI is never asked: the request fails on Anthropic's error,
    // and the transcript names the fallback that was left out, and why.
    let step = drive(&mut s, &mut app);
    assert!(
        matches!(&step, Step::Failed(e) if e.starts_with("anthropic: ")),
        "{step:?}"
    );
    let u = urls(&t);
    assert_eq!(u.len(), 5);
    assert!(u.iter().all(|x| x.ends_with("/v1/messages")), "{u:?}");
    let n = notices(&s);
    assert!(
        n.iter()
            .any(|x| x
                == "left out of the fallback models: gpt-6.2-sol (openai): its budget is reached"),
        "{n:?}"
    );
    // AND with OpenAI's limit lifted, the same failure hands over to it.
    {
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        api::run(
            &mut ctx,
            &Call::parse(&format!("ai.budget provider={} clear=true", openai.id)).unwrap(),
        )
        .unwrap();
    }
    let t2 = {
        let mut a = vec![busy(); 5];
        a.push(answer(turn_responses("Here.", &[])));
        Scripted::new(a)
    };
    let mut s = session(&settings.ai, &anthropic, &t2).with_ledger(spent_today(&openai.id, 0.02));
    s.send(&mut app, "Where is the table?").unwrap();
    assert!(matches!(drive(&mut s, &mut app), Step::Finished));
    assert!(urls(&t2)[5].ends_with("/responses"));
}

#[test]
fn the_fallback_command_sets_lists_and_clears() {
    use openstation_app::api::{self, Call, Ctx};
    let mut settings = openstation_app::settings::Settings::in_memory();
    settings.ai = own_store(None);
    let mut app = AppAutomation::new(AppState::demo());
    let mut run = |line: &str| {
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
    };
    run("ai.provider.add preset=anthropic id=claude-fb").unwrap();
    run("ai.provider.add preset=openai id=gpt-fb").unwrap();
    // Set: another model of the same provider, then another provider.
    let set =
        run("ai.fallback provider=claude-fb models=claude-sonnet-5-6,gpt-fb:gpt-6.2-sol").unwrap();
    assert!(set.message.contains("2 model(s)"), "{}", set.message);
    assert_eq!(
        set.rows,
        [
            "1. claude-sonnet-5-6 (claude-fb)",
            "2. gpt-6.2-sol (gpt-fb)"
        ]
    );
    // Listed without models=; the default provider is the first added.
    let list = run("ai.fallback").unwrap();
    assert_eq!(list.rows, set.rows);
    // Refused: too many, the provider's own model, an unknown provider.
    let e = run("ai.fallback provider=claude-fb models=a,b,c,d").unwrap_err();
    assert!(e.message.contains("at most 3"), "{}", e.message);
    let e = run("ai.fallback provider=claude-fb models=claude-opus-5-5").unwrap_err();
    assert!(e.message.contains("own model"), "{}", e.message);
    let e = run("ai.fallback provider=nobody models=x").unwrap_err();
    assert!(
        e.message.contains("there is no provider nobody"),
        "{}",
        e.message
    );
    // Going back needs the open chat in the window.
    let e = run("ai.fallback reset=true").unwrap_err();
    assert!(e.message.contains("Assistant panel"), "{}", e.message);
    // A refused change left the list as it was.
    assert_eq!(run("ai.fallback provider=claude-fb").unwrap().rows.len(), 2);
    // ai.provider.add takes the same list.
    run("ai.provider.add preset=ollama id=local-fb fallbacks=claude-fb:claude-haiku-5-5,qwen3:8b")
        .unwrap();
    let local = settings_provider(&mut run, "local-fb");
    assert_eq!(
        local,
        ["1. claude-haiku-5-5 (claude-fb)", "2. qwen3:8b (local-fb)"]
    );
    // A provider added with its own id before a model (the form
    // `ai.fallback` lists): the id names it, and its own model is refused.
    run("ai.provider.add preset=ollama id=local-fb2 fallbacks=local-fb2:qwen3:8b").unwrap();
    assert_eq!(
        settings_provider(&mut run, "local-fb2"),
        ["1. qwen3:8b (local-fb2)"]
    );
    let e = run("ai.provider.add preset=ollama id=local-fb3 model=m1 fallbacks=local-fb3:m1")
        .unwrap_err();
    assert!(e.message.contains("own model"), "{}", e.message);
    // Removing a provider takes it out of the others' fallbacks.
    run("ai.provider.remove id=gpt-fb").unwrap();
    assert_eq!(
        run("ai.fallback provider=claude-fb").unwrap().rows,
        ["1. claude-sonnet-5-6 (claude-fb)"]
    );
    // Empty clears.
    let cleared = run("ai.fallback provider=claude-fb models=").unwrap();
    assert!(
        cleared.message.contains("no fallback models now"),
        "{}",
        cleared.message
    );
    assert!(cleared.rows.is_empty());
    drop(run);
    let p = settings.ai.provider(Some("claude-fb")).unwrap();
    assert!(p.fallbacks.is_empty());
    let local = settings.ai.provider(Some("local-fb")).unwrap();
    assert_eq!(local.fallbacks.len(), 2);
    // What ai.json keeps.
    let v = settings.ai.to_json();
    let kept = v["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "local-fb")
        .unwrap()["fallbacks"]
        .clone();
    assert_eq!(
        kept,
        json!([{"provider": "claude-fb", "model": "claude-haiku-5-5"}, {"model": "qwen3:8b"}])
    );
}

// Tool search (SC-M8-02, the deferred tool mode): a chat whose provider has
// `ai.model tools=deferred` sends a few station tools with `tool_search`
// and `call_tool`; every other command is found by words and run by name
// (Anthropic's own API, as `tool_reference` blocks) or through `call_tool`
// (every other provider), on the same permission path as a direct call.

/// The preset provider `preset` (at its own address: the scripted
/// transport never reaches it) with a key and its new chats' tools found
/// on demand, set up through the engine as a user would.
fn deferred_provider(preset: &str) -> (AiSettings, ai_core::Provider) {
    use openstation_app::api::{self, Call, Ctx};
    let mut settings = openstation_app::settings::Settings::in_memory();
    settings.ai = own_store(None);
    let mut app = AppAutomation::new(AppState::demo());
    let mut run = |line: &str| {
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        api::run(&mut ctx, &Call::parse(line).unwrap()).unwrap()
    };
    run(&format!("ai.provider.add preset={preset}"));
    run(&format!("ai.key provider={preset} key=sk-test"));
    let said = run(&format!("ai.model provider={preset} tools=deferred"));
    assert!(
        said.message
            .contains("tools deferred (from the next new chat on)"),
        "{}",
        said.message
    );
    drop(run);
    let p = settings.ai.provider(Some(preset)).unwrap().clone();
    (settings.ai, p)
}

/// The tools a request declared, by name, in their order.
fn tool_names(body: &Value) -> Vec<String> {
    body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

/// The always-loaded tools of the deferred mode (`read_more`, the
/// assistant's tool for long results, in every mode; `skill`, its tool that
/// loads a skill, in every mode while a skill can be loaded, M8-5a1;
/// `agent`, its tool that asks a subagent, in every mode, M8-5b1;
/// `memory_read` and `memory_write`, its memory tools, in every mode,
/// M8-5a2).
const LOADED: [&str; 13] = [
    "tool_search",
    "call_tool",
    "overview",
    "find",
    "describe",
    "view",
    "apply",
    "preview",
    "read_more",
    "skill",
    "agent",
    "memory_read",
    "memory_write",
];

#[test]
fn deferred_request_marks_every_engine_tool_but_the_core() {
    // GIVEN Anthropic's own API with claude-opus-5-5, tools found on demand.
    let (ai, p) = deferred_provider("anthropic");
    assert!(p.base_url.contains("api.anthropic.com"), "{}", p.base_url);
    assert_eq!(p.model, "claude-opus-5-5");
    let t = Scripted::ok(vec![turn("Hello.", None)]);
    let mut app = AppAutomation::new(AppState::demo());
    // WHEN the user asks.
    let chat = assistant::ask_headless(
        &mut app,
        &ai,
        t.clone(),
        &p,
        "Hello",
        PermissionMode::Plan,
        2,
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(chat.tool_mode, assistant::ToolMode::Deferred);
    // THEN every tool goes in full, every engine tool but the six loaded
    // ones with `defer_loading: true`; those and the assistant's three
    // without it.
    let seen = t.seen.lock().unwrap();
    let tools = seen[0]["tools"].as_array().unwrap();
    assert_eq!(
        tools.len(),
        openstation_app::agent::tools().len() + 7,
        "every engine tool, the three of the assistant, its skill and agent tools, its two memory tools"
    );
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        if LOADED.contains(&name) {
            assert!(tool.get("defer_loading").is_none(), "{name} is loaded");
        } else {
            assert_eq!(tool["defer_loading"], true, "{name} is deferred");
        }
        assert!(tool.get("cache_control").is_none(), "{name}");
    }
    let names = tool_names(&seen[0]);
    for core in LOADED {
        assert!(names.iter().any(|n| n == core), "{core}");
    }
}

#[test]
fn deferred_tools_are_found_then_called() {
    // GIVEN tools found on demand on Anthropic's own API, a scripted model
    // that searches, then calls the tool it found by its own name.
    let (ai, p) = deferred_provider("anthropic");
    let t = Scripted::ok(vec![
        turn(
            "",
            Some((
                "toolu_1",
                "tool_search",
                json!({"query": "put paths onto a frame"}),
            )),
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
    ]);
    let mut app = AppAutomation::new(AppState::demo());
    let before = target(&app, "Target_10");
    // WHEN the user asks, in Auto.
    let chat = assistant::ask_headless(
        &mut app,
        &ai,
        t.clone(),
        &p,
        "Put Path_10 on the table, 50 mm above it.",
        PermissionMode::Auto,
        6,
        &mut |_| {},
    )
    .unwrap();
    // THEN the align call ran and the station changed.
    let after = target(&app, "Target_10");
    assert!(
        (after - before - glam::DVec3::new(150.0, 100.0, 40.0)).length() < 1e-6,
        "{before} -> {after}"
    );
    let shown: Vec<(&str, bool)> = chat
        .transcript
        .iter()
        .filter_map(|s| match s {
            assistant::Shown::Tool { name, failed, .. } => Some((name.as_str(), *failed)),
            _ => None,
        })
        .collect();
    assert_eq!(shown, [("tool_search", false), ("align", false)]);
    let seen = t.seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    // The first tool result sent back holds the found tools as
    // `tool_reference` blocks only, `align` among them.
    let result = &seen[1]["messages"][2]["content"][0];
    assert_eq!(result["type"], "tool_result");
    assert_eq!(result["tool_use_id"], "toolu_1");
    let blocks = result["content"].as_array().unwrap();
    assert!(!blocks.is_empty());
    assert!(
        blocks.iter().all(|b| b["type"] == "tool_reference"),
        "{blocks:?}"
    );
    assert!(
        blocks
            .iter()
            .any(|b| b == &json!({"type": "tool_reference", "tool_name": "align"})),
        "{blocks:?}"
    );
    // The tools are the same, byte for byte, in every request: the prefix
    // never changes.
    let bytes = |i: usize| serde_json::to_string(&seen[i]["tools"]).unwrap();
    assert_eq!(bytes(0), bytes(1));
    assert_eq!(bytes(1), bytes(2));
    assert_eq!(seen[0]["system"], seen[2]["system"]);
}

#[test]
fn tools_array_bytes_identical_across_rounds() {
    // GIVEN tools found on demand on OpenAI Responses (no deferred loading
    // there: deferred tools are not sent), a model that searches, then runs
    // the tool through call_tool.
    let (ai, p) = deferred_provider("openai");
    assert_eq!(p.kind, Kind::OpenAiResponses);
    let align = json!({"paths": "Path_10", "to": "Table.top", "from": "wobj_plate", "offset": 50});
    let t = Scripted::ok(vec![
        turn_responses(
            "",
            &[(
                "call_1",
                "tool_search",
                json!({"query": "put paths onto a frame"}),
            )],
        ),
        turn_responses(
            "",
            &[(
                "call_2",
                "call_tool",
                json!({"name": "align", "arguments": align}),
            )],
        ),
        turn_responses("Done: 50 mm above the table.", &[]),
    ]);
    let mut app = AppAutomation::new(AppState::demo());
    let before = target(&app, "Target_10");
    // WHEN the user asks, in Auto.
    assistant::ask_headless(
        &mut app,
        &ai,
        t.clone(),
        &p,
        "Put Path_10 on the table, 50 mm above it.",
        PermissionMode::Auto,
        6,
        &mut |_| {},
    )
    .unwrap();
    // THEN the tool ran through call_tool and the station changed.
    let after = target(&app, "Target_10");
    assert!(
        (after - before - glam::DVec3::new(150.0, 100.0, 40.0)).length() < 1e-6,
        "{before} -> {after}"
    );
    let seen = t.seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    // Only the loaded tools are sent, the same bytes every round.
    let mut names = tool_names(&seen[0]);
    names.sort();
    let mut want: Vec<String> = LOADED.iter().map(|s| (*s).to_owned()).collect();
    want.sort();
    assert_eq!(names, want);
    let bytes = |i: usize| serde_json::to_string(&seen[i]["tools"]).unwrap();
    assert_eq!(bytes(0), bytes(1));
    assert_eq!(bytes(1), bytes(2));
    assert!(
        seen.iter()
            .all(|b| !b.to_string().contains("defer_loading"))
    );
    // The search's answer names the tools in words, each with its
    // arguments, to be called through call_tool.
    let results = results_sent(Kind::OpenAiResponses, &seen[1]);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].0, "call_1");
    let all_text: String = seen[1]["input"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["type"] == "function_call_output")
        .map(|i| i["output"].to_string())
        .collect();
    assert!(
        all_text.contains("Tools found: ") && all_text.contains("align"),
        "{all_text}"
    );
    assert!(all_text.contains("call_tool"), "{all_text}");
    assert!(
        all_text.contains("Carry targets, parts or paths"),
        "{all_text}"
    );
    // The call_tool result is the align's own.
    let ran = results_sent(Kind::OpenAiResponses, &seen[2]);
    assert!(
        ran.iter()
            .any(|(id, text)| id == "call_2" && text.contains("move by")),
        "{ran:?}"
    );
}

#[test]
fn call_tool_keeps_hidden_commands_hidden_and_files_asking() {
    // GIVEN tools found on demand on OpenAI Responses and a model that
    // tries, through call_tool, a command hidden from AI clients (the
    // Developer switch) and a file command (a station backup) in Auto.
    let (ai, p) = deferred_provider("openai");
    let file = std::env::temp_dir().join(format!(
        "openstation-calltool-{}-{}.osbackup",
        std::process::id(),
        mcp::random_hex()
    ));
    let path = file.to_string_lossy().into_owned();
    let t = Scripted::ok(vec![
        turn_responses(
            "",
            &[
                (
                    "call_1",
                    "call_tool",
                    json!({"name": "dev_enable", "arguments": {"on": true}}),
                ),
                (
                    "call_2",
                    "call_tool",
                    json!({"name": "backup.create", "arguments": {"path": path}}),
                ),
            ],
        ),
        turn_responses("Nothing more to do.", &[]),
    ]);
    let mut app = AppAutomation::new(AppState::demo());
    // WHEN the user asks, in Auto, with nobody to approve.
    assistant::ask_headless(
        &mut app,
        &ai,
        t.clone(),
        &p,
        "Turn on extensions and back the station up.",
        PermissionMode::Auto,
        4,
        &mut |_| {},
    )
    .unwrap();
    // THEN the hidden command is no tool at all, and the file command
    // waits for the user exactly as a direct call does: nothing written.
    let seen = t.seen.lock().unwrap();
    // Each result's whole text (a failed one starts with a line of its own).
    let results: Vec<(String, String)> = seen[1]["input"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["type"] == "function_call_output")
        .map(|i| {
            let text: Vec<&str> = i["output"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|x| x["text"].as_str())
                .collect();
            (i["call_id"].as_str().unwrap().to_owned(), text.join("\n"))
        })
        .collect();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].0, "call_1");
    assert!(
        results[0].1.contains("there is no tool dev_enable"),
        "{:?}",
        results[0]
    );
    assert_eq!(results[1].0, "call_2");
    let direct = assistant::run_tool_headless(
        &mut app,
        PermissionMode::Auto,
        &assistant::tool_call("backup_create", &json!({"path": path})).unwrap(),
    );
    let direct_text = direct.content[0]["text"].as_str().unwrap().to_owned();
    assert!(direct_text.contains("Not applied yet"), "{direct_text}");
    // The two differ only in the preview's id (p1, p2).
    assert_eq!(
        results[1].1.replace("id=p1", "id=p?"),
        direct_text.replace("id=p2", "id=p?"),
    );
    assert!(!file.exists(), "nothing was written");
}

#[test]
fn a_fallback_without_deferred_loading_gets_every_tool_the_chat_called() {
    // GIVEN tools found on demand on Anthropic's own API with the fallback
    // openai:gpt-6.2-sol (set up through the engine), a model that
    // searches, then calls `align` by its own name, then Anthropic
    // overloaded for its first try and every retry, then OpenAI answering.
    use openstation_app::api::{self, Call, Ctx};
    let mut settings = openstation_app::settings::Settings::in_memory();
    settings.ai = own_store(None);
    {
        let mut app = AppAutomation::new(AppState::demo());
        let mut run = |line: &str| {
            let mut ctx = Ctx {
                app: &mut app,
                settings: Some(&mut settings),
            };
            api::run(&mut ctx, &Call::parse(line).unwrap()).unwrap()
        };
        for line in [
            "ai.provider.add preset=anthropic",
            "ai.key provider=anthropic key=sk-test",
            "ai.model provider=anthropic tools=deferred",
            "ai.provider.add preset=openai",
            "ai.key provider=openai key=sk-test",
            "ai.fallback provider=anthropic models=openai:gpt-6.2-sol",
        ] {
            run(line);
        }
    }
    let ai = settings.ai;
    let p = ai.provider(Some("anthropic")).unwrap().clone();
    assert!(p.base_url.contains("api.anthropic.com"), "{}", p.base_url);
    assert_eq!(p.fallbacks.len(), 1);
    let align = json!({"paths": "Path_10", "to": "Table.top", "from": "wobj_plate", "offset": 50});
    let mut answers = vec![
        answer(turn(
            "",
            Some((
                "toolu_1",
                "tool_search",
                json!({"query": "put paths onto a frame"}),
            )),
        )),
        answer(turn("", Some(("toolu_2", "align", align)))),
    ];
    answers.extend(vec![busy(); 5]);
    answers.push(answer(turn_responses("Path_10 is on the table.", &[])));
    let t = Scripted::new(answers);
    let mut app = AppAutomation::new(AppState::demo());
    let before = target(&app, "Target_10");
    // WHEN the user asks, in Auto.
    assistant::ask_headless(
        &mut app,
        &ai,
        t.clone(),
        &p,
        "Put Path_10 on the table, 50 mm above it.",
        PermissionMode::Auto,
        6,
        &mut |_| {},
    )
    .unwrap();
    let after = target(&app, "Target_10");
    assert!(
        (after - before - glam::DVec3::new(150.0, 100.0, 40.0)).length() < 1e-6,
        "{before} -> {after}"
    );
    let u = urls(&t);
    assert_eq!(u.len(), 8, "{u:?}");
    assert!(u[..7].iter().all(|x| x.ends_with("/v1/messages")), "{u:?}");
    assert!(u[7].ends_with("/responses"), "{u:?}");
    let seen = t.seen.lock().unwrap();
    // THEN the chain mixes providers: the search's answer goes to Anthropic
    // as text (no tool_reference blocks, which a fallback could not
    // follow), and the tools stay the same while nothing was called by
    // name.
    assert!(
        !seen[1].to_string().contains("tool_reference"),
        "{}",
        seen[1]["messages"][2]
    );
    let result = &seen[1]["messages"][2]["content"][0];
    assert_eq!(result["tool_use_id"], "toolu_1");
    assert!(
        result.to_string().contains("call_tool") && result.to_string().contains("align"),
        "{result}"
    );
    let bytes = |i: usize| serde_json::to_string(&seen[i]["tools"]).unwrap();
    assert_eq!(bytes(0), bytes(1));
    // Once `align` was called by its own name, every request of the chain
    // declares it in full: Anthropic's (without `defer_loading`, the other
    // deferred tools still with it) and OpenAI's, whose input holds the
    // call.
    let declared = |body: &Value, name: &str| {
        body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .cloned()
    };
    for i in 2..7 {
        let a = declared(&seen[i], "align").unwrap();
        assert!(a.get("defer_loading").is_none(), "{a}");
        assert_eq!(
            declared(&seen[i], "target_spin").unwrap()["defer_loading"],
            true
        );
    }
    assert!(
        declared(&seen[7], "align").is_some(),
        "{:?}",
        tool_names(&seen[7])
    );
    assert!(declared(&seen[7], "target_spin").is_none());
    assert!(
        seen[7]["input"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["type"] == "function_call" && i["name"] == "align"),
        "{}",
        seen[7]["input"]
    );
}

#[test]
fn the_meter_counts_a_deferred_tool_once_it_goes_in_full() {
    // GIVEN a chat with tools found on demand on OpenAI (no deferred
    // loading there).
    let (ai, p) = deferred_provider("openai");
    let t = Scripted::ok(Vec::new());
    let mut s = session(&ai, &p, &t);
    let deferred = |s: &Session| s.request_tools().iter().filter(|t| t.deferred).count();
    let n = deferred(&s);
    assert!(n > 0);
    let (_, _, before) = s.context();
    // WHEN the history holds a call of `align` by its own name (made on
    // Anthropic's own API before the chat moved).
    s.chat.history.push(ai_core::chat::Message {
        role: ai_core::chat::Role::Assistant,
        parts: vec![ai_core::chat::Part::ToolCall {
            id: "toolu_1".into(),
            name: "align".into(),
            input: json!({}),
        }],
        native: None,
    });
    // THEN the meter counts align's definition, which the requests now
    // send in full, and it is no longer among the tools found on demand.
    let (_, _, after) = s.context();
    assert!(after.tools > before.tools, "{before:?} -> {after:?}");
    assert_eq!(deferred(&s), n - 1);
    assert!(
        s.request_tools()
            .iter()
            .any(|t| t.name == "align" && !t.deferred)
    );
}

/// A fresh, empty scratch folder unique to this test.
fn scratch(test: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openstation-assistant-{test}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The window (settings in memory, the assistant off) with the scripted
/// provider, the demo station or the synthetic backup at `backup` open, and
/// Anthropic set up at a local address that signs in with nothing.
fn window_with(
    t: &Arc<Scripted>,
    backup: Option<&std::path::Path>,
) -> openstation_app::ui::testkit::Headless {
    let mut h =
        openstation_app::ui::testkit::Headless::new(openstation_app::ui::Startup::default());
    h.use_assistant_transport(t.clone());
    h.frames(2);
    if let Some(b) = backup {
        h.run(&format!("open path=\"{}\"", b.display())).unwrap();
        assert!(h.app.automation.state.cell.is_some());
    }
    h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9 auth=none")
        .unwrap();
    h
}

/// Frames until the assistant waits for the user again.
fn settle(h: &mut openstation_app::ui::testkit::Headless) {
    h.frames(2);
    let mut frames = 0;
    while h.assistant_settling() && frames < 2000 {
        h.frames(1);
        frames += 1;
    }
    h.frames(2);
}

/// Every text of a request's message, joined.
fn message_text(m: &Value) -> String {
    m["content"]
        .as_array()
        .map(|c| {
            c.iter()
                .filter_map(|b| b["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// SC-M8-02, per-chat instructions, in the window with the demo station and
/// with an opened backup: `ai.instructions` on a new chat (`ai.chat.new`)
/// goes into the chat's first message, the system prompt never changes,
/// and a change goes with the next message as a note.
#[test]
fn per_chat_instructions_reach_the_model() {
    use openstation_app::i18n::{WorkText as W, fill, tw};
    let dir = scratch("instructions");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        // GIVEN the window with a scripted provider, the assistant on, and
        // a new chat whose instructions are "answer in millimetres".
        let t = Scripted::ok(vec![
            turn("The table is 600 mm from the robot.", None),
            turn("Its top is at 750 mm.", None),
            turn("About 47 inches wide.", None),
        ]);
        let mut h = window_with(&t, with_backup.then_some(backup.as_path()));
        h.run("ai.enable").unwrap();
        assert_eq!(
            h.run("ai.chat.new").unwrap().message,
            fill(tw(W::AssistNewChat), &["anthropic"])
        );
        assert_eq!(
            h.run("ai.instructions").unwrap().message,
            tw(W::AssistInstrNone)
        );
        let set = h
            .run("ai.instructions text=\"answer in millimetres\"")
            .unwrap();
        assert_eq!(
            set.message,
            fill(tw(W::AssistInstrSet), &["answer in millimetres"])
        );
        assert_eq!(
            h.run("ai.instructions").unwrap().message,
            fill(tw(W::AssistInstrAre), &["answer in millimetres"])
        );
        // The panel's header shows them.
        h.frames(3);
        let line = fill(tw(W::AssistInstrLine), &["answer in millimetres"]);
        assert!(
            h.texts().contains(&line),
            "backup open: {with_backup}; {line:?} not in {:#?}",
            h.texts()
        );
        // The header's Instructions button opens the editor with them;
        // Keep runs `ai.instructions` (shown in the Command line) and
        // closes it.
        assert!(
            h.click_text(tw(W::AssistInstrButton)),
            "backup open: {with_backup}"
        );
        h.frames(2);
        assert!(h.texts().iter().any(|x| x == tw(W::AssistInstrTitle)));
        assert!(h.click_text(tw(W::AssistInstrKeep)));
        h.frames(2);
        assert!(
            h.console_commands()
                .iter()
                .any(|c| c == "ai.instructions text=\"answer in millimetres\""),
            "{:?}",
            h.console_commands()
        );
        assert!(!h.texts().iter().any(|x| x == tw(W::AssistInstrTitle)));
        // WHEN the user asks twice, changes the instructions, asks again.
        h.run("ai.ask text=\"Where is the table?\"").unwrap();
        settle(&mut h);
        h.run("ai.ask text=\"How high is it?\"").unwrap();
        settle(&mut h);
        h.run("ai.instructions text=\"answer in inches\"").unwrap();
        h.run("ai.ask text=\"And its width?\"").unwrap();
        settle(&mut h);
        // THEN the first request's first message holds the instructions,
        // first, then the station, then the words (the order of the first
        // message: docs/decisions.md, package M8-5a2).
        let seen = t.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 3, "backup open: {with_backup}");
        let first = message_text(&seen[0]["messages"][0]);
        assert!(
            first.starts_with("<instructions>answer in millimetres</instructions>\n\n<station>"),
            "{first}"
        );
        assert!(
            first.ends_with("</station>\n\nWhere is the table?"),
            "{first}"
        );
        let station = first.find("<station>").expect("the station block");
        let instr = first.find("</instructions>").expect("the instructions");
        assert!(instr < station, "{first}");
        // The system prompt is the same bytes in every request and holds
        // no instructions.
        let system = seen[0]["system"].to_string();
        for s in &seen {
            assert_eq!(s["system"].to_string(), system);
        }
        assert!(
            !system.contains("answer in millimetres") && !system.contains("answer in inches"),
            "{system}"
        );
        // The second request carries no note (nothing changed); the first
        // message goes again as it was.
        let second = seen[1]["messages"].as_array().unwrap();
        assert_eq!(message_text(&second[0]), first);
        assert!(
            !seen[1].to_string().contains("instructions changed"),
            "{}",
            seen[1]
        );
        // The third carries the change as a note, before the words.
        let third = seen[2]["messages"].as_array().unwrap();
        let last = third.last().unwrap();
        assert_eq!(last["role"], "user");
        assert_eq!(
            message_text(last),
            "<instructions changed>answer in inches</instructions changed>\nAnd its width?"
        );
        assert_eq!(
            seen[2].to_string().matches("instructions changed>").count(),
            2,
            "one note (its two tags)"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A first message the model declines takes its instructions out of the
/// history with the words: they go again with the next message.
#[test]
fn a_declined_first_message_takes_its_instructions_back() {
    let (ai, p) = setup();
    let t = Scripted::ok(vec![
        turn_refused("", None, Some("cyber")),
        turn("Here it is.", None),
    ]);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &p, &t);
    assert!(s.set_instructions("answer in millimetres"));
    assert!(!s.set_instructions(" answer in millimetres "), "unchanged");
    s.send(&mut app, "Where is the table?").unwrap();
    drive(&mut s, &mut app);
    assert!(s.chat.history.is_empty());
    assert_eq!(s.chat.instructions_sent, "");
    s.send(&mut app, "Where is the table, please?").unwrap();
    drive(&mut s, &mut app);
    let seen = t.seen.lock().unwrap();
    let first = message_text(&seen[1]["messages"][0]);
    assert!(
        first.starts_with("<instructions>answer in millimetres</instructions>\n\n<station>"),
        "{first}"
    );
    assert!(
        first.ends_with("\n\nWhere is the table, please?"),
        "{first}"
    );
    assert_eq!(s.chat.instructions_sent, "answer in millimetres");
}

/// A summary made while a request with changed instructions waits for its
/// first answer keeps the instructions the model had got; the change stays
/// with the request, so a decline takes it back out whole and the history
/// and what the model was told agree (for a new text and for none).
#[test]
fn a_summary_before_a_declined_change_keeps_the_old_instructions() {
    for changed in ["answer in inches", ""] {
        let (mut ai, p) = setup();
        ai.compact_at = Some(0.5);
        let t = Scripted::ok(vec![
            turn("The table is 600 mm from the robot.", None),
            // The context is full when the user writes again: a summary
            // first ...
            turn("Goal: look at the station. It has a table.", None),
            // ... then the request's first answer is declined ...
            turn_refused("", None, Some("cyber")),
            // ... and it is sent again.
            turn("It is wide.", None),
        ]);
        let mut app = AppAutomation::new(AppState::demo());
        let mut s = session(&ai, &p, &t);
        // GIVEN instructions the model has got.
        assert!(s.set_instructions("answer in millimetres"));
        s.send(&mut app, "Where is the table?").unwrap();
        assert!(matches!(drive(&mut s, &mut app), Step::Finished));
        // WHEN they change, the next request is summarized first and then
        // declined.
        s.provider.context_window = Some(200);
        assert!(s.set_instructions(changed));
        s.send(&mut app, "And its width?").unwrap();
        let step = drive(&mut s, &mut app);
        assert!(matches!(step, Step::Finished), "{changed:?}: {step:?}");
        {
            let seen = t.seen.lock().unwrap();
            assert_eq!(seen.len(), 3, "turn, summary, declined turn");
            assert!(seen[1].get("tools").is_none(), "the summary request");
            // The declined request: the summary with the old instructions,
            // then the change as a note before the words.
            let msgs = seen[2]["messages"].to_string();
            assert!(
                msgs.contains("<instructions>answer in millimetres</instructions>"),
                "{changed:?}: {msgs}"
            );
            assert!(!msgs.contains("<instructions>answer in inches"), "{msgs}");
            assert_eq!(msgs.matches("<instructions changed>").count(), 1, "{msgs}");
        }
        // THEN the history (the summary) and what the model was told agree:
        // both the old instructions.
        assert_eq!(s.declined.as_deref(), Some("And its width?"));
        assert_eq!(s.chat.history.len(), 1);
        assert_eq!(s.chat.instructions_sent, "answer in millimetres");
        let history = format!("{:?}", s.chat.history);
        assert!(
            history.contains("<instructions>answer in millimetres</instructions>"),
            "{changed:?}: {history}"
        );
        assert!(!history.contains("answer in inches"), "{history}");
        assert!(!history.contains("instructions changed"), "{history}");
        // Sent again, the change goes again as its note.
        s.provider.context_window = None;
        s.send(&mut app, "And its width?").unwrap();
        assert!(matches!(drive(&mut s, &mut app), Step::Finished));
        let seen = t.seen.lock().unwrap();
        assert_eq!(seen.len(), 4);
        let again = seen[3]["messages"].to_string();
        assert!(
            again.contains("<instructions>answer in millimetres</instructions>"),
            "{again}"
        );
        assert_eq!(
            again.matches("<instructions changed>").count(),
            1,
            "{again}"
        );
        if !changed.is_empty() {
            assert!(
                again.contains(&format!("<instructions changed>{changed}")),
                "{again}"
            );
        }
        assert_eq!(s.chat.instructions_sent, changed);
    }
}

/// The documented names run the same command as the older ones, in the
/// window (where both are the panel's): `ai.chat.new` and `ai.new` open a
/// new chat, `ai.provider.test` and `ai.test` send the same one-word request
/// and say the same; both are refused while the assistant is off; `help`
/// lists both documented names first.
#[test]
fn documented_names_run_the_same_command() {
    use openstation_app::i18n::{WorkText as W, fill, tw};
    let t = Scripted::ok(vec![turn("OK", None), turn("OK", None)]);
    let mut h = window_with(&t, None);
    // Off: both refused, nothing sent.
    for n in ["ai.provider.test", "ai.test"] {
        assert_eq!(h.run(n).unwrap_err().message, tw(W::AiOff), "{n}");
    }
    assert!(t.urls.lock().unwrap().is_empty());
    h.run("ai.enable").unwrap();
    let mut said = Vec::new();
    for n in ["ai.provider.test", "ai.test"] {
        let r = h.run(n).unwrap();
        assert_eq!(r.message, fill(tw(W::AiPrefTesting), &["anthropic"]), "{n}");
        let mut frames = 0;
        while !h.status().starts_with("anthropic answers") && frames < 2000 {
            h.frames(1);
            frames += 1;
        }
        // "anthropic answers in <ms> ms: OK": the same but for the time.
        let status = h.status().to_owned();
        let (head, tail) = status.split_once(" ms: ").unwrap();
        assert!(head.starts_with("anthropic answers in "), "{status}");
        said.push(tail.to_owned());
    }
    assert_eq!(said, ["OK", "OK"]);
    let seen = t.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0], seen[1], "the same request");
    let urls = t.urls.lock().unwrap().clone();
    assert!(urls.iter().all(|u| u.ends_with("/v1/messages")), "{urls:?}");
    // A new chat, by either name.
    for n in ["ai.chat.new", "ai.new"] {
        assert_eq!(
            h.run(n).unwrap().message,
            fill(tw(W::AssistNewChat), &["anthropic"]),
            "{n}"
        );
    }
    // help lists the documented names, each before its older name.
    let rows = h.run("help").unwrap().rows;
    let at = |name: &str| {
        rows.iter()
            .position(|r| r.split_whitespace().next() == Some(name))
            .unwrap_or_else(|| panic!("help does not list {name}"))
    };
    for (doc, old) in openstation_app::api::DOCUMENTED_NAMES {
        assert!(at(doc) < at(old), "{doc} before {old}");
    }
}

// ---- Pictures with a question (M8-2a9) -------------------------------------
//
// The pictures are made here (the app's own PNG writer); no assertion message
// prints a request body or a picture's bytes, only sizes and keys.

/// A small real PNG (`w` x `h`) and its bytes as base64.
fn test_png(w: usize, h: usize) -> (Vec<u8>, String) {
    let rgba: Vec<u8> = (0..w * h)
        .flat_map(|i| [(i % 200) as u8, 90, 140, 255])
        .collect();
    let png = openstation_app::shot::encode_png_small(w, h, &rgba).unwrap();
    let b64 = mcp::b64::encode(&png);
    (png, b64)
}

/// The blocks of the last message of a request body, by wire format.
fn last_blocks(kind: Kind, body: &Value) -> Vec<Value> {
    let (list, blocks) = match kind {
        Kind::Anthropic | Kind::OpenAiChat | Kind::BedrockConverse => ("messages", "content"),
        Kind::OpenAiResponses => ("input", "content"),
        Kind::Gemini => ("contents", "parts"),
    };
    body[list]
        .as_array()
        .and_then(|m| m.last())
        .and_then(|m| m[blocks].as_array())
        .cloned()
        .unwrap_or_default()
}

/// The picture block each wire format sends for a PNG whose base64 is `b64`
/// (the shapes the providers' request builders write: Anthropic's base64
/// source, OpenAI's data URLs, Gemini's inline data, Converse's bytes).
fn picture_block(kind: Kind, b64: &str) -> Value {
    let url = format!("data:image/png;base64,{b64}");
    match kind {
        Kind::Anthropic => json!({
            "type": "image",
            "source": {"type": "base64", "media_type": "image/png", "data": b64}
        }),
        Kind::OpenAiResponses => json!({"type": "input_image", "image_url": url}),
        Kind::OpenAiChat => json!({"type": "image_url", "image_url": {"url": url}}),
        Kind::Gemini => json!({"inlineData": {"mimeType": "image/png", "data": b64}}),
        Kind::BedrockConverse => json!({"image": {"format": "png", "source": {"bytes": b64}}}),
    }
}

/// The last message of `body` holds the words and, after them, the picture
/// in the format of `kind`.
fn check_picture_sent(kind: Kind, body: &Value, words: &str, b64: &str) {
    let blocks = last_blocks(kind, body);
    let at_picture = blocks
        .iter()
        .position(|b| b.to_string().contains(b64))
        .unwrap_or_else(|| {
            panic!(
                "{kind:?}: no picture in the last message ({} blocks)",
                blocks.len()
            )
        });
    let keys: Vec<String> = blocks[at_picture]
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    assert!(
        blocks[at_picture] == picture_block(kind, b64),
        "{kind:?}: the picture block has the keys {keys:?}"
    );
    let at_words = blocks
        .iter()
        .position(|b| b.to_string().contains(words))
        .unwrap_or_else(|| panic!("{kind:?}: the words are not in the picture's message"));
    assert!(
        at_words < at_picture,
        "{kind:?}: the picture comes after the words"
    );
}

/// SC-M8-02: a question with a picture sends the picture in the user's
/// message on every wire format (through the session for the four scripted
/// ones, through Converse's request builder for Amazon Bedrock); the
/// transcript counts it; more than ten pictures are refused before anything
/// is sent.
#[test]
fn ask_with_image_sends_an_image_part_in_every_format() {
    let (png, b64) = test_png(40, 30);
    let picture = assistant::pictures::Picture::from_bytes("fixture.png", &png).unwrap();
    let words = "What is in this picture?";
    let mut history = Vec::new();
    for kind in SCRIPTED_KINDS {
        // GIVEN a provider of this kind.
        let (ai, p) = setup_kind(kind);
        let t = Scripted::ok(vec![turn_in(kind, "A blue and grey rectangle.", &[])]);
        let mut app = AppAutomation::new(AppState::demo());
        let mut s = session(&ai, &p, &t);
        // WHEN the user asks with the picture.
        s.send_with(&mut app, words, vec![picture.part()]).unwrap();
        until_still(&mut s);
        // THEN the request's user message holds the words, then the picture.
        let seen = t.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "{kind:?}");
        check_picture_sent(kind, &seen[0], words, &b64);
        assert_eq!(
            s.chat.transcript.first(),
            Some(&assistant::Shown::User {
                text: words.to_owned(),
                images: 1
            }),
            "{kind:?}"
        );
        assert!(assistant::markdown(&s.chat).contains("[1 picture]"));
        if kind == Kind::Anthropic {
            // The user's message (the answer came after it).
            history = s.chat.history[..1].to_vec();
        }
    }
    // Amazon Bedrock (Converse): the same history through its request
    // builder (a session would need an AWS sign-in).
    let bedrock = ai_core::providers::presets()
        .into_iter()
        .map(|x| x.provider)
        .find(|x| x.kind == Kind::BedrockConverse)
        .unwrap();
    let req = ai_core::providers::request(
        &bedrock,
        &ai_core::ChatRequest {
            model: &bedrock.model,
            system: "",
            messages: &history,
            tools: &[],
            max_output: 256,
            effort: None,
        },
    );
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    check_picture_sent(Kind::BedrockConverse, &body, words, &b64);
    // Eleven pictures: refused, nothing sent, nothing kept.
    let (ai, p) = setup();
    let t = Scripted::ok(vec![]);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &p, &t);
    let many = vec![picture.part(); 11];
    let e = s.send_with(&mut app, words, many).unwrap_err();
    assert!(e.starts_with("at most 10 pictures"), "{e}");
    assert!(s.chat.history.is_empty() && s.chat.transcript.is_empty());
    assert!(t.seen.lock().unwrap().is_empty());
    // Without the window, `ai.ask` refuses attached=true and reads images=
    // only once the assistant is on.
    let mut settings = openstation_app::settings::Settings::in_memory();
    let mut run = |line: &str| {
        let mut ctx = openstation_app::api::Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        openstation_app::api::run(&mut ctx, &openstation_app::api::Call::parse(line).unwrap())
    };
    assert!(run("ai.ask text=hi images=\"no such file.png\"").is_err());
    run("ai.enable").unwrap();
    let e = run("ai.ask text=hi attached=true").unwrap_err();
    assert!(e.message.contains("images="), "{}", e.message);
    let e = run("ai.ask text=hi images=\"no such file.png\"").unwrap_err();
    assert!(
        e.message.starts_with("no such file.png: cannot be read"),
        "{}",
        e.message
    );
}

/// SC-M8-02, in the window: a picture dropped on the window is attached in
/// the Assistant panel and goes with the next question (Enter in the
/// input); the Command line shows `attached=true`, never the picture; the
/// transcript shows "[1 picture]". A picture file named by `ai.ask
/// images=` goes too; when that question is declined, its picture comes
/// back attached. A file over the size limit is not attached.
#[test]
fn a_dropped_picture_goes_with_the_question() {
    use openstation_app::i18n::{WorkText as W, fill, tw};
    use openstation_app::ui::testkit::Headless;
    let dir = scratch("dropped-picture");
    let (png, b64) = test_png(40, 30);
    let path = dir.join("fixture.png");
    std::fs::write(&path, &png).unwrap();
    let label = format!(
        "fixture.png, 40 x 30, {}",
        assistant::pictures::shown_size(png.len())
    );
    // GIVEN the window with a scripted provider and the assistant on.
    let t = Scripted::ok(vec![
        turn("A blue and grey rectangle.", None),
        turn_refused("", None, Some("cyber")),
    ]);
    let mut h = window_with(&t, None);
    h.run("ai.enable").unwrap();
    h.run("ai.chat.new").unwrap();
    h.frames(2);
    // WHEN the picture is dropped on the window.
    h.drop_files(std::slice::from_ref(&path));
    h.frames(2);
    // THEN it waits in the panel for the next message, as a chip.
    assert_eq!(h.assistant_attached(), std::slice::from_ref(&label));
    assert!(
        h.texts().contains(&format!("{label} ×")),
        "the chip is not drawn"
    );
    assert_eq!(h.status(), fill(tw(W::AssistPictureAdded), &[&label]));
    // WHEN the user types the question and presses Enter.
    assert!(h.type_into(
        Headless::assistant_input_field(),
        "What is in this picture?"
    ));
    settle(&mut h);
    // THEN the request carries the words and the picture, and the panel
    // let go of it.
    let seen = t.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    check_picture_sent(Kind::Anthropic, &seen[0], "What is in this picture?", &b64);
    assert!(h.assistant_attached().is_empty());
    let commands = h.console_commands();
    assert!(
        commands
            .iter()
            .any(|c| c == "ai.ask text=\"What is in this picture?\" attached=true"),
        "{commands:?}"
    );
    assert!(commands.iter().all(|c| !c.contains(&b64[..24])));
    assert!(h.texts().iter().any(|x| x == "[1 picture]"));
    // WHEN a picture file goes by `ai.ask images=` and the model declines.
    h.run(&format!(
        "ai.ask text=\"And this one?\" images=\"{}\"",
        path.display()
    ))
    .unwrap();
    settle(&mut h);
    let seen = t.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    check_picture_sent(Kind::Anthropic, &seen[1], "And this one?", &b64);
    // THEN its picture comes back attached, with the words, to try again.
    let back = fill(tw(W::AssistPictureName), &["1"]);
    assert_eq!(
        h.assistant_attached(),
        [format!(
            "{back}, 40 x 30, {}",
            assistant::pictures::shown_size(png.len())
        )]
    );
    // A file over 3.75 MB is not attached; the status says why.
    let big = dir.join("big.png");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(assistant::pictures::MAX_BYTES as u64 + 1)
        .unwrap();
    h.drop_files(std::slice::from_ref(&big));
    h.frames(1);
    assert_eq!(h.assistant_attached().len(), 1);
    assert!(
        h.status()
            .starts_with("big.png: 3750001 bytes is more than the 3750000 bytes"),
        "{}",
        h.status()
    );
    // Without anything attached, attached=true is refused.
    let mut h2 = window_with(&Scripted::ok(vec![]), None);
    h2.run("ai.enable").unwrap();
    let e = h2.run("ai.ask text=hi attached=true").unwrap_err();
    assert_eq!(e.message, tw(W::AssistAttachedNone));
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M8-02, in the window: the panel's 3D view button and the `view` tool
/// share the window's one picture of the 3D view. The button is refused
/// while the tool's picture waits for its frames (the tool keeps its
/// answer); a tool's picture that takes the button's place says so in the
/// status bar instead of leaving it on "taking a picture".
#[test]
fn the_view_button_never_takes_a_tool_pictures_place() {
    use openstation_app::i18n::{WorkText as W, fill, tw};
    use std::sync::mpsc::TryRecvError;
    // GIVEN the window, and the `view` tool waiting for its frames.
    let mut h = window_with(&Scripted::ok(vec![]), None);
    h.run("ai.enable").unwrap();
    let tool = h.tool_call("view", mcp::Map::new());
    // WHEN the user presses the panel's 3D view button.
    h.attach_view_picture();
    // THEN it is refused, and the tool's answer is still to come.
    assert_eq!(h.status(), tw(W::AssistViewBusy));
    assert!(matches!(tool.try_recv(), Err(TryRecvError::Empty)));
    // GIVEN the button's picture waiting; WHEN the tool asks for one.
    let mut h = window_with(&Scripted::ok(vec![]), None);
    h.run("ai.enable").unwrap();
    h.attach_view_picture();
    assert_eq!(h.status(), tw(W::AssistViewTaking));
    let _tool = h.tool_call("view", mcp::Map::new());
    h.frames(1);
    // THEN the status bar says the button's picture will not come.
    assert_eq!(
        h.status(),
        fill(tw(W::AssistViewFailed), &[tw(W::AssistViewLost)])
    );
    assert!(h.assistant_attached().is_empty());
}

/// SC-M8-02, in the window: a 200-line answer is laid out as Markdown once;
/// the frames after it lay out nothing again. Prints what such a frame of
/// the whole window costs here (a debug build, the window without a GPU).
#[test]
#[allow(clippy::print_stdout)]
fn a_long_markdown_answer_is_laid_out_once() {
    // GIVEN an answer of 200 lines: a heading, 120 list items, a 60-line
    // RAPID block and paragraphs.
    let mut answer = String::from("# Report of the reach check\n\n");
    for i in 0..120 {
        answer.push_str(&format!(
            "- Target_{i}: in reach, **clear** of the wrist, `z5`\n"
        ));
    }
    answer.push_str("\n```rapid\nMODULE Report\n");
    for i in 0..56 {
        answer.push_str(&format!("  MoveL Target_{i}, v200, z5, tool0;\n"));
    }
    answer.push_str("ENDMODULE\n```\n\n");
    for i in 0..12 {
        answer.push_str(&format!("Paragraph {i} of the summary, one line.\n\n"));
    }
    assert!(answer.lines().count() >= 200, "{}", answer.lines().count());
    let t = Scripted::ok(vec![turn(&answer, None)]);
    let mut h = window_with(&t, None);
    h.run("ai.enable").unwrap();
    h.run("ai.chat.new").unwrap();
    h.frames(3);
    // What a frame costs with the panel's chat still empty, to compare.
    let frames = 60;
    let started = std::time::Instant::now();
    h.frames(frames);
    let empty_frame = started.elapsed() / frames as u32;
    h.run("ai.ask text=\"Report the reach\"").unwrap();
    settle(&mut h);
    // THEN its end is on screen as Markdown: the last paragraph.
    let texts = h.texts();
    assert!(
        texts
            .iter()
            .any(|x| x == "Paragraph 11 of the summary, one line.")
    );
    // WHEN frames go by with it on screen, nothing is laid out again.
    let laid = h.assistant_markdown_layouts();
    assert!(laid >= 1);
    let started = std::time::Instant::now();
    h.frames(frames);
    let per_frame = started.elapsed() / frames as u32;
    assert_eq!(
        h.assistant_markdown_layouts(),
        laid,
        "frames with the answer on screen laid it out again"
    );
    println!(
        "a window frame with a 200-line answer on screen: {:.2} ms; with the chat empty: {:.2} ms \
         (means of {frames} frames, no layout)",
        per_frame.as_secs_f64() * 1000.0,
        empty_frame.as_secs_f64() * 1000.0
    );
    // In a window tall enough for all of it: the heading and the list's
    // markers are drawn too; a new width lays it out once more, then not
    // again.
    h.set_size(eframe::egui::vec2(1280.0, 9000.0));
    h.frames(3);
    let texts = h.texts();
    assert!(texts.iter().any(|x| x == "Report of the reach check"));
    assert!(texts.iter().filter(|x| *x == "•").count() >= 100);
    assert!(texts.iter().any(|x| x.starts_with("MODULE Report\n")));
    let laid = h.assistant_markdown_layouts();
    h.frames(10);
    assert_eq!(h.assistant_markdown_layouts(), laid);
}

/// The rows `ai.fallback provider=<id>` lists.
fn settings_provider(
    run: &mut dyn FnMut(
        &str,
    )
        -> Result<openstation_app::api::Outcome, openstation_app::api::ApiError>,
    id: &str,
) -> Vec<String> {
    run(&format!("ai.fallback provider={id}")).unwrap().rows
}

// ---------------------------------------------------------------------------
// SC-M8-02: long tool results cut with a handle, a provider's time-out, a
// provider that cannot be reached.

/// The text of the last tool result a request (Anthropic's form) sends back.
fn last_tool_result_text(body: &Value) -> String {
    body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find_map(|m| {
            m["content"]
                .as_array()?
                .iter()
                .rev()
                .find(|b| b["type"] == "tool_result")
                .cloned()
        })
        .map(|b| {
            b["content"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|x| x["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// The handle and the character a cut result's note says to read on from.
fn note_of(text: &str) -> Option<(String, usize)> {
    const CALL: &str = "Call read_more with handle=";
    let rest = &text[text.rfind(CALL)? + CALL.len()..];
    let (handle, rest) = rest.split_once(" and from=")?;
    let from = rest.split_once(' ')?.0.parse().ok()?;
    Some((handle.to_owned(), from))
}

/// A piece of a cut result as sent, without its note (after exactly one
/// line end).
fn piece_of(text: &str) -> &str {
    let at = text
        .rfind("\n... cut: ")
        .or_else(|| text.rfind("\n(the end of "))
        .unwrap_or_else(|| panic!("no note at the end of {text:?}"));
    &text[..at]
}

/// A model that reads a long result to its end, as the notes say: first it
/// calls `first` (a tool and its arguments); then, while the last tool
/// result ends with a note naming a handle and where to read on, it calls
/// `read_more` with them; then it answers. Anthropic's stream format; every
/// request is recorded.
struct FollowsNotes {
    first: (String, Value),
    seen: Mutex<Vec<Value>>,
}

impl Transport for FollowsNotes {
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        _: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        let body: Value = serde_json::from_slice(&req.body).unwrap();
        let n = {
            let mut seen = self.seen.lock().unwrap();
            seen.push(body.clone());
            seen.len()
        };
        let answer = if n == 1 {
            turn(
                "Let me read it.",
                Some(("toolu_1", &self.first.0, self.first.1.clone())),
            )
        } else {
            match note_of(&last_tool_result_text(&body)) {
                Some((handle, from)) => turn(
                    "",
                    Some((
                        &format!("toolu_{n}"),
                        assistant::results::READ_MORE,
                        json!({"handle": handle, "from": from}),
                    )),
                ),
                None => turn("I have read all of it.", None),
            }
        };
        for c in answer.as_bytes().chunks(11) {
            sink(c);
        }
        Ok(HttpHead {
            status: 200,
            headers: Vec::new(),
        })
    }
}

/// SC-M8-02, a long result: a module of more than 40 000 characters read
/// with `rapid.read`, with the demo station (its program) and with an opened
/// backup (one of its modules).
#[test]
fn a_huge_rapid_read_is_cut_and_read_on() {
    use openstation_app::api::{self, Call, Ctx};
    use openstation_app::assistant::results::{READ_MORE, RESULT_CAP};
    let dir = scratch("huge-result");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    // Settings in a folder of their own (the chats are kept there), a key
    // store of their own; the provider signs in with nothing.
    let mut ai = own_store(Some(dir.join("settings")));
    let mut p = ai_core::providers::presets().remove(0).provider;
    p.base_url = "http://127.0.0.1:9".into();
    p.auth = ai_core::Auth::None;
    ai.providers.push(p.clone());
    let run = |app: &mut AppAutomation, call: &Call| {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        api::run(&mut ctx, call).unwrap_or_else(|e| panic!("{call}: {e}"))
    };
    for with_backup in [false, true] {
        let mut app = AppAutomation::new(AppState::demo());
        let mut module = None;
        if with_backup {
            run(
                &mut app,
                &Call::new("open").with("path", backup.to_string_lossy().as_ref()),
            );
            let list = run(&mut app, &Call::new("rapid.read"));
            module = Some(list.rows[0].split(" (").next().unwrap().to_owned());
        }
        let read = match &module {
            Some(m) => Call::new("rapid.read").with("module", m),
            None => Call::new("rapid.read"),
        };
        // GIVEN the module with 500 comment lines more (it builds as before).
        let mut lines = run(&mut app, &read).rows;
        lines.splice(
            1..1,
            (0..500).map(|i| format!("! padding line {i:04} {}", "-".repeat(60))),
        );
        let big = lines.join("\n");
        let write = match &module {
            Some(m) => Call::new("rapid.write")
                .with("module", m)
                .with("text", &big),
            None => Call::new("rapid.write").with("text", &big),
        };
        run(&mut app, &write);
        let whole = {
            let o = run(&mut app, &read);
            let mut s = o.message;
            for r in o.rows {
                s.push('\n');
                s.push_str(&r);
            }
            s
        };
        assert!(whole.chars().count() > 2 * RESULT_CAP, "{}", whole.len());
        // WHEN the model reads it and goes on as the notes say.
        let args = match &module {
            Some(m) => json!({"module": m}),
            None => json!({}),
        };
        let t = Arc::new(FollowsNotes {
            first: ("rapid_read".to_owned(), args),
            seen: Mutex::new(Vec::new()),
        });
        let mut s = Session::new(&ai, p.clone(), t.clone(), Arc::new(|| {}));
        s.send(&mut app, "Read the module and check it.").unwrap();
        assert!(matches!(drive(&mut s, &mut app), Step::Finished));
        // THEN the first result went cut, at most the cap, with a handle.
        let seen = t.seen.lock().unwrap().clone();
        let first = last_tool_result_text(&seen[1]);
        assert!(
            first.contains("Call read_more with handle=r1 and from="),
            "backup open: {with_backup}; {}",
            &first[first.len().saturating_sub(200)..]
        );
        assert!(piece_of(&first).chars().count() <= RESULT_CAP);
        // Each read_more gave the next piece, at most the cap; together they
        // are the whole result, and the last says it is the end.
        let mut rebuilt = piece_of(&first).to_owned();
        for body in &seen[2..] {
            let text = last_tool_result_text(body);
            assert!(piece_of(&text).chars().count() <= RESULT_CAP);
            rebuilt.push_str(piece_of(&text));
        }
        assert_eq!(rebuilt, whole, "backup open: {with_backup}");
        let last = last_tool_result_text(seen.last().unwrap());
        assert!(
            last.ends_with(&format!(
                "(the end of r1: {} characters in all)",
                whole.chars().count()
            )),
            "{last}"
        );
        // At least three pieces (more than twice the cap): the cut result
        // and a read for each request after it but the last.
        assert!(seen.len() >= 4, "backup open: {with_backup}");
        let reads = seen.len() - 2;
        // read_more is one of the chat's tools, the same bytes in every
        // request; the transcript shows the reads.
        let bytes = |b: &Value| serde_json::to_string(&b["tools"]).unwrap();
        assert!(seen.iter().all(|b| bytes(b) == bytes(&seen[0])));
        assert!(
            seen[0]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|x| x["name"] == READ_MORE)
        );
        assert_eq!(
            s.chat
                .transcript
                .iter()
                .filter(|x| matches!(x, assistant::Shown::Tool { name, .. } if name == READ_MORE))
                .count(),
            reads
        );
        // The chat keeps the whole result; ai.result writes it to a file,
        // from the kept chat.
        assert_eq!(s.chat.stash.handles(), ["r1"]);
        let out = dir.join(format!("r1-{with_backup}.txt"));
        let mut settings = openstation_app::settings::Settings::in_memory();
        settings.ai = ai.clone();
        let line = format!(
            "ai.result id={} handle=r1 path=\"{}\"",
            s.chat.id,
            out.display()
        );
        let said = {
            let mut ctx = Ctx {
                app: &mut app,
                settings: Some(&mut settings),
            };
            api::run(&mut ctx, &Call::parse(&line).unwrap()).unwrap()
        };
        assert!(
            said.message
                .starts_with(&format!("result r1 of chat {} written to ", s.chat.id))
        );
        assert_eq!(std::fs::read_to_string(&out).unwrap(), whole);
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        let e = api::run(
            &mut ctx,
            &Call::parse(&format!("ai.result id={} handle=r2 path=x.txt", s.chat.id)).unwrap(),
        )
        .unwrap_err();
        assert!(e.message.contains("there is no result r2"), "{}", e.message);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M8-02, a long result in the window, with the demo station and with an
/// opened backup: the open chat keeps it whole, and `ai.result` writes it
/// from the chat in memory (the settings live in memory here: there is no
/// kept chat file the engine could read it from).
#[test]
fn the_open_chat_writes_its_kept_result_from_memory() {
    use openstation_app::api::Call;
    use openstation_app::assistant::results::RESULT_CAP;
    let dir = scratch("window-result");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let mut h =
            openstation_app::ui::testkit::Headless::new(openstation_app::ui::Startup::default());
        h.frames(2);
        let mut module = None;
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
            let list = h.run("rapid.read").unwrap();
            module = Some(list.rows[0].split(" (").next().unwrap().to_owned());
        }
        let read = match &module {
            Some(m) => Call::new("rapid.read").with("module", m),
            None => Call::new("rapid.read"),
        };
        // GIVEN the module with 500 comment lines more.
        let mut lines = h.call(&read).unwrap().rows;
        lines.splice(
            1..1,
            (0..500).map(|i| format!("! padding line {i:04} {}", "-".repeat(60))),
        );
        let big = lines.join("\n");
        let write = match &module {
            Some(m) => Call::new("rapid.write")
                .with("module", m)
                .with("text", &big),
            None => Call::new("rapid.write").with("text", &big),
        };
        h.call(&write).unwrap();
        let whole = {
            let o = h.call(&read).unwrap();
            let mut s = o.message;
            for r in o.rows {
                s.push('\n');
                s.push_str(&r);
            }
            s
        };
        assert!(whole.chars().count() > 2 * RESULT_CAP);
        let t = Arc::new(FollowsNotes {
            first: (
                "rapid_read".to_owned(),
                match &module {
                    Some(m) => json!({"module": m}),
                    None => json!({}),
                },
            ),
            seen: Mutex::new(Vec::new()),
        });
        h.use_assistant_transport(t.clone());
        h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9 auth=none")
            .unwrap();
        h.run("ai.enable").unwrap();
        // WHEN the model reads it in the panel, to its end.
        h.run("ai.ask text=\"Read the module.\"").unwrap();
        settle(&mut h);
        let seen = t.seen.lock().unwrap().len();
        assert!(seen >= 4, "backup open: {with_backup}: {seen} requests");
        // THEN the open chat keeps it whole, and ai.result writes it from
        // memory.
        let (id, handles) = h.assistant_open_chat().unwrap();
        assert_eq!(handles, ["r1"], "backup open: {with_backup}");
        let out = dir.join(format!("window-r1-{with_backup}.txt"));
        let o = h
            .call(
                &Call::new("ai.result")
                    .with("id", &id)
                    .with("handle", "r1")
                    .with("path", out.to_string_lossy().as_ref()),
            )
            .unwrap();
        assert!(
            o.message
                .starts_with(&format!("result r1 of chat {id} written to ")),
            "{}",
            o.message
        );
        assert_eq!(std::fs::read_to_string(&out).unwrap(), whole);
        // A handle the chat does not keep: in words.
        let e = h
            .call(
                &Call::new("ai.result")
                    .with("id", &id)
                    .with("handle", "r2")
                    .with("path", out.to_string_lossy().as_ref()),
            )
            .unwrap_err();
        assert!(e.message.contains("there is no result r2"), "{}", e.message);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `ai.provider.add timeout=`: kept with the provider, listed, and every
/// request of a chat with it waits that long; 0 is the default.
#[test]
fn provider_add_takes_a_timeout() {
    use openstation_app::api::{self, Call, Ctx};
    let mut settings = openstation_app::settings::Settings::in_memory();
    settings.ai = own_store(None);
    let mut app = AppAutomation::new(AppState::demo());
    let mut run = |line: &str| {
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
    };
    let o = run(
        "ai.provider.add preset=anthropic url=https://api.example.invalid auth=none timeout=45",
    )
    .unwrap();
    assert_eq!(
        o.message,
        "provider anthropic set up (waits up to 45 s for an answer)"
    );
    let rows = run("ai.provider.list").unwrap().rows;
    assert!(rows[0].ends_with(", waits up to 45 s)"), "{}", rows[0]);
    // What is not a time-out is refused, in words, and changes nothing.
    for bad in ["timeout=-1", "timeout=1.5", "timeout=3601"] {
        let e = run(&format!("ai.provider.add preset=ollama {bad}")).unwrap_err();
        assert!(
            e.message
                .contains("a whole number from 1 to 3600, or 0 for the default (300 s, 600 s"),
            "{bad}: {}",
            e.message
        );
    }
    // 0, or none: the default.
    run("ai.provider.add preset=ollama timeout=0").unwrap();
    let rows = run("ai.provider.list").unwrap().rows;
    assert!(!rows[1].contains("waits up to"), "{}", rows[1]);
    let anthropic = settings.ai.provider(Some("anthropic")).cloned().unwrap();
    let ollama = settings.ai.provider(Some("ollama")).cloned().unwrap();
    assert_eq!((anthropic.timeout_s, ollama.timeout_s), (Some(45), None));
    // Kept in the settings file's form.
    let back = AiSettings::from_json(&settings.ai.to_json());
    assert_eq!(
        back.provider(Some("anthropic")).unwrap().timeout_s,
        Some(45)
    );
    // Each request of a chat waits that long (the local one, set to the
    // default, ten minutes).
    let mut app = AppAutomation::new(AppState::demo());
    for (p, body, want) in [
        (anthropic, turn("Hello.", None), 45_000),
        (ollama, turn_chat("Hello.", &[]), 600_000),
    ] {
        let t = Scripted::ok(vec![body]);
        let mut s = session(&settings.ai, &p, &t);
        s.send(&mut app, "Hi").unwrap();
        assert!(matches!(until_still(&mut s), Step::Finished));
        assert_eq!(*t.timeouts.lock().unwrap(), [Some(want)], "{}", p.id);
    }
}

/// Every request to `host` finds that its name does not resolve; the others
/// go to `inner`. Records the requests to `host` and their time-outs.
struct Unresolved {
    host: String,
    inner: Arc<Scripted>,
    tried: Mutex<Vec<Option<u32>>>,
}

impl Transport for Unresolved {
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        if req.url.starts_with(&format!("https://{}/", self.host)) {
            self.tried.lock().unwrap().push(req.timeout_ms);
            return Err(HttpError::Unreachable {
                host: self.host.clone(),
                why: ai_core::http::Reach::NoName,
            });
        }
        self.inner.send(req, sink, cancel)
    }
}

/// SC-M8-02, a provider that cannot be reached, in the window with the demo
/// station and with an opened backup: the words say which host and what to
/// do, the panel offers the provider on this computer, and its button sends
/// the same request there, in the same chat.
#[test]
fn an_unreachable_provider_offers_the_local_one() {
    use openstation_app::i18n::{WorkText as W, fill, tw};
    let dir = scratch("unreachable");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let words = "Cannot reach api.example.invalid: the name does not resolve. Check the network \
                 connection or the proxy; providers on this computer still work.";
    let offer = fill(tw(W::AssistAskLocal), &["ollama"]);
    let ollama_model = ai_core::providers::presets()
        .into_iter()
        .find(|x| x.provider.id == "ollama")
        .unwrap()
        .provider
        .model;
    for with_backup in [false, true] {
        // GIVEN a cloud provider whose name does not resolve (the default)
        // and Ollama on this computer, set up from the Command line.
        let local = Scripted::ok(vec![
            turn_chat("The table is 600 mm from the robot.", &[]),
            turn_chat("The robot stands at the origin.", &[]),
        ]);
        let t = Arc::new(Unresolved {
            host: "api.example.invalid".to_owned(),
            inner: local.clone(),
            tried: Mutex::new(Vec::new()),
        });
        let mut h =
            openstation_app::ui::testkit::Headless::new(openstation_app::ui::Startup::default());
        h.use_assistant_transport(t.clone());
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        h.run(
            "ai.provider.add preset=anthropic url=https://api.example.invalid auth=none timeout=45",
        )
        .unwrap();
        h.run("ai.provider.add preset=ollama url=http://127.0.0.1:9/v1")
            .unwrap();
        h.run("ai.enable").unwrap();
        // WHEN the user asks.
        h.run("ai.ask text=\"Where is the table?\"").unwrap();
        settle(&mut h);
        // THEN the name was tried twice (a name that does not resolve is
        // tried once more), each with the provider's time-out; the status
        // bar and the panel say which host and what to do; the panel offers
        // Ollama, and nothing went there yet.
        assert_eq!(
            *t.tried.lock().unwrap(),
            [Some(45_000), Some(45_000)],
            "backup open: {with_backup}"
        );
        assert_eq!(h.status(), words, "backup open: {with_backup}");
        h.frames(3);
        let texts = h.texts();
        assert!(texts.iter().any(|x| x == words), "{texts:#?}");
        assert!(
            texts.contains(&offer),
            "backup open: {with_backup}; {texts:#?}"
        );
        assert!(local.seen.lock().unwrap().is_empty());
        // WHEN the user presses the offer.
        assert!(h.click_text(&offer), "backup open: {with_backup}");
        settle(&mut h);
        // THEN it ran as `ai.fallback use=ollama model=<the model offered>`
        // (shown in the Command line); the same request went to Ollama and
        // that model, with its words and the station, at Ollama's own
        // time-out; its answer is in the chat and the offer is gone.
        assert!(
            h.console_commands().iter().any(|c| {
                c.starts_with("ai.fallback use=ollama model=") && c.contains(&ollama_model)
            }),
            "{:?}",
            h.console_commands()
        );
        let seen = local.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "backup open: {with_backup}");
        assert_eq!(seen[0]["model"], ollama_model.as_str());
        assert!(local.urls.lock().unwrap()[0].ends_with("/v1/chat/completions"));
        assert_eq!(*local.timeouts.lock().unwrap(), [Some(600_000)]);
        let sent = seen[0]["messages"].to_string();
        assert!(sent.contains("Where is the table?") && sent.contains("<station>"));
        h.frames(3);
        let texts = h.texts();
        assert!(!texts.contains(&offer), "backup open: {with_backup}");
        assert!(
            texts
                .iter()
                .any(|x| x.contains("The table is 600 mm from the robot.")),
            "{texts:#?}"
        );
        // The window's refusals of `use=`, each in words: nothing waits for
        // an answer now; use= goes alone; model= goes with use=.
        for (line, want) in [
            (
                "ai.fallback use=ollama",
                "no request of this chat waits for an answer",
            ),
            ("ai.fallback use=ollama reset=true", "use= goes alone"),
            ("ai.fallback model=small", "model= goes with use="),
        ] {
            let e = h.run(line).unwrap_err();
            assert!(e.message.contains(want), "{line}: {}", e.message);
        }
        // WHEN the user asks again: the chat's own provider first again;
        // while it works, use= waits.
        h.run("ai.ask text=\"And the robot?\"").unwrap();
        let e = h.run("ai.fallback use=ollama").unwrap_err();
        assert!(e.message.contains("still working"), "{}", e.message);
        settle(&mut h);
        assert_eq!(h.status(), words, "backup open: {with_backup}");
        assert_eq!(local.seen.lock().unwrap().len(), 1);
        // WHEN it goes to a model of its own choosing (the panel names the
        // model it offers, a fallback model of the chat's provider among
        // them): THEN that model gets the request, and the chat says so.
        let o = h.run("ai.fallback use=ollama model=small").unwrap();
        assert_eq!(
            o.message,
            fill(tw(W::AssistAskingLocal), &["small", "ollama"])
        );
        settle(&mut h);
        let seen = local.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2, "backup open: {with_backup}");
        assert_eq!(seen[1]["model"], "small");
        assert!(seen[1]["messages"].to_string().contains("And the robot?"));
        h.frames(3);
        let texts = h.texts();
        assert!(
            texts
                .iter()
                .any(|x| x.contains("asking small (ollama) instead")),
            "{texts:#?}"
        );
        // `ai.provider.test` against the provider that cannot be reached
        // says the same words (in the status bar, when its answer is in).
        assert_ne!(h.status(), words);
        h.run("ai.provider.test provider=anthropic").unwrap();
        let mut frames = 0;
        while h.status() != words && frames < 2000 {
            h.frames(1);
            frames += 1;
        }
        assert_eq!(h.status(), words, "backup open: {with_backup}");
        // With "Use the assistant" off, use= is refused.
        h.run("ai.enable on=false").unwrap();
        let e = h.run("ai.fallback use=ollama").unwrap_err();
        assert_eq!(e.message, tw(W::AiOff));
        // Without a window, `use=` is refused: it is for the open chat.
        let mut settings = openstation_app::settings::Settings::in_memory();
        let mut app = AppAutomation::new(AppState::demo());
        let mut ctx = openstation_app::api::Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        let e = openstation_app::api::run(
            &mut ctx,
            &openstation_app::api::Call::parse("ai.fallback use=ollama").unwrap(),
        )
        .unwrap_err();
        assert!(e.message.contains("Assistant panel"), "{}", e.message);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- M8-2a7: allow rules, Apply all, the sent-data log, ai.context,
// ---- @module:Name

/// Passes every request on to the scripted provider, recording what the
/// sent-data log must not hold (the headers) and what it must (each body's
/// size in bytes).
struct Recorder {
    inner: Arc<Scripted>,
    sizes: Mutex<Vec<usize>>,
    headers: Mutex<Vec<(String, String)>>,
}

impl Recorder {
    fn new(inner: Arc<Scripted>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            sizes: Mutex::new(Vec::new()),
            headers: Mutex::new(Vec::new()),
        })
    }
}

impl Transport for Recorder {
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        self.sizes.lock().unwrap().push(req.body.len());
        self.headers
            .lock()
            .unwrap()
            .extend(req.headers.iter().cloned());
        self.inner.send(req, sink, cancel)
    }
}

/// The window (settings in memory) with `t` as the provider's transport, the
/// demo station or the synthetic backup at `backup` open, Anthropic set up
/// at a local address that signs in with nothing, the assistant on, in Ask.
fn ask_window(
    t: Arc<dyn Transport>,
    backup: Option<&std::path::Path>,
) -> openstation_app::ui::testkit::Headless {
    let mut h =
        openstation_app::ui::testkit::Headless::new(openstation_app::ui::Startup::default());
    h.use_assistant_transport(t);
    h.frames(2);
    if let Some(b) = backup {
        h.run(&format!("open path=\"{}\"", b.display())).unwrap();
        assert!(h.app.automation.state.cell.is_some());
    }
    h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9 auth=none")
        .unwrap();
    h.run("ai.enable").unwrap();
    h.run("ai.mode mode=ask").unwrap();
    h
}

/// Frames until a card of an AI client waits (at most 2000).
fn until_card(h: &mut openstation_app::ui::testkit::Headless) {
    let mut frames = 0;
    while h.ai_cards_waiting() == 0 && frames < 2000 {
        h.frames(1);
        frames += 1;
    }
    h.frames(2);
}

fn has_target(h: &openstation_app::ui::testkit::Headless, name: &str) -> bool {
    h.app.automation.state.target_by_name(name).is_some()
}

fn align_path_10() -> Value {
    json!({"paths": "Path_10", "to": "Table.top", "from": "wobj_plate", "offset": 50})
}

/// SC-M8-02, allow rules and the sent-data log, in the window: a rule for
/// one change lets it run at once in Ask while another change waits for its
/// card; `ai.allow` refuses a command no rule can cover, saying why; and
/// `ai.sent` lists each request with its size in bytes.
#[test]
fn allow_rules_and_the_sent_log() {
    // GIVEN a scripted model that adds a target and moves Path_10 in one
    // turn, then answers; Ask mode; a rule for target.create.
    let scripted = Scripted::ok(vec![
        turn_in(
            Kind::Anthropic,
            "",
            &[
                ("toolu_1", "target_create", new_target("T_allowed")),
                ("toolu_2", "align", align_path_10()),
            ],
        ),
        turn("Done.", None),
    ]);
    let t = Recorder::new(scripted.clone());
    let mut h = ask_window(t.clone(), None);
    // A rule can cover a change only: never a controller command, a file
    // command, a setting, a reading command or one hidden from AI clients.
    for (line, says) in [
        ("ai.allow name=simulate", "acts on the controller"),
        ("ai.allow name=save", "works with files"),
        ("ai.allow name=settings.trace", "changes a setting"),
        ("ai.allow name=find", "only reads"),
        ("ai.allow name=ai.key", "never offered to the assistant"),
        ("ai.allow name=no.such.command", "there is no command"),
    ] {
        let e = h.run(line).unwrap_err();
        assert!(e.message.contains(says), "{line}: {}", e.message);
    }
    assert!(
        h.run("ai.allow")
            .unwrap()
            .message
            .starts_with("no allow rules")
    );
    // By its tool name, as a model writes it.
    let added = h.run("ai.allow name=target_create").unwrap();
    assert!(
        added.message.contains("runs target.create without asking"),
        "{}",
        added.message
    );
    let list = h.run("ai.allow").unwrap();
    assert!(
        list.rows.iter().any(|r| r.starts_with("target.create — ")),
        "{:?}",
        list.rows
    );
    let before = target(&h.app.automation, "Target_10");
    // WHEN the user asks.
    h.run("ai.ask text=\"Add a target, then put Path_10 on the table.\"")
        .unwrap();
    until_card(&mut h);
    // THEN the allowed change ran at once and the other waits for its card.
    assert!(has_target(&h, "T_allowed"), "the allowed change ran");
    assert_eq!(h.ai_cards_waiting(), 1, "align waits for the user");
    assert_eq!(target(&h.app.automation, "Target_10"), before);
    // The card offers Apply all in this chat, and Always allow for align
    // (a change a rule can cover).
    let texts = h.texts();
    {
        use openstation_app::i18n::{WorkText as W, fill, tw};
        assert!(
            texts.iter().any(|x| x == tw(W::AssistApplyAll)),
            "{texts:#?}"
        );
        let always = fill(tw(W::AssistAlwaysAllow), &["align"]);
        assert!(texts.contains(&always), "{texts:#?}");
        // WHEN the user skips it.
        assert!(h.click_text(tw(W::McpSkip)));
    }
    settle(&mut h);
    assert_eq!(target(&h.app.automation, "Target_10"), before, "skipped");
    assert_eq!(scripted.seen.lock().unwrap().len(), 2);
    // THEN `ai.sent` lists the two requests, each with its size in bytes.
    let sizes = t.sizes.lock().unwrap().clone();
    assert_eq!(sizes.len(), 2);
    let sent = h.run("ai.sent").unwrap();
    assert!(
        sent.message.starts_with("2 request(s) sent in chat chat-"),
        "{}",
        sent.message
    );
    assert_eq!(sent.rows.len(), 2, "{:?}", sent.rows);
    for (row, size) in sent.rows.iter().zip(&sizes) {
        assert!(row.contains(&format!(": {size} bytes, ")), "{row}");
        assert!(
            row.contains("anthropic") && row.contains("127.0.0.1"),
            "{row}"
        );
    }
    // The second request adds the round's results after the model's turn.
    assert!(sent.rows[1].contains(", 1 new, "), "{}", sent.rows[1]);
    // An empty `path=` is not given, as without the window: the rows only.
    for line in ["ai.sent path=", "ai.sent path=\"  \""] {
        let same = h.run(line).unwrap();
        assert_eq!(same.rows, sent.rows, "{line}");
    }
    // Written as CSV: a head and a row per request.
    let dir = scratch("sentcsv");
    let csv = dir.join("sent.csv");
    let w = h
        .run(&format!("ai.sent path=\"{}\"", csv.display()))
        .unwrap();
    assert!(
        w.rows
            .last()
            .unwrap()
            .starts_with("2 request(s) written to")
    );
    assert_eq!(std::fs::read_to_string(&csv).unwrap().lines().count(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

/// "Apply all in this chat" lasts for the chat only, and "Always allow" on a
/// card adds a rule through the engine.
#[test]
fn apply_all_lasts_for_this_chat_only() {
    use openstation_app::i18n::{WorkText as W, fill, tw};
    // GIVEN a model that moves Path_10, then adds a target, then answers; a
    // second chat in which it adds two targets.
    let scripted = Scripted::ok(vec![
        turn("", Some(("toolu_1", "align", align_path_10()))),
        turn("", Some(("toolu_2", "target_create", new_target("T_all")))),
        turn("Both done.", None),
        turn("", Some(("toolu_3", "target_create", new_target("T_next")))),
        turn("Added.", None),
        turn("", Some(("toolu_4", "target_create", new_target("T_rule")))),
        turn("Added again.", None),
    ]);
    let mut h = ask_window(scripted.clone(), None);
    let before = target(&h.app.automation, "Target_10");
    h.run("ai.ask text=\"Put Path_10 on the table, then add a target.\"")
        .unwrap();
    until_card(&mut h);
    assert_eq!(h.ai_cards_waiting(), 1);
    // WHEN the user presses Apply all in this chat.
    assert!(h.click_text(tw(W::AssistApplyAll)));
    settle(&mut h);
    // THEN the change is applied (through the engine's ai.allow all=true,
    // shown in the Command line), and the chat's next change runs without a
    // card.
    assert!(
        h.console_commands()
            .iter()
            .any(|c| c == "ai.allow all=true"),
        "{:?}",
        h.console_commands()
    );
    assert_ne!(target(&h.app.automation, "Target_10"), before, "applied");
    assert!(
        has_target(&h, "T_all"),
        "no card for the chat's next change"
    );
    assert_eq!(h.ai_cards_waiting(), 0);
    assert_eq!(scripted.seen.lock().unwrap().len(), 3);
    // WHEN a new chat begins: THEN its change waits for its card again.
    h.run("ai.chat.new").unwrap();
    h.run("ai.ask text=\"Add one more target.\"").unwrap();
    until_card(&mut h);
    assert_eq!(h.ai_cards_waiting(), 1, "a new chat asks again");
    assert!(!has_target(&h, "T_next"));
    // WHEN the user ticks Always allow target.create and applies.
    let always = fill(tw(W::AssistAlwaysAllow), &["target.create"]);
    assert!(h.click_text(&always), "{:#?}", h.texts());
    assert!(h.click_text(tw(W::McpApply)), "{:#?}", h.texts());
    settle(&mut h);
    // THEN it ran, and the rule was added through the engine.
    assert!(has_target(&h, "T_next"));
    assert!(
        h.console_commands()
            .iter()
            .any(|c| c == "ai.allow name=target.create"),
        "{:?}",
        h.console_commands()
    );
    assert!(
        h.run("ai.allow")
            .unwrap()
            .rows
            .iter()
            .any(|r| r.starts_with("target.create"))
    );
    // AND the next such change, in this chat or any other, runs at once.
    h.run("ai.ask text=\"And another.\"").unwrap();
    settle(&mut h);
    assert!(has_target(&h, "T_rule"));
    assert_eq!(h.ai_cards_waiting(), 0);
    // `all=` goes alone; it needs the open chat (not without the window).
    let e = h.run("ai.allow all=true name=align").unwrap_err();
    assert_eq!(e.message, tw(W::AssistAllAlone));
    let mut settings = openstation_app::settings::Settings::in_memory();
    let mut app = AppAutomation::new(AppState::demo());
    let mut ctx = openstation_app::api::Ctx {
        app: &mut app,
        settings: Some(&mut settings),
    };
    let e = openstation_app::api::run(
        &mut ctx,
        &openstation_app::api::Call::parse("ai.allow all=true").unwrap(),
    )
    .unwrap_err();
    assert!(e.message.contains("Assistant panel"), "{}", e.message);
    // A Session: off when the chat begins, and when it is opened again.
    let (ai, p) = setup();
    let mut s = Session::new(&ai, p.clone(), scripted.clone(), Arc::new(|| {}));
    assert!(!s.apply_all());
    assert!(s.set_apply_all(true));
    let call = mcp::ToolCall {
        name: "align".into(),
        arguments: align_path_10().as_object().cloned().unwrap(),
        answers: mcp::Map::new(),
        can_ask: false,
        client: assistant::CLIENT.into(),
    };
    let allow = std::collections::BTreeSet::new();
    assert_eq!(
        s.call_mode(PermissionMode::Ask, &allow, &call),
        PermissionMode::Auto
    );
    let again = Session::resume(&ai, s.chat.clone(), p, scripted, Arc::new(|| {}));
    assert!(!again.apply_all(), "never saved with the chat");
    assert_eq!(
        again.call_mode(PermissionMode::Ask, &allow, &call),
        PermissionMode::Ask
    );
}

/// The sent-data log never holds a key, a header or an Authorization value:
/// the provider's key is planted in a key store in memory and goes out in a
/// header; the log beside the chat (and every file of the settings folder)
/// is searched for it.
#[test]
fn sent_log_has_no_key_or_header() {
    use openstation_app::api::{self, Call, Ctx};
    const KEY: &str = "sk-test-PLANTED";
    let dir = scratch("sentkey");
    let mut ai = own_store(Some(dir.clone()));
    let mut p = ai_core::providers::presets().remove(0).provider;
    p.base_url = "http://127.0.0.1:9".into();
    assert!(matches!(p.auth, ai_core::providers::Auth::StoredKey(_)));
    ai.providers.push(p.clone());
    ai.secrets()
        .set(&ai_core::secrets::key_name(&p.id), KEY)
        .unwrap();
    let scripted = Scripted::ok(vec![turn("The table is 600 mm away.", None)]);
    let t = Recorder::new(scripted);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = Session::new(&ai, p, t.clone(), Arc::new(|| {}));
    s.send(&mut app, "Where is the table?").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    // The key went out, in a header.
    assert!(
        t.headers
            .lock()
            .unwrap()
            .iter()
            .any(|(_, v)| v.contains(KEY)),
        "the planted key reached the transport"
    );
    // THEN the chat's log, beside it, has one line and none of it.
    let chats = dir.join("ai-chats");
    let lines = assistant::sent_log::read(&chats, &s.chat.id);
    assert_eq!(lines.len(), 1);
    let text = std::fs::read_to_string(assistant::sent_log::path(&chats, &s.chat.id)).unwrap();
    let lower = text.to_ascii_lowercase();
    for never in [
        KEY.to_ascii_lowercase().as_str(),
        "x-api-key",
        "authorization",
        "/v1/messages",
    ] {
        assert!(!lower.contains(never), "{never} in {text}");
    }
    let v: Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(v["host"], "127.0.0.1");
    assert_eq!(v["bytes"], t.sizes.lock().unwrap()[0]);
    assert!(
        v["new"][0]["text"]
            .as_str()
            .unwrap()
            .ends_with("Where is the table?")
    );
    // Nowhere in the settings folder.
    let mut stack = vec![dir.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                assert!(
                    !String::from_utf8_lossy(&bytes).contains(KEY),
                    "{} holds the key",
                    path.display()
                );
            }
        }
    }
    // The engine reads the kept log and context without the window.
    let mut settings = openstation_app::settings::Settings::in_memory();
    settings.ai = ai;
    let id = s.chat.id.clone();
    let mut ctx = Ctx {
        app: &mut app,
        settings: Some(&mut settings),
    };
    let sent = api::run(&mut ctx, &Call::new("ai.sent").with("id", &id)).unwrap();
    assert!(
        sent.message.starts_with("1 request(s) sent in chat"),
        "{}",
        sent.message
    );
    assert!(
        sent.rows[0].contains(" bytes, 1 messages, 1 new, "),
        "{}",
        sent.rows[0]
    );
    let jsonl = dir.join("copy.jsonl");
    api::run(
        &mut ctx,
        &Call::new("ai.sent")
            .with("id", &id)
            .with("path", jsonl.to_string_lossy().as_ref()),
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(&jsonl).unwrap().trim(), lines[0]);
    let context = api::run(&mut ctx, &Call::new("ai.context").with("id", &id)).unwrap();
    assert!(
        context.rows.iter().any(|r| r.starts_with("station: ")),
        "{:?}",
        context.rows
    );
    assert!(
        context
            .rows
            .last()
            .unwrap()
            .contains("counted 1000 input tokens"),
        "{:?}",
        context.rows
    );
    for (line, says) in [
        ("ai.sent", "needs id="),
        ("ai.context", "needs id="),
        ("ai.sent id=chat-nope", "there is no chat"),
        ("ai.context id=chat-nope", "there is no chat"),
    ] {
        let e = api::run(&mut ctx, &Call::parse(line).unwrap()).unwrap_err();
        assert!(e.message.contains(says), "{line}: {}", e.message);
    }
    // Deleting the chat deletes its log.
    api::run(&mut ctx, &Call::new("ai.chat.delete").with("id", &id)).unwrap();
    assert!(!assistant::sent_log::path(&chats, &id).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M8-02, `@module:Name` (U6), in the window with an opened backup and
/// with the demo station: the module's RAPID goes with the words as an
/// `<about>` block, `ai.context` counts it among the attachments, and a
/// module that does not exist is said in its block (the request still goes).
#[test]
fn module_mention_attaches_the_module_text() {
    let dir = scratch("module");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [true, false] {
        let scripted = Scripted::ok(vec![turn("It looks fine.", None)]);
        let mut h = ask_window(scripted.clone(), with_backup.then_some(backup.as_path()));
        let names = assistant::modules::names(&h.app.automation.state);
        let name = names.first().cloned().unwrap();
        // WHEN the user asks about one module and one that does not exist.
        h.run(&format!(
            "ai.ask text=\"check @module:{name} and @module:Nope, please\""
        ))
        .unwrap();
        settle(&mut h);
        // THEN the first request's message holds the module's text and the
        // missing one's reason.
        let seen = scripted.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1, "backup open: {with_backup}");
        let first = message_text(&seen[0]["messages"][0]);
        let open = format!("<about name=\"module:{name}\">\n");
        let at = first
            .find(&open)
            .unwrap_or_else(|| panic!("no block for {name} in {first}"));
        let block = &first[at..];
        assert!(
            block.contains(&format!("MODULE {name}")),
            "backup open: {with_backup}; {block}"
        );
        let missing = if with_backup {
            "<about name=\"module:Nope\">\nnot found: the backup has no module Nope\n</about>"
        } else {
            "<about name=\"module:Nope\">\nnot found: the station's program is the module"
        };
        assert!(first.contains(missing), "{first}");
        assert!(first.contains("<station>"), "the station still comes first");
        // `ai.context` counts the module among the attachments.
        let context = h.run("ai.context").unwrap();
        let tokens = |head: &str| -> u64 {
            context
                .rows
                .iter()
                .find_map(|r| r.strip_prefix(head))
                .and_then(|r| r.split_whitespace().next())
                .and_then(|n| n.parse().ok())
                .unwrap_or_else(|| panic!("no {head} in {:?}", context.rows))
        };
        let module_chars = block
            .find("</about>")
            .map_or(block.len(), |e| e + "</about>".len());
        assert!(
            tokens("attachments: ") >= (module_chars as u64) / 4,
            "{:?}",
            context.rows
        );
        assert!(tokens("station: ") > 0, "{:?}", context.rows);
        assert!(context.message.starts_with("the context holds about "));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- SC-M8-02: models lists, the model and effort of a chat, cheaper
// summaries (M8-2a10) ------------------------------------------------------

/// A provider at a local address with a models endpoint: a `GET` of
/// `/v1/models` is answered with the next page of `pages` (status 200),
/// every other request with the next of `turns`; each request is kept
/// (method, address, headers, body).
struct ModelsEndpoint {
    pages: Mutex<Vec<String>>,
    turns: Mutex<Vec<String>>,
    seen: Mutex<Vec<HttpRequest>>,
}

impl ModelsEndpoint {
    fn new(pages: Vec<String>, turns: Vec<String>) -> Arc<Self> {
        Arc::new(Self {
            pages: Mutex::new(pages),
            turns: Mutex::new(turns),
            seen: Mutex::new(Vec::new()),
        })
    }

    fn gets(&self) -> Vec<HttpRequest> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.method == "GET")
            .cloned()
            .collect()
    }

    fn posts(&self) -> Vec<Value> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.method == "POST")
            .map(|r| serde_json::from_slice(&r.body).unwrap())
            .collect()
    }
}

impl Transport for ModelsEndpoint {
    fn send(
        &self,
        req: &HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        _: &AtomicBool,
    ) -> Result<HttpHead, HttpError> {
        self.seen.lock().unwrap().push(req.clone());
        let body = if req.method == "GET" && req.url.contains("/v1/models") {
            self.pages.lock().unwrap().remove(0)
        } else {
            self.turns.lock().unwrap().remove(0)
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

/// SC-M8-02, the models of a provider in the window: `ai.models
/// refresh=true` reads Anthropic's models endpoint page by page off the
/// window's thread (refused, and nothing sent, while the assistant is off);
/// `ai.models` lists what it said; the model picked (`ai.model`) and its
/// effort take over in the open chat from the next request on, and the
/// chat's context window is the one the provider reported, before the
/// price table's.
#[test]
fn models_refresh_from_a_scripted_endpoint() {
    use openstation_app::i18n::{WorkText as W, fill, tw};
    // Two pages in the documented shape (fact 19 of the M8 stage 2 brief;
    // constructed, not captured): the first says there is more after its
    // last id. The window given for claude-opus-5-5 differs from the price
    // table's on purpose, so that the test sees which one counts.
    let page1 = json!({
        "data": [
            {"type": "model", "id": "claude-opus-5-5", "max_input_tokens": 400_000,
             "max_tokens": 128_000,
             "capabilities": {"image_input": {"supported": true},
                "effort": {"supported": true, "low": {"supported": true},
                    "medium": {"supported": true}, "high": {"supported": true},
                    "xhigh": {"supported": false}, "max": {"supported": false}}}},
            {"type": "model", "id": "claude-test-b", "max_input_tokens": 200_000,
             "max_tokens": 64_000}
        ],
        "has_more": true, "first_id": "claude-opus-5-5", "last_id": "claude-test-b"
    })
    .to_string();
    let page2 = json!({"data": [{"type": "model", "id": "claude-test-c"}],
        "has_more": false, "last_id": "claude-test-c"})
    .to_string();
    let t = ModelsEndpoint::new(
        vec![page1, page2],
        vec![turn("Hello.", None), turn("Again.", None)],
    );
    let mut h =
        openstation_app::ui::testkit::Headless::new(openstation_app::ui::Startup::default());
    h.use_assistant_transport(t.clone());
    h.frames(2);
    h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9 auth=none")
        .unwrap();
    // GIVEN no list read yet: said so.
    let r = h.run("ai.models").unwrap();
    assert!(
        r.message.starts_with("no list of anthropic's models"),
        "{}",
        r.message
    );
    // WHEN the assistant is off: refused, nothing sent.
    assert_eq!(
        h.run("ai.models refresh=true").unwrap_err().message,
        tw(W::AiOff)
    );
    assert!(t.seen.lock().unwrap().is_empty());
    // WHEN it is on and the list is read: the window answers at once and
    // the list comes in the background.
    h.run("ai.enable").unwrap();
    let r = h.run("ai.models refresh=true").unwrap();
    assert_eq!(r.message, fill(tw(W::AiModelsReading), &["anthropic"]));
    let done = fill(tw(W::AiModelsRead), &["anthropic", "3"]);
    let mut frames = 0;
    while h.status() != done && frames < 2000 {
        h.frames(1);
        frames += 1;
    }
    assert_eq!(h.status(), done);
    // THEN both pages were asked for, as Anthropic documents it.
    let gets = t.gets();
    assert_eq!(gets.len(), 2);
    assert_eq!(gets[0].url, "http://127.0.0.1:9/v1/models?limit=1000");
    assert_eq!(
        gets[1].url,
        "http://127.0.0.1:9/v1/models?limit=1000&after_id=claude-test-b"
    );
    for g in &gets {
        assert!(g.body.is_empty());
        assert!(
            g.headers
                .iter()
                .any(|(k, v)| k == "anthropic-version"
                    && v == ai_core::providers::anthropic::VERSION)
        );
    }
    // AND `ai.models` lists what the provider said.
    let r = h.run("ai.models").unwrap();
    assert!(
        r.message.starts_with("anthropic: 3 models, read "),
        "{}",
        r.message
    );
    assert_eq!(
        r.rows[0],
        "claude-opus-5-5 (in use): context 400000, output 128000, effort low medium high, pictures yes"
    );
    assert_eq!(r.rows[1], "claude-test-b: context 200000, output 64000");
    assert_eq!(r.rows[2], "claude-test-c");
    // WHEN an effort is picked and the user asks: the chat's request takes
    // it, and its context window is the reported one.
    h.run("ai.model effort=high").unwrap();
    h.run("ai.ask text=hello").unwrap();
    settle(&mut h);
    let posts = t.posts();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["model"], "claude-opus-5-5");
    assert_eq!(posts[0]["output_config"]["effort"], "high");
    let context = h.run("ai.context").unwrap();
    assert!(
        context
            .rows
            .iter()
            .any(|r| r == "window: 400000 tokens (claude-opus-5-5)"),
        "{:?}",
        context.rows
    );
    // The header shows the model row and the effort control.
    let texts = h.texts();
    assert!(texts.iter().any(|x| x == tw(W::AssistModel)), "{texts:#?}");
    assert!(texts.iter().any(|x| x == tw(W::AssistEffort)), "{texts:#?}");
    // WHEN the effort and the model change while the chat is open: the
    // next request of the same chat goes with them.
    h.run("ai.model model=claude-test-b effort=low").unwrap();
    h.run("ai.ask text=again").unwrap();
    settle(&mut h);
    let posts = t.posts();
    assert_eq!(posts.len(), 2);
    assert_eq!(posts[1]["model"], "claude-test-b");
    assert_eq!(
        posts[1]["messages"].as_array().unwrap().len(),
        3,
        "the same chat"
    );
    let context = h.run("ai.context").unwrap();
    assert!(
        context
            .rows
            .iter()
            .any(|r| r == "window: 200000 tokens (claude-test-b)"),
        "{:?}",
        context.rows
    );
    // AND effort=default takes the model's own back.
    let r = h.run("ai.model effort=default").unwrap();
    assert!(!r.message.contains("effort"), "{}", r.message);
}

/// A summary goes to the cheaper model set with `ai.budget summary=`: a
/// model of the chat's provider, or a model of another provider (its own
/// wire format and address), billed at that model; when the summary's
/// provider is gone, the chat's own model summarizes and the transcript
/// says why.
#[test]
fn summary_uses_the_cheaper_model() {
    let (mut ai, p, openai) = with_fallback();
    let mut p = p;
    p.fallbacks = Vec::new();
    ai.providers[0] = p.clone();
    // The summary model's answer names it (Anthropic's `message_start`).
    let summary_turn = |text: &str| {
        let mut s = stream_start("claude-haiku-5-5");
        s.push_str(&text_block(0, text));
        s.push_str(&stream_end(&json!({"stop_reason": "end_turn"})));
        s
    };
    let t = Scripted::ok(vec![
        turn("The station has a robot.", None),
        summary_turn("Goal: look at the station."),
        turn("Fine.", None),
        turn_responses("Goal: still the station.", &[]),
        turn("Fine again.", None),
        turn("Goal: the station, once more.", None),
    ]);
    // GIVEN `ai.budget summary=claude-haiku-5-5` (a model of the chat's
    // provider).
    ai.summary = assistant::models::parse_summary("claude-haiku-5-5", &ai.providers);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &p, &t);
    s.send(&mut app, "What is in this station?").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    // WHEN the chat is summarized.
    s.compact(None).unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    {
        let seen = t.seen.lock().unwrap();
        // THEN the chat's request named its own model, the summary the
        // cheaper one, at a low effort, on the same provider.
        assert_eq!(seen[0]["model"], p.model.as_str());
        assert_eq!(seen[1]["model"], "claude-haiku-5-5");
        assert_eq!(seen[1]["output_config"]["effort"], "low");
        assert!(seen[1].get("tools").is_none());
    }
    assert!(urls(&t)[1].ends_with("/v1/messages"));
    // AND the summary is billed at the model that wrote it.
    assert_eq!(
        s.ledger().entries().last().map(|e| e.model.as_str()),
        Some("claude-haiku-5-5")
    );
    // GIVEN a model of another provider (`openai:gpt-mini`).
    ai.summary = assistant::models::parse_summary("openai:gpt-mini", &ai.providers);
    s.retune(&ai);
    s.send(&mut app, "And now?").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    s.compact(None).unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    {
        let seen = t.seen.lock().unwrap();
        // THEN it goes to that provider's address in its own format.
        assert_eq!(seen[2]["model"], p.model.as_str());
        assert_eq!(seen[3]["model"], "gpt-mini");
    }
    let u = urls(&t);
    assert!(u[3].ends_with("/responses"), "{u:?}");
    assert!(
        u[3].starts_with(openai.base_url.trim_end_matches('/')),
        "{u:?}"
    );
    // GIVEN a summary model whose provider is gone.
    ai.summary = Some(ai_core::providers::FallbackTarget {
        provider: Some("removed".into()),
        model: "m".into(),
    });
    s.retune(&ai);
    s.send(&mut app, "Once more.").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    s.compact(None).unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    // THEN the chat's own model summarizes, and the transcript says why.
    assert_eq!(t.seen.lock().unwrap()[5]["model"], p.model.as_str());
    assert!(
        notices(&s)
            .iter()
            .any(|n| n.contains("summary model m (removed) is not used")),
        "{:?}",
        notices(&s)
    );
    // AND the setting round-trips through ai.json's text.
    let mut set = ai.clone();
    set.summary = assistant::models::parse_summary("openai:gpt-mini", &set.providers);
    let back = AiSettings::from_json(&set.to_json());
    assert_eq!(back.summary, set.summary);
    let mut none = ai.clone();
    none.summary = None;
    assert!(none.to_json().get("summary").is_none());
    assert_eq!(AiSettings::from_json(&none.to_json()).summary, None);
}

/// A summary model the provider's list names with no effort levels is
/// asked with none; when the provider refuses the summary model's request,
/// the chat's own model writes the summary (once, at a low effort) and the
/// transcript says why. A summary model named without a provider goes to
/// the chat's own provider.
#[test]
fn a_refused_summary_model_hands_the_summary_to_the_chats_model() {
    use ai_core::providers::ReportedModel;
    let (mut ai, p) = setup();
    // GIVEN a list that reports effort levels for the chat's model and
    // none for the summary model.
    ai.keep_models(
        &p.id,
        assistant::models::ModelList {
            read_at: 1,
            models: vec![
                ReportedModel {
                    id: p.model.clone(),
                    effort: vec!["low".into(), "high".into()],
                    ..ReportedModel::default()
                },
                ReportedModel {
                    id: "claude-haiku-5-5".into(),
                    ..ReportedModel::default()
                },
            ],
        },
    )
    .unwrap();
    ai.summary = assistant::models::parse_summary("claude-haiku-5-5", &ai.providers);
    let refused = (
        400,
        Vec::new(),
        r#"{"type":"error","error":{"type":"invalid_request_error","message":"not taken"}}"#
            .to_owned(),
    );
    let t = Scripted::new(vec![
        answer(turn("The station has a robot.", None)),
        refused,
        answer(turn("Goal: look at the station.", None)),
    ]);
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = session(&ai, &p, &t);
    s.send(&mut app, "What is in this station?").unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    // WHEN the chat is summarized.
    s.compact(None).unwrap();
    assert!(matches!(until_still(&mut s), Step::Finished));
    let seen = t.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3, "{seen:#?}");
    // THEN the summary model was asked with no effort.
    assert_eq!(seen[1]["model"], "claude-haiku-5-5");
    assert!(seen[1].get("output_config").is_none(), "{:#?}", seen[1]);
    // AND after its refusal the chat's own model, at a low effort.
    assert_eq!(seen[2]["model"], p.model.as_str());
    assert_eq!(seen[2]["output_config"]["effort"], "low");
    assert!(
        urls(&t)
            .iter()
            .all(|u| u.starts_with("http://127.0.0.1:9/"))
    );
    assert!(
        notices(&s).iter().any(|n| n.starts_with(
            "the summary model claude-haiku-5-5 (the chat's provider) could not write the summary"
        )),
        "{:?}",
        notices(&s)
    );
    // AND the summary took the history's place, as any summary does.
    assert!(
        s.chat.history.iter().any(|m| m
            .parts
            .iter()
            .any(|x| matches!(x, Part::Text(t) if t.contains("Goal: look at the station.")))),
        "{:#?}",
        s.chat.history
    );
}

/// The `--demo-menu aiproviders` scene: Preferences shows the first
/// provider's Models section open, with its list read (the scene's
/// endpoint answers with the Claude rows of the price table), the model in
/// use marked, the summary model's field and the price table.
#[test]
fn the_providers_scene_shows_the_models_section() {
    use openstation_app::i18n::{WorkText as W, fill, tw};
    let mut h = openstation_app::ui::testkit::Headless::new(openstation_app::ui::Startup {
        demo_menu: Some("aiproviders".to_owned()),
        ..openstation_app::ui::Startup::default()
    });
    // Tall enough for Preferences to show the whole AI section.
    h.set_size(eframe::egui::vec2(1400.0, 4000.0));
    h.frames(6);
    let texts = h.texts();
    let claude = ai_core::usage::PriceTable::default()
        .entries()
        .iter()
        .filter(|m| m.id.starts_with("claude-"))
        .count();
    let head = fill(tw(W::AiPrefModelsRead), &[&claude.to_string(), ""]);
    let opened = fill(tw(W::AiPrefModels), &[&head]);
    let prefix = opened.trim_end_matches(')');
    assert!(
        texts.iter().any(|t| t.starts_with(prefix)),
        "{prefix:?} not in {texts:#?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t == "claude-opus-5-5 (in use): context 1000000, output 128000"),
        "{texts:#?}"
    );
    for want in [
        tw(W::AiPrefModelsRefresh),
        tw(W::AiPrefSummary),
        tw(W::AiPrefCatalogue),
    ] {
        assert!(texts.iter().any(|t| t == want), "{want:?} not drawn");
    }
}

/// `ai.budget summary=` and `ai.models` without a window: the summary model
/// is kept (and cleared again), `ai.models` lists from the kept file, and a
/// reading is refused while the assistant is off.
#[test]
fn summary_and_models_commands_without_a_window() {
    use openstation_app::api::{self, Call, Ctx};
    let mut app = AppAutomation::new(AppState::demo());
    let mut settings = openstation_app::settings::Settings::in_memory();
    let mut run = |line: &str| {
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
    };
    run("ai.provider.add preset=anthropic url=http://127.0.0.1:9 auth=none").unwrap();
    run("ai.provider.add preset=openai url=http://127.0.0.1:9/v1 auth=none").unwrap();
    let r = run("ai.budget summary=openai:gpt-mini").unwrap();
    assert_eq!(r.message, "summaries by gpt-mini (openai)");
    assert!(
        r.rows.iter().any(|x| x == "summaries by gpt-mini (openai)"),
        "{:?}",
        r.rows
    );
    let r = run("ai.budget summary=claude-haiku-5-5").unwrap();
    assert!(
        r.rows
            .iter()
            .any(|x| x == "summaries by claude-haiku-5-5 (the chat's provider)"),
        "{:?}",
        r.rows
    );
    assert!(
        !r.message.contains("not a provider set up"),
        "{}",
        r.message
    );
    // A misspelt provider is a model name of the chat's provider, and the
    // answer says so.
    let r = run("ai.budget summary=opnai:gpt-mini").unwrap();
    let note = "opnai is not a provider set up: opnai:gpt-mini goes to anthropic as a model name (provider:model names another provider)";
    assert!(r.rows.iter().any(|x| x == note), "{:?}", r.rows);
    assert!(r.message.ends_with(note), "{}", r.message);
    let r = run("ai.budget summary=none").unwrap();
    assert!(
        r.rows
            .iter()
            .any(|x| x == "summaries by the chat's own model"),
        "{:?}",
        r.rows
    );
    let r = run("ai.models provider=openai").unwrap();
    assert!(
        r.message.starts_with("no list of openai's models"),
        "{}",
        r.message
    );
    assert!(run("ai.models provider=nobody").is_err());
    assert_eq!(
        run("ai.models refresh=true").unwrap_err().message,
        openstation_app::i18n::tw(openstation_app::i18n::WorkText::AiOff)
    );
}
