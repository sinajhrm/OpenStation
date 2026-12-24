//! What the malformed-input test (`tests/malformed.rs`) and the time-boxed
//! fuzzer (`examples/import_fuzz.rs`) share: the importers as targets, their
//! seeds, their token dictionaries and the oracle (REL-a3a).
//!
//! The seeds are small, valid inputs made by the crate's own writers
//! (`step::sample`, `sat::sample`, `export`) or written here by hand (glTF,
//! GLB, ASCII STL), so a mutated input runs well inside the time limit even
//! in a debug build. Format knowledge stays here; the generic mutators are
//! fuzzkit's.

// Each user of this module uses part of it.
#![allow(dead_code)]

use glam::Vec3;
use station_model::export::{self, Placed};
use station_model::import::{Format, ImportError, ImportOptions, import_bytes};
use station_model::mesh::Mesh;
use station_model::sat::sample as sat_sample;
use station_model::scene::Pose;
use station_model::step::part21;
use station_model::step::sample::{self as step_sample, AssemblyLayout, HoleStyle, Plate};

/// One entry point under test.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// `import_bytes(Format::Step, …)`: Part 21 parse, B-rep, tessellation.
    Step,
    /// `step::part21::parse` alone: the Part 21 lexer and parser.
    Part21,
    /// `import_bytes(Format::Sat, …)`.
    Sat,
    /// `import_bytes(Format::Stl, …)` (the `stl_io` crate, ASCII and binary).
    Stl,
    /// `import_bytes(Format::Obj, …)` (the `tobj` crate).
    Obj,
    /// `import_bytes(Format::Gltf, …)` (the `gltf` crate, JSON and GLB).
    Gltf,
}

impl Target {
    /// Every target, in tag order.
    pub const ALL: [Target; 6] = [
        Target::Step,
        Target::Part21,
        Target::Sat,
        Target::Stl,
        Target::Obj,
        Target::Gltf,
    ];

    /// The name used on the command line and in file names.
    pub fn name(self) -> &'static str {
        match self {
            Target::Step => "step",
            Target::Part21 => "part21",
            Target::Sat => "sat",
            Target::Stl => "stl",
            Target::Obj => "obj",
            Target::Gltf => "gltf",
        }
    }

    /// The target called `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }

    /// The extension a saved input gets (and that `--replay` reads back).
    pub fn extension(self) -> &'static str {
        match self {
            Target::Step => "step",
            Target::Part21 => "p21",
            Target::Sat => "sat",
            Target::Stl => "stl",
            Target::Obj => "obj",
            Target::Gltf => "gltf",
        }
    }

    /// The target whose saved inputs have `extension`.
    pub fn from_extension(extension: &str) -> Option<Self> {
        let lower = extension.to_ascii_lowercase();
        Self::ALL.into_iter().find(|t| t.extension() == lower)
    }

    /// The tag byte of a pool request for this target.
    pub fn tag(self) -> u8 {
        match self {
            Target::Step => 0,
            Target::Part21 => 1,
            Target::Sat => 2,
            Target::Stl => 3,
            Target::Obj => 4,
            Target::Gltf => 5,
        }
    }

    /// The target of a pool request's tag.
    pub fn from_tag(tag: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.tag() == tag)
    }

    /// The word every error message for this format must contain
    /// (compared without case).
    pub fn format_word(self) -> &'static str {
        match self {
            Target::Step | Target::Part21 => "step",
            Target::Sat => "sat",
            Target::Stl => "stl",
            Target::Obj => "obj",
            Target::Gltf => "gltf",
        }
    }

    /// Valid inputs to start from, each with a short name.
    pub fn seeds(self) -> Vec<(&'static str, Vec<u8>)> {
        match self {
            Target::Step | Target::Part21 => vec![
                (
                    "plate-seam",
                    step_sample::plate_step(&small_plate(HoleStyle::Seam)).into_bytes(),
                ),
                (
                    "plate-halves",
                    step_sample::plate_step(&small_plate(HoleStyle::Halves)).into_bytes(),
                ),
                (
                    "plate-spline-rims",
                    step_sample::plate_step(&small_plate(HoleStyle::SplineRims)).into_bytes(),
                ),
                (
                    "assembly-mixed-units",
                    step_sample::assembly_step(AssemblyLayout::MixedUnits).into_bytes(),
                ),
            ],
            Target::Sat => vec![
                (
                    "plate-spec",
                    sat_sample::plate_sat(&small_plate(HoleStyle::Band), sat_sample::Dialect::Spec)
                        .into_bytes(),
                ),
                (
                    "plate-numbered",
                    sat_sample::plate_sat(
                        &small_plate(HoleStyle::Band),
                        sat_sample::Dialect::SpecNumbered,
                    )
                    .into_bytes(),
                ),
                (
                    "plate-asm",
                    sat_sample::plate_sat(&small_plate(HoleStyle::Band), sat_sample::Dialect::Asm)
                        .into_bytes(),
                ),
            ],
            Target::Stl => vec![
                ("cube-binary", export::stl_bytes(&[cube()])),
                ("ascii", ASCII_STL.as_bytes().to_vec()),
            ],
            Target::Obj => vec![
                ("cube", export::obj_text(&[cube()]).into_bytes()),
                ("quad", OBJ_QUAD.as_bytes().to_vec()),
            ],
            Target::Gltf => vec![
                ("triangle", gltf_triangle().into_bytes()),
                ("strip-tree", gltf_strip_tree().into_bytes()),
                ("glb", glb_triangle()),
            ],
        }
    }

    /// Tokens of the format, for fuzzkit's `InsertToken` mutation.
    pub fn dictionary(self) -> &'static [&'static str] {
        match self {
            Target::Step | Target::Part21 => STEP_TOKENS,
            Target::Sat => SAT_TOKENS,
            Target::Stl => STL_TOKENS,
            Target::Obj => OBJ_TOKENS,
            Target::Gltf => GLTF_TOKENS,
        }
    }

    /// Run the entry point on `input` and judge its answer.
    ///
    /// `Ok` when the input was read, or refused with a sentence (no escaped
    /// dump, [`check_not_a_dump`]) that names the format (and, for
    /// OpenStation's own Part 21 parser, the line);
    /// `Err` with a description when the message breaks that rule. A panic
    /// is the caller's to catch (the test's guard, the fuzzer's worker).
    pub fn run(self, input: &[u8]) -> Result<(), String> {
        match self {
            Target::Part21 => {
                // As the STEP importer does: bytes that are not UTF-8 are
                // read lossily, never refused.
                let text = String::from_utf8_lossy(input);
                match part21::parse(&text) {
                    Ok(_) => Ok(()),
                    Err(e) => check_part21_message(&e.to_string()),
                }
            }
            _ => {
                let format = self.format().unwrap_or(Format::Step);
                match import_bytes(format, input, None, ImportOptions::defaults_for(format)) {
                    Ok(_) => Ok(()),
                    Err(e) => check_import_error(self, &e),
                }
            }
        }
    }

    /// The importer's format; `None` for the bare Part 21 parser.
    pub fn format(self) -> Option<Format> {
        match self {
            Target::Step => Some(Format::Step),
            Target::Part21 => None,
            Target::Sat => Some(Format::Sat),
            Target::Stl => Some(Format::Stl),
            Target::Obj => Some(Format::Obj),
            Target::Gltf => Some(Format::Gltf),
        }
    }
}

/// The longest error message that still reads as a sentence; a longer one
/// is a dump of the file or of a list (REL-a3d's "a few hundred characters").
pub const MESSAGE_MAX: usize = 300;

/// Pieces of text that only an escaped debug print puts in a message: Rust's
/// escapes of a character code and of a NUL byte, and the brackets and
/// separators of a printed list of strings. stl_io printed a damaged facet
/// header that way (found by the nightly fuzz job; docs/decisions.md,
/// package REL-a3d).
pub const DUMP_MARKS: [&str; 4] = ["\\u{", "\\0", "[\"", "\", \""];

/// An error a user reads is a sentence, never a raw dump: none of
/// [`DUMP_MARKS`], and at most [`MESSAGE_MAX`] characters.
pub fn check_not_a_dump(message: &str) -> Result<(), String> {
    if let Some(mark) = DUMP_MARKS.iter().find(|m| message.contains(*m)) {
        return Err(format!(
            "an escaped dump ({mark:?}) in the error: {message:?}"
        ));
    }
    let chars = message.chars().count();
    if chars > MESSAGE_MAX {
        // Only the start is shown: the rest is what the rule refuses.
        let start: String = message.chars().take(120).collect();
        return Err(format!(
            "an error of {chars} characters, more than {MESSAGE_MAX}: {start:?}..."
        ));
    }
    Ok(())
}

/// A Part 21 error must say which line, as `line N: …`, and be no dump.
pub fn check_part21_message(message: &str) -> Result<(), String> {
    check_not_a_dump(message)?;
    let line = message
        .strip_prefix("line ")
        .and_then(|rest| rest.split(':').next())
        .and_then(|n| n.parse::<usize>().ok());
    match line {
        Some(n) if n >= 1 => Ok(()),
        _ => Err(format!("a Part 21 error that names no line: {message:?}")),
    }
}

/// An import error must be a sentence, not a dump ([`check_not_a_dump`]),
/// and name the format; a STEP parse error must also name the line, and
/// every other STEP or SAT error must say where unless it is a whole-file
/// fact ([`OWN_READER_ERRORS`]).
///
/// Two errors are about the content after the file was read, not about the
/// format, and are judged on their own: "no triangle geometry" and invalid
/// mesh geometry (which names the triangle or vertex at fault).
pub fn check_import_error(target: Target, e: &ImportError) -> Result<(), String> {
    let message = e.to_string();
    if message.trim().is_empty() {
        return Err("an empty error message".to_owned());
    }
    // Rust's own debug forms, and those of the readers' token types.
    for artefact in [
        "Some(", "None", "Ok(", "Err(", "panicked", "unwrap", "Keyword(", "Inst(", "Num(", "Word(",
        "Ptr(", "Str(", "Enum(",
    ] {
        if message.contains(artefact) {
            return Err(format!(
                "a debug artefact {artefact:?} in the error: {message:?}"
            ));
        }
    }
    check_not_a_dump(&message)?;
    match e {
        ImportError::NoTriangles | ImportError::Mesh(_) => Ok(()),
        ImportError::Parse { message: inner, .. } => {
            if !message.to_ascii_lowercase().contains(target.format_word()) {
                return Err(format!(
                    "a {} error that does not name the format: {message:?}",
                    target.name()
                ));
            }
            if target == Target::Step
                && let Some(rest) = inner.strip_prefix("not a readable STEP file (")
            {
                return check_part21_message(rest.trim_end_matches(')'));
            }
            match target {
                Target::Step | Target::Sat => check_own_reader_where(target, inner),
                // The third-party readers: the format name is enough.
                Target::Part21 | Target::Stl | Target::Obj | Target::Gltf => Ok(()),
            }
        }
        other => Err(format!(
            "an import from memory failed unexpectedly: {other}"
        )),
    }
}

/// The kinds of error OpenStation's own STEP and SAT readers give, by the
/// start of their text: `Some(words)` when the message must say where with
/// one of `words`, `None` for a fact about the whole file that has no single
/// place (no body, a version, or "no face is in the supported subset", whose
/// reasons are the deduplicated reasons of every face, each face left out).
/// A message of a kind not listed here is a failure, so a new error text has
/// to be added here, with where it points.
const OWN_READER_ERRORS: &[(Target, &str, Option<&[&str]>)] = &[
    (Target::Step, "the STEP file holds no solid", None),
    (
        Target::Step,
        "no face of the STEP file is in the supported subset: ",
        None,
    ),
    (
        Target::Step,
        "the tessellated geometry is invalid: ",
        Some(MESH_WHERE),
    ),
    (Target::Sat, "not a readable SAT file (", Some(&["line"])),
    (Target::Sat, "SAT version ", None),
    (
        Target::Sat,
        "the SAT records are malformed (",
        Some(&["record ", "byte "]),
    ),
    (Target::Sat, "the SAT file holds no body", None),
    (
        Target::Sat,
        "no face of the SAT file is in the supported subset: ",
        None,
    ),
    (
        Target::Sat,
        "the tessellated geometry is invalid: ",
        Some(MESH_WHERE),
    ),
];

/// Where a mesh error points ("vertices exceed the 32-bit index limit" is
/// about the whole part).
const MESH_WHERE: &[&str] = &["triangle ", "vertex ", "outline edge ", "vertices exceed"];

/// A STEP (other than Part 21, judged by line) or SAT error must be of a
/// known kind and, unless it is a whole-file fact, say where.
fn check_own_reader_where(target: Target, inner: &str) -> Result<(), String> {
    let kind = OWN_READER_ERRORS
        .iter()
        .find(|(t, start, _)| *t == target && inner.starts_with(start));
    match kind {
        None => Err(format!(
            "a {} error of a kind the oracle does not know (add it to OWN_READER_ERRORS \
             with where it points): {inner:?}",
            target.name()
        )),
        Some((_, _, None)) => Ok(()),
        Some((_, _, Some(words))) => {
            if words.iter().any(|w| inner.contains(w)) {
                Ok(())
            } else {
                Err(format!(
                    "a {} error that does not say where (one of {words:?}): {inner:?}",
                    target.name()
                ))
            }
        }
    }
}

/// A small plate (40 × 30 × 5 mm, one Ø10 hole) in the given hole style: a
/// complete B-rep that a debug build reads in milliseconds.
pub fn small_plate(style: HoleStyle) -> Plate {
    Plate {
        width: 40.0,
        depth: 30.0,
        thickness: 5.0,
        holes: vec![(20.0, 15.0, 10.0)],
        style,
    }
}

/// A 10 mm cube as the station writes it.
fn cube() -> Placed<'static> {
    static CUBE: std::sync::OnceLock<Mesh> = std::sync::OnceLock::new();
    Placed {
        name: "cube",
        mesh: CUBE.get_or_init(|| Mesh::cuboid(Vec3::ZERO, Vec3::splat(10.0))),
        pose: Pose::IDENTITY,
    }
}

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

const OBJ_QUAD: &str = "# a quad and a triangle with normals and texture coordinates
o quad
v 0 0 0
v 2 0 0
v 2 3 0
v 0 3 0
vt 0 0
vt 1 0
vt 1 1
vn 0 0 1
f 1/1/1 2/2/1 3/3/1 4/1/1
g second
v 5 5 5
f -1 -2 -3
";

fn f32_bytes(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

// The embedded glTF buffers below are written out as Base64 text rather
// than encoded here: this module is also built in the cargo-fuzz workspace
// (`fuzz/`), which does not have the shared `codec` crate, and no private
// encoder is kept (decision D11; docs/decisions.md, package ENG-2c).
// `tests/malformed.rs` checks each text against `codec::base64::encode` of
// its buffer.

/// The triangle's vertex buffer: three points as little-endian `f32`.
pub fn triangle_buffer() -> Vec<u8> {
    f32_bytes(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0])
}

/// [`triangle_buffer`] as standard Base64 (RFC 4648 section 4).
pub const TRIANGLE_BUFFER_BASE64: &str = "AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAAAAAAIC/";

/// The strip tree's buffer: four points as little-endian `f32`, then the
/// indices 0 to 3 as little-endian `u16`.
pub fn strip_tree_buffer() -> Vec<u8> {
    let mut buf = f32_bytes(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0]);
    for i in [0_u16, 1, 2, 3] {
        buf.extend(i.to_le_bytes());
    }
    buf
}

/// [`strip_tree_buffer`] as standard Base64 (RFC 4648 section 4).
pub const STRIP_TREE_BUFFER_BASE64: &str =
    "AAAAAAAAAAAAAAAAAACAPwAAAAAAAAAAAAAAAAAAgD8AAAAAAACAPwAAgD8AAAAAAAABAAIAAwA=";

/// One triangle, one node, an embedded buffer (the glTF 2.0 layout of the
/// importer's own unit test).
pub fn gltf_triangle() -> String {
    format!(
        r#"{{
  "asset": {{"version": "2.0"}},
  "scene": 0,
  "scenes": [{{"nodes": [0]}}],
  "nodes": [{{"mesh": 0, "translation": [0, 1, 0]}}],
  "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0}}}}]}}],
  "buffers": [{{"byteLength": 36, "uri": "data:application/octet-stream;base64,{}"}}],
  "bufferViews": [{{"buffer": 0, "byteLength": 36}}],
  "accessors": [{{"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
                  "min": [0, 0, -1], "max": [1, 0, 0]}}]
}}"#,
        TRIANGLE_BUFFER_BASE64
    )
}

/// Two nodes (parent and child, with matrix and rotation), a triangle
/// strip with u16 indices and a byte offset: the paths through accessors,
/// indices and the node tree.
pub fn gltf_strip_tree() -> String {
    format!(
        r#"{{
  "asset": {{"version": "2.0"}},
  "scenes": [{{"nodes": [0]}}],
  "nodes": [
    {{"children": [1], "matrix": [1,0,0,0, 0,1,0,0, 0,0,1,0, 0.5,0,0,1]}},
    {{"mesh": 0, "rotation": [0, 0, 0.7071068, 0.7071068], "scale": [2, 2, 2]}}
  ],
  "meshes": [{{"primitives": [{{"attributes": {{"POSITION": 0}}, "indices": 1, "mode": 5}}]}}],
  "buffers": [{{"byteLength": 56, "uri": "data:application/octet-stream;base64,{}"}}],
  "bufferViews": [
    {{"buffer": 0, "byteLength": 48}},
    {{"buffer": 0, "byteOffset": 48, "byteLength": 8}}
  ],
  "accessors": [
    {{"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3",
      "min": [0, 0, 0], "max": [1, 1, 0]}},
    {{"bufferView": 1, "componentType": 5123, "count": 4, "type": "SCALAR"}}
  ]
}}"#,
        STRIP_TREE_BUFFER_BASE64
    )
}

/// The triangle as binary glTF (GLB): a 12-byte header, a JSON chunk and a
/// BIN chunk, each length-prefixed (glTF 2.0, "GLB File Format
/// Specification"), lengths padded to four bytes.
pub fn glb_triangle() -> Vec<u8> {
    let bin = f32_bytes(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0]);
    let mut json = br#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteLength":36}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,-1],"max":[1,0,0]}]}"#.to_vec();
    while !json.len().is_multiple_of(4) {
        json.push(b' ');
    }
    let total = 12 + 8 + json.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend(2_u32.to_le_bytes());
    out.extend((total as u32).to_le_bytes());
    out.extend((json.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}

/// Byte offsets of the `u32` fields of [`glb_triangle`]'s header and chunk
/// headers: the file length, the JSON chunk length, the BIN chunk length.
pub fn glb_length_fields(glb: &[u8]) -> [usize; 3] {
    let json_len = glb
        .get(12..16)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_le_bytes) as usize;
    [8, 12, 20 + json_len]
}

const STEP_TOKENS: &[&str] = &[
    "#",
    "#1",
    "#999999999",
    "=",
    "(",
    ")",
    ",",
    ";",
    "$",
    "*",
    "'",
    "''",
    ".T.",
    ".F.",
    ".U.",
    ".UNSPECIFIED.",
    "/*",
    "*/",
    "\"0F\"",
    "<x>",
    "ENDSEC;",
    "DATA;",
    "HEADER;",
    "END-ISO-10303-21;",
    "ISO-10303-21;",
    "1.E+400",
    "-0.",
    "1E-300",
    "CARTESIAN_POINT",
    "DIRECTION",
    "VECTOR",
    "LINE",
    "CIRCLE",
    "ELLIPSE",
    "POLYLINE",
    "PLANE",
    "CYLINDRICAL_SURFACE",
    "CONICAL_SURFACE",
    "SPHERICAL_SURFACE",
    "TOROIDAL_SURFACE",
    "B_SPLINE_CURVE_WITH_KNOTS",
    "B_SPLINE_SURFACE_WITH_KNOTS",
    "RATIONAL_B_SPLINE_CURVE",
    "AXIS2_PLACEMENT_3D",
    "VERTEX_POINT",
    "EDGE_CURVE",
    "ORIENTED_EDGE",
    "EDGE_LOOP",
    "FACE_OUTER_BOUND",
    "FACE_BOUND",
    "ADVANCED_FACE",
    "CLOSED_SHELL",
    "OPEN_SHELL",
    "MANIFOLD_SOLID_BREP",
    "LENGTH_UNIT",
    "SI_UNIT",
    ".MILLI.",
    ".METRE.",
    "CONVERSION_BASED_UNIT",
    "UNCERTAINTY_MEASURE_WITH_UNIT",
    "MAPPED_ITEM",
    "ITEM_DEFINED_TRANSFORMATION",
    "NEXT_ASSEMBLY_USAGE_OCCURRENCE",
];

const SAT_TOKENS: &[&str] = &[
    "$-1",
    "$0",
    "$1",
    "$99999999",
    "#",
    "-1",
    "-0",
    "@0 ",
    "@5 ",
    "@4294967295 ",
    "{",
    "}",
    "End-of-ACIS-data",
    "Begin-of-ACIS-History-Data",
    "body",
    "lump",
    "shell",
    "face",
    "loop",
    "coedge",
    "edge",
    "vertex",
    "point",
    "plane-surface",
    "cone-surface",
    "sphere-surface",
    "torus-surface",
    "spline-surface",
    "straight-curve",
    "ellipse-curve",
    "intcurve-curve",
    "transform",
    "forward",
    "reversed",
    "single",
    "double",
    "out",
    "in",
    "I",
    "F",
    "T",
    "rotate",
    "reflect",
    "shear",
    "no_rotate",
    "1e400",
    "nan",
    "0",
];

const STL_TOKENS: &[&str] = &[
    "solid", "endsolid", "facet", "normal", "outer", "loop", "vertex", "endloop", "endfacet",
    "nan", "inf", "-0", "1e39", "\n",
];

const OBJ_TOKENS: &[&str] = &[
    "v ",
    "vt ",
    "vn ",
    "f ",
    "o ",
    "g ",
    "s ",
    "l ",
    "p ",
    "usemtl ",
    "mtllib ",
    "/",
    "//",
    "-1",
    "0",
    "4294967295",
    "-2147483648",
    "nan",
    "\\\n",
    "#",
    "\n",
];

const GLTF_TOKENS: &[&str] = &[
    "{",
    "}",
    "[",
    "]",
    ",",
    ":",
    "\"",
    "null",
    "true",
    "-1",
    "0",
    "4294967295",
    "1e400",
    "\"asset\"",
    "\"scene\"",
    "\"scenes\"",
    "\"nodes\"",
    "\"children\"",
    "\"mesh\"",
    "\"meshes\"",
    "\"primitives\"",
    "\"attributes\"",
    "\"POSITION\"",
    "\"indices\"",
    "\"mode\"",
    "\"buffers\"",
    "\"bufferViews\"",
    "\"accessors\"",
    "\"buffer\"",
    "\"bufferView\"",
    "\"byteLength\"",
    "\"byteOffset\"",
    "\"byteStride\"",
    "\"componentType\"",
    "\"count\"",
    "\"type\"",
    "\"VEC3\"",
    "\"SCALAR\"",
    "5126",
    "5123",
    "5125",
    "5121",
    "\"matrix\"",
    "\"translation\"",
    "\"rotation\"",
    "\"scale\"",
    "\"sparse\"",
    "\"uri\"",
    "\"data:application/octet-stream;base64,\"",
    "\"extensionsRequired\"",
];
