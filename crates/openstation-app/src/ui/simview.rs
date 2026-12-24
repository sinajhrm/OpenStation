//! The Simulation tab's station panel, the collision check's card (also in
//! an opened backup's Run tab) and saving the 3D view as an image
//! (measuring: `measurewin`).

use super::OpenStationApp;
use super::kit;
use super::shell::fill;
use crate::api::{ApiError, Call, CollisionCheckDone, CollisionCheckJob, Outcome};
use crate::collision::CollisionEvent;
use crate::i18n::{WorkText as W, tw};
use crate::program::Simulation;
use eframe::egui;
use std::path::PathBuf;

/// What to do with a collision check's outcome when it ends (on the
/// window's thread): answer the local API's client or an AI client.
pub(super) type CheckThen = Box<dyn FnOnce(&mut OpenStationApp, Result<Outcome, ApiError>) + Send>;

impl OpenStationApp {
    /// The Simulation tab without a backup: run, playback, checks.
    pub(super) fn simulation_panel(&mut self, ui: &mut egui::Ui) {
        // Run | I/O, as in an opened backup (`ui/io.rs`).
        if self.simulation_tabs(ui) {
            self.io_tab(ui);
            return;
        }
        let mut run_main = false;
        let mut run_path = false;
        let mut reach_now = false;
        let mut open_io = false;
        let answer = super::io::current_answer(&self.automation.state);
        kit::card(ui, tw(W::GroupRun), |ui| {
            ui.horizontal_wrapped(|ui| {
                if kit::primary(ui, tw(W::SimulateMain), true).clicked() {
                    run_main = true;
                }
                if ui.button(tw(W::SimulatePath)).clicked() {
                    run_path = true;
                }
            });
            let names: Vec<String> = self
                .automation
                .state
                .program
                .paths
                .iter()
                .map(|p| p.name.clone())
                .collect();
            if !names.is_empty() {
                let sel = self.work.selected_path.min(names.len() - 1);
                ui.horizontal(|ui| {
                    ui.label(tw(W::PathLabel));
                    egui::ComboBox::from_id_salt("sim_path")
                        .selected_text(names[sel].clone())
                        .show_ui(ui, |ui| {
                            for (i, n) in names.iter().enumerate() {
                                ui.selectable_value(&mut self.work.selected_path, i, n);
                            }
                        });
                });
            }
            // The automatic answer, as in a backup's Run tab; changed in
            // the I/O tab.
            open_io = super::io::answer_line(ui, answer);
        });
        if open_io {
            self.show_io_tab();
        }
        if run_main {
            self.run_simulation();
        }
        if run_path {
            self.run_path_simulation(self.work.selected_path);
        }
        // Every run: pause, resume, stop each or all, play again; the trace.
        self.sim_manager_card(ui);
        self.collision_card(ui);
        if self.reach.is_none() {
            kit::card(ui, tw(W::ReachTitleIdle), |ui| {
                ui.label(egui::RichText::new(tw(W::BtnReachTip)).small().weak());
                if ui.button(tw(W::BtnReach)).clicked() {
                    reach_now = true;
                }
            });
        }
        self.reach_card(ui);
        if reach_now {
            self.reach_check_now();
        }
        kit::card(ui, tw(W::LastRunTitle), |ui| {
            if self.automation.last_sim.is_none() && self.build_failure.is_none() {
                ui.label(egui::RichText::new(tw(W::NoRunYet)).weak());
            }
            self.station_sim_results(ui);
            // Where the run came closest to trouble, as in a backup's Run
            // tab.
            self.station_closest_section(ui);
        });
    }

    /// The collision check's card: the same in a station's Simulation tab
    /// and in an opened backup's Run tab.
    pub(super) fn collision_card(&mut self, ui: &mut egui::Ui) {
        let mut collide = false;
        let mut go: Option<f64> = None;
        let backup = self.automation.state.cell.is_some();
        let running = self.tasks.running(tw(W::CollisionTask));
        // The report of the run shown, never an older run's.
        let run = self.automation.last_sim.as_ref().map(Simulation::run_id);
        kit::card(ui, tw(W::GroupCheck), |ui| {
            ui.label(egui::RichText::new(tw(W::CollisionHint)).small().weak());
            if backup {
                ui.label(
                    egui::RichText::new(tw(W::CollisionBackupNote))
                        .small()
                        .weak(),
                );
            }
            if ui
                .add_enabled(
                    run.is_some() && !running,
                    egui::Button::new(tw(W::BtnCollisions)),
                )
                .on_hover_text(tw(W::BtnCollisionsTip))
                .clicked()
            {
                collide = true;
            }
            if running {
                ui.label(egui::RichText::new(tw(W::CollisionChecking)).weak());
            }
            let Some(r) = self
                .automation
                .collisions
                .as_ref()
                .filter(|r| r.run.is_none() || r.run == run)
            else {
                return;
            };
            if r.tool_stub {
                ui.label(egui::RichText::new(tw(W::CollisionStubNote)).small().weak());
            }
            let secs = format!("{:.2}", r.elapsed_s);
            if r.events.is_empty() {
                ui.colored_label(
                    egui::Color32::from_rgb(70, 190, 110),
                    fill(tw(W::CollisionClear), &[&r.samples, &secs]),
                );
            } else {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    fill(tw(W::CollisionFound), &[&r.events.len(), &r.samples, &secs]),
                );
            }
            if r.stopped {
                ui.label(egui::RichText::new(tw(W::CollisionStopped)).weak());
            }
            if r.truncated {
                ui.label(fill(tw(W::CollisionTruncated), &[&r.events.len()]));
            }
            if r.ca_fallbacks > 0 {
                ui.label(fill(tw(W::CollisionSampled), &[&r.ca_fallbacks]));
            }
            for e in &r.events {
                ui.horizontal(|ui| {
                    if ui.small_button(tw(W::Show)).clicked() {
                        go = Some(e.t_contact.unwrap_or(e.t));
                    }
                    ui.label(collision_line(e));
                });
            }
        });
        if collide {
            self.check_collisions();
        }
        // Show: that moment, as the slider gives it (`playback.seek`).
        if let Some(t) = go {
            self.automation.playback.t = t;
            self.do_play_row(super::simman::PlayRowAct::Scrub { done: true });
        }
    }

    /// Bring the collision card into view: the Simulation section's Run
    /// tab (a station's and a backup's alike).
    fn show_collision_card(&mut self) {
        self.station_tab = super::StationTab::Simulation;
        self.cell_ui.tab = super::cell::CellTab::Run;
        self.show_properties = true;
    }

    /// Check the last run (a station's or a backup's) for collisions: the
    /// engine's `collision.check`, run as the Command line runs it (in the
    /// background with progress and Cancel in the status bar).
    pub(super) fn check_collisions(&mut self) {
        let _ = self.run_call_maybe_background(&Call::new("collision.check"));
    }

    /// `collision.check` typed or from a button: [`Self::collision_check_then`]
    /// with nothing more to do when it ends (the Command line gets what it
    /// found).
    pub(super) fn collision_check_call(&mut self, call: &Call) -> Result<Outcome, ApiError> {
        let result = self.collision_check_then(call, Box::new(|_, _| {}));
        if result.is_err() {
            self.console_failed();
        }
        result
    }

    /// `collision.check` (of the last run or of the pose) in the window,
    /// wherever the call comes from: its arguments are read and what the
    /// station holds is gathered here (so edits made while it runs do not
    /// reach it), the check runs on a worker thread with progress and
    /// Cancel, and [`Self::finish_collisions`] keeps a run's report. One
    /// check at a time. `then` gets the command's outcome on the window's
    /// thread exactly once: when the check ends, or at once when it cannot
    /// start (the local API and AI clients answer from it). Returns what
    /// the start said.
    ///
    /// The command's parts run here and not through the engine's `run`, so
    /// its log lines are written here: the call when it starts, and a
    /// failure at its start or at its end (`api::log_call`,
    /// `api::log_failure`).
    pub(super) fn collision_check_then(
        &mut self,
        call: &Call,
        then: CheckThen,
    ) -> Result<Outcome, ApiError> {
        crate::api::log_call(call);
        match self.plan_collision_check(call) {
            Ok(job) => {
                let result = Ok(Outcome::say(tw(W::CollisionChecking)));
                self.after_call(call, &result);
                if job.is_run() {
                    self.show_collision_card();
                }
                let logged = call.clone();
                self.spawn_task(tw(W::CollisionTask).to_owned(), false, move |progress| {
                    let done = job.run(Some(&progress));
                    Box::new(move |app: &mut OpenStationApp| {
                        let r = app.finish_collisions(done);
                        if let Err(e) = &r {
                            crate::api::log_failure(&logged, e);
                        }
                        then(app, r);
                    })
                });
                result
            }
            Err(e) => {
                crate::api::log_failure(call, &e);
                let result = Err(e.clone());
                self.after_call(call, &result);
                then(self, Err(e));
                result
            }
        }
    }

    fn plan_collision_check(&mut self, call: &Call) -> Result<CollisionCheckJob, ApiError> {
        // The engine's refusals first (an unknown argument, a missing
        // value), in the order `run` gives them everywhere else; the
        // window's own (a check still running, nothing run yet) follow.
        crate::api::check_call(call)?;
        if self.tasks.running(tw(W::CollisionTask)) {
            return Err(ApiError::new(tw(W::CollisionBusy)));
        }
        let pose = call
            .get("what")
            .is_some_and(|w| w.trim().eq_ignore_ascii_case("pose"));
        if !pose && self.automation.last_sim.is_none() {
            // A check of a run with nothing run: the window's own words.
            return Err(ApiError::new(tw(W::CollisionNeedsRun)));
        }
        crate::api::collision_plan(&self.automation, call)
    }

    /// A collision check is done: a run's report is kept when its run is
    /// still the one shown (else the check is stale and says so), and the
    /// Command line gets what the command found.
    fn finish_collisions(&mut self, done: CollisionCheckDone) -> Result<Outcome, ApiError> {
        let status = match &done {
            CollisionCheckDone::Run(report) => {
                let shown = self.automation.last_sim.as_ref().map(Simulation::run_id);
                if report.run != shown {
                    self.status = tw(W::CollisionStale).to_owned();
                    return Err(ApiError::new(tw(W::CollisionStale)));
                }
                let secs = format!("{:.2}", report.elapsed_s);
                Some(if report.stopped {
                    tw(W::CollisionStopped).to_owned()
                } else if report.events.is_empty() {
                    fill(tw(W::CollisionClear), &[&report.samples, &secs])
                } else {
                    fill(
                        tw(W::CollisionFound),
                        &[&report.events.len(), &report.samples, &secs],
                    )
                })
            }
            CollisionCheckDone::Pose(..) => None,
        };
        let run = status.is_some();
        let outcome = crate::api::collision_finish(&mut self.automation, done);
        self.console_report(&outcome.message, &outcome.rows);
        self.status = status.unwrap_or_else(|| outcome.message.clone());
        if run {
            self.show_collision_card();
        }
        Ok(outcome)
    }

    /// Save the 3D view as a PNG where the user chooses (a Save dialog,
    /// in Pictures by default).
    pub(super) fn request_view_image(&mut self, ctx: &egui::Context) {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from);
        let start = home.and_then(|h| {
            ["Pictures", "Documents"]
                .iter()
                .map(|d| h.join(d))
                .find(|d| d.is_dir())
        });
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut dialog = rfd::FileDialog::new()
            .set_title(tw(W::DialogSaveImage))
            .add_filter(tw(W::FilterPng), &["png"])
            .set_file_name(format!("OpenStation-view-{secs}.png"));
        if let Some(dir) = &start {
            dialog = dialog.set_directory(dir);
        }
        let Some(chosen) = dialog.save_file() else {
            return;
        };
        let path = if chosen
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("png"))
        {
            chosen
        } else {
            chosen.with_extension("png")
        };
        let rect = self.viewport_rect;
        let ppp = ctx.pixels_per_point();
        let out = path.clone();
        ctx.request_screenshot(move |image| {
            let cut = image.region(&rect, Some(ppp));
            let [w, h] = cut.resolution();
            let _ = crate::shot::write_png(&out, w, h, cut.as_raw());
        });
        self.view_image = Some(path.clone());
        self.status = fill(tw(W::ViewImageSaved), &[&path.display()]);
    }
}

/// One row of the collision card: when, which two bodies, where; how long
/// and how sure.
fn collision_line(e: &CollisionEvent) -> String {
    let at = format!("{:.1}, {:.1}, {:.1}", e.point.x, e.point.y, e.point.z);
    let mut line = if e.contact {
        let t = format!("{:.3}", e.t_contact.unwrap_or(e.t));
        fill(tw(W::CollisionLine), &[&t, &e.a, &e.b, &at])
    } else {
        let t = format!("{:.3}", e.t);
        let d = format!("{:.1}", e.min_distance);
        fill(tw(W::CollisionNearLine), &[&t, &e.a, &e.b, &d, &at])
    };
    let mut notes = Vec::new();
    if let Some(x) = e.t_exit {
        notes.push(fill(tw(W::CollisionUntil), &[&format!("{x:.3}")]));
    }
    if e.starts_in_contact {
        notes.push(tw(W::CollisionAtStart).to_owned());
    }
    if e.approximate {
        notes.push(tw(W::CollisionApprox).to_owned());
    }
    if !notes.is_empty() {
        line.push_str(&format!(" ({})", notes.join(", ")));
    }
    line
}
