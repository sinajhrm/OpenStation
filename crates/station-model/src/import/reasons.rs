//! OpenStation's own sentences for the files the third-party readers refuse
//! (STL through stl_io, OBJ through tobj, glTF through gltf).
//!
//! A reader's error text is never passed on: stl_io prints the file's own
//! tokens as a debug list (`invalid facet header: ["…", …]`), serde_json and
//! the gltf crate quote the file's strings with escapes, and tobj's texts say
//! what failed but not where. Each refusal is described instead from what
//! OpenStation itself can see: for STL, from the bytes alone (ASCII or
//! binary, whether the stated triangle count fits the length, the line where
//! the text stops looking like a facet); for OBJ and glTF, from the reader's
//! error kind (an enum, never its English text) and the file's lines. The
//! nightly fuzz job found the STL dump; the story is in docs/decisions.md,
//! package REL-a3d.

use std::fmt::Write as _;

/// Bytes before the first triangle of a binary STL file: an 80-byte header
/// and the `u32` little-endian triangle count (stl_io 0.11.1,
/// `BinaryStlReader::get_num_faces`).
const STL_BINARY_HEADER: u64 = 84;
/// Bytes of one binary STL triangle: twelve `f32` (normal and three
/// vertices) and a two-byte attribute count (stl_io 0.11.1,
/// `BinaryStlReader::next_face`).
const STL_BINARY_TRIANGLE: u64 = 50;

// ---- STL ------------------------------------------------------------------------

/// Why stl_io refused `bytes`, worked out from the bytes alone.
///
/// stl_io 0.11.1 (`create_stl_reader`) reads a file as binary when its length
/// is exactly `84 + 50 × count`; otherwise as ASCII when its first line is
/// UTF-8 text starting with `solid `; otherwise as binary again. This walks
/// the same decision, then the same grammar (`AsciiStlReader::next_face`:
/// `facet normal x y z`, `outer loop`, three `vertex x y z`, `endloop`,
/// `endfacet`, until `endsolid`; finite `f32` numbers; blank lines skipped),
/// and names the first place it breaks.
pub(super) fn stl(bytes: &[u8]) -> String {
    let len = bytes.len() as u64;
    let count = bytes
        .get(80..84)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes);
    if let Some(n) = count
        && len == STL_BINARY_HEADER + STL_BINARY_TRIANGLE * u64::from(n)
    {
        return format!(
            "the binary STL file could not be read, although its length fits its \
             {n} triangles"
        );
    }
    match stl_ascii_first_line(bytes) {
        AsciiStart::Yes => stl_ascii(bytes),
        AsciiStart::NoSolid => stl_binary(len, count, "it does not start with 'solid '"),
        AsciiStart::NotText => stl_binary(
            len,
            count,
            "its first line starts with 'solid ' but is not UTF-8 text",
        ),
    }
}

/// What the first line says about an ASCII STL file.
enum AsciiStart {
    /// UTF-8 text starting with `solid `: read as ASCII.
    Yes,
    /// It does not start with `solid `.
    NoSolid,
    /// It starts with `solid ` but is not UTF-8 text.
    NotText,
}

/// stl_io's ASCII probe: the first line, newline included, is read as text
/// and must start with `solid `.
fn stl_ascii_first_line(bytes: &[u8]) -> AsciiStart {
    let end = bytes
        .iter()
        .position(|&b| b == b'\n')
        .map_or(bytes.len(), |i| i + 1);
    let first = bytes.get(..end).unwrap_or(bytes);
    if !first.starts_with(b"solid ") {
        AsciiStart::NoSolid
    } else if std::str::from_utf8(first).is_err() {
        AsciiStart::NotText
    } else {
        AsciiStart::Yes
    }
}

/// A file stl_io read as binary STL: too short for the header, or shorter
/// than its stated triangle count needs. `not_ascii` says why it was not
/// read as ASCII.
fn stl_binary(len: u64, count: Option<u32>, not_ascii: &str) -> String {
    let Some(n) = count else {
        if len == 0 {
            return "the STL file is empty".to_owned();
        }
        return format!(
            "the file is {len} bytes long, too short for a binary STL file (whose header \
             and triangle count take {STL_BINARY_HEADER} bytes), and it is no ASCII STL \
             file: {not_ascii}"
        );
    };
    let needed = STL_BINARY_HEADER + STL_BINARY_TRIANGLE * u64::from(n);
    if len < needed {
        // Whole triangles present, and whether the file stops on a boundary
        // (then the next triangle has no byte at all).
        let body = len - STL_BINARY_HEADER;
        let whole = body / STL_BINARY_TRIANGLE;
        let ends = if !body.is_multiple_of(STL_BINARY_TRIANGLE) {
            format!("it ends inside triangle {}", whole + 1)
        } else if whole == 0 {
            "it ends before the first triangle".to_owned()
        } else {
            format!("it ends after triangle {whole}")
        };
        format!(
            "the binary STL header states {n} triangles, which take {needed} bytes, but \
             the file has {len}: {ends}; it is no ASCII STL file either: {not_ascii}"
        )
    } else {
        format!(
            "the binary STL file could not be read, although it holds the {n} triangles \
             its header states"
        )
    }
}

/// One step of the ASCII grammar: what is expected next.
#[derive(Clone, Copy)]
enum Want {
    /// `facet normal x y z`, or `endsolid`.
    Facet,
    /// `outer loop`.
    OuterLoop,
    /// `vertex x y z`, the given one (1 to 3).
    Vertex(u8),
    /// `endloop`.
    EndLoop,
    /// `endfacet`.
    EndFacet,
}

impl Want {
    /// The words a reader of the file looks for.
    fn words(self) -> &'static str {
        match self {
            Want::Facet => "'facet normal' and three numbers, or 'endsolid'",
            Want::OuterLoop => "'outer loop'",
            Want::Vertex(_) => "'vertex' and three numbers",
            Want::EndLoop => "'endloop'",
            Want::EndFacet => "'endfacet'",
        }
    }
}

/// A file stl_io read as ASCII STL: the first line that breaks the grammar.
fn stl_ascii(bytes: &[u8]) -> String {
    let mut want = Want::Facet;
    // Facets begun so far (the one being read, once its header is seen).
    let mut facet = 0_usize;
    // The last line that held words (line 1 is the `solid` line).
    let mut last = 1_usize;
    let mut ended = false;
    for (index, raw) in bytes.split(|&b| b == b'\n').enumerate().skip(1) {
        let line = index + 1;
        let Ok(text) = std::str::from_utf8(raw) else {
            return format!(
                "line {line} of the ASCII STL file holds bytes that are not UTF-8 text"
            );
        };
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        last = line;
        let at = |what: &str| format!("line {line} of the ASCII STL file: {what}");
        match want {
            Want::Facet => {
                if words.first() == Some(&"endsolid") {
                    ended = true;
                    break;
                }
                if words.get(..2) != Some(&["facet", "normal"][..]) {
                    return at(&format!("expected {}", want.words()));
                }
                facet += 1;
                if words.len() != 5 {
                    return at(&format!(
                        "'facet normal' must be followed by exactly three numbers (facet {facet})"
                    ));
                }
                if let Some(why) = stl_numbers(words.get(2..).unwrap_or(&[])) {
                    return at(&format!("the normal of facet {facet} {why}"));
                }
                want = Want::OuterLoop;
            }
            Want::OuterLoop | Want::EndLoop | Want::EndFacet => {
                let expected: &[&str] = match want {
                    Want::OuterLoop => &["outer", "loop"],
                    Want::EndLoop => &["endloop"],
                    _ => &["endfacet"],
                };
                if words != expected {
                    return at(&format!("expected {} in facet {facet}", want.words()));
                }
                want = match want {
                    Want::OuterLoop => Want::Vertex(1),
                    Want::EndLoop => Want::EndFacet,
                    _ => Want::Facet,
                };
            }
            Want::Vertex(k) => {
                if words.len() != 4 || words.first() != Some(&"vertex") {
                    return at(&format!(
                        "expected {} (vertex {k} of facet {facet})",
                        want.words()
                    ));
                }
                if let Some(why) = stl_numbers(words.get(1..).unwrap_or(&[])) {
                    return at(&format!("vertex {k} of facet {facet} {why}"));
                }
                want = if k < 3 {
                    Want::Vertex(k + 1)
                } else {
                    Want::EndLoop
                };
            }
        }
    }
    match want {
        _ if ended => "the ASCII STL file could not be read, although every facet up to \
                       'endsolid' looks right"
            .to_owned(),
        Want::Facet if facet == 0 => {
            format!("the ASCII STL file ends after line {last} without a facet or 'endsolid'")
        }
        Want::Facet => {
            format!("the ASCII STL file ends after facet {facet} (line {last}) without 'endsolid'")
        }
        _ => format!(
            "the ASCII STL file ends inside facet {facet} (after line {last}), before {}",
            want.words()
        ),
    }
}

/// Why three STL number words are not three finite `f32`s; `None` when they
/// are.
fn stl_numbers(words: &[&str]) -> Option<&'static str> {
    for word in words {
        match word.parse::<f32>() {
            Err(_) => return Some("holds a word that is not a number"),
            Ok(v) if !v.is_finite() => {
                return Some("holds a number that is not finite (or too large for 32 bits)");
            }
            Ok(_) => {}
        }
    }
    None
}

// ---- OBJ --------------------------------------------------------------------------

/// tobj's refusal as a sentence, with the line where OpenStation can find it
/// (statements that do not hold their numbers, lines that are not text).
pub(super) fn obj(error: tobj::LoadError, bytes: &[u8]) -> String {
    use tobj::LoadError as E;
    let (what, findable) = match error {
        E::ReadError => (
            "it holds bytes that are not UTF-8 text",
            Some(ObjLine::NotText),
        ),
        E::PositionParseError => (
            "a 'v' statement must start with three numbers (x y z), and a fourth value \
             (w) must be a number too",
            Some(ObjLine::Position),
        ),
        E::ScalingByZeroError => (
            "a 'v' statement has the weight w = 0, which cannot scale its position",
            Some(ObjLine::ZeroWeight),
        ),
        E::ColorParseError => (
            "a 'v' statement has a wrong number of values after x y z (one weight or \
             three colour values are allowed)",
            Some(ObjLine::ColourCount),
        ),
        E::NormalParseError => (
            "a 'vn' statement must start with three numbers",
            Some(ObjLine::Normal),
        ),
        E::TexcoordParseError => (
            "a 'vt' statement must start with two numbers",
            Some(ObjLine::Texcoord),
        ),
        E::FaceParseError => (
            "an 'f' or 'l' statement has a corner that is not v, v/vt, v//vn or v/vt/vn \
             with indices of entries written before it",
            None,
        ),
        E::InvalidPolygon => ("a face has fewer than three corners", None),
        E::FaceVertexOutOfBounds => ("a face refers to a vertex the file does not have", None),
        E::FaceTexCoordOutOfBounds => (
            "a face refers to a texture coordinate the file does not have",
            None,
        ),
        E::FaceNormalOutOfBounds => ("a face refers to a normal the file does not have", None),
        E::FaceColorOutOfBounds => (
            "a face refers to a vertex colour the file does not have",
            None,
        ),
        E::MaterialParseError => ("a 'usemtl' statement names no material", None),
        E::InvalidObjectName => ("an object or material has no name", None),
        E::UnrecognizedCharacter => ("it holds a character the OBJ reader does not accept", None),
        E::OpenFileFailed => ("a file it names could not be opened", None),
        E::InvalidLoadOptionConfig => {
            ("the OBJ reader refused OpenStation's reading options", None)
        }
        E::GenericFailure => ("the OBJ reader failed without giving a reason", None),
    };
    match findable.and_then(|kind| obj_first_line(bytes, kind)) {
        Some(line) => format!("line {line} of the OBJ file: {what}"),
        None => format!("the OBJ file: {what}"),
    }
}

/// The OBJ statements whose first failing line OpenStation can find.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObjLine {
    /// A line that is not UTF-8 text.
    NotText,
    /// `v` without three numbers first, or a weight that is no number.
    Position,
    /// `v` with the weight 0.
    ZeroWeight,
    /// `v` with two, or more than three, values after x y z.
    ColourCount,
    /// `vn` without three numbers first.
    Normal,
    /// `vt` without two numbers first.
    Texcoord,
}

/// The first line (from 1) that fails the `kind` check, read as tobj 4.0.5
/// reads it (`parse_obj_line`, `parse_floatn`: lines split at `\n`, words at
/// white space, numbers as `f32`); `None` when no line does.
///
/// tobj stops at the first line that fails any of its checks, so for the
/// kind it reported, the first line failing that same check is that line.
fn obj_first_line(bytes: &[u8], kind: ObjLine) -> Option<usize> {
    let number = |w: &str| w.parse::<f32>().is_ok();
    let first_n = |words: &mut std::str::SplitWhitespace<'_>, n: usize| {
        let taken: Vec<&str> = words.take(n).collect();
        taken.len() == n && taken.iter().all(|w| number(w))
    };
    for (index, raw) in bytes.split(|&b| b == b'\n').enumerate() {
        let Ok(text) = std::str::from_utf8(raw) else {
            if kind == ObjLine::NotText {
                return Some(index + 1);
            }
            continue;
        };
        let mut words = text.split_whitespace();
        let fails = match (words.next(), kind) {
            (Some("vn"), ObjLine::Normal) => !first_n(&mut words, 3),
            (Some("vt"), ObjLine::Texcoord) => !first_n(&mut words, 2),
            (Some("v"), ObjLine::Position | ObjLine::ZeroWeight | ObjLine::ColourCount) => {
                obj_vertex_problem(words) == Some(kind)
            }
            _ => false,
        };
        if fails {
            return Some(index + 1);
        }
    }
    None
}

/// What is wrong with the words of a `v` statement after the `v`, checked in
/// tobj's order; `None` when it reads.
fn obj_vertex_problem(mut words: std::str::SplitWhitespace<'_>) -> Option<ObjLine> {
    let xyz: Vec<&str> = words.by_ref().take(3).collect();
    if xyz.len() != 3 || xyz.iter().any(|w| w.parse::<f32>().is_err()) {
        return Some(ObjLine::Position);
    }
    let first = words.next()?;
    match (words.next(), words.next()) {
        (None, _) => match first.parse::<f32>() {
            Err(_) => Some(ObjLine::Position),
            // A float pattern compares with `==`, as tobj does: -0 is 0.
            Ok(0.0) => Some(ObjLine::ZeroWeight),
            Ok(_) => None,
        },
        (Some(_), None) => Some(ObjLine::ColourCount),
        (Some(_), Some(_)) => words.next().map(|_| ObjLine::ColourCount),
    }
}

// ---- glTF -------------------------------------------------------------------------

/// The gltf crate's refusal as a sentence. `bytes` tells a binary glTF
/// (whose JSON lines are those of its JSON chunk) from a JSON one.
pub(super) fn gltf(error: &gltf::Error, bytes: &[u8]) -> String {
    use gltf::Error as E;
    let chunk = if bytes.starts_with(b"glTF") {
        " of the binary glTF's JSON chunk"
    } else {
        ""
    };
    match error {
        E::Deserialize(json) => {
            let (line, column) = (json.line(), json.column());
            if json.is_eof() {
                format!("the glTF JSON{chunk} ends early (line {line}, column {column})")
            } else if json.is_syntax() {
                format!("line {line}, column {column}{chunk}: this is not valid JSON")
            } else if json.is_data() {
                format!(
                    "line {line}, column {column}{chunk}: a value does not fit glTF 2.0 \
                     (a required field missing, or a value of the wrong kind)"
                )
            } else {
                "the glTF JSON could not be read".to_owned()
            }
        }
        E::Binary(binary) => gltf_binary(binary, bytes),
        E::Validation(problems) => {
            let mut text = "the glTF document is invalid".to_owned();
            if let Some((path, kind)) = problems.first() {
                let _ = write!(
                    text,
                    ": {} at {}",
                    gltf_validation(*kind),
                    gltf_path(path.as_str())
                );
            }
            if problems.len() > 1 {
                let _ = write!(text, " ({} more problems)", problems.len() - 1);
            }
            text
        }
        E::BufferLength {
            buffer,
            expected,
            actual,
        } => {
            format!("glTF buffer {buffer} should hold {expected} bytes, but its data has {actual}")
        }
        E::Base64(_) => {
            "a glTF buffer's embedded data (a data: URI) is not valid base64".to_owned()
        }
        E::Io(io) => match io.kind() {
            std::io::ErrorKind::NotFound => {
                "a buffer file the glTF names is not in the glTF's folder".to_owned()
            }
            kind => format!("a buffer file the glTF names could not be read ({kind})"),
        },
        E::MissingBlob => {
            "a glTF buffer refers to the binary chunk, but the file has none".to_owned()
        }
        E::ExternalReferenceInSliceImport => {
            "the glTF refers to a separate buffer file, and no folder was given to look in"
                .to_owned()
        }
        E::UnsupportedScheme => {
            "a glTF buffer's URI uses a scheme other than data: or a relative file name".to_owned()
        }
        E::Image(_) | E::UnsupportedImageEncoding | E::UnsupportedImageFormat(_) => {
            "an image of the glTF could not be read".to_owned()
        }
    }
}

/// Size of a GLB header (magic, version, total length) and of a chunk
/// header (length, type): glTF 2.0, "GLB File Format Specification".
const GLB_HEADER: usize = 12;
const GLB_CHUNK_HEADER: usize = 8;

/// Where a binary glTF file ends too early, from its length alone. The gltf
/// crate gives one `Io` error for a short file header and for a short chunk
/// header; it reads the JSON chunk header right after the file header, and
/// a BIN chunk header only when bytes follow the JSON chunk.
fn glb_cut_short(len: usize) -> String {
    if len < GLB_HEADER {
        format!(
            "the binary glTF file is {len} bytes long: it ends inside its {GLB_HEADER}-byte header"
        )
    } else if len == GLB_HEADER {
        format!(
            "the binary glTF file ends right after its {GLB_HEADER}-byte header, before the \
             {GLB_CHUNK_HEADER}-byte header of its JSON chunk"
        )
    } else if len < GLB_HEADER + GLB_CHUNK_HEADER {
        format!(
            "the binary glTF file is {len} bytes long: it ends inside the {GLB_CHUNK_HEADER}-byte \
             header of its JSON chunk"
        )
    } else {
        format!(
            "the binary glTF file is {len} bytes long: after its JSON chunk it ends inside the \
             {GLB_CHUNK_HEADER}-byte header of a BIN chunk"
        )
    }
}

/// A binary glTF container's refusal; `bytes` is the whole file.
fn gltf_binary(error: &gltf::binary::Error, bytes: &[u8]) -> String {
    use gltf::binary::{ChunkType, Error as B};
    let chunk = |ty: &ChunkType| match ty {
        ChunkType::Json => "JSON",
        ChunkType::Bin => "BIN",
    };
    match error {
        B::Io(_) => glb_cut_short(bytes.len()),
        B::Version(v) => format!("binary glTF version {v}; OpenStation reads version 2"),
        B::Magic(_) => "the binary glTF file does not start with 'glTF'".to_owned(),
        B::Length {
            length,
            length_read,
        } => format!(
            "the binary glTF header promises {length} bytes after it, but the file has \
             {length_read}"
        ),
        B::ChunkLength {
            ty,
            length,
            length_read,
        } => format!(
            "the binary glTF's {} chunk claims {length} bytes, but only {length_read} follow",
            chunk(ty)
        ),
        B::ChunkType(ty) => format!(
            "the binary glTF has its {} chunk where the other kind belongs",
            chunk(ty)
        ),
        B::UnknownChunkType(_) => "the binary glTF holds a chunk of an unknown type".to_owned(),
    }
}

/// A validation problem in words.
fn gltf_validation(kind: gltf::json::validation::Error) -> &'static str {
    use gltf::json::validation::Error as V;
    match kind {
        V::IndexOutOfBounds => "an index past the end of its list",
        V::Invalid => "a value glTF 2.0 does not allow",
        V::Missing => "required data missing",
        V::Oversize => "a size or offset beyond this computer's limits",
        V::Unsupported => "an extension OpenStation cannot read",
    }
}

/// A validation path (`meshes[0].primitives[0].attributes["POSITION"]`) as a
/// message shows it: object keys come from the file, so a key is shown in
/// plain brackets when it is a plain word and as "a key" otherwise.
fn gltf_path(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path;
    while let Some(start) = rest.find("[\"") {
        out.push_str(rest.get(..start).unwrap_or(""));
        let after = rest.get(start + 2..).unwrap_or("");
        let Some(end) = after.find("\"]") else {
            out.push_str("[a key]");
            rest = "";
            break;
        };
        let key = after.get(..end).unwrap_or("");
        let word = !key.is_empty()
            && key.len() <= 40
            && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if word {
            let _ = write!(out, "[{key}]");
        } else {
            out.push_str("[a key]");
        }
        rest = after.get(end + 2..).unwrap_or("");
    }
    out.push_str(rest);
    // Field names and indices only remain; anything else is not shown.
    let shown: String = out
        .chars()
        .map(|c| {
            if (c.is_ascii_graphic() || c == ' ') && c != '"' && c != '\\' {
                c
            } else {
                '?'
            }
        })
        .take(160)
        .collect();
    if shown.is_empty() {
        "the document's top level".to_owned()
    } else {
        shown
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    const GOOD: &str = "solid t\nfacet normal 0 0 1\n outer loop\n  vertex 0 0 0\n  \
                        vertex 1 0 0\n  vertex 0 1 0\n endloop\nendfacet\nendsolid t\n";

    #[test]
    fn ascii_stl_names_the_line_where_the_facet_breaks() {
        let cases = [
            (
                GOOD.replace("facet normal 0 0 1", "facet nrml 0 0 1"),
                "line 2 of the ASCII STL file: expected 'facet normal' and three numbers, or \
                 'endsolid'",
            ),
            (
                GOOD.replace("facet normal 0 0 1", "facet normal 0 0"),
                "line 2 of the ASCII STL file: 'facet normal' must be followed by exactly \
                 three numbers (facet 1)",
            ),
            (
                GOOD.replace("normal 0 0 1", "normal 0 x 1"),
                "line 2 of the ASCII STL file: the normal of facet 1 holds a word that is \
                 not a number",
            ),
            (
                GOOD.replace("normal 0 0 1", "normal 0 1e39 1"),
                "line 2 of the ASCII STL file: the normal of facet 1 holds a number that is \
                 not finite",
            ),
            (
                GOOD.replace("outer loop", "outer"),
                "line 3 of the ASCII STL file: expected 'outer loop' in facet 1",
            ),
            (
                GOOD.replace("vertex 1 0 0", "vertex 1 0"),
                "line 5 of the ASCII STL file: expected 'vertex' and three numbers (vertex 2 \
                 of facet 1)",
            ),
            (
                GOOD.replace("vertex 0 1 0", "vertex 0 1 nan"),
                "line 6 of the ASCII STL file: vertex 3 of facet 1 holds a number that is \
                 not finite",
            ),
            (
                GOOD.replace("endloop", "end loop"),
                "line 7 of the ASCII STL file: expected 'endloop' in facet 1",
            ),
            (
                GOOD.replace("endfacet", "endfacet x"),
                "line 8 of the ASCII STL file: expected 'endfacet' in facet 1",
            ),
            (
                GOOD.replace("endsolid t\n", ""),
                "the ASCII STL file ends after facet 1 (line 8) without 'endsolid'",
            ),
            (
                GOOD.get(..GOOD.find(" endloop").unwrap())
                    .unwrap()
                    .to_owned(),
                "the ASCII STL file ends inside facet 1 (after line 6), before 'endloop'",
            ),
            (
                "solid t\n\n\n".to_owned(),
                "the ASCII STL file ends after line 1 without a facet or 'endsolid'",
            ),
        ];
        for (input, expected) in cases {
            let message = stl(input.as_bytes());
            assert!(
                message.starts_with(expected),
                "{message}\nexpected {expected}"
            );
        }
        // A line that is not text, after a blank one: the line is counted.
        let mut bytes = b"solid t\n\nfacet normal 0 0 1\n".to_vec();
        bytes.extend_from_slice(b"\xFF\xFE outer loop\n");
        assert_eq!(
            stl(&bytes),
            "line 4 of the ASCII STL file holds bytes that are not UTF-8 text"
        );
    }

    #[test]
    fn binary_stl_says_whether_the_count_fits_the_length() {
        assert_eq!(stl(b""), "the STL file is empty");
        let short = stl(b"\0\0\0");
        assert!(
            short.starts_with("the file is 3 bytes long, too short for a binary STL file")
                && short.ends_with("it does not start with 'solid '"),
            "{short}"
        );
        // Two triangles stated, one and a half present.
        let mut two = vec![0_u8; 80];
        two.extend(2_u32.to_le_bytes());
        two.extend([0_u8; 75]);
        assert_eq!(
            stl(&two),
            "the binary STL header states 2 triangles, which take 184 bytes, but the file \
             has 159: it ends inside triangle 2; it is no ASCII STL file either: it does \
             not start with 'solid '"
        );
        // Ending on a triangle boundary: the next triangle has no byte.
        two.truncate(134);
        assert_eq!(
            stl(&two),
            "the binary STL header states 2 triangles, which take 184 bytes, but the file \
             has 134: it ends after triangle 1; it is no ASCII STL file either: it does \
             not start with 'solid '"
        );
        two.truncate(84);
        assert_eq!(
            stl(&two),
            "the binary STL header states 2 triangles, which take 184 bytes, but the file \
             has 84: it ends before the first triangle; it is no ASCII STL file either: it \
             does not start with 'solid '"
        );
        // A header that starts with `solid ` but whose first line is not text.
        let mut header = b"solid \xFF".to_vec();
        header.resize(80, b' ');
        header.extend(1_u32.to_le_bytes());
        assert!(
            stl(&header).ends_with("its first line starts with 'solid ' but is not UTF-8 text"),
            "{}",
            stl(&header)
        );
    }

    #[test]
    fn obj_reasons_name_the_line_they_can_find() {
        use tobj::LoadError as E;
        let text = b"v 0 0 0\nvn 0 0 1\nv 1 0\nv 0 1 0\n";
        assert_eq!(
            obj(E::PositionParseError, text),
            "line 3 of the OBJ file: a 'v' statement must start with three numbers (x y z), \
             and a fourth value (w) must be a number too"
        );
        assert!(obj(E::ScalingByZeroError, b"v 0 0 0 1\nv 1 0 0 0\n").starts_with("line 2 of"));
        assert!(obj(E::ColorParseError, b"v 0 0 0 1 2\n").starts_with("line 1 of"));
        assert!(
            obj(E::ColorParseError, b"v 0 0 0 1 2 3 4\n").starts_with("line 1 of"),
            "seven values"
        );
        assert!(obj(E::NormalParseError, b"vn 0 0 1\nvn 0 0\n").starts_with("line 2 of"));
        assert!(obj(E::TexcoordParseError, b"vt 0 x\n").starts_with("line 1 of"));
        assert_eq!(
            obj(E::ReadError, b"v 0 0 0\n\xFF\n"),
            "line 2 of the OBJ file: it holds bytes that are not UTF-8 text"
        );
        // Three colour values and a weight read; a line not found is not named.
        assert_eq!(obj_vertex_problem("0 0 0 1 1 1".split_whitespace()), None);
        assert_eq!(obj_vertex_problem("0 0 0 2".split_whitespace()), None);
        assert_eq!(
            obj_vertex_problem("0 0 0 -0".split_whitespace()),
            Some(ObjLine::ZeroWeight)
        );
        assert_eq!(
            obj(E::FaceVertexOutOfBounds, b"f 1 2 3\n"),
            "the OBJ file: a face refers to a vertex the file does not have"
        );
    }

    #[test]
    fn gltf_paths_show_plain_keys_only() {
        assert_eq!(
            gltf_path("meshes[0].primitives[0].attributes[\"POSITION\"]"),
            "meshes[0].primitives[0].attributes[POSITION]"
        );
        assert_eq!(
            gltf_path("meshes[0].attributes[\"a\\\"b\"].x"),
            "meshes[0].attributes[a key].x"
        );
        assert_eq!(gltf_path("extensions[\"never closed"), "extensions[a key]");
        assert_eq!(gltf_path(""), "the document's top level");
    }
}
