//! Test-only helpers of the collision module: brute-force oracles that
//! share no code with GJK, small shape builders and random input.
//!
//! The oracle for two small convex shapes (a tetrahedron, a triangle, a
//! segment or a point) has two halves:
//!
//! - [`Solid::feature_distance`]: the smallest distance between a vertex
//!   of one and a face of the other (Ericson's closest point on a
//!   triangle) and between two edges (closest points of two segments).
//!   That is the true distance whenever the shapes are apart.
//! - [`Solid::sat_gap`]: the separating-axis test over the face normals of
//!   both shapes and the cross products of their edges. A positive gap on
//!   any axis proves the shapes apart. When the shapes together span all
//!   three dimensions these axes are complete, so a negative gap on all of
//!   them proves an overlap; when they do not (two shapes in one plane),
//!   the plane's normal is always among the axes and its gap is zero, so
//!   the test never claims an overlap it cannot prove.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::scene::{BodyKey, MovingBody, StaticBody};
use super::shape::{ConvexPolytope, Tri};
use super::sweep::Sample;
use super::trimesh::TriMesh;
use crate::model::RobotModel;
use glam::{DQuat, DVec3, Vec3};
use proptest::prelude::*;
use station_model::mesh::Mesh;
use station_model::scene::Pose;
use std::sync::Arc;

/// The point of segment `ab` nearest `p`.
pub(crate) fn closest_on_segment(p: DVec3, a: DVec3, b: DVec3) -> DVec3 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 == 0.0 {
        return a;
    }
    a + ab * ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
}

/// The point of triangle `abc` nearest `p`: Ericson, "Real-Time Collision
/// Detection", section 5.1.5 (Voronoi regions of the vertices, the edges
/// and the face). A triangle without area ends in the edge cases; the face
/// case is only taken when its three weights are positive, so the result
/// is always a point of the triangle.
pub(crate) fn closest_on_triangle(p: DVec3, a: DVec3, b: DVec3, c: DVec3) -> DVec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 && d1 - d3 > 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 && d2 - d6 > 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 && (d4 - d3) + (d5 - d6) > 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    if va > 0.0 && vb > 0.0 && vc > 0.0 {
        let denom = 1.0 / (va + vb + vc);
        return a + ab * (vb * denom) + ac * (vc * denom);
    }
    // Rounding on a sliver left no region: the nearest of the three edges.
    let mut best = closest_on_segment(p, a, b);
    for q in [closest_on_segment(p, b, c), closest_on_segment(p, c, a)] {
        if (q - p).length_squared() < (best - p).length_squared() {
            best = q;
        }
    }
    best
}

/// Distance from `p` to triangle `abc`, never above the truth even on a
/// sliver: the smaller of Ericson's answer and the three edges.
pub(crate) fn point_triangle_distance(p: DVec3, a: DVec3, b: DVec3, c: DVec3) -> f64 {
    let mut d = (closest_on_triangle(p, a, b, c) - p).length();
    for (u, v) in [(a, b), (b, c), (c, a)] {
        d = d.min((closest_on_segment(p, u, v) - p).length());
    }
    d
}

/// `p` lies on segment `ab` within `tol`.
pub(crate) fn on_segment(p: DVec3, a: DVec3, b: DVec3, tol: f64) -> bool {
    (closest_on_segment(p, a, b) - p).length() <= tol
}

/// `p` lies on triangle `abc` within `tol`.
pub(crate) fn on_triangle(p: DVec3, a: DVec3, b: DVec3, c: DVec3, tol: f64) -> bool {
    point_triangle_distance(p, a, b, c) <= tol
}

/// The nearest points of segments `p1 q1` and `p2 q2`: Ericson, section
/// 5.1.9. Either segment may be a single point.
pub(crate) fn seg_seg(p1: DVec3, q1: DVec3, p2: DVec3, q2: DVec3) -> (DVec3, DVec3) {
    let (d1, d2, r) = (q1 - p1, q2 - p2, p1 - p2);
    let (a, e, f) = (d1.dot(d1), d2.dot(d2), d2.dot(r));
    if a == 0.0 && e == 0.0 {
        return (p1, p2);
    }
    let (s, t);
    if a == 0.0 {
        s = 0.0;
        t = (f / e).clamp(0.0, 1.0);
    } else {
        let c = d1.dot(r);
        if e == 0.0 {
            t = 0.0;
            s = (-c / a).clamp(0.0, 1.0);
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let s0 = if denom > 0.0 {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let t0 = (b * s0 + f) / e;
            if t0 < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t0 > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            } else {
                t = t0;
                s = s0;
            }
        }
    }
    (p1 + d1 * s, p2 + d2 * t)
}

/// Distance between two segments: the closest-points routine, and the
/// four end-to-segment distances as a guard for nearly parallel segments
/// (where the nearest pair always includes an end).
pub(crate) fn segment_distance(p1: DVec3, q1: DVec3, p2: DVec3, q2: DVec3) -> f64 {
    let (x, y) = seg_seg(p1, q1, p2, q2);
    let mut d = (x - y).length();
    for (p, a, b) in [(p1, p2, q2), (q1, p2, q2), (p2, p1, q1), (q2, p1, q1)] {
        d = d.min((closest_on_segment(p, a, b) - p).length());
    }
    d
}

/// A box as a polytope, corners given in `f64`.
pub(crate) fn cuboid(min: [f64; 3], max: [f64; 3]) -> ConvexPolytope {
    let mut pts = Vec::with_capacity(8);
    for i in 0..8 {
        pts.push(DVec3::new(
            if i & 1 == 0 { min[0] } else { max[0] },
            if i & 2 == 0 { min[1] } else { max[1] },
            if i & 4 == 0 { min[2] } else { max[2] },
        ));
    }
    ConvexPolytope::new(pts).unwrap()
}

/// A frustum along +Z from the origin, as the robot's link shells are
/// built: the vertices of [`Mesh::capped_cylinder`].
pub(crate) fn prism(r0: f32, r1: f32, height: f32, segments: u32) -> ConvexPolytope {
    let mesh = Mesh::capped_cylinder(Vec3::ZERO, Vec3::new(0.0, 0.0, height), r0, r1, segments);
    ConvexPolytope::from_mesh(&mesh).unwrap()
}

/// A frustum along +Z from the origin with `sides` sides, built in `f64`
/// so that its two caps are exactly flat, and the same solid cut into
/// tetrahedra for the oracle: one wedge per side between the axis and two
/// neighbouring corners of each ring, each wedge as three tetrahedra.
///
/// (The `f32` vertices of [`prism`] are not exactly flat on the caps, so
/// the hull GJK sees and the wedges would differ by about 1e-5 mm there.)
pub(crate) fn frustum(r0: f64, r1: f64, height: f64, sides: usize) -> (ConvexPolytope, Vec<Solid>) {
    #[allow(clippy::cast_precision_loss)]
    let ring = |r: f64, z: f64| -> Vec<DVec3> {
        (0..sides)
            .map(|k| {
                let a = std::f64::consts::TAU * (k as f64) / (sides as f64);
                DVec3::new(r * a.cos(), r * a.sin(), z)
            })
            .collect()
    };
    let (bottom, top) = (ring(r0, 0.0), ring(r1, height));
    let (c0, c1) = (DVec3::ZERO, DVec3::new(0.0, 0.0, height));
    let mut pieces = Vec::with_capacity(3 * sides);
    for k in 0..sides {
        let k1 = (k + 1) % sides;
        let (b0, d0, b1, d1) = (bottom[k], bottom[k1], top[k], top[k1]);
        pieces.push(Solid::new(vec![c0, b0, d0, c1]));
        pieces.push(Solid::new(vec![b0, d0, c1, b1]));
        pieces.push(Solid::new(vec![d0, c1, b1, d1]));
    }
    // The two centres lie on the caps; they are listed as the mesh
    // primitive lists them.
    let mut points = bottom;
    points.extend(top);
    points.extend([c0, c1]);
    (ConvexPolytope::new(points).unwrap(), pieces)
}

/// A small fixed-seed generator for deterministic batteries (a 64-bit
/// linear congruential generator with Knuth's MMIX constants).
pub(crate) struct Lcg(u64);

impl Lcg {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// A number in `[-1, 1)`.
    pub(crate) fn unit(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        #[allow(clippy::cast_precision_loss)]
        let x = (self.0 >> 11) as f64 / (1_u64 << 53) as f64;
        2.0 * x - 1.0
    }

    /// A vector in the cube of half-size `r`.
    pub(crate) fn vec(&mut self, r: f64) -> DVec3 {
        DVec3::new(self.unit(), self.unit(), self.unit()) * r
    }

    /// A pose: any rotation, a translation in the cube of half-size `t`.
    pub(crate) fn pose(&mut self, t: f64) -> Pose {
        let axis = self.vec(1.0).try_normalize().unwrap_or(DVec3::X);
        Pose {
            translation: self.vec(t),
            rotation: DQuat::from_axis_angle(axis, self.unit() * std::f64::consts::PI),
        }
    }
}

/// A point, a segment, a triangle or a tetrahedron, as the oracle sees it.
#[derive(Debug, Clone)]
pub(crate) struct Solid {
    pts: Vec<DVec3>,
}

impl Solid {
    /// From 1 to 4 points.
    pub(crate) fn new(pts: Vec<DVec3>) -> Self {
        assert!((1..=4).contains(&pts.len()));
        Self { pts }
    }

    pub(crate) fn points(&self) -> &[DVec3] {
        &self.pts
    }

    pub(crate) fn polytope(&self) -> ConvexPolytope {
        ConvexPolytope::new(self.pts.clone()).unwrap()
    }

    pub(crate) fn as_tri(&self) -> Option<Tri> {
        match *self.pts.as_slice() {
            [a, b, c] => Some(Tri([a, b, c])),
            _ => None,
        }
    }

    pub(crate) fn scaled(&self, f: f64) -> Self {
        Self::new(self.pts.iter().map(|p| *p * f).collect())
    }

    pub(crate) fn moved(&self, pose: &Pose) -> Self {
        Self::new(self.pts.iter().map(|p| pose.transform_point(*p)).collect())
    }

    /// Every pair of vertices; a single point is one edge without length.
    fn edges(&self) -> Vec<(DVec3, DVec3)> {
        let n = self.pts.len();
        if n == 1 {
            return vec![(self.pts[0], self.pts[0])];
        }
        let mut out = Vec::new();
        for i in 0..n {
            for j in (i + 1)..n {
                out.push((self.pts[i], self.pts[j]));
            }
        }
        out
    }

    /// Every triple of vertices (4 for a tetrahedron, 1 for a triangle).
    fn faces(&self) -> Vec<[DVec3; 3]> {
        let n = self.pts.len();
        let mut out = Vec::new();
        for i in 0..n {
            for j in (i + 1)..n {
                for k in (j + 1)..n {
                    out.push([self.pts[i], self.pts[j], self.pts[k]]);
                }
            }
        }
        out
    }

    /// The smallest distance between the features of the two shapes:
    /// vertex against face both ways, and edge against edge. The true
    /// distance when the shapes are apart; positive for a shape that
    /// pierces the other or lies inside it (see [`Self::sat_gap`]).
    pub(crate) fn feature_distance(&self, other: &Self) -> f64 {
        let mut d = f64::INFINITY;
        for (x, y) in [(self, other), (other, self)] {
            for &v in &x.pts {
                for [a, b, c] in y.faces() {
                    d = d.min(point_triangle_distance(v, a, b, c));
                }
            }
        }
        for (p1, q1) in self.edges() {
            for (p2, q2) in other.edges() {
                d = d.min(segment_distance(p1, q1, p2, q2));
            }
        }
        d
    }

    /// The separating-axis test: the largest gap between the two shapes'
    /// shadows over the face normals of both and the cross products of
    /// their edges. Positive: apart (by at least that much). Negative:
    /// the shadows overlap on every axis by at least that much. `None`
    /// when the shapes give no axis (points, parallel segments).
    pub(crate) fn sat_gap(&self, other: &Self) -> Option<f64> {
        let mut axes: Vec<DVec3> = Vec::new();
        let mut push = |u: DVec3, v: DVec3| {
            let n = u.cross(v);
            // Parallel vectors (to 1e-9 rad) give a direction of pure
            // rounding noise: no axis.
            if n.length_squared() > 1e-18 * u.length_squared() * v.length_squared() {
                axes.push(n.normalize());
            }
        };
        for s in [self, other] {
            for [a, b, c] in s.faces() {
                push(b - a, c - a);
            }
        }
        for (p1, q1) in self.edges() {
            for (p2, q2) in other.edges() {
                push(q1 - p1, q2 - p2);
            }
        }
        let shadow = |s: &Self, axis: DVec3| {
            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            for p in &s.pts {
                lo = lo.min(axis.dot(*p));
                hi = hi.max(axis.dot(*p));
            }
            (lo, hi)
        };
        axes.iter()
            .map(|&axis| {
                let (a_lo, a_hi) = shadow(self, axis);
                let (b_lo, b_hi) = shadow(other, axis);
                (a_lo - b_hi).max(b_lo - a_hi)
            })
            .reduce(f64::max)
    }

    /// `p` is a point of the shape, within `tol`.
    pub(crate) fn holds(&self, p: DVec3, tol: f64) -> bool {
        match *self.pts.as_slice() {
            [a] => (p - a).length() <= tol,
            [a, b] => on_segment(p, a, b, tol),
            [a, b, c] => on_triangle(p, a, b, c, tol),
            [a, b, c, d] => {
                let faces = [(a, b, c, d), (a, b, d, c), (a, c, d, b), (b, c, d, a)];
                // On a face, or on the inner side of all four.
                faces
                    .iter()
                    .any(|&(u, v, w, _)| on_triangle(p, u, v, w, tol))
                    || faces.iter().all(|&(u, v, w, opposite)| {
                        let n = (v - u).cross(w - u);
                        n.dot(opposite - u) * n.dot(p - u) > 0.0
                    })
            }
            _ => false,
        }
    }
}

/// The bodies of the scripted interference scene
/// (`docs/plan/m3-collision.md`): one box per link of the IRB 4600 at the
/// zero pose in robot-base coordinates, and a tool box given in the flange
/// frame (x and y -20..20, z 0..300), which comes out as x 1580..1880,
/// y -20..20, z 1745..1785.
pub(crate) fn scripted_bodies(model: &RobotModel) -> Vec<MovingBody> {
    let links: [([f64; 3], [f64; 3]); 6] = [
        ([-200.0, -200.0, 380.0], [300.0, 200.0, 600.0]),
        ([70.0, -150.0, 400.0], [280.0, 150.0, 1700.0]),
        ([70.0, -120.0, 1480.0], [460.0, 120.0, 1860.0]),
        ([430.0, -100.0, 1680.0], [1460.0, 100.0, 1850.0]),
        ([1380.0, -60.0, 1700.0], [1555.0, 60.0, 1830.0]),
        ([1552.0, -63.0, 1702.0], [1580.0, 63.0, 1828.0]),
    ];
    let mut bodies: Vec<MovingBody> = (1_u8..)
        .zip(links)
        .map(|(k, (min, max))| MovingBody::link(k, vec![cuboid(min, max)]))
        .collect();
    bodies.push(MovingBody::tool(
        model,
        &[cuboid([-20.0, -20.0, 0.0], [20.0, 20.0, 300.0])],
    ));
    bodies
}

/// A part: the box between two corners, as a closed mesh at the world
/// origin, named `Object(id)`.
pub(crate) fn box_part(id: u64, min: [f32; 3], max: [f32; 3]) -> StaticBody {
    let mesh = Mesh::cuboid(Vec3::from_array(min), Vec3::from_array(max));
    StaticBody {
        key: BodyKey::Object(id),
        mesh: Arc::new(TriMesh::new(Arc::new(mesh)).unwrap()),
        world: Pose::IDENTITY,
    }
}

/// The scripted scene's wall: x 0..3000, z 0..2500, y from `y0` to `y1`.
pub(crate) fn wall_part(id: u64, y0: f32, y1: f32) -> StaticBody {
    box_part(id, [0.0, y0, 0.0], [3000.0, y1, 2500.0])
}

/// A run in which only axis 1 turns, at `rate` rad/s from 0, sampled
/// every `dt` seconds up to `t_end`.
pub(crate) fn axis1_run(rate: f64, t_end: f64, dt: f64) -> Vec<Sample> {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    let n = (t_end / dt).round() as usize;
    (0..=n)
        .map(|i| {
            #[allow(clippy::cast_precision_loss)]
            let t = t_end * (i as f64) / (n as f64);
            Sample {
                t,
                joints: [rate * t, 0.0, 0.0, 0.0, 0.0, 0.0],
            }
        })
        .collect()
}

/// A coordinate triple in ±2.5: anywhere, or on a grid of 0.5 (so that
/// touching, coplanar and parallel shapes are common).
fn arb_point() -> impl Strategy<Value = (DVec3, DVec3, bool)> {
    (
        (-2.5_f64..2.5, -2.5_f64..2.5, -2.5_f64..2.5),
        (-5_i32..=5, -5_i32..=5, -5_i32..=5),
        any::<bool>(),
    )
        .prop_map(|(c, g, pick)| {
            (
                DVec3::new(c.0, c.1, c.2),
                DVec3::new(f64::from(g.0), f64::from(g.1), f64::from(g.2)) * 0.5,
                pick,
            )
        })
}

/// The eight corners of the box between two points (bit 0 = x, bit 1 = y,
/// bit 2 = z; a set bit takes the max side). The box may be flat.
pub(crate) fn box_corners(p: DVec3, q: DVec3) -> [DVec3; 8] {
    let (min, max) = (p.min(q), p.max(q));
    let mut out = [DVec3::ZERO; 8];
    for (i, corner) in out.iter_mut().enumerate() {
        *corner = DVec3::new(
            if i & 1 == 0 { min.x } else { max.x },
            if i & 2 == 0 { min.y } else { max.y },
            if i & 4 == 0 { min.z } else { max.z },
        );
    }
    out
}

/// The separating-axis test for two boxes, an oracle that shares nothing
/// with GJK: the largest gap between the boxes' shadows over their 15
/// axes (three face normals each, nine edge cross products). Positive
/// when the boxes are apart (and then never above their distance),
/// negative when they overlap. Corners as [`box_corners`] orders them,
/// under any rigid pose.
pub(crate) fn box_gap(a: &[DVec3; 8], b: &[DVec3; 8]) -> f64 {
    let edges = |c: &[DVec3; 8]| [c[1] - c[0], c[2] - c[0], c[4] - c[0]];
    let (ea, eb) = (edges(a), edges(b));
    let mut axes: Vec<DVec3> = ea.iter().chain(&eb).map(|e| e.normalize()).collect();
    for u in ea {
        for v in eb {
            // Parallel edges give no axis of their own.
            if let Some(n) = u.cross(v).try_normalize() {
                axes.push(n);
            }
        }
    }
    let shadow = |c: &[DVec3; 8], axis: DVec3| {
        c.iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(axis.dot(*p)), hi.max(axis.dot(*p)))
            })
    };
    axes.iter()
        .map(|&axis| {
            let ((a_lo, a_hi), (b_lo, b_hi)) = (shadow(a, axis), shadow(b, axis));
            (a_lo - b_hi).max(b_lo - a_hi)
        })
        .fold(f64::NEG_INFINITY, f64::max)
}

/// A box (corners as [`box_corners`] orders them, under any rigid pose)
/// cut into six tetrahedra around its diagonal from corner 0 to corner 7:
/// each walks from 0 to 7 flipping one bit at a time. Their union is the
/// box, so the box's distance to anything is the smallest of theirs.
pub(crate) fn box_tetrahedra(corners: &[DVec3; 8]) -> Vec<Solid> {
    [[1, 3], [2, 3], [2, 6], [4, 6], [4, 5], [1, 5]]
        .iter()
        .map(|&[a, b]| Solid::new(vec![corners[0], corners[a], corners[b], corners[7]]))
        .collect()
}

/// Two opposite corners of a box within ±2.5 mm: anywhere, or on the 0.5
/// grid (so faces line up with other shapes' faces).
pub(crate) fn arb_box() -> impl Strategy<Value = (DVec3, DVec3)> {
    (arb_point(), arb_point(), any::<bool>()).prop_map(
        |(p, q, grid)| {
            if grid { (p.1, q.1) } else { (p.0, q.0) }
        },
    )
}

/// A point, segment, triangle or tetrahedron within ±2.5 mm: all its
/// corners anywhere, all on the 0.5 grid, or a mix.
pub(crate) fn arb_solid() -> impl Strategy<Value = Solid> {
    (1_usize..=4, 0_u8..3, prop::collection::vec(arb_point(), 4)).prop_map(|(n, mode, pts)| {
        Solid::new(
            pts.into_iter()
                .take(n)
                .map(|(anywhere, grid, pick)| match mode {
                    0 => anywhere,
                    1 => grid,
                    _ if pick => anywhere,
                    _ => grid,
                })
                .collect(),
        )
    })
}

/// A rigid pose: any rotation, a translation within ±`t` mm per axis.
pub(crate) fn arb_pose(t: f64) -> impl Strategy<Value = Pose> {
    (
        (-1.0_f64..1.0, -1.0_f64..1.0, -1.0_f64..1.0),
        -std::f64::consts::PI..std::f64::consts::PI,
        (-1.0_f64..1.0, -1.0_f64..1.0, -1.0_f64..1.0),
    )
        .prop_map(move |(axis, angle, shift)| Pose {
            translation: DVec3::new(shift.0, shift.1, shift.2) * t,
            rotation: DQuat::from_axis_angle(
                DVec3::new(axis.0, axis.1, axis.2)
                    .try_normalize()
                    .unwrap_or(DVec3::Z),
                angle,
            ),
        })
}
