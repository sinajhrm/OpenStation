//! AI applications in the window (M8): what MCP clients ask of it.
//!
//! - Each tool call arrives as a [`Job`] from the local-API connection
//!   ([`crate::mcpserve`]) and goes through [`crate::agent`]: reads run at
//!   once; a change is tried on a copy and, in Ask mode, waits here as a
//!   **change card** (what changes, where things end up drawn in the 3D
//!   view, Apply / Skip); a missing or unclear value becomes a **question
//!   card** when the client cannot ask the user itself; `view` takes a
//!   picture of the 3D view.
//! - Every command an AI client runs shows in the Command line, as typed
//!   ones do, and is one undo step.
//! - Preferences, AI applications: on/off, Plan / Ask / Auto, who called,
//!   and adding OpenStation to Claude Code, Claude Desktop, VS Code, Codex
//!   or Cursor (through the engine: `mcp.serve`, `mcp.mode`, `mcp.setup`).

use super::OpenStationApp;
use super::shell::fill;
use crate::agent::{self, Approval, Env, Next};
use crate::api::{self, Call, Ctx};
use crate::i18n::{WorkText as W, tw};
use crate::mcpserve::Job;
use crate::mcpserve::setup::Client;
use crate::settings::PermissionMode;
use eframe::egui;
use glam::DVec2;
use mcp::{Map, Question, ToolCall, ToolReply, ToolResult, Value, json};
use std::collections::{HashSet, VecDeque};
use std::sync::mpsc::Sender;

/// Longest side of a picture of the 3D view sent to a client (pixels):
/// enough to see the work, small enough to send.
const MAX_PICTURE: usize = 1024;

/// One field of a question card.
#[derive(Debug, Clone, PartialEq)]
enum Field {
    Text(String),
    Number(f64),
    Integer(i64),
    Flag(bool),
    Choice(Vec<String>, usize),
}

/// A question's form: its key, and its fields by property name (with
/// the label shown: the property's title, else its name).
#[derive(Debug, Clone, PartialEq)]
struct Form {
    key: String,
    message: String,
    fields: Vec<(String, String, Field)>,
}

impl Form {
    fn of(q: &Question) -> Self {
        let mut fields = Vec::new();
        if let Some(props) = q.schema.get("properties").and_then(Value::as_object) {
            for (name, p) in props {
                let field = if let Some(e) = p.get("enum").and_then(Value::as_array) {
                    let words: Vec<String> = e
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect();
                    let at = p
                        .get("default")
                        .and_then(Value::as_str)
                        .and_then(|d| words.iter().position(|w| w == d))
                        .unwrap_or(0);
                    Field::Choice(words, at)
                } else {
                    match p.get("type").and_then(Value::as_str) {
                        Some("number") => {
                            Field::Number(p.get("default").and_then(Value::as_f64).unwrap_or(0.0))
                        }
                        Some("integer") => {
                            Field::Integer(p.get("default").and_then(Value::as_i64).unwrap_or(0))
                        }
                        Some("boolean") => {
                            Field::Flag(p.get("default").and_then(Value::as_bool).unwrap_or(false))
                        }
                        _ => Field::Text(
                            p.get("default")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_owned(),
                        ),
                    }
                };
                let label = p
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or(name)
                    .to_owned();
                fields.push((name.clone(), label, field));
            }
        }
        Self {
            key: q.key.clone(),
            message: q.message.clone(),
            fields,
        }
    }

    /// The answer as an elicitation result.
    fn answer(&self) -> Value {
        let mut content = Map::new();
        for (name, _, f) in &self.fields {
            let v = match f {
                Field::Text(s) => json!(s),
                Field::Number(n) => json!(n),
                Field::Integer(n) => json!(n),
                Field::Flag(b) => json!(b),
                Field::Choice(words, at) => json!(words.get(*at).cloned().unwrap_or_default()),
            };
            content.insert(name.clone(), v);
        }
        json!({"action": "accept", "content": content})
    }
}

/// What waits for the user.
enum Card {
    /// A change to apply or skip.
    Approve {
        approval: Approval,
        reply: Sender<ToolReply>,
        trust: bool,
    },
    /// Questions to answer.
    Ask {
        forms: Vec<Form>,
        tool: ToolCall,
        reply: Sender<ToolReply>,
    },
    /// The built-in assistant asks to remember something (Ask mode,
    /// M8-5a2): Keep runs the engine's memory command, Skip writes nothing
    /// ([`OpenStationApp::remember_answer`]).
    Remember {
        proposal: crate::assistant::memory::Proposal,
        reply: Sender<ToolReply>,
    },
}

/// A card's title.
fn card_title(card: &Card) -> &'static str {
    match card {
        Card::Approve { .. } => tw(W::McpCardTitle),
        Card::Ask { .. } => tw(W::McpAskTitle),
        Card::Remember { .. } => tw(W::AssistRememberTitle),
    }
}

/// A picture of the 3D view waiting for its frame.
struct Capture {
    reply: Sender<ToolReply>,
    /// Frames to draw first (the camera moved).
    frames: u8,
}

/// The window's side of AI applications.
#[derive(Default)]
pub(super) struct AiUi {
    cards: VecDeque<Card>,
    capture: Option<Capture>,
    /// Clients whose changes apply without asking until the window closes.
    trusted: HashSet<String>,
    /// The application whose settings are shown in Preferences.
    setup: Option<(Client, Vec<String>, bool)>,
    /// A Write button pressed once (asks to be sure).
    write_armed: Option<Client>,
    /// Scroll Preferences to this section once (`--preferences-ai`).
    pub(super) scroll_here: bool,
}

impl AiUi {
    /// A picture of the 3D view is waiting for its frames.
    pub(super) fn capturing(&self) -> bool {
        self.capture.is_some()
    }

    /// Nothing waiting; Preferences scrolled to AI applications once when
    /// asked.
    pub(super) fn scrolled(scroll_here: bool) -> Self {
        Self {
            scroll_here,
            ..Self::default()
        }
    }
}

impl OpenStationApp {
    /// MCP tool calls and resource reads waiting: each frame.
    pub(super) fn serve_mcp(&mut self) {
        let mut jobs = Vec::new();
        if let Some(s) = self.api.as_ref() {
            while let Some(j) = s.try_next_job() {
                jobs.push(j);
            }
        }
        for j in jobs {
            self.mcp_job(j);
        }
    }

    fn mcp_job(&mut self, job: Job) {
        self.api_served += 1;
        self.api_last_t = self.egui.input(|i| i.time);
        match job {
            Job::Resource { uri, reply } => {
                let _ = reply.send(agent::read_resource(&mut self.automation, &uri));
            }
            Job::Tool { call, reply } => {
                let mut mode = self.settings.ai_mode();
                if mode == PermissionMode::Ask && self.ai.trusted.contains(&call.client) {
                    mode = PermissionMode::Auto;
                }
                let env = Env { mode, window: true };
                let next = agent::call(&mut self.automation, &env, &call);
                self.mcp_next(next, reply);
            }
        }
    }

    pub(super) fn mcp_next(&mut self, next: Next, reply: Sender<ToolReply>) {
        match next {
            Next::Reply(r) => {
                let _ = reply.send(r);
            }
            // A collision check runs in the background as a typed one does
            // (building the scene and sweeping a run can take long); the
            // client gets its answer when it ends.
            Next::Run { call, changes } if api::collision_check_in_background(&call) => {
                let asked = call.clone();
                let _ = self.collision_check_then(
                    &call,
                    // It changes nothing: no `after_change` (which would
                    // put the run and its new report aside).
                    Box::new(move |_: &mut OpenStationApp, r| {
                        let _ = reply.send(ToolReply::Done(agent::result_of(&asked, &r, &changes)));
                    }),
                );
            }
            Next::Run { call, changes } => self.mcp_run_reply(&call, &changes, reply),
            Next::Approve(approval) => {
                self.ai.cards.push_back(Card::Approve {
                    approval,
                    reply,
                    trust: false,
                });
                self.egui.request_repaint();
            }
            Next::AskHere { questions, tool } => {
                self.ai.cards.push_back(Card::Ask {
                    forms: questions.iter().map(Form::of).collect(),
                    tool,
                    reply,
                });
                self.egui.request_repaint();
            }
            Next::Capture { view, fit } => self.mcp_capture(&view, fit.as_deref(), reply),
        }
    }

    /// Cards waiting for the user.
    pub(super) fn ai_cards_waiting(&self) -> usize {
        self.ai.cards.len()
    }

    /// The titles of the cards waiting, first first.
    pub(super) fn ai_card_titles(&self) -> Vec<String> {
        self.ai
            .cards
            .iter()
            .map(|c| card_title(c).to_owned())
            .collect()
    }

    /// The built-in assistant's memory write waits for the user's Keep
    /// (M8-5a2): a Remember card; its answer goes to `reply`.
    pub(super) fn remember_card(
        &mut self,
        proposal: crate::assistant::memory::Proposal,
        reply: Sender<ToolReply>,
    ) {
        self.ai.cards.push_back(Card::Remember { proposal, reply });
        self.egui.request_repaint();
    }

    /// Take away the cards of `client` (the assistant stopped): nobody
    /// waits for them any more.
    pub(super) fn drop_cards_of(&mut self, client: &str) {
        self.ai.cards.retain(|c| match c {
            Card::Approve { approval, .. } => approval.client != client,
            Card::Ask { tool, .. } => tool.client != client,
            // Only the built-in assistant remembers.
            Card::Remember { .. } => client != crate::assistant::CLIENT,
        });
    }

    /// Run an AI client's command ([`Self::mcp_run`]) and send the reply: at
    /// once, or for a station's `simulate` when its collision check, run in
    /// the background, has ended, or for a station backup command (asked
    /// for and approved) when its file work, run in the background as a
    /// typed one does, has ended.
    fn mcp_run_reply(&mut self, call: &Call, changes: &[String], reply: Sender<ToolReply>) {
        if call.name.eq_ignore_ascii_case("simulate") && self.automation.state.cell.is_none() {
            self.mcp_station_run(call, changes, reply);
        } else if api::backup_in_background(call) {
            let asked = call.clone();
            let changes = changes.to_vec();
            let _ = self.start_backup_call(
                call,
                Box::new(move |app: &mut OpenStationApp, r| {
                    app.after_change();
                    let _ = reply.send(ToolReply::Done(agent::result_of(&asked, &r, &changes)));
                }),
            );
        } else {
            let r = self.mcp_run(call, changes);
            let _ = reply.send(ToolReply::Done(r));
        }
    }

    /// An AI client's `simulate` of a station: the engine's run (so the
    /// client gets its result), then its collision check (D24) in the
    /// background as the window's own runs have it, never on a frame; the
    /// client's answer holds both, as the engine's `simulate` says them. It
    /// changes nothing, so no `after_change` (which would put the run and
    /// the report of its check aside): the window shows both.
    fn mcp_station_run(&mut self, call: &Call, changes: &[String], reply: Sender<ToolReply>) {
        let (result, check) = self.engine_station_run(call);
        self.after_call(call, &result);
        if !check {
            let _ = reply.send(ToolReply::Done(agent::result_of(call, &result, changes)));
            return;
        }
        let asked = call.clone();
        let changes = changes.to_vec();
        // A run that stopped on a program error is checked too (the robot
        // moved until then); its error says what the check found. When a
        // check is running, this one waits for it.
        self.check_station_run_when_free(Box::new(move |_: &mut OpenStationApp, checked| {
            let found = match checked {
                Ok(c) => format!("; {}", c.message),
                Err(e) => format!("; no collision check: {}", e.message),
            };
            let r = match result {
                Ok(ran) => Ok(api::Outcome::say(format!("{}{found}", ran.message))),
                Err(e) => Err(api::ApiError::new(format!("{}{found}", e.message))),
            };
            let _ = reply.send(ToolReply::Done(agent::result_of(&asked, &r, &changes)));
        }));
    }

    /// Run an AI client's command as typed ones run (shown in the Command
    /// line, one undo step), and say what it did.
    fn mcp_run(&mut self, call: &Call, changes: &[String]) -> ToolResult {
        let r = if call.name.eq_ignore_ascii_case("simulate") {
            // The engine's run, so the client gets the result (the window
            // plays a run back from its own Simulate). A station's goes
            // through `mcp_station_run`: here only an opened backup's.
            // With the user's hooks (`simulation.finished`, M8-5b2).
            let mut ctx = Ctx {
                app: &mut self.automation,
                settings: Some(&mut self.settings),
            };
            let (r, ran) = api::run_hooked_parts(&mut ctx, call);
            self.after_call(call, &r);
            self.after_hook_runs(ran);
            r
        } else {
            self.run_call(call)
        };
        // Only a command that may change something makes the window catch
        // up (`after_change` puts the station's last run and its collision
        // report aside): a read keeps them, as `after_call` has it.
        if api::find(&call.name).is_none_or(|s| s.edits) {
            self.after_change();
        }
        agent::result_of(call, &r, changes)
    }

    /// Take a picture of the 3D view (turned to `view`, fitted to `fit`
    /// first, unless `current`) after a few frames; it comes to `reply`.
    pub(super) fn mcp_capture(&mut self, view: &str, fit: Option<&str>, reply: Sender<ToolReply>) {
        let ctx = self.egui.clone();
        if let Some(names) = fit {
            // Fit to what was named, whatever kind it is.
            let picked = ["objects", "paths", "targets"]
                .iter()
                .any(|k| self.run_call(&Call::new("select").with(k, names)).is_ok());
            if picked
                && let Some(cmd) = super::keys::ALL
                    .iter()
                    .copied()
                    .find(|c| c.id() == "view.fit_selected")
            {
                self.run_command(&ctx, cmd);
            }
        }
        if view != "current"
            && let Some(cmd) = super::keys::ALL
                .iter()
                .copied()
                .find(|c| c.id() == format!("view.{view}"))
        {
            self.run_command(&ctx, cmd);
        }
        self.ai.capture = Some(Capture { reply, frames: 3 });
        ctx.request_repaint();
    }

    /// After the frame is drawn: take a picture someone waits for.
    pub(super) fn mcp_capture_tick(&mut self, ctx: &egui::Context) {
        let Some(c) = self.ai.capture.as_mut() else {
            return;
        };
        if c.frames > 0 {
            c.frames -= 1;
            ctx.request_repaint();
            return;
        }
        let Some(c) = self.ai.capture.take() else {
            return;
        };
        let rect = self.viewport_rect;
        let ppp = ctx.pixels_per_point();
        let reply = c.reply;
        ctx.request_screenshot(move |image| {
            let part = if rect.is_positive() {
                image.region(&rect, Some(ppp))
            } else {
                (*image).clone()
            };
            let small = shrink(&part, MAX_PICTURE);
            let [w, h] = small.resolution();
            let r = match crate::shot::encode_png_small(w, h, small.as_raw()) {
                Ok(png) => ToolResult::text(fill(tw(W::McpPicture), &[&w, &h])).with_png(&png),
                Err(e) => ToolResult::error(e.to_string()),
            };
            let _ = reply.send(ToolReply::Done(r));
        });
        ctx.request_repaint();
    }

    /// The see-through ends of the change waiting for the user.
    pub(super) fn mcp_overlay(&self, ui: &egui::Ui, rect: egui::Rect, vp: DVec2) {
        let Some(Card::Approve { approval, .. }) = self.ai.cards.front() else {
            return;
        };
        let painter = ui.painter_at(rect);
        let camera = &self.automation.state.camera;
        for p in approval.poses.iter().take(200) {
            super::snapview::draw_frame(&painter, camera, vp, rect, *p, 22.0, None);
        }
    }

    /// The card of the first request waiting.
    pub(super) fn mcp_cards(&mut self, ctx: &egui::Context) {
        let total = self.ai.cards.len();
        let Some(card) = self.ai.cards.front_mut() else {
            return;
        };
        let mut done: Option<bool> = None; // Some(true) apply/answer, Some(false) skip/cancel
        // The built-in assistant's card: "Apply all in this chat" (M8-2a7).
        let mut all = false;
        let title = card_title(card);
        egui::Window::new(title)
            .id(egui::Id::unique("openstation_ai_card"))
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            // Over the 3D view's right edge, not the panels.
            .anchor(
                egui::Align2::RIGHT_TOP,
                egui::vec2(
                    -(ctx.content_rect().right() - self.viewport_rect.right()).max(0.0) - 12.0,
                    self.viewport_rect.top().max(60.0) + 56.0,
                ),
            )
            .show(ctx, |ui| {
                if total > 1 {
                    ui.label(
                        egui::RichText::new(fill(tw(W::McpQueue), &[&1, &total]))
                            .small()
                            .weak(),
                    );
                }
                match card {
                    Card::Approve {
                        approval, trust, ..
                    } => {
                        let who = if approval.client.is_empty() {
                            "An AI application".to_owned()
                        } else {
                            approval.client.clone()
                        };
                        ui.strong(fill(tw(W::McpWantsTo), &[&who]));
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(approval.call.to_text()).monospace(),
                            )
                            .wrap(),
                        );
                        ui.add_space(4.0);
                        if approval.files {
                            ui.colored_label(ui.visuals().warn_fg_color, tw(W::McpFiles));
                            // What a source-mode command would change (a
                            // file's lines, a branch, a commit's files).
                            let detail = approval.detail_rows();
                            if !detail.is_empty() {
                                egui::ScrollArea::vertical()
                                    .id_salt("mcp-card-detail")
                                    .max_height(220.0)
                                    .show(ui, |ui| {
                                        for r in detail.iter().take(60) {
                                            ui.label(egui::RichText::new(*r).monospace());
                                        }
                                        if detail.len() > 60 {
                                            ui.label(fill(tw(W::McpMore), &[&(detail.len() - 60)]));
                                        }
                                    });
                            }
                        } else {
                            ui.label(egui::RichText::new(tw(W::McpChanges)).small());
                            egui::ScrollArea::vertical()
                                .max_height(170.0)
                                .show(ui, |ui| {
                                    for r in approval.rows.iter().take(40) {
                                        ui.label(format!("• {r}"));
                                    }
                                    if approval.rows.len() > 40 {
                                        ui.label(fill(
                                            tw(W::McpMore),
                                            &[&(approval.rows.len() - 40)],
                                        ));
                                    }
                                });
                            if !approval.poses.is_empty() {
                                ui.label(egui::RichText::new(tw(W::McpPreviewHint)).small().weak());
                            }
                        }
                        ui.add_space(4.0);
                        // The built-in assistant's card (M8-2a7): "Always
                        // allow <command>" (an allow rule, where one can
                        // cover it) in place of trusting the client, and
                        // "Apply all in this chat".
                        let assistant = approval.client == crate::assistant::CLIENT;
                        if assistant && !approval.files {
                            if api::find(&approval.call.name).is_some_and(agent::allow_rule_applies)
                            {
                                ui.checkbox(
                                    trust,
                                    fill(tw(W::AssistAlwaysAllow), &[&approval.call.name]),
                                )
                                .on_hover_text(tw(W::AssistAlwaysAllowTip));
                            }
                        } else if !approval.client.is_empty() && !approval.files {
                            ui.checkbox(trust, fill(tw(W::McpTrust), &[&approval.client]));
                        }
                        ui.horizontal(|ui| {
                            if super::kit::primary(ui, tw(W::McpApply), true).clicked() {
                                done = Some(true);
                            }
                            if assistant
                                && !approval.files
                                && ui
                                    .button(tw(W::AssistApplyAll))
                                    .on_hover_text(tw(W::AssistApplyAllTip))
                                    .clicked()
                            {
                                all = true;
                            }
                            if ui.button(tw(W::McpSkip)).clicked() {
                                done = Some(false);
                            }
                        });
                    }
                    Card::Ask { forms, .. } => {
                        for form in forms.iter_mut() {
                            ui.add(
                                egui::Label::new(egui::RichText::new(&form.message).strong())
                                    .wrap(),
                            );
                            for (name, label, f) in &mut form.fields {
                                ui.horizontal(|ui| {
                                    ui.label(label.as_str());
                                    match f {
                                        Field::Text(s) => {
                                            ui.text_edit_singleline(s);
                                        }
                                        Field::Number(n) => {
                                            ui.add(super::kit::num(n));
                                        }
                                        Field::Integer(n) => {
                                            ui.add(super::kit::num(n));
                                        }
                                        Field::Flag(b) => {
                                            ui.checkbox(b, "");
                                        }
                                        Field::Choice(words, at) => {
                                            let shown = words.get(*at).cloned().unwrap_or_default();
                                            egui::ComboBox::from_id_salt((
                                                form.key.as_str(),
                                                name.as_str(),
                                            ))
                                            .selected_text(shown)
                                            .show_ui(
                                                ui,
                                                |ui| {
                                                    for (i, w) in words.iter().enumerate() {
                                                        ui.selectable_value(at, i, w);
                                                    }
                                                },
                                            );
                                        }
                                    }
                                });
                            }
                            ui.add_space(4.0);
                        }
                        ui.horizontal(|ui| {
                            if super::kit::primary(ui, tw(W::McpAnswer), true).clicked() {
                                done = Some(true);
                            }
                            if ui.button(tw(W::McpCancel)).clicked() {
                                done = Some(false);
                            }
                        });
                    }
                    // The assistant asks to remember (M8-5a2).
                    Card::Remember { proposal, .. } => {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(fill(
                                    tw(W::AssistRememberWants),
                                    &[&proposal.describe()],
                                ))
                                .strong(),
                            )
                            .wrap(),
                        );
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(tw(W::AssistRememberHint))
                                    .small()
                                    .weak(),
                            )
                            .wrap(),
                        );
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if super::kit::primary(ui, tw(W::AssistRememberKeep), true).clicked() {
                                done = Some(true);
                            }
                            if ui.button(tw(W::McpSkip)).clicked() {
                                done = Some(false);
                            }
                        });
                    }
                }
            });
        if all {
            self.apply_all_assistant_cards();
        } else if let Some(yes) = done {
            self.answer_first_card(yes);
        }
    }

    /// "Apply all in this chat" on the built-in assistant's card (M8-2a7):
    /// through the engine (`ai.allow all=true`, shown in the Command line),
    /// then this card and every change card of the assistant waiting are
    /// applied; a file command's card still waits (files always ask).
    pub(super) fn apply_all_assistant_cards(&mut self) {
        self.run_calls(vec![Call::new("ai.allow").with("all", true)]);
        while let Some(at) = self.ai.cards.iter().position(|c| {
            matches!(c, Card::Approve { approval, .. }
                if approval.client == crate::assistant::CLIENT && !approval.files)
        }) {
            if let Some(card) = self.ai.cards.remove(at) {
                self.ai.cards.push_front(card);
            }
            self.answer_first_card(true);
        }
    }

    /// The first card's answer: Apply / Answer (`yes`) or Skip / Cancel,
    /// as its buttons give it.
    pub(super) fn answer_first_card(&mut self, yes: bool) {
        let Some(card) = self.ai.cards.pop_front() else {
            return;
        };
        match card {
            Card::Approve {
                approval,
                reply,
                trust,
            } => {
                if yes {
                    if trust && approval.client == crate::assistant::CLIENT {
                        // "Always allow <command>": a rule, through the
                        // engine (M8-2a7).
                        self.run_calls(vec![
                            Call::new("ai.allow").with("name", approval.call.name.as_str()),
                        ]);
                    } else if trust {
                        self.ai.trusted.insert(approval.client.clone());
                    }
                    // A station backup command has only started: the
                    // status bar shows its task, then its own sentence.
                    let background = api::backup_in_background(&approval.call);
                    self.mcp_run_reply(&approval.call, &approval.rows, reply);
                    if !background {
                        self.status =
                            fill(tw(W::McpApplied), &[&approval.client, &approval.call.name]);
                    }
                } else {
                    self.status = fill(tw(W::McpSkipped), &[&approval.call.to_text()]);
                    let _ = reply.send(ToolReply::Done(agent::skipped_result(&approval.call)));
                }
            }
            Card::Ask {
                forms,
                mut tool,
                reply,
            } => {
                for f in &forms {
                    let a = if yes {
                        f.answer()
                    } else {
                        json!({"action": "cancel"})
                    };
                    tool.answers.insert(f.key.clone(), a);
                }
                let mut mode = self.settings.ai_mode();
                if mode == PermissionMode::Ask && self.ai.trusted.contains(&tool.client) {
                    mode = PermissionMode::Auto;
                }
                // The built-in assistant's call runs in its chat's mode, its
                // allow rules and "Apply all in this chat" counted (M8-2a7).
                if tool.client == crate::assistant::CLIENT {
                    mode = self.assistant_call_mode(&tool);
                }
                let env = Env { mode, window: true };
                // The built-in assistant's question comes back to its own
                // rules (source mode's commands are offered to it alone;
                // another client's call never named one of them, so it
                // never reached a question).
                let next = if tool.client == crate::assistant::CLIENT {
                    agent::assistant_call(&mut self.automation, &env, &tool)
                } else {
                    agent::call(&mut self.automation, &env, &tool)
                };
                self.mcp_next(next, reply);
            }
            // Keep or Skip (M8-5a2).
            Card::Remember { proposal, reply } => {
                let r = self.remember_answer(&proposal, yes);
                let _ = reply.send(ToolReply::Done(r));
            }
        }
    }

    /// Start, stop or retune the local API as the preferences say (MCP
    /// shares its port and key).
    pub(super) fn sync_api(&mut self) {
        let need = self.settings.api_server() || self.settings.mcp_server();
        if need && self.api.is_none() && self.smoke == super::SmokeMode::Off {
            self.start_api();
        } else if !need && self.api.is_some() && self.smoke == super::SmokeMode::Off {
            self.api = None;
            self.api_error = None;
        }
        if let Some(s) = self.api.as_ref() {
            s.set_mcp(self.settings.mcp_server() || self.mcp_forced);
        }
    }

    /// After `api.serve`: when it or MCP is on, a server already listening
    /// on the port now set keeps running (only its MCP switch is set), else
    /// it starts (again) on that port; when both are off it stops. Never in
    /// verification runs.
    pub(super) fn restart_api(&mut self) {
        if self.smoke != super::SmokeMode::Off {
            return;
        }
        if self.settings.api_server() || self.settings.mcp_server() {
            let running = self.api.as_ref().map(crate::server::Server::port);
            if crate::server::needs_restart(running, self.settings.api_port()) {
                self.start_api();
            } else if let Some(s) = self.api.as_ref() {
                s.set_mcp(self.settings.mcp_server() || self.mcp_forced);
                self.status = fill(tw(W::ApiStarted), &[&s.port()]);
            }
        } else if self.api.is_some() {
            self.api = None;
            self.api_error = None;
            self.status = tw(W::ApiStopped).to_owned();
        }
    }

    /// Preferences, AI applications.
    pub(super) fn mcp_prefs(&mut self, ui: &mut egui::Ui) {
        let head = ui.strong(tw(W::McpPrefLabel));
        if std::mem::take(&mut self.ai.scroll_here) {
            head.scroll_to_me(Some(egui::Align::TOP));
        }
        let mut on = self.settings.mcp_server();
        if ui
            .checkbox(&mut on, tw(W::McpPrefOn))
            .on_hover_text(tw(W::McpPrefTip))
            .changed()
        {
            self.run_calls(vec![Call::new("mcp.serve").with("on", on)]);
            self.sync_api();
        }
        ui.horizontal(|ui| {
            ui.label(tw(W::McpModeLabel));
            let mut mode = self.settings.ai_mode();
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
                self.run_calls(vec![Call::new("mcp.mode").with("mode", mode.id())]);
            }
        });
        ui.label(
            egui::RichText::new(match self.settings.ai_mode() {
                PermissionMode::Plan => tw(W::McpModePlanTip),
                PermissionMode::Ask => tw(W::McpModeAskTip),
                PermissionMode::Auto => tw(W::McpModeAutoTip),
            })
            .small()
            .weak(),
        );
        let seen = self
            .api
            .as_ref()
            .map(|s| s.mcp_clients())
            .unwrap_or_default();
        ui.label(
            egui::RichText::new(if seen.is_empty() {
                tw(W::McpNoClients).to_owned()
            } else {
                fill(
                    tw(W::McpClients),
                    &[&seen
                        .iter()
                        .map(|s| format!("{} ({})", s.name, s.calls))
                        .collect::<Vec<_>>()
                        .join(", ")],
                )
            })
            .small(),
        );
        let mut picked: Option<Client> = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(tw(W::McpAddTo));
            for c in Client::ALL.into_iter().filter(|c| !c.microsoft()) {
                if ui.button(c.title()).clicked() {
                    picked = Some(c);
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tw(W::McpMicrosoft))
                .on_hover_text(tw(W::McpMicrosoftTip));
            for c in Client::ALL.into_iter().filter(|c| c.microsoft()) {
                if ui.button(c.title()).clicked() {
                    picked = Some(c);
                }
            }
        });
        if let Some(c) = picked {
            self.mcp_show_setup(c);
        }
        let mut write: Option<Client> = None;
        if let Some((c, lines, copied)) = self.ai.setup.as_mut() {
            let c = *c;
            let mut text = lines.iter().skip(1).cloned().collect::<Vec<_>>().join("\n");
            ui.add(
                egui::Label::new(
                    egui::RichText::new(lines.first().cloned().unwrap_or_default()).small(),
                )
                .wrap(),
            );
            // Only what is to be copied goes in the box (an application
            // OpenStation cannot reach has none).
            let copyable = !text.trim().is_empty();
            if copyable {
                ui.add(
                    egui::TextEdit::multiline(&mut text)
                        .code_editor()
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .interactive(false),
                );
            }
            ui.horizontal(|ui| {
                if copyable
                    && ui
                        .button(if *copied {
                            tw(W::McpCopied)
                        } else {
                            tw(W::McpCopy)
                        })
                        .clicked()
                {
                    ui.ctx().copy_text(text.clone());
                    *copied = true;
                }
                if c.writable() {
                    let armed = self.ai.write_armed == Some(c);
                    let label = if armed {
                        fill(tw(W::McpWriteSure), &[&c.title()])
                    } else {
                        tw(W::McpWrite).to_owned()
                    };
                    if ui.button(label).clicked() {
                        if armed {
                            write = Some(c);
                        } else {
                            self.ai.write_armed = Some(c);
                        }
                    }
                }
            });
        }
        if let Some(c) = write {
            self.ai.write_armed = None;
            self.run_calls(vec![
                Call::new("mcp.setup")
                    .with("client", c.id())
                    .with("write", true),
            ]);
        }
    }

    /// What adding OpenStation to an application takes (`mcp.setup`),
    /// shown under the buttons.
    fn mcp_show_setup(&mut self, c: Client) {
        let shown = Call::new("mcp.setup").with("client", c.id());
        let mut ctx = Ctx {
            app: &mut self.automation,
            settings: Some(&mut self.settings),
        };
        let lines = api::run(&mut ctx, &shown)
            .map(|o| {
                let mut v = vec![o.message];
                v.extend(o.rows);
                v
            })
            .unwrap_or_else(|e| vec![e.message]);
        self.ai.setup = Some((c, lines, false));
        self.ai.write_armed = None;
    }

    /// The status bar's MCP chip: on, or who called last.
    pub(super) fn mcp_status(&self, ui: &mut egui::Ui) {
        let Some(s) = self.api.as_ref().filter(|s| s.mcp_on()) else {
            return;
        };
        let text = s.mcp_clients().first().map_or_else(
            || tw(W::McpStatusOn).to_owned(),
            |c| fill(tw(W::McpStatusClient), &[&c.name]),
        );
        let mode = match self.settings.ai_mode() {
            PermissionMode::Plan => tw(W::McpModePlan),
            PermissionMode::Ask => tw(W::McpModeAsk),
            PermissionMode::Auto => tw(W::McpModeAuto),
        };
        ui.separator();
        ui.label(egui::RichText::new(text).color(ui.visuals().selection.stroke.color))
            .on_hover_text(fill(tw(W::McpStatusTip), &[&mode]));
    }

    /// Verification scenes: a change card (`aicard`) or a question card
    /// (`aiask`) as an AI client would bring them, or Preferences at AI
    /// applications with an entry shown (`aisetup`).
    pub(super) fn mcp_demo(&mut self, which: &str) {
        // Preferences at AI applications, the Windows entry shown.
        if which == "aisetup" {
            self.open_prefs(super::prefs::PrefsPage::Apps);
            self.ai.scroll_here = true;
            self.mcp_show_setup(Client::WindowsAgents);
            return;
        }
        let (tx, _rx) = std::sync::mpsc::channel();
        let tool = |name: &str, args: Value| ToolCall {
            name: name.to_owned(),
            arguments: args.as_object().cloned().unwrap_or_default(),
            answers: Map::new(),
            can_ask: false,
            client: "Claude Code".to_owned(),
        };
        let env = Env {
            mode: PermissionMode::Ask,
            window: true,
        };
        let call = match which {
            "aiask" => tool(
                "align",
                json!({"paths": "Path_10", "to": "tabel.top", "offset": 50}),
            ),
            _ => tool(
                "align",
                json!({"paths": "Path_10", "to": "Table.top", "from": "wobj_plate", "offset": 50}),
            ),
        };
        let next = agent::call(&mut self.automation, &env, &call);
        self.mcp_next(next, tx);
    }
}

/// A picture no larger than `max` pixels on its longer side: each new
/// pixel the mean of the old pixels it covers.
fn shrink(image: &egui::ColorImage, max: usize) -> egui::ColorImage {
    let [w, h] = image.resolution();
    let longest = w.max(h);
    if longest <= max || w == 0 || h == 0 {
        return image.clone();
    }
    let scale = max as f64 / longest as f64;
    let nw = ((w as f64 * scale).round() as usize).max(1);
    let nh = ((h as f64 * scale).round() as usize).max(1);
    let src = image.pixels();
    let span = |i: usize, n: usize, of: usize| {
        let a = i * of / n;
        let b = ((i + 1) * of / n).max(a + 1).min(of);
        (a, b)
    };
    let mut pixels = Vec::with_capacity(nw * nh);
    for y in 0..nh {
        let (y0, y1) = span(y, nh, h);
        for x in 0..nw {
            let (x0, x1) = span(x, nw, w);
            let mut acc = [0u32; 4];
            for yy in y0..y1 {
                for p in &src[yy * w + x0..yy * w + x1] {
                    for (a, v) in acc.iter_mut().zip(p.to_array()) {
                        *a += u32::from(v);
                    }
                }
            }
            let n = u32::try_from((y1 - y0) * (x1 - x0)).unwrap_or(1).max(1);
            let c = |i: usize| u8::try_from(acc[i] / n).unwrap_or(255);
            pixels.push(egui::Color32::from_rgba_premultiplied(
                c(0),
                c(1),
                c(2),
                c(3),
            ));
        }
    }
    egui::ColorImage::new([nw, nh], pixels)
}
