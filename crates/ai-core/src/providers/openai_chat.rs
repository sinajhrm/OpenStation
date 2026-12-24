//! OpenAI Chat Completions (`POST /chat/completions`), streamed — what
//! Ollama, LM Studio, llama.cpp, vLLM, OpenRouter, LiteLLM and many
//! gateways speak. Verified against OpenAI's reference and Ollama's and LM
//! Studio's compatibility pages, read 2026-12-21 (decisions.md, M8 stage 2):
//!
//! - `stream_options: {include_usage: true}`: a last chunk with empty
//!   `choices` carries the usage (`prompt_tokens` includes the cached ones);
//! - tool calls arrive in `delta.tool_calls` pieces, joined by `index`
//!   (a server sending the arguments whole is read too; so is an `index`
//!   inside `function`, whole calls in separate chunks without `index`, and
//!   a full name repeated in every piece: see `Stream::call_for`);
//! - a tool message takes text only: a result's pictures follow in a user
//!   message;
//! - `max_completion_tokens` for OpenAI itself, `max_tokens` for the other
//!   servers (both accepted by Ollama; widely taken elsewhere);
//! - a server's own thinking deltas (`reasoning_content`, `reasoning`) are
//!   shown as thinking.

use super::{Decoder, Provider, WireError};
use crate::chat::{
    ChatRequest, Event, Message, Native, Part, Role, Stop, Turn, Usage, loaded_tools,
};
use crate::http::HttpRequest;
use crate::sse;
use serde_json::{Value, json};

fn data_url(media_type: &str, data: &str) -> String {
    format!("data:{media_type};base64,{data}")
}

fn messages(req: &ChatRequest<'_>) -> Vec<Value> {
    let mut out = Vec::new();
    if !req.system.is_empty() {
        out.push(json!({"role": "system", "content": req.system}));
    }
    for m in req.messages {
        match m.role {
            Role::User => {
                let mut pictures = Vec::new();
                let mut content = Vec::new();
                for p in &m.parts {
                    match p {
                        Part::ToolResult {
                            id,
                            parts,
                            is_error,
                            ..
                        } => {
                            // Text, and found tools in words.
                            let mut text: String = parts
                                .iter()
                                .filter_map(Part::neutral_text)
                                .collect::<Vec<_>>()
                                .join("\n");
                            if *is_error {
                                text = format!("The tool failed: {text}");
                            }
                            if text.is_empty() {
                                "(no output)".clone_into(&mut text);
                            }
                            out.push(json!({"role": "tool", "tool_call_id": id, "content": text}));
                            for q in parts {
                                if let Part::Image { media_type, data } = q {
                                    pictures.push(json!({"type": "image_url", "image_url": {"url": data_url(media_type, data)}}));
                                }
                            }
                        }
                        Part::Text(t) if !t.is_empty() => {
                            content.push(json!({"type": "text", "text": t}))
                        }
                        Part::Image { media_type, data } => {
                            content.push(json!({"type": "image_url", "image_url": {"url": data_url(media_type, data)}}));
                        }
                        _ => {}
                    }
                }
                if !pictures.is_empty() {
                    let mut c =
                        vec![json!({"type": "text", "text": "The picture the tool returned:"})];
                    c.extend(pictures);
                    out.push(json!({"role": "user", "content": c}));
                }
                if !content.is_empty() {
                    let only_text = content.iter().all(|c| c["type"] == "text");
                    if only_text {
                        let t: Vec<&str> =
                            content.iter().filter_map(|c| c["text"].as_str()).collect();
                        out.push(json!({"role": "user", "content": t.join("\n")}));
                    } else {
                        out.push(json!({"role": "user", "content": content}));
                    }
                }
            }
            Role::Assistant => {
                let text = m.text();
                let calls: Vec<Value> = m
                    .tool_calls()
                    .map(|(id, name, input)| json!({"id": id, "type": "function", "function": {"name": name, "arguments": input.to_string()}}))
                    .collect();
                let mut a = json!({"role": "assistant", "content": if text.is_empty() { Value::Null } else { json!(text) }});
                if !calls.is_empty() {
                    a["tool_calls"] = json!(calls);
                }
                out.push(a);
            }
        }
    }
    out
}

/// The request.
#[must_use]
pub fn request(p: &Provider, req: &ChatRequest<'_>) -> HttpRequest {
    let mut body = json!({
        "model": req.model,
        "messages": messages(req),
        "stream": true,
        "stream_options": {"include_usage": true},
    });
    if p.base_url.contains("api.openai.com") {
        body["max_completion_tokens"] = json!(req.max_output);
    } else {
        body["max_tokens"] = json!(req.max_output);
    }
    if !req.tools.is_empty() {
        // Deferred tools are not sent (Chat Completions has no deferred
        // loading); a found tool is named in its tool result as text.
        body["tools"] = json!(loaded_tools(req.tools)
            .map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.schema}}))
            .collect::<Vec<_>>());
    }
    if let Some(e) = req.effort {
        body["reasoning_effort"] = json!(e.id());
    }
    HttpRequest::post_json(
        format!("{}/chat/completions", p.base_url.trim_end_matches('/')),
        &body,
    )
}

/// A call being read.
#[derive(Debug, Default)]
struct Call {
    id: String,
    name: String,
    args: String,
    shown: bool,
}

/// A Chat Completions stream being read.
#[derive(Debug)]
pub struct Stream {
    model: String,
    text: String,
    thinking: String,
    calls: Vec<(u64, Call)>,
    finish: Option<String>,
    usage: Usage,
    any: bool,
}

impl Stream {
    /// A stream from `model`.
    #[must_use]
    pub fn new(model: &str) -> Self {
        Self {
            model: model.to_owned(),
            text: String::new(),
            thinking: String::new(),
            calls: Vec::new(),
            finish: None,
            usage: Usage::default(),
            any: false,
        }
    }

    /// The call a `delta.tool_calls[pos]` piece belongs to, opened when it
    /// starts a new one.
    ///
    /// Its place is the `index` beside it (OpenAI's chunks), else the
    /// `index` inside `function` (the call shape of Ollama's own API), else
    /// its position in this chunk's array. A piece with an `id` joins the
    /// call at that place with the same id, wherever it is; a piece with a
    /// new `id` starts a new call there: a server that sends each whole call
    /// in its own chunk without `index` would otherwise merge them all into
    /// the first. A piece without an id joins the last call at its place.
    /// Calls at one place keep the order they arrived in.
    // ASSUMPTION: servers that leave out `index` send one call per chunk
    // and give each its own `id` (brief M8-2a1, A5: not documented for
    // Ollama's or LM Studio's compatible endpoints; a defensive guard).
    fn call_for(&mut self, c: &Value, pos: usize) -> Option<&mut Call> {
        let index = c
            .get("index")
            .and_then(Value::as_u64)
            .or_else(|| {
                c.get("function")
                    .and_then(|f| f.get("index"))
                    .and_then(Value::as_u64)
            })
            .unwrap_or(pos as u64);
        let id = c
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        // A piece with an id joins the call at its place that has that id,
        // even when another call opened there since (interleaved pieces);
        // else the last call at the place when that one has no id yet.
        let last = || {
            self.calls
                .iter()
                .rposition(|(i, _)| *i == index)
                .filter(|&k| {
                    id.is_none()
                        || self
                            .calls
                            .get(k)
                            .is_some_and(|(_, call)| call.id.is_empty())
                })
        };
        let open = id
            .and_then(|id| {
                self.calls
                    .iter()
                    .rposition(|(i, call)| *i == index && call.id == id)
            })
            .or_else(last);
        let at = open.unwrap_or_else(|| {
            self.calls.push((index, Call::default()));
            self.calls.len() - 1
        });
        let call = &mut self.calls.get_mut(at)?.1;
        if let Some(id) = id
            && call.id.is_empty()
        {
            id.clone_into(&mut call.id);
        }
        Some(call)
    }
}

impl Decoder for Stream {
    fn on_event(&mut self, ev: &sse::Event, out: &mut Vec<Event>) -> Result<(), WireError> {
        if ev.data.trim() == "[DONE]" {
            return Ok(());
        }
        let Ok(v) = serde_json::from_str::<Value>(&ev.data) else {
            return Ok(());
        };
        if let Some(e) = v.get("error") {
            let msg = e
                .get("message")
                .and_then(Value::as_str)
                .map_or_else(|| e.to_string(), str::to_owned);
            return Err(WireError {
                message: msg,
                retryable: false,
            });
        }
        self.any = true;
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
            let n = |x: Option<&Value>| x.and_then(Value::as_u64).unwrap_or(0);
            let details = u.get("prompt_tokens_details");
            let cached = n(details.and_then(|d| d.get("cached_tokens")));
            let written = n(details.and_then(|d| d.get("cache_write_tokens")));
            self.usage = Usage {
                input: n(u.get("prompt_tokens")).saturating_sub(cached + written),
                cache_read: cached,
                cache_write: written,
                output: n(u.get("completion_tokens")),
            };
        }
        let Some(choice) = v
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
        else {
            return Ok(());
        };
        if let Some(f) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish = Some(f.to_owned());
        }
        let Some(d) = choice.get("delta") else {
            return Ok(());
        };
        if let Some(t) = d
            .get("content")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
        {
            self.text.push_str(t);
            out.push(Event::Text(t.to_owned()));
        }
        for k in ["reasoning_content", "reasoning"] {
            if let Some(t) = d.get(k).and_then(Value::as_str).filter(|t| !t.is_empty()) {
                self.thinking.push_str(t);
                out.push(Event::Thinking(t.to_owned()));
            }
        }
        for (pos, c) in d
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let Some(call) = self.call_for(c, pos) else {
                continue;
            };
            if let Some(f) = c.get("function") {
                if let Some(n) = f
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|n| !n.is_empty())
                {
                    // ASSUMPTION: a piece equal to the whole name so far is
                    // a server repeating the full name in every chunk, not
                    // a name made of one word twice (brief M8-2a1, G4;
                    // OpenAI's reference shows no repeated names).
                    if call.name.is_empty() {
                        n.clone_into(&mut call.name);
                    } else if call.name != n {
                        call.name.push_str(n);
                    }
                }
                match f.get("arguments") {
                    Some(Value::String(a)) => call.args.push_str(a),
                    Some(o @ Value::Object(_)) => call.args = o.to_string(),
                    _ => {}
                }
            }
            if !call.shown && !call.name.is_empty() {
                call.shown = true;
                out.push(Event::ToolCall {
                    id: call.id.clone(),
                    name: call.name.clone(),
                });
            }
        }
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<Turn, WireError> {
        if !self.any {
            return Err(WireError {
                message: "the answer was empty".to_owned(),
                retryable: true,
            });
        }
        let mut parts = Vec::new();
        if !self.thinking.is_empty() {
            parts.push(Part::Thinking(self.thinking));
        }
        if !self.text.is_empty() {
            parts.push(Part::Text(self.text));
        }
        let mut calls = self.calls;
        calls.sort_by_key(|(i, _)| *i);
        let n = calls.len();
        for (k, (_, c)) in calls.into_iter().enumerate() {
            let args = if c.args.trim().is_empty() {
                "{}".to_owned()
            } else {
                c.args
            };
            parts.push(Part::ToolCall {
                id: if c.id.is_empty() {
                    format!("call_{k}")
                } else {
                    c.id
                },
                name: c.name,
                input: serde_json::from_str(&args).unwrap_or_else(|_| json!({"_unparsed": args})),
            });
        }
        // A filtered answer wins over its calls: a call in a turn that ends
        // in `content_filter` is never run (OpenStation's choice; the
        // provider's docs do not say whether both can come together).
        let stop = match self.finish.as_deref() {
            Some("content_filter") => Stop::Refusal {
                category: Some("content_filter".to_owned()),
                recommended: None,
            },
            _ if n > 0 => Stop::ToolUse,
            Some("stop") | None => Stop::EndTurn,
            Some("length") => Stop::MaxTokens,
            Some(o) => Stop::Other(o.to_owned()),
        };
        let message = Message {
            role: Role::Assistant,
            parts,
            native: None,
        };
        let value = json!(message.to_json());
        Ok(Turn::new(
            Message {
                native: Some(Native {
                    kind: super::Kind::OpenAiChat,
                    model: self.model,
                    value,
                }),
                ..message
            },
            self.usage,
            stop,
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::chat::ToolSpec;

    const STREAM: &str = "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"},\"finish_reason\":null}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"look\"},\"finish_reason\":null}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Checking.\"},\"finish_reason\":null}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_9\",\"type\":\"function\",\"function\":{\"name\":\"find\",\"arguments\":\"\"}}]},\"finish_reason\":null}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"text\\\":\"}}]},\"finish_reason\":null}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"table\\\"}\"}}]},\"finish_reason\":null}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":90,\"completion_tokens\":12,\"total_tokens\":102,\"prompt_tokens_details\":{\"cached_tokens\":40}}}\n\n\
data: [DONE]\n\n";

    #[test]
    fn pieces_join_and_pictures_follow_the_tool_message() {
        let mut p = sse::Parser::new();
        let mut s: Box<dyn Decoder> = Box::new(Stream::new("qwen3"));
        let mut out = Vec::new();
        for e in p.feed(STREAM.as_bytes()) {
            s.on_event(&e, &mut out).unwrap();
        }
        assert!(out.contains(&Event::ToolCall {
            id: "call_9".into(),
            name: "find".into()
        }));
        let t = s.finish().unwrap();
        assert_eq!(t.stop, Stop::ToolUse);
        assert_eq!(
            t.usage,
            Usage {
                input: 50,
                cache_read: 40,
                cache_write: 0,
                output: 12
            }
        );
        assert_eq!(
            t.message.tool_calls().next().unwrap().2,
            &json!({"text": "table"})
        );
        let result = Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "call_9".into(),
                name: "view".into(),
                parts: vec![
                    Part::Text("ok".into()),
                    Part::Image {
                        media_type: "image/png".into(),
                        data: "AA==".into(),
                    },
                ],
                is_error: false,
            }],
            native: None,
        };
        let msgs = vec![Message::user("hi"), t.message, result];
        let pr = super::super::presets()
            .into_iter()
            .find(|x| x.provider.id == "ollama")
            .unwrap()
            .provider;
        let r = request(
            &pr,
            &ChatRequest {
                model: "qwen3",
                system: "sys",
                messages: &msgs,
                tools: &[ToolSpec {
                    name: "find".into(),
                    description: "d".into(),
                    schema: json!({"type": "object"}),
                    deferred: false,
                }],
                max_output: 4096,
                effort: None,
            },
        );
        assert_eq!(r.url, "http://localhost:11434/v1/chat/completions");
        let b: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(b["max_tokens"], 4096);
        assert_eq!(b["stream_options"]["include_usage"], true);
        let m = b["messages"].as_array().unwrap();
        assert_eq!(m[0]["role"], "system");
        assert_eq!(
            m[2]["tool_calls"][0]["function"]["arguments"],
            "{\"text\":\"table\"}"
        );
        assert_eq!(m[3]["role"], "tool");
        assert_eq!(m[3]["tool_call_id"], "call_9");
        assert_eq!(m[4]["content"][1]["type"], "image_url");
        assert!(b.get("reasoning_effort").is_none());
    }

    #[test]
    fn interleaved_pieces_without_index_join_their_call_by_id() {
        // No `index`, the id repeated in every piece, two calls interleaved
        // one piece per chunk: all three pieces land at place 0.
        let stream = "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"find\",\"arguments\":\"{\\\"text\\\":\"}}]},\"finish_reason\":null}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"id\":\"call_b\",\"type\":\"function\",\"function\":{\"name\":\"describe\",\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"id\":\"call_a\",\"function\":{\"arguments\":\"\\\"the table\\\"}\"}}]},\"finish_reason\":null}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n\
data: [DONE]\n\n";
        let mut p = sse::Parser::new();
        let mut s: Box<dyn Decoder> = Box::new(Stream::new("qwen3"));
        let mut out = Vec::new();
        for e in p.feed(stream.as_bytes()) {
            s.on_event(&e, &mut out).unwrap();
        }
        let t = s.finish().unwrap();
        assert_eq!(t.stop, Stop::ToolUse);
        let calls: Vec<_> = t.message.tool_calls().collect();
        assert_eq!(calls.len(), 2, "no extra call: {calls:?}");
        assert_eq!(calls[0].0, "call_a");
        assert_eq!(calls[0].1, "find");
        assert_eq!(calls[0].2, &json!({"text": "the table"}));
        assert_eq!(calls[1].0, "call_b");
        assert_eq!(calls[1].1, "describe");
        assert_eq!(calls[1].2, &json!({}));
    }

    #[test]
    fn a_filtered_turn_with_a_call_is_a_refusal() {
        let stream = "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"target.create\",\"arguments\":\"{}\"}}]},\"finish_reason\":null}]}\n\n\
data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"content_filter\"}]}\n\n\
data: [DONE]\n\n";
        let mut p = sse::Parser::new();
        let mut s: Box<dyn Decoder> = Box::new(Stream::new("qwen3"));
        let mut out = Vec::new();
        for e in p.feed(stream.as_bytes()) {
            s.on_event(&e, &mut out).unwrap();
        }
        let t = s.finish().unwrap();
        assert_eq!(
            t.stop,
            Stop::Refusal {
                category: Some("content_filter".into()),
                recommended: None
            },
            "the refusal wins over the call"
        );
    }
}
