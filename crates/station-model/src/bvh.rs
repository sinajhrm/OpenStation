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
//!
//! Node boxes are `f32`. A caller with `f64` geometry pads its query boxes
//! and its node-box lower bounds (collision checks pad by 1e-3 mm), so
//! rounding never drops a triangle.

use glam::Vec3;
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
