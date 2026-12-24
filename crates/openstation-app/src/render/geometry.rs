//! CPU-side geometry the renderer draws: GPU vertex layouts built from
//! station data, and generated line sets (grid, frame triads, bounding
//! boxes). Everything here is plain math with no GPU dependency, so it is
//! unit-tested directly.

use crate::look::{self, Pen, Role};
use glam::Vec3;
use station_model::mesh::{Aabb, Mesh};
use station_model::scene::Pose;

/// One vertex of the colored-line vertex buffer: world-space position, an
/// sRGB color and the pen it is drawn with. Lines are consecutive pairs;
/// the renderer draws each pair as one screen-space band as wide as the
/// pen says ([`crate::look`]).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct LineVertex {
    /// World-space position in millimetres.
    pub pos: [f32; 3],
    /// sRGB color with straight alpha.
    pub color: [u8; 4],
    /// The pen ([`Pen`] as a number).
    pub pen: u32,
}

/// Append the segment `a`–`b` in `color`, drawn with `pen`.
pub fn push_segment(out: &mut Vec<LineVertex>, a: Vec3, b: Vec3, color: [u8; 4], pen: Pen) {
    let pen = u32::from(pen as u8);
    out.push(LineVertex {
        pos: a.to_array(),
        color,
        pen,
    });
    out.push(LineVertex {
        pos: b.to_array(),
        color,
        pen,
    });
}

/// Colors of the grid and the world axes, in the look in use.
pub mod colors {
    use crate::look::{self, Role};

    /// Minor grid line.
    #[must_use]
    pub fn grid_minor() -> [u8; 4] {
        look::color(Role::GridMinor)
    }
    /// Major grid line.
    #[must_use]
    pub fn grid_major() -> [u8; 4] {
        look::color(Role::GridMajor)
    }
    /// X axis (and triad X).
    #[must_use]
    pub fn axis_x() -> [u8; 4] {
        look::color(Role::AxisX)
    }
    /// Y axis (and triad Y).
    #[must_use]
    pub fn axis_y() -> [u8; 4] {
        look::color(Role::AxisY)
    }
    /// Z axis (and triad Z).
    #[must_use]
    pub fn axis_z() -> [u8; 4] {
        look::color(Role::AxisZ)
    }
}

/// The floor grid in the XY plane (Z = 0), centred on the origin:
/// `2 * half_lines + 1` lines per direction spaced `spacing_mm` apart, with
/// every `major_every`-th line (counted from the origin) in the major color.
/// The two origin lines are drawn as the world X and Y axes instead, plus a
/// short +Z axis stub, so the frame is always visible.
#[must_use]
pub fn grid_lines(half_lines: u32, spacing_mm: f32, major_every: u32) -> Vec<LineVertex> {
    let n = i64::from(half_lines);
    let extent = half_lines as f32 * spacing_mm;
    let mut out = Vec::with_capacity(((2 * n as usize + 1) * 2 + 3) * 2);
    let (minor, major) = (colors::grid_minor(), colors::grid_major());
    for i in -n..=n {
        #[allow(clippy::cast_precision_loss, reason = "grid indexes are small")]
        let d = i as f32 * spacing_mm;
        let color = if i == 0 {
            // The origin lines become the world axes below.
            continue;
        } else if major_every > 0 && i.unsigned_abs() % u64::from(major_every) == 0 {
            major
        } else {
            minor
        };
        // Parallel to X at y = d, and parallel to Y at x = d.
        push_segment(
            &mut out,
            Vec3::new(-extent, d, 0.0),
            Vec3::new(extent, d, 0.0),
            color,
            Pen::Grid,
        );
        push_segment(
            &mut out,
            Vec3::new(d, -extent, 0.0),
            Vec3::new(d, extent, 0.0),
            color,
            Pen::Grid,
        );
    }
    // World axes through the origin: full-length X (red) and Y (green), and a
    // +Z stub (blue) one major cell tall.
    push_segment(
        &mut out,
        Vec3::new(-extent, 0.0, 0.0),
        Vec3::new(extent, 0.0, 0.0),
        colors::axis_x(),
        Pen::Axis,
    );
    push_segment(
        &mut out,
        Vec3::new(0.0, -extent, 0.0),
        Vec3::new(0.0, extent, 0.0),
        colors::axis_y(),
        Pen::Axis,
    );
    #[allow(clippy::cast_precision_loss, reason = "major_every is small")]
    let z_len = spacing_mm * major_every.max(1) as f32;
    push_segment(
        &mut out,
        Vec3::ZERO,
        Vec3::new(0.0, 0.0, z_len),
        colors::axis_z(),
        Pen::Axis,
    );
    out
}

/// A coordinate-frame triad at `pose`: X red, Y green, Z blue (as the
/// look colours them), each `len_mm` long, drawn with `pen`.
pub fn push_triad(out: &mut Vec<LineVertex>, pose: Pose, len_mm: f64, pen: Pen) {
    let origin = pose.translation;
    let axes = [
        (glam::DVec3::X, look::color(Role::AxisX)),
        (glam::DVec3::Y, look::color(Role::AxisY)),
        (glam::DVec3::Z, look::color(Role::AxisZ)),
    ];
    for (axis, color) in axes {
        let tip = origin + pose.rotation * (axis * len_mm);
        push_segment(out, origin.as_vec3(), tip.as_vec3(), color, pen);
    }
}

/// The twelve edges of an axis-aligned box, transformed by `pose`.
pub fn push_aabb(out: &mut Vec<LineVertex>, aabb: Aabb, pose: Pose, color: [u8; 4], pen: Pen) {
    let corners = aabb.corners();
    let affine = pose.to_affine();
    let world: Vec<Vec3> = corners
        .iter()
        .map(|c| affine.transform_point3(c.as_dvec3()).as_vec3())
        .collect();
    for [a, b] in Aabb::EDGES {
        // Indexing is safe: EDGES only holds indices 0..8 and `world` has 8.
        if let (Some(&pa), Some(&pb)) = (world.get(a), world.get(b)) {
            push_segment(out, pa, pb, color, pen);
        }
    }
}

/// A mesh converted to the renderer's buffer layout: tightly packed `f32`
/// positions, triangle indices, and unique-edge line indices.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshBuffers {
    /// Vertex positions, 12 bytes each.
    pub positions: Vec<[f32; 3]>,
    /// Triangle-list indices.
    pub tri_indices: Vec<u32>,
    /// Line-list indices: a CAD part's real edges, or each unique mesh
    /// edge once.
    pub edge_indices: Vec<u32>,
}

impl MeshBuffers {
    /// Build the GPU layout from a station mesh.
    #[must_use]
    pub fn from_mesh(mesh: &Mesh) -> Self {
        let positions = mesh.positions().iter().map(|p| p.to_array()).collect();
        let tri_indices = mesh.triangles().iter().flatten().copied().collect();
        // The mesh's cached edges: built once per mesh, shared by clones.
        let edge_indices = mesh
            .display_edges_shared()
            .iter()
            .flatten()
            .copied()
            .collect();
        Self {
            positions,
            tri_indices,
            edge_indices,
        }
    }

    /// The edges as segments (both ends' positions), the renderer's
    /// per-edge instances: an edge is drawn as a band as wide as its pen.
    #[must_use]
    pub fn edge_segments(&self) -> Vec<[f32; 6]> {
        self.edge_indices
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|[i, j]| {
                let a = self.positions.get(*i as usize)?;
                let b = self.positions.get(*j as usize)?;
                Some([a[0], a[1], a[2], b[0], b[1], b[2]])
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use glam::{DQuat, DVec3};

    #[test]
    fn grid_counts_and_axis_colors() {
        // half_lines = 2: i in {-2,-1,1,2} → 4 lines per direction = 8 lines,
        // plus X, Y and Z axes = 11 lines = 22 vertices.
        let g = grid_lines(2, 100.0, 2);
        assert_eq!(g.len(), 22);
        // The last three segments are the axes in order X, Y, Z, drawn
        // with the axis pen; the rest with the grid pen.
        assert_eq!(g[g.len() - 2].color, colors::axis_z());
        assert_eq!(g[g.len() - 2].pen, Pen::Axis as u32);
        assert_eq!(g[0].pen, Pen::Grid as u32);
        assert_eq!(g[g.len() - 2].pos, [0.0, 0.0, 0.0]);
        assert_eq!(g[g.len() - 1].pos, [0.0, 0.0, 200.0]);
        // ±2 lines are major; ±1 lines are minor.
        assert!(
            g.iter()
                .any(|v| v.color == colors::grid_major() && v.pos[1] == 200.0)
        );
        assert!(
            g.iter()
                .any(|v| v.color == colors::grid_minor() && v.pos[1] == 100.0)
        );
        // No line at the origin other than the axes.
        assert!(
            g.iter()
                .filter(|v| v.pen == Pen::Grid as u32)
                .all(|v| v.pos[0] != 0.0 || v.pos[1] != 0.0)
        );
    }

    #[test]
    fn triad_follows_the_pose() {
        let mut out = Vec::new();
        let pose = Pose {
            translation: DVec3::new(10.0, 20.0, 30.0),
            rotation: DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2),
        };
        push_triad(&mut out, pose, 100.0, Pen::Frame);
        assert_eq!(out.len(), 6);
        // +90° about Z sends +X to +Y: the X-axis tip lands at (10, 120, 30).
        assert_eq!(out[0].color, colors::axis_x());
        assert!(out.iter().all(|v| v.pen == Pen::Frame as u32));
        let tip = out[1].pos;
        assert!((tip[0] - 10.0).abs() < 1e-4);
        assert!((tip[1] - 120.0).abs() < 1e-4);
        assert!((tip[2] - 30.0).abs() < 1e-4);
    }

    #[test]
    fn aabb_lines_are_twelve_segments() {
        let mut out = Vec::new();
        let aabb = Aabb {
            min: Vec3::ZERO,
            max: Vec3::ONE,
        };
        push_aabb(
            &mut out,
            aabb,
            Pose::from_translation(DVec3::new(5.0, 0.0, 0.0)),
            [1, 2, 3, 255],
            Pen::Envelope,
        );
        assert_eq!(out.len(), 24);
        // Every vertex is one of the 8 translated corners.
        for v in &out {
            assert!(v.pos[0] == 5.0 || v.pos[0] == 6.0, "{:?}", v.pos);
        }
    }

    #[test]
    fn mesh_buffers_match_the_mesh() {
        let mesh = Mesh::cuboid(Vec3::ZERO, Vec3::ONE);
        let b = MeshBuffers::from_mesh(&mesh);
        assert_eq!(b.positions.len(), 8);
        assert_eq!(b.tri_indices.len(), 36);
        assert_eq!(b.edge_indices.len(), 18 * 2);
        assert!(b.tri_indices.iter().all(|&i| i < 8));
    }

    #[test]
    fn line_vertex_is_pod_sized() {
        // The renderer reads pairs as one 40-byte instance.
        assert_eq!(std::mem::size_of::<LineVertex>(), 20);
    }

    #[test]
    fn edge_segments_pair_the_edge_indices() {
        let mesh = Mesh::cuboid(Vec3::ZERO, Vec3::ONE);
        let b = MeshBuffers::from_mesh(&mesh);
        let segs = b.edge_segments();
        assert_eq!(segs.len(), b.edge_indices.len() / 2);
        let first = b.positions[b.edge_indices[0] as usize];
        assert_eq!(&segs[0][0..3], &first);
    }
}
