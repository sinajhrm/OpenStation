//! Triangle-mesh parts, exact: every triangle is a convex set tested with
//! GJK, found through the mesh's own shared BVH.
//!
//! A part is neither hulled (a hull fills holes and pockets, so a torch
//! through a hole would collide) nor decomposed into convex pieces (that
//! adds or removes material). Triangles see only the surface, so a shape
//! wholly inside a closed part touches none of them; [`TriMesh::contains`]
//! answers that case by ray parity.
//!
//! Vertices stay `f32` in the shared [`Mesh`]; the three corners of a
//! triangle are widened to `f64` when it is tested, and no `f64` copy of
//! the mesh is kept. Everything here is in the mesh's own frame: the
//! caller places its shape into that frame.

use super::aabb::{Aabb, F32_PAD_MM};
use super::gjk;
use super::shape::{Placed, Support, Tri};
use glam::DVec3;
use station_model::bvh::Bvh;
use station_model::mesh::Mesh;
use std::cell::Cell;
use std::fmt;
use std::sync::Arc;

/// Margin (mm) taken off a box gap measured in a polytope's own frame
/// ([`TriMesh::distance_to_placed`]): moving a box into that frame rounds
/// by about 1e-12 mm at robot size, and a gap must never come out above
/// the true distance.
const OWN_FRAME_PAD_MM: f64 = 1e-9;

// ASSUMPTION: the margins of the inside test below are OpenStation's
// choices (the collision brief gives the two 1e-9 mm values; the relative
// margin, the parallel limit and the four directions are added here). They
// go into `docs/decisions.md` with the collision assumptions.

/// Ray hits nearer than this (mm) are the query point lying on the
/// surface; they are not counted.
const RAY_START_EPS_MM: f64 = 1e-9;
/// A ray that passes this close (mm) to a triangle's edge is not trusted:
/// the two triangles sharing the edge could both count it, or neither.
const RAY_EDGE_EPS_MM: f64 = 1e-9;
/// The same margin as a share of the triangle (barycentric weight), so
/// large triangles far from the origin keep a margin above rounding.
const RAY_EDGE_EPS_REL: f64 = 1e-9;
/// A ray within this sine of a triangle's plane is treated as parallel.
const RAY_PARALLEL_EPS: f64 = 1e-12;

/// The directions [`TriMesh::contains`] casts along, tried in order until
/// one gives a clean count. None is axis-aligned or lies in a plane of
/// symmetry, so the edges of boxes, plates and cylinders are not hit
/// exactly. Each component is a short binary fraction (exact in `f32`),
/// so a test can put a mesh vertex exactly on a ray. They point roughly to
/// the corners of a tetrahedron.
const RAY_DIRS: [[f64; 3]; 4] = [
    [0.5625, 0.593_75, 0.578_125],
    [-0.640_625, -0.531_25, 0.554_687_5],
    [-0.546_875, 0.609_375, -0.574_218_75],
    [0.597_656_25, -0.554_687_5, -0.578_125],
];

/// A triangle mesh ready for collision queries: the shared mesh, its
/// cached BVH and whether it is closed.
#[derive(Clone)]
pub struct TriMesh {
    mesh: Arc<Mesh>,
    bvh: Arc<Bvh>,
    closed: bool,
    aabb: Aabb,
}

/// The answer of [`TriMesh::distance_to`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshDistance {
    /// A lower bound of the distance between the shape and the mesh (mm):
    /// never above the true distance. 0 when they touch.
    pub distance: f64,
    /// The nearest point found on the mesh; NaN when no triangle was found
    /// below the query's `upper`.
    pub on_mesh: DVec3,
    /// The nearest point found on the shape; NaN like `on_mesh`.
    pub on_shape: DVec3,
    /// The triangle `on_mesh` lies on, or [`MeshDistance::NO_TRIANGLE`].
    pub triangle: u32,
}

impl MeshDistance {
    /// `triangle` when the query stopped at its `upper` without a triangle.
    pub const NO_TRIANGLE: u32 = u32::MAX;

    /// A triangle was found below the query's `upper`, so the witness
    /// points are real.
    #[must_use]
    pub fn found(&self) -> bool {
        self.triangle != Self::NO_TRIANGLE
    }
}

/// What a ray does at one triangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RayHit {
    /// It does not cross the triangle (or starts on it).
    Miss,
    /// It crosses the triangle well inside.
    Clean,
    /// It passes at an edge or runs in the triangle's plane: this cast
    /// cannot be counted.
    Unsure,
}

/// Every undirected edge is used by exactly two triangles (edges compared
/// by vertex index, so faces that do not share their vertices are open).
/// A triangle that names a vertex twice makes the mesh open.
fn is_closed(triangles: &[[u32; 3]]) -> bool {
    let mut keys: Vec<u64> = Vec::with_capacity(triangles.len() * 3);
    for &[a, b, c] in triangles {
        for (p, q) in [(a, b), (b, c), (c, a)] {
            if p == q {
                return false;
            }
            keys.push((u64::from(p.min(q)) << 32) | u64::from(p.max(q)));
        }
    }
    keys.sort_unstable();
    !keys.is_empty() && keys.chunk_by(|x, y| x == y).all(|run| run.len() == 2)
}

/// Whether the ray from `p` with per-axis reciprocal direction `inv`
/// (every component finite) reaches the box.
fn ray_enters(p: DVec3, inv: DVec3, b: &Aabb) -> bool {
    let t1 = (b.min - p) * inv;
    let t2 = (b.max - p) * inv;
    let near = t1.min(t2).max_element();
    let far = t1.max(t2).min_element();
    far >= near.max(0.0)
}

/// The ray from `p` along the unit vector `d` against one triangle
/// (Möller-Trumbore in `f64`, with a margin at the edges).
fn ray_triangle(p: DVec3, d: DVec3, tri: &Tri) -> RayHit {
    let [a, b, c] = tri.0;
    let (e1, e2) = (b - a, c - a);
    let n = e1.cross(e2);
    let area2 = n.length();
    if area2 <= 0.0 || !area2.is_finite() {
        // No area: nothing to cross. A ray through such a sliver is at
        // the edges of its neighbours, which report it.
        return RayHit::Miss;
    }
    let s = p - a;
    let h = d.cross(e2);
    let det = e1.dot(h);
    if det.abs() <= RAY_PARALLEL_EPS * area2 {
        // Parallel to the plane: a miss unless the ray runs in it.
        return if (s.dot(n) / area2).abs() <= RAY_START_EPS_MM {
            RayHit::Unsure
        } else {
            RayHit::Miss
        };
    }
    let f = 1.0 / det;
    let u = f * s.dot(h);
    let q = s.cross(e1);
    let v = f * d.dot(q);
    let t = f * e2.dot(q);
    if !(u.is_finite() && v.is_finite() && t.is_finite()) {
        return RayHit::Miss;
    }
    // Weight of each corner, with the length of the edge opposite it: the
    // weight times `area2 / edge` is the distance to that edge.
    let mut near_edge = false;
    for (weight, edge) in [
        (1.0 - u - v, (c - b).length()),
        (u, e2.length()),
        (v, e1.length()),
    ] {
        let band = RAY_EDGE_EPS_REL.max(RAY_EDGE_EPS_MM * edge / area2);
        if weight < -band {
            return RayHit::Miss;
        }
        near_edge |= weight < band;
    }
    if t <= RAY_START_EPS_MM {
        // Behind the start, or the start lies on the surface.
        RayHit::Miss
    } else if near_edge {
        RayHit::Unsure
    } else {
        RayHit::Clean
    }
}

impl TriMesh {
    /// Wraps a mesh for collision queries. `None` when it has no
    /// triangles. Takes the mesh's cached BVH (built here on first use)
    /// and works out whether the mesh is closed, `O(n log n)`.
    #[must_use]
    pub fn new(mesh: Arc<Mesh>) -> Option<Self> {
        if mesh.triangle_count() == 0 {
            return None;
        }
        let positions = mesh.positions();
        let aabb = Aabb::from_points(
            mesh.triangles()
                .iter()
                .flatten()
                .filter_map(|&i| positions.get(i as usize))
                .map(|p| p.as_dvec3()),
        )?;
        let bvh = mesh.bvh();
        let closed = is_closed(mesh.triangles());
        Some(Self {
            mesh,
            bvh,
            closed,
            aabb,
        })
    }

    /// The mesh the queries run on.
    #[must_use]
    pub fn mesh(&self) -> &Arc<Mesh> {
        &self.mesh
    }

    /// The box around every triangle, in the mesh's frame.
    #[must_use]
    pub fn aabb(&self) -> Aabb {
        self.aabb
    }

    /// Number of triangles.
    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.mesh.triangle_count()
    }

    /// Triangle `i` with its corners widened to `f64`.
    #[must_use]
    pub fn triangle(&self, i: u32) -> Option<Tri> {
        self.mesh
            .triangle(i as usize)
            .map(|corners| Tri(corners.map(|p| p.as_dvec3())))
    }

    /// Every undirected edge is shared by exactly two triangles, so the
    /// mesh bounds a volume and [`Self::contains`] means something.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// The broad phase: appends to `out` every triangle that may reach
    /// into `b` (given in the mesh's frame). A superset: no triangle whose
    /// own box overlaps `b` is left out. Nothing appended means nothing of
    /// the mesh is in the box.
    pub fn query_aabb(&self, b: &Aabb, out: &mut Vec<u32>) {
        let (min, max) = b.to_f32_padded(F32_PAD_MM);
        self.bvh.query_aabb(min, max, out);
    }

    /// Whether `p` (mesh frame) is inside the closed mesh, by ray parity.
    /// Always `false` for an open mesh and for a non-finite point. A point
    /// on the surface may come out either way; pair this with a distance
    /// test, as the in-contact rule does.
    ///
    /// A cast that passes within 1e-9 of a triangle edge is thrown away
    /// and the next of four fixed directions is tried. If all four are
    /// thrown away the answer is `false`.
    #[must_use]
    pub fn contains(&self, p: DVec3) -> bool {
        if !self.closed || !p.is_finite() {
            return false;
        }
        RAY_DIRS
            .iter()
            .find_map(|d| self.ray_parity(p, DVec3::from_array(*d).normalize()))
            .unwrap_or(false)
    }

    /// One cast from `p` along the unit vector `d`: `Some(odd)` for a
    /// clean count of crossings, `None` when a crossing was at an edge.
    ///
    /// The walk uses the BVH's nearest-first traversal with a bound of 0
    /// for a node box the ray enters and +∞ otherwise, and a visitor that
    /// always answers +∞: every box on the ray is visited, every other box
    /// is skipped. An unsure crossing answers -∞, which ends the walk.
    fn ray_parity(&self, p: DVec3, d: DVec3) -> Option<bool> {
        let inv = d.recip();
        let mut crossings = 0_u32;
        let mut unsure = false;
        self.bvh.for_each_near(
            f64::INFINITY,
            |lo, hi| {
                let node = Aabb::from_f32(lo, hi).inflate(F32_PAD_MM);
                if ray_enters(p, inv, &node) {
                    0.0
                } else {
                    f64::INFINITY
                }
            },
            |t| {
                match self.triangle(t).map(|tri| ray_triangle(p, d, &tri)) {
                    Some(RayHit::Clean) => crossings += 1,
                    Some(RayHit::Unsure) => unsure = true,
                    Some(RayHit::Miss) | None => {}
                }
                if unsure {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                }
            },
        );
        (!unsure).then_some(crossings % 2 == 1)
    }

    /// A lower bound of the distance from the convex shape `s` to the
    /// mesh, with the nearest points. `s` is given in the mesh's frame and
    /// `s_aabb` is a box that holds it.
    ///
    /// Contract (conservative advancement depends on it): `distance` is
    /// never above the true distance. When some triangle is nearer than
    /// `upper`, the result is GJK's lower bound for the nearest triangle
    /// (within 1e-12 relative of its distance on a normal GJK exit), with
    /// the witness points and the triangle's index; 0.0 when they touch.
    /// Otherwise the walk stops early and returns `upper` itself, a valid
    /// lower bound, with [`MeshDistance::NO_TRIANGLE`] and NaN witnesses.
    /// A NaN `upper` means no limit; a negative one is taken as 0.
    #[must_use]
    pub fn distance_to(&self, s: &impl Support, s_aabb: &Aabb, upper: f64) -> MeshDistance {
        let upper = if upper.is_nan() {
            f64::INFINITY
        } else {
            upper.max(0.0)
        };
        let mut out = MeshDistance {
            distance: upper,
            on_mesh: DVec3::NAN,
            on_shape: DVec3::NAN,
            triangle: MeshDistance::NO_TRIANGLE,
        };
        self.bvh.for_each_near(
            upper,
            |lo, hi| Aabb::from_f32(lo, hi).inflate(F32_PAD_MM).distance(s_aabb),
            |t| {
                let Some(tri) = self.triangle(t) else {
                    return out.distance;
                };
                // The triangle's own box is a cheaper bound than GJK.
                if tri.aabb().distance(s_aabb) >= out.distance {
                    return out.distance;
                }
                let r = gjk::distance(s, &tri);
                if r.lower_bound < out.distance {
                    out = MeshDistance {
                        distance: r.lower_bound,
                        on_mesh: r.on_b,
                        on_shape: r.on_a,
                        triangle: t,
                    };
                }
                out.distance
            },
        );
        out
    }
}

impl TriMesh {
    /// [`Self::distance_to`] for a polytope under a pose (given in the
    /// mesh's frame), with the same contract and a sharper search.
    ///
    /// A long piece that lies askew has a box in the mesh's frame that is
    /// mostly empty, and every triangle in that box would get a GJK query.
    /// Here a part of the mesh is also left out when it is further than
    /// the best distance so far from the polytope's own box, measured in
    /// the polytope's frame (a rigid move keeps distances, so that gap is
    /// never above the true distance either). For a box-shaped piece that
    /// is the piece itself.
    #[must_use]
    pub fn distance_to_placed(&self, placed: &Placed<'_>, upper: f64) -> MeshDistance {
        let upper = if upper.is_nan() {
            f64::INFINITY
        } else {
            upper.max(0.0)
        };
        let frame_box = placed.aabb();
        let own_box = placed.shape.aabb();
        let to_own = placed.pose.inverse();
        // The gap to the polytope's own box of something that `held`
        // holds, less a margin far above the rounding of the move.
        let own_gap = |held: &Aabb| (held.distance(&own_box) - OWN_FRAME_PAD_MM).max(0.0);
        let best = Cell::new(upper);
        let mut out = MeshDistance {
            distance: upper,
            on_mesh: DVec3::NAN,
            on_shape: DVec3::NAN,
            triangle: MeshDistance::NO_TRIANGLE,
        };
        self.bvh.for_each_near(
            upper,
            |lo, hi| {
                let node = Aabb::from_f32(lo, hi).inflate(F32_PAD_MM);
                let gap = node.distance(&frame_box);
                if gap >= best.get() {
                    gap
                } else {
                    gap.max(own_gap(&node.transformed(&to_own)))
                }
            },
            |t| {
                let Some(tri) = self.triangle(t) else {
                    return out.distance;
                };
                if tri.aabb().distance(&frame_box) >= out.distance {
                    return out.distance;
                }
                let [a, b, c] = tri.0.map(|p| to_own.transform_point(p));
                let in_own = Aabb {
                    min: a.min(b).min(c),
                    max: a.max(b).max(c),
                };
                if own_gap(&in_own) >= out.distance {
                    return out.distance;
                }
                let r = gjk::distance(placed, &tri);
                if r.lower_bound < out.distance {
                    out = MeshDistance {
                        distance: r.lower_bound,
                        on_mesh: r.on_b,
                        on_shape: r.on_a,
                        triangle: t,
                    };
                    best.set(out.distance);
                }
                out.distance
            },
        );
        out
    }
}

impl fmt::Debug for TriMesh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TriMesh")
            .field("triangles", &self.mesh.triangle_count())
            .field("closed", &self.closed)
            .field("aabb", &self.aabb)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::super::shape::Placed;
    use super::super::testkit::{Lcg, Solid, arb_pose, arb_solid, cuboid, on_triangle, prism};
    use super::*;
    use glam::{DQuat, Vec3};
    use proptest::prelude::*;
    use station_model::scene::Pose;

    fn tm(mesh: Mesh) -> TriMesh {
        TriMesh::new(Arc::new(mesh)).unwrap()
    }

    fn dir(i: usize) -> DVec3 {
        DVec3::from_array(RAY_DIRS[i]).normalize()
    }

    /// GJK walks of this test so far that ran into the iteration cap, the
    /// ones inside `distance_to` included (its answer does not carry their
    /// iteration counts). A test reads it before its queries and requires
    /// the same value after them.
    fn cap_hits() -> u64 {
        gjk::cap_hits_on_this_thread()
    }

    /// A square plate (side `2 * half`, centred on the Z axis, from z = 0
    /// to `thickness`) with a through hole: a regular `n`-gon of radius
    /// `hole_r` with a corner on +X. `n` must be a multiple of 8 so the
    /// outer ring has the square's corners. A closed mesh.
    fn plate_with_hole(half: f32, hole_r: f32, thickness: f32, n: u32) -> Mesh {
        assert!(n.is_multiple_of(8));
        let mut positions = Vec::new();
        for z in [thickness, 0.0] {
            for ring in 0..2 {
                for i in 0..n {
                    #[allow(clippy::cast_precision_loss)]
                    let a = std::f32::consts::TAU * (i as f32) / (n as f32);
                    let (s, c) = a.sin_cos();
                    let r = if ring == 0 {
                        half / c.abs().max(s.abs())
                    } else {
                        hole_r
                    };
                    positions.push(Vec3::new(r * c, r * s, z));
                }
            }
        }
        // Rings: outer top, inner top, outer bottom, inner bottom.
        let (ot, it, ob, ib) = (0, n, 2 * n, 3 * n);
        let mut triangles = Vec::new();
        for i in 0..n {
            let j = (i + 1) % n;
            triangles.extend([
                [ot + i, ot + j, it + j],
                [ot + i, it + j, it + i],
                [ob + i, ib + j, ob + j],
                [ob + i, ib + i, ib + j],
                [ot + i, ob + i, ob + j],
                [ot + i, ob + j, ot + j],
                [it + i, it + j, ib + j],
                [it + i, ib + j, ib + i],
            ]);
        }
        Mesh::new(positions, triangles).unwrap()
    }

    /// Inside the regular `n`-gon of radius `r` with a corner on +X, by
    /// `margin` or more (negative: outside by that much or more).
    fn polygon_margin(x: f64, y: f64, r: f64, n: u32) -> f64 {
        let sector = std::f64::consts::TAU / f64::from(n);
        let phi = y.atan2(x).rem_euclid(sector) - sector / 2.0;
        r * (sector / 2.0).cos() - x.hypot(y) * phi.cos()
    }

    #[test]
    fn empty_mesh_is_refused() {
        assert!(TriMesh::new(Arc::new(Mesh::default())).is_none());
        // Vertices but no triangle.
        let dots = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], Vec::new()).unwrap();
        assert!(TriMesh::new(Arc::new(dots)).is_none());
        // One triangle is a mesh: open, with its own box.
        let one = tm(Mesh::new(
            vec![Vec3::ZERO, Vec3::X * 4.0, Vec3::Y * 3.0, Vec3::splat(99.0)],
            vec![[0, 1, 2]],
        )
        .unwrap());
        assert_eq!(one.triangle_count(), 1);
        assert!(!one.is_closed());
        // The box is of the triangles, not of the vertex nobody uses.
        assert_eq!(one.aabb().max, DVec3::new(4.0, 3.0, 0.0));
        assert!(one.triangle(0).is_some() && one.triangle(1).is_none());
        assert_eq!(
            format!("{one:?}").lines().count(),
            1,
            "Debug stays short: it does not print the vertices"
        );
    }

    #[test]
    fn distance_to_placed_agrees_with_distance_to_and_brute_force() {
        // Long and short pieces under any pose around a plate with a
        // hole: the sharper search must give what the plain one gives,
        // and both must agree with GJK against every triangle.
        let plate = tm(plate_with_hole(300.0, 100.0, 20.0, 64));
        let shapes = [
            prism(40.0, 30.0, 600.0, 28),
            cuboid([-20.0, -30.0, -400.0], [20.0, 30.0, 400.0]),
            cuboid([-5.0; 3], [5.0; 3]),
        ];
        let mut rng = Lcg::new(0x5EED_0B0C);
        let before = cap_hits();
        let (mut found, mut left_out) = (0, 0);
        for case in 0..240_usize {
            let placed = Placed {
                shape: &shapes[case % shapes.len()],
                pose: rng.pose(450.0),
            };
            // The distance is between the smallest lower bound and the
            // smallest upper bound over all triangles.
            let (mut lowest, mut highest) = (f64::INFINITY, f64::INFINITY);
            for t in 0..plate.triangle_count() {
                let tri = plate.triangle(u32::try_from(t).unwrap()).unwrap();
                let r = gjk::distance(&placed, &tri);
                lowest = lowest.min(r.lower_bound);
                highest = highest.min(r.distance);
            }
            for upper in [f64::INFINITY, 80.0, 2.0] {
                let plain = plate.distance_to(&placed, &placed.aabb(), upper);
                let sharp = plate.distance_to_placed(&placed, upper);
                assert!(
                    sharp.distance <= highest + 1e-9,
                    "case {case}, limit {upper}: {} is above the distance {highest}",
                    sharp.distance
                );
                if highest < upper - 1e-6 {
                    assert!(sharp.found() && plain.found(), "case {case}, limit {upper}");
                    assert!(
                        sharp.distance >= lowest - 1e-9,
                        "case {case}, limit {upper}"
                    );
                    let tri = plate.triangle(sharp.triangle).unwrap();
                    let [a, b, c] = tri.0;
                    assert!(on_triangle(sharp.on_mesh, a, b, c, 1e-6));
                    found += 1;
                } else if lowest > upper + 1e-6 {
                    assert!(
                        !sharp.found() && !plain.found(),
                        "case {case}, limit {upper}"
                    );
                    assert_eq!(sharp.distance, upper);
                    assert!(sharp.on_mesh.is_nan() && sharp.on_shape.is_nan());
                    left_out += 1;
                }
                assert!(
                    (sharp.distance - plain.distance).abs() <= 1e-9 * (1.0 + plain.distance),
                    "case {case}, limit {upper}: {} against {}",
                    sharp.distance,
                    plain.distance
                );
            }
        }
        assert!(
            found > 200 && left_out > 100,
            "{found} found, {left_out} left out"
        );
        assert_eq!(cap_hits(), before, "a GJK walk hit the iteration cap");
        // A limit that is not a number is no limit; a negative one is 0.
        // (The small cube 45 mm above the plate's top, beside the hole.)
        let placed = Placed {
            shape: &shapes[2],
            pose: Pose::from_translation(DVec3::new(200.0, 0.0, 70.0)),
        };
        let far = plate.distance_to_placed(&placed, f64::NAN);
        assert!(far.found() && (far.distance - 45.0).abs() < 1e-9, "{far:?}");
        assert!(!plate.distance_to_placed(&placed, -3.0).found());
    }

    #[test]
    fn the_shared_bvh_is_the_mesh_s_own() {
        let mesh = Arc::new(Mesh::cuboid(Vec3::ZERO, Vec3::splat(10.0)));
        assert!(mesh.bvh_if_built().is_none());
        let a = TriMesh::new(Arc::clone(&mesh)).unwrap();
        let b = TriMesh::new(Arc::clone(&mesh)).unwrap();
        // Built once, on the mesh, and shared (decision D5).
        assert!(Arc::ptr_eq(&a.bvh, &b.bvh));
        assert!(Arc::ptr_eq(&a.bvh, mesh.bvh_if_built().unwrap()));
        assert!(Arc::ptr_eq(a.mesh(), &mesh));
    }

    #[test]
    fn cuboid_is_closed_plate_with_hole_open_when_cut() {
        assert!(tm(Mesh::cuboid(Vec3::ZERO, Vec3::new(3000.0, 200.0, 2500.0))).is_closed());
        assert!(
            tm(Mesh::capped_cylinder(
                Vec3::ZERO,
                Vec3::Z * 50.0,
                20.0,
                12.0,
                28
            ))
            .is_closed()
        );
        let plate = plate_with_hole(100.0, 30.0, 10.0, 16);
        assert_eq!(plate.triangle_count(), 8 * 16);
        assert!(tm(plate.clone()).is_closed());
        // Cut: one triangle less, then one wall quad less.
        for cut in [1, 2] {
            let mut tris = plate.triangles().to_vec();
            tris.truncate(tris.len() - cut);
            let open = tm(Mesh::new(plate.positions().to_vec(), tris).unwrap());
            assert!(!open.is_closed(), "{cut} triangles removed");
        }
        // The wall's two end triangles of a box removed.
        let wall = Mesh::cuboid(Vec3::ZERO, Vec3::new(3000.0, 200.0, 2500.0));
        let tris: Vec<[u32; 3]> = wall.triangles()[..10].to_vec();
        assert!(!tm(Mesh::new(wall.positions().to_vec(), tris).unwrap()).is_closed());
        // An edge used by four triangles (two boxes sharing an edge's two
        // vertices) is not a closed surface either, and neither is a
        // triangle that names a vertex twice.
        assert!(!is_closed(&[[0, 1, 2], [0, 1, 3], [0, 1, 4], [0, 1, 5]]));
        assert!(!is_closed(&[[0, 0, 1], [0, 1, 0]]));
        assert!(!is_closed(&[]));
        // A tetrahedron by hand, and the same with a face listed twice.
        let tet = [[0, 1, 2], [0, 3, 1], [1, 3, 2], [2, 3, 0]];
        assert!(is_closed(&tet));
        assert!(!is_closed(&[tet[0], tet[1], tet[2], tet[3], tet[0]]));
    }

    #[test]
    fn contains_by_parity_inside_outside_and_on_edge() {
        let size = DVec3::new(100.0, 60.0, 40.0);
        let bx = tm(Mesh::cuboid(Vec3::ZERO, size.as_vec3()));
        // Inside.
        for p in [
            DVec3::new(50.0, 30.0, 20.0),
            DVec3::new(0.001, 0.001, 0.001),
            DVec3::new(99.999, 59.999, 39.999),
            DVec3::new(1.0, 59.0, 1.0),
        ] {
            assert!(bx.contains(p), "{p} is inside");
        }
        // Outside: beyond each face, and where the ray runs through the
        // whole box (in and out again).
        for p in [
            DVec3::new(-1.0, 30.0, 20.0),
            DVec3::new(101.0, 30.0, 20.0),
            DVec3::new(50.0, -0.001, 20.0),
            DVec3::new(50.0, 60.001, 20.0),
            DVec3::new(50.0, 30.0, -5.0),
            DVec3::new(50.0, 30.0, 45.0),
            DVec3::new(-50.0, -50.0, -50.0),
            DVec3::new(-10.0, -10.0, -10.0),
            DVec3::new(1.0e6, 1.0e6, 1.0e6),
        ] {
            assert!(!bx.contains(p), "{p} is outside");
        }
        assert!(!bx.contains(DVec3::new(f64::NAN, 1.0, 1.0)));
        assert!(!bx.contains(DVec3::new(1.0, f64::INFINITY, 1.0)));

        // The first direction's ray through the diagonal of the +X face
        // (the edge its two triangles share): an inside point. The cast is
        // thrown away and the second direction answers.
        let d0 = dir(0);
        let on_diagonal = DVec3::new(100.0, 30.0, 20.0);
        let p = on_diagonal - d0 * 10.0;
        assert_eq!(bx.ray_parity(p, d0), None, "the cast hits the diagonal");
        assert!(bx.contains(p));
        // Through a corner of the box, from inside.
        let p = size - d0 * 10.0;
        assert_eq!(bx.ray_parity(p, d0), None, "the cast hits the corner");
        assert!(bx.contains(p));
        // Grazing a box edge from outside: the ray touches the edge
        // x = 100, y = 0 and never enters.
        let p = DVec3::new(100.0, 0.0, 20.0) - d0 * 10.0;
        assert_eq!(bx.ray_parity(p, d0), None, "the cast grazes the edge");
        assert!(!bx.contains(p));
        // Starts from which a cast along each of the four directions runs
        // exactly through a corner of the box, inside and outside.
        for k in 0..4 {
            let d = dir(k);
            let inside = DVec3::new(50.0, 30.0, 20.0);
            for corner in bx.aabb().corners() {
                let p = corner - d * 7.0;
                let truth = p.cmpgt(DVec3::ZERO).all() && p.cmplt(size).all();
                assert_eq!(bx.contains(p), truth, "direction {k}, corner {corner}");
            }
            assert_eq!(bx.ray_parity(inside, d), Some(true));
        }

        // An open mesh never contains anything.
        let open = Mesh::cuboid(Vec3::ZERO, size.as_vec3());
        let tris = open.triangles()[..10].to_vec();
        let open = tm(Mesh::new(open.positions().to_vec(), tris).unwrap());
        assert!(!open.contains(DVec3::new(50.0, 30.0, 20.0)));

        // A plate with a hole: in the material, in the hole, above.
        let plate = tm(plate_with_hole(100.0, 30.0, 10.0, 16));
        assert!(plate.contains(DVec3::new(60.0, 10.0, 5.0)));
        assert!(plate.contains(DVec3::new(-99.0, -99.0, 0.5)));
        assert!(
            !plate.contains(DVec3::new(0.0, 0.0, 5.0)),
            "the hole's axis"
        );
        assert!(!plate.contains(DVec3::new(20.0, -10.0, 5.0)), "in the hole");
        assert!(!plate.contains(DVec3::new(60.0, 10.0, 10.5)));
        assert!(!plate.contains(DVec3::new(60.0, 10.0, -0.5)));
        assert!(!plate.contains(DVec3::new(101.0, 0.0, 5.0)));
    }

    #[test]
    fn contains_gives_up_as_outside_when_every_cast_is_unsure() {
        // A tetrahedron with one corner exactly on each of the four cast
        // directions from the origin (they are exact in f32): every cast
        // from the origin runs into a corner. The origin is inside, and
        // the documented answer for this constructed case is `false`.
        let corners: Vec<Vec3> = RAY_DIRS
            .iter()
            .map(|d| (DVec3::from_array(*d) * 64.0).as_vec3())
            .collect();
        for (c, d) in corners.iter().zip(RAY_DIRS) {
            assert_eq!(c.as_dvec3(), DVec3::from_array(d) * 64.0, "exact in f32");
        }
        let tet = tm(Mesh::new(corners, vec![[0, 1, 2], [0, 3, 1], [1, 3, 2], [2, 3, 0]]).unwrap());
        assert!(tet.is_closed());
        for k in 0..4 {
            assert_eq!(tet.ray_parity(DVec3::ZERO, dir(k)), None, "cast {k}");
        }
        assert!(!tet.contains(DVec3::ZERO));
        // A hair off the origin the casts are clean and the answer right.
        for p in [
            DVec3::new(0.01, 0.0, 0.0),
            DVec3::new(-0.3, 0.2, 0.1),
            DVec3::new(1.0, -2.0, 3.0),
        ] {
            assert!(tet.contains(p), "{p}");
        }
        assert!(!tet.contains(DVec3::new(40.0, 40.0, -40.0)));
    }

    #[test]
    fn ray_against_one_triangle() {
        let tri = Tri([
            DVec3::new(0.0, 0.0, 5.0),
            DVec3::new(10.0, 0.0, 5.0),
            DVec3::new(0.0, 10.0, 5.0),
        ]);
        let up = DVec3::Z;
        assert_eq!(
            ray_triangle(DVec3::new(2.0, 3.0, 0.0), up, &tri),
            RayHit::Clean
        );
        // Behind the start, beside the triangle, and starting on it.
        assert_eq!(
            ray_triangle(DVec3::new(2.0, 3.0, 6.0), up, &tri),
            RayHit::Miss
        );
        assert_eq!(
            ray_triangle(DVec3::new(8.0, 8.0, 0.0), up, &tri),
            RayHit::Miss
        );
        assert_eq!(
            ray_triangle(DVec3::new(2.0, 3.0, 5.0), up, &tri),
            RayHit::Miss
        );
        // On an edge, at a corner, and a hair inside or outside an edge.
        assert_eq!(
            ray_triangle(DVec3::new(5.0, 0.0, 0.0), up, &tri),
            RayHit::Unsure
        );
        assert_eq!(
            ray_triangle(DVec3::new(5.0, 5.0, 0.0), up, &tri),
            RayHit::Unsure
        );
        assert_eq!(
            ray_triangle(DVec3::new(0.0, 0.0, 0.0), up, &tri),
            RayHit::Unsure
        );
        assert_eq!(
            ray_triangle(DVec3::new(5.0, 1e-10, 0.0), up, &tri),
            RayHit::Unsure
        );
        assert_eq!(
            ray_triangle(DVec3::new(5.0, -1e-10, 0.0), up, &tri),
            RayHit::Unsure
        );
        assert_eq!(
            ray_triangle(DVec3::new(5.0, 1e-6, 0.0), up, &tri),
            RayHit::Clean
        );
        assert_eq!(
            ray_triangle(DVec3::new(5.0, -1e-6, 0.0), up, &tri),
            RayHit::Miss
        );
        // Parallel to the plane: beside it a miss, in it unsure.
        assert_eq!(
            ray_triangle(DVec3::new(-5.0, 2.0, 4.0), DVec3::X, &tri),
            RayHit::Miss
        );
        assert_eq!(
            ray_triangle(DVec3::new(-5.0, 2.0, 5.0), DVec3::X, &tri),
            RayHit::Unsure
        );
        // A triangle without area is never crossed.
        let flat = Tri([DVec3::ZERO, DVec3::X, DVec3::X * 2.0]);
        assert_eq!(
            ray_triangle(DVec3::new(1.0, 0.0, -1.0), up, &flat),
            RayHit::Miss
        );
    }

    #[test]
    fn mesh_distance_with_upper_bound_returns_a_lower_bound() {
        let cap_hits_before = cap_hits();
        let mesh = tm(Mesh::cuboid(Vec3::ZERO, Vec3::splat(100.0)));
        // A box 400 mm beyond the +X face.
        let far = cuboid([500.0, 20.0, 30.0], [510.0, 40.0, 50.0]);
        let brute = (0..12)
            .map(|t| gjk::distance(&far, &mesh.triangle(t).unwrap()).distance)
            .fold(f64::INFINITY, f64::min);
        assert!((brute - 400.0).abs() < 1e-9);
        // No limit: the distance, a triangle of the +X face, witnesses.
        let r = mesh.distance_to(&far, &far.aabb(), f64::INFINITY);
        assert!(r.found());
        assert!(
            (r.distance - 400.0).abs() < 1e-9 && r.distance <= brute,
            "{r:?}"
        );
        assert!((r.on_mesh.x - 100.0).abs() < 1e-9 && (r.on_shape.x - 500.0).abs() < 1e-9);
        let [a, b, c] = mesh.triangle(r.triangle).unwrap().0;
        assert!(a.x == 100.0 && b.x == 100.0 && c.x == 100.0);
        assert!(on_triangle(r.on_mesh, a, b, c, 1e-9));
        // A limit under the distance: the limit comes back, a valid lower
        // bound, with no triangle.
        for upper in [50.0, 399.0, 0.0] {
            let r = mesh.distance_to(&far, &far.aabb(), upper);
            assert_eq!(r.distance, upper);
            assert!(r.distance <= brute);
            assert!(!r.found() && r.triangle == MeshDistance::NO_TRIANGLE);
            assert!(r.on_mesh.is_nan() && r.on_shape.is_nan());
        }
        // A limit just over it: found.
        let r = mesh.distance_to(&far, &far.aabb(), 400.5);
        assert!(r.found() && (r.distance - 400.0).abs() < 1e-9, "{r:?}");
        // A NaN limit is no limit; a negative one is 0.
        assert!(mesh.distance_to(&far, &far.aabb(), f64::NAN).found());
        let r = mesh.distance_to(&far, &far.aabb(), -3.0);
        assert_eq!((r.distance, r.found()), (0.0, false));
        assert_eq!(cap_hits(), cap_hits_before, "a GJK walk hit the cap");
    }

    #[test]
    fn mesh_distance_to_placed_prisms_touching_and_through_a_hole() {
        let cap_hits_before = cap_hits();
        // A link-like frustum (28 sides) standing 12.5 mm above a box.
        let wall = tm(Mesh::cuboid(Vec3::ZERO, Vec3::new(3000.0, 200.0, 2500.0)));
        let link = prism(80.0, 60.0, 300.0, 28);
        let place = |z: f64| Placed {
            shape: &link,
            pose: Pose::from_translation(DVec3::new(1500.0, 100.0, z)),
        };
        let p = place(2512.5);
        let r = wall.distance_to(&p, &p.aabb(), f64::INFINITY);
        assert!(r.found() && (r.distance - 12.5).abs() < 1e-9, "{r:?}");
        assert!((r.on_mesh.z - 2500.0).abs() < 1e-9 && (r.on_shape.z - 2512.5).abs() < 1e-9);
        // Resting on the top face, and sunk into it: 0.0 with a triangle.
        for z in [2500.0, 2490.0] {
            let p = place(z);
            let r = wall.distance_to(&p, &p.aabb(), 1.0);
            assert_eq!(r.distance, 0.0, "z = {z}");
            let [a, b, c] = wall.triangle(r.triangle).unwrap().0;
            assert!(a.z == 2500.0 && b.z == 2500.0 && c.z == 2500.0);
        }
        // Wholly inside the closed wall: no triangle is near, the distance
        // is to the nearest face, and only `contains` sees the overlap.
        // The 28-gon has corners on -Y and +Y, 80 mm from an axis that is
        // 100 mm from the wall's faces y = 0 and y = 200.
        let p = place(1000.0);
        let r = wall.distance_to(&p, &p.aabb(), f64::INFINITY);
        assert!(r.found() && (r.distance - 20.0).abs() < 1e-9, "{r:?}");
        assert!(wall.contains(p.any_point()));
        // The same piece outside the wall is not contained.
        assert!(!wall.contains(place(2512.5).any_point()));
        // A thin torch through a plate's hole touches nothing; moved
        // sideways into the material it does.
        let plate = tm(plate_with_hole(100.0, 30.0, 10.0, 16));
        let torch = prism(5.0, 3.0, 80.0, 24);
        let at = |x: f64| Placed {
            shape: &torch,
            pose: Pose {
                translation: DVec3::new(x, 0.0, 45.0),
                rotation: DQuat::from_rotation_x(std::f64::consts::PI),
            },
        };
        let through = at(0.0);
        let r = plate.distance_to(&through, &through.aabb(), f64::INFINITY);
        // The hole's flats are 30 * cos(pi / 16) = 29.42 from the axis and
        // the torch is under 5 mm thick: about 24.4 mm of clearance.
        assert!(r.distance > 24.0 && r.distance < 26.0, "{r:?}");
        assert!(!plate.contains(through.any_point()));
        let hit = at(50.0);
        let r = plate.distance_to(&hit, &hit.aabb(), f64::INFINITY);
        assert_eq!(r.distance, 0.0);
        assert_eq!(cap_hits(), cap_hits_before, "a GJK walk hit the cap");
    }

    /// A triangle soup: vertices on a 2.5 mm grid (with or without a small
    /// offset) around 0, 1e3 or 1e5 mm, where an `f32` step is up to
    /// 0.0078 mm.
    fn arb_soup() -> impl Strategy<Value = Mesh> {
        (
            prop::sample::select(vec![0.0_f32, 1.0e3, 1.0e5]),
            any::<bool>(),
            prop::collection::vec(
                (
                    (-20_i16..20, -20_i16..20, -20_i16..20),
                    (-1.0_f32..1.0, -1.0_f32..1.0, -1.0_f32..1.0),
                ),
                3..40,
            ),
            prop::collection::vec((0_usize..10_000, 0_usize..10_000, 0_usize..10_000), 1..120),
        )
            .prop_map(|(offset, jitter, pts, tris)| {
                let positions: Vec<Vec3> = pts
                    .iter()
                    .map(|&((x, y, z), j)| {
                        let grid = Vec3::new(f32::from(x), f32::from(y), f32::from(z)) * 2.5;
                        let j = if jitter {
                            Vec3::new(j.0, j.1, j.2)
                        } else {
                            Vec3::ZERO
                        };
                        Vec3::splat(offset) + grid + j
                    })
                    .collect();
                let n = positions.len();
                let triangles = tris
                    .iter()
                    .map(|&(a, b, c)| [a % n, b % n, c % n].map(|i| u32::try_from(i).unwrap()))
                    .collect();
                Mesh::new(positions, triangles).unwrap()
            })
    }

    /// How far a query box's side is put from a triangle's side.
    const DELTAS: [f64; 11] = [
        0.0, 1e-9, -1e-9, 1e-6, -1e-6, 1e-4, -1e-4, 3e-3, -3e-3, 0.5, -0.5,
    ];

    /// A small mesh in ±2.5 mm (like the oracle's shapes), in `f32`.
    fn arb_small_mesh() -> impl Strategy<Value = Mesh> {
        (
            prop::collection::vec(arb_solid(), 1..6),
            prop::collection::vec((0_usize..1000, 0_usize..1000, 0_usize..1000), 1..14),
        )
            .prop_map(|(solids, tris)| {
                let positions: Vec<Vec3> = solids
                    .iter()
                    .flat_map(|s| s.points().iter().map(|p| p.as_vec3()))
                    .chain([Vec3::ZERO, Vec3::X, Vec3::Y])
                    .collect();
                let n = positions.len();
                let triangles = tris
                    .iter()
                    .map(|&(a, b, c)| [a % n, b % n, c % n].map(|i| u32::try_from(i).unwrap()))
                    .collect();
                Mesh::new(positions, triangles).unwrap()
            })
    }

    proptest! {
        // A failure prints its smallest case; no regression file is written
        // (as in the repository's other property tests).
        #![proptest_config(ProptestConfig {
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        /// The padded f32 query against an overlap test in f64, with query
        /// boxes that end exactly on, a hair before and a hair past a
        /// triangle's own box.
        #[test]
        fn trimesh_broad_phase_never_drops_a_touching_triangle(
            mesh in arb_soup(),
            pick in 0_usize..10_000,
            sides in prop::array::uniform3((any::<bool>(), 0_usize..DELTAS.len(), 0.0_f64..20.0, any::<bool>())),
        ) {
            let mesh = tm(mesh);
            let anchor = mesh.triangle(u32::try_from(pick % mesh.triangle_count()).unwrap()).unwrap().aabb();
            let mut b = Aabb { min: DVec3::ZERO, max: DVec3::ZERO };
            for (k, (use_max, delta, size, below)) in sides.into_iter().enumerate() {
                let at = if use_max { anchor.max[k] } else { anchor.min[k] } + DELTAS[delta];
                (b.min[k], b.max[k]) = if below { (at - size, at) } else { (at, at + size) };
            }
            let mut out = Vec::new();
            mesh.query_aabb(&b, &mut out);
            let mut sorted = out.clone();
            sorted.sort_unstable();
            sorted.dedup();
            prop_assert_eq!(sorted.len(), out.len(), "a triangle returned twice");
            let mut touching = 0;
            for t in 0..mesh.triangle_count() {
                let t = u32::try_from(t).unwrap();
                // The triangle's box in f64 is exact (f32 widens exactly).
                if mesh.triangle(t).unwrap().aabb().overlaps(&b) {
                    touching += 1;
                    prop_assert!(
                        sorted.binary_search(&t).is_ok(),
                        "triangle {} reaches into {:?} but was dropped", t, b
                    );
                }
            }
            prop_assert!(sorted.len() >= touching);
            prop_assert!(sorted.iter().all(|&t| (t as usize) < mesh.triangle_count()));
        }

        #[test]
        fn mesh_distance_matches_brute_force(
            mesh in arb_small_mesh(),
            shape in arb_solid(),
            pose in arb_pose(3.0),
        ) {
            // Shapes spread over up to 19 mm: the contact tolerance (1e-7
            // of that) sets the band, as in the GJK tests under poses.
            let band = 4e-6;
            let mesh = tm(mesh);
            let moved = shape.moved(&pose);
            let poly = shape.polytope();
            let placed = Placed { shape: &poly, pose };
            // Per triangle: the nearest features, and 0 where the axis
            // test proves an overlap.
            let mut feature = Vec::new();
            let mut truth = Vec::new();
            for t in 0..mesh.triangle_count() {
                let tri = mesh.triangle(u32::try_from(t).unwrap()).unwrap();
                let solid = Solid::new(tri.0.to_vec());
                let f = moved.feature_distance(&solid);
                let overlap = moved.sat_gap(&solid).is_some_and(|g| g < -band);
                feature.push(f);
                truth.push(if overlap { 0.0 } else { f });
            }
            let nearest = truth.iter().copied().fold(f64::INFINITY, f64::min);
            let nearest_feature = feature.iter().copied().fold(f64::INFINITY, f64::min);

            // The oracle above does not use GJK: every walk counted from
            // here on is one `distance_to` made for a triangle.
            let cap_hits_before = cap_hits();
            let r = mesh.distance_to(&placed, &placed.aabb(), f64::INFINITY);
            prop_assert_eq!(
                cap_hits(), cap_hits_before,
                "a GJK walk inside distance_to hit the iteration cap"
            );
            prop_assert!(r.found());
            // Never above the true distance (which is at most the nearest
            // features' distance), and not far under it.
            prop_assert!(
                r.distance <= nearest_feature + 1e-9,
                "{} is above the brute-force {}", r.distance, nearest_feature
            );
            prop_assert!(
                r.distance >= nearest - 2.0 * band,
                "{} is far under the brute-force {}", r.distance, nearest
            );
            // The triangle it names is a nearest one, and the witnesses
            // are points of that triangle and of the shape.
            let t = r.triangle as usize;
            prop_assert!(truth[t] <= nearest + 2.0 * band, "triangle {} is not nearest", t);
            let [a, b, c] = mesh.triangle(r.triangle).unwrap().0;
            prop_assert!(on_triangle(r.on_mesh, a, b, c, 1e-6));
            prop_assert!(moved.holds(r.on_shape, 1e-6));
            let apart = (r.on_mesh - r.on_shape).length();
            prop_assert!(apart >= r.distance - 1e-9 && apart <= r.distance + 2.0 * band);

            // With a limit: under the distance the limit comes back; over
            // it the same answer as without one.
            let half = nearest * 0.5;
            if half > 4.0 * band {
                let cut = mesh.distance_to(&placed, &placed.aabb(), half);
                prop_assert!(!cut.found(), "{:?} with limit {}", cut, half);
                prop_assert_eq!(cut.distance, half);
            }
            let wide = mesh.distance_to(&placed, &placed.aabb(), nearest_feature + 1.0);
            prop_assert_eq!(wide.distance, r.distance);
            prop_assert_eq!(wide.found(), true);
            prop_assert_eq!(
                cap_hits(), cap_hits_before,
                "a GJK walk inside a limited distance_to hit the iteration cap"
            );
        }

        /// Random points against a box, a 28-sided cylinder and a plate
        /// with a hole, whose insides are known in closed form.
        #[test]
        fn contains_matches_the_solid_for_random_points(
            p in (-130.0_f64..130.0, -130.0_f64..130.0, -30.0_f64..90.0),
            snap in any::<bool>(),
        ) {
            // Half of the points sit on a 5 mm grid, where rays run
            // through corners and along symmetry planes more often.
            let p = if snap {
                DVec3::new((p.0 / 5.0).round() * 5.0, (p.1 / 5.0).round() * 5.0, (p.2 / 5.0).round() * 5.0 + 2.5)
            } else {
                DVec3::new(p.0, p.1, p.2)
            };
            // (margin inside the solid: positive inside, negative outside)
            let slab = |lo: f64, hi: f64, x: f64| (x - lo).min(hi - x);
            let bx = tm(Mesh::cuboid(Vec3::new(-100.0, -60.0, 0.0), Vec3::new(100.0, 60.0, 40.0)));
            let in_box = slab(-100.0, 100.0, p.x).min(slab(-60.0, 60.0, p.y)).min(slab(0.0, 40.0, p.z));
            let cyl = tm(Mesh::capped_cylinder(Vec3::ZERO, Vec3::Z * 60.0, 80.0, 80.0, 28));
            // `capped_cylinder` puts a corner on -Y; with 28 sides there
            // is one on +X too.
            let in_cyl = polygon_margin(p.x, p.y, 80.0, 28).min(slab(0.0, 60.0, p.z));
            let plate = tm(plate_with_hole(100.0, 30.0, 10.0, 16));
            let in_plate = slab(-100.0, 100.0, p.x)
                .min(slab(-100.0, 100.0, p.y))
                .min(slab(0.0, 10.0, p.z))
                .min(-polygon_margin(p.x, p.y, 30.0, 16));
            for (name, mesh, margin) in [("box", &bx, in_box), ("cylinder", &cyl, in_cyl), ("plate", &plate, in_plate)] {
                // Points within 1e-3 of the surface may go either way
                // (the plate's corners are f32).
                if margin.abs() > 1e-3 {
                    prop_assert_eq!(mesh.contains(p), margin > 0.0, "{} at {} (margin {})", name, p, margin);
                }
            }
        }
    }
}
