//! The Geometry tab: basic shapes and work objects, and moving the
//! selected part by amounts, by alignment with another part, and point to
//! point (picked in the 3D view with the snap mode, optionally turning so
//! the two faces meet).

use super::shell::fill;
use super::{Focus, OpenStationApp};
use crate::i18n::{Text, WorkText as W, tr, tw};
use crate::modeling::{AxisAlign, Pivot};
use eframe::egui;
use glam::{DVec2, DVec3};
use station_model::scene::{ObjectId, ObjectKind, Pose};
use station_model::shapes::ShapeSpec;
use viewport::snap::SnapMode;

/// Which shape the Create section makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ShapeKind {
    Box,
    Cylinder,
    Cone,
    Sphere,
}

impl ShapeKind {
    const ALL: [Self; 4] = [Self::Box, Self::Cylinder, Self::Cone, Self::Sphere];

    fn label(self) -> &'static str {
        tw(match self {
            Self::Box => W::ShapeBox,
            Self::Cylinder => W::ShapeCylinder,
            Self::Cone => W::ShapeCone,
            Self::Sphere => W::ShapeSphere,
        })
    }
}

/// Where a point-to-point placement is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) enum PlacePick {
    /// Not placing.
    #[default]
    Off,
    /// Waiting for the point on the part.
    From,
    /// Waiting for where it goes.
    To {
        /// The point on the part (world).
        from: DVec3,
        /// Its face's normal (world).
        normal: DVec3,
    },
}

/// The Geometry tab's fields.
#[derive(Debug)]
pub(super) struct GeometryUi {
    shape: ShapeKind,
    size: DVec3,
    radius: f64,
    top_radius: f64,
    height: f64,
    kind: ObjectKind,
    at: DVec3,
    on_selected: bool,
    delta: DVec3,
    local: bool,
    axis: usize,
    angle: f64,
    pivot: Pivot,
    reference: Option<ObjectId>,
    /// The selection the reference was last chosen for.
    reference_for: Option<ObjectId>,
    axes: [AxisAlign; 3],
    /// Turn so the faces meet when placing point to point.
    pub mate: bool,
    /// Point-to-point placement in progress.
    pub place: PlacePick,
}

impl GeometryUi {
    /// Choose the shape the Create section makes (the ribbon's shape
    /// buttons).
    pub(super) fn set_shape(&mut self, shape: ShapeKind) {
        self.shape = shape;
    }
}

impl Default for GeometryUi {
    fn default() -> Self {
        Self {
            shape: ShapeKind::Box,
            size: DVec3::new(200.0, 150.0, 50.0),
            radius: 50.0,
            top_radius: 0.0,
            height: 100.0,
            kind: ObjectKind::Part,
            at: DVec3::new(1400.0, 0.0, 720.0),
            on_selected: true,
            delta: DVec3::new(0.0, 0.0, 10.0),
            local: false,
            axis: 2,
            angle: 90.0,
            pivot: Pivot::Centre,
            reference: None,
            reference_for: None,
            axes: [AxisAlign::Centre, AxisAlign::Centre, AxisAlign::After],
            mate: false,
            place: PlacePick::Off,
        }
    }
}

/// The highest part under id: its footprint holds the selection's
/// centre and its top is no higher than the selection's bottom (+1 mm).
fn reference_under(
    state: &crate::state::AppState,
    id: ObjectId,
    listed: &[(ObjectId, String, bool)],
) -> Option<ObjectId> {
    let (lo, hi) = state.exact_world_bounds(id)?;
    let c = (lo + hi) * 0.5;
    listed
        .iter()
        .filter(|o| o.2)
        .filter_map(|(o, _, _)| state.exact_world_bounds(*o).map(|b| (*o, b)))
        .filter(|(_, (blo, bhi))| {
            (blo.x..=bhi.x).contains(&c.x) && (blo.y..=bhi.y).contains(&c.y) && bhi.z <= lo.z + 1.0
        })
        .max_by(|a, b| (a.1).1.z.total_cmp(&(b.1).1.z))
        .map(|(o, _)| o)
}

fn align_label(a: AxisAlign, axis: usize) -> &'static str {
    tw(match (a, axis) {
        (AxisAlign::Keep, _) => W::AlignKeep,
        (AxisAlign::Min, _) => W::AlignMin,
        (AxisAlign::Centre, _) => W::AlignCentre,
        (AxisAlign::Max, _) => W::AlignMax,
        (AxisAlign::After, 2) => W::AlignOnTop,
        (AxisAlign::Before, 2) => W::AlignUnder,
        (AxisAlign::After, _) => W::AlignAfter,
        (AxisAlign::Before, _) => W::AlignBefore,
    })
}

fn kind_label(kind: ObjectKind) -> &'static str {
    tw(match kind {
        ObjectKind::Fixture => W::AsFixture,
        ObjectKind::Obstacle => W::AsObstacle,
        _ => W::AsPart,
    })
}

/// A drag value in mm.
fn mm(ui: &mut egui::Ui, v: &mut f64) -> egui::Response {
    ui.add(
        crate::ui::kit::num(v)
            .speed(1.0)
            .max_decimals(3)
            .suffix(" mm"),
    )
}

impl OpenStationApp {
    /// The Geometry tab.
    #[allow(clippy::too_many_lines)]
    pub(super) fn geometry_panel(&mut self, ui: &mut egui::Ui) {
        let focus = match self.focus {
            Focus::Object(id) if self.automation.state.station.object(id).is_some() => Some(id),
            _ => None,
        };
        let placeable = focus.is_some_and(|id| {
            self.automation.state.station.object(id).is_some_and(|o| {
                !matches!(
                    o.kind,
                    ObjectKind::Robot | ObjectKind::RobotLink | ObjectKind::Tool
                )
            })
        });

        // ---- Create ------------------------------------------------------
        let mut create = false;
        let mut create_wobj = false;
        egui::CollapsingHeader::new(tw(W::SectionCreate))
            .id_salt("geo_create")
            .default_open(true)
            .show(ui, |ui| {
                let g = &mut self.work.geometry;
                ui.horizontal_wrapped(|ui| {
                    for s in ShapeKind::ALL {
                        ui.selectable_value(&mut g.shape, s, s.label());
                    }
                });
                egui::Grid::new("geo_size")
                    .num_columns(2)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        match g.shape {
                            ShapeKind::Box => {
                                for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
                                    ui.label(fill(tw(W::SizeAlong), &[axis]));
                                    mm(ui, &mut g.size[i]);
                                    ui.end_row();
                                }
                            }
                            ShapeKind::Cylinder | ShapeKind::Sphere => {
                                ui.label(tw(W::Radius));
                                mm(ui, &mut g.radius);
                                ui.end_row();
                            }
                            ShapeKind::Cone => {
                                ui.label(tw(W::BottomRadius));
                                mm(ui, &mut g.radius);
                                ui.end_row();
                                ui.label(tw(W::TopRadius));
                                mm(ui, &mut g.top_radius);
                                ui.end_row();
                            }
                        }
                        if matches!(g.shape, ShapeKind::Cylinder | ShapeKind::Cone) {
                            ui.label(tw(W::Height));
                            mm(ui, &mut g.height);
                            ui.end_row();
                        }
                        ui.label(tw(W::CreateAs));
                        egui::ComboBox::from_id_salt("geo_kind")
                            .selected_text(kind_label(g.kind))
                            .show_ui(ui, |ui| {
                                for k in
                                    [ObjectKind::Part, ObjectKind::Fixture, ObjectKind::Obstacle]
                                {
                                    ui.selectable_value(&mut g.kind, k, kind_label(k));
                                }
                            });
                        ui.end_row();
                        ui.label(tw(W::CreateAt));
                        ui.horizontal(|ui| {
                            for i in 0..3 {
                                mm(ui, &mut g.at[i]);
                            }
                        });
                        ui.end_row();
                    });
                ui.add_enabled(
                    focus.is_some(),
                    egui::Checkbox::new(&mut g.on_selected, tw(W::OnSelected)),
                )
                .on_hover_text(tw(W::OnSelectedHint));
                ui.horizontal_wrapped(|ui| {
                    if ui.button(tw(W::CreateShape)).clicked() {
                        create = true;
                    }
                    if ui
                        .button(tw(W::CreateWobj))
                        .on_hover_text(tw(W::CreateWobjHint))
                        .clicked()
                    {
                        create_wobj = true;
                    }
                });
            });
        if create {
            self.create_shape(focus);
        }
        if create_wobj {
            let at = self.work.geometry.at;
            self.status = match self
                .automation
                .state
                .add_work_object(Pose::from_translation(at))
            {
                Ok((id, name)) => {
                    self.set_focus(Focus::Object(id));
                    fill(tw(W::StatusCreated), &[&name])
                }
                Err(e) => e,
            };
        }

        // ---- Move the selected part ------------------------------------------
        ui.add_space(4.0);
        let Some(id) = focus.filter(|_| placeable) else {
            ui.separator();
            ui.weak(tw(W::SelectToMove));
            return;
        };
        let name = self
            .automation
            .state
            .station
            .object(id)
            .map(|o| o.name.clone())
            .unwrap_or_default();
        ui.separator();
        ui.strong(fill(tw(W::MoveTitle), &[&name]));

        let mut do_move: Option<DVec3> = None;
        egui::CollapsingHeader::new(tw(W::SectionMoveBy))
            .id_salt("geo_move")
            .default_open(true)
            .show(ui, |ui| {
                let g = &mut self.work.geometry;
                ui.horizontal_wrapped(|ui| {
                    for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
                        ui.label(*axis);
                        mm(ui, &mut g.delta[i]);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.radio_value(&mut g.local, false, tw(W::WorldAxes));
                    ui.radio_value(&mut g.local, true, tw(W::OwnAxes));
                    if ui.button(tw(W::MoveButton)).clicked() {
                        do_move = Some(g.delta);
                    }
                    if ui
                        .button(tw(W::MoveBack))
                        .on_hover_text(tw(W::MoveBackHint))
                        .clicked()
                    {
                        do_move = Some(-g.delta);
                    }
                });
            });
        if let Some(d) = do_move {
            let local = self.work.geometry.local;
            self.status = if self.automation.state.move_object_by(id, d, local) {
                fill(
                    tw(W::StatusMoved),
                    &[&name, &format!("[{:.2}, {:.2}, {:.2}]", d.x, d.y, d.z)],
                )
            } else {
                tw(W::CannotPlace).to_owned()
            };
        }

        let mut do_turn: Option<f64> = None;
        egui::CollapsingHeader::new(tw(W::SectionRotateBy))
            .id_salt("geo_rotate")
            .default_open(true)
            .show(ui, |ui| {
                let g = &mut self.work.geometry;
                ui.horizontal_wrapped(|ui| {
                    ui.label(tw(W::About));
                    for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
                        ui.radio_value(&mut g.axis, i, *axis);
                    }
                    ui.add(
                        crate::ui::kit::num(&mut g.angle)
                            .speed(1.0)
                            .max_decimals(3)
                            .suffix("°"),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    ui.radio_value(&mut g.pivot, Pivot::Centre, tw(W::PivotCentre));
                    ui.radio_value(&mut g.pivot, Pivot::Origin, tw(W::PivotOrigin));
                    ui.checkbox(&mut g.local, tw(W::OwnAxes));
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.button(tw(W::RotateButton)).clicked() {
                        do_turn = Some(g.angle);
                    }
                    if ui.button(tw(W::RotateBack)).clicked() {
                        do_turn = Some(-g.angle);
                    }
                });
            });
        if let Some(deg) = do_turn {
            let g = &self.work.geometry;
            let mut axis = DVec3::ZERO;
            axis[g.axis] = 1.0;
            let (local, pivot) = (g.local, g.pivot);
            self.status = if self
                .automation
                .state
                .rotate_object_by(id, axis, deg, local, pivot)
            {
                fill(tw(W::StatusRotated), &[&name, &format!("{deg:.3}")])
            } else {
                tw(W::CannotPlace).to_owned()
            };
        }

        // Align with another part: parts first, the robot and tools last.
        let state = &self.automation.state;
        let mut listed: Vec<(ObjectId, String, bool)> = state
            .station
            .objects()
            .iter()
            .filter(|o| o.id != id && o.mesh.is_some() && o.kind != ObjectKind::RobotLink)
            .map(|o| {
                let part = !matches!(o.kind, ObjectKind::Robot | ObjectKind::Tool);
                (o.id, o.name.clone(), part)
            })
            .collect();
        listed.sort_by_key(|(_, _, part)| !*part);
        // A new selection gets a sensible reference: the part it stands on,
        // else the newest part.
        let g = &mut self.work.geometry;
        if g.reference_for != Some(id)
            || g.reference
                .is_none_or(|r| !listed.iter().any(|(o, _, _)| *o == r))
        {
            g.reference_for = Some(id);
            g.reference = reference_under(state, id, &listed)
                .or_else(|| listed.iter().rev().find(|o| o.2).map(|o| o.0))
                .or_else(|| listed.first().map(|o| o.0));
        }
        let others: Vec<(ObjectId, String)> = listed.into_iter().map(|(o, n, _)| (o, n)).collect();
        let mut do_align = false;
        egui::CollapsingHeader::new(tw(W::SectionAlign))
            .id_salt("geo_align")
            .default_open(true)
            .show(ui, |ui| {
                let g = &mut self.work.geometry;
                if others.is_empty() {
                    ui.weak(tw(W::AlignNothing));
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(tw(W::AlignWith));
                    let shown = g
                        .reference
                        .and_then(|r| others.iter().find(|(o, _)| *o == r))
                        .map_or_else(String::new, |(_, n)| n.clone());
                    egui::ComboBox::from_id_salt("geo_ref")
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            for (o, n) in &others {
                                ui.selectable_value(&mut g.reference, Some(*o), n);
                            }
                        });
                });
                egui::Grid::new("geo_axes")
                    .num_columns(2)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
                            ui.label(*axis);
                            egui::ComboBox::from_id_salt(("geo_axis", i))
                                .selected_text(align_label(g.axes[i], i))
                                .show_ui(ui, |ui| {
                                    for a in AxisAlign::ALL {
                                        ui.selectable_value(&mut g.axes[i], a, align_label(a, i));
                                    }
                                });
                            ui.end_row();
                        }
                    });
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .small_button(tw(W::PresetOnTop))
                        .on_hover_text(tw(W::PresetOnTopHint))
                        .clicked()
                    {
                        g.axes = [AxisAlign::Centre, AxisAlign::Centre, AxisAlign::After];
                        do_align = true;
                    }
                    if ui.small_button(tw(W::PresetCentre)).clicked() {
                        g.axes = [AxisAlign::Centre; 3];
                        do_align = true;
                    }
                    if ui.small_button(tw(W::PresetBeside)).clicked() {
                        g.axes = [AxisAlign::After, AxisAlign::Centre, AxisAlign::Min];
                        do_align = true;
                    }
                    if ui.button(tw(W::AlignButton)).clicked() {
                        do_align = true;
                    }
                });
            });
        if do_align && let Some(r) = self.work.geometry.reference {
            let axes = self.work.geometry.axes;
            self.status = match self.automation.state.align_object(id, r, axes) {
                Ok(d) => fill(
                    tw(W::StatusAligned),
                    &[&name, &format!("[{:.2}, {:.2}, {:.2}]", d.x, d.y, d.z)],
                ),
                Err(e) => e,
            };
        }

        // Point to point.
        let mut start = false;
        let mut cancel = false;
        // The snap mode is chosen through the engine (`snap.mode`), after
        // the section is drawn.
        let snap_now = self.automation.state.snap_mode;
        let mut snap_chosen = None;
        egui::CollapsingHeader::new(tw(W::SectionPlace))
            .id_salt("geo_place")
            .default_open(true)
            .show(ui, |ui| {
                ui.label(egui::RichText::new(tw(W::PlaceHint)).small().weak());
                let g = &mut self.work.geometry;
                ui.checkbox(&mut g.mate, tw(W::FaceToFace))
                    .on_hover_text(tw(W::FaceToFaceHint));
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr(Text::SnapLabel));
                    let mut snap = snap_now;
                    egui::ComboBox::from_id_salt("geo_snap")
                        .selected_text(Self::snap_label(snap))
                        .show_ui(ui, |ui| {
                            for mode in SnapMode::ALL {
                                ui.selectable_value(&mut snap, mode, Self::snap_label(mode));
                            }
                        });
                    if snap != snap_now {
                        snap_chosen = Some(snap);
                    }
                });
                match g.place {
                    PlacePick::Off => {
                        if ui.button(tw(W::PlaceStart)).clicked() {
                            start = true;
                        }
                    }
                    PlacePick::From => {
                        ui.colored_label(ui.visuals().warn_fg_color, tw(W::PlacePickFrom));
                        if ui.button(tw(W::Cancel)).clicked() {
                            cancel = true;
                        }
                    }
                    PlacePick::To { .. } => {
                        ui.colored_label(ui.visuals().warn_fg_color, tw(W::PlacePickTo));
                        if ui.button(tw(W::Cancel)).clicked() {
                            cancel = true;
                        }
                    }
                }
            });
        if let Some(mode) = snap_chosen {
            self.set_snap_mode(mode);
        }
        if start {
            self.work.geometry.place = PlacePick::From;
            self.status = tw(W::PlacePickFrom).to_owned();
        }
        if cancel {
            self.work.geometry.place = PlacePick::Off;
            self.status = tw(W::PlaceCancelled).to_owned();
        }
    }

    /// Create the shape the Create section describes.
    fn create_shape(&mut self, focus: Option<ObjectId>) {
        let g = &self.work.geometry;
        let spec = match g.shape {
            ShapeKind::Box => ShapeSpec::Box { size: g.size },
            ShapeKind::Cylinder => ShapeSpec::Cylinder {
                radius: g.radius,
                height: g.height,
            },
            ShapeKind::Cone => ShapeSpec::Cone {
                bottom_radius: g.radius,
                top_radius: g.top_radius,
                height: g.height,
            },
            ShapeKind::Sphere => ShapeSpec::Sphere { radius: g.radius },
        };
        let (kind, at, on) = (g.kind, g.at, g.on_selected);
        let state = &mut self.automation.state;
        match state.add_shape(&spec, kind, Pose::from_translation(at)) {
            Ok((id, name)) => {
                let mut status = fill(tw(W::StatusCreated), &[&name]);
                if on && let Some(base) = focus {
                    match state.align_object(
                        id,
                        base,
                        [AxisAlign::Centre, AxisAlign::Centre, AxisAlign::After],
                    ) {
                        Ok(_) => status = fill(tw(W::StatusCreatedOn), &[&name]),
                        Err(e) => status.push_str(&format!(" ({e})")),
                    }
                }
                self.set_focus(Focus::Object(id));
                self.status = status;
            }
            Err(e) => self.status = e,
        }
    }

    /// A viewport click while placing point to point: first the point on
    /// the selected part, then where it goes. `true` when the click was
    /// used.
    pub(super) fn place_click(&mut self, pixel: DVec2, vp: DVec2) -> bool {
        let place = self.work.geometry.place;
        if place == PlacePick::Off {
            return false;
        }
        let Focus::Object(id) = self.focus else {
            self.work.geometry.place = PlacePick::Off;
            return false;
        };
        let state = &mut self.automation.state;
        let Some(hit) = state.hit_at(pixel, vp) else {
            self.status = tr(Text::StatusNoSurface).to_owned();
            return true;
        };
        let point = state.snap_hit(&hit).map_or(hit.point, |s| s.point);
        match place {
            PlacePick::From => {
                if hit.object != id {
                    self.status = tw(W::PlaceOnSelected).to_owned();
                    return true;
                }
                self.work.geometry.place = PlacePick::To {
                    from: point,
                    normal: hit.normal,
                };
                self.status = tw(W::PlacePickTo).to_owned();
            }
            PlacePick::To { from, normal } => {
                if hit.object == id {
                    self.status = tw(W::PlaceNotOnItself).to_owned();
                    return true;
                }
                let mate = self.work.geometry.mate.then_some((normal, hit.normal));
                self.status = match state.place_by_points(id, from, point, mate) {
                    Ok(()) => {
                        let name = state
                            .station
                            .object(id)
                            .map(|o| o.name.clone())
                            .unwrap_or_default();
                        fill(tw(W::StatusPlaced), &[&name])
                    }
                    Err(e) => e,
                };
                self.work.geometry.place = PlacePick::Off;
            }
            PlacePick::Off => {}
        }
        true
    }
}
