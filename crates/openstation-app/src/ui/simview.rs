//! The Simulation tab's station panel, the collision check's card (also in
//! an opened backup's Run tab) and saving the 3D view as an image
//! (measuring: `measurewin`).

use super::OpenStationApp;
use super::kit;
use super::shell::fill;
use crate::collision::{CollisionEvent, CollisionJob, CollisionOptions, CollisionReport};
use crate::i18n::{WorkText as W, tw};
use crate::program::Simulation;
use eframe::egui;
use std::path::PathBuf;

impl OpenStationApp {
    /// The Simulation tab without a backup: run, playback, checks.
    pub(super) fn simulation_panel(&mut self, ui: &mut egui::Ui) {
        let mut run_main = false;
        let mut run_path = false;
        let mut reach_now = false;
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
        });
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

    /// Bring the collision card into view: the station's Simulation tab or
    /// the backup's Run tab.
    fn show_collision_card(&mut self) {
        self.station_tab = super::StationTab::Simulation;
        if self.automation.state.cell.is_some() {
            self.cell_ui.tab = super::cell::CellTab::Run;
        }
        self.show_properties = true;
    }

    /// Check the last run (a station's or a backup's) for collisions, in
    /// the background with progress and Cancel in the status bar. The task
    /// calls [`crate::collision::CollisionJob::check`], the function the
    /// engine's check calls; what the station holds is gathered here, so
    /// edits made while it runs do not reach it.
    pub(super) fn check_collisions(&mut self) {
        if self.tasks.running(tw(W::CollisionTask)) {
            self.status = tw(W::CollisionBusy).to_owned();
            return;
        }
        if self.automation.last_sim.is_none() {
            self.status = tw(W::CollisionNeedsRun).to_owned();
            return;
        }
        let opts = CollisionOptions::from_settings(&self.automation.state.collision);
        let job = match CollisionJob::for_last_run(&self.automation, &opts) {
            Ok(job) => job,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        self.show_collision_card();
        self.spawn_task(tw(W::CollisionTask).to_owned(), false, move |progress| {
            let report = job.check(Some(&progress));
            Box::new(move |app: &mut OpenStationApp| app.finish_collisions(report))
        });
    }

    /// A collision check is done: its report is kept when its run is still
    /// the one shown.
    fn finish_collisions(&mut self, report: CollisionReport) {
        let shown = self.automation.last_sim.as_ref().map(Simulation::run_id);
        if report.run != shown {
            self.status = tw(W::CollisionStale).to_owned();
            return;
        }
        let secs = format!("{:.2}", report.elapsed_s);
        self.status = if report.stopped {
            tw(W::CollisionStopped).to_owned()
        } else if report.events.is_empty() {
            fill(tw(W::CollisionClear), &[&report.samples, &secs])
        } else {
            fill(
                tw(W::CollisionFound),
                &[&report.events.len(), &report.samples, &secs],
            )
        };
        self.automation.collisions = Some(report);
        self.show_collision_card();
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
