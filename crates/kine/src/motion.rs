//! Motion sampling: synchronized joint moves, chains of joint moves with
//! fly-by points, and single straight-line TCP moves, all with trapezoidal
//! speed profiles.
//!
//! The speed model: velocity ramps at a constant planning acceleration to
//! the programmed speed, cruises, and ramps down (triangular when the move
//! is too short to reach cruise). Programmed speeds come from verified
//! speeddata; the planning accelerations are assumptions:
//! // ASSUMPTION: A24 — the TCP planning acceleration (see
//! // [`crate::path::PLANNING_TCP_ACCEL`]) is a working value below the
//! // verified controlled-motion maximum (PS IRB 4600 §1.5.5 p. 51); the
//! // real controller's QuickMove profile is load- and pose-dependent.
//! // ASSUMPTION: A25 — axis accelerations via [`RobotModel::axis_accel`].
//! Both are logged in docs/decisions.md.
//!
//! Chains of joint moves ([`plan_joint_chain`]): a fly-by point between
//! two joint moves is rounded in joint space. What the manual gives
//! (3HAC050917-001 rev AC §3.102): "A fly-by point means that the
//! programmed position is never attained. Instead, the direction of
//! motion is changed before the position is reached" and "A corner path
//! is generated as soon as the edge of the corner zone is reached"
//! (p. 1822); `pzone_tcp` is "the size (the radius) of the TCP zone in
//! mm" (p. 1826).
//! // ASSUMPTION: A-M3-12 — the manual gives the zone's size, not the
//! // corner of a joint move. Here the corner starts where the TCP enters
//! // the `pzone_tcp` sphere around the fly-by point on the move toward
//! // it and ends where the TCP leaves that sphere on the move after it.
//! // In between the axes follow a parabola: constant axis accelerations,
//! // within the axis planning accelerations (A25) times the acceleration
//! // setting, leaving the first move and joining the second with their
//! // own axis speeds. The zone is capped at half of each of the two
//! // moves' TCP chords (the rule of A26 applied to joint moves), and a
//! // corner never takes more than half of a move. A parabola between
//! // two fixed points ties the speed it is entered with to the speed it
//! // is left with, so a corner is passed at one pace: between a fast and
//! // a slow move, at the slow move's. A controller may round the corner
//! // differently and change speed inside it (docs/decisions.md).
//! // ASSUMPTION: A-M3-16 — the least time of a joint move (the time its
//! // speed data asks for, A20, or a time given in the instruction) holds
//! // for each move of a chain, counted from the middle of the corner
//! // before it to the middle of the corner after it. A zone between two
//! // moves paced that way therefore changes the path, not the time. How
//! // a controller paces zoned joint moves is not in the manual pages on
//! // file (docs/decisions.md).
//!
//! Multi-segment paths with fly-by corners and circular arcs live in
//! [`crate::path`]; [`plan_linear`] is the single-segment convenience
//! wrapper kept for callers that move one straight line at a time.

use glam::DVec3;
use station_model::scene::Pose;

use crate::fk;
use crate::model::RobotModel;
use crate::path::{self, PathError, PathOptions, Segment};

/// A normalized trapezoidal profile: `s(t)` rises from 0 to 1 with
/// `|ds/dt| ≤ v` and `|d²s/dt²| ≤ a`. Falls back to a triangular profile
/// when the travel is too short to reach `v`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trapezoid {
    /// Peak normalized speed actually reached (1/s).
    peak: f64,
    /// Normalized acceleration (1/s²).
    accel: f64,
    /// Ramp time (s).
    t_ramp: f64,
    /// Total time (s).
    duration: f64,
}

impl Trapezoid {
    /// Profile for unit travel with normalized speed cap `v` (1/s) and
    /// acceleration `a` (1/s²). `None` for non-finite or non-positive
    /// inputs.
    #[must_use]
    pub fn new(v: f64, a: f64) -> Option<Self> {
        if !v.is_finite() || v <= 0.0 || !a.is_finite() || a <= 0.0 {
            return None;
        }
        // Distance consumed by one full ramp at cap v: v²/(2a). Two ramps
        // must fit in the unit travel, else the profile is triangular.
        if v * v / a >= 1.0 {
            let t_ramp = (1.0 / a).sqrt();
            Some(Self {
                peak: a * t_ramp,
                accel: a,
                t_ramp,
                duration: 2.0 * t_ramp,
            })
        } else {
            let t_ramp = v / a;
            let cruise = (1.0 - v * v / a) / v;
            Some(Self {
                peak: v,
                accel: a,
                t_ramp,
                duration: 2.0 * t_ramp + cruise,
            })
        }
    }

    /// Total time of the profile (s).
    #[must_use]
    pub fn duration(&self) -> f64 {
        self.duration
    }

    /// Normalized position at `t`, clamped to `[0, 1]`.
    #[must_use]
    pub fn sample(&self, t: f64) -> f64 {
        if t <= 0.0 {
            return 0.0;
        }
        if t >= self.duration {
            return 1.0;
        }
        if t < self.t_ramp {
            return 0.5 * self.accel * t * t;
        }
        if t <= self.duration - self.t_ramp {
            let ramp_dist = 0.5 * self.accel * self.t_ramp * self.t_ramp;
            return ramp_dist + self.peak * (t - self.t_ramp);
        }
        let dt = self.duration - t;
        1.0 - 0.5 * self.accel * dt * dt
    }
}

/// A synchronized joint-space move: every axis follows the same normalized
/// trapezoid from `from` to `to`, shaped by the most constrained axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointMove {
    /// Start joint vector (rad).
    pub from: [f64; 6],
    /// End joint vector (rad).
    pub to: [f64; 6],
    /// Move time in seconds (0 for a null move), including any stretch.
    pub duration: f64,
    /// The shared normalized profile.
    profile: Option<Trapezoid>,
    /// Time dilation applied on top of the profile (≥ 1).
    stretch: f64,
}

/// Why a move could not be planned.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum MotionError {
    /// An input was non-finite, or a speed was not positive.
    InvalidInput,
    /// The path leaves the reachable workspace at the given path fraction
    /// (0 start, 1 end).
    Unreachable {
        /// Fraction along the path where the TCP left the workspace.
        fraction: f64,
    },
    /// The path is reachable but has no in-limit solution connected to the
    /// start configuration at the given fraction.
    NoInLimitSolution {
        /// Fraction along the path where continuity broke.
        fraction: f64,
    },
}

impl std::fmt::Display for MotionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidInput => write!(f, "motion inputs must be finite with positive speeds"),
            Self::Unreachable { fraction } => write!(
                f,
                "target leaves the workspace {:.0}% along the path",
                fraction * 100.0
            ),
            Self::NoInLimitSolution { fraction } => write!(
                f,
                "no in-limit configuration {:.0}% along the path",
                fraction * 100.0
            ),
        }
    }
}

impl std::error::Error for MotionError {}

/// The speed and acceleration caps of a synchronized move from `from` to
/// `to`, per unit of the move (1/s and 1/s²): the axis with the largest
/// travel relative to its speed limit (or to its acceleration) sets each.
/// `None` for a move without travel.
fn normalized_caps(
    model: &RobotModel,
    from: &[f64; 6],
    to: &[f64; 6],
    speed_scale: f64,
    accel_scale: f64,
) -> Option<(f64, f64)> {
    let mut v_norm = f64::INFINITY;
    let mut a_norm = f64::INFINITY;
    for (i, (f, t)) in from.iter().zip(to).enumerate() {
        let d = (t - f).abs();
        if d > 1e-12 {
            v_norm = v_norm.min(model.limits[i].max_speed * speed_scale / d);
            a_norm = a_norm.min(model.axis_accel(i) * accel_scale / d);
        }
    }
    v_norm.is_finite().then_some((v_norm, a_norm))
}

impl JointMove {
    /// Plan a synchronized joint move. `speed_scale` is the speed override
    /// in `(0, 1]` (1 = axis speed limits). Acceleration is not scaled by
    /// the override, matching RAPID's split between VelSet and AccSet.
    ///
    /// # Errors
    ///
    /// [`MotionError::InvalidInput`] for non-finite joints or a
    /// non-positive scale.
    pub fn plan(
        model: &RobotModel,
        from: [f64; 6],
        to: [f64; 6],
        speed_scale: f64,
    ) -> Result<Self, MotionError> {
        Self::plan_scaled(model, from, to, speed_scale, 1.0)
    }

    /// [`JointMove::plan`] with the axis accelerations multiplied by
    /// `accel_scale` (1 = the model's values, [`RobotModel::axis_accel`]).
    /// The virtual controller passes the acceleration setting of the
    /// program here (RAPID `AccSet`), the same factor it gives the path
    /// planner as [`crate::path::Segment::accel_scale`]. The axis speed
    /// limits are not changed by it.
    ///
    /// # Errors
    ///
    /// [`MotionError::InvalidInput`] for non-finite joints, a speed scale
    /// outside `(0, 1]`, or an acceleration scale that is not finite and
    /// positive.
    pub fn plan_scaled(
        model: &RobotModel,
        from: [f64; 6],
        to: [f64; 6],
        speed_scale: f64,
        accel_scale: f64,
    ) -> Result<Self, MotionError> {
        if !from.iter().chain(to.iter()).all(|v| v.is_finite())
            || !speed_scale.is_finite()
            || speed_scale <= 0.0
            || speed_scale > 1.0
            || !accel_scale.is_finite()
            || accel_scale <= 0.0
        {
            return Err(MotionError::InvalidInput);
        }
        let Some((v_norm, a_norm)) = normalized_caps(model, &from, &to, speed_scale, accel_scale)
        else {
            // Null move.
            return Ok(Self {
                from,
                to,
                duration: 0.0,
                profile: None,
                stretch: 1.0,
            });
        };
        let profile = Trapezoid::new(v_norm, a_norm).ok_or(MotionError::InvalidInput)?;
        Ok(Self {
            from,
            to,
            duration: profile.duration(),
            profile: Some(profile),
            stretch: 1.0,
        })
    }

    /// Slow the whole move down so it takes at least `duration` seconds
    /// (uniform time dilation; the spatial path is unchanged). Used to cap
    /// the TCP speed of a joint move.
    #[must_use]
    pub fn stretched_to(mut self, duration: f64) -> Self {
        if duration > self.duration && self.duration > 0.0 {
            self.stretch *= duration / self.duration;
            self.duration = duration;
        }
        self
    }

    /// The highest speed the move reaches, in shares of the whole move
    /// per second; `None` for a null move.
    fn top_speed(&self) -> Option<f64> {
        self.profile.map(|p| p.peak / self.stretch)
    }

    /// Joint vector at time `t` (clamped to `[0, duration]`).
    #[must_use]
    pub fn sample(&self, t: f64) -> [f64; 6] {
        let Some(profile) = &self.profile else {
            return self.to;
        };
        let s = profile.sample(t / self.stretch);
        let mut j = self.from;
        for (ji, t) in j.iter_mut().zip(&self.to) {
            *ji += s * (t - *ji);
        }
        j
    }
}

/// One sample of a linear move.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinearSample {
    /// Time from move start (s).
    pub t: f64,
    /// Joint vector (rad).
    pub joints: [f64; 6],
}

/// A sampled linear TCP move.
#[derive(Clone, Debug, PartialEq)]
pub struct LinearPlan {
    /// Samples from start to end inclusive.
    pub samples: Vec<LinearSample>,
    /// Total move time (s), after any time scaling.
    pub duration: f64,
    /// What is left of a whole-move stretch after the local speed caps
    /// (see [`crate::path::PathPlan::time_scale`]); normally 1.
    pub time_scale: f64,
    /// True when the move comes near the wrist singularity (see
    /// [`crate::path::PathPlan::passed_wrist_singularity`]).
    pub passed_wrist_singularity: bool,
    /// Time the axis speed limits add to the move (s); see
    /// [`crate::path::PathPlan::joint_limited_s`].
    pub joint_limited_s: f64,
    /// Stretches held below the programmed TCP speed, and why.
    pub slow_spans: Vec<path::SlowSpan>,
}

/// Plan a straight-line flange move from the configuration `from_joints` to
/// the flange pose `to` (base frame), at TCP speed `v_tcp` (mm/s) and
/// reorientation speed `v_ort` (rad/s), sampled every `dt` seconds, with
/// the default trapezoidal acceleration profile.
///
/// This is the single-segment wrapper over [`crate::path::plan_path`]; see
/// there for the full model (corners, arcs, reorientation limits).
///
/// # Errors
///
/// [`MotionError::InvalidInput`] for bad speeds or non-finite inputs,
/// [`MotionError::Unreachable`] / [`MotionError::NoInLimitSolution`] when
/// the straight line leaves the workspace or the limit envelope.
pub fn plan_linear(
    model: &RobotModel,
    from_joints: [f64; 6],
    to: &Pose,
    v_tcp: f64,
    v_ort: f64,
    dt: f64,
) -> Result<LinearPlan, MotionError> {
    if !from_joints.iter().all(|v| v.is_finite())
        || !to.translation.is_finite()
        || !to.rotation.is_finite()
        || to.rotation.length_squared() < 1e-12
    {
        return Err(MotionError::InvalidInput);
    }
    let from_pose = crate::fk::flange_pose(model, &from_joints);
    let segment = Segment::line(&from_pose, to, v_tcp, v_ort, 0.0);
    let opts = PathOptions::new(model, dt);
    let plan = path::plan_path(model, from_joints, &[segment], &opts).map_err(|e| match e {
        PathError::Invalid | PathError::PointsTooClose { .. } => MotionError::InvalidInput,
        PathError::Unreachable { fraction, .. } => MotionError::Unreachable { fraction },
        PathError::NoInLimitSolution { fraction, .. } => {
            MotionError::NoInLimitSolution { fraction }
        }
    })?;
    Ok(LinearPlan {
        samples: plan.samples,
        duration: plan.duration,
        time_scale: plan.time_scale,
        passed_wrist_singularity: plan.passed_wrist_singularity,
        joint_limited_s: plan.joint_limited_s,
        slow_spans: plan.slow_spans,
    })
}

// ---- Chains of joint moves with fly-by points -----------------------------

/// A zone that comes out smaller than this (mm), after the cap at half of
/// each neighbouring move's TCP chord, is no zone: the point is run as a
/// stop point. The same floor as for the corner zones of
/// [`crate::path::plan_path`].
const MIN_JOINT_ZONE_MM: f64 = 0.05;

/// The edge of a zone is looked for along a joint move in steps of at
/// most this much travel of the axis that moves most (rad).
const ZONE_SCAN_STEP: f64 = 0.008_726_646_259_971_648; // 0.5°

/// One move of a chain of joint moves ([`plan_joint_chain`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointLeg {
    /// Joint vector the move goes to (rad).
    pub to: [f64; 6],
    /// Speed override in `(0, 1]` on the axis speed limits, as in
    /// [`JointMove::plan`].
    pub speed_scale: f64,
    /// Factor on the axis accelerations of this move, as in
    /// [`JointMove::plan_scaled`] (the virtual controller passes the
    /// acceleration setting in force when the move was programmed). The
    /// corner between two moves uses the smaller of their two factors.
    pub accel_scale: f64,
    /// Radius of the TCP zone around the end point (mm): the point is a
    /// fly-by point into the next move. 0, a negative value or NaN makes
    /// it a stop point. The last move of a chain always ends in a stop.
    pub zone_mm: f64,
    /// The least time the move is to take (s), when that is more than the
    /// axis limits need: a time given in the instruction, or the time a
    /// programmed TCP speed asks for. Between two stops the whole move is
    /// slowed evenly to take this long ([`JointMove::stretched_to`]). In
    /// a chain the time counts from the middle of the corner before the
    /// move to the middle of the corner after it; [`plan_joint_chain`]
    /// says how the move is slowed there.
    pub stretch_to: Option<f64>,
}

impl JointLeg {
    /// A move to `to` at the axis limits that ends in a stop.
    #[must_use]
    pub fn new(to: [f64; 6]) -> Self {
        Self {
            to,
            speed_scale: 1.0,
            accel_scale: 1.0,
            zone_mm: 0.0,
            stretch_to: None,
        }
    }
}

/// A planned, sampled chain of joint moves.
#[derive(Clone, Debug, PartialEq)]
pub struct JointChain {
    /// Joint samples, `t` ascending from 0 (the start joints). Each
    /// stretch between two stops is sampled every `sample_dt` from its
    /// own start and ends with a sample at the stop itself.
    pub samples: Vec<LinearSample>,
    /// Per move: the time (s) its end point is reached or, for a fly-by
    /// point, the time of the middle of its corner. Same length as the
    /// leg slice.
    pub seg_end_times: Vec<f64>,
    /// Per move: the robot stops at its end point. True for a stop point,
    /// for the last move, and for a zone that left no corner (see
    /// [`JointChain::zone_used_mm`]).
    pub stop_after: Vec<bool>,
    /// Per move: the zone radius (mm) its end point was rounded with: the
    /// programmed zone, capped at half the TCP chord of the move and of
    /// the move after it. 0 where the robot stops: at a stop point, at
    /// the end of the chain, and where the capped zone is below 0.05 mm
    /// (the TCP hardly moves on one of the two moves). The corner may
    /// start nearer the point than this radius: a corner takes at most
    /// half of a move measured in the joints, so where the TCP is still
    /// inside the zone at the middle of a move, the corner starts (or
    /// ends) there.
    pub zone_used_mm: Vec<f64>,
    /// Total time (s).
    pub duration: f64,
}

/// The corner at a fly-by point between two joint moves: how much of each
/// move it replaces, as a share of that move.
#[derive(Clone, Copy, Debug)]
struct JointCorner {
    /// Share of the move toward the point, measured back from the point;
    /// in `(0, 0.5]`.
    alpha: f64,
    /// Share of the move after the point, measured on from the point; in
    /// `(0, 0.5]`.
    beta: f64,
    /// The zone radius the corner was cut with (mm). Where a share is one
    /// half because the TCP is still inside the zone at the middle of
    /// that move, the corner starts (or ends) nearer the point than this.
    radius: f64,
}

/// Where the TCP is for the joints `joints`, with the TCP at `tcp_offset`
/// in the flange frame (robot base frame, mm).
fn tcp_point(model: &RobotModel, joints: &[f64; 6], tcp_offset: DVec3) -> DVec3 {
    let flange = fk::flange_pose(model, joints);
    flange.translation + flange.rotation * tcp_offset
}

/// How far along the joint move from `via` toward `toward` the TCP is
/// first `radius` away from where it is at `via`, as a share of the move.
/// At most one half: a corner never takes more than half of a move, so
/// the corners at the two ends of one move cannot overlap.
fn zone_edge(
    model: &RobotModel,
    via: &[f64; 6],
    toward: &[f64; 6],
    tcp_offset: DVec3,
    radius: f64,
) -> f64 {
    let centre = tcp_point(model, via, tcp_offset);
    let away = |share: f64| {
        let mut joints = *via;
        for (j, t) in joints.iter_mut().zip(toward) {
            *j += share * (t - *j);
        }
        (tcp_point(model, &joints, tcp_offset) - centre).length()
    };
    let travel = via
        .iter()
        .zip(toward)
        .fold(0.0f64, |m, (a, b)| m.max((b - a).abs()));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let steps = (0.5 * travel / ZONE_SCAN_STEP).ceil().clamp(8.0, 4096.0) as usize;
    let mut inside = 0.0;
    for k in 1..=steps {
        #[allow(clippy::cast_precision_loss)]
        let share = 0.5 * k as f64 / steps as f64;
        if away(share) < radius {
            inside = share;
            continue;
        }
        // The edge lies between the last step inside and this one.
        let mut outside = share;
        for _ in 0..48 {
            let mid = 0.5 * (inside + outside);
            if away(mid) < radius {
                inside = mid;
            } else {
                outside = mid;
            }
        }
        return outside;
    }
    0.5
}

/// The corner at the fly-by point `via` between the moves `before → via`
/// and `via → after`, for a programmed zone of `zone_mm`; `None` when the
/// point is a stop: no zone, or one that is below [`MIN_JOINT_ZONE_MM`]
/// after the cap at half of each move's TCP chord.
fn joint_corner(
    model: &RobotModel,
    before: &[f64; 6],
    via: &[f64; 6],
    after: &[f64; 6],
    tcp_offset: DVec3,
    zone_mm: f64,
) -> Option<JointCorner> {
    if zone_mm.is_nan() || zone_mm <= 0.0 {
        return None;
    }
    let centre = tcp_point(model, via, tcp_offset);
    let chord_in = (centre - tcp_point(model, before, tcp_offset)).length();
    let chord_out = (tcp_point(model, after, tcp_offset) - centre).length();
    let radius = zone_mm.min(0.5 * chord_in).min(0.5 * chord_out);
    if radius < MIN_JOINT_ZONE_MM {
        return None;
    }
    let alpha = zone_edge(model, via, before, tcp_offset, radius);
    let beta = zone_edge(model, via, after, tcp_offset, radius);
    (alpha > 0.0 && beta > 0.0).then_some(JointCorner {
        alpha,
        beta,
        radius,
    })
}

/// The speed along the straight part of a move in a chain, in shares of
/// the move: from the speed it leaves the corner before it with (0 from a
/// stop) to a pace it holds, and from that pace to the speed it enters
/// the corner after it with (0 into a stop). Each change of speed is at
/// one constant acceleration, up or down.
#[derive(Clone, Copy, Debug)]
struct Ramp {
    /// Speed at the start (1/s).
    s0: f64,
    /// Speed at the end (1/s).
    s1: f64,
    /// The speed held in between (1/s).
    pace: f64,
    /// Size of the acceleration (1/s²).
    accel: f64,
    /// Length of the straight part (share of the move).
    len: f64,
    /// Time from `s0` to the pace (s).
    t_in: f64,
    /// Time at the pace (s).
    t_hold: f64,
    /// Time from the pace to `s1` (s).
    t_out: f64,
}

impl Ramp {
    /// From `s0` to `pace`, hold, on to `s1`, over `len` at acceleration
    /// `a`. The caller keeps `pace` in the range the length allows.
    fn with_pace(s0: f64, s1: f64, len: f64, pace: f64, a: f64) -> Self {
        let d_in = (pace * pace - s0 * s0).abs() / (2.0 * a);
        let d_out = (pace * pace - s1 * s1).abs() / (2.0 * a);
        let hold = (len - d_in - d_out).max(0.0);
        Self {
            s0,
            s1,
            pace,
            accel: a,
            len,
            t_in: (pace - s0).abs() / a,
            // A pace of 0 over a distance never arrives (infinite).
            t_hold: if hold > 0.0 { hold / pace } else { 0.0 },
            t_out: (pace - s1).abs() / a,
        }
    }

    /// The fastest profile over `len` from speed `s0` to speed `s1`
    /// within the speed cap `v` and the acceleration `a`. The caller
    /// makes sure `s1` can be reached from `s0` over `len`
    /// ([`corner_rates`]).
    fn fastest(s0: f64, s1: f64, len: f64, v: f64, a: f64) -> Self {
        // Where speeding up from `s0` and braking to `s1` meet without a
        // hold: pace² = (2·a·len + s0² + s1²) / 2.
        let meet_sq = 0.5 * (2.0 * a * len + s0 * s0 + s1 * s1);
        let pace = (v * v).min(meet_sq).max(0.0).sqrt().max(s0).max(s1);
        Self::with_pace(s0, s1, len, pace, a)
    }

    /// The profile that takes `time` seconds: the pace is lowered from
    /// the fastest one until it does. The fastest profile when even that
    /// takes `time` or longer, and the slowest one the length allows
    /// (braking from `s0` at once and speeding up to `s1` at the last
    /// moment) when even that is quicker.
    fn taking(s0: f64, s1: f64, len: f64, v: f64, a: f64, time: f64) -> Self {
        let fastest = Self::fastest(s0, s1, len, v, a);
        if fastest.duration() >= time {
            return fastest;
        }
        // The duration falls as the pace rises, over the whole range from
        // the slowest pace (braking and speeding up fill the length) to
        // the fastest.
        let mut slow = (0.5 * (s0 * s0 + s1 * s1) - a * len).max(0.0).sqrt();
        if Self::with_pace(s0, s1, len, slow, a).duration() <= time {
            return Self::with_pace(s0, s1, len, slow, a);
        }
        let mut fast = fastest.pace;
        for _ in 0..64 {
            let mid = 0.5 * (slow + fast);
            if Self::with_pace(s0, s1, len, mid, a).duration() > time {
                slow = mid;
            } else {
                fast = mid;
            }
        }
        // `slow` takes the time or a hair more, never less; a pace of 0
        // (a time beyond what 64 halvings resolve) would never arrive.
        Self::with_pace(s0, s1, len, if slow > 0.0 { slow } else { fast }, a)
    }

    fn duration(&self) -> f64 {
        self.t_in + self.t_hold + self.t_out
    }

    /// Share of the move covered `t` seconds after the start of the
    /// straight part, clamped to `[0, len]`.
    fn dist(&self, t: f64) -> f64 {
        if t <= 0.0 {
            return 0.0;
        }
        let left = self.duration() - t;
        if left <= 0.0 {
            return self.len;
        }
        if t < self.t_in {
            let a = if self.pace < self.s0 {
                -self.accel
            } else {
                self.accel
            };
            return self.s0 * t + 0.5 * a * t * t;
        }
        if left > self.t_out {
            let d_in = (self.pace * self.pace - self.s0 * self.s0).abs() / (2.0 * self.accel);
            return d_in + self.pace * (t - self.t_in);
        }
        // The last change of speed is counted back from the end, so the
        // end is met exactly: `left` seconds before it the speed is
        // `s1 + a·left`.
        let a = if self.pace < self.s1 {
            -self.accel
        } else {
            self.accel
        };
        self.len - (self.s1 * left + 0.5 * a * left * left)
    }
}

/// Where the straight part of move `i` of a run starts and how long it
/// is, in shares of the move: what the corners at its two ends leave.
/// `corners[i]` is the corner at the end of move `i`.
fn straight_part(corners: &[JointCorner], i: usize) -> (f64, f64) {
    let start = match i.checked_sub(1).and_then(|k| corners.get(k)) {
        Some(c) => c.beta,
        None => 0.0,
    };
    let end = match corners.get(i) {
        Some(c) => 1.0 - c.alpha,
        None => 1.0,
    };
    (start, (end - start).max(0.0))
}

/// How fast each corner of a run is passed: its rate in 1/s (the corner
/// takes `1 / rate` seconds; the move before it is left at `2·alpha·rate`
/// and the move after it joined at `2·beta·rate`, in shares of each move
/// per second). Starts from `rate_caps` and lowers a rate where the move
/// before the corner cannot speed up to it in time, or the move after it
/// cannot brake from it in time. `caps[i]` are the speed and acceleration
/// caps of move `i`; there is one more move than corners.
fn corner_rates(caps: &[(f64, f64)], corners: &[JointCorner], rate_caps: &[f64]) -> Vec<f64> {
    let mut rates = rate_caps.to_vec();
    // Forward: from the stop at the start, each move speeds up over its
    // straight part from the speed the corner before it leaves it with.
    let mut speed_in = 0.0f64;
    for (i, corner) in corners.iter().enumerate() {
        let accel = caps[i].1;
        let (_, len) = straight_part(corners, i);
        let reach = (speed_in * speed_in + 2.0 * accel * len).sqrt();
        rates[i] = rates[i].min(reach / (2.0 * corner.alpha));
        speed_in = 2.0 * corner.beta * rates[i];
    }
    // Backward: toward the stop at the end, each move brakes over its
    // straight part to the speed the corner after it takes it with.
    let mut speed_out = 0.0f64;
    for (i, corner) in corners.iter().enumerate().rev() {
        let accel = caps[i + 1].1;
        let (_, len) = straight_part(corners, i + 1);
        let reach = (speed_out * speed_out + 2.0 * accel * len).sqrt();
        rates[i] = rates[i].min(reach / (2.0 * corner.beta));
        speed_out = 2.0 * corner.alpha * rates[i];
    }
    rates
}

/// The speeds move `i` of a run has where its straight part starts and
/// ends (shares of the move per second): what the corners at its two ends
/// leave it and take it with, 0 at a stop.
fn end_speeds(corners: &[JointCorner], rates: &[f64], i: usize) -> (f64, f64) {
    let start = match i.checked_sub(1) {
        Some(k) => 2.0 * corners[k].beta * rates[k],
        None => 0.0,
    };
    let end = match corners.get(i) {
        Some(c) => 2.0 * c.alpha * rates[i],
        None => 0.0,
    };
    (start, end)
}

/// The time move `i` of a run spends in its halves of the corners at its
/// two ends (s).
fn corner_halves(rates: &[f64], i: usize) -> f64 {
    let before = match i.checked_sub(1).and_then(|k| rates.get(k)) {
        Some(rate) => 0.5 / rate,
        None => 0.0,
    };
    let after = match rates.get(i) {
        Some(rate) => 0.5 / rate,
        None => 0.0,
    };
    before + after
}

/// Two or more joint moves with fly-by points between them, from a stop
/// to a stop.
///
/// The corner at point `V` between the moves `P → V` and `V → N`, with
/// shares `alpha` and `beta`, is the parabola
/// `q(w) = V − alpha·(1 − w)²·(V − P) + beta·w²·(N − V)` for `w` from 0
/// to 1, passed at a constant rate `dw/dt`: every axis then has a
/// constant acceleration, `2·rate²·(beta·(N − V) − alpha·(V − P))`, and
/// the corner meets both moves with their own axis speeds.
#[derive(Clone, Debug)]
struct BlendedRun {
    /// `points[i]` to `points[i + 1]` is move `i`.
    points: Vec<[f64; 6]>,
    /// `corners[i]` is the corner at `points[i + 1]`.
    corners: Vec<JointCorner>,
    rates: Vec<f64>,
    ramps: Vec<Ramp>,
    /// Start time of each piece in order: the straight part of move 0,
    /// corner 0, the straight part of move 1, …
    starts: Vec<f64>,
    duration: f64,
}

impl BlendedRun {
    /// Plan the run. `caps[i]` are the caps of move `i` and `legs[i]` its
    /// settings; `points` has one entry more than both, `corners` one
    /// less.
    ///
    /// The run is planned at the axis limits first. A move that is to
    /// take longer than it does then ([`JointLeg::stretch_to`]) is slowed
    /// in two steps: the corners at its ends are passed more slowly, and
    /// its straight part holds the pace that makes the move take its
    /// time.
    fn plan(
        model: &RobotModel,
        points: &[[f64; 6]],
        legs: &[JointLeg],
        caps: &[(f64, f64)],
        corners: &[JointCorner],
    ) -> Result<Self, MotionError> {
        let moves = caps.len();
        // A corner is passed no faster than the speed limits of its two
        // moves and the axis accelerations allow. Its acceleration is
        // constant: 2·rate²·(beta·(N − V) − alpha·(V − P)) per axis.
        let rate_caps: Vec<f64> = corners
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut cap = (caps[i].0 / (2.0 * c.alpha)).min(caps[i + 1].0 / (2.0 * c.beta));
                let scale = legs[i].accel_scale.min(legs[i + 1].accel_scale);
                for axis in 0..6 {
                    let d_in = points[i + 1][axis] - points[i][axis];
                    let d_out = points[i + 2][axis] - points[i + 1][axis];
                    let bend = 2.0 * (c.beta * d_out - c.alpha * d_in).abs();
                    if bend > 0.0 {
                        cap = cap.min((model.axis_accel(axis) * scale / bend).sqrt());
                    }
                }
                cap
            })
            .collect();
        let fastest = |rates: &[f64], i: usize| {
            let (s0, s1) = end_speeds(corners, rates, i);
            let (_, len) = straight_part(corners, i);
            Ramp::fastest(s0, s1, len, caps[i].0, caps[i].1)
        };
        let mut rates = corner_rates(caps, corners, &rate_caps);
        let mut ramps: Vec<Ramp> = (0..moves).map(|i| fastest(&rates, i)).collect();
        // What each move takes at the axis limits, and what it is to take.
        let natural: Vec<f64> = (0..moves)
            .map(|i| corner_halves(&rates, i) + ramps[i].duration())
            .collect();
        let wanted: Vec<f64> = legs
            .iter()
            .zip(&natural)
            .map(|(leg, t)| leg.stretch_to.map_or(*t, |s| s.max(*t)))
            .collect();
        if wanted.iter().zip(&natural).any(|(w, t)| w > t) {
            // How much slower than at the axis limits the corners at the
            // start and at the end of each move have to be passed for
            // that move's sake.
            // - A move that is not slowed asks for nothing (1).
            // - A slowed move asks each corner down to its own mean pace
            //   (one move per `wanted` seconds), and for nothing where
            //   the corner is slower than that already. With both ends
            //   no faster than its mean pace, the straight part can
            //   always make the move take its time.
            // - A slowed move that at the axis limits passes a corner
            //   faster than its mean pace then (it does not brake for
            //   it) keeps that shape: both corners are slowed by the
            //   move's own factor, as if the whole move ran in slow
            //   motion, which its straight part can always follow.
            let asks: Vec<(f64, f64)> = (0..moves)
                .map(|i| {
                    if wanted[i] <= natural[i] {
                        return (1.0, 1.0);
                    }
                    let (s0, s1) = end_speeds(corners, &rates, i);
                    if s0 * natural[i] >= 1.0 || s1 * natural[i] >= 1.0 {
                        let factor = wanted[i] / natural[i];
                        (factor, factor)
                    } else {
                        ((s0 * wanted[i]).max(1.0), (s1 * wanted[i]).max(1.0))
                    }
                })
                .collect();
            // A corner follows the move that asks for more.
            let slowed: Vec<f64> = rates
                .iter()
                .enumerate()
                .map(|(k, rate)| rate / asks[k].1.max(asks[k + 1].0))
                .collect();
            rates = corner_rates(caps, corners, &slowed);
            for i in 0..moves {
                if wanted[i] <= natural[i] {
                    ramps[i] = fastest(&rates, i);
                    continue;
                }
                // A slowed move speeds up and brakes at the axis
                // accelerations and holds one pace in between. It never
                // runs faster than it gets as a single move between two
                // stops, or than its plan at the axis limits slowed by
                // its factor, whichever is faster.
                let leg = &legs[i];
                let single = JointMove::plan_scaled(
                    model,
                    points[i],
                    points[i + 1],
                    leg.speed_scale,
                    leg.accel_scale,
                )?;
                let single = match leg.stretch_to {
                    Some(t) => single.stretched_to(t),
                    None => single,
                };
                let slow_motion = ramps[i].pace * natural[i] / wanted[i];
                let top = single
                    .top_speed()
                    .map_or(slow_motion, |s| s.max(slow_motion));
                let (s0, s1) = end_speeds(corners, &rates, i);
                let (_, len) = straight_part(corners, i);
                let time = wanted[i] - corner_halves(&rates, i);
                ramps[i] = Ramp::taking(s0, s1, len, top, caps[i].1, time);
            }
        }
        let mut starts = Vec::with_capacity(2 * moves);
        let mut t = 0.0;
        for (i, ramp) in ramps.iter().enumerate() {
            starts.push(t);
            t += ramp.duration();
            if let Some(rate) = rates.get(i) {
                starts.push(t);
                t += 1.0 / rate;
            }
        }
        Ok(Self {
            points: points.to_vec(),
            corners: corners.to_vec(),
            rates,
            ramps,
            starts,
            duration: t,
        })
    }

    /// Per move: the time its end point is reached, or the middle of the
    /// corner at its fly-by point.
    fn end_times(&self) -> Vec<f64> {
        (0..self.ramps.len())
            .map(|i| match self.rates.get(i) {
                Some(rate) => self.starts[2 * i + 1] + 0.5 / rate,
                None => self.duration,
            })
            .collect()
    }

    /// Joint vector at time `t` from the start of the run (clamped to
    /// the run).
    fn sample(&self, t: f64) -> [f64; 6] {
        let last = self.points.len() - 1;
        if t >= self.duration {
            return self.points[last];
        }
        let piece = self
            .starts
            .partition_point(|start| *start <= t)
            .saturating_sub(1);
        let tau = (t - self.starts[piece]).max(0.0);
        let i = piece / 2;
        let mut joints = [0.0; 6];
        if piece % 2 == 0 {
            // The straight part of move i.
            let (start, _) = straight_part(&self.corners, i);
            let share = start + self.ramps[i].dist(tau);
            for (axis, j) in joints.iter_mut().enumerate() {
                let from = self.points[i][axis];
                *j = from + share * (self.points[i + 1][axis] - from);
            }
        } else {
            // The corner at the end of move i.
            let c = &self.corners[i];
            let w = (self.rates[i] * tau).clamp(0.0, 1.0);
            let before = c.alpha * (1.0 - w) * (1.0 - w);
            let after = c.beta * w * w;
            for (axis, j) in joints.iter_mut().enumerate() {
                let via = self.points[i + 1][axis];
                *j = via - before * (via - self.points[i][axis])
                    + after * (self.points[i + 2][axis] - via);
            }
        }
        joints
    }
}

/// One stretch of a chain between two stops.
enum Run {
    /// One move between two stops: the plain synchronized move.
    Single(JointMove),
    /// Moves with fly-by points between them.
    Blended(BlendedRun),
}

impl Run {
    fn duration(&self) -> f64 {
        match self {
            Self::Single(mv) => mv.duration,
            Self::Blended(run) => run.duration,
        }
    }

    fn sample(&self, t: f64) -> [f64; 6] {
        match self {
            Self::Single(mv) => mv.sample(t),
            Self::Blended(run) => run.sample(t),
        }
    }

    fn end_times(&self) -> Vec<f64> {
        match self {
            Self::Single(mv) => vec![mv.duration],
            Self::Blended(run) => run.end_times(),
        }
    }
}

/// Plan and sample a chain of joint moves that starts at `from`: each leg
/// is a synchronized joint move to its `to`, and a leg with a zone ends
/// in a fly-by point that is rounded into the next leg.
///
/// The corner at a fly-by point (the model is OpenStation's, A-M3-12 in
/// the module comment):
/// - it starts where the TCP, on the move toward the point, comes within
///   the zone radius of the point's TCP position, and ends where the TCP
///   is that far away again on the move after it. `tcp_offset` is the TCP
///   in the flange frame (mm), the translation of the tool frame;
/// - the radius is the leg's `zone_mm`, capped at half the TCP chord of
///   each of the two moves; a corner never takes more than half of a
///   move, measured in the joints;
/// - in between the axes follow a parabola at constant axis
///   accelerations, within [`RobotModel::axis_accel`] times the smaller
///   `accel_scale` of the two moves, and meet both moves with their own
///   axis speeds. A corner is passed more slowly where that needs it, and
///   the moves brake into it and speed up out of it on their straight
///   parts, each within its own speed and acceleration caps.
///
/// A leg whose zone leaves no corner ends in a stop ([`JointChain`] says
/// which). A leg between two stops is exactly the move
/// [`JointMove::plan_scaled`] plans, stretched to its `stretch_to`, and is
/// sampled the same way, so a chain of stop points gives what the single
/// moves give one after the other.
///
/// How long the legs between fly-by points take (a leg's time counts from
/// the middle of the corner before it to the middle of the corner after
/// it):
/// - at the axis limits, when no leg asks for more: each leg runs as fast
///   as its axes allow and brakes into a corner only as far as the corner
///   needs;
/// - a leg with a `stretch_to` longer than that takes the time given: the
///   corners at its ends are passed no faster than the leg's own mean
///   pace, and its straight part holds the pace that makes up the time.
///   A corner is passed at one pace, so of two legs that ask for
///   different paces the slower one sets it. The other leg makes up for
///   its slow half of the corner on its straight part, as far as it can
///   without running faster than it does as a single move between two
///   stops; beyond that it takes longer than its time.
///
/// So a zone between two moves that are paced alike (by `stretch_to`)
/// changes the path, not the time: each move takes its time with a stop
/// point at its end and with a fly-by point. Where the axes are the
/// limit, a zone usually saves the braking and the speeding up. It can
/// also cost time: a corner whose two halves differ much in joint travel
/// is slow for the smaller half, and a corner into a much slower move is
/// passed at that move's pace.
///
/// # Errors
///
/// [`MotionError::InvalidInput`] for non-finite joints or TCP offset, a
/// `speed_scale` outside `(0, 1]`, an `accel_scale` that is not finite
/// and positive, a `stretch_to` that is not finite, or a `sample_dt` that
/// is not finite and positive.
pub fn plan_joint_chain(
    model: &RobotModel,
    from: &[f64; 6],
    legs: &[JointLeg],
    tcp_offset: DVec3,
    sample_dt: f64,
) -> Result<JointChain, MotionError> {
    let finite = |joints: &[f64; 6]| joints.iter().all(|v| v.is_finite());
    let leg_ok = |leg: &JointLeg| {
        finite(&leg.to)
            && leg.speed_scale.is_finite()
            && leg.speed_scale > 0.0
            && leg.speed_scale <= 1.0
            && leg.accel_scale.is_finite()
            && leg.accel_scale > 0.0
            && leg.stretch_to.is_none_or(f64::is_finite)
    };
    if !finite(from)
        || !tcp_offset.is_finite()
        || !sample_dt.is_finite()
        || sample_dt <= 0.0
        || !legs.iter().all(leg_ok)
    {
        return Err(MotionError::InvalidInput);
    }
    let n = legs.len();
    // points[k] to points[k + 1] is leg k.
    let mut points = Vec::with_capacity(n + 1);
    points.push(*from);
    points.extend(legs.iter().map(|leg| leg.to));
    // The caps of each leg; `None` for one without travel, which cannot
    // be blended into (its end points are stops).
    let mut caps = Vec::with_capacity(n);
    for (k, leg) in legs.iter().enumerate() {
        let leg_caps = normalized_caps(
            model,
            &points[k],
            &points[k + 1],
            leg.speed_scale,
            leg.accel_scale,
        );
        if let Some((v, a)) = leg_caps
            && !(v.is_finite() && v > 0.0 && a.is_finite() && a > 0.0)
        {
            // A model whose axis cannot move (as for one move alone).
            return Err(MotionError::InvalidInput);
        }
        caps.push(leg_caps);
    }
    // corners[k]: the corner at the end of leg k, if it is a fly-by point.
    let corners: Vec<Option<JointCorner>> = (0..n)
        .map(|k| {
            if k + 1 >= n || caps[k].is_none() || caps[k + 1].is_none() {
                return None;
            }
            joint_corner(
                model,
                &points[k],
                &points[k + 1],
                &points[k + 2],
                tcp_offset,
                legs[k].zone_mm,
            )
        })
        .collect();

    let mut samples = vec![LinearSample {
        t: 0.0,
        joints: *from,
    }];
    let mut seg_end_times = Vec::with_capacity(n);
    let mut clock = 0.0;
    let mut first = 0;
    while first < n {
        // Legs first..=last run without a stop between them.
        let mut last = first;
        while corners[last].is_some() {
            last += 1;
        }
        let run = if first == last {
            let leg = &legs[first];
            let mv = JointMove::plan_scaled(
                model,
                points[first],
                points[first + 1],
                leg.speed_scale,
                leg.accel_scale,
            )?;
            Run::Single(match leg.stretch_to {
                Some(t) => mv.stretched_to(t),
                None => mv,
            })
        } else {
            let run_caps: Option<Vec<(f64, f64)>> = caps[first..=last].iter().copied().collect();
            let run_corners: Option<Vec<JointCorner>> =
                corners[first..last].iter().copied().collect();
            let (Some(run_caps), Some(run_corners)) = (run_caps, run_corners) else {
                // Not reached: a corner exists only between two legs
                // with travel.
                return Err(MotionError::InvalidInput);
            };
            Run::Blended(BlendedRun::plan(
                model,
                &points[first..=last + 1],
                &legs[first..=last],
                &run_caps,
                &run_corners,
            )?)
        };
        let duration = run.duration();
        if duration > 0.0 {
            let steps = (duration / sample_dt).ceil().max(1.0);
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let steps_n = steps as usize;
            for k in 1..=steps_n {
                #[allow(clippy::cast_precision_loss)]
                let t_local = (k as f64 * sample_dt).min(duration);
                samples.push(LinearSample {
                    t: clock + t_local,
                    joints: run.sample(t_local),
                });
            }
        }
        seg_end_times.extend(run.end_times().into_iter().map(|t| clock + t));
        clock += duration;
        first = last + 1;
    }
    Ok(JointChain {
        samples,
        seg_end_times,
        stop_after: corners.iter().map(Option::is_none).collect(),
        zone_used_mm: corners
            .iter()
            .map(|c| c.map_or(0.0, |c| c.radius))
            .collect(),
        duration: clock,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::fk::flange_pose;
    use crate::model::RobotModel;
    use glam::DVec3;

    #[test]
    fn trapezoid_reaches_one_and_respects_caps() {
        let p = Trapezoid::new(2.0, 8.0).unwrap();
        // Cruise reached: ramp 0.25 s, ramp distance 0.25, cruise 0.5 over
        // 0.25 s → duration 0.75 s.
        assert!((p.duration() - 0.75).abs() < 1e-12, "{}", p.duration());
        assert!((p.sample(p.duration()) - 1.0).abs() < 1e-12);
        assert!(p.sample(0.0).abs() < 1e-12);
        // Midpoint of a symmetric profile is half the travel.
        assert!((p.sample(0.375) - 0.5).abs() < 1e-9);
        // Numerical speed cap check.
        let mut prev = 0.0;
        let mut t = 0.0;
        while t < p.duration() {
            let s = p.sample(t);
            assert!((s - prev) / 1e-4 <= 2.0 + 1e-6);
            prev = s;
            t += 1e-4;
        }
        // Too short to cruise → triangular.
        let tri = Trapezoid::new(10.0, 4.0).unwrap();
        assert!((tri.duration() - 1.0).abs() < 1e-12); // 2·√(1/4)
        assert!((tri.sample(0.5) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn joint_move_duration_set_by_slowest_axis_plus_ramps() {
        let m = RobotModel::irb4600_40_255();
        let d = f64::to_radians;
        // Axis 1 travels 175° at 175°/s with a 0.25 s ramp to speed
        // (A25): trapezoid time = d/v + v/a = 1 s + 0.25 s.
        let mv =
            JointMove::plan(&m, [0.0; 6], [d(175.0), 0.0, 0.0, 0.0, 0.0, d(180.0)], 1.0).unwrap();
        assert!((mv.duration - 1.25).abs() < 1e-9, "{}", mv.duration);
        // Symmetric profile: halfway in time = halfway in travel.
        let mid = mv.sample(mv.duration / 2.0);
        assert!((mid[0] - d(87.5)).abs() < 1e-9);
        assert!((mid[5] - d(90.0)).abs() < 1e-9);
        // Start and end are exact.
        assert!((mv.sample(0.0)[0]).abs() < 1e-12);
        assert!((mv.sample(mv.duration)[0] - d(175.0)).abs() < 1e-12);
        // Half speed override: cruise takes twice as long, the ramp
        // halves (same acceleration to half the speed): 2 s + 0.125 s.
        let mv2 = JointMove::plan(&m, [0.0; 6], [d(175.0), 0.0, 0.0, 0.0, 0.0, 0.0], 0.5).unwrap();
        assert!((mv2.duration - 2.125).abs() < 1e-9, "{}", mv2.duration);
    }

    #[test]
    fn joint_move_acceleration_scale_lengthens_the_ramps_only() {
        let m = RobotModel::irb4600_40_255();
        let d = f64::to_radians;
        let to = [d(175.0), 0.0, 0.0, 0.0, 0.0, 0.0];
        // Axis 1, 175° at 175°/s: 1 s of travel at speed plus one ramp
        // time, 0.25 s at the model's acceleration (A25).
        let full = JointMove::plan_scaled(&m, [0.0; 6], to, 1.0, 1.0).unwrap();
        assert_eq!(full, JointMove::plan(&m, [0.0; 6], to, 1.0).unwrap());
        assert!((full.duration - 1.25).abs() < 1e-9, "{}", full.duration);
        // Half the acceleration: the ramp time doubles, the speed stays.
        let half = JointMove::plan_scaled(&m, [0.0; 6], to, 1.0, 0.5).unwrap();
        assert!((half.duration - 1.5).abs() < 1e-9, "{}", half.duration);
        // The axis speed limit is reached in both cases: read the speed
        // at the middle of the move.
        let speed_at = |mv: &JointMove, t: f64| {
            let h = 1e-4;
            (mv.sample(t + h)[0] - mv.sample(t - h)[0]) / (2.0 * h)
        };
        for mv in [full, half] {
            let speed = speed_at(&mv, mv.duration / 2.0);
            assert!((speed - d(175.0)).abs() < 1e-6, "{speed}");
            assert!((mv.sample(mv.duration)[0] - d(175.0)).abs() < 1e-12);
        }
        // A fifth, 140°/s²: the ramps alone would need 218.75°, so the
        // move never reaches the speed limit. It accelerates over half
        // the way and brakes over the other: 2·sqrt(175/140) s.
        let fifth = JointMove::plan_scaled(&m, [0.0; 6], to, 1.0, 0.2).unwrap();
        let expect = 2.0 * (175.0f64 / 140.0).sqrt();
        assert!((fifth.duration - expect).abs() < 1e-9, "{}", fifth.duration);
        let quarter = speed_at(&fifth, fifth.duration / 4.0);
        assert!(
            (quarter - d(140.0) * fifth.duration / 4.0).abs() < 1e-6,
            "{quarter}"
        );
        assert!((fifth.sample(fifth.duration)[0] - d(175.0)).abs() < 1e-12);
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                JointMove::plan_scaled(&m, [0.0; 6], to, 1.0, bad),
                Err(MotionError::InvalidInput),
                "scale {bad}"
            );
        }
    }

    #[test]
    fn joint_move_stretch_slows_uniformly() {
        let m = RobotModel::irb4600_40_255();
        let d = f64::to_radians;
        let mv = JointMove::plan(&m, [0.0; 6], [d(90.0), 0.0, 0.0, 0.0, 0.0, 0.0], 1.0).unwrap();
        let slow = mv.stretched_to(mv.duration * 2.0);
        assert!((slow.duration - mv.duration * 2.0).abs() < 1e-12);
        let a = mv.sample(mv.duration * 0.3);
        let b = slow.sample(slow.duration * 0.3);
        assert!((a[0] - b[0]).abs() < 1e-9, "same shape in scaled time");
    }

    #[test]
    fn linear_move_stays_on_the_line() {
        let m = RobotModel::irb4600_40_255();
        let d = f64::to_radians;
        let start = [d(0.0), d(20.0), d(-30.0), d(10.0), d(40.0), d(0.0)];
        let from = flange_pose(&m, &start);
        let to = Pose {
            translation: from.translation + DVec3::new(-150.0, 200.0, -100.0),
            rotation: from.rotation,
        };
        let plan = plan_linear(&m, start, &to, 200.0, d(180.0), 0.01).unwrap();
        assert!(plan.samples.len() >= 2);
        let first = plan.samples.first().unwrap();
        let last = plan.samples.last().unwrap();
        for (a, b) in first.joints.iter().zip(start.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
        let end_pose = flange_pose(&m, &last.joints);
        assert!((end_pose.translation - to.translation).length() < 0.01);
        // Every sample's TCP lies on the segment (distance to line < 10 µm
        // of geometry; sampling interpolation adds a little).
        let dir = (to.translation - from.translation).normalize();
        for s in &plan.samples {
            let p = flange_pose(&m, &s.joints).translation;
            let along = (p - from.translation).dot(dir);
            let off = (p - from.translation - along * dir).length();
            assert!(off < 0.02, "off-line by {off} mm");
        }
        // Trapezoid timing: dist/v plus one ramp (v/a), for v = 200 mm/s
        // and the default planning acceleration.
        assert!((plan.time_scale - 1.0).abs() < 1e-9);
        let dist = (to.translation - from.translation).length();
        let expect = dist / 200.0 + 200.0 / crate::path::PLANNING_TCP_ACCEL;
        assert!(
            (plan.duration - expect).abs() < 0.02,
            "duration {} vs {expect}",
            plan.duration
        );
        // And it is strictly slower than the old constant-speed model.
        assert!(plan.duration > dist / 200.0);
    }

    #[test]
    fn linear_move_joints_stay_within_speed_limits() {
        // With the acceleration model a short dash never even reaches a
        // joint-limiting speed; whatever the plan does, every axis must
        // stay inside its limit. (The axis-speed caps themselves are
        // exercised in `path::tests::joint_speed_limit_stretches_time`.)
        let m = RobotModel::irb4600_40_255();
        let d = f64::to_radians;
        let start = [0.0, d(20.0), d(-30.0), 0.0, d(40.0), 0.0];
        let from = flange_pose(&m, &start);
        let to = Pose {
            translation: from.translation + DVec3::new(0.0, 300.0, 0.0),
            rotation: from.rotation,
        };
        let plan = plan_linear(&m, start, &to, 7000.0, d(720.0), 0.004).unwrap();
        for pair in plan.samples.windows(2) {
            let step_dt = pair[1].t - pair[0].t;
            if step_dt <= 1e-9 {
                continue;
            }
            for ((new, old), lim) in pair[1].joints.iter().zip(&pair[0].joints).zip(&m.limits) {
                let speed = (new - old).abs() / step_dt;
                assert!(speed <= lim.max_speed * (1.0 + 1e-6));
            }
        }
    }

    #[test]
    fn linear_move_out_of_reach_fails_with_fraction() {
        let m = RobotModel::irb4600_40_255();
        let d = f64::to_radians;
        let start = [0.0, d(20.0), d(-30.0), 0.0, d(40.0), 0.0];
        let to = Pose {
            translation: DVec3::new(4000.0, 0.0, 1000.0),
            rotation: flange_pose(&m, &start).rotation,
        };
        match plan_linear(&m, start, &to, 500.0, d(180.0), 0.01) {
            Err(MotionError::Unreachable { fraction })
            | Err(MotionError::NoInLimitSolution { fraction }) => {
                assert!(fraction > 0.0 && fraction <= 1.0, "fraction {fraction}");
            }
            other => panic!("expected a located motion error, got {other:?}"),
        }
    }

    #[test]
    fn null_move_is_a_single_sample() {
        let m = RobotModel::irb4600_40_255();
        let start = [0.1, 0.2, -0.3, 0.4, 0.5, 0.6];
        let to = flange_pose(&m, &start);
        let plan = plan_linear(&m, start, &to, 100.0, 1.0, 0.01).unwrap();
        assert_eq!(plan.samples.len(), 1);
        assert!(plan.duration.abs() < 1e-12);
    }

    #[test]
    fn pure_reorientation_takes_time_from_v_ori() {
        let m = RobotModel::irb4600_40_255();
        let d = f64::to_radians;
        let start = [0.0, d(20.0), d(-30.0), 0.0, d(40.0), 0.0];
        let from = flange_pose(&m, &start);
        // Same point, flange spun 60° about its own axis 6 line.
        let to = Pose {
            translation: from.translation,
            rotation: from.rotation * glam::DQuat::from_rotation_z(d(60.0)),
        };
        let plan = plan_linear(&m, start, &to, 1000.0, d(30.0), 0.01).unwrap();
        // 60° at 30°/s is 2 s of cruise plus ramps — well over 1.9 s.
        assert!(plan.duration > 1.9, "duration {}", plan.duration);
        let end = flange_pose(&m, &plan.samples.last().unwrap().joints);
        assert!((end.translation - from.translation).length() < 0.05);
        assert!(end.rotation.angle_between(to.rotation) < d(0.1));
    }

    #[test]
    fn linear_plan_reports_what_held_it_back() {
        let m = RobotModel::irb4600_40_255();
        let d = f64::to_radians;
        let start = [0.0, d(20.0), d(-30.0), d(10.0), d(40.0), 0.0];
        let from = flange_pose(&m, &start);
        // A plain move at a speed it can hold: nothing to report.
        let to = Pose {
            translation: from.translation + DVec3::new(0.0, 200.0, 0.0),
            rotation: from.rotation,
        };
        let plan = plan_linear(&m, start, &to, 200.0, d(180.0), 0.01).unwrap();
        assert!(plan.slow_spans.is_empty(), "{:?}", plan.slow_spans);
        assert!(plan.joint_limited_s == 0.0);
        // 50 mm with a 60° turn at 30°/s: the reorientation speed holds
        // the whole move at 50 mm / 2 s.
        let to = Pose {
            translation: from.translation + DVec3::new(0.0, 50.0, 0.0),
            rotation: from.rotation * glam::DQuat::from_rotation_z(d(60.0)),
        };
        let plan = plan_linear(&m, start, &to, 1000.0, d(30.0), 0.01).unwrap();
        assert_eq!(plan.slow_spans.len(), 1, "{:?}", plan.slow_spans);
        assert_eq!(plan.slow_spans[0].limit, path::SpeedLimit::Reorientation);
        assert!((plan.slow_spans[0].lowest - 25.0).abs() < 1e-6);
        assert!(plan.duration > 2.0);
    }

    #[test]
    fn invalid_inputs_rejected() {
        let m = RobotModel::irb4600_40_255();
        assert_eq!(
            JointMove::plan(&m, [0.0; 6], [f64::NAN; 6], 1.0),
            Err(MotionError::InvalidInput)
        );
        assert_eq!(
            JointMove::plan(&m, [0.0; 6], [0.0; 6], 0.0),
            Err(MotionError::InvalidInput)
        );
        let to = Pose::IDENTITY;
        assert!(matches!(
            plan_linear(&m, [0.0; 6], &to, -5.0, 1.0, 0.01),
            Err(MotionError::InvalidInput)
        ));
    }

    // ---- Chains of joint moves with fly-by points ------------------------

    /// The TCP in the flange frame used by the chain tests (mm).
    const TOOL: DVec3 = DVec3::new(0.0, 0.0, 200.0);

    // Four postures inside the working range of the IRB 4600-40/2.55,
    // some hundred millimetres of TCP travel apart.
    const A: [f64; 6] = [0.0, 0.2, -0.3, 0.0, 0.6, 0.0];
    const B: [f64; 6] = [0.6, 0.5, -0.6, 0.4, 0.9, 0.3];
    const C: [f64; 6] = [0.2, 0.9, -0.2, -0.3, 0.4, 1.0];
    const D: [f64; 6] = [-0.4, 0.4, -0.5, 0.5, 0.8, 0.2];

    fn tcp_of(m: &RobotModel, joints: &[f64; 6]) -> DVec3 {
        let flange = flange_pose(m, joints);
        flange.translation + flange.rotation * TOOL
    }

    /// A leg to `to` with a zone of `zone` mm, at the axis limits.
    fn zoned(to: [f64; 6], zone: f64) -> JointLeg {
        JointLeg {
            zone_mm: zone,
            ..JointLeg::new(to)
        }
    }

    /// How far `q` lies from the straight joint-space line through `a`
    /// and `b` (rad).
    fn off_line(q: &[f64; 6], a: &[f64; 6], b: &[f64; 6]) -> f64 {
        let mut along = 0.0;
        let mut len_sq = 0.0;
        for i in 0..6 {
            along += (q[i] - a[i]) * (b[i] - a[i]);
            len_sq += (b[i] - a[i]) * (b[i] - a[i]);
        }
        let share = along / len_sq;
        (0..6)
            .map(|i| (q[i] - a[i] - share * (b[i] - a[i])).powi(2))
            .sum::<f64>()
            .sqrt()
    }

    /// Axis accelerations (rad/s²) from every three consecutive samples
    /// `dt` apart (the sample at a stop is off the grid and is skipped):
    /// (index of the first of the three, acceleration per axis).
    fn accelerations(chain: &JointChain, dt: f64) -> Vec<(usize, [f64; 6])> {
        let mut out = Vec::new();
        for (k, w) in chain.samples.windows(3).enumerate() {
            let even =
                ((w[1].t - w[0].t) - dt).abs() < 1e-9 && ((w[2].t - w[1].t) - dt).abs() < 1e-9;
            if !even {
                continue;
            }
            let mut a = [0.0; 6];
            for (i, a) in a.iter_mut().enumerate() {
                *a = (w[0].joints[i] - 2.0 * w[1].joints[i] + w[2].joints[i]) / (dt * dt);
            }
            out.push((k, a));
        }
        out
    }

    /// The largest axis acceleration of `accels`, as a share of each
    /// axis's planning acceleration.
    fn peak_accel_share(m: &RobotModel, accels: &[(usize, [f64; 6])]) -> f64 {
        accels
            .iter()
            .flat_map(|(_, a)| (0..6).map(|i| a[i].abs() / m.axis_accel(i)))
            .fold(0.0, f64::max)
    }

    /// The largest axis speed between consecutive samples, as a share of
    /// each axis's speed limit.
    fn peak_speed_share(m: &RobotModel, chain: &JointChain) -> f64 {
        let mut peak = 0.0f64;
        for w in chain.samples.windows(2) {
            let dt = w[1].t - w[0].t;
            if dt <= 1e-9 {
                continue;
            }
            for i in 0..6 {
                let speed = (w[1].joints[i] - w[0].joints[i]).abs() / dt;
                peak = peak.max(speed / m.limits[i].max_speed);
            }
        }
        peak
    }

    /// The samples of the corner at `via` between the moves `before →
    /// via` and `via → after`: (first, last) index of the samples between
    /// the last one on the first move and the first one on the second.
    fn corner_samples(
        chain: &JointChain,
        before: &[f64; 6],
        via: &[f64; 6],
        after: &[f64; 6],
    ) -> (usize, usize) {
        let on_in = |s: &LinearSample| off_line(&s.joints, before, via) < 1e-9;
        let on_out = |s: &LinearSample| off_line(&s.joints, via, after) < 1e-9;
        let samples = &chain.samples;
        let start = samples.iter().position(on_in).expect("the first move");
        let first = start
            + samples[start..]
                .iter()
                .position(|s| !on_in(s))
                .expect("the corner starts");
        let last = first
            + samples[first..]
                .iter()
                .position(on_out)
                .expect("the corner ends")
            - 1;
        (first, last)
    }

    /// A to B to C with a zone at B, each move paced by a TCP speed
    /// (mm/s) the way the virtual controller does it: it is to take its
    /// TCP chord over that speed. Returns the chain with the two times.
    fn paced_corner(
        m: &RobotModel,
        zone: f64,
        v1: f64,
        v2: f64,
        dt: f64,
    ) -> (JointChain, f64, f64) {
        let t1 = (tcp_of(m, &B) - tcp_of(m, &A)).length() / v1;
        let t2 = (tcp_of(m, &C) - tcp_of(m, &B)).length() / v2;
        let legs = [
            JointLeg {
                stretch_to: Some(t1),
                ..zoned(B, zone)
            },
            JointLeg {
                stretch_to: Some(t2),
                ..JointLeg::new(C)
            },
        ];
        (plan_joint_chain(m, &A, &legs, TOOL, dt).unwrap(), t1, t2)
    }

    /// TCP speed between consecutive samples `i` and `i + 1` (mm/s).
    fn tcp_speed(m: &RobotModel, chain: &JointChain, i: usize) -> f64 {
        let (a, b) = (&chain.samples[i], &chain.samples[i + 1]);
        (tcp_of(m, &b.joints) - tcp_of(m, &a.joints)).length() / (b.t - a.t)
    }

    #[test]
    fn a_zone_between_paced_joint_moves_changes_the_path_not_the_time() {
        let m = RobotModel::irb4600_40_255();
        let dt = 0.001;
        // Both moves at 1000 mm/s over their TCP chords, far slower than
        // the axes could: each takes its chord over the speed whether
        // the point between them is a stop point or a fly-by point. The
        // zone rounds the corner; it does not change the time.
        let (stop, t1, t2) = paced_corner(&m, 0.0, 1000.0, 1000.0, dt);
        assert!((stop.seg_end_times[0] - t1).abs() < 1e-9);
        assert!((stop.duration - (t1 + t2)).abs() < 1e-9);
        for zone in [10.0, 50.0, 200.0] {
            let (chain, _, _) = paced_corner(&m, zone, 1000.0, 1000.0, dt);
            assert_eq!(chain.stop_after, [false, true]);
            assert!(
                (chain.seg_end_times[0] - t1).abs() < 1e-9,
                "z{zone}: {} s of {t1} s",
                chain.seg_end_times[0]
            );
            assert!(
                (chain.duration - (t1 + t2)).abs() < 1e-9,
                "z{zone}: {} s of {} s",
                chain.duration,
                t1 + t2
            );
            // The moves hold their pace: nowhere much above the
            // programmed speed, and in the corner not far below it (it
            // is not passed in slow motion, at the speed the axes allow
            // there divided by how much the moves are slowed; that
            // would be near 200 mm/s for the 50 mm zone).
            let peak = (0..chain.samples.len() - 1)
                .map(|i| tcp_speed(&m, &chain, i))
                .fold(0.0, f64::max);
            assert!(peak < 1200.0, "z{zone}: peak {peak} mm/s");
            if zone >= 50.0 {
                let (first, last) = corner_samples(&chain, &A, &B, &C);
                let slowest = (first..last)
                    .map(|i| tcp_speed(&m, &chain, i))
                    .fold(f64::INFINITY, f64::min);
                assert!(slowest > 400.0, "z{zone}: {slowest} mm/s in the corner");
            }
            // The axis limits hold as ever.
            assert!(peak_accel_share(&m, &accelerations(&chain, dt)) <= 1.0 + 1e-6);
            assert!(peak_speed_share(&m, &chain) <= 1.0 + 1e-9);
        }
        // A fast move into a slow one: the corner is passed at the pace
        // of the slower move. With a small zone the fast move makes up
        // for its slow half of the corner and both take their times.
        let (chain, t1, t2) = paced_corner(&m, 50.0, 1000.0, 100.0, dt);
        assert!((chain.seg_end_times[0] - t1).abs() < 1e-9);
        assert!((chain.duration - (t1 + t2)).abs() < 1e-9);
        // With a large zone it cannot: the fast move takes longer than
        // its time (it crawls through its half of the zone), the slow
        // one still takes its own.
        let (chain, t1, t2) = paced_corner(&m, 200.0, 1000.0, 100.0, dt);
        assert!(
            chain.seg_end_times[0] > t1 + 0.5,
            "{} s",
            chain.seg_end_times[0]
        );
        assert!((chain.duration - chain.seg_end_times[0] - t2).abs() < 1e-9);
        // It never runs faster than as a single move between two stops.
        let single = JointMove::plan(&m, A, B, 1.0).unwrap().stretched_to(t1);
        let top = single.top_speed().unwrap();
        let (first, _) = corner_samples(&chain, &A, &B, &C);
        for w in chain.samples[..first].windows(2) {
            let step: f64 = (0..6)
                .map(|i| (w[1].joints[i] - w[0].joints[i]) / (B[i] - A[i]))
                .fold(0.0, f64::max);
            assert!(step / (w[1].t - w[0].t) <= top * (1.0 + 1e-9));
        }
    }

    #[test]
    fn movej_zone_is_not_attained() {
        let m = RobotModel::irb4600_40_255();
        let dt = 0.001;
        let chain =
            plan_joint_chain(&m, &A, &[zoned(B, 50.0), JointLeg::new(C)], TOOL, dt).unwrap();
        assert_eq!(chain.stop_after, [false, true]);
        assert_eq!(chain.zone_used_mm, [50.0, 0.0]);
        let via = tcp_of(&m, &B);
        let away = |i: usize| (tcp_of(&m, &chain.samples[i].joints) - via).length();
        // The fly-by point is never attained: the TCP cuts the corner
        // inside the zone and stays well off the point.
        let closest = (0..chain.samples.len())
            .map(away)
            .fold(f64::INFINITY, f64::min);
        assert!(
            closest > 10.0,
            "the point was all but attained: {closest} mm"
        );
        assert!(closest < 50.0, "no corner cut: {closest} mm");
        // The corner starts where the TCP enters the zone on the first
        // move and ends where it leaves it on the second: the last
        // sample on the first move is still outside the 50 mm sphere, the
        // first sample of the corner is inside it, and the same on the
        // way out.
        let (first, last) = corner_samples(&chain, &A, &B, &C);
        assert!(first > 10 && last + 10 < chain.samples.len());
        for s in &chain.samples[..first] {
            assert!(off_line(&s.joints, &A, &B) < 1e-9, "t={}", s.t);
        }
        for s in &chain.samples[last + 1..] {
            assert!(off_line(&s.joints, &B, &C) < 1e-9, "t={}", s.t);
        }
        assert!(away(first - 1) >= 50.0 - 1e-6, "{} mm", away(first - 1));
        assert!(away(first) < 50.0, "{} mm", away(first));
        assert!(away(last) < 50.0, "{} mm", away(last));
        assert!(away(last + 1) >= 50.0 - 1e-6, "{} mm", away(last + 1));
        // One sample step is a few millimetres at most, so the corner
        // starts within that of the zone's edge, not somewhere before.
        let step_in = (tcp_of(&m, &chain.samples[first].joints)
            - tcp_of(&m, &chain.samples[first - 1].joints))
        .length();
        let step_out = (tcp_of(&m, &chain.samples[last + 1].joints)
            - tcp_of(&m, &chain.samples[last].joints))
        .length();
        assert!(
            step_in < 5.0 && step_out < 5.0,
            "{step_in} mm, {step_out} mm"
        );
        assert!(away(first - 1) < 50.0 + step_in);
        assert!(away(last + 1) < 50.0 + step_out);
        // The move's time ends in the middle of the corner.
        let (t_in, t_out) = (chain.samples[first].t, chain.samples[last].t);
        assert!(chain.seg_end_times[0] > t_in && chain.seg_end_times[0] < t_out);
        assert!((chain.seg_end_times[0] - 0.5 * (t_in + t_out)).abs() < 2.0 * dt);
        // The chain starts at its start and ends at its last target.
        assert_eq!(chain.samples[0].joints, A);
        let end = chain.samples.last().unwrap();
        assert_eq!(end.joints, C);
        assert_eq!(end.t, chain.duration);
        assert_eq!(chain.seg_end_times[1], chain.duration);
        // Not stopping at the point saves time. (Not much with a zone
        // this small against moves this fast: the axes turn sharply at
        // the point, so the corner is passed slowly.)
        let stopping =
            plan_joint_chain(&m, &A, &[JointLeg::new(B), JointLeg::new(C)], TOOL, dt).unwrap();
        assert!(
            chain.duration < stopping.duration - 0.005,
            "{} s flying by, {} s stopping",
            chain.duration,
            stopping.duration
        );
        // A larger zone saves more.
        let wide =
            plan_joint_chain(&m, &A, &[zoned(B, 200.0), JointLeg::new(C)], TOOL, dt).unwrap();
        assert!(wide.duration < chain.duration - 0.01, "{} s", wide.duration);
    }

    #[test]
    fn movej_blend_respects_axis_acceleration() {
        let m = RobotModel::irb4600_40_255();
        let dt = 0.002;
        let legs = [zoned(B, 50.0), zoned(C, 100.0), JointLeg::new(D)];
        let chain = plan_joint_chain(&m, &A, &legs, TOOL, dt).unwrap();
        assert_eq!(chain.stop_after, [false, false, true]);
        let accels = accelerations(&chain, dt);
        // No axis exceeds its planning acceleration anywhere (straight
        // parts, corners, and the samples that straddle two of them), and
        // the ramps do use it.
        let peak = peak_accel_share(&m, &accels);
        assert!(peak <= 1.0 + 1e-6, "{peak} of the axis acceleration");
        assert!(peak > 0.99, "only {peak} of the axis acceleration is used");
        // Nor its speed limit.
        let speed = peak_speed_share(&m, &chain);
        assert!(speed <= 1.0 + 1e-9, "{speed} of the axis speed");
        // Inside each corner the axis accelerations are constant (a
        // parabola), and they are not zero: the axes change direction
        // there.
        for (before, via, after) in [(A, B, C), (B, C, D)] {
            let (first, last) = corner_samples(&chain, &before, &via, &after);
            let inside: Vec<&[f64; 6]> = accels
                .iter()
                .filter(|(k, _)| *k >= first && k + 2 <= last)
                .map(|(_, a)| a)
                .collect();
            assert!(inside.len() > 5, "{} samples in the corner", inside.len());
            let largest = inside[0].iter().fold(0.0f64, |m, a| m.max(a.abs()));
            assert!(largest > 0.5, "the corner hardly turns: {largest} rad/s2");
            for a in &inside {
                for i in 0..6 {
                    assert!(
                        (a[i] - inside[0][i]).abs() < 1e-6,
                        "axis {} at {} and {} rad/s2 in one corner",
                        i + 1,
                        a[i],
                        inside[0][i]
                    );
                }
            }
        }
    }

    #[test]
    fn movej_blend_respects_accel_scale() {
        let m = RobotModel::irb4600_40_255();
        let dt = 0.002;
        let scaled = |to: [f64; 6], zone: f64, accel_scale: f64| JointLeg {
            accel_scale,
            ..zoned(to, zone)
        };
        let full = plan_joint_chain(&m, &A, &[zoned(B, 50.0), JointLeg::new(C)], TOOL, dt).unwrap();
        // Half the acceleration on both moves: the whole chain, corner
        // included, stays within half of each axis's acceleration, uses
        // it, and takes longer.
        let legs = [scaled(B, 50.0, 0.5), scaled(C, 0.0, 0.5)];
        let half = plan_joint_chain(&m, &A, &legs, TOOL, dt).unwrap();
        let peak = peak_accel_share(&m, &accelerations(&half, dt));
        assert!(
            peak <= 0.5 * (1.0 + 1e-6),
            "{peak} of the axis acceleration"
        );
        assert!(peak > 0.495, "only {peak} of the axis acceleration is used");
        assert!(half.duration > full.duration + 0.05);
        // Different settings on the two moves: the first move speeds up
        // with its own, and the corner and the second move keep to the
        // smaller one.
        let legs = [scaled(B, 50.0, 1.0), scaled(C, 0.0, 0.25)];
        let mixed = plan_joint_chain(&m, &A, &legs, TOOL, dt).unwrap();
        let accels = accelerations(&mixed, dt);
        let (first, _) = corner_samples(&mixed, &A, &B, &C);
        let before: Vec<_> = accels
            .iter()
            .filter(|(k, _)| k + 2 < first)
            .copied()
            .collect();
        let from_corner: Vec<_> = accels
            .iter()
            .filter(|(k, _)| *k >= first)
            .copied()
            .collect();
        let peak_before = peak_accel_share(&m, &before);
        assert!(
            peak_before <= 1.0 + 1e-6 && peak_before > 0.99,
            "{peak_before}"
        );
        let peak_after = peak_accel_share(&m, &from_corner);
        assert!(peak_after <= 0.25 * (1.0 + 1e-6), "{peak_after}");
        assert!(peak_after > 0.2475, "{peak_after}");
        // The same corner at full acceleration turns harder.
        let (first, last) = corner_samples(&full, &A, &B, &C);
        let in_full: Vec<_> = accelerations(&full, dt)
            .into_iter()
            .filter(|(k, _)| *k >= first && k + 2 <= last)
            .collect();
        assert!(peak_accel_share(&m, &in_full) > 0.25 * 1.01);
    }

    /// The samples of one move alone, taken the way a chain takes them,
    /// starting at time `start`.
    fn samples_of(mv: &JointMove, start: f64, dt: f64) -> Vec<LinearSample> {
        let mut out = Vec::new();
        let steps = (mv.duration / dt).ceil().max(1.0) as usize;
        for k in 1..=steps {
            let t = (k as f64 * dt).min(mv.duration);
            out.push(LinearSample {
                t: start + t,
                joints: mv.sample(t),
            });
        }
        out
    }

    #[test]
    fn movej_fine_still_stops() {
        let m = RobotModel::irb4600_40_255();
        let dt = 0.01;
        // A stop point between two moves: exactly the two moves one
        // after the other, sample for sample.
        let chain =
            plan_joint_chain(&m, &A, &[JointLeg::new(B), JointLeg::new(C)], TOOL, dt).unwrap();
        assert_eq!(chain.stop_after, [true, true]);
        assert_eq!(chain.zone_used_mm, [0.0, 0.0]);
        let first = JointMove::plan(&m, A, B, 1.0).unwrap();
        let second = JointMove::plan(&m, B, C, 1.0).unwrap();
        let mut expect = vec![LinearSample { t: 0.0, joints: A }];
        expect.extend(samples_of(&first, 0.0, dt));
        expect.extend(samples_of(&second, first.duration, dt));
        assert_eq!(chain.samples, expect);
        assert_eq!(
            chain.seg_end_times,
            [first.duration, first.duration + second.duration]
        );
        assert_eq!(chain.duration, first.duration + second.duration);
        // The robot is at the stop point, at rest, when the first move
        // ends.
        let at_stop = chain
            .samples
            .iter()
            .position(|s| s.t == first.duration)
            .expect("a sample at the stop");
        for i in 0..6 {
            assert!((chain.samples[at_stop].joints[i] - B[i]).abs() < 1e-12);
        }
        let before = &chain.samples[at_stop - 1];
        let step = chain.samples[at_stop].t - before.t;
        for i in 0..6 {
            // Braking at the axis acceleration at most, the last step
            // before a stop covers no more than a·step²/2.
            let moved = (chain.samples[at_stop].joints[i] - before.joints[i]).abs();
            assert!(moved <= 0.5 * m.axis_accel(i) * step * step + 1e-12);
        }
        // A zone on the last move changes nothing: the chain ends in a
        // stop.
        let zoned_end =
            plan_joint_chain(&m, &A, &[JointLeg::new(B), zoned(C, 50.0)], TOOL, dt).unwrap();
        assert_eq!(zoned_end, chain);
        // One move with every setting is the move `JointMove` plans.
        let leg = JointLeg {
            to: B,
            speed_scale: 0.5,
            accel_scale: 0.7,
            zone_mm: 20.0,
            stretch_to: Some(4.0),
        };
        let alone = plan_joint_chain(&m, &A, &[leg], TOOL, dt).unwrap();
        let mv = JointMove::plan_scaled(&m, A, B, 0.5, 0.7)
            .unwrap()
            .stretched_to(4.0);
        assert_eq!(alone.duration, 4.0);
        assert_eq!(alone.samples[1..], samples_of(&mv, 0.0, dt));
        // A move that goes nowhere takes no time and adds no sample.
        let still =
            plan_joint_chain(&m, &A, &[zoned(A, 50.0), JointLeg::new(B)], TOOL, dt).unwrap();
        assert_eq!(still.stop_after, [true, true]);
        assert_eq!(still.seg_end_times[0], 0.0);
        assert_eq!(still.duration, first.duration);
        // No moves at all: the start, and no time.
        let none = plan_joint_chain(&m, &A, &[], TOOL, dt).unwrap();
        assert_eq!(none.samples, [LinearSample { t: 0.0, joints: A }]);
        assert_eq!(none.duration, 0.0);
    }

    #[test]
    fn movej_zone_capped_at_half_the_chord() {
        let m = RobotModel::irb4600_40_255();
        let dt = 0.001;
        let chord = |a: &[f64; 6], b: &[f64; 6]| (tcp_of(&m, b) - tcp_of(&m, a)).length();
        // A zone far larger than the moves is cut down to half the
        // shorter TCP chord. Here the first move, A to D, is the shorter
        // one by far.
        let (short, long) = (chord(&A, &D), chord(&D, &C));
        assert!(long > 1.5 * short && short > 200.0, "{short} mm, {long} mm");
        let half = 0.5 * short;
        let legs = [zoned(D, 5000.0), JointLeg::new(C)];
        let chain = plan_joint_chain(&m, &A, &legs, TOOL, dt).unwrap();
        assert_eq!(chain.stop_after, [false, true]);
        assert!(
            (chain.zone_used_mm[0] - half).abs() < 1e-9,
            "{:?}, half the chord is {half}",
            chain.zone_used_mm
        );
        // It is the chain a zone of exactly that radius gives.
        let legs = [zoned(D, chain.zone_used_mm[0]), JointLeg::new(C)];
        assert_eq!(plan_joint_chain(&m, &A, &legs, TOOL, dt).unwrap(), chain);
        // On the longer move the corner ends at the edge of the capped
        // zone.
        let via = tcp_of(&m, &D);
        let away = |i: usize| (tcp_of(&m, &chain.samples[i].joints) - via).length();
        let (first, last) = corner_samples(&chain, &A, &D, &C);
        assert!(away(last) < half, "{} mm", away(last));
        assert!(away(last + 1) >= half - 1e-6, "{} mm", away(last + 1));
        assert!(away(last + 1) < half + 5.0, "{} mm", away(last + 1));
        // On the shorter move it starts at the zone's edge or, if the
        // middle of the move comes first, there: a corner never takes
        // more than half of a move. So the last sample before the corner
        // is at most one sample step short of the middle.
        let share = |i: usize| {
            let q = &chain.samples[i].joints;
            let along: f64 = (0..6).map(|k| (q[k] - A[k]) * (D[k] - A[k])).sum();
            let len_sq: f64 = (0..6).map(|k| (D[k] - A[k]).powi(2)).sum();
            along / len_sq
        };
        let step = share(first - 1) - share(first - 2);
        assert!(step > 0.0 && step < 0.01, "{step}");
        assert!(
            share(first - 1) + step >= 0.5,
            "the corner starts {} of the way along the first move",
            share(first - 1)
        );
        assert!(away(first) < half + 1e-6, "{} mm", away(first));

        // A short move between two long ones, with large zones at both
        // of its ends: each zone is half its TCP chord, the two corners
        // share the move without overlapping, and the limits hold.
        let mut near_b = B;
        near_b[0] += 0.02;
        near_b[2] -= 0.015;
        let short = chord(&B, &near_b);
        assert!(short > 20.0 && short < 80.0, "{short} mm");
        let legs = [zoned(B, 200.0), zoned(near_b, 200.0), JointLeg::new(C)];
        let chain = plan_joint_chain(&m, &A, &legs, TOOL, dt).unwrap();
        assert_eq!(chain.stop_after, [false, false, true]);
        assert!((chain.zone_used_mm[0] - 0.5 * short).abs() < 1e-9);
        assert!((chain.zone_used_mm[1] - 0.5 * short).abs() < 1e-9);
        let peak = peak_accel_share(&m, &accelerations(&chain, dt));
        assert!(peak <= 1.0 + 1e-6, "{peak} of the axis acceleration");
        assert!(peak_speed_share(&m, &chain) <= 1.0 + 1e-9);
        assert!(chain.seg_end_times[0] < chain.seg_end_times[1]);
        assert_eq!(chain.samples.last().unwrap().joints, C);

        // A zone on a point where the TCP does not move on one of the
        // two moves leaves no corner: the point is a stop. Here the
        // second move turns axis 6 with the TCP on its line.
        let mut turned = B;
        turned[5] += 1.0;
        let legs = [zoned(B, 50.0), JointLeg::new(turned)];
        let chain = plan_joint_chain(&m, &A, &legs, DVec3::ZERO, dt).unwrap();
        assert_eq!(chain.stop_after, [true, true]);
        assert_eq!(chain.zone_used_mm, [0.0, 0.0]);
        let first = JointMove::plan(&m, A, B, 1.0).unwrap();
        assert_eq!(chain.seg_end_times[0], first.duration);
    }

    #[test]
    fn joint_chain_legs_take_at_least_their_time() {
        let m = RobotModel::irb4600_40_255();
        let dt = 0.002;
        let timed = |to: [f64; 6], zone: f64, t: f64| JointLeg {
            stretch_to: Some(t),
            ..zoned(to, zone)
        };
        let span = |chain: &JointChain, i: usize| {
            chain.seg_end_times[i]
                - if i == 0 {
                    0.0
                } else {
                    chain.seg_end_times[i - 1]
                }
        };
        let free = [zoned(B, 50.0), zoned(C, 50.0), JointLeg::new(D)];
        let plain = plan_joint_chain(&m, &A, &free, TOOL, dt).unwrap();
        // The middle move, between two fly-by points, timed to 3 s: it
        // takes exactly that from corner middle to corner middle, where
        // it would take less at the axis limits.
        assert!(span(&plain, 1) < 2.0, "{} s", span(&plain, 1));
        let legs = [zoned(B, 50.0), timed(C, 50.0, 3.0), JointLeg::new(D)];
        let chain = plan_joint_chain(&m, &A, &legs, TOOL, dt).unwrap();
        assert!(
            (span(&chain, 1) - 3.0).abs() < 1e-9,
            "{} s",
            span(&chain, 1)
        );
        // The other two moves only pay for the slower corners.
        assert!(span(&chain, 0) >= span(&plain, 0) && span(&chain, 0) < span(&plain, 0) + 1.0);
        assert!(span(&chain, 2) >= span(&plain, 2) && span(&chain, 2) < span(&plain, 2) + 1.0);
        // Slowed evenly: a third of the speed means a ninth of the
        // acceleration at most on the timed move, and never more than the
        // axis limits anywhere.
        let accels = accelerations(&chain, dt);
        assert!(peak_accel_share(&m, &accels) <= 1.0 + 1e-6);
        assert!(peak_speed_share(&m, &chain) <= 1.0 + 1e-9);
        // The first and the last move of a chain, timed: each takes its
        // time, the stop at its far end included.
        let legs = [timed(B, 50.0, 2.5), zoned(C, 50.0), timed(D, 0.0, 4.0)];
        let chain = plan_joint_chain(&m, &A, &legs, TOOL, dt).unwrap();
        assert!(
            (span(&chain, 0) - 2.5).abs() < 1e-9,
            "{} s",
            span(&chain, 0)
        );
        assert!(
            (span(&chain, 2) - 4.0).abs() < 1e-9,
            "{} s",
            span(&chain, 2)
        );
        // A time shorter than the move needs changes nothing.
        let legs = [zoned(B, 50.0), timed(C, 50.0, 0.01), JointLeg::new(D)];
        let rushed = plan_joint_chain(&m, &A, &legs, TOOL, dt).unwrap();
        assert_eq!(rushed, plain);
        // Two timed moves in a row with different factors: both take at
        // least their time.
        let legs = [timed(B, 50.0, 2.0), timed(C, 50.0, 6.0), JointLeg::new(D)];
        let chain = plan_joint_chain(&m, &A, &legs, TOOL, dt).unwrap();
        assert!(span(&chain, 0) >= 2.0 - 1e-9, "{} s", span(&chain, 0));
        assert!(
            (span(&chain, 1) - 6.0).abs() < 1e-9,
            "{} s",
            span(&chain, 1)
        );
    }

    #[test]
    fn joint_chain_rejects_bad_input() {
        let m = RobotModel::irb4600_40_255();
        let good = zoned(B, 50.0);
        let plan = |from: [f64; 6], leg: JointLeg, tool: DVec3, dt: f64| {
            plan_joint_chain(&m, &from, &[leg, JointLeg::new(C)], tool, dt)
        };
        assert!(plan(A, good, TOOL, 0.01).is_ok());
        let mut nan_start = A;
        nan_start[2] = f64::NAN;
        let mut inf_target = good;
        inf_target.to[0] = f64::INFINITY;
        let bad: [(&str, Result<JointChain, MotionError>); 9] = [
            ("start", plan(nan_start, good, TOOL, 0.01)),
            ("target", plan(A, inf_target, TOOL, 0.01)),
            ("tool", plan(A, good, DVec3::new(0.0, f64::NAN, 0.0), 0.01)),
            ("step 0", plan(A, good, TOOL, 0.0)),
            ("step NaN", plan(A, good, TOOL, f64::NAN)),
            (
                "speed scale",
                plan(
                    A,
                    JointLeg {
                        speed_scale: 1.5,
                        ..good
                    },
                    TOOL,
                    0.01,
                ),
            ),
            (
                "speed scale 0",
                plan(
                    A,
                    JointLeg {
                        speed_scale: 0.0,
                        ..good
                    },
                    TOOL,
                    0.01,
                ),
            ),
            (
                "acceleration scale",
                plan(
                    A,
                    JointLeg {
                        accel_scale: -1.0,
                        ..good
                    },
                    TOOL,
                    0.01,
                ),
            ),
            (
                "time",
                plan(
                    A,
                    JointLeg {
                        stretch_to: Some(f64::INFINITY),
                        ..good
                    },
                    TOOL,
                    0.01,
                ),
            ),
        ];
        for (what, result) in bad {
            assert_eq!(result, Err(MotionError::InvalidInput), "{what}");
        }
        // A zone that is no size is no zone: a stop point.
        for zone in [f64::NAN, -5.0, 0.0] {
            let chain = plan(A, zoned(B, zone), TOOL, 0.01).unwrap();
            assert_eq!(chain.stop_after, [true, true], "zone {zone}");
        }
    }

    mod chain_properties {
        use super::*;
        use proptest::prelude::*;

        /// A posture within ±0.9 rad of a posture in the middle of the
        /// working range (all inside the axis limits).
        fn posture() -> impl Strategy<Value = [f64; 6]> {
            prop::array::uniform6(-0.9f64..0.9).prop_map(|d| {
                let base = [0.0, 0.5, -0.6, 0.0, 0.3, 0.0];
                let mut q = base;
                for i in 0..6 {
                    q[i] += d[i];
                }
                q
            })
        }

        fn leg() -> impl Strategy<Value = JointLeg> {
            (
                posture(),
                prop::sample::select(vec![0.0, 0.5, 10.0, 50.0, 200.0, 2000.0]),
                prop::sample::select(vec![1.0, 0.3]),
                prop::sample::select(vec![1.0, 0.5]),
                prop::option::of(0.2f64..3.0),
            )
                .prop_map(|(to, zone_mm, speed_scale, accel_scale, stretch_to)| {
                    JointLeg {
                        to,
                        speed_scale,
                        accel_scale,
                        zone_mm,
                        stretch_to,
                    }
                })
        }

        /// The TCP moves less than this far (mm) per radian of joint
        /// travel (the length of the joint vector's change): no axis is
        /// more than 4 m from a TCP 200 mm off the flange of this robot
        /// (its reach is 2.55 m), and six axes turning together move it
        /// at most √6 times as far as one of them.
        const TCP_MM_PER_RAD: f64 = 10_000.0;

        /// How near the straight line from `a` to `b` comes to `p`, in
        /// the joints (rad).
        fn nearest_on_segment(p: &[f64; 6], a: &[f64; 6], b: &[f64; 6]) -> f64 {
            let mut along = 0.0;
            let mut len_sq = 0.0;
            for i in 0..6 {
                along += (p[i] - a[i]) * (b[i] - a[i]);
                len_sq += (b[i] - a[i]) * (b[i] - a[i]);
            }
            let share = if len_sq > 0.0 {
                (along / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            (0..6)
                .map(|i| (p[i] - a[i] - share * (b[i] - a[i])).powi(2))
                .sum::<f64>()
                .sqrt()
        }

        /// The least distance (rad, in the joints) a corner of radius
        /// `zone` mm keeps from its fly-by point `via` between the moves
        /// `before → via` and `via → after`.
        ///
        /// The corner is a parabola from `via − u` on the first move to
        /// `via + w` on the second, with `via` as its control point:
        /// `via − (1 − s)²·u + s²·w` for `s` from 0 to 1. With
        /// `a = (1 − s)²·|u|`, `b = s²·|w|` and `c` the cosine of the
        /// angle between the two moves (0 when they turn by more than a
        /// right angle), its distance from `via` squared is at least
        /// `(a² + b²)·(1 − c)`, and `a² + b²` is at least `m²/8` for `m`
        /// the shorter of `|u|` and `|w|`. `m` in turn is at least
        /// `zone / TCP_MM_PER_RAD`: the TCP is `zone` away from the
        /// point where the corner starts, or the corner starts at the
        /// middle of a move whose TCP chord is at least twice `zone`.
        fn fly_by_clearance(zone: f64, before: &[f64; 6], via: &[f64; 6], after: &[f64; 6]) -> f64 {
            let (mut dot, mut in_sq, mut out_sq) = (0.0, 0.0, 0.0);
            for i in 0..6 {
                let (d_in, d_out) = (via[i] - before[i], after[i] - via[i]);
                dot += d_in * d_out;
                in_sq += d_in * d_in;
                out_sq += d_out * d_out;
            }
            let cos = (dot / (in_sq * out_sq).sqrt()).clamp(0.0, 1.0);
            zone / TCP_MM_PER_RAD * ((1.0 - cos) / 8.0).sqrt()
        }

        proptest! {
            #![proptest_config(ProptestConfig {
                cases: 96,
                failure_persistence: None,
                ..ProptestConfig::default()
            })]

            /// Whatever the moves, zones and settings: the chain starts
            /// and ends where it should, time runs forward, every stop
            /// point is attained, no fly-by point is (the path keeps the
            /// distance its corner has to keep), every timed move takes
            /// its time, and no axis exceeds its speed limit or its
            /// acceleration times the acceleration setting in force.
            #[test]
            fn random_joint_chains_keep_their_promises(
                from in posture(),
                legs in prop::collection::vec(leg(), 1..6),
            ) {
                let m = RobotModel::irb4600_40_255();
                let dt = 0.004;
                let chain = plan_joint_chain(&m, &from, &legs, TOOL, dt).unwrap();
                let n = legs.len();
                prop_assert_eq!(chain.seg_end_times.len(), n);
                prop_assert_eq!(chain.stop_after.len(), n);
                prop_assert_eq!(chain.zone_used_mm.len(), n);
                prop_assert!(chain.stop_after[n - 1]);
                prop_assert_eq!(chain.samples[0], LinearSample { t: 0.0, joints: from });
                let end = chain.samples.last().unwrap();
                prop_assert!((end.t - chain.duration).abs() < 1e-12);
                for i in 0..6 {
                    prop_assert!((end.joints[i] - legs[n - 1].to[i]).abs() < 1e-12);
                }
                for w in chain.samples.windows(2) {
                    prop_assert!(w[1].t > w[0].t, "time stands still at {}", w[0].t);
                }
                prop_assert!((chain.seg_end_times[n - 1] - chain.duration).abs() < 1e-12);
                // points[i] to points[i + 1] is leg i.
                let points: Vec<[f64; 6]> = std::iter::once(from)
                    .chain(legs.iter().map(|leg| leg.to))
                    .collect();
                let mut start = 0.0;
                for (i, leg) in legs.iter().enumerate() {
                    let took = chain.seg_end_times[i] - start;
                    prop_assert!(took >= 0.0);
                    if let Some(t) = leg.stretch_to {
                        prop_assert!(took >= t - 1e-9, "leg {i}: {took} s of {t} s");
                    }
                    let zone = chain.zone_used_mm[i];
                    prop_assert_eq!(chain.stop_after[i], zone == 0.0);
                    prop_assert!(zone <= leg.zone_mm.max(0.0));
                    if chain.stop_after[i] {
                        // A stop: a sample at the target, at that time.
                        let at = chain
                            .samples
                            .iter()
                            .find(|s| (s.t - chain.seg_end_times[i]).abs() < 1e-12);
                        let at = at.expect("a sample at the stop");
                        for k in 0..6 {
                            prop_assert!((at.joints[k] - leg.to[k]).abs() < 1e-12);
                        }
                    } else if (i == 0 || chain.stop_after[i - 1]) && chain.stop_after[i + 1] {
                        // A fly-by point between two stops: from the one
                        // stop to the other the path (the straight lines
                        // between its samples) stays as far from the
                        // point as the corner has to. A fly-by point
                        // next to another one is not looked at: the
                        // corner at the neighbour is free to pass near
                        // this point.
                        let clearance =
                            fly_by_clearance(zone, &points[i], &points[i + 1], &points[i + 2]);
                        prop_assert!(clearance > 0.0);
                        let until = chain.seg_end_times[i + 1];
                        let nearest = chain
                            .samples
                            .windows(2)
                            .filter(|w| w[0].t >= start - 1e-12 && w[1].t <= until + 1e-12)
                            .map(|w| nearest_on_segment(&leg.to, &w[0].joints, &w[1].joints))
                            .fold(f64::INFINITY, f64::min);
                        prop_assert!(
                            nearest >= 0.999 * clearance,
                            "leg {i}: the path comes within {nearest} rad of its fly-by \
                             point; a z{zone} corner keeps {clearance} rad"
                        );
                    }
                    start = chain.seg_end_times[i];
                }
                let speed = peak_speed_share(&m, &chain);
                prop_assert!(speed <= 1.0 + 1e-6, "{speed} of an axis speed limit");
                // The acceleration setting in force: a move's own on its
                // straight part and the smaller of the two in a corner,
                // so never more than the setting of the move the time
                // belongs to. Three samples that reach over two moves
                // are held to the larger of the two settings (a second
                // difference averages what it spans).
                for (k, accel) in accelerations(&chain, dt) {
                    let (t0, t2) = (chain.samples[k].t, chain.samples[k + 2].t);
                    let mut start = 0.0;
                    let mut setting = 0.0f64;
                    for (leg, end) in legs.iter().zip(&chain.seg_end_times) {
                        if start < t2 + 1e-9 && *end > t0 - 1e-9 {
                            setting = setting.max(leg.accel_scale);
                        }
                        start = *end;
                    }
                    for (axis, a) in accel.iter().enumerate() {
                        let share = a.abs() / (m.axis_accel(axis) * setting);
                        prop_assert!(
                            share <= 1.0 + 1e-6,
                            "axis {} at t={t0}: {share} of its acceleration at a setting \
                             of {setting}",
                            axis + 1
                        );
                    }
                }
            }
        }
    }
}
