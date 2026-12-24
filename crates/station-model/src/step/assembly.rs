//! STEP assemblies: the shapes a file holds and where each one is placed.
//!
//! [`read_assembly`] follows the file's product structure (ISO/TS
//! 10303-1345 Annex F, as quoted in docs/plan/m2-step.md, Facts 19-25):
//!
//! - every product definition with a shape that is no component of another
//!   one is a root;
//! - a component is placed by a `REPRESENTATION_RELATIONSHIP_WITH_
//!   TRANSFORMATION` whose transformation is an `ITEM_DEFINED_
//!   TRANSFORMATION` between two `AXIS2_PLACEMENT_3D`s (F.2.3), tied to
//!   its occurrence by a `CONTEXT_DEPENDENT_SHAPE_REPRESENTATION`, or by a
//!   `MAPPED_ITEM` (F.2.2) — among a reached representation's own items,
//!   or alone in the shape of one of its occurrences;
//! - a plain shape representation relationship ties two representations
//!   of one shape (the product's shape and its B-rep), with the guards of
//!   U2 in the brief.
//!
//! Each distinct shape is read once, by a reader of its own: its own
//! units and stated accuracy (its representation context's), its own edge
//! and circle caches, its faces in ascending id order. A file whose
//! product structure reaches none of its shells (or that has none) is read
//! as before: every shell in the file's own coordinates.
//!
//! Mapped items of presentation representations (draughting models) are
//! never followed: only representations reached from product shapes are
//! looked at.

use super::part21::{self, Exchange, Instance, Param, Record};
use super::{
    CadPart, ContextUnits, Frame, Reader, ShapeFailure, ShapeUnits, StepError, boundary_tolerance,
    context_units, list, part_size, read_every_shell, read_shape, reference, shell_faces,
    stated_uncertainty, tolerance_for, units,
};
use crate::mesh::{CircleFeature, Mesh, MeshError};
use glam::{DMat3, DVec3, Vec3};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Deepest nesting of assemblies followed (OpenStation's number).
const MAX_DEPTH: usize = 32;
/// Most parts and sub-assemblies placed in one file (OpenStation's
/// number): each use of a sub-assembly is walked again, so a small file
/// can describe exponentially many uses; past this the rest are left out.
const MAX_PLACED: usize = 100_000;
/// The name of the instance that shows the shells no product places.
const UNPLACED: &str = "Unplaced shapes";
/// The note for a plain shape relationship that the guards refuse.
const PARTS_LINK: &str =
    "a shape relationship between two parts' shapes without a placement is ignored";
/// The note for a plain shape relationship across length units.
const UNITS_LINK: &str =
    "a shape relationship between representations in different length units is ignored";

// ---- Placements ----------------------------------------------------------------

/// A rigid placement in millimetres: it takes a shape's own coordinates
/// into the coordinates of the file's root assembly, `rotation · p +
/// translation`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// A proper rotation (determinant 1).
    pub rotation: DMat3,
    /// Millimetres.
    pub translation: DVec3,
}

impl Placement {
    /// No move at all.
    pub const IDENTITY: Self = Self {
        rotation: DMat3::IDENTITY,
        translation: DVec3::ZERO,
    };

    /// Whether this is exactly [`Placement::IDENTITY`].
    #[must_use]
    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }

    /// The point `p` (shape coordinates) in root coordinates.
    #[must_use]
    pub fn point(&self, p: DVec3) -> DVec3 {
        self.rotation * p + self.translation
    }

    /// The direction `v` (shape coordinates) in root coordinates.
    #[must_use]
    pub fn vector(&self, v: DVec3) -> DVec3 {
        self.rotation * v
    }

    /// `inner` (a placement inside this one's shape) followed by this
    /// one: `R = R·R_inner`, `t = t + R·t_inner`.
    #[must_use]
    pub fn compose(&self, inner: &Self) -> Self {
        Self {
            rotation: self.rotation * inner.rotation,
            translation: self.translation + self.rotation * inner.translation,
        }
    }

    /// The transformation that takes the placement `source` onto the
    /// placement `target`: with M(A) taking coordinates local to A into
    /// its representation's, T = M(target) · M(source)⁻¹, so
    /// `R = R_t · R_sᵀ` and `t = o_t − R · o_s`.
    ///
    /// ASSUMPTION (STEP assemblies, U1 in docs/plan/m2-step.md): the
    /// formula is derived — ISO 10303-43 4.4.10 says one item "is the
    /// result of applying the transformation operator to the other",
    /// ISO/TS 10303-1027 names transform_item_1 the source and
    /// transform_item_2 the target, and the mapping of a mapped item is
    /// "determined from the mapping origin and the mapping target"; none
    /// prints a matrix. Not checked against an assembly from a commercial
    /// CAD system: if the direction were the inverse, a turned part would
    /// land mirrored about its placement.
    pub(crate) fn between(source: &Frame, target: &Frame) -> Self {
        let rs = DMat3::from_cols(source.x, source.y, source.z);
        let rt = DMat3::from_cols(target.x, target.y, target.z);
        let rotation = rt * rs.transpose();
        Self {
            rotation,
            translation: target.o - rotation * source.o,
        }
    }
}

/// One placed use of a shape.
#[derive(Debug, Clone, PartialEq)]
pub struct CadInstance {
    /// The part's name: its product's (PRODUCT.name), made unique in the
    /// assembly with " 2", " 3", … in the order the parts are met.
    pub name: String,
    /// The names of the assemblies it sits in, outermost first.
    pub path: Vec<String>,
    /// The index of its shape in [`CadAssembly::shapes`].
    pub shape: usize,
    /// Where the shape goes.
    pub placement: Placement,
}

/// A STEP file read as its distinct shapes and their placed uses.
#[derive(Debug, Clone, PartialEq)]
pub struct CadAssembly {
    /// The root product's name ("Part" when the file names none).
    pub name: String,
    /// Each distinct shape once, in its own coordinates (millimetres).
    pub shapes: Vec<CadPart>,
    /// Every placed use of a shape, in the order the assembly lists them.
    pub instances: Vec<CadInstance>,
    /// Everything worth showing the user about the import: units assumed,
    /// placements not applied, links ignored, and each shape's own notes.
    pub notes: Vec<String>,
    /// Faces left out, each with the reason, once per shape.
    pub skipped: Vec<String>,
    /// Millimetres per length unit of the root's representation context.
    pub mm_per_unit: f64,
}

impl CadAssembly {
    /// Every placed shape as one part. A file with one shape used once at
    /// no placement is that shape, as it reads alone; otherwise each use
    /// is moved to its placement and all are merged ([`merge_parts`]),
    /// with a note saying so.
    ///
    /// # Errors
    /// [`StepError::Mesh`] when the merged geometry breaks a mesh
    /// invariant; [`StepError::NoShapes`] when there is nothing to merge.
    pub fn into_part(self) -> Result<CadPart, StepError> {
        let Self {
            shapes,
            instances,
            mut notes,
            skipped,
            mm_per_unit,
            ..
        } = self;
        if let [one] = instances.as_slice()
            && one.placement.is_identity()
        {
            let mut part = shapes
                .into_iter()
                .nth(one.shape)
                .ok_or(StepError::NoShapes)?;
            part.notes = notes;
            part.skipped = skipped;
            return Ok(part);
        }
        if instances.is_empty() {
            return Err(StepError::NoShapes);
        }
        notes.push(match instances.len() {
            1 => "the part is shown at its assembly placement".to_owned(),
            n => format!("{n} parts merged with their assembly placements"),
        });
        let mut parts = Vec::with_capacity(instances.len());
        for i in &instances {
            let shape = shapes.get(i.shape).ok_or(StepError::NoShapes)?;
            parts.push(shape.transformed(&i.placement).map_err(StepError::Mesh)?);
        }
        let mut part = merge_parts(parts, notes, mm_per_unit).map_err(StepError::Mesh)?;
        part.skipped = skipped;
        Ok(part)
    }
}

impl CadPart {
    /// This part moved by `p`: each `f32` position taken through `f64`,
    /// `R·p + t`, and back; circles moved in `f64` (centre `R·c + t`, axis
    /// `R·a`). Triangles and outline keep their indices, so one part's
    /// shared edges stay shared. The identity gives an exact copy.
    ///
    /// # Errors
    /// [`MeshError`] when a moved position is not finite.
    pub fn transformed(&self, p: &Placement) -> Result<Self, MeshError> {
        if p.is_identity() {
            return Ok(self.clone());
        }
        let positions: Vec<Vec3> = self
            .mesh
            .positions()
            .iter()
            .map(|q| p.point(q.as_dvec3()).as_vec3())
            .collect();
        let mut mesh = Mesh::new(positions, self.mesh.triangles().to_vec())?;
        if let Some(outline) = self.mesh.outline() {
            mesh = mesh.with_outline(outline.to_vec())?;
        }
        Ok(Self {
            mesh,
            circles: self
                .circles
                .iter()
                .map(|c| CircleFeature {
                    centre: p.point(c.centre),
                    axis: p.vector(c.axis),
                    ..*c
                })
                .collect(),
            faces: self.faces,
            skipped: self.skipped.clone(),
            notes: self.notes.clone(),
            mm_per_unit: self.mm_per_unit,
        })
    }
}

/// Several parts as one: meshes and outlines one after another, circles
/// side by side (circles of different parts are never merged, even where
/// they coincide), faces summed, each skipped face once (the uses of one
/// shape list the same faces), the given `notes`, and the given
/// `mm_per_unit` — the root context's ([`CadAssembly::mm_per_unit`]),
/// which no part can tell: each part keeps its own shape's.
///
/// # Errors
/// [`MeshError`] when the parts together have more vertices than a `u32`
/// index can address.
pub fn merge_parts(
    parts: Vec<CadPart>,
    notes: Vec<String>,
    mm_per_unit: f64,
) -> Result<CadPart, MeshError> {
    let mut positions: Vec<Vec3> = Vec::new();
    let mut triangles: Vec<[u32; 3]> = Vec::new();
    let mut outline: Vec<[u32; 2]> = Vec::new();
    let mut outlined = false;
    let mut circles = Vec::new();
    let mut faces = 0;
    let mut skipped: Vec<String> = Vec::new();
    for part in parts {
        let base = u32::try_from(positions.len())
            .map_err(|_| MeshError::TooManyVertices(positions.len()))?;
        positions.extend_from_slice(part.mesh.positions());
        triangles.extend(part.mesh.triangles().iter().map(|t| t.map(|i| i + base)));
        outlined |= part.mesh.outline().is_some();
        // The part's cached edges, read in place (no copy of the list).
        outline.extend(
            part.mesh
                .display_edges()
                .iter()
                .map(|e| e.map(|i| i + base)),
        );
        circles.extend(part.circles);
        faces += part.faces;
        for s in part.skipped {
            if !skipped.contains(&s) {
                skipped.push(s);
            }
        }
    }
    let mut mesh = Mesh::new(positions, triangles)?;
    if outlined {
        mesh = mesh.with_outline(outline)?;
    }
    Ok(CadPart {
        mesh,
        circles,
        faces,
        skipped,
        notes,
        mm_per_unit,
    })
}

// ---- Reading -------------------------------------------------------------------

/// Read a STEP file's text as its shapes and their placements.
///
/// # Errors
/// [`StepError`] when the file is not Part 21, holds no shells, or no face
/// of any shape is in the supported subset.
pub fn read_assembly(text: &str) -> Result<CadAssembly, StepError> {
    let ex = part21::parse(text)?;
    if shell_faces(&ex).is_empty() {
        return Err(StepError::NoShapes);
    }
    let mut file_notes = Vec::new();
    let file = units(&ex, &mut file_notes);
    let mut link_notes = Vec::new();
    let graph = Graph::build(&ex, file, &mut link_notes);
    let mut walk = graph.walk();
    if walk.planned.is_empty() {
        return read_flat(&ex, graph.first_product_name());
    }

    // Shells no product reaches stay visible, where the file has them.
    let unplaced: Vec<u64> = ex
        .ids_of("CLOSED_SHELL")
        .chain(ex.ids_of("OPEN_SHELL"))
        .filter(|s| !walk.reached.contains(s))
        .collect();
    let faces = faces_of(&ex, &unplaced);
    if !faces.is_empty() {
        walk.file_units_used = true;
        push_note(
            &mut walk.notes,
            format!(
                "{} shell(s) belong to no part of the assembly; they are shown in the file's own \
                 coordinates as \"{UNPLACED}\"",
                unplaced.len()
            ),
        );
        let shape = walk.shapes.len();
        walk.shapes.push(ShapeSpec {
            name: UNPLACED.to_owned(),
            faces,
            units: ShapeUnits {
                mm: file.0,
                rad: file.1,
                tol: boundary_tolerance(&ex, file.0),
            },
        });
        walk.planned.push(Planned {
            name: UNPLACED.to_owned(),
            path: Vec::new(),
            shape,
            placement: Placement::IDENTITY,
        });
    }

    // Each shape once, by a reader of its own.
    let mut read: Vec<Option<CadPart>> = Vec::with_capacity(walk.shapes.len());
    let mut skipped = Vec::new();
    let mut why = Vec::new();
    for spec in &walk.shapes {
        match read_shape(&ex, &spec.faces, spec.units, Vec::new()) {
            Ok(part) => {
                skipped.extend(part.skipped.iter().cloned());
                read.push(Some(part));
            }
            Err(ShapeFailure::NoSupportedFaces {
                why: reasons,
                skipped: faces,
            }) => {
                skipped.extend(faces);
                why.extend(reasons);
                read.push(None);
            }
            Err(ShapeFailure::Mesh(m)) => return Err(StepError::Mesh(m)),
        }
    }
    if read.iter().all(Option::is_none) {
        why.sort();
        why.dedup();
        return Err(StepError::NoSupportedFaces(why));
    }

    let mut notes = Vec::new();
    if walk.file_units_used {
        notes.extend(file_notes);
    }
    for n in link_notes
        .into_iter()
        .chain(std::mem::take(&mut walk.notes))
    {
        push_note(&mut notes, n);
    }
    // Shapes keep their order; those with no face read drop out.
    let mut index: Vec<Option<usize>> = Vec::with_capacity(read.len());
    let mut shapes = Vec::new();
    let mut names = Vec::new();
    for (part, spec) in read.into_iter().zip(&walk.shapes) {
        index.push(part.is_some().then_some(shapes.len()));
        match part {
            Some(part) => {
                shapes.push(part);
                names.push(spec.name.clone());
            }
            None => push_note(
                &mut notes,
                format!(
                    "{}: no face of its shape could be read; it is left out",
                    spec.name
                ),
            ),
        }
    }
    for (part, name) in shapes.iter().zip(&names) {
        for n in &part.notes {
            if shapes.len() > 1 {
                push_note(&mut notes, format!("{name}: {n}"));
            } else {
                push_note(&mut notes, n.clone());
            }
        }
    }
    let mut taken: HashSet<String> = HashSet::new();
    let mut next: HashMap<String, usize> = HashMap::new();
    let mut instances = Vec::new();
    for p in walk.planned {
        let Some(shape) = index.get(p.shape).copied().flatten() else {
            continue;
        };
        instances.push(CadInstance {
            name: unique_name(&p.name, &mut taken, &mut next),
            path: p.path,
            shape,
            placement: p.placement,
        });
    }
    Ok(CadAssembly {
        name: walk.root_name.unwrap_or_else(|| {
            instances
                .first()
                .map_or("Part", |i| i.name.as_str())
                .to_owned()
        }),
        mm_per_unit: walk
            .root_mm
            .unwrap_or_else(|| shapes.first().map_or(file.0, |s| s.mm_per_unit)),
        shapes,
        instances,
        notes,
        skipped,
    })
}

/// The file read without its product structure ([`read_every_shell`]):
/// one shape, used once, where it is.
fn read_flat(ex: &Exchange, name: Option<String>) -> Result<CadAssembly, StepError> {
    let part = read_every_shell(ex)?;
    let name = name.unwrap_or_else(|| "Part".to_owned());
    Ok(CadAssembly {
        instances: vec![CadInstance {
            name: name.clone(),
            path: Vec::new(),
            shape: 0,
            placement: Placement::IDENTITY,
        }],
        name,
        notes: part.notes.clone(),
        skipped: part.skipped.clone(),
        mm_per_unit: part.mm_per_unit,
        shapes: vec![part],
    })
}

/// `name`, or `name 2`, `name 3`, … — the first not yet taken.
///
/// ASSUMPTION (STEP assemblies, U3 in docs/plan/m2-step.md): OpenStation's
/// way of telling repeated parts apart, not a STEP rule.
///
/// `next` remembers, per name, the number to try first, so many uses of
/// one part are named in linear time.
fn unique_name(
    name: &str,
    taken: &mut HashSet<String>,
    next: &mut HashMap<String, usize>,
) -> String {
    let mut n = next.get(name).copied().unwrap_or(1);
    let mut candidate = if n == 1 {
        name.to_owned()
    } else {
        format!("{name} {n}")
    };
    while taken.contains(&candidate) {
        n += 1;
        candidate = format!("{name} {n}");
    }
    next.insert(name.to_owned(), n + 1);
    taken.insert(candidate.clone());
    candidate
}

fn push_note(notes: &mut Vec<String>, note: String) {
    if !notes.contains(&note) {
        notes.push(note);
    }
}

/// A string attribute, when it is set and not blank.
fn text(r: &Record, i: usize) -> Option<String> {
    match r.param(i)? {
        Param::Str(s) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    }
}

/// Every instance reference among an instance's attributes, lists
/// included, in order.
fn refs_in(inst: &Instance) -> Vec<u64> {
    fn walk(p: &Param, out: &mut Vec<u64>) {
        match p {
            Param::Ref(id) => out.push(*id),
            Param::List(items) | Param::Typed(_, items) => {
                for item in items {
                    walk(item, out);
                }
            }
            _ => {}
        }
    }
    let records: &[Record] = match inst {
        Instance::Simple(r) => std::slice::from_ref(r),
        Instance::Complex(parts) => parts,
    };
    let mut out = Vec::new();
    for r in records {
        for p in &r.params {
            walk(p, &mut out);
        }
    }
    out
}

fn is_shell(inst: &Instance) -> bool {
    inst.simple()
        .is_some_and(|r| r.name == "CLOSED_SHELL" || r.name == "OPEN_SHELL")
}

/// The shells one item of a shape representation stands for: the item
/// itself when it is a `CLOSED_SHELL` / `OPEN_SHELL` (the shells the
/// reader has always read), else every shell a solid or shell-based
/// surface model refers to.
///
/// ASSUMPTION (STEP assemblies): the shells of `MANIFOLD_SOLID_BREP`,
/// `FACETED_BREP`, `BREP_WITH_VOIDS` and `SHELL_BASED_SURFACE_MODEL` are
/// found among all their references rather than by attribute position
/// (their attribute orders were not opened), and an `ORIENTED_CLOSED_
/// SHELL` / `ORIENTED_OPEN_SHELL` among them stands for the shell it
/// refers to, read as written — as the reader has always read every
/// shell of the file.
fn shells_of_item(ex: &Exchange, item: u64, out: &mut Vec<u64>) {
    const SOLIDS: [&str; 4] = [
        "MANIFOLD_SOLID_BREP",
        "FACETED_BREP",
        "BREP_WITH_VOIDS",
        "SHELL_BASED_SURFACE_MODEL",
    ];
    const ORIENTED: [&str; 2] = ["ORIENTED_CLOSED_SHELL", "ORIENTED_OPEN_SHELL"];
    let Some(inst) = ex.get(item) else { return };
    if is_shell(inst) {
        out.push(item);
        return;
    }
    if !SOLIDS.iter().any(|n| inst.part(n).is_some()) {
        return;
    }
    for id in refs_in(inst) {
        let Some(target) = ex.get(id) else { continue };
        if is_shell(target) {
            out.push(id);
        } else if ORIENTED.iter().any(|n| target.part(n).is_some()) {
            out.extend(
                refs_in(target)
                    .into_iter()
                    .filter(|r| ex.get(*r).is_some_and(is_shell)),
            );
        }
    }
}

/// The faces of `shells`, each once, in ascending id order (as
/// [`shell_faces`] lists them for the whole file).
fn faces_of(ex: &Exchange, shells: &[u64]) -> Vec<u64> {
    let mut faces: Vec<u64> = shells
        .iter()
        .filter_map(|s| ex.record(*s))
        .flat_map(|r| list(r, 1).iter().filter_map(Param::as_ref_id))
        .collect();
    faces.sort_unstable();
    faces.dedup();
    faces
}

/// The diagonal of the bounds of every `CARTESIAN_POINT` the `faces` refer
/// to, directly or through their bounds, edges, vertices, curves and
/// surfaces, in the shape's own numbers (0 when there is none): the
/// shape's own size, where [`super::point_spread`] measures the whole
/// file, placements and other parts (in other units) included.
fn shape_spread(ex: &Exchange, faces: &[u64]) -> f64 {
    let mut seen: HashSet<u64> = HashSet::new();
    let mut stack: Vec<u64> = faces.to_vec();
    let mut bounds: Option<(DVec3, DVec3)> = None;
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(inst) = ex.get(id) else { continue };
        if let Some(r) = inst.simple().filter(|r| r.name == "CARTESIAN_POINT") {
            let c: Vec<f64> = list(r, 1).iter().filter_map(Param::as_num).collect();
            if let [x, y, z] = c[..] {
                let p = DVec3::new(x, y, z);
                if p.is_finite() {
                    bounds = Some(bounds.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))));
                }
            }
            continue;
        }
        stack.extend(refs_in(inst).into_iter().filter(|r| !seen.contains(r)));
    }
    bounds.map_or(0.0, |(lo, hi)| lo.distance(hi))
}

/// The parts of a `MAPPED_ITEM`: its representation map's mapping_origin
/// and mapped_representation, and its mapping_target (`mapped_item`:
/// name, mapping_source, mapping_target; `representation_map`:
/// mapping_origin, mapped_representation — Fact 20; the partial record of
/// a complex instance holds no name).
fn mapped_item(ex: &Exchange, item: u64) -> Option<(u64, u64, u64)> {
    let inst = ex.get(item)?;
    let r = inst.part("MAPPED_ITEM")?;
    let first = usize::from(matches!(inst, Instance::Simple(_)));
    let (source, target) = (reference(r, first)?, reference(r, first + 1)?);
    let map = ex.get(source)?.part("REPRESENTATION_MAP")?;
    Some((reference(map, 0)?, reference(map, 1)?, target))
}

fn is_operator(ex: &Exchange, id: u64) -> bool {
    ex.get(id).is_some_and(|i| {
        i.part("CARTESIAN_TRANSFORMATION_OPERATOR_3D").is_some()
            || i.part("CARTESIAN_TRANSFORMATION_OPERATOR").is_some()
    })
}

/// A representation's attributes: name, items, context_of_items
/// (`representation`, Fact 19), from a simple instance or from the
/// `REPRESENTATION` record of a complex one.
#[derive(Debug, Clone, Default)]
struct Rep {
    name: Option<String>,
    items: Vec<u64>,
    ctx: Option<u64>,
}

fn read_rep(ex: &Exchange, id: u64) -> Option<Rep> {
    let inst = ex.get(id)?;
    let r = match inst {
        Instance::Simple(r) => r,
        Instance::Complex(_) => inst.part("REPRESENTATION")?,
    };
    Some(Rep {
        name: text(r, 0),
        items: list(r, 1).iter().filter_map(Param::as_ref_id).collect(),
        ctx: reference(r, 2),
    })
}

/// One `NEXT_ASSEMBLY_USAGE_OCCURRENCE`: id, name, description,
/// relating_product_definition (the assembly), related_product_definition
/// (the component), … (Facts 19, 21).
struct Occurrence {
    id: u64,
    /// Its name, else its id.
    label: Option<String>,
    parent: u64,
    child: u64,
}

/// One representation relationship with transformation: the component's
/// representation `child` (rep_1) placed in the assembly's `parent`
/// (rep_2) by `operator` (Facts 20, 21).
struct Link {
    id: u64,
    child: u64,
    parent: u64,
    operator: Option<u64>,
    /// The occurrence a context-dependent shape representation ties it
    /// to.
    occurrence: Option<u64>,
}

/// Why a placement is not applied.
enum NotPlaced {
    /// A transformation operator (U7 in the brief).
    Operator,
    /// The placements could not be read: why.
    Unreadable(String),
}

/// The units a representation's shape is read in.
struct RepUnits {
    mm: f64,
    rad: f64,
    uncertainty_mm: Option<f64>,
    /// Its context declares no length unit: the file-wide one is used.
    from_file: bool,
}

/// The product structure of a file, indexed once.
struct Graph<'a> {
    ex: &'a Exchange,
    /// The file-wide millimetres and radians per unit ([`units`]), for
    /// representations whose context declares none.
    file: (f64, f64),
    /// The most lenient distance uncertainty the file states
    /// ([`stated_uncertainty`]), mm: for a shape no representation of
    /// whose shape group states one.
    file_uncertainty: Option<f64>,
    reps: HashMap<u64, Rep>,
    shells: HashMap<u64, Vec<u64>>,
    contexts: HashMap<u64, ContextUnits>,
    /// Each representation's group (representations of one shape): the
    /// smallest representation id of the group.
    group: HashMap<u64, u64>,
    members: BTreeMap<u64, Vec<u64>>,
    /// Product definition → its shape representations.
    pd_reps: BTreeMap<u64, Vec<u64>>,
    rep_pds: HashMap<u64, BTreeSet<u64>>,
    /// Occurrence → the representations of its own shape (F.2.2).
    nauo_reps: HashMap<u64, Vec<u64>>,
    occurrences: Vec<Occurrence>,
    occurrence_at: HashMap<u64, usize>,
    occurrences_of: HashMap<u64, Vec<usize>>,
    links: Vec<Link>,
    links_from: HashMap<u64, Vec<usize>>,
}

/// One product (or representation) being placed.
struct Node {
    groups: Vec<u64>,
    pd: Option<u64>,
    name: String,
}

/// What lies on the way from the root to the node being placed.
#[derive(Default)]
struct Trail {
    path: Vec<String>,
    groups: Vec<u64>,
    pds: Vec<u64>,
}

/// One shape to read.
struct ShapeSpec {
    name: String,
    faces: Vec<u64>,
    units: ShapeUnits,
}

/// One placed use of a shape, before the shapes are read.
struct Planned {
    name: String,
    path: Vec<String>,
    shape: usize,
    placement: Placement,
}

/// The walk's results.
#[derive(Default)]
struct Walk {
    planned: Vec<Planned>,
    shapes: Vec<ShapeSpec>,
    /// (shells, mm bits, rad bits, uncertainty bits) → shape.
    keys: HashMap<(Vec<u64>, u64, u64, u64), usize>,
    notes: Vec<String>,
    reached: HashSet<u64>,
    /// Parts and sub-assemblies entered so far ([`MAX_PLACED`]).
    entered: usize,
    /// [`MAX_PLACED`] was reached (and said).
    capped: bool,
    file_units_used: bool,
    root_name: Option<String>,
    root_mm: Option<f64>,
}

/// The groups of representations while plain relationships join them:
/// each representation's parent ([`find`]), each group's members and the
/// product definitions whose shape is in it (both under the group's root).
struct Sets {
    parent: HashMap<u64, u64>,
    members: HashMap<u64, Vec<u64>>,
    pds: HashMap<u64, BTreeSet<u64>>,
}

fn find(parent: &mut HashMap<u64, u64>, x: u64) -> u64 {
    let mut x = x;
    loop {
        let p = *parent.entry(x).or_insert(x);
        if p == x {
            return x;
        }
        let grand = *parent.entry(p).or_insert(p);
        parent.insert(x, grand);
        x = grand;
    }
}

impl<'a> Graph<'a> {
    fn build(ex: &'a Exchange, file: (f64, f64), notes: &mut Vec<String>) -> Self {
        let mut pd_ids: HashSet<u64> = HashSet::new();
        let mut definition_of: HashMap<u64, u64> = HashMap::new();
        let mut sdrs: Vec<(u64, u64)> = Vec::new();
        let mut cdsrs: Vec<(u64, u64)> = Vec::new();
        let mut plain: Vec<(u64, u64)> = Vec::new();
        let mut links: Vec<Link> = Vec::new();
        let mut occurrences: Vec<Occurrence> = Vec::new();
        for (&id, inst) in &ex.instances {
            if let Some(rrwt) = inst.part("REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION") {
                // Simple: name, description, rep_1, rep_2,
                // transformation_operator. Complex: the
                // REPRESENTATION_RELATIONSHIP record holds the first four,
                // the RRWT record the operator.
                let (relation, at) = match inst {
                    Instance::Simple(_) => (Some(rrwt), 4),
                    Instance::Complex(_) => (inst.part("REPRESENTATION_RELATIONSHIP"), 0),
                };
                if let Some(rel) = relation
                    && let (Some(child), Some(parent)) = (reference(rel, 2), reference(rel, 3))
                {
                    links.push(Link {
                        id,
                        child,
                        parent,
                        operator: reference(rrwt, at),
                        occurrence: None,
                    });
                }
                continue;
            }
            // A plain relationship (name, description, rep_1, rep_2): a
            // simple REPRESENTATION_RELATIONSHIP or SHAPE_REPRESENTATION_
            // RELATIONSHIP, or a complex instance of those two only — any
            // other kind of relationship among its records (definitional,
            // constructive geometry …) is no "same shape" link.
            const PLAIN: [&str; 2] = [
                "REPRESENTATION_RELATIONSHIP",
                "SHAPE_REPRESENTATION_RELATIONSHIP",
            ];
            if inst.names().all(|n| PLAIN.contains(&n))
                && let Some(rel) = inst.part(PLAIN[0]).or_else(|| inst.part(PLAIN[1]))
            {
                if let (Some(a), Some(b)) = (reference(rel, 2), reference(rel, 3)) {
                    plain.push((a, b));
                }
                continue;
            }
            let Some(r) = inst.simple() else { continue };
            match r.name.as_str() {
                "PRODUCT_DEFINITION" => {
                    pd_ids.insert(id);
                }
                "PRODUCT_DEFINITION_SHAPE" | "PROPERTY_DEFINITION" => {
                    if let Some(d) = reference(r, 2) {
                        definition_of.insert(id, d);
                    }
                }
                "SHAPE_DEFINITION_REPRESENTATION" => {
                    if let (Some(pds), Some(rep)) = (reference(r, 0), reference(r, 1)) {
                        sdrs.push((pds, rep));
                    }
                }
                "CONTEXT_DEPENDENT_SHAPE_REPRESENTATION" => {
                    if let (Some(rel), Some(pds)) = (reference(r, 0), reference(r, 1)) {
                        cdsrs.push((rel, pds));
                    }
                }
                "NEXT_ASSEMBLY_USAGE_OCCURRENCE" => {
                    if let (Some(parent), Some(child)) = (reference(r, 3), reference(r, 4)) {
                        pd_ids.insert(parent);
                        pd_ids.insert(child);
                        occurrences.push(Occurrence {
                            id,
                            label: text(r, 1).or_else(|| text(r, 0)),
                            parent,
                            child,
                        });
                    }
                }
                _ => {}
            }
        }
        let occurrence_at: HashMap<u64, usize> = occurrences
            .iter()
            .enumerate()
            .map(|(k, o)| (o.id, k))
            .collect();

        // Shapes of product definitions count; shapes of occurrences are
        // the F.2.2 layout; shapes of anything else (shape aspects …) are
        // not part shapes.
        let mut pd_reps: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
        let mut rep_pds: HashMap<u64, BTreeSet<u64>> = HashMap::new();
        let mut nauo_reps: HashMap<u64, Vec<u64>> = HashMap::new();
        for (pds, rep) in sdrs {
            let Some(&def) = definition_of.get(&pds) else {
                continue;
            };
            if pd_ids.contains(&def) {
                pd_reps.entry(def).or_default().push(rep);
                rep_pds.entry(rep).or_default().insert(def);
            } else if occurrence_at.contains_key(&def) {
                nauo_reps.entry(def).or_default().push(rep);
            }
        }
        let link_at: HashMap<u64, usize> =
            links.iter().enumerate().map(|(k, l)| (l.id, k)).collect();
        for (rel, pds) in cdsrs {
            if let Some(&def) = definition_of.get(&pds)
                && occurrence_at.contains_key(&def)
                && let Some(link) = link_at.get(&rel).and_then(|&k| links.get_mut(k))
            {
                link.occurrence = Some(def);
            }
        }

        // Every representation the structure names, and those its mapped
        // items map.
        let mut known: BTreeSet<u64> = pd_reps
            .values()
            .chain(nauo_reps.values())
            .flatten()
            .copied()
            .chain(links.iter().flat_map(|l| [l.child, l.parent]))
            .chain(plain.iter().flat_map(|&(a, b)| [a, b]))
            .collect();
        let mut queue: Vec<u64> = known.iter().copied().collect();
        let mut mapped_pairs: Vec<(u64, u64)> = Vec::new();
        let mut reps: HashMap<u64, Rep> = HashMap::new();
        while let Some(id) = queue.pop() {
            let Some(rep) = read_rep(ex, id) else {
                continue;
            };
            for &item in &rep.items {
                if let Some((_, mapped, _)) = mapped_item(ex, item) {
                    mapped_pairs.push((mapped, id));
                    if known.insert(mapped) {
                        queue.push(mapped);
                    }
                }
            }
            reps.insert(id, rep);
        }
        let mut shells: HashMap<u64, Vec<u64>> = HashMap::new();
        let mut contexts: HashMap<u64, ContextUnits> = HashMap::new();
        for (&id, rep) in &reps {
            let mut found = Vec::new();
            for &item in &rep.items {
                shells_of_item(ex, item, &mut found);
            }
            found.sort_unstable();
            found.dedup();
            shells.insert(id, found);
            if let Some(ctx) = rep.ctx {
                contexts
                    .entry(ctx)
                    .or_insert_with(|| context_units(ex, ctx));
            }
        }

        let mut graph = Self {
            ex,
            file,
            file_uncertainty: stated_uncertainty(ex),
            reps,
            shells,
            contexts,
            group: HashMap::new(),
            members: BTreeMap::new(),
            pd_reps,
            rep_pds,
            nauo_reps,
            occurrences,
            occurrence_at,
            occurrences_of: HashMap::new(),
            links,
            links_from: HashMap::new(),
        };

        // Representations of one shape, joined by plain relationships.
        // The two ends of every placement, indexed by each end once.
        let mut guarded: HashMap<u64, Vec<u64>> = HashMap::new();
        for (x, y) in graph
            .links
            .iter()
            .map(|l| (l.child, l.parent))
            .chain(mapped_pairs)
        {
            guarded.entry(x).or_default().push(y);
            guarded.entry(y).or_default().push(x);
        }
        let mut sets = Sets {
            parent: known.iter().map(|&r| (r, r)).collect(),
            members: known.iter().map(|&r| (r, vec![r])).collect(),
            pds: graph.rep_pds.clone(),
        };
        for (a, b) in plain {
            if let Err(note) = graph.join(a, b, &guarded, &mut sets) {
                push_note(notes, note.to_owned());
            }
        }
        let mut parent = sets.parent;
        for &rep in &known {
            let g = find(&mut parent, rep);
            graph.group.insert(rep, g);
            graph.members.entry(g).or_default().push(rep);
        }
        for (k, link) in graph.links.iter().enumerate() {
            if let Some(&g) = graph.group.get(&link.parent) {
                graph.links_from.entry(g).or_default().push(k);
            }
        }
        for (k, o) in graph.occurrences.iter().enumerate() {
            graph.occurrences_of.entry(o.parent).or_default().push(k);
        }
        graph
    }

    /// Join the groups of the representations `a` and `b` (a plain
    /// relationship), unless a guard says no: the note why.
    ///
    /// ASSUMPTION (STEP assemblies, U2 in docs/plan/m2-step.md): a plain
    /// relationship ties two representations of one shape in one
    /// coordinate space, in either order (ISO 10303-43 4.4.20 NOTE 5: "no
    /// significance to the ordering"). It is followed only when both
    /// representations use one context or contexts with the same length
    /// unit, and never between two groups that are the two ends of a
    /// placement (a relationship with transformation or a mapped item), or
    /// that are each the shape of different product definitions: such a
    /// link would draw a component twice.
    ///
    /// Guard (a) looks only at the placements with an end in the smaller
    /// of the two groups (`guarded`: each representation's partners across
    /// a placement), so the joins cost about the placements of the groups
    /// joined, not of the whole file.
    fn join(
        &self,
        a: u64,
        b: u64,
        guarded: &HashMap<u64, Vec<u64>>,
        sets: &mut Sets,
    ) -> Result<(), &'static str> {
        let (ra, rb) = (find(&mut sets.parent, a), find(&mut sets.parent, b));
        if ra == rb {
            return Ok(());
        }
        let ctx = |r: u64| self.reps.get(&r).and_then(|rep| rep.ctx);
        let (ca, cb) = (ctx(a), ctx(b));
        if ca != cb && self.length_mm(ca) != self.length_mm(cb) {
            return Err(UNITS_LINK);
        }
        let size = |r: u64| sets.members.get(&r).map_or(0, Vec::len);
        let (small, large) = if size(ra) <= size(rb) {
            (ra, rb)
        } else {
            (rb, ra)
        };
        let ends: Vec<u64> = sets
            .members
            .get(&small)
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|m| guarded.get(m))
            .flatten()
            .copied()
            .collect();
        for end in ends {
            if find(&mut sets.parent, end) == large {
                return Err(PARTS_LINK);
            }
        }
        if let (Some(pa), Some(pb)) = (sets.pds.get(&ra), sets.pds.get(&rb))
            && !pa.is_empty()
            && !pb.is_empty()
            && pa.is_disjoint(pb)
        {
            return Err(PARTS_LINK);
        }
        let (root, child) = if ra < rb { (ra, rb) } else { (rb, ra) };
        sets.parent.insert(child, root);
        if let Some(pds) = sets.pds.remove(&child) {
            sets.pds.entry(root).or_default().extend(pds);
        }
        let mut moved = sets.members.remove(&child).unwrap_or_default();
        let kept = sets.members.entry(root).or_default();
        if moved.len() > kept.len() {
            std::mem::swap(&mut moved, kept);
        }
        kept.extend(moved);
        Ok(())
    }

    fn length_mm(&self, ctx: Option<u64>) -> f64 {
        ctx.and_then(|c| self.contexts.get(&c))
            .and_then(|u| u.mm)
            .unwrap_or(self.file.0)
    }

    fn rep_units(&self, rep: u64) -> RepUnits {
        let declared = self
            .reps
            .get(&rep)
            .and_then(|r| r.ctx)
            .and_then(|c| self.contexts.get(&c))
            .copied()
            .unwrap_or_default();
        RepUnits {
            mm: declared.mm.unwrap_or(self.file.0),
            rad: declared.rad.unwrap_or(self.file.1),
            uncertainty_mm: declared.uncertainty_mm,
            from_file: declared.mm.is_none(),
        }
    }

    fn occurrence(&self, id: u64) -> Option<&Occurrence> {
        self.occurrence_at
            .get(&id)
            .and_then(|&k| self.occurrences.get(k))
    }

    /// The groups of a product definition's shape representations, each
    /// once, in order.
    fn groups_of_pd(&self, pd: u64) -> Vec<u64> {
        let mut groups = Vec::new();
        for rep in self.pd_reps.get(&pd).map_or(&[][..], Vec::as_slice) {
            if let Some(&g) = self.group.get(rep)
                && !groups.contains(&g)
            {
                groups.push(g);
            }
        }
        groups
    }

    /// The first product definition whose shape is in the group `g`.
    fn pd_of_group(&self, g: u64) -> Option<u64> {
        self.members
            .get(&g)?
            .iter()
            .filter_map(|r| self.rep_pds.get(r))
            .filter_map(|pds| pds.first().copied())
            .min()
    }

    /// The PRODUCT of a product definition (formation, then of_product —
    /// Fact 19): its name, else its id.
    fn product_name(&self, pd: u64) -> Option<String> {
        let formation = reference(self.ex.record(pd)?, 2)?;
        let product = self.ex.record(reference(self.ex.record(formation)?, 2)?)?;
        if product.name != "PRODUCT" {
            return None;
        }
        text(product, 1).or_else(|| text(product, 0))
    }

    /// The first product the file names.
    fn first_product_name(&self) -> Option<String> {
        self.ex
            .ids_of("PRODUCT")
            .filter_map(|id| self.ex.record(id))
            .find_map(|r| text(r, 1).or_else(|| text(r, 0)))
    }

    /// A part's name (U3 in the brief, OpenStation's choice): its
    /// product's name, else its product's id, else the occurrence's name,
    /// else its id, else the representation's name, else "Part".
    fn name_of(
        &self,
        pd: Option<u64>,
        occurrence: Option<&Occurrence>,
        rep: Option<u64>,
    ) -> String {
        pd.and_then(|p| self.product_name(p))
            .or_else(|| occurrence.and_then(|o| o.label.clone()))
            .or_else(|| occurrence.map(|o| format!("#{}", o.id)))
            .or_else(|| rep.and_then(|r| self.reps.get(&r)?.name.clone()))
            .unwrap_or_else(|| "Part".to_owned())
    }

    /// The node for a component placed through its representation in the
    /// group `group`: that group, and the other shape groups of its
    /// product definition (the same product's shape, in its own
    /// coordinates).
    fn child_node(&self, group: u64, pd: Option<u64>, name: String) -> Node {
        let mut groups = vec![group];
        for g in pd.map(|p| self.groups_of_pd(p)).unwrap_or_default() {
            if !groups.contains(&g) {
                groups.push(g);
            }
        }
        Node { groups, pd, name }
    }

    /// Place every root and what it holds.
    fn walk(&self) -> Walk {
        let mut walk = Walk::default();
        let components: HashSet<u64> = self.occurrences.iter().map(|o| o.child).collect();
        let mut started: HashSet<u64> = HashSet::new();
        for (&pd, reps) in &self.pd_reps {
            if components.contains(&pd) {
                continue;
            }
            // Two roots that reach one shape place it once.
            let groups: Vec<u64> = self
                .groups_of_pd(pd)
                .into_iter()
                .filter(|g| started.insert(*g))
                .collect();
            if groups.is_empty() {
                continue;
            }
            let name = self.name_of(Some(pd), None, reps.first().copied());
            if walk.root_name.is_none() {
                walk.root_name = Some(name.clone());
                walk.root_mm = reps.first().map(|&r| self.rep_units(r).mm);
            }
            let node = Node {
                groups,
                pd: Some(pd),
                name,
            };
            self.enter(&node, Placement::IDENTITY, &mut Trail::default(), &mut walk);
        }
        walk
    }

    /// Place `node` unless too many have been placed already, or it lies
    /// too deep or on its own way down.
    fn enter(&self, node: &Node, at: Placement, trail: &mut Trail, walk: &mut Walk) {
        if walk.entered >= MAX_PLACED {
            if !walk.capped {
                walk.capped = true;
                push_note(
                    &mut walk.notes,
                    format!(
                        "the assembly places more than {MAX_PLACED} parts and sub-assemblies; \
                         the rest are left out"
                    ),
                );
            }
            return;
        }
        walk.entered += 1;
        if trail.path.len() > MAX_DEPTH {
            push_note(
                &mut walk.notes,
                format!(
                    "the assembly is nested more than {MAX_DEPTH} levels deep at {}; that branch \
                     is left out",
                    node.name
                ),
            );
            return;
        }
        let looped = node.groups.iter().any(|g| trail.groups.contains(g))
            || node.pd.is_some_and(|p| trail.pds.contains(&p));
        if looped {
            push_note(
                &mut walk.notes,
                format!(
                    "the assembly refers to itself at {}; that branch is left out",
                    node.name
                ),
            );
            return;
        }
        self.visit(node, at, trail, walk);
    }

    /// Place `node`'s own shape at `at`, then everything it holds.
    fn visit(&self, node: &Node, at: Placement, trail: &mut Trail, walk: &mut Walk) {
        self.emit(node, at, &trail.path, walk);
        let (groups_before, pds_before) = (trail.groups.len(), trail.pds.len());
        trail.groups.extend(&node.groups);
        trail.pds.extend(node.pd);
        trail.path.push(node.name.clone());

        // (child group, occurrence) of each component placed.
        let mut reached: Vec<(u64, Option<u64>)> = Vec::new();
        // Placed by relationships with transformation (F.2.3).
        for g in &node.groups {
            for &k in self.links_from.get(g).map_or(&[][..], Vec::as_slice) {
                let Some(link) = self.links.get(k) else {
                    continue;
                };
                let Some(&child) = self.group.get(&link.child) else {
                    continue;
                };
                let occurrence = link.occurrence.and_then(|id| self.occurrence(id));
                let pd = occurrence
                    .map(|o| o.child)
                    .or_else(|| self.pd_of_group(child));
                let name = self.name_of(pd, occurrence, Some(link.child));
                let placement = self.placed(self.link_placement(link), &name, walk);
                reached.push((child, link.occurrence));
                let child_node = self.child_node(child, pd, name);
                self.enter(&child_node, at.compose(&placement), trail, walk);
            }
        }
        // Placed by mapped items (F.2.2): among the node's own items, and
        // alone in the shape of one of its occurrences.
        let mut sources: Vec<(u64, Option<u64>)> = node
            .groups
            .iter()
            .flat_map(|g| self.members.get(g).map_or(&[][..], Vec::as_slice))
            .map(|&r| (r, None))
            .collect();
        if let Some(pd) = node.pd {
            for &k in self.occurrences_of.get(&pd).map_or(&[][..], Vec::as_slice) {
                let Some(o) = self.occurrences.get(k) else {
                    continue;
                };
                for &rep in self.nauo_reps.get(&o.id).map_or(&[][..], Vec::as_slice) {
                    sources.push((rep, Some(o.id)));
                }
            }
        }
        let mut seen: HashSet<u64> = HashSet::new();
        for (holder, occurrence_id) in sources {
            let Some(rep) = self.reps.get(&holder) else {
                continue;
            };
            for &item in &rep.items {
                let Some((origin, mapped, target)) = mapped_item(self.ex, item) else {
                    continue;
                };
                let Some(&child) = self.group.get(&mapped) else {
                    continue;
                };
                // A representation of the same shape mapped into it is a
                // view of it, not a part.
                if !seen.insert(item) || node.groups.contains(&child) {
                    continue;
                }
                let occurrence = occurrence_id.and_then(|id| self.occurrence(id));
                let pd = occurrence
                    .map(|o| o.child)
                    .or_else(|| self.pd_of_group(child));
                let name = self.name_of(pd, occurrence, Some(mapped));
                let placement = self.placed(
                    self.mapped_placement(origin, mapped, target, holder),
                    &name,
                    walk,
                );
                reached.push((child, occurrence_id));
                let child_node = self.child_node(child, pd, name);
                self.enter(&child_node, at.compose(&placement), trail, walk);
            }
        }
        if let Some(pd) = node.pd {
            self.unplaced_occurrences(pd, &reached, at, trail, walk);
        }

        trail.path.pop();
        trail.groups.truncate(groups_before);
        trail.pds.truncate(pds_before);
    }

    /// The occurrences of the product definition `pd` that nothing
    /// placed: each shown at its assembly's origin, with a note.
    ///
    /// ASSUMPTION (STEP assemblies): OpenStation's rule. A placement tied
    /// to its occurrence counts for that occurrence; one tied to none
    /// counts for one occurrence (in id order) whose component it reaches.
    fn unplaced_occurrences(
        &self,
        pd: u64,
        reached: &[(u64, Option<u64>)],
        at: Placement,
        trail: &mut Trail,
        walk: &mut Walk,
    ) {
        let tied: HashSet<u64> = reached.iter().filter_map(|(_, o)| *o).collect();
        let mut untied: Vec<u64> = reached
            .iter()
            .filter(|(_, o)| o.is_none())
            .map(|(g, _)| *g)
            .collect();
        for &k in self.occurrences_of.get(&pd).map_or(&[][..], Vec::as_slice) {
            let Some(o) = self.occurrences.get(k) else {
                continue;
            };
            if tied.contains(&o.id) {
                continue;
            }
            let groups = self.groups_of_pd(o.child);
            if let Some(i) = untied.iter().position(|g| groups.contains(g)) {
                untied.remove(i);
                continue;
            }
            let name = self.name_of(Some(o.child), Some(o), None);
            if groups.is_empty() && !self.occurrences_of.contains_key(&o.child) {
                push_note(
                    &mut walk.notes,
                    format!(
                        "{name} has no shape in this file; parts kept in other files are not read"
                    ),
                );
                continue;
            }
            push_note(
                &mut walk.notes,
                format!("{name} has no placement in the file; shown at its assembly's origin"),
            );
            let node = Node {
                groups,
                pd: Some(o.child),
                name,
            };
            self.enter(&node, at, trail, walk);
        }
    }

    /// Plan one use of `node`'s own shells at `at`: one shape per set of
    /// units among its shell-holding representations (normally one).
    ///
    /// A shape is read with the units and the stated uncertainty of the
    /// contexts of the representations that hold its shells (of several,
    /// the most lenient), as the lead's note for this package asks: its
    /// own context's accuracy, not the file's loosest. When none of them
    /// states one, the most lenient stated by another representation of
    /// the node's shape groups counts (the product's shape joined to its
    /// B-rep), else the file's most lenient ([`stated_uncertainty`], as
    /// every shape was read before). The part size in the tolerance is
    /// the spread of the shape's own points ([`shape_spread`]).
    fn emit(&self, node: &Node, at: Placement, path: &[String], walk: &mut Walk) {
        // ((mm, rad) bits, mm, rad, shells, uncertainty)
        type Bucket = ((u64, u64), f64, f64, Vec<u64>, Option<f64>);
        let mut buckets: Vec<Bucket> = Vec::new();
        // The most lenient uncertainty any representation of the node's
        // shape states.
        let mut group_uncertainty: Option<f64> = None;
        for g in &node.groups {
            for rep in self.members.get(g).map_or(&[][..], Vec::as_slice) {
                if let Some(u) = self.rep_units(*rep).uncertainty_mm
                    && group_uncertainty.is_none_or(|g| u > g)
                {
                    group_uncertainty = Some(u);
                }
                let Some(shells) = self.shells.get(rep).filter(|s| !s.is_empty()) else {
                    continue;
                };
                walk.reached.extend(shells.iter().copied());
                let u = self.rep_units(*rep);
                walk.file_units_used |= u.from_file;
                let key = (u.mm.to_bits(), u.rad.to_bits());
                let at_bucket = match buckets.iter().position(|b| b.0 == key) {
                    Some(i) => i,
                    None => {
                        buckets.push((key, u.mm, u.rad, Vec::new(), None));
                        buckets.len() - 1
                    }
                };
                if let Some(b) = buckets.get_mut(at_bucket) {
                    b.3.extend(shells.iter().copied());
                    b.4 = match (b.4, u.uncertainty_mm) {
                        (Some(x), Some(y)) => Some(x.max(y)),
                        (x, y) => x.or(y),
                    };
                }
            }
        }
        for ((mm_bits, rad_bits), mm, rad, mut shells, uncertainty) in buckets {
            shells.sort_unstable();
            shells.dedup();
            let uncertainty = uncertainty.or(group_uncertainty).or(self.file_uncertainty);
            // The tolerance is part of the key: one shell set read with
            // two different stated accuracies is two shapes.
            let unc_bits = uncertainty.map_or(u64::MAX, f64::to_bits);
            let key = (shells, mm_bits, rad_bits, unc_bits);
            // A shape already planned (a repeated component) is used again.
            let shape = if let Some(&k) = walk.keys.get(&key) {
                k
            } else {
                let faces = faces_of(self.ex, &key.0);
                if faces.is_empty() {
                    continue;
                }
                let size = part_size(shape_spread(self.ex, &faces), mm);
                let k = walk.shapes.len();
                walk.shapes.push(ShapeSpec {
                    name: node.name.clone(),
                    faces,
                    units: ShapeUnits {
                        mm,
                        rad,
                        tol: tolerance_for(uncertainty, size),
                    },
                });
                walk.keys.insert(key, k);
                k
            };
            walk.planned.push(Planned {
                name: node.name.clone(),
                path: path.to_vec(),
                shape,
                placement: at,
            });
        }
    }

    /// The placement a result stands for; a placement not applied is the
    /// identity, with a note.
    fn placed(
        &self,
        result: Result<Placement, NotPlaced>,
        name: &str,
        walk: &mut Walk,
    ) -> Placement {
        match result {
            Ok(p) => p,
            Err(NotPlaced::Operator) => {
                // ASSUMPTION (STEP assemblies, U7 in docs/plan/m2-step.md):
                // a cartesian transformation operator is not applied — its
                // derived base axes were not read.
                push_note(
                    &mut walk.notes,
                    format!(
                        "{name}: its placement is a transformation operator, which is not \
                         applied; shown in its own coordinates"
                    ),
                );
                Placement::IDENTITY
            }
            Err(NotPlaced::Unreadable(why)) => {
                push_note(
                    &mut walk.notes,
                    format!(
                        "{name}: its placement could not be read ({why}); shown in its own \
                         coordinates"
                    ),
                );
                Placement::IDENTITY
            }
        }
    }

    /// The transformation from the placement `a1` (read in `mm1`) onto
    /// `a2` (read in `mm2`).
    fn between(&self, a1: u64, mm1: f64, a2: u64, mm2: f64) -> Result<Placement, NotPlaced> {
        if is_operator(self.ex, a1) || is_operator(self.ex, a2) {
            return Err(NotPlaced::Operator);
        }
        let frame = |id: u64, mm: f64| -> Result<Frame, NotPlaced> {
            Reader {
                ex: self.ex,
                mm,
                rad: 1.0,
                tol: 0.0,
                edges: HashMap::new(),
                circles: BTreeMap::new(),
                round_spline_edges: 0,
            }
            .placement(id)
            .map_err(NotPlaced::Unreadable)
        };
        Ok(Placement::between(&frame(a1, mm1)?, &frame(a2, mm2)?))
    }

    /// A relationship's placement: its item-defined transformation, the
    /// first placement read in the component's context, the second in the
    /// assembly's (Facts 21, 31).
    fn link_placement(&self, link: &Link) -> Result<Placement, NotPlaced> {
        let op = link
            .operator
            .ok_or_else(|| NotPlaced::Unreadable("it names no transformation".to_owned()))?;
        let inst = self
            .ex
            .get(op)
            .ok_or_else(|| NotPlaced::Unreadable(format!("its transformation #{op} is missing")))?;
        if let Some(idt) = inst.part("ITEM_DEFINED_TRANSFORMATION") {
            let (Some(a1), Some(a2)) = (reference(idt, 2), reference(idt, 3)) else {
                return Err(NotPlaced::Unreadable(format!(
                    "its transformation #{op} names no placements"
                )));
            };
            let (mm1, mm2) = (
                self.rep_units(link.child).mm,
                self.rep_units(link.parent).mm,
            );
            if a1 == a2 && mm1 == mm2 {
                return Ok(Placement::IDENTITY);
            }
            return self.between(a1, mm1, a2, mm2);
        }
        if is_operator(self.ex, op) {
            return Err(NotPlaced::Operator);
        }
        Err(NotPlaced::Unreadable(format!(
            "its transformation #{op} is a {}",
            inst.names().collect::<Vec<_>>().join("+")
        )))
    }

    /// A mapped item's placement: the mapping origin read in the mapped
    /// representation's context, the target in that of the
    /// representation `holder` that holds the item (Fact 23); one
    /// instance as both is the identity.
    fn mapped_placement(
        &self,
        origin: u64,
        mapped: u64,
        target: u64,
        holder: u64,
    ) -> Result<Placement, NotPlaced> {
        if origin == target {
            return Ok(Placement::IDENTITY);
        }
        self.between(
            origin,
            self.rep_units(mapped).mm,
            target,
            self.rep_units(holder).mm,
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::step::read;
    use crate::step::sample::{
        AssemblyLayout, Component, HoleStyle, Plate, Writer, assembly_step, pillow_step,
        plasma_plate, plate_step,
    };

    const X: [f64; 3] = [1.0, 0.0, 0.0];
    const Y: [f64; 3] = [0.0, 1.0, 0.0];
    const Z: [f64; 3] = [0.0, 0.0, 1.0];

    /// +90° about Z: x → y, y → −x.
    const TURN_Z: DMat3 = DMat3::from_cols(DVec3::Y, DVec3::NEG_X, DVec3::Z);

    fn at(x: f64, y: f64, z: f64) -> Placement {
        Placement {
            rotation: DMat3::IDENTITY,
            translation: DVec3::new(x, y, z),
        }
    }

    /// The north-star plate read alone.
    fn plate_alone() -> CadPart {
        read(&plate_step(&plasma_plate())).unwrap()
    }

    fn names(asm: &CadAssembly) -> Vec<&str> {
        asm.instances.iter().map(|i| i.name.as_str()).collect()
    }

    /// An assembly product called `name` with a context of its own and
    /// the `targets` (and its origin) as the items of its shape.
    fn assembly(s: &mut Writer, name: &str, targets: &[[f64; 3]]) -> Component {
        let product = s.product(name);
        let ctx = s.mm_context();
        let origin = s.placement([0.0; 3], Z, X);
        let marks: Vec<u64> = targets.iter().map(|&o| s.placement(o, Z, X)).collect();
        let mut items = vec![origin];
        items.extend(&marks);
        let rep = s.shape_rep("SHAPE_REPRESENTATION", &items, ctx);
        s.sdr(product.pds, rep);
        Component {
            product,
            ctx,
            origin,
            marks,
            rep,
        }
    }

    /// A small plate without holes, as a part called `name`.
    fn bracket(s: &mut Writer, name: &str) -> Component {
        let small = Plate {
            width: 50.0,
            depth: 20.0,
            thickness: 5.0,
            holes: Vec::new(),
            style: HoleStyle::Seam,
        };
        s.plate_part(name, &small, Writer::mm_context, &[])
    }

    fn key(p: Vec3) -> [u32; 3] {
        p.to_array().map(f32::to_bits)
    }

    /// Every triangle edge, matched by position, is shared by exactly two
    /// triangles.
    fn assert_watertight(m: &Mesh) {
        let mut counts: HashMap<[[u32; 3]; 2], usize> = HashMap::new();
        for i in 0..m.triangle_count() {
            let t = m.triangle(i).unwrap();
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                let (ka, kb) = (key(a), key(b));
                if ka != kb {
                    *counts
                        .entry(if ka < kb { [ka, kb] } else { [kb, ka] })
                        .or_default() += 1;
                }
            }
        }
        let open = counts.values().filter(|c| **c != 2).count();
        assert_eq!(open, 0, "{open} open edges");
    }

    #[test]
    fn rrwt_assembly_places_each_occurrence() {
        let asm = read_assembly(&assembly_step(AssemblyLayout::Placed)).unwrap();
        assert_eq!(asm.name, "Fixture");
        assert!(asm.notes.is_empty(), "{:?}", asm.notes);
        assert!(asm.skipped.is_empty(), "{:?}", asm.skipped);
        assert_eq!(asm.mm_per_unit, 1.0);
        assert_eq!(names(&asm), ["Plate", "Plate 2"]);
        for i in &asm.instances {
            assert_eq!(i.path, ["Fixture"]);
            assert_eq!(i.shape, 0);
        }
        // The plate's origin put at (1000, 0, 0): a translation, bit for
        // bit.
        assert_eq!(asm.instances[0].placement, at(1000.0, 0.0, 0.0));
        // At (1000, 500, 0) turned +90° about Z. Exact unit directions give
        // exact entries, so this compares bit for bit too.
        assert_eq!(
            asm.instances[1].placement,
            Placement {
                rotation: TURN_Z,
                translation: DVec3::new(1000.0, 500.0, 0.0),
            }
        );
        // A hole rim of the turned plate, (60, 55, 10), lands at
        // (1000 − 55, 500 + 60, 10); the inverse turn would put it at
        // (1055, 440, 10).
        assert_eq!(
            asm.instances[1]
                .placement
                .point(DVec3::new(60.0, 55.0, 10.0)),
            DVec3::new(945.0, 560.0, 10.0)
        );
        // The one shape is the plate as it reads alone, in its own
        // coordinates.
        let alone = plate_alone();
        assert_eq!(asm.shapes.len(), 1);
        assert_eq!(asm.shapes[0].mesh, alone.mesh);
        assert_eq!(asm.shapes[0].circles, alone.circles);
    }

    #[test]
    fn mapped_item_assembly_places_each_occurrence() {
        let placed = read_assembly(&assembly_step(AssemblyLayout::Placed)).unwrap();
        let mapped = read_assembly(&assembly_step(AssemblyLayout::Mapped)).unwrap();
        assert!(mapped.notes.is_empty(), "{:?}", mapped.notes);
        assert_eq!(mapped.name, "Fixture");
        assert_eq!(names(&mapped), ["Plate", "Plate 2"]);
        assert_eq!(mapped.shapes.len(), 1);
        assert_eq!(mapped.shapes[0].mesh, plate_alone().mesh);
        assert_eq!(mapped.instances[0].placement, at(1000.0, 0.0, 0.0));
        assert_eq!(
            mapped.instances[1].placement,
            Placement {
                rotation: TURN_Z,
                translation: DVec3::new(1000.0, 500.0, 0.0),
            }
        );
        assert_eq!(mapped.instances, placed.instances);
    }

    #[test]
    fn nested_sub_assembly_composes_placements() {
        let asm = read_assembly(&assembly_step(AssemblyLayout::Nested)).unwrap();
        assert!(asm.notes.is_empty(), "{:?}", asm.notes);
        assert_eq!(asm.name, "Cell");
        assert_eq!(names(&asm), ["Plate", "Plate 2"]);
        for i in &asm.instances {
            assert_eq!(i.path, ["Cell", "Pair"]);
        }
        assert_eq!(asm.shapes.len(), 1);
        // The pair: origin at (0, 1000, 0), turned +90° about Z; in it the
        // plate's origin at (300, 0, 0) → (0, 1000 + 300, 0).
        assert_eq!(
            asm.instances[0].placement,
            Placement {
                rotation: TURN_Z,
                translation: DVec3::new(0.0, 1300.0, 0.0),
            }
        );
        // The plate's centre (150, 100, 0) at the pair's (0, 0, 100), the
        // plate's X along the pair's Y and its Z along the pair's X; then
        // the pair's turn: X → −X, Y → Z, Z → Y.
        let second = asm.instances[1].placement;
        assert_eq!(
            second,
            Placement {
                rotation: DMat3::from_cols(DVec3::NEG_X, DVec3::Z, DVec3::Y),
                translation: DVec3::new(150.0, 1000.0, 0.0),
            }
        );
        assert_eq!(
            second.point(DVec3::new(150.0, 100.0, 0.0)),
            DVec3::new(0.0, 1000.0, 100.0)
        );
    }

    #[test]
    fn mixed_units_scale_geometry_and_placements() {
        let asm = read_assembly(&assembly_step(AssemblyLayout::MixedUnits)).unwrap();
        assert!(asm.notes.is_empty(), "{:?}", asm.notes);
        assert_eq!(names(&asm), ["Block"]);
        // The root's context is in millimetres; the block's in inches.
        assert_eq!(asm.mm_per_unit, 1.0);
        let block = &asm.shapes[0];
        assert_eq!(block.mm_per_unit, 25.4);
        let b = block.mesh.bounds().unwrap();
        assert_eq!(b.min, Vec3::ZERO);
        assert_eq!(
            b.max,
            DVec3::new(4.0 * 25.4, 2.0 * 25.4, 0.5 * 25.4).as_vec3()
        );
        let hole = block.circles.iter().find(|c| c.centre.z == 0.0).unwrap();
        assert_eq!(hole.centre, DVec3::new(25.4, 25.4, 0.0));
        assert_eq!(hole.radius, 0.25 * 25.4);
        // The block's point (1, 0, 0), read in inches, at (500, 0, 0) mm.
        let p = asm.instances[0].placement;
        assert_eq!(p, at(500.0 - 25.4, 0.0, 0.0));
        let mark = p.point(DVec3::new(25.4, 0.0, 0.0));
        assert!(mark.distance(DVec3::new(500.0, 0.0, 0.0)) < 1e-9, "{mark}");
    }

    #[test]
    fn repeated_component_is_one_shape() {
        for layout in [
            AssemblyLayout::Placed,
            AssemblyLayout::Mapped,
            AssemblyLayout::Nested,
        ] {
            let asm = read_assembly(&assembly_step(layout)).unwrap();
            assert_eq!(asm.shapes.len(), 1, "{layout:?}");
            assert_eq!(asm.instances.len(), 2, "{layout:?}");
            assert!(asm.instances.iter().all(|i| i.shape == 0), "{layout:?}");
        }
        // Merged, the one mesh comes twice.
        let part = read(&assembly_step(AssemblyLayout::Placed)).unwrap();
        assert_eq!(
            part.mesh.positions().len(),
            2 * plate_alone().mesh.positions().len()
        );
    }

    #[test]
    fn self_reference_is_cut_with_a_note() {
        for into_itself in [false, true] {
            let mut s = Writer::new();
            let plate = s.plate_part("Plate", &plasma_plate(), Writer::mm_context, &[]);
            let fixture = assembly(&mut s, "Fixture", &[[1000.0, 0.0, 0.0]]);
            let target = fixture.marks[0];
            s.place(
                "Plate-1",
                (fixture.product, fixture.rep),
                &plate,
                plate.origin,
                target,
            );
            if into_itself {
                // The fixture's shape placed in itself.
                let idt = s.idt(target, target);
                s.rrwt(fixture.rep, fixture.rep, idt);
            } else {
                // The plate's shape holding the fixture back.
                let idt = s.idt(target, plate.origin);
                s.rrwt(fixture.rep, plate.rep, idt);
            }
            let asm = read_assembly(&s.finish()).unwrap();
            assert_eq!(names(&asm), ["Plate"], "into itself: {into_itself}");
            assert_eq!(asm.instances[0].placement, at(1000.0, 0.0, 0.0));
            assert_eq!(
                asm.notes,
                ["the assembly refers to itself at Fixture; that branch is left out"],
                "into itself: {into_itself}"
            );
        }
    }

    #[test]
    fn nauo_without_shape_link_is_shown_at_origin_with_a_note() {
        let mut s = Writer::new();
        let plate = s.plate_part("Plate", &plasma_plate(), Writer::mm_context, &[]);
        let bracket = bracket(&mut s, "Bracket");
        let ghost = s.product("Ghost");
        let fixture = assembly(&mut s, "Fixture", &[[1000.0, 0.0, 0.0]]);
        s.place(
            "Plate-1",
            (fixture.product, fixture.rep),
            &plate,
            plate.origin,
            fixture.marks[0],
        );
        s.nauo("Bracket-1", fixture.product.pd, bracket.product.pd);
        s.nauo("Ghost-1", fixture.product.pd, ghost.pd);
        let asm = read_assembly(&s.finish()).unwrap();
        assert_eq!(names(&asm), ["Plate", "Bracket"]);
        assert_eq!(asm.shapes.len(), 2);
        assert_eq!(asm.instances[0].placement, at(1000.0, 0.0, 0.0));
        assert!(asm.instances[1].placement.is_identity());
        assert_eq!(asm.instances[1].path, ["Fixture"]);
        assert_eq!(
            asm.notes,
            [
                "Bracket has no placement in the file; shown at its assembly's origin",
                "Ghost has no shape in this file; parts kept in other files are not read",
            ]
        );
    }

    #[test]
    fn draughting_mapped_items_are_not_parts() {
        // A part with two presentation views of its B-rep: one mapped onto
        // its own origin, one moved elsewhere (both seen in public AP242
        // files, docs/plan/m2-step.md Fact 30).
        let mut s = Writer::new();
        let plate = s.plate_part("Plate", &plasma_plate(), Writer::mm_context, &[]);
        let elsewhere = s.placement([150.0, 100.0, 5.0], X, Y);
        let same = s.mapped_item(plate.rep, plate.origin, plate.origin);
        let moved = s.mapped_item(plate.rep, plate.origin, elsewhere);
        s.add(&format!(
            "DRAUGHTING_MODEL('',(#{same},#{moved},#{elsewhere}),#{})",
            plate.ctx
        ));
        let text = s.finish();
        let asm = read_assembly(&text).unwrap();
        assert_eq!(names(&asm), ["Plate"]);
        assert!(asm.instances[0].placement.is_identity());
        assert!(asm.notes.is_empty(), "{:?}", asm.notes);
        assert_eq!(asm.shapes.len(), 1);
        assert_eq!(read(&text).unwrap(), plate_alone());
    }

    /// The plate as a component of "Fixture" (put at (1000, 0, 0))
    /// placed through its product's shape representation, which holds no
    /// shell: its B-rep is a representation of its own, in another
    /// millimetre context with a different uncertainty (as in a public
    /// file, Fact 30), tied to the product's shape by the record `link`
    /// writes for (B-rep, product shape).
    fn placed_through_product_shape(link: &dyn Fn(u64, u64) -> String) -> String {
        let mut s = Writer::new();
        let product = s.product("Plate");
        let brep_ctx = s.mm_context_stating(0.000_001);
        let brep_origin = s.placement([0.0; 3], Z, X);
        let faces = s.plate_faces(&plasma_plate());
        let brep = s.brep("Plate", &faces, brep_ctx, &[brep_origin]);
        let shape_ctx = s.mm_context_stating(0.01);
        let shape_origin = s.placement([0.0; 3], Z, X);
        let shape = s.shape_rep("SHAPE_REPRESENTATION", &[shape_origin], shape_ctx);
        s.sdr(product.pds, shape);
        s.add(&link(brep, shape));
        let part = Component {
            product,
            ctx: shape_ctx,
            origin: shape_origin,
            marks: Vec::new(),
            rep: shape,
        };
        let fixture = assembly(&mut s, "Fixture", &[[1000.0, 0.0, 0.0]]);
        s.place(
            "Plate-1",
            (fixture.product, fixture.rep),
            &part,
            shape_origin,
            fixture.marks[0],
        );
        s.finish()
    }

    #[test]
    fn plain_srr_links_the_brep_to_the_product_shape() {
        // The relationship as the public file writes it, both ways round
        // (its order carries no meaning), and as a complex instance.
        let links: [&dyn Fn(u64, u64) -> String; 3] = [
            &|brep, shape| {
                format!("SHAPE_REPRESENTATION_RELATIONSHIP('SRR','None',#{brep},#{shape})")
            },
            &|brep, shape| {
                format!("SHAPE_REPRESENTATION_RELATIONSHIP('SRR','None',#{shape},#{brep})")
            },
            &|brep, shape| {
                format!(
                    "(REPRESENTATION_RELATIONSHIP('','',#{brep},#{shape})\
                     SHAPE_REPRESENTATION_RELATIONSHIP())"
                )
            },
        ];
        for (k, link) in links.iter().enumerate() {
            let asm = read_assembly(&placed_through_product_shape(link)).unwrap();
            assert!(asm.notes.is_empty(), "link {k}: {:?}", asm.notes);
            assert_eq!(names(&asm), ["Plate"], "link {k}");
            assert_eq!(asm.instances[0].placement, at(1000.0, 0.0, 0.0), "link {k}");
            assert_eq!(asm.shapes.len(), 1);
            let alone = plate_alone();
            assert_eq!(asm.shapes[0].mesh, alone.mesh, "link {k}");
            assert_eq!(asm.shapes[0].circles, alone.circles);
        }
        // A complex relationship holding a record of another kind is no
        // "same shape" link (the record name below is made up for the
        // test): nothing reaches the B-rep, so the file reads as it did
        // without its product structure, the plate where the file has it.
        let other = placed_through_product_shape(&|brep, shape| {
            format!(
                "(REPRESENTATION_RELATIONSHIP('','',#{brep},#{shape})OTHER_RELATIONSHIP_KIND())"
            )
        });
        let asm = read_assembly(&other).unwrap();
        assert_eq!(names(&asm), ["Plate"]);
        assert!(asm.instances[0].placement.is_identity());
    }

    #[test]
    fn plain_srr_between_two_parts_shapes_is_not_followed() {
        // Guard (a): a relationship between the two ends of a placement.
        // The component is placed through its B-rep, which the product's
        // shape reaches by a plain relationship written after the stray
        // one, so only the placement's ends can tell the stray one apart.
        let mut s = Writer::new();
        let product = s.product("Plate");
        let brep_ctx = s.mm_context();
        let brep_origin = s.placement([0.0; 3], Z, X);
        let faces = s.plate_faces(&plasma_plate());
        let brep = s.brep("Plate", &faces, brep_ctx, &[brep_origin]);
        let shape_ctx = s.mm_context();
        let shape_origin = s.placement([0.0; 3], Z, X);
        let shape = s.shape_rep("SHAPE_REPRESENTATION", &[shape_origin], shape_ctx);
        s.sdr(product.pds, shape);
        let part = Component {
            product,
            ctx: brep_ctx,
            origin: brep_origin,
            marks: Vec::new(),
            rep: brep,
        };
        let fixture = assembly(&mut s, "Fixture", &[[1000.0, 0.0, 0.0]]);
        s.place(
            "Plate-1",
            (fixture.product, fixture.rep),
            &part,
            brep_origin,
            fixture.marks[0],
        );
        s.add(&format!(
            "SHAPE_REPRESENTATION_RELATIONSHIP('','',#{},#{brep})",
            fixture.rep
        ));
        s.add(&format!(
            "SHAPE_REPRESENTATION_RELATIONSHIP('','',#{brep},#{shape})"
        ));
        let asm = read_assembly(&s.finish()).unwrap();
        assert_eq!(names(&asm), ["Plate"]);
        assert_eq!(asm.instances[0].placement, at(1000.0, 0.0, 0.0));
        assert_eq!(asm.notes, [PARTS_LINK]);

        // Guard (b): a relationship between the shapes of two different
        // parts, each placed on its own.
        let mut s = Writer::new();
        let plate = s.plate_part("Plate", &plasma_plate(), Writer::mm_context, &[]);
        let bracket = bracket(&mut s, "Bracket");
        let fixture = assembly(&mut s, "Fixture", &[[1000.0, 0.0, 0.0], [0.0, 500.0, 0.0]]);
        let to = (fixture.product, fixture.rep);
        s.place("Plate-1", to, &plate, plate.origin, fixture.marks[0]);
        s.place("Bracket-1", to, &bracket, bracket.origin, fixture.marks[1]);
        s.add(&format!(
            "SHAPE_REPRESENTATION_RELATIONSHIP('','',#{},#{})",
            plate.rep, bracket.rep
        ));
        let asm = read_assembly(&s.finish()).unwrap();
        assert_eq!(names(&asm), ["Plate", "Bracket"]);
        assert_eq!(asm.shapes.len(), 2);
        assert_ne!(asm.instances[0].shape, asm.instances[1].shape);
        assert_eq!(asm.instances[0].placement, at(1000.0, 0.0, 0.0));
        assert_eq!(asm.instances[1].placement, at(0.0, 500.0, 0.0));
        assert_eq!(asm.notes, [PARTS_LINK]);
    }

    /// The file with the face list of its first `CLOSED_SHELL` reversed.
    fn reverse_first_shell(text: &str) -> String {
        let mut done = false;
        let lines: Vec<String> = text
            .lines()
            .map(|l| match l.split_once("CLOSED_SHELL('',(") {
                Some((head, rest)) if !done => {
                    done = true;
                    let faces: Vec<&str> = rest.trim_end_matches("));").split(',').rev().collect();
                    format!("{head}CLOSED_SHELL('',({}));", faces.join(","))
                }
                _ => l.to_owned(),
            })
            .collect();
        lines.join("\n") + "\n"
    }

    #[test]
    fn faces_are_read_in_ascending_id_order_per_shape() {
        // Two different parts; the first written exactly as the plate file
        // writes it, with its shell listing the faces backwards.
        let halves = Plate {
            style: HoleStyle::Halves,
            ..plasma_plate()
        };
        let mut s = Writer::new();
        let first = s.plate_part("Plate", &plasma_plate(), Writer::mm_context, &[]);
        let second = s.plate_part("Other", &halves, Writer::mm_context, &[]);
        let fixture = assembly(&mut s, "Fixture", &[[0.0; 3], [0.0, 300.0, 0.0]]);
        let to = (fixture.product, fixture.rep);
        s.place("Plate-1", to, &first, first.origin, fixture.marks[0]);
        s.place("Other-1", to, &second, second.origin, fixture.marks[1]);
        let written = s.finish();
        let text = reverse_first_shell(&written);
        assert_ne!(text, written);
        let asm = read_assembly(&text).unwrap();
        // Each shape is read by itself, in ascending face order: each equals
        // its part read alone, whatever order its shell lists.
        assert_eq!(asm.shapes.len(), 2);
        let (one, two) = (plate_alone(), read(&plate_step(&halves)).unwrap());
        assert_eq!(asm.shapes[0].mesh, one.mesh);
        assert_eq!(asm.shapes[0].circles, one.circles);
        assert_eq!(asm.shapes[0].faces, one.faces);
        assert_eq!(asm.shapes[1].mesh, two.mesh);
        assert_eq!(asm.shapes[1].circles, two.circles);
        assert_eq!(asm.shapes[1].faces, two.faces);
    }

    #[test]
    fn cto_transformation_is_noted_not_applied() {
        let mut s = Writer::new();
        let plate = s.plate_part("Plate", &plasma_plate(), Writer::mm_context, &[]);
        let fixture = assembly(&mut s, "Fixture", &[]);
        // A cartesian transformation operator (attribute order: Fact 27)
        // that would move the part by 1000 mm along X.
        let (x, y, z) = (s.dir(X), s.dir(Y), s.dir(Z));
        let o = s.point([1000.0, 0.0, 0.0]);
        let cto = s.add(&format!(
            "CARTESIAN_TRANSFORMATION_OPERATOR_3D('','','',#{x},#{y},#{o},1.,#{z})"
        ));
        // As a relationship's transformation …
        let nauo = s.nauo("Plate-1", fixture.product.pd, plate.product.pd);
        let rrwt = s.rrwt(plate.rep, fixture.rep, cto);
        s.cdsr(rrwt, nauo);
        // … and as a mapped item's target.
        let nauo = s.nauo("Plate-2", fixture.product.pd, plate.product.pd);
        let item = s.mapped_item(plate.rep, plate.origin, cto);
        let own = s.shape_rep("SHAPE_REPRESENTATION", &[item], fixture.ctx);
        let pds = s.add(&format!("PRODUCT_DEFINITION_SHAPE('','',#{nauo})"));
        s.sdr(pds, own);
        let asm = read_assembly(&s.finish()).unwrap();
        assert_eq!(names(&asm), ["Plate", "Plate 2"]);
        assert!(asm.instances.iter().all(|i| i.placement.is_identity()));
        assert_eq!(
            asm.notes,
            [
                "Plate: its placement is a transformation operator, which is not applied; shown \
                 in its own coordinates"
            ]
        );
    }

    #[test]
    fn merged_read_applies_placements() {
        let part = read(&assembly_step(AssemblyLayout::Placed)).unwrap();
        let alone = plate_alone();
        assert_eq!(
            part.notes,
            ["2 parts merged with their assembly placements"]
        );
        assert!(part.skipped.is_empty());
        assert_eq!(part.faces, 2 * alone.faces);
        assert_eq!(part.mm_per_unit, 1.0);
        // 16 circles, never merged across the two plates: each R·c + t of
        // its plate's circle, with the sample's exact placements.
        assert_eq!(part.circles.len(), 16);
        let placements = [
            (DMat3::IDENTITY, DVec3::new(1000.0, 0.0, 0.0)),
            (TURN_Z, DVec3::new(1000.0, 500.0, 0.0)),
        ];
        let n = alone.circles.len();
        for (k, (r, t)) in placements.iter().enumerate() {
            for (i, c) in alone.circles.iter().enumerate() {
                let got = part.circles[k * n + i];
                assert_eq!(got.centre, *r * c.centre + *t, "plate {k}, circle {i}");
                assert_eq!(got.axis, *r * c.axis);
                assert_eq!(got.radius, c.radius);
                assert_eq!(got.sweep, c.sweep);
            }
        }
        assert!(
            part.circles
                .iter()
                .any(|c| c.centre == DVec3::new(945.0, 560.0, 10.0))
        );
        assert_watertight(&part.mesh);
        let outline = part.mesh.outline().unwrap().len();
        assert_eq!(outline, 2 * alone.mesh.outline().unwrap().len());
    }

    #[test]
    fn single_part_file_reads_bit_identical_to_before() {
        let mut files = vec![("pillow", pillow_step())];
        for style in [
            HoleStyle::Seam,
            HoleStyle::Band,
            HoleStyle::Halves,
            HoleStyle::SplineRims,
            HoleStyle::SplineSeam,
            HoleStyle::SplineBand,
        ] {
            let plate = Plate {
                style,
                ..plasma_plate()
            };
            files.push(("plate", plate_step(&plate)));
        }
        for (name, text) in files {
            let before = read_every_shell(&part21::parse(&text).unwrap()).unwrap();
            assert_eq!(read(&text).unwrap(), before, "{name}");
            let asm = read_assembly(&text).unwrap();
            assert_eq!(asm.name, name);
            assert_eq!(asm.shapes, std::slice::from_ref(&before));
            assert_eq!(
                asm.instances,
                [CadInstance {
                    name: name.to_owned(),
                    path: Vec::new(),
                    shape: 0,
                    placement: Placement::IDENTITY,
                }]
            );
            assert_eq!(asm.notes, before.notes);
        }
    }

    /// A wall on a B-spline surface between two rims 0.15 mm off it, in
    /// a shell-based surface model whose context states `brep_states`
    /// (mm); the product's shape, tied to it by a plain relationship, is
    /// in a context stating `shape_states`.
    fn wall_part(brep_states: f64, shape_states: f64) -> String {
        wall_part_stating(Some(brep_states), Some(shape_states), None)
    }

    /// A millimetre context stating the uncertainty `states` (mm), or
    /// none.
    fn mm_context_or_not(s: &mut Writer, states: Option<f64>) -> u64 {
        match states {
            Some(u) => s.mm_context_stating(u),
            None => {
                let mm = s.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
                let rad = s.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
                s.add(&format!(
                    "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#{mm},\
                     #{rad}))REPRESENTATION_CONTEXT('','3D Context with UNIT'))"
                ))
            }
        }
    }

    /// [`wall_part`] with either context stating nothing, and a context
    /// no representation uses stating `elsewhere`.
    fn wall_part_stating(
        brep_states: Option<f64>,
        shape_states: Option<f64>,
        elsewhere: Option<f64>,
    ) -> String {
        let mut s = Writer::new();
        let product = s.product("Wall");
        let brep_ctx = mm_context_or_not(&mut s, brep_states);
        let wall = s.spline_wall([0.0, 0.0], 15.0, (0.0, 10.0));
        let rim = |s: &mut Writer, z: f64| {
            let p = s.placement([0.0, 0.0, z], Z, X);
            s.add(&format!("CIRCLE('',#{p},15.15)"))
        };
        let (low, high) = (rim(&mut s, 0.0), rim(&mut s, 10.0));
        let (v0, v1) = (s.vertex([15.15, 0.0, 0.0]), s.vertex([15.15, 0.0, 10.0]));
        let (e0, e1) = (s.arc_edge(v0, v0, low), s.arc_edge(v1, v1, high));
        let (l0, l1) = (s.edge_loop(&[(e0, true)]), s.edge_loop(&[(e1, false)]));
        let bounds = [s.bound(l0, true), s.bound(l1, false)];
        let face = s.face(&bounds, wall, true);
        let shell = s.add(&format!("OPEN_SHELL('',(#{face}))"));
        let model = s.add(&format!("SHELL_BASED_SURFACE_MODEL('',(#{shell}))"));
        let brep = s.shape_rep("MANIFOLD_SURFACE_SHAPE_REPRESENTATION", &[model], brep_ctx);
        let shape_ctx = mm_context_or_not(&mut s, shape_states);
        let origin = s.placement([0.0; 3], Z, X);
        let shape = s.shape_rep("SHAPE_REPRESENTATION", &[origin], shape_ctx);
        s.sdr(product.pds, shape);
        s.add(&format!(
            "SHAPE_REPRESENTATION_RELATIONSHIP('','',#{brep},#{shape})"
        ));
        if let Some(u) = elsewhere {
            s.mm_context_stating(u);
        }
        s.finish()
    }

    #[test]
    fn each_shape_reads_with_its_own_contexts_uncertainty() {
        // The B-rep's context states 0.1 mm: 0.15 mm off is on the surface
        // (within twice that).
        let part = read(&wall_part(0.1, 0.001)).unwrap();
        assert_eq!(part.faces, 1);
        assert!(part.notes.is_empty(), "{:?}", part.notes);
        // It states 0.001 mm: the hundredth counts, however loose the other
        // context of the same product is.
        let tight = wall_part(0.001, 0.1);
        assert_eq!(
            read(&tight),
            Err(StepError::NoSupportedFaces(vec![
                "its boundary lies 0.150 mm off its surface".to_owned()
            ]))
        );
        // Read without its product structure, the file's loosest number
        // counts, as it did for every file before.
        let flat = read_every_shell(&part21::parse(&tight).unwrap()).unwrap();
        assert_eq!(flat.faces, 1);
    }

    #[test]
    fn shape_stating_no_uncertainty_takes_its_groups_then_the_files() {
        let refused = Err(StepError::NoSupportedFaces(vec![
            "its boundary lies 0.150 mm off its surface".to_owned(),
        ]));
        // The B-rep's context states nothing; the product's shape, joined
        // to it, states 0.1 mm: that counts.
        let part = read(&wall_part_stating(None, Some(0.1), None)).unwrap();
        assert_eq!(part.faces, 1);
        // Neither states one: the file's most lenient number counts, as
        // it did for every shape before.
        let part = read(&wall_part_stating(None, None, Some(0.1))).unwrap();
        assert_eq!(part.faces, 1);
        // Nothing stated anywhere: the 0.01 mm floor.
        assert_eq!(read(&wall_part_stating(None, None, None)), refused);
        // The group's number comes before the file's.
        assert_eq!(
            read(&wall_part_stating(None, Some(0.001), Some(0.1))),
            refused
        );
    }

    #[test]
    fn shape_spread_measures_the_shape_alone() {
        // The inch block (4 × 2 × 0.5 in) inside a millimetre assembly
        // whose placements reach 500: its own diagonal, in inches.
        let text = assembly_step(AssemblyLayout::MixedUnits);
        let ex = part21::parse(&text).unwrap();
        let asm = read_assembly(&text).unwrap();
        assert_eq!(asm.shapes.len(), 1);
        let block = ex.ids_of("CLOSED_SHELL").collect::<Vec<_>>();
        assert_eq!(block.len(), 1);
        assert_eq!(shape_spread(&ex, &faces_of(&ex, &block)), 4.5);
        assert!(super::super::point_spread(&ex) > 400.0);
    }

    #[test]
    fn merge_parts_keeps_the_given_units() {
        let asm = read_assembly(&assembly_step(AssemblyLayout::MixedUnits)).unwrap();
        let block = asm.shapes[0].clone();
        assert_eq!(block.mm_per_unit, 25.4);
        let merged = merge_parts(vec![block], Vec::new(), asm.mm_per_unit).unwrap();
        assert_eq!(merged.mm_per_unit, 1.0);
        assert_eq!(
            read(&assembly_step(AssemblyLayout::MixedUnits))
                .unwrap()
                .mm_per_unit,
            1.0
        );
    }

    /// "Level 0" (the root) holds "Level 1" and a bracket at (0, 500, 0);
    /// each level holds the next at its origin; the last, "Level
    /// `levels`", holds the bracket at its origin, `levels + 1` levels
    /// below the root.
    fn chain(levels: usize) -> String {
        let mut s = Writer::new();
        let part = bracket(&mut s, "Bracket");
        let parts: Vec<Component> = (0..=levels)
            .map(|i| {
                assembly(
                    &mut s,
                    &format!("Level {i}"),
                    &[[0.0; 3], [0.0, 500.0, 0.0]],
                )
            })
            .collect();
        for (i, pair) in parts.windows(2).enumerate() {
            let (outer, inner) = (&pair[0], &pair[1]);
            s.place(
                &format!("L{}", i + 1),
                (outer.product, outer.rep),
                inner,
                inner.origin,
                outer.marks[0],
            );
        }
        let (root, last) = (&parts[0], &parts[levels]);
        s.place(
            "B-root",
            (root.product, root.rep),
            &part,
            part.origin,
            root.marks[1],
        );
        s.place(
            "B-deep",
            (last.product, last.rep),
            &part,
            part.origin,
            last.marks[0],
        );
        s.finish()
    }

    #[test]
    fn nesting_deeper_than_the_limit_is_cut_with_a_note() {
        // The bracket 32 levels below the root is placed …
        let asm = read_assembly(&chain(MAX_DEPTH - 1)).unwrap();
        assert!(asm.notes.is_empty(), "{:?}", asm.notes);
        assert_eq!(asm.instances.len(), 2);
        let deep = asm.instances.iter().find(|i| i.path.len() > 1).unwrap();
        assert_eq!(deep.path.len(), MAX_DEPTH);
        assert_eq!(deep.path[0], "Level 0");
        assert!(deep.placement.is_identity());
        // … 33 levels below, it is left out with a note.
        let asm = read_assembly(&chain(MAX_DEPTH)).unwrap();
        assert_eq!(
            asm.notes,
            ["the assembly is nested more than 32 levels deep at Bracket; that branch is left out"]
        );
        assert_eq!(names(&asm), ["Bracket"]);
        assert_eq!(asm.instances[0].path, ["Level 0"]);
        assert_eq!(asm.instances[0].placement, at(0.0, 500.0, 0.0));
    }

    #[test]
    fn doubling_chain_is_capped_with_a_note() {
        // Each of 17 levels places the next twice, the last the bracket
        // twice: 2^17 brackets and 2^18 − 1 parts and sub-assemblies from a
        // file of a few kilobytes.
        let levels = 16;
        let mut s = Writer::new();
        let part = bracket(&mut s, "Bracket");
        let parts: Vec<Component> = (0..=levels)
            .map(|i| {
                assembly(
                    &mut s,
                    &format!("Level {i}"),
                    &[[0.0; 3], [0.0, 100.0, 0.0]],
                )
            })
            .collect();
        for (i, outer) in parts.iter().enumerate() {
            let inner = parts.get(i + 1).unwrap_or(&part);
            for (k, &mark) in outer.marks.iter().enumerate() {
                s.place(
                    &format!("U{i}-{k}"),
                    (outer.product, outer.rep),
                    inner,
                    inner.origin,
                    mark,
                );
            }
        }
        let text = s.finish();
        assert!(text.len() < 64 * 1024, "{}", text.len());
        let asm = read_assembly(&text).unwrap();
        assert_eq!(
            asm.notes,
            [
                "the assembly places more than 100000 parts and sub-assemblies; the rest are left \
                 out"
            ]
        );
        assert!(!asm.instances.is_empty());
        assert!(asm.instances.len() < MAX_PLACED, "{}", asm.instances.len());
        assert_eq!(asm.shapes.len(), 1);
        // Names stay unique.
        let last = asm.instances.last().unwrap();
        assert_eq!(last.name, format!("Bracket {}", asm.instances.len()));
    }

    #[test]
    fn unreadable_placement_is_identity_with_a_note() {
        let mut s = Writer::new();
        let plate = s.plate_part("Plate", &plasma_plate(), Writer::mm_context, &[]);
        let fixture = assembly(&mut s, "Fixture", &[[1000.0, 0.0, 0.0]]);
        // A transformation whose first item is a point, not a placement.
        let point = s.point([1000.0, 0.0, 0.0]);
        let nauo = s.nauo("Plate-1", fixture.product.pd, plate.product.pd);
        let idt = s.idt(point, fixture.marks[0]);
        let rrwt = s.rrwt(plate.rep, fixture.rep, idt);
        s.cdsr(rrwt, nauo);
        // A relationship that names no transformation.
        let nauo = s.nauo("Plate-2", fixture.product.pd, plate.product.pd);
        let rrwt = s.add(&format!(
            "(REPRESENTATION_RELATIONSHIP('','',#{},#{})\
             REPRESENTATION_RELATIONSHIP_WITH_TRANSFORMATION($)\
             SHAPE_REPRESENTATION_RELATIONSHIP())",
            plate.rep, fixture.rep
        ));
        s.cdsr(rrwt, nauo);
        let asm = read_assembly(&s.finish()).unwrap();
        assert_eq!(names(&asm), ["Plate", "Plate 2"]);
        assert!(asm.instances.iter().all(|i| i.placement.is_identity()));
        assert_eq!(asm.shapes.len(), 1);
        assert_eq!(
            asm.notes,
            [
                format!(
                    "Plate: its placement could not be read (#{point} is a CARTESIAN_POINT, not \
                     an AXIS2_PLACEMENT_3D); shown in its own coordinates"
                ),
                "Plate: its placement could not be read (it names no transformation); shown in \
                 its own coordinates"
                    .to_owned(),
            ]
        );
    }

    #[test]
    fn shells_no_product_places_stay_visible_with_a_note() {
        // A block whose B-rep is in inches and whose product shape is in
        // millimetres: the plain relationship between them is not followed,
        // so no product reaches the B-rep's shell.
        let mut s = Writer::new();
        let plate = s.plate_part("Plate", &plasma_plate(), Writer::mm_context, &[]);
        let block = s.product("Block");
        let inch = s.inch_context();
        let inch_origin = s.placement([0.0; 3], Z, X);
        let small = Plate {
            width: 4.0,
            depth: 2.0,
            thickness: 0.5,
            holes: Vec::new(),
            style: HoleStyle::Seam,
        };
        let faces = s.plate_faces(&small);
        let brep = s.brep("Block", &faces, inch, &[inch_origin]);
        let mm = s.mm_context();
        let block_origin = s.placement([0.0; 3], Z, X);
        let shape = s.shape_rep("SHAPE_REPRESENTATION", &[block_origin], mm);
        s.sdr(block.pds, shape);
        s.add(&format!(
            "SHAPE_REPRESENTATION_RELATIONSHIP('','',#{brep},#{shape})"
        ));
        let block = Component {
            product: block,
            ctx: mm,
            origin: block_origin,
            marks: Vec::new(),
            rep: shape,
        };
        let fixture = assembly(&mut s, "Fixture", &[[1000.0, 0.0, 0.0], [0.0, 500.0, 0.0]]);
        let to = (fixture.product, fixture.rep);
        s.place("Plate-1", to, &plate, plate.origin, fixture.marks[0]);
        s.place("Block-1", to, &block, block_origin, fixture.marks[1]);
        let asm = read_assembly(&s.finish()).unwrap();
        assert_eq!(names(&asm), ["Plate", UNPLACED]);
        assert_eq!(asm.instances[0].placement, at(1000.0, 0.0, 0.0));
        assert!(asm.instances[1].placement.is_identity());
        assert_eq!(asm.shapes[1].faces, 6);
        assert_eq!(
            asm.notes,
            [
                "the file declares 2 different length units; the first (1 mm) is used",
                UNITS_LINK,
                "1 shell(s) belong to no part of the assembly; they are shown in the file's own \
                 coordinates as \"Unplaced shapes\"",
            ]
        );
    }
}
