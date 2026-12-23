//! Picking a part's edge curve under the pointer (paths from edges).
//!
//! Every visible part's curves ([`station_model::curves::Curves`]) are
//! projected to the screen; the curve passing nearest the pointer, within a
//! few pixels, wins. A curve point hidden behind a surface the pointer's
//! ray hits first is skipped, so the back edges of a part are not picked
//! through it.

use crate::camera::Camera;
use crate::pick;
use glam::{DVec2, DVec3};
use station_model::curves::Curves;
use station_model::scene::{ObjectId, ObjectKind, Station};
use std::collections::HashMap;

/// A curve under the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurveHit {
    /// The part.
    pub object: ObjectId,
    /// The curve's index in the part's [`Curves`].
    pub curve: usize,
    /// The point on the curve nearest the pointer, world frame.
    pub point: DVec3,
    /// Its distance from the pointer, pixels.
    pub pixels: f64,
    /// The normal of the surface the pointer's ray hit (facing the
    /// viewer), when it hit one: which side of the edge is meant.
    pub surface: Option<DVec3>,
}

/// The curve nearest `pixel` within `max_px`, over every visible part
/// whose mesh has curves in `curves` (keyed by mesh index). Robots and
/// tools are skipped.
#[must_use]
pub fn pick_curve(
    station: &Station,
    curves: &HashMap<usize, Curves>,
    camera: &Camera,
    pixel: DVec2,
    size: DVec2,
    max_px: f64,
) -> Option<CurveHit> {
    let ray = camera.ray_through(pixel, size)?;
    let hit = pick::pick(station, ray);
    let limit = hit.map(|h| h.distance + (h.distance * 0.004).max(2.0));
    let mut best: Option<CurveHit> = None;
    for obj in station.objects() {
        if !obj.display.visible
            || matches!(
                obj.kind,
                ObjectKind::Robot | ObjectKind::RobotLink | ObjectKind::Tool
            )
        {
            continue;
        }
        let Some(mesh) = obj.mesh else { continue };
        let Some(set) = curves.get(&mesh.0) else {
            continue;
        };
        let Some(world) = station.world_pose(obj.id) else {
            continue;
        };
        for (ci, curve) in set.curves.iter().enumerate() {
            for (a, b) in curve.segments() {
                let (wa, wb) = (world.transform_point(a), world.transform_point(b));
                let (Some(sa), Some(sb)) = (camera.project(wa, size), camera.project(wb, size))
                else {
                    continue;
                };
                let d = sb - sa;
                let l2 = d.length_squared();
                let u = if l2 > 0.0 {
                    ((pixel - sa).dot(d) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let px = (sa + d * u).distance(pixel);
                if px > max_px || best.is_some_and(|b| px >= b.pixels) {
                    continue;
                }
                // Perspective bends the screen fraction: take the point of
                // the segment nearest the pointer's ray in 3D.
                let point =
                    nearest_to_ray(wa, wb, ray.origin, ray.dir).unwrap_or(wa + (wb - wa) * u);
                if let Some(limit) = limit
                    && (point - ray.origin).dot(ray.dir) > limit
                {
                    continue;
                }
                best = Some(CurveHit {
                    object: obj.id,
                    curve: ci,
                    point,
                    pixels: px,
                    surface: hit.map(|h| h.normal),
                });
            }
        }
    }
    best
}

/// The point of segment `a`–`b` nearest the line through `o` along the
/// unit `dir`; `None` when they are parallel.
fn nearest_to_ray(a: DVec3, b: DVec3, o: DVec3, dir: DVec3) -> Option<DVec3> {
    let d1 = b - a;
    let r = a - o;
    let a11 = d1.dot(d1);
    let a12 = d1.dot(dir);
    let denom = a11 - a12 * a12;
    if denom <= 1e-12 * a11.max(1.0) {
        return None;
    }
    let s = ((a12 * dir.dot(r) - d1.dot(r)) / denom).clamp(0.0, 1.0);
    Some(a + d1 * s)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use station_model::scene::Pose;
    use station_model::shapes::ShapeSpec;

    /// A 100 mm cube at the origin and a camera looking down at it.
    fn setup() -> (Station, HashMap<usize, Curves>, Camera, ObjectId) {
        let shape = ShapeSpec::Box {
            size: DVec3::splat(100.0),
        }
        .build()
        .unwrap();
        let mut s = Station::new();
        let curves = Curves::build(&shape.mesh, &shape.circles);
        let m = s.add_mesh_with_circles(shape.mesh, shape.circles);
        let id = s
            .add_object("Box", ObjectKind::Part, Pose::IDENTITY, Some(m))
            .unwrap();
        let mut cam = Camera::default();
        cam.set_preset(crate::camera::ViewPreset::Iso);
        cam.fit(s.visible_bounds().unwrap(), 1.0);
        (s, HashMap::from([(m.0, curves)]), cam, id)
    }

    #[test]
    fn picks_the_visible_top_edge_and_not_the_hidden_one() {
        let (s, curves, cam, id) = setup();
        let size = DVec2::new(800.0, 800.0);
        // Aim at the middle of the top edge along x at y = 100, z = 100 (on
        // the far side of the top face from the iso eye, still visible).
        let target = DVec3::new(50.0, 100.0, 100.0);
        let px = cam.project(target, size).unwrap();
        let hit = pick_curve(&s, &curves, &cam, px, size, 6.0).unwrap();
        assert_eq!(hit.object, id);
        assert!(hit.point.distance(target) < 2.0, "{:?}", hit.point);
        // The edge between the two faces turned away from the eye (x along
        // y = 0, z = 0) is hidden: aiming at it picks nothing on it.
        let hidden = DVec3::new(50.0, 0.0, 0.0);
        let px = cam.project(hidden, size).unwrap();
        if let Some(h) = pick_curve(&s, &curves, &cam, px, size, 3.0) {
            assert!(h.point.distance(hidden) > 5.0, "{:?}", h.point);
        }
        // Far from every edge: nothing.
        assert!(pick_curve(&s, &curves, &cam, DVec2::new(5.0, 5.0), size, 6.0).is_none());
    }
}
