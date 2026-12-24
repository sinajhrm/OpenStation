//! Closed-form inverse kinematics for offset-spherical-wrist arms, with
//! RAPID `confdata` and singularity reporting.
//!
//! The solver decouples position and orientation at the wrist center
//! (axes 4–6 intersect there): two shoulder branches (axis 1), two elbow
//! branches (planar two-link in the arm plane), and two wrist branches
//! (XYX Euler split of the remaining rotation) give up to eight solutions,
//! filtered by joint limits. Where the working range of axis 1, 2, 3 or 5
//! goes beyond ±180° (the IRB 1200's axis 3 reaches −200°), a solution is
//! also tried one whole turn away, so a legal posture past ±180° is found.
//!
//! `confdata` semantics are verified from the RAPID instructions manual
//! 3HAC050917-001 rev AC §3.20 (pp. 1649–1654): `cf1`/`cf4`/`cf6` are the
//! quadrant numbers of axes 1/4/6 (quadrant 0 = 0°–90°, 1 = 90°–180°,
//! −1 = −90°–0°, …) and `cfx` selects one of eight configurations from
//! three predicates — axis-5 sign (+1 when negative), wrist center behind
//! the lower arm (+2), wrist center behind axis 1 (+4).
//!
//! Which side counts as "behind" is assumption A17 (see [`conf_data`]).
//! The acceptance test `tests/ik_conf.rs` shows, for every catalog robot,
//! that the solver and [`conf_data`] agree with each other: a pose asked
//! for with the configuration of the posture it was built from comes back
//! as that posture, whatever the seed. That is internal consistency. It
//! cannot show that `cfx` is numbered the way ABB's figures number it; A17
//! stays open until a controller settles it.

use std::f64::consts::{PI, TAU};

use glam::{DMat3, DVec3};
use station_model::scene::Pose;

use crate::fk;
use crate::model::{Family, JointLimit, RobotModel};

/// Wrap an angle to `[−π, π)`.
#[must_use]
pub fn wrap_angle(a: f64) -> f64 {
    (a + PI).rem_euclid(TAU) - PI
}

/// RAPID robot configuration data (3HAC050917-001 rev AC §3.20).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConfData {
    /// Quadrant of axis 1.
    pub cf1: i32,
    /// Quadrant of axis 4.
    pub cf4: i32,
    /// Quadrant of axis 6.
    pub cf6: i32,
    /// Configuration selector 0–7 (6-axis serial robots).
    pub cfx: i32,
}

/// Quadrant number of an angle: 0 for 0°–90°, 1 for 90°–180°, −1 for
/// −90°–0°, and so on (3HAC050917-001 rev AC §3.20, 6-axis robots).
///
/// An angle within a hair (1e-9 of a quadrant, about 1e-7°) below a
/// boundary counts as on it: a tool pointing straight down has axis 4 at
/// exactly 0°, and floating-point noise of −1e-12 must not make that
/// quadrant −1.
#[must_use]
pub fn quadrant(angle: f64) -> i32 {
    const BOUNDARY_EPS: f64 = 1e-9;
    let q = (angle.to_degrees() / 90.0 + BOUNDARY_EPS).floor();
    // Angles are bounded by joint limits (±400° → quadrants ±5), so the
    // conversion cannot truncate.
    q as i32
}

/// Compute [`ConfData`] for a joint vector of an offset-spherical-wrist
/// model. Returns `None` for other families.
///
/// The front/behind predicates: the wrist center is *in front of axis 1*
/// when its radial coordinate in the arm plane is positive, and *in front
/// of the lower arm* when the elbow bends the calibration-pose way
/// (`sin(θ₃+χ) > 0`).
///
/// The solver numbers its own solutions with this function, so a requested
/// configuration and a solved one are always numbered the same way
/// (`tests/ik_conf.rs`). Whether that numbering is the controller's is
/// A17, below.
// ASSUMPTION: A17 — §3.20 defines the cfx predicates with figures
// (xx0500002400–03) that are not machine-readable; the sign mapping here is
// chosen so the calibration pose family yields cfx = 0 (docs/decisions.md).
// Tests can only show that IK and this function agree with each other, not
// that the mapping is ABB's.
#[must_use]
pub fn conf_data(model: &RobotModel, joints: &[f64; 6]) -> Option<ConfData> {
    let p = model.offset_wrist_params()?;
    let w = fk::wrist_center(model, joints)?;
    let (s1, c1) = joints[0].sin_cos();
    let radial = c1 * w.x + s1 * w.y;
    let elbow_front = (joints[2] + p.chi()).sin() >= 0.0;
    let mut cfx = 0;
    if joints[4] < 0.0 {
        cfx += 1;
    }
    if !elbow_front {
        cfx += 2;
    }
    if radial < 0.0 {
        cfx += 4;
    }
    Some(ConfData {
        cf1: quadrant(joints[0]),
        cf4: quadrant(joints[3]),
        cf6: quadrant(joints[5]),
        cfx,
    })
}

/// One inverse-kinematics solution.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IkSolution {
    /// Joint angles, axes 1–6 (rad), within limits.
    pub joints: [f64; 6],
    /// RAPID configuration data for these angles.
    pub conf: ConfData,
    /// True when axes 4 and 6 are aligned (axis 5 near zero): the split
    /// between θ₄ and θ₆ was taken from the seed (or 0) rather than the
    /// pose.
    pub wrist_singular: bool,
}

/// Everything a solve produces.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IkSolutions {
    /// In-limit solutions, deduplicated; axes 4 and 6 wrapped to `[−π, π)`.
    /// Axes 1, 2, 3 and 5 lie within one turn around zero, except on a
    /// model whose working range for that axis goes beyond ±180°: there a
    /// value may be a whole turn further, inside the range.
    pub solutions: Vec<IkSolution>,
    /// True when at least one branch reached the wrist center before limit
    /// filtering — false means the pose is geometrically out of reach.
    pub reachable: bool,
    /// True when the wrist center lies on the axis-1 line, making θ₁
    /// arbitrary (taken from the seed, or 0).
    pub shoulder_singular: bool,
    /// True when a shoulder branch found the arm stretched straight or
    /// folded flat: its two elbow solutions coincide, and the solver gave
    /// that branch a single elbow.
    pub elbow_singular: bool,
}

/// The three singular postures of an offset-spherical-wrist arm.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SingularityKind {
    /// Axes 4 and 6 in line: axis 5 at 0° (or 180°).
    Wrist,
    /// The wrist centre on the axis-1 line.
    Shoulder,
    /// The arm stretched straight or folded flat (axes 2, 3 and the wrist
    /// centre in line).
    Elbow,
}

impl SingularityKind {
    /// Every kind, in the order wrist, shoulder, elbow.
    pub const ALL: [Self; 3] = [Self::Wrist, Self::Shoulder, Self::Elbow];
}

/// How far a posture is from each singularity ([`singularity_distance`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SingularityDistance {
    /// Axis 5 from the nearer of 0° and 180° (rad, 0 to π/2).
    pub wrist_rad: f64,
    /// The wrist centre's distance from the axis-1 line (mm).
    pub shoulder_mm: f64,
    /// The elbow angle from straight or folded flat (rad, 0 to π/2): how
    /// far `θ₃ + χ` is from the nearer of 0° and 180°.
    pub elbow_rad: f64,
}

impl SingularityDistance {
    /// The distance for one kind: radians for the wrist and the elbow,
    /// millimetres for the shoulder.
    #[must_use]
    pub fn of(&self, kind: SingularityKind) -> f64 {
        match kind {
            SingularityKind::Wrist => self.wrist_rad,
            SingularityKind::Shoulder => self.shoulder_mm,
            SingularityKind::Elbow => self.elbow_rad,
        }
    }
}

/// How close to a singularity counts as "near" in reports.
///
/// The defaults are 2° for the wrist, 50 mm for the shoulder and 2° for
/// the elbow.
// ASSUMPTION: A-M3-6 — the three distances (axis 5 from 0°/180°, the wrist
// centre from the axis-1 line, the elbow from straight or folded) and the
// default limits are OpenStation's choices; ABB's own definitions of its
// singular areas are in the RAPID Overview manual, which is not on file
// (docs/decisions.md). ABB's "arm singularity" (motsetdata `sing.arm`,
// 3HAC050917-001 rev AC p. 1706) is not mapped to any one of these.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SingularityLimits {
    /// Axis 5 from 0° or 180° below this is near the wrist singularity
    /// (rad).
    pub wrist_rad: f64,
    /// The wrist centre closer than this to the axis-1 line is near the
    /// shoulder singularity (mm).
    pub shoulder_mm: f64,
    /// The elbow closer than this to straight or folded is near the elbow
    /// singularity (rad).
    pub elbow_rad: f64,
}

impl Default for SingularityLimits {
    fn default() -> Self {
        Self {
            wrist_rad: 2f64.to_radians(),
            shoulder_mm: 50.0,
            elbow_rad: 2f64.to_radians(),
        }
    }
}

impl SingularityLimits {
    /// The limit for one kind, in the unit of [`SingularityDistance::of`].
    #[must_use]
    pub fn of(&self, kind: SingularityKind) -> f64 {
        match kind {
            SingularityKind::Wrist => self.wrist_rad,
            SingularityKind::Shoulder => self.shoulder_mm,
            SingularityKind::Elbow => self.elbow_rad,
        }
    }

    /// Whether a distance of `kind` is below this limit.
    #[must_use]
    pub fn is_near(&self, kind: SingularityKind, distance: f64) -> bool {
        distance < self.of(kind)
    }
}

/// An angle's distance from the nearer of 0 and π, in `[0, π/2]`.
fn from_line(angle: f64) -> f64 {
    let a = wrap_angle(angle).abs();
    a.min(PI - a)
}

/// How far the posture `joints` is from the wrist, shoulder and elbow
/// singularities ([`SingularityDistance`]). `None` for a model that is not
/// an offset-spherical-wrist arm.
///
/// These are the same three places where the solver's split becomes
/// arbitrary ([`IkSolution::wrist_singular`],
/// [`IkSolutions::shoulder_singular`], [`IkSolutions::elbow_singular`]),
/// measured as distances so a report can say how close a path comes.
#[must_use]
pub fn singularity_distance(model: &RobotModel, joints: &[f64; 6]) -> Option<SingularityDistance> {
    let p = model.offset_wrist_params()?;
    let w = fk::wrist_center(model, joints)?;
    Some(SingularityDistance {
        wrist_rad: from_line(joints[4]),
        shoulder_mm: w.x.hypot(w.y),
        elbow_rad: from_line(joints[2] + p.chi()),
    })
}

/// Whether the elbow of `joints` is nearer to straight (`Some(true)`) than
/// to folded flat (`Some(false)`); `None` for a model that is not an
/// offset-spherical-wrist arm. Words a report on
/// [`SingularityDistance::elbow_rad`].
#[must_use]
pub fn elbow_nearer_straight(model: &RobotModel, joints: &[f64; 6]) -> Option<bool> {
    let p = model.offset_wrist_params()?;
    Some(wrap_angle(joints[2] + p.chi()).abs() < std::f64::consts::FRAC_PI_2)
}

/// Why a solve could not run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum IkError {
    /// The target pose has non-finite or degenerate components.
    InvalidPose,
}

impl std::fmt::Display for IkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPose => write!(f, "target pose is not a finite rigid transform"),
        }
    }
}

impl std::error::Error for IkError {}

const SINGULAR_EPS: f64 = 1e-9;

/// All in-limit solutions for a flange pose (base frame), with singular
/// splits taken from `seed` when given.
///
/// # Errors
///
/// [`IkError::InvalidPose`] when the pose is not a finite rigid transform.
pub fn solve_flange_seeded(
    model: &RobotModel,
    flange: &Pose,
    seed: Option<&[f64; 6]>,
) -> Result<IkSolutions, IkError> {
    let Family::OffsetSphericalWrist(p) = model.family;
    if !flange.translation.is_finite()
        || !flange.rotation.is_finite()
        || flange.rotation.length_squared() < 1e-12
    {
        return Err(IkError::InvalidPose);
    }
    let rot = flange.rotation.normalize();
    let seed1 = seed.map_or(0.0, |s| s[0]);
    let seed4 = seed.map_or(0.0, |s| s[3]);

    // Wrist center: the flange origin sits d6 beyond it along the flange
    // normal (local +Z).
    let w = flange.translation - p.d6 * (rot * DVec3::Z);

    let mut out = IkSolutions::default();
    let r_xy = w.x.hypot(w.y);
    out.shoulder_singular = r_xy < SINGULAR_EPS;
    let theta1_candidates: Vec<f64> = if out.shoulder_singular {
        vec![wrap_angle(seed1)]
    } else {
        let front = w.y.atan2(w.x);
        vec![front, wrap_angle(front + PI)]
    };

    let l1 = p.a2;
    let l2 = p.l2();
    let chi = p.chi();

    let mut raw: Vec<(bool, [f64; 6])> = Vec::new();
    for theta1 in theta1_candidates {
        let (s1, c1) = theta1.sin_cos();
        let radial = c1 * w.x + s1 * w.y;
        // Planar two-link problem in the arm plane, (radial, z).
        let dx = radial - p.a1;
        let dz = w.z - p.d1;
        let d2 = dx * dx + dz * dz;
        let cos_c = (d2 - l1 * l1 - l2 * l2) / (2.0 * l1 * l2);
        if cos_c.abs() > 1.0 + 1e-9 {
            continue; // This shoulder branch cannot reach the wrist center.
        }
        out.reachable = true;
        let c0 = cos_c.clamp(-1.0, 1.0).acos();
        let elbows = if c0 < SINGULAR_EPS || (PI - c0) < SINGULAR_EPS {
            out.elbow_singular = true;
            vec![c0] // Stretched or folded flat: both elbows coincide.
        } else {
            vec![c0, -c0]
        };
        for c in elbows {
            let theta3 = wrap_angle(c - chi);
            let theta2 = wrap_angle(dx.atan2(dz) - (l2 * c.sin()).atan2(l1 + l2 * c.cos()));

            // Remaining rotation for the wrist: Q = R₁₂₃ᵀ·R·R_Mᵀ must equal
            // Rx(θ₄)·Ry(θ₅)·Rx(θ₆) (axes 4/6 along +X, axis 5 along +Y at
            // zero pose, all in base frame).
            let r123 = glam::DQuat::from_rotation_z(theta1)
                * glam::DQuat::from_rotation_y(theta2 + theta3);
            let q = DMat3::from_quat(
                (r123.inverse() * rot * model.flange_zero.rotation.inverse()).normalize(),
            );
            let q00 = q.x_axis.x;
            let q10 = q.x_axis.y;
            let q20 = q.x_axis.z;
            let q01 = q.y_axis.x;
            let q02 = q.z_axis.x;
            let s5 = (1.0 - q00.clamp(-1.0, 1.0).powi(2)).max(0.0).sqrt();
            if s5 < SINGULAR_EPS {
                // Axes 4 and 6 aligned. θ5 = 0 (or π): only the sum
                // (difference) of θ4 and θ6 is determined; split per seed.
                let theta4 = wrap_angle(seed4);
                let q11 = q.y_axis.y;
                let q21 = q.y_axis.z;
                let combined = q21.atan2(q11);
                let (theta5, theta6) = if q00 > 0.0 {
                    (0.0, wrap_angle(combined - theta4))
                } else {
                    (PI, wrap_angle(theta4 - combined))
                };
                raw.push((true, [theta1, theta2, theta3, theta4, theta5, theta6]));
            } else {
                let t5 = s5.atan2(q00.clamp(-1.0, 1.0));
                let t4 = q10.atan2(-q20);
                let t6 = q01.atan2(q02);
                raw.push((false, [theta1, theta2, theta3, t4, t5, t6]));
                raw.push((
                    false,
                    [
                        theta1,
                        theta2,
                        theta3,
                        wrap_angle(t4 + PI),
                        -t5,
                        wrap_angle(t6 + PI),
                    ],
                ));
            }
        }
    }

    for (singular, joints) in raw {
        // Axes 1, 2, 3 and 5 come out of the geometry within one turn
        // around zero. Where a robot's working range goes further (the
        // IRB 1200's axis 3 reaches −200°), the same posture a whole turn
        // away may be the legal one.
        let [turns1, turns2, turns3, turns5] =
            [0, 1, 2, 4].map(|axis| turn_variants(joints[axis], &model.limits[axis]));
        for theta1 in turns1.into_iter().flatten() {
            for theta2 in turns2.into_iter().flatten() {
                for theta3 in turns3.into_iter().flatten() {
                    for theta5 in turns5.into_iter().flatten() {
                        let candidate = [theta1, theta2, theta3, joints[3], theta5, joints[5]];
                        push_solution(model, &mut out.solutions, singular, candidate);
                    }
                }
            }
        }
    }
    Ok(out)
}

/// The values of one of the axes 1, 2, 3, 5 to try for a raw solution value
/// `v`.
///
/// An axis whose working range stays within ±180° keeps exactly `v`; the
/// limit check that follows accepts or drops it. This matters at the ends:
/// axis 1 comes out as exactly +180° for a wrist centre on the negative X
/// axis, and a shift would add −180° as a second, physically identical
/// solution on a robot whose axis 1 works ±180°.
///
/// An axis whose range goes beyond ±180° gets `v` and `v` one whole turn
/// either way, each only when it lies in the range.
fn turn_variants(v: f64, limit: &JointLimit) -> [Option<f64>; 3] {
    const EPS: f64 = 1e-9;
    if limit.min >= -PI - EPS && limit.max <= PI + EPS {
        return [Some(v), None, None];
    }
    [v, v - TAU, v + TAU].map(|candidate| limit.contains(candidate).then_some(candidate))
}

/// Add `joints` to `solutions` when it is within the model's limits and not
/// already there.
fn push_solution(
    model: &RobotModel,
    solutions: &mut Vec<IkSolution>,
    wrist_singular: bool,
    joints: [f64; 6],
) {
    if !model.within_limits(&joints) {
        return;
    }
    let duplicate = solutions.iter().any(|s| {
        s.joints
            .iter()
            .zip(joints.iter())
            .all(|(a, b)| (a - b).abs() < 1e-7)
    });
    if duplicate {
        return;
    }
    let conf = conf_data(model, &joints).unwrap_or_default();
    solutions.push(IkSolution {
        joints,
        conf,
        wrist_singular,
    });
}

/// All in-limit solutions for a flange pose; singular splits use 0.
///
/// # Errors
///
/// [`IkError::InvalidPose`] when the pose is not a finite rigid transform.
pub fn solve_flange(model: &RobotModel, flange: &Pose) -> Result<IkSolutions, IkError> {
    solve_flange_seeded(model, flange, None)
}

/// Shift `angle` by whole turns toward `seed`, staying within `limit`.
/// Only meaningful for axes whose working range exceeds one turn.
fn unwrap_toward(angle: f64, seed: f64, limit: &JointLimit) -> f64 {
    if limit.max - limit.min <= TAU {
        return angle;
    }
    let base_k = ((seed - angle) / TAU).round();
    let mut best = angle;
    let mut best_dist = f64::INFINITY;
    for dk in [-1.0, 0.0, 1.0] {
        let candidate = angle + (base_k + dk) * TAU;
        if limit.contains(candidate) {
            let dist = (candidate - seed).abs();
            if dist < best_dist {
                best = candidate;
                best_dist = dist;
            }
        }
    }
    if best_dist.is_finite() { best } else { angle }
}

/// The in-limit solution nearest to `seed` (sum of squared joint
/// differences), with axes 4 and 6 unwrapped by whole turns toward the
/// seed. `None` when the pose has no in-limit solution.
///
/// # Errors
///
/// [`IkError::InvalidPose`] when the pose is not a finite rigid transform.
pub fn nearest_to_seed(
    model: &RobotModel,
    flange: &Pose,
    seed: &[f64; 6],
) -> Result<Option<IkSolution>, IkError> {
    let all = solve_flange_seeded(model, flange, Some(seed))?;
    let mut best: Option<IkSolution> = None;
    let mut best_dist = f64::INFINITY;
    for sol in &all.solutions {
        let mut joints = sol.joints;
        for (i, j) in joints.iter_mut().enumerate() {
            *j = unwrap_toward(*j, seed[i], &model.limits[i]);
        }
        let dist: f64 = joints
            .iter()
            .zip(seed.iter())
            .map(|(a, b)| (a - b) * (a - b))
            .sum();
        if dist < best_dist {
            best_dist = dist;
            let conf = conf_data(model, &joints).unwrap_or_default();
            best = Some(IkSolution {
                joints,
                conf,
                wrist_singular: sol.wrist_singular,
            });
        }
    }
    Ok(best)
}

/// How well a solution honors a programmed configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfMatch {
    /// All four `confdata` components match.
    Exact,
    /// The arm configuration (`cfx`) and the axis-1 quadrant match; the
    /// axis-4 or axis-6 quadrant differs.
    Arm,
    /// No in-limit solution has the programmed arm configuration; this is
    /// the solution nearest to the seed.
    Nearest,
}

/// The in-limit solution that honors a programmed configuration: the one
/// whose [`ConfData`] equals `want` (axes 4 and 6 are also tried one whole
/// turn either way, since their quadrant numbers go beyond ±180°), else
/// the closest one in the same arm configuration, else the solution nearest
/// to `seed`. Ties go to the candidate nearest to `seed`. `None` when the
/// pose has no in-limit solution.
///
/// At a singular posture one bit of `cfx` is not defined: axis 5 at 0°
/// (the solver sees exactly 0° up to about 1.5e-8 rad), the arm stretched
/// straight, or the wrist center on the axis-1 line (where `cf1` is free as
/// well). A request made there can name a configuration no solution has;
/// the result is then [`ConfMatch::Nearest`], and only the pose is
/// honored. `tests/ik_conf.rs` stands in each of these places.
///
/// VERIFIED: with configuration control on (the default) "the robot moves
/// to the programmed position with configuration parameters equal or close
/// to the given configuration parameters in the confdata" (3HAC050917-001
/// rev AC §1.54 `ConfJ`, pp. 158–159).
///
/// # Errors
///
/// [`IkError::InvalidPose`] when the pose is not a finite rigid transform.
// ASSUMPTION: A31 — the manual does not define "close"; the order used
// here (same arm configuration with the smallest axis-4/6 quadrant
// difference, then nearest to the seed) is ours (docs/decisions.md). The
// comparison itself rests on A17's cfx mapping.
pub fn solve_with_conf(
    model: &RobotModel,
    flange: &Pose,
    seed: &[f64; 6],
    want: ConfData,
) -> Result<Option<(IkSolution, ConfMatch)>, IkError> {
    let all = solve_flange_seeded(model, flange, Some(seed))?;
    let mut exact: Option<(f64, IkSolution)> = None;
    let mut arm: Option<((i32, f64), IkSolution)> = None;
    for sol in &all.solutions {
        for k4 in [-1.0, 0.0, 1.0] {
            for k6 in [-1.0, 0.0, 1.0] {
                let mut joints = sol.joints;
                joints[3] += k4 * TAU;
                joints[5] += k6 * TAU;
                if !model.limits[3].contains(joints[3]) || !model.limits[5].contains(joints[5]) {
                    continue;
                }
                let Some(conf) = conf_data(model, &joints) else {
                    continue;
                };
                let dist: f64 = joints
                    .iter()
                    .zip(seed.iter())
                    .map(|(a, b)| (a - b) * (a - b))
                    .sum();
                let candidate = IkSolution {
                    joints,
                    conf,
                    wrist_singular: sol.wrist_singular,
                };
                if conf == want {
                    if exact.as_ref().is_none_or(|(d, _)| dist < *d) {
                        exact = Some((dist, candidate));
                    }
                } else if conf.cfx == want.cfx && conf.cf1 == want.cf1 {
                    let off = (conf.cf4 - want.cf4).abs() + (conf.cf6 - want.cf6).abs();
                    let better = arm
                        .as_ref()
                        .is_none_or(|((o, d), _)| off < *o || (off == *o && dist < *d));
                    if better {
                        arm = Some(((off, dist), candidate));
                    }
                }
            }
        }
    }
    if let Some((_, sol)) = exact {
        return Ok(Some((sol, ConfMatch::Exact)));
    }
    if let Some((_, sol)) = arm {
        return Ok(Some((sol, ConfMatch::Arm)));
    }
    Ok(nearest_to_seed(model, flange, seed)?.map(|sol| (sol, ConfMatch::Nearest)))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::fk::flange_pose;
    use crate::model::RobotModel;
    use proptest::prelude::*;
    use station_model::robots;

    fn pose_distance(a: &Pose, b: &Pose) -> (f64, f64) {
        let dt = (a.translation - b.translation).length();
        // The angle through atan2 of the relative rotation. `angle_between`
        // goes through acos, which cannot tell angles below about 1e-8 rad
        // from zero and rounds differently from one platform to the next
        // (it failed this test's 1e-9 rad on aarch64 macOS in CI).
        let rel = a.rotation.inverse() * b.rotation;
        let dq = 2.0 * rel.xyz().length().atan2(rel.w.abs());
        (dt, dq)
    }

    #[test]
    fn a_programmed_configuration_is_honored_from_any_seed() {
        let model = RobotModel::irb4600_40_255();
        // Postures in different arm configurations and wrist quadrants,
        // including axes 4 and 6 beyond half a turn.
        let postures: [[f64; 6]; 4] = [
            [0.3, 0.2, 0.1, 0.4, 0.6, -0.2],
            [-1.2, 0.5, -0.3, -2.0, -0.7, 2.5],
            [0.8, -0.2, 0.4, 3.6, 0.9, -3.4],
            [2.4, 0.3, 0.2, 1.0, -1.1, 0.3],
        ];
        for joints in postures {
            assert!(model.within_limits(&joints), "{joints:?}");
            let flange = flange_pose(&model, &joints);
            let want = conf_data(&model, &joints).unwrap();
            // A seed far from the posture: nearest-to-seed alone would be
            // free to pick another configuration.
            let seed = [0.0, 0.0, 0.0, 0.0, 0.5, 0.0];
            let (sol, matched) = solve_with_conf(&model, &flange, &seed, want)
                .unwrap()
                .unwrap();
            assert_eq!(matched, ConfMatch::Exact, "{joints:?}");
            assert_eq!(sol.conf, want);
            for (a, b) in sol.joints.iter().zip(joints.iter()) {
                assert!((a - b).abs() < 1e-6, "{:?} vs {joints:?}", sol.joints);
            }
            let (dt, dq) = pose_distance(&flange_pose(&model, &sol.joints), &flange);
            assert!(dt < 1e-6 && dq < 1e-9);
        }
    }

    #[test]
    fn an_impossible_configuration_degrades_step_by_step() {
        let model = RobotModel::irb4600_40_255();
        let joints = [0.3, 0.2, 0.1, 0.4, 0.6, -0.2];
        let flange = flange_pose(&model, &joints);
        let real = conf_data(&model, &joints).unwrap();
        // Same arm configuration, an axis-6 quadrant no solution has.
        let odd_wrist = ConfData { cf6: 9, ..real };
        let (sol, matched) = solve_with_conf(&model, &flange, &joints, odd_wrist)
            .unwrap()
            .unwrap();
        assert_eq!(matched, ConfMatch::Arm);
        assert_eq!((sol.conf.cfx, sol.conf.cf1), (real.cfx, real.cf1));
        // An arm configuration that does not exist at all: nearest to seed.
        let no_arm = ConfData { cfx: 99, ..real };
        let (sol, matched) = solve_with_conf(&model, &flange, &joints, no_arm)
            .unwrap()
            .unwrap();
        assert_eq!(matched, ConfMatch::Nearest);
        for (a, b) in sol.joints.iter().zip(joints.iter()) {
            assert!((a - b).abs() < 1e-6);
        }
    }

    #[test]
    fn home_pose_recovered_with_seed() {
        let m = RobotModel::irb4600_40_255();
        let home = [0.0; 6];
        let pose = flange_pose(&m, &home);
        let sol = nearest_to_seed(&m, &pose, &home).unwrap().unwrap();
        for (a, b) in sol.joints.iter().zip(home.iter()) {
            assert!((a - b).abs() < 1e-9, "{:?}", sol.joints);
        }
        // Home has axis 5 at zero: the wrist is singular there.
        assert!(sol.wrist_singular);
        assert_eq!(
            sol.conf,
            ConfData {
                cf1: 0,
                cf4: 0,
                cf6: 0,
                cfx: 0
            }
        );
    }

    #[test]
    fn generic_pose_recovered_exactly() {
        let m = RobotModel::irb4600_40_255();
        let d = f64::to_radians;
        let j = [d(10.0), d(20.0), d(-30.0), d(40.0), d(50.0), d(60.0)];
        let pose = flange_pose(&m, &j);
        let report = solve_flange(&m, &pose).unwrap();
        assert!(report.reachable);
        assert!(report.solutions.len() >= 2, "{}", report.solutions.len());
        for sol in &report.solutions {
            assert!(m.within_limits(&sol.joints));
            let back = flange_pose(&m, &sol.joints);
            let (dt, dq) = pose_distance(&pose, &back);
            assert!(dt < 0.01 && dq < f64::to_radians(0.01), "dt={dt} dq={dq}");
        }
        let sol = nearest_to_seed(&m, &pose, &j).unwrap().unwrap();
        for (a, b) in sol.joints.iter().zip(j.iter()) {
            assert!((a - b).abs() < 1e-6, "{:?}", sol.joints);
        }
        assert!(!sol.wrist_singular);
        // Natural front/elbow-front pose with positive axis 5: cfx = 0.
        assert_eq!(sol.conf.cfx, 0);
    }

    #[test]
    fn axis4_turns_unwrap_toward_seed() {
        let m = RobotModel::irb4600_40_255();
        let d = f64::to_radians;
        // 350° and −10° are the same rotation; the seed asks for the turn.
        let j_turned = [d(5.0), d(30.0), d(-20.0), d(350.0), d(45.0), d(-350.0)];
        let j_wrapped = [d(5.0), d(30.0), d(-20.0), d(-10.0), d(45.0), d(10.0)];
        let pose = flange_pose(&m, &j_wrapped);
        let sol = nearest_to_seed(&m, &pose, &j_turned).unwrap().unwrap();
        assert!((sol.joints[3] - d(350.0)).abs() < 1e-6, "{:?}", sol.joints);
        assert!((sol.joints[5] - d(-350.0)).abs() < 1e-6, "{:?}", sol.joints);
        // Quadrants follow the unwrapped angles (§3.20: quadrants are not
        // bounded to one turn).
        assert_eq!(sol.conf.cf4, 3);
        assert_eq!(sol.conf.cf6, -4);
    }

    #[test]
    fn irb1200_axis3_below_minus_180_is_solved() {
        // The IRB 1200's axis 3 works from +70° down to −200°
        // (3HAC046982-001 rev V p. 56). A posture with axis 3 at −195° is
        // legal; the planar solution for it comes out as +165°, which is
        // the same posture one whole turn away and outside the range.
        let m = RobotModel::from_description(&robots::IRB1200_7_07);
        let d = f64::to_radians;
        // Axis 2 at −90°, off its −100° bound.
        let joints = [0.0, d(-90.0), d(-195.0), 0.0, d(30.0), 0.0];
        assert!(m.within_limits(&joints));
        let flange = flange_pose(&m, &joints);
        let near = |got: &[f64; 6], tol: f64| {
            got.iter()
                .zip(joints.iter())
                .all(|(a, b)| (a - b).abs() < tol)
        };

        let all = solve_flange(&m, &flange).unwrap();
        assert!(all.reachable);
        assert!(
            all.solutions.iter().any(|s| near(&s.joints, 1e-7)),
            "axis 3 at -195° is missing from {:?}",
            all.solutions
        );
        for sol in &all.solutions {
            assert!(m.within_limits(&sol.joints), "{:?}", sol.joints);
            let (dt, dq) = pose_distance(&flange_pose(&m, &sol.joints), &flange);
            assert!(dt < 1e-6 && dq < 1e-9, "{:?}: dt={dt} dq={dq}", sol.joints);
        }

        // The programmed configuration of that posture is honoured from a
        // seed far away from it.
        let want = conf_data(&m, &joints).unwrap();
        let seed = [0.0, 0.0, 0.0, 0.0, 0.5, 0.0];
        let (sol, matched) = solve_with_conf(&m, &flange, &seed, want).unwrap().unwrap();
        assert_eq!(matched, ConfMatch::Exact);
        assert_eq!(sol.conf, want);
        assert!(near(&sol.joints, 1e-6), "{:?}", sol.joints);

        // Seeded with the posture itself, the nearest solution is it.
        let sol = nearest_to_seed(&m, &flange, &joints).unwrap().unwrap();
        assert!(near(&sol.joints, 1e-6), "{:?}", sol.joints);
        assert_eq!(sol.conf, want);
    }

    #[test]
    fn irb4600_solutions_unchanged_on_the_axis1_seam() {
        // A wrist centre exactly on the negative X axis: axis 1 comes out
        // as exactly ±180°, the very end of the IRB 4600's axis-1 range.
        // Shifting such a value by a whole turn would add the other end of
        // the range as a second, physically identical solution; ranges that
        // stay within ±180° must therefore be left alone.
        let m = RobotModel::irb4600_40_255();
        // The flange looks along world −X (a rotation about Y only, so the
        // wrist centre, d6 = 135 behind the flange, has y exactly 0).
        let flange = Pose {
            translation: DVec3::new(-1500.0, 0.0, 1000.0),
            rotation: glam::DQuat::from_rotation_y(-std::f64::consts::FRAC_PI_2),
        };
        let w = flange.translation - 135.0 * (flange.rotation.normalize() * DVec3::Z);
        assert!(w.y == 0.0 && w.x < -1000.0, "wrist centre {w}");

        let all = solve_flange(&m, &flange).unwrap();
        let on_seam = all
            .solutions
            .iter()
            .filter(|s| (s.joints[0].abs() - PI).abs() < 1e-12)
            .count();
        assert!(on_seam > 0, "no solution with axis 1 at ±180°");
        // The counts the solver gave before whole-turn shifts existed.
        assert_eq!((all.solutions.len(), on_seam), SEAM_COUNTS);
        for (i, a) in all.solutions.iter().enumerate() {
            let (dt, dq) = pose_distance(&flange_pose(&m, &a.joints), &flange);
            assert!(dt < 1e-6 && dq < 1e-9, "{:?}: dt={dt} dq={dq}", a.joints);
            for b in &all.solutions[i + 1..] {
                let same_posture = a
                    .joints
                    .iter()
                    .zip(b.joints.iter())
                    .all(|(x, y)| wrap_angle(x - y).abs() < 1e-6);
                assert!(
                    !same_posture,
                    "{:?} and {:?} are the same posture",
                    a.joints, b.joints
                );
            }
        }
    }

    /// (solutions, solutions with axis 1 at ±180°) for the pose of
    /// `irb4600_solutions_unchanged_on_the_axis1_seam`, measured on the
    /// solver as it was before whole-turn shifts. Without the ±180° guard
    /// in `turn_variants` the pair becomes (6, 4).
    const SEAM_COUNTS: (usize, usize) = (4, 2);

    #[test]
    fn out_of_reach_reported() {
        let m = RobotModel::irb4600_40_255();
        let pose = Pose {
            translation: DVec3::new(10_000.0, 0.0, 0.0),
            ..Pose::IDENTITY
        };
        let report = solve_flange(&m, &pose).unwrap();
        assert!(!report.reachable);
        assert!(report.solutions.is_empty());
    }

    #[test]
    fn invalid_pose_rejected() {
        let m = RobotModel::irb4600_40_255();
        let pose = Pose {
            translation: DVec3::new(f64::NAN, 0.0, 0.0),
            ..Pose::IDENTITY
        };
        assert_eq!(solve_flange(&m, &pose), Err(IkError::InvalidPose));
    }

    #[test]
    fn singularity_distance_at_home_is_wrist_zero() {
        let m = RobotModel::irb4600_40_255();
        let home = [0.0; 6];
        let d = singularity_distance(&m, &home).unwrap();
        // Axis 5 at 0°: on the wrist singularity.
        assert_eq!(d.wrist_rad, 0.0);
        // The wrist centre is out in front, far from the axis-1 line, and
        // the arm is bent by the elbow offset χ, not stretched.
        let w = fk::wrist_center(&m, &home).unwrap();
        assert!(d.shoulder_mm > 1000.0, "{d:?}");
        assert!((d.shoulder_mm - w.x.hypot(w.y)).abs() < 1e-9);
        let chi = m.offset_wrist_params().unwrap().chi();
        assert!((d.elbow_rad - chi.abs()).abs() < 1e-12, "{d:?} chi={chi}");
        assert!(d.elbow_rad > 2f64.to_radians());
        // Folded from either side of 0° and from 180°.
        let tilt = f64::to_radians(1.5);
        for a5 in [tilt, -tilt, PI - tilt, -(PI - tilt)] {
            let d = singularity_distance(&m, &[0.0, 0.0, 0.0, 0.0, a5, 0.0]).unwrap();
            assert!((d.wrist_rad - tilt).abs() < 1e-12, "{a5}: {d:?}");
        }
        let limits = SingularityLimits::default();
        assert!(limits.is_near(SingularityKind::Wrist, d.wrist_rad));
        assert!(!limits.is_near(SingularityKind::Shoulder, d.shoulder_mm));
        assert!(!limits.is_near(SingularityKind::Elbow, d.elbow_rad));
        assert!(!limits.is_near(SingularityKind::Wrist, 2f64.to_radians()));
    }

    #[test]
    fn shoulder_distance_is_wrist_centre_radius() {
        let m = RobotModel::irb4600_40_255();
        let postures: [[f64; 6]; 3] = [
            [0.3, 0.2, 0.1, 0.4, 0.6, -0.2],
            [-1.2, 0.5, -0.3, -2.0, -0.7, 2.5],
            [2.4, 0.3, 0.2, 1.0, -1.1, 0.3],
        ];
        for joints in postures {
            let d = singularity_distance(&m, &joints).unwrap();
            let w = fk::wrist_center(&m, &joints).unwrap();
            assert!((d.shoulder_mm - w.x.hypot(w.y)).abs() < 1e-9, "{d:?}");
            // The wrist joints do not move the wrist centre.
            let mut turned = joints;
            turned[3] += 0.7;
            turned[4] -= 0.3;
            turned[5] += 1.1;
            let e = singularity_distance(&m, &turned).unwrap();
            assert!((e.shoulder_mm - d.shoulder_mm).abs() < 1e-9);
        }
        // Axis 2 leaning back far enough brings the wrist centre over the
        // base: the radius crosses zero between two postures, so it is
        // small somewhere in between.
        let lean = |a2: f64| {
            singularity_distance(&m, &[0.0, a2, -1.0, 0.0, 0.5, 0.0])
                .unwrap()
                .shoulder_mm
        };
        let mut lo = -1.5f64;
        let mut hi = 0.5f64;
        let signed = |a2: f64| {
            fk::wrist_center(&m, &[0.0, a2, -1.0, 0.0, 0.5, 0.0])
                .unwrap()
                .x
        };
        assert!(
            signed(lo) * signed(hi) < 0.0,
            "{} {}",
            signed(lo),
            signed(hi)
        );
        for _ in 0..60 {
            let mid = 0.5 * (lo + hi);
            if signed(lo) * signed(mid) <= 0.0 {
                hi = mid;
            } else {
                lo = mid;
            }
        }
        assert!(lean(0.5 * (lo + hi)) < 1e-6, "{}", lean(0.5 * (lo + hi)));
    }

    #[test]
    fn elbow_distance_zero_when_stretched() {
        let m = RobotModel::irb4600_40_255();
        let chi = m.offset_wrist_params().unwrap().chi();
        let joints = [0.3, 0.5, -chi, 0.4, 0.6, -0.2];
        assert!(m.within_limits(&joints));
        let d = singularity_distance(&m, &joints).unwrap();
        assert!(d.elbow_rad < 1e-12, "{d:?}");
        assert_eq!(elbow_nearer_straight(&m, &joints), Some(true));
        // Bent by 0.1 rad either way: 0.1 rad from straight.
        for bend in [0.1, -0.1] {
            let bent = [0.3, 0.5, -chi + bend, 0.4, 0.6, -0.2];
            let d = singularity_distance(&m, &bent).unwrap();
            assert!((d.elbow_rad - 0.1).abs() < 1e-12, "{d:?}");
        }
        // Folded flat counts the same way, from 180°.
        let folded = [0.3, 0.5, PI - chi - 0.05, 0.4, 0.6, -0.2];
        let d = singularity_distance(&m, &folded).unwrap();
        assert!((d.elbow_rad - 0.05).abs() < 1e-12, "{d:?}");
        assert_eq!(elbow_nearer_straight(&m, &folded), Some(false));

        // The solver flags a stretched arm: the arm reaches the wrist centre
        // with one elbow on the generator's side of axis 1. The wrist
        // centre is moved just beyond the stretched reach, inside the
        // solver's 1e-9 reach tolerance, so `cos_c` is clamped to 1 and the
        // elbow angle is 0 exactly whatever the platform's rounding. (Built
        // exactly stretched from joints, `cos_c` could land one bit below
        // 1, and `acos` there is about 1.5e-8, above the 1e-9 test.)
        let p = m.offset_wrist_params().unwrap();
        let (l1, l2) = (p.a2, p.l2());
        let w = fk::wrist_center(&m, &joints).unwrap();
        let shoulder = DVec3::new(p.a1 * joints[0].cos(), p.a1 * joints[0].sin(), p.d1);
        let outward = (w - shoulder).normalize();
        let delta = 5e-10 * l1 * l2 / (l1 + l2);
        let moved = w + delta * outward;
        let (radial, dz) = (moved.x.hypot(moved.y) - p.a1, moved.z - p.d1);
        let cos_c = (radial * radial + dz * dz - l1 * l1 - l2 * l2) / (2.0 * l1 * l2);
        assert!(cos_c > 1.0 + 1e-10 && cos_c < 1.0 + 1e-9, "{cos_c}");
        let mut flange = flange_pose(&m, &joints);
        flange.translation += delta * outward;
        let all = solve_flange(&m, &flange).unwrap();
        assert!(all.reachable && all.elbow_singular, "{all:?}");
        // A bent posture is not flagged.
        let generic = [0.3, 0.5, -chi + 0.3, 0.4, 0.6, -0.2];
        let all = solve_flange(&m, &flange_pose(&m, &generic)).unwrap();
        assert!(!all.elbow_singular, "{all:?}");
    }

    #[test]
    fn quadrants_match_manual_examples() {
        // 3HAC050917-001 §3.20: quadrant 1 is 90°–180°, −1 is −90°–0°.
        assert_eq!(quadrant(f64::to_radians(100.0)), 1);
        assert_eq!(quadrant(f64::to_radians(-10.0)), -1);
        assert_eq!(quadrant(0.0), 0);
        assert_eq!(quadrant(f64::to_radians(89.9)), 0);
        assert_eq!(quadrant(f64::to_radians(370.0)), 4);
        // Floating-point noise just below a boundary counts as on it …
        assert_eq!(quadrant(-1e-12), 0);
        assert_eq!(quadrant(std::f64::consts::FRAC_PI_2 - 1e-12), 1);
        assert_eq!(quadrant(-std::f64::consts::FRAC_PI_2 - 1e-12), -1);
        // … a real angle below it does not.
        assert_eq!(quadrant(f64::to_radians(-0.001)), -1);
        assert_eq!(quadrant(f64::to_radians(89.999)), 0);
    }

    proptest! {
        // M3 acceptance: IK→FK round-trip within 0.01 mm / 0.01°
        // (docs/milestones/m3-kinematics.md). Ranges stay a hair inside the
        // limits so ±180° wrap ties cannot flip a branch.
        #[test]
        fn ik_fk_roundtrip(
            j1 in -179.9f64..179.9,
            j2 in -89.9f64..149.9,
            j3 in -179.9f64..74.9,
            j4 in -399.9f64..399.9,
            j5 in -124.9f64..119.9,
            j6 in -399.9f64..399.9,
        ) {
            let m = RobotModel::irb4600_40_255();
            let joints = [
                j1.to_radians(), j2.to_radians(), j3.to_radians(),
                j4.to_radians(), j5.to_radians(), j6.to_radians(),
            ];
            let pose = flange_pose(&m, &joints);
            let sol = nearest_to_seed(&m, &pose, &joints).unwrap();
            prop_assert!(sol.is_some(), "no solution for {joints:?}");
            let sol = sol.unwrap();
            let back = flange_pose(&m, &sol.joints);
            let (dt, dq) = pose_distance(&pose, &back);
            prop_assert!(dt < 0.01, "translation error {dt} mm");
            prop_assert!(dq < f64::to_radians(0.01), "rotation error {dq} rad");
            // Seeded with the generating joints, the solver returns them.
            for (a, b) in sol.joints.iter().zip(joints.iter()) {
                prop_assert!((a - b).abs() < 1e-6, "{:?} vs {joints:?}", sol.joints);
            }
        }

        // The same round trip for every robot of the catalog
        // (`station_model::robots`): a model, then a posture anywhere in
        // that model's working ranges, 0.1° inside each end.
        #[test]
        fn ik_round_trip_every_catalog_model(
            index in 0..robots::catalog().len(),
            unit in prop::array::uniform6(0.0f64..1.0),
        ) {
            let d = &robots::catalog()[index];
            let m = RobotModel::from_description(d);
            let margin = f64::to_radians(0.1);
            let mut joints = [0.0; 6];
            for (i, joint) in joints.iter_mut().enumerate() {
                let limit = m.limits[i];
                *joint = limit.min + margin + unit[i] * (limit.max - limit.min - 2.0 * margin);
            }
            prop_assert!(m.within_limits(&joints));
            let pose = flange_pose(&m, &joints);
            let sol = nearest_to_seed(&m, &pose, &joints).unwrap();
            prop_assert!(sol.is_some(), "{}: no solution for {joints:?}", d.name);
            let sol = sol.unwrap();
            prop_assert!(m.within_limits(&sol.joints), "{}: {:?}", d.name, sol.joints);
            let back = flange_pose(&m, &sol.joints);
            let (dt, dq) = pose_distance(&pose, &back);
            prop_assert!(dt < 0.01, "{}: translation error {dt} mm", d.name);
            prop_assert!(dq < f64::to_radians(0.01), "{}: rotation error {dq} rad", d.name);
            // Seeded with the generating joints, the solver returns them.
            for (a, b) in sol.joints.iter().zip(joints.iter()) {
                prop_assert!(
                    (a - b).abs() < 1e-6,
                    "{}: {:?} vs {joints:?}",
                    d.name,
                    sol.joints
                );
            }
        }
    }
}
