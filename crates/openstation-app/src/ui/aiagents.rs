//! The assistant's subagents in the window (M8 stage 5): each subagent's
//! collapsible row in the Assistant panel (its kind and task, a spinner
//! while it works, its tool calls when opened, its answer), and the
//! `aiagents` verification scene. Every subagent runs on a thread of its
//! own, never the window's ([`crate::assistant::agents`]).

use super::OpenStationApp;
use crate::api::Call;
use crate::i18n::{WorkText as W, fill, tw};
use eframe::egui;

/// What a subagent's row shows.
pub(super) struct AgentRow<'a> {
    pub(super) kind: &'a str,
    pub(super) task: &'a str,
    pub(super) steps: &'a [String],
    pub(super) summary: &'a str,
    pub(super) failed: bool,
}

impl AgentRow<'_> {
    /// Still working: no answer yet, and it did not fail.
    fn running(&self) -> bool {
        self.summary.is_empty() && !self.failed
    }

    /// The row as one line of text (the window test reads it):
    /// `Subagent <kind>: <task> | <n> tool calls | <answer's first line>`.
    pub(super) fn line(&self) -> String {
        let status = if self.running() {
            tw(W::AssistAgentRunning).to_owned()
        } else if self.failed {
            fill(tw(W::AssistAgentFailed), &[self.summary])
        } else {
            self.summary.lines().next().unwrap_or_default().to_owned()
        };
        format!(
            "{} | {} | {status}",
            fill(
                tw(W::AssistAgentRow),
                &[self.kind, &crate::assistant::short(self.task, 120)]
            ),
            fill(tw(W::AssistAgentSteps), &[&self.steps.len().to_string()])
        )
    }
}

/// A subagent's row in the transcript at place `i`: one line until opened,
/// then its tool calls; its answer under it once it came, as Markdown like
/// the chat's own answers (`md`; a click on its Copy or Open in Code tab
/// goes to `act`).
pub(super) fn agent_row(
    ui: &mut egui::Ui,
    i: usize,
    row: &AgentRow<'_>,
    md: &mut super::markdown::MdView,
    act: &mut Option<super::markdown::MdAct>,
) -> egui::Response {
    let v = ui.visuals().clone();
    ui.vertical(|ui| {
        let title = fill(
            tw(W::AssistAgentRow),
            &[row.kind, &crate::assistant::short(row.task, 120)],
        );
        let color = if row.failed {
            v.error_fg_color
        } else {
            v.text_color()
        };
        let id = ui.make_persistent_id(("assistant_agent", i));
        let mut state =
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
        // The header on one line: the arrow, a spinner while it works and the
        // title cut with "…" to the panel's width (a long task must never
        // make the panel wider than its dock; the whole title is in the
        // hover text). Its tool calls open under it, not beside it.
        let header = ui
            .horizontal(|ui| {
                state.show_toggle_button(ui, egui::collapsing_header::paint_default_icon);
                if row.running() {
                    ui.add(egui::Spinner::new().size(11.0));
                }
                ui.add(
                    egui::Label::new(egui::RichText::new(title.as_str()).small().color(color))
                        .truncate()
                        .sense(egui::Sense::click()),
                )
            })
            .inner;
        if header.clicked() {
            state.toggle(ui);
        }
        let header = header.on_hover_text(format!("{title}\n{}", tw(W::AssistAgentTip)));
        state.show_body_indented(&header, ui, |ui| {
            ui.label(
                egui::RichText::new(fill(
                    tw(W::AssistAgentSteps),
                    &[&row.steps.len().to_string()],
                ))
                .small()
                .weak(),
            );
            for s in row.steps {
                ui.add(
                    egui::Label::new(egui::RichText::new(s.as_str()).monospace().small().weak())
                        .truncate(),
                );
            }
        });
        if row.running() {
            ui.label(
                egui::RichText::new(tw(W::AssistAgentRunning))
                    .small()
                    .italics()
                    .weak(),
            );
        } else if row.failed {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(fill(tw(W::AssistAgentFailed), &[row.summary]))
                        .small()
                        .color(v.error_fg_color),
                )
                .wrap(),
            );
        } else if let Some(a) = md.show(ui, row.summary) {
            *act = Some(a);
        }
        header
    })
    .inner
}

impl OpenStationApp {
    /// Verification scene `--demo-menu aiagents`: in Auto mode the
    /// assistant asks two subagents in one turn (`reach-check` and
    /// `rapid-draft`); both rows work at once and each answers; the chat
    /// goes on with their summaries. A scripted provider, no network; in
    /// memory only.
    pub(super) fn agents_demo(&mut self) {
        // Only in verification runs: the user's providers are never touched.
        if !self.settings.ai.in_memory_only() {
            return;
        }
        let _ = self.settings.set_ai_enabled(true);
        netguard::set_policy(self.settings.net_policy());
        let mut p = ai_core::providers::presets().remove(0).provider;
        p.id = "demo".to_owned();
        p.auth = ai_core::providers::Auth::None;
        self.settings.ai.providers = vec![p.clone()];
        self.settings.ai.default = Some(p.id);
        self.settings.ai.mode = crate::settings::PermissionMode::Auto;
        self.set_assistant_transport(std::sync::Arc::new(demo_transport()));
        self.focus_dock_panel(super::dock::DockPanel::Assistant);
        let _ = self.run_call(&Call::new("ai.ask").with(
            "text",
            "Check that Path_10 is reachable and draft a routine that calls it twice.",
        ));
    }
}

/// The scene's scripted provider: the chat's two turns in order, and each
/// subagent's answer by the subagent that asks (its system prompt names its
/// task), whichever asks first.
fn demo_transport() -> Keyed {
    use super::assistant::canned_turn;
    use crate::assistant::agents::AGENT_TOOL;
    // The first turn: thinking (block 0), the reach check (block 1), then
    // the draft (block 2) put in before its stop.
    let first = canned_turn(
        "Two independent questions: ask a reach check and a draft at the same time.",
        "",
        Some((
            "toolu_1",
            AGENT_TOOL,
            mcp::json!({"kind": "reach-check", "task": "Is every target of Path_10 reachable? Simulate main and check reach."}),
        )),
    )
    .replace("event: message_delta", &second_call());
    Keyed {
        main: std::sync::Mutex::new(vec![
            first,
            canned_turn(
                "",
                "Path_10 is reachable everywhere, and a draft is ready: Main calls Path_10 \
                 twice. Shall I write it into the module?",
                None,
            ),
        ]),
        by_marker: vec![
            (
                "Is every target of Path_10 reachable",
                canned_turn(
                    "",
                    "All targets of Path_10 are reachable; main runs without errors.",
                    None,
                ),
            ),
            (
                "draft a routine",
                canned_turn(
                    "",
                    "```rapid\nPROC Main()\n    Path_10;\n    Path_10;\nENDPROC\n```",
                    None,
                ),
            ),
        ],
    }
}

/// The second `agent` call of the scene's first turn, as stream events put
/// in before its stop.
fn second_call() -> String {
    use mcp::json;
    let input = json!({"kind": "rapid-draft", "task": "Read the program and draft a routine that calls Path_10 twice."});
    format!(
        "event: content_block_start\ndata: {}\n\nevent: content_block_delta\ndata: {}\n\nevent: content_block_stop\ndata: {}\n\nevent: message_delta",
        json!({"type": "content_block_start", "index": 2, "content_block": {"type": "tool_use", "id": "toolu_2", "name": crate::assistant::agents::AGENT_TOOL, "input": {}}}),
        json!({"type": "content_block_delta", "index": 2, "delta": {"type": "input_json_delta", "partial_json": input.to_string()}}),
        json!({"type": "content_block_stop", "index": 2})
    )
}

/// A scripted provider that answers a request holding one of its markers
/// with that marker's answer, every other request from its queue.
struct Keyed {
    main: std::sync::Mutex<Vec<String>>,
    by_marker: Vec<(&'static str, String)>,
}

impl ai_core::http::Transport for Keyed {
    fn send(
        &self,
        req: &ai_core::http::HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<ai_core::http::HttpHead, ai_core::http::HttpError> {
        let text = String::from_utf8_lossy(&req.body);
        // A subagent's first message holds its task; the chat's requests
        // hold the subagents' tasks and answers later, so a subagent is told
        // apart by its system prompt, which says what it is.
        let helper = text.contains(crate::assistant::agents::HELPER_INTRO);
        let body = match self
            .by_marker
            .iter()
            .find(|(m, _)| helper && text.contains(m))
        {
            Some((_, answer)) => answer.clone(),
            None => {
                let Ok(mut q) = self.main.lock() else {
                    return Err(ai_core::http::HttpError::Io(
                        "the script is not readable".to_owned(),
                    ));
                };
                if q.is_empty() {
                    return Err(ai_core::http::HttpError::Io(
                        "the script has ended".to_owned(),
                    ));
                }
                q.remove(0)
            }
        };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_says_what_the_subagent_is_doing() {
        let steps = vec![
            "simulate".to_owned(),
            "reach_check paths=Path_10".to_owned(),
        ];
        let running = AgentRow {
            kind: "reach-check",
            task: "Check Path_10",
            steps: &steps,
            summary: "",
            failed: false,
        };
        assert_eq!(
            running.line(),
            "Subagent reach-check: Check Path_10 | 2 tool calls | working on a copy of the station"
        );
        let done = AgentRow {
            summary: "All reachable.\nMore.",
            ..running
        };
        assert!(done.line().ends_with("| All reachable."), "{}", done.line());
        let failed = AgentRow {
            summary: "stopped by the user",
            failed: true,
            ..running
        };
        assert!(
            failed
                .line()
                .ends_with("| did not finish: stopped by the user"),
            "{}",
            failed.line()
        );
    }
}
