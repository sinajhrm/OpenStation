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
//! - tool search on Anthropic's own API, on the models that take it:
//!   deferred tools with `defer_loading: true` and found tools as
//!   `tool_reference` blocks (see `native_tool_refs`); elsewhere deferred
//!   tools are left out and found tools go as text;
//! - server-side refusal fallbacks (`fallbacks: "default"`) on the models
//!   that take them, on Anthropic's own API;
//! - an assistant turn replayed exactly as it is kept (thinking blocks
//!   with their signatures), whatever model the next request names: the
//!   API drops, unbilled, the thinking a model cannot read.
//!
//! A turn a fallback model took over (a `fallback` content block marks
//! the handover) is kept as Anthropic says to send it back: see
//! `after_handover`. A declined turn ([`Stop::Refusal`]) is decoded like
//! any other; the caller must neither run its tool calls nor keep it.

use super::{Decoder, Provider, WireError};
use crate::chat::{
    Attempt, AttemptOutcome, ChatRequest, Event, Message, Native, Part, Role, Stop, ToolSpec, Turn,
    Usage, defers, loaded_tools, tool_refs_text,
};
use crate::http::HttpRequest;
use crate::sse;
use serde_json::{Map, Value, json};

/// The API version sent.
pub const VERSION: &str = "2026-10-21";

/// The `anthropic_version` of an InvokeModel body on Amazon Bedrock (AWS's
/// adaptive-thinking page shows it with Claude Opus 5.5).
pub const BEDROCK_VERSION: &str = "bedrock-2023-05-31";

/// The older `anthropic_version` Google Cloud takes in the body ("Set it to
/// `vertex-2023-10-16` or to API version `2026-10-21`", Anthropic's page on
/// Claude models on Google Cloud).
pub const VERTEX_VERSION: &str = "vertex-2023-10-16";

/// Where an Anthropic body goes, with the changes each place documents.
/// Derived from the provider's [`super::Route`] ([`Surface::of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// Anthropic's Messages API, or a server that speaks it (Claude in
    /// Microsoft Foundry, a gateway): `{base}/v1/messages`.
    Direct,
    /// Amazon Bedrock InvokeModelWithResponseStream:
    /// `{base}/model/{id}/invoke-with-response-stream`, no `model` and no
    /// `stream` in the body, `anthropic_version` and the betas in the body,
    /// cache breakpoints on blocks, answered in the AWS event stream.
    BedrockInvoke,
    /// Google Cloud (Google managed) `{base}/models/{id}:streamRawPredict`:
    /// no `model` in the body, `anthropic_version` in the body, no
    /// `anthropic-version` header, answered in Server-Sent Events.
    VertexRaw,
}

impl Surface {
    /// Where this provider's requests go: its route when it speaks the
    /// Anthropic format, else [`Surface::Direct`].
    #[must_use]
    pub fn of(p: &Provider) -> Self {
        if p.kind != super::Kind::Anthropic {
            return Self::Direct;
        }
        match p.route {
            super::Route::Standard => Self::Direct,
            super::Route::BedrockInvoke => Self::BedrockInvoke,
            super::Route::VertexRawPredict => Self::VertexRaw,
        }
    }
}

/// The model takes adaptive thinking and effort (Claude 4.6 and later).
/// A cloud's id (`global.anthropic.claude-opus-5-5`, `claude-…@date`) is
/// read for the model it names ([`super::base_model`]).
#[must_use]
pub fn adaptive(model: &str) -> bool {
    let m = super::base_model(model);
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

/// The beta that carries server-side fallbacks (`fallbacks: "default"`)
/// and lets a request hold `fallback` content blocks.
pub const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

/// The models that take server-side refusal fallbacks: the list of
/// Anthropic's server-side fallback page (read 2026-12-23). Matched
/// exactly, never by prefix: Claude Haiku 5.5, for one, has none. Read the
/// page again when a model ships.
const FALLBACK_MODELS: [&str; 10] = [
    "claude-fable-5-2",
    "claude-mythos-5-2",
    "claude-fable-5-1",
    "claude-mythos-5-1",
    "claude-fable-5",
    "claude-opus-5-6",
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-sonnet-5-6",
    "claude-sonnet-5-5",
];

/// The model takes server-side refusal fallbacks (`fallbacks: "default"`),
/// read for the model a cloud's id names ([`super::base_model`]).
fn fallbacks(model: &str) -> bool {
    let m = super::base_model(model);
    FALLBACK_MODELS.contains(&m.as_str())
}

/// A request of this provider for this model carries server-side refusal
/// fallbacks (`fallbacks: "default"`): Anthropic's own API, a model that
/// takes them. The client-side chain does not repeat what the server
/// already tried. Never on a cloud route (Bedrock and Google Cloud list
/// server-side fallback as not supported).
#[must_use]
pub fn server_fallbacks(p: &Provider, model: &str) -> bool {
    Surface::of(p) == Surface::Direct
        && p.kind == super::Kind::Anthropic
        && p.base_url.contains("api.anthropic.com")
        && fallbacks(model)
}

/// The model families that take tool search, matched by prefix (the 5.x
/// families), and the older ids matched exactly: the supported models of
/// Anthropic's tool search page (read 2026-12-23; "Both tool search
/// variants are available on Claude 4.5 and later models"). Read the page
/// again when a model ships.
const TOOL_SEARCH_FAMILIES: [&str; 5] = [
    "claude-fable-5",
    "claude-mythos-5",
    "claude-opus-5",
    "claude-sonnet-5",
    "claude-haiku-5",
];
const TOOL_SEARCH_MODELS: [&str; 6] = [
    "claude-haiku-4-5-20251001",
    "claude-opus-4-8",
    "claude-opus-4-7",
    "claude-opus-4-6",
    "claude-sonnet-4-6",
    "claude-opus-4-5-20251101",
];

/// The model takes tool search: deferred tools (`defer_loading: true`) and
/// `tool_reference` blocks in tool results. A 5.x family matches with any
/// version after it (`claude-opus-5-5`), the older ids only exactly.
#[must_use]
pub fn tool_refs(model: &str) -> bool {
    let m = super::base_model(model);
    TOOL_SEARCH_FAMILIES.iter().any(|f| {
        m.strip_prefix(f)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    }) || TOOL_SEARCH_MODELS.contains(&m.as_str())
}

/// Requests of this provider for this model carry deferred tools with
/// `defer_loading: true` and found tools as `tool_reference` blocks:
/// Anthropic's own API, a model that takes tool search. Anywhere else
/// (another address speaking this format, Amazon Bedrock's InvokeModel,
/// Google Cloud's rawPredict, another model) deferred tools are left out
/// and found tools go as text, as on the other wire formats.
// ASSUMPTION: whether a gateway, Bedrock's InvokeModel or Google Cloud's
// rawPredict takes `defer_loading` or `tool_reference` blocks is not
// documented on the pages the briefs read (docs/decisions.md, package
// M8-2a5a; brief m8-s2 A12), so only Anthropic's own API gets them.
#[must_use]
pub fn native_tool_refs(p: &Provider, model: &str) -> bool {
    Surface::of(p) == Surface::Direct
        && p.kind == super::Kind::Anthropic
        && p.base_url.contains("api.anthropic.com")
        && tool_refs(model)
}

/// A tool result's found tools as `tool_reference` blocks, when the result
/// holds found tools and every one of them is a tool this request sends
/// with `defer_loading: true` ("Every tool referenced must have a
/// corresponding tool definition in the top-level `tools` parameter"; an
/// unknown name is refused with a 400). Only the blocks go: whether text
/// may sit beside them is not documented (brief m8-s2 A11). `None`: the
/// result goes as text and pictures.
// ASSUMPTION: the tool search page says referenced tools are "normally"
// deferred; whether the API takes a reference to a tool sent without
// `defer_loading` (a loaded tool, or every tool when all are deferred and
// so none is marked) is not documented on the pages the briefs read
// (docs/decisions.md, package M8-2a5a; brief m8-s2 A11), so such a result
// goes as text.
fn reference_blocks(parts: &[Part], tools: &[ToolSpec]) -> Option<Vec<Value>> {
    let names: Vec<&String> = parts
        .iter()
        .filter_map(|p| match p {
            Part::ToolRefs(names) => Some(names),
            _ => None,
        })
        .flatten()
        .collect();
    let marked = defers(tools);
    let deferred_here = |n: &String| marked && tools.iter().any(|t| &t.name == n && t.deferred);
    if names.is_empty() || !names.iter().all(|n| deferred_here(n)) {
        return None;
    }
    Some(
        names
            .into_iter()
            .map(|n| json!({"type": "tool_reference", "tool_name": n}))
            .collect(),
    )
}

fn block_type(block: &Value) -> Option<&str> {
    block.get("type").and_then(Value::as_str)
}

/// The content blocks of an assistant turn kept in Anthropic's own form.
fn native_blocks(m: &Message) -> Option<&Vec<Value>> {
    let n = m.native.as_ref()?;
    if n.kind != super::Kind::Anthropic {
        return None;
    }
    n.value.as_array()
}

/// The conversation holds a turn a fallback model took over.
fn holds_fallback_block(messages: &[Message]) -> bool {
    messages.iter().any(|m| {
        m.role == Role::Assistant
            && native_blocks(m)
                .is_some_and(|blocks| blocks.iter().any(|b| block_type(b) == Some("fallback")))
    })
}

/// What is kept of a turn's content blocks when a fallback model took
/// over partway (the turn holds a `fallback` block): exactly what
/// Anthropic says to send back. Before the last `fallback` block,
/// `tool_use`, `thinking`, `redacted_thinking` and `connector_text` blocks
/// go, and so does a `server_tool_use` block whose result is not in the
/// turn; text blocks, the `fallback` blocks in their places and everything
/// after the last one stay. A turn without a `fallback` block is kept
/// whole.
///
/// Source: Anthropic's server-side fallback "responses" page, table "Send
/// the turn back" (read 2026-12-23). Doing it here, once, means the
/// history holds what will be sent, and a tool call from before the
/// handover never reaches whoever runs the tools.
fn after_handover(blocks: Vec<Value>) -> Vec<Value> {
    let Some(last) = blocks
        .iter()
        .rposition(|b| block_type(b) == Some("fallback"))
    else {
        return blocks;
    };
    // Server tools whose results are in the turn: their calls stay.
    let answered: Vec<String> = blocks
        .iter()
        .filter_map(|b| b.get("tool_use_id").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    blocks
        .into_iter()
        .enumerate()
        .filter(|(i, b)| {
            if *i > last {
                return true;
            }
            match block_type(b) {
                Some("tool_use" | "thinking" | "redacted_thinking" | "connector_text") => false,
                Some("server_tool_use") => b
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| answered.iter().any(|a| a == id)),
                _ => true,
            }
        })
        .map(|(_, b)| b)
        .collect()
}

/// A user part as the request carries it. `refs`: the request's tools when
/// found tools go as `tool_reference` blocks ([`native_tool_refs`]).
fn user_part(p: &Part, refs: Option<&[ToolSpec]>) -> Option<Value> {
    match p {
        Part::Text(t) if !t.is_empty() => Some(json!({"type": "text", "text": t})),
        Part::Image { media_type, data } => Some(json!({
            "type": "image",
            "source": {"type": "base64", "media_type": media_type, "data": data}
        })),
        Part::ToolRefs(names) => Some(json!({"type": "text", "text": tool_refs_text(names)})),
        Part::ToolResult {
            id,
            parts,
            is_error,
            ..
        } => {
            let content: Vec<Value> = refs
                .and_then(|tools| reference_blocks(parts, tools))
                .unwrap_or_else(|| parts.iter().filter_map(|q| user_part(q, None)).collect());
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

/// A message as the request carries it. `fallback_blocks`: the request
/// goes with the server-side fallback beta, so `fallback` blocks may stay.
/// `refs`: the request's tools when found tools go as `tool_reference`
/// blocks.
fn message(m: &Message, fallback_blocks: bool, refs: Option<&[ToolSpec]>) -> Value {
    match m.role {
        Role::User => {
            // Tool results come first in their message.
            let mut parts: Vec<&Part> = m.parts.iter().collect();
            parts.sort_by_key(|p| !matches!(p, Part::ToolResult { .. }));
            json!({"role": "user", "content": parts.into_iter().filter_map(|p| user_part(p, refs)).collect::<Vec<_>>()})
        }
        Role::Assistant => {
            // A turn Anthropic wrote goes back as it is kept, whatever
            // model wrote it and whatever model is asked now: "Keep
            // passing thinking blocks back unchanged when you switch
            // models - the API drops what the target can't read, unbilled"
            // (claude-api skill, shared/model-migration.md line 1634).
            if let Some(blocks) = native_blocks(m) {
                // ASSUMPTION: without the beta a `fallback` block is not
                // accepted ("A `fallback` block is accepted only with a
                // `server-side-fallback` beta"), so it is left out there;
                // that the API then takes the turn without the block is
                // not documented (decisions.md, M8-2a0, brief A14). No
                // thinking from before the block is kept (see
                // `after_handover`), so the "thinking from both sides"
                // rejection cannot apply.
                let content: Vec<&Value> = blocks
                    .iter()
                    .filter(|b| fallback_blocks || block_type(b) != Some("fallback"))
                    .collect();
                if !content.is_empty() {
                    return json!({"role": "assistant", "content": content});
                }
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

/// The request, shaped for where it goes ([`Surface::of`]).
#[must_use]
pub fn request(p: &Provider, req: &ChatRequest<'_>) -> HttpRequest {
    let surface = Surface::of(p);
    // ASSUMPTION: only Anthropic's own API is known to take the
    // server-side fallback beta; whether a gateway speaking this wire
    // format does is not documented (decisions.md, M8-2a0, brief A12), so
    // elsewhere neither `fallbacks` nor `fallback` blocks are sent.
    let own_api = surface == Surface::Direct && p.base_url.contains("api.anthropic.com");
    // Refusal fallbacks: Anthropic's own API, on the models that take them.
    let fallback = server_fallbacks(p, req.model);
    // The beta also goes with every request whose history holds a
    // `fallback` block, even to a model without `fallbacks`: "A `fallback`
    // block is accepted only with a `server-side-fallback` beta, even on a
    // request that doesn't set `fallbacks`."
    let beta = fallback || (own_api && holds_fallback_block(req.messages));
    // Tool search: deferred tools and `tool_reference` blocks, or neither.
    let refs = native_tool_refs(p, req.model);
    let mut body = json!({
        "model": req.model,
        "max_tokens": req.max_output,
        "stream": true,
        "messages": req.messages.iter().map(|m| message(m, beta, refs.then_some(req.tools))).collect::<Vec<_>>(),
        "cache_control": {"type": "ephemeral"},
    });
    if !req.system.is_empty() {
        body["system"] = json!([{"type": "text", "text": req.system}]);
    }
    if !req.tools.is_empty() {
        let tool = |t: &ToolSpec| {
            json!({
                "name": t.name,
                "description": t.description,
                "input_schema": t.schema,
                "eager_input_streaming": true,
            })
        };
        let tools: Vec<Value> = if refs {
            // "You still send every tool's full definition in the `tools`
            // array on every request, including the deferred ones." The
            // top-level `cache_control` stays: only a deferred tool may not
            // carry its own.
            let defer = defers(req.tools);
            req.tools
                .iter()
                .map(|t| {
                    let mut v = tool(t);
                    if defer && t.deferred {
                        v["defer_loading"] = json!(true);
                    }
                    v
                })
                .collect()
        } else {
            loaded_tools(req.tools).map(tool).collect()
        };
        body["tools"] = json!(tools);
    }
    if adaptive(req.model) {
        body["thinking"] = json!({"type": "adaptive", "display": "summarized"});
        if let Some(e) = req.effort {
            body["output_config"] = json!({"effort": e.id()});
        }
    }
    if fallback {
        body["fallbacks"] = json!("default");
    }
    let base = p.base_url.trim_end_matches('/');
    match surface {
        Surface::Direct => {
            let mut r = HttpRequest::post_json(format!("{base}/v1/messages"), &body)
                .header("anthropic-version", VERSION);
            if beta {
                r = r.header("anthropic-beta", FALLBACK_BETA);
            }
            r
        }
        Surface::BedrockInvoke => {
            bedrock_body(&mut body, p, beta);
            // ASSUMPTION: A-c1 of the M8 stage 3 brief: Bedrock's documented
            // bodies carry neither `model` nor `stream`, and whether a
            // `stream` field is refused is not stated, so neither is sent
            // (docs/decisions.md, package M8-3b-4).
            HttpRequest::post_json(
                format!(
                    "{base}/model/{}/invoke-with-response-stream",
                    super::label(req.model)
                ),
                &body,
            )
            .header("Accept", "application/vnd.amazon.eventstream")
        }
        Surface::VertexRaw => {
            if let Some(o) = body.as_object_mut() {
                // "The endpoint URL names the model. In a cURL request,
                // leave `model` out of the body."
                o.remove("model");
                // ASSUMPTION: A-c14 of the M8 stage 3 brief: the documented
                // bodies (rawPredict) carry no `stream`; it is kept for
                // `:streamRawPredict`, as the Messages body has it. The
                // top-level `cache_control` stays (A-c2: automatic caching
                // is not in Google Cloud's "not supported" list).
                o.insert(
                    "anthropic_version".to_owned(),
                    json!(vertex_version(req.model)),
                );
            }
            // ASSUMPTION: Google Cloud reads a percent-encoded model id
            // (`claude-haiku-4-5%4020251001`) as the raw one; the brief
            // labels Google model ids like AWS's, and Google's pages show
            // the `@` raw (docs/decisions.md, package M8-3b-4).
            HttpRequest::post_json(
                format!("{base}/models/{}:streamRawPredict", super::label(req.model)),
                &body,
            )
        }
    }
}

/// Turn a Messages body into Amazon Bedrock's InvokeModel body (Anthropic's
/// Bedrock page and AWS's InvokeModel pages, read for the M8 stage 3
/// brief): no `model` and no `stream`; `"anthropic_version":
/// "bedrock-2023-05-31"`; betas in an `anthropic_beta` array ("InvokeModel
/// reads betas from the `anthropic_beta` array in the request body, not
/// from a header"), the fallback beta when the request carries one and
/// those of an `anthropic-beta` header the user set; and the cache marked
/// on blocks in place of the top-level `cache_control` ("Automatic prompt
/// caching (the top-level `cache_control` field; use explicit cache
/// breakpoints instead)" is listed as not supported).
fn bedrock_body(body: &mut Value, p: &Provider, fallback_beta: bool) {
    let mut betas: Vec<String> = Vec::new();
    if fallback_beta {
        betas.push(FALLBACK_BETA.to_owned());
    }
    for (k, v) in &p.headers {
        if k.trim().eq_ignore_ascii_case("anthropic-beta") {
            for b in v.split(',').map(str::trim).filter(|b| !b.is_empty()) {
                if !betas.iter().any(|x| x == b) {
                    betas.push(b.to_owned());
                }
            }
        }
    }
    let Some(o) = body.as_object_mut() else {
        return;
    };
    o.remove("model");
    o.remove("stream");
    o.remove("cache_control");
    o.insert("anthropic_version".to_owned(), json!(BEDROCK_VERSION));
    if !betas.is_empty() {
        o.insert("anthropic_beta".to_owned(), json!(betas));
    }
    cache_breakpoints(body);
}

/// Explicit cache breakpoints in place of the top-level `cache_control`:
/// on the last system block, the last tool, and the last block of each of
/// the last two user messages (four, the most a request may hold). The
/// second user breakpoint keeps an earlier cache write reachable when a
/// tool round adds more blocks than the cache looks back over.
// ASSUMPTION: A-c2 of the M8 stage 3 brief: explicit breakpoints on
// bedrock-runtime, as Anthropic's page says, although AWS's caching page
// shows the top-level field working there (docs/decisions.md, package
// M8-3b-4).
fn cache_breakpoints(body: &mut Value) {
    let mark = || json!({"type": "ephemeral"});
    for field in ["system", "tools"] {
        if let Some(last) = body
            .get_mut(field)
            .and_then(Value::as_array_mut)
            .and_then(|a| a.last_mut())
            .and_then(Value::as_object_mut)
        {
            last.insert("cache_control".to_owned(), mark());
        }
    }
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return;
    };
    for m in messages
        .iter_mut()
        .rev()
        .filter(|m| m.get("role").and_then(Value::as_str) == Some("user"))
        .filter_map(|m| m.get_mut("content").and_then(Value::as_array_mut))
        .filter(|c| !c.is_empty())
        .take(2)
    {
        if let Some(last) = m.last_mut().and_then(Value::as_object_mut) {
            last.insert("cache_control".to_owned(), mark());
        }
    }
}

/// The `anthropic_version` of a Google Cloud body.
// ASSUMPTION: A-c10 of the M8 stage 3 brief: Google Cloud takes
// `2026-10-21` or `vertex-2023-10-16` without saying which models take
// which; `2026-10-21` goes to the models that take adaptive thinking from
// Claude 4.7 on, the older version to the rest (docs/decisions.md, package
// M8-3b-4).
fn vertex_version(model: &str) -> &'static str {
    let base = super::base_model(model);
    if adaptive(&base)
        && !base.starts_with("claude-opus-4-6")
        && !base.starts_with("claude-sonnet-4-6")
    {
        VERSION
    } else {
        VERTEX_VERSION
    }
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
    /// `usage.iterations`: one entry per model that ran (server-side
    /// fallback), the last one read.
    iterations: Vec<Value>,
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
            iterations: Vec::new(),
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
        // "`usage.iterations` is the per-attempt source of truth; top-level
        // `usage` covers only the attempt that produced the returned
        // message" (claude-api skill, shared/model-migration.md line 1444).
        // Documented in the final `message_delta`; read in `message_start`
        // too, in case it comes there.
        // ASSUMPTION: A8 of docs/plan/m8-s2.md (the `message_start` place is
        // read defensively, not documented).
        if let Some(it) = u.get("iterations").and_then(Value::as_array)
            && !it.is_empty()
        {
            self.iterations.clone_from(it);
        }
    }

    /// The attempts `usage.iterations` lists, in order: each entry
    /// (`{"type": "message" | "fallback_message", "model", "input_tokens",
    /// "output_tokens", "cache_read_input_tokens",
    /// "cache_creation_input_tokens"}`) is one model's attempt. A model
    /// handed over only after a decline (server-side fallback "runs only on
    /// safety declines"), so every attempt but the last was refused; the
    /// last answered unless the turn ends declined ("It answered when
    /// `stop_reason` isn't `refusal`"). Empty when the stream had none.
    fn attempts(&self, refused: bool) -> Vec<Attempt> {
        let last = self.iterations.len().saturating_sub(1);
        self.iterations
            .iter()
            .enumerate()
            .map(|(i, it)| {
                let n = |k: &str| it.get(k).and_then(Value::as_u64).unwrap_or(0);
                Attempt {
                    provider: String::new(),
                    model: it
                        .get("model")
                        .and_then(Value::as_str)
                        .map_or_else(|| self.model.clone(), str::to_owned),
                    usage: Usage {
                        input: n("input_tokens"),
                        cache_read: n("cache_read_input_tokens"),
                        cache_write: n("cache_creation_input_tokens"),
                        output: n("output_tokens"),
                    },
                    outcome: if i < last || refused {
                        AttemptOutcome::Refused
                    } else {
                        AttemptOutcome::Answered
                    },
                }
            })
            .collect()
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
                match value.get("type").and_then(Value::as_str) {
                    // Shown at once. A fallback model may still take the
                    // turn over, and the call is then dropped at `finish`:
                    // this event only feeds the live "calling ..." list,
                    // which the finished turn replaces.
                    Some("tool_use") => out.push(Event::ToolCall {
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
                    }),
                    // A handover: from here another model answers. "Start
                    // with the model in `message_start` and update it at
                    // each `fallback` block." The block has no deltas.
                    Some("fallback") => {
                        if let Some(to) = value
                            .get("to")
                            .and_then(|t| t.get("model"))
                            .and_then(Value::as_str)
                        {
                            self.served_by = Some(to.to_owned());
                        }
                    }
                    _ => {}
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
                        // `stop_details` arrives beside `stop_reason` in
                        // this `delta`. Its `category` is null when the
                        // refusal maps to no named category (a final
                        // value); `recommended_model` is there only when
                        // the request set `fallbacks` and the fallback
                        // model could not run.
                        "refusal" => {
                            let detail = |k: &str| {
                                d.get("stop_details")
                                    .and_then(|s| s.get(k))
                                    .and_then(Value::as_str)
                                    .filter(|t| !t.is_empty())
                                    .map(str::to_owned)
                            };
                            Stop::Refusal {
                                category: detail("category"),
                                recommended: detail("recommended_model"),
                            }
                        }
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
        let refused = matches!(self.stop, Some(Stop::Refusal { .. }));
        let attempts = self.attempts(refused);
        let mut blocks = self.blocks;
        blocks.sort_by_key(|(i, _)| *i);
        // What a fallback model took over is kept as it must be sent back:
        // the parts (what is run and shown) and the native form (what is
        // replayed) both come from the blocks that stay.
        let native = after_handover(
            blocks
                .into_iter()
                .map(|(_, b)| Value::Object(b.value))
                .collect(),
        );
        let mut parts = Vec::new();
        for v in &native {
            match block_type(v) {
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
        }
        let stop = self
            .stop
            .unwrap_or(Stop::Other("no stop reason".to_owned()));
        // The model that answered: the one `message_start` named, or the
        // one the last `fallback` block handed over to.
        let model = self.served_by.unwrap_or(self.model);
        let mut turn = Turn::new(
            Message {
                role: Role::Assistant,
                parts,
                native: Some(Native {
                    kind: super::Kind::Anthropic,
                    model,
                    value: Value::Array(native),
                }),
            },
            self.usage,
            stop,
        );
        turn.attempts = attempts;
        Ok(turn)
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
        // Replayed verbatim (to another model too: see
        // `other_models_turn_replayed_natively`).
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
                    deferred: false,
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
        // A turn kept without the provider's own form (another wire format
        // wrote it, or an old chat): text and tool calls only.
        let neutral = Message {
            native: None,
            ..turn.message.clone()
        };
        let v = message(&neutral, false, None);
        let blocks = v["content"].as_array().unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["type"], "text");
        assert_eq!(blocks[1]["type"], "tool_use");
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
        let v = message(&result, false, None);
        assert_eq!(v["content"][0]["type"], "tool_result");
        assert_eq!(v["content"][0]["content"][1]["source"]["type"], "base64");
        // Older models: no thinking or effort fields.
        assert!(!adaptive("claude-haiku-4-5"));
        assert!(adaptive("claude-opus-5-5"));
    }

    #[test]
    fn bedrock_invoke_chunks_decode_like_the_anthropic_stream() {
        use crate::eventstream::{self, Value as H};
        // The documented stream read directly ...
        let mut p = sse::Parser::new();
        let events = p.feed(STREAM.as_bytes());
        let mut direct: Box<dyn Decoder> = Box::new(Stream::new("claude-opus-5-5"));
        let mut direct_out = Vec::new();
        for e in &events {
            direct.on_event(e, &mut direct_out).unwrap();
        }
        let direct = direct.finish().unwrap();
        // ... and the same events as InvokeModel sends them: each one, in
        // base64, as the `bytes` of a `chunk` event of an AWS event stream.
        let mut wire = Vec::new();
        for e in &events {
            let payload = json!({"bytes": crate::crypto::b64_encode(e.data.as_bytes())});
            wire.extend(
                eventstream::encode(
                    &[
                        (":message-type", H::Str("event".into())),
                        (":event-type", H::Str("chunk".into())),
                        (":content-type", H::Str("application/json".into())),
                    ],
                    payload.to_string().as_bytes(),
                )
                .unwrap(),
            );
        }
        let mut parser = eventstream::Parser::new();
        let mut d: Box<dyn Decoder> =
            Box::new(super::super::bedrock::InvokeStream::new("claude-opus-5-5"));
        let mut out = Vec::new();
        for piece in wire.chunks(3) {
            for m in parser.feed(piece).unwrap() {
                d.on_event(&eventstream::to_sse(&m), &mut out).unwrap();
            }
        }
        parser.finish().unwrap();
        let turn = d.finish().unwrap();
        assert_eq!(out, direct_out);
        assert_eq!(turn, direct);
        assert_eq!(turn.stop, Stop::ToolUse);
        assert_eq!(
            turn.message.native.as_ref().unwrap().value[0]["signature"],
            "sig123"
        );
        // An error event inside a chunk is the Anthropic stream's error.
        let err = json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}});
        let chunk = sse::Event {
            event: "chunk".into(),
            data: json!({"bytes": crate::crypto::b64_encode(err.to_string().as_bytes())})
                .to_string(),
        };
        let e = super::super::bedrock::InvokeStream::new("m")
            .on_event(&chunk, &mut Vec::new())
            .unwrap_err();
        assert!(e.retryable);
        assert_eq!(e.message, "Overloaded");
    }

    #[test]
    fn vertex_raw_body_names_the_model_in_the_address() {
        let mut p = provider();
        p.route = super::super::Route::VertexRawPredict;
        p.base_url = "https://aiplatform.googleapis.com/v1/projects/p1/locations/global/publishers/anthropic".into();
        let (body, headers, url) = {
            let r = request(
                &p,
                &ChatRequest {
                    model: "claude-opus-5-5",
                    system: "sys",
                    messages: &[Message::user("q")],
                    tools: &[],
                    max_output: 100,
                    effort: None,
                },
            );
            (
                serde_json::from_slice::<Value>(&r.body).unwrap(),
                r.headers,
                r.url,
            )
        };
        assert_eq!(
            url,
            "https://aiplatform.googleapis.com/v1/projects/p1/locations/global/publishers/anthropic/models/claude-opus-5-5:streamRawPredict"
        );
        assert!(body.get("model").is_none());
        assert_eq!(body["anthropic_version"], VERSION);
        assert_eq!(body["stream"], true);
        assert_eq!(body["cache_control"]["type"], "ephemeral");
        assert!(body.get("fallbacks").is_none());
        assert!(
            !headers
                .iter()
                .any(|(k, _)| k == "anthropic-version" || k == "anthropic-beta")
        );
        // Older models take the older version; an `@date` id is labelled.
        for (model, version, tail) in [
            (
                "claude-sonnet-4-6",
                VERTEX_VERSION,
                "/models/claude-sonnet-4-6:streamRawPredict",
            ),
            (
                "claude-haiku-4-5@20251001",
                VERTEX_VERSION,
                "/models/claude-haiku-4-5%4020251001:streamRawPredict",
            ),
            (
                "claude-opus-4-7",
                VERSION,
                "/models/claude-opus-4-7:streamRawPredict",
            ),
        ] {
            let r = request(
                &p,
                &ChatRequest {
                    model,
                    system: "",
                    messages: &[Message::user("q")],
                    tools: &[],
                    max_output: 100,
                    effort: None,
                },
            );
            let b: Value = serde_json::from_slice(&r.body).unwrap();
            assert_eq!(b["anthropic_version"], version, "{model}");
            assert!(r.url.ends_with(tail), "{model}: {}", r.url);
        }
        // Its answer is Server-Sent Events, read by the Anthropic decoder.
        assert_eq!(super::super::framing(&p), crate::client::Framing::Sse);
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

    // The streams below are built from the event and block shapes of
    // Anthropic's refusal and server-side fallback pages (read 2026-12-23;
    // the feature is in beta): they are not captured streams.

    fn start(model: &str) -> Vec<Value> {
        vec![json!({"type": "message_start", "message": {
            "id": "msg_1", "type": "message", "role": "assistant", "model": model,
            "content": [], "usage": {"input_tokens": 412, "output_tokens": 1}
        }})]
    }

    fn text(i: usize, t: &str) -> Vec<Value> {
        vec![
            json!({"type": "content_block_start", "index": i, "content_block": {"type": "text", "text": ""}}),
            json!({"type": "content_block_delta", "index": i, "delta": {"type": "text_delta", "text": t}}),
            json!({"type": "content_block_stop", "index": i}),
        ]
    }

    fn thinking(i: usize, t: &str, signature: &str) -> Vec<Value> {
        vec![
            json!({"type": "content_block_start", "index": i, "content_block": {"type": "thinking", "thinking": "", "signature": ""}}),
            json!({"type": "content_block_delta", "index": i, "delta": {"type": "thinking_delta", "thinking": t}}),
            json!({"type": "content_block_delta", "index": i, "delta": {"type": "signature_delta", "signature": signature}}),
            json!({"type": "content_block_stop", "index": i}),
        ]
    }

    fn tool_use(i: usize, id: &str, name: &str, input: &Value) -> Vec<Value> {
        vec![
            json!({"type": "content_block_start", "index": i, "content_block": {"type": "tool_use", "id": id, "name": name, "input": {}}}),
            json!({"type": "content_block_delta", "index": i, "delta": {"type": "input_json_delta", "partial_json": input.to_string()}}),
            json!({"type": "content_block_stop", "index": i}),
        ]
    }

    /// The handover block as the streaming example shows it.
    fn fallback_block(from: &str, to: &str) -> Value {
        json!({"type": "fallback", "from": {"model": from}, "to": {"model": to},
               "trigger": {"type": "refusal", "category": "cyber"}})
    }

    /// "The `fallback` block is a `content_block_start` and a
    /// `content_block_stop`, with no deltas."
    fn fallback(i: usize, from: &str, to: &str) -> Vec<Value> {
        vec![
            json!({"type": "content_block_start", "index": i, "content_block": fallback_block(from, to)}),
            json!({"type": "content_block_stop", "index": i}),
        ]
    }

    /// The end of a stream: `delta` holds `stop_reason` (and
    /// `stop_details` for a refusal).
    fn end(delta: &Value) -> Vec<Value> {
        vec![
            json!({"type": "message_delta", "delta": delta, "usage": {"output_tokens": 264}}),
            json!({"type": "message_stop"}),
        ]
    }

    fn decode(requested: &str, events: &[Vec<Value>]) -> (Turn, Vec<Event>) {
        let wire: String = events
            .iter()
            .flatten()
            .map(|e| format!("event: {}\ndata: {e}\n\n", e["type"].as_str().unwrap()))
            .collect();
        let mut p = sse::Parser::new();
        let mut s: Box<dyn Decoder> = Box::new(Stream::new(requested));
        let mut seen = Vec::new();
        for e in p.feed(wire.as_bytes()) {
            s.on_event(&e, &mut seen).unwrap();
        }
        (s.finish().unwrap(), seen)
    }

    fn native(t: &Turn) -> &Native {
        t.message.native.as_ref().unwrap()
    }

    fn types(blocks: &Value) -> Vec<&str> {
        blocks
            .as_array()
            .unwrap()
            .iter()
            .map(|b| b["type"].as_str().unwrap())
            .collect()
    }

    fn ask(p: &Provider, model: &str, msgs: &[Message]) -> (Value, Vec<(String, String)>) {
        let r = request(
            p,
            &ChatRequest {
                model,
                system: "",
                messages: msgs,
                tools: &[],
                max_output: 1000,
                effort: None,
            },
        );
        (serde_json::from_slice(&r.body).unwrap(), r.headers)
    }

    fn beta(headers: &[(String, String)]) -> Option<&str> {
        headers
            .iter()
            .find(|(k, _)| k == "anthropic-beta")
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn fallback_block_updates_the_model() {
        // A refusal partway through: `message_start` names the requested
        // model, the open block closes, the `fallback` block arrives and
        // the fallback model continues.
        let (turn, _) = decode(
            "claude-opus-5-5",
            &[
                start("claude-opus-5-5"),
                text(0, "The first"),
                fallback(1, "claude-opus-5-5", "claude-sonnet-5-6"),
                text(2, " answer."),
                end(&json!({"stop_reason": "end_turn", "stop_sequence": null})),
            ],
        );
        assert_eq!(native(&turn).model, "claude-sonnet-5-6");
        assert_eq!(turn.stop, Stop::EndTurn);
        assert_eq!(turn.message.text(), "The first answer.");
        assert_eq!(types(&native(&turn).value), ["text", "fallback", "text"]);
        assert_eq!(
            native(&turn).value[1],
            fallback_block("claude-opus-5-5", "claude-sonnet-5-6"),
            "the block is kept as it came"
        );
        // Without a handover the model is the one `message_start` named.
        let (plain, _) = decode(
            "claude-opus-5-5",
            &[
                start("claude-opus-5-5"),
                text(0, "Hello."),
                end(&json!({"stop_reason": "end_turn"})),
            ],
        );
        assert_eq!(native(&plain).model, "claude-opus-5-5");
    }

    #[test]
    fn blocks_before_the_last_fallback_block_are_dropped() {
        let (turn, seen) = decode(
            "claude-opus-5-5",
            &[
                start("claude-opus-5-5"),
                thinking(0, "Make the target first.", "sig_first"),
                text(1, "I will add the target."),
                tool_use(
                    2,
                    "toolu_1",
                    "target.create",
                    &json!({"name": "p1", "at": "1500,0,800"}),
                ),
                fallback(3, "claude-opus-5-5", "claude-sonnet-5-6"),
                text(4, " Tell me where it should go."),
                end(&json!({"stop_reason": "end_turn"})),
            ],
        );
        assert_eq!(turn.stop, Stop::EndTurn);
        assert_eq!(
            turn.message.tool_calls().count(),
            0,
            "a tool call from before the handover is never run"
        );
        assert_eq!(
            turn.message.parts,
            [
                Part::Text("I will add the target.".into()),
                Part::Text(" Tell me where it should go.".into())
            ],
            "no thinking from before the handover either"
        );
        let blocks = &native(&turn).value;
        assert_eq!(types(blocks), ["text", "fallback", "text"]);
        assert_eq!(blocks[0]["text"], "I will add the target.");
        assert_eq!(blocks[2]["text"], " Tell me where it should go.");
        // The call was shown while it streamed (the live list only).
        assert!(seen.contains(&Event::ToolCall {
            id: "toolu_1".into(),
            name: "target.create".into()
        }));
    }

    #[test]
    fn two_handovers_keep_only_what_follows_the_last() {
        let (turn, _) = decode(
            "claude-fable-5-2",
            &[
                start("claude-fable-5-2"),
                text(0, "One."),
                fallback(1, "claude-fable-5-2", "claude-opus-5-5"),
                thinking(2, "Second try.", "sig_second"),
                tool_use(3, "toolu_mid", "find", &json!({"text": "table"})),
                fallback(4, "claude-opus-5-5", "claude-sonnet-5-6"),
                thinking(5, "Third try.", "sig_third"),
                text(6, " Three."),
                tool_use(7, "toolu_last", "find", &json!({"text": "plate"})),
                end(&json!({"stop_reason": "tool_use"})),
            ],
        );
        assert_eq!(native(&turn).model, "claude-sonnet-5-6");
        assert_eq!(
            types(&native(&turn).value),
            [
                "text", "fallback", "fallback", "thinking", "text", "tool_use"
            ]
        );
        assert_eq!(native(&turn).value[3]["signature"], "sig_third");
        let calls: Vec<&str> = turn.message.tool_calls().map(|(id, ..)| id).collect();
        assert_eq!(calls, ["toolu_last"]);
        assert_eq!(turn.stop, Stop::ToolUse);
    }

    #[test]
    fn pre_output_fallback_keeps_the_fallback_block() {
        // A refusal before any output (or sticky routing): `message_start`
        // names the fallback model, the `fallback` block comes first.
        let (turn, _) = decode(
            "claude-opus-5-5",
            &[
                start("claude-sonnet-5-6"),
                fallback(0, "claude-opus-5-5", "claude-sonnet-5-6"),
                thinking(1, "Find the table.", "sig_after"),
                text(2, "Looking it up."),
                tool_use(3, "toolu_1", "find", &json!({"text": "table"})),
                end(&json!({"stop_reason": "tool_use"})),
            ],
        );
        assert_eq!(native(&turn).model, "claude-sonnet-5-6");
        let blocks = &native(&turn).value;
        assert_eq!(types(blocks), ["fallback", "thinking", "text", "tool_use"]);
        assert_eq!(
            blocks[0],
            fallback_block("claude-opus-5-5", "claude-sonnet-5-6")
        );
        assert_eq!(blocks[1]["signature"], "sig_after", "what follows is whole");
        assert_eq!(turn.stop, Stop::ToolUse);
        let (id, name, input) = turn.message.tool_calls().next().unwrap();
        assert_eq!(
            (id, name, input),
            ("toolu_1", "find", &json!({"text": "table"}))
        );
    }

    #[test]
    fn server_tool_calls_before_a_handover_stay_only_with_their_results() {
        let kept = after_handover(vec![
            json!({"type": "server_tool_use", "id": "srvtoolu_1", "name": "web_search", "input": {}}),
            json!({"type": "web_search_tool_result", "tool_use_id": "srvtoolu_1", "content": []}),
            json!({"type": "server_tool_use", "id": "srvtoolu_2", "name": "web_search", "input": {}}),
            json!({"type": "redacted_thinking", "data": "x"}),
            json!({"type": "connector_text", "text": "x"}),
            fallback_block("claude-opus-5-5", "claude-sonnet-5-6"),
            json!({"type": "server_tool_use", "id": "srvtoolu_3", "name": "web_search", "input": {}}),
        ]);
        let ids: Vec<&str> = kept
            .iter()
            .map(|b| {
                b.get("id")
                    .or_else(|| b.get("tool_use_id"))
                    .and_then(Value::as_str)
                    .unwrap_or_else(|| b["type"].as_str().unwrap())
            })
            .collect();
        assert_eq!(ids, ["srvtoolu_1", "srvtoolu_1", "fallback", "srvtoolu_3"]);
        // No handover: nothing is touched.
        let whole = vec![
            json!({"type": "thinking", "thinking": "t", "signature": "s"}),
            json!({"type": "tool_use", "id": "toolu_1", "name": "find", "input": {}}),
        ];
        assert_eq!(after_handover(whole.clone()), whole);
    }

    #[test]
    fn other_models_turn_replayed_natively() {
        // Written by one model, sent to another: the turn goes back as it
        // is kept, thinking and signature included.
        let (turn, _) = decode(
            "claude-opus-5-5",
            &[
                start("claude-opus-5-5"),
                thinking(0, "Find the table first.", "sig123"),
                text(1, "Looking it up."),
                tool_use(2, "toolu_1", "find", &json!({"text": "table"})),
                end(&json!({"stop_reason": "tool_use"})),
            ],
        );
        assert_eq!(native(&turn).model, "claude-opus-5-5");
        let msgs = vec![Message::user("Where is the table?"), turn.message.clone()];
        for model in ["claude-sonnet-5-5", "claude-haiku-5-5", "claude-opus-5-5"] {
            let (body, _) = ask(&provider(), model, &msgs);
            assert_eq!(
                body["messages"][1]["content"],
                native(&turn).value,
                "{model}"
            );
            assert_eq!(body["messages"][1]["content"][0]["signature"], "sig123");
        }
        // A turn another wire format wrote still goes as neutral parts.
        let mut foreign = turn.message.clone();
        if let Some(n) = foreign.native.as_mut() {
            n.kind = super::super::Kind::OpenAiChat;
        }
        let (body, _) = ask(
            &provider(),
            "claude-opus-5-5",
            &[Message::user("q"), foreign],
        );
        assert_eq!(types(&body["messages"][1]["content"]), ["text", "tool_use"]);
    }

    #[test]
    fn fallback_block_needs_the_beta() {
        let (turn, _) = decode(
            "claude-opus-5-5",
            &[
                start("claude-opus-5-5"),
                text(0, "The first"),
                fallback(1, "claude-opus-5-5", "claude-sonnet-5-6"),
                text(2, " answer."),
                end(&json!({"stop_reason": "end_turn"})),
            ],
        );
        let msgs = vec![
            Message::user("q"),
            turn.message.clone(),
            Message::user("and then?"),
        ];
        // Anthropic's own API, a model without `fallbacks`: the beta goes
        // all the same, because the history holds a `fallback` block.
        let (body, headers) = ask(&provider(), "claude-haiku-5-5", &msgs);
        assert_eq!(beta(&headers), Some("server-side-fallback-2026-07-01"));
        assert!(body.get("fallbacks").is_none());
        assert_eq!(body["messages"][1]["content"], native(&turn).value);
        // The same model with a history that holds none: no beta.
        let plain = [Message::user("q")];
        let (body, headers) = ask(&provider(), "claude-haiku-5-5", &plain);
        assert_eq!(beta(&headers), None);
        assert!(body.get("fallbacks").is_none());
        // A model that takes `fallbacks`: the field and the beta.
        let (body, headers) = ask(&provider(), "claude-opus-5-5", &plain);
        assert_eq!(beta(&headers), Some("server-side-fallback-2026-07-01"));
        assert_eq!(body["fallbacks"], "default");
        // Another server speaking this format: no beta, no `fallbacks`,
        // and the block is left out of the turn.
        let mut gateway = provider();
        gateway.base_url = "http://127.0.0.1:9".into();
        let (body, headers) = ask(&gateway, "claude-opus-5-5", &msgs);
        assert_eq!(beta(&headers), None);
        assert!(body.get("fallbacks").is_none());
        assert_eq!(types(&body["messages"][1]["content"]), ["text", "text"]);
        assert_eq!(body["messages"][1]["content"][1]["text"], " answer.");
    }

    #[test]
    fn cloud_routes_never_carry_server_fallbacks() {
        // The route alone decides: a Bedrock or Google Cloud route behind an
        // address that names api.anthropic.com (a gateway, say) still sends
        // neither `fallbacks` nor the beta, both of which the clouds list as
        // not supported, and leaves the `fallback` block out of the turn.
        let (turn, _) = decode(
            "claude-opus-5-5",
            &[
                start("claude-opus-5-5"),
                text(0, "The first"),
                fallback(1, "claude-opus-5-5", "claude-sonnet-5-6"),
                text(2, " answer."),
                end(&json!({"stop_reason": "end_turn"})),
            ],
        );
        let history = vec![
            Message::user("q"),
            turn.message.clone(),
            Message::user("and then?"),
        ];
        let plain = vec![Message::user("q")];
        for route in [
            super::super::Route::BedrockInvoke,
            super::super::Route::VertexRawPredict,
        ] {
            let mut p = provider();
            p.route = route;
            p.base_url = "https://api.anthropic.com/cloud-gateway".into();
            for model in ["claude-opus-5-5", "global.anthropic.claude-opus-5-5"] {
                assert!(fallbacks(model), "{model} takes fallbacks on the API");
                assert!(!server_fallbacks(&p, model), "{route:?} {model}");
                for msgs in [&plain, &history] {
                    let (body, headers) = ask(&p, model, msgs);
                    assert!(body.get("fallbacks").is_none(), "{route:?} {model}");
                    assert!(body.get("anthropic_beta").is_none(), "{route:?} {model}");
                    assert_eq!(beta(&headers), None, "{route:?} {model}");
                }
                let (body, _) = ask(&p, model, &history);
                assert_eq!(
                    types(&body["messages"][1]["content"]),
                    ["text", "text"],
                    "{route:?} {model}"
                );
            }
        }
    }

    #[test]
    fn fallbacks_list_matches_the_documented_ten() {
        let documented = [
            "claude-fable-5-2",
            "claude-mythos-5-2",
            "claude-fable-5-1",
            "claude-mythos-5-1",
            "claude-fable-5",
            "claude-opus-5-6",
            "claude-opus-5-5",
            "claude-opus-5",
            "claude-sonnet-5-6",
            "claude-sonnet-5-5",
        ];
        for m in documented {
            assert!(fallbacks(m), "{m}");
            let (body, headers) = ask(&provider(), m, &[Message::user("q")]);
            assert_eq!(body["fallbacks"], "default", "{m}");
            assert_eq!(beta(&headers), Some(FALLBACK_BETA), "{m}");
        }
        assert_eq!(FALLBACK_MODELS.len(), documented.len());
        // Exact names only: no prefix makes a model one of them.
        for m in [
            "claude-haiku-5-5",
            "claude-opus-4-8",
            "claude-sonnet-5",
            "claude-opus-5-5-preview",
        ] {
            assert!(!fallbacks(m), "{m}");
            let (body, headers) = ask(&provider(), m, &[Message::user("q")]);
            assert!(body.get("fallbacks").is_none(), "{m}");
            assert_eq!(beta(&headers), None, "{m}");
        }
    }

    #[test]
    fn refusal_category_null_is_none() {
        // "`category` and `explanation` are both `null` when the refusal
        // maps to no named category."
        let (turn, _) = decode(
            "claude-opus-5-5",
            &[
                start("claude-opus-5-5"),
                text(0, "I can"),
                end(&json!({"stop_reason": "refusal", "stop_sequence": null,
                    "stop_details": {"type": "refusal", "category": null, "explanation": null}})),
            ],
        );
        assert_eq!(
            turn.stop,
            Stop::Refusal {
                category: None,
                recommended: None
            }
        );
        // `stop_details` itself may be missing.
        let (turn, _) = decode(
            "claude-opus-5-5",
            &[
                start("claude-opus-5-5"),
                end(&json!({"stop_reason": "refusal"})),
            ],
        );
        assert_eq!(
            turn.stop,
            Stop::Refusal {
                category: None,
                recommended: None
            }
        );
        assert!(turn.message.parts.is_empty());
    }

    #[test]
    fn refusal_keeps_its_category_and_the_recommended_model() {
        // A refusal can come after a complete `tool_use` block and then
        // replaces `stop_reason: "tool_use"`. The decoder reports the turn
        // as it came; the stop reason tells the caller not to run it.
        let (turn, _) = decode(
            "claude-opus-5-5",
            &[
                start("claude-opus-5-5"),
                text(0, "I will add the target."),
                tool_use(1, "toolu_1", "target.create", &json!({"name": "p1"})),
                end(&json!({"stop_reason": "refusal", "stop_details": {
                    "type": "refusal", "category": "cyber", "explanation": null,
                    "recommended_model": "claude-opus-5"}})),
            ],
        );
        assert_eq!(
            turn.stop,
            Stop::Refusal {
                category: Some("cyber".into()),
                recommended: Some("claude-opus-5".into())
            }
        );
        assert_eq!(turn.message.tool_calls().count(), 1);
        assert_eq!(native(&turn).model, "claude-opus-5-5");
    }

    /// The final `message_delta` of a turn a fallback model took over:
    /// `usage.iterations` lists each model's attempt (entry keys exactly as
    /// the server-side fallback page shows them); the top-level `usage`
    /// covers only the attempt that answered.
    fn end_with_iterations(stop: &Value) -> Vec<Value> {
        vec![
            json!({"type": "message_delta", "delta": stop, "usage": {
            "input_tokens": 412, "output_tokens": 264,
            "iterations": [
                {"type": "message", "model": "claude-opus-5-5",
                 "input_tokens": 535, "output_tokens": 0,
                 "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0},
                {"type": "fallback_message", "model": "claude-sonnet-5-6",
                 "input_tokens": 412, "output_tokens": 264,
                 "cache_read_input_tokens": 100, "cache_creation_input_tokens": 7}
            ]}}),
            json!({"type": "message_stop"}),
        ]
    }

    #[test]
    fn anthropic_iterations_give_one_attempt_each() {
        // A refusal before any output: `message_start` names the fallback
        // model, the `fallback` block (start and stop, no deltas) comes
        // first, the iterations arrive in the final `message_delta`.
        let (turn, _) = decode(
            "claude-opus-5-5",
            &[
                start("claude-sonnet-5-6"),
                fallback(0, "claude-opus-5-5", "claude-sonnet-5-6"),
                text(1, "Here it is."),
                end_with_iterations(&json!({"stop_reason": "end_turn"})),
            ],
        );
        let u = |input, cache_read, cache_write, output| Usage {
            input,
            cache_read,
            cache_write,
            output,
        };
        assert_eq!(
            turn.attempts,
            [
                Attempt {
                    provider: String::new(),
                    model: "claude-opus-5-5".into(),
                    usage: u(535, 0, 0, 0),
                    outcome: AttemptOutcome::Refused,
                },
                Attempt {
                    provider: String::new(),
                    model: "claude-sonnet-5-6".into(),
                    usage: u(412, 100, 7, 264),
                    outcome: AttemptOutcome::Answered,
                },
            ]
        );
        // The top-level usage is the answering attempt's; billed is both.
        assert_eq!(turn.usage.input, 412);
        assert_eq!(turn.billed(), u(947, 100, 7, 264));
        assert_eq!(turn.served.model, "claude-sonnet-5-6");
        // The provider is named when the client settles the turn; the
        // attempts it already has stay as they are.
        let mut settled = turn.clone();
        settled.settle("anthropic", "claude-opus-5-5");
        assert_eq!(settled.served.provider, "anthropic");
        assert_eq!(settled.attempts.len(), 2);
        assert!(settled.attempts.iter().all(|a| a.provider == "anthropic"));
        // A turn that ends declined after the handover: no attempt answered.
        let (declined, _) = decode(
            "claude-opus-5-5",
            &[
                start("claude-sonnet-5-6"),
                fallback(0, "claude-opus-5-5", "claude-sonnet-5-6"),
                end_with_iterations(&json!({"stop_reason": "refusal"})),
            ],
        );
        assert!(
            declined
                .attempts
                .iter()
                .all(|a| a.outcome == AttemptOutcome::Refused)
        );
        // Without iterations: no attempts from the decoder, and settling
        // gives the one answering attempt with the turn's own tokens.
        let (mut plain, _) = decode(
            "claude-opus-5-5",
            &[
                start("claude-opus-5-5"),
                text(0, "Hi."),
                end(&json!({"stop_reason": "end_turn"})),
            ],
        );
        assert!(plain.attempts.is_empty());
        plain.settle("anthropic", "claude-opus-5-5");
        assert_eq!(
            plain.attempts,
            [Attempt {
                provider: "anthropic".into(),
                model: "claude-opus-5-5".into(),
                usage: u(412, 0, 0, 264),
                outcome: AttemptOutcome::Answered,
            }]
        );
    }

    fn tool(name: &str, deferred: bool) -> ToolSpec {
        ToolSpec {
            name: name.into(),
            description: format!("The {name} tool."),
            schema: json!({"type": "object"}),
            deferred,
        }
    }

    /// Three tools, the middle one deferred.
    fn three_tools() -> Vec<ToolSpec> {
        vec![
            tool("find", false),
            tool("align", true),
            tool("view", false),
        ]
    }

    fn ask_with(p: &Provider, model: &str, msgs: &[Message], tools: &[ToolSpec]) -> Value {
        let r = request(
            p,
            &ChatRequest {
                model,
                system: "",
                messages: msgs,
                tools,
                max_output: 1000,
                effort: None,
            },
        );
        serde_json::from_slice(&r.body).unwrap()
    }

    fn tool_names(body: &Value) -> Vec<&str> {
        body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect()
    }

    fn deferred_names(body: &Value) -> Vec<&str> {
        body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|t| t.get("defer_loading").is_some())
            .map(|t| {
                assert_eq!(t["defer_loading"], true);
                t["name"].as_str().unwrap()
            })
            .collect()
    }

    #[test]
    fn anthropic_marks_deferred_specs() {
        let p = provider();
        assert!(p.base_url.contains("api.anthropic.com"));
        let body = ask_with(&p, "claude-opus-5-5", &[Message::user("q")], &three_tools());
        // Every tool goes in full, the deferred one marked, no other.
        assert_eq!(tool_names(&body), ["find", "align", "view"]);
        assert_eq!(deferred_names(&body), ["align"]);
        assert_eq!(body["tools"][1]["input_schema"], json!({"type": "object"}));
        // No deferred tool carries its own cache mark (a 400); the request's
        // top-level one stays.
        assert!(body["tools"][1].get("cache_control").is_none());
        assert_eq!(body["cache_control"]["type"], "ephemeral");
        // Every tool deferred: none is marked (Anthropic refuses a request
        // with no loaded tool).
        let all = [tool("align", true), tool("path_move", true)];
        let body = ask_with(&p, "claude-opus-5-5", &[Message::user("q")], &all);
        assert_eq!(tool_names(&body), ["align", "path_move"]);
        assert!(deferred_names(&body).is_empty());
    }

    #[test]
    fn deferred_falls_back_to_neutral_off_anthropic_api() {
        let local = Provider {
            base_url: "http://127.0.0.1:9".into(),
            ..provider()
        };
        let mut invoke = provider();
        invoke.route = super::super::Route::BedrockInvoke;
        let mut vertex = provider();
        vertex.route = super::super::Route::VertexRawPredict;
        // Each cloud route behind an address naming api.anthropic.com: the
        // route alone decides.
        for p in [&mut invoke, &mut vertex] {
            p.base_url = "https://api.anthropic.com/cloud-gateway".into();
        }
        let cases = [
            (&local, "claude-opus-5-5"),
            (&invoke, "claude-opus-5-5"),
            (&vertex, "claude-opus-5-5"),
            // Anthropic's own API, a model without tool search.
            (&provider(), "claude-instant-9"),
        ];
        let found = Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "toolu_s".into(),
                name: "tool_search".into(),
                parts: vec![Part::ToolRefs(vec!["align".into()])],
                is_error: false,
            }],
            native: None,
        };
        for (p, model) in cases {
            assert!(!native_tool_refs(p, model), "{} {model}", p.base_url);
            let body = ask_with(p, model, std::slice::from_ref(&found), &three_tools());
            assert_eq!(tool_names(&body), ["find", "view"], "{:?} {model}", p.route);
            assert!(
                !body.to_string().contains("defer_loading"),
                "{:?} {model}",
                p.route
            );
            let content = &body["messages"][0]["content"][0]["content"];
            assert_eq!(
                content,
                &json!([{"type": "text", "text": "Tools found: align."}]),
                "{:?} {model}",
                p.route
            );
        }
        assert!(native_tool_refs(&provider(), "claude-opus-5-5"));
    }

    #[test]
    fn tool_search_models_match_the_documented_list() {
        // The supported models of Anthropic's tool search page, as the
        // brief lists them (Fact 30), and the fable / mythos 5.x ids.
        for m in [
            "claude-opus-5-6",
            "claude-opus-5-5",
            "claude-opus-5",
            "claude-sonnet-5-6",
            "claude-sonnet-5-5",
            "claude-sonnet-5",
            "claude-haiku-5-5",
            "claude-haiku-4-5-20251001",
            "claude-opus-4-8",
            "claude-opus-4-7",
            "claude-opus-4-6",
            "claude-sonnet-4-6",
            "claude-opus-4-5-20251101",
            "claude-fable-5-2",
            "claude-fable-5-1",
            "claude-fable-5",
            "claude-mythos-5-2",
            "claude-mythos-5-1",
        ] {
            assert!(tool_refs(m), "{m}");
        }
        // Unknown ids, and a family name run on into another word.
        for m in [
            "claude-instant-9",
            "claude-opus-50",
            "claude-sonnet-5x",
            "gpt-6.2-sol",
            "",
        ] {
            assert!(!tool_refs(m), "{m}");
        }
    }

    #[test]
    fn tool_reference_blocks_on_anthropics_own_api() {
        let p = provider();
        let result = |names: &[&str]| Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "toolu_s".into(),
                name: "tool_search".into(),
                parts: vec![
                    Part::ToolRefs(names.iter().map(|n| (*n).to_owned()).collect()),
                    Part::Text("align: Carry targets onto a frame".into()),
                ],
                is_error: false,
            }],
            native: None,
        };
        let body = ask_with(&p, "claude-opus-5-5", &[result(&["align"])], &three_tools());
        let block = &body["messages"][0]["content"][0];
        assert_eq!(block["type"], "tool_result");
        assert_eq!(block["tool_use_id"], "toolu_s");
        // Only the reference: the text beside it is left out.
        assert_eq!(
            block["content"],
            json!([{"type": "tool_reference", "tool_name": "align"}])
        );
        // A name the request has no tool for would be refused (400): the
        // whole result goes as text instead.
        let body = ask_with(
            &p,
            "claude-opus-5-5",
            &[result(&["align", "nope"])],
            &three_tools(),
        );
        assert_eq!(
            body["messages"][0]["content"][0]["content"],
            json!([
                {"type": "text", "text": "Tools found: align, nope."},
                {"type": "text", "text": "align: Carry targets onto a frame"}
            ])
        );
        // Nothing found: text.
        let body = ask_with(&p, "claude-opus-5-5", &[result(&[])], &three_tools());
        assert_eq!(
            body["messages"][0]["content"][0]["content"][0]["text"],
            "No tools found."
        );
        // A found tool sent without `defer_loading` (a loaded tool here):
        // whether a reference to it is taken is not documented, so the
        // whole result goes as text.
        let body = ask_with(
            &p,
            "claude-opus-5-5",
            &[result(&["align", "find"])],
            &three_tools(),
        );
        assert_eq!(
            body["messages"][0]["content"][0]["content"],
            json!([
                {"type": "text", "text": "Tools found: align, find."},
                {"type": "text", "text": "align: Carry targets onto a frame"}
            ])
        );
        // Every tool deferred, so none is marked: text again.
        let all = [tool("align", true), tool("path_move", true)];
        let body = ask_with(&p, "claude-opus-5-5", &[result(&["align"])], &all);
        assert!(deferred_names(&body).is_empty());
        assert_eq!(
            body["messages"][0]["content"][0]["content"],
            json!([
                {"type": "text", "text": "Tools found: align."},
                {"type": "text", "text": "align: Carry targets onto a frame"}
            ])
        );
    }
}
