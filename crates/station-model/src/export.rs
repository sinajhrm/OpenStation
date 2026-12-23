//! Writing meshes out for other programs: binary STL and Wavefront OBJ,
//! in millimetres, each part placed where it stands in the station.
//!
//! Binary STL: an 80-byte header, the triangle count (`u32`), then per
//! triangle its normal, its three corners (`f32` × 3 each) and a `u16`
//! attribute, all little-endian. OBJ: one `o` object per part, `v` lines,
//! then 1-based `f` lines. Exact CAD (B-rep) is not written: these are the
//! tessellated meshes the station shows.

use crate::mesh::Mesh;
use crate::scene::Pose;
use glam::Vec3;

/// A part to write: its name, its mesh and where it stands (world, mm).
#[derive(Debug, Clone, Copy)]
pub struct Placed<'a> {
    /// The part's name (OBJ object name).
    pub name: &'a str,
    /// Its mesh (mesh frame).
    pub mesh: &'a Mesh,
    /// The mesh frame in the world.
    pub pose: Pose,
}

fn world(p: &Placed<'_>, v: Vec3) -> Vec3 {
    p.pose.transform_point(v.as_dvec3()).as_vec3()
}

/// Every triangle of the parts in world coordinates.
fn triangles<'a>(parts: &'a [Placed<'a>]) -> impl Iterator<Item = [Vec3; 3]> + 'a {
    parts.iter().flat_map(|p| {
        let pos = p.mesh.positions();
        p.mesh.triangles().iter().filter_map(move |t| {
            let corner = |i: u32| pos.get(i as usize).map(|v| world(p, *v));
            Some([corner(t[0])?, corner(t[1])?, corner(t[2])?])
        })
    })
}

/// The parts as a binary STL file.
#[must_use]
pub fn stl_bytes(parts: &[Placed<'_>]) -> Vec<u8> {
    let tris: Vec<[Vec3; 3]> = triangles(parts).collect();
    let mut out = Vec::with_capacity(84 + 50 * tris.len());
    let mut header = [0u8; 80];
    let label = b"OpenStation export (mm)";
    header[..label.len()].copy_from_slice(label);
    out.extend_from_slice(&header);
    let count = u32::try_from(tris.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&count.to_le_bytes());
    for t in tris.iter().take(count as usize) {
        let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
        for v in [n, t[0], t[1], t[2]] {
            for c in v.to_array() {
                out.extend_from_slice(&c.to_le_bytes());
            }
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out
}

/// The parts as a Wavefront OBJ text, one object per part.
#[must_use]
pub fn obj_text(parts: &[Placed<'_>]) -> String {
    let mut out = String::from("# OpenStation export (mm)\n");
    let mut base = 1usize;
    for p in parts {
        let name: String = p
            .name
            .chars()
            .map(|c| if c.is_whitespace() { '_' } else { c })
            .collect();
        out.push_str(&format!("o {name}\n"));
        for v in p.mesh.positions() {
            let w = world(p, *v);
            out.push_str(&format!("v {} {} {}\n", w.x, w.y, w.z));
        }
        for t in p.mesh.triangles() {
            out.push_str(&format!(
                "f {} {} {}\n",
                base + t[0] as usize,
                base + t[1] as usize,
                base + t[2] as usize
            ));
        }
        base += p.mesh.positions().len();
    }
    out
}

/// The parts' total triangle count.
#[must_use]
pub fn triangle_total(parts: &[Placed<'_>]) -> usize {
    parts.iter().map(|p| p.mesh.triangle_count()).sum()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::import::{Format, ImportOptions, import_bytes};
    use glam::DVec3;

    fn cube() -> Mesh {
        crate::shapes::ShapeSpec::Box {
            size: DVec3::new(100.0, 50.0, 20.0),
        }
        .build()
        .unwrap()
        .mesh
    }

    #[test]
    fn stl_and_obj_carry_every_triangle_where_the_part_stands() {
        let mesh = cube();
        let placed = [Placed {
            name: "Plate one",
            mesh: &mesh,
            pose: Pose::from_translation(DVec3::new(1000.0, 0.0, 700.0)),
        }];
        let n = mesh.triangle_count();
        let stl = stl_bytes(&placed);
        assert_eq!(stl.len(), 84 + 50 * n);
        assert_eq!(
            u32::from_le_bytes(stl[80..84].try_into().unwrap()) as usize,
            n
        );
        let obj = obj_text(&placed);
        assert!(obj.contains("o Plate_one\n"));
        // Both read back with the station's own importer, the same size,
        // placed (the importer keeps the file's coordinates).
        let local = mesh.bounds().unwrap();
        for (bytes, format) in [(stl, Format::Stl), (obj.into_bytes(), Format::Obj)] {
            let back =
                import_bytes(format, &bytes, None, ImportOptions::defaults_for(format)).unwrap();
            assert_eq!(back.mesh.triangle_count(), n, "{format:?}");
            let b = back.mesh.bounds().unwrap();
            assert!((b.min.x - (local.min.x + 1000.0)).abs() < 1e-3, "{b:?}");
            assert!((b.max.z - (local.max.z + 700.0)).abs() < 1e-3, "{b:?}");
        }
        assert_eq!(triangle_total(&placed), n);
    }
}
