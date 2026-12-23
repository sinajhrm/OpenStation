//! Basic solids made in OpenStation (Geometry ▸ Create): a box, a
//! cylinder, a cone and a sphere, built like an exact-CAD import — a
//! watertight mesh whose vertices are shared along the solid's real edges,
//! an outline holding only those edges, and the exact circles of round
//! edges — so snapping, hole checks and paths from edges treat them like a
//! STEP part.
//!
//! Frames: a box has its minimum corner at the origin and extends along
//! +X, +Y, +Z (like the demo plate); a cylinder or cone stands on the XY
//! plane, its axis along +Z through the origin; a sphere is centred on the
//! origin. Sizes are millimetres.

use crate::mesh::{Aabb, CircleFeature, Mesh, MeshError};
use glam::{DVec3, Vec3};
use std::f64::consts::{PI, TAU};

/// Chord error of round edges, mm (as the STEP tessellation).
const CHORD_TOL_MM: f64 = 0.05;
/// Fewest and most segments around a round edge.
const MIN_SEGMENTS: usize = 36;
const MAX_SEGMENTS: usize = 180;
/// Smallest size accepted, mm.
pub const MIN_SIZE_MM: f64 = 0.01;

/// What [`Shape`]s can be made.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShapeSpec {
    /// A box of this size (X, Y, Z), its minimum corner at the origin.
    Box {
        /// Edge lengths along X, Y and Z.
        size: DVec3,
    },
    /// A cylinder standing on the XY plane, axis +Z.
    Cylinder {
        /// Radius.
        radius: f64,
        /// Height along +Z.
        height: f64,
    },
    /// A cone (or frustum) standing on the XY plane, axis +Z.
    Cone {
        /// Radius at the bottom (z = 0).
        bottom_radius: f64,
        /// Radius at the top (0 for a point).
        top_radius: f64,
        /// Height along +Z.
        height: f64,
    },
    /// A sphere centred on the origin.
    Sphere {
        /// Radius.
        radius: f64,
    },
}

/// Why a shape could not be made.
#[derive(Debug, Clone, PartialEq)]
pub enum ShapeError {
    /// A size is not a finite number of at least [`MIN_SIZE_MM`].
    BadSize(&'static str),
    /// The mesh could not be built.
    Mesh(MeshError),
}

impl std::fmt::Display for ShapeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadSize(what) => write!(
                f,
                "the {what} must be a number of at least {MIN_SIZE_MM} mm"
            ),
            Self::Mesh(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ShapeError {}

/// A made solid: its mesh (with outline) and exact circles, mesh frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    /// The watertight mesh; its outline holds the solid's real edges.
    pub mesh: Mesh,
    /// Exact round edges.
    pub circles: Vec<CircleFeature>,
}

impl ShapeSpec {
    /// A short name for new objects ("Box", "Cylinder", …).
    #[must_use]
    pub fn base_name(&self) -> &'static str {
        match self {
            Self::Box { .. } => "Box",
            Self::Cylinder { .. } => "Cylinder",
            Self::Cone { .. } => "Cone",
            Self::Sphere { .. } => "Sphere",
        }
    }

    /// Build the solid.
    ///
    /// # Errors
    /// [`ShapeError::BadSize`] for a size that is not finite or too small.
    pub fn build(&self) -> Result<Shape, ShapeError> {
        match *self {
            Self::Box { size } => {
                check(size.x, "length (X)")?;
                check(size.y, "width (Y)")?;
                check(size.z, "height (Z)")?;
                box_shape(size)
            }
            Self::Cylinder { radius, height } => {
                check(radius, "radius")?;
                check(height, "height")?;
                revolved(&[(radius, 0.0), (radius, height)])
            }
            Self::Cone {
                bottom_radius,
                top_radius,
                height,
            } => {
                check(bottom_radius, "bottom radius")?;
                check(height, "height")?;
                if !(top_radius.is_finite() && top_radius >= 0.0) {
                    return Err(ShapeError::BadSize("top radius"));
                }
                if top_radius < MIN_SIZE_MM {
                    revolved(&[(bottom_radius, 0.0), (0.0, height)])
                } else {
                    revolved(&[(bottom_radius, 0.0), (top_radius, height)])
                }
            }
            Self::Sphere { radius } => {
                check(radius, "radius")?;
                sphere(radius)
            }
        }
    }
}

fn check(v: f64, what: &'static str) -> Result<(), ShapeError> {
    if v.is_finite() && v >= MIN_SIZE_MM {
        Ok(())
    } else {
        Err(ShapeError::BadSize(what))
    }
}

/// Segments around a round edge of radius `r`: chord error within
/// [`CHORD_TOL_MM`], between the limits.
fn segments_for(r: f64) -> usize {
    if r <= CHORD_TOL_MM {
        return MIN_SEGMENTS;
    }
    let step = 2.0 * (1.0 - CHORD_TOL_MM / r).acos();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = (TAU / step).ceil() as usize;
    n.clamp(MIN_SEGMENTS, MAX_SEGMENTS)
}

fn v3(p: DVec3) -> Vec3 {
    p.as_vec3()
}

fn box_shape(size: DVec3) -> Result<Shape, ShapeError> {
    let mesh = Mesh::cuboid(Vec3::ZERO, v3(size));
    let outline: Vec<[u32; 2]> = Aabb::EDGES
        .iter()
        .map(|[a, b]| {
            #[allow(clippy::cast_possible_truncation)]
            [*a as u32, *b as u32]
        })
        .collect();
    let mesh = mesh.with_outline(outline).map_err(ShapeError::Mesh)?;
    Ok(Shape {
        mesh,
        circles: Vec::new(),
    })
}

/// A solid of revolution about +Z from a profile of (radius, z) points,
/// bottom to top; a radius of 0 is a point on the axis (a cone's apex).
/// Flat caps close the ends whose radius is not 0.
fn revolved(profile: &[(f64, f64)]) -> Result<Shape, ShapeError> {
    let r_max = profile.iter().map(|p| p.0).fold(0.0_f64, f64::max);
    let n = segments_for(r_max);
    let mut positions: Vec<Vec3> = Vec::new();
    // Ring start index per profile point (a point on the axis is one
    // vertex).
    let mut rings: Vec<(usize, bool)> = Vec::new();
    for &(r, z) in profile {
        let start = positions.len();
        if r <= 0.0 {
            positions.push(v3(DVec3::new(0.0, 0.0, z)));
            rings.push((start, true));
        } else {
            for k in 0..n {
                #[allow(clippy::cast_precision_loss)]
                let a = TAU * k as f64 / n as f64;
                positions.push(v3(DVec3::new(r * a.cos(), r * a.sin(), z)));
            }
            rings.push((start, false));
        }
    }
    let idx = |i: usize| -> u32 {
        #[allow(clippy::cast_possible_truncation)]
        let v = i as u32;
        v
    };
    let mut triangles: Vec<[u32; 3]> = Vec::new();
    for w in rings.windows(2) {
        let [(a0, a_pt), (b0, b_pt)] = [w[0], w[1]];
        for k in 0..n {
            let k1 = (k + 1) % n;
            match (a_pt, b_pt) {
                (false, false) => {
                    triangles.push([idx(a0 + k), idx(a0 + k1), idx(b0 + k1)]);
                    triangles.push([idx(a0 + k), idx(b0 + k1), idx(b0 + k)]);
                }
                (false, true) => triangles.push([idx(a0 + k), idx(a0 + k1), idx(b0)]),
                (true, false) => triangles.push([idx(a0), idx(b0 + k1), idx(b0 + k)]),
                (true, true) => {}
            }
        }
    }
    let mut outline = Vec::new();
    let mut circles = Vec::new();
    // Caps on the first and last rings (not at a point).
    let caps = [
        (rings.first().copied(), profile.first().copied(), true),
        (rings.last().copied(), profile.last().copied(), false),
    ];
    for (ring, prof, bottom) in caps {
        let (Some((start, is_point)), Some((r, z))) = (ring, prof) else {
            continue;
        };
        if is_point {
            continue;
        }
        let centre = positions.len();
        positions.push(v3(DVec3::new(0.0, 0.0, z)));
        for k in 0..n {
            let k1 = (k + 1) % n;
            if bottom {
                triangles.push([idx(centre), idx(start + k1), idx(start + k)]);
            } else {
                triangles.push([idx(centre), idx(start + k), idx(start + k1)]);
            }
            outline.push([idx(start + k), idx(start + k1)]);
        }
        circles.push(CircleFeature {
            centre: DVec3::new(0.0, 0.0, z),
            axis: DVec3::Z,
            radius: r,
            sweep: TAU,
        });
    }
    let mesh = Mesh::new(positions, triangles)
        .and_then(|m| m.with_outline(outline))
        .map_err(ShapeError::Mesh)?;
    Ok(Shape { mesh, circles })
}

fn sphere(radius: f64) -> Result<Shape, ShapeError> {
    let n = segments_for(radius);
    let rings = (n / 2).max(8);
    let mut positions = vec![v3(DVec3::new(0.0, 0.0, -radius))];
    for i in 1..rings {
        #[allow(clippy::cast_precision_loss)]
        let polar = PI * i as f64 / rings as f64;
        let (z, r) = (-radius * polar.cos(), radius * polar.sin());
        for k in 0..n {
            #[allow(clippy::cast_precision_loss)]
            let a = TAU * k as f64 / n as f64;
            positions.push(v3(DVec3::new(r * a.cos(), r * a.sin(), z)));
        }
    }
    let top = positions.len();
    positions.push(v3(DVec3::new(0.0, 0.0, radius)));
    #[allow(clippy::cast_possible_truncation)]
    let idx = |i: usize| i as u32;
    let ring = |i: usize, k: usize| 1 + (i - 1) * n + (k % n);
    let mut triangles = Vec::new();
    for k in 0..n {
        triangles.push([idx(0), idx(ring(1, k + 1)), idx(ring(1, k))]);
        triangles.push([
            idx(top),
            idx(ring(rings - 1, k)),
            idx(ring(rings - 1, k + 1)),
        ]);
    }
    for i in 1..rings - 1 {
        for k in 0..n {
            triangles.push([
                idx(ring(i, k)),
                idx(ring(i, k + 1)),
                idx(ring(i + 1, k + 1)),
            ]);
            triangles.push([
                idx(ring(i, k)),
                idx(ring(i + 1, k + 1)),
                idx(ring(i + 1, k)),
            ]);
        }
    }
    // A sphere has no edges: an empty outline keeps the edge display
    // modes from drawing its triangulation.
    let mesh = Mesh::new(positions, triangles)
        .and_then(|m| m.with_outline(Vec::new()))
        .map_err(ShapeError::Mesh)?;
    Ok(Shape {
        mesh,
        circles: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use std::collections::HashMap;

    /// Every undirected edge is used by exactly two triangles, once in
    /// each direction: closed and consistently wound.
    fn assert_watertight(mesh: &Mesh) {
        let mut uses: HashMap<(u32, u32), i32> = HashMap::new();
        for &[a, b, c] in mesh.triangles() {
            for (p, q) in [(a, b), (b, c), (c, a)] {
                *uses.entry((p, q)).or_default() += 1;
            }
        }
        for (&(p, q), &n) in &uses {
            assert_eq!(n, 1, "edge {p}-{q} used {n} times one way");
            assert_eq!(uses.get(&(q, p)), Some(&1), "edge {p}-{q} has no twin");
        }
    }

    /// Signed volume by the divergence theorem: positive when the
    /// triangles face outward.
    fn volume(mesh: &Mesh) -> f64 {
        (0..mesh.triangle_count())
            .map(|i| {
                let [a, b, c] = mesh.triangle(i).unwrap();
                a.as_dvec3().dot(b.as_dvec3().cross(c.as_dvec3())) / 6.0
            })
            .sum()
    }

    #[test]
    fn box_is_closed_outward_with_twelve_edges() {
        let s = ShapeSpec::Box {
            size: DVec3::new(300.0, 200.0, 10.0),
        }
        .build()
        .unwrap();
        assert_watertight(&s.mesh);
        assert!((volume(&s.mesh) - 600_000.0).abs() < 1.0);
        assert_eq!(s.mesh.outline().unwrap().len(), 12);
        assert!(s.circles.is_empty());
    }

    #[test]
    fn cylinder_has_two_exact_rims_on_shared_vertices() {
        let s = ShapeSpec::Cylinder {
            radius: 50.0,
            height: 100.0,
        }
        .build()
        .unwrap();
        assert_watertight(&s.mesh);
        let v = volume(&s.mesh);
        let exact = PI * 50.0 * 50.0 * 100.0;
        assert!(
            v > 0.0 && (v - exact).abs() / exact < 0.01,
            "{v} vs {exact}"
        );
        assert_eq!(s.circles.len(), 2);
        assert_eq!(s.circles[0].centre, DVec3::ZERO);
        assert_eq!(s.circles[1].centre, DVec3::new(0.0, 0.0, 100.0));
        assert!(s.circles.iter().all(|c| c.radius == 50.0 && c.sweep == TAU));
        // Every outline vertex lies on its rim within the f32 grid.
        for [a, _] in s.mesh.outline().unwrap() {
            let p = s.mesh.positions()[*a as usize].as_dvec3();
            assert!((p.truncate().length() - 50.0).abs() < 1e-4);
        }
    }

    #[test]
    fn cone_to_a_point_and_frustum_are_closed() {
        for top in [0.0, 20.0] {
            let s = ShapeSpec::Cone {
                bottom_radius: 40.0,
                top_radius: top,
                height: 60.0,
            }
            .build()
            .unwrap();
            assert_watertight(&s.mesh);
            assert!(volume(&s.mesh) > 0.0);
            assert_eq!(s.circles.len(), if top > 0.0 { 2 } else { 1 });
        }
    }

    #[test]
    fn sphere_is_closed_and_has_no_edges() {
        let s = ShapeSpec::Sphere { radius: 30.0 }.build().unwrap();
        assert_watertight(&s.mesh);
        let exact = 4.0 / 3.0 * PI * 27_000.0;
        let v = volume(&s.mesh);
        assert!((v - exact).abs() / exact < 0.02, "{v} vs {exact}");
        assert_eq!(s.mesh.outline().unwrap().len(), 0);
    }

    #[test]
    fn bad_sizes_are_refused_with_their_name() {
        let e = ShapeSpec::Cylinder {
            radius: 0.0,
            height: 10.0,
        }
        .build()
        .unwrap_err();
        assert_eq!(e, ShapeError::BadSize("radius"));
        assert!(e.to_string().contains("radius"));
        assert!(
            ShapeSpec::Box {
                size: DVec3::new(1.0, f64::NAN, 1.0)
            }
            .build()
            .is_err()
        );
        assert!(
            ShapeSpec::Cone {
                bottom_radius: 10.0,
                top_radius: -1.0,
                height: 5.0
            }
            .build()
            .is_err()
        );
    }
}
