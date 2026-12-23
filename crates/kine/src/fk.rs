//! Forward kinematics: product of exponentials over base-frame screw axes.
//!
//! With every joint axis given in the base frame at the zero pose
//! ([`crate::model::JointAxis`]), the flange pose is
//! `E₁(θ₁)·E₂(θ₂)·…·E₆(θ₆)·M`, where `Eᵢ` rotates about joint `i`'s line and
//! `M` is the flange pose at zero ([`crate::model::RobotModel::flange_zero`]).
//! No intermediate link frames are needed, which keeps the model data
//! directly checkable against the dimension drawing.

use glam::{DQuat, DVec3};
use station_model::scene::Pose;

use crate::model::{JointAxis, RobotModel};

/// The rigid motion of rotating by `angle` about `axis`'s line.
#[must_use]
pub fn joint_motion(axis: &JointAxis, angle: f64) -> Pose {
    let rotation = DQuat::from_axis_angle(axis.direction, angle);
    Pose {
        translation: axis.anchor - rotation * axis.anchor,
        rotation,
    }
}

/// Cumulative link transforms: entry `i` is `E₁·…·Eᵢ` (entry 0 is the
/// identity, for the base link).
///
/// Entry `i` maps geometry modeled at the zero pose that moves with link `i`
/// (everything between joint `i` and joint `i+1`) into the posed robot, in
/// base-frame coordinates.
#[must_use]
pub fn link_transforms(model: &RobotModel, joints: &[f64; 6]) -> [Pose; 7] {
    let mut out = [Pose::IDENTITY; 7];
    let mut acc = Pose::IDENTITY;
    for (i, (axis, &angle)) in model.joints.iter().zip(joints.iter()).enumerate() {
        acc = acc.compose(joint_motion(axis, angle));
        out[i + 1] = acc;
    }
    out
}

/// Mounting-flange pose in the base frame.
#[must_use]
pub fn flange_pose(model: &RobotModel, joints: &[f64; 6]) -> Pose {
    link_transforms(model, joints)[6].compose(model.flange_zero)
}

/// Wrist-center position in the base frame (offset-spherical-wrist models).
///
/// The wrist center lies on axes 4, 5 and 6, so only joints 1–3 move it.
#[must_use]
pub fn wrist_center(model: &RobotModel, joints: &[f64; 6]) -> Option<DVec3> {
    let p = model.offset_wrist_params()?;
    let w0 = p.wrist_center_zero();
    let t = link_transforms(model, joints);
    Some(t[3].transform_point(w0))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::model::RobotModel;

    fn close(a: DVec3, b: DVec3, tol: f64) -> bool {
        (a - b).length() < tol
    }

    #[test]
    fn zero_pose_flange() {
        let m = RobotModel::irb4600_40_255();
        let f = flange_pose(&m, &[0.0; 6]);
        assert!(close(f.translation, DVec3::new(1580.0, 0.0, 1765.0), 1e-9));
        assert!(close(f.rotation * DVec3::Z, DVec3::X, 1e-12));
    }

    #[test]
    fn axis1_rotates_about_base_z() {
        let m = RobotModel::irb4600_40_255();
        let f = flange_pose(&m, &[f64::to_radians(90.0), 0.0, 0.0, 0.0, 0.0, 0.0]);
        assert!(close(f.translation, DVec3::new(0.0, 1580.0, 1765.0), 1e-9));
    }

    #[test]
    fn axis2_tips_arm_forward() {
        // θ2 = +90°: everything distal of axis 2 rotates about the +Y line
        // through (175, 0, 495); the flange lands at (1445, 0, −910).
        let m = RobotModel::irb4600_40_255();
        let f = flange_pose(&m, &[0.0, f64::to_radians(90.0), 0.0, 0.0, 0.0, 0.0]);
        assert!(close(f.translation, DVec3::new(1445.0, 0.0, -910.0), 1e-9));
    }

    #[test]
    fn axis6_spins_flange_in_place() {
        let m = RobotModel::irb4600_40_255();
        let f = flange_pose(&m, &[0.0, 0.0, 0.0, 0.0, 0.0, f64::to_radians(37.0)]);
        assert!(close(f.translation, DVec3::new(1580.0, 0.0, 1765.0), 1e-9));
        // Flange Z (the axis-6 line) is unchanged by the spin.
        assert!(close(f.rotation * DVec3::Z, DVec3::X, 1e-12));
    }

    #[test]
    fn reach_matches_working_range_table() {
        // Independent cross-check against 3HAC032885-001 rev AK §1.6.2
        // p. 63 (working range of the wrist center, -40/2.55 column).
        let m = RobotModel::irb4600_40_255();
        let p = m.offset_wrist_params().unwrap();
        let chi = p.chi();

        // Dim A = 2872: max wrist-center height — lower arm vertical
        // (θ2 = 0) and elbow segment vertical (θ2+θ3+χ = 0).
        let w = wrist_center(&m, &[0.0, 0.0, -chi, 0.0, 0.0, 0.0]).unwrap();
        assert!((w.z - 2872.0).abs() < 0.5, "dim A, got {}", w.z);

        // Dim F = 2552: max horizontal wrist-center radius — arm stretched
        // horizontally forward (θ2 = 90°, elbow segment horizontal).
        let th2 = f64::to_radians(90.0);
        let w = wrist_center(&m, &[0.0, th2, th2 - chi - th2, 0.0, 0.0, 0.0]).unwrap();
        // θ2 + θ3 + χ = 90° → θ3 = −χ (the elbow segment follows the arm).
        let w2 = wrist_center(&m, &[0.0, th2, -chi, 0.0, 0.0, 0.0]).unwrap();
        assert!(close(w, w2, 1e-9));
        assert!((w.x - 2552.0).abs() < 0.5, "dim F, got {}", w.x);
        assert!(w.z > 400.0 && w.z < 500.0 + 0.5, "dim F height = d1");

        // Dim E = 2202: max radius reaching straight backward at the axis-2
        // limit θ2 = −90° (3HAC032885-001 p. 62).
        let th2 = f64::to_radians(-90.0);
        let w = wrist_center(&m, &[0.0, th2, -chi, 0.0, 0.0, 0.0]).unwrap();
        assert!((w.x + 2202.0).abs() < 0.5, "dim E, got {}", w.x);
    }

    #[test]
    fn wrist_center_fixed_under_wrist_joints() {
        let m = RobotModel::irb4600_40_255();
        let j0 = [0.3, 0.2, -0.4, 0.0, 0.0, 0.0];
        let j1 = [0.3, 0.2, -0.4, 1.1, -0.7, 2.3];
        let w0 = wrist_center(&m, &j0).unwrap();
        let w1 = wrist_center(&m, &j1).unwrap();
        assert!(close(w0, w1, 1e-9));
        // And the flange sits exactly d6 from the wrist center.
        let f = flange_pose(&m, &j1);
        assert!(((f.translation - w1).length() - 135.0).abs() < 1e-9);
    }
}
