//! Anthropic Messages (`POST /v1/messages`, `anthropic-version:
//! 2026-10-21`), streamed. Verified against Anthropic's API reference
//! (decisions.md, M8 stage 2):
//!
//! - the system prompt as one text block and the whole request cached by
//!   the top-level `cache_control` (the prefix grows, the history is
//!   append-only);
//! - adaptive thinking with summarized display and `output_config.effort`
//!   on the models that take them (Claude 4.6 and later); no sampling
//!   parameters (that API version refuses them) and no forced
//!   `tool_choice` (current models refuse it);
//! - tools with `eager_input_streaming` (their arguments are checked by
//!   OpenStation's engine before anything runs);
//! - server-side refusal fallbacks (`fallbacks: "default"`) on the models
//!   that take them, on Anthropic's own API;
//! - an assistant turn replayed exactly as streamed (thinking blocks with
//!   their signatures) to the same model.

use super::{Decoder, Provider, WireError};
use crate::chat::{ChatRequest, Event, Message, Native, Part, Role, Stop, Turn, Usage};
use crate::http::HttpRequest;
use crate::sse;
use serde_json::{Map, Value, json};

/// The API version sent.
pub const VERSION: &str = "2026-10-21";

/// The model takes adaptive thinking and effort (Claude 4.6 and later).
#[must_use]
pub fn adaptive(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    [
        "claude-fable",
        "claude-mythos",
        "claude-opus-5",
        "claude-sonnet-5",
        "claude-haiku-5",
    ]
    .iter()
    .any(|p| m.starts_with(p))
        || [
            "claude-opus-4-6",
            "claude-opus-4-7",
            "claude-opus-4-8",
            "claude-sonnet-4-6",
        ]
        .iter()
        .any(|p| m.starts_with(p))
}

/// The model takes server-side refusal fallbacks (`fallbacks: "default"`).
fn fallbacks(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    [
        "claude-fable-5-2",
        "claude-fable-5-1",
        "claude-opus-5-5",
        "claude-opus-5",
        "claude-sonnet-5-5",
    ]
    .iter()
    .any(|p| m == *p)
}

fn user_part(p: &Part) -> Option<Value> {
    match p {
        Part::Text(t) if !t.is_empty() => Some(json!({"type": "text", "text": t})),
        Part::Image { media_type, data } => Some(json!({
            "type": "image",
            "source": {"type": "base64", "media_type": media_type, "data": data}
        })),
        Part::ToolResult {
            id,
            parts,
            is_error,
            ..
        } => {
            let content: Vec<Value> = parts.iter().filter_map(user_part).collect();
            Some(json!({
                "type": "tool_result",
                "tool_use_id": id,
                "content": if content.is_empty() { vec![json!({"type": "text", "text": "(no output)"})] } else { content },
                "is_error": is_error,
            }))
        }
        _ => None,
    }
}

fn message(m: &Message, model: &str) -> Value {
    match m.role {
        Role::User => {
            // Tool results come first in their message.
            let mut parts: Vec<&Part> = m.parts.iter().collect();
            parts.sort_by_key(|p| !matches!(p, Part::ToolResult { .. }));
            json!({"role": "user", "content": parts.into_iter().filter_map(user_part).collect::<Vec<_>>()})
        }
        Role::Assistant => {
            if let Some(n) = &m.native
                && n.kind == super::Kind::Anthropic
                && n.model == model
            {
                return json!({"role": "assistant", "content": n.value});
            }
            let content: Vec<Value> = m
                .parts
                .iter()
                .filter_map(|p| match p {
                    Part::Text(t) if !t.is_empty() => Some(json!({"type": "text", "text": t})),
                    Part::ToolCall { id, name, input } => {
                        Some(json!({"type": "tool_use", "id": id, "name": name, "input": input}))
                    }
                    _ => None,
                })
                .collect();
            json!({"role": "assistant", "content": content})
        }
    }
}

/// The request.
#[must_use]
pub fn request(p: &Provider, req: &ChatRequest<'_>) -> HttpRequest {
    let mut body = json!({
        "model": req.model,
        "max_tokens": req.max_output,
        "stream": true,
        "messages": req.messages.iter().map(|m| message(m, req.model)).collect::<Vec<_>>(),
        "cache_control": {"type": "ephemeral"},
    });
    if !req.system.is_empty() {
        body["system"] = json!([{"type": "text", "text": req.system}]);
    }
    if !req.tools.is_empty() {
        body["tools"] = json!(
            req.tools
                .iter()
                .map(|t| json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.schema,
                    "eager_input_streaming": true,
                }))
                .collect::<Vec<_>>()
        );
    }
    if adaptive(req.model) {
        body["thinking"] = json!({"type": "adaptive", "display": "summarized"});
        if let Some(e) = req.effort {
            body["output_config"] = json!({"effort": e.id()});
        }
    }
    // Refusal fallbacks: Anthropic's own API, on the models that take them.
    let fallback = p.base_url.contains("api.anthropic.com") && fallbacks(req.model);
    if fallback {
        body["fallbacks"] = json!("default");
    }
    let mut r = HttpRequest::post_json(
        format!("{}/v1/messages", p.base_url.trim_end_matches('/')),
        &body,
    )
    .header("anthropic-version", VERSION);
    if fallback {
        r = r.header("anthropic-beta", "server-side-fallback-2026-07-01");
    }
    r
}
/// A content block being streamed.
#[derive(Debug, Default)]
struct Block {
    value: Map<String, Value>,
    json: String,
}

/// An Anthropic stream being read.
#[derive(Debug)]
pub struct Stream {
    model: String,
    blocks: Vec<(usize, Block)>,
    usage: Usage,
    stop: Option<Stop>,
    started: bool,
    served_by: Option<String>,
}

impl Stream {
    /// A stream from `model`.
    #[must_use]
    pub fn new(model: &str) -> Self {
        Self {
            model: model.to_owned(),
            blocks: Vec::new(),
            usage: Usage::default(),
            stop: None,
            started: false,
            served_by: None,
        }
    }

    fn block(&mut self, index: usize) -> Option<&mut Block> {
        self.blocks
            .iter_mut()
            .find(|(i, _)| *i == index)
            .map(|(_, b)| b)
    }

    fn take_usage(&mut self, u: &Value) {
        let n = |k: &str| u.get(k).and_then(Value::as_u64);
        if let Some(v) = n("input_tokens") {
            self.usage.input = v;
        }
        if let Some(v) = n("cache_read_input_tokens") {
            self.usage.cache_read = v;
        }
        if let Some(v) = n("cache_creation_input_tokens") {
            self.usage.cache_write = v;
        }
        if let Some(v) = n("output_tokens") {
            self.usage.output = v;
        }
    }
}

impl Decoder for Stream {
    fn on_event(&mut self, ev: &sse::Event, out: &mut Vec<Event>) -> Result<(), WireError> {
        let Ok(v) = serde_json::from_str::<Value>(&ev.data) else {
            return Ok(());
        };
        let index = v.get("index").and_then(Value::as_u64).map(|i| i as usize);
        match v
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or(ev.event.as_str())
        {
            "message_start" => {
                self.started = true;
                if let Some(m) = v.get("message") {
                    if let Some(u) = m.get("usage") {
                        self.take_usage(u);
                    }
                    self.served_by = m.get("model").and_then(Value::as_str).map(str::to_owned);
                }
            }
            "content_block_start" => {
                let Some(i) = index else { return Ok(()) };
                let value = v
                    .get("content_block")
                    .and_then(Value::as_object)
                    .cloned()
                    .unwrap_or_default();
                if value.get("type").and_then(Value::as_str) == Some("tool_use") {
                    out.push(Event::ToolCall {
                        id: value
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        name: value
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    });
                }
                self.blocks.push((
                    i,
                    Block {
                        value,
                        json: String::new(),
                    },
                ));
            }
            "content_block_delta" => {
                let Some(i) = index else { return Ok(()) };
                let Some(d) = v.get("delta") else {
                    return Ok(());
                };
                let Some(b) = self.block(i) else {
                    return Ok(());
                };
                let s = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or_default();
                match d.get("type").and_then(Value::as_str).unwrap_or_default() {
                    "text_delta" => {
                        let t = s("text").to_owned();
                        let cur = b
                            .value
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        b.value.insert("text".into(), json!(format!("{cur}{t}")));
                        out.push(Event::Text(t));
                    }
                    "thinking_delta" => {
                        let t = s("thinking").to_owned();
                        let cur = b
                            .value
                            .get("thinking")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        b.value
                            .insert("thinking".into(), json!(format!("{cur}{t}")));
                        out.push(Event::Thinking(t));
                    }
                    "signature_delta" => {
                        let t = s("signature").to_owned();
                        let cur = b
                            .value
                            .get("signature")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        b.value
                            .insert("signature".into(), json!(format!("{cur}{t}")));
                    }
                    "input_json_delta" => b.json.push_str(s("partial_json")),
                    "citations_delta" => {
                        if let Some(c) = d.get("citation") {
                            let arr = b.value.entry("citations").or_insert_with(|| json!([]));
                            if let Some(a) = arr.as_array_mut() {
                                a.push(c.clone());
                            }
                        }
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let Some(i) = index else { return Ok(()) };
                if let Some(b) = self.block(i)
                    && b.value.get("type").and_then(Value::as_str) == Some("tool_use")
                {
                    let input = if b.json.trim().is_empty() {
                        b.value.get("input").cloned().unwrap_or_else(|| json!({}))
                    } else {
                        // A truncated or invalid input stays as text: the
                        // engine refuses it and the model is told.
                        serde_json::from_str(&b.json)
                            .unwrap_or_else(|_| json!({"_unparsed": b.json}))
                    };
                    b.value.insert("input".into(), input);
                }
            }
            "message_delta" => {
                if let Some(u) = v.get("usage") {
                    self.take_usage(u);
                }
                if let Some(d) = v.get("delta")
                    && let Some(r) = d.get("stop_reason").and_then(Value::as_str)
                {
                    self.stop = Some(match r {
                        "end_turn" | "stop_sequence" => Stop::EndTurn,
                        "tool_use" => Stop::ToolUse,
                        "max_tokens" => Stop::MaxTokens,
                        "refusal" => Stop::Refusal(
                            d.get("stop_details")
                                .and_then(|s| s.get("category"))
                                .and_then(Value::as_str)
                                .unwrap_or("declined")
                                .to_owned(),
                        ),
                        other => Stop::Other(other.to_owned()),
                    });
                }
            }
            "error" => {
                let e = v.get("error");
                let kind = e
                    .and_then(|e| e.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("error");
                let msg = e
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or(kind);
                return Err(WireError {
                    message: msg.to_owned(),
                    retryable: matches!(
                        kind,
                        "overloaded_error" | "api_error" | "rate_limit_error"
                    ),
                });
            }
            _ => {}
        }
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<Turn, WireError> {
        if !self.started {
            return Err(WireError {
                message: "the answer ended before it began".to_owned(),
                retryable: true,
            });
        }
        let mut blocks = self.blocks;
        blocks.sort_by_key(|(i, _)| *i);
        let mut parts = Vec::new();
        let mut native = Vec::new();
        for (_, b) in blocks {
            let v = Value::Object(b.value);
            match v.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let t = v.get("text").and_then(Value::as_str).unwrap_or_default();
                    if !t.is_empty() {
                        parts.push(Part::Text(t.to_owned()));
                    }
                }
                Some("thinking") => {
                    let t = v
                        .get("thinking")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    if !t.is_empty() {
                        parts.push(Part::Thinking(t.to_owned()));
                    }
                }
                Some("tool_use") => parts.push(Part::ToolCall {
                    id: v
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    name: v
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    input: v.get("input").cloned().unwrap_or_else(|| json!({})),
                }),
                _ => {}
            }
            native.push(v);
        }
        let stop = self
            .stop
            .unwrap_or(Stop::Other("no stop reason".to_owned()));
        let model = self.served_by.unwrap_or(self.model);
        Ok(Turn {
            message: Message {
                role: Role::Assistant,
                parts,
                native: Some(Native {
                    kind: super::Kind::Anthropic,
                    model,
                    value: Value::Array(native),
                }),
            },
            usage: self.usage,
            stop,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::chat::ToolSpec;

    fn provider() -> Provider {
        super::super::presets().remove(0).provider
    }

    /// A stream shaped as Anthropic documents it: thinking with its
    /// signature, text, a tool call whose arguments arrive in pieces.
    const STREAM: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",\"role\":\"assistant\",\"model\":\"claude-opus-5-5\",\"content\":[],\"usage\":{\"input_tokens\":120,\"cache_creation_input_tokens\":2000,\"cache_read_input_tokens\":0,\"output_tokens\":1}}}\n\n\
event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\",\"signature\":\"\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Find the table first.\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"signature_delta\",\"signature\":\"sig123\"}}\n\n\
event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n\
event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"Looking \"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"it up.\"}}\n\n\
event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n\
event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":2,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"find\",\"input\":{}}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"text\\\": \\\"ta\"}}\n\n\
event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":2,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"ble\\\"}\"}}\n\n\
event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":2}\n\n\
event: ping\ndata: {\"type\": \"ping\"}\n\n\
event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\",\"stop_sequence\":null},\"usage\":{\"output_tokens\":45}}\n\n\
event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";

    #[test]
    fn a_documented_stream_becomes_a_turn_replayed_exactly() {
        let mut p = sse::Parser::new();
        let mut s: Box<dyn Decoder> = Box::new(Stream::new("claude-opus-5-5"));
        let mut out = Vec::new();
        for e in p.feed(STREAM.as_bytes()) {
            s.on_event(&e, &mut out).unwrap();
        }
        assert!(out.contains(&Event::Thinking("Find the table first.".into())));
        assert!(out.contains(&Event::ToolCall {
            id: "toolu_1".into(),
            name: "find".into()
        }));
        let turn = s.finish().unwrap();
        assert_eq!(turn.stop, Stop::ToolUse);
        assert_eq!(
            turn.usage,
            Usage {
                input: 120,
                cache_read: 0,
                cache_write: 2000,
                output: 45
            }
        );
        assert_eq!(turn.message.text(), "Looking it up.");
        let (id, name, input) = turn.message.tool_calls().next().unwrap();
        assert_eq!(
            (id, name, input),
            ("toolu_1", "find", &json!({"text": "table"}))
        );
        let native = turn.message.native.as_ref().unwrap();
        assert_eq!(native.value[0]["signature"], "sig123");
        assert_eq!(native.value[0]["thinking"], "Find the table first.");
        // Replayed to the same model: verbatim; to another: neutral parts,
        // no thinking.
        let msgs = vec![Message::user("Where is the table?"), turn.message.clone()];
        let r = request(
            &provider(),
            &ChatRequest {
                model: "claude-opus-5-5",
                system: "sys",
                messages: &msgs,
                tools: &[ToolSpec {
                    name: "find".into(),
                    description: "d".into(),
                    schema: json!({"type": "object"}),
                }],
                max_output: 64_000,
                effort: Some(crate::chat::Effort::High),
            },
        );
        let body: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(body["messages"][1]["content"], native.value);
        assert_eq!(body["thinking"]["type"], "adaptive");
        assert_eq!(body["output_config"]["effort"], "high");
        assert_eq!(body["tools"][0]["eager_input_streaming"], true);
        assert_eq!(body["cache_control"]["type"], "ephemeral");
        assert_eq!(body["fallbacks"], "default");
        assert!(body.get("temperature").is_none());
        assert!(
            r.headers
                .iter()
                .any(|(k, v)| k == "anthropic-version" && v == VERSION)
        );
        assert!(
            r.headers
                .iter()
                .any(|(k, v)| k == "anthropic-beta" && v == "server-side-fallback-2026-07-01")
        );
        let other = request(
            &provider(),
            &ChatRequest {
                model: "claude-sonnet-5-5",
                system: "",
                messages: &msgs,
                tools: &[],
                max_output: 1000,
                effort: None,
            },
        );
        let body: Value = serde_json::from_slice(&other.body).unwrap();
        let blocks = body["messages"][1]["content"].as_array().unwrap();
        assert!(blocks.iter().all(|b| b["type"] != "thinking"));
        assert_eq!(blocks.len(), 2);
        // A tool result goes first, with its image.
        let result = Message {
            role: Role::User,
            parts: vec![
                Part::Text("now".into()),
                Part::ToolResult {
                    id: "toolu_1".into(),
                    name: "view".into(),
                    parts: vec![
                        Part::Text("pic".into()),
                        Part::Image {
                            media_type: "image/png".into(),
                            data: "AA==".into(),
                        },
                    ],
                    is_error: false,
                },
            ],
            native: None,
        };
        let v = message(&result, "m");
        assert_eq!(v["content"][0]["type"], "tool_result");
        assert_eq!(v["content"][0]["content"][1]["source"]["type"], "base64");
        // Older models: no thinking or effort fields.
        assert!(!adaptive("claude-haiku-4-5"));
        assert!(adaptive("claude-opus-5-5"));
    }

    #[test]
    fn errors_in_the_stream_say_whether_to_retry() {
        let mut s = Stream::new("m");
        let e = sse::Event {
            event: "error".into(),
            data: r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#
                .into(),
        };
        let err = s.on_event(&e, &mut Vec::new()).unwrap_err();
        assert!(err.retryable);
        assert_eq!(err.message, "Overloaded");
        assert!(Box::new(Stream::new("m")).finish().is_err());
    }
}
