//! Indexed triangle meshes and axis-aligned bounding boxes.
//!
//! Mesh coordinates are `f32` in the mesh's own frame, in **millimetres**
//! (the station unit, matching RAPID's position data); importers convert
//! source units on the way in. Object placement (`f64` poses) lives in
//! [`crate::scene`].

use crate::bvh::Bvh;
use glam::Vec3;
use std::fmt;
use std::sync::{Arc, OnceLock};

/// Why a mesh could not be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MeshError {
    /// A triangle refers to a vertex that does not exist.
    IndexOutOfRange {
        /// Index of the offending triangle.
        triangle: usize,
        /// The bad vertex index.
        index: u32,
        /// How many vertices the mesh has.
        vertex_count: usize,
    },
    /// A vertex coordinate is NaN or infinite.
    NonFiniteVertex {
        /// Index of the offending vertex.
        vertex: usize,
    },
    /// More vertices than a `u32` index can address.
    TooManyVertices(usize),
    /// An outline edge refers to a vertex that does not exist.
    OutlineIndexOutOfRange {
        /// Index of the offending outline edge.
        edge: usize,
        /// The bad vertex index.
        index: u32,
        /// How many vertices the mesh has.
        vertex_count: usize,
    },
}

impl fmt::Display for MeshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IndexOutOfRange {
                triangle,
                index,
                vertex_count,
            } => write!(
                f,
                "triangle {triangle} refers to vertex {index}, but the mesh has only \
                 {vertex_count} vertices"
            ),
            Self::NonFiniteVertex { vertex } => {
                write!(f, "vertex {vertex} has a NaN or infinite coordinate")
            }
            Self::TooManyVertices(n) => {
                write!(f, "{n} vertices exceed the 32-bit index limit")
            }
            Self::OutlineIndexOutOfRange {
                edge,
                index,
                vertex_count,
            } => write!(
                f,
                "outline edge {edge} refers to vertex {index}, but the mesh has only \
                 {vertex_count} vertices"
            ),
        }
    }
}

impl std::error::Error for MeshError {}

/// An axis-aligned bounding box. Always non-empty (`min <= max` per axis).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    /// Minimum corner.
    pub min: Vec3,
    /// Maximum corner.
    pub max: Vec3,
}

impl Aabb {
    /// The smallest box containing every point; `None` for no points.
    #[must_use]
    pub fn from_points(points: impl IntoIterator<Item = Vec3>) -> Option<Self> {
        let mut iter = points.into_iter();
        let first = iter.next()?;
        let mut aabb = Self {
            min: first,
            max: first,
        };
        for p in iter {
            aabb.min = aabb.min.min(p);
            aabb.max = aabb.max.max(p);
        }
        Some(aabb)
    }

    /// The box containing both boxes.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }

    /// Centre point.
    #[must_use]
    pub fn center(self) -> Vec3 {
        (self.min + self.max) * 0.5
    }

    /// Edge lengths per axis.
    #[must_use]
    pub fn size(self) -> Vec3 {
        self.max - self.min
    }

    /// Radius of the sphere around [`Self::center`] that contains the box.
    #[must_use]
    pub fn bounding_radius(self) -> f32 {
        self.size().length() * 0.5
    }

    /// The eight corners, in a fixed order (bit 0 = x, bit 1 = y, bit 2 = z;
    /// set bit = max side).
    #[must_use]
    pub fn corners(self) -> [Vec3; 8] {
        let mut out = [Vec3::ZERO; 8];
        for (i, corner) in out.iter_mut().enumerate() {
            *corner = Vec3::new(
                if i & 1 == 0 { self.min.x } else { self.max.x },
                if i & 2 == 0 { self.min.y } else { self.max.y },
                if i & 4 == 0 { self.min.z } else { self.max.z },
            );
        }
        out
    }

    /// The twelve box edges as corner-index pairs into [`Self::corners`].
    pub const EDGES: [[usize; 2]; 12] = [
        [0, 1],
        [2, 3],
        [4, 5],
        [6, 7],
        [0, 2],
        [1, 3],
        [4, 6],
        [5, 7],
        [0, 4],
        [1, 5],
        [2, 6],
        [3, 7],
    ];
}

/// An exact circle — or arc — among a CAD part's edges, kept in `f64` in
/// the mesh frame (millimetres) so a snapped target can equal the CAD
/// value exactly; the tessellated mesh only approximates it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CircleFeature {
    /// Centre point.
    pub centre: glam::DVec3,
    /// Unit normal of the circle's plane (the CAD circle's own axis;
    /// its sign carries no meaning here).
    pub axis: glam::DVec3,
    /// Radius, > 0.
    pub radius: f64,
    /// Total angle the part's edges cover on this circle, radians in
    /// `(0, 2π]` (2π: a full circle, such as a round hole's rim).
    pub sweep: f64,
}

impl CircleFeature {
    /// The circle after scaling its mesh by `factors` (mesh X, Y, Z), when
    /// it is still a circle: a uniform scale, or a circle whose axis is
    /// one of the mesh axes and whose plane scales alike in both its
    /// directions. `None` otherwise (it became an ellipse).
    #[must_use]
    pub fn scaled(self, factors: glam::DVec3) -> Option<Self> {
        const SAME: f64 = 1e-12;
        let f = factors;
        let uniform = (f.x - f.y).abs() <= SAME && (f.y - f.z).abs() <= SAME;
        let in_plane = if uniform {
            Some(f.x)
        } else {
            (0..3).find_map(|k| {
                let (i, j) = ((k + 1) % 3, (k + 2) % 3);
                let along = self.axis[k].abs() >= 1.0 - 1e-12;
                (along && (f[i] - f[j]).abs() <= SAME).then_some(f[i])
            })
        };
        let s = in_plane?;
        Some(Self {
            centre: self.centre * f,
            axis: self.axis,
            radius: self.radius * s,
            sweep: self.sweep,
        })
    }
}

/// An indexed triangle mesh. Invariants (enforced by [`Mesh::new`] and
/// [`Mesh::with_outline`]): every index is in range and every coordinate
/// is finite.
///
/// The bounding box is computed when the mesh is built, so
/// [`Mesh::bounds`] costs nothing per call. The display edges
/// ([`Mesh::display_edges`]) and the triangle tree ([`Mesh::bvh`]) are
/// built on first use and shared by clones; equality and `Debug` ignore
/// these caches.
#[derive(Clone, Default)]
pub struct Mesh {
    positions: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    /// The part's real edges (CAD face boundaries), when known; the
    /// edge display modes draw these instead of every triangle edge.
    outline: Option<Vec<[u32; 2]>>,
    /// Bounding box of every vertex (`None` without vertices), kept up to
    /// date by every constructor and by [`Mesh::append_transformed`].
    bounds: Option<Aabb>,
    /// The edges to draw, built on first use. Reset whenever the
    /// triangles or the outline change.
    edges: OnceLock<Arc<[[u32; 2]]>>,
    /// The one BVH over the triangles (decision D5), built on first use.
    /// Reset by the one mutating method, [`Mesh::append_transformed`].
    bvh: OnceLock<Arc<Bvh>>,
}

impl PartialEq for Mesh {
    /// Same geometry: positions, triangles and outline. The caches are
    /// not compared (a mesh with a built tree equals one without).
    fn eq(&self, other: &Self) -> bool {
        self.positions == other.positions
            && self.triangles == other.triangles
            && self.outline == other.outline
    }
}

impl fmt::Debug for Mesh {
    /// As a derived `Debug` printed it before the cache existed.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Mesh")
            .field("positions", &self.positions)
            .field("triangles", &self.triangles)
            .field("outline", &self.outline)
            .finish()
    }
}

impl Mesh {
    /// Build a mesh, validating its invariants.
    ///
    /// # Errors
    /// [`MeshError`] when an index is out of range, a coordinate is not
    /// finite, or there are more vertices than `u32` can index.
    pub fn new(positions: Vec<Vec3>, triangles: Vec<[u32; 3]>) -> Result<Self, MeshError> {
        if u32::try_from(positions.len()).is_err() {
            return Err(MeshError::TooManyVertices(positions.len()));
        }
        if let Some(vertex) = positions.iter().position(|p| !p.is_finite()) {
            return Err(MeshError::NonFiniteVertex { vertex });
        }
        for (triangle, tri) in triangles.iter().enumerate() {
            for &index in tri {
                if index as usize >= positions.len() {
                    return Err(MeshError::IndexOutOfRange {
                        triangle,
                        index,
                        vertex_count: positions.len(),
                    });
                }
            }
        }
        Ok(Self::assemble(positions, triangles))
    }

    /// A mesh from parts whose invariants hold, with its bounds computed
    /// and empty caches.
    fn assemble(positions: Vec<Vec3>, triangles: Vec<[u32; 3]>) -> Self {
        let bounds = Aabb::from_points(positions.iter().copied());
        Self {
            positions,
            triangles,
            outline: None,
            bounds,
            edges: OnceLock::new(),
            bvh: OnceLock::new(),
        }
    }

    /// Builds the display edges and the triangle tree now, so the first
    /// draw with edges and the first pick or collision check find them
    /// ready. Meant for a background thread; each cache is built at most
    /// once whoever asks first.
    pub fn prewarm(&self) {
        let _ = self.display_edges();
        let _ = self.bvh();
    }

    /// The mesh's triangle tree, built on first use (it blocks while
    /// another thread builds it) and then shared by every clone. Picking
    /// and collision checks both use it.
    #[must_use]
    pub fn bvh(&self) -> Arc<Bvh> {
        Arc::clone(
            self.bvh
                .get_or_init(|| Arc::new(Bvh::build(&self.positions, &self.triangles))),
        )
    }

    /// The triangle tree if it is already built; never blocks or builds.
    #[must_use]
    pub fn bvh_if_built(&self) -> Option<&Arc<Bvh>> {
        self.bvh.get()
    }

    /// Attach the part's real edges (vertex-index pairs), replacing any
    /// outline it had.
    ///
    /// # Errors
    /// [`MeshError::OutlineIndexOutOfRange`] when an edge names a missing
    /// vertex.
    pub fn with_outline(mut self, edges: Vec<[u32; 2]>) -> Result<Self, MeshError> {
        for (edge, pair) in edges.iter().enumerate() {
            for &index in pair {
                if index as usize >= self.positions.len() {
                    return Err(MeshError::OutlineIndexOutOfRange {
                        edge,
                        index,
                        vertex_count: self.positions.len(),
                    });
                }
            }
        }
        self.outline = Some(edges);
        // The edges to draw are now the outline.
        self.edges = OnceLock::new();
        Ok(self)
    }

    /// A copy scaled about the mesh origin by `factors` along its own X, Y
    /// and Z (each > 0, so the winding and the outline stay valid).
    ///
    /// # Errors
    /// [`MeshError::NonFiniteVertex`] when a factor is not finite and
    /// positive, or a scaled coordinate overflows.
    pub fn scaled(&self, factors: glam::DVec3) -> Result<Self, MeshError> {
        if !(factors.is_finite() && factors.min_element() > 0.0) {
            return Err(MeshError::NonFiniteVertex { vertex: 0 });
        }
        let f = factors.as_vec3();
        let positions: Vec<Vec3> = self.positions.iter().map(|p| *p * f).collect();
        let mut out = Self::new(positions, self.triangles.clone())?;
        out.outline.clone_from(&self.outline);
        // Same triangles and outline: the edges to draw are the same
        // vertex pairs, so a cache already built is shared.
        out.edges = self.edges.clone();
        Ok(out)
    }

    /// The part's real edges, when the mesh came from exact CAD.
    #[must_use]
    pub fn outline(&self) -> Option<&[[u32; 2]]> {
        self.outline.as_deref()
    }

    /// The edges to draw in the edge display modes: the outline when
    /// there is one, otherwise every distinct triangle edge
    /// ([`Mesh::unique_edges`]). Built on first use (it blocks while
    /// another thread builds them) and then shared by every clone, so a
    /// call copies nothing.
    #[must_use]
    pub fn display_edges(&self) -> Arc<[[u32; 2]]> {
        Arc::clone(self.edges.get_or_init(|| match &self.outline {
            Some(edges) => Arc::from(edges.as_slice()),
            None => Arc::from(self.unique_edges()),
        }))
    }

    /// The edges to draw if they are already built; never blocks or
    /// builds.
    #[must_use]
    pub fn display_edges_if_built(&self) -> Option<&Arc<[[u32; 2]]>> {
        self.edges.get()
    }

    /// The same as [`Mesh::display_edges`] (the name it had while
    /// `display_edges` still returned a copy).
    #[must_use]
    pub fn display_edges_shared(&self) -> Arc<[[u32; 2]]> {
        self.display_edges()
    }

    /// Vertex positions.
    #[must_use]
    pub fn positions(&self) -> &[Vec3] {
        &self.positions
    }

    /// Triangles as vertex-index triples.
    #[must_use]
    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    /// Number of triangles.
    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    /// The three corner positions of triangle `i`, if it exists.
    #[must_use]
    pub fn triangle(&self, i: usize) -> Option<[Vec3; 3]> {
        let [a, b, c] = *self.triangles.get(i)?;
        Some([
            *self.positions.get(a as usize)?,
            *self.positions.get(b as usize)?,
            *self.positions.get(c as usize)?,
        ])
    }

    /// Bounding box of all vertices; `None` for an empty mesh. Computed
    /// when the mesh was built, so a call costs nothing.
    #[must_use]
    pub fn bounds(&self) -> Option<Aabb> {
        self.bounds
    }

    /// Unit face normal per triangle (counter-clockwise winding is the front
    /// face). Degenerate triangles get `Vec3::ZERO`.
    #[must_use]
    pub fn face_normals(&self) -> Vec<Vec3> {
        (0..self.triangles.len())
            .map(|i| {
                self.triangle(i).map_or(Vec3::ZERO, |[a, b, c]| {
                    (b - a).cross(c - a).normalize_or_zero()
                })
            })
            .collect()
    }

    /// Area-weighted unit normal per vertex (for smooth shading). Vertices
    /// that touch only degenerate triangles get `Vec3::ZERO`.
    #[must_use]
    pub fn vertex_normals(&self) -> Vec<Vec3> {
        let mut normals = vec![Vec3::ZERO; self.positions.len()];
        for (i, tri) in self.triangles.iter().enumerate() {
            let Some([a, b, c]) = self.triangle(i) else {
                continue;
            };
            // Unnormalized cross product = 2 × area × normal: area weighting.
            let weighted = (b - a).cross(c - a);
            for &v in tri {
                if let Some(n) = normals.get_mut(v as usize) {
                    *n += weighted;
                }
            }
        }
        normals.iter().map(|n| n.normalize_or_zero()).collect()
    }

    /// Every distinct edge once, as an ordered `(low, high)` index pair,
    /// sorted. Used for the edges and wireframe display modes.
    ///
    /// Each pair is packed into one `u64` (`low << 32 | high`, which sorts
    /// exactly like the pair), sorted and deduplicated: no hashing, and
    /// the same edges in the same order as a set followed by a sort.
    #[must_use]
    pub fn unique_edges(&self) -> Vec<[u32; 2]> {
        let mut keys: Vec<u64> = Vec::with_capacity(self.triangles.len() * 3);
        for &[a, b, c] in &self.triangles {
            for (p, q) in [(a, b), (b, c), (c, a)] {
                if p != q {
                    keys.push((u64::from(p.min(q)) << 32) | u64::from(p.max(q)));
                }
            }
        }
        keys.sort_unstable();
        keys.dedup();
        keys.into_iter()
            // Both halves came from a `u32`, so the casts are exact.
            .map(|k| [(k >> 32) as u32, (k & 0xFFFF_FFFF) as u32])
            .collect()
    }

    /// Append another mesh, transforming its vertices by `transform`.
    ///
    /// # Errors
    /// [`MeshError::TooManyVertices`] if the result would exceed the `u32`
    /// index range, or [`MeshError::NonFiniteVertex`] if the transform
    /// produced a non-finite coordinate. `self` is unchanged on error.
    pub fn append_transformed(
        &mut self,
        other: &Self,
        transform: glam::Mat4,
    ) -> Result<(), MeshError> {
        let total = self.positions.len() + other.positions.len();
        let offset =
            u32::try_from(self.positions.len()).map_err(|_| MeshError::TooManyVertices(total))?;
        if u32::try_from(total).is_err() {
            return Err(MeshError::TooManyVertices(total));
        }
        let moved: Vec<Vec3> = other
            .positions
            .iter()
            .map(|p| transform.transform_point3(*p))
            .collect();
        if let Some(i) = moved.iter().position(|p| !p.is_finite()) {
            return Err(MeshError::NonFiniteVertex {
                vertex: self.positions.len() + i,
            });
        }
        // An outline on either side survives: the side without one
        // contributes all of its triangle edges.
        if self.outline.is_some() || other.outline.is_some() {
            let mut edges = self.display_edges().to_vec();
            edges.extend(
                other
                    .display_edges()
                    .iter()
                    .map(|&[a, b]| [a + offset, b + offset]),
            );
            self.outline = Some(edges);
        }
        // Min and max round nothing, so the union compares equal to a
        // full rescan, without walking the vertices already held.
        let moved_bounds = Aabb::from_points(moved.iter().copied());
        self.bounds = match (self.bounds, moved_bounds) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (a, b) => a.or(b),
        };
        self.positions.extend(moved);
        self.triangles.extend(
            other
                .triangles
                .iter()
                .map(|t| [t[0] + offset, t[1] + offset, t[2] + offset]),
        );
        // The triangles changed: edges and a tree built before no longer fit.
        self.edges = OnceLock::new();
        self.bvh = OnceLock::new();
        Ok(())
    }

    /// A capped cylinder — or cone frustum, when the radii differ —
    /// between two points, tessellated with `segments` sides (clamped to
    /// 3..=256). Outward-facing CCW winding like [`Mesh::cuboid`].
    ///
    /// Placeholder geometry must never fail, so degenerate input is
    /// sanitized instead of refused: non-finite points become the origin,
    /// a zero-length axis becomes 1 mm of +Z, non-finite or tiny radii
    /// become 0.1.
    #[must_use]
    pub fn capped_cylinder(p0: Vec3, p1: Vec3, r0: f32, r1: f32, segments: u32) -> Self {
        let n = segments.clamp(3, 256) as usize;
        let p0 = if p0.is_finite() { p0 } else { Vec3::ZERO };
        let mut p1 = if p1.is_finite() { p1 } else { Vec3::ZERO };
        if (p1 - p0).length_squared() < 1e-12 {
            p1 = p0 + Vec3::Z;
        }
        let axis = (p1 - p0).normalize();
        let sane_r = |r: f32| if r.is_finite() { r.abs().max(0.1) } else { 0.1 };
        let (r0, r1) = (sane_r(r0), sane_r(r1));
        // Orthonormal frame (u, v, axis), right-handed.
        let helper = if axis.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
        let u = helper.cross(axis).normalize();
        let v = axis.cross(u);

        let mut positions = Vec::with_capacity(2 * n + 2);
        #[allow(clippy::cast_precision_loss)]
        for k in 0..n {
            let a = (k as f32) * std::f32::consts::TAU / (n as f32);
            positions.push(p0 + (u * a.cos() + v * a.sin()) * r0);
        }
        #[allow(clippy::cast_precision_loss)]
        for k in 0..n {
            let a = (k as f32) * std::f32::consts::TAU / (n as f32);
            positions.push(p1 + (u * a.cos() + v * a.sin()) * r1);
        }
        positions.push(p0); // bottom center
        positions.push(p1); // top center

        // n ≤ 256, so every index fits u32 comfortably.
        #[allow(clippy::cast_possible_truncation)]
        let (n32, c0, c1) = (n as u32, (2 * n) as u32, (2 * n + 1) as u32);
        let mut triangles = Vec::with_capacity(4 * n);
        for k in 0..n32 {
            let k1 = (k + 1) % n32;
            // Side quad, outward.
            triangles.push([k, k1, n32 + k1]);
            triangles.push([k, n32 + k1, n32 + k]);
            // Bottom cap (facing -axis) and top cap (facing +axis).
            triangles.push([c0, k1, k]);
            triangles.push([c1, n32 + k, n32 + k1]);
        }
        Self::assemble(positions, triangles)
    }

    /// An axis-aligned box mesh (12 triangles, outward-facing), handy for
    /// fixtures, tests and placeholder geometry.
    #[must_use]
    pub fn cuboid(min: Vec3, max: Vec3) -> Self {
        let aabb = Aabb {
            min: min.min(max),
            max: min.max(max),
        };
        let c = aabb.corners();
        // Faces as corner quads (CCW seen from outside), split into triangles.
        let quads: [[u32; 4]; 6] = [
            [0, 2, 3, 1], // -z
            [4, 5, 7, 6], // +z
            [0, 1, 5, 4], // -y
            [2, 6, 7, 3], // +y
            [0, 4, 6, 2], // -x
            [1, 3, 7, 5], // +x
        ];
        let mut triangles = Vec::with_capacity(12);
        for [a, b, cc, d] in quads {
            triangles.push([a, b, cc]);
            triangles.push([a, cc, d]);
        }
        Self::assemble(c.to_vec(), triangles)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// Signed volume by the divergence theorem: positive iff the winding
    /// is consistently outward (CCW seen from outside).
    fn signed_volume(m: &Mesh) -> f64 {
        (0..m.triangle_count())
            .filter_map(|i| m.triangle(i))
            .map(|[a, b, c]| f64::from(a.dot(b.cross(c))) / 6.0)
            .sum()
    }

    #[test]
    fn capped_cylinder_is_a_closed_outward_solid() {
        let m = Mesh::capped_cylinder(Vec3::ZERO, Vec3::new(0.0, 0.0, 10.0), 5.0, 5.0, 16);
        assert_eq!(m.positions().len(), 2 * 16 + 2);
        assert_eq!(m.triangle_count(), 4 * 16);
        // Invariants hold (indices in range, all coordinates finite).
        Mesh::new(m.positions().to_vec(), m.triangles().to_vec()).unwrap();
        // Bounds match the analytic cylinder.
        let b = m.bounds().unwrap();
        assert!((b.min - Vec3::new(-5.0, -5.0, 0.0)).length() < 1e-4);
        assert!((b.max - Vec3::new(5.0, 5.0, 10.0)).length() < 1e-4);
        // Watertight: every edge is shared by exactly two triangles.
        let mut counts = std::collections::HashMap::new();
        for t in m.triangles() {
            for (p, q) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *counts.entry([p.min(q), p.max(q)]).or_insert(0_u32) += 1;
            }
        }
        assert!(counts.values().all(|&c| c == 2));
        // Outward winding: the tessellated prism volume for n=16, r=5,
        // h=10 is n/2 * r^2 * sin(2*pi/n) * h = 765.37.
        let v = signed_volume(&m);
        assert!((v - 765.37).abs() < 0.5, "signed volume {v}");
    }

    #[test]
    fn capped_cylinder_tapers_tilts_and_survives_degenerate_input() {
        // A tilted frustum keeps both rims inside the expected bounds.
        let m = Mesh::capped_cylinder(
            Vec3::new(1.0, 2.0, 3.0),
            Vec3::new(11.0, 2.0, 9.0),
            4.0,
            2.0,
            24,
        );
        let b = m.bounds().unwrap();
        assert!(b.min.x < 1.0 && b.max.x > 11.0);
        assert!(signed_volume(&m) > 0.0);
        // Degenerate input is sanitized, never a panic or a broken mesh.
        let d = Mesh::capped_cylinder(
            Vec3::new(f32::NAN, 0.0, 0.0),
            Vec3::ZERO,
            f32::INFINITY,
            -3.0,
            1,
        );
        Mesh::new(d.positions().to_vec(), d.triangles().to_vec()).unwrap();
        assert_eq!(d.positions().len(), 2 * 3 + 2);
    }

    #[test]
    fn new_rejects_out_of_range_and_non_finite() {
        let err = Mesh::new(vec![Vec3::ZERO, Vec3::X], vec![[0, 1, 2]]).unwrap_err();
        assert_eq!(
            err,
            MeshError::IndexOutOfRange {
                triangle: 0,
                index: 2,
                vertex_count: 2
            }
        );
        let err = Mesh::new(vec![Vec3::new(f32::NAN, 0.0, 0.0)], vec![]).unwrap_err();
        assert_eq!(err, MeshError::NonFiniteVertex { vertex: 0 });
    }

    #[test]
    fn cuboid_has_outward_normals_and_18_edges() {
        let m = Mesh::cuboid(Vec3::ZERO, Vec3::new(10.0, 20.0, 30.0));
        assert_eq!(m.triangle_count(), 12);
        let center = Vec3::new(5.0, 10.0, 15.0);
        for (i, n) in m.face_normals().iter().enumerate() {
            let [a, _, _] = m.triangle(i).unwrap();
            assert!(
                n.dot(a - center) > 0.0,
                "triangle {i} normal {n} points inward"
            );
        }
        // 12 box edges + 6 face diagonals.
        assert_eq!(m.unique_edges().len(), 18);
        let b = m.bounds().unwrap();
        assert_eq!(b.min, Vec3::ZERO);
        assert_eq!(b.max, Vec3::new(10.0, 20.0, 30.0));
    }

    #[test]
    fn vertex_normals_are_unit_or_zero() {
        let m = Mesh::cuboid(Vec3::splat(-1.0), Vec3::splat(1.0));
        for n in m.vertex_normals() {
            assert!((n.length() - 1.0).abs() < 1e-5, "{n}");
            // Corner normals of a centred cube point along the diagonal octant.
            assert!(n.x.abs() > 0.1 && n.y.abs() > 0.1 && n.z.abs() > 0.1);
        }
    }

    #[test]
    fn degenerate_triangles_have_zero_normals_and_no_self_edges() {
        let m = Mesh::new(vec![Vec3::ZERO, Vec3::X], vec![[0, 0, 1]]).unwrap();
        assert_eq!(m.face_normals(), vec![Vec3::ZERO]);
        assert_eq!(m.unique_edges(), vec![[0, 1]]);
    }

    #[test]
    fn append_transformed_offsets_indices_and_moves_vertices() {
        let mut a = Mesh::cuboid(Vec3::ZERO, Vec3::ONE);
        let b = Mesh::cuboid(Vec3::ZERO, Vec3::ONE);
        a.append_transformed(&b, glam::Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0)))
            .unwrap();
        assert_eq!(a.triangle_count(), 24);
        assert_eq!(a.positions().len(), 16);
        assert_eq!(a.triangles()[12], [8, 10, 11]);
        assert_eq!(a.bounds().unwrap().max, Vec3::new(6.0, 1.0, 1.0));
    }

    #[test]
    fn outline_is_validated_drawn_and_kept_through_append() {
        let quad = Mesh::new(
            vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y],
            vec![[0, 1, 2], [0, 2, 3]],
        )
        .unwrap();
        // Without an outline every triangle edge is drawn, diagonal included.
        assert_eq!(quad.display_edges().len(), 5);
        let err = quad.clone().with_outline(vec![[0, 9]]).unwrap_err();
        assert_eq!(
            err,
            MeshError::OutlineIndexOutOfRange {
                edge: 0,
                index: 9,
                vertex_count: 4
            }
        );
        let outlined = quad
            .with_outline(vec![[0, 1], [1, 2], [2, 3], [3, 0]])
            .unwrap();
        assert_eq!(outlined.display_edges().len(), 4);
        // Appended into an empty mesh (as importers do), the outline stays.
        let mut m = Mesh::default();
        m.append_transformed(&outlined, glam::Mat4::IDENTITY)
            .unwrap();
        assert_eq!(m.outline().unwrap(), outlined.outline().unwrap());
        // A plain mesh appended after it contributes its triangle edges.
        m.append_transformed(&Mesh::cuboid(Vec3::ZERO, Vec3::ONE), glam::Mat4::IDENTITY)
            .unwrap();
        assert_eq!(m.display_edges().len(), 4 + 18);
        assert!(m.display_edges().iter().all(|e| e[0] < 12 && e[1] < 12));
    }

    #[test]
    fn mesh_equality_ignores_the_bvh_cache() {
        let built = Mesh::cuboid(Vec3::ZERO, Vec3::new(10.0, 20.0, 30.0));
        let tree = built.bvh();
        assert!(tree.node_count() > 0);
        let plain = Mesh::new(built.positions().to_vec(), built.triangles().to_vec()).unwrap();
        assert!(built.bvh_if_built().is_some());
        assert!(plain.bvh_if_built().is_none());
        assert_eq!(built, plain);
        assert_eq!(plain, built);
        assert_eq!(format!("{built:?}"), format!("{plain:?}"));
        assert!(!format!("{built:?}").contains("bvh"));
        // A clone shares the built tree instead of building another.
        let clone = built.clone();
        let shared = clone.bvh_if_built().unwrap();
        assert!(Arc::ptr_eq(shared, &tree));
        assert!(Arc::ptr_eq(&built.bvh(), &tree));
        // Different geometry still compares unequal.
        assert_ne!(built, Mesh::cuboid(Vec3::ZERO, Vec3::ONE));
    }

    #[test]
    fn append_transformed_resets_the_bvh() {
        let mut m = Mesh::cuboid(Vec3::ZERO, Vec3::ONE);
        let before = m.bvh();
        let mut found = Vec::new();
        before.query_aabb([4.5, 0.0, 0.0], [6.5, 1.0, 1.0], &mut found);
        assert!(found.is_empty());
        m.append_transformed(
            &Mesh::cuboid(Vec3::ZERO, Vec3::ONE),
            glam::Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0)),
        )
        .unwrap();
        assert!(m.bvh_if_built().is_none(), "the old tree survived");
        let after = m.bvh();
        assert!(!Arc::ptr_eq(&before, &after));
        after.query_aabb([4.5, 0.0, 0.0], [6.5, 1.0, 1.0], &mut found);
        found.sort_unstable();
        assert_eq!(found, (12..24).collect::<Vec<u32>>());
        // A failed append leaves the mesh, and so its tree, as it was.
        let bad = glam::Mat4::from_translation(Vec3::new(f32::NAN, 0.0, 0.0));
        assert!(
            m.append_transformed(&Mesh::cuboid(Vec3::ZERO, Vec3::ONE), bad)
                .is_err()
        );
        assert!(Arc::ptr_eq(m.bvh_if_built().unwrap(), &after));
        // An empty mesh has an empty tree.
        assert_eq!(Mesh::default().bvh().node_count(), 0);
    }

    fn full_scan(m: &Mesh) -> Option<Aabb> {
        Aabb::from_points(m.positions().iter().copied())
    }

    #[test]
    fn bounds_are_cached_and_equal_a_full_scan() {
        let quad = Mesh::new(
            vec![
                Vec3::new(-3.0, 0.5, 2.0),
                Vec3::new(4.0, -1.0, 0.0),
                Vec3::new(1.0, 7.0, -2.5),
                Vec3::Y,
            ],
            vec![[0, 1, 2], [0, 2, 3]],
        )
        .unwrap();
        let outlined = quad.clone().with_outline(vec![[0, 1], [1, 2]]).unwrap();
        let scaled = quad.scaled(glam::DVec3::new(2.0, 0.5, 3.0)).unwrap();
        let cyl = Mesh::capped_cylinder(Vec3::ONE, Vec3::new(5.0, -4.0, 9.0), 3.0, 1.5, 20);
        let cube = Mesh::cuboid(Vec3::new(4.0, 5.0, 6.0), Vec3::new(-1.0, -2.0, -3.0));
        let mut merged = Mesh::default();
        merged
            .append_transformed(&cyl, glam::Mat4::from_rotation_z(0.7))
            .unwrap();
        merged
            .append_transformed(
                &cube,
                glam::Mat4::from_translation(Vec3::new(-40.0, 10.0, 3.0)),
            )
            .unwrap();
        // Appending an empty mesh keeps the bounds.
        merged
            .append_transformed(&Mesh::default(), glam::Mat4::IDENTITY)
            .unwrap();
        for (name, m) in [
            ("new", &quad),
            ("with_outline", &outlined),
            ("scaled", &scaled),
            ("capped_cylinder", &cyl),
            ("cuboid", &cube),
            ("append_transformed", &merged),
        ] {
            assert!(m.bounds().is_some(), "{name}");
            assert_eq!(m.bounds(), full_scan(m), "{name}");
        }
        assert_eq!(Mesh::default().bounds(), None);
        assert_eq!(Mesh::new(Vec::new(), Vec::new()).unwrap().bounds(), None);
        // The bounds are stored, not rescanned: a mesh with vertices but
        // no triangles still reports them.
        let lone = Mesh::new(vec![Vec3::new(1.0, 2.0, 3.0)], Vec::new()).unwrap();
        assert_eq!(lone.bounds().unwrap().min, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(merged.bounds().unwrap().min.x, -41.0);
    }

    /// The edge extraction before the sort-based one, kept as the oracle.
    fn hashset_edges(m: &Mesh) -> Vec<[u32; 2]> {
        let mut seen = std::collections::HashSet::new();
        for &[a, b, c] in m.triangles() {
            for (p, q) in [(a, b), (b, c), (c, a)] {
                if p != q {
                    seen.insert([p.min(q), p.max(q)]);
                }
            }
        }
        let mut edges: Vec<[u32; 2]> = seen.into_iter().collect();
        edges.sort_unstable();
        edges
    }

    proptest::proptest! {
        #![proptest_config(proptest::prelude::ProptestConfig {
            failure_persistence: None,
            ..proptest::prelude::ProptestConfig::default()
        })]

        #[test]
        fn unique_edges_match_the_hashset_reference(
            thousands in 1_u32..80,
            raw in proptest::collection::vec(
                (0_u32..u32::MAX, 0_u32..u32::MAX, 0_u32..u32::MAX), 0..300),
            degenerate in proptest::collection::vec(0_u32..u32::MAX, 0..40),
        ) {
            // Up to 79 000 vertices, so indices above 2^16 occur and the
            // packed keys use more than their low bits.
            let count = thousands as usize * 1000;
            let positions: Vec<Vec3> = (0..count)
                .map(|i| {
                    #[allow(clippy::cast_precision_loss)]
                    let x = i as f32;
                    Vec3::new(x, 0.0, 0.0)
                })
                .collect();
            let n = u32::try_from(count).unwrap();
            let mut triangles: Vec<[u32; 3]> =
                raw.iter().map(|&(a, b, c)| [a % n, b % n, c % n]).collect();
            // Degenerate triangles: two or three equal corners.
            for &d in &degenerate {
                let d = d % n;
                triangles.push([d, d, (d + 1) % n]);
                triangles.push([d, d, d]);
            }
            let m = Mesh::new(positions, triangles).unwrap();
            let edges = m.unique_edges();
            proptest::prop_assert_eq!(&edges, &hashset_edges(&m));
            proptest::prop_assert_eq!(&m.display_edges()[..], &edges[..]);
        }
    }

    #[test]
    fn clones_share_caches_and_compare_by_geometry() {
        let m = Mesh::capped_cylinder(Vec3::ZERO, Vec3::new(0.0, 0.0, 10.0), 4.0, 4.0, 12);
        let unbuilt = m.clone();
        let edges = m.display_edges();
        let tree = m.bvh();
        // A clone taken after the build shares both caches.
        let clone = m.clone();
        assert!(Arc::ptr_eq(&clone.display_edges(), &edges));
        assert!(Arc::ptr_eq(&clone.bvh(), &tree));
        // A copy taken before the build has its own (empty) caches and
        // still compares equal, both ways, and prints the same.
        assert!(unbuilt.bvh_if_built().is_none());
        assert_eq!(unbuilt, m);
        assert_eq!(m, unbuilt);
        assert_eq!(format!("{unbuilt:?}"), format!("{m:?}"));
        assert!(!format!("{m:?}").contains("edges"));
        assert_eq!(&unbuilt.display_edges()[..], &edges[..]);
        assert!(!Arc::ptr_eq(&unbuilt.display_edges(), &edges));
        // A scaled copy shares the edges (same vertex pairs), not the tree.
        let scaled = m.scaled(glam::DVec3::splat(2.0)).unwrap();
        assert!(Arc::ptr_eq(&scaled.display_edges(), &edges));
        assert!(scaled.bvh_if_built().is_none());
        // prewarm builds both caches.
        let fresh = Mesh::cuboid(Vec3::ZERO, Vec3::ONE);
        assert!(fresh.display_edges_if_built().is_none());
        fresh.prewarm();
        assert!(fresh.bvh_if_built().is_some());
        assert!(Arc::ptr_eq(
            fresh.display_edges_if_built().unwrap(),
            &fresh.display_edges()
        ));
        // A clone taken right after shares edges that prewarm built.
        let copy = fresh.clone();
        assert!(Arc::ptr_eq(&copy.display_edges(), &fresh.display_edges()));
        // Every call hands out the one cached list, under either name:
        // nothing is copied.
        assert!(Arc::ptr_eq(&fresh.display_edges(), &fresh.display_edges()));
        assert!(Arc::ptr_eq(
            &fresh.display_edges(),
            &fresh.display_edges_shared()
        ));
    }

    #[test]
    fn append_transformed_resets_the_caches() {
        let mut m = Mesh::cuboid(Vec3::ZERO, Vec3::ONE);
        let edges = m.display_edges();
        assert_eq!(edges.len(), 18);
        let _ = m.bvh();
        m.append_transformed(
            &Mesh::cuboid(Vec3::ZERO, Vec3::ONE),
            glam::Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0)),
        )
        .unwrap();
        assert!(m.bvh_if_built().is_none());
        let after = m.display_edges();
        assert!(!Arc::ptr_eq(&after, &edges));
        assert_eq!(after.len(), 36);
        assert_eq!(&after[..], &m.unique_edges()[..]);
        assert_eq!(m.bounds(), full_scan(&m));
        assert_eq!(m.bounds().unwrap().max, Vec3::new(6.0, 1.0, 1.0));
        // Attaching an outline replaces the cached triangle edges.
        let outlined = m.with_outline(vec![[0, 1], [2, 3]]).unwrap();
        assert_eq!(&outlined.display_edges()[..], &[[0, 1], [2, 3]]);
    }

    #[test]
    fn aabb_helpers() {
        let a = Aabb::from_points([Vec3::ZERO, Vec3::new(2.0, 4.0, 4.0)]).unwrap();
        assert_eq!(a.center(), Vec3::new(1.0, 2.0, 2.0));
        assert_eq!(a.bounding_radius(), 3.0);
        assert!(Aabb::from_points([]).is_none());
        let u = a.union(Aabb {
            min: Vec3::splat(-1.0),
            max: Vec3::ZERO,
        });
        assert_eq!(u.min, Vec3::splat(-1.0));
        assert_eq!(u.corners()[7], Vec3::new(2.0, 4.0, 4.0));
    }

    #[test]
    fn a_scaled_mesh_keeps_its_triangles_outline_and_winding() {
        let m = Mesh::cuboid(Vec3::ZERO, Vec3::new(10.0, 20.0, 30.0))
            .with_outline(vec![[0, 1]])
            .unwrap();
        let s = m.scaled(glam::DVec3::new(2.0, 0.5, 1.0)).unwrap();
        let b = s.bounds().unwrap();
        assert_eq!(b.max, Vec3::new(20.0, 10.0, 30.0));
        assert_eq!(s.triangles(), m.triangles());
        assert_eq!(s.outline(), m.outline());
        assert!((signed_volume(&s) - 2.0 * 0.5 * signed_volume(&m)).abs() < 1e-3);
        // A mirror or a zero is refused.
        assert!(m.scaled(glam::DVec3::new(-1.0, 1.0, 1.0)).is_err());
        assert!(m.scaled(glam::DVec3::new(0.0, 1.0, 1.0)).is_err());
        assert!(m.scaled(glam::DVec3::new(f64::NAN, 1.0, 1.0)).is_err());
    }

    #[test]
    fn a_circle_stays_a_circle_under_uniform_or_in_plane_scaling_only() {
        use glam::DVec3;
        let hole = CircleFeature {
            centre: DVec3::new(10.0, 20.0, 5.0),
            axis: DVec3::Z,
            radius: 15.0,
            sweep: std::f64::consts::TAU,
        };
        let inch = hole.scaled(DVec3::splat(25.4)).unwrap();
        assert_eq!(inch.centre, DVec3::new(254.0, 508.0, 127.0));
        assert_eq!(inch.radius, 15.0 * 25.4);
        // Thicker plate: the hole's plane (XY) scales alike — still round.
        let thick = hole.scaled(DVec3::new(1.0, 1.0, 3.0)).unwrap();
        assert_eq!((thick.centre.z, thick.radius), (15.0, 15.0));
        // Stretched along X: an ellipse.
        assert!(hole.scaled(DVec3::new(2.0, 1.0, 1.0)).is_none());
        // A tilted axis survives only a uniform scale.
        let tilted = CircleFeature {
            axis: DVec3::new(1.0, 0.0, 1.0).normalize(),
            ..hole
        };
        assert!(tilted.scaled(DVec3::new(1.0, 1.0, 3.0)).is_none());
        assert!(tilted.scaled(DVec3::splat(2.0)).is_some());
    }
}
