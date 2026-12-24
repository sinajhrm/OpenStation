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
/// transforms baked in.
fn read_gltf(bytes: &[u8], base_dir: Option<&Path>) -> Result<(Mesh, usize), ImportError> {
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
