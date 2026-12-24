//! A chat going on: one model turn at a time on a worker thread, the tool
//! round in between, budgets checked before every request, compaction
//! when the context fills.
//!
//! Each turn runs over the provider's fallback chain
//! ([`ai_core::Client::turn_chain`], built by [`super::chain_in`] with the
//! providers over their budget left out before the worker starts). After
//! the chain moved on for an overload, a rate limit, the network or a
//! missing model, the rest of the request stays on the model that answered
//! (caches are per model: flipping back inside a tool loop pays a cold
//! cache each time); the next message tries the chat's own provider first
//! again. After a decline the whole chat stays on the model that answered
//! ([`super::Sticky`], saved with the chat) until the user goes back
//! (`ai.fallback reset=true`). Rules and sources: docs/decisions.md,
//! package M8-2a4b.
//!
//! The caller runs the tools — the window through its change and question
//! cards ([`crate::agent`] with a window), scripts and `ai.ask` at once —
//! and gives each result back with [`Session::give`]; the next turn starts
//! by itself when the last one is in. The window polls without waiting
//! ([`Session::poll`] with `block = false`, the worker waking it when news
//! arrives), scripts wait.

use super::{
    Chat, Shown, Sticky, TurnMeta, apply_summary, attempt_costs, record_turn, should_compact,
    summary_request,
};
use crate::settings::PermissionMode;
use ai_core::auth::Env;
use ai_core::chat::{Event, Message, Part, Role, Turn};
use ai_core::client::TurnError;
use ai_core::http::Transport;
use ai_core::providers::Provider;
use ai_core::secrets::{Helpers, SecretStore};
use ai_core::usage::{Budget, BudgetState, Budgets, Ledger, PriceTable};
// Subagents and the shared ledger (M8-5b1).
use super::agents::{self, SharedLedger, ledger_of};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};

/// Wakes whoever polls when the worker has news (the window repaints).
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Turns in a row without the user before the assistant stops to ask
/// (a guard against loops; the user's next message goes on).
pub const MAX_TURNS: u32 = 40;

/// The client name tool calls carry (approval cards show it).
pub const CLIENT: &str = "OpenStation assistant";

enum Msg {
    Event(Event),
    /// The turn's end (boxed: a turn is much larger than an event).
    Done(Box<Result<Turn, TurnError>>),
}

/// What the worker does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    /// A turn of the chat.
    Turn,
    /// A summary; a turn after it when `true`.
    Summary(bool),
}

struct Work {
    rx: mpsc::Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    job: Job,
    /// The request's estimate (calibrates the meter).
    estimate: u64,
    /// When the request started (the answer's time).
    started: std::time::Instant,
}

/// What the chat is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// Waiting for the user.
    Idle,
    /// The model is answering.
    Answering,
    /// The history is being summarized.
    Compacting,
    /// The last turn's tools are running or waiting for the user.
    Tools,
    /// The budget is reached: it goes on only when the user says so.
    Budget(String),
}

/// What [`Session::poll`] brings.
#[derive(Debug)]
pub enum Step {
    /// Nothing new.
    Nothing,
    /// Something to show (streamed text, a notice).
    Progress,
    /// Run these tool calls (their index, the call) and give the results.
    Tools(Vec<(usize, mcp::ToolCall)>),
    /// The chat waits for the user (answered, summarized or stopped).
    Finished,
    /// The turn failed (in the transcript too).
    Failed(String),
    /// The budget is reached ([`Phase::Budget`]).
    Budget(String),
}

/// What is arriving in the turn now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Live {
    /// Text so far.
    pub text: String,
    /// The thinking summary so far.
    pub thinking: String,
    /// Tools the model is calling.
    pub tools: Vec<String>,
    /// The last notice (retrying, a budget near).
    pub notice: Option<String>,
}

/// The user's request while its first answer is awaited: what it takes to
/// lift it out of the history again if the model declines it.
struct Asked {
    /// The words as the user wrote them.
    text: String,
    /// The history's length before the words went in.
    len: usize,
    /// The parts of the history's last message before the words went in
    /// (they join a trailing user message).
    parts: usize,
    /// Where the words are in the transcript.
    shown: usize,
    /// The chat's instructions as the model had got them before: a
    /// declined request takes the instructions it carried back out too.
    instructions_sent: String,
    /// The pictures that went with the words: a declined request gives
    /// them back too.
    pictures: Vec<Part>,
    /// The memory as the model knew it before (M8-5a2): a declined request
    /// takes the memory (or its change) it carried back out too.
    memory_sent: super::memory::Blocks,
}

/// A chat going on.
pub struct Session {
    /// The chat.
    pub chat: Chat,
    /// Its provider.
    pub provider: Provider,
    /// What it is doing.
    pub phase: Phase,
    /// What is arriving.
    pub live: Live,
    /// Turns in a row without the user, at most.
    pub max_turns: u32,
    /// The user's words that the model declined to answer, taken out of
    /// the history again: the panel moves them into the input box to be
    /// rephrased (take them with `Option::take`).
    pub declined: Option<String>,
    /// The pictures of that declined request, given back with the words
    /// (the panel attaches them again; take them with `std::mem::take`).
    pub declined_pictures: Vec<Part>,
    asked: Option<Asked>,
    /// A summary of this chat was declined: no automatic summary is tried
    /// again (the same transcript would most likely be declined again, and
    /// each try is billed) until the user sends or asks for Compact.
    summary_declined: bool,
    transport: Arc<dyn Transport>,
    secrets: Arc<dyn SecretStore>,
    helpers: Arc<Helpers>,
    env: Arc<dyn Env>,
    wake: Wake,
    /// The spending every session of the process records into and checks
    /// its budgets against (M8-5b1).
    ledger: SharedLedger,
    prices: PriceTable,
    budgets: Budgets,
    compact_at: f64,
    chats_dir: Option<PathBuf>,
    meter: ai_core::context::Meter,
    work: Option<Work>,
    /// The open round's calls (id, tool, result) and which are in.
    results: Vec<(String, String, mcp::ToolResult)>,
    given: Vec<bool>,
    turns_left: u32,
    budget_ok: bool,
    /// The rate limits each provider reported at its last answer.
    limits: BTreeMap<String, ai_core::RateLimits>,
    /// Where they are kept for `ai.usage` (none in memory).
    limits_path: Option<PathBuf>,
    /// The providers set up, as the settings had them at the last
    /// [`Session::retune`]: the fallback chain's other providers.
    providers: Vec<Provider>,
    /// The model (provider id, model) the rest of this request stays on
    /// after the fallback chain moved on for an overload, a rate limit,
    /// the network or a missing model; cleared by the next message.
    request_sticky: Option<(String, String)>,
    /// The fallback chain's switches (from, to) in the request running now.
    switches: Vec<((String, String), (String, String))>,
    /// The fallback models left out of the chain that the transcript
    /// already named in this request.
    left_said: Vec<String>,
    /// Every provider of the last request's chain took deferred tools
    /// ([`super::chain_defers`]; before the first request, the chain as
    /// set up): what [`Session::request_tools`] shows the meter.
    native: bool,
    /// The last request reached no provider of its chain: the words, and a
    /// provider on this computer to offer ([`Session::unreachable`]).
    unreachable: Option<super::Unreachable>,
    /// That request's words while it waits to go again
    /// ([`Session::retry_with`]), so that a decline then can still give
    /// them back.
    retry_asked: Option<Asked>,
    /// "Apply all in this chat": the chat's changes run without a change
    /// card in Ask mode until it ends (never saved; M8-2a7).
    apply_all: bool,
    /// The chat's sent-data log ([`super::sent_log`]).
    sent: super::sent_log::SentLog,
    /// The skills read when the session began: what `skill` and
    /// `skill_read` answer from, and what the user may use
    /// ([`Session::use_skill`]).
    skills: Arc<super::skills::Catalog>,
    /// The content of a skill the user is using, to go before the words of
    /// the next message ([`Session::use_skill`]).
    pending_skill: Option<String>,
    /// The open round's results (by call id) an extra tool answered that go
    /// to the model whole ([`super::extras::uncapped`]).
    whole: Vec<String>,
    // ---- Subagents (M8-5b1) ----
    /// Whom this session's spending is billed to and whose budget it
    /// checks: a helper's parent chat (none: the chat's own id).
    bill_to: Option<String>,
    /// A helper session (a subagent): its requests are logged as such.
    helper: bool,
    /// The subagent definitions read when the session began: what the
    /// `agent` tool offers.
    agents: Arc<agents::Catalog>,
    /// The chat's subagents.
    jobs: agents::Jobs,
    /// The providers' models lists as the settings had them at the last
    /// [`Session::retune`]: the context window of the chat's model
    /// ([`super::models::window`]; M8-2a10).
    models: Arc<super::models::ModelLists>,
    /// The model summaries go to (none: the one that serves the chat).
    summary: Option<ai_core::providers::FallbackTarget>,
    /// The summary running went to the summary model: its focus and
    /// whether a turn follows, to ask the serving model once when that
    /// request fails.
    summary_retry: Option<(Option<String>, bool)>,
    // ---- Memory (M8-5a2) ----
    /// Where the memory is (none: a helper, which has no memory).
    memory: Option<super::memory::Place>,
    /// The station the chat was about at its last message: the station
    /// scope of the memory.
    station: Option<PathBuf>,
    /// The mode the model's memory writes follow, and whether the window
    /// is there to ask the user ([`Session::set_mode`]).
    memory_mode: PermissionMode,
    in_window: bool,
    /// The open round's memory writes waiting for the user's Keep in the
    /// window: their index and the change ([`Session::take_remember`]).
    remember: Vec<(usize, super::memory::Proposal)>,
}

/// What a session is made of besides its chat (M8-5b1: a helper session is
/// made of its parent's).
struct Parts {
    secrets: Arc<dyn SecretStore>,
    helpers: Arc<Helpers>,
    env: Arc<dyn Env>,
    ledger: SharedLedger,
    prices: PriceTable,
    budgets: Budgets,
    compact_at: f64,
    chats_dir: Option<PathBuf>,
    limits_path: Option<PathBuf>,
    providers: Vec<Provider>,
    skills: Arc<super::skills::Catalog>,
    agents: Arc<agents::Catalog>,
    /// The providers' models lists and the summary model (M8-2a10).
    models: Arc<super::models::ModelLists>,
    summary: Option<ai_core::providers::FallbackTarget>,
    /// Where the memory is (M8-5a2; none for a helper).
    memory: Option<super::memory::Place>,
}

/// `text` with its first letter in upper case ("your memory" at the start
/// of a sentence).
fn upper_first(text: &str) -> String {
    let mut c = text.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The run's log: how a turn of the assistant ended, never what it said
/// (a failure's sentence between the name marks, which the diagnostics
/// bundle leaves out unless names are asked for).
fn log_turn_end(step: &Step) {
    match step {
        Step::Finished => log::info!(target: "ai", "assistant request ended"),
        Step::Failed(why) => log::warn!(
            target: "ai",
            "assistant request failed: {}",
            crate::diag::named(why)
        ),
        Step::Budget(_) => log::info!(target: "ai", "assistant request paused at its budget"),
        Step::Tools(calls) => log::debug!(
            target: "ai",
            "assistant turn asks for {} tool call(s)",
            calls.len()
        ),
        Step::Nothing | Step::Progress => {}
    }
}

impl Session {
    /// A new chat with `provider`, its tools as the settings choose for it
    /// ([`super::AiSettings::tool_mode`]).
    #[must_use]
    pub fn new(
        ai: &super::AiSettings,
        provider: Provider,
        transport: Arc<dyn Transport>,
        wake: Wake,
    ) -> Self {
        let chat = Chat::with_mode(&provider, ai.tool_mode(&provider));
        let mut s = Self::resume(ai, chat, provider, transport, wake);
        // The skill tools, in every tool mode, when a skill can be loaded
        // (fixed with the chat's other tools).
        let skill_tools = super::skills::tool_specs(&s.skills);
        s.chat.tools.extend(skill_tools);
        // The subagent tool too, in every tool mode (M8-5b1).
        if let Some(t) = agents::tool_spec(&s.agents) {
            s.chat.tools.push(t);
        }
        // The memory tools, in every tool mode (M8-5a2).
        if s.memory.is_some() {
            s.chat.tools.extend(super::memory::tool_specs());
        }
        s
    }

    /// An earlier chat, going on with `provider`.
    #[must_use]
    pub fn resume(
        ai: &super::AiSettings,
        chat: Chat,
        provider: Provider,
        transport: Arc<dyn Transport>,
        wake: Wake,
    ) -> Self {
        let parts = Parts {
            secrets: ai.secrets(),
            helpers: Arc::new(Helpers::default()),
            env: ai.env(),
            ledger: ai.shared_ledger(),
            prices: ai.prices(),
            budgets: ai.budgets.clone(),
            compact_at: ai.compact_share(),
            chats_dir: ai.chats_dir(),
            limits_path: ai.limits_path(),
            providers: ai.providers.clone(),
            skills: Arc::new(ai.skill_catalog()),
            agents: Arc::new(ai.agent_catalog()),
            models: Arc::clone(&ai.models),
            summary: ai.summary.clone(),
            memory: Some(ai.memory_place()),
        };
        let mut s = Self::from_parts(parts, chat, provider, transport, wake);
        s.memory_mode = ai.mode;
        s
    }

    /// A helper's session (a subagent, M8-5b1): `h`'s system prompt and
    /// tools, the parent's sign-in, prices, budgets and providers, the
    /// shared ledger, spending billed to the parent chat, its requests in
    /// the parent's sent-data log, never kept as a chat, no skills and no
    /// subagents of its own.
    pub(super) fn for_helper(
        env: &agents::HelperEnv,
        provider: Provider,
        h: &agents::Helper<'_>,
        wake: Wake,
    ) -> Self {
        let mut chat = Chat::with_mode(&provider, super::ToolMode::Full);
        chat.system.clone_from(&h.system);
        chat.tools.clone_from(&h.tools);
        let parts = Parts {
            secrets: Arc::clone(&env.secrets),
            helpers: Arc::clone(&env.helpers),
            env: Arc::clone(&env.env),
            ledger: Arc::clone(&h.ledger),
            prices: env.prices.clone(),
            budgets: env.budgets.clone(),
            compact_at: 0.8,
            chats_dir: None,
            limits_path: None,
            providers: env.providers.clone(),
            skills: Arc::new(super::skills::Catalog::default()),
            agents: Arc::new(agents::Catalog::default()),
            // The parent's models lists; summaries to the serving model.
            models: Arc::clone(&env.models),
            summary: None,
            // Helpers never read or write memory (M8-5a2).
            memory: None,
        };
        let mut s = Self::from_parts(parts, chat, provider, Arc::clone(&env.transport), wake);
        s.bill_to = Some(h.bill_to.to_owned());
        s.helper = true;
        s.sent = h.sent.clone();
        s.max_turns = u32::try_from(h.max_turns.max(1)).unwrap_or(u32::MAX);
        s
    }

    fn from_parts(
        p: Parts,
        chat: Chat,
        provider: Provider,
        transport: Arc<dyn Transport>,
        wake: Wake,
    ) -> Self {
        let (native, _) =
            super::chain_defers(&super::chain_in(&p.providers, &provider, &|_| true).0);
        let sent = super::sent_log::SentLog::for_chat(p.chats_dir.as_deref(), &chat.id);
        Self {
            apply_all: false,
            sent,
            native,
            chat,
            provider,
            phase: Phase::Idle,
            live: Live::default(),
            max_turns: MAX_TURNS,
            declined: None,
            declined_pictures: Vec::new(),
            asked: None,
            summary_declined: false,
            transport,
            secrets: p.secrets,
            helpers: p.helpers,
            env: p.env,
            wake,
            ledger: p.ledger,
            prices: p.prices,
            budgets: p.budgets,
            compact_at: p.compact_at,
            chats_dir: p.chats_dir,
            meter: ai_core::context::Meter::default(),
            work: None,
            results: Vec::new(),
            given: Vec::new(),
            turns_left: MAX_TURNS,
            budget_ok: false,
            limits: BTreeMap::new(),
            limits_path: p.limits_path,
            providers: p.providers,
            request_sticky: None,
            switches: Vec::new(),
            left_said: Vec::new(),
            unreachable: None,
            retry_asked: None,
            skills: p.skills,
            pending_skill: None,
            whole: Vec::new(),
            bill_to: None,
            helper: false,
            agents: p.agents,
            jobs: agents::Jobs::default(),
            models: p.models,
            summary: p.summary,
            summary_retry: None,
            memory: p.memory,
            station: None,
            memory_mode: PermissionMode::default(),
            in_window: false,
            remember: Vec::new(),
        }
    }

    // ---- Subagents (M8-5b1) -------------------------------------------------

    /// The subagent definitions this session offers (read when it began).
    #[must_use]
    pub fn agents(&self) -> &agents::Catalog {
        &self.agents
    }

    /// Subagents of this chat waiting or running.
    #[must_use]
    pub fn agents_busy(&self) -> bool {
        self.jobs.busy()
    }

    /// How many of this chat's subagents run now (at most
    /// [`agents::MAX_AT_ONCE`]; the others wait for a place).
    #[must_use]
    pub fn agents_running(&self) -> usize {
        self.jobs.running()
    }

    /// The id this session's spending is billed to and its budget checked
    /// for: the chat's own, or a helper's parent chat.
    #[must_use]
    pub fn billed(&self) -> &str {
        self.bill_to.as_deref().unwrap_or(&self.chat.id)
    }

    /// Measure against and record into this shared ledger (the window's,
    /// another chat's).
    #[must_use]
    pub fn with_shared_ledger(mut self, ledger: SharedLedger) -> Self {
        self.ledger = ledger;
        self
    }

    /// The ledger this session records into (its subagents' too).
    #[must_use]
    pub fn shared_ledger(&self) -> SharedLedger {
        Arc::clone(&self.ledger)
    }

    /// What this chat's subagents are made of.
    fn helper_env(&self) -> agents::HelperEnv {
        agents::HelperEnv {
            secrets: Arc::clone(&self.secrets),
            helpers: Arc::clone(&self.helpers),
            env: Arc::clone(&self.env),
            prices: self.prices.clone(),
            budgets: self.budgets.clone(),
            providers: self.providers.clone(),
            provider: self.provider.clone(),
            transport: Arc::clone(&self.transport),
            ledger: Arc::clone(&self.ledger),
            sent: self.sent.clone(),
            bill_to: self.billed().to_owned(),
            models: Arc::clone(&self.models),
        }
    }

    /// Start the subagents the model asked for in this round, each on a
    /// copy of `app` as it is now, on threads of their own (at most
    /// [`agents::MAX_AT_ONCE`] at once; the others wait for a place). Whoever
    /// runs a round's tools calls this when [`Step::Tools`] comes (the
    /// window, `ai.ask`); their answers come back by themselves through
    /// [`Session::poll`].
    pub fn start_agents(&mut self, app: &crate::hook::AppAutomation) {
        if self.jobs.needs_copies() {
            let env = self.helper_env();
            self.jobs.start(app, env, Arc::clone(&self.wake));
        }
    }

    /// The user asks a subagent (`ai.agent.run` in the window): it runs on
    /// a copy of `app` in the chat, its row in the transcript; its answer is
    /// shown there and never sent to the model. The chat is busy until it
    /// ends ([`Session::busy`]): a message waits, Stop ends it.
    ///
    /// # Errors
    /// No such subagent in this chat, or no task.
    pub fn run_agent(
        &mut self,
        app: &crate::hook::AppAutomation,
        kind: &str,
        task: &str,
    ) -> Result<(), String> {
        let def = self.agents.find(kind).cloned().ok_or_else(|| {
            format!(
                "there is no subagent {} (they are {})",
                kind.trim(),
                self.agents.names()
            )
        })?;
        let task = task.trim();
        if task.is_empty() {
            return Err("say what the subagent should find out (task=…)".to_owned());
        }
        let shown = self.chat.transcript.len();
        self.chat.transcript.push(Shown::Agent {
            kind: def.name.clone(),
            task: task.to_owned(),
            steps: Vec::new(),
            summary: String::new(),
            failed: false,
        });
        self.jobs.queue(None, shown, def, task.to_owned());
        self.start_agents(app);
        Ok(())
    }

    /// The model's `agent` calls of a round: each becomes the call's row
    /// in the transcript and waits for its copy ([`Session::start_agents`]).
    /// `calls`: the round's index of each, its arguments; `first_row`: the
    /// transcript row of the round's first call.
    fn queue_agents(&mut self, calls: Vec<(usize, mcp::Value)>, first_row: usize) {
        for (i, args) in calls {
            let kind = args
                .get("kind")
                .and_then(mcp::Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_owned();
            let task = args
                .get("task")
                .and_then(mcp::Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_owned();
            let row = first_row + i;
            let refused = match self.agents.find(&kind) {
                None => Some(format!(
                    "there is no subagent {kind}: the kinds are {}",
                    self.agents.names()
                )),
                Some(_) if task.is_empty() => {
                    Some("agent needs task: what the subagent should find out, whole".to_owned())
                }
                Some(_) => None,
            };
            if let Some(why) = refused {
                if let Some(slot) = self.results.get_mut(i) {
                    slot.2 = mcp::ToolResult::error(why);
                }
                if let Some(g) = self.given.get_mut(i) {
                    *g = true;
                }
                continue;
            }
            let Some(def) = self.agents.find(&kind).cloned() else {
                continue;
            };
            if let Some(slot) = self.chat.transcript.get_mut(row) {
                *slot = Shown::Agent {
                    kind: def.name.clone(),
                    task: task.clone(),
                    steps: Vec::new(),
                    summary: String::new(),
                    failed: false,
                };
            }
            self.jobs.queue(Some(i), row, def, task);
        }
    }

    /// The chat's subagents' news: their tool lines into their rows, an
    /// answer into its row and to the round's call (the next turn starts
    /// when the round's last result is in). `wait`: wait a little for news
    /// (nothing else is coming). `true` when something changed.
    fn agents_tick(&mut self, wait: bool) -> bool {
        if !self.jobs.busy() {
            return false;
        }
        let news = self.jobs.news(wait);
        if news.is_empty() {
            return false;
        }
        let mut done = false;
        for n in news {
            match n {
                agents::News::Step { shown, line } => {
                    if let Some(Shown::Agent { steps, .. }) = self.chat.transcript.get_mut(shown)
                        && steps.len() < agents::MAX_STEPS
                    {
                        steps.push(line);
                    }
                }
                agents::News::Done {
                    round,
                    shown,
                    kind,
                    result,
                } => {
                    done = true;
                    let r = agents::tool_result(&kind, &result);
                    if let Some(Shown::Agent {
                        summary, failed, ..
                    }) = self.chat.transcript.get_mut(shown)
                    {
                        *summary = match &result {
                            Ok(t) => super::short(t.trim(), agents::MAX_ANSWER),
                            Err(e) => e.clone(),
                        };
                        *failed = result.is_err();
                    }
                    if let Some(i) = round {
                        self.give(i, r);
                    }
                }
            }
        }
        // Kept once no round is open: a chat saved in the middle of a round
        // would hold calls without their results. (A row still running when
        // the chat is kept reads back as not finished: `Shown::from_json`.)
        if done && self.results.is_empty() {
            self.save();
        }
        true
    }

    /// The skills this session answers from (read when it began).
    #[must_use]
    pub fn skills(&self) -> &super::skills::Catalog {
        &self.skills
    }

    /// The user uses a skill (`ai.skill.use`, `/name` in the panel): its
    /// content (with `args` put in) goes before the words of a message that
    /// is sent now, `/name args` as the user's words. A skill loaded in this
    /// chat already is not sent again.
    ///
    /// # Errors
    /// No such skill the user may use in this chat, or the chat is busy.
    pub fn use_skill(
        &mut self,
        app: &mut crate::hook::AppAutomation,
        name: &str,
        args: Option<&str>,
    ) -> Result<(), String> {
        let name = name.trim();
        let Some(skill) = self
            .skills
            .find(name)
            .filter(|s| s.enabled && s.user_invocable)
            .cloned()
        else {
            let usable: Vec<&str> = self.skills.usable().map(|s| s.name.as_str()).collect();
            return Err(format!(
                "there is no skill {name} to use in this chat ({}; a skill added since the chat began is in new chats)",
                if usable.is_empty() {
                    "it has none".to_owned()
                } else {
                    format!("it has {}", usable.join(", "))
                }
            ));
        };
        let args = args.map(str::trim).filter(|a| !a.is_empty());
        let words = match args {
            Some(a) => format!("/{} {a}", skill.name),
            None => format!("/{}", skill.name),
        };
        if super::skills::block_of(&self.chat.history, &skill.name).is_none() {
            self.pending_skill = Some(super::skills::activation(&skill, args));
        }
        let sent = self.send(app, &words);
        if sent.is_err() {
            self.pending_skill = None;
        } else if !self.chat.skills.contains(&skill.name) {
            self.chat.skills.push(skill.name);
        }
        sent
    }

    // ---- Memory (M8-5a2) ----------------------------------------------------

    /// The mode the model's memory writes follow (the settings' mode, as a
    /// change of the station follows it) and whether the window is there:
    /// Plan proposes only, Auto writes, Ask waits for the user's Keep in the
    /// window ([`Session::take_remember`]); without the window Ask works as
    /// Plan. Settings' mode when the session began; the window sets it
    /// before each poll.
    pub fn set_mode(&mut self, mode: PermissionMode, in_window: bool) {
        self.memory_mode = mode;
        self.in_window = in_window;
    }

    /// The open round's memory writes that wait for the user's Keep (Ask in
    /// the window): each the call's index and the change. Taken once: the
    /// window shows a card for each and gives its answer with
    /// [`Session::give`].
    pub fn take_remember(&mut self) -> Vec<(usize, super::memory::Proposal)> {
        std::mem::take(&mut self.remember)
    }

    /// The station the chat was about at its last message (the station
    /// scope of its memory; none for a station never saved).
    #[must_use]
    pub fn memory_station(&self) -> Option<&std::path::Path> {
        self.station.as_deref()
    }

    /// One scope of the memory changed through the model's own write (in
    /// Auto, or the user's Keep): the model has it from the tool's result,
    /// so the next message carries no note of it.
    pub fn memory_known(&mut self, scope: super::memory::Scope) {
        let Some(place) = &self.memory else {
            return;
        };
        let now = super::memory::Blocks::of(&place.load(self.station.as_deref()));
        match scope {
            super::memory::Scope::User => self.chat.memory_sent.user = now.user,
            super::memory::Scope::Station => self.chat.memory_sent.station = now.station,
        }
    }

    /// `memory_read`: one memory whole, with numbered lines.
    fn memory_read(&self, args: &mcp::Value) -> mcp::ToolResult {
        use super::memory::Scope;
        let Some(place) = &self.memory else {
            return mcp::ToolResult::error("there is no memory in this chat");
        };
        let scope = match args
            .get("scope")
            .and_then(mcp::Value::as_str)
            .ok_or_else(|| "memory_read needs scope: user or station".to_owned())
            .and_then(Scope::parse)
        {
            Ok(s) => s,
            Err(e) => return mcp::ToolResult::error(e),
        };
        match place.read(scope, self.station.as_deref()) {
            Ok(text) if text.trim().is_empty() => mcp::ToolResult::text(format!(
                "{} is empty: nothing is remembered there yet",
                upper_first(scope.whose())
            )),
            Ok(text) => {
                let lines = super::memory::numbered(&text);
                mcp::ToolResult::text(format!(
                    "{} ({} lines):\n{}",
                    upper_first(scope.whose()),
                    lines.len(),
                    lines.join("\n")
                ))
            }
            Err(e) => mcp::ToolResult::error(e),
        }
    }

    /// `memory_write` (the round's call `index`): what it asks is checked
    /// first (a change that cannot be made is refused at once, with no card
    /// for nothing), then the mode decides; `None` when it waits for the
    /// user's Keep ([`Session::take_remember`]).
    fn memory_write(&mut self, index: usize, args: &mcp::Value) -> Option<mcp::ToolResult> {
        let Some(place) = self.memory.clone() else {
            return Some(mcp::ToolResult::error("there is no memory in this chat"));
        };
        let p = match super::memory::Proposal::from_args(args, self.station.as_deref()) {
            Ok(p) => p,
            Err(e) => return Some(mcp::ToolResult::error(e)),
        };
        if let Err(e) = place.preview(p.scope, p.station.as_deref(), &p.edit) {
            return Some(mcp::ToolResult::error(format!("not written: {e}")));
        }
        let what = p.describe();
        Some(match self.memory_mode {
            PermissionMode::Auto => match place.edit(p.scope, p.station.as_deref(), &p.edit) {
                Ok(_) => {
                    self.memory_known(p.scope);
                    mcp::ToolResult::text(format!(
                        "Written: {}. The user can change it under Memory.",
                        p.did()
                    ))
                }
                Err(e) => mcp::ToolResult::error(format!("not written: {e}")),
            },
            PermissionMode::Ask if self.in_window => {
                self.remember.push((index, p));
                return None;
            }
            PermissionMode::Ask => mcp::ToolResult::text(format!(
                "Not written: without the OpenStation window a memory is written only in Auto mode (the user decides). It would {what}."
            )),
            PermissionMode::Plan => mcp::ToolResult::text(format!(
                "Plan mode: not written (the user decides). It would {what}."
            )),
        })
    }

    /// The last request reached no provider of its chain (the network, a
    /// server down): what the panel says, and the provider on this computer
    /// it offers ([`Session::retry_with`]). Cleared by the next request.
    #[must_use]
    pub fn unreachable(&self) -> Option<&super::Unreachable> {
        self.unreachable.as_ref()
    }

    /// "Apply all in this chat" is on: the chat's changes run without a
    /// change card in Ask mode ([`super::allow::call_mode`]).
    #[must_use]
    pub fn apply_all(&self) -> bool {
        self.apply_all
    }

    /// Turn "Apply all in this chat" on or off (`ai.allow all=`); it lasts
    /// until the chat ends (a new chat, or this one opened again, asks
    /// again). `true` when it changed (the transcript says so).
    pub fn set_apply_all(&mut self, on: bool) -> bool {
        if self.apply_all == on {
            return false;
        }
        self.apply_all = on;
        self.chat.transcript.push(Shown::Notice(
            if on {
                "the assistant's changes in this chat apply without asking (files still ask)"
            } else {
                "the assistant's changes in this chat wait for your Apply again"
            }
            .to_owned(),
        ));
        true
    }

    /// The mode one of this chat's tool calls runs in: `mode` (the
    /// settings'), except a change that "Apply all in this chat" or one of
    /// the user's allow rules (`allow`) covers runs in Ask as in Auto
    /// ([`super::allow::call_mode`]).
    #[must_use]
    pub fn call_mode(
        &self,
        mode: PermissionMode,
        allow: &std::collections::BTreeSet<String>,
        tc: &mcp::ToolCall,
    ) -> PermissionMode {
        super::allow::call_mode(mode, allow, self.apply_all, tc)
    }

    /// The chat's sent-data log: one JSON line per request, the oldest
    /// first ([`super::sent_log`]).
    #[must_use]
    pub fn sent_lines(&self) -> Vec<String> {
        self.sent.lines()
    }

    /// Send the request that is waiting for an answer again, now, to
    /// `provider` (`ai.fallback use=`; the panel offers a provider on this
    /// computer after [`Session::unreachable`]): the same history in the
    /// same chat, to `model` (`ai.fallback model=`: the panel names the
    /// model it offered, which may be a fallback model of the chat's
    /// provider) or else the provider's own, and the rest of the request
    /// stays on it (the next message tries the chat's own provider first
    /// again). The provider id and model asked.
    ///
    /// # Errors
    /// The chat is busy, no request waits for an answer, or there is no
    /// such provider.
    pub fn retry_with(
        &mut self,
        provider: &str,
        model: Option<&str>,
    ) -> Result<(String, String), String> {
        if self.busy() {
            return Err("the assistant is still working: stop it or wait".to_owned());
        }
        let p = self
            .providers
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(provider.trim()))
            .ok_or_else(|| {
                format!(
                    "there is no provider {} (ai.provider.list shows them)",
                    provider.trim()
                )
            })?;
        let model = model
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .map_or_else(|| p.model.clone(), str::to_owned);
        let to = (p.id.clone(), model);
        // A request waits when the history ends with the user's side: words,
        // or the results of a round.
        if self
            .chat
            .history
            .last()
            .is_none_or(|m| m.role != Role::User)
        {
            return Err("no request of this chat waits for an answer: ask first".to_owned());
        }
        self.chat
            .transcript
            .push(Shown::Notice(format!("asking {} ({}) instead", to.1, to.0)));
        self.unreachable = None;
        self.asked = self.retry_asked.take();
        self.request_sticky = Some(to.clone());
        self.left_said.clear();
        if matches!(self.phase, Phase::Budget(_)) {
            self.phase = Phase::Idle;
        }
        log::info!(
            target: "ai",
            "assistant request sent again ({}, {})",
            to.0,
            to.1
        );
        self.next();
        Ok(to)
    }

    /// The rate limits `provider` reported at its last answer in this
    /// session.
    #[must_use]
    pub fn limits(&self, provider: &str) -> Option<&ai_core::RateLimits> {
        self.limits.get(provider)
    }

    /// Share token commands' cache with other chats.
    #[must_use]
    pub fn with_helpers(mut self, helpers: Arc<Helpers>) -> Self {
        self.helpers = helpers;
        self
    }

    /// Offer source mode's tools in this new chat when `on` (source mode is
    /// set up). A chat with the small tool set reaches them through its
    /// `command` tool, as every other command. In the deferred tool mode
    /// they are sent whole like the station tools (not found through
    /// `tool_search`), so a call of one takes the built-in assistant's own
    /// path for source mode.
    #[must_use]
    pub fn with_source_tools(mut self, on: bool) -> Self {
        if on && self.chat.tool_mode != super::ToolMode::Compact {
            for t in super::source_tool_specs() {
                if !self.chat.tools.iter().any(|x| x.name == t.name) {
                    self.chat.tools.push(t);
                }
            }
        }
        self
    }

    /// Sign in from this environment (tests give an `ai_core::auth::MapEnv`
    /// with the files and variables of a scenario).
    #[must_use]
    pub fn with_env(mut self, env: Arc<dyn Env>) -> Self {
        self.env = env;
        self
    }

    /// Answering, summarizing or running tools.
    #[must_use]
    pub fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Answering | Phase::Compacting | Phase::Tools
        ) || self.jobs.busy()
    }

    /// Spend from this ledger (tests and verification scenes give one
    /// that holds earlier turns; the session records into it).
    #[must_use]
    pub fn with_ledger(mut self, ledger: Ledger) -> Self {
        self.ledger = Arc::new(std::sync::Mutex::new(ledger));
        self
    }

    /// The spending this session measures its budgets against (shared with
    /// the process's other sessions and this chat's subagents; hold it only
    /// to read).
    pub fn ledger(&self) -> std::sync::MutexGuard<'_, Ledger> {
        ledger_of(&self.ledger)
    }

    /// The budgets and the settings changed (Preferences, `ai.budget`,
    /// `ai.fallback`): the next request measures against the new limits
    /// and runs over the provider's fallback models, with its model and
    /// effort, as set now (the rest stays as the chat began).
    pub fn retune(&mut self, ai: &super::AiSettings) {
        if self.budgets != ai.budgets {
            self.budgets.clone_from(&ai.budgets);
        }
        self.compact_at = ai.compact_share();
        if self.providers != ai.providers {
            self.providers.clone_from(&ai.providers);
        }
        if let Some(p) = ai.provider(Some(&self.provider.id))
            && p.fallbacks != self.provider.fallbacks
        {
            self.provider.fallbacks.clone_from(&p.fallbacks);
        }
        // M8-2a10: a model or an effort chosen for the chat's provider while
        // the chat is open (the panel's header, `ai.model`) takes over from
        // the next request on; the models lists and the summary model as
        // set now.
        if let Some(p) = ai.provider(Some(&self.provider.id)) {
            if p.model != self.provider.model {
                self.provider.model.clone_from(&p.model);
            }
            if p.effort != self.provider.effort {
                self.provider.effort = p.effort;
            }
        }
        if !Arc::ptr_eq(&self.models, &ai.models) {
            self.models = Arc::clone(&ai.models);
        }
        if self.summary != ai.summary {
            self.summary.clone_from(&ai.summary);
        }
    }

    /// The provider id and model the next request goes to first: the one
    /// this request stays on after a fallback, else the one the chat stays
    /// on after a decline, else the chat's own.
    #[must_use]
    pub fn serving(&self) -> (String, String) {
        self.request_sticky
            .clone()
            .or_else(|| {
                self.chat
                    .sticky
                    .as_ref()
                    .map(|s| (s.provider.clone(), s.model.clone()))
            })
            .unwrap_or_else(|| (self.provider.id.clone(), self.provider.model.clone()))
    }

    /// Back to the chat's own provider and model after a fallback
    /// (`ai.fallback reset=true`): `false` when the chat was on them.
    pub fn reset_fallback(&mut self) -> bool {
        let was = self.chat.sticky.take().is_some() | self.request_sticky.take().is_some();
        if was {
            self.chat.transcript.push(Shown::Notice(format!(
                "back to {} ({})",
                self.provider.model, self.provider.id
            )));
            self.save();
        }
        was
    }

    /// How full the context is: tokens (corrected by what the provider
    /// counted), the window, and the breakdown.
    #[must_use]
    pub fn context(&self) -> (u64, u64, ai_core::context::Breakdown) {
        let tools = self.request_tools();
        let b = ai_core::context::breakdown(&self.chat.system, &tools, &self.chat.history);
        (
            self.meter.tokens(b.total()),
            // What the provider reported counts before the price table
            // (M8-2a10).
            super::models::window(&self.provider, &self.models, &self.prices),
            b,
        )
    }

    /// The tools the chat's requests send ([`super::request_tools`]): the
    /// chat's own, unless a provider of the chain takes no deferred loading
    /// and the history called a deferred tool by its name, which then goes
    /// in full (and counts in the meter, and is no longer found on demand).
    #[must_use]
    pub fn request_tools(&self) -> std::borrow::Cow<'_, [ai_core::ToolSpec]> {
        if self.native || !self.chat.tools.iter().any(|t| t.deferred) {
            std::borrow::Cow::Borrowed(&self.chat.tools)
        } else {
            std::borrow::Cow::Owned(super::request_tools(
                &self.chat.tools,
                &self.chat.history,
                false,
            ))
        }
    }

    /// Where spending stands for this chat's next request: the limits for
    /// all providers together and those of the provider that serves it
    /// (the chat's own, or the one it stays on after a fallback), the
    /// worse of the two (its words name the scope: "anthropic today: …"
    /// when the provider's own limit decides).
    #[must_use]
    pub fn budget_state(&self) -> BudgetState {
        // A ledger a panic left locked cannot be trusted: no request goes
        // until the user says so (never a panic).
        let Ok(ledger) = self.ledger.lock() else {
            return BudgetState::Over("the usage ledger could not be read".to_owned());
        };
        self.budgets.check(
            &ledger,
            self.billed(),
            &self.serving().0,
            ai_core::usage::now(),
        )
    }

    /// The fallback chain of the next request: the provider that serves
    /// it first (see [`Session::serving`]), then the fallback models after
    /// it. A fallback whose provider is over its budget is left out (and
    /// named once per request in the transcript). After the user went on
    /// past a budget (this chat), the serving provider stays in and only a
    /// provider's own limits leave it out: the total is what the user went
    /// past.
    fn chain(&mut self) -> Vec<Provider> {
        let now = ai_core::usage::now();
        let (serving_id, serving_model) = self.serving();
        let budgets = if self.budget_ok {
            Budgets {
                total: Budget::default(),
                per_provider: self.budgets.per_provider.clone(),
            }
        } else {
            self.budgets.clone()
        };
        let (mut chain, left, gone) = {
            let ledger = ledger_of(&self.ledger);
            let (chat, ok) = (self.billed(), self.budget_ok);
            let allowed = |id: &str| {
                (ok && id.eq_ignore_ascii_case(&serving_id))
                    || !matches!(budgets.check(&ledger, chat, id, now), BudgetState::Over(_))
            };
            let (mut chain, left) = super::chain_in(&self.providers, &self.provider, &allowed);
            let mut gone = false;
            let own = chain
                .first()
                .is_some_and(|e| e.id == serving_id && e.model == serving_model);
            if !own {
                match chain.iter().position(|e| {
                    e.id.eq_ignore_ascii_case(&serving_id) && e.model == serving_model
                }) {
                    // On a fallback of the chain: it and the ones after it.
                    Some(i) => {
                        chain.drain(..i);
                    }
                    // On a model the chain does not list (the model a
                    // decline recommended, or a fallback since removed):
                    // that model on its provider, then the fallbacks.
                    None => {
                        let base = chain
                            .iter()
                            .chain(self.providers.iter())
                            .find(|e| e.id.eq_ignore_ascii_case(&serving_id))
                            .cloned();
                        match base {
                            Some(mut e) => {
                                e.model = serving_model;
                                e.fallbacks = Vec::new();
                                chain[0] = e;
                            }
                            // Its provider is gone: back to the chat's own.
                            None => gone = true,
                        }
                    }
                }
            }
            (chain, left, gone)
        };
        if gone {
            self.chat.sticky = None;
            self.request_sticky = None;
        }
        if chain.is_empty() {
            chain.push(self.provider.clone());
        }
        if !left.is_empty() && left != self.left_said {
            self.chat.transcript.push(Shown::Notice(format!(
                "left out of the fallback models: {}",
                left.join("; ")
            )));
            self.left_said = left;
        }
        chain
    }

    /// The user writes: `@` mentions are described, the station comes
    /// with the first message; the model's turn starts.
    ///
    /// # Errors
    /// The chat is still busy.
    pub fn send(&mut self, app: &mut crate::hook::AppAutomation, text: &str) -> Result<(), String> {
        self.send_with(app, text, Vec::new())
    }

    /// [`Session::send`] with pictures (each a [`Part::Image`]) going after
    /// the words, in the same user message.
    ///
    /// # Errors
    /// The chat is still busy, nothing is written, or more pictures than
    /// one message takes ([`super::pictures::MAX_PICTURES`]).
    pub fn send_with(
        &mut self,
        app: &mut crate::hook::AppAutomation,
        text: &str,
        images: Vec<Part>,
    ) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("write something first".to_owned());
        }
        if self.busy() {
            return Err("the assistant is still working: stop it or wait".to_owned());
        }
        super::pictures::check_count(images.len())?;
        // A long `@module:` text is cut as a long tool result is, when the
        // chat can read on (its tools have `read_more`).
        let reads_on = self
            .chat
            .tools
            .iter()
            .any(|t| t.name == super::results::READ_MORE);
        let stash = reads_on.then_some(&mut self.chat.stash);
        let body = super::with_mentions_kept(app, text, stash);
        // A skill the user is using goes before the words.
        let body = match self.pending_skill.take() {
            Some(skill) => format!("{skill}\n\n{body}"),
            None => body,
        };
        // Where the history stands before the words go in: a declined
        // request is lifted out again (see `take_back`).
        let asked = Asked {
            text: text.to_owned(),
            len: self.chat.history.len(),
            parts: self.chat.history.last().map_or(0, |m| m.parts.len()),
            shown: self.chat.transcript.len(),
            instructions_sent: self.chat.instructions_sent.clone(),
            pictures: images.clone(),
            memory_sent: self.chat.memory_sent.clone(),
        };
        let shown_images = images.len();
        // The memory as it is now (M8-5a2), for the station the chat is
        // about now: whole in the first message, a change since as a note
        // before the words.
        self.station = super::memory::station_of(&app.state);
        let memory = self
            .memory
            .as_ref()
            .map(|m| m.load(self.station.as_deref()));
        // The chat's instructions: in the first message, later a change as
        // a note before the words (the system prompt never changes).
        let instructions = self.chat.instructions_for_next();
        if self.chat.history.is_empty() {
            let blocks = memory
                .as_ref()
                .map(super::memory::Blocks::of)
                .unwrap_or_default();
            let first = super::first_message_with(
                instructions.as_deref(),
                &blocks.first(),
                &super::overview(app),
                &body,
            );
            self.chat.memory_sent = blocks;
            self.chat.history.push(first);
        } else {
            if let Some(note) = instructions {
                self.push_user(Part::Text(note));
            }
            if let Some(m) = &memory {
                let (note, now) = super::memory::changes(m, &self.chat.memory_sent);
                if let Some(note) = note {
                    self.push_user(Part::Text(note));
                    self.chat.memory_sent = now;
                }
            }
            self.push_user(Part::Text(body));
        }
        // The pictures after the words, in the same message.
        for picture in images {
            self.push_user(picture);
        }
        self.asked = Some(asked);
        self.declined = None;
        self.declined_pictures.clear();
        self.unreachable = None;
        self.retry_asked = None;
        self.summary_declined = false;
        // A new request tries the chat's own provider (or the one it stays
        // on after a decline) first again.
        self.request_sticky = None;
        self.left_said.clear();
        if self.chat.title.is_empty() {
            self.chat.title = super::short(text, 60);
        }
        self.chat.transcript.push(Shown::User {
            text: text.to_owned(),
            images: shown_images,
        });
        self.turns_left = self.max_turns;
        if matches!(self.phase, Phase::Budget(_)) {
            self.phase = Phase::Idle;
        }
        // The run's log: that a request started and with whom, never what
        // it says.
        log::info!(
            target: "ai",
            "assistant request started ({}, {})",
            self.provider.id,
            self.provider.model
        );
        self.next();
        Ok(())
    }

    /// The user's instructions for this chat (`ai.instructions`; empty
    /// takes them away). They go with the next message: in it when it is
    /// the chat's first, else as a note that they changed. `true` when
    /// they changed (the transcript says so, and the chat is saved).
    pub fn set_instructions(&mut self, text: &str) -> bool {
        let text = text.trim();
        if text == self.chat.instructions {
            return false;
        }
        text.clone_into(&mut self.chat.instructions);
        use crate::i18n::{WorkText as W, fill, tw};
        self.chat.transcript.push(Shown::Notice(if text.is_empty() {
            tw(W::AssistInstrNoticeCleared).to_owned()
        } else {
            fill(tw(W::AssistInstrNoticeSet), &[&super::short(text, 300)])
        }));
        self.save();
        true
    }

    /// The user goes on past the budget (this chat).
    pub fn go_on(&mut self) {
        if matches!(self.phase, Phase::Budget(_)) {
            self.budget_ok = true;
            self.phase = Phase::Idle;
            self.next();
        }
    }

    /// Summarize the history now (`focus`: what to keep in particular).
    ///
    /// # Errors
    /// Busy, or nothing to summarize yet.
    pub fn compact(&mut self, focus: Option<&str>) -> Result<(), String> {
        if self.busy() {
            return Err("the assistant is still working: stop it or wait".to_owned());
        }
        if self.chat.history.len() < 2 || !ai_core::context::can_compact(&self.chat.history) {
            return Err("there is nothing to summarize yet".to_owned());
        }
        self.summary_declined = false;
        self.start_summary(focus, false);
        Ok(())
    }

    /// Stop: the answer arriving ends (what came is kept on screen), tools
    /// not run yet are answered "stopped".
    pub fn stop(&mut self) {
        if let Some(w) = self.work.take() {
            log::info!(target: "ai", "assistant request stopped by the user");
            w.cancel.store(true, Ordering::Relaxed);
            self.keep_partial();
        }
        // The chat's subagents end too (M8-5b1); their calls are answered
        // "stopped" with the round's other calls below.
        for (_, shown) in self.jobs.stop() {
            if let Some(Shown::Agent {
                summary, failed, ..
            }) = self.chat.transcript.get_mut(shown)
            {
                agents::STOPPED.clone_into(summary);
                *failed = true;
            }
        }
        if self.phase == Phase::Tools {
            self.close_round("The user stopped this before it ran.");
        }
        // Memory writes waiting for the user's Keep are answered with the
        // round's other calls (M8-5a2).
        self.remember.clear();
        self.phase = Phase::Idle;
        self.asked = None;
        self.chat
            .transcript
            .push(Shown::Notice("stopped".to_owned()));
        self.live = Live::default();
        self.save();
    }

    /// A tool call's result (`index` from [`Step::Tools`]); the next turn
    /// starts when the last one is in.
    pub fn give(&mut self, index: usize, result: mcp::ToolResult) {
        if self.phase != Phase::Tools {
            return;
        }
        let (Some(slot), Some(given)) = (self.results.get_mut(index), self.given.get_mut(index))
        else {
            return;
        };
        if *given {
            return;
        }
        slot.2 = result;
        *given = true;
        if self.given.iter().all(|g| *g) {
            self.finish_round();
        }
    }

    /// Tool calls of the open round still waiting for their results.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.given.iter().filter(|g| !**g).count()
    }

    /// News from the worker: streamed events (to `on_event` too), then
    /// the turn's end. `block`: wait for the next news.
    pub fn poll(&mut self, block: bool, on_event: &mut dyn FnMut(&Event)) -> Step {
        // The chat's subagents first (M8-5b1): waited for a little when
        // nothing else is coming.
        let mut progress = self.agents_tick(block && self.work.is_none());
        loop {
            let Some(work) = self.work.as_ref() else {
                return match &self.phase {
                    Phase::Budget(why) => Step::Budget(why.clone()),
                    _ if progress => Step::Progress,
                    _ => Step::Nothing,
                };
            };
            let msg = if block {
                work.rx.recv().map_err(|_| mpsc::TryRecvError::Disconnected)
            } else {
                work.rx.try_recv()
            };
            match msg {
                Ok(Msg::Event(e)) => {
                    on_event(&e);
                    self.on_event(e);
                    progress = true;
                }
                Ok(Msg::Done(r)) => {
                    let Some(work) = self.work.take() else {
                        return Step::Nothing;
                    };
                    let step = self.done(work, *r);
                    log_turn_end(&step);
                    return step;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    return if progress {
                        Step::Progress
                    } else {
                        Step::Nothing
                    };
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    log::warn!(target: "ai", "assistant request stopped unexpectedly");
                    self.work = None;
                    self.phase = Phase::Idle;
                    let m = "the request stopped unexpectedly".to_owned();
                    self.chat.transcript.push(Shown::Notice(m.clone()));
                    return Step::Failed(m);
                }
            }
        }
    }

    /// Save the chat (beside the settings; not in verification runs).
    pub fn save(&self) {
        if let Some(dir) = &self.chats_dir {
            let _ = super::save_chat(dir, &self.chat);
        }
    }

    fn on_event(&mut self, e: Event) {
        match e {
            Event::Text(t) => self.live.text.push_str(&t),
            Event::Thinking(t) => self.live.thinking.push_str(&t),
            Event::ToolCall { name, .. } => self.live.tools.push(name),
            Event::Notice(n) => self.live.notice = Some(n),
            // The chain moves on: what the model that declined had written
            // leaves the live answer (it is never kept) and the transcript
            // says who is asked instead.
            Event::Fallback { from, to, reason } => {
                let partial = std::mem::take(&mut self.live.text);
                self.live.thinking.clear();
                self.live.tools.clear();
                self.chat
                    .transcript
                    .push(Shown::Notice(super::fallback_notice(
                        &from, &to, &reason, &partial,
                    )));
                self.switches.push((from, to));
            }
        }
    }

    /// Text that arrived before a stop, kept on screen (not in the history:
    /// the model never finished the turn).
    fn keep_partial(&mut self) {
        let text = std::mem::take(&mut self.live.text);
        let thinking = std::mem::take(&mut self.live.thinking);
        if !text.trim().is_empty() || !thinking.trim().is_empty() {
            self.chat.transcript.push(Shown::Assistant {
                text,
                thinking,
                meta: None,
            });
        }
    }

    /// The user's words after the last message: in it when it is the
    /// user's (results of a stopped round, a summary), else a new message.
    fn push_user(&mut self, part: Part) {
        match self.chat.history.last_mut() {
            Some(m) if m.role == Role::User => m.parts.push(part),
            _ => self.chat.history.push(Message {
                role: Role::User,
                parts: vec![part],
                native: None,
            }),
        }
    }

    /// The next request: the budget first, a summary when the context is
    /// full, else a turn.
    fn next(&mut self) {
        match self.budget_state() {
            BudgetState::Over(why) if !self.budget_ok => {
                self.chat
                    .transcript
                    .push(Shown::Notice(format!("budget reached: {why}")));
                self.phase = Phase::Budget(why);
                self.save();
                return;
            }
            BudgetState::Warn(why) => self.live.notice = Some(format!("near the budget: {why}")),
            _ => {}
        }
        let (_, win, _) = self.context();
        if !self.summary_declined && should_compact(&self.chat, win, self.compact_at) {
            self.start_summary(None, true);
        } else {
            self.start_turn();
        }
    }

    /// Start the worker: one turn over `chain` (its first entry asked with
    /// `max_output` and `effort`, each fallback with its own).
    #[allow(clippy::too_many_arguments)]
    fn spawn(
        &mut self,
        job: Job,
        chain: Vec<Provider>,
        system: String,
        history: Vec<Message>,
        tools: Vec<ai_core::ToolSpec>,
        max_output: u32,
        effort: Option<ai_core::Effort>,
    ) {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let estimate = ai_core::context::breakdown(&system, &tools, &history).total();
        self.switches.clear();
        // Every provider request of this one writes its line of the chat's
        // sent-data log first (M8-2a7).
        let request = super::sent_log::Request::new(
            self.billed(),
            match job {
                // A subagent's requests are lines of its chat's log (M8-5b1).
                _ if self.helper => "subagent",
                Job::Turn => "turn",
                Job::Summary(_) => "summary",
            },
            &chain,
            &history,
            tools.len(),
        );
        let transport: Arc<dyn Transport> = Arc::new(super::sent_log::Logged {
            inner: Arc::clone(&self.transport),
            log: self.sent.clone(),
            request,
        });
        let secrets = Arc::clone(&self.secrets);
        let helpers = Arc::clone(&self.helpers);
        let env = Arc::clone(&self.env);
        let wake = Arc::clone(&self.wake);
        let stop = Arc::clone(&cancel);
        let spawned = std::thread::Builder::new()
            .name("openstation-assistant".to_owned())
            .spawn(move || {
                let client = ai_core::Client {
                    transport: transport.as_ref(),
                    secrets: secrets.as_ref(),
                    helpers: &helpers,
                    env: env.as_ref(),
                };
                let model = chain.first().map(|p| p.model.clone()).unwrap_or_default();
                let req = ai_core::ChatRequest {
                    model: &model,
                    system: &system,
                    messages: &history,
                    tools: &tools,
                    max_output,
                    effort,
                };
                let r = client.turn_chain(&chain, &req, &stop, &mut |e| {
                    let _ = tx.send(Msg::Event(e));
                    wake();
                });
                let _ = tx.send(Msg::Done(Box::new(r)));
                wake();
            });
        if let Err(e) = spawned {
            let m = format!("the request could not start: {e}");
            self.chat.transcript.push(Shown::Notice(m));
            self.phase = Phase::Idle;
            return;
        }
        self.work = Some(Work {
            rx,
            cancel,
            job,
            estimate,
            started: std::time::Instant::now(),
        });
        self.phase = match job {
            Job::Turn => Phase::Answering,
            Job::Summary(_) => Phase::Compacting,
        };
    }

    fn start_turn(&mut self) {
        self.live = Live {
            notice: self.live.notice.take(),
            ..Live::default()
        };
        let chain = self.chain();
        let (max_output, effort) = chain
            .first()
            .map_or((self.provider.max_output, self.provider.effort), |p| {
                (p.max_output, p.effort)
            });
        // Every provider of the chain gets the same request: deferred tools
        // go as such only when all of them take them, and found tools go
        // as text when the chain mixes (docs/decisions.md, package
        // M8-2a5b).
        let (native, mixed) = super::chain_defers(&chain);
        self.native = native;
        let tools = super::request_tools(&self.chat.tools, &self.chat.history, native);
        self.spawn(
            Job::Turn,
            chain,
            self.chat.system.clone(),
            super::request_history(&self.chat.history, mixed),
            tools,
            max_output,
            effort,
        );
    }

    fn start_summary(&mut self, focus: Option<&str>, then_turn: bool) {
        self.start_summary_on(focus, then_turn, true);
    }

    /// A summary request; `with_target` false asks the serving model even
    /// when a summary model is set (its request failed, M8-2a10).
    fn start_summary_on(&mut self, focus: Option<&str>, then_turn: bool, with_target: bool) {
        // A request still waiting for its first answer is not summarized:
        // it follows the summary word for word (see `done`), so that it can
        // still be lifted out if that answer is declined.
        let req = self.without_asked(|chat| summary_request(chat, focus));
        // The summary goes to the model that serves the chat now, alone.
        let serving: Vec<Provider> = self.chain().into_iter().take(1).collect();
        let (serving, targeted) = if with_target {
            self.summary_chain(serving)
        } else {
            (serving, false)
        };
        self.summary_retry = targeted.then(|| (focus.map(str::to_owned), then_turn));
        // Low effort, unless the model's list says it takes none or not
        // that level (M8-2a10).
        let effort = serving
            .first()
            .and_then(|p| super::models::summary_effort(p, &self.models));
        self.spawn(
            Job::Summary(then_turn),
            serving,
            ai_core::context::COMPACT_SYSTEM.to_owned(),
            req,
            Vec::new(),
            8_000,
            effort,
        );
    }

    /// M8-2a10: the summary's provider: the summary model of the settings
    /// (`ai.budget summary=`) when it is set and usable (and `true`), else
    /// `serving` (the transcript says why the summary model was not used).
    fn summary_chain(&mut self, serving: Vec<Provider>) -> (Vec<Provider>, bool) {
        let (Some(target), Some(first)) = (self.summary.clone(), serving.first()) else {
            return (serving, false);
        };
        let now = ai_core::usage::now();
        // The shared ledger (M8-5b1), held only while the budgets are read;
        // the spending is billed as the session's other requests are.
        let picked = {
            let ledger = ledger_of(&self.ledger);
            let (chat, budgets) = (self.billed(), &self.budgets);
            let allowed =
                |id: &str| !matches!(budgets.check(&ledger, chat, id, now), BudgetState::Over(_));
            super::models::summary_provider(
                &target,
                &self.provider,
                first,
                &self.providers,
                &allowed,
            )
        };
        match picked {
            Ok(p) => (vec![p], true),
            Err(why) => {
                self.chat.transcript.push(Shown::Notice(why));
                (serving, false)
            }
        }
    }

    fn done(&mut self, work: Work, r: Result<Turn, TurnError>) -> Step {
        let switches = std::mem::take(&mut self.switches);
        // M8-2a10: a summary the summary model could not write is asked of
        // the serving model once (a model id no provider has, an effort the
        // model does not take); the transcript says why.
        let retry = self.summary_retry.take();
        if let (Err(e), Job::Summary(_), Some((focus, then_turn))) = (&r, work.job, retry)
            && !matches!(e, TurnError::Cancelled)
        {
            let target = self.summary.as_ref();
            let asked = target
                .and_then(|t| t.provider.clone())
                .unwrap_or_else(|| self.provider.id.clone());
            let words = super::reach::failure_words(&asked, e);
            let model = target.map(super::models::summary_text).unwrap_or_default();
            self.chat.transcript.push(Shown::Notice(format!(
                "the summary model {model} could not write the summary ({words}); the chat's own model summarizes"
            )));
            self.live = Live::default();
            self.start_summary_on(focus.as_deref(), then_turn, false);
            return Step::Progress;
        }
        let turn = match r {
            Ok(t) => t,
            Err(TurnError::Cancelled) => {
                self.keep_partial();
                self.phase = Phase::Idle;
                self.asked = None;
                self.save();
                return Step::Finished;
            }
            Err(e) => {
                self.keep_partial();
                // The error is the last provider's the chain asked.
                let last = switches
                    .last()
                    .map_or_else(|| self.serving().0, |(_, to)| to.0.clone());
                let m = super::reach::failure_words(&last, &e);
                // No provider of the chain could be reached: the words, and
                // a provider on this computer the request did not try.
                if let TurnError::Offline { host, why } = &e {
                    let mut tried = vec![self.provider.id.clone(), self.serving().0];
                    for (from, to) in &switches {
                        tried.push(from.0.clone());
                        tried.push(to.0.clone());
                    }
                    self.unreachable = Some(super::Unreachable {
                        host: host.clone(),
                        why: *why,
                        words: m.clone(),
                        local: super::reach::local_offer(&self.providers, &self.provider, &tried),
                    });
                    self.retry_asked = self.asked.take();
                }
                self.asked = None;
                self.chat.transcript.push(Shown::Notice(m.clone()));
                self.phase = Phase::Idle;
                self.live = Live::default();
                self.save();
                return Step::Failed(m);
            }
        };
        let mut turn = turn;
        self.unreachable = None;
        // A turn the client did not settle (it always does) still names
        // who answered.
        if turn.served.provider.is_empty() {
            turn.settle(&self.provider.id, &self.provider.model);
        }
        // Each attempt is billed at its own model's prices.
        let costs = attempt_costs(&self.prices, &turn);
        // Into the shared ledger, under the chat that pays (a helper's
        // parent chat).
        let cost = record_turn(
            &mut ledger_of(&self.ledger),
            &self.prices,
            self.billed(),
            &turn,
        );
        let ms = u64::try_from(work.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let meta = TurnMeta::of(&turn, cost, &costs, ms);
        self.keep_limits(&turn);
        // The meter is calibrated by the request that answered.
        self.meter
            .calibrate(work.estimate, turn.usage.total_input());
        if let Job::Summary(then_turn) = work.job {
            self.chat.usage = self.chat.usage.plus(turn.billed());
            self.chat.cost += cost.unwrap_or(0.0);
            self.live = Live::default();
            if let ai_core::Stop::Refusal { category, .. } = &turn.stop {
                // A declined summary is no summary: the history stays
                // whole, and no automatic summary is tried again until the
                // user sends or asks for Compact.
                self.summary_declined = true;
                self.chat
                    .transcript
                    .push(Shown::Notice(super::declined_summary_notice(
                        category.as_deref(),
                    )));
            } else {
                // The request waiting for its first answer (left out of the
                // summary) follows it word for word, and `asked` points at
                // its new place.
                let pending = self.asked.as_ref().map(|a| self.asked_parts(a));
                let text = turn.message.text();
                self.without_asked(|chat| apply_summary(chat, &text));
                if let Some(parts) = pending {
                    let len = self.chat.history.len();
                    let last = self.chat.history.last().map_or(0, |m| m.parts.len());
                    if let Some(asked) = self.asked.as_mut() {
                        asked.len = len;
                        asked.parts = last;
                    }
                    for p in parts {
                        self.push_user(p);
                    }
                }
                self.summary_declined = false;
                self.meter = ai_core::context::Meter::default();
            }
            if then_turn {
                self.start_turn();
                return Step::Progress;
            }
            self.phase = Phase::Idle;
            self.save();
            return Step::Finished;
        }
        self.live = Live::default();
        if let ai_core::Stop::Refusal { category, .. } = &turn.stop {
            return self.refused(&turn, category.as_deref(), cost);
        }
        if let Some((_, to)) = switches.last() {
            self.stay_on(&turn, to);
        }
        self.asked = None;
        self.chat.take_turn(&turn, Some(meta));
        let calls: Vec<(String, String, mcp::Value)> = turn
            .message
            .tool_calls()
            .map(|(i, n, v)| (i.to_owned(), n.to_owned(), v.clone()))
            .collect();
        if calls.is_empty() {
            if turn.stop == ai_core::Stop::MaxTokens {
                self.chat.transcript.push(Shown::Notice(
                    "the answer reached its length limit (raise max_output with ai.provider.add)"
                        .to_owned(),
                ));
            }
            self.phase = Phase::Idle;
            self.save();
            return Step::Finished;
        }
        self.results = Vec::with_capacity(calls.len());
        self.given = Vec::with_capacity(calls.len());
        self.whole.clear();
        self.remember.clear();
        let mut run = Vec::new();
        // The transcript row of the round's first call (`take_turn` added a
        // row per call, last), and the round's subagent calls (M8-5b1).
        let first_row = self.chat.transcript.len().saturating_sub(calls.len());
        let mut agent_calls: Vec<(usize, mcp::Value)> = Vec::new();
        for (i, (id, name, input)) in calls.into_iter().enumerate() {
            // A tool search is the assistant's own: answered here, at once,
            // from the chat's deferred tools (it changes nothing).
            if name == super::TOOL_SEARCH {
                let r = super::tool_search_result(&self.chat.tools, &input);
                self.results.push((id, name, r));
                self.given.push(true);
                continue;
            }
            // Reading on in a cut result is the assistant's own too: from
            // the chat's kept results, at once.
            if name == super::results::READ_MORE {
                let r = super::results::read_more(&mut self.chat.stash, &input);
                self.results.push((id, name, r));
                self.given.push(true);
                continue;
            }
            // The memory tools (M8-5a2), by name or through call_tool:
            // answered here from the chat's memory, before the tool layer; a
            // write in Ask in the window waits for the user's Keep.
            if let Some((extra, args)) = super::extras::memory_args(&name, &input, &self.chat) {
                let r = match args {
                    Err(e) => Some(mcp::ToolResult::error(e)),
                    Ok(a) if extra == super::extras::Extra::MemoryRead => {
                        Some(self.memory_read(&a))
                    }
                    Ok(a) => self.memory_write(i, &a),
                };
                let given = r.is_some();
                self.results
                    .push((id, name, r.unwrap_or_else(|| mcp::ToolResult::text(""))));
                self.given.push(given);
                continue;
            }
            // The assistant's extra tools (skills), by name or through
            // call_tool: answered here, at once, before the tool layer.
            if let Some((extra, r)) = super::extras::answer_now(
                &name,
                &input,
                &mut self.chat,
                &self.skills,
                &self.results,
            ) {
                if super::extras::uncapped(extra) {
                    self.whole.push(id.clone());
                }
                self.results.push((id, name, r));
                self.given.push(true);
                continue;
            }
            // A subagent (M8-5b1): it runs on a copy of the station on a
            // thread of its own; its answer comes when it ends.
            if let Some(args) = super::extras::agent_args(&name, &input, &self.chat) {
                self.results.push((id, name, mcp::ToolResult::text("")));
                self.given.push(false);
                agent_calls.push((i, args));
                continue;
            }
            match super::tool_call(&name, &input) {
                Ok(tc) => {
                    self.results.push((id, name, mcp::ToolResult::text("")));
                    self.given.push(false);
                    run.push((i, tc));
                }
                Err(e) => {
                    self.results.push((id, name, mcp::ToolResult::error(e)));
                    self.given.push(true);
                }
            }
        }
        self.phase = Phase::Tools;
        self.queue_agents(agent_calls, first_row);
        if run.is_empty() && self.given.iter().all(|g| *g) {
            self.finish_round();
            return Step::Progress;
        }
        // Possibly no engine call at all: the caller still starts the
        // round's subagents ([`Session::start_agents`]).
        Step::Tools(run)
    }

    /// The model declined. The turn is paid for (a refusal partway through
    /// is billed) and shown as a notice, and that is all: its tool calls
    /// are not run ("Don't run a tool call from a refused response. A
    /// refusal can come after a complete `tool_use` block") and it does not
    /// enter the history ("Sending the same request to the same model
    /// usually returns another refusal. So does adding turns to a
    /// conversation that still holds the declined turn."; Anthropic's
    /// refusals reference, read 2026-12-23). The same holds for every
    /// provider's refusal.
    fn refused(&mut self, turn: &Turn, category: Option<&str>, cost: Option<f64>) -> Step {
        self.chat.usage = self.chat.usage.plus(turn.billed());
        self.chat.cost += cost.unwrap_or(0.0);
        let taken_back = self.take_back();
        self.chat
            .transcript
            .push(Shown::Notice(super::declined_notice(
                category,
                &turn.message.text(),
                taken_back,
            )));
        self.phase = Phase::Idle;
        self.save();
        Step::Finished
    }

    /// The fallback chain moved on and `to` (provider id, model as asked)
    /// answered: when a model declined on the way (an attempt of the turn
    /// was refused), the chat stays on `to` until the user goes back
    /// ("keep the conversation on the model that answered", Anthropic's
    /// refusals reference, read 2026-12-23); else only the rest of this
    /// request does.
    fn stay_on(&mut self, turn: &Turn, to: &(String, String)) {
        let declined = turn
            .attempts
            .iter()
            .any(|a| a.outcome == ai_core::AttemptOutcome::Refused);
        if declined {
            self.chat.sticky = Some(Sticky {
                provider: to.0.clone(),
                model: to.1.clone(),
            });
            self.request_sticky = None;
        } else {
            self.request_sticky = Some(to.clone());
        }
    }

    /// Keep the rate limits a turn reported: for the header and, beside
    /// the settings, for `ai.usage` (a failed write only loses that file).
    fn keep_limits(&mut self, turn: &Turn) {
        let Some(l) = &turn.limits else {
            return;
        };
        let provider = if turn.served.provider.is_empty() {
            self.provider.id.clone()
        } else {
            turn.served.provider.clone()
        };
        if let Some(path) = &self.limits_path {
            let _ = super::save_limits(path, &provider, ai_core::usage::now(), l);
        }
        self.limits.insert(provider, l.clone());
    }

    /// Lift the user's declined request out of the history ("Remove the
    /// turn that was declined, rephrase it"): `true` when it was the
    /// request's first answer that was declined, so the words are with
    /// the user again ([`Session::declined`]) and left out of later
    /// summaries. In the middle of a tool loop nothing is lifted out: the
    /// history ends with tool results, and removing them would orphan
    /// their calls.
    fn take_back(&mut self) -> bool {
        let Some(asked) = self.asked.take() else {
            return false;
        };
        self.chat.history.truncate(asked.len);
        if let Some(last) = self.chat.history.last_mut() {
            last.parts.truncate(asked.parts);
        }
        self.chat.excluded.insert(asked.shown);
        self.declined = Some(asked.text);
        self.declined_pictures = asked.pictures;
        // The instructions (or their change) left with the words: they go
        // again with the next message. So does the memory (M8-5a2).
        self.chat.instructions_sent = asked.instructions_sent;
        self.chat.memory_sent = asked.memory_sent;
        true
    }

    /// `f` on the chat with the request still waiting for its first answer
    /// left out (as if excluded), when there is one, and with the chat's
    /// instructions as the model had them before that request: a summary
    /// made meanwhile keeps the instructions the model had got, while the
    /// change (or the first message's instructions) stays with the waiting
    /// request, so that a decline takes it back out whole.
    fn without_asked<R>(&mut self, f: impl FnOnce(&mut Chat) -> R) -> R {
        let (added, sent) = match &self.asked {
            Some(a) => (
                self.chat.excluded.insert(a.shown),
                Some((
                    std::mem::replace(
                        &mut self.chat.instructions_sent,
                        a.instructions_sent.clone(),
                    ),
                    // The memory likewise (M8-5a2).
                    std::mem::replace(&mut self.chat.memory_sent, a.memory_sent.clone()),
                )),
            ),
            None => (false, None),
        };
        let r = f(&mut self.chat);
        if added && let Some(a) = &self.asked {
            self.chat.excluded.remove(&a.shown);
        }
        if let Some((sent, memory)) = sent {
            self.chat.instructions_sent = sent;
            self.chat.memory_sent = memory;
        }
        r
    }

    /// The parts the waiting request added to the history: those after
    /// the recorded parts of the message it joined, and every message
    /// after that.
    fn asked_parts(&self, a: &Asked) -> Vec<Part> {
        let mut out = Vec::new();
        if let Some(m) = a.len.checked_sub(1).and_then(|i| self.chat.history.get(i)) {
            out.extend(m.parts.iter().skip(a.parts).cloned());
        }
        for m in self.chat.history.iter().skip(a.len) {
            out.extend(m.parts.iter().cloned());
        }
        out
    }

    /// Every result is in: into the chat, then the next turn (unless the
    /// assistant has gone on long enough without the user).
    fn finish_round(&mut self) {
        let results = std::mem::take(&mut self.results);
        self.given.clear();
        let results = self.capped(results);
        self.chat.take_results(results);
        self.phase = Phase::Idle;
        if self.turns_left <= 1 {
            self.chat.transcript.push(Shown::Notice(format!(
                "paused after {} turns in a row: say how to go on",
                self.max_turns
            )));
            self.save();
            return;
        }
        self.turns_left -= 1;
        self.next();
    }

    /// End an open round: results not in yet say `why`.
    fn close_round(&mut self, why: &str) {
        for (slot, given) in self.results.iter_mut().zip(self.given.iter()) {
            if !*given {
                slot.2 = mcp::ToolResult::error(why);
            }
        }
        let results = std::mem::take(&mut self.results);
        self.given.clear();
        if !results.is_empty() {
            let results = self.capped(results);
            self.chat.take_results(results);
        }
    }

    /// A round's results as they go to the model: each long one cut, its
    /// whole text kept for `read_more` ([`super::results::cap_result`]),
    /// once per result as the round ends. `read_more`'s own answers are
    /// pieces already. A chat begun before `read_more` existed does not
    /// declare it, and its results go whole as before.
    fn capped(
        &mut self,
        results: Vec<(String, String, mcp::ToolResult)>,
    ) -> Vec<(String, String, mcp::ToolResult)> {
        use super::results::{READ_MORE, cap_result};
        let whole = std::mem::take(&mut self.whole);
        if !self.chat.tools.iter().any(|t| t.name == READ_MORE) {
            return results;
        }
        results
            .into_iter()
            .map(|(id, name, r)| {
                let r = if name == READ_MORE || whole.contains(&id) {
                    r
                } else {
                    cap_result(r, &mut self.chat.stash)
                };
                (id, name, r)
            })
            .collect()
    }
}

/// Run a tool call with nobody to approve: reads at once, changes per
/// `mode` (Ask works as Plan: proposed, not made; Auto makes them), the
/// questions sent back to the model.
#[must_use]
pub fn run_tool_headless(
    app: &mut crate::hook::AppAutomation,
    mode: PermissionMode,
    tc: &mcp::ToolCall,
) -> mcp::ToolResult {
    use crate::agent::Next;
    let mode = if mode == PermissionMode::Ask {
        PermissionMode::Plan
    } else {
        mode
    };
    let env = crate::agent::Env {
        mode,
        window: false,
    };
    let ask = |q: &[mcp::Question]| {
        mcp::ToolResult::error(
            q.iter()
                .map(|x| x.message.clone())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    };
    // The built-in assistant's rules: source mode's commands too, while it
    // is set up.
    match crate::agent::assistant_call(app, &env, tc) {
        Next::Reply(mcp::ToolReply::Done(r)) => r,
        Next::Reply(mcp::ToolReply::Unknown) => {
            mcp::ToolResult::error(format!("there is no tool {}", tc.name))
        }
        Next::Reply(mcp::ToolReply::Ask(q)) => ask(&q),
        Next::Run { call, changes } => crate::agent::run_live(app, &call, &changes),
        Next::Approve(a) => mcp::ToolResult::error(format!(
            "{} needs the user's approval: nothing was done",
            a.call
        )),
        Next::AskHere { questions, .. } => ask(&questions),
        Next::Capture { view, fit } => {
            crate::render::offscreen::view_result(app, &view, fit.as_deref())
        }
    }
}
