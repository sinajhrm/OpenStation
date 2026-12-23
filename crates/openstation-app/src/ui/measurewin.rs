//! The Measure tool (Geometry ▸ Measure, `D`): click points, frames
//! (targets, work objects, the TCP, the robot base) or hole rims in the 3D
//! view and read distances with their parts along the axes of a reference
//! frame, chains, angles, circles, coordinates, frame-to-frame poses and
//! clearances — live while the pointer moves, drawn as dimension lines,
//! kept (`Enter`) so they follow what they measure, and used to scale the
//! selection to a length.
//!
//! Every change goes through the engine (`measure`, `measure.frame`,
//! `measure.units`, `measure.delete`, `measure.show`, `frame.work`,
//! `scale`), so what a click did shows in the Command line.
//!
//! Keys while the tool is open: D distance, L chain, A angle, C circle,
//! P point, T frame to frame, N clearance · X, Y, Z along one axis · U /
//! Shift+U units, V degrees or radians · R / Shift+R reference frame, W
//! the work frame · Enter keep · Backspace the last point · Ctrl+C copy
//! the value · Esc clear, then close.

use super::OpenStationApp;
use super::kit;
use super::shell::fill;
use crate::align::{FrameChoice, MoveItem};
use crate::api::Call;
use crate::i18n::{WorkText as W, tw};
use crate::look::{self, Pen, Role};
use crate::measure::{
    self, Anchor, AngleUnit, Axis, CircleSource, Kind, LengthUnit, Measure, Reading,
};
use crate::render::geometry::{self, LineVertex};
use eframe::egui;
use glam::{DVec2, DVec3, Vec3};
use station_model::scene::{ObjectId, ObjectKind, Pose};
use viewport::camera::Camera;

/// What a scale by measuring keeps fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScaleAbout {
    /// The reference frame's origin.
    Origin,
    /// The centre of what is scaled.
    Centre,
    /// The measurement's first point.
    First,
}

/// The tool while it is open.
#[derive(Debug, Clone)]
pub(super) struct MeasureTool {
    /// What is measured.
    pub kind: Kind,
    /// The points clicked so far.
    picks: Vec<Anchor>,
    /// Clearance: the part.
    part: Option<ObjectId>,
    /// A distance along one axis of the reference frame only.
    pub axis: Option<Axis>,
    /// A chain back to its first point.
    closed: bool,
    /// The finished measurement (live until the next click).
    done: Option<Measure>,
    /// What a click at the pointer would take.
    hover: Option<(DVec2, Anchor, Option<ObjectId>)>,
    /// The next click picks the reference frame.
    pick_frame: bool,
    /// Scale by measuring: make the measurement read this (shown units).
    scale_to: f64,
    /// Or scale by this factor.
    scale_factor: f64,
    /// Scale to a length (else by the factor).
    scale_by_length: bool,
    /// Along one axis of the frame (else all three).
    scale_along: Option<Axis>,
    /// What stays put.
    scale_about: ScaleAbout,
    /// The kept measurement to match (else the live one).
    scale_source: Option<u32>,
}

impl MeasureTool {
    pub(super) fn new(kind: Kind) -> Self {
        Self {
            kind,
            picks: Vec::new(),
            part: None,
            axis: None,
            closed: false,
            done: None,
            hover: None,
            pick_frame: false,
            scale_to: 0.0,
            scale_factor: 1.0,
            scale_by_length: true,
            scale_along: None,
            scale_about: ScaleAbout::Origin,
            scale_source: None,
        }
    }

    /// Start again with another kind (the axis lock stays).
    fn set_kind(&mut self, kind: Kind) {
        self.kind = kind;
        self.clear();
    }

    /// Forget the points.
    fn clear(&mut self) {
        self.picks.clear();
        self.part = None;
        self.done = None;
    }

    /// The measurement from these points, when they are enough.
    fn build(&self, picks: &[Anchor], part: Option<ObjectId>) -> Option<Measure> {
        Some(match (self.kind, picks) {
            (Kind::Distance, [a, b]) => Measure::Distance {
                a: *a,
                b: *b,
                axis: self.axis,
            },
            (Kind::Chain, p) if p.len() >= 2 => Measure::Chain {
                points: p.to_vec(),
                closed: self.closed,
            },
            (Kind::Angle, [a, v, b]) => Measure::Angle {
                a: *a,
                vertex: *v,
                b: *b,
            },
            (Kind::Circle, [a, b, c]) => Measure::Circle(CircleSource::Through([*a, *b, *c])),
            (Kind::Point, [a]) => Measure::Point { at: *a },
            (Kind::Frames, [a, b]) => Measure::Frames { a: *a, b: *b },
            (Kind::Clearance, [a]) => Measure::Clearance {
                from: *a,
                object: part?,
            },
            _ => return None,
        })
    }

    /// What is read now: the finished measurement, or the points so far
    /// with the one under the pointer (true: a preview).
    fn live(&self) -> Option<(Measure, bool)> {
        if let Some(d) = &self.done {
            let mut d = d.clone();
            if let Measure::Distance { axis, .. } = &mut d {
                *axis = self.axis;
            }
            if let Measure::Chain { closed, .. } = &mut d {
                *closed = self.closed;
            }
            return Some((d, false));
        }
        if self.kind == Kind::Chain && self.picks.len() >= 2 && self.hover.is_none() {
            return self.build(&self.picks, None).map(|m| (m, false));
        }
        let (_, anchor, object) = self.hover?;
        if self.kind == Kind::Clearance && self.picks.len() == 1 {
            return self.build(&self.picks, object).map(|m| (m, true));
        }
        let mut p = self.picks.clone();
        p.push(anchor);
        self.build(&p, None).map(|m| (m, true))
    }

    /// The step the next click makes.
    fn step_label(&self) -> String {
        if self.done.is_some() {
            return format!("{}: {}", self.kind.label(), tw(W::MeasureStepDone));
        }
        let n = self.picks.len();
        let w = match (self.kind, n) {
            (Kind::Distance, 0) | (Kind::Frames, 0) => W::MeasureStepFirst,
            (Kind::Distance, _) | (Kind::Frames, _) => W::MeasureStepSecond,
            (Kind::Chain, _) => W::MeasureStepChain,
            (Kind::Angle, 0) => W::MeasureStepArmA,
            (Kind::Angle, 1) => W::MeasureStepCorner,
            (Kind::Angle, _) => W::MeasureStepArmB,
            (Kind::Circle, 0) => W::MeasureStepCircle,
            (Kind::Circle, _) => W::MeasureStepCirclePoints,
            (Kind::Point, _) => W::MeasureStepPoint,
            (Kind::Clearance, 0) => W::MeasureStepFrom,
            (Kind::Clearance, _) => W::MeasureStepPart,
        };
        format!("{}: {}", self.kind.label(), fill(tw(w), &[&(n + 1)]))
    }
}

/// What the kept measurements and the live one read this frame.
#[derive(Debug, Default)]
pub(super) struct MeasureView {
    /// The reference frame and its pose.
    frame: Option<(FrameChoice, Pose)>,
    /// Kept: number, shown, reading.
    kept: Vec<(u32, bool, Result<Reading, String>)>,
    /// The live one (true: a preview with the pointer).
    live: Option<(Result<Reading, String>, bool)>,
    /// Nearest points found (a part's every triangle is searched).
    near: Vec<(NearKey, DVec3)>,
}

type NearKey = (ObjectId, [u64; 3], [u64; 7]);

fn near_key(o: ObjectId, p: DVec3, w: Pose) -> NearKey {
    let r = w.rotation;
    (
        o,
        [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()],
        [
            w.translation.x.to_bits(),
            w.translation.y.to_bits(),
            w.translation.z.to_bits(),
            r.x.to_bits(),
            r.y.to_bits(),
            r.z.to_bits(),
            r.w.to_bits(),
        ],
    )
}

fn c32(c: [u8; 4]) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

fn f(v: DVec3) -> Vec3 {
    v.as_vec3()
}

/// Millimetres per screen point at a world point.
fn mm_per_px(camera: &Camera, vp: DVec2, at: DVec3) -> f64 {
    match (
        camera.project(at, vp),
        camera.project(at + camera.right(), vp),
    ) {
        (Some(a), Some(b)) if a.distance(b) > 1e-9 => 1.0 / a.distance(b),
        _ => 1.0,
    }
}

/// The plane square to `n`: two unit vectors.
fn basis(n: DVec3) -> (DVec3, DVec3) {
    let n = n.normalize_or(DVec3::Z);
    let u = n.any_orthonormal_vector();
    (u, n.cross(u))
}

/// A world point on the screen.
fn on_screen(camera: &Camera, vp: DVec2, rect: egui::Rect, w: DVec3) -> Option<egui::Pos2> {
    camera
        .project(w, vp)
        .filter(|s| s.is_finite())
        .map(|s| rect.min + egui::vec2(s.x as f32, s.y as f32))
}

impl OpenStationApp {
    /// Open or close the tool.
    pub(super) fn toggle_measure(&mut self) {
        if self.measure.take().is_some() {
            self.snap_preview = None;
            self.status = tw(W::MeasureOff).to_owned();
        } else {
            self.open_measure(Kind::Distance);
        }
    }

    /// Open the tool measuring `kind`.
    pub(super) fn open_measure(&mut self, kind: Kind) {
        match self.measure.as_mut() {
            Some(m) => m.set_kind(kind),
            None => self.measure = Some(MeasureTool::new(kind)),
        }
        self.snap_preview = None;
        if let Some(m) = &self.measure {
            self.status = m.step_label();
        }
    }

    /// What the kept measurements and the live one read now (each frame,
    /// before the 3D view is built).
    pub(super) fn refresh_measures(&mut self) {
        let state = &self.automation.state;
        if state.measures.kept.is_empty() && self.measure.is_none() {
            if self.measure_view.frame.is_some() {
                self.measure_view = MeasureView::default();
            }
            return;
        }
        let frame = state.measure_frame();
        let mut cache = std::mem::take(&mut self.measure_view.near);
        let mut near = |o: ObjectId, p: DVec3| -> Option<DVec3> {
            let w = state.station.world_pose(o)?;
            let key = near_key(o, p, w);
            if let Some((_, q)) = cache.iter().find(|(k, _)| *k == key) {
                return Some(*q);
            }
            let q = state.nearest_on(o, p)?;
            cache.push((key, q));
            if cache.len() > 48 {
                cache.remove(0);
            }
            Some(q)
        };
        let kept = state
            .measures
            .kept
            .iter()
            .map(|k| {
                (
                    k.id,
                    k.visible,
                    state.read_measure_with(&k.measure, frame.1, &mut near),
                )
            })
            .collect();
        let live = self
            .measure
            .as_ref()
            .and_then(MeasureTool::live)
            .map(|(m, preview)| (state.read_measure_with(&m, frame.1, &mut near), preview));
        self.measure_view = MeasureView {
            frame: Some(frame),
            kept,
            live,
            near: cache,
        };
    }

    /// A frame or a point under the pointer, as a measurement takes it: a
    /// target, work object, the TCP or the robot base whole; else the
    /// snapped point on the part under the pointer (it follows the part).
    fn anchor_at(&mut self, pixel: DVec2, vp: DVec2) -> Option<(Anchor, Option<ObjectId>)> {
        if let Some(f) = self.frame_at(pixel, vp) {
            return Some((Anchor::Frame(f), None));
        }
        let state = &mut self.automation.state;
        let hit = state.hit_at(pixel, vp)?;
        let p = state.snap_hit(&hit).map_or(hit.point, |s| s.point);
        let anchor = match state.station.world_pose(hit.object) {
            Some(w) => Anchor::On {
                object: hit.object,
                local: w.inverse().transform_point(p),
            },
            None => Anchor::Point(p),
        };
        Some((anchor, Some(hit.object)))
    }

    /// Where the pointer is while measuring: what a click would take.
    pub(super) fn measure_hover(&mut self, over: Option<DVec2>, vp: DVec2) {
        let Some(tool) = self.measure.as_ref() else {
            return;
        };
        let Some(px) = over else {
            if let Some(m) = self.measure.as_mut() {
                m.hover = None;
            }
            return;
        };
        if tool.hover.as_ref().is_some_and(|(at, _, _)| *at == px) || tool.pick_frame {
            return;
        }
        let found = self.anchor_at(px, vp);
        if let Some(m) = self.measure.as_mut() {
            m.hover = found.map(|(a, o)| (px, a, o));
        }
    }

    /// A click in the 3D view while measuring. True when it took it.
    pub(super) fn measure_click(&mut self, pixel: DVec2, vp: DVec2) -> bool {
        let Some((pick_frame, kind, fresh)) = self
            .measure
            .as_ref()
            .map(|t| (t.pick_frame, t.kind, t.picks.is_empty() || t.done.is_some()))
        else {
            return false;
        };
        if pick_frame {
            let frame = self.frame_at(pixel, vp).or_else(|| {
                let state = &mut self.automation.state;
                state
                    .hit_at(pixel, vp)
                    .map(|h| FrameChoice::Object(h.object))
            });
            if let Some(m) = self.measure.as_mut() {
                m.pick_frame = false;
            }
            match frame.and_then(|f| measure::frame_ref(&self.automation.state, f)) {
                Some(r) => {
                    let _ = self.run_call(&Call::new("measure.frame").with("frame", r));
                }
                None => self.status = tw(W::MeasureNoFrameThere).to_owned(),
            }
            return true;
        }
        let Some((anchor, object)) = self.anchor_at(pixel, vp) else {
            self.status = tw(W::MeasureNoSurface).to_owned();
            return true;
        };
        let state = &self.automation.state;
        // A CAD hole near the click: its exact circle.
        let circle = match (kind, fresh, object) {
            (Kind::Circle, true, Some(o)) => {
                anchor.point(state).and_then(|p| circle_near(state, o, p))
            }
            _ => None,
        };
        let has_shape = |o: ObjectId| state.station.object(o).is_some_and(|x| x.mesh.is_some());
        let Some(m) = self.measure.as_mut() else {
            return true;
        };
        if m.done.is_some() {
            m.clear();
        }
        if let Some(index) = circle
            && let Some(o) = object
        {
            m.done = Some(Measure::Circle(CircleSource::Cad { object: o, index }));
        } else if m.kind == Kind::Clearance && m.picks.len() == 1 {
            match object.filter(|o| has_shape(*o)) {
                Some(o) => {
                    m.part = Some(o);
                    m.done = m.build(&m.picks, m.part);
                }
                None => {
                    self.status = tw(W::MeasureStepPart).replace("{}", "2");
                    return true;
                }
            }
        } else {
            m.picks.push(anchor);
            if m.kind.points() == Some(m.picks.len()) {
                m.done = m.build(&m.picks, None);
            }
        }
        let tool = self.measure.clone();
        self.refresh_measures();
        self.status = match (&self.measure_view.live, tool) {
            (Some((Ok(r), false)), _) => {
                let units = self.settings.measure_units();
                format!(
                    "{}: {}  ·  {}",
                    r.kind.label(),
                    r.value_text(&units),
                    tw(W::MeasureKeepHint)
                )
            }
            (Some((Err(e), false)), _) => e.clone(),
            (_, Some(t)) => t.step_label(),
            _ => String::new(),
        };
        true
    }

    /// Keep the live measurement (Enter).
    fn keep_measure(&mut self) {
        let Some((m, _)) = self.measure.as_ref().and_then(MeasureTool::live) else {
            self.status = tw(W::MeasureNothingToKeep).to_owned();
            return;
        };
        let call = m.to_call(&self.automation.state).with("keep", "true");
        if self.run_call(&call).is_ok()
            && let Some(t) = self.measure.as_mut()
        {
            t.clear();
        }
    }

    /// Copy the live value (Ctrl+C) or a kept one.
    fn copy_reading(&mut self, ctx: &egui::Context, r: &Reading) {
        let units = self.settings.measure_units();
        let text = r.value_text(&units);
        if self.smoke == super::SmokeMode::Off {
            ctx.copy_text(text.clone());
        }
        self.status = fill(tw(W::MeasureCopied), &[&text]);
    }

    /// The reference frames offered: the work frame, the world, the robot,
    /// work objects, parts, the station's targets.
    fn frame_options(&self) -> Vec<(Option<FrameChoice>, String)> {
        let state = &self.automation.state;
        let mut out = vec![(
            None,
            fill(
                tw(W::MeasureWorkFrame),
                &[&state.frame_label(state.default_measure_frame())],
            ),
        )];
        out.push((Some(FrameChoice::World), tw(W::FrameWorld).to_owned()));
        if state.robot.is_some() {
            out.push((
                Some(FrameChoice::RobotBase),
                tw(W::FrameRobotBase).to_owned(),
            ));
            out.push((Some(FrameChoice::Tcp), tw(W::FrameTcp).to_owned()));
        }
        for o in state.station.objects() {
            if o.kind == ObjectKind::WorkObject {
                out.push((Some(FrameChoice::Object(o.id)), o.name.clone()));
            }
        }
        if let Some(cell) = &state.cell {
            for (i, f) in cell.build.frames.iter().enumerate() {
                out.push((Some(FrameChoice::CellFrame(i)), f.name.clone()));
            }
        }
        for o in state.station.objects() {
            if matches!(o.kind, ObjectKind::Part | ObjectKind::Fixture) {
                out.push((Some(FrameChoice::Object(o.id)), o.name.clone()));
            }
        }
        if state.station.targets().len() <= 200 {
            for t in state.station.targets() {
                out.push((Some(FrameChoice::Target(t.id)), t.name.clone()));
            }
        }
        out
    }

    /// Measure in this frame (`None`: the work frame).
    fn set_measure_frame(&mut self, f: Option<FrameChoice>) {
        let name = match f {
            None => Some("work".to_owned()),
            Some(f) => measure::frame_ref(&self.automation.state, f),
        };
        if let Some(name) = name {
            let _ = self.run_call(&Call::new("measure.frame").with("frame", name));
        }
    }

    /// The station's work frame (teaching, creating targets, measuring).
    pub(super) fn set_work_frame(&mut self, f: FrameChoice) {
        if let Some(name) = measure::frame_ref(&self.automation.state, f) {
            let _ = self.run_call(&Call::new("frame.work").with("frame", name));
        }
    }

    fn set_units(&mut self, length: Option<LengthUnit>, angle: Option<AngleUnit>) {
        let mut call = Call::new("measure.units");
        if let Some(l) = length {
            call = call.with("length", l.id());
        }
        if let Some(a) = angle {
            call = call.with("angle", a.id());
        }
        let _ = self.run_call(&call);
    }

    /// Keys while the tool is open; they go before the shortcuts.
    pub(super) fn measure_keys(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers as M};
        if self.measure.is_none() {
            return;
        }
        let mut kind = None;
        let mut axis_key = None;
        let (mut units_fwd, mut units_back, mut angle_unit) = (false, false, false);
        let (mut frame_fwd, mut frame_back, mut work) = (false, false, false);
        let (mut keep, mut back, mut copy, mut esc) = (false, false, false, false);
        ctx.input_mut(|i| {
            for (k, kd) in [
                (Key::D, Kind::Distance),
                (Key::L, Kind::Chain),
                (Key::A, Kind::Angle),
                (Key::C, Kind::Circle),
                (Key::P, Kind::Point),
                (Key::T, Kind::Frames),
                (Key::N, Kind::Clearance),
            ] {
                if i.consume_key(M::NONE, k) {
                    kind = Some(kd);
                }
            }
            for (k, ax) in [(Key::X, Axis::X), (Key::Y, Axis::Y), (Key::Z, Axis::Z)] {
                if i.consume_key(M::NONE, k) {
                    axis_key = Some(ax);
                }
            }
            units_back = i.consume_key(M::SHIFT, Key::U);
            units_fwd = i.consume_key(M::NONE, Key::U);
            angle_unit = i.consume_key(M::NONE, Key::V);
            frame_back = i.consume_key(M::SHIFT, Key::R);
            frame_fwd = i.consume_key(M::NONE, Key::R);
            work = i.consume_key(M::NONE, Key::W);
            keep = i.consume_key(M::NONE, Key::Enter);
            back = i.consume_key(M::NONE, Key::Backspace);
            copy = i.consume_key(M::COMMAND, Key::C);
            esc = i.consume_key(M::NONE, Key::Escape);
        });
        if let Some(k) = kind {
            self.open_measure(k);
        }
        if let Some(ax) = axis_key
            && let Some(m) = self.measure.as_mut()
        {
            m.axis = if m.axis == Some(ax) { None } else { Some(ax) };
            if m.kind != Kind::Distance {
                m.set_kind(Kind::Distance);
            }
            self.status = match m.axis {
                Some(a) => fill(tw(W::MeasureAlong), &[&a.id().to_ascii_uppercase()]),
                None => tw(W::MeasureAlongAll).to_owned(),
            };
        }
        if units_fwd || units_back {
            let next = self.settings.measure_units().length.step(units_back);
            self.set_units(Some(next), None);
        }
        if angle_unit {
            let next = match self.settings.measure_units().angle {
                AngleUnit::Deg => AngleUnit::Rad,
                AngleUnit::Rad => AngleUnit::Deg,
            };
            self.set_units(None, Some(next));
        }
        if frame_fwd || frame_back {
            let options: Vec<Option<FrameChoice>> = self
                .frame_options()
                .into_iter()
                .map(|(f, _)| f)
                .filter(|f| {
                    // Parts and targets are chosen in the list or in 3D.
                    !matches!(f, Some(FrameChoice::Target(_)))
                        && !matches!(f, Some(FrameChoice::Object(id)) if self.automation.state.station.object(*id).is_some_and(|o| o.kind != ObjectKind::WorkObject))
                })
                .collect();
            let now = self.automation.state.measures.frame;
            let i = options.iter().position(|f| *f == now).unwrap_or(0);
            let n = options.len().max(1);
            let j = if frame_back {
                (i + n - 1) % n
            } else {
                (i + 1) % n
            };
            if let Some(f) = options.get(j).copied() {
                self.set_measure_frame(f);
            }
        }
        if work {
            self.set_measure_frame(None);
        }
        if keep {
            self.keep_measure();
        }
        if back && let Some(m) = self.measure.as_mut() {
            if m.done.is_some() && m.kind != Kind::Chain {
                m.done = None;
                m.part = None;
            }
            m.done = None;
            m.picks.pop();
            self.status = m.step_label();
        }
        if copy && let Some((Ok(r), _)) = self.measure_view.live.clone() {
            self.copy_reading(ctx, &r);
        }
        if esc {
            let busy = self
                .measure
                .as_ref()
                .is_some_and(|m| !m.picks.is_empty() || m.done.is_some() || m.pick_frame);
            if busy {
                if let Some(m) = self.measure.as_mut() {
                    m.clear();
                    m.pick_frame = false;
                    self.status = m.step_label();
                }
            } else {
                self.toggle_measure();
            }
        }
    }

    /// What the next click takes (the bar over the 3D view).
    pub(super) fn measure_step_label(&self) -> Option<String> {
        let m = self.measure.as_ref()?;
        Some(if m.pick_frame {
            tw(W::MeasurePickFrameStep).to_owned()
        } else {
            m.step_label()
        })
    }

    // ---- The 3D view ---------------------------------------------------

    /// Dimension lines of the kept measurements and the live one.
    pub(super) fn push_measure_lines(&self, camera: &Camera, vp: DVec2, out: &mut Vec<LineVertex>) {
        let Some((_, frame)) = self.measure_view.frame else {
            return;
        };
        let color = look::color(Role::Measure);
        for (_, visible, r) in &self.measure_view.kept {
            if *visible && let Ok(r) = r {
                push_reading(out, camera, vp, r, frame, color, Pen::Measure, false);
            }
        }
        if let Some((Ok(r), preview)) = &self.measure_view.live {
            let (c, pen) = if *preview {
                (look::color(Role::Preview), Pen::Preview)
            } else {
                (look::color(Role::Selected), Pen::Selected)
            };
            push_reading(out, camera, vp, r, frame, c, pen, true);
        }
        // The reference frame while the tool is open.
        if self.measure.is_some() {
            let len = 70.0 * mm_per_px(camera, vp, frame.translation);
            geometry::push_triad(out, frame, len, Pen::Measure);
        }
    }

    /// Values beside the dimension lines, the reference frame's name, and
    /// the value at the pointer while a point is picked.
    pub(super) fn measure_overlay(&self, ui: &egui::Ui, rect: egui::Rect, vp: DVec2) {
        let Some((f, frame)) = self.measure_view.frame else {
            return;
        };
        let state = &self.automation.state;
        let camera = &state.camera;
        let units = self.settings.measure_units();
        let painter = ui.painter_at(rect);
        let border = c32(look::color(Role::Measure));
        // Tags already written: a later one steps aside instead of covering
        // it. The live value is written first so it stays where it belongs.
        let mut placed: Vec<egui::Rect> = Vec::new();
        if let Some((Ok(r), preview)) = &self.measure_view.live {
            let strong = c32(look::color(if *preview {
                Role::Preview
            } else {
                Role::Selected
            }));
            if r.kind == Kind::Distance
                && let Some(d) = r.delta
                && let [a, ..] = r.points.as_slice()
            {
                // The parts along the frame's axes, beside their legs.
                let mut at = *a;
                for (i, (axis, role)) in [
                    (DVec3::X, Role::AxisX),
                    (DVec3::Y, Role::AxisY),
                    (DVec3::Z, Role::AxisZ),
                ]
                .into_iter()
                .enumerate()
                {
                    let v = d[i];
                    let next = at + frame.rotation * axis * v;
                    if v.abs() > 1e-6
                        && let Some(s) = on_screen(camera, vp, rect, (at + next) * 0.5)
                    {
                        let name = ["X", "Y", "Z"].get(i).copied().unwrap_or("");
                        small_tag(
                            &painter,
                            &mut placed,
                            s,
                            &format!("{name} {}", units.signed(v)),
                            c32(look::color(role)),
                        );
                    }
                    at = next;
                }
            }
            let at = if *preview {
                self.measure
                    .as_ref()
                    .and_then(|m| m.hover.as_ref())
                    .map(|(px, _, _)| rect.min + egui::vec2(px.x as f32 + 18.0, px.y as f32 + 14.0))
            } else {
                label_at(r).and_then(|p| on_screen(camera, vp, rect, p))
            };
            if let Some(at) = at {
                tag(
                    &painter,
                    &mut placed,
                    at,
                    &r.value_text(&units),
                    strong,
                    true,
                );
            }
        }
        for (id, visible, r) in &self.measure_view.kept {
            if !*visible {
                continue;
            }
            if let Ok(r) = r
                && let Some(at) = label_at(r).and_then(|p| on_screen(camera, vp, rect, p))
            {
                tag(
                    &painter,
                    &mut placed,
                    at,
                    &format!("M{id}  {}", r.value_text(&units)),
                    border,
                    false,
                );
            }
        }
        if self.measure.is_some() {
            let len = 70.0 * mm_per_px(camera, vp, frame.translation);
            if let Some(s) = on_screen(
                camera,
                vp,
                rect,
                frame.translation + frame.rotation * DVec3::new(len, len, 0.0) * 0.35,
            ) {
                small_tag(
                    &painter,
                    &mut placed,
                    s,
                    &fill(tw(W::MeasureFrameTag), &[&state.frame_label(f)]),
                    border,
                );
            }
        }
    }

    // ---- The window ----------------------------------------------------

    /// The Measure window, while the tool is open.
    #[allow(clippy::too_many_lines)]
    pub(super) fn measure_window(&mut self, ctx: &egui::Context) {
        let Some(mut tool) = self.measure.take() else {
            return;
        };
        let units = self.settings.measure_units();
        let mut open = true;
        let mut kind = tool.kind;
        let mut want_frame: Option<Option<FrameChoice>> = None;
        let mut want_units: Option<(Option<LengthUnit>, Option<AngleUnit>)> = None;
        let mut calls: Vec<Call> = Vec::new();
        let mut keep = false;
        let mut copy: Option<Reading> = None;
        let mut export = false;
        let mut make_work = false;
        let frame_now = self.automation.state.measures.frame;
        let options = self.frame_options();
        let shown_frame = self
            .measure_view
            .frame
            .map(|(f, _)| self.automation.state.frame_label(f))
            .unwrap_or_default();
        let live = self.measure_view.live.clone();
        let kept = self.measure_view.kept.clone();
        let items = self.move_items();
        let items_text = match items.as_slice() {
            [] => String::new(),
            [one] => self.automation.state.frame_label(item_frame(*one)),
            many => fill(tw(W::MoveWinItems), &[&many.len()]),
        };
        egui::Window::new(tw(W::MeasureTitle))
            .open(&mut open)
            .collapsible(true)
            .resizable(false)
            .default_width(400.0)
            .default_pos(ctx.content_rect().right_top() + egui::vec2(-560.0, 150.0))
            .show(ctx, |ui| {
                let kinds: Vec<(Kind, &str)> = Kind::ALL.iter().map(|k| (*k, k.label())).collect();
                kit::segmented(ui, &mut kind, &kinds);
                ui.label(egui::RichText::new(kind_tip(tool.kind)).small());
                ui.label(egui::RichText::new(tool.step_label()).small().weak());
                ui.add_space(4.0);
                // The reading.
                egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        match &live {
                            Some((Ok(r), preview)) => {
                                ui.horizontal(|ui| {
                                    let mut text = egui::RichText::new(r.value_text(&units))
                                        .size(26.0)
                                        .strong();
                                    if *preview {
                                        text = text.color(ui.visuals().weak_text_color());
                                    }
                                    ui.label(text);
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .add_enabled(
                                                    !preview,
                                                    egui::Button::new(tw(W::MeasureKeep)),
                                                )
                                                .on_hover_text(tw(W::MeasureKeepTip))
                                                .clicked()
                                            {
                                                keep = true;
                                            }
                                            if ui
                                                .button(tw(W::MeasureCopy))
                                                .on_hover_text(tw(W::MeasureCopyTip))
                                                .clicked()
                                            {
                                                copy = Some(r.clone());
                                            }
                                        },
                                    );
                                });
                                reading_rows(ui, r, &units);
                            }
                            Some((Err(e), _)) => {
                                ui.colored_label(ui.visuals().warn_fg_color, e);
                            }
                            None => {
                                ui.label(egui::RichText::new("—").size(26.0).weak());
                                ui.label(egui::RichText::new(tw(W::MeasureHowTo)).small().weak());
                            }
                        }
                    });
                ui.add_space(6.0);
                egui::Grid::new("measure_opts")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        // The reference frame.
                        ui.label(tw(W::MeasureIn))
                            .on_hover_text(tw(W::MeasureInTip));
                        ui.horizontal(|ui| {
                            let current = options
                                .iter()
                                .find(|(f, _)| *f == frame_now)
                                .map_or_else(|| shown_frame.clone(), |(_, n)| n.clone());
                            egui::ComboBox::from_id_salt("measure_frame")
                                .selected_text(current)
                                .width(170.0)
                                .height(360.0)
                                .show_ui(ui, |ui| {
                                    for (f, name) in &options {
                                        if ui.selectable_label(*f == frame_now, name).clicked() {
                                            want_frame = Some(*f);
                                        }
                                    }
                                });
                            if ui
                                .selectable_label(tool.pick_frame, tw(W::MeasurePickFrame))
                                .on_hover_text(tw(W::MeasurePickFrameTip))
                                .clicked()
                            {
                                tool.pick_frame = !tool.pick_frame;
                            }
                            if ui
                                .small_button(tw(W::MeasureMakeWork))
                                .on_hover_text(tw(W::MeasureMakeWorkTip))
                                .clicked()
                            {
                                make_work = true;
                            }
                        });
                        ui.end_row();
                        if tool.kind == Kind::Distance {
                            ui.label(tw(W::MeasureAlongLabel));
                            let mut axis = tool.axis;
                            ui.horizontal(|ui| {
                                for (a, label) in [
                                    (None, tw(W::MeasureAxisAll)),
                                    (Some(Axis::X), "X"),
                                    (Some(Axis::Y), "Y"),
                                    (Some(Axis::Z), "Z"),
                                ] {
                                    if ui.selectable_label(axis == a, label).clicked() {
                                        axis = a;
                                    }
                                }
                            });
                            tool.axis = axis;
                            ui.end_row();
                        }
                        if tool.kind == Kind::Chain {
                            ui.label("");
                            ui.checkbox(&mut tool.closed, tw(W::MeasureClosed))
                                .on_hover_text(tw(W::MeasureClosedTip));
                            ui.end_row();
                        }
                        ui.label(tw(W::MeasureUnits));
                        ui.horizontal_wrapped(|ui| {
                            for u in LengthUnit::ALL {
                                if ui.selectable_label(units.length == u, u.symbol()).clicked() {
                                    want_units = Some((Some(u), None));
                                }
                            }
                            ui.separator();
                            for (a, label) in [(AngleUnit::Deg, "°"), (AngleUnit::Rad, "rad")] {
                                if ui.selectable_label(units.angle == a, label).clicked() {
                                    want_units = Some((None, Some(a)));
                                }
                            }
                        });
                        ui.end_row();
                    });
                ui.add_space(4.0);
                // Kept measurements.
                kit::card(ui, &fill(tw(W::MeasureKeptTitle), &[&kept.len()]), |ui| {
                    if kept.is_empty() {
                        ui.label(egui::RichText::new(tw(W::MeasureKeptNone)).small().weak());
                        return;
                    }
                    egui::ScrollArea::vertical()
                        .max_height(150.0)
                        .id_salt("measure_kept")
                        .show(ui, |ui| {
                            egui::Grid::new("measure_kept_grid")
                                .num_columns(4)
                                .striped(true)
                                .spacing([6.0, 2.0])
                                .show(ui, |ui| {
                                    for (id, visible, r) in &kept {
                                        let mut v = *visible;
                                        if ui
                                            .checkbox(&mut v, "")
                                            .on_hover_text(tw(W::MeasureShowTip))
                                            .changed()
                                        {
                                            calls.push(
                                                Call::new("measure.show")
                                                    .with("ids", format!("M{id}"))
                                                    .with("visible", v),
                                            );
                                        }
                                        ui.label(egui::RichText::new(format!("M{id}")).strong());
                                        match r {
                                            Ok(r) => {
                                                ui.label(format!(
                                                    "{}  {}",
                                                    r.kind.label(),
                                                    r.value_text(&units)
                                                ));
                                            }
                                            Err(e) => {
                                                ui.colored_label(ui.visuals().warn_fg_color, e);
                                            }
                                        }
                                        ui.horizontal(|ui| {
                                            if let Ok(r) = r
                                                && ui.small_button(tw(W::MeasureCopy)).clicked()
                                            {
                                                copy = Some(r.clone());
                                            }
                                            if r.as_ref().is_ok_and(|r| !r.is_angle)
                                                && ui
                                                    .small_button(tw(W::MeasureScaleUse))
                                                    .on_hover_text(tw(W::MeasureScaleUseTip))
                                                    .clicked()
                                            {
                                                tool.scale_source = Some(*id);
                                                tool.scale_by_length = true;
                                                if let Ok(r) = r {
                                                    tool.scale_to = r.value * units.length.per_mm();
                                                }
                                            }
                                            if ui
                                                .small_button("x")
                                                .on_hover_text(tw(W::MeasureDeleteTip))
                                                .clicked()
                                            {
                                                calls.push(
                                                    Call::new("measure.delete")
                                                        .with("ids", format!("M{id}")),
                                                );
                                            }
                                        });
                                        ui.end_row();
                                    }
                                });
                        });
                    ui.horizontal(|ui| {
                        if ui.small_button(tw(W::MeasureShowAll)).clicked() {
                            calls.push(
                                Call::new("measure.show")
                                    .with("ids", "all")
                                    .with("visible", true),
                            );
                        }
                        if ui.small_button(tw(W::MeasureHideAll)).clicked() {
                            calls.push(
                                Call::new("measure.show")
                                    .with("ids", "all")
                                    .with("visible", false),
                            );
                        }
                        if ui
                            .small_button(tw(W::MeasureExport))
                            .on_hover_text(tw(W::MeasureExportTip))
                            .clicked()
                        {
                            export = true;
                        }
                        if ui.small_button(tw(W::MeasureClearAll)).clicked() {
                            calls.push(Call::new("measure.delete").with("ids", "all"));
                        }
                    });
                });
                // Scale by measuring.
                egui::CollapsingHeader::new(tw(W::MeasureScaleTitle))
                    .id_salt("measure_scale")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(egui::RichText::new(tw(W::AlignSubjectLabel)).weak());
                            if items_text.is_empty() {
                                ui.colored_label(
                                    ui.visuals().warn_fg_color,
                                    tw(W::MeasureScaleNothing),
                                );
                            } else {
                                ui.label(egui::RichText::new(&items_text).strong());
                            }
                        });
                        // What it measures now.
                        let source_value = match tool.scale_source {
                            Some(id) => kept
                                .iter()
                                .find(|(k, _, _)| *k == id)
                                .and_then(|(_, _, r)| r.as_ref().ok())
                                .map(|r| {
                                    (
                                        fill(tw(W::MeasureScaleFromKept), &[&format!("M{id}")]),
                                        r.value,
                                        r.axis,
                                        r.is_angle,
                                    )
                                }),
                            None => match &live {
                                Some((Ok(r), false)) => Some((
                                    tw(W::MeasureScaleFromLive).to_owned(),
                                    r.value,
                                    r.axis,
                                    r.is_angle,
                                )),
                                _ => None,
                            },
                        };
                        ui.horizontal(|ui| {
                            ui.radio_value(
                                &mut tool.scale_by_length,
                                true,
                                tw(W::MeasureScaleToLength),
                            );
                            ui.radio_value(
                                &mut tool.scale_by_length,
                                false,
                                tw(W::MeasureScaleByFactor),
                            );
                        });
                        let mut factor = None;
                        if tool.scale_by_length {
                            match &source_value {
                                Some((name, value, _, false)) => {
                                    ui.horizontal(|ui| {
                                        ui.label(fill(
                                            tw(W::MeasureScaleMake),
                                            &[name, &units.len(*value)],
                                        ));
                                        ui.add(
                                            kit::num(&mut tool.scale_to).speed(0.1).max_decimals(6),
                                        );
                                        ui.label(units.length.symbol());
                                    });
                                    if *value > 1e-9 && tool.scale_to > 0.0 {
                                        factor = Some(units.to_mm(tool.scale_to) / value);
                                    }
                                }
                                _ => {
                                    ui.label(
                                        egui::RichText::new(tw(W::MeasureScaleNeedLength))
                                            .small()
                                            .weak(),
                                    );
                                }
                            }
                            if tool.scale_source.is_some()
                                && ui.small_button(tw(W::MeasureScaleUseLive)).clicked()
                            {
                                tool.scale_source = None;
                            }
                        } else {
                            ui.horizontal(|ui| {
                                ui.label(tw(W::MeasureScaleFactor));
                                ui.add(
                                    kit::num(&mut tool.scale_factor).speed(0.01).max_decimals(6),
                                );
                            });
                            if tool.scale_factor > 0.0 {
                                factor = Some(tool.scale_factor);
                            }
                        }
                        ui.horizontal(|ui| {
                            ui.label(tw(W::MeasureAlongLabel));
                            for (a, label) in [
                                (None, tw(W::MeasureAxisAll)),
                                (Some(Axis::X), "X"),
                                (Some(Axis::Y), "Y"),
                                (Some(Axis::Z), "Z"),
                            ] {
                                if ui.selectable_label(tool.scale_along == a, label).clicked() {
                                    tool.scale_along = a;
                                }
                            }
                            ui.label(
                                egui::RichText::new(fill(tw(W::MeasureOfFrame), &[&shown_frame]))
                                    .small()
                                    .weak(),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label(tw(W::MeasureScaleAbout));
                            for (a, label) in [
                                (ScaleAbout::Origin, tw(W::MeasureAboutOrigin)),
                                (ScaleAbout::Centre, tw(W::MeasureAboutCentre)),
                                (ScaleAbout::First, tw(W::MeasureAboutFirst)),
                            ] {
                                ui.radio_value(&mut tool.scale_about, a, label);
                            }
                        });
                        let along = tool.scale_along.or(source_value
                            .as_ref()
                            .and_then(|s| s.2)
                            .filter(|_| tool.scale_by_length));
                        if let Some(k) = factor {
                            let shown = match along {
                                Some(a) => format!("×{k:.6} {}", a.id().to_ascii_uppercase()),
                                None => format!("×{k:.6}"),
                            };
                            ui.label(egui::RichText::new(shown).monospace());
                        }
                        let can = factor.is_some() && !items.is_empty();
                        if kit::primary(ui, tw(W::MeasureScaleGo), can).clicked()
                            && let Some(k) = factor
                        {
                            let mut call = Call::new("scale").with("factor", format!("{k}"));
                            if let Some(a) = along {
                                call = call.with("along", a.id());
                            }
                            let state = &self.automation.state;
                            if let Some((f, _)) = self.measure_view.frame
                                && let Some(r) = measure::frame_ref(state, f)
                            {
                                call = call.with("frame", r);
                            }
                            match tool.scale_about {
                                ScaleAbout::Origin => {}
                                ScaleAbout::Centre => call = call.with("about", "centre"),
                                ScaleAbout::First => {
                                    let first = match tool.scale_source {
                                        Some(id) => state
                                            .measures
                                            .get(id)
                                            .and_then(|k| first_anchor(&k.measure)),
                                        None => tool.done.as_ref().and_then(first_anchor),
                                    };
                                    if let Some(a) = first {
                                        call = call.with("about", a.to_ref(state));
                                    }
                                }
                            }
                            if let Some(c) = with_item_names(call, state, &items) {
                                calls.push(c);
                            }
                        }
                    });
                ui.add_space(2.0);
                ui.label(egui::RichText::new(tw(W::MeasureKeys)).small().weak());
            });
        if kind != tool.kind {
            tool.set_kind(kind);
        }
        self.measure = Some(tool);
        if !open {
            self.toggle_measure();
            return;
        }
        if let Some(f) = want_frame {
            self.set_measure_frame(f);
        }
        if let Some((l, a)) = want_units {
            self.set_units(l, a);
        }
        if make_work && let Some((f, _)) = self.measure_view.frame {
            self.set_work_frame(f);
        }
        if keep {
            self.keep_measure();
        }
        if let Some(r) = copy {
            self.copy_reading(ctx, &r);
        }
        if !calls.is_empty() {
            self.run_calls(calls);
        }
        if export {
            self.export_measures();
        }
    }

    /// Preferences ▸ Measuring: units and decimals.
    pub(super) fn measure_prefs(&mut self, ui: &mut egui::Ui) {
        let u = self.settings.measure_units();
        let mut call = None;
        ui.strong(tw(W::MeasurePrefTitle));
        ui.horizontal_wrapped(|ui| {
            ui.label(tw(W::MeasureUnits));
            for l in LengthUnit::ALL {
                if ui.radio(u.length == l, l.symbol()).clicked() && u.length != l {
                    call = Some(Call::new("measure.units").with("length", l.id()));
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tw(W::MeasureAngles));
            for (a, label) in [
                (AngleUnit::Deg, tw(W::MeasureDegrees)),
                (AngleUnit::Rad, tw(W::MeasureRadians)),
            ] {
                if ui.radio(u.angle == a, label).clicked() && u.angle != a {
                    call = Some(Call::new("measure.units").with("angle", a.id()));
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tw(W::MeasureDecimals));
            let shown = u
                .decimals
                .map_or_else(|| tw(W::MeasureDecimalsAuto).to_owned(), |d| d.to_string());
            egui::ComboBox::from_id_salt("pref_decimals")
                .width(70.0)
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(u.decimals.is_none(), tw(W::MeasureDecimalsAuto))
                        .clicked()
                    {
                        call = Some(Call::new("measure.units").with("decimals", "auto"));
                    }
                    for d in 0..=6u8 {
                        if ui
                            .selectable_label(u.decimals == Some(d), d.to_string())
                            .clicked()
                        {
                            call = Some(Call::new("measure.units").with("decimals", d));
                        }
                    }
                });
        });
        ui.label(egui::RichText::new(tw(W::MeasurePrefHint)).small().weak());
        if let Some(c) = call {
            let _ = self.run_call(&c);
        }
    }

    /// `--demo-menu measure`: the tool open on the demo station, a few
    /// kept measurements made through the engine, a live distance from the
    /// TCP to the first target.
    pub(super) fn demo_measures(&mut self) {
        let state = &self.automation.state;
        let names: Vec<String> = state
            .station
            .targets()
            .iter()
            .take(4)
            .map(|t| t.name.clone())
            .collect();
        let mut calls = Vec::new();
        if let [a, b, c, d] = names.as_slice() {
            calls.push(Call::parse(&format!(
                "measure a=target:{a} vertex=target:{b} b=target:{c} keep=true"
            )));
            calls.push(Call::parse(&format!(
                "measure kind=chain points=\"target:{a}|target:{b}|target:{c}|target:{d}\" closed=true keep=true"
            )));
        }
        if state.object_by_name("Plate").is_ok() {
            calls.push(Call::parse(
                "measure kind=clearance a=tcp part=Plate keep=true",
            ));
        }
        let calls: Vec<Call> = calls.into_iter().filter_map(Result::ok).collect();
        self.run_calls(calls);
        self.open_measure(Kind::Distance);
        let last = self.automation.state.station.targets().last().map(|t| t.id);
        if let (Some(m), Some(t)) = (self.measure.as_mut(), last) {
            m.picks = vec![
                Anchor::Frame(FrameChoice::Tcp),
                Anchor::Frame(FrameChoice::Target(t)),
            ];
            m.done = m.build(&m.picks, None);
            self.status = m.step_label();
        }
    }

    /// Kept measurements to a CSV file (a dialog).
    fn export_measures(&mut self) {
        if self.smoke != super::SmokeMode::Off {
            return;
        }
        if let Some(path) = rfd::FileDialog::new()
            .set_title(tw(W::MeasureExport))
            .add_filter("CSV", &["csv"])
            .set_file_name("measurements.csv")
            .save_file()
        {
            let file = path.display().to_string();
            let _ = self.run_call(&Call::new("measure.export").with("file", file));
        }
    }
}

/// What a kind of measurement takes, with its key in the tool.
pub(super) fn kind_tip(k: Kind) -> &'static str {
    tw(match k {
        Kind::Distance => W::MeasureTipDistance,
        Kind::Chain => W::MeasureTipChain,
        Kind::Angle => W::MeasureTipAngle,
        Kind::Circle => W::MeasureTipCircle,
        Kind::Point => W::MeasureTipPoint,
        Kind::Frames => W::MeasureTipFrames,
        Kind::Clearance => W::MeasureTipClearance,
    })
}

/// The exact circle of a part nearest to a click on it, when the click is
/// within a radius of its rim.
fn circle_near(state: &crate::state::AppState, object: ObjectId, p: DVec3) -> Option<usize> {
    let o = state.station.object(object)?;
    let w = state.station.world_pose(object)?;
    let mut best: Option<(f64, usize)> = None;
    for (i, c) in state.station.circles(o.mesh?).iter().enumerate() {
        let centre = w.transform_point(c.centre);
        let axis = (w.rotation * c.axis).normalize_or_zero();
        let off = p - centre;
        let along = off.dot(axis);
        let radial = (off - axis * along).length();
        let d = ((radial - c.radius).powi(2) + along * along).sqrt();
        if d <= c.radius.max(2.0) && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, i));
        }
    }
    best.map(|(_, i)| i)
}

/// A measurement's first point.
fn first_anchor(m: &Measure) -> Option<Anchor> {
    match m {
        Measure::Distance { a, .. } | Measure::Angle { a, .. } | Measure::Frames { a, .. } => {
            Some(*a)
        }
        Measure::Chain { points, .. } => points.first().copied(),
        Measure::Circle(CircleSource::Through([a, _, _])) => Some(*a),
        Measure::Circle(CircleSource::Cad { .. }) => None,
        Measure::Point { at } => Some(*at),
        Measure::Clearance { from, .. } => Some(*from),
    }
}

/// The frame an item stands for (its name in the window).
fn item_frame(item: MoveItem) -> FrameChoice {
    match item {
        MoveItem::Object(id) => FrameChoice::Object(id),
        MoveItem::Target(id) => FrameChoice::Target(id),
        MoveItem::CellTarget(i) => FrameChoice::CellTarget(i),
    }
}

/// The items by name (`objects=`, `targets=`).
fn with_item_names(call: Call, state: &crate::state::AppState, items: &[MoveItem]) -> Option<Call> {
    let mut objects = Vec::new();
    let mut targets = Vec::new();
    for &i in items {
        match i {
            MoveItem::Object(id) => objects.push(state.station.object(id)?.name.clone()),
            MoveItem::Target(id) => targets.push(
                state
                    .station
                    .targets()
                    .iter()
                    .find(|t| t.id == id)?
                    .name
                    .clone(),
            ),
            MoveItem::CellTarget(i) => {
                targets.push(state.cell.as_ref()?.build.targets.get(i)?.name.clone());
            }
        }
    }
    let mut call = call;
    if !objects.is_empty() {
        call = call.with("objects", objects.join(","));
    }
    if !targets.is_empty() {
        call = call.with("targets", targets.join(","));
    }
    Some(call)
}

/// The rows under the value: ΔX, ΔY, ΔZ in the axis colours, then the rest.
fn reading_rows(ui: &mut egui::Ui, r: &Reading, units: &crate::measure::Units) {
    let colors = [
        (tw(W::MeasureDx), Role::AxisX),
        (tw(W::MeasureDy), Role::AxisY),
        (tw(W::MeasureDz), Role::AxisZ),
        (tw(W::MeasureX), Role::AxisX),
        (tw(W::MeasureY), Role::AxisY),
        (tw(W::MeasureZ), Role::AxisZ),
    ];
    egui::Grid::new("measure_rows")
        .num_columns(4)
        .spacing([10.0, 1.0])
        .show(ui, |ui| {
            for (i, (k, v)) in r.rows(units).into_iter().enumerate() {
                let color = colors
                    .iter()
                    .find(|(name, _)| *name == k)
                    .map(|(_, role)| c32(look::color(*role)));
                let key = egui::RichText::new(&k).small();
                let key = match color {
                    Some(c) => key.color(c).strong(),
                    None => key.weak(),
                };
                ui.label(key);
                ui.label(egui::RichText::new(v).monospace());
                if i % 2 == 1 {
                    ui.end_row();
                }
            }
        });
}

/// Where a reading's value is written.
fn label_at(r: &Reading) -> Option<DVec3> {
    match (r.kind, r.points.as_slice()) {
        (Kind::Angle, [_, v, _]) => Some(*v),
        (Kind::Circle, _) => r.circle.map(|c| c.centre),
        (Kind::Chain, pts) if !pts.is_empty() => {
            #[allow(clippy::cast_precision_loss)]
            let n = pts.len() as f64;
            Some(pts.iter().copied().sum::<DVec3>() / n)
        }
        (_, [a, b, ..]) => Some((*a + *b) * 0.5),
        (_, [a]) => Some(*a),
        _ => None,
    }
}

/// The nearest place above or below `r` that covers no tag in `placed`;
/// the place is then taken.
fn free_spot(placed: &mut Vec<egui::Rect>, r: egui::Rect) -> egui::Rect {
    let step = r.height() + 3.0;
    let spot = [0.0, 1.0, -1.0, 2.0, -2.0, 3.0, -3.0, 4.0, -4.0]
        .into_iter()
        .map(|k: f32| r.translate(egui::vec2(0.0, k * step)))
        .find(|c| !placed.iter().any(|p| p.expand(1.5).intersects(*c)))
        .unwrap_or(r);
    placed.push(spot);
    spot
}

/// A value on a dark rounded tag with a coloured edge.
fn tag(
    painter: &egui::Painter,
    placed: &mut Vec<egui::Rect>,
    at: egui::Pos2,
    text: &str,
    edge: egui::Color32,
    big: bool,
) {
    let size = if big { 15.0 } else { 12.5 };
    let galley = painter.layout_no_wrap(
        text.to_owned(),
        egui::FontId::proportional(size),
        egui::Color32::WHITE,
    );
    let r = free_spot(
        placed,
        egui::Rect::from_center_size(at, galley.size() + egui::vec2(14.0, 7.0)),
    );
    painter.rect(
        r,
        6.0,
        egui::Color32::from_black_alpha(210),
        egui::Stroke::new(if big { 2.0 } else { 1.2 }, edge),
        egui::StrokeKind::Inside,
    );
    painter.galley(r.min + egui::vec2(7.0, 3.5), galley, egui::Color32::WHITE);
}

/// A small coloured label (a leg's part): on a light backing when the
/// colour is dark (the light theme's colours), else on a dark one.
fn small_tag(
    painter: &egui::Painter,
    placed: &mut Vec<egui::Rect>,
    at: egui::Pos2,
    text: &str,
    color: egui::Color32,
) {
    let galley = painter.layout_no_wrap(text.to_owned(), egui::FontId::proportional(11.5), color);
    let r = free_spot(
        placed,
        egui::Rect::from_center_size(at, galley.size() + egui::vec2(10.0, 5.0)),
    );
    let luma = 0.2126 * f32::from(color.r())
        + 0.7152 * f32::from(color.g())
        + 0.0722 * f32::from(color.b());
    let back = if luma < 110.0 {
        egui::Color32::from_white_alpha(225)
    } else {
        egui::Color32::from_black_alpha(190)
    };
    painter.rect_filled(r, 4.0, back);
    painter.galley(r.min + egui::vec2(5.0, 2.5), galley, color);
}

/// A cross `half_px` screen points wide.
fn cross(
    out: &mut Vec<LineVertex>,
    camera: &Camera,
    vp: DVec2,
    p: DVec3,
    half_px: f64,
    c: [u8; 4],
    pen: Pen,
) {
    let h = half_px * mm_per_px(camera, vp, p);
    let (r, u) = (camera.right(), camera.up());
    geometry::push_segment(out, f(p - r * h), f(p + r * h), c, pen);
    geometry::push_segment(out, f(p - u * h), f(p + u * h), c, pen);
}

/// One reading's lines.
#[allow(clippy::too_many_arguments)]
fn push_reading(
    out: &mut Vec<LineVertex>,
    camera: &Camera,
    vp: DVec2,
    r: &Reading,
    frame: Pose,
    c: [u8; 4],
    pen: Pen,
    live: bool,
) {
    let seg = |out: &mut Vec<LineVertex>, a: DVec3, b: DVec3, c: [u8; 4], pen: Pen| {
        geometry::push_segment(out, f(a), f(b), c, pen);
    };
    let axes = [
        (DVec3::X, Role::AxisX, Axis::X),
        (DVec3::Y, Role::AxisY, Axis::Y),
        (DVec3::Z, Role::AxisZ, Axis::Z),
    ];
    match r.kind {
        Kind::Distance | Kind::Clearance => {
            if let [a, b] = r.points.as_slice() {
                // Along one axis: the leg is the measurement, the straight
                // line a guide.
                let main_pen = if r.axis.is_some() { Pen::Preview } else { pen };
                seg(out, *a, *b, c, main_pen);
                cross(out, camera, vp, *a, 6.0, c, pen);
                cross(out, camera, vp, *b, 6.0, c, pen);
                if let Some(d) = r.delta
                    && (live || r.axis.is_some())
                    && r.kind == Kind::Distance
                {
                    let mut at = *a;
                    for (i, (axis, role, which)) in axes.iter().enumerate() {
                        let next = at + frame.rotation * *axis * d[i];
                        let strong = r.axis == Some(*which);
                        if r.axis.is_none() || strong {
                            seg(
                                out,
                                at,
                                next,
                                look::color(*role),
                                if strong { Pen::Selected } else { Pen::Measure },
                            );
                        }
                        at = next;
                    }
                }
            }
        }
        Kind::Chain => {
            for w in r.points.windows(2) {
                if let [a, b] = w {
                    seg(out, *a, *b, c, pen);
                }
            }
            if r.area.is_some()
                && let (Some(a), Some(b)) = (r.points.first(), r.points.last())
            {
                seg(out, *b, *a, c, pen);
            }
            for p in &r.points {
                cross(out, camera, vp, *p, 5.0, c, pen);
            }
        }
        Kind::Angle => {
            if let [a, v, b] = r.points.as_slice() {
                seg(out, *v, *a, c, pen);
                seg(out, *v, *b, c, pen);
                let (u, w) = (*a - *v, *b - *v);
                let n = u.cross(w);
                if n.length() > 1e-9 {
                    let rad = u.length().min(w.length()) * 0.3;
                    let u = u.normalize();
                    let n = n.normalize();
                    let steps = 32;
                    let mut prev = *v + u * rad;
                    for k in 1..=steps {
                        let t = r.value * f64::from(k) / f64::from(steps);
                        let p = *v + glam::DQuat::from_axis_angle(n, t) * u * rad;
                        seg(out, prev, p, c, pen);
                        prev = p;
                    }
                }
                for p in [a, v, b] {
                    cross(out, camera, vp, *p, 5.0, c, pen);
                }
            }
        }
        Kind::Circle => {
            if let Some(ci) = r.circle {
                let (u, w) = basis(ci.axis);
                let steps = 72;
                let at = |k: i32| {
                    let t = std::f64::consts::TAU * f64::from(k) / f64::from(steps);
                    ci.centre + (u * t.cos() + w * t.sin()) * ci.radius
                };
                for k in 0..steps {
                    seg(out, at(k), at(k + 1), c, pen);
                }
                // A diameter.
                seg(
                    out,
                    ci.centre - u * ci.radius,
                    ci.centre + u * ci.radius,
                    c,
                    pen,
                );
                cross(out, camera, vp, ci.centre, 6.0, c, pen);
            }
        }
        Kind::Point => {
            if let ([p], Some(coords)) = (r.points.as_slice(), r.coords) {
                cross(out, camera, vp, *p, 7.0, c, pen);
                // From the frame's origin along its axes to the point.
                let mut at = frame.translation;
                for (i, (axis, role, _)) in axes.iter().enumerate() {
                    let next = at + frame.rotation * *axis * coords[i];
                    seg(out, at, next, look::color(*role), Pen::Measure);
                    at = next;
                }
            }
        }
        Kind::Frames => {
            if let [a, b] = r.points.as_slice() {
                seg(out, *a, *b, c, pen);
            }
            for p in &r.poses {
                let len = 45.0 * mm_per_px(camera, vp, p.translation);
                geometry::push_triad(out, *p, len, pen);
            }
        }
    }
}
