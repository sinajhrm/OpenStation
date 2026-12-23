//! STEP (ISO 10303, AP203/AP214/AP242) exact-CAD import — ADR-010.
//!
//! [`read`] turns a STEP file's boundary representation into:
//!
//! - a display [`Mesh`] (millimetres, the file's own axes) whose outline
//!   is the part's real edges, not the triangulation;
//! - the exact [`CircleFeature`]s of its circular edges in `f64`, so a
//!   target snapped to a hole centre equals the CAD centre exactly.
//!
//! The analytic subset is read: faces on planes, cylinders, cones,
//! spheres and tori, bounded by lines, circles, ellipses, B-spline curves
//! (rational or not) and polylines. A face on any other surface (B-spline,
//! swept, offset …) or bounded by any other curve is **skipped and
//! reported** in [`CadPart::skipped`] — never silently approximated. Only
//! a `CIRCLE` gives an exact [`CircleFeature`]: a round edge written as a
//! B-spline curve is drawn, and a note says its centre is not a snap
//! point.
//!
//! Entity attribute orders and the placement, circle and ellipse
//! definitions were checked against the published ISO 10303-42 schema
//! documentation (decisions.md, "Reference log — STEP entities"). What
//! could only be read in summary is marked ASSUMPTION (A35) where used.
//!
//! Each face is tessellated in its surface's (u, v) parameter plane: the
//! boundary loops are sampled (circles: chord error ≤ 0.05 mm, 2°–10°
//! steps; B-spline curves: split at their knots, then halved to the same
//! chord error), unwrapped across the periodic seam, triangulated by ear
//! clipping, refined until no interior edge spans more than one boundary
//! step, and lifted back onto the exact surface. Boundary points are the
//! exact edge samples, shared by both faces of an edge, so the mesh has no
//! cracks along edges.

mod nurbs;
pub mod part21;
pub mod sample;
mod triangulate;

use crate::mesh::{CircleFeature, Mesh, MeshError};
use glam::{DVec2, DVec3, Vec3};
use nurbs::{Knots, MAX_DEGREE, NurbsCurve, NurbsSurface};
use part21::{Exchange, Instance, Param, Part21Error, Record};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f64::consts::{FRAC_PI_2, PI, TAU};
use std::fmt;
use std::rc::Rc;

/// Chord tolerance for sampling curved edges, millimetres.
const CHORD_TOL_MM: f64 = 0.05;
/// Finest and coarsest angular sampling step.
const MIN_STEP: f64 = 2.0 * PI / 180.0;
const MAX_STEP: f64 = 10.0 * PI / 180.0;
/// Refinement passes per face (each halves the long interior edges).
const REFINE_PASSES: usize = 12;
// ASSUMPTION (STEP splines, U4 in docs/plan/m2-step.md): the three limits
// below are OpenStation's numbers for drawing an edge, not values from a
// standard.
/// How often one piece of a B-spline edge is halved at most.
const MAX_HALVINGS: usize = 12;
/// Most points one sampled B-spline edge has (the same cap as an arc).
const MAX_EDGE_POINTS: usize = 4096;
/// Samples of one B-spline or polyline edge closer together than this are
/// one sample: a micrometre, a fiftieth of the chord tolerance.
const MIN_GAP_MM: f64 = 1e-3;

/// A STEP file read into display geometry and exact features.
#[derive(Debug, Clone, PartialEq)]
pub struct CadPart {
    /// Tessellated faces with the part's edges as outline.
    pub mesh: Mesh,
    /// Every distinct circle among the part's edges.
    pub circles: Vec<CircleFeature>,
    /// Faces read.
    pub faces: usize,
    /// Faces left out, each with the reason.
    pub skipped: Vec<String>,
    /// Facts about the import worth showing the user (units assumed,
    /// assembly placements not applied, …).
    pub notes: Vec<String>,
    /// Millimetres per length unit of the file.
    pub mm_per_unit: f64,
}

/// Why a STEP file could not be imported.
#[derive(Debug, Clone, PartialEq)]
pub enum StepError {
    /// Not a well-formed Part 21 file.
    Parse(Part21Error),
    /// The file has no shells (no boundary-representation solid or
    /// surface model).
    NoShapes,
    /// Every face was skipped; the reasons, deduplicated.
    NoSupportedFaces(Vec<String>),
    /// The tessellation broke a mesh invariant.
    Mesh(MeshError),
}

impl fmt::Display for StepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(e) => write!(f, "not a readable STEP file ({e})"),
            Self::NoShapes => write!(
                f,
                "the STEP file holds no solid or surface model (no CLOSED_SHELL or OPEN_SHELL)"
            ),
            Self::NoSupportedFaces(why) => write!(
                f,
                "no face of the STEP file is in the supported subset: {}",
                why.join("; ")
            ),
            Self::Mesh(e) => write!(f, "the tessellated geometry is invalid: {e}"),
        }
    }
}

impl std::error::Error for StepError {}

impl From<Part21Error> for StepError {
    fn from(e: Part21Error) -> Self {
        Self::Parse(e)
    }
}

// ---- Geometry ---------------------------------------------------------------

/// A right-handed placement: origin and unit axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frame {
    pub(crate) o: DVec3,
    pub(crate) x: DVec3,
    pub(crate) y: DVec3,
    pub(crate) z: DVec3,
}

impl Frame {
    pub(crate) fn local(&self, p: DVec3) -> DVec3 {
        let d = p - self.o;
        DVec3::new(d.dot(self.x), d.dot(self.y), d.dot(self.z))
    }

    pub(crate) fn radial(&self, u: f64) -> DVec3 {
        self.x * u.cos() + self.y * u.sin()
    }
}

/// An edge's curve (the exact-CAD readers' common subset).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Curve {
    Line,
    /// `id` names the curve entity, so arcs of one circle merge into one
    /// feature.
    Circle {
        f: Frame,
        r: f64,
        id: u64,
    },
    Ellipse {
        f: Frame,
        a: f64,
        b: f64,
    },
    /// A B-spline curve, rational or not (STEP only).
    BSpline {
        c: Rc<NurbsCurve>,
        /// The curve entity, for messages.
        id: u64,
        /// The file calls it a circular arc (a rational curve of degree 2
        /// whose form says so). Only ever used to word a note: the form is
        /// for information, and no circle is taken from it.
        round: bool,
    },
    /// Straight pieces through these points in order, parameter 0 at the
    /// first point and one more at each next point (STEP only).
    Polyline(Rc<Vec<DVec3>>),
}

/// A face's surface (the exact-CAD readers' common subset).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Surface {
    Plane(Frame),
    Cylinder(Frame, f64),
    /// Placement, radius at v = 0, semi-angle (radians).
    Cone(Frame, f64, f64),
    Sphere(Frame, f64),
    /// Placement, major radius, minor radius.
    Torus(Frame, f64, f64),
}

/// Angular step for a curve of radius `r`: chord error ≤ the tolerance,
/// clamped to [2°, 10°].
pub(crate) fn arc_step(r: f64) -> f64 {
    // NaN radii fall through to the coarsest step too.
    if r.is_nan() || r <= CHORD_TOL_MM {
        return MAX_STEP;
    }
    (2.0 * (1.0 - CHORD_TOL_MM / r).acos()).clamp(MIN_STEP, MAX_STEP)
}

impl Surface {
    fn frame(&self) -> &Frame {
        match self {
            Self::Plane(f)
            | Self::Cylinder(f, _)
            | Self::Cone(f, _, _)
            | Self::Sphere(f, _)
            | Self::Torus(f, _, _) => f,
        }
    }

    /// Periodic in u, in v.
    fn periodic(&self) -> (bool, bool) {
        match self {
            Self::Plane(_) => (false, false),
            Self::Cylinder(..) | Self::Cone(..) | Self::Sphere(..) => (true, false),
            Self::Torus(..) => (true, true),
        }
    }

    /// Longest interior edge allowed in u and in v (∞: straight there).
    fn max_step(&self) -> (f64, f64) {
        match *self {
            Self::Plane(_) => (f64::INFINITY, f64::INFINITY),
            Self::Cylinder(_, r) => (arc_step(r), f64::INFINITY),
            Self::Cone(_, r, _) => (arc_step(r.abs()), f64::INFINITY),
            Self::Sphere(_, r) => (arc_step(r), arc_step(r)),
            Self::Torus(_, big, small) => (arc_step(big + small), arc_step(small)),
        }
    }

    /// Parameters of a point on (or near) the surface; u in (−π, π].
    pub(crate) fn uv(&self, p: DVec3) -> DVec2 {
        let l = self.frame().local(p);
        match *self {
            Self::Plane(_) => DVec2::new(l.x, l.y),
            Self::Cylinder(..) => DVec2::new(l.y.atan2(l.x), l.z),
            Self::Cone(_, r, a) => {
                // Beyond the apex the radius term is negative and the
                // point sits at the opposite angle.
                let u = if r + l.z * a.tan() < 0.0 {
                    (-l.y).atan2(-l.x)
                } else {
                    l.y.atan2(l.x)
                };
                DVec2::new(u, l.z)
            }
            Self::Sphere(_, r) => DVec2::new(l.y.atan2(l.x), (l.z / r).clamp(-1.0, 1.0).asin()),
            Self::Torus(_, big, _) => {
                let rho = l.x.hypot(l.y);
                DVec2::new(l.y.atan2(l.x), l.z.atan2(rho - big))
            }
        }
    }

    pub(crate) fn eval(&self, uv: DVec2) -> DVec3 {
        let (u, v) = (uv.x, uv.y);
        match *self {
            Self::Plane(f) => f.o + f.x * u + f.y * v,
            Self::Cylinder(f, r) => f.o + f.radial(u) * r + f.z * v,
            Self::Cone(f, r, a) => f.o + f.radial(u) * (r + v * a.tan()) + f.z * v,
            Self::Sphere(f, r) => f.o + f.radial(u) * (r * v.cos()) + f.z * (r * v.sin()),
            Self::Torus(f, big, small) => {
                f.o + f.radial(u) * (big + small * v.cos()) + f.z * (small * v.sin())
            }
        }
    }

    /// Lengths |∂σ/∂u| and |∂σ/∂v| at `at`: millimetres on the surface per
    /// unit of each parameter, so triangle shapes are judged as they look
    /// in 3D rather than in (angle, length) parameter space. Floored so a
    /// pole or apex does not collapse the scale to zero.
    fn metric(&self, at: DVec2) -> DVec2 {
        let v = at.y;
        let m = match *self {
            Self::Plane(_) => DVec2::ONE,
            Self::Cylinder(_, r) => DVec2::new(r, 1.0),
            Self::Cone(_, r, a) => DVec2::new((r + v * a.tan()).abs(), 1.0 / a.cos().abs()),
            Self::Sphere(_, r) => DVec2::new(r * v.cos().abs(), r),
            Self::Torus(_, big, small) => DVec2::new((big + small * v.cos()).abs(), small),
        };
        let finite = |x: f64| if x.is_finite() { x } else { 1.0 };
        let (mu, mv) = (finite(m.x), finite(m.y).max(1e-9));
        DVec2::new(mu.max(1e-3 * mv), mv)
    }

    /// Unit normal along ∂σ/∂u × ∂σ/∂v.
    fn normal(&self, uv: DVec2) -> DVec3 {
        let (u, v) = (uv.x, uv.y);
        match *self {
            Self::Plane(f) => f.z,
            Self::Cylinder(f, _) => f.radial(u),
            Self::Cone(f, r, a) => {
                let sign = if r + v * a.tan() < 0.0 { -1.0 } else { 1.0 };
                ((f.radial(u) - f.z * a.tan()) * sign).normalize_or_zero()
            }
            Self::Sphere(f, _) | Self::Torus(f, _, _) => f.radial(u) * v.cos() + f.z * v.sin(),
        }
    }

    /// Where a loop-less boundary collapses (sphere pole, cone apex): its
    /// v value, for a face bounded by one loop around the axis.
    fn collapse_v(&self, toward: Option<f64>) -> Option<f64> {
        match *self {
            Self::Cone(_, r, a) if a.tan().abs() > 1e-12 => Some(-r / a.tan()),
            Self::Sphere(..) => toward.map(|v| if v >= 0.0 { FRAC_PI_2 } else { -FRAC_PI_2 }),
            _ => None,
        }
    }
}

// ---- Entity access -----------------------------------------------------------

fn num(r: &Record, i: usize) -> Option<f64> {
    r.param(i)?.as_num()
}

fn reference(r: &Record, i: usize) -> Option<u64> {
    r.param(i)?.as_ref_id()
}

fn list(r: &Record, i: usize) -> &[Param] {
    r.param(i).and_then(Param::as_list).unwrap_or(&[])
}

fn boolean(r: &Record, i: usize) -> Option<bool> {
    r.param(i)?.as_bool()
}

/// What a complex instance is, for a message: the most telling of its
/// record names when it is a spline or a surface curve, else all of them.
fn complex_kind(inst: &Instance) -> String {
    const TELLING: [&str; 7] = [
        "RATIONAL_B_SPLINE_CURVE",
        "RATIONAL_B_SPLINE_SURFACE",
        "B_SPLINE_CURVE_WITH_KNOTS",
        "B_SPLINE_SURFACE_WITH_KNOTS",
        "B_SPLINE_CURVE",
        "B_SPLINE_SURFACE",
        "SURFACE_CURVE",
    ];
    TELLING
        .iter()
        .find(|name| inst.part(name).is_some())
        .map_or_else(
            || inst.names().collect::<Vec<_>>().join("+"),
            |name| (*name).to_owned(),
        )
}

struct Reader<'a> {
    ex: &'a Exchange,
    mm: f64,
    rad: f64,
    /// Sampled edges by EDGE_CURVE id, from its start to its end vertex.
    edges: HashMap<u64, Rc<Vec<DVec3>>>,
    /// Circles by CIRCLE id: the feature and the angle covered so far.
    circles: BTreeMap<u64, CircleFeature>,
    /// Edges read whose curve is a B-spline the file calls a circular arc:
    /// they are drawn but give no circle to snap to.
    round_spline_edges: usize,
}

/// One point of a face boundary and the edge leaving it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LoopPoint {
    pub(crate) p: DVec3,
    pub(crate) edge: Option<u64>,
}

/// One boundary loop of a face, in traversal order.
pub(crate) struct FaceLoop {
    pub(crate) points: Vec<LoopPoint>,
    /// Marked as the outer bound by the file (STEP); when no loop is, the
    /// tessellator takes the largest.
    pub(crate) outer: bool,
    /// The edge of each oriented edge, in order.
    pub(crate) edges: Vec<u64>,
}

/// A tessellated face: vertices, CCW triangles (seen from the face's
/// front) and its boundary segments with their edge ids.
pub(crate) struct FaceMesh {
    positions: Vec<DVec3>,
    triangles: Vec<[u32; 3]>,
    segments: Vec<(u64, [u32; 2])>,
    /// Triangles the clipper had to force (0 for clean boundaries).
    forced: usize,
}

impl Reader<'_> {
    fn rec(&self, id: u64) -> Result<&Record, String> {
        self.ex
            .record(id)
            .ok_or_else(|| format!("#{id} is missing or not a simple instance"))
    }

    fn point(&self, id: u64) -> Result<DVec3, String> {
        let r = self.rec(id)?;
        if r.name != "CARTESIAN_POINT" {
            return Err(format!("#{id} is a {}, not a CARTESIAN_POINT", r.name));
        }
        let c: Vec<f64> = list(r, 1).iter().filter_map(Param::as_num).collect();
        match c.as_slice() {
            [x, y, z] => Ok(DVec3::new(*x, *y, *z) * self.mm),
            _ => Err(format!("#{id} is not a 3D point")),
        }
    }

    fn direction(&self, id: u64) -> Result<DVec3, String> {
        let r = self.rec(id)?;
        let c: Vec<f64> = list(r, 1).iter().filter_map(Param::as_num).collect();
        match c.as_slice() {
            [x, y, z] => DVec3::new(*x, *y, *z)
                .try_normalize()
                .ok_or_else(|| format!("#{id} is a zero direction")),
            _ => Err(format!("#{id} is not a 3D direction")),
        }
    }

    /// AXIS2_PLACEMENT_3D(name, location, axis?, ref_direction?): z = axis
    /// or (0,0,1); x = ref_direction projected normal to z, defaulting to
    /// (1,0,0) — (0,1,0) when z is ±(1,0,0) — per build_axes and
    /// first_proj_axis; y = z × x.
    fn placement(&self, id: u64) -> Result<Frame, String> {
        let r = self.rec(id)?;
        if r.name != "AXIS2_PLACEMENT_3D" {
            return Err(format!("#{id} is a {}, not an AXIS2_PLACEMENT_3D", r.name));
        }
        let o = self.point(reference(r, 1).ok_or("placement without a location")?)?;
        let z = match reference(r, 2) {
            Some(a) => self.direction(a)?,
            None => DVec3::Z,
        };
        let v = match reference(r, 3) {
            Some(d) => self.direction(d)?,
            None if z == DVec3::X || z == -DVec3::X => DVec3::Y,
            None => DVec3::X,
        };
        let x = (v - z * v.dot(z))
            .try_normalize()
            .ok_or_else(|| format!("#{id}: ref_direction is parallel to the axis"))?;
        Ok(Frame {
            o,
            x,
            y: z.cross(x).normalize(),
            z,
        })
    }

    /// The curve `#id`, told by its simple name or, for a complex
    /// instance, by the records it holds.
    ///
    /// Attribute orders (STEP Tools merged AP schema pages and ISO
    /// 10303-42 as published in the SMRL, opened 2026-12-23): `polyline`:
    /// name, points (4.5.33); `surface_curve`, `seam_curve`,
    /// `intersection_curve` and `bounded_surface_curve`: name, curve_3d,
    /// associated_geometry, master_representation; `trimmed_curve`: name,
    /// basis_curve, … — the edge's vertices trim the curve, so the
    /// wrappers read as the 3D curve they carry.
    fn curve(&self, id: u64, depth: usize) -> Result<Curve, String> {
        let r = match self.inst(id)? {
            Instance::Simple(r) => r,
            complex @ Instance::Complex(_) => return self.complex_curve(id, complex, depth),
        };
        match r.name.as_str() {
            "LINE" => Ok(Curve::Line),
            "CIRCLE" => {
                let f = self.placement(reference(r, 1).ok_or("circle without a placement")?)?;
                let radius = num(r, 2).ok_or("circle without a radius")? * self.mm;
                if radius.is_nan() || radius <= 0.0 {
                    return Err(format!("circle #{id} has radius {radius}"));
                }
                Ok(Curve::Circle { f, r: radius, id })
            }
            "ELLIPSE" => {
                let f = self.placement(reference(r, 1).ok_or("ellipse without a placement")?)?;
                let a = num(r, 2).ok_or("ellipse without semi_axis_1")? * self.mm;
                let b = num(r, 3).ok_or("ellipse without semi_axis_2")? * self.mm;
                if !(a > 0.0 && b > 0.0) {
                    return Err(format!("ellipse #{id} has a zero semi-axis"));
                }
                Ok(Curve::Ellipse { f, a, b })
            }
            "POLYLINE" => {
                let mut points = Vec::new();
                for p in list(r, 1) {
                    let pid = p.as_ref_id().ok_or_else(|| {
                        format!("polyline #{id}: one of its points is not a point")
                    })?;
                    points.push(self.point(pid)?);
                }
                if points.len() < 2 {
                    return Err(format!("polyline #{id} has fewer than two points"));
                }
                Ok(Curve::Polyline(Rc::new(points)))
            }
            // The two names without knots of their own are sent here too,
            // so the reason says what the instance lacks.
            "B_SPLINE_CURVE_WITH_KNOTS"
            | "UNIFORM_CURVE"
            | "QUASI_UNIFORM_CURVE"
            | "BEZIER_CURVE"
            | "B_SPLINE_CURVE"
            | "RATIONAL_B_SPLINE_CURVE" => self.spline_curve(id),
            // Curves on surfaces and trimmed curves carry a 3D curve first.
            "SURFACE_CURVE"
            | "SEAM_CURVE"
            | "INTERSECTION_CURVE"
            | "BOUNDED_SURFACE_CURVE"
            | "TRIMMED_CURVE"
                if depth < 4 =>
            {
                self.curve(
                    reference(r, 1).ok_or("curve without its 3D curve")?,
                    depth + 1,
                )
            }
            other => Err(format!("edge curve {other} is not supported")),
        }
    }

    /// The curve of a complex instance. A surface curve written this way
    /// (`BOUNDED_SURFACE_CURVE` with `SURFACE_CURVE`, and the seam and
    /// intersection kinds, which add no attribute) keeps its attributes in
    /// its `SURFACE_CURVE` record — the 3D curve first, because a partial
    /// record holds no name — and reads as that 3D curve. A B-spline
    /// curve (every rational one is a complex instance) has a
    /// `B_SPLINE_CURVE` record.
    fn complex_curve(&self, id: u64, inst: &Instance, depth: usize) -> Result<Curve, String> {
        if depth < 4
            && let Some(on_surface) = inst.part("SURFACE_CURVE")
        {
            let curve_3d = on_surface
                .param(0)
                .and_then(Param::as_ref_id)
                .ok_or("curve without its 3D curve")?;
            return self.curve(curve_3d, depth + 1);
        }
        if self.is_a(id, "B_SPLINE_CURVE") {
            return self.spline_curve(id);
        }
        Err(format!(
            "edge curve {} is not supported",
            complex_kind(inst)
        ))
    }

    /// The B-spline curve `#id`, ready to sample.
    fn spline_curve(&self, id: u64) -> Result<Curve, String> {
        let data = self.bspline_curve_data(id)?;
        // ASSUMPTION (STEP splines, section 3 of docs/plan/m2-step.md): a
        // round edge written as a spline is told by the spelling
        // `.CIRCULAR_ARC.` of its curve_form on a rational curve of degree
        // 2. The enumeration's text was not opened; the form is "for
        // information only" (ISO 10303-42 4.5.34), so it only words a
        // note and never decides geometry.
        let round = data.degree == 2 && data.weights.is_some() && data.form == "CIRCULAR_ARC";
        Ok(Curve::BSpline {
            c: Rc::new(data.nurbs(id)?),
            id,
            round,
        })
    }

    /// The surface `#id`, told by its simple name or, for a complex
    /// instance, by the records it holds (a B-spline surface is named
    /// until the spline faces are read).
    fn surface(&self, id: u64) -> Result<Surface, String> {
        let r = match self.inst(id)? {
            Instance::Simple(r) => r,
            complex @ Instance::Complex(_) => {
                return Err(format!(
                    "surface {} is not supported",
                    complex_kind(complex)
                ));
            }
        };
        let frame = || self.placement(reference(r, 1).ok_or("surface without a placement")?);
        let len = |i: usize, what: &str| -> Result<f64, String> {
            let v = num(r, i).ok_or_else(|| format!("{} without {what}", r.name))? * self.mm;
            if v.is_finite() {
                Ok(v)
            } else {
                Err(format!("{} has a non-finite {what}", r.name))
            }
        };
        match r.name.as_str() {
            "PLANE" => Ok(Surface::Plane(frame()?)),
            "CYLINDRICAL_SURFACE" => Ok(Surface::Cylinder(frame()?, len(2, "radius")?)),
            "CONICAL_SURFACE" => {
                let semi = num(r, 3).ok_or("cone without a semi_angle")? * self.rad;
                if !(semi.abs() > 1e-9 && semi.abs() < FRAC_PI_2) {
                    return Err(format!("cone #{id} has semi-angle {semi} rad"));
                }
                Ok(Surface::Cone(frame()?, len(2, "radius")?, semi))
            }
            "SPHERICAL_SURFACE" => Ok(Surface::Sphere(frame()?, len(2, "radius")?)),
            "TOROIDAL_SURFACE" => {
                let (big, small) = (len(2, "major_radius")?, len(3, "minor_radius")?);
                if !(small > 0.0 && big > small) {
                    return Err(format!(
                        "torus #{id} is not a ring torus (major {big}, minor {small})"
                    ));
                }
                Ok(Surface::Torus(frame()?, big, small))
            }
            other => Err(format!("surface {other} is not supported")),
        }
    }

    fn vertex(&self, id: u64) -> Result<DVec3, String> {
        let r = self.rec(id)?;
        if r.name != "VERTEX_POINT" {
            return Err(format!("#{id} is a {}, not a VERTEX_POINT", r.name));
        }
        self.point(reference(r, 1).ok_or("vertex without a point")?)
    }

    /// EDGE_CURVE(name, start, end, geometry, same_sense), sampled from its
    /// start vertex to its end vertex. same_sense true means the edge runs
    /// along the curve's increasing parameter (ISO 10303-42 5.5.5
    /// edge_curve: "The sense of an edge is from the edge start vertex to
    /// the edge end vertex; the sense of a curve is in the direction of
    /// increasing parameter"; the curve "is implicitly trimmed by the
    /// vertices of the edge").
    fn edge(&mut self, id: u64) -> Result<Rc<Vec<DVec3>>, String> {
        if let Some(e) = self.edges.get(&id) {
            return Ok(Rc::clone(e));
        }
        let r = self.rec(id)?;
        if r.name != "EDGE_CURVE" {
            return Err(format!("#{id} is a {}, not an EDGE_CURVE", r.name));
        }
        let (vs, ve) = (
            reference(r, 1).ok_or("edge without a start vertex")?,
            reference(r, 2).ok_or("edge without an end vertex")?,
        );
        let (s, e) = (self.vertex(vs)?, self.vertex(ve)?);
        let curve = self.curve(reference(r, 3).ok_or("edge without a curve")?, 0)?;
        let sense = boolean(r, 4).unwrap_or(true);
        let closed = vs == ve || s.distance(e) <= 1e-9 * (1.0 + s.length());
        let points = sample_edge(&curve, s, e, sense, closed, &mut self.circles)
            .map_err(|why| format!("edge #{id} {why}"))?;
        if matches!(curve, Curve::BSpline { round: true, .. }) {
            self.round_spline_edges += 1;
        }
        let rc = Rc::new(points);
        self.edges.insert(id, Rc::clone(&rc));
        Ok(rc)
    }

    /// The boundary loops of a face, in traversal order.
    fn loops(&mut self, bounds: &[Param]) -> Result<Vec<FaceLoop>, String> {
        let mut out = Vec::new();
        for b in bounds {
            let bid = b.as_ref_id().ok_or("a face bound is not a reference")?;
            let br = self.rec(bid)?.clone();
            let outer = match br.name.as_str() {
                "FACE_OUTER_BOUND" => true,
                "FACE_BOUND" => false,
                other => return Err(format!("face bound {other} is not supported")),
            };
            let bound_sense = boolean(&br, 2).unwrap_or(true);
            let lid = reference(&br, 1).ok_or("face bound without a loop")?;
            let lr = self.rec(lid)?.clone();
            let mut edges = Vec::new();
            let mut points = match lr.name.as_str() {
                "EDGE_LOOP" => {
                    let mut pts = Vec::new();
                    for oe in list(&lr, 1) {
                        let oid = oe.as_ref_id().ok_or("loop item is not a reference")?;
                        let or = self.rec(oid)?.clone();
                        if or.name != "ORIENTED_EDGE" {
                            return Err(format!("loop item {} is not supported", or.name));
                        }
                        let eid = reference(&or, 3).ok_or("oriented edge without an edge")?;
                        edges.push(eid);
                        let poly = self.edge(eid)?;
                        let forward = boolean(&or, 4).unwrap_or(true);
                        let n = poly.len();
                        for k in 0..n.saturating_sub(1) {
                            let p = if forward { poly[k] } else { poly[n - 1 - k] };
                            pts.push(LoopPoint { p, edge: Some(eid) });
                        }
                    }
                    pts
                }
                "VERTEX_LOOP" => {
                    let vid = reference(&lr, 1).ok_or("vertex loop without a vertex")?;
                    vec![LoopPoint {
                        p: self.vertex(vid)?,
                        edge: None,
                    }]
                }
                "POLY_LOOP" => {
                    let mut pts = Vec::new();
                    for p in list(&lr, 1) {
                        let pid = p.as_ref_id().ok_or("poly loop item is not a reference")?;
                        pts.push(LoopPoint {
                            p: self.point(pid)?,
                            edge: None,
                        });
                    }
                    pts
                }
                other => return Err(format!("loop {other} is not supported")),
            };
            if !bound_sense {
                reverse_loop(&mut points);
            }
            if !points.is_empty() {
                out.push(FaceLoop {
                    points,
                    outer,
                    edges,
                });
            }
        }
        Ok(out)
    }

    /// ADVANCED_FACE / FACE_SURFACE(name, bounds, surface, same_sense).
    fn face(&mut self, id: u64) -> Result<FaceMesh, String> {
        let r = self.rec(id)?.clone();
        if r.name != "ADVANCED_FACE" && r.name != "FACE_SURFACE" {
            return Err(format!("face {} is not supported", r.name));
        }
        let surface = self.surface(reference(&r, 2).ok_or("face without a surface")?)?;
        // ASSUMPTION (A35): same_sense false flips the face normal against
        // the surface normal.
        let sense = if boolean(&r, 3).unwrap_or(true) {
            1.0
        } else {
            -1.0
        };
        let loops = self.loops(list(&r, 1))?;
        tessellate(&surface, sense, &loops)
    }
}

/// An edge from its start `s` to its end `e` along `curve` (`sense`: the
/// edge runs with the curve's parameter), sampled for display; the ends
/// are the exact vertices. A circle's angle covered is added to its
/// feature in `circles`; a B-spline curve or a polyline never gives a
/// circle.
///
/// # Errors
/// What is wrong with the edge, worded to follow its name ("runs against
/// its curve #7"): only a B-spline curve or a polyline that does not close
/// can refuse an edge — one whose end lies before its start along the
/// curve, or at the same place.
pub(crate) fn sample_edge(
    curve: &Curve,
    s: DVec3,
    e: DVec3,
    sense: bool,
    closed: bool,
    circles: &mut BTreeMap<u64, CircleFeature>,
) -> Result<Vec<DVec3>, String> {
    match curve {
        Curve::Line => Ok(vec![s, e]),
        &Curve::Circle {
            f,
            r: radius,
            id: cid,
        } => {
            let ang = |p: DVec3| {
                let l = f.local(p);
                l.y.atan2(l.x)
            };
            let sweep = sweep(ang(s), ang(e), sense, closed);
            let feature = circles.entry(cid).or_insert(CircleFeature {
                centre: f.o,
                axis: f.z,
                radius,
                sweep: 0.0,
            });
            feature.sweep = (feature.sweep + sweep.abs()).min(TAU);
            Ok(sample_arc(s, e, ang(s), sweep, arc_step(radius), |t| {
                f.o + f.radial(t) * radius
            }))
        }
        &Curve::Ellipse { f, a, b } => {
            let ang = |p: DVec3| {
                let l = f.local(p);
                (l.y / b).atan2(l.x / a)
            };
            let sweep = sweep(ang(s), ang(e), sense, closed);
            Ok(sample_arc(s, e, ang(s), sweep, arc_step(a.max(b)), |t| {
                f.o + f.x * (a * t.cos()) + f.y * (b * t.sin())
            }))
        }
        Curve::BSpline { c, id, .. } => {
            sample_spline(c, s, e, sense, closed).map_err(|why| format!("{why} #{id}"))
        }
        Curve::Polyline(points) => {
            sample_polyline(points, s, e, sense, closed).map_err(str::to_owned)
        }
    }
}

/// Where an edge runs on a curve that is given by its parameter: the
/// parameters of its start and of its end, the end greater when the edge
/// runs with the curve (`sense`) and smaller when it runs against it. On a
/// curve that closes the end may lie one turn outside the range `(lo,
/// hi)`: the edge then crosses the place where the curve starts and ends.
///
/// `ts` and `te` are the parameters of the start and end vertices. A
/// closed edge (one vertex at both ends) covers the whole curve: from its
/// vertex round to it again when the curve closes, else from one end of
/// the range to the other.
///
/// # Errors
/// On a curve that does not close: the end vertex lies before the start
/// (seen along the edge's direction), or at the same parameter.
fn edge_range(
    (ts, te): (f64, f64),
    sense: bool,
    edge_closed: bool,
    curve_closed: bool,
    (lo, hi): (f64, f64),
) -> Result<(f64, f64), &'static str> {
    let turn = if sense { hi - lo } else { lo - hi };
    if edge_closed {
        return Ok(if curve_closed {
            (ts, ts + turn)
        } else if sense {
            (lo, hi)
        } else {
            (hi, lo)
        });
    }
    // How far the end lies ahead of the start, along the edge.
    let ahead = if sense { te - ts } else { ts - te };
    if ahead > 0.0 {
        Ok((ts, te))
    } else if curve_closed {
        // Behind the start (or at it): reached by going round.
        Ok((ts, te + turn))
    } else if ahead < 0.0 {
        Err("runs against its curve")
    } else {
        Err("has both its ends at one place on its curve")
    }
}

/// Distance from `p` to the segment from `a` to `b`.
fn off_chord(p: DVec3, a: DVec3, b: DVec3) -> f64 {
    let d = b - a;
    let len2 = d.length_squared();
    let f = if len2 > 0.0 {
        ((p - a).dot(d) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    p.distance(a + d * f)
}

/// Adds to `out` the samples of the curve `at` after `a` up to and with
/// `b` (each a parameter and its point): the piece is halved, `depth`
/// times at most, while the curve at a quarter, half or three quarters of
/// it lies farther than the chord tolerance from its chord. `None` when
/// `out` would pass [`MAX_EDGE_POINTS`].
fn halve(
    at: &dyn Fn(f64) -> DVec3,
    a: (f64, DVec3),
    b: (f64, DVec3),
    depth: usize,
    out: &mut Vec<DVec3>,
) -> Option<()> {
    if depth > 0 {
        let quarters = [0.25, 0.5, 0.75].map(|f| at(a.0 + (b.0 - a.0) * f));
        if quarters
            .iter()
            .any(|p| off_chord(*p, a.1, b.1) > CHORD_TOL_MM)
        {
            let mid = (a.0 + (b.0 - a.0) * 0.5, quarters[1]);
            halve(at, a, mid, depth - 1, out)?;
            return halve(at, mid, b, depth - 1, out);
        }
    }
    if out.len() >= MAX_EDGE_POINTS {
        return None;
    }
    out.push(b.1);
    Some(())
}

/// Samples from the start vertex `s` to the end vertex `e`, given the
/// points computed between them (`inner` runs from the smaller parameter
/// to the greater; `reversed`: the edge runs the other way). The ends are
/// the exact vertices, and a sample that sits on top of the one before it
/// or of the end vertex is left out.
fn between_vertices(s: DVec3, e: DVec3, mut inner: Vec<DVec3>, reversed: bool) -> Vec<DVec3> {
    if reversed {
        inner.reverse();
    }
    let mut out = Vec::with_capacity(inner.len() + 2);
    out.push(s);
    for p in inner {
        if out.last().is_none_or(|q| q.distance(p) > MIN_GAP_MM) {
            out.push(p);
        }
    }
    while out.len() > 1 && out.last().is_some_and(|q| q.distance(e) <= MIN_GAP_MM) {
        out.pop();
    }
    out.push(e);
    out
}

/// An edge on a B-spline curve, from `s` to `e`. The vertices are placed
/// on the curve by point inversion; the stretch between them is cut at
/// every knot (and where a closed curve starts and ends), each piece into
/// as many parts as the degree, and each part halved until the curve stays
/// within the chord tolerance of its chord.
fn sample_spline(
    c: &NurbsCurve,
    s: DVec3,
    e: DVec3,
    sense: bool,
    closed: bool,
) -> Result<Vec<DVec3>, &'static str> {
    let (lo, hi) = c.domain();
    let period = hi - lo;
    let wraps = c.closed();
    // A closed edge has one vertex; on a curve that does not close it is
    // not asked for at all (the edge is the whole curve). Nothing checks
    // yet that the vertex is where such a curve starts: when it is not,
    // the samples leave the vertex for the curve's start and come back to
    // it from the curve's end (the check waits for the file's tolerance,
    // which the B-spline faces bring).
    let ts = if closed && !wraps {
        lo
    } else {
        c.invert(s, None).0
    };
    let te = if closed { ts } else { c.invert(e, None).0 };
    let (a, b) = edge_range((ts, te), sense, closed, wraps, (lo, hi))?;
    let (from, to) = (a.min(b), a.max(b));

    // Where the pieces meet: the knots between `from` and `to`. On a
    // closed curve the stretch may leave the range by up to one turn to
    // either side, and the place where the curve starts and ends is a
    // knot as well.
    let mut cuts = vec![from];
    let turns: &[f64] = if wraps { &[-1.0, 0.0, 1.0] } else { &[0.0] };
    for turn in turns {
        let seam = wraps.then_some(lo);
        cuts.extend(
            seam.into_iter()
                .chain(c.knots().interior_knots())
                .map(|x| x + turn * period)
                .filter(|x| *x > from && *x < to),
        );
    }
    cuts.push(to);
    if cuts.len() > MAX_EDGE_POINTS {
        // More knots than an edge may have points: even steps instead.
        #[allow(clippy::cast_precision_loss)]
        let even = |i: usize| from + (to - from) * (i as f64 / (MAX_EDGE_POINTS - 1) as f64);
        cuts = (0..MAX_EDGE_POINTS).map(even).collect();
    }
    let pieces = cuts.len() - 1;
    let parts = c
        .knots()
        .degree()
        .min((MAX_EDGE_POINTS - 1) / pieces)
        .max(1);

    let at = |t: f64| {
        c.eval(if wraps {
            lo + (t - lo).rem_euclid(period)
        } else {
            t
        })
    };
    #[allow(clippy::cast_precision_loss)]
    let sampled = |depth: usize| -> Option<Vec<DVec3>> {
        let mut prev = (from, at(from));
        let mut out = vec![prev.1];
        for piece in cuts.windows(2) {
            for j in 1..=parts {
                let t = if j == parts {
                    piece[1]
                } else {
                    piece[0] + (piece[1] - piece[0]) * (j as f64 / parts as f64)
                };
                let next = (t, at(t));
                halve(&at, prev, next, depth, &mut out)?;
                prev = next;
            }
        }
        Some(out)
    };
    // As fine as the chord tolerance asks; when that takes more points
    // than an edge may have, one halving less, and so on. Without any
    // halving the parts alone always fit.
    let points = (0..=MAX_HALVINGS)
        .rev()
        .find_map(sampled)
        .unwrap_or_default();
    // The two ends become the vertices themselves.
    let inner = points
        .get(1..points.len().saturating_sub(1))
        .map(<[DVec3]>::to_vec)
        .unwrap_or_default();
    Ok(between_vertices(s, e, inner, b < a))
}

/// The parameter of the point of a polyline nearest to `q`: the number of
/// the piece (from 0) plus how far along it (ISO 10303-42 4.5.33).
fn polyline_parameter(points: &[DVec3], q: DVec3) -> f64 {
    let mut best = (0.0, f64::INFINITY);
    #[allow(clippy::cast_precision_loss)]
    for (i, pair) in points.windows(2).enumerate() {
        let d = pair[1] - pair[0];
        let len2 = d.length_squared();
        let f = if len2 > 0.0 {
            ((q - pair[0]).dot(d) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dist = q.distance_squared(pair[0] + d * f);
        if dist < best.1 {
            best = (i as f64 + f, dist);
        }
    }
    best.0
}

/// An edge on a polyline, from `s` to `e`: the vertices, and between them
/// the polyline's own points in the order the edge passes them. The
/// polyline closes when its last point is its first (within the same
/// tolerance that makes an edge's two vertices one).
fn sample_polyline(
    points: &[DVec3],
    s: DVec3,
    e: DVec3,
    sense: bool,
    closed: bool,
) -> Result<Vec<DVec3>, &'static str> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return Ok(vec![s, e]);
    };
    let pieces = points.len() - 1;
    if pieces == 0 {
        return Ok(vec![s, e]);
    }
    #[allow(clippy::cast_precision_loss)]
    let range = (0.0, pieces as f64);
    let wraps = first.distance(*last) <= 1e-9 * (1.0 + first.length());
    let ts = polyline_parameter(points, s);
    let te = if closed {
        ts
    } else {
        polyline_parameter(points, e)
    };
    let (a, b) = edge_range((ts, te), sense, closed, wraps, range)?;
    let (from, to) = (a.min(b), a.max(b));
    // The points at whole parameters strictly between the two ends; a
    // closed polyline is passed round its end (its last point is its
    // first).
    #[allow(clippy::cast_possible_truncation)]
    let (after, before) = (from.floor() as i64 + 1, to.ceil() as i64);
    let turn = i64::try_from(pieces).unwrap_or(i64::MAX);
    let inner: Vec<DVec3> = (after..before)
        .filter_map(|k| {
            let at = if wraps { k.rem_euclid(turn) } else { k };
            points.get(usize::try_from(at).ok()?).copied()
        })
        .collect();
    Ok(between_vertices(s, e, inner, b < a))
}

/// Signed angle from `a0` to `a1` along the curve: positive with the
/// parameter, a full turn for a closed edge.
pub(crate) fn sweep(a0: f64, a1: f64, sense: bool, closed: bool) -> f64 {
    if closed {
        return if sense { TAU } else { -TAU };
    }
    let mut d = (a1 - a0).rem_euclid(TAU);
    if sense {
        if d <= 1e-12 {
            d = TAU;
        }
        d
    } else {
        let back = (TAU - d).rem_euclid(TAU);
        -(if back <= 1e-12 { TAU } else { back })
    }
}

/// Points from `s` to `e` along a parametric arc starting at angle `t0`
/// and turning `sweep`; the ends are the exact vertices.
pub(crate) fn sample_arc(
    s: DVec3,
    e: DVec3,
    t0: f64,
    sweep: f64,
    step: f64,
    at: impl Fn(f64) -> DVec3,
) -> Vec<DVec3> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = ((sweep.abs() / step).ceil() as usize).clamp(1, 4096);
    let mut out = Vec::with_capacity(n + 1);
    out.push(s);
    #[allow(clippy::cast_precision_loss)]
    for k in 1..n {
        out.push(at(t0 + sweep * k as f64 / n as f64));
    }
    out.push(e);
    out
}

// ---- B-spline data -----------------------------------------------------------
//
// A spline is written either as one simple instance or as a complex
// instance (`#n=(A(…)B(…));`), whose partial records each hold only the
// attributes their own entity declares; rational splines are always
// complex. The accessors below find the records by name, so they read
// both forms and do not depend on the order of the partial records.
//
// Attribute orders (STEP Tools merged AP schema pages, opened 2026-12-23;
// decisions.md, "STEP B-spline faces and assembly placements"):
//
// - b_spline_curve: degree, control_points_list, curve_form, closed_curve,
//   self_intersect; b_spline_curve_with_knots adds knot_multiplicities,
//   knots, knot_spec; rational_b_spline_curve adds weights_data.
// - b_spline_surface: u_degree, v_degree, control_points_list (the outer
//   list runs in u), surface_form, u_closed, v_closed, self_intersect;
//   b_spline_surface_with_knots adds u_multiplicities, v_multiplicities,
//   u_knots, v_knots, knot_spec; rational_b_spline_surface adds
//   weights_data.
// - A simple instance writes the name first, then these in order.
//
// ASSUMPTION (STEP splines, U5 in docs/plan/m2-step.md): the uniform,
// quasi-uniform and Bézier subtypes add no attribute of their own (their
// knots follow from the degree and the number of control points), so a
// simple instance of one holds the name and the b_spline attributes, and
// a complex instance holds an empty record of that name. Their schema
// pages were not opened and no public exporter file seen uses them; an
// instance with fewer attributes than that is reported as bad data.
//
// knot_spec is not read: the knot lists are explicit.

/// Where a spline's knots come from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum KnotData {
    /// The multiplicities and distinct knots a `…_WITH_KNOTS` record
    /// lists.
    Listed {
        /// Multiplicity of each distinct knot.
        mults: Vec<i64>,
        /// The distinct knots.
        knots: Vec<f64>,
    },
    /// `UNIFORM_CURVE` / `UNIFORM_SURFACE`.
    Uniform,
    /// `QUASI_UNIFORM_CURVE` / `QUASI_UNIFORM_SURFACE`.
    QuasiUniform,
    /// `BEZIER_CURVE` / `BEZIER_SURFACE`.
    Bezier,
}

impl KnotData {
    /// The knot vector for `count` control points of `degree`.
    fn knots(&self, degree: usize, count: usize) -> Result<Knots, String> {
        match self {
            Self::Listed { mults, knots } => {
                Knots::from_multiplicities(degree, count, mults, knots)
            }
            Self::Uniform => Knots::uniform(degree, count),
            Self::QuasiUniform => Knots::quasi_uniform(degree, count),
            Self::Bezier => Knots::bezier(degree, count),
        }
    }
}

/// A B-spline curve as its instance writes it, lengths in millimetres.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CurveData {
    pub(crate) degree: usize,
    /// Control points, millimetres.
    pub(crate) points: Vec<DVec3>,
    /// One weight per control point when the curve is rational.
    pub(crate) weights: Option<Vec<f64>>,
    pub(crate) knots: KnotData,
    /// `curve_form` as written. Informational: only ever used to word a
    /// note, never to decide geometry.
    pub(crate) form: String,
    /// `closed_curve` as written (`None` for unknown). Informational: the
    /// curve data takes precedence, so closure is computed from it.
    pub(crate) closed_flag: Option<bool>,
}

impl CurveData {
    /// The curve ready to evaluate.
    ///
    /// # Errors
    /// `B-spline #id: <what is wrong>` when the data breaks a rule (knot
    /// sums, weights, degree).
    pub(crate) fn nurbs(&self, id: u64) -> Result<NurbsCurve, String> {
        self.knots
            .knots(self.degree, self.points.len())
            .and_then(|k| NurbsCurve::new(k, self.points.clone(), self.weights.clone()))
            .map_err(|e| format!("B-spline #{id}: {e}"))
    }
}

/// A B-spline surface as its instance writes it, lengths in millimetres.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SurfaceData {
    /// Degree in u, in v.
    pub(crate) degree: (usize, usize),
    /// Control points along u, along v.
    pub(crate) size: (usize, usize),
    /// Control points, millimetres: point (i, j) — i along u — is entry
    /// `i * size.1 + j`.
    pub(crate) points: Vec<DVec3>,
    /// One weight per control point, in the same order, when the surface
    /// is rational.
    pub(crate) weights: Option<Vec<f64>>,
    /// Knots in u, in v.
    pub(crate) knots: (KnotData, KnotData),
    /// `surface_form` as written. Informational only.
    pub(crate) form: String,
    /// `u_closed`, `v_closed` as written (`None` for unknown).
    /// Informational: closure is computed from the surface data.
    pub(crate) closed_flags: (Option<bool>, Option<bool>),
}

impl SurfaceData {
    /// The surface ready to evaluate.
    ///
    /// # Errors
    /// `B-spline #id: <what is wrong>` when the data breaks a rule (knot
    /// sums, weights, degree).
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first called by the spline faces (M2-c3)")
    )]
    pub(crate) fn nurbs(&self, id: u64) -> Result<NurbsSurface, String> {
        let build = || {
            let ku = self
                .knots
                .0
                .knots(self.degree.0, self.size.0)
                .map_err(|e| format!("in u, {e}"))?;
            let kv = self
                .knots
                .1
                .knots(self.degree.1, self.size.1)
                .map_err(|e| format!("in v, {e}"))?;
            NurbsSurface::new(ku, kv, self.points.clone(), self.weights.clone())
        };
        build().map_err(|e| format!("B-spline #{id}: {e}"))
    }
}

/// The attribute groups of one spline instance, whichever form it has.
struct SplineRecords<'a> {
    /// The `b_spline_curve` / `b_spline_surface` attributes, without the
    /// name.
    base: &'a [Param],
    /// The attributes a `…_WITH_KNOTS` record adds; empty for a
    /// default-knot kind.
    listed: &'a [Param],
    /// The default-knot kind, when the instance is one.
    default: Option<KnotData>,
    /// `weights_data` of a rational spline.
    weights: Option<&'a Param>,
}

impl<'a> Reader<'a> {
    /// The instance `#id`, simple or complex.
    fn inst(&self, id: u64) -> Result<&'a Instance, String> {
        self.ex.get(id).ok_or_else(|| format!("#{id} is missing"))
    }

    /// Whether `#id` is a simple instance of type `name` or a complex
    /// instance with a record of that type.
    fn is_a(&self, id: u64, name: &str) -> bool {
        self.ex.get(id).is_some_and(|i| i.part(name).is_some())
    }

    /// The records of the spline `#id`. `kind` is `CURVE` or `SURFACE`,
    /// `base_len` the number of attributes `b_spline_<kind>` declares.
    fn spline_records(
        &self,
        id: u64,
        kind: &str,
        base_len: usize,
    ) -> Result<SplineRecords<'a>, String> {
        let inst = self.inst(id)?;
        let base_name = format!("B_SPLINE_{kind}");
        let with_knots = format!("B_SPLINE_{kind}_WITH_KNOTS");
        let rational = format!("RATIONAL_B_SPLINE_{kind}");
        let defaults = [
            (format!("UNIFORM_{kind}"), KnotData::Uniform),
            (format!("QUASI_UNIFORM_{kind}"), KnotData::QuasiUniform),
            (format!("BEZIER_{kind}"), KnotData::Bezier),
        ];
        let default_of = |has: &dyn Fn(&str) -> bool| {
            defaults
                .iter()
                .find(|(name, _)| has(name))
                .map(|(_, knots)| knots.clone())
        };
        let named = |e: String| format!("B-spline #{id}: {e}");
        // A b_spline_<kind> must also be one of the four knot subtypes.
        let no_knots = || {
            named(format!(
                "it carries no knots (no {with_knots}, UNIFORM_{kind}, QUASI_UNIFORM_{kind} or \
                 BEZIER_{kind} record)"
            ))
        };
        let short = || named("it has too few attributes".to_owned());
        let not_a_spline = || format!("#{id} is not a B-spline {}", kind.to_ascii_lowercase());
        match inst {
            Instance::Simple(r) => {
                let default = default_of(&|name| r.name == name);
                if r.name != with_knots && default.is_none() {
                    return Err(if r.name == base_name || r.name == rational {
                        no_knots()
                    } else {
                        not_a_spline()
                    });
                }
                Ok(SplineRecords {
                    base: r.params.get(1..=base_len).ok_or_else(short)?,
                    listed: r.params.get(base_len + 1..).unwrap_or(&[]),
                    default,
                    weights: None,
                })
            }
            Instance::Complex(_) => {
                let base = inst.part(&base_name).ok_or_else(not_a_spline)?;
                let (listed, default) = match inst.part(&with_knots) {
                    Some(r) => (r.params.as_slice(), None),
                    None => {
                        let found = default_of(&|name| inst.part(name).is_some());
                        (&[][..], Some(found.ok_or_else(no_knots)?))
                    }
                };
                let weights = match inst.part(&rational) {
                    Some(r) => Some(
                        r.param(0)
                            .ok_or_else(|| named("its weights are missing".to_owned()))?,
                    ),
                    None => None,
                };
                Ok(SplineRecords {
                    base: base.params.get(..base_len).ok_or_else(short)?,
                    listed,
                    default,
                    weights,
                })
            }
        }
    }

    /// A whole number (a degree, a multiplicity).
    fn whole(p: Option<&Param>) -> Option<i64> {
        let v = p?.as_num()?;
        if v.fract() != 0.0 || v.abs() > 1e9 {
            return None;
        }
        #[allow(clippy::cast_possible_truncation)]
        let whole = v as i64;
        Some(whole)
    }

    fn degree_of(p: Option<&Param>, what: &str) -> Result<usize, String> {
        let v = Self::whole(p).ok_or_else(|| format!("its {what} is not a whole number"))?;
        usize::try_from(v).map_err(|_| format!("its {what} {v} is outside 1 to {MAX_DEGREE}"))
    }

    fn whole_list(p: Option<&Param>, what: &str) -> Result<Vec<i64>, String> {
        p.and_then(Param::as_list)
            .ok_or_else(|| format!("it has no list of {what}"))?
            .iter()
            .map(|x| {
                Self::whole(Some(x))
                    .ok_or_else(|| format!("one of its {what} is not a whole number"))
            })
            .collect()
    }

    fn number_list(p: Option<&Param>, what: &str) -> Result<Vec<f64>, String> {
        p.and_then(Param::as_list)
            .ok_or_else(|| format!("it has no list of {what}"))?
            .iter()
            .map(|x| {
                x.as_num()
                    .ok_or_else(|| format!("one of its {what} is not a number"))
            })
            .collect()
    }

    /// A list of `CARTESIAN_POINT` references, in millimetres.
    fn point_list(&self, p: Option<&Param>) -> Result<Vec<DVec3>, String> {
        p.and_then(Param::as_list)
            .ok_or("it has no list of control points")?
            .iter()
            .map(|x| {
                let pid = x
                    .as_ref_id()
                    .ok_or("one of its control points is not a reference to a point")?;
                self.point(pid)
            })
            .collect()
    }

    /// The data of the B-spline curve `#id`: from a simple
    /// `B_SPLINE_CURVE_WITH_KNOTS` (or `UNIFORM_CURVE`,
    /// `QUASI_UNIFORM_CURVE`, `BEZIER_CURVE`), or from the records
    /// `B_SPLINE_CURVE` (5 attributes, no name), the knot record and
    /// `RATIONAL_B_SPLINE_CURVE` (1) of a complex instance.
    ///
    /// # Errors
    /// `#id is missing`, `#id is not a B-spline curve`, or
    /// `B-spline #id: <what is wrong>`.
    fn bspline_curve_data(&self, id: u64) -> Result<CurveData, String> {
        let rec = self.spline_records(id, "CURVE", 5)?;
        let read = move || -> Result<CurveData, String> {
            let knots = match rec.default {
                Some(kind) => kind,
                None => KnotData::Listed {
                    mults: Self::whole_list(rec.listed.first(), "knot multiplicities")?,
                    knots: Self::number_list(rec.listed.get(1), "knots")?,
                },
            };
            Ok(CurveData {
                degree: Self::degree_of(rec.base.first(), "degree")?,
                points: self.point_list(rec.base.get(1))?,
                weights: rec
                    .weights
                    .map(|w| Self::number_list(Some(w), "weights"))
                    .transpose()?,
                knots,
                form: rec
                    .base
                    .get(2)
                    .and_then(Param::as_enum)
                    .unwrap_or_default()
                    .to_owned(),
                closed_flag: rec.base.get(3).and_then(Param::as_bool),
            })
        };
        read().map_err(|e| format!("B-spline #{id}: {e}"))
    }

    /// The data of the B-spline surface `#id`: from a simple
    /// `B_SPLINE_SURFACE_WITH_KNOTS` (or `UNIFORM_SURFACE`,
    /// `QUASI_UNIFORM_SURFACE`, `BEZIER_SURFACE`), or from the records
    /// `B_SPLINE_SURFACE` (7 attributes, no name), the knot record (5) and
    /// `RATIONAL_B_SPLINE_SURFACE` (1) of a complex instance.
    ///
    /// # Errors
    /// `#id is missing`, `#id is not a B-spline surface`, or
    /// `B-spline #id: <what is wrong>`.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "first called by the spline faces (M2-c3)")
    )]
    fn bspline_surface_data(&self, id: u64) -> Result<SurfaceData, String> {
        let rec = self.spline_records(id, "SURFACE", 7)?;
        let read = move || -> Result<SurfaceData, String> {
            let rows = rec
                .base
                .get(2)
                .and_then(Param::as_list)
                .ok_or("it has no list of control point rows")?;
            let mut points = Vec::new();
            let mut nv = 0;
            for (i, row) in rows.iter().enumerate() {
                let row = self.point_list(Some(row))?;
                if i == 0 {
                    nv = row.len();
                } else if row.len() != nv {
                    return Err("its rows of control points have different lengths".to_owned());
                }
                points.extend(row);
            }
            let size = (rows.len(), nv);
            let knots = match rec.default {
                Some(kind) => (kind.clone(), kind),
                None => (
                    KnotData::Listed {
                        mults: Self::whole_list(rec.listed.first(), "u knot multiplicities")?,
                        knots: Self::number_list(rec.listed.get(2), "u knots")?,
                    },
                    KnotData::Listed {
                        mults: Self::whole_list(rec.listed.get(1), "v knot multiplicities")?,
                        knots: Self::number_list(rec.listed.get(3), "v knots")?,
                    },
                ),
            };
            let weights = match rec.weights {
                None => None,
                Some(w) => {
                    let rows = w.as_list().ok_or("it has no list of weight rows")?;
                    let mut flat = Vec::with_capacity(points.len());
                    let mut fits = rows.len() == size.0;
                    for row in rows {
                        let row = Self::number_list(Some(row), "weights")?;
                        fits &= row.len() == size.1;
                        flat.extend(row);
                    }
                    if !fits {
                        return Err(format!(
                            "its weights do not match its grid of {} by {} control points",
                            size.0, size.1
                        ));
                    }
                    Some(flat)
                }
            };
            Ok(SurfaceData {
                degree: (
                    Self::degree_of(rec.base.first(), "u_degree")?,
                    Self::degree_of(rec.base.get(1), "v_degree")?,
                ),
                size,
                points,
                weights,
                knots,
                form: rec
                    .base
                    .get(3)
                    .and_then(Param::as_enum)
                    .unwrap_or_default()
                    .to_owned(),
                closed_flags: (
                    rec.base.get(4).and_then(Param::as_bool),
                    rec.base.get(5).and_then(Param::as_bool),
                ),
            })
        };
        read().map_err(|e| format!("B-spline #{id}: {e}"))
    }
}

/// Reverse a loop's direction: each point's leaving edge becomes the
/// previous point's.
fn reverse_loop(points: &mut [LoopPoint]) {
    let edges: Vec<Option<u64>> = points.iter().map(|p| p.edge).collect();
    points.reverse();
    let n = points.len();
    // After reversal, point k (old n−1−k) leaves along the old segment
    // ending at it: the old leaving edge of old point n−2−k.
    for (k, p) in points.iter_mut().enumerate() {
        let old = (2 * n - 2 - k) % n;
        p.edge = edges.get(old).copied().flatten();
    }
}

fn wrap(d: f64) -> f64 {
    d - TAU * (d / TAU).round()
}

/// A loop in parameter space: unwrapped (u, v) per point and the number
/// of turns it makes around each periodic direction.
struct UvLoop {
    uv: Vec<DVec2>,
    turns: (i64, i64),
}

fn unwrap_loop(surface: &Surface, pts: &[LoopPoint]) -> UvLoop {
    let (pu, pv) = surface.periodic();
    let raw: Vec<DVec2> = pts.iter().map(|p| surface.uv(p.p)).collect();
    let mut uv = Vec::with_capacity(raw.len());
    for (k, &r) in raw.iter().enumerate() {
        match uv.last().copied() {
            None => uv.push(r),
            Some(prev) => {
                let prev_raw: DVec2 = raw[k - 1];
                let du = if pu {
                    wrap(r.x - prev_raw.x)
                } else {
                    r.x - prev_raw.x
                };
                let dv = if pv {
                    wrap(r.y - prev_raw.y)
                } else {
                    r.y - prev_raw.y
                };
                uv.push(prev + DVec2::new(du, dv));
            }
        }
    }
    let turns = match (raw.first(), raw.last(), uv.first(), uv.last()) {
        (Some(r0), Some(rn), Some(u0), Some(un)) if raw.len() > 1 => {
            let close_u = un.x + if pu { wrap(r0.x - rn.x) } else { 0.0 } - u0.x;
            let close_v = un.y + if pv { wrap(r0.y - rn.y) } else { 0.0 } - u0.y;
            #[allow(clippy::cast_possible_truncation)]
            (
                if pu {
                    (close_u / TAU).round() as i64
                } else {
                    0
                },
                if pv {
                    (close_v / TAU).round() as i64
                } else {
                    0
                },
            )
        }
        _ => (0, 0),
    };
    UvLoop { uv, turns }
}

fn signed_area(uv: &[DVec2]) -> f64 {
    let n = uv.len();
    (0..n).map(|i| uv[i].perp_dot(uv[(i + 1) % n])).sum::<f64>() * 0.5
}

fn centroid(uv: &[DVec2]) -> DVec2 {
    if uv.is_empty() {
        return DVec2::ZERO;
    }
    #[allow(clippy::cast_precision_loss)]
    let n = uv.len() as f64;
    uv.iter().copied().sum::<DVec2>() / n
}

/// The vertex list a face is triangulated over.
#[derive(Default)]
struct Build {
    uv: Vec<DVec2>,
    /// Exact 3D position for boundary points; `None`: evaluate the surface.
    xyz: Vec<Option<DVec3>>,
    boundary: HashSet<[usize; 2]>,
}

impl Build {
    fn push(&mut self, uv: DVec2, xyz: Option<DVec3>) -> usize {
        self.uv.push(uv);
        self.xyz.push(xyz);
        self.uv.len() - 1
    }

    fn ring(&mut self, items: &[(DVec2, Option<DVec3>)]) -> Vec<usize> {
        let ring: Vec<usize> = items.iter().map(|&(uv, p)| self.push(uv, p)).collect();
        let n = ring.len();
        for k in 0..n {
            let (a, b) = (ring[k], ring[(k + 1) % n]);
            self.boundary.insert([a.min(b), a.max(b)]);
        }
        ring
    }
}

/// Open a loop that turns around u at its point `k`: every point once,
/// from point `k` round to point `k` again one period on (same 3D point,
/// u shifted by 2π·turns). Cutting at existing points adds no boundary
/// vertex, so the neighbouring faces still match exactly.
fn open_from(
    uv: &[DVec2],
    xyz: &[DVec3],
    turns: i64,
    k: usize,
) -> Option<Vec<(DVec2, Option<DVec3>)>> {
    let n = uv.len();
    #[allow(clippy::cast_precision_loss)]
    let shift = DVec2::new(TAU * turns as f64, 0.0);
    (0..=n)
        .map(|j| {
            let idx = (k + j) % n;
            let p = if k + j >= n { uv[idx] + shift } else { uv[idx] };
            Some((p, Some(*xyz.get(idx)?)))
        })
        .collect()
}

/// Whether angle `u` (any period) lies inside an angular range.
fn blocked(u: f64, ranges: &[(f64, f64)]) -> bool {
    ranges.iter().any(|&(h0, h1)| {
        let m = h0 + (u - h0).rem_euclid(TAU);
        m <= h1
    })
}

/// Tessellate one face given its surface, orientation and loops.
pub(crate) fn tessellate(
    surface: &Surface,
    sense: f64,
    loops: &[FaceLoop],
) -> Result<FaceMesh, String> {
    let (pu, _) = surface.periodic();
    let mut b = Build::default();
    // Each real (edge) loop, its uv form, and the ring it became.
    let edge_loops: Vec<(usize, UvLoop)> = loops
        .iter()
        .enumerate()
        .filter(|(_, l)| l.points.len() >= 2)
        .map(|(i, l)| (i, unwrap_loop(surface, &l.points)))
        .collect();
    if edge_loops.iter().any(|(_, l)| l.turns.1 != 0) {
        return Err("a torus face wrapping around its tube is not supported".to_owned());
    }
    let vertex_loops: Vec<DVec3> = loops
        .iter()
        .filter(|l| l.points.len() == 1)
        .map(|l| l.points[0].p)
        .collect();
    let winding: Vec<&(usize, UvLoop)> =
        edge_loops.iter().filter(|(_, l)| l.turns.0 != 0).collect();
    let plain: Vec<&(usize, UvLoop)> = edge_loops.iter().filter(|(_, l)| l.turns.0 == 0).collect();
    let xyz_of = |i: usize| -> Vec<DVec3> { loops[i].points.iter().map(|p| p.p).collect() };
    // Where each loop point landed in `b` (for the outline).
    let mut loop_index: HashMap<usize, Vec<usize>> = HashMap::new();

    let (outer, holes): (Vec<usize>, Vec<&(usize, UvLoop)>) = match winding.len() {
        0 => {
            let Some(&outer) = plain.iter().find(|(i, _)| loops[*i].outer).or_else(|| {
                plain.iter().max_by(|a, c| {
                    signed_area(&a.1.uv)
                        .abs()
                        .total_cmp(&signed_area(&c.1.uv).abs())
                })
            }) else {
                return Err("a face without boundary loops".to_owned());
            };
            let pts: Vec<(DVec2, Option<DVec3>)> = outer
                .1
                .uv
                .iter()
                .zip(xyz_of(outer.0))
                .map(|(&uv, p)| (uv, Some(p)))
                .collect();
            let ring = b.ring(&pts);
            loop_index.insert(outer.0, ring.clone());
            let holes = plain.iter().filter(|l| l.0 != outer.0).copied().collect();
            (ring, holes)
        }
        1 | 2 if pu => {
            let a = winding[0];
            let hole_ranges: Vec<(f64, f64)> = plain
                .iter()
                .map(|(_, l)| {
                    let lo = l.uv.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
                    let hi = l.uv.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
                    (lo.rem_euclid(TAU), lo.rem_euclid(TAU) + (hi - lo))
                })
                .collect();
            // Unroll the band along a line through a point of the first
            // loop that no hole spans, and the second loop's point nearest
            // it in angle: the two copies of that line are the ring's
            // sides, and no new boundary point is made.
            let no_cut = "no cut line clear of the face's holes";
            let ka =
                a.1.uv
                    .iter()
                    .position(|p| !blocked(p.x, &hole_ranges))
                    .ok_or(no_cut)?;
            let ua = a.1.uv[ka].x;
            let first = open_from(&a.1.uv, &xyz_of(a.0), a.1.turns.0, ka)
                .ok_or("a face loop without points")?;
            let second: Vec<(DVec2, Option<DVec3>)> = if let Some(&c) = winding.get(1) {
                let kc = (0..c.1.uv.len())
                    .min_by(|&i, &j| {
                        wrap(c.1.uv[i].x - ua)
                            .abs()
                            .total_cmp(&wrap(c.1.uv[j].x - ua).abs())
                    })
                    .ok_or("a face loop without points")?;
                if blocked(c.1.uv[kc].x, &hole_ranges) {
                    return Err(no_cut.to_owned());
                }
                let mut pts = open_from(&c.1.uv, &xyz_of(c.0), c.1.turns.0, kc)
                    .ok_or("a face loop without points")?;
                if c.1.turns.0 == a.1.turns.0 {
                    pts.reverse();
                }
                pts
            } else {
                // One loop around the axis: the face closes at a pole or
                // an apex. A vertex loop, when present, says which pole.
                let toward =
                    vertex_loops
                        .first()
                        .map(|p| surface.uv(*p).y)
                        .or_else(|| match surface {
                            // ASSUMPTION (A35): the face lies to the left of
                            // its loop seen from the face's front.
                            Surface::Sphere(..) => {
                                #[allow(clippy::cast_precision_loss)]
                                let left = (a.1.turns.0 as f64) * sense;
                                Some(left)
                            }
                            _ => None,
                        });
                let v = surface
                    .collapse_v(toward)
                    .ok_or("a face bounded by one loop around a cylinder")?;
                let apex = surface.eval(DVec2::new(0.0, v));
                let (u0, u1) = match (first.first(), first.last()) {
                    (Some(s), Some(e)) => (s.0.x, e.0.x),
                    _ => return Err("an empty face loop".to_owned()),
                };
                let (step, _) = surface.max_step();
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let n = (((u1 - u0).abs() / step).ceil() as usize).clamp(2, 4096);
                #[allow(clippy::cast_precision_loss)]
                (0..=n)
                    .map(|k| {
                        let u = u1 + (u0 - u1) * k as f64 / n as f64;
                        (DVec2::new(u, v), Some(apex))
                    })
                    .collect()
            };
            // The second polyline must run back from the end of the first:
            // shift it by whole periods so its start meets the first's end.
            let (Some(end_a), Some(start_b)) = (first.last(), second.first()) else {
                return Err("an empty face loop".to_owned());
            };
            let k = ((end_a.0.x - start_b.0.x) / TAU).round();
            let ring_pts: Vec<(DVec2, Option<DVec3>)> = first
                .iter()
                .copied()
                .chain(
                    second
                        .iter()
                        .map(|&(uv, p)| (uv + DVec2::new(k * TAU, 0.0), p)),
                )
                .collect();
            let ring = b.ring(&ring_pts);
            (ring, plain)
        }
        _ => {
            return Err(format!(
                "a face with {} boundary loops around its axis is not supported",
                winding.len()
            ));
        }
    };

    // Holes: shifted by whole periods next to the outer ring.
    let outer_c = centroid(&outer.iter().map(|&i| b.uv[i]).collect::<Vec<_>>());
    let mut hole_rings = Vec::new();
    for (i, l) in &holes {
        let c = centroid(&l.uv);
        let du = if pu {
            TAU * ((outer_c.x - c.x) / TAU).round()
        } else {
            0.0
        };
        let pts: Vec<(DVec2, Option<DVec3>)> =
            l.uv.iter()
                .zip(xyz_of(*i))
                .map(|(&uv, p)| (uv + DVec2::new(du, 0.0), Some(p)))
                .collect();
        let ring = b.ring(&pts);
        loop_index.insert(*i, ring.clone());
        hole_rings.push(ring);
    }

    let tri = triangulate::triangulate(&b.uv, &outer, &hole_rings);
    if tri.dropped_holes > 0 {
        return Err("a hole lies outside its face's outer boundary".to_owned());
    }
    let forced = tri.forced;
    let triangles = refine(surface, &mut b, tri.triangles);

    // Lift onto the surface and orient along the face normal.
    let positions: Vec<DVec3> =
        b.uv.iter()
            .zip(&b.xyz)
            .map(|(&uv, p)| p.unwrap_or_else(|| surface.eval(uv)))
            .collect();
    let mut out_tris = Vec::with_capacity(triangles.len());
    for [i, j, k] in triangles {
        let (pi, pj, pk) = (positions[i], positions[j], positions[k]);
        let n = (pj - pi).cross(pk - pi);
        let mid = (b.uv[i] + b.uv[j] + b.uv[k]) / 3.0;
        let facing = surface.normal(mid) * sense;
        let tri = if n.dot(facing) < 0.0 {
            [i, k, j]
        } else {
            [i, j, k]
        };
        let idx = tri.map(|x| u32::try_from(x).unwrap_or(u32::MAX));
        if idx.contains(&u32::MAX) {
            return Err("a face with too many vertices".to_owned());
        }
        out_tris.push(idx);
    }

    // Boundary segments, drawn straight between samples (a band's cut
    // point is not on the outline). An edge a face uses twice is its seam
    // — the periodic surface closing on itself — not a real edge.
    let mut uses: HashMap<u64, usize> = HashMap::new();
    for e in loops.iter().flat_map(|l| &l.edges) {
        *uses.entry(*e).or_default() += 1;
    }
    let mut by_pos: HashMap<[u64; 3], usize> = HashMap::new();
    for (i, p) in b.xyz.iter().enumerate() {
        if let Some(p) = p {
            by_pos.entry(p.to_array().map(f64::to_bits)).or_insert(i);
        }
    }
    let mut segments = Vec::new();
    for (li, l) in loops.iter().enumerate() {
        let n = l.points.len();
        if n < 2 {
            continue;
        }
        let ring: Vec<usize> = match loop_index.get(&li) {
            Some(r) if r.len() == n => r.clone(),
            _ => {
                // A cut loop: its points sit in `b` by exact position.
                let found: Vec<usize> = l
                    .points
                    .iter()
                    .filter_map(|p| by_pos.get(&p.p.to_array().map(f64::to_bits)).copied())
                    .collect();
                if found.len() != n {
                    continue;
                }
                found
            }
        };
        for k in 0..n {
            if let Some(e) = l.points[k].edge
                && uses.get(&e).copied().unwrap_or(0) < 2
            {
                let (a, c) = (ring[k], ring[(k + 1) % n]);
                if let (Ok(a), Ok(c)) = (u32::try_from(a), u32::try_from(c)) {
                    segments.push((e, [a, c]));
                }
            }
        }
    }
    Ok(FaceMesh {
        positions,
        triangles: out_tris,
        segments,
        forced,
    })
}

/// Split interior edges longer than the surface's step until none is;
/// splits are decided per edge, so neighbouring triangles agree. Before
/// and between passes the interior edges are flipped toward a Delaunay
/// triangulation in the surface's metric: ear clipping leaves fans whose
/// long diagonals would otherwise be split again and again (a 10 mm deep
/// Ø30 hole wall went from 78 triangles to 25 180), while the flipped mesh
/// of the same wall is a 78-triangle strip that needs no split at all.
fn refine(surface: &Surface, b: &mut Build, mut tris: Vec<[usize; 3]>) -> Vec<[usize; 3]> {
    let (du, dv) = surface.max_step();
    if du.is_infinite() && dv.is_infinite() {
        return tris;
    }
    let scale = surface.metric(centroid(&b.uv));
    flip_to_delaunay(b, scale, &mut tris);
    let mut mids: HashMap<[usize; 2], usize> = HashMap::new();
    for _ in 0..REFINE_PASSES {
        let mut changed = false;
        let mut next = Vec::with_capacity(tris.len() * 2);
        for [a, c, d] in tris {
            let corners = [a, c, d];
            let mut m = [None; 3];
            for e in 0..3 {
                let (p, q) = (corners[e], corners[(e + 1) % 3]);
                let key = [p.min(q), p.max(q)];
                let delta = (b.uv[p] - b.uv[q]).abs();
                if b.boundary.contains(&key) || (delta.x <= du * 1.0001 && delta.y <= dv * 1.0001) {
                    continue;
                }
                let mid = match mids.get(&key) {
                    Some(&i) => i,
                    None => {
                        let i = b.push((b.uv[p] + b.uv[q]) * 0.5, None);
                        mids.insert(key, i);
                        i
                    }
                };
                m[e] = Some(mid);
            }
            match m {
                [None, None, None] => next.push(corners),
                _ => {
                    changed = true;
                    split(corners, m, &mut next);
                }
            }
        }
        tris = next;
        if !changed {
            break;
        }
        flip_to_delaunay(b, scale, &mut tris);
    }
    tris
}

/// Lawson flips: an interior edge shared by two triangles is replaced by
/// the quad's other diagonal while the opposite vertex lies inside the
/// circumcircle, measured in (u, v) scaled by `scale`. Boundary edges never
/// flip, the quad must be strictly convex, and each triangle keeps its
/// winding; a budget bounds the work on degenerate input.
fn flip_to_delaunay(b: &Build, scale: DVec2, tris: &mut [[usize; 3]]) {
    let q = |i: usize| b.uv[i] * scale;
    let key = |a: usize, c: usize| [a.min(c), a.max(c)];
    let mut edges: HashMap<[usize; 2], Vec<usize>> = HashMap::new();
    for (t, tri) in tris.iter().enumerate() {
        for e in 0..3 {
            edges
                .entry(key(tri[e], tri[(e + 1) % 3]))
                .or_default()
                .push(t);
        }
    }
    // The vertex after the directed edge a→c in t, if t has that edge.
    let third = |t: [usize; 3], a: usize, c: usize| {
        (0..3)
            .find(|&i| t[i] == a && t[(i + 1) % 3] == c)
            .map(|i| t[(i + 2) % 3])
    };
    let orient = |a: DVec2, c: DVec2, d: DVec2| (c - a).perp_dot(d - a);
    let mut stack: Vec<[usize; 2]> = edges
        .iter()
        .filter(|(_, ts)| ts.len() == 2)
        .map(|(k, _)| *k)
        .collect();
    // Lawson flipping needs O(n²) flips at worst (a fan into a strip); the
    // cap only stops floating-point cycling on degenerate input.
    let n = tris.len();
    let mut budget = 64 + n.saturating_mul(16 + n.min(2048));
    while let Some(k) = stack.pop() {
        if b.boundary.contains(&k) {
            continue;
        }
        let Some(&[ta, tb]) = edges.get(&k).map(Vec::as_slice) else {
            continue;
        };
        // t1 runs p→q, t2 runs q→p (consistent winding), else skip.
        let (t1, t2, p, r) = if third(tris[ta], k[0], k[1]).is_some() {
            (ta, tb, k[0], k[1])
        } else {
            (tb, ta, k[0], k[1])
        };
        let (Some(r1), Some(r2)) = (third(tris[t1], p, r), third(tris[t2], r, p)) else {
            continue;
        };
        if r1 == r2 {
            continue;
        }
        let (pp, pr, p1, p2) = (q(p), q(r), q(r1), q(r2));
        let s = orient(pp, pr, p1);
        let span = (pp - pr)
            .length()
            .max((p1 - p2).length())
            .max((pp - p1).length())
            .max((pr - p2).length());
        let eps = 1e-9 * span * span;
        // Strictly convex quad p, r2, r, r1 with the same winding as t1.
        if s.abs() <= eps || orient(pp, p2, p1) * s <= eps || orient(p2, pr, p1) * s <= eps {
            continue;
        }
        // r2 inside the circumcircle of (p, r, r1), sign-corrected.
        let rows = [pp - p2, pr - p2, p1 - p2];
        let [a, c, d] = rows.map(|w| DVec3::new(w.x, w.y, w.length_squared()));
        let incircle = a.dot(c.cross(d));
        if incircle * s.signum() <= eps * span * span {
            continue;
        }
        if budget == 0 {
            break;
        }
        budget -= 1;
        tris[t1] = [p, r2, r1];
        tris[t2] = [r2, r, r1];
        edges.remove(&k);
        edges.insert(key(r1, r2), vec![t1, t2]);
        // r→r1 moved from t1 to t2, p→r2 from t2 to t1.
        for (e, from, to) in [(key(r, r1), t1, t2), (key(p, r2), t2, t1)] {
            if let Some(ts) = edges.get_mut(&e) {
                for t in ts.iter_mut().filter(|t| **t == from) {
                    *t = to;
                }
            }
        }
        stack.extend([key(p, r1), key(r, r1), key(p, r2), key(r, r2)]);
    }
}

/// Split a triangle at the midpoints present on its edges (edge e runs
/// from corner e to corner e+1), keeping its orientation.
fn split(t: [usize; 3], m: [Option<usize>; 3], out: &mut Vec<[usize; 3]>) {
    let count = m.iter().flatten().count();
    // Rotate so the split edges come first.
    let r = match count {
        1 => (0..3).find(|&e| m[e].is_some()).unwrap_or(0),
        2 => (0..3).find(|&e| m[(e + 2) % 3].is_none()).unwrap_or(0),
        _ => 0,
    };
    let (a, b, c) = (t[r], t[(r + 1) % 3], t[(r + 2) % 3]);
    let (m0, m1, m2) = (m[r], m[(r + 1) % 3], m[(r + 2) % 3]);
    match (m0, m1, m2) {
        (Some(x), None, None) => {
            out.push([a, x, c]);
            out.push([x, b, c]);
        }
        (Some(x), Some(y), None) => {
            out.push([x, b, y]);
            out.push([a, x, y]);
            out.push([a, y, c]);
        }
        (Some(x), Some(y), Some(z)) => {
            out.push([a, x, z]);
            out.push([x, b, y]);
            out.push([z, y, c]);
            out.push([x, y, z]);
        }
        _ => out.push(t),
    }
}

// ---- Units and shells ----------------------------------------------------------

/// Millimetres per metre for an SI prefix.
fn si_prefix_mm(prefix: Option<&str>) -> Option<f64> {
    let exp: i32 = match prefix {
        None => 0,
        Some(p) => match p {
            "EXA" => 18,
            "PETA" => 15,
            "TERA" => 12,
            "GIGA" => 9,
            "MEGA" => 6,
            "KILO" => 3,
            "HECTO" => 2,
            "DECA" => 1,
            "DECI" => -1,
            "CENTI" => -2,
            "MILLI" => -3,
            "MICRO" => -6,
            "NANO" => -9,
            "PICO" => -12,
            "FEMTO" => -15,
            "ATTO" => -18,
            _ => return None,
        },
    };
    Some(1000.0 * 10f64.powi(exp))
}

/// The size of a unit instance: millimetres for a length unit, radians
/// for a plane-angle unit.
fn unit_size(ex: &Exchange, id: u64, depth: usize) -> Option<f64> {
    let inst = ex.get(id)?;
    if let Some(si) = inst.part("SI_UNIT") {
        let prefix = si.param(0).and_then(Param::as_enum);
        return match si.param(1).and_then(Param::as_enum)? {
            "METRE" => si_prefix_mm(prefix),
            "RADIAN" => {
                // A prefixed radian is not used in practice; refuse it.
                prefix.is_none().then_some(1.0)
            }
            _ => None,
        };
    }
    if depth < 4
        && let Some(conv) = inst.part("CONVERSION_BASED_UNIT")
    {
        let finst = ex.get(conv.param(1)?.as_ref_id()?)?;
        let factor = finst.simple().or_else(|| finst.part("MEASURE_WITH_UNIT"))?;
        let value = factor.param(0)?.as_num()?;
        let base = unit_size(ex, factor.param(1)?.as_ref_id()?, depth + 1)?;
        let size = value * base;
        return (size.is_finite() && size > 0.0).then_some(size);
    }
    None
}

/// Millimetres per length unit and radians per angle unit, from the
/// representation contexts; notes say what was assumed.
fn units(ex: &Exchange, notes: &mut Vec<String>) -> (f64, f64) {
    let mut lengths: Vec<f64> = Vec::new();
    let mut angles: Vec<f64> = Vec::new();
    for inst in ex.instances.values() {
        let Some(ctx) = inst.part("GLOBAL_UNIT_ASSIGNED_CONTEXT") else {
            continue;
        };
        for u in ctx.params.first().and_then(Param::as_list).unwrap_or(&[]) {
            let Some(uid) = u.as_ref_id() else { continue };
            let Some(unit) = ex.get(uid) else { continue };
            let is = |n: &str| unit.names().any(|x| x == n);
            if is("LENGTH_UNIT")
                && let Some(mm) = unit_size(ex, uid, 0)
                && !lengths.contains(&mm)
            {
                lengths.push(mm);
            }
            if is("PLANE_ANGLE_UNIT")
                && let Some(rad) = unit_size(ex, uid, 0)
                && !angles.contains(&rad)
            {
                angles.push(rad);
            }
        }
    }
    let mm = match lengths.as_slice() {
        [] => {
            notes.push("the file declares no length unit; millimetres assumed".to_owned());
            1.0
        }
        [one] => *one,
        [first, ..] => {
            notes.push(format!(
                "the file declares {} different length units; the first ({first} mm) is used",
                lengths.len()
            ));
            *first
        }
    };
    let rad = angles.first().copied().unwrap_or(1.0);
    (mm, rad)
}

/// Every face of every shell, in id order, each once.
fn shell_faces(ex: &Exchange) -> Vec<u64> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for kind in ["CLOSED_SHELL", "OPEN_SHELL"] {
        for sid in ex.ids_of(kind) {
            let Some(r) = ex.record(sid) else { continue };
            for f in list(r, 1) {
                if let Some(fid) = f.as_ref_id()
                    && seen.insert(fid)
                {
                    out.push(fid);
                }
            }
        }
    }
    out.sort_unstable();
    out
}

fn has_entity(ex: &Exchange, name: &str) -> bool {
    ex.instances
        .values()
        .any(|i: &Instance| i.names().any(|n| n == name))
}

/// Read a STEP file's text.
///
/// # Errors
/// [`StepError`] when the file is not Part 21, holds no shells, or no face
/// is in the supported subset.
pub fn read(text: &str) -> Result<CadPart, StepError> {
    let ex = part21::parse(text)?;
    let mut notes = Vec::new();
    let (mm, rad) = units(&ex, &mut notes);
    if has_entity(&ex, "ITEM_DEFINED_TRANSFORMATION") || has_entity(&ex, "MAPPED_ITEM") {
        notes.push(
            "the file is an assembly: its parts are shown in their own coordinates \
             (assembly placements are not applied yet)"
                .to_owned(),
        );
    }
    let faces = shell_faces(&ex);
    if faces.is_empty() {
        return Err(StepError::NoShapes);
    }
    let mut reader = Reader {
        ex: &ex,
        mm,
        rad,
        edges: HashMap::new(),
        circles: BTreeMap::new(),
        round_spline_edges: 0,
    };
    let mut meshes = Vec::with_capacity(faces.len());
    for fid in faces {
        meshes.push((format!("face #{fid}"), reader.face(fid)));
    }
    match reader.round_spline_edges {
        0 => {}
        1 => notes
            .push("1 round edge is a B-spline curve; its centre is not a snap point".to_owned()),
        n => notes.push(format!(
            "{n} round edges are B-spline curves; their centres are not snap points"
        )),
    }
    assemble(meshes, reader.circles, notes, mm).map_err(|e| match e {
        AssembleError::NoSupportedFaces(why) => StepError::NoSupportedFaces(why),
        AssembleError::Mesh(m) => StepError::Mesh(m),
    })
}

/// Why [`assemble`] made no part.
pub(crate) enum AssembleError {
    /// Every face was skipped; the reasons, deduplicated.
    NoSupportedFaces(Vec<String>),
    /// The tessellation broke a mesh invariant.
    Mesh(MeshError),
}

/// One part from tessellated faces (each with a label for the skip list)
/// and the circles their edges lie on: one mesh whose outline draws each
/// edge once, and circles that are geometrically one merged into one
/// feature.
pub(crate) fn assemble(
    faces: Vec<(String, Result<FaceMesh, String>)>,
    found: BTreeMap<u64, CircleFeature>,
    mut notes: Vec<String>,
    mm: f64,
) -> Result<CadPart, AssembleError> {
    let mut positions: Vec<Vec3> = Vec::new();
    let mut triangles: Vec<[u32; 3]> = Vec::new();
    let mut outline: Vec<[u32; 2]> = Vec::new();
    let mut drawn: HashSet<u64> = HashSet::new();
    let mut skipped = Vec::new();
    let mut read_faces = 0;
    let mut forced_faces = 0;
    for (label, face) in faces {
        match face {
            Ok(fm) => {
                read_faces += 1;
                if fm.forced > 0 {
                    forced_faces += 1;
                }
                let base = u32::try_from(positions.len()).map_err(|_| {
                    AssembleError::Mesh(MeshError::TooManyVertices(positions.len()))
                })?;
                positions.extend(fm.positions.iter().map(|p| p.as_vec3()));
                triangles.extend(fm.triangles.iter().map(|t| t.map(|i| i + base)));
                // Each edge is drawn once, by the first face that has it.
                let mut face_edges: HashSet<u64> = HashSet::new();
                for (e, seg) in &fm.segments {
                    if drawn.contains(e) {
                        continue;
                    }
                    face_edges.insert(*e);
                    outline.push(seg.map(|i| i + base));
                }
                drawn.extend(face_edges);
            }
            Err(why) => skipped.push(format!("{label}: {why}")),
        }
    }
    if forced_faces > 0 {
        notes.push(format!(
            "{forced_faces} face(s) have degenerate boundaries; their shading may show \
             overlapping triangles"
        ));
    }
    if read_faces == 0 {
        let mut why: Vec<String> = skipped
            .iter()
            .map(|s| s.split_once(": ").map_or(s.clone(), |(_, w)| w.to_owned()))
            .collect();
        why.sort();
        why.dedup();
        return Err(AssembleError::NoSupportedFaces(why));
    }
    let mesh = Mesh::new(positions, triangles)
        .and_then(|m| m.with_outline(outline))
        .map_err(AssembleError::Mesh)?;
    // Circles that are geometrically one (split rims, repeated entities)
    // become one feature.
    let mut circles: Vec<CircleFeature> = Vec::new();
    for c in found.into_values() {
        let same = circles.iter_mut().find(|k| {
            k.centre.distance(c.centre) <= 1e-9 * (1.0 + c.centre.length())
                && (k.radius - c.radius).abs() <= 1e-9 * (1.0 + c.radius)
                && k.axis.dot(c.axis).abs() > 1.0 - 1e-12
        });
        match same {
            Some(k) => k.sweep = (k.sweep + c.sweep).min(TAU),
            None => circles.push(c),
        }
    }
    Ok(CadPart {
        mesh,
        circles,
        faces: read_faces,
        skipped,
        notes,
        mm_per_unit: mm,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::sample::{HoleStyle, Writer, plasma_plate, plate_step};
    use super::*;
    use std::f64::consts::FRAC_1_SQRT_2;

    fn key(p: Vec3) -> [u32; 3] {
        p.to_array().map(f32::to_bits)
    }

    /// Every triangle edge, matched by position, is shared by exactly two
    /// triangles: no cracks between faces, no T-junctions.
    fn assert_watertight(m: &Mesh, what: &str) {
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
        let bad: Vec<_> = counts.iter().filter(|(_, c)| **c != 2).collect();
        assert!(
            bad.is_empty(),
            "{what}: {} open edges, e.g. {:?}",
            bad.len(),
            bad.first()
        );
    }

    fn signed_volume(m: &Mesh) -> f64 {
        (0..m.triangle_count())
            .map(|i| {
                let [a, b, c] = m.triangle(i).unwrap().map(Vec3::as_dvec3);
                a.dot(b.cross(c)) / 6.0
            })
            .sum()
    }

    fn square(w: &mut Writer, size: f64) -> u64 {
        let c = [
            [0.0, 0.0, 0.0],
            [size, 0.0, 0.0],
            [size, size, 0.0],
            [0.0, size, 0.0],
        ];
        let v: Vec<(u64, [f64; 3])> = c.iter().map(|&p| (w.vertex(p), p)).collect();
        let e: Vec<(u64, bool)> = (0..4)
            .map(|k| (w.line_edge(v[k], v[(k + 1) % 4]), true))
            .collect();
        let lp = w.edge_loop(&e);
        let b = w.bound(lp, true);
        let pl = w.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let plane = w.add(&format!("PLANE('',#{pl})"));
        w.face(&[b], plane, true)
    }

    fn circle(w: &mut Writer, z: f64, r: f64) -> u64 {
        let p = w.placement([0.0, 0.0, z], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        w.add(&format!("CIRCLE('',#{p},{r:?})"))
    }

    fn one_face(w: Writer) -> CadPart {
        let part = read(&w.finish()).unwrap();
        assert!(part.skipped.is_empty(), "{:?}", part.skipped);
        assert!(part.notes.is_empty(), "{:?}", part.notes);
        part
    }

    #[test]
    fn plasma_plate_reads_exactly_in_every_hole_style() {
        for style in [HoleStyle::Seam, HoleStyle::Band, HoleStyle::Halves] {
            let mut plate = plasma_plate();
            plate.style = style;
            let part = read(&plate_step(&plate)).unwrap();
            assert!(part.skipped.is_empty(), "{style:?}: {:?}", part.skipped);
            assert!(part.notes.is_empty(), "{style:?}: {:?}", part.notes);
            assert_eq!(part.mm_per_unit, 1.0);
            let walls = if style == HoleStyle::Halves { 8 } else { 4 };
            assert_eq!(part.faces, 6 + walls, "{style:?}");
            // Each hole's two rims, exactly as written in the file.
            assert_eq!(part.circles.len(), 8, "{style:?}");
            for &(cx, cy, dia) in &plate.holes {
                for z in [0.0, plate.thickness] {
                    let c = part
                        .circles
                        .iter()
                        .find(|c| c.centre == DVec3::new(cx, cy, z))
                        .unwrap_or_else(|| panic!("{style:?}: no rim at ({cx}, {cy}, {z})"));
                    assert_eq!(c.radius, dia / 2.0);
                    assert_eq!(c.axis, DVec3::Z);
                    assert_eq!(c.sweep, TAU);
                }
            }
            assert_watertight(&part.mesh, &format!("{style:?}"));
            // Outward winding (positive volume), holes cut out: the
            // inscribed hole polygons leave slightly more than the exact
            // volume.
            let exact = 300.0 * 200.0 * 10.0 - 4.0 * PI * 15.0 * 15.0 * 10.0;
            let v = signed_volume(&part.mesh);
            assert!(
                v > exact && v < exact + 150.0,
                "{style:?}: volume {v}, exact {exact}"
            );
            let b = part.mesh.bounds().unwrap();
            assert_eq!((b.min, b.max), (Vec3::ZERO, Vec3::new(300.0, 200.0, 10.0)));
            // The outline is the real edges: the box's 4 vertical edges, no
            // seam lines; the half-cylinder style has its 2 split lines per
            // hole, which are real edges between faces.
            let pos = part.mesh.positions();
            let vertical = part
                .mesh
                .outline()
                .unwrap()
                .iter()
                .filter(|[a, c]| {
                    let (p, q) = (pos[*a as usize], pos[*c as usize]);
                    p.x == q.x && p.y == q.y && p.z != q.z
                })
                .count();
            let splits = if style == HoleStyle::Halves { 8 } else { 0 };
            assert_eq!(vertical, 4 + splits, "{style:?}");
        }
    }

    /// The committed demo file is exactly what the generator writes; set
    /// `OPENSTATION_BLESS=1` to rewrite it after a deliberate change.
    #[test]
    fn committed_sample_plate_matches_the_generator() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../e2e/samples/plasma-plate.step");
        let want = plate_step(&plasma_plate());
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
        let part = read(&got).unwrap();
        assert_eq!(part.circles.len(), 8);
        // Lean enough to draw: ear clipping plus flips keeps each hole wall
        // a strip (78 triangles), with no refinement cascade.
        let n = part.mesh.triangles().len();
        assert!(n <= 700, "{n} triangles");
    }

    #[test]
    fn inch_files_are_scaled_to_millimetres() {
        let mut w = Writer::new();
        let mm = w.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
        let factor = w.add(&format!(
            "LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#{mm})"
        ));
        let dims = w.add("DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.)");
        let inch = w.add(&format!(
            "(CONVERSION_BASED_UNIT('INCH',#{factor})LENGTH_UNIT()NAMED_UNIT(#{dims}))"
        ));
        w.add(&format!(
            "(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNIT_ASSIGNED_CONTEXT((#{inch}))\
             REPRESENTATION_CONTEXT('',''))"
        ));
        let face = square(&mut w, 2.0);
        w.add(&format!("OPEN_SHELL('',(#{face}))"));
        let part = one_face(w);
        assert_eq!(part.mm_per_unit, 25.4);
        assert_eq!(part.mesh.bounds().unwrap().max, Vec3::new(50.8, 50.8, 0.0));
        assert_eq!(part.mesh.triangle_count(), 2);
        assert_eq!(part.mesh.outline().unwrap().len(), 4);
    }

    #[test]
    fn cone_frustum_and_apex_lie_on_the_cone_facing_out() {
        // A 45° countersink wall from radius 15 (z = 0) to 20 (z = 5).
        let mut w = Writer::new();
        w.mm_context();
        let (c0, c1) = (circle(&mut w, 0.0, 15.0), circle(&mut w, 5.0, 20.0));
        let (v0, v1) = (w.vertex([15.0, 0.0, 0.0]), w.vertex([20.0, 0.0, 5.0]));
        let (e0, e1) = (w.arc_edge(v0, v0, c0), w.arc_edge(v1, v1, c1));
        let (l0, l1) = (w.edge_loop(&[(e0, true)]), w.edge_loop(&[(e1, false)]));
        let bounds = [w.bound(l0, true), w.bound(l1, false)];
        let pl = w.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let cone = w.add(&format!("CONICAL_SURFACE('',#{pl},15.0,{:?})", PI / 4.0));
        let face = w.face(&bounds, cone, true);
        w.add(&format!("OPEN_SHELL('',(#{face}))"));
        let part = one_face(w);
        assert_eq!(part.circles.len(), 2);
        let m = &part.mesh;
        for p in m.positions() {
            let rho = f64::from(p.x.hypot(p.y));
            assert!(
                (rho - (15.0 + f64::from(p.z))).abs() < 1e-4,
                "{p} is off the cone"
            );
        }
        for (i, n) in m.face_normals().iter().enumerate() {
            let c = m.triangle(i).unwrap().iter().copied().sum::<Vec3>() / 3.0;
            let out = Vec3::new(c.x, c.y, 0.0).normalize() - Vec3::Z;
            assert!(n.dot(out) > 0.0, "triangle {i} faces into the cone");
        }

        // A cone tip bounded by one circle closes at its apex (z = −10).
        let mut w = Writer::new();
        w.mm_context();
        let c = circle(&mut w, 0.0, 10.0);
        let v = w.vertex([10.0, 0.0, 0.0]);
        let e = w.arc_edge(v, v, c);
        let lp = w.edge_loop(&[(e, true)]);
        let b = w.bound(lp, true);
        let pl = w.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let cone = w.add(&format!("CONICAL_SURFACE('',#{pl},10.0,{:?})", PI / 4.0));
        let face = w.face(&[b], cone, true);
        w.add(&format!("OPEN_SHELL('',(#{face}))"));
        let part = one_face(w);
        assert!(part.mesh.positions().contains(&Vec3::new(0.0, 0.0, -10.0)));
        for p in part.mesh.positions() {
            let rho = f64::from(p.x.hypot(p.y));
            assert!(
                (rho - (10.0 + f64::from(p.z))).abs() < 1e-4,
                "{p} is off the cone"
            );
            assert!(p.z <= 0.0 && p.z >= -10.0);
        }
    }

    #[test]
    fn torus_fillet_and_sphere_cap_lie_on_their_surfaces() {
        // A quarter-tube fillet ring: torus R 20, r 5, from the outer
        // equator (radius 25, z = 0) up to the top (radius 20, z = 5).
        let mut w = Writer::new();
        w.mm_context();
        let (c0, c1) = (circle(&mut w, 0.0, 25.0), circle(&mut w, 5.0, 20.0));
        let (v0, v1) = (w.vertex([25.0, 0.0, 0.0]), w.vertex([20.0, 0.0, 5.0]));
        let (e0, e1) = (w.arc_edge(v0, v0, c0), w.arc_edge(v1, v1, c1));
        let (l0, l1) = (w.edge_loop(&[(e0, true)]), w.edge_loop(&[(e1, false)]));
        let bounds = [w.bound(l0, true), w.bound(l1, false)];
        let pl = w.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let torus = w.add(&format!("TOROIDAL_SURFACE('',#{pl},20.0,5.0)"));
        let face = w.face(&bounds, torus, true);
        w.add(&format!("OPEN_SHELL('',(#{face}))"));
        let part = one_face(w);
        let mut interior = 0;
        for p in part.mesh.positions() {
            let rho = f64::from(p.x.hypot(p.y));
            let tube = ((rho - 20.0).powi(2) + f64::from(p.z).powi(2)).sqrt();
            assert!((tube - 5.0).abs() < 1e-4, "{p} is off the torus");
            assert!(
                rho >= 20.0 - 1e-4 && p.z >= -1e-4,
                "{p} is outside the quarter"
            );
            if p.z > 0.1 && p.z < 4.9 {
                interior += 1;
            }
        }
        // The tube direction was refined, not spanned by flat triangles.
        assert!(interior > 0);

        // A hemisphere: the equator plus a vertex loop at the north pole.
        let mut w = Writer::new();
        w.mm_context();
        let c = circle(&mut w, 0.0, 10.0);
        let v = w.vertex([10.0, 0.0, 0.0]);
        let e = w.arc_edge(v, v, c);
        let lp = w.edge_loop(&[(e, true)]);
        let pole = w.vertex([0.0, 0.0, 10.0]);
        let vl = w.add(&format!("VERTEX_LOOP('',#{pole})"));
        let bounds = [w.bound(lp, true), w.bound(vl, false)];
        let pl = w.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let sphere = w.add(&format!("SPHERICAL_SURFACE('',#{pl},10.0)"));
        let face = w.face(&bounds, sphere, true);
        w.add(&format!("OPEN_SHELL('',(#{face}))"));
        let part = one_face(w);
        let mut top = 0.0_f32;
        for p in part.mesh.positions() {
            assert!((p.length() - 10.0).abs() < 1e-4, "{p} is off the sphere");
            assert!(p.z >= -1e-4);
            top = top.max(p.z);
        }
        assert!((top - 10.0).abs() < 1e-4);
    }

    #[test]
    fn unsupported_faces_are_reported_never_guessed() {
        let mut w = Writer::new();
        w.mm_context();
        let good = square(&mut w, 10.0);
        let spline = w.add(
            "B_SPLINE_SURFACE_WITH_KNOTS('',1,1,(),.UNSPECIFIED.,.F.,.F.,.F.,(),(),(),(),\
             .UNSPECIFIED.)",
        );
        let bad = w.face(&[], spline, true);
        w.add(&format!("OPEN_SHELL('',(#{good},#{bad}))"));
        let part = read(&w.finish()).unwrap();
        assert_eq!(part.faces, 1);
        assert_eq!(part.skipped.len(), 1);
        assert!(part.skipped[0].contains("B_SPLINE_SURFACE_WITH_KNOTS"));

        let mut w = Writer::new();
        w.mm_context();
        let spline = w.add("B_SPLINE_SURFACE_WITH_KNOTS('',1,1)");
        let bad = w.face(&[], spline, true);
        w.add(&format!("CLOSED_SHELL('',(#{bad}))"));
        match read(&w.finish()) {
            Err(StepError::NoSupportedFaces(why)) => {
                assert_eq!(
                    why,
                    vec!["surface B_SPLINE_SURFACE_WITH_KNOTS is not supported"]
                );
            }
            other => panic!("expected NoSupportedFaces, got {other:?}"),
        }
        assert_eq!(read(&Writer::new().finish()), Err(StepError::NoShapes));
        assert!(matches!(read("solid x"), Err(StepError::Parse(_))));
        // A missing unit context is a note, not a failure.
        let mut w = Writer::new();
        let face = square(&mut w, 1.0);
        w.add(&format!("OPEN_SHELL('',(#{face}))"));
        let part = read(&w.finish()).unwrap();
        assert_eq!(part.notes.len(), 1);
        assert!(part.notes[0].contains("millimetres assumed"));
    }

    #[test]
    fn broken_references_skip_the_face_without_panicking() {
        let text = plate_step(&plasma_plate());
        // Point every CIRCLE at a missing placement: the faces that use
        // circles are skipped; the box faces without holes survive.
        let broken: String = text
            .lines()
            .map(|l| {
                if l.contains("=CIRCLE(") {
                    let (head, _) = l.split_once("CIRCLE(").unwrap();
                    format!("{head}CIRCLE('',#999999,15.0);")
                } else {
                    l.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let part = read(&broken).unwrap();
        assert_eq!(part.faces, 4);
        assert_eq!(part.skipped.len(), 6);
        assert!(part.circles.is_empty());
    }

    // ---- B-spline data ----

    fn spline_reader(ex: &Exchange, mm: f64) -> Reader<'_> {
        Reader {
            ex,
            mm,
            rad: 1.0,
            edges: HashMap::new(),
            circles: BTreeMap::new(),
            round_spline_edges: 0,
        }
    }

    /// `(#a,#b,…)`: the points written in order.
    fn point_row(w: &mut Writer, row: &[[f64; 3]]) -> String {
        let ids: Vec<String> = row.iter().map(|&p| format!("#{}", w.point(p))).collect();
        format!("({})", ids.join(","))
    }

    /// `((#a,#b),(#c,#d),…)`: one inner list per row, the outer list
    /// along u.
    fn point_grid(w: &mut Writer, rows: &[[[f64; 3]; 2]]) -> String {
        let rows: Vec<String> = rows.iter().map(|row| point_row(w, row)).collect();
        format!("({})", rows.join(","))
    }

    /// Control points of a quarter of a cylinder wall of radius 1 and
    /// height 2 (file units): three rows around the axis, two along it.
    const QUARTER_WALL: [[[f64; 3]; 2]; 3] = [
        [[1.0, 0.0, 0.0], [1.0, 0.0, 2.0]],
        [[1.0, 1.0, 0.0], [1.0, 1.0, 2.0]],
        [[0.0, 1.0, 0.0], [0.0, 1.0, 2.0]],
    ];
    const WALL_KNOTS: &str = "(3,3),(2,2),(0.,1.),(0.,1.),.UNSPECIFIED.";

    /// The nine control points of a full circle of radius 1 about Z as
    /// four rational quadratic quarter arcs (x, y; file units).
    const RING_XY: [[f64; 2]; 9] = [
        [1.0, 0.0],
        [1.0, 1.0],
        [0.0, 1.0],
        [-1.0, 1.0],
        [-1.0, 0.0],
        [-1.0, -1.0],
        [0.0, -1.0],
        [1.0, -1.0],
        [1.0, 0.0],
    ];

    /// The weights that make [`QUARTER_WALL`] a circular arc in u.
    fn wall_weights() -> String {
        format!("((1.,1.),({FRAC_1_SQRT_2:?},{FRAC_1_SQRT_2:?}),(1.,1.))")
    }

    #[test]
    fn simple_and_complex_bspline_forms_read_the_same_data() {
        let mut w = Writer::new();
        let grid = point_grid(&mut w, &QUARTER_WALL);
        // u_closed is written .T. on purpose: a quarter wall is open, and
        // the flag is for information only.
        let base = format!("2,1,{grid},.UNSPECIFIED.,.T.,.F.,.F.");
        let weights = wall_weights();
        let simple = w.add(&format!(
            "B_SPLINE_SURFACE_WITH_KNOTS('',{base},{WALL_KNOTS})"
        ));
        let complex = w.add(&format!(
            "(BOUNDED_SURFACE()B_SPLINE_SURFACE({base})B_SPLINE_SURFACE_WITH_KNOTS({WALL_KNOTS})\
             GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM('')SURFACE())"
        ));
        // The same records in another order: nothing depends on it.
        let shuffled = w.add(&format!(
            "(SURFACE()REPRESENTATION_ITEM('')B_SPLINE_SURFACE_WITH_KNOTS({WALL_KNOTS})\
             GEOMETRIC_REPRESENTATION_ITEM()B_SPLINE_SURFACE({base})BOUNDED_SURFACE())"
        ));
        // The layout public exporter files write for a rational surface.
        let rational = w.add(&format!(
            "(BOUNDED_SURFACE()B_SPLINE_SURFACE({base})B_SPLINE_SURFACE_WITH_KNOTS({WALL_KNOTS})\
             GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_SURFACE({weights})\
             REPRESENTATION_ITEM('')SURFACE())"
        ));
        // The other wrong flag: a wall all the way round its axis, with
        // u_closed written .F..
        let ring: Vec<[[f64; 3]; 2]> = RING_XY
            .iter()
            .map(|&[x, y]| [[x, y, 0.0], [x, y, 2.0]])
            .collect();
        let ring_grid = point_grid(&mut w, &ring);
        let ring_weights: Vec<String> = (0..9)
            .map(|i| if i % 2 == 0 { 1.0 } else { FRAC_1_SQRT_2 })
            .map(|x| format!("({x:?},{x:?})"))
            .collect();
        let round = w.add(&format!(
            "(BOUNDED_SURFACE()B_SPLINE_SURFACE(2,1,{ring_grid},.UNSPECIFIED.,.F.,.F.,.F.)\
             B_SPLINE_SURFACE_WITH_KNOTS((3,2,2,2,3),(2,2),(0.,0.25,0.5,0.75,1.),(0.,1.),\
             .UNSPECIFIED.)GEOMETRIC_REPRESENTATION_ITEM()\
             RATIONAL_B_SPLINE_SURFACE(({}))REPRESENTATION_ITEM('')SURFACE())",
            ring_weights.join(",")
        ));
        let ex = part21::parse(&w.finish()).unwrap();
        // Inch units: lengths are scaled, knots and weights are not.
        let r = spline_reader(&ex, 25.4);

        let data = r.bspline_surface_data(simple).unwrap();
        assert_eq!(data, r.bspline_surface_data(complex).unwrap());
        assert_eq!(data, r.bspline_surface_data(shuffled).unwrap());
        assert_eq!(data.degree, (2, 1));
        assert_eq!(data.size, (3, 2));
        assert_eq!(data.points.len(), 6);
        // Point (i, j) is entry i * 2 + j: the outer list runs in u.
        assert_eq!(data.points[1], DVec3::new(25.4, 0.0, 50.8));
        assert_eq!(data.points[2], DVec3::new(25.4, 25.4, 0.0));
        assert_eq!(data.points[5], DVec3::new(0.0, 25.4, 50.8));
        assert_eq!(
            data.knots,
            (
                KnotData::Listed {
                    mults: vec![3, 3],
                    knots: vec![0.0, 1.0]
                },
                KnotData::Listed {
                    mults: vec![2, 2],
                    knots: vec![0.0, 1.0]
                }
            )
        );
        assert_eq!(data.weights, None);
        assert_eq!(data.form, "UNSPECIFIED");
        assert_eq!(data.closed_flags, (Some(true), Some(false)));

        // The rational instance holds the same data plus its weights.
        let with_weights = r.bspline_surface_data(rational).unwrap();
        let s = FRAC_1_SQRT_2;
        assert_eq!(with_weights.weights, Some(vec![1.0, 1.0, s, s, 1.0, 1.0]));
        assert_eq!(
            SurfaceData {
                weights: None,
                ..with_weights.clone()
            },
            data
        );

        // Built, the rational one is the cylinder wall, in millimetres.
        let wall = with_weights.nurbs(rational).unwrap();
        for i in 0..=10 {
            for j in 0..=4 {
                let (u, v) = (f64::from(i) / 10.0, f64::from(j) / 4.0);
                let p = wall.eval(DVec2::new(u, v));
                assert!((p.x.hypot(p.y) - 25.4).abs() <= 1e-12, "radius at {u}, {v}");
                assert!((p.z - 50.8 * v).abs() <= 1e-12, "height at {u}, {v}");
            }
        }
        // The flag said closed in u; the data says open, and wins.
        assert_eq!(wall.closed(), (false, false));
        // And the other way round: flagged open in u, the full wall is
        // closed in u because its data is.
        let round_data = r.bspline_surface_data(round).unwrap();
        assert_eq!(round_data.closed_flags, (Some(false), Some(false)));
        assert_eq!(round_data.size, (9, 2));
        let round_wall = round_data.nurbs(round).unwrap();
        assert_eq!(round_wall.closed(), (true, false));
        for i in 0..=16 {
            let p = round_wall.eval(DVec2::new(f64::from(i) / 16.0, 0.5));
            assert!((p.x.hypot(p.y) - 25.4).abs() <= 1e-12, "radius at {i}/16");
            assert!((p.z - 25.4).abs() <= 1e-12, "height at {i}/16");
        }
        // It goes round: halfway in u is the far side of the axis.
        let far = round_wall.eval(DVec2::new(0.5, 0.0));
        assert!((far - DVec3::new(-25.4, 0.0, 0.0)).length() <= 1e-12);
        // Without the weights the same control points bulge outside the
        // cylinder: the simple form really has none.
        let bulge = data.nurbs(simple).unwrap().eval(DVec2::new(0.5, 0.0));
        assert!((bulge - DVec3::new(19.05, 19.05, 0.0)).length() <= 1e-12);
    }

    #[test]
    fn bspline_curves_read_in_both_forms_and_flags_are_not_trusted() {
        let mut w = Writer::new();
        let arc = point_row(&mut w, &[[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]]);
        let s = FRAC_1_SQRT_2;
        let simple = w.add(&format!(
            "B_SPLINE_CURVE_WITH_KNOTS('',2,{arc},.UNSPECIFIED.,.F.,.F.,(3,3),(0.,1.),\
             .UNSPECIFIED.)"
        ));
        let complex = w.add(&format!(
            "(BOUNDED_CURVE()B_SPLINE_CURVE(2,{arc},.UNSPECIFIED.,.F.,.F.)\
             B_SPLINE_CURVE_WITH_KNOTS((3,3),(0.,1.),.UNSPECIFIED.)CURVE()\
             GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM(''))"
        ));
        // A quarter arc flagged closed, and a full circle flagged open.
        let quarter = w.add(&format!(
            "(BOUNDED_CURVE()B_SPLINE_CURVE(2,{arc},.CIRCULAR_ARC.,.T.,.F.)\
             B_SPLINE_CURVE_WITH_KNOTS((3,3),(0.,1.),.UNSPECIFIED.)CURVE()\
             GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_CURVE((1.,{s:?},1.))\
             REPRESENTATION_ITEM(''))"
        ));
        let ring = point_row(&mut w, &RING_XY.map(|[x, y]| [x, y, 0.0]));
        let circle = w.add(&format!(
            "(BOUNDED_CURVE()B_SPLINE_CURVE(2,{ring},.CIRCULAR_ARC.,.F.,.F.)\
             B_SPLINE_CURVE_WITH_KNOTS((3,2,2,2,3),(0.,0.25,0.5,0.75,1.),.UNSPECIFIED.)CURVE()\
             GEOMETRIC_REPRESENTATION_ITEM()\
             RATIONAL_B_SPLINE_CURVE((1.,{s:?},1.,{s:?},1.,{s:?},1.,{s:?},1.))\
             REPRESENTATION_ITEM(''))"
        ));
        let quasi = w.add(&format!(
            "QUASI_UNIFORM_CURVE('',2,{arc},.UNSPECIFIED.,.F.,.F.)"
        ));
        let ex = part21::parse(&w.finish()).unwrap();
        let r = spline_reader(&ex, 10.0);

        let data = r.bspline_curve_data(simple).unwrap();
        assert_eq!(data, r.bspline_curve_data(complex).unwrap());
        assert_eq!(data.degree, 2);
        assert_eq!(
            data.points,
            vec![
                DVec3::new(10.0, 0.0, 0.0),
                DVec3::new(10.0, 10.0, 0.0),
                DVec3::new(0.0, 10.0, 0.0)
            ]
        );
        assert_eq!(
            data.knots,
            KnotData::Listed {
                mults: vec![3, 3],
                knots: vec![0.0, 1.0]
            }
        );
        assert_eq!(data.weights, None);
        assert_eq!(
            (data.form.as_str(), data.closed_flag),
            ("UNSPECIFIED", Some(false))
        );

        let arc_data = r.bspline_curve_data(quarter).unwrap();
        assert_eq!(arc_data.weights, Some(vec![1.0, s, 1.0]));
        assert_eq!(arc_data.form, "CIRCULAR_ARC");
        assert_eq!(arc_data.closed_flag, Some(true));
        let arc_curve = arc_data.nurbs(quarter).unwrap();
        assert!(
            !arc_curve.closed(),
            "the flag said closed; the data is a quarter"
        );
        let ring_data = r.bspline_curve_data(circle).unwrap();
        assert_eq!(ring_data.closed_flag, Some(false));
        let ring_curve = ring_data.nurbs(circle).unwrap();
        assert!(
            ring_curve.closed(),
            "the flag said open; the data is a full circle"
        );
        for i in 0..=40 {
            let u = f64::from(i) / 40.0;
            assert!(
                (arc_curve.eval(u).length() - 10.0).abs() <= 1e-12,
                "arc at {u}"
            );
            assert!(
                (ring_curve.eval(u).length() - 10.0).abs() <= 1e-12,
                "circle at {u}"
            );
        }

        // A default-knot kind reads as its knotted twin where they agree.
        let quasi_data = r.bspline_curve_data(quasi).unwrap();
        assert_eq!(quasi_data.knots, KnotData::QuasiUniform);
        let (a, b) = (
            quasi_data.nurbs(quasi).unwrap(),
            data.nurbs(simple).unwrap(),
        );
        for i in 0..=8 {
            let u = f64::from(i) / 8.0;
            assert_eq!(a.eval(u), b.eval(u));
        }

        // Instances are found under every record name, in either form.
        assert!(r.is_a(simple, "B_SPLINE_CURVE_WITH_KNOTS"));
        assert!(!r.is_a(simple, "RATIONAL_B_SPLINE_CURVE"));
        assert!(r.is_a(quarter, "RATIONAL_B_SPLINE_CURVE"));
        assert!(r.is_a(quarter, "B_SPLINE_CURVE_WITH_KNOTS"));
        assert!(r.is_a(quarter, "BOUNDED_CURVE"));
        assert!(!r.is_a(quarter, "B_SPLINE_SURFACE"));
        assert!(!r.is_a(99_999, "B_SPLINE_CURVE"));
        assert!(matches!(r.inst(quarter), Ok(Instance::Complex(parts)) if parts.len() == 7));
        assert!(matches!(r.inst(simple), Ok(Instance::Simple(_))));
        assert_eq!(r.inst(99_999).unwrap_err(), "#99999 is missing");
        // The old accessor still sees simple instances only.
        assert!(r.rec(quarter).is_err());
    }

    /// A bounded surface curve written as a complex instance around the
    /// 3D curve `curve_3d` (`#n`, or `$` for none), with the records
    /// `extra` added. Its last two attributes (the associated geometry
    /// and which representation is preferred) are not read by
    /// OpenStation; the values written here are placeholders, not checked
    /// against the standard.
    fn surface_curve(w: &mut Writer, curve_3d: &str, extra: &str) -> u64 {
        w.add(&format!(
            "(BOUNDED_CURVE()BOUNDED_SURFACE_CURVE()CURVE()GEOMETRIC_REPRESENTATION_ITEM()\
             {extra}REPRESENTATION_ITEM('')SURFACE_CURVE({curve_3d},(),.CURVE_3D.))"
        ))
    }

    #[test]
    fn curves_and_surfaces_dispatch_on_simple_and_complex_instances() {
        let mut w = Writer::new();
        let start = w.point([0.0; 3]);
        let along = w.dir([1.0, 0.0, 0.0]);
        let vector = w.add(&format!("VECTOR('',#{along},1.)"));
        let line = w.add(&format!("LINE('',#{start},#{vector})"));
        let ring = circle(&mut w, 0.0, 10.0);
        // A bounded surface curve as a complex instance: the 3D curve is
        // the first attribute of its SURFACE_CURVE record.
        let on_line = surface_curve(&mut w, &format!("#{line}"), "");
        let on_ring = surface_curve(&mut w, &format!("#{ring}"), "");
        let seam = surface_curve(&mut w, &format!("#{line}"), "SEAM_CURVE()");
        // The records in another order.
        let shuffled = w.add(&format!(
            "(SURFACE_CURVE(#{ring},(),.CURVE_3D.)REPRESENTATION_ITEM('')CURVE()\
             BOUNDED_SURFACE_CURVE()GEOMETRIC_REPRESENTATION_ITEM()BOUNDED_CURVE())"
        ));
        // Wrapped again, by a simple and by a complex instance.
        let simple_around = w.add(&format!("SURFACE_CURVE('',#{on_ring},(),.CURVE_3D.)"));
        let twice = surface_curve(&mut w, &format!("#{simple_around}"), "");
        // chain[k] is the line behind k + 1 wrappers.
        let mut chain = vec![on_line];
        for k in 0..4 {
            let inner = format!("#{}", chain[k]);
            chain.push(surface_curve(&mut w, &inner, ""));
        }
        let unset = surface_curve(&mut w, "$", "");
        // Spline curves read in either form; a spline surface is named
        // until the spline faces are read.
        let arc = point_row(&mut w, &[[1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]]);
        let s = FRAC_1_SQRT_2;
        let rational_curve = w.add(&format!(
            "(BOUNDED_CURVE()B_SPLINE_CURVE(2,{arc},.UNSPECIFIED.,.F.,.F.)\
             B_SPLINE_CURVE_WITH_KNOTS((3,3),(0.,1.),.UNSPECIFIED.)CURVE()\
             GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_CURVE((1.,{s:?},1.))\
             REPRESENTATION_ITEM(''))"
        ));
        let knotted_curve = w.add(&format!(
            "(BOUNDED_CURVE()B_SPLINE_CURVE(2,{arc},.UNSPECIFIED.,.F.,.F.)\
             B_SPLINE_CURVE_WITH_KNOTS((3,3),(0.,1.),.UNSPECIFIED.)CURVE()\
             GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM(''))"
        ));
        let simple_curve = w.add(&format!(
            "B_SPLINE_CURVE_WITH_KNOTS('',2,{arc},.UNSPECIFIED.,.F.,.F.,(3,3),(0.,1.),\
             .UNSPECIFIED.)"
        ));
        let grid = point_grid(&mut w, &QUARTER_WALL);
        let base = format!("2,1,{grid},.UNSPECIFIED.,.F.,.F.,.F.");
        let rational_surface = w.add(&format!(
            "(BOUNDED_SURFACE()B_SPLINE_SURFACE({base})B_SPLINE_SURFACE_WITH_KNOTS({WALL_KNOTS})\
             GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_SURFACE({})\
             REPRESENTATION_ITEM('')SURFACE())",
            wall_weights()
        ));
        let quasi_surface = w.add(&format!(
            "(BOUNDED_SURFACE()B_SPLINE_SURFACE({base})GEOMETRIC_REPRESENTATION_ITEM()\
             QUASI_UNIFORM_SURFACE()REPRESENTATION_ITEM('')SURFACE())"
        ));
        let unit = w.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
        let pl = w.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let plane = w.add(&format!("PLANE('',#{pl})"));
        let ex = part21::parse(&w.finish()).unwrap();
        let r = spline_reader(&ex, 1.0);

        assert_eq!(r.curve(line, 0), Ok(Curve::Line));
        assert_eq!(r.curve(on_line, 0), Ok(Curve::Line));
        assert_eq!(r.curve(seam, 0), Ok(Curve::Line));
        // The circle keeps the id of the CIRCLE itself, so arcs reached
        // through different wrappers still merge into one feature.
        let direct = r.curve(ring, 0).unwrap();
        assert!(matches!(direct, Curve::Circle { r, id, .. } if id == ring && r == 10.0));
        for wrapped in [on_ring, shuffled, simple_around, twice] {
            assert_eq!(r.curve(wrapped, 0), Ok(direct.clone()), "#{wrapped}");
        }
        // Wrappers are followed four deep, as for simple instances.
        assert_eq!(r.curve(chain[3], 0), Ok(Curve::Line));
        assert_eq!(
            r.curve(chain[4], 0).unwrap_err(),
            "edge curve SURFACE_CURVE is not supported"
        );
        assert_eq!(r.curve(unset, 0).unwrap_err(), "curve without its 3D curve");
        // A spline curve reads in either form, the rational one as the
        // quarter circle it is; each keeps the id of its own instance.
        let Ok(Curve::BSpline { c, id, round }) = r.curve(rational_curve, 0) else {
            panic!("the rational curve did not read as a B-spline");
        };
        assert_eq!((id, round), (rational_curve, false));
        for i in 0..=8 {
            let p = c.eval(f64::from(i) / 8.0);
            assert!((p.length() - 1.0).abs() <= 1e-12, "radius at {i}/8");
        }
        let (Ok(Curve::BSpline { c: knotted, .. }), Ok(Curve::BSpline { c: simple, .. })) =
            (r.curve(knotted_curve, 0), r.curve(simple_curve, 0))
        else {
            panic!("the curves without weights did not read as B-splines");
        };
        assert_eq!(knotted, simple, "one curve written in two forms");
        assert_ne!(knotted, c, "the weights are part of the curve");
        // What is not read yet is named by what it is.
        assert_eq!(
            r.surface(rational_surface).unwrap_err(),
            "surface RATIONAL_B_SPLINE_SURFACE is not supported"
        );
        assert_eq!(
            r.surface(quasi_surface).unwrap_err(),
            "surface B_SPLINE_SURFACE is not supported"
        );
        assert_eq!(
            r.surface(unit).unwrap_err(),
            "surface LENGTH_UNIT+NAMED_UNIT+SI_UNIT is not supported"
        );
        assert_eq!(
            r.curve(unit, 0).unwrap_err(),
            "edge curve LENGTH_UNIT+NAMED_UNIT+SI_UNIT is not supported"
        );
        assert!(matches!(r.surface(plane), Ok(Surface::Plane(_))));
        assert_eq!(r.curve(99_999, 0).unwrap_err(), "#99999 is missing");
        assert_eq!(r.surface(99_999).unwrap_err(), "#99999 is missing");

        // Through the whole reader: a disc whose rim is a circle behind a
        // complex surface curve reads with its exact circle.
        let disc = |rim_of: &dyn Fn(&mut Writer, u64) -> u64,
                    surface_of: &dyn Fn(&mut Writer, u64) -> u64| {
            let mut w = Writer::new();
            w.mm_context();
            let ring = circle(&mut w, 0.0, 10.0);
            let rim = rim_of(&mut w, ring);
            let v = w.vertex([10.0, 0.0, 0.0]);
            let e = w.arc_edge(v, v, rim);
            let lp = w.edge_loop(&[(e, true)]);
            let bound = w.bound(lp, true);
            let pl = w.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
            let plane = w.add(&format!("PLANE('',#{pl})"));
            let surface = surface_of(&mut w, plane);
            let face = w.face(&[bound], surface, true);
            w.add(&format!("OPEN_SHELL('',(#{face}))"));
            read(&w.finish())
        };
        let plain = disc(&|_, ring| ring, &|_, plane| plane).unwrap();
        let wrapped = disc(
            &|w, ring| surface_curve(w, &format!("#{ring}"), ""),
            &|_, plane| plane,
        )
        .unwrap();
        assert_eq!(wrapped.faces, 1);
        assert!(wrapped.skipped.is_empty(), "{:?}", wrapped.skipped);
        assert_eq!(wrapped.circles.len(), 1);
        assert_eq!(wrapped.circles[0].centre, DVec3::ZERO);
        assert_eq!(wrapped.circles[0].radius, 10.0);
        assert!((wrapped.circles[0].sweep - TAU).abs() <= 1e-12);
        // The same part as without the wrapper.
        assert_eq!(wrapped, plain);
        // A face on a complex spline surface is skipped with its kind.
        let on_spline = disc(&|_, ring| ring, &|w, _| {
            let grid = point_grid(w, &QUARTER_WALL);
            w.add(&format!(
                "(BOUNDED_SURFACE()B_SPLINE_SURFACE(2,1,{grid},.UNSPECIFIED.,.F.,.F.,.F.)\
                 B_SPLINE_SURFACE_WITH_KNOTS({WALL_KNOTS})GEOMETRIC_REPRESENTATION_ITEM()\
                 RATIONAL_B_SPLINE_SURFACE({})REPRESENTATION_ITEM('')SURFACE())",
                wall_weights()
            ))
        });
        assert_eq!(
            on_spline,
            Err(StepError::NoSupportedFaces(vec![
                "surface RATIONAL_B_SPLINE_SURFACE is not supported".to_owned()
            ]))
        );
    }

    #[test]
    fn default_knot_kinds_and_bad_spline_data_are_named() {
        let mut w = Writer::new();
        let grid = point_grid(&mut w, &QUARTER_WALL);
        let base = format!("2,1,{grid},.UNSPECIFIED.,.F.,.F.,.F.");
        let weights = wall_weights();
        let knotted = w.add(&format!(
            "B_SPLINE_SURFACE_WITH_KNOTS('',{base},{WALL_KNOTS})"
        ));
        let quasi = w.add(&format!("QUASI_UNIFORM_SURFACE('',{base})"));
        let bezier = w.add(&format!("BEZIER_SURFACE('',{base})"));
        let uniform = w.add(&format!("UNIFORM_SURFACE('',{base})"));
        let rational_knotted = w.add(&format!(
            "(B_SPLINE_SURFACE({base})B_SPLINE_SURFACE_WITH_KNOTS({WALL_KNOTS})\
             RATIONAL_B_SPLINE_SURFACE({weights})SURFACE())"
        ));
        let rational_quasi = w.add(&format!(
            "(B_SPLINE_SURFACE({base})QUASI_UNIFORM_SURFACE()\
             RATIONAL_B_SPLINE_SURFACE({weights})SURFACE())"
        ));
        let ex = part21::parse(&w.finish()).unwrap();
        let r = spline_reader(&ex, 1.0);
        let surface = |id: u64| r.bspline_surface_data(id).unwrap().nurbs(id).unwrap();
        let grid_points = |s: &NurbsSurface| -> Vec<DVec3> {
            let (lo, hi) = s.domain();
            (0..=6)
                .flat_map(|i| (0..=3).map(move |j| (f64::from(i) / 6.0, f64::from(j) / 3.0)))
                .map(|(a, b)| s.eval(lo + (hi - lo) * DVec2::new(a, b)))
                .collect()
        };
        let twin = grid_points(&surface(knotted));
        for (id, kind) in [(quasi, KnotData::QuasiUniform), (bezier, KnotData::Bezier)] {
            let data = r.bspline_surface_data(id).unwrap();
            assert_eq!(data.knots, (kind.clone(), kind));
            assert_eq!(grid_points(&data.nurbs(id).unwrap()), twin);
        }
        // Uniform knots are another surface on the same control points:
        // unclamped, so it does not reach its corner control points.
        let data = r.bspline_surface_data(uniform).unwrap();
        assert_eq!(data.knots, (KnotData::Uniform, KnotData::Uniform));
        let s = data.nurbs(uniform).unwrap();
        assert_eq!(s.domain(), (DVec2::ZERO, DVec2::ONE));
        assert_eq!(s.eval(DVec2::ZERO), DVec3::new(1.0, 0.5, 0.0));
        // A rational default-knot surface is a complex instance with an
        // empty kind record.
        assert_eq!(
            grid_points(&surface(rational_quasi)),
            grid_points(&surface(rational_knotted))
        );
        assert_ne!(grid_points(&surface(rational_quasi)), twin);

        // Bad data: every message names the instance and what is wrong.
        let read = |body: &str| -> (u64, Result<SurfaceData, String>, Result<CurveData, String>) {
            let mut w = Writer::new();
            let grid = point_grid(&mut w, &QUARTER_WALL);
            let row = point_row(&mut w, &QUARTER_WALL[0]);
            let dir = w.dir([0.0, 0.0, 1.0]);
            let body = body
                .replace("GRID", &grid)
                .replace("ROW", &row)
                .replace("DIR", &format!("#{dir}"))
                .replace("WEIGHTS", &wall_weights());
            let id = w.add(&body);
            let ex = part21::parse(&w.finish()).unwrap();
            let r = spline_reader(&ex, 1.0);
            (id, r.bspline_surface_data(id), r.bspline_curve_data(id))
        };
        let surface_error = |body: &str| -> String {
            let (id, data, _) = read(body);
            let err = match data {
                Ok(data) => data.nurbs(id).map(|_| ()).unwrap_err(),
                Err(e) => e,
            };
            let named = format!("B-spline #{id}: ");
            assert!(err.starts_with(&named), "{err}");
            err[named.len()..].to_owned()
        };
        let tail = ".UNSPECIFIED.,.F.,.F.,.F.";
        assert_eq!(
            surface_error(&format!("B_SPLINE_SURFACE('',2,1,GRID,{tail})")),
            "it carries no knots (no B_SPLINE_SURFACE_WITH_KNOTS, UNIFORM_SURFACE, \
             QUASI_UNIFORM_SURFACE or BEZIER_SURFACE record)"
        );
        assert!(
            surface_error(&format!(
                "(B_SPLINE_SURFACE(2,1,GRID,{tail})RATIONAL_B_SPLINE_SURFACE(WEIGHTS)SURFACE())"
            ))
            .starts_with("it carries no knots")
        );
        assert_eq!(
            surface_error("B_SPLINE_SURFACE_WITH_KNOTS('',1,1)"),
            "it has too few attributes"
        );
        assert_eq!(
            surface_error(&format!(
                "B_SPLINE_SURFACE_WITH_KNOTS('',1,1,(),{tail},(),(),(),(),.UNSPECIFIED.)"
            )),
            "in u, its 0 control points are too few for degree 1 (at least 2 are needed)"
        );
        assert_eq!(
            surface_error(&format!(
                "B_SPLINE_SURFACE_WITH_KNOTS('',2,1,GRID,{tail},(3,2),(2,2),(0.,1.),(0.,1.),\
                 .UNSPECIFIED.)"
            )),
            "in u, its knot multiplicities add up to 5, not 6 (3 control points + degree 2 + 1)"
        );
        assert_eq!(
            surface_error(&format!(
                "B_SPLINE_SURFACE_WITH_KNOTS('',2,1,GRID,{tail},(3,3),(2,1),(0.,1.),(0.,1.),\
                 .UNSPECIFIED.)"
            )),
            "in v, its knot multiplicities add up to 3, not 4 (2 control points + degree 1 + 1)"
        );
        assert_eq!(
            surface_error(&format!("BEZIER_SURFACE('',2,1,(ROW,ROW,ROW,ROW),{tail})")),
            "in u, its Bezier knots do not fit its control points"
        );
        assert_eq!(
            surface_error(&format!("QUASI_UNIFORM_SURFACE('',16,1,GRID,{tail})")),
            "in u, its degree 16 is outside 1 to 15"
        );
        assert_eq!(
            surface_error(&format!("QUASI_UNIFORM_SURFACE('',2,-1,GRID,{tail})")),
            "its v_degree -1 is outside 1 to 15"
        );
        assert_eq!(
            surface_error(&format!("QUASI_UNIFORM_SURFACE('',2.5,1,GRID,{tail})")),
            "its u_degree is not a whole number"
        );
        assert_eq!(
            surface_error(&format!("QUASI_UNIFORM_SURFACE('',2,1,(ROW,(#1)),{tail})")),
            "its rows of control points have different lengths"
        );
        assert_eq!(
            surface_error(&format!(
                "QUASI_UNIFORM_SURFACE('',2,1,((#1,DIR),ROW),{tail})"
            )),
            "#9 is a DIRECTION, not a CARTESIAN_POINT"
        );
        assert_eq!(
            surface_error(&format!(
                "(B_SPLINE_SURFACE(2,1,GRID,{tail})QUASI_UNIFORM_SURFACE()\
                 RATIONAL_B_SPLINE_SURFACE(((1.,1.),(1.,1.))))"
            )),
            "its weights do not match its grid of 3 by 2 control points"
        );
        assert_eq!(
            surface_error(&format!(
                "(B_SPLINE_SURFACE(2,1,GRID,{tail})QUASI_UNIFORM_SURFACE()\
                 RATIONAL_B_SPLINE_SURFACE(((1.,1.),(0.,1.),(1.,1.))))"
            )),
            "one of its weights is not a finite number greater than zero"
        );
        assert_eq!(
            surface_error(&format!(
                "B_SPLINE_SURFACE_WITH_KNOTS('',2,1,GRID,{tail},(3,3),(2,2),(0.,1.),(1.,0.),\
                 .UNSPECIFIED.)"
            )),
            "in v, its knots do not increase"
        );

        // The curve accessor words the same things for curves.
        let (id, _, curve) = read("BEZIER_CURVE('',2,(#1,#2,#3,#4),.UNSPECIFIED.,.F.,.F.)");
        assert_eq!(
            curve.unwrap().nurbs(id).unwrap_err(),
            format!("B-spline #{id}: its Bezier knots do not fit its control points")
        );
        let (id, _, curve) = read("B_SPLINE_CURVE('',2,ROW,.UNSPECIFIED.,.F.,.F.)");
        assert_eq!(
            curve.unwrap_err(),
            format!(
                "B-spline #{id}: it carries no knots (no B_SPLINE_CURVE_WITH_KNOTS, \
                 UNIFORM_CURVE, QUASI_UNIFORM_CURVE or BEZIER_CURVE record)"
            )
        );
        let (id, _, curve) = read(
            "B_SPLINE_CURVE_WITH_KNOTS('',1,ROW,.UNSPECIFIED.,.F.,.F.,(2,2),(0.,'x'),\
             .UNSPECIFIED.)",
        );
        assert_eq!(
            curve.unwrap_err(),
            format!("B-spline #{id}: one of its knots is not a number")
        );

        // Something that is not a spline, or not there, is said plainly.
        let (id, surface, curve) = read("PLANE('',#1)");
        assert_eq!(
            surface.unwrap_err(),
            format!("#{id} is not a B-spline surface")
        );
        assert_eq!(curve.unwrap_err(), format!("#{id} is not a B-spline curve"));
        let (id, surface, curve) = read(&format!("QUASI_UNIFORM_SURFACE('',2,1,GRID,{tail})"));
        assert!(surface.is_ok());
        assert_eq!(curve.unwrap_err(), format!("#{id} is not a B-spline curve"));
        let (id, surface, _) = read("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
        assert_eq!(
            surface.unwrap_err(),
            format!("#{id} is not a B-spline surface")
        );
        assert_eq!(
            r.bspline_surface_data(99_999).unwrap_err(),
            "#99999 is missing"
        );
    }

    // ---- B-spline and polyline edges ----

    /// The weights of [`RING_XY`]: 1 on the circle, cos 45° at the
    /// corners between.
    const RING_WEIGHTS: [f64; 9] = [
        1.0,
        FRAC_1_SQRT_2,
        1.0,
        FRAC_1_SQRT_2,
        1.0,
        FRAC_1_SQRT_2,
        1.0,
        FRAC_1_SQRT_2,
        1.0,
    ];

    fn nurbs_curve(
        degree: usize,
        points: &[[f64; 3]],
        weights: Option<&[f64]>,
        mults: &[i64],
        knots: &[f64],
    ) -> Rc<NurbsCurve> {
        let k = Knots::from_multiplicities(degree, points.len(), mults, knots).unwrap();
        let p = points.iter().map(|p| DVec3::from_array(*p)).collect();
        Rc::new(NurbsCurve::new(k, p, weights.map(<[f64]>::to_vec)).unwrap())
    }

    /// The full circle of radius `r` about +z through `centre` as a
    /// spline, starting at `centre + (r, 0, 0)`.
    fn ring_curve(centre: DVec3, r: f64) -> Rc<NurbsCurve> {
        let points = RING_XY.map(|[x, y]| [centre.x + r * x, centre.y + r * y, centre.z]);
        nurbs_curve(
            2,
            &points,
            Some(&RING_WEIGHTS),
            &[3, 2, 2, 2, 3],
            &[0.0, 0.25, 0.5, 0.75, 1.0],
        )
    }

    fn spline_edge(c: &Rc<NurbsCurve>) -> Curve {
        Curve::BSpline {
            c: Rc::clone(c),
            id: 7,
            round: false,
        }
    }

    /// Samples of an edge that must give no circle.
    fn samples(curve: &Curve, s: DVec3, e: DVec3, sense: bool, closed: bool) -> Vec<DVec3> {
        let mut circles = BTreeMap::new();
        let points = sample_edge(curve, s, e, sense, closed, &mut circles).unwrap();
        assert!(circles.is_empty(), "a spline or polyline gave a circle");
        points
    }

    /// Distance from `p` to the nearest point of the polyline `line`.
    fn off_polyline(p: DVec3, line: &[DVec3]) -> f64 {
        line.windows(2)
            .map(|s| off_chord(p, s[0], s[1]))
            .fold(f64::INFINITY, f64::min)
    }

    fn area(m: &Mesh) -> f64 {
        (0..m.triangle_count())
            .map(|i| {
                let [a, b, c] = m.triangle(i).unwrap().map(Vec3::as_dvec3);
                (b - a).cross(c - a).length() / 2.0
            })
            .sum()
    }

    /// One flat face in z = 0 facing +z, bounded by one loop of (edge,
    /// forward) pairs, as the only face of an open shell.
    fn flat_face(w: &mut Writer, edges: &[(u64, bool)]) -> u64 {
        let lp = w.edge_loop(edges);
        let bound = w.bound(lp, true);
        let pl = w.placement([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        let plane = w.add(&format!("PLANE('',#{pl})"));
        let face = w.face(&[bound], plane, true);
        w.add(&format!("OPEN_SHELL('',(#{face}))"));
        face
    }

    /// A disc of radius 10 in z = 0 whose rim is the curve `rim_of`
    /// writes, read through the whole reader.
    fn disc(rim_of: &dyn Fn(&mut Writer) -> u64) -> Result<CadPart, StepError> {
        let mut w = Writer::new();
        w.mm_context();
        let rim = rim_of(&mut w);
        let v = w.vertex([10.0, 0.0, 0.0]);
        let e = w.arc_edge(v, v, rim);
        flat_face(&mut w, &[(e, true)]);
        read(&w.finish())
    }

    #[test]
    fn plate_with_spline_rims_is_watertight_without_circle_features() {
        let mut plate = plasma_plate();
        plate.style = HoleStyle::SplineRims;
        let part = read(&plate_step(&plate)).unwrap();
        assert!(part.skipped.is_empty(), "{:?}", part.skipped);
        // The holes are drawn, but the file holds no CIRCLE: nothing to
        // snap to, and the import says so.
        assert!(part.circles.is_empty(), "{:?}", part.circles);
        assert_eq!(
            part.notes,
            vec!["8 round edges are B-spline curves; their centres are not snap points"]
        );
        assert_eq!(part.mm_per_unit, 1.0);
        assert_eq!(part.faces, 10);
        assert_watertight(&part.mesh, "spline rims");
        // The same bounds as the plate with CIRCLE rims: outward, holes
        // cut out, the rim polygons inscribed.
        let exact = 300.0 * 200.0 * 10.0 - 4.0 * PI * 15.0 * 15.0 * 10.0;
        let v = signed_volume(&part.mesh);
        assert!(v > exact && v < exact + 150.0, "volume {v}, exact {exact}");
        let b = part.mesh.bounds().unwrap();
        assert_eq!((b.min, b.max), (Vec3::ZERO, Vec3::new(300.0, 200.0, 10.0)));
        // Every vertex of a hole lies on its cylinder, at one of the two
        // rims; each rim is sampled finer than the coarsest arc step.
        let pos = part.mesh.positions();
        for &(cx, cy, dia) in &plate.holes {
            let mut rim: HashSet<[u32; 3]> = HashSet::new();
            for p in pos {
                let q = p.as_dvec3();
                let d = (q.x - cx).hypot(q.y - cy);
                if d < dia {
                    assert!((d - dia / 2.0).abs() < 1e-4, "hole vertex at radius {d}");
                    assert!(p.z == 0.0 || p.z == 10.0, "hole vertex at z = {}", p.z);
                    if p.z == 0.0 {
                        rim.insert(key(*p));
                    }
                }
            }
            assert!(rim.len() >= 36, "a rim of {} points", rim.len());
        }
        // The outline is the real edges: the box's 4 vertical edges and no
        // seam lines, as with CIRCLE rims.
        let vertical = part
            .mesh
            .outline()
            .unwrap()
            .iter()
            .filter(|[a, c]| {
                let (p, q) = (pos[*a as usize], pos[*c as usize]);
                p.x == q.x && p.y == q.y && p.z != q.z
            })
            .count();
        assert_eq!(vertical, 4);
        // Lean enough to draw: the finer rims add strips to the walls and
        // fans to the two flat faces, not a refinement cascade.
        let n = part.mesh.triangles().len();
        assert!(n <= 1500, "{n} triangles");

        // The same plate with CIRCLE rims differs only in what it knows
        // about its holes.
        plate.style = HoleStyle::Seam;
        let exact_rims = read(&plate_step(&plate)).unwrap();
        assert_eq!(exact_rims.circles.len(), 8);
        assert!(exact_rims.notes.is_empty());
        assert_eq!(exact_rims.faces, part.faces);
        assert!((signed_volume(&exact_rims.mesh) - v).abs() < 150.0);
    }

    #[test]
    fn spline_edge_samples_respect_the_chord_tolerance() {
        // A whole circle from its one vertex, with and against the curve.
        let centre = DVec3::new(60.0, 55.0, 10.0);
        let ring = ring_curve(centre, 15.0);
        let v = centre + DVec3::X * 15.0;
        // No fewer chords than an evenly stepped arc needs at this
        // tolerance, and — the halving stops as soon as a piece is within
        // it — fewer than twice as many.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let needed = (TAU / (2.0 * (1.0 - CHORD_TOL_MM / 15.0).acos())).ceil() as usize;
        for sense in [true, false] {
            let pts = samples(&spline_edge(&ring), v, v, sense, true);
            assert_eq!(
                (pts[0], pts[pts.len() - 1]),
                (v, v),
                "the ends are the vertex"
            );
            let chords = pts.len() - 1;
            assert!(
                (needed..2 * needed).contains(&chords),
                "{chords} chords, {needed} needed"
            );
            let turn = if sense { 1.0 } else { -1.0 };
            assert!((pts[1].y - centre.y) * turn > 0.0, "sense {sense}");
            for pair in pts.windows(2) {
                let (p, q) = (pair[0] - centre, pair[1] - centre);
                assert!((p.length() - 15.0).abs() <= 1e-12, "off the circle");
                assert!(p.z.abs() <= 1e-12);
                // Each chord stays within the tolerance of its arc, and
                // the points go round one way.
                let sagitta = 15.0 - ((p + q) / 2.0).length();
                assert!(sagitta <= CHORD_TOL_MM, "sagitta {sagitta}");
                assert!(p.cross(q).z * turn > 0.0, "sense {sense}");
            }
        }

        // A ring whose two ends miss each other by more than rounding does
        // not close. A closed edge on it is still the whole curve, from
        // one end to the other — or back, against the curve.
        let mut gap = RING_XY.map(|[x, y]| [15.0 * x, 15.0 * y, 0.0]);
        gap[8][2] = 1e-4;
        let gap = nurbs_curve(
            2,
            &gap,
            Some(&RING_WEIGHTS),
            &[3, 2, 2, 2, 3],
            &[0.0, 0.25, 0.5, 0.75, 1.0],
        );
        assert!(!gap.closed());
        let v = DVec3::X * 15.0;
        let round = samples(&spline_edge(&gap), v, v, true, true);
        assert!((needed..2 * needed).contains(&(round.len() - 1)));
        assert!(round[1].y > 0.0 && round[round.len() - 2].y < 0.0);
        let mut back = samples(&spline_edge(&gap), v, v, false, true);
        back.reverse();
        assert_eq!(back, round);

        // A wavy cubic with single and double knots; the edge covers a
        // stretch inside it, between vertices a little off the curve.
        let wavy = nurbs_curve(
            3,
            &[
                [0.0, 0.0, 0.0],
                [10.0, 30.0, 0.0],
                [30.0, -20.0, 5.0],
                [50.0, 40.0, 0.0],
                [70.0, -30.0, -5.0],
                [90.0, 20.0, 0.0],
                [100.0, 0.0, 0.0],
                [110.0, 10.0, 0.0],
            ],
            None,
            &[4, 1, 2, 1, 4],
            &[0.0, 1.0, 2.5, 3.0, 4.0],
        );
        let (t0, t1) = (0.4, 3.3);
        let off = DVec3::new(0.0, 0.0, 1e-7);
        let (s, e) = (wavy.eval(t0) + off, wavy.eval(t1) - off);
        let pts = samples(&spline_edge(&wavy), s, e, true, false);
        assert_eq!((pts[0], pts[pts.len() - 1]), (s, e), "the exact vertices");
        // Cut at every knot between the two vertices.
        for knot in [1.0, 2.5, 3.0] {
            assert!(pts.contains(&wavy.eval(knot)), "no sample at knot {knot}");
        }
        // The curve never leaves the samples' polyline by more than the
        // tolerance (the vertices' own offset aside), and the samples
        // follow the curve in order.
        for i in 0..=4000 {
            let t = t0 + (t1 - t0) * f64::from(i) / 4000.0;
            let d = off_polyline(wavy.eval(t), &pts);
            assert!(d <= CHORD_TOL_MM + 1e-6, "{d} mm off at {t}");
        }
        let params: Vec<f64> = pts.iter().map(|p| wavy.invert(*p, None).0).collect();
        assert!(params.is_sorted_by(|a, b| a < b), "{params:?}");
        // Halved only where the curve bends: nowhere near the thousands
        // of points the finest halving of every piece would give.
        assert!(pts.len() < 150, "{} points", pts.len());
        // The same edge written the other way round (from e to s, against
        // the curve) is the same points in reverse.
        let mut back = samples(&spline_edge(&wavy), e, s, false, false);
        back.reverse();
        assert_eq!(back, pts);

        // A straight cubic: as many parts per knot span as its degree and
        // no halving at all.
        let straight: Vec<[f64; 3]> = (0..6).map(|i| [10.0 * f64::from(i), 0.0, 0.0]).collect();
        let straight = nurbs_curve(3, &straight, None, &[4, 1, 1, 4], &[0.0, 1.0, 2.0, 3.0]);
        let pts = samples(
            &spline_edge(&straight),
            DVec3::ZERO,
            DVec3::X * 50.0,
            true,
            false,
        );
        assert_eq!(pts.len(), 3 * 3 + 1);
        assert!(pts.iter().all(|p| p.y == 0.0 && p.z == 0.0));
        assert!(pts.is_sorted_by(|a, b| a.x < b.x));

        // A circle a kilometre across would need about ten thousand
        // chords: the edge stops at its cap and stays on the circle.
        let huge = ring_curve(DVec3::ZERO, 1e6);
        let v = DVec3::X * 1e6;
        let pts = samples(&spline_edge(&huge), v, v, true, true);
        assert!(
            pts.len() > MAX_EDGE_POINTS / 4 && pts.len() <= MAX_EDGE_POINTS,
            "{} points",
            pts.len()
        );
        assert!(pts.iter().all(|p| (p.length() - 1e6).abs() <= 1e-6));
    }

    /// A clamped spline of `degree` on the knots 0, 1, 2, …, each of them
    /// single between the two ends, `interior` of them inside its range;
    /// control point `i` is `point(i)`.
    fn many_knot_curve(
        degree: u8,
        interior: u32,
        point: impl Fn(u32) -> [f64; 3],
    ) -> Rc<NurbsCurve> {
        let points: Vec<[f64; 3]> = (0..=interior + u32::from(degree)).map(point).collect();
        let knots: Vec<f64> = (0..=interior + 1).map(f64::from).collect();
        let mut mults = vec![1_i64; knots.len()];
        mults[0] = i64::from(degree) + 1;
        mults[knots.len() - 1] = i64::from(degree) + 1;
        nurbs_curve(usize::from(degree), &points, None, &mults, &knots)
    }

    #[test]
    fn spline_edges_with_thousands_of_knots_stay_within_the_point_cap() {
        // The vertices lie a little off the curve, as a real file's do.
        let off = DVec3::new(0.0, 0.0, 1e-7);

        // More knots between the vertices than an edge may have points: a
        // zigzag of degree 1 with a corner at each of its 5000 knots. Even
        // steps replace the knots, and nothing is halved: the steps miss
        // the corners, so every halving depth would pass the cap.
        let side = |i: u32| if i.is_multiple_of(2) { 1.0 } else { -1.0 };
        let zigzag = many_knot_curve(1, 5000, |i| [f64::from(i), side(i), 0.0]);
        let (lo, hi) = zigzag.domain();
        assert_eq!((lo, hi), (0.0, 5001.0));
        assert!(zigzag.knots().interior_knots().count() > MAX_EDGE_POINTS);
        let (s, e) = (zigzag.eval(lo) + off, zigzag.eval(hi) - off);
        let pts = samples(&spline_edge(&zigzag), s, e, true, false);
        assert_eq!((pts[0], pts[pts.len() - 1]), (s, e), "the exact vertices");
        // The cap is used, not given up for one chord between the vertices.
        assert!(
            pts.len() > MAX_EDGE_POINTS / 2 && pts.len() <= MAX_EDGE_POINTS,
            "{} points",
            pts.len()
        );
        // Every sample between the vertices lies on the zigzag (x is the
        // parameter, y runs between the two sides), and they follow it in
        // order.
        assert!(pts.is_sorted_by(|a, b| a.x < b.x));
        for p in &pts[1..pts.len() - 1] {
            let i = p.x.floor();
            let from = if i.rem_euclid(2.0) < 0.5 { 1.0 } else { -1.0 };
            let y = from - 2.0 * from * (p.x - i);
            assert!(
                (p.y - y).abs() <= 1e-9 && p.z.abs() <= 1e-12,
                "{p} is off the zigzag"
            );
        }
        // Written the other way round, the same points in reverse.
        let mut back = samples(&spline_edge(&zigzag), e, s, false, false);
        back.reverse();
        assert_eq!(back, pts);

        // Fewer knots than the cap, but too many to cut every piece
        // between two knots into as many parts as the degree (3): a piece
        // gets as many parts as fit, so that every knot keeps its sample.
        // A straight curve, so nothing is halved and the count is exact.
        for (interior, parts) in [(1500_u32, 2_usize), (3000, 1)] {
            let line = many_knot_curve(3, interior, |i| [f64::from(i), 0.0, 0.0]);
            let (lo, hi) = line.domain();
            let (s, e) = (line.eval(lo) + off, line.eval(hi) - off);
            let pts = samples(&spline_edge(&line), s, e, true, false);
            assert_eq!((pts[0], pts[pts.len() - 1]), (s, e), "the exact vertices");
            let pieces = usize::try_from(interior).unwrap() + 1;
            assert_eq!(pts.len(), pieces * parts + 1, "{interior} knots");
            assert!(pts.len() <= MAX_EDGE_POINTS);
            let inner: HashSet<[u64; 3]> = pts[1..pts.len() - 1]
                .iter()
                .map(|p| p.to_array().map(f64::to_bits))
                .collect();
            for knot in line.knots().interior_knots() {
                let at = line.eval(knot).to_array().map(f64::to_bits);
                assert!(inner.contains(&at), "no sample at knot {knot}");
            }
            assert!(pts.is_sorted_by(|a, b| a.x < b.x));
            assert!(
                pts[1..pts.len() - 1]
                    .iter()
                    .all(|p| p.y == 0.0 && p.z == 0.0)
            );
        }
    }

    /// A quarter disc of radius 10 in z = 0: lines from the origin to `a`
    /// and from `b` back, and between them an edge on the quarter arc from
    /// (10, 0, 0) to (0, 10, 0), a rational B-spline. The edge is written
    /// from `a` to `b` — or, with `flip`, from `b` to `a` and used
    /// backwards by the loop — with `same_sense` as given. Returns the
    /// file, the edge and its curve.
    fn quarter_disc(a: [f64; 3], b: [f64; 3], flip: bool, same_sense: bool) -> (String, u64, u64) {
        let mut w = Writer::new();
        w.mm_context();
        let o = (w.vertex([0.0; 3]), [0.0; 3]);
        let (a, b) = ((w.vertex(a), a), (w.vertex(b), b));
        let curve = w.bspline_curve(
            2,
            &[[10.0, 0.0, 0.0], [10.0, 10.0, 0.0], [0.0, 10.0, 0.0]],
            Some(&[1.0, FRAC_1_SQRT_2, 1.0]),
            &[3, 3],
            &[0.0, 1.0],
        );
        let (start, end) = if flip { (b.0, a.0) } else { (a.0, b.0) };
        let sense = if same_sense { ".T." } else { ".F." };
        let arc = w.add(&format!("EDGE_CURVE('',#{start},#{end},#{curve},{sense})"));
        let (oa, bo) = (w.line_edge(o, a), w.line_edge(b, o));
        flat_face(&mut w, &[(oa, true), (arc, !flip), (bo, true)]);
        (w.finish(), arc, curve)
    }

    #[test]
    fn edge_against_its_curve_is_reported() {
        let (a, b) = ([10.0, 0.0, 0.0], [0.0, 10.0, 0.0]);
        // With the curve, and against it with same_sense false: one face,
        // the same mesh either way.
        let with = read(&quarter_disc(a, b, false, true).0).unwrap();
        assert!(with.skipped.is_empty(), "{:?}", with.skipped);
        assert!(with.notes.is_empty(), "{:?}", with.notes);
        assert!(with.circles.is_empty());
        // The arc's chords are inscribed: a little less than the quarter
        // disc, by no more than chords at the full tolerance would lose.
        let exact = PI * 100.0 / 4.0;
        let got = area(&with.mesh);
        assert!(
            got < exact && got > exact - 0.55,
            "area {got}, exact {exact}"
        );
        let against = read(&quarter_disc(a, b, true, false).0).unwrap();
        assert_eq!(against.mesh, with.mesh);

        // The flag and the vertices disagree: the edge would have to run
        // backwards along a curve that does not close. Named, not guessed.
        for (flip, same_sense) in [(true, true), (false, false)] {
            let (text, edge, curve) = quarter_disc(a, b, flip, same_sense);
            assert_eq!(
                read(&text),
                Err(StepError::NoSupportedFaces(vec![format!(
                    "edge #{edge} runs against its curve #{curve}"
                )])),
                "flip {flip}, same_sense {same_sense}"
            );
        }
        // Two vertices that both sit before the start of the arc.
        let (text, edge, curve) = quarter_disc([10.0, -1.0, 0.0], [10.0, -2.0, 0.0], false, true);
        assert_eq!(
            read(&text),
            Err(StepError::NoSupportedFaces(vec![format!(
                "edge #{edge} has both its ends at one place on its curve #{curve}"
            )]))
        );
        // The message of the rule itself, for every kind of curve.
        let range = (0.0, 4.0);
        assert_eq!(
            edge_range((1.0, 3.0), true, false, false, range),
            Ok((1.0, 3.0))
        );
        assert_eq!(
            edge_range((3.0, 1.0), false, false, false, range),
            Ok((3.0, 1.0))
        );
        assert_eq!(
            edge_range((3.0, 1.0), true, false, false, range),
            Err("runs against its curve")
        );
        assert_eq!(
            edge_range((1.0, 3.0), false, false, false, range),
            Err("runs against its curve")
        );
        // A curve that closes is never run against: the edge goes round.
        assert_eq!(
            edge_range((3.0, 1.0), true, false, true, range),
            Ok((3.0, 5.0))
        );
        assert_eq!(
            edge_range((1.0, 3.0), false, false, true, range),
            Ok((1.0, -1.0))
        );
        // A closed edge covers the whole curve, from its vertex when the
        // curve closes.
        assert_eq!(
            edge_range((1.5, 1.5), true, true, true, range),
            Ok((1.5, 5.5))
        );
        assert_eq!(
            edge_range((1.5, 1.5), false, true, true, range),
            Ok((1.5, -2.5))
        );
        assert_eq!(
            edge_range((1.5, 1.5), true, true, false, range),
            Ok((0.0, 4.0))
        );
        assert_eq!(
            edge_range((1.5, 1.5), false, true, false, range),
            Ok((4.0, 0.0))
        );
    }

    #[test]
    fn intersection_and_bounded_surface_curves_unwrap() {
        let mut w = Writer::new();
        let ring = circle(&mut w, 0.0, 10.0);
        let spline = w.spline_circle([0.0; 3], 10.0);
        // Simple instances: the 3D curve follows the name. (The two
        // attributes after it are not read; placeholders, as above.)
        let inter = w.add(&format!("INTERSECTION_CURVE('',#{ring},(),.CURVE_3D.)"));
        let bounded = w.add(&format!(
            "BOUNDED_SURFACE_CURVE('',#{spline},(),.CURVE_3D.)"
        ));
        // Complex instances: the 3D curve is in the SURFACE_CURVE record.
        let complex_inter = w.add(&format!(
            "(CURVE()GEOMETRIC_REPRESENTATION_ITEM()INTERSECTION_CURVE()REPRESENTATION_ITEM('')\
             SURFACE_CURVE(#{ring},(),.CURVE_3D.))"
        ));
        let complex_bounded = surface_curve(&mut w, &format!("#{spline}"), "");
        // One kind around another.
        let nested = w.add(&format!("INTERSECTION_CURVE('',#{bounded},(),.CURVE_3D.)"));
        // chain[k] is the circle behind k + 1 intersection curves.
        let mut chain = vec![inter];
        for k in 0..4 {
            chain.push(w.add(&format!(
                "INTERSECTION_CURVE('',#{},(),.CURVE_3D.)",
                chain[k]
            )));
        }
        let unset = w.add("BOUNDED_SURFACE_CURVE('',$,(),.CURVE_3D.)");
        let ex = part21::parse(&w.finish()).unwrap();
        let r = spline_reader(&ex, 1.0);

        let circle_itself = r.curve(ring, 0).unwrap();
        assert!(matches!(circle_itself, Curve::Circle { id, .. } if id == ring));
        for wrapped in [inter, complex_inter, chain[3]] {
            assert_eq!(
                r.curve(wrapped, 0).as_ref(),
                Ok(&circle_itself),
                "#{wrapped}"
            );
        }
        let spline_itself = r.curve(spline, 0).unwrap();
        // The spline says it is a circular arc; it keeps its own id.
        assert!(
            matches!(&spline_itself, Curve::BSpline { id, round: true, c } if *id == spline && c.closed())
        );
        for wrapped in [bounded, complex_bounded, nested] {
            assert_eq!(
                r.curve(wrapped, 0).as_ref(),
                Ok(&spline_itself),
                "#{wrapped}"
            );
        }
        // Four wrappers deep and no further, as for the other kinds.
        assert_eq!(
            r.curve(chain[4], 0).unwrap_err(),
            "edge curve INTERSECTION_CURVE is not supported"
        );
        assert_eq!(r.curve(unset, 0).unwrap_err(), "curve without its 3D curve");

        // Through the whole reader: a disc whose rim CIRCLE sits behind an
        // intersection curve is the disc without the wrapper …
        let plain = disc(&|w| circle(w, 0.0, 10.0)).unwrap();
        assert_eq!(plain.circles.len(), 1);
        let wrapped = disc(&|w| {
            let ring = circle(w, 0.0, 10.0);
            w.add(&format!("INTERSECTION_CURVE('',#{ring},(),.CURVE_3D.)"))
        })
        .unwrap();
        assert_eq!(wrapped, plain);
        // … and one whose rim is a spline behind a bounded surface curve,
        // simple or complex, is round but has no circle to snap to.
        let exact = PI * 100.0;
        for complex in [false, true] {
            let part = disc(&|w| {
                let spline = w.spline_circle([0.0; 3], 10.0);
                if complex {
                    surface_curve(w, &format!("#{spline}"), "")
                } else {
                    w.add(&format!(
                        "BOUNDED_SURFACE_CURVE('',#{spline},(),.CURVE_3D.)"
                    ))
                }
            })
            .unwrap();
            assert_eq!(part.faces, 1, "complex {complex}");
            assert!(part.skipped.is_empty(), "{:?}", part.skipped);
            assert!(part.circles.is_empty(), "{:?}", part.circles);
            assert_eq!(
                part.notes,
                vec!["1 round edge is a B-spline curve; its centre is not a snap point"]
            );
            let got = area(&part.mesh);
            assert!(
                got < exact && got > exact - 2.2,
                "area {got}, exact {exact}"
            );
            for p in part.mesh.positions() {
                let d = f64::from(p.x).hypot(f64::from(p.y));
                assert!((d - 10.0).abs() < 1e-5 && p.z == 0.0, "rim point {p}");
            }
        }
    }

    #[test]
    fn polyline_edges_read() {
        // A house outline in z = 0: the floor is a line from A to B, the
        // walls and roof one polyline edge from B round to A.
        const A: [f64; 3] = [0.0, 0.0, 0.0];
        const B: [f64; 3] = [40.0, 0.0, 0.0];
        const ROOF: [[f64; 3]; 3] = [[40.0, 20.0, 0.0], [20.0, 35.0, 0.0], [0.0, 20.0, 0.0]];
        const HOUSE_AREA: f64 = 1100.0;
        // `points`: the polyline as written. `flip`: the edge is written
        // from A to B and used backwards by the loop.
        let house = |points: &[[f64; 3]], flip: bool, same_sense: bool| {
            let mut w = Writer::new();
            w.mm_context();
            let (a, b) = ((w.vertex(A), A), (w.vertex(B), B));
            let row = point_row(&mut w, points);
            let poly = w.add(&format!("POLYLINE('',{row})"));
            let (start, end) = if flip { (a.0, b.0) } else { (b.0, a.0) };
            let sense = if same_sense { ".T." } else { ".F." };
            let walls = w.add(&format!("EDGE_CURVE('',#{start},#{end},#{poly},{sense})"));
            let floor = w.line_edge(a, b);
            flat_face(&mut w, &[(floor, true), (walls, !flip)]);
            (w.finish(), walls)
        };
        let from_b: Vec<[f64; 3]> = [&[B][..], &ROOF, &[A]].concat();
        let from_a: Vec<[f64; 3]> = from_b.iter().rev().copied().collect();
        // The polyline runs on past both vertices: only the points between
        // them belong to the edge.
        let longer: Vec<[f64; 3]> =
            [&[[40.0, -30.0, 0.0]][..], &from_b, &[[0.0, -30.0, 0.0]]].concat();

        let first = read(&house(&from_b, false, true).0).unwrap();
        assert_eq!(first.faces, 1);
        assert!(first.skipped.is_empty(), "{:?}", first.skipped);
        assert!(first.notes.is_empty(), "{:?}", first.notes);
        assert!(first.circles.is_empty());
        // Exactly the five corners: the polyline's own points, nothing
        // added between them.
        let mut corners: Vec<[f32; 3]> = first
            .mesh
            .positions()
            .iter()
            .map(|p| p.to_array())
            .collect();
        corners.sort_by(|p, q| p.partial_cmp(q).unwrap());
        corners.dedup();
        assert_eq!(
            corners,
            vec![
                [0.0, 0.0, 0.0],
                [0.0, 20.0, 0.0],
                [20.0, 35.0, 0.0],
                [40.0, 0.0, 0.0],
                [40.0, 20.0, 0.0]
            ]
        );
        assert!((area(&first.mesh) - HOUSE_AREA).abs() < 1e-9);
        assert_eq!(first.mesh.outline().unwrap().len(), 5);
        // Every other way of writing the same edge gives the same mesh.
        for (points, flip, same_sense) in [
            (&from_a, false, false),
            (&from_a, true, true),
            (&from_b, true, false),
            (&longer, false, true),
        ] {
            let part = read(&house(points, flip, same_sense).0).unwrap();
            assert_eq!(
                part.mesh,
                first.mesh,
                "{} points, flip {flip}, same_sense {same_sense}",
                points.len()
            );
        }
        // Against a polyline that does not close: named.
        let (text, edge) = house(&from_a, false, true);
        assert_eq!(
            read(&text),
            Err(StepError::NoSupportedFaces(vec![format!(
                "edge #{edge} runs against its curve"
            )]))
        );

        // A closed polyline as one closed edge, its vertex at a corner
        // that is not the polyline's first point; with and against it.
        const SQUARE: [[f64; 3]; 5] = [
            [0.0, 0.0, 0.0],
            [30.0, 0.0, 0.0],
            [30.0, 30.0, 0.0],
            [0.0, 30.0, 0.0],
            [0.0, 0.0, 0.0],
        ];
        for same_sense in [true, false] {
            let mut w = Writer::new();
            w.mm_context();
            let v = w.vertex([30.0, 30.0, 0.0]);
            let row = point_row(&mut w, &SQUARE);
            let poly = w.add(&format!("POLYLINE('',{row})"));
            let sense = if same_sense { ".T." } else { ".F." };
            let e = w.add(&format!("EDGE_CURVE('',#{v},#{v},#{poly},{sense})"));
            flat_face(&mut w, &[(e, same_sense)]);
            let part = read(&w.finish()).unwrap();
            assert!(part.skipped.is_empty(), "{:?}", part.skipped);
            assert!((area(&part.mesh) - 900.0).abs() < 1e-9, "{same_sense}");
            assert_eq!(part.mesh.outline().unwrap().len(), 4, "{same_sense}");
            let b = part.mesh.bounds().unwrap();
            assert_eq!((b.min, b.max), (Vec3::ZERO, Vec3::new(30.0, 30.0, 0.0)));
        }
        // The samples themselves: from the vertex round the closed
        // polyline, past its first point, back to the vertex.
        let square = Curve::Polyline(Rc::new(SQUARE.map(DVec3::from_array).to_vec()));
        let corner = DVec3::new(30.0, 30.0, 0.0);
        let p = |x: f64, y: f64| DVec3::new(x, y, 0.0);
        assert_eq!(
            samples(&square, corner, corner, true, true),
            vec![corner, p(0.0, 30.0), p(0.0, 0.0), p(30.0, 0.0), corner]
        );
        assert_eq!(
            samples(&square, corner, corner, false, true),
            vec![corner, p(30.0, 0.0), p(0.0, 0.0), p(0.0, 30.0), corner]
        );
        // An edge between two points inside pieces: across the first
        // point of the closed polyline when that is the way round.
        assert_eq!(
            samples(&square, p(0.0, 10.0), p(10.0, 0.0), true, false),
            vec![p(0.0, 10.0), p(0.0, 0.0), p(10.0, 0.0)]
        );
        assert_eq!(
            samples(&square, p(10.0, 0.0), p(0.0, 10.0), true, false),
            vec![
                p(10.0, 0.0),
                p(30.0, 0.0),
                p(30.0, 30.0),
                p(0.0, 30.0),
                p(0.0, 10.0)
            ]
        );

        // Polylines that are not: said with the instance.
        let mut w = Writer::new();
        let one = point_row(&mut w, &[A]);
        let short = w.add(&format!("POLYLINE('',{one})"));
        let dir = w.dir([0.0, 0.0, 1.0]);
        let not_points = w.add(&format!("POLYLINE('',(#{dir},#{dir}))"));
        let numbers = w.add("POLYLINE('',(1.,2.))");
        let ex = part21::parse(&w.finish()).unwrap();
        let r = spline_reader(&ex, 1.0);
        assert_eq!(
            r.curve(short, 0).unwrap_err(),
            format!("polyline #{short} has fewer than two points")
        );
        assert_eq!(
            r.curve(not_points, 0).unwrap_err(),
            format!("#{dir} is a DIRECTION, not a CARTESIAN_POINT")
        );
        assert_eq!(
            r.curve(numbers, 0).unwrap_err(),
            format!("polyline #{numbers}: one of its points is not a point")
        );
    }
}
