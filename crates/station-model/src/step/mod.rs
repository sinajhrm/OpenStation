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
//! spheres and tori, bounded by lines, circles and ellipses. A face on any
//! other surface (B-spline, swept, offset …) or bounded by any other curve
//! is **skipped and reported** in [`CadPart::skipped`] — never silently
//! approximated.
//!
//! Entity attribute orders and the placement, circle and ellipse
//! definitions were checked against the published ISO 10303-42 schema
//! documentation (decisions.md, "Reference log — STEP entities"). What
//! could only be read in summary is marked ASSUMPTION (A35) where used.
//!
//! Each face is tessellated in its surface's (u, v) parameter plane: the
//! boundary loops are sampled (circles: chord error ≤ 0.05 mm, 2°–10°
//! steps), unwrapped across the periodic seam, triangulated by ear
//! clipping, refined until no interior edge spans more than one boundary
//! step, and lifted back onto the exact surface. Boundary points are the
//! exact edge samples, shared by both faces of an edge, so the mesh has no
//! cracks along edges.

pub mod part21;
pub mod sample;
mod triangulate;

use crate::mesh::{CircleFeature, Mesh, MeshError};
use glam::{DVec2, DVec3, Vec3};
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
#[derive(Debug, Clone, Copy, PartialEq)]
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

struct Reader<'a> {
    ex: &'a Exchange,
    mm: f64,
    rad: f64,
    /// Sampled edges by EDGE_CURVE id, from its start to its end vertex.
    edges: HashMap<u64, Rc<Vec<DVec3>>>,
    /// Circles by CIRCLE id: the feature and the angle covered so far.
    circles: BTreeMap<u64, CircleFeature>,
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

    fn curve(&self, id: u64, depth: usize) -> Result<Curve, String> {
        let r = self.rec(id)?;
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
            // Curves on surfaces and trimmed curves carry a 3D curve first.
            "SURFACE_CURVE" | "SEAM_CURVE" | "TRIMMED_CURVE" if depth < 4 => self.curve(
                reference(r, 1).ok_or("curve without its 3D curve")?,
                depth + 1,
            ),
            other => Err(format!("edge curve {other} is not supported")),
        }
    }

    fn surface(&self, id: u64) -> Result<Surface, String> {
        let r = self.rec(id)?;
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
    /// start vertex to its end vertex. ASSUMPTION (A35): same_sense true
    /// means the edge runs along the curve's increasing parameter.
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
        let points = sample_edge(curve, s, e, sense, closed, &mut self.circles);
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
/// feature in `circles`.
pub(crate) fn sample_edge(
    curve: Curve,
    s: DVec3,
    e: DVec3,
    sense: bool,
    closed: bool,
    circles: &mut BTreeMap<u64, CircleFeature>,
) -> Vec<DVec3> {
    match curve {
        Curve::Line => vec![s, e],
        Curve::Circle {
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
            sample_arc(s, e, ang(s), sweep, arc_step(radius), |t| {
                f.o + f.radial(t) * radius
            })
        }
        Curve::Ellipse { f, a, b } => {
            let ang = |p: DVec3| {
                let l = f.local(p);
                (l.y / b).atan2(l.x / a)
            };
            let sweep = sweep(ang(s), ang(e), sense, closed);
            sample_arc(s, e, ang(s), sweep, arc_step(a.max(b)), |t| {
                f.o + f.x * (a * t.cos()) + f.y * (b * t.sin())
            })
        }
    }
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
    };
    let mut meshes = Vec::with_capacity(faces.len());
    for fid in faces {
        meshes.push((format!("face #{fid}"), reader.face(fid)));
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
}
