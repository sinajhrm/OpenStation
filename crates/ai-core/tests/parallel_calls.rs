//! Parallel tool calls on the OpenAI Responses, OpenAI Chat Completions and
//! Google Gemini wire formats (Anthropic's are tested in the app's SC-M8-02
//! suite): two calls in one turn come out of the decoder as two calls, in
//! their order, with their ids and arguments, and go back to the provider
//! with their results in the provider's own form.
//!
//! The streams in `fixtures/` are constructed from the providers' documented
//! event shapes, not captured from a live provider: none of the providers
//! shows a stream with two calls (brief M8-2a1, A3 to A5). Each file names
//! its source in its header comment.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::chat::{ChatRequest, Event, Message, Part, Role, Stop, ToolSpec, Turn, Usage};
use ai_core::providers::{self, Kind, Provider};
use ai_core::sse;
use serde_json::{Value, json};

const RESPONSES: &str = include_str!("fixtures/responses_two_calls.sse");
const CHAT: &str = include_str!("fixtures/chat_two_calls.sse");
const CHAT_NO_INDEX: &str = include_str!("fixtures/chat_two_calls_no_index.sse");
const CHAT_OLLAMA: &str = include_str!("fixtures/chat_ollama_index_in_function.sse");
const GEMINI_ONE_CHUNK: &str = include_str!("fixtures/gemini_two_calls_one_chunk.sse");
const GEMINI_TWO_CHUNKS: &str = include_str!("fixtures/gemini_two_calls_two_chunks.sse");

/// The ready-made provider of this wire format.
fn provider(kind: Kind) -> Provider {
    providers::presets()
        .into_iter()
        .map(|p| p.provider)
        .find(|p| p.kind == kind)
        .unwrap()
}

/// The events of a stream, fed in small pieces split anywhere.
fn events_of(stream: &str) -> Vec<sse::Event> {
    let mut parser = sse::Parser::new();
    let mut all = Vec::new();
    for piece in stream.as_bytes().chunks(7) {
        all.extend(parser.feed(piece));
    }
    all.extend(parser.finish());
    all
}

/// What the provider's decoder makes of these events.
fn decode_events(p: &Provider, events: &[sse::Event]) -> (Vec<Event>, Turn) {
    let mut d = providers::decoder(p);
    let mut out = Vec::new();
    for e in events {
        d.on_event(e, &mut out).unwrap();
    }
    (out, d.finish().unwrap())
}

fn decode(p: &Provider, stream: &str) -> (Vec<Event>, Turn) {
    decode_events(p, &events_of(stream))
}

/// The tool calls announced while streaming: (id, name).
fn announced(events: &[Event]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::ToolCall { id, name } => Some((id.clone(), name.clone())),
            _ => None,
        })
        .collect()
}

/// The tool calls of a finished turn: (id, name, arguments).
fn calls(t: &Turn) -> Vec<(String, String, Value)> {
    t.message
        .tool_calls()
        .map(|(id, name, input)| (id.to_owned(), name.to_owned(), input.clone()))
        .collect()
}

fn find_and_describe(id_a: &str, id_b: &str) -> Vec<(String, String, Value)> {
    vec![
        (id_a.into(), "find".into(), json!({"text": "the table"})),
        (id_b.into(), "describe".into(), json!({"name": "Path_10"})),
    ]
}

/// The results of a turn's calls, in one user message in call order.
fn results(t: &Turn) -> Message {
    Message {
        role: Role::User,
        parts: t
            .message
            .tool_calls()
            .map(|(id, name, _)| Part::ToolResult {
                id: id.to_owned(),
                name: name.to_owned(),
                parts: vec![Part::Text(format!("result of {name}"))],
                is_error: false,
            })
            .collect(),
        native: None,
    }
}

/// The body of the next request: the question, the turn, its results.
fn replay(p: &Provider, t: &Turn) -> Value {
    let msgs = vec![
        Message::user("Find the table and describe Path_10."),
        t.message.clone(),
        results(t),
    ];
    let tools = ["find", "describe"].map(|n| ToolSpec {
        name: n.to_owned(),
        description: format!("The {n} tool."),
        schema: json!({"type": "object"}),
        deferred: false,
    });
    let r = providers::request(
        p,
        &ChatRequest {
            model: &p.model,
            system: "sys",
            messages: &msgs,
            tools: &tools,
            max_output: 4096,
            effort: None,
        },
    );
    serde_json::from_slice(&r.body).unwrap()
}

#[test]
fn responses_two_calls_keep_order_and_ids() {
    let p = provider(Kind::OpenAiResponses);
    let (events, t) = decode(&p, RESPONSES);
    assert_eq!(
        announced(&events),
        [
            ("call_a".to_owned(), "find".to_owned()),
            ("call_b".to_owned(), "describe".to_owned())
        ]
    );
    assert_eq!(t.stop, Stop::ToolUse);
    assert_eq!(calls(&t), find_and_describe("call_a", "call_b"));
    assert_eq!(
        t.usage,
        Usage {
            input: 400,
            cache_read: 800,
            cache_write: 0,
            output: 60
        }
    );

    // The same turn when `response.completed` carries no output and the
    // items finish in the other order: `output_index` decides the order.
    let mut evs = events_of(RESPONSES);
    for e in &mut evs {
        let mut v: Value = serde_json::from_str(&e.data).unwrap();
        if v["type"] == "response.completed" {
            v["response"]["output"] = json!([]);
            e.data = v.to_string();
        }
    }
    let done = |e: &sse::Event, i: u64| {
        let v: Value = serde_json::from_str(&e.data).unwrap();
        v["type"] == "response.output_item.done" && v["output_index"] == i
    };
    let a = evs.iter().position(|e| done(e, 0)).unwrap();
    let b = evs.iter().position(|e| done(e, 1)).unwrap();
    evs.swap(a, b);
    let (_, t2) = decode_events(&p, &evs);
    assert_eq!(calls(&t2), find_and_describe("call_a", "call_b"));

    // Replay: both calls as they came, then both results by `call_id`, in
    // call order ("If you continue the conversation, return a result for
    // each call.", OpenAI's function-calling guide).
    let b = replay(&p, &t);
    let input = b["input"].as_array().unwrap();
    let shape: Vec<String> = input
        .iter()
        .map(|i| {
            i["type"]
                .as_str()
                .or_else(|| i["role"].as_str())
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        shape,
        [
            "user",
            "function_call",
            "function_call",
            "function_call_output",
            "function_call_output"
        ]
    );
    assert_eq!(input[1]["call_id"], "call_a");
    assert_eq!(input[2]["call_id"], "call_b");
    assert_eq!(input[1]["id"], "fc_a", "the item goes back as it came");
    assert_eq!(input[3]["call_id"], "call_a");
    assert_eq!(input[4]["call_id"], "call_b");
    assert_eq!(input[4]["output"][0]["text"], "result of describe");
    assert_eq!(b["parallel_tool_calls"], true);
}

#[test]
fn chat_two_calls_joined_by_index() {
    let p = provider(Kind::OpenAiChat);
    let (events, t) = decode(&p, CHAT);
    assert_eq!(
        announced(&events),
        [
            ("call_a".to_owned(), "find".to_owned()),
            ("call_b".to_owned(), "describe".to_owned())
        ]
    );
    assert_eq!(t.stop, Stop::ToolUse);
    assert_eq!(calls(&t), find_and_describe("call_a", "call_b"));
    assert_eq!(
        t.usage,
        Usage {
            input: 400,
            cache_read: 500,
            cache_write: 0,
            output: 30
        }
    );
    // Replay: one assistant message with both calls, then one tool message
    // per call, in call order.
    let b = replay(&p, &t);
    let m = b["messages"].as_array().unwrap();
    let roles: Vec<&str> = m.iter().map(|x| x["role"].as_str().unwrap()).collect();
    assert_eq!(roles, ["system", "user", "assistant", "tool", "tool"]);
    let sent = &m[2]["tool_calls"];
    assert_eq!(sent[0]["id"], "call_a");
    assert_eq!(sent[0]["function"]["name"], "find");
    assert_eq!(sent[0]["function"]["arguments"], "{\"text\":\"the table\"}");
    assert_eq!(sent[1]["id"], "call_b");
    assert_eq!(sent[1]["function"]["arguments"], "{\"name\":\"Path_10\"}");
    assert_eq!(m[3]["tool_call_id"], "call_a");
    assert_eq!(m[4]["tool_call_id"], "call_b");
    assert_eq!(m[4]["content"], "result of describe");
}

#[test]
fn chat_calls_without_index_are_not_merged() {
    let p = provider(Kind::OpenAiChat);
    let (events, t) = decode(&p, CHAT_NO_INDEX);
    assert_eq!(
        announced(&events),
        [
            ("call_a".to_owned(), "find".to_owned()),
            ("call_b".to_owned(), "describe".to_owned())
        ]
    );
    assert_eq!(calls(&t), find_and_describe("call_a", "call_b"));
    assert_eq!(t.stop, Stop::ToolUse);
}

#[test]
fn chat_index_inside_function_and_object_arguments() {
    let p = provider(Kind::OpenAiChat);
    let (events, t) = decode(&p, CHAT_OLLAMA);
    let names: Vec<String> = announced(&events).into_iter().map(|(_, n)| n).collect();
    assert_eq!(names, ["find", "describe"]);
    let got = calls(&t);
    assert_eq!(got.len(), 2, "{got:?}");
    let (id_a, id_b) = (got[0].0.clone(), got[1].0.clone());
    assert!(
        !id_a.is_empty() && !id_b.is_empty() && id_a != id_b,
        "calls sent without an id get one each: {got:?}"
    );
    assert_eq!(got, find_and_describe(&id_a, &id_b));
}

#[test]
fn chat_repeated_full_name_is_not_doubled() {
    // A server that repeats the call's id and its whole name in every
    // piece, and a second call whose name really comes in two pieces.
    let chunk = |call: Value| {
        format!(
            "data: {}\n\n",
            json!({"choices": [{"index": 0, "delta": {"tool_calls": [call]}, "finish_reason": null}]})
        )
    };
    let mut stream = String::new();
    for args in ["", "{\"text\":", "\"the table\"}"] {
        stream.push_str(&chunk(
            json!({"index": 0, "id": "call_a", "type": "function",
            "function": {"name": "find", "arguments": args}}),
        ));
    }
    stream.push_str(&chunk(
        json!({"index": 1, "id": "call_b", "type": "function",
        "function": {"name": "target", "arguments": ""}}),
    ));
    stream.push_str(&chunk(
        json!({"index": 1, "function": {"name": "_create", "arguments": "{}"}}),
    ));
    stream.push_str(
        "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\ndata: [DONE]\n\n",
    );
    let (events, t) = decode(&provider(Kind::OpenAiChat), &stream);
    assert_eq!(
        calls(&t),
        [
            (
                "call_a".to_owned(),
                "find".to_owned(),
                json!({"text": "the table"})
            ),
            ("call_b".to_owned(), "target_create".to_owned(), json!({}))
        ]
    );
    assert_eq!(announced(&events).len(), 2, "each call announced once");
}

/// The parts of a Gemini fixture's `functionCall`s as the stream sent them.
fn gemini_sent_parts(stream: &str) -> Vec<Value> {
    events_of(stream)
        .iter()
        .flat_map(|e| {
            let v: Value = serde_json::from_str(&e.data).unwrap();
            v["candidates"][0]["content"]["parts"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        })
        .collect()
}

#[test]
fn gemini_two_calls_one_chunk_signature_on_first_only() {
    let p = provider(Kind::Gemini);
    let (events, t) = decode(&p, GEMINI_ONE_CHUNK);
    let names: Vec<String> = announced(&events).into_iter().map(|(_, n)| n).collect();
    assert_eq!(names, ["find", "describe"]);
    assert_eq!(t.stop, Stop::ToolUse);
    // Calls sent without an id get OpenStation's own, one each.
    assert_eq!(calls(&t), find_and_describe("gemini_1", "gemini_2"));
    assert_eq!(
        t.usage,
        Usage {
            input: 400,
            cache_read: 300,
            cache_write: 0,
            output: 25
        }
    );
    // The model's turn is kept exactly as sent: the signature stays on the
    // first call and the second gets none.
    let native = &t.message.native.as_ref().unwrap().value;
    let parts = native["parts"].as_array().unwrap();
    assert_eq!(parts, &gemini_sent_parts(GEMINI_ONE_CHUNK));
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0]["thoughtSignature"], "U2lnbmF0dXJlX0E=");
    assert!(parts[1].get("thoughtSignature").is_none());
}

#[test]
fn gemini_two_calls_two_chunks() {
    let p = provider(Kind::Gemini);
    let (events, t) = decode(&p, GEMINI_TWO_CHUNKS);
    assert_eq!(announced(&events).len(), 2);
    assert_eq!(t.stop, Stop::ToolUse);
    assert_eq!(calls(&t), find_and_describe("gemini_1", "gemini_2"));
    let parts = t.message.native.as_ref().unwrap().value["parts"].clone();
    assert_eq!(parts, json!(gemini_sent_parts(GEMINI_TWO_CHUNKS)));
    assert!(parts[1].get("thoughtSignature").is_none());
    // The same turn as when both parts come in one chunk.
    let (_, one) = decode(&p, GEMINI_ONE_CHUNK);
    assert_eq!(t.message, one.message);
    assert_eq!(t.usage, one.usage);
}

#[test]
fn gemini_replay_order_is_calls_then_responses() {
    // "the user response expected is "FC1+ signature, FC2, FR1, FR2""; FC1,
    // FR1, FC2, FR2 is refused (Gemini's thought signatures page).
    let p = provider(Kind::Gemini);
    let (_, t) = decode(&p, GEMINI_ONE_CHUNK);
    let b = replay(&p, &t);
    let contents = b["contents"].as_array().unwrap();
    let roles: Vec<&str> = contents
        .iter()
        .map(|c| c["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["user", "model", "user"]);
    assert_eq!(
        contents[1],
        t.message.native.as_ref().unwrap().value,
        "the model's turn as received"
    );
    let answers = contents[2]["parts"].as_array().unwrap();
    assert_eq!(answers.len(), 2, "both responses in one content");
    let names: Vec<&str> = answers
        .iter()
        .map(|a| a["functionResponse"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["find", "describe"], "in call order");
    assert_eq!(
        answers[1]["functionResponse"]["response"]["result"],
        "result of describe"
    );
    assert!(
        answers
            .iter()
            .all(|a| a["functionResponse"].get("id").is_none()),
        "OpenStation's own ids are not sent"
    );
}
