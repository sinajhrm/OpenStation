//! A part's edges as curves a user can pick and a path can follow.
//!
//! The mesh's outline (an exact-CAD part's real edges) is welded by
//! position and chained into curves: a curve runs between corners — where
//! three or more edges meet, or where the chain turns by more than
//! [`CORNER_DEG`] — and a ring with no corner is one closed curve (a
//! hole's rim). Each curve is classified: an arc of one of the part's
//! exact circles, a straight line, or a polyline. A mesh without an
//! outline (STL, OBJ) uses its sharp and open edges instead
//! ([`feature_edges`]).
//!
//! Everything is in the mesh frame, millimetres.

use crate::mesh::{CircleFeature, Mesh};
use glam::DVec3;
use std::collections::{HashMap, HashSet};

/// A chain turning by more than this (degrees) at a point is split there:
/// a corner. Round edges are sampled at most 10° apart, so they never
/// split.
pub const CORNER_DEG: f64 = 40.0;
/// A plain mesh's edge between faces meeting at more than this many
/// degrees is a feature edge.
pub const FEATURE_DEG: f64 = 30.0;
/// Vertices closer than this (mm) are one point.
const WELD_MM: f64 = 1e-3;
/// A chord of a tessellated arc spans at most this angle (rad); a longer
/// chord with both ends on a circle is a straight edge, not the arc.
const MAX_ARC_CHORD: f64 = 12.0 * std::f64::consts::PI / 180.0;

/// What a curve is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CurveShape {
    /// Straight, from its first to its last point.
    Line,
    /// On the part's exact circle with this index ([`Mesh`]'s circles in
    /// the station); `closed` curves are the full circle.
    Arc {
        /// Index into the part's circles.
        circle: usize,
    },
    /// Anything else, followed point by point.
    Polyline,
}

/// One pickable edge curve.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeCurve {
    /// Points in order, mesh frame. A closed curve does not repeat its
    /// first point at the end.
    pub points: Vec<DVec3>,
    /// Welded vertex ids parallel to `points` ([`Curves::faces_at`]).
    pub nodes: Vec<usize>,
    /// The last point connects back to the first.
    pub closed: bool,
    /// Line, arc or polyline.
    pub shape: CurveShape,
}

impl EdgeCurve {
    /// First point.
    #[must_use]
    pub fn start(&self) -> DVec3 {
        self.points.first().copied().unwrap_or(DVec3::ZERO)
    }

    /// Last point (the first again for a closed curve).
    #[must_use]
    pub fn end(&self) -> DVec3 {
        if self.closed {
            self.start()
        } else {
            self.points.last().copied().unwrap_or(DVec3::ZERO)
        }
    }

    /// The segments as point pairs, the closing one included.
    pub fn segments(&self) -> impl Iterator<Item = (DVec3, DVec3)> + '_ {
        let n = self.points.len();
        let count = if self.closed && n > 2 {
            n
        } else {
            n.saturating_sub(1)
        };
        (0..count).map(move |i| (self.points[i], self.points[(i + 1) % n]))
    }

    /// Total length, mm.
    #[must_use]
    pub fn length(&self) -> f64 {
        self.segments().map(|(a, b)| a.distance(b)).sum()
    }
}

/// A part's curves, with what the faces next to them need.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Curves {
    /// The curves.
    pub curves: Vec<EdgeCurve>,
    /// Triangles touching each welded vertex.
    node_faces: Vec<Vec<u32>>,
    /// Unit normal per triangle (winding), mesh frame.
    face_normals: Vec<DVec3>,
}

impl Curves {
    /// Build a mesh's curves (see the module docs).
    #[must_use]
    pub fn build(mesh: &Mesh, circles: &[CircleFeature]) -> Self {
        let positions: Vec<DVec3> = mesh.positions().iter().map(|p| p.as_dvec3()).collect();
        let (weld, welded) = weld(&positions);
        let edges: Vec<[u32; 2]> = match mesh.outline() {
            Some(o) => o.to_vec(),
            None => feature_edges(mesh, FEATURE_DEG),
        };
        let mut pairs: HashSet<(usize, usize)> = HashSet::new();
        for [a, b] in edges {
            let (Some(&a), Some(&b)) = (weld.get(a as usize), weld.get(b as usize)) else {
                continue;
            };
            if a != b {
                pairs.insert((a.min(b), a.max(b)));
            }
        }
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); welded.len()];
        let mut sorted: Vec<(usize, usize)> = pairs.into_iter().collect();
        sorted.sort_unstable();
        for &(a, b) in &sorted {
            adj[a].push(b);
            adj[b].push(a);
        }
        let corner_cos = CORNER_DEG.to_radians().cos();
        let is_node = |v: usize| -> bool {
            let n = &adj[v];
            if n.len() != 2 {
                return true;
            }
            let d0 = (welded[v] - welded[n[0]]).normalize_or_zero();
            let d1 = (welded[n[1]] - welded[v]).normalize_or_zero();
            d0.dot(d1) < corner_cos
        };
        let nodes: Vec<bool> = (0..welded.len()).map(is_node).collect();
        let mut used: HashSet<(usize, usize)> = HashSet::new();
        let key = |a: usize, b: usize| (a.min(b), a.max(b));
        let mut chains: Vec<(Vec<usize>, bool)> = Vec::new();
        // Open chains: from each node along each unused edge to the next
        // node.
        for start in 0..welded.len() {
            if !nodes[start] {
                continue;
            }
            for &first in &adj[start] {
                if used.contains(&key(start, first)) {
                    continue;
                }
                let mut chain = vec![start];
                let (mut prev, mut cur) = (start, first);
                used.insert(key(prev, cur));
                loop {
                    chain.push(cur);
                    if nodes[cur] {
                        break;
                    }
                    let Some(&next) = adj[cur]
                        .iter()
                        .find(|&&n| n != prev && !used.contains(&key(cur, n)))
                    else {
                        break;
                    };
                    used.insert(key(cur, next));
                    prev = cur;
                    cur = next;
                }
                // A chain that came back to its start through no other
                // node is a closed ring with one corner.
                let closed = chain.len() > 3 && chain.first() == chain.last();
                if closed {
                    chain.pop();
                }
                chains.push((chain, closed));
            }
        }
        // What is left are rings without any node.
        for &(a, b) in &sorted {
            if used.contains(&(a, b)) {
                continue;
            }
            let mut chain = vec![a];
            let (mut prev, mut cur) = (a, b);
            used.insert((a, b));
            while cur != a {
                chain.push(cur);
                let Some(&next) = adj[cur]
                    .iter()
                    .find(|&&n| n != prev && !used.contains(&key(cur, n)))
                else {
                    break;
                };
                used.insert(key(cur, next));
                prev = cur;
                cur = next;
            }
            let closed = cur == a && chain.len() > 2;
            chains.push((chain, closed));
        }
        let mut curves = Vec::new();
        for (chain, closed) in chains {
            for run in split_by_shape(&chain, closed, &welded, circles) {
                curves.push(run);
            }
        }
        // Faces per welded vertex, for normals beside a curve.
        let mut node_faces = vec![Vec::new(); welded.len()];
        for (t, tri) in mesh.triangles().iter().enumerate() {
            let Ok(t) = u32::try_from(t) else { break };
            for &v in tri {
                if let Some(&w) = weld.get(v as usize) {
                    let list: &mut Vec<u32> = &mut node_faces[w];
                    if !list.contains(&t) {
                        list.push(t);
                    }
                }
            }
        }
        let face_normals = mesh
            .face_normals()
            .iter()
            .map(|n| n.as_dvec3().normalize_or_zero())
            .collect();
        Self {
            curves,
            node_faces,
            face_normals,
        }
    }

    /// The normal of the face beside welded vertex `node` that points most
    /// along `reference` (sign-corrected toward it): the side of the edge
    /// the path follows. `None` when no face touches it.
    #[must_use]
    pub fn normal_near(&self, node: usize, reference: DVec3) -> Option<DVec3> {
        let faces = self.node_faces.get(node)?;
        faces
            .iter()
            .filter_map(|&f| self.face_normals.get(f as usize).copied())
            .filter(|n| n.length_squared() > 0.5)
            .map(|n| if n.dot(reference) < 0.0 { -n } else { n })
            .max_by(|a, b| a.dot(reference).total_cmp(&b.dot(reference)))
    }

    /// The curves whose ends meet `curve`'s, chained into the loop (or
    /// open chain) of the face it borders on the `side` of (a normal
    /// pointing out of that face, roughly), in order. `curve` comes first,
    /// followed forward from its end; ends meeting within `tol_mm`
    /// connect. At a junction the curve lying flattest in that face is
    /// taken (a box's top edge continues along the top, not down a side);
    /// the chain stops where none lies in it.
    #[must_use]
    pub fn loop_of(&self, curve: usize, tol_mm: f64, side: DVec3) -> Vec<usize> {
        let Some(c) = self.curves.get(curve) else {
            return Vec::new();
        };
        let mut out = vec![curve];
        if c.closed {
            return out;
        }
        let mut seen: HashSet<usize> = HashSet::from([curve]);
        let first = c.start();
        let mut end = c.end();
        let mut end_node = c.nodes.last().copied();
        while end.distance(first) > tol_mm {
            let normal = end_node
                .and_then(|n| self.normal_near(n, side))
                .unwrap_or(side);
            let mut best: Option<(f64, usize, bool)> = None;
            for (i, k) in self.curves.iter().enumerate() {
                if seen.contains(&i) || k.closed || k.points.len() < 2 {
                    continue;
                }
                let forward = k.start().distance(end) <= tol_mm;
                let backward = !forward && k.end().distance(end) <= tol_mm;
                if !forward && !backward {
                    continue;
                }
                let n = k.points.len();
                let dir = if forward {
                    k.points[1] - k.points[0]
                } else {
                    k.points[n - 2] - k.points[n - 1]
                };
                let score = dir.normalize_or_zero().dot(normal).abs();
                if best.is_none_or(|(s, ..)| score < s) {
                    best = Some((score, i, forward));
                }
            }
            let Some((score, i, forward)) = best else {
                break;
            };
            if score > 0.5 {
                break;
            }
            let k = &self.curves[i];
            if forward {
                end = k.end();
                end_node = k.nodes.last().copied();
            } else {
                end = k.start();
                end_node = k.nodes.first().copied();
            }
            seen.insert(i);
            out.push(i);
        }
        out
    }
}

/// Weld positions closer than [`WELD_MM`]: per input vertex its welded id,
/// and each welded vertex's position (its first input's).
fn weld(positions: &[DVec3]) -> (Vec<usize>, Vec<DVec3>) {
    let cell = |p: DVec3| {
        #[allow(clippy::cast_possible_truncation)]
        let k = |v: f64| (v / (WELD_MM * 4.0)).floor() as i64;
        (k(p.x), k(p.y), k(p.z))
    };
    let mut grid: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
    let mut welded: Vec<DVec3> = Vec::new();
    let mut map = Vec::with_capacity(positions.len());
    for &p in positions {
        let (cx, cy, cz) = cell(p);
        let mut found = None;
        'search: for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(list) = grid.get(&(cx + dx, cy + dy, cz + dz)) {
                        for &w in list {
                            if welded[w].distance(p) <= WELD_MM {
                                found = Some(w);
                                break 'search;
                            }
                        }
                    }
                }
            }
        }
        let id = found.unwrap_or_else(|| {
            welded.push(p);
            let id = welded.len() - 1;
            grid.entry((cx, cy, cz)).or_default().push(id);
            id
        });
        map.push(id);
    }
    (map, welded)
}

/// The circle a point lies on, among those also holding `other`.
fn on_circle(p: DVec3, c: &CircleFeature) -> bool {
    let tol = (c.radius * 1e-3).max(0.01);
    let d = p - c.centre;
    let along = d.dot(c.axis);
    let radial = (d - c.axis * along).length();
    along.abs() <= tol && (radial - c.radius).abs() <= tol
}

/// The circle a chord `a`–`b` of a tessellated arc lies on, if any.
fn chord_circle(a: DVec3, b: DVec3, circles: &[CircleFeature]) -> Option<usize> {
    circles.iter().position(|c| {
        on_circle(a, c) && on_circle(b, c) && {
            let half = a.distance(b) / (2.0 * c.radius);
            2.0 * half.clamp(0.0, 1.0).asin() <= MAX_ARC_CHORD
        }
    })
}

/// Split a chain into runs of one shape: arcs of one circle, and what lies
/// between them (a line when straight, else a polyline).
fn split_by_shape(
    chain: &[usize],
    closed: bool,
    pos: &[DVec3],
    circles: &[CircleFeature],
) -> Vec<EdgeCurve> {
    let n = chain.len();
    if n < 2 {
        return Vec::new();
    }
    let seg_count = if closed { n } else { n - 1 };
    let label: Vec<Option<usize>> = (0..seg_count)
        .map(|i| chord_circle(pos[chain[i]], pos[chain[(i + 1) % n]], circles))
        .collect();
    // One label all the way round: a single curve.
    if label.iter().all(|l| *l == label[0]) {
        let points: Vec<DVec3> = chain.iter().map(|&v| pos[v]).collect();
        let shape = match label[0] {
            Some(circle) => CurveShape::Arc { circle },
            None => classify_free(&points, closed),
        };
        return vec![EdgeCurve {
            points,
            nodes: chain.to_vec(),
            closed,
            shape,
        }];
    }
    // Runs of equal labels; a closed chain starts at a label change so no
    // run wraps.
    let offset = if closed {
        (0..seg_count)
            .find(|&i| label[i] != label[(i + seg_count - 1) % seg_count])
            .unwrap_or(0)
    } else {
        0
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < seg_count {
        let s = (offset + i) % seg_count;
        let l = label[s];
        let mut j = i;
        while j + 1 < seg_count && label[(offset + j + 1) % seg_count] == l {
            j += 1;
        }
        let ids: Vec<usize> = (i..=j + 1).map(|k| chain[(offset + k) % n]).collect();
        let points: Vec<DVec3> = ids.iter().map(|&v| pos[v]).collect();
        let shape = match l {
            Some(circle) => CurveShape::Arc { circle },
            None => classify_free(&points, false),
        };
        out.push(EdgeCurve {
            points,
            nodes: ids,
            closed: false,
            shape,
        });
        i = j + 1;
    }
    out
}

/// A line when every point lies on the first-to-last segment, else a
/// polyline.
fn classify_free(points: &[DVec3], closed: bool) -> CurveShape {
    if closed || points.len() < 2 {
        return CurveShape::Polyline;
    }
    let (a, b) = (points[0], points[points.len() - 1]);
    let ab = b - a;
    let len = ab.length();
    if len < 1e-9 {
        return CurveShape::Polyline;
    }
    let dir = ab / len;
    let tol = 0.01 + len * 1e-6;
    let straight = points.iter().all(|&p| {
        let d = p - a;
        let t = d.dot(dir);
        (-tol..=len + tol).contains(&t) && (d - dir * t).length() <= tol
    });
    if straight {
        CurveShape::Line
    } else {
        CurveShape::Polyline
    }
}

/// A plain mesh's feature edges: open edges (one triangle) and edges whose
/// two faces meet at more than `angle_deg`, as vertex pairs. Vertices are
/// welded by position first, so a mesh with split vertices (STL) still
/// finds its creases.
#[must_use]
pub fn feature_edges(mesh: &Mesh, angle_deg: f64) -> Vec<[u32; 2]> {
    let positions: Vec<DVec3> = mesh.positions().iter().map(|p| p.as_dvec3()).collect();
    let (weld, _) = weld(&positions);
    let normals = mesh.face_normals();
    // Per welded edge: one original vertex pair and the faces using it.
    let mut faces: HashMap<(usize, usize), ([u32; 2], Vec<usize>)> = HashMap::new();
    for (t, &[a, b, c]) in mesh.triangles().iter().enumerate() {
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let (Some(&wp), Some(&wq)) = (weld.get(p as usize), weld.get(q as usize)) else {
                continue;
            };
            if wp == wq {
                continue;
            }
            faces
                .entry((wp.min(wq), wp.max(wq)))
                .or_insert_with(|| ([p, q], Vec::new()))
                .1
                .push(t);
        }
    }
    let cos = angle_deg.to_radians().cos();
    let mut out: Vec<[u32; 2]> = faces
        .into_values()
        .filter(|(_, tris)| match tris.as_slice() {
            [a, b] => {
                let (na, nb) = (normals[*a].as_dvec3(), normals[*b].as_dvec3());
                // Inconsistent winding: compare the lines the normals lie
                // on, not their signs.
                na.dot(nb).abs() < cos
            }
            _ => true,
        })
        .map(|(pair, _)| pair)
        .collect();
    out.sort_unstable();
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::shapes::ShapeSpec;

    #[test]
    fn a_box_has_twelve_straight_edges_meeting_three_by_three() {
        let s = ShapeSpec::Box {
            size: DVec3::new(300.0, 200.0, 10.0),
        }
        .build()
        .unwrap();
        let c = Curves::build(&s.mesh, &s.circles);
        assert_eq!(c.curves.len(), 12);
        assert!(
            c.curves
                .iter()
                .all(|k| k.shape == CurveShape::Line && !k.closed)
        );
        let total: f64 = c.curves.iter().map(EdgeCurve::length).sum();
        assert!((total - 4.0 * (300.0 + 200.0 + 10.0)).abs() < 1e-3);
        // One top edge's loop is the top face's four edges.
        let top = c
            .curves
            .iter()
            .position(|k| k.start().z > 9.0 && k.end().z > 9.0)
            .unwrap();
        let ring = c.loop_of(top, 0.01, DVec3::Z);
        assert_eq!(ring.len(), 4, "{ring:?}");
        assert!(ring.iter().all(|&i| c.curves[i].start().z > 9.0));
        // The face beside a top edge, seen from above, is the top face.
        let node = c.curves[top].nodes[0];
        let n = c.normal_near(node, DVec3::Z).unwrap();
        assert!((n - DVec3::Z).length() < 1e-9);
    }

    #[test]
    fn a_cylinder_has_two_closed_rims_on_its_exact_circles() {
        let s = ShapeSpec::Cylinder {
            radius: 15.0,
            height: 10.0,
        }
        .build()
        .unwrap();
        let c = Curves::build(&s.mesh, &s.circles);
        assert_eq!(c.curves.len(), 2);
        for k in &c.curves {
            assert!(k.closed);
            assert!(matches!(k.shape, CurveShape::Arc { .. }));
        }
        assert_eq!(c.loop_of(0, 0.01, DVec3::Z), vec![0]);
    }

    #[test]
    fn a_slot_splits_into_lines_and_arcs() {
        // A flat slot outline: two half circles (radius 10 about x = 0 and
        // x = 50) joined by tangent lines; no corner, four curves.
        let r = 10.0;
        let mut pts: Vec<DVec3> = Vec::new();
        let steps = 18;
        for k in 0..=steps {
            let a = -std::f64::consts::FRAC_PI_2
                + std::f64::consts::PI * f64::from(k) / f64::from(steps);
            pts.push(DVec3::new(50.0 + r * a.cos(), r * a.sin(), 0.0));
        }
        for k in 0..=steps {
            let a = std::f64::consts::FRAC_PI_2
                + std::f64::consts::PI * f64::from(k) / f64::from(steps);
            pts.push(DVec3::new(r * a.cos(), r * a.sin(), 0.0));
        }
        let n = pts.len();
        let positions: Vec<glam::Vec3> = pts.iter().map(|p| p.as_vec3()).collect();
        // A fan of triangles so the mesh is valid; only the outline counts.
        #[allow(clippy::cast_possible_truncation)]
        let tris: Vec<[u32; 3]> = (1..n - 1).map(|i| [0, i as u32, i as u32 + 1]).collect();
        #[allow(clippy::cast_possible_truncation)]
        let outline: Vec<[u32; 2]> = (0..n).map(|i| [i as u32, ((i + 1) % n) as u32]).collect();
        let mesh = Mesh::new(positions, tris)
            .unwrap()
            .with_outline(outline)
            .unwrap();
        let circles = [
            CircleFeature {
                centre: DVec3::new(50.0, 0.0, 0.0),
                axis: DVec3::Z,
                radius: r,
                sweep: std::f64::consts::PI,
            },
            CircleFeature {
                centre: DVec3::ZERO,
                axis: DVec3::Z,
                radius: r,
                sweep: std::f64::consts::PI,
            },
        ];
        let c = Curves::build(&mesh, &circles);
        let kinds: Vec<CurveShape> = c.curves.iter().map(|k| k.shape).collect();
        assert_eq!(c.curves.len(), 4, "{kinds:?}");
        assert_eq!(
            kinds
                .iter()
                .filter(|k| matches!(k, CurveShape::Arc { .. }))
                .count(),
            2
        );
        assert_eq!(kinds.iter().filter(|k| **k == CurveShape::Line).count(), 2);
        // The four make one loop.
        assert_eq!(c.loop_of(0, 0.01, DVec3::Z).len(), 4);
    }

    #[test]
    fn plain_meshes_use_their_sharp_edges() {
        // A cuboid without an outline: 12 box edges are creases, the 6
        // face diagonals are flat.
        let mesh = Mesh::cuboid(glam::Vec3::ZERO, glam::Vec3::splat(10.0));
        assert_eq!(feature_edges(&mesh, FEATURE_DEG).len(), 12);
        let c = Curves::build(&mesh, &[]);
        assert_eq!(c.curves.len(), 12);
    }
}
