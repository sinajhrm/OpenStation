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
//! - A STEP assembly is also kept part by part ([`Imported::assembly`]):
//!   each distinct shape once and every placed use of it, so a station can
//!   show one part per placed part with the parts of one shape sharing a
//!   mesh. The single mesh holds all of them at their placements.
//!
//! Textures and materials are ignored (geometry only). Importers never panic;
//! every failure is an [`ImportError`].
//!
//! **glTF in one transform.** Each glTF primitive is moved by its node's
//! world matrix and the unit and axis conversion, composed into one matrix,
//! as it is appended: the vertices are transformed and copied once. Other
//! formats are converted after reading, as before.
//!
//! **Exact weld of unindexed glTF primitives.** A primitive without
//! `indices` lists three vertices per triangle (glTF 2.0 §3.7.2.1), so
//! neighbouring triangles would share no vertex. Such a primitive is welded
//! before its triangles are built: vertices whose three coordinates have
//! exactly the same bits (after folding -0.0 into +0.0) become one vertex,
//! which keeps the coordinate of its first occurrence in the file, and the
//! welded vertices are numbered in order of first occurrence, so a primitive
//! without repeated positions keeps its vertex order. Nothing is moved or
//! rounded: positions that differ in any bit stay apart. Indexed primitives
//! keep the file's vertices as they are.

use crate::mesh::{CircleFeature, Mesh, MeshError};
use crate::scene::Pose;
use crate::step::{CadPart, StepError, assembly::CadAssembly};
use glam::{DQuat, Mat4, Vec3};
use std::fmt;
use std::io::Cursor;
use std::path::Path;
use std::time::{Duration, Instant};

mod reasons;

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
    /// All of the file's triangle geometry, baked into one mesh (a STEP
    /// assembly's parts each at its placement).
    pub mesh: Mesh,
    /// Primitives skipped because they are not triangles (points, lines),
    /// or STEP faces outside the supported subset.
    pub skipped_primitives: usize,
    /// Exact circles of a STEP or SAT part (station frame, mm); empty for
    /// meshes.
    pub circles: Vec<CircleFeature>,
    /// What the user should know about the import (STEP, SAT: faces
    /// skipped and why, units assumed, links of an assembly ignored).
    pub notes: Vec<String>,
    /// Exact-CAD faces read (each distinct shape once); 0 for meshes.
    pub faces: usize,
    /// The exact-CAD faces left out, each as "face: why" (also at the
    /// start of [`Imported::notes`]); empty for meshes.
    pub skipped_faces: Vec<String>,
    /// A STEP assembly's parts one by one: set when the file places more
    /// than one part, or places its one part away from its own origin.
    /// [`Imported::mesh`] and [`Imported::circles`] hold the same geometry
    /// merged.
    pub assembly: Option<ImportedAssembly>,
}

/// A STEP assembly as its distinct shapes and their placed uses, in the
/// station's units and axes (the [`ImportOptions`] of the import applied:
/// the shapes are scaled, the poses take the rotation and the scaled
/// translation).
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedAssembly {
    /// The root product's name.
    pub name: String,
    /// Each distinct shape once, in its own coordinates: its mesh and its
    /// exact circles. Several instances may use one shape.
    pub shapes: Vec<(Mesh, Vec<CircleFeature>)>,
    /// Every placed use of a shape, in the order the assembly lists them.
    pub instances: Vec<ImportedInstance>,
}

/// One placed use of a shape of an [`ImportedAssembly`].
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedInstance {
    /// The part's name: its product's, made unique in the assembly (" 2",
    /// " 3", …).
    pub name: String,
    /// The names of the assemblies it sits in, outermost first.
    pub path: Vec<String>,
    /// The index of its shape in [`ImportedAssembly::shapes`].
    pub shape: usize,
    /// Where the shape goes: shape coordinates to the file's root (mm).
    pub pose: Pose,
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

/// How long each phase of one import took (plain wall-clock stamps).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportTiming {
    /// Reading the file's bytes.
    pub read: Duration,
    /// The format's reader: parsing, checking and collecting triangles,
    /// without the weld and the conversion counted below.
    pub parse: Duration,
    /// Welding unindexed glTF primitives (zero for every other input).
    pub weld: Duration,
    /// Transforming the vertices into the station's units and axes.
    pub convert: Duration,
}

/// Import a mesh file, choosing the format from its extension. `options`
/// defaults to [`ImportOptions::defaults_for`] the detected format.
///
/// # Errors
/// [`ImportError`] for unreadable, unsupported, malformed or empty files.
pub fn import_file(path: &Path, options: Option<ImportOptions>) -> Result<Imported, ImportError> {
    import_file_timed(path, options).0
}

/// [`import_file`], with how long each phase took. The timing covers the
/// phases that ran, also when the import failed.
pub fn import_file_timed(
    path: &Path,
    options: Option<ImportOptions>,
) -> (Result<Imported, ImportError>, ImportTiming) {
    let mut timing = ImportTiming::default();
    let result = import_file_into(path, options, &mut timing);
    (result, timing)
}

fn import_file_into(
    path: &Path,
    options: Option<ImportOptions>,
    timing: &mut ImportTiming,
) -> Result<Imported, ImportError> {
    let format = Format::from_path(path).ok_or_else(|| {
        ImportError::UnsupportedFormat(
            path.extension()
                .map(|e| e.to_string_lossy().into_owned())
                .unwrap_or_default(),
        )
    })?;
    let started = Instant::now();
    let bytes = std::fs::read(path).map_err(|e| ImportError::Io(e.to_string()));
    timing.read = started.elapsed();
    import_bytes_timed(
        format,
        &bytes?,
        path.parent(),
        options.unwrap_or_else(|| ImportOptions::defaults_for(format)),
        timing,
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
    import_bytes_timed(
        format,
        bytes,
        base_dir,
        options,
        &mut ImportTiming::default(),
    )
}

/// [`import_bytes`], adding the parse, weld and convert phases to `timing`.
fn import_bytes_timed(
    format: Format,
    bytes: &[u8],
    base_dir: Option<&Path>,
    options: ImportOptions,
    timing: &mut ImportTiming,
) -> Result<Imported, ImportError> {
    let started = Instant::now();
    let (weld_before, convert_before) = (timing.weld, timing.convert);
    let result = import_bytes_inner(format, bytes, base_dir, options, timing);
    // What the reader spent besides the weld and the conversion it did.
    let inner =
        timing.weld.saturating_sub(weld_before) + timing.convert.saturating_sub(convert_before);
    timing.parse += started.elapsed().saturating_sub(inner);
    result
}

fn import_bytes_inner(
    format: Format,
    bytes: &[u8],
    base_dir: Option<&Path>,
    options: ImportOptions,
    timing: &mut ImportTiming,
) -> Result<Imported, ImportError> {
    let mut circles = Vec::new();
    let mut notes = Vec::new();
    let mut faces = 0;
    let mut skipped_faces = Vec::new();
    let mut assembly = None;
    // An exact-CAD part: its faces, notes and circles are kept.
    let mut take_cad = |part: CadPart| {
        faces = part.faces;
        notes.extend(part.skipped.iter().cloned());
        notes.extend(part.notes);
        circles = part.circles;
        let count = part.skipped.len();
        skipped_faces = part.skipped;
        (part.mesh, count)
    };
    let (raw, skipped) = match format {
        // Already in the station's units and axes (one transform).
        Format::Gltf => read_gltf(bytes, base_dir, options.transform(), timing)?,
        Format::Stl => (read_stl(bytes)?, 0),
        Format::Obj => (read_obj(bytes)?, 0),
        Format::Step => {
            let text = String::from_utf8_lossy(bytes);
            let read = crate::step::assembly::read_assembly(&text)
                .and_then(split_assembly)
                .map_err(|e| parse_err(Format::Step, e))?;
            assembly = read.1;
            take_cad(read.0)
        }
        Format::Sat => {
            let part = crate::sat::read(bytes).map_err(|e| parse_err(Format::Sat, e))?;
            take_cad(part)
        }
    };
    if raw.triangle_count() == 0 {
        return Err(ImportError::NoTriangles);
    }
    let mesh = if format == Format::Gltf {
        raw
    } else {
        let started = Instant::now();
        let mut mesh = Mesh::default();
        let converted = mesh.append_transformed(&raw, options.transform());
        timing.convert += started.elapsed();
        converted?;
        mesh
    };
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
    let assembly = match assembly {
        Some(a) => {
            let started = Instant::now();
            let converted = convert_assembly(a, options);
            timing.convert += started.elapsed();
            Some(converted?)
        }
        None => None,
    };
    Ok(Imported {
        mesh,
        skipped_primitives: skipped,
        circles,
        notes,
        faces,
        skipped_faces,
        assembly,
    })
}

/// A STEP file read as its shapes and their placements, as one part (all
/// of it, each use at its placement) and, when the file places more than
/// one part or its one part away from its own origin, the parts one by
/// one (in the file's millimetres and axes).
///
/// The one part is what [`crate::step::read`] gives, except that it does
/// not add the note that the parts were merged: the caller says that when
/// it shows them merged.
fn split_assembly(asm: CadAssembly) -> Result<(CadPart, Option<ImportedAssembly>), StepError> {
    let single = matches!(asm.instances.as_slice(), [one] if one.placement.is_identity());
    if single || asm.instances.is_empty() {
        // One part where it is (the reader's own result, bit for bit), or
        // nothing to place (the reader's error).
        return Ok((asm.into_part()?, None));
    }
    let CadAssembly {
        name,
        shapes,
        instances,
        notes,
        skipped,
        mm_per_unit,
    } = asm;
    let mut parts = Vec::with_capacity(instances.len());
    for i in &instances {
        let shape = shapes.get(i.shape).ok_or(StepError::NoShapes)?;
        parts.push(shape.transformed(&i.placement).map_err(StepError::Mesh)?);
    }
    let mut merged =
        crate::step::assembly::merge_parts(parts, notes, mm_per_unit).map_err(StepError::Mesh)?;
    merged.skipped = skipped;
    // The faces the file holds, each read once: a shape used twice is not
    // read twice.
    merged.faces = shapes.iter().map(|s| s.faces).sum();
    let instances = instances
        .into_iter()
        .map(|i| ImportedInstance {
            name: i.name,
            path: i.path,
            shape: i.shape,
            pose: Pose {
                translation: i.placement.translation,
                // A proper rotation by construction (determinant 1).
                rotation: DQuat::from_mat3(&i.placement.rotation).normalize(),
            },
        })
        .collect();
    let shapes = shapes.into_iter().map(|s| (s.mesh, s.circles)).collect();
    Ok((
        merged,
        Some(ImportedAssembly {
            name,
            shapes,
            instances,
        }),
    ))
}

/// The assembly in the station's units and axes: each shape scaled (its
/// mesh and circles), each pose turned by the axis change with its
/// translation scaled. The defaults of a STEP import (×1, no turn) leave
/// the poses exactly as read.
fn convert_assembly(
    a: ImportedAssembly,
    options: ImportOptions,
) -> Result<ImportedAssembly, ImportError> {
    let scale = f64::from(options.mm_per_unit);
    let shape_transform = Mat4::from_scale(Vec3::splat(options.mm_per_unit));
    let mut shapes = Vec::with_capacity(a.shapes.len());
    for (raw, mut circles) in a.shapes {
        let mut mesh = Mesh::default();
        mesh.append_transformed(&raw, shape_transform)?;
        if scale != 1.0 {
            for c in &mut circles {
                c.centre *= scale;
                c.radius *= scale;
            }
        }
        shapes.push((mesh, circles));
    }
    let mut instances = a.instances;
    if scale != 1.0 || options.y_up {
        let axes = if options.y_up {
            DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2)
        } else {
            DQuat::IDENTITY
        };
        for i in &mut instances {
            i.pose = Pose {
                translation: axes * (i.pose.translation * scale),
                rotation: (axes * i.pose.rotation).normalize(),
            };
        }
    }
    Ok(ImportedAssembly {
        name: a.name,
        shapes,
        instances,
    })
}

fn parse_err(format: Format, e: impl fmt::Display) -> ImportError {
    ImportError::Parse {
        format,
        message: e.to_string(),
    }
}

fn read_stl(bytes: &[u8]) -> Result<Mesh, ImportError> {
    // stl_io's own text can hold the file's tokens as a debug list; the
    // message is worked out from the bytes instead (`reasons::stl`).
    let indexed = stl_io::read_stl(&mut Cursor::new(bytes))
        .map_err(|_| parse_err(Format::Stl, reasons::stl(bytes)))?;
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

/// Refuse an OBJ face (or line) index that cannot point at anything: a
/// positive index larger than the number of lines (every `v`, `vt` and `vn`
/// statement takes a line of its own), or a negative (relative) index that
/// reaches back before the first vertex, texture coordinate or normal
/// written so far.
///
/// tobj 4.0.5 resolves indices as `isize`, turns a relative one into
/// `count + index` cast to `usize`, and then computes `vt * 2 + 1` and
/// `vn * 3 + 2` unchecked (`add_vertex`): such an index overflows there, a
/// panic in a debug build and wrong data in a release build. Every index
/// refused here points outside its list, so no readable file is refused.
fn check_obj_indices(bytes: &[u8]) -> Result<(), ImportError> {
    const KINDS: [&str; 3] = ["vertex", "texture coordinate", "normal"];
    let lines = bytes.split(|&b| b == b'\n').count();
    // Statements of each kind so far: tobj resolves relative indices
    // against these, line by line.
    let mut counts = [0_u128; 3];
    for (number, line) in bytes.split(|&b| b == b'\n').enumerate() {
        let line = String::from_utf8_lossy(line);
        let mut words = line.split_whitespace();
        let slot = match words.next() {
            Some("v") => 0,
            Some("vt") => 1,
            Some("vn") => 2,
            Some("f" | "l") => {
                check_face_words(words, number + 1, lines, &counts, &KINDS)?;
                continue;
            }
            _ => continue,
        };
        if let Some(c) = counts.get_mut(slot) {
            *c += 1;
        }
    }
    Ok(())
}

/// [`check_obj_indices`] for the words of one `f` or `l` statement.
fn check_face_words<'a>(
    words: impl Iterator<Item = &'a str>,
    line: usize,
    lines: usize,
    counts: &[u128; 3],
    kinds: &[&str; 3],
) -> Result<(), ImportError> {
    for word in words {
        for (slot, part) in word.split('/').enumerate() {
            // An empty part (`1//3`), a fourth part or a number beyond i128
            // is refused by tobj itself, without arithmetic.
            let (Some(&count), Some(kind), Ok(index)) =
                (counts.get(slot), kinds.get(slot), part.parse::<i128>())
            else {
                continue;
            };
            let refused = if index < 0 {
                index.unsigned_abs() > count
            } else {
                index.unsigned_abs() > lines as u128
            };
            if refused {
                let why = if index < 0 {
                    format!("reaches back before the first {kind} ({count} so far)")
                } else {
                    format!("is larger than any {kind} list in a file of {lines} lines")
                };
                // The corner is quoted only when it is plain text.
                let corner = crate::step::shown::quotable(word)
                    .map_or_else(|| "a corner".to_owned(), |w| format!("'{w}'"));
                return Err(parse_err(
                    Format::Obj,
                    format!("line {line} of the OBJ file: the index {part} in {corner} {why}"),
                ));
            }
        }
    }
    Ok(())
}

fn read_obj(bytes: &[u8]) -> Result<Mesh, ImportError> {
    check_obj_indices(bytes)?;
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
    .map_err(|e| parse_err(Format::Obj, reasons::obj(e, bytes)))?;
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
/// transforms baked in, each primitive moved by `convert` (the unit and
/// axis conversion) composed with its node's world matrix in one step.
fn read_gltf(
    bytes: &[u8],
    base_dir: Option<&Path>,
    convert: Mat4,
    timing: &mut ImportTiming,
) -> Result<(Mesh, usize), ImportError> {
    check_glb_header(bytes)?;
    // Read without the crate's validation first: one of its checks indexes
    // the accessor list unchecked (see `check_position_accessors`).
    // The gltf crate's texts quote the file's strings with escapes; each
    // refusal is put in OpenStation's words (`reasons::gltf`).
    let refused = |e: gltf::Error| parse_err(Format::Gltf, reasons::gltf(&e, bytes));
    let gltf::Gltf { document, blob } =
        gltf::Gltf::from_slice_without_validation(bytes).map_err(refused)?;
    let root = document.into_json();
    check_position_accessors(&root)?;
    let document = gltf::Document::from_json(root).map_err(refused)?;
    check_gltf_document(&document)?;
    let buffers = gltf::import_buffers(&document, base_dir, blob).map_err(refused)?;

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
            let to_station = convert * world;
            for primitive in mesh.primitives() {
                match primitive_triangles(&primitive, &buffers, &mut timing.weld)? {
                    Some(part) => {
                        let started = Instant::now();
                        let appended = out.append_transformed(&part, to_station);
                        timing.convert += started.elapsed();
                        appended?;
                    }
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

/// Size of a binary glTF (GLB) header: magic, version, total length, each
/// four bytes (glTF 2.0, "GLB File Format Specification").
const GLB_HEADER: u32 = 12;

/// Refuse a GLB whose header states a total length shorter than the header.
///
/// gltf 1.4.1 subtracts the header size from that length unchecked
/// (`Glb::from_slice`): a panic in a debug build. Such a file is broken
/// whatever follows, so nothing readable is refused.
fn check_glb_header(bytes: &[u8]) -> Result<(), ImportError> {
    if !bytes.starts_with(b"glTF") {
        return Ok(());
    }
    let Some(field) = bytes.get(8..12).and_then(|b| <[u8; 4]>::try_from(b).ok()) else {
        // Too short for a header: the gltf crate reports that itself.
        return Ok(());
    };
    let length = u32::from_le_bytes(field);
    if length < GLB_HEADER {
        return Err(parse_err(
            Format::Gltf,
            format!(
                "the binary glTF header gives a total length of {length} bytes, \
                 less than the {GLB_HEADER}-byte header itself (byte 8)"
            ),
        ));
    }
    Ok(())
}

/// Refuse a primitive whose `POSITION` names an accessor the file does not
/// have.
///
/// gltf-json 1.4.1 validates a primitive with
/// `&root.accessors[pos_accessor_index.value()]` (`primitive_validate_hook`),
/// an unchecked index: a panic in every build. Such a file is invalid glTF
/// whatever else it holds.
fn check_position_accessors(root: &gltf::json::Root) -> Result<(), ImportError> {
    use gltf::json::mesh::Semantic;
    use gltf::json::validation::Checked;
    let accessors = root.accessors.len();
    for (m, mesh) in root.meshes.iter().enumerate() {
        for (p, primitive) in mesh.primitives.iter().enumerate() {
            if let Some(index) = primitive
                .attributes
                .get(&Checked::Valid(Semantic::Positions))
                && index.value() >= accessors
            {
                return Err(parse_err(
                    Format::Gltf,
                    format!(
                        "mesh {m}, primitive {p}: its POSITION names accessor {}, \
                         but the file has {accessors} accessor(s)",
                        index.value()
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Refuse, before any data is read, the glTF documents on which the gltf
/// 1.4.1 crate would panic or allocate without bound. Each rule refuses only
/// what the glTF 2.0 specification forbids anyway, except the one marked
/// ASSUMPTION.
///
/// What the crate does that these rules keep away from (its sources read
/// for REL-a3a): it decodes a relative buffer URI with
/// `urlencoding::decode(uri).unwrap()` (a panic in every build when the
/// decoded bytes are not UTF-8); it adds a view's offset and length, and
/// computes `offset + stride * (count - 1) + size` for an accessor,
/// unchecked; it `debug_assert`s that an accessor's element size equals the
/// type read and that the stride is at least that size, and asserts it again
/// when it slices an element; it reaches `unreachable!()` for indices that
/// are not unsigned integers; and a sparse accessor without a buffer view
/// yields `count` elements, which are collected into memory.
fn check_gltf_document(document: &gltf::Document) -> Result<(), ImportError> {
    let err = |message: String| Err(parse_err(Format::Gltf, message));
    for buffer in document.buffers() {
        if let gltf::buffer::Source::Uri(uri) = buffer.source()
            && !uri.contains(':')
            && !percent_decodes_to_utf8(uri)
        {
            // The name is quoted only when it is plain text.
            let name = crate::step::shown::quotable(uri)
                .map_or_else(|| "file name".to_owned(), |u| format!("file name '{u}'"));
            return err(format!(
                "buffer {}: its {name} does not decode to UTF-8 text",
                buffer.index()
            ));
        }
    }
    for view in document.views() {
        if view.offset().checked_add(view.length()).is_none() {
            return err(format!(
                "buffer view {}: its byteOffset {} and byteLength {} add up past any buffer",
                view.index(),
                view.offset(),
                view.length()
            ));
        }
    }
    let buffer_bytes = document
        .buffers()
        .fold(0_usize, |sum, b| sum.saturating_add(b.length()));
    for mesh in document.meshes() {
        for primitive in mesh.primitives() {
            use gltf::mesh::Mode;
            if !matches!(
                primitive.mode(),
                Mode::Triangles | Mode::TriangleStrip | Mode::TriangleFan
            ) {
                continue;
            }
            if let Some(accessor) = primitive.get(&gltf::Semantic::Positions) {
                check_accessor(&accessor, AccessorUse::Positions, buffer_bytes)
                    .or_else(|why| err(format!("mesh {}: {why}", mesh.index())))?;
            }
            if let Some(accessor) = primitive.indices() {
                check_accessor(&accessor, AccessorUse::Indices, buffer_bytes)
                    .or_else(|why| err(format!("mesh {}: {why}", mesh.index())))?;
            }
        }
    }
    Ok(())
}

/// What an accessor is read as.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AccessorUse {
    /// `POSITION`: glTF 2.0 requires VEC3 of FLOAT.
    Positions,
    /// `indices`: glTF 2.0 requires SCALAR of UNSIGNED_BYTE, _SHORT or _INT.
    Indices,
}

/// [`check_gltf_document`] for one accessor; the reason when it is refused.
fn check_accessor(
    accessor: &gltf::Accessor<'_>,
    used: AccessorUse,
    buffer_bytes: usize,
) -> Result<(), String> {
    use gltf::accessor::{DataType, Dimensions};
    let index = accessor.index();
    let (what, fits) = match used {
        AccessorUse::Positions => (
            "POSITION accessor",
            accessor.dimensions() == Dimensions::Vec3 && accessor.data_type() == DataType::F32,
        ),
        AccessorUse::Indices => (
            "index accessor",
            accessor.dimensions() == Dimensions::Scalar
                && matches!(
                    accessor.data_type(),
                    DataType::U8 | DataType::U16 | DataType::U32
                ),
        ),
    };
    if !fits {
        let wanted = match used {
            AccessorUse::Positions => "VEC3 of FLOAT",
            AccessorUse::Indices => "SCALAR of unsigned integers",
        };
        return Err(format!(
            "the {what} {index} holds {:?} of {:?}; glTF 2.0 requires {wanted}",
            accessor.dimensions(),
            accessor.data_type()
        ));
    }
    let size = accessor.size();
    let count = accessor.count();
    if count == 0 {
        return Err(format!(
            "the {what} {index} has count 0; glTF 2.0 requires at least 1"
        ));
    }
    if let Some(view) = accessor.view() {
        check_range(&view, accessor.offset(), count, size)
            .map_err(|why| format!("the {what} {index} {why}"))?;
    }
    if let Some(sparse) = accessor.sparse() {
        let sparse_count = sparse.count();
        if sparse_count == 0 {
            return Err(format!(
                "the {what} {index} has a sparse count of 0; glTF 2.0 requires at least 1"
            ));
        }
        let indices = sparse.indices();
        check_range(
            &indices.view(),
            indices.offset(),
            sparse_count,
            indices.index_type().size(),
        )
        .map_err(|why| format!("the sparse indices of the {what} {index} {why}"))?;
        let values = sparse.values();
        check_range(&values.view(), values.offset(), sparse_count, size)
            .map_err(|why| format!("the sparse values of the {what} {index} {why}"))?;
        // ASSUMPTION (REL-a3a): OpenStation's limit, not a glTF rule. A
        // sparse accessor without a buffer view is all zeros but for its
        // sparse values; one with more elements than the file's buffers
        // could hold tightly packed is refused rather than built in memory.
        if accessor.view().is_none() && count.saturating_mul(size) > buffer_bytes {
            return Err(format!(
                "the {what} {index} has no buffer view and claims {count} elements, \
                 more than the file's {buffer_bytes} bytes of buffers could hold"
            ));
        }
    }
    Ok(())
}

/// `offset + stride * (count - 1) + size` within addressable memory, with a
/// stride (the view's, else `size`) of at least `size`; why not otherwise.
fn check_range(
    view: &gltf::buffer::View<'_>,
    offset: usize,
    count: usize,
    size: usize,
) -> Result<(), String> {
    let stride = view.stride().unwrap_or(size);
    if stride < size {
        return Err(format!(
            "reads {size}-byte elements from buffer view {} whose byteStride is {stride}; \
             glTF 2.0 requires the stride to be at least the element size",
            view.index()
        ));
    }
    let end = count
        .checked_sub(1)
        .and_then(|n| n.checked_mul(stride))
        .and_then(|n| n.checked_add(offset))
        .and_then(|n| n.checked_add(size));
    if end.is_none() {
        return Err(format!(
            "claims {count} elements from byte {offset}, more than any buffer can hold"
        ));
    }
    Ok(())
}

/// Whether `uri` percent-decodes to UTF-8, decoding as the gltf crate's
/// `urlencoding::decode` does: `%` and two hex digits become that byte,
/// anything else stays as it is.
fn percent_decodes_to_utf8(uri: &str) -> bool {
    if !uri.contains('%') {
        return true;
    }
    let hex = |b: u8| char::from(b).to_digit(16);
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let pair = (bytes.get(i + 1).copied(), bytes.get(i + 2).copied());
        if b == b'%'
            && let (Some(h), Some(l)) = pair
            && let (Some(h), Some(l)) = (hex(h), hex(l))
        {
            // Two hex digits: one byte, below 256 by construction.
            out.push(((h << 4) | l) as u8);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    std::str::from_utf8(&out).is_ok()
}

/// One primitive as a triangle mesh; `None` for point/line primitives. A
/// primitive without indices is welded first ([`weld_exact`]); the time
/// that takes is added to `weld_time`.
fn primitive_triangles(
    primitive: &gltf::Primitive<'_>,
    buffers: &[gltf::buffer::Data],
    weld_time: &mut Duration,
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
    if u32::try_from(positions.len()).is_err() {
        return Err(MeshError::TooManyVertices(positions.len()).into());
    }
    let (positions, indices): (Vec<Vec3>, Vec<u32>) = match reader.read_indices() {
        Some(ix) => (positions, ix.into_u32().collect()),
        None => {
            // Refused here, before the weld renumbers the vertices, so the
            // error names the vertex as the file counts it.
            if let Some(vertex) = positions.iter().position(|p| !p.is_finite()) {
                return Err(MeshError::NonFiniteVertex { vertex }.into());
            }
            let started = Instant::now();
            let welded = weld_exact(&positions);
            *weld_time += started.elapsed();
            welded
        }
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

/// Weld the vertices of an unindexed primitive exactly (see the module
/// docs): the welded positions and, for every input vertex, its index into
/// them.
///
/// Positions are equal when the bits of all three coordinates are equal
/// after `+ 0.0` (which turns -0.0 into +0.0 and changes nothing else).
/// Each group keeps the value of its first vertex in the input, and groups
/// are numbered in order of first occurrence, so input without repeated
/// positions comes back in the same order. O(n log n): one sort of
/// `(key, index)`. `positions.len()` must fit a `u32` (the caller checks);
/// beyond that the rest is left out rather than wrapped.
fn weld_exact(positions: &[Vec3]) -> (Vec<Vec3>, Vec<u32>) {
    let key = |p: Vec3| {
        let p = p + Vec3::ZERO;
        [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()]
    };
    let mut order: Vec<([u32; 3], u32)> = positions
        .iter()
        .zip(0..=u32::MAX)
        .map(|(&p, i)| (key(p), i))
        .collect();
    // The index breaks ties, so every group starts with its first vertex.
    order.sort_unstable();
    // For every vertex, the first vertex of its group (never after it).
    let mut first = vec![0_u32; order.len()];
    let mut group: Option<([u32; 3], u32)> = None;
    for &(k, i) in &order {
        let head = match group {
            Some((gk, head)) if gk == k => head,
            _ => {
                group = Some((k, i));
                i
            }
        };
        if let Some(slot) = first.get_mut(i as usize) {
            *slot = head;
        }
    }
    // Number the groups as their first vertices come in the input.
    let mut welded = Vec::new();
    let mut new_id = vec![0_u32; order.len()];
    let mut indices = Vec::with_capacity(order.len());
    for (i, (&head, &p)) in first.iter().zip(positions).enumerate() {
        if head as usize == i {
            // At most `u32::MAX` vertices were keyed, so the count fits.
            let id = u32::try_from(welded.len()).unwrap_or(u32::MAX);
            welded.push(p);
            if let Some(slot) = new_id.get_mut(i) {
                *slot = id;
            }
        }
        indices.push(new_id.get(head as usize).copied().unwrap_or(0));
    }
    (welded, indices)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    // Standard Base64 (RFC 4648 section 4) for the embedded glTF buffers,
    // from the shared `codec` crate (decision D11).
    use codec::base64::encode as base64_encode;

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
    fn step_assembly_import_keeps_instances_and_shapes() {
        use crate::step::sample::{SPLINE_ASSEMBLY_PARTS, spline_assembly_step};
        use glam::{DMat3, DVec3};
        let text = spline_assembly_step();
        let im = import_bytes(
            Format::Step,
            text.as_bytes(),
            None,
            ImportOptions::defaults_for(Format::Step),
        )
        .unwrap();
        // Nothing skipped, nothing to say: the merge is not a note here.
        assert!(im.notes.is_empty(), "{:?}", im.notes);
        assert!(im.skipped_faces.is_empty());
        // Each shape's faces once: plate 10, pillow 6, block 6.
        assert_eq!(im.faces, 22);
        let asm = im.assembly.as_ref().expect("an assembly");
        assert_eq!(asm.name, "Cell fixture");
        assert_eq!(asm.shapes.len(), 3);
        assert_eq!(asm.instances.len(), 5);
        // Placements as the sample writes them: whole numbers, +90° about Z
        // where turned.
        let quarter = DQuat::from_mat3(&DMat3::from_cols(DVec3::Y, -DVec3::X, DVec3::Z));
        for (i, (name, at, turned)) in asm.instances.iter().zip(SPLINE_ASSEMBLY_PARTS) {
            assert_eq!(i.name, name);
            assert_eq!(i.pose.translation, DVec3::from_array(at), "{name}");
            let want = if turned { quarter } else { DQuat::IDENTITY };
            assert!(i.pose.rotation.angle_between(want) < 1e-12, "{name}");
        }
        // Both plates share a shape, both pillows another; the inch block
        // is the third.
        let shape_of: Vec<usize> = asm.instances.iter().map(|i| i.shape).collect();
        assert_eq!(shape_of[0], shape_of[1]);
        assert_eq!(shape_of[2], shape_of[3]);
        assert_ne!(shape_of[0], shape_of[2]);
        assert_ne!(shape_of[4], shape_of[0]);
        assert_ne!(shape_of[4], shape_of[2]);
        // The merged mesh is every use of every shape: 2 plates of 8
        // circles, pillows and block with none.
        let triangles: usize = shape_of
            .iter()
            .map(|&s| asm.shapes[s].0.triangle_count())
            .sum();
        assert_eq!(im.mesh.triangle_count(), triangles);
        assert_eq!(im.circles.len(), 16);
        assert_eq!(asm.shapes[shape_of[0]].1.len(), 8);
        // The second plate's circles in the merged list are its shape's
        // moved by its pose (to rounding: the pose is a quaternion).
        let pose = asm.instances[1].pose;
        for c in &asm.shapes[shape_of[0]].1 {
            let moved = pose.transform_point(c.centre);
            assert!(
                im.circles
                    .iter()
                    .any(|k| k.centre.distance(moved) < 1e-9 && k.radius == c.radius),
                "{moved}"
            );
        }

        // Other units scale the shapes and the translations, not the turns.
        let cm = ImportOptions {
            mm_per_unit: 10.0,
            y_up: false,
        };
        let scaled = import_bytes(Format::Step, text.as_bytes(), None, cm).unwrap();
        let sa = scaled.assembly.unwrap();
        assert_eq!(
            sa.instances[1].pose.translation,
            DVec3::new(10000.0, 5000.0, 0.0)
        );
        assert!(
            sa.instances[1]
                .pose
                .rotation
                .angle_between(asm.instances[1].pose.rotation)
                < 1e-12
        );
        let (mm_plate, cm_plate) = (&asm.shapes[shape_of[0]], &sa.shapes[shape_of[0]]);
        assert_eq!(cm_plate.1[0].radius, mm_plate.1[0].radius * 10.0);
        assert_eq!(cm_plate.1[0].centre, mm_plate.1[0].centre * 10.0);
        let (a, b) = (mm_plate.0.bounds().unwrap(), cm_plate.0.bounds().unwrap());
        assert!((b.size() - a.size() * 10.0).length() < 1e-3);
        // Y up: every pose turns +90° about X as well; a point of the
        // turned plate lands where the merged, turned mesh has it.
        let y_up = ImportOptions {
            mm_per_unit: 1.0,
            y_up: true,
        };
        let turned = import_bytes(Format::Step, text.as_bytes(), None, y_up).unwrap();
        let ta = turned.assembly.unwrap();
        let x90 = DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2);
        for (k, i) in ta.instances.iter().enumerate() {
            let read = asm.instances[k].pose;
            assert!((i.pose.translation - x90 * read.translation).length() < 1e-9);
            assert!(i.pose.rotation.angle_between(x90 * read.rotation) < 1e-12);
        }
        let c = &ta.shapes[shape_of[0]].1[0];
        let world = ta.instances[1].pose.transform_point(c.centre);
        assert!(
            turned
                .circles
                .iter()
                .any(|k| k.centre.distance(world) < 1e-9),
            "{world}"
        );

        // A file with one part where it is: no assembly, the reader's part.
        let plate = crate::step::sample::plate_step(&crate::step::sample::plasma_plate());
        let single = import_bytes(
            Format::Step,
            plate.as_bytes(),
            None,
            ImportOptions::defaults_for(Format::Step),
        )
        .unwrap();
        assert!(single.assembly.is_none());
        let part = crate::step::read(&plate).unwrap();
        assert_eq!(single.faces, part.faces);
        assert_eq!(single.circles, part.circles);
        assert_eq!(single.mesh.positions(), part.mesh.positions());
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

    /// A glTF with one primitive over `positions` (glTF units), indexed by
    /// `indices` when given, in an embedded base64 buffer; no node transform.
    fn one_primitive(positions: &[[f32; 3]], indices: Option<&[u32]>) -> String {
        let mut buf = Vec::new();
        for c in positions.iter().flatten() {
            buf.extend(c.to_le_bytes());
        }
        let pos_len = buf.len();
        for i in indices.unwrap_or(&[]) {
            buf.extend(i.to_le_bytes());
        }
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for p in positions {
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        let (index_attr, index_view, index_accessor) = match indices {
            Some(ix) => (
                r#", "indices": 1"#.to_owned(),
                format!(
                    r#", {{"buffer": 0, "byteOffset": {pos_len}, "byteLength": {}}}"#,
                    4 * ix.len()
                ),
                format!(
                    r#", {{"bufferView": 1, "componentType": 5125, "count": {}, "type": "SCALAR"}}"#,
                    ix.len()
                ),
            ),
            None => (String::new(), String::new(), String::new()),
        };
        format!(
            r#"{{
  "asset": {{"version": "2.0"}},
  "scene": 0,
  "scenes": [{{"nodes": [0]}}],
  "nodes": [{{"mesh": 0}}],
  "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0}}{index_attr}}}]}}],
  "buffers": [{{"byteLength": {}, "uri": "data:application/octet-stream;base64,{}"}}],
  "bufferViews": [{{"buffer": 0, "byteLength": {pos_len}}}{index_view}],
  "accessors": [{{"bufferView": 0, "componentType": 5126, "count": {}, "type": "VEC3",
                  "min": [{}, {}, {}], "max": [{}, {}, {}]}}{index_accessor}]
}}"#,
            buf.len(),
            base64_encode(&buf),
            positions.len(),
            min[0],
            min[1],
            min[2],
            max[0],
            max[1],
            max[2],
        )
    }

    fn bits(p: Vec3) -> [u32; 3] {
        p.to_array().map(f32::to_bits)
    }

    /// Millimetres and Z up already: the station frame is the file's.
    const AS_IS: ImportOptions = ImportOptions {
        mm_per_unit: 1.0,
        y_up: false,
    };

    #[test]
    fn gltf_unindexed_is_welded_exactly() {
        // Two triangles sharing the edge B-C, written unindexed: six vertices.
        let (a, b, c, d) = (
            [0.1_f32, 0.2, 0.3],
            [1.7, 0.2, 0.3],
            [0.1, 1.3, 0.3],
            [1.7, 1.3, 0.3],
        );
        let json = one_primitive(&[a, b, c, c, b, d], None);
        let imp = import_bytes(Format::Gltf, json.as_bytes(), None, AS_IS).unwrap();
        // Four vertices, in order of first occurrence, bit for bit the file's.
        let got: Vec<[u32; 3]> = imp.mesh.positions().iter().map(|p| bits(*p)).collect();
        let want: Vec<[u32; 3]> = [a, b, c, d]
            .iter()
            .map(|p| bits(Vec3::from_array(*p)))
            .collect();
        assert_eq!(got, want);
        assert_eq!(imp.mesh.triangles(), [[0, 1, 2], [2, 1, 3]]);
        // The shared edge is one edge now: 5 edges, not 6.
        assert_eq!(imp.mesh.unique_edges().len(), 5);
        // With the glTF defaults (metres, Y up): each welded vertex is its
        // file value moved by the one conversion matrix, bit for bit.
        let gltf = ImportOptions::defaults_for(Format::Gltf);
        let imp = import_bytes(Format::Gltf, json.as_bytes(), None, gltf).unwrap();
        let got: Vec<[u32; 3]> = imp.mesh.positions().iter().map(|p| bits(*p)).collect();
        let want: Vec<[u32; 3]> = [a, b, c, d]
            .iter()
            .map(|p| bits(gltf.transform().transform_point3(Vec3::from_array(*p))))
            .collect();
        assert_eq!(got, want);
        assert_eq!(imp.mesh.triangles(), [[0, 1, 2], [2, 1, 3]]);
    }

    #[test]
    fn weld_keeps_file_order_without_repeats() {
        // Not in sorted order: a weld that kept its sort order would fail.
        let p = [
            Vec3::new(5.0, 0.0, 0.0),
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(3.0, -2.0, 0.0),
        ];
        let (welded, indices) = weld_exact(&p);
        assert_eq!(welded, p);
        assert_eq!(indices, [0, 1, 2]);
        assert_eq!(weld_exact(&[]), (Vec::new(), Vec::new()));
    }

    #[test]
    fn weld_folds_negative_zero() {
        let neg = Vec3::new(-0.0, 1.0, 2.0);
        let pos = Vec3::new(0.0, 1.0, 2.0);
        // One ulp away is another position, however close.
        let ulp = Vec3::new(f32::from_bits(1), 1.0, 2.0);
        let (welded, indices) = weld_exact(&[neg, ulp, pos, ulp]);
        assert_eq!(indices, [0, 1, 0, 1]);
        // The group keeps the value of its first vertex: -0.0, as written.
        assert_eq!(welded.len(), 2);
        assert_eq!(bits(welded[0]), bits(neg));
        assert_eq!(bits(welded[1]), bits(ulp));
    }

    #[test]
    fn gltf_indexed_keeps_the_files_vertices() {
        // Vertex 3 repeats vertex 0's position; the file's indices say
        // which vertex each corner uses, and that is kept.
        let p = [
            [0.0_f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0],
        ];
        let json = one_primitive(&p, Some(&[0, 1, 2, 3, 2, 1]));
        let imp = import_bytes(Format::Gltf, json.as_bytes(), None, AS_IS).unwrap();
        assert_eq!(imp.mesh.positions().len(), 4);
        assert_eq!(imp.mesh.triangles(), [[0, 1, 2], [3, 2, 1]]);
        // The same corners unindexed are welded: vertex 3 joins vertex 0.
        let soup = [p[0], p[1], p[2], p[3], p[2], p[1]];
        let imp = import_bytes(
            Format::Gltf,
            one_primitive(&soup, None).as_bytes(),
            None,
            AS_IS,
        )
        .unwrap();
        assert_eq!(imp.mesh.positions().len(), 3);
        assert_eq!(imp.mesh.triangles(), [[0, 1, 2], [0, 2, 1]]);
    }

    #[test]
    fn a_non_finite_unindexed_vertex_is_named_as_the_file_counts_it() {
        // Vertices 3 and 4 repeat 2 and 1, vertex 5 is not finite: after a
        // weld it would be vertex 3, so the error must come before the weld.
        let p = [
            [0.0_f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [f32::NAN, 0.0, 0.0],
        ];
        let mut buf = Vec::new();
        for c in p.iter().flatten() {
            buf.extend(c.to_le_bytes());
        }
        let json = one_primitive(&[[0.0; 3]; 6], None).replacen(
            &base64_encode(&[0_u8; 72]),
            &base64_encode(&buf),
            1,
        );
        let err = import_bytes(Format::Gltf, json.as_bytes(), None, AS_IS).unwrap_err();
        assert_eq!(
            err,
            ImportError::Mesh(MeshError::NonFiniteVertex { vertex: 5 })
        );
    }

    #[test]
    fn import_file_timed_reports_every_phase() {
        let dir =
            std::env::temp_dir().join(format!("openstation-import-timed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A 1152-triangle torus, unindexed (welded) and indexed (not).
        let soup = dir.join("soup.glb");
        let indexed = dir.join("indexed.glb");
        std::fs::write(&soup, crate::gltf_sample::torus_glb(24, false).unwrap()).unwrap();
        std::fs::write(&indexed, crate::gltf_sample::torus_glb(24, true).unwrap()).unwrap();
        let zero = Duration::ZERO;
        let (result, t) = import_file_timed(&soup, None);
        let mesh = result.unwrap().mesh;
        assert_eq!((mesh.triangle_count(), mesh.positions().len()), (1152, 576));
        assert!(
            t.read > zero && t.parse > zero && t.weld > zero && t.convert > zero,
            "{t:?}"
        );
        let (result, t) = import_file_timed(&indexed, None);
        assert_eq!(result.unwrap().mesh.positions().len(), 576);
        assert!(t.read > zero && t.parse > zero && t.convert > zero, "{t:?}");
        assert_eq!(t.weld, zero, "an indexed file is not welded");
        // STL is converted after reading; nothing to weld.
        let stl = dir.join("two.stl");
        std::fs::write(&stl, ASCII_STL).unwrap();
        let (result, t) = import_file_timed(&stl, None);
        assert_eq!(result.unwrap().mesh.triangle_count(), 2);
        assert!(t.read > zero && t.parse > zero && t.convert > zero, "{t:?}");
        assert_eq!(t.weld, zero);
        // The same result as the untimed call.
        assert_eq!(
            import_file(&soup, None).unwrap(),
            import_file_timed(&soup, None).0.unwrap()
        );
        // A file that is not there: the error, and no phase after reading.
        let (result, t) = import_file_timed(&dir.join("missing.glb"), None);
        assert!(matches!(result, Err(ImportError::Io(_))));
        assert_eq!((t.parse, t.weld, t.convert), (zero, zero, zero));
        let _ = std::fs::remove_dir_all(&dir);
    }

    proptest::proptest! {
        /// Every vertex maps to a welded vertex with its own bits (-0.0 and
        /// +0.0 alike), no two welded vertices are equal, and they come in
        /// order of first occurrence.
        #[test]
        fn weld_maps_every_vertex_to_its_own_bits(
            picks in proptest::collection::vec(0_usize..12, 0..200),
        ) {
            // A small pool, so positions repeat; -0.0 and +0.0 both in it.
            let pool: Vec<Vec3> = (0..12)
                .map(|i| match i {
                    0 => Vec3::new(-0.0, 0.0, 1.0),
                    1 => Vec3::new(0.0, 0.0, 1.0),
                    i => Vec3::new(i as f32 * 0.1, -(i as f32), 3.0),
                })
                .collect();
            let p: Vec<Vec3> = picks.iter().map(|&i| pool[i]).collect();
            let (welded, indices) = weld_exact(&p);
            let folded = |v: Vec3| bits(v + Vec3::ZERO);
            proptest::prop_assert_eq!(indices.len(), p.len());
            let mut next = 0_u32;
            for (v, &i) in p.iter().zip(&indices) {
                proptest::prop_assert_eq!(folded(welded[i as usize]), folded(*v));
                // A new id is always the next one: first-occurrence order.
                proptest::prop_assert!(i <= next);
                if i == next {
                    proptest::prop_assert_eq!(bits(welded[i as usize]), bits(*v));
                    next += 1;
                }
            }
            proptest::prop_assert_eq!(next as usize, welded.len());
            let mut keys: Vec<[u32; 3]> = welded.iter().map(|v| folded(*v)).collect();
            keys.sort_unstable();
            keys.dedup();
            proptest::prop_assert_eq!(keys.len(), welded.len());
        }
    }
}
