//! The program of SC-M3-13 ("Singularities are reported per move"), shared
//! by the engine scenario (`e2e_scenarios.rs`) and the window check
//! (`ui_headless.rs`): four linear moves, the second near the wrist
//! singularity, the fourth near the shoulder singularity, the first and
//! third far from every singularity. A joint move to each linear move's
//! start keeps the four apart (joint moves are not reported), so a far
//! move never starts where a near one ends.
//!
//! Every target is worked out in the robot's base frame from joint angles
//! (or walked to with the IK, as a linear move does) and checked with
//! `ik::solve_with_conf`, then written in world coordinates through the
//! robot's base, in `wobj0`, with `tool0`: the TCP is the flange.

use glam::{DQuat, DVec3};
use kine::fk;
use kine::ik::{self, ConfData, ConfMatch};
use kine::model::RobotModel;
use station_model::scene::Pose;

/// The targets in program order: (name, flange pose in the base frame,
/// axes there).
pub struct SingularMoves {
    pub targets: Vec<(&'static str, Pose, [f64; 6])>,
}

/// The moves, eight spaces in: a joint move to each linear move's start,
/// the linear moves at v500 with z10 corners, fine at the end.
pub const MOVES: &str = "        MoveJ pM313A0,v1000,fine,tool0;\n\
                         \x20       MoveL pM313A,v500,z10,tool0;\n\
                         \x20       MoveJ pM313B0,v1000,fine,tool0;\n\
                         \x20       MoveL pM313B,v500,z10,tool0;\n\
                         \x20       MoveJ pM313C0,v1000,fine,tool0;\n\
                         \x20       MoveL pM313C,v500,z10,tool0;\n\
                         \x20       MoveJ pM313D0,v1000,fine,tool0;\n\
                         \x20       MoveL pM313D,v500,fine,tool0;\n";

/// A RAPID number: nine decimals, trailing zeros trimmed.
fn num(v: f64) -> String {
    let mut s = format!("{v:.9}");
    while s.contains('.') && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" { "0".to_owned() } else { s }
}

/// A `robtarget` literal: position, orientation scalar first, robot
/// configuration, external axes unused.
fn robtarget(pose: &Pose, conf: ConfData) -> String {
    let (t, q) = (pose.translation, pose.rotation.normalize());
    format!(
        "[[{},{},{}],[{},{},{},{}],[{},{},{},{}],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]]",
        num(t.x),
        num(t.y),
        num(t.z),
        num(q.w),
        num(q.x),
        num(q.y),
        num(q.z),
        conf.cf1,
        conf.cf4,
        conf.cf6,
        conf.cfx,
    )
}

/// Walk the flange in `steps` equal steps along the straight line from
/// `from` to `to` (one orientation), chaining the nearest IK solution from
/// `seed`, as a linear move does. The axes at `to`.
fn walk(model: &RobotModel, seed: [f64; 6], from: Pose, to: Pose, steps: u32) -> [f64; 6] {
    let mut joints = seed;
    for k in 1..=steps {
        let f = f64::from(k) / f64::from(steps);
        let flange = Pose {
            translation: from.translation.lerp(to.translation, f),
            rotation: from.rotation.slerp(to.rotation, f),
        };
        joints = ik::nearest_to_seed(model, &flange, &joints)
            .unwrap()
            .unwrap_or_else(|| panic!("no in-limit solution at step {k} of {steps} toward {to:?}"))
            .joints;
    }
    joints
}

/// The configuration of `joints`, checked: the IK asked for their flange
/// pose in that configuration, from the home posture, gives exactly those
/// axes' configuration and pose back.
fn checked_conf(model: &RobotModel, joints: &[f64; 6]) -> ConfData {
    let flange = fk::flange_pose(model, joints);
    let conf = ik::conf_data(model, joints).unwrap();
    let (sol, matched) = ik::solve_with_conf(model, &flange, &[0.0; 6], conf)
        .unwrap()
        .unwrap_or_else(|| panic!("{flange:?} has no in-limit solution"));
    assert_eq!(matched, ConfMatch::Exact, "{flange:?} in {conf:?}");
    assert!((fk::flange_pose(model, &sol.joints).translation - flange.translation).length() < 1e-6);
    conf
}

/// The wrist centre's distance from the axis-1 line (mm).
fn radial(model: &RobotModel, joints: &[f64; 6]) -> f64 {
    let w = fk::wrist_center(model, joints).unwrap();
    w.x.hypot(w.y)
}

impl SingularMoves {
    /// Work the targets out for `model`.
    pub fn new(model: &RobotModel) -> Self {
        // The tool pointing straight down (flange z along world -z).
        let down = DQuat::from_xyzw(0.0, 1.0, 0.0, 0.0);
        let seed = [0.0, 0.0, 0.0, 0.0, 1.5, 0.0];
        let line = |from: DVec3, to: DVec3, rotation: DQuat, start: [f64; 6]| {
            let (a, b) = (
                Pose {
                    translation: from,
                    rotation,
                },
                Pose {
                    translation: to,
                    rotation,
                },
            );
            let jb = walk(model, start, a, b, 200);
            (a, start, b, jb)
        };
        let solve = |p: DVec3, rotation: DQuat| {
            ik::nearest_to_seed(
                model,
                &Pose {
                    translation: p,
                    rotation,
                },
                &seed,
            )
            .unwrap()
            .unwrap_or_else(|| panic!("{p} is out of reach"))
            .joints
        };

        // A: 600 mm along y in front of the robot, the tool down.
        let a0 = DVec3::new(1200.0, -300.0, 1000.0);
        let (pa0, ja0, pa, ja) = line(a0, a0 + 600.0 * DVec3::Y, down, solve(a0, down));

        // B: the near-singular recipe of docs/plan/m3-tests-motion.md:
        // the posture with axis 5 at 0.5°, its flange pose P, a 200 mm
        // line along x through P with P's orientation.
        let near = [-0.5, 0.0, -0.2, 2.6, 0.5f64.to_radians(), 0.2];
        let mid = fk::flange_pose(model, &near);
        let at = |p: DVec3| Pose {
            translation: p,
            rotation: mid.rotation,
        };
        let (b0, b1) = (
            mid.translation - 100.0 * DVec3::X,
            mid.translation + 100.0 * DVec3::X,
        );
        let jb0 = walk(model, near, mid, at(b0), 100);
        let jb = walk(model, near, mid, at(b1), 100);

        // C: 600 mm along y, higher, the tool down.
        let c0 = DVec3::new(1000.0, -300.0, 1500.0);
        let (pc0, jc0, pc, jc) = line(c0, c0 + 600.0 * DVec3::Y, down, solve(c0, down));

        // D: the wrist centre 30 mm from the axis-1 line at the middle of a
        // 200 mm line, the tool down. With one orientation the wrist centre
        // keeps one offset from the flange (read from A's start); the
        // middle's wrist centre is put at x = 30 mm, y = 0, at the first
        // height (from 1600 mm down, 50 mm steps) where the arm reaches it
        // with axis 5 and the elbow more than 10° from their singular
        // values. The line runs along y, square to the wrist centre's
        // radius, so its middle is its closest point to axis 1.
        let offset = fk::wrist_center(model, &ja0).unwrap() - pa0.translation;
        let clear = |j: &[f64; 6]| {
            ik::singularity_distance(model, j).is_some_and(|d| {
                d.wrist_rad > 10f64.to_radians() && d.elbow_rad > 10f64.to_radians()
            })
        };
        let (dmid, jdm) = (0..=20)
            .find_map(|k| {
                let w = DVec3::new(30.0, 0.0, 1600.0 - 50.0 * f64::from(k));
                let pose = Pose {
                    translation: w - offset,
                    rotation: down,
                };
                let sol = ik::nearest_to_seed(model, &pose, &[0.0, 0.5, 0.5, 0.0, 1.0, 0.0])
                    .ok()
                    .flatten()?;
                clear(&sol.joints).then_some((pose, sol.joints))
            })
            .unwrap_or_else(|| panic!("no height puts the wrist centre 30 mm from axis 1"));
        assert!(
            (radial(model, &jdm) - 30.0).abs() < 1e-6,
            "{}",
            radial(model, &jdm)
        );
        let dat = |p: DVec3| Pose {
            translation: p,
            rotation: down,
        };
        let (d0, d1) = (
            dmid.translation - 100.0 * DVec3::Y,
            dmid.translation + 100.0 * DVec3::Y,
        );
        let jd0 = walk(model, jdm, dmid, dat(d0), 200);
        let jd = walk(model, jdm, dmid, dat(d1), 200);

        let targets = vec![
            ("pM313A0", pa0, ja0),
            ("pM313A", pa, ja),
            ("pM313B0", at(b0), jb0),
            ("pM313B", at(b1), jb),
            ("pM313C0", pc0, jc0),
            ("pM313C", pc, jc),
            ("pM313D0", dat(d0), jd0),
            ("pM313D", dat(d1), jd),
        ];
        Self { targets }
    }

    /// The `CONST robtarget` declarations, four spaces in, in world
    /// coordinates through `base`.
    pub fn decls(&self, model: &RobotModel, base: &Pose) -> String {
        self.targets
            .iter()
            .map(|(name, pose, joints)| {
                format!(
                    "    CONST robtarget {name}:={};\n",
                    robtarget(&base.compose(*pose), checked_conf(model, joints))
                )
            })
            .collect()
    }
}
