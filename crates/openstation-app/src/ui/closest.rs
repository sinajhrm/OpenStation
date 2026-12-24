//! The Run tabs' "Closest approaches": where a run came closest to
//! trouble, one click away. The same section in the station's Run tab
//! (`simview.rs`) and in an opened backup's (`cell.rs`), from the same
//! numbers ([`crate::imported::run_path_stats`]) and the same per-move list
//! as the command `motion.singularities`
//! ([`crate::singularities::near_singularities`]).

use super::OpenStationApp;
use super::shell::fill;
use crate::i18n::{CellText as C, tc};
use crate::imported::PathStats;
use crate::singularities::{self, LimitsAsTyped, NearSingularity};
use eframe::egui;
use kine::ik::{SingularityKind, SingularityLimits};
use virtual_controller::exec::MoveClosest;

impl OpenStationApp {
    /// The station's Run tab: Closest approaches of the last run, as a
    /// backup's Run tab shows them. The run keeps its statistics
    /// ([`crate::program::Simulation::path_stats`], worked out once per run
    /// rather than every frame; a backup keeps them in its run's insights).
    pub(super) fn station_closest_section(&mut self, ui: &mut egui::Ui) {
        // A failed build shows its diagnostics instead of a run.
        if self.build_failure.is_some() {
            return;
        }
        let (Some(sim), Some(robot)) = (
            self.automation.last_sim.as_ref(),
            self.automation.state.robot.as_ref(),
        ) else {
            return;
        };
        let stats = sim.path_stats(&robot.model);
        let jump = closest_section(
            ui,
            "station_insights",
            &stats,
            &sim.report.closest,
            |_, _| {},
        );
        // A Go button: that moment, as the slider gives it (`playback.seek`).
        if let Some(t) = jump {
            self.automation.playback.t = t;
            self.do_play_row(super::simman::PlayRowAct::Scrub { done: true });
        }
    }
}

/// Angles (rad) under this are highlighted: a display threshold chosen by
/// OpenStation, not an ABB limit.
const NEAR_RAD: f64 = 5.0 * std::f64::consts::PI / 180.0;

/// One row with a Go button: a click asks for the playback to jump to `t`.
pub(super) fn go_row(ui: &mut egui::Ui, text: String, warn: bool, t: f64, jump: &mut Option<f64>) {
    ui.horizontal(|ui| {
        if ui.small_button(tc(C::Go)).clicked() {
            *jump = Some(t);
        }
        let text = format!("{text}   t = {t:.1} s");
        if warn {
            ui.colored_label(ui.visuals().warn_fg_color, text);
        } else {
            ui.label(text);
        }
    });
}

/// The limits as the Run tabs word them ("wrist 2°, shoulder 50 mm, elbow
/// 2°" in English; the engine's message keeps [`LimitsAsTyped::text`]).
fn limits_text(limits: &LimitsAsTyped) -> String {
    fill(
        tc(C::NearLimits),
        &[&limits.wrist_deg, &limits.shoulder_mm, &limits.elbow_deg],
    )
}

/// The text of one move near a singularity, as the Run tabs list it.
fn near_text(n: &NearSingularity) -> String {
    match n.kind {
        SingularityKind::Wrist => fill(
            tc(C::NearWrist),
            &[
                &n.label,
                &n.target,
                &format!("{:.2}", n.distance.to_degrees()),
            ],
        ),
        SingularityKind::Shoulder => fill(
            tc(C::NearShoulder),
            &[&n.label, &n.target, &format!("{:.1}", n.distance)],
        ),
        SingularityKind::Elbow => fill(
            tc(C::NearElbow),
            &[
                &n.label,
                &n.target,
                &format!("{:.2}", n.distance.to_degrees()),
            ],
        ),
    }
}

/// Draw the section under its header (open by default; `id` keeps its
/// open state apart per tab). `closest` is the run's per-move minima.
/// `more` draws what only one source has, under the shared rows (a
/// backup's slow moves and speed colours). Returns the time a Go button
/// asked for.
pub(super) fn closest_section(
    ui: &mut egui::Ui,
    id: &str,
    stats: &PathStats,
    closest: &[MoveClosest],
    more: impl FnOnce(&mut egui::Ui, &mut Option<f64>),
) -> Option<f64> {
    let mut jump: Option<f64> = None;
    egui::CollapsingHeader::new(tc(C::Insights))
        .id_salt(id)
        .default_open(true)
        .show(ui, |ui| {
            ui.label(egui::RichText::new(tc(C::InsightsHint)).small().weak());
            let report = SingularityLimits::default();
            if let Some((v, t)) = stats.peak_speed {
                let text = fill(tc(C::PeakSpeed), &[&format!("{v:.0}")]);
                go_row(ui, text, false, t, &mut jump);
            }
            if let Some((v, t)) = stats.peak_cartesian {
                let text = fill(tc(C::PeakPath), &[&format!("{v:.0}")]);
                go_row(ui, text, false, t, &mut jump);
            }
            if let Some((a5, t)) = stats.wrist {
                let deg = format!("{:.1}", a5.to_degrees());
                let text = fill(tc(C::WristLine), &[&deg]);
                go_row(ui, text, a5 < NEAR_RAD, t, &mut jump);
            }
            if let Some((mm, t)) = stats.shoulder {
                let text = fill(tc(C::ShoulderLine), &[&format!("{mm:.0}")]);
                let warn = report.is_near(SingularityKind::Shoulder, mm);
                go_row(ui, text, warn, t, &mut jump);
            }
            if let Some((rad, t)) = stats.elbow {
                let deg = format!("{:.1}", rad.to_degrees());
                let text = fill(tc(C::ElbowLine), &[&deg]);
                let warn = report.is_near(SingularityKind::Elbow, rad);
                go_row(ui, text, warn, t, &mut jump);
            }
            for (axis, m) in stats.limit_margin.iter().enumerate() {
                if let Some((margin, t)) = m {
                    let deg = format!("{:.1}", margin.to_degrees());
                    let text = fill(tc(C::LimitLine), &[&(axis + 1), &deg]);
                    go_row(ui, text, *margin < NEAR_RAD, *t, &mut jump);
                }
            }
            // Per move: the rows `motion.singularities` gives at its
            // default limits.
            if !closest.is_empty() {
                let limits = LimitsAsTyped::default();
                let near = singularities::near_singularities(closest, &limits.limits());
                let limits_text = limits_text(&limits);
                if near.is_empty() {
                    ui.label(fill(tc(C::NearNone), &[&limits_text]))
                        .on_hover_text(tc(C::NearHint));
                } else {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        fill(
                            tc(C::NearHeader),
                            &[
                                &singularities::moves_named(&near),
                                &closest.len(),
                                &limits_text,
                            ],
                        ),
                    )
                    .on_hover_text(tc(C::NearHint));
                    for n in &near {
                        go_row(ui, near_text(n), true, n.t, &mut jump);
                    }
                }
            }
            more(ui, &mut jump);
        });
    jump
}
