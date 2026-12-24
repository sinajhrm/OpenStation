//! Snapping a pick to a target pose.
//!
//! Given a [`SceneHit`], each [`SnapMode`] chooses a point on the hit
//! triangle's geometry; the resulting target pose is fully deterministic so
//! tests (and the M2 E2E scenario) can assert exact values:
//!
//! - **position**: the snapped point (world frame, mm);
//! - **orientation**: tool-style — the target's Z axis points *into* the
//!   surface (opposite the viewer-facing face normal); its X axis is world
//!   +X projected onto the surface plane, or world +Y projected when the
//!   surface faces along ±X; Y completes a right-handed frame.
//!
//! This orientation rule is an OpenStation UI convention (a sensible
//! approach direction for a new target), not a RAPID or robot fact.

use crate::pick::SceneHit;
use glam::{DMat3, DQuat, DVec3, Vec3};
use station_model::mesh::{CircleFeature, Mesh};
use station_model::scene::{Pose, Station};
use std::collections::HashMap;

/// Where on the picked geometry a target lands.
///
/// "Face" below means the planar face containing the hit: the hit triangle
/// plus every edge-connected coplanar triangle. Vertex and edge snapping use
/// the face's **outline**, never the internal triangulation edges a CAD
/// exporter invented. Without a [`FaceIndex`] the face degrades to the hit
/// triangle alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SnapMode {
    /// The face-outline corner nearest the hit point.
    Vertex,
    /// The midpoint of the face-outline edge nearest the hit point.
    EdgeMidpoint,
    /// The area-weighted centroid of the planar face containing the hit
    /// (the hit triangle plus every edge-connected coplanar triangle).
    FaceOrigin,
    /// Exactly the hit point.
    Free,
    /// The exact centre of the part's circular edge nearest the hit — a
    /// hole's centre on the clicked face. Only for parts imported from
    /// exact CAD (STEP): the centre is the CAD value, not a mesh estimate.
    CircleCentre,
}

impl SnapMode {
    /// Every mode, in UI order.
    pub const ALL: [Self; 5] = [
        Self::Vertex,
        Self::EdgeMidpoint,
        Self::FaceOrigin,
        Self::CircleCentre,
        Self::Free,
    ];
}

/// A snapped target candidate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snap {
    /// The mode that produced it.
    pub mode: SnapMode,
    /// Snapped point, world frame.
    pub point: DVec3,
    /// Unit surface normal, world frame, facing the viewer.
    pub normal: DVec3,
    /// The target pose (see the module docs for the orientation rule).
    pub pose: Pose,
}

/// Triangle adjacency across shared edges, for [`SnapMode::FaceOrigin`].
/// Build once per mesh and reuse.
///
/// Stored as two compressed lists (CSR) from one sort of the
/// `(edge, triangle)` pairs: the triangles of each edge side by side, and
/// for each triangle the edges it has. The neighbours of a triangle are the
/// other triangles on its edges, read from these on demand, so memory stays
/// linear in the triangles even where many triangles share one edge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FaceIndex {
    /// Triangle ids grouped by edge, edges in key order, ids ascending.
    edge_tris: Vec<u32>,
    /// Edge `e`'s triangles are `edge_tris[edge_start[e]..edge_start[e + 1]]`.
    edge_start: Vec<u32>,
    /// Edge ids of each triangle (one per non-degenerate corner pair).
    tri_edges: Vec<u32>,
    /// Triangle `t`'s edges are `tri_edges[tri_start[t]..tri_start[t + 1]]`.
    tri_start: Vec<u32>,
}

/// The most triangles a [`FaceIndex`] covers: three pairs each must be
/// countable in a `u32`. Triangles beyond it have no neighbours (a face
/// snap there is the hit triangle alone); no real part comes near it.
const FACE_INDEX_MAX_TRIANGLES: usize = (u32::MAX / 3) as usize;

impl FaceIndex {
    /// Build the adjacency for a mesh: O(T log T), one sort.
    #[must_use]
    pub fn build(mesh: &Mesh) -> Self {
        let count = mesh.triangle_count().min(FACE_INDEX_MAX_TRIANGLES);
        let mut pairs: Vec<(u64, u32)> = Vec::with_capacity(count * 3);
        for (&[a, b, c], i) in mesh.triangles().iter().take(count).zip(0_u32..) {
            for (p, q) in [(a, b), (b, c), (c, a)] {
                if p != q {
                    pairs.push(((u64::from(p.min(q)) << 32) | u64::from(p.max(q)), i));
                }
            }
        }
        pairs.sort_unstable();
        // Every count below is at most 3 × FACE_INDEX_MAX_TRIANGLES.
        let as_u32 = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let mut edge_tris = Vec::with_capacity(pairs.len());
        let mut edge_start = Vec::new();
        // The edge id of every pair, in pair order.
        let mut edge_of = Vec::with_capacity(pairs.len());
        let mut last: Option<u64> = None;
        for &(key, t) in &pairs {
            if last != Some(key) {
                edge_start.push(as_u32(edge_tris.len()));
                last = Some(key);
            }
            edge_tris.push(t);
            edge_of.push(as_u32(edge_start.len().saturating_sub(1)));
        }
        edge_start.push(as_u32(edge_tris.len()));
        // Count each triangle's pairs, then place its edge ids.
        let mut tri_start = vec![0_u32; count + 1];
        for &(_, t) in &pairs {
            if let Some(n) = tri_start.get_mut(t as usize + 1) {
                *n += 1;
            }
        }
        for i in 1..tri_start.len() {
            let before = tri_start.get(i - 1).copied().unwrap_or(0);
            if let Some(n) = tri_start.get_mut(i) {
                *n += before;
            }
        }
        let mut fill = tri_start.clone();
        let mut tri_edges = vec![0_u32; pairs.len()];
        for (&(_, t), &e) in pairs.iter().zip(&edge_of) {
            if let Some(at) = fill.get_mut(t as usize) {
                if let Some(slot) = tri_edges.get_mut(*at as usize) {
                    *slot = e;
                }
                *at += 1;
            }
        }
        Self {
            edge_tris,
            edge_start,
            tri_edges,
            tri_start,
        }
    }

    /// The triangles sharing an edge with triangle `t`, once per shared
    /// edge (a triangle sharing two edges comes twice); none for a triangle
    /// the index does not cover.
    pub(crate) fn neighbors(&self, t: usize) -> impl Iterator<Item = u32> + '_ {
        let range = |starts: &[u32], i: usize| {
            let lo = starts.get(i).copied().unwrap_or(0) as usize;
            let hi = starts.get(i + 1).copied().unwrap_or(0) as usize;
            lo..hi.max(lo)
        };
        let edges = self.tri_edges.get(range(&self.tri_start, t)).unwrap_or(&[]);
        edges.iter().flat_map(move |&e| {
            self.edge_tris
                .get(range(&self.edge_start, e as usize))
                .unwrap_or(&[])
                .iter()
                .copied()
                .filter(move |&o| o as usize != t)
        })
    }
}

/// Snap a scene hit. `faces` must be the [`FaceIndex`] of the hit object's
/// mesh for [`SnapMode::FaceOrigin`] (without it, that mode falls back to the
/// hit triangle's centroid). `None` if the hit no longer matches the station.
#[must_use]
pub fn snap(
    station: &Station,
    hit: &SceneHit,
    mode: SnapMode,
    faces: Option<&FaceIndex>,
) -> Option<Snap> {
    let obj = station.object(hit.object)?;
    let mesh = station.mesh(obj.mesh?)?;
    let world = station.world_pose(hit.object)?;
    let p = hit.local.point;

    if mode == SnapMode::CircleCentre {
        let c = nearest_circle(station.circles(obj.mesh?), p)?;
        let point = world.transform_point(c.centre);
        // The approach runs along the circle's axis, from the side the
        // viewer sees.
        let axis = (world.rotation * c.axis).normalize_or(DVec3::Z);
        let normal = if axis.dot(hit.normal) < 0.0 {
            -axis
        } else {
            axis
        };
        return Some(Snap {
            mode,
            point,
            normal,
            pose: Pose {
                translation: point,
                rotation: approach_rotation(normal),
            },
        });
    }

    let local_point = if mode == SnapMode::Free {
        p
    } else {
        let face = match faces {
            Some(index) => planar_face(mesh, index, hit.local.triangle)?,
            None => vec![hit.local.triangle],
        };
        match mode {
            SnapMode::Free | SnapMode::CircleCentre => p,
            SnapMode::FaceOrigin => face_centroid(mesh, &face)?,
            SnapMode::Vertex => outline_edges(mesh, &face)
                .into_iter()
                .flatten()
                .min_by(|x, y| x.distance_squared(p).total_cmp(&y.distance_squared(p)))?,
            SnapMode::EdgeMidpoint => outline_edges(mesh, &face)
                .into_iter()
                .min_by(|[x0, x1], [y0, y1]| {
                    segment_distance_sq(p, *x0, *x1).total_cmp(&segment_distance_sq(p, *y0, *y1))
                })
                .map(|[s, e]| (s + e) * 0.5)?,
        }
    };

    let point = world.transform_point(local_point);
    let normal = hit.normal;
    Some(Snap {
        mode,
        point,
        normal,
        pose: Pose {
            translation: point,
            rotation: approach_rotation(normal),
        },
    })
}

/// The outline of the planar face a hit lies on, in world coordinates:
/// the corners and edges [`SnapMode::Vertex`] and [`SnapMode::EdgeMidpoint`]
/// choose from and the face [`SnapMode::FaceOrigin`] takes the centre of
/// (the hit triangle alone without a [`FaceIndex`]). Empty when the hit
/// no longer matches the station. For showing where a click will snap.
#[must_use]
pub fn face_outline(
    station: &Station,
    hit: &SceneHit,
    faces: Option<&FaceIndex>,
) -> Vec<[DVec3; 2]> {
    let Some(obj) = station.object(hit.object) else {
        return Vec::new();
    };
    let (Some(mesh), Some(world)) = (
        obj.mesh.and_then(|m| station.mesh(m)),
        station.world_pose(hit.object),
    ) else {
        return Vec::new();
    };
    let face = faces
        .and_then(|index| planar_face(mesh, index, hit.local.triangle))
        .unwrap_or_else(|| vec![hit.local.triangle]);
    outline_edges(mesh, &face)
        .into_iter()
        .map(|[a, b]| [world.transform_point(a), world.transform_point(b)])
        .collect()
}

/// The circle a [`SnapMode::CircleCentre`] snap of this hit takes the
/// centre of, in world coordinates (the hole rim to show).
#[must_use]
pub fn snapped_circle(station: &Station, hit: &SceneHit) -> Option<CircleFeature> {
    let obj = station.object(hit.object)?;
    let c = nearest_circle(station.circles(obj.mesh?), hit.local.point)?;
    let world = station.world_pose(hit.object)?;
    Some(CircleFeature {
        centre: world.transform_point(c.centre),
        axis: (world.rotation * c.axis).normalize_or(DVec3::Z),
        ..c
    })
}

/// The circle whose rim is nearest `p` (mesh frame), preferring circles
/// in the plane through `p` — on a plate's top face, that face's hole
/// rims rather than the bottom face's. The tolerance absorbs the `f32`
/// mesh the hit point lies on.
fn nearest_circle(circles: &[CircleFeature], p: DVec3) -> Option<CircleFeature> {
    let tol = 0.01 + 1e-6 * p.length();
    let rim = |c: &CircleFeature| {
        let d = p - c.centre;
        let h = d.dot(c.axis);
        let rho = (d - c.axis * h).length();
        (rho - c.radius).hypot(h)
    };
    let in_plane: Vec<&CircleFeature> = circles
        .iter()
        .filter(|c| (p - c.centre).dot(c.axis).abs() <= tol)
        .collect();
    let pool: Vec<&CircleFeature> = if in_plane.is_empty() {
        circles.iter().collect()
    } else {
        in_plane
    };
    pool.into_iter()
        .min_by(|a, b| rim(a).total_cmp(&rim(b)))
        .copied()
}

/// Orientation with Z = −normal and X = world +X projected onto the surface
/// plane (world +Y if that projection vanishes).
#[must_use]
pub fn approach_rotation(normal: DVec3) -> DQuat {
    let z = -normal.normalize_or(DVec3::Z);
    let project = |v: DVec3| (v - z * v.dot(z)).normalize_or_zero();
    let mut x = project(DVec3::X);
    if x.length_squared() < 0.5 {
        x = project(DVec3::Y);
    }
    let y = z.cross(x);
    DQuat::from_mat3(&DMat3::from_cols(x, y, z)).normalize()
}

fn segment_distance_sq(p: DVec3, a: DVec3, b: DVec3) -> f64 {
    let ab = b - a;
    let len2 = ab.length_squared();
    let t = if len2 > 0.0 {
        ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance_squared(a + ab * t)
}

/// Area-weighted centroid of a set of triangles (mesh frame); the plain
/// vertex average if every triangle is degenerate.
fn face_centroid(mesh: &Mesh, face: &[usize]) -> Option<DVec3> {
    let mut area_sum = 0.0;
    let mut weighted = DVec3::ZERO;
    let mut plain = DVec3::ZERO;
    for &t in face {
        let [p, q, r] = mesh.triangle(t)?.map(Vec3::as_dvec3);
        let area = (q - p).cross(r - p).length() * 0.5;
        area_sum += area;
        weighted += (p + q + r) / 3.0 * area;
        plain += (p + q + r) / 3.0;
    }
    if face.is_empty() {
        return None;
    }
    Some(if area_sum > 0.0 {
        weighted / area_sum
    } else {
        plain / face.len() as f64
    })
}

/// The outline of a face: edges used by exactly one of its triangles, as
/// mesh-frame segments, in a deterministic (sorted vertex-index) order.
fn outline_edges(mesh: &Mesh, face: &[usize]) -> Vec<[DVec3; 2]> {
    let mut count: HashMap<[u32; 2], u32> = HashMap::new();
    for &t in face {
        let Some(&[a, b, c]) = mesh.triangles().get(t) else {
            continue;
        };
        for (p, q) in [(a, b), (b, c), (c, a)] {
            if p != q {
                *count.entry([p.min(q), p.max(q)]).or_default() += 1;
            }
        }
    }
    let mut keys: Vec<[u32; 2]> = count
        .into_iter()
        .filter_map(|(k, n)| (n == 1).then_some(k))
        .collect();
    keys.sort_unstable();
    let pos = mesh.positions();
    keys.into_iter()
        .filter_map(|[a, b]| {
            Some([
                pos.get(a as usize)?.as_dvec3(),
                pos.get(b as usize)?.as_dvec3(),
            ])
        })
        .collect()
}

/// Flood-fill the edge-connected triangles coplanar with `start` (mesh
/// frame). Always contains `start`.
fn planar_face(mesh: &Mesh, index: &FaceIndex, start: usize) -> Option<Vec<usize>> {
    let [a, b, c] = mesh.triangle(start)?.map(Vec3::as_dvec3);
    let n = (b - a).cross(c - a).normalize_or_zero();
    if n == DVec3::ZERO {
        return Some(vec![start]);
    }
    // Plane tolerance scales with the mesh so mm- and m-sized parts behave.
    let scale = mesh
        .bounds()
        .map_or(1.0, |bb| f64::from(bb.bounding_radius()).max(1e-6));
    let plane_tol = scale * 1e-6;
    let coplanar = |t: usize| -> bool {
        let Some([p, q, r]) = mesh.triangle(t).map(|t| t.map(Vec3::as_dvec3)) else {
            return false;
        };
        let tn = (q - p).cross(r - p).normalize_or_zero();
        // |dot|: tolerate flipped winding on neighbouring triangles.
        tn.dot(n).abs() > 1.0 - 1e-9 && [p, q, r].iter().all(|v| (*v - a).dot(n).abs() <= plane_tol)
    };

    let mut seen = vec![false; mesh.triangle_count()];
    let mut stack = vec![start];
    *seen.get_mut(start)? = true;
    let mut face = Vec::new();
    while let Some(t) = stack.pop() {
        face.push(t);
        for nb in index.neighbors(t) {
            let nb = nb as usize;
            if seen.get(nb).copied() == Some(false) && coplanar(nb) {
                if let Some(flag) = seen.get_mut(nb) {
                    *flag = true;
                }
                stack.push(nb);
            }
        }
    }
    face.sort_unstable();
    Some(face)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::camera::Ray;
    use crate::pick::pick;
    use station_model::scene::ObjectKind;

    fn close(a: DVec3, b: DVec3) -> bool {
        (a - b).length() < 1e-9
    }

    /// A 100 × 60 × 40 box placed at (1000, 0, 0); ray straight down at
    /// local (30, 10) on the top face.
    fn setup() -> (Station, SceneHit, FaceIndex) {
        let mut s = Station::new();
        let mesh = Mesh::cuboid(Vec3::ZERO, Vec3::new(100.0, 60.0, 40.0));
        let faces = FaceIndex::build(&mesh);
        let m = s.add_mesh(mesh);
        s.add_object(
            "block",
            ObjectKind::Fixture,
            Pose::from_translation(DVec3::new(1000.0, 0.0, 0.0)),
            Some(m),
        )
        .unwrap();
        let ray = Ray {
            origin: DVec3::new(1030.0, 10.0, 500.0),
            dir: DVec3::NEG_Z,
        };
        let hit = pick(&s, ray).unwrap();
        (s, hit, faces)
    }

    #[test]
    fn circle_centre_snap_is_the_exact_cad_hole_centre() {
        let plate = station_model::step::sample::plasma_plate();
        let part =
            station_model::step::read(&station_model::step::sample::plate_step(&plate)).unwrap();
        let mut s = Station::new();
        let m = s.add_mesh_with_circles(part.mesh, part.circles);
        let placed = Pose::from_translation(DVec3::new(1450.0, 100.0, 720.0));
        s.add_object("plate", ObjectKind::Part, placed, Some(m))
            .unwrap();
        for &(cx, cy, dia) in &plate.holes {
            // Click the top face just outside the rim, on each side.
            for (dx, dy) in [(dia / 2.0 + 3.0, 0.0), (0.0, -(dia / 2.0 + 1.0))] {
                let ray = Ray {
                    origin: DVec3::new(1450.0 + cx + dx, 100.0 + cy + dy, 1500.0),
                    dir: DVec3::NEG_Z,
                };
                let hit = pick(&s, ray).unwrap();
                let snap = snap(&s, &hit, SnapMode::CircleCentre, None).unwrap();
                // Exactly the CAD centre on the top face, placed.
                assert_eq!(
                    snap.point,
                    DVec3::new(1450.0 + cx, 100.0 + cy, 720.0 + plate.thickness)
                );
                // The rim shown is that hole's.
                let rim = snapped_circle(&s, &hit).unwrap();
                assert_eq!(rim.centre, snap.point);
                assert!((rim.radius - dia / 2.0).abs() < 1e-9);
                // Approach down the hole's axis, from the side seen.
                assert!(close(snap.normal, DVec3::Z));
                assert!(close(snap.pose.rotation * DVec3::Z, DVec3::NEG_Z));
            }
        }
        // A mesh without exact circles has no circle snap.
        let (plain, hit, f) = setup();
        assert!(snap(&plain, &hit, SnapMode::CircleCentre, Some(&f)).is_none());
    }

    #[test]
    fn the_face_outline_is_what_the_snaps_choose_from() {
        let (s, hit, faces) = setup();
        // The whole top face (two triangles): its four edges, at the top.
        let outline = face_outline(&s, &hit, Some(&faces));
        assert_eq!(outline.len(), 4, "{outline:?}");
        for [a, b] in &outline {
            assert!((a.z - 40.0).abs() < 1e-9 && (b.z - 40.0).abs() < 1e-9);
        }
        // The vertex and edge-midpoint snaps are on it.
        let v = snap(&s, &hit, SnapMode::Vertex, Some(&faces)).unwrap();
        assert!(
            outline
                .iter()
                .any(|[a, b]| close(*a, v.point) || close(*b, v.point))
        );
        let e = snap(&s, &hit, SnapMode::EdgeMidpoint, Some(&faces)).unwrap();
        assert!(outline.iter().any(|[a, b]| close((*a + *b) * 0.5, e.point)));
        // Without the index: the hit triangle's three edges.
        assert_eq!(face_outline(&s, &hit, None).len(), 3);
        // A box has no hole rim to show.
        assert!(snapped_circle(&s, &hit).is_none());
    }

    #[test]
    fn nearest_circle_prefers_rims_in_the_clicked_plane() {
        let top = CircleFeature {
            centre: DVec3::new(0.0, 0.0, 10.0),
            axis: DVec3::Z,
            radius: 15.0,
            sweep: std::f64::consts::TAU,
        };
        let bottom = CircleFeature {
            centre: DVec3::ZERO,
            ..top
        };
        let other = CircleFeature {
            centre: DVec3::new(40.0, 0.0, 10.0),
            ..top
        };
        let all = [bottom, top, other];
        // On the top face beside the first hole: its top rim.
        let c = nearest_circle(&all, DVec3::new(17.0, 0.0, 10.0)).unwrap();
        assert_eq!(c.centre, top.centre);
        // Nearer the second hole's rim on the same face: that one.
        let c = nearest_circle(&all, DVec3::new(24.0, 0.0, 10.0)).unwrap();
        assert_eq!(c.centre, other.centre);
        // Inside the first hole's wall, nearer the bottom: the bottom rim.
        let c = nearest_circle(&all, DVec3::new(15.0, 0.0, 2.0)).unwrap();
        assert_eq!(c.centre, bottom.centre);
        assert!(nearest_circle(&[], DVec3::ZERO).is_none());
    }

    #[test]
    fn free_snap_is_the_hit_point() {
        let (s, hit, f) = setup();
        let snap = snap(&s, &hit, SnapMode::Free, Some(&f)).unwrap();
        assert!(close(snap.point, DVec3::new(1030.0, 10.0, 40.0)));
    }

    #[test]
    fn vertex_snap_picks_the_nearest_corner_of_the_hit_triangle() {
        let (s, hit, f) = setup();
        let snap = snap(&s, &hit, SnapMode::Vertex, Some(&f)).unwrap();
        assert!(
            close(snap.point, DVec3::new(1000.0, 0.0, 40.0)),
            "{}",
            snap.point
        );
    }

    #[test]
    fn edge_midpoint_snap_uses_the_face_outline_not_the_triangulation() {
        let (s, hit, f) = setup();
        let snap = snap(&s, &hit, SnapMode::EdgeMidpoint, Some(&f)).unwrap();
        // The hit at local (30, 10) is 6.9 mm from the top face's internal
        // diagonal but 10 mm from its y = 0 outline edge: the outline wins.
        assert!(
            close(snap.point, DVec3::new(1050.0, 0.0, 40.0)),
            "{}",
            snap.point
        );
        // Without an index the face is the hit triangle alone, diagonal
        // included: midpoint of (0,0)–(100,60).
        let tri_only = super::snap(&s, &hit, SnapMode::EdgeMidpoint, None).unwrap();
        assert!(
            close(tri_only.point, DVec3::new(1050.0, 30.0, 40.0)),
            "{}",
            tri_only.point
        );
    }

    #[test]
    fn face_origin_snap_is_the_whole_planar_face_centroid() {
        let (s, hit, f) = setup();
        let snap = snap(&s, &hit, SnapMode::FaceOrigin, Some(&f)).unwrap();
        // Both top-face triangles merge: centroid of the 100 × 60 rectangle.
        assert!(
            close(snap.point, DVec3::new(1050.0, 30.0, 40.0)),
            "{}",
            snap.point
        );
        // Without an index it falls back to the hit triangle's centroid.
        let fallback = super::snap(&s, &hit, SnapMode::FaceOrigin, None).unwrap();
        assert!(
            close(fallback.point, DVec3::new(1000.0 + 200.0 / 3.0, 20.0, 40.0)),
            "{}",
            fallback.point
        );
    }

    #[test]
    fn snapped_pose_points_z_into_the_surface() {
        let (s, hit, f) = setup();
        let snap = snap(&s, &hit, SnapMode::Free, Some(&f)).unwrap();
        let r = snap.pose.rotation;
        assert!(close(r * DVec3::Z, DVec3::NEG_Z));
        assert!(close(r * DVec3::X, DVec3::X));
        assert!(close(r * DVec3::Y, DVec3::NEG_Y));
        assert!(close(snap.pose.translation, snap.point));
    }

    /// The adjacency as it was built before the compressed lists: a map
    /// from edge to triangles, then one list per triangle. The oracle for
    /// the compressed index.
    fn hashmap_neighbors(mesh: &Mesh) -> Vec<Vec<u32>> {
        let mut by_edge: HashMap<[u32; 2], Vec<u32>> = HashMap::new();
        for (i, &[a, b, c]) in mesh.triangles().iter().enumerate() {
            let i = u32::try_from(i).unwrap();
            for (p, q) in [(a, b), (b, c), (c, a)] {
                if p != q {
                    by_edge.entry([p.min(q), p.max(q)]).or_default().push(i);
                }
            }
        }
        let mut neighbors = vec![Vec::new(); mesh.triangle_count()];
        for tris in by_edge.values() {
            for &t in tris {
                neighbors[t as usize].extend(tris.iter().copied().filter(|&o| o != t));
            }
        }
        neighbors
    }

    /// Each triangle's neighbours, sorted (the order is not part of the
    /// contract: the face flood fill sorts what it finds).
    fn sorted(lists: impl IntoIterator<Item = Vec<u32>>) -> Vec<Vec<u32>> {
        lists
            .into_iter()
            .map(|mut l| {
                l.sort_unstable();
                l
            })
            .collect()
    }

    proptest::proptest! {
        #[test]
        fn face_index_csr_equals_the_hashmap_version(
            vertices in 1_u32..9,
            raw in proptest::collection::vec((0_u32..9, 0_u32..9, 0_u32..9), 0..80),
        ) {
            // Few vertices: edges are shared by many triangles, and some
            // triangles are degenerate (a repeated corner) or repeated.
            let positions: Vec<Vec3> = (0..vertices)
                .map(|i| Vec3::new(i as f32, (i * i) as f32, 0.0))
                .collect();
            let triangles: Vec<[u32; 3]> = raw
                .iter()
                .map(|&(a, b, c)| [a % vertices, b % vertices, c % vertices])
                .collect();
            let mesh = Mesh::new(positions, triangles).unwrap();
            let index = FaceIndex::build(&mesh);
            let csr = sorted((0..mesh.triangle_count()).map(|t| index.neighbors(t).collect()));
            proptest::prop_assert_eq!(csr, sorted(hashmap_neighbors(&mesh)));
            // Past the last triangle: no neighbours, no panic.
            proptest::prop_assert_eq!(index.neighbors(mesh.triangle_count()).count(), 0);
        }
    }

    #[test]
    fn face_index_of_a_closed_box_has_three_neighbours_per_triangle() {
        let mesh = Mesh::cuboid(Vec3::ZERO, Vec3::new(100.0, 60.0, 40.0));
        let index = FaceIndex::build(&mesh);
        for t in 0..mesh.triangle_count() {
            let mut n: Vec<u32> = index.neighbors(t).collect();
            // Closed and manifold: one other triangle across each edge.
            assert_eq!(n.len(), 3, "triangle {t}: {n:?}");
            n.sort_unstable();
            n.dedup();
            assert_eq!(n.len(), 3, "triangle {t}");
            assert!(!n.contains(&(t as u32)));
        }
        let empty = FaceIndex::build(&Mesh::default());
        assert_eq!(empty.neighbors(0).count(), 0);
    }

    #[test]
    fn approach_rotation_handles_x_aligned_normals() {
        // Surface facing +X: world X projects to zero, so X falls back to +Y.
        let r = approach_rotation(DVec3::X);
        assert!(close(r * DVec3::Z, DVec3::NEG_X));
        assert!(close(r * DVec3::X, DVec3::Y));
        // Always a proper rotation.
        assert!((r.length() - 1.0).abs() < 1e-12);
    }
}
