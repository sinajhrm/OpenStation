//! The Simulation tab's station panel, the tool collision check and saving
//! the 3D view as an image (measuring: `measurewin`).

use super::OpenStationApp;
use super::kit;
use super::shell::fill;
use crate::i18n::{WorkText as W, tw};
use eframe::egui;
use std::path::PathBuf;

impl OpenStationApp {
    /// The Simulation tab without a backup: run, playback, checks.
    pub(super) fn simulation_panel(&mut self, ui: &mut egui::Ui) {
        let mut run_main = false;
        let mut run_path = false;
        let mut collide = false;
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
        kit::card(ui, tw(W::GroupCheck), |ui| {
            ui.label(egui::RichText::new(tw(W::CollisionHint)).small().weak());
            if ui
                .add_enabled(
                    self.automation.last_sim.is_some(),
                    egui::Button::new(tw(W::BtnCollisions)),
                )
                .clicked()
            {
                collide = true;
            }
            if let Some(r) = &self.collisions {
                if r.hits.is_empty() {
                    ui.colored_label(
                        egui::Color32::from_rgb(70, 190, 110),
                        fill(tw(W::CollisionClear), &[&r.samples]),
                    );
                } else {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        fill(tw(W::CollisionFound), &[&r.hits.len(), &r.samples]),
                    );
                    let mut go: Option<f64> = None;
                    for h in &r.hits {
                        ui.horizontal(|ui| {
                            if ui.small_button(tw(W::Show)).clicked() {
                                go = Some(h.t);
                            }
                            ui.label(fill(
                                tw(W::CollisionLine),
                                &[
                                    &format!("{:.2}", h.t),
                                    &h.object,
                                    &format!(
                                        "{:.0}, {:.0}, {:.0}",
                                        h.point.x, h.point.y, h.point.z
                                    ),
                                ],
                            ));
                        });
                    }
                    if let Some(t) = go {
                        self.automation.playback.playing = false;
                        self.automation.playback.t = t;
                        self.apply_playback();
                    }
                }
            }
        });
        if collide {
            self.check_collisions();
        }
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

    /// Check the last run's tool against the station's parts.
    pub(super) fn check_collisions(&mut self) {
        let state = &self.automation.state;
        let (Some(sim), Some(robot)) = (self.automation.last_sim.as_ref(), state.robot.as_ref())
        else {
            self.status = tw(W::CollisionNeedsRun).to_owned();
            return;
        };
        let report =
            crate::collision::tool_collisions(&state.station, robot, &sim.report.trajectory, 5.0);
        self.status = if report.hits.is_empty() {
            fill(tw(W::CollisionClear), &[&report.samples])
        } else {
            fill(
                tw(W::CollisionFound),
                &[&report.hits.len(), &report.samples],
            )
        };
        self.collisions = Some(report);
        self.station_tab = super::StationTab::Simulation;
        self.show_properties = true;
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
