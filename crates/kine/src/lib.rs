//! Kinematics, motion generation, and collision checking.
//!
//! # Contract
//!
//! Mathematically correct motion for serial manipulators: forward and inverse
//! kinematics, configuration handling, path interpolation (joint and
//! Cartesian), zone blending, and collision queries against station geometry.
//!
//! Correctness bar: FK/IK consistency is property-tested (`docs/testing.md`);
//! robot kinematic data (link lengths, joint limits) is verified per
//! `docs/references.md` — never invented.
//!
//! This crate is pure math over model data; it holds no station state of its
//! own and performs no I/O on hot paths.
//!
//! UI-agnostic: no rendering or windowing dependency may ever appear here.
//!
//! # Conventions
//!
//! - Lengths in **millimetres**, angles in **radians**, time in **seconds**
//!   (degrees only at boundaries: manuals, RAPID values, UIs).
//! - Poses are [`station_model::scene::Pose`] (translation mm + unit
//!   quaternion), expressed in the **robot base frame**: Z up along axis 1,
//!   X toward the robot's front, origin at the base mounting surface on the
//!   axis-1 axis.
//! - A joint vector `[f64; 6]` lists axes 1–6 in order; the all-zero vector
//!   is the calibration (sync) pose.
//!
//! # M3 status
//!
//! [`model`]: joint axes, limits, speeds, verified TCP acceleration. The
//! robots' numbers are data in the robot catalog,
//! [`station_model::robots`] (IRB 1200-7/0.7 and -5/0.9; IRB 4600-60/2.05,
//! -45/2.05, -40/2.55 and -20/2.50);
//! [`model::RobotModel::from_description`] builds the model of any entry.
//! [`fk`]: product-of-exponentials forward kinematics and per-link poses.
//! [`ik`]: closed-form inverse kinematics (8 branches), RAPID `confdata`,
//! singularity reporting, seed-nearest selection with axis-4/6 turns, and
//! whole-turn shifts for axes whose working range goes beyond ±180°.
//! [`motion`]: synchronized joint moves, chains of joint moves with fly-by
//! points rounded in the joints (assumption A-M3-12), and single-line TCP
//! moves, with trapezoidal speed profiles.
//! [`path`]: multi-segment TCP paths — lines, MoveC arcs, fly-by corner
//! zones with their reorientation zones — time-parameterized with
//! trapezoidal profiles (assumptions A24–A26, A-M3-1 to A-M3-3 and
//! A-M3-13 in `docs/decisions.md`).
//! [`collide`]: the collision geometry — convex polytopes for links and
//! tools, a GJK distance query with the signed-volumes sub-algorithm
//! (upper bound, lower bound and nearest points), and triangle-mesh parts
//! over the mesh's shared BVH (nearest triangle, box query, closedness,
//! inside test); the collision scene with its matrix of checked pairs,
//! the check of one pose, and contact times along a run by conservative
//! advancement, never late (`collide::scene`, `collide::sweep`).

pub mod collide;
pub mod fk;
pub mod ik;
pub mod model;
pub mod motion;
pub mod path;

/// This crate's version as compiled into the binary.
#[must_use]
pub fn crate_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_nonempty() {
        assert!(!super::crate_version().is_empty());
    }
}
