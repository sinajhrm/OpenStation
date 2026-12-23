//! The transform gizmo's math: which handle is under the pointer, and what a
//! drag of it does — move along an axis, in a plane or in the view plane;
//! turn about an axis or the view direction; scale along an axis or
//! uniformly.
//!
//! UI-agnostic: the app draws the handles from a [`Layout`] and turns pointer
//! positions into [`Change`]s through a [`Drag`]. Pixels are viewport pixels
//! from the top-left corner, as [`Camera::project`] gives them. The gizmo
//! keeps a constant size on screen ([`AXIS_PX`]) at any zoom.
//!
//! The grabbed point stays under the pointer: a move along an axis follows
//! the point of the axis nearest the pointer's ray, a move in a plane
//! follows the ray's hit on that plane, and a turn follows the angle of the
//! ray's hit on the ring's plane. A ring seen almost edge-on has no usable
//! hit, so it turns by the pointer's travel along the ring's screen tangent
//! instead.

use crate::camera::{Camera, Ray};
use glam::{DQuat, DVec2, DVec3};
use station_model::scene::Pose;

/// On-screen length of an axis (px).
pub const AXIS_PX: f64 = 96.0;
/// How close to a handle the pointer must be to grab it (px).
pub const PICK_PX: f64 = 8.0;
/// Radius of the centre handle (px).
pub const CENTRE_PX: f64 = 9.0;
/// The view ring's radius as a share of the axis length.
pub const VIEW_RING: f64 = 1.2;
/// Smallest scale factor a drag gives.
pub const MIN_SCALE: f64 = 1e-3;
/// Largest scale factor a drag gives.
pub const MAX_SCALE: f64 = 1e3;
/// Where a plane handle's square starts and ends along its two axes (share
/// of the axis length).
const PLANE_FROM: f64 = 0.22;
const PLANE_TO: f64 = 0.42;
/// Points per ring.
const RING_SAMPLES: usize = 64;
/// An axis shorter than this on screen points at the viewer: hidden (px).
const MIN_AXIS_PX: f64 = 12.0;
/// A plane whose normal is closer than this to the screen plane (cosine to
/// the view direction) is seen edge-on: its square is hidden and a ring in
/// it turns by tangent.
const MIN_PLANE_COS: f64 = 0.17;

/// What dragging the gizmo does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Translate.
    #[default]
    Move,
    /// Turn about the gizmo's origin.
    Rotate,
    /// Scale along the gizmo's axes.
    Scale,
}

/// A grabbable part of the gizmo. Axis indices: 0 = X, 1 = Y, 2 = Z.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    /// Move or scale along one axis.
    Axis(usize),
    /// Move in the plane normal to one axis.
    Plane(usize),
    /// Move in the view plane (the Move centre).
    View,
    /// Turn about one axis.
    Ring(usize),
    /// Turn about the view direction (the outer ring).
    ViewRing,
    /// Scale all axes alike (the Scale centre).
    Uniform,
}

/// Snap increments, used while the user holds the snap modifier.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Steps {
    /// Translation step (mm).
    pub move_mm: f64,
    /// Rotation step (radians).
    pub angle: f64,
    /// Scale-factor step.
    pub scale: f64,
}

impl Default for Steps {
    fn default() -> Self {
        Self {
            move_mm: 10.0,
            angle: 15f64.to_radians(),
            scale: 0.1,
        }
    }
}

/// A gizmo at a pose: where it is, its axes, and what it does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gizmo {
    /// Its origin (world, mm): the subject's origin.
    pub origin: DVec3,
    /// Its unit axes (world): the world's, or the subject's own.
    pub axes: [DVec3; 3],
    /// What a drag does.
    pub mode: Mode,
}

/// One point of a ring as drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RingPoint {
    /// Where it is on screen.
    pub px: DVec2,
    /// It is on the half of the ring toward the viewer.
    pub front: bool,
}

/// A gizmo's handles on screen for one camera.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// The origin on screen.
    pub centre: DVec2,
    /// World length of an axis (mm) at this zoom.
    pub length: f64,
    /// Each axis tip on screen; `None` when the axis points at the viewer.
    pub tips: [Option<DVec2>; 3],
    /// Move: each plane handle's square; `None` when seen edge-on.
    pub planes: [Option<[DVec2; 4]>; 3],
    /// Rotate: each ring, closed (the first point is not repeated).
    pub rings: [Vec<RingPoint>; 3],
    /// Rotate: the view ring's radius on screen (px).
    pub view_ring_px: f64,
}

/// World size of one pixel at `at`'s depth, or `None` behind the camera.
fn pixel_size(camera: &Camera, size: DVec2, at: DVec3) -> Option<f64> {
    let depth = (at - camera.eye()).dot(-camera.back());
    if depth <= 1e-9 || size.y <= 0.0 {
        return None;
    }
    Some(2.0 * depth * (camera.fov_y * 0.5).tan() / size.y)
}

/// Distance from `p` to the segment `a`–`b` (px).
fn segment_distance(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let ab = b - a;
    let len2 = ab.length_squared();
    let t = if len2 > 0.0 {
        ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a + ab * t - p).length()
}

/// `p` inside the convex quad `q` (either winding).
fn in_quad(p: DVec2, q: &[DVec2; 4]) -> bool {
    let mut sign = 0.0_f64;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) % 4];
        let cross = (b - a).perp_dot(p - a);
        if cross.abs() < 1e-12 {
            continue;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return false;
        }
    }
    true
}

/// The two axes other than `k`, in cyclic order (so `i × j = k`).
fn others(k: usize) -> (usize, usize) {
    ((k + 1) % 3, (k + 2) % 3)
}

/// The parameter along the line `origin + t·axis` nearest the ray, or
/// `None` when the ray runs along the line.
fn axis_param(ray: Ray, origin: DVec3, axis: DVec3) -> Option<f64> {
    let w0 = ray.origin - origin;
    let b = ray.dir.dot(axis);
    let denom = 1.0 - b * b;
    if denom < 1e-9 {
        return None;
    }
    let t = (axis.dot(w0) - b * ray.dir.dot(w0)) / denom;
    t.is_finite().then_some(t)
}

/// Where the ray meets the plane through `origin` with normal `n`, or
/// `None` when it runs along it or the plane is behind the ray's start.
fn plane_hit(ray: Ray, origin: DVec3, n: DVec3) -> Option<DVec3> {
    let denom = ray.dir.dot(n);
    if denom.abs() < 1e-9 {
        return None;
    }
    let t = (origin - ray.origin).dot(n) / denom;
    (t.is_finite() && t >= 0.0).then(|| ray.at(t))
}

/// Round to a step (a step ≤ 0 or not finite leaves the value alone).
fn snap(v: f64, step: f64) -> f64 {
    if step > 0.0 && step.is_finite() {
        (v / step).round() * step
    } else {
        v
    }
}

impl Gizmo {
    /// The handles on screen for this camera, or `None` when the origin is
    /// behind the camera.
    #[must_use]
    pub fn layout(&self, camera: &Camera, size: DVec2) -> Option<Layout> {
        let centre = camera.project(self.origin, size)?;
        let length = pixel_size(camera, size, self.origin)? * AXIS_PX;
        let toward_viewer = (camera.eye() - self.origin).normalize_or_zero();
        let tip = |i: usize| -> Option<DVec2> {
            let a = self.axes.get(i).copied()?;
            let px = camera.project(self.origin + a * length, size)?;
            ((px - centre).length() >= MIN_AXIS_PX).then_some(px)
        };
        let tips = [tip(0), tip(1), tip(2)];
        let mut planes = [None; 3];
        let mut rings: [Vec<RingPoint>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        match self.mode {
            Mode::Move => {
                for (k, slot) in planes.iter_mut().enumerate() {
                    if self.axes[k].dot(toward_viewer).abs() < MIN_PLANE_COS {
                        continue;
                    }
                    let (i, j) = others(k);
                    let (u, v) = (self.axes[i] * length, self.axes[j] * length);
                    let corner = |a: f64, b: f64| camera.project(self.origin + u * a + v * b, size);
                    if let (Some(a), Some(b), Some(c), Some(d)) = (
                        corner(PLANE_FROM, PLANE_FROM),
                        corner(PLANE_TO, PLANE_FROM),
                        corner(PLANE_TO, PLANE_TO),
                        corner(PLANE_FROM, PLANE_TO),
                    ) {
                        *slot = Some([a, b, c, d]);
                    }
                }
            }
            Mode::Rotate => {
                for (k, ring) in rings.iter_mut().enumerate() {
                    let (i, j) = others(k);
                    for s in 0..RING_SAMPLES {
                        let a = std::f64::consts::TAU * s as f64 / RING_SAMPLES as f64;
                        let dir = self.axes[i] * a.cos() + self.axes[j] * a.sin();
                        if let Some(px) = camera.project(self.origin + dir * length, size) {
                            ring.push(RingPoint {
                                px,
                                front: dir.dot(toward_viewer) >= -1e-9,
                            });
                        }
                    }
                }
            }
            Mode::Scale => {}
        }
        Some(Layout {
            centre,
            length,
            tips,
            planes,
            rings,
            view_ring_px: AXIS_PX * VIEW_RING,
        })
    }

    /// The handle under the pointer, if any. Centre handles win over planes,
    /// planes over axes; among axes and rings the nearest wins.
    #[must_use]
    pub fn hit(&self, layout: &Layout, pointer: DVec2) -> Option<Handle> {
        let centre_dist = (pointer - layout.centre).length();
        let nearest_axis = || {
            layout
                .tips
                .iter()
                .enumerate()
                .filter_map(|(i, tip)| {
                    tip.map(|t| (i, segment_distance(pointer, layout.centre, t)))
                })
                .filter(|(_, d)| *d <= PICK_PX)
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| Handle::Axis(i))
        };
        match self.mode {
            Mode::Move => {
                if centre_dist <= CENTRE_PX {
                    return Some(Handle::View);
                }
                for (k, quad) in layout.planes.iter().enumerate() {
                    if quad.as_ref().is_some_and(|q| in_quad(pointer, q)) {
                        return Some(Handle::Plane(k));
                    }
                }
                nearest_axis()
            }
            Mode::Scale => {
                if centre_dist <= CENTRE_PX {
                    return Some(Handle::Uniform);
                }
                nearest_axis()
            }
            Mode::Rotate => {
                let ring = layout
                    .rings
                    .iter()
                    .enumerate()
                    .filter_map(|(k, pts)| {
                        let n = pts.len();
                        (0..n)
                            .map(|s| segment_distance(pointer, pts[s].px, pts[(s + 1) % n].px))
                            .min_by(f64::total_cmp)
                            .map(|d| (k, d))
                    })
                    .filter(|(_, d)| *d <= PICK_PX)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(k, _)| Handle::Ring(k));
                ring.or_else(|| {
                    ((centre_dist - layout.view_ring_px).abs() <= PICK_PX)
                        .then_some(Handle::ViewRing)
                })
            }
        }
    }
}

/// What a drag has done so far, relative to where it started.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    /// Translate by this world vector (mm).
    Move(DVec3),
    /// Turn about this world axis (unit) through the gizmo origin, by this
    /// angle (radians, right-handed).
    Rotate {
        /// The axis.
        axis: DVec3,
        /// The angle.
        angle: f64,
    },
    /// Scale by these factors along the gizmo's axes.
    Scale(DVec3),
}

impl Change {
    /// The pose after this change, for a subject at `pose` with the gizmo at
    /// `origin`. A scale leaves the pose alone (it changes the geometry).
    #[must_use]
    pub fn apply(self, pose: Pose, origin: DVec3) -> Pose {
        match self {
            Self::Move(d) => Pose {
                translation: pose.translation + d,
                rotation: pose.rotation,
            },
            Self::Rotate { axis, angle } => {
                let q = DQuat::from_axis_angle(axis, angle);
                Pose {
                    translation: origin + q * (pose.translation - origin),
                    rotation: (q * pose.rotation).normalize(),
                }
            }
            Self::Scale(_) => pose,
        }
    }

    /// No change at all.
    #[must_use]
    pub fn is_identity(self) -> bool {
        match self {
            Self::Move(d) => d == DVec3::ZERO,
            Self::Rotate { angle, .. } => angle == 0.0,
            Self::Scale(s) => s == DVec3::ONE,
        }
    }
}

/// How a ring is turned.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Turn {
    /// By the angle of the ray's hit on the ring's plane: the last hit
    /// vector from the origin.
    Plane { last: DVec3 },
    /// By the pointer's travel along the ring's screen tangent (unit) at
    /// the grabbed point, `px_per_rad` pixels per radian.
    Tangent { tangent: DVec2, px_per_rad: f64 },
}

/// A drag of one handle, from the press to the pointer's current position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drag {
    gizmo: Gizmo,
    handle: Handle,
    press: DVec2,
    centre: DVec2,
    length: f64,
    /// Move/Scale along an axis: the axis parameter grabbed.
    grab_t: f64,
    /// Move in a plane: the grabbed point; its normal.
    grab_point: DVec3,
    normal: DVec3,
    /// Rotate: the turn's axis and how it is measured.
    axis: DVec3,
    turn: Option<Turn>,
    /// Rotate: the angle so far, before snapping.
    angle: f64,
}

impl Drag {
    /// Start dragging `handle` from the pointer at `pixel`. `None` when the
    /// handle cannot be dragged from this view (an axis pointing at the
    /// viewer, a plane seen edge-on, a handle of another mode).
    #[must_use]
    pub fn begin(
        gizmo: Gizmo,
        handle: Handle,
        camera: &Camera,
        size: DVec2,
        pixel: DVec2,
    ) -> Option<Self> {
        let layout = gizmo.layout(camera, size)?;
        let ray = camera.ray_through(pixel, size)?;
        let toward_viewer = (camera.eye() - gizmo.origin).normalize_or_zero();
        let mut drag = Self {
            gizmo,
            handle,
            press: pixel,
            centre: layout.centre,
            length: layout.length,
            grab_t: 0.0,
            grab_point: gizmo.origin,
            normal: toward_viewer,
            axis: toward_viewer,
            turn: None,
            angle: 0.0,
        };
        match (gizmo.mode, handle) {
            (Mode::Move | Mode::Scale, Handle::Axis(i)) => {
                let a = *gizmo.axes.get(i)?;
                layout.tips.get(i).copied().flatten()?;
                drag.grab_t = axis_param(ray, gizmo.origin, a)?;
            }
            (Mode::Move, Handle::Plane(k)) => {
                let n = *gizmo.axes.get(k)?;
                if n.dot(toward_viewer).abs() < MIN_PLANE_COS {
                    return None;
                }
                drag.normal = n;
                drag.grab_point = plane_hit(ray, gizmo.origin, n)?;
            }
            (Mode::Move, Handle::View) => {
                drag.grab_point = plane_hit(ray, gizmo.origin, toward_viewer)?;
            }
            (Mode::Scale, Handle::Uniform) => {}
            (Mode::Rotate, Handle::Ring(k)) => {
                let n = *gizmo.axes.get(k)?;
                drag.axis = n;
                drag.turn = Some(if n.dot(toward_viewer).abs() >= MIN_PLANE_COS {
                    let hit = plane_hit(ray, gizmo.origin, n)?;
                    Turn::Plane {
                        last: hit - gizmo.origin,
                    }
                } else {
                    tangent_turn(&gizmo, k, &layout, camera, size, pixel)?
                });
            }
            (Mode::Rotate, Handle::ViewRing) => {
                let hit = plane_hit(ray, gizmo.origin, toward_viewer)?;
                drag.turn = Some(Turn::Plane {
                    last: hit - gizmo.origin,
                });
            }
            _ => return None,
        }
        Some(drag)
    }

    /// The handle being dragged.
    #[must_use]
    pub fn handle(&self) -> Handle {
        self.handle
    }

    /// The gizmo as it was when the drag started.
    #[must_use]
    pub fn gizmo(&self) -> Gizmo {
        self.gizmo
    }

    /// The change for the pointer at `pixel`, snapped to `steps` when given.
    /// `None` when the pointer's ray says nothing this frame (it runs along
    /// the axis or plane); the caller keeps the last change.
    pub fn update(
        &mut self,
        camera: &Camera,
        size: DVec2,
        pixel: DVec2,
        steps: Option<Steps>,
    ) -> Option<Change> {
        let ray = camera.ray_through(pixel, size)?;
        let g = self.gizmo;
        match (g.mode, self.handle) {
            (Mode::Move, Handle::Axis(i)) => {
                let a = *g.axes.get(i)?;
                let t = axis_param(ray, g.origin, a)?;
                let d = steps.map_or(t - self.grab_t, |s| snap(t - self.grab_t, s.move_mm));
                Some(Change::Move(a * d))
            }
            (Mode::Move, Handle::Plane(_) | Handle::View) => {
                let hit = plane_hit(ray, g.origin, self.normal)?;
                let mut d = hit - self.grab_point;
                d -= self.normal * d.dot(self.normal);
                if let Some(s) = steps {
                    d = g.axes.iter().map(|a| *a * snap(d.dot(*a), s.move_mm)).sum();
                }
                Some(Change::Move(d))
            }
            (Mode::Scale, Handle::Axis(i)) => {
                let a = *g.axes.get(i)?;
                let t = axis_param(ray, g.origin, a)?;
                // Grabbed close to the origin, a ratio would jump: measure
                // against a fifth of the axis instead.
                let floor = 0.2 * self.length;
                let base = if self.grab_t.abs() < floor {
                    floor.copysign(if self.grab_t == 0.0 { 1.0 } else { self.grab_t })
                } else {
                    self.grab_t
                };
                let f = clamp_scale(1.0 + (t - self.grab_t) / base, steps);
                let mut s = DVec3::ONE;
                s[i] = f;
                Some(Change::Scale(s))
            }
            (Mode::Scale, Handle::Uniform) => {
                let r0 = (self.press - self.centre).length();
                let f = if r0 >= 4.0 {
                    (pixel - self.centre).length() / r0
                } else {
                    ((pixel.x - self.press.x) / 100.0).exp()
                };
                Some(Change::Scale(DVec3::splat(clamp_scale(f, steps))))
            }
            (Mode::Rotate, Handle::Ring(_) | Handle::ViewRing) => {
                match self.turn? {
                    Turn::Plane { last } => {
                        let hit = plane_hit(ray, g.origin, self.axis)?;
                        let v = hit - g.origin;
                        if v.length_squared() < 1e-18 || last.length_squared() < 1e-18 {
                            return None;
                        }
                        self.angle += last.cross(v).dot(self.axis).atan2(last.dot(v));
                        self.turn = Some(Turn::Plane { last: v });
                    }
                    Turn::Tangent {
                        tangent,
                        px_per_rad,
                    } => {
                        self.angle = (pixel - self.press).dot(tangent) / px_per_rad;
                    }
                }
                let angle = steps.map_or(self.angle, |s| snap(self.angle, s.angle));
                Some(Change::Rotate {
                    axis: self.axis,
                    angle,
                })
            }
            _ => None,
        }
    }
}

/// A scale factor within [`MIN_SCALE`]…[`MAX_SCALE`], snapped when asked.
fn clamp_scale(f: f64, steps: Option<Steps>) -> f64 {
    let f = if f.is_finite() { f } else { 1.0 };
    let f = steps.map_or(f, |s| snap(f, s.scale));
    f.clamp(MIN_SCALE, MAX_SCALE)
}

/// The tangent turn of ring `k` grabbed at `pixel`: the screen direction
/// in which the ring's nearest point moves for a positive turn, and how
/// many pixels a radian is there.
fn tangent_turn(
    gizmo: &Gizmo,
    k: usize,
    layout: &Layout,
    camera: &Camera,
    size: DVec2,
    pixel: DVec2,
) -> Option<Turn> {
    let (i, j) = others(k);
    let n = gizmo.axes[k];
    // The ring point nearest the pointer on screen.
    let best = (0..RING_SAMPLES)
        .filter_map(|s| {
            let a = std::f64::consts::TAU * s as f64 / RING_SAMPLES as f64;
            let dir = gizmo.axes[i] * a.cos() + gizmo.axes[j] * a.sin();
            let p = gizmo.origin + dir * layout.length;
            camera
                .project(p, size)
                .map(|px| (dir, (px - pixel).length()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    let dir = best.0;
    let grabbed = gizmo.origin + dir * layout.length;
    let step = 0.05;
    let along = n.cross(dir) * layout.length * step;
    let p0 = camera.project(grabbed, size)?;
    let p1 = camera.project(grabbed + along, size)?;
    let screen = p1 - p0;
    let len = screen.length();
    if len < 1e-6 {
        return None;
    }
    Some(Turn::Tangent {
        tangent: screen / len,
        px_per_rad: len / step,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::camera::ViewPreset;
    use std::f64::consts::FRAC_PI_2;

    const SIZE: DVec2 = DVec2::new(1000.0, 800.0);

    fn top_camera() -> Camera {
        let mut c = Camera::default();
        c.target = DVec3::ZERO;
        c.set_preset(ViewPreset::Top);
        c
    }

    fn world_gizmo(mode: Mode) -> Gizmo {
        Gizmo {
            origin: DVec3::ZERO,
            axes: [DVec3::X, DVec3::Y, DVec3::Z],
            mode,
        }
    }

    fn close(a: f64, b: f64, tol: f64) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn the_layout_keeps_its_screen_size_and_hides_an_axis_at_the_viewer() {
        let cam = top_camera();
        let g = world_gizmo(Mode::Move);
        let l = g.layout(&cam, SIZE).unwrap();
        assert!((l.centre - SIZE / 2.0).length() < 1e-6, "{:?}", l.centre);
        // Top view: screen right = +Y, screen up = −X (so +X is down).
        let y = l.tips[1].unwrap() - l.centre;
        let x = l.tips[0].unwrap() - l.centre;
        assert!(close(y.x, AXIS_PX, 1e-6) && close(y.y, 0.0, 1e-6), "{y:?}");
        assert!(close(x.x, 0.0, 1e-6) && close(x.y, AXIS_PX, 1e-6), "{x:?}");
        assert!(l.tips[2].is_none(), "Z points at the viewer");
        // Only the XY plane faces the viewer.
        assert!(l.planes[2].is_some() && l.planes[0].is_none() && l.planes[1].is_none());
        // Zooming out keeps the screen size: the world length grows.
        let mut far = cam;
        far.zoom(2.0);
        let l2 = g.layout(&far, SIZE).unwrap();
        assert!(close(l2.length, l.length * 2.0, 1e-6));
    }

    #[test]
    fn handles_are_found_under_the_pointer() {
        let cam = top_camera();
        let c = SIZE / 2.0;
        let mv = world_gizmo(Mode::Move);
        let l = mv.layout(&cam, SIZE).unwrap();
        assert_eq!(mv.hit(&l, c + DVec2::new(3.0, 2.0)), Some(Handle::View));
        assert_eq!(mv.hit(&l, c + DVec2::new(70.0, 4.0)), Some(Handle::Axis(1)));
        assert_eq!(
            mv.hit(&l, c + DVec2::new(-3.0, 60.0)),
            Some(Handle::Axis(0))
        );
        assert_eq!(
            mv.hit(&l, c + DVec2::new(30.0, 30.0)),
            Some(Handle::Plane(2))
        );
        assert_eq!(mv.hit(&l, c + DVec2::new(-60.0, -60.0)), None);

        let rot = world_gizmo(Mode::Rotate);
        let l = rot.layout(&cam, SIZE).unwrap();
        let on_ring = c + DVec2::new(AXIS_PX, 0.0).rotate(DVec2::from_angle(0.7));
        assert_eq!(rot.hit(&l, on_ring), Some(Handle::Ring(2)));
        assert_eq!(
            rot.hit(&l, c + DVec2::new(0.0, -AXIS_PX * VIEW_RING - 2.0)),
            Some(Handle::ViewRing)
        );

        let sc = world_gizmo(Mode::Scale);
        let l = sc.layout(&cam, SIZE).unwrap();
        assert_eq!(sc.hit(&l, c), Some(Handle::Uniform));
        assert_eq!(sc.hit(&l, c + DVec2::new(50.0, 0.0)), Some(Handle::Axis(1)));
    }

    #[test]
    fn moving_along_an_axis_follows_the_pointer_and_snaps() {
        let cam = top_camera();
        let g = world_gizmo(Mode::Move);
        let l = g.layout(&cam, SIZE).unwrap();
        let c = SIZE / 2.0;
        let mut d = Drag::begin(g, Handle::Axis(1), &cam, SIZE, c + DVec2::new(60.0, 0.0)).unwrap();
        // 96 px further right is one axis length along +Y.
        let ch = d
            .update(&cam, SIZE, c + DVec2::new(60.0 + AXIS_PX, 0.0), None)
            .unwrap();
        let Change::Move(v) = ch else {
            panic!("{ch:?}")
        };
        assert!(
            close(v.y, l.length, 1e-6) && v.x == 0.0 && v.z == 0.0,
            "{v:?}"
        );
        // The pointer's sideways offset barely matters (the nearest point
        // of the axis to a slanted ray).
        let ch = d
            .update(&cam, SIZE, c + DVec2::new(60.0 + AXIS_PX, 25.0), None)
            .unwrap();
        let Change::Move(v) = ch else {
            panic!("{ch:?}")
        };
        assert!(close(v.y, l.length, 0.5), "{v:?}");
        // Snapped to 10 mm.
        let ch = d
            .update(
                &cam,
                SIZE,
                c + DVec2::new(60.0 + AXIS_PX, 0.0),
                Some(Steps::default()),
            )
            .unwrap();
        let Change::Move(v) = ch else {
            panic!("{ch:?}")
        };
        assert!(close(v.y, (l.length / 10.0).round() * 10.0, 1e-9), "{v:?}");
    }

    #[test]
    fn moving_in_a_plane_keeps_the_grabbed_point_under_the_pointer() {
        let mut cam = Camera::default();
        cam.target = DVec3::new(300.0, -200.0, 100.0);
        cam.set_preset(ViewPreset::Iso);
        let g = Gizmo {
            origin: DVec3::new(300.0, -200.0, 100.0),
            axes: [DVec3::X, DVec3::Y, DVec3::Z],
            mode: Mode::Move,
        };
        let l = g.layout(&cam, SIZE).unwrap();
        let quad = l.planes[2].unwrap();
        let press = (quad[0] + quad[2]) / 2.0;
        assert_eq!(g.hit(&l, press), Some(Handle::Plane(2)));
        let mut d = Drag::begin(g, Handle::Plane(2), &cam, SIZE, press).unwrap();
        let to = press + DVec2::new(140.0, -55.0);
        let Some(Change::Move(v)) = d.update(&cam, SIZE, to, None) else {
            panic!()
        };
        assert!(v.z.abs() < 1e-9, "stays in the XY plane: {v:?}");
        // The grabbed point, moved by v, projects onto the pointer.
        let grabbed = plane_hit(cam.ray_through(press, SIZE).unwrap(), g.origin, DVec3::Z).unwrap();
        let back = cam.project(grabbed + v, SIZE).unwrap();
        assert!((back - to).length() < 1e-6, "{back:?} vs {to:?}");
    }

    #[test]
    fn turning_a_ring_follows_the_angle_and_snaps() {
        let cam = top_camera();
        let g = world_gizmo(Mode::Rotate);
        let c = SIZE / 2.0;
        // Grab the Z ring on +Y (screen right), drag to −X (screen up):
        // +Y → −X is +90° about Z.
        let mut d =
            Drag::begin(g, Handle::Ring(2), &cam, SIZE, c + DVec2::new(AXIS_PX, 0.0)).unwrap();
        let Some(Change::Rotate { axis, angle }) =
            d.update(&cam, SIZE, c + DVec2::new(0.0, -AXIS_PX), None)
        else {
            panic!()
        };
        assert_eq!(axis, DVec3::Z);
        assert!(close(angle, FRAC_PI_2, 1e-9), "{}", angle.to_degrees());
        // Further on to 128° in two steps accumulates; snapped to 15° it
        // reads 135°.
        let at = |deg: f64| {
            let a = deg.to_radians();
            // Screen angle: +Y is screen right, −X screen up.
            c + DVec2::new(a.cos(), -a.sin()) * AXIS_PX
        };
        d.update(&cam, SIZE, at(110.0), None);
        let Some(Change::Rotate { angle, .. }) = d.update(&cam, SIZE, at(128.0), None) else {
            panic!()
        };
        assert!(close(angle.to_degrees(), 128.0, 1e-6));
        let Some(Change::Rotate { angle, .. }) =
            d.update(&cam, SIZE, at(128.0), Some(Steps::default()))
        else {
            panic!()
        };
        assert!(close(angle.to_degrees(), 135.0, 1e-9));
    }

    #[test]
    fn an_edge_on_ring_turns_by_its_tangent() {
        let cam = top_camera();
        let g = world_gizmo(Mode::Rotate);
        let l = g.layout(&cam, SIZE).unwrap();
        // The X ring (in the YZ plane) is edge-on from the top: a line
        // along screen X through the centre. Dragging along it turns it.
        let press = l.centre + DVec2::new(AXIS_PX * 0.5, 0.0);
        assert_eq!(g.hit(&l, press), Some(Handle::Ring(0)));
        let mut d = Drag::begin(g, Handle::Ring(0), &cam, SIZE, press).unwrap();
        let Some(Change::Rotate { axis, angle }) =
            d.update(&cam, SIZE, press + DVec2::new(30.0, 0.0), None)
        else {
            panic!()
        };
        assert_eq!(axis, DVec3::X);
        assert!(angle.abs() > 0.05 && angle.is_finite(), "{angle}");
        // Back to the press: no turn.
        let Some(Change::Rotate { angle, .. }) = d.update(&cam, SIZE, press, None) else {
            panic!()
        };
        assert!(angle.abs() < 1e-12);
    }

    #[test]
    fn scaling_along_an_axis_and_uniformly() {
        let cam = top_camera();
        let g = world_gizmo(Mode::Scale);
        let c = SIZE / 2.0;
        let mut d = Drag::begin(g, Handle::Axis(1), &cam, SIZE, c + DVec2::new(50.0, 0.0)).unwrap();
        let Some(Change::Scale(s)) = d.update(&cam, SIZE, c + DVec2::new(100.0, 0.0), None) else {
            panic!()
        };
        assert!(close(s.y, 2.0, 1e-9) && s.x == 1.0 && s.z == 1.0, "{s:?}");
        // Past the origin is clamped, never a mirror.
        let Some(Change::Scale(s)) = d.update(&cam, SIZE, c - DVec2::new(100.0, 0.0), None) else {
            panic!()
        };
        assert_eq!(s.y, MIN_SCALE);

        let mut u = Drag::begin(g, Handle::Uniform, &cam, SIZE, c + DVec2::new(6.0, 0.0)).unwrap();
        let Some(Change::Scale(s)) = u.update(&cam, SIZE, c + DVec2::new(15.0, 0.0), None) else {
            panic!()
        };
        assert!(close(s.x, 2.5, 1e-9) && s.x == s.y && s.y == s.z, "{s:?}");
        let Some(Change::Scale(s)) = u.update(
            &cam,
            SIZE,
            c + DVec2::new(15.0, 0.0),
            Some(Steps {
                scale: 1.0,
                ..Steps::default()
            }),
        ) else {
            panic!()
        };
        assert_eq!(s, DVec3::splat(3.0));
    }

    #[test]
    fn a_turn_moves_the_subject_about_the_gizmo_origin() {
        let pose = Pose {
            translation: DVec3::new(100.0, 0.0, 0.0),
            rotation: DQuat::IDENTITY,
        };
        let turned = Change::Rotate {
            axis: DVec3::Z,
            angle: FRAC_PI_2,
        }
        .apply(pose, DVec3::ZERO);
        assert!((turned.translation - DVec3::new(0.0, 100.0, 0.0)).length() < 1e-9);
        assert!(
            turned
                .rotation
                .angle_between(DQuat::from_rotation_z(FRAC_PI_2))
                < 1e-7
        );
        let moved = Change::Move(DVec3::new(1.0, 2.0, 3.0)).apply(pose, DVec3::ZERO);
        assert_eq!(moved.translation, DVec3::new(101.0, 2.0, 3.0));
        assert_eq!(
            Change::Scale(DVec3::splat(2.0)).apply(pose, DVec3::ZERO),
            pose
        );
        assert!(Change::Move(DVec3::ZERO).is_identity());
    }

    #[test]
    fn a_handle_of_another_mode_or_an_axis_at_the_viewer_cannot_be_dragged() {
        let cam = top_camera();
        let c = SIZE / 2.0;
        let g = world_gizmo(Mode::Move);
        assert!(Drag::begin(g, Handle::Ring(2), &cam, SIZE, c).is_none());
        assert!(Drag::begin(g, Handle::Axis(2), &cam, SIZE, c).is_none());
        assert!(Drag::begin(g, Handle::Plane(0), &cam, SIZE, c).is_none());
    }
}
