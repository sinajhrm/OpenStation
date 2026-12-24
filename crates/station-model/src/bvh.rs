//! The one bounding-volume hierarchy over a mesh's triangles (decision D5).
//!
//! Picking and collision checks share this tree: there is no second BVH in
//! `kine` and no separate mesh cache. It is built once per mesh, on first
//! use, and cached on the mesh itself ([`crate::mesh::Mesh::bvh`]). A mesh
//! never changes after it is built (the one mutating method,
//! [`crate::mesh::Mesh::append_transformed`], drops the cache), so a cached
//! tree always belongs to the mesh it hangs on, whatever station holds it.
//!
//! # Build rule
//!
//! Centroid median split on the longest axis of the centroid bounds
//! (`select_nth_unstable_by` with `f32::total_cmp`, no surface-area
//! heuristic); a leaf at 4 triangles or fewer, or at depth 48; iterative
//! with an explicit stack, so hostile input cannot overflow the call stack.
//! Every node box is the exact `f32` min/max of its triangles' vertices.
//! The median split halves every node, so the build is `O(n log n)` and
//! ends even when every centroid is the same point.
//!
//! # Queries
//!
//! - [`Bvh::query_aabb`]: every triangle of every leaf whose box overlaps a
//!   closed query box (a superset of the triangles whose own box overlaps).
//! - [`Bvh::for_each_near`]: nearest-first branch and bound with a caller
//!   lower bound per node box and a caller visitor per triangle.
//! - [`Bvh::ray_nearest`]: the nearest ray hit with a caller triangle
//!   test, giving exactly the result of testing every triangle in index
//!   order (see its rules below).
//!
//! Node boxes are `f32`. A caller with `f64` geometry pads its query boxes
//! and its node-box lower bounds (collision checks pad by 1e-3 mm), so
//! rounding never drops a triangle.

use glam::{DVec3, Vec3};
use std::cmp::Ordering;
use std::fmt;

/// A node becomes a leaf at this many triangles or fewer.
const LEAF_SIZE: usize = 4;
/// A node at this depth becomes a leaf whatever its size. The median split
/// reaches it only beyond 2^48 triangles; it bounds the traversal stacks.
const MAX_DEPTH: u32 = 48;
/// Triangles past this index are left out, so every node and triangle
/// index fits a `u32` (a tree has fewer than two nodes per triangle).
const MAX_TRIANGLES: usize = (u32::MAX / 2) as usize;
/// Traversal stacks hold at most one pending sibling per level.
const STACK_CAPACITY: usize = 2 * (MAX_DEPTH as usize) + 2;
/// A ray direction component below this magnitude counts as parallel to
/// that axis in the ray slab test. The same value and rule as the
/// viewport's ray-box test (`viewport::pick::ray_aabb`), so a node box
/// and the mesh box are tested alike.
const RAY_PARALLEL_EPS: f64 = 1e-12;
/// Node boxes are widened by this times the scene's coordinate scale
/// (at least 1 mm) for the ray walk. Rounding in the slab test and in a
/// caller's triangle test may disagree by a few ulps, and CAD faces often
/// lie exactly on a node box face; the pad only adds work. It keeps every
/// hit whose point the triangle test places within the pad of its
/// triangle (see `Bvh::ray_nearest` for the one case where it may not).
const RAY_PAD: f64 = 1e-6;

/// One tree node. `count == 0`: inner node, children at `first` and
/// `first + 1`. `count > 0`: leaf over `tris[first..first + count]`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Node {
    min: [f32; 3],
    max: [f32; 3],
    first: u32,
    count: u32,
}

impl Node {
    const EMPTY: Self = Self {
        min: [0.0; 3],
        max: [0.0; 3],
        first: 0,
        count: 0,
    };

    fn is_leaf(&self) -> bool {
        self.count > 0
    }

    /// Closed-interval overlap with the box `[min, max]`. A NaN in the
    /// query box overlaps nothing.
    fn overlaps(&self, min: &[f32; 3], max: &[f32; 3]) -> bool {
        (0..3).all(|k| self.min[k] <= max[k] && self.max[k] >= min[k])
    }
}

/// A triangle while the tree is built.
#[derive(Clone, Copy)]
struct Item {
    id: u32,
    min: Vec3,
    max: Vec3,
    centroid: Vec3,
}

/// A triangle bounding-volume hierarchy. Built by [`Bvh::build`]; on a
/// mesh, use the cached [`crate::mesh::Mesh::bvh`].
pub struct Bvh {
    nodes: Vec<Node>,
    /// Triangle indices into the mesh, grouped by leaf.
    tris: Vec<u32>,
}

/// `n` as a `u32`. Every caller passes a value bounded by
/// [`MAX_TRIANGLES`] times two, so the fallback is never taken.
fn to_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl Bvh {
    /// Build the tree over `triangles` (vertex-index triples into
    /// `positions`). A triangle that names a missing vertex or has a
    /// non-finite corner is left out (a [`crate::mesh::Mesh`] never has
    /// one); so are triangles past index 2^31 - 1. No triangles give an
    /// empty tree that every query answers with nothing.
    #[must_use]
    pub fn build(positions: &[Vec3], triangles: &[[u32; 3]]) -> Self {
        let corner = |i: u32| positions.get(i as usize).copied().filter(|p| p.is_finite());
        let mut items: Vec<Item> = triangles
            .iter()
            .take(MAX_TRIANGLES)
            .enumerate()
            .filter_map(|(i, &[a, b, c])| {
                let (a, b, c) = (corner(a)?, corner(b)?, corner(c)?);
                Some(Item {
                    id: to_u32(i),
                    min: a.min(b).min(c),
                    max: a.max(b).max(c),
                    centroid: (a + b + c) / 3.0,
                })
            })
            .collect();
        if items.is_empty() {
            return Self {
                nodes: Vec::new(),
                tris: Vec::new(),
            };
        }

        let mut nodes = Vec::with_capacity(items.len());
        nodes.push(Node::EMPTY);
        // (node index, item range start, end, depth)
        let mut stack = vec![(0_usize, 0_usize, items.len(), 0_u32)];
        while let Some((node, start, end, depth)) = stack.pop() {
            let Some(range) = items.get_mut(start..end) else {
                continue;
            };
            let Some(head) = range.first().copied() else {
                continue;
            };
            let (mut lo, mut hi) = (head.min, head.max);
            let (mut c_lo, mut c_hi) = (head.centroid, head.centroid);
            for it in range.iter() {
                lo = lo.min(it.min);
                hi = hi.max(it.max);
                c_lo = c_lo.min(it.centroid);
                c_hi = c_hi.max(it.centroid);
            }
            let count = end - start;
            let leaf = count <= LEAF_SIZE || depth >= MAX_DEPTH;
            let first = if leaf {
                start
            } else {
                let extent = c_hi - c_lo;
                let axis = if extent.x >= extent.y && extent.x >= extent.z {
                    0
                } else if extent.y >= extent.z {
                    1
                } else {
                    2
                };
                let half = count / 2;
                range.select_nth_unstable_by(half, |p, q| {
                    p.centroid[axis].total_cmp(&q.centroid[axis])
                });
                let first = nodes.len();
                nodes.push(Node::EMPTY);
                nodes.push(Node::EMPTY);
                stack.push((first + 1, start + half, end, depth + 1));
                stack.push((first, start, start + half, depth + 1));
                first
            };
            if let Some(slot) = nodes.get_mut(node) {
                *slot = Node {
                    min: lo.to_array(),
                    max: hi.to_array(),
                    first: to_u32(first),
                    count: if leaf { to_u32(count) } else { 0 },
                };
            }
        }
        Self {
            nodes,
            tris: items.iter().map(|it| it.id).collect(),
        }
    }

    /// Number of nodes (0 for a tree without triangles).
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// The triangle indices of a leaf.
    fn leaf_tris(&self, node: &Node) -> &[u32] {
        let start = node.first as usize;
        self.tris
            .get(start..start + node.count as usize)
            .unwrap_or(&[])
    }

    /// Appends to `out` every triangle stored in a leaf whose node box
    /// overlaps the closed box `[min, max]`: a superset of the triangles
    /// whose own box overlaps it, each at most once, in no promised order.
    /// A query box with a NaN or with `min > max` on an axis finds nothing.
    pub fn query_aabb(&self, min: [f32; 3], max: [f32; 3], out: &mut Vec<u32>) {
        if self.nodes.is_empty() {
            return;
        }
        let mut stack: Vec<u32> = Vec::with_capacity(STACK_CAPACITY);
        stack.push(0);
        while let Some(i) = stack.pop() {
            let Some(node) = self.nodes.get(i as usize) else {
                continue;
            };
            if !node.overlaps(&min, &max) {
                continue;
            }
            if node.is_leaf() {
                out.extend_from_slice(self.leaf_tris(node));
            } else {
                stack.push(node.first + 1);
                stack.push(node.first);
            }
        }
    }

    /// Nearest-first branch and bound with an explicit stack.
    ///
    /// `best` starts at `start_best`. Children are visited nearer first by
    /// `lower_bound(node_min, node_max)`; a node is skipped when its lower
    /// bound is `>= best`. Every triangle of a visited leaf is passed to
    /// `visit`, and `best` becomes the value `visit` returned (the visitor
    /// keeps its own minimum; a visitor that always returns `+inf` walks
    /// every node whose bound is finite). A NaN bound never prunes. The
    /// walk only reads; it allocates nothing beyond its stack.
    ///
    /// For an exact nearest result, `lower_bound` must never exceed the
    /// visitor's value for any triangle inside the box.
    pub fn for_each_near(
        &self,
        start_best: f64,
        mut lower_bound: impl FnMut(&[f32; 3], &[f32; 3]) -> f64,
        mut visit: impl FnMut(u32) -> f64,
    ) {
        let Some(root) = self.nodes.first() else {
            return;
        };
        let mut best = start_best;
        let root_bound = lower_bound(&root.min, &root.max);
        if root_bound >= best {
            return;
        }
        let mut stack: Vec<(u32, f64)> = Vec::with_capacity(STACK_CAPACITY);
        stack.push((0, root_bound));
        while let Some((i, bound)) = stack.pop() {
            if bound >= best {
                continue;
            }
            let Some(node) = self.nodes.get(i as usize) else {
                continue;
            };
            if node.is_leaf() {
                for &t in self.leaf_tris(node) {
                    best = visit(t);
                }
                continue;
            }
            let (a, b) = (node.first, node.first + 1);
            let la = self
                .nodes
                .get(a as usize)
                .map(|n| lower_bound(&n.min, &n.max));
            let lb = self
                .nodes
                .get(b as usize)
                .map(|n| lower_bound(&n.min, &n.max));
            let (Some(la), Some(lb)) = (la, lb) else {
                continue;
            };
            // Push the farther child first so the nearer one is popped first.
            let (near, far) = if lb < la {
                ((b, lb), (a, la))
            } else {
                ((a, la), (b, lb))
            };
            for (k, kb) in [far, near] {
                // Kept unless `kb >= best`; a NaN on either side keeps it.
                if matches!(kb.partial_cmp(&best), Some(Ordering::Less) | None) {
                    stack.push((k, kb));
                }
            }
        }
    }

    /// The nearest ray hit: `(triangle, t, u, v)` where `hit(triangle)`
    /// is the caller's triangle test returning `(t, u, v)` for a hit.
    ///
    /// The result is identical, bit for bit, to testing every triangle
    /// the tree holds in index order with `hit` and keeping the first
    /// strict minimum of `t` (so among equal `t` the lowest triangle
    /// index wins), provided two conditions hold:
    ///
    /// 1. `hit` gives the same answer for the same triangle every time;
    /// 2. the point `origin + t * dir` of every hit `hit` reports lies
    ///    within the pad (below) of that triangle's box, so the walk
    ///    enters the leaf holding it before passing the hit's `t`.
    ///
    /// Condition 2 holds for any test whose rounding error stays below
    /// the pad. A two-sided Moller-Trumbore test with a parallel
    /// threshold near 1e-12 does not quite meet it: its error grows with
    /// 1 / |det|, so for a ray within about 1e-10 rad of the triangle's
    /// plane, a few metres away, the reported point may lie up to about
    /// 1e-4 times the origin's distance outside the triangle, beyond the
    /// pad, and the tree may then return another triangle than the
    /// every-triangle loop. No test or camera pick has met this; it is
    /// recorded in docs/decisions.md, package M2-b2.
    ///
    /// The walk keeps to that answer by never culling a node that could
    /// hold it:
    ///
    /// - every node box is widened by a pad of 1e-6 times the largest of
    ///   1 mm, the tree's largest coordinate and the ray origin's largest
    ///   coordinate (it only adds work);
    /// - the slab test is the viewport's (a direction component under
    ///   1e-12 counts as parallel; then the origin must lie in the slab);
    /// - the nearer child is walked first;
    /// - a node is skipped only when its widened entry `t` is strictly
    ///   greater than the best `t` so far;
    /// - a hit replaces the best when `t < best_t`, or when
    ///   `t == best_t` and its triangle index is lower.
    ///
    /// `t` is in units of `dir`'s length, as the caller's test reports it.
    /// No triangles, or no hit, give `None`.
    pub fn ray_nearest(
        &self,
        origin: DVec3,
        dir: DVec3,
        mut hit: impl FnMut(u32) -> Option<(f64, f64, f64)>,
    ) -> Option<(u32, f64, f64, f64)> {
        let root = self.nodes.first()?;
        let scale = root
            .min
            .iter()
            .chain(root.max.iter())
            .map(|&c| f64::from(c).abs())
            .chain(origin.to_array().map(f64::abs))
            .fold(1.0_f64, f64::max);
        let pad = RAY_PAD * scale;
        let enter = |n: &Node| ray_enter(origin, dir, n, pad);

        let mut best: Option<(u32, f64, f64, f64)> = None;
        let mut stack: Vec<(u32, f64)> = Vec::with_capacity(STACK_CAPACITY);
        if let Some(t) = enter(root) {
            stack.push((0, t));
        }
        while let Some((i, t_in)) = stack.pop() {
            if best.is_some_and(|b| t_in > b.1) {
                continue;
            }
            let Some(node) = self.nodes.get(i as usize) else {
                continue;
            };
            if node.is_leaf() {
                for &tri in self.leaf_tris(node) {
                    let Some((t, u, v)) = hit(tri) else {
                        continue;
                    };
                    if best.is_none_or(|b| t < b.1 || (t == b.1 && tri < b.0)) {
                        best = Some((tri, t, u, v));
                    }
                }
                continue;
            }
            let (a, b) = (node.first, node.first + 1);
            let ta = self.nodes.get(a as usize).and_then(enter);
            let tb = self.nodes.get(b as usize).and_then(enter);
            // Push the farther child first so the nearer one is popped first.
            match (ta, tb) {
                (Some(ta), Some(tb)) if tb < ta => {
                    stack.push((a, ta));
                    stack.push((b, tb));
                }
                (Some(ta), Some(tb)) => {
                    stack.push((b, tb));
                    stack.push((a, ta));
                }
                (Some(ta), None) => stack.push((a, ta)),
                (None, Some(tb)) => stack.push((b, tb)),
                (None, None) => {}
            }
        }
        best
    }
}

/// Where the ray enters the node box widened by `pad` (clamped to
/// `t >= 0`), or `None` when it misses: the viewport's slab test
/// (`viewport::pick::ray_aabb`) on the widened box.
fn ray_enter(origin: DVec3, dir: DVec3, node: &Node, pad: f64) -> Option<f64> {
    let mut t0 = 0.0_f64;
    let mut t1 = f64::INFINITY;
    for axis in 0..3 {
        let lo = f64::from(node.min[axis]) - pad;
        let hi = f64::from(node.max[axis]) + pad;
        let o = origin[axis];
        let d = dir[axis];
        if d.abs() < RAY_PARALLEL_EPS {
            if o < lo || o > hi {
                return None;
            }
            continue;
        }
        let a = (lo - o) / d;
        let b = (hi - o) / d;
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
        if t0 > t1 {
            return None;
        }
    }
    Some(t0)
}

impl fmt::Debug for Bvh {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bvh")
            .field("nodes", &self.nodes.len())
            .field("triangles", &self.tris.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::mesh::Mesh;
    use glam::DVec3;
    use proptest::prelude::*;

    /// Walks the tree and checks its structure; returns the triangle
    /// indices in leaf order.
    fn check_structure(bvh: &Bvh, positions: &[Vec3], triangles: &[[u32; 3]]) -> Vec<u32> {
        let mut seen_nodes = vec![false; bvh.nodes.len()];
        let mut leaf_tris = Vec::new();
        let mut stack = vec![(0_u32, 0_u32)];
        while let Some((i, depth)) = stack.pop() {
            let node = bvh.nodes[i as usize];
            assert!(!seen_nodes[i as usize], "node {i} reached twice");
            seen_nodes[i as usize] = true;
            assert!(depth <= MAX_DEPTH);
            if node.is_leaf() {
                // The number 4 is written out on purpose: the rule "at most
                // 4 triangles per leaf" is shared with M2-b2, so the test
                // must not follow the constant if someone changes it.
                assert!(node.count <= 4, "leaf {i} holds {} triangles", node.count);
                let ids = bvh.leaf_tris(&node);
                assert_eq!(ids.len(), node.count as usize);
                // The node box is the exact min/max of its triangles' vertices.
                let pts = ids
                    .iter()
                    .flat_map(|&t| triangles[t as usize].map(|v| positions[v as usize]));
                let exact = crate::mesh::Aabb::from_points(pts).unwrap();
                assert_eq!(node.min, exact.min.to_array(), "leaf {i} min");
                assert_eq!(node.max, exact.max.to_array(), "leaf {i} max");
                leaf_tris.extend_from_slice(ids);
            } else {
                for child in [node.first, node.first + 1] {
                    let c = bvh.nodes[child as usize];
                    for k in 0..3 {
                        assert!(node.min[k] <= c.min[k] && c.max[k] <= node.max[k]);
                    }
                    stack.push((child, depth + 1));
                }
                // An inner box is the exact union of its children.
                let (l, r) = (
                    bvh.nodes[node.first as usize],
                    bvh.nodes[node.first as usize + 1],
                );
                for k in 0..3 {
                    assert_eq!(node.min[k], l.min[k].min(r.min[k]));
                    assert_eq!(node.max[k], l.max[k].max(r.max[k]));
                }
            }
        }
        assert!(seen_nodes.iter().all(|&s| s), "unreachable nodes");
        leaf_tris
    }

    fn assert_every_triangle_once(mut ids: Vec<u32>, n: usize) {
        ids.sort_unstable();
        let expected: Vec<u32> = (0..u32::try_from(n).unwrap()).collect();
        assert_eq!(ids, expected);
    }

    fn tri_box(m: &Mesh, t: usize) -> ([f32; 3], [f32; 3]) {
        let [a, b, c] = m.triangle(t).unwrap();
        (a.min(b).min(c).to_array(), a.max(b).max(c).to_array())
    }

    fn boxes_overlap(a: ([f32; 3], [f32; 3]), min: [f32; 3], max: [f32; 3]) -> bool {
        (0..3).all(|k| a.0[k] <= max[k] && a.1[k] >= min[k])
    }

    fn seg_dist(p: DVec3, a: DVec3, b: DVec3) -> f64 {
        let ab = b - a;
        let len2 = ab.length_squared();
        if len2 == 0.0 {
            return (p - a).length();
        }
        let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
        (p - (a + ab * t)).length()
    }

    /// Point-to-triangle distance, robust to degenerate triangles: the
    /// plane distance when the projection falls inside, else the nearest
    /// edge.
    fn point_tri_dist(p: DVec3, [a, b, c]: [Vec3; 3]) -> f64 {
        let (a, b, c) = (a.as_dvec3(), b.as_dvec3(), c.as_dvec3());
        let edges = seg_dist(p, a, b)
            .min(seg_dist(p, b, c))
            .min(seg_dist(p, c, a));
        let n = (b - a).cross(c - a);
        let n2 = n.length_squared();
        if n2 <= 1e-12 * (b - a).length_squared().max(1.0) * (c - a).length_squared().max(1.0) {
            return edges;
        }
        let q = p - n * ((p - a).dot(n) / n2);
        let inside = (b - a).cross(q - a).dot(n) >= 0.0
            && (c - b).cross(q - b).dot(n) >= 0.0
            && (a - c).cross(q - c).dot(n) >= 0.0;
        if inside {
            (p - q).length().min(edges)
        } else {
            edges
        }
    }

    /// Distance from `p` to the node box widened by `pad` (the padding a
    /// caller with f64 geometry applies).
    fn box_dist(p: DVec3, min: &[f32; 3], max: &[f32; 3], pad: f64) -> f64 {
        let lo = DVec3::from_array(min.map(f64::from)) - DVec3::splat(pad);
        let hi = DVec3::from_array(max.map(f64::from)) + DVec3::splat(pad);
        (lo - p).max(p - hi).max(DVec3::ZERO).length()
    }

    /// The nearest triangle's distance through `for_each_near`, and how
    /// many triangles were visited.
    fn nearest(m: &Mesh, p: DVec3, start_best: f64) -> (f64, usize) {
        let bvh = m.bvh();
        let mut best = start_best;
        let mut visits = 0;
        bvh.for_each_near(
            start_best,
            |lo, hi| box_dist(p, lo, hi, 1e-3),
            |t| {
                visits += 1;
                best = best.min(point_tri_dist(p, m.triangle(t as usize).unwrap()));
                best
            },
        );
        (best, visits)
    }

    /// A random mesh: vertices from a coarse grid (so duplicates, slivers
    /// and coplanar triangles are common) and triangles naming them.
    fn arb_mesh() -> impl Strategy<Value = Mesh> {
        (
            prop::collection::vec((-20_i32..20, -20_i32..20, -20_i32..20), 3..48),
            prop::collection::vec((0_usize..10_000, 0_usize..10_000, 0_usize..10_000), 1..160),
        )
            .prop_map(|(pts, tris)| {
                #[allow(clippy::cast_precision_loss)]
                let positions: Vec<Vec3> = pts
                    .iter()
                    .map(|&(x, y, z)| Vec3::new(x as f32, y as f32, z as f32) * 2.5)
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

        #[test]
        fn bvh_query_aabb_is_a_superset_of_brute_force(
            m in arb_mesh(),
            c in (-60.0_f32..60.0, -60.0_f32..60.0, -60.0_f32..60.0),
            h in (0.0_f32..30.0, 0.0_f32..30.0, 0.0_f32..30.0),
        ) {
            let min = [c.0 - h.0, c.1 - h.1, c.2 - h.2];
            let max = [c.0 + h.0, c.1 + h.1, c.2 + h.2];
            let bvh = m.bvh();
            let mut out = Vec::new();
            bvh.query_aabb(min, max, &mut out);
            let mut sorted = out.clone();
            sorted.sort_unstable();
            sorted.dedup();
            prop_assert_eq!(sorted.len(), out.len(), "a triangle returned twice");
            prop_assert!(out.iter().all(|&t| (t as usize) < m.triangle_count()));
            for t in 0..m.triangle_count() {
                if boxes_overlap(tri_box(&m, t), min, max) {
                    prop_assert!(
                        sorted.binary_search(&u32::try_from(t).unwrap()).is_ok(),
                        "triangle {} overlaps the query but was not returned", t
                    );
                }
            }
        }

        #[test]
        fn bvh_for_each_near_finds_the_brute_force_nearest(
            m in arb_mesh(),
            p in (-80.0_f64..80.0, -80.0_f64..80.0, -80.0_f64..80.0),
        ) {
            let p = DVec3::new(p.0, p.1, p.2);
            let brute = (0..m.triangle_count())
                .map(|t| point_tri_dist(p, m.triangle(t).unwrap()))
                .fold(f64::INFINITY, f64::min);
            let (found, visits) = nearest(&m, p, f64::INFINITY);
            prop_assert_eq!(found, brute, "nearest {} vs brute force {}", found, brute);
            prop_assert!(visits >= 1 && visits <= m.triangle_count());
        }
    }

    #[test]
    fn bvh_leaves_hold_at_most_four_triangles_and_every_triangle_once() {
        let mut m = Mesh::capped_cylinder(Vec3::ZERO, Vec3::new(0.0, 0.0, 300.0), 40.0, 25.0, 256);
        m.append_transformed(
            &Mesh::cuboid(Vec3::splat(-500.0), Vec3::splat(-400.0)),
            glam::Mat4::IDENTITY,
        )
        .unwrap();
        let n = m.triangle_count();
        assert_eq!(n, 4 * 256 + 12);
        let bvh = Bvh::build(m.positions(), m.triangles());
        assert!(bvh.node_count() > 1);
        let ids = check_structure(&bvh, m.positions(), m.triangles());
        assert_every_triangle_once(ids, n);
        // The median split keeps the tree shallow: well under 2 log2(n).
        let leaves = bvh.nodes.iter().filter(|n| n.is_leaf()).count();
        assert_eq!(bvh.node_count(), 2 * leaves - 1);
        assert!(leaves >= n.div_ceil(4));
        assert_eq!(
            LEAF_SIZE, 4,
            "leaves hold at most 4 triangles (shared with M2-b2)"
        );
    }

    #[test]
    fn bvh_of_identical_centroids_terminates() {
        // 1000 triangles turned about one axis through a common centroid.
        let mut positions = Vec::new();
        let mut triangles = Vec::new();
        for k in 0..1000_u32 {
            #[allow(clippy::cast_precision_loss)]
            let a = k as f32 * 0.006_283;
            let (s, c) = a.sin_cos();
            let base = positions.len() as u32;
            let r = 10.0;
            for phase in [0.0_f32, 2.094_395, 4.188_79] {
                let (ps, pc) = phase.sin_cos();
                // In-plane triangle rotated about the Z axis by `a`.
                let x = r * pc;
                let y = r * ps;
                positions.push(Vec3::new(x * c, x * s, y));
            }
            triangles.push([base, base + 1, base + 2]);
        }
        let m = Mesh::new(positions, triangles).unwrap();
        let bvh = m.bvh();
        let ids = check_structure(&bvh, m.positions(), m.triangles());
        assert_every_triangle_once(ids, 1000);
        // Fully degenerate too: the same triangle 1000 times.
        let same = Mesh::new(vec![Vec3::ZERO, Vec3::X, Vec3::Y], vec![[0, 1, 2]; 1000]).unwrap();
        let bvh = same.bvh();
        let ids = check_structure(&bvh, same.positions(), same.triangles());
        assert_every_triangle_once(ids, 1000);
        let mut out = Vec::new();
        bvh.query_aabb([0.1, 0.1, 0.0], [0.2, 0.2, 0.0], &mut out);
        assert_eq!(out.len(), 1000);
        out.clear();
        bvh.query_aabb([0.1, 0.1, 0.1], [0.2, 0.2, 0.2], &mut out);
        assert!(out.is_empty(), "the triangles lie in z = 0");
    }

    #[test]
    fn for_each_near_prunes_far_nodes() {
        // A 40 x 40 grid of separate small triangles 10 mm apart.
        let mut positions = Vec::new();
        let mut triangles = Vec::new();
        for i in 0..40_u32 {
            for j in 0..40_u32 {
                #[allow(clippy::cast_precision_loss)]
                let o = Vec3::new(i as f32 * 10.0, j as f32 * 10.0, 0.0);
                let base = positions.len() as u32;
                positions.extend([o, o + Vec3::X, o + Vec3::Y]);
                triangles.push([base, base + 1, base + 2]);
            }
        }
        let m = Mesh::new(positions, triangles).unwrap();
        let p = DVec3::new(123.0, 207.0, 5.0);
        let (found, visits) = nearest(&m, p, f64::INFINITY);
        let brute = (0..m.triangle_count())
            .map(|t| point_tri_dist(p, m.triangle(t).unwrap()))
            .fold(f64::INFINITY, f64::min);
        assert_eq!(found, brute);
        assert!(visits <= 64, "visited {visits} of 1600 triangles");
        // A start bound below every distance visits nothing.
        let (_, none) = nearest(&m, p, 1.0);
        assert_eq!(none, 0);
    }

    #[test]
    fn for_each_near_with_an_infinite_visitor_walks_every_unpruned_box() {
        // The ray-parity walk's pattern: bound 0 for boxes it wants, +inf
        // for the rest, and a visitor that always returns +inf.
        let m = Mesh::capped_cylinder(Vec3::ZERO, Vec3::new(0.0, 0.0, 100.0), 10.0, 10.0, 64);
        let bvh = m.bvh();
        let mut all = Vec::new();
        bvh.for_each_near(
            f64::INFINITY,
            |_, _| 0.0,
            |t| {
                all.push(t);
                f64::INFINITY
            },
        );
        assert_every_triangle_once(all, m.triangle_count());
        // Only boxes reaching above z = 99 (the top cap and the side's
        // upper triangles).
        let mut top = Vec::new();
        bvh.for_each_near(
            f64::INFINITY,
            |_, hi| if hi[2] > 99.0 { 0.0 } else { f64::INFINITY },
            |t| {
                top.push(t);
                f64::INFINITY
            },
        );
        let mut expected = Vec::new();
        bvh.query_aabb([-20.0, -20.0, 99.5], [20.0, 20.0, 200.0], &mut expected);
        top.sort_unstable();
        expected.sort_unstable();
        assert_eq!(top, expected);
        assert!(top.len() < m.triangle_count());
        // Every triangle touching the top is among them.
        for t in 0..m.triangle_count() {
            if tri_box(&m, t).1[2] > 99.0 {
                assert!(top.binary_search(&u32::try_from(t).unwrap()).is_ok());
            }
        }
    }

    /// The viewport's two-sided Möller–Trumbore test, copied so the tree's
    /// own tests can run a realistic triangle test (`station-model` does
    /// not depend on `viewport`). `viewport::pick`'s tests run the real
    /// one through the tree.
    fn ray_tri(o: DVec3, d: DVec3, [a, b, c]: [Vec3; 3]) -> Option<(f64, f64, f64)> {
        let (a, b, c) = (a.as_dvec3(), b.as_dvec3(), c.as_dvec3());
        let e1 = b - a;
        let e2 = c - a;
        let p = d.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-12 * e1.length() * e2.length() || det == 0.0 {
            return None;
        }
        let inv = 1.0 / det;
        let s = o - a;
        let u = s.dot(p) * inv;
        if !(0.0..=1.0).contains(&u) {
            return None;
        }
        let q = s.cross(e1);
        let v = d.dot(q) * inv;
        if v < 0.0 || u + v > 1.0 {
            return None;
        }
        let t = e2.dot(q) * inv;
        (t >= 0.0).then_some((t, u, v))
    }

    type RayHit = Option<(u32, f64, f64, f64)>;

    /// The reference: every triangle in index order, first strict minimum.
    fn ray_brute(m: &Mesh, o: DVec3, d: DVec3) -> RayHit {
        let mut best: RayHit = None;
        for i in 0..m.triangle_count() {
            let Some((t, u, v)) = ray_tri(o, d, m.triangle(i).unwrap()) else {
                continue;
            };
            if best.is_none_or(|b| t < b.1) {
                best = Some((u32::try_from(i).unwrap(), t, u, v));
            }
        }
        best
    }

    /// Through the tree, with the number of triangle tests it made.
    fn ray_tree(m: &Mesh, o: DVec3, d: DVec3) -> (RayHit, usize) {
        let mut tests = 0;
        let found = m.bvh().ray_nearest(o, d, |i| {
            tests += 1;
            ray_tri(o, d, m.triangle(i as usize)?)
        });
        (found, tests)
    }

    fn bits(h: RayHit) -> Option<(u32, u64, u64, u64)> {
        h.map(|(i, t, u, v)| (i, t.to_bits(), u.to_bits(), v.to_bits()))
    }

    /// A small deterministic generator for the triangle soups (the
    /// proptest seed drives it, so a failure names its case).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            // xorshift64*
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            usize::try_from(self.next() % (n as u64)).unwrap()
        }
        fn unit(&mut self) -> f64 {
            #[allow(clippy::cast_precision_loss)]
            let x = (self.next() >> 11) as f64 / (1_u64 << 53) as f64;
            x
        }
        fn grid(&mut self) -> f32 {
            // -50, -47.5, ..., 50 mm: shared planes and duplicate corners.
            #[allow(clippy::cast_precision_loss)]
            let k = self.below(41) as f32;
            (k - 20.0) * 2.5
        }
    }

    /// `n` triangles: a third free triangles on grid corners, a third
    /// axis-aligned quads (two triangles each) on shared grid planes, the
    /// rest exact duplicates of earlier triangles.
    fn soup(seed: u64, n: usize) -> Mesh {
        let mut r = Rng(seed | 1);
        let mut positions: Vec<Vec3> = Vec::new();
        let mut triangles: Vec<[u32; 3]> = Vec::new();
        let push = |positions: &mut Vec<Vec3>, p: Vec3| {
            positions.push(p);
            u32::try_from(positions.len() - 1).unwrap()
        };
        while triangles.len() < n {
            match r.below(3) {
                0 => {
                    let mut corner = || Vec3::new(r.grid(), r.grid(), r.grid());
                    let (a, b, c) = (corner(), corner(), corner());
                    let t = [a, b, c].map(|p| push(&mut positions, p));
                    triangles.push(t);
                }
                1 => {
                    let axis = r.below(3);
                    let level = r.grid();
                    let (u0, u1) = (r.grid(), r.grid());
                    let (v0, v1) = (r.grid(), r.grid());
                    let mut at = |u: f32, v: f32| {
                        let mut p = [0.0_f32; 3];
                        p[axis] = level;
                        p[(axis + 1) % 3] = u;
                        p[(axis + 2) % 3] = v;
                        push(&mut positions, Vec3::from_array(p))
                    };
                    let q = [at(u0, v0), at(u1, v0), at(u1, v1), at(u0, v1)];
                    triangles.push([q[0], q[1], q[2]]);
                    if triangles.len() < n {
                        triangles.push([q[0], q[2], q[3]]);
                    }
                }
                _ => {
                    if let Some(&t) = triangles.get(r.below(triangles.len().max(1))) {
                        triangles.push(t);
                    }
                }
            }
        }
        Mesh::new(positions, triangles).unwrap()
    }

    /// Rays for a soup: from random origins towards random points, exactly
    /// at vertices and at edge midpoints, and along the axes from grid
    /// coordinates (in the quads' planes and parallel to them).
    fn rays(m: &Mesh, seed: u64) -> Vec<(DVec3, DVec3)> {
        let mut r = Rng(seed.rotate_left(17) | 1);
        let mut out = Vec::new();
        let origin =
            |r: &mut Rng| DVec3::new(r.unit() - 0.5, r.unit() - 0.5, r.unit() - 0.5) * 400.0;
        let n = m.triangle_count();
        for k in 0..36 {
            let o = origin(&mut r);
            let [a, b, c] = m.triangle(r.below(n)).unwrap().map(Vec3::as_dvec3);
            let aim = match k % 4 {
                0 => DVec3::new(r.unit() - 0.5, r.unit() - 0.5, r.unit() - 0.5) * 100.0,
                1 => [a, b, c][r.below(3)],
                2 => [(a + b) * 0.5, (b + c) * 0.5, (c + a) * 0.5][r.below(3)],
                _ => (a + b + c) / 3.0,
            };
            out.push((o, (aim - o).normalize_or_zero()));
        }
        for _ in 0..12 {
            let axis = r.below(3);
            let mut o = [
                f64::from(r.grid()),
                f64::from(r.grid()),
                f64::from(r.grid()),
            ];
            o[axis] = if r.below(2) == 0 { -200.0 } else { 200.0 };
            let mut d = [0.0; 3];
            d[axis] = if o[axis] < 0.0 { 1.0 } else { -1.0 };
            out.push((DVec3::from_array(o), DVec3::from_array(d)));
        }
        out
    }

    proptest! {
        #![proptest_config(ProptestConfig {
            cases: 64,
            failure_persistence: None,
            ..ProptestConfig::default()
        })]

        #[test]
        fn ray_nearest_equals_brute_force(seed in any::<u64>(), n in 1_usize..5000) {
            let m = soup(seed, n);
            for (o, d) in rays(&m, seed) {
                let want = ray_brute(&m, o, d);
                let (got, _) = ray_tree(&m, o, d);
                prop_assert_eq!(
                    bits(got), bits(want),
                    "ray {:?} {:?}: tree {:?}, every triangle {:?}", o, d, got, want
                );
            }
        }
    }

    #[test]
    fn ray_nearest_prunes_and_breaks_ties_by_the_lowest_index() {
        // A 40 x 40 grid of separate small triangles 10 mm apart.
        let mut positions = Vec::new();
        let mut triangles = Vec::new();
        for i in 0..40_u32 {
            for j in 0..40_u32 {
                #[allow(clippy::cast_precision_loss)]
                let o = Vec3::new(i as f32 * 10.0, j as f32 * 10.0, 0.0);
                let base = positions.len() as u32;
                positions.extend([o, o + Vec3::X, o + Vec3::Y]);
                triangles.push([base, base + 1, base + 2]);
            }
        }
        let grid = Mesh::new(positions, triangles).unwrap();
        let (o, d) = (DVec3::new(120.2, 200.3, 50.0), DVec3::NEG_Z);
        let (got, tests) = ray_tree(&grid, o, d);
        assert_eq!(bits(got), bits(ray_brute(&grid, o, d)));
        assert_eq!(got.map(|h| h.0), Some(12 * 40 + 20));
        assert!(tests <= 8, "{tests} of 1600 triangles tested");
        // Misses test nothing beyond the leaves the ray passes.
        let (none, _) = ray_tree(&grid, DVec3::new(-5.0, -5.0, 50.0), d);
        assert!(none.is_none());

        // The same triangle 1000 times, scattered over the leaves: every
        // copy is hit at the same t, and the lowest index must win.
        let same = Mesh::new(
            vec![
                Vec3::ZERO,
                Vec3::new(10.0, 0.0, 0.0),
                Vec3::new(0.0, 10.0, 0.0),
            ],
            vec![[0, 1, 2]; 1000],
        )
        .unwrap();
        let o = DVec3::new(2.0, 3.0, 40.0);
        let (got, _) = ray_tree(&same, o, d);
        assert_eq!(got.map(|h| h.0), Some(0));
        assert_eq!(bits(got), bits(ray_brute(&same, o, d)));

        // No triangles: nothing.
        let empty = Bvh::build(&[], &[]);
        assert!(
            empty
                .ray_nearest(o, d, |_| panic!("no triangles"))
                .is_none()
        );
    }

    #[test]
    fn build_respects_leaf_size_and_depth_cap() {
        // A 20 000-triangle soup: every leaf holds 1..=4 triangles and the
        // median split keeps the depth at ceil(log2(n / 4)) + 1 at most,
        // far under the cap of 48.
        let m = soup(7, 20_000);
        let bvh = m.bvh();
        let ids = check_structure(&bvh, m.positions(), m.triangles());
        assert_every_triangle_once(ids, 20_000);
        let mut depth_max = 0;
        let mut stack = vec![(0_u32, 0_u32)];
        while let Some((i, depth)) = stack.pop() {
            let node = bvh.nodes[i as usize];
            depth_max = depth_max.max(depth);
            if node.is_leaf() {
                assert!((1..=4).contains(&node.count));
            } else {
                stack.push((node.first, depth + 1));
                stack.push((node.first + 1, depth + 1));
            }
        }
        // 20 000 / 4 = 5000 leaves at least; log2(5000) < 13.
        assert!(depth_max <= 14, "depth {depth_max}");
        assert!(depth_max <= MAX_DEPTH);
        assert_eq!(MAX_DEPTH, 48, "the depth cap is shared with collisions");
    }

    #[test]
    fn empty_and_invalid_input_build_without_panicking() {
        let empty = Bvh::build(&[], &[]);
        assert_eq!(empty.node_count(), 0);
        let mut out = Vec::new();
        empty.query_aabb([-1e9; 3], [1e9; 3], &mut out);
        assert!(out.is_empty());
        empty.for_each_near(f64::INFINITY, |_, _| 0.0, |_| panic!("no triangles"));
        assert_eq!(format!("{empty:?}"), "Bvh { nodes: 0, triangles: 0 }");
        // A triangle naming a missing vertex, or a NaN corner, is left out.
        let pts = [Vec3::ZERO, Vec3::X, Vec3::Y, Vec3::new(f32::NAN, 0.0, 0.0)];
        let bvh = Bvh::build(&pts, &[[0, 1, 2], [0, 1, 9], [0, 1, 3]]);
        bvh.query_aabb([-1e9; 3], [1e9; 3], &mut out);
        assert_eq!(out, vec![0]);
        // A NaN or inverted query box finds nothing.
        out.clear();
        bvh.query_aabb([f32::NAN; 3], [1e9; 3], &mut out);
        bvh.query_aabb([1.0; 3], [-1.0; 3], &mut out);
        assert!(out.is_empty());
    }
}
