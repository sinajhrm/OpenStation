//! Paths along edges: contours of lines and exact arcs turned into robot
//! moves with lead-in, lead-out, overlap, approach and depart.
//!
//! A [`Contour`] is a chain of segments in the world frame with the normal
//! of the surface the tool works on (pointing out of it, toward the tool)
//! at each point. [`plan`] turns contours into [`PlannedMove`]s whose poses
//! are **tool frames**: Z along the tool, into the surface (as a RAPID
//! robtarget for a tool whose Z points out of the tool), X along the travel
//! direction or held fixed, Y completing a right-handed frame.
//!
//! The geometry here is OpenStation's own design (what a lead-in or an
//! overlap is), not a RAPID or controller fact: the planned moves become
//! plain MoveJ/MoveL/MoveC instructions.

use crate::scene::Pose;
use glam::{DMat3, DQuat, DVec3};
use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, TAU};

/// Points closer than this (mm) are the same point.
pub const SAME_MM: f64 = 1e-3;

/// One segment, from the point before it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Seg {
    /// A straight line to `to`.
    Line {
        /// End point.
        to: DVec3,
    },
    /// An arc to `to`, turning `sweep` radians (> 0) about `axis` (unit,
    /// right-handed) around `centre`.
    Arc {
        /// Circle centre.
        centre: DVec3,
        /// Unit axis; the arc turns positively about it.
        axis: DVec3,
        /// Angle turned, radians, in (0, 2π].
        sweep: f64,
        /// End point.
        to: DVec3,
    },
}

impl Seg {
    /// End point.
    #[must_use]
    pub fn to(&self) -> DVec3 {
        match *self {
            Self::Line { to } | Self::Arc { to, .. } => to,
        }
    }

    /// The point at fraction `f` (0..=1) from `from`.
    #[must_use]
    pub fn point(&self, from: DVec3, f: f64) -> DVec3 {
        match *self {
            Self::Line { to } => from + (to - from) * f,
            Self::Arc {
                centre,
                axis,
                sweep,
                ..
            } => centre + DQuat::from_axis_angle(axis, sweep * f) * (from - centre),
        }
    }

    /// Unit travel direction at fraction `f`.
    #[must_use]
    pub fn tangent(&self, from: DVec3, f: f64) -> DVec3 {
        match *self {
            Self::Line { to } => (to - from).normalize_or_zero(),
            Self::Arc { centre, axis, .. } => {
                axis.cross(self.point(from, f) - centre).normalize_or_zero()
            }
        }
    }

    /// Length, mm.
    #[must_use]
    pub fn length(&self, from: DVec3) -> f64 {
        match *self {
            Self::Line { to } => from.distance(to),
            Self::Arc { centre, sweep, .. } => from.distance(centre) * sweep,
        }
    }

    /// The same segment run backwards, ending at `from`.
    #[must_use]
    pub fn reversed(&self, from: DVec3) -> Self {
        match *self {
            Self::Line { .. } => Self::Line { to: from },
            Self::Arc {
                centre,
                axis,
                sweep,
                ..
            } => Self::Arc {
                centre,
                axis: -axis,
                sweep,
                to: from,
            },
        }
    }

    /// The part from fraction `a` to fraction `b` (a < b), as a segment
    /// starting at `self.point(from, a)`.
    #[must_use]
    pub fn part(&self, from: DVec3, a: f64, b: f64) -> Self {
        match *self {
            Self::Line { .. } => Self::Line {
                to: self.point(from, b),
            },
            Self::Arc {
                centre,
                axis,
                sweep,
                ..
            } => Self::Arc {
                centre,
                axis,
                sweep: sweep * (b - a),
                to: self.point(from, b),
            },
        }
    }
}

/// A chain of segments with the surface normal at every point.
#[derive(Debug, Clone, PartialEq)]
pub struct Contour {
    /// Where it starts.
    pub start: DVec3,
    /// The segments, in travel order.
    pub segs: Vec<Seg>,
    /// Unit surface normals (out of the worked face): at the start, then
    /// at each segment's end (`segs.len() + 1` of them).
    pub normals: Vec<DVec3>,
}

impl Contour {
    /// Segment `i`'s start point.
    #[must_use]
    pub fn seg_start(&self, i: usize) -> DVec3 {
        if i == 0 {
            self.start
        } else {
            self.segs.get(i - 1).map_or(self.start, Seg::to)
        }
    }

    /// The end point.
    #[must_use]
    pub fn end(&self) -> DVec3 {
        self.segs.last().map_or(self.start, Seg::to)
    }

    /// The end meets the start.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        !self.segs.is_empty() && self.end().distance(self.start) <= SAME_MM
    }

    /// Length, mm.
    #[must_use]
    pub fn length(&self) -> f64 {
        (0..self.segs.len())
            .map(|i| self.segs[i].length(self.seg_start(i)))
            .sum()
    }

    /// The normal at fraction `f` of segment `i`.
    #[must_use]
    pub fn normal(&self, i: usize, f: f64) -> DVec3 {
        let a = self.normals.get(i).copied().unwrap_or(DVec3::Z);
        let b = self.normals.get(i + 1).copied().unwrap_or(a);
        (a * (1.0 - f) + b * f).normalize_or(a)
    }

    /// The mean normal (the plane a closed contour is seen in).
    #[must_use]
    pub fn mean_normal(&self) -> DVec3 {
        self.normals
            .iter()
            .copied()
            .sum::<DVec3>()
            .normalize_or(DVec3::Z)
    }

    /// Points along it, arcs sampled every `step` radians at most (for
    /// drawing and area).
    #[must_use]
    pub fn sample(&self, step: f64) -> Vec<DVec3> {
        let mut out = vec![self.start];
        for (i, seg) in self.segs.iter().enumerate() {
            let from = self.seg_start(i);
            match *seg {
                Seg::Line { to } => out.push(to),
                Seg::Arc { sweep, .. } => {
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let n = ((sweep / step.max(1e-3)).ceil() as usize).max(1);
                    for k in 1..=n {
                        #[allow(clippy::cast_precision_loss)]
                        out.push(seg.point(from, k as f64 / n as f64));
                    }
                }
            }
        }
        out
    }

    /// Signed area about `n` (> 0: counter-clockwise seen from the side
    /// `n` points to), mm².
    #[must_use]
    pub fn area_about(&self, n: DVec3) -> f64 {
        let pts = self.sample(5f64.to_radians());
        let o = self.start;
        pts.windows(2)
            .map(|w| (w[0] - o).cross(w[1] - o).dot(n) * 0.5)
            .sum()
    }

    /// The contour run the other way.
    #[must_use]
    pub fn reversed(&self) -> Self {
        let mut segs = Vec::with_capacity(self.segs.len());
        for i in (0..self.segs.len()).rev() {
            segs.push(self.segs[i].reversed(self.seg_start(i)));
        }
        let mut normals = self.normals.clone();
        normals.reverse();
        Self {
            start: self.end(),
            segs,
            normals,
        }
    }

    /// The nearest point on the contour to `p`: (segment, fraction).
    #[must_use]
    pub fn nearest(&self, p: DVec3) -> Option<(usize, f64)> {
        let mut best: Option<(f64, usize, f64)> = None;
        for (i, seg) in self.segs.iter().enumerate() {
            let from = self.seg_start(i);
            let f = match *seg {
                Seg::Line { to } => {
                    let d = to - from;
                    let l2 = d.length_squared();
                    if l2 > 0.0 {
                        ((p - from).dot(d) / l2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    }
                }
                Seg::Arc {
                    centre,
                    axis,
                    sweep,
                    ..
                } => {
                    let r0 = from - centre;
                    let q = p - centre;
                    let q = q - axis * q.dot(axis);
                    let ang = axis.dot(r0.cross(q)).atan2(r0.dot(q));
                    let ang = if ang < 0.0 { ang + TAU } else { ang };
                    if ang <= sweep {
                        ang / sweep
                    } else if ang - sweep < TAU - ang {
                        1.0
                    } else {
                        0.0
                    }
                }
            };
            let d = seg.point(from, f).distance(p);
            if best.is_none_or(|(bd, ..)| d < bd) {
                best = Some((d, i, f));
            }
        }
        best.map(|(_, i, f)| (i, f))
    }

    /// A closed contour started at the point nearest `p` (unchanged when
    /// open or already starting there).
    #[must_use]
    pub fn started_at(&self, p: DVec3) -> Self {
        if !self.is_closed() {
            return self.clone();
        }
        let Some((i, f)) = self.nearest(p) else {
            return self.clone();
        };
        let seg = self.segs[i];
        let from = self.seg_start(i);
        let split = seg.point(from, f);
        if split.distance(self.start) <= SAME_MM {
            return self.clone();
        }
        let n_split = self.normal(i, f);
        let mut segs = Vec::new();
        let mut normals = vec![n_split];
        if f < 1.0 - 1e-9 {
            segs.push(seg.part(from, f, 1.0));
            normals.push(self.normals[i + 1]);
        }
        for k in i + 1..self.segs.len() {
            segs.push(self.segs[k]);
            normals.push(self.normals[k + 1]);
        }
        for k in 0..i {
            segs.push(self.segs[k]);
            normals.push(self.normals[k + 1]);
        }
        if f > 1e-9 {
            segs.push(seg.part(from, 0.0, f));
            normals.push(n_split);
        }
        Self {
            start: split,
            segs,
            normals,
        }
    }

    /// The first `len` mm of the contour, as segments starting at its
    /// start, with their end normals.
    fn prefix(&self, len: f64) -> Vec<(Seg, DVec3)> {
        let mut out = Vec::new();
        let mut left = len;
        for (i, seg) in self.segs.iter().enumerate() {
            if left <= SAME_MM {
                break;
            }
            let from = self.seg_start(i);
            let l = seg.length(from);
            if l <= left {
                out.push((*seg, self.normals[i + 1]));
                left -= l;
            } else {
                let f = left / l;
                out.push((seg.part(from, 0.0, f), self.normal(i, f)));
                left = 0.0;
            }
        }
        out
    }
}

/// Which side of the travel direction a lead goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// Into a closed contour's interior (an open chain: its left).
    Inside,
    /// Away from a closed contour's interior (an open chain: its right).
    Outside,
}

/// The shape of a lead-in or lead-out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeadKind {
    /// None: the path starts (ends) on the contour.
    None,
    /// A straight line square to the contour.
    Line,
    /// A quarter circle tangent to the contour.
    Arc,
}

/// A lead-in or lead-out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lead {
    /// Its shape.
    pub kind: LeadKind,
    /// The line's length or the arc's radius, mm.
    pub size: f64,
    /// Which side it lies on.
    pub side: Side,
}

impl Lead {
    /// No lead.
    pub const NONE: Self = Self {
        kind: LeadKind::None,
        size: 0.0,
        side: Side::Inside,
    };
}

/// How the tool turns about its own axis along the path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Orientation {
    /// Tool X along the travel direction (turns with the path).
    FollowPath,
    /// Tool X as close to this world direction as the tool axis allows
    /// (no turning on a flat part: kind to the wrist).
    Fixed(DVec3),
}

/// What [`plan`] makes of the contours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolpathOptions {
    /// Lead-in at each contour's start.
    pub lead_in: Lead,
    /// Lead-out at each contour's end.
    pub lead_out: Lead,
    /// Closed contours run on past their start by this much, mm.
    pub overlap_mm: f64,
    /// Approach from this far above the first point (along the normal),
    /// mm; 0 for none.
    pub approach_mm: f64,
    /// Depart this far above the last point, mm; 0 for none.
    pub depart_mm: f64,
    /// The tool's turn about its axis.
    pub orientation: Orientation,
    /// Longest arc one MoveC covers, radians.
    pub max_arc: f64,
    /// Leave out this much at the start of each contour, mm.
    pub start_offset_mm: f64,
    /// Leave out this much at the end of each contour, mm.
    pub end_offset_mm: f64,
    /// How the contour's segments become moves.
    pub approximation: Approximation,
}

/// How a contour becomes moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Approximation {
    /// Lines as MoveL, arcs as MoveC (exact).
    Circular,
    /// Everything as MoveL: arcs in chords that stray at most
    /// `tolerance_mm` from the arc, none shorter than `min_distance_mm`
    /// (unless the arc itself is).
    Linear {
        /// Largest distance between a chord and its arc, mm.
        tolerance_mm: f64,
        /// Shortest chord, mm.
        min_distance_mm: f64,
    },
    /// Everything as MoveL, one point every `step_mm` along the contour.
    Constant {
        /// Distance between points, mm.
        step_mm: f64,
    },
}

impl Default for ToolpathOptions {
    fn default() -> Self {
        Self {
            lead_in: Lead::NONE,
            lead_out: Lead::NONE,
            overlap_mm: 0.0,
            approach_mm: 50.0,
            depart_mm: 50.0,
            orientation: Orientation::Fixed(DVec3::X),
            max_arc: std::f64::consts::PI,
            start_offset_mm: 0.0,
            end_offset_mm: 0.0,
            approximation: Approximation::Circular,
        }
    }
}

/// How many equal pieces an arc of radius `r` turning `sweep` needs so
/// that each chord strays at most `tol` from it, with no chord shorter
/// than `min_len` (unless the whole arc is).
fn chord_pieces(r: f64, sweep: f64, tol: f64, min_len: f64) -> usize {
    if r <= tol || sweep <= 0.0 {
        return 1;
    }
    // A chord over angle θ strays r (1 − cos θ/2) from its arc.
    let max_angle = 2.0 * (1.0 - tol / r).clamp(-1.0, 1.0).acos();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let by_tol = (sweep / max_angle.max(1e-6) - 1e-9).ceil().max(1.0) as usize;
    let len = r * sweep;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let by_min = if min_len > 0.0 {
        (len / min_len).floor().max(1.0) as usize
    } else {
        usize::MAX
    };
    by_tol.min(by_min).max(1)
}

impl Contour {
    /// The contour without its first `a` and last `b` mm. `None` when
    /// nothing is left.
    #[must_use]
    pub fn trimmed(&self, a: f64, b: f64) -> Option<Self> {
        let total = self.length();
        let (a, b) = (a.max(0.0), b.max(0.0));
        if a + b >= total - SAME_MM {
            return None;
        }
        if a <= 0.0 && b <= 0.0 {
            return Some(self.clone());
        }
        let (lo, hi) = (a, total - b);
        let mut start = None;
        let mut segs = Vec::new();
        let mut normals = Vec::new();
        let mut at = 0.0;
        for (i, seg) in self.segs.iter().enumerate() {
            let from = self.seg_start(i);
            let l = seg.length(from);
            let (s0, s1) = (at, at + l);
            at = s1;
            if l <= 0.0 || s1 <= lo || s0 >= hi {
                continue;
            }
            let fa = ((lo - s0) / l).clamp(0.0, 1.0);
            let fb = ((hi - s0) / l).clamp(0.0, 1.0);
            if fb - fa <= 1e-12 {
                continue;
            }
            if start.is_none() {
                start = Some(seg.point(from, fa));
                normals.push(self.normal(i, fa));
            }
            segs.push(seg.part(from, fa, fb));
            normals.push(self.normal(i, fb));
        }
        Some(Self {
            start: start?,
            segs,
            normals,
        })
    }
}

/// What a planned move is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Toward the start, above it, then down onto it.
    Approach,
    /// Lead-in.
    LeadIn,
    /// Along the contour.
    Process,
    /// Lead-out.
    LeadOut,
    /// Up and away at the end.
    Depart,
}

/// How a planned move interpolates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MoveType {
    /// Joint move.
    Joint,
    /// Linear move.
    Linear,
    /// Circular move through `via`.
    Circular {
        /// The circle point.
        via: Pose,
    },
}

/// One planned robot move.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlannedMove {
    /// The tool frame to reach (see the module docs).
    pub to: Pose,
    /// Interpolation.
    pub kind: MoveType,
    /// What it is for.
    pub role: Role,
    /// The robot should stop here (a fine point): before piercing, at the
    /// end of the cut.
    pub stop: bool,
    /// Which contour it belongs to.
    pub contour: usize,
}

/// Why a path could not be planned.
#[derive(Debug, Clone, PartialEq)]
pub enum ToolpathError {
    /// Nothing to follow.
    Empty,
    /// A number is not finite or out of range.
    BadOption(&'static str),
    /// A point or normal is not finite.
    BadGeometry,
}

impl std::fmt::Display for ToolpathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "no edges to follow"),
            Self::BadOption(what) => write!(f, "the {what} must be a positive number"),
            Self::BadGeometry => write!(f, "the selected edges have points that are not numbers"),
        }
    }
}

impl std::error::Error for ToolpathError {}

/// The tool frame at `p`: Z = −`normal`, X from `tangent` or the fixed
/// direction, projected square to Z.
#[must_use]
pub fn tool_frame(p: DVec3, normal: DVec3, tangent: DVec3, o: Orientation) -> Pose {
    let z = -normal.normalize_or(DVec3::Z);
    let project = |v: DVec3| (v - z * v.dot(z)).normalize_or_zero();
    let want = match o {
        Orientation::FollowPath => tangent,
        Orientation::Fixed(d) => d,
    };
    let mut x = project(want);
    for fallback in [tangent, DVec3::X, DVec3::Y] {
        if x.length_squared() > 0.5 {
            break;
        }
        x = project(fallback);
    }
    let y = z.cross(x);
    Pose {
        translation: p,
        rotation: DQuat::from_mat3(&DMat3::from_cols(x, y, z)).normalize(),
    }
}

/// The unit vector square to the travel `t` in the surface (normal `n`)
/// on `side`; `ccw`: the contour turns counter-clockwise seen from `n`.
fn side_vector(side: Side, closed: bool, ccw: bool, n: DVec3, t: DVec3) -> DVec3 {
    let left = n.cross(t).normalize_or_zero();
    let inside_is_left = !closed || ccw;
    match (side, inside_is_left) {
        (Side::Inside, true) | (Side::Outside, false) => left,
        (Side::Inside, false) | (Side::Outside, true) => -left,
    }
}

/// Plan the moves for `contours`, one after the other: approach, lead-in,
/// the contour (and its overlap), lead-out, depart.
///
/// # Errors
/// [`ToolpathError`] for no contours, bad options or non-finite geometry.
pub fn plan(contours: &[Contour], o: &ToolpathOptions) -> Result<Vec<PlannedMove>, ToolpathError> {
    if contours.iter().all(|c| c.segs.is_empty()) {
        return Err(ToolpathError::Empty);
    }
    let positive = |v: f64| v.is_finite() && v > 0.0;
    let non_negative = |v: f64| v.is_finite() && v >= 0.0;
    if o.lead_in.kind != LeadKind::None && !positive(o.lead_in.size) {
        return Err(ToolpathError::BadOption("lead-in size"));
    }
    if o.lead_out.kind != LeadKind::None && !positive(o.lead_out.size) {
        return Err(ToolpathError::BadOption("lead-out size"));
    }
    if !non_negative(o.overlap_mm) {
        return Err(ToolpathError::BadOption("overlap"));
    }
    if !non_negative(o.approach_mm) || !non_negative(o.depart_mm) {
        return Err(ToolpathError::BadOption("approach and depart height"));
    }
    if !positive(o.max_arc) {
        return Err(ToolpathError::BadOption("longest arc"));
    }
    if !non_negative(o.start_offset_mm) || !non_negative(o.end_offset_mm) {
        return Err(ToolpathError::BadOption("start and end offset"));
    }
    match o.approximation {
        Approximation::Circular => {}
        Approximation::Linear {
            tolerance_mm,
            min_distance_mm,
        } => {
            if !positive(tolerance_mm) || !non_negative(min_distance_mm) {
                return Err(ToolpathError::BadOption("tolerance and min distance"));
            }
        }
        Approximation::Constant { step_mm } => {
            if !positive(step_mm) {
                return Err(ToolpathError::BadOption("distance between points"));
            }
        }
    }
    let mut out = Vec::new();
    for (ci, c) in contours.iter().enumerate() {
        if c.segs.is_empty() {
            continue;
        }
        let finite = c.start.is_finite()
            && c.segs.iter().all(|s| s.to().is_finite())
            && c.normals.len() == c.segs.len() + 1
            && c.normals
                .iter()
                .all(|n| n.is_finite() && n.length_squared() > 0.25);
        if !finite {
            return Err(ToolpathError::BadGeometry);
        }
        let Some(c) = c.trimmed(o.start_offset_mm, o.end_offset_mm) else {
            return Err(ToolpathError::BadOption(
                "start and end offset (they leave nothing of a contour)",
            ));
        };
        plan_one(&c, ci, o, &mut out);
    }
    Ok(out)
}

fn plan_one(c: &Contour, ci: usize, o: &ToolpathOptions, out: &mut Vec<PlannedMove>) {
    let closed = c.is_closed();
    let ccw = c.area_about(c.mean_normal()) > 0.0;
    let frame = |p: DVec3, n: DVec3, t: DVec3| tool_frame(p, n, t, o.orientation);
    let mut push = |to: Pose, kind: MoveType, role: Role, stop: bool| {
        out.push(PlannedMove {
            to,
            kind,
            role,
            stop,
            contour: ci,
        });
    };

    // The cut: the contour, then the overlap.
    let mut cut: Vec<(DVec3, Seg, DVec3)> = Vec::new(); // (from, seg, end normal)
    for (i, seg) in c.segs.iter().enumerate() {
        cut.push((c.seg_start(i), *seg, c.normals[i + 1]));
    }
    if closed && o.overlap_mm > 0.0 {
        let mut from = c.start;
        for (seg, n) in c.prefix(o.overlap_mm) {
            cut.push((from, seg, n));
            from = seg.to();
        }
    }

    let p0 = c.start;
    let n0 = c.normals[0];
    let t0 = c.segs[0].tangent(p0, 0.0);
    let s_in = side_vector(o.lead_in.side, closed, ccw, n0, t0);

    // Lead-in start and its moves.
    let r_in = o.lead_in.size;
    let (start, lead_in): (DVec3, Option<(MoveType, DVec3)>) = match o.lead_in.kind {
        LeadKind::None => (p0, None),
        LeadKind::Line => {
            let s = p0 + s_in * r_in;
            (s, Some((MoveType::Linear, (p0 - s).normalize_or(t0))))
        }
        LeadKind::Arc => {
            let centre = p0 + s_in * r_in;
            let s = centre - t0 * r_in;
            let via = centre - (s_in + t0) * (r_in * FRAC_1_SQRT_2);
            let via_t = (t0 - s_in).normalize_or(t0);
            let via_pose = frame(via, n0, via_t);
            (s, Some((MoveType::Circular { via: via_pose }, t0)))
        }
    };
    let start_t = match o.lead_in.kind {
        LeadKind::None => t0,
        LeadKind::Line => (p0 - start).normalize_or(t0),
        LeadKind::Arc => -s_in,
    };
    let start_frame = frame(start, n0, start_t);
    if o.approach_mm > 0.0 {
        let above = frame(start + n0 * o.approach_mm, n0, start_t);
        push(above, MoveType::Joint, Role::Approach, false);
        push(start_frame, MoveType::Linear, Role::Approach, true);
    } else {
        push(start_frame, MoveType::Joint, Role::Approach, true);
    }
    if let Some((kind, t)) = lead_in {
        push(frame(p0, n0, t), kind, Role::LeadIn, false);
    }

    // Along the contour; arcs in pieces of at most `max_arc`.
    let last_cut = cut.len().saturating_sub(1);
    let lead_out_none = o.lead_out.kind == LeadKind::None;
    let mut n_prev = n0;
    for (k, (from, seg, n_end)) in cut.iter().enumerate() {
        let end_stop = k == last_cut && lead_out_none;
        // Linear and constant approximation: the segment as MoveL pieces.
        let pieces = match (o.approximation, *seg) {
            (Approximation::Circular, _) => None,
            (Approximation::Linear { .. }, Seg::Line { .. }) => Some(1),
            (
                Approximation::Linear {
                    tolerance_mm,
                    min_distance_mm,
                },
                Seg::Arc { centre, sweep, .. },
            ) => Some(chord_pieces(
                from.distance(centre),
                sweep,
                tolerance_mm,
                min_distance_mm,
            )),
            (Approximation::Constant { step_mm }, _) => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let n = (seg.length(*from) / step_mm - 1e-9).ceil().max(1.0) as usize;
                Some(n)
            }
        };
        if let Some(pieces) = pieces {
            for j in 1..=pieces {
                #[allow(clippy::cast_precision_loss)]
                let f = j as f64 / pieces as f64;
                let n = (n_prev * (1.0 - f) + *n_end * f).normalize_or(*n_end);
                let stop = end_stop && j == pieces;
                push(
                    frame(seg.point(*from, f), n, seg.tangent(*from, f)),
                    MoveType::Linear,
                    Role::Process,
                    stop,
                );
            }
            n_prev = *n_end;
            continue;
        }
        match *seg {
            Seg::Line { to } => {
                let t = seg.tangent(*from, 1.0);
                push(
                    frame(to, *n_end, t),
                    MoveType::Linear,
                    Role::Process,
                    end_stop,
                );
            }
            Seg::Arc { sweep, .. } => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let pieces = ((sweep / o.max_arc - 1e-9).ceil() as usize).max(1);
                for j in 0..pieces {
                    #[allow(clippy::cast_precision_loss)]
                    let (fa, fb) = (j as f64 / pieces as f64, (j + 1) as f64 / pieces as f64);
                    let fm = (fa + fb) * 0.5;
                    let lerp = |f: f64| (n_prev * (1.0 - f) + *n_end * f).normalize_or(*n_end);
                    let via = frame(seg.point(*from, fm), lerp(fm), seg.tangent(*from, fm));
                    let to = frame(seg.point(*from, fb), lerp(fb), seg.tangent(*from, fb));
                    let stop = end_stop && j + 1 == pieces;
                    push(to, MoveType::Circular { via }, Role::Process, stop);
                }
            }
        }
        n_prev = *n_end;
    }

    // Lead-out and depart.
    let (pe, te) = cut.last().map_or((p0, t0), |(from, seg, _)| {
        (seg.to(), seg.tangent(*from, 1.0))
    });
    let ne = n_prev;
    let s_out = side_vector(o.lead_out.side, closed, ccw, ne, te);
    let r_out = o.lead_out.size;
    let (end, end_t) = match o.lead_out.kind {
        LeadKind::None => (pe, te),
        LeadKind::Line => {
            let e = pe + s_out * r_out;
            push(frame(e, ne, s_out), MoveType::Linear, Role::LeadOut, true);
            (e, s_out)
        }
        LeadKind::Arc => {
            let centre = pe + s_out * r_out;
            let via = centre + (te - s_out) * (r_out * FRAC_1_SQRT_2);
            let e = centre + te * r_out;
            let via_pose = frame(via, ne, (te + s_out).normalize_or(te));
            push(
                frame(e, ne, s_out),
                MoveType::Circular { via: via_pose },
                Role::LeadOut,
                true,
            );
            (e, s_out)
        }
    };
    if o.depart_mm > 0.0 {
        push(
            frame(end + ne * o.depart_mm, ne, end_t),
            MoveType::Linear,
            Role::Depart,
            false,
        );
    }
}

/// A full or partial arc of a circle as a segment chain from `from`: the
/// turn about `axis` from `from` to `to` (2π when they meet), signed by
/// `turn_sign` (> 0: positive about `axis`).
#[must_use]
pub fn arc_seg(centre: DVec3, axis: DVec3, from: DVec3, to: DVec3, turn: f64) -> Seg {
    let (axis, sweep) = if turn < 0.0 {
        (-axis, -turn)
    } else {
        (axis, turn)
    };
    Seg::Arc {
        centre,
        axis: axis.normalize_or(DVec3::Z),
        sweep: sweep.min(TAU),
        to: if sweep >= TAU - 1e-9 { from } else { to },
    }
}

/// The signed angle turned about `axis` walking `points` around `centre`.
#[must_use]
pub fn turned_angle(points: &[DVec3], centre: DVec3, axis: DVec3) -> f64 {
    points
        .windows(2)
        .map(|w| {
            let (a, b) = (w[0] - centre, w[1] - centre);
            axis.dot(a.cross(b)).atan2(a.dot(b))
        })
        .sum()
}

/// Quarter turn, for tests and callers placing leads by hand.
pub const QUARTER: f64 = FRAC_PI_2;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn close(a: DVec3, b: DVec3) -> bool {
        a.distance(b) < 1e-6
    }

    /// A 100 × 50 rectangle on z = 0, counter-clockwise seen from +Z.
    fn rect() -> Contour {
        let pts = [
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(100.0, 0.0, 0.0),
            DVec3::new(100.0, 50.0, 0.0),
            DVec3::new(0.0, 50.0, 0.0),
            DVec3::new(0.0, 0.0, 0.0),
        ];
        Contour {
            start: pts[0],
            segs: pts[1..].iter().map(|&to| Seg::Line { to }).collect(),
            normals: vec![DVec3::Z; 5],
        }
    }

    /// A full circle of radius 15 about (50, 50, 10), counter-clockwise
    /// seen from +Z, starting at (65, 50, 10).
    fn hole() -> Contour {
        let c = DVec3::new(50.0, 50.0, 10.0);
        let p = c + DVec3::X * 15.0;
        Contour {
            start: p,
            segs: vec![arc_seg(c, DVec3::Z, p, p, TAU)],
            normals: vec![DVec3::Z; 2],
        }
    }

    #[test]
    fn rectangle_area_direction_and_reverse() {
        let r = rect();
        assert!(r.is_closed());
        assert!((r.area_about(DVec3::Z) - 5000.0).abs() < 1e-6);
        assert!((r.length() - 300.0).abs() < 1e-9);
        let back = r.reversed();
        assert!(back.is_closed());
        assert!((back.area_about(DVec3::Z) + 5000.0).abs() < 1e-6);
        assert!(close(back.segs[0].to(), DVec3::new(0.0, 50.0, 0.0)));
    }

    #[test]
    fn started_at_splits_a_side_and_keeps_the_loop() {
        let r = rect().started_at(DVec3::new(40.0, -3.0, 0.0));
        assert!(close(r.start, DVec3::new(40.0, 0.0, 0.0)));
        assert!(r.is_closed());
        assert_eq!(r.segs.len(), 5);
        assert!((r.length() - 300.0).abs() < 1e-9);
        assert_eq!(r.normals.len(), r.segs.len() + 1);
        // A circle started a quarter turn on.
        let h = hole().started_at(DVec3::new(50.0, 80.0, 10.0));
        assert!(close(h.start, DVec3::new(50.0, 65.0, 10.0)));
        assert!((h.length() - TAU * 15.0).abs() < 1e-6);
        assert!(h.is_closed());
    }

    #[test]
    fn a_hole_with_an_arc_lead_in_inside_and_overlap() {
        let o = ToolpathOptions {
            lead_in: Lead {
                kind: LeadKind::Arc,
                size: 5.0,
                side: Side::Inside,
            },
            lead_out: Lead {
                kind: LeadKind::Line,
                size: 4.0,
                side: Side::Inside,
            },
            overlap_mm: 2.0,
            ..ToolpathOptions::default()
        };
        let moves = plan(&[hole()], &o).unwrap();
        let roles: Vec<Role> = moves.iter().map(|m| m.role).collect();
        assert_eq!(roles[0], Role::Approach);
        assert_eq!(roles[1], Role::Approach);
        assert_eq!(roles[2], Role::LeadIn);
        assert_eq!(*roles.last().unwrap(), Role::Depart);
        // Approach: 50 mm above the lead-in start, then down to it (stop).
        assert!(moves[1].stop);
        let s = moves[1].to.translation;
        assert!(close(moves[0].to.translation, s + DVec3::Z * 50.0));
        // The lead-in starts inside the hole: 5 mm in and 5 mm back from
        // the start, and arrives on the rim at the start.
        assert!(s.distance(DVec3::new(50.0, 50.0, 10.0)) < 15.0);
        let p0 = DVec3::new(65.0, 50.0, 10.0);
        assert!(close(moves[2].to.translation, p0));
        let MoveType::Circular { via } = moves[2].kind else {
            panic!("arc lead-in")
        };
        // The via lies on the lead-in's circle (radius 5 about p0 − 5·x).
        let centre = p0 - DVec3::X * 5.0;
        assert!((via.translation.distance(centre) - 5.0).abs() < 1e-9);
        assert!((s.distance(centre) - 5.0).abs() < 1e-9);
        // The full circle runs as two MoveC halves, then the overlap.
        let process: Vec<&PlannedMove> = moves.iter().filter(|m| m.role == Role::Process).collect();
        assert!(process.len() >= 3);
        for m in &process {
            let r = m.to.translation.distance(DVec3::new(50.0, 50.0, 10.0));
            assert!((r - 15.0).abs() < 1e-9, "{r}");
        }
        // Tool Z points into the surface; fixed X stays world X.
        for m in &moves {
            assert!(close(m.to.rotation * DVec3::Z, DVec3::NEG_Z));
            assert!(close(m.to.rotation * DVec3::X, DVec3::X));
        }
        // The lead-out ends inside, with a stop.
        let lo = moves.iter().find(|m| m.role == Role::LeadOut).unwrap();
        assert!(lo.stop);
        assert!(lo.to.translation.distance(DVec3::new(50.0, 50.0, 10.0)) < 15.0);
    }

    #[test]
    fn rectangle_outside_line_leads_follow_path() {
        let o = ToolpathOptions {
            lead_in: Lead {
                kind: LeadKind::Line,
                size: 10.0,
                side: Side::Outside,
            },
            approach_mm: 0.0,
            depart_mm: 0.0,
            orientation: Orientation::FollowPath,
            ..ToolpathOptions::default()
        };
        let moves = plan(&[rect()], &o).unwrap();
        // Outside a counter-clockwise loop is its right: below the bottom
        // edge.
        assert!(close(moves[0].to.translation, DVec3::new(0.0, -10.0, 0.0)));
        assert_eq!(moves[0].kind, MoveType::Joint);
        assert!(moves[0].stop);
        assert_eq!(moves[1].role, Role::LeadIn);
        // Four sides, the last one stops (no lead-out).
        let process: Vec<&PlannedMove> = moves.iter().filter(|m| m.role == Role::Process).collect();
        assert_eq!(process.len(), 4);
        assert!(process[3].stop && !process[0].stop);
        // Follow path: X along each side.
        assert!(close(process[0].to.rotation * DVec3::X, DVec3::X));
        assert!(close(process[1].to.rotation * DVec3::X, DVec3::Y));
    }

    #[test]
    fn bad_options_are_named() {
        let o = ToolpathOptions {
            lead_in: Lead {
                kind: LeadKind::Line,
                size: 0.0,
                side: Side::Inside,
            },
            ..ToolpathOptions::default()
        };
        assert_eq!(
            plan(&[rect()], &o),
            Err(ToolpathError::BadOption("lead-in size"))
        );
        assert_eq!(
            plan(&[], &ToolpathOptions::default()),
            Err(ToolpathError::Empty)
        );
    }

    #[test]
    fn offsets_trim_and_arcs_become_chords_or_steps() {
        let c = hole();
        let len = c.length();
        // Trimmed by 10 mm at each end: 20 mm shorter, starting 10 mm on.
        let t = c.trimmed(10.0, 10.0).unwrap();
        assert!((t.length() - (len - 20.0)).abs() < 1e-6);
        assert!(c.trimmed(len, 0.0).is_none());
        let circular = ToolpathOptions {
            approach_mm: 0.0,
            depart_mm: 0.0,
            ..ToolpathOptions::default()
        };
        let process = |o: &ToolpathOptions| -> Vec<PlannedMove> {
            plan(std::slice::from_ref(&c), o)
                .unwrap()
                .into_iter()
                .filter(|m| m.role == Role::Process)
                .collect()
        };
        assert!(
            process(&circular)
                .iter()
                .any(|m| matches!(m.kind, MoveType::Circular { .. }))
        );
        // Linear: only MoveL, every point on the circle, chords within 0.1 mm.
        let linear = ToolpathOptions {
            approximation: Approximation::Linear {
                tolerance_mm: 0.1,
                min_distance_mm: 0.0,
            },
            ..circular
        };
        let moves = process(&linear);
        assert!(moves.iter().all(|m| m.kind == MoveType::Linear));
        let r: f64 = 15.0;
        let max_angle = 2.0 * (1.0 - 0.1 / r).acos();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let want = (std::f64::consts::TAU / max_angle).ceil() as usize;
        assert_eq!(moves.len(), want);
        // Min distance caps the count; constant steps every 5 mm.
        let capped = ToolpathOptions {
            approximation: Approximation::Linear {
                tolerance_mm: 0.01,
                min_distance_mm: 10.0,
            },
            ..circular
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let capped_n = (std::f64::consts::TAU * r / 10.0).floor() as usize;
        assert_eq!(process(&capped).len(), capped_n);
        let constant = ToolpathOptions {
            approximation: Approximation::Constant { step_mm: 5.0 },
            ..circular
        };
        let n = process(&constant).len();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let want = (std::f64::consts::TAU * r / 5.0).ceil() as usize;
        assert_eq!(n, want);
        assert!(
            plan(
                &[c],
                &ToolpathOptions {
                    approximation: Approximation::Constant { step_mm: 0.0 },
                    ..circular
                }
            )
            .is_err()
        );
    }

    #[test]
    fn turned_angle_sums_the_turn() {
        let c = DVec3::ZERO;
        let pts: Vec<DVec3> = (0..=8)
            .map(|k| {
                let a = f64::from(k) * QUARTER / 2.0;
                DVec3::new(a.cos(), a.sin(), 0.0) * 10.0
            })
            .collect();
        assert!((turned_angle(&pts, c, DVec3::Z) - TAU).abs() < 1e-9);
        assert!((turned_angle(&pts, c, DVec3::NEG_Z) + TAU).abs() < 1e-9);
    }
}
