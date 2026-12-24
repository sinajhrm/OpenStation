//! The Controller tab: OpenStation's virtual controller — what is loaded
//! (RobotWare, robot, task, program), its state (operating mode, motors,
//! execution, speed override, program pointer), starting and stopping it,
//! and the event log of everything the application reported.
//!
//! These are the states of OpenStation's own virtual controller, not of a
//! real one (the connection to a real controller is milestone M6).

use super::OpenStationApp;
use super::kit;
use super::shell::fill;
use crate::i18n::{WorkText as W, tw};
use crate::workflow::RapidStatus;
use eframe::egui;

/// A controller action from the ribbon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VcAct {
    Restart,
    Motors,
    Mode,
    Start,
    Stop,
    PpToMain,
    ClearLog,
    Io,
}

/// One line of the event log.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct VcEvent {
    /// Seconds since the application started.
    pub at_s: f64,
    pub text: String,
    pub warn: bool,
}

/// The virtual controller's state.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct VcState {
    pub motors_on: bool,
    pub auto: bool,
    pub speed_pct: f64,
    /// The routine a Start runs from.
    pub pp: String,
    pub events: Vec<VcEvent>,
    /// The status line last logged.
    pub last_status: String,
    /// A status line that quotes a word typed where a command's or an
    /// argument's name belongs (the refusal of such a line): the status
    /// bar and the event log here show it, the run's log does not keep it
    /// (it is whatever was typed: a key pasted by mistake, perhaps).
    pub typed_status: Option<String>,
    /// The RobotWare field as typed (a station's; a backup's is read-only).
    pub rw_text: String,
    /// The station's RobotWare the field was last filled from: when the
    /// station's changes (undo, another station) the field follows it.
    pub rw_from: String,
    /// Why the last Apply was refused, until the next one.
    pub rw_error: Option<String>,
}

impl Default for VcState {
    fn default() -> Self {
        Self {
            motors_on: true,
            auto: true,
            speed_pct: 100.0,
            pp: "main".to_owned(),
            events: Vec::new(),
            last_status: String::new(),
            typed_status: None,
            rw_text: String::new(),
            rw_from: String::new(),
            rw_error: None,
        }
    }
}

/// Words in a status line that make its log entry a warning.
fn is_warning(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    [
        "fail",
        "refused",
        "error",
        "cannot",
        "not reached",
        "out of reach",
        "stopped",
    ]
    .iter()
    .any(|w| t.contains(w))
}

/// The id of the Controller card's RobotWare field: fixed, so the field
/// keeps its cursor wherever the card is docked (and tests can type into it).
pub(super) fn robotware_field() -> egui::Id {
    egui::Id::unique("vc_robotware")
}

/// The status line as the run's log keeps it when it holds `typed` (the
/// refusal of a line with a typed word where a name belongs): that text
/// replaced by a fixed sentence. `None` when it does not hold it.
fn logged_status(status: &str, typed: Option<&str>) -> Option<String> {
    let typed = typed.filter(|t| !t.is_empty() && status.contains(t))?;
    let fixed = format!("a typed line {}", crate::api::REFUSED_WORD);
    Some(status.replace(typed, &fixed))
}

fn clock(at_s: f64) -> String {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let s = at_s.max(0.0) as u64;
    format!("{:02}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
}

impl OpenStationApp {
    /// Once per frame: a new status line goes into the event log.
    pub(super) fn log_status(&mut self, ctx: &egui::Context) {
        if self.status != self.vc.last_status {
            self.vc.last_status.clone_from(&self.status);
            // The refusal of a line with a typed word where a name belongs
            // (`after_call` marked it): shown, never written. It stays
            // marked while the status line still holds it (something added
            // to the line keeps it there), and the log gets the line with a
            // fixed sentence in its place.
            let typed = logged_status(&self.status, self.vc.typed_status.as_deref());
            if typed.is_none() {
                self.vc.typed_status = None;
            }
            if !self.status.trim().is_empty() {
                let at_s = ctx.input(|i| i.time);
                let warn = is_warning(&self.status);
                // The run's log keeps every status line too (redacted).
                if let Some(line) = typed {
                    log::warn!(target: "status", "{line}");
                } else if warn {
                    log::warn!(target: "status", "{}", self.status);
                } else {
                    log::info!(target: "status", "{}", self.status);
                }
                self.vc.events.push(VcEvent {
                    at_s,
                    warn,
                    text: self.status.clone(),
                });
                if self.vc.events.len() > 500 {
                    self.vc.events.remove(0);
                }
            }
        }
    }

    /// Write one line into the event log (a warning when `warn`), as a
    /// status line goes there: what a collision check found, event by event.
    /// The run's log keeps it as it keeps a status line (the same target:
    /// redacted, and left out of a diagnostics bundle without names, since
    /// it names bodies).
    pub(super) fn log_line(&mut self, ctx: &egui::Context, text: &str, warn: bool) {
        if text.trim().is_empty() {
            return;
        }
        if warn {
            log::warn!(target: "status", "{text}");
        } else {
            log::info!(target: "status", "{text}");
        }
        let at_s = ctx.input(|i| i.time);
        self.vc.events.push(VcEvent {
            at_s,
            warn,
            text: text.to_owned(),
        });
        if self.vc.events.len() > 500 {
            self.vc.events.remove(0);
        }
    }

    /// The routines a Start can run from.
    fn pp_choices(&self) -> Vec<String> {
        let state = &self.automation.state;
        match state.cell.as_ref() {
            Some(cell) => cell
                .build
                .routines
                .iter()
                .filter(|r| r.runnable)
                .map(|r| r.name.clone())
                .collect(),
            None => std::iter::once("main".to_owned())
                .chain(state.program.paths.iter().map(|p| p.name.clone()))
                .collect(),
        }
    }

    /// Do what a Controller button asks.
    pub(super) fn controller_act(&mut self, _ctx: &egui::Context, act: VcAct) {
        match act {
            VcAct::Restart => {
                self.drop_active_run();
                self.automation.playback.t = 0.0;
                self.vc.pp = "main".to_owned();
                self.vc.motors_on = true;
                self.status = tw(W::VcRestarted).to_owned();
            }
            VcAct::Motors => {
                self.vc.motors_on = !self.vc.motors_on;
                if !self.vc.motors_on {
                    self.automation.playback.playing = false;
                }
                self.status = if self.vc.motors_on {
                    tw(W::VcMotorsOn).to_owned()
                } else {
                    tw(W::VcMotorsOff).to_owned()
                };
            }
            VcAct::Mode => {
                self.vc.auto = !self.vc.auto;
                // Manual mode limits the speed to reduced speed's share.
                self.status = if self.vc.auto {
                    tw(W::VcAuto).to_owned()
                } else {
                    tw(W::VcManual).to_owned()
                };
            }
            VcAct::Start => self.vc_start(),
            VcAct::Stop => {
                self.automation.playback.playing = false;
                self.status = tw(W::VcStopped).to_owned();
            }
            VcAct::PpToMain => {
                let choices = self.pp_choices();
                self.vc.pp = choices
                    .iter()
                    .find(|c| c.eq_ignore_ascii_case("main"))
                    .or_else(|| choices.first())
                    .cloned()
                    .unwrap_or_else(|| "main".to_owned());
                self.status = fill(tw(W::VcPpSet), &[&self.vc.pp]);
            }
            VcAct::ClearLog => {
                self.vc.events.clear();
                self.vc.last_status.clone_from(&self.status);
            }
            // The I/O tab, for a station and an opened backup alike.
            VcAct::Io => self.show_io_tab(),
        }
    }

    /// Start: run the program from the program pointer.
    fn vc_start(&mut self) {
        if !self.vc.motors_on {
            self.status = tw(W::VcNeedsMotors).to_owned();
            return;
        }
        let pp = self.vc.pp.clone();
        if self.automation.state.cell.is_some() {
            // Manual mode runs at reduced speed: at most 25 % here
            // (OpenStation's stand-in, not a controller parameter).
            let pct = if self.vc.auto {
                self.vc.speed_pct
            } else {
                self.vc.speed_pct.min(25.0)
            };
            self.cell_ui.set_run(&pp, pct);
            self.start_cell_run();
            return;
        }
        if pp.eq_ignore_ascii_case("main") {
            self.run_simulation();
        } else if let Some(i) = self.automation.state.program.path_index(&pp) {
            self.run_path_simulation(i);
        } else {
            self.status = fill(tw(W::VcNoRoutine), &[&pp]);
        }
    }

    /// Apply the RobotWare field through the engine (`station.robotware`):
    /// a refusal stays under the field until the next Apply. Once taken the
    /// field shows the station's RobotWare as stored, also when the typed
    /// text was the same release spelled another way ("already …"), so the
    /// field and the Apply button never stay on a spelling the station
    /// does not hold.
    fn apply_robotware(&mut self) {
        let call =
            crate::api::Call::new("station.robotware").with("version", self.vc.rw_text.trim());
        match self.run_call(&call) {
            Ok(_) => {
                self.vc.rw_error = None;
                let now = &self.automation.state.program.robotware;
                self.vc.rw_text.clone_from(now);
                self.vc.rw_from.clone_from(now);
            }
            Err(e) => self.vc.rw_error = Some(e.message),
        }
    }

    /// The Controller tab's panel.
    #[allow(clippy::too_many_lines)]
    pub(super) fn controller_panel(&mut self, ui: &mut egui::Ui) {
        let state = &self.automation.state;
        let (robotware, program, built) = match state.cell.as_ref() {
            Some(cell) => (
                cell.robotware.clone().unwrap_or_else(|| "?".to_owned()),
                fill(
                    tw(W::VcProgramBackup),
                    &[
                        &cell
                            .origin
                            .file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                        &cell.modules.len(),
                    ],
                ),
                cell.build.is_clean(),
            ),
            None => {
                let status = match state.rapid_status() {
                    RapidStatus::NotSynced => tw(W::RapidNotSynced),
                    RapidStatus::InSync => tw(W::RapidInSync),
                    RapidStatus::VisualChanged => tw(W::RapidVisualChanged),
                    RapidStatus::CodeEdited => tw(W::RapidCodeEdited),
                };
                (
                    state.program.robotware.clone(),
                    fill(
                        tw(W::VcProgramStation),
                        &[
                            &state.program.module_name,
                            &state.program.paths.len(),
                            &status,
                        ],
                    ),
                    true,
                )
            }
        };
        let tool = state
            .robot
            .as_ref()
            .map_or("tool0", |r| r.tool_name())
            .to_owned();
        // The robot the virtual controller runs: a backup's own (its robot
        // line when the catalog has no such robot), else the station's.
        let robot_name = match state.cell.as_ref() {
            Some(c) => c.robot_label(),
            None => state
                .robot
                .as_ref()
                .map_or_else(String::new, |r| crate::modeling::robot_name(r.description)),
        };
        let running = self.automation.playback.playing || self.cell_ui.is_running();
        // A backup's RobotWare is the one its index names: shown, not
        // edited. A station's is a field that runs `station.robotware`.
        let backup = state.cell.is_some();
        // What this build verifies for the version in force (ADR-009),
        // the backup's or the station's, one line per area.
        let notes = rapid_core::target::Target::parse(&robotware)
            .map(|t| t.notes())
            .unwrap_or_default();
        if backup {
            // A station opened after the backup fills the field afresh.
            self.vc.rw_from.clear();
            self.vc.rw_error = None;
        } else if self.vc.rw_from != robotware {
            self.vc.rw_text.clone_from(&robotware);
            self.vc.rw_from.clone_from(&robotware);
            self.vc.rw_error = None;
        }
        let mut apply = false;
        kit::card(ui, tw(W::VcTitle), |ui| {
            egui::Grid::new("vc_info")
                .num_columns(2)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    ui.label(tw(W::VcRobotWare));
                    if backup {
                        ui.strong(&robotware);
                    } else {
                        ui.horizontal(|ui| {
                            let field = ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.vc.rw_text)
                                        .id(robotware_field())
                                        .desired_width(90.0),
                                )
                                .on_hover_text(tw(W::VcRobotWareTip));
                            let typed = self.vc.rw_text.trim() != robotware;
                            let enter =
                                field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let clicked = ui
                                .add_enabled(typed, egui::Button::new(tw(W::BtnApply)))
                                .on_hover_text(tw(W::VcRobotWareTip))
                                .clicked();
                            apply = typed && (enter || clicked);
                        });
                    }
                    ui.end_row();
                    ui.label(tw(W::VcRobot));
                    ui.strong(&robot_name);
                    ui.end_row();
                    ui.label(tw(W::VcTask));
                    ui.strong("T_ROB1");
                    ui.end_row();
                    ui.label(tw(W::VcTool));
                    ui.label(&tool);
                    ui.end_row();
                });
            if let Some(err) = &self.vc.rw_error {
                ui.colored_label(ui.visuals().error_fg_color, err);
            }
            if backup {
                ui.label(egui::RichText::new(tw(W::VcRobotWareBackup)).small().weak());
            }
            for line in &notes {
                ui.add(egui::Label::new(egui::RichText::new(line).small().weak()).wrap());
            }
            // The program line can be long: it wraps under its caption.
            ui.label(tw(W::VcProgram));
            ui.add(egui::Label::new(&program).wrap());
            ui.label(egui::RichText::new(tw(W::VcHonest)).small().weak());
        });
        if apply {
            self.apply_robotware();
        }
        kit::card(ui, tw(W::VcStateTitle), |ui| {
            let chip = |ui: &mut egui::Ui, on: bool, text: &str| {
                let color = if on {
                    egui::Color32::from_rgb(56, 158, 92)
                } else {
                    ui.visuals().weak_text_color()
                };
                ui.horizontal(|ui| {
                    let (r, _) =
                        ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 5.0, color);
                    ui.label(text);
                });
            };
            chip(
                ui,
                self.vc.auto,
                if self.vc.auto {
                    tw(W::VcAutoMode)
                } else {
                    tw(W::VcManualMode)
                },
            );
            chip(
                ui,
                self.vc.motors_on,
                if self.vc.motors_on {
                    tw(W::VcMotorsOnState)
                } else {
                    tw(W::VcMotorsOffState)
                },
            );
            chip(
                ui,
                running,
                if running {
                    tw(W::VcRunning)
                } else {
                    tw(W::VcIdle)
                },
            );
            chip(
                ui,
                built,
                if built {
                    tw(W::VcBuilds)
                } else {
                    tw(W::VcDoesNotBuild)
                },
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(tw(W::VcSpeed));
                ui.add(
                    crate::ui::kit::slider(&mut self.vc.speed_pct, 1.0..=100.0)
                        .suffix(" %")
                        .max_decimals(0),
                );
            });
            let choices = self.pp_choices();
            ui.horizontal(|ui| {
                ui.label(tw(W::VcPp));
                egui::ComboBox::from_id_salt("vc_pp")
                    .selected_text(self.vc.pp.clone())
                    .width(160.0)
                    .show_ui(ui, |ui| {
                        for c in &choices {
                            ui.selectable_value(&mut self.vc.pp, c.clone(), c);
                        }
                    });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if kit::primary(ui, tw(W::BtnStart), self.vc.motors_on).clicked() {
                    self.vc_start();
                }
                if ui.button(tw(W::BtnStop)).clicked() {
                    self.automation.playback.playing = false;
                    self.status = tw(W::VcStopped).to_owned();
                }
            });
        });
        kit::card(ui, tw(W::VcLogTitle), |ui| {
            if self.vc.events.is_empty() {
                ui.label(egui::RichText::new(tw(W::VcLogEmpty)).weak());
            }
            egui::ScrollArea::vertical()
                .id_salt("vc_log")
                .max_height(320.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for e in self.vc.events.iter().rev() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(clock(e.at_s)).monospace().weak());
                            if e.warn {
                                ui.colored_label(ui.visuals().warn_fg_color, &e.text);
                            } else {
                                ui.label(&e.text);
                            }
                        });
                    }
                });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::logged_status;

    #[test]
    fn a_typed_refusal_stays_out_of_the_log_when_more_is_added_to_it() {
        let typed = "there is no command 'sk-made-up-4f3e2d1c' (help lists them)";
        let fixed = format!("a typed line {}", crate::api::REFUSED_WORD);
        // Alone, and with a sentence added after it (the reach card's
        // Recheck did that): the typed text is replaced, the rest kept.
        assert_eq!(logged_status(typed, Some(typed)), Some(fixed.clone()));
        let more = format!("{typed} · 1 target out of reach");
        let line = logged_status(&more, Some(typed)).unwrap_or_default();
        assert_eq!(line, format!("{fixed} · 1 target out of reach"));
        assert!(!line.contains("sk-made-up"), "{line}");
        // A status line that no longer holds it, or nothing marked.
        assert_eq!(logged_status("Ready.", Some(typed)), None);
        assert_eq!(logged_status(typed, None), None);
        assert_eq!(logged_status(typed, Some("")), None);
    }
}
