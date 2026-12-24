//! The orientation optimizer's panel (Program ▸ Optimize), for a station
//! path or a backup routine: the spin map, the chosen profile, its
//! verdict against the targets as written, the joints along the path,
//! and Apply. The work is in [`crate::optimize`].

use super::OpenStationApp;
use super::kit;
use super::shell::fill;
use crate::i18n::{WorkText as W, tw};
use crate::optimize::{CellState, ProfileVerdict, SpinOptions, SpinPlan, best_profile, verdict};
use eframe::egui;
use kine::model::RobotModel;

/// What the panel is about: a station path or a backup routine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OptKey {
    Station(usize),
    Backup(usize),
}

/// An analysed path.
#[derive(Debug, Clone)]
pub(super) struct OptRun {
    pub key: OptKey,
    pub plan: SpinPlan,
    pub pins: Vec<Option<usize>>,
    pub profile: Option<Vec<usize>>,
}

/// The panel's state.
#[derive(Debug, Clone, Default)]
pub(super) struct OptState {
    pub options: SpinOptions,
    pub run: Option<OptRun>,
    pub error: Option<String>,
}

fn state_color(s: CellState) -> egui::Color32 {
    match s {
        CellState::Ok => egui::Color32::from_rgb(56, 158, 92),
        CellState::NearLimit => egui::Color32::from_rgb(214, 168, 48),
        CellState::NearWrist => egui::Color32::from_rgb(230, 118, 40),
        CellState::Unreachable => egui::Color32::from_rgb(120, 36, 40),
    }
}

fn state_word(s: CellState) -> &'static str {
    tw(match s {
        CellState::Ok => W::OptOk,
        CellState::NearLimit => W::OptNearLimit,
        CellState::NearWrist => W::OptNearWrist,
        CellState::Unreachable => W::OptUnreachable,
    })
}

fn verdict_line(v: ProfileVerdict) -> String {
    fill(
        tw(W::OptVerdict),
        &[
            &v.ok,
            &v.near_limit,
            &v.near_wrist,
            &v.unreachable,
            &v.flips,
        ],
    )
}

/// The map: points across, spins down (+180° at the top). Returns a
/// clicked (point, spin).
fn spin_map_widget(
    ui: &mut egui::Ui,
    plan: &SpinPlan,
    profile: Option<&[usize]>,
    pins: &[Option<usize>],
) -> Option<(usize, usize)> {
    let map = &plan.map;
    let n = map.cells.len();
    let s = map.spins_deg.len();
    if n == 0 || s == 0 {
        return None;
    }
    let label_w = 38.0;
    let width = ui.available_width().max(120.0);
    let height = 200.0;
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, height + 16.0), egui::Sense::click());
    let painter = ui.painter_at(rect);
    let grid = egui::Rect::from_min_size(
        rect.min + egui::vec2(label_w, 0.0),
        egui::vec2(width - label_w, height),
    );
    #[allow(clippy::cast_precision_loss)]
    let (cw, ch) = (grid.width() / n as f32, grid.height() / s as f32);
    let cell_rect = |i: usize, j: usize| {
        #[allow(clippy::cast_precision_loss)]
        let (x, y) = (i as f32, (s - 1 - j) as f32);
        egui::Rect::from_min_size(
            grid.min + egui::vec2(x * cw, y * ch),
            egui::vec2(cw + 0.5, ch + 0.5),
        )
    };
    for (i, row) in map.cells.iter().enumerate() {
        for (j, c) in row.iter().enumerate() {
            painter.rect_filled(cell_rect(i, j), 0.0, state_color(c.state));
        }
    }
    // The targets as written (spin 0), and the chosen profile.
    let zero = map.spin_index(0.0);
    let zy = cell_rect(0, zero).center().y;
    painter.line_segment(
        [egui::pos2(grid.left(), zy), egui::pos2(grid.right(), zy)],
        egui::Stroke::new(1.0, egui::Color32::from_white_alpha(140)),
    );
    if let Some(p) = profile {
        let pts: Vec<egui::Pos2> = p
            .iter()
            .enumerate()
            .map(|(i, &j)| cell_rect(i, j).center())
            .collect();
        painter.add(egui::Shape::line(
            pts,
            egui::Stroke::new(2.5, ui.visuals().hyperlink_color),
        ));
    }
    for (i, pin) in pins.iter().enumerate() {
        if let Some(j) = pin {
            painter.circle_filled(cell_rect(i, *j).center(), 3.5, egui::Color32::WHITE);
        }
    }
    // Axis words.
    let weak = ui.visuals().weak_text_color();
    let font = egui::FontId::proportional(10.0);
    for (deg, y) in [
        (map.spins_deg[s - 1], grid.top() + 6.0),
        (0.0, zy),
        (map.spins_deg[0], grid.bottom() - 6.0),
    ] {
        painter.text(
            egui::pos2(rect.left() + label_w - 4.0, y),
            egui::Align2::RIGHT_CENTER,
            format!("{deg:+.0}°"),
            font.clone(),
            weak,
        );
    }
    painter.text(
        egui::pos2(grid.left(), grid.bottom() + 8.0),
        egui::Align2::LEFT_CENTER,
        plan.names.first().cloned().unwrap_or_default(),
        font.clone(),
        weak,
    );
    painter.text(
        egui::pos2(grid.right(), grid.bottom() + 8.0),
        egui::Align2::RIGHT_CENTER,
        plan.names.last().cloned().unwrap_or_default(),
        font,
        weak,
    );
    // Hover and click.
    let at = |pos: egui::Pos2| -> Option<(usize, usize)> {
        if !grid.contains(pos) {
            return None;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let i = ((pos.x - grid.left()) / cw) as usize;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let r = ((pos.y - grid.top()) / ch) as usize;
        let j = s.checked_sub(1 + r)?;
        (i < n).then_some((i, j))
    };
    let mut response = response;
    if let Some((i, j)) = response.hover_pos().and_then(at)
        && let Some(c) = map.cells.get(i).and_then(|r| r.get(j))
    {
        let text = fill(
            tw(W::OptHover),
            &[
                &plan.names.get(i).cloned().unwrap_or_default(),
                &format!("{:+.0}", map.spins_deg[j]),
                &state_word(c.state),
                &format!("{:.1}", c.a5_deg),
                &format!("{:.1}", c.limit_margin_deg),
            ],
        );
        response = response.on_hover_text(text);
    }
    if response.clicked() {
        return response.interact_pointer_pos().and_then(at);
    }
    None
}

/// The six axes along the path, each between its limits (bottom: min,
/// top: max).
fn joint_chart(ui: &mut egui::Ui, plan: &SpinPlan, profile: &[usize], model: &RobotModel) {
    const COLORS: [egui::Color32; 6] = [
        egui::Color32::from_rgb(90, 160, 255),
        egui::Color32::from_rgb(110, 210, 140),
        egui::Color32::from_rgb(240, 200, 80),
        egui::Color32::from_rgb(240, 120, 90),
        egui::Color32::from_rgb(200, 120, 240),
        egui::Color32::from_rgb(120, 220, 230),
    ];
    let joints: Vec<[f64; 6]> = profile
        .iter()
        .enumerate()
        .filter_map(|(i, &j)| plan.map.cells.get(i)?.get(j)?.joints)
        .collect();
    if joints.len() < 2 {
        return;
    }
    let width = ui.available_width().max(120.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 120.0), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, ui.visuals().extreme_bg_color);
    // The last 10 % toward each limit.
    let band = egui::Color32::from_rgba_unmultiplied(214, 168, 48, 28);
    painter.rect_filled(
        egui::Rect::from_min_max(
            rect.min,
            egui::pos2(rect.right(), rect.top() + rect.height() * 0.1),
        ),
        0.0,
        band,
    );
    painter.rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(rect.left(), rect.bottom() - rect.height() * 0.1),
            rect.max,
        ),
        0.0,
        band,
    );
    #[allow(clippy::cast_precision_loss)]
    let dx = rect.width() / (joints.len() - 1) as f32;
    for (axis, color) in COLORS.iter().enumerate() {
        let lim = &model.limits[axis];
        let span = (lim.max - lim.min).max(1e-9);
        let pts: Vec<egui::Pos2> = joints
            .iter()
            .enumerate()
            .map(|(k, j)| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
                let f = ((j[axis] - lim.min) / span) as f32;
                #[allow(clippy::cast_precision_loss)]
                egui::pos2(
                    rect.left() + dx * k as f32,
                    rect.bottom() - f * rect.height(),
                )
            })
            .collect();
        painter.add(egui::Shape::line(pts, egui::Stroke::new(1.6, *color)));
    }
    ui.horizontal_wrapped(|ui| {
        for (axis, color) in COLORS.iter().enumerate() {
            kit::legend(ui, *color, &format!("A{}", axis + 1));
        }
    });
}

impl OpenStationApp {
    /// Analyze the path the Optimize view is on now (verification scenes).
    pub(super) fn analyze_now(&mut self) {
        let o = self.work.opt.options;
        let (key, plan) = if self.automation.state.cell.is_some() {
            let Some(r) = self.cell_ui.selected_routine_index() else {
                return;
            };
            (
                OptKey::Backup(r),
                self.automation.state.spin_plan_backup(r, &o),
            )
        } else {
            let p = self.work.selected_path;
            (
                OptKey::Station(p),
                self.automation.state.spin_plan_station(p, &o),
            )
        };
        if let Ok(plan) = plan {
            let pins = vec![None; plan.points.len()];
            let profile = best_profile(&plan.map, &o, &pins);
            self.work.opt.run = Some(OptRun {
                key,
                plan,
                pins,
                profile,
            });
        }
    }

    /// The Optimize view: station path (without a backup) or the selected
    /// backup routine.
    #[allow(clippy::too_many_lines)]
    pub(super) fn optimizer_panel(&mut self, ui: &mut egui::Ui) {
        let cell_mode = self.automation.state.cell.is_some();
        let key = if cell_mode {
            self.cell_ui.selected_routine_index().map(OptKey::Backup)
        } else {
            let n = self.automation.state.program.paths.len();
            (n > 0).then(|| OptKey::Station(self.work.selected_path.min(n - 1)))
        };
        let mut analyze = false;
        kit::card(ui, tw(W::OptTitle), |ui| {
            ui.label(egui::RichText::new(tw(W::OptHint)).small().weak());
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(tw(W::PathLabel));
                if cell_mode {
                    let name = key
                        .and_then(|k| match k {
                            OptKey::Backup(r) => self
                                .automation
                                .state
                                .cell
                                .as_ref()
                                .and_then(|c| c.build.routines.get(r))
                                .map(|r| r.name.clone()),
                            OptKey::Station(_) => None,
                        })
                        .unwrap_or_else(|| tw(W::PickAPath).to_owned());
                    ui.strong(name);
                } else {
                    let names: Vec<String> = self
                        .automation
                        .state
                        .program
                        .paths
                        .iter()
                        .map(|p| p.name.clone())
                        .collect();
                    let sel = self.work.selected_path.min(names.len().saturating_sub(1));
                    egui::ComboBox::from_id_salt("opt_path")
                        .selected_text(names.get(sel).cloned().unwrap_or_default())
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for (i, n) in names.iter().enumerate() {
                                ui.selectable_value(&mut self.work.selected_path, i, n);
                            }
                        });
                }
            });
            let o = &mut self.work.opt.options;
            egui::Grid::new("opt_options")
                .num_columns(4)
                .spacing([8.0, 4.0])
                .show(ui, |ui| {
                    let deg = |ui: &mut egui::Ui, v: &mut f64, lo: f64, hi: f64| {
                        ui.add(
                            crate::ui::kit::num(v)
                                .range(lo..=hi)
                                .speed(0.5)
                                .max_decimals(1)
                                .suffix("°"),
                        );
                    };
                    ui.label(tw(W::OptStep));
                    deg(ui, &mut o.step_deg, 1.0, 45.0);
                    ui.label(tw(W::OptRange));
                    deg(ui, &mut o.range_deg, 10.0, 180.0);
                    ui.end_row();
                    ui.label(tw(W::OptLimitMargin));
                    deg(ui, &mut o.limit_margin_deg, 0.0, 90.0);
                    ui.label(tw(W::OptWristMargin));
                    deg(ui, &mut o.wrist_margin_deg, 0.0, 90.0);
                    ui.end_row();
                    ui.label(tw(W::OptFlip));
                    deg(ui, &mut o.max_jump_deg, 5.0, 180.0);
                    ui.end_row();
                });
            ui.add_space(4.0);
            if kit::primary(ui, tw(W::OptAnalyze), key.is_some()).clicked() {
                analyze = true;
            }
        });
        if analyze && let Some(k) = key {
            let o = self.work.opt.options;
            let plan = match k {
                OptKey::Station(p) => self.automation.state.spin_plan_station(p, &o),
                OptKey::Backup(r) => self.automation.state.spin_plan_backup(r, &o),
            };
            match plan {
                Ok(plan) => {
                    let pins = vec![None; plan.points.len()];
                    let profile = best_profile(&plan.map, &o, &pins);
                    self.work.opt.error = None;
                    self.status = fill(
                        tw(W::OptAnalyzed),
                        &[&plan.path, &plan.points.len(), &plan.map.spins_deg.len()],
                    );
                    self.work.opt.run = Some(OptRun {
                        key: k,
                        plan,
                        pins,
                        profile,
                    });
                }
                Err(e) => self.work.opt.error = Some(e),
            }
        }
        if let Some(e) = &self.work.opt.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        let Some(run) = self.work.opt.run.as_mut().filter(|r| Some(r.key) == key) else {
            return;
        };
        let o = run.plan.options;
        let mut clicked = None;
        kit::card(ui, tw(W::OptMapTitle), |ui| {
            clicked = spin_map_widget(ui, &run.plan, run.profile.as_deref(), &run.pins);
            ui.horizontal_wrapped(|ui| {
                for s in [
                    CellState::Ok,
                    CellState::NearLimit,
                    CellState::NearWrist,
                    CellState::Unreachable,
                ] {
                    kit::legend(ui, state_color(s), state_word(s));
                }
            });
            ui.label(egui::RichText::new(tw(W::OptMapHint)).small().weak());
        });
        if let Some((i, j)) = clicked
            && let Some(pin) = run.pins.get_mut(i)
        {
            *pin = if *pin == Some(j) { None } else { Some(j) };
            run.profile = best_profile(&run.plan.map, &o, &run.pins);
        }
        let zero = run.plan.map.spin_index(0.0);
        let written = vec![zero; run.plan.points.len()];
        let mut apply = false;
        let mut clear = false;
        kit::card(ui, tw(W::OptResultTitle), |ui| {
            ui.label(fill(
                tw(W::OptWritten),
                &[&verdict_line(verdict(&run.plan.map, &written, &o))],
            ));
            match &run.profile {
                Some(p) => {
                    ui.label(
                        egui::RichText::new(fill(
                            tw(W::OptOptimized),
                            &[&verdict_line(verdict(&run.plan.map, p, &o))],
                        ))
                        .strong(),
                    );
                }
                None => {
                    ui.colored_label(ui.visuals().error_fg_color, tw(W::OptNoProfile));
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if kit::primary(ui, tw(W::OptApply), run.profile.is_some()).clicked() {
                    apply = true;
                }
                if ui
                    .add_enabled(
                        run.pins.iter().any(Option::is_some),
                        egui::Button::new(tw(W::OptClearPins)),
                    )
                    .clicked()
                {
                    clear = true;
                }
            });
        });
        if let Some(p) = &run.profile {
            // The model the plan was made with: a backup routine's cell
            // robot, a station path's station robot.
            let state = &self.automation.state;
            let model = match (run.key, state.cell.as_ref(), state.robot.as_ref()) {
                (OptKey::Backup(_), Some(cell), _) => cell.robot().clone(),
                (_, _, Some(robot)) => robot.model.clone(),
                _ => RobotModel::irb4600_40_255(),
            };
            kit::card(ui, tw(W::OptJointsTitle), |ui| {
                joint_chart(ui, &run.plan, p, &model);
            });
        }
        if clear {
            run.pins.iter_mut().for_each(|p| *p = None);
            run.profile = best_profile(&run.plan.map, &o, &run.pins);
        }
        if apply && let Some(p) = run.profile.clone() {
            let plan = run.plan.clone();
            match self.automation.state.apply_spins(&plan, &p) {
                Ok(n) => {
                    self.status = fill(tw(W::OptApplied), &[&plan.path, &n]);
                    // The targets moved: the map is of the old ones.
                    self.work.opt.run = None;
                    if let Some(cell) = self.automation.state.cell.as_ref() {
                        self.cell_ui.after_edit(&cell.build);
                        self.check_reach();
                    }
                }
                Err(e) => self.work.opt.error = Some(e),
            }
        }
    }
}
