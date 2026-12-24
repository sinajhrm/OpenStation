//! Motion sampling: synchronized joint moves and single straight-line TCP
//! moves, both with trapezoidal speed profiles.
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
//! Multi-segment paths with fly-by corners and circular arcs live in
//! [`crate::path`]; [`plan_linear`] is the single-segment convenience
//! wrapper kept for callers that move one straight line at a time.

use station_model::scene::Pose;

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
        // Normalized caps: the axis with the largest travel relative to its
        // speed (or acceleration) shapes the shared profile.
        let mut v_norm = f64::INFINITY;
        let mut a_norm = f64::INFINITY;
        for (i, (f, t)) in from.iter().zip(&to).enumerate() {
            let d = (t - f).abs();
            if d > 1e-12 {
                v_norm = v_norm.min(model.limits[i].max_speed * speed_scale / d);
                a_norm = a_norm.min(model.axis_accel(i) * accel_scale / d);
            }
        }
        if !v_norm.is_finite() {
            // Null move.
            return Ok(Self {
                from,
                to,
                duration: 0.0,
                profile: None,
                stretch: 1.0,
            });
        }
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
}
