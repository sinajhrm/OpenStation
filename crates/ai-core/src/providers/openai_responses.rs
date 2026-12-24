//! OpenAI Responses (`POST /v1/responses`), streamed, stateless
//! (`store: false`). Verified against OpenAI's API reference and guides,
//! read 2026-12-21 (decisions.md, M8 stage 2):
//!
//! - the conversation as `input` items; the model's own output items
//!   (reasoning items with `encrypted_content`, function calls, messages)
//!   are passed back as they came, which the reasoning guide asks for when
//!   tool calls are involved;
//! - function tools (`type: function`, `parameters`), `tool_choice: auto`;
//! - `reasoning: {effort, summary: auto}` on the reasoning families;
//! - a tool result's picture inside `function_call_output.output`
//!   (`input_image` with a data URL);
//! - usage from `response.completed`: `input_tokens` includes the cached
//!   ones (`input_tokens_details.cached_tokens`, `cache_write_tokens`).

use super::{Decoder, Provider, WireError};
use crate::chat::{
    ChatRequest, Event, Message, Native, Part, Role, Stop, Turn, Usage, loaded_tools,
};
use crate::http::HttpRequest;
use crate::sse;
use crate::usage::{ModelInfo, Price};
use serde_json::{Value, json};

/// OpenAI's models with their prices (standard tier, prompts up to 272K
/// tokens), read 2026-12-21 from developers.openai.com/api/docs/pricing and
/// /models. Cache writes are priced for `gpt-6.3-astra` (30-minute writes);
/// for the others none is listed: counted at the input price.
#[must_use]
pub fn catalog() -> Vec<ModelInfo> {
    const SRC: &str = "OpenAI pricing (standard, up to 272K input), read 2026-12-21";
    let p = |input: f64, cache_read: f64, cache_write: f64, output: f64| {
        Some(Price {
            input,
            cache_read,
            cache_write,
            output,
        })
    };
    let m = |id: &str, price| ModelInfo {
        id: id.to_owned(),
        context: 1_050_000,
        max_output: 128_000,
        price,
        source: SRC.to_owned(),
    };
    vec![
        m("gpt-6.3-astra", p(8.0, 0.40, 10.0, 40.0)),
        m("gpt-6.2-sol", p(2.0, 0.10, 2.0, 10.0)),
        m("gpt-6.1-terra", p(1.0, 0.05, 1.0, 5.0)),
        m("gpt-6-luna", p(0.10, 0.01, 0.10, 0.50)),
    ]
}

/// The model takes `reasoning` (the reasoning families).
fn reasoning(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.starts_with("gpt-5")
        || m.starts_with("gpt-6")
        || (m.starts_with('o') && m.chars().nth(1).is_some_and(|c| c.is_ascii_digit()))
}

fn data_url(media_type: &str, data: &str) -> String {
    format!("data:{media_type};base64,{data}")
}

/// Sign in with ChatGPT: the provider's chats go out with a ChatGPT plan
/// (OpenAI's guide for open-source apps), which asks for a request shape
/// of its own (see [`request`]).
#[must_use]
pub fn plan_shape(p: &Provider) -> bool {
    matches!(&p.auth, super::Auth::OAuth(o) if o.profile == crate::oauth::Profile::ChatGpt)
}

/// Sign in with ChatGPT: the namespace the function tools are grouped in
/// ("Group function/custom tools in namespaces"; a tools entry `{"type":
/// "namespace", "name", "description", "tools"}`, OpenAI's function
/// calling guide) and the one history calls carry.
pub const CHATGPT_NAMESPACE: &str = "openstation";

/// Sign in with ChatGPT: the request fields that must not be sent. "Omit
/// `background`, `conversation`, `max_output_tokens`, `max_tool_calls`,
/// `metadata`, `moderation`, `multi_agent`, `prompt`,
/// `prompt_cache_retention`, `safety_identifier`, `temperature`,
/// `top_logprobs`, `top_p`, `truncation`, and `user`", and "Omit
/// `previous_response_id` over HTTP".
pub const CHATGPT_OMITTED: [&str; 16] = [
    "background",
    "conversation",
    "max_output_tokens",
    "max_tool_calls",
    "metadata",
    "moderation",
    "multi_agent",
    "prompt",
    "prompt_cache_retention",
    "safety_identifier",
    "temperature",
    "top_logprobs",
    "top_p",
    "truncation",
    "user",
    "previous_response_id",
];

/// A history `function_call` item in the ChatGPT shape: it names the
/// namespace its tool was declared in (the `FunctionCall` item's
/// `namespace`, "The namespace of the function to run"), unless it already
/// names one.
fn in_namespace(mut item: Value) -> Value {
    if item.get("type").and_then(Value::as_str) == Some("function_call")
        && item.get("namespace").is_none()
        && let Some(o) = item.as_object_mut()
    {
        o.insert("namespace".to_owned(), json!(CHATGPT_NAMESPACE));
    }
    item
}

fn input_items(m: &Message, model: &str, out: &mut Vec<Value>) {
    match m.role {
        Role::User => {
            let mut content = Vec::new();
            for p in &m.parts {
                match p {
                    Part::Text(t) if !t.is_empty() => {
                        content.push(json!({"type": "input_text", "text": t}))
                    }
                    Part::Image { media_type, data } => content.push(json!({
                        "type": "input_image", "image_url": data_url(media_type, data)
                    })),
                    Part::ToolResult {
                        id,
                        parts,
                        is_error,
                        ..
                    } => {
                        let mut output: Vec<Value> = Vec::new();
                        if *is_error {
                            output.push(json!({"type": "input_text", "text": "The tool failed:"}));
                        }
                        for q in parts {
                            match q {
                                Part::Image { media_type, data } => output.push(json!({
                                    "type": "input_image", "image_url": data_url(media_type, data)
                                })),
                                // Text, and found tools in words.
                                _ => {
                                    if let Some(t) = q.neutral_text() {
                                        output.push(json!({"type": "input_text", "text": t}));
                                    }
                                }
                            }
                        }
                        if output.is_empty() {
                            output.push(json!({"type": "input_text", "text": "(no output)"}));
                        }
                        out.push(json!({"type": "function_call_output", "call_id": id, "output": output}));
                    }
                    _ => {}
                }
            }
            if !content.is_empty() {
                out.push(json!({"role": "user", "content": content}));
            }
        }
        Role::Assistant => {
            if let Some(n) = &m.native
                && n.kind == super::Kind::OpenAiResponses
                && n.model == model
                && let Some(items) = n.value.as_array()
            {
                out.extend(items.iter().cloned());
                return;
            }
            let text = m.text();
            if !text.is_empty() {
                out.push(json!({"role": "assistant", "content": text}));
            }
            for (id, name, input) in m.tool_calls() {
                out.push(json!({"type": "function_call", "call_id": id, "name": name, "arguments": input.to_string()}));
            }
        }
    }
}

/// The request.
///
/// With Sign in with ChatGPT ([`plan_shape`]) the shape OpenAI's guide asks
/// for: `store: false`, `stream: true` and `instructions` as always ("Set
/// `store: false` and `stream: true`"; "Use `instructions` or developer
/// messages"), none of [`CHATGPT_OMITTED`] (so no `max_output_tokens`), the
/// function tools in one namespace ([`CHATGPT_NAMESPACE`]) and history
/// calls naming it. No tool search of OpenAI's is ever sent (the guide
/// lists "Responses `tool_search`" among what is not supported): deferred
/// tools are left out here for every Responses provider.
#[must_use]
pub fn request(p: &Provider, req: &ChatRequest<'_>) -> HttpRequest {
    let plan = plan_shape(p);
    let mut input = Vec::new();
    for m in req.messages {
        input_items(m, req.model, &mut input);
    }
    if plan {
        input = input.into_iter().map(in_namespace).collect();
    }
    let mut body = json!({
        "model": req.model,
        "input": input,
        "max_output_tokens": req.max_output.max(16),
        "stream": true,
        "store": false,
    });
    if !req.system.is_empty() {
        body["instructions"] = json!(req.system);
    }
    if !req.tools.is_empty() {
        // Deferred tools are not sent: OpenAI's own client tool search is
        // not used (brief m8-s2, optional package M8-2a5c); a found tool is
        // named in its tool result as text.
        let functions: Vec<Value> = loaded_tools(req.tools)
            .map(|t| json!({"type": "function", "name": t.name, "description": t.description, "parameters": t.schema, "strict": false}))
            .collect();
        body["tools"] = if plan {
            // ASSUMPTION: the ChatGPT route takes OpenStation's tool schemas
            // inside one namespace, with `strict: false`; documented in
            // shape only, [UNVERIFIED] until a live turn (docs/decisions.md,
            // package M8-3a5).
            json!([{
                "type": "namespace",
                "name": CHATGPT_NAMESPACE,
                "description": "OpenStation station tools",
                "tools": functions,
            }])
        } else {
            json!(functions)
        };
        body["tool_choice"] = json!("auto");
        body["parallel_tool_calls"] = json!(true);
    }
    if reasoning(req.model) {
        let mut r = json!({"summary": "auto"});
        if let Some(e) = req.effort {
            r["effort"] = json!(e.id());
        }
        body["reasoning"] = r;
    }
    if plan && let Some(o) = body.as_object_mut() {
        for field in CHATGPT_OMITTED {
            o.remove(field);
        }
    }
    HttpRequest::post_json(
        format!("{}/responses", p.base_url.trim_end_matches('/')),
        &body,
    )
}

/// The errors of a ChatGPT plan (OpenAI's guide for open-source apps), with
/// what the guide says to do. A usage limit "can arrive as
/// `response.failed` ... after streaming has begun", so the stream maps
/// them too (the client's own rules map them when they come as an HTTP
/// status):
/// - `subscription_sharing_usage_limit_exceeded`: "Pause new requests ...
///   and link to ChatGPT settings, Usage" ([`crate::oauth::profiles::CHATGPT_USAGE_URL`]);
///   not tried again;
/// - `subscription_sharing_user_not_eligible`: "do not repeat the same
///   request or loop through OAuth";
/// - `subscription_sharing_usage_unavailable`: "retry later with bounded
///   backoff": tried again;
/// - `subscription_sharing_invalid_user`: the sign-in is not accepted.
#[must_use]
pub fn subscription_sharing(code: &str) -> Option<WireError> {
    let (message, retryable) = match code {
        "subscription_sharing_usage_limit_exceeded" => (
            format!(
                "The ChatGPT plan's usage limit is reached, so new requests are paused: see \
                 ChatGPT settings, Usage ({})",
                crate::oauth::profiles::CHATGPT_USAGE_URL
            ),
            false,
        ),
        "subscription_sharing_user_not_eligible" => (
            "This ChatGPT account cannot use its plan in OpenStation, and signing in again does \
             not change that: use an OpenAI API key instead"
                .to_owned(),
            false,
        ),
        "subscription_sharing_usage_unavailable" => (
            "ChatGPT plan usage is not available just now: try again later".to_owned(),
            true,
        ),
        "subscription_sharing_invalid_user" => (
            "The ChatGPT sign-in was not accepted: sign in again (Preferences, AI providers)"
                .to_owned(),
            false,
        ),
        _ => return None,
    };
    Some(WireError { message, retryable })
}

/// A Responses stream being read.
#[derive(Debug)]
pub struct Stream {
    model: String,
    items: Vec<(u64, Value)>,
    final_output: Option<Vec<Value>>,
    usage: Usage,
    incomplete: Option<String>,
    refused: bool,
    done: bool,
}

impl Stream {
    /// A stream from `model`.
    #[must_use]
    pub fn new(model: &str) -> Self {
        Self {
            model: model.to_owned(),
            items: Vec::new(),
            final_output: None,
            usage: Usage::default(),
            incomplete: None,
            refused: false,
            done: false,
        }
    }

    fn take_response(&mut self, r: &Value) {
        if let Some(u) = r.get("usage").filter(|u| !u.is_null()) {
            let n = |v: Option<&Value>| v.and_then(Value::as_u64).unwrap_or(0);
            let details = u.get("input_tokens_details");
            let cached = n(details.and_then(|d| d.get("cached_tokens")));
            let written = n(details.and_then(|d| d.get("cache_write_tokens")));
            let total = n(u.get("input_tokens"));
            self.usage = Usage {
                input: total.saturating_sub(cached + written),
                cache_read: cached,
                cache_write: written,
                output: n(u.get("output_tokens")),
            };
        }
        if let Some(o) = r
            .get("output")
            .and_then(Value::as_array)
            .filter(|o| !o.is_empty())
        {
            self.final_output = Some(o.clone());
        }
    }
}

impl Decoder for Stream {
    fn on_event(&mut self, ev: &sse::Event, out: &mut Vec<Event>) -> Result<(), WireError> {
        let Ok(v) = serde_json::from_str::<Value>(&ev.data) else {
            return Ok(());
        };
        let s = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        match v.get("type").and_then(Value::as_str).unwrap_or_default() {
            "response.output_text.delta" => out.push(Event::Text(s("delta"))),
            "response.reasoning_summary_text.delta" => out.push(Event::Thinking(s("delta"))),
            "response.refusal.delta" => {
                self.refused = true;
                out.push(Event::Text(s("delta")));
            }
            "response.output_item.added" => {
                if let Some(item) = v.get("item")
                    && item.get("type").and_then(Value::as_str) == Some("function_call")
                {
                    out.push(Event::ToolCall {
                        id: item
                            .get("call_id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        name: item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    });
                }
            }
            "response.output_item.done" => {
                if let Some(item) = v.get("item") {
                    let i = v
                        .get("output_index")
                        .and_then(Value::as_u64)
                        .unwrap_or(self.items.len() as u64);
                    self.items.retain(|(k, _)| *k != i);
                    self.items.push((i, item.clone()));
                }
            }
            "response.completed" => {
                if let Some(r) = v.get("response") {
                    self.take_response(r);
                }
                self.done = true;
            }
            "response.incomplete" => {
                if let Some(r) = v.get("response") {
                    self.take_response(r);
                    self.incomplete = Some(
                        r.get("incomplete_details")
                            .and_then(|d| d.get("reason"))
                            .and_then(Value::as_str)
                            .unwrap_or("incomplete")
                            .to_owned(),
                    );
                }
                self.done = true;
            }
            "response.failed" => {
                let e = v.get("response").and_then(|r| r.get("error"));
                let code = e
                    .and_then(|e| e.get("code"))
                    .and_then(Value::as_str)
                    .unwrap_or("failed");
                let msg = e
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or(code);
                if let Some(e) = subscription_sharing(code) {
                    return Err(e);
                }
                return Err(WireError {
                    message: msg.to_owned(),
                    retryable: code == "server_error",
                });
            }
            "error" => {
                return Err(WireError::fatal(if s("message").is_empty() {
                    s("code")
                } else {
                    s("message")
                }));
            }
            _ => {}
        }
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<Turn, WireError> {
        let Self {
            model,
            items: collected,
            final_output,
            usage,
            incomplete,
            mut refused,
            done,
        } = *self;
        if !done {
            return Err(WireError {
                message: "the answer ended before it was complete".to_owned(),
                retryable: true,
            });
        }
        let items = final_output.unwrap_or_else(|| {
            let mut v = collected;
            v.sort_by_key(|(i, _)| *i);
            v.into_iter().map(|(_, it)| it).collect()
        });
        let mut parts = Vec::new();
        let mut calls = false;
        for it in &items {
            match it.get("type").and_then(Value::as_str) {
                Some("reasoning") => {
                    let t: Vec<&str> = it
                        .get("summary")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|s| s.get("text").and_then(Value::as_str))
                        .collect();
                    if !t.is_empty() {
                        parts.push(Part::Thinking(t.join("\n")));
                    }
                }
                Some("message") => {
                    for c in it
                        .get("content")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if c.get("type").and_then(Value::as_str) == Some("refusal") {
                            refused = true;
                        }
                        let t = c
                            .get("text")
                            .or_else(|| c.get("refusal"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        if !t.is_empty() {
                            parts.push(Part::Text(t.to_owned()));
                        }
                    }
                }
                // A call may name its `namespace` (Sign in with ChatGPT's
                // one namespace); tool names are unique, so it is not read
                // for dispatch, and the item goes back as it came.
                Some("function_call") => {
                    calls = true;
                    let args = it.get("arguments").and_then(Value::as_str).unwrap_or("{}");
                    parts.push(Part::ToolCall {
                        id: it
                            .get("call_id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        name: it
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        input: serde_json::from_str(args)
                            .unwrap_or_else(|_| json!({"_unparsed": args})),
                    });
                }
                _ => {}
            }
        }
        // A refusal wins over calls in the same turn: a call next to a
        // `refusal` part is never run (OpenStation's choice; OpenAI's docs
        // do not say whether both can come together).
        let stop = if refused {
            // A refusal here is the model's own words (a `refusal` content
            // part): the stream names no category.
            Stop::Refusal {
                category: None,
                recommended: None,
            }
        } else if calls {
            Stop::ToolUse
        } else {
            match incomplete.as_deref() {
                Some("max_output_tokens") => Stop::MaxTokens,
                Some(r) => Stop::Other(r.to_owned()),
                None => Stop::EndTurn,
            }
        };
        Ok(Turn::new(
            Message {
                role: Role::Assistant,
                parts,
                native: Some(Native {
                    kind: super::Kind::OpenAiResponses,
                    model,
                    value: Value::Array(items),
                }),
            },
            usage,
            stop,
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::chat::ToolSpec;

    /// Events as OpenAI's streaming reference shows them.
    const STREAM: &str = "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"status\":\"in_progress\",\"output\":[],\"usage\":null},\"sequence_number\":1}\n\n\
data: {\"type\":\"response.reasoning_summary_text.delta\",\"item_id\":\"rs_1\",\"output_index\":0,\"summary_index\":0,\"delta\":\"**Finding the table**\",\"sequence_number\":2}\n\n\
data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"reasoning\",\"id\":\"rs_1\",\"summary\":[{\"type\":\"summary_text\",\"text\":\"**Finding the table**\"}],\"encrypted_content\":\"gAAAA-enc\"},\"sequence_number\":3}\n\n\
data: {\"type\":\"response.output_item.added\",\"sequence_number\":4,\"output_index\":1,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"find\",\"arguments\":\"\"}}\n\n\
data: {\"type\":\"response.function_call_arguments.delta\",\"sequence_number\":5,\"item_id\":\"fc_1\",\"output_index\":1,\"delta\":\"{\\\"\"}\n\n\
data: {\"type\":\"response.output_item.done\",\"sequence_number\":6,\"output_index\":1,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"find\",\"arguments\":\"{\\\"text\\\":\\\"table\\\"}\"}}\n\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":328,\"input_tokens_details\":{\"cached_tokens\":200,\"cache_write_tokens\":0},\"output_tokens\":52,\"output_tokens_details\":{\"reasoning_tokens\":30},\"total_tokens\":380}},\"sequence_number\":7}\n\n";

    #[test]
    fn a_documented_stream_and_its_replay() {
        let mut p = sse::Parser::new();
        let mut s: Box<dyn Decoder> = Box::new(Stream::new("gpt-6.2-sol"));
        let mut out = Vec::new();
        for e in p.feed(STREAM.as_bytes()) {
            s.on_event(&e, &mut out).unwrap();
        }
        assert!(out.contains(&Event::Thinking("**Finding the table**".into())));
        assert!(out.contains(&Event::ToolCall {
            id: "call_1".into(),
            name: "find".into()
        }));
        let t = s.finish().unwrap();
        assert_eq!(t.stop, Stop::ToolUse);
        assert_eq!(
            t.usage,
            Usage {
                input: 128,
                cache_read: 200,
                cache_write: 0,
                output: 52
            }
        );
        assert_eq!(
            t.message.tool_calls().next().unwrap().2,
            &json!({"text": "table"})
        );
        // Replay: the reasoning item (encrypted) and the call go back as
        // they came; the result answers by call_id with its picture.
        let result = Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "call_1".into(),
                name: "find".into(),
                parts: vec![
                    Part::Text("fixture Table".into()),
                    Part::Image {
                        media_type: "image/png".into(),
                        data: "AA==".into(),
                    },
                ],
                is_error: false,
            }],
            native: None,
        };
        let msgs = vec![Message::user("Where is the table?"), t.message, result];
        let pr = super::super::presets()
            .into_iter()
            .find(|x| x.provider.kind == super::super::Kind::OpenAiResponses)
            .unwrap()
            .provider;
        let r = request(
            &pr,
            &ChatRequest {
                model: "gpt-6.2-sol",
                system: "sys",
                messages: &msgs,
                tools: &[ToolSpec {
                    name: "find".into(),
                    description: "d".into(),
                    schema: json!({"type": "object"}),
                    deferred: false,
                }],
                max_output: 32_000,
                effort: Some(crate::chat::Effort::Medium),
            },
        );
        assert!(r.url.ends_with("/v1/responses"));
        let b: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(b["store"], false);
        assert_eq!(b["instructions"], "sys");
        assert_eq!(b["input"][0]["content"][0]["type"], "input_text");
        assert_eq!(b["input"][1]["encrypted_content"], "gAAAA-enc");
        assert_eq!(b["input"][2]["call_id"], "call_1");
        assert_eq!(b["input"][3]["type"], "function_call_output");
        assert_eq!(b["input"][3]["output"][1]["type"], "input_image");
        assert!(
            b["input"][3]["output"][1]["image_url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        assert_eq!(b["reasoning"]["effort"], "medium");
        assert_eq!(b["tools"][0]["type"], "function");
        assert_eq!(b["tools"][0]["parameters"]["type"], "object");
    }

    #[test]
    fn failures_and_cut_answers() {
        let mut s = Stream::new("m");
        let e = sse::Event { event: "message".into(), data: r#"{"type":"response.failed","response":{"status":"failed","error":{"code":"server_error","message":"The model failed to generate a response."}}}"#.into() };
        assert!(s.on_event(&e, &mut Vec::new()).unwrap_err().retryable);
        let mut s = Box::new(Stream::new("m"));
        let e = sse::Event { event: "message".into(), data: r#"{"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"message","content":[{"type":"output_text","text":"Half"}]}],"usage":{"input_tokens":5,"output_tokens":9}}}"#.into() };
        s.on_event(&e, &mut Vec::new()).unwrap();
        let t = s.finish().unwrap();
        assert_eq!(t.stop, Stop::MaxTokens);
        assert_eq!(t.message.text(), "Half");
        assert!(Box::new(Stream::new("m")).finish().is_err());
    }

    #[test]
    fn chatgpt_plan_errors_in_the_stream_say_what_to_do() {
        let failed = |code: &str| {
            let mut s = Stream::new("m");
            let e = sse::Event {
                event: "message".into(),
                data: json!({"type": "response.failed", "response": {"status": "failed",
                    "error": {"code": code, "message": "server words"}}})
                .to_string(),
            };
            s.on_event(&e, &mut Vec::new()).unwrap_err()
        };
        let limit = failed("subscription_sharing_usage_limit_exceeded");
        assert!(!limit.retryable);
        assert!(
            limit
                .message
                .ends_with("see ChatGPT settings, Usage (https://chatgpt.com/settings/usage)"),
            "{}",
            limit.message
        );
        assert!(!failed("subscription_sharing_user_not_eligible").retryable);
        assert!(failed("subscription_sharing_usage_unavailable").retryable);
        let invalid = failed("subscription_sharing_invalid_user");
        assert!(!invalid.retryable);
        assert!(invalid.message.contains("sign in again"));
        // Any other code: the provider's words, as before.
        let other = failed("rate_limit_exceeded");
        assert_eq!(other.message, "server words");
        assert_eq!(subscription_sharing("subscription_sharing_someday"), None);
    }

    #[test]
    fn a_refused_turn_with_a_call_is_a_refusal() {
        // Streamed refusal words next to a call.
        let stream = "data: {\"type\":\"response.refusal.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"I can't help with that.\",\"sequence_number\":1}\n\n\
data: {\"type\":\"response.output_item.done\",\"sequence_number\":2,\"output_index\":1,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"target.create\",\"arguments\":\"{}\"}}\n\n\
data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"output\":[],\"usage\":{\"input_tokens\":5,\"output_tokens\":9}},\"sequence_number\":3}\n\n";
        let refusal = Stop::Refusal {
            category: None,
            recommended: None,
        };
        let mut p = sse::Parser::new();
        let mut s: Box<dyn Decoder> = Box::new(Stream::new("m"));
        let mut out = Vec::new();
        for e in p.feed(stream.as_bytes()) {
            s.on_event(&e, &mut out).unwrap();
        }
        assert_eq!(s.finish().unwrap().stop, refusal, "streamed refusal");
        // A `refusal` part only in the final output.
        let mut s = Box::new(Stream::new("m"));
        let e = sse::Event { event: "message".into(), data: r#"{"type":"response.completed","response":{"status":"completed","output":[{"type":"message","content":[{"type":"refusal","refusal":"No."}]},{"type":"function_call","call_id":"call_1","name":"target.create","arguments":"{}"}],"usage":{"input_tokens":5,"output_tokens":9}}}"#.into() };
        s.on_event(&e, &mut Vec::new()).unwrap();
        let t = s.finish().unwrap();
        assert_eq!(t.stop, refusal, "refusal part in the final output");
        assert_eq!(t.message.text(), "No.");
    }
}
