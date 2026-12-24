//! GJK distance between two convex sets, with the signed-volumes
//! sub-algorithm.
//!
//! GJK turns a distance query into finding the point of minimum norm of the
//! Minkowski difference `A - B` (the CSO); the sets intersect when the CSO
//! holds the origin. Source: Montanari, Petrinic, Barbieri, "Improving the
//! GJK algorithm for faster and more reliable distance queries between
//! convex objects", ACM TOG 36(3), 2017 (termination tests: eq. 9 and 10;
//! witness points: eq. 11; sign rule: eq. 22).
//!
//! # What differs from the paper, on purpose
//!
//! The paper's pseudo-code (Algorithms 3 to 5) only tests the facets that
//! keep the newest vertex. Here every facet or edge whose sign test is not
//! a strict match (a zero or a NaN included) is a candidate, the newest
//! vertex's own facet included, and the candidate of smallest norm wins.
//! That is safe: when the origin is outside the simplex its nearest point
//! lies on the boundary, the union of the facets, so the minimum over any
//! set of facets that holds the true one is exact; extra candidates cost
//! time, never correctness. The formulas below are derived from barycentric
//! coordinates, not copied, and are checked against a brute-force oracle by
//! the property tests of this module. Do not narrow the candidate loops
//! back to the paper's: `s1d` is written for edges that may not hold the
//! newest vertex.
//!
//! # Tolerances (OpenStation's choices)
//!
//! [`EPS_TOL`] = 1e-14 and [`EPS_REL`] = 1e-6. Eq. 10 compares against
//! `EPS_REL²`, so on a normal exit the upper bound `|v|` and the lower
//! bound `v·w/|v|` differ by at most 1e-12 relative. Eq. 9 reports contact
//! when `|v| <= 1e-7 · max|w|`: for shapes a metre across, sets closer than
//! about 1e-4 mm count as touching.

use super::shape::Support;
use glam::DVec3;
use std::sync::atomic::{AtomicU64, Ordering};

// ASSUMPTION: the three numbers below are OpenStation's choices, not
// values from the paper (which only says that eq. 9's tolerance is usually
// between 1e-8 and machine precision). They go into `docs/decisions.md`
// with the collision assumptions.

/// Contact tolerance of eq. 9: the sets touch when
/// `|v|² <= EPS_TOL · max |w_i|²` over the simplex.
pub const EPS_TOL: f64 = 1e-14;
/// Convergence tolerance of eq. 10: stop when
/// `|v|² - v·w <= EPS_REL² · |v|²`.
pub const EPS_REL: f64 = 1e-6;
/// Support evaluations before a query gives up and returns its best point.
pub const MAX_ITERATIONS: u32 = 64;

/// Queries that ran into [`MAX_ITERATIONS`] since the process started.
static CAP_HITS: AtomicU64 = AtomicU64::new(0);

/// How many [`distance`] calls stopped at [`MAX_ITERATIONS`] in this
/// process. It should stay 0: the tests assert it, and a caller may log it.
///
/// The count is of the whole process, so a test that runs beside others
/// reads their queries too, and only up to the moment it asks. The unit
/// tests of this crate count their own queries with
/// `cap_hits_on_this_thread`.
#[must_use]
pub fn iteration_cap_hits() -> u64 {
    CAP_HITS.load(Ordering::Relaxed)
}

#[cfg(test)]
thread_local! {
    /// [`CAP_HITS`] for the calling thread alone.
    static CAP_HITS_HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// [`iteration_cap_hits`] for the calling thread alone. A test reads it
/// before and after its queries: a thread runs one test at a time, so the
/// difference is the count of that test's own [`distance`] calls, those
/// made for it inside `TriMesh::distance_to` included, whatever runs
/// beside it.
#[cfg(test)]
pub(crate) fn cap_hits_on_this_thread() -> u64 {
    CAP_HITS_HERE.with(std::cell::Cell::get)
}

/// The answer of a [`distance`] query.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GjkResult {
    /// `|on_a - on_b|` (mm): never below the true distance. 0 when the
    /// sets intersect or touch within [`EPS_TOL`].
    pub distance: f64,
    /// Never above the true distance: the largest `v·w/|v|` any iteration
    /// saw, 0 when intersecting. Conservative advancement steps by this,
    /// never by `distance`. On an eq. 10 exit it is within 1e-12 relative
    /// of `distance`. Very near contact rounding ends the walk a little
    /// earlier (the test battery sees it within 1e-6 relative), and after
    /// the monotonicity guard or the iteration cap it can be lower still.
    pub lower_bound: f64,
    /// The nearest point found on `a`.
    pub on_a: DVec3,
    /// The nearest point found on `b`.
    pub on_b: DVec3,
    /// The sets share a point (or are within the contact tolerance).
    pub intersecting: bool,
    /// Support evaluations used (0 when the first points coincide).
    pub iterations: u32,
}

/// A CSO vertex with the points of `a` and `b` it came from.
#[derive(Clone, Copy)]
struct Vert {
    w: DVec3,
    pa: DVec3,
    pb: DVec3,
}

/// The part of a simplex that supports its point nearest the origin:
/// `n` vertex indices into the simplex (newest first) and their
/// barycentric weights.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sub {
    n: usize,
    idx: [usize; 4],
    lam: [f64; 4],
}

impl Sub {
    fn one(i: usize) -> Self {
        Self {
            n: 1,
            idx: [i, 0, 0, 0],
            lam: [1.0, 0.0, 0.0, 0.0],
        }
    }

    /// The supported vertices as `(index, weight)`.
    fn terms(&self) -> impl Iterator<Item = (usize, f64)> + '_ {
        self.idx.iter().copied().zip(self.lam).take(self.n)
    }

    /// `Σ λ_i s_i`: the simplex point nearest the origin.
    fn point(&self, s: &[DVec3; 4]) -> DVec3 {
        self.terms().map(|(i, l)| s[i] * l).sum()
    }
}

/// `CompareSigns` (the paper's eq. 22): both strictly positive or both
/// strictly negative. A zero or a NaN on either side gives `false`.
fn cs(a: f64, b: f64) -> bool {
    (a > 0.0 && b > 0.0) || (a < 0.0 && b < 0.0)
}

/// The axis on which `v` is largest in magnitude (0 when none compares).
fn argmax_abs(v: DVec3) -> usize {
    let a = v.abs();
    if a.y > a.x && a.y >= a.z {
        1
    } else if a.z > a.x && a.z > a.y {
        2
    } else {
        0
    }
}

/// Keeps the candidate of smallest norm; the earlier one on a tie. A NaN
/// norm loses to any number.
fn keep_nearest(best: &mut Option<(Sub, f64)>, s: &[DVec3; 4], cand: Sub) {
    let norm = cand.point(s).length_squared();
    let better = match best {
        None => true,
        Some((_, b)) => norm < *b || b.is_nan(),
    };
    if better {
        *best = Some((cand, norm));
    }
}

/// The point of the segment `s[i1] s[i2]` nearest the origin.
///
/// In one dimension the weight of `s1` is `(p - x2) / (x1 - x2)`, with `p`
/// the origin projected onto the line and `x` the coordinate on the axis
/// where the segment is longest. A weight that is not strictly positive
/// drops its own end.
fn s1d(s: &[DVec3; 4], i1: usize, i2: usize) -> Sub {
    let (s1, s2) = (s[i1], s[i2]);
    let t = s2 - s1;
    let tt = t.dot(t);
    if tt == 0.0 {
        return Sub::one(i1);
    }
    let p = s1 - t * (s1.dot(t) / tt);
    let k = argmax_abs(t);
    let mu = s1[k] - s2[k];
    let c1 = p[k] - s2[k];
    let c2 = s1[k] - p[k];
    if cs(mu, c1) && cs(mu, c2) {
        Sub {
            n: 2,
            idx: [i1, i2, 0, 0],
            lam: [c1 / mu, c2 / mu, 0.0, 0.0],
        }
    } else if cs(mu, c1) {
        Sub::one(i1)
    } else {
        Sub::one(i2)
    }
}

/// The point of the triangle `s[i1] s[i2] s[i3]` nearest the origin.
///
/// The origin is projected onto the triangle's plane and the triangle onto
/// the coordinate plane where its area is largest; there the weights are
/// ratios of doubled areas (barycentric coordinates survive the
/// projection). An edge whose weight is not a strict sign match is searched
/// on its own. A triangle without area has no plane: every test is then
/// NaN and all three edges are searched.
fn s2d(s: &[DVec3; 4], i1: usize, i2: usize, i3: usize) -> Sub {
    let (s1, s2, s3) = (s[i1], s[i2], s[i3]);
    let n = (s2 - s1).cross(s3 - s1);
    let p = n * (s1.dot(n) / n.dot(n));
    let j = argmax_abs(n);
    let (a, b) = ((j + 1) % 3, (j + 2) % 3);
    let cross2 = |u: DVec3, v: DVec3| u[a] * v[b] - u[b] * v[a];
    let mu = n[j];
    let c1 = cross2(s2 - p, s3 - p);
    let c2 = cross2(s3 - p, s1 - p);
    let c3 = cross2(s1 - p, s2 - p);
    if cs(mu, c1) && cs(mu, c2) && cs(mu, c3) {
        return Sub {
            n: 3,
            idx: [i1, i2, i3, 0],
            lam: [c1 / mu, c2 / mu, c3 / mu, 0.0],
        };
    }
    // At least one test failed, so at least one edge is searched. The
    // edge without the oldest vertex comes first (it wins ties).
    let mut best = None;
    for (c, e1, e2) in [(c3, i1, i2), (c2, i1, i3), (c1, i2, i3)] {
        if !cs(mu, c) {
            keep_nearest(&mut best, s, s1d(s, e1, e2));
        }
    }
    best.map_or_else(|| Sub::one(i1), |(sub, _)| sub)
}

/// The point of the tetrahedron `s[0..4]` nearest the origin.
///
/// `c_j` is the cofactor of the bottom row of `[s1 s2 s3 s4; 1 1 1 1]`,
/// plus or minus the triple product of the other three vertices, and
/// `c_j / det` is the origin's barycentric coordinate. All four matching
/// the determinant's sign means the origin is inside. Otherwise every
/// facet whose test fails is searched.
fn s3d(s: &[DVec3; 4]) -> Sub {
    let [s1, s2, s3, s4] = *s;
    let c1 = -s2.dot(s3.cross(s4));
    let c2 = s1.dot(s3.cross(s4));
    let c3 = -s1.dot(s2.cross(s4));
    let c4 = s1.dot(s2.cross(s3));
    let det = c1 + c2 + c3 + c4;
    if cs(det, c1) && cs(det, c2) && cs(det, c3) && cs(det, c4) {
        return Sub {
            n: 4,
            idx: [0, 1, 2, 3],
            lam: [c1 / det, c2 / det, c3 / det, c4 / det],
        };
    }
    // The facet without the oldest vertex comes first (it wins ties).
    let mut best = None;
    for (c, f) in [
        (c4, [0, 1, 2]),
        (c3, [0, 1, 3]),
        (c2, [0, 2, 3]),
        (c1, [1, 2, 3]),
    ] {
        if !cs(det, c) {
            let [i1, i2, i3] = f;
            keep_nearest(&mut best, s, s2d(s, i1, i2, i3));
        }
    }
    best.map_or_else(|| Sub::one(0), |(sub, _)| sub)
}

/// The signed-volumes sub-algorithm: the part of the simplex `s[0..n]`
/// (newest vertex first, `n` from 1 to 4) that supports its point nearest
/// the origin, with the weights.
fn signed_volumes(s: &[DVec3; 4], n: usize) -> Sub {
    match n {
        2 => s1d(s, 0, 1),
        3 => s2d(s, 0, 1, 2),
        4 => s3d(s),
        _ => Sub::one(0),
    }
}

/// The simplex GJK walks with: up to four CSO vertices, newest first, and
/// the weights of its point nearest the origin.
struct Simplex {
    verts: [Vert; 4],
    lam: [f64; 4],
    n: usize,
}

impl Simplex {
    fn witnesses(&self) -> (DVec3, DVec3) {
        let mut on_a = DVec3::ZERO;
        let mut on_b = DVec3::ZERO;
        for (vert, &l) in self.verts.iter().zip(&self.lam).take(self.n) {
            on_a += vert.pa * l;
            on_b += vert.pb * l;
        }
        (on_a, on_b)
    }

    /// `w` is already a vertex (bitwise, or within 1e-12 of its size).
    fn holds(&self, w: DVec3) -> bool {
        let tol = 1e-12 * w.length().max(1.0);
        self.verts
            .iter()
            .take(self.n)
            .any(|s| (s.w - w).length_squared() <= tol * tol)
    }

    /// The simplex with `vert` added in front.
    fn pushed(&self, vert: Vert) -> ([Vert; 4], usize) {
        let [a, b, c, _] = self.verts;
        ([vert, a, b, c], (self.n + 1).min(4))
    }

    fn separated(&self, v: DVec3, lower: f64, iterations: u32) -> GjkResult {
        let (on_a, on_b) = self.witnesses();
        let distance = v.length();
        GjkResult {
            distance,
            // Rounding must not put the lower bound above the upper one.
            lower_bound: lower.min(distance),
            on_a,
            on_b,
            intersecting: false,
            iterations,
        }
    }

    fn touching(&self, iterations: u32) -> GjkResult {
        let (on_a, on_b) = self.witnesses();
        GjkResult {
            distance: 0.0,
            lower_bound: 0.0,
            on_a,
            on_b,
            intersecting: true,
            iterations,
        }
    }
}

/// The distance between two convex sets, with the nearest points on each.
///
/// Always ends: at most [`MAX_ITERATIONS`] support evaluations. Both sets
/// must be given in the same frame. Non-finite input gives a non-finite
/// answer, never a panic.
#[must_use]
pub fn distance(a: &impl Support, b: &impl Support) -> GjkResult {
    let (result, cut_short) = walk(a, b, MAX_ITERATIONS);
    if cut_short {
        CAP_HITS.fetch_add(1, Ordering::Relaxed);
        #[cfg(test)]
        CAP_HITS_HERE.with(|hits| hits.set(hits.get() + 1));
    }
    result
}

/// GJK with at most `cap` support evaluations: the answer, and whether the
/// cap ended the walk. A walk cut short still returns valid bounds:
/// `distance` from a point pair of the two sets, `lower_bound` from the
/// support planes seen so far.
fn walk(a: &impl Support, b: &impl Support, cap: u32) -> (GjkResult, bool) {
    let (pa, pb) = (a.any_point(), b.any_point());
    let first = Vert { w: pa - pb, pa, pb };
    let mut sx = Simplex {
        verts: [first; 4],
        lam: [1.0, 0.0, 0.0, 0.0],
        n: 1,
    };
    let mut v = first.w;
    if v == DVec3::ZERO {
        return (sx.touching(0), false);
    }
    let mut lower = 0.0_f64;
    for k in 1..=cap {
        let vv = v.length_squared();
        let v_len = vv.sqrt();
        let pa = a.support(-v);
        let pb = b.support(v);
        let w = pa - pb;
        let vw = v.dot(w);
        // Every CSO point x has v·x >= v·w, so |x| >= v·w / |v|.
        lower = lower.max(vw / v_len);
        if sx.holds(w) || vv - vw <= EPS_REL * EPS_REL * vv {
            return (sx.separated(v, lower, k), false);
        }
        let (verts, n) = sx.pushed(Vert { w, pa, pb });
        let ws = verts.map(|s| s.w);
        let sub = signed_volumes(&ws, n);
        let v_new = sub.point(&ws);
        let max_w2 = ws
            .iter()
            .take(n)
            .map(|s| s.length_squared())
            .fold(0.0, f64::max);
        let mut next = Simplex {
            verts,
            lam: [0.0; 4],
            n: sub.n,
        };
        for (slot, (i, l)) in sub.terms().enumerate() {
            next.verts[slot] = verts[i];
            next.lam[slot] = l;
        }
        if sub.n == 4 || v_new.length_squared() <= EPS_TOL * max_w2 {
            return (next.touching(k), false);
        }
        // Monotonicity guard: a step that does not come closer (rounding
        // on a degenerate simplex, or a NaN) ends the query on the last
        // good point.
        let progress = v_len - 1e-15 * v_len.max(1.0);
        if v_new.length().partial_cmp(&progress) != Some(std::cmp::Ordering::Less) {
            return (sx.separated(v, lower, k), false);
        }
        sx = next;
        v = v_new;
    }
    (sx.separated(v, lower, cap), true)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::super::shape::{ConvexPolytope, Placed, Tri};
    use super::super::testkit::{
        Lcg, Solid, arb_box, arb_pose, arb_solid, box_corners, box_tetrahedra, closest_on_triangle,
        cuboid, frustum, on_segment, on_triangle, prism, seg_seg,
    };
    use super::*;
    use glam::DQuat;
    use proptest::prelude::*;
    use station_model::scene::Pose;

    /// The simplex `pts` (newest first) seen from the query point `q`.
    fn about(pts: &[DVec3], q: DVec3) -> ([DVec3; 4], usize) {
        let mut s = [DVec3::ZERO; 4];
        for (slot, p) in s.iter_mut().zip(pts) {
            *slot = *p - q;
        }
        (s, pts.len())
    }

    /// Runs the sub-algorithm for the point `q` and returns the nearest
    /// point of the simplex (in the caller's coordinates) and the indices
    /// that support it, sorted.
    fn nearest_on(pts: &[DVec3], q: DVec3) -> (DVec3, Vec<usize>) {
        let (s, n) = about(pts, q);
        let sub = signed_volumes(&s, n);
        let sum: f64 = sub.terms().map(|(_, l)| l).sum();
        assert!((sum - 1.0).abs() < 1e-12, "weights sum to {sum}");
        assert!(sub.terms().all(|(_, l)| l > 0.0), "{sub:?}");
        let mut idx: Vec<usize> = sub.terms().map(|(i, _)| i).collect();
        idx.sort_unstable();
        (sub.point(&s) + q, idx)
    }

    #[test]
    fn compare_signs_is_strict() {
        assert!(cs(2.0, 0.1) && cs(-2.0, -0.1));
        assert!(!cs(2.0, -0.1) && !cs(-2.0, 0.1));
        assert!(!cs(0.0, 1.0) && !cs(1.0, 0.0) && !cs(0.0, 0.0) && !cs(-0.0, -1.0));
        assert!(!cs(f64::NAN, 1.0) && !cs(1.0, f64::NAN) && !cs(f64::NAN, f64::NAN));
    }

    #[test]
    fn s1d_both_vertex_regions_and_edge() {
        let a = DVec3::new(1.0, 2.0, 3.0);
        let b = DVec3::new(5.0, 4.0, 1.0);
        let dir = b - a; // (4, 2, -2)
        // A vector exactly across the segment (4 - 2 - 2 = 0): moving the
        // query along it does not move the nearest point. Every number
        // here is exact in binary, so the region borders are exact too.
        let side = DVec3::new(1.0, -1.0, 1.0);
        assert_eq!(dir.dot(side), 0.0);
        // Before a: the vertex a. The same with the vertices swapped (the
        // newest vertex is then the one that drops out).
        let q = a - dir * 0.5 + side;
        assert_eq!(nearest_on(&[a, b], q), (a, vec![0]));
        assert_eq!(nearest_on(&[b, a], q), (a, vec![1]));
        // Past b: the vertex b.
        let q = b + dir * 2.0 - side * 0.25;
        assert_eq!(nearest_on(&[a, b], q), (b, vec![1]));
        assert_eq!(nearest_on(&[b, a], q), (b, vec![0]));
        // Beside the segment: the foot of the perpendicular, both vertices.
        for u in [0.125, 0.5, 0.875] {
            let foot = a + dir * u;
            let q = foot + side * 3.0;
            let (p, idx) = nearest_on(&[a, b], q);
            assert!((p - foot).length() < 1e-12, "u = {u}: {p}");
            assert_eq!(idx, vec![0, 1]);
        }
        // Exactly at an end's perpendicular plane: that end alone.
        assert_eq!(nearest_on(&[a, b], a + side), (a, vec![0]));
        assert_eq!(nearest_on(&[a, b], b + side), (b, vec![1]));
        // A segment without length is its first point.
        assert_eq!(nearest_on(&[a, a], q), (a, vec![0]));
    }

    #[test]
    fn s2d_every_region_of_a_triangle() {
        let a = DVec3::new(0.0, 0.0, 1.0);
        let b = DVec3::new(6.0, 0.0, 2.0);
        let c = DVec3::new(1.0, 5.0, 0.0);
        let n = (b - a).cross(c - a).normalize();
        let centre = (a + b + c) / 3.0;
        // (query point in the triangle's plane, expected supporting set)
        let out = |p: DVec3| centre + (p - centre) * 3.0; // pushed outward
        let cases: [(DVec3, Vec<usize>); 7] = [
            (a * 0.5 + b * 0.25 + c * 0.25, vec![0, 1, 2]), // interior
            (out((a + b) * 0.5), vec![0, 1]),               // beyond edge ab
            (out((b + c) * 0.5), vec![1, 2]),               // beyond edge bc
            (out((a + c) * 0.5), vec![0, 2]),               // beyond edge ca
            (out(a), vec![0]),                              // beyond vertex a
            (out(b), vec![1]),                              // beyond vertex b
            (out(c), vec![2]),                              // beyond vertex c
        ];
        for (in_plane, want) in &cases {
            // Above and below the plane, and in it.
            for h in [4.0, -2.5, 0.0] {
                let q = *in_plane + n * h;
                // Every order of the vertices gives the same point; the
                // supporting set is the same set of corners.
                for order in [[0, 1, 2], [1, 2, 0], [2, 0, 1], [0, 2, 1], [2, 1, 0]] {
                    let tri = [a, b, c];
                    let pts = order.map(|i| tri[i]);
                    let (p, idx) = nearest_on(&pts, q);
                    let truth = closest_on_triangle(q, a, b, c);
                    assert!(
                        (p - truth).length() < 1e-12,
                        "region {want:?}, h {h}, order {order:?}: {p} vs {truth}"
                    );
                    let mut corners: Vec<usize> = idx.iter().map(|&i| order[i]).collect();
                    corners.sort_unstable();
                    assert_eq!(&corners, want, "h {h}, order {order:?}");
                }
            }
        }
    }

    #[test]
    fn s2d_of_a_triangle_without_area_searches_its_edges() {
        // Three points on a line: the nearest point of the longest edge.
        let a = DVec3::new(0.0, 0.0, 0.0);
        let b = DVec3::new(10.0, 0.0, 0.0);
        let c = DVec3::new(4.0, 0.0, 0.0);
        let (p, _) = nearest_on(&[a, b, c], DVec3::new(7.0, 3.0, 0.0));
        assert!((p - DVec3::new(7.0, 0.0, 0.0)).length() < 1e-12, "{p}");
        let (p, _) = nearest_on(&[c, a, b], DVec3::new(-2.0, 3.0, 1.0));
        assert_eq!(p, a);
        // Three times the same point.
        let (p, idx) = nearest_on(&[b, b, b], DVec3::new(1.0, 1.0, 1.0));
        assert_eq!((p, idx.len()), (b, 1));
    }

    #[test]
    fn s3d_inside_and_each_facet() {
        let t = [
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(8.0, 0.0, 1.0),
            DVec3::new(1.0, 7.0, 0.0),
            DVec3::new(2.0, 2.0, 9.0),
        ];
        let centre = (t[0] + t[1] + t[2] + t[3]) / 4.0;
        // Inside: all four vertices, and the point is the query itself.
        for q in [centre, centre * 0.5 + t[3] * 0.5, t[0] * 0.7 + centre * 0.3] {
            let (p, idx) = nearest_on(&t, q);
            assert_eq!(idx, vec![0, 1, 2, 3]);
            assert!((p - q).length() < 1e-12);
        }
        // Outside each facet, straight out from its middle: that facet's
        // three vertices, and its middle as the nearest point.
        for skip in 0..4 {
            let f: Vec<usize> = (0..4).filter(|&i| i != skip).collect();
            let mid = (t[f[0]] + t[f[1]] + t[f[2]]) / 3.0;
            let mut normal = (t[f[1]] - t[f[0]]).cross(t[f[2]] - t[f[0]]).normalize();
            if normal.dot(t[skip] - mid) > 0.0 {
                normal = -normal;
            }
            let q = mid + normal * 3.5;
            let (p, idx) = nearest_on(&t, q);
            assert_eq!(idx, f, "facet without vertex {skip}");
            assert!((p - mid).length() < 1e-12, "{p} vs {mid}");
            // The same tetrahedron with its vertices in another order.
            let turned = [t[3], t[1], t[0], t[2]];
            let (p2, _) = nearest_on(&turned, q);
            assert!((p2 - mid).length() < 1e-12);
        }
        // Beyond each edge and each vertex: compared with the brute-force
        // minimum over the four facets.
        let brute = |q: DVec3| {
            let mut best = (f64::INFINITY, DVec3::ZERO);
            for skip in 0..4 {
                let f: Vec<usize> = (0..4).filter(|&i| i != skip).collect();
                let p = closest_on_triangle(q, t[f[0]], t[f[1]], t[f[2]]);
                if (p - q).length() < best.0 {
                    best = ((p - q).length(), p);
                }
            }
            best.1
        };
        for i in 0..4 {
            let q = centre + (t[i] - centre) * 2.5;
            let (p, idx) = nearest_on(&t, q);
            assert_eq!(idx, vec![i], "beyond vertex {i}");
            assert!((p - t[i]).length() < 1e-12);
            for j in (i + 1)..4 {
                let mid = (t[i] + t[j]) * 0.5;
                let q = centre + (mid - centre) * 3.0;
                let truth = brute(q);
                // The case is what it says: the nearest point is on the
                // edge, away from both of its ends.
                assert!(on_segment(truth, t[i], t[j], 1e-9), "edge {i}-{j}");
                assert!((truth - t[i]).length() > 0.5 && (truth - t[j]).length() > 0.5);
                let (p, idx) = nearest_on(&t, q);
                assert_eq!(idx, vec![i, j], "beyond edge {i}-{j}");
                assert!((p - truth).length() < 1e-12);
            }
        }
        // A flat tetrahedron (four points in a plane) with the query in
        // that plane: no volume, every facet is searched.
        let flat = [
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(4.0, 0.0, 0.0),
            DVec3::new(4.0, 4.0, 0.0),
            DVec3::new(0.0, 4.0, 0.0),
        ];
        let (p, _) = nearest_on(&flat, DVec3::new(6.0, 1.0, 0.0));
        assert!((p - DVec3::new(4.0, 1.0, 0.0)).length() < 1e-12, "{p}");
        let (p, _) = nearest_on(&flat, DVec3::new(1.0, 3.0, 5.0));
        assert!((p - DVec3::new(1.0, 3.0, 0.0)).length() < 1e-12, "{p}");
    }

    fn poly(points: &[[f64; 3]]) -> ConvexPolytope {
        ConvexPolytope::new(points.iter().map(|p| DVec3::from_array(*p)).collect()).unwrap()
    }

    /// The result's own promises, whatever the shapes.
    fn check_result(r: &GjkResult) {
        assert!(r.iterations < MAX_ITERATIONS, "{r:?}");
        assert!(r.lower_bound >= 0.0 && r.lower_bound <= r.distance, "{r:?}");
        if r.intersecting {
            assert_eq!((r.distance, r.lower_bound), (0.0, 0.0));
        } else {
            assert!(
                ((r.on_a - r.on_b).length() - r.distance).abs() < 1e-9,
                "{r:?}"
            );
        }
    }

    #[test]
    fn separated_boxes_distance_is_exact() {
        let a = cuboid([0.0, 0.0, 0.0], [10.0, 20.0, 30.0]);
        // Face to face: 7.5 along X.
        let b = cuboid([17.5, 5.0, 5.0], [40.0, 8.0, 9.0]);
        let r = distance(&a, &b);
        check_result(&r);
        assert!(!r.intersecting);
        assert!((r.distance - 7.5).abs() < 1e-12, "{r:?}");
        assert!(r.lower_bound >= 7.5 * (1.0 - 1e-12), "{r:?}");
        assert!((r.on_a.x - 10.0).abs() < 1e-12 && (r.on_b.x - 17.5).abs() < 1e-12);
        // The witnesses face each other inside both faces.
        assert!((r.on_a.y - r.on_b.y).abs() < 1e-9 && (r.on_a.z - r.on_b.z).abs() < 1e-9);
        assert!((5.0..=8.0).contains(&r.on_a.y) && (5.0..=9.0).contains(&r.on_a.z));
        // Edge to edge: 3 along X and 4 along Y.
        let b = cuboid([13.0, 24.0, 10.0], [15.0, 26.0, 12.0]);
        let r = distance(&a, &b);
        check_result(&r);
        assert!((r.distance - 5.0).abs() < 1e-12, "{r:?}");
        // Corner to corner: (2, 3, 6) has length 7. Both orders.
        let b = cuboid([12.0, 23.0, 36.0], [13.0, 24.0, 37.0]);
        for r in [distance(&a, &b), distance(&b, &a)] {
            check_result(&r);
            assert!((r.distance - 7.0).abs() < 1e-12, "{r:?}");
            assert!(r.lower_bound >= 7.0 * (1.0 - 1e-12), "{r:?}");
        }
        let r = distance(&a, &b);
        assert_eq!(r.on_a, DVec3::new(10.0, 20.0, 30.0));
        assert_eq!(r.on_b, DVec3::new(12.0, 23.0, 36.0));
        // The same query cut short: the two bounds are apart and the true
        // distance, 7, lies between them. They close as the walk goes on.
        let mut last = (0.0_f64, f64::INFINITY);
        let mut apart = 0;
        for cap in 1..=r.iterations {
            let (cut, was_cut) = walk(&a, &b, cap);
            assert!(cut.lower_bound <= 7.0 + 1e-12 && cut.distance >= 7.0 - 1e-12);
            assert!(
                cut.lower_bound >= last.0 && cut.distance <= last.1,
                "{cut:?}"
            );
            assert_eq!(was_cut, cap < r.iterations, "cap {cap}");
            apart += usize::from(cut.distance - cut.lower_bound > 1e-3);
            last = (cut.lower_bound, cut.distance);
        }
        assert!(apart >= 1, "no cut walk had its bounds apart");
        assert_eq!(last, (r.lower_bound, r.distance));
    }

    #[test]
    fn touching_faces_give_zero() {
        let a = cuboid([0.0, 0.0, 0.0], [10.0, 20.0, 30.0]);
        // A box resting on the top face, a box sharing a whole face, one
        // sharing an edge and one sharing a corner.
        for b in [
            cuboid([2.0, 3.0, 30.0], [4.0, 5.0, 31.0]),
            cuboid([10.0, 0.0, 0.0], [12.0, 20.0, 30.0]),
            cuboid([10.0, 20.0, 5.0], [11.0, 21.0, 6.0]),
            cuboid([10.0, 20.0, 30.0], [11.0, 21.0, 31.0]),
        ] {
            for r in [distance(&a, &b), distance(&b, &a)] {
                check_result(&r);
                assert!(r.distance <= 1e-9, "{r:?}");
                assert!((r.on_a - r.on_b).length() <= 1e-9, "{r:?}");
            }
        }
        // A box resting on a plate's top triangle (coordinates that are
        // not exact in binary).
        let plate = Tri([
            DVec3::new(-50.1, -50.3, 0.7),
            DVec3::new(80.7, -40.9, 0.7),
            DVec3::new(-20.3, 90.1, 0.7),
        ]);
        let block = cuboid([1.1, 2.3, 0.7], [9.7, 8.9, 5.3]);
        let r = distance(&block, &plate);
        check_result(&r);
        assert!(r.distance <= 1e-9, "{r:?}");
    }

    #[test]
    fn overlapping_boxes_intersect() {
        let a = cuboid([0.0, 0.0, 0.0], [10.0, 20.0, 30.0]);
        for b in [
            cuboid([9.0, 19.0, 29.0], [15.0, 25.0, 35.0]), // a corner inside
            cuboid([2.0, 2.0, 2.0], [3.0, 3.0, 3.0]),      // wholly inside
            cuboid([-5.0, 8.0, 12.0], [25.0, 9.0, 13.0]),  // a bar through it
            cuboid([9.999, -100.0, -100.0], [50.0, 100.0, 100.0]), // 1 µm deep
        ] {
            for r in [distance(&a, &b), distance(&b, &a)] {
                check_result(&r);
                assert!(r.intersecting, "{r:?}");
                assert_eq!(r.distance, 0.0);
            }
        }
    }

    #[test]
    fn identical_shapes_intersect() {
        let a = cuboid([1.0, 2.0, 3.0], [4.0, 6.0, 8.0]);
        let r = distance(&a, &a);
        assert!(r.intersecting && r.distance == 0.0 && r.iterations == 0);
        // The same box with its corners listed backwards, so the first
        // points differ and the walk has to find the overlap.
        let mut rev: Vec<DVec3> = a.vertices().to_vec();
        rev.reverse();
        let b = ConvexPolytope::new(rev).unwrap();
        let r = distance(&a, &b);
        check_result(&r);
        assert!(r.intersecting && r.iterations > 0, "{r:?}");
        // The same prism under the same pose, and a point with itself.
        let p = prism(40.0, 25.0, 300.0, 28);
        let pose = Pose {
            translation: DVec3::new(100.0, -50.0, 20.0),
            rotation: DQuat::from_axis_angle(DVec3::new(1.0, 1.0, 0.0).normalize(), 0.4),
        };
        let placed = Placed { shape: &p, pose };
        assert!(distance(&placed, &placed).intersecting);
        let pt = poly(&[[3.0, 4.0, 5.0]]);
        assert!(distance(&pt, &pt).intersecting);
    }

    #[test]
    fn needle_and_zero_area_triangles() {
        let block = cuboid([0.0, 0.0, 5.0], [10.0, 10.0, 9.0]);
        // A needle: 1000 mm long, 1e-9 mm wide, 5 mm under the block.
        let needle = Tri([
            DVec3::new(-500.0, 3.0, 0.0),
            DVec3::new(500.0, 3.0, 0.0),
            DVec3::new(0.0, 3.0 + 1e-9, 0.0),
        ]);
        let r = distance(&block, &needle);
        check_result(&r);
        assert!((r.distance - 5.0).abs() < 1e-9, "{r:?}");
        assert!(r.lower_bound > 5.0 - 1e-6, "{r:?}");
        // No area at all: three points on a line, beside the block.
        let line = Tri([
            DVec3::new(15.0, -30.0, 7.0),
            DVec3::new(15.0, 60.0, 7.0),
            DVec3::new(15.0, 2.0, 7.0),
        ]);
        let r = distance(&block, &line);
        check_result(&r);
        assert!((r.distance - 5.0).abs() < 1e-12, "{r:?}");
        // The same line through the block.
        let through = Tri([
            DVec3::new(5.0, -30.0, 7.0),
            DVec3::new(5.0, 60.0, 7.0),
            DVec3::new(5.0, 2.0, 7.0),
        ]);
        let r = distance(&through, &block);
        check_result(&r);
        assert!(r.intersecting, "{r:?}");
        // Three times the same corner: a point, (3, 4, 12) from the block.
        let dot = Tri([DVec3::new(13.0, 14.0, 21.0); 3]);
        let r = distance(&dot, &block);
        check_result(&r);
        assert!((r.distance - 13.0).abs() < 1e-12, "{r:?}");
        // A sliver against a sliver, crossing 2 mm apart.
        let other = Tri([
            DVec3::new(0.0, -400.0, 2.0),
            DVec3::new(1e-7, 0.0, 2.0),
            DVec3::new(0.0, 400.0, 2.0),
        ]);
        let r = distance(&needle, &other);
        check_result(&r);
        assert!((r.distance - 2.0).abs() < 1e-9, "{r:?}");
    }

    #[test]
    fn duplicate_vertices() {
        // Every corner three times, and a few inner points: the same solid.
        let plain = cuboid([0.0, 0.0, 0.0], [10.0, 20.0, 30.0]);
        let mut pts = Vec::new();
        for v in plain.vertices() {
            pts.extend([*v, *v, *v]);
        }
        pts.extend([DVec3::new(5.0, 5.0, 5.0), DVec3::new(5.0, 5.0, 5.0)]);
        let dup = ConvexPolytope::new(pts).unwrap();
        let other = cuboid([13.0, 24.0, 42.0], [15.0, 26.0, 44.0]);
        let r = distance(&dup, &other);
        check_result(&r);
        assert!((r.distance - 13.0).abs() < 1e-12, "{r:?}"); // (3, 4, 12)
        let r = distance(&dup, &dup);
        assert!(r.intersecting);
        let inside = cuboid([1.0, 1.0, 1.0], [2.0, 2.0, 2.0]);
        let r = distance(&inside, &dup);
        check_result(&r);
        assert!(r.intersecting, "{r:?}");
        // A segment whose two ends are the same point.
        let seg = poly(&[[20.0, 10.0, 15.0], [20.0, 10.0, 15.0]]);
        let r = distance(&seg, &dup);
        check_result(&r);
        assert!((r.distance - 10.0).abs() < 1e-12, "{r:?}");
    }

    #[test]
    fn far_from_origin_1e5() {
        let off = DVec3::new(1.0e5, -1.0e5, 1.0e5);
        let shift = |p: &ConvexPolytope| {
            ConvexPolytope::new(p.vertices().iter().map(|v| *v + off).collect()).unwrap()
        };
        let a = shift(&cuboid([0.0, 0.0, 0.0], [10.0, 20.0, 30.0]));
        let b = shift(&cuboid([13.25, 5.0, 5.0], [40.0, 8.0, 9.0]));
        let r = distance(&a, &b);
        check_result(&r);
        assert!((r.distance - 3.25).abs() < 1e-9, "{r:?}");
        assert!((r.on_a.x - (1.0e5 + 10.0)).abs() < 1e-9);
        // Corner to corner, and overlapping, at the same place.
        let c = shift(&cuboid([12.0, 23.0, 36.0], [13.0, 24.0, 37.0]));
        let r = distance(&a, &c);
        check_result(&r);
        assert!((r.distance - 7.0).abs() < 1e-9, "{r:?}");
        let d = shift(&cuboid([9.5, 19.5, 29.5], [13.0, 24.0, 37.0]));
        let r = distance(&a, &d);
        check_result(&r);
        assert!(r.intersecting, "{r:?}");
        // A prism turned and placed far out, against a triangle 2 mm above
        // its top face.
        let p = prism(60.0, 60.0, 100.0, 28);
        let pose = Pose::from_translation(off);
        let placed = Placed { shape: &p, pose };
        let tri = Tri([
            off + DVec3::new(-10.0, -10.0, 102.0),
            off + DVec3::new(30.0, -5.0, 102.0),
            off + DVec3::new(0.0, 25.0, 102.0),
        ]);
        let r = distance(&placed, &tri);
        check_result(&r);
        assert!((r.distance - 2.0).abs() < 1e-9, "{r:?}");
    }

    #[test]
    fn parallel_edges_witnesses_on_both() {
        // Two parallel segments 5 apart that overlap for part of their
        // length: the nearest pair is not unique.
        let (a0, a1) = (DVec3::new(0.0, 0.0, 0.0), DVec3::new(10.0, 0.0, 0.0));
        let (b0, b1) = (DVec3::new(4.0, 3.0, 4.0), DVec3::new(25.0, 3.0, 4.0));
        let a = ConvexPolytope::new(vec![a0, a1]).unwrap();
        let b = ConvexPolytope::new(vec![b0, b1]).unwrap();
        for (r, flip) in [(distance(&a, &b), false), (distance(&b, &a), true)] {
            check_result(&r);
            assert!((r.distance - 5.0).abs() < 1e-12, "{r:?}");
            let (pa, pb) = if flip {
                (r.on_b, r.on_a)
            } else {
                (r.on_a, r.on_b)
            };
            assert!(on_segment(pa, a0, a1, 1e-9), "{pa} is not on a");
            assert!(on_segment(pb, b0, b1, 1e-9), "{pb} is not on b");
            assert!(((pa - pb).length() - 5.0).abs() < 1e-9);
        }
        // Two boxes whose parallel edges are nearest: (3, 4) across.
        let a = cuboid([0.0, 0.0, 0.0], [10.0, 20.0, 30.0]);
        let b = cuboid([13.0, 24.0, -5.0], [15.0, 26.0, 50.0]);
        let r = distance(&a, &b);
        check_result(&r);
        assert!((r.distance - 5.0).abs() < 1e-12, "{r:?}");
        assert!(on_segment(
            r.on_a,
            DVec3::new(10.0, 20.0, 0.0),
            DVec3::new(10.0, 20.0, 30.0),
            1e-9
        ));
        assert!(on_segment(
            r.on_b,
            DVec3::new(13.0, 24.0, -5.0),
            DVec3::new(13.0, 24.0, 50.0),
            1e-9
        ));
        // Two parallel faces: the witnesses lie in both faces.
        let c = cuboid([-3.0, 5.0, 36.5], [4.0, 9.0, 40.0]);
        let r = distance(&a, &c);
        check_result(&r);
        assert!((r.distance - 6.5).abs() < 1e-12, "{r:?}");
        assert!((r.on_a.z - 30.0).abs() < 1e-12 && (r.on_b.z - 36.5).abs() < 1e-12);
        assert!((0.0..=4.0).contains(&r.on_a.x) && (5.0..=9.0).contains(&r.on_a.y));
        assert!((r.on_a.x - r.on_b.x).abs() < 1e-9 && (r.on_a.y - r.on_b.y).abs() < 1e-9);
    }

    #[test]
    fn flat_final_simplex_near_the_origin() {
        // A block a hair above a large plate triangle: the last simplex is
        // a thin sliver of the CSO right next to the origin. Gaps from
        // just above the contact tolerance (1e-7 of the shapes' spread,
        // about 2e-5 mm here) up.
        let plate = Tri([
            DVec3::new(-80.3, -70.1, 0.0),
            DVec3::new(120.7, -40.9, 0.0),
            DVec3::new(-20.3, 110.1, 0.0),
        ]);
        for gap in [1e-3, 0.02, 1.5] {
            let block = cuboid([1.1, 2.3, gap], [9.7, 8.9, gap + 4.6]);
            for r in [distance(&block, &plate), distance(&plate, &block)] {
                check_result(&r);
                assert!(!r.intersecting, "gap {gap}: {r:?}");
                assert!((r.distance - gap).abs() <= 1e-9, "gap {gap}: {r:?}");
                assert!(r.lower_bound >= gap * (1.0 - 1e-6), "gap {gap}: {r:?}");
            }
            // The same with the block tilted a little, so one edge and
            // then one corner is nearest.
            for (axis, nearest) in [(DVec3::X, "edge"), (DVec3::new(1.0, 1.0, 0.0), "corner")] {
                let rotation = DQuat::from_axis_angle(axis.normalize(), 1e-3);
                let lowest = block
                    .vertices()
                    .iter()
                    .map(|v| (rotation * *v).z)
                    .fold(f64::INFINITY, f64::min);
                // Lifted so that the lowest point is `gap` above the plate.
                let tilted = Placed {
                    shape: &block,
                    pose: Pose {
                        translation: DVec3::new(0.0, 0.0, gap - lowest),
                        rotation,
                    },
                };
                let r = distance(&tilted, &plate);
                check_result(&r);
                assert!(!r.intersecting, "gap {gap}, {nearest} nearest: {r:?}");
                assert!(
                    (r.distance - gap).abs() <= 1e-9,
                    "gap {gap}, {nearest} nearest: {r:?}"
                );
            }
        }
    }

    #[test]
    fn frustum_against_triangles_matches_brute_force() {
        // A link-sized 28-sided frustum (58 vertices) under random poses
        // against random triangles, at robot size. The oracle cuts the
        // frustum into 84 tetrahedra. Shapes up to about 1 m apart: the
        // contact tolerance is 1e-7 of that, so the band is 4e-4 mm.
        let (link, pieces) = frustum(105.0, 80.0, 400.0, 28);
        assert_eq!((link.vertices().len(), pieces.len()), (58, 84));
        let band = 4e-4;
        let mut rng = Lcg::new(0x00f0_57a7_10ff);
        let (mut overlaps, mut aparts) = (0, 0);
        for case in 0..400 {
            let pose = rng.pose(200.0);
            let centre = pose.transform_point(DVec3::new(0.0, 0.0, 200.0));
            // Triangles of 20 to 300 mm, placed within reach of the link.
            let size = 20.0 + 140.0 * (rng.unit() + 1.0);
            let at = centre + rng.vec(260.0);
            let tri = [at + rng.vec(size), at + rng.vec(size), at + rng.vec(size)];
            let solid = Solid::new(tri.to_vec());
            let mut truth = f64::INFINITY;
            let (mut overlap, mut apart) = (false, true);
            for piece in &pieces {
                let piece = piece.moved(&pose);
                truth = truth.min(piece.feature_distance(&solid));
                match piece.sat_gap(&solid) {
                    Some(g) if g > band => {}
                    Some(g) if g < -band => (overlap, apart) = (true, false),
                    _ => apart = false,
                }
            }
            let placed = Placed { shape: &link, pose };
            let r = distance(&placed, &Tri(tri));
            check_result(&r);
            if overlap {
                overlaps += 1;
                assert!(r.intersecting, "case {case}: a piece overlaps but {r:?}");
            } else if apart {
                aparts += 1;
                assert!(!r.intersecting, "case {case}: apart by {truth} but {r:?}");
                assert!(
                    (r.distance - truth).abs() <= 1e-9,
                    "case {case}: distance {} vs oracle {truth}",
                    r.distance
                );
                assert!(r.lower_bound >= truth - 1e-8, "case {case}: {r:?}");
                assert!(solid.holds(r.on_b, 1e-7), "case {case}: {r:?}");
            } else {
                assert!(
                    (r.distance - truth).abs() <= 2.0 * band,
                    "case {case}: {r:?}"
                );
            }
        }
        // Both outcomes are well covered.
        assert!(
            overlaps >= 60 && aparts >= 60,
            "{overlaps} overlap, {aparts} apart"
        );
    }

    #[test]
    fn segment_through_triangle_interior() {
        let tri = Tri([
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(10.0, 0.0, 0.0),
            DVec3::new(0.0, 10.0, 0.0),
        ]);
        // Through the middle, both ends well away from the triangle.
        let seg = poly(&[[2.0, 3.0, -7.0], [3.0, 2.0, 9.0]]);
        for r in [distance(&seg, &tri), distance(&tri, &seg)] {
            check_result(&r);
            assert!(r.intersecting, "{r:?}");
            // The shared point is where the segment meets the plane z = 0
            // (found to within the contact tolerance).
            let hit = DVec3::new(2.0 + 7.0 / 16.0, 3.0 - 7.0 / 16.0, 0.0);
            assert!((r.on_a - hit).length() < 1e-4, "{r:?}");
            assert!((r.on_b - hit).length() < 1e-4, "{r:?}");
        }
        // The same segment stopped 0.5 short of the plane.
        let short = poly(&[[2.0, 3.0, -7.0], [2.4, 2.6, -0.5]]);
        let r = distance(&short, &tri);
        check_result(&r);
        assert!(!r.intersecting);
        assert!((r.distance - 0.5).abs() < 1e-12, "{r:?}");
        // Past the hypotenuse: no hit, the distance to that edge.
        let beside = poly(&[[8.0, 8.0, -7.0], [8.0, 8.0, 9.0]]);
        let r = distance(&beside, &tri);
        check_result(&r);
        assert!((r.distance - 3.0 * 2.0_f64.sqrt()).abs() < 1e-12, "{r:?}");
        // A point against the triangle: above its inside, and on it.
        let above = poly(&[[2.0, 2.0, 6.0]]);
        assert!((distance(&above, &tri).distance - 6.0).abs() < 1e-12);
        let on = poly(&[[2.0, 2.0, 0.0]]);
        assert!(distance(&on, &tri).distance <= 1e-9);
    }

    #[test]
    fn gjk_never_hits_the_iteration_cap_in_tests() {
        // A fixed battery of the shapes collisions use: 28-sided frustums
        // (the robot's link shells), boxes and triangles, at random poses
        // that leave them apart, touching and overlapping.
        let cap_hits_before = cap_hits_on_this_thread();
        let mut rng = Lcg::new(0x5eed_c011_1de5);
        let frustum = prism(105.0, 80.0, 400.0, 28);
        let drum = prism(195.0, 195.0, 60.0, 28);
        let block = cuboid([-150.0, -100.0, -40.0], [150.0, 100.0, 40.0]);
        let shapes = [&frustum, &drum, &block];
        let mut most = 0;
        let mut touching = 0;
        let mut loose = 0;
        let mut tally = |r: &GjkResult| {
            check_result(r);
            most = most.max(r.iterations);
            touching += usize::from(r.intersecting);
            loose += usize::from(r.lower_bound < r.distance * (1.0 - 1e-6));
        };
        for i in 0..6000 {
            let a = shapes[i % 3];
            let b = shapes[(i / 3) % 3];
            let pose_a = rng.pose(300.0);
            // Every third pair is pulled to within reach of the first.
            let reach = if i % 3 == 0 { 250.0 } else { 900.0 };
            let pose_b = Pose {
                translation: pose_a.translation + rng.vec(reach),
                rotation: rng.pose(0.0).rotation,
            };
            let pa = Placed {
                shape: a,
                pose: pose_a,
            };
            let pb = Placed {
                shape: b,
                pose: pose_b,
            };
            tally(&distance(&pa, &pb));
            // A triangle near the second shape, against the first.
            let c = pose_b.translation;
            let tri = Tri([c + rng.vec(400.0), c + rng.vec(400.0), c + rng.vec(400.0)]);
            tally(&distance(&pa, &tri));
        }
        // The battery really covers both outcomes (1695 of 12000 touch).
        assert!(touching > 1000 && touching < 6000, "{touching} of 12000");
        // The longest query used 18 support evaluations when this was
        // written; the cap is 64.
        assert!(most < MAX_ITERATIONS / 2, "a query used {most} iterations");
        // The lower bound conservative advancement steps by stays close to
        // the distance (near contact rounding keeps it from 1e-12).
        assert_eq!(loose, 0, "lower bounds more than 1e-6 under the distance");
        // No query of this battery was cut short (the count of this thread,
        // exact whatever runs beside it), and none of this test process up
        // to now. The process count is shared and read once, so the mesh
        // tests, whose queries run inside `TriMesh::distance_to`, check
        // their own thread's count themselves.
        assert_eq!(cap_hits_on_this_thread(), cap_hits_before);
        assert_eq!(iteration_cap_hits(), 0);
    }

    /// Checks one pair against the oracle. `scale` is the size of the
    /// coordinates in units of 2.5 mm: the band and the tolerance grow
    /// with it.
    fn check_against_oracle(a: &Solid, b: &Solid, scale: f64) -> Result<(), TestCaseError> {
        let band = 1e-6 * scale;
        let tol = 1e-9 * scale;
        let truth = a.feature_distance(b);
        let gap = a.sat_gap(b);
        let pa = a.polytope();
        let pb = b.polytope();
        let r = distance(&pa, &pb);
        prop_assert!(r.iterations < MAX_ITERATIONS, "{:?}", r);
        prop_assert!(
            r.lower_bound >= 0.0 && r.lower_bound <= r.distance,
            "{:?}",
            r
        );
        match gap {
            // Clearly apart: the distance of the nearest features.
            Some(g) if g > band => {
                prop_assert!(!r.intersecting, "apart by {} but {:?}", truth, r);
                prop_assert!(
                    (r.distance - truth).abs() <= tol,
                    "distance {} vs oracle {} ({:?})",
                    r.distance,
                    truth,
                    r
                );
                // The witnesses are points of the two shapes that far apart.
                prop_assert!(((r.on_a - r.on_b).length() - r.distance).abs() <= tol);
                prop_assert!(a.holds(r.on_a, tol), "{} is not on a", r.on_a);
                prop_assert!(b.holds(r.on_b, tol), "{} is not on b", r.on_b);
            }
            // Clearly overlapping (no axis separates, by more than the band).
            Some(g) if g < -band => {
                prop_assert!(r.intersecting, "overlap {} but {:?}", -g, r);
                prop_assert_eq!(r.distance, 0.0);
            }
            // Inside the band, or shapes too flat for an axis test: only
            // the distance has to agree, either answer is right.
            _ => {
                prop_assert!(
                    (r.distance - truth).abs() <= 2.0 * band,
                    "in the band: distance {} vs oracle {} ({:?})",
                    r.distance,
                    truth,
                    r
                );
            }
        }
        Ok(())
    }

    proptest! {
        // A failure prints its smallest case; no regression file is written
        // (as in the repository's other property tests).
        #![proptest_config(ProptestConfig {
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        /// Tetrahedra, triangles, segments and points, in coordinates of
        /// ±2.5 mm (so the contact tolerance, 1e-7 of the shapes' spread,
        /// stays under the 1e-6 mm band) and at robot size.
        #[test]
        fn gjk_matches_brute_force_on_tetrahedra_triangles_segments_points(
            a in arb_solid(),
            b in arb_solid(),
            big in any::<bool>(),
        ) {
            let scale = if big { 400.0 } else { 1.0 };
            let (a, b) = (a.scaled(scale), b.scaled(scale));
            check_against_oracle(&a, &b, scale)?;
            check_against_oracle(&b, &a, scale)?;
        }

        /// The same shapes under rigid poses, through `Placed` and `Tri`.
        #[test]
        fn gjk_matches_brute_force_under_poses(
            a in arb_solid(),
            b in arb_solid(),
            pose_a in arb_pose(3.0),
            pose_b in arb_pose(3.0),
        ) {
            // The shifts spread the shapes over up to 19 mm, so the
            // contact tolerance (1e-7 of that) needs a wider band.
            let band = 4e-6;
            let (ma, mb) = (a.moved(&pose_a), b.moved(&pose_b));
            let truth = ma.feature_distance(&mb);
            let gap = ma.sat_gap(&mb);
            let (pa, pb) = (a.polytope(), b.polytope());
            let placed_a = Placed { shape: &pa, pose: pose_a };
            // A triangle goes through `Tri`, anything else through `Placed`.
            let r = if let Some(tri) = mb.as_tri() {
                distance(&placed_a, &tri)
            } else {
                distance(&placed_a, &Placed { shape: &pb, pose: pose_b })
            };
            prop_assert!(r.iterations < MAX_ITERATIONS, "{:?}", r);
            match gap {
                Some(g) if g > band => {
                    prop_assert!(!r.intersecting, "apart by {} but {:?}", truth, r);
                    prop_assert!((r.distance - truth).abs() <= 1e-9, "{} vs {}", r.distance, truth);
                    prop_assert!(ma.holds(r.on_a, 1e-9) && mb.holds(r.on_b, 1e-9));
                }
                Some(g) if g < -band => prop_assert!(r.intersecting, "{:?}", r),
                _ => prop_assert!((r.distance - truth).abs() <= 2.0 * band),
            }
        }

        /// An eight-corner box (often with faces on the same 0.5 grid as
        /// the other shape, so resting and sliding contacts are common)
        /// against a tetrahedron, triangle, segment or point. The oracle
        /// cuts the box into six tetrahedra.
        #[test]
        fn gjk_matches_brute_force_on_boxes(
            corners in arb_box(),
            other in arb_solid(),
            pose in arb_pose(3.0),
            posed in any::<bool>(),
        ) {
            // As under poses above: up to 19 mm of spread.
            let band = 4e-6;
            let pose = if posed { pose } else { Pose::IDENTITY };
            let local = box_corners(corners.0, corners.1);
            let poly = ConvexPolytope::new(local.to_vec()).unwrap();
            let placed = Placed { shape: &poly, pose };
            let world = local.map(|c| pose.transform_point(c));
            let mut truth = f64::INFINITY;
            let (mut overlap, mut apart) = (false, true);
            for piece in box_tetrahedra(&world) {
                truth = truth.min(piece.feature_distance(&other));
                match piece.sat_gap(&other) {
                    Some(g) if g > band => {}
                    Some(g) if g < -band => (overlap, apart) = (true, false),
                    _ => apart = false,
                }
            }
            let r = match other.as_tri() {
                Some(tri) => distance(&placed, &tri),
                None => distance(&placed, &other.polytope()),
            };
            prop_assert!(r.iterations < MAX_ITERATIONS, "{:?}", r);
            if overlap {
                prop_assert!(r.intersecting, "a piece overlaps but {:?}", r);
            } else if apart {
                prop_assert!(!r.intersecting, "apart by {} but {:?}", truth, r);
                prop_assert!(
                    (r.distance - truth).abs() <= 1e-9,
                    "distance {} vs oracle {} ({:?})", r.distance, truth, r
                );
                prop_assert!(r.lower_bound >= truth - 1e-9 && r.lower_bound <= truth + 1e-9);
                prop_assert!(other.holds(r.on_b, 1e-9), "{} is not on the other shape", r.on_b);
            } else {
                prop_assert!(
                    (r.distance - truth).abs() <= 2.0 * band,
                    "in the band: distance {} vs oracle {} ({:?})", r.distance, truth, r
                );
            }
        }

        #[test]
        fn gjk_lower_bound_never_exceeds_true_distance(
            a in arb_solid(),
            b in arb_solid(),
        ) {
            let band = 1e-6;
            let truth = a.feature_distance(&b);
            let gap = a.sat_gap(&b);
            let (pa, pb) = (a.polytope(), b.polytope());
            let r = distance(&pa, &pb);
            // Whatever the case, the nearest features are never closer
            // than the lower bound.
            prop_assert!(
                r.lower_bound <= truth + 1e-9,
                "lower bound {} above the oracle {}", r.lower_bound, truth
            );
            // A finished walk has its two bounds together, which says
            // little about the lower one. A walk cut short after 1 to 5
            // support evaluations has them apart: the bounds must still
            // bracket the true distance.
            for cap in 1..=5 {
                let (cut, _) = walk(&pa, &pb, cap);
                prop_assert!(
                    cut.lower_bound <= truth + 1e-9,
                    "cut at {}: lower bound {} above the oracle {}", cap, cut.lower_bound, truth
                );
                prop_assert!(cut.lower_bound <= cut.distance);
                if gap.is_some_and(|g| g > band) {
                    prop_assert!(!cut.intersecting, "cut at {}: {:?}", cap, cut);
                    prop_assert!(
                        cut.distance >= truth - 1e-9,
                        "cut at {}: distance {} below the oracle {}", cap, cut.distance, truth
                    );
                }
            }
            match gap {
                Some(g) if g > band => {
                    prop_assert!(
                        r.distance >= truth - 1e-9,
                        "distance {} below the oracle {}", r.distance, truth
                    );
                    // On these shapes the two bounds meet.
                    prop_assert!(
                        r.lower_bound >= truth - 1e-9,
                        "lower bound {} far under the oracle {}", r.lower_bound, truth
                    );
                }
                Some(g) if g < -band => {
                    prop_assert_eq!((r.distance, r.lower_bound), (0.0, 0.0));
                }
                _ => {}
            }
        }
    }

    #[test]
    fn oracle_helpers_agree_with_hand_values() {
        // The oracle itself, on cases worked by hand, so a wrong oracle
        // cannot quietly agree with a wrong GJK.
        let a = DVec3::new(0.0, 0.0, 0.0);
        let b = DVec3::new(10.0, 0.0, 0.0);
        let c = DVec3::new(0.0, 10.0, 0.0);
        assert_eq!(
            closest_on_triangle(DVec3::new(2.0, 3.0, 7.0), a, b, c),
            DVec3::new(2.0, 3.0, 0.0)
        );
        assert_eq!(closest_on_triangle(DVec3::new(-4.0, -1.0, 2.0), a, b, c), a);
        assert_eq!(
            closest_on_triangle(DVec3::new(5.0, -3.0, 1.0), a, b, c),
            DVec3::new(5.0, 0.0, 0.0)
        );
        assert_eq!(
            closest_on_triangle(DVec3::new(9.0, 9.0, 0.0), a, b, c),
            DVec3::new(5.0, 5.0, 0.0)
        );
        assert!(on_triangle(DVec3::new(1.0, 1.0, 0.0), a, b, c, 1e-12));
        assert!(!on_triangle(DVec3::new(1.0, 1.0, 0.1), a, b, c, 1e-12));
        // Skew segments: the common perpendicular.
        let (p, q) = seg_seg(
            DVec3::new(-5.0, 0.0, 0.0),
            DVec3::new(5.0, 0.0, 0.0),
            DVec3::new(1.0, -5.0, 3.0),
            DVec3::new(1.0, 5.0, 3.0),
        );
        assert_eq!(
            (p, q),
            (DVec3::new(1.0, 0.0, 0.0), DVec3::new(1.0, 0.0, 3.0))
        );
        // Parallel segments that do not overlap: end to end.
        let (p, q) = seg_seg(
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(1.0, 0.0, 0.0),
            DVec3::new(4.0, 4.0, 0.0),
            DVec3::new(9.0, 4.0, 0.0),
        );
        assert_eq!((p - q).length(), 5.0);
        // A tetrahedron and a triangle that pierces it: the axis test
        // sees the overlap although no feature pair is at distance 0.
        let tet = Solid::new(vec![
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(2.0, 0.0, 0.0),
            DVec3::new(0.0, 2.0, 0.0),
            DVec3::new(0.0, 0.0, 2.0),
        ]);
        let through = Solid::new(vec![
            DVec3::new(0.25, 0.25, -1.0),
            DVec3::new(0.5, 0.25, 3.0),
            DVec3::new(0.25, 0.5, 3.0),
        ]);
        assert!(tet.sat_gap(&through).unwrap() < -0.1);
        assert!(tet.feature_distance(&through) > 0.01);
        let apart = Solid::new(vec![DVec3::new(5.0, 0.0, 0.0), DVec3::new(5.0, 1.0, 1.0)]);
        assert!(tet.sat_gap(&apart).unwrap() > 2.0);
        assert_eq!(tet.feature_distance(&apart), 3.0);
        // Two points have no axis to test.
        let p1 = Solid::new(vec![DVec3::ZERO]);
        let p2 = Solid::new(vec![DVec3::new(3.0, 4.0, 0.0)]);
        assert!(p1.sat_gap(&p2).is_none());
        assert_eq!(p1.feature_distance(&p2), 5.0);
    }
}
