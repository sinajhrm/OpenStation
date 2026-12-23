//! Align to a frame — the Move window's second tab (Geometry ▸ Align,
//! Ctrl+Shift+G, the right-click menus of parts, paths and backup
//! routines): what moves — a part or work object, a station path, a backup
//! routine, or everything selected — the frame on it that is carried — its
//! origin, the centre of its box, one of its targets, or a point picked in
//! 3D with the axes chosen — and the frame it goes onto — the world, any
//! target, work object or part, a backup's target or work object, or a
//! point picked in 3D. Position, orientation, flip, turn and offset. The 3D
//! view shows both frames and see-through copies where things land before
//! Apply (one undo step).

use super::OpenStationApp;
use super::kit;
use super::movewin::{MoveTab, MoveUi, item_frame};
use super::shell::fill;
use super::snapview::{draw_frame, screen};
use crate::align::{self, AlignOptions, FrameChoice, MoveChange, MoveItem};
use crate::i18n::{Text, WorkText as W, tr, tw};
use crate::imported::FrameRef;
use eframe::egui;
use glam::{DQuat, DVec2, DVec3};
use station_model::mesh::Aabb;
use station_model::scene::{ObjectId, ObjectKind, Pose};

/// What moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AlignSubject {
    /// A station object: a part, a fixture, a work object.
    Object(ObjectId),
    /// A station path (index into the program's paths).
    Path(usize),
    /// An opened backup's routine (index into its routines).
    Routine(usize),
    /// Whatever is selected (targets, several parts, moves' targets, …),
    /// moved rigidly together.
    Selection,
}

/// The axes a point picked in 3D gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PickAxes {
    /// What moves: the part's own axes, a path's work object's.
    Subject,
    /// The surface's, as a target placed there gets (Z into the face).
    Surface,
    /// The world's.
    World,
}

impl PickAxes {
    fn label(self) -> &'static str {
        tw(match self {
            Self::Subject => W::AxesSubject,
            Self::Surface => W::AxesSurface,
            Self::World => W::AxesWorld,
        })
    }
}

/// Which frame the next click in the 3D view picks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum AlignPick {
    /// None: clicks select as usual.
    #[default]
    Off,
    /// The point on what moves.
    From,
    /// Where it goes.
    To,
}

/// The window's state.
#[derive(Debug, Clone)]
pub(super) struct AlignUi {
    /// What moves.
    pub subject: AlignSubject,
    /// The frame on it that is carried.
    pub from: FrameChoice,
    /// The frame it goes onto.
    pub to: FrameChoice,
    /// Position, orientation, flip, turn, offset.
    pub options: AlignOptions,
    /// The axes a picked From point gets.
    pub from_axes: PickAxes,
    /// The axes a picked To point gets.
    pub to_axes: PickAxes,
    /// What the next 3D click picks.
    pub pick: AlignPick,
    /// The Onto list's filter.
    find: String,
    /// Why the last Apply failed.
    error: Option<String>,
}

/// Kinds that can be aligned (not the robot, its links or its tool).
fn movable(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle | ObjectKind::WorkObject
    )
}

impl OpenStationApp {
    /// Open Align to a frame for `subject`, or for what is selected: a
    /// part, else the backup's selected routine, else the path being
    /// edited.
    pub(super) fn open_align(&mut self, subject: Option<AlignSubject>) {
        let Some(subject) = subject.or_else(|| self.default_align_subject()) else {
            self.status = tw(W::AlignNoSubject).to_owned();
            return;
        };
        let from = self.default_from(subject);
        self.align = Some(AlignUi {
            subject,
            from,
            to: FrameChoice::World,
            options: AlignOptions::default(),
            from_axes: PickAxes::Subject,
            to_axes: PickAxes::Surface,
            pick: AlignPick::Off,
            find: String::new(),
            error: None,
        });
        // It is the Move window's Align tab.
        self.movewin.get_or_insert_with(MoveUi::default).tab = MoveTab::Align;
        self.status = tw(W::AlignOpened).to_owned();
    }

    /// The Align tab's state, made for the selection when there is none.
    pub(super) fn ensure_align(&mut self) {
        if self.align.is_none() {
            self.open_align(None);
        }
    }

    fn default_align_subject(&self) -> Option<AlignSubject> {
        let state = &self.automation.state;
        if let super::Focus::Object(id) = self.focus
            && state.station.object(id).is_some_and(|o| movable(o.kind))
        {
            return Some(AlignSubject::Object(id));
        }
        // One path or routine selected: that path; anything else selected
        // (targets, moves, several things): the selection.
        if self.focus == super::Focus::Multi {
            let sel = &state.selection;
            let only_paths = sel.objects.is_empty()
                && sel.targets.is_empty()
                && sel.path_moves.is_empty()
                && sel.cell_targets.is_empty()
                && sel.cell_moves.is_empty();
            match (sel.paths.as_slice(), sel.cell_routines.as_slice()) {
                ([p], []) if only_paths => return Some(AlignSubject::Path(*p)),
                ([], [r]) if only_paths => return Some(AlignSubject::Routine(*r)),
                _ => {}
            }
        }
        if (matches!(self.focus, super::Focus::Target(_) | super::Focus::Multi)
            || (self.focus == super::Focus::Cell && self.cell_ui.selected_target().is_some()))
            && !self.move_items().is_empty()
        {
            return Some(AlignSubject::Selection);
        }
        if state.cell.is_some() {
            return self
                .cell_ui
                .selected_routine_index()
                .map(AlignSubject::Routine);
        }
        let n = state.program.paths.len();
        (n > 0).then(|| AlignSubject::Path(self.work.selected_path.min(n - 1)))
    }

    /// The first frame offered on a subject.
    fn default_from(&self, subject: AlignSubject) -> FrameChoice {
        self.carried_frames(subject)
            .first()
            .map_or(FrameChoice::World, |(_, f)| *f)
    }

    /// Everything that can be aligned, for the Moves list.
    fn subject_options(&self) -> Vec<(String, AlignSubject)> {
        let state = &self.automation.state;
        let n_selected = self.move_items().len();
        let mut out: Vec<(String, AlignSubject)> = Vec::new();
        if n_selected > 0 {
            out.push((
                fill(tw(W::SubjectSelection), &[&n_selected]),
                AlignSubject::Selection,
            ));
        }
        out.extend(
            state
                .station
                .objects()
                .iter()
                .filter(|o| movable(o.kind))
                .map(|o| {
                    (
                        state.frame_label(FrameChoice::Object(o.id)),
                        AlignSubject::Object(o.id),
                    )
                }),
        );
        match &state.cell {
            Some(cell) => out.extend(
                cell.build
                    .routines
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| !r.moves.is_empty())
                    .map(|(i, r)| {
                        (
                            fill(tw(W::SubjectRoutine), &[&r.name]),
                            AlignSubject::Routine(i),
                        )
                    }),
            ),
            None => {
                out.extend(
                    state.program.paths.iter().enumerate().map(|(i, p)| {
                        (fill(tw(W::SubjectPath), &[&p.name]), AlignSubject::Path(i))
                    }),
                )
            }
        }
        out
    }

    /// The subject's name.
    fn subject_name(&self, subject: AlignSubject) -> String {
        let state = &self.automation.state;
        match subject {
            AlignSubject::Object(id) => state
                .station
                .object(id)
                .map_or_else(String::new, |o| o.name.clone()),
            AlignSubject::Path(i) => state
                .program
                .paths
                .get(i)
                .map_or_else(String::new, |p| p.name.clone()),
            AlignSubject::Routine(r) => state
                .cell
                .as_ref()
                .and_then(|c| c.build.routines.get(r))
                .map_or_else(String::new, |r| r.name.clone()),
            AlignSubject::Selection => fill(tw(W::SubjectSelection), &[&self.move_items().len()]),
        }
    }

    /// What moves with a subject (for the preview and Apply).
    fn subject_items(&self, subject: AlignSubject) -> Vec<MoveItem> {
        let state = &self.automation.state;
        match subject {
            AlignSubject::Object(id) => vec![MoveItem::Object(id)],
            AlignSubject::Path(i) => state
                .path_targets(i)
                .into_iter()
                .map(MoveItem::Target)
                .collect(),
            AlignSubject::Routine(r) => state.cell.as_ref().map_or_else(Vec::new, |cell| {
                cell.routine_targets(r)
                    .into_iter()
                    .map(MoveItem::CellTarget)
                    .collect()
            }),
            AlignSubject::Selection => self.move_items(),
        }
    }

    /// Where things land if the Align tab were applied now: `(item, now,
    /// after)`.
    pub(super) fn align_preview(&self) -> Vec<(MoveItem, Pose, Pose)> {
        let Some(a) = &self.align else {
            return Vec::new();
        };
        if !(a.options.position || a.options.orientation) {
            return Vec::new();
        }
        let state = &self.automation.state;
        let (Some(from), Some(to)) = (state.frame_pose(a.from), state.frame_pose(a.to)) else {
            return Vec::new();
        };
        let d = align::alignment(from, to, &a.options);
        state.plan_move(&self.subject_items(a.subject), MoveChange::Motion(d))
    }

    /// The frames on a subject that can be carried: (label, frame).
    fn carried_frames(&self, subject: AlignSubject) -> Vec<(String, FrameChoice)> {
        let state = &self.automation.state;
        let mut out = Vec::new();
        match subject {
            AlignSubject::Object(id) => {
                out.push((tw(W::AlignFromOrigin).to_owned(), FrameChoice::Object(id)));
                if let (Some((lo, hi)), Some(w)) =
                    (state.exact_world_bounds(id), state.station.world_pose(id))
                {
                    out.push((
                        tw(W::AlignFromBox).to_owned(),
                        FrameChoice::Picked(Pose {
                            translation: (lo + hi) * 0.5,
                            rotation: w.rotation,
                        }),
                    ));
                }
            }
            AlignSubject::Path(i) => {
                let first = state
                    .program
                    .paths
                    .get(i)
                    .and_then(|p| p.rows.first())
                    .map(|r| r.target);
                if let Some(t) = first
                    && let Some(target) = state.station.targets().iter().find(|x| x.id == t)
                {
                    out.push((
                        fill(tw(W::AlignFromFirst), &[&target.name]),
                        FrameChoice::Target(t),
                    ));
                    if let Some(f) = target.frame
                        && let Some(o) = state.station.object(f)
                    {
                        out.push((
                            fill(tw(W::AlignFromWobj), &[&o.name]),
                            FrameChoice::Object(f),
                        ));
                    }
                }
                for t in state.path_targets(i) {
                    if Some(t) != first {
                        out.push((
                            state.frame_label(FrameChoice::Target(t)),
                            FrameChoice::Target(t),
                        ));
                    }
                }
            }
            AlignSubject::Routine(r) => {
                let Some(cell) = state.cell.as_ref() else {
                    return out;
                };
                let targets: Vec<usize> = cell
                    .routine_targets(r)
                    .into_iter()
                    .filter(|t| {
                        cell.build
                            .targets
                            .get(*t)
                            .is_some_and(|x| x.world.is_some())
                    })
                    .collect();
                if let Some(&first) = targets.first()
                    && let Some(t) = cell.build.targets.get(first)
                {
                    out.push((
                        fill(tw(W::AlignFromFirst), &[&t.name]),
                        FrameChoice::CellTarget(first),
                    ));
                    if let FrameRef::Frame(fi) = t.frame
                        && let Some(f) = cell.build.frames.get(fi)
                    {
                        out.push((
                            fill(tw(W::AlignFromWobj), &[&f.name]),
                            FrameChoice::CellFrame(fi),
                        ));
                    }
                }
                for &t in targets.iter().skip(1) {
                    out.push((
                        state.frame_label(FrameChoice::CellTarget(t)),
                        FrameChoice::CellTarget(t),
                    ));
                }
            }
            AlignSubject::Selection => {
                // Each selected thing's own frame, the first one first.
                for item in self.move_items().into_iter().take(200) {
                    let f = item_frame(item);
                    if state.frame_pose(f).is_some() {
                        out.push((state.frame_label(f), f));
                    }
                }
            }
        }
        out
    }

    /// The axes of what moves: the part's; a path's work object's (the
    /// world's without one).
    fn subject_axes(&self, subject: AlignSubject) -> DQuat {
        let state = &self.automation.state;
        let frame = match subject {
            AlignSubject::Object(id) => {
                return state
                    .station
                    .world_pose(id)
                    .map_or(DQuat::IDENTITY, |p| p.rotation);
            }
            AlignSubject::Path(i) => state
                .program
                .paths
                .get(i)
                .and_then(|p| p.rows.first())
                .and_then(|r| state.station.targets().iter().find(|t| t.id == r.target))
                .and_then(|t| t.frame)
                .map(FrameChoice::Object),
            AlignSubject::Routine(r) => state.cell.as_ref().and_then(|cell| {
                let first = *cell.routine_targets(r).first()?;
                match cell.build.targets.get(first)?.frame {
                    FrameRef::Frame(fi) => Some(FrameChoice::CellFrame(fi)),
                    _ => None,
                }
            }),
            AlignSubject::Selection => self.move_items().first().map(|i| item_frame(*i)),
        };
        frame
            .and_then(|f| state.frame_pose(f))
            .map_or(DQuat::IDENTITY, |p| p.rotation)
    }

    /// The Move window's Align tab.
    #[allow(clippy::too_many_lines)]
    pub(super) fn align_body(&mut self, ui: &mut egui::Ui) {
        // Nothing was aligned yet: what is selected now, once there is one.
        if self.align.is_none()
            && let Some(s) = self.default_align_subject()
        {
            self.open_align(Some(s));
        }
        let Some(mut a) = self.align.take() else {
            ui.colored_label(ui.visuals().warn_fg_color, tw(W::AlignNoSubject));
            return;
        };
        let subjects = self.subject_options();
        let froms = self.carried_frames(a.subject);
        let state = &self.automation.state;
        let tos: Vec<(String, FrameChoice)> = state
            .frame_choices()
            .into_iter()
            .map(|f| (state.frame_label(f), f))
            .collect();
        let from_shown = froms
            .iter()
            .find(|(_, f)| *f == a.from)
            .map_or_else(|| state.frame_label(a.from), |(l, _)| l.clone());
        let to_shown = state.frame_label(a.to);
        let preview = state
            .frame_pose(a.from)
            .zip(state.frame_pose(a.to))
            .map(|(f, t)| (f, align::alignment(f, t, &a.options)));
        let mut apply = false;
        let mut new_subject = None;
        ui.label(egui::RichText::new(tw(W::AlignHint)).small().weak());
        ui.add_space(4.0);
        egui::Grid::new("align_grid")
            .num_columns(2)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                ui.label(tw(W::AlignSubjectLabel));
                let shown = subjects
                    .iter()
                    .find(|(_, s)| *s == a.subject)
                    .map_or_else(|| "?".to_owned(), |(l, _)| l.clone());
                egui::ComboBox::from_id_salt("align_subject")
                    .selected_text(shown)
                    .width(260.0)
                    .show_ui(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(320.0)
                            .show(ui, |ui| {
                                for (label, s) in &subjects {
                                    if ui.selectable_label(a.subject == *s, label).clicked() {
                                        new_subject = Some(*s);
                                    }
                                }
                            });
                    });
                ui.end_row();

                ui.label(tw(W::AlignFromLabel));
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("align_from")
                        .selected_text(from_shown)
                        .width(200.0)
                        .show_ui(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .max_height(320.0)
                                .show(ui, |ui| {
                                    for (label, f) in &froms {
                                        if ui.selectable_label(a.from == *f, label).clicked() {
                                            a.from = *f;
                                        }
                                    }
                                });
                        });
                    if ui
                        .selectable_label(a.pick == AlignPick::From, tw(W::AlignPickBtn))
                        .on_hover_text(tw(W::AlignPickFromTip))
                        .clicked()
                    {
                        a.pick = if a.pick == AlignPick::From {
                            AlignPick::Off
                        } else {
                            AlignPick::From
                        };
                    }
                });
                ui.end_row();
                ui.label("");
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(tw(W::AlignAxes)).small());
                    egui::ComboBox::from_id_salt("align_from_axes")
                        .selected_text(a.from_axes.label())
                        .show_ui(ui, |ui| {
                            for x in [PickAxes::Subject, PickAxes::Surface, PickAxes::World] {
                                ui.selectable_value(&mut a.from_axes, x, x.label());
                            }
                        });
                });
                ui.end_row();

                ui.label(tw(W::AlignToLabel));
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("align_to")
                        .selected_text(to_shown)
                        .width(200.0)
                        .show_ui(ui, |ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut a.find)
                                    .hint_text(tw(W::AlignFind))
                                    .desired_width(220.0),
                            );
                            let needle = a.find.to_lowercase();
                            egui::ScrollArea::vertical()
                                .max_height(320.0)
                                .show(ui, |ui| {
                                    for (label, f) in &tos {
                                        if !needle.is_empty()
                                            && !label.to_lowercase().contains(&needle)
                                        {
                                            continue;
                                        }
                                        if ui.selectable_label(a.to == *f, label).clicked() {
                                            a.to = *f;
                                        }
                                    }
                                });
                        });
                    if ui
                        .selectable_label(a.pick == AlignPick::To, tw(W::AlignPickBtn))
                        .on_hover_text(tw(W::AlignPickToTip))
                        .clicked()
                    {
                        a.pick = if a.pick == AlignPick::To {
                            AlignPick::Off
                        } else {
                            AlignPick::To
                        };
                    }
                });
                ui.end_row();
                ui.label("");
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(tw(W::AlignAxes)).small());
                    egui::ComboBox::from_id_salt("align_to_axes")
                        .selected_text(a.to_axes.label())
                        .show_ui(ui, |ui| {
                            for x in [PickAxes::Surface, PickAxes::World] {
                                ui.selectable_value(&mut a.to_axes, x, x.label());
                            }
                        });
                });
                ui.end_row();
            });
        match a.pick {
            AlignPick::From => {
                ui.colored_label(ui.visuals().warn_fg_color, tw(W::PickingAlignFrom));
            }
            AlignPick::To => {
                ui.colored_label(ui.visuals().warn_fg_color, tw(W::PickingAlignTo));
            }
            AlignPick::Off => {}
        }
        ui.separator();
        let o = &mut a.options;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut o.position, tw(W::AlignPosition));
            ui.checkbox(&mut o.orientation, tw(W::AlignOrientation));
            ui.checkbox(&mut o.flip, tw(W::AlignFlip))
                .on_hover_text(tw(W::AlignFlipHint));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tw(W::AlignTurn));
            ui.add(
                crate::ui::kit::num(&mut o.turn_deg)
                    .speed(1.0)
                    .range(-360.0..=360.0)
                    .suffix(" °"),
            );
            for d in [0.0, 90.0, 180.0, -90.0] {
                if ui.small_button(format!("{d:.0}°")).clicked() {
                    o.turn_deg = d;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tw(W::AlignOffset));
            ui.add(
                crate::ui::kit::num(&mut o.offset_mm)
                    .speed(1.0)
                    .range(-100_000.0..=100_000.0)
                    .suffix(" mm"),
            );
        });
        ui.add_space(4.0);
        let asked = o.position || o.orientation;
        match preview {
            Some((f, d)) if asked => {
                let (mm, deg) = align::motion_size(f, d);
                ui.label(fill(
                    tw(W::AlignResult),
                    &[&format!("{mm:.2}"), &format!("{deg:.2}")],
                ));
            }
            Some(_) => {
                ui.colored_label(ui.visuals().warn_fg_color, tw(W::AlignNeither));
            }
            None => {
                ui.colored_label(ui.visuals().warn_fg_color, tw(W::AlignGone));
            }
        }
        if let Some(e) = &a.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        ui.add_space(4.0);
        if kit::primary(ui, tw(W::AlignApply), preview.is_some() && asked).clicked() {
            apply = true;
        }
        if preview.is_some() && asked {
            ui.label(
                egui::RichText::new(tw(W::MoveWinPreviewNote))
                    .small()
                    .weak(),
            );
        }
        if let Some(s) = new_subject
            && s != a.subject
        {
            a.subject = s;
            a.from = self.default_from(s);
            a.pick = AlignPick::Off;
            a.error = None;
        }
        if apply {
            self.align_apply(&mut a);
        }
        self.align = Some(a);
    }

    /// Apply: move the subject (one undo step).
    fn align_apply(&mut self, a: &mut AlignUi) {
        let name = self.subject_name(a.subject);
        let state = &mut self.automation.state;
        let (Some(from), Some(to)) = (state.frame_pose(a.from), state.frame_pose(a.to)) else {
            a.error = Some(tw(W::AlignGone).to_owned());
            return;
        };
        let d = align::alignment(from, to, &a.options);
        let (mm, deg) = align::motion_size(from, d);
        let done = match a.subject {
            AlignSubject::Object(id) => state.align_object_to(id, from, to, &a.options).map(|_| {
                fill(
                    tw(W::StatusAlignedObject),
                    &[&name, &format!("{mm:.2}"), &format!("{deg:.2}")],
                )
            }),
            AlignSubject::Path(i) => state.transform_path(i, d).map(|m| {
                let shared = if m.shared > 0 {
                    fill(tw(W::AlignShared), &[&m.shared])
                } else {
                    String::new()
                };
                fill(tw(W::StatusAlignedPath), &[&name, &m.targets, &shared])
            }),
            AlignSubject::Routine(r) => state
                .backup_transform_routine(r, d)
                .map(|n| fill(tw(W::StatusAlignedRoutine), &[&name, &n])),
            AlignSubject::Selection => {
                let items = self.move_items();
                self.automation
                    .state
                    .apply_move(&items, MoveChange::Motion(d), tw(W::MoveWinAligned))
                    .map(|n| fill(tw(W::StatusMoveWinApplied), &[&tw(W::MoveWinAligned), &n]))
            }
        };
        match done {
            Ok(status) => {
                self.status = status;
                a.error = None;
                // A picked point on what moved moves with it.
                if let FrameChoice::Picked(p) = a.from {
                    a.from = FrameChoice::Picked(d.compose(p));
                }
                if let Some(cell) = self.automation.state.cell.as_ref() {
                    self.cell_ui.after_edit(&cell.build);
                }
                self.after_change();
            }
            Err(e) => a.error = Some(e),
        }
    }

    /// The frame drawn nearest the pointer, within a few pixels: a target
    /// (the station's or the backup's) or a work object's origin (the
    /// station's or the backup's). Targets win over work objects.
    pub(super) fn frame_at(&self, pixel: DVec2, vp: DVec2) -> Option<FrameChoice> {
        const NEAR_PX: f64 = 10.0;
        let state = &self.automation.state;
        let cam = &state.camera;
        let mut best: Option<(f64, FrameChoice)> = None;
        let mut offer = |at: DVec3, f: FrameChoice, bias: f64| {
            if let Some(p) = cam.project(at, vp) {
                let d = p.distance(pixel) + bias;
                if d <= NEAR_PX && best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, f));
                }
            }
        };
        for t in state.station.targets() {
            if let Some(w) = state.station.target_world_pose(t.id) {
                offer(w.translation, FrameChoice::Target(t.id), 0.0);
            }
        }
        for o in state.station.objects() {
            if o.kind == station_model::scene::ObjectKind::WorkObject
                && let Some(w) = state.station.world_pose(o.id)
            {
                offer(w.translation, FrameChoice::Object(o.id), 2.0);
            }
        }
        if let Some(cell) = &state.cell {
            for (i, t) in cell.build.targets.iter().enumerate() {
                if let Some(w) = t.world {
                    offer(w.translation, FrameChoice::CellTarget(i), 0.0);
                }
            }
            for (i, f) in cell.build.frames.iter().enumerate() {
                offer(f.world.translation, FrameChoice::CellFrame(i), 2.0);
            }
        }
        // Measuring: the robot's TCP and base too.
        if self.measure.is_some() {
            for (f, bias) in [(FrameChoice::Tcp, 1.0), (FrameChoice::RobotBase, 3.0)] {
                if let Some(p) = state.frame_pose(f) {
                    offer(p.translation, f, bias);
                }
            }
        }
        best.map(|(_, f)| f)
    }

    /// A click in the 3D view while a frame is picked. True when it took
    /// the click.
    pub(super) fn align_click(&mut self, pixel: DVec2, vp: DVec2) -> bool {
        let Some((pick, subject)) = self.align.as_ref().map(|a| (a.pick, a.subject)) else {
            return false;
        };
        if pick == AlignPick::Off {
            return false;
        }
        // A target or a work object under the pointer: its exact frame
        // (before any surface behind it).
        if let Some(frame) = self.frame_at(pixel, vp) {
            let label = self.automation.state.frame_label(frame);
            if let Some(a) = self.align.as_mut() {
                if pick == AlignPick::From {
                    a.from = frame;
                } else {
                    a.to = frame;
                }
                a.pick = AlignPick::Off;
                a.error = None;
            }
            self.status = fill(tw(W::AlignPickedFrame), &[&label]);
            return true;
        }
        let own = self.subject_axes(subject);
        let state = &mut self.automation.state;
        let Some(hit) = state.hit_at(pixel, vp) else {
            self.status = tr(Text::StatusNoSurface).to_owned();
            return true;
        };
        let Some(snap) = state.snap_hit(&hit) else {
            self.status = tw(W::SnapNoRim).to_owned();
            return true;
        };
        let Some(a) = self.align.as_mut() else {
            return true;
        };
        let axes = if pick == AlignPick::From {
            a.from_axes
        } else {
            a.to_axes
        };
        let rotation = match axes {
            PickAxes::Subject => own,
            PickAxes::Surface => snap.pose.rotation,
            PickAxes::World => DQuat::IDENTITY,
        };
        let frame = FrameChoice::Picked(Pose {
            translation: snap.point,
            rotation,
        });
        if pick == AlignPick::From {
            a.from = frame;
        } else {
            a.to = frame;
        }
        a.pick = AlignPick::Off;
        a.error = None;
        let p = snap.point;
        self.status = fill(
            tw(W::AlignPicked),
            &[&format!("[{:.2}, {:.2}, {:.2}]", p.x, p.y, p.z)],
        );
        true
    }

    /// Verification screenshots (`--demo-menu align|alignpath`): the window
    /// open with its preview, nothing applied. The demo plate's far top
    /// corner onto Target_40, upright and turned 30°; or the first path's
    /// first target onto a point beside the plate, turned 90°.
    pub(super) fn demo_align(&mut self, path: bool) {
        if path {
            if self.automation.state.program.paths.is_empty() {
                return;
            }
            self.open_align(Some(AlignSubject::Path(0)));
            if let Some(a) = self.align.as_mut() {
                a.to = FrameChoice::Picked(Pose {
                    translation: DVec3::new(1330.0, 170.0, 730.0),
                    rotation: DQuat::from_rotation_x(std::f64::consts::PI),
                });
                a.options.turn_deg = 90.0;
            }
            return;
        }
        let state = &self.automation.state;
        let (Ok(plate), Some(target)) = (
            state.object_by_name("Plate"),
            state.target_by_name("Target_40"),
        ) else {
            return;
        };
        let corner = state.station.world_pose(plate).and_then(|w| {
            let b = state
                .station
                .object(plate)?
                .mesh
                .and_then(|m| state.station.mesh(m))?
                .bounds()?;
            Some(Pose {
                translation: w.transform_point(b.max.as_dvec3()),
                rotation: w.rotation,
            })
        });
        self.set_focus(super::Focus::Object(plate));
        self.open_align(Some(AlignSubject::Object(plate)));
        if let Some(a) = self.align.as_mut() {
            if let Some(c) = corner {
                a.from = FrameChoice::Picked(c);
            }
            a.to = FrameChoice::Target(target);
            a.options.flip = true;
            a.options.turn_deg = 30.0;
        }
    }

    /// The two frames and where what moves lands, in the 3D view.
    pub(super) fn align_overlay(&self, ui: &egui::Ui, rect: egui::Rect, vp: DVec2) {
        let Some(a) = &self.align else { return };
        let state = &self.automation.state;
        let camera = &state.camera;
        let painter = ui.painter_at(rect);
        let from = state.frame_pose(a.from);
        let to = state.frame_pose(a.to);
        if let Some(t) = to {
            let dest = align::destination(t, &a.options);
            draw_frame(
                &painter,
                camera,
                vp,
                rect,
                dest,
                46.0,
                Some(tw(W::AlignToTag)),
            );
        }
        if let Some(f) = from {
            draw_frame(
                &painter,
                camera,
                vp,
                rect,
                f,
                46.0,
                Some(tw(W::AlignFromTag)),
            );
        }
        let (Some(f), Some(t)) = (from, to) else {
            return;
        };
        if !(a.options.position || a.options.orientation) {
            return;
        }
        let d = align::alignment(f, t, &a.options);
        let accent = ui.visuals().selection.bg_fill;
        let ghost = egui::Stroke::new(1.8, accent);
        let to_screen = |w: DVec3| screen(camera, vp, rect, w);
        // The carried point, from where it is to where it lands.
        if let (Some(sa), Some(sb)) = (
            to_screen(f.translation),
            to_screen(d.transform_point(f.translation)),
        ) && sa.distance(sb) > 4.0
        {
            painter.extend(egui::Shape::dashed_line(&[sa, sb], ghost, 6.0, 4.0));
        }
        // What moves, where it lands.
        let line = |pts: &[DVec3]| {
            let screen_pts: Vec<egui::Pos2> = pts
                .iter()
                .filter_map(|p| to_screen(d.transform_point(*p)))
                .collect();
            if screen_pts.len() >= 2 {
                painter.add(egui::Shape::line(screen_pts, ghost));
            }
        };
        match a.subject {
            AlignSubject::Object(id) => {
                let Some(obj) = state.station.object(id) else {
                    return;
                };
                let Some(world) = state.station.world_pose(id) else {
                    return;
                };
                let Some(bounds) = obj
                    .mesh
                    .and_then(|m| state.station.mesh(m))
                    .and_then(|m| m.bounds())
                else {
                    return;
                };
                let corners = bounds
                    .corners()
                    .map(|c| world.transform_point(c.as_dvec3()));
                for [i, j] in Aabb::EDGES {
                    line(&[corners[i], corners[j]]);
                }
            }
            AlignSubject::Path(i) => {
                let Some(path) = state.program.paths.get(i) else {
                    return;
                };
                let pts: Vec<DVec3> = path
                    .rows
                    .iter()
                    .filter_map(|r| state.station.target_world_pose(r.target))
                    .map(|p| p.translation)
                    .collect();
                line(&pts);
            }
            AlignSubject::Routine(r) => {
                let Some(cell) = state.cell.as_ref() else {
                    return;
                };
                let Some(routine) = cell.build.routines.get(r) else {
                    return;
                };
                let pts: Vec<DVec3> = cell
                    .build
                    .moves
                    .get(routine.moves.clone())
                    .unwrap_or(&[])
                    .iter()
                    .flat_map(|m| m.points.iter().copied())
                    .collect();
                line(&pts);
            }
            // The see-through copies show where each thing lands.
            AlignSubject::Selection => {}
        }
    }
}
