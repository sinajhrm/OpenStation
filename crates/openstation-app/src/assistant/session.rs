//! A chat going on: one model turn at a time on a worker thread, the tool
//! round in between, budgets checked before every request, compaction
//! when the context fills.
//!
//! The caller runs the tools — the window through its change and question
//! cards ([`crate::agent`] with a window), scripts and `ai.ask` at once —
//! and gives each result back with [`Session::give`]; the next turn starts
//! by itself when the last one is in. The window polls without waiting
//! ([`Session::poll`] with `block = false`, the worker waking it when news
//! arrives), scripts wait.

use super::{Chat, Shown, apply_summary, record, should_compact, summary_request, window};
use crate::settings::PermissionMode;
use ai_core::chat::{Event, Message, Part, Role, Turn};
use ai_core::client::TurnError;
use ai_core::http::Transport;
use ai_core::providers::Provider;
use ai_core::secrets::{Helpers, SecretStore};
use ai_core::usage::{Budget, BudgetState, Ledger, PriceTable};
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
    Done(Result<Turn, TurnError>),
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
    transport: Arc<dyn Transport>,
    secrets: &'static dyn SecretStore,
    helpers: Arc<Helpers>,
    wake: Wake,
    ledger: Ledger,
    prices: PriceTable,
    budget: Budget,
    compact_at: f64,
    chats_dir: Option<PathBuf>,
    meter: ai_core::context::Meter,
    work: Option<Work>,
    /// The open round's calls (id, tool, result) and which are in.
    results: Vec<(String, String, mcp::ToolResult)>,
    given: Vec<bool>,
    turns_left: u32,
    budget_ok: bool,
}

impl Session {
    /// A new chat with `provider`.
    #[must_use]
    pub fn new(
        ai: &super::AiSettings,
        provider: Provider,
        transport: Arc<dyn Transport>,
        wake: Wake,
    ) -> Self {
        let chat = Chat::new(&provider);
        Self::resume(ai, chat, provider, transport, wake)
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
        Self {
            chat,
            provider,
            phase: Phase::Idle,
            live: Live::default(),
            max_turns: MAX_TURNS,
            transport,
            secrets: ai.secrets(),
            helpers: Arc::new(Helpers::default()),
            wake,
            ledger: ai.ledger(),
            prices: ai.prices(),
            budget: ai.budget,
            compact_at: ai.compact_share(),
            chats_dir: ai.chats_dir(),
            meter: ai_core::context::Meter::default(),
            work: None,
            results: Vec::new(),
            given: Vec::new(),
            turns_left: MAX_TURNS,
            budget_ok: false,
        }
    }

    /// Share token commands' cache with other chats.
    #[must_use]
    pub fn with_helpers(mut self, helpers: Arc<Helpers>) -> Self {
        self.helpers = helpers;
        self
    }

    /// Answering, summarizing or running tools.
    #[must_use]
    pub fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Answering | Phase::Compacting | Phase::Tools
        )
    }

    /// The budget and the settings changed in the window.
    pub fn retune(&mut self, ai: &super::AiSettings) {
        self.budget = ai.budget;
        self.compact_at = ai.compact_share();
    }

    /// How full the context is: tokens (corrected by what the provider
    /// counted), the window, and the breakdown.
    #[must_use]
    pub fn context(&self) -> (u64, u64, ai_core::context::Breakdown) {
        let b =
            ai_core::context::breakdown(&self.chat.system, &self.chat.tools, &self.chat.history);
        (
            self.meter.tokens(b.total()),
            window(&self.provider, &self.prices),
            b,
        )
    }

    /// Where spending stands against the budget for this chat.
    #[must_use]
    pub fn budget_state(&self) -> BudgetState {
        self.budget
            .check(&self.ledger, &self.chat.id, ai_core::usage::now())
    }

    /// The user writes: `@` mentions are described, the station comes
    /// with the first message; the model's turn starts.
    ///
    /// # Errors
    /// The chat is still busy.
    pub fn send(&mut self, app: &mut crate::hook::AppAutomation, text: &str) -> Result<(), String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("write something first".to_owned());
        }
        if self.busy() {
            return Err("the assistant is still working: stop it or wait".to_owned());
        }
        let body = super::with_mentions(app, text);
        if self.chat.history.is_empty() {
            let first = super::first_message(&body, &super::overview(app));
            self.chat.history.push(first);
        } else {
            self.push_user(Part::Text(body));
        }
        if self.chat.title.is_empty() {
            self.chat.title = super::short(text, 60);
        }
        self.chat.transcript.push(Shown::User(text.to_owned()));
        self.turns_left = self.max_turns;
        if matches!(self.phase, Phase::Budget(_)) {
            self.phase = Phase::Idle;
        }
        self.next();
        Ok(())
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
        self.start_summary(focus, false);
        Ok(())
    }

    /// Stop: the answer arriving ends (what came is kept on screen), tools
    /// not run yet are answered "stopped".
    pub fn stop(&mut self) {
        if let Some(w) = self.work.take() {
            w.cancel.store(true, Ordering::Relaxed);
            self.keep_partial();
        }
        if self.phase == Phase::Tools {
            self.close_round("The user stopped this before it ran.");
        }
        self.phase = Phase::Idle;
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
        let mut progress = false;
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
                    return self.done(work, r);
                }
                Err(mpsc::TryRecvError::Empty) => {
                    return if progress {
                        Step::Progress
                    } else {
                        Step::Nothing
                    };
                }
                Err(mpsc::TryRecvError::Disconnected) => {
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
        }
    }

    /// Text that arrived before a stop, kept on screen (not in the history:
    /// the model never finished the turn).
    fn keep_partial(&mut self) {
        let text = std::mem::take(&mut self.live.text);
        let thinking = std::mem::take(&mut self.live.thinking);
        if !text.trim().is_empty() || !thinking.trim().is_empty() {
            self.chat
                .transcript
                .push(Shown::Assistant { text, thinking });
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
        if should_compact(&self.chat, win, self.compact_at) {
            self.start_summary(None, true);
        } else {
            self.start_turn();
        }
    }

    fn spawn(
        &mut self,
        job: Job,
        system: String,
        history: Vec<Message>,
        tools: Vec<ai_core::ToolSpec>,
        max_output: u32,
        effort: Option<ai_core::Effort>,
    ) {
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let estimate = ai_core::context::breakdown(&system, &tools, &history).total();
        let p = self.provider.clone();
        let transport = Arc::clone(&self.transport);
        let secrets = self.secrets;
        let helpers = Arc::clone(&self.helpers);
        let wake = Arc::clone(&self.wake);
        let stop = Arc::clone(&cancel);
        let spawned = std::thread::Builder::new()
            .name("openstation-assistant".to_owned())
            .spawn(move || {
                let client = ai_core::Client {
                    transport: transport.as_ref(),
                    secrets,
                    helpers: &helpers,
                };
                let req = ai_core::ChatRequest {
                    model: &p.model,
                    system: &system,
                    messages: &history,
                    tools: &tools,
                    max_output,
                    effort,
                };
                let r = client.turn(&p, &req, &stop, &mut |e| {
                    let _ = tx.send(Msg::Event(e));
                    wake();
                });
                let _ = tx.send(Msg::Done(r));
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
        self.spawn(
            Job::Turn,
            self.chat.system.clone(),
            self.chat.history.clone(),
            self.chat.tools.clone(),
            self.provider.max_output,
            self.provider.effort,
        );
    }

    fn start_summary(&mut self, focus: Option<&str>, then_turn: bool) {
        let req = summary_request(&self.chat, focus);
        self.spawn(
            Job::Summary(then_turn),
            ai_core::context::COMPACT_SYSTEM.to_owned(),
            req,
            Vec::new(),
            8_000,
            Some(ai_core::Effort::Low),
        );
    }

    fn done(&mut self, work: Work, r: Result<Turn, TurnError>) -> Step {
        let turn = match r {
            Ok(t) => t,
            Err(TurnError::Cancelled) => {
                self.keep_partial();
                self.phase = Phase::Idle;
                self.save();
                return Step::Finished;
            }
            Err(e) => {
                self.keep_partial();
                let m = format!("{}: {e}", self.provider.id);
                self.chat.transcript.push(Shown::Notice(m.clone()));
                self.phase = Phase::Idle;
                self.live = Live::default();
                self.save();
                return Step::Failed(m);
            }
        };
        let model = turn
            .message
            .native
            .as_ref()
            .map_or_else(|| self.provider.model.clone(), |n| n.model.clone());
        let cost = record(
            &mut self.ledger,
            &self.prices,
            &self.provider,
            &self.chat.id,
            &model,
            turn.usage,
        );
        self.meter
            .calibrate(work.estimate, turn.usage.total_input());
        if let Job::Summary(then_turn) = work.job {
            self.chat.usage = self.chat.usage.plus(turn.usage);
            self.chat.cost += cost.unwrap_or(0.0);
            apply_summary(&mut self.chat, &turn.message.text());
            self.meter = ai_core::context::Meter::default();
            self.live = Live::default();
            if then_turn {
                self.start_turn();
                return Step::Progress;
            }
            self.phase = Phase::Idle;
            self.save();
            return Step::Finished;
        }
        self.live = Live::default();
        self.chat.take_turn(&turn, cost);
        let calls: Vec<(String, String, mcp::Value)> = turn
            .message
            .tool_calls()
            .map(|(i, n, v)| (i.to_owned(), n.to_owned(), v.clone()))
            .collect();
        if calls.is_empty() {
            match &turn.stop {
                ai_core::Stop::Refusal(why) => self
                    .chat
                    .transcript
                    .push(Shown::Notice(format!("the model declined ({why})"))),
                ai_core::Stop::MaxTokens => self.chat.transcript.push(Shown::Notice(
                    "the answer reached its length limit (raise max_output with ai.provider.add)"
                        .to_owned(),
                )),
                _ => {}
            }
            self.phase = Phase::Idle;
            self.save();
            return Step::Finished;
        }
        self.results = Vec::with_capacity(calls.len());
        self.given = Vec::with_capacity(calls.len());
        let mut run = Vec::new();
        for (i, (id, name, input)) in calls.into_iter().enumerate() {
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
        if run.is_empty() {
            self.finish_round();
            return Step::Progress;
        }
        Step::Tools(run)
    }

    /// Every result is in: into the chat, then the next turn (unless the
    /// assistant has gone on long enough without the user).
    fn finish_round(&mut self) {
        let results = std::mem::take(&mut self.results);
        self.given.clear();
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
            self.chat.take_results(results);
        }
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
    match crate::agent::call(app, &env, tc) {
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
        Next::Capture { .. } => mcp::ToolResult::error("the 3D view needs the OpenStation window"),
    }
}
