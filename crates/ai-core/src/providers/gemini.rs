//! Google Gemini (`models/{model}:streamGenerateContent?alt=sse`,
//! `x-goog-api-key`), the generateContent API — Google now recommends its
//! newer Interactions API for new projects but says generateContent
//! "remains fully supported" (read 2026-12-21; decisions.md, M8 stage 2):
//!
//! - tools as `functionDeclarations` with `parametersJsonSchema` (full JSON
//!   Schema), `functionCallingConfig.mode: AUTO`;
//! - thinking summaries (`includeThoughts`, parts marked `thought`), and
//!   `thinkingLevel` from the effort when one is set;
//! - **thought signatures** kept inside their original parts and sent back
//!   exactly (Gemini 3 and later refuse function calls without them): the
//!   model's turn is replayed as it came, unsigned text parts of one kind
//!   joined;
//! - a tool result's picture in `functionResponse.parts` (`inlineData`);
//! - usage from `usageMetadata` (`promptTokenCount` includes
//!   `cachedContentTokenCount`; thinking counts as output).

use super::{Decoder, Provider, WireError};
use crate::chat::{
    ChatRequest, Effort, Event, Message, Native, Part, Role, Stop, Turn, Usage, loaded_tools,
};
use crate::http::HttpRequest;
use crate::sse;
use crate::usage::{ModelInfo, Price};
use serde_json::{Map, Value, json};

/// Google's models with their prices, read 2026-12-21 from Google's pricing
/// and model pages (implicit caching: reads priced, writes not billed).
#[must_use]
pub fn catalog() -> Vec<ModelInfo> {
    const SRC: &str = "Google Gemini API pricing, read 2026-12-21";
    let m = |id: &str, input: f64, cache_read: f64, output: f64, max_output: u32| ModelInfo {
        id: id.to_owned(),
        context: 1_048_576,
        max_output,
        price: Some(Price {
            input,
            cache_read,
            cache_write: 0.0,
            output,
        }),
        source: SRC.to_owned(),
    };
    vec![
        m("gemini-4-carbon", 4.0, 0.20, 20.0, 65_536),
        m("gemini-4-neon", 3.0, 0.15, 15.0, 65_536),
        m("gemini-helium", 1.5, 0.075, 7.5, 65_536),
        // Until 2026-12-31; then 1.50 / 0.15 / 7.50 (Google's page).
        m("gemini-3.8-flash", 0.75, 0.075, 3.75, 65_536),
    ]
}

fn level(e: Effort) -> &'static str {
    match e {
        Effort::Low => "LOW",
        Effort::Medium => "MEDIUM",
        Effort::High => "HIGH",
        Effort::XHigh | Effort::Max => "XHIGH",
    }
}

fn content(m: &Message, model: &str) -> Option<Value> {
    match m.role {
        Role::User => {
            let mut parts = Vec::new();
            for p in &m.parts {
                match p {
                    Part::Text(t) if !t.is_empty() => parts.push(json!({"text": t})),
                    Part::Image { media_type, data } => {
                        parts.push(json!({"inlineData": {"mimeType": media_type, "data": data}}));
                    }
                    Part::ToolResult {
                        id,
                        name,
                        parts: res,
                        is_error,
                    } => {
                        // Text, and found tools in words.
                        let text: Vec<_> = res.iter().filter_map(Part::neutral_text).collect();
                        let key = if *is_error { "error" } else { "result" };
                        let mut fr = json!({"name": name, "response": {key: text.join("\n")}});
                        if !id.is_empty() && !id.starts_with("gemini_") {
                            fr["id"] = json!(id);
                        }
                        let pics: Vec<Value> = res
                            .iter()
                            .filter_map(|q| match q {
                                Part::Image { media_type, data } => Some(
                                    json!({"inlineData": {"mimeType": media_type, "data": data}}),
                                ),
                                _ => None,
                            })
                            .collect();
                        if !pics.is_empty() {
                            fr["parts"] = json!(pics);
                        }
                        parts.push(json!({"functionResponse": fr}));
                    }
                    _ => {}
                }
            }
            (!parts.is_empty()).then(|| json!({"role": "user", "parts": parts}))
        }
        Role::Assistant => {
            if let Some(n) = &m.native
                && n.kind == super::Kind::Gemini
                && n.model == model
            {
                return Some(n.value.clone());
            }
            let mut parts = Vec::new();
            let text = m.text();
            if !text.is_empty() {
                parts.push(json!({"text": text}));
            }
            for (id, name, input) in m.tool_calls() {
                let mut fc = json!({"name": name, "args": input});
                if !id.starts_with("gemini_") {
                    fc["id"] = json!(id);
                }
                parts.push(json!({"functionCall": fc}));
            }
            (!parts.is_empty()).then(|| json!({"role": "model", "parts": parts}))
        }
    }
}

/// The request.
#[must_use]
pub fn request(p: &Provider, req: &ChatRequest<'_>) -> HttpRequest {
    let mut body = json!({
        "contents": req.messages.iter().filter_map(|m| content(m, req.model)).collect::<Vec<_>>(),
        "generationConfig": {
            "maxOutputTokens": req.max_output,
            "thinkingConfig": {"includeThoughts": true},
        },
    });
    if let Some(e) = req.effort {
        body["generationConfig"]["thinkingConfig"]["thinkingLevel"] = json!(level(e));
    }
    if !req.system.is_empty() {
        body["systemInstruction"] = json!({"parts": [{"text": req.system}]});
    }
    if !req.tools.is_empty() {
        // Deferred tools are not sent: generateContent "doesn't support"
        // tool retrieval (Google's tool retrieval page); a found tool is
        // named in its tool result as text.
        body["tools"] = json!([{"functionDeclarations": loaded_tools(req.tools)
            .map(|t| json!({"name": t.name, "description": t.description, "parametersJsonSchema": t.schema}))
            .collect::<Vec<_>>()}]);
        body["toolConfig"] = json!({"functionCallingConfig": {"mode": "AUTO"}});
    }
    HttpRequest::post_json(
        format!(
            "{}/models/{}:streamGenerateContent?alt=sse",
            p.base_url.trim_end_matches('/'),
            req.model
        ),
        &body,
    )
}

/// A Gemini stream being read.
#[derive(Debug)]
pub struct Stream {
    model: String,
    parts: Vec<Map<String, Value>>,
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
            parts: Vec::new(),
            finish: None,
            usage: Usage::default(),
            any: false,
        }
    }

    /// Keep a part: unsigned text of the same kind joins the one before.
    fn keep(&mut self, part: Map<String, Value>) {
        let is_text = part.contains_key("text") && !part.contains_key("thoughtSignature");
        if is_text
            && let Some(last) = self.parts.last_mut()
            && last.contains_key("text")
            && !last.contains_key("thoughtSignature")
            && last.get("thought") == part.get("thought")
        {
            let joined = format!(
                "{}{}",
                last.get("text").and_then(Value::as_str).unwrap_or_default(),
                part.get("text").and_then(Value::as_str).unwrap_or_default()
            );
            last.insert("text".into(), json!(joined));
            return;
        }
        self.parts.push(part);
    }
}

impl Decoder for Stream {
    fn on_event(&mut self, ev: &sse::Event, out: &mut Vec<Event>) -> Result<(), WireError> {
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
        if let Some(u) = v.get("usageMetadata") {
            let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
            let cached = n("cachedContentTokenCount");
            self.usage = Usage {
                input: (n("promptTokenCount") + n("toolUsePromptTokenCount"))
                    .saturating_sub(cached),
                cache_read: cached,
                cache_write: 0,
                output: n("candidatesTokenCount") + n("thoughtsTokenCount"),
            };
        }
        let Some(c) = v
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
        else {
            return Ok(());
        };
        if let Some(f) = c.get("finishReason").and_then(Value::as_str) {
            self.finish = Some(f.to_owned());
        }
        for p in c
            .get("content")
            .and_then(|x| x.get("parts"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(obj) = p.as_object() else { continue };
            if let Some(fc) = obj.get("functionCall") {
                out.push(Event::ToolCall {
                    id: fc
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    name: fc
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                });
            } else if let Some(t) = obj
                .get("text")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
            {
                if obj.get("thought").and_then(Value::as_bool) == Some(true) {
                    out.push(Event::Thinking(t.to_owned()));
                } else {
                    out.push(Event::Text(t.to_owned()));
                }
            }
            self.keep(obj.clone());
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
        let mut calls = 0;
        for p in &self.parts {
            if let Some(fc) = p.get("functionCall") {
                calls += 1;
                parts.push(Part::ToolCall {
                    id: fc
                        .get("id")
                        .and_then(Value::as_str)
                        .map_or_else(|| format!("gemini_{calls}"), str::to_owned),
                    name: fc
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    input: fc.get("args").cloned().unwrap_or_else(|| json!({})),
                });
            } else if let Some(t) = p
                .get("text")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty())
            {
                if p.get("thought").and_then(Value::as_bool) == Some(true) {
                    parts.push(Part::Thinking(t.to_owned()));
                } else {
                    parts.push(Part::Text(t.to_owned()));
                }
            }
        }
        // A blocked answer wins over its calls: a call in a turn that ends
        // in a refusal is never run (OpenStation's choice; Gemini's docs do
        // not say whether a blocked candidate can still hold a call).
        let stop = match self.finish.as_deref() {
            Some(r @ ("SAFETY" | "RECITATION" | "PROHIBITED_CONTENT" | "BLOCKLIST" | "SPII")) => {
                Stop::Refusal {
                    category: Some(r.to_ascii_lowercase()),
                    recommended: None,
                }
            }
            _ if calls > 0 => Stop::ToolUse,
            Some("STOP") | None => Stop::EndTurn,
            Some("MAX_TOKENS") => Stop::MaxTokens,
            Some(o) => Stop::Other(o.to_owned()),
        };
        let value = json!({"role": "model", "parts": self.parts.into_iter().map(Value::Object).collect::<Vec<_>>()});
        Ok(Turn::new(
            Message {
                role: Role::Assistant,
                parts,
                native: Some(Native {
                    kind: super::Kind::Gemini,
                    model: self.model,
                    value,
                }),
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

    const STREAM: &str = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Find it.\",\"thought\":true}],\"role\":\"model\"},\"index\":0}]}\n\n\
data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Looking \"}],\"role\":\"model\"},\"index\":0}]}\n\n\
data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"now.\"}],\"role\":\"model\"},\"index\":0}]}\n\n\
data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"id\":\"fc7\",\"name\":\"find\",\"args\":{\"text\":\"table\"}},\"thoughtSignature\":\"SIG==\"}],\"role\":\"model\"},\"finishReason\":\"STOP\",\"index\":0}],\"usageMetadata\":{\"promptTokenCount\":80,\"cachedContentTokenCount\":30,\"candidatesTokenCount\":20,\"thoughtsTokenCount\":40,\"totalTokenCount\":140},\"modelVersion\":\"gemini-helium\"}\n\n";

    #[test]
    fn signatures_stay_in_their_parts() {
        let mut p = sse::Parser::new();
        let mut s: Box<dyn Decoder> = Box::new(Stream::new("gemini-helium"));
        let mut out = Vec::new();
        for e in p.feed(STREAM.as_bytes()) {
            s.on_event(&e, &mut out).unwrap();
        }
        assert!(out.contains(&Event::Thinking("Find it.".into())));
        let t = s.finish().unwrap();
        assert_eq!(t.stop, Stop::ToolUse);
        assert_eq!(
            t.usage,
            Usage {
                input: 50,
                cache_read: 30,
                cache_write: 0,
                output: 60
            }
        );
        assert_eq!(t.message.text(), "Looking now.");
        let native = t.message.native.clone().unwrap().value;
        let parts = native["parts"].as_array().unwrap();
        assert_eq!(
            parts.len(),
            3,
            "thought, joined text, signed call: {parts:?}"
        );
        assert_eq!(parts[2]["thoughtSignature"], "SIG==");
        let result = Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "fc7".into(),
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
        let msgs = vec![Message::user("hi"), t.message, result];
        let pr = super::super::presets()
            .into_iter()
            .find(|x| x.provider.kind == super::super::Kind::Gemini)
            .unwrap()
            .provider;
        let r = request(
            &pr,
            &ChatRequest {
                model: "gemini-helium",
                system: "sys",
                messages: &msgs,
                tools: &[ToolSpec {
                    name: "find".into(),
                    description: "d".into(),
                    schema: json!({"type": "object"}),
                    deferred: false,
                }],
                max_output: 8192,
                effort: Some(Effort::High),
            },
        );
        assert!(
            r.url
                .ends_with("/models/gemini-helium:streamGenerateContent?alt=sse")
        );
        let b: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(b["contents"][1], native, "replayed as it came");
        assert_eq!(
            b["contents"][2]["parts"][0]["functionResponse"]["id"],
            "fc7"
        );
        assert_eq!(
            b["contents"][2]["parts"][0]["functionResponse"]["parts"][0]["inlineData"]["mimeType"],
            "image/png"
        );
        assert_eq!(
            b["generationConfig"]["thinkingConfig"]["thinkingLevel"],
            "HIGH"
        );
        assert_eq!(
            b["tools"][0]["functionDeclarations"][0]["parametersJsonSchema"]["type"],
            "object"
        );
        assert_eq!(b["systemInstruction"]["parts"][0]["text"], "sys");
    }

    #[test]
    fn a_blocked_turn_with_a_call_is_a_refusal() {
        let stream = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"id\":\"fc1\",\"name\":\"target.create\",\"args\":{}}}],\"role\":\"model\"},\"finishReason\":\"SAFETY\",\"index\":0}],\"modelVersion\":\"gemini-helium\"}\n\n";
        let mut p = sse::Parser::new();
        let mut s: Box<dyn Decoder> = Box::new(Stream::new("gemini-helium"));
        let mut out = Vec::new();
        for e in p.feed(stream.as_bytes()) {
            s.on_event(&e, &mut out).unwrap();
        }
        let t = s.finish().unwrap();
        assert_eq!(
            t.stop,
            Stop::Refusal {
                category: Some("safety".into()),
                recommended: None
            },
            "the refusal wins over the call"
        );
    }
}
