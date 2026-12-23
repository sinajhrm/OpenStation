//! Mesh import: glTF 2.0 (primary), STL, OBJ, and exact CAD from STEP and
//! SAT → one [`Mesh`] per file.
//!
//! Every importer bakes the file's own hierarchy into a single mesh in the
//! station's convention: **millimetres, Z up, right-handed**. Source
//! conventions are explicit in [`ImportOptions`]:
//!
//! - glTF 2.0 fixes its units and axes in the specification ("Coordinate
//!   system and units": metres, +Y up, right-handed), so its defaults are
//!   ×1000 and a Y-up → Z-up rotation.
//! - STL and OBJ carry no units or up axis. Defaults assume CAD-exported
//!   millimetres, Z up; the user can override both at import time.
//! - STEP declares its own length unit, which [`crate::step`] converts to
//!   millimetres; STEP has no up axis, so the file's axes are kept (Z up,
//!   as most CAD systems model). STEP also yields the part's exact
//!   circles ([`Imported::circles`], `f64`, never rounded through the
//!   `f32` mesh).
//! - SAT (ACIS 7.x, [`crate::sat`]) is read the same way: its header's
//!   unit is converted to millimetres and its axes kept.
//!
//! Textures and materials are ignored (geometry only). Importers never panic;
//! every failure is an [`ImportError`].

use crate::mesh::{CircleFeature, Mesh, MeshError};
use glam::{DQuat, Mat4, Vec3};
use std::fmt;
use std::io::Cursor;
use std::path::Path;

/// A supported mesh file format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// glTF 2.0, JSON (`.gltf`) or binary (`.glb`).
    Gltf,
    /// STL, ASCII or binary.
    Stl,
    /// Wavefront OBJ.
    Obj,
    /// STEP (ISO 10303-21), exact CAD: AP203/AP214/AP242 B-rep.
    Step,
    /// ACIS SAT 7.x text, exact CAD (what AutoCAD exports).
    Sat,
}

impl Format {
    /// Pick the format from a file extension (case-insensitive).
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "gltf" | "glb" => Some(Self::Gltf),
            "stl" => Some(Self::Stl),
            "obj" => Some(Self::Obj),
            "step" | "stp" => Some(Self::Step),
            "sat" => Some(Self::Sat),
            _ => None,
        }
    }
}

/// Source-convention settings for one import.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImportOptions {
    /// Millimetres per source unit (glTF: 1000, the file is in metres).
    pub mm_per_unit: f32,
    /// Rotate the source's +Y-up frame to the station's +Z-up frame.
    pub y_up: bool,
}

impl ImportOptions {
    /// The conventional defaults for a format (see the module docs).
    #[must_use]
    pub fn defaults_for(format: Format) -> Self {
        match format {
            Format::Gltf => Self {
                mm_per_unit: 1000.0,
                y_up: true,
            },
            // STEP, SAT: the file's own unit is already converted to mm.
            Format::Stl | Format::Obj | Format::Step | Format::Sat => Self {
                mm_per_unit: 1.0,
                y_up: false,
            },
        }
    }

    /// The source→station transform these options describe.
    #[must_use]
    pub fn transform(self) -> Mat4 {
        // Y-up → Z-up is +90° about X: (x, y, z) ↦ (x, -z, y).
        let axes = if self.y_up {
            Mat4::from_rotation_x(std::f32::consts::FRAC_PI_2)
        } else {
            Mat4::IDENTITY
        };
        axes * Mat4::from_scale(Vec3::splat(self.mm_per_unit))
    }
}

/// The result of a successful import.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    /// All of the file's triangle geometry, baked into one mesh.
    pub mesh: Mesh,
    /// Primitives skipped because they are not triangles (points, lines),
    /// or STEP faces outside the supported subset.
    pub skipped_primitives: usize,
    /// Exact circles of a STEP or SAT part (station frame, mm); empty for
    /// meshes.
    pub circles: Vec<CircleFeature>,
    /// What the user should know about the import (STEP, SAT: faces
    /// skipped and why, units assumed, assembly placements not applied).
    pub notes: Vec<String>,
}

/// Why an import failed.
#[derive(Debug, Clone, PartialEq)]
pub enum ImportError {
    /// The file could not be read.
    Io(String),
    /// The extension is not one of `.gltf`, `.glb`, `.stl`, `.obj`,
    /// `.step`, `.stp`, `.sat`.
    UnsupportedFormat(String),
    /// The file is malformed for its format.
    Parse {
        /// The format being parsed.
        format: Format,
        /// What the parser reported.
        message: String,
    },
    /// The file parsed but contains no triangles.
    NoTriangles,
    /// The geometry violates mesh invariants (bad index, NaN coordinate, …).
    Mesh(MeshError),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(m) => write!(f, "cannot read the file: {m}"),
            Self::UnsupportedFormat(ext) => write!(
                f,
                "unsupported file type '{ext}': use .step, .stp, .sat, .stl, .obj, .gltf or .glb"
            ),
            Self::Parse { format, message } => write!(f, "invalid {format:?} file: {message}"),
            Self::NoTriangles => write!(f, "the file contains no triangle geometry"),
            Self::Mesh(e) => write!(f, "the file's geometry is invalid: {e}"),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<MeshError> for ImportError {
    fn from(e: MeshError) -> Self {
        Self::Mesh(e)
    }
}

/// Import a mesh file, choosing the format from its extension. `options`
/// defaults to [`ImportOptions::defaults_for`] the detected format.
///
/// # Errors
/// [`ImportError`] for unreadable, unsupported, malformed or empty files.
pub fn import_file(path: &Path, options: Option<ImportOptions>) -> Result<Imported, ImportError> {
    let format = Format::from_path(path).ok_or_else(|| {
        ImportError::UnsupportedFormat(
            path.extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default(),
        )
    })?;
    let bytes = std::fs::read(path).map_err(|e| ImportError::Io(e.to_string()))?;
    import_bytes(
        format,
        &bytes,
        path.parent(),
        options.unwrap_or_else(|| ImportOptions::defaults_for(format)),
    )
}

/// Import from bytes already in memory. `base_dir` resolves glTF external
/// buffers (`.bin` next to a `.gltf`); `None` allows only embedded data.
///
/// # Errors
/// [`ImportError`] for malformed or empty input.
pub fn import_bytes(
    format: Format,
    bytes: &[u8],
    base_dir: Option<&Path>,
    options: ImportOptions,
) -> Result<Imported, ImportError> {
    let mut circles = Vec::new();
    let mut notes = Vec::new();
    let (raw, skipped) = match format {
        Format::Gltf => read_gltf(bytes, base_dir)?,
        Format::Stl => (read_stl(bytes)?, 0),
        Format::Obj => (read_obj(bytes)?, 0),
        Format::Step => {
            let text = String::from_utf8_lossy(bytes);
            let part = crate::step::read(&text).map_err(|e| parse_err(Format::Step, e))?;
            notes.extend(part.skipped.iter().cloned());
            notes.extend(part.notes);
            circles = part.circles;
            (part.mesh, part.skipped.len())
        }
        Format::Sat => {
            let part = crate::sat::read(bytes).map_err(|e| parse_err(Format::Sat, e))?;
            notes.extend(part.skipped.iter().cloned());
            notes.extend(part.notes);
            circles = part.circles;
            (part.mesh, part.skipped.len())
        }
    };
    if raw.triangle_count() == 0 {
        return Err(ImportError::NoTriangles);
    }
    let mut mesh = Mesh::default();
    mesh.append_transformed(&raw, options.transform())?;
    // Circles follow the same transform in f64; the defaults (×1, no
    // rotation) leave them bit-exact.
    let scale = f64::from(options.mm_per_unit);
    let rot = if options.y_up {
        DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2)
    } else {
        DQuat::IDENTITY
    };
    if scale != 1.0 || options.y_up {
        for c in &mut circles {
            c.centre = rot * (c.centre * scale);
            c.axis = rot * c.axis;
            c.radius *= scale;
        }
    }
    Ok(Imported {
        mesh,
        skipped_primitives: skipped,
        circles,
        notes,
    })
}

fn parse_err(format: Format, e: impl fmt::Display) -> ImportError {
    ImportError::Parse {
        format,
        message: e.to_string(),
    }
}

fn read_stl(bytes: &[u8]) -> Result<Mesh, ImportError> {
    let indexed =
        stl_io::read_stl(&mut Cursor::new(bytes)).map_err(|e| parse_err(Format::Stl, e))?;
    let positions = indexed
        .vertices
        .iter()
        .map(|v| Vec3::from_array(v.0))
        .collect();
    let mut triangles = Vec::with_capacity(indexed.faces.len());
    for face in &indexed.faces {
        let mut tri = [0u32; 3];
        for (slot, &v) in tri.iter_mut().zip(&face.vertices) {
            *slot = u32::try_from(v).map_err(|_| MeshError::TooManyVertices(v))?;
        }
        triangles.push(tri);
    }
    Ok(Mesh::new(positions, triangles)?)
}

fn read_obj(bytes: &[u8]) -> Result<Mesh, ImportError> {
    let options = tobj::LoadOptions {
        single_index: true,
        triangulate: true,
        ignore_points: true,
        ignore_lines: true,
    };
    // Geometry only: material libraries are not loaded.
    let (models, _materials) = tobj::load_obj_buf(&mut Cursor::new(bytes), &options, |_| {
        Err(tobj::LoadError::OpenFileFailed)
    })
    .map_err(|e| parse_err(Format::Obj, e))?;
    let mut out = Mesh::default();
    for model in &models {
        let m = &model.mesh;
        let positions: Vec<Vec3> = m
            .positions
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| Vec3::from_array(*c))
            .collect();
        let triangles: Vec<[u32; 3]> = m.indices.as_chunks::<3>().0.to_vec();
        let part = Mesh::new(positions, triangles)?;
        out.append_transformed(&part, Mat4::IDENTITY)?;
    }
    Ok(out)
}

/// Read every triangle primitive reachable from the default (or first)
/// scene — or from every root node if the file has no scenes — with node
/// transforms baked in.
fn read_gltf(bytes: &[u8], base_dir: Option<&Path>) -> Result<(Mesh, usize), ImportError> {
    let gltf::Gltf { document, blob } =
        gltf::Gltf::from_slice(bytes).map_err(|e| parse_err(Format::Gltf, e))?;
    let buffers =
        gltf::import_buffers(&document, base_dir, blob).map_err(|e| parse_err(Format::Gltf, e))?;

    let roots: Vec<gltf::Node<'_>> = match document
        .default_scene()
        .or_else(|| document.scenes().next())
    {
        Some(scene) => scene.nodes().collect(),
        None => {
            // No scenes: treat parentless nodes as roots.
            let mut is_child = vec![false; document.nodes().len()];
            for node in document.nodes() {
                for child in node.children() {
                    if let Some(flag) = is_child.get_mut(child.index()) {
                        *flag = true;
                    }
                }
            }
            document
                .nodes()
                .filter(|n| !is_child.get(n.index()).copied().unwrap_or(false))
                .collect()
        }
    };

    let mut out = Mesh::default();
    let mut skipped = 0usize;
    // Explicit stack: no recursion, so hostile node depths cannot overflow.
    let mut stack: Vec<(gltf::Node<'_>, Mat4)> =
        roots.into_iter().map(|n| (n, Mat4::IDENTITY)).collect();
    // Validation forbids cycles; the visit budget makes that belt-and-braces.
    let mut budget = document.nodes().len().saturating_mul(4).max(16);
    while let Some((node, parent)) = stack.pop() {
        if budget == 0 {
            return Err(parse_err(
                Format::Gltf,
                "node hierarchy is cyclic or too large",
            ));
        }
        budget -= 1;
        let world = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        if let Some(mesh) = node.mesh() {
            for primitive in mesh.primitives() {
                match primitive_triangles(&primitive, &buffers)? {
                    Some(part) => out.append_transformed(&part, world)?,
                    None => skipped += 1,
                }
            }
        }
        for child in node.children() {
            stack.push((child, world));
        }
    }
    Ok((out, skipped))
}

/// One primitive as a triangle mesh; `None` for point/line primitives.
fn primitive_triangles(
    primitive: &gltf::Primitive<'_>,
    buffers: &[gltf::buffer::Data],
) -> Result<Option<Mesh>, ImportError> {
    use gltf::mesh::Mode;
    let mode = primitive.mode();
    if !matches!(
        mode,
        Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
    ) {
        return Ok(None);
    }
    let reader = primitive.reader(|buffer| buffers.get(buffer.index()).map(|d| &d.0[..]));
    let Some(positions) = reader.read_positions() else {
        return Ok(None);
    };
    let positions: Vec<Vec3> = positions.map(Vec3::from_array).collect();
    let n =
        u32::try_from(positions.len()).map_err(|_| MeshError::TooManyVertices(positions.len()))?;
    let indices: Vec<u32> = match reader.read_indices() {
        Some(ix) => ix.into_u32().collect(),
        None => (0..n).collect(),
    };
    let triangles: Vec<[u32; 3]> = match mode {
        Mode::TriangleStrip => indices
            .windows(3)
            .enumerate()
            // Alternate winding so every strip triangle faces the same way.
            .map(|(i, w)| {
                if i % 2 == 0 {
                    [w[0], w[1], w[2]]
                } else {
                    [w[1], w[0], w[2]]
                }
            })
            .collect(),
        Mode::TriangleFan => match indices.first() {
            Some(&hub) => indices
                .get(1..)
                .unwrap_or(&[])
                .windows(2)
                .map(|w| [hub, w[0], w[1]])
                .collect(),
            None => Vec::new(),
        },
        _ => indices.as_chunks::<3>().0.to_vec(),
    };
    Ok(Some(Mesh::new(positions, triangles)?))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    const ASCII_STL: &str = "solid t
facet normal 0 0 1
  outer loop
    vertex 0 0 0
    vertex 10 0 0
    vertex 0 10 0
  endloop
endfacet
facet normal 0 0 1
  outer loop
    vertex 10 0 0
    vertex 10 10 0
    vertex 0 10 0
  endloop
endfacet
endsolid t
";

    #[test]
    fn stl_ascii_imports_with_shared_vertices() {
        let imp = import_bytes(
            Format::Stl,
            ASCII_STL.as_bytes(),
            None,
            ImportOptions::defaults_for(Format::Stl),
        )
        .unwrap();
        assert_eq!(imp.mesh.triangle_count(), 2);
        assert_eq!(imp.mesh.positions().len(), 4);
        assert_eq!(imp.mesh.bounds().unwrap().max, Vec3::new(10.0, 10.0, 0.0));
    }

    #[test]
    fn stl_binary_imports() {
        // Binary STL: 80-byte header, u32 count, then 50 bytes per facet.
        let mut bytes = vec![0u8; 80];
        bytes.extend(1u32.to_le_bytes());
        for v in [
            0.0f32, 0.0, 1.0, 0.0, 0.0, 0.0, 5.0, 0.0, 0.0, 0.0, 5.0, 0.0,
        ] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.extend([0u8, 0]);
        let imp = import_bytes(
            Format::Stl,
            &bytes,
            None,
            ImportOptions::defaults_for(Format::Stl),
        )
        .unwrap();
        assert_eq!(imp.mesh.triangle_count(), 1);
        assert_eq!(imp.mesh.bounds().unwrap().max, Vec3::new(5.0, 5.0, 0.0));
    }

    #[test]
    fn obj_quads_are_triangulated() {
        let obj = "o quad\nv 0 0 0\nv 2 0 0\nv 2 3 0\nv 0 3 0\nf 1 2 3 4\n";
        let imp = import_bytes(
            Format::Obj,
            obj.as_bytes(),
            None,
            ImportOptions::defaults_for(Format::Obj),
        )
        .unwrap();
        assert_eq!(imp.mesh.triangle_count(), 2);
        assert_eq!(imp.mesh.bounds().unwrap().max, Vec3::new(2.0, 3.0, 0.0));
    }

    /// A minimal glTF with an embedded base64 buffer: one triangle, node
    /// translated 1 m along +Y (glTF up). Expect millimetres and Z up.
    #[test]
    fn gltf_units_and_up_axis_convert_to_station_frame() {
        let mut buf = Vec::new();
        for v in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0] {
            buf.extend(v.to_le_bytes());
        }
        let b64 = base64_encode(&buf);
        let json = format!(
            r#"{{
  "asset": {{"version": "2.0"}},
  "scene": 0,
  "scenes": [{{"nodes": [0]}}],
  "nodes": [{{"mesh": 0, "translation": [0, 1, 0]}}],
  "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0}}}}]}}],
  "buffers": [{{"byteLength": 36, "uri": "data:application/octet-stream;base64,{b64}"}}],
  "bufferViews": [{{"buffer": 0, "byteLength": 36}}],
  "accessors": [{{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                  "min": [0, 0, -1], "max": [1, 0, 0]}}]
}}"#
        );
        let imp = import_bytes(
            Format::Gltf,
            json.as_bytes(),
            None,
            ImportOptions::defaults_for(Format::Gltf),
        )
        .unwrap();
        assert_eq!(imp.mesh.triangle_count(), 1);
        let p = imp.mesh.positions();
        let close = |a: Vec3, b: Vec3| (a - b).length() < 1e-3;
        // Origin vertex lifted 1 m along glTF +Y = 1000 mm along station +Z.
        assert!(close(p[0], Vec3::new(0.0, 0.0, 1000.0)), "{}", p[0]);
        assert!(close(p[1], Vec3::new(1000.0, 0.0, 1000.0)), "{}", p[1]);
        // glTF -Z (forward) maps to station +Y.
        assert!(close(p[2], Vec3::new(0.0, 1000.0, 1000.0)), "{}", p[2]);
    }

    #[test]
    fn malformed_and_empty_inputs_are_errors_not_panics() {
        assert!(matches!(
            import_bytes(
                Format::Gltf,
                b"{not json",
                None,
                ImportOptions::defaults_for(Format::Gltf)
            ),
            Err(ImportError::Parse { .. })
        ));
        assert!(matches!(
            import_bytes(
                Format::Obj,
                b"v 0 0 0\n",
                None,
                ImportOptions::defaults_for(Format::Obj)
            ),
            Err(ImportError::NoTriangles)
        ));
        assert!(
            import_bytes(
                Format::Stl,
                b"garbage",
                None,
                ImportOptions::defaults_for(Format::Stl)
            )
            .is_err()
        );
    }

    #[test]
    fn format_detection_is_case_insensitive() {
        assert_eq!(Format::from_path(Path::new("a/B.GLB")), Some(Format::Gltf));
        assert_eq!(Format::from_path(Path::new("x.Stl")), Some(Format::Stl));
        assert_eq!(Format::from_path(Path::new("x.STP")), Some(Format::Step));
        assert_eq!(Format::from_path(Path::new("x.step")), Some(Format::Step));
        assert_eq!(Format::from_path(Path::new("x.SAT")), Some(Format::Sat));
        assert_eq!(Format::from_path(Path::new("x.sab")), None);
        assert_eq!(Format::from_path(Path::new("x.iges")), None);
        assert!(matches!(
            import_file(Path::new("model.iges"), None),
            Err(ImportError::UnsupportedFormat(e)) if e == "iges"
        ));
    }

    #[test]
    fn step_imports_mesh_outline_and_exact_circles() {
        let text = crate::step::sample::plate_step(&crate::step::sample::plasma_plate());
        let im = import_bytes(
            Format::Step,
            text.as_bytes(),
            None,
            ImportOptions::defaults_for(Format::Step),
        )
        .unwrap();
        assert!(im.mesh.triangle_count() > 0);
        assert!(im.mesh.outline().is_some());
        assert_eq!(im.circles.len(), 8);
        assert!(im.notes.is_empty(), "{:?}", im.notes);
        assert!(
            im.circles
                .iter()
                .any(|c| c.centre == glam::DVec3::new(150.0, 150.0, 10.0))
        );
        // Overridden units scale the circles exactly as the mesh.
        let cm = ImportOptions {
            mm_per_unit: 10.0,
            y_up: false,
        };
        let im = import_bytes(Format::Step, text.as_bytes(), None, cm).unwrap();
        assert!(
            im.circles
                .iter()
                .any(|c| c.centre == glam::DVec3::new(1500.0, 1500.0, 100.0) && c.radius == 150.0)
        );
        // Not STEP at all: a parse error naming the format.
        let err = import_bytes(
            Format::Step,
            b"solid x",
            None,
            ImportOptions::defaults_for(Format::Step),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            ImportError::Parse {
                format: Format::Step,
                ..
            }
        ));
    }

    #[test]
    fn sat_imports_like_step_with_its_own_unit_and_reasons() {
        let plate = crate::step::sample::Plate {
            style: crate::step::sample::HoleStyle::Band,
            ..crate::step::sample::plasma_plate()
        };
        let sat = crate::sat::sample::plate_sat(&plate, crate::sat::sample::Dialect::Asm);
        let im = import_bytes(
            Format::Sat,
            sat.as_bytes(),
            None,
            ImportOptions::defaults_for(Format::Sat),
        )
        .unwrap();
        assert!(im.mesh.outline().is_some());
        assert_eq!(im.circles.len(), 8);
        assert!(im.notes.is_empty(), "{:?}", im.notes);
        assert_eq!(im.skipped_primitives, 0);
        // The same plate from STEP: the same exact circles.
        let step = crate::step::sample::plate_step(&plate);
        let from_step = import_bytes(
            Format::Step,
            step.as_bytes(),
            None,
            ImportOptions::defaults_for(Format::Step),
        )
        .unwrap();
        for c in &from_step.circles {
            assert!(
                im.circles
                    .iter()
                    .any(|k| k.centre == c.centre && k.radius == c.radius),
                "{c:?}"
            );
        }
        // A skipped face is a note; a refused version names the format.
        let spline = crate::sat::sample::Tweaks {
            spline_top: true,
            ..crate::sat::sample::Tweaks::default()
        };
        let text =
            crate::sat::sample::plate_sat_with(&plate, crate::sat::sample::Dialect::Spec, &spline);
        let im = import_bytes(
            Format::Sat,
            text.as_bytes(),
            None,
            ImportOptions::defaults_for(Format::Sat),
        )
        .unwrap();
        assert_eq!(im.skipped_primitives, 1);
        assert!(im.notes.iter().any(|n| n.contains("spline-surface")));
        let err = import_bytes(
            Format::Sat,
            b"21800 0 1 0\nx\n1 1e-06 1e-10\n",
            None,
            ImportOptions::defaults_for(Format::Sat),
        )
        .unwrap_err();
        assert!(
            matches!(&err, ImportError::Parse { format: Format::Sat, message } if message.contains("STEP")),
            "{err}"
        );
    }

    fn base64_encode(data: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in data.chunks(3) {
            let b = [
                chunk[0],
                *chunk.get(1).unwrap_or(&0),
                *chunk.get(2).unwrap_or(&0),
            ];
            let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
            for i in 0..4 {
                if i <= chunk.len() {
                    out.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    out.push('=');
                }
            }
        }
        out
    }
}
