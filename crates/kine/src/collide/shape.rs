//! Convex shapes as support functions: polytopes, placed polytopes and
//! single triangles.
//!
//! GJK needs only "the point of the shape furthest along a direction", so a
//! convex solid is stored as its vertices and nothing else: no hull is
//! computed, no faces are kept.

use super::aabb::Aabb;
use glam::DVec3;
use station_model::mesh::Mesh;
use station_model::scene::Pose;

/// A convex set, as GJK sees it.
pub trait Support {
    /// A point of the set furthest along `d` (any one of them when several
    /// tie). `d` need not be a unit vector.
    fn support(&self, d: DVec3) -> DVec3;
    /// Some point of the set, the same one on every call.
    fn any_point(&self) -> DVec3;
}

/// The vertex of `verts` furthest along `d`; ties keep the lowest index,
/// and so does a zero or NaN direction. `None` for no vertices.
fn furthest(verts: &[DVec3], d: DVec3) -> Option<DVec3> {
    let (&first, rest) = verts.split_first()?;
    let mut best = first;
    let mut best_dot = d.dot(first);
    for &v in rest {
        let dot = d.dot(v);
        if dot > best_dot {
            best_dot = dot;
            best = v;
        }
    }
    Some(best)
}

/// The convex hull of a set of points, stored as the points themselves.
///
/// A robot link or a tool is a union of these, one per primitive (box,
/// frustum); a hull of the whole link would fill its concave gaps.
#[derive(Debug, Clone, PartialEq)]
pub struct ConvexPolytope {
    /// Never empty, every coordinate finite.
    verts: Vec<DVec3>,
    aabb: Aabb,
}

impl ConvexPolytope {
    /// The hull of `points` (mm). `None` for no points or a non-finite
    /// coordinate. One point is a point shape and two are a segment; both
    /// are valid.
    #[must_use]
    pub fn new(points: Vec<DVec3>) -> Option<Self> {
        if points.iter().any(|p| !p.is_finite()) {
            return None;
        }
        let aabb = Aabb::from_points(points.iter().copied())?;
        Some(Self {
            verts: points,
            aabb,
        })
    }

    /// The hull of every vertex of `mesh`, widened from `f32`. `None` for
    /// a mesh without vertices. Meant for convex primitives (a box, a
    /// frustum): a mesh that is not convex gets its dents filled.
    #[must_use]
    pub fn from_mesh(mesh: &Mesh) -> Option<Self> {
        Self::new(mesh.positions().iter().map(|p| p.as_dvec3()).collect())
    }

    /// The vertex furthest along `d`: the argmax of `d · v`, the lowest
    /// index on a tie (and for a zero or NaN direction).
    #[must_use]
    pub fn support(&self, d: DVec3) -> DVec3 {
        furthest(&self.verts, d).unwrap_or(DVec3::ZERO)
    }

    /// The box around the vertices, in the polytope's own frame.
    #[must_use]
    pub fn aabb(&self) -> Aabb {
        self.aabb
    }

    /// The points the polytope was built from.
    #[must_use]
    pub fn vertices(&self) -> &[DVec3] {
        &self.verts
    }
}

impl Support for ConvexPolytope {
    fn support(&self, d: DVec3) -> DVec3 {
        Self::support(self, d)
    }

    fn any_point(&self) -> DVec3 {
        self.verts.first().copied().unwrap_or(DVec3::ZERO)
    }
}

/// A polytope under a rigid pose: `pose` maps the polytope's frame into
/// the frame the query is made in.
#[derive(Debug, Clone, Copy)]
pub struct Placed<'a> {
    /// The shape, in its own frame.
    pub shape: &'a ConvexPolytope,
    /// Where it stands.
    pub pose: Pose,
}

impl Placed<'_> {
    /// The exact box around the placed polytope: six support calls, along
    /// ±X, ±Y and ±Z.
    #[must_use]
    pub fn aabb(&self) -> Aabb {
        let hi = |axis: DVec3| Support::support(self, axis).dot(axis);
        let lo = |axis: DVec3| Support::support(self, -axis).dot(axis);
        Aabb {
            min: DVec3::new(lo(DVec3::X), lo(DVec3::Y), lo(DVec3::Z)),
            max: DVec3::new(hi(DVec3::X), hi(DVec3::Y), hi(DVec3::Z)),
        }
    }
}

impl Support for Placed<'_> {
    fn support(&self, d: DVec3) -> DVec3 {
        let local = self.pose.rotation.inverse() * d;
        self.pose.transform_point(self.shape.support(local))
    }

    fn any_point(&self) -> DVec3 {
        self.pose.transform_point(Support::any_point(self.shape))
    }
}

/// A triangle as a three-point polytope. A mesh part is a union of these.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tri(pub [DVec3; 3]);

impl Tri {
    /// The box around the three corners.
    #[must_use]
    pub fn aabb(&self) -> Aabb {
        let [a, b, c] = self.0;
        Aabb {
            min: a.min(b).min(c),
            max: a.max(b).max(c),
        }
    }
}

impl Support for Tri {
    fn support(&self, d: DVec3) -> DVec3 {
        furthest(&self.0, d).unwrap_or(DVec3::ZERO)
    }

    fn any_point(&self) -> DVec3 {
        let [a, _, _] = self.0;
        a
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use glam::{DQuat, Vec3};

    fn unit_box() -> ConvexPolytope {
        ConvexPolytope::from_mesh(&Mesh::cuboid(Vec3::ZERO, Vec3::new(1.0, 2.0, 3.0))).unwrap()
    }

    #[test]
    fn polytope_refuses_nothing_and_non_finite_points() {
        assert!(ConvexPolytope::new(Vec::new()).is_none());
        assert!(ConvexPolytope::new(vec![DVec3::ZERO, DVec3::new(f64::NAN, 0.0, 0.0)]).is_none());
        assert!(ConvexPolytope::new(vec![DVec3::new(0.0, f64::INFINITY, 0.0)]).is_none());
        assert!(ConvexPolytope::from_mesh(&Mesh::default()).is_none());
        // One point and two points are shapes.
        let p = ConvexPolytope::new(vec![DVec3::new(1.0, 2.0, 3.0)]).unwrap();
        assert_eq!(p.support(DVec3::X), DVec3::new(1.0, 2.0, 3.0));
        assert_eq!(p.aabb().min, p.aabb().max);
    }

    #[test]
    fn support_is_the_furthest_vertex_and_ties_take_the_lowest_index() {
        let b = unit_box();
        assert_eq!(b.vertices().len(), 8);
        assert_eq!(b.aabb().min, DVec3::ZERO);
        assert_eq!(b.aabb().max, DVec3::new(1.0, 2.0, 3.0));
        assert_eq!(
            b.support(DVec3::new(1.0, 1.0, 1.0)),
            DVec3::new(1.0, 2.0, 3.0)
        );
        assert_eq!(
            b.support(DVec3::new(-1.0, 0.5, -0.1)),
            DVec3::new(0.0, 2.0, 0.0)
        );
        // Along +X four vertices tie: the first of them in vertex order.
        let tie = b.support(DVec3::X);
        let first = b.vertices().iter().copied().find(|v| v.x == 1.0).unwrap();
        assert_eq!(tie, first);
        // A zero or NaN direction gives the first vertex, never a panic.
        assert_eq!(b.support(DVec3::ZERO), b.vertices()[0]);
        assert_eq!(b.support(DVec3::NAN), b.vertices()[0]);
        assert_eq!(Support::any_point(&b), b.vertices()[0]);
    }

    #[test]
    fn placed_support_follows_the_pose() {
        let b = unit_box();
        // A quarter turn about Z then a shift: (x, y, z) -> (-y, x, z) + t.
        let pose = Pose {
            translation: DVec3::new(100.0, 200.0, 300.0),
            rotation: DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2),
        };
        let placed = Placed { shape: &b, pose };
        // Furthest along world +X is the box's -Y side, y = 0: x_world = 100.
        let s = placed.support(DVec3::new(1.0, 0.1, 0.1));
        assert!(
            (s - DVec3::new(100.0, 201.0, 303.0)).length() < 1e-12,
            "{s}"
        );
        let s = placed.support(DVec3::new(-1.0, -0.1, -0.1));
        assert!((s - DVec3::new(98.0, 200.0, 300.0)).length() < 1e-12, "{s}");
        let bb = placed.aabb();
        assert!((bb.min - DVec3::new(98.0, 200.0, 300.0)).length() < 1e-12);
        assert!((bb.max - DVec3::new(100.0, 201.0, 303.0)).length() < 1e-12);
        assert!((placed.any_point() - pose.transform_point(b.vertices()[0])).length() < 1e-12);
        // Under any pose the support point is a moved vertex and no moved
        // vertex is further along the direction.
        let pose = Pose {
            translation: DVec3::new(-5.0, 7.0, 11.0),
            rotation: DQuat::from_axis_angle(DVec3::new(0.3, -0.5, 0.8).normalize(), 1.1),
        };
        let placed = Placed { shape: &b, pose };
        for d in [
            DVec3::X,
            DVec3::NEG_Y,
            DVec3::new(0.2, 0.9, -0.4),
            DVec3::new(-3.0, 0.1, 2.0),
        ] {
            let s = placed.support(d);
            let moved: Vec<DVec3> = b
                .vertices()
                .iter()
                .map(|&v| pose.transform_point(v))
                .collect();
            assert!(moved.iter().any(|m| (*m - s).length() < 1e-12));
            assert!(moved.iter().all(|m| d.dot(*m) <= d.dot(s) + 1e-9));
        }
    }

    #[test]
    fn triangle_support_and_box() {
        let t = Tri([
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(4.0, 0.0, 0.0),
            DVec3::new(0.0, 3.0, 1.0),
        ]);
        assert_eq!(t.support(DVec3::X), DVec3::new(4.0, 0.0, 0.0));
        assert_eq!(t.support(DVec3::Z), DVec3::new(0.0, 3.0, 1.0));
        // -Z ties between the first two corners: the first.
        assert_eq!(t.support(DVec3::NEG_Z), DVec3::ZERO);
        assert_eq!(t.any_point(), DVec3::ZERO);
        assert_eq!(t.aabb().min, DVec3::ZERO);
        assert_eq!(t.aabb().max, DVec3::new(4.0, 3.0, 1.0));
    }
}
