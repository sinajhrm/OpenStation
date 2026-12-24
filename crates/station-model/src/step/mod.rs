//! STEP (ISO 10303, AP203/AP214/AP242) exact-CAD import — ADR-010.
//!
//! [`read`] turns a STEP file's boundary representation into:
//!
//! - a display [`Mesh`] (millimetres, the file's own axes) whose outline
//!   is the part's real edges, not the triangulation;
//! - the exact [`CircleFeature`]s of its circular edges in `f64`, so a
//!   target snapped to a hole centre equals the CAD centre exactly.
//!
//! What is read: faces on planes, cylinders, cones, spheres, tori and
//! B-spline surfaces (rational or not), bounded by lines, circles,
//! ellipses, B-spline curves (rational or not) and polylines. A face on
//! any other surface (swept, offset …) or bounded by any other curve, and
//! a face whose boundary does not lie on its B-spline surface within the
//! file's tolerance, is **skipped and reported** in [`CadPart::skipped`] —
//! never silently approximated. Only a `CIRCLE` gives an exact
//! [`CircleFeature`]: a round edge written as a B-spline curve is drawn,
//! and a note says its centre is not a snap point.
//!
//! Entity attribute orders and the placement, circle and ellipse
//! definitions were checked against the published ISO 10303-42 schema
//! documentation (decisions.md, "Reference log — STEP entities"). What
//! could only be read in summary is marked ASSUMPTION (A35) where used.
//!
//! Each face is tessellated in its surface's (u, v) parameter plane: the
//! boundary loops are sampled (circles: chord error ≤ 0.05 mm, 2°–10°
//! steps; B-spline curves: split at their knots, then halved to the same
//! chord error), placed on the surface (a closed form for the analytic
//! surfaces, a nearest-point search for a B-spline surface), unwrapped
//! across the seam of a closed direction (the cut line it is unrolled
//! along sampled like an edge), triangulated by ear clipping, refined
//! (analytic surfaces: until no interior edge spans more than one
//! boundary step, and on a sphere or torus — filled first with a lattice
//! of points about a step apart — until every triangle's and edge's
//! middle lies within the same chord error of the surface; B-spline
//! surfaces: until every interior edge stays within that chord error),
//! and lifted back onto the
//! exact surface. Boundary points are the exact edge samples, shared by
//! both faces of an edge, so the mesh has no cracks along edges.
//!
//! An assembly ([`assembly`]) is read through its product structure: each
//! distinct shape once, with the units and stated accuracy of its own
//! representation context, and placed wherever the file uses it. [`read`]
//! merges every placed shape into one part; [`assembly::read_assembly`]
//! keeps the shapes and their placements apart.

pub mod assembly;
#[cfg(test)]
mod nist;
mod nurbs;
pub mod part21;
pub mod sample;
pub(crate) mod shown;
mod triangulate;

use crate::mesh::{CircleFeature, Mesh, MeshError};
use glam::{DVec2, DVec3, Vec3};
use nurbs::{D2, Knots, MAX_DEGREE, NurbsCurve, NurbsSurface};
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
// ASSUMPTION (REL-a3a): OpenStation's number, not a value from a standard.
/// Refinement stops before one face's triangles pass this many; a face that
/// needs more is drawn coarser rather than built without bound.
const MAX_REFINED_TRIANGLES: usize = 1 << 17;
// ASSUMPTION (STEP faces, package M2-c8): OpenStation's number, not a value
// from a standard: the same cap as the points of one sampled edge.
/// Most parts the cut line of an unrolled face is divided into.
const MAX_CUT_PIECES: usize = 4096;
// ASSUMPTION (REL-a3a): OpenStation's number, not a value from a standard.
/// A face boundary point farther than this from the origin on any axis (a
/// thousand kilometres) is refused: no part of a robot cell is that large,
/// and beyond it the tessellation's squared distances lose all precision
/// (a hostile 1e308 overflows them to infinity).
const MAX_COORD_MM: f64 = 1e9;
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
// ASSUMPTION (STEP splines, U4 in docs/plan/m2-step.md): the three numbers
// below make up OpenStation's tolerance for "this point lies on that
// spline" (see `boundary_tolerance`); none is a value from a standard.
/// A boundary point this close to its B-spline surface (or a vertex to its
/// B-spline curve or polyline) lies on it, whatever the file says about its
/// own accuracy: millimetres.
const ON_SPLINE_TOL_MM: f64 = 0.01;
/// The most the file's own uncertainty may widen that tolerance to,
/// millimetres.
const MAX_FILE_TOL_MM: f64 = 1.0;
/// The tolerance is never tighter than this part of the part's size.
const TOL_PER_SIZE: f64 = 1e-6;
// ASSUMPTION (STEP splines): OpenStation's number, not a value from a
// standard (see `told_from_pole`).
/// A boundary point within the tolerance of a pole is a place of its own,
/// not the pole, only when the surface comes nearer to it than this part
/// of its distance to the pole.
const POLE_NEARER: f64 = 0.5;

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
    /// parts merged with their assembly placements, …).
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
                shown::reasons(why)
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
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Surface {
    Plane(Frame),
    Cylinder(Frame, f64),
    /// Placement, radius at v = 0, semi-angle (radians).
    Cone(Frame, f64, f64),
    Sphere(Frame, f64),
    /// Placement, major radius, minor radius.
    Torus(Frame, f64, f64),
    /// A surface known through its parametrisation only (STEP only).
    Param(Rc<ParamSurface>),
}

/// A surface given by its parametrisation σ(u, v) instead of a closed
/// form: its points come from evaluating it, and the parameters of a point
/// from a nearest-point search. Today that is a B-spline surface; a swept
/// surface would be a further kind.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ParamSurface {
    /// A B-spline surface, rational or not.
    Nurbs(NurbsSurface),
}

/// Where one point of a face boundary sits on a parametric surface.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Placed {
    /// On the surface, at these parameters (inside its range).
    At(DVec2),
    /// At the point a whole side of the surface collapses to — side 0:
    /// u = start, 1: u = end, 2: v = start, 3: v = end — where the
    /// parameter along that side can be anything.
    Pole(usize),
}

/// How far the chord of an arc of `angle` (radians) on a circle of
/// `radius` lies from the arc at its middle, millimetres.
fn sagitta(radius: f64, angle: f64) -> f64 {
    radius * (1.0 - (angle * 0.5).cos())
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
    /// The largest of an analytic surface's origin coordinates and radii,
    /// millimetres (NaN when one is NaN); `None` for a parametric surface,
    /// whose control points the reader has checked already.
    fn size(&self) -> Option<f64> {
        let (f, radii): (&Frame, &[f64]) = match self {
            Surface::Plane(f) => (f, &[]),
            Surface::Cylinder(f, r) | Surface::Cone(f, r, _) | Surface::Sphere(f, r) => {
                (f, std::slice::from_ref(r))
            }
            Surface::Torus(f, big, _) => (f, std::slice::from_ref(big)),
            Surface::Param(_) => return None,
        };
        let mut size = f.o.abs().max_element();
        for r in radii {
            // `max` would drop a NaN; keep it so the caller refuses it.
            size = if r.is_nan() {
                f64::NAN
            } else {
                size.max(r.abs())
            };
        }
        if f.o.is_nan() {
            size = f64::NAN;
        }
        Some(size)
    }

    /// The period of u and of v: the length of one turn round a direction
    /// that closes on itself, `None` for one that does not.
    fn period(&self) -> (Option<f64>, Option<f64>) {
        match self {
            Self::Plane(_) => (None, None),
            Self::Cylinder(..) | Self::Cone(..) | Self::Sphere(..) => (Some(TAU), None),
            Self::Torus(..) => (Some(TAU), Some(TAU)),
            Self::Param(s) => s.period(),
        }
    }

    /// Flat: every triangulation of the face lies on it, so nothing is
    /// refined.
    fn is_flat(&self) -> bool {
        matches!(self, Self::Plane(_))
    }

    /// Longest interior edge allowed in u and in v on an analytic surface
    /// (∞: straight there). A parametric surface has no such step: it is
    /// refined by how far an edge leaves it ([`ParamSurface::split_edge`]).
    fn max_step(&self) -> (f64, f64) {
        match *self {
            Self::Plane(_) | Self::Param(_) => (f64::INFINITY, f64::INFINITY),
            Self::Cylinder(_, r) => (arc_step(r), f64::INFINITY),
            Self::Cone(_, r, _) => (arc_step(r.abs()), f64::INFINITY),
            Self::Sphere(_, r) => (arc_step(r), arc_step(r)),
            Self::Torus(_, big, small) => (arc_step(big + small), arc_step(small)),
        }
    }

    /// Whether the interior edge between the parameters `a` and `b` is
    /// split in two. On an analytic surface: when it is longer in u or in
    /// v than `steps` (this surface's [`Surface::max_step`]). On a
    /// parametric surface: when the surface leaves the straight edge by
    /// more than the chord tolerance.
    ///
    /// On a surface that turns both ways (sphere, torus) an edge within
    /// both steps is split as well when the middle of its chord lies off
    /// the surface by more than [`Surface::off_allowed`]: the step box
    /// alone lets an edge one step long both ways stand off by the two
    /// directions' chord errors together.
    fn split_edge(&self, a: DVec2, b: DVec2, (du, dv): (f64, f64)) -> bool {
        if let Self::Param(s) = self {
            return s.split_edge(a, b);
        }
        let delta = (a - b).abs();
        if !(delta.x <= du * 1.0001 && delta.y <= dv * 1.0001) {
            return true;
        }
        match self.off_allowed() {
            Some(allowed) => {
                let middle = (self.eval(a) + self.eval(b)) * 0.5;
                self.distance(middle)
                    .is_some_and(|off| off > allowed * (1.0 + 1e-9))
            }
            None => false,
        }
    }

    /// For a surface that turns both ways, the radius u turns round where
    /// it is largest, and the radius v turns round: the step of each
    /// direction ([`Surface::max_step`]) is the [`arc_step`] of its
    /// radius. `None` elsewhere.
    fn turn_radii(&self) -> Option<(f64, f64)> {
        match *self {
            Self::Sphere(_, r) => Some((r, r)),
            Self::Torus(_, big, small) => Some((big + small, small)),
            _ => None,
        }
    }

    /// Distance of `p` from a sphere or torus, millimetres (closed form;
    /// `None` for other surfaces).
    fn distance(&self, p: DVec3) -> Option<f64> {
        match *self {
            Self::Sphere(f, r) => Some((f.local(p).length() - r).abs()),
            Self::Torus(f, big, small) => {
                let l = f.local(p);
                Some(((l.x.hypot(l.y) - big).hypot(l.z) - small).abs())
            }
            _ => None,
        }
    }

    /// How far the middle of an edge or of a triangle may lie off a
    /// sphere or torus, millimetres: the chord tolerance — or, where a
    /// direction's step is held at the 2° floor of [`arc_step`] (a radius
    /// past about 330 mm, whose 2° chord already passes the tolerance),
    /// what a lattice of that step leaves (4/3 of the chord's sagitta, see
    /// [`seed_lattice`]), so the floor still holds. `None` elsewhere.
    // ASSUMPTION (STEP faces, package M2-c8): OpenStation's rule. Testing
    // triangle and edge middles against the true surface, and the 4/3
    // (a flat triangle's middle lies off a surface of one curvature in
    // every direction by 4/9 of its three edges' sagittas together: the
    // error of linear interpolation of a quadratic at the centroid), are
    // OpenStation's derivations, not text of a standard; the tests
    // measure the distances.
    fn off_allowed(&self) -> Option<f64> {
        let (ru, rv) = self.turn_radii()?;
        let (su, sv) = self.max_step();
        let floor = |radius: f64, step: f64| {
            if step <= MIN_STEP * (1.0 + 1e-9) {
                sagitta(radius, step) * 4.0 / 3.0
            } else {
                0.0
            }
        };
        Some(CHORD_TOL_MM.max(floor(ru, su)).max(floor(rv, sv)))
    }

    /// Parameters of a point on (or near) the surface; on an analytic
    /// surface u is in (−π, π], on a parametric one inside its range.
    pub(crate) fn uv(&self, p: DVec3) -> DVec2 {
        match *self {
            Self::Plane(f) => {
                let l = f.local(p);
                DVec2::new(l.x, l.y)
            }
            Self::Cylinder(f, _) => {
                let l = f.local(p);
                DVec2::new(l.y.atan2(l.x), l.z)
            }
            Self::Cone(f, r, a) => {
                let l = f.local(p);
                // Beyond the apex the radius term is negative and the
                // point sits at the opposite angle.
                let u = if r + l.z * a.tan() < 0.0 {
                    (-l.y).atan2(-l.x)
                } else {
                    l.y.atan2(l.x)
                };
                DVec2::new(u, l.z)
            }
            Self::Sphere(f, r) => {
                let l = f.local(p);
                DVec2::new(l.y.atan2(l.x), (l.z / r).clamp(-1.0, 1.0).asin())
            }
            Self::Torus(f, big, _) => {
                let l = f.local(p);
                let rho = l.x.hypot(l.y);
                DVec2::new(l.y.atan2(l.x), l.z.atan2(rho - big))
            }
            Self::Param(ref s) => s.invert(p, None).0,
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
            Self::Param(ref s) => s.eval(uv),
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
            Self::Param(ref s) => {
                let d = s.d2(at);
                DVec2::new(d.su.length(), d.sv.length())
            }
        };
        let finite = |x: f64| if x.is_finite() { x } else { 1.0 };
        let (mu, mv) = (finite(m.x), finite(m.y).max(1e-9));
        DVec2::new(mu.max(1e-3 * mv), mv)
    }

    /// The scale of u and v in which [`refine`] judges triangle shapes
    /// (its Delaunay flips), at `at`, a place inside the face.
    ///
    /// Where the surface turns in both directions (sphere, torus), an edge
    /// is split by its length in u and in v against the two steps of
    /// [`Surface::max_step`], so shapes are judged in those steps: a
    /// triangle one step long either way is the shape the splitting
    /// leaves alone. Judged in millimetres instead, the two disagree
    /// wherever one step is many times longer on the surface than the
    /// other — a fillet's tube (r 1.5 mm) against its ring (R 30 mm): the
    /// flips made triangles a few steps tall in v, the splits cut them,
    /// the flips made them again, and the face grew until it hit its
    /// triangle budget. Elsewhere (a step only round one direction, or a
    /// parametric surface's chord test) the millimetre scale of
    /// [`Surface::metric`] is kept.
    fn flip_scale(&self, at: DVec2) -> DVec2 {
        let (du, dv) = self.max_step();
        if du.is_finite() && dv.is_finite() && du > 0.0 && dv > 0.0 {
            DVec2::new(1.0 / du, 1.0 / dv)
        } else {
            self.metric(at)
        }
    }

    /// Unit normal along ∂σ/∂u × ∂σ/∂v. `toward` is a place inside the
    /// face: where a parametric surface has no normal of its own (a pole),
    /// the one next to it on that side is given.
    fn normal(&self, uv: DVec2, toward: DVec2) -> DVec3 {
        let (u, v) = (uv.x, uv.y);
        match *self {
            Self::Plane(f) => f.z,
            Self::Cylinder(f, _) => f.radial(u),
            Self::Cone(f, r, a) => {
                let sign = if r + v * a.tan() < 0.0 { -1.0 } else { 1.0 };
                ((f.radial(u) - f.z * a.tan()) * sign).normalize_or_zero()
            }
            Self::Sphere(f, _) | Self::Torus(f, _, _) => f.radial(u) * v.cos() + f.z * v.sin(),
            Self::Param(ref s) => s.normal(uv, toward),
        }
    }

    /// Where a loop-less boundary collapses (sphere pole, cone apex): its
    /// v value, for a face bounded by one loop around the axis. (A
    /// parametric surface is asked for its poles instead.)
    fn collapse_v(&self, toward: Option<f64>) -> Option<f64> {
        match *self {
            Self::Cone(_, r, a) if a.tan().abs() > 1e-12 => Some(-r / a.tan()),
            Self::Sphere(..) => toward.map(|v| if v >= 0.0 { FRAC_PI_2 } else { -FRAC_PI_2 }),
            _ => None,
        }
    }

    /// The apex of a cone, where every u meets in one point: that point
    /// and its v. (`None` for other surfaces.)
    fn apex(&self) -> Option<(DVec3, f64)> {
        match *self {
            Self::Cone(..) => {
                let v = self.collapse_v(None)?;
                Some((self.eval(DVec2::new(0.0, v)), v))
            }
            _ => None,
        }
    }
}

impl ParamSurface {
    /// The parameter range: its (u, v) start and end.
    fn domain(&self) -> (DVec2, DVec2) {
        let Self::Nurbs(s) = self;
        s.domain()
    }

    /// The period of u and of v: the length of the range of a direction
    /// in which the surface closes on itself, `None` for one in which it
    /// does not. Closure is found from the surface's own data, never from
    /// a file's flag.
    fn period(&self) -> (Option<f64>, Option<f64>) {
        let Self::Nurbs(s) = self;
        let (closed, (lo, hi)) = (s.closed(), s.domain());
        (
            closed.0.then_some(hi.x - lo.x),
            closed.1.then_some(hi.y - lo.y),
        )
    }

    /// The point the whole of one side collapses to, when it does — side
    /// 0: u = start, 1: u = end, 2: v = start, 3: v = end.
    fn pole(&self, side: usize) -> Option<DVec3> {
        let Self::Nurbs(s) = self;
        s.poles().get(side).copied().flatten()
    }

    /// The point at `uv`, which may lie whole turns outside the range of a
    /// closed direction (a face is unrolled across the seam).
    fn eval(&self, uv: DVec2) -> DVec3 {
        let Self::Nurbs(s) = self;
        s.eval(s.place(uv))
    }

    /// The point at `uv` with its first and second partial derivatives.
    fn d2(&self, uv: DVec2) -> D2 {
        let Self::Nurbs(s) = self;
        s.d2(s.place(uv))
    }

    /// The parameters (inside the range) of the point of the surface
    /// nearest to `q`, and that distance; the search starts at `hint`.
    fn invert(&self, q: DVec3, hint: Option<DVec2>) -> (DVec2, f64) {
        let Self::Nurbs(s) = self;
        s.invert(q, hint)
    }

    /// Unit normal along ∂σ/∂u × ∂σ/∂v (ISO 10303-42 4.5.57 `surface`).
    /// Where one of the two derivatives vanishes — a pole — the normal a
    /// millionth of the range away towards `toward` is given, as 4.5.86
    /// `offset_surface` says of its own normal: "N shall be extended by
    /// continuity at singular points". Zero when there is none there
    /// either.
    fn normal(&self, uv: DVec2, toward: DVec2) -> DVec3 {
        let across = |at: &D2| {
            let n = at.su.cross(at.sv);
            (n.length() > 1e-12 * at.su.length() * at.sv.length()).then(|| n.normalize())
        };
        if let Some(n) = across(&self.d2(uv)) {
            return n;
        }
        let (lo, hi) = self.domain();
        let range = hi - lo;
        // The way to `toward` in parts of the range, so u and v count alike.
        let Some(way) = ((toward - uv) / range).try_normalize() else {
            return DVec3::ZERO;
        };
        across(&self.d2(uv + way * range * 1e-6)).unwrap_or(DVec3::ZERO)
    }

    /// Whether the interior edge between the parameters `a` and `b` is
    /// split in two: the surface at a quarter, half or three quarters of
    /// the way stands off the straight edge by more than the chord
    /// tolerance, or the edge reaches across more than two knot spans in
    /// u or in v (three places cannot speak for that many pieces).
    ///
    /// "Stands off" is measured along the surface's normal there. The
    /// surface point at the middle of the edge's parameters also lies a
    /// little to the side of the straight edge, within the surface —
    /// wherever u or v does not run at an even speed — and that is no
    /// error of the mesh: counting it splits edges that already lie
    /// within the tolerance (a hole wall written as a rational spline
    /// came out with 764 triangles instead of 78).
    fn split_edge(&self, a: DVec2, b: DVec2) -> bool {
        let Self::Nurbs(s) = self;
        let (ku, kv) = s.knots();
        let period = self.period();
        if knots_between(ku, a.x, b.x, period.0) > 1 || knots_between(kv, a.y, b.y, period.1) > 1 {
            return true;
        }
        let (pa, pb) = (self.eval(a), self.eval(b));
        let chord = pb - pa;
        let len2 = chord.length_squared();
        [0.25, 0.5, 0.75].iter().any(|&t| {
            let at = self.d2(a + (b - a) * t);
            // From the nearest point of the straight edge to the surface.
            let along = if len2 > 0.0 {
                ((at.p - pa).dot(chord) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let off = at.p - (pa + chord * along);
            // Where the surface has no normal (a pole), the whole of it.
            let stands_off = at
                .su
                .cross(at.sv)
                .try_normalize()
                .map_or(off.length(), |n| off.dot(n).abs());
            stands_off > CHORD_TOL_MM
        })
    }

    /// Where each point of a face boundary sits on the surface: at a pole,
    /// or at the parameters a nearest-point search finds (started where
    /// the point before it was found, and once more from scratch when that
    /// ends farther away than `tol`).
    ///
    /// A point within `tol` of a pole stands for the pole — a file writes
    /// the vertex at a tip only as exactly as it says it does, and a
    /// boundary that passes a pole needs the collapsed side
    /// ([`ParamSurface::unwrap_loop`]) — unless the surface itself tells
    /// the two apart ([`told_from_pole`]): a small rim round a tip lies on
    /// the surface, not at the tip, however coarse the file's tolerance.
    ///
    /// # Errors
    /// When a point lies farther than `tol` from the surface: the reason,
    /// for the point farthest off.
    fn place_loop(&self, pts: &[LoopPoint], tol: f64) -> Result<Vec<Placed>, String> {
        let poles: Vec<(usize, DVec3)> = (0..4)
            .filter_map(|side| self.pole(side).map(|at| (side, at)))
            .collect();
        let mut out = Vec::with_capacity(pts.len());
        let mut hint = None;
        // The point farthest off: where the search ended, and how far.
        let mut worst: Option<(DVec3, DVec2, f64)> = None;
        // A distance that is not a number is off as well.
        let off = |dist: f64| dist.is_nan() || dist > tol;
        for p in pts {
            // The nearest pole within the tolerance, and how far it is.
            let pole = poles
                .iter()
                .map(|&(side, at)| (side, at.distance(p.p)))
                .filter(|&(_, dist)| dist <= tol)
                .min_by(|a, b| a.1.total_cmp(&b.1));
            // So near that no place of the surface could be told from it:
            // no search is needed.
            if let Some((side, _)) = pole.filter(|&(_, dist)| !told_from_pole(0.0, dist, tol)) {
                out.push(Placed::Pole(side));
                hint = None;
                continue;
            }
            let mut found = self.invert(p.p, hint);
            if hint.is_some() {
                if off(found.1) {
                    found = self.invert(p.p, None);
                } else if pole.is_some() {
                    // Next to a pole the distance decides what the point
                    // stands for: the nearer end of both searches counts.
                    let again = self.invert(p.p, None);
                    if again.1 < found.1 {
                        found = again;
                    }
                }
            }
            if let Some((side, to_pole)) = pole
                && !told_from_pole(found.1, to_pole, tol)
            {
                out.push(Placed::Pole(side));
                hint = None;
                continue;
            }
            if off(found.1) {
                if worst.is_none_or(|w| found.1.is_nan() || found.1 > w.2) {
                    worst = Some((p.p, found.0, found.1));
                }
                hint = None;
                continue;
            }
            hint = Some(found.0);
            out.push(Placed::At(found.0));
        }
        match worst {
            Some((q, uv, dist)) => Err(self.off_surface(q, uv, dist)),
            None => Ok(out),
        }
    }

    /// Why a boundary point `q` is refused, when the search for it ended
    /// at `uv`, `dist` away: the point lies off the surface (the search
    /// found its nearest point), or the search did not get there.
    fn off_surface(&self, q: DVec3, uv: DVec2, dist: f64) -> String {
        if self.is_nearest(q, uv) {
            format!("its boundary lies {dist:.3} mm off its surface")
        } else {
            format!(
                "a boundary point could not be placed on the spline surface ({dist:.3} mm away)"
            )
        }
    }

    /// Whether the surface point at `uv` is (locally) the one nearest to
    /// `q`: seen from it, `q` stands straight off the surface — within a
    /// millionth of a millimetre and of the distance, sideways — or the
    /// surface ends there and `q` lies beyond its edge.
    fn is_nearest(&self, q: DVec3, uv: DVec2) -> bool {
        let at = self.d2(uv);
        let r = q - at.p;
        let (lo, hi) = self.domain();
        let period = self.period();
        let slack = 1e-6 * (1.0 + r.length());
        // `along`: the derivative in one parameter; `x`: that parameter.
        let square = |along: DVec3, x: f64, lo: f64, hi: f64, closed: bool| {
            // How fast a step forward in the parameter comes closer to q.
            let gain = along.dot(r);
            gain.abs() <= slack * along.length()
                || (!closed && ((x <= lo && gain < 0.0) || (x >= hi && gain > 0.0)))
        };
        square(at.su, uv.x, lo.x, hi.x, period.0.is_some())
            && square(at.sv, uv.y, lo.y, hi.y, period.1.is_some())
    }

    /// A face boundary in the parameter plane: every point placed on the
    /// surface ([`ParamSurface::place_loop`]) and unrolled across the seam
    /// of a closed direction.
    ///
    /// At a pole a whole side of the parameter range is one point, so a
    /// boundary point there stands for a stretch of that side — from
    /// where the boundary arrives to where it leaves — and the collapsed
    /// side becomes a real side of the polygon: the point gets an entry at
    /// each end of the stretch and more between them
    /// ([`ParamSurface::pole_entries`]). (Several points in a row at one
    /// pole share the stretch.)
    ///
    /// # Errors
    /// The reason when a point lies off the surface, the whole loop lies
    /// in a pole, or two different poles follow each other.
    fn unwrap_loop(&self, pts: &[LoopPoint], sense: f64, tol: f64) -> Result<UvLoop, String> {
        /// A stretch of a collapsed side: from and to which unrolled
        /// point, on which side, standing for which loop points.
        struct Stretch {
            /// Where in the entries it belongs.
            at: usize,
            from: DVec2,
            to: DVec2,
            side: usize,
            run: Vec<usize>,
        }
        let placed = self.place_loop(pts, tol)?;
        let n = placed.len();
        let period = self.period();
        // A pole needs the points either side of it: start at one that is
        // on the surface proper.
        let Some(start) = placed.iter().position(|p| matches!(p, Placed::At(_))) else {
            return Err("a boundary loop lies in one point of its surface".to_owned());
        };
        // The points on the surface proper, unrolled, each with its loop
        // point; the stretches at poles are filled in afterwards.
        let mut proper: Vec<(DVec2, usize)> = Vec::with_capacity(n);
        let mut stretches: Vec<Stretch> = Vec::new();
        // The last point on the surface proper: as found, and unrolled.
        let mut last: Option<(DVec2, DVec2)> = None;
        // The points at a pole since then, and the pole's side.
        let mut run: Vec<usize> = Vec::new();
        let mut run_side = 0;
        // How far the loop's end lies from its start once it is closed.
        let mut close = DVec2::ZERO;
        // Once round, and on to the first point again, which closes it.
        for i in 0..=n {
            let k = (start + i) % n;
            let found = match placed[k] {
                Placed::Pole(side) => {
                    if !run.is_empty() && side != run_side {
                        return Err(
                            "two poles of its surface follow each other on its boundary".to_owned()
                        );
                    }
                    run_side = side;
                    run.push(k);
                    continue;
                }
                Placed::At(found) => found,
            };
            let at = match last {
                None => found,
                Some((prev_found, prev)) => {
                    let mut at = prev + unrolled_step(prev_found, found, period);
                    if !run.is_empty() {
                        at = self.after_pole(prev, at, run_side, sense);
                        stretches.push(Stretch {
                            at: proper.len(),
                            from: prev,
                            to: at,
                            side: run_side,
                            run: std::mem::take(&mut run),
                        });
                    }
                    at
                }
            };
            if i == n {
                close = at - proper.first().map_or(at, |first| first.0);
            } else {
                proper.push((at, k));
            }
            last = Some((found, at));
        }
        let mut uv = Vec::with_capacity(proper.len() + 2 * stretches.len());
        let mut point_of = Vec::with_capacity(uv.capacity());
        let mut stretches = stretches.iter().peekable();
        for i in 0..=proper.len() {
            while let Some(s) = stretches.next_if(|s| s.at == i) {
                for (entry, point) in self.pole_entries(s.from, s.to, s.side, &s.run, &proper) {
                    uv.push(entry);
                    point_of.push(point);
                }
            }
            if let Some(&(at, point)) = proper.get(i) {
                uv.push(at);
                point_of.push(point);
            }
        }
        Ok(UvLoop {
            uv,
            point_of,
            turns: (turns_of(close.x, period.0), turns_of(close.y, period.1)),
        })
    }

    /// Where a boundary goes on after a pole on `side`: `prev` is the
    /// unrolled point before the pole and `next` the point after it,
    /// unrolled as if no pole lay between. Along the collapsed side the
    /// parameter is free, and round a closed direction it is known only up
    /// to whole turns; which way the boundary passes the pole is decided
    /// by the face lying to the left of its boundary seen from its front
    /// (ISO 10303-42 5.5.19 `face`: "the cross product n × t points toward
    /// the interior of the face, where t is the tangent to a bounding
    /// loop"). In the parameter plane a face whose normal is the surface's
    /// (`sense` > 0) therefore passes its range's sides counter-clockwise
    /// — along v = start with u growing, along u = end with v growing,
    /// along v = end with u falling, along u = start with v falling — and
    /// a face of the opposite sense the other way.
    ///
    /// A boundary that leaves the pole where it arrived has gone once
    /// round it (the pole lies inside the face, on its seam), so the same
    /// place counts as a whole turn.
    ///
    /// ASSUMPTION (STEP splines, derived from Fact 10 of
    /// docs/plan/m2-step.md): the standard's sentence above is quoted; the
    /// rule for passing a pole is OpenStation's own derivation from it,
    /// not a sentence of ISO 10303-42, and so is "the same place is a
    /// whole turn" with its limit of a millionth of the period.
    fn after_pole(&self, prev: DVec2, next: DVec2, side: usize, sense: f64) -> DVec2 {
        let period = self.period();
        // The period along the side, and the way a face of the surface's
        // own sense passes it.
        let (period, ccw) = match side {
            0 => (period.1, -1.0),
            1 => (period.1, 1.0),
            2 => (period.0, 1.0),
            _ => (period.0, -1.0),
        };
        let Some(period) = period else {
            return next;
        };
        let way = if sense < 0.0 { -ccw } else { ccw };
        let (from, to) = if side < 2 {
            (prev.y, next.y)
        } else {
            (prev.x, next.x)
        };
        let mut ahead = ((to - from) * way).rem_euclid(period);
        if ahead <= 1e-6 * period {
            ahead = period;
        }
        let to = from + way * ahead;
        if side < 2 {
            DVec2::new(next.x, to)
        } else {
            DVec2::new(to, next.y)
        }
    }

    /// The entries of the points `run` that lie at the pole on `side`,
    /// between the unrolled points `prev` and `next` either side of them:
    /// each a place on the collapsed side and the loop point it stands
    /// for. The stretch runs from `prev`'s parameter along the side to
    /// `next`'s, with an entry at each end and one above (or beside)
    /// every other point of the loop (`proper`) that lies between them:
    /// the triangles that meet at the pole then each run straight to it,
    /// as a fan, instead of slanting across the surface.
    fn pole_entries(
        &self,
        prev: DVec2,
        next: DVec2,
        side: usize,
        run: &[usize],
        proper: &[(DVec2, usize)],
    ) -> Vec<(DVec2, usize)> {
        let (lo, hi) = self.domain();
        // The parameter along the side, and a place on it.
        let along = |uv: DVec2| if side < 2 { uv.y } else { uv.x };
        let place = |x: f64| match side {
            0 => DVec2::new(lo.x, x),
            1 => DVec2::new(hi.x, x),
            2 => DVec2::new(x, lo.y),
            _ => DVec2::new(x, hi.y),
        };
        stretch(
            along(prev),
            along(next),
            proper.iter().map(|&(uv, _)| along(uv)),
            run,
        )
        .into_iter()
        .map(|(x, point)| (place(x), point))
        .collect()
    }

    /// A place inside the triangle with these corners (parameters), to
    /// take the surface's normal at: the mean of the corners — where a
    /// corner at a pole, which has no parameter of its own along the
    /// collapsed side, takes that of the other corners.
    fn middle(&self, corners: [DVec2; 3]) -> DVec2 {
        let (lo, hi) = self.domain();
        // Whether a corner sits on a collapsed side that runs in v, in u.
        let at_pole = |uv: DVec2| {
            (
                (uv.x == lo.x && self.pole(0).is_some())
                    || (uv.x == hi.x && self.pole(1).is_some()),
                (uv.y == lo.y && self.pole(2).is_some())
                    || (uv.y == hi.y && self.pole(3).is_some()),
            )
        };
        let proper: Vec<DVec2> = corners
            .iter()
            .copied()
            .filter(|&uv| at_pole(uv) == (false, false))
            .collect();
        let mean = |points: &[DVec2]| {
            #[allow(clippy::cast_precision_loss)]
            let count = points.len().max(1) as f64;
            points.iter().copied().sum::<DVec2>() / count
        };
        if proper.is_empty() {
            return mean(&corners);
        }
        let others = mean(&proper);
        mean(&corners.map(|uv| {
            let (free_v, free_u) = at_pole(uv);
            DVec2::new(
                if free_u { others.x } else { uv.x },
                if free_v { others.y } else { uv.y },
            )
        }))
    }

    /// The other side of a face bounded by one loop round u: the row of
    /// places along the pole the face closes at, running back under the
    /// opened loop `first` point for point, all of them the pole itself.
    ///
    /// Which pole: the one a vertex loop marks (`vertex`), else the one to
    /// the left of the loop seen from the face's front — round u forwards
    /// (`turns` > 0) on a face of the surface's own sense that is the side
    /// v = end (ISO 10303-42 5.5.19 `face`, as in
    /// [`ParamSurface::after_pole`]).
    ///
    /// ASSUMPTION (STEP splines, derived from Fact 10 of
    /// docs/plan/m2-step.md): which side that is in the parameter plane is
    /// OpenStation's own derivation from the standard's sentence, not a
    /// sentence of it.
    ///
    /// # Errors
    /// When that side is no pole.
    fn pole_row(
        &self,
        first: &[(DVec2, Option<DVec3>)],
        turns: i64,
        sense: f64,
        vertex: Option<DVec3>,
        tol: f64,
    ) -> Result<Vec<(DVec2, Option<DVec3>)>, String> {
        const NO_POLE: &str = "a face bounded by one loop around a closed spline surface that \
                               does not close at a pole";
        let (lo, hi) = self.domain();
        let side = match vertex {
            Some(p) => (2..4)
                .find(|&side| self.pole(side).is_some_and(|at| at.distance(p) <= tol))
                .ok_or(NO_POLE)?,
            None => {
                #[allow(clippy::cast_precision_loss)]
                let left = turns as f64 * sense;
                if left > 0.0 { 3 } else { 2 }
            }
        };
        let pole = self.pole(side).ok_or(NO_POLE)?;
        let v = if side == 3 { hi.y } else { lo.y };
        // The vertex itself where the file gives one: the faces that meet
        // at it share that point.
        let apex = vertex.unwrap_or(pole);
        Ok(first
            .iter()
            .rev()
            .map(|&(uv, _)| (DVec2::new(uv.x, v), Some(apex)))
            .collect())
    }
}

/// Whether a boundary point that lies `to_pole` from a pole of its surface
/// (within the tolerance `tol`) and `to_surface` from the surface's
/// nearest place is that place and not the pole: the surface is clearly
/// nearer to it than the pole — less than [`POLE_NEARER`] times as far,
/// and nearer by more than [`ON_SPLINE_TOL_MM`] (by more than `tol` when
/// that is less). Millimetres.
///
/// ASSUMPTION (STEP splines, OpenStation's rule and numbers, not from a
/// standard): "a point equal (U4) to a pole" in docs/plan/m2-step.md
/// leaves open how near "equal" is. Both mistakes exist. Taken for a
/// place beside the pole, a tip vertex written a few micrometres off
/// loses the collapsed side from its boundary, and the face comes out
/// torn, with nothing said. Taken for the pole, a boundary point next to
/// it moves by less than the tolerance — or its whole loop is one point,
/// and the face is left out and named. So in doubt a point is the pole:
/// only what the surface clearly has a nearer place for is not. A
/// distance that is not a number tells nothing apart.
fn told_from_pole(to_surface: f64, to_pole: f64, tol: f64) -> bool {
    to_surface < POLE_NEARER * to_pole && to_surface + ON_SPLINE_TOL_MM.min(tol) < to_pole
}

/// The places along a collapsed side (a pole, an apex) that the points
/// `run` at it stand for, from the parameter `from` where the boundary
/// arrives to `to` where it leaves: an entry at each end and one beside
/// every parameter of `others` (the boundary's other points) that lies
/// between them, so the triangles meeting there run straight to it as a
/// fan; each place with the point of the run it belongs to (the run's
/// points share them in order, each at least one).
fn stretch(
    from: f64,
    to: f64,
    others: impl Iterator<Item = f64>,
    run: &[usize],
) -> Vec<(f64, usize)> {
    let (least, most) = (from.min(to), from.max(to));
    // Entries closer together than this are one.
    // ASSUMPTION (STEP splines): OpenStation's number, not a value
    // from a standard — a stretch has at most as many entries as an
    // edge has points.
    #[allow(clippy::cast_precision_loss)]
    let gap = (most - least) / MAX_EDGE_POINTS as f64;
    let mut between: Vec<f64> = others
        .filter(|x| *x > least + gap && *x < most - gap)
        .collect();
    between.sort_by(f64::total_cmp);
    between.dedup_by(|x, kept| *x - *kept < gap);
    if to < from {
        between.reverse();
    }
    let mut places: Vec<f64> = std::iter::once(from)
        .chain(between)
        .chain(std::iter::once(to))
        .collect();
    // Every point of the run needs an entry of its own.
    let points = run.len();
    if places.len() < points {
        #[allow(clippy::cast_precision_loss)]
        let even = |j: usize| from + (to - from) * (j as f64 / (points - 1) as f64);
        places = (0..points).map(even).collect();
    }
    // The run's points share the entries in order.
    let entries = places.len();
    places
        .iter()
        .enumerate()
        .filter_map(|(j, &x)| Some((x, *run.get(j * points / entries)?)))
        .collect()
}

/// The step from one found parameter pair to the next, taken the short
/// way round each closed direction.
fn unrolled_step(from: DVec2, to: DVec2, period: (Option<f64>, Option<f64>)) -> DVec2 {
    let d = to - from;
    DVec2::new(
        period.0.map_or(d.x, |p| wrap(d.x, p)),
        period.1.map_or(d.y, |p| wrap(d.y, p)),
    )
}

/// Whole turns round a direction of `period`, when a loop's end lies
/// `close` from its start once the loop is closed.
fn turns_of(close: f64, period: Option<f64>) -> i64 {
    #[allow(clippy::cast_possible_truncation)]
    period.map_or(0, |p| (close / p).round() as i64)
}

/// How many knots lie strictly between the parameters `a` and `b`. Round a
/// direction that closes (`period`) the knots come again every turn, and
/// the place where the range starts and ends is one of them.
fn knots_between(k: &Knots, a: f64, b: f64, period: Option<f64>) -> usize {
    let (from, to) = (a.min(b), a.max(b));
    match period {
        None => k.interior_knots().filter(|x| *x > from && *x < to).count(),
        Some(p) => {
            let (lo, _) = k.domain();
            // How many of the copies x + n·p of the knot x lie between.
            let copies = |x: f64| {
                let first = ((from - x) / p).floor() + 1.0;
                let last = ((to - x) / p).ceil() - 1.0;
                // A NaN becomes no copy at all.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let n = (last - first + 1.0).clamp(0.0, 1e6) as usize;
                n
            };
            std::iter::once(lo)
                .chain(k.interior_knots())
                .map(copies)
                .sum()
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
    /// How far a boundary point may lie from its B-spline surface, or a
    /// vertex from its B-spline curve or polyline: millimetres
    /// ([`boundary_tolerance`]).
    tol: f64,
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
            [x, y, z] => {
                let p = DVec3::new(*x, *y, *z) * self.mm;
                let far = p.abs().max_element();
                if far <= MAX_COORD_MM {
                    Ok(p)
                } else {
                    Err(format!(
                        "#{id} lies {far:e} mm from the origin, beyond the {MAX_COORD_MM:e} mm \
                         OpenStation reads"
                    ))
                }
            }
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
    /// instance, by the records it holds, and the sign it gives its
    /// faces' sense: 1, or −1 for a B-spline surface that is kept with u
    /// and v exchanged (see [`Reader::spline_surface`]).
    fn surface(&self, id: u64) -> Result<(Surface, f64), String> {
        let r = match self.inst(id)? {
            Instance::Simple(r) => r,
            complex @ Instance::Complex(_) => {
                // Every rational B-spline surface is a complex instance.
                if self.is_a(id, "B_SPLINE_SURFACE") {
                    return self.spline_surface(id);
                }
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
        let surface = match r.name.as_str() {
            "PLANE" => Surface::Plane(frame()?),
            "CYLINDRICAL_SURFACE" => Surface::Cylinder(frame()?, len(2, "radius")?),
            "CONICAL_SURFACE" => {
                let semi = num(r, 3).ok_or("cone without a semi_angle")? * self.rad;
                if !(semi.abs() > 1e-9 && semi.abs() < FRAC_PI_2) {
                    return Err(format!("cone #{id} has semi-angle {semi} rad"));
                }
                Surface::Cone(frame()?, len(2, "radius")?, semi)
            }
            "SPHERICAL_SURFACE" => Surface::Sphere(frame()?, len(2, "radius")?),
            "TOROIDAL_SURFACE" => {
                let (big, small) = (len(2, "major_radius")?, len(3, "minor_radius")?);
                if !(small > 0.0 && big > small) {
                    return Err(format!(
                        "torus #{id} is not a ring torus (major {big}, minor {small})"
                    ));
                }
                Surface::Torus(frame()?, big, small)
            }
            // The two names without knots of their own are sent here too,
            // so the reason says what the instance lacks.
            "B_SPLINE_SURFACE_WITH_KNOTS"
            | "UNIFORM_SURFACE"
            | "QUASI_UNIFORM_SURFACE"
            | "BEZIER_SURFACE"
            | "B_SPLINE_SURFACE"
            | "RATIONAL_B_SPLINE_SURFACE" => return self.spline_surface(id),
            other => return Err(format!("surface {other} is not supported")),
        };
        Ok((surface, 1.0))
    }

    /// The B-spline surface `#id`, ready to tessellate, and the sign it
    /// gives its faces' sense. The tessellator unrolls a face round u, so
    /// a surface that closes on itself in v only is kept with u and v
    /// exchanged; that turns its normal ∂u × ∂v over, and the sign is −1.
    /// Whether a direction closes is found from the surface's data, never
    /// from the file's `u_closed` / `v_closed` flags ("for information
    /// only", ISO 10303-42 4.5.72).
    fn spline_surface(&self, id: u64) -> Result<(Surface, f64), String> {
        let surface = self.bspline_surface_data(id)?.nurbs(id)?;
        let (surface, sign) = match surface.closed() {
            (false, true) => (surface.transposed(), -1.0),
            _ => (surface, 1.0),
        };
        Ok((Surface::Param(Rc::new(ParamSurface::Nurbs(surface))), sign))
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
        let points = sample_edge(&curve, s, e, sense, closed, self.tol, &mut self.circles)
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
        let (surface, kept) = self.surface(reference(&r, 2).ok_or("face without a surface")?)?;
        // same_sense false: the face's normal opposes the surface normal
        // (ISO 10303-42 5.5.20 face_surface: the "flag indicates whether
        // the sense of the surface normal agrees with (TRUE), or opposes
        // (FALSE), the sense of the topological normal to the face").
        // `kept` is −1 for a surface kept with u and v exchanged.
        let sense = if boolean(&r, 3).unwrap_or(true) {
            kept
        } else {
            -kept
        };
        let loops = self.loops(list(&r, 1))?;
        tessellate(&surface, sense, &loops, self.tol)
    }
}

/// Why an edge cannot be drawn on its B-spline curve or polyline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum EdgeFault {
    /// Its end lies before its start along a curve that does not close.
    Against,
    /// Both its ends lie at one place of a curve that does not close.
    OnePlace,
    /// It is closed (one vertex at both ends), but the ends of its curve
    /// are this far apart, millimetres: farther than the tolerance.
    Open(f64),
    /// One of its vertices lies this far from the curve, millimetres:
    /// farther than the tolerance.
    Off(f64),
}

impl EdgeFault {
    /// The reason in words that follow the edge's name; `curve` names the
    /// curve ("its curve #7").
    fn describe(self, curve: &str) -> String {
        match self {
            Self::Against => format!("runs against {curve}"),
            Self::OnePlace => format!("has both its ends at one place on {curve}"),
            Self::Open(gap) => {
                format!("is closed, but the ends of {curve} are {gap:.3} mm apart")
            }
            Self::Off(dist) => format!("has a vertex {dist:.3} mm off {curve}"),
        }
    }
}

/// The greater of two distances, a NaN before any number: a distance that
/// could not be computed is not within any tolerance.
fn farther(a: f64, b: f64) -> f64 {
    if a.is_nan() || a >= b { a } else { b }
}

/// An edge from its start `s` to its end `e` along `curve` (`sense`: the
/// edge runs with the curve's parameter), sampled for display; the ends
/// are the exact vertices. A circle's angle covered is added to its
/// feature in `circles`; a B-spline curve or a polyline never gives a
/// circle.
///
/// `tol` (millimetres) is used for a B-spline curve or a polyline only:
/// how far a vertex may lie from it, and how far apart its two ends may
/// be for it to count as a curve that closes.
///
/// # Errors
/// What is wrong with the edge, worded to follow its name ("runs against
/// its curve #7"): only a B-spline curve or a polyline can refuse an edge
/// ([`EdgeFault`]).
pub(crate) fn sample_edge(
    curve: &Curve,
    s: DVec3,
    e: DVec3,
    sense: bool,
    closed: bool,
    tol: f64,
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
        Curve::BSpline { c, id, .. } => sample_spline(c, s, e, sense, closed, tol)
            .map_err(|why| why.describe(&format!("its curve #{id}"))),
        Curve::Polyline(points) => sample_polyline(points, s, e, sense, closed, tol)
            .map_err(|why| why.describe("its curve")),
    }
}

/// Where an edge runs on a curve that is given by its parameter: the
/// parameters of its start and of its end, the end greater when the edge
/// runs with the curve (`sense`) and smaller when it runs against it. On a
/// curve that closes the end may lie one turn outside the range `(lo,
/// hi)`: the edge then crosses the place where the curve starts and ends.
///
/// `ts` and `te` are the parameters of the start and end vertices. A
/// closed edge (one vertex at both ends) runs once round its curve, from
/// its vertex to it again; the caller has made sure that curve closes.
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
) -> Result<(f64, f64), EdgeFault> {
    let turn = if sense { hi - lo } else { lo - hi };
    if edge_closed {
        return Ok((ts, ts + turn));
    }
    // How far the end lies ahead of the start, along the edge.
    let ahead = if sense { te - ts } else { ts - te };
    if ahead > 0.0 {
        Ok((ts, te))
    } else if curve_closed {
        // Behind the start (or at it): reached by going round.
        Ok((ts, te + turn))
    } else if ahead < 0.0 {
        Err(EdgeFault::Against)
    } else {
        Err(EdgeFault::OnePlace)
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
/// on the curve by point inversion and must lie within `tol` of it; the
/// stretch between them is cut at every knot (and where a closed curve
/// starts and ends), each piece into as many parts as the degree, and each
/// part halved until the curve stays within the chord tolerance of its
/// chord.
///
/// The curve closes when its two ends meet within `tol` — a real
/// exporter's closed curve misses itself by a little. An edge on it may
/// then cross the place where it starts and ends, and a closed edge runs
/// from its vertex round to it again, wherever on the curve the vertex is.
fn sample_spline(
    c: &NurbsCurve,
    s: DVec3,
    e: DVec3,
    sense: bool,
    closed: bool,
    tol: f64,
) -> Result<Vec<DVec3>, EdgeFault> {
    let (lo, hi) = c.domain();
    let period = hi - lo;
    let gap = c.eval(lo).distance(c.eval(hi));
    let wraps = c.closed() || gap <= tol;
    if closed && !wraps {
        return Err(EdgeFault::Open(gap));
    }
    let (ts, off_s) = c.invert(s, None);
    let (te, off_e) = if closed {
        (ts, off_s)
    } else {
        c.invert(e, None)
    };
    let off = farther(off_s, off_e);
    if off.is_nan() || off > tol {
        return Err(EdgeFault::Off(off));
    }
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

/// The parameter of the point of a polyline nearest to `q` — the number
/// of the piece (from 0) plus how far along it (ISO 10303-42 4.5.33) — and
/// that distance.
fn polyline_parameter(points: &[DVec3], q: DVec3) -> (f64, f64) {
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
    (best.0, best.1.sqrt())
}

/// An edge on a polyline, from `s` to `e`: the vertices, which must lie
/// within `tol` of it, and between them the polyline's own points in the
/// order the edge passes them. The polyline closes when its last point is
/// its first: within the tolerance that makes an edge's two vertices one,
/// or within `tol`.
fn sample_polyline(
    points: &[DVec3],
    s: DVec3,
    e: DVec3,
    sense: bool,
    closed: bool,
    tol: f64,
) -> Result<Vec<DVec3>, EdgeFault> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return Ok(vec![s, e]);
    };
    let pieces = points.len() - 1;
    if pieces == 0 {
        return Ok(vec![s, e]);
    }
    #[allow(clippy::cast_precision_loss)]
    let range = (0.0, pieces as f64);
    let gap = first.distance(*last);
    let wraps = gap <= (1e-9 * (1.0 + first.length())).max(tol);
    if closed && !wraps {
        return Err(EdgeFault::Open(gap));
    }
    let (ts, off_s) = polyline_parameter(points, s);
    let (te, off_e) = if closed {
        (ts, off_s)
    } else {
        polyline_parameter(points, e)
    };
    let off = farther(off_s, off_e);
    if off.is_nan() || off > tol {
        return Err(EdgeFault::Off(off));
    }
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

/// `d` brought to within half a `period` either side of zero.
fn wrap(d: f64, period: f64) -> f64 {
    d - period * (d / period).round()
}

/// A loop in parameter space: unwrapped (u, v) per point and the number
/// of turns it makes around each periodic direction.
struct UvLoop {
    uv: Vec<DVec2>,
    /// For each entry of `uv`, the point of the loop it stands for: every
    /// point once, in order — except at a pole of a parametric surface or
    /// the apex of a cone ([`through_apex`]), where a point has two or more
    /// entries and the first entry need not be the loop's first point.
    point_of: Vec<usize>,
    turns: (i64, i64),
}

/// A face boundary in its surface's parameter plane. `sense` and `tol`
/// (millimetres) matter on a parametric surface only: the face's sense
/// decides how its boundary passes a pole, and a boundary point may lie
/// no farther than `tol` from the surface.
///
/// # Errors
/// On a parametric surface: why the boundary cannot be placed on it. An
/// analytic surface never refuses.
fn unwrap_loop(
    surface: &Surface,
    pts: &[LoopPoint],
    sense: f64,
    tol: f64,
) -> Result<UvLoop, String> {
    if let Surface::Param(s) = surface {
        return s.unwrap_loop(pts, sense, tol);
    }
    if let Some(l) = through_apex(surface, pts, tol) {
        return Ok(l);
    }
    let (pu, pv) = surface.period();
    let raw: Vec<DVec2> = pts.iter().map(|p| surface.uv(p.p)).collect();
    let mut uv: Vec<DVec2> = Vec::with_capacity(raw.len());
    for (k, &r) in raw.iter().enumerate() {
        match uv.last().copied() {
            None => uv.push(r),
            Some(prev) => uv.push(prev + unrolled_step(raw[k - 1], r, (pu, pv))),
        }
    }
    let turns = match (raw.first(), raw.last(), uv.first(), uv.last()) {
        (Some(r0), Some(rn), Some(u0), Some(un)) if raw.len() > 1 => {
            let close_u = un.x + pu.map_or(0.0, |p| wrap(r0.x - rn.x, p)) - u0.x;
            let close_v = un.y + pv.map_or(0.0, |p| wrap(r0.y - rn.y, p)) - u0.y;
            (turns_of(close_u, pu), turns_of(close_v, pv))
        }
        _ => (0, 0),
    };
    Ok(UvLoop {
        uv,
        point_of: (0..pts.len()).collect(),
        turns,
    })
}

/// A loop on an analytic cone that passes through the apex as a vertex
/// (half cones meeting along lines to the tip, a seam line up to it), in
/// the parameter plane; `None` when the loop does not, or passes it more
/// than once, or has fewer than two other points.
///
/// At the apex every u is the same point, so its u says nothing and the
/// boundary may arrive at one u and leave at another. The other points
/// are unrolled in order from the one after the apex, and the apex
/// becomes a stretch of v = apex from where the boundary arrives to where
/// it leaves ([`stretch`]): the polygon closes there with no turn round
/// the axis, and a whole round is the band from the seam's one copy to the
/// other. (Without it the apex sat at whatever u the rounding gave, the
/// polygon crossed itself, and its triangles overlapped.)
///
/// A point counts as the apex when it lies within `tol` (millimetres) of
/// it.
// ASSUMPTION (STEP cones, package M2-c7): "no turn through the apex" and
// the `tol` test are OpenStation's own reading of a boundary through a
// cone's tip, not a sentence of ISO 10303-42; they are checked by the
// synthetic half cones and by the NIST ctc_05 part.
fn through_apex(surface: &Surface, pts: &[LoopPoint], tol: f64) -> Option<UvLoop> {
    let (apex, v_apex) = surface.apex()?;
    let n = pts.len();
    let at: Vec<bool> = pts.iter().map(|p| p.p.distance(apex) <= tol).collect();
    // The first point after the apex: exactly one run of points at it.
    let mut after = (0..n).filter(|&k| !at[k] && at[(k + n - 1) % n]);
    let first = after.next()?;
    if after.next().is_some() {
        return None;
    }
    let period = surface.period();
    let mut uv: Vec<DVec2> = Vec::with_capacity(n + 2);
    let mut point_of = Vec::with_capacity(n + 2);
    let mut run = Vec::new();
    let mut prev: Option<(DVec2, DVec2)> = None;
    for j in 0..n {
        let k = (first + j) % n;
        if at[k] {
            run.push(k);
            continue;
        }
        let raw = surface.uv(pts[k].p);
        let here = prev.map_or(raw, |(found, at)| at + unrolled_step(found, raw, period));
        uv.push(here);
        point_of.push(k);
        prev = Some((raw, here));
    }
    if uv.len() < 2 {
        return None;
    }
    let (from, to) = (uv.last()?.x, uv.first()?.x);
    let others: Vec<f64> = uv.iter().map(|p| p.x).collect();
    for (u, point) in stretch(from, to, others.into_iter(), &run) {
        uv.push(DVec2::new(u, v_apex));
        point_of.push(point);
    }
    Some(UvLoop {
        uv,
        point_of,
        turns: (0, 0),
    })
}

/// Where each of a loop's `points` points sits in the face's vertex list:
/// the first of its entries in `ring`, the ring made from `l`.
fn first_entries(l: &UvLoop, ring: &[usize], points: usize) -> Vec<usize> {
    let mut first = vec![usize::MAX; points];
    for (&point, &at) in l.point_of.iter().zip(ring).rev() {
        if let Some(slot) = first.get_mut(point) {
            *slot = at;
        }
    }
    first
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

/// Open a loop that turns around u at its entry `k`: every entry once,
/// from entry `k` round to entry `k` again one period on (same 3D point,
/// u shifted by `period`·turns). Cutting at existing points adds no
/// boundary vertex, so the neighbouring faces still match exactly.
fn open_from(
    uv: &[DVec2],
    xyz: &[DVec3],
    turns: i64,
    k: usize,
    period: f64,
) -> Option<Vec<(DVec2, Option<DVec3>)>> {
    let n = uv.len();
    #[allow(clippy::cast_precision_loss)]
    let shift = DVec2::new(period * turns as f64, 0.0);
    (0..=n)
        .map(|j| {
            let idx = (k + j) % n;
            let p = if k + j >= n { uv[idx] + shift } else { uv[idx] };
            Some((p, Some(*xyz.get(idx)?)))
        })
        .collect()
}

/// The ring of a face unrolled along a cut line: the `first` polyline, the
/// cut line from its end to the start of `second`, `second`, and the cut
/// line's other copy from the end of `second` back to the start of
/// `first`.
///
/// The cut line is no edge of the part, so nothing samples it, and the
/// ring's two copies of it are boundary edges, which refinement never
/// splits. Left as one segment each, a cut line longer than the surface's
/// step made the triangles beside it split again on every pass: an edge
/// from either end of the cut to a third point is long whatever that
/// point. So the cut line is given points of its own, as many as the
/// surface asks of an edge ([`cut_line`]). Each point is evaluated once
/// and both copies carry that one 3D point, so the copies still match
/// vertex for vertex (the face's mesh stays closed along its cut).
fn with_cut_lines(
    surface: &Surface,
    first: &[(DVec2, Option<DVec3>)],
    second: &[(DVec2, Option<DVec3>)],
) -> Vec<(DVec2, Option<DVec3>)> {
    let mut out: Vec<(DVec2, Option<DVec3>)> = Vec::with_capacity(first.len() + second.len());
    out.extend_from_slice(first);
    let (Some(&(from, _)), Some(&(to, _)), Some(&(start, _))) =
        (first.last(), second.first(), first.first())
    else {
        out.extend_from_slice(second);
        return out;
    };
    let cut: Vec<(DVec2, DVec3)> = cut_line(surface, from, to)
        .into_iter()
        .map(|uv| (uv, surface.eval(uv)))
        .collect();
    out.extend(cut.iter().map(|&(uv, p)| (uv, Some(p))));
    out.extend_from_slice(second);
    // The other copy runs from the end of `second` (the cut's far end one
    // turn on) back to `start` (its near end one turn on): the same
    // points in reverse, shifted by that turn.
    let turn = start - from;
    out.extend(cut.iter().rev().map(|&(uv, p)| (uv + turn, Some(p))));
    out
}

/// The parameters inside the straight piece of parameter plane from `a`
/// to `b` that cut it into equal parts none of which the refinement would
/// split ([`Surface::split_edge`]); empty when the piece needs no split.
fn cut_line(surface: &Surface, a: DVec2, b: DVec2) -> Vec<DVec2> {
    let piece = |n: usize, j: usize| {
        #[allow(clippy::cast_precision_loss)]
        let t = j as f64 / n as f64;
        a + (b - a) * t
    };
    let steps = surface.max_step();
    let needs_more =
        |n: usize| (0..n).any(|j| surface.split_edge(piece(n, j), piece(n, j + 1), steps));
    let param = matches!(surface, Surface::Param(_));
    // An analytic surface starts from the count its steps give (the same
    // allowance as `split_edge`; a straight direction, an infinite step,
    // asks for no part, and NaN for none either); a parametric one, whose
    // chord test has no closed form, from one.
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    let mut pieces = if param {
        1
    } else {
        let d = (b - a).abs();
        let over = |len: f64, step: f64| {
            let parts = len / (step * 1.0001);
            if parts.is_nan() { 0.0 } else { parts }
        };
        over(d.x, steps.0)
            .max(over(d.y, steps.1))
            .ceil()
            .clamp(1.0, MAX_CUT_PIECES as f64) as usize
    };
    // Then more until no part is split: halving on a parametric surface,
    // an eighth more at a time on an analytic one (where the start is
    // nearly always enough; a sphere or torus also tests each part's
    // chord).
    while pieces < MAX_CUT_PIECES && needs_more(pieces) {
        pieces = if param {
            pieces * 2
        } else {
            pieces + pieces / 8 + 1
        };
    }
    let pieces = pieces.min(MAX_CUT_PIECES);
    (1..pieces).map(|j| piece(pieces, j)).collect()
}

/// Whether the parameter `u` (any turn of `period`) lies inside one of
/// the ranges.
fn blocked(u: f64, ranges: &[(f64, f64)], period: f64) -> bool {
    ranges.iter().any(|&(h0, h1)| {
        let m = h0 + (u - h0).rem_euclid(period);
        m <= h1
    })
}

/// Tessellate one face given its surface, orientation and loops. `tol`
/// (millimetres) is how far a boundary point may lie from a parametric
/// surface; an analytic surface does not use it.
///
/// # Errors
/// Why the face cannot be tessellated, in words that follow its name.
pub(crate) fn tessellate(
    surface: &Surface,
    sense: f64,
    loops: &[FaceLoop],
    tol: f64,
) -> Result<FaceMesh, String> {
    if let Some(far) = loops
        .iter()
        .flat_map(|l| &l.points)
        .map(|p| p.p.abs().max_element())
        .find(|d| d.is_nan() || *d > MAX_COORD_MM)
    {
        return Err(format!(
            "a boundary point lies {far:e} mm from the origin, beyond the {MAX_COORD_MM:e} mm \
             OpenStation reads"
        ));
    }
    if let Some(size) = surface.size().filter(|s| s.is_nan() || *s > MAX_COORD_MM) {
        return Err(format!(
            "its surface reaches {size:e} mm (placement or radius), beyond the \
             {MAX_COORD_MM:e} mm OpenStation reads"
        ));
    }
    let (pu, pv) = surface.period();
    let mut b = Build::default();
    // Each real (edge) loop, its uv form, and the ring it became.
    let mut edge_loops: Vec<(usize, UvLoop)> = Vec::new();
    for (i, l) in loops.iter().enumerate() {
        if l.points.len() >= 2 {
            edge_loops.push((i, unwrap_loop(surface, &l.points, sense, tol)?));
        }
    }
    if edge_loops.iter().any(|(_, l)| l.turns.1 != 0) {
        let around_u = edge_loops.iter().any(|(_, l)| l.turns.0 != 0);
        return Err(match surface {
            Surface::Param(_) if around_u => {
                "a face wrapping around both directions of its surface is not supported"
            }
            Surface::Param(_) => {
                "a face wrapping around the second direction of a surface that closes in both \
                 is not supported"
            }
            _ => "a torus face wrapping around its tube is not supported",
        }
        .to_owned());
    }
    let vertex_loops: Vec<DVec3> = loops
        .iter()
        .filter(|l| l.points.len() == 1)
        .map(|l| l.points[0].p)
        .collect();
    let winding: Vec<&(usize, UvLoop)> =
        edge_loops.iter().filter(|(_, l)| l.turns.0 != 0).collect();
    let plain: Vec<&(usize, UvLoop)> = edge_loops.iter().filter(|(_, l)| l.turns.0 == 0).collect();
    // The 3D point of each uv entry of a loop.
    let xyz_of = |(i, l): &(usize, UvLoop)| -> Vec<DVec3> {
        l.point_of
            .iter()
            .filter_map(|&k| loops[*i].points.get(k).map(|p| p.p))
            .collect()
    };
    // Where each loop point landed in `b` (for the outline).
    let mut loop_index: HashMap<usize, Vec<usize>> = HashMap::new();

    let (outer, holes): (Vec<usize>, Vec<&(usize, UvLoop)>) = match (winding.len(), pu) {
        (0, _) => {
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
                .zip(xyz_of(outer))
                .map(|(&uv, p)| (uv, Some(p)))
                .collect();
            let ring = b.ring(&pts);
            loop_index.insert(
                outer.0,
                first_entries(&outer.1, &ring, loops[outer.0].points.len()),
            );
            let holes = plain.iter().filter(|l| l.0 != outer.0).copied().collect();
            (ring, holes)
        }
        (1 | 2, Some(period)) => {
            let a = winding[0];
            let hole_ranges: Vec<(f64, f64)> = plain
                .iter()
                .map(|(_, l)| {
                    let lo = l.uv.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
                    let hi = l.uv.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
                    (lo.rem_euclid(period), lo.rem_euclid(period) + (hi - lo))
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
                    .position(|p| !blocked(p.x, &hole_ranges, period))
                    .ok_or(no_cut)?;
            let ua = a.1.uv[ka].x;
            let first = open_from(&a.1.uv, &xyz_of(a), a.1.turns.0, ka, period)
                .ok_or("a face loop without points")?;
            let second: Vec<(DVec2, Option<DVec3>)> = if let Some(&c) = winding.get(1) {
                let kc = (0..c.1.uv.len())
                    .min_by(|&i, &j| {
                        wrap(c.1.uv[i].x - ua, period)
                            .abs()
                            .total_cmp(&wrap(c.1.uv[j].x - ua, period).abs())
                    })
                    .ok_or("a face loop without points")?;
                if blocked(c.1.uv[kc].x, &hole_ranges, period) {
                    return Err(no_cut.to_owned());
                }
                let mut pts = open_from(&c.1.uv, &xyz_of(c), c.1.turns.0, kc, period)
                    .ok_or("a face loop without points")?;
                if c.1.turns.0 == a.1.turns.0 {
                    pts.reverse();
                }
                // On a parametric surface that closes in v as well, the
                // second loop's v is known only up to whole turns: it lies
                // on the face's side of the first loop — to its left seen
                // from the face's front (ISO 10303-42 5.5.19 face), which
                // round u forwards on a face of the surface's own sense
                // is towards greater v.
                // ASSUMPTION (STEP splines, derived from Fact 10 of
                // docs/plan/m2-step.md): "towards greater v" is
                // OpenStation's own derivation from that sentence of the
                // standard, not a sentence of it.
                if let (Surface::Param(_), Some(turn)) = (surface, pv) {
                    #[allow(clippy::cast_precision_loss)]
                    let way = (a.1.turns.0 as f64 * sense).signum();
                    let mean_v = |pts: &[(DVec2, Option<DVec3>)]| {
                        #[allow(clippy::cast_precision_loss)]
                        let count = pts.len().max(1) as f64;
                        pts.iter().map(|p| p.0.y).sum::<f64>() / count
                    };
                    let (va, vc) = (mean_v(&first), mean_v(&pts));
                    let dv = va + way * ((vc - va) * way).rem_euclid(turn) - vc;
                    for p in &mut pts {
                        p.0.y += dv;
                    }
                }
                pts
            } else if let Surface::Param(s) = surface {
                // One loop around a closed parametric surface: the face
                // closes at one of the surface's poles.
                s.pole_row(
                    &first,
                    a.1.turns.0,
                    sense,
                    vertex_loops.first().copied(),
                    tol,
                )?
            } else {
                // One loop around the axis: the face closes at a pole or
                // an apex. A vertex loop, when present, says which pole.
                let toward =
                    vertex_loops
                        .first()
                        .map(|p| surface.uv(*p).y)
                        .or_else(|| match surface {
                            // The face lies to the left of its loop seen
                            // from the face's front (ISO 10303-42 5.5.19
                            // face: "the cross product n × t points toward
                            // the interior of the face").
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
            let k = ((end_a.0.x - start_b.0.x) / period).round();
            let second: Vec<(DVec2, Option<DVec3>)> = second
                .iter()
                .map(|&(uv, p)| (uv + DVec2::new(k * period, 0.0), p))
                .collect();
            let ring = b.ring(&with_cut_lines(surface, &first, &second));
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
    for &hole in &holes {
        let (i, l) = hole;
        let c = centroid(&l.uv);
        let du = pu.map_or(0.0, |p| p * ((outer_c.x - c.x) / p).round());
        // A parametric surface may close in v as well, anywhere in its
        // range (an analytic torus has its v from one formula for all
        // loops).
        let dv = match (surface, pv) {
            (Surface::Param(_), Some(p)) => p * ((outer_c.y - c.y) / p).round(),
            _ => 0.0,
        };
        let pts: Vec<(DVec2, Option<DVec3>)> =
            l.uv.iter()
                .zip(xyz_of(hole))
                .map(|(&uv, p)| (uv + DVec2::new(du, dv), Some(p)))
                .collect();
        let ring = b.ring(&pts);
        loop_index.insert(*i, first_entries(l, &ring, loops[*i].points.len()));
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
    // A place inside the face, for the normal next to a pole.
    let inside = centroid(&b.uv);
    // At a pole of a parametric surface, or the apex of a cone, a whole
    // side of the parameter range is one point: a triangle with two
    // corners on that side has no area and is left out. (Its two other
    // sides are one and the same segment, so the mesh stays closed without
    // it.)
    let at_a_pole = |p: DVec3, q: DVec3, r: DVec3| p == q || q == r || r == p;
    let mut out_tris = Vec::with_capacity(triangles.len());
    for [i, j, k] in triangles {
        let (pi, pj, pk) = (positions[i], positions[j], positions[k]);
        if at_a_pole(pi, pj, pk) {
            continue;
        }
        let n = (pj - pi).cross(pk - pi);
        let mid = match surface {
            Surface::Param(s) => s.middle([b.uv[i], b.uv[j], b.uv[k]]),
            _ => (b.uv[i] + b.uv[j] + b.uv[k]) / 3.0,
        };
        let facing = surface.normal(mid, inside) * sense;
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

/// Points of a lattice at most one step apart inside the face, added to
/// the triangulation before [`refine`] splits anything, on a surface that
/// turns both ways (sphere, torus: both steps of [`Surface::max_step`]
/// finite). Rows run along u, each point one spacing from the next and
/// the rows √3/2 of a spacing apart, every other row shifted by half, so
/// the triangles between them are equilateral in steps: no edge longer
/// than a step either way, which is what the splitting asks for, and the
/// spacing (a part of the step, below) keeps each triangle's middle
/// within [`Surface::off_allowed`] as well.
///
/// Without them the face's first triangles are the strips the boundary
/// gives — from one rim to the other across the whole face — and halving
/// them gives each new row one point for every strip edge that crosses
/// it: the rows fill up in u far beyond the step while v is still being
/// halved (a fillet ring came out with ten times the points it needs).
///
/// A lattice point closer than half a spacing to the boundary is left out
/// (the splitting fills that gap), and so is one that falls on a
/// triangle's edge or outside the face. When the lattice would pass the
/// face's triangle budget, nothing is added and the face is refined as
/// before.
// ASSUMPTION (STEP faces, package M2-c8): the lattice, its spacing rule
// and the half-spacing margin are OpenStation's choices, not from a
// standard; the tests measure the distances to the true surface.
fn seed_lattice(surface: &Surface, b: &mut Build, tris: Vec<[usize; 3]>) -> Vec<[usize; 3]> {
    let (su, sv) = surface.max_step();
    let (Some((ru, rv)), Some(allowed)) = (surface.turn_radii(), surface.off_allowed()) else {
        return tris;
    };
    if !(su.is_finite() && sv.is_finite() && su > 0.0 && sv > 0.0) || tris.is_empty() {
        return tris;
    }
    // The lattice's spacing as a part of the steps. An equilateral
    // triangle's middle lies off a surface curved both ways by 4/3 of its
    // edges' chord error (on a sphere; with the two directions' errors
    // eu and ev, (2/3)·f²·(eu + ev) for the lattice of spacing f): so f
    // is chosen to keep that within the allowance, with 5 % to spare for
    // what the second-order estimate leaves out.
    let (eu, ev) = (sagitta(ru, su), sagitta(rv, sv));
    let f = (0.95 * 1.5 * allowed / (eu + ev)).sqrt().min(1.0);
    if !(f.is_finite() && f > 0.0) {
        return tris;
    }
    let (su, sv) = (su * f, sv * f);
    let row = 3f64.sqrt() / 2.0;
    let to_s = |uv: DVec2| DVec2::new(uv.x / su, uv.y / sv);
    let (mut lo, mut hi) = (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY));
    for &uv in &b.uv {
        lo = lo.min(to_s(uv));
        hi = hi.max(to_s(uv));
    }
    let extent = hi - lo;
    // Lattice points the box holds; NaN or too many: no lattice.
    let count = (extent.x + 2.0) * (extent.y / row + 2.0);
    #[allow(clippy::cast_precision_loss)]
    let budget = (MAX_REFINED_TRIANGLES / 4) as f64;
    if count.is_nan() || count > budget {
        return tris;
    }
    // Cells one step wide, keyed by the lattice's floor in steps.
    let cell = |p: DVec2| -> (i64, i64) {
        #[allow(clippy::cast_possible_truncation)]
        let c = ((p.x - lo.x).floor() as i64, (p.y - lo.y).floor() as i64);
        c
    };
    let cells_of = |a: DVec2, c: DVec2, grow: f64| {
        let (x0, y0) = cell(a.min(c) - DVec2::splat(grow));
        let (x1, y1) = cell(a.max(c) + DVec2::splat(grow));
        (x0..=x1).flat_map(move |x| (y0..=y1).map(move |y| (x, y)))
    };
    // A boundary segment goes into every cell within half a step of it.
    let segs: Vec<(DVec2, DVec2)> = b
        .boundary
        .iter()
        .map(|k| (to_s(b.uv[k[0]]), to_s(b.uv[k[1]])))
        .collect();
    let mut seg_cells: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    let mut entries = 0usize;
    for (i, &(a, c)) in segs.iter().enumerate() {
        for key in cells_of(a, c, 0.5) {
            entries += 1;
            if entries > MAX_REFINED_TRIANGLES {
                // A boundary that spans far more cells than it has points
                // (not a sampled one): leave the face as it was.
                return tris;
            }
            seg_cells.entry(key).or_default().push(i);
        }
    }
    let near_boundary = |p: DVec2| {
        seg_cells.get(&cell(p)).is_some_and(|ids| {
            ids.iter().any(|&i| {
                let (a, c) = segs[i];
                let d = c - a;
                let t = if d.length_squared() > 0.0 {
                    ((p - a).dot(d) / d.length_squared()).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                p.distance(a + d * t) < 0.5
            })
        })
    };
    // The lattice points clear of the boundary, each with the coarsest of
    // the nested lattices (every 2^m-th row, every 2^m-th point) it
    // belongs to: they are added coarsest first, with the triangles
    // flipped toward Delaunay after each round, so a new point always
    // lands in a well-shaped triangle (added all at once into the strips,
    // each split would make slivers and the flips afterwards would take
    // quadratic time).
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let (cols, rows) = (
        extent.x.ceil() as usize + 2,
        (extent.y / row).ceil() as usize + 2,
    );
    const LEVELS: usize = 16;
    let level_of = |j: usize, k: usize| {
        (1..LEVELS)
            .rev()
            .find(|&m| {
                let size = 1usize << m;
                let offset = if (k >> m) % 2 == 1 { size / 2 } else { 0 };
                k.is_multiple_of(size) && j % size == offset
            })
            .unwrap_or(0)
    };
    let mut by_level: Vec<Vec<DVec2>> = vec![Vec::new(); LEVELS];
    for k in 0..rows {
        #[allow(clippy::cast_precision_loss)]
        let y = lo.y + k as f64 * row;
        let shift = if k % 2 == 1 { 0.5 } else { 0.0 };
        for j in 0..cols {
            #[allow(clippy::cast_precision_loss)]
            let p = DVec2::new(lo.x + j as f64 + shift, y);
            if !near_boundary(p) {
                by_level[level_of(j, k)].push(p);
            }
        }
    }
    let scale = DVec2::new(1.0 / su, 1.0 / sv);
    let orient = |a: DVec2, c: DVec2, d: DVec2| (c - a).perp_dot(d - a);
    // How many cells a triangle's box covers, before any is filed: the
    // work of indexing is held to a budget (triangles far wider than the
    // lattice, not from a sampled boundary, stop the lattice instead of
    // filling memory).
    let box_cells = |uv: &[DVec2], tri: [usize; 3]| -> usize {
        let [p, q, r] = tri.map(|i| to_s(uv[i]));
        let ((x0, y0), (x1, y1)) = (cell(p.min(q).min(r)), cell(p.max(q).max(r)));
        let side = |a: i64, c: i64| usize::try_from(c.saturating_sub(a)).map_or(0, |d| d + 1);
        side(x0, x1).saturating_mul(side(y0, y1))
    };
    let budget = 4 * MAX_REFINED_TRIANGLES;
    let mut tris = tris;
    for points in by_level.iter().rev().filter(|l| !l.is_empty()) {
        let cost = tris
            .iter()
            .fold(0usize, |n, &t| n.saturating_add(box_cells(&b.uv, t)));
        if entries.saturating_add(cost) > budget {
            break;
        }
        // Triangles by the cells their boxes cover.
        let mut tri_cells: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        let file = |tri_cells: &mut HashMap<(i64, i64), Vec<usize>>,
                    uv: &[DVec2],
                    t: usize,
                    tri: [usize; 3]| {
            let [p, q, r] = tri.map(|i| to_s(uv[i]));
            for key in cells_of(p.min(q).min(r), p.max(q).max(r), 0.0) {
                tri_cells.entry(key).or_default().push(t);
            }
        };
        for (t, &tri) in tris.iter().enumerate() {
            file(&mut tri_cells, &b.uv, t, tri);
        }
        entries += cost;
        let mut live = vec![true; tris.len()];
        let mut over_budget = false;
        for &p in points {
            // The live triangle that holds p strictly inside, CCW.
            let Some(t) = tri_cells.get(&cell(p)).and_then(|ids| {
                ids.iter().copied().find(|&t| {
                    if !live[t] {
                        return false;
                    }
                    let [a, c, d] = tris[t].map(|i| to_s(b.uv[i]));
                    let area = orient(a, c, d);
                    let eps = 1e-9 * area.abs();
                    area > 0.0
                        && orient(a, c, p) > eps
                        && orient(c, d, p) > eps
                        && orient(d, a, p) > eps
                })
            }) else {
                continue;
            };
            let [a, c, d] = tris[t];
            let i = b.push(DVec2::new(p.x * su, p.y * sv), None);
            let children = [[a, c, i], [c, d, i], [d, a, i]];
            let cost = children
                .iter()
                .fold(0usize, |n, &t| n.saturating_add(box_cells(&b.uv, t)));
            if entries.saturating_add(cost) > budget {
                // Taken back: no triangle refers to it.
                b.uv.pop();
                b.xyz.pop();
                over_budget = true;
                break;
            }
            entries += cost;
            live[t] = false;
            for tri in children {
                tris.push(tri);
                live.push(true);
                file(&mut tri_cells, &b.uv, tris.len() - 1, tri);
            }
        }
        tris = tris
            .into_iter()
            .zip(live)
            .filter_map(|(t, alive)| alive.then_some(t))
            .collect();
        flip_to_delaunay(b, scale, &mut tris);
        if over_budget {
            break;
        }
    }
    tris
}

/// Split interior edges until none needs it ([`Surface::split_edge`]: on
/// an analytic surface an edge longer than the surface's step, on a
/// parametric one an edge the surface leaves by more than the chord
/// tolerance); splits are decided per edge, so neighbouring triangles
/// agree. A plane needs none. A sphere or torus face first gets the
/// points of [`seed_lattice`]. Before
/// and between passes the interior edges are flipped toward a Delaunay
/// triangulation in the scale of [`Surface::flip_scale`]: ear clipping
/// leaves fans whose
/// long diagonals would otherwise be split again and again (a 10 mm deep
/// Ø30 hole wall went from 78 triangles to 25 180), while the flipped mesh
/// of the same wall is a 78-triangle strip that needs no split at all.
fn refine(surface: &Surface, b: &mut Build, tris: Vec<[usize; 3]>) -> Vec<[usize; 3]> {
    if surface.is_flat() {
        return tris;
    }
    let steps = surface.max_step();
    // On a parametric surface the test of an edge evaluates the surface:
    // an edge found short enough is remembered, so each is tested once.
    let costly = matches!(surface, Surface::Param(_));
    let mut kept: HashSet<[usize; 2]> = HashSet::new();
    let scale = surface.flip_scale(centroid(&b.uv));
    let mut tris = seed_lattice(surface, b, tris);
    flip_to_delaunay(b, scale, &mut tris);
    let mut mids: HashMap<[usize; 2], usize> = HashMap::new();
    for _ in 0..REFINE_PASSES {
        // A pass at most quadruples the triangles: stop before the face
        // passes its budget (a face whose extent dwarfs its step - a vertex
        // a hostile file put 1e308 mm away on a cylinder - would otherwise
        // grow to tens of millions of triangles).
        if tris.len() > MAX_REFINED_TRIANGLES / 4 {
            break;
        }
        let longest = middles_off(surface, b, &tris);
        let mut changed = false;
        let mut next = Vec::with_capacity(tris.len() * 2);
        for [a, c, d] in tris {
            let corners = [a, c, d];
            let mut m = [None; 3];
            for e in 0..3 {
                let (p, q) = (corners[e], corners[(e + 1) % 3]);
                let key = [p.min(q), p.max(q)];
                if b.boundary.contains(&key) || kept.contains(&key) {
                    continue;
                }
                let mid = match mids.get(&key) {
                    Some(&i) => i,
                    None => {
                        if !longest.contains(&key) && !surface.split_edge(b.uv[p], b.uv[q], steps) {
                            if costly {
                                kept.insert(key);
                            }
                            continue;
                        }
                        // Halves first: the sum of two huge parameters
                        // would overflow.
                        let i = b.push(b.uv[p] * 0.5 + b.uv[q] * 0.5, None);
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

/// On a sphere or torus, the longest interior edge of every triangle whose
/// middle (the mean of its corners) lies off the surface by more than
/// [`Surface::off_allowed`]: [`refine`] splits these as well. The test of
/// an edge alone does not cover the inside: a triangle's middle can lie
/// off by 4/9 of its three edges' errors together, 4/3 of one when all
/// three are equal. Empty on every other surface. Decided before any
/// triangle is cut, so both triangles of an edge agree.
fn middles_off(surface: &Surface, b: &Build, tris: &[[usize; 3]]) -> HashSet<[usize; 2]> {
    let mut out = HashSet::new();
    let Some(allowed) = surface.off_allowed() else {
        return out;
    };
    let at = |i: usize| b.xyz[i].unwrap_or_else(|| surface.eval(b.uv[i]));
    for t in tris {
        let p = t.map(at);
        let middle = (p[0] + p[1] + p[2]) / 3.0;
        if !surface
            .distance(middle)
            .is_some_and(|off| off > allowed * (1.0 + 1e-9))
        {
            continue;
        }
        let longest = (0..3)
            .map(|e| {
                let (i, j) = (t[e], t[(e + 1) % 3]);
                ([i.min(j), i.max(j)], p[e].distance_squared(p[(e + 1) % 3]))
            })
            .filter(|(key, _)| !b.boundary.contains(key))
            .max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((key, _)) = longest {
            out.insert(key);
        }
    }
    out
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
    // In one order every time: a map hands its keys out in a different
    // order on every run, and where four points lie on one circle the
    // order of the flips decides which diagonal stays — the same file
    // must give the same mesh.
    stack.sort_unstable();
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

/// The length units (millimetres each) and plane-angle units (radians
/// each) a `GLOBAL_UNIT_ASSIGNED_CONTEXT` record lists, in its order.
/// `global_unit_assigned_context`: context_identifier, context_type,
/// units — the partial record of a complex context instance holds only
/// `units` (STEP Tools merged AP schema page, opened 2026-12-23).
fn listed_units(ex: &Exchange, ctx: &Record) -> (Vec<f64>, Vec<f64>) {
    let mut lengths = Vec::new();
    let mut angles = Vec::new();
    for u in ctx.params.first().and_then(Param::as_list).unwrap_or(&[]) {
        let Some(uid) = u.as_ref_id() else { continue };
        let Some(unit) = ex.get(uid) else { continue };
        let is = |n: &str| unit.names().any(|x| x == n);
        if is("LENGTH_UNIT")
            && let Some(mm) = unit_size(ex, uid, 0)
        {
            lengths.push(mm);
        }
        if is("PLANE_ANGLE_UNIT")
            && let Some(rad) = unit_size(ex, uid, 0)
        {
            angles.push(rad);
        }
    }
    (lengths, angles)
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
        let (l, a) = listed_units(ex, ctx);
        for mm in l {
            if !lengths.contains(&mm) {
                lengths.push(mm);
            }
        }
        for rad in a {
            if !angles.contains(&rad) {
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

/// The distance uncertainty one `GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT`
/// record states, millimetres: the smallest length value of its
/// `uncertainty` set, converted through that value's own unit
/// (`uncertainty_measure_with_unit`: value_component, unit_component,
/// name, description — STEP Tools merged AP schema page, opened
/// 2026-12-23). `None` when it states no length value.
fn context_uncertainty(ex: &Exchange, ctx: &Record) -> Option<f64> {
    let mut stated: Option<f64> = None;
    for item in ctx.params.first().and_then(Param::as_list).unwrap_or(&[]) {
        let Some(measure) = item
            .as_ref_id()
            .and_then(|id| ex.get(id))
            .and_then(|m| m.part("UNCERTAINTY_MEASURE_WITH_UNIT"))
        else {
            continue;
        };
        let (Some(value), Some(unit)) = (
            measure.param(0).and_then(Param::as_num),
            measure.param(1).and_then(Param::as_ref_id),
        ) else {
            continue;
        };
        let is_length = ex
            .get(unit)
            .is_some_and(|u| u.names().any(|n| n == "LENGTH_UNIT"));
        let Some(size) = unit_size(ex, unit, 0).filter(|_| is_length) else {
            continue;
        };
        let mm = value * size;
        if mm.is_finite() && mm > 0.0 && stated.is_none_or(|s| mm < s) {
            stated = Some(mm);
        }
    }
    stated
}

/// The distance uncertainty the file states, millimetres: of each
/// context, what [`context_uncertainty`] says it states. `None` when the
/// file states none.
///
/// One number for the whole file — of several contexts the most lenient
/// one, as a face must not be refused for a neighbour's tighter number.
/// Used only where the reader cannot tell which context a face belongs
/// to: a file read without its product structure, and shapes no product
/// places. A shape the product structure reaches is read with its own
/// context's number ([`context_units`]).
fn stated_uncertainty(ex: &Exchange) -> Option<f64> {
    let mut greatest: Option<f64> = None;
    for inst in ex.instances.values() {
        let Some(ctx) = inst.part("GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT") else {
            continue;
        };
        if let Some(mm) = context_uncertainty(ex, ctx)
            && greatest.is_none_or(|g| mm > g)
        {
            greatest = Some(mm);
        }
    }
    greatest
}

/// What one representation context declares: millimetres per length
/// unit, radians per angle unit, and the distance uncertainty it states
/// (millimetres) — each `None` when the context does not declare it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct ContextUnits {
    pub(crate) mm: Option<f64>,
    pub(crate) rad: Option<f64>,
    pub(crate) uncertainty_mm: Option<f64>,
}

/// The units and the stated distance uncertainty of the representation
/// context `#ctx`. A context is usually a complex instance whose
/// `GLOBAL_UNIT_ASSIGNED_CONTEXT` and `GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT`
/// records each hold only their own attribute (docs/plan/m2-step.md
/// Facts 26 and 30). Of several length or angle units the first counts,
/// as in [`units`].
pub(crate) fn context_units(ex: &Exchange, ctx: u64) -> ContextUnits {
    let Some(inst) = ex.get(ctx) else {
        return ContextUnits::default();
    };
    let (lengths, angles) = inst
        .part("GLOBAL_UNIT_ASSIGNED_CONTEXT")
        .map(|r| listed_units(ex, r))
        .unwrap_or_default();
    ContextUnits {
        mm: lengths.first().copied(),
        rad: angles.first().copied(),
        uncertainty_mm: inst
            .part("GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT")
            .and_then(|r| context_uncertainty(ex, r)),
    }
}

/// The diagonal of the bounds of every point the file holds, in the
/// file's own numbers (0 when it holds none).
fn point_spread(ex: &Exchange) -> f64 {
    let mut bounds: Option<(DVec3, DVec3)> = None;
    for inst in ex.instances.values() {
        let Some(r) = inst.simple().filter(|r| r.name == "CARTESIAN_POINT") else {
            continue;
        };
        let c: Vec<f64> = list(r, 1).iter().filter_map(Param::as_num).collect();
        if let [x, y, z] = c[..] {
            let p = DVec3::new(x, y, z);
            if p.is_finite() {
                bounds = Some(bounds.map_or((p, p), |(lo, hi)| (lo.min(p), hi.max(p))));
            }
        }
    }
    bounds.map_or(0.0, |(lo, hi)| lo.distance(hi))
}

/// The size of the part, millimetres, from [`point_spread`] and the
/// millimetres per file unit.
fn part_size(spread: f64, mm: f64) -> f64 {
    let size = spread * mm;
    if size.is_finite() { size } else { 0.0 }
}

/// How far a boundary point may lie from its B-spline surface, or a
/// vertex from its B-spline curve or polyline, and still count as on it,
/// for a stated distance uncertainty and a part size (both millimetres).
///
/// ASSUMPTION (STEP splines, U4 in docs/plan/m2-step.md): OpenStation's
/// rule, not a standard's — the greatest of [`ON_SPLINE_TOL_MM`], twice
/// the stated uncertainty (at most [`MAX_FILE_TOL_MM`]: real exporter
/// files place boundary points up to their own uncertainty off the
/// surface) and [`TOL_PER_SIZE`] of the part's size. What lies farther
/// off is skipped and named, never bent onto the surface.
fn tolerance_for(uncertainty_mm: Option<f64>, size_mm: f64) -> f64 {
    let stated = uncertainty_mm.map_or(0.0, |u| (2.0 * u).min(MAX_FILE_TOL_MM));
    ON_SPLINE_TOL_MM.max(stated).max(TOL_PER_SIZE * size_mm)
}

/// [`tolerance_for`] the whole file: the most lenient uncertainty it
/// states ([`stated_uncertainty`]) and the spread of all its points.
fn boundary_tolerance(ex: &Exchange, mm: f64) -> f64 {
    tolerance_for(stated_uncertainty(ex), part_size(point_spread(ex), mm))
}

/// How one shape's numbers are read: millimetres and radians per file
/// unit, and the boundary tolerance in millimetres
/// ([`tolerance_for`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ShapeUnits {
    pub(crate) mm: f64,
    pub(crate) rad: f64,
    pub(crate) tol: f64,
}

/// Why [`read_shape`] made no part.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ShapeFailure {
    /// Every face was skipped: the reasons, deduplicated, and each face
    /// left out with its reason.
    NoSupportedFaces {
        why: Vec<String>,
        skipped: Vec<String>,
    },
    /// The tessellation broke a mesh invariant.
    Mesh(MeshError),
}

impl From<ShapeFailure> for StepError {
    fn from(f: ShapeFailure) -> Self {
        match f {
            ShapeFailure::NoSupportedFaces { why, .. } => Self::NoSupportedFaces(why),
            ShapeFailure::Mesh(m) => Self::Mesh(m),
        }
    }
}

/// The faces `faces` (in the order given: ascending ids) read as one part
/// by a reader of their own — own edge and circle caches, own units and
/// tolerance — after the `notes` so far.
pub(crate) fn read_shape(
    ex: &Exchange,
    faces: &[u64],
    units: ShapeUnits,
    mut notes: Vec<String>,
) -> Result<CadPart, ShapeFailure> {
    let mut reader = Reader {
        ex,
        mm: units.mm,
        rad: units.rad,
        tol: units.tol,
        edges: HashMap::new(),
        circles: BTreeMap::new(),
        round_spline_edges: 0,
    };
    let mut meshes = Vec::with_capacity(faces.len());
    for &fid in faces {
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
    // Kept for the assembly reader: a shape whose faces are all left out
    // drops from the assembly, and its faces stay listed.
    let skipped: Vec<String> = meshes
        .iter()
        .filter_map(|(label, face)| face.as_ref().err().map(|why| format!("{label}: {why}")))
        .collect();
    assemble(meshes, reader.circles, notes, units.mm).map_err(|e| match e {
        AssembleError::NoSupportedFaces(why) => ShapeFailure::NoSupportedFaces { why, skipped },
        AssembleError::Mesh(m) => ShapeFailure::Mesh(m),
    })
}

/// The file read without its product structure: every face of every
/// shell, in the file's own coordinates, with one set of units and one
/// tolerance for the whole file. The reading of a file that has no
/// product structure, or whose products reach none of its shells.
fn read_every_shell(ex: &Exchange) -> Result<CadPart, StepError> {
    let mut notes = Vec::new();
    let (mm, rad) = units(ex, &mut notes);
    let faces = shell_faces(ex);
    if faces.is_empty() {
        return Err(StepError::NoShapes);
    }
    let units = ShapeUnits {
        mm,
        rad,
        tol: boundary_tolerance(ex, mm),
    };
    read_shape(ex, &faces, units, notes).map_err(StepError::from)
}

/// Read a STEP file's text as one part: every shape the file holds, each
/// at its assembly placement ([`assembly::read_assembly`], then
/// [`assembly::CadAssembly::into_part`]). A file with one part reads as
/// that part in its own coordinates.
///
/// # Errors
/// [`StepError`] when the file is not Part 21, holds no shells, or no face
/// is in the supported subset.
pub fn read(text: &str) -> Result<CadPart, StepError> {
    assembly::read_assembly(text)?.into_part()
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

    use super::sample::{
        HoleStyle, PILLOW_HEIGHTS, PILLOW_KNOTS_U, PILLOW_KNOTS_V, PILLOW_SIDE, Writer,
        pillow_step, plasma_plate, plate_step, real,
    };
    use super::*;
    use std::f64::consts::FRAC_1_SQRT_2;

    fn key(p: Vec3) -> [u32; 3] {
        p.to_array().map(f32::to_bits)
    }

    /// Every triangle edge, matched by position, is shared by exactly two
    /// triangles: no cracks between faces, no T-junctions.
    pub(super) fn assert_watertight(m: &Mesh, what: &str) {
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

    pub(super) fn signed_volume(m: &Mesh) -> f64 {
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
        crate::testutil::compare_or_bless(&path, &want);
        let part = read(&want).unwrap();
        assert_eq!(part.circles.len(), 8);
        // Lean enough to draw: ear clipping plus flips keeps each hole wall
        // a strip (78 triangles), with no refinement cascade.
        let n = part.mesh.triangles().len();
        assert!(n <= 700, "{n} triangles");
    }

    /// The committed assembly sample of SC-M2-22 / SC-M2-23 is exactly
    /// what the generator writes, and reads as five placed parts of three
    /// shapes with nothing skipped; set `OPENSTATION_BLESS=1` to rewrite it
    /// after a deliberate change.
    #[test]
    fn committed_spline_assembly_matches_the_generator() {
        use super::sample::{SPLINE_ASSEMBLY_PARTS, spline_assembly_step};
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../e2e/samples/spline-assembly.step");
        let want = spline_assembly_step();
        crate::testutil::compare_or_bless(&path, &want);
        let asm = assembly::read_assembly(&want).unwrap();
        assert!(asm.skipped.is_empty(), "{:?}", asm.skipped);
        assert!(asm.notes.is_empty(), "{:?}", asm.notes);
        assert_eq!(asm.name, "Cell fixture");
        assert_eq!(asm.shapes.len(), 3, "plate, pillow, inch block");
        assert_eq!(asm.instances.len(), SPLINE_ASSEMBLY_PARTS.len());
        let turned = glam::DMat3::from_cols(DVec3::Y, -DVec3::X, DVec3::Z);
        for (i, (name, at, quarter)) in asm.instances.iter().zip(SPLINE_ASSEMBLY_PARTS) {
            assert_eq!(i.name, name);
            assert_eq!(i.placement.translation, DVec3::from_array(at), "{name}");
            let want = if quarter {
                turned
            } else {
                glam::DMat3::IDENTITY
            };
            assert!(
                i.placement.rotation.abs_diff_eq(want, 1e-12),
                "{name}: {:?}",
                i.placement.rotation
            );
        }
        // Both plates use one shape, both pillows another.
        assert_eq!(asm.instances[0].shape, asm.instances[1].shape);
        assert_eq!(asm.instances[2].shape, asm.instances[3].shape);
        assert_eq!(
            asm.instances[3].path,
            ["Cell fixture".to_owned(), "Pillow pair".to_owned()]
        );
        let plate = &asm.shapes[asm.instances[0].shape];
        assert_eq!(plate.circles.len(), 8);
        // The inch block is read in millimetres: 4 x 2 x 1 inch.
        let block = &asm.shapes[asm.instances[4].shape];
        let size = block.mesh.bounds().unwrap().size();
        assert!(
            (size - Vec3::new(101.6, 50.8, 25.4)).length() < 1e-4,
            "{size}"
        );
        for shape in &asm.shapes {
            assert_watertight(&shape.mesh, "spline assembly shape");
        }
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

    /// Every face of the file's shells, read as the reader reads it: its
    /// surface and its mesh in f64 (before the part's f32 mesh is made).
    fn faces_of(text: &str) -> Vec<(u64, Surface, FaceMesh)> {
        let ex = part21::parse(text).unwrap();
        let mut notes = Vec::new();
        let (mm, rad) = units(&ex, &mut notes);
        let mut reader = Reader {
            ex: &ex,
            mm,
            rad,
            tol: boundary_tolerance(&ex, mm),
            edges: HashMap::new(),
            circles: BTreeMap::new(),
            round_spline_edges: 0,
        };
        shell_faces(&ex)
            .into_iter()
            .map(|f| {
                let r = ex.record(f).unwrap().clone();
                let (surface, _) = reader.surface(reference(&r, 2).unwrap()).unwrap();
                (f, surface, reader.face(f).unwrap())
            })
            .collect()
    }

    /// The farthest any triangle's middle or any edge's middle of `fm`
    /// lies from the true surface, by `off` (millimetres from a point).
    pub(super) fn farthest_off(fm: &FaceMesh, off: impl Fn(DVec3) -> f64) -> f64 {
        let mut worst: f64 = 0.0;
        for t in &fm.triangles {
            let [a, b, c] = t.map(|i| fm.positions[i as usize]);
            for p in [
                (a + b + c) / 3.0,
                (a + b) / 2.0,
                (b + c) / 2.0,
                (c + a) / 2.0,
            ] {
                worst = worst.max(off(p));
            }
        }
        worst
    }

    /// The face's edges (by exact position) that only one of its
    /// triangles has: its open boundary. A band unrolled along a cut line
    /// whose two copies did not match vertex for vertex would show the
    /// cut here as well as its rims.
    fn open_edges(fm: &FaceMesh) -> usize {
        let mut uses: HashMap<[[u64; 3]; 2], usize> = HashMap::new();
        for t in &fm.triangles {
            for e in 0..3 {
                let [a, b] = [t[e], t[(e + 1) % 3]]
                    .map(|i| fm.positions[i as usize].to_array().map(f64::to_bits));
                *uses.entry(if a < b { [a, b] } else { [b, a] }).or_default() += 1;
            }
        }
        uses.values().filter(|&&n| n == 1).count()
    }

    /// Triangles of a uniform grid in (u, v) whose steps meet the chord
    /// tolerance: `turns` radians round a circle of radius `ru` by
    /// `across` radians round one of radius `rv` (each step the
    /// [`arc_step`] of its radius), two triangles a cell.
    fn grid_triangles(turns: f64, ru: f64, across: f64, rv: f64) -> f64 {
        2.0 * (turns / arc_step(ru)).ceil() * (across / arc_step(rv)).ceil()
    }

    /// How many times a uniform grid at the tolerance a round band may
    /// have: the inside is filled with a lattice somewhat finer than the
    /// steps (a triangle's middle on a surface curved both ways lies
    /// farther off than its edges), and the boundary adds a little. Before
    /// the refinement was fixed these faces had 6 to 30 times the grid.
    const GRID_FACTOR: f64 = 2.5;

    #[test]
    #[allow(clippy::print_stderr)] // the counts, for the progress log
    fn torus_fillets_and_cylinder_bands_are_refined_to_the_tolerance_not_beyond() {
        let text = super::sample::fillet_ring_step();
        let part = read(&text).unwrap();
        assert!(part.skipped.is_empty(), "{:?}", part.skipped);
        assert!(part.notes.is_empty(), "{:?}", part.notes);
        assert_eq!(part.faces, 6);
        assert_watertight(&part.mesh, "fillet ring");
        // Pappus: the cross-section (16..31.5) × (0..3) less a corner of
        // 1.5 × 1.5 minus a quarter disc at each top edge, turned once.
        let (r, corner) = (1.5, 1.5 * 1.5 * (1.0 - PI / 4.0));
        let lever = r / 6.0 / (1.0 - PI / 4.0); // its centroid from the fillet's axis
        let exact = TAU * (15.5 * 3.0 * 23.75 - corner * (30.0 + lever) - corner * (17.5 - lever));
        // The mesh lies within the tolerance of the surface everywhere:
        // the volume within the surface's area times the tolerance.
        let area = PI * (31.5f64.powi(2) - 16.0f64.powi(2))
            + PI * (30.0f64.powi(2) - 17.5f64.powi(2))
            + TAU * (31.5 + 16.0) * 1.5
            + TAU * r * (PI / 2.0) * (30.0 + 17.5);
        let v = signed_volume(&part.mesh);
        assert!(
            (v - exact).abs() <= area * CHORD_TOL_MM,
            "volume {v} mm3, exact {exact} mm3"
        );
        let mut tori = 0;
        for (id, surface, fm) in faces_of(&text) {
            let (off, grid): (Box<dyn Fn(DVec3) -> f64>, f64) = match surface {
                Surface::Torus(f, big, small) => {
                    tori += 1;
                    let off = move |p: DVec3| {
                        let l = p - f.o;
                        ((l.x.hypot(l.y) - big).hypot(l.z) - small).abs()
                    };
                    (
                        Box::new(off),
                        grid_triangles(TAU, big + small, PI / 2.0, small),
                    )
                }
                Surface::Cylinder(f, radius) => {
                    let off = move |p: DVec3| ((p - f.o).truncate().length() - radius).abs();
                    // Straight along the axis: one row of cells.
                    (Box::new(off), 2.0 * (TAU / arc_step(radius)).ceil())
                }
                _ => continue,
            };
            let worst = farthest_off(&fm, off);
            let n = fm.triangles.len();
            #[allow(clippy::cast_precision_loss)]
            let factor = n as f64 / grid;
            eprintln!(
                "fillet ring face #{id}: {n} triangles, {factor:.2} x the grid, \
                 farthest {worst:.4} mm off"
            );
            assert!(
                worst <= CHORD_TOL_MM * (1.0 + 1e-9),
                "face #{id}: a triangle or edge middle {worst} mm off its surface"
            );
            assert!(
                factor <= GRID_FACTOR,
                "face #{id}: {n} triangles, {factor:.2} times the {grid} of a grid at the tolerance"
            );
            assert_eq!(
                open_edges(&fm),
                fm.segments.len(),
                "face #{id}: its open boundary is more than its rims (a crack along the cut)"
            );
        }
        assert_eq!(tori, 2);
    }

    #[test]
    #[allow(clippy::print_stderr)] // the counts, for the progress log
    fn sphere_zones_are_refined_to_the_tolerance_not_beyond() {
        // (radius, half height, rim radius): 25² − 15² = 20², and a sphere
        // whose 2° step already passes the chord tolerance:
        // 1700² − 260² = 1680².
        for (radius, half, rim) in [(25.0, 15.0, 20.0), (1700.0, 260.0, 1680.0)] {
            let what = format!("sphere zone r {radius}");
            let text = super::sample::sphere_zone_step(radius, half, rim);
            let part = read(&text).unwrap();
            assert!(part.skipped.is_empty(), "{what}: {:?}", part.skipped);
            assert_eq!(part.faces, 3, "{what}");
            assert_watertight(&part.mesh, &what);
            let step = arc_step(radius);
            // The allowance: the tolerance, or what the 2° floor leaves.
            let allowed = if step <= MIN_STEP {
                sagitta(radius, step) * 4.0 / 3.0
            } else {
                CHORD_TOL_MM
            };
            assert_eq!(radius > 1000.0, allowed > CHORD_TOL_MM, "{what}");
            let exact = PI * (2.0 * half * radius * radius - 2.0 * half.powi(3) / 3.0);
            let area = TAU * radius * 2.0 * half + 2.0 * PI * rim * rim;
            let v = signed_volume(&part.mesh);
            assert!(
                (v - exact).abs() <= area * allowed,
                "{what}: volume {v} mm3, exact {exact} mm3"
            );
            let (id, surface, fm) = faces_of(&text)
                .into_iter()
                .find(|(_, s, _)| matches!(s, Surface::Sphere(..)))
                .unwrap();
            let Surface::Sphere(f, r) = surface else {
                panic!("{what}: face #{id} is not the sphere")
            };
            let worst = farthest_off(&fm, |p| ((p - f.o).length() - r).abs());
            let grid = grid_triangles(TAU, radius, 2.0 * (half / radius).asin(), radius);
            let n = fm.triangles.len();
            #[allow(clippy::cast_precision_loss)]
            let factor = n as f64 / grid;
            eprintln!(
                "{what} face #{id}: {n} triangles, {factor:.2} x the grid, \
                 farthest {worst:.4} mm off (allowed {allowed:.4})"
            );
            assert!(
                worst <= allowed * (1.0 + 1e-9),
                "{what}: a triangle or edge middle {worst} mm off its surface"
            );
            assert!(
                factor <= GRID_FACTOR,
                "{what}: {n} triangles, {factor:.2} times the {grid} of a grid at the tolerance"
            );
            assert_eq!(
                open_edges(&fm),
                fm.segments.len(),
                "{what}: crack along the cut"
            );
        }
    }

    #[test]
    fn unsupported_faces_are_reported_never_guessed() {
        let mut w = Writer::new();
        w.mm_context();
        let good = square(&mut w, 10.0);
        // A swept surface is outside the subset; a B-spline surface whose
        // data is broken is named with what is wrong with it.
        let swept = w.add("SURFACE_OF_LINEAR_EXTRUSION('',$,$)");
        let bad = w.face(&[], swept, true);
        let spline = w.add(
            "B_SPLINE_SURFACE_WITH_KNOTS('',1,1,(),.UNSPECIFIED.,.F.,.F.,.F.,(),(),(),(),\
             .UNSPECIFIED.)",
        );
        let broken = w.face(&[], spline, true);
        w.add(&format!("OPEN_SHELL('',(#{good},#{bad},#{broken}))"));
        let part = read(&w.finish()).unwrap();
        assert_eq!(part.faces, 1);
        assert_eq!(
            part.skipped,
            vec![
                format!("face #{bad}: surface SURFACE_OF_LINEAR_EXTRUSION is not supported"),
                format!(
                    "face #{broken}: B-spline #{spline}: in u, its 0 control points are too \
                     few for degree 1 (at least 2 are needed)"
                ),
            ]
        );

        let mut w = Writer::new();
        w.mm_context();
        let offset = w.add("OFFSET_SURFACE('',$,1.,.F.)");
        let bad = w.face(&[], offset, true);
        w.add(&format!("CLOSED_SHELL('',(#{bad}))"));
        match read(&w.finish()) {
            Err(StepError::NoSupportedFaces(why)) => {
                assert_eq!(why, vec!["surface OFFSET_SURFACE is not supported"]);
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
            tol: boundary_tolerance(ex, mm),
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
        // A spline surface reads in either form too — the rational one as
        // the quarter wall it is, the one with default knots as the same
        // control points without the weights — and keeps its own u and v.
        let (Ok((Surface::Param(wall), 1.0)), Ok((Surface::Param(bulge), 1.0))) =
            (r.surface(rational_surface), r.surface(quasi_surface))
        else {
            panic!("the spline surfaces did not read");
        };
        assert_eq!(wall.period(), (None, None));
        for i in 0..=8 {
            let p = wall.eval(DVec2::new(f64::from(i) / 8.0, 0.5));
            assert!((p.truncate().length() - 1.0).abs() <= 1e-12 && (p.z - 1.0).abs() <= 1e-12);
        }
        assert_ne!(wall, bulge, "the weights are part of the surface");
        assert!((bulge.eval(DVec2::new(0.5, 0.0)) - DVec3::new(0.75, 0.75, 0.0)).length() <= 1e-12);
        // What is not a curve or a surface is named by what it is.
        assert_eq!(
            r.surface(unit).unwrap_err(),
            "surface LENGTH_UNIT+NAMED_UNIT+SI_UNIT is not supported"
        );
        assert_eq!(
            r.curve(unit, 0).unwrap_err(),
            "edge curve LENGTH_UNIT+NAMED_UNIT+SI_UNIT is not supported"
        );
        assert!(matches!(r.surface(plane), Ok((Surface::Plane(_), 1.0))));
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
        // A face on a complex spline surface is read as that surface: this
        // disc does not lie on the quarter wall, and that is what is said.
        let on_spline = disc(&|_, ring| ring, &|w, _| {
            let grid = point_grid(w, &QUARTER_WALL);
            w.add(&format!(
                "(BOUNDED_SURFACE()B_SPLINE_SURFACE(2,1,{grid},.UNSPECIFIED.,.F.,.F.,.F.)\
                 B_SPLINE_SURFACE_WITH_KNOTS({WALL_KNOTS})GEOMETRIC_REPRESENTATION_ITEM()\
                 RATIONAL_B_SPLINE_SURFACE({})REPRESENTATION_ITEM('')SURFACE())",
                wall_weights()
            ))
        });
        let Err(StepError::NoSupportedFaces(why)) = on_spline else {
            panic!("a disc off its spline surface was read: {on_spline:?}");
        };
        assert_eq!(why.len(), 1, "{why:?}");
        assert!(
            why[0].starts_with("its boundary lies ") && why[0].ends_with(" mm off its surface"),
            "{why:?}"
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

    /// Samples of an edge that must give no circle, or why it is refused;
    /// the tolerance is the one of a file that states none.
    fn try_samples(
        curve: &Curve,
        s: DVec3,
        e: DVec3,
        sense: bool,
        closed: bool,
    ) -> Result<Vec<DVec3>, String> {
        let mut circles = BTreeMap::new();
        let points = sample_edge(curve, s, e, sense, closed, ON_SPLINE_TOL_MM, &mut circles);
        assert!(circles.is_empty(), "a spline or polyline gave a circle");
        points
    }

    /// Samples of an edge that must read and give no circle.
    fn samples(curve: &Curve, s: DVec3, e: DVec3, sense: bool, closed: bool) -> Vec<DVec3> {
        try_samples(curve, s, e, sense, closed).unwrap()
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

        // A ring whose two ends miss each other by more than rounding, as
        // a real exporter's does, but by less than the tolerance: it still
        // closes. A closed edge on it is the whole curve, from its vertex
        // round to it again — or back, against the curve.
        let ring_with_gap = |gap: f64| {
            let mut points = RING_XY.map(|[x, y]| [15.0 * x, 15.0 * y, 0.0]);
            points[8][2] = gap;
            nurbs_curve(
                2,
                &points,
                Some(&RING_WEIGHTS),
                &[3, 2, 2, 2, 3],
                &[0.0, 0.25, 0.5, 0.75, 1.0],
            )
        };
        let gap = ring_with_gap(1e-4);
        assert!(!gap.closed());
        let v = DVec3::X * 15.0;
        let round = samples(&spline_edge(&gap), v, v, true, true);
        assert!((needed..2 * needed).contains(&(round.len() - 1)));
        assert!(round[1].y > 0.0 && round[round.len() - 2].y < 0.0);
        let mut back = samples(&spline_edge(&gap), v, v, false, true);
        back.reverse();
        assert_eq!(back, round);
        // The vertex need not be where the curve starts: from a vertex a
        // quarter of the way round, the edge crosses the curve's two ends
        // and comes back to it, with no chord across the ring.
        let quarter = DVec3::Y * 15.0;
        for sense in [true, false] {
            let pts = samples(&spline_edge(&gap), quarter, quarter, sense, true);
            assert_eq!((pts[0], pts[pts.len() - 1]), (quarter, quarter));
            assert!((needed..2 * needed).contains(&(pts.len() - 1)));
            let turn = if sense { 1.0 } else { -1.0 };
            for pair in pts.windows(2) {
                let (p, q) = (pair[0], pair[1]);
                assert!((p.truncate().length() - 15.0).abs() <= 1e-9 && p.z.abs() <= 1e-4);
                assert!(p.cross(q).z * turn > 0.0, "sense {sense}: {p} to {q}");
                assert!(p.distance(q) < 3.0, "a chord across the ring: {p} to {q}");
            }
        }
        // Ends a millimetre apart: the curve does not close, and a closed
        // edge on it is refused with the distance.
        let open = spline_edge(&ring_with_gap(1.0));
        assert_eq!(
            try_samples(&open, v, v, true, true).unwrap_err(),
            "is closed, but the ends of its curve #7 are 1.000 mm apart"
        );
        // A vertex half a millimetre off the ring is not on it.
        let off = v + DVec3::X * 0.5;
        assert_eq!(
            try_samples(&spline_edge(&ring), centre + off, centre + off, true, true).unwrap_err(),
            "has a vertex 0.500 mm off its curve #7"
        );
        let on = centre + DVec3::Y * 15.0;
        assert_eq!(
            try_samples(&spline_edge(&ring), on, centre + off, true, false).unwrap_err(),
            "has a vertex 0.500 mm off its curve #7"
        );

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
        // Two vertices that both sit just before the start of the arc,
        // within the tolerance of it: both are at the arc's start.
        let (text, edge, curve) =
            quarter_disc([10.0, -0.001, 0.0], [10.0, -0.002, 0.0], false, true);
        assert_eq!(
            read(&text),
            Err(StepError::NoSupportedFaces(vec![format!(
                "edge #{edge} has both its ends at one place on its curve #{curve}"
            )]))
        );
        // Farther from the arc than the tolerance, a vertex is not on it
        // at all: the farther of the two is named.
        let (text, edge, curve) = quarter_disc([10.0, -1.0, 0.0], [10.0, -2.0, 0.0], false, true);
        assert_eq!(
            read(&text),
            Err(StepError::NoSupportedFaces(vec![format!(
                "edge #{edge} has a vertex 2.000 mm off its curve #{curve}"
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
            Err(EdgeFault::Against)
        );
        assert_eq!(
            edge_range((1.0, 3.0), false, false, false, range),
            Err(EdgeFault::Against)
        );
        assert_eq!(
            edge_range((2.0, 2.0), true, false, false, range),
            Err(EdgeFault::OnePlace)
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
        // A closed edge runs once round its curve, from its vertex.
        assert_eq!(
            edge_range((1.5, 1.5), true, true, true, range),
            Ok((1.5, 5.5))
        );
        assert_eq!(
            edge_range((1.5, 1.5), false, true, true, range),
            Ok((1.5, -2.5))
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

    // ---- B-spline faces ----

    const RING_KNOTS: (&[usize], &[f64]) = (&[3, 2, 2, 2, 3], &[0.0, 0.25, 0.5, 0.75, 1.0]);
    const LINEAR: (&[usize], &[f64]) = (&[2, 2], &[0.0, 1.0]);

    /// A loop as the writer takes it: each edge and whether it is used
    /// forwards.
    type EdgeLoop = Vec<(u64, bool)>;
    /// A grid of control points, row by row along u.
    type Grid = [Vec<[f64; 3]>];

    /// The plane z = `z` with its normal along +z.
    fn level(w: &mut Writer, z: f64) -> u64 {
        let pl = w.placement([0.0, 0.0, z], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
        w.add(&format!("PLANE('',#{pl})"))
    }

    fn closed_shell(w: &mut Writer, faces: &[u64]) {
        let list: Vec<String> = faces.iter().map(|f| format!("#{f}")).collect();
        w.add(&format!("CLOSED_SHELL('',({}))", list.join(",")));
    }

    /// A millimetre context that states the distance uncertainty `stated`
    /// (mm).
    fn stated_context(w: &mut Writer, stated: f64) {
        let mm = w.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
        let uncertainty = w.add(&format!(
            "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE({}),#{mm},\
             'distance_accuracy_value','confusion accuracy')",
            real(stated)
        ));
        w.add(&format!(
            "(GEOMETRIC_REPRESENTATION_CONTEXT(3)\
             GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{uncertainty}))\
             GLOBAL_UNIT_ASSIGNED_CONTEXT((#{mm}))REPRESENTATION_CONTEXT('',''))"
        ));
    }

    /// The same loop run the other way.
    fn backwards(edges: &[(u64, bool)]) -> Vec<(u64, bool)> {
        edges
            .iter()
            .rev()
            .map(|&(e, forward)| (e, !forward))
            .collect()
    }

    /// No triangle of the mesh is a sliver without area.
    fn assert_no_flat_triangles(m: &Mesh, what: &str) {
        for i in 0..m.triangle_count() {
            let [a, b, c] = m.triangle(i).unwrap();
            assert!(
                a != b && b != c && c != a,
                "{what}: triangle {i} has no area"
            );
        }
    }

    #[test]
    fn bilinear_patch_is_two_triangles_with_the_exact_area() {
        // A parallelogram as a B-spline surface of degree 1 by 1: u runs
        // from the first corner to the second, v from the first to the
        // fourth.
        const CORNERS: [[f64; 3]; 4] = [
            [0.0, 0.0, 0.0],
            [40.0, 0.0, 10.0],
            [50.0, 30.0, 10.0],
            [10.0, 30.0, 0.0],
        ];
        let (du, dv) = (DVec3::new(40.0, 0.0, 10.0), DVec3::new(10.0, 30.0, 0.0));
        let patch = |same_sense: bool| {
            let mut w = Writer::new();
            w.mm_context();
            let surface = w.bspline_surface(
                (1, 1),
                &[vec![CORNERS[0], CORNERS[3]], vec![CORNERS[1], CORNERS[2]]],
                None,
                LINEAR,
                LINEAR,
            );
            let v: Vec<(u64, [f64; 3])> = CORNERS.iter().map(|&p| (w.vertex(p), p)).collect();
            let e: Vec<(u64, bool)> = (0..4)
                .map(|k| (w.line_edge(v[k], v[(k + 1) % 4]), true))
                .collect();
            let lp = w.edge_loop(&e);
            let bound = w.bound(lp, true);
            let face = w.face(&[bound], surface, same_sense);
            w.add(&format!("OPEN_SHELL('',(#{face}))"));
            one_face(w)
        };
        let part = patch(true);
        assert_eq!(part.faces, 1);
        // Flat: nothing is refined, and the corners are the file's own.
        assert_eq!(part.mesh.triangle_count(), 2);
        let mut corners: Vec<[f32; 3]> =
            part.mesh.positions().iter().map(|p| p.to_array()).collect();
        corners.sort_by(|p, q| p.partial_cmp(q).unwrap());
        assert_eq!(
            corners,
            vec![
                [0.0, 0.0, 0.0],
                [10.0, 30.0, 0.0],
                [40.0, 0.0, 10.0],
                [50.0, 30.0, 10.0]
            ]
        );
        let exact = du.cross(dv).length();
        assert!(
            (area(&part.mesh) - exact).abs() < 1e-9,
            "{}",
            area(&part.mesh)
        );
        assert_eq!(part.mesh.outline().unwrap().len(), 4);
        // The face looks along ∂u × ∂v, and the other way when the file
        // says its sense opposes the surface's.
        for (part, way) in [(&part, 1.0), (&patch(false), -1.0)] {
            assert_eq!(part.mesh.triangle_count(), 2);
            for n in part.mesh.face_normals() {
                assert!(n.as_dvec3().dot(du.cross(dv)) * way > 0.0, "way {way}");
            }
        }
    }

    #[test]
    #[allow(clippy::print_stderr)] // the time it took, for the progress log
    fn plasma_plate_with_spline_hole_walls_reads_exactly() {
        for style in [HoleStyle::SplineSeam, HoleStyle::SplineBand] {
            let mut plate = plasma_plate();
            plate.style = style;
            let text = plate_step(&plate);
            let started = std::time::Instant::now();
            let part = read(&text).unwrap();
            let took = started.elapsed();
            assert!(part.skipped.is_empty(), "{style:?}: {:?}", part.skipped);
            assert!(part.notes.is_empty(), "{style:?}: {:?}", part.notes);
            assert_eq!(part.mm_per_unit, 1.0);
            assert_eq!(part.faces, 10, "{style:?}");
            // Each hole's two rims, exactly as written in the file: the
            // rims are CIRCLEs whatever the wall is.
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
            assert_no_flat_triangles(&part.mesh, &format!("{style:?}"));
            // The volume bounds of the plate with cylinder walls.
            let exact = 300.0 * 200.0 * 10.0 - 4.0 * PI * 15.0 * 15.0 * 10.0;
            let v = signed_volume(&part.mesh);
            assert!(
                v > exact && v < exact + 150.0,
                "{style:?}: volume {v}, exact {exact}"
            );
            let b = part.mesh.bounds().unwrap();
            assert_eq!((b.min, b.max), (Vec3::ZERO, Vec3::new(300.0, 200.0, 10.0)));
            // Every vertex of a hole lies on its cylinder, the ones the
            // wall was refined with included.
            let pos = part.mesh.positions();
            for &(cx, cy, dia) in &plate.holes {
                for p in pos {
                    let d = (f64::from(p.x) - cx).hypot(f64::from(p.y) - cy);
                    assert!(
                        d > dia || (d - dia / 2.0).abs() < 1e-4,
                        "{style:?}: hole vertex at radius {d}"
                    );
                }
            }
            // The outline is the real edges: the box's 4 vertical edges,
            // and no seam line down a spline wall.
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
            assert_eq!(vertical, 4, "{style:?}");
            // As lean as the plate with cylinder walls: each wall a strip
            // between its rims, with nothing added inside.
            let n = part.mesh.triangle_count();
            assert!(n <= 700, "{style:?}: {n} triangles");
            eprintln!("timing: plate with {style:?} walls read in {took:?} ({n} triangles)");
        }
    }

    /// The pillow's top built from the sample's numbers, not through the
    /// reader; its control points sit at the Greville abscissae.
    fn pillow_top() -> NurbsSurface {
        let knots = |(mults, knots): (&[usize], &[f64])| {
            let mults: Vec<i64> = mults.iter().map(|&m| i64::try_from(m).unwrap()).collect();
            let count = mults.iter().sum::<i64>() - 4;
            Knots::from_multiplicities(3, usize::try_from(count).unwrap(), &mults, knots).unwrap()
        };
        let ku = knots((&PILLOW_KNOTS_U.0, &PILLOW_KNOTS_U.1));
        let kv = knots((&PILLOW_KNOTS_V.0, &PILLOW_KNOTS_V.1));
        let greville = |k: &Knots| -> Vec<f64> {
            let t = k.expanded();
            (0..k.count())
                .map(|i| (t[i + 1] + t[i + 2] + t[i + 3]) / 3.0)
                .collect()
        };
        let (gu, gv) = (greville(&ku), greville(&kv));
        let mut points = Vec::new();
        for (i, row) in PILLOW_HEIGHTS.iter().enumerate() {
            for (j, &z) in row.iter().enumerate() {
                points.push(DVec3::new(PILLOW_SIDE * gu[i], PILLOW_SIDE * gv[j], z));
            }
        }
        NurbsSurface::new(ku, kv, points, None).unwrap()
    }

    #[test]
    #[allow(clippy::print_stderr)] // the time it took, for the progress log
    fn pillow_volume_matches_the_exact_integral() {
        let side = PILLOW_SIDE;
        let top = pillow_top();
        // The volume under the top: side² · Σ z(i, j) · I(i) · J(j), where
        // I(i) is the integral of basis function i over the range,
        // (t[i + d + 1] − t[i]) / (d + 1).
        let integrals = |k: &Knots| -> Vec<f64> {
            let t = k.expanded();
            (0..k.count()).map(|i| (t[i + 4] - t[i]) / 4.0).collect()
        };
        let (iu, iv) = (integrals(top.knots().0), integrals(top.knots().1));
        let mut exact = 0.0;
        for (i, row) in PILLOW_HEIGHTS.iter().enumerate() {
            for (j, &z) in row.iter().enumerate() {
                exact += side * side * z * iu[i] * iv[j];
            }
        }
        // That formula is a textbook one, not from an opened source: the
        // same volume by summing the surface's height over a fine grid.
        let cells = 400;
        let mut summed = 0.0;
        for i in 0..cells {
            for j in 0..cells {
                let uv = DVec2::new(f64::from(i) + 0.5, f64::from(j) + 0.5) / f64::from(cells);
                summed += top.eval(uv).z;
            }
        }
        summed *= side * side / f64::from(cells * cells);
        assert!(
            (summed - exact).abs() < 1e-4 * exact,
            "{summed} against {exact}"
        );

        let text = pillow_step();
        let started = std::time::Instant::now();
        let part = read(&text).unwrap();
        let took = started.elapsed();
        assert!(part.skipped.is_empty(), "{:?}", part.skipped);
        assert!(part.notes.is_empty(), "{:?}", part.notes);
        assert_eq!(part.faces, 6);
        assert!(part.circles.is_empty());
        assert_watertight(&part.mesh, "pillow");
        assert_no_flat_triangles(&part.mesh, "pillow");
        // Outward, and the top within the chord tolerance of the surface
        // on average over the footprint.
        let v = signed_volume(&part.mesh);
        assert!(
            (v - exact).abs() <= side * side * CHORD_TOL_MM,
            "volume {v}, exact {exact}"
        );
        let b = part.mesh.bounds().unwrap();
        assert_eq!(b.min, Vec3::ZERO);
        assert_eq!((b.max.x, b.max.y), (100.0, 100.0));
        eprintln!(
            "timing: pillow read in {took:?} ({} triangles)",
            part.mesh.triangle_count()
        );

        // The top face as the tessellator leaves it, in f64: every vertex
        // is the surface's own point above its (x, y) — on the top x is
        // side · u and y is side · v.
        let ex = part21::parse(&text).unwrap();
        let mut r = spline_reader(&ex, 1.0);
        let face = ex
            .ids_of("ADVANCED_FACE")
            .find(|&f| {
                let surface = reference(ex.record(f).unwrap(), 2).unwrap();
                r.is_a(surface, "B_SPLINE_SURFACE_WITH_KNOTS")
            })
            .unwrap();
        let fm = r.face(face).unwrap();
        assert_eq!(fm.forced, 0);
        let mut inside = 0;
        for p in &fm.positions {
            let on = top.eval(DVec2::new(p.x / side, p.y / side));
            assert!(p.distance(on) <= 1e-9, "{p} is {} mm off", p.distance(on));
            if p.x > 0.0 && p.x < side && p.y > 0.0 && p.y < side {
                inside += 1;
            }
        }
        assert!(inside > 50, "only {inside} vertices inside the top");
        // Refined where it bends: the middle of every triangle is close
        // to the surface, and every triangle looks up.
        for t in &fm.triangles {
            let [a, c, d] = t.map(|i| fm.positions[i as usize]);
            let mid = (a + c + d) / 3.0;
            let on = top.eval(DVec2::new(mid.x / side, mid.y / side));
            assert!(
                (mid.z - on.z).abs() <= 4.0 * CHORD_TOL_MM,
                "{mid} against {on}"
            );
            assert!(
                (c - a).cross(d - a).z > 0.0,
                "a triangle of the top looks down"
            );
        }
    }

    #[test]
    fn the_same_file_reads_to_the_same_mesh_every_time() {
        // Curved faces are refined with the help of hash maps, whose order
        // differs from one map to the next: the result must not.
        let mut plate = plasma_plate();
        plate.style = HoleStyle::SplineBand;
        for text in [
            pillow_step(),
            plate_step(&plate),
            plate_step(&plasma_plate()),
        ] {
            let first = read(&text).unwrap();
            for again in 0..6 {
                assert_eq!(read(&text).unwrap(), first, "read {again} differs");
            }
        }
    }

    /// A cone of base radius 10 (in z = 0) and height 12 about +z, as a
    /// B-spline surface: the nine-point circle round the axis in u, and
    /// straight in v from the base to the tip, where the whole row is one
    /// point. Its normal ∂u × ∂v points away from the axis.
    fn spline_cone(w: &mut Writer) -> u64 {
        let points: Vec<Vec<[f64; 3]>> = RING_XY
            .iter()
            .map(|[x, y]| vec![[10.0 * x, 10.0 * y, 0.0], [0.0, 0.0, 12.0]])
            .collect();
        let weights: Vec<Vec<f64>> = RING_WEIGHTS.iter().map(|&x| vec![x, x]).collect();
        w.bspline_surface((2, 1), &points, Some(&weights), RING_KNOTS, LINEAR)
    }

    /// How the tip of the cone is written.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Tip {
        /// One face bounded by the base circle alone.
        Bare,
        /// The same with a vertex loop at the tip.
        VertexLoop,
        /// One face with a seam line from the base to the tip.
        Seam,
        /// Two half faces, each bounded by half the base circle and two
        /// lines to the tip.
        Halves,
    }

    /// The cone of [`spline_cone`]. `solid`: closed by its base disc and
    /// facing out; else only the cone's faces, facing the axis (the wall
    /// of a conical pit), their loops run the other way. Returns the file
    /// and the cone's faces.
    fn cone(tip: Tip, solid: bool) -> (String, Vec<u64>) {
        cone_with_tip_at(tip, solid, [0.0, 0.0, 12.0], None)
    }

    /// [`cone`] with the vertex of its tip written at `tip_at` (the
    /// surface's own tip stays at z = 12), in a file that states the
    /// distance uncertainty `stated` (mm; `None`: the writer's own
    /// context, which states a ten-thousandth of a micrometre).
    fn cone_with_tip_at(
        tip: Tip,
        solid: bool,
        tip_at: [f64; 3],
        stated: Option<f64>,
    ) -> (String, Vec<u64>) {
        cone_file(spline_cone, tip, solid, tip_at, stated)
    }

    /// The cone of base radius 10 (in z = 0) and height 12 about +z of
    /// [`spline_cone`], as an analytic `CONICAL_SURFACE`: its axis points
    /// down from the base centre, so the radius shrinks to the tip at
    /// z = 12. Its normal points away from the axis, as the spline's does.
    fn analytic_cone(w: &mut Writer) -> u64 {
        let pl = w.placement([0.0; 3], [0.0, 0.0, -1.0], [1.0, 0.0, 0.0]);
        let semi_angle = (10.0_f64 / 12.0).atan();
        w.add(&format!("CONICAL_SURFACE('',#{pl},10.0,{semi_angle:?})"))
    }

    /// [`cone_with_tip_at`] on the cone `surface` writes.
    fn cone_file(
        surface: fn(&mut Writer) -> u64,
        tip: Tip,
        solid: bool,
        tip_at: [f64; 3],
        stated: Option<f64>,
    ) -> (String, Vec<u64>) {
        let mut w = Writer::new();
        match stated {
            Some(stated) => stated_context(&mut w, stated),
            None => {
                w.mm_context();
            }
        }
        let surface = surface(&mut w);
        let rim = circle(&mut w, 0.0, 10.0);
        let start = (w.vertex([10.0, 0.0, 0.0]), [10.0, 0.0, 0.0]);
        let apex = (w.vertex(tip_at), tip_at);
        // The loops of each cone face as a solid has them, and the base's.
        let (cone_loops, base_loop): (Vec<EdgeLoop>, EdgeLoop) = match tip {
            Tip::Halves => {
                let far = (w.vertex([-10.0, 0.0, 0.0]), [-10.0, 0.0, 0.0]);
                let front = w.arc_edge(start.0, far.0, rim);
                let back = w.arc_edge(far.0, start.0, rim);
                let (up, far_up) = (w.line_edge(start, apex), w.line_edge(far, apex));
                (
                    vec![
                        vec![(front, true), (far_up, true), (up, false)],
                        vec![(back, true), (up, true), (far_up, false)],
                    ],
                    vec![(back, false), (front, false)],
                )
            }
            Tip::Seam => {
                let round = w.arc_edge(start.0, start.0, rim);
                let seam = w.line_edge(start, apex);
                (
                    vec![vec![(round, true), (seam, true), (seam, false)]],
                    vec![(round, false)],
                )
            }
            Tip::Bare | Tip::VertexLoop => {
                let round = w.arc_edge(start.0, start.0, rim);
                (vec![vec![(round, true)]], vec![(round, false)])
            }
        };
        let mut faces = Vec::new();
        for edges in &cone_loops {
            let edges = if solid {
                edges.clone()
            } else {
                backwards(edges)
            };
            let lp = w.edge_loop(&edges);
            let mut bounds = vec![w.bound(lp, true)];
            if tip == Tip::VertexLoop {
                let at_tip = w.add(&format!("VERTEX_LOOP('',#{})", apex.0));
                bounds.push(w.bound(at_tip, false));
            }
            faces.push(w.face(&bounds, surface, solid));
        }
        let cone_faces = faces.clone();
        if solid {
            let plane = level(&mut w, 0.0);
            let lp = w.edge_loop(&base_loop);
            let bound = w.bound(lp, true);
            faces.push(w.face(&[bound], plane, false));
            closed_shell(&mut w, &faces);
        } else {
            let list: Vec<String> = faces.iter().map(|f| format!("#{f}")).collect();
            w.add(&format!("OPEN_SHELL('',({}))", list.join(",")));
        }
        (w.finish(), cone_faces)
    }

    /// Every vertex lies on the cone of [`spline_cone`].
    fn assert_on_cone(m: &Mesh, what: &str) {
        for p in m.positions() {
            let rho = f64::from(p.x).hypot(f64::from(p.y));
            let want = 10.0 * (1.0 - f64::from(p.z) / 12.0);
            assert!((rho - want).abs() < 1e-4, "{what}: {p} is off the cone");
            assert!(
                (0.0..=12.0).contains(&p.z),
                "{what}: {p} is outside the cone"
            );
        }
    }

    #[test]
    fn spline_cone_cap_closes_at_its_pole() {
        let apex = Vec3::new(0.0, 0.0, 12.0);
        let exact = PI * 100.0 * 12.0 / 3.0;
        let mut solids = Vec::new();
        for tip in [Tip::Bare, Tip::VertexLoop, Tip::Seam, Tip::Halves] {
            let (text, _) = cone(tip, true);
            let part = read(&text).unwrap();
            let what = format!("{tip:?}");
            assert!(part.skipped.is_empty(), "{what}: {:?}", part.skipped);
            assert!(part.notes.is_empty(), "{what}: {:?}", part.notes);
            assert_eq!(part.faces, if tip == Tip::Halves { 3 } else { 2 }, "{what}");
            assert_eq!(part.circles.len(), 1, "{what}");
            assert!(part.mesh.positions().contains(&apex), "{what}: no tip");
            assert_on_cone(&part.mesh, &what);
            // Closed at the tip with no sliver left there, facing out; its
            // vertices lie on the cone, so it is a little smaller.
            assert_watertight(&part.mesh, &what);
            assert_no_flat_triangles(&part.mesh, &what);
            let v = signed_volume(&part.mesh);
            assert!(
                v < exact && v > exact - 15.0,
                "{what}: volume {v} of {exact}"
            );
            // A fan from the base to the tip (a cone is straight that
            // way), not a cascade of small triangles round the tip.
            let n = part.mesh.triangle_count();
            assert!(n <= 100, "{what}: {n} triangles");
            solids.push(part);
        }
        // The vertex loop only says which end the face closes at; here the
        // face's own sense says the same.
        assert_eq!(solids[0].mesh, solids[1].mesh);

        // The same cone seen from inside (a conical pit): each face runs
        // its boundary the other way and looks at the axis.
        let area_exact = PI * 10.0 * 10.0_f64.hypot(12.0);
        for tip in [Tip::Bare, Tip::VertexLoop, Tip::Seam, Tip::Halves] {
            let (text, _) = cone(tip, false);
            let part = read(&text).unwrap();
            let what = format!("{tip:?} from inside");
            assert!(part.skipped.is_empty(), "{what}: {:?}", part.skipped);
            assert!(part.mesh.positions().contains(&apex), "{what}: no tip");
            assert_on_cone(&part.mesh, &what);
            assert_no_flat_triangles(&part.mesh, &what);
            let got = area(&part.mesh);
            assert!(
                got < area_exact && got > area_exact - 6.0,
                "{what}: area {got} of {area_exact}"
            );
            let m = &part.mesh;
            for (i, n) in m.face_normals().iter().enumerate() {
                let c = m.triangle(i).unwrap().iter().copied().sum::<Vec3>() / 3.0;
                let out = Vec3::new(c.x, c.y, 0.0).normalize_or_zero() * 12.0 + Vec3::Z * 10.0;
                assert!(
                    n.dot(out) < 0.0,
                    "{what}: triangle {i} looks away from the axis"
                );
            }
        }

        // Each half face covers its own half, whichever way it looks: the
        // way round the tip is taken from the face's sense, not guessed.
        for solid in [true, false] {
            let (text, faces) = cone(Tip::Halves, solid);
            let ex = part21::parse(&text).unwrap();
            let mut r = spline_reader(&ex, 1.0);
            for (face, side) in faces.iter().zip([1.0, -1.0]) {
                let fm = r.face(*face).unwrap();
                assert!(fm.positions.len() > 20);
                for p in &fm.positions {
                    assert!(
                        p.y * side >= -1e-9,
                        "solid {solid}: {p} is in the other half"
                    );
                }
            }
        }
    }

    /// An analytic cone whose boundary passes through its apex as a vertex
    /// (two half faces meeting along lines to the tip, or one face with a
    /// seam line to it), as real exporter files write it (NIST ctc_05,
    /// package M2-c7): no forced ear, no sliver, closed and facing out.
    #[test]
    fn analytic_cone_boundary_through_its_apex_reads_cleanly() {
        let apex = Vec3::new(0.0, 0.0, 12.0);
        let exact = PI * 100.0 * 12.0 / 3.0;
        for tip in [Tip::Bare, Tip::VertexLoop, Tip::Seam, Tip::Halves] {
            let (text, _) = cone_file(analytic_cone, tip, true, [0.0, 0.0, 12.0], None);
            let part = read(&text).unwrap();
            let what = format!("analytic {tip:?}");
            assert!(part.skipped.is_empty(), "{what}: {:?}", part.skipped);
            assert!(part.notes.is_empty(), "{what}: {:?}", part.notes);
            assert_eq!(part.faces, if tip == Tip::Halves { 3 } else { 2 }, "{what}");
            assert!(part.mesh.positions().contains(&apex), "{what}: no tip");
            assert_on_cone(&part.mesh, &what);
            assert_watertight(&part.mesh, &what);
            assert_no_flat_triangles(&part.mesh, &what);
            let v = signed_volume(&part.mesh);
            assert!(
                v < exact && v > exact - 15.0,
                "{what}: volume {v} of {exact}"
            );
        }
        // Seen from inside: the loops run the other way, the faces look at
        // the axis, and each half still covers its own half.
        let area_exact = PI * 10.0 * 10.0_f64.hypot(12.0);
        for tip in [Tip::Seam, Tip::Halves] {
            let (text, faces) = cone_file(analytic_cone, tip, false, [0.0, 0.0, 12.0], None);
            let part = read(&text).unwrap();
            let what = format!("analytic {tip:?} from inside");
            assert!(part.notes.is_empty(), "{what}: {:?}", part.notes);
            assert_no_flat_triangles(&part.mesh, &what);
            let got = area(&part.mesh);
            assert!(
                got < area_exact && got > area_exact - 6.0,
                "{what}: area {got} of {area_exact}"
            );
            let m = &part.mesh;
            for (i, n) in m.face_normals().iter().enumerate() {
                let c = m.triangle(i).unwrap().iter().copied().sum::<Vec3>() / 3.0;
                let out = Vec3::new(c.x, c.y, 0.0).normalize_or_zero() * 12.0 + Vec3::Z * 10.0;
                assert!(
                    n.dot(out) < 0.0,
                    "{what}: triangle {i} looks away from the axis"
                );
            }
            if tip == Tip::Halves {
                let ex = part21::parse(&text).unwrap();
                let mut r = spline_reader(&ex, 1.0);
                for (face, side) in faces.iter().zip([1.0, -1.0]) {
                    let fm = r.face(*face).unwrap();
                    assert_eq!(fm.forced, 0, "{what}");
                    for p in &fm.positions {
                        assert!(p.y * side >= -1e-9, "{what}: {p} is in the other half");
                    }
                }
            }
        }
    }

    #[test]
    fn pole_outline_has_no_zero_length_segment() {
        let apex = Vec3::new(0.0, 0.0, 12.0);
        for (tip, lines) in [(Tip::Halves, 2), (Tip::Seam, 0), (Tip::Bare, 0)] {
            for solid in [true, false] {
                let part = read(&cone(tip, solid).0).unwrap();
                let pos = part.mesh.positions();
                let outline = part.mesh.outline().unwrap();
                let mut at_tip = 0;
                for [a, b] in outline {
                    let (p, q) = (pos[*a as usize], pos[*b as usize]);
                    assert_ne!(p, q, "{tip:?}: an outline segment from {p} to itself");
                    if p == apex || q == apex {
                        at_tip += 1;
                    }
                }
                // Drawn to the tip: the two straight edges of the half
                // faces, one segment each. A seam is no edge, and the
                // collapsed side of the surface is none either.
                assert_eq!(at_tip, lines, "{tip:?}, solid {solid}");
                // The base circle is drawn once, whole.
                let on_base = outline
                    .iter()
                    .filter(|[a, b]| pos[*a as usize].z == 0.0 && pos[*b as usize].z == 0.0)
                    .count();
                assert!(on_base >= 32, "{tip:?}: {on_base} segments round the base");
                assert_eq!(outline.len(), on_base + lines, "{tip:?}, solid {solid}");
            }
        }
    }

    #[test]
    fn a_boundary_through_a_pole_gets_the_collapsed_side() {
        // The cone with a seam: its one loop runs round the base, up the
        // seam to the tip and down it again.
        let tip_at = DVec3::new(0.0, 0.0, 12.0);
        for solid in [true, false] {
            let (text, faces) = cone(Tip::Seam, solid);
            let ex = part21::parse(&text).unwrap();
            let mut r = spline_reader(&ex, 1.0);
            let rec = ex.record(faces[0]).unwrap().clone();
            let (surface, _) = r.surface(reference(&rec, 2).unwrap()).unwrap();
            let loops = r.loops(list(&rec, 1)).unwrap();
            let points = &loops[0].points;
            let sense = if solid { 1.0 } else { -1.0 };
            let l = unwrap_loop(&surface, points, sense, r.tol).unwrap();
            // In the parameter plane it is the whole range, once round its
            // four sides — not a loop that winds round u.
            assert_eq!(l.turns, (0, 0), "solid {solid}");
            assert!(
                (signed_area(&l.uv) - sense).abs() < 1e-9,
                "solid {solid}: area {}",
                signed_area(&l.uv)
            );
            // The tip is one point of the loop and a whole side of the
            // polygon: entries all along v = 1, one above each sample of
            // the base. Every other point has its one entry.
            let tip_point = points.iter().position(|p| p.p == tip_at).unwrap();
            let tip: Vec<DVec2> =
                l.uv.iter()
                    .zip(&l.point_of)
                    .filter(|(_, k)| **k == tip_point)
                    .map(|(uv, _)| *uv)
                    .collect();
            assert!(tip.len() > 30, "{} entries at the tip", tip.len());
            assert!(tip.iter().all(|uv| uv.y == 1.0));
            for k in (0..points.len()).filter(|k| *k != tip_point) {
                assert_eq!(
                    l.point_of.iter().filter(|p| **p == k).count(),
                    1,
                    "point {k}"
                );
            }
            // The face lies to the left of its boundary seen from its
            // front: a face looking out passes the tip with u falling
            // from 1 to 0, one looking in with u growing.
            let (first, last) = (tip[0].x, tip[tip.len() - 1].x);
            assert!(
                (last - first + sense).abs() < 1e-9,
                "solid {solid}: {first} to {last}"
            );
            assert!(tip.windows(2).all(|w| (w[1].x - w[0].x) * sense < 0.0));
        }
    }

    #[test]
    fn a_small_rim_next_to_a_pole_is_not_taken_for_the_pole() {
        // The cone from its base up to a rim of radius 0.3 mm, 0.36 mm
        // under the tip: every point of that rim is 0.47 mm from the tip.
        // In a file that states an uncertainty of 0.3 mm a point up to
        // 0.6 mm off the surface still lies on it — but the rim lies
        // exactly on the surface, and it is not the tip.
        let (r, z) = (0.3, 12.0 * (1.0 - 0.03));
        let frustum = |stated: f64| {
            let mut w = Writer::new();
            stated_context(&mut w, stated);
            let surface = spline_cone(&mut w);
            let (low, high) = (circle(&mut w, 0.0, 10.0), circle(&mut w, z, r));
            let (v0, v1) = (w.vertex([10.0, 0.0, 0.0]), w.vertex([r, 0.0, z]));
            let (e0, e1) = (w.arc_edge(v0, v0, low), w.arc_edge(v1, v1, high));
            let (l0, l1) = (w.edge_loop(&[(e0, true)]), w.edge_loop(&[(e1, false)]));
            let bounds = [w.bound(l0, true), w.bound(l1, false)];
            let face = w.face(&bounds, surface, true);
            w.add(&format!("OPEN_SHELL('',(#{face}))"));
            read(&w.finish())
        };
        let exact = PI * (10.0 + r) * (10.0 - r).hypot(z);
        let mut read_as = Vec::new();
        for stated in [1e-7, 0.3] {
            let part = match frustum(stated) {
                Ok(part) => part,
                Err(e) => panic!("stating {stated} mm: {e:?}"),
            };
            let what = format!("stating {stated} mm");
            assert!(part.skipped.is_empty(), "{what}: {:?}", part.skipped);
            assert_eq!(part.faces, 1, "{what}");
            assert_eq!(part.circles.len(), 2, "{what}");
            // On the cone, and none of it above the rim.
            assert_on_cone(&part.mesh, &what);
            let top = part
                .mesh
                .positions()
                .iter()
                .map(|p| f64::from(p.z))
                .fold(0.0, f64::max);
            assert!((top - z).abs() < 1e-5, "{what}: reaches up to z = {top}");
            let got = area(&part.mesh);
            assert!(
                got < exact && got > exact - 6.0,
                "{what}: area {got} of {exact}"
            );
            read_as.push(part);
        }
        // What the file states about its accuracy decides whether a point
        // lies on the surface, not where on it.
        assert_eq!(read_as[0].mesh, read_as[1].mesh);

        // The same in the parameter plane: with a tolerance of 0.6 mm the
        // rim is a loop once round u, a little under the tip's side, with
        // no entry on that side.
        let mut w = Writer::new();
        stated_context(&mut w, 0.3);
        let surface = spline_cone(&mut w);
        let high = circle(&mut w, z, r);
        let v1 = w.vertex([r, 0.0, z]);
        let e1 = w.arc_edge(v1, v1, high);
        let lp = w.edge_loop(&[(e1, true)]);
        let bound = w.bound(lp, true);
        let face = w.face(&[bound], surface, true);
        w.add(&format!("OPEN_SHELL('',(#{face}))"));
        let ex = part21::parse(&w.finish()).unwrap();
        let mut reader = spline_reader(&ex, 1.0);
        assert!((reader.tol - 0.6).abs() < 1e-12, "tolerance {}", reader.tol);
        let rec = ex.record(face).unwrap().clone();
        let (surface, _) = reader.surface(reference(&rec, 2).unwrap()).unwrap();
        let loops = reader.loops(list(&rec, 1)).unwrap();
        let l = unwrap_loop(&surface, &loops[0].points, 1.0, reader.tol).unwrap();
        assert_eq!(l.turns, (1, 0));
        assert_eq!(l.uv.len(), loops[0].points.len());
        for uv in &l.uv {
            assert!((uv.y - 0.97).abs() < 1e-9, "v = {}", uv.y);
        }
    }

    #[test]
    fn a_tip_vertex_a_little_off_the_pole_still_is_the_pole() {
        // A file writes a vertex only as exactly as it says it does. The
        // vertex at the tip of the cone 5 µm beside the surface's own tip
        // (in a file that claims better), and in a file that states
        // 0.05 mm: 0.03 mm beyond the tip, and 0.05 mm under it, inside
        // the cone, where the wall is 0.032 mm away. It is the tip all the
        // same — the boundary passes the pole there, and the face is the
        // whole cone.
        let exact = PI * 100.0 * 12.0 / 3.0;
        for (tip_at, stated) in [
            ([0.004, 0.003, 12.0], None),
            ([0.0, 0.0, 12.03], Some(0.05)),
            ([0.0, 0.0, 11.95], Some(0.05)),
        ] {
            #[allow(clippy::cast_possible_truncation)]
            let written = Vec3::from_array(tip_at.map(|x| x as f32));
            for tip in [Tip::Seam, Tip::Halves] {
                let what = format!("{tip:?} with its tip at {tip_at:?}");
                let (text, _) = cone_with_tip_at(tip, true, tip_at, stated);
                let part = read(&text).unwrap();
                assert!(part.skipped.is_empty(), "{what}: {:?}", part.skipped);
                assert_eq!(part.faces, if tip == Tip::Halves { 3 } else { 2 }, "{what}");
                // The vertex as the file has it; the rest on the cone.
                let pos = part.mesh.positions();
                assert!(pos.contains(&written), "{what}: no tip");
                for p in pos.iter().filter(|p| **p != written) {
                    let rho = f64::from(p.x).hypot(f64::from(p.y));
                    let want = 10.0 * (1.0 - f64::from(p.z) / 12.0);
                    assert!((rho - want).abs() < 1e-4, "{what}: {p} is off the cone");
                }
                assert_watertight(&part.mesh, &what);
                assert_no_flat_triangles(&part.mesh, &what);
                let v = signed_volume(&part.mesh);
                assert!(
                    v < exact + 1.0 && v > exact - 15.0,
                    "{what}: volume {v} of {exact}"
                );
                let n = part.mesh.triangle_count();
                assert!(n <= 100, "{what}: {n} triangles");
            }
        }
    }

    #[test]
    fn surface_closed_in_v_only_is_transposed_and_faces_out() {
        // A round bar of radius 10 and height 20. `around_v`: its wall is
        // written with the circle in v and the axis in u, so the surface
        // closes in v only and its normal ∂u × ∂v points at the axis; the
        // wall face then opposes it (same_sense false).
        let bar = |around_v: bool| {
            let mut w = Writer::new();
            w.mm_context();
            let wall = if around_v {
                let points: Vec<Vec<[f64; 3]>> = [0.0, 20.0]
                    .iter()
                    .map(|&z| {
                        RING_XY
                            .iter()
                            .map(|[x, y]| [10.0 * x, 10.0 * y, z])
                            .collect()
                    })
                    .collect();
                let weights = vec![RING_WEIGHTS.to_vec(); 2];
                w.bspline_surface((1, 2), &points, Some(&weights), LINEAR, RING_KNOTS)
            } else {
                w.spline_wall([0.0, 0.0], 10.0, (0.0, 20.0))
            };
            let (low, high) = (circle(&mut w, 0.0, 10.0), circle(&mut w, 20.0, 10.0));
            let (v0, v1) = (w.vertex([10.0, 0.0, 0.0]), w.vertex([10.0, 0.0, 20.0]));
            let (e0, e1) = (w.arc_edge(v0, v0, low), w.arc_edge(v1, v1, high));
            let (l0, l1) = (w.edge_loop(&[(e0, true)]), w.edge_loop(&[(e1, false)]));
            let bounds = [w.bound(l0, true), w.bound(l1, false)];
            let side = w.face(&bounds, wall, !around_v);
            let top_plane = level(&mut w, 20.0);
            let lp = w.edge_loop(&[(e1, true)]);
            let bound = w.bound(lp, true);
            let top = w.face(&[bound], top_plane, true);
            let bottom_plane = level(&mut w, 0.0);
            let lp = w.edge_loop(&[(e0, false)]);
            let bound = w.bound(lp, true);
            let bottom = w.face(&[bound], bottom_plane, false);
            closed_shell(&mut w, &[side, top, bottom]);
            (w.finish(), wall)
        };
        let (text, wall) = bar(true);
        // The reader keeps it with u and v exchanged — the tessellator
        // unrolls a face round u — and turns the face's sense with it.
        let ex = part21::parse(&text).unwrap();
        let r = spline_reader(&ex, 1.0);
        let Ok((Surface::Param(kept), sign)) = r.surface(wall) else {
            panic!("the wall did not read as a spline surface");
        };
        assert_eq!(sign, -1.0);
        assert_eq!(kept.period(), (Some(1.0), None));
        let quarter = kept.eval(DVec2::new(0.25, 0.5));
        assert!((quarter - DVec3::new(0.0, 10.0, 10.0)).length() <= 1e-12);

        let part = read(&text).unwrap();
        assert!(part.skipped.is_empty(), "{:?}", part.skipped);
        assert!(part.notes.is_empty(), "{:?}", part.notes);
        assert_eq!(part.faces, 3);
        assert_watertight(&part.mesh, "bar");
        // Facing out: a positive volume, a little under the cylinder's
        // (the rims are inscribed polygons).
        let exact = PI * 100.0 * 20.0;
        let v = signed_volume(&part.mesh);
        assert!(v < exact && v > exact - 45.0, "volume {v} of {exact}");
        let m = &part.mesh;
        for (i, n) in m.face_normals().iter().enumerate() {
            let c = m.triangle(i).unwrap().iter().copied().sum::<Vec3>() / 3.0;
            if c.z > 0.01 && c.z < 19.99 {
                assert!(n.dot(Vec3::new(c.x, c.y, 0.0)) > 0.0, "wall triangle {i}");
            }
        }
        // The same bar with its wall written the usual way round is the
        // same mesh: the kept surface is that wall.
        let (twin, _) = bar(false);
        assert_eq!(read(&twin).unwrap().mesh, part.mesh);
    }

    #[test]
    fn a_spline_surface_closed_both_ways_is_unrolled_round_u_only() {
        // A ring torus (major radius 20, minor 5) about +z as a B-spline
        // surface: the nine-point circle of the tube, turned round the
        // axis by the nine-point circle again. It closes in u (round the
        // axis) and in v (round the tube).
        let torus = |w: &mut Writer| {
            let points: Vec<Vec<[f64; 3]>> = RING_XY
                .iter()
                .map(|[x, y]| {
                    RING_XY
                        .iter()
                        .map(|[c, s]| {
                            let rho = 20.0 + 5.0 * c;
                            [rho * x, rho * y, 5.0 * s]
                        })
                        .collect()
                })
                .collect();
            let weights: Vec<Vec<f64>> = RING_WEIGHTS
                .iter()
                .map(|a| RING_WEIGHTS.iter().map(|b| a * b).collect())
                .collect();
            w.bspline_surface((2, 2), &points, Some(&weights), RING_KNOTS, RING_KNOTS)
        };
        // One face between two circles: round the axis (`round_axis`) —
        // the outer equator and the top — or round the tube, a quarter of
        // the way round the axis apart.
        let face = |round_axis: bool| {
            let mut w = Writer::new();
            w.mm_context();
            let surface = torus(&mut w);
            let ring = |w: &mut Writer, o: [f64; 3], z: [f64; 3], x: [f64; 3], start: [f64; 3]| {
                let p = w.placement(o, z, x);
                let c = w.add(&format!(
                    "CIRCLE('',#{p},{:?})",
                    (start[0] - o[0]).hypot(start[1] - o[1])
                ));
                let v = w.vertex(start);
                w.arc_edge(v, v, c)
            };
            let (up, x, y) = ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
            let (e0, e1) = if round_axis {
                (
                    ring(&mut w, [0.0; 3], up, x, [25.0, 0.0, 0.0]),
                    ring(&mut w, [0.0, 0.0, 5.0], up, x, [20.0, 0.0, 5.0]),
                )
            } else {
                (
                    ring(
                        &mut w,
                        [20.0, 0.0, 0.0],
                        [0.0, -1.0, 0.0],
                        x,
                        [25.0, 0.0, 0.0],
                    ),
                    ring(&mut w, [0.0, 20.0, 0.0], x, y, [0.0, 25.0, 0.0]),
                )
            };
            let (l0, l1) = (w.edge_loop(&[(e0, true)]), w.edge_loop(&[(e1, false)]));
            let bounds = [w.bound(l0, true), w.bound(l1, false)];
            let f = w.face(&bounds, surface, true);
            w.add(&format!("OPEN_SHELL('',(#{f}))"));
            (w.finish(), surface)
        };
        let (text, surface) = face(true);
        let ex = part21::parse(&text).unwrap();
        let Ok((Surface::Param(s), 1.0)) = spline_reader(&ex, 1.0).surface(surface) else {
            panic!("the torus did not read as a spline surface kept as written");
        };
        assert_eq!(s.period(), (Some(1.0), Some(1.0)));
        // Round the axis: the quarter of the tube from the outer equator
        // up to the top, as on a TOROIDAL_SURFACE.
        let part = read(&text).unwrap();
        assert!(part.skipped.is_empty(), "{:?}", part.skipped);
        assert!(part.notes.is_empty(), "{:?}", part.notes);
        let mut inside = 0;
        for p in part.mesh.positions() {
            let rho = f64::from(p.x).hypot(f64::from(p.y));
            let tube = (rho - 20.0).hypot(f64::from(p.z));
            assert!((tube - 5.0).abs() < 1e-4, "{p} is off the torus");
            assert!(
                rho >= 20.0 - 1e-4 && p.z >= -1e-4,
                "{p} is outside the quarter"
            );
            if p.z > 0.1 && p.z < 4.9 {
                inside += 1;
            }
        }
        assert!(inside > 0, "the tube was not refined");
        // A quarter of the tube's 2π · 5 round a mean radius of about 23.2.
        let got = area(&part.mesh);
        assert!(got > 1100.0 && got < 1160.0, "area {got}");
        // The cut line the band is unrolled along has points of its own:
        // it used to be one straight chord across the quarter tube,
        // 5 · (1 − cos 45°) = 1.46 mm inside it. A B-spline face is refined
        // by its edges' chords, which leaves a triangle's middle up to 4/3
        // of the tolerance off where the surface turns both ways.
        let faces = faces_of(&text);
        let fm = &faces[0].2;
        let worst = farthest_off(fm, |p| ((p.x.hypot(p.y) - 20.0).hypot(p.z) - 5.0).abs());
        assert!(
            worst <= CHORD_TOL_MM * 4.0 / 3.0,
            "a triangle or edge middle {worst} mm off the torus"
        );
        assert_eq!(open_edges(fm), fm.segments.len(), "crack along the cut");
        // Round the tube: only u is unrolled, so this face is named.
        assert_eq!(
            read(&face(false).0),
            Err(StepError::NoSupportedFaces(vec![
                "a face wrapping around the second direction of a surface that closes in both \
                 is not supported"
                    .to_owned()
            ]))
        );
    }

    /// One face on a B-spline wall of radius 15 from z = 0 to 10, between
    /// two `CIRCLE` rims of radius `rim`, the upper one moved `shift` mm
    /// along x; the file states the distance uncertainty `stated` (mm).
    fn wall_between_rims(rim: f64, shift: f64, stated: f64) -> Result<CadPart, StepError> {
        let mut w = Writer::new();
        stated_context(&mut w, stated);
        let wall = w.spline_wall([0.0, 0.0], 15.0, (0.0, 10.0));
        let low = circle(&mut w, 0.0, rim);
        let high = {
            let p = w.placement([shift, 0.0, 10.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]);
            w.add(&format!("CIRCLE('',#{p},{rim:?})"))
        };
        let v0 = w.vertex([rim, 0.0, 0.0]);
        let v1 = w.vertex([rim + shift, 0.0, 10.0]);
        let (e0, e1) = (w.arc_edge(v0, v0, low), w.arc_edge(v1, v1, high));
        let (l0, l1) = (w.edge_loop(&[(e0, true)]), w.edge_loop(&[(e1, false)]));
        let bounds = [w.bound(l0, true), w.bound(l1, false)];
        let face = w.face(&bounds, wall, true);
        w.add(&format!("OPEN_SHELL('',(#{face}))"));
        read(&w.finish())
    }

    #[test]
    fn boundary_off_the_spline_surface_is_reported() {
        let refused =
            |rim: f64, shift: f64, stated: f64| match wall_between_rims(rim, shift, stated) {
                Err(StepError::NoSupportedFaces(why)) => why,
                other => panic!("rim {rim}, shift {shift}, stated {stated}: read as {other:?}"),
            };
        // One rim moved a millimetre: the face is left out, with how far
        // its boundary is off, and nothing is bent to fit.
        assert_eq!(
            refused(15.0, 1.0, 1e-7),
            vec!["its boundary lies 1.000 mm off its surface"]
        );
        // On the surface, and within a hundredth of a millimetre of it —
        // what counts as on it when the file claims better — it reads.
        for rim in [15.0, 15.005] {
            let part = wall_between_rims(rim, 0.0, 1e-7).unwrap();
            assert_eq!(part.faces, 1);
            assert!(part.skipped.is_empty() && part.notes.is_empty());
            let got = area(&part.mesh);
            let exact = TAU * 15.0 * 10.0;
            assert!(
                got < exact + 1.0 && got > exact - 3.0,
                "rim {rim}: area {got}"
            );
        }
        // Farther off, the file's own uncertainty decides: twice it is
        // still on the surface, more is not.
        assert_eq!(
            refused(15.15, 0.0, 1e-7),
            vec!["its boundary lies 0.150 mm off its surface"]
        );
        let part = wall_between_rims(15.15, 0.0, 0.1).unwrap();
        assert_eq!(part.faces, 1);
        assert_eq!(
            refused(15.25, 0.0, 0.1),
            vec!["its boundary lies 0.250 mm off its surface"]
        );
        // Never more than a millimetre, whatever the file states.
        assert_eq!(
            refused(16.5, 0.0, 5.0),
            vec!["its boundary lies 1.500 mm off its surface"]
        );
        assert_eq!(wall_between_rims(15.9, 0.0, 5.0).unwrap().faces, 1);
    }

    #[test]
    fn one_loop_round_a_spline_surface_needs_a_pole_to_close_at() {
        // A wall bounded by one rim only: nothing closes it. With a vertex
        // loop that is at no pole of the surface, the same.
        for with_vertex in [false, true] {
            let mut w = Writer::new();
            w.mm_context();
            let wall = w.spline_wall([0.0, 0.0], 15.0, (0.0, 10.0));
            let rim = circle(&mut w, 0.0, 15.0);
            let v = w.vertex([15.0, 0.0, 0.0]);
            let e = w.arc_edge(v, v, rim);
            let lp = w.edge_loop(&[(e, true)]);
            let mut bounds = vec![w.bound(lp, true)];
            if with_vertex {
                let top = w.vertex([0.0, 0.0, 10.0]);
                let at_top = w.add(&format!("VERTEX_LOOP('',#{top})"));
                bounds.push(w.bound(at_top, false));
            }
            let face = w.face(&bounds, wall, true);
            w.add(&format!("OPEN_SHELL('',(#{face}))"));
            assert_eq!(
                read(&w.finish()),
                Err(StepError::NoSupportedFaces(vec![
                    "a face bounded by one loop around a closed spline surface that does not \
                     close at a pole"
                        .to_owned()
                ])),
                "with a vertex loop: {with_vertex}"
            );
        }
    }

    #[test]
    fn boundary_tolerance_follows_the_files_uncertainty_and_size() {
        let tolerance = |build: &dyn Fn(&mut Writer)| {
            let mut w = Writer::new();
            build(&mut w);
            let ex = part21::parse(&w.finish()).unwrap();
            boundary_tolerance(&ex, 1.0)
        };
        // One context whose uncertainty set holds these (unit, value)s.
        let context_of = |w: &mut Writer, stated: &[(u64, f64)]| {
            let measures: Vec<String> = stated
                .iter()
                .map(|&(unit, value)| {
                    let measure = w.add(&format!(
                        "UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE({}),#{unit},'','')",
                        real(value)
                    ));
                    format!("#{measure}")
                })
                .collect();
            let unit = stated[0].0;
            w.add(&format!(
                "(GEOMETRIC_REPRESENTATION_CONTEXT(3)\
                 GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT(({}))\
                 GLOBAL_UNIT_ASSIGNED_CONTEXT((#{unit}))REPRESENTATION_CONTEXT('',''))",
                measures.join(",")
            ));
        };
        let context = |w: &mut Writer, unit: u64, value: f64| context_of(w, &[(unit, value)]);
        let millimetre =
            |w: &mut Writer| w.add("(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.))");
        // Nothing stated, or a claim finer than a hundredth: a hundredth.
        assert_eq!(tolerance(&|_| {}), 0.01);
        assert_eq!(
            tolerance(&|w| {
                w.mm_context();
            }),
            0.01
        );
        // Twice what the file states, at most a millimetre.
        let stated = |value: f64| {
            tolerance(&|w| {
                let mm = millimetre(w);
                context(w, mm, value);
            })
        };
        assert_eq!(stated(0.1), 0.2);
        assert_eq!(stated(0.4), 0.8);
        assert_eq!(stated(5.0), 1.0);
        // In the uncertainty's own unit: 0.005 inch is 0.127 mm.
        let inch = tolerance(&|w| {
            let mm = millimetre(w);
            let factor = w.add(&format!(
                "LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#{mm})"
            ));
            let dims = w.add("DIMENSIONAL_EXPONENTS(1.,0.,0.,0.,0.,0.,0.)");
            let inch = w.add(&format!(
                "(CONVERSION_BASED_UNIT('INCH',#{factor})LENGTH_UNIT()NAMED_UNIT(#{dims}))"
            ));
            context(w, inch, 0.005);
        });
        assert!((inch - 0.254).abs() < 1e-12, "{inch}");
        // Several contexts: the most lenient. An angle's uncertainty is
        // not a distance.
        assert_eq!(
            tolerance(&|w| {
                let mm = millimetre(w);
                context(w, mm, 0.000_001);
                context(w, mm, 0.01);
                let rad = w.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
                context(w, rad, 0.3);
            }),
            0.02
        );
        // One context that states several distances means the smallest of
        // them, in whatever order and unit they come; only between
        // contexts the most lenient one counts.
        assert_eq!(
            tolerance(&|w| {
                let mm = millimetre(w);
                let rad = w.add("(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.))");
                context_of(w, &[(mm, 0.5), (rad, 0.001), (mm, 0.04), (mm, 0.2)]);
            }),
            0.08
        );
        assert_eq!(
            tolerance(&|w| {
                let mm = millimetre(w);
                context_of(w, &[(mm, 0.5), (mm, 0.001)]);
                context_of(w, &[(mm, 0.03), (mm, 0.4)]);
            }),
            0.06
        );
        // A very large part: a millionth of its size.
        let big = tolerance(&|w| {
            w.point([0.0; 3]);
            w.point([30_000.0, 40_000.0, 0.0]);
        });
        assert!((big - 0.05).abs() < 1e-12, "{big}");
    }

    #[test]
    fn bezier_and_quasi_uniform_patches_read_like_their_knotted_twin() {
        // One bicubic Bézier patch over a 30 mm square: flat rims, a bump
        // inside. Its knots are 0 and 1, four times each — which is what
        // the Bézier and the quasi-uniform kinds stand for when there are
        // four control points a side.
        const BUMP: [[f64; 4]; 4] = [
            [0.0, 0.0, 0.0, 0.0],
            [0.0, 9.0, 6.0, 0.0],
            [0.0, 6.0, 12.0, 0.0],
            [0.0, 0.0, 0.0, 0.0],
        ];
        const AT: [f64; 4] = [0.0, 10.0, 20.0, 30.0];
        let patch = |surface_of: &dyn Fn(&mut Writer, &Grid) -> u64| {
            let mut w = Writer::new();
            w.mm_context();
            let grid: Vec<Vec<[f64; 3]>> = AT
                .iter()
                .zip(BUMP)
                .map(|(&x, row)| AT.iter().zip(row).map(|(&y, z)| [x, y, z]).collect())
                .collect();
            let surface = surface_of(&mut w, &grid);
            let corners = [
                [0.0, 0.0, 0.0],
                [30.0, 0.0, 0.0],
                [30.0, 30.0, 0.0],
                [0.0, 30.0, 0.0],
            ];
            let v: Vec<(u64, [f64; 3])> = corners.iter().map(|&p| (w.vertex(p), p)).collect();
            let e: Vec<(u64, bool)> = (0..4)
                .map(|k| (w.line_edge(v[k], v[(k + 1) % 4]), true))
                .collect();
            let lp = w.edge_loop(&e);
            let bound = w.bound(lp, true);
            let face = w.face(&[bound], surface, true);
            w.add(&format!("OPEN_SHELL('',(#{face}))"));
            one_face(w)
        };
        let ends: (&[usize], &[f64]) = (&[4, 4], &[0.0, 1.0]);
        let knotted = patch(&|w, grid| w.bspline_surface((3, 3), grid, None, ends, ends));
        // Refined over the bump, which rises to 4.64 mm in the middle, and
        // facing up.
        let pos = knotted.mesh.positions();
        assert!(pos.len() > 30, "{} vertices", pos.len());
        let top = pos.iter().map(|p| p.z).fold(0.0_f32, f32::max);
        assert!(top > 4.0 && top < 6.0, "top at {top}");
        assert!(knotted.mesh.face_normals().iter().all(|n| n.z > 0.0));
        let simple = |kind: &'static str| {
            patch(&move |w, grid| {
                let points = w.point_grid(grid);
                w.add(&format!(
                    "{kind}('',3,3,{points},.UNSPECIFIED.,.F.,.F.,.F.)"
                ))
            })
        };
        assert_eq!(simple("BEZIER_SURFACE").mesh, knotted.mesh);
        assert_eq!(simple("QUASI_UNIFORM_SURFACE").mesh, knotted.mesh);
        // And as a complex instance, where the kind is an empty record.
        let complex = patch(&|w, grid| {
            let points = w.point_grid(grid);
            w.add(&format!(
                "(BEZIER_SURFACE()BOUNDED_SURFACE()\
                 B_SPLINE_SURFACE(3,3,{points},.UNSPECIFIED.,.F.,.F.,.F.)\
                 GEOMETRIC_REPRESENTATION_ITEM()REPRESENTATION_ITEM('')SURFACE())"
            ))
        });
        assert_eq!(complex.mesh, knotted.mesh);
    }
}
