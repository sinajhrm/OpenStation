//! The reach and configuration check in the simulation views: made with
//! every run of the station program (and with the Reach check button),
//! shown as a card — what the robot reaches as planned, what only in an
//! earlier target's configuration, which configuration to give a target
//! (Apply), and what nothing reaches (with the tool turn that would).

use super::shell::fill;
use super::{Focus, OpenStationApp, StationTab};
use crate::i18n::{WorkText as W, tw};
use crate::reach::{self, Verdict, conf_text};
use eframe::egui;
use station_model::scene::TargetId;

/// What the card asks for.
enum ReachAct {
    Apply(Vec<reach::Suggestion>),
    Show(TargetId),
    Optimize,
    Recheck,
}

/// Rows shown at most (the rest are counted).
const MAX_ROWS: usize = 60;

impl OpenStationApp {
    /// Check the station program (or, with a backup, the entry routine and
    /// what it calls) now, and show the result.
    pub(super) fn reach_check_now(&mut self) {
        if self.automation.state.cell.is_some() {
            self.cell_reach_check_now();
            return;
        }
        self.status.clear();
        self.station_reach(None);
        self.station_tab = StationTab::Simulation;
        // Its card is on the Run tab (not I/O).
        self.cell_ui.tab = super::cell::CellTab::Run;
        self.show_properties = true;
    }

    /// Make the station check for `main` (or one path). The status line
    /// keeps what the run said and adds the check's summary when something
    /// needs a look (or when it is empty).
    pub(super) fn station_reach(&mut self, entry: Option<usize>) {
        match reach::check_station(&self.automation.state, entry) {
            Ok(report) => {
                let line = report.summary();
                if self.status.is_empty() {
                    self.status = line;
                } else if !report.is_clean() {
                    self.status = format!("{} · {line}", self.status);
                }
                self.reach = Some(report);
            }
            Err(e) => {
                self.reach = None;
                if self.status.is_empty() {
                    self.status = e;
                }
            }
        }
    }

    /// The card: a summary, the moves that need a look, Apply.
    pub(super) fn reach_card(&mut self, ui: &mut egui::Ui) {
        let Some(report) = self.reach.as_ref() else {
            return;
        };
        let mut act: Option<ReachAct> = None;
        let mut hover_conf = None;
        super::kit::card(ui, &fill(tw(W::ReachTitle), &[&report.entry]), |ui| {
            let v = ui.visuals().clone();
            let color = if report.count(Verdict::Unreachable) > 0 {
                v.error_fg_color
            } else if !report.is_clean() || report.count(Verdict::EarlierConf) > 0 {
                v.warn_fg_color
            } else {
                egui::Color32::from_rgb(90, 200, 120)
            };
            ui.colored_label(color, report.summary());
            if report.is_clean() && report.count(Verdict::EarlierConf) == 0 {
                ui.label(egui::RichText::new(tw(W::ReachAllGood)).small().weak());
            }
            let suggestions = report.suggestions();
            ui.horizontal_wrapped(|ui| {
                if !suggestions.is_empty()
                    && super::kit::primary(
                        ui,
                        &fill(tw(W::ReachApplyAll), &[&suggestions.len()]),
                        true,
                    )
                    .on_hover_text(tw(W::ReachApplyHint))
                    .clicked()
                {
                    act = Some(ReachAct::Apply(suggestions.clone()));
                }
                if ui
                    .button(tw(W::ReachRecheck))
                    .on_hover_text(tw(W::BtnReachTip))
                    .clicked()
                {
                    act = Some(ReachAct::Recheck);
                }
            });
            let problems: Vec<&reach::ReachRow> = report
                .rows
                .iter()
                .filter(|r| !matches!(r.verdict, Verdict::Ok))
                .collect();
            for (i, r) in problems.iter().take(MAX_ROWS).enumerate() {
                ui.push_id(("reach_row", i), |ui| {
                    ui.separator();
                    let (word, c) = match r.verdict {
                        Verdict::Unreachable => (tw(W::ReachOut), v.error_fg_color),
                        Verdict::Suggest => (tw(W::ReachFix), v.warn_fg_color),
                        Verdict::EarlierConf => (tw(W::ReachEarlier), v.warn_fg_color),
                        Verdict::ConfChange => (tw(W::ReachTurns), v.weak_text_color()),
                        Verdict::Ok => ("", v.text_color()),
                    };
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(c, egui::RichText::new(word).strong());
                        let kind = super::work::kind_word(r.kind);
                        if ui
                            .link(format!(
                                "{} {} · {} {}",
                                r.path, r.step, kind, r.target_name
                            ))
                            .on_hover_text(tw(W::ShowHint))
                            .clicked()
                        {
                            act = Some(ReachAct::Show(r.target));
                        }
                        if let Some(conf) = r.conf {
                            ui.label(egui::RichText::new(conf_text(conf)).monospace().weak());
                        }
                    });
                    if !r.note.is_empty() {
                        ui.label(egui::RichText::new(&r.note).small());
                    }
                    ui.horizontal_wrapped(|ui| {
                        if let Some(s) = &r.suggestion {
                            let b = ui
                                .button(fill(
                                    tw(W::ReachApplyOne),
                                    &[&s.target_name, &conf_text(s.conf)],
                                ))
                                .on_hover_text(tw(W::ReachGhostTip));
                            // Pointing at it: the robot standing at the
                            // target that way, see-through.
                            if b.hovered() {
                                hover_conf = Some((s.target, s.conf));
                            }
                            if b.clicked() {
                                act = Some(ReachAct::Apply(vec![s.clone()]));
                            }
                        }
                        if r.spin_deg.is_some() && ui.button(tw(W::BtnOptimize)).clicked() {
                            act = Some(ReachAct::Optimize);
                        }
                    });
                });
            }
            if problems.len() > MAX_ROWS {
                ui.label(
                    egui::RichText::new(fill(tw(W::ReachMore), &[&(problems.len() - MAX_ROWS)]))
                        .weak(),
                );
            }
        });
        if let Some((t, conf)) = hover_conf
            && let Some(j) = self.automation.state.station_conf_joints(t, conf)
        {
            self.cell_ui.ghost = Some(j);
        }
        let Some(act) = act else {
            return;
        };
        match act {
            ReachAct::Apply(list) => {
                let n = self.automation.state.apply_conf_suggestions(&list);
                self.status = fill(tw(W::StatusConfsGiven), &[&n]);
                self.after_change();
                let entry = self
                    .reach
                    .as_ref()
                    .and_then(|r| self.automation.state.program.path_index(&r.entry));
                self.station_reach(entry);
            }
            ReachAct::Show(t) => {
                self.set_focus(Focus::Target(t));
                self.fit_selection = false;
            }
            ReachAct::Optimize => {
                self.station_tab = StationTab::Program;
                self.program_tab = super::ProgramTab::Optimize;
            }
            ReachAct::Recheck => {
                let entry = self
                    .reach
                    .as_ref()
                    .and_then(|r| self.automation.state.program.path_index(&r.entry));
                // The check's own sentence, as Check reach gives it: never
                // added to whatever the status bar said before.
                self.status.clear();
                self.station_reach(entry);
            }
        }
    }
}
