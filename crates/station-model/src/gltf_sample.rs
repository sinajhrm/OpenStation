//! A generated test model: a torus as a binary glTF (`.glb`) of any size,
//! for the performance check (`perf.model`, `--perf-check`). Nothing large
//! is kept in the repository; the check writes the file when it runs.
//!
//! The torus in glTF units (metres, +Y up): major radius
//! [`MAJOR_RADIUS_M`], tube radius [`TUBE_RADIUS_M`], its axis along glTF
//! +Y, so after the import (millimetres, Z up) its ring lies in the station
//! XY plane: X and Y within ±500 mm, Z within ±100 mm.
//!
//! `n` quads around each way, each split into two triangles, give
//! `n²` vertices and `2n²` triangles (a closed torus: indices wrap, there
//! are no seam duplicates). With `n` a multiple of 4 vertices lie at the
//! ring angles 0, π/2, π and 3π/2, so the bounds are exactly R ± r and ±r.
//!
//! The file follows glTF 2.0 (<https://registry.khronos.org/glTF/specs/2.0/glTF-2.0.html>):
//! metres and +Y up (§3.4), `POSITION` with `min` and `max` (§3.7.2.1, also
//! required by the reader, `gltf-json` 1.4.1 `src/mesh.rs`), and an
//! unindexed primitive is legal (§3.7.2.1: without `indices` the attribute
//! count is the number of vertices). The enumerations are the reader's own
//! constants (`gltf-json` 1.4.1): FLOAT 5126 and UNSIGNED_INT 5125
//! (`src/accessor.rs`), ARRAY_BUFFER 34962 and ELEMENT_ARRAY_BUFFER 34963
//! (`src/buffer.rs`), TRIANGLES 4 (`src/mesh.rs`). The container is
//! written by the `gltf` crate's own GLB writer (`gltf::Glb::to_vec`,
//! `gltf` 1.4.1 `src/binary.rs`), which fills in the total length and pads
//! the chunks.
//!
//! The bytes depend only on `n` and `indexed`: the same call always gives
//! the same file.

use std::borrow::Cow;
use std::fmt;

/// The torus's major radius (centre of the tube to the axis), metres.
pub const MAJOR_RADIUS_M: f64 = 0.4;
/// The tube's radius, metres.
pub const TUBE_RADIUS_M: f64 = 0.1;
/// The fewest quads around each way a torus is made of.
pub const MIN_N: u32 = 3;

/// The GLB file header and the two chunk headers, bytes.
const GLB_HEADERS: u64 = 12 + 8 + 8;
/// Room kept for the JSON chunk when checking the size limit, bytes (the
/// JSON of this file is a few hundred bytes).
const JSON_ROOM: u64 = 4096;
/// glTF 2.0 enumerations (`gltf-json` 1.4.1 constants, see the module doc).
const FLOAT: u32 = 5126;
const UNSIGNED_INT: u32 = 5125;
const ARRAY_BUFFER: u32 = 34_962;
const ELEMENT_ARRAY_BUFFER: u32 = 34_963;
const TRIANGLES: u32 = 4;

/// Why a torus file could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SampleError {
    /// Fewer than [`MIN_N`] quads around.
    TooFew(u32),
    /// The file would be larger than a GLB can be (its length is 32-bit).
    TooLarge(u32),
    /// The GLB writer refused.
    Write(String),
}

impl fmt::Display for SampleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooFew(n) => write!(
                f,
                "a torus needs at least {MIN_N} quads around each way (got {n})"
            ),
            Self::TooLarge(n) => write!(
                f,
                "a torus of {n} x {n} quads does not fit in one .glb file (at most 4 GiB): \
                 ask for fewer triangles"
            ),
            Self::Write(m) => write!(f, "cannot write the .glb: {m}"),
        }
    }
}

impl std::error::Error for SampleError {}

/// Triangles and vertices of an `n` × `n` torus: `(2n², n²)`. `n²` always
/// fits in 64 bits; `2n²` does not above about 3.04·10⁹ and is then
/// `u64::MAX` (far past any file [`torus_glb`] writes).
#[must_use]
pub fn torus_counts(n: u32) -> (u64, u64) {
    let v = u64::from(n) * u64::from(n);
    (v.saturating_mul(2), v)
}

/// The `n` for at least `triangles` triangles: the smallest multiple of 4
/// (at least 4) with `2n² ≥ triangles` (708 for 1 000 000, 100 for
/// 20 000). A multiple of 4 keeps the bounds exact (module doc).
#[must_use]
pub fn torus_n_for(triangles: u64) -> u32 {
    let half = triangles.div_ceil(2);
    // A float guess, then exact integer steps either way.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a first guess, corrected exactly below"
    )]
    let mut s = (half as f64).sqrt() as u64;
    while s.saturating_mul(s) < half {
        s += 1;
    }
    while s > 0 && (s - 1).saturating_mul(s - 1) >= half {
        s -= 1;
    }
    let n = s.max(1).next_multiple_of(4);
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The file's size limit check: positions, indices and headers in 32 bits.
/// Every step is checked, so a size past 64 bits is refused as too large
/// too, before anything is allocated.
fn check_size(n: u32, indexed: bool) -> Result<(u64, u64), SampleError> {
    let v = u64::from(n) * u64::from(n);
    let sizes = (|| {
        let t = v.checked_mul(2)?;
        let vertices_in_file = if indexed { v } else { t.checked_mul(3)? };
        let positions = vertices_in_file.checked_mul(12)?;
        let indices = if indexed { t.checked_mul(3 * 4)? } else { 0 };
        let total = positions
            .checked_add(indices)?
            .checked_add(GLB_HEADERS + JSON_ROOM)?;
        Some((vertices_in_file, positions, indices, total))
    })();
    match sizes {
        Some((vertices_in_file, positions, indices, total))
            if total <= u64::from(u32::MAX) && vertices_in_file <= u64::from(u32::MAX) =>
        {
            Ok((positions, indices))
        }
        _ => Err(SampleError::TooLarge(n)),
    }
}

/// The torus's vertices, `i·n + j` for ring step `i` and tube step `j`,
/// computed in `f64` and stored as `f32`.
fn torus_vertices(n: u32) -> Vec<[f32; 3]> {
    let (r_major, r_tube) = (MAJOR_RADIUS_M, TUBE_RADIUS_M);
    let step = std::f64::consts::TAU / f64::from(n);
    let mut out = Vec::with_capacity(n as usize * n as usize);
    for i in 0..n {
        let (su, cu) = (step * f64::from(i)).sin_cos();
        for j in 0..n {
            let (sv, cv) = (step * f64::from(j)).sin_cos();
            let ring = r_major + r_tube * cv;
            #[allow(clippy::cast_possible_truncation, reason = "stored as f32 on purpose")]
            out.push([
                (ring * cu) as f32,
                (r_tube * sv) as f32,
                (-ring * su) as f32,
            ]);
        }
    }
    out
}

/// The torus's triangles: quad `(i, j)` gives `[a, b, c]` and `[a, c, d]`,
/// indices taken modulo `n`.
fn torus_triangles(n: u32) -> Vec<[u32; 3]> {
    let id = |i: u32, j: u32| (i % n) * n + (j % n);
    let mut out = Vec::with_capacity(2 * n as usize * n as usize);
    for i in 0..n {
        for j in 0..n {
            let (a, b, c, d) = (id(i, j), id(i + 1, j), id(i + 1, j + 1), id(i, j + 1));
            out.push([a, b, c]);
            out.push([a, c, d]);
        }
    }
    out
}

/// A float as JSON (Rust's shortest form that reads back to the same
/// `f32`; always finite here).
fn json_num(x: f32) -> String {
    format!("{x}")
}

/// The torus of `n` × `n` quads as a `.glb`: indexed (one vertex per
/// grid point, `u32` indices) or unindexed (three vertices per triangle,
/// the same `f32` values written out triangle by triangle).
///
/// # Errors
/// [`SampleError::TooFew`] below [`MIN_N`], [`SampleError::TooLarge`] when
/// the file would pass the GLB format's 32-bit length (checked before
/// anything is allocated), [`SampleError::Write`] if the writer refuses.
pub fn torus_glb(n: u32, indexed: bool) -> Result<Vec<u8>, SampleError> {
    if n < MIN_N {
        return Err(SampleError::TooFew(n));
    }
    let (positions_len, indices_len) = check_size(n, indexed)?;
    let vertices = torus_vertices(n);
    let triangles = torus_triangles(n);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in &vertices {
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    // The sizes passed `check_size`, so they fit in `usize` and `u32`.
    let mut bin: Vec<u8> = Vec::with_capacity((positions_len + indices_len) as usize);
    let mut push_vertex = |p: &[f32; 3]| {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    };
    if indexed {
        vertices.iter().for_each(&mut push_vertex);
    } else {
        for t in &triangles {
            for &i in t {
                push_vertex(&vertices[i as usize]);
            }
        }
    }
    if indexed {
        for t in &triangles {
            for i in t {
                bin.extend_from_slice(&i.to_le_bytes());
            }
        }
    }
    let count = if indexed {
        vertices.len()
    } else {
        3 * triangles.len()
    };
    let bounds =
        |v: [f32; 3]| format!("[{},{},{}]", json_num(v[0]), json_num(v[1]), json_num(v[2]));
    let (indices_attr, views, accessors) = if indexed {
        (
            ",\"indices\":1",
            format!(
                "[{{\"buffer\":0,\"byteOffset\":0,\"byteLength\":{positions_len},\
                 \"target\":{ARRAY_BUFFER}}},{{\"buffer\":0,\"byteOffset\":{positions_len},\
                 \"byteLength\":{indices_len},\"target\":{ELEMENT_ARRAY_BUFFER}}}]"
            ),
            format!(
                ",{{\"bufferView\":1,\"componentType\":{UNSIGNED_INT},\"count\":{},\
                 \"type\":\"SCALAR\"}}",
                3 * triangles.len()
            ),
        )
    } else {
        (
            "",
            format!(
                "[{{\"buffer\":0,\"byteOffset\":0,\"byteLength\":{positions_len},\
                 \"target\":{ARRAY_BUFFER}}}]"
            ),
            String::new(),
        )
    };
    let json = format!(
        "{{\"asset\":{{\"version\":\"2.0\",\"generator\":\"OpenStation gltf_sample torus\"}},\
         \"scene\":0,\"scenes\":[{{\"nodes\":[0]}}],\"nodes\":[{{\"mesh\":0,\"name\":\"torus\"}}],\
         \"meshes\":[{{\"name\":\"torus\",\"primitives\":[{{\"attributes\":{{\"POSITION\":0}}\
         {indices_attr},\"mode\":{TRIANGLES}}}]}}],\
         \"buffers\":[{{\"byteLength\":{}}}],\"bufferViews\":{views},\
         \"accessors\":[{{\"bufferView\":0,\"componentType\":{FLOAT},\"count\":{count},\
         \"type\":\"VEC3\",\"min\":{},\"max\":{}}}{accessors}]}}",
        bin.len(),
        bounds(min),
        bounds(max),
    );
    let glb = gltf::Glb {
        // The writer computes the length itself.
        header: gltf::binary::Header {
            magic: *b"glTF",
            version: 2,
            length: 0,
        },
        json: Cow::Owned(json.into_bytes()),
        bin: Some(Cow::Owned(bin)),
    };
    glb.to_vec().map_err(|e| SampleError::Write(e.to_string()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::import::{Format, ImportOptions, import_bytes};

    fn import(bytes: &[u8]) -> crate::import::Imported {
        import_bytes(
            Format::Gltf,
            bytes,
            None,
            ImportOptions::defaults_for(Format::Gltf),
        )
        .unwrap()
    }

    #[test]
    fn torus_glb_imports_with_exact_counts() {
        for n in [52, 100] {
            let mesh = import(&torus_glb(n, true).unwrap()).mesh;
            let (t, v) = torus_counts(n);
            assert_eq!(mesh.triangle_count() as u64, t, "n = {n}");
            assert_eq!(mesh.positions().len() as u64, v, "n = {n}");
            // Through the glTF import (×1000, +Y up → +Z up): the ring in
            // the station XY plane, ±(R + r) = ±500 mm, the tube ±r = ±100 mm.
            let b = mesh.bounds().unwrap();
            let near = |got: f32, want: f32| (got - want).abs() <= 1e-3;
            for (got, want) in [
                (b.min.x, -500.0),
                (b.max.x, 500.0),
                (b.min.y, -500.0),
                (b.max.y, 500.0),
                (b.min.z, -100.0),
                (b.max.z, 100.0),
            ] {
                assert!(near(got, want), "n = {n}: {b:?}");
            }
        }
    }

    #[test]
    fn torus_glb_unindexed_has_three_vertices_per_triangle_before_weld() {
        for n in [8, 52] {
            let bytes = torus_glb(n, false).unwrap();
            let gltf = gltf::Gltf::from_slice(&bytes).unwrap();
            let (t, _) = torus_counts(n);
            let mesh = gltf.meshes().next().unwrap();
            let prim = mesh.primitives().next().unwrap();
            assert!(prim.indices().is_none());
            assert_eq!(prim.mode(), gltf::mesh::Mode::Triangles);
            let pos = prim.get(&gltf::Semantic::Positions).unwrap();
            assert_eq!(pos.count() as u64, 3 * t, "n = {n}");
        }
        // The unindexed file holds the indexed file's values, triangle by
        // triangle: each imported triangle's corners are the same bits.
        let a = import(&torus_glb(8, true).unwrap()).mesh;
        let b = import(&torus_glb(8, false).unwrap()).mesh;
        assert_eq!(a.triangle_count(), b.triangle_count());
        for i in 0..a.triangle_count() {
            let (pa, pb) = (a.triangle(i).unwrap(), b.triangle(i).unwrap());
            for k in 0..3 {
                assert_eq!(
                    pa[k].to_array().map(f32::to_bits),
                    pb[k].to_array().map(f32::to_bits)
                );
            }
        }
    }

    #[test]
    fn torus_glb_is_deterministic() {
        for indexed in [true, false] {
            assert_eq!(
                torus_glb(20, indexed).unwrap(),
                torus_glb(20, indexed).unwrap()
            );
        }
        assert_ne!(torus_glb(20, true).unwrap(), torus_glb(20, false).unwrap());
    }

    #[test]
    fn torus_n_for_rounds_up_to_a_multiple_of_four() {
        assert_eq!(torus_n_for(1_000_000), 708);
        assert_eq!(torus_n_for(20_000), 100);
        assert_eq!(torus_n_for(8), 4);
        assert_eq!(torus_n_for(0), 4);
        assert_eq!(torus_counts(708), (1_002_528, 501_264));
        for t in [9, 33, 999, 20_001, 1_000_000, 20_000_000] {
            let n = torus_n_for(t);
            assert_eq!(n % 4, 0, "{t}");
            assert!(torus_counts(n).0 >= t, "{t}");
            // The smallest such multiple of 4.
            assert!(n == 4 || torus_counts(n - 4).0 < t, "{t}");
        }
    }

    #[test]
    fn too_small_and_too_large_are_refused_before_any_work() {
        assert_eq!(torus_glb(2, true), Err(SampleError::TooFew(2)));
        // 60 000² quads would need tens of GB: refused at once.
        assert_eq!(torus_glb(60_000, true), Err(SampleError::TooLarge(60_000)));
        assert_eq!(torus_glb(10_000, false), Err(SampleError::TooLarge(10_000)));
        // Sizes whose byte counts pass 64 bits are refused the same way, with
        // no overflow (the unindexed positions' 72n² bytes from about 5.1e8,
        // the indices' 24n² from about 8.8e8, 2n² from about 3.04e9).
        for n in [800_000_000, 1_300_000_000, 4_000_000_000, u32::MAX] {
            for indexed in [true, false] {
                assert_eq!(torus_glb(n, indexed), Err(SampleError::TooLarge(n)), "{n}");
            }
        }
        assert_eq!(torus_counts(u32::MAX).0, u64::MAX);
        assert_eq!(torus_counts(4_000_000_000).1, 16_000_000_000_000_000_000);
        assert!(
            SampleError::TooLarge(60_000)
                .to_string()
                .contains("fewer triangles")
        );
    }
}
