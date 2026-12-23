//! The Move window (Ctrl+M, Home ▸ Move, the right-click menus, the Move
//! button in Properties): one place to move and turn whatever is selected —
//! parts, work objects, targets, the targets of the selected moves, paths
//! and routines, in the station or an opened backup. It follows the
//! selection: select something else and the window works on that.
//!
//! - **Offset & position**: the frame values are given in (each item's
//!   work object, the world, each item's own axes, or any work object,
//!   part or target), the pose in that frame (one item), typed offsets
//!   along and about its axes, nudge buttons, and the tool-axis buttons
//!   for targets (flip Z, spin about Z, along tool Z).
//! - **Align to a frame**: carry a frame on it onto another frame.
//!
//! Nothing moves before Apply or a button: the 3D view shows see-through
//! copies where things go — of the typed values, of the pose being typed,
//! and of the button under the pointer. Every change is one undo step.

use super::cell::{PoseAction, PoseFields};
use super::kit;
use super::shell::fill;
use super::{Focus, OpenStationApp};
use crate::align::{FrameChoice, MoveChange, MoveItem, OffsetFrame};
use crate::i18n::{WorkText as W, tw};
use crate::look::Pen;
use crate::selection::SelKey;
use eframe::egui;
use glam::{DQuat, DVec3, EulerRot};
use station_model::scene::Pose;

/// The window's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum MoveTab {
    /// Offsets and the pose in a frame.
    #[default]
    Offset,
    /// Align to a frame.
    Align,
}

/// The frame values are given in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum RefChoice {
    /// The world.
    World,
    /// Each item's work object (a part's: what it hangs on; the world
    /// without one).
    WorkObject,
    /// Each item's own axes (a target's tool frame).
    Own,
    /// A frame in the scene: a work object, part, target, …
    Frame(FrameChoice),
}

/// The window's state.
#[derive(Debug, Clone)]
pub(super) struct MoveUi {
    pub tab: MoveTab,
    pub reference: RefChoice,
    /// Offset along X, Y, Z (mm).
    pub d: [f64; 3],
    /// Offset about X, Y, Z (degrees).
    pub r: [f64; 3],
    /// Step of the nudge buttons (mm, degrees).
    pub step: f64,
    pub step_deg: f64,
    /// Distance of the Along tool Z button (mm).
    pub tool_z: f64,
    fields: Option<PoseFields>,
    /// What the button under the pointer would do (shown in 3D).
    pub hover: Option<MoveChange>,
    /// The pose being typed for one item (world), shown in 3D.
    pub typed_place: Option<Pose>,
}

impl Default for MoveUi {
    fn default() -> Self {
        Self {
            tab: MoveTab::Offset,
            reference: RefChoice::WorkObject,
            d: [0.0; 3],
            r: [0.0; 3],
            step: 10.0,
            step_deg: 15.0,
            tool_z: -10.0,
            fields: None,
            hover: None,
            typed_place: None,
        }
    }
}

/// A rotation from angles about X, Y and Z (degrees), applied Z, then Y,
/// then X (as the pose fields show orientations).
pub(super) fn turn_of(r: [f64; 3]) -> DQuat {
    crate::align::turn_xyz(r)
}

/// A change in each item's own axes.
fn own(d: DVec3, turn: DQuat) -> MoveChange {
    MoveChange::Offset {
        frame: OffsetFrame::Own,
        d,
        turn,
    }
}

impl OpenStationApp {
    /// Open the Move window (or bring it to the Offset tab).
    pub(super) fn open_move_window(&mut self) {
        self.open_move_tab(MoveTab::Offset);
    }

    /// Open the Move window on a tab.
    pub(super) fn open_move_tab(&mut self, tab: MoveTab) {
        let mw = self.movewin.get_or_insert_with(MoveUi::default);
        mw.tab = tab;
        if tab == MoveTab::Align {
            self.ensure_align();
        } else {
            self.align = None;
            self.snap_preview = None;
        }
        self.status = if self.move_items().is_empty() && tab == MoveTab::Offset {
            tw(W::MoveWinNothing).to_owned()
        } else {
            tw(W::MoveWinOpened).to_owned()
        };
    }

    /// What the window moves now: the selection — a part or work object,
    /// targets, the targets of the selected moves, paths and routines.
    pub(super) fn move_items(&self) -> Vec<MoveItem> {
        let state = &self.automation.state;
        let movable = |id| {
            state
                .station
                .object(id)
                .is_some_and(|o| crate::align::movable_kind(o.kind))
        };
        match self.focus {
            Focus::Object(id) if movable(id) => vec![MoveItem::Object(id)],
            Focus::Object(_) | Focus::None => Vec::new(),
            Focus::Target(id) => vec![MoveItem::Target(id)],
            Focus::Cell => {
                if let Some(t) = self.cell_ui.selected_target() {
                    vec![MoveItem::CellTarget(t)]
                } else if let (Some(r), Some(cell)) =
                    (self.cell_ui.selected_routine_index(), state.cell.as_ref())
                {
                    cell.routine_targets(r)
                        .into_iter()
                        .map(MoveItem::CellTarget)
                        .collect()
                } else {
                    Vec::new()
                }
            }
            Focus::Multi => {
                let sel = &state.selection;
                let mut out: Vec<MoveItem> = sel
                    .objects
                    .iter()
                    .copied()
                    .filter(|id| movable(*id))
                    .map(MoveItem::Object)
                    .collect();
                let mut targets = sel.station_targets(state);
                for &p in &sel.paths {
                    for t in state.path_targets(p) {
                        if !targets.contains(&t) {
                            targets.push(t);
                        }
                    }
                }
                out.extend(targets.into_iter().map(MoveItem::Target));
                let mut cell_targets = sel.backup_targets(state);
                if let Some(cell) = state.cell.as_ref() {
                    for &r in &sel.cell_routines {
                        for t in cell.routine_targets(r) {
                            if !cell_targets.contains(&t) {
                                cell_targets.push(t);
                            }
                        }
                    }
                }
                out.extend(cell_targets.into_iter().map(MoveItem::CellTarget));
                out
            }
        }
    }

    /// What an item is called.
    fn item_name(&self, item: MoveItem) -> String {
        self.automation.state.frame_label(item_frame(item))
    }

    /// The reference frame's name in the list.
    fn ref_label(&self, r: RefChoice) -> String {
        match r {
            RefChoice::World => tw(W::FrameWorld).to_owned(),
            RefChoice::WorkObject => tw(W::RefWorkObject).to_owned(),
            RefChoice::Own => tw(W::RefOwn).to_owned(),
            RefChoice::Frame(f) => self.automation.state.frame_label(f),
        }
    }

    /// The reference frame's world pose for an item (its world pose and its
    /// work object's).
    fn ref_pose(&self, r: RefChoice, world: Pose, wobj: Pose) -> Option<Pose> {
        match r {
            RefChoice::World => Some(Pose::IDENTITY),
            RefChoice::WorkObject => Some(wobj),
            RefChoice::Own => Some(world),
            RefChoice::Frame(f) => self.automation.state.frame_pose(f),
        }
    }

    /// The axes offsets are given in.
    fn offset_frame(&self, r: RefChoice) -> Option<OffsetFrame> {
        Some(match r {
            RefChoice::World => OffsetFrame::Fixed(Pose::IDENTITY),
            RefChoice::WorkObject => OffsetFrame::WorkObject,
            RefChoice::Own => OffsetFrame::Own,
            RefChoice::Frame(f) => OffsetFrame::Fixed(self.automation.state.frame_pose(f)?),
        })
    }

    /// The typed offset, when there is one.
    fn typed_offset(&self, mw: &MoveUi) -> Option<MoveChange> {
        let some = mw.d.iter().chain(&mw.r).any(|v| v.abs() > 1e-12);
        some.then(|| {
            self.offset_frame(mw.reference)
                .map(|frame| MoveChange::Offset {
                    frame,
                    d: DVec3::from_array(mw.d),
                    turn: turn_of(mw.r),
                })
        })
        .flatten()
    }

    /// Where things would go if the window were applied now: the button
    /// under the pointer, else the pose being typed, else the typed offset
    /// (Offset tab), or the alignment (Align tab). `(item, now, after)`.
    pub(super) fn move_preview(&self) -> Vec<(MoveItem, Pose, Pose)> {
        let Some(mw) = &self.movewin else {
            return Vec::new();
        };
        let state = &self.automation.state;
        match mw.tab {
            MoveTab::Offset => {
                let change = mw
                    .hover
                    .or(mw.typed_place.map(MoveChange::Place))
                    .or_else(|| self.typed_offset(mw));
                match change {
                    Some(c) => state.plan_move(&self.move_items(), c),
                    None => Vec::new(),
                }
            }
            MoveTab::Align => self.align_preview(),
        }
    }

    /// The command of the engine that makes this change, when everything
    /// in it has a name (a picked point has none).
    fn move_call(&self, items: &[MoveItem], change: MoveChange) -> Option<crate::api::Call> {
        let state = &self.automation.state;
        let mut targets: Vec<String> = Vec::new();
        let mut objects: Vec<String> = Vec::new();
        for item in items {
            match *item {
                MoveItem::Object(id) => {
                    let n = state.station.object(id)?.name.clone();
                    // A name two objects share does not say which.
                    state.object_by_name(&n).ok()?;
                    objects.push(n);
                }
                MoveItem::Target(id) => {
                    targets.push(
                        state
                            .station
                            .targets()
                            .iter()
                            .find(|t| t.id == id)?
                            .name
                            .clone(),
                    );
                }
                MoveItem::CellTarget(i) => {
                    targets.push(state.cell.as_ref()?.build.targets.get(i)?.name.clone());
                }
            }
        }
        let frame_name = |f: FrameChoice| -> Option<String> {
            Some(match f {
                FrameChoice::World => "world".to_owned(),
                FrameChoice::Object(id) => state.station.object(id)?.name.clone(),
                FrameChoice::Target(id) => state
                    .station
                    .targets()
                    .iter()
                    .find(|t| t.id == id)?
                    .name
                    .clone(),
                FrameChoice::CellTarget(i) => {
                    state.cell.as_ref()?.build.targets.get(i)?.name.clone()
                }
                FrameChoice::CellFrame(i) => state.cell.as_ref()?.build.frames.get(i)?.name.clone(),
                FrameChoice::Picked(_) | FrameChoice::RobotBase | FrameChoice::Tcp => {
                    return None;
                }
            })
        };
        let v = |d: DVec3| format!("{},{},{}", d.x, d.y, d.z);
        let angles = |q: DQuat| {
            let (z, y, x) = q.to_euler(EulerRot::ZYX);
            DVec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees())
        };
        let with_items = |c: crate::api::Call| {
            let c = if targets.is_empty() {
                c
            } else {
                c.with("targets", targets.join(","))
            };
            if objects.is_empty() {
                c
            } else {
                c.with("objects", objects.join(","))
            }
        };
        match change {
            MoveChange::Offset { frame, d, turn } => {
                let mw = self.movewin.as_ref()?;
                let name = match (frame, mw.reference) {
                    (OffsetFrame::Own, _) => "own".to_owned(),
                    (OffsetFrame::WorkObject, _) => "wobj".to_owned(),
                    (OffsetFrame::Fixed(_), RefChoice::World) => "world".to_owned(),
                    (OffsetFrame::Fixed(_), RefChoice::Frame(f)) => frame_name(f)?,
                    (OffsetFrame::Fixed(_), _) => return None,
                };
                let mut c = with_items(crate::api::Call::new("move")).with("frame", name);
                if d != DVec3::ZERO {
                    c = c.with("d", v(d));
                }
                if turn.angle_between(DQuat::IDENTITY) > 1e-12 {
                    c = c.with("r", v(angles(turn)));
                }
                Some(c)
            }
            MoveChange::Place(world) => Some(
                with_items(crate::api::Call::new("place"))
                    .with("frame", "world")
                    .with("at", v(world.translation))
                    .with("r", v(angles(world.rotation))),
            ),
            MoveChange::Motion(_) => None,
        }
    }

    /// Move the items (one undo step) and say what happened.
    fn apply_move_change(&mut self, change: MoveChange, what: &str) {
        let items = self.move_items();
        // As a command of the engine when it can be named (shown in the
        // Command line; a backup's in the background).
        if let Some(call) = self.move_call(&items, change) {
            let _ = self.run_call_maybe_background(&call);
            if let Some(mw) = self.movewin.as_mut() {
                mw.fields = None;
                mw.typed_place = None;
            }
            self.after_change();
            return;
        }
        let n_items = items.len();
        match self.automation.state.apply_move(&items, change, what) {
            Ok(n) => {
                self.status = fill(tw(W::StatusMoveWinApplied), &[&what, &n]);
                if n < n_items && n_items > 1 {
                    self.status
                        .push_str(&fill(tw(W::MoveWinSkipped), &[&(n_items - n)]));
                }
            }
            Err(e) => self.status = e,
        }
        if let Some(cell) = self.automation.state.cell.as_ref() {
            self.cell_ui.after_edit(&cell.build);
        }
        if let Some(mw) = self.movewin.as_mut() {
            mw.fields = None;
            mw.typed_place = None;
        }
        self.after_change();
    }

    /// The window, while open.
    pub(super) fn move_window(&mut self, ctx: &egui::Context) {
        let Some(mut mw) = self.movewin.take() else {
            return;
        };
        // The 3D view drew last frame's preview: draw again when it changes.
        let shown = (mw.hover, mw.typed_place);
        mw.hover = None;
        let items = self.move_items();
        let summary = match items.as_slice() {
            [one] => self.item_name(*one),
            [] => String::new(),
            many => fill(tw(W::MoveWinItems), &[&many.len()]),
        };
        let mut open = true;
        let mut tab = mw.tab;
        egui::Window::new(tw(W::MoveWinTitle))
            .open(&mut open)
            .collapsible(true)
            .resizable(false)
            .default_width(400.0)
            // Over the right-hand panel, not the 3D view: the see-through
            // preview stays in sight (the window can be dragged anywhere).
            .default_pos(ctx.content_rect().right_top() + egui::vec2(-540.0, 165.0))
            .show(ctx, |ui| {
                kit::segmented(
                    ui,
                    &mut tab,
                    &[
                        (MoveTab::Offset, tw(W::MoveTabOffset)),
                        (MoveTab::Align, tw(W::MoveTabAlign)),
                    ],
                );
                ui.add_space(4.0);
                if tab != mw.tab {
                    mw.tab = tab;
                    if tab == MoveTab::Align {
                        self.ensure_align();
                    } else {
                        self.align = None;
                        self.snap_preview = None;
                    }
                }
                match mw.tab {
                    MoveTab::Offset => {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(tw(W::AlignSubjectLabel)).weak());
                            if summary.is_empty() {
                                ui.colored_label(ui.visuals().warn_fg_color, tw(W::MoveWinNothing));
                            } else {
                                ui.label(egui::RichText::new(&summary).strong());
                            }
                        });
                        ui.label(egui::RichText::new(tw(W::MoveWinFollows)).small().weak());
                        if !items.is_empty() {
                            self.move_offset_body(ui, &mut mw, &items);
                        }
                    }
                    MoveTab::Align => self.align_body(ui),
                }
            });
        if (mw.hover, mw.typed_place) != shown {
            ctx.request_repaint();
        }
        if open {
            self.movewin = Some(mw);
        } else {
            self.align = None;
            self.snap_preview = None;
        }
    }

    /// The Offset & position tab.
    #[allow(clippy::too_many_lines)]
    fn move_offset_body(&mut self, ui: &mut egui::Ui, mw: &mut MoveUi, items: &[MoveItem]) {
        let state = &self.automation.state;
        let first = items
            .iter()
            .find_map(|i| state.move_item_poses(*i).map(|p| (*i, p)));
        let Some((first_item, (world, wobj))) = first else {
            ui.colored_label(ui.visuals().warn_fg_color, tw(W::CannotPlace));
            return;
        };
        let single = items.len() == 1;
        let any_target = items
            .iter()
            .any(|i| matches!(i, MoveItem::Target(_) | MoveItem::CellTarget(_)));
        let mut apply: Option<(MoveChange, String)> = None;
        let mut hover: Option<MoveChange> = None;
        // Relative to.
        let choices = state.frame_choices();
        let labels: Vec<(RefChoice, String)> =
            [RefChoice::WorkObject, RefChoice::World, RefChoice::Own]
                .into_iter()
                .chain(
                    choices
                        .into_iter()
                        .filter(|f| *f != FrameChoice::World && *f != item_frame(first_item))
                        .map(RefChoice::Frame),
                )
                .map(|r| (r, self.ref_label(r)))
                .collect();
        let current = self.ref_label(mw.reference);
        ui.horizontal(|ui| {
            ui.label(tw(W::OffsetRelativeTo));
            egui::ComboBox::from_id_salt("move_ref")
                .selected_text(current)
                .width(220.0)
                .show_ui(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(320.0)
                        .show(ui, |ui| {
                            for (k, (r, label)) in labels.iter().enumerate() {
                                if k == 3 {
                                    ui.separator();
                                }
                                if ui.selectable_label(mw.reference == *r, label).clicked() {
                                    mw.reference = *r;
                                    mw.fields = None;
                                }
                            }
                        });
                });
        });
        // The pose in that frame (one item; in its own axes it is zero).
        mw.typed_place = None;
        let frame_now = self.ref_pose(mw.reference, world, wobj);
        if single
            && mw.reference != RefChoice::Own
            && let Some(frame) = frame_now
        {
            let rel = crate::align::relative_to(frame, world);
            let key = (
                usize::try_from(super::pose_key(rel)).unwrap_or(0),
                super::pose_key(frame),
                true,
            );
            if mw.fields.as_ref().is_none_or(|f| f.key != key) {
                mw.fields = Some(PoseFields::load(key, rel));
            }
            if let Some(fields) = &mut mw.fields {
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new(fill(
                        tw(W::MoveWinPoseIn),
                        &[&self.ref_label(mw.reference)],
                    ))
                    .strong(),
                );
                match fields.show(ui, "move_pose") {
                    PoseAction::Apply => {
                        apply = Some((
                            MoveChange::Place(frame.compose(fields.pose())),
                            tw(W::MoveWinPlaced).to_owned(),
                        ));
                    }
                    PoseAction::Reset => *fields = PoseFields::load(key, rel),
                    PoseAction::None => {}
                }
                if fields.changed() {
                    mw.typed_place = Some(frame.compose(fields.pose()));
                }
            }
        } else if !single {
            ui.label(
                egui::RichText::new(fill(tw(W::MoveWinSeveral), &[&items.len()]))
                    .small()
                    .weak(),
            );
        }
        // Typed offsets.
        ui.add_space(4.0);
        ui.label(egui::RichText::new(tw(W::OffsetBy)).strong());
        egui::Grid::new("move_offset_grid")
            .num_columns(4)
            .spacing([6.0, 4.0])
            .show(ui, |ui| {
                for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
                    ui.label(*axis);
                    ui.add(
                        crate::ui::kit::num(&mut mw.d[i])
                            .speed(0.5)
                            .max_decimals(3)
                            .suffix(" mm"),
                    );
                    ui.label(format!("R{}", axis.to_lowercase()));
                    ui.add(
                        crate::ui::kit::num(&mut mw.r[i])
                            .speed(0.5)
                            .max_decimals(3)
                            .suffix(" °"),
                    );
                    ui.end_row();
                }
            });
        let typed = self.typed_offset(mw);
        ui.horizontal_wrapped(|ui| {
            if kit::primary(ui, tw(W::OffsetApply), typed.is_some()).clicked()
                && let Some(c) = typed
            {
                apply = Some((c, tw(W::MoveWinOffset).to_owned()));
            }
            let neg = |v: [f64; 3]| [-v[0], -v[1], -v[2]];
            let opposite = self
                .offset_frame(mw.reference)
                .map(|frame| MoveChange::Offset {
                    frame,
                    d: DVec3::from_array(neg(mw.d)),
                    turn: turn_of(neg(mw.r)),
                });
            let resp = ui
                .add_enabled(typed.is_some(), egui::Button::new(tw(W::OffsetOpposite)))
                .on_hover_text(tw(W::OffsetOppositeTip));
            if resp.hovered() && typed.is_some() {
                hover = opposite;
            }
            if resp.clicked()
                && let Some(c) = opposite
            {
                apply = Some((c, tw(W::MoveWinOffset).to_owned()));
            }
            if ui.small_button(tw(W::OffsetClear)).clicked() {
                mw.d = [0.0; 3];
                mw.r = [0.0; 3];
            }
        });
        if typed.is_some() {
            ui.label(
                egui::RichText::new(tw(W::MoveWinPreviewNote))
                    .small()
                    .weak(),
            );
        }
        // Nudges: the button under the pointer shows where it goes. One
        // grid, so the two rows line up and never wrap.
        ui.add_space(4.0);
        let frame = self.offset_frame(mw.reference);
        let sign_word = |sign: f64| if sign < 0.0 { "−" } else { "+" };
        egui::Grid::new("move_nudges")
            .num_columns(8)
            .spacing([4.0, 4.0])
            .show(ui, |ui| {
                ui.label(tw(W::OffsetStep));
                ui.add(
                    crate::ui::kit::num(&mut mw.step)
                        .range(0.01..=1000.0)
                        .speed(0.1)
                        .max_decimals(2)
                        .suffix(" mm"),
                );
                for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
                    for sign in [-1.0, 1.0] {
                        let mut d = DVec3::ZERO;
                        d[i] = sign * mw.step;
                        let change = frame.map(|frame| MoveChange::Offset {
                            frame,
                            d,
                            turn: DQuat::IDENTITY,
                        });
                        let r = ui.small_button(format!("{}{axis}", sign_word(sign)));
                        if r.hovered() {
                            hover = change;
                        }
                        if r.clicked()
                            && let Some(c) = change
                        {
                            apply = Some((c, tw(W::MoveWinNudged).to_owned()));
                        }
                    }
                }
                ui.end_row();
                ui.label(tw(W::MoveWinTurnStep));
                ui.add(
                    crate::ui::kit::num(&mut mw.step_deg)
                        .range(0.01..=180.0)
                        .speed(0.5)
                        .max_decimals(2)
                        .suffix(" °"),
                );
                for (i, axis) in ["x", "y", "z"].iter().enumerate() {
                    for sign in [-1.0, 1.0] {
                        let mut r = [0.0; 3];
                        r[i] = sign * mw.step_deg;
                        let change = frame.map(|frame| MoveChange::Offset {
                            frame,
                            d: DVec3::ZERO,
                            turn: turn_of(r),
                        });
                        let resp = ui.small_button(format!("{}R{axis}", sign_word(sign)));
                        if resp.hovered() {
                            hover = change;
                        }
                        if resp.clicked()
                            && let Some(c) = change
                        {
                            apply = Some((c, tw(W::MoveWinTurned).to_owned()));
                        }
                    }
                }
                ui.end_row();
            });
        // Targets: their tool axis.
        if any_target {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(tw(W::TargetToolsTitle)).strong());
            ui.horizontal_wrapped(|ui| {
                let mut button = |ui: &mut egui::Ui, label: String, tip: &str, c: MoveChange| {
                    let r = ui.button(label).on_hover_text(tip);
                    if r.hovered() {
                        hover = Some(c);
                    }
                    if r.clicked() {
                        apply = Some((c, tw(W::MoveWinToolAxis).to_owned()));
                    }
                };
                button(
                    ui,
                    tw(W::BtnFlipZ).to_owned(),
                    tw(W::BtnFlipZTip),
                    own(DVec3::ZERO, DQuat::from_rotation_x(std::f64::consts::PI)),
                );
                for deg in [-90.0_f64, -45.0, -15.0, 15.0, 45.0, 90.0] {
                    button(
                        ui,
                        format!("Z {deg:+.0}°"),
                        tw(W::BtnSpinZTip),
                        own(DVec3::ZERO, DQuat::from_rotation_z(deg.to_radians())),
                    );
                }
            });
            ui.horizontal(|ui| {
                ui.add(
                    crate::ui::kit::num(&mut mw.tool_z)
                        .speed(0.5)
                        .max_decimals(2)
                        .suffix(" mm"),
                );
                let c = own(DVec3::new(0.0, 0.0, mw.tool_z), DQuat::IDENTITY);
                let r = ui
                    .add_enabled(
                        mw.tool_z.abs() > 1e-9,
                        egui::Button::new(tw(W::BtnToolZShift)),
                    )
                    .on_hover_text(tw(W::BtnToolZShiftTip));
                if r.hovered() {
                    hover = Some(c);
                }
                if r.clicked() {
                    apply = Some((c, tw(W::MoveWinToolAxis).to_owned()));
                }
            });
        }
        mw.hover = hover;
        if let Some((change, what)) = apply {
            mw.hover = None;
            mw.fields = None;
            mw.typed_place = None;
            self.apply_move_change(change, &what);
        }
    }
}

impl OpenStationApp {
    /// Verification screenshots (`--demo-menu movewin|confghost|treeshift`):
    /// the demo plate and two targets selected with the Move window open
    /// and an offset typed (its see-through preview, nothing applied); the
    /// robot see-through in another configuration at a target; a Shift
    /// range of moves in the tree with their properties.
    pub(super) fn demo_move_scene(&mut self, which: &str) {
        let state = &self.automation.state;
        let (Ok(plate), Some(t10), Some(t20)) = (
            state.object_by_name("Plate"),
            state.target_by_name("Target_10"),
            state.target_by_name("Target_20"),
        ) else {
            return;
        };
        match which {
            "movewin" => {
                let mut sel = crate::selection::SelectionSet::default();
                sel.objects.push(plate);
                sel.targets.extend([t10, t20]);
                self.automation.state.selection = sel;
                self.focus = Focus::Multi;
                self.open_move_window();
                if let Some(mw) = self.movewin.as_mut() {
                    mw.d = [0.0, 120.0, 60.0];
                    mw.r = [0.0, 0.0, 25.0];
                }
            }
            "confghost" => {
                // The robot at Target_10 as the program has it, and see-
                // through in another configuration that reaches it too.
                let _ = self.automation.state.move_robot_to_target(t10);
                let state = &self.automation.state;
                let Some(robot) = state.robot.as_ref() else {
                    return;
                };
                let now = kine::ik::conf_data(&robot.model, &robot.joints);
                let (Some(base), Some(tcp)) = (
                    state.station.world_pose(robot.base),
                    state.station.target_world_pose(t10),
                ) else {
                    return;
                };
                let flange = base.inverse().compose(robot.flange_for_target(tcp));
                let solutions = kine::ik::solve_flange(&robot.model, &flange)
                    .map(|s| s.solutions)
                    .unwrap_or_default();
                // The configuration that differs most from the robot's.
                let apart = |j: &[f64; 6]| -> f64 {
                    j.iter()
                        .zip(&robot.joints)
                        .map(|(a, b)| (a - b).abs())
                        .sum()
                };
                let other = solutions
                    .iter()
                    .filter(|x| Some(x.conf) != now)
                    .max_by(|a, b| apart(&a.joints).total_cmp(&apart(&b.joints)));
                self.demo_ghost = other.map(|s| s.joints);
                self.set_focus(Focus::Target(t10));
            }
            "treeshift" => {
                let n = self
                    .automation
                    .state
                    .program
                    .paths
                    .first()
                    .map_or(0, |p| p.rows.len());
                let order: Vec<SelKey> = (0..n).map(|k| SelKey::Move(0, k)).collect();
                let (sel, anchor) = crate::selection::tree_click(
                    &crate::selection::SelectionSet::default(),
                    &order,
                    None,
                    SelKey::Move(0, 0),
                    false,
                    false,
                );
                let (sel, anchor) = crate::selection::tree_click(
                    &sel,
                    &order,
                    Some(anchor),
                    SelKey::Move(0, n.min(4).saturating_sub(1)),
                    false,
                    true,
                );
                self.automation.state.selection = sel;
                self.tree_anchor = Some(anchor);
                self.focus = Focus::Multi;
                self.apply_selection_sync();
            }
            _ => {}
        }
    }
}

/// The Move / rotate button of the Properties panels. True when clicked.
pub(super) fn move_button(ui: &mut egui::Ui) -> bool {
    kit::primary(ui, tw(W::MoveWinOpen), true)
        .on_hover_text(tw(W::MoveWinOpenTip))
        .clicked()
}

impl OpenStationApp {
    /// The Move card of a Properties panel: the button that opens the Move
    /// window on what is selected (and Align to a frame beside it).
    pub(super) fn move_card(&mut self, ui: &mut egui::Ui) {
        // One thing: where it is, in its work object (read only; the Move
        // window edits it in any frame).
        if let [one] = self.move_items().as_slice()
            && let Some((world, wobj)) = self.automation.state.move_item_poses(*one)
        {
            let rel = crate::align::relative_to(wobj, world);
            let (z, y, x) = rel.rotation.to_euler(EulerRot::ZYX);
            // Two decimals, never "-0.00".
            let num = |v: f64| {
                let s = format!("{v:.2}");
                if s == "-0.00" { "0.00".to_owned() } else { s }
            };
            let t = rel.translation;
            ui.label(
                egui::RichText::new(fill(
                    tw(W::MoveCardPose),
                    &[
                        &num(t.x),
                        &num(t.y),
                        &num(t.z),
                        &num(x.to_degrees()),
                        &num(y.to_degrees()),
                        &num(z.to_degrees()),
                    ],
                ))
                .monospace()
                .small(),
            );
        }
        let mut open = None;
        ui.horizontal_wrapped(|ui| {
            if move_button(ui) {
                open = Some(MoveTab::Offset);
            }
            if ui
                .button(tw(W::MoveTabAlign))
                .on_hover_text(tw(W::AlignHint))
                .clicked()
            {
                open = Some(MoveTab::Align);
            }
        });
        if let Some(tab) = open {
            if tab == MoveTab::Align {
                // Align what is selected now, not what was aligned before.
                self.align = None;
            }
            self.open_move_tab(tab);
        }
    }
}

/// The see-through preview's colour: a light blue, apart from the orange
/// of the selection.
pub(super) fn ghost() -> [u8; 4] {
    crate::look::color(crate::look::Role::Preview)
}
/// The see-through copy of a part (alpha: transparent pass).
const GHOST_FILL: [f32; 4] = [0.30, 0.78, 1.0, 0.38];

/// Draw where things go: see-through copies of moved parts (and of what
/// hangs on them), triads of moved targets (and of the targets on a moved
/// work object), each tied by a line to where it is now.
pub(super) fn push_move_ghosts(
    state: &crate::state::AppState,
    ghosts: &[(MoveItem, Pose, Pose)],
    eye: DVec3,
    items: &mut Vec<crate::render::DrawItem>,
    lines: &mut Vec<crate::render::geometry::LineVertex>,
) {
    use crate::render::geometry;
    use station_model::scene::{DisplayMode, ObjectId};
    let f = |v: DVec3| glam::Vec3::new(v.x as f32, v.y as f32, v.z as f32);
    // Rigid motion of each moved object (its children follow it).
    let moved: Vec<(ObjectId, Pose)> = ghosts
        .iter()
        .filter_map(|(item, before, after)| match item {
            MoveItem::Object(id) => Some((*id, after.compose(before.inverse()))),
            _ => None,
        })
        .collect();
    let motion_of = |mut id: ObjectId| -> Option<Pose> {
        for _ in 0..64 {
            if let Some((_, d)) = moved.iter().find(|(m, _)| *m == id) {
                return Some(*d);
            }
            id = state.station.object(id)?.parent?;
        }
        None
    };
    if !moved.is_empty() {
        for obj in state.station.objects() {
            if !obj.display.visible {
                continue;
            }
            let (Some(d), Some(world)) = (motion_of(obj.id), state.station.world_pose(obj.id))
            else {
                continue;
            };
            let after = d.compose(world);
            if obj.kind == station_model::scene::ObjectKind::WorkObject {
                geometry::push_triad(lines, after, 150.0, Pen::Preview);
            }
            let Some(mesh_id) = obj.mesh else { continue };
            if let Some(bounds) = state.station.mesh(mesh_id).and_then(|m| m.bounds()) {
                geometry::push_aabb(lines, bounds, after, ghost(), Pen::Preview);
            }
            items.push(crate::render::DrawItem {
                mesh: mesh_id.0,
                model: glam::DMat4::from(after.to_affine())
                    .as_mat4()
                    .to_cols_array_2d(),
                color: GHOST_FILL,
                mode: DisplayMode::Shaded,
                depth: (after.translation - eye).length(),
                edges: None,
            });
        }
        // Targets on a moved work object (or part) go with it.
        for t in state.station.targets() {
            let (Some(d), Some(world)) = (
                t.frame.and_then(&motion_of),
                state.station.target_world_pose(t.id),
            ) else {
                continue;
            };
            let after = d.compose(world);
            geometry::push_triad(lines, after, 50.0, Pen::Preview);
            geometry::push_segment(
                lines,
                f(world.translation),
                f(after.translation),
                ghost(),
                Pen::Preview,
            );
        }
    }
    for (item, before, after) in ghosts {
        match item {
            MoveItem::Object(_) => {
                geometry::push_segment(
                    lines,
                    f(before.translation),
                    f(after.translation),
                    ghost(),
                    Pen::Preview,
                );
            }
            MoveItem::Target(_) | MoveItem::CellTarget(_) => {
                geometry::push_triad(lines, *after, 90.0, Pen::Preview);
                super::cell::push_cross(lines, after.translation, 22.0, ghost(), Pen::Preview);
                geometry::push_segment(
                    lines,
                    f(before.translation),
                    f(after.translation),
                    ghost(),
                    Pen::Preview,
                );
            }
        }
    }
}

/// The see-through preview robot's colour (a configuration before it is
/// shown or written).
const GHOST_ROBOT: [f32; 4] = [0.45, 0.95, 0.55, 0.33];

/// Draw the robot see-through with these axes (rad), where it stands now:
/// every link, the tool, and the TCP's frame.
pub(super) fn push_robot_ghost(
    state: &crate::state::AppState,
    joints: &[f64; 6],
    eye: DVec3,
    items: &mut Vec<crate::render::DrawItem>,
    lines: &mut Vec<crate::render::geometry::LineVertex>,
) {
    use crate::render::geometry;
    use station_model::scene::DisplayMode;
    let Some(robot) = &state.robot else { return };
    let Some(base) = state.station.world_pose(robot.base) else {
        return;
    };
    if joints.iter().any(|j| !j.is_finite()) {
        return;
    }
    let poses = kine::fk::link_transforms(&robot.model, joints);
    let mut draw = |mesh: station_model::scene::MeshId, world: Pose| {
        items.push(crate::render::DrawItem {
            mesh: mesh.0,
            model: glam::DMat4::from(world.to_affine())
                .as_mat4()
                .to_cols_array_2d(),
            color: GHOST_ROBOT,
            mode: DisplayMode::Shaded,
            depth: (world.translation - eye).length(),
            edges: None,
        });
    };
    let mut link6 = None;
    for (id, local) in robot.links.iter().zip(poses.iter().skip(1)) {
        let world = base.compose(*local);
        link6 = Some(world);
        if let Some(mesh) = state.station.object(*id).and_then(|o| o.mesh) {
            draw(mesh, world);
        }
    }
    if let (Some(tool), Some(l6)) = (
        robot.tool_object.and_then(|t| state.station.object(t)),
        link6,
    ) && let Some(mesh) = tool.mesh
    {
        draw(mesh, l6.compose(tool.local_pose));
    }
    let tcp = base
        .compose(kine::fk::flange_pose(&robot.model, joints))
        .compose(robot.tframe());
    geometry::push_triad(lines, tcp, 90.0, Pen::Preview);
}

/// The frame an item is (for its name and as an Align frame).
pub(super) fn item_frame(item: MoveItem) -> FrameChoice {
    match item {
        MoveItem::Object(id) => FrameChoice::Object(id),
        MoveItem::Target(id) => FrameChoice::Target(id),
        MoveItem::CellTarget(i) => FrameChoice::CellTarget(i),
    }
}
