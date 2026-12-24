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
use crate::jobs::Progress;
use crate::recovery::{self, Recovery};
use crate::state::AppState;
use eframe::egui;
use std::path::PathBuf;
use std::sync::Arc;

/// The background half of an autosave: the snapshot as `.ostation` text
/// (what Save station writes), written as the recovery copy unless the
/// task was cancelled meanwhile or the copy was cleared since `generation`
/// was taken (the work was saved, or left on purpose). True when it wrote.
///
/// # Errors
/// Why the station could not be written as text, or the file system's
/// reason.
pub(super) fn write_autosave(
    snapshot: &AppState,
    recovery: &Recovery,
    generation: u64,
    progress: &Progress,
) -> Result<bool, String> {
    let text = crate::archive::save_text(snapshot).map_err(|e| e.to_string())?;
    if progress.cancelled() {
        return Ok(false);
    }
    recovery.save_if(generation, &text)
}

/// What waits for the answer about unsaved work.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Pending {
    /// Close the window.
    Quit,
    /// A command that replaces the station.
    Run(Command),
    /// Open a station file or a backup in place of what is open.
    Open(PathBuf),
    /// An engine command that opens another station (File > Restore
    /// station backup runs `backup.restore`).
    Call(crate::api::Call),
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
        // A bundled sample not saved yet: "PlasmaCut-01 (sample)" (REL-a5).
        if let Some(title) = self.sample_title() {
            return title;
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
        // A copy of unsaved station work now and then, written in the
        // background (one at a time).
        if let Some(r) = &self.recovery
            && dirty
            && self.last_autosave.elapsed() >= recovery::INTERVAL
            && !self.tasks.running(tw(W::AutosaveTask))
        {
            self.last_autosave = std::time::Instant::now();
            let r = Arc::clone(r);
            self.start_autosave(r);
        }
    }

    /// Write a copy of the station in the background: a snapshot taken
    /// here (meshes are shared, not copied), then serialised and written
    /// on another thread, so a large station does not stop the window.
    /// The status bar shows it as a task while it runs; Cancel drops this
    /// copy. A failure is in the status bar, as before.
    fn start_autosave(&mut self, recovery: Arc<Recovery>) {
        let snapshot = self.automation.state.scratch();
        let generation = recovery.generation();
        // The status line keeps what it said: an autosave is routine.
        let status = std::mem::take(&mut self.status);
        self.spawn_task(tw(W::AutosaveTask).to_owned(), false, move |progress| {
            let written = write_autosave(&snapshot, &recovery, generation, &progress);
            Box::new(move |app: &mut OpenStationApp| {
                if let Err(e) = written {
                    app.status = fill(tw(W::AutosaveFailed), &[&e]);
                }
            })
        });
        self.status = status;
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
            Pending::Call(call) => {
                // The answer goes with a `sample.open` that has to wait in
                // the queue (behind a background task): it does not ask
                // again when it runs (REL-a5).
                self.sample_open_answered(&call);
                self.run_calls(vec![call]);
                self.forget_stale_sample_answer();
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::ui::Startup;
    use crate::ui::testkit::Headless;
    use glam::DVec3;
    use station_model::scene::{ObjectKind, Pose};
    use station_model::shapes::ShapeSpec;
    use std::time::{Duration, Instant};

    /// A folder of the test's own under the system temp folder: never the
    /// user's autosave folder.
    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "openstation-guard-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// Unsaved work in the window, and the autosave due.
    fn unsaved_and_due(h: &mut Headless, x: f64) {
        h.app
            .automation
            .state
            .add_shape(
                &ShapeSpec::Box {
                    size: DVec3::new(40.0, 30.0, 20.0),
                },
                ObjectKind::Part,
                Pose::from_translation(DVec3::new(x, 0.0, 0.0)),
            )
            .unwrap();
        assert!(h.app.automation.state.is_dirty());
        h.app.last_autosave = Instant::now()
            .checked_sub(recovery::INTERVAL + Duration::from_secs(1))
            .unwrap();
    }

    #[test]
    fn the_background_autosave_writes_what_save_station_writes() {
        let dir = temp("same");
        let mut h = Headless::new(Startup::default());
        h.frames(2);
        let r = Arc::new(Recovery::start(dir.clone(), "3001"));
        h.app.recovery = Some(Arc::clone(&r));
        unsaved_and_due(&mut h, 900.0);
        h.app.status = "what the user last saw".to_owned();
        // WHEN a frame finds the autosave due …
        h.frames(1);
        // … the copy is a background task when the frame returns (the
        // tasks are polled before the autosave starts, so this holds
        // however fast the thread is): the window's thread did not write
        // it.
        assert!(h.app.tasks.running(tw(W::AutosaveTask)));
        // AND the task finishes.
        assert!(h.settle());
        // THEN the copy is the station as Save station writes it …
        let expected = crate::archive::save_text(&h.app.automation.state).unwrap();
        assert_eq!(std::fs::read_to_string(r.path()).unwrap(), expected);
        // … and it reloads as the station with its new part.
        let back = crate::archive::load_file(&r.path()).unwrap();
        assert_eq!(
            back.station.objects().len(),
            h.app.automation.state.station.objects().len()
        );
        // The status line still says what it said.
        assert_eq!(h.app.status, "what the user last saw");
        // The next one waits for the interval.
        h.frames(2);
        assert!(!h.app.tasks.running(tw(W::AutosaveTask)));
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_while_an_autosave_runs_leaves_no_copy() {
        let dir = temp("saved");
        let mut h = Headless::new(Startup::default());
        h.frames(2);
        let r = Arc::new(Recovery::start(dir.clone(), "3002"));
        h.app.recovery = Some(Arc::clone(&r));
        unsaved_and_due(&mut h, 600.0);
        // The autosave starts; the work is saved right after, before or
        // after its write lands.
        h.frames(1);
        h.app.saved_now();
        assert!(h.settle());
        // A late write must not bring the copy back.
        assert!(!r.path().exists());
        drop(h);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_autosave_skips_a_cancelled_or_cleared_copy() {
        let dir = temp("skip");
        let r = Recovery::start(dir.clone(), "3003");
        let state = AppState::demo();
        let progress = Progress::new();
        // Written.
        let g = r.generation();
        assert_eq!(write_autosave(&state, &r, g, &progress), Ok(true));
        let text = std::fs::read_to_string(r.path()).unwrap();
        assert_eq!(text, crate::archive::save_text(&state).unwrap());
        // Cleared since the snapshot: nothing.
        r.clear();
        assert_eq!(write_autosave(&state, &r, g, &progress), Ok(false));
        assert!(!r.path().exists());
        // Cancelled from the status bar: nothing.
        progress.cancel();
        assert_eq!(
            write_autosave(&state, &r, r.generation(), &progress),
            Ok(false)
        );
        assert!(!r.path().exists());
        drop(r);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
