//! The next start's card about a run that stopped on an error, and the
//! window that shows a crash report (docs/decisions.md, package REL-a2).
//!
//! At its start the window asks the engine for the stops not seen yet
//! (`crash.list pending=true`, from this run's diagnostics folder). When
//! there is one, a card says when OpenStation stopped and offers Save
//! diagnostics… (the File menu's), Show the report (`crash.show name=`,
//! read-only text) and OK, which marks the reports as seen. It is shown
//! with the recovery offer when both apply, above it.

use super::OpenStationApp;
use super::shell::{Command, fill};
use crate::api::{self, Call, Ctx};
use crate::diag::crash;
use crate::i18n::{WorkText as W, tw};
use eframe::egui;

/// The card and the report shown.
#[derive(Debug, Default)]
pub(super) struct CrashUi {
    /// The stops offered, newest first (report file names), while the card
    /// is up.
    card: Vec<String>,
    /// The newest offered stop's time (seconds since 1970): OK marks the
    /// reports seen until then, so a stop written after the card was
    /// filled (another OpenStation) is offered at the next start.
    card_until_s: u64,
    /// A report shown: its name and text.
    shown: Option<(String, String)>,
}

/// The file name a `crash.list` row starts with.
fn file_of(row: &str) -> &str {
    row.split("  ").next().unwrap_or(row)
}

impl OpenStationApp {
    /// Offer the stops of earlier runs not seen yet (at the start of the
    /// window; nothing when this run has no diagnostics folder).
    pub(super) fn offer_crash_reports(&mut self) {
        let mut ctx = Ctx {
            app: &mut self.automation,
            settings: Some(&mut self.settings),
        };
        let call = Call::new("crash.list").with("pending", "true");
        self.crash.card = match api::run(&mut ctx, &call) {
            Ok(o) => o.rows.iter().map(|r| file_of(r).to_owned()).collect(),
            Err(_) => Vec::new(),
        };
        self.crash.card_until_s = self
            .crash
            .card
            .iter()
            .filter_map(|f| crash::when_of(f))
            .max()
            .unwrap_or(0);
    }

    /// The card is up.
    pub(super) fn crash_card_open(&self) -> bool {
        !self.crash.card.is_empty()
    }

    /// Show a report in its window (`crash.show`, as typed in the Command
    /// line).
    fn show_crash_report(&mut self, name: &str) {
        let call = Call::new("crash.show").with("name", name);
        if let Ok(o) = self.run_call(&call) {
            self.crash.shown = Some((name.to_owned(), o.rows.join("\n")));
        }
    }

    /// OK on the card: the stops it offered are seen (not a stop written
    /// since); the card goes.
    fn crash_reports_seen(&mut self) {
        self.crash.card.clear();
        let until = std::mem::take(&mut self.crash.card_until_s);
        if let Some(dirs) = &self.automation.diag
            && let Err(e) = crash::mark_seen(&dirs.crashes(), until)
        {
            self.status = fill(tw(W::CrashCardSeenFailed), &[&e]);
        }
    }

    /// The card and the report window, while up.
    pub(super) fn crash_windows(&mut self, ctx: &egui::Context) {
        if let Some(newest) = self.crash.card.first().cloned() {
            let when = crash::when_of(&newest).map_or_else(String::new, crash::when_text);
            let count = self.crash.card.len();
            // Above the recovery offer when both are up.
            let offset = if self.recover_offer.is_some() {
                egui::vec2(0.0, -160.0)
            } else {
                egui::Vec2::ZERO
            };
            let mut answer: Option<u8> = None;
            egui::Window::new(tw(W::CrashCardTitle))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, offset)
                .show(ctx, |ui| {
                    ui.label(fill(tw(W::CrashCardText), &[&when]));
                    if count > 1 {
                        ui.label(fill(tw(W::CrashCardMore), &[&count]));
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button(tw(W::MenuSaveDiagnostics)).clicked() {
                            answer = Some(0);
                        }
                        if ui.button(tw(W::CrashCardShow)).clicked() {
                            answer = Some(1);
                        }
                        if super::kit::primary(ui, tw(W::CrashCardOk), true).clicked() {
                            answer = Some(2);
                        }
                    });
                });
            match answer {
                Some(0) => self.run_command(ctx, Command::SaveDiagnostics),
                Some(1) => self.show_crash_report(&newest),
                Some(2) => self.crash_reports_seen(),
                _ => {}
            }
        }
        if let Some((name, text)) = &self.crash.shown {
            let mut open = true;
            let mut close = false;
            egui::Window::new(fill(tw(W::CrashReportTitle), &[name]))
                .id(egui::Id::unique("openstation_crash_report"))
                .open(&mut open)
                .default_size([640.0, 420.0])
                .show(ctx, |ui| {
                    egui::ScrollArea::both().max_height(380.0).show(ui, |ui| {
                        // Read-only: the text can be selected and copied.
                        ui.add(
                            egui::TextEdit::multiline(&mut text.as_str())
                                .code_editor()
                                .desired_width(f32::INFINITY),
                        );
                    });
                    if ui.button(tw(W::CrashReportClose)).clicked() {
                        close = true;
                    }
                });
            if !open || close {
                self.crash.shown = None;
            }
        }
    }
}
