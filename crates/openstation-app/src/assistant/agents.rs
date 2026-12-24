//! Subagents (M8 stage 5): read-only helpers the built-in assistant asks to
//! look into something while it goes on, and the one spending ledger every
//! session of a process shares.
//!
//! A subagent is defined by a Markdown file with front matter, the shape
//! Claude Code gives its subagents (`name`, `description`, `tools`,
//! `model`, `maxTurns`), read with the skills' front-matter reader. Three
//! come with OpenStation (`explore`, `reach-check`, `rapid-draft`); the
//! user's go in the `agents` folder beside the settings.
//!
//! Read-only by construction: a subagent runs on a thread of its own, never
//! the window's, with
//! - its own session (its own context: the definition as its system prompt,
//!   the task and the station's overview as its first message), never kept
//!   as a chat;
//! - Plan mode, on a copy of the station ([`station_copy`]): even a change
//!   it proposes only reaches the copy, and Plan reports it "not applied";
//! - the tools its definition lists, each one a helper may run
//!   ([`crate::agent::helper_may_run`]: the reading commands, `simulate` and
//!   `reach.check`); a call that names a file is refused; no `view`, no
//!   file commands, no `agent` (no nesting), no skills.
//!
//! Its spending goes into the shared ledger under the chat that asked
//! ([`Helper::bill_to`]), so the chat's budget covers its subagents. At most
//! [`MAX_AT_ONCE`] run at once; the chat's Stop ends them. Rules and
//! sources: docs/decisions.md, package M8-5b1.

use super::frontmatter::{self, FmValue};
use super::sent_log::SentLog;
use super::{Session, Shown, Step, Wake};
use crate::agent::{self, Env, Next};
use crate::hook::AppAutomation;
use crate::settings::PermissionMode;
use ai_core::chat::ToolSpec;
use ai_core::http::Transport;
use ai_core::providers::Provider;
use ai_core::usage::{Budgets, Ledger, PriceTable};
use mcp::{ToolReply, ToolResult, Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, mpsc};

/// The assistant's tool that asks a subagent.
pub const AGENT_TOOL: &str = "agent";

/// Most subagents running at once; more wait for a free place (an
/// OpenStation choice for cost; Claude Code allows far more).
pub const MAX_AT_ONCE: usize = 3;

/// Most turns of one subagent (an OpenStation choice for cost).
pub const MAX_TURNS: usize = 12;

/// Most characters of a subagent's answer that go back to the chat.
pub const MAX_ANSWER: usize = 8_000;

/// Most tool lines a subagent's row keeps.
pub const MAX_STEPS: usize = 60;

/// Most definition files read from the user's folder.
pub const MAX_FILES: usize = 200;

/// Largest definition file read (bytes).
pub const MAX_FILE: u64 = 64 * 1024;

/// What every answer of a subagent ends with.
pub const ON_A_COPY: &str = "worked on a copy; changed nothing";

/// The answer of a subagent the chat's Stop ended.
pub const STOPPED: &str = "stopped by the user";

/// The answer of a subagent still running when its chat was kept, read back
/// (subagents are not kept: the chat closed or the program ended first).
pub const CLOSED: &str = "the chat was closed before it finished";

/// The fields a definition may have (others are kept with a note).
const KNOWN_FIELDS: [&str; 5] = ["name", "description", "tools", "model", "maxTurns"];

/// The built-in definitions: their name and their text.
static BUILTIN: [(&str, &str); 3] = [
    ("explore", include_str!("agents/explore.md")),
    ("reach-check", include_str!("agents/reach-check.md")),
    ("rapid-draft", include_str!("agents/rapid-draft.md")),
];

// ---- The shared ledger ------------------------------------------------------

/// The spending ledger shared by every session of a process (a chat, its
/// subagents, its summaries): budgets are checked against all of them.
pub type SharedLedger = Arc<Mutex<Ledger>>;

/// The ledger kept at `path`, shared: while any session holds the one of a
/// file, every other asking for that file gets the same; when none holds it
/// any longer, the next is loaded from the file again. `None` (settings in
/// memory): a ledger of its own.
#[must_use]
pub fn shared_ledger_at(path: Option<PathBuf>) -> SharedLedger {
    type Open = Mutex<Vec<(PathBuf, Weak<Mutex<Ledger>>)>>;
    static OPEN: std::sync::OnceLock<Open> = std::sync::OnceLock::new();
    let Some(path) = path else {
        return Arc::new(Mutex::new(Ledger::load(None)));
    };
    let mut open = OPEN
        .get_or_init(Open::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    open.retain(|(_, w)| w.strong_count() > 0);
    if let Some(l) = open
        .iter()
        .find(|(p, _)| p == &path)
        .and_then(|(_, w)| w.upgrade())
    {
        return l;
    }
    let l = Arc::new(Mutex::new(Ledger::load(Some(path.clone()))));
    open.push((path, Arc::downgrade(&l)));
    l
}

/// The ledger to read or record into. A lock a panic left behind is taken
/// all the same: reading or appending a turn never panics. (The budget
/// check itself reports such a ledger as over its budget.)
pub fn ledger_of(l: &SharedLedger) -> MutexGuard<'_, Ledger> {
    l.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---- Definitions ------------------------------------------------------------

/// Where a definition comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentSource {
    /// Comes with OpenStation.
    BuiltIn,
    /// The user's (`<profile>/agents/<file>.md`).
    User(PathBuf),
}

impl AgentSource {
    /// In words, for lists.
    #[must_use]
    pub fn word(&self) -> &'static str {
        match self {
            Self::BuiltIn => "built in",
            Self::User(_) => "yours",
        }
    }
}

/// A subagent's definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDef {
    /// Its name: the `kind` the `agent` tool takes.
    pub name: String,
    /// What it does: the assistant reads it to decide when to ask it.
    pub description: String,
    /// The tools it may use, by tool name (each one a helper may run).
    pub tools: Vec<String>,
    /// The model of the chat's provider it asks; `None`: the chat's own.
    pub model: Option<String>,
    /// Most turns.
    pub max_turns: usize,
    /// Its instructions (the system prompt's own part).
    pub body: String,
    /// Where it comes from.
    pub source: AgentSource,
    /// What was not as it should be but did not stop it.
    pub notes: Vec<String>,
}

impl AgentDef {
    /// The provider a run of it asks: the chat's, with the definition's
    /// model when it names one.
    #[must_use]
    pub fn provider_for(&self, chat: &Provider) -> Provider {
        let mut p = chat.clone();
        if let Some(m) = &self.model {
            p.model.clone_from(m);
        }
        p
    }
}

/// Every definition read, and what could not be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    /// The definitions, built-in first.
    pub defs: Vec<AgentDef>,
    /// What was refused or shadowed, one sentence each.
    pub problems: Vec<String>,
}

impl Catalog {
    /// The definition named `name`.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<&AgentDef> {
        let name = name.trim();
        self.defs.iter().find(|d| d.name == name)
    }

    /// The names, for sentences.
    #[must_use]
    pub fn names(&self) -> String {
        self.defs
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn add(&mut self, d: AgentDef) {
        if let Some(i) = self.defs.iter().position(|x| x.name == d.name) {
            self.problems.push(format!(
                "{} ({}) shadows the subagent of the same name ({})",
                d.name,
                d.source.word(),
                self.defs[i].source.word()
            ));
            self.defs[i] = d;
        } else {
            self.defs.push(d);
        }
    }
}

/// Every engine tool a helper may call, by tool name, in the tools' order.
#[must_use]
pub fn helper_tool_names() -> Vec<String> {
    crate::api::specs()
        .iter()
        .filter(|s| agent::helper_may_run(s))
        .map(|s| agent::tool_name(s.name))
        .collect()
}

/// Why a tool name cannot be one of a subagent's tools (`None`: it can).
fn tool_refusal(name: &str) -> Option<String> {
    if name == agent::VIEW_TOOL {
        return Some(format!(
            "{name} takes a picture of the window, which a subagent has not"
        ));
    }
    if name == AGENT_TOOL {
        return Some("a subagent cannot ask subagents of its own".to_owned());
    }
    match agent::spec_of(name) {
        None => Some(format!("{name} is no OpenStation tool")),
        Some(s) if !agent::helper_may_run(s) => Some(format!(
            "{name} changes the station, a setting or files: a subagent may only read (and \
             simulate or check reach on its copy)"
        )),
        Some(_) => None,
    }
}

/// A definition read from its text (`stem`: its file's name without
/// `.md`, the name when it names none).
///
/// # Errors
/// A sentence when the front matter cannot be read, the description is
/// missing, or a tool it lists is not one a subagent may use: the
/// definition is refused then.
pub fn parse_agent(text: &str, stem: &str) -> Result<AgentDef, String> {
    let fm = frontmatter::split(text)?;
    let text_of = |k: &str| {
        fm.get(k)
            .map(|v| v.as_text().trim().to_owned())
            .filter(|t| !t.is_empty())
    };
    let description = text_of("description").ok_or(
        "its description is missing or empty (a subagent needs one: what it does, so the \
         assistant knows when to ask it)",
    )?;
    let mut notes = Vec::new();
    let name = match text_of("name") {
        Some(n) => n,
        None => {
            notes.push(format!("it has no name: its file's name {stem} is used"));
            stem.to_owned()
        }
    };
    notes.extend(
        super::skills::name_problems(&name)
            .into_iter()
            .map(|p| format!("{p} ({name})")),
    );
    // A comma-separated text or a list (Claude Code's two forms); a command
    // may be written with its dots.
    let listed: Option<Vec<String>> = fm.get("tools").map(|v| match v {
        FmValue::List(items) => items.clone(),
        FmValue::Map(pairs) => pairs.iter().map(|(k, _)| k.clone()).collect(),
        FmValue::Text(t) => t.split(',').map(str::to_owned).collect(),
    });
    let tools = match listed {
        None => helper_tool_names(),
        Some(items) => {
            let mut tools = Vec::new();
            for item in items {
                let item = item.trim();
                if item.is_empty() {
                    continue;
                }
                let tool = agent::tool_name(item);
                if let Some(why) = tool_refusal(&tool) {
                    return Err(format!("it lists the tool {item}: {why}"));
                }
                if !tools.contains(&tool) {
                    tools.push(tool);
                }
            }
            if tools.is_empty() {
                return Err("its tools list names no tool".to_owned());
            }
            tools
        }
    };
    let model = text_of("model").filter(|m| !m.eq_ignore_ascii_case("same"));
    let max_turns = match text_of("maxTurns") {
        None => MAX_TURNS,
        Some(t) => match t.parse::<usize>() {
            Ok(n) if (1..=MAX_TURNS).contains(&n) => n,
            Ok(n) if n > MAX_TURNS => {
                notes.push(format!(
                    "maxTurns {n} is more than OpenStation's {MAX_TURNS}: {MAX_TURNS} is used"
                ));
                MAX_TURNS
            }
            _ => {
                notes.push(format!(
                    "maxTurns is not a whole number from 1 to {MAX_TURNS} ({t}): {MAX_TURNS} is used"
                ));
                MAX_TURNS
            }
        },
    };
    for (k, _) in &fm.fields {
        if !KNOWN_FIELDS.contains(&k.as_str()) {
            notes.push(format!("unknown field {k} (kept, not used)"));
        }
    }
    let body = fm.body.trim().to_owned();
    if body.is_empty() {
        notes.push("it has no instructions below its front matter".to_owned());
    }
    Ok(AgentDef {
        name,
        description,
        tools,
        model,
        max_turns,
        body,
        source: AgentSource::BuiltIn,
        notes,
    })
}

/// Every definition: the built-in ones, then the user's (`<agents_dir>/*.md`,
/// sorted by file name; one of the same name shadows the built-in one).
#[must_use]
pub fn scan(agents_dir: Option<&Path>) -> Catalog {
    let mut c = Catalog::default();
    for (name, text) in BUILTIN {
        match parse_agent(text, name) {
            Ok(d) => c.add(d),
            Err(e) => c.problems.push(format!("built-in subagent {name}: {e}")),
        }
    }
    let Some(dir) = agents_dir else {
        return c;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return c;
    };
    let mut files: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "md"))
        .filter_map(|p| Some((p.file_stem()?.to_str()?.to_owned(), p)))
        .collect();
    files.sort();
    if files.len() > MAX_FILES {
        c.problems.push(format!(
            "your agents folder: only the first {MAX_FILES} of {} files are read",
            files.len()
        ));
        files.truncate(MAX_FILES);
    }
    for (stem, path) in files {
        let refused = |why: &str| format!("{stem} (yours): refused: {why}");
        if std::fs::metadata(&path).map_or(0, |m| m.len()) > MAX_FILE {
            c.problems.push(refused(&format!(
                "the file is larger than {} KB",
                MAX_FILE / 1024
            )));
            continue;
        }
        let text = match std::fs::read(&path).map(String::from_utf8) {
            Ok(Ok(t)) => t,
            Ok(Err(_)) => {
                c.problems.push(refused("the file is not UTF-8 text"));
                continue;
            }
            Err(e) => {
                c.problems
                    .push(refused(&format!("the file cannot be read ({e})")));
                continue;
            }
        };
        match parse_agent(&text, &stem) {
            Ok(mut d) => {
                d.source = AgentSource::User(path);
                c.add(d);
            }
            Err(e) => c.problems.push(refused(&e)),
        }
    }
    c
}

/// Text inside XML-like tags, its markup characters written as entities.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The chat's `agent` tool, listing the subagents with their descriptions
/// (none when there is no definition). Never deferred: it goes in every
/// tool mode, fixed with the chat's other tools.
#[must_use]
pub fn tool_spec(c: &Catalog) -> Option<ToolSpec> {
    if c.defs.is_empty() {
        return None;
    }
    let names: Vec<&str> = c.defs.iter().map(|d| d.name.as_str()).collect();
    let mut list = String::from("<available_agents>\n");
    for d in &c.defs {
        list.push_str(&format!(
            "<agent><name>{}</name><description>{}</description></agent>\n",
            escaped(&d.name),
            escaped(&super::short(&d.description, 1_024))
        ));
    }
    list.push_str("</available_agents>");
    Some(ToolSpec {
        name: AGENT_TOOL.to_owned(),
        description: format!(
            "Ask a read-only helper (a subagent) to look into something: it works on a copy of \
             the station in a context of its own, may only read (and simulate or check reach on \
             its copy), changes nothing, and answers with a short summary. Several agent calls \
             in one turn run at the same time (at most {MAX_AT_ONCE} at once). Give it a whole, \
             self-contained task: it does not see this chat.\n\n{list}"
        ),
        schema: json!({
            "type": "object",
            "properties": {
                "kind": {"type": "string", "enum": names, "description": "which subagent"},
                "task": {"type": "string", "description": "what it should find out, whole: it does not see this chat"}
            },
            "required": ["kind", "task"],
            "additionalProperties": false
        }),
        deferred: false,
    })
}

/// The tools of a subagent's own session: its definition's tools, as the
/// engine describes them, and `read_more` (a long result is cut).
#[must_use]
pub fn helper_specs(def: &AgentDef) -> Vec<ToolSpec> {
    let mut v: Vec<ToolSpec> = agent::tools()
        .iter()
        .filter(|t| {
            t["name"]
                .as_str()
                .is_some_and(|n| def.tools.iter().any(|x| x == n))
        })
        .map(|t| ToolSpec {
            name: t["name"].as_str().unwrap_or_default().to_owned(),
            description: t["description"].as_str().unwrap_or_default().to_owned(),
            schema: t["inputSchema"].clone(),
            deferred: false,
        })
        .collect();
    v.push(super::results::read_more_spec());
    v
}

/// A subagent's system prompt: what it is, its definition's instructions,
/// then how to work in a station (the same primer the assistant has).
#[must_use]
pub fn system_for(def: &AgentDef) -> String {
    format!(
        "{HELPER_INTRO} of the assistant built into OpenStation. You work on a copy of the \
         user's station in a context of your own: nothing you do changes the user's station, \
         settings or files, and you cannot ask the user anything. Use your tools to find out \
         what the task asks, then answer with a short, concrete summary of what you found \
         (lengths in mm, angles in degrees): the assistant that asked reads only your last \
         answer.\n\n{}\n\n{}",
        def.body,
        agent::PRIMER
    )
}

/// How a subagent's system prompt begins.
pub const HELPER_INTRO: &str = "You are a read-only helper (a subagent)";

/// What a subagent's answer gives the chat that asked: its text (at most
/// [`MAX_ANSWER`] characters) and that it worked on a copy, or why it did
/// not finish.
#[must_use]
pub fn tool_result(kind: &str, r: &Result<String, String>) -> ToolResult {
    match r {
        Ok(text) => ToolResult::text(format!(
            "{}\n\n(subagent {kind}: {ON_A_COPY})",
            super::short(text.trim(), MAX_ANSWER)
        )),
        Err(e) => ToolResult::error(format!(
            "the subagent {kind} did not finish: {e} (it {ON_A_COPY})"
        )),
    }
}

/// The copy of the station a subagent works on: a trial copy
/// ([`AppAutomation::trial_copy`]) without the kept previews and the clip
/// (a subagent may not `apply` or `paste`, and needs neither).
#[must_use]
pub fn station_copy(app: &AppAutomation) -> AppAutomation {
    let mut c = app.trial_copy();
    c.previews.clear();
    c.clip = None;
    c
}

// ---- One run ----------------------------------------------------------------

/// What a helper session is made of: the parent's sign-in, prices, budgets
/// and providers, the shared ledger, and where its requests are logged.
#[derive(Clone)]
pub struct HelperEnv {
    /// Where keys are kept.
    pub secrets: Arc<dyn ai_core::secrets::SecretStore>,
    /// Token commands' cache.
    pub helpers: Arc<ai_core::secrets::Helpers>,
    /// The environment sign-in reads.
    pub env: Arc<dyn ai_core::auth::Env>,
    /// The prices.
    pub prices: PriceTable,
    /// The budgets.
    pub budgets: Budgets,
    /// The providers set up (the fallback chain's).
    pub providers: Vec<Provider>,
    /// The chat's provider (a definition's model replaces its model).
    pub provider: Provider,
    /// The transport.
    pub transport: Arc<dyn Transport>,
    /// The shared ledger.
    pub ledger: SharedLedger,
    /// The chat's sent-data log (a subagent's requests are lines of it).
    pub sent: SentLog,
    /// Whom its spending is billed to: the chat that asked.
    pub bill_to: String,
    /// The providers' models lists (a model's context window; M8-2a10).
    pub models: Arc<super::models::ModelLists>,
}

impl HelperEnv {
    /// From the settings (`ai.agent.run` without a window, tests).
    #[must_use]
    pub fn from_settings(
        ai: &super::AiSettings,
        transport: Arc<dyn Transport>,
        provider: &Provider,
        bill_to: &str,
        ledger: SharedLedger,
        sent: SentLog,
    ) -> Self {
        Self {
            secrets: ai.secrets(),
            helpers: Arc::new(ai_core::secrets::Helpers::default()),
            env: ai.env(),
            prices: ai.prices(),
            budgets: ai.budgets.clone(),
            providers: ai.providers.clone(),
            provider: provider.clone(),
            transport,
            ledger,
            sent,
            bill_to: bill_to.to_owned(),
            models: Arc::clone(&ai.models),
        }
    }
}

/// One helper's run, as the brief names it: its system prompt, its tools,
/// whom it bills, the shared ledger, the Stop flag, its turns, and the
/// sent-data log its requests go to.
pub struct Helper<'a> {
    /// The system prompt ([`system_for`]).
    pub system: String,
    /// Its tools ([`helper_specs`]).
    pub tools: Vec<ToolSpec>,
    /// The chat whose budget it spends.
    pub bill_to: &'a str,
    /// The shared ledger.
    pub ledger: SharedLedger,
    /// Set: it stops between turns and between tool calls.
    pub cancel: Arc<AtomicBool>,
    /// Most turns.
    pub max_turns: usize,
    /// The chat's sent-data log.
    pub sent: SentLog,
}

/// Run a helper to its answer on `app` (a copy of the station: the caller
/// makes it with [`station_copy`]) with the settings' sign-in: what
/// `ai.agent.run` does without a window. `on_step` gets a short line per
/// tool call.
///
/// # Errors
/// Sign-in, the network, the provider, its budget reached ("budget
/// reached: …"), or the Stop flag ([`STOPPED`]).
pub fn run_helper(
    app: &mut AppAutomation,
    ai: &super::AiSettings,
    transport: Arc<dyn Transport>,
    p: &Provider,
    task: &str,
    h: Helper<'_>,
    on_step: &mut dyn FnMut(&str),
) -> Result<String, String> {
    let env = HelperEnv::from_settings(
        ai,
        transport,
        p,
        h.bill_to,
        Arc::clone(&h.ledger),
        h.sent.clone(),
    );
    run_in(app, &env, p.clone(), &h, task, on_step)
}

/// A subagent asked without a chat (`ai.agent.run` without a window): the
/// definition `kind` of the settings runs to its answer on a copy of `app`,
/// its spending billed to a fresh id `agent-<time>-<hex>` that the budgets
/// treat as a chat. The id and the answer.
///
/// # Errors
/// No such subagent, no task, or as [`run_helper`].
pub fn run_detached(
    app: &AppAutomation,
    ai: &super::AiSettings,
    transport: Arc<dyn Transport>,
    p: &Provider,
    kind: &str,
    task: &str,
    on_step: &mut dyn FnMut(&str),
) -> Result<(String, String), String> {
    let catalog = ai.agent_catalog();
    let def = catalog.find(kind).ok_or_else(|| {
        format!(
            "there is no subagent {} (ai.agent.list shows them: {})",
            kind.trim(),
            catalog.names()
        )
    })?;
    let task = task.trim();
    if task.is_empty() {
        return Err("say what the subagent should find out (task=…)".to_owned());
    }
    let id = format!(
        "agent-{}-{}",
        ai_core::usage::now(),
        mcp::random_hex().get(..6).unwrap_or("000000")
    );
    let mut copy = station_copy(app);
    let h = Helper {
        system: system_for(def),
        tools: helper_specs(def),
        bill_to: &id,
        ledger: ai.shared_ledger(),
        cancel: Arc::new(AtomicBool::new(false)),
        max_turns: def.max_turns,
        sent: SentLog::for_chat(ai.chats_dir().as_deref(), &id),
    };
    let answer = run_helper(
        &mut copy,
        ai,
        transport,
        &def.provider_for(p),
        task,
        h,
        on_step,
    )?;
    Ok((id, answer))
}

/// [`run_helper`] with its parts given (the chat's own subagents).
fn run_in(
    app: &mut AppAutomation,
    env: &HelperEnv,
    provider: Provider,
    h: &Helper<'_>,
    task: &str,
    on_step: &mut dyn FnMut(&str),
) -> Result<String, String> {
    let (tx, rx) = mpsc::channel::<()>();
    let wake: Wake = Arc::new(move || {
        let _ = tx.send(());
    });
    let allowed: Vec<String> = h
        .tools
        .iter()
        .map(|t| t.name.clone())
        .filter(|n| n != super::results::READ_MORE)
        .collect();
    let stopped = |s: &mut Session| {
        s.stop();
        Err(STOPPED.to_owned())
    };
    let mut s = Session::for_helper(env, provider, h, wake);
    if h.cancel.load(Ordering::Relaxed) {
        return Err(STOPPED.to_owned());
    }
    s.send(app, task)?;
    loop {
        if h.cancel.load(Ordering::Relaxed) {
            return stopped(&mut s);
        }
        match s.poll(false, &mut |_| {}) {
            Step::Tools(calls) => {
                for (i, tc) in calls {
                    if h.cancel.load(Ordering::Relaxed) {
                        return stopped(&mut s);
                    }
                    on_step(&step_line(&tc));
                    let r = run_tool(app, &allowed, &tc);
                    s.give(i, r);
                }
            }
            Step::Failed(e) => return Err(e),
            Step::Budget(why) => return Err(format!("budget reached: {why}")),
            Step::Finished | Step::Nothing => {
                if !s.busy() {
                    break;
                }
                let _ = rx.recv_timeout(std::time::Duration::from_millis(50));
            }
            Step::Progress => {}
        }
    }
    let answer = s
        .chat
        .transcript
        .iter()
        .rev()
        .find_map(|x| match x {
            Shown::Assistant { text, .. } if !text.trim().is_empty() => {
                Some(text.trim().to_owned())
            }
            _ => None,
        })
        .ok_or_else(|| "it gave no answer".to_owned())?;
    let paused = matches!(
        s.chat.transcript.last(),
        Some(Shown::Notice(n)) if n.starts_with("paused after")
    );
    Ok(if paused {
        format!("{answer}\n\n(it stopped after its {} turns)", h.max_turns)
    } else {
        answer
    })
}

/// A tool call as the subagent's row shows it: the tool and its arguments,
/// short.
fn step_line(tc: &mcp::ToolCall) -> String {
    let args = super::args_text(&Value::Object(tc.arguments.clone()));
    let line = if args.is_empty() {
        tc.name.clone()
    } else {
        format!("{} {args}", tc.name)
    };
    super::short(&line, 120)
}

/// Run one of a subagent's tool calls on its copy, in Plan mode.
///
/// - A call that names a file is refused: a read-only run writes no file.
/// - One of its tools runs ([`agent::call`] in Plan, without a window).
/// - A change of the station it was not given is still tried on the copy,
///   so it hears "Plan mode: not applied" and what the change would do.
/// - Anything else (a setting, the view, files, a tool that does not
///   exist) is refused in words, with nothing done.
fn run_tool(app: &mut AppAutomation, allowed: &[String], tc: &mcp::ToolCall) -> ToolResult {
    let spec = agent::spec_of(&tc.name);
    let mine = allowed.iter().any(|t| t == &tc.name);
    // The shared rule, with the arguments read as the tool layer reads them
    // (names in any case).
    if spec.is_some_and(|s| agent::args_name_files(s, &tc.arguments)) {
        return ToolResult::error(format!(
            "a read-only run cannot write files: {} was not run",
            tc.name
        ));
    }
    let changes_station = spec.is_some_and(agent::tried_on_copy);
    let may = spec.is_some_and(agent::helper_may_run) && mine;
    if !may && !changes_station {
        return ToolResult::error(format!(
            "a subagent may only read: {} is not one of its tools (they are {}); nothing was done",
            tc.name,
            allowed.join(", ")
        ));
    }
    let env = Env {
        mode: PermissionMode::Plan,
        window: false,
    };
    let ask = |q: &[mcp::Question]| {
        ToolResult::error(
            q.iter()
                .map(|x| x.message.clone())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    };
    match agent::call(app, &env, tc) {
        Next::Run { call, changes } => agent::run_live(app, &call, &changes),
        Next::Reply(ToolReply::Done(r)) => r,
        Next::Reply(ToolReply::Unknown) => {
            ToolResult::error(format!("there is no tool {}", tc.name))
        }
        Next::Reply(ToolReply::Ask(q)) | Next::AskHere { questions: q, .. } => ask(&q),
        Next::Approve(a) => ToolResult::error(format!(
            "{} needs the user's approval: a subagent applies nothing",
            a.call
        )),
        Next::Capture { .. } => {
            ToolResult::error("a subagent cannot take pictures of the window".to_owned())
        }
    }
}

// ---- A chat's subagents -----------------------------------------------------

/// News of a chat's subagents for its session.
#[derive(Debug)]
pub enum News {
    /// A tool call of the subagent shown in the transcript at `shown`.
    Step {
        /// Its transcript row.
        shown: usize,
        /// The call, short.
        line: String,
    },
    /// A subagent ended.
    Done {
        /// The round's call it answers (none: the user asked it).
        round: Option<usize>,
        /// Its transcript row.
        shown: usize,
        /// Its kind.
        kind: String,
        /// Its answer, or why it did not finish.
        result: Result<String, String>,
    },
}

enum Msg {
    Step(String),
    Done(Result<String, String>),
}

/// A subagent asked for and not started yet.
struct Waiting {
    round: Option<usize>,
    shown: usize,
    def: AgentDef,
    task: String,
    copy: Option<Box<AppAutomation>>,
}

/// A subagent running on its thread.
struct Running {
    id: u64,
    round: Option<usize>,
    shown: usize,
    kind: String,
    handle: Option<std::thread::JoinHandle<()>>,
}

/// A chat's subagents: those waiting for a place, those running, the Stop
/// flag they share.
pub struct Jobs {
    tx: mpsc::Sender<(u64, Msg)>,
    rx: mpsc::Receiver<(u64, Msg)>,
    next: u64,
    waiting: Vec<Waiting>,
    running: Vec<Running>,
    cancel: Arc<AtomicBool>,
    env: Option<HelperEnv>,
    wake: Option<Wake>,
}

impl Default for Jobs {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
            next: 0,
            waiting: Vec::new(),
            running: Vec::new(),
            cancel: Arc::new(AtomicBool::new(false)),
            env: None,
            wake: None,
        }
    }
}

impl Drop for Jobs {
    /// A chat closed (another opened, the window ends): its subagents stop
    /// at their next turn or tool call.
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Jobs {
    /// A subagent is waiting or running.
    #[must_use]
    pub fn busy(&self) -> bool {
        !self.waiting.is_empty() || !self.running.is_empty()
    }

    /// How many run now.
    #[must_use]
    pub fn running(&self) -> usize {
        self.running.len()
    }

    /// Ask for a subagent (it starts once it has its copy:
    /// [`Jobs::start`]).
    pub fn queue(&mut self, round: Option<usize>, shown: usize, def: AgentDef, task: String) {
        self.waiting.push(Waiting {
            round,
            shown,
            def,
            task,
            copy: None,
        });
    }

    /// Some subagent asked for has no copy of the station yet.
    #[must_use]
    pub fn needs_copies(&self) -> bool {
        self.waiting.iter().any(|w| w.copy.is_none())
    }

    /// Give every subagent asked for its copy of `app` as it is now, and
    /// start as many as may run.
    pub fn start(&mut self, app: &AppAutomation, env: HelperEnv, wake: Wake) {
        for w in self.waiting.iter_mut().filter(|w| w.copy.is_none()) {
            w.copy = Some(Box::new(station_copy(app)));
        }
        self.env = Some(env);
        self.wake = Some(wake);
        self.launch();
    }

    /// Start waiting subagents (with their copy) while fewer than
    /// [`MAX_AT_ONCE`] run.
    fn launch(&mut self) {
        let Some(env) = self.env.clone() else {
            return;
        };
        while self.running.len() < MAX_AT_ONCE {
            let Some(pos) = self.waiting.iter().position(|w| w.copy.is_some()) else {
                return;
            };
            let w = self.waiting.remove(pos);
            let Some(copy) = w.copy else {
                continue;
            };
            self.next += 1;
            let id = self.next;
            let tx = self.tx.clone();
            let cancel = Arc::clone(&self.cancel);
            let wake = self.wake.clone();
            let env = env.clone();
            let def = w.def.clone();
            let task = w.task;
            let spawned = std::thread::Builder::new()
                .name("openstation-subagent".to_owned())
                .spawn(move || {
                    let mut copy = copy;
                    let h = Helper {
                        system: system_for(&def),
                        tools: helper_specs(&def),
                        bill_to: &env.bill_to,
                        ledger: Arc::clone(&env.ledger),
                        cancel,
                        max_turns: def.max_turns,
                        sent: env.sent.clone(),
                    };
                    let provider = def.provider_for(&env.provider);
                    let say = |m: Msg| {
                        let _ = tx.send((id, m));
                        if let Some(w) = &wake {
                            w();
                        }
                    };
                    let r = run_in(&mut copy, &env, provider, &h, &task, &mut |line| {
                        say(Msg::Step(line.to_owned()));
                    });
                    say(Msg::Done(r));
                });
            let handle = match spawned {
                Ok(h) => Some(h),
                Err(e) => {
                    let _ = self
                        .tx
                        .send((id, Msg::Done(Err(format!("it could not start ({e})")))));
                    None
                }
            };
            // The run's log: that a subagent started and which (its name
            // between the name marks: a user's definition names it).
            log::info!(
                target: "ai",
                "assistant subagent started ({})",
                crate::diag::named(&w.def.name)
            );
            self.running.push(Running {
                id,
                round: w.round,
                shown: w.shown,
                kind: w.def.name,
                handle,
            });
        }
    }

    /// What happened since the last call (`wait`: wait a little for it when
    /// nothing has yet), and the subagents waiting for a place started.
    pub fn news(&mut self, wait: bool) -> Vec<News> {
        // Threads that ended before the messages are read: a thread sends
        // its end before it ends, so one still running after the read below
        // ended without a word. Each is joined first: `is_finished` alone
        // does not make the thread's last message visible here (on weakly
        // ordered processors), joining does.
        let mut ended: Vec<u64> = Vec::new();
        for r in &mut self.running {
            if r.handle
                .as_ref()
                .is_some_and(std::thread::JoinHandle::is_finished)
                && let Some(h) = r.handle.take()
            {
                // A panic on the thread is reported below as an end without
                // an answer.
                let _ = h.join();
                ended.push(r.id);
            }
        }
        let mut msgs = Vec::new();
        let first = if wait && !self.running.is_empty() {
            self.rx
                .recv_timeout(std::time::Duration::from_millis(100))
                .ok()
        } else {
            self.rx.try_recv().ok()
        };
        msgs.extend(first);
        while let Ok(m) = self.rx.try_recv() {
            msgs.push(m);
        }
        let mut out = Vec::new();
        for (id, msg) in msgs {
            let Some(pos) = self.running.iter().position(|r| r.id == id) else {
                continue;
            };
            match msg {
                Msg::Step(line) => out.push(News::Step {
                    shown: self.running[pos].shown,
                    line,
                }),
                Msg::Done(result) => {
                    let r = self.running.remove(pos);
                    log::info!(
                        target: "ai",
                        "assistant subagent ended ({}, {})",
                        crate::diag::named(&r.kind),
                        if result.is_ok() { "answered" } else { "did not finish" }
                    );
                    out.push(News::Done {
                        round: r.round,
                        shown: r.shown,
                        kind: r.kind,
                        result,
                    });
                }
            }
        }
        for id in ended {
            if let Some(pos) = self.running.iter().position(|r| r.id == id) {
                let r = self.running.remove(pos);
                log::warn!(
                    target: "ai",
                    "assistant subagent stopped unexpectedly ({})",
                    crate::diag::named(&r.kind)
                );
                out.push(News::Done {
                    round: r.round,
                    shown: r.shown,
                    kind: r.kind,
                    result: Err("it stopped unexpectedly".to_owned()),
                });
            }
        }
        self.launch();
        out
    }

    /// The chat's Stop: every subagent ends (those running at their next
    /// turn or tool call, their answers no longer read). Their round's call
    /// and transcript row, to be answered "stopped".
    pub fn stop(&mut self) -> Vec<(Option<usize>, usize)> {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        let mut out: Vec<(Option<usize>, usize)> =
            self.waiting.drain(..).map(|w| (w.round, w.shown)).collect();
        out.extend(self.running.drain(..).map(|r| (r.round, r.shown)));
        if !out.is_empty() {
            log::info!(target: "ai", "assistant subagents stopped by the user");
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-agents-{test}-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A compile-time check: the station's automation moves to a
    /// subagent's thread (A-S5-1 of the brief).
    #[test]
    fn appautomation_is_send() {
        fn send<T: Send>() {}
        send::<AppAutomation>();
        send::<Box<AppAutomation>>();
        send::<HelperEnv>();
    }

    /// A compile-time check: a session can live on a thread of its own.
    #[test]
    fn session_is_send() {
        fn send<T: Send>() {}
        send::<Session>();
    }

    #[test]
    fn builtin_agents_read_and_name_only_helper_tools() {
        let c = scan(None);
        assert!(c.problems.is_empty(), "{:?}", c.problems);
        let names: Vec<&str> = c.defs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["explore", "reach-check", "rapid-draft"]);
        let may = helper_tool_names();
        for d in &c.defs {
            assert!(d.notes.is_empty(), "{}: {:?}", d.name, d.notes);
            assert!(!d.tools.is_empty(), "{}", d.name);
            for t in &d.tools {
                assert!(may.contains(t), "{}: {t}", d.name);
            }
            assert_eq!(d.source, AgentSource::BuiltIn);
            assert!(d.max_turns <= MAX_TURNS);
            // Its session's tools are its own and read_more, nothing else.
            let specs = helper_specs(d);
            assert_eq!(specs.len(), d.tools.len() + 1, "{}", d.name);
            assert!(
                specs.iter().all(
                    |s| d.tools.contains(&s.name) || s.name == super::super::results::READ_MORE
                )
            );
        }
        // The reach check runs the virtual controller on its copy.
        let reach = c.find("reach-check").unwrap();
        assert!(reach.tools.contains(&"simulate".to_owned()));
        assert!(reach.tools.contains(&"reach_check".to_owned()));
        // The tool for the chat lists every kind.
        let t = tool_spec(&c).unwrap();
        assert_eq!(t.name, AGENT_TOOL);
        assert_eq!(
            t.schema["properties"]["kind"]["enum"],
            json!(["explore", "reach-check", "rapid-draft"])
        );
        assert!(t.description.contains("<name>reach-check</name>"));
        assert!(tool_spec(&Catalog::default()).is_none());
        // Never a helper tool: view, agent, files, settings, changes.
        for never in [
            "view",
            "agent",
            "save",
            "export_program",
            "align",
            "settings_trace",
        ] {
            assert!(!may.contains(&never.to_owned()), "{never}");
        }
    }

    #[test]
    fn user_definition_with_a_changing_tool_is_refused() {
        let profile = scratch("refused");
        let dir = profile.join("agents");
        std::fs::create_dir_all(&dir).unwrap();
        let write = |name: &str, text: &str| std::fs::write(dir.join(name), text).unwrap();
        write(
            "saver.md",
            "---\nname: saver\ndescription: Saves the station.\ntools: overview, save\n---\nSave it.",
        );
        write(
            "exporter.md",
            "---\nname: exporter\ndescription: Exports.\ntools:\n  - find\n  - export.program\n---\nGo.",
        );
        write(
            "settings.md",
            "---\nname: settings\ndescription: Lines.\ntools: [view.lines]\n---\nGo.",
        );
        write(
            "bash.md",
            "---\nname: bash\ndescription: Claude Code tools.\ntools: Read, Grep, Bash\n---\nGo.",
        );
        write(
            "nested.md",
            "---\nname: nested\ndescription: Asks others.\ntools: agent\n---\nGo.",
        );
        write(
            "looker.md",
            "---\nname: looker\ndescription: Looks at targets.\ntools: overview, describe, rapid.read\nmaxTurns: 40\nmodel: claude-sonnet-5\n---\nLook.",
        );
        write("blank.md", "---\nname: blank\n---\nNo description.");
        let c = scan(Some(&dir));
        let names: Vec<&str> = c.defs.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["explore", "reach-check", "rapid-draft", "looker"]);
        let problem = |stem: &str| {
            c.problems
                .iter()
                .find(|p| p.starts_with(&format!("{stem} (yours): refused")))
                .unwrap_or_else(|| panic!("no problem row for {stem}: {:?}", c.problems))
                .clone()
        };
        assert!(problem("saver").contains("save changes the station, a setting or files"));
        assert!(problem("exporter").contains("export.program"));
        assert!(problem("settings").contains("view.lines"));
        assert!(problem("bash").contains("Read is no OpenStation tool"));
        assert!(problem("nested").contains("cannot ask subagents of its own"));
        assert!(problem("blank").contains("description is missing"));
        // The one that only reads: its tools by tool name, its turns capped
        // with a note, its model kept.
        let looker = c.find("looker").unwrap();
        assert_eq!(looker.tools, ["overview", "describe", "rapid_read"]);
        assert_eq!(looker.max_turns, MAX_TURNS);
        assert!(looker.notes.iter().any(|n| n.contains("maxTurns 40")));
        assert_eq!(looker.model.as_deref(), Some("claude-sonnet-5"));
        assert!(matches!(looker.source, AgentSource::User(_)));
        let chat = ai_core::providers::presets().remove(0).provider;
        assert_eq!(looker.provider_for(&chat).model, "claude-sonnet-5");
        // A user's definition of a built-in name takes its place, said.
        write(
            "explore.md",
            "---\nname: explore\ndescription: My explorer.\n---\nMine.",
        );
        let c = scan(Some(&dir));
        assert_eq!(c.find("explore").unwrap().description, "My explorer.");
        assert!(
            c.problems
                .iter()
                .any(|p| p == "explore (yours) shadows the subagent of the same name (built in)"),
            "{:?}",
            c.problems
        );
        // Without tools: every tool a helper may run.
        assert_eq!(c.find("explore").unwrap().tools, helper_tool_names());
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    fn trial_copy_carries_no_hooks_previews_or_simulation() {
        use crate::api::{Call, Ctx, run};
        use automation_api::AutomationHook as _;
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        app.simulate(&automation_api::SimulationRequest {
            entry: "main".to_owned(),
            timeout_s: 30.0,
        })
        .unwrap();
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        run(&mut ctx, &Call::parse("copy targets=Target_10").unwrap()).unwrap();
        run(
            &mut ctx,
            &Call::parse("preview command=\"move targets=Target_10 d=0,0,5\"").unwrap(),
        )
        .unwrap();
        assert!(app.last_sim.is_some() && app.clip.is_some() && !app.previews.is_empty());
        // A hook of the user's (M8-5b2): the copy holds none.
        app.hooks
            .replace(vec![crate::hooks::Hook {
                name: "after-run".to_owned(),
                event: crate::events::EventKind::SimulationFinished,
                run: "measure.list".to_owned(),
                when: None,
                blocks: false,
                enabled: true,
            }])
            .unwrap();
        let copy = station_copy(&app);
        assert!(copy.hooks.hooks().is_empty(), "a copy holds no hooks");
        assert!(copy.hooks.store().is_none());
        assert!(copy.last_sim.is_none(), "a copy holds no simulation");
        assert!(copy.previews.is_empty(), "a copy holds no previews");
        assert!(copy.clip.is_none(), "a copy holds no clip");
        assert!(copy.collisions.is_none());
        assert!(copy.diag.is_none() && copy.crash_reports.is_none());
        assert!(matches!(
            copy.controller,
            crate::controller_host::ControllerSlot::TrialCopy
        ));
        assert_eq!(
            crate::agent::Snapshot::take(&copy.state),
            crate::agent::Snapshot::take(&app.state)
        );
    }

    #[test]
    fn a_poisoned_ledger_is_read_and_reported_over_budget() {
        let l: SharedLedger = Arc::new(Mutex::new(Ledger::load(None)));
        let l2 = Arc::clone(&l);
        let _ = std::thread::spawn(move || {
            let _g = l2.lock().unwrap();
            panic!("a panic while holding the ledger");
        })
        .join();
        assert!(l.is_poisoned());
        // Still read (and recorded into) without a panic.
        assert!(ledger_of(&l).entries().is_empty());
        let ai = super::super::AiSettings::with_store(
            None,
            Arc::new(ai_core::secrets::MemoryStore::default()),
        );
        let p = ai_core::providers::presets().remove(0).provider;
        struct NoNet;
        impl Transport for NoNet {
            fn send(
                &self,
                _: &ai_core::http::HttpRequest,
                _: &mut dyn FnMut(&[u8]) -> bool,
                _: &AtomicBool,
            ) -> Result<ai_core::http::HttpHead, ai_core::http::HttpError> {
                Err(ai_core::http::HttpError::Io(
                    "no network in tests".to_owned(),
                ))
            }
        }
        let s = Session::new(&ai, p, Arc::new(NoNet), Arc::new(|| {})).with_shared_ledger(l);
        assert_eq!(
            s.budget_state(),
            ai_core::usage::BudgetState::Over("the usage ledger could not be read".to_owned())
        );
    }

    #[test]
    fn a_ledger_file_is_shared_while_held() {
        let dir = scratch("shared");
        let path = dir.join("ai-usage.jsonl");
        let a = shared_ledger_at(Some(path.clone()));
        let b = shared_ledger_at(Some(path.clone()));
        assert!(Arc::ptr_eq(&a, &b));
        // In memory: one of its own each time.
        assert!(!Arc::ptr_eq(
            &shared_ledger_at(None),
            &shared_ledger_at(None)
        ));
        drop((a, b));
        let c = shared_ledger_at(Some(path));
        assert!(ledger_of(&c).entries().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
