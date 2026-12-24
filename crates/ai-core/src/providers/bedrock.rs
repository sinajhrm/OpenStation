//! Amazon Bedrock: the Converse wire format for every model on Bedrock, and
//! the reader for Claude's answers through InvokeModel.
//!
//! Written from AWS's Bedrock runtime API reference (`ConverseStream`,
//! `InvokeModelWithResponseStream`, `OutputConfig`), botocore's
//! `bedrock-runtime/2023-09-30/service-2.json` shapes, AWS's prompt
//! caching and adaptive-thinking pages and Anthropic's Bedrock page, as the
//! M8 stage 3 brief quotes them (docs/decisions.md, package M8-3b-4).
//! Nothing here was checked against a live Bedrock account.
//!
//! **Converse** (`POST {base}/model/{id}/converse-stream`):
//!
//! - user content as `text`, `image` (`format` png, jpeg, gif or webp, the
//!   picture's base64 as `source.bytes`) and `toolResult` blocks, tool
//!   results first; the model's own turn replayed exactly as it came when
//!   the next request goes to the same model, else its text and `toolUse`
//!   blocks;
//! - `system`, `toolConfig` (`toolSpec` with `inputSchema.json`, `toolChoice`
//!   `auto`; deferred tools left out, found tools named as text),
//!   `inferenceConfig.maxTokens`;
//! - cache points (`{"cachePoint": {"type": "default"}}`) after the tools,
//!   the system prompt and the last two user messages on Claude (at most 4),
//!   after the system prompt and the last two user messages on Amazon Nova
//!   (no tools point), none on other models ("Converse doesn't support
//!   explicit caching for this model" on the GPT rows);
//! - Claude's adaptive thinking and effort inside
//!   `additionalModelRequestFields` ("pass the `thinking` and `effort`
//!   parameters inside `additionalModelRequestFields`"), another model's
//!   effort as `outputConfig.effort`.
//!
//! The answer is an AWS event stream ([`crate::eventstream`]) whose events
//! are named by the stream's members: `messageStart`, `contentBlockStart`
//! (a tool call), `contentBlockDelta` (text, tool input, reasoning text and
//! its signature), `contentBlockStop`, `messageStop` (the stop reason),
//! `metadata` (usage; `inputTokens` counts no cached tokens) and the
//! exceptions.
//!
//! **Claude through InvokeModel** takes the Anthropic body
//! ([`super::anthropic::Surface::BedrockInvoke`]); its answer is an event
//! stream of `chunk` events whose `bytes` hold the Anthropic stream's
//! events in base64, read here by [`InvokeStream`] with the Anthropic
//! decoder.

use super::{Decoder, Provider, WireError, anthropic, base_model, label};
use crate::chat::{
    ChatRequest, Event, Message, Native, Part, Role, Stop, Turn, Usage, loaded_tools,
    tool_refs_text,
};
use crate::http::HttpRequest;
use crate::sse;
use serde_json::{Value, json};

/// The base address of Amazon Bedrock's runtime in a region:
/// `https://bedrock-runtime.<region>.amazonaws.com` (the host of AWS's
/// Bedrock API-key example; Converse and InvokeModel both go there).
///
/// # Errors
/// The region is not a region name (lower-case letters, digits and
/// hyphens).
pub fn runtime_base_url(region: &str) -> Result<String, String> {
    let r = region.trim();
    if r.is_empty()
        || !r
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(format!(
            "the AWS region {region:?} cannot be used: only lower-case letters, digits and \
             hyphens (us-east-1, eu-central-1)"
        ));
    }
    // ASSUMPTION: A-c12 of the M8 stage 3 brief: only the `amazonaws.com`
    // partitions (commercial and GovCloud); China's `amazonaws.com.cn` is
    // not built (docs/decisions.md, package M8-3b-4).
    Ok(format!("https://bedrock-runtime.{r}.amazonaws.com"))
}

/// Where Converse takes cache points for a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Caching {
    /// None (GPT and the other models AWS lists without explicit caching).
    None,
    /// System prompt and messages only (Amazon Nova).
    NoTools,
    /// Tools, system prompt and messages (Claude).
    All,
}

/// The cache points a model takes: Claude's rows list "`system`,
/// `messages`, and `tools`", Amazon Nova's `system` and `messages` (AWS's
/// prompt caching page, as the brief reads it).
fn caching(model: &str) -> Caching {
    let base = base_model(model);
    if base.starts_with("claude-") {
        Caching::All
    } else if base.starts_with("amazon.nova") {
        Caching::NoTools
    } else {
        Caching::None
    }
}

fn cache_point() -> Value {
    json!({"cachePoint": {"type": "default"}})
}

/// Converse's `ImageFormat` for a picture's media type.
fn image_format(media_type: &str) -> Option<&'static str> {
    match media_type.trim().to_ascii_lowercase().as_str() {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" => Some("jpeg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        _ => None,
    }
}

/// A picture as a Converse block. A format Converse does not take is said
/// in words instead (OpenStation's own pictures are PNG).
fn image(media_type: &str, data: &str) -> Value {
    match image_format(media_type) {
        Some(format) => json!({"image": {"format": format, "source": {"bytes": data}}}),
        None => json!({
            "text": format!("(a picture in {media_type}, which Amazon Bedrock does not take)")
        }),
    }
}

fn user_block(p: &Part) -> Option<Value> {
    match p {
        Part::Text(t) if !t.is_empty() => Some(json!({"text": t})),
        Part::Image { media_type, data } => Some(image(media_type, data)),
        Part::ToolResult {
            id,
            parts,
            is_error,
            ..
        } => {
            let mut content: Vec<Value> = parts
                .iter()
                .filter_map(|q| match q {
                    Part::Text(t) if !t.is_empty() => Some(json!({"text": t})),
                    Part::Image { media_type, data } => Some(image(media_type, data)),
                    // Found tools in words: Converse has no tool references.
                    Part::ToolRefs(names) => Some(json!({"text": tool_refs_text(names)})),
                    _ => None,
                })
                .collect();
            if content.is_empty() {
                content.push(json!({"text": "(no output)"}));
            }
            Some(json!({"toolResult": {
                "toolUseId": id,
                "content": content,
                "status": if *is_error { "error" } else { "success" },
            }}))
        }
        _ => None,
    }
}

/// A message as Converse carries it.
fn message(m: &Message, model: &str) -> Value {
    match m.role {
        Role::User => {
            // Tool results come first in their message.
            let mut parts: Vec<&Part> = m.parts.iter().collect();
            parts.sort_by_key(|p| !matches!(p, Part::ToolResult { .. }));
            json!({"role": "user", "content": parts.into_iter().filter_map(user_block).collect::<Vec<_>>()})
        }
        Role::Assistant => {
            // The model's own turn goes back exactly as it came (reasoning
            // with its signature), to the same model only.
            if let Some(n) = &m.native
                && n.kind == super::Kind::BedrockConverse
                && n.model == model
                && n.value.as_array().is_some_and(|a| !a.is_empty())
            {
                return json!({"role": "assistant", "content": n.value});
            }
            let content: Vec<Value> = m
                .parts
                .iter()
                .filter_map(|p| match p {
                    Part::Text(t) if !t.is_empty() => Some(json!({"text": t})),
                    Part::ToolCall { id, name, input } => {
                        Some(json!({"toolUse": {"toolUseId": id, "name": name, "input": input}}))
                    }
                    _ => None,
                })
                .collect();
            json!({"role": "assistant", "content": content})
        }
    }
}

/// The Converse request.
#[must_use]
pub fn request(p: &Provider, req: &ChatRequest<'_>) -> HttpRequest {
    let cache = caching(req.model);
    let mut messages: Vec<Value> = req.messages.iter().map(|m| message(m, req.model)).collect();
    if cache != Caching::None {
        // One cache point after the last user message and one after the
        // user message before it: the second keeps the earlier write
        // reachable when a tool round adds more blocks than the cache
        // looks back over ("about 20 content blocks").
        for content in messages
            .iter_mut()
            .rev()
            .filter(|m| m.get("role").and_then(Value::as_str) == Some("user"))
            .filter_map(|m| m.get_mut("content").and_then(Value::as_array_mut))
            .filter(|c| !c.is_empty())
            .take(2)
        {
            content.push(cache_point());
        }
    }
    let mut body = json!({
        "messages": messages,
        "inferenceConfig": {"maxTokens": req.max_output},
    });
    if !req.system.is_empty() {
        let mut system = vec![json!({"text": req.system})];
        if cache != Caching::None {
            system.push(cache_point());
        }
        body["system"] = json!(system);
    }
    if !req.tools.is_empty() {
        // Deferred tools are not sent, as on the other formats without
        // deferred loading: the briefs source no tool search for Converse,
        // only its `toolConfig` shape, so a found tool is named in its tool
        // result as text (docs/decisions.md, package M8-2a5a).
        let mut tools: Vec<Value> = loaded_tools(req.tools)
            .map(|t| {
                json!({"toolSpec": {
                    "name": t.name,
                    "description": t.description,
                    "inputSchema": {"json": t.schema},
                }})
            })
            .collect();
        if cache == Caching::All {
            tools.push(cache_point());
        }
        body["toolConfig"] = json!({"tools": tools, "toolChoice": {"auto": {}}});
    }
    let claude = base_model(req.model).starts_with("claude-");
    if claude {
        if anthropic::adaptive(req.model) {
            // ASSUMPTION: A-c3 of the M8 stage 3 brief: AWS shows
            // `display: "summarized"` for InvokeModel only; it is sent
            // through Converse too (without it Claude 5 returns no thinking
            // text, which is harmless) (docs/decisions.md, package M8-3b-4).
            let mut extra = json!({"thinking": {"type": "adaptive", "display": "summarized"}});
            if let Some(e) = req.effort {
                extra["output_config"] = json!({"effort": e.id()});
            }
            body["additionalModelRequestFields"] = extra;
        }
    } else if let Some(e) = req.effort {
        // ASSUMPTION: A-c16 of the M8 stage 3 brief: which models other
        // than Claude take `outputConfig.effort` is not documented per
        // model, so it goes only when the user set an effort
        // (docs/decisions.md, package M8-3b-4).
        body["outputConfig"] = json!({"effort": e.id()});
    }
    HttpRequest::post_json(
        format!(
            "{}/model/{}/converse-stream",
            p.base_url.trim_end_matches('/'),
            label(req.model)
        ),
        &body,
    )
}

/// The exceptions of a Converse stream worth another try: AWS's reference
/// says "Retry your request" for `internalServerException` and
/// `modelStreamErrorException`; `serviceUnavailableException` (503) and
/// `throttlingException` (429) are the statuses the client retries.
const CONVERSE_RETRY: [&str; 4] = [
    "throttlingException",
    "internalServerException",
    "serviceUnavailableException",
    "modelStreamErrorException",
];

/// InvokeModelWithResponseStream's: Converse's and `modelTimeoutException`
/// (408).
const INVOKE_RETRY: [&str; 5] = [
    "throttlingException",
    "internalServerException",
    "serviceUnavailableException",
    "modelStreamErrorException",
    "modelTimeoutException",
];

/// An exception in the stream as an error (the event-stream reader gives it
/// as an `exception` event with `"__type"` set to the exception's name).
// ASSUMPTION: A-c5 of the M8 stage 3 brief: an exception's payload is a
// JSON object with `message` (the shapes `ThrottlingException {message}`,
// `ModelStreamErrorException {message, originalStatusCode,
// originalMessage}`); not seen on the wire (docs/decisions.md, package
// M8-3b-4).
fn exception(v: &Value, retry: &[&str]) -> WireError {
    let kind = v
        .get("__type")
        .and_then(Value::as_str)
        .filter(|k| !k.is_empty())
        .unwrap_or("exception");
    // A namespaced name (`com.amazon…#ThrottlingException`) is read by its
    // last part; the stream names members (`throttlingException`), a
    // response header names shapes (`ThrottlingException`): both match.
    let name = kind.rsplit('#').next().unwrap_or(kind);
    let said = v
        .get("message")
        .or_else(|| v.get("Message"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| !m.is_empty());
    let message = match said {
        Some(m) => format!("{m} ({name})"),
        None => format!("Amazon Bedrock ended the answer with {name}"),
    };
    WireError {
        message,
        retryable: retry.iter().any(|r| r.eq_ignore_ascii_case(name)),
    }
}

/// A content block being streamed.
#[derive(Debug)]
enum Block {
    /// Text.
    Text(String),
    /// Reasoning: its text and signature, or the redacted form (base64).
    Reasoning {
        text: String,
        signature: String,
        redacted: String,
    },
    /// A tool call; its input arrives as JSON text in pieces.
    ToolUse {
        id: String,
        name: String,
        json: String,
        input: Option<Value>,
    },
}

impl Block {
    fn reasoning() -> Self {
        Self::Reasoning {
            text: String::new(),
            signature: String::new(),
            redacted: String::new(),
        }
    }

    /// The tool input, read once from its JSON text: empty is `{}`, and a
    /// truncated or invalid input stays as text (the engine refuses it and
    /// the model is told), as the Anthropic decoder does.
    fn close(&mut self) {
        if let Self::ToolUse { json, input, .. } = self
            && input.is_none()
        {
            *input = Some(if json.trim().is_empty() {
                json!({})
            } else {
                serde_json::from_str(json).unwrap_or_else(|_| json!({"_unparsed": json}))
            });
        }
    }
}

/// A Converse stream being read.
#[derive(Debug)]
pub struct ConverseStream {
    model: String,
    blocks: Vec<(u64, Block)>,
    usage: Usage,
    stop: Option<Stop>,
    started: bool,
}

impl ConverseStream {
    /// A stream from `model`.
    #[must_use]
    pub fn new(model: &str) -> Self {
        Self {
            model: model.to_owned(),
            blocks: Vec::new(),
            usage: Usage::default(),
            stop: None,
            started: false,
        }
    }

    fn block(&mut self, index: u64) -> Option<&mut Block> {
        self.blocks
            .iter_mut()
            .find(|(i, _)| *i == index)
            .map(|(_, b)| b)
    }

    /// The block at `index`, begun as `new()` when this is its first
    /// event (text and reasoning blocks have no start event: the
    /// `ContentBlockStart` union holds only `image`, `toolResult` and
    /// `toolUse`).
    fn block_or(&mut self, index: u64, new: fn() -> Block) -> &mut Block {
        let at = match self.blocks.iter().position(|(i, _)| *i == index) {
            Some(at) => at,
            None => {
                self.blocks.push((index, new()));
                self.blocks.len() - 1
            }
        };
        &mut self.blocks[at].1
    }
}

/// Converse's stop reason (botocore's `StopReason`) as OpenStation's.
fn stop_of(reason: &str) -> Stop {
    match reason {
        "end_turn" | "stop_sequence" => Stop::EndTurn,
        "tool_use" => Stop::ToolUse,
        "max_tokens" | "model_context_window_exceeded" => Stop::MaxTokens,
        // A guardrail or the content filter declined: nothing in the turn
        // is run or kept.
        "guardrail_intervened" | "content_filtered" => Stop::Refusal {
            category: Some(reason.to_owned()),
            recommended: None,
        },
        other => Stop::Other(other.to_owned()),
    }
}

impl Decoder for ConverseStream {
    fn on_event(&mut self, ev: &sse::Event, out: &mut Vec<Event>) -> Result<(), WireError> {
        // ASSUMPTION: A-c4 of the M8 stage 3 brief: fields not read here
        // (padding, members added later) are ignored (docs/decisions.md,
        // package M8-3b-4).
        let Ok(v) = serde_json::from_str::<Value>(&ev.data) else {
            return Ok(());
        };
        let index = v.get("contentBlockIndex").and_then(Value::as_u64);
        let text = |o: &Value, k: &str| o.get(k).and_then(Value::as_str).map(str::to_owned);
        match ev.event.as_str() {
            "messageStart" => self.started = true,
            "contentBlockStart" => {
                self.started = true;
                let Some(i) = index else { return Ok(()) };
                if let Some(tu) = v.get("start").and_then(|s| s.get("toolUse")) {
                    let id = text(tu, "toolUseId").unwrap_or_default();
                    let name = text(tu, "name").unwrap_or_default();
                    out.push(Event::ToolCall {
                        id: id.clone(),
                        name: name.clone(),
                    });
                    self.blocks.push((
                        i,
                        Block::ToolUse {
                            id,
                            name,
                            json: String::new(),
                            input: None,
                        },
                    ));
                }
            }
            "contentBlockDelta" => {
                self.started = true;
                let (Some(i), Some(d)) = (index, v.get("delta")) else {
                    return Ok(());
                };
                if let Some(t) = text(d, "text") {
                    if let Block::Text(cur) = self.block_or(i, || Block::Text(String::new())) {
                        cur.push_str(&t);
                        if !t.is_empty() {
                            out.push(Event::Text(t));
                        }
                    }
                } else if let Some(tu) = d.get("toolUse") {
                    if let (Some(piece), Some(Block::ToolUse { json, .. })) =
                        (text(tu, "input"), self.block(i))
                    {
                        json.push_str(&piece);
                    }
                } else if let Some(r) = d.get("reasoningContent")
                    && let Block::Reasoning {
                        text: t,
                        signature,
                        redacted,
                    } = self.block_or(i, Block::reasoning)
                {
                    if let Some(more) = text(r, "text") {
                        t.push_str(&more);
                        if !more.is_empty() {
                            out.push(Event::Thinking(more));
                        }
                    }
                    if let Some(more) = text(r, "signature") {
                        signature.push_str(&more);
                    }
                    if let Some(more) = text(r, "redactedContent") {
                        redacted.push_str(&more);
                    }
                }
            }
            "contentBlockStop" => {
                if let Some(b) = index.and_then(|i| self.block(i)) {
                    b.close();
                }
            }
            "messageStop" => {
                if let Some(r) = v.get("stopReason").and_then(Value::as_str) {
                    self.stop = Some(stop_of(r));
                }
            }
            "metadata" => {
                if let Some(u) = v.get("usage") {
                    let n = |k: &str| u.get(k).and_then(Value::as_u64).unwrap_or(0);
                    // "the `inputTokens` field represents only the
                    // non-cached input tokens".
                    self.usage = Usage {
                        input: n("inputTokens"),
                        cache_read: n("cacheReadInputTokens"),
                        cache_write: n("cacheWriteInputTokens"),
                        output: n("outputTokens"),
                    };
                }
            }
            "exception" => return Err(exception(&v, &CONVERSE_RETRY)),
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
        for (_, mut b) in blocks {
            b.close();
            match b {
                Block::Text(t) => {
                    if !t.is_empty() {
                        native.push(json!({"text": t}));
                        parts.push(Part::Text(t));
                    }
                }
                Block::Reasoning {
                    text,
                    signature,
                    redacted,
                } => {
                    if !redacted.is_empty() && text.is_empty() {
                        native.push(json!({"reasoningContent": {"redactedContent": redacted}}));
                        continue;
                    }
                    let mut r = json!({"text": text});
                    if !signature.is_empty() {
                        r["signature"] = json!(signature);
                    }
                    native.push(json!({"reasoningContent": {"reasoningText": r}}));
                    if !text.is_empty() {
                        parts.push(Part::Thinking(text));
                    }
                }
                Block::ToolUse {
                    id, name, input, ..
                } => {
                    let input = input.unwrap_or_else(|| json!({}));
                    native
                        .push(json!({"toolUse": {"toolUseId": id, "name": name, "input": input}}));
                    parts.push(Part::ToolCall { id, name, input });
                }
            }
        }
        let stop = self
            .stop
            .unwrap_or(Stop::Other("no stop reason".to_owned()));
        Ok(Turn::new(
            Message {
                role: Role::Assistant,
                parts,
                native: Some(Native {
                    kind: super::Kind::BedrockConverse,
                    model: self.model,
                    value: Value::Array(native),
                }),
            },
            self.usage,
            stop,
        ))
    }
}

/// Claude's answer through InvokeModelWithResponseStream: each `chunk`
/// event carries one event of the Anthropic stream, base64 in `bytes`
/// (`PayloadPart {bytes}`; a blob in JSON is "base64 encoded"), read by the
/// Anthropic decoder; the turn is the Anthropic decoder's.
#[derive(Debug)]
pub struct InvokeStream {
    inner: anthropic::Stream,
}

impl InvokeStream {
    /// A stream from `model`.
    #[must_use]
    pub fn new(model: &str) -> Self {
        Self {
            inner: anthropic::Stream::new(model),
        }
    }
}

impl Decoder for InvokeStream {
    fn on_event(&mut self, ev: &sse::Event, out: &mut Vec<Event>) -> Result<(), WireError> {
        match ev.event.as_str() {
            "chunk" => {
                let unreadable = |why: &str| WireError {
                    message: format!("a part of Amazon Bedrock's answer could not be read: {why}"),
                    retryable: false,
                };
                let v: Value =
                    serde_json::from_str(&ev.data).map_err(|_| unreadable("it is not JSON"))?;
                let Some(b64) = v.get("bytes").and_then(Value::as_str) else {
                    return Ok(());
                };
                let bytes = crate::crypto::b64_decode(b64)
                    .ok_or_else(|| unreadable("its bytes are not base64"))?;
                let data = String::from_utf8(bytes)
                    .map_err(|_| unreadable("its bytes are not UTF-8 text"))?;
                let kind = serde_json::from_str::<Value>(&data)
                    .ok()
                    .and_then(|e| e.get("type").and_then(Value::as_str).map(str::to_owned))
                    .unwrap_or_default();
                self.inner.on_event(&sse::Event { event: kind, data }, out)
            }
            "exception" => {
                let v: Value = serde_json::from_str(&ev.data).unwrap_or_default();
                Err(exception(&v, &INVOKE_RETRY))
            }
            _ => Ok(()),
        }
    }

    fn finish(self: Box<Self>) -> Result<Turn, WireError> {
        Box::new(self.inner).finish()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::chat::{Effort, ToolSpec};
    use crate::eventstream::{self, Value as H};
    use crate::providers::{Auth, AwsSource, Kind, Route, presets};

    fn converse() -> Provider {
        presets()
            .into_iter()
            .map(|p| p.provider)
            .find(|p| p.kind == Kind::BedrockConverse)
            .unwrap()
    }

    fn tools() -> Vec<ToolSpec> {
        ["find", "describe"]
            .map(|n| ToolSpec {
                name: n.to_owned(),
                description: format!("The {n} tool."),
                schema: json!({"type": "object"}),
                deferred: false,
            })
            .to_vec()
    }

    fn body(p: &Provider, model: &str, msgs: &[Message], effort: Option<Effort>) -> Value {
        let tools = tools();
        let r = super::super::request(
            p,
            &ChatRequest {
                model,
                system: "You are OpenStation's assistant.",
                messages: msgs,
                tools: &tools,
                max_output: 4096,
                effort,
            },
        );
        serde_json::from_slice(&r.body).unwrap()
    }

    fn count_points(v: &Value) -> usize {
        match v {
            Value::Object(o) => {
                usize::from(o.contains_key("cachePoint"))
                    + o.values().map(count_points).sum::<usize>()
            }
            Value::Array(a) => a.iter().map(count_points).sum(),
            _ => 0,
        }
    }

    /// A tool round: question, the model's turn with a call, the result
    /// (with a picture), the follow-up.
    fn round() -> Vec<Message> {
        vec![
            Message::user("Where is the table?"),
            Message {
                role: Role::Assistant,
                parts: vec![
                    Part::Text("Looking.".into()),
                    Part::ToolCall {
                        id: "tooluse_1".into(),
                        name: "find".into(),
                        input: json!({"text": "table"}),
                    },
                ],
                native: None,
            },
            Message {
                role: Role::User,
                parts: vec![
                    Part::Text("and show it".into()),
                    Part::ToolResult {
                        id: "tooluse_1".into(),
                        name: "find".into(),
                        parts: vec![
                            Part::Text("Table_1 at 1500,0,0".into()),
                            Part::Image {
                                media_type: "image/png".into(),
                                data: "iVBORw0KGgo=".into(),
                            },
                        ],
                        is_error: false,
                    },
                    Part::ToolResult {
                        id: "tooluse_2".into(),
                        name: "describe".into(),
                        parts: vec![],
                        is_error: true,
                    },
                ],
                native: None,
            },
        ]
    }

    #[test]
    fn converse_request_maps_system_tools_images_results_and_cache_points() {
        let p = converse();
        let r = super::super::request(
            &p,
            &ChatRequest {
                model: "us.anthropic.claude-sonnet-4-6",
                system: "sys",
                messages: &round(),
                tools: &tools(),
                max_output: 4096,
                effort: None,
            },
        );
        assert!(
            r.url
                .ends_with("/model/us.anthropic.claude-sonnet-4-6/converse-stream"),
            "{}",
            r.url
        );
        assert!(
            r.url
                .starts_with("https://bedrock-runtime.us-east-1.amazonaws.com/")
        );
        assert!(
            r.headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v == "application/json")
        );
        // The only header the format adds (no Accept, unlike InvokeModel).
        assert_eq!(r.headers.len(), 1, "{:?}", r.headers);
        let b: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(
            b["system"],
            json!([{"text": "sys"}, {"cachePoint": {"type": "default"}}])
        );
        assert_eq!(b["inferenceConfig"], json!({"maxTokens": 4096}));
        assert_eq!(b["toolConfig"]["toolChoice"], json!({"auto": {}}));
        let t = b["toolConfig"]["tools"].as_array().unwrap();
        assert_eq!(t.len(), 3);
        assert_eq!(
            t[0],
            json!({"toolSpec": {"name": "find", "description": "The find tool.",
                "inputSchema": {"json": {"type": "object"}}}})
        );
        assert_eq!(t[2], json!({"cachePoint": {"type": "default"}}));
        let m = b["messages"].as_array().unwrap();
        assert_eq!(m.len(), 3);
        // The question: text, then the second message point.
        assert_eq!(
            m[0]["content"],
            json!([{"text": "Where is the table?"}, {"cachePoint": {"type": "default"}}])
        );
        // The model's turn written by another format: text and toolUse.
        assert_eq!(
            m[1],
            json!({"role": "assistant", "content": [{"text": "Looking."},
                {"toolUse": {"toolUseId": "tooluse_1", "name": "find", "input": {"text": "table"}}}]})
        );
        // The results first, then the text, then the last point.
        let c = m[2]["content"].as_array().unwrap();
        assert_eq!(c.len(), 4);
        assert_eq!(
            c[0],
            json!({"toolResult": {"toolUseId": "tooluse_1", "status": "success", "content": [
                {"text": "Table_1 at 1500,0,0"},
                {"image": {"format": "png", "source": {"bytes": "iVBORw0KGgo="}}}]}})
        );
        assert_eq!(
            c[1],
            json!({"toolResult": {"toolUseId": "tooluse_2", "status": "error",
                "content": [{"text": "(no output)"}]}})
        );
        assert_eq!(c[2], json!({"text": "and show it"}));
        assert_eq!(c[3], json!({"cachePoint": {"type": "default"}}));
        // Four points in all: tools, system, the last two user messages.
        assert_eq!(count_points(&b), 4);
        // Picture formats.
        for (mt, f) in [
            ("image/png", Some("png")),
            ("image/jpeg", Some("jpeg")),
            ("image/gif", Some("gif")),
            ("image/webp", Some("webp")),
            ("image/bmp", None),
        ] {
            assert_eq!(image_format(mt), f, "{mt}");
        }
        assert!(
            image("image/bmp", "AA==")["text"]
                .as_str()
                .unwrap()
                .contains("image/bmp")
        );
        // Amazon Nova: system and messages, no tools point.
        let nova = body(&p, "us.amazon.nova-pro-v1:0", &round(), None);
        assert_eq!(count_points(&nova), 3);
        assert_eq!(nova["toolConfig"]["tools"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn converse_claude_gets_adaptive_thinking_and_effort() {
        let p = converse();
        let b = body(
            &p,
            "global.anthropic.claude-opus-5-5",
            &[Message::user("q")],
            Some(Effort::High),
        );
        assert_eq!(
            b["additionalModelRequestFields"],
            json!({"thinking": {"type": "adaptive", "display": "summarized"},
                "output_config": {"effort": "high"}})
        );
        assert!(b.get("outputConfig").is_none());
        // No effort set: thinking only.
        let b = body(
            &p,
            "us.anthropic.claude-sonnet-4-6",
            &[Message::user("q")],
            None,
        );
        assert_eq!(
            b["additionalModelRequestFields"],
            json!({"thinking": {"type": "adaptive", "display": "summarized"}})
        );
        // An older Claude takes neither, effort or not.
        let b = body(
            &p,
            "us.anthropic.claude-haiku-4-5-20251001-v1:0",
            &[Message::user("q")],
            Some(Effort::Low),
        );
        assert!(b.get("additionalModelRequestFields").is_none());
        assert!(b.get("outputConfig").is_none());
    }

    #[test]
    fn converse_gpt_gets_no_cache_points() {
        let b = body(&converse(), "openai.gpt-oss-120b-1:0", &round(), None);
        assert_eq!(count_points(&b), 0, "{b}");
        assert_eq!(
            b["system"],
            json!([{"text": "You are OpenStation's assistant."}])
        );
        assert!(b.get("additionalModelRequestFields").is_none());
    }

    #[test]
    fn converse_other_model_effort_goes_to_output_config() {
        let p = converse();
        let b = body(
            &p,
            "openai.gpt-oss-120b-1:0",
            &[Message::user("q")],
            Some(Effort::XHigh),
        );
        assert_eq!(b["outputConfig"], json!({"effort": "xhigh"}));
        assert!(b.get("additionalModelRequestFields").is_none());
        // No effort set: nothing.
        let b = body(&p, "openai.gpt-oss-120b-1:0", &[Message::user("q")], None);
        assert!(b.get("outputConfig").is_none());
    }

    /// An event of a Converse stream as the service frames it.
    fn event(name: &str, payload: &Value) -> Vec<u8> {
        eventstream::encode(
            &[
                (":message-type", H::Str("event".into())),
                (":event-type", H::Str(name.into())),
                (":content-type", H::Str("application/json".into())),
            ],
            payload.to_string().as_bytes(),
        )
        .unwrap()
    }

    fn exception_message(name: &str, payload: &Value) -> Vec<u8> {
        eventstream::encode(
            &[
                (":message-type", H::Str("exception".into())),
                (":exception-type", H::Str(name.into())),
                (":content-type", H::Str("application/json".into())),
            ],
            payload.to_string().as_bytes(),
        )
        .unwrap()
    }

    /// The bytes read in pieces of 5, through the event-stream reader, into
    /// `d`: the events it sent and the turn, or the first error.
    fn read(d: Box<dyn Decoder>, bytes: &[u8]) -> Result<(Vec<Event>, Turn), WireError> {
        let mut d = d;
        let mut parser = eventstream::Parser::new();
        let mut out = Vec::new();
        for piece in bytes.chunks(5) {
            for m in parser.feed(piece).unwrap() {
                d.on_event(&eventstream::to_sse(&m), &mut out)?;
            }
        }
        parser.finish().unwrap();
        Ok((out, d.finish()?))
    }

    /// A Converse answer built from the documented member names: reasoning
    /// with its signature, text in two deltas, a tool call whose input
    /// arrives in two pieces, the stop and the usage with cache tokens.
    fn converse_answer() -> Vec<u8> {
        [
            event("messageStart", &json!({"role": "assistant"})),
            event(
                "contentBlockDelta",
                &json!({"contentBlockIndex": 0, "delta": {"reasoningContent": {"text": "Find the table first."}}}),
            ),
            event(
                "contentBlockDelta",
                &json!({"contentBlockIndex": 0, "delta": {"reasoningContent": {"signature": "sig_1"}}}),
            ),
            event("contentBlockStop", &json!({"contentBlockIndex": 0})),
            event(
                "contentBlockDelta",
                &json!({"contentBlockIndex": 1, "delta": {"text": "Looking "}}),
            ),
            event(
                "contentBlockDelta",
                &json!({"contentBlockIndex": 1, "delta": {"text": "it up."}, "p": "abcdefgh"}),
            ),
            event("contentBlockStop", &json!({"contentBlockIndex": 1})),
            event(
                "contentBlockStart",
                &json!({"contentBlockIndex": 2, "start": {"toolUse": {"toolUseId": "tooluse_A", "name": "find"}}}),
            ),
            event(
                "contentBlockDelta",
                &json!({"contentBlockIndex": 2, "delta": {"toolUse": {"input": "{\"text\": \"ta"}}}),
            ),
            event(
                "contentBlockDelta",
                &json!({"contentBlockIndex": 2, "delta": {"toolUse": {"input": "ble\"}"}}}),
            ),
            event("contentBlockStop", &json!({"contentBlockIndex": 2})),
            event("messageStop", &json!({"stopReason": "tool_use"})),
            event(
                "metadata",
                &json!({"usage": {"inputTokens": 120, "outputTokens": 45, "totalTokens": 2265,
                    "cacheReadInputTokens": 100, "cacheWriteInputTokens": 2000},
                    "metrics": {"latencyMs": 812}}),
            ),
        ]
        .concat()
    }

    #[test]
    fn converse_stream_fixture_becomes_a_turn() {
        let model = "us.anthropic.claude-sonnet-4-6";
        let (events, turn) =
            read(Box::new(ConverseStream::new(model)), &converse_answer()).unwrap();
        assert_eq!(
            events,
            [
                Event::Thinking("Find the table first.".into()),
                Event::Text("Looking ".into()),
                Event::Text("it up.".into()),
                Event::ToolCall {
                    id: "tooluse_A".into(),
                    name: "find".into()
                },
            ]
        );
        assert_eq!(turn.stop, Stop::ToolUse);
        assert_eq!(
            turn.usage,
            Usage {
                input: 120,
                cache_read: 100,
                cache_write: 2000,
                output: 45
            }
        );
        assert_eq!(turn.message.text(), "Looking it up.");
        assert_eq!(
            turn.message.parts,
            [
                Part::Thinking("Find the table first.".into()),
                Part::Text("Looking it up.".into()),
                Part::ToolCall {
                    id: "tooluse_A".into(),
                    name: "find".into(),
                    input: json!({"text": "table"})
                },
            ]
        );
        let native = turn.message.native.as_ref().unwrap();
        assert_eq!(native.kind, Kind::BedrockConverse);
        assert_eq!(native.model, model);
        assert_eq!(
            native.value,
            json!([
                {"reasoningContent": {"reasoningText": {"text": "Find the table first.", "signature": "sig_1"}}},
                {"text": "Looking it up."},
                {"toolUse": {"toolUseId": "tooluse_A", "name": "find", "input": {"text": "table"}}},
            ])
        );
        // A stream with nothing in it is no turn (and may be tried again).
        let e = read(Box::new(ConverseStream::new(model)), &[]).unwrap_err();
        assert!(e.retryable);
        // A truncated tool input stays as text; a redacted reasoning block
        // is kept for the replay and shows nothing.
        let odd = [
            event("messageStart", &json!({"role": "assistant"})),
            event(
                "contentBlockDelta",
                &json!({"contentBlockIndex": 0, "delta": {"reasoningContent": {"redactedContent": "UkVE"}}}),
            ),
            event(
                "contentBlockStart",
                &json!({"contentBlockIndex": 1, "start": {"toolUse": {"toolUseId": "t", "name": "find"}}}),
            ),
            event(
                "contentBlockDelta",
                &json!({"contentBlockIndex": 1, "delta": {"toolUse": {"input": "{\"te"}}}),
            ),
            event("messageStop", &json!({"stopReason": "max_tokens"})),
        ]
        .concat();
        let (events, turn) = read(Box::new(ConverseStream::new(model)), &odd).unwrap();
        assert!(!events.iter().any(|e| matches!(e, Event::Thinking(_))));
        assert_eq!(turn.stop, Stop::MaxTokens);
        let (_, _, input) = turn.message.tool_calls().next().unwrap();
        assert_eq!(input, &json!({"_unparsed": "{\"te"}));
        assert_eq!(
            turn.message.native.unwrap().value[0],
            json!({"reasoningContent": {"redactedContent": "UkVE"}})
        );
    }

    #[test]
    fn converse_parallel_tool_calls_come_back_in_order() {
        let model = "us.anthropic.claude-sonnet-4-6";
        let start = |i: u64, id: &str, name: &str| {
            event(
                "contentBlockStart",
                &json!({"contentBlockIndex": i, "start": {"toolUse": {"toolUseId": id, "name": name}}}),
            )
        };
        let piece = |i: u64, s: &str| {
            event(
                "contentBlockDelta",
                &json!({"contentBlockIndex": i, "delta": {"toolUse": {"input": s}}}),
            )
        };
        let stop = |i: u64| event("contentBlockStop", &json!({"contentBlockIndex": i}));
        let bytes = [
            event("messageStart", &json!({"role": "assistant"})),
            event(
                "contentBlockDelta",
                &json!({"contentBlockIndex": 0, "delta": {"text": "Looking both up."}}),
            ),
            stop(0),
            start(1, "tooluse_A", "find"),
            start(2, "tooluse_B", "describe"),
            piece(2, "{\"name\": "),
            piece(1, "{\"text\": "),
            piece(1, "\"the table\"}"),
            piece(2, "\"Path_10\"}"),
            stop(2),
            stop(1),
            event("messageStop", &json!({"stopReason": "tool_use"})),
        ]
        .concat();
        let (events, turn) = read(Box::new(ConverseStream::new(model)), &bytes).unwrap();
        let announced: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                Event::ToolCall { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(announced, ["tooluse_A", "tooluse_B"]);
        let calls: Vec<(&str, &str, &Value)> = turn.message.tool_calls().collect();
        assert_eq!(
            calls,
            [
                ("tooluse_A", "find", &json!({"text": "the table"})),
                ("tooluse_B", "describe", &json!({"name": "Path_10"})),
            ]
        );
        // The next request: the turn as it came, then both results in one
        // user message, in call order.
        let results = Message {
            role: Role::User,
            parts: turn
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
        };
        let msgs = vec![
            Message::user("Find the table and describe Path_10."),
            turn.message.clone(),
            results,
        ];
        let b = body(&converse(), model, &msgs, None);
        assert_eq!(
            b["messages"][1]["content"],
            turn.message.native.unwrap().value
        );
        let sent: Vec<(&str, &str)> = b["messages"][2]["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|c| c.get("toolResult"))
            .map(|r| {
                (
                    r["toolUseId"].as_str().unwrap(),
                    r["content"][0]["text"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            sent,
            [
                ("tooluse_A", "result of find"),
                ("tooluse_B", "result of describe")
            ]
        );
    }

    #[test]
    fn converse_stop_reasons_map() {
        for (reason, stop) in [
            ("end_turn", Stop::EndTurn),
            ("stop_sequence", Stop::EndTurn),
            ("tool_use", Stop::ToolUse),
            ("max_tokens", Stop::MaxTokens),
            ("model_context_window_exceeded", Stop::MaxTokens),
            (
                "guardrail_intervened",
                Stop::Refusal {
                    category: Some("guardrail_intervened".into()),
                    recommended: None,
                },
            ),
            (
                "content_filtered",
                Stop::Refusal {
                    category: Some("content_filtered".into()),
                    recommended: None,
                },
            ),
            (
                "malformed_tool_use",
                Stop::Other("malformed_tool_use".into()),
            ),
            (
                "malformed_model_output",
                Stop::Other("malformed_model_output".into()),
            ),
        ] {
            let bytes = [
                event("messageStart", &json!({"role": "assistant"})),
                event("messageStop", &json!({"stopReason": reason})),
            ]
            .concat();
            let (_, turn) = read(Box::new(ConverseStream::new("m")), &bytes).unwrap();
            assert_eq!(turn.stop, stop, "{reason}");
        }
    }

    #[test]
    fn converse_exceptions_say_whether_to_retry() {
        for (name, retry) in [
            ("throttlingException", true),
            ("internalServerException", true),
            ("serviceUnavailableException", true),
            ("modelStreamErrorException", true),
            ("validationException", false),
            ("modelTimeoutException", false),
        ] {
            let bytes = [
                event("messageStart", &json!({"role": "assistant"})),
                exception_message(name, &json!({"message": "Something happened."})),
            ]
            .concat();
            let e = read(Box::new(ConverseStream::new("m")), &bytes).unwrap_err();
            assert_eq!(e.retryable, retry, "{name}");
            assert_eq!(e.message, format!("Something happened. ({name})"));
        }
        // A service `error` message: its code and words, not retried unless
        // the code is one of the retried exceptions.
        let err = eventstream::encode(
            &[
                (":message-type", H::Str("error".into())),
                (":error-code", H::Str("InternalFailure".into())),
                (":error-message", H::Str("Try later".into())),
            ],
            b"",
        )
        .unwrap();
        let e = read(Box::new(ConverseStream::new("m")), &err).unwrap_err();
        assert!(!e.retryable);
        assert_eq!(e.message, "Try later (InternalFailure)");
        // No message, a namespaced name: the name alone, matched by its end.
        let e = exception(
            &json!({"__type": "com.amazonaws.bedrock#ThrottlingException"}),
            &CONVERSE_RETRY,
        );
        assert!(e.retryable);
        assert_eq!(
            e.message,
            "Amazon Bedrock ended the answer with ThrottlingException"
        );
    }

    #[test]
    fn converse_turn_replays_exactly_to_the_same_model() {
        let model = "us.anthropic.claude-sonnet-4-6";
        let (_, turn) = read(Box::new(ConverseStream::new(model)), &converse_answer()).unwrap();
        let native = turn.message.native.clone().unwrap().value;
        let msgs = vec![Message::user("Where is the table?"), turn.message.clone()];
        let p = converse();
        // The same model: exactly as it came, reasoning and signature too.
        let b = body(&p, model, &msgs, None);
        assert_eq!(b["messages"][1]["content"], native);
        assert_eq!(
            b["messages"][1]["content"][0]["reasoningContent"]["reasoningText"]["signature"],
            "sig_1"
        );
        // Another model: the text and the call only.
        let b = body(&p, "openai.gpt-oss-120b-1:0", &msgs, None);
        assert_eq!(
            b["messages"][1]["content"],
            json!([{"text": "Looking it up."},
                {"toolUse": {"toolUseId": "tooluse_A", "name": "find", "input": {"text": "table"}}}])
        );
        // A turn another format wrote, for the same model name: neutral.
        let mut foreign = turn.message.clone();
        if let Some(n) = foreign.native.as_mut() {
            n.kind = Kind::Anthropic;
        }
        let b = body(&p, model, &[Message::user("q"), foreign], None);
        assert_eq!(
            b["messages"][1]["content"][0],
            json!({"text": "Looking it up."})
        );
    }

    fn invoke() -> Provider {
        presets()
            .into_iter()
            .map(|p| p.provider)
            .find(|p| p.id == "bedrock-claude")
            .unwrap()
    }

    #[test]
    fn bedrock_invoke_body_has_version_no_model_and_breakpoints() {
        let mut p = invoke();
        assert_eq!(p.route, Route::BedrockInvoke);
        assert_eq!(p.kind, Kind::Anthropic);
        p.headers = vec![
            ("anthropic-beta".into(), "beta-one, beta-two".into()),
            ("x-team".into(), "robots".into()),
        ];
        let model = "global.anthropic.claude-opus-5-5";
        let tools = tools();
        let r = super::super::request(
            &p,
            &ChatRequest {
                model,
                system: "sys",
                messages: &round(),
                tools: &tools,
                max_output: 4096,
                effort: Some(Effort::Medium),
            },
        );
        assert_eq!(
            r.url,
            "https://bedrock-runtime.us-east-1.amazonaws.com/model/global.anthropic.claude-opus-5-5/invoke-with-response-stream"
        );
        let header = |name: &str| {
            r.headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(header("accept"), ["application/vnd.amazon.eventstream"]);
        assert_eq!(header("content-type"), ["application/json"]);
        assert!(header("anthropic-version").is_empty());
        // Betas go in the body, other headers stay headers.
        assert!(header("anthropic-beta").is_empty());
        assert_eq!(header("x-team"), ["robots"]);
        let b: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(b["anthropic_version"], "bedrock-2023-05-31");
        assert_eq!(b["anthropic_beta"], json!(["beta-one", "beta-two"]));
        for gone in ["model", "stream", "cache_control", "fallbacks"] {
            assert!(b.get(gone).is_none(), "{gone}: {b}");
        }
        assert_eq!(b["max_tokens"], 4096);
        assert_eq!(b["tools"][0]["eager_input_streaming"], true);
        // Breakpoints: the last system block, the last tool, the last block
        // of each of the last two user messages; nowhere else.
        let mark = json!({"type": "ephemeral"});
        assert_eq!(b["system"][0]["cache_control"], mark);
        assert!(b["tools"][0].get("cache_control").is_none());
        assert_eq!(b["tools"][1]["cache_control"], mark);
        let m = b["messages"].as_array().unwrap();
        assert_eq!(m[0]["content"][0]["cache_control"], mark);
        assert!(m[1]["content"][1].get("cache_control").is_none());
        let last = m[2]["content"].as_array().unwrap();
        assert_eq!(last.last().unwrap()["cache_control"], mark);
        assert!(last[0].get("cache_control").is_none());
        let marks = b.to_string().matches("cache_control").count();
        assert_eq!(marks, 4, "{b}");
        // Thinking and effort, decided on the model the id names.
        assert_eq!(
            b["thinking"],
            json!({"type": "adaptive", "display": "summarized"})
        );
        assert_eq!(b["output_config"], json!({"effort": "medium"}));
        // With three user messages only the last two are marked.
        let mut longer = round();
        longer.insert(0, Message::user("first"));
        longer.insert(1, Message::assistant("ok"));
        let b: Value = serde_json::from_slice(
            &super::super::request(
                &p,
                &ChatRequest {
                    model,
                    system: "",
                    messages: &longer,
                    tools: &[],
                    max_output: 10,
                    effort: None,
                },
            )
            .body,
        )
        .unwrap();
        assert!(
            b["messages"][0]["content"][0]
                .get("cache_control")
                .is_none()
        );
        assert_eq!(b.to_string().matches("cache_control").count(), 2);
        assert!(b.get("anthropic_beta").is_some());
    }

    #[test]
    fn bedrock_ids_get_thinking_and_effort() {
        let p = invoke();
        let ask = |model: &str| -> Value {
            let r = super::super::request(
                &p,
                &ChatRequest {
                    model,
                    system: "",
                    messages: &[Message::user("q")],
                    tools: &[],
                    max_output: 10,
                    effort: Some(Effort::Max),
                },
            );
            serde_json::from_slice(&r.body).unwrap()
        };
        let b = ask("global.anthropic.claude-opus-5-5");
        assert_eq!(b["thinking"]["type"], "adaptive");
        assert_eq!(b["output_config"]["effort"], "max");
        let b = ask("us.anthropic.claude-haiku-4-5-20251001-v1:0");
        assert!(b.get("thinking").is_none());
        assert!(b.get("output_config").is_none());
        let b = ask(
            "arn:aws:bedrock:us-east-1:111122223333:inference-profile/us.anthropic.claude-opus-5-6",
        );
        assert_eq!(b["thinking"]["type"], "adaptive");
        // Never server-side fallbacks on Bedrock, whatever the model.
        assert!(!anthropic::server_fallbacks(
            &p,
            "global.anthropic.claude-opus-5-5"
        ));
        assert!(b.get("fallbacks").is_none());
    }

    #[test]
    fn bedrock_invoke_model_timeout_is_retryable() {
        let ex =
            |name: &str| exception_message(name, &json!({"message": "The model took too long."}));
        let e = read(
            Box::new(InvokeStream::new("m")),
            &ex("modelTimeoutException"),
        )
        .unwrap_err();
        assert!(e.retryable);
        assert_eq!(
            e.message,
            "The model took too long. (modelTimeoutException)"
        );
        for (name, retry) in [
            ("throttlingException", true),
            ("internalServerException", true),
            ("serviceUnavailableException", true),
            ("modelStreamErrorException", true),
            ("validationException", false),
        ] {
            let e = read(Box::new(InvokeStream::new("m")), &ex(name)).unwrap_err();
            assert_eq!(e.retryable, retry, "{name}");
        }
        // A chunk whose bytes are not base64 is an error, not a quiet gap.
        let bad = event("chunk", &json!({"bytes": "not base64!"}));
        let e = read(Box::new(InvokeStream::new("m")), &bad).unwrap_err();
        assert!(!e.retryable);
        assert!(e.message.contains("base64"), "{}", e.message);
    }

    /// Answers each request with 200 and the next body, in pieces of 7
    /// bytes; keeps the requests.
    struct Script(
        std::sync::Mutex<Vec<Vec<u8>>>,
        std::sync::Mutex<Vec<HttpRequest>>,
    );

    impl crate::http::Transport for Script {
        fn send(
            &self,
            req: &HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            _: &std::sync::atomic::AtomicBool,
        ) -> Result<crate::http::HttpHead, crate::http::HttpError> {
            self.1.lock().unwrap().push(req.clone());
            let body = self.0.lock().unwrap().remove(0);
            for c in body.chunks(7) {
                if !sink(c) {
                    return Err(crate::http::HttpError::Cancelled);
                }
            }
            Ok(crate::http::HttpHead {
                status: 200,
                headers: vec![(
                    "content-type".into(),
                    "application/vnd.amazon.eventstream".into(),
                )],
            })
        }
    }

    /// One turn of `p` through the client, signed with AWS keys from the
    /// (injected) environment: the turn and the request sent.
    fn through_client(p: &Provider, answer: Vec<u8>) -> (Turn, HttpRequest) {
        let t = Script(
            std::sync::Mutex::new(vec![answer]),
            std::sync::Mutex::new(Vec::new()),
        );
        let env = crate::auth::MapEnv::empty()
            .with_var("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE")
            .with_var(
                "AWS_SECRET_ACCESS_KEY",
                "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            )
            .with_var("AWS_SESSION_TOKEN", "session-token-example");
        let store = crate::secrets::MemoryStore::default();
        let helpers = crate::secrets::Helpers::default();
        let c = crate::Client {
            transport: &t,
            secrets: &store,
            helpers: &helpers,
            env: &env,
        };
        let msgs = [Message::user("Where is the table?")];
        let turn = c
            .turn(
                p,
                &ChatRequest {
                    model: &p.model,
                    system: "sys",
                    messages: &msgs,
                    tools: &tools(),
                    max_output: 100,
                    effort: None,
                },
                &std::sync::atomic::AtomicBool::new(false),
                &mut |_| {},
            )
            .unwrap();
        let sent = t.1.lock().unwrap().remove(0);
        (turn, sent)
    }

    fn header<'a>(r: &'a HttpRequest, name: &str) -> Option<&'a str> {
        r.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn bedrock_routes_are_signed_and_read_as_event_streams_by_the_client() {
        // Converse: the labelled address, signed for `bedrock` in the
        // region, the session token sent; the event stream becomes the turn.
        let mut p = converse();
        p.auth = Auth::AwsSigV4 {
            source: AwsSource::Env,
            region: "us-east-1".into(),
            service: "bedrock".into(),
        };
        p.model = "us.anthropic.claude-haiku-4-5-20251001-v1:0".into();
        let (turn, sent) = through_client(&p, converse_answer());
        assert_eq!(
            sent.url,
            "https://bedrock-runtime.us-east-1.amazonaws.com/model/us.anthropic.claude-haiku-4-5-20251001-v1%3A0/converse-stream"
        );
        let auth = header(&sent, "authorization").unwrap();
        assert!(
            auth.starts_with("AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/"),
            "{auth}"
        );
        assert!(auth.contains("/us-east-1/bedrock/aws4_request"), "{auth}");
        assert!(auth.contains("x-amz-security-token"), "{auth}");
        assert_eq!(
            header(&sent, "x-amz-security-token"),
            Some("session-token-example")
        );
        assert_eq!(turn.message.text(), "Looking it up.");
        assert_eq!(turn.stop, Stop::ToolUse);
        assert_eq!(turn.usage.cache_write, 2000);
        assert_eq!(turn.served.provider, p.id);
        // Claude through InvokeModel: the Accept header is signed too, and
        // the chunks become the Anthropic turn.
        let mut p = invoke();
        p.auth = Auth::AwsSigV4 {
            source: AwsSource::Env,
            region: "us-east-1".into(),
            service: "bedrock".into(),
        };
        let inner = [
            json!({"type": "message_start", "message": {"model": "claude-opus-5-5",
                "usage": {"input_tokens": 5, "output_tokens": 1}}}),
            json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hi"}}),
            json!({"type": "content_block_stop", "index": 0}),
            json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 2}}),
            json!({"type": "message_stop"}),
        ];
        let answer: Vec<u8> = inner
            .iter()
            .flat_map(|e| {
                event(
                    "chunk",
                    &json!({"bytes": crate::crypto::b64_encode(e.to_string().as_bytes())}),
                )
            })
            .collect();
        let (turn, sent) = through_client(&p, answer);
        assert!(
            sent.url
                .ends_with("/model/global.anthropic.claude-opus-5-5/invoke-with-response-stream")
        );
        let auth = header(&sent, "authorization").unwrap();
        assert!(auth.contains("accept;"), "{auth}");
        assert_eq!(turn.message.text(), "Hi");
        assert_eq!(turn.stop, Stop::EndTurn);
        assert_eq!(turn.usage.output, 2);
    }

    #[test]
    fn region_builds_the_runtime_address() {
        assert_eq!(
            runtime_base_url("eu-central-1").unwrap(),
            "https://bedrock-runtime.eu-central-1.amazonaws.com"
        );
        for bad in [
            "",
            "EU-CENTRAL-1",
            "us-east-1.evil.example",
            "us east",
            "us/east",
        ] {
            assert!(runtime_base_url(bad).is_err(), "{bad}");
        }
        // The presets' example address is the one the builder makes.
        for p in presets()
            .into_iter()
            .filter(|p| p.provider.id.starts_with("bedrock-"))
        {
            assert_eq!(p.provider.base_url, runtime_base_url("us-east-1").unwrap());
            if let Auth::AwsSigV4 {
                source,
                region,
                service,
            } = &p.provider.auth
            {
                assert_eq!(
                    (source, region.as_str(), service.as_str()),
                    (&AwsSource::Default, "us-east-1", "bedrock")
                );
            }
        }
    }
}
