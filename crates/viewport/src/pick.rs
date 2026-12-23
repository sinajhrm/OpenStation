//! Ray picking: ray–triangle, ray–box, ray–mesh and ray–station queries.
//!
//! Triangles are hit from both sides (CAD exports often have inconsistent
//! winding); reported normals are flipped to face the ray origin, so snapped
//! targets orient consistently whichever way the mesh was wound.

use crate::camera::Ray;
use glam::DVec3;
use station_model::mesh::{Aabb, Mesh};
use station_model::scene::{ObjectId, Station};

/// Parallel-ray rejection threshold for the triangle test.
const EPS: f64 = 1e-12;

/// A hit on a mesh, in the mesh's local frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshHit {
    /// Index of the hit triangle.
    pub triangle: usize,
    /// Ray parameter of the hit (distance along a unit ray).
    pub t: f64,
    /// Barycentric weights `(w0, w1, w2)` of the triangle's corners.
    pub barycentric: DVec3,
    /// The hit point.
    pub point: DVec3,
}

/// A hit on a station object, with world-frame results.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneHit {
    /// The object that was hit.
    pub object: ObjectId,
    /// The hit in the object's mesh frame.
    pub local: MeshHit,
    /// The hit point in the world frame.
    pub point: DVec3,
    /// Unit face normal in the world frame, facing the ray origin.
    pub normal: DVec3,
    /// World-space distance from the ray origin.
    pub distance: f64,
}

/// Möller–Trumbore, two-sided. Returns `(t, u, v)` where `u`, `v` are the
/// barycentric weights of `b` and `c`; only hits with `t ≥ 0` count.
#[must_use]
pub fn ray_triangle(ray: Ray, a: DVec3, b: DVec3, c: DVec3) -> Option<(f64, f64, f64)> {
    let e1 = b - a;
    let e2 = c - a;
    let p = ray.dir.cross(e2);
    let det = e1.dot(p);
    if det.abs() < EPS * e1.length() * e2.length() || det == 0.0 {
        return None; // parallel or degenerate
    }
    let inv = 1.0 / det;
    let s = ray.origin - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = ray.dir.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t >= 0.0).then_some((t, u, v))
}

/// Slab test. Returns the `(enter, exit)` parameters, clamped to `t ≥ 0`.
#[must_use]
pub fn ray_aabb(ray: Ray, aabb: Aabb) -> Option<(f64, f64)> {
    let min = aabb.min.as_dvec3();
    let max = aabb.max.as_dvec3();
    let mut t0 = 0.0f64;
    let mut t1 = f64::INFINITY;
    for axis in 0..3 {
        let o = ray.origin[axis];
        let d = ray.dir[axis];
        if d.abs() < EPS {
            if o < min[axis] || o > max[axis] {
                return None;
            }
            continue;
        }
        let a = (min[axis] - o) / d;
        let b = (max[axis] - o) / d;
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
        if t0 > t1 {
            return None;
        }
    }
    Some((t0, t1))
}

/// The nearest hit of a ray (in the mesh's frame) on a mesh.
#[must_use]
pub fn ray_mesh(ray: Ray, mesh: &Mesh) -> Option<MeshHit> {
    let bounds = mesh.bounds()?;
    ray_aabb(ray, bounds)?;
    let mut best: Option<MeshHit> = None;
    for i in 0..mesh.triangle_count() {
        let Some([a, b, c]) = mesh.triangle(i) else {
            continue;
        };
        let Some((t, u, v)) = ray_triangle(ray, a.as_dvec3(), b.as_dvec3(), c.as_dvec3()) else {
            continue;
        };
        if best.is_none_or(|h| t < h.t) {
            best = Some(MeshHit {
                triangle: i,
                t,
                barycentric: DVec3::new(1.0 - u - v, u, v),
                point: ray.at(t),
            });
        }
    }
    best
}

/// The nearest visible object hit by a world-space ray.
#[must_use]
pub fn pick(station: &Station, ray: Ray) -> Option<SceneHit> {
    let mut best: Option<SceneHit> = None;
    for obj in station.objects().iter().filter(|o| o.display.visible) {
        let Some(mesh) = obj.mesh.and_then(|m| station.mesh(m)) else {
            continue;
        };
        let Some(world) = station.world_pose(obj.id) else {
            continue;
        };
        // Cheap reject in world space before touching triangles.
        if let Some(wb) = station.world_bounds(obj.id)
            && ray_aabb(ray, wb).is_none_or(|(enter, _)| best.is_some_and(|b| enter > b.distance))
        {
            continue;
        }
        // Rigid poses preserve length, so local t equals world distance.
        let inv = world.inverse();
        let local_ray = Ray {
            origin: inv.transform_point(ray.origin),
            dir: inv.rotation * ray.dir,
        };
        let Some(hit) = ray_mesh(local_ray, mesh) else {
            continue;
        };
        if best.is_some_and(|b| hit.t >= b.distance) {
            continue;
        }
        let Some([a, b, c]) = mesh.triangle(hit.triangle) else {
            continue;
        };
        let local_normal = (b - a).cross(c - a).as_dvec3().normalize_or_zero();
        let mut normal = world.rotation * local_normal;
        if normal.dot(ray.dir) > 0.0 {
            normal = -normal;
        }
        best = Some(SceneHit {
            object: obj.id,
            local: hit,
            point: world.transform_point(hit.point),
            normal,
            distance: hit.t,
        });
    }
    best
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use glam::{DQuat, Vec3};
    use proptest::prelude::*;
    use station_model::scene::{ObjectKind, Pose};

    fn down_ray(x: f64, y: f64) -> Ray {
        Ray {
            origin: DVec3::new(x, y, 1000.0),
            dir: DVec3::NEG_Z,
        }
    }

    #[test]
    fn triangle_hit_both_sides_and_misses() {
        let (a, b, c) = (DVec3::ZERO, DVec3::X * 10.0, DVec3::Y * 10.0);
        let (t, u, v) = ray_triangle(down_ray(2.0, 3.0), a, b, c).unwrap();
        assert!((t - 1000.0).abs() < 1e-9 && (u - 0.2).abs() < 1e-12 && (v - 0.3).abs() < 1e-12);
        // Back side.
        let up = Ray {
            origin: DVec3::new(2.0, 3.0, -5.0),
            dir: DVec3::Z,
        };
        assert!(ray_triangle(up, a, b, c).is_some());
        // Outside, behind, parallel.
        assert!(ray_triangle(down_ray(9.0, 9.0), a, b, c).is_none());
        let away = Ray {
            origin: DVec3::new(2.0, 3.0, 5.0),
            dir: DVec3::Z,
        };
        assert!(ray_triangle(away, a, b, c).is_none());
        let flat = Ray {
            origin: DVec3::new(-5.0, 1.0, 0.0),
            dir: DVec3::X,
        };
        assert!(ray_triangle(flat, a, b, c).is_none());
    }

    #[test]
    fn aabb_slab_test() {
        let b = Aabb {
            min: Vec3::ZERO,
            max: Vec3::splat(10.0),
        };
        assert_eq!(ray_aabb(down_ray(5.0, 5.0), b), Some((990.0, 1000.0)));
        assert!(ray_aabb(down_ray(11.0, 5.0), b).is_none());
        // Origin inside: enter clamps to 0.
        let inside = Ray {
            origin: DVec3::splat(5.0),
            dir: DVec3::X,
        };
        assert_eq!(ray_aabb(inside, b), Some((0.0, 5.0)));
    }

    #[test]
    fn pick_returns_the_nearest_visible_object_with_world_results() {
        let mut s = Station::new();
        let m = s.add_mesh(Mesh::cuboid(Vec3::ZERO, Vec3::splat(100.0)));
        let low = s
            .add_object("low", ObjectKind::Part, Pose::IDENTITY, Some(m))
            .unwrap();
        let high = s
            .add_object(
                "high",
                ObjectKind::Part,
                Pose::from_translation(DVec3::new(0.0, 0.0, 300.0)),
                Some(m),
            )
            .unwrap();
        let hit = pick(&s, down_ray(50.0, 50.0)).unwrap();
        assert_eq!(hit.object, high);
        assert!((hit.point - DVec3::new(50.0, 50.0, 400.0)).length() < 1e-9);
        assert!((hit.normal - DVec3::Z).length() < 1e-12);
        assert!((hit.distance - 600.0).abs() < 1e-9);
        s.object_mut(high).unwrap().display.visible = false;
        assert_eq!(pick(&s, down_ray(50.0, 50.0)).unwrap().object, low);
        assert!(pick(&s, down_ray(500.0, 50.0)).is_none());
    }

    #[test]
    fn pick_respects_rotated_poses() {
        let mut s = Station::new();
        let m = s.add_mesh(Mesh::cuboid(Vec3::ZERO, Vec3::new(100.0, 10.0, 10.0)));
        // Rotate the long bar +90° about Z: it now extends along +Y.
        let id = s
            .add_object(
                "bar",
                ObjectKind::Part,
                Pose {
                    translation: DVec3::ZERO,
                    rotation: DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2),
                },
                Some(m),
            )
            .unwrap();
        let hit = pick(&s, down_ray(-5.0, 80.0)).unwrap();
        assert_eq!(hit.object, id);
        assert!((hit.point - DVec3::new(-5.0, 80.0, 10.0)).length() < 1e-9);
        assert!(pick(&s, down_ray(80.0, -5.0)).is_none());
    }

    proptest! {
        /// Any point inside a triangle, approached from above, is hit at
        /// exactly that point with matching barycentrics.
        #[test]
        fn interior_points_are_hit_exactly(u in 0.01f64..0.98, v in 0.01f64..0.98) {
            prop_assume!(u + v < 0.99);
            let (a, b, c) = (DVec3::new(1.0, 2.0, 3.0), DVec3::new(40.0, 5.0, 3.0), DVec3::new(10.0, 50.0, 3.0));
            let p = a + (b - a) * u + (c - a) * v;
            let ray = Ray { origin: p + DVec3::Z * 100.0, dir: DVec3::NEG_Z };
            let (t, hu, hv) = ray_triangle(ray, a, b, c).expect("hit");
            prop_assert!((ray.at(t) - p).length() < 1e-9);
            prop_assert!((hu - u).abs() < 1e-9 && (hv - v).abs() < 1e-9);
        }
    }
}
