//! Where a click will snap. While a tool waits for a point in the 3D view
//! (placing targets, measuring, placing a part point to point, aligning to
//! a frame), the point under the pointer is snapped exactly as the click
//! would snap it, and drawn before the click: the face the snap modes work
//! on, the corner, edge or hole rim taken, the snapped point with the frame
//! a target placed there gets (Z into the surface), and a label with the
//! mode and the coordinates. A bar at the top of the view names what is
//! being picked and shows and changes the snap mode.

use super::{OpenStationApp, Tool};
use crate::i18n::{EditText as E, Text, WorkText as W, te, tr, tw};
use eframe::egui;
use glam::{DVec2, DVec3};
use station_model::mesh::CircleFeature;
use station_model::scene::Pose;
use viewport::camera::Camera;
use viewport::snap::{Snap, SnapMode};

/// The axis colours of the frames drawn (X red, Y green, Z blue).
const AXES: [egui::Color32; 3] = [
    egui::Color32::from_rgb(232, 72, 72),
    egui::Color32::from_rgb(96, 204, 92),
    egui::Color32::from_rgb(72, 136, 244),
];

/// The colour of what a snap takes (face outline, edge, rim, point).
const SNAP_COLOR: egui::Color32 = egui::Color32::from_rgb(255, 214, 64);

/// What a click at the pointer would snap to.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct SnapPreview {
    /// The pointer position (viewport pixels) and mode it was made for.
    at: (DVec2, SnapMode),
    /// The surface point under the pointer.
    raw: DVec3,
    /// Where a click snaps; `None`: nothing to snap to there (no exact
    /// hole rim on a mesh part).
    snap: Option<Snap>,
    /// The face the corner, edge and face snaps work on (world segments).
    outline: Vec<[DVec3; 2]>,
    /// The hole rim a circle-centre snap takes.
    circle: Option<CircleFeature>,
    /// The part under the pointer.
    object: String,
    /// Aligning: the target or work object under the pointer (its name
    /// and origin) — a click takes its own frame.
    frame: Option<(String, DVec3)>,
}

impl OpenStationApp {
    /// A tool waits for a point in the 3D view.
    pub(super) fn picking_point(&self) -> bool {
        self.measure.is_some()
            || self.work.geometry.place != super::shapes::PlacePick::Off
            || self
                .align
                .as_ref()
                .is_some_and(|a| a.pick != super::align::AlignPick::Off)
            || self.tool == Tool::Place
    }

    /// What the point being picked is for.
    fn picking_label(&self) -> String {
        use super::align::AlignPick;
        use super::shapes::PlacePick;
        if let Some(a) = &self.align {
            match a.pick {
                AlignPick::From => return tw(W::PickingAlignFrom).to_owned(),
                AlignPick::To => return tw(W::PickingAlignTo).to_owned(),
                AlignPick::Off => {}
            }
        }
        match self.work.geometry.place {
            PlacePick::From => return tw(W::PickingPlaceFrom).to_owned(),
            PlacePick::To { .. } => return tw(W::PickingPlaceTo).to_owned(),
            PlacePick::Off => {}
        }
        if let Some(label) = self.measure_step_label() {
            return label;
        }
        format!("{}: {}", te(E::ToolPlace), tw(W::PickingPlace))
    }

    /// Snap the point under the pointer as a click would, again when the
    /// pointer moved or the mode changed.
    pub(super) fn snap_hover(&mut self, over: Option<DVec2>, vp: DVec2) {
        let Some(px) = over.filter(|_| self.picking_point()) else {
            self.snap_preview = None;
            return;
        };
        let mode = self.automation.state.snap_mode;
        if self
            .snap_preview
            .as_ref()
            .is_some_and(|p| p.at == (px, mode))
        {
            return;
        }
        // Aligning: a target or work object under the pointer first.
        // Measuring too: a target, work object, the TCP or the robot base
        // is taken whole.
        let aligning = self
            .align
            .as_ref()
            .is_some_and(|a| a.pick != super::align::AlignPick::Off)
            || self.measure.is_some();
        if aligning && let Some(f) = self.frame_at(px, vp) {
            let state = &self.automation.state;
            if let Some(w) = state.frame_pose(f) {
                self.snap_preview = Some(SnapPreview {
                    at: (px, mode),
                    raw: w.translation,
                    snap: None,
                    outline: Vec::new(),
                    circle: None,
                    object: String::new(),
                    frame: Some((state.frame_label(f), w.translation)),
                });
                return;
            }
        }
        let state = &mut self.automation.state;
        let Some(hit) = state.hit_at(px, vp) else {
            self.snap_preview = None;
            return;
        };
        let snap = state.snap_hit(&hit);
        let outline = match mode {
            SnapMode::Vertex | SnapMode::EdgeMidpoint | SnapMode::FaceOrigin => {
                state.snap_face_outline(&hit)
            }
            SnapMode::Free | SnapMode::CircleCentre => Vec::new(),
        };
        let circle = if mode == SnapMode::CircleCentre {
            viewport::snap::snapped_circle(&state.station, &hit)
        } else {
            None
        };
        let object = state
            .station
            .object(hit.object)
            .map(|o| o.name.clone())
            .unwrap_or_default();
        self.snap_preview = Some(SnapPreview {
            at: (px, mode),
            raw: hit.point,
            snap,
            outline,
            circle,
            object,
            frame: None,
        });
    }

    /// The snap preview in the 3D view.
    pub(super) fn snap_overlay(&self, ui: &egui::Ui, rect: egui::Rect, vp: DVec2) {
        let Some(p) = &self.snap_preview else { return };
        let camera = &self.automation.state.camera;
        let to_screen = |w: DVec3| screen(camera, vp, rect, w);
        let painter = ui.painter_at(rect);
        // A target or work object taken whole: a ring and its name.
        if let Some((name, at)) = &p.frame {
            if let Some(s) = to_screen(*at) {
                painter.circle_stroke(s, 11.0, egui::Stroke::new(2.5, SNAP_COLOR));
                painter.circle_filled(s, 3.0, SNAP_COLOR);
                label(
                    &painter,
                    s + egui::vec2(16.0, -34.0),
                    name,
                    Some(tw(W::AlignFrameHover)),
                );
            }
            return;
        }
        // The face the snap works on.
        for [a, b] in &p.outline {
            if let (Some(sa), Some(sb)) = (to_screen(*a), to_screen(*b)) {
                painter.line_segment(
                    [sa, sb],
                    egui::Stroke::new(1.5, SNAP_COLOR.gamma_multiply(0.7)),
                );
            }
        }
        let Some(snap) = p.snap else {
            // Nothing to snap to: a crossed ring where the pointer is.
            if let Some(r) = to_screen(p.raw) {
                let red = ui.visuals().error_fg_color;
                painter.circle_stroke(r, 7.0, egui::Stroke::new(1.5, red));
                let d = egui::vec2(5.0, 5.0);
                painter.line_segment([r - d, r + d], egui::Stroke::new(1.5, red));
                let text = if p.at.1 == SnapMode::CircleCentre {
                    tw(W::SnapNoRim)
                } else {
                    tw(W::SnapNothing)
                };
                label(&painter, r + egui::vec2(14.0, -30.0), text, None);
            }
            return;
        };
        // What the snap takes: the edge, the corner, the hole rim.
        match snap.mode {
            SnapMode::EdgeMidpoint => {
                if let Some([a, b]) = p
                    .outline
                    .iter()
                    .find(|[a, b]| ((*a + *b) * 0.5 - snap.point).length() < 1e-6)
                    && let (Some(sa), Some(sb)) = (to_screen(*a), to_screen(*b))
                {
                    painter.line_segment([sa, sb], egui::Stroke::new(3.5, SNAP_COLOR));
                }
            }
            SnapMode::Vertex => {
                if let Some(s) = to_screen(snap.point) {
                    let r = egui::Rect::from_center_size(s, egui::vec2(16.0, 16.0));
                    painter.rect_stroke(
                        r,
                        2.0,
                        egui::Stroke::new(2.0, SNAP_COLOR),
                        egui::StrokeKind::Middle,
                    );
                }
            }
            SnapMode::FaceOrigin | SnapMode::CircleCentre | SnapMode::Free => {}
        }
        if let Some(c) = &p.circle {
            let (u, v) = plane_basis(c.axis);
            let pts: Vec<egui::Pos2> = (0..=64)
                .filter_map(|k| {
                    let a = std::f64::consts::TAU * f64::from(k) / 64.0;
                    to_screen(c.centre + (u * a.cos() + v * a.sin()) * c.radius)
                })
                .collect();
            painter.add(egui::Shape::line(pts, egui::Stroke::new(2.5, SNAP_COLOR)));
        }
        let Some(sp) = to_screen(snap.point) else {
            return;
        };
        // From the surface point under the pointer to the snapped point.
        if let Some(rp) = to_screen(p.raw) {
            let grey = egui::Color32::from_gray(200);
            painter.circle_stroke(rp, 3.5, egui::Stroke::new(1.2, grey));
            if rp.distance(sp) > 4.0 {
                painter.extend(egui::Shape::dashed_line(
                    &[rp, sp],
                    egui::Stroke::new(1.2, grey),
                    4.0,
                    3.0,
                ));
            }
        }
        // The frame a target placed there gets.
        draw_frame(&painter, camera, vp, rect, snap.pose, 30.0, None);
        // The snapped point and a crosshair.
        painter.circle_filled(sp, 5.0, SNAP_COLOR);
        painter.circle_stroke(sp, 8.5, egui::Stroke::new(1.5, egui::Color32::WHITE));
        let white = egui::Stroke::new(1.2, egui::Color32::WHITE);
        for d in [
            egui::vec2(1.0, 0.0),
            egui::vec2(-1.0, 0.0),
            egui::vec2(0.0, 1.0),
            egui::vec2(0.0, -1.0),
        ] {
            painter.line_segment([sp + d * 11.0, sp + d * 17.0], white);
        }
        let t = snap.point;
        let mut head = Self::snap_label(snap.mode).to_owned();
        if !p.object.is_empty() {
            head.push_str(" · ");
            head.push_str(&p.object);
        }
        label(
            &painter,
            sp + egui::vec2(16.0, -40.0),
            &head,
            Some(&format!("[{:.2}, {:.2}, {:.2}] mm", t.x, t.y, t.z)),
        );
    }

    /// The bar at the top of the 3D view while a point is picked: what for,
    /// and the snap mode (click to change it).
    pub(super) fn snap_bar(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        if !self.picking_point() {
            return;
        }
        let now = self.automation.state.snap_mode;
        let what = self.picking_label();
        let mut chosen = None;
        // In the windows' layer: an open window covers the bar.
        egui::Area::new(egui::Id::unique("snap_bar"))
            .order(egui::Order::Middle)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(egui::pos2(rect.center().x, rect.min.y + 10.0))
            .constrain_to(rect)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(ui.visuals().window_fill.gamma_multiply(0.94))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(what).strong());
                            ui.separator();
                            ui.label(tr(Text::SnapLabel));
                            for m in SnapMode::ALL {
                                if ui
                                    .add(egui::Button::selectable(now == m, Self::snap_label(m)))
                                    .on_hover_text(snap_hint(m))
                                    .clicked()
                                {
                                    chosen = Some(m);
                                }
                            }
                        });
                    });
            });
        if let Some(m) = chosen {
            self.set_snap_mode(m);
        }
    }

    /// Choose the snap mode through the engine (`snap.mode`), as every snap
    /// control of the window does (the snap bar, the ribbon, the Geometry
    /// tab): it is shown in the Command line, and the preview under the
    /// pointer is worked out again with the new mode.
    pub(super) fn set_snap_mode(&mut self, mode: SnapMode) {
        if self.automation.state.snap_mode == mode {
            return;
        }
        let call = crate::api::Call::new("snap.mode").with("mode", crate::api::snap_word(mode));
        // A refusal is shown in the status bar by `run_call`.
        let _ = self.run_call(&call);
        self.snap_preview = None;
    }
}

/// What a snap mode takes, for the bar's tooltips.
fn snap_hint(mode: SnapMode) -> &'static str {
    match mode {
        SnapMode::Vertex => tw(W::SnapHintVertex),
        SnapMode::EdgeMidpoint => tw(W::SnapHintEdge),
        SnapMode::FaceOrigin => tw(W::SnapHintFace),
        SnapMode::CircleCentre => tr(Text::SnapCircleCentreHint),
        SnapMode::Free => tw(W::SnapHintFree),
    }
}

/// A world point on the screen.
pub(super) fn screen(camera: &Camera, vp: DVec2, rect: egui::Rect, w: DVec3) -> Option<egui::Pos2> {
    camera
        .project(w, vp)
        .filter(|s| s.is_finite())
        .map(|s| rect.min + egui::vec2(s.x as f32, s.y as f32))
}

/// Millimetres per screen point at a world point (to draw marks a fixed
/// size on screen).
fn mm_per_point(camera: &Camera, vp: DVec2, at: DVec3) -> f64 {
    match (
        camera.project(at, vp),
        camera.project(at + camera.right(), vp),
    ) {
        (Some(a), Some(b)) if a.distance(b) > 1e-9 => 1.0 / a.distance(b),
        _ => 1.0,
    }
}

/// Two unit vectors spanning the plane square to `axis`.
fn plane_basis(axis: DVec3) -> (DVec3, DVec3) {
    let n = axis.normalize_or(DVec3::Z);
    let u = n.any_orthonormal_vector();
    (u, n.cross(u))
}

/// A frame's axes, `len` screen points long (X red, Y green, Z blue), with
/// an optional name beside its origin.
pub(super) fn draw_frame(
    painter: &egui::Painter,
    camera: &Camera,
    vp: DVec2,
    rect: egui::Rect,
    pose: Pose,
    len: f32,
    name: Option<&str>,
) {
    let Some(o) = screen(camera, vp, rect, pose.translation) else {
        return;
    };
    let mm = f64::from(len) * mm_per_point(camera, vp, pose.translation);
    for (i, axis) in [DVec3::X, DVec3::Y, DVec3::Z].iter().enumerate() {
        let tip = pose.translation + pose.rotation * *axis * mm;
        if let Some(t) = screen(camera, vp, rect, tip) {
            painter.line_segment([o, t], egui::Stroke::new(2.4, AXES[i]));
            painter.circle_filled(t, 2.5, AXES[i]);
        }
    }
    if let Some(name) = name {
        label(painter, o + egui::vec2(10.0, 8.0), name, None);
    }
}

/// A small dark label: a line, and an optional second line.
fn label(painter: &egui::Painter, at: egui::Pos2, head: &str, sub: Option<&str>) {
    let text = match sub {
        Some(s) => format!("{head}\n{s}"),
        None => head.to_owned(),
    };
    let galley =
        painter.layout_no_wrap(text, egui::FontId::proportional(12.5), egui::Color32::WHITE);
    let bg = egui::Rect::from_min_size(at, galley.size()).expand2(egui::vec2(6.0, 3.0));
    painter.rect_filled(bg, 4.0, egui::Color32::from_black_alpha(200));
    painter.galley(at, galley, egui::Color32::WHITE);
}
