//! Multi-segment TCP path planning: straight lines, circular arcs and
//! fly-by corner zones, time-parameterized with a trapezoidal speed
//! profile.
//!
//! What follows the manuals (cites per `docs/references.md`):
//! - A fly-by position "is never attained. Instead, the direction of
//!   motion is changed before the position is reached", and "a corner
//!   path is generated as soon as the edge of the corner zone is
//!   reached"; `pzone_tcp` is "the size (the radius) of the TCP zone in
//!   mm" (3HAC050917-001 rev AC §3.102 pp. 1822–1826).
//! - MoveC: the TCP "is moved circularly at a constant programmed
//!   velocity"; "the reorientation is performed relative to the circular
//!   path"; "the orientation in the circle point is not reached. It is
//!   only used to distinguish between two possible directions of
//!   reorientation"; collinear points "result in a linear movement";
//!   minimum 0.1 mm between each pair of points (§1.145 pp. 409–411).
//! - Maximum TCP acceleration for the IRB 4600-40/2.55: 49 m/s²
//!   (PS IRB 4600 3HAC032885-001 rev AK §1.5.5 p. 51); the planner never
//!   exceeds [`crate::model::RobotModel::max_tcp_accel`].
//!
//! What is assumed (logged in `docs/decisions.md`):
//! // ASSUMPTION: A24 — the working planning accelerations
//! // ([`PLANNING_TCP_ACCEL`], [`PLANNING_ORI_ACCEL`]) are chosen below
//! // the verified maximum; the real QuickMove profile is load- and
//! // pose-dependent.
//! // ASSUMPTION: A26 — the corner curve is a tangent-matched cubic
//! // blend between the zone-entry and zone-exit points; ABB documents
//! // where the corner starts, not its exact curve. Zones are capped at
//! // half of each adjacent segment ("reduced corner zones", §3.102
//! // p. 1824; the exact reduction rule lives in the RAPID Overview
//! // manual, which is not on file).
//! // ASSUMPTION: A27 — reorientation reaches each via orientation at the
//! // corner apex; the separate reorientation zone (`pzone_ori`,
//! // `zone_ori`) is not modeled yet.

use glam::{DQuat, DVec3};
use station_model::scene::Pose;

use crate::fk;
use crate::ik;
use crate::model::RobotModel;
use crate::motion::{LinearSample, Trapezoid};

/// Working TCP planning acceleration (mm/s²). ASSUMPTION A24.
pub const PLANNING_TCP_ACCEL: f64 = 15_000.0;

/// Working reorientation planning acceleration (rad/s²). ASSUMPTION A24.
pub const PLANNING_ORI_ACCEL: f64 = 20.0;

/// A circular arc through three TCP points, precomputed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArcGeom {
    center: DVec3,
    /// Vector from the center to the start point (length = radius).
    u0: DVec3,
    /// Unit rotation axis; travel is the positive rotation about it.
    axis: DVec3,
    /// Swept angle start → destination (rad, in `(0, 2π)`).
    sweep: f64,
    /// Fraction of the sweep at which the circle point lies.
    cir_fraction: f64,
}

/// Position geometry of one segment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Geometry {
    /// Straight TCP segment.
    Line {
        /// Start (mm).
        from: DVec3,
        /// End (mm).
        to: DVec3,
    },
    /// Circular arc (MoveC).
    Arc(ArcGeom),
}

impl Geometry {
    /// Path length in mm.
    #[must_use]
    pub fn length(&self) -> f64 {
        match self {
            Self::Line { from, to } => (*to - *from).length(),
            Self::Arc(a) => a.u0.length() * a.sweep,
        }
    }

    /// Point at arc-length fraction `u ∈ [0, 1]`.
    #[must_use]
    pub fn point(&self, u: f64) -> DVec3 {
        match self {
            Self::Line { from, to } => from.lerp(*to, u),
            Self::Arc(a) => a.center + DQuat::from_axis_angle(a.axis, a.sweep * u) * a.u0,
        }
    }

    /// Unit tangent at fraction `u` (direction of travel).
    #[must_use]
    pub fn tangent(&self, u: f64) -> DVec3 {
        match self {
            Self::Line { from, to } => (*to - *from).normalize_or_zero(),
            Self::Arc(a) => {
                let radial = DQuat::from_axis_angle(a.axis, a.sweep * u) * a.u0;
                a.axis.cross(radial).normalize_or_zero()
            }
        }
    }
}

/// Facts about a constructed arc the caller may want to warn about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArcFlags {
    /// The three points were collinear; the segment became a straight
    /// line (documented MoveC behavior).
    pub collinear: bool,
    /// Swept angle (rad); the controller option "Restrict placing of
    /// circle points" refuses sweeps over 240°.
    pub sweep: f64,
    /// Circle-point position as a fraction of the sweep; the same option
    /// requires 25–75%.
    pub cir_fraction: f64,
}

/// One programmed path segment: geometry, orientations and limits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    /// Position geometry.
    pub geometry: Geometry,
    /// TCP orientation at the segment start (the previous programmed
    /// orientation, or the live orientation for the first segment).
    pub q_from: DQuat,
    /// Programmed TCP orientation at the segment end, sign-fixed and —
    /// for arcs — expressed so evaluation is direct (see [`Segment::q_at`]).
    q_to_prepared: DQuat,
    /// Programmed end orientation as given (for chaining).
    pub q_to: DQuat,
    /// Programmed TCP speed (mm/s).
    pub v_tcp: f64,
    /// Programmed reorientation speed (rad/s).
    pub v_ori: f64,
    /// TCP zone radius into the next segment (mm); 0 = stop point.
    pub zone_mm: f64,
}

/// Spherical interpolation along the given pair without shortest-path
/// correction: the caller chooses the direction by the sign of `b`.
fn slerp_dir(a: DQuat, b: DQuat, t: f64) -> DQuat {
    let dot = a.dot(b).clamp(-1.0, 1.0);
    let theta = dot.acos();
    let sin = theta.sin();
    if theta < 1e-9 || sin.abs() < 1e-9 {
        // Effectively equal (or antipodal, where the arc is ill-defined):
        // normalized lerp.
        return (a * (1.0 - t) + b * t).normalize();
    }
    ((a * ((1.0 - t) * theta).sin() + b * (t * theta).sin()) * (1.0 / sin)).normalize()
}

impl Segment {
    /// A straight segment between two TCP poses.
    #[must_use]
    pub fn line(from: &Pose, to: &Pose, v_tcp: f64, v_ori: f64, zone_mm: f64) -> Self {
        let q_from = from.rotation.normalize();
        let q_to = to.rotation.normalize();
        // Shorter great arc, as in single-move interpolation.
        let q_to_prepared = if q_from.dot(q_to) < 0.0 { -q_to } else { q_to };
        Self {
            geometry: Geometry::Line {
                from: from.translation,
                to: to.translation,
            },
            q_from,
            q_to_prepared,
            q_to,
            v_tcp,
            v_ori,
            zone_mm,
        }
    }

    /// A circular arc through `from` → `cir` → `to` (MoveC). Collinear
    /// points fall back to a straight line, as documented; the flags say
    /// so. The circle-point orientation only picks the reorientation
    /// direction (§1.145 p. 410).
    ///
    /// # Errors
    ///
    /// [`PathError::PointsTooClose`] when any pair of the three points is
    /// closer than 0.1 mm (§1.145 p. 411; `segment` is set by the caller
    /// via [`PathError::with_segment`]).
    pub fn arc(
        from: &Pose,
        cir: &Pose,
        to: &Pose,
        v_tcp: f64,
        v_ori: f64,
        zone_mm: f64,
    ) -> Result<(Self, ArcFlags), PathError> {
        let p0 = from.translation;
        let p1 = cir.translation;
        let p2 = to.translation;
        if (p1 - p0).length() < 0.1 || (p2 - p0).length() < 0.1 || (p2 - p1).length() < 0.1 {
            return Err(PathError::PointsTooClose { segment: 0 });
        }
        let a = p1 - p0;
        let b = p2 - p0;
        let n_raw = a.cross(b);
        let sin_area = n_raw.length() / (a.length() * b.length());
        if sin_area < 1e-9 {
            // Documented: collinear points execute as a linear movement.
            let seg = Self::line(from, to, v_tcp, v_ori, zone_mm);
            return Ok((
                seg,
                ArcFlags {
                    collinear: true,
                    sweep: 0.0,
                    cir_fraction: 0.5,
                },
            ));
        }
        let n2 = n_raw.length_squared();
        let center = p0
            + (b.length_squared() * n_raw.cross(a) + a.length_squared() * b.cross(n_raw))
                / (2.0 * n2);
        let u0 = p0 - center;
        let mut axis = n_raw.normalize();
        // Signed angles of cir and to about the axis, in [0, 2π).
        let angle_about = |axis: DVec3, v: DVec3| -> f64 {
            let raw = f64::atan2(axis.dot(u0.cross(v)), u0.dot(v));
            if raw < 0.0 {
                raw + std::f64::consts::TAU
            } else {
                raw
            }
        };
        let mut phi_cir = angle_about(axis, p1 - center);
        let mut phi_to = angle_about(axis, p2 - center);
        if phi_cir > phi_to {
            // Travelling the other way around passes the circle point first.
            axis = -axis;
            phi_cir = std::f64::consts::TAU - phi_cir;
            phi_to = std::f64::consts::TAU - phi_to;
        }
        let sweep = phi_to;
        let cir_fraction = phi_cir / phi_to;
        let geometry = Geometry::Arc(ArcGeom {
            center,
            u0,
            axis,
            sweep,
            cir_fraction,
        });
        // Orientation: q(u) = R_axis(sweep·u) · slerp(q_from, q_rel, u),
        // which keeps a path-fixed tool orientation path-fixed (the
        // documented "reorientation relative to the circular path"). The
        // slerp direction is picked so the orientation passed nearest the
        // programmed circle-point orientation.
        let q_from = from.rotation.normalize();
        let q_to = to.rotation.normalize();
        let q_sweep = DQuat::from_axis_angle(axis, sweep);
        let q_rel = (q_sweep.inverse() * q_to).normalize();
        let q_rel = if q_from.dot(q_rel) < 0.0 {
            -q_rel
        } else {
            q_rel
        };
        let eval = |q_rel: DQuat, u: f64| -> DQuat {
            (DQuat::from_axis_angle(axis, sweep * u) * slerp_dir(q_from, q_rel, u)).normalize()
        };
        let q_cir = cir.rotation.normalize();
        let short = eval(q_rel, cir_fraction).angle_between(q_cir);
        let long = eval(-q_rel, cir_fraction).angle_between(q_cir);
        let q_to_prepared = if long + 1e-9 < short { -q_rel } else { q_rel };
        Ok((
            Self {
                geometry,
                q_from,
                q_to_prepared,
                q_to,
                v_tcp,
                v_ori,
                zone_mm,
            },
            ArcFlags {
                collinear: false,
                sweep,
                cir_fraction,
            },
        ))
    }

    /// TCP orientation at parameter `u ∈ [0, 1]` of this segment's own
    /// interpolation.
    #[must_use]
    pub fn q_at(&self, u: f64) -> DQuat {
        match &self.geometry {
            Geometry::Line { .. } => slerp_dir(self.q_from, self.q_to_prepared, u).normalize(),
            Geometry::Arc(a) => (DQuat::from_axis_angle(a.axis, a.sweep * u)
                * slerp_dir(self.q_from, self.q_to_prepared, u))
            .normalize(),
        }
    }
}

/// Why a path could not be planned.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum PathError {
    /// Inputs were non-finite, speeds non-positive, or the segment chain
    /// was empty / degenerate.
    Invalid,
    /// Two of a circle's three points are closer than the documented
    /// 0.1 mm minimum.
    PointsTooClose {
        /// Index of the offending segment.
        segment: usize,
    },
    /// The path leaves the workspace.
    Unreachable {
        /// Index of the segment where it happens.
        segment: usize,
        /// Fraction along that segment.
        fraction: f64,
    },
    /// Reachable, but no in-limit solution connected to the start
    /// configuration.
    NoInLimitSolution {
        /// Index of the segment where continuity broke.
        segment: usize,
        /// Fraction along that segment.
        fraction: f64,
    },
}

impl PathError {
    /// The same error re-attributed to segment `segment`.
    #[must_use]
    pub fn with_segment(self, segment: usize) -> Self {
        match self {
            Self::Invalid => Self::Invalid,
            Self::PointsTooClose { .. } => Self::PointsTooClose { segment },
            Self::Unreachable { fraction, .. } => Self::Unreachable { segment, fraction },
            Self::NoInLimitSolution { fraction, .. } => {
                Self::NoInLimitSolution { segment, fraction }
            }
        }
    }
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid => write!(f, "path inputs must be finite with positive speeds"),
            Self::PointsTooClose { .. } => write!(
                f,
                "start, circle and destination points must be at least 0.1 mm apart"
            ),
            Self::Unreachable { fraction, .. } => write!(
                f,
                "the path leaves the workspace {:.0}% along the move",
                fraction * 100.0
            ),
            Self::NoInLimitSolution { fraction, .. } => write!(
                f,
                "no in-limit configuration {:.0}% along the move",
                fraction * 100.0
            ),
        }
    }
}

impl std::error::Error for PathError {}

/// Planner knobs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathOptions {
    /// TCP acceleration (mm/s²); clamped to the model's verified maximum.
    pub a_tcp: f64,
    /// Reorientation acceleration (rad/s²).
    pub a_ori: f64,
    /// Output sample spacing (s).
    pub sample_dt: f64,
    /// Constant transform from the sampled TCP pose to the flange pose
    /// (`tooldata.tframe.inverse()`; identity for tool0).
    pub tcp_to_flange: Pose,
}

impl PathOptions {
    /// Defaults: planning accelerations (A24) and an identity tool.
    #[must_use]
    pub fn new(model: &RobotModel, sample_dt: f64) -> Self {
        Self {
            a_tcp: PLANNING_TCP_ACCEL.min(model.max_tcp_accel),
            a_ori: PLANNING_ORI_ACCEL,
            sample_dt,
            tcp_to_flange: Pose::IDENTITY,
        }
    }
}

/// A planned, sampled path.
#[derive(Clone, Debug, PartialEq)]
pub struct PathPlan {
    /// Joint samples, `t` ascending from 0.
    pub samples: Vec<LinearSample>,
    /// TCP position per sample (robot base frame, mm) — for traces.
    pub tcp: Vec<DVec3>,
    /// Total time (s) after any joint-speed stretch.
    pub duration: f64,
    /// Joint-speed stretch factor (1 = none).
    pub time_scale: f64,
    /// True when any sample sat at the wrist singularity.
    pub passed_wrist_singularity: bool,
    /// Per input segment: the time its corner apex (or final point) is
    /// reached. Same length as the segment slice.
    pub seg_end_times: Vec<f64>,
    /// Total TCP path length (mm), corners included.
    pub length: f64,
}

/// A piece of the composite curve: part of a segment, or a corner blend.
enum Piece {
    Body {
        seg: usize,
        /// Sub-range of the segment's arc-length fraction.
        u0: f64,
        u1: f64,
    },
    Corner {
        /// Hermite control data.
        p0: DVec3,
        m0: DVec3,
        p2: DVec3,
        m2: DVec3,
        /// Junction index (= index of the segment it follows).
        junction: usize,
    },
}

impl Piece {
    fn eval(&self, segs: &[Segment], w: f64) -> DVec3 {
        match self {
            Self::Body { seg, u0, u1 } => segs[*seg].geometry.point(u0 + (u1 - u0) * w),
            Self::Corner { p0, m0, p2, m2, .. } => {
                let w2 = w * w;
                let w3 = w2 * w;
                *p0 * (2.0 * w3 - 3.0 * w2 + 1.0)
                    + *m0 * (w3 - 2.0 * w2 + w)
                    + *p2 * (-2.0 * w3 + 3.0 * w2)
                    + *m2 * (w3 - w2)
            }
        }
    }

    fn length(&self, segs: &[Segment]) -> f64 {
        match self {
            Self::Body { seg, u0, u1 } => segs[*seg].geometry.length() * (u1 - u0),
            Self::Corner { .. } => {
                let mut len = 0.0;
                let mut prev = self.eval(segs, 0.0);
                for k in 1..=32 {
                    let p = self.eval(segs, f64::from(k) / 32.0);
                    len += (p - prev).length();
                    prev = p;
                }
                len
            }
        }
    }
}

/// Plan a multi-segment TCP path with fly-by corners.
///
/// The segment chain must be positionally continuous: each segment starts
/// where the previous ended, and the first starts at the TCP pose implied
/// by `start_joints` (FK ∘ the tool). Interior `zone_mm = 0` junctions
/// are planned as stop points (speed reaches zero there); the final point
/// is always reached exactly.
///
/// # Errors
///
/// [`PathError`] — invalid inputs, or an unreachable / out-of-limit
/// sample, attributed to its segment.
#[allow(clippy::too_many_lines)]
pub fn plan_path(
    model: &RobotModel,
    start_joints: [f64; 6],
    segments: &[Segment],
    opts: &PathOptions,
) -> Result<PathPlan, PathError> {
    if segments.is_empty()
        || !start_joints.iter().all(|v| v.is_finite())
        || !opts.sample_dt.is_finite()
        || opts.sample_dt <= 0.0
        || !opts.a_tcp.is_finite()
        || opts.a_tcp <= 0.0
        || !opts.a_ori.is_finite()
        || opts.a_ori <= 0.0
    {
        return Err(PathError::Invalid);
    }
    for s in segments {
        if !s.v_tcp.is_finite() || s.v_tcp <= 0.0 || !s.v_ori.is_finite() || s.v_ori <= 0.0 {
            return Err(PathError::Invalid);
        }
    }
    let a_tcp = opts.a_tcp.min(model.max_tcp_accel);
    let lens: Vec<f64> = segments.iter().map(|s| s.geometry.length()).collect();

    // Pure reorientation: a single zero-length segment turns in place.
    if segments.len() == 1 && lens[0] < 0.01 {
        return rotation_only(model, start_joints, &segments[0], opts);
    }
    if lens.iter().any(|l| *l < 0.01) {
        // Zero-length segments inside a chain are not blendable; the
        // caller plans them as their own path.
        return Err(PathError::Invalid);
    }

    // Corner radii, capped at half of each neighbor (A26).
    let n = segments.len();
    let mut radii = vec![0.0; n]; // radius after segment i (interior only)
    for i in 0..n - 1 {
        let r = segments[i]
            .zone_mm
            .min(lens[i] / 2.0)
            .min(lens[i + 1] / 2.0)
            .max(0.0);
        radii[i] = if r < 0.05 { 0.0 } else { r };
    }

    // Build the piece list.
    let mut pieces: Vec<Piece> = Vec::new();
    for i in 0..n {
        let cut_start = if i > 0 { radii[i - 1] } else { 0.0 };
        let cut_end = if i < n - 1 { radii[i] } else { 0.0 };
        let u0 = cut_start / lens[i];
        let u1 = 1.0 - cut_end / lens[i];
        if u1 > u0 + 1e-12 {
            pieces.push(Piece::Body { seg: i, u0, u1 });
        }
        if i < n - 1 && radii[i] > 0.0 {
            let u_in = 1.0 - radii[i] / lens[i];
            let u_out = radii[i] / lens[i + 1];
            let p0 = segments[i].geometry.point(u_in);
            let t0 = segments[i].geometry.tangent(u_in);
            let p2 = segments[i + 1].geometry.point(u_out);
            let t2 = segments[i + 1].geometry.tangent(u_out);
            let chord = (p2 - p0).length();
            if chord > 1e-9 {
                pieces.push(Piece::Corner {
                    p0,
                    m0: t0 * chord,
                    p2,
                    m2: t2 * chord,
                    junction: i,
                });
            }
        }
    }

    // Grid nodes along the composite curve.
    struct Node {
        s: f64,
        pos: DVec3,
        /// Index of the piece the interval starting here belongs to.
        piece: usize,
    }
    let piece_lens: Vec<f64> = pieces.iter().map(|p| p.length(segments)).collect();
    let total: f64 = piece_lens.iter().sum();
    if total < 0.01 {
        return Err(PathError::Invalid);
    }
    let ds = (total / 20_000.0).max(0.5);
    let mut nodes: Vec<Node> = vec![Node {
        s: 0.0,
        pos: pieces[0].eval(segments, 0.0),
        piece: 0,
    }];
    // Apex/junction markers: node index per interior junction.
    let mut junction_node = vec![0usize; n - 1];
    let mut s_base = 0.0;
    for (pi, piece) in pieces.iter().enumerate() {
        let len = piece_lens[pi];
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let steps = ((len / ds).ceil() as usize).max(if matches!(piece, Piece::Corner { .. }) {
            16
        } else {
            2
        });
        #[allow(clippy::cast_precision_loss)]
        let steps_f = steps as f64;
        for k in 1..=steps {
            #[allow(clippy::cast_precision_loss)]
            let w = k as f64 / steps_f;
            nodes.push(Node {
                s: s_base + len * w,
                pos: piece.eval(segments, w),
                piece: pi,
            });
            // The corner apex is its midpoint by parameter.
            if let Piece::Corner { junction, .. } = piece
                && k * 2 == steps
            {
                junction_node[*junction] = nodes.len() - 1;
            }
        }
        if let Piece::Corner { junction, .. } = piece
            && junction_node[*junction] == 0
        {
            // Odd step count: take the node nearest the midpoint.
            junction_node[*junction] = nodes.len() - steps / 2 - 1;
        }
        // A sharp (zone 0) junction sits at a body boundary: mark it on
        // the node that ends segment `junction`.
        if let Piece::Body { seg, u1, .. } = piece
            && *seg < n - 1
            && radii[*seg] <= 0.0
            && (*u1 - 1.0).abs() < 1e-12
        {
            junction_node[*seg] = nodes.len() - 1;
        }
        s_base += len;
    }
    let node_count = nodes.len();

    // Orientation spans: junction apexes split the path; each span is one
    // segment's own interpolation (A27).
    let mut bounds = Vec::with_capacity(n + 1);
    bounds.push(0.0);
    for i in 0..n - 1 {
        bounds.push(nodes[junction_node[i]].s);
    }
    bounds.push(total);
    let q_of = |s: f64| -> DQuat {
        let span = bounds.partition_point(|b| *b <= s).clamp(1, n) - 1;
        let lo = bounds[span];
        let hi = bounds[span + 1];
        let u = if hi > lo { (s - lo) / (hi - lo) } else { 1.0 };
        segments[span].q_at(u.clamp(0.0, 1.0))
    };
    let quats: Vec<DQuat> = nodes.iter().map(|nd| q_of(nd.s)).collect();

    // Per-interval speed caps.
    let seg_of_piece = |pi: usize| -> (f64, f64) {
        match &pieces[pi] {
            Piece::Body { seg, .. } => (segments[*seg].v_tcp, segments[*seg].v_ori),
            Piece::Corner { junction, .. } => (
                segments[*junction].v_tcp.min(segments[*junction + 1].v_tcp),
                segments[*junction].v_ori.min(segments[*junction + 1].v_ori),
            ),
        }
    };
    let mut cap = vec![0.0f64; node_count - 1];
    for k in 0..node_count - 1 {
        let (v_tcp, v_ori) = seg_of_piece(nodes[k + 1].piece);
        let dsk = (nodes[k + 1].s - nodes[k].s).max(1e-9);
        let dq = quats[k].angle_between(quats[k + 1]);
        let ori_cap = if dq > 1e-12 {
            v_ori * dsk / dq
        } else {
            f64::INFINITY
        };
        cap[k] = v_tcp.min(ori_cap);
    }

    // Stops: path start/end and zone-0 junctions.
    let mut stop = vec![false; node_count];
    stop[0] = true;
    stop[node_count - 1] = true;
    for i in 0..n - 1 {
        if radii[i] <= 0.0 {
            stop[junction_node[i]] = true;
        }
    }

    // Trapezoidal profile over the grid: forward then backward pass.
    let mut v = vec![0.0f64; node_count];
    for k in 0..node_count - 1 {
        let dsk = nodes[k + 1].s - nodes[k].s;
        let reach = (v[k] * v[k] + 2.0 * a_tcp * dsk).sqrt();
        v[k + 1] = if stop[k + 1] { 0.0 } else { reach.min(cap[k]) };
    }
    for k in (0..node_count - 1).rev() {
        let dsk = nodes[k + 1].s - nodes[k].s;
        let reach = (v[k + 1] * v[k + 1] + 2.0 * a_tcp * dsk).sqrt();
        v[k] = v[k].min(reach);
    }
    let mut t = vec![0.0f64; node_count];
    for k in 0..node_count - 1 {
        let dsk = nodes[k + 1].s - nodes[k].s;
        t[k + 1] = t[k] + 2.0 * dsk / (v[k] + v[k + 1]).max(1e-9);
    }
    let duration = t[node_count - 1];

    // Output samples at dt, then IK.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let out_steps = ((duration / opts.sample_dt).ceil() as usize).max(1);
    let mut samples = Vec::with_capacity(out_steps + 1);
    let mut tcp = Vec::with_capacity(out_steps + 1);
    let mut prev = start_joints;
    let mut singular = false;
    let seg_at = |s: f64| -> (usize, f64) {
        let span = bounds.partition_point(|b| *b <= s).clamp(1, n) - 1;
        let lo = bounds[span];
        let hi = bounds[span + 1];
        let frac = if hi > lo { (s - lo) / (hi - lo) } else { 1.0 };
        (span, frac.clamp(0.0, 1.0))
    };
    for j in 0..=out_steps {
        #[allow(clippy::cast_precision_loss)]
        let tau = (j as f64 * opts.sample_dt).min(duration);
        let k = t.partition_point(|tk| *tk <= tau).clamp(1, node_count - 1) - 1;
        let dt_k = (t[k + 1] - t[k]).max(1e-12);
        let g = ((tau - t[k]) / dt_k).clamp(0.0, 1.0);
        let pos = nodes[k].pos.lerp(nodes[k + 1].pos, g);
        let s_here = nodes[k].s + (nodes[k + 1].s - nodes[k].s) * g;
        let qa = quats[k];
        let qb = if qa.dot(quats[k + 1]) < 0.0 {
            -quats[k + 1]
        } else {
            quats[k + 1]
        };
        let q = (qa * (1.0 - g) + qb * g).normalize();
        let tcp_pose = Pose {
            translation: pos,
            rotation: q,
        };
        let flange = tcp_pose.compose(opts.tcp_to_flange);
        let sol = match ik::nearest_to_seed(model, &flange, &prev) {
            Ok(Some(sol)) => sol,
            Ok(None) => {
                let (seg, fraction) = seg_at(s_here);
                let report = ik::solve_flange(model, &flange).map_err(|_| PathError::Invalid)?;
                return Err(if report.reachable {
                    PathError::NoInLimitSolution {
                        segment: seg,
                        fraction,
                    }
                } else {
                    PathError::Unreachable {
                        segment: seg,
                        fraction,
                    }
                });
            }
            Err(_) => return Err(PathError::Invalid),
        };
        singular |= sol.wrist_singular;
        samples.push(LinearSample {
            t: tau,
            joints: sol.joints,
        });
        tcp.push(pos);
        prev = sol.joints;
    }

    // Joint-speed check: uniform stretch.
    let mut worst: f64 = 1.0;
    for pair in samples.windows(2) {
        let dt_k = pair[1].t - pair[0].t;
        if dt_k <= 1e-9 {
            continue;
        }
        for ((new, old), lim) in pair[1]
            .joints
            .iter()
            .zip(&pair[0].joints)
            .zip(&model.limits)
        {
            let speed = (new - old).abs() / dt_k;
            worst = worst.max(speed / lim.max_speed);
        }
    }
    let time_scale = if worst > 1.0 + 1e-9 {
        worst * (1.0 + 1e-6)
    } else {
        1.0
    };
    if time_scale > 1.0 {
        for s in &mut samples {
            s.t *= time_scale;
        }
    }
    let mut seg_end_times: Vec<f64> = (0..n - 1)
        .map(|i| t[junction_node[i]] * time_scale)
        .collect();
    seg_end_times.push(duration * time_scale);

    Ok(PathPlan {
        samples,
        tcp,
        duration: duration * time_scale,
        time_scale,
        passed_wrist_singularity: singular,
        seg_end_times,
        length: total,
    })
}

/// A zero-length segment: turn in place at the reorientation speed.
fn rotation_only(
    model: &RobotModel,
    start_joints: [f64; 6],
    seg: &Segment,
    opts: &PathOptions,
) -> Result<PathPlan, PathError> {
    let angle = seg.q_from.angle_between(seg.q_to);
    let pos = seg.geometry.point(0.0);
    if angle < 1e-9 {
        // Start equals end: nothing to do.
        return Ok(PathPlan {
            samples: vec![LinearSample {
                t: 0.0,
                joints: start_joints,
            }],
            tcp: vec![pos],
            duration: 0.0,
            time_scale: 1.0,
            passed_wrist_singularity: false,
            seg_end_times: vec![0.0],
            length: 0.0,
        });
    }
    let profile =
        Trapezoid::new(seg.v_ori / angle, opts.a_ori / angle).ok_or(PathError::Invalid)?;
    let duration = profile.duration();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let steps = ((duration / opts.sample_dt).ceil() as usize).max(1);
    let mut samples = Vec::with_capacity(steps + 1);
    let mut tcp = Vec::with_capacity(steps + 1);
    let mut prev = start_joints;
    let mut singular = false;
    for j in 0..=steps {
        #[allow(clippy::cast_precision_loss)]
        let tau = (j as f64 * opts.sample_dt).min(duration);
        let u = profile.sample(tau);
        let q = seg.q_at(u);
        let flange = Pose {
            translation: pos,
            rotation: q,
        }
        .compose(opts.tcp_to_flange);
        let sol = match ik::nearest_to_seed(model, &flange, &prev) {
            Ok(Some(sol)) => sol,
            Ok(None) => {
                let report = ik::solve_flange(model, &flange).map_err(|_| PathError::Invalid)?;
                return Err(if report.reachable {
                    PathError::NoInLimitSolution {
                        segment: 0,
                        fraction: u,
                    }
                } else {
                    PathError::Unreachable {
                        segment: 0,
                        fraction: u,
                    }
                });
            }
            Err(_) => return Err(PathError::Invalid),
        };
        singular |= sol.wrist_singular;
        samples.push(LinearSample {
            t: tau,
            joints: sol.joints,
        });
        tcp.push(pos);
        prev = sol.joints;
    }
    // Joint-speed stretch, as in the main path.
    let mut worst: f64 = 1.0;
    for pair in samples.windows(2) {
        let dt_k = pair[1].t - pair[0].t;
        if dt_k <= 1e-9 {
            continue;
        }
        for ((new, old), lim) in pair[1]
            .joints
            .iter()
            .zip(&pair[0].joints)
            .zip(&model.limits)
        {
            worst = worst.max(((new - old).abs() / dt_k) / lim.max_speed);
        }
    }
    let time_scale = if worst > 1.0 + 1e-9 {
        worst * (1.0 + 1e-6)
    } else {
        1.0
    };
    if time_scale > 1.0 {
        for s in &mut samples {
            s.t *= time_scale;
        }
    }
    Ok(PathPlan {
        samples,
        tcp,
        duration: duration * time_scale,
        time_scale,
        passed_wrist_singularity: singular,
        seg_end_times: vec![duration * time_scale],
        length: 0.0,
    })
}

/// FK of the TCP (flange ∘ tool) for chaining path starts.
#[must_use]
pub fn tcp_pose(model: &RobotModel, joints: &[f64; 6], tcp_to_flange: &Pose) -> Pose {
    // flange = tcp ∘ tcp_to_flange  ⇒  tcp = flange ∘ tcp_to_flange⁻¹
    fk::flange_pose(model, joints).compose(tcp_to_flange.inverse())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::fk::flange_pose;
    use std::f64::consts::{FRAC_PI_2, TAU};

    fn model() -> RobotModel {
        RobotModel::irb4600_40_255()
    }

    fn pose(x: f64, y: f64, z: f64, q: DQuat) -> Pose {
        Pose {
            translation: DVec3::new(x, y, z),
            rotation: q,
        }
    }

    #[test]
    fn arc_through_three_points_is_exact() {
        // Quarter circle of radius 300 around (1300, 0, 1300), in the XZ
        // plane: start (1600,0,1300), cir at 45°, end (1300,0,1600).
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let s2 = 300.0 / f64::sqrt(2.0);
        let from = pose(1600.0, 0.0, 1300.0, q);
        let cir = pose(1300.0 + s2, 0.0, 1300.0 + s2, q);
        let to = pose(1300.0, 0.0, 1600.0, q);
        let (seg, flags) = Segment::arc(&from, &cir, &to, 500.0, 3.0, 0.0).unwrap();
        assert!(!flags.collinear);
        assert!((flags.sweep - FRAC_PI_2).abs() < 1e-9, "{}", flags.sweep);
        assert!((flags.cir_fraction - 0.5).abs() < 1e-9);
        assert!((seg.geometry.length() - 300.0 * FRAC_PI_2).abs() < 1e-6);
        // Every sampled point is on the circle, and the midpoint is cir.
        for k in 0..=32 {
            let p = seg.geometry.point(f64::from(k) / 32.0);
            let r = (p - DVec3::new(1300.0, 0.0, 1300.0)).length();
            assert!((r - 300.0).abs() < 1e-9, "radius {r}");
        }
        let mid = seg.geometry.point(0.5);
        assert!((mid - cir.translation).length() < 1e-9);
    }

    #[test]
    fn collinear_circle_points_become_a_line() {
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let from = pose(1000.0, 0.0, 1300.0, q);
        let cir = pose(1200.0, 0.0, 1300.0, q);
        let to = pose(1400.0, 0.0, 1300.0, q);
        let (seg, flags) = Segment::arc(&from, &cir, &to, 500.0, 3.0, 0.0).unwrap();
        assert!(flags.collinear);
        assert!(matches!(seg.geometry, Geometry::Line { .. }));
        assert!((seg.geometry.length() - 400.0).abs() < 1e-9);
    }

    #[test]
    fn too_close_circle_points_are_refused() {
        let q = DQuat::IDENTITY;
        let from = pose(1000.0, 0.0, 1300.0, q);
        let cir = pose(1000.05, 0.0, 1300.0, q);
        let to = pose(1400.0, 0.0, 1300.0, q);
        assert!(matches!(
            Segment::arc(&from, &cir, &to, 500.0, 3.0, 0.0),
            Err(PathError::PointsTooClose { .. })
        ));
    }

    #[test]
    fn path_fixed_orientation_stays_path_fixed_on_an_arc() {
        // The documented MoveC property: same orientation relative to the
        // path at start and destination ⇒ unchanged relative orientation
        // throughout. Build such a pair: end orientation = start rotated
        // by the sweep about the circle axis.
        let center = DVec3::new(1300.0, 0.0, 1300.0);
        let axis = DVec3::Y;
        let q0 = DQuat::from_rotation_y(FRAC_PI_2);
        let sweep = FRAC_PI_2;
        let p = |ang: f64| center + DQuat::from_axis_angle(axis, ang) * DVec3::new(300.0, 0.0, 0.0);
        let q_at = |ang: f64| DQuat::from_axis_angle(axis, ang) * q0;
        // Note: axis here must match the arc's own travel axis; if the
        // constructor flips it, the relative-orientation check still
        // holds because both position and orientation flip together.
        let from = pose(p(0.0).x, p(0.0).y, p(0.0).z, q_at(0.0));
        let cir = Pose {
            translation: p(sweep / 2.0),
            rotation: q_at(sweep / 2.0),
        };
        let to = Pose {
            translation: p(sweep),
            rotation: q_at(sweep),
        };
        let (seg, flags) = Segment::arc(&from, &cir, &to, 500.0, 3.0, 0.0).unwrap();
        assert!(!flags.collinear);
        for k in 0..=16 {
            let u = f64::from(k) / 16.0;
            let tangent = seg.geometry.tangent(u);
            let q = seg.q_at(u);
            // The tool Z in the tangent frame must be constant: compare
            // the angle between tool Z and the tangent.
            let tool_z = q * DVec3::Z;
            let cos = tool_z.dot(tangent);
            let expect = (q_at(0.0) * DVec3::Z).dot(seg.geometry.tangent(0.0));
            assert!((cos - expect).abs() < 1e-6, "u={u}: {cos} vs {expect}");
        }
    }

    #[test]
    fn corner_blend_stays_inside_the_zone_sphere() {
        // Two straight 90° segments with a 50 mm zone: the corner must
        // start/end on the zone sphere and never leave it, and the via
        // point itself must not be attained (documented fly-by).
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let start_joints = ik_seed(&m, &pose(1300.0, -300.0, 1300.0, q));
        let via = DVec3::new(1300.0, 0.0, 1300.0);
        let s1 = Segment::line(
            &pose(1300.0, -300.0, 1300.0, q),
            &pose(1300.0, 0.0, 1300.0, q),
            500.0,
            3.0,
            50.0,
        );
        let s2 = Segment::line(
            &pose(1300.0, 0.0, 1300.0, q),
            &pose(1300.0, 0.0, 1600.0, q),
            500.0,
            3.0,
            0.0,
        );
        let opts = PathOptions::new(&m, 0.005);
        let plan = plan_path(&m, start_joints, &[s1, s2], &opts).unwrap();
        let mut min_dist_to_via = f64::INFINITY;
        for s in &plan.samples {
            let p = flange_pose(&m, &s.joints).translation;
            min_dist_to_via = min_dist_to_via.min((p - via).length());
            // Inside the corner region the TCP stays within the zone.
            let on_seg1 = (p.x - 1300.0).abs() < 0.5 && p.y < -50.0;
            let on_seg2 = (p.x - 1300.0).abs() < 0.5 && p.z > 1350.0;
            if !on_seg1 && !on_seg2 {
                assert!(
                    (p - via).length() <= 50.0 + 0.5,
                    "corner point {p} leaves the 50 mm zone"
                );
            }
        }
        assert!(
            min_dist_to_via > 5.0,
            "fly-by must not attain the via point (closest {min_dist_to_via} mm)"
        );
        assert!(
            min_dist_to_via < 50.0,
            "corner should cut inside the zone (closest {min_dist_to_via} mm)"
        );
        // End point exact.
        let end = flange_pose(&m, &plan.samples.last().unwrap().joints).translation;
        assert!((end - DVec3::new(1300.0, 0.0, 1600.0)).length() < 0.05);
        // Junction time is between start and end.
        assert!(plan.seg_end_times[0] > 0.0 && plan.seg_end_times[0] < plan.duration);
        assert!((plan.seg_end_times[1] - plan.duration).abs() < 1e-9);
    }

    #[test]
    fn fine_junction_brings_speed_to_zero_mid_path() {
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let a = pose(1300.0, -200.0, 1300.0, q);
        let b = pose(1300.0, 0.0, 1300.0, q);
        let c = pose(1300.0, 0.0, 1500.0, q);
        let start_joints = ik_seed(&m, &a);
        let s1 = Segment::line(&a, &b, 400.0, 3.0, 0.0); // stop at b
        let s2 = Segment::line(&b, &c, 400.0, 3.0, 0.0);
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, start_joints, &[s1, s2], &opts).unwrap();
        // TCP speed near the junction time dips to ~0.
        let tj = plan.seg_end_times[0];
        let mut v_at_junction = f64::INFINITY;
        for w in plan.samples.windows(2) {
            let mid = (w[0].t + w[1].t) / 2.0;
            if (mid - tj).abs() < 0.02 {
                let p0 = flange_pose(&m, &w[0].joints).translation;
                let p1 = flange_pose(&m, &w[1].joints).translation;
                v_at_junction = v_at_junction.min((p1 - p0).length() / (w[1].t - w[0].t));
            }
        }
        assert!(
            v_at_junction < 60.0,
            "speed at a fine junction was {v_at_junction} mm/s"
        );
        // And the via point IS attained for a stop.
        let mut min_d = f64::INFINITY;
        for s in &plan.samples {
            let p = flange_pose(&m, &s.joints).translation;
            min_d = min_d.min((p - b.translation).length());
        }
        assert!(min_d < 0.5, "stop point missed by {min_d} mm");
    }

    #[test]
    fn trapezoid_timing_on_a_single_line() {
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let a = pose(1300.0, -250.0, 1300.0, q);
        let b = pose(1300.0, 250.0, 1300.0, q);
        let start_joints = ik_seed(&m, &a);
        let seg = Segment::line(&a, &b, 250.0, 3.0, 0.0);
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, start_joints, &[seg], &opts).unwrap();
        // 500 mm at 250 mm/s with a 15 m/s² ramp: d/v + v/a ≈ 2.0167 s.
        let expect = 500.0 / 250.0 + 250.0 / PLANNING_TCP_ACCEL;
        assert!(
            (plan.duration - expect).abs() < 0.03,
            "{} vs {expect}",
            plan.duration
        );
        // Peak TCP speed stays at the programmed value.
        let mut peak = 0.0f64;
        for w in plan.samples.windows(2) {
            let p0 = flange_pose(&m, &w[0].joints).translation;
            let p1 = flange_pose(&m, &w[1].joints).translation;
            let dt = w[1].t - w[0].t;
            if dt > 1e-9 {
                peak = peak.max((p1 - p0).length() / dt);
            }
        }
        assert!(peak <= 250.0 * 1.03, "peak {peak}");
        assert!(peak > 230.0, "never reached cruise: {peak}");
    }

    #[test]
    fn full_circle_from_two_arcs_returns_home() {
        // The north-star cut: a full circle as two half-circle MoveC
        // segments, blended through nothing (fine at the seam start and
        // end to keep the check simple).
        let m = model();
        let center = DVec3::new(1300.0, 0.0, 1300.0);
        let r = 150.0;
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let p = |ang: f64| {
            pose(
                center.x + r * ang.cos(),
                center.y + r * ang.sin(),
                center.z,
                q,
            )
        };
        let (arc1, f1) = Segment::arc(
            &p(0.0),
            &p(FRAC_PI_2),
            &p(std::f64::consts::PI),
            300.0,
            3.0,
            0.0,
        )
        .unwrap();
        let (arc2, f2) = Segment::arc(
            &p(std::f64::consts::PI),
            &p(1.5 * std::f64::consts::PI),
            &p(TAU - 1e-9),
            300.0,
            3.0,
            0.0,
        )
        .unwrap();
        assert!(!f1.collinear && !f2.collinear);
        let start_joints = ik_seed(&m, &p(0.0));
        let opts = PathOptions::new(&m, 0.005);
        let plan = plan_path(&m, start_joints, &[arc1, arc2], &opts).unwrap();
        // Every sample is on the circle (in the XY plane through center).
        for s in &plan.samples {
            let tcp = flange_pose(&m, &s.joints).translation;
            let radial = ((tcp - center) * DVec3::new(1.0, 1.0, 0.0)).length();
            assert!((radial - r).abs() < 0.6, "off circle by {}", radial - r);
            assert!((tcp.z - center.z).abs() < 0.6);
        }
        let end = flange_pose(&m, &plan.samples.last().unwrap().joints).translation;
        assert!((end - p(TAU - 1e-9).translation).length() < 0.05);
        // Path length ≈ 2πr.
        assert!((plan.length - TAU * r).abs() < 1.0, "{}", plan.length);
    }

    #[test]
    fn reorientation_speed_limits_the_path() {
        // A short line with a big orientation change: time must come from
        // v_ori, not v_tcp.
        let m = model();
        let q0 = DQuat::from_rotation_y(FRAC_PI_2);
        let q1 = q0 * DQuat::from_rotation_z(1.0); // 1 rad about tool axis
        let a = pose(1300.0, 0.0, 1300.0, q0);
        let b = pose(1300.0, 40.0, 1300.0, q1);
        let start_joints = ik_seed(&m, &a);
        let seg = Segment::line(&a, &b, 1000.0, 0.5, 0.0);
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, start_joints, &[seg], &opts).unwrap();
        // 1 rad at 0.5 rad/s ⇒ at least 2 s.
        assert!(plan.duration > 1.9, "duration {}", plan.duration);
    }

    #[test]
    fn joint_speed_limit_stretches_time() {
        // A long, fast sideways sweep: at the path middle the triangular
        // profile peaks near √(a·d) ≈ 4.9 m/s, which would spin axis 1 at
        // ~216°/s past its 175°/s limit — the plan must stretch, and after
        // stretching every axis is legal.
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let a = pose(1300.0, -800.0, 1300.0, q);
        let b = pose(1300.0, 800.0, 1300.0, q);
        let start_joints = ik_seed(&m, &a);
        let seg = Segment::line(&a, &b, 7000.0, 10.0, 0.0);
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, start_joints, &[seg], &opts).unwrap();
        assert!(plan.time_scale > 1.1, "scale {}", plan.time_scale);
        for pair in plan.samples.windows(2) {
            let dt = pair[1].t - pair[0].t;
            if dt <= 1e-9 {
                continue;
            }
            for ((new, old), lim) in pair[1].joints.iter().zip(&pair[0].joints).zip(&m.limits) {
                assert!((new - old).abs() / dt <= lim.max_speed * (1.0 + 1e-6));
            }
        }
    }

    #[test]
    fn empty_and_invalid_inputs() {
        let m = model();
        let opts = PathOptions::new(&m, 0.01);
        assert_eq!(plan_path(&m, [0.0; 6], &[], &opts), Err(PathError::Invalid));
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let seg = Segment::line(
            &pose(1300.0, 0.0, 1300.0, q),
            &pose(1300.0, 100.0, 1300.0, q),
            -1.0,
            3.0,
            0.0,
        );
        assert_eq!(
            plan_path(&m, [0.0; 6], &[seg], &opts),
            Err(PathError::Invalid)
        );
    }

    /// IK a flange pose to joints for test setup (panics on failure).
    fn ik_seed(m: &RobotModel, flange: &Pose) -> [f64; 6] {
        ik::nearest_to_seed(m, flange, &[0.0, 0.3, -0.2, 0.0, 0.6, 0.0])
            .unwrap()
            .expect("test pose must be reachable")
            .joints
    }
}
