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
//! - The tool turns in a zone of its own: "Two different zones (ranges)
//!   can be defined for each position: The position zone for the TCP
//!   path. The reorientation and additional axis zone" (p. 1822).
//!   `pzone_ori` is its radius, "defined as the distance of the TCP from
//!   the programmed point in mm", and `zone_ori` is "the zone size for
//!   the tool reorientation in degrees" (p. 1826). "The smallest of the
//!   following relations determine the size": `pzone_ori` over the
//!   "length of movement P1 - P2" and `zone_ori` over the "angle of tool
//!   reorientation P1 - P2" (p. 1824). A result "smaller than the
//!   position zone … will be set to the same size as the position zone.
//!   The exception is if there is no (or almost no) TCP position
//!   movement": then "the position zone can be reduced to the size of
//!   the reorientation and additional axis zone" (p. 1823).
//! - MoveC: the TCP "is moved circularly at a constant programmed
//!   velocity"; "the reorientation is performed relative to the circular
//!   path"; "the orientation in the circle point is not reached. It is
//!   only used to distinguish between two possible directions of
//!   reorientation"; collinear points "result in a linear movement";
//!   minimum 0.1 mm between each pair of points (§1.145 pp. 409–411).
//! - Maximum TCP acceleration for the IRB 4600-40/2.55: 49 m/s²
//!   (PS IRB 4600 3HAC032885-001 rev AK §1.5.5 p. 51); the planner never
//!   exceeds [`crate::model::RobotModel::max_tcp_accel`].
//! - MoveL: "If it is not possible to attain the programmed velocity for
//!   the reorientation or for the external axes then the velocity of the
//!   TCP will be reduced" (MoveL, p. 465). The manual gives no rule for
//!   how much; the limits below are OpenStation's model.
//!
//! How the speed along the path is limited. The path is cut into short
//! intervals (0.5 mm on ordinary paths). Each interval gets a speed cap,
//! the smallest of: the programmed TCP speed, the programmed
//! reorientation speed, the axis speed limits (from the joint angles
//! along the path), the path curvature and the change of the
//! reorientation rate ([`SpeedLimit`]). A forward and a backward pass
//! then accelerate and brake between the caps. A slow stretch therefore
//! slows only itself; the rest of the path keeps its programmed speed.
//! Output samples are taken on the curve itself, at the path distance a
//! constant acceleration reaches inside the interval.
//!
//! The reorientation rate and its change are read per interval from the
//! tool's orientation at the interval's two ends. One place needs more:
//! the reorientation zone of a fly-by point where the path turns by more
//! than 150° (a near reversal). The zone is then only a millimetre or
//! two long, its edge falls inside one interval, and the tool's turning
//! changes fastest right at that edge; there the two are also read from
//! the zone's own blend formula and the larger reading counts. Paths
//! without such a point are planned without it, unchanged.
//!
//! What is assumed (logged in `docs/decisions.md`):
//! // ASSUMPTION: A-M3-1 — the total TCP acceleration (along the path
//! // plus toward the centre of a curve) stays within the planning
//! // acceleration, split as a friction circle: at the curvature cap the
//! // centripetal share is 80 % ([`NORMAL_SHARE`]) and the rest is left
//! // for speeding up and braking. ABB documents no corner or arc speed
//! // rule, so tight corners and small arcs run slower than programmed
//! // here; a controller may differ.
//! // ASSUMPTION: A-M3-2 — the tool's angular acceleration stays within
//! // the reorientation planning acceleration. Its two shares (from
//! // speeding up along the path, and from the turning rate changing
//! // along the path, capped at 80 % as well) are added up, not combined
//! // as a circle: they can point the same way. ABB publishes no
//! // reorientation acceleration.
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
//! // ASSUMPTION: A-M3-3 — how the tool turns through a fly-by point. The
//! // manual gives the size of the reorientation zone, not the curve
//! // inside it, and not which of the two moves "P1 - P2" is. Here the
//! // size is worked out for each side of the point against that side's
//! // move, is never below the position zone and never above half the
//! // move. The move's "angle of tool reorientation" is the angle the
//! // tool turns on it; on an arc that is the turn with the circle plus
//! // the turn relative to it, not the angle between the two programmed
//! // orientations. Outside the zone the tool follows the move's own
//! // interpolation at the TCP's place on the move; inside, from the
//! // zone's edge on the way in to its edge on the way out, the
//! // orientation is a smooth blend that leaves and joins the two moves
//! // with their own turning rates (no jump of the angular velocity).
//! // The zone's edges are measured along each move from the programmed
//! // point (the same as the manual's distance on a line, slightly more
//! // on an arc). Where one move hardly turns the tool and the other
//! // does, the quiet side's zone is limited (to twice the other side's
//! // when it does not turn at all) so that the blend never turns the
//! // tool the wrong way first; that side can then be smaller than the
//! // manual's relations give. A move shorter than [`SMALL_MOVE_MM`]
//! // counts as "almost no TCP position movement". A zone that is run as
//! // a stop (A-M3-13) has no reorientation zone either: the tool
//! // reaches the programmed orientation at the stop. This replaces A27
//! // (the via orientation reached at the corner apex).
//! // ASSUMPTION: A-M3-13 — a zone on a point where the path turns
//! // straight back on itself has a corner blend of no length; it is
//! // planned as a stop (details at the corner radii in [`plan_path`]).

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

/// Share of the planning acceleration that the turn of the path (or of
/// the reorientation rate) may use at its speed cap; the remaining
/// `sqrt(1 − 0.8²) = 60 %` stays available along the path.
/// ASSUMPTION A-M3-1 / A-M3-2.
pub const NORMAL_SHARE: f64 = 0.8;

/// The whole-path stretch ([`PathPlan::time_scale`]) that the local
/// axis-speed caps may leave behind: a joint rate is averaged over one
/// check interval, so a sample can read slightly more. Measured up to
/// 1.006 on moves that pass 0.1° to 1° from the wrist singularity. A
/// larger stretch means the caps did not hold somewhere, and is reported
/// per move ([`PathPlan::joint_speed_delay`]).
pub const RESIDUAL_STRETCH: f64 = 1.01;

/// Joint angles are solved along the path at least this often (mm of
/// path) to find the axis-speed cap.
const CHECK_SPACING_MM: f64 = 8.0;

/// … and at least every this much reorientation (rad).
const CHECK_ANGLE: f64 = 0.008_726_646_259_971_648; // 0.5°

/// Two neighbouring joint checks are bisected (down to the grid) while
/// any axis moves more than this between them (rad).
const CHECK_JOINT_STEP: f64 = 0.017_453_292_519_943_295; // 1°

/// Joint checks per corner blend (at least).
const CHECKS_PER_CORNER: usize = 4;

/// Panels of a corner blend's arc-length table.
const CORNER_TABLE: usize = 64;

/// A corner blend whose two ends are closer than this (mm) has no
/// length: the path turns straight back there (A-M3-13).
const BLEND_MIN_CHORD: f64 = 1e-9;

/// A fly-by point where the path turns by more than this (rad, 150°;
/// the angle between the two moves' directions at the point) counts as a
/// near reversal: in its reorientation zone the tool's turning is read
/// from the orientation blend's own formula as well as from the planning
/// grid (details where the planner works out the reorientation per
/// interval).
///
/// Why 150°. The corner blend's chord is `2·r·cos(turn/2)`, so from here
/// on the zone has under about a quarter of the two zone radii of path
/// to turn the tool on, and how fast the turning rate changes at the
/// zone's edges grows with that squeeze. Measured with the grid alone,
/// on a z5 point between two v50 or v200 moves that turn the tool: the
/// angular acceleration read at most 1.05 times its planning value at a
/// turn of 165°, 1.18 at 170°, 1.33 at 173° and 1.58 at 176°; over
/// 60 000 random paths no reading was over 1.15 on a path whose sharpest
/// fly-by turn is under 167°. 150° leaves room below that. OpenStation's
/// choice, not a rule of any manual.
const NEAR_REVERSAL_TURN: f64 = 2.617_993_877_991_494_3; // 150°

/// How closely [`OriBlend::steepest`] reads a blend: at least once per
/// this share of the reorientation zone.
const BLEND_READ_SHARE: f64 = 1.0 / 32.0;

/// A move shorter than this (mm) is "almost no TCP position movement"
/// (§3.102 p. 1823): the position zone of a fly-by point at either end
/// of it shrinks to the reorientation zone worked out for that move.
/// ASSUMPTION A-M3-3 (the manual gives no number).
pub const SMALL_MOVE_MM: f64 = 1.0;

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
    /// Radius of the reorientation zone into the next segment, as mm of
    /// TCP distance from the programmed point (`pzone_ori`). The zone is
    /// never smaller than the position zone; a negative or NaN value
    /// counts as 0. Set with [`Segment::with_reorientation_zone`].
    pub zone_ori_mm: f64,
    /// The reorientation zone into the next segment as an angle of tool
    /// reorientation (rad, `zone_ori`); infinite = no limit by angle. A
    /// negative or NaN value counts as 0.
    pub zone_ori_rad: f64,
    /// Factor on the planning accelerations for this segment (1 = the
    /// planner's values). A corner between two segments uses the smaller
    /// of their factors. Set with [`Segment::with_accel_scale`].
    pub accel_scale: f64,
}

/// The constant turning rate of [`slerp_dir`] from `a` to `b`: a rotation
/// vector (rad) per unit of its parameter, in the frame of the
/// interpolated orientation (the rotation axis is the same in every
/// such frame).
fn slerp_rate(a: DQuat, b: DQuat) -> DVec3 {
    let theta = a.dot(b).clamp(-1.0, 1.0).acos();
    if theta < 1e-9 || theta.sin().abs() < 1e-9 {
        // The cases `slerp_dir` treats as no turn.
        return DVec3::ZERO;
    }
    let rel = a.inverse() * b;
    let v = DVec3::new(rel.x, rel.y, rel.z);
    let n = v.length();
    if n < 1e-300 {
        return DVec3::ZERO;
    }
    v * (2.0 * theta / n)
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
            zone_ori_mm: zone_mm,
            zone_ori_rad: f64::INFINITY,
            accel_scale: 1.0,
        }
    }

    /// The same segment with its planning accelerations multiplied by
    /// `scale` (see [`Segment::accel_scale`]). The planner refuses a
    /// scale that is not finite and positive.
    #[must_use]
    pub fn with_accel_scale(mut self, scale: f64) -> Self {
        self.accel_scale = scale;
        self
    }

    /// The same segment with the reorientation zone of its end point:
    /// `mm` is `pzone_ori` (TCP distance from the programmed point) and
    /// `rad` is `zone_ori` (angle of tool reorientation). Without this
    /// call the reorientation zone is the position zone
    /// ([`Segment::line`] and [`Segment::arc`] set `zone_ori_mm` to
    /// `zone_mm` and no limit by angle). How the planner uses the two:
    /// the module comment, A-M3-3.
    #[must_use]
    pub fn with_reorientation_zone(mut self, mm: f64, rad: f64) -> Self {
        self.zone_ori_mm = mm;
        self.zone_ori_rad = rad;
        self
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
                zone_ori_mm: zone_mm,
                zone_ori_rad: f64::INFINITY,
                accel_scale: 1.0,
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

    /// How fast [`Segment::q_at`] turns at `u`: a rotation vector (rad)
    /// per unit of `u`, in the frame of the orientation at `u`.
    fn rate_at(&self, u: f64) -> DVec3 {
        let own = slerp_rate(self.q_from, self.q_to_prepared);
        match &self.geometry {
            Geometry::Line { .. } => own,
            // q = A·S with A the turn about the circle axis and S the
            // interpolation relative to the path: the rate of A, seen
            // from S, plus the rate of S.
            Geometry::Arc(a) => {
                let relative = slerp_dir(self.q_from, self.q_to_prepared, u);
                relative.inverse() * (a.axis * a.sweep) + own
            }
        }
    }

    /// The angle (rad) the tool turns over this segment's own
    /// interpolation: the "angle of tool reorientation P1 - P2" that
    /// `zone_ori` is set against (§3.102 p. 1824; this reading for arcs:
    /// A-M3-3). On a line that is the angle between the two programmed
    /// orientations. On an arc it is the turn the tool performs, with
    /// the circle and relative to it, which can be more than the angle
    /// between the two orientations (a tool fixed to the path over a
    /// 270° arc turns 270°, and its end orientations are 90° apart).
    #[must_use]
    pub fn turned_angle(&self) -> f64 {
        match &self.geometry {
            Geometry::Line { .. } => {
                rotation_vector((self.q_from.inverse() * self.q_to).normalize()).length()
            }
            // The size of the arc's turning rate is the same all along
            // it: the turn relative to the path is about its own axis,
            // which leaves the angle between that axis and the circle's
            // axis as it is. So the rate anywhere is the whole turn.
            Geometry::Arc(_) => self.rate_at(0.0).length(),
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
    /// Keep the speed profile over the planning grid in
    /// [`PathPlan::profile`] (off by default: it is one entry per grid
    /// point).
    pub keep_profile: bool,
}

impl PathOptions {
    /// Defaults: planning accelerations (A24), an identity tool and no
    /// kept profile.
    #[must_use]
    pub fn new(model: &RobotModel, sample_dt: f64) -> Self {
        Self {
            a_tcp: PLANNING_TCP_ACCEL.min(model.max_tcp_accel),
            a_ori: PLANNING_ORI_ACCEL,
            sample_dt,
            tcp_to_flange: Pose::IDENTITY,
            keep_profile: false,
        }
    }
}

/// What holds the TCP speed down on a stretch of the path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum SpeedLimit {
    /// The programmed TCP speed itself.
    Programmed,
    /// The programmed reorientation speed.
    Reorientation,
    /// The curve of the TCP path (a corner or a small arc).
    Curvature,
    /// A change of the reorientation rate along the path.
    ReorientationCurve,
    /// The speed limit of one axis.
    JointSpeed {
        /// Axis index, 0-based.
        axis: usize,
    },
}

/// One point of the planned speed profile ([`PathPlan::profile`]).
/// `a_t_max`, `cap` and `limit` describe the grid interval that starts
/// at this point (for the last point: the interval that ends there).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfilePoint {
    /// Path length from the start (mm).
    pub s: f64,
    /// Time from the start (s).
    pub t: f64,
    /// Planned TCP speed here (mm/s).
    pub v: f64,
    /// Acceleration along the path that the interval may use (mm/s²):
    /// what the planning acceleration leaves after the turn of the path
    /// and of the reorientation at the interval's higher speed.
    pub a_t_max: f64,
    /// Speed cap of the interval (mm/s).
    pub cap: f64,
    /// What sets `cap`.
    pub limit: SpeedLimit,
}

/// A stretch of one segment whose speed cap is below the programmed TCP
/// speed, and why.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlowSpan {
    /// Index of the input segment (a corner is split at its apex).
    pub segment: usize,
    /// Where the stretch starts, as a fraction of the segment.
    pub from: f64,
    /// Where it ends, as a fraction of the segment.
    pub to: f64,
    /// What holds the speed down; for [`SpeedLimit::JointSpeed`] the
    /// axis at the slowest point.
    pub limit: SpeedLimit,
    /// The lowest speed cap on the stretch (mm/s).
    pub lowest: f64,
}

/// How close one input segment comes to each singularity: for each kind,
/// the smallest [`ik::SingularityDistance`] over the output samples of the
/// segment, with the time it is first reached (s from the path start).
///
/// A sample belongs to the segment whose time span holds it, the spans
/// split at the times of [`PathPlan::seg_end_times`] (a corner apex), the
/// same split as the moves' times. A segment too short to hold a sample
/// is read at its start, middle and end, between the samples around them
/// ([`joints_at`]), so every time lies inside the segment's own span.
///
/// The distance is the smallest one read. The time is that of the first
/// reading within a small margin of it (1e-9 rad for the wrist and the
/// elbow, 1e-6 mm for the shoulder): a move can hold its minimum
/// for a while (on a vertical line the wrist centre keeps its distance
/// from the axis-1 line), and its readings then differ in their last bits
/// only, so the lowest of them is a matter of rounding and would put the
/// time anywhere in the hold. The first moment of the hold does not
/// depend on that rounding. On a pass near a singularity the time is that
/// of the lowest reading at ordinary speeds. Near a smooth minimum
/// `d(t) = d0 + k * (t - t0)^2` the readings within the margin lie within
/// `sqrt(margin / k)` of `t0`, so on a very slow pass the time can move
/// earlier, to the first reading within the margin of the lowest: a MoveL
/// at 2 mm/s whose wrist centre passes 50 mm from the axis-1 line
/// (`k = 0.04 mm/s^2`) is timed one 4 ms sample early, and slower passes
/// by more samples. The distance at the reported time is then within the
/// margin of the reported distance, so the pair (distance, time) agrees
/// to within the margin, not exactly. (docs/decisions.md, package
/// M3-c11.)
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SegmentClosest {
    /// Axis 5 from 0°/180° (rad), and when (s).
    pub wrist: (f64, f64),
    /// The wrist centre from the axis-1 line (mm), and when (s).
    pub shoulder: (f64, f64),
    /// The elbow from straight or folded (rad), and when (s).
    pub elbow: (f64, f64),
}

impl SegmentClosest {
    /// Nothing seen yet: every distance infinite.
    pub const FAR: Self = Self {
        wrist: (f64::INFINITY, 0.0),
        shoulder: (f64::INFINITY, 0.0),
        elbow: (f64::INFINITY, 0.0),
    };

    /// (smallest distance, time) for one kind.
    #[must_use]
    pub fn of(&self, kind: ik::SingularityKind) -> (f64, f64) {
        match kind {
            ik::SingularityKind::Wrist => self.wrist,
            ik::SingularityKind::Shoulder => self.shoulder,
            ik::SingularityKind::Elbow => self.elbow,
        }
    }

    /// The (distance, time) slot of one kind.
    fn slot_mut(&mut self, kind: ik::SingularityKind) -> &mut (f64, f64) {
        match kind {
            ik::SingularityKind::Wrist => &mut self.wrist,
            ik::SingularityKind::Shoulder => &mut self.shoulder,
            ik::SingularityKind::Elbow => &mut self.elbow,
        }
    }

    /// The minima of one segment from its readings (time, distances), in
    /// time order: per kind the smallest distance, and the time of the
    /// first reading no more than [`held_margin`] above it. A kind without
    /// a finite reading keeps [`SegmentClosest::FAR`]'s slot.
    fn of_readings<'a, I>(readings: I) -> Self
    where
        I: Iterator<Item = (f64, &'a ik::SingularityDistance)> + Clone,
    {
        let mut out = Self::FAR;
        for kind in ik::SingularityKind::ALL {
            let lowest = readings
                .clone()
                .map(|(_, d)| d.of(kind))
                .fold(f64::INFINITY, |low, v| if v < low { v } else { low });
            if !lowest.is_finite() {
                continue;
            }
            let reach = lowest + held_margin(kind);
            // The lowest reading itself is within reach, so one is found.
            let first = readings
                .clone()
                .find(|(_, d)| d.of(kind) <= reach)
                .map_or(0.0, |(t, _)| t);
            *out.slot_mut(kind) = (lowest, first);
        }
        out
    }
}

/// The time of a move's wrist minimum is that of its first reading no more
/// than this above the lowest one (rad, about 6e-8°): a later reading
/// moves the time only when it is lower by more than this.
///
/// The three margins sit far above the rounding of one distance (the
/// readings of a held minimum differ by a few last bits: 1364.9999999999998
/// and 1364.9999999999995 mm) and below the change from one reading to the
/// next on an approach at ordinary speed (the tests of this module check a
/// pass near the wrist singularity). Only on a very slow pass do the
/// readings next to its minimum fall within the margin too, and the time
/// then moves earlier to the first of them, by `sqrt(margin / k)` at most
/// for a minimum `d0 + k * (t - t0)^2` (see [`SegmentClosest`]; the test
/// `a_slow_pass_can_be_timed_a_sample_early`).
// ASSUMPTION: the margins are OpenStation's choice, not a controller fact
// (docs/decisions.md, package M3-c11).
const HELD_WRIST_RAD: f64 = 1e-9;
/// The same for the shoulder minimum, the wrist centre's distance from the
/// axis-1 line (mm).
const HELD_SHOULDER_MM: f64 = 1e-6;
/// The same for the elbow minimum (rad).
const HELD_ELBOW_RAD: f64 = 1e-9;

/// The margin of [`SegmentClosest::of_readings`] for one kind.
fn held_margin(kind: ik::SingularityKind) -> f64 {
    match kind {
        ik::SingularityKind::Wrist => HELD_WRIST_RAD,
        ik::SingularityKind::Shoulder => HELD_SHOULDER_MM,
        ik::SingularityKind::Elbow => HELD_ELBOW_RAD,
    }
}

/// [`SegmentClosest`] for each segment of a planned path from its joint
/// samples (times already final) and its segment end times.
fn segment_closest(
    model: &RobotModel,
    samples: &[LinearSample],
    seg_end_times: &[f64],
) -> Vec<SegmentClosest> {
    let n = seg_end_times.len();
    let readings: Vec<Option<(f64, ik::SingularityDistance)>> = samples
        .iter()
        .map(|s| ik::singularity_distance(model, &s.joints).map(|d| (s.t, d)))
        .collect();
    // The segment of each sample; the samples are in time order, so each
    // segment's samples are one run of them.
    let mut segment = 0usize;
    let owner: Vec<usize> = samples
        .iter()
        .map(|s| {
            while segment + 1 < n && s.t > seg_end_times[segment] + 1e-12 {
                segment += 1;
            }
            segment
        })
        .collect();
    let mut out = vec![SegmentClosest::FAR; n];
    for (i, slot) in out.iter_mut().enumerate() {
        let start = owner.partition_point(|&o| o < i);
        let end = owner.partition_point(|&o| o <= i);
        let own = readings
            .get(start..end)
            .unwrap_or_default()
            .iter()
            .filter_map(|r| r.as_ref().map(|(t, d)| (*t, d)));
        if own.clone().next().is_some() {
            *slot = SegmentClosest::of_readings(own);
            continue;
        }
        // A segment shorter than one sample step: its start, middle and
        // end, read between the samples around them, stand for it, so its
        // minima and their times stay inside its own time span.
        let from = if i == 0 { 0.0 } else { seg_end_times[i - 1] };
        let to = seg_end_times[i];
        let read: Vec<(f64, ik::SingularityDistance)> = [from, 0.5 * (from + to), to]
            .into_iter()
            .filter_map(|t| {
                joints_at(samples, t)
                    .and_then(|j| ik::singularity_distance(model, &j))
                    .map(|d| (t, d))
            })
            .collect();
        *slot = SegmentClosest::of_readings(read.iter().map(|(t, d)| (*t, d)));
    }
    out
}

/// The joints of a sampled path at time `t` (s): a sample's own joints at
/// its time, linear between the two samples around `t` otherwise, and the
/// first or last sample's outside them. `None` without samples.
#[must_use]
pub fn joints_at(samples: &[LinearSample], t: f64) -> Option<[f64; 6]> {
    let first = samples.first()?;
    if t <= first.t {
        return Some(first.joints);
    }
    // The first sample at or after `t`; the one before it exists because
    // `t` is after the first sample.
    let i = samples.partition_point(|s| s.t < t);
    let (Some(a), Some(b)) = (samples.get(i.wrapping_sub(1)), samples.get(i)) else {
        return samples.last().map(|s| s.joints);
    };
    let step = b.t - a.t;
    if b.t == t || step <= 0.0 {
        return Some(b.joints);
    }
    let f = (t - a.t) / step;
    let mut out = a.joints;
    for (o, (x, y)) in out.iter_mut().zip(a.joints.iter().zip(&b.joints)) {
        *o = x + f * (y - x);
    }
    Some(out)
}

/// Whether a path comes near the wrist singularity, as reported: some
/// segment's wrist minimum below the default limit
/// ([`ik::SingularityLimits`]).
fn near_wrist_singularity(closest: &[SegmentClosest]) -> bool {
    let limit = ik::SingularityLimits::default().wrist_rad;
    closest.iter().any(|c| c.wrist.0 < limit)
}

/// A planned, sampled path.
#[derive(Clone, Debug, PartialEq)]
pub struct PathPlan {
    /// Joint samples, `t` ascending from 0.
    pub samples: Vec<LinearSample>,
    /// TCP position per sample (robot base frame, mm) — for traces.
    pub tcp: Vec<DVec3>,
    /// Total time (s).
    pub duration: f64,
    /// What is left of the old whole-path stretch: the factor by which
    /// every time was scaled because a sample still exceeded an axis
    /// speed after the local caps. Normally 1, and within
    /// [`RESIDUAL_STRETCH`] while the caps hold. It is larger when the
    /// joint solution changes faster than the planning grid can follow:
    /// a pass closer than about 0.1° to the wrist singularity, or a jump
    /// to another configuration at the end of an axis range. Then the
    /// whole path is slowed, as before the local caps.
    pub time_scale: f64,
    /// True when the path comes near the wrist singularity: some
    /// segment's wrist minimum in [`PathPlan::closest`] is below the
    /// default limit of [`ik::SingularityLimits`] (2°).
    pub passed_wrist_singularity: bool,
    /// Per input segment: how close it comes to each singularity, and
    /// when. Same length as the segment slice.
    pub closest: Vec<SegmentClosest>,
    /// Per input segment: the time its corner apex (or final point) is
    /// reached. Same length as the segment slice.
    pub seg_end_times: Vec<f64>,
    /// Per input segment: the TCP stops at this segment's end. True for
    /// a stop point and for the last segment, and also for a zone that
    /// was planned as a stop because it could not be blended (too small,
    /// or the path turns straight back there, A-M3-13).
    pub stop_after: Vec<bool>,
    /// Total TCP path length (mm), corners included.
    pub length: f64,
    /// Time the axis speed limits add to the path (s): `duration` minus
    /// the duration the same path would have without them.
    pub joint_limited_s: f64,
    /// The same per input segment (between the times of
    /// `seg_end_times`); sums to `joint_limited_s`.
    pub seg_joint_limited_s: Vec<f64>,
    /// Stretches whose speed cap is below the programmed TCP speed, in
    /// path order.
    pub slow_spans: Vec<SlowSpan>,
    /// The speed profile over the planning grid; empty unless
    /// [`PathOptions::keep_profile`] is set.
    pub profile: Vec<ProfilePoint>,
}

impl PathPlan {
    /// The time (s) the axis speed limits add to segment `segment`, when
    /// an axis limit holds a stretch of that segment back, stretches a
    /// turn in place, or slows the whole path (`time_scale` over
    /// [`RESIDUAL_STRETCH`]: then every segment carries its share).
    /// `None` when no axis limit binds inside the segment, also when it
    /// only brakes early for a slow stretch of the next one.
    #[must_use]
    pub fn joint_speed_delay(&self, segment: usize) -> Option<f64> {
        let delay = self.seg_joint_limited_s.get(segment).copied()?;
        let in_segment = self
            .slow_spans
            .iter()
            .any(|s| s.segment == segment && matches!(s.limit, SpeedLimit::JointSpeed { .. }));
        // A turn in place has no stretches; its whole stretch counts.
        let turn_in_place = self.length == 0.0 && self.time_scale > 1.0;
        // The whole path was slowed for an axis: no move is exempt.
        let whole_path = self.time_scale > RESIDUAL_STRETCH;
        (delay > 0.0 && (in_segment || turn_in_place || whole_path)).then_some(delay)
    }
}

/// A tangent-matched cubic corner blend (A26) with its arc-length table.
struct Corner {
    /// Hermite control data.
    p0: DVec3,
    m0: DVec3,
    p2: DVec3,
    m2: DVec3,
    /// Junction index (= index of the segment it follows).
    junction: usize,
    /// Arc length from the corner start to parameter `j / CORNER_TABLE`.
    table: [f64; CORNER_TABLE + 1],
}

impl Corner {
    fn new(p0: DVec3, m0: DVec3, p2: DVec3, m2: DVec3, junction: usize) -> Self {
        let mut corner = Self {
            p0,
            m0,
            p2,
            m2,
            junction,
            table: [0.0; CORNER_TABLE + 1],
        };
        #[allow(clippy::cast_precision_loss)]
        let h = 1.0 / CORNER_TABLE as f64;
        for j in 0..CORNER_TABLE {
            #[allow(clippy::cast_precision_loss)]
            let w = j as f64 * h;
            corner.table[j + 1] = corner.table[j] + corner.arc(w, w + h);
        }
        corner
    }

    fn point(&self, w: f64) -> DVec3 {
        let w2 = w * w;
        let w3 = w2 * w;
        self.p0 * (2.0 * w3 - 3.0 * w2 + 1.0)
            + self.m0 * (w3 - 2.0 * w2 + w)
            + self.p2 * (-2.0 * w3 + 3.0 * w2)
            + self.m2 * (w3 - w2)
    }

    /// Derivative of the position by the parameter.
    fn derivative(&self, w: f64) -> DVec3 {
        let w2 = w * w;
        (self.p2 - self.p0) * (6.0 * (w - w2))
            + self.m0 * (3.0 * w2 - 4.0 * w + 1.0)
            + self.m2 * (3.0 * w2 - 2.0 * w)
    }

    /// Arc length between two nearby parameters (one Simpson panel over
    /// the parameter speed).
    fn arc(&self, a: f64, b: f64) -> f64 {
        let speed = |w: f64| self.derivative(w).length();
        (b - a) / 6.0 * (speed(a) + 4.0 * speed(0.5 * (a + b)) + speed(b))
    }

    fn length(&self) -> f64 {
        self.table[CORNER_TABLE]
    }

    /// The parameter at arc length `s` from the corner start: the table
    /// cell by search, then two Newton steps inside it.
    fn param_at(&self, s: f64) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let h = 1.0 / CORNER_TABLE as f64;
        let s = s.clamp(0.0, self.length());
        let j = self
            .table
            .partition_point(|l| *l <= s)
            .clamp(1, CORNER_TABLE)
            - 1;
        #[allow(clippy::cast_precision_loss)]
        let w_lo = j as f64 * h;
        let cell = self.table[j + 1] - self.table[j];
        if cell <= 0.0 {
            return w_lo;
        }
        let mut w = w_lo + h * (s - self.table[j]) / cell;
        for _ in 0..2 {
            let speed = self.derivative(w).length();
            if speed <= 1e-12 {
                break;
            }
            let err = self.table[j] + self.arc(w_lo, w) - s;
            w = (w - err / speed).clamp(w_lo, w_lo + h);
        }
        w
    }
}

/// A piece of the composite curve: part of a segment, or a corner blend.
enum Piece {
    Body {
        seg: usize,
        /// Sub-range of the segment's arc-length fraction.
        u0: f64,
        u1: f64,
    },
    Corner(Box<Corner>),
}

impl Piece {
    fn length(&self, segs: &[Segment]) -> f64 {
        match self {
            Self::Body { seg, u0, u1 } => segs[*seg].geometry.length() * (u1 - u0),
            Self::Corner(c) => c.length(),
        }
    }

    /// The piece's parameter at arc length `s` from its start (`len` is
    /// its length). Bodies are uniform in arc length; corners are not.
    fn param_at(&self, s: f64, len: f64) -> f64 {
        match self {
            Self::Body { .. } => {
                if len > 0.0 {
                    (s / len).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }
            Self::Corner(c) => c.param_at(s),
        }
    }

    fn point(&self, segs: &[Segment], w: f64) -> DVec3 {
        match self {
            Self::Body { seg, u0, u1 } => segs[*seg].geometry.point(u0 + (u1 - u0) * w),
            Self::Corner(c) => c.point(w),
        }
    }

    /// Unit tangent (direction of travel) at parameter `w`.
    fn tangent(&self, segs: &[Segment], w: f64) -> DVec3 {
        match self {
            Self::Body { seg, u0, u1 } => segs[*seg].geometry.tangent(u0 + (u1 - u0) * w),
            Self::Corner(c) => c.derivative(w).normalize_or_zero(),
        }
    }
}

/// Rotation vector (axis × angle, rad) of a unit quaternion, taking the
/// shorter way; exact for small angles, where `acos` of the scalar part
/// would lose them.
fn rotation_vector(q: DQuat) -> DVec3 {
    let q = if q.w < 0.0 { -q } else { q };
    let v = DVec3::new(q.x, q.y, q.z);
    let n = v.length();
    if n < 1e-300 {
        return DVec3::ZERO;
    }
    v * (2.0 * n.atan2(q.w) / n)
}

/// The inverse of the right Jacobian of the rotation group at the
/// rotation vector `phi`, applied to `v`: the rate of a rotation vector
/// `r` (with `r = phi` now) for which `q0·exp(r)` turns at the rate `v`,
/// both rates in the frame of the turned orientation.
fn rate_to_vector_rate(phi: DVec3, v: DVec3) -> DVec3 {
    let theta = phi.length();
    if theta > 6.2 {
        // Next to a full turn the map has no finite value (cot(θ/2) has
        // a pole at 2π); the rate is used as it is.
        return v;
    }
    // (1 − (θ/2)·cot(θ/2)) / θ², with its limit 1/12 at θ = 0.
    let c = if theta < 1e-4 {
        1.0 / 12.0 + theta * theta / 720.0
    } else {
        let half = 0.5 * theta;
        (1.0 - half * half.cos() / half.sin()) / (theta * theta)
    };
    let cross = phi.cross(v);
    v + 0.5 * cross + c * phi.cross(cross)
}

/// The part of the path on which one segment's own orientation
/// interpolation applies: its body, between the corner blends.
struct OriBody {
    /// Path length at the body's start and end (mm); equal when the two
    /// corners take the whole segment.
    s0: f64,
    s1: f64,
    /// The segment's arc-length fraction at those two points.
    g0: f64,
    g1: f64,
    /// The segment's interpolation parameter at those two points: the
    /// arc-length fraction, except that it runs to the segment's own end
    /// where the path stops short of the programmed point (a zone run
    /// as a stop, A-M3-13).
    u0: f64,
    u1: f64,
}

impl OriBody {
    /// At the segment's arc-length fraction `g` (inside the body; `len`
    /// is the segment's length): the path length, the interpolation
    /// parameter and the parameter's rate per mm of path.
    fn at(&self, g: f64, len: f64) -> (f64, f64, f64) {
        if self.s1 > self.s0 && self.g1 > self.g0 {
            let f = ((g - self.g0) / (self.g1 - self.g0)).clamp(0.0, 1.0);
            (
                self.s0 + f * (self.s1 - self.s0),
                self.u0 + f * (self.u1 - self.u0),
                (self.u1 - self.u0) / (self.s1 - self.s0),
            )
        } else {
            (self.s0, self.u0, 1.0 / len)
        }
    }

    /// The interpolation parameter at path length `s`.
    fn param_at(&self, s: f64) -> f64 {
        if self.s1 > self.s0 {
            let f = ((s - self.s0) / (self.s1 - self.s0)).clamp(0.0, 1.0);
            self.u0 + f * (self.u1 - self.u0)
        } else {
            self.u0
        }
    }
}

/// The orientation through one reorientation zone (A-M3-3): a cubic
/// Hermite blend of the rotation vector relative to the orientation at
/// the zone's start. It meets the two moves' orientations at the zone's
/// edges and their turning rates there, so the angular velocity has no
/// jump.
struct OriBlend {
    /// Path length at the zone's start and end (mm).
    s0: f64,
    s1: f64,
    /// Orientation at the start.
    q0: DQuat,
    /// Rotation vector from the start to the end orientation, in the
    /// start orientation's frame.
    delta: DVec3,
    /// Hermite end slopes of the rotation vector, per unit of the zone.
    m0: DVec3,
    m1: DVec3,
    /// The junction the zone belongs to (= index of the segment before
    /// it).
    junction: usize,
}

impl OriBlend {
    /// A blend over `[s0, s1]` from the orientation `q0` to `q1`, with
    /// the turning rates `w0` and `w1` there (rotation vectors per mm of
    /// path, each in its own orientation's frame), for the zone of
    /// junction `junction`.
    fn new(s0: f64, s1: f64, q0: DQuat, q1: DQuat, w0: DVec3, w1: DVec3, junction: usize) -> Self {
        let len = s1 - s0;
        let rel = (q0.inverse() * q1).normalize();
        let short = rotation_vector(rel);
        // The same turn the other way round is a second candidate; the
        // two end rates say which one the moves mean (it matters only
        // for a zone that turns the tool by about half a revolution).
        let estimate = (w0 + rel * w1) * (0.5 * len);
        let angle = short.length();
        let delta = if angle > 1e-9 {
            let long = short * ((angle - std::f64::consts::TAU) / angle);
            if (long - estimate).length() < (short - estimate).length() {
                long
            } else {
                short
            }
        } else {
            short
        };
        Self {
            s0,
            s1,
            q0,
            delta,
            m0: w0 * len,
            m1: rate_to_vector_rate(delta, w1 * len),
            junction,
        }
    }

    /// Orientation at path length `s` inside the zone.
    fn q_at(&self, s: f64) -> DQuat {
        let x = ((s - self.s0) / (self.s1 - self.s0)).clamp(0.0, 1.0);
        let x2 = x * x;
        let x3 = x2 * x;
        let r = self.m0 * (x3 - 2.0 * x2 + x)
            + self.delta * (3.0 * x2 - 2.0 * x3)
            + self.m1 * (x3 - x2);
        (self.q0 * DQuat::from_scaled_axis(r)).normalize()
    }

    /// How the tool turns at path length `s` inside the zone, from the
    /// blend's own formula: the turning rate (rad per mm of path) and how
    /// fast that rate changes along the path (rad/mm²), both as sizes.
    ///
    /// The orientation is `q0·exp(r(x))` with `r` the cubic above, so the
    /// turning rate in the tool's frame is `J(r)·r'`, with `J` the right
    /// Jacobian of the rotation group, `I − a·[r]× + b·[r]×²`,
    /// `a = (1 − cos θ)/θ²`, `b = (θ − sin θ)/θ³`, `θ = |r|` (the inverse
    /// of [`rate_to_vector_rate`]). Seen from the base frame the rate
    /// changes by the tool-frame derivative of that, turned with the
    /// tool, so the two have the same size.
    fn turning_at(&self, s: f64) -> (f64, f64) {
        let len = self.s1 - self.s0;
        let x = ((s - self.s0) / len).clamp(0.0, 1.0);
        let x2 = x * x;
        let x3 = x2 * x;
        let r = self.m0 * (x3 - 2.0 * x2 + x)
            + self.delta * (3.0 * x2 - 2.0 * x3)
            + self.m1 * (x3 - x2);
        let d1 = self.m0 * (3.0 * x2 - 4.0 * x + 1.0)
            + self.delta * (6.0 * (x - x2))
            + self.m1 * (3.0 * x2 - 2.0 * x);
        let d2 =
            self.m0 * (6.0 * x - 4.0) + self.delta * (6.0 - 12.0 * x) + self.m1 * (6.0 * x - 2.0);
        let theta = r.length();
        let t2 = theta * theta;
        // a, b and their derivatives by θ divided by θ; power series
        // where the closed forms would cancel.
        let (a, b, a_slope, b_slope) = if theta < 0.05 {
            (
                0.5 - t2 / 24.0 + t2 * t2 / 720.0,
                1.0 / 6.0 - t2 / 120.0 + t2 * t2 / 5040.0,
                -1.0 / 12.0 + t2 / 180.0 - t2 * t2 / 6720.0,
                -1.0 / 60.0 + t2 / 1260.0 - t2 * t2 / 60480.0,
            )
        } else {
            let (sin, cos) = theta.sin_cos();
            (
                (1.0 - cos) / t2,
                (theta - sin) / (t2 * theta),
                (theta * sin - 2.0 * (1.0 - cos)) / (t2 * t2),
                (3.0 * sin - 2.0 * theta - theta * cos) / (t2 * t2 * theta),
            )
        };
        let r_d1 = r.cross(d1);
        let r_r_d1 = r.cross(r_d1);
        let rate = d1 - a * r_d1 + b * r_r_d1;
        let along = r.dot(d1);
        let r_d2 = r.cross(d2);
        let change = d2 - (a_slope * along) * r_d1 - a * r_d2
            + (b_slope * along) * r_r_d1
            + b * (d1.cross(r_d1) + r.cross(r_d2));
        (rate.length() / len, change.length() / (len * len))
    }

    /// The largest turning rate and the largest change of it
    /// ([`OriBlend::turning_at`]) over the stretch `[from, to]` of the
    /// zone: read at both ends and in between at least every
    /// [`BLEND_READ_SHARE`] of the zone. The blend is a cubic in the
    /// rotation vector, so between two readings that close neither value
    /// rises much above them (under 1 % in the unit test).
    fn steepest(&self, from: f64, to: f64) -> (f64, f64) {
        let step = (self.s1 - self.s0) * BLEND_READ_SHARE;
        // At most 32 parts by the share above (33 by rounding).
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let parts = (((to - from) / step).ceil() as usize).clamp(1, 64);
        let mut worst = (0.0f64, 0.0f64);
        for j in 0..=parts {
            #[allow(clippy::cast_precision_loss)]
            let s = from + (to - from) * (j as f64 / parts as f64);
            let (rate, change) = self.turning_at(s);
            worst = (worst.0.max(rate), worst.1.max(change));
        }
        worst
    }
}

/// The TCP orientation along the path: each segment's own interpolation
/// on its body, and a blend through every reorientation zone (A-M3-3).
struct OriPath<'a> {
    segments: &'a [Segment],
    /// Path length at the start, at every junction apex and at the end
    /// (which segment a point of the path is reported under).
    bounds: Vec<f64>,
    /// One per segment, in path order.
    bodies: Vec<OriBody>,
    /// The reorientation zones, in path order; they never overlap.
    blends: Vec<OriBlend>,
}

impl OriPath<'_> {
    /// The segment at path length `s` and the fraction along it.
    fn locate(&self, s: f64) -> (usize, f64) {
        let n = self.segments.len();
        let span = self.bounds.partition_point(|b| *b <= s).clamp(1, n) - 1;
        let lo = self.bounds[span];
        let hi = self.bounds[span + 1];
        let frac = if hi > lo { (s - lo) / (hi - lo) } else { 1.0 };
        (span, frac.clamp(0.0, 1.0))
    }

    /// Path length `s` as a fraction of segment `segment`'s span.
    fn fraction_in(&self, segment: usize, s: f64) -> f64 {
        let lo = self.bounds[segment];
        let hi = self.bounds[segment + 1];
        if hi > lo {
            ((s - lo) / (hi - lo)).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    /// TCP orientation at path length `s`.
    fn q_at_s(&self, s: f64) -> DQuat {
        let after = self.blends.partition_point(|b| b.s0 <= s);
        if let Some(blend) = after.checked_sub(1).and_then(|i| self.blends.get(i))
            && s < blend.s1
        {
            return blend.q_at(s);
        }
        // Outside the zones the point is on a segment's body (the zones
        // cover every corner blend).
        let n = self.bodies.len();
        let i = self.bodies.partition_point(|b| b.s0 <= s).clamp(1, n) - 1;
        self.segments[i].q_at(self.bodies[i].param_at(s))
    }
}

/// The largest squared speed reachable over `ds` from the squared speed
/// `y` when the acceleration along the path and the turn share one
/// budget: `x − y = 2·ds·sqrt(a² − (κ·x)²)`, solved for `x`. The turn
/// term is taken at the higher speed `x`, so the budget holds over the
/// whole interval (the same formula serves braking, read backward).
fn reach_sq(y: f64, ds: f64, a: f64, kappa: f64) -> f64 {
    if kappa * y >= a {
        return y;
    }
    let c = 4.0 * ds * ds;
    let big = 1.0 + c * kappa * kappa;
    let disc = (c * (big * a * a - kappa * kappa * y * y)).max(0.0);
    ((y + disc.sqrt()) / big).max(y)
}

/// The same when the two shares add up instead: `(x − y) / (2·ds) + κ·x
/// = a`, solved for `x`. This is the budget of the tool's angular
/// acceleration. Speeding up along the path scales the turning rate, and
/// the path changes it as well; unlike the turn of a TCP path, which is
/// always square to the direction of travel, the two can point the same
/// way (a rate that grows through a reorientation zone while the path
/// speeds up), so their sum has to stay inside the budget.
fn reach_sq_sum(y: f64, ds: f64, a: f64, kappa: f64) -> f64 {
    if kappa * y >= a {
        return y;
    }
    ((y + 2.0 * ds * a) / (1.0 + 2.0 * ds * kappa)).max(y)
}

/// Below this reorientation rate (rad/mm) the angular-acceleration
/// budget does not limit the acceleration along the path.
const RHO_EPS: f64 = 1e-12;

/// The planning grid's per-interval data for the speed passes.
struct Grid {
    /// Interval length (mm).
    ds: Vec<f64>,
    /// Path curvature (1/mm).
    kappa: Vec<f64>,
    /// Reorientation rate (rad/mm).
    rho: Vec<f64>,
    /// Change of the reorientation rate along the path (rad/mm²).
    lambda: Vec<f64>,
    /// TCP planning acceleration (mm/s²).
    a_tcp: Vec<f64>,
    /// Reorientation planning acceleration (rad/s²).
    a_ori: Vec<f64>,
    /// Per node: the speed is zero here.
    stop: Vec<bool>,
}

impl Grid {
    /// Largest squared speed at the far end of interval `k` when the
    /// near end has squared speed `y`.
    fn reach(&self, k: usize, y: f64) -> f64 {
        let mut x = reach_sq(y, self.ds[k], self.a_tcp[k], self.kappa[k]);
        let rho = self.rho[k];
        if rho > RHO_EPS {
            x = x.min(reach_sq_sum(
                y,
                self.ds[k],
                self.a_ori[k] / rho,
                self.lambda[k] / rho,
            ));
        }
        x
    }

    /// Acceleration along the path that interval `k` may use at squared
    /// speed `v_sq`.
    fn a_t_max(&self, k: usize, v_sq: f64) -> f64 {
        let a = self.a_tcp[k];
        let mut out = (a * a - (v_sq * self.kappa[k]).powi(2)).max(0.0).sqrt();
        let rho = self.rho[k];
        if rho > RHO_EPS {
            out = out.min((self.a_ori[k] - v_sq * self.lambda[k]).max(0.0) / rho);
        }
        out
    }

    /// Node speeds for the given interval caps: a forward pass that
    /// accelerates and a backward pass that brakes, both held under the
    /// caps of the two intervals a node touches.
    fn speeds(&self, cap: &[f64]) -> Vec<f64> {
        let n = self.ds.len() + 1;
        let node_cap_sq = |k: usize| -> f64 {
            if self.stop[k] {
                return 0.0;
            }
            let before = if k > 0 { cap[k - 1] } else { f64::INFINITY };
            let after = if k < n - 1 { cap[k] } else { f64::INFINITY };
            let c = before.min(after);
            c * c
        };
        let mut v_sq = vec![0.0f64; n];
        for k in 0..n - 1 {
            v_sq[k + 1] = node_cap_sq(k + 1).min(self.reach(k, v_sq[k]));
        }
        for k in (0..n - 1).rev() {
            v_sq[k] = v_sq[k].min(self.reach(k, v_sq[k + 1]));
        }
        v_sq.iter().map(|x| x.sqrt()).collect()
    }

    /// Node times for the given node speeds (constant acceleration
    /// inside each interval).
    fn times(&self, v: &[f64]) -> Vec<f64> {
        let mut t = vec![0.0f64; v.len()];
        for k in 0..self.ds.len() {
            t[k + 1] = t[k] + 2.0 * self.ds[k] / (v[k] + v[k + 1]).max(1e-9);
        }
        t
    }
}

/// Joint angles solved at one grid node.
struct Check {
    node: usize,
    joints: [f64; 6],
}

/// The error for a path point that has no usable joint solution.
fn unreachable_error(
    model: &RobotModel,
    flange: &Pose,
    segment: usize,
    fraction: f64,
) -> PathError {
    match ik::solve_flange(model, flange) {
        Ok(report) if report.reachable => PathError::NoInLimitSolution { segment, fraction },
        Ok(_) => PathError::Unreachable { segment, fraction },
        Err(_) => PathError::Invalid,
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
pub fn plan_path(
    model: &RobotModel,
    start_joints: [f64; 6],
    segments: &[Segment],
    opts: &PathOptions,
) -> Result<PathPlan, PathError> {
    plan_path_with(model, start_joints, segments, opts, NEAR_REVERSAL_TURN)
}

/// [`plan_path`] with the turn (rad) above which a fly-by point counts
/// as a near reversal. The planner uses [`NEAR_REVERSAL_TURN`]; the tests
/// also plan with another value, to show what that rule changes and what
/// it leaves as it is.
#[allow(clippy::too_many_lines)]
fn plan_path_with(
    model: &RobotModel,
    start_joints: [f64; 6],
    segments: &[Segment],
    opts: &PathOptions,
    near_reversal_turn: f64,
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
        if !s.v_tcp.is_finite()
            || s.v_tcp <= 0.0
            || !s.v_ori.is_finite()
            || s.v_ori <= 0.0
            || !s.accel_scale.is_finite()
            || s.accel_scale <= 0.0
        {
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

    let n = segments.len();
    // The reorientation zone of junction `i` (its zone data is programmed
    // with segment `i`) as a share of the move on one side of it
    // (`side` is `i` or `i + 1`): the smaller of `pzone_ori` over the
    // length of that move and `zone_ori` over the angle the tool turns
    // on it (§3.102 p. 1824; per side, and the angle of an arc: A-M3-3).
    let ori_share = |i: usize, side: usize| -> f64 {
        let by_length = segments[i].zone_ori_mm.max(0.0) / lens[side];
        let angle = segments[side].turned_angle();
        let by_angle = if angle > 0.0 {
            segments[i].zone_ori_rad.max(0.0) / angle
        } else {
            f64::INFINITY
        };
        by_length.min(by_angle)
    };

    // Corner radii, capped at half of each neighbor (A26).
    let mut radii = vec![0.0; n]; // radius after segment i (interior only)
    for i in 0..n - 1 {
        let mut r = segments[i]
            .zone_mm
            .min(lens[i] / 2.0)
            .min(lens[i + 1] / 2.0)
            .max(0.0);
        // "If the reorientation is large and the position movement is
        // small, the position zone can be reduced to the size of the
        // reorientation and additional axis zone" (§3.102 p. 1823).
        for side in [i, i + 1] {
            if lens[side] < SMALL_MOVE_MM {
                r = r.min(ori_share(i, side) * lens[side]);
            }
        }
        radii[i] = if r < 0.05 { 0.0 } else { r };
    }

    // ASSUMPTION: A-M3-13 — a zone on a point where the path turns
    // straight back on itself is a stop. The corner blend (A26) runs from
    // the zone's edge on the way in to the zone's edge on the way out;
    // at a straight reversal those are one point, so the blend has no
    // length and the TCP has to reverse there. It is planned as a stop
    // at the zone's edge (the programmed point is not reached, as with
    // any zone). When two such zones would take all of the move between
    // them (each half of it), that move would never run and its turn of
    // the tool would have no path to happen on; both points are then
    // planned as stop points at the programmed positions. No manual on
    // file says what a controller does with a zone at a reversal; this
    // is OpenStation's model. [`PathPlan::stop_after`] reports each one.
    let reverses = |i: usize, r: f64| -> bool {
        let p0 = segments[i].geometry.point(1.0 - r / lens[i]);
        let p2 = segments[i + 1].geometry.point(r / lens[i + 1]);
        (p2 - p0).length() <= BLEND_MIN_CHORD
    };
    for i in 1..n - 1 {
        let (before, after) = (radii[i - 1], radii[i]);
        let taken =
            before > 0.0 && after > 0.0 && 1.0 - after / lens[i] <= before / lens[i] + 1e-12;
        if taken && reverses(i - 1, before) && reverses(i, after) {
            radii[i - 1] = 0.0;
            radii[i] = 0.0;
        }
    }

    // Build the piece list. A junction without a corner blend is sharp:
    // a stop point, or a zone whose blend collapses to a point because
    // the path turns straight back on itself (A-M3-13). `sharp_after`
    // notes each one with the number of pieces before it.
    let mut pieces: Vec<Piece> = Vec::new();
    let mut sharp_after: Vec<(usize, usize)> = Vec::new();
    // Per segment, for the orientation along the path: the body's range
    // of the segment's arc-length fraction (`None` when the two corners
    // take the whole segment), the number of pieces before the body, and
    // whether the junction after the segment has a corner blend.
    let mut body_range: Vec<Option<(f64, f64)>> = Vec::with_capacity(n);
    let mut body_piece: Vec<usize> = Vec::with_capacity(n);
    let mut blended_after = vec![false; n];
    for i in 0..n {
        let cut_start = if i > 0 { radii[i - 1] } else { 0.0 };
        let cut_end = if i < n - 1 { radii[i] } else { 0.0 };
        let u0 = cut_start / lens[i];
        let u1 = 1.0 - cut_end / lens[i];
        body_piece.push(pieces.len());
        if u1 > u0 + 1e-12 {
            pieces.push(Piece::Body { seg: i, u0, u1 });
            body_range.push(Some((u0, u1)));
        } else {
            body_range.push(None);
        }
        if i == n - 1 {
            break;
        }
        let mut blended = false;
        if radii[i] > 0.0 {
            let u_in = 1.0 - radii[i] / lens[i];
            let u_out = radii[i] / lens[i + 1];
            let p0 = segments[i].geometry.point(u_in);
            let t0 = segments[i].geometry.tangent(u_in);
            let p2 = segments[i + 1].geometry.point(u_out);
            let t2 = segments[i + 1].geometry.tangent(u_out);
            let chord = (p2 - p0).length();
            if chord > BLEND_MIN_CHORD {
                pieces.push(Piece::Corner(Box::new(Corner::new(
                    p0,
                    t0 * chord,
                    p2,
                    t2 * chord,
                    i,
                ))));
                blended = true;
            }
        }
        if !blended {
            sharp_after.push((pieces.len(), i));
        }
        blended_after[i] = blended;
    }
    if pieces.is_empty() {
        return Err(PathError::Invalid);
    }

    // Grid nodes along the composite curve, uniform in arc length inside
    // every piece (corners through their arc-length table).
    struct Node {
        /// Path length from the start (mm).
        s: f64,
        /// Index of the piece the interval ending here belongs to.
        piece: usize,
    }
    let piece_lens: Vec<f64> = pieces.iter().map(|p| p.length(segments)).collect();
    let total: f64 = piece_lens.iter().sum();
    if total < 0.01 {
        return Err(PathError::Invalid);
    }
    let ds = (total / 20_000.0).max(0.5);
    let mut nodes: Vec<Node> = vec![Node { s: 0.0, piece: 0 }];
    // Path curvature per interval, from the unit tangents at its two ends
    // (both taken inside the interval's own piece, so a sharp stop
    // junction does not count as a curve).
    let mut kappa: Vec<f64> = Vec::new();
    // Joint checks: a corner is checked at least CHECKS_PER_CORNER times.
    let mut corner_check = vec![false];
    // Path length at which each piece starts.
    let mut piece_start = Vec::with_capacity(pieces.len());
    // Apex/junction markers: node index per interior junction.
    let mut junction_node = vec![0usize; n - 1];
    let mut s_base = 0.0;
    for (pi, piece) in pieces.iter().enumerate() {
        piece_start.push(s_base);
        let len = piece_lens[pi];
        let is_corner = matches!(piece, Piece::Corner(_));
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let mut steps = ((len / ds).ceil() as usize).max(if is_corner { 16 } else { 2 });
        if is_corner && steps % 2 == 1 {
            // An even count puts a node on the apex (the middle by arc
            // length).
            steps += 1;
        }
        #[allow(clippy::cast_precision_loss)]
        let step_len = len / steps as f64;
        let stride = (steps / CHECKS_PER_CORNER).max(1);
        let mut tangent_prev = piece.tangent(segments, 0.0);
        for k in 1..=steps {
            #[allow(clippy::cast_precision_loss)]
            let s_local = if k == steps { len } else { step_len * k as f64 };
            let w = if k == steps {
                1.0
            } else {
                piece.param_at(s_local, len)
            };
            let tangent = piece.tangent(segments, w);
            kappa.push((tangent - tangent_prev).length() / step_len.max(1e-12));
            tangent_prev = tangent;
            nodes.push(Node {
                s: s_base + s_local,
                piece: pi,
            });
            corner_check.push(is_corner && k % stride == 0);
            // The corner apex is its midpoint by arc length.
            if let Piece::Corner(c) = piece
                && k * 2 == steps
            {
                junction_node[c.junction] = nodes.len() - 1;
            }
        }
        // A sharp junction sits at a piece boundary: mark it on the node
        // that ends the piece before it.
        for (pieces_before, junction) in &sharp_after {
            if *pieces_before == pi + 1 {
                junction_node[*junction] = nodes.len() - 1;
            }
        }
        s_base += len;
    }
    let node_count = nodes.len();
    let intervals = node_count - 1;
    // Position on the curve at path length `s`, known to lie in interval
    // `k` (so its piece is known).
    let point_at = |k: usize, s: f64| -> DVec3 {
        let pi = nodes[k + 1].piece;
        let local = (s - piece_start[pi]).clamp(0.0, piece_lens[pi]);
        pieces[pi].point(segments, pieces[pi].param_at(local, piece_lens[pi]))
    };

    // Orientation along the path (A-M3-3). On its body each segment
    // follows its own interpolation at the TCP's place on the segment.
    // Where the path stops short of a programmed point (a zone run as a
    // stop, A-M3-13) the interpolation runs to the segment's own end
    // there, so the tool reaches the programmed orientation at the stop.
    let mut bounds = Vec::with_capacity(n + 1);
    bounds.push(0.0);
    for i in 0..n - 1 {
        bounds.push(nodes[junction_node[i]].s);
    }
    bounds.push(total);
    let bodies: Vec<OriBody> = (0..n)
        .map(|i| {
            let s0 = piece_start.get(body_piece[i]).copied().unwrap_or(total);
            let stops_before = i > 0 && !blended_after[i - 1];
            let stops_after = i + 1 < n && !blended_after[i];
            match body_range[i] {
                Some((g0, g1)) => OriBody {
                    s0,
                    s1: s0 + piece_lens[body_piece[i]],
                    g0,
                    g1,
                    u0: if stops_before { 0.0 } else { g0 },
                    u1: if stops_after { 1.0 } else { g1 },
                },
                None => {
                    // The two zones take the whole segment; they meet at
                    // its middle.
                    let g = radii[i.saturating_sub(1)] / lens[i];
                    let u = if stops_after {
                        1.0
                    } else if stops_before {
                        0.0
                    } else {
                        g
                    };
                    OriBody {
                        s0,
                        s1: s0,
                        g0: g,
                        g1: g,
                        u0: u,
                        u1: u,
                    }
                }
            }
        })
        .collect();
    // A reorientation zone around every blended junction: from the
    // zone's edge on the segment before it to its edge on the segment
    // after it. The size is worked out per side, is at least the
    // position zone (so the zone covers the corner blend) and at most
    // half the segment (so two zones never overlap).
    let mut blends: Vec<OriBlend> = Vec::new();
    for i in 0..n - 1 {
        if !blended_after[i] {
            continue;
        }
        let (before, after) = (&segments[i], &segments[i + 1]);
        let mut r_in = (ori_share(i, i) * lens[i]).max(radii[i]).min(lens[i] / 2.0);
        let mut r_out = (ori_share(i, i + 1) * lens[i + 1])
            .max(radii[i])
            .min(lens[i + 1] / 2.0);
        // The zone's edge at distance `r` from the programmed point, on
        // the way in and on the way out: path length, interpolation
        // parameter and turning rate (rotation vector per mm of path).
        let edge_in = |r: f64| -> (f64, f64, DVec3) {
            let (s, u, rate) = bodies[i].at(1.0 - r / lens[i], lens[i]);
            (s, u, before.rate_at(u) * rate)
        };
        let edge_out = |r: f64| -> (f64, f64, DVec3) {
            let (s, u, rate) = bodies[i + 1].at(r / lens[i + 1], lens[i + 1]);
            (s, u, after.rate_at(u) * rate)
        };
        // A move that hardly turns the tool next to one that does: a
        // blend that has to pick up the faster rate over a long quiet
        // stretch would first turn the tool the wrong way. The quiet
        // side's zone is limited so that it does not (a cubic stays
        // monotone while neither end slope is over three times the mean
        // slope): with the rates `a` (quiet) and `b > 3·a` per mm and the
        // other side's zone `y`, at most `2·b·y / (b − 3·a)`, which is
        // twice the other side's zone when the quiet side does not turn
        // at all. Never below the position zone. This can leave the
        // quiet side smaller than the relations of p. 1824 give: the
        // tool then keeps to the quiet move's own interpolation for the
        // outer part of that zone. OpenStation's own rule, not the
        // manual's. (A-M3-3.)
        let (w_in, w_out) = (edge_in(r_in).2.length(), edge_out(r_out).2.length());
        if w_out > 3.0 * w_in {
            r_in = r_in.min((2.0 * w_out * r_out / (w_out - 3.0 * w_in)).max(radii[i]));
        } else if w_in > 3.0 * w_out {
            r_out = r_out.min((2.0 * w_in * r_in / (w_in - 3.0 * w_out)).max(radii[i]));
        }
        let (s_in, u_in, rate_in) = edge_in(r_in);
        let (s_out, u_out, rate_out) = edge_out(r_out);
        if s_out > s_in {
            blends.push(OriBlend::new(
                s_in,
                s_out,
                before.q_at(u_in),
                after.q_at(u_out),
                rate_in,
                rate_out,
                i,
            ));
        }
    }
    let ori = OriPath {
        segments,
        bounds,
        bodies,
        blends,
    };
    let quats: Vec<DQuat> = nodes.iter().map(|nd| ori.q_at_s(nd.s)).collect();

    // Stops: path start/end and sharp junctions.
    let mut stop = vec![false; node_count];
    stop[0] = true;
    stop[node_count - 1] = true;
    for (_, junction) in &sharp_after {
        stop[junction_node[*junction]] = true;
    }

    // Reorientation per interval: the rotation from node to node as a
    // world-frame rotation vector per mm of path, and how fast that rate
    // changes along the path. A jump of the rate at a node counts for
    // both intervals that touch the node, except at a stop (no speed).
    let ds_k: Vec<f64> = (0..intervals)
        .map(|k| (nodes[k + 1].s - nodes[k].s).max(1e-12))
        .collect();
    let rho_vec: Vec<DVec3> = (0..intervals)
        .map(|k| {
            let local = rotation_vector((quats[k].inverse() * quats[k + 1]).normalize());
            (quats[k] * local) / ds_k[k]
        })
        .collect();
    let mut lambda: Vec<f64> = (0..intervals)
        .map(|k| {
            let jump = |a: usize, b: usize| -> f64 {
                (rho_vec[b] - rho_vec[a]).length() / (0.5 * (ds_k[a] + ds_k[b]))
            };
            let after = if k + 1 < intervals && !stop[k + 1] {
                jump(k, k + 1)
            } else {
                0.0
            };
            let before = if k > 0 && !stop[k] {
                jump(k - 1, k)
            } else {
                0.0
            };
            after.max(before)
        })
        .collect();
    let mut rho: Vec<f64> = rho_vec.iter().map(|r| r.length()).collect();

    // Near a reversal those differences are not enough. Where the path
    // turns nearly straight back at a fly-by point, the corner blend is
    // short (its chord is `2·r·cos(turn/2)`), and on that short way the
    // reorientation zone still has to make up the turn of both zone
    // edges: the turning rate rises and falls steeply, most steeply at
    // the zone's two edges. An edge lies somewhere inside a grid interval
    // of the move's body (0.5 mm, against a zone of one or two mm), and
    // the interval's average rate hides what happens at it. Measured on
    // the two near-reversal cases of `tests/motion_limits.rs`: in that
    // interval the differences read 0.043 and 0.060 rad/mm² where the
    // blend has 0.079 and 0.161 (and the rate itself 0.011 and 0.024
    // rad/mm where it reaches 0.025 and 0.049), so the speed caps from
    // them were too high and the tool's angular acceleration reached
    // 1.31 and 1.94 times its planning value. Inside the corner blend,
    // with its 16 or more intervals, the differences and the formula
    // agree to six digits (to a few per cent in its first and last
    // interval).
    //
    // So in the reorientation zone of such a point every interval also
    // takes, for its part of the zone, the largest turning rate and the
    // largest change of it from the blend's own formula
    // ([`OriBlend::steepest`]); the larger of the two readings counts,
    // so a plan can only get slower by this. Elsewhere nothing is read
    // from the formula: a path without such a point is planned exactly
    // as before (`the_near_reversal_rule_leaves_other_paths_as_they_are`).
    for blend in &ori.blends {
        let i = blend.junction;
        let turn = segments[i]
            .geometry
            .tangent(1.0)
            .angle_between(segments[i + 1].geometry.tangent(0.0));
        let near_reversal = turn > near_reversal_turn;
        if !near_reversal {
            continue;
        }
        // From the interval that holds the zone's start to the one that
        // holds its end.
        let first = nodes
            .partition_point(|nd| nd.s <= blend.s0)
            .saturating_sub(1);
        for k in first..intervals {
            if nodes[k].s >= blend.s1 {
                break;
            }
            let (from, to) = (nodes[k].s.max(blend.s0), nodes[k + 1].s.min(blend.s1));
            if to <= from {
                continue;
            }
            let (rate, change) = blend.steepest(from, to);
            rho[k] = rho[k].max(rate);
            lambda[k] = lambda[k].max(change);
        }
    }

    // Joint angles along the path on a check grid: at least every
    // CHECK_SPACING_MM of path and CHECK_ANGLE of reorientation, at
    // stops and through corners, bisected toward the grid while an axis
    // moves more than CHECK_JOINT_STEP between two checks. An
    // unreachable or out-of-limit point is found here.
    let flange_at = |k: usize| -> Pose {
        Pose {
            translation: point_at(k.saturating_sub(1).min(intervals - 1), nodes[k].s),
            rotation: quats[k],
        }
        .compose(opts.tcp_to_flange)
    };
    let node_error = |k: usize, flange: &Pose| -> PathError {
        let (segment, fraction) = ori.locate(nodes[k].s);
        unreachable_error(model, flange, segment, fraction)
    };
    let first_flange = flange_at(0);
    let first = match ik::nearest_to_seed(model, &first_flange, &start_joints) {
        Ok(Some(sol)) => sol.joints,
        Ok(None) => return Err(node_error(0, &first_flange)),
        Err(_) => return Err(PathError::Invalid),
    };
    let mut checks = vec![Check {
        node: 0,
        joints: first,
    }];
    let largest_move = |a: &[f64; 6], b: &[f64; 6]| -> f64 {
        a.iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f64, f64::max)
    };
    // Nodes still to solve, nearest last; each with the joints an earlier
    // solve (seeded further back) found for it.
    let mut pending: Vec<(usize, Option<[f64; 6]>)> = Vec::new();
    for k in 1..node_count {
        let last = &checks[checks.len() - 1];
        let wanted = k == node_count - 1
            || corner_check[k]
            || stop[k]
            || nodes[k].s - nodes[last.node].s >= CHECK_SPACING_MM
            || rotation_vector((quats[last.node].inverse() * quats[k]).normalize()).length()
                >= CHECK_ANGLE;
        if !wanted {
            continue;
        }
        pending.push((k, None));
        while let Some(&(target, earlier)) = pending.last() {
            let last = &checks[checks.len() - 1];
            let gap = target - last.node;
            // A solve seeded further back still stands when it is within
            // one step of the check just before it: the same branch.
            if let Some(joints) = earlier
                && largest_move(&joints, &last.joints) <= CHECK_JOINT_STEP
            {
                checks.push(Check {
                    node: target,
                    joints,
                });
                pending.pop();
                continue;
            }
            let flange = flange_at(target);
            match ik::nearest_to_seed(model, &flange, &last.joints) {
                Ok(Some(sol)) => {
                    if largest_move(&sol.joints, &last.joints) > CHECK_JOINT_STEP && gap > 1 {
                        if let Some(top) = pending.last_mut() {
                            top.1 = Some(sol.joints);
                        }
                        pending.push((last.node + gap / 2, None));
                    } else {
                        checks.push(Check {
                            node: target,
                            joints: sol.joints,
                        });
                        pending.pop();
                    }
                }
                // Narrow down to the first grid point without a solution.
                Ok(None) if gap > 1 => pending.push((last.node + gap / 2, None)),
                Ok(None) => return Err(node_error(target, &flange)),
                Err(_) => return Err(PathError::Invalid),
            }
        }
    }

    // Axis-speed cap per check interval: the path speed at which the
    // fastest-turning axis (relative to its limit) reaches its limit.
    // Each interval also honours its two neighbours' rates, so a rate
    // that rises along the path is not underestimated by the average
    // over one interval; a stop between two intervals separates them.
    let rates: Vec<[f64; 6]> = checks
        .windows(2)
        .map(|pair| {
            let span = (nodes[pair[1].node].s - nodes[pair[0].node].s).max(1e-12);
            let mut r = [0.0; 6];
            for (i, ri) in r.iter_mut().enumerate() {
                *ri = (pair[1].joints[i] - pair[0].joints[i]).abs() / span;
            }
            r
        })
        .collect();
    let mut v_joint = vec![f64::INFINITY; intervals];
    let mut joint_axis = vec![0usize; intervals];
    for c in 0..rates.len() {
        let mut r = rates[c];
        if c > 0 && !stop[checks[c].node] {
            for (ri, other) in r.iter_mut().zip(&rates[c - 1]) {
                *ri = ri.max(*other);
            }
        }
        if c + 1 < rates.len() && !stop[checks[c + 1].node] {
            for (ri, other) in r.iter_mut().zip(&rates[c + 1]) {
                *ri = ri.max(*other);
            }
        }
        let mut best = f64::INFINITY;
        let mut axis = 0;
        for (i, ri) in r.iter().enumerate() {
            if *ri > 1e-15 {
                let v = model.limits[i].max_speed / ri;
                if v < best {
                    best = v;
                    axis = i;
                }
            }
        }
        for k in checks[c].node..checks[c + 1].node {
            v_joint[k] = best;
            joint_axis[k] = axis;
        }
    }

    // Per-interval speed caps and planning accelerations. A corner takes
    // the smaller speed and the smaller acceleration factor of its two
    // segments.
    let seg_of_piece = |pi: usize| -> (f64, f64, f64) {
        match &pieces[pi] {
            Piece::Body { seg, .. } => {
                let s = &segments[*seg];
                (s.v_tcp, s.v_ori, s.accel_scale)
            }
            Piece::Corner(c) => {
                let (a, b) = (&segments[c.junction], &segments[c.junction + 1]);
                (
                    a.v_tcp.min(b.v_tcp),
                    a.v_ori.min(b.v_ori),
                    a.accel_scale.min(b.accel_scale),
                )
            }
        }
    };
    let mut grid = Grid {
        ds: ds_k,
        kappa,
        rho,
        lambda,
        a_tcp: Vec::with_capacity(intervals),
        a_ori: Vec::with_capacity(intervals),
        stop,
    };
    let mut programmed = Vec::with_capacity(intervals);
    // Cap without the axis-speed limit, and what sets it.
    let mut cap_free = Vec::with_capacity(intervals);
    let mut limit_free = Vec::with_capacity(intervals);
    for k in 0..intervals {
        let (v_tcp, v_ori, scale) = seg_of_piece(nodes[k + 1].piece);
        let a_tcp_k = (a_tcp * scale).min(model.max_tcp_accel);
        let a_ori_k = opts.a_ori * scale;
        let mut cap = v_tcp;
        let mut limit = SpeedLimit::Programmed;
        let mut consider = |v: f64, why: SpeedLimit| {
            if v < cap {
                cap = v;
                limit = why;
            }
        };
        if grid.rho[k] > RHO_EPS {
            consider(v_ori / grid.rho[k], SpeedLimit::Reorientation);
        }
        if grid.kappa[k] > 1e-15 {
            consider(
                (NORMAL_SHARE * a_tcp_k / grid.kappa[k]).sqrt(),
                SpeedLimit::Curvature,
            );
        }
        if grid.lambda[k] > 1e-15 {
            consider(
                (NORMAL_SHARE * a_ori_k / grid.lambda[k]).sqrt(),
                SpeedLimit::ReorientationCurve,
            );
        }
        grid.a_tcp.push(a_tcp_k);
        grid.a_ori.push(a_ori_k);
        programmed.push(v_tcp);
        cap_free.push(cap);
        limit_free.push(limit);
    }
    let mut joint_capped = false;
    let cap: Vec<f64> = (0..intervals)
        .map(|k| {
            if v_joint[k] < cap_free[k] {
                joint_capped = true;
                v_joint[k]
            } else {
                cap_free[k]
            }
        })
        .collect();
    let limit_of = |k: usize| -> SpeedLimit {
        if v_joint[k] < cap_free[k] {
            SpeedLimit::JointSpeed {
                axis: joint_axis[k],
            }
        } else {
            limit_free[k]
        }
    };

    // Speed profile over the grid, and its times.
    let v = grid.speeds(&cap);
    let t = grid.times(&v);
    let duration = t[node_count - 1];
    // The same without the axis-speed caps, to know what they cost.
    let t_free = if joint_capped {
        grid.times(&grid.speeds(&cap_free))
    } else {
        t.clone()
    };

    // Output samples at dt, each on the curve at the path length a
    // constant acceleration reaches inside its interval, then IK seeded
    // from the joint checks around it.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let out_steps = ((duration / opts.sample_dt).ceil() as usize).max(1);
    let mut samples = Vec::with_capacity(out_steps + 1);
    let mut tcp = Vec::with_capacity(out_steps + 1);
    let mut check_at = 0usize;
    for j in 0..=out_steps {
        #[allow(clippy::cast_precision_loss)]
        let tau = (j as f64 * opts.sample_dt).min(duration);
        let (k, s_here) = if j == out_steps {
            (intervals - 1, total)
        } else {
            let k = t.partition_point(|tk| *tk <= tau).clamp(1, node_count - 1) - 1;
            let local = tau - t[k];
            let accel = (v[k + 1] * v[k + 1] - v[k] * v[k]) / (2.0 * grid.ds[k]);
            let along = (v[k] * local + 0.5 * accel * local * local).clamp(0.0, grid.ds[k]);
            (k, nodes[k].s + along)
        };
        let pos = point_at(k, s_here);
        let flange = Pose {
            translation: pos,
            rotation: ori.q_at_s(s_here),
        }
        .compose(opts.tcp_to_flange);
        while check_at + 2 < checks.len() && checks[check_at + 1].node <= k {
            check_at += 1;
        }
        let (lo, hi) = (&checks[check_at], &checks[check_at + 1]);
        let (s_lo, s_hi) = (nodes[lo.node].s, nodes[hi.node].s);
        let g = if s_hi > s_lo {
            ((s_here - s_lo) / (s_hi - s_lo)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let mut seed = lo.joints;
        for (sj, hj) in seed.iter_mut().zip(&hi.joints) {
            *sj += g * (hj - *sj);
        }
        let sol = match ik::nearest_to_seed(model, &flange, &seed) {
            Ok(Some(sol)) => sol,
            Ok(None) => {
                let (segment, fraction) = ori.locate(s_here);
                return Err(unreachable_error(model, &flange, segment, fraction));
            }
            Err(_) => return Err(PathError::Invalid),
        };
        samples.push(LinearSample {
            t: tau,
            joints: sol.joints,
        });
        tcp.push(pos);
    }

    // What is left for a whole-path stretch: the local caps already keep
    // the axes inside their speed limits, up to the error of averaging
    // a joint rate over one check interval.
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
    let closest = segment_closest(model, &samples, &seg_end_times);
    let mut stop_after = vec![false; n];
    stop_after[n - 1] = true;
    for (_, junction) in &sharp_after {
        stop_after[*junction] = true;
    }

    // What the axis-speed caps cost, per segment and in all.
    let mut seg_joint_limited_s = Vec::with_capacity(n);
    let mut prev_node = 0usize;
    let segment_ends = junction_node.iter().copied().chain([node_count - 1]);
    for end_node in segment_ends {
        let with = (t[end_node] - t[prev_node]) * time_scale;
        let without = t_free[end_node] - t_free[prev_node];
        seg_joint_limited_s.push((with - without).max(0.0));
        prev_node = end_node;
    }
    let joint_limited_s = seg_joint_limited_s.iter().sum();

    // Stretches held below the programmed speed, by segment and reason.
    let mut slow_spans: Vec<SlowSpan> = Vec::new();
    let mut open: Option<SlowSpan> = None;
    for k in 0..intervals {
        let slow = cap[k] < programmed[k] * (1.0 - 1e-9);
        let limit = limit_of(k);
        let (segment, _) = ori.locate(0.5 * (nodes[k].s + nodes[k + 1].s));
        let start = ori.fraction_in(segment, nodes[k].s);
        let end = ori.fraction_in(segment, nodes[k + 1].s);
        let same =
            |a: SpeedLimit, b: SpeedLimit| std::mem::discriminant(&a) == std::mem::discriminant(&b);
        match &mut open {
            Some(span) if slow && span.segment == segment && same(span.limit, limit) => {
                span.to = end;
                if cap[k] < span.lowest {
                    span.lowest = cap[k];
                    span.limit = limit;
                }
            }
            _ => {
                if let Some(span) = open.take() {
                    slow_spans.push(span);
                }
                if slow {
                    open = Some(SlowSpan {
                        segment,
                        from: start,
                        to: end,
                        limit,
                        lowest: cap[k],
                    });
                }
            }
        }
    }
    if let Some(span) = open.take() {
        slow_spans.push(span);
    }

    let profile = if opts.keep_profile {
        (0..node_count)
            .map(|k| {
                let i = k.min(intervals - 1);
                ProfilePoint {
                    s: nodes[k].s,
                    t: t[k] * time_scale,
                    v: v[k] / time_scale,
                    a_t_max: grid.a_t_max(i, v[i].max(v[i + 1]).powi(2)),
                    cap: cap[i],
                    limit: limit_of(i),
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    Ok(PathPlan {
        samples,
        tcp,
        duration: duration * time_scale,
        time_scale,
        passed_wrist_singularity: near_wrist_singularity(&closest),
        closest,
        seg_end_times,
        stop_after,
        length: total,
        joint_limited_s,
        seg_joint_limited_s,
        slow_spans,
        profile,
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
        let samples = vec![LinearSample {
            t: 0.0,
            joints: start_joints,
        }];
        let closest = segment_closest(model, &samples, &[0.0]);
        return Ok(PathPlan {
            samples,
            tcp: vec![pos],
            duration: 0.0,
            time_scale: 1.0,
            passed_wrist_singularity: near_wrist_singularity(&closest),
            closest,
            seg_end_times: vec![0.0],
            stop_after: vec![true],
            length: 0.0,
            joint_limited_s: 0.0,
            seg_joint_limited_s: vec![0.0],
            slow_spans: Vec::new(),
            profile: Vec::new(),
        });
    }
    let profile = Trapezoid::new(seg.v_ori / angle, opts.a_ori * seg.accel_scale / angle)
        .ok_or(PathError::Invalid)?;
    let duration = profile.duration();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let steps = ((duration / opts.sample_dt).ceil() as usize).max(1);
    let mut samples = Vec::with_capacity(steps + 1);
    let mut tcp = Vec::with_capacity(steps + 1);
    let mut prev = start_joints;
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
    // A turn in place has no path to cap along: an axis-speed limit
    // stretches the whole turn, and that stretch is what it costs.
    let joint_limited_s = duration * (time_scale - 1.0);
    let seg_end_times = vec![duration * time_scale];
    let closest = segment_closest(model, &samples, &seg_end_times);
    Ok(PathPlan {
        samples,
        tcp,
        duration: duration * time_scale,
        time_scale,
        passed_wrist_singularity: near_wrist_singularity(&closest),
        closest,
        seg_end_times,
        stop_after: vec![true],
        length: 0.0,
        joint_limited_s,
        seg_joint_limited_s: vec![joint_limited_s],
        slow_spans: Vec::new(),
        profile: Vec::new(),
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
        // The plan reports the blended point as no stop.
        assert_eq!(plan.stop_after, vec![false, true]);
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
        assert_eq!(plan.stop_after, vec![true, true]);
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
        // profile would peak near √(a·d) ≈ 4.9 m/s, which would spin an
        // axis past its limit. The plan slows down where the axis limit
        // binds (not everywhere): what is left of the whole-path stretch
        // is next to nothing, the cost shows up as `joint_limited_s`, and
        // every axis is legal.
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let a = pose(1300.0, -800.0, 1300.0, q);
        let b = pose(1300.0, 800.0, 1300.0, q);
        let start_joints = ik_seed(&m, &a);
        let seg = Segment::line(&a, &b, 7000.0, 10.0, 0.0);
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, start_joints, &[seg], &opts).unwrap();
        assert!(plan.time_scale <= 1.001, "scale {}", plan.time_scale);
        assert!(plan.joint_limited_s > 0.01, "{}", plan.joint_limited_s);
        assert!(
            (plan.seg_joint_limited_s[0] - plan.joint_limited_s).abs() < 1e-12,
            "one segment carries the whole cost"
        );
        assert!(
            plan.slow_spans
                .iter()
                .any(|s| matches!(s.limit, SpeedLimit::JointSpeed { .. })),
            "{:?}",
            plan.slow_spans
        );
        let mut busiest = 0.0f64;
        for pair in plan.samples.windows(2) {
            let dt = pair[1].t - pair[0].t;
            if dt <= 1e-9 {
                continue;
            }
            for ((new, old), lim) in pair[1].joints.iter().zip(&pair[0].joints).zip(&m.limits) {
                let ratio = (new - old).abs() / dt / lim.max_speed;
                assert!(ratio <= 1.0 + 1e-6, "axis at {ratio} of its limit");
                busiest = busiest.max(ratio);
            }
        }
        // The cap is used, not undercut: some axis runs at its limit.
        assert!(busiest > 0.97, "busiest axis only at {busiest}");
    }

    /// TCP positions of the samples (FK ∘ tool).
    fn sample_points(m: &RobotModel, plan: &PathPlan, tool: &Pose) -> Vec<DVec3> {
        plan.samples
            .iter()
            .map(|s| flange_pose(m, &s.joints).compose(*tool).translation)
            .collect()
    }

    /// Largest TCP speed between consecutive samples inside `[t0, t1]`.
    fn peak_speed(plan: &PathPlan, pts: &[DVec3], t0: f64, t1: f64) -> f64 {
        let mut peak = 0.0f64;
        for k in 1..pts.len() {
            let dt = plan.samples[k].t - plan.samples[k - 1].t;
            if dt > 1e-9 && plan.samples[k - 1].t >= t0 && plan.samples[k].t <= t1 {
                peak = peak.max((pts[k] - pts[k - 1]).length() / dt);
            }
        }
        peak
    }

    /// Largest TCP acceleration read from three consecutive, evenly
    /// spaced samples (second difference).
    fn peak_accel(plan: &PathPlan, pts: &[DVec3]) -> f64 {
        let mut peak = 0.0f64;
        for k in 1..pts.len().saturating_sub(1) {
            let dt0 = plan.samples[k].t - plan.samples[k - 1].t;
            let dt1 = plan.samples[k + 1].t - plan.samples[k].t;
            if (dt0 - dt1).abs() > 1e-9 || dt0 < 1e-9 {
                continue; // the last sample closes a shorter step
            }
            peak = peak.max((pts[k + 1] - 2.0 * pts[k] + pts[k - 1]).length() / (dt0 * dt0));
        }
        peak
    }

    /// Two 300 mm lines meeting at a right angle, with the given speeds
    /// and corner zone.
    fn right_angle(v1: f64, v2: f64, zone: f64) -> ([f64; 6], [Segment; 2]) {
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let p0 = pose(1300.0, -300.0, 1300.0, q);
        let p1 = pose(1300.0, 0.0, 1300.0, q);
        let p2 = pose(1300.0, 0.0, 1600.0, q);
        (
            ik_seed(&m, &p0),
            [
                Segment::line(&p0, &p1, v1, 8.7, zone),
                Segment::line(&p1, &p2, v2, 8.7, 0.0),
            ],
        )
    }

    #[test]
    fn corner_nodes_are_uniform_in_arc_length() {
        // The 90° z50 corner: the planner places grid points at equal arc
        // length through `Corner::param_at`. Equal steps of the curve's
        // own parameter are not equal in length (about 14 % apart here),
        // which is what made a corner run faster in its middle.
        let r = 50.0;
        let p0 = DVec3::new(-r, 0.0, 0.0);
        let p2 = DVec3::new(0.0, r, 0.0);
        let chord = (p2 - p0).length();
        let corner = Corner::new(p0, DVec3::X * chord, p2, DVec3::Y * chord, 0);
        let len = corner.length();
        // Against a fine polyline: the table's length is the arc length.
        let mut fine = 0.0;
        let mut prev = corner.point(0.0);
        for k in 1..=20_000 {
            let p = corner.point(f64::from(k) / 20_000.0);
            fine += (p - prev).length();
            prev = p;
        }
        assert!((len - fine).abs() < 1e-6, "table {len} vs polyline {fine}");

        let steps = 150; // about 0.5 mm, as on the planning grid
        let chords = |at: &dyn Fn(f64) -> f64| -> (f64, f64) {
            let (mut lo, mut hi) = (f64::INFINITY, 0.0f64);
            let mut prev = corner.point(at(0.0));
            for k in 1..=steps {
                let p = corner.point(at(f64::from(k) / f64::from(steps)));
                let c = (p - prev).length();
                lo = lo.min(c);
                hi = hi.max(c);
                prev = p;
            }
            (lo, hi)
        };
        let (lo, hi) = chords(&|f| corner.param_at(f * len));
        assert!(hi / lo < 1.01, "arc-length steps differ: {lo} .. {hi}");
        let (lo, hi) = chords(&|f| f);
        assert!(hi / lo > 1.10, "parameter steps were expected to differ");
        // The inverse is exact at the ends and monotone.
        assert!(corner.param_at(0.0).abs() < 1e-12);
        assert!((corner.param_at(len) - 1.0).abs() < 1e-9);
        let mut last = 0.0;
        for k in 1..=1000 {
            let w = corner.param_at(len * f64::from(k) / 1000.0);
            assert!(w > last, "not monotone at step {k}");
            last = w;
        }

        // The planner's own grid points through such a corner (two
        // 300 mm lines at a right angle, z50, fast enough that the curve
        // caps the speed all the way through): the kept profile gives
        // their path lengths and, per grid interval, the speed cap.
        let m = model();
        let (start, segs) = right_angle(2000.0, 2000.0, r);
        let mut opts = PathOptions::new(&m, 0.004);
        opts.keep_profile = true;
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        let p0 = DVec3::new(1300.0, -r, 1300.0);
        let p2 = DVec3::new(1300.0, 0.0, 1300.0 + r);
        let corner = Corner::new(p0, DVec3::Y * chord, p2, DVec3::Z * chord, 0);
        let from = 300.0 - r;
        let to = from + corner.length();
        let inside: Vec<&ProfilePoint> = plan
            .profile
            .iter()
            .filter(|p| p.s >= from - 1e-9 && p.s <= to + 1e-9)
            .collect();
        assert!(inside.len() > 100, "{} grid points", inside.len());
        let (mut lo, mut hi) = (f64::INFINITY, 0.0f64);
        let mut capped = 0;
        for pair in inside.windows(2) {
            let (w0, w1) = (
                corner.param_at(pair[0].s - from),
                corner.param_at(pair[1].s - from),
            );
            // Consecutive grid points are equally far apart on the curve.
            let step = (corner.point(w1) - corner.point(w0)).length();
            lo = lo.min(step);
            hi = hi.max(step);
            // The curvature behind the cap is the turn of the tangent
            // between these two points of the curve. Taken at equal
            // steps of the curve's parameter instead, the cap would be
            // off by several per cent here.
            if pair[0].limit == SpeedLimit::Curvature {
                let ds = pair[1].s - pair[0].s;
                let turn = (corner.derivative(w1).normalize() - corner.derivative(w0).normalize())
                    .length();
                let expect = (NORMAL_SHARE * opts.a_tcp * ds / turn).sqrt();
                assert!(
                    (pair[0].cap / expect - 1.0).abs() < 1e-6,
                    "cap {} at s = {}, from the curve {expect}",
                    pair[0].cap,
                    pair[0].s
                );
                capped += 1;
            }
        }
        assert!(hi / lo < 1.01, "grid steps differ: {lo} .. {hi}");
        assert!(capped > 100, "only {capped} intervals capped by the curve");
    }

    #[test]
    fn samples_lie_on_the_curve() {
        // Samples used to be chords between grid points. Now every
        // sample is a point of the line, the arc or the corner curve.
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let a = pose(1300.0, -300.0, 1300.0, q);
        let b = pose(1300.0, 0.0, 1300.0, q);
        let c = pose(1300.0, 0.0, 1500.0, q);
        // A quarter arc of radius 100 in the plane x = 1300, from c.
        let centre = DVec3::new(1300.0, 100.0, 1500.0);
        let s2 = 100.0 / f64::sqrt(2.0);
        let cir = pose(1300.0, 100.0 - s2, 1500.0 + s2, q);
        let d = pose(1300.0, 100.0, 1600.0, q);
        let s1 = Segment::line(&a, &b, 200.0, 8.7, 50.0);
        let s2 = Segment::line(&b, &c, 200.0, 8.7, 0.0);
        let (s3, flags) = Segment::arc(&c, &cir, &d, 200.0, 8.7, 0.0).unwrap();
        assert!(!flags.collinear);
        let mut opts = PathOptions::new(&m, 0.004);
        opts.keep_profile = true;
        let plan = plan_path(&m, ik_seed(&m, &a), &[s1, s2, s3], &opts).unwrap();
        // The corner, rebuilt here from its definition (A26): from 50 mm
        // before the via point to 50 mm after it, end tangents scaled by
        // the chord.
        let p0 = DVec3::new(1300.0, -50.0, 1300.0);
        let p2 = DVec3::new(1300.0, 0.0, 1350.0);
        let chord = (p2 - p0).length();
        let corner = Corner::new(p0, DVec3::Y * chord, p2, DVec3::Z * chord, 0);
        // Where a sample has to be: the path length a constant
        // acceleration reaches at the sample's time inside its grid
        // interval (speeds and times from the kept profile), and the
        // point of the line, the corner or the arc at that path length.
        let profile = &plan.profile;
        let path_length_at = |t: f64| -> f64 {
            let k = profile
                .partition_point(|p| p.t <= t)
                .clamp(1, profile.len() - 1)
                - 1;
            let (here, next) = (profile[k], profile[k + 1]);
            let tau = t - here.t;
            let accel = (next.v * next.v - here.v * here.v) / (2.0 * (next.s - here.s));
            (here.s + here.v * tau + 0.5 * accel * tau * tau).min(next.s)
        };
        let corner_from = 250.0;
        let line2_from = corner_from + corner.length();
        let arc_from = line2_from + 150.0;
        let point_at_length = |s: f64| -> DVec3 {
            if s <= corner_from {
                a.translation + DVec3::Y * s
            } else if s <= line2_from {
                corner.point(corner.param_at(s - corner_from))
            } else if s <= arc_from {
                p2 + DVec3::Z * (s - line2_from)
            } else {
                let angle = (s - arc_from) / 100.0;
                centre + DVec3::new(0.0, -100.0 * angle.cos(), 100.0 * angle.sin())
            }
        };
        assert!(plan.time_scale == 1.0, "scale {}", plan.time_scale);
        assert!((plan.length - (arc_from + 100.0 * FRAC_PI_2)).abs() < 1e-6);
        let to_corner = |p: DVec3| -> f64 {
            let dist = |w: f64| (corner.point(w) - p).length();
            let mut best = 0.0;
            for k in 0..=400 {
                let w = f64::from(k) / 400.0;
                if dist(w) < dist(best) {
                    best = w;
                }
            }
            let (mut lo, mut hi) = ((best - 0.0025).max(0.0), (best + 0.0025).min(1.0));
            for _ in 0..60 {
                let (w1, w2) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
                if dist(w1) < dist(w2) {
                    hi = w2;
                } else {
                    lo = w1;
                }
            }
            dist(0.5 * (lo + hi))
        };
        let to_line = |p: DVec3, from: DVec3, to: DVec3| -> f64 {
            let dir = (to - from).normalize();
            let along = (p - from).dot(dir).clamp(0.0, (to - from).length());
            (p - from - along * dir).length()
        };
        let to_arc = |p: DVec3| -> f64 {
            let radial = p - centre;
            // In the arc's plane and quadrant: distance from the circle.
            if radial.y > 1e-9 || radial.z < -1e-9 {
                return f64::INFINITY;
            }
            (radial.x.abs()).hypot(radial.length() - 100.0)
        };
        let pts = sample_points(&m, &plan, &Pose::IDENTITY);
        let mut in_corner = 0;
        let mut on_arc = 0;
        let mut worst = 0.0f64;
        let mut ramping = 0;
        for (i, p) in pts.iter().enumerate() {
            // At its own path length, not only somewhere on the curve.
            let s = path_length_at(plan.samples[i].t);
            let wanted = point_at_length(s);
            assert!(
                (*p - wanted).length() < 1e-6,
                "sample {i} (t = {}) is {} mm from the curve point at s = {s}",
                plan.samples[i].t,
                (*p - wanted).length()
            );
            // Where the speed changes, a point taken linearly in time
            // between the grid points would sit somewhere else.
            let k = profile
                .partition_point(|q| q.t <= plan.samples[i].t)
                .clamp(1, profile.len() - 1)
                - 1;
            let (here, next) = (profile[k], profile[k + 1]);
            let linear =
                here.s + (next.s - here.s) * (plan.samples[i].t - here.t) / (next.t - here.t);
            if (linear.min(next.s) - s).abs() > 1e-3 {
                ramping += 1;
            }
            let line1 = to_line(*p, a.translation, p0);
            let line2 = to_line(*p, p2, c.translation);
            let blend = to_corner(*p);
            let arc = to_arc(*p);
            let off = line1.min(line2).min(blend).min(arc);
            if blend < line1.min(line2).min(arc) {
                in_corner += 1;
            }
            if arc < line1.min(line2).min(blend) {
                on_arc += 1;
            }
            worst = worst.max(off);
            assert!(off < 1e-6, "sample {i} at {p} is {off} mm off the curve");
            // The trace point is the same point.
            assert!((plan.tcp[i] - *p).length() < 1e-6);
        }
        assert!(in_corner > 50, "only {in_corner} samples in the corner");
        assert!(on_arc > 50, "only {on_arc} samples on the arc");
        assert!(worst < 1e-6);
        // The path has two starts and two stops; enough samples fall on
        // those ramps for the check of the path length to mean something.
        assert!(ramping >= 8, "only {ramping} samples on a ramp");
    }

    #[test]
    fn start_from_rest_reads_the_planned_acceleration() {
        // A fine MoveL from rest. Read from the samples, the acceleration
        // is the planning acceleration: reached, and not exceeded. (With
        // samples interpolated linearly in time between grid points the
        // same reading was 1.47 times the planning value.)
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let a = pose(1300.0, -250.0, 1300.0, q);
        let b = pose(1300.0, 250.0, 1300.0, q);
        let opts = PathOptions::new(&m, 0.004);
        let seg = Segment::line(&a, &b, 1000.0, 3.0, 0.0);
        let plan = plan_path(&m, ik_seed(&m, &a), &[seg], &opts).unwrap();
        assert!(plan.time_scale <= 1.001);
        let pts = sample_points(&m, &plan, &Pose::IDENTITY);
        let peak = peak_accel(&plan, &pts);
        assert!(peak <= 1.02 * opts.a_tcp, "read {peak} mm/s²");
        assert!(peak >= 0.98 * opts.a_tcp, "read only {peak} mm/s²");
        // The ramp: v/a to reach 1000 mm/s, and the same to stop.
        let expect = 500.0 / 1000.0 + 1000.0 / opts.a_tcp;
        assert!((plan.duration - expect).abs() < 1e-3, "{}", plan.duration);
    }

    #[test]
    fn tight_corner_stays_under_the_acceleration_bound() {
        // z10 at v2000: without a curvature cap the 90° corner asked for
        // 16 times the planning acceleration. The corner now slows down
        // so that turning plus braking stays inside it (A-M3-1).
        let m = model();
        let (start, segs) = right_angle(2000.0, 2000.0, 10.0);
        let mut opts = PathOptions::new(&m, 0.004);
        opts.keep_profile = true;
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        assert!(plan.time_scale <= 1.001);
        let pts = sample_points(&m, &plan, &Pose::IDENTITY);
        let peak = peak_accel(&plan, &pts);
        assert!(peak <= 1.05 * opts.a_tcp, "read {peak} mm/s²");
        // The slow stretch is the corner, named as a curve, on both
        // sides of the apex.
        for seg in 0..2 {
            assert!(
                plan.slow_spans
                    .iter()
                    .any(|s| s.segment == seg && s.limit == SpeedLimit::Curvature),
                "{:?}",
                plan.slow_spans
            );
        }
        // At the cap the turn takes 80 % of the planning acceleration,
        // so the corner still moves (well above a crawl) but far below
        // the programmed 2000 mm/s.
        let apex_t = plan.seg_end_times[0];
        let apex = plan
            .profile
            .iter()
            .min_by(|a, b| (a.t - apex_t).abs().total_cmp(&(b.t - apex_t).abs()))
            .unwrap();
        assert!(apex.limit == SpeedLimit::Curvature, "{apex:?}");
        assert!(apex.v > 150.0 && apex.v < 600.0, "apex speed {}", apex.v);
        // The lines on either side still get well past the corner speed
        // (300 mm is too short to reach 2000 mm/s).
        assert!(peak_speed(&plan, &pts, 0.0, plan.duration) > 1500.0);
    }

    #[test]
    fn speed_drop_does_not_overshoot_the_cap() {
        // v1000 into v100 through a z50 corner. The corner runs at the
        // slower of the two speeds; the grid point where the slower piece
        // starts used to keep some of the higher speed.
        let m = model();
        let (start, segs) = right_angle(1000.0, 100.0, 50.0);
        let mut opts = PathOptions::new(&m, 0.004);
        opts.keep_profile = true;
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        // Profile: a point never exceeds the cap of either interval it
        // touches.
        for pair in plan.profile.windows(2) {
            assert!(pair[0].v <= pair[0].cap * (1.0 + 1e-9), "{:?}", pair[0]);
            assert!(pair[1].v <= pair[0].cap * (1.0 + 1e-9), "{:?}", pair);
        }
        // The corner starts 50 mm before the via point (250 mm along).
        let entry = plan.profile.iter().find(|p| p.s >= 250.0 - 1e-9).unwrap();
        assert!(entry.v <= 100.0 * (1.0 + 1e-9), "entry speed {}", entry.v);
        let pts = sample_points(&m, &plan, &Pose::IDENTITY);
        let after = peak_speed(&plan, &pts, entry.t, plan.duration);
        assert!(
            after <= 100.0 * 1.001,
            "ran at {after} mm/s after the entry"
        );
        assert!(after > 99.0, "never reached the slower speed: {after}");
        // Before it, the first move does reach its own speed.
        assert!(peak_speed(&plan, &pts, 0.0, entry.t) > 990.0);
    }

    /// Three lines A, B, C with z10 corners, all at one tool orientation
    /// (the chain of scenario SC-M3-10). B is the near-singular move of
    /// the plan's recipe: 200 mm along world x through the pose of a
    /// posture with axis 5 at 0.5°, so it passes within 0.5° of the wrist
    /// singularity in its middle. A and C (600 mm each, along world y)
    /// lead in and out at right angles.
    fn near_singular_chain(m: &RobotModel, v: f64) -> ([f64; 6], [Segment; 3]) {
        let near = [-0.5, 0.0, -0.2, 2.6, 0.5f64.to_radians(), 0.2];
        let mid = flange_pose(m, &near);
        let q = mid.rotation;
        let b0 = mid.translation - 100.0 * DVec3::X;
        let b1 = mid.translation + 100.0 * DVec3::X;
        let a0 = b0 - 600.0 * DVec3::Y;
        let c1 = b1 + 600.0 * DVec3::Y;
        // Walk the arm back from the near-singular posture to A's start,
        // so the chain starts in the same configuration.
        let mut joints = near;
        for (from, to, steps) in [(mid.translation, b0, 100), (b0, a0, 300)] {
            for k in 1..=steps {
                let p = from.lerp(to, f64::from(k) / f64::from(steps));
                joints = ik::nearest_to_seed(m, &pose(p.x, p.y, p.z, q), &joints)
                    .unwrap()
                    .expect("the lead-in must be reachable")
                    .joints;
            }
        }
        let at = |p: DVec3| pose(p.x, p.y, p.z, q);
        let v_ori = 500f64.to_radians();
        (
            joints,
            [
                Segment::line(&at(a0), &at(b0), v, v_ori, 10.0),
                Segment::line(&at(b0), &at(b1), v, v_ori, 10.0),
                Segment::line(&at(b1), &at(c1), v, v_ori, 0.0),
            ],
        )
    }

    /// The plan's near-singular line alone: 200 mm along world x through
    /// the pose of a posture with axis 5 at 0.5°, the tool orientation
    /// held, starting in that posture's configuration.
    fn near_singular_line(m: &RobotModel, v: f64) -> ([f64; 6], Segment) {
        let near = [-0.5, 0.0, -0.2, 2.6, 0.5f64.to_radians(), 0.2];
        let mid = flange_pose(m, &near);
        let q = mid.rotation;
        let b0 = mid.translation - 100.0 * DVec3::X;
        let b1 = mid.translation + 100.0 * DVec3::X;
        let mut joints = near;
        for k in 1..=100 {
            let p = mid.translation.lerp(b0, f64::from(k) / 100.0);
            joints = ik::nearest_to_seed(m, &pose(p.x, p.y, p.z, q), &joints)
                .unwrap()
                .expect("the line's start must be reachable")
                .joints;
        }
        let at = |p: DVec3| pose(p.x, p.y, p.z, q);
        (
            joints,
            Segment::line(&at(b0), &at(b1), v, 500f64.to_radians(), 0.0),
        )
    }

    #[test]
    fn a_line_near_the_wrist_singularity_has_a_small_segment_minimum() {
        let m = model();
        let (start, seg) = near_singular_line(&m, 500.0);
        let plan = plan_path(&m, start, &[seg], &PathOptions::new(&m, 0.004)).unwrap();
        assert_eq!(plan.closest.len(), 1);
        let closest = plan.closest[0];
        let (wrist, t) = closest.wrist;
        // Axis 5 is at 0.5° in the middle of the line; it may come closer
        // elsewhere.
        assert!(wrist <= 0.5f64.to_radians() + 1e-6, "{closest:?}");
        // The minimum is the smallest over every sample, and its time is
        // that of the sample it was read from.
        let distances: Vec<(f64, ik::SingularityDistance)> = plan
            .samples
            .iter()
            .map(|s| (s.t, ik::singularity_distance(&m, &s.joints).unwrap()))
            .collect();
        let smallest = distances
            .iter()
            .map(|(_, d)| d.wrist_rad)
            .fold(f64::INFINITY, f64::min);
        assert_eq!(wrist, smallest);
        let at_t = distances.iter().find(|(st, _)| *st == t).unwrap();
        assert_eq!(at_t.1.wrist_rad, wrist);
        // It lies in the middle part of the move, not at an end.
        assert!(
            t > 0.25 * plan.duration && t < 0.75 * plan.duration,
            "t={t} of {}",
            plan.duration
        );
        // Shoulder and elbow are far: the wrist centre is a metre or more
        // from axis 1 and the arm is bent.
        let limits = ik::SingularityLimits::default();
        assert!(
            closest.shoulder.0 > 10.0 * limits.shoulder_mm,
            "{closest:?}"
        );
        assert!(closest.elbow.0 > 10.0 * limits.elbow_rad, "{closest:?}");
        // The minimum of each kind is read from the samples too.
        for (kind, (value, when)) in [
            (ik::SingularityKind::Shoulder, closest.shoulder),
            (ik::SingularityKind::Elbow, closest.elbow),
        ] {
            let smallest = distances
                .iter()
                .map(|(_, d)| d.of(kind))
                .fold(f64::INFINITY, f64::min);
            assert_eq!(value, smallest, "{kind:?}");
            assert!((0.0..=plan.duration).contains(&when), "{kind:?}");
        }
    }

    #[test]
    fn passed_wrist_singularity_fires_near_not_only_at_zero() {
        let m = model();
        // Within 0.5° of the singularity, never on it: the old flag (set
        // only for axis 5 within about 1e-8 rad of 0) stayed off here.
        let (start, seg) = near_singular_line(&m, 500.0);
        let plan = plan_path(&m, start, &[seg], &PathOptions::new(&m, 0.004)).unwrap();
        assert!(
            plan.samples.iter().all(|s| s.joints[4].abs() > 1e-6),
            "the line touches axis 5 = 0"
        );
        assert!(plan.passed_wrist_singularity);
        // The chain of three moves: the middle one comes nearest, within
        // the limit; the first stays outside it. (The third starts in the
        // corner after the middle one, still close to the singularity.)
        let (start, segs) = near_singular_chain(&m, 1000.0);
        let plan = plan_path(&m, start, &segs, &PathOptions::new(&m, 0.004)).unwrap();
        assert!(plan.passed_wrist_singularity);
        let limit = ik::SingularityLimits::default().wrist_rad;
        let wrist: Vec<f64> = plan.closest.iter().map(|c| c.wrist.0).collect();
        assert!(wrist[1] < limit && wrist[0] >= limit, "{wrist:?}");
        assert!(wrist[1] < wrist[0].min(wrist[2]), "{wrist:?}");
        // Each minimum's time lies in its own move's time span.
        let mut from = 0.0;
        for (c, end) in plan.closest.iter().zip(&plan.seg_end_times) {
            for kind in ik::SingularityKind::ALL {
                let when = c.of(kind).1;
                assert!(
                    when >= from - 1e-12 && when <= end + 1e-12,
                    "{kind:?} at {when}, span {from}..{end}"
                );
            }
            from = *end;
        }
        // A line far from the wrist singularity (axis 5 near 60°).
        let far = [0.3, 0.2, 0.1, 0.4, 1.0, -0.2];
        let p = flange_pose(&m, &far);
        let to = pose(
            p.translation.x,
            p.translation.y + 150.0,
            p.translation.z,
            p.rotation,
        );
        let seg = Segment::line(&p, &to, 500.0, 500f64.to_radians(), 0.0);
        let plan = plan_path(&m, far, &[seg], &PathOptions::new(&m, 0.004)).unwrap();
        assert!(!plan.passed_wrist_singularity, "{:?}", plan.closest);
        assert!(plan.closest[0].wrist.0 > 30f64.to_radians());
    }

    #[test]
    fn a_turn_in_place_reports_its_closest_too() {
        // A zero-length move (the tool turns about the TCP) from the home
        // posture, where axis 5 is at 0°.
        let m = model();
        let home = [0.0; 6];
        let p = flange_pose(&m, &home);
        let turned = Pose {
            translation: p.translation,
            rotation: p.rotation * DQuat::from_rotation_x(0.3),
        };
        let seg = Segment::line(&p, &turned, 500.0, 200f64.to_radians(), 0.0);
        let plan = plan_path(&m, home, &[seg], &PathOptions::new(&m, 0.004)).unwrap();
        assert_eq!(plan.length, 0.0);
        assert_eq!(plan.closest.len(), 1);
        assert_eq!(plan.closest[0].wrist, (0.0, 0.0));
        assert!(plan.passed_wrist_singularity);
    }

    #[test]
    fn a_segment_without_a_sample_reports_inside_its_own_span() {
        // 150 mm, 2 mm and 150 mm along world y, stops between, sampled
        // every 0.2 s: the 2 mm move holds no output sample of its own.
        let m = model();
        let start = [0.3, 0.2, 0.1, 0.4, 1.0, -0.2];
        let p = flange_pose(&m, &start);
        let at = |dy: f64| {
            pose(
                p.translation.x,
                p.translation.y + dy,
                p.translation.z,
                p.rotation,
            )
        };
        let rot = 500f64.to_radians();
        let segs = [
            Segment::line(&at(0.0), &at(150.0), 500.0, rot, 0.0),
            Segment::line(&at(150.0), &at(152.0), 500.0, rot, 0.0),
            Segment::line(&at(152.0), &at(302.0), 500.0, rot, 0.0),
        ];
        let plan = plan_path(&m, start, &segs, &PathOptions::new(&m, 0.2)).unwrap();
        let (from, to) = (plan.seg_end_times[0], plan.seg_end_times[1]);
        assert!(
            !plan.samples.iter().any(|s| s.t > from && s.t <= to),
            "a sample inside {from}..{to}: the test needs a coarser step"
        );
        let c = plan.closest[1];
        for kind in ik::SingularityKind::ALL {
            let (distance, when) = c.of(kind);
            assert!(
                when >= from && when <= to,
                "{kind:?} at {when}, span {from}..{to}"
            );
            // The distance is that of the posture read at that time.
            let joints = joints_at(&plan.samples, when).unwrap();
            let d = ik::singularity_distance(&m, &joints).unwrap();
            assert_eq!(d.of(kind), distance, "{kind:?}");
        }
    }

    /// Readings of one kind at the given (time, distance) pairs; the other
    /// two kinds far away.
    fn shoulder_readings(pairs: &[(f64, f64)]) -> Vec<(f64, ik::SingularityDistance)> {
        pairs
            .iter()
            .map(|&(t, mm)| {
                (
                    t,
                    ik::SingularityDistance {
                        wrist_rad: 1.0,
                        shoulder_mm: mm,
                        elbow_rad: 1.0,
                    },
                )
            })
            .collect()
    }

    fn minima_of(readings: &[(f64, ik::SingularityDistance)]) -> SegmentClosest {
        SegmentClosest::of_readings(readings.iter().map(|(t, d)| (*t, d)))
    }

    #[test]
    fn a_held_minimum_is_timed_at_its_first_reading() {
        // The readings of a held minimum as a debug build gave them (the
        // wrist centre 1 365 mm from axis 1 through a vertical move): they
        // differ by a few last bits, and the lowest is the fourth.
        let held = shoulder_readings(&[
            (0.5, 1364.9999999999998),
            (0.6, 1364.9999999999995),
            (0.7, 1364.9999999999998),
            (0.8, 1364.9999999999993),
            (0.9, 1365.0),
        ]);
        let c = minima_of(&held);
        // The distance is the lowest read; the time is the hold's start.
        assert_eq!(c.shoulder, (1364.9999999999993, 0.5));
        // The other kinds: equal readings throughout, the first time.
        assert_eq!(c.wrist, (1.0, 0.5));
        assert_eq!(c.elbow, (1.0, 0.5));
        // Readings that arrive at the hold later start it there.
        let approach = shoulder_readings(&[
            (0.0, 1400.0),
            (0.1, 1380.0),
            (0.2, 1364.9999999999998),
            (0.3, 1364.9999999999993),
        ]);
        assert_eq!(minima_of(&approach).shoulder, (1364.9999999999993, 0.2));
    }

    #[test]
    fn a_minimum_reached_later_by_more_than_the_margin_wins() {
        // 2e-6 mm lower than the first reading: beyond the margin.
        let c = minima_of(&shoulder_readings(&[
            (0.0, 100.0),
            (0.1, 100.0 - 2.0 * HELD_SHOULDER_MM),
            (0.2, 100.0),
        ]));
        assert_eq!(c.shoulder, (100.0 - 2.0 * HELD_SHOULDER_MM, 0.1));
        // Half the margin lower: the first reading keeps the time.
        let c = minima_of(&shoulder_readings(&[
            (0.0, 100.0),
            (0.1, 100.0 - 0.5 * HELD_SHOULDER_MM),
        ]));
        assert_eq!(c.shoulder, (100.0 - 0.5 * HELD_SHOULDER_MM, 0.0));
        // The wrist and the elbow have their own margin.
        let angle = |t: f64, wrist: f64, elbow: f64| {
            (
                t,
                ik::SingularityDistance {
                    wrist_rad: wrist,
                    shoulder_mm: 500.0,
                    elbow_rad: elbow,
                },
            )
        };
        let c = minima_of(&[
            angle(0.0, 0.01, 0.02),
            angle(
                0.1,
                0.01 - 2.0 * HELD_WRIST_RAD,
                0.02 - 0.5 * HELD_ELBOW_RAD,
            ),
            angle(
                0.2,
                0.01 - 2.5 * HELD_WRIST_RAD,
                0.02 - 2.0 * HELD_ELBOW_RAD,
            ),
        ]);
        assert_eq!(c.wrist, (0.01 - 2.5 * HELD_WRIST_RAD, 0.1));
        assert_eq!(c.elbow, (0.02 - 2.0 * HELD_ELBOW_RAD, 0.2));
        assert_eq!(c.shoulder, (500.0, 0.0));
        // No reading: nothing seen.
        assert_eq!(minima_of(&[]), SegmentClosest::FAR);
    }

    #[test]
    fn a_slow_pass_can_be_timed_a_sample_early() {
        // A pass 50 mm from the axis-1 line, its minimum at t = 1 s, read
        // every 4 ms: d(t) = 50 + k * (t - 1)^2 with k = v^2 / (2 * 50),
        // the small-angle form of sqrt(50^2 + (v * t)^2).
        let pass = |k: f64| {
            shoulder_readings(&[-2.0, -1.0, 0.0, 1.0, 2.0].map(|i: f64| {
                let dt = 0.004 * i;
                (1.0 + dt, 50.0 + k * dt * dt)
            }))
        };
        // At 10 mm/s (k = 1 mm/s^2) the readings next to the minimum are
        // 1.6e-5 mm above it, beyond the margin: the lowest reading's time.
        assert_eq!(minima_of(&pass(1.0)).shoulder, (50.0, 1.0));
        // At 2 mm/s (k = 0.04 mm/s^2) the reading 4 ms before the minimum
        // is 6.4e-7 mm above it, inside the margin: that reading's time,
        // one sample early, with the lowest distance. The one 8 ms before
        // (2.56e-6 mm above) is outside it.
        let slow = pass(0.04);
        assert!(slow[1].1.shoulder_mm - 50.0 <= HELD_SHOULDER_MM);
        assert!(slow[0].1.shoulder_mm - 50.0 > HELD_SHOULDER_MM);
        assert_eq!(minima_of(&slow).shoulder, (50.0, 1.0 - 0.004));
    }

    #[test]
    fn a_vertical_line_reports_its_shoulder_minimum_at_its_start() {
        // A vertical line with the tool orientation held: the wrist centre
        // moves straight up, so its distance from the axis-1 line stays
        // the same, and the readings differ by rounding only.
        let m = model();
        let start = [0.3, 0.2, 0.1, 0.4, 1.0, -0.2];
        let p = flange_pose(&m, &start);
        let up = pose(
            p.translation.x,
            p.translation.y,
            p.translation.z + 200.0,
            p.rotation,
        );
        let seg = Segment::line(&p, &up, 500.0, 500f64.to_radians(), 0.0);
        let plan = plan_path(&m, start, &[seg], &PathOptions::new(&m, 0.004)).unwrap();
        let shoulder: Vec<f64> = plan
            .samples
            .iter()
            .map(|s| ik::singularity_distance(&m, &s.joints).unwrap().shoulder_mm)
            .collect();
        let lowest = shoulder.iter().copied().fold(f64::INFINITY, f64::min);
        let highest = shoulder.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        // The move holds its shoulder distance to within the margin.
        assert!(
            highest - lowest <= HELD_SHOULDER_MM,
            "the shoulder distance is not held: {lowest} to {highest}"
        );
        assert!(plan.samples.len() > 50, "{}", plan.samples.len());
        // Reported: the lowest distance read, at the first sample's time.
        let (distance, when) = plan.closest[0].shoulder;
        assert_eq!(distance, lowest);
        assert_eq!(when, plan.samples[0].t);
    }

    #[test]
    fn joints_at_reads_between_samples() {
        let s = |t: f64, a: f64| LinearSample {
            t,
            joints: [a, -a, 0.0, 0.0, 0.0, 0.0],
        };
        let samples = [s(0.0, 0.0), s(0.1, 1.0), s(0.2, 3.0)];
        assert_eq!(joints_at(&[], 0.0), None);
        assert_eq!(joints_at(&samples, -1.0).unwrap()[0], 0.0);
        assert_eq!(joints_at(&samples, 0.1).unwrap()[0], 1.0);
        let mid = joints_at(&samples, 0.15).unwrap();
        assert!((mid[0] - 2.0).abs() < 1e-12 && (mid[1] + 2.0).abs() < 1e-12);
        assert_eq!(joints_at(&samples, 5.0).unwrap()[0], 3.0);
    }

    #[test]
    fn a_short_near_singular_stretch_slows_only_itself() {
        // The whole-path stretch used to slow such a chain from end to
        // end by one factor. With local caps only the stretch near the
        // singularity slows down, here at v1000 (and, to show the margin,
        // at v1500 as well).
        let m = model();
        for v in [1000.0, 1500.0] {
            let (start, segs) = near_singular_chain(&m, v);
            let opts = PathOptions::new(&m, 0.004);
            let plan = plan_path(&m, start, &segs, &opts).unwrap();
            assert!(plan.time_scale <= 1.001, "scale {}", plan.time_scale);
            // B really passes near the singularity.
            let mut closest = f64::INFINITY;
            for s in &plan.samples {
                if s.t > plan.seg_end_times[0] && s.t < plan.seg_end_times[1] {
                    closest = closest.min(s.joints[4].abs());
                }
            }
            assert!(
                closest <= 0.5f64.to_radians() + 1e-6,
                "axis 5 only down to {closest}"
            );
            // The cost is B's.
            assert!(plan.joint_limited_s > 0.1, "{}", plan.joint_limited_s);
            assert!(
                plan.seg_joint_limited_s[1] > 0.99 * plan.joint_limited_s,
                "{:?}",
                plan.seg_joint_limited_s
            );
            let joint_spans: Vec<&SlowSpan> = plan
                .slow_spans
                .iter()
                .filter(|s| matches!(s.limit, SpeedLimit::JointSpeed { .. }))
                .collect();
            assert!(!joint_spans.is_empty());
            assert!(
                joint_spans.iter().all(|s| s.segment == 1),
                "{joint_spans:?}"
            );
            assert!(joint_spans.iter().any(|s| s.lowest < 100.0));
            assert_eq!(plan.joint_speed_delay(0), None);
            assert!(plan.joint_speed_delay(1).is_some_and(|d| d > 0.1));
            assert_eq!(plan.joint_speed_delay(2), None);
            // The long parts reach their programmed speed and keep it
            // within 1 %: A from the end of its ramp until it brakes for
            // its corner, C from its corner to its braking. (A z10
            // corner at these speeds is slowed by its curve; 0.15 s
            // covers the ramps on either side.)
            let pts = sample_points(&m, &plan, &Pose::IDENTITY);
            let (a_end, b_end) = (plan.seg_end_times[0], plan.seg_end_times[1]);
            let (mut in_a, mut in_c) = (0, 0);
            for k in 1..pts.len() {
                let (t0, t1) = (plan.samples[k - 1].t, plan.samples[k].t);
                let a = t0 > 0.15 && t1 < a_end - 0.15;
                let c = t0 > b_end + 0.15 && t1 < plan.duration - 0.15;
                if a || c {
                    in_a += usize::from(a);
                    in_c += usize::from(c);
                    let speed = (pts[k] - pts[k - 1]).length() / (t1 - t0);
                    assert!(
                        (speed / v - 1.0).abs() < 0.01,
                        "{speed} mm/s at t = {t0} (A ends {a_end}, B ends {b_end})"
                    );
                }
            }
            assert!(in_a > 20 && in_c > 20, "{in_a} and {in_c} samples");
        }
        let (start, segs) = near_singular_chain(&m, 1000.0);
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        // And no axis is over its limit anywhere.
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
    fn a_zone_on_a_straight_reversal_is_a_stop() {
        // Out along a line and straight back, with a zone at the far
        // point: the corner blend collapses to a point (its two ends
        // coincide). The TCP has to reverse there, so it is planned as a
        // stop at the zone's edge, not as a turn at full speed.
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let a = pose(1300.0, -200.0, 1300.0, q);
        let b = pose(1300.0, 0.0, 1300.0, q);
        let out = Segment::line(&a, &b, 400.0, 3.0, 20.0);
        let back = Segment::line(&b, &a, 400.0, 3.0, 0.0);
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, ik_seed(&m, &a), &[out, back], &opts).unwrap();
        let pts = sample_points(&m, &plan, &Pose::IDENTITY);
        let turn = plan.seg_end_times[0];
        assert!(turn > 0.0 && turn < plan.duration);
        assert!(
            peak_speed(&plan, &pts, turn - 0.006, turn + 0.006) < 60.0,
            "the turn is not a stop"
        );
        assert!(peak_accel(&plan, &pts) <= 1.05 * opts.a_tcp);
        // It turns 20 mm short of the far point and ends where it began.
        let furthest = pts.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
        assert!((furthest - -20.0).abs() < 0.01, "turned at y = {furthest}");
        assert!((pts[pts.len() - 1] - a.translation).length() < 1e-6);
        // The plan says so: the zone was not blended.
        assert_eq!(plan.stop_after, vec![true, true]);
    }

    #[test]
    fn a_move_between_two_reversals_keeps_its_stop_points() {
        // Out, back and out again along one 100 mm line, with zones of
        // half the line at both turns, and a tool turn between the two
        // ends. As stops at the zone edges the two zones would leave
        // nothing of the middle move: its turn of the tool back had no
        // path to happen on and showed up as a jump between two samples,
        // paid for by slowing the whole path. Both points are stop
        // points instead (A-M3-13), so every move runs in full.
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let a = pose(1300.0, -100.0, 1300.0, q);
        let b = pose(1300.0, 0.0, 1300.0, q * DQuat::from_rotation_z(0.35));
        let segs = [
            Segment::line(&a, &b, 400.0, 3.0, 100.0),
            Segment::line(&b, &a, 400.0, 3.0, 100.0),
            Segment::line(&a, &b, 400.0, 3.0, 0.0),
        ];
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, ik_seed(&m, &a), &segs, &opts).unwrap();
        assert!(plan.time_scale <= 1.001, "scale {}", plan.time_scale);
        assert!((plan.length - 300.0).abs() < 1e-9, "{} mm", plan.length);
        assert_eq!(plan.stop_after, vec![true, true, true]);
        // The TCP is at B when the first move ends and back at A when
        // the second ends, and each move takes its time.
        let pts = sample_points(&m, &plan, &Pose::IDENTITY);
        let at = |t: f64| -> DVec3 {
            let k = plan.samples.partition_point(|s| s.t < t).min(pts.len() - 1);
            pts[k]
        };
        assert!((at(plan.seg_end_times[0]) - b.translation).length() < 0.2);
        assert!((at(plan.seg_end_times[1]) - a.translation).length() < 0.2);
        let one = 100.0 / 400.0;
        assert!(plan.seg_end_times[0] > one);
        assert!(plan.seg_end_times[1] - plan.seg_end_times[0] > one);
        assert!(plan.duration - plan.seg_end_times[1] > one);
        // The tool turns at no more than its programmed speed: no jump.
        for pair in plan.samples.windows(2) {
            let dt = pair[1].t - pair[0].t;
            if dt <= 1e-9 {
                continue;
            }
            let turn = flange_pose(&m, &pair[0].joints)
                .rotation
                .angle_between(flange_pose(&m, &pair[1].joints).rotation);
            assert!(turn / dt <= 3.0 * 1.01, "{} rad/s", turn / dt);
        }
        // One reversal next to an ordinary corner is still a stop at the
        // zone's edge (the move between them keeps half of its corner).
        let c = pose(1300.0, -100.0, 1400.0, q);
        let segs = [
            Segment::line(&a, &b, 400.0, 3.0, 100.0),
            Segment::line(&b, &a, 400.0, 3.0, 100.0),
            Segment::line(&a, &c, 400.0, 3.0, 0.0),
        ];
        let plan = plan_path(&m, ik_seed(&m, &a), &segs, &opts).unwrap();
        assert_eq!(plan.stop_after, vec![true, false, true]);
        assert!(plan.time_scale <= 1.001, "scale {}", plan.time_scale);
        let pts = sample_points(&m, &plan, &Pose::IDENTITY);
        let furthest = pts.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
        assert!((furthest - -50.0).abs() < 0.01, "turned at y = {furthest}");
    }

    #[test]
    fn a_whole_path_stretch_is_every_moves_delay() {
        // When a sample still runs an axis over its limit after the
        // local caps, every time of the path is stretched. That delay
        // belongs to every move, also to one with no slow stretch of
        // its own. (Hand-built plans: the rule, not a path.)
        let plan = |time_scale: f64, slow_spans: Vec<SlowSpan>| PathPlan {
            samples: Vec::new(),
            tcp: Vec::new(),
            duration: 2.4,
            time_scale,
            passed_wrist_singularity: false,
            closest: vec![SegmentClosest::FAR; 2],
            seg_end_times: vec![1.2, 2.4],
            stop_after: vec![false, true],
            length: 500.0,
            joint_limited_s: 0.4,
            seg_joint_limited_s: vec![0.25, 0.15],
            slow_spans,
            profile: Vec::new(),
        };
        let stretched = plan(1.2, Vec::new());
        assert_eq!(stretched.joint_speed_delay(0), Some(0.25));
        assert_eq!(stretched.joint_speed_delay(1), Some(0.15));
        assert_eq!(stretched.joint_speed_delay(2), None);
        // Within what the caps leave behind, a move without a slow
        // stretch of its own gets no note.
        let residual = plan(1.0 + 0.5 * (RESIDUAL_STRETCH - 1.0), Vec::new());
        assert_eq!(residual.joint_speed_delay(0), None);
        assert_eq!(residual.joint_speed_delay(1), None);
        // An axis limit inside one move is that move's alone.
        let local = plan(
            1.0,
            vec![SlowSpan {
                segment: 1,
                from: 0.2,
                to: 0.4,
                limit: SpeedLimit::JointSpeed { axis: 3 },
                lowest: 50.0,
            }],
        );
        assert_eq!(local.joint_speed_delay(0), None);
        assert_eq!(local.joint_speed_delay(1), Some(0.15));
    }

    #[test]
    fn profile_is_kept_on_request() {
        let m = model();
        let (start, segs) = right_angle(500.0, 500.0, 50.0);
        let mut opts = PathOptions::new(&m, 0.004);
        let plain = plan_path(&m, start, &segs, &opts).unwrap();
        assert!(plain.profile.is_empty(), "off by default");
        opts.keep_profile = true;
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        // Keeping it changes nothing else.
        assert_eq!(plan.samples, plain.samples);
        let profile = &plan.profile;
        assert!(profile.len() > 1000, "{} points", profile.len());
        let (first, last) = (profile[0], profile[profile.len() - 1]);
        assert!(first.s == 0.0 && first.t == 0.0 && first.v == 0.0);
        assert!((last.s - plan.length).abs() < 1e-9);
        assert!((last.t - plan.duration).abs() < 1e-9);
        assert!(last.v == 0.0);
        for pair in profile.windows(2) {
            let (p, n) = (pair[0], pair[1]);
            assert!(n.s > p.s && n.t > p.t);
            // Speeds under the cap, the cap under the programmed speed.
            assert!(p.v <= p.cap * (1.0 + 1e-9) && n.v <= p.cap * (1.0 + 1e-9));
            assert!(p.cap <= 500.0);
            // The acceleration along the path stays inside what the
            // interval may use, and that inside the planning value.
            let a_t = (n.v * n.v - p.v * p.v).abs() / (2.0 * (n.s - p.s));
            assert!(a_t <= p.a_t_max * (1.0 + 1e-6), "{a_t} > {}", p.a_t_max);
            assert!(p.a_t_max <= opts.a_tcp * (1.0 + 1e-12));
            // Time and speed agree (constant acceleration in between).
            let dt = 2.0 * (n.s - p.s) / (p.v + n.v);
            assert!((n.t - p.t - dt).abs() < 1e-9);
        }
        // The programmed speed is reached and named as the limit there.
        assert!(
            profile
                .iter()
                .any(|p| p.limit == SpeedLimit::Programmed && (p.v - 500.0).abs() < 0.5)
        );
    }

    #[test]
    fn slow_spans_name_their_limit() {
        let m = model();
        let opts = PathOptions::new(&m, 0.004);
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        // 1. A plain line at a speed it can hold: nothing is slow.
        let a = pose(1300.0, -250.0, 1300.0, q);
        let b = pose(1300.0, 250.0, 1300.0, q);
        let seg = Segment::line(&a, &b, 250.0, 3.0, 0.0);
        let plan = plan_path(&m, ik_seed(&m, &a), &[seg], &opts).unwrap();
        assert!(plan.slow_spans.is_empty(), "{:?}", plan.slow_spans);
        assert!(plan.joint_limited_s == 0.0);

        // 2. A short line with a large turn of the tool: the programmed
        // reorientation speed holds the whole move back.
        let turned = pose(1300.0, 40.0, 1300.0, q * DQuat::from_rotation_z(1.0));
        let start = pose(1300.0, 0.0, 1300.0, q);
        let seg = Segment::line(&start, &turned, 1000.0, 0.5, 0.0);
        let plan = plan_path(&m, ik_seed(&m, &start), &[seg], &opts).unwrap();
        assert_eq!(plan.slow_spans.len(), 1, "{:?}", plan.slow_spans);
        let span = plan.slow_spans[0];
        assert_eq!(span.limit, SpeedLimit::Reorientation);
        assert_eq!(span.segment, 0);
        assert!(span.from == 0.0 && (span.to - 1.0).abs() < 1e-9);
        // 40 mm per radian at 0.5 rad/s.
        assert!((span.lowest - 20.0).abs() < 1e-6, "{}", span.lowest);

        // 3. A tight corner: the curve, on each side of the apex.
        // (At 500 mm/s nothing else on these lines is slow.)
        let (start, segs) = right_angle(500.0, 500.0, 10.0);
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        assert_eq!(plan.slow_spans.len(), 2, "{:?}", plan.slow_spans);
        assert!(
            plan.slow_spans
                .iter()
                .all(|s| s.limit == SpeedLimit::Curvature && s.lowest < 300.0)
        );
        assert_eq!(plan.slow_spans[0].segment, 0);
        assert!((plan.slow_spans[0].to - 1.0).abs() < 1e-9);
        assert!(plan.slow_spans[0].from > 0.9);
        assert_eq!(plan.slow_spans[1].segment, 1);
        assert!(plan.slow_spans[1].from == 0.0 && plan.slow_spans[1].to < 0.1);

        // 4. Two moves in one line that turn the tool at different rates,
        // joined by a small zone: the rate has to change within the
        // 10 mm of the reorientation zone (A-M3-3), and the path slows
        // there so the tool's angular acceleration stays bounded
        // (A-M3-2). With a 100 mm zone the same change is gentle enough
        // to run at the programmed speed.
        let p0 = pose(1300.0, -300.0, 1300.0, q);
        let p1 = pose(1300.0, 0.0, 1300.0, q * DQuat::from_rotation_z(0.35));
        let p2 = pose(1300.0, 300.0, 1300.0, q * DQuat::from_rotation_z(0.35));
        let turn_change = |zone: f64| -> PathPlan {
            let segs = [
                Segment::line(&p0, &p1, 500.0, 8.7, zone),
                Segment::line(&p1, &p2, 500.0, 8.7, 0.0),
            ];
            plan_path(&m, ik_seed(&m, &p0), &segs, &opts).unwrap()
        };
        let plan = turn_change(5.0);
        let sharp: Vec<&SlowSpan> = plan
            .slow_spans
            .iter()
            .filter(|s| s.limit == SpeedLimit::ReorientationCurve)
            .collect();
        assert!(!sharp.is_empty(), "{:?}", plan.slow_spans);
        assert!(sharp.iter().all(|s| s.lowest < 500.0));
        // Only inside the zone: the last 5 mm of the first move and the
        // first 5 mm of the second (300 mm each).
        assert!(
            plan.slow_spans.iter().all(|s| if s.segment == 0 {
                s.from > 0.98
            } else {
                s.to < 0.02
            }),
            "{:?}",
            plan.slow_spans
        );
        let gentle = turn_change(100.0);
        assert!(gentle.slow_spans.is_empty(), "{:?}", gentle.slow_spans);

        // 5. The near-singular pass: an axis, by its index.
        let (start, segs) = near_singular_chain(&m, 1000.0);
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        let axes: Vec<usize> = plan
            .slow_spans
            .iter()
            .filter_map(|s| match s.limit {
                SpeedLimit::JointSpeed { axis } => Some(axis),
                _ => None,
            })
            .collect();
        // Near the wrist singularity it is axis 4 (index 3) that spins.
        assert_eq!(axes, vec![3], "{:?}", plan.slow_spans);
    }

    #[test]
    fn accel_scale_halves_the_tangential_acceleration() {
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let a = pose(1300.0, -250.0, 1300.0, q);
        let b = pose(1300.0, 250.0, 1300.0, q);
        let mut opts = PathOptions::new(&m, 0.004);
        opts.keep_profile = true;
        let full = Segment::line(&a, &b, 1000.0, 3.0, 0.0);
        let half = full.with_accel_scale(0.5);
        assert!(full.accel_scale == 1.0 && half.accel_scale == 0.5);
        let start = ik_seed(&m, &a);
        let plan_full = plan_path(&m, start, &[full], &opts).unwrap();
        let plan_half = plan_path(&m, start, &[half], &opts).unwrap();
        for p in &plan_full.profile {
            assert!((p.a_t_max - opts.a_tcp).abs() < 1e-9, "{p:?}");
        }
        for p in &plan_half.profile {
            assert!((p.a_t_max - 0.5 * opts.a_tcp).abs() < 1e-9, "{p:?}");
        }
        // Read from the samples too: the ramp uses half the acceleration
        // and so takes twice as long.
        let pts = sample_points(&m, &plan_half, &Pose::IDENTITY);
        let peak = peak_accel(&plan_half, &pts);
        assert!(
            (peak / (0.5 * opts.a_tcp) - 1.0).abs() < 0.02,
            "read {peak}"
        );
        let ramp = |a: f64| 500.0 / 1000.0 + 1000.0 / a;
        assert!((plan_full.duration - ramp(opts.a_tcp)).abs() < 1e-3);
        assert!((plan_half.duration - ramp(0.5 * opts.a_tcp)).abs() < 1e-3);
        // A corner between two moves uses the smaller factor.
        let (start, mut segs) = right_angle(500.0, 500.0, 50.0);
        segs[1] = segs[1].with_accel_scale(0.25);
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        let corner_from = 250.0;
        for p in plan.profile.iter().filter(|p| p.s >= corner_from) {
            assert!(p.a_t_max <= 0.25 * opts.a_tcp * (1.0 + 1e-12), "{p:?}");
        }
        assert!(
            plan.profile
                .iter()
                .any(|p| p.s < corner_from - 1.0 && p.a_t_max > 0.9 * opts.a_tcp)
        );
        // A scale that is not a positive number is refused.
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                plan_path(&m, start, &[full.with_accel_scale(bad)], &opts),
                Err(PathError::Invalid)
            );
        }
    }

    #[test]
    fn reach_keeps_the_acceleration_budget() {
        // Over one interval the speed gained along the path and the turn
        // at the higher speed share one budget.
        for (y, ds, a, kappa) in [
            (0.0, 0.5, 15_000.0, 0.0),
            (0.0, 0.5, 15_000.0, 0.1),
            (40_000.0, 0.5, 15_000.0, 0.02),
            (100_000.0, 0.25, 7_500.0, 0.05),
        ] {
            let x = reach_sq(y, ds, a, kappa);
            assert!(x >= y);
            let along = (x - y) / (2.0 * ds);
            let turn = kappa * x;
            let total = along.hypot(turn);
            assert!((total / a - 1.0).abs() < 1e-9, "{total} vs {a}");
        }
        // No curve: the plain v² = v0² + 2·a·ds.
        assert!((reach_sq(100.0, 0.5, 15_000.0, 0.0) - 15_100.0).abs() < 1e-9);
        // Already turning with the whole budget: no gain.
        assert_eq!(reach_sq(200_000.0, 0.5, 15_000.0, 0.1), 200_000.0);
        // The summed budget of the tool's angular acceleration: the two
        // shares add up to the budget, taken at the higher speed.
        for (y, ds, a, kappa) in [
            (0.0, 0.5, 6_000.0, 0.0),
            (0.0, 0.5, 6_000.0, 0.005),
            (40_000.0, 0.5, 6_000.0, 0.005),
            (250_000.0, 0.25, 12_000.0, 0.01),
        ] {
            let x = reach_sq_sum(y, ds, a, kappa);
            assert!(x >= y);
            let total = (x - y) / (2.0 * ds) + kappa * x;
            assert!((total / a - 1.0).abs() < 1e-9, "{total} vs {a}");
            // Never more than the budget that only adds in quadrature.
            assert!(x <= reach_sq(y, ds, a, kappa) * (1.0 + 1e-12));
        }
        assert_eq!(reach_sq_sum(2_000_000.0, 0.5, 6_000.0, 0.005), 2_000_000.0);
    }

    #[test]
    fn angular_acceleration_stays_inside_its_budget() {
        // A slow move without reorientation, then a fast one that turns
        // the tool 1 rad over 300 mm, in one line, with a 100 mm
        // reorientation zone around the point between them. After the
        // point the path speeds up while the turning rate still grows
        // through the zone: both add to the tool's angular acceleration,
        // in the same direction. Counted as if they were square to each
        // other (as the turn of a TCP path is), the samples read up to
        // 1.4 times the planning value here; their sum has to stay
        // inside it (A-M3-2).
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let p1 = pose(1300.0, -300.0, 1300.0, q);
        let p2 = pose(1300.0, 0.0, 1300.0, q);
        let p3 = pose(1300.0, 300.0, 1300.0, q * DQuat::from_rotation_z(1.0));
        let segs = [
            Segment::line(&p1, &p2, 100.0, 8.7, 10.0).with_reorientation_zone(100.0, f64::INFINITY),
            Segment::line(&p2, &p3, 2000.0, 8.7, 0.0),
        ];
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, ik_seed(&m, &p1), &segs, &opts).unwrap();
        assert!(plan.time_scale <= 1.001, "scale {}", plan.time_scale);
        let poses = sample_poses(&m, &plan);
        // Angular velocity between consecutive samples (world frame),
        // and its change over evenly spaced steps.
        let dt = opts.sample_dt;
        let mut peak = 0.0f64;
        let mut peak_in_zone = 0.0f64;
        let mut previous: Option<DVec3> = None;
        for k in 1..poses.len() {
            let step = plan.samples[k].t - plan.samples[k - 1].t;
            if (step - dt).abs() > 1e-9 {
                previous = None; // the last sample closes a shorter step
                continue;
            }
            let local =
                rotation_vector((poses[k - 1].rotation.inverse() * poses[k].rotation).normalize());
            let omega = poses[k - 1].rotation * local / dt;
            if let Some(before) = previous {
                let alpha = (omega - before).length() / dt;
                peak = peak.max(alpha);
                let y = poses[k - 1].translation.y;
                if y > 10.0 && y < 100.0 {
                    peak_in_zone = peak_in_zone.max(alpha);
                }
            }
            previous = Some(omega);
        }
        assert!(peak <= 1.02 * opts.a_ori, "read {peak} rad/s²");
        // The budget is used where the path speeds up inside the zone.
        assert!(
            peak_in_zone >= 0.9 * opts.a_ori,
            "only {peak_in_zone} rad/s² in the zone"
        );
        // And the path does speed up in there (the zone ends 100 mm
        // after the point; the first move ran at 100 mm/s).
        let pts = sample_points(&m, &plan, &Pose::IDENTITY);
        let at_zone_end = (1..pts.len())
            .find(|k| pts[*k].y >= 100.0)
            .map(|k| (pts[k] - pts[k - 1]).length() / (plan.samples[k].t - plan.samples[k - 1].t))
            .unwrap();
        assert!(at_zone_end > 500.0, "{at_zone_end} mm/s at the zone's end");
    }

    #[test]
    fn rotation_vector_is_exact_for_small_and_large_angles() {
        for angle in [0.0, 1e-9, 1e-6, 1e-3, 1.0, 3.0] {
            let axis = DVec3::new(1.0, 2.0, -0.5).normalize();
            let rv = rotation_vector(DQuat::from_axis_angle(axis, angle));
            assert!(
                (rv - axis * angle).length() <= 1e-12 + angle * 1e-12,
                "{angle}: {rv}"
            );
        }
        // The shorter way round.
        let rv = rotation_vector(DQuat::from_axis_angle(DVec3::Z, 4.0));
        assert!((rv - DVec3::Z * (4.0 - TAU)).length() < 1e-12, "{rv}");
    }

    /// The angle between two orientations (rad), exact for small angles
    /// (`DQuat::angle_between` goes through `acos` and cannot tell
    /// angles below about 3e-8 rad from zero).
    fn turn_between(a: DQuat, b: DQuat) -> f64 {
        rotation_vector((a.inverse() * b).normalize()).length()
    }

    /// TCP pose of every sample (tool0: the flange).
    fn sample_poses(m: &RobotModel, plan: &PathPlan) -> Vec<Pose> {
        plan.samples
            .iter()
            .map(|s| flange_pose(m, &s.joints))
            .collect()
    }

    /// The corner used by the reorientation-zone tests: 400 mm along +y
    /// to `P2 = (1300, 0, 1300)`, then 400 mm along +z. The first move
    /// keeps the tool's orientation; the second turns it by `turn` (rad)
    /// about the tool's own z. `zone` is the point's `(pzone_tcp,
    /// pzone_ori, zone_ori in degrees)`; `None` leaves the reorientation
    /// zone as the constructors set it.
    fn turning_corner(
        turn: f64,
        zone_mm: f64,
        ori_zone: Option<(f64, f64)>,
    ) -> ([f64; 6], [Segment; 2], DQuat) {
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let p1 = pose(1300.0, -400.0, 1300.0, q);
        let p2 = pose(1300.0, 0.0, 1300.0, q);
        let p3 = pose(1300.0, 0.0, 1700.0, q * DQuat::from_rotation_z(turn));
        let mut first = Segment::line(&p1, &p2, 200.0, 8.7, zone_mm);
        if let Some((mm, deg)) = ori_zone {
            first = first.with_reorientation_zone(mm, deg.to_radians());
        }
        let second = Segment::line(&p2, &p3, 200.0, 8.7, 0.0);
        (ik_seed(&m, &p1), [first, second], q)
    }

    /// For the samples of a [`turning_corner`] plan that lie on one of
    /// its two straight lines: the distance from `P2` along the first
    /// line (`.0`, `None` when not on it) and along the second (`.1`).
    fn distance_from_p2(p: DVec3) -> (Option<f64>, Option<f64>) {
        let on_first = (p.z - 1300.0).abs() < 1e-6 && (p.x - 1300.0).abs() < 1e-6;
        let on_second = p.y.abs() < 1e-6 && (p.x - 1300.0).abs() < 1e-6;
        (
            (on_first && p.y < 0.0).then_some(-p.y),
            (on_second && p.z > 1300.0).then_some(p.z - 1300.0),
        )
    }

    #[test]
    fn reorientation_starts_at_the_reorientation_zone() {
        // z50 is [50 mm, 75 mm, 7.5°] (§3.102 p. 1825). The first move
        // does not turn the tool, the second turns it 30° over 400 mm.
        // Size of the reorientation zone: 75 mm on the way in (nothing
        // to turn, so only pzone_ori counts) and min(75, 7.5°/30° of
        // 400 = 100) = 75 mm on the way out.
        let m = model();
        let turn = 30f64.to_radians();
        let (start, segs, q0) = turning_corner(turn, 50.0, Some((75.0, 7.5)));
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        let (mut before_zone, mut in_zone_in, mut in_zone_out, mut after_zone) = (0, 0, 0, 0);
        let mut last_turned = 0.0f64;
        for pose in sample_poses(&m, &plan) {
            let turned = turn_between(q0, pose.rotation);
            // The tool only ever turns forward.
            assert!(turned >= last_turned - 1e-9, "{turned} after {last_turned}");
            last_turned = turned;
            let (d_in, d_out) = distance_from_p2(pose.translation);
            if let Some(d) = d_in {
                if d >= 75.0 + 1e-6 {
                    // Unchanged until 75 mm before the programmed point.
                    assert!(turned < 1e-9, "turned {turned} rad at {d} mm before P2");
                    before_zone += 1;
                } else if d <= 70.0 && d > 50.0 {
                    // Turning from there on, before the TCP corner
                    // (which starts 50 mm before the point).
                    assert!(turned > 1e-4, "turned only {turned} rad at {d} mm");
                    in_zone_in += 1;
                }
            }
            if let Some(d) = d_out {
                // Where the second move alone would have the tool here.
                let own = segs[1].q_at(d / 400.0);
                let off = turn_between(own, pose.rotation);
                if d >= 75.0 + 1e-6 {
                    assert!(off < 1e-9, "{off} rad off at {d} mm after P2");
                    after_zone += 1;
                } else if d <= 70.0 && d > 50.0 {
                    assert!(off > 1e-5, "only {off} rad off at {d} mm after P2");
                    in_zone_out += 1;
                }
            }
        }
        assert!(before_zone > 100 && after_zone > 100);
        assert!(in_zone_in > 10 && in_zone_out > 10);
        // The programmed end orientation is reached.
        assert!((last_turned - turn).abs() < 1e-9, "{last_turned}");
        // The TCP corner itself is not touched by the reorientation
        // zone: same positions as with the zone left alone.
        let (_, plain, _) = turning_corner(turn, 50.0, None);
        let plain = plan_path(&m, start, &plain, &opts).unwrap();
        assert!((plain.length - plan.length).abs() < 1e-12);
    }

    #[test]
    fn zone_ori_shrinks_the_window_for_large_turns() {
        // A 90° turn on the second move. zone_ori = 7.5° allows 7.5/90
        // of its 400 mm = 33.3 mm, less than pzone_ori = 75 mm, so the
        // tool is back on the second move's own interpolation 33.3 mm
        // after the point (the smaller of the two relations, p. 1824).
        let m = model();
        let turn = FRAC_PI_2;
        let opts = PathOptions::new(&m, 0.004);
        let edge_out = |zone_mm: f64, ori_zone: Option<(f64, f64)>| -> (f64, f64) {
            let (start, segs, _) = turning_corner(turn, zone_mm, ori_zone);
            let plan = plan_path(&m, start, &segs, &opts).unwrap();
            // The last sample still off the second move's interpolation
            // and the first one on it, as distances from P2.
            let (mut last_off, mut first_on) = (0.0f64, f64::INFINITY);
            for pose in sample_poses(&m, &plan) {
                if let (_, Some(d)) = distance_from_p2(pose.translation) {
                    let off = turn_between(segs[1].q_at(d / 400.0), pose.rotation);
                    if off > 1e-9 {
                        last_off = last_off.max(d);
                    } else {
                        first_on = first_on.min(d);
                    }
                }
            }
            (last_off, first_on)
        };
        // Samples are 0.8 mm apart at 200 mm/s.
        let wanted = 400.0 * 7.5 / 90.0;
        let (last_off, first_on) = edge_out(20.0, Some((75.0, 7.5)));
        assert!(
            last_off < wanted && last_off > wanted - 3.0,
            "off until {last_off} mm, wanted {wanted}"
        );
        assert!(
            first_on >= last_off && first_on < wanted + 1.0,
            "{first_on}"
        );
        // Without the angle the zone would be pzone_ori = 75 mm.
        let (last_off, _) = edge_out(20.0, Some((75.0, f64::INFINITY)));
        assert!(
            last_off < 75.0 && last_off > 72.0,
            "off until {last_off} mm"
        );
        // Never smaller than the position zone (p. 1823): with
        // pzone_tcp = 50 mm the 33.3 mm become 50 mm, which is where the
        // TCP corner ends, so every sample on the second line is on the
        // second move's interpolation.
        let (last_off, first_on) = edge_out(50.0, Some((75.0, 7.5)));
        assert!(last_off == 0.0, "off until {last_off} mm");
        assert!(first_on < 51.0, "{first_on}");
    }

    #[test]
    fn zone_ori_counts_the_turn_an_arc_performs() {
        // A 270° arc of radius 300 mm (1413.7 mm) with the tool fixed to
        // the path, then 400 mm straight on without reorientation. The
        // tool turns 270° on the arc although its two programmed
        // orientations are only 90° apart. Zone [10 mm, 200 mm, 27°] on
        // the point between them: 27°/270° of the arc = 141.4 mm, less
        // than pzone_ori = 200 mm. (Against the 90° between the two
        // orientations it would be 27/90 of the arc, so 200 mm.)
        let m = model();
        let q = DQuat::from_rotation_x(std::f64::consts::PI);
        let (cx, r, z) = (1300.0, 300.0, 1300.0);
        let sweep = 1.5 * std::f64::consts::PI;
        let on_circle = |phi: f64| -> Pose {
            pose(
                cx + r * phi.cos(),
                r * phi.sin(),
                z,
                DQuat::from_rotation_z(phi) * q,
            )
        };
        let (p1, cir, p2) = (on_circle(0.0), on_circle(sweep / 2.0), on_circle(sweep));
        let p3 = pose(cx + 400.0, -r, z, p2.rotation);
        let (arc, flags) = Segment::arc(&p1, &cir, &p2, 200.0, 8.7, 10.0).unwrap();
        assert!((flags.sweep - sweep).abs() < 1e-9);
        assert!((arc.turned_angle() - sweep).abs() < 1e-9);
        assert!(turn_between(p1.rotation, p2.rotation) < FRAC_PI_2 + 1e-9);
        // An arc that also turns the tool relative to the path turns it
        // at a rate of the same size all along.
        let tilted = Pose {
            rotation: p2.rotation * DQuat::from_rotation_x(0.4),
            ..p2
        };
        let (turning, _) = Segment::arc(&p1, &cir, &tilted, 200.0, 8.7, 10.0).unwrap();
        for u in [0.25, 0.5, 1.0] {
            assert!((turning.rate_at(u).length() - turning.turned_angle()).abs() < 1e-12);
        }
        assert!(turning.turned_angle() > turn_between(p1.rotation, tilted.rotation) + 1.0);

        let segs = [
            arc.with_reorientation_zone(200.0, 27f64.to_radians()),
            Segment::line(&p2, &p3, 200.0, 8.7, 0.0),
        ];
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, ik_seed(&m, &p1), &segs, &opts).unwrap();
        assert_eq!(plan.stop_after, vec![false, true]);
        let edge = r * sweep * 27.0 / 270.0;
        let (mut on_arc_between, mut inside) = (0, 0);
        for pose in sample_poses(&m, &plan) {
            let (dx, dy) = (pose.translation.x - cx, pose.translation.y);
            if (dx.hypot(dy) - r).abs() > 1e-6 {
                continue; // the corner blend and the line after it
            }
            let raw = dy.atan2(dx);
            let phi = if raw < -FRAC_PI_2 + 0.1 {
                raw + TAU
            } else {
                raw
            };
            // Path left to the programmed point, along the arc.
            let d = r * (sweep - phi);
            let off = turn_between(segs[0].q_at(phi / sweep), pose.rotation);
            if d >= edge + 1e-6 {
                // On the arc's own interpolation up to the zone's edge.
                assert!(off < 1e-9, "{off} rad off at {d} mm before the point");
                if d < 200.0 {
                    on_arc_between += 1;
                }
            } else if d <= 130.0 && d > 100.0 {
                // Turning into the next move from there on.
                assert!(off > 5e-4, "only {off} rad off at {d} mm");
                inside += 1;
            }
        }
        assert!(on_arc_between > 50 && inside > 20);
    }

    #[test]
    fn pzone_ori_below_pzone_tcp_is_raised() {
        // "The size must be larger than the corresponding value for
        // pzone_tcp. If a lower value is specified, the size is
        // automatically increased to make it the same as pzone_tcp"
        // (p. 1826): 5 mm with a 50 mm position zone plans exactly like
        // 50 mm, and like a segment whose reorientation zone was never
        // set.
        let m = model();
        let turn = 30f64.to_radians();
        let opts = PathOptions::new(&m, 0.004);
        let plan_for = |ori_zone: Option<(f64, f64)>| -> PathPlan {
            let (start, segs, _) = turning_corner(turn, 50.0, ori_zone);
            plan_path(&m, start, &segs, &opts).unwrap()
        };
        let raised = plan_for(Some((5.0, f64::INFINITY)));
        assert_eq!(raised, plan_for(Some((50.0, f64::INFINITY))));
        assert_eq!(raised, plan_for(None));
        // Values that are no size at all count as 0 and are raised too.
        assert_eq!(raised, plan_for(Some((-3.0, f64::INFINITY))));
        assert_eq!(raised, plan_for(Some((f64::NAN, f64::NAN))));
        // And it is the position zone: the tool keeps its orientation
        // until the TCP corner starts, 50 mm before the point. A larger
        // reorientation zone starts turning earlier.
        let q0 = DQuat::from_rotation_y(FRAC_PI_2);
        let first_turned = |plan: &PathPlan| -> f64 {
            sample_poses(&m, plan)
                .iter()
                .filter(|p| turn_between(q0, p.rotation) > 1e-9)
                .filter_map(|p| distance_from_p2(p.translation).0)
                .fold(0.0f64, f64::max)
        };
        // (0 = no sample on the first line has turned.)
        assert!(first_turned(&raised) == 0.0, "{}", first_turned(&raised));
        let wider = first_turned(&plan_for(Some((75.0, f64::INFINITY))));
        assert!(wider > 72.0 && wider < 75.0, "{wider}");
    }

    #[test]
    fn orientation_is_c1_through_a_corner() {
        // The turning rate of the tool along the path (rad per mm) used
        // to jump at the corner apex, from the first move's rate to the
        // second's, and the path slowed down there to pay for it. Through
        // the reorientation zone the rate changes smoothly, and the
        // corner runs at the programmed speed.
        let m = model();
        let turn = 30f64.to_radians();
        let (start, segs, _) = turning_corner(turn, 50.0, Some((75.0, 7.5)));
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        let poses = sample_poses(&m, &plan);
        // Rate between consecutive samples, as a world-frame rotation
        // vector per mm of path; only where the TCP moves at speed (the
        // first and last samples are a fraction of a millimetre apart).
        let mut rates: Vec<DVec3> = Vec::new();
        for pair in poses.windows(2) {
            let step = (pair[1].translation - pair[0].translation).length();
            if step < 0.5 {
                continue;
            }
            let local =
                rotation_vector((pair[0].rotation.inverse() * pair[1].rotation).normalize());
            rates.push(pair[0].rotation * local / step);
        }
        assert!(rates.len() > 500, "{} rates", rates.len());
        // The second move turns at 30° / 400 mm; the first not at all.
        let full = turn / 400.0;
        let largest = rates.iter().map(|r| r.length()).fold(0.0f64, f64::max);
        assert!(largest > 0.99 * full, "largest rate {largest}, move {full}");
        let jump = rates
            .windows(2)
            .map(|w| (w[1] - w[0]).length())
            .fold(0.0f64, f64::max);
        // A jump at the apex would be the whole difference, `full`, in
        // one step. The blend spreads it over about 125 mm of path:
        // 0.8 mm steps change the rate by a few per cent of it.
        assert!(jump < 0.05 * full, "rate jumps by {jump} of {full}");
        // No stretch is held back for the change of the rate, and the
        // corner keeps the programmed 200 mm/s.
        assert!(
            !plan
                .slow_spans
                .iter()
                .any(|s| s.limit == SpeedLimit::ReorientationCurve),
            "{:?}",
            plan.slow_spans
        );
        let pts = sample_points(&m, &plan, &Pose::IDENTITY);
        let apex = plan.seg_end_times[0];
        let mut slowest = f64::INFINITY;
        for k in 1..pts.len() {
            let (t0, t1) = (plan.samples[k - 1].t, plan.samples[k].t);
            if t0 > apex - 0.3 && t1 < apex + 0.3 {
                slowest = slowest.min((pts[k] - pts[k - 1]).length() / (t1 - t0));
            }
        }
        assert!(slowest > 199.0, "the corner dips to {slowest} mm/s");
    }

    #[test]
    fn a_quiet_move_does_not_turn_the_tool_backwards() {
        // A long move, a 10 mm move that turns the tool 10°, a long
        // move, all in one line with z50 at both points. The short move
        // caps both position zones at 5 mm, and its own side of each
        // reorientation zone with them; the long moves could give 75 mm.
        // A blend over 75 mm of a move that does not turn into a move
        // that turns 1° per mm would swing the tool about 8° the wrong
        // way before the first point and past the end orientation after
        // the second. The quiet side is limited to twice the other
        // side's zone (10 mm), and the tool turns from 0° to 10° without
        // ever going back.
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let turn = 10f64.to_radians();
        let p0 = pose(1300.0, -400.0, 1300.0, q);
        let p1 = pose(1300.0, 0.0, 1300.0, q);
        let p2 = pose(1300.0, 10.0, 1300.0, q * DQuat::from_rotation_z(turn));
        let p3 = pose(1300.0, 410.0, 1300.0, q * DQuat::from_rotation_z(turn));
        let z50 = |s: Segment| s.with_reorientation_zone(75.0, 7.5f64.to_radians());
        let segs = [
            z50(Segment::line(&p0, &p1, 200.0, 8.7, 50.0)),
            z50(Segment::line(&p1, &p2, 200.0, 8.7, 50.0)),
            Segment::line(&p2, &p3, 200.0, 8.7, 0.0),
        ];
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, ik_seed(&m, &p0), &segs, &opts).unwrap();
        assert_eq!(plan.stop_after, vec![false, false, true]);
        let mut last = 0.0f64;
        let (mut still_before, mut still_after) = (0, 0);
        for pose in sample_poses(&m, &plan) {
            // The signed turn about the tool's z.
            let angle = rotation_vector((q.inverse() * pose.rotation).normalize()).dot(DVec3::Z);
            assert!(angle >= last - 1e-9, "back from {last} to {angle} rad");
            assert!(angle <= turn + 1e-9, "past the end: {angle} rad");
            last = angle;
            let y = pose.translation.y;
            if y <= -10.0 - 1e-6 {
                assert!(angle.abs() < 1e-9, "{angle} rad at y = {y}");
                still_before += 1;
            }
            if y >= 20.0 + 1e-6 {
                assert!((angle - turn).abs() < 1e-9, "{angle} rad at y = {y}");
                still_after += 1;
            }
        }
        assert!(still_before > 100 && still_after > 100);
        assert!((last - turn).abs() < 1e-9);
    }

    #[test]
    fn a_small_move_with_a_large_turn_shrinks_the_position_zone() {
        // "If the reorientation is large and the position movement is
        // small, the position zone can be reduced to the size of the
        // reorientation and additional axis zone" (p. 1823). A 0.5 mm
        // move that turns the tool 90°, between two long moves, z50 at
        // both of its ends: zone_ori = 7.5° allows 7.5/90 of 0.5 mm =
        // 0.04 mm, too small to blend, so both ends are stops.
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let opts = PathOptions::new(&m, 0.004);
        let stops = |turn: f64, ori_zone: Option<(f64, f64)>| -> Vec<bool> {
            let p0 = pose(1300.0, -300.0, 1300.0, q);
            let p1 = pose(1300.0, 0.0, 1300.0, q);
            let p2 = pose(1300.0, 0.5, 1300.0, q * DQuat::from_rotation_z(turn));
            let p3 = pose(1300.0, 300.5, 1300.0, q * DQuat::from_rotation_z(turn));
            let zone = |s: Segment| match ori_zone {
                Some((mm, deg)) => s.with_reorientation_zone(mm, deg.to_radians()),
                None => s,
            };
            let segs = [
                zone(Segment::line(&p0, &p1, 200.0, 8.7, 50.0)),
                zone(Segment::line(&p1, &p2, 200.0, 8.7, 50.0)),
                Segment::line(&p2, &p3, 200.0, 8.7, 0.0),
            ];
            let plan = plan_path(&m, ik_seed(&m, &p0), &segs, &opts).unwrap();
            // Whatever the zones, the end pose is reached.
            let end = flange_pose(&m, &plan.samples[plan.samples.len() - 1].joints);
            assert!((end.translation - p3.translation).length() < 1e-6);
            assert!(turn_between(end.rotation, p3.rotation) < 1e-9);
            plan.stop_after
        };
        assert_eq!(stops(FRAC_PI_2, Some((75.0, 7.5))), vec![true, true, true]);
        // A 5° turn is within zone_ori: the position zone stays at half
        // the short move and both points are fly-by points.
        assert_eq!(
            stops(5f64.to_radians(), Some((75.0, 7.5))),
            vec![false, false, true]
        );
        // A segment whose reorientation zone was never set has no limit
        // by angle and keeps its position zone as well.
        assert_eq!(stops(FRAC_PI_2, None), vec![false, false, true]);
    }

    #[test]
    fn a_zone_run_as_a_stop_reaches_the_programmed_orientation() {
        // Out along a line and straight back with z20 at the far point,
        // the tool turning 0.35 rad on the way out and back again. The
        // TCP stops 20 mm short of the point (A-M3-13); there is no
        // reorientation zone at a stop, and the tool reaches the
        // programmed orientation there instead of jumping from one
        // move's interpolation to the other's.
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let a = pose(1300.0, -200.0, 1300.0, q);
        let b = pose(1300.0, 0.0, 1300.0, q * DQuat::from_rotation_z(0.35));
        let z20 = |s: Segment| s.with_reorientation_zone(30.0, 3f64.to_radians());
        let segs = [
            z20(Segment::line(&a, &b, 400.0, 3.0, 20.0)),
            Segment::line(&b, &a, 400.0, 3.0, 0.0),
        ];
        let opts = PathOptions::new(&m, 0.004);
        let plan = plan_path(&m, ik_seed(&m, &a), &segs, &opts).unwrap();
        assert_eq!(plan.stop_after, vec![true, true]);
        assert!(plan.time_scale <= 1.001, "scale {}", plan.time_scale);
        let poses = sample_poses(&m, &plan);
        // At the turn (the sample furthest out) the tool has the
        // programmed orientation of the far point.
        let turn_at = poses
            .iter()
            .max_by(|x, y| x.translation.y.total_cmp(&y.translation.y))
            .unwrap();
        assert!((turn_at.translation.y - -20.0).abs() < 0.01);
        let off = turn_between(turn_at.rotation, b.rotation);
        assert!(off < 1e-4, "{off} rad from the programmed orientation");
        // No jump: the tool never turns faster than programmed.
        for (pair, t) in poses.windows(2).zip(plan.samples.windows(2)) {
            let dt = t[1].t - t[0].t;
            if dt <= 1e-9 {
                continue;
            }
            let rate = turn_between(pair[0].rotation, pair[1].rotation) / dt;
            assert!(rate <= 3.0 * 1.01, "{rate} rad/s");
        }
    }

    #[test]
    fn segment_rate_matches_its_orientation() {
        // `rate_at` against a small step of `q_at`, for a line, an arc
        // whose tool is fixed to the path, and an arc that also turns
        // the tool relative to the path.
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let turned = q * DQuat::from_axis_angle(DVec3::new(0.3, -0.5, 0.8).normalize(), 0.9);
        let from = pose(1600.0, 0.0, 1300.0, q);
        let s2 = 300.0 / f64::sqrt(2.0);
        let cir = pose(1300.0 + s2, 0.0, 1300.0 + s2, q);
        let line = Segment::line(&from, &pose(1600.0, 300.0, 1300.0, turned), 500.0, 3.0, 0.0);
        let sweep = DQuat::from_axis_angle(-DVec3::Y, FRAC_PI_2);
        let (fixed, _) = Segment::arc(
            &from,
            &cir,
            &pose(1300.0, 0.0, 1600.0, sweep * q),
            500.0,
            3.0,
            0.0,
        )
        .unwrap();
        let (turning, _) = Segment::arc(
            &from,
            &cir,
            &pose(1300.0, 0.0, 1600.0, turned),
            500.0,
            3.0,
            0.0,
        )
        .unwrap();
        // The line turns 0.9 rad at a constant rate; the path-fixed arc
        // turns with its sweep, a quarter turn.
        assert!((line.rate_at(0.3).length() - 0.9).abs() < 1e-9);
        assert!((fixed.rate_at(0.3).length() - FRAC_PI_2).abs() < 1e-9);
        let h = 1e-6;
        for seg in [line, fixed, turning] {
            for u in [0.0, 0.25, 0.5, 0.8] {
                let step = rotation_vector((seg.q_at(u).inverse() * seg.q_at(u + h)).normalize());
                let rate = seg.rate_at(u);
                assert!(
                    (step / h - rate).length() < 1e-5,
                    "u = {u}: stepped {}, rate {rate}",
                    step / h
                );
            }
        }
    }

    #[test]
    fn blend_turning_formula_matches_its_orientation() {
        // The turning rate and its change along the path, as the blend's
        // formula gives them, against differences of the orientation
        // itself: a moderate turn, a large one (2.5 rad inside the zone,
        // with end rates that point other ways) and a tiny one (the
        // power-series branch).
        let q0 = DQuat::from_axis_angle(DVec3::new(1.0, 2.0, -0.5).normalize(), 0.3);
        let moderate = OriBlend::new(
            10.0,
            90.0,
            q0,
            q0 * DQuat::from_scaled_axis(DVec3::new(0.4, -0.2, 0.3)),
            DVec3::new(0.002, 0.001, -0.003),
            DVec3::new(-0.001, 0.004, 0.002),
            0,
        );
        let large = OriBlend::new(
            3.0,
            5.0,
            q0,
            q0 * DQuat::from_scaled_axis(DVec3::new(1.5, -1.6, 1.2)),
            DVec3::new(0.2, 0.1, -0.3),
            DVec3::new(-0.1, 0.4, 0.2),
            0,
        );
        let tiny = OriBlend::new(
            0.0,
            40.0,
            q0,
            q0 * DQuat::from_scaled_axis(DVec3::new(4e-4, -2e-4, 3e-4)),
            DVec3::new(2e-5, 1e-5, -3e-5),
            DVec3::new(-1e-5, 4e-5, 2e-5),
            0,
        );
        for (name, blend) in [("moderate", moderate), ("large", large), ("tiny", tiny)] {
            let len = blend.s1 - blend.s0;
            let h = 1e-4 * len;
            // The turn over [s − h/2, s + h/2] per mm, in the base frame.
            let rate = |s: f64| -> DVec3 {
                let (a, b) = (blend.q_at(s - 0.5 * h), blend.q_at(s + 0.5 * h));
                a * rotation_vector((a.inverse() * b).normalize()) / h
            };
            let mut largest = (0.0f64, 0.0f64);
            for share in [0.05, 0.2, 0.37, 0.5, 0.71, 0.9, 0.95] {
                let s = blend.s0 + share * len;
                let (by_formula, change_by_formula) = blend.turning_at(s);
                let stepped = rate(s).length();
                let change_stepped = ((rate(s + h) - rate(s - h)) / (2.0 * h)).length();
                assert!(
                    (by_formula - stepped).abs() <= 1e-6 * stepped.max(largest.0),
                    "{name}, {share} of the zone: rate {by_formula} by the formula, {stepped} \
                     by steps"
                );
                assert!(
                    (change_by_formula - change_stepped).abs()
                        <= 1e-4 * change_stepped.max(largest.1),
                    "{name}, {share} of the zone: change of the rate {change_by_formula} by \
                     the formula, {change_stepped} by steps"
                );
                largest = (largest.0.max(stepped), largest.1.max(change_stepped));
            }
            assert!(largest.0 > 0.0 && largest.1 > 0.0, "{name}: {largest:?}");
            // The largest over a stretch covers every point of it (within
            // 1 % between two readings).
            let (rate_max, change_max) = blend.steepest(blend.s0, blend.s1);
            for share in [0.0, 0.03, 0.4, 0.77, 1.0] {
                let (r, c) = blend.turning_at(blend.s0 + share * len);
                assert!(
                    rate_max >= r * 0.99 && change_max >= c * 0.99,
                    "{name}, {share} of the zone: {r} and {c} against the largest {rate_max} \
                     and {change_max}"
                );
            }
        }
    }

    #[test]
    fn blend_meets_both_moves_with_their_rates() {
        // The blend through a reorientation zone on its own: it starts
        // and ends on the given orientations and turns there at the
        // given rates, also when the two rates point different ways.
        let q0 = DQuat::from_axis_angle(DVec3::new(1.0, 2.0, -0.5).normalize(), 0.3);
        let q1 = q0 * DQuat::from_scaled_axis(DVec3::new(0.4, -0.2, 0.3));
        let w0 = DVec3::new(0.002, 0.001, -0.003);
        let w1 = DVec3::new(-0.001, 0.004, 0.002);
        let blend = OriBlend::new(10.0, 90.0, q0, q1, w0, w1, 0);
        assert!(turn_between(blend.q_at(10.0), q0) < 1e-12);
        assert!(turn_between(blend.q_at(90.0), q1) < 1e-12);
        let rate = |s: f64, h: f64| -> DVec3 {
            rotation_vector((blend.q_at(s).inverse() * blend.q_at(s + h)).normalize()) / h
        };
        let h = 1e-5;
        assert!((rate(10.0, h) - w0).length() < 1e-6, "{}", rate(10.0, h));
        assert!(
            (rate(90.0 - h, h) - w1).length() < 1e-6,
            "{}",
            rate(90.0 - h, h)
        );
        // In between the rate has no jump: neighbouring 0.5 mm steps
        // differ by about 0.0003 rad/mm, against rates of about 0.01.
        let mut prev = rate(10.0, 0.5);
        let mut fastest = 0.0f64;
        for k in 1..159 {
            let here = rate(10.0 + 0.5 * f64::from(k), 0.5);
            assert!((here - prev).length() < 5e-4, "step {k}: {prev} to {here}");
            fastest = fastest.max(here.length());
            prev = here;
        }
        assert!(fastest > 5e-3, "fastest rate {fastest}");

        // Two moves that turn steadily the same way: the blend keeps
        // their rate, also over more than half a turn (200° in 80 mm
        // here), where the shorter way round would be the other way.
        let steady = DVec3::Z * (200f64.to_radians() / 80.0);
        let q1 = q0 * DQuat::from_rotation_z(200f64.to_radians());
        let blend = OriBlend::new(10.0, 90.0, q0, q1, steady, steady, 0);
        let half = q0 * DQuat::from_rotation_z(100f64.to_radians());
        assert!(turn_between(blend.q_at(50.0), half) < 1e-9);
        // Without rates to say otherwise it is the shorter way: 160°
        // back, so 80° back at the middle.
        let blend = OriBlend::new(10.0, 90.0, q0, q1, DVec3::ZERO, DVec3::ZERO, 0);
        let half = q0 * DQuat::from_rotation_z(-80f64.to_radians());
        assert!(turn_between(blend.q_at(50.0), half) < 1e-9);
        // Almost a full turn inside one zone (359.9°), with an end rate
        // that is not quite about the same axis: still an orientation,
        // and still half-way round at the middle.
        let nearly = 359.9f64.to_radians();
        let steady = DVec3::Z * (nearly / 80.0);
        let q1 = q0 * DQuat::from_rotation_z(nearly);
        let tilted = steady + DVec3::X * 1e-3;
        let blend = OriBlend::new(10.0, 90.0, q0, q1, steady, tilted, 0);
        let middle = blend.q_at(50.0);
        assert!(middle.is_finite() && (middle.length() - 1.0).abs() < 1e-12);
        let half = q0 * DQuat::from_rotation_z(0.5 * nearly);
        assert!(turn_between(middle, half) < 0.05, "{middle}");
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

    /// Largest angular acceleration of the tool read from a plan's
    /// samples (rad/s²): the change of the turn per step over evenly
    /// spaced steps, in the base frame.
    fn peak_angular_acceleration(m: &RobotModel, plan: &PathPlan, dt: f64) -> f64 {
        let poses = sample_poses(m, plan);
        let mut peak = 0.0f64;
        let mut previous: Option<DVec3> = None;
        for k in 1..poses.len() {
            let step = plan.samples[k].t - plan.samples[k - 1].t;
            if (step - dt).abs() > 1e-9 {
                previous = None; // the last sample closes a shorter step
                continue;
            }
            let local =
                rotation_vector((poses[k - 1].rotation.inverse() * poses[k].rotation).normalize());
            let omega = poses[k - 1].rotation * local / dt;
            if let Some(before) = previous {
                peak = peak.max((omega - before).length() / dt);
            }
            previous = Some(omega);
        }
        peak
    }

    /// Largest reorientation speed of the tool read from a plan's samples
    /// (rad/s): the turn per step over evenly spaced steps.
    fn peak_reorientation_speed(m: &RobotModel, plan: &PathPlan, dt: f64) -> f64 {
        let poses = sample_poses(m, plan);
        (1..poses.len())
            .filter(|k| (plan.samples[*k].t - plan.samples[*k - 1].t - dt).abs() <= 1e-9)
            .map(|k| turn_between(poses[k - 1].rotation, poses[k].rotation) / dt)
            .fold(0.0, f64::max)
    }

    /// Out along +y for `out_mm` to a fly-by point and back from it for
    /// 300 mm, the path turning by `turn_deg` there (in the y-z plane),
    /// both moves at `v` mm/s. The point has the z5 row (5 mm, 8 mm,
    /// 0.8°). The tool turns 0.9 rad on the way out and 0.8 rad about
    /// another axis on the way back, so the reorientation zone is set by
    /// `zone_ori` and reaches only a little past the position zone.
    fn out_and_back(turn_deg: f64, v: f64, out_mm: f64) -> ([f64; 6], [Segment; 2]) {
        let m = model();
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let q2 = q * DQuat::from_rotation_z(0.9);
        let back = (180.0 - turn_deg).to_radians();
        let p1 = pose(1300.0, -300.0, 1300.0, q);
        let p2 = pose(1300.0, -300.0 + out_mm, 1300.0, q2);
        let p3 = pose(
            1300.0,
            -300.0 + out_mm - 300.0 * back.cos(),
            1300.0 + 300.0 * back.sin(),
            q2 * DQuat::from_rotation_x(0.8),
        );
        let segs = [
            Segment::line(&p1, &p2, v, 8.7, 5.0).with_reorientation_zone(8.0, 0.8f64.to_radians()),
            Segment::line(&p2, &p3, v, 8.7, 0.0),
        ];
        (ik_seed(&m, &p1), segs)
    }

    #[test]
    fn a_near_reversal_keeps_the_angular_acceleration() {
        // A fly-by point where the path turns 176°: the corner blend's
        // chord is 0.35 mm, and the reorientation zone reaches about
        // 1 mm before the blend and 0.2 mm after it; on that short way
        // the tool makes up the turn of both zone edges. From the grid's
        // differences alone (planned with the near-reversal rule out of
        // reach) the tool's angular acceleration reads about 1.5 times
        // its planning value; with the blend's own formula it stays
        // inside it. Measured: 1.577 and 1.550 without, 0.956 and 1.000
        // with.
        let m = model();
        let opts = PathOptions::new(&m, 0.004);
        for (v, out_mm) in [(50.0, 384.1), (200.0, 384.0)] {
            let (start, segs) = out_and_back(176.0, v, out_mm);
            let plan = plan_path(&m, start, &segs, &opts).unwrap();
            let grid_only = plan_path_with(&m, start, &segs, &opts, f64::INFINITY).unwrap();
            let held = peak_angular_acceleration(&m, &plan, opts.sample_dt) / opts.a_ori;
            let before = peak_angular_acceleration(&m, &grid_only, opts.sample_dt) / opts.a_ori;
            assert!(
                before > 1.3,
                "v{v}: the grid alone already holds it ({before} of the planning value); \
                 this case no longer shows the defect"
            );
            assert!(held <= 1.02, "v{v}: {held} of the planning value");
            // The same curve, and slower only by what the zone costs:
            // 0.022 s here, on 13.6 s and on 3.5 s.
            assert_eq!(plan.length.to_bits(), grid_only.length.to_bits());
            let extra = plan.duration - grid_only.duration;
            assert!(
                extra > 0.0 && extra < 0.01 * grid_only.duration,
                "v{v}: {extra} s more on {} s",
                grid_only.duration
            );
        }
    }

    #[test]
    fn a_near_reversal_keeps_the_reorientation_speed() {
        // The same point with a low programmed reorientation speed
        // (0.2 rad/s), so that it and not the angular acceleration sets
        // the speed through the zone. The grid's average over the
        // interval that holds the zone's edge is below the rate the tool
        // turns at inside the zone, so the cap from it let the tool turn
        // faster than programmed; the largest rate from the blend's
        // formula holds it. Measured: 1.038 to 1.039 times the
        // programmed speed without, 1.000 with.
        let m = model();
        let opts = PathOptions::new(&m, 0.004);
        let mut worst = (0.0f64, 0.0f64);
        for step in 0..4 {
            let (start, mut segs) = out_and_back(176.0, 200.0, 384.0 + 0.1 * f64::from(step));
            for seg in &mut segs {
                seg.v_ori = 0.2;
            }
            let plan = plan_path(&m, start, &segs, &opts).unwrap();
            let grid_only = plan_path_with(&m, start, &segs, &opts, f64::INFINITY).unwrap();
            let held = peak_reorientation_speed(&m, &plan, opts.sample_dt) / 0.2;
            let before = peak_reorientation_speed(&m, &grid_only, opts.sample_dt) / 0.2;
            assert!(
                held <= 1.001,
                "{held} of the programmed reorientation speed"
            );
            worst = (worst.0.max(before), worst.1.max(held));
        }
        assert!(
            worst.0 > 1.02,
            "the grid alone already holds it ({} of the programmed speed); these cases no \
             longer show the defect",
            worst.0
        );
        // The cap is used, not undercut: the tool does turn at the
        // programmed speed.
        assert!(worst.1 > 0.99, "only {} of the programmed speed", worst.1);
    }

    #[test]
    fn the_near_reversal_rule_leaves_other_paths_as_they_are() {
        // Below the near-reversal turn nothing is read from the blend's
        // formula: the plan is the same, to the last bit and with its
        // whole speed profile, as one planned with the rule out of reach.
        let m = model();
        let mut opts = PathOptions::new(&m, 0.004);
        opts.keep_profile = true;
        for turn_deg in [30.0, 90.0, 120.0, 149.0] {
            let (start, segs) = out_and_back(turn_deg, 200.0, 384.0);
            let plan = plan_path(&m, start, &segs, &opts).unwrap();
            let grid_only = plan_path_with(&m, start, &segs, &opts, f64::INFINITY).unwrap();
            assert!(!plan.stop_after[0], "{turn_deg}°: the point is a fly-by");
            assert!(
                plan == grid_only,
                "a turn of {turn_deg}° is planned differently"
            );
        }
        // The same next to an arc (the turn is the angle between the two
        // moves' directions at the point; about 68° here).
        let q = DQuat::from_rotation_y(FRAC_PI_2);
        let p1 = pose(1300.0, -300.0, 1300.0, q);
        let p2 = pose(1300.0, 0.0, 1300.0, q * DQuat::from_rotation_z(0.9));
        let cir = pose(1300.0, 60.0, 1450.0, q * DQuat::from_rotation_z(0.6));
        let p3 = pose(1300.0, 0.0, 1600.0, q * DQuat::from_rotation_z(0.3));
        let (arc, flags) = Segment::arc(&p2, &cir, &p3, 200.0, 8.7, 0.0).unwrap();
        assert!(!flags.collinear);
        let segs = [
            Segment::line(&p1, &p2, 200.0, 8.7, 5.0)
                .with_reorientation_zone(8.0, 0.8f64.to_radians()),
            arc,
        ];
        let turn = segs[0]
            .geometry
            .tangent(1.0)
            .angle_between(segs[1].geometry.tangent(0.0));
        assert!(turn > 0.5 && turn < NEAR_REVERSAL_TURN, "turn {turn} rad");
        let start = ik_seed(&m, &p1);
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        let grid_only = plan_path_with(&m, start, &segs, &opts, f64::INFINITY).unwrap();
        assert!(
            plan == grid_only,
            "a corner into an arc is planned differently"
        );

        // Above it the rule does act (so the comparisons above can fail):
        // the plan differs and is the slower one.
        let (start, segs) = out_and_back(151.0, 200.0, 384.0);
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        let grid_only = plan_path_with(&m, start, &segs, &opts, f64::INFINITY).unwrap();
        assert!(plan != grid_only, "a turn of 151° is not a near reversal");
        assert!(plan.duration > grid_only.duration);
        // And the rule applied to every corner changes the plan of a
        // right-angle corner too: the first comparison is not vacuous.
        let (start, segs) = out_and_back(90.0, 200.0, 384.0);
        let plan = plan_path(&m, start, &segs, &opts).unwrap();
        let everywhere = plan_path_with(&m, start, &segs, &opts, 0.0).unwrap();
        assert!(plan != everywhere, "the rule changes nothing at 90°");
    }

    /// IK a flange pose to joints for test setup (panics on failure).
    fn ik_seed(m: &RobotModel, flange: &Pose) -> [f64; 6] {
        ik::nearest_to_seed(m, flange, &[0.0, 0.3, -0.2, 0.0, 0.6, 0.0])
            .unwrap()
            .expect("test pose must be reachable")
            .joints
    }
}
