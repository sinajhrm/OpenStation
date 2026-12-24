//! Unsaved work: the window's title says so ("*"), leaving it — quitting,
//! a new station, opening another, closing a backup — asks first (Save,
//! Don't save, Cancel), and a copy is kept now and then and offered back
//! after a run that did not end normally (`crate::recovery`).
//!
//! Verification runs (`--smoke`, `--smoke-shot`) never ask and keep no
//! copy: they must close by themselves and leave the user's files alone.

use super::shell::{Command, fill};
use super::{OpenStationApp, SmokeMode};
use crate::i18n::{WorkText as W, tw};
use crate::recovery::{self, Recovery};
use eframe::egui;
use std::path::PathBuf;

/// What waits for the answer about unsaved work.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Pending {
    /// Close the window.
    Quit,
    /// A command that replaces the station.
    Run(Command),
    /// Open a station file or a backup in place of what is open.
    Open(PathBuf),
}

impl OpenStationApp {
    /// The name of what is open, for the title and the question.
    pub(super) fn document_name(&self) -> String {
        let state = &self.automation.state;
        if let Some(p) = &state.station_path {
            return p.file_name().map_or_else(
                || p.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
        }
        if let Some(name) = &state.station_name {
            return name.clone();
        }
        if let Some(cell) = &state.cell {
            return cell.origin.file_name().map_or_else(
                || cell.origin.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
        }
        crate::i18n::te(crate::i18n::EditText::TitleDemo).to_owned()
    }

    /// Whether leaving the work now must ask first.
    fn must_ask(&self) -> bool {
        self.smoke == SmokeMode::Off && !self.leave_ok && self.automation.state.is_dirty()
    }

    /// Ask before `p` when there is unsaved work: true when it waits for
    /// the answer (the caller stops), false to go on now.
    pub(super) fn ask_first(&mut self, p: Pending) -> bool {
        if self.must_ask() {
            self.pending = Some(p);
            true
        } else {
            false
        }
    }

    /// Once per frame: the window title, the close button, the autosave.
    pub(super) fn guard_frame(&mut self, ctx: &egui::Context) {
        let dirty = self.automation.state.is_dirty();
        let title = format!(
            "{}{} — OpenStation",
            if dirty { "* " } else { "" },
            self.document_name()
        );
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.must_ask() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.pending = Some(Pending::Quit);
            } else if let Some(r) = &self.recovery {
                // Leaving on purpose: no copy is needed any more.
                r.clear();
            }
        }
        // A copy of unsaved station work now and then.
        if let Some(r) = &self.recovery
            && dirty
            && self.last_autosave.elapsed() >= recovery::INTERVAL
        {
            self.last_autosave = std::time::Instant::now();
            if let Ok(text) = crate::archive::save_text(&self.automation.state)
                && let Err(e) = r.save(&text)
            {
                self.status = fill(tw(W::AutosaveFailed), &[&e]);
            }
        }
    }

    /// The work was saved: what is open matches the file, no copy needed.
    pub(super) fn saved_now(&mut self) {
        self.automation.state.mark_saved();
        if let Some(r) = &self.recovery {
            r.clear();
        }
    }

    /// Save the station file (`.ostation`), as File ▸ Save station does.
    /// True when it was saved.
    fn save_for_leaving(&mut self, ctx: &egui::Context) -> bool {
        self.run_command(ctx, Command::Save);
        !self.automation.state.is_dirty()
    }

    /// Do what waited, the work saved or left.
    fn go_on(&mut self, ctx: &egui::Context, p: Pending) {
        self.leave_ok = true;
        match p {
            Pending::Quit => {
                if let Some(r) = &self.recovery {
                    r.clear();
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                // Stays set: the close request must go through.
                return;
            }
            Pending::Run(cmd) => self.run_command(ctx, cmd),
            Pending::Open(path) => {
                // A failure is in the status bar.
                self.open_any(&path);
            }
        }
        self.leave_ok = false;
    }

    /// The question, while something waits for it; and the offer of work
    /// a run left behind.
    pub(super) fn guard_windows(&mut self, ctx: &egui::Context) {
        if let Some(p) = self.pending.clone() {
            let mut answer: Option<u8> = None;
            egui::Window::new(tw(W::UnsavedTitle))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(fill(tw(W::UnsavedText), &[&self.document_name()]));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if super::kit::primary(ui, tw(W::UnsavedSave), true).clicked() {
                            answer = Some(0);
                        }
                        if ui.button(tw(W::UnsavedDiscard)).clicked() {
                            answer = Some(1);
                        }
                        if ui.button(tw(W::Cancel)).clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::Escape))
                        {
                            answer = Some(2);
                        }
                    });
                });
            match answer {
                Some(0) => {
                    if self.save_for_leaving(ctx) {
                        self.pending = None;
                        self.go_on(ctx, p);
                    }
                }
                Some(1) => {
                    self.pending = None;
                    self.go_on(ctx, p);
                }
                Some(_) => self.pending = None,
                None => {}
            }
        }
        if let Some(path) = self.recover_offer.clone() {
            let when = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .map_or_else(String::new, |d| {
                    fill(tw(W::RecoverAgo), &[&(d.as_secs() / 60)])
                });
            let mut answer: Option<u8> = None;
            egui::Window::new(tw(W::RecoverTitle))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.label(fill(tw(W::RecoverText), &[&when]));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if super::kit::primary(ui, tw(W::RecoverOpen), true).clicked() {
                            answer = Some(0);
                        }
                        if ui.button(tw(W::RecoverDiscard)).clicked() {
                            answer = Some(1);
                        }
                        if ui.button(tw(W::RecoverLater)).clicked() {
                            answer = Some(2);
                        }
                    });
                });
            match answer {
                Some(0) => {
                    match crate::archive::load_file(&path) {
                        Ok(mut state) => {
                            state.station_name = Some(tw(W::RecoveredName).to_owned());
                            // Recovered work is not saved anywhere yet.
                            state.saved_generation = state.journal.generation().wrapping_add(1);
                            state.station.global_mode = self.automation.state.station.global_mode;
                            self.automation.state = state;
                            self.reset_after_load();
                            self.status = tw(W::StatusRecovered).to_owned();
                            Recovery::discard(&path);
                        }
                        Err(e) => self.status = fill(tw(W::RecoverFailed), &[&e]),
                    }
                    self.recover_offer = None;
                }
                Some(1) => {
                    Recovery::discard(&path);
                    self.recover_offer = None;
                }
                Some(_) => self.recover_offer = None,
                None => {}
            }
        }
    }
}
