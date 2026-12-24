//! M3 acceptance: blended paths never exceed the programmed speed and
//! acceleration limits, and their velocity is continuous.
//!
//! The acceptance line is "Property test: blended paths never exceed
//! programmed speed/acceleration limits (velocity continuity)"
//! (`docs/milestones/m3-kinematics.md`). The paths here are chains of two
//! to five linear and circular moves with fly-by zones and stop points,
//! planned by [`kine::path::plan_path`] for the IRB 4600-40/2.55 with a
//! 200 mm tool, the way the virtual controller plans a queue of `MoveL`
//! and `MoveC` instructions.
//!
//! What is read, and from where. Every check that speaks about the robot
//! is made on the plan's output samples: the joint angles every 4 ms, put
//! through forward kinematics with the tool. Speeds are first differences
//! of those samples and accelerations are second differences. A second
//! difference of a path whose velocity is continuous is a weighted
//! average of its acceleration over the two steps, so it can never read
//! more than the path's largest acceleration; a jump of the velocity
//! reads as the jump divided by one step, far above any bound here. That
//! is how "velocity continuity" is tested. The checks on the planner's
//! own speed profile ([`kine::path::PathPlan::profile`]) come on top.
//!
//! The seven assertions (numbered as in `docs/plan/m3-tests-motion.md`):
//! 1. TCP speed within the programmed speed of the move, on a corner
//!    blend within the smaller of its two moves' (profile and samples);
//! 2. reorientation speed within the programmed one;
//! 3. every axis within its speed limit;
//! 4. acceleration along the path within what the profile says it may
//!    use, and that within the planning acceleration;
//! 5. total TCP acceleration within the planning acceleration and within
//!    the robot's verified maximum;
//! 6. the tool's angular acceleration within the planning value;
//! 7. the path starts at the start joints, ends on the last target, stops
//!    on every stop point and flies by every fly-by point.
//!
//! One departure from the brief: assertion 7's "a fly-by point is passed
//! no closer than 0.2 of its zone radius" cannot hold for a shallow
//! corner, which passes close to its point by geometry; the bound tapers
//! with the corner's turn, and next to an arc it follows the planner's
//! own corner geometry ([`fly_by_bound`]).
//!
//! No region is left out of any assertion. An earlier version of this
//! test found the planner over assertion 6 at fly-by points where the
//! path turns nearly straight back, and left the reorientation zones of
//! such points out until the planner was put right (`kine::path`, where
//! it reads the reorientation per interval). The two cases found then
//! are kept as regression tests
//! (`near_reversal_reproduction_keeps_the_angular_acceleration` and
//! `near_reversal_worst_seen_keeps_the_angular_acceleration`), and every
//! run reports the largest angular acceleration met in those zones.
//!
//! The same assertions run on 96 fixed cases from a seeded generator
//! (`fixed_seed_paths_respect_programmed_limits`, the generator M3-c1 and
//! M3-c2 measured with), and random joint moves are checked against the
//! axis speed and acceleration limits (`joint_moves_respect_axis_limits`).
//!
//! What this proves, and what it does not. The speed limits are the
//! programmed ones (speed data) and the axis limits of the product
//! specification. The acceleration limits are OpenStation's planning
//! values (assumptions A24, A-M3-1 and A-M3-2 in `kine::path`): the test
//! shows that the planner keeps to its own model, not that a controller
//! accelerates like that.
//!
//! Run: `cargo test -p kine --test motion_limits`. `PROPTEST_CASES`
//! changes the number of random cases per property (96 paths and 256
//! joint moves when unset), for a longer local run. A failure prints the
//! smallest failing case and the `PROPTEST_RNG_SEED` that repeats it. Add
//! `-- --nocapture` to see the worst value met per assertion.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stdout
)]

use std::cell::RefCell;
use std::f64::consts::{PI, TAU};
use std::fmt::Debug;
use std::sync::OnceLock;

use glam::{DQuat, DVec3};
use kine::ik;
use kine::model::RobotModel;
use kine::motion::JointMove;
use kine::path::{self, Geometry, PathError, PathOptions, PathPlan, Segment};
use proptest::prelude::*;
use proptest::test_runner::{RngSeed, TestCaseError, TestError, TestRunner};
use station_model::robots;
use station_model::scene::Pose;

/// Output sample spacing of every plan here (s).
const SAMPLE_DT: f64 = 0.004;
/// The tool: its TCP 200 mm out along the flange normal.
const TOOL_Z_MM: f64 = 200.0;
/// The posture the start joints are picked next to (rad).
const START_NEAR: [f64; 6] = [0.0, 0.3, -0.2, 0.0, 0.6, 0.0];
/// Random blended paths per run when `PROPTEST_CASES` is not set.
const DEFAULT_PATH_CASES: u32 = 96;
/// Random joint moves per run when `PROPTEST_CASES` is not set.
const DEFAULT_JOINT_CASES: u32 = 256;
/// Shrinking plans a path per step; this keeps a failure report within
/// about half a minute in a debug build.
const MAX_SHRINK_STEPS: u32 = 256;

/// Moves shorter than this (mm) are left out of the strategy: under
/// 0.01 mm the planner refuses a move inside a chain by design, and under
/// 1 mm it treats it as "almost no TCP position movement"
/// (`kine::path::SMALL_MOVE_MM`), which changes the zones of its two
/// ends. That rule has its own unit tests.
const MIN_MOVE_MM: f64 = 1.0;

/// Reorientation speed of every predefined `vN` speed data: 500°/s.
/// Source: 3HAC050917-001 rev AC §3.75, as held in
/// `virtual_controller::sysdata` ("v5…v7000 are `[N, 500, 5000, 1000]`").
const V_ORI_DEG_S: f64 = 500.0;

/// TCP speeds of the predefined speed data v50 to v2000 (mm/s); same
/// source.
const SPEEDS_MM_S: [f64; 14] = [
    50.0, 60.0, 80.0, 100.0, 150.0, 200.0, 300.0, 400.0, 500.0, 600.0, 800.0, 1000.0, 1500.0,
    2000.0,
];

/// One row of zone data, as far as a robot without external axes uses it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ZoneRow {
    name: &'static str,
    /// `pzone_tcp` (mm); 0 for a stop point.
    tcp_mm: f64,
    /// `pzone_ori` (mm).
    ori_mm: f64,
    /// `zone_ori` (degrees).
    ori_deg: f64,
}

const fn zone(name: &'static str, tcp_mm: f64, ori_mm: f64, ori_deg: f64) -> ZoneRow {
    ZoneRow {
        name,
        tcp_mm,
        ori_mm,
        ori_deg,
    }
}

/// The stop point: "finep ... The remaining components in the zone data
/// are not used" (3HAC050917-001 rev AC §3.102 p. 1826).
const FINE: ZoneRow = zone("fine", 0.0, 0.0, 0.0);

/// `fine` and the predefined fly-by zones z1 to z100 with their
/// reorientation components. Source: the table of 3HAC050917-001 rev AC
/// §3.102 p. 1825 as held in `virtual_controller::sysdata::ZONES` (z50 is
/// 50 mm, 75 mm, 7.5°; z10 is 10 mm, 15 mm, 1.5°).
const ZONES: [ZoneRow; 7] = [
    FINE,
    zone("z1", 1.0, 1.0, 0.1),
    zone("z5", 5.0, 8.0, 0.8),
    zone("z10", 10.0, 15.0, 1.5),
    zone("z20", 20.0, 30.0, 3.0),
    zone("z50", 50.0, 75.0, 7.5),
    zone("z100", 100.0, 150.0, 15.0),
];

// --- Tolerances of the seven assertions -------------------------------

/// Assertions 1 and 2, on samples: 1 % over the programmed speed. A speed
/// read from two samples is a chord over a time step; it cannot exceed the
/// true speed, so the 1 % only has to cover rounding.
const SPEED_TOL: f64 = 1.01;
/// Assertion 3: the planner's last safety net holds every sample step
/// within the axis limit.
const AXIS_SPEED_TOL: f64 = 1.0 + 1e-6;
/// Assertion 5: total TCP acceleration over the planning acceleration.
/// The planner budgets it over 0.5 mm steps of the path, not at every
/// instant.
const TCP_ACCEL_TOL: f64 = 1.10;
/// Assertion 6: the tool's angular acceleration over the planning value.
const ANGULAR_ACCEL_TOL: f64 = 1.15;
/// Assertion 7: a stop point is met within this distance (mm).
const STOP_POINT_TOL_MM: f64 = 0.5;
/// Assertion 7: the last target is met within the milestone's pose
/// tolerance (mm, rad).
const END_TOL_MM: f64 = 0.01;
const END_TOL_RAD: f64 = 0.01 * PI / 180.0;
/// Assertion 7: a fly-by point may be run as a stop only where the path
/// turns straight back, so that its corner's chord is no longer than this
/// (mm; the planner's own test is 1e-9 mm, this leaves room for the
/// test's recomputation of the chord).
const REVERSAL_CHORD_MM: f64 = 1e-6;
/// Assertion 7: a fly-by point between two linear moves that turn by 60°
/// or more is passed no closer than this share of its zone radius …
const FLY_BY_SHARE: f64 = 0.2;
/// … and a shallower corner in proportion to the sine of half its turn
/// (`2 · FLY_BY_SHARE · sin(turn / 2)` of the radius): a path that goes
/// nearly straight through a point cannot stay 0.2 radii away from it
/// ([`fly_by_bound`]).
const FLY_BY_TAPER: f64 = 2.0 * FLY_BY_SHARE;
/// … and next to a circular move, at most this share of how close the
/// planner's own corner geometry comes to the point
/// ([`Run::geometric_clearance`]): an arc can bend back inside the zone,
/// so the corner can pass closer than two lines with the same turn would
/// ([`fly_by_bound`]).
const FLY_BY_GEOMETRY_SHARE: f64 = 0.8;

/// A fly-by point whose two moves turn by more than this (degrees) is a
/// near reversal in a run's report, which names the largest angular
/// acceleration met in the reorientation zones of such points. Nothing
/// is left out there: assertion 6 holds in those zones as everywhere.
///
/// Why they are reported apart. The corner blend of such a point is
/// short (its chord is `2 · radius · cos(turn / 2)`), and its
/// reorientation zone, measured along the moves from the point, is then
/// only a millimetre or two long while the tool still has to make up the
/// turn of both zone edges. The planner once read how fast the turning
/// rate changes there from its 0.5 mm grid alone, too low, and the tool's
/// angular acceleration reached 1.31 times the planning value in
/// [`near_reversal_reproduction_keeps_the_angular_acceleration`] and 1.94
/// times in [`near_reversal_worst_seen_keeps_the_angular_acceleration`];
/// over eight runs of 5 000 random paths, 14 paths had samples over the
/// bound, all at fly-by points that turn by 169.3° to 178.9°. The value
/// is the planner's own (`NEAR_REVERSAL_TURN` in `kine::path`): above it
/// the planner reads the turning from the orientation blend's formula.
const NEAR_REVERSAL_MIN_TURN_DEG: f64 = 150.0;

/// A last sample step shorter than this (s) is left out of the difference
/// checks: the plan's last sample sits at the end time itself, which can
/// fall a rounding error after the sample before it.
const MIN_STEP_S: f64 = 1e-6;

/// Seeds of [`fixed_seed_case`] whose plan is slowed as a whole by an
/// axis speed limit ([`PathPlan::time_scale`] over
/// [`path::RESIDUAL_STRETCH`]). KNOWN OPEN, a planner matter recorded by
/// M3-c1 and not a failure of the seven assertions: the line of seed 71
/// leaves the range of axis 5 and the joint solution jumps to another
/// configuration faster than the planning grid can follow, so the whole
/// path is slowed about 240 times. Every limit still holds (the path is
/// slower, not faster). `fixed_seed_paths_respect_programmed_limits`
/// asserts "no whole-path slow-down" for every seed that is not listed
/// here; take a seed out when the planner refuses or follows such a jump.
const KNOWN_OPEN_WHOLE_PATH_SLOW_DOWN: [u64; 1] = [71];

fn model() -> &'static RobotModel {
    static MODEL: OnceLock<RobotModel> = OnceLock::new();
    MODEL.get_or_init(|| RobotModel::from_description(&robots::IRB4600_40_255))
}

fn tool() -> Pose {
    Pose {
        translation: DVec3::new(0.0, 0.0, TOOL_Z_MM),
        rotation: DQuat::IDENTITY,
    }
}

// --- The generated case ------------------------------------------------

/// One programmed TCP pose: a point in the box in front of the robot and
/// an orientation near "tool pointing down".
#[derive(Clone, Copy, Debug)]
struct Target {
    x: f64,
    y: f64,
    z: f64,
    /// Direction of the tilt axis in the horizontal plane (rad).
    tilt_dir: f64,
    /// Tilt away from straight down (rad, at most 30°).
    tilt: f64,
    /// Spin about the tool's own axis (rad, within ±90°).
    spin: f64,
}

impl Target {
    fn pose(&self) -> Pose {
        let tilt_axis = DVec3::new(self.tilt_dir.cos(), self.tilt_dir.sin(), 0.0);
        Pose {
            translation: DVec3::new(self.x, self.y, self.z),
            rotation: (DQuat::from_rotation_y(PI)
                * DQuat::from_axis_angle(tilt_axis, self.tilt)
                * DQuat::from_rotation_z(self.spin))
            .normalize(),
        }
    }
}

/// How a move gets from the point before it to its own target.
#[derive(Clone, Copy, Debug)]
enum Shape {
    /// `MoveL`.
    Line,
    /// `MoveC`: the circle point lies `offset` mm from the middle of the
    /// chord, square to it, in the direction `angle` about the chord.
    Arc { offset: f64, angle: f64 },
}

/// One move of the chain.
#[derive(Clone, Copy, Debug)]
struct Leg {
    to: Target,
    shape: Shape,
    /// Programmed TCP speed (mm/s).
    v_tcp: f64,
    /// Zone data of the move's target. The last move of a chain always
    /// ends in a stop point, whatever is written here.
    zone: ZoneRow,
}

/// A chain of moves from a start pose.
#[derive(Clone, Debug)]
struct Case {
    start: Target,
    legs: Vec<Leg>,
}

impl Case {
    /// Every move is at least [`MIN_MOVE_MM`] long from point to point.
    fn moves_are_long_enough(&self) -> bool {
        let mut from = self.start.pose().translation;
        self.legs.iter().all(|leg| {
            let to = leg.to.pose().translation;
            let ok = (to - from).length() >= MIN_MOVE_MM;
            from = to;
            ok
        })
    }
}

/// The circle point of an arc: beside the middle of the chord, with the
/// orientation halfway between the two ends.
fn circle_point(from: &Pose, to: &Pose, offset: f64, angle: f64) -> Pose {
    let chord = (to.translation - from.translation).normalize();
    let side = if chord.x.abs() >= 0.9 {
        DVec3::Y
    } else {
        DVec3::X
    };
    let u = chord.cross(side).normalize();
    let w = chord.cross(u);
    Pose {
        translation: from.translation.lerp(to.translation, 0.5)
            + offset * (angle.cos() * u + angle.sin() * w),
        rotation: from.rotation.slerp(to.rotation, 0.5),
    }
}

fn target() -> impl Strategy<Value = Target> {
    (
        900.0f64..=1700.0,
        -600.0f64..=600.0,
        700.0f64..=1500.0,
        0.0f64..TAU,
        0.0f64..=30.0f64.to_radians(),
        -90.0f64.to_radians()..=90.0f64.to_radians(),
    )
        .prop_map(|(x, y, z, tilt_dir, tilt, spin)| Target {
            x,
            y,
            z,
            tilt_dir,
            tilt,
            spin,
        })
}

fn leg() -> impl Strategy<Value = Leg> {
    (
        target(),
        prop_oneof![
            3 => Just(Shape::Line),
            1 => (30.0f64..=150.0, 0.0f64..TAU)
                .prop_map(|(offset, angle)| Shape::Arc { offset, angle }),
        ],
        prop::sample::select(&SPEEDS_MM_S[..]),
        prop::sample::select(&ZONES[..]),
    )
        .prop_map(|(to, shape, v_tcp, zone)| Leg {
            to,
            shape,
            v_tcp,
            zone,
        })
}

/// Two to five moves, lines and arcs, through points of the box
/// x 900–1700, y ±600, z 700–1500 mm (well inside the reach of the
/// IRB 4600-40/2.55), tool down, tilted up to 30° and spun up to ±90°,
/// at v50 to v2000, with `fine` or z1 to z100 at every point.
///
/// Left out by design, because the planner refuses them or handles them
/// by another rule: moves under 1 mm ([`MIN_MOVE_MM`]). An arc here can
/// never have its three points in line or closer than 0.1 mm (the circle
/// point is at least 30 mm off the chord).
fn blended_path() -> impl Strategy<Value = Case> {
    (target(), prop::collection::vec(leg(), 2..=5))
        .prop_map(|(start, mut legs)| {
            if let Some(last) = legs.last_mut() {
                last.zone = FINE;
            }
            Case { start, legs }
        })
        .prop_filter("every move at least 1 mm long", Case::moves_are_long_enough)
}

// --- Fixed-seed cases --------------------------------------------------

/// SplitMix64, the generator behind the fixed-seed cases.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        #[allow(clippy::cast_precision_loss)]
        let unit = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        lo + (hi - lo) * unit
    }

    fn pick(&mut self, n: u64) -> usize {
        usize::try_from(self.next() % n).expect("a small index")
    }

    fn target(&mut self) -> Target {
        Target {
            x: self.range(900.0, 1700.0),
            y: self.range(-600.0, 600.0),
            z: self.range(700.0, 1500.0),
            tilt_dir: self.range(0.0, TAU),
            tilt: self.range(0.0, 30.0f64.to_radians()),
            spin: self.range(-90.0f64.to_radians(), 90.0f64.to_radians()),
        }
    }
}

/// The speeds the fixed-seed cases draw from (v50 to v2000 without v60
/// and v80).
const FIXED_SEED_SPEEDS_MM_S: [f64; 12] = [
    50.0, 100.0, 150.0, 200.0, 300.0, 400.0, 500.0, 600.0, 800.0, 1000.0, 1500.0, 2000.0,
];

/// The case of one seed, by the generator the planner packages measured
/// with (written out in their notes, M3-c1): the same box, orientations,
/// zones and arcs as [`blended_path`], drawn from SplitMix64 in a fixed
/// order. The same inputs on every run and every system, so a change of
/// the planner shows as a change here and not as luck.
fn fixed_seed_case(seed: u64) -> Case {
    let mut rng = SplitMix64(seed);
    let count = 2 + rng.pick(4);
    let start = rng.target();
    let mut legs = Vec::with_capacity(count);
    for i in 0..count {
        let to = rng.target();
        let v_tcp = FIXED_SEED_SPEEDS_MM_S[rng.pick(12)];
        let drawn = ZONES[rng.pick(7)];
        let zone = if i + 1 == count { FINE } else { drawn };
        let shape = if rng.pick(4) == 0 {
            let offset = rng.range(30.0, 150.0);
            let angle = rng.range(0.0, TAU);
            Shape::Arc { offset, angle }
        } else {
            Shape::Line
        };
        legs.push(Leg {
            to,
            shape,
            v_tcp,
            zone,
        });
    }
    Case { start, legs }
}

// --- Planning a case ---------------------------------------------------

/// A planned case with what the checks need.
struct Run {
    /// The programmed TCP poses: the start, then each move's target.
    poses: Vec<Pose>,
    segments: Vec<Segment>,
    /// Zone data per move as planned (the last is `fine`).
    zones: Vec<ZoneRow>,
    start_joints: [f64; 6],
    opts: PathOptions,
    plan: PathPlan,
    /// TCP pose of every output sample: forward kinematics of its joints
    /// with the tool.
    tcp: Vec<Pose>,
    /// Sample time of every output sample (s).
    t: Vec<f64>,
    /// How many samples, counted from the first, the difference checks
    /// use (all, or all but a last one that is too close to the one
    /// before it).
    usable: usize,
}

/// Why a case gave no plan to check.
enum NoPlan {
    /// Outside what the robot can reach or outside its axis ranges: the
    /// case says nothing about the limits and is drawn again.
    OutOfReach(String),
    /// Anything else is a failure of the test.
    Failure(String),
}

fn plan_case(case: &Case) -> Result<Run, NoPlan> {
    let model = model();
    let mut poses = vec![case.start.pose()];
    poses.extend(case.legs.iter().map(|leg| leg.to.pose()));
    let count = case.legs.len();
    let v_ori = V_ORI_DEG_S.to_radians();

    let mut segments = Vec::with_capacity(count);
    let mut zones = Vec::with_capacity(count);
    for (i, leg) in case.legs.iter().enumerate() {
        let (from, to) = (&poses[i], &poses[i + 1]);
        let zone = if i + 1 == count { FINE } else { leg.zone };
        let segment = match leg.shape {
            Shape::Line => Segment::line(from, to, leg.v_tcp, v_ori, zone.tcp_mm),
            Shape::Arc { offset, angle } => {
                let cir = circle_point(from, to, offset, angle);
                match Segment::arc(from, &cir, to, leg.v_tcp, v_ori, zone.tcp_mm) {
                    Ok((segment, flags)) if !flags.collinear => segment,
                    Ok(_) => {
                        return Err(NoPlan::Failure(format!(
                            "move {}: the arc's three points count as in line",
                            i + 1
                        )));
                    }
                    Err(e) => {
                        return Err(NoPlan::Failure(format!("move {}: arc refused: {e}", i + 1)));
                    }
                }
            }
        };
        // The full zone row: the reorientation zone in mm and in degrees.
        segments.push(segment.with_reorientation_zone(zone.ori_mm, zone.ori_deg.to_radians()));
        zones.push(zone);
    }

    let tcp_to_flange = tool().inverse();
    let first_flange = poses[0].compose(tcp_to_flange);
    let start_joints = match ik::nearest_to_seed(model, &first_flange, &START_NEAR) {
        Ok(Some(solution)) => solution.joints,
        Ok(None) => {
            return Err(NoPlan::OutOfReach(
                "the start pose has no solution within the axis ranges".to_owned(),
            ));
        }
        Err(e) => return Err(NoPlan::Failure(format!("start pose: {e}"))),
    };

    let mut opts = PathOptions::new(model, SAMPLE_DT);
    opts.tcp_to_flange = tcp_to_flange;
    opts.keep_profile = true;
    let plan = match path::plan_path(model, start_joints, &segments, &opts) {
        Ok(plan) => plan,
        Err(e @ (PathError::Unreachable { .. } | PathError::NoInLimitSolution { .. })) => {
            return Err(NoPlan::OutOfReach(format!("{e:?}")));
        }
        Err(e) => return Err(NoPlan::Failure(format!("plan refused: {e:?} ({e})"))),
    };

    let tcp: Vec<Pose> = plan
        .samples
        .iter()
        .map(|s| path::tcp_pose(model, &s.joints, &tcp_to_flange))
        .collect();
    let t: Vec<f64> = plan.samples.iter().map(|s| s.t).collect();
    let mut usable = t.len();
    if usable >= 2 && t[usable - 1] - t[usable - 2] < MIN_STEP_S {
        usable -= 1;
    }
    Ok(Run {
        poses,
        segments,
        zones,
        start_joints,
        opts,
        plan,
        tcp,
        t,
        usable,
    })
}

// --- What a run of cases met --------------------------------------------

/// The worst value met per assertion over a run of cases, each as a
/// share of its bound (1 = at the bound), and what the cases were.
#[derive(Clone, Debug, Default)]
struct Met {
    planned: u32,
    out_of_reach: u32,
    samples: usize,
    /// Sum of the planned durations (s).
    duration: f64,
    profile_speed: f64,
    tcp_speed: f64,
    ori_speed: f64,
    axis_speed: f64,
    path_accel: f64,
    tcp_accel: f64,
    tcp_accel_of_verified: f64,
    angular_accel: f64,
    /// Largest distance from the last target (mm) and from a stop point.
    end_mm: f64,
    stop_mm: f64,
    stop_points: u32,
    /// Fly-by points between two linear moves, and the smallest distance
    /// they were passed at as a share of the bound (over 1 = clear).
    line_corners: u32,
    line_corner_clearance: f64,
    /// The same for fly-by points with a circular move on either side.
    arc_corners: u32,
    arc_corner_clearance: f64,
    /// … and the smallest distance as a share of how close their planned
    /// geometry comes ([`Run::geometric_clearance`]).
    arc_corner_of_geometry: f64,
    /// Fly-by points where the path turns by more than
    /// [`NEAR_REVERSAL_MIN_TURN_DEG`], the largest turn among them
    /// (degrees), and the largest angular acceleration met in their
    /// reorientation zones as a share of the planning value (part of
    /// assertion 6 like every other sample).
    near_reversals: u32,
    near_reversal_turn_max: f64,
    near_reversal_angular: f64,
    /// Zones the planner ran as a stop.
    zones_as_stops: u32,
    /// Plans slowed as a whole by an axis limit, and the largest factor.
    slowed_as_a_whole: u32,
    time_scale: f64,
}

impl Met {
    fn new() -> Self {
        Self {
            line_corner_clearance: f64::INFINITY,
            arc_corner_clearance: f64::INFINITY,
            arc_corner_of_geometry: f64::INFINITY,
            time_scale: 1.0,
            ..Self::default()
        }
    }

    fn report(&self, what: &str) {
        println!(
            "{what}: {} planned, {} out of reach, {} samples, {:.1} s of path",
            self.planned, self.out_of_reach, self.samples, self.duration
        );
        println!(
            "  worst, as a share of each bound: 1 profile speed {:.6}, TCP speed {:.6}; \
             2 reorientation speed {:.6}; 3 axis speed {:.6}; 4 acceleration along the path {:.6}; \
             5 TCP acceleration {:.6} of planning, {:.6} of the verified maximum; \
             6 angular acceleration {:.6}",
            self.profile_speed,
            self.tcp_speed,
            self.ori_speed,
            self.axis_speed,
            self.path_accel,
            self.tcp_accel,
            self.tcp_accel_of_verified,
            self.angular_accel
        );
        println!(
            "  7: last target within {:.2e} mm; {} stop points within {:.4} mm; \
             {} fly-by points between lines, closest at {:.3} of the bound; \
             {} with an arc, closest at {:.3} of the bound and {:.3} of their planned \
             geometry; {} zones run as stops",
            self.end_mm,
            self.stop_points,
            self.stop_mm,
            self.line_corners,
            self.line_corner_clearance,
            self.arc_corners,
            self.arc_corner_clearance,
            self.arc_corner_of_geometry,
            self.zones_as_stops
        );
        println!(
            "  slowed as a whole by an axis limit: {} (largest factor {:.3}); \
             near reversals: {} fly-by points turning more than {NEAR_REVERSAL_MIN_TURN_DEG}° \
             (up to {:.1}°), angular acceleration in their reorientation zones at most {:.6} \
             of the planning value",
            self.slowed_as_a_whole,
            self.time_scale,
            self.near_reversals,
            self.near_reversal_turn_max,
            self.near_reversal_angular
        );
    }
}

fn raise(slot: &mut f64, value: f64) {
    if value > *slot {
        *slot = value;
    }
}

fn lower(slot: &mut f64, value: f64) {
    if value < *slot {
        *slot = value;
    }
}

// --- The checks ----------------------------------------------------------

/// The rotation that takes orientation `a` to `b`, as a rotation vector
/// in the base frame (rad). Unlike an arc-cosine of the dot product this
/// keeps full precision near zero.
fn turn_between(a: DQuat, b: DQuat) -> DVec3 {
    let mut d = (b * a.inverse()).normalize();
    if d.w < 0.0 {
        d = -d;
    }
    let v = d.xyz();
    let n = v.length();
    if n < 1e-300 {
        return DVec3::ZERO;
    }
    v * (2.0 * n.atan2(d.w) / n)
}

/// Distance from `point` to the stretch from `a` to `b`.
fn distance_to_stretch(point: DVec3, a: DVec3, b: DVec3) -> f64 {
    let ab = b - a;
    let len_sq = ab.length_squared();
    let along = if len_sq > 0.0 {
        ((point - a).dot(ab) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a + ab * along - point).length()
}

/// Closest distance (mm) between `point` and the polyline through
/// `count + 1` points `at(0 / count)` … `at(count / count)` of a curve.
/// The polyline cuts across the curve's bends, so this can read a little
/// under the curve's own distance, never far over it.
fn closest_on_curve(point: DVec3, count: u32, at: impl Fn(f64) -> DVec3) -> f64 {
    let mut best = f64::INFINITY;
    let mut prev = at(0.0);
    for k in 1..=count {
        let next = at(f64::from(k) / f64::from(count));
        best = best.min(distance_to_stretch(point, prev, next));
        prev = next;
    }
    best
}

/// Simpson panels of [`Blend::length`]: the planner's own arc-length table
/// has 64 cells, each one Simpson panel (`kine::path`, A26).
const BLEND_PANELS: u32 = 64;

/// The planner's corner blend at a fly-by point, rebuilt from its
/// definition (A26 in `kine::path`): a cubic Hermite curve from the point
/// `radius` before the fly-by point along the move in, `p0`, to the point
/// `radius` after it along the move out, `p2`, whose end tangents are the
/// two moves' unit tangents there times the chord `|p2 − p0|`.
#[derive(Clone, Copy, Debug)]
struct Blend {
    p0: DVec3,
    m0: DVec3,
    p2: DVec3,
    m2: DVec3,
}

/// Where a corner blend lies on the plan ([`Run::corner_spans`]).
#[derive(Clone, Copy, Debug)]
struct CornerSpan {
    /// Path length of the corner's middle (mm) and half its length.
    middle: f64,
    half: f64,
    /// Times (s) of the first and the last profile point on the corner.
    from_t: f64,
    to_t: f64,
    /// The smaller programmed speed of the corner's two moves (mm/s).
    smaller: f64,
}

impl Blend {
    fn point(&self, w: f64) -> DVec3 {
        let (w2, w3) = (w * w, w * w * w);
        self.p0 * (2.0 * w3 - 3.0 * w2 + 1.0)
            + self.m0 * (w3 - 2.0 * w2 + w)
            + self.p2 * (-2.0 * w3 + 3.0 * w2)
            + self.m2 * (w3 - w2)
    }

    fn derivative(&self, w: f64) -> DVec3 {
        let w2 = w * w;
        (self.p2 - self.p0) * (6.0 * (w - w2))
            + self.m0 * (3.0 * w2 - 4.0 * w + 1.0)
            + self.m2 * (3.0 * w2 - 2.0 * w)
    }

    /// Path length of the blend (mm), by Simpson's rule over the same
    /// panels as the planner's table.
    fn length(&self) -> f64 {
        let h = 1.0 / f64::from(BLEND_PANELS);
        let speed = |w: f64| self.derivative(w).length();
        (0..BLEND_PANELS)
            .map(|j| {
                let a = f64::from(j) * h;
                h / 6.0 * (speed(a) + 4.0 * speed(a + 0.5 * h) + speed(a + h))
            })
            .sum()
    }
}

impl Run {
    fn moves(&self) -> usize {
        self.segments.len()
    }

    /// The zone of the point after move `i` (0-based) as the planner
    /// uses it: at most half of each of its two moves (A26 in
    /// `kine::path`). The strategy has no move under 1 mm, so the
    /// planner's "almost no movement" rule never shrinks it.
    fn zone_radius(&self, i: usize) -> f64 {
        self.zones[i]
            .tcp_mm
            .min(self.segments[i].geometry.length() / 2.0)
            .min(self.segments[i + 1].geometry.length() / 2.0)
    }

    /// How far the path turns at the point after move `i`: the angle
    /// between the two moves' tangents there (rad).
    fn turn_at(&self, i: usize) -> f64 {
        self.segments[i]
            .geometry
            .tangent(1.0)
            .angle_between(self.segments[i + 1].geometry.tangent(0.0))
    }

    /// The fly-by points where the path turns by more than
    /// [`NEAR_REVERSAL_MIN_TURN_DEG`] (the point after move `i`, for each
    /// `i` returned): blended points only, not stop points or zones run
    /// as stops.
    fn near_reversals(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.moves() - 1).filter(|&i| {
            self.zones[i].tcp_mm > 0.0
                && !self.plan.stop_after[i]
                && self.turn_at(i) > NEAR_REVERSAL_MIN_TURN_DEG.to_radians()
        })
    }

    /// `Some(turn)` when sample `j` lies within the reorientation zone of
    /// a near reversal ([`Run::near_reversals`]), with that point's turn
    /// in degrees (the largest, should two hold it). The zone reaches at
    /// most `pzone_ori` (and at least the position zone) along each move
    /// from the point, and a straight distance is never longer than the
    /// way along a move.
    fn reversal_turn_near(&self, j: usize) -> Option<f64> {
        let p = self.tcp[j].translation;
        self.near_reversals()
            .filter(|&i| {
                (p - self.poses[i + 1].translation).length()
                    <= self.zones[i].ori_mm.max(self.zone_radius(i))
            })
            .map(|i| self.turn_at(i).to_degrees())
            .reduce(f64::max)
    }

    /// Chord of the corner blend after move `i`: from the zone's edge on
    /// the way in to its edge on the way out (mm).
    fn corner_chord(&self, i: usize) -> f64 {
        let radius = self.zone_radius(i);
        let (before, after) = (&self.segments[i].geometry, &self.segments[i + 1].geometry);
        let p0 = before.point(1.0 - radius / before.length());
        let p2 = after.point(radius / after.length());
        (p2 - p0).length()
    }

    /// The corner blend after move `i` as the planner builds it, or `None`
    /// where the point is a stop point or a zone run as a stop.
    fn blend(&self, i: usize) -> Option<Blend> {
        if self.zones[i].tcp_mm == 0.0 || self.plan.stop_after[i] {
            return None;
        }
        let radius = self.zone_radius(i);
        let (before, after) = (&self.segments[i].geometry, &self.segments[i + 1].geometry);
        let (u_in, u_out) = (1.0 - radius / before.length(), radius / after.length());
        let (p0, p2) = (before.point(u_in), after.point(u_out));
        let chord = (p2 - p0).length();
        (chord > REVERSAL_CHORD_MM).then(|| Blend {
            p0,
            m0: before.tangent(u_in) * chord,
            p2,
            m2: after.tangent(u_out) * chord,
        })
    }

    /// How close the planner's own geometry comes to the fly-by point
    /// after move `i` (mm): the smallest distance from the point to the
    /// blend there, to the moves on both sides outside it and to the
    /// blends at their other ends. That is a superset of the path between
    /// the times [`Run::check_endpoints`] searches, so the sampled path
    /// can come no closer than this, short of the cut across a bend
    /// between two samples (at most `a · dt² / 8` with `a` the TCP
    /// acceleration, about 0.03 mm here).
    fn geometric_clearance(&self, i: usize) -> f64 {
        let point = self.poses[i + 1].translation;
        let radius = self.zone_radius(i);
        let (before, after) = (&self.segments[i].geometry, &self.segments[i + 1].geometry);
        let u_in = 1.0 - radius / before.length();
        let u_out = radius / after.length();
        let mut best = closest_on_curve(point, 2048, |w| before.point(w * u_in)).min(
            closest_on_curve(point, 2048, |w| after.point(u_out + w * (1.0 - u_out))),
        );
        let neighbours = [Some(i), i.checked_sub(1), Some(i + 1)];
        for k in neighbours.into_iter().flatten() {
            if let Some(blend) = (k + 1 < self.moves()).then(|| self.blend(k)).flatten() {
                best = best.min(closest_on_curve(point, 1024, |w| blend.point(w)));
            }
        }
        best
    }

    /// Per fly-by point, the time span (s) the TCP spends on its corner
    /// blend and the smaller programmed speed of its two moves. The plan
    /// puts the end of a move's time span ([`PathPlan::seg_end_times`])
    /// at the middle of its corner by path length, so the corner covers
    /// half its length on each side of that profile point. `None` for a
    /// stop.
    fn corner_spans(&self) -> Vec<Option<CornerSpan>> {
        let profile = &self.plan.profile;
        (0..self.moves() - 1)
            .map(|i| {
                let blend = self.blend(i)?;
                let apex_t = self.plan.seg_end_times[i];
                let slack_t = 1e-9 * apex_t.max(1.0);
                let k = profile
                    .iter()
                    .position(|p| (p.t - apex_t).abs() <= slack_t)?;
                let middle = profile[k].s;
                // Rounding room only: the planner sums the same Simpson
                // panels into its path lengths.
                let half = 0.5 * blend.length() + 1e-11 * middle.max(1.0);
                let first = profile.iter().position(|p| p.s >= middle - half)?;
                let last = profile.iter().rposition(|p| p.s <= middle + half)?;
                Some(CornerSpan {
                    middle,
                    half,
                    from_t: profile[first].t,
                    to_t: profile[last].t,
                    smaller: self.segments[i].v_tcp.min(self.segments[i + 1].v_tcp),
                })
            })
            .collect()
    }

    /// The move (0-based) whose time span holds `t`. A span ends where
    /// the path reaches the move's stop point or the middle of its corner
    /// ([`PathPlan::seg_end_times`]).
    fn move_at(&self, t: f64) -> usize {
        self.plan
            .seg_end_times
            .partition_point(|end| *end <= t)
            .min(self.moves() - 1)
    }

    /// The same for the end of a time step: a step that ends exactly on a
    /// span's end still belongs to that move.
    fn move_ending_at(&self, t: f64) -> usize {
        self.plan
            .seg_end_times
            .partition_point(|end| *end < t)
            .min(self.moves() - 1)
    }

    /// The largest programmed TCP speed among the moves the step from
    /// `from` to `to` (s) touches: one move, or two for a step across the
    /// middle of a corner.
    fn programmed_speed(&self, from: f64, to: f64) -> f64 {
        (self.move_at(from)..=self.move_ending_at(to))
            .map(|i| self.segments[i].v_tcp)
            .fold(0.0, f64::max)
    }

    /// The programmed TCP speed that holds for the step from `from` to
    /// `to` (s): the smaller speed of a corner's two moves for a step that
    /// lies on that corner's blend, otherwise [`Run::programmed_speed`].
    fn programmed_speed_on(&self, spans: &[Option<CornerSpan>], from: f64, to: f64) -> f64 {
        let slack = 1e-9 * to.max(1.0);
        spans
            .iter()
            .flatten()
            .find(|span| from >= span.from_t - slack && to <= span.to_t + slack)
            .map_or_else(|| self.programmed_speed(from, to), |span| span.smaller)
    }

    /// Closest distance (mm) between `point` and the sampled TCP path
    /// between the times `from` and `to`, the samples joined by straight
    /// stretches.
    fn closest_approach(&self, point: DVec3, from: f64, to: f64) -> f64 {
        let mut best = f64::INFINITY;
        for j in 0..self.t.len() - 1 {
            if self.t[j + 1] < from || self.t[j] > to {
                continue;
            }
            best = best.min(distance_to_stretch(
                point,
                self.tcp[j].translation,
                self.tcp[j + 1].translation,
            ));
        }
        best
    }

    /// Assertions 1 (profile part) and 4, on the planner's own profile.
    fn check_profile(&self, met: &mut Met) -> Result<(), TestCaseError> {
        let profile = &self.plan.profile;
        let a_tcp = self.opts.a_tcp;
        prop_assert!(
            profile.len() >= 2,
            "the plan kept no speed profile ({} points)",
            profile.len()
        );
        for (k, pair) in profile.windows(2).enumerate() {
            let (here, next) = (&pair[0], &pair[1]);
            let step = next.s - here.s;
            prop_assert!(
                step > 0.0 && next.t > here.t,
                "profile point {k}: path length and time must rise (s {} to {}, t {} to {})",
                here.s,
                next.s,
                here.t,
                next.t
            );
            let on_move = self.move_at(0.5 * (here.t + next.t));
            let programmed = self.segments[on_move].v_tcp;
            // 1: the cap of the stretch is within the programmed speed of
            // its move, and the speed at both of its ends is within the
            // cap.
            prop_assert!(
                here.cap <= programmed * (1.0 + 1e-12),
                "profile point {k} (s = {:.3} mm, move {}): speed cap {} mm/s is over the \
                 programmed {programmed} mm/s",
                here.s,
                on_move + 1,
                here.cap
            );
            for (which, v) in [("start", here.v), ("end", next.v)] {
                raise(&mut met.profile_speed, v / here.cap);
                prop_assert!(
                    v <= here.cap * (1.0 + 1e-9),
                    "profile point {k} (s = {:.3} mm, move {}): planned speed {v} mm/s at the \
                     {which} of the stretch is over its cap {} mm/s ({:?})",
                    here.s,
                    on_move + 1,
                    here.cap,
                    here.limit
                );
            }
            // 4: the acceleration along the path is within what the
            // stretch may use, and that is within the planning value.
            prop_assert!(
                here.a_t_max <= a_tcp * (1.0 + 1e-12),
                "profile point {k} (s = {:.3} mm): the stretch may use {} mm/s² along the \
                 path, over the planning acceleration {a_tcp} mm/s²",
                here.s,
                here.a_t_max
            );
            let along = (next.v * next.v - here.v * here.v).abs() / (2.0 * step);
            if here.a_t_max > 0.0 {
                raise(&mut met.path_accel, along / here.a_t_max);
            }
            prop_assert!(
                along <= here.a_t_max * (1.0 + 1e-6) + 1e-9 * a_tcp,
                "profile point {k} (s = {:.3} mm, move {}): {along} mm/s² along the path \
                 (speed {} to {} mm/s over {step} mm) is over the {} mm/s² the stretch may use",
                here.s,
                on_move + 1,
                here.v,
                next.v,
                here.a_t_max
            );
        }

        // 1, at a corner: its speed cap is the smaller programmed speed of
        // the two moves it joins, over the whole blend ([`Run::corner_spans`]:
        // half the blend's path length on each side of its middle).
        let spans = self.corner_spans();
        for (i, span) in spans.iter().enumerate() {
            if self.blend(i).is_none() {
                continue;
            }
            let Some(span) = span else {
                return Err(TestCaseError::fail(format!(
                    "no profile point at the middle of the corner after move {} (t = {} s)",
                    i + 1,
                    self.plan.seg_end_times[i]
                )));
            };
            let (middle, half, smaller) = (span.middle, span.half, span.smaller);
            let on_corner = profile
                .windows(2)
                .enumerate()
                .filter(|(_, pair)| pair[0].s >= middle - half && pair[1].s <= middle + half)
                .map(|(m, _)| m);
            let mut checked = 0usize;
            for m in on_corner {
                checked += 1;
                prop_assert!(
                    profile[m].cap <= smaller * (1.0 + 1e-12),
                    "corner after move {} (s = {:.3} mm, its middle at {middle:.3} mm, half its \
                     length {half:.3} mm): speed cap {} mm/s is over {smaller} mm/s, the smaller \
                     programmed speed of the two moves",
                    i + 1,
                    profile[m].s,
                    profile[m].cap
                );
            }
            prop_assert!(
                checked >= 1,
                "corner after move {}: only {checked} profile stretches found on it",
                i + 1
            );
        }
        Ok(())
    }

    /// Assertions 1 (sample part), 2, 3, 5 and 6, on the output samples.
    fn check_samples(&self, met: &mut Met) -> Result<(), TestCaseError> {
        let model = model();
        let n = self.usable;
        let v_ori = V_ORI_DEG_S.to_radians();
        let a_tcp = self.opts.a_tcp;
        let a_ori = self.opts.a_ori;
        prop_assert!(n >= 2, "a path of {} usable samples", n);
        let spans = self.corner_spans();

        // Per step: its length in time, the TCP velocity and the tool's
        // angular velocity over it.
        let mut step_s = Vec::with_capacity(n - 1);
        let mut velocity = Vec::with_capacity(n - 1);
        let mut turning = Vec::with_capacity(n - 1);
        for j in 0..n - 1 {
            let h = self.t[j + 1] - self.t[j];
            prop_assert!(
                h > 0.0,
                "sample times must rise: {} then {} (samples {j}, {})",
                self.t[j],
                self.t[j + 1],
                j + 1
            );
            let at = || {
                format!(
                    "between samples {j} and {} (t = {:.4} s, move {})",
                    j + 1,
                    self.t[j],
                    self.move_at(self.t[j]) + 1
                )
            };
            let v = (self.tcp[j + 1].translation - self.tcp[j].translation) / h;
            let w = turn_between(self.tcp[j].rotation, self.tcp[j + 1].rotation) / h;

            // 1: programmed TCP speed (on a corner blend, the smaller of
            // its two moves').
            let programmed = self.programmed_speed_on(&spans, self.t[j], self.t[j + 1]);
            raise(&mut met.tcp_speed, v.length() / programmed);
            prop_assert!(
                v.length() <= programmed * SPEED_TOL,
                "TCP speed {} mm/s {} is over the programmed {programmed} mm/s",
                v.length(),
                at()
            );
            // 2: programmed reorientation speed.
            raise(&mut met.ori_speed, w.length() / v_ori);
            prop_assert!(
                w.length() <= v_ori * SPEED_TOL,
                "reorientation speed {}°/s {} is over the programmed {V_ORI_DEG_S}°/s",
                w.length().to_degrees(),
                at()
            );
            // 3: axis speeds.
            for axis in 0..6 {
                let speed = (self.plan.samples[j + 1].joints[axis]
                    - self.plan.samples[j].joints[axis])
                    .abs()
                    / h;
                let limit = model.limits[axis].max_speed;
                raise(&mut met.axis_speed, speed / limit);
                prop_assert!(
                    speed <= limit * AXIS_SPEED_TOL,
                    "axis {} turns at {}°/s {}, over its limit {}°/s",
                    axis + 1,
                    speed.to_degrees(),
                    at(),
                    limit.to_degrees()
                );
            }
            step_s.push(h);
            velocity.push(v);
            turning.push(w);
        }

        // 5 and 6: accelerations from two steps next to each other. What
        // 6 reads in the reorientation zone of a near reversal is also
        // kept apart for the report.
        let mut has_near_reversal = false;
        for i in self.near_reversals() {
            has_near_reversal = true;
            met.near_reversals += 1;
            raise(
                &mut met.near_reversal_turn_max,
                self.turn_at(i).to_degrees(),
            );
        }
        for j in 1..n - 1 {
            let mean_step = 0.5 * (step_s[j - 1] + step_s[j]);
            let at = || {
                format!(
                    "around sample {j} (t = {:.4} s, move {})",
                    self.t[j],
                    self.move_at(self.t[j]) + 1
                )
            };
            let accel = ((velocity[j] - velocity[j - 1]) / mean_step).length();
            raise(&mut met.tcp_accel, accel / a_tcp);
            raise(&mut met.tcp_accel_of_verified, accel / model.max_tcp_accel);
            prop_assert!(
                accel <= a_tcp * TCP_ACCEL_TOL,
                "TCP acceleration {accel} mm/s² {} is over {TCP_ACCEL_TOL} × the planning \
                 acceleration {a_tcp} mm/s² (TCP velocity {:?} then {:?} mm/s)",
                at(),
                velocity[j - 1],
                velocity[j]
            );
            prop_assert!(
                accel <= model.max_tcp_accel,
                "TCP acceleration {accel} mm/s² {} is over the robot's maximum {} mm/s²",
                at(),
                model.max_tcp_accel
            );
            let angular = ((turning[j] - turning[j - 1]) / mean_step).length();
            if has_near_reversal && self.reversal_turn_near(j).is_some() {
                raise(&mut met.near_reversal_angular, angular / a_ori);
            }
            raise(&mut met.angular_accel, angular / a_ori);
            prop_assert!(
                angular <= a_ori * ANGULAR_ACCEL_TOL,
                "angular acceleration {angular} rad/s² {} is over {ANGULAR_ACCEL_TOL} × the \
                 planning value {a_ori} rad/s² (turning rate {:?} then {:?} rad/s)",
                at(),
                turning[j - 1],
                turning[j]
            );
        }
        Ok(())
    }

    /// Assertion 7: where the path starts, ends, stops and flies by.
    fn check_endpoints(&self, met: &mut Met) -> Result<(), TestCaseError> {
        let moves = self.moves();
        let plan = &self.plan;
        prop_assert_eq!(plan.seg_end_times.len(), moves);
        prop_assert_eq!(plan.stop_after.len(), moves);
        prop_assert!(plan.stop_after[moves - 1], "a path ends in a stop");

        // The first sample is the start posture, at time 0.
        let first = &plan.samples[0];
        let off = first
            .joints
            .iter()
            .zip(&self.start_joints)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f64::max);
        prop_assert!(
            first.t == 0.0 && off <= 1e-9,
            "the path starts {off} rad from the start joints, at t = {}",
            first.t
        );

        // The last sample is on the last target.
        let last = self.tcp[self.tcp.len() - 1];
        let goal = self.poses[moves];
        let d_mm = (last.translation - goal.translation).length();
        let d_rad = turn_between(last.rotation, goal.rotation).length();
        raise(&mut met.end_mm, d_mm);
        prop_assert!(
            d_mm <= END_TOL_MM && d_rad <= END_TOL_RAD,
            "the path ends {d_mm} mm and {d_rad} rad from the last target"
        );

        // Every point between two moves.
        for i in 0..moves - 1 {
            let point = self.poses[i + 1].translation;
            let from = if i == 0 {
                0.0
            } else {
                plan.seg_end_times[i - 1]
            };
            let to = plan.seg_end_times[i + 1];
            let closest = self.closest_approach(point, from, to);
            let zone = self.zones[i];
            if zone.tcp_mm == 0.0 {
                // A stop point is attained.
                met.stop_points += 1;
                raise(&mut met.stop_mm, closest);
                prop_assert!(
                    plan.stop_after[i],
                    "the stop point after move {} is not planned as a stop",
                    i + 1
                );
                prop_assert!(
                    closest <= STOP_POINT_TOL_MM,
                    "the stop point after move {} is missed by {closest} mm",
                    i + 1
                );
                continue;
            }
            if plan.stop_after[i] {
                // A zone the planner ran as a stop. It may do that only
                // where the path turns straight back on itself, so the
                // corner has no length (A-M3-13 in `kine::path`, which
                // also has the unit tests of where it stops then).
                met.zones_as_stops += 1;
                let chord = self.corner_chord(i);
                prop_assert!(
                    chord <= REVERSAL_CHORD_MM,
                    "the {} point after move {} is run as a stop, but the path does not turn \
                     straight back there (it turns {:.3}°, corner chord {chord} mm)",
                    zone.name,
                    i + 1,
                    self.turn_at(i).to_degrees()
                );
                continue;
            }
            // A fly-by point: "the programmed position is never attained.
            // Instead, the direction of motion is changed before the
            // position is reached" (3HAC050917-001 rev AC §3.102 p. 1822).
            let radius = self.zone_radius(i);
            let turn = self.turn_at(i);
            let lines = matches!(self.segments[i].geometry, Geometry::Line { .. })
                && matches!(self.segments[i + 1].geometry, Geometry::Line { .. });
            let geometric = (!lines).then(|| self.geometric_clearance(i));
            let bound = fly_by_bound(radius, turn, geometric);
            let clearance = if bound > 0.0 {
                closest / bound
            } else {
                f64::INFINITY
            };
            if let Some(g) = geometric {
                met.arc_corners += 1;
                lower(&mut met.arc_corner_clearance, clearance);
                if g > 0.0 {
                    lower(&mut met.arc_corner_of_geometry, closest / g);
                }
            } else {
                met.line_corners += 1;
                lower(&mut met.line_corner_clearance, clearance);
            }
            prop_assert!(
                closest > bound,
                "the {} fly-by point after move {} is passed at {closest} mm; a corner that \
                 turns {:.1}° with a zone of {radius} mm must stay {bound} mm away (its \
                 planned geometry comes to {} mm)",
                zone.name,
                i + 1,
                turn.to_degrees(),
                geometric.map_or_else(|| "-".to_owned(), |g| g.to_string())
            );
        }
        Ok(())
    }
}

/// How far a fly-by point must stay from the path (mm), for a zone of
/// `radius` mm on a corner whose two moves turn by `turn` (rad).
///
/// The planner's corner (A26 in `kine::path`) is a cubic from the point
/// `radius` before the fly-by point to the point `radius` after it, with
/// end tangents as long as its chord. Between two lines that turn by θ it
/// passes the point at `radius · sin(θ/2) · (1 − cos(θ/2)/2)` (at its
/// middle): about 0.46 radii at 90° and only half a radius times
/// `sin(θ/2)` for a shallow corner, so no fixed share of the radius holds
/// for every corner. The bound is `radius · min(0.2, 0.4 · sin(θ/2))`:
/// four fifths of the planner's distance for a shallow corner, and the
/// brief's 0.2 radii from 60° on.
///
/// Next to a circular move θ is the angle between the two moves' tangents
/// at the point, and no bound from θ alone holds: inside the zone the arc
/// can bend back toward the line's direction, so the corner's end on the
/// arc can lie close to the line through the point and the corner passes
/// near it whatever θ is ([`fly_by_next_to_an_arc_that_bends_back`]).
/// There the bound is the smaller of the line value and
/// [`FLY_BY_GEOMETRY_SHARE`] of `geometric`, how close the planner's own
/// corner geometry comes to the point ([`Run::geometric_clearance`]): the
/// sampled path follows that geometry, so the test asks that it does so
/// within a fifth, and that the point is never attained.
fn fly_by_bound(radius: f64, turn: f64, geometric: Option<f64>) -> f64 {
    let lines = radius * FLY_BY_SHARE.min(FLY_BY_TAPER * (turn / 2.0).sin());
    geometric.map_or(lines, |g| lines.min(FLY_BY_GEOMETRY_SHARE * g))
}

/// What a checked case reports back.
struct Checked {
    time_scale: f64,
}

/// Plans a case and makes the seven assertions on it. `Err` is a reject
/// when the case is out of reach, a failure otherwise.
fn check_blended_path(case: &Case, met: &RefCell<Met>) -> Result<Checked, TestCaseError> {
    let run = match plan_case(case) {
        Ok(run) => run,
        Err(NoPlan::OutOfReach(why)) => {
            met.borrow_mut().out_of_reach += 1;
            return Err(TestCaseError::reject(why));
        }
        Err(NoPlan::Failure(why)) => return Err(TestCaseError::fail(why)),
    };
    let mut met = met.borrow_mut();
    met.planned += 1;
    met.samples += run.t.len();
    met.duration += run.plan.duration;
    raise(&mut met.time_scale, run.plan.time_scale);
    if run.plan.time_scale > path::RESIDUAL_STRETCH {
        met.slowed_as_a_whole += 1;
    }
    run.check_profile(&mut met)?;
    run.check_samples(&mut met)?;
    run.check_endpoints(&mut met)?;
    Ok(Checked {
        time_scale: run.plan.time_scale,
    })
}

// --- Running a property --------------------------------------------------

/// A seed for a run that names none: the clock, mixed with the
/// property's name so two properties started together differ.
fn fresh_seed(name: &str) -> u64 {
    let clock = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in name.bytes().chain(clock.to_le_bytes()) {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Runs `test` over cases drawn from `strategy`: `PROPTEST_CASES` cases
/// (or `default_cases`), from the seed in `PROPTEST_RNG_SEED` (or a
/// fresh one). A failure names the smallest failing case and how to
/// repeat the run.
fn run_property<S>(
    name: &str,
    default_cases: u32,
    strategy: &S,
    test: impl Fn(S::Value) -> Result<(), TestCaseError>,
) where
    S: Strategy,
    S::Value: Debug,
{
    // An explicit case count replaces proptest's own reading of
    // PROPTEST_CASES, so the variable is read here.
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default_cases);
    let seed = match ProptestConfig::default().rng_seed {
        RngSeed::Fixed(seed) => seed,
        RngSeed::Random => fresh_seed(name),
    };
    let mut runner = TestRunner::new(ProptestConfig {
        cases,
        rng_seed: RngSeed::Fixed(seed),
        max_shrink_iters: MAX_SHRINK_STEPS,
        // A failure prints its smallest input and its seed; no regression
        // file is written beside the sources.
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    let repeat = format!("repeat with PROPTEST_RNG_SEED={seed} PROPTEST_CASES={cases}");
    match runner.run(strategy, test) {
        Ok(()) => {}
        Err(TestError::Fail(why, case)) => {
            panic!("{name}: {why}\nsmallest failing case: {case:#?}\n{repeat}")
        }
        Err(TestError::Abort(why)) => panic!("{name}: gave up: {why}\n{repeat}"),
    }
}

/// The acceptance property: for random blended paths, the seven
/// assertions of the module comment hold.
#[test]
fn blended_paths_respect_programmed_limits() {
    let met = RefCell::new(Met::new());
    run_property(
        "blended_paths_respect_programmed_limits",
        DEFAULT_PATH_CASES,
        &blended_path(),
        |case| check_blended_path(&case, &met).map(|_| ()),
    );
    let met = met.into_inner();
    met.report("random blended paths");
    // The box is meant to be well inside the robot's reach. If many cases
    // fall outside, the run says little: make the box smaller.
    assert!(
        met.out_of_reach * 10 <= met.planned + 50,
        "{} of {} cases were out of reach: the strategy's box is too large",
        met.out_of_reach,
        met.planned + met.out_of_reach
    );
}

/// The same assertions on 96 fixed cases, the same on every run and
/// every system, plus one more: no plan is slowed as a whole by an axis
/// speed limit, except the seeds listed as known open.
#[test]
fn fixed_seed_paths_respect_programmed_limits() {
    let met = RefCell::new(Met::new());
    let mut failures = Vec::new();
    for seed in 1..=96u64 {
        let case = fixed_seed_case(seed);
        assert!(
            case.moves_are_long_enough(),
            "seed {seed}: a move under {MIN_MOVE_MM} mm"
        );
        match check_blended_path(&case, &met) {
            Ok(checked) => {
                if checked.time_scale > path::RESIDUAL_STRETCH
                    && !KNOWN_OPEN_WHOLE_PATH_SLOW_DOWN.contains(&seed)
                {
                    failures.push(format!(
                        "seed {seed}: the whole path is slowed {} times by an axis speed limit",
                        checked.time_scale
                    ));
                }
            }
            Err(TestCaseError::Reject(_)) => {}
            Err(TestCaseError::Fail(why)) => failures.push(format!("seed {seed}: {why}")),
        }
    }
    let met = met.into_inner();
    met.report("fixed-seed blended paths");
    assert!(
        failures.is_empty(),
        "{} of 96 fixed-seed paths fail:\n{}",
        failures.len(),
        failures.join("\n")
    );
    // Every one of these cases is within reach; a case that stops being
    // planned would silently stop being checked.
    assert_eq!(
        (met.planned, met.out_of_reach),
        (96, 0),
        "fixed-seed cases planned / out of reach"
    );
}

/// The smallest case found of the planner exceeding assertion 6 at a
/// near reversal ([`NEAR_REVERSAL_MIN_TURN_DEG`]): the shrunk failure of
/// a 3 000-case run of `blended_paths_respect_programmed_limits`
/// (`PROPTEST_RNG_SEED=17236560706213122840 PROPTEST_CASES=3000`) on the
/// planner as it was then. A 384 mm `MoveL` at v50 into a z5 point, then
/// a 308 mm `MoveC` at v50 to a stop point; the path turns about 173° at
/// the z5 point. The tool's angular acceleration read 1.310 times the
/// planning value there; it now has to stay within assertion 6's bound,
/// with the other six assertions.
#[test]
fn near_reversal_reproduction_keeps_the_angular_acceleration() {
    let start = Target {
        x: 1_627.150_426_791_983_4,
        y: 421.960_777_585_537_36,
        z: 1_314.765_863_868_164_2,
        tilt_dir: 3.273_473_110_445_844,
        tilt: 0.227_179_915_887_754_74,
        spin: -0.674_071_165_432_363_3,
    };
    let b = Target {
        x: 1_580.365_643_952_693_5,
        y: 489.688_574_328_198_85,
        z: 939.227_336_919_962_6,
        tilt_dir: 0.0,
        tilt: 0.298_644_527_099_840_7,
        spin: -1.422_487_419_087_848,
    };
    let c = Target {
        x: 1_604.819_224_622_417_6,
        y: 363.606_206_184_323_64,
        z: 855.333_998_939_222,
        tilt_dir: 0.0,
        tilt: 0.0,
        spin: 0.0,
    };
    let case = Case {
        start,
        legs: vec![
            Leg {
                to: b,
                shape: Shape::Line,
                v_tcp: 50.0,
                zone: ZONES[2],
            },
            Leg {
                to: c,
                shape: Shape::Arc {
                    offset: 107.309_381_014_395_46,
                    angle: 6.201_453_663_390_311,
                },
                v_tcp: 50.0,
                zone: FINE,
            },
        ],
    };
    check_near_reversal_case("near reversal, smallest case", &case, 0);
}

/// The case with the largest excess seen at a near reversal: from a
/// 5 000-case release run of `blended_paths_respect_programmed_limits`
/// (`PROPTEST_RNG_SEED=8 PROPTEST_CASES=5000`) on the planner as it was
/// then, not shrunk. Five moves; the tool's angular acceleration read
/// 1.935 times the planning value next to the z10 point after the first
/// move (a `MoveC` at v1500), where the path turns about 175°. It now has
/// to stay within assertion 6's bound, with the other six assertions.
#[test]
fn near_reversal_worst_seen_keeps_the_angular_acceleration() {
    let target = |x, y, z, tilt_dir, tilt, spin| Target {
        x,
        y,
        z,
        tilt_dir,
        tilt,
        spin,
    };
    let leg = |to, shape, v_tcp, zone| Leg {
        to,
        shape,
        v_tcp,
        zone,
    };
    let case = Case {
        start: target(
            1_371.348_115_798_916,
            267.321_233_246_478_1,
            929.772_787_033_179,
            4.207_072_471_372_504,
            0.001_103_205_531_009_992_4,
            1.101_240_992_708_353,
        ),
        legs: vec![
            leg(
                target(
                    1_227.220_598_068_572_6,
                    170.990_389_137_073_72,
                    840.382_574_045_218_6,
                    2.454_378_810_378_328_6,
                    0.399_600_057_725_838_7,
                    0.857_758_860_205_469_8,
                ),
                Shape::Arc {
                    offset: 86.608_467_400_260_4,
                    angle: 5.690_206_235_277_268,
                },
                1500.0,
                ZONES[3],
            ),
            leg(
                target(
                    1_567.217_965_599_429_4,
                    -317.437_540_649_481_4,
                    1_109.726_105_184_290_6,
                    6.245_326_529_576_916,
                    0.275_306_163_405_864_83,
                    -1.569_349_384_829_280_8,
                ),
                Shape::Line,
                150.0,
                FINE,
            ),
            leg(
                target(
                    1_198.931_008_821_335_1,
                    -173.395_655_022_464_58,
                    1_062.441_166_287_964_5,
                    3.517_656_791_926_522,
                    0.252_740_693_237_249_96,
                    -1.275_504_141_206_889_3,
                ),
                Shape::Line,
                200.0,
                ZONES[5],
            ),
            leg(
                target(
                    1_221.144_803_915_474_8,
                    -389.306_023_293_553_6,
                    708.023_040_784_491_1,
                    4.955_932_928_971_432,
                    0.297_873_864_308_662_1,
                    0.056_824_269_008_529_826,
                ),
                Shape::Line,
                100.0,
                ZONES[2],
            ),
            leg(
                target(
                    1_536.132_338_297_985,
                    75.582_681_110_582_6,
                    1_097.291_261_972_973_2,
                    4.495_845_096_654_282,
                    0.502_652_570_229_617,
                    -0.749_029_280_681_723_8,
                ),
                Shape::Line,
                80.0,
                FINE,
            ),
        ],
    };
    check_near_reversal_case("near reversal, worst seen", &case, 0);
}

/// Plans a case whose fly-by point after move `after_move` (0-based) is
/// a near reversal and checks that the tool's angular acceleration stays
/// within assertion 6's bound, over the whole path and in that point's
/// reorientation zone, and that the case passes all seven assertions.
fn check_near_reversal_case(what: &str, case: &Case, after_move: usize) {
    assert!(case.moves_are_long_enough());
    let run = match plan_case(case) {
        Ok(run) => run,
        Err(NoPlan::OutOfReach(why) | NoPlan::Failure(why)) => {
            panic!("{what}: the case no longer plans: {why}")
        }
    };
    // The case is still what it is kept for: a blended fly-by point (not
    // one run as a stop) where the path turns nearly straight back.
    assert!(
        run.near_reversals().any(|i| i == after_move),
        "{what}: the point after move {} is no longer a blended near reversal (turn {:.1}°, \
         run as a stop: {})",
        after_move + 1,
        run.turn_at(after_move).to_degrees(),
        run.plan.stop_after[after_move]
    );

    // The largest angular acceleration over the whole path and in the
    // reorientation zones of its near reversals.
    let n = run.usable;
    let turning: Vec<DVec3> = (0..n - 1)
        .map(|j| {
            turn_between(run.tcp[j].rotation, run.tcp[j + 1].rotation) / (run.t[j + 1] - run.t[j])
        })
        .collect();
    let (mut worst, mut worst_at, mut in_zone, mut zone_samples) = (0.0f64, 0, 0.0f64, 0u32);
    for j in 1..n - 1 {
        let mean_step = 0.5 * (run.t[j + 1] - run.t[j - 1]);
        let angular = ((turning[j] - turning[j - 1]) / mean_step).length();
        if angular > worst {
            (worst, worst_at) = (angular, j);
        }
        if run.reversal_turn_near(j).is_some() {
            in_zone = in_zone.max(angular);
            zone_samples += 1;
        }
    }
    let a_ori = run.opts.a_ori;
    println!(
        "{what}: the path turns {:.1}° at the fly-by point; angular acceleration at most {:.3} \
         of the planning value in its reorientation zone ({zone_samples} samples) and {:.3} \
         over the whole path (at t = {:.4} s)",
        run.turn_at(after_move).to_degrees(),
        in_zone / a_ori,
        worst / a_ori,
        run.t[worst_at]
    );
    assert!(
        zone_samples >= 3,
        "{what}: only {zone_samples} samples in the reorientation zone"
    );
    assert!(
        worst <= a_ori * ANGULAR_ACCEL_TOL,
        "{what}: angular acceleration {} of the planning value at t = {} s is over \
         {ANGULAR_ACCEL_TOL}",
        worst / a_ori,
        run.t[worst_at]
    );

    // And every assertion, as for any other path.
    let met = RefCell::new(Met::new());
    if let Err(why) = check_blended_path(case, &met) {
        panic!("{what}: {why}");
    }
}

/// A z100 fly-by point between a `MoveC` whose arc bends back inside the
/// zone and a `MoveL`: the tangents turn by about 22° at the point, but
/// the corner's end on the arc lies close to the line through the point,
/// so the planner's corner passes it at about 1.4 mm. Found by a search
/// of the A26 geometry alone (two million random line/arc corners) for
/// the corner that comes closest compared with the bound an earlier
/// version of this test took from the turn (half the line value,
/// 3.8 mm here): that bound was not sound, and the random property
/// failed on such a case now and then. The bound next to an arc now
/// follows the planned geometry ([`fly_by_bound`]); this case passes
/// every assertion with it.
#[test]
fn fly_by_next_to_an_arc_that_bends_back() {
    let case = Case {
        start: Target {
            x: 1_612.251_862_099_467_4,
            y: -11.251_834_592_171_008,
            z: 829.074_797_960_902,
            tilt_dir: 2.288_658_540_821_034_5,
            tilt: 0.330_189_150_135_780_5,
            spin: -0.881_035_432_611_892_9,
        },
        legs: vec![
            Leg {
                to: Target {
                    x: 1_600.804_648_822_42,
                    y: -8.929_669_153_719_26,
                    z: 786.297_913_375_662_6,
                    tilt_dir: 0.757_792_805_451_631_9,
                    tilt: 0.476_437_304_443_838_4,
                    spin: -1.229_123_313_977_599_4,
                },
                shape: Shape::Arc {
                    offset: 106.452_203_108_452_57,
                    angle: 4.251_597_104_882_802,
                },
                v_tcp: 100.0,
                zone: ZONES[6],
            },
            Leg {
                to: Target {
                    x: 1_282.569_365_544_207_4,
                    y: -269.123_938_678_193,
                    z: 1_385.975_272_274_298_5,
                    tilt_dir: 1.648_786_877_751_549_5,
                    tilt: 0.397_008_130_403_091_4,
                    spin: -0.642_261_959_944_537,
                },
                shape: Shape::Line,
                v_tcp: 100.0,
                zone: FINE,
            },
        ],
    };
    assert!(case.moves_are_long_enough());
    let run = match plan_case(&case) {
        Ok(run) => run,
        Err(NoPlan::OutOfReach(why) | NoPlan::Failure(why)) => {
            panic!("the case no longer plans: {why}")
        }
    };
    assert!(!run.plan.stop_after[0], "the z100 point is blended");
    let (radius, turn) = (run.zone_radius(0), run.turn_at(0));
    let geometric = run.geometric_clearance(0);
    let closest = run.closest_approach(run.poses[1].translation, 0.0, run.plan.seg_end_times[1]);
    let from_turn = 0.5 * radius * FLY_BY_SHARE.min(FLY_BY_TAPER * (turn / 2.0).sin());
    println!(
        "fly-by next to an arc that bends back: zone {radius} mm, turn {:.1}°, passed at \
         {closest:.3} mm, its planned geometry at {geometric:.3} mm, the earlier bound from the \
         turn {from_turn:.3} mm",
        turn.to_degrees()
    );
    // The planned geometry itself comes closer than a bound from the turn
    // alone, and the sampled path follows it.
    assert!(
        geometric < from_turn && closest < from_turn,
        "this case no longer shows the corner passing closer than the turn suggests"
    );
    assert!(
        closest > FLY_BY_GEOMETRY_SHARE * geometric && closest > 0.0,
        "the path ({closest} mm) does not follow its planned corner ({geometric} mm)"
    );
    let met = RefCell::new(Met::new());
    if let Err(why) = check_blended_path(&case, &met) {
        panic!("{why}");
    }
}

// --- Joint moves -----------------------------------------------------------

/// A joint move between two postures within the axis ranges.
#[derive(Clone, Debug)]
struct JointCase {
    from: [f64; 6],
    to: [f64; 6],
    /// Speed override, a share of the axis speed limits.
    speed_scale: f64,
    /// The move is slowed to this many times its own duration (1 = not).
    stretch: f64,
}

fn joint_move() -> impl Strategy<Value = JointCase> {
    let posture = || {
        prop::array::uniform6(0.0f64..=1.0).prop_map(|unit| {
            let m = model();
            std::array::from_fn(|i| {
                let l = m.limits[i];
                l.min + unit[i] * (l.max - l.min)
            })
        })
    };
    (
        posture(),
        posture(),
        0.05f64..=1.0,
        prop_oneof![Just(1.0f64), 1.0f64..=3.0],
    )
        .prop_map(|(from, to, speed_scale, stretch)| JointCase {
            from,
            to,
            speed_scale,
            stretch,
        })
}

/// Largest axis speed and acceleration of a sampled joint move, each as
/// a share of its bound, and where.
fn check_joint_move(case: &JointCase, worst: &RefCell<(f64, f64)>) -> Result<(), TestCaseError> {
    let m = model();
    let planned = JointMove::plan(m, case.from, case.to, case.speed_scale);
    let Ok(own) = planned else {
        return Err(TestCaseError::fail(format!("plan refused: {planned:?}")));
    };
    let mv = own.stretched_to(own.duration * case.stretch);
    prop_assert!(
        (mv.duration - own.duration * case.stretch).abs() <= 1e-12 * mv.duration.max(1.0),
        "stretched to {} s, asked for {} s",
        mv.duration,
        own.duration * case.stretch
    );

    // Samples every 4 ms and one at the end, as the virtual controller
    // plays a joint move (a move to where the robot stands has one).
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let steps = ((mv.duration / SAMPLE_DT).ceil() as usize).max(1);
    let mut t: Vec<f64> = (0..steps)
        .map(|j| {
            #[allow(clippy::cast_precision_loss)]
            let at = j as f64 * SAMPLE_DT;
            at
        })
        .collect();
    if mv.duration - t.last().copied().unwrap_or(0.0) >= MIN_STEP_S {
        t.push(mv.duration);
    }
    let q: Vec<[f64; 6]> = t.iter().map(|at| mv.sample(*at)).collect();

    // It starts and ends where it was told to.
    for axis in 0..6 {
        prop_assert!(
            (q[0][axis] - case.from[axis]).abs() <= 1e-12
                && (mv.sample(mv.duration)[axis] - case.to[axis]).abs() <= 1e-12,
            "axis {}: the move runs from {} to {}, asked from {} to {}",
            axis + 1,
            q[0][axis],
            mv.sample(mv.duration)[axis],
            case.from[axis],
            case.to[axis]
        );
    }

    let mut worst_speed: f64 = 0.0;
    let mut worst_accel: f64 = 0.0;
    for axis in 0..6 {
        let speed_limit = m.limits[axis].max_speed * case.speed_scale;
        let accel_limit = m.axis_accel(axis);
        let mut before: Option<(f64, f64)> = None;
        for j in 0..q.len() - 1 {
            let h = t[j + 1] - t[j];
            let speed = (q[j + 1][axis] - q[j][axis]) / h;
            worst_speed = worst_speed.max(speed.abs() / speed_limit);
            prop_assert!(
                speed.abs() <= speed_limit * (1.0 + 1e-6),
                "axis {} turns at {}°/s at t = {:.4} s, over {}°/s ({} of its limit)",
                axis + 1,
                speed.abs().to_degrees(),
                t[j],
                speed_limit.to_degrees(),
                case.speed_scale
            );
            if let Some((h_before, speed_before)) = before {
                let accel = (speed - speed_before).abs() / (0.5 * (h + h_before));
                worst_accel = worst_accel.max(accel / accel_limit);
                prop_assert!(
                    accel <= accel_limit * 1.02,
                    "axis {} accelerates at {}°/s² at t = {:.4} s, over its {}°/s²",
                    axis + 1,
                    accel.to_degrees(),
                    t[j],
                    accel_limit.to_degrees()
                );
            }
            before = Some((h, speed));
        }
    }

    // A move that is not slowed down uses what it is allowed: the axis
    // that shapes it accelerates at its limit from the start. (Without
    // this, a planner that crawls would pass every bound above.) Three
    // samples lie inside the first ramp when the move lasts six steps.
    if case.stretch == 1.0 && own.duration >= 6.0 * SAMPLE_DT {
        prop_assert!(
            worst_accel >= 0.98,
            "no axis comes near its acceleration: the most is {worst_accel} of the limit"
        );
    }
    let mut worst = worst.borrow_mut();
    worst.0 = worst.0.max(worst_speed);
    worst.1 = worst.1.max(worst_accel);
    Ok(())
}

/// Random joint moves keep every axis within its speed limit (times the
/// speed override) and within its acceleration, read from the samples.
#[test]
fn joint_moves_respect_axis_limits() {
    let worst = RefCell::new((0.0, 0.0));
    run_property(
        "joint_moves_respect_axis_limits",
        DEFAULT_JOINT_CASES,
        &joint_move(),
        |case| check_joint_move(&case, &worst),
    );
    let (speed, accel) = worst.into_inner();
    println!(
        "random joint moves: worst axis speed {speed:.6} of the limit, worst axis acceleration \
         {accel:.6} of the limit"
    );
}
