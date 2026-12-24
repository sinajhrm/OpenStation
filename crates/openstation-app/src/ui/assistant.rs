//! The Assistant panel (M8 stage 2): a chat with the user's AI provider,
//! working in the open station.
//!
//! - The chat runs in [`crate::assistant::Session`]: each model turn on a
//!   worker thread (the panel shows the text as it arrives), the tool
//!   calls through the same tool layer and cards as AI applications
//!   ([`super::aiwin`]): reads at once, changes tried on a copy and — in
//!   Ask — waiting as a change card with Apply / Skip, questions as a
//!   question card, `view` a picture of the 3D view.
//! - Above the chat: the provider, Plan / Ask / Auto, how full the context
//!   is and what the chat cost; a full context is summarized by itself
//!   (Compact does it now), a reached budget asks before going on.
//! - Below: the input; `@name` describes a thing to the model, Enter
//!   sends, Shift+Enter starts a new line.
//! - Everything here is an engine command too (`ai.ask`, `ai.chat.new`,
//!   `ai.stop`, `ai.compact`, `ai.pin`, `ai.instructions`, `ai.mode`,
//!   `ai.chat.open`, …), shown in the Command line as the panel runs it.

use super::OpenStationApp;
use super::shell::fill;
use crate::agent::{self, Env};
use crate::api::{ApiError, Call, Outcome};
use crate::assistant::{self, Phase, Session, Shown, Step, short_tokens};
use crate::i18n::{WorkText as W, tw};
use crate::settings::PermissionMode;
use ai_core::http::Transport;
use eframe::egui;
use mcp::{ToolReply, ToolResult};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

/// Commands the window runs itself (an open chat is here). A documented
/// name stands beside its older one ([`crate::api::DOCUMENTED_NAMES`]).
pub(super) const WINDOW_COMMANDS: [&str; 20] = [
    "ai.ask",
    "ai.chat.new",
    "ai.new",
    "ai.stop",
    "ai.continue",
    "ai.pin",
    "ai.instructions",
    "ai.compact",
    "ai.chat.open",
    "ai.chat.export",
    "ai.provider.test",
    "ai.test",
    "ai.fallback",
    "ai.result",
    // M8-2a7: the open chat's Apply all, its sent-data log and context.
    "ai.allow",
    "ai.sent",
    "ai.context",
    "ai.skill.use",
    // M8-5b1: a subagent in the open chat.
    "ai.agent.run",
    // M8-2a10: a models list read on a thread of its own.
    "ai.models",
];

/// The window's commands that would reach a provider: refused while "Use
/// the assistant" is off (the network guard refuses them too, as a
/// backstop).
const REACH_PROVIDER: [&str; 5] = [
    "ai.ask",
    "ai.provider.test",
    "ai.test",
    "ai.compact",
    "ai.continue",
];

/// What the ribbon's AI tab asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AiAct {
    New,
    Compact,
    Stop,
    Chats,
    Export,
    Mode(PermissionMode),
    Providers,
    Usage,
    Mcp(bool),
    Apps,
    /// Preferences at the providers' Models sections (M8-2a10).
    Models,
}

/// The id of the input box.
const INPUT_ID: &str = "openstation_assistant_input";

/// The input box's widget id (window tests type into it).
pub(super) fn input_field() -> egui::Id {
    egui::Id::unique(INPUT_ID)
}

/// The panel's state.
#[derive(Default)]
pub(super) struct AssistUi {
    session: Option<Session>,
    /// What is typed.
    pub(super) input: String,
    /// Put the keyboard in the input next frame.
    focus: bool,
    /// The open round's tool calls waiting for the window (cards, the 3D
    /// view): their index and where the answer comes.
    waiting: Vec<(usize, Receiver<ToolReply>)>,
    /// The kept chats listed (id, title, provider, tokens).
    chats: Option<Vec<(String, String, String, u64)>>,

    /// A provider test running.
    test: Option<(String, Receiver<Result<String, String>>)>,
    /// The last test's answer per provider (`true` when it worked).
    tested: Vec<(String, String, bool)>,
    /// Preferences: the preset picked, the key being typed and for whom.
    preset: usize,
    key_for: String,
    key: String,
    /// Token commands' cache, shared by the chats.
    helpers: Arc<ai_core::secrets::Helpers>,
    /// The transport (made once; a verification scene brings its own).
    transport: Option<Arc<dyn Transport>>,
    /// Preferences scrolled to AI providers once.
    pub(super) scroll_prefs: bool,
    /// Preferences: whose budget is shown (none: all providers together).
    budget_scope: Option<String>,
    /// The spending read from disk for the budget bars while no chat is
    /// open, and when (read again every few seconds).
    prefs_ledger: Option<(std::time::Instant, ai_core::usage::Ledger)>,
    /// Preferences: the fallback model being added to each provider (by
    /// its id): on which provider (none: the same) and the model typed.
    /// One row per provider, as every provider's row is drawn each frame.
    fallback_new: std::collections::BTreeMap<String, (Option<String>, String)>,
    /// The open chat's instructions being edited in the header (none: the
    /// editor is closed).
    instructions: Option<String>,
    /// Pictures waiting to go with the next message (dropped, chosen,
    /// pasted, the 3D view); `ai.ask attached=true` sends them.
    pub(super) attach: Vec<assistant::pictures::Picture>,
    /// A picture of the 3D view on its way to [`AssistUi::attach`].
    view_wait: Option<Receiver<ToolReply>>,
    /// The answers laid out as Markdown, kept between frames.
    md: super::markdown::MdView,
    /// The tool rows shown whole (by their place in the transcript), and the
    /// chat they belong to.
    open_tools: std::collections::BTreeSet<usize>,
    tools_chat: String,
    /// Preferences: what is known about the kept keys, read off the
    /// window's thread.
    keys: KeyRows,
    /// Preferences, Sent data: the kept chats with a sent-data log (id,
    /// title, provider, tokens), read from disk when the list is asked for
    /// or read again, never on a frame by itself (M8-2a7).
    sent_chats: Option<Vec<(String, String, String, u64)>>,
    /// Preferences, AI, Skills ([`super::aiskills`]).
    pub(super) skills: super::aiskills::SkillsUi,
    /// The models lists being read, the summary model typed
    /// ([`super::aimodels`]; M8-2a10).
    pub(super) models: super::aimodels::ModelsUi,
    /// The Memory view and Preferences, AI, Memory ([`super::aimemory`];
    /// M8-5a2).
    pub(super) memory: super::aimemory::MemoryUi,
}

/// Preferences' rows of kept keys ("key kept", "no key yet"). The window
/// never asks the key store on its own thread: on macOS and Linux each read
/// starts a program (`security`, `secret-tool`) that may wait for the key
/// ring's unlock dialog, and Windows takes the same path with Credential
/// Manager. A row shows what the store remembers
/// ([`ai_core::secrets::SecretStore::peek`]) or what a check on a thread of
/// its own found ([`assistant::KeyCheck`]), and "checking the key store"
/// until then.
///
/// When the store is asked: when Preferences opens (for every provider
/// whose key the store does not already remember: a read that failed is
/// asked again then), after a key is kept or forgotten through the engine
/// ([`assistant::AiSettings::key_writes`]), and for a provider set up while
/// Preferences is open; never again on a frame by itself, so a failed read
/// is tried again only on one of those occasions (docs/decisions.md,
/// package REL-c3).
///
/// One check at a time, the start's ([`assistant::AiSettings::prime_secrets`])
/// included: while one still runs, no other starts. A check still running
/// when Preferences opens again is that opening's check; one still running
/// when a key changed is waited for, its answers not looked at, and the
/// store asked again after it.
#[derive(Default)]
pub(super) struct KeyRows {
    /// Preferences has been drawn since it last opened.
    open: bool,
    /// The key changes ([`assistant::AiSettings::key_writes`]) the checks
    /// below follow.
    writes: u64,
    /// The checks since then, oldest first.
    checks: Vec<assistant::KeyCheck>,
    /// A check started before the last key change and still running: no
    /// other starts until it ends, and its answers are not looked at.
    stale: Option<assistant::KeyCheck>,
}

/// What a row says about a kept key.
#[derive(Debug, Clone, PartialEq, Eq)]
enum KeyShown {
    Kept,
    NoKey,
    /// The store could not be read (with its reason when known).
    Unread(Option<String>),
    Checking,
    /// A key is being kept (`false`) or forgotten (`true`) in the
    /// background (REL-c3b).
    Writing(bool),
}

impl KeyRows {
    /// Each frame Preferences is drawn: start a check when one is due (see
    /// the type's text). Never waits.
    fn frame(
        &mut self,
        ai: &assistant::AiSettings,
        store: &dyn ai_core::secrets::SecretStore,
        wake: assistant::Wake,
    ) {
        let writes = ai.key_writes();
        let changed = self.writes != writes;
        if !self.open || changed {
            self.open = true;
            self.writes = writes;
            // Only the newest check can still be running (no check starts
            // while one runs): it is kept, as this opening's check or, after
            // a key change, as one to wait for.
            let running = self.checks.pop().filter(|c| !c.done());
            self.checks.clear();
            if let Some(c) = running {
                if changed {
                    self.stale = Some(c);
                } else {
                    self.checks.push(c);
                }
            }
        }
        if self.stale.as_ref().is_some_and(|c| !c.done()) {
            return;
        }
        self.stale = None;
        if self.checks.last().is_some_and(|c| !c.done()) {
            return;
        }
        let due: Vec<String> = ai
            .stored_key_names()
            .into_iter()
            .filter(|n| {
                !matches!(store.peek(n), Some(Some(_))) && !self.checks.iter().any(|c| c.covers(n))
            })
            .collect();
        if !due.is_empty() {
            self.checks.push(ai.check_keys(due, Some(wake)));
        }
    }

    /// What the row of the key kept under `name` says. Never waits.
    fn shown(&self, store: &dyn ai_core::secrets::SecretStore, name: &str) -> KeyShown {
        let peeked = store.peek(name);
        match peeked {
            Some(Some(true)) => return KeyShown::Kept,
            Some(Some(false)) => return KeyShown::NoKey,
            _ => {}
        }
        if let Some(check) = self.checks.iter().rev().find(|c| c.covers(name)) {
            return match check.answer(name) {
                Some(Ok(true)) => KeyShown::Kept,
                Some(Ok(false)) => KeyShown::NoKey,
                Some(Err(why)) => KeyShown::Unread(Some(why)),
                None => KeyShown::Checking,
            };
        }
        if peeked == Some(None) {
            KeyShown::Unread(None)
        } else {
            KeyShown::Checking
        }
    }
}

impl KeyRows {
    /// The reads of the key store still running: a key kept or forgotten
    /// waits for them, so no two key-store programs (or unlock prompts) run
    /// side by side (docs/decisions.md, package REL-c3b).
    fn running(&self) -> Vec<assistant::KeyCheck> {
        self.stale
            .iter()
            .chain(&self.checks)
            .filter(|c| !c.done())
            .cloned()
            .collect()
    }
}

/// How often Preferences read the spending again from disk while no chat
/// is open (a chat keeps its own, up to date).
const LEDGER_REFRESH: std::time::Duration = std::time::Duration::from_secs(5);

/// The day's limit of a budget with what is used of it: dollars when
/// set, else tokens.
fn day_gauge(gauges: &[ai_core::usage::Gauge]) -> Option<ai_core::usage::Gauge> {
    let day = |money: bool| {
        gauges
            .iter()
            .find(|g| g.period == ai_core::usage::Period::Day && g.money == money)
            .copied()
    };
    day(true).or_else(|| day(false))
}

/// A thin bar: the share used, coloured from 80 % (warn) and at 100 %
/// (error).
fn share_bar(ui: &mut egui::Ui, share: f64, width: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 8.0), egui::Sense::hover());
    let v = ui.visuals();
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 3.0, v.extreme_bg_color);
    let color = if share >= 1.0 {
        v.error_fg_color
    } else if share >= 0.8 {
        v.warn_fg_color
    } else {
        v.selection.bg_fill
    };
    let mut used = rect;
    used.set_width(rect.width() * share.clamp(0.0, 1.0) as f32);
    p.rect_filled(used, 3.0, color);
    resp
}

/// How many network attempts Preferences list (newest first; `net.report`
/// lists all).
const NET_ROWS: usize = 12;

/// Preferences, "Network activity this session": what the network guard
/// saw, newest first, the same rows as `net.report`.
fn network_activity(ui: &mut egui::Ui) {
    let list = netguard::attempts();
    egui::CollapsingHeader::new(tw(W::NetActivity))
        .id_salt("net_activity")
        .show(ui, |ui| {
            ui.label(egui::RichText::new(tw(W::NetActivityTip)).small().weak());
            if list.is_empty() {
                ui.label(egui::RichText::new(tw(W::NetActivityNone)).small());
            }
            for a in list.iter().rev().take(NET_ROWS) {
                let text = egui::RichText::new(a.row()).small().monospace();
                if a.allowed {
                    ui.label(text);
                } else {
                    ui.label(text.color(ui.visuals().warn_fg_color));
                }
            }
            if list.len() > NET_ROWS {
                ui.label(
                    egui::RichText::new(fill(
                        tw(W::NetActivityMore),
                        &[&(list.len() - NET_ROWS).to_string()],
                    ))
                    .small()
                    .weak(),
                );
            }
        });
}

impl OpenStationApp {
    fn assist_transport(&mut self) -> Arc<dyn Transport> {
        Arc::clone(
            self.assist
                .transport
                .get_or_insert_with(|| Arc::from(ai_core::http::system())),
        )
    }

    /// The transport the chats started from now on use (window tests give
    /// a scripted provider: no network).
    pub(super) fn set_assistant_transport(&mut self, t: Arc<dyn Transport>) {
        self.assist.transport = Some(t);
    }

    /// Preferences is not shown this frame: its next showing is an opening,
    /// which asks the key store again ([`KeyRows`]).
    pub(super) fn assistant_prefs_closed(&mut self) {
        self.assist.keys.open = false;
    }

    /// At start, with "Use the assistant" on: the kept keys are read on a
    /// thread of their own, so that a store that remembers its answers
    /// (macOS, Linux) has them before Preferences or a chat asks.
    pub(super) fn assistant_prime_keys(&mut self) {
        if self.settings.ai_enabled() {
            self.assistant_prime_keys_now();
        }
    }

    /// Read the kept keys on a thread of their own now. Preferences takes
    /// this check as its own while it runs, so opening Preferences before it
    /// ended starts no second read of the store ([`KeyRows`]).
    pub(super) fn assistant_prime_keys_now(&mut self) {
        let wake = self.assist_wake();
        // Nor while a key is kept or forgotten (Preferences reads the store
        // after it).
        if self.tasks.key_store_busy() {
            return;
        }
        let keys = &mut self.assist.keys;
        // No check starts while one runs: one still running stays.
        if keys.stale.as_ref().is_some_and(|c| !c.done())
            || keys.checks.last().is_some_and(|c| !c.done())
        {
            return;
        }
        // The window is drawn again when it ends (Preferences may show its
        // rows by then).
        keys.checks.push(self.settings.ai.prime_secrets(Some(wake)));
    }

    /// The reads of the key store still running (Preferences' and the
    /// start's): a key kept or forgotten waits for them.
    pub(super) fn assistant_key_checks_running(&self) -> Vec<assistant::KeyCheck> {
        self.assist.keys.running()
    }

    fn assist_wake(&self) -> assistant::Wake {
        let ctx = self.egui.clone();
        Arc::new(move || ctx.request_repaint())
    }

    /// A new chat with `provider` (or the default).
    fn assist_new(&mut self, provider: Option<&str>) -> Result<String, ApiError> {
        let p = self
            .settings
            .ai
            .provider(provider)
            .cloned()
            .ok_or_else(|| ApiError::new(tw(W::AssistNoProviderCmd)))?;
        self.assist_stop_quiet();
        let transport = self.assist_transport();
        let wake = self.assist_wake();
        let s = Session::new(&self.settings.ai, p.clone(), transport, wake)
            .with_helpers(Arc::clone(&self.assist.helpers))
            .with_source_tools(crate::source::set_up(&self.automation.source));
        self.assist.session = Some(s);
        self.assist.instructions = None;
        self.assist.focus = true;
        Ok(p.id)
    }

    /// Stop without a word in the Command line (a new chat, closing).
    fn assist_stop_quiet(&mut self) {
        if let Some(s) = self.assist.session.as_mut()
            && s.busy()
        {
            s.stop();
        }
        self.assist.waiting.clear();
        self.drop_cards_of(assistant::CLIENT);
    }

    /// The window's `ai.*` commands that need the open chat.
    pub(super) fn assistant_call(&mut self, call: &Call) -> Result<Outcome, ApiError> {
        let name = call.name.to_ascii_lowercase();
        // What would reach a provider waits for "Use the assistant".
        if REACH_PROVIDER.contains(&name.as_str()) && !self.settings.ai_enabled() {
            return Err(ApiError::new(tw(W::AiOff)));
        }
        match name.as_str() {
            "ai.ask" => {
                let text = call
                    .get("text")
                    .ok_or_else(|| ApiError::new("ai.ask needs text=…"))?
                    .to_owned();
                // The pictures: files named by images=, then (attached=true)
                // those attached in the panel. Nothing is sent when one of
                // them cannot be.
                let attached = call.get("attached").is_some_and(|v| {
                    matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "true" | "yes" | "on" | "1"
                    )
                });
                let mut pictures = match call.get("images") {
                    Some(list) => assistant::pictures::from_list(list).map_err(ApiError::new)?,
                    None => Vec::new(),
                };
                if attached {
                    if self.assist.attach.is_empty() {
                        return Err(ApiError::new(tw(W::AssistAttachedNone)));
                    }
                    pictures.extend(self.assist.attach.iter().cloned());
                }
                assistant::pictures::check_count(pictures.len()).map_err(ApiError::new)?;
                let want = call.get("provider").map(str::to_owned);
                let fresh = self.assist.session.as_ref().is_none_or(|s| {
                    want.as_deref()
                        .is_some_and(|w| !s.provider.id.eq_ignore_ascii_case(w))
                });
                if fresh {
                    self.assist_new(want.as_deref())?;
                }
                self.focus_dock_panel(super::dock::DockPanel::Assistant);
                let Some(s) = self.assist.session.as_mut() else {
                    return Err(ApiError::new(tw(W::AssistNoProviderCmd)));
                };
                // The limits as set now (the panel may be hidden).
                s.retune(&self.settings.ai);
                let images = pictures
                    .iter()
                    .map(assistant::pictures::Picture::part)
                    .collect();
                s.send_with(&mut self.automation, &text, images)
                    .map_err(ApiError::new)?;
                let said = fill(tw(W::AssistAsked), &[&s.provider.id]);
                if attached {
                    self.assist.attach.clear();
                }
                Ok(Outcome::say(said))
            }
            "ai.chat.new" | "ai.new" => {
                let id = self.assist_new(call.get("provider"))?;
                self.focus_dock_panel(super::dock::DockPanel::Assistant);
                Ok(Outcome::say(fill(tw(W::AssistNewChat), &[&id])))
            }
            "ai.stop" => {
                self.assist_stop_quiet();
                Ok(Outcome::say(tw(W::AssistStopped)))
            }
            "ai.continue" => {
                if let Some(s) = self.assist.session.as_mut() {
                    s.retune(&self.settings.ai);
                }
                let s = self.open_session()?;
                s.go_on();
                Ok(Outcome::say(tw(W::AssistGoingOn)))
            }
            "ai.pin" => {
                // An empty note (a tool-only answer has no text) is not
                // pinned: every later summary would carry it.
                let text = call
                    .get("text")
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .ok_or_else(|| ApiError::new("ai.pin needs text=…"))?
                    .to_owned();
                let s = self.open_session()?;
                s.chat.pins.push(text);
                s.save();
                Ok(Outcome::say(tw(W::AssistPinned)))
            }
            // text= sets the open chat's instructions (empty takes them
            // away); without it they are shown.
            "ai.instructions" => {
                let text = call.get("text").map(|t| t.trim().to_owned());
                let s = self.open_session()?;
                let Some(text) = text else {
                    let now = s.chat.instructions.clone();
                    return Ok(Outcome::say(if now.is_empty() {
                        tw(W::AssistInstrNone).to_owned()
                    } else {
                        fill(tw(W::AssistInstrAre), &[&now])
                    }));
                };
                let changed = s.set_instructions(&text);
                self.assist.instructions = None;
                Ok(Outcome::say(match (text.is_empty(), changed) {
                    (true, true) => tw(W::AssistInstrCleared).to_owned(),
                    (true, false) => tw(W::AssistInstrNone).to_owned(),
                    (false, true) => fill(tw(W::AssistInstrSet), &[&text]),
                    (false, false) => fill(tw(W::AssistInstrAre), &[&text]),
                }))
            }
            "ai.compact" => {
                let focus = call.get("focus").map(str::to_owned);
                let s = self.open_session()?;
                s.compact(focus.as_deref()).map_err(ApiError::new)?;
                Ok(Outcome::say(tw(W::AssistCompacting)))
            }
            "ai.chat.open" => {
                let id = call
                    .get("id")
                    .ok_or_else(|| ApiError::new("ai.chat.open needs id=…"))?
                    .to_owned();
                let chat = self
                    .settings
                    .ai
                    .chats_dir()
                    .map(|d| assistant::load_chats(&d))
                    .unwrap_or_default()
                    .into_iter()
                    .find(|c| c.id == id)
                    .ok_or_else(|| ApiError::new(format!("there is no chat {id}")))?;
                let p = self
                    .settings
                    .ai
                    .provider(Some(&chat.provider))
                    .or_else(|| self.settings.ai.provider(None))
                    .cloned()
                    .ok_or_else(|| ApiError::new(tw(W::AssistNoProviderCmd)))?;
                self.assist_stop_quiet();
                let transport = self.assist_transport();
                let wake = self.assist_wake();
                let title = chat.title.clone();
                self.assist.session = Some(
                    Session::resume(&self.settings.ai, chat, p, transport, wake)
                        .with_helpers(Arc::clone(&self.assist.helpers)),
                );
                self.assist.chats = None;
                self.assist.instructions = None;
                self.focus_dock_panel(super::dock::DockPanel::Assistant);
                Ok(Outcome::say(fill(tw(W::AssistOpened), &[&title])))
            }
            "ai.chat.export" => {
                let id = call
                    .get("id")
                    .ok_or_else(|| ApiError::new("ai.chat.export needs id=…"))?;
                let path = call
                    .get("path")
                    .ok_or_else(|| ApiError::new("ai.chat.export needs path=…"))?;
                match self.assist.session.as_ref().filter(|s| s.chat.id == id) {
                    Some(s) => {
                        let form = if path.to_ascii_lowercase().ends_with(".json") {
                            assistant::ChatForm::Json
                        } else {
                            assistant::ChatForm::Markdown
                        };
                        let text = assistant::chat_text(&s.chat, form);
                        std::fs::write(path, text)
                            .map_err(|e| ApiError::new(format!("{path}: {e}")))?;
                        Ok(Outcome::say(format!("chat written to {path}")))
                    }
                    None => {
                        let mut ctx = crate::api::Ctx {
                            app: &mut self.automation,
                            settings: Some(&mut self.settings),
                        };
                        // `run_call` writes this call's log lines.
                        crate::api::run_unlogged(&mut ctx, call)
                    }
                }
            }
            // reset=true takes the open chat back to its own provider; the
            // fallback models themselves are the engine's (settings), and
            // the open chat takes them at once.
            "ai.fallback" => {
                let reset = call.get("reset").is_some_and(|v| {
                    matches!(
                        v.trim().to_ascii_lowercase().as_str(),
                        "true" | "yes" | "on" | "1"
                    )
                });
                // use=<provider> sends the open chat's waiting request again
                // to that provider now (the panel offers one on this computer
                // when a provider cannot be reached), with model= the model
                // it offers (else the provider's own). It reaches a provider:
                // refused while "Use the assistant" is off.
                if let Some(to) = call.get("use").map(str::trim).filter(|t| !t.is_empty()) {
                    if reset || call.get("models").is_some() {
                        return Err(ApiError::new(
                            "use= goes alone: reset= and models= are for a second ai.fallback",
                        ));
                    }
                    if !self.settings.ai_enabled() {
                        return Err(ApiError::new(tw(W::AiOff)));
                    }
                    let to = to.to_owned();
                    let model = call
                        .get("model")
                        .map(str::trim)
                        .filter(|m| !m.is_empty())
                        .map(str::to_owned);
                    let ai = self.settings.ai.clone();
                    let s = self.open_session()?;
                    s.retune(&ai);
                    let (id, model) = s.retry_with(&to, model.as_deref()).map_err(ApiError::new)?;
                    self.focus_dock_panel(super::dock::DockPanel::Assistant);
                    return Ok(Outcome::say(fill(tw(W::AssistAskingLocal), &[&model, &id])));
                }
                if reset {
                    if call.get("models").is_some() {
                        return Err(ApiError::new(
                            "reset=true goes alone: set the fallback models in a second ai.fallback",
                        ));
                    }
                    let s = self.open_session()?;
                    let primary = format!("{} ({})", s.provider.model, s.provider.id);
                    return Ok(Outcome::say(if s.reset_fallback() {
                        fill(tw(W::AssistBackDone), &[&primary])
                    } else {
                        fill(tw(W::AssistBackAlready), &[&primary])
                    }));
                }
                let r = {
                    let mut ctx = crate::api::Ctx {
                        app: &mut self.automation,
                        settings: Some(&mut self.settings),
                    };
                    // `run_call` writes this call's log lines.
                    crate::api::run_unlogged(&mut ctx, call)
                };
                if let Some(s) = self.assist.session.as_mut() {
                    s.retune(&self.settings.ai);
                }
                r
            }
            // The open chat's kept results are written from memory (they
            // may be newer than the kept file); another chat's by the engine.
            "ai.result" => {
                let (Some(id), Some(handle), Some(path)) =
                    (call.get("id"), call.get("handle"), call.get("path"))
                else {
                    let mut ctx = crate::api::Ctx {
                        app: &mut self.automation,
                        settings: Some(&mut self.settings),
                    };
                    // `run_call` writes this call's log lines.
                    return crate::api::run_unlogged(&mut ctx, call);
                };
                match self.assist.session.as_mut().filter(|s| s.chat.id == id) {
                    Some(s) => assistant::results::write(&mut s.chat.stash, id, handle, path)
                        .map(Outcome::say)
                        .map_err(ApiError::new),
                    None => {
                        let mut ctx = crate::api::Ctx {
                            app: &mut self.automation,
                            settings: Some(&mut self.settings),
                        };
                        // `run_call` writes this call's log lines.
                        crate::api::run_unlogged(&mut ctx, call)
                    }
                }
            }
            // A skill used in the open chat (a new one when none is open):
            // its instructions go with a message sent now, as `/name`.
            "ai.skill.use" => {
                if !self.settings.ai_enabled() {
                    return Err(ApiError::new(tw(W::AiOff)));
                }
                let name = call
                    .get("name")
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .ok_or_else(|| ApiError::new("ai.skill.use needs name=…"))?
                    .to_owned();
                let args = call.get("args").map(str::to_owned);
                if self.assist.session.is_none() {
                    self.assist_new(None)?;
                }
                self.focus_dock_panel(super::dock::DockPanel::Assistant);
                let Some(s) = self.assist.session.as_mut() else {
                    return Err(ApiError::new(tw(W::AssistNoProviderCmd)));
                };
                s.retune(&self.settings.ai);
                s.use_skill(&mut self.automation, &name, args.as_deref())
                    .map_err(ApiError::new)?;
                Ok(Outcome::say(fill(
                    tw(W::AssistSkillUsed),
                    &[&name, &s.provider.id],
                )))
            }
            // A subagent in the open chat (a new one when none is
            // open): its row in the panel shows its steps and its answer
            // (M8-5b1). It works on its own thread, never this one.
            "ai.agent.run" => self.assist_agent_run(call),
            "ai.provider.test" | "ai.test" => {
                let p = self
                    .settings
                    .ai
                    .provider(call.get("provider"))
                    .cloned()
                    .ok_or_else(|| ApiError::new(tw(W::AssistNoProviderCmd)))?;
                let (tx, rx) = mpsc::channel();
                let store = self.settings.ai.secrets();
                let env = self.settings.ai.env();
                let transport = self.assist_transport();
                let helpers = Arc::clone(&self.assist.helpers);
                let wake = self.assist_wake();
                let id = p.id.clone();
                std::thread::Builder::new()
                    .name("openstation-ai-test".to_owned())
                    .spawn(move || {
                        let _ = tx.send(test_provider(
                            &p,
                            transport.as_ref(),
                            store.as_ref(),
                            &helpers,
                            env.as_ref(),
                        ));
                        wake();
                    })
                    .map_err(|e| ApiError::new(e.to_string()))?;
                self.assist.test = Some((id.clone(), rx));
                Ok(Outcome::say(fill(tw(W::AiPrefTesting), &[&id])))
            }
            // M8-2a7: the allow rules are the engine's (settings); all= is
            // the open chat's "Apply all in this chat".
            "ai.allow" => self.assistant_allow(call),
            // The open chat's sent-data log and context from memory; another
            // chat's from the kept files, by the engine.
            "ai.sent" | "ai.context" => self.assistant_sent_or_context(call),
            // M8-2a10: refresh=true reads the list in the background.
            "ai.models" => self.assistant_models_call(call),
            _ => Err(ApiError::new(format!("there is no command {name}"))),
        }
    }

    /// How many answers the panel laid out as Markdown so far.
    pub(super) fn assistant_markdown_layouts(&self) -> usize {
        self.assist.md.layouts()
    }

    /// The assistant is still at work and not waiting for the user (a
    /// verification picture waits for it).
    pub(super) fn assistant_settling(&self) -> bool {
        self.assist.session.as_ref().is_some_and(|s| {
            // Subagents still at work (M8-5b1).
            s.agents_busy()
                || match s.phase {
                    Phase::Answering | Phase::Compacting => true,
                    Phase::Tools => self.ai_cards_waiting() == 0,
                    Phase::Idle | Phase::Budget(_) => false,
                }
        })
    }

    /// The open chat's id and the handles of the results it keeps whole.
    pub(super) fn assistant_open_chat(&self) -> Option<(String, Vec<String>)> {
        self.assist
            .session
            .as_ref()
            .map(|s| (s.chat.id.clone(), s.chat.stash.handles()))
    }

    /// The Assistant panel is on the screen, in front in its dock.
    pub(super) fn assistant_shown(&self) -> bool {
        use super::dock::{DockPanel, DockSlot};
        match self.dock.slot(DockPanel::Assistant) {
            DockSlot::Hidden => false,
            DockSlot::Window => true,
            s => self.dock.active_in(s) == Some(DockPanel::Assistant),
        }
    }

    /// Ctrl+L: the Assistant shown with the keyboard in its input, or
    /// hidden when it is already in front.
    pub(super) fn toggle_assistant(&mut self) {
        use super::dock::{DockPanel, DockSlot};
        if self.assistant_shown() && self.dock.slot(DockPanel::Assistant) != DockSlot::Window {
            self.dock.set_slot(DockPanel::Assistant, DockSlot::Hidden);
            self.dock.assistant_front = false;
        } else {
            self.focus_dock_panel(DockPanel::Assistant);
            self.assist.focus = true;
        }
    }

    /// For the ribbon: a chat is open, it can be compacted, it is busy,
    /// it has messages.
    pub(super) fn assistant_state(&self) -> (bool, bool, bool, bool) {
        let has = !self.settings.ai.providers.is_empty();
        self.assist
            .session
            .as_ref()
            .map_or((has, false, false, false), |s| {
                let msgs = !s.chat.transcript.is_empty();
                (has, !s.busy() && s.chat.history.len() >= 2, s.busy(), msgs)
            })
    }

    /// The ribbon's AI tab.
    pub(super) fn ai_act(&mut self, a: AiAct) {
        match a {
            AiAct::New => self.assist_run(Call::new("ai.chat.new")),
            AiAct::Compact => self.assist_run(Call::new("ai.compact")),
            AiAct::Stop => self.assist_run(Call::new("ai.stop")),
            AiAct::Chats => {
                self.focus_dock_panel(super::dock::DockPanel::Assistant);
                self.assist.chats = Some(self.assist_list());
            }
            AiAct::Export => self.assist_export(),
            AiAct::Mode(m) => self.assist_run(Call::new("ai.mode").with("mode", m.id())),
            AiAct::Providers => {
                self.open_prefs(super::prefs::PrefsPage::Ai);
                self.assist.scroll_prefs = true;
            }
            AiAct::Usage => self.assist_run(Call::new("ai.usage")),
            AiAct::Mcp(on) => self.assist_run(Call::new("mcp.serve").with("on", on)),
            AiAct::Apps => {
                self.open_prefs(super::prefs::PrefsPage::Apps);
                self.ai.scroll_here = true;
            }
            AiAct::Models => {
                self.open_prefs(super::prefs::PrefsPage::Ai);
                self.assist.models.scroll = true;
            }
        }
    }

    /// Export the open chat as Markdown (or JSON), asking where.
    fn assist_export(&mut self) {
        let Some(s) = self.assist.session.as_ref() else {
            return;
        };
        if self.smoke != super::SmokeMode::Off {
            return;
        }
        let id = s.chat.id.clone();
        let name = format!("{}.md", safe_file_name(&s.chat.title, &id));
        let picked = rfd::FileDialog::new()
            .set_title(tw(W::BtnExportChat))
            .add_filter("Markdown", &["md"])
            .add_filter("JSON", &["json"])
            .set_file_name(&name)
            .save_file();
        if let Some(p) = picked {
            self.assist_run(
                Call::new("ai.chat.export")
                    .with("id", &id)
                    .with("path", p.to_string_lossy().as_ref()),
            );
        }
    }

    fn open_session(&mut self) -> Result<&mut Session, ApiError> {
        self.assist
            .session
            .as_mut()
            .ok_or_else(|| ApiError::new(tw(W::AssistNoChat)))
    }

    /// Each frame: news from the model, tool calls to run, answers from
    /// the cards, a provider test's answer.
    pub(super) fn assistant_tick(&mut self) {
        if let Some((id, rx)) = &self.assist.test
            && let Ok(r) = rx.try_recv()
        {
            let id = id.clone();
            let (said, ok) = match r {
                Ok(s) => (s, true),
                Err(e) => (e, false),
            };
            self.status = said.clone();
            self.assist.tested.retain(|(p, ..)| p != &id);
            self.assist.tested.push((id, said, ok));
            self.assist.test = None;
        }
        // A models list that came in (M8-2a10).
        self.assistant_models_tick();
        self.assist_view_tick();
        let mode = self.settings.ai.mode;
        let (step, declined, pictures) = match self.assist.session.as_mut() {
            Some(s) => {
                // The model's memory writes follow the mode as set now; in
                // Ask a Remember card asks the user (M8-5a2).
                s.set_mode(mode, true);
                let step = s.poll(false, &mut |_| {});
                (
                    step,
                    s.declined.take(),
                    std::mem::take(&mut s.declined_pictures),
                )
            }
            None => return,
        };
        // A declined request comes back to be rephrased: before whatever
        // was typed in the meantime, its pictures attached again.
        if let Some(words) = declined {
            give_back(&mut self.assist.input, &words);
            self.assist.focus = true;
        }
        let back: Vec<_> = pictures
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let name = fill(tw(W::AssistPictureName), &[&(i + 1).to_string()]);
                assistant::pictures::Picture::from_part(p, &name)
            })
            .collect();
        let left_out = attach_back(&mut self.assist.attach, back);
        if left_out > 0 {
            self.status = fill(
                tw(W::AssistPicturesNotBack),
                &[
                    &left_out.to_string(),
                    &assistant::pictures::MAX_PICTURES.to_string(),
                ],
            );
        }
        match step {
            Step::Tools(calls) => {
                // The round's subagents start on copies of the station as
                // it is now, on threads of their own (M8-5b1).
                if let Some(s) = self.assist.session.as_mut() {
                    s.start_agents(&self.automation);
                }
                for (i, tc) in calls {
                    // Ask, unless "Apply all in this chat" or an allow rule
                    // covers the change (M8-2a7).
                    let env = Env {
                        mode: self.assistant_call_mode(&tc),
                        window: true,
                    };
                    let (tx, rx) = mpsc::channel();
                    let next = agent::assistant_call(&mut self.automation, &env, &tc);
                    self.mcp_next(next, tx);
                    self.assist.waiting.push((i, rx));
                }
            }
            Step::Failed(e) => self.status = e,
            Step::Nothing | Step::Progress | Step::Finished | Step::Budget(_) => {}
        }
        // The round's memory writes waiting for the user: a Remember card
        // each, answered like the other cards (M8-5a2).
        let remember = self
            .assist
            .session
            .as_mut()
            .map(Session::take_remember)
            .unwrap_or_default();
        for (i, p) in remember {
            let (tx, rx) = mpsc::channel();
            self.remember_card(p, tx);
            self.assist.waiting.push((i, rx));
        }
        let mut got = Vec::new();
        self.assist.waiting.retain(|(i, rx)| match rx.try_recv() {
            Ok(r) => {
                got.push((*i, r));
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => {
                got.push((
                    *i,
                    ToolReply::Done(ToolResult::error("the window gave no answer")),
                ));
                false
            }
        });
        if got.is_empty() {
            return;
        }
        if let Some(s) = self.assist.session.as_mut() {
            for (i, r) in got {
                let result = match r {
                    ToolReply::Done(r) => r,
                    ToolReply::Ask(q) => ToolResult::error(
                        q.iter()
                            .map(|x| x.message.clone())
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ),
                    ToolReply::Unknown => ToolResult::error("there is no such tool"),
                };
                s.give(i, result);
            }
        }
    }

    /// Run an assistant command from the panel, shown in the Command line.
    fn assist_run(&mut self, call: Call) {
        self.run_calls(vec![call]);
    }

    /// The panel.
    #[allow(clippy::too_many_lines)]
    pub(super) fn assistant_panel(&mut self, ui: &mut egui::Ui) {
        if !self.settings.ai_enabled() {
            ui.add_space(6.0);
            ui.strong(tw(W::AssistOff));
            ui.add(egui::Label::new(egui::RichText::new(tw(W::AssistOffHint)).small()).wrap());
            ui.add_space(6.0);
            if super::kit::primary(ui, tw(W::AssistTurnOn), true)
                .on_hover_text(tw(W::AiEnableTip))
                .clicked()
            {
                self.assist_run(Call::new("ai.enable").with("on", true));
            }
            return;
        }
        if self.settings.ai.providers.is_empty() {
            ui.add_space(6.0);
            ui.strong(tw(W::AssistNoProvider));
            ui.add(
                egui::Label::new(egui::RichText::new(tw(W::AssistNoProviderHint)).small()).wrap(),
            );
            ui.add_space(6.0);
            if super::kit::primary(ui, tw(W::AssistSetUp), true).clicked() {
                self.open_prefs(super::prefs::PrefsPage::Ai);
                self.assist.scroll_prefs = true;
            }
            return;
        }
        if self.assist.session.is_none()
            && let Err(e) = self.assist_new(None)
        {
            ui.label(e.message);
            return;
        }
        // Limits changed elsewhere (the Command line's `ai.budget`) count
        // for the open chat at once.
        if let Some(s) = self.assist.session.as_mut() {
            s.retune(&self.settings.ai);
        }
        self.assist_header(ui);
        ui.separator();
        if self.assist.chats.is_some() {
            self.assist_chat_list(ui);
            return;
        }
        // The Memory view (M8-5a2).
        if self.assist.memory.open {
            self.memory_view(ui);
            return;
        }
        // The chat, then the input at the bottom.
        let input_h = 112.0
            + if self.assist_pins().is_empty() {
                0.0
            } else {
                24.0
            }
            + if mention_word(&self.assist.input).is_some() {
                26.0
            } else {
                0.0
            }
            // The `/` row of skills.
            + if super::aiskills::slash_matches(
                &self.assist.input,
                self.assist.session.as_ref().map(Session::skills),
            )
            .is_empty()
            {
                0.0
            } else {
                26.0
            };
        // The pictures attached, then the footer under the input (spending
        // against the budget).
        let input_h = input_h
            + 18.0
            + 24.0
            + if self.assist.attach.is_empty() {
                0.0
            } else {
                26.0
            };
        let chat_h = (ui.available_height() - input_h).max(80.0);
        let mut picked: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("assistant_chat")
            .max_height(chat_h)
            .min_scrolled_height(chat_h)
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin {
                        left: 4,
                        right: 8,
                        top: 2,
                        bottom: 2,
                    })
                    .show(ui, |ui| {
                        picked = self.assist_transcript(ui);
                    });
            });
        if let Some(p) = picked {
            self.assist.input = p;
            self.assist.focus = true;
        }
        ui.separator();
        self.assist_input(ui);
    }

    fn assist_pins(&self) -> Vec<String> {
        self.assist
            .session
            .as_ref()
            .map(|s| s.chat.pins.clone())
            .unwrap_or_default()
    }

    /// Provider, mode, new chat, chats; the context and the cost.
    fn assist_header(&mut self, ui: &mut egui::Ui) {
        let Some(s) = self.assist.session.as_ref() else {
            return;
        };
        let current = s.provider.id.clone();
        let model = s.provider.model.clone();
        let mut provider_tip = fill(tw(W::AssistProviderTip), &[&model]);
        if !s.provider.fallbacks.is_empty() {
            let chain: Vec<String> = s
                .provider
                .fallbacks
                .iter()
                .map(|t| assistant::fallback_text(t, &current))
                .collect();
            provider_tip.push('\n');
            provider_tip.push_str(&fill(tw(W::AssistFallbackTip), &[&chain.join(", ")]));
        }
        if let Some(l) = s.limits(&current) {
            provider_tip.push('\n');
            provider_tip.push_str(&fill(tw(W::AssistLimitsTip), &[&current, &l.describe()]));
        }
        // The chat stays on a fallback model after a decline.
        let sticky = s.chat.sticky.as_ref().map(|st| {
            (
                format!("{} ({})", st.model, st.provider),
                st.provider.clone(),
            )
        });
        if let Some((_, id)) = &sticky
            && *id != current
            && let Some(l) = s.limits(id)
        {
            provider_tip.push('\n');
            provider_tip.push_str(&fill(tw(W::AssistLimitsTip), &[id, &l.describe()]));
        }
        // The last request reached no provider: its words, and the offer.
        let unreachable = s.unreachable().cloned();
        let empty = s.chat.history.is_empty();
        let busy = s.busy();
        let instructions = s.chat.instructions.clone();
        // The chat's model and effort, under the provider (M8-2a10).
        let chat_provider = s.provider.clone();
        let mut calls: Vec<Call> = Vec::new();
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("assistant_provider")
                .selected_text(&current)
                .width(120.0)
                .show_ui(ui, |ui| {
                    for p in &self.settings.ai.providers {
                        let label = format!("{} — {}", p.id, p.model);
                        if ui.selectable_label(p.id == current, label).clicked() && p.id != current
                        {
                            calls.push(Call::new("ai.provider.use").with("id", &p.id));
                            calls.push(Call::new("ai.chat.new").with("provider", &p.id));
                        }
                    }
                })
                .response
                .on_hover_text(provider_tip);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!empty || busy, egui::Button::new("+"))
                    .on_hover_text(tw(W::AssistNewChatTip))
                    .clicked()
                {
                    calls.push(Call::new("ai.chat.new"));
                }
                if ui
                    .button(tw(W::AssistChats))
                    .on_hover_text(tw(W::AssistChatsTip))
                    .clicked()
                {
                    self.assist.chats = Some(self.assist_list());
                    self.assist.memory.open = false;
                }
                // The Memory view (M8-5a2): read again each time it opens.
                if ui
                    .selectable_label(self.assist.memory.open, tw(W::AssistMemory))
                    .on_hover_text(tw(W::AssistMemoryTip))
                    .clicked()
                {
                    self.assist.memory.open = !self.assist.memory.open;
                    self.assist.chats = None;
                    self.forget_memory_editors();
                }
                if ui
                    .selectable_label(self.assist.instructions.is_some(), tw(W::AssistInstrButton))
                    .on_hover_text(tw(W::AssistInstrTip))
                    .clicked()
                {
                    self.assist.instructions = match self.assist.instructions {
                        Some(_) => None,
                        None => Some(instructions.clone()),
                    };
                }
            });
        });
        self.assist_model_row(ui, &chat_provider, &mut calls);
        // The chat's own instructions: the editor while it is open, else a
        // line with them when there are some.
        let mut keep: Option<String> = None;
        let mut cancel = false;
        if let Some(edit) = self.assist.instructions.as_mut() {
            ui.label(
                egui::RichText::new(tw(W::AssistInstrTitle))
                    .small()
                    .strong(),
            );
            ui.add(
                egui::TextEdit::multiline(edit)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .hint_text(tw(W::AssistInstrHint)),
            );
            ui.horizontal(|ui| {
                if ui.small_button(tw(W::AssistInstrKeep)).clicked() {
                    keep = Some(edit.trim().to_owned());
                }
                if ui.small_button(tw(W::AssistInstrCancel)).clicked() {
                    cancel = true;
                }
            });
        } else if !instructions.is_empty() {
            ui.label(
                egui::RichText::new(fill(
                    tw(W::AssistInstrLine),
                    &[&assistant::short(&instructions, 80)],
                ))
                .small()
                .weak(),
            )
            .on_hover_text(&instructions);
        }
        if cancel {
            self.assist.instructions = None;
        }
        if let Some(text) = keep {
            calls.push(Call::new("ai.instructions").with("text", text));
        }
        if let Some((who, _)) = &sticky {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(fill(tw(W::AssistStickyLine), &[who]))
                        .small()
                        .color(ui.visuals().warn_fg_color),
                );
                if ui
                    .small_button(fill(tw(W::AssistBackTo), &[&current]))
                    .on_hover_text(fill(tw(W::AssistBackToTip), &[&model, &current]))
                    .clicked()
                {
                    calls.push(Call::new("ai.fallback").with("reset", "true"));
                }
            });
        }
        if let Some(u) = &unreachable {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new(&u.words)
                        .small()
                        .color(ui.visuals().warn_fg_color),
                );
                if let Some((id, model)) = &u.local
                    && ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(fill(tw(W::AssistAskLocal), &[id])).small(),
                        )
                        .on_hover_text(fill(tw(W::AssistAskLocalTip), &[model, id]))
                        .clicked()
                {
                    calls.push(
                        Call::new("ai.fallback")
                            .with("use", id)
                            .with("model", model),
                    );
                }
            });
        }
        let mut mode = self.settings.ai.mode;
        let before = mode;
        super::kit::segmented(
            ui,
            &mut mode,
            &[
                (PermissionMode::Plan, tw(W::McpModePlan)),
                (PermissionMode::Ask, tw(W::McpModeAsk)),
                (PermissionMode::Auto, tw(W::McpModeAuto)),
            ],
        );
        if mode != before {
            calls.push(Call::new("ai.mode").with("mode", mode.id()));
        }
        ui.label(
            egui::RichText::new(match self.settings.ai.mode {
                PermissionMode::Plan => tw(W::AssistModePlanTip),
                PermissionMode::Ask => tw(W::AssistModeAskTip),
                PermissionMode::Auto => tw(W::AssistModeAutoTip),
            })
            .small()
            .weak(),
        );
        self.assist_meter(ui);
        for c in calls {
            self.assist_run(c);
        }
    }

    /// How full the context is, what the chat used and cost, the budget.
    fn assist_meter(&mut self, ui: &mut egui::Ui) {
        let Some(s) = self.assist.session.as_ref() else {
            return;
        };
        let (used, window, b) = s.context();
        let share = if window > 0 {
            (used as f32 / window as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let compact_at = self.settings.ai.compact_share() as f32;
        // Tools found on demand count nothing until found (deferred mode;
        // the tools the requests send, so a tool sent in full to a provider
        // without deferred loading is no longer among them).
        let deferred = {
            let tools = s.request_tools();
            if ai_core::chat::defers(&tools) {
                tools.iter().filter(|t| t.deferred).count()
            } else {
                0
            }
        };
        let tokens = s.chat.usage.total();
        let cost = s.chat.cost;
        let state = s.budget_state();
        let can_compact = !s.busy() && s.chat.history.len() >= 2;
        let mut compact = false;
        ui.horizontal(|ui| {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(90.0, 8.0), egui::Sense::hover());
            let v = ui.visuals();
            let p = ui.painter_at(rect);
            p.rect_filled(rect, 3.0, v.extreme_bg_color);
            let color = if share >= compact_at {
                v.warn_fg_color
            } else {
                v.selection.bg_fill
            };
            let mut full = rect;
            full.set_width(rect.width() * share);
            p.rect_filled(full, 3.0, color);
            let x = rect.left() + rect.width() * compact_at;
            p.line_segment(
                [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                egui::Stroke::new(1.0, v.weak_text_color()),
            );
            resp.on_hover_text(meter_tip(&b, deferred, compact_at));
            ui.label(
                egui::RichText::new(fill(
                    tw(W::AssistContext),
                    &[&format!("{:.0}", share * 100.0), &short_tokens(window)],
                ))
                .small(),
            );
            ui.label(
                egui::RichText::new(if cost > 0.0 {
                    fill(
                        tw(W::AssistCost),
                        &[&short_tokens(tokens), &format!("{cost:.4}")],
                    )
                } else {
                    fill(tw(W::AssistTokens), &[&short_tokens(tokens)])
                })
                .small()
                .weak(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(can_compact, egui::Button::new(tw(W::AssistCompact)).small())
                    .on_hover_text(tw(W::AssistCompactTip))
                    .clicked()
                {
                    compact = true;
                }
            });
        });
        if let ai_core::usage::BudgetState::Warn(why) = &state {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                egui::RichText::new(fill(tw(W::AssistNearBudget), &[why])).small(),
            );
        }
        if compact {
            self.assist_run(Call::new("ai.compact"));
        }
    }

    /// The kept chats (`ai.chat.open` on a click).
    fn assist_list(&self) -> Vec<(String, String, String, u64)> {
        self.settings
            .ai
            .chats_dir()
            .map(|d| assistant::load_chats(&d))
            .unwrap_or_default()
            .into_iter()
            .map(|c| (c.id, c.title, c.provider, c.usage.total()))
            .collect()
    }

    fn assist_chat_list(&mut self, ui: &mut egui::Ui) {
        let mut open: Option<String> = None;
        let mut delete: Option<String> = None;
        let mut back = false;
        ui.horizontal(|ui| {
            ui.strong(tw(W::AssistChats));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tw(W::AssistBack)).clicked() {
                    back = true;
                }
            });
        });
        let list = self.assist.chats.clone().unwrap_or_default();
        if list.is_empty() {
            ui.label(egui::RichText::new(tw(W::AssistNoChats)).weak());
        }
        egui::ScrollArea::vertical()
            .id_salt("assistant_chats")
            .show(ui, |ui| {
                for (id, title, provider, tokens) in &list {
                    ui.horizontal(|ui| {
                        let t = if title.is_empty() {
                            id.as_str()
                        } else {
                            title.as_str()
                        };
                        if ui
                            .selectable_label(false, t)
                            .on_hover_text(format!(
                                "{id} · {provider} · {} tokens",
                                short_tokens(*tokens)
                            ))
                            .clicked()
                        {
                            open = Some(id.clone());
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button("×")
                                .on_hover_text(tw(W::AssistDeleteChat))
                                .clicked()
                            {
                                delete = Some(id.clone());
                            }
                        });
                    });
                }
            });
        if back {
            self.assist.chats = None;
        }
        if let Some(id) = open {
            self.assist_run(Call::new("ai.chat.open").with("id", &id));
        }
        if let Some(id) = delete {
            self.assist_run(Call::new("ai.chat.delete").with("id", &id));
            self.assist.chats = Some(self.assist_list());
        }
    }

    /// The chat as the user sees it, and what is arriving. A suggestion
    /// clicked in an empty chat comes back.
    #[allow(clippy::too_many_lines)]
    fn assist_transcript(&mut self, ui: &mut egui::Ui) -> Option<String> {
        let AssistUi {
            session,
            md,
            open_tools,
            tools_chat,
            ..
        } = &mut self.assist;
        let s = session.as_ref()?;
        md.begin_frame();
        // Tool rows shown whole belong to the chat they were opened in.
        if *tools_chat != s.chat.id {
            open_tools.clear();
            tools_chat.clone_from(&s.chat.id);
        }
        let mut md_act: Option<super::markdown::MdAct> = None;
        let mut flip: Option<usize> = None;
        let mut picked = None;
        let mut pin: Option<String> = None;
        let mut toggle: Option<usize> = None;
        let mut what_sent = false;
        let mut go_on = false;
        let mut stop = false;
        if s.chat.transcript.is_empty() && !s.busy() {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(tw(W::AssistEmpty)).weak());
            ui.add_space(4.0);
            for t in [W::AssistTry1, W::AssistTry2, W::AssistTry3, W::AssistTry4] {
                if ui.small_button(tw(t)).clicked() {
                    picked = Some(tw(t).to_owned());
                }
            }
        }
        let v = ui.visuals().clone();
        for (i, item) in s.chat.transcript.iter().enumerate() {
            let left_out = s.chat.excluded.contains(&i);
            let resp = match item {
                Shown::User { text: t, images } => {
                    egui::Frame::new()
                        .fill(v.selection.bg_fill.gamma_multiply(0.35))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(egui::Label::new(t.as_str()).wrap());
                            if *images > 0 {
                                ui.label(
                                    egui::RichText::new(pictures_chip(*images)).small().weak(),
                                );
                            }
                        })
                        .response
                }
                Shown::Assistant {
                    text,
                    thinking,
                    meta,
                } => {
                    ui.vertical(|ui| {
                        if !thinking.trim().is_empty() {
                            egui::CollapsingHeader::new(
                                egui::RichText::new(tw(W::AssistThinkingShown))
                                    .small()
                                    .weak(),
                            )
                            .id_salt(("assistant_thinking", i))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(thinking.as_str()).small().weak(),
                                    )
                                    .wrap(),
                                );
                            });
                        }
                        if !text.trim().is_empty()
                            && let Some(a) = md.show(ui, text)
                        {
                            md_act = Some(a);
                        }
                        if let Some(m) = meta {
                            meta_line(ui, m);
                        }
                    })
                    .response
                }
                Shown::Tool {
                    name,
                    args,
                    result,
                    failed,
                } => {
                    let color = if *failed {
                        v.error_fg_color
                    } else {
                        v.weak_text_color()
                    };
                    // One line (its name and the first line of its answer)
                    // until clicked; then its arguments and whole answer.
                    let open = open_tools.contains(&i);
                    ui.vertical(|ui| {
                        let row = tool_row(
                            ui,
                            &tool_row_text(name, result, open),
                            if result.is_empty() || *failed {
                                color
                            } else {
                                v.text_color()
                            },
                        )
                        .on_hover_text(if open {
                            tw(W::AssistToolCloseTip)
                        } else {
                            tw(W::AssistToolOpenTip)
                        });
                        if row.clicked() {
                            flip = Some(i);
                        }
                        if open {
                            ui.label(
                                egui::RichText::new(args.as_str())
                                    .monospace()
                                    .small()
                                    .weak(),
                            );
                            if !result.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(result.as_str()).small().color(color),
                                    )
                                    .wrap(),
                                );
                            }
                        }
                        // The right-click menu goes on the row itself: one
                        // on the whole group would lie over the row and take
                        // its clicks.
                        row
                    })
                    .inner
                }
                Shown::Notice(t) => {
                    ui.label(egui::RichText::new(t.as_str()).small().italics().weak())
                }
                Shown::Compacted { before, after } => {
                    ui.vertical(|ui| {
                        ui.separator();
                        ui.label(
                            egui::RichText::new(fill(
                                tw(W::AssistCompacted),
                                &[&short_tokens(*before), &short_tokens(*after)],
                            ))
                            .small()
                            .weak(),
                        );
                    })
                    .response
                }
                // A subagent's collapsible row (M8-5b1).
                Shown::Agent {
                    kind,
                    task,
                    steps,
                    summary,
                    failed,
                } => super::aiagents::agent_row(
                    ui,
                    i,
                    &super::aiagents::AgentRow {
                        kind,
                        task,
                        steps,
                        summary,
                        failed: *failed,
                    },
                    md,
                    &mut md_act,
                ),
            };
            if left_out {
                ui.label(egui::RichText::new(tw(W::AssistLeftOut)).small().weak());
            }
            let text = shown_text(item);
            resp.context_menu(|ui| {
                // A tool-only answer has no text: nothing to copy or pin.
                if !text.trim().is_empty() {
                    if ui.button(tw(W::AssistCopy)).clicked() {
                        ui.ctx().copy_text(text.clone());
                        ui.close();
                    }
                    if ui.button(tw(W::AssistPin)).clicked() {
                        pin = Some(assistant::short(&text, 600));
                        ui.close();
                    }
                }
                let label = if left_out {
                    tw(W::AssistInclude)
                } else {
                    tw(W::AssistExclude)
                };
                if ui.button(label).clicked() {
                    toggle = Some(i);
                    ui.close();
                }
                // What left the computer in this chat (M8-2a7).
                if ui.button(tw(W::AssistWhatSent)).clicked() {
                    what_sent = true;
                    ui.close();
                }
            });
            ui.add_space(4.0);
        }
        // What is arriving.
        match &s.phase {
            Phase::Answering | Phase::Compacting => {
                let live = &s.live;
                if !live.thinking.trim().is_empty() {
                    let tail: String = live
                        .thinking
                        .chars()
                        .rev()
                        .take(280)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect();
                    ui.add(
                        egui::Label::new(egui::RichText::new(tail).small().weak().italics()).wrap(),
                    );
                }
                // Text still arriving is laid out again only when more came.
                if !live.text.is_empty()
                    && let Some(a) = md.show(ui, &live.text)
                {
                    md_act = Some(a);
                }
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0));
                    let what = if s.phase == Phase::Compacting {
                        tw(W::AssistCompacting).to_owned()
                    } else if let Some(t) = live.tools.last() {
                        fill(tw(W::AssistCalling), &[t])
                    } else if live.text.is_empty() {
                        tw(W::AssistThinking).to_owned()
                    } else {
                        tw(W::AssistWriting).to_owned()
                    };
                    ui.label(egui::RichText::new(what).small().weak());
                });
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(120));
            }
            Phase::Tools => {
                let n = s.waiting();
                if n > 0 {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0));
                        ui.label(
                            egui::RichText::new(fill(tw(W::AssistWaitingYou), &[&n]))
                                .small()
                                .color(v.warn_fg_color),
                        );
                    });
                }
            }
            Phase::Budget(why) => {
                super::kit::card(ui, tw(W::AssistBudgetTitle), |ui| {
                    ui.add(egui::Label::new(fill(tw(W::AssistBudgetReached), &[why])).wrap());
                    ui.horizontal(|ui| {
                        if super::kit::primary(ui, tw(W::AssistGoOn), true).clicked() {
                            go_on = true;
                        }
                        if ui.button(tw(W::AssistStop)).clicked() {
                            stop = true;
                        }
                    });
                });
            }
            Phase::Idle => {}
        }
        if let Some(n) = s.live.notice.as_ref().filter(|_| s.busy()) {
            ui.label(
                egui::RichText::new(n.as_str())
                    .small()
                    .color(v.warn_fg_color),
            );
        }
        if let Some(i) = flip
            && !self.assist.open_tools.remove(&i)
        {
            self.assist.open_tools.insert(i);
        }
        if let Some(a) = md_act {
            self.assist_md_act(ui.ctx(), a);
        }
        if let Some(p) = pin {
            self.assist_run(Call::new("ai.pin").with("text", &p));
        }
        if let Some(i) = toggle
            && let Some(s) = self.assist.session.as_mut()
        {
            if !s.chat.excluded.remove(&i) {
                s.chat.excluded.insert(i);
            }
            s.save();
        }
        if go_on {
            self.assist_run(Call::new("ai.continue"));
        }
        if stop {
            self.assist_run(Call::new("ai.stop"));
        }
        if what_sent && let Some(id) = self.assist.session.as_ref().map(|s| s.chat.id.clone()) {
            self.assist_run(Call::new("ai.sent").with("id", &id));
        }
        picked
    }

    /// Pins, the input with `@` completion, Send / Stop.
    fn assist_input(&mut self, ui: &mut egui::Ui) {
        let pins = self.assist_pins();
        if !pins.is_empty() {
            let mut unpin: Option<usize> = None;
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(tw(W::AssistPins)).small().weak());
                for (i, p) in pins.iter().enumerate() {
                    if ui
                        .small_button(format!("{} ×", assistant::short(p, 24)))
                        .on_hover_text(p.as_str())
                        .clicked()
                    {
                        unpin = Some(i);
                    }
                }
            });
            if let Some(i) = unpin
                && let Some(s) = self.assist.session.as_mut()
                && i < s.chat.pins.len()
            {
                s.chat.pins.remove(i);
                s.save();
            }
        }
        let busy = self.assist.session.as_ref().is_some_and(Session::busy);
        // `@` completion: the word being typed.
        let names = mention_matches(&self.assist.input, &self.automation.state);
        if !names.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (kind, name) in names.iter().take(8) {
                    if ui
                        .small_button(format!("@{name}"))
                        .on_hover_text(*kind)
                        .clicked()
                    {
                        complete_mention(&mut self.assist.input, name);
                        self.assist.focus = true;
                    }
                }
            });
        }
        // `/` and the start of a skill's name: the skills the user may use
        // (`ai.skill.use`).
        let slash = super::aiskills::slash_matches(
            &self.assist.input,
            self.assist.session.as_ref().map(Session::skills),
        );
        if !slash.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (name, description) in slash.iter().take(8) {
                    if ui
                        .small_button(format!("/{name}"))
                        .on_hover_text(format!("{description}\n{}", tw(W::AssistSlashTip)))
                        .clicked()
                    {
                        self.assist.input = format!("/{name} ");
                        self.assist.focus = true;
                    }
                }
            });
        }
        // The pictures for the next message: one chip each; a click takes
        // it out.
        if !self.assist.attach.is_empty() {
            let mut drop: Option<usize> = None;
            ui.horizontal_wrapped(|ui| {
                for (i, p) in self.assist.attach.iter().enumerate() {
                    if ui
                        .small_button(format!("{} ×", p.label()))
                        .on_hover_text(tw(W::AssistAttachedTip))
                        .clicked()
                    {
                        drop = Some(i);
                    }
                }
            });
            if let Some(i) = drop {
                self.assist.attach.remove(i);
            }
        }
        let id = egui::Id::unique(INPUT_ID);
        let focused = ui.memory(|m| m.has_focus(id));
        let mut send = false;
        // Ctrl+V in the input with a picture and no text on the clipboard
        // attaches the picture (text pastes as text). Verification runs
        // never read the user's clipboard.
        let mut paste_picture = false;
        if focused
            && crate::osclip::AVAILABLE
            && self.smoke == super::SmokeMode::Off
            && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_))))
            && crate::osclip::holds_image()
            && crate::osclip::get_text().is_none_or(|t| t.is_empty())
        {
            ui.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Paste(_))));
            paste_picture = true;
        }
        if focused {
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                send = true;
            }
            if let Some((_, name)) = names.first()
                && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab))
            {
                complete_mention(&mut self.assist.input, name);
            }
        }
        let edit = ui.add(
            egui::TextEdit::multiline(&mut self.assist.input)
                .id(id)
                .hint_text(tw(W::AssistPlaceholder))
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut self.assist.focus) {
            edit.request_focus();
        }
        let (mut add_view, mut add_file) = (false, false);
        ui.horizontal(|ui| {
            if busy {
                if ui.button(tw(W::AssistStop)).clicked() {
                    self.assist_run(Call::new("ai.stop"));
                }
            } else if super::kit::primary(
                ui,
                tw(W::AssistSend),
                !self.assist.input.trim().is_empty(),
            )
            .clicked()
            {
                send = true;
            }
            ui.label(egui::RichText::new(tw(W::AssistInputHint)).small().weak());
        });
        // Pictures for the next message (a row of their own, so the panel
        // keeps its width).
        ui.horizontal_wrapped(|ui| {
            if ui
                .small_button(tw(W::AssistAttachView))
                .on_hover_text(tw(W::AssistAttachViewTip))
                .clicked()
            {
                add_view = true;
            }
            let paste = ui.add_enabled(
                crate::osclip::AVAILABLE,
                egui::Button::new(tw(W::AssistPastePicture)).small(),
            );
            let paste = if crate::osclip::AVAILABLE {
                paste.on_hover_text(tw(W::AssistPastePictureTip))
            } else {
                paste.on_disabled_hover_text(tw(W::AssistPasteNotHere))
            };
            if paste.clicked() {
                paste_picture = true;
            }
            if ui
                .small_button(tw(W::AssistAddPicture))
                .on_hover_text(tw(W::AssistAddPictureTip))
                .clicked()
            {
                add_file = true;
            }
        });
        self.assist_footer(ui);
        if paste_picture {
            self.assist_paste_picture();
        }
        if add_view {
            self.assist_attach_view();
        }
        if add_file {
            self.assist_pick_pictures();
        }
        if send && !busy && !self.assist.input.trim().is_empty() {
            let text = std::mem::take(&mut self.assist.input);
            // `/name args` of a skill the user may use: `ai.skill.use`.
            let skill = super::aiskills::slash_call(
                &text,
                self.assist.session.as_ref().map(Session::skills),
            );
            if let Some(call) = skill {
                self.assist_run(call);
                self.assist.focus = true;
                return;
            }
            let mut call = Call::new("ai.ask").with("text", text.trim());
            // The attached pictures go with it (the Command line shows
            // attached=true, never the pictures).
            if !self.assist.attach.is_empty() {
                call = call.with("attached", true);
            }
            let attached = self.assist.attach.len();
            self.assist_run(call);
            // Our call is the queue's last: still there, it waits behind a
            // backup's background edit and is sent when that ends.
            let queued = self.console.waiting();
            if words_come_back(attached, self.assist.attach.len(), queued) {
                give_back(&mut self.assist.input, text.trim());
            }
            self.assist.focus = true;
        }
    }

    /// Under the input: what today cost against the day's limit (the
    /// chat's provider's own when it has one, else the total) and what
    /// this chat cost, coloured from 80 % of any limit.
    fn assist_footer(&self, ui: &mut egui::Ui) {
        let Some(s) = self.assist.session.as_ref() else {
            return;
        };
        let now = ai_core::usage::now();
        let ledger_held = s.ledger();
        let ledger = &*ledger_held;
        let chat = s.chat.id.as_str();
        // The provider that serves the next request (a fallback the chat
        // stays on, else its own).
        let serving = s.serving().0;
        let id = serving.as_str();
        let budgets = &self.settings.ai.budgets;
        let own = budgets
            .of(id)
            .and_then(|b| day_gauge(&b.gauges(ledger, chat, Some(id), now)));
        let today = match own {
            Some(g) => fill(tw(W::AssistFooterTodayOf), &[&id, &g.amounts()]),
            None => match day_gauge(&budgets.total.gauges(ledger, chat, None, now)) {
                Some(g) => fill(tw(W::AssistFooterToday), &[&g.amounts()]),
                None => {
                    let (_, d, _) = ledger.totals_for(chat, None, now);
                    let spent = if d.usd == 0.0 && d.tokens > 0 {
                        fill(tw(W::AssistTokens), &[&short_tokens(d.tokens)])
                    } else {
                        format!("${:.2}", d.usd)
                    };
                    fill(tw(W::AssistFooterToday), &[&spent])
                }
            },
        };
        // Let go of the shared ledger before the budget is read again below
        // (a lock is taken once at a time).
        drop(ledger_held);
        let this_chat = if s.chat.cost == 0.0 && s.chat.usage.total() > 0 {
            fill(tw(W::AssistTokens), &[&short_tokens(s.chat.usage.total())])
        } else {
            format!("${:.2}", s.chat.cost)
        };
        let text = fill(
            tw(W::AssistFooter),
            &[&today, &fill(tw(W::AssistFooterChat), &[&this_chat])],
        );
        let v = ui.visuals();
        let rich = egui::RichText::new(text).small();
        let rich = match s.budget_state() {
            ai_core::usage::BudgetState::Fine => rich.weak(),
            ai_core::usage::BudgetState::Warn(_) => rich.color(v.warn_fg_color),
            ai_core::usage::BudgetState::Over(_) => rich.color(v.error_fg_color),
        };
        ui.label(rich).on_hover_text(tw(W::AssistFooterTip));
    }

    /// The spending the budget bars measure: the open chat's (up to
    /// date), else the ledger on disk read again every few seconds.
    fn with_prefs_ledger<R>(&mut self, f: impl FnOnce(&ai_core::usage::Ledger) -> R) -> R {
        // The open chat's is the process's shared ledger (M8-5b1): held
        // only while `f` reads it.
        if let Some(s) = self.assist.session.as_ref() {
            return f(&s.ledger());
        }
        f(self.prefs_ledger())
    }

    /// The ledger on disk, read again every few seconds (no chat open).
    fn prefs_ledger(&mut self) -> &ai_core::usage::Ledger {
        if self
            .assist
            .prefs_ledger
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() >= LEDGER_REFRESH)
        {
            self.assist.prefs_ledger = None;
        }
        let ai = &self.settings.ai;
        &self
            .assist
            .prefs_ledger
            .get_or_insert_with(|| (std::time::Instant::now(), ai.ledger()))
            .1
    }

    /// Show the limits of `scope` in Preferences' budget block (a
    /// provider's id; none: all providers together), as its combo does.
    pub(super) fn set_budget_scope(&mut self, scope: Option<&str>) {
        self.assist.budget_scope = scope.map(str::to_owned);
    }

    /// Preferences' budget block: whose limits (all providers together or
    /// one provider's own), the six limits of that scope, and a bar per
    /// limit set (used of the limit). Changes as `ai.budget` calls.
    fn budget_prefs(&mut self, ui: &mut egui::Ui, calls: &mut Vec<Call>) {
        let ids: Vec<String> = self
            .settings
            .ai
            .providers
            .iter()
            .map(|p| p.id.clone())
            .collect();
        if self
            .assist
            .budget_scope
            .as_ref()
            .is_some_and(|s| !ids.iter().any(|i| i.eq_ignore_ascii_case(s)))
        {
            self.assist.budget_scope = None;
        }
        let scope = self.assist.budget_scope.clone();
        let all = tw(W::AiPrefBudgetAll);
        // A provider with limits of its own says so.
        let budgets = &self.settings.ai.budgets;
        let label = |id: &str| {
            if budgets.of(id).is_some() {
                fill(tw(W::AiPrefBudgetOwn), &[&id])
            } else {
                id.to_owned()
            }
        };
        let shown = scope.as_deref().map_or_else(|| all.to_owned(), label);
        let mut picked = scope.clone();
        ui.horizontal(|ui| {
            ui.label(tw(W::AiPrefBudget));
            egui::ComboBox::from_id_salt("ai_budget_scope")
                .selected_text(shown)
                .width(150.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut picked, None, all);
                    for id in &ids {
                        ui.selectable_value(&mut picked, Some(id.clone()), label(id));
                    }
                })
                .response
                .on_hover_text(tw(W::AiPrefBudgetScopeTip));
        });
        // The pick shows from the next frame on (a view choice, no setting).
        self.assist.budget_scope = picked;
        let b = match &scope {
            Some(id) => self.settings.ai.budgets.of(id).copied().unwrap_or_default(),
            None => self.settings.ai.budgets.total,
        };
        let call = |key: &str, value: String| {
            let c = Call::new("ai.budget").with(key, value);
            match &scope {
                Some(id) => c.with("provider", id),
                None => c,
            }
        };
        ui.horizontal(|ui| {
            for (key, label, value) in [
                ("chat_usd", tw(W::AiPrefPerChat), b.chat_usd),
                ("day_usd", tw(W::AiPrefPerDay), b.day_usd),
                ("month_usd", tw(W::AiPrefPerMonth), b.month_usd),
            ] {
                let mut x = value.unwrap_or(0.0);
                let r = ui
                    .add(
                        super::kit::num(&mut x)
                            .prefix("$")
                            .range(0.0..=100_000.0)
                            // A saved limit above the drag range (set by
                            // ai.budget) is shown as it is, never lowered.
                            .clamp_existing_to_range(false)
                            .speed(0.5),
                    )
                    .on_hover_text(tw(W::AiPrefBudgetTip));
                ui.label(egui::RichText::new(label).small());
                if r.changed() {
                    calls.push(call(key, format!("{x}")));
                }
            }
        });
        ui.horizontal(|ui| {
            for (key, label, value) in [
                ("chat_tokens", tw(W::AiPrefPerChat), b.chat_tokens),
                ("day_tokens", tw(W::AiPrefPerDay), b.day_tokens),
                ("month_tokens", tw(W::AiPrefPerMonth), b.month_tokens),
            ] {
                let mut x = value.unwrap_or(0);
                let r = ui
                    .add(
                        super::kit::num(&mut x)
                            .suffix(tw(W::AiPrefTokensSuffix))
                            .range(0..=1_000_000_000_u64)
                            .clamp_existing_to_range(false)
                            .speed(1_000.0),
                    )
                    .on_hover_text(tw(W::AiPrefBudgetTip));
                ui.label(egui::RichText::new(label).small());
                if r.changed() {
                    calls.push(call(key, format!("{x}")));
                }
            }
        });
        // A bar per limit set: what is used of it now.
        let chat = self
            .assist
            .session
            .as_ref()
            .map(|s| s.chat.id.clone())
            .unwrap_or_default();
        let now = ai_core::usage::now();
        let gauges = self.with_prefs_ledger(|l| b.gauges(l, &chat, scope.as_deref(), now));
        if gauges.is_empty() {
            ui.label(egui::RichText::new(tw(W::AiPrefBudgetNone)).small().weak());
        }
        for g in gauges {
            ui.horizontal(|ui| {
                let what = match g.period {
                    ai_core::usage::Period::Chat => tw(W::AiPrefPerChat),
                    ai_core::usage::Period::Day => tw(W::AiPrefPerDay),
                    ai_core::usage::Period::Month => tw(W::AiPrefPerMonth),
                };
                // A fixed column, left-aligned, so the bars line up.
                ui.allocate_ui_with_layout(
                    egui::vec2(70.0, 14.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.set_min_width(70.0);
                        ui.label(egui::RichText::new(what).small());
                    },
                );
                share_bar(ui, g.share(), 140.0).on_hover_text(fill(
                    tw(W::AiPrefBudgetBarTip),
                    &[&format!("{:.0}", g.share() * 100.0)],
                ));
                ui.label(egui::RichText::new(g.amounts()).small());
            });
        }
    }

    /// Preferences: how new chats with a provider get their tools (all,
    /// found on demand, the small set), as an `ai.model provider=…
    /// tools=…` call.
    fn tool_mode_prefs(&self, ui: &mut egui::Ui, p: &ai_core::Provider, calls: &mut Vec<Call>) {
        use assistant::ToolMode;
        let word = |m: ToolMode| match m {
            ToolMode::Full => tw(W::AiPrefToolsFull),
            ToolMode::Deferred => tw(W::AiPrefToolsDeferred),
            ToolMode::Compact => tw(W::AiPrefToolsCompact),
        };
        let now = self.settings.ai.tool_mode(p);
        let mut picked = now;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(tw(W::AiPrefTools)).small());
            egui::ComboBox::from_id_salt(("ai_tool_mode", p.id.as_str()))
                .selected_text(word(now))
                .width(130.0)
                .show_ui(ui, |ui| {
                    for m in ToolMode::ALL {
                        ui.selectable_value(&mut picked, m, word(m));
                    }
                })
                .response
                .on_hover_text(tw(W::AiPrefToolsTip));
        });
        if picked != now {
            calls.push(
                Call::new("ai.model")
                    .with("provider", &p.id)
                    .with("tools", picked.id()),
            );
        }
    }

    /// Preferences: a provider's fallback models, in order (earlier,
    /// later, remove), and a row to add one (up to three): the same
    /// provider or another one set up, and the model. Every change is an
    /// `ai.fallback provider=… models=…` call.
    fn fallback_prefs(&mut self, ui: &mut egui::Ui, p: &ai_core::Provider, calls: &mut Vec<Call>) {
        use ai_core::providers::MAX_FALLBACKS;
        let providers = &self.settings.ai.providers;
        let known = |t: &ai_core::providers::FallbackTarget| {
            t.provider
                .as_ref()
                .is_none_or(|id| providers.iter().any(|x| x.id.eq_ignore_ascii_case(id)))
        };
        // A model on a provider no longer set up (a hand-edited ai.json) is
        // skipped by the chain and dropped at the next change here.
        let set = |list: Vec<ai_core::providers::FallbackTarget>| {
            let list: Vec<_> = list.into_iter().filter(|t| known(t)).collect();
            Call::new("ai.fallback")
                .with("provider", &p.id)
                .with("models", assistant::fallback_list(&list, &p.id))
        };
        ui.label(egui::RichText::new(tw(W::AiPrefFallbacks)).small())
            .on_hover_text(tw(W::AiPrefFallbacksTip));
        let n = p.fallbacks.len();
        for (i, t) in p.fallbacks.iter().enumerate() {
            ui.horizontal(|ui| {
                let text = format!("{}. {}", i + 1, assistant::fallback_text(t, &p.id));
                if known(t) {
                    ui.label(egui::RichText::new(text).small());
                } else {
                    ui.label(
                        egui::RichText::new(text)
                            .small()
                            .color(ui.visuals().error_fg_color),
                    )
                    .on_hover_text(tw(W::AiPrefFallbackUnknown));
                }
                let mut list = p.fallbacks.clone();
                if ui
                    .add_enabled(i > 0, egui::Button::new(tw(W::RowUp)).small())
                    .clicked()
                {
                    list.swap(i, i - 1);
                    calls.push(set(list.clone()));
                }
                if ui
                    .add_enabled(i + 1 < n, egui::Button::new(tw(W::RowDown)).small())
                    .clicked()
                {
                    list.swap(i, i + 1);
                    calls.push(set(list.clone()));
                }
                if ui
                    .small_button("×")
                    .on_hover_text(tw(W::AiPrefFallbackRemove))
                    .clicked()
                {
                    let mut left = p.fallbacks.clone();
                    left.remove(i);
                    calls.push(set(left));
                }
            });
        }
        if n >= MAX_FALLBACKS {
            return;
        }
        let others: Vec<(String, String)> = providers
            .iter()
            .filter(|x| x.id != p.id)
            .map(|x| (x.id.clone(), x.model.clone()))
            .collect();
        // Rows of providers no longer set up go.
        self.assist
            .fallback_new
            .retain(|id, _| providers.iter().any(|x| &x.id == id));
        let same = tw(W::AiPrefFallbackSame);
        let (on, model) = self.assist.fallback_new.entry(p.id.clone()).or_default();
        // A provider picked earlier and since removed: back to the same.
        if on
            .as_ref()
            .is_some_and(|id| !others.iter().any(|(x, _)| x == id))
        {
            *on = None;
        }
        ui.horizontal(|ui| {
            let before = on.clone();
            egui::ComboBox::from_id_salt(("ai_fallback_on", p.id.as_str()))
                .selected_text(on.clone().unwrap_or_else(|| same.to_owned()))
                .width(110.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(on, None, same);
                    for (id, _) in &others {
                        ui.selectable_value(on, Some(id.clone()), id.as_str());
                    }
                })
                .response
                .on_hover_text(tw(W::AiPrefFallbackOnTip));
            // Another provider picked: its own model to start from.
            if *on != before
                && let Some((_, m)) = others.iter().find(|(id, _)| Some(id) == on.as_ref())
            {
                m.clone_into(model);
            }
            ui.add(
                egui::TextEdit::singleline(model)
                    .hint_text(tw(W::AiPrefFallbackModel))
                    .desired_width(150.0),
            );
            if ui
                .add_enabled(
                    !model.trim().is_empty(),
                    egui::Button::new(tw(W::AiPrefFallbackAdd)),
                )
                .on_hover_text(tw(W::AiPrefFallbacksTip))
                .clicked()
            {
                let mut list = p.fallbacks.clone();
                list.push(ai_core::providers::FallbackTarget {
                    provider: on.clone(),
                    model: model.trim().to_owned(),
                });
                calls.push(set(list));
                model.clear();
            }
        });
    }

    /// Preferences, AI providers (the assistant's): presets, keys, models,
    /// a test, the budget. Every change through the engine (`ai.*`).
    #[allow(clippy::too_many_lines)]
    pub(super) fn assistant_prefs(&mut self, ui: &mut egui::Ui) {
        let head = ui.strong(tw(W::AiPrefLabel));
        if std::mem::take(&mut self.assist.scroll_prefs) {
            // A little above the heading, so the window's title does not
            // cover it.
            ui.scroll_to_rect(
                head.rect.expand2(egui::vec2(0.0, 12.0)),
                Some(egui::Align::TOP),
            );
        }
        let mut calls: Vec<Call> = Vec::new();
        // First: whether the assistant may use the network at all.
        let mut enabled = self.settings.ai_enabled();
        if ui
            .checkbox(&mut enabled, tw(W::AiEnable))
            .on_hover_text(tw(W::AiEnableTip))
            .changed()
        {
            calls.push(Call::new("ai.enable").with("on", enabled));
        }
        let presets = ai_core::providers::presets();
        let store = self.settings.ai.secrets();
        let wake = self.assist_wake();
        // No read of the key store starts while a key is kept or forgotten:
        // the rows are checked when it has ended.
        if !self.tasks.key_store_busy() {
            self.assist
                .keys
                .frame(&self.settings.ai, store.as_ref(), wake);
        }
        let default = self.settings.ai.default.clone();
        if self.settings.ai.providers.is_empty() {
            ui.label(egui::RichText::new(tw(W::AiPrefNone)).small().weak());
        }
        for p in self.settings.ai.providers.clone() {
            let is_default = default.as_deref() == Some(p.id.as_str());
            ui.horizontal(|ui| {
                if ui
                    .radio(is_default, "")
                    .on_hover_text(tw(W::AiPrefDefault))
                    .clicked()
                    && !is_default
                {
                    calls.push(Call::new("ai.provider.use").with("id", &p.id));
                }
                ui.strong(&p.id);
                ui.label(egui::RichText::new(format!("{} · {}", p.kind.id(), p.model)).small());
                if p.is_local() {
                    ui.label(egui::RichText::new(tw(W::AiPrefLocal)).small().weak());
                }
            });
            ui.indent(("ai_provider", p.id.as_str()), |ui| {
                // Why the key store could not be read, on hover.
                let mut unread_why: Option<String> = None;
                let sign_in = match &p.auth {
                    ai_core::providers::Auth::None => tw(W::AiPrefNoSignIn).to_owned(),
                    ai_core::providers::Auth::StoredKey(_) => {
                        let name = ai_core::secrets::key_name(&p.id);
                        // A key being kept or forgotten in the background.
                        let writing = self.tasks.key_store_for(&name);
                        match writing.map_or_else(
                            || self.assist.keys.shown(store.as_ref(), &name),
                            KeyShown::Writing,
                        ) {
                            KeyShown::Writing(false) => tw(W::AiPrefKeyKeeping).to_owned(),
                            KeyShown::Writing(true) => tw(W::AiPrefKeyForgetting).to_owned(),
                            KeyShown::Kept => tw(W::AiPrefKeyKept).to_owned(),
                            KeyShown::NoKey => tw(W::AiPrefNoKey).to_owned(),
                            KeyShown::Checking => tw(W::AiPrefKeyChecking).to_owned(),
                            KeyShown::Unread(why) => {
                                unread_why = why;
                                tw(W::AiPrefKeyUnread).to_owned()
                            }
                        }
                    }
                    ai_core::providers::Auth::EnvKey(_, v) => fill(tw(W::AiPrefKeyEnv), &[v]),
                    ai_core::providers::Auth::Helper { command, .. } => {
                        fill(tw(W::AiPrefKeyHelper), &[command])
                    }
                    ai_core::providers::Auth::AwsSigV4 { source, region, .. } => {
                        fill(tw(W::AiPrefAwsSigned), &[&source.id(), region])
                    }
                    ai_core::providers::Auth::AzureCli { resource } => {
                        fill(tw(W::AiPrefAzureCli), &[resource])
                    }
                    ai_core::providers::Auth::GoogleAdc { file: None } => {
                        tw(W::AiPrefGoogleAdc).to_owned()
                    }
                    ai_core::providers::Auth::GoogleAdc { file: Some(file) } => {
                        fill(tw(W::AiPrefGoogleAdcFile), &[file])
                    }
                    ai_core::providers::Auth::OAuth(_) => tw(W::AiPrefOAuth).to_owned(),
                };
                let said = ui.label(egui::RichText::new(sign_in).small());
                if let Some(why) = unread_why {
                    said.on_hover_text(why);
                }
                if matches!(p.auth, ai_core::providers::Auth::StoredKey(_)) {
                    ui.horizontal(|ui| {
                        if self.assist.key_for != p.id {
                            self.assist.key_for.clone_from(&p.id);
                            self.assist.key.clear();
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut self.assist.key)
                                .password(true)
                                .hint_text(tw(W::AiPrefKey))
                                .desired_width(180.0),
                        )
                        .on_hover_text(tw(W::AiPrefKeyTip));
                        if ui
                            .add_enabled(
                                !self.assist.key.trim().is_empty(),
                                egui::Button::new(tw(W::AiPrefKeySave)),
                            )
                            .clicked()
                        {
                            calls.push(
                                Call::new("ai.key")
                                    .with("provider", &p.id)
                                    .with("key", self.assist.key.trim()),
                            );
                            self.assist.key.clear();
                        }
                    });
                }
                ui.horizontal(|ui| {
                    let testing = self.assist.test.as_ref().is_some_and(|(id, _)| id == &p.id);
                    if ui
                        .add_enabled(!testing, egui::Button::new(tw(W::AiPrefTest)))
                        .on_hover_text(tw(W::AiPrefTestTip))
                        .clicked()
                    {
                        calls.push(Call::new("ai.provider.test").with("provider", &p.id));
                    }
                    if testing {
                        ui.add(egui::Spinner::new().size(12.0));
                    }
                    if ui.button(tw(W::AiPrefRemove)).clicked() {
                        calls.push(Call::new("ai.provider.remove").with("id", &p.id));
                    }
                });
                if let Some((_, said, ok)) = self.assist.tested.iter().find(|(id, ..)| id == &p.id)
                {
                    let c = if *ok {
                        ui.visuals().selection.stroke.color
                    } else {
                        ui.visuals().error_fg_color
                    };
                    ui.add(
                        egui::Label::new(egui::RichText::new(said.as_str()).small().color(c))
                            .wrap(),
                    );
                }
                self.tool_mode_prefs(ui, &p, &mut calls);
                self.fallback_prefs(ui, &p, &mut calls);
                self.models_prefs(ui, &p, &mut calls);
            });
        }
        ui.horizontal(|ui| {
            ui.label(tw(W::AiPrefPreset));
            let at = self.assist.preset.min(presets.len().saturating_sub(1));
            egui::ComboBox::from_id_salt("ai_preset")
                .selected_text(presets.get(at).map_or("", |p| p.title))
                .width(190.0)
                .show_ui(ui, |ui| {
                    for (i, p) in presets.iter().enumerate() {
                        ui.selectable_value(&mut self.assist.preset, i, p.title)
                            .on_hover_text(p.note);
                    }
                });
            if ui.button(tw(W::AiPrefAdd)).clicked() {
                calls.push(Call::new("ai.provider.add").with("preset", (at + 1).to_string()));
            }
        });
        if let Some(p) = presets.get(self.assist.preset.min(presets.len().saturating_sub(1))) {
            ui.label(egui::RichText::new(p.note).small().weak());
        }
        // The budget: whose, its limits, what is used of them.
        self.budget_prefs(ui, &mut calls);
        let mut at = self.settings.ai.compact_share() * 100.0;
        ui.horizontal(|ui| {
            ui.label(tw(W::AiPrefCompactAt));
            if ui
                .add(super::kit::num(&mut at).suffix(" %").range(30.0..=98.0))
                .on_hover_text(tw(W::AiPrefCompactTip))
                .changed()
            {
                calls.push(Call::new("ai.budget").with("compact_at", format!("{at}")));
            }
        });
        // The summary model and the price table (M8-2a10).
        self.summary_prefs(ui);
        if ui.small_button(tw(W::AiPrefUsage)).clicked() {
            calls.push(Call::new("ai.usage"));
        }
        // The allow rules and the sent-data logs (M8-2a7).
        self.allow_prefs(ui, &mut calls);
        network_activity(ui);
        // The budget fields change on every drag step: one command each
        // would fill the Command line, so they apply quietly.
        let (quiet, shown): (Vec<Call>, Vec<Call>) =
            calls.into_iter().partition(|c| c.name == "ai.budget");
        for c in quiet {
            let mut ctx = crate::api::Ctx {
                app: &mut self.automation,
                settings: Some(&mut self.settings),
            };
            let _ = crate::api::run(&mut ctx, &c);
        }
        if !shown.is_empty() {
            self.run_calls(shown);
        }
        if let Some(s) = self.assist.session.as_mut() {
            s.retune(&self.settings.ai);
        }
    }

    /// Verification scenes: the assistant working in the demo station with
    /// a scripted provider (no network): `assistant` (Ask: a change card
    /// waiting), `assistantauto` (Auto: done).
    pub(super) fn assistant_demo(&mut self, which: &str) {
        // Only in verification runs: the user's providers are never touched.
        if !self.settings.ai.in_memory_only() {
            return;
        }
        // The assistant on, in memory (the provider is scripted: nothing
        // reaches the network).
        let _ = self.settings.set_ai_enabled(true);
        netguard::set_policy(self.settings.net_policy());
        let mut p = ai_core::providers::presets().remove(0).provider;
        p.id = "demo".to_owned();
        p.auth = ai_core::providers::Auth::None;
        self.settings.ai.providers = vec![p.clone()];
        self.settings.ai.default = Some(p.id.clone());
        self.settings.ai.mode = if which == "assistant" {
            PermissionMode::Ask
        } else {
            PermissionMode::Auto
        };
        let (script, ask) = if which == "assistantmd" {
            (
                markdown_script(),
                "Check that Path_10 is in reach and write it as RAPID.",
            )
        } else {
            (
                demo_script(),
                "Put @Path_10 on the table, 50 mm above its top, then check it.",
            )
        };
        self.assist.transport = Some(Arc::new(Canned(Mutex::new(script))));
        self.focus_dock_panel(super::dock::DockPanel::Assistant);
        let _ = self.run_call(&Call::new("ai.ask").with("text", ask));
    }
}

impl OpenStationApp {
    /// Attach a picture for the next message (the status bar says so, or
    /// why not: too many already).
    fn assist_attach(&mut self, picture: assistant::pictures::Picture) {
        if let Err(e) = assistant::pictures::check_count(self.assist.attach.len() + 1) {
            self.status = e;
            return;
        }
        self.status = fill(tw(W::AssistPictureAdded), &[&picture.label()]);
        self.assist.attach.push(picture);
        self.assist.focus = true;
    }

    /// A picture file dropped on the window (or chosen): read, checked and
    /// attached for the next message; the Assistant comes to the front.
    pub(super) fn assist_attach_file(&mut self, path: &std::path::Path) {
        self.focus_dock_panel(super::dock::DockPanel::Assistant);
        match assistant::pictures::Picture::from_file(path) {
            Ok(p) => self.assist_attach(p),
            Err(e) => self.status = e,
        }
    }

    /// Choose picture files to attach (a file dialog; none in verification
    /// runs).
    fn assist_pick_pictures(&mut self) {
        if self.smoke != super::SmokeMode::Off {
            return;
        }
        let picked = rfd::FileDialog::new()
            .set_title(tw(W::AssistPictureDialog))
            .add_filter(
                tw(W::AssistPictureFilter),
                &["png", "jpg", "jpeg", "gif", "webp"],
            )
            .pick_files();
        for p in picked.unwrap_or_default() {
            self.assist_attach_file(&p);
        }
    }

    /// The picture on the system clipboard, attached (Windows; never in a
    /// verification run, which leaves the user's clipboard alone).
    fn assist_paste_picture(&mut self) {
        if !crate::osclip::AVAILABLE {
            self.status = tw(W::AssistPasteNotHere).to_owned();
            return;
        }
        if self.smoke != super::SmokeMode::Off {
            return;
        }
        match crate::osclip::get_image() {
            None => self.status = tw(W::AssistNoClipPicture).to_owned(),
            Some(Err(e)) => self.status = e,
            Some(Ok((w, h, rgba))) => {
                match assistant::pictures::Picture::from_rgba(
                    tw(W::AssistClipboardName),
                    w,
                    h,
                    &rgba,
                ) {
                    Ok(p) => self.assist_attach(p),
                    Err(e) => self.status = e,
                }
            }
        }
    }

    /// Ask the window for a picture of the 3D view as it is (the same
    /// picture the `view` tool takes); it is attached when it comes. Not
    /// while another picture of the view is waiting for its frames (the
    /// `view` tool's, an AI application's, this button's): it would take
    /// that one's place and leave it without an answer.
    pub(super) fn assist_attach_view(&mut self) {
        if self.ai.capturing() || self.assist.view_wait.is_some() {
            self.status = tw(W::AssistViewBusy).to_owned();
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.mcp_capture("current", None, tx);
        self.assist.view_wait = Some(rx);
        self.status = tw(W::AssistViewTaking).to_owned();
    }

    /// A picture of the 3D view that came: attached.
    fn assist_view_tick(&mut self) {
        let Some(rx) = self.assist.view_wait.as_ref() else {
            return;
        };
        let reply = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                // No answer will come (a tool's picture took this one's
                // place): said, so the status does not stay on "taking".
                self.assist.view_wait = None;
                self.status = fill(tw(W::AssistViewFailed), &[&tw(W::AssistViewLost)]);
                return;
            }
        };
        self.assist.view_wait = None;
        let ToolReply::Done(result) = reply else {
            return;
        };
        let picture = assistant::result_parts(&result)
            .iter()
            .find_map(|p| assistant::pictures::Picture::from_part(p, tw(W::AssistViewName)));
        match picture {
            Some(p) => self.assist_attach(p),
            None => {
                let why = assistant::result_parts(&result)
                    .iter()
                    .find_map(|p| match p {
                        ai_core::chat::Part::Text(t) => Some(t.clone()),
                        _ => None,
                    })
                    .unwrap_or_default();
                self.status = fill(tw(W::AssistViewFailed), &[&why]);
            }
        }
    }

    /// What a click in an answer asked: copy a code block, or open RAPID in
    /// the Code tab.
    fn assist_md_act(&mut self, ctx: &egui::Context, act: super::markdown::MdAct) {
        match act {
            super::markdown::MdAct::Copy(text) => {
                ctx.copy_text(text);
                self.status = tw(W::MdCopied).to_owned();
            }
            super::markdown::MdAct::OpenInCode(text) => {
                self.ribbon = super::ribbon::RibbonTab::Code;
                self.code_load_text(tw(W::TabAssistant), text);
            }
        }
    }

    /// Verification scene: Preferences at AI providers with two set up
    /// (a key kept for one, the other local), in memory only.
    pub(super) fn assistant_prefs_demo(&mut self) {
        if !self.settings.ai.in_memory_only() {
            return;
        }
        let presets = ai_core::providers::presets();
        let calls: Vec<Call> = ["anthropic", "ollama"]
            .iter()
            .filter_map(|id| presets.iter().position(|p| p.provider.id == *id))
            .map(|i| Call::new("ai.provider.add").with("preset", (i + 1).to_string()))
            .chain(std::iter::once(Call::new("ai.enable").with("on", true)))
            .collect();
        self.run_calls(calls);
        if let Some(p) = self.settings.ai.providers.first().map(|p| p.id.clone()) {
            self.run_calls(vec![
                Call::new("ai.key")
                    .with("provider", &p)
                    .with("key", "sk-demo-not-a-key"),
            ]);
            self.assist.tested.push((
                p.clone(),
                fill(tw(W::AiPrefTested), &[&"anthropic", &412, &"OK"]),
                true,
            ));
            // Limits for all providers and the first one's own, shown with
            // the scope combo on that provider and a bar per limit.
            self.run_calls(vec![
                Call::new("ai.budget")
                    .with("day_usd", "5")
                    .with("month_usd", "50"),
                Call::new("ai.budget")
                    .with("provider", &p)
                    .with("day_usd", "1")
                    .with("month_tokens", "2000000"),
            ]);
            self.set_budget_scope(Some(&p));
        }
        // M8-2a10: the first provider's models list, its section open.
        self.models_prefs_demo();
        self.assist.scroll_prefs = true;
    }
}

// ---- Allow rules, Apply all, the sent-data log, the context (M8-2a7) -------

/// `true`/`false` as the engine reads a flag (true, yes, on, 1 and their
/// opposites).
fn flag_word(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

impl OpenStationApp {
    /// The open chat's model wrote a memory (the user's Keep): it knows the
    /// change from the tool's result, so its next message carries no note
    /// of it (M8-5a2).
    pub(super) fn assistant_memory_known(&mut self, scope: assistant::memory::Scope) {
        if let Some(s) = self.assist.session.as_mut() {
            s.memory_known(scope);
        }
    }

    /// The mode a tool call of the open chat runs in: the settings' mode,
    /// except a change that "Apply all in this chat" or an allow rule
    /// covers runs in Ask as in Auto ([`assistant::allow::call_mode`]).
    pub(super) fn assistant_call_mode(&self, tc: &mcp::ToolCall) -> PermissionMode {
        let mode = self.settings.ai.mode;
        match self.assist.session.as_ref() {
            Some(s) => s.call_mode(mode, &self.settings.ai.allow, tc),
            None => assistant::allow::call_mode(mode, &self.settings.ai.allow, false, tc),
        }
    }

    /// `ai.allow` in the window: `all=` turns the open chat's "Apply all
    /// in this chat" on or off; the rules themselves are the engine's.
    fn assistant_allow(&mut self, call: &Call) -> Result<Outcome, ApiError> {
        let Some(word) = call.get("all") else {
            let mut ctx = crate::api::Ctx {
                app: &mut self.automation,
                settings: Some(&mut self.settings),
            };
            // `run_call` writes this call's log lines.
            return crate::api::run_unlogged(&mut ctx, call);
        };
        if call.get("name").is_some() || call.get("remove").is_some() {
            return Err(ApiError::new(tw(W::AssistAllAlone)));
        }
        let on = flag_word(word)
            .ok_or_else(|| ApiError::new(format!("all={} is not true or false", word.trim())))?;
        let s = self.open_session()?;
        let changed = s.set_apply_all(on);
        if changed {
            s.save();
        }
        Ok(Outcome::say(if on {
            tw(W::AssistAllOn)
        } else {
            tw(W::AssistAllOff)
        }))
    }

    /// `ai.sent` and `ai.context` in the window: the open chat's (no `id=`,
    /// or its own) from memory; another chat's by the engine, from the
    /// kept files.
    fn assistant_sent_or_context(&mut self, call: &Call) -> Result<Outcome, ApiError> {
        let id = call
            .get("id")
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned);
        let share = self.settings.ai.compact_share();
        let open = self
            .assist
            .session
            .as_ref()
            .filter(|s| id.as_deref().is_none_or(|i| i == s.chat.id));
        let Some(s) = open else {
            let mut ctx = crate::api::Ctx {
                app: &mut self.automation,
                settings: Some(&mut self.settings),
            };
            // `run_call` writes this call's log lines.
            return crate::api::run_unlogged(&mut ctx, call);
        };
        let (message, rows) = if call.name.eq_ignore_ascii_case("ai.sent") {
            // As the engine's `Args::text`: trimmed, and empty is not given.
            let path = call.get("path").map(str::trim).filter(|p| !p.is_empty());
            assistant::sent_log::answer(&s.chat.id, &s.sent_lines(), path).map_err(ApiError::new)?
        } else {
            let (used, window, _) = s.context();
            let tools = s.request_tools();
            assistant::context_report::report(&assistant::context_report::ContextFacts {
                chat: &s.chat,
                tools: &tools,
                window,
                model: &s.provider.model,
                share,
                used: Some(used),
            })
        };
        Ok(Outcome {
            message,
            rows,
            reloaded: false,
        })
    }

    /// Preferences, AI providers: the allow rules (each with a Remove
    /// button, as `ai.allow name= remove=true`), the sent-data logs (the
    /// open chat's, and the kept chats' list, each as `ai.sent id=`) and
    /// where they are kept.
    fn allow_prefs(&mut self, ui: &mut egui::Ui, calls: &mut Vec<Call>) {
        ui.label(tw(W::AiPrefAllow))
            .on_hover_text(tw(W::AiPrefAllowTip));
        if self.settings.ai.allow.is_empty() {
            ui.label(egui::RichText::new(tw(W::AiPrefAllowNone)).small().weak());
        }
        for name in &self.settings.ai.allow {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(name).monospace().small());
                if ui
                    .small_button(tw(W::AiPrefAllowRemove))
                    .on_hover_text(fill(tw(W::AiPrefAllowRemoveTip), &[name]))
                    .clicked()
                {
                    calls.push(
                        Call::new("ai.allow")
                            .with("name", name)
                            .with("remove", true),
                    );
                }
            });
        }
        let mut read = false;
        ui.horizontal(|ui| {
            ui.label(tw(W::AiPrefSent));
            let open = self.assist.session.as_ref().map(|s| s.chat.id.clone());
            if ui
                .add_enabled(
                    open.is_some(),
                    egui::Button::new(tw(W::AiPrefSentShow)).small(),
                )
                .on_hover_text(tw(W::AiPrefSentTip))
                .clicked()
                && let Some(id) = open
            {
                calls.push(Call::new("ai.sent").with("id", &id));
            }
            let word = if self.assist.sent_chats.is_some() {
                W::AiPrefSentRefresh
            } else {
                W::AiPrefSentList
            };
            read = ui
                .small_button(tw(word))
                .on_hover_text(tw(W::AiPrefSentListTip))
                .clicked();
        });
        if read {
            self.assist.sent_chats = Some(self.sent_data_list());
        }
        if let Some(list) = &self.assist.sent_chats {
            if list.is_empty() {
                ui.label(egui::RichText::new(tw(W::AiPrefSentNone)).small().weak());
            }
            for (label, call) in sent_data_calls(list) {
                let id = call.get("id").unwrap_or_default().to_owned();
                if ui
                    .small_button(label)
                    .on_hover_text(fill(tw(W::AiPrefSentChatTip), &[&id, &id]))
                    .clicked()
                {
                    calls.push(call);
                }
            }
        }
        ui.label(egui::RichText::new(tw(W::AiPrefSentWhere)).small().weak());
    }

    /// The kept chats whose sent-data log has a file (Preferences, Sent
    /// data), as the chat list orders them; none when chats are not kept.
    fn sent_data_list(&self) -> Vec<(String, String, String, u64)> {
        let Some(dir) = self.settings.ai.chats_dir() else {
            return Vec::new();
        };
        self.assist_list()
            .into_iter()
            .filter(|(id, ..)| assistant::sent_log::path(&dir, id).is_file())
            .collect()
    }
}

/// The context meter's tip: every part of the estimate, side by side (they
/// add up to the total: the station and the attachments are not inside the
/// messages, M8-2a7), the fill a summary starts at, the tools found on
/// demand.
fn meter_tip(b: &ai_core::context::Breakdown, deferred: usize, compact_at: f32) -> String {
    let mut tip = fill(
        tw(W::AssistContextTip),
        &[
            &b.instructions,
            &b.tools,
            &b.messages,
            &b.pictures,
            &b.station,
            &b.attachments,
            &format!("{:.0}", compact_at * 100.0),
        ],
    );
    if deferred > 0 {
        tip.push_str(&fill(
            tw(W::AssistContextDeferred),
            &[&deferred.to_string()],
        ));
    }
    tip.push_str(tw(W::AssistContextParts));
    tip
}

/// Preferences, Sent data: a button per kept chat of `list` (id, title,
/// provider, tokens), labelled by its title (else its id), and the command
/// it runs, `ai.sent id=<chat>`.
fn sent_data_calls(list: &[(String, String, String, u64)]) -> Vec<(String, Call)> {
    list.iter()
        .map(|(id, title, ..)| {
            let label = if title.trim().is_empty() { id } else { title };
            (label.clone(), Call::new("ai.sent").with("id", id))
        })
        .collect()
}

/// One tiny request to a provider: does it answer?
fn test_provider(
    p: &ai_core::Provider,
    transport: &dyn Transport,
    secrets: &dyn ai_core::secrets::SecretStore,
    helpers: &ai_core::secrets::Helpers,
    env: &dyn ai_core::auth::Env,
) -> Result<String, String> {
    let client = ai_core::Client {
        transport,
        secrets,
        helpers,
        env,
    };
    let msgs = [ai_core::Message::user("Reply with the single word OK.")];
    let started = std::time::Instant::now();
    let turn = client
        .turn(
            p,
            &ai_core::ChatRequest {
                model: &p.model,
                system: "",
                messages: &msgs,
                tools: &[],
                max_output: 512,
                effort: Some(ai_core::Effort::Low),
            },
            &std::sync::atomic::AtomicBool::new(false),
            &mut |_| {},
        )
        .map_err(|e| assistant::reach::failure_words(&p.id, &e))?;
    Ok(fill(
        tw(W::AiPrefTested),
        &[
            &p.id,
            &started.elapsed().as_millis(),
            &assistant::short(&turn.message.text(), 40),
        ],
    ))
}

/// A file name from a chat's title (else its id).
fn safe_file_name(title: &str, id: &str) -> String {
    let s: String = title
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == ' ' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    let s = s.trim().replace(' ', "_");
    if s.is_empty() { id.to_owned() } else { s }
}

/// The words of the line under an answer, from the interface texts.
fn meta_words() -> assistant::MetaWords<'static> {
    assistant::MetaWords {
        tokens: tw(W::AssistMetaTokens),
        fallback: tw(W::AssistMetaFallback),
        fallback_failed: tw(W::AssistMetaFallbackFailed),
        attempt: tw(W::AssistMetaAttempt),
        answered: tw(W::AssistMetaAnswered),
        refused: tw(W::AssistMetaRefused),
        failed: tw(W::AssistMetaFailed),
    }
}

/// The small line under an answer: tokens, cost, model; the cache writes,
/// the time and each attempt on hover.
fn meta_line(ui: &mut egui::Ui, m: &assistant::TurnMeta) {
    let words = meta_words();
    let mut tip = vec![fill(
        tw(W::AssistMetaCacheWrites),
        &[&short_tokens(m.usage.cache_write)],
    )];
    if m.cost.is_none() {
        tip.push(tw(W::AssistMetaUnpriced).to_owned());
    }
    tip.push(fill(
        tw(W::AssistMetaTime),
        &[&format!("{:.1}", m.ms as f64 / 1000.0)],
    ));
    if !m.attempts.is_empty() {
        tip.push(fill(
            tw(W::AssistMetaAttempts),
            &[&m.attempts_text_in(&words)],
        ));
    }
    ui.add(egui::Label::new(egui::RichText::new(m.line_in(&words)).small().weak()).wrap())
        .on_hover_text(tip.join("\n"));
}

// ---- Subagents in the window (M8-5b1) ---------------------------------------

impl OpenStationApp {
    /// `ai.agent.run` in the window: the subagent joins the open chat (a new
    /// chat when none is open) and runs on a copy of the station, on a
    /// thread of its own; its row in the panel shows its steps and answer.
    /// The chat waits for it: a new message is refused until it ends (the
    /// chat counts as busy), and Stop ends it.
    fn assist_agent_run(&mut self, call: &Call) -> Result<Outcome, ApiError> {
        if !self.settings.ai_enabled() {
            return Err(ApiError::new(tw(W::AiOff)));
        }
        let kind = call
            .get("kind")
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .ok_or_else(|| ApiError::new("ai.agent.run needs kind=…"))?
            .to_owned();
        let task = call
            .get("task")
            .ok_or_else(|| ApiError::new("ai.agent.run needs task=…"))?
            .to_owned();
        let want = call.get("provider").map(str::to_owned);
        let fresh = self.assist.session.as_ref().is_none_or(|s| {
            want.as_deref()
                .is_some_and(|w| !s.provider.id.eq_ignore_ascii_case(w))
        });
        if fresh {
            self.assist_new(want.as_deref())?;
        }
        self.focus_dock_panel(super::dock::DockPanel::Assistant);
        let Some(s) = self.assist.session.as_mut() else {
            return Err(ApiError::new(tw(W::AssistNoProviderCmd)));
        };
        s.retune(&self.settings.ai);
        s.run_agent(&self.automation, &kind, &task)
            .map_err(ApiError::new)?;
        Ok(Outcome::say(fill(tw(W::AssistAgentStarted), &[&kind])))
    }

    /// How many of the open chat's subagents run now (the window test).
    pub(super) fn assistant_agents_running(&self) -> usize {
        self.assist
            .session
            .as_ref()
            .map_or(0, assistant::Session::agents_running)
    }

    /// The open chat's subagent rows, one line each (the window test).
    pub(super) fn assistant_agent_rows(&self) -> Vec<String> {
        let Some(s) = self.assist.session.as_ref() else {
            return Vec::new();
        };
        s.chat
            .transcript
            .iter()
            .filter_map(|x| match x {
                Shown::Agent {
                    kind,
                    task,
                    steps,
                    summary,
                    failed,
                } => Some(
                    super::aiagents::AgentRow {
                        kind,
                        task,
                        steps,
                        summary,
                        failed: *failed,
                    }
                    .line(),
                ),
                _ => None,
            })
            .collect()
    }
}

/// What a transcript entry says (Copy, Pin).
fn shown_text(s: &Shown) -> String {
    match s {
        Shown::User { text: t, .. } | Shown::Notice(t) => t.clone(),
        Shown::Assistant { text, .. } => text.clone(),
        Shown::Tool {
            name, args, result, ..
        } => format!("{name} {args}: {result}"),
        Shown::Compacted { before, after } => format!("compacted {before} -> {after}"),
        // A subagent's row (M8-5b1).
        Shown::Agent {
            kind,
            task,
            summary,
            ..
        } => format!("{kind}: {task}\n{summary}"),
    }
}

/// The chip under a message that pictures went with: `[2 pictures]`.
fn pictures_chip(n: usize) -> String {
    if n == 1 {
        tw(W::AssistPictureChip1).to_owned()
    } else {
        fill(tw(W::AssistPictureChips), &[&n])
    }
}

/// A tool row: one line of small monospace text, cut with `…` at the
/// panel's width, the whole width clickable and lit while hovered.
fn tool_row(ui: &mut egui::Ui, text: &str, color: egui::Color32) -> egui::Response {
    let width = ui.available_width().max(40.0);
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_owned(),
        egui::FontId::monospace(egui::TextStyle::Small.resolve(ui.style()).size),
        color,
    );
    job.wrap = egui::text::TextWrapping {
        max_width: width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = ui.painter().layout_job(job);
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(width, galley.size().y + 2.0),
        egui::Sense::click(),
    );
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, 2.0, ui.visuals().widgets.hovered.weak_bg_fill);
    }
    ui.painter()
        .galley(rect.left_top() + egui::vec2(0.0, 1.0), galley, color);
    resp
}

/// A tool row's one line: `+ find  1 match ...` folded (the first line of
/// its answer, or "running…"), `− find` shown whole.
fn tool_row_text(name: &str, result: &str, open: bool) -> String {
    if open {
        return format!("− {name}");
    }
    let first = if result.is_empty() {
        tw(W::AssistRunning)
    } else {
        result.lines().next().unwrap_or_default()
    };
    format!("+ {name}  {first}")
}

/// The `@` word at the end of the input, if one is being typed.
fn mention_word(input: &str) -> Option<&str> {
    let last = input.rsplit(char::is_whitespace).next()?;
    last.strip_prefix('@')
}

/// Station names for the `@` word being typed.
fn mention_matches(input: &str, state: &crate::state::AppState) -> Vec<(&'static str, String)> {
    let Some(word) = mention_word(input) else {
        return Vec::new();
    };
    let w = word.to_ascii_lowercase();
    let mut v: Vec<(&'static str, String)> = agent::fuzzy::names(state)
        .into_iter()
        .filter(|(_, n)| n.to_ascii_lowercase().contains(&w) && !n.eq_ignore_ascii_case(word))
        .collect();
    v.sort_by_key(|(_, n)| (!n.to_ascii_lowercase().starts_with(&w), n.len()));
    v.dedup_by(|a, b| a.1 == b.1);
    if "sel".starts_with(&w) {
        v.insert(0, ("the selection", "sel".to_owned()));
    }
    // `@module:Name` (M8-2a7): the modules, once `mod` or more of it is typed.
    let modules = module_matches(word, state);
    v.splice(0..0, modules);
    v
}

/// `module:<name>` for the `@` word being typed: every module (of the
/// opened backup, or the station program's) once the word is `mod` or more
/// of `module:`, those whose name holds what follows `module:`.
fn module_matches(word: &str, state: &crate::state::AppState) -> Vec<(&'static str, String)> {
    use assistant::modules::{PREFIX, named, names};
    let w = word.to_ascii_lowercase();
    let wanted = match named(word) {
        Some(rest) => rest.to_ascii_lowercase(),
        None if w.len() >= 3 && PREFIX.starts_with(&w) => String::new(),
        None => return Vec::new(),
    };
    names(state)
        .into_iter()
        .filter(|n| n.to_ascii_lowercase().contains(&wanted) && !n.eq_ignore_ascii_case(&wanted))
        .map(|n| (tw(W::AssistMentionModule), format!("{PREFIX}{n}")))
        .collect()
}

/// Put `name` in place of the `@` word being typed.
fn complete_mention(input: &mut String, name: &str) {
    if let Some(word) = mention_word(input) {
        let keep = input.len() - word.len();
        input.truncate(keep);
        input.push_str(name);
        input.push(' ');
    }
}

/// After Enter with `before` pictures attached and `now` attached after
/// `ai.ask`: the words come back into the input only when the question ran
/// and was refused (too many pictures, the assistant busy), its pictures all
/// still attached. A question `queued` behind a backup's background edit has
/// not run yet: it is sent, words and pictures, when that edit ends.
fn words_come_back(before: usize, now: usize, queued: bool) -> bool {
    before > 0 && now == before && !queued
}

/// A declined request's pictures attached again after those attached since,
/// as many as one message takes; how many were left out.
fn attach_back(
    attach: &mut Vec<assistant::pictures::Picture>,
    back: Vec<assistant::pictures::Picture>,
) -> usize {
    let room = assistant::pictures::MAX_PICTURES.saturating_sub(attach.len());
    let left_out = back.len().saturating_sub(room);
    attach.extend(back.into_iter().take(room));
    left_out
}

/// Put a declined request's `words` back in the input box, before
/// whatever was typed since (nothing typed is lost).
fn give_back(input: &mut String, words: &str) {
    if input.trim().is_empty() {
        words.clone_into(input);
    } else {
        input.insert(0, '\n');
        input.insert_str(0, words);
    }
}

/// A provider that answers from a script (verification scenes; nothing
/// is sent anywhere).
pub(super) struct Canned(pub(super) Mutex<Vec<String>>);

impl Transport for Canned {
    fn send(
        &self,
        _: &ai_core::http::HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<ai_core::http::HttpHead, ai_core::http::HttpError> {
        let body = {
            let Ok(mut s) = self.0.lock() else {
                return Err(ai_core::http::HttpError::Io(
                    "the script is not readable".to_owned(),
                ));
            };
            if s.is_empty() {
                return Err(ai_core::http::HttpError::Io(
                    "the script has ended".to_owned(),
                ));
            }
            s.remove(0)
        };
        // As a provider streams: a few characters at a time.
        for c in body.as_bytes().chunks(24) {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) || !sink(c) {
                return Err(ai_core::http::HttpError::Cancelled);
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        Ok(ai_core::http::HttpHead {
            status: 200,
            headers: Vec::new(),
        })
    }
}

/// An Anthropic stream: thinking, text, an optional tool call, the stop.
pub(super) fn canned_turn(
    thinking: &str,
    text: &str,
    tool: Option<(&str, &str, mcp::Value)>,
) -> String {
    use mcp::json;
    let mut s = String::from(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":21400,\"cache_read_input_tokens\":18200,\"output_tokens\":1}}}\n\n",
    );
    let mut i = 0;
    let mut block = |s: &mut String, start: mcp::Value, delta: mcp::Value| {
        s.push_str(&format!(
            "event: content_block_start\ndata: {}\n\n",
            json!({"type": "content_block_start", "index": i, "content_block": start})
        ));
        s.push_str(&format!(
            "event: content_block_delta\ndata: {}\n\n",
            json!({"type": "content_block_delta", "index": i, "delta": delta})
        ));
        s.push_str(&format!(
            "event: content_block_stop\ndata: {}\n\n",
            json!({"type": "content_block_stop", "index": i})
        ));
        i += 1;
    };
    if !thinking.is_empty() {
        block(
            &mut s,
            json!({"type": "thinking", "thinking": ""}),
            json!({"type": "thinking_delta", "thinking": thinking}),
        );
    }
    if !text.is_empty() {
        block(
            &mut s,
            json!({"type": "text", "text": ""}),
            json!({"type": "text_delta", "text": text}),
        );
    }
    let stop = if let Some((id, name, input)) = tool {
        block(
            &mut s,
            json!({"type": "tool_use", "id": id, "name": name, "input": {}}),
            json!({"type": "input_json_delta", "partial_json": input.to_string()}),
        );
        "tool_use"
    } else {
        "end_turn"
    };
    s.push_str(&format!(
        "event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"{stop}\"}},\"usage\":{{\"output_tokens\":180}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
    ));
    s
}

/// The verification scenes' script: find the table, align the path on its
/// top with a 50 mm offset, check reach, report.
fn demo_script() -> Vec<String> {
    use mcp::json;
    vec![
        canned_turn(
            "The user wants Path_10 on the table's top face, 50 mm above. Find the table first.",
            "I'll find the table first.",
            Some(("toolu_1", "find", json!({"text": "the table"}))),
        ),
        canned_turn(
            "Table found. Align Path_10's work object onto Table.top with a 50 mm offset.",
            "",
            Some((
                "toolu_2",
                "align",
                json!({"paths": "Path_10", "to": "Table.top", "from": "wobj_plate", "offset": 50}),
            )),
        ),
        canned_turn("", "", Some(("toolu_3", "reach_check", json!({})))),
        canned_turn(
            "",
            "Path_10 now sits on the table's top face, 50 mm above it (moved by 150, 100, 40 mm), and every target is in reach. Simulate to watch it, or Undo to take it back.",
            None,
        ),
    ]
}

/// The Markdown scene's script (`--demo-menu assistantmd`): two tool calls,
/// then an answer with a heading, a list, bold, inline code and a RAPID
/// block.
fn markdown_script() -> Vec<String> {
    use mcp::json;
    vec![
        canned_turn(
            "Look the path up, then check its reach.",
            "",
            Some(("toolu_1", "describe", json!({"name": "Path_10"}))),
        ),
        canned_turn("", "", Some(("toolu_2", "reach_check", json!({})))),
        canned_turn("", MARKDOWN_ANSWER, None),
    ]
}

/// The answer of the Markdown scene.
const MARKDOWN_ANSWER: &str = "## Path_10 is in reach\n\n\
Every target of **Path_10** is reachable with the tool `tool0`:\n\n\
- 4 targets on the plate's top face\n\
- the robot stays in one configuration\n  \
- no wrist flip on the way\n\
1. Simulate to watch it.\n\
2. Open the RAPID below in the Code tab to check it.\n\n\
```rapid\nMODULE Path10Check\n  PROC Path_10()\n    MoveJ Target_10, v200, z5, tool0\\WObj:=wobj_plate;\n    \
MoveL Target_20, v200, z5, tool0\\WObj:=wobj_plate;\n  ENDPROC\nENDMODULE\n```\n";

// ---- What the models lists need of the panel (M8-2a10) --------------------

impl OpenStationApp {
    /// The transport the chats use (made once).
    pub(super) fn assistant_transport_now(&mut self) -> Arc<dyn Transport> {
        self.assist_transport()
    }

    /// The token commands' cache the chats share.
    pub(super) fn assistant_helpers(&self) -> Arc<ai_core::secrets::Helpers> {
        Arc::clone(&self.assist.helpers)
    }

    /// The open chat takes the settings as they are now (a model list or a
    /// model that came in while the panel was hidden).
    pub(super) fn assist_retune(&mut self) {
        if let Some(s) = self.assist.session.as_mut() {
            s.retune(&self.settings.ai);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// A tool row folds to its name and the first line of its answer.
    #[test]
    fn tool_rows_fold_to_one_line() {
        assert_eq!(
            tool_row_text("find", "1 match\nbest: fixture Table", false),
            "+ find  1 match"
        );
        assert_eq!(tool_row_text("find", "1 match\nmore", true), "− find");
        assert_eq!(
            tool_row_text("align", "", false),
            format!("+ align  {}", tw(W::AssistRunning))
        );
        assert_eq!(pictures_chip(1), "[1 picture]");
        assert_eq!(pictures_chip(3), "[3 pictures]");
        // The scene's answer has its RAPID block for the Code tab.
        let blocks = super::super::markdown::parse(MARKDOWN_ANSWER);
        assert!(blocks.iter().any(|b| matches!(
            b,
            super::super::markdown::Block::Code { lang, text }
                if super::super::markdown::opens_in_code_tab(lang, text)
        )));
    }

    #[test]
    fn mentions_complete_and_tokens_read_short() {
        let state = crate::state::AppState::demo();
        let m = mention_matches("put @pat", &state);
        assert!(m.iter().any(|(_, n)| n == "Path_10"), "{m:?}");
        assert!(mention_matches("put path", &state).is_empty());
        let mut s = "put @pat".to_owned();
        complete_mention(&mut s, "Path_10");
        assert_eq!(s, "put @Path_10 ");
        assert_eq!(short_tokens(950), "950");
        assert_eq!(short_tokens(12_345), "12.3k");
        assert_eq!(short_tokens(1_050_000), "1.05M");
    }

    /// `@mod` and `@module:` offer `module:<name>` (M8-2a7): the station
    /// program's module here; an opened backup's modules come from the same
    /// list (`assistant::modules::names`).
    #[test]
    fn module_mentions_complete() {
        let state = crate::state::AppState::demo();
        let own = assistant::modules::names(&state);
        assert_eq!(own.len(), 1, "{own:?}");
        let want = format!("module:{}", own[0]);
        for typed in ["check @mod", "check @module:", "check @Module:"] {
            let m = mention_matches(typed, &state);
            assert_eq!(
                m.first().map(|(_, n)| n.as_str()),
                Some(want.as_str()),
                "{typed}: {m:?}"
            );
        }
        let part = &own[0][..2];
        assert!(
            mention_matches(&format!("@module:{part}"), &state)
                .iter()
                .any(|(_, n)| *n == want)
        );
        assert!(mention_matches("@module:zzz_no_such", &state).is_empty());
        assert!(
            !mention_matches("@mo", &state)
                .iter()
                .any(|(_, n)| *n == want)
        );
        let mut s = "check @mod".to_owned();
        complete_mention(&mut s, &want);
        assert_eq!(s, format!("check @{want} "));
        // What the mention sends is read back to the module's name.
        assert_eq!(assistant::modules::named(&want), Some(own[0].as_str()));
    }

    /// The meter's tip lists the station and the attachments beside the
    /// messages, not inside them (M8-2a7: `Breakdown.messages` holds
    /// neither), so its parts add up to the total.
    #[test]
    fn meter_tip_lists_the_station_beside_the_messages() {
        let b = ai_core::context::Breakdown {
            instructions: 11,
            tools: 22,
            messages: 300,
            pictures: 44,
            station: 4000,
            attachments: 55,
            deferred: 0,
        };
        let tip = meter_tip(&b, 0, 0.85);
        assert!(
            tip.starts_with(
                "Context, estimated tokens: instructions 11, tools 22, messages 300, \
                 pictures 44, the station 4000, what you attached 55. Summarized by itself at 85%."
            ),
            "{tip}"
        );
        assert!(!tip.to_lowercase().contains("of the messages"), "{tip}");
        assert_eq!(11 + 22 + 300 + 44 + 4000 + 55, b.total());
        assert!(tip.ends_with("ai.context lists every part."), "{tip}");
    }

    /// The Preferences' sent-data list: every kept chat with a log, newest
    /// first as the chat list gives them, the open chat among them.
    #[test]
    fn sent_data_prefs_list_every_kept_chat() {
        let list = vec![
            ("chat-b".to_owned(), "Second".to_owned(), "p".to_owned(), 5),
            ("chat-a".to_owned(), String::new(), "p".to_owned(), 9),
        ];
        let calls = sent_data_calls(&list);
        assert_eq!(
            calls
                .iter()
                .map(|(label, c)| (label.as_str(), c.get("id").unwrap_or_default()))
                .collect::<Vec<_>>(),
            [("Second", "chat-b"), ("chat-a", "chat-a")]
        );
        assert!(calls.iter().all(|(_, c)| c.name == "ai.sent"));
    }

    /// A documented name and its older one are the same command wherever a
    /// command is looked up by name: the same spec (kind, arguments, run
    /// function's answers), hidden from AI clients alike, in the window's
    /// list and in its list of what is refused while the assistant is off
    /// alike; `help` lists the documented name first.
    #[test]
    fn documented_names_are_looked_up_like_the_older_ones() {
        use crate::api::{self, Ctx, DOCUMENTED_NAMES};
        let rows = api::help(None).rows;
        let at = |name: &str| {
            rows.iter()
                .position(|r| r.split_whitespace().next() == Some(name))
                .unwrap_or_else(|| panic!("help does not list {name}"))
        };
        let mut app = crate::hook::AppAutomation::new(crate::state::AppState::demo());
        for (doc, old) in DOCUMENTED_NAMES {
            let (d, o) = (api::find(doc).unwrap(), api::find(old).unwrap());
            assert_eq!(d.kind, o.kind, "{doc} / {old}");
            assert_eq!(d.edits, o.edits, "{doc} / {old}");
            let params = |s: &api::Spec| {
                s.params
                    .iter()
                    .map(|p| (p.key, p.required, p.help))
                    .collect::<Vec<_>>()
            };
            assert_eq!(params(d), params(o), "{doc} / {old}");
            // Hidden from AI clients, by tool name and by the agent's rules.
            for n in [doc, old] {
                assert!(agent::spec_of(&agent::tool_name(n)).is_none(), "{n}");
            }
            assert_eq!(agent::is_reading(d), agent::is_reading(o));
            assert_eq!(agent::always_asks(d), agent::always_asks(o));
            assert_eq!(agent::tried_on_copy(d), agent::tried_on_copy(o));
            // The window runs both, and refuses both while the assistant is
            // off, or neither.
            assert!(WINDOW_COMMANDS.contains(&doc) && WINDOW_COMMANDS.contains(&old));
            assert_eq!(
                REACH_PROVIDER.contains(&doc),
                REACH_PROVIDER.contains(&old),
                "{doc} / {old}"
            );
            // Without a window, the same answer from the same run function
            // (the assistant off, in memory: nothing reaches a provider).
            let mut settings = crate::settings::Settings::in_memory();
            let mut answer = |n: &str| {
                let mut ctx = Ctx {
                    app: &mut app,
                    settings: Some(&mut settings),
                };
                api::run(&mut ctx, &Call::new(n)).map(|o| o.message)
            };
            let (a, b) = (answer(doc), answer(old));
            assert!(a.is_err(), "{doc}: {a:?}");
            assert_eq!(a, b, "{doc} / {old}");
            // help: the documented name first, the older one points at it.
            assert!(at(doc) < at(old), "{doc} before {old}");
            assert!(
                o.summary
                    .to_ascii_lowercase()
                    .starts_with(&format!("same as {doc}")),
                "{old}: {}",
                o.summary
            );
            assert!(!d.summary.to_ascii_lowercase().contains("same as"));
        }
        // The test is refused while off, both names (the window's list).
        assert!(REACH_PROVIDER.contains(&"ai.provider.test"));
        assert!(WINDOW_COMMANDS.contains(&"ai.instructions"));
    }

    #[test]
    fn a_declined_request_comes_back_into_the_input() {
        let mut input = "  ".to_owned();
        give_back(&mut input, "Put Path_10 on the table.");
        assert_eq!(input, "Put Path_10 on the table.");
        // Typed in the meantime: kept, after the words that came back.
        let mut input = "and check it".to_owned();
        give_back(&mut input, "Put Path_10 on the table.");
        assert_eq!(input, "Put Path_10 on the table.\nand check it");
    }

    /// After Enter: the words come back only when the question ran and was
    /// refused; one queued behind a backup's background edit is still to be
    /// sent, so the input stays empty (else a second Enter sends it twice).
    #[test]
    fn a_queued_question_does_not_come_back() {
        // Ran and refused: the pictures all still attached.
        assert!(words_come_back(2, 2, false));
        // Ran and sent: the panel let go of them.
        assert!(!words_come_back(2, 0, false));
        // Queued: not run yet, the pictures wait with it.
        assert!(!words_come_back(2, 2, true));
        // No pictures: nothing tells a refusal apart here.
        assert!(!words_come_back(0, 0, false));
    }

    /// A declined request's pictures come back after those attached since,
    /// never more than one message takes; the rest are counted.
    #[test]
    fn declined_pictures_come_back_within_the_count() {
        use crate::assistant::pictures::{MAX_PICTURES, Picture};
        let one = |n: usize| {
            Picture::from_bytes(&format!("p{n}.png"), &crate::imgsize::samples::png(4, 3)).unwrap()
        };
        let mut attach: Vec<Picture> = (0..2).map(one).collect();
        let back: Vec<Picture> = (10..10 + MAX_PICTURES).map(one).collect();
        assert_eq!(attach_back(&mut attach, back), 2);
        assert_eq!(attach.len(), MAX_PICTURES);
        // The ones attached since stay first.
        assert_eq!(
            (attach[0].name.as_str(), attach[1].name.as_str()),
            ("p0.png", "p1.png")
        );
        assert_eq!(attach[2].name, "p10.png");
        // Room for all: none left out.
        let mut attach = vec![one(0)];
        assert_eq!(attach_back(&mut attach, vec![one(1), one(2)]), 0);
        assert_eq!(attach.len(), 3);
    }
}
