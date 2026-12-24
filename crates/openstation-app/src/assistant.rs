//! The built-in assistant (M8 stage 2, ADR-013): chats with any provider
//! ([`ai_core`]), working in the station through the same tool layer as
//! MCP clients ([`crate::agent`]) — every change tried on a copy, then
//! Plan / Ask / Auto, files always asking.
//!
//! - A **chat** fixes its system prompt and tools when it starts (the
//!   providers' caches and Anthropic's preserved thinking need an
//!   unchanged prefix); the station is described in its first message, and
//!   the user's `@` mentions add descriptions as they go.
//! - Its **history** (what the model gets) is append-only until a
//!   compaction replaces it with a summary; its **transcript** (what the
//!   user sees) keeps everything, with a marker where it was compacted.
//! - **Tools** ([`ToolMode`]): every engine command as a typed tool; or
//!   deferred: a few station tools with `tool_search` and `call_tool`, every
//!   other command found by words when needed ([`crate::agent::search_tools`]);
//!   or — for models with little context — a compact set: `command` (any
//!   OpenStation command by its text) with `overview`, `find`, `describe`,
//!   `help` and `view`.
//! - **Settings** (`ai.json` beside the user's settings): the providers
//!   (no secrets: keys are in the OS credential store), the default one,
//!   the budget. Spending is kept in `ai-usage.jsonl`, chats in
//!   `ai-chats/`.

use ai_core::chat::{Message, Part, Role, ToolSpec, Turn};
use ai_core::providers::{Kind, Provider};
use ai_core::usage::{Budgets, Ledger, PriceTable};
use mcp::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

pub mod pictures;
pub mod reach;
pub mod results;
mod session;
// Allow rules, Apply all, the sent-data log, `ai.context`, `@module:Name`
// (M8-2a7).
pub mod allow;
pub mod context_report;
pub mod modules;
pub mod sent_log;
// Skills and the assistant's own extra tools (M8 stage 5).
pub mod extras;
pub mod frontmatter;
pub mod skills;
// Subagents: read-only helpers on trial copies, the shared ledger (M8-5b1).
pub mod agents;
pub use agents::{Helper, SharedLedger, run_helper};
// Models lists, the model and effort of a chat, cheaper summaries (M8-2a10).
pub mod models;
// The user's and the station's memory (M8-5a2).
pub mod memory;
pub use reach::Unreachable;
pub use session::{CLIENT, Live, MAX_TURNS, Phase, Session, Step, Wake, run_tool_headless};

/// The assistant's system prompt: the same for every chat (so providers
/// cache it across chats), the station's own facts come in messages.
#[must_use]
pub fn system_prompt() -> String {
    format!(
        "You are the assistant built into OpenStation, working with the user in the station they \
         have open. Use the tools to look before you change anything, change one step at a time, \
         and say what you did and how to check it. Changes may need the user's approval (their \
         mode: Plan proposes only, Ask waits for their Apply, Auto applies); a tool result says \
         when a change was not applied. Keep answers short and concrete; lengths in mm, angles in \
         degrees.\n\n{}",
        crate::agent::PRIMER
    )
}

/// The compact tool set's general tool.
pub const COMMAND_TOOL: &str = "command";

/// Tools of the compact set besides `command`.
const COMPACT_TOOLS: [&str; 5] = ["overview", "find", "describe", "help", "view"];

/// The note's words when the user takes a chat's instructions away.
const INSTRUCTIONS_NONE: &str = "none now: the earlier instructions for this chat no longer apply";

/// The deferred mode's tool that finds tools by words.
pub const TOOL_SEARCH: &str = "tool_search";

/// The deferred mode's tool that runs a tool found by [`TOOL_SEARCH`].
pub const CALL_TOOL: &str = "call_tool";

/// The names of the assistant's own tools (handled by the assistant, never
/// by the engine; [`results::READ_MORE`] reads on in a long result that was
/// cut): no engine command may take one as its tool name.
pub const ASSISTANT_TOOLS: [&str; 3] = [TOOL_SEARCH, CALL_TOOL, results::READ_MORE];

/// The engine tools the deferred mode always sends in full: the station
/// tools a chat starts its work with.
pub const LOADED_TOOLS: [&str; 6] = ["overview", "find", "describe", "view", "apply", "preview"];

/// Most tools one `tool_search` call returns when it names no limit.
const SEARCH_DEFAULT: usize = 5;

/// How a chat offers OpenStation's commands to the model (fixed when the
/// chat begins, so the request's prefix never changes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolMode {
    /// Every command as a tool in every request.
    Full,
    /// The station tools of [`LOADED_TOOLS`] with [`TOOL_SEARCH`] and
    /// [`CALL_TOOL`]; every other command deferred: sent only as Anthropic's
    /// deferred tools on its own API, else not at all, and found by words.
    Deferred,
    /// One `command` tool for any command by its text, with a few station
    /// tools (models with little context).
    Compact,
}

impl ToolMode {
    /// Every mode, in the order menus show them.
    pub const ALL: [Self; 3] = [Self::Full, Self::Deferred, Self::Compact];

    /// Its word in `ai.model tools=` and in saved chats and settings.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Deferred => "deferred",
            Self::Compact => "compact",
        }
    }

    /// The mode of a word ([`ToolMode::id`]).
    #[must_use]
    pub fn from_id(word: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|m| m.id().eq_ignore_ascii_case(word.trim()))
    }
}

/// The mode of new chats with a provider that has none chosen (the compact
/// set stays for the providers marked for it). Full until the user decides
/// the default for cloud providers (docs/decisions.md, package M8-2a5b):
/// deferred is chosen per provider with `ai.model tools=deferred`.
pub const DEFAULT_TOOL_MODE: ToolMode = ToolMode::Full;

/// An engine tool (as [`crate::agent::tools`] lists it) as a chat's tool.
fn engine_spec(t: &Value) -> ToolSpec {
    ToolSpec {
        name: t["name"].as_str().unwrap_or_default().to_owned(),
        description: t["description"].as_str().unwrap_or_default().to_owned(),
        schema: t["inputSchema"].clone(),
        deferred: false,
    }
}

/// The deferred mode's own two tools.
fn search_specs() -> [ToolSpec; 2] {
    [
        ToolSpec {
            name: TOOL_SEARCH.to_owned(),
            description: "Find OpenStation's tools for a task by a few words (\"put paths onto a \
                          frame\", \"spin targets\", \"check reach\"): the best matches, by name. \
                          Most of OpenStation's commands are found this way; overview, find, \
                          describe, preview, apply and view are always there. A tool found can \
                          be called by its name, or through call_tool."
                .to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "what you want to do, in a few words"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": crate::agent::search::MAX_RESULTS, "description": "most tools to return (default 5)"}
                },
                "required": ["query"],
                "additionalProperties": false
            }),
            deferred: false,
        },
        ToolSpec {
            name: CALL_TOOL.to_owned(),
            description: "Run a tool that tool_search found, by its name, with its arguments. It \
                          runs exactly as calling that tool directly: changes are tried on a copy \
                          first and follow the user's mode, files always ask."
                .to_owned(),
            schema: json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string", "description": "the tool's name, as tool_search gave it"},
                    "arguments": {"type": "object", "description": "the tool's arguments, by name"}
                },
                "required": ["name"],
                "additionalProperties": false
            }),
            deferred: false,
        },
    ]
}

/// The tools of a chat in `mode`, in a fixed order: those of the mode, then
/// [`results::READ_MORE`] (in every mode: a long result is cut, and read on
/// with it).
#[must_use]
pub fn tools(mode: ToolMode) -> Vec<ToolSpec> {
    let mut v = mode_tools(mode);
    v.push(results::read_more_spec());
    v
}

/// The tools of `mode` itself.
fn mode_tools(mode: ToolMode) -> Vec<ToolSpec> {
    let all = crate::agent::tools();
    match mode {
        ToolMode::Full => return all.iter().map(engine_spec).collect(),
        ToolMode::Deferred => {
            let mut v: Vec<ToolSpec> = search_specs().into();
            v.extend(all.iter().map(|t| {
                let mut s = engine_spec(t);
                s.deferred = !LOADED_TOOLS.contains(&s.name.as_str());
                s
            }));
            return v;
        }
        ToolMode::Compact => {}
    }
    let mut v = vec![ToolSpec {
        name: COMMAND_TOOL.to_owned(),
        description: "Run any OpenStation command by its text, as typed in OpenStation's Command \
                      line: `align paths=Path_10 to=Table.top from=wobj_plate offset=50`, \
                      `target.create name=p1 at=1500,0,800`, `simulate`. `help` lists the \
                      commands, `help name=align` shows one. Changes are tried on a copy first \
                      and follow the user's mode."
            .to_owned(),
        schema: json!({
            "type": "object",
            "properties": {"text": {"type": "string", "description": "the command and its arguments"}},
            "required": ["text"],
            "additionalProperties": false
        }),
        deferred: false,
    }];
    v.extend(
        all.iter()
            .filter(|t| COMPACT_TOOLS.contains(&t["name"].as_str().unwrap_or_default()))
            .map(engine_spec),
    );
    v
}

/// The engine tool and arguments a `call_tool` call names. The name may be
/// written as a command (`target.spin`).
fn called_tool(input: &Value) -> Result<(String, mcp::Map<String, Value>), String> {
    let target = input
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .ok_or("call_tool needs name: the tool to run, as tool_search gave it")?;
    if target == COMMAND_TOOL || ASSISTANT_TOOLS.contains(&target) {
        return Err(format!(
            "call_tool runs OpenStation's tools, not {target}; nothing was done"
        ));
    }
    let arguments = match input.get("arguments") {
        None | Some(Value::Null) => mcp::Map::new(),
        Some(Value::Object(m)) => m.clone(),
        // Some models write the arguments as JSON text.
        Some(Value::String(s)) if s.trim().is_empty() => mcp::Map::new(),
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Object(m)) => m,
            _ => {
                return Err(
                    "call_tool: arguments is an object of the tool's arguments, by name; nothing \
                     was done"
                        .to_owned(),
                );
            }
        },
        Some(_) => {
            return Err(
                "call_tool: arguments is an object of the tool's arguments, by name; nothing was \
                 done"
                    .to_owned(),
            );
        }
    };
    Ok((crate::agent::tool_name(target), arguments))
}

/// Source mode's tools as a chat offers them (added to a new chat while
/// source mode is set up: [`Session::with_source_tools`]).
#[must_use]
pub fn source_tool_specs() -> Vec<ToolSpec> {
    crate::agent::source_tools()
        .iter()
        .map(|t| ToolSpec {
            name: t["name"].as_str().unwrap_or_default().to_owned(),
            description: t["description"].as_str().unwrap_or_default().to_owned(),
            schema: t["inputSchema"].clone(),
            deferred: false,
        })
        .collect()
}

/// A tool call as the tool layer takes it: the compact `command` tool is
/// read into the engine command it names, and `call_tool` into the tool it
/// names, so that the tool layer checks and runs it exactly as a direct
/// call (hidden commands unknown, changes tried on a copy, the user's
/// mode, files always asking).
///
/// # Errors
/// The command text cannot be read, or `call_tool` names no tool.
pub fn tool_call(name: &str, input: &Value) -> Result<mcp::ToolCall, String> {
    let (name, arguments) = if name == CALL_TOOL {
        called_tool(input)?
    } else if name == COMMAND_TOOL {
        let text = input
            .get("text")
            .and_then(Value::as_str)
            .ok_or("command needs text")?;
        let call = crate::api::Call::parse(text).map_err(|e| e.message)?;
        let mut args = mcp::Map::new();
        for (k, v) in call.args {
            args.insert(k, json!(v));
        }
        (crate::agent::tool_name(&call.name), args)
    } else {
        (
            name.to_owned(),
            input.as_object().cloned().unwrap_or_default(),
        )
    };
    Ok(mcp::ToolCall {
        name,
        arguments,
        answers: mcp::Map::new(),
        can_ask: false,
        client: CLIENT.to_owned(),
    })
}

/// The content type of the tools a `tool_search` found, inside the
/// assistant's own tool results (never sent to an MCP client): it becomes
/// [`Part::ToolRefs`].
const FOUND_TOOLS: &str = "openstation_found_tools";

/// The answer to a `tool_search` call in a chat with these tools: the
/// chat's deferred tools that fit the query ([`crate::agent::search_tools_among`]),
/// as found tools (Anthropic's own API gets them as `tool_reference`
/// blocks, so the model calls them by name) and, for every other provider,
/// a text naming each with its description and arguments, to be called
/// through `call_tool`.
#[must_use]
pub fn tool_search_result(chat_tools: &[ToolSpec], input: &Value) -> mcp::ToolResult {
    if !chat_tools.iter().any(|t| t.deferred) {
        return mcp::ToolResult::error(
            "tool_search is not offered in this chat: every tool is there already",
        );
    }
    let Some(query) = input
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|q| !q.is_empty())
    else {
        return mcp::ToolResult::error(
            "tool_search needs query: a few words for what you want to do",
        );
    };
    let limit = input
        .get("limit")
        .and_then(Value::as_f64)
        .map_or(SEARCH_DEFAULT, |n| {
            n.round()
                .clamp(1.0, crate::agent::search::MAX_RESULTS as f64) as usize
        });
    let deferred = |name: &str| chat_tools.iter().any(|t| t.deferred && t.name == name);
    let names = crate::agent::search_tools_among(query, limit, &deferred);
    let text = if names.is_empty() {
        format!(
            "No tool fits \"{query}\": try other words (what you want to do, or the kind of thing \
             it works on). overview, find, describe, preview, apply and view are always there."
        )
    } else {
        let mut s = format!(
            "Found {}. Call one through call_tool, for example {{\"name\": \"{}\", \"arguments\": \
             {{...}}}}:",
            names.join(", "),
            names[0]
        );
        for n in &names {
            if let Some(t) = chat_tools.iter().find(|t| &t.name == n) {
                s.push_str(&format!(
                    "\n\n{}: {}\narguments: {}",
                    t.name,
                    t.description,
                    serde_json::to_string(&t.schema).unwrap_or_default()
                ));
            }
        }
        s
    };
    mcp::ToolResult {
        content: vec![
            json!({"type": FOUND_TOOLS, "names": names}),
            json!({"type": "text", "text": text}),
        ],
        structured: None,
        is_error: false,
    }
}

/// The tools a request of a chat sends: the chat's own, except that when a
/// provider of the request's chain takes no deferred loading (every one but
/// Anthropic's own API) a deferred tool the history already called by its
/// name (on Anthropic's API, before a fallback moved the chat or a fallback
/// was added) is sent in full, to every provider of the chain, so no
/// request holds a call of a tool it does not declare. `native`: every
/// provider of the chain takes deferred tools ([`chain_defers`]).
#[must_use]
pub fn request_tools(tools: &[ToolSpec], history: &[Message], native: bool) -> Vec<ToolSpec> {
    if native || !tools.iter().any(|t| t.deferred) {
        return tools.to_vec();
    }
    let called: BTreeSet<&str> = history
        .iter()
        .flat_map(Message::tool_calls)
        .map(|(_, name, _)| name)
        .collect();
    tools
        .iter()
        .map(|t| {
            let mut t = t.clone();
            if t.deferred && called.contains(t.name.as_str()) {
                t.deferred = false;
            }
            t
        })
        .collect()
}

/// How a request's fallback chain takes deferred tools: `native` when every
/// provider in it does ([`ai_core::providers::anthropic::native_tool_refs`];
/// ai-core's `turn_chain` sends one request down the whole chain, so the
/// request declares what the least able of them needs), `mixed` when some do
/// and some do not.
#[must_use]
pub fn chain_defers(chain: &[Provider]) -> (bool, bool) {
    let takes = |p: &Provider| ai_core::providers::anthropic::native_tool_refs(p, &p.model);
    let native = !chain.is_empty() && chain.iter().all(takes);
    let mixed = !native && chain.iter().any(takes);
    (native, mixed)
}

/// The history a request of a chat sends: the chat's own, except that on a
/// chain that mixes Anthropic's own API with providers without deferred
/// loading ([`chain_defers`]) found tools go as text only (the result's text
/// part names and describes them), never as `tool_reference` blocks: the
/// model then runs them through `call_tool` rather than by name, so no
/// request of the chat holds a call of a tool a fallback does not declare
/// and the tools sent stay the same (the providers' caches hold).
#[must_use]
pub fn request_history(history: &[Message], mixed: bool) -> Vec<Message> {
    let mut out = history.to_vec();
    if mixed {
        for m in &mut out {
            for p in &mut m.parts {
                if let Part::ToolResult { parts, .. } = p {
                    parts.retain(|q| !matches!(q, Part::ToolRefs(_)));
                }
            }
        }
    }
    out
}

/// A tool result as message parts.
#[must_use]
pub fn result_parts(r: &mcp::ToolResult) -> Vec<Part> {
    r.content
        .iter()
        .filter_map(|c| match c.get("type").and_then(Value::as_str) {
            Some(FOUND_TOOLS) => Some(Part::ToolRefs(
                c.get("names")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|n| n.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
            )),
            Some("text") => c
                .get("text")
                .and_then(Value::as_str)
                .map(|t| Part::Text(t.to_owned())),
            Some("image") => Some(Part::Image {
                media_type: c
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("image/png")
                    .to_owned(),
                data: c
                    .get("data")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            }),
            _ => None,
        })
        .collect()
}

/// Tokens in a few characters: `410`, `3.2k`, `1.25M`.
#[must_use]
pub fn short_tokens(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1_000.0),
        _ => format!("{:.2}M", n as f64 / 1_000_000.0),
    }
}

/// One model's attempt at an answer, as the transcript keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct MetaAttempt {
    /// The provider.
    pub provider: String,
    /// The model.
    pub model: String,
    /// Its tokens.
    pub usage: ai_core::Usage,
    /// What it cost (`None`: the model has no price).
    pub cost: Option<f64>,
    /// How it ended.
    pub outcome: ai_core::AttemptOutcome,
}

/// The words of an answer's meta line, as templates with `{}` slots: the
/// panel takes them from `i18n.rs`, the Markdown export uses
/// [`MetaWords::EXPORT`].
#[derive(Debug, Clone, Copy)]
pub struct MetaWords<'a> {
    /// Input (with cache writes), cache reads, output: `{} in, {} cached,
    /// {} out`.
    pub tokens: &'a str,
    /// The model that declined: `fallback from {}: declined`.
    pub fallback: &'a str,
    /// The model that could not answer (overloaded, rate limited, out of
    /// credit, unreachable, not found): `fallback from {}: could not
    /// answer`.
    pub fallback_failed: &'a str,
    /// One attempt: model, how it ended, input, output, then the cost part
    /// (`, $0.0021` or nothing): `{} {} ({} in, {} out{})`.
    pub attempt: &'a str,
    /// How an attempt ended: answered, declined, failed.
    pub answered: &'a str,
    /// See `answered`.
    pub refused: &'a str,
    /// See `answered`.
    pub failed: &'a str,
}

impl MetaWords<'static> {
    /// The words of the Markdown export (the outcome words are the ids a
    /// saved chat keeps).
    pub const EXPORT: Self = Self {
        tokens: "{} in, {} cached, {} out",
        fallback: "fallback from {}: declined",
        fallback_failed: "fallback from {}: could not answer",
        attempt: "{} {} ({} in, {} out{})",
        answered: "answered",
        refused: "refused",
        failed: "failed",
    };
}

/// What an answer used and cost, shown under it.
#[derive(Debug, Clone, PartialEq)]
pub struct TurnMeta {
    /// The provider that answered.
    pub provider: String,
    /// The model that answered.
    pub model: String,
    /// Every token billed for it (all attempts).
    pub usage: ai_core::Usage,
    /// What it cost (`None` when an attempt's model has no price).
    pub cost: Option<f64>,
    /// When another model answered in place of the one asked: the model
    /// that declined or could not answer.
    pub fallback_from: Option<String>,
    /// That model could not answer (overloaded, rate limited, out of
    /// credit, unreachable, not found); `false`: it declined.
    pub fallback_failed: bool,
    /// How long it took (ms).
    pub ms: u64,
    /// The attempts, when more than one model ran.
    pub attempts: Vec<MetaAttempt>,
}

fn usage_json(u: &ai_core::Usage) -> Value {
    json!([u.input, u.cache_read, u.cache_write, u.output])
}

fn usage_from_json(v: Option<&Value>) -> ai_core::Usage {
    let a = v.and_then(Value::as_array);
    let n = |i: usize| {
        a.and_then(|a| a.get(i))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    ai_core::Usage {
        input: n(0),
        cache_read: n(1),
        cache_write: n(2),
        output: n(3),
    }
}

impl TurnMeta {
    /// The meta of a finished turn: `cost` what it cost ([`record_turn`]),
    /// `costs` its billed attempts' costs in order ([`attempt_costs`]),
    /// `ms` how long it took.
    #[must_use]
    pub fn of(turn: &Turn, cost: Option<f64>, costs: &[Option<f64>], ms: u64) -> Self {
        let billed = billed_attempts(turn);
        let attempts: Vec<MetaAttempt> = billed
            .iter()
            .enumerate()
            .map(|(i, a)| MetaAttempt {
                provider: a.provider.clone(),
                model: a.model.clone(),
                usage: a.usage,
                cost: costs.get(i).copied().flatten(),
                outcome: a.outcome,
            })
            .collect();
        // The first model that declined (Anthropic's server-side fallback,
        // or a decline the fallback chain moved on from) or could not
        // answer (the chain moved on from an overload, a rate limit, …),
        // when another model wrote the answer.
        let other = billed.iter().find(|a| {
            a.outcome != ai_core::AttemptOutcome::Answered
                && (a.model != turn.served.model
                    || (!a.provider.is_empty() && a.provider != turn.served.provider))
        });
        Self {
            provider: turn.served.provider.clone(),
            model: turn.served.model.clone(),
            usage: turn.billed(),
            cost,
            fallback_from: other.map(|a| a.model.clone()),
            fallback_failed: other.is_some_and(|a| a.outcome == ai_core::AttemptOutcome::Failed),
            ms,
            attempts: if attempts.len() > 1 {
                attempts
            } else {
                Vec::new()
            },
        }
    }

    /// The line under the answer in the Markdown export: `3.2k in, 18.4k
    /// cached, 410 out, $0.0061, claude-opus-5-5` (input written to the
    /// cache counts as input; the cost is left out when unknown). The panel
    /// writes it with its own words ([`TurnMeta::line_in`]).
    #[must_use]
    pub fn line(&self) -> String {
        self.line_in(&MetaWords::EXPORT)
    }

    /// The line under the answer in `words`.
    #[must_use]
    pub fn line_in(&self, words: &MetaWords<'_>) -> String {
        let u = &self.usage;
        let mut s = crate::i18n::fill(
            words.tokens,
            &[
                // Saved counts can be anything: the sum stops at the top
                // (docs/decisions.md, package REL-a3b).
                &short_tokens(u.input.saturating_add(u.cache_write)),
                &short_tokens(u.cache_read),
                &short_tokens(u.output),
            ],
        );
        if let Some(c) = self.cost {
            s.push_str(&format!(", ${c:.4}"));
        }
        if !self.model.is_empty() {
            s.push_str(", ");
            s.push_str(&self.model);
        }
        if let Some(f) = &self.fallback_from {
            let template = if self.fallback_failed {
                words.fallback_failed
            } else {
                words.fallback
            };
            s.push_str(" (");
            s.push_str(&crate::i18n::fill(template, &[f]));
            s.push(')');
        }
        s
    }

    /// Each attempt in a few words, as the Markdown export would write it:
    /// `claude-opus-5-5 refused (535 in, 0 out, $0.0021)`.
    #[must_use]
    pub fn attempts_text(&self) -> String {
        self.attempts_text_in(&MetaWords::EXPORT)
    }

    /// Each attempt in a few words, in `words`.
    #[must_use]
    pub fn attempts_text_in(&self, words: &MetaWords<'_>) -> String {
        self.attempts
            .iter()
            .map(|a| {
                let cost = a.cost.map(|c| format!(", ${c:.4}")).unwrap_or_default();
                let outcome = match a.outcome {
                    ai_core::AttemptOutcome::Answered => words.answered,
                    ai_core::AttemptOutcome::Refused => words.refused,
                    ai_core::AttemptOutcome::Failed => words.failed,
                };
                crate::i18n::fill(
                    words.attempt,
                    &[
                        &a.model,
                        outcome,
                        &short_tokens(a.usage.total_input()),
                        &short_tokens(a.usage.output),
                        &cost,
                    ],
                )
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    fn to_json(&self) -> Value {
        let mut v = json!({
            "provider": self.provider, "model": self.model, "usage": usage_json(&self.usage),
            "cost": self.cost, "ms": self.ms,
        });
        if let Some(f) = &self.fallback_from {
            v["fallback_from"] = json!(f);
            if self.fallback_failed {
                v["fallback_failed"] = json!(true);
            }
        }
        if !self.attempts.is_empty() {
            v["attempts"] = Value::Array(
                self.attempts
                    .iter()
                    .map(|a| {
                        json!({
                            "provider": a.provider, "model": a.model, "usage": usage_json(&a.usage),
                            "cost": a.cost, "outcome": a.outcome.id(),
                        })
                    })
                    .collect(),
            );
        }
        v
    }

    fn from_json(v: &Value) -> Option<Self> {
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            provider: s(v, "provider").unwrap_or_default(),
            model: s(v, "model").unwrap_or_default(),
            usage: usage_from_json(v.get("usage")),
            cost: v.get("cost").and_then(Value::as_f64),
            fallback_from: s(v, "fallback_from"),
            fallback_failed: v
                .get("fallback_failed")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            ms: v.get("ms").and_then(Value::as_u64).unwrap_or(0),
            attempts: v
                .get("attempts")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| {
                            Some(MetaAttempt {
                                provider: s(x, "provider").unwrap_or_default(),
                                model: s(x, "model")?,
                                usage: usage_from_json(x.get("usage")),
                                cost: x.get("cost").and_then(Value::as_f64),
                                outcome: ai_core::AttemptOutcome::from_id(
                                    x.get("outcome").and_then(Value::as_str)?,
                                )?,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
    }
}

/// What the user sees of a chat.
#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    /// The user's message.
    User {
        /// What they wrote.
        text: String,
        /// How many pictures went with it (the transcript keeps the count;
        /// the pictures themselves are in the history only).
        images: usize,
    },
    /// The assistant's text (and its thinking summary).
    Assistant {
        /// What it said.
        text: String,
        /// Its thinking summary.
        thinking: String,
        /// What the answer used and cost (none in chats saved before
        /// OpenStation kept it, and for text kept after a stop).
        meta: Option<TurnMeta>,
    },
    /// A tool call and its answer.
    Tool {
        /// The tool.
        name: String,
        /// Its arguments, short.
        args: String,
        /// Its answer, short (empty while running).
        result: String,
        /// It failed.
        failed: bool,
    },
    /// A notice (retrying, a budget, a stop).
    Notice(String),
    /// The history was compacted here.
    Compacted {
        /// Tokens before.
        before: u64,
        /// Tokens after.
        after: u64,
    },
    /// A subagent's run (M8-5b1): a read-only helper that worked on a copy
    /// of the station. Saved as `{"agent": kind, "task", "steps",
    /// "summary", "failed"}`.
    Agent {
        /// Its kind (the definition's name).
        kind: String,
        /// What it was asked.
        task: String,
        /// Its tool calls so far, one short line each.
        steps: Vec<String>,
        /// Its answer (empty while it runs).
        summary: String,
        /// It failed or was stopped.
        failed: bool,
    },
}

impl Shown {
    /// The user's words with no picture.
    #[must_use]
    pub fn user(text: impl Into<String>) -> Self {
        Self::User {
            text: text.into(),
            images: 0,
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Self::User { text, images } => {
                let mut v = json!({ "user": text });
                if *images > 0 {
                    v["images"] = json!(images);
                }
                v
            }
            Self::Assistant {
                text,
                thinking,
                meta,
            } => {
                let mut v = json!({"assistant": text, "thinking": thinking});
                if let Some(m) = meta {
                    v["meta"] = m.to_json();
                }
                v
            }
            Self::Tool {
                name,
                args,
                result,
                failed,
            } => json!({"tool": name, "args": args, "result": result, "failed": failed}),
            Self::Notice(t) => json!({"notice": t}),
            Self::Compacted { before, after } => json!({"compacted": [before, after]}),
            Self::Agent {
                kind,
                task,
                steps,
                summary,
                failed,
            } => {
                json!({"agent": kind, "task": task, "steps": steps, "summary": summary, "failed": failed})
            }
        }
    }

    fn from_json(v: &Value) -> Option<Self> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        if let Some(t) = s("user") {
            return Some(Self::User {
                text: t,
                images: v
                    .get("images")
                    .and_then(Value::as_u64)
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or(0),
            });
        }
        if let Some(t) = s("assistant") {
            return Some(Self::Assistant {
                text: t,
                thinking: s("thinking").unwrap_or_default(),
                meta: v.get("meta").and_then(TurnMeta::from_json),
            });
        }
        if let Some(n) = s("tool") {
            return Some(Self::Tool {
                name: n,
                args: s("args").unwrap_or_default(),
                result: s("result").unwrap_or_default(),
                failed: v.get("failed").and_then(Value::as_bool).unwrap_or(false),
            });
        }
        if let Some(t) = s("notice") {
            return Some(Self::Notice(t));
        }
        if let Some(kind) = s("agent") {
            let summary = s("summary").unwrap_or_default();
            let failed = v.get("failed").and_then(Value::as_bool).unwrap_or(false);
            // A row kept while its subagent still ran: subagents are not
            // kept, so it never finishes (not shown as working forever).
            let unfinished = summary.is_empty() && !failed;
            return Some(Self::Agent {
                kind,
                task: s("task").unwrap_or_default(),
                steps: v
                    .get("steps")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default(),
                summary: if unfinished {
                    agents::CLOSED.to_owned()
                } else {
                    summary
                },
                failed: failed || unfinished,
            });
        }
        let c = v.get("compacted")?.as_array()?;
        Some(Self::Compacted {
            before: c.first()?.as_u64()?,
            after: c.get(1)?.as_u64()?,
        })
    }
}

/// The model a chat stays on after its own provider's model declined and
/// a fallback answered ("Send the request to one of the fallback models and
/// keep the conversation on the model that answered", Anthropic's refusals
/// reference, read 2026-12-23), until the user goes back (`ai.fallback
/// reset=true`, the panel's "Back to" button).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sticky {
    /// The provider's id.
    pub provider: String,
    /// The model, as the fallback chain asked for it.
    pub model: String,
}

/// A chat's tool as saved: `deferred` only when the tool is deferred, so
/// chats without deferred tools save as before.
fn tool_json(t: &ToolSpec) -> Value {
    let mut v = json!({"name": t.name, "description": t.description, "schema": t.schema});
    if t.deferred {
        v["deferred"] = json!(true);
    }
    v
}

/// A chat.
#[derive(Debug, Clone, PartialEq)]
pub struct Chat {
    /// Its id (`chat-…`).
    pub id: String,
    /// Its title (the first request, short).
    pub title: String,
    /// When it began (s since 1970).
    pub created: u64,
    /// The provider it talks to.
    pub provider: String,
    /// The system prompt, fixed when it began.
    pub system: String,
    /// The tools, fixed when it began.
    pub tools: Vec<ToolSpec>,
    /// How its tools were chosen when it began.
    pub tool_mode: ToolMode,
    /// What the model gets.
    pub history: Vec<Message>,
    /// What the user sees.
    pub transcript: Vec<Shown>,
    /// Notes kept word for word through compaction.
    pub pins: Vec<String>,
    /// Transcript entries the user left out of the next summary.
    pub excluded: BTreeSet<usize>,
    /// Tokens used so far.
    pub usage: ai_core::Usage,
    /// What it cost so far (priced turns).
    pub cost: f64,
    /// The fallback model it stays on after a decline (none: its own
    /// provider's model). Saved as `"sticky": {"provider", "model"}`.
    pub sticky: Option<Sticky>,
    /// The user's instructions for this chat (`ai.instructions`; empty:
    /// none). They reach the model in the user's messages, never in the
    /// system prompt, which stays fixed ([`Chat::instructions_for_next`]).
    pub instructions: String,
    /// The instructions as the model last got them: a change goes with the
    /// next message as a note.
    pub instructions_sent: String,
    /// The tool results that were cut, kept whole for `read_more` and
    /// `ai.result` ([`results::ResultStore`]). Saved as `"stash"`.
    pub stash: results::ResultStore,
    /// The skills loaded in this chat, by name, in the order loaded: a
    /// summary keeps their content word for word. Saved as `"skills"`.
    pub skills: Vec<String>,
    /// The memory as the model knows it (M8-5a2): what its first message
    /// carried, or a change note since; a later change goes as a note, a
    /// summary keeps it word for word. Saved as `"memory_sent"`.
    pub memory_sent: memory::Blocks,
}

impl Chat {
    /// A new chat with a provider, its tools as the provider alone says
    /// (the compact set when it is marked for it, else
    /// [`DEFAULT_TOOL_MODE`]); [`Chat::with_mode`] takes the mode the
    /// settings chose ([`AiSettings::tool_mode`]).
    #[must_use]
    pub fn new(provider: &Provider) -> Self {
        let mode = if provider.compact_tools {
            ToolMode::Compact
        } else {
            DEFAULT_TOOL_MODE
        };
        Self::with_mode(provider, mode)
    }

    /// A new chat with a provider and its tools in `mode`.
    #[must_use]
    pub fn with_mode(provider: &Provider, mode: ToolMode) -> Self {
        let created = ai_core::usage::now();
        Self {
            id: format!("chat-{created}-{}", &mcp::random_hex()[..6]),
            title: String::new(),
            created,
            provider: provider.id.clone(),
            system: system_prompt(),
            tools: tools(mode),
            tool_mode: mode,
            history: Vec::new(),
            transcript: Vec::new(),
            pins: Vec::new(),
            excluded: BTreeSet::new(),
            usage: ai_core::Usage::default(),
            cost: 0.0,
            sticky: None,
            instructions: String::new(),
            instructions_sent: String::new(),
            stash: results::ResultStore::default(),
            skills: Vec::new(),
            memory_sent: memory::Blocks::default(),
        }
    }

    /// What the next user message carries about the chat's instructions,
    /// and the instructions then count as sent: in the chat's first
    /// message the instructions as `<instructions>…</instructions>` (none
    /// when there are none); later, only when they changed since the model
    /// last got them, a note `<instructions changed>…</instructions
    /// changed>` with the new ones (or that there are none now). The
    /// system prompt never changes, so the provider's cached prefix stays.
    pub fn instructions_for_next(&mut self) -> Option<String> {
        let first = self.history.is_empty();
        let now = self.instructions.trim();
        let said = if first {
            (!now.is_empty()).then(|| format!("<instructions>{now}</instructions>"))
        } else if now == self.instructions_sent.trim() {
            None
        } else if now.is_empty() {
            Some(format!(
                "<instructions changed>{INSTRUCTIONS_NONE}</instructions changed>"
            ))
        } else {
            Some(format!(
                "<instructions changed>{now}</instructions changed>"
            ))
        };
        self.instructions_sent = now.to_owned();
        said
    }

    /// The history ends in tool calls still waiting for their results.
    #[must_use]
    pub fn waiting_for_tools(&self) -> bool {
        self.history
            .last()
            .is_some_and(|m| m.role == Role::Assistant && m.tool_calls().next().is_some())
    }

    /// As JSON (chats are saved so; no secrets in them).
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "id": self.id, "title": self.title, "created": self.created, "provider": self.provider,
            // `compact_tools` too, for versions that knew no tool modes.
            "system": self.system, "tool_mode": self.tool_mode.id(),
            "compact_tools": self.tool_mode == ToolMode::Compact,
            "tools": self.tools.iter().map(tool_json).collect::<Vec<_>>(),
            "history": self.history.iter().map(Message::to_json).collect::<Vec<_>>(),
            "transcript": self.transcript.iter().map(Shown::to_json).collect::<Vec<_>>(),
            "pins": self.pins, "excluded": self.excluded.iter().collect::<Vec<_>>(),
            "usage": [self.usage.input, self.usage.cache_read, self.usage.cache_write, self.usage.output],
            "cost": self.cost,
        });
        if let Some(s) = &self.sticky {
            v["sticky"] = json!({"provider": s.provider, "model": s.model});
        }
        // Only when there are some: a chat without instructions saves as
        // before.
        if !self.instructions.is_empty() {
            v["instructions"] = json!(self.instructions);
        }
        if !self.instructions_sent.is_empty() {
            v["instructions_sent"] = json!(self.instructions_sent);
        }
        // Only when a result was cut: other chats save as before.
        if !self.stash.is_empty() {
            v["stash"] = self.stash.to_json();
        }
        // Only when a skill was loaded: other chats save as before.
        if !self.skills.is_empty() {
            v["skills"] = json!(self.skills);
        }
        // Only when something was remembered: other chats save as before.
        if !self.memory_sent.is_empty() {
            v["memory_sent"] = self.memory_sent.to_json();
        }
        v
    }

    /// A chat saved with [`Chat::to_json`].
    #[must_use]
    pub fn from_json(v: &Value) -> Option<Self> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        let arr = |k: &str| {
            v.get(k)
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        let u = arr("usage");
        let n = |i: usize| u.get(i).and_then(Value::as_u64).unwrap_or(0);
        let tools: Vec<ToolSpec> = arr("tools")
            .iter()
            .filter_map(|t| {
                Some(ToolSpec {
                    name: t.get("name")?.as_str()?.to_owned(),
                    description: t.get("description")?.as_str()?.to_owned(),
                    schema: t.get("schema")?.clone(),
                    deferred: t.get("deferred").and_then(Value::as_bool).unwrap_or(false),
                })
            })
            .collect();
        // Chats saved before tool modes have `compact_tools` only; their
        // tools say the rest.
        let tool_mode = s("tool_mode")
            .and_then(|m| ToolMode::from_id(&m))
            .unwrap_or_else(|| {
                if v.get("compact_tools").and_then(Value::as_bool) == Some(true) {
                    ToolMode::Compact
                } else if tools.iter().any(|t| t.deferred) {
                    ToolMode::Deferred
                } else {
                    ToolMode::Full
                }
            });
        Some(Self {
            id: s("id")?,
            title: s("title").unwrap_or_default(),
            created: v.get("created").and_then(Value::as_u64).unwrap_or(0),
            provider: s("provider")?,
            system: s("system").unwrap_or_else(system_prompt),
            tools,
            tool_mode,
            history: arr("history")
                .iter()
                .filter_map(Message::from_json)
                .collect(),
            transcript: arr("transcript")
                .iter()
                .filter_map(Shown::from_json)
                .collect(),
            pins: arr("pins")
                .iter()
                .filter_map(|p| p.as_str().map(str::to_owned))
                .collect(),
            excluded: arr("excluded")
                .iter()
                .filter_map(|x| x.as_u64().and_then(|n| usize::try_from(n).ok()))
                .collect(),
            usage: ai_core::Usage {
                input: n(0),
                cache_read: n(1),
                cache_write: n(2),
                output: n(3),
            },
            cost: v.get("cost").and_then(Value::as_f64).unwrap_or(0.0),
            // Chats saved before fallbacks existed have none.
            sticky: v.get("sticky").and_then(|s| {
                let text = |k: &str| {
                    s.get(k)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .map(str::to_owned)
                };
                Some(Sticky {
                    provider: text("provider")?,
                    model: text("model")?,
                })
            }),
            // Chats saved before per-chat instructions have none.
            instructions: s("instructions").unwrap_or_default(),
            instructions_sent: s("instructions_sent").unwrap_or_default(),
            // Chats saved before results were cut keep none.
            stash: results::ResultStore::from_json(v.get("stash")),
            // Chats saved before skills loaded none.
            skills: arr("skills")
                .iter()
                .filter_map(|s| s.as_str().map(str::to_owned))
                .collect(),
            // Chats saved before memory knew none.
            memory_sent: memory::Blocks::from_json(v.get("memory_sent")),
        })
    }

    /// Take a finished turn: into the history and the transcript, with
    /// what it used and cost under its answer (an answer of tool calls
    /// only shows that line alone). The chat's tokens count every
    /// attempt.
    pub fn take_turn(&mut self, turn: &Turn, meta: Option<TurnMeta>) {
        let thinking: String = turn
            .message
            .parts
            .iter()
            .filter_map(|p| match p {
                Part::Thinking(t) => Some(t.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        let text = turn.message.text();
        let cost = meta.as_ref().and_then(|m| m.cost);
        if !text.is_empty() || !thinking.is_empty() || meta.is_some() {
            self.transcript.push(Shown::Assistant {
                text,
                thinking,
                meta,
            });
        }
        for (_, name, input) in turn.message.tool_calls() {
            self.transcript.push(Shown::Tool {
                name: name.to_owned(),
                args: short(&args_text(input), 160),
                result: String::new(),
                failed: false,
            });
        }
        self.history.push(turn.message.clone());
        self.usage = self.usage.plus(turn.billed());
        self.cost += cost.unwrap_or(0.0);
    }

    /// The results of the last turn's tool calls, in its order: into the
    /// history (one message) and the transcript.
    pub fn take_results(&mut self, results: Vec<(String, String, mcp::ToolResult)>) {
        let mut parts = Vec::new();
        for (id, name, r) in results {
            let text: String = r
                .content
                .iter()
                .filter_map(|c| c.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            if let Some(Shown::Tool { result, failed, .. }) = self
                .transcript
                .iter_mut()
                .rev()
                .find(|s| matches!(s, Shown::Tool { name: n, result, .. } if n == &name && result.is_empty()))
            {
                *result = short(&text, 400);
                *failed = r.is_error;
            }
            parts.push(Part::ToolResult {
                id,
                name,
                parts: result_parts(&r),
                is_error: r.is_error,
            });
        }
        self.history.push(Message {
            role: Role::User,
            parts,
            native: None,
        });
    }
}

/// A tool call's arguments as the Command line writes them:
/// `paths=Path_10 to=Table.top offset=50` (text with spaces quoted).
#[must_use]
pub fn args_text(input: &Value) -> String {
    let Some(map) = input.as_object() else {
        return input.to_string();
    };
    map.iter()
        .map(|(k, v)| match v {
            Value::String(s) if s.is_empty() || s.contains(char::is_whitespace) => {
                format!("{k}=\"{s}\"")
            }
            Value::String(s) => format!("{k}={s}"),
            other => format!("{k}={other}"),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The first `n` characters, with `…` when cut.
#[must_use]
pub fn short(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        s.to_owned()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

/// A provider's refusal category as the transcript names it (`None`: the
/// provider named none, which is a final value).
fn category_text(category: Option<&str>) -> &str {
    category
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .unwrap_or("no category")
}

/// What the transcript says of a declined turn: the provider's category,
/// the start of what the model had written before it stopped (shown here
/// only: a declined turn is never kept in the history) and what to do
/// next. `taken_back`: the user's request is out of the history and with
/// the user again; else the turn was declined in the middle of a tool
/// loop, whose history stays.
#[must_use]
pub fn declined_notice(category: Option<&str>, partial: &str, taken_back: bool) -> String {
    let mut s = format!("declined: {}", category_text(category));
    let said = short(partial, 300);
    if !said.is_empty() {
        s.push_str(": ");
        s.push_str(&said);
    }
    s.push_str(if taken_back {
        " (nothing was run and the request is not kept: rephrase it and send it again)"
    } else {
        " (nothing from this answer was run or kept, the work before it stays: say how to go on)"
    });
    s
}

/// What the transcript says when the summary of a full context was
/// declined.
#[must_use]
pub fn declined_summary_notice(category: Option<&str>) -> String {
    format!(
        "the summary was declined: {} (the history stays as it was)",
        category_text(category)
    )
}

/// What the transcript says when the fallback chain moves on to the next
/// model: who could not answer and why, who is asked instead (its prompt
/// cache starts cold: caches are per model), and the start of what the
/// first model had written before it declined (shown here only, never
/// kept in the history).
#[must_use]
pub fn fallback_notice(
    from: &(String, String),
    to: &(String, String),
    reason: &str,
    partial: &str,
) -> String {
    let mut s = ai_core::client::fallback_words(from, to, reason);
    s.push_str(" (its cache starts cold)");
    let said = short(partial, 300);
    if !said.is_empty() {
        s.push_str("; not kept from the first answer: ");
        s.push_str(&said);
    }
    s
}

/// The fallback chain of a request to `p`: `p` itself first, then each of
/// its fallback models in order, as a provider to ask (a target on the same
/// provider is `p` with that model; a target on another provider is that
/// provider as the user set it up, with the target's model). A target whose
/// provider is not set up, or for which `allowed(provider id)` is false
/// (its budget is reached), is left out; the second list says which, in
/// words, for a notice. `p` itself is never left out here (the session's
/// budget check before the request covers it).
#[must_use]
pub fn chain(
    ai: &AiSettings,
    p: &Provider,
    allowed: &dyn Fn(&str) -> bool,
) -> (Vec<Provider>, Vec<String>) {
    chain_in(&ai.providers, p, allowed)
}

/// [`chain`] over a list of providers set up.
#[must_use]
pub fn chain_in(
    providers: &[Provider],
    p: &Provider,
    allowed: &dyn Fn(&str) -> bool,
) -> (Vec<Provider>, Vec<String>) {
    let mut out = vec![p.clone()];
    let mut left = Vec::new();
    for t in p.fallbacks.iter().take(ai_core::providers::MAX_FALLBACKS) {
        let base = match t.provider.as_deref() {
            None => Some(p),
            Some(id) if id.eq_ignore_ascii_case(&p.id) => Some(p),
            Some(id) => providers.iter().find(|x| x.id.eq_ignore_ascii_case(id)),
        };
        let Some(base) = base else {
            left.push(format!(
                "{} ({}): no such provider is set up",
                t.model,
                t.provider.as_deref().unwrap_or_default()
            ));
            continue;
        };
        if !allowed(&base.id) {
            left.push(format!("{} ({}): its budget is reached", t.model, base.id));
            continue;
        }
        let mut e = base.clone();
        e.model.clone_from(&t.model);
        // A fallback's own fallbacks are not followed.
        e.fallbacks = Vec::new();
        out.push(e);
    }
    (out, left)
}

/// The fallback models of the provider `own` (its id) as `ai.fallback
/// models=` takes them: `provider:model` each, comma separated (the same
/// provider by its own id, so a model name with a `:` in it reads back
/// whole).
#[must_use]
pub fn fallback_list(targets: &[ai_core::providers::FallbackTarget], own: &str) -> String {
    targets
        .iter()
        .map(|t| format!("{}:{}", t.provider.as_deref().unwrap_or(own), t.model))
        .collect::<Vec<_>>()
        .join(",")
}

/// Read `ai.fallback models=` for the provider `own` (its id and model):
/// comma separated items, each `model` (the same provider) or
/// `provider:model`. An item is `provider:model` only when the part before
/// its first `:` is the id of a provider set up or `own`'s id (a provider
/// being added is not in `providers` yet), so model names with a `:`
/// (`qwen3:8b`) stay whole. Empty items are skipped; an empty list clears.
///
/// # Errors
/// More than [`ai_core::providers::MAX_FALLBACKS`] models, a provider
/// without a model, or the provider's own model.
pub fn parse_fallbacks(
    text: &str,
    own: (&str, &str),
    providers: &[Provider],
) -> Result<Vec<ai_core::providers::FallbackTarget>, String> {
    use ai_core::providers::{FallbackTarget, MAX_FALLBACKS};
    let mut out: Vec<FallbackTarget> = Vec::new();
    for item in text.split(',').map(str::trim).filter(|i| !i.is_empty()) {
        let set_up = item.split_once(':').and_then(|(id, model)| {
            let id = id.trim();
            let known = if id.eq_ignore_ascii_case(own.0) {
                Some(own.0.to_owned())
            } else {
                providers
                    .iter()
                    .find(|p| p.id.eq_ignore_ascii_case(id))
                    .map(|p| p.id.clone())
            };
            known.map(|id| (id, model.trim().to_owned()))
        });
        let (provider, model) = match set_up {
            Some((id, model)) => (Some(id), model),
            None => (None, item.to_owned()),
        };
        if model.is_empty() {
            return Err(format!(
                "{item}: give the model after the provider (provider:model)"
            ));
        }
        // The provider's own id names the same provider.
        let provider = provider.filter(|id| !id.eq_ignore_ascii_case(own.0));
        if provider.is_none() && model == own.1 {
            return Err(format!(
                "{model} is {}'s own model: a fallback must be another model or provider",
                own.0
            ));
        }
        let t = FallbackTarget { provider, model };
        if !out.contains(&t) {
            out.push(t);
        }
    }
    if out.len() > MAX_FALLBACKS {
        return Err(format!(
            "at most {MAX_FALLBACKS} fallback models (got {})",
            out.len()
        ));
    }
    Ok(out)
}

/// A fallback model in words: `gpt-6.2-sol (openai)`; a model of the same
/// provider names that provider, `own`.
#[must_use]
pub fn fallback_text(t: &ai_core::providers::FallbackTarget, own: &str) -> String {
    format!("{} ({})", t.model, t.provider.as_deref().unwrap_or(own))
}

/// The assistant's settings (`ai.json`; no secrets).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AiSettings {
    /// The providers set up.
    pub providers: Vec<Provider>,
    /// The one used for new chats.
    pub default: Option<String>,
    /// Spending limits: for all providers together and each provider's
    /// own.
    pub budgets: Budgets,
    /// Compact when the context is this full (0–1; default 0.8).
    pub compact_at: Option<f64>,
    /// What the assistant may change without asking (default Ask).
    pub mode: crate::settings::PermissionMode,
    /// How new chats get their tools, per provider id: all or deferred (a
    /// provider marked for the compact set has it whatever this says; one
    /// without an entry takes [`DEFAULT_TOOL_MODE`]). See
    /// [`AiSettings::tool_mode`].
    pub tool_modes: BTreeMap<String, ToolMode>,
    /// The engine commands the assistant runs without a change card in Ask
    /// mode (`ai.allow`; saved as `"allow"`). Each covers its command only
    /// while [`crate::agent::allow_rule_applies`] says it can
    /// ([`allow::call_mode`]).
    pub allow: BTreeSet<String>,
    /// What the user chose about skills: other assistants' too, the ones
    /// switched off ([`skills::SkillPrefs`]).
    pub skills: skills::SkillPrefs,
    /// The model a chat's summary goes to (`ai.budget summary=`; saved as
    /// `"summary"`); none: the model that serves the chat
    /// ([`models::summary_provider`]).
    pub summary: Option<ai_core::providers::FallbackTarget>,
    /// The providers' models lists as last read (`ai-models.json` beside
    /// `ai.json`, never inside it; [`AiSettings::keep_models`]).
    pub models: std::sync::Arc<models::ModelLists>,
    where_: Option<PathBuf>,
    /// The key store given to these settings ([`AiSettings::with_store`]),
    /// in place of the system's.
    store: Option<InjectedStore>,
    /// Keys kept or forgotten through these settings
    /// ([`AiSettings::key_writes`]).
    key_writes: KeyWrites,
    /// The memory of settings kept in memory (a verification run, a test):
    /// never a file ([`AiSettings::memory_place`]; M8-5a2).
    memory_mem: memory::Shelf,
}

/// A key store given to [`AiSettings`] (tests, verification runs). Two
/// settings are equal in it when they share the same store.
#[derive(Clone)]
struct InjectedStore(std::sync::Arc<dyn ai_core::secrets::SecretStore>);

impl std::fmt::Debug for InjectedStore {
    /// Never what it holds.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InjectedStore")
    }
}

impl PartialEq for InjectedStore {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

/// The environment variable that keeps keys in memory only, for a child
/// process a test starts (its whole environment chosen by the test):
/// `OPENSTATION_SECRET_STORE=memory`. Nothing is kept after the process
/// ends; harmless if a user sets it.
pub const SECRET_STORE_VAR: &str = "OPENSTATION_SECRET_STORE";

impl AiSettings {
    /// The folder beside the user's settings.
    #[must_use]
    pub fn folder() -> Option<PathBuf> {
        crate::settings::default_store().and_then(|p| p.parent().map(std::path::Path::to_path_buf))
    }

    /// Kept in memory only (verification runs, tests).
    #[must_use]
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// The settings in `folder` (defaults when missing).
    #[must_use]
    pub fn load(folder: Option<PathBuf>) -> Self {
        let path = folder.map(|f| f.join("ai.json"));
        let v: Value = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_else(|| json!({}));
        // The models lists live in a file of their own (M8-2a10).
        let models = std::sync::Arc::new(models::ModelLists::load(
            path.as_ref()
                .and_then(|p| p.parent())
                .map(|d| d.join(models::MODELS_FILE))
                .as_deref(),
        ));
        Self {
            where_: path,
            models,
            ..Self::from_json(&v)
        }
    }

    /// The settings in `folder` (in memory when `None`), with their keys in
    /// `store` and never in the system's credential store: the one way
    /// tests make settings (docs/decisions.md, package M8-3c3). Their
    /// sign-in reads no variable, file or program of this computer either
    /// ([`AiSettings::env`]).
    #[must_use]
    pub fn with_store(
        folder: Option<PathBuf>,
        store: std::sync::Arc<dyn ai_core::secrets::SecretStore>,
    ) -> Self {
        Self {
            store: Some(InjectedStore(store)),
            ..Self::load(folder)
        }
    }

    /// The settings as `ai.json` holds them (no secrets, no place).
    #[must_use]
    pub fn to_json(&self) -> Value {
        let mut v = json!({
            "providers": self.providers.iter().map(Provider::to_json).collect::<Vec<_>>(),
            "default": self.default,
            "budget": self.budgets.total.to_json(),
            "budgets": self.budgets.per_provider_json(),
            "compact_at": self.compact_at,
            "mode": self.mode.id(),
            "tool_modes": self
                .tool_modes
                .iter()
                .map(|(id, m)| (id.clone(), json!(m.id())))
                .collect::<serde_json::Map<String, Value>>(),
        });
        // Only when there are some: settings without rules save as before.
        if !self.allow.is_empty() {
            v["allow"] = json!(self.allow);
        }
        self.skills.write_into(&mut v);
        // Only when set: settings without a summary model save as before.
        if let Some(t) = &self.summary {
            v["summary"] = t.to_json();
        }
        v
    }

    /// From `ai.json`'s text, kept in memory (missing fields take their
    /// defaults, so older files load).
    #[must_use]
    pub fn from_json(v: &Value) -> Self {
        Self {
            providers: v
                .get("providers")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Provider::from_json).collect())
                .unwrap_or_default(),
            default: v.get("default").and_then(Value::as_str).map(str::to_owned),
            budgets: Budgets::from_json(v.get("budget"), v.get("budgets")),
            compact_at: v.get("compact_at").and_then(Value::as_f64),
            mode: v
                .get("mode")
                .and_then(Value::as_str)
                .and_then(crate::settings::PermissionMode::from_id)
                .unwrap_or_default(),
            // Files written before tool modes have none; an entry this
            // version does not know is left out (the default applies).
            tool_modes: v
                .get("tool_modes")
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .filter_map(|(id, x)| {
                            let mode = ToolMode::from_id(x.as_str()?)?;
                            (mode != ToolMode::Compact).then(|| (id.clone(), mode))
                        })
                        .collect()
                })
                .unwrap_or_default(),
            // Files written before allow rules have none.
            allow: v
                .get("allow")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|n| !n.is_empty())
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            // Files written before skills have no choices about them.
            skills: skills::SkillPrefs::from_json(v),
            // Files written before summary models have none.
            summary: v
                .get("summary")
                .and_then(ai_core::providers::FallbackTarget::from_json),
            models: std::sync::Arc::default(),
            where_: None,
            store: None,
            key_writes: KeyWrites::default(),
            memory_mem: memory::Shelf::default(),
        }
    }

    /// The folder these settings live in (the parent of their `ai.json`;
    /// none in memory): every file of the assistant's stage 5 (the user's
    /// skills, and later memory, hooks and the chat index) is found from
    /// here, never from [`AiSettings::folder`], so a test's settings in a
    /// folder of its own read nothing of the user's.
    #[must_use]
    pub fn profile_dir(&self) -> Option<PathBuf> {
        self.where_
            .as_ref()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
    }

    /// Where the assistant's memory is (M8-5a2): the files below the
    /// profile, or for settings in memory this run's memory alone (copies
    /// of these settings share it).
    #[must_use]
    pub fn memory_place(&self) -> memory::Place {
        memory::Place::new(self.profile_dir(), self.memory_mem.clone())
    }

    /// The user's own skills folder (`<profile>/skills`; none in memory).
    #[must_use]
    pub fn skills_dir(&self) -> Option<PathBuf> {
        self.profile_dir().map(|d| d.join("skills"))
    }

    /// The home folder other assistants' skills are read below: the one a
    /// test gave ([`skills::SkillPrefs::home`]), else the home of the
    /// environment these settings sign in from (none for settings in memory
    /// or given a store, [`AiSettings::env`]: a verification run or a test
    /// never reads the user's home).
    #[must_use]
    pub fn skills_home(&self) -> Option<PathBuf> {
        self.skills.home.clone().or_else(|| self.env().home())
    }

    /// Every skill these settings offer ([`skills::scan`]).
    #[must_use]
    pub fn skill_catalog(&self) -> skills::Catalog {
        skills::scan(
            self.profile_dir().as_deref(),
            self.skills_home().as_deref(),
            self.skills.other,
            &self.skills.off,
        )
    }

    /// How new chats with `p` get their tools: the compact set when `p` is
    /// marked for it, else the mode chosen for it (`ai.model tools=`), else
    /// [`DEFAULT_TOOL_MODE`].
    #[must_use]
    pub fn tool_mode(&self, p: &Provider) -> ToolMode {
        if p.compact_tools {
            return ToolMode::Compact;
        }
        self.tool_modes
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(&p.id))
            .map_or(DEFAULT_TOOL_MODE, |(_, m)| *m)
    }

    /// Choose how new chats with the provider `id` get their tools (the
    /// compact set is the provider's own mark, kept in `ai.json` as
    /// before). Chats already begun keep theirs.
    ///
    /// # Errors
    /// No provider has that id.
    pub fn set_tool_mode(&mut self, id: &str, mode: ToolMode) -> Result<(), String> {
        let p = self
            .providers
            .iter_mut()
            .find(|p| p.id.eq_ignore_ascii_case(id))
            .ok_or_else(|| format!("there is no provider {id}"))?;
        p.compact_tools = mode == ToolMode::Compact;
        let own = p.id.clone();
        self.tool_modes.retain(|k, _| !k.eq_ignore_ascii_case(&own));
        if mode != ToolMode::Compact {
            self.tool_modes.insert(own, mode);
        }
        Ok(())
    }

    /// Save (a no-op in memory).
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn save(&self) -> Result<(), String> {
        let Some(p) = &self.where_ else {
            return Ok(());
        };
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(
            p,
            serde_json::to_string_pretty(&self.to_json()).unwrap_or_default(),
        )
        .map_err(|e| e.to_string())
    }

    /// The provider of an id, or the default (or the first).
    #[must_use]
    pub fn provider(&self, id: Option<&str>) -> Option<&Provider> {
        let want = id.or(self.default.as_deref());
        match want {
            Some(w) => self.providers.iter().find(|p| p.id.eq_ignore_ascii_case(w)),
            None => self.providers.first(),
        }
    }

    /// Where chats are kept.
    #[must_use]
    pub fn chats_dir(&self) -> Option<PathBuf> {
        self.where_
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.join("ai-chats")))
    }

    /// The spending ledger.
    #[must_use]
    pub fn ledger(&self) -> Ledger {
        Ledger::load(
            self.where_
                .as_ref()
                .and_then(|p| p.parent().map(|d| d.join("ai-usage.jsonl"))),
        )
    }

    /// The spending ledger every session of this process records into and
    /// measures its budgets against (M8-5b1): one per ledger file, loaded
    /// once while any session holds it, so a chat, its subagents and its
    /// summaries are counted together ([`agents::shared_ledger_at`]). In
    /// memory: a ledger of its own each time.
    #[must_use]
    pub fn shared_ledger(&self) -> agents::SharedLedger {
        agents::shared_ledger_at(
            self.where_
                .as_ref()
                .and_then(|p| p.parent().map(|d| d.join("ai-usage.jsonl"))),
        )
    }

    /// The user's own subagent definitions (`<profile>/agents`; none in
    /// memory).
    #[must_use]
    pub fn agents_dir(&self) -> Option<PathBuf> {
        self.profile_dir().map(|d| d.join("agents"))
    }

    /// Every subagent definition these settings offer: the built-in ones
    /// and the user's ([`agents::scan`]).
    #[must_use]
    pub fn agent_catalog(&self) -> agents::Catalog {
        agents::scan(self.agents_dir().as_deref())
    }

    /// Where the providers' last reported rate limits are kept
    /// (`ai-limits.json`; none in memory).
    #[must_use]
    pub fn limits_path(&self) -> Option<PathBuf> {
        self.where_
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.join("ai-limits.json")))
    }

    /// The price table: the catalog with the user's `prices.json`.
    #[must_use]
    pub fn prices(&self) -> PriceTable {
        self.where_
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.join("prices.json")))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map_or_else(PriceTable::default, |t| PriceTable::with_overrides(&t))
    }

    /// Kept in memory only (verification runs): no file is read or
    /// written. Keys follow [`AiSettings::keys_in_memory`].
    #[must_use]
    pub fn in_memory_only(&self) -> bool {
        self.where_.is_none()
    }

    /// Keys are kept in memory (or in the store these settings were given),
    /// never in the system's credential store: settings in memory, settings
    /// made [`AiSettings::with_store`], or a process started with
    /// `OPENSTATION_SECRET_STORE=memory` ([`SECRET_STORE_VAR`]).
    #[must_use]
    pub fn keys_in_memory(&self) -> bool {
        self.in_memory_only()
            || self.store.is_some()
            || std::env::var(SECRET_STORE_VAR)
                .is_ok_and(|v| v.trim().eq_ignore_ascii_case("memory"))
    }

    /// Where keys are kept: the store these settings were given, else
    /// memory when [`AiSettings::keys_in_memory`] (one store for the whole
    /// process), else the system's credential store.
    #[must_use]
    pub fn secrets(&self) -> std::sync::Arc<dyn ai_core::secrets::SecretStore> {
        use ai_core::secrets::{MemoryStore, SecretStore};
        use std::sync::{Arc, OnceLock};
        static MEMORY: OnceLock<Arc<MemoryStore>> = OnceLock::new();
        static SYSTEM: OnceLock<Arc<dyn SecretStore>> = OnceLock::new();
        if let Some(InjectedStore(s)) = &self.store {
            return Arc::clone(s);
        }
        if self.keys_in_memory() {
            let memory: Arc<dyn SecretStore> = MEMORY.get_or_init(Arc::default).clone();
            memory
        } else {
            Arc::clone(SYSTEM.get_or_init(|| Arc::from(ai_core::secrets::system())))
        }
    }

    /// The environment the sign-in step reads (variables, the home folder,
    /// files such as `~/.aws/config`, other programs): an empty one for
    /// settings in memory and for settings given a store
    /// ([`AiSettings::with_store`]), so a verification run or a test never
    /// reads the user's environment or runs their commands; this process's
    /// own otherwise. Under `OPENSTATION_SECRET_STORE=memory` it stays this
    /// process's own: that variable is set only on a child process whose
    /// whole environment the test chose.
    #[must_use]
    pub fn env(&self) -> std::sync::Arc<dyn ai_core::auth::Env> {
        if self.in_memory_only() || self.store.is_some() {
            std::sync::Arc::new(ai_core::auth::MapEnv::empty())
        } else {
            std::sync::Arc::new(ai_core::auth::SystemEnv)
        }
    }

    /// Compact when the context is this full.
    #[must_use]
    pub fn compact_share(&self) -> f64 {
        self.compact_at.unwrap_or(0.8)
    }

    /// The key-store names (`OpenStation/ai/<id>`) of the providers that
    /// sign in with a kept key, in the providers' order.
    #[must_use]
    pub fn stored_key_names(&self) -> Vec<String> {
        self.providers
            .iter()
            .filter(|p| matches!(p.auth, ai_core::providers::Auth::StoredKey(_)))
            .map(|p| ai_core::secrets::key_name(&p.id))
            .collect()
    }

    /// Ask the key store once for every kept key of the providers, on a
    /// thread of its own, and return at once. A store that remembers its
    /// answers ([`ai_core::secrets::Cached`], the store of macOS and Linux)
    /// then answers [`ai_core::secrets::SecretStore::peek`] for them, so a
    /// window never waits for it: on those systems each read starts a
    /// program that may wait for the key ring's unlock dialog. The check
    /// itself says what it found for any store ([`KeyCheck::answer`]);
    /// `wake` is called when it has every answer.
    #[must_use]
    pub fn prime_secrets(&self, wake: Option<Wake>) -> KeyCheck {
        self.check_keys(self.stored_key_names(), wake)
    }

    /// Ask the key store for these names on a thread of its own (the store
    /// [`AiSettings::secrets`] gives) and return at once; `wake` is called
    /// when every name has its answer.
    #[must_use]
    pub fn check_keys(&self, names: Vec<String>, wake: Option<Wake>) -> KeyCheck {
        KeyCheck::start(self.secrets(), names, wake)
    }

    /// How many keys were kept or forgotten through these settings so far
    /// (`ai.key`, `ai.provider.remove`): Preferences asks the key store
    /// again when this changes, and otherwise only when it opens
    /// (docs/decisions.md, package REL-c3).
    #[must_use]
    pub fn key_writes(&self) -> u64 {
        self.key_writes.0
    }

    /// A key was kept or forgotten (or its store was asked to): see
    /// [`AiSettings::key_writes`]. Counted whether or not the store
    /// succeeded, since a failed write may still have changed what it
    /// holds.
    pub(crate) fn note_key_write(&mut self) {
        self.key_writes.0 = self.key_writes.0.wrapping_add(1);
    }
}

/// How many keys were kept or forgotten through one [`AiSettings`]. Not
/// part of what two settings are equal by: it counts events, it is no
/// setting.
#[derive(Debug, Clone, Copy, Default)]
struct KeyWrites(u64);

impl PartialEq for KeyWrites {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// A read of the key store on a thread of its own
/// ([`AiSettings::prime_secrets`], [`AiSettings::check_keys`]): for each
/// name it was given, whether a key is kept, or why the store could not
/// say. Never the key itself: a key read is registered with
/// [`ai_core::secrets::Redactor`] (scrubbed from every text from then on)
/// and dropped. Preferences shows its rows from this and from
/// [`ai_core::secrets::SecretStore::peek`], so the window never waits for
/// a key store on its own thread, on any system.
#[derive(Debug, Clone)]
pub struct KeyCheck {
    names: Vec<String>,
    state: std::sync::Arc<std::sync::Mutex<KeyCheckState>>,
}

/// What a [`KeyCheck`] has found so far.
#[derive(Debug, Default)]
struct KeyCheckState {
    /// Per name answered: `Ok(kept)`, or the store's error.
    answers: std::collections::HashMap<String, Result<bool, String>>,
    /// Every name has its answer.
    done: bool,
}

impl KeyCheck {
    fn start(
        store: std::sync::Arc<dyn ai_core::secrets::SecretStore>,
        names: Vec<String>,
        wake: Option<Wake>,
    ) -> Self {
        let check = Self {
            names,
            state: std::sync::Arc::default(),
        };
        if check.names.is_empty() {
            check.lock().done = true;
            return check;
        }
        let (names, state) = (check.names.clone(), std::sync::Arc::clone(&check.state));
        let spawned = std::thread::Builder::new()
            .name("openstation-key-check".to_owned())
            .spawn(move || {
                for name in names {
                    let answer = match store.get(&name) {
                        Ok(Some(key)) => {
                            ai_core::secrets::Redactor::register(&key);
                            Ok(true)
                        }
                        Ok(None) => Ok(false),
                        Err(e) => Err(ai_core::secrets::Redactor::scrub(&e).into_owned()),
                    };
                    lock_state(&state).answers.insert(name, answer);
                }
                lock_state(&state).done = true;
                if let Some(wake) = wake {
                    wake();
                }
            });
        if let Err(e) = spawned {
            // No thread: every name reads as failed now, and is asked again
            // at the next occasion (Preferences opening, a key change).
            let why = format!("no thread could be started to read the key store: {e}");
            let mut s = check.lock();
            for name in &check.names {
                s.answers.insert(name.clone(), Err(why.clone()));
            }
            s.done = true;
        }
        check
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, KeyCheckState> {
        lock_state(&self.state)
    }

    /// The names this check asks for.
    #[must_use]
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// This check asks for `name`.
    #[must_use]
    pub fn covers(&self, name: &str) -> bool {
        self.names.iter().any(|n| n == name)
    }

    /// What the store answered for `name`: `None` while it has not
    /// answered yet (or the name is not this check's), `Some(Ok(kept))`, or
    /// `Some(Err(why))` when the store could not be read.
    #[must_use]
    pub fn answer(&self, name: &str) -> Option<Result<bool, String>> {
        self.lock().answers.get(name).cloned()
    }

    /// Every name has its answer.
    #[must_use]
    pub fn done(&self) -> bool {
        self.lock().done
    }
}

fn lock_state(state: &std::sync::Mutex<KeyCheckState>) -> std::sync::MutexGuard<'_, KeyCheckState> {
    // The answers are only ever inserted one by one: a holder that
    // panicked left them whole.
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The context window of a provider's model (tokens) when no models list
/// is at hand: [`models::window`] with no list read (the provider's setting,
/// then the price table). Chats and `ai.context` call [`models::window`]
/// with the settings' lists; call that one wherever the lists are known.
#[must_use]
pub fn window(p: &Provider, prices: &PriceTable) -> u64 {
    models::window(p, &models::ModelLists::default(), prices)
}

/// What a request of this chat is estimated at (tokens).
#[must_use]
pub fn estimate(chat: &Chat) -> u64 {
    ai_core::context::breakdown(&chat.system, &chat.tools, &chat.history).total()
}

/// Time to compact: the context is fuller than `share` of `window`, no
/// tool round is open, and the messages hold enough to be worth a summary
/// (instructions and tool definitions stay whatever happens, so a chat
/// whose tools alone fill the share is not summarized after every round).
#[must_use]
pub fn should_compact(chat: &Chat, window: u64, share: f64) -> bool {
    let b = ai_core::context::breakdown(&chat.system, &chat.tools, &chat.history);
    let threshold = window as f64 * share;
    b.total() as f64 > threshold
        && ai_core::context::can_compact(&chat.history)
        // Whatever part of the messages it is (the station's blocks and
        // the attachments too, counted apart since M8-2a7).
        && b.conversation() as f64 > (threshold / 4.0).min(4_000.0)
}

/// The text the summarizer gets: the transcript, without what the user
/// left out.
#[must_use]
pub fn summary_request(chat: &Chat, focus: Option<&str>) -> Vec<Message> {
    let mut s =
        String::from("Summarize this session so the work can continue from the summary alone.\n");
    if let Some(f) = focus.map(str::trim).filter(|f| !f.is_empty()) {
        s.push_str(&format!("Keep in particular: {f}\n"));
    }
    s.push_str("\n<session>\n");
    for (i, t) in chat.transcript.iter().enumerate() {
        if chat.excluded.contains(&i) {
            continue;
        }
        match t {
            Shown::User { text, images } => {
                s.push_str(&format!("User: {text}{}\n", pictures_note(*images)));
            }
            Shown::Assistant { text, .. } if !text.is_empty() => {
                s.push_str(&format!("Assistant: {text}\n"))
            }
            Shown::Tool {
                name,
                args,
                result,
                failed,
            } => s.push_str(&format!(
                "Assistant ran {name} {args}{}: {result}\n",
                if *failed { " (failed)" } else { "" }
            )),
            Shown::Compacted { .. } => s.push_str("(earlier summarized)\n"),
            Shown::Agent {
                kind,
                task,
                summary,
                failed,
                ..
            } => s.push_str(&format!(
                "A read-only helper ({kind}) was asked: {task}{}: {}\n",
                if *failed { " (failed)" } else { "" },
                short(summary, 1_000)
            )),
            _ => {}
        }
    }
    s.push_str("</session>");
    vec![Message::user(s)]
}

/// Make the chat's history its summary (`summary` from the summarizer)
/// with the last turns word for word: tokens before and after.
pub fn apply_summary(chat: &mut Chat, summary: &str) -> (u64, u64) {
    let before = estimate(chat);
    let mut text = summary.trim().to_owned();
    let tail = last_turns(chat, 2, 6_000);
    if !tail.is_empty() {
        text.push_str("\n\nThe last messages, word for word:\n");
        text.push_str(&tail);
    }
    // The chat's instructions as the model last got them stay word for
    // word, like the pins (a change not sent yet still goes as a note with
    // the next message).
    let sent = chat.instructions_sent.trim();
    if !sent.is_empty() {
        text.push_str(&format!(
            "\n\nThe user's instructions for this chat (word for word):\n<instructions>{sent}</instructions>"
        ));
    }
    // The skills loaded in this chat stay word for word, as the model got
    // them, apart from the user's pins.
    let mut keep = skills::kept_blocks(&chat.history, &chat.skills);
    // The memory as the model knows it stays word for word too (M8-5a2).
    keep.extend(chat.memory_sent.kept());
    if !keep.is_empty() {
        text.push_str("\n\nKept word for word through the summary:");
        for block in keep {
            text.push('\n');
            text.push_str(&block);
        }
    }
    chat.history = ai_core::context::compacted(&text, &chat.pins);
    let after = estimate(chat);
    chat.transcript.push(Shown::Compacted { before, after });
    (before, after)
}

/// The user's last `users` requests and the assistant's answers since,
/// as they were written (what was left out is not; nothing from before
/// the last summary), at most `max_chars` (the oldest cut first).
#[must_use]
pub fn last_turns(chat: &Chat, users: usize, max_chars: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut seen = 0;
    for (i, t) in chat.transcript.iter().enumerate().rev() {
        if chat.excluded.contains(&i) {
            continue;
        }
        match t {
            Shown::User { text, images } => {
                out.push(format!("User: {}{}", text.trim(), pictures_note(*images)));
                seen += 1;
                if seen >= users {
                    break;
                }
            }
            Shown::Assistant { text, .. } if !text.trim().is_empty() => {
                out.push(format!("Assistant: {}", text.trim()));
            }
            Shown::Compacted { .. } => break,
            _ => {}
        }
    }
    out.reverse();
    let s = out.join("\n");
    let n = s.chars().count();
    if n <= max_chars {
        s
    } else {
        format!("…{}", s.chars().skip(n - max_chars).collect::<String>())
    }
}

fn limits_json(l: &ai_core::RateLimits) -> Value {
    let one = |x: &Option<ai_core::Limit>| {
        x.as_ref().map_or(
            Value::Null,
            |x| json!({"limit": x.limit, "remaining": x.remaining, "reset": x.reset}),
        )
    };
    json!({
        "requests": one(&l.requests), "tokens": one(&l.tokens),
        "input": one(&l.input), "output": one(&l.output),
    })
}

fn limits_from_json(v: &Value) -> ai_core::RateLimits {
    let one = |k: &str| {
        let x = v.get(k)?;
        Some(ai_core::Limit {
            limit: x.get("limit")?.as_u64()?,
            remaining: x.get("remaining")?.as_u64()?,
            reset: x
                .get("reset")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
    };
    ai_core::RateLimits {
        requests: one("requests"),
        tokens: one("tokens"),
        input: one("input"),
        output: one("output"),
    }
}

/// The providers' last reported rate limits kept at `path`: per provider
/// id, when they came (s since 1970) and the limits. Empty when there is
/// no file.
#[must_use]
pub fn load_limits(
    path: Option<&std::path::Path>,
) -> std::collections::BTreeMap<String, (u64, ai_core::RateLimits)> {
    let v: Value = path
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}));
    v.as_object()
        .map(|m| {
            m.iter()
                .map(|(id, x)| {
                    (
                        id.clone(),
                        (
                            x.get("at").and_then(Value::as_u64).unwrap_or(0),
                            limits_from_json(x),
                        ),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Keep `provider`'s last reported rate limits at `path` (the others
/// stay).
///
/// # Errors
/// The file cannot be written.
pub fn save_limits(
    path: &std::path::Path,
    provider: &str,
    at: u64,
    limits: &ai_core::RateLimits,
) -> Result<(), String> {
    let mut all = load_limits(Some(path));
    all.insert(provider.to_owned(), (at, limits.clone()));
    let v: serde_json::Map<String, Value> = all
        .iter()
        .map(|(id, (at, l))| {
            let mut x = limits_json(l);
            x["at"] = json!(at);
            (id.clone(), x)
        })
        .collect();
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(
        path,
        serde_json::to_string_pretty(&Value::Object(v)).unwrap_or_default(),
    )
    .map_err(|e| format!("{}: {e}", path.display()))
}

/// The attempts a turn is billed for: its own, or (a turn nobody settled)
/// one at the served model with the turn's tokens.
#[must_use]
pub fn billed_attempts(turn: &Turn) -> Vec<ai_core::Attempt> {
    if turn.attempts.is_empty() {
        vec![ai_core::Attempt {
            provider: turn.served.provider.clone(),
            model: turn.served.model.clone(),
            usage: turn.usage,
            outcome: if matches!(turn.stop, ai_core::Stop::Refusal { .. }) {
                ai_core::AttemptOutcome::Refused
            } else {
                ai_core::AttemptOutcome::Answered
            },
        }]
    } else {
        turn.attempts.clone()
    }
}

/// What each billed attempt of a turn cost, in order, each at its own
/// model's prices ("Each attempt is billed at its own model's prices",
/// Anthropic's server-side fallback page); `None` for a model without a
/// price.
#[must_use]
pub fn attempt_costs(prices: &PriceTable, turn: &Turn) -> Vec<Option<f64>> {
    billed_attempts(turn)
        .iter()
        .map(|a| {
            prices
                .lookup(&a.model)
                .and_then(|m| m.price)
                .map(|pr| pr.cost(&a.usage))
        })
        .collect()
}

/// Record a turn's spending: one ledger entry per attempt that used
/// tokens, each priced at its own model (at least one entry, so a turn
/// without reported tokens still counts). The sum of the costs; `None`
/// when an attempt that used tokens has no price.
pub fn record_turn(
    ledger: &mut Ledger,
    prices: &PriceTable,
    chat: &str,
    turn: &Turn,
) -> Option<f64> {
    let attempts = billed_attempts(turn);
    let costs = attempt_costs(prices, turn);
    let at = ai_core::usage::now();
    let used: Vec<usize> = (0..attempts.len())
        .filter(|i| attempts[*i].usage.total() > 0)
        .collect();
    let written = if used.is_empty() {
        vec![attempts.len() - 1]
    } else {
        used
    };
    let mut total = Some(0.0);
    for i in written {
        let (a, cost) = (&attempts[i], costs[i]);
        let _ = ledger.record(ai_core::usage::Entry {
            at,
            provider: a.provider.clone(),
            model: a.model.clone(),
            chat: chat.to_owned(),
            usage: a.usage,
            cost,
        });
        total = total.zip(cost).map(|(t, c)| t + c);
    }
    total
}

/// The overview of the station (the first message's facts).
#[must_use]
pub fn overview(app: &mut crate::hook::AppAutomation) -> String {
    let mut ctx = crate::api::Ctx {
        app,
        settings: None,
    };
    crate::api::run(&mut ctx, &crate::api::Call::new("overview"))
        .map(|o| {
            let mut s = o.message;
            for r in o.rows {
                s.push('\n');
                s.push_str(&r);
            }
            s
        })
        .unwrap_or_default()
}

/// A request with the `@` mentions described after it.
#[must_use]
pub fn with_mentions(app: &mut crate::hook::AppAutomation, text: &str) -> String {
    with_mentions_kept(app, text, None)
}

/// [`with_mentions`], a long `@module:` text cut with a `read_more` handle
/// kept in `stash` (the chat's kept results, when its tools have
/// `read_more`).
#[must_use]
pub fn with_mentions_kept(
    app: &mut crate::hook::AppAutomation,
    text: &str,
    mut stash: Option<&mut results::ResultStore>,
) -> String {
    let mut s = text.to_owned();
    for name in mentions(text) {
        // `@module:Name`: the module's RAPID, or why it could not be read
        // (M8-2a7).
        if let Some(module) = modules::named(&name) {
            s.push_str(&modules::about(app, module, stash.as_deref_mut()));
            continue;
        }
        let call = if name.eq_ignore_ascii_case("sel") {
            crate::api::Call::new("overview")
        } else {
            crate::api::Call::new("describe").with("name", &name)
        };
        let mut ctx = crate::api::Ctx {
            app,
            settings: None,
        };
        if let Ok(o) = crate::api::run(&mut ctx, &call) {
            let detail = if name.eq_ignore_ascii_case("sel") {
                o.rows
                    .iter()
                    .find(|r| r.starts_with("selected:"))
                    .cloned()
                    .unwrap_or_default()
            } else {
                o.rows.join("\n")
            };
            s.push_str(&format!(
                "\n\n<about name=\"{name}\">\n{}\n</about>",
                short(&detail, 4000)
            ));
        }
    }
    s
}

/// A whole exchange without a window (`ai.ask`, scripts, tests): the
/// model's turns and its tool calls until it answers, at most `max_turns`
/// turns. With nobody to approve, Ask works as Plan here: changes are
/// proposed, not made (Auto makes them).
///
/// # Errors
/// Sign-in, the network, the provider, or a budget reached.
#[allow(clippy::too_many_arguments)]
pub fn ask_headless(
    app: &mut crate::hook::AppAutomation,
    ai: &AiSettings,
    transport: std::sync::Arc<dyn ai_core::http::Transport>,
    p: &Provider,
    text: &str,
    mode: crate::settings::PermissionMode,
    max_turns: usize,
    on_event: &mut dyn FnMut(&ai_core::Event),
) -> Result<Chat, String> {
    ask_headless_with(
        app,
        ai,
        transport,
        p,
        text,
        Vec::new(),
        mode,
        max_turns,
        on_event,
    )
}

/// [`ask_headless`] with pictures going with the words (`ai.ask images=`;
/// each a [`Part::Image`], see [`pictures::Picture::part`]).
///
/// # Errors
/// As [`ask_headless`], and more pictures than one message takes.
#[allow(clippy::too_many_arguments)]
pub fn ask_headless_with(
    app: &mut crate::hook::AppAutomation,
    ai: &AiSettings,
    transport: std::sync::Arc<dyn ai_core::http::Transport>,
    p: &Provider,
    text: &str,
    images: Vec<Part>,
    mode: crate::settings::PermissionMode,
    max_turns: usize,
    on_event: &mut dyn FnMut(&ai_core::Event),
) -> Result<Chat, String> {
    let mut s = Session::new(ai, p.clone(), transport, std::sync::Arc::new(|| {}))
        .with_source_tools(crate::source::set_up(&app.source));
    s.max_turns = u32::try_from(max_turns.max(1)).unwrap_or(u32::MAX);
    // A memory write follows the mode as a change does; without the window
    // Ask works as Plan (M8-5a2).
    s.set_mode(mode, false);
    s.send_with(app, text, images)?;
    loop {
        match s.poll(true, on_event) {
            Step::Tools(calls) => {
                // The round's subagents start on copies of the station as
                // it is now (M8-5b1).
                s.start_agents(app);
                for (i, tc) in calls {
                    // A change an allow rule covers runs in Ask as in Auto.
                    let m = allow::call_mode(mode, &ai.allow, s.apply_all(), &tc);
                    let r = run_tool_headless(app, m, &tc);
                    s.give(i, r);
                }
            }
            Step::Failed(e) => return Err(e),
            Step::Budget(why) => {
                return Err(format!(
                    "the budget is reached ({why}); raise it with ai.budget"
                ));
            }
            Step::Finished | Step::Nothing => {
                if !s.busy() {
                    break;
                }
            }
            Step::Progress => {}
        }
    }
    Ok(s.chat)
}
/// Save a chat in `dir`, scrubbed of every secret
/// ([`ai_core::secrets::Redactor`]).
///
/// # Errors
/// The file cannot be written.
pub fn save_chat(dir: &std::path::Path, chat: &Chat) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(
        dir.join(format!("{}.json", chat.id)),
        chat_text(chat, ChatForm::Saved),
    )
    .map_err(|e| e.to_string())
}

/// How a chat is written out ([`chat_text`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatForm {
    /// As kept beside the settings (compact JSON).
    Saved,
    /// Exported as JSON (indented).
    Json,
    /// Exported as Markdown.
    Markdown,
}

/// A chat as text, scrubbed of every secret registered in this run
/// ([`ai_core::secrets::Redactor`]): what the kept chats and both exports
/// (the engine's and the window's) write.
#[must_use]
pub fn chat_text(chat: &Chat, form: ChatForm) -> String {
    let json = |pretty: bool| {
        let mut v = chat.to_json();
        ai_core::secrets::Redactor::scrub_json(&mut v);
        if pretty {
            serde_json::to_string_pretty(&v)
        } else {
            serde_json::to_string(&v)
        }
        .unwrap_or_default()
    };
    match form {
        ChatForm::Saved => json(false),
        ChatForm::Json => json(true),
        ChatForm::Markdown => markdown(chat),
    }
}

/// The chats kept in `dir`, newest first.
#[must_use]
pub fn load_chats(dir: &std::path::Path) -> Vec<Chat> {
    let mut v: Vec<Chat> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<Value>(&t).ok())
        .filter_map(|v| Chat::from_json(&v))
        .collect();
    v.sort_by_key(|c| std::cmp::Reverse(c.created));
    v
}

/// A chat as Markdown (export, and what `ai.ask` prints), scrubbed of
/// every secret ([`ai_core::secrets::Redactor`]).
#[must_use]
pub fn markdown(chat: &Chat) -> String {
    ai_core::secrets::Redactor::scrub(&markdown_raw(chat)).into_owned()
}

fn markdown_raw(chat: &Chat) -> String {
    let mut s = format!(
        "# {}\n\n",
        if chat.title.is_empty() {
            "OpenStation chat"
        } else {
            &chat.title
        }
    );
    if !chat.instructions.trim().is_empty() {
        s.push_str(&format!(
            "_Instructions for this chat:_ {}\n\n",
            chat.instructions.trim()
        ));
    }
    for t in &chat.transcript {
        match t {
            Shown::User { text, images } => {
                s.push_str(&format!("**You:** {text}{}\n\n", pictures_note(*images)));
            }
            Shown::Assistant { text, meta, .. } => {
                if !text.trim().is_empty() {
                    s.push_str(&format!("**Assistant:** {text}\n\n"));
                }
                if let Some(m) = meta {
                    s.push_str(&format!("_{}_\n\n", m.line()));
                }
            }
            Shown::Tool {
                name,
                args,
                result,
                failed,
            } => s.push_str(&format!(
                "> `{name}` {args}{}\n> {}\n\n",
                if *failed { " (failed)" } else { "" },
                result.replace('\n', "\n> ")
            )),
            Shown::Notice(x) => s.push_str(&format!("_{x}_\n\n")),
            Shown::Compacted { before, after } => s.push_str(&format!(
                "---\n_compacted: about {before} tokens became {after}_\n\n"
            )),
            Shown::Agent {
                kind,
                task,
                steps,
                summary,
                failed,
            } => {
                s.push_str(&format!(
                    "> helper `{kind}`{}: {task}\n",
                    if *failed { " (failed)" } else { "" }
                ));
                for step in steps {
                    s.push_str(&format!("> - {step}\n"));
                }
                s.push_str(&format!("> {}\n\n", summary.replace('\n', "\n> ")));
            }
        }
    }
    s
}

/// What the summary, the export and the last turns say of the pictures that
/// went with a message: ` [2 pictures]`, nothing when none did.
#[must_use]
pub fn pictures_note(images: usize) -> String {
    match images {
        0 => String::new(),
        1 => " [1 picture]".to_owned(),
        n => format!(" [{n} pictures]"),
    }
}

/// The first message of a chat: the request, and the station as it is.
#[must_use]
pub fn first_message(text: &str, overview: &str) -> Message {
    first_message_with(None, "", overview, text)
}

/// The first message of a chat, built in this one place, in this order:
/// the chat's instructions (`<instructions>…</instructions>`, when set), the
/// memory (the user's, then the station's: [`memory::Blocks::first`]), the
/// station as it is, then the request. The system prompt stays the same for
/// every chat (docs/decisions.md, package M8-5a2).
#[must_use]
pub fn first_message_with(
    instructions: Option<&str>,
    memory: &str,
    overview: &str,
    text: &str,
) -> Message {
    let mut out = String::new();
    for part in [instructions.unwrap_or_default(), memory] {
        let part = part.trim();
        if !part.is_empty() {
            out.push_str(part);
            out.push_str("\n\n");
        }
    }
    out.push_str(&format!(
        "<station>\n{}\n</station>\n\n{text}",
        short(overview, 12_000)
    ));
    Message::user(out)
}

/// What `@name` mentions in a request add: each thing described.
#[must_use]
pub fn mentions(text: &str) -> Vec<String> {
    text.split_whitespace()
        .filter_map(|w| w.strip_prefix('@'))
        .map(|w| {
            w.trim_end_matches(|c: char| ",.;:!?)".contains(c))
                .to_owned()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// Is the provider's wire format one that keeps tool results' pictures
/// inside the result (else they go in a following user message).
#[must_use]
pub fn pictures_in_results(kind: Kind) -> bool {
    matches!(kind, Kind::Anthropic | Kind::Gemini | Kind::OpenAiResponses)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_runs_sign_in_from_an_empty_environment() {
        // A verification run reads no variable, no home folder and runs
        // no program of the user's.
        let env = AiSettings::in_memory().env();
        for name in ["PATH", "HOME", "USERPROFILE", "AWS_ACCESS_KEY_ID"] {
            assert_eq!(env.var(name), None, "{name}");
        }
        assert_eq!(env.home(), None);
        assert!(env.run(&["aws".to_owned()], false).is_err());
        // Settings kept in a folder use this process's environment.
        let dir = std::env::temp_dir().join(format!("openstation-env-{}", std::process::id()));
        let kept = AiSettings::load(Some(dir));
        assert!(!kept.in_memory_only());
        assert_eq!(
            kept.env().var("PATH").is_some(),
            std::env::var("PATH").is_ok_and(|v| !v.is_empty())
        );
    }

    use ai_core::secrets::{Redactor, SecretStore};
    use std::sync::Arc;

    /// A fresh scratch folder for one test.
    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-{test}-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn an_injected_store_keeps_keys_out_of_the_system_store() {
        use crate::api::{self, Call, Ctx};
        let planted = "osk-injected-6a5b4c3d2e1f-planted";
        let dir = scratch("injected-store");
        let store = Arc::new(ai_core::secrets::MemoryStore::default());
        let mut settings = crate::settings::Settings::in_memory();
        settings.ai = AiSettings::with_store(Some(dir.clone()), store.clone());
        // Settings with files, keys in the given store only.
        assert!(!settings.ai.in_memory_only());
        assert!(settings.ai.keys_in_memory());
        let mut app = crate::hook::AppAutomation::new(crate::state::AppState::demo());
        let mut run = |line: &str| {
            let mut ctx = Ctx {
                app: &mut app,
                settings: Some(&mut settings),
            };
            api::run(&mut ctx, &Call::parse(line).unwrap())
        };
        run("ai.provider.add id=injected kind=anthropic url=http://127.0.0.1:9 model=m").unwrap();
        assert_eq!(Redactor::scrub(planted), planted, "registered before");
        let said = run(&format!("ai.key provider=injected key={planted}")).unwrap();
        assert_eq!(
            said.message,
            "the key of injected is kept in memory (this run only)"
        );
        // The given store holds it; the settings hand out that store.
        let name = ai_core::secrets::key_name("injected");
        assert_eq!(store.get(&name).unwrap().as_deref(), Some(planted));
        assert_eq!(
            settings.ai.secrets().get(&name).unwrap().as_deref(),
            Some(planted)
        );
        // A key set and never used is scrubbed from every text already.
        assert_eq!(Redactor::scrub(&format!("[{planted}]")), "[••••]");
        // ai.json, kept in the folder, has the provider and not the key.
        let json = std::fs::read_to_string(dir.join("ai.json")).unwrap();
        assert!(
            json.contains("\"injected\"") && !json.contains(planted),
            "{json}"
        );
        // Two settings given two stores keep their keys apart.
        let other =
            AiSettings::with_store(None, Arc::new(ai_core::secrets::MemoryStore::default()));
        assert_eq!(other.secrets().get(&name).unwrap(), None);
        assert_ne!(other, settings.ai);
        // Forgetting the key empties the given store.
        let mut ctx = Ctx {
            app: &mut crate::hook::AppAutomation::default(),
            settings: Some(&mut settings),
        };
        api::run(
            &mut ctx,
            &Call::parse("ai.key provider=injected key=").unwrap(),
        )
        .unwrap();
        assert_eq!(store.get(&name).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A key store that counts its reads, notes which thread asked, and
    /// answers only once it is let go (each wait bounded at 5 s, after
    /// which the read fails), or fails when broken.
    #[derive(Default)]
    struct Gate {
        store: ai_core::secrets::MemoryStore,
        gets: std::sync::atomic::AtomicUsize,
        askers: std::sync::Mutex<Vec<std::thread::ThreadId>>,
        open: std::sync::atomic::AtomicBool,
        broken: std::sync::atomic::AtomicBool,
    }

    impl SecretStore for Gate {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            use std::sync::atomic::Ordering::SeqCst;
            self.askers
                .lock()
                .unwrap()
                .push(std::thread::current().id());
            self.gets.fetch_add(1, SeqCst);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !self.open.load(SeqCst) {
                if std::time::Instant::now() > deadline {
                    return Err("never let go".to_owned());
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            if self.broken.load(SeqCst) {
                return Err("the key ring is locked".to_owned());
            }
            self.store.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), String> {
            self.store.set(name, value)
        }
        fn delete(&self, name: &str) -> Result<(), String> {
            self.store.delete(name)
        }
    }

    /// Waits until `done` holds, for at most `limit`; whether it did.
    fn within(limit: std::time::Duration, done: impl Fn() -> bool) -> bool {
        let deadline = std::time::Instant::now() + limit;
        while !done() {
            if std::time::Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        true
    }

    #[test]
    fn prime_secrets_fills_the_cache_off_thread() {
        use ai_core::secrets::{Cached, key_name};
        use std::sync::atomic::Ordering::SeqCst;
        use std::time::Duration;
        // A made-up key, never a real one.
        let key = "osk-prime-7e6d5c4b3a29-made-up";
        let gate = Arc::new(Cached::new(Gate::default()));
        let dir = scratch("prime-secrets");
        let mut ai = AiSettings::with_store(Some(dir.clone()), gate.clone());
        let preset = ai_core::providers::presets().remove(0).provider;
        assert!(matches!(
            preset.auth,
            ai_core::providers::Auth::StoredKey(_)
        ));
        let with_id = |id: &str| {
            let mut p = preset.clone();
            p.id = id.to_owned();
            p
        };
        let mut signs_in_with_nothing = with_id("none");
        signs_in_with_nothing.auth = ai_core::providers::Auth::None;
        ai.providers = vec![with_id("kept"), signs_in_with_nothing, with_id("empty")];
        let (kept, empty) = (key_name("kept"), key_name("empty"));
        gate.inner().store.set(&kept, key).unwrap();
        // (Keys are compared, never printed by a failing assertion.)
        assert!(Redactor::scrub(key) == key, "registered before priming");

        // GIVEN a store that does not answer yet. WHEN the keys are primed,
        // THEN the call returns at once, and the store is asked on another
        // thread, for the providers with a kept key only.
        let woken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let wake: Wake = {
            let woken = Arc::clone(&woken);
            Arc::new(move || {
                woken.fetch_add(1, SeqCst);
            })
        };
        let started = std::time::Instant::now();
        let check = ai.prime_secrets(Some(wake));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "prime_secrets waited for the store: {:?}",
            started.elapsed()
        );
        assert_eq!(check.names(), [kept.clone(), empty.clone()]);
        assert!(within(Duration::from_secs(5), || gate
            .inner()
            .gets
            .load(SeqCst)
            >= 1));
        assert!(!check.done());
        assert_eq!(woken.load(SeqCst), 0, "woken before the store answered");
        assert_eq!(
            gate.peek(&kept),
            None,
            "nothing known before the store answered"
        );
        let me = std::thread::current().id();
        assert!(!gate.inner().askers.lock().unwrap().contains(&me));
        // WHEN the store answers, THEN the cache knows within a second.
        gate.inner().open.store(true, SeqCst);
        assert!(within(Duration::from_secs(1), || {
            gate.peek(&kept).is_some() && gate.peek(&empty).is_some()
        }));
        assert_eq!(gate.peek(&kept), Some(Some(true)));
        assert_eq!(gate.peek(&empty), Some(Some(false)));
        assert!(within(Duration::from_secs(1), || check.done()));
        // The window that waits for it is woken once, when it is done.
        assert!(within(Duration::from_secs(1), || woken.load(SeqCst) == 1));
        assert_eq!(check.answer(&kept), Some(Ok(true)));
        assert_eq!(check.answer(&empty), Some(Ok(false)));
        assert_eq!(check.answer(&key_name("none")), None);
        // The key read is scrubbed from every text from now on; the check
        // shows whether it is kept, never what it is.
        assert!(
            Redactor::scrub(&format!("[{key}]")) == "[••••]",
            "the key read is not registered"
        );
        assert!(
            !format!("{check:?}").contains(key),
            "the check shows the key"
        );
        // Later reads come from the cache: the store was asked twice.
        for _ in 0..10 {
            assert!(ai.secrets().get(&kept).unwrap().as_deref() == Some(key));
        }
        assert_eq!(gate.inner().gets.load(SeqCst), 2);
        assert!(!gate.inner().askers.lock().unwrap().contains(&me));

        // GIVEN a locked key ring. WHEN the keys are primed, THEN the failed
        // reads are known as failed, with the store's reason ...
        gate.forget_all();
        gate.inner().broken.store(true, SeqCst);
        let failed = ai.prime_secrets(None);
        assert!(within(Duration::from_secs(1), || failed.done()));
        assert_eq!(gate.peek(&kept), Some(None));
        assert_eq!(
            failed.answer(&kept),
            Some(Err("the key ring is locked".to_owned()))
        );
        assert_eq!(gate.inner().gets.load(SeqCst), 4);
        // ... and nothing asks the store again by itself: only the next
        // priming does, once per key.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(gate.inner().gets.load(SeqCst), 4);
        gate.inner().broken.store(false, SeqCst);
        let again = ai.prime_secrets(None);
        assert!(within(Duration::from_secs(1), || again.done()));
        assert_eq!(gate.inner().gets.load(SeqCst), 6);
        assert_eq!(gate.peek(&kept), Some(Some(true)));
        // No provider with a kept key: nothing is asked, and it is done.
        let none = AiSettings::with_store(None, gate.clone()).prime_secrets(None);
        assert!(none.done() && none.names().is_empty());
        assert_eq!(gate.inner().gets.load(SeqCst), 6);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn injected_store_settings_read_no_system_environment() {
        // Settings given a store, with a folder or without, sign in from an
        // empty environment: no variable, no home folder, no program.
        let dir = scratch("injected-env");
        for folder in [Some(dir.clone()), None] {
            let ai = AiSettings::with_store(
                folder.clone(),
                Arc::new(ai_core::secrets::MemoryStore::default()),
            );
            let env = ai.env();
            for name in [
                "PATH",
                "HOME",
                "USERPROFILE",
                "APPDATA",
                "AWS_ACCESS_KEY_ID",
            ] {
                assert_eq!(env.var(name), None, "{name} with folder {folder:?}");
            }
            assert_eq!(env.home(), None);
            assert!(env.run(&["aws".to_owned()], false).is_err());
        }
        // The same folder without an injected store reads this process's.
        let kept = AiSettings::load(Some(dir));
        assert_eq!(
            kept.env().var("PATH").is_some(),
            std::env::var("PATH").is_ok_and(|v| !v.is_empty())
        );
    }

    #[test]
    fn a_kept_and_exported_chat_holds_no_registered_secret() {
        let planted = "osk-chat-save-0f1e2d3c4b5a-planted";
        Redactor::register(planted);
        let p = ai_core::providers::presets().remove(0).provider;
        let mut chat = Chat::new(&p);
        chat.title = format!("about {planted}");
        chat.history
            .push(Message::user(format!("my key is {planted}")));
        chat.transcript
            .push(Shown::user(format!("my key is {planted}")));
        chat.transcript.push(Shown::Assistant {
            text: format!("I will not repeat {planted}."),
            thinking: planted.to_owned(),
            meta: None,
        });
        chat.transcript
            .push(Shown::Notice(format!("{planted} (HTTP 401)")));
        let dir = scratch("chat-save");
        save_chat(&dir, &chat).unwrap();
        let kept = std::fs::read_to_string(dir.join(format!("{}.json", chat.id))).unwrap();
        assert!(!kept.contains(planted), "{kept}");
        assert!(kept.contains("my key is ••••"), "{kept}");
        // It still reads back as a chat.
        let back = load_chats(&dir);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].title, "about ••••");
        for form in [ChatForm::Saved, ChatForm::Json, ChatForm::Markdown] {
            let text = chat_text(&chat, form);
            assert!(!text.contains(planted), "{form:?}: {text}");
            assert!(text.contains("••••"), "{form:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chats_tools_and_settings() {
        let p = ai_core::providers::presets().remove(0).provider;
        let mut c = Chat::new(&p);
        assert!(c.tools.len() > 60, "the full set");
        let small = tools(ToolMode::Compact);
        assert_eq!(small[0].name, COMMAND_TOOL);
        // `command`, five station tools and `read_more`.
        assert!(small.iter().any(|t| t.name == "find") && small.len() == 7);
        assert_eq!(small[6].name, results::READ_MORE);
        let tc = tool_call(
            COMMAND_TOOL,
            &json!({"text": "align paths=Path_10 to=Table.top offset=50"}),
        )
        .unwrap();
        assert_eq!(tc.name, "align");
        assert_eq!(tc.arguments["offset"], "50");
        assert!(tool_call(COMMAND_TOOL, &json!({"text": "x=1"})).is_err());
        c.history
            .push(first_message("Put Path_10 on the table", "Table — fixture"));
        c.transcript.push(Shown::user("Put Path_10 on the table"));
        let mut turn = Turn::new(
            Message {
                role: Role::Assistant,
                parts: vec![
                    Part::Thinking("look".into()),
                    Part::Text("Let me look.".into()),
                    Part::ToolCall {
                        id: "t1".into(),
                        name: "find".into(),
                        input: json!({"text": "table"}),
                    },
                ],
                native: None,
            },
            ai_core::Usage {
                input: 100,
                output: 20,
                ..Default::default()
            },
            ai_core::Stop::ToolUse,
        );
        turn.settle(&p.id, &p.model);
        let costs = attempt_costs(&PriceTable::default(), &turn);
        let meta = TurnMeta::of(&turn, Some(0.01), &costs, 1200);
        c.take_turn(&turn, Some(meta));
        assert!(c.waiting_for_tools());
        c.take_results(vec![(
            "t1".into(),
            "find".into(),
            mcp::ToolResult::text("fixture Table"),
        )]);
        assert!(!c.waiting_for_tools());
        assert!(
            matches!(&c.transcript[2], Shown::Tool { result, .. } if result == "fixture Table")
        );
        let back = Chat::from_json(&c.to_json()).unwrap();
        assert_eq!(back, c);
        assert!(markdown(&c).contains("**You:** Put Path_10"));
        assert_eq!(
            mentions("put @Path_10 on @Table, please"),
            ["Path_10", "Table"]
        );
        let mut s = AiSettings::in_memory();
        s.providers.push(p.clone());
        assert_eq!(s.provider(None).unwrap().id, p.id);
        assert!(s.save().is_ok());
    }

    /// A turn a server-side fallback model answered: the first model
    /// declined after reading 535 tokens, the second answered.
    fn fallback_turn() -> Turn {
        let mut t = Turn::new(
            Message {
                role: Role::Assistant,
                parts: vec![Part::Text("Here it is.".into())],
                native: Some(ai_core::chat::Native {
                    kind: Kind::Anthropic,
                    model: "claude-sonnet-5-6".into(),
                    value: json!([]),
                }),
            },
            ai_core::Usage {
                input: 412,
                output: 264,
                ..Default::default()
            },
            ai_core::Stop::EndTurn,
        );
        let attempt = |model: &str, input, output, outcome| ai_core::Attempt {
            provider: String::new(),
            model: model.into(),
            usage: ai_core::Usage {
                input,
                output,
                ..Default::default()
            },
            outcome,
        };
        t.attempts = vec![
            attempt("claude-opus-5-5", 535, 0, ai_core::AttemptOutcome::Refused),
            attempt(
                "claude-sonnet-5-6",
                412,
                264,
                ai_core::AttemptOutcome::Answered,
            ),
        ];
        t.settle("anthropic", "claude-opus-5-5");
        t
    }

    #[test]
    fn ledger_prices_each_attempt_at_its_model() {
        let turn = fallback_turn();
        let prices = PriceTable::default();
        let mut ledger = Ledger::load(None);
        let cost = record_turn(&mut ledger, &prices, "chat-1", &turn).unwrap();
        // Opus 5.5 at $4 / MTok input; Sonnet 5.6 at $2 in, $10 out.
        let opus = 535.0 * 4.0 / 1e6;
        let sonnet = 412.0 * 2.0 / 1e6 + 264.0 * 10.0 / 1e6;
        let e = ledger.entries();
        assert_eq!(e.len(), 2);
        assert_eq!(
            (
                e[0].model.as_str(),
                e[0].provider.as_str(),
                e[0].usage.input
            ),
            ("claude-opus-5-5", "anthropic", 535)
        );
        assert!((e[0].cost.unwrap() - opus).abs() < 1e-12);
        assert_eq!(e[1].model, "claude-sonnet-5-6");
        assert!((e[1].cost.unwrap() - sonnet).abs() < 1e-12);
        assert!((cost - (opus + sonnet)).abs() < 1e-12);
        assert!(e.iter().all(|x| x.chat == "chat-1"));
        // The answer's line names the model that answered and the one
        // that declined; the hover lists both attempts.
        let costs = attempt_costs(&prices, &turn);
        let meta = TurnMeta::of(&turn, Some(cost), &costs, 2300);
        assert_eq!(
            meta.line(),
            format!(
                "947 in, 0 cached, 264 out, ${:.4}, claude-sonnet-5-6 (fallback from \
                 claude-opus-5-5: declined)",
                opus + sonnet
            )
        );
        assert_eq!(meta.attempts.len(), 2);
        assert!(
            meta.attempts_text()
                .starts_with("claude-opus-5-5 refused (535 in, 0 out")
        );
        // The export's outcome words are the ids a saved chat keeps; the
        // panel's words come from elsewhere and fill every part of the line.
        let e = MetaWords::EXPORT;
        for o in [
            ai_core::AttemptOutcome::Answered,
            ai_core::AttemptOutcome::Refused,
            ai_core::AttemptOutcome::Failed,
        ] {
            let word = match o {
                ai_core::AttemptOutcome::Answered => e.answered,
                ai_core::AttemptOutcome::Refused => e.refused,
                ai_core::AttemptOutcome::Failed => e.failed,
            };
            assert_eq!(word, o.id());
        }
        let other = MetaWords {
            tokens: "E {} C {} A {}",
            fallback: "von {}",
            fallback_failed: "kaputt {}",
            attempt: "[{}|{}|{}|{}{}]",
            answered: "ok",
            refused: "nein",
            failed: "kaputt",
        };
        assert_eq!(
            meta.line_in(&other),
            format!(
                "E 947 C 0 A 264, ${:.4}, claude-sonnet-5-6 (von claude-opus-5-5)",
                opus + sonnet
            )
        );
        assert_eq!(
            meta.attempts_text_in(&other),
            format!(
                "[claude-opus-5-5|nein|535|0, ${opus:.4}]; [claude-sonnet-5-6|ok|412|264, ${sonnet:.4}]"
            )
        );
        // An attempt without tokens is not written; a model without a
        // price makes the turn's cost unknown.
        let mut free = fallback_turn();
        free.attempts[0].usage = ai_core::Usage::default();
        free.attempts[1].model = "some-local-model".into();
        let mut ledger = Ledger::load(None);
        assert_eq!(record_turn(&mut ledger, &prices, "c", &free), None);
        assert_eq!(ledger.entries().len(), 1);
        assert_eq!(ledger.entries()[0].cost, None);
        // A turn without reported tokens still counts as one turn.
        let mut silent = Turn::new(
            Message::assistant("ok"),
            ai_core::Usage::default(),
            ai_core::Stop::EndTurn,
        );
        silent.settle("local", "llama");
        let mut ledger = Ledger::load(None);
        let _ = record_turn(&mut ledger, &prices, "c", &silent);
        assert_eq!(ledger.entries().len(), 1);
        assert_eq!(ledger.entries()[0].model, "llama");
    }

    #[test]
    fn old_chats_without_meta_still_load() {
        // A chat saved before answers carried their cost.
        let old = json!({
            "id": "chat-1", "provider": "anthropic", "title": "t",
            "transcript": [
                {"user": "hi"},
                {"assistant": "Hello.", "thinking": ""},
                {"notice": "stopped"}
            ],
            "history": [], "usage": [1, 2, 3, 4], "cost": 0.5,
        });
        let c = Chat::from_json(&old).unwrap();
        assert_eq!(
            c.transcript[1],
            Shown::Assistant {
                text: "Hello.".into(),
                thinking: String::new(),
                meta: None
            }
        );
        assert!(!markdown(&c).contains("_0 in"));
        // A chat with meta round-trips it, attempts and all, and its
        // Markdown export has the line in italics.
        let turn = fallback_turn();
        let prices = PriceTable::default();
        let costs = attempt_costs(&prices, &turn);
        let meta = TurnMeta::of(&turn, Some(0.004), &costs, 900);
        let mut c = c;
        c.take_turn(&turn, Some(meta.clone()));
        let back = Chat::from_json(&c.to_json()).unwrap();
        assert_eq!(back, c);
        assert!(
            matches!(back.transcript.last(), Some(Shown::Assistant { meta: Some(m), .. }) if *m == meta)
        );
        assert!(markdown(&back).contains(&format!("_{}_", meta.line())));
        // The chat counts every attempt's tokens.
        assert_eq!(back.usage.input, 1 + 535 + 412);
        // A turn of tool calls only still shows its line.
        let mut tools_only = Turn::new(
            Message {
                role: Role::Assistant,
                parts: vec![Part::ToolCall {
                    id: "t1".into(),
                    name: "find".into(),
                    input: json!({}),
                }],
                native: None,
            },
            ai_core::Usage {
                input: 10,
                output: 2,
                ..Default::default()
            },
            ai_core::Stop::ToolUse,
        );
        tools_only.settle("anthropic", "claude-opus-5-5");
        let n = back.transcript.len();
        let mut c = back;
        let m = TurnMeta::of(&tools_only, None, &[None], 10);
        c.take_turn(&tools_only, Some(m));
        assert!(
            matches!(&c.transcript[n], Shown::Assistant { text, meta: Some(_), .. } if text.is_empty())
        );
        assert!(matches!(&c.transcript[n + 1], Shown::Tool { .. }));
    }

    #[test]
    fn rate_limits_are_kept_per_provider() {
        let dir = std::env::temp_dir().join(format!(
            "openstation-limits-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let path = dir.join("ai-limits.json");
        assert!(load_limits(Some(&path)).is_empty());
        let l = |remaining| ai_core::RateLimits {
            requests: Some(ai_core::Limit {
                limit: 4000,
                remaining,
                reset: "2026-12-23T10:03:10Z".into(),
            }),
            ..Default::default()
        };
        save_limits(&path, "anthropic", 100, &l(3999)).unwrap();
        save_limits(&path, "openai", 101, &l(5)).unwrap();
        save_limits(&path, "anthropic", 102, &l(3990)).unwrap();
        let all = load_limits(Some(&path));
        assert_eq!(all.len(), 2);
        assert_eq!(all["anthropic"], (102, l(3990)));
        assert_eq!(all["openai"], (101, l(5)));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The total and each provider's own limits survive `ai.json`'s text
    /// (no folder, no key), and a file from before per-provider limits
    /// still loads its total.
    #[test]
    fn budgets_round_trip_in_ai_json() {
        let mut ai = AiSettings::in_memory();
        ai.providers
            .push(ai_core::providers::presets().remove(0).provider);
        ai.budgets.total.month_usd = Some(30.0);
        ai.budgets.set(
            "anthropic",
            ai_core::usage::Budget {
                day_usd: Some(5.0),
                chat_tokens: Some(200_000),
                ..Default::default()
            },
        );
        ai.budgets.set(
            "openai",
            ai_core::usage::Budget {
                month_tokens: Some(1_000_000),
                ..Default::default()
            },
        );
        let text = serde_json::to_string_pretty(&ai.to_json()).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["budget"]["month_usd"], 30.0, "the total keeps its key");
        assert_eq!(v["budgets"]["anthropic"]["day_usd"], 5.0);
        assert_eq!(v["budgets"]["openai"]["month_tokens"], 1_000_000);
        let back = AiSettings::from_json(&v);
        assert_eq!(back, ai);
        assert_eq!(
            back.budgets.of("Anthropic").unwrap().chat_tokens,
            Some(200_000)
        );
        // An older file: one "budget", no "budgets".
        let old = AiSettings::from_json(&json!({"budget": {"day_usd": 2.0}, "compact_at": 0.7}));
        assert_eq!(old.budgets.total.day_usd, Some(2.0));
        assert!(old.budgets.per_provider.is_empty());
        assert_eq!(old.compact_at, Some(0.7));
    }

    /// Two providers set up (the Anthropic and OpenAI presets) and
    /// Anthropic's fallbacks: another of its models, OpenAI, a provider
    /// that is not set up.
    fn chain_providers() -> (Vec<Provider>, Provider) {
        use ai_core::providers::FallbackTarget;
        let presets = ai_core::providers::presets();
        let of = |id: &str| {
            presets
                .iter()
                .find(|p| p.provider.id == id)
                .unwrap()
                .provider
                .clone()
        };
        let mut anthropic = of("anthropic");
        let openai = of("openai");
        anthropic.fallbacks = vec![
            FallbackTarget {
                provider: None,
                model: "claude-sonnet-5-6".into(),
            },
            FallbackTarget {
                provider: Some("OpenAI".into()),
                model: "gpt-6.2-mini".into(),
            },
            FallbackTarget {
                provider: Some("nobody".into()),
                model: "m".into(),
            },
        ];
        (vec![anthropic.clone(), openai], anthropic)
    }

    #[test]
    fn chain_follows_the_fallback_models() {
        let (providers, anthropic) = chain_providers();
        let (chain, left) = chain_in(&providers, &anthropic, &|_| true);
        let ids: Vec<(&str, &str)> = chain
            .iter()
            .map(|p| (p.id.as_str(), p.model.as_str()))
            .collect();
        assert_eq!(
            ids,
            [
                ("anthropic", "claude-opus-5-5"),
                ("anthropic", "claude-sonnet-5-6"),
                ("openai", "gpt-6.2-mini"),
            ],
            "the primary, then each fallback on its own provider"
        );
        // Another provider is that provider as set up (its address and
        // wire format), with the fallback's model; a fallback's own
        // fallbacks are not followed.
        assert_eq!(chain[2].kind, ai_core::providers::Kind::OpenAiResponses);
        assert_eq!(chain[2].base_url, providers[1].base_url);
        assert!(chain[1].fallbacks.is_empty() && chain[2].fallbacks.is_empty());
        assert_eq!(chain[0], anthropic, "the primary as it is");
        assert_eq!(left, ["m (nobody): no such provider is set up"]);
    }

    #[test]
    fn over_budget_provider_is_left_out_of_the_chain() {
        let (providers, anthropic) = chain_providers();
        // OpenAI's budget is reached; Anthropic's too, but the primary is
        // never left out here (the session's own check covers it).
        let (chain, left) = chain_in(&providers, &anthropic, &|id| id != "openai");
        assert_eq!(chain.len(), 2);
        assert!(chain.iter().all(|p| p.id == "anthropic"));
        assert_eq!(
            left,
            [
                "gpt-6.2-mini (openai): its budget is reached",
                "m (nobody): no such provider is set up",
            ]
        );
        let (chain, _) = chain_in(&providers, &anthropic, &|_| false);
        assert_eq!(chain, [anthropic], "every fallback over its budget");
    }

    #[test]
    fn fallback_lists_read_and_write() {
        let (providers, anthropic) = chain_providers();
        let own = (anthropic.id.as_str(), anthropic.model.as_str());
        let t = parse_fallbacks(
            " claude-sonnet-5-6, openai:gpt-6.2-sol,,qwen3:8b ",
            own,
            &providers,
        )
        .unwrap();
        assert_eq!(
            t.iter()
                .map(|x| (x.provider.as_deref(), x.model.as_str()))
                .collect::<Vec<_>>(),
            [
                (None, "claude-sonnet-5-6"),
                (Some("openai"), "gpt-6.2-sol"),
                // `qwen3` is no provider set up: the whole item is a model.
                (None, "qwen3:8b"),
            ]
        );
        // Written back with every provider named, it reads the same.
        let text = fallback_list(&t, "anthropic");
        assert_eq!(
            text,
            "anthropic:claude-sonnet-5-6,openai:gpt-6.2-sol,anthropic:qwen3:8b"
        );
        assert_eq!(parse_fallbacks(&text, own, &providers).unwrap(), t);
        assert!(parse_fallbacks("", own, &providers).unwrap().is_empty());
        let e = parse_fallbacks("a,b,c,d", own, &providers).unwrap_err();
        assert!(e.contains("at most 3"), "{e}");
        let e = parse_fallbacks("claude-opus-5-5", own, &providers).unwrap_err();
        assert!(e.contains("own model"), "{e}");
        let e = parse_fallbacks("anthropic:claude-opus-5-5", own, &providers).unwrap_err();
        assert!(e.contains("own model"), "{e}");
        let e = parse_fallbacks("openai:", own, &providers).unwrap_err();
        assert!(e.contains("give the model"), "{e}");
        // The same model twice is kept once.
        assert_eq!(
            parse_fallbacks("m1, anthropic:m1", own, &providers)
                .unwrap()
                .len(),
            1
        );
        // A provider being added (`ai.provider.add … fallbacks=`) is not in
        // the list yet: its own id still names it, and its own model is
        // still refused.
        let fresh = ("local-fb", "llama3");
        assert_eq!(
            parse_fallbacks("local-fb:qwen3:8b", fresh, &providers).unwrap(),
            [ai_core::providers::FallbackTarget {
                provider: None,
                model: "qwen3:8b".to_owned(),
            }]
        );
        let e = parse_fallbacks("local-fb:llama3", fresh, &providers).unwrap_err();
        assert!(e.contains("own model"), "{e}");
    }

    #[test]
    fn sticky_chats_round_trip_and_old_chats_have_none() {
        let p = ai_core::providers::presets().remove(0).provider;
        let mut chat = Chat::new(&p);
        let v = chat.to_json();
        assert!(v.get("sticky").is_none(), "nothing written when not sticky");
        assert_eq!(Chat::from_json(&v).unwrap().sticky, None);
        chat.sticky = Some(Sticky {
            provider: "openai".into(),
            model: "gpt-6.2-sol".into(),
        });
        let v = chat.to_json();
        assert_eq!(
            v["sticky"],
            json!({"provider": "openai", "model": "gpt-6.2-sol"})
        );
        assert_eq!(Chat::from_json(&v).unwrap(), chat);
        // A broken entry reads as none.
        let mut broken = v.clone();
        broken["sticky"] = json!({"provider": "openai"});
        assert_eq!(Chat::from_json(&broken).unwrap().sticky, None);
    }

    #[test]
    fn chat_tools_keep_their_deferred_flag() {
        let p = ai_core::providers::presets().remove(0).provider;
        let mut chat = Chat::new(&p);
        assert!(!chat.tools.is_empty());
        assert!(chat.tools.iter().all(|t| !t.deferred));
        // Saved as before when nothing is deferred.
        let v = chat.to_json();
        assert!(
            v["tools"]
                .as_array()
                .unwrap()
                .iter()
                .all(|t| t.get("deferred").is_none())
        );
        chat.tools[1].deferred = true;
        chat.tool_mode = ToolMode::Deferred;
        let v = chat.to_json();
        assert_eq!(v["tools"][1]["deferred"], true);
        assert!(v["tools"][0].get("deferred").is_none());
        assert_eq!(Chat::from_json(&v).unwrap(), chat);
    }

    #[test]
    fn assistant_tool_names_never_clash_with_engine_tools() {
        // Every command, the hidden ones too: a future `tool.search` must
        // not shadow the assistant's own tools.
        for s in crate::api::specs() {
            let name = crate::agent::tool_name(s.name);
            assert!(
                !ASSISTANT_TOOLS.contains(&name.as_str()) && name != COMMAND_TOOL,
                "{} takes the tool name {name}",
                s.name
            );
        }
        for t in crate::agent::tools() {
            let name = t["name"].as_str().unwrap();
            assert!(!ASSISTANT_TOOLS.contains(&name), "{name}");
        }
        // Each mode's names are unique.
        for mode in ToolMode::ALL {
            let names: BTreeSet<String> = tools(mode).into_iter().map(|t| t.name).collect();
            assert_eq!(names.len(), tools(mode).len(), "{mode:?}");
        }
    }

    #[test]
    fn deferred_mode_loads_the_core_and_defers_the_rest() {
        let engine = crate::agent::tools();
        let d = tools(ToolMode::Deferred);
        assert_eq!(
            d.len(),
            engine.len() + 3,
            "every engine tool and the assistant's three"
        );
        assert_eq!(d, tools(ToolMode::Deferred), "a fixed order");
        let loaded: BTreeSet<&str> = d
            .iter()
            .filter(|t| !t.deferred)
            .map(|t| t.name.as_str())
            .collect();
        let want: BTreeSet<&str> = LOADED_TOOLS
            .iter()
            .copied()
            .chain(ASSISTANT_TOOLS)
            .collect();
        assert_eq!(loaded, want);
        assert!(d.iter().any(|t| t.name == "align" && t.deferred));
        // The same specs as the full set, only the flag differs.
        let full = tools(ToolMode::Full);
        for t in &full {
            let x = d.iter().find(|x| x.name == t.name).unwrap();
            assert_eq!(
                (&x.description, &x.schema),
                (&t.description, &t.schema),
                "{}",
                t.name
            );
        }
        assert!(full.iter().all(|t| !t.deferred));
        // The meter counts what is sent: the loaded tools only.
        let tokens = |tools: &[ToolSpec]| ai_core::context::breakdown("", tools, &[]).tools;
        assert!(
            tokens(&d) * 5 < tokens(&full),
            "{} of {}",
            tokens(&d),
            tokens(&full)
        );
    }

    #[test]
    fn old_chats_compact_tools_flag_maps_to_mode() {
        let p = ai_core::providers::presets().remove(0).provider;
        let mut v = Chat::new(&p).to_json();
        v.as_object_mut().unwrap().remove("tool_mode");
        assert_eq!(Chat::from_json(&v).unwrap().tool_mode, ToolMode::Full);
        v["compact_tools"] = json!(true);
        assert_eq!(Chat::from_json(&v).unwrap().tool_mode, ToolMode::Compact);
        // Without either key, the saved tools say it.
        let mut d = Chat::with_mode(&p, ToolMode::Deferred).to_json();
        d.as_object_mut().unwrap().remove("tool_mode");
        d.as_object_mut().unwrap().remove("compact_tools");
        assert_eq!(Chat::from_json(&d).unwrap().tool_mode, ToolMode::Deferred);
        // Written with both keys, read back the same.
        for mode in ToolMode::ALL {
            let chat = Chat::with_mode(&p, mode);
            let v = chat.to_json();
            assert_eq!(v["tool_mode"], mode.id());
            assert_eq!(v["compact_tools"], mode == ToolMode::Compact);
            assert_eq!(Chat::from_json(&v).unwrap(), chat);
        }
        assert_eq!(ToolMode::from_id(" Deferred "), Some(ToolMode::Deferred));
        assert_eq!(ToolMode::from_id("some"), None);
    }

    #[test]
    fn old_chats_load_without_instructions() {
        // A chat saved before per-chat instructions: none, and nothing to
        // tell the model about them.
        let old = json!({
            "id": "chat-1", "provider": "anthropic", "title": "t",
            "history": [Message::user("hi").to_json()],
            "transcript": [{"user": "hi"}], "usage": [1, 2, 3, 4], "cost": 0.0,
        });
        let mut c = Chat::from_json(&old).unwrap();
        assert_eq!(c.history.len(), 1);
        assert_eq!(c.instructions, "");
        assert_eq!(c.instructions_sent, "");
        assert_eq!(c.instructions_for_next(), None);
        // A chat without instructions saves as before (no new keys).
        let p = ai_core::providers::presets().remove(0).provider;
        let plain = Chat::new(&p).to_json();
        assert!(plain.get("instructions").is_none());
        assert!(plain.get("instructions_sent").is_none());
        // With them: both kept, read back the same, and in the Markdown.
        let mut chat = Chat::new(&p);
        chat.instructions = "answer in millimetres".into();
        assert!(chat.instructions_for_next().is_some());
        let back = Chat::from_json(&chat.to_json()).unwrap();
        assert_eq!(back, chat);
        assert_eq!(back.instructions_sent, "answer in millimetres");
        assert!(
            markdown(&back).contains("_Instructions for this chat:_ answer in millimetres"),
            "{}",
            markdown(&back)
        );
    }

    #[test]
    fn instructions_go_in_the_first_message_then_as_notes() {
        let p = ai_core::providers::presets().remove(0).provider;
        let mut chat = Chat::new(&p);
        // No instructions: the first message says nothing about them.
        assert_eq!(chat.instructions_for_next(), None);
        // In the first message, whole.
        chat.instructions = "  answer in millimetres ".into();
        assert_eq!(
            chat.instructions_for_next().as_deref(),
            Some("<instructions>answer in millimetres</instructions>")
        );
        chat.history.push(Message::user("first"));
        // Unchanged: nothing more is said.
        assert_eq!(chat.instructions_for_next(), None);
        // Changed: a note with the new ones, once.
        chat.instructions = "answer in inches".into();
        assert_eq!(
            chat.instructions_for_next().as_deref(),
            Some("<instructions changed>answer in inches</instructions changed>")
        );
        assert_eq!(chat.instructions_for_next(), None);
        // Taken away: the note says there are none now.
        chat.instructions = String::new();
        assert_eq!(
            chat.instructions_for_next().as_deref(),
            Some(&*format!(
                "<instructions changed>{INSTRUCTIONS_NONE}</instructions changed>"
            ))
        );
        assert_eq!(chat.instructions_for_next(), None);
        // The system prompt is the chat's own throughout.
        assert_eq!(chat.system, system_prompt());
    }

    #[test]
    fn instructions_stay_word_for_word_through_a_summary() {
        let p = ai_core::providers::presets().remove(0).provider;
        let mut chat = Chat::new(&p);
        chat.instructions = "answer in millimetres".into();
        let _ = chat.instructions_for_next();
        chat.history.push(Message::user("first"));
        apply_summary(&mut chat, "The user asked about the table.");
        let text = chat.history[0].text();
        assert!(
            text.contains("<instructions>answer in millimetres</instructions>"),
            "{text}"
        );
        // A change not sent yet is not in the summary: it goes as a note.
        let mut chat = Chat::new(&p);
        chat.history.push(Message::user("first"));
        chat.instructions = "answer in inches".into();
        apply_summary(&mut chat, "Summary.");
        assert!(!chat.history[0].text().contains("inches"));
        assert!(chat.instructions_for_next().is_some());
    }

    #[test]
    fn tool_modes_per_provider_round_trip_in_ai_json() {
        let presets = ai_core::providers::presets();
        let of = |id: &str| {
            presets
                .iter()
                .find(|x| x.provider.id == id)
                .unwrap()
                .provider
                .clone()
        };
        let mut ai = AiSettings::in_memory();
        ai.providers.push(of("anthropic"));
        ai.providers.push(of("openai"));
        assert_eq!(ai.tool_mode(&ai.providers[0]), DEFAULT_TOOL_MODE);
        ai.set_tool_mode("Anthropic", ToolMode::Deferred).unwrap();
        ai.set_tool_mode("openai", ToolMode::Compact).unwrap();
        assert!(ai.set_tool_mode("nobody", ToolMode::Full).is_err());
        assert_eq!(ai.tool_mode(&ai.providers[0]), ToolMode::Deferred);
        assert!(
            ai.providers[1].compact_tools,
            "compact is the provider's mark"
        );
        assert_eq!(ai.tool_mode(&ai.providers[1]), ToolMode::Compact);
        let text = serde_json::to_string(&ai.to_json()).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["tool_modes"], json!({"anthropic": "deferred"}));
        let back = AiSettings::from_json(&v);
        assert_eq!(back, ai);
        // Back from compact: the mark goes, the mode is kept.
        ai.set_tool_mode("openai", ToolMode::Full).unwrap();
        assert!(!ai.providers[1].compact_tools);
        assert_eq!(ai.tool_mode(&ai.providers[1]), ToolMode::Full);
        // An older file has none; a word this version does not know is
        // left out.
        let old = AiSettings::from_json(&json!({"mode": "ask"}));
        assert!(old.tool_modes.is_empty());
        let odd = AiSettings::from_json(&json!({"tool_modes": {"a": "sometimes", "b": "full"}}));
        assert_eq!(odd.tool_modes.len(), 1);
        // A session's new chat takes the provider's mode.
        let s = Session::new(
            &back,
            back.providers[0].clone(),
            Arc::new(NoNet),
            Arc::new(|| {}),
        );
        assert_eq!(s.chat.tool_mode, ToolMode::Deferred);
        assert!(s.chat.tools.iter().any(|t| t.name == TOOL_SEARCH));
    }

    /// A transport for sessions that never send.
    struct NoNet;

    impl ai_core::http::Transport for NoNet {
        fn send(
            &self,
            _: &ai_core::http::HttpRequest,
            _: &mut dyn FnMut(&[u8]) -> bool,
            _: &std::sync::atomic::AtomicBool,
        ) -> Result<ai_core::http::HttpHead, ai_core::http::HttpError> {
            panic!("no request is sent in this test")
        }
    }

    #[test]
    fn tool_search_answers_from_the_chats_deferred_tools() {
        let deferred = tools(ToolMode::Deferred);
        let r = tool_search_result(&deferred, &json!({"query": "put paths onto a frame"}));
        assert!(!r.is_error);
        let parts = result_parts(&r);
        let Part::ToolRefs(names) = &parts[0] else {
            panic!("found tools first: {parts:?}")
        };
        assert!(names.iter().take(3).any(|n| n == "align"), "{names:?}");
        assert_eq!(names.len(), SEARCH_DEFAULT);
        // Only deferred tools are found (the loaded ones are there already).
        for n in names {
            assert!(deferred.iter().any(|t| &t.name == n && t.deferred), "{n}");
        }
        // The text, for providers without deferred loading: each tool with
        // its description and arguments, to be called through call_tool.
        let Part::Text(text) = &parts[1] else {
            panic!("then the text: {parts:?}")
        };
        assert!(
            text.starts_with("Found ") && text.contains("call_tool"),
            "{text}"
        );
        let align = deferred.iter().find(|t| t.name == "align").unwrap();
        assert!(text.contains(&format!("align: {}", align.description)));
        assert!(text.contains(&serde_json::to_string(&align.schema).unwrap()));
        // Limits: one, at most ten, the default five.
        let one = tool_search_result(&deferred, &json!({"query": "target", "limit": 1}));
        assert!(matches!(&result_parts(&one)[0], Part::ToolRefs(n) if n.len() == 1));
        let many = tool_search_result(&deferred, &json!({"query": "target path", "limit": 50}));
        assert!(matches!(&result_parts(&many)[0], Part::ToolRefs(n) if n.len() == 10));
        // Nothing fits: no tools, words that help.
        let none = tool_search_result(&deferred, &json!({"query": "xyzzyq"}));
        let p = result_parts(&none);
        assert!(matches!(&p[0], Part::ToolRefs(n) if n.is_empty()));
        assert!(matches!(&p[1], Part::Text(t) if t.contains("No tool fits")));
        // No query, and a chat whose tools are all there: errors that say
        // what to do.
        let e = tool_search_result(&deferred, &json!({"query": "  "}));
        assert!(e.is_error);
        assert!(
            result_parts(&e)
                .iter()
                .any(|p| matches!(p, Part::Text(t) if t.contains("needs query")))
        );
        let e = tool_search_result(&tools(ToolMode::Full), &json!({"query": "align"}));
        assert!(e.is_error);
    }

    #[test]
    fn request_tools_declare_called_deferred_tools_off_anthropic() {
        let d = tools(ToolMode::Deferred);
        let history = vec![Message {
            role: Role::Assistant,
            parts: vec![Part::ToolCall {
                id: "t1".into(),
                name: "align".into(),
                input: json!({}),
            }],
            native: None,
        }];
        // Anthropic's own API takes deferred tools: the chat's tools as
        // they are.
        assert_eq!(request_tools(&d, &history, true), d);
        // Elsewhere the called tool is declared in full, nothing else moves.
        let sent = request_tools(&d, &history, false);
        assert_eq!(sent.len(), d.len());
        for (a, b) in d.iter().zip(&sent) {
            assert_eq!(a.name, b.name);
            assert_eq!(b.deferred, a.deferred && a.name != "align", "{}", a.name);
        }
        // No call yet, or no deferred tools: unchanged.
        assert_eq!(request_tools(&d, &[], false), d);
        let full = tools(ToolMode::Full);
        assert_eq!(request_tools(&full, &history, false), full);
    }

    #[test]
    fn a_chain_takes_deferred_tools_only_when_every_provider_does() {
        let preset = |id: &str| {
            ai_core::providers::presets()
                .into_iter()
                .map(|p| p.provider)
                .find(|p| p.id == id)
                .unwrap()
        };
        let anthropic = preset("anthropic");
        let openai = preset("openai");
        let mut local = anthropic.clone();
        local.base_url = "http://127.0.0.1:9/".into();
        assert_eq!(chain_defers(&[]), (false, false));
        assert_eq!(
            chain_defers(std::slice::from_ref(&anthropic)),
            (true, false)
        );
        assert_eq!(
            chain_defers(&[anthropic.clone(), anthropic.clone()]),
            (true, false)
        );
        // Anthropic's own API first, then a provider without deferred
        // loading (or the other way round): mixed, not native.
        assert_eq!(
            chain_defers(&[anthropic.clone(), openai.clone()]),
            (false, true)
        );
        assert_eq!(
            chain_defers(&[local.clone(), anthropic.clone()]),
            (false, true)
        );
        // None of them takes deferred tools: neither.
        assert_eq!(chain_defers(&[openai, local]), (false, false));
        // On a mixed chain a found-tools part goes out of every tool
        // result, its text stays; elsewhere the history is as it is.
        let history = vec![Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "s1".into(),
                name: TOOL_SEARCH.into(),
                parts: vec![
                    Part::ToolRefs(vec!["align".into()]),
                    Part::Text("Found align.".into()),
                ],
                is_error: false,
            }],
            native: None,
        }];
        assert_eq!(request_history(&history, false), history);
        let sent = request_history(&history, true);
        assert!(matches!(&sent[0].parts[0],
            Part::ToolResult { parts, .. } if parts == &[Part::Text("Found align.".into())]));
    }

    #[test]
    fn call_tool_runs_through_the_agent_layer_with_permissions() {
        use crate::agent::{Env, Next};
        use crate::settings::PermissionMode;
        let mut app = crate::hook::AppAutomation::new(crate::state::AppState::demo());
        let target = |app: &crate::hook::AppAutomation| {
            let id = app.state.target_by_name("Target_10").unwrap();
            app.state.station.target_world_pose(id).unwrap().translation
        };
        let before = target(&app);
        // The same decision for a call through call_tool as for the direct
        // call, whatever the mode, the window and the command's kind.
        fn same(app: &mut crate::hook::AppAutomation, env: Env, name: &str, args: Value) -> Next {
            let direct = tool_call(name, &args).unwrap();
            let via = tool_call(CALL_TOOL, &json!({"name": name, "arguments": args})).unwrap();
            assert_eq!(via.name, direct.name);
            assert_eq!(via.arguments, direct.arguments);
            assert_eq!(via.client, direct.client);
            let a = crate::agent::call(app, &env, &direct);
            let b = crate::agent::call(app, &env, &via);
            assert_eq!(a, b, "{name} in {env:?}");
            a
        }
        let ask = Env {
            mode: PermissionMode::Ask,
            window: true,
        };
        let auto = Env {
            mode: PermissionMode::Auto,
            window: true,
        };
        // A change in Ask waits for its card, exactly like the direct call.
        let align =
            json!({"paths": "Path_10", "to": "Table.top", "from": "wobj_plate", "offset": 50});
        match same(&mut app, ask, "align", align.clone()) {
            Next::Approve(a) => {
                assert!(!a.files);
                assert!(a.rows.iter().any(|r| r.contains("move by")), "{:?}", a.rows);
            }
            other => panic!("a card expected: {other:?}"),
        }
        // In Auto it runs (the caller runs it; nothing has run yet).
        assert!(matches!(
            same(&mut app, auto, "align", align),
            Next::Run { .. }
        ));
        assert_eq!(target(&app), before, "deciding changes nothing");
        // Files always ask, in Auto too; restoring (destructive) as well.
        for (name, args) in [
            ("backup_create", json!({"path": "cell.osbackup"})),
            (
                "backup_restore",
                json!({"path": "cell.osbackup", "to": "restored"}),
            ),
        ] {
            match same(&mut app, auto, name, args) {
                Next::Approve(a) => assert!(a.files, "{name}"),
                other => panic!("{name}: a card expected: {other:?}"),
            }
        }
        // A command hidden from AI clients is unknown both ways.
        for hidden in ["dev_enable", "ext_python", "ai_key"] {
            assert_eq!(
                same(&mut app, auto, hidden, json!({})),
                Next::Reply(mcp::ToolReply::Unknown),
                "{hidden}"
            );
        }
        // A name written as a command; arguments as JSON text; no
        // arguments at all.
        let c = tool_call(CALL_TOOL, &json!({"name": "target.spin"})).unwrap();
        assert_eq!(c.name, "target_spin");
        assert!(c.arguments.is_empty());
        let c = tool_call(
            CALL_TOOL,
            &json!({"name": "find", "arguments": "{\"text\": \"table\"}"}),
        )
        .unwrap();
        assert_eq!(c.arguments["text"], "table");
        // What call_tool refuses, in words.
        for (input, says) in [
            (json!({}), "needs name"),
            (json!({"name": TOOL_SEARCH}), "not tool_search"),
            (json!({"name": CALL_TOOL}), "not call_tool"),
            (json!({"name": COMMAND_TOOL}), "not command"),
            (json!({"name": "find", "arguments": [1]}), "is an object"),
            (
                json!({"name": "find", "arguments": "{oops"}),
                "is an object",
            ),
        ] {
            let e = tool_call(CALL_TOOL, &input).unwrap_err();
            assert!(e.contains(says), "{input}: {e}");
        }
    }

    #[test]
    fn stash_survives_save_and_load() {
        // A chat in a folder of its own, no key anywhere.
        let dir = scratch("stash");
        let p = ai_core::providers::presets().remove(0).provider;
        let mut c = Chat::new(&p);
        assert!(c.tools.iter().any(|t| t.name == results::READ_MORE));
        // A chat with nothing cut saves no stash.
        assert!(c.to_json().get("stash").is_none());
        // 26 000 characters, more than the cap.
        let long: String = (0..1000)
            .map(|i| format!("row {i:04} of a long answer\n"))
            .collect();
        assert!(long.len() > results::RESULT_CAP);
        let sent = results::cap_result(mcp::ToolResult::text(long.clone()), &mut c.stash);
        assert!(
            sent.content[0]["text"]
                .as_str()
                .unwrap()
                .contains("handle=r1 ")
        );
        save_chat(&dir, &c).unwrap();
        let back = load_chats(&dir).into_iter().find(|x| x.id == c.id).unwrap();
        assert_eq!(back.stash, c.stash);
        let mut stash = back.stash;
        assert_eq!(stash.get("r1"), Some(long.as_str()));
        // The next cut result gets the next handle, after the reload too.
        let again = results::cap_result(mcp::ToolResult::text(long.clone()), &mut stash);
        assert!(
            again.content[0]["text"]
                .as_str()
                .unwrap()
                .contains("handle=r2 ")
        );
        // A chat saved before results were cut loads with none.
        let mut old = c.to_json();
        old.as_object_mut().unwrap().remove("stash");
        assert!(Chat::from_json(&old).unwrap().stash.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Skills (M8-5a1)

    #[test]
    fn stage5_paths_come_from_the_instance_profile() {
        let dir = scratch("stage5-paths");
        let store: Arc<dyn SecretStore> = Arc::new(ai_core::secrets::MemoryStore::default());
        let ai = AiSettings::with_store(Some(dir.clone()), Arc::clone(&store));
        assert_eq!(ai.profile_dir(), Some(dir.clone()));
        assert_eq!(ai.skills_dir(), Some(dir.join("skills")));
        assert_eq!(ai.chats_dir(), Some(dir.join("ai-chats")));
        assert_eq!(ai.limits_path(), Some(dir.join("ai-limits.json")));
        assert!(Arc::ptr_eq(&ai.secrets(), &store), "the injected store");
        // No home of the user's: settings given a store read none, so other
        // assistants' skills are not read even when switched on.
        assert_eq!(ai.skills_home(), None);
        let mut on = ai.clone();
        on.skills.other = true;
        assert!(
            on.skill_catalog()
                .skills
                .iter()
                .all(|s| s.source == skills::SkillSource::BuiltIn)
        );
        // A skill in the instance's folder is the user's.
        std::fs::create_dir_all(dir.join("skills/mine")).unwrap();
        std::fs::write(
            dir.join("skills/mine/SKILL.md"),
            "---\nname: mine\ndescription: Mine.\n---\nbody",
        )
        .unwrap();
        let c = ai.skill_catalog();
        assert_eq!(c.find("mine").unwrap().source, skills::SkillSource::User);
        // Settings in memory have no profile and no skills folder.
        let mem = AiSettings::in_memory();
        assert_eq!((mem.profile_dir(), mem.skills_dir()), (None, None));
        assert_eq!(mem.skills_home(), None);
        // The skill choices go through ai.json; a home given by a test never
        // does.
        let mut ai = ai;
        ai.skills.off.insert("mine".to_owned());
        ai.skills.home = Some(dir.join("home"));
        ai.save().unwrap();
        let back = AiSettings::load(Some(dir.clone()));
        assert!(back.skills.off.contains("mine") && back.skills.home.is_none());
        assert!(!back.skill_catalog().find("mine").unwrap().enabled);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compaction_keeps_skills_apart_from_pins() {
        let p = ai_core::providers::presets().remove(0).provider;
        let mut chat = Chat::new(&p);
        let catalog = skills::scan(None, None, false, &BTreeSet::new());
        let block = skills::activation(catalog.find("openstation-plate").unwrap(), None);
        chat.pins.push("use v200".to_owned());
        chat.history.push(Message::user("program the plate"));
        chat.history.push(Message {
            role: Role::User,
            parts: vec![Part::ToolResult {
                id: "t1".into(),
                name: skills::SKILL_TOOL.into(),
                parts: vec![Part::Text(block.clone())],
                is_error: false,
            }],
            native: None,
        });
        chat.skills.push("openstation-plate".to_owned());
        apply_summary(&mut chat, "The plate is programmed.");
        let text = chat.history[0].text();
        let kept = text
            .find("Kept word for word through the summary:")
            .unwrap_or_else(|| panic!("{text}"));
        let pinned = text
            .find("Pinned by the user")
            .unwrap_or_else(|| panic!("{text}"));
        let at = text.find(&block).unwrap_or_else(|| panic!("{text}"));
        assert!(kept < at && at < pinned, "{text}");
        assert!(text[pinned..].contains("- use v200"));
        assert!(!text[pinned..].contains("skill_content"), "{text}");
        // A second summary finds it in the first and keeps it again.
        apply_summary(&mut chat, "Still programmed.");
        assert!(chat.history[0].text().contains(&block));
        // The names of the loaded skills survive saving.
        let back = Chat::from_json(&chat.to_json()).unwrap();
        assert_eq!(back.skills, ["openstation-plate"]);
        assert!(Chat::new(&p).to_json().get("skills").is_none());
    }

    #[test]
    fn assistant_only_tools_are_loaded_in_every_tool_mode() {
        let dir = scratch("skill-tools");
        std::fs::create_dir_all(dir.join("skills/with-files")).unwrap();
        std::fs::write(
            dir.join("skills/with-files/SKILL.md"),
            "---\nname: with-files\ndescription: A skill with files.\n---\nbody",
        )
        .unwrap();
        let mut ai = AiSettings::with_store(
            Some(dir.clone()),
            Arc::new(ai_core::secrets::MemoryStore::default()),
        );
        let mut p = ai_core::providers::presets().remove(0).provider;
        p.compact_tools = false;
        ai.providers.push(p.clone());
        for mode in ToolMode::ALL {
            ai.set_tool_mode(&p.id, mode).unwrap();
            // The provider as the settings hold it (the compact set is its
            // own mark).
            let now = ai.providers[0].clone();
            let s = Session::new(&ai, now, Arc::new(NoNet), Arc::new(|| {}));
            assert_eq!(s.chat.tool_mode, mode);
            for name in [skills::SKILL_TOOL, skills::SKILL_READ_TOOL] {
                let t = s
                    .chat
                    .tools
                    .iter()
                    .find(|t| t.name == name)
                    .unwrap_or_else(|| panic!("{mode:?} has no {name}"));
                assert!(!t.deferred, "{mode:?}: {name} is deferred");
            }
            let names: BTreeSet<&str> = s.chat.tools.iter().map(|t| t.name.as_str()).collect();
            assert_eq!(names.len(), s.chat.tools.len(), "{mode:?}: a name twice");
            // The enum names the user's skill and the built-in ones.
            let skill = s.chat.tools.iter().find(|t| t.name == "skill").unwrap();
            let list = skill.schema["properties"]["name"]["enum"]
                .as_array()
                .unwrap();
            assert!(
                list.iter().any(|n| n == "with-files")
                    && list.iter().any(|n| n == "openstation-plate")
            );
            // The memory tools too, in every mode (M8-5a2).
            for name in [memory::MEMORY_READ_TOOL, memory::MEMORY_WRITE_TOOL] {
                let t = s
                    .chat
                    .tools
                    .iter()
                    .find(|t| t.name == name)
                    .unwrap_or_else(|| panic!("{mode:?} has no {name}"));
                assert!(!t.deferred, "{mode:?}: {name} is deferred");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Memory (M8-5a2)

    #[test]
    fn first_message_order_is_instructions_memory_station_request() {
        let m = memory::Memory {
            user: "- lead-in 5 mm on plates".into(),
            station: Some((PathBuf::from("cell.ostation"), "- table at 600 mm".into())),
        };
        let first = first_message_with(
            Some("<instructions>answer in millimetres</instructions>"),
            &memory::for_model(&m),
            "Table — fixture",
            "Program the plate.",
        )
        .text();
        let at = |what: &str| {
            first
                .find(what)
                .unwrap_or_else(|| panic!("no {what} in {first}"))
        };
        assert_eq!(at("<instructions>"), 0, "{first}");
        assert!(at("</instructions>") < at("<memory scope=\"user\">"));
        assert!(at("<memory scope=\"user\">") < at("<memory scope=\"station\""));
        assert!(at("<memory scope=\"station\"") < at("<station>"));
        assert!(
            first.ends_with("</station>\n\nProgram the plate."),
            "{first}"
        );
        // Without instructions and memory: as before.
        assert_eq!(
            first_message_with(None, "", "Table", "Hi").text(),
            "<station>\nTable\n</station>\n\nHi"
        );
        assert_eq!(
            first_message("Hi", "Table").text(),
            first_message_with(None, "", "Table", "Hi").text()
        );
        // The memory is counted with the station in the breakdown.
        let b = ai_core::context::breakdown("", &[], &[Message::user(first.clone())]);
        let mem = memory::for_model(&m).chars().count() as u64;
        assert!(b.station * 4 >= mem, "{b:?}");
    }

    #[test]
    fn compaction_keeps_the_memory_word_for_word() {
        let p = ai_core::providers::presets().remove(0).provider;
        let mut chat = Chat::new(&p);
        let m = memory::Memory {
            user: "- lead-in 5 mm on plates".into(),
            station: None,
        };
        chat.memory_sent = memory::Blocks::of(&m);
        chat.pins.push("use v200".to_owned());
        chat.history.push(Message::user("program the plate"));
        chat.history.push(Message::user("and the next one"));
        apply_summary(&mut chat, "Plates programmed.");
        let text = chat.history[0].text();
        let kept = text
            .find("Kept word for word through the summary:")
            .unwrap_or_else(|| panic!("{text}"));
        let block = text
            .find(&chat.memory_sent.user)
            .unwrap_or_else(|| panic!("{text}"));
        let pinned = text
            .find("Pinned by the user")
            .unwrap_or_else(|| panic!("{text}"));
        assert!(kept < block && block < pinned, "{text}");
        // Saved with the chat; an older chat has none.
        let back = Chat::from_json(&chat.to_json()).unwrap();
        assert_eq!(back.memory_sent, chat.memory_sent);
        assert!(Chat::new(&p).to_json().get("memory_sent").is_none());
    }

    #[test]
    fn the_memory_place_follows_the_settings() {
        let dir = scratch("memory-place");
        let ai = AiSettings::with_store(
            Some(dir.clone()),
            Arc::new(ai_core::secrets::MemoryStore::default()),
        );
        assert_eq!(
            ai.memory_place().folder(),
            Some(dir.join(memory::MEMORY_DIR))
        );
        // Settings in memory share one memory with their copies, never a
        // file; two settings still compare by their settings alone.
        let mem = AiSettings::in_memory();
        let copy = mem.clone();
        mem.memory_place()
            .write(memory::Scope::User, None, "- kept")
            .unwrap();
        assert_eq!(copy.memory_place().load(None).user, "- kept");
        assert_eq!(mem.memory_place().folder(), None);
        assert_eq!(AiSettings::in_memory(), mem);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
