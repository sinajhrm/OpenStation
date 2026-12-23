//! Motion settings: what a program sets once for the moves that follow —
//! how hard the robot accelerates, how it passes singular points, whether
//! a programmed arm configuration is enforced — with the defaults and the
//! rules for each value.
//!
//! This module holds the state and the rules only. The instructions that
//! write it are read, checked and worded where system procedures are
//! dispatched (`exec.rs`: RAPID `AccSet`, `VelSet`, `PathAccLim`,
//! `SingArea`, `ConfJ`, `ConfL`), and the motion code there reads it when
//! a move is executed. A setting applies to the moves executed after it,
//! until it is set again.
//!
//! What follows the manual (3HAC050917-001 rev AC):
//! - Acceleration (`AccSet`, pp. 27–28): "Acceleration and deceleration
//!   as a percentage of the normal values. 100% corresponds to maximum
//!   acceleration. Input value < 20% gives 20% of maximum acceleration."
//!   The ramp: "Input value < 10% gives 10% of maximum rate." The ramp
//!   towards a fine point "must be greater than 0 and be in the interval
//!   0 to 100%", and "If this optional argument is not used, the
//!   FinePointRamp value is set to the default value, 100%".
//! - Defaults: "The default values (AccSet 100, 100) are automatically
//!   set" when program execution starts from the beginning (p. 28);
//!   singularity handling is off by default for six-axis robots
//!   (`SingArea`, p. 734); "Control of the configuration (ConfJ \On) is
//!   active by default" (pp. 158–159). The default motion settings
//!   (`C_MOTSET`, p. 1705) hold `[TRUE, TRUE, 30, 45, 90]` for the
//!   configuration supervision, read here as on for joint moves and on
//!   for linear moves.
//!
//! What is assumed (logged in `docs/decisions.md`):
//! // ASSUMPTION: A-M3-4 — the acceleration percentage scales all three
//! // planning accelerations (TCP, reorientation, axes); "normal values"
//! // are OpenStation's planning values (A24, A25). A percentage above
//! // 100 is used as 100 ("100% corresponds to maximum acceleration"; the
//! // manual does not say what a larger value does). The two ramp values
//! // are kept but not modelled: the planner has no jerk limit, and the
//! // nominal jerk is not published.
//! // ASSUMPTION: A-M3-7 — the singularity modes that let the tool
//! // orientation deviate (`SingArea \Wrist`, `\LockAxis4`) are recorded
//! // and run as off: linear and circular moves keep the programmed
//! // orientation.
//!
//! Recorded, not modelled (the plan's decision; the run goes on at the
//! defaults and the log says so): a velocity override with a TCP speed
//! ceiling (`VelSet`) and a path acceleration limit (`PathAccLim`).

/// The smallest acceleration percentage in use; a smaller one counts as
/// this (`AccSet`, p. 27).
pub const MIN_ACCEL_PCT: f64 = 20.0;

/// The smallest ramp percentage in use; a smaller one counts as this
/// (`AccSet`, p. 27).
pub const MIN_RAMP_PCT: f64 = 10.0;

/// How linear and circular moves pass a singular point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SingMode {
    /// The tool orientation is not allowed to differ from the programmed
    /// one (the default).
    #[default]
    Off,
    /// The tool orientation may differ somewhat to avoid the wrist
    /// singularity. Recorded; run as [`SingMode::Off`] (A-M3-7).
    Wrist,
    /// The position is reached with axis 4 locked. Recorded; run as
    /// [`SingMode::Off`] (A-M3-7).
    LockAxis4,
}

/// A velocity override as the program set it. Recorded, not applied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VelocityRecord {
    /// Wanted velocity as a percentage of the programmed velocity.
    pub override_pct: f64,
    /// Ceiling for the TCP velocity, mm/s.
    pub max_tcp: f64,
}

/// A path acceleration limit as the program set it. Recorded, not
/// applied.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathAccelRecord {
    /// Whether the acceleration along the path is to be limited.
    pub limit_accel: bool,
    /// The acceleration limit in m/s2, when one was given.
    pub accel_max: Option<f64>,
    /// Whether the deceleration along the path is to be limited.
    pub limit_decel: bool,
    /// The deceleration limit in m/s2, when one was given.
    pub decel_max: Option<f64>,
}

impl PathAccelRecord {
    /// Whether this asks for any limit. Without one it is the default
    /// state, which is what runs.
    #[must_use]
    pub fn limits_anything(&self) -> bool {
        self.limit_accel || self.limit_decel
    }
}

/// Settings the program made that are kept but do not change the run.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Recorded {
    /// The last velocity override, if the program set one.
    pub velocity: Option<VelocityRecord>,
    /// The last path acceleration limit, if the program set one.
    pub path_accel: Option<PathAccelRecord>,
}

/// Why an acceleration setting was refused. Carries the refused value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AccelError {
    /// The acceleration percentage is not a finite number.
    Accel(f64),
    /// The ramp percentage is not a finite number.
    Ramp(f64),
    /// The fine-point ramp percentage is not in `(0, 100]`.
    FinePointRamp(f64),
}

/// Which values of an acceleration setting were brought into range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccelAdjusted {
    /// The acceleration percentage was below [`MIN_ACCEL_PCT`] and is
    /// used as that.
    pub accel_raised: bool,
    /// The ramp percentage was below [`MIN_RAMP_PCT`] and is used as that.
    pub ramp_raised: bool,
    /// The acceleration or the ramp percentage was above 100 and is used
    /// as 100 (A-M3-4).
    pub lowered_to_100: bool,
}

/// The motion settings of a running program.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionSettings {
    /// Acceleration and deceleration as a percentage of the normal
    /// values, as used: within `[20, 100]`.
    pub accel_pct: f64,
    /// The rate at which acceleration builds up, as a percentage, within
    /// `[10, 100]`. Kept, not modelled (A-M3-4).
    pub ramp_pct: f64,
    /// The rate at which deceleration decreases towards a fine point, as
    /// a percentage in `(0, 100]`. Kept, not modelled (A-M3-4).
    pub fine_point_ramp_pct: f64,
    /// How singular points are passed, as the program set it. What runs
    /// is [`MotionSettings::sing_interpolation`].
    pub sing: SingMode,
    /// A joint move goes to the programmed arm configuration (`true`,
    /// the default) or to the nearest one (`false`).
    pub conf_joint: bool,
    /// Configuration supervision of linear and circular moves. Kept; the
    /// virtual controller does not supervise the configuration of these
    /// moves either way.
    pub conf_linear: bool,
    /// Settings that are kept but do not change the run.
    pub recorded: Recorded,
}

impl Default for MotionSettings {
    fn default() -> Self {
        Self {
            accel_pct: 100.0,
            ramp_pct: 100.0,
            fine_point_ramp_pct: 100.0,
            sing: SingMode::Off,
            conf_joint: true,
            conf_linear: true,
            recorded: Recorded::default(),
        }
    }
}

impl MotionSettings {
    /// Back to the defaults. Called when a run starts; moving the program
    /// pointer to main or to a routine resets them as well (`AccSet`,
    /// p. 28), which is for the code that moves the pointer to call.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The factor on the planning accelerations: the acceleration
    /// percentage, never below 20 % nor above 100 %.
    #[must_use]
    pub fn accel_scale(&self) -> f64 {
        if self.accel_pct.is_finite() {
            self.accel_pct.clamp(MIN_ACCEL_PCT, 100.0) / 100.0
        } else {
            1.0
        }
    }

    /// Set the acceleration, the ramp and the ramp towards a fine point
    /// (percent; without a fine-point ramp it goes back to 100). Values
    /// below the documented minimum are used as the minimum, values above
    /// 100 as 100; the result says which.
    ///
    /// # Errors
    ///
    /// [`AccelError`] for a value that is not a finite number, or a
    /// fine-point ramp outside `(0, 100]`. Nothing is changed then.
    pub fn set_acceleration(
        &mut self,
        accel_pct: f64,
        ramp_pct: f64,
        fine_point_ramp_pct: Option<f64>,
    ) -> Result<AccelAdjusted, AccelError> {
        if !accel_pct.is_finite() {
            return Err(AccelError::Accel(accel_pct));
        }
        if !ramp_pct.is_finite() {
            return Err(AccelError::Ramp(ramp_pct));
        }
        let fine_point_ramp_pct = fine_point_ramp_pct.unwrap_or(100.0);
        if !(fine_point_ramp_pct > 0.0 && fine_point_ramp_pct <= 100.0) {
            return Err(AccelError::FinePointRamp(fine_point_ramp_pct));
        }
        self.accel_pct = accel_pct.clamp(MIN_ACCEL_PCT, 100.0);
        self.ramp_pct = ramp_pct.clamp(MIN_RAMP_PCT, 100.0);
        self.fine_point_ramp_pct = fine_point_ramp_pct;
        Ok(AccelAdjusted {
            accel_raised: accel_pct < MIN_ACCEL_PCT,
            ramp_raised: ramp_pct < MIN_RAMP_PCT,
            lowered_to_100: accel_pct > 100.0 || ramp_pct > 100.0,
        })
    }

    /// Whether both ramp values are at their default. When they are not,
    /// the run still uses no jerk limit (A-M3-4).
    #[must_use]
    pub fn ramps_are_default(&self) -> bool {
        self.ramp_pct == 100.0 && self.fine_point_ramp_pct == 100.0
    }

    /// The singularity mode linear and circular moves are interpolated
    /// with: always [`SingMode::Off`] today, whatever the program set
    /// (A-M3-7). A chain of blended moves shares one mode; the motion
    /// queue compares this value, so a later model of the other modes
    /// only has to return them here.
    #[must_use]
    pub fn sing_interpolation(&self) -> SingMode {
        SingMode::Off
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_documented_ones() {
        let s = MotionSettings::default();
        // AccSet 100, 100 and a fine-point ramp of 100 % (pp. 27–28).
        assert_eq!(
            (s.accel_pct, s.ramp_pct, s.fine_point_ramp_pct),
            (100.0, 100.0, 100.0)
        );
        assert!((s.accel_scale() - 1.0).abs() < 1e-15);
        assert!(s.ramps_are_default());
        // SingArea \Off, ConfJ \On, ConfL \On (pp. 734, 159, 1705).
        assert_eq!(s.sing, SingMode::Off);
        assert!(s.conf_joint && s.conf_linear);
        assert_eq!(s.recorded, Recorded::default());
    }

    #[test]
    fn acceleration_below_20_is_used_as_20_and_ramp_below_10_as_10() {
        let mut s = MotionSettings::default();
        let adjusted = s.set_acceleration(5.0, 2.0, None).unwrap();
        assert_eq!(
            adjusted,
            AccelAdjusted {
                accel_raised: true,
                ramp_raised: true,
                lowered_to_100: false,
            }
        );
        assert_eq!((s.accel_pct, s.ramp_pct), (20.0, 10.0));
        assert!((s.accel_scale() - 0.2).abs() < 1e-15);
        // At the limits and inside the range nothing is adjusted.
        for (acc, ramp) in [(20.0, 10.0), (50.0, 60.0), (100.0, 100.0)] {
            let adjusted = s.set_acceleration(acc, ramp, None).unwrap();
            assert_eq!(adjusted, AccelAdjusted::default(), "{acc}, {ramp}");
            assert_eq!((s.accel_pct, s.ramp_pct), (acc, ramp));
            assert!((s.accel_scale() - acc / 100.0).abs() < 1e-15);
        }
        // Zero and negative values are below 20 too.
        s.set_acceleration(-30.0, 0.0, None).unwrap();
        assert_eq!((s.accel_pct, s.ramp_pct), (20.0, 10.0));
    }

    #[test]
    fn acceleration_above_100_is_used_as_100() {
        let mut s = MotionSettings::default();
        let adjusted = s.set_acceleration(150.0, 50.0, None).unwrap();
        assert!(adjusted.lowered_to_100 && !adjusted.accel_raised && !adjusted.ramp_raised);
        assert_eq!((s.accel_pct, s.ramp_pct), (100.0, 50.0));
        assert!((s.accel_scale() - 1.0).abs() < 1e-15);
        let adjusted = s.set_acceleration(50.0, 250.0, None).unwrap();
        assert!(adjusted.lowered_to_100);
        assert_eq!((s.accel_pct, s.ramp_pct), (50.0, 100.0));
    }

    #[test]
    fn fine_point_ramp_must_be_above_0_and_at_most_100() {
        let mut s = MotionSettings::default();
        s.set_acceleration(80.0, 70.0, Some(40.0)).unwrap();
        assert_eq!(s.fine_point_ramp_pct, 40.0);
        assert!(!s.ramps_are_default());
        // Left out, it goes back to 100 (p. 28).
        s.set_acceleration(80.0, 100.0, None).unwrap();
        assert_eq!(s.fine_point_ramp_pct, 100.0);
        assert!(s.ramps_are_default());
        s.set_acceleration(80.0, 100.0, Some(100.0)).unwrap();
        assert!(s.ramps_are_default());
        // Outside (0, 100]: refused, and nothing changes.
        let before = s;
        for bad in [0.0, -5.0, 100.5, f64::NAN, f64::INFINITY] {
            let err = s.set_acceleration(30.0, 30.0, Some(bad)).unwrap_err();
            assert!(
                matches!(err, AccelError::FinePointRamp(v) if v == bad || (v.is_nan() && bad.is_nan())),
                "{bad}: {err:?}"
            );
            assert_eq!(s, before, "{bad}");
        }
    }

    #[test]
    fn values_that_are_no_numbers_are_refused() {
        let mut s = MotionSettings::default();
        assert!(matches!(
            s.set_acceleration(f64::NAN, 100.0, None),
            Err(AccelError::Accel(_))
        ));
        assert!(matches!(
            s.set_acceleration(100.0, f64::INFINITY, None),
            Err(AccelError::Ramp(_))
        ));
        assert_eq!(s, MotionSettings::default());
        // A percentage written straight into the field cannot push the
        // scale out of its range either.
        s.accel_pct = 3.0;
        assert!((s.accel_scale() - 0.2).abs() < 1e-15);
        s.accel_pct = f64::NAN;
        assert!((s.accel_scale() - 1.0).abs() < 1e-15);
    }

    #[test]
    fn reset_restores_every_default() {
        let mut s = MotionSettings::default();
        s.set_acceleration(30.0, 40.0, Some(50.0)).unwrap();
        s.sing = SingMode::Wrist;
        s.conf_joint = false;
        s.conf_linear = false;
        s.recorded.velocity = Some(VelocityRecord {
            override_pct: 50.0,
            max_tcp: 800.0,
        });
        s.recorded.path_accel = Some(PathAccelRecord {
            limit_accel: true,
            accel_max: Some(3.0),
            limit_decel: false,
            decel_max: None,
        });
        assert_ne!(s, MotionSettings::default());
        s.reset();
        assert_eq!(s, MotionSettings::default());
    }

    #[test]
    fn every_singularity_mode_is_interpolated_as_off() {
        let mut s = MotionSettings::default();
        for mode in [SingMode::Off, SingMode::Wrist, SingMode::LockAxis4] {
            s.sing = mode;
            assert_eq!(s.sing, mode);
            assert_eq!(s.sing_interpolation(), SingMode::Off);
        }
    }

    #[test]
    fn a_path_limit_that_limits_nothing_is_the_default_state() {
        let off = PathAccelRecord {
            limit_accel: false,
            accel_max: None,
            limit_decel: false,
            decel_max: None,
        };
        assert!(!off.limits_anything());
        assert!(
            PathAccelRecord {
                limit_decel: true,
                decel_max: Some(4.0),
                ..off
            }
            .limits_anything()
        );
    }
}
