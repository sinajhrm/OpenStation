//! ACIS SAT (version 7) exact-CAD import — ADR-010 decision 2, the
//! fallback for parts that only come as SAT (AutoCAD writes SAT 7.0).
//!
//! [`read`] turns a SAT 7.x text file's boundary representation into the
//! same [`CadPart`] the STEP reader makes — a display mesh whose outline is
//! the part's real edges, and the exact circles of its round edges — with
//! the same face tessellation ([`crate::step`]).
//!
//! What was checked against the public "SAT Format 7.0" chapter
//! (decisions.md, "Reference log — SAT 7.0"): the three-line header and its
//! millimetres-per-unit field, `$n` pointers with `$-1` as null, `#` ending a
//! record, optional `-n` sequence numbers, `@n` counted strings, `{ }`
//! subtypes, `End-of-ACIS-data`, the entity-ID integer that 7.0 added after
//! the attribute pointer, and the data of `body`, `lump`, `shell`, `face`,
//! `loop`, `coedge`, `edge`, `vertex`, `point`, `plane-surface`,
//! `cone-surface` (base ellipse, sine and cosine of the half-angle, u scale,
//! sense, ranges), `ellipse-curve` (centre, normal, major axis, radius
//! ratio, range) and `transform` (its worked example).
//!
//! ASSUMPTION (A36):
//! - **The writer's dialect.** Files written by AutoCAD (ShapeManager) as
//!   version 700 carry one more pointer before each non-attribute entity's
//!   data, and edges carry their start and end parameters and a convexity
//!   string. Topology fields are therefore read as the *last* pointers
//!   before the first word, which fits both layouts; an edge's parameters
//!   are not used (its ends are its vertices).
//! - `straight-curve` is a root point, a unit direction and a range (the
//!   layout such files show; not in the chapter).
//! - An ellipse's minor axis is `normal × major` scaled by the ratio, so
//!   its parameter runs counter-clockwise about the normal.
//! - A cone's surface normal points away from its axis when the cosine of
//!   its half-angle is positive and toward it when negative; its u-sense
//!   flag reverses only the parameter. The radius grows along the normal
//!   when sine and cosine have the same sign. Each face is checked: its
//!   boundary must lie on the surface read, or the face is skipped with
//!   the reason (a cone that fits only mirrored is read mirrored, noted).
//! - A body transform maps a point `p` to `(p · R) · scale + t` with the
//!   rotation `R` written row by row (the worked example's row order).
//!
//! Faces on any other surface (spheres and tori — their layouts are not in
//! the chapter — and splines) or bounded by other curves are **skipped and
//! reported**, never approximated. Only major version 7 is read: other
//! versions are refused with the reason, as their layouts were not checked.

pub mod sample;

use crate::mesh::{CircleFeature, MeshError};
use crate::step::{
    AssembleError, CadPart, Curve, FaceLoop, FaceMesh, Frame, LoopPoint, Surface, assemble,
    sample_edge, shown, tessellate,
};
use glam::{DMat3, DVec3};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f64::consts::FRAC_PI_2;
use std::fmt;
use std::rc::Rc;

/// Longest chain of `next` pointers followed (lumps, shells, faces, loops,
/// coedges): a broken file cannot loop forever.
const MAX_CHAIN: usize = 1_000_000;

/// Why a SAT file could not be imported.
#[derive(Debug, Clone, PartialEq)]
pub enum SatError {
    /// The three-line header is missing or unreadable.
    Header(String),
    /// A version other than 7.x (the one whose layout was checked).
    Version(u32),
    /// The records could not be split into tokens.
    Syntax(String),
    /// No body in the file.
    NoShapes,
    /// Every face was skipped; the reasons, deduplicated.
    NoSupportedFaces(Vec<String>),
    /// The tessellated geometry broke a mesh invariant.
    Mesh(MeshError),
}

impl fmt::Display for SatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header(why) => write!(f, "not a readable SAT file ({why})"),
            Self::Version(v) => write!(
                f,
                "SAT version {v} is not read: OpenStation reads SAT 7.x (version 700 to 799); \
                 export the part as SAT 7.0 or as STEP"
            ),
            Self::Syntax(why) => write!(f, "the SAT records are malformed ({why})"),
            Self::NoShapes => write!(f, "the SAT file holds no body"),
            Self::NoSupportedFaces(why) => write!(
                f,
                "no face of the SAT file is in the supported subset: {}",
                shown::reasons(why)
            ),
            Self::Mesh(e) => write!(f, "the tessellated geometry is invalid: {e}"),
        }
    }
}

impl std::error::Error for SatError {}

// ---- Tokens and records -----------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    /// `$n`; `$-1` is null.
    Ptr(i64),
    Num(f64),
    /// Identifiers and enums (`forward`, `I`, `F`, `{`, …).
    Word(String),
    /// `@n text`.
    Str(String),
}

#[derive(Debug, Clone, PartialEq)]
struct Record {
    /// The save identifier, e.g. `plane-surface`.
    kind: String,
    /// Everything after the identifier, up to the `#`.
    toks: Vec<Tok>,
}

fn classify(raw: &str) -> Tok {
    if let Some(p) = raw.strip_prefix('$')
        && let Ok(n) = p.parse::<i64>()
    {
        return Tok::Ptr(n);
    }
    match raw.parse::<f64>() {
        Ok(v) if v.is_finite() => Tok::Num(v),
        _ => Tok::Word(raw.to_owned()),
    }
}

/// Collects tokens into records, indexed by their sequence number when the
/// file writes one, else by position.
#[derive(Default)]
struct Records {
    out: BTreeMap<usize, Record>,
    cur: Vec<Tok>,
    next: usize,
}

impl Records {
    fn finish(&mut self) -> Result<(), SatError> {
        if self.cur.is_empty() {
            return Ok(());
        }
        let mut it = std::mem::take(&mut self.cur).into_iter().peekable();
        let mut index = self.next;
        // An optional sequence number: "-12 face …".
        if let Some(Tok::Num(v)) = it.peek()
            && *v <= 0.0
            && *v > -1e15
            && v.fract() == 0.0
        {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let seq = (-*v) as usize;
            index = seq;
            it.next();
        }
        let Some(Tok::Word(kind)) = it.next() else {
            return Err(SatError::Syntax(format!(
                "record {index} does not start with its type"
            )));
        };
        self.out.insert(
            index,
            Record {
                kind,
                toks: it.collect(),
            },
        );
        self.next = index + 1;
        Ok(())
    }
}

/// The entity records after the header; `base` is the byte offset of `body`
/// in the file, so an error can say where.
fn records(body: &[u8], base: usize) -> Result<BTreeMap<usize, Record>, SatError> {
    let mut r = Records::default();
    let n = body.len();
    let mut i = 0usize;
    while i < n {
        let c = body[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b'#' {
            r.finish()?;
            i += 1;
            continue;
        }
        if c == b'@' {
            // `@n text`: n bytes after one space.
            let mut j = i + 1;
            while j < n && body[j].is_ascii_digit() {
                j += 1;
            }
            let at = base.saturating_add(i);
            let len: usize = std::str::from_utf8(&body[i + 1..j])
                .ok()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| {
                    SatError::Syntax(format!("the counted string at byte {at} has no length"))
                })?;
            let start = j + 1;
            let end = start.saturating_add(len);
            if end > n {
                return Err(SatError::Syntax(format!(
                    "the counted string at byte {at} runs past the end of the file"
                )));
            }
            r.cur.push(Tok::Str(
                String::from_utf8_lossy(&body[start..end]).into_owned(),
            ));
            i = end;
            continue;
        }
        if c == b'{' || c == b'}' {
            r.cur.push(Tok::Word(char::from(c).to_string()));
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && !body[j].is_ascii_whitespace() && !matches!(body[j], b'#' | b'{' | b'}') {
            j += 1;
        }
        let raw = String::from_utf8_lossy(&body[i..j]);
        // The end marker (and a history section, not read) ends the data.
        if r.cur.is_empty() && (raw.starts_with("End-of-") || raw.starts_with("Begin-of-")) {
            break;
        }
        r.cur.push(classify(&raw));
        i = j;
    }
    Ok(r.out)
}

/// The header: version, millimetres per unit (`None` when not stated) and
/// the byte offset where the records start.
fn header(bytes: &[u8]) -> Result<(u32, Option<f64>, usize), SatError> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (k, &b) in bytes.iter().enumerate() {
        if b == b'\n' {
            lines.push(&bytes[start..k]);
            start = k + 1;
            if lines.len() == 3 {
                break;
            }
        }
    }
    if lines.len() < 3 {
        return Err(SatError::Header("fewer than three header lines".into()));
    }
    let first = String::from_utf8_lossy(lines[0]);
    let version: u32 = first
        .split_whitespace()
        .next()
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| SatError::Header("the first line has no version number".into()))?;
    if first.split_whitespace().count() < 3 {
        return Err(SatError::Header(
            "the first line is not version, records, bodies".into(),
        ));
    }
    let third = String::from_utf8_lossy(lines[2]);
    let mm = third
        .split_whitespace()
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .ok_or_else(|| SatError::Header("the third line has no unit size".into()))?;
    Ok((version, positive(mm).then_some(mm), start))
}

// ---- Entity data --------------------------------------------------------------

/// A record's own data: after the attribute pointer and (7.0) the entity
/// ID.
fn data(r: &Record) -> &[Tok] {
    let mut d = r.toks.as_slice();
    if matches!(d.first(), Some(Tok::Ptr(_))) {
        d = &d[1..];
    }
    if matches!(d.first(), Some(Tok::Num(v)) if v.fract() == 0.0) {
        d = &d[1..];
    }
    d
}

/// The pointers before the first word (numbers in between skipped: an
/// edge's parameters).
fn leading_ptrs(d: &[Tok]) -> Vec<i64> {
    d.iter()
        .take_while(|t| !matches!(t, Tok::Word(_) | Tok::Str(_)))
        .filter_map(|t| match t {
            Tok::Ptr(p) => Some(*p),
            _ => None,
        })
        .collect()
}

/// The last `k` of the leading pointers (A36: both layouts).
fn last_ptrs(r: &Record, k: usize) -> Result<Vec<i64>, String> {
    let p = leading_ptrs(data(r));
    if p.len() < k {
        return Err(format!(
            "{} has {} pointers, {k} expected",
            shown::name(&r.kind),
            p.len()
        ));
    }
    Ok(p[p.len() - k..].to_vec())
}

/// The first word of a record's data (a sense).
fn first_word(r: &Record) -> Option<&str> {
    data(r).iter().find_map(|t| match t {
        Tok::Word(w) => Some(w.as_str()),
        _ => None,
    })
}

/// A token as an error message shows it (`the end of the record` when
/// there is none).
fn describe(t: Option<&Tok>) -> String {
    match t {
        None => "the end of the record".to_owned(),
        Some(Tok::Ptr(p)) => format!("the pointer ${p}"),
        Some(Tok::Num(v)) => format!("the number {}", shown::number(*v)),
        Some(Tok::Word(w)) => shown::quoted(w, "word"),
        Some(Tok::Str(s)) => match shown::quotable(s) {
            Some(t) => format!("the string '{t}'"),
            None => shown::quoted(s, "string"),
        },
    }
}

/// A sense word as an error message shows it.
fn describe_sense(word: Option<&str>) -> String {
    match word {
        None => "no sense".to_owned(),
        Some(w) => match shown::quotable(w) {
            Some(t) => format!("the sense '{t}'"),
            None => shown::quoted(w, "sense word"),
        },
    }
}

/// Reads a geometry record's values in order, after its pointers.
struct Values<'a> {
    t: &'a [Tok],
    i: usize,
    kind: &'a str,
}

impl<'a> Values<'a> {
    fn of(r: &'a Record) -> Self {
        let d = data(r);
        let skip = d.iter().take_while(|t| matches!(t, Tok::Ptr(_))).count();
        Self {
            t: &d[skip..],
            i: 0,
            kind: &r.kind,
        }
    }

    fn num(&mut self) -> Result<f64, String> {
        match self.t.get(self.i) {
            Some(Tok::Num(v)) => {
                self.i += 1;
                Ok(*v)
            }
            other => Err(format!(
                "{}: a number expected, found {}",
                shown::name(self.kind),
                describe(other)
            )),
        }
    }

    fn vec3(&mut self) -> Result<DVec3, String> {
        Ok(DVec3::new(self.num()?, self.num()?, self.num()?))
    }

    fn word(&mut self) -> Result<&'a str, String> {
        match self.t.get(self.i) {
            Some(Tok::Word(w)) => {
                self.i += 1;
                Ok(w.as_str())
            }
            other => Err(format!(
                "{}: a word expected, found {}",
                shown::name(self.kind),
                describe(other)
            )),
        }
    }

    /// A range: two ends, each `I` (infinite) or `F` and a value.
    fn interval(&mut self) -> Result<(), String> {
        for _ in 0..2 {
            match self.word()? {
                "I" => {}
                "F" => {
                    self.num()?;
                }
                other => {
                    return Err(format!(
                        "{}: a range end, found {}",
                        shown::name(self.kind),
                        shown::quoted(other, "word")
                    ));
                }
            }
        }
        Ok(())
    }

    /// The numbers left, words skipped (a transform's matrix).
    fn numbers(&self) -> Vec<f64> {
        self.t[self.i..]
            .iter()
            .filter_map(|t| match t {
                Tok::Num(v) => Some(*v),
                _ => None,
            })
            .collect()
    }
}

fn unit(v: DVec3, what: &str) -> Result<DVec3, String> {
    v.try_normalize()
        .ok_or_else(|| format!("a zero {what} direction"))
}

/// A right-handed frame from an origin, an axis and a reference direction.
fn frame(o: DVec3, z: DVec3, x_ref: DVec3) -> Result<Frame, String> {
    let z = unit(z, "normal")?;
    let x = (x_ref - z * x_ref.dot(z))
        .try_normalize()
        .ok_or("the reference direction is parallel to the normal")?;
    Ok(Frame {
        o,
        x,
        y: z.cross(x),
        z,
    })
}

/// True when `v` is a positive finite number (false for NaN).
fn positive(v: f64) -> bool {
    v.is_finite() && v > 0.0
}

/// The body transform (A36), in file units.
#[derive(Debug, Clone, Copy)]
struct Placement {
    /// The matrix that multiplies a column vector: `r · p` is `p · R`.
    r: DMat3,
    scale: f64,
    t: DVec3,
}

impl Placement {
    const IDENTITY: Self = Self {
        r: DMat3::IDENTITY,
        scale: 1.0,
        t: DVec3::ZERO,
    };
}

/// The body transform record (A36); a null pointer is the identity.
fn placement(recs: &BTreeMap<usize, Record>, p: i64) -> Result<Placement, String> {
    let Ok(i) = usize::try_from(p) else {
        return Ok(Placement::IDENTITY);
    };
    let r = recs
        .get(&i)
        .ok_or_else(|| format!("the body transform (record {i}) is missing"))?;
    if r.kind != "transform" {
        return Err(format!(
            "record {i} is a {}, not a transform",
            shown::name(&r.kind)
        ));
    }
    let nums = Values::of(r).numbers();
    let [a, b, c, d, e, f, g, h, k, tx, ty, tz, scale] = nums.as_slice() else {
        return Err(format!(
            "the body transform has {} numbers, 13 expected",
            nums.len()
        ));
    };
    // Rows (a b c), (d e f), (g h k) of the row-vector form are the
    // columns of the column-vector matrix.
    let r = DMat3::from_cols(
        DVec3::new(*a, *b, *c),
        DVec3::new(*d, *e, *f),
        DVec3::new(*g, *h, *k),
    );
    let orthonormal = (r.transpose() * r).abs_diff_eq(DMat3::IDENTITY, 1e-9);
    if !positive(*scale) || !orthonormal || r.determinant() <= 0.0 {
        return Err("a mirroring, shearing or degenerate body transform is not supported".into());
    }
    Ok(Placement {
        r,
        scale: *scale,
        t: DVec3::new(*tx, *ty, *tz),
    })
}

// ---- Reader -------------------------------------------------------------------

struct Reader<'a> {
    recs: &'a BTreeMap<usize, Record>,
    /// Millimetres per file unit.
    mm: f64,
    place: Placement,
    edges: HashMap<usize, Rc<Vec<DVec3>>>,
    circles: BTreeMap<u64, CircleFeature>,
    /// Cones read mirrored to fit their boundary (counted for a note).
    mirrored: usize,
}

impl<'a> Reader<'a> {
    fn rec(&self, p: i64, want: &str) -> Result<(usize, &'a Record), String> {
        let i = usize::try_from(p).map_err(|_| format!("a missing {want}"))?;
        let r = self
            .recs
            .get(&i)
            .ok_or_else(|| format!("record {i} ({want}) is missing"))?;
        let subtype = r
            .kind
            .strip_suffix(want)
            .is_some_and(|rest| rest.is_empty() || rest.ends_with('-'));
        if subtype {
            Ok((i, r))
        } else {
            Err(format!(
                "record {i} is a {}, not a {want}",
                shown::name(&r.kind)
            ))
        }
    }

    /// A length in millimetres.
    fn length(&self, v: f64) -> f64 {
        v * self.place.scale * self.mm
    }

    /// A position in millimetres.
    fn pos(&self, p: DVec3) -> DVec3 {
        (self.place.r * p * self.place.scale + self.place.t) * self.mm
    }

    fn dir(&self, v: DVec3) -> DVec3 {
        self.place.r * v
    }

    fn vertex(&self, p: i64) -> Result<DVec3, String> {
        let (_, v) = self.rec(p, "vertex")?;
        let ptrs = last_ptrs(v, 2)?;
        let (_, pt) = self.rec(ptrs[1], "point")?;
        Ok(self.pos(Values::of(pt).vec3()?))
    }

    fn curve(&self, p: i64) -> Result<Curve, String> {
        let (i, r) = self.rec(p, "curve")?;
        let mut v = Values::of(r);
        match r.kind.as_str() {
            "straight-curve" => {
                v.vec3()?;
                unit(v.vec3()?, "line")?;
                Ok(Curve::Line)
            }
            "ellipse-curve" => {
                let centre = self.pos(v.vec3()?);
                let normal = self.dir(v.vec3()?);
                let major = self.dir(v.vec3()?);
                let ratio = v.num()?;
                let a = self.length(major.length());
                if !positive(a) || !positive(ratio) {
                    return Err(format!("ellipse-curve {i} has a zero axis"));
                }
                let f = frame(centre, normal, major)?;
                if (ratio - 1.0).abs() <= 1e-12 {
                    Ok(Curve::Circle {
                        f,
                        r: a,
                        id: i as u64,
                    })
                } else {
                    Ok(Curve::Ellipse { f, a, b: a * ratio })
                }
            }
            other => Err(format!(
                "edge curve {} is not supported",
                shown::name(other)
            )),
        }
    }

    /// An edge sampled from its start vertex to its end vertex.
    fn edge(&mut self, p: i64) -> Result<Rc<Vec<DVec3>>, String> {
        let (i, r) = self.rec(p, "edge")?;
        if let Some(e) = self.edges.get(&i) {
            return Ok(Rc::clone(e));
        }
        let ptrs = last_ptrs(r, 4)?;
        let (vs, ve, curve) = (ptrs[0], ptrs[1], ptrs[3]);
        let sense = match first_word(r) {
            Some("forward") | None => true,
            Some("reversed") => false,
            Some(other) => {
                return Err(format!(
                    "edge {i} has sense {}",
                    shown::quoted(other, "word")
                ));
            }
        };
        let (s, e) = (self.vertex(vs)?, self.vertex(ve)?);
        let points = if curve < 0 {
            // A degenerate edge (no curve): a point, e.g. a cone's apex.
            vec![s]
        } else {
            let c = self.curve(curve)?;
            let closed = vs == ve || s.distance(e) <= 1e-9 * (1.0 + s.length());
            // The tolerance is for B-spline curves and polylines, which
            // this reader never builds.
            sample_edge(&c, s, e, sense, closed, 0.0, &mut self.circles)
                .map_err(|why| format!("edge {i} {why}"))?
        };
        let rc = Rc::new(points);
        self.edges.insert(i, Rc::clone(&rc));
        Ok(rc)
    }

    /// The loops of a face, from its first loop along `next`.
    fn loops(&mut self, first: i64) -> Result<Vec<FaceLoop>, String> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut lp = first;
        while lp >= 0 {
            if !seen.insert(lp) || seen.len() > MAX_CHAIN {
                return Err("its loops form a cycle".into());
            }
            let (_, l) = self.rec(lp, "loop")?;
            let lptrs = last_ptrs(l, 3)?;
            let (next, first_co) = (lptrs[0], lptrs[1]);
            let mut points = Vec::new();
            let mut edges = Vec::new();
            let mut apex = None;
            let mut co = first_co;
            // A coedge met twice before the chain is back at its first one
            // means the chain runs in a circle that never closes the loop:
            // stop at once rather than walk it a million times.
            let mut visited = HashSet::new();
            loop {
                if !visited.insert(co) || visited.len() > MAX_CHAIN {
                    return Err(format!(
                        "the coedges of loop {lp} do not close (coedge {co} comes back \
                         before the first, coedge {first_co})"
                    ));
                }
                let (ci, c) = self.rec(co, "coedge")?;
                let cptrs = last_ptrs(c, 4)?;
                let (co_next, edge) = (cptrs[0], cptrs[3]);
                let forward = match first_word(c) {
                    Some("forward") => true,
                    Some("reversed") => false,
                    other => {
                        return Err(format!(
                            "coedge {ci} has {} (forward or reversed expected)",
                            describe_sense(other)
                        ));
                    }
                };
                let poly = self.edge(edge)?;
                let eid = u64::try_from(edge).map_err(|_| "a coedge without an edge")?;
                edges.push(eid);
                let n = poly.len();
                if n == 1 {
                    apex = Some(poly[0]);
                }
                for k in 0..n.saturating_sub(1) {
                    let p = if forward { poly[k] } else { poly[n - 1 - k] };
                    points.push(LoopPoint { p, edge: Some(eid) });
                }
                co = co_next;
                if co == first_co {
                    break;
                }
                if co < 0 {
                    return Err(format!("coedge {ci} has no next coedge"));
                }
            }
            if points.is_empty()
                && let Some(p) = apex
            {
                // Only a degenerate edge: the loop is a point (STEP's
                // VERTEX_LOOP).
                points.push(LoopPoint { p, edge: None });
            }
            if !points.is_empty() {
                out.push(FaceLoop {
                    points,
                    outer: false,
                    edges,
                });
            }
            lp = next;
        }
        Ok(out)
    }

    /// A face's surface and the sign of its normal against the shared
    /// surface's (a cone with a negative cosine points inward, A36). Cones
    /// come with their mirrored reading, for the fit check.
    fn surface(&self, p: i64) -> Result<(Surface, f64, Option<Surface>), String> {
        let (i, r) = self.rec(p, "surface")?;
        let mut v = Values::of(r);
        match r.kind.as_str() {
            "plane-surface" => {
                let root = self.pos(v.vec3()?);
                let normal = self.dir(v.vec3()?);
                let u = self.dir(v.vec3()?);
                // forward_v / reversed_v only orders the v parameter.
                Ok((Surface::Plane(frame(root, normal, u)?), 1.0, None))
            }
            "cone-surface" => {
                let centre = self.pos(v.vec3()?);
                let normal = self.dir(v.vec3()?);
                let major = self.dir(v.vec3()?);
                let ratio = v.num()?;
                v.interval()?;
                let (sin, cos) = (v.num()?, v.num()?);
                let radius = self.length(major.length());
                if (ratio - 1.0).abs() > 1e-9 {
                    return Err(format!(
                        "cone-surface {i} has an elliptical base (ratio {ratio}): not supported"
                    ));
                }
                if !positive(radius) || !sin.is_finite() || !positive(cos.abs()) {
                    return Err(format!("cone-surface {i} is degenerate"));
                }
                let f = frame(centre, normal, major)?;
                let sign = cos.signum();
                if sin.abs() <= 1e-12 {
                    return Ok((Surface::Cylinder(f, radius), sign, None));
                }
                let semi = (sin / cos).atan();
                if semi.abs() >= FRAC_PI_2 - 1e-9 {
                    return Err(format!("cone-surface {i} has half-angle {semi} rad"));
                }
                Ok((
                    Surface::Cone(f, radius, semi),
                    sign,
                    Some(Surface::Cone(f, radius, -semi)),
                ))
            }
            other => Err(format!("surface {} is not supported", shown::name(other))),
        }
    }

    fn face(&mut self, fi: usize) -> Result<FaceMesh, String> {
        let r = self.recs.get(&fi).ok_or("the face record is missing")?;
        let ptrs = last_ptrs(r, 5)?;
        let (first_loop, surf) = (ptrs[1], ptrs[4]);
        let sense = match first_word(r) {
            Some("forward") => 1.0,
            Some("reversed") => -1.0,
            other => {
                return Err(format!(
                    "face {fi} has {} (forward or reversed expected)",
                    describe_sense(other)
                ));
            }
        };
        let (surface, sign, mirrored) = self.surface(surf)?;
        let loops = self.loops(first_loop)?;
        // The boundary must lie on the surface as read (A36).
        let points: Vec<DVec3> = loops
            .iter()
            .flat_map(|l| l.points.iter().map(|p| p.p))
            .collect();
        let size = points.iter().map(|p| p.length()).fold(1.0, f64::max);
        let tol = 1e-3_f64.max(1e-6 * size);
        let off = |s: &Surface| {
            points
                .iter()
                .map(|&p| s.eval(s.uv(p)).distance(p))
                .fold(0.0, f64::max)
        };
        let surface = if off(&surface) <= tol {
            surface
        } else if let Some(m) = mirrored.filter(|m| off(m) <= tol) {
            self.mirrored += 1;
            m
        } else {
            return Err(format!(
                "its boundary lies {:.3} mm off its surface as read",
                off(&surface)
            ));
        };
        tessellate(&surface, sense * sign, &loops, tol)
    }

    /// Faces of a body, through its lumps and shells, in order.
    fn body_faces(&self, body: &Record, notes: &mut Vec<String>) -> Result<Vec<usize>, String> {
        let mut faces = Vec::new();
        let ptrs = last_ptrs(body, 3)?;
        let mut lump = ptrs[0];
        if ptrs[1] >= 0 {
            notes.push("the file has wire geometry; only faces are shown".into());
        }
        let mut seen = HashSet::new();
        while lump >= 0 {
            if !seen.insert(lump) {
                return Err("its lumps form a cycle".into());
            }
            let (_, l) = self.rec(lump, "lump")?;
            let lp = last_ptrs(l, 3)?;
            let mut shell = lp[1];
            while shell >= 0 {
                if !seen.insert(shell) {
                    return Err("its shells form a cycle".into());
                }
                let (_, s) = self.rec(shell, "shell")?;
                let sp = last_ptrs(s, 5)?;
                if sp[1] >= 0 {
                    notes.push("the file has subshells; their faces are not read".into());
                }
                let mut face = sp[2];
                while face >= 0 {
                    if !seen.insert(face) || seen.len() > MAX_CHAIN {
                        return Err("its faces form a cycle".into());
                    }
                    let (fi, f) = self.rec(face, "face")?;
                    faces.push(fi);
                    face = last_ptrs(f, 5)?[0];
                }
                shell = sp[0];
            }
            lump = lp[0];
        }
        Ok(faces)
    }
}

/// Read a SAT file's bytes.
///
/// # Errors
/// [`SatError`] when the header or records are unreadable, the version is
/// not 7.x, there is no body, or no face is in the supported subset.
pub fn read(bytes: &[u8]) -> Result<CadPart, SatError> {
    let (version, unit_mm, start) = header(bytes)?;
    if !(700..800).contains(&version) {
        return Err(SatError::Version(version));
    }
    let mut notes = Vec::new();
    let mm = unit_mm.unwrap_or_else(|| {
        notes.push("the file does not state its unit; millimetres assumed".to_owned());
        1.0
    });
    let recs = records(bytes.get(start..).unwrap_or_default(), start)?;
    let bodies: Vec<(usize, &Record)> = recs
        .iter()
        .filter(|(_, r)| r.kind == "body")
        .map(|(i, r)| (*i, r))
        .collect();
    if bodies.is_empty() {
        return Err(SatError::NoShapes);
    }
    let mut meshes = Vec::new();
    let mut circles = BTreeMap::new();
    let mut mirrored = 0;
    for (bi, body) in bodies {
        let place = match last_ptrs(body, 3).and_then(|p| placement(&recs, p[2])) {
            Ok(p) => p,
            Err(why) => {
                meshes.push((format!("body {bi}"), Err(why)));
                continue;
            }
        };
        let mut reader = Reader {
            recs: &recs,
            mm,
            place,
            edges: HashMap::new(),
            circles: BTreeMap::new(),
            mirrored: 0,
        };
        let faces = match reader.body_faces(body, &mut notes) {
            Ok(f) => f,
            Err(why) => {
                meshes.push((format!("body {bi}"), Err(why)));
                continue;
            }
        };
        for fi in faces {
            meshes.push((format!("face {fi}"), reader.face(fi)));
        }
        mirrored += reader.mirrored;
        // Curve ids are record indices: a curve two bodies share (each
        // placed its own way) keeps the first body's circle.
        for (id, c) in reader.circles {
            circles.entry(id).or_insert(c);
        }
    }
    if mirrored > 0 {
        notes.push(format!(
            "{mirrored} cone face(s) fit their boundary only with the cone mirrored \
             (assumption A36) and were read that way"
        ));
    }
    notes.sort();
    notes.dedup();
    assemble(meshes, circles, notes, mm).map_err(|e| match e {
        AssembleError::NoSupportedFaces(why) => SatError::NoSupportedFaces(why),
        AssembleError::Mesh(m) => SatError::Mesh(m),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::sample::{Dialect, Tweaks, plate_sat, plate_sat_with};
    use super::*;
    use crate::step::sample::{HoleStyle, Plate};
    use std::f64::consts::{PI, TAU};

    fn plate() -> Plate {
        Plate {
            width: 300.0,
            depth: 200.0,
            thickness: 10.0,
            holes: vec![(60.0, 55.0, 30.0), (240.0, 150.0, 20.0)],
            style: HoleStyle::Band,
        }
    }

    /// Every triangle edge, matched by position, is used once in each
    /// direction: closed, and every face turned the same way.
    fn assert_closed_and_oriented(part: &CadPart, what: &str) {
        let key = |i: u32| {
            part.mesh.positions()[i as usize]
                .to_array()
                .map(f32::to_bits)
        };
        let mut uses: HashMap<([u32; 3], [u32; 3]), i32> = HashMap::new();
        for t in part.mesh.triangles() {
            for k in 0..3 {
                let (a, b) = (key(t[k]), key(t[(k + 1) % 3]));
                if a != b {
                    *uses.entry((a, b)).or_default() += 1;
                }
            }
        }
        let bad = uses
            .iter()
            .filter(|((a, b), n)| **n != 1 || uses.get(&(*b, *a)).copied() != Some(1))
            .count();
        assert_eq!(bad, 0, "{what}: {bad} open or misoriented edges");
    }

    fn volume(part: &CadPart) -> f64 {
        let p = part.mesh.positions();
        part.mesh
            .triangles()
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|i| p[i as usize].as_dvec3());
                a.dot(b.cross(c)) / 6.0
            })
            .sum()
    }

    #[test]
    fn a_plate_with_holes_reads_closed_with_exact_circles_in_every_dialect() {
        let pl = plate();
        let mut meshes = Vec::new();
        for dialect in [Dialect::Spec, Dialect::SpecNumbered, Dialect::Asm] {
            let text = plate_sat(&pl, dialect);
            let part = read(text.as_bytes()).unwrap();
            assert_eq!(part.faces, 6 + pl.holes.len(), "{dialect:?}");
            assert!(part.skipped.is_empty(), "{:?}", part.skipped);
            assert!(part.notes.is_empty(), "{:?}", part.notes);
            assert_closed_and_oriented(&part, &format!("{dialect:?}"));
            // Outward normals: the signed volume is the plate's less the
            // holes (inscribed polygons leave a little more material).
            let exact = pl.width * pl.depth * pl.thickness
                - pl.holes
                    .iter()
                    .map(|h| PI * (h.2 / 2.0).powi(2) * pl.thickness)
                    .sum::<f64>();
            let v = volume(&part);
            assert!(
                v > exact && v < exact * 1.001,
                "{dialect:?}: {v} vs {exact}"
            );
            // Two rims per hole; centres and radii bit-exact.
            assert_eq!(part.circles.len(), 2 * pl.holes.len());
            for &(x, y, d) in &pl.holes {
                for z in [0.0, pl.thickness] {
                    let c = part
                        .circles
                        .iter()
                        .find(|c| c.centre == DVec3::new(x, y, z))
                        .unwrap_or_else(|| panic!("no circle at {x},{y},{z}"));
                    assert_eq!(c.radius, d / 2.0);
                    assert_eq!(c.axis.z.abs(), 1.0);
                    assert!((c.sweep - TAU).abs() < 1e-12);
                }
            }
            meshes.push(part.mesh);
        }
        assert_eq!(meshes[0], meshes[1]);
        assert_eq!(meshes[0], meshes[2]);
    }

    #[test]
    fn units_scale_lengths_and_a_body_transform_places_the_part() {
        let pl = plate();
        let inch = Tweaks {
            mm_per_unit: 25.4,
            ..Tweaks::default()
        };
        let part = read(plate_sat_with(&pl, Dialect::Spec, &inch).as_bytes()).unwrap();
        let c = part
            .circles
            .iter()
            .find(|c| c.centre.z == 0.0 && c.radius == 15.0 * 25.4)
            .unwrap();
        assert_eq!(c.centre, DVec3::new(60.0 * 25.4, 55.0 * 25.4, 0.0));
        assert_eq!(part.mm_per_unit, 25.4);

        // The chapter's worked example: local z becomes world y, moved by
        // (0, 10, 0). p · R maps (x, y, z) to (x, z, −y).
        let moved = Tweaks {
            transform: Some("1 0 0 0 0 -1 0 1 0 0 10 0 1 rotate no_reflect no_shear".into()),
            ..Tweaks::default()
        };
        for dialect in [Dialect::Spec, Dialect::Asm] {
            let part = read(plate_sat_with(&pl, dialect, &moved).as_bytes()).unwrap();
            assert_closed_and_oriented(&part, "moved");
            assert!(volume(&part) > 0.0);
            let top = part
                .circles
                .iter()
                .find(|c| c.radius == 15.0 && c.centre.y > 11.0)
                .unwrap();
            assert!(
                (top.centre - DVec3::new(60.0, 20.0, -55.0)).length() < 1e-12,
                "{}",
                top.centre
            );
            assert!((top.axis.abs() - DVec3::Y).length() < 1e-12);
        }

        // A mirroring transform is refused for that body, with the reason.
        let mirror = Tweaks {
            transform: Some("1 0 0 0 1 0 0 0 -1 0 0 0 1 no_rotate reflect no_shear".into()),
            ..Tweaks::default()
        };
        let err = read(plate_sat_with(&pl, Dialect::Spec, &mirror).as_bytes()).unwrap_err();
        assert!(err.to_string().contains("mirroring"), "{err}");
    }

    #[test]
    fn an_unstated_unit_is_assumed_millimetres_and_noted() {
        let pl = plate();
        let unknown = Tweaks {
            mm_per_unit: -1.0,
            ..Tweaks::default()
        };
        let part = read(plate_sat_with(&pl, Dialect::Spec, &unknown).as_bytes()).unwrap();
        assert_eq!(part.mm_per_unit, 1.0);
        assert!(part.notes.iter().any(|n| n.contains("millimetres assumed")));
    }

    #[test]
    fn other_versions_and_broken_files_are_refused_with_the_reason() {
        let pl = plate();
        let newer = Tweaks {
            version: 21800,
            ..Tweaks::default()
        };
        let text = plate_sat_with(&pl, Dialect::Spec, &newer);
        assert_eq!(read(text.as_bytes()), Err(SatError::Version(21800)));
        let msg = SatError::Version(21800).to_string();
        assert!(msg.contains("STEP"), "{msg}");
        assert!(matches!(read(b"700 0 1 0\n"), Err(SatError::Header(_))));
        assert!(matches!(read(b""), Err(SatError::Header(_))));
        assert_eq!(
            read(b"700 0 1 0\n4 none 3 7.0 3 now\n1 1e-06 1e-10\nEnd-of-ACIS-data\n"),
            Err(SatError::NoShapes)
        );
        assert!(matches!(
            read(b"700 0 1 0\nx\n1 1e-06 1e-10\nbody $-1 @99 short #"),
            Err(SatError::Syntax(_))
        ));
        // Truncated topology: every face fails, none panics.
        let full = plate_sat(&pl, Dialect::Spec);
        let cut = &full[..full.len() / 2];
        match read(cut.as_bytes()) {
            Err(SatError::NoSupportedFaces(why)) => assert!(!why.is_empty()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_face_on_an_unsupported_surface_is_skipped_and_the_rest_read() {
        let pl = plate();
        let spline = Tweaks {
            spline_top: true,
            ..Tweaks::default()
        };
        let part = read(plate_sat_with(&pl, Dialect::Spec, &spline).as_bytes()).unwrap();
        assert_eq!(part.faces, 5 + pl.holes.len());
        assert_eq!(part.skipped.len(), 1, "{:?}", part.skipped);
        assert!(
            part.skipped[0].contains("spline-surface is not supported"),
            "{:?}",
            part.skipped
        );
        // The rims are still exact: the hole walls carry them.
        assert_eq!(part.circles.len(), 2 * pl.holes.len());
    }

    #[test]
    fn a_boundary_off_its_surface_skips_the_face() {
        let pl = plate();
        let lifted = Tweaks {
            top_plane_z: Some(pl.thickness + 1.0),
            ..Tweaks::default()
        };
        let part = read(plate_sat_with(&pl, Dialect::Spec, &lifted).as_bytes()).unwrap();
        assert_eq!(part.skipped.len(), 1, "{:?}", part.skipped);
        assert!(
            part.skipped[0].contains("1.000 mm off its surface"),
            "{:?}",
            part.skipped
        );
    }

    /// The E2E sample `e2e/samples/plasma-plate.sat` is this generator's
    /// output (the north-star plate, AutoCAD's layout); set
    /// `OPENSTATION_BLESS=1` to rewrite it after a deliberate change.
    #[test]
    fn committed_sample_plate_matches_the_generator() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../e2e/samples/plasma-plate.sat");
        let plate = Plate {
            style: HoleStyle::Band,
            ..crate::step::sample::plasma_plate()
        };
        let want = plate_sat(&plate, Dialect::Asm);
        if std::env::var_os("OPENSTATION_BLESS").is_some() {
            std::fs::write(&path, &want).unwrap();
        }
        let got = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            got == want,
            "{} is stale: rerun with OPENSTATION_BLESS=1",
            path.display()
        );
        let part = read(got.as_bytes()).unwrap();
        assert_eq!(part.circles.len(), 8);
        assert_closed_and_oriented(&part, "sample");
    }

    #[test]
    fn counted_strings_sequence_numbers_and_attributes_tokenize() {
        let recs = records(
            b"-0 body $1 -1 $-1 $2 $-1 $-1 #\n\
              -1 name_attrib-gen-attrib $-1 -1 $-1 $-1 $0 @8 a #b {c} 2 #\n\
              -2 lump $-1 -1 $-1 $-1 $-1 $0 #\nEnd-of-ACIS-data\nbody $-1 #",
            0,
        )
        .unwrap();
        assert_eq!(recs.len(), 3);
        assert_eq!(recs[&1].toks[5], Tok::Str("a #b {c}".into()));
        assert_eq!(recs[&1].toks[6], Tok::Num(2.0));
        assert_eq!(last_ptrs(&recs[&2], 3).unwrap(), vec![-1, -1, 0]);
        assert_eq!(last_ptrs(&recs[&0], 3).unwrap(), vec![2, -1, -1]);
        assert!(matches!(records(b"$1 2 #", 0), Err(SatError::Syntax(_))));
    }
}
