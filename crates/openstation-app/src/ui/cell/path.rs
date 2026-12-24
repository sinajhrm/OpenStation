//! The path editor of an opened backup: a routine's moves listed, edited,
//! added, taught, reordered, removed, reversed, and the whole path moved
//! or turned — the same work a station's paths offer, written into the
//! backup's RAPID text one undoable patch at a time.

use super::{
    CellTab, CellUi, EditAction, OpenStationApp, Pick, Selection, fill, kind_word, name_field,
    source_line,
};
use crate::api::Call;
use crate::cellpaths::MoveStyle;
use crate::i18n::{CellText as C, WorkText as W, tc, tw};
use crate::imported::{CellBuild, ImportedCell, InsertAt};
use crate::program;
use crate::ui::objmenu::MenuAct;
use eframe::egui;
use glam::{DQuat, DVec2, DVec3, EulerRot};
use program_ir::ir::MotionKind;
use station_model::scene::Pose;

/// A structural edit of a backup's path, asked for by the panel, the
/// tree or a shortcut.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::ui) enum PathOp {
    /// A move to a declared target.
    Add { at: InsertAt, target: usize },
    /// Remove moves.
    Delete(Vec<usize>),
    /// One place earlier or later.
    Shift { mv: usize, earlier: bool },
    /// MoveJ ↔ MoveL (a MoveC splits in two).
    Kind { mv: usize, kind: MotionKind },
    /// This move and the next become one MoveC.
    Join(usize),
    /// Another destination (or circle point).
    Target { mv: usize, target: usize, via: bool },
    /// Run the routine the other way round.
    Reverse(usize),
    /// One speed and/or zone for every move.
    Motion {
        routine: usize,
        speed: Option<String>,
        zone: Option<String>,
    },
    /// Move or turn every target of the routine (world coordinates).
    Transform { routine: usize, delta: Pose },
    /// A new empty path in a module.
    NewPath { module: usize },
    /// Remove a routine.
    DeleteRoutine(usize),
    /// Add a call of a procedure.
    Call { at: InsertAt, name: String },
    /// Run only this routine.
    Simulate(usize),
    /// Put RAPID instruction lines into a routine (paste).
    PasteLines { at: InsertAt, text: String },
    /// Paste a whole routine into a module, after a routine of it.
    PasteRoutine {
        module: usize,
        after: Option<usize>,
        text: String,
    },
    /// Paste a robtarget declaration into a module.
    PasteTarget { module: usize, text: String },
}

impl CellUi {
    /// The selected move, when one is.
    pub(in crate::ui) fn selected_move(&self) -> Option<usize> {
        self.sel.mv
    }

    /// The selected routine, when one is.
    pub(in crate::ui) fn selected_routine_index(&self) -> Option<usize> {
        self.sel.routine
    }

    /// The selected target, when one is.
    pub(in crate::ui) fn selected_target(&self) -> Option<usize> {
        self.sel.target
    }

    /// Where a new move goes: after the selected move, else at the end of
    /// the selected routine.
    pub(in crate::ui) fn insert_at(&self, build: &CellBuild) -> Option<InsertAt> {
        let routine = self.sel.routine?;
        match self.sel.mv {
            Some(mv) if build.moves.get(mv).is_some_and(|m| m.routine == routine) => {
                Some(InsertAt::After(mv))
            }
            _ => Some(InsertAt::End(routine)),
        }
    }

    /// Select a move (its target and routine with it) and show it in the
    /// path editor.
    pub(in crate::ui) fn select_move(&mut self, build: &CellBuild, mv: usize) {
        self.apply_pick(build, Pick::Move(mv));
    }

    /// Select a routine and show it in the path editor.
    pub(in crate::ui) fn select_routine(&mut self, build: &CellBuild, routine: usize) {
        self.apply_pick(build, Pick::Routine(routine));
    }
}

/// A target's name for a combo, with its work object when it has one.
fn target_label(cell: &ImportedCell, t: usize) -> String {
    cell.build
        .targets
        .get(t)
        .map_or_else(String::new, |x| x.name.clone())
}

/// One combo of the backup's targets; true when one was picked.
fn target_combo(
    ui: &mut egui::Ui,
    cell: &ImportedCell,
    salt: &str,
    current: &mut Option<usize>,
) -> bool {
    let before = *current;
    egui::ComboBox::from_id_salt(salt)
        .selected_text(current.map_or_else(String::new, |t| target_label(cell, t)))
        .width(150.0)
        .height(320.0)
        .show_ui(ui, |ui| {
            for (i, t) in cell.build.targets.iter().enumerate() {
                ui.selectable_value(current, Some(i), &t.name);
            }
        });
    *current != before
}

/// A combo of names; true when one was picked.
fn name_combo(
    ui: &mut egui::Ui,
    salt: &str,
    value: &mut String,
    names: &[&str],
    width: f32,
) -> bool {
    let before = value.clone();
    egui::ComboBox::from_id_salt(salt)
        .selected_text(value.clone())
        .width(width)
        .height(320.0)
        .show_ui(ui, |ui| {
            for n in names {
                ui.selectable_value(value, (*n).to_owned(), *n);
            }
        });
    *value != before
}

/// The whole-path transform the fields ask for, in world coordinates:
/// a move by `xf[0..3]` and turns about Z, Y, X by `xf[3..6]` degrees,
/// about the path's centre, in world axes or the work object's.
fn transform_delta(xf: [f64; 6], centre: DVec3, frame: Option<Pose>) -> Pose {
    let local_rot = DQuat::from_euler(
        EulerRot::ZYX,
        xf[3].to_radians(),
        xf[4].to_radians(),
        xf[5].to_radians(),
    );
    let local_move = DVec3::new(xf[0], xf[1], xf[2]);
    let (rotation, shift) = match frame {
        Some(f) => (
            f.rotation * local_rot * f.rotation.inverse(),
            f.rotation * local_move,
        ),
        None => (local_rot, local_move),
    };
    // p ↦ R (p − c) + c + d
    Pose {
        translation: centre + shift - rotation * centre,
        rotation,
    }
}

impl OpenStationApp {
    /// The Paths tab of an opened backup.
    #[allow(clippy::too_many_lines)]
    pub(in crate::ui) fn cell_path_tab(&mut self, ui: &mut egui::Ui) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let build = &cell.build;
        let busy = self.cell_ui.is_running();
        let default_module = self
            .automation
            .state
            .backup_defaults()
            .map_or(0, |d| d.module);
        let mut action: Option<EditAction> = None;
        let mut pick: Option<Pick> = None;

        // Which path.
        let sel_routine = self
            .cell_ui
            .sel
            .routine
            .filter(|r| *r < build.routines.len());
        ui.horizontal_wrapped(|ui| {
            ui.label(tw(W::PathLabel));
            let shown = sel_routine
                .and_then(|r| build.routines.get(r))
                .map_or_else(|| tw(W::PickAPath).to_owned(), |r| r.name.clone());
            egui::ComboBox::from_id_salt("cell_path_pick")
                .selected_text(shown)
                .width(170.0)
                .height(360.0)
                .show_ui(ui, |ui| {
                    for (i, r) in build.routines.iter().enumerate() {
                        let label = fill(tw(W::PathTitle), &[&r.name, &r.moves.len()]);
                        if ui.selectable_label(sel_routine == Some(i), label).clicked() {
                            pick = Some(Pick::Routine(i));
                        }
                    }
                });
            if ui
                .button(tw(W::NewPath))
                .on_hover_text(tw(W::NewPathBackupHint))
                .clicked()
            {
                action = Some(EditAction::Path(PathOp::NewPath {
                    module: sel_routine
                        .and_then(|r| cell.routine_module(r))
                        .unwrap_or(default_module),
                }));
            }
        });
        let Some(ri) = sel_routine else {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(tw(W::PathPickHint)).weak());
            if let Some(p) = pick {
                self.cell_ui.apply_pick(build, p);
            }
            if let Some(a) = action {
                self.apply_edit(a);
            }
            return;
        };
        let Some(r) = build.routines.get(ri) else {
            return;
        };
        let cu = &mut self.cell_ui;
        if let Some(at) = r.at {
            source_line(ui, cell, at);
        }
        if r.has_branches {
            ui.colored_label(ui.visuals().warn_fg_color, tw(W::PathBranches));
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(r.runnable && !busy, egui::Button::new(tw(W::SimulatePath)))
                .on_hover_text(tw(W::SimulatePathBackupHint))
                .clicked()
            {
                action = Some(EditAction::Path(PathOp::Simulate(ri)));
            }
            if ui
                .add_enabled(r.moves.len() >= 2, egui::Button::new(tw(W::ReversePath)))
                .on_hover_text(tw(W::ReverseBackupHint))
                .clicked()
            {
                action = Some(EditAction::Path(PathOp::Reverse(ri)));
            }
            if ui
                .button(tw(W::DeletePath))
                .on_hover_text(tw(W::DeleteRoutineHint))
                .clicked()
            {
                action = Some(EditAction::Path(PathOp::DeleteRoutine(ri)));
            }
        });

        // The moves.
        ui.separator();
        ui.strong(fill(tw(W::MovesTitle), &[&r.moves.len()]));
        if r.moves.is_empty() {
            ui.label(egui::RichText::new(tw(W::PathEmptyBackupHint)).weak());
        }
        let moves: Vec<usize> = r.moves.clone().collect();
        let row_h = ui.spacing().interact_size.y + 2.0;
        let first = r.moves.start;
        let last = r.moves.end.saturating_sub(1);
        egui::ScrollArea::vertical()
            .id_salt("cell_path_rows")
            .max_height(280.0)
            .min_scrolled_height(140.0)
            .auto_shrink([false, true])
            .show_rows(ui, row_h, moves.len(), |ui, range| {
                for &mi in moves.get(range).unwrap_or_default() {
                    let Some(m) = build.moves.get(mi) else {
                        continue;
                    };
                    ui.horizontal(|ui| {
                        let mut text = format!(
                            "{:>3}  {} {}",
                            mi - first + 1,
                            kind_word(m.kind),
                            cell.move_target_text(mi)
                        );
                        if let Some(via) = cell.move_via_text(mi) {
                            text = format!(
                                "{:>3}  MoveC {via} – {}",
                                mi - first + 1,
                                cell.move_target_text(mi)
                            );
                        }
                        let _ = write_speed_zone(&mut text, &m.speed, &m.zone);
                        let on = cu.sel.mv == Some(mi);
                        let resp = ui
                            .add(
                                egui::Button::selectable(on, egui::RichText::new(text).monospace())
                                    .truncate(),
                            )
                            .on_hover_text(cell.describe_at(m.at));
                        if resp.clicked() {
                            pick = Some(Pick::Move(mi));
                        }
                    });
                }
            });

        // What to do with the selected move.
        let chosen = cu.sel.mv.filter(|m| r.moves.contains(m));
        let movable = chosen.is_some_and(|m| cell.move_is_movable(m));
        ui.horizontal_wrapped(|ui| {
            let ctx = ui.ctx().clone();
            let key = |c: super::super::shell::Command| {
                super::super::shell::shortcut_text(&ctx, c).unwrap_or_default()
            };
            use super::super::shell::Command as K;
            if ui
                .add_enabled(
                    movable && chosen.is_some_and(|m| m > first),
                    egui::Button::new(tw(W::RowUp)),
                )
                .on_hover_text(key(K::MoveUp))
                .clicked()
                && let Some(mv) = chosen
            {
                action = Some(EditAction::Path(PathOp::Shift { mv, earlier: true }));
            }
            if ui
                .add_enabled(
                    movable && chosen.is_some_and(|m| m < last),
                    egui::Button::new(tw(W::RowDown)),
                )
                .on_hover_text(key(K::MoveDown))
                .clicked()
                && let Some(mv) = chosen
            {
                action = Some(EditAction::Path(PathOp::Shift { mv, earlier: false }));
            }
            if ui
                .add_enabled(movable, egui::Button::new(tw(W::RemoveMove)))
                .on_hover_text(key(K::Delete))
                .clicked()
                && let Some(mv) = chosen
            {
                action = Some(EditAction::Path(PathOp::Delete(vec![mv])));
            }
        });
        if chosen.is_some() && !movable {
            ui.label(egui::RichText::new(tw(W::NotMovable)).small().weak());
        }

        // The selected move.
        if let Some(mi) = cu.sel.mv.filter(|m| r.moves.contains(m))
            && let Some(m) = build.moves.get(mi)
        {
            ui.separator();
            ui.strong(fill(
                tw(W::PathMoveTitle),
                &[&(mi - first + 1), &kind_word(m.kind)],
            ));
            if let Some(at) = m.at {
                source_line(ui, cell, at);
            }
            if m.kind == MotionKind::JointAbsolute {
                ui.label(egui::RichText::new(tw(W::AbsJNote)).weak());
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tw(W::KindLabel));
                    for kind in [MotionKind::Joint, MotionKind::Linear] {
                        if ui
                            .selectable_label(m.kind == kind, kind_word(kind))
                            .clicked()
                            && m.kind != kind
                        {
                            action = Some(EditAction::Path(PathOp::Kind { mv: mi, kind }));
                        }
                    }
                    let next_plain = build.moves.get(mi + 1).is_some_and(|n| {
                        n.routine == ri && matches!(n.kind, MotionKind::Joint | MotionKind::Linear)
                    });
                    let plain = matches!(m.kind, MotionKind::Joint | MotionKind::Linear);
                    if m.kind == MotionKind::Circular {
                        let _ = ui.selectable_label(true, "MoveC");
                    } else if ui
                        .add_enabled(plain && next_plain, egui::Button::new(tw(W::JoinArc)))
                        .on_hover_text(tw(W::JoinArcHint))
                        .clicked()
                    {
                        action = Some(EditAction::Path(PathOp::Join(mi)));
                    }
                });
                if m.kind == MotionKind::Circular {
                    ui.label(egui::RichText::new(tw(W::SplitArcHint)).small().weak());
                }
                let mut to = m.target;
                ui.horizontal_wrapped(|ui| {
                    ui.label(tw(W::ToLabel));
                    if target_combo(ui, cell, "cell_move_to", &mut to)
                        && let Some(t) = to
                    {
                        action = Some(EditAction::Path(PathOp::Target {
                            mv: mi,
                            target: t,
                            via: false,
                        }));
                    }
                    if m.target.is_none() {
                        ui.label(
                            egui::RichText::new(cell.move_target_text(mi))
                                .monospace()
                                .weak(),
                        );
                    }
                });
                if m.kind == MotionKind::Circular {
                    let mut via = m.via;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tw(W::ViaLabel));
                        if target_combo(ui, cell, "cell_move_via", &mut via)
                            && let Some(t) = via
                        {
                            action = Some(EditAction::Path(PathOp::Target {
                                mv: mi,
                                target: t,
                                via: true,
                            }));
                        }
                    });
                }
            }
            if cu.move_fields_for != Some((mi, cell.revision())) {
                cu.speed_text.clone_from(&m.speed);
                cu.zone_text.clone_from(&m.zone);
                cu.move_fields_for = Some((mi, cell.revision()));
            }
            if name_field(
                ui,
                tc(C::MoveSpeed),
                "cell_path_speed",
                &mut cu.speed_text,
                &program::SPEEDS,
                &m.speed,
            ) {
                action = Some(EditAction::Speed(mi, cu.speed_text.trim().to_owned()));
            }
            if name_field(
                ui,
                tc(C::MoveZone),
                "cell_path_zone",
                &mut cu.zone_text,
                &program::ZONES,
                &m.zone,
            ) {
                action = Some(EditAction::Zone(mi, cu.zone_text.trim().to_owned()));
            }
            if let Some(t) = m.target
                && ui.button(tc(C::MoveRobotHere)).clicked()
            {
                action = Some(EditAction::RobotTo(t));
            }
        }

        // Adding moves.
        ui.separator();
        let at = cu.insert_at(build);
        egui::CollapsingHeader::new(tw(W::AddMovesTitle))
            .id_salt("cell_path_add")
            .default_open(true)
            .show(ui, |ui| {
                let where_text = match at {
                    Some(InsertAt::After(mv)) => fill(tw(W::InsertAfter), &[&(mv - first + 1)]),
                    _ => tw(W::InsertAtEnd).to_owned(),
                };
                ui.label(egui::RichText::new(where_text).weak());
                // How new moves are written: like their neighbour unless
                // changed here.
                if cu.style.as_ref().is_none_or(|(r, _)| *r != ri) {
                    cu.style = self
                        .automation
                        .state
                        .backup_move_style(ri, cu.sel.mv)
                        .map(|s| (ri, s));
                }
                if let Some((_, style)) = cu.style.as_mut() {
                    style_editor(ui, cell, style);
                }
                if cu.add_target.is_none() {
                    cu.add_target = cu.sel.target;
                }
                ui.horizontal_wrapped(|ui| {
                    target_combo(ui, cell, "cell_add_target", &mut cu.add_target);
                    if ui
                        .add_enabled(
                            cu.add_target.is_some() && at.is_some(),
                            egui::Button::new(tw(W::AddMoveButton)),
                        )
                        .on_hover_text(tw(W::AddMoveBackupHint))
                        .clicked()
                        && let (Some(at), Some(target)) = (at, cu.add_target)
                    {
                        action = Some(EditAction::Path(PathOp::Add { at, target }));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    // Through the engine (`path.teach`), written as the
                    // style above says.
                    let call = at.and_then(|at| {
                        let (_, style) = cu.style.as_ref()?;
                        teach_call(cell, at, style, None)
                    });
                    if ui
                        .add_enabled(call.is_some(), egui::Button::new(tw(W::TeachHere)))
                        .on_hover_text(tw(W::TeachBackupHint))
                        .clicked()
                        && let Some(call) = call
                    {
                        action = Some(EditAction::Menu(MenuAct::Call(call)));
                    }
                });
                ui.label(egui::RichText::new(tw(W::PlaceBackupHint)).small().weak());
                ui.horizontal_wrapped(|ui| {
                    let runnable: Vec<&str> = build
                        .routines
                        .iter()
                        .enumerate()
                        .filter(|(i, x)| x.runnable && *i != ri)
                        .map(|(_, x)| x.name.as_str())
                        .collect();
                    if cu.call_name.is_empty()
                        && let Some(n) = runnable.first()
                    {
                        cu.call_name = (*n).to_owned();
                    }
                    name_combo(ui, "cell_call_pick", &mut cu.call_name, &runnable, 150.0);
                    if ui
                        .add_enabled(
                            at.is_some() && !cu.call_name.is_empty(),
                            egui::Button::new(tw(W::AddCall)),
                        )
                        .on_hover_text(tw(W::AddCallHint))
                        .clicked()
                        && let Some(at) = at
                    {
                        action = Some(EditAction::Path(PathOp::Call {
                            at,
                            name: cu.call_name.clone(),
                        }));
                    }
                });
            });

        // The whole path.
        egui::CollapsingHeader::new(tw(W::WholePathTitle))
            .id_salt("cell_path_whole")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(tw(W::SpeedForAll));
                    let mut speed = String::new();
                    if name_combo(ui, "cell_all_speed", &mut speed, &program::SPEEDS, 70.0) {
                        action = Some(EditAction::Path(PathOp::Motion {
                            routine: ri,
                            speed: Some(speed),
                            zone: None,
                        }));
                    }
                    ui.label(tw(W::ZoneForAll));
                    let mut zone = String::new();
                    if name_combo(ui, "cell_all_zone", &mut zone, &program::ZONES, 60.0) {
                        action = Some(EditAction::Path(PathOp::Motion {
                            routine: ri,
                            speed: None,
                            zone: Some(zone),
                        }));
                    }
                });
                let targets = cell.routine_targets(ri);
                let shared = cell.routine_targets_shared(ri);
                ui.add_space(4.0);
                ui.label(fill(tw(W::TransformTitle), &[&targets.len()]));
                if shared > 0 {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        fill(tc(C::ShiftShared), &[&shared]),
                    );
                }
                let frame = build
                    .moves
                    .get(r.moves.clone())
                    .and_then(|ms| ms.first())
                    .and_then(|m| cell.frame_world(&m.frame).map(|f| (m.frame.clone(), f)));
                ui.horizontal(|ui| {
                    ui.radio_value(&mut cu.xf_in_wobj, false, tc(C::CoordWorld));
                    let name = frame
                        .as_ref()
                        .map_or_else(|| "wobj0".to_owned(), |(f, _)| cell.frame_name(f));
                    ui.radio_value(&mut cu.xf_in_wobj, true, fill(tw(W::InWobj), &[&name]));
                });
                egui::Grid::new("cell_path_xf")
                    .num_columns(7)
                    .spacing([4.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(tw(W::MoveBy));
                        for (v, axis) in cu.xf[..3].iter_mut().zip(["X", "Y", "Z"]) {
                            ui.label(axis);
                            ui.add(crate::ui::kit::num(v).speed(0.5).max_decimals(3));
                        }
                        ui.end_row();
                        ui.label(tw(W::TurnBy));
                        for (v, axis) in cu.xf[3..].iter_mut().zip(["Z", "Y", "X"]) {
                            ui.label(axis);
                            ui.add(
                                crate::ui::kit::num(v)
                                    .speed(0.2)
                                    .max_decimals(3)
                                    .suffix("°"),
                            );
                        }
                        ui.end_row();
                    });
                ui.horizontal_wrapped(|ui| {
                    let any = cu.xf.iter().any(|v| *v != 0.0);
                    let centre = cell.routine_centre(ri);
                    if ui
                        .add_enabled(any && centre.is_some(), egui::Button::new(tc(C::Apply)))
                        .on_hover_text(tw(W::TransformHint))
                        .clicked()
                        && let Some(c) = centre
                    {
                        let f = if cu.xf_in_wobj {
                            frame.as_ref().map(|(_, f)| *f)
                        } else {
                            None
                        };
                        action = Some(EditAction::Path(PathOp::Transform {
                            routine: ri,
                            delta: transform_delta(cu.xf, c, f),
                        }));
                        cu.xf = [0.0; 6];
                    }
                    if ui
                        .add_enabled(any, egui::Button::new(tc(C::Reset)))
                        .clicked()
                    {
                        cu.xf = [0.0; 6];
                    }
                });
                ui.label(egui::RichText::new(tw(W::DragPathHint)).small().weak());
            });

        if let Some(p) = pick {
            self.cell_ui.apply_pick(build, p);
        }
        if let Some(a) = action {
            self.apply_edit(a);
        }
    }

    /// Apply a path edit, select what it made, and say what happened.
    #[allow(clippy::too_many_lines)]
    pub(in crate::ui) fn apply_path_op(&mut self, op: PathOp) {
        let state = &mut self.automation.state;
        let Some(cell) = state.cell.as_ref() else {
            return;
        };
        let routine_of = |mv: usize| cell.build.moves.get(mv).map(|m| m.routine);
        let style_routine = match &op {
            PathOp::Add { at, .. } | PathOp::Call { at, .. } => match at {
                InsertAt::Before(m) | InsertAt::After(m) => routine_of(*m),
                InsertAt::End(r) => Some(*r),
            },
            _ => None,
        };
        let style = style_routine.and_then(|r| {
            self.cell_ui
                .style
                .as_ref()
                .filter(|(sr, _)| *sr == r)
                .map(|(_, s)| s.clone())
                .or_else(|| state.backup_move_style(r, self.cell_ui.sel.mv))
        });
        let style_or = |kind: Option<MotionKind>| -> Result<MoveStyle, String> {
            let mut s = style.clone().ok_or_else(|| tw(W::PickAPath).to_owned())?;
            if let Some(k) = kind {
                s.kind = k;
            }
            Ok(s)
        };
        // Ok(what to select): a move, a routine by name, or nothing new.
        enum Then {
            Move(usize),
            Routine(String),
            Keep,
        }
        let result: Result<Then, String> = match op {
            PathOp::Simulate(r) => {
                if let Some(name) = cell.build.routines.get(r).map(|x| x.name.clone()) {
                    self.cell_ui.entry = name;
                    self.start_cell_run();
                }
                return;
            }
            PathOp::Add { at, target } => style_or(None)
                .and_then(|s| state.backup_add_move(at, &s, target))
                .map(|a| Then::Move(a.index)),
            PathOp::Delete(moves) => {
                let keep = moves.iter().min().copied();
                state
                    .edit_backup(|c| c.delete_moves(&moves))
                    .map(|_| keep.map_or(Then::Keep, Then::Move))
            }
            PathOp::Shift { mv, earlier } => state
                .edit_backup(|c| c.shift_move(mv, earlier))
                .map(Then::Move),
            PathOp::Kind { mv, kind } => state
                .edit_backup(|c| c.set_move_kind(mv, kind))
                .map(|()| Then::Move(mv)),
            PathOp::Join(mv) => state.edit_backup(|c| c.join_as_circle(mv)).map(Then::Move),
            PathOp::Target { mv, target, via } => state
                .edit_backup(|c| c.set_move_target(mv, target, via))
                .map(|()| Then::Move(mv)),
            PathOp::Reverse(r) => state
                .edit_backup(|c| c.reverse_routine(r))
                .map(|_| Then::Keep),
            PathOp::Motion {
                routine,
                speed,
                zone,
            } => state
                .edit_backup(|c| c.set_routine_motion(routine, speed.as_deref(), zone.as_deref()))
                .map(|_| Then::Keep),
            PathOp::Transform { routine, delta } => state
                .backup_transform_routine(routine, delta)
                .map(|_| Then::Keep),
            PathOp::NewPath { module } => state
                .edit_backup(|c| c.add_path(module, ""))
                .map(Then::Routine),
            PathOp::DeleteRoutine(r) => state
                .edit_backup(|c| c.delete_routine(r))
                .map(|_| Then::Keep),
            PathOp::Call { at, name } => state
                .edit_backup(|c| c.insert_call(at, &name))
                .map(|()| Then::Keep),
            PathOp::PasteLines { at, text } => state
                .edit_backup(|c| c.insert_lines(at, &text))
                .map(|_| Then::Keep),
            PathOp::PasteRoutine {
                module,
                after,
                text,
            } => state
                .edit_backup(|c| c.paste_routine(module, after, &text))
                .map(Then::Routine),
            PathOp::PasteTarget { module, text } => state
                .edit_backup(|c| c.paste_target(module, &text))
                .map(|_| Then::Keep),
        };
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        self.status = match &result {
            Ok(_) => fill(
                tc(C::StatusEdited),
                &[&cell.edits().last().map_or("", String::as_str)],
            ),
            Err(e) => fill(tc(C::StatusEditFailed), &[e]),
        };
        let cu = &mut self.cell_ui;
        cu.after_edit(&cell.build);
        match result {
            Ok(Then::Move(mv)) if mv < cell.build.moves.len() => {
                let routine = cu.sel.routine;
                if routine.is_none_or(|r| cell.build.moves.get(mv).is_some_and(|m| m.routine == r))
                {
                    cu.select_move(&cell.build, mv);
                }
            }
            Ok(Then::Routine(name)) => {
                if let Some(r) = cell.build.routine_by_name(&name) {
                    cu.select_routine(&cell.build, r);
                }
            }
            Ok(Then::Move(_)) => {
                // The last move went: keep the routine selected.
                cu.sel.mv = None;
                cu.sel.target = None;
            }
            Ok(Then::Keep) | Err(_) => {}
        }
        cu.tab = CellTab::Path;
        cu.style = None;
        self.focus = super::super::Focus::Cell;
        self.check_reach();
    }

    /// The Target tool in an opened backup: a click on a surface adds a
    /// move to a new target there, to the selected path.
    pub(in crate::ui) fn cell_place_click(&mut self, pixel: DVec2, vp: DVec2) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let Some(at) = self.cell_ui.insert_at(&cell.build) else {
            self.status = tw(W::PlaceNeedsPath).to_owned();
            return;
        };
        let routine = match at {
            InsertAt::Before(m) | InsertAt::After(m) => {
                cell.build.moves.get(m).map_or(0, |x| x.routine)
            }
            InsertAt::End(r) => r,
        };
        let style = self
            .cell_ui
            .style
            .as_ref()
            .filter(|(r, _)| *r == routine)
            .map(|(_, s)| s.clone())
            .or_else(|| {
                self.automation
                    .state
                    .backup_move_style(routine, self.cell_ui.sel.mv)
            });
        let Some(style) = style else {
            self.status = tw(W::PlaceNeedsPath).to_owned();
            return;
        };
        match self
            .automation
            .state
            .backup_place_click(pixel, vp, at, &style)
        {
            Ok((added, point)) => {
                if let Some(cell) = self.automation.state.cell.as_ref() {
                    self.cell_ui.after_edit(&cell.build);
                    self.cell_ui.select_move(&cell.build, added.index);
                    self.cell_ui.tab = CellTab::Path;
                }
                self.focus = super::super::Focus::Cell;
                self.status = fill(
                    tw(W::StatusPlacedBackup),
                    &[
                        &added.target,
                        &format!("{:.1}, {:.1}, {:.1}", point.x, point.y, point.z),
                    ],
                );
                self.check_reach();
            }
            Err(e) => self.status = fill(tc(C::StatusEditFailed), &[&e]),
        }
    }
}

impl OpenStationApp {
    /// A path command from the keyboard or the Path menu, in an opened
    /// backup. `Err` says why nothing happened.
    pub(in crate::ui) fn cell_path_command(
        &mut self,
        cmd: super::super::shell::Command,
    ) -> Result<(), String> {
        use super::super::shell::Command as K;
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return Err(tw(W::NoBackup).to_owned());
        };
        let build = &cell.build;
        let cu = &mut self.cell_ui;
        let routine = cu.sel.routine;
        let need_path = || tw(W::PlaceNeedsPath).to_owned();
        let need_move = || tw(W::NeedsMove).to_owned();
        let action = match cmd {
            K::NewPath => {
                let module = routine
                    .and_then(|r| cell.routine_module(r))
                    .or_else(|| build.moves.first().and_then(|m| m.at).map(|a| a.module))
                    .unwrap_or(0);
                EditAction::Path(PathOp::NewPath { module })
            }
            K::TeachL | K::TeachJ => {
                // The keys (ids path.teach_l / path.teach_j) build the
                // engine's `path.teach`, written as the panel's style says.
                let at = cu.insert_at(build).ok_or_else(need_path)?;
                let kind = if cmd == K::TeachJ {
                    MotionKind::Joint
                } else {
                    MotionKind::Linear
                };
                let routine = match at {
                    InsertAt::Before(m) | InsertAt::After(m) => {
                        build.moves.get(m).map(|x| x.routine)
                    }
                    InsertAt::End(r) => Some(r),
                }
                .ok_or_else(need_path)?;
                let style = cu
                    .style
                    .as_ref()
                    .filter(|(r, _)| *r == routine)
                    .map(|(_, s)| s.clone())
                    .or_else(|| self.automation.state.backup_move_style(routine, cu.sel.mv))
                    .ok_or_else(need_path)?;
                let call = teach_call(cell, at, &style, Some(kind)).ok_or_else(need_path)?;
                EditAction::Menu(MenuAct::Call(call))
            }
            K::NextMove | K::PrevMove => {
                let r = routine
                    .and_then(|r| build.routines.get(r))
                    .ok_or_else(need_path)?;
                if r.moves.is_empty() {
                    return Err(tw(W::PathEmpty).to_owned());
                }
                let next = match (
                    cu.sel.mv.filter(|m| r.moves.contains(m)),
                    cmd == K::NextMove,
                ) {
                    (None, true) => r.moves.start,
                    (None, false) => r.moves.end - 1,
                    (Some(m), true) => (m + 1).min(r.moves.end - 1),
                    (Some(m), false) => m.saturating_sub(1).max(r.moves.start),
                };
                cu.select_move(build, next);
                return Ok(());
            }
            K::MoveUp | K::MoveDown => {
                let mv = cu.sel.mv.ok_or_else(need_move)?;
                EditAction::Path(PathOp::Shift {
                    mv,
                    earlier: cmd == K::MoveUp,
                })
            }
            K::ReversePath => EditAction::Path(PathOp::Reverse(routine.ok_or_else(need_path)?)),
            K::SimulatePath => EditAction::Path(PathOp::Simulate(routine.ok_or_else(need_path)?)),
            K::RobotToTarget => EditAction::RobotTo(cu.sel.target.ok_or_else(need_move)?),
            _ => return Ok(()),
        };
        self.apply_edit(action);
        Ok(())
    }
}

/// The engine's `path.teach` for a backup's routine: a new robtarget where
/// the robot's TCP is, at `at` (after or before a move of the routine, or
/// at its end), written as `style` says (its kind unless `kind` is given),
/// so the Command line shows everything the panel chose.
fn teach_call(
    cell: &ImportedCell,
    at: InsertAt,
    style: &MoveStyle,
    kind: Option<MotionKind>,
) -> Option<Call> {
    let build = &cell.build;
    let routine = match at {
        InsertAt::Before(m) | InsertAt::After(m) => build.moves.get(m)?.routine,
        InsertAt::End(r) => r,
    };
    let r = build.routines.get(routine)?;
    let joint = matches!(
        kind.unwrap_or(style.kind),
        MotionKind::Joint | MotionKind::JointAbsolute
    );
    let call = Call::new("path.teach")
        .with("path", &r.name)
        .with("kind", if joint { "j" } else { "l" })
        .with("speed", &style.speed)
        .with("zone", &style.zone)
        .with("tool", &style.tool)
        .with("wobj", cell.frame_name(&style.frame_ref()));
    // Moves are numbered from 1 in their routine (`Seam_1:3`).
    let number = |m: usize| {
        m.checked_sub(r.moves.start)
            .map(|k| format!("{}:{}", r.name, k + 1))
    };
    Some(match at {
        InsertAt::After(m) => call.with("after", number(m)?),
        InsertAt::Before(m) => call.with("before", number(m)?),
        InsertAt::End(_) => call,
    })
}

/// ` v100 z1` after a move's text.
fn write_speed_zone(text: &mut String, speed: &str, zone: &str) -> std::fmt::Result {
    use std::fmt::Write as _;
    write!(text, "  {speed} {zone}")
}

/// How new moves are written: kind, speed, zone, tool, work object.
fn style_editor(ui: &mut egui::Ui, cell: &ImportedCell, style: &mut MoveStyle) {
    ui.horizontal_wrapped(|ui| {
        for kind in [MotionKind::Joint, MotionKind::Linear] {
            ui.selectable_value(&mut style.kind, kind, kind_word(kind));
        }
        name_combo(
            ui,
            "cell_style_speed",
            &mut style.speed,
            &program::SPEEDS,
            64.0,
        );
        name_combo(
            ui,
            "cell_style_zone",
            &mut style.zone,
            &program::ZONES,
            56.0,
        );
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(tw(W::ToolLabel));
        let mut tools: Vec<&str> = cell.build.tools.iter().map(|t| t.name.as_str()).collect();
        if !tools.iter().any(|t| t.eq_ignore_ascii_case("tool0")) {
            tools.push("tool0");
        }
        name_combo(ui, "cell_style_tool", &mut style.tool, &tools, 100.0);
        ui.label(tw(W::InFrame));
        let shown = style
            .frame
            .and_then(|i| cell.build.frames.get(i))
            .map_or("wobj0", |f| f.name.as_str());
        egui::ComboBox::from_id_salt("cell_style_wobj")
            .selected_text(shown)
            .width(100.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut style.frame, None, "wobj0");
                for (i, f) in cell.build.frames.iter().enumerate() {
                    ui.selectable_value(&mut style.frame, Some(i), &f.name);
                }
            });
    });
}

impl Selection {
    /// Nothing but a routine is selected: the gizmo grabs the whole path.
    pub(super) fn whole_path(&self) -> Option<usize> {
        match (self.routine, self.mv, self.target, self.frame) {
            (Some(r), None, None, None) => Some(r),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn the_transform_turns_about_the_centre_in_the_chosen_axes() {
        let c = DVec3::new(100.0, 0.0, 0.0);
        // A quarter turn about world Z through the centre.
        let d = transform_delta([0.0, 0.0, 0.0, 90.0, 0.0, 0.0], c, None);
        let p = d.transform_point(DVec3::new(200.0, 0.0, 0.0));
        assert!((p - DVec3::new(100.0, 100.0, 0.0)).length() < 1e-9, "{p:?}");
        assert!((d.transform_point(c) - c).length() < 1e-9);
        // 10 mm along the work object's X, which is world Y.
        let frame = Pose {
            translation: DVec3::new(5.0, 5.0, 5.0),
            rotation: DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2),
        };
        let d = transform_delta([10.0, 0.0, 0.0, 0.0, 0.0, 0.0], c, Some(frame));
        assert!((d.transform_point(c) - (c + DVec3::new(0.0, 10.0, 0.0))).length() < 1e-9);
    }
}
