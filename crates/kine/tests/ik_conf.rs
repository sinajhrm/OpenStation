//! M3 acceptance: inverse kinematics honours the requested configuration,
//! for every robot of the catalogue.
//!
//! The acceptance line is "Proptest: for random reachable targets,
//! `IK → FK` reproduces the target within 0.01 mm / 0.01° honoring the
//! requested configuration" (`docs/milestones/m3-kinematics.md`). The unit
//! proptests in `kine::ik` seed the solver with the generating joints, so
//! the nearest solution is the right one whatever the configuration. Here
//! the solver is seeded with an unrelated posture and told the
//! configuration, with a tool on the flange, the way a `MoveJ` to a
//! `robtarget` asks for it.
//!
//! What this proves, and what it does not: the solver
//! ([`ik::solve_with_conf`]) and the configuration numbering
//! ([`ik::conf_data`]) agree with each other for every posture a catalogue
//! robot can take. It does not prove that the numbering of `cfx` is ABB's:
//! that mapping is assumption A17 (the manual defines it in figures) and
//! stays open until a controller settles it.
//!
//! Run: `cargo test -p kine --test ik_conf`. `PROPTEST_CASES` changes the
//! number of cases per property (4096 when unset), for a longer local run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::f64::consts::{PI, TAU};
use std::sync::OnceLock;

use glam::{DQuat, DVec3};
use kine::fk;
use kine::ik::{self, ConfData, ConfMatch};
use kine::model::RobotModel;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::TestRunner;
use station_model::robots;
use station_model::scene::Pose;

/// Acceptance tolerance on the TCP position (mm).
const POSE_TOL_MM: f64 = 0.01;
/// Acceptance tolerance on the TCP orientation: 0.01° in radians.
const POSE_TOL_RAD: f64 = 0.01 * PI / 180.0;
/// How closely the returned joints must equal the generating ones (rad).
const JOINT_TOL: f64 = 1e-6;
/// Cases per property when `PROPTEST_CASES` is not set.
const DEFAULT_CASES: u32 = 4096;
/// The generator stays this far inside each working range (0.05°). Exactly
/// on a limit, "within limits" would hang on the solver's 1e-9 tolerance
/// and on `wrap_angle`'s half-open range (axis 1 at +180° comes back as
/// −180°).
const GENERATOR_MARGIN: f64 = 0.05 * PI / 180.0;

/// The kinematic model of every catalogue robot, in catalogue order.
fn models() -> &'static [RobotModel] {
    static MODELS: OnceLock<Vec<RobotModel>> = OnceLock::new();
    MODELS.get_or_init(|| {
        robots::catalog()
            .iter()
            .map(RobotModel::from_description)
            .collect()
    })
}

fn irb4600_40_255() -> RobotModel {
    RobotModel::from_description(&robots::IRB4600_40_255)
}

/// The angle of the rotation that takes `a` to `b` (rad). Unlike an
/// arc-cosine of the dot product, this keeps full precision near zero.
fn rotation_angle(a: DQuat, b: DQuat) -> f64 {
    let d = a.inverse() * b;
    2.0 * d.xyz().length().atan2(d.w.abs())
}

/// Distance (mm) and angle (rad) between `target` and the TCP pose of
/// `joints` with `tool` on the flange.
fn tcp_error(m: &RobotModel, joints: &[f64; 6], tool: Pose, target: &Pose) -> (f64, f64) {
    let back = fk::flange_pose(m, joints).compose(tool);
    (
        (back.translation - target.translation).length(),
        rotation_angle(back.rotation, target.rotation),
    )
}

/// Largest difference between `a` and `b` over the axes in `axes`
/// (0-based), rad.
fn max_diff(a: &[f64; 6], b: &[f64; 6], axes: &[usize]) -> f64 {
    axes.iter()
        .map(|&i| (a[i] - b[i]).abs())
        .fold(0.0, f64::max)
}

const ALL_AXES: [usize; 6] = [0, 1, 2, 3, 4, 5];

/// Where a posture lies relative to the places where a configuration is
/// not defined, or where rounding decides it.
///
/// A uniformly random posture lands in a band about once in ten million
/// cases, so the bands hide nothing: they say what may be asserted at a
/// singular posture, and the deterministic tests below stand inside each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Band {
    /// Every `confdata` component is defined with room to spare: the
    /// request must be met exactly and the generating joints come back.
    Regular,
    /// Axis 5 at 0°: axes 4 and 6 are in line, only their sum is defined;
    /// `cf4`, `cf6` and the axis-5 bit of `cfx` are not.
    Wrist,
    /// Wrist centre on the axis-1 line: axis 1 is free; `cf1` and the
    /// "behind axis 1" bit of `cfx` are not defined.
    Shoulder,
    /// Arm stretched or folded flat: both elbow solutions coincide; the
    /// "behind the lower arm" bit of `cfx` is not defined.
    Elbow,
    /// The axis with this 0-based index (0, 3 or 5) is on a quadrant
    /// boundary: its quadrant number hangs on the last bits.
    QuadrantEdge(usize),
    /// More than one of the above: only the pose can be asserted.
    Several,
}

// ASSUMPTION: A-M3-11 — the band widths below come from the solver's code
// and the precision of f64, not from a source: they are sized so that
// outside them rounding cannot change a configuration bit or move a joint
// by 1e-6 rad. `just_outside_each_band_the_request_is_met_exactly` stands
// on every band's edge, where that claim is tightest.
fn band(m: &RobotModel, joints: &[f64; 6]) -> Band {
    let p = m
        .offset_wrist_params()
        .expect("catalogue robots are offset-spherical-wrist arms");
    let w = fk::wrist_center(m, joints).expect("offset-spherical-wrist arm");
    let mut found = None;
    let mut count = 0;
    let mut hit = |b: Band| {
        found = Some(b);
        count += 1;
    };
    // The solver takes θ4 from the seed once sin θ5, rebuilt from a
    // rotation matrix as √(1 − cos²θ5), is below 1e-9; that square root is
    // exactly 0 up to about |θ5| = 1.5e-8, so the switch is really there.
    // Above the band θ4 and θ6 come from numbers of size sin θ5 with an
    // error near 1e-16, well inside the joint tolerance. (Measured on the
    // IRB 4600-40/2.55: seed's θ4 at |θ5| = 1e-8; at 1e-7 the joints come
    // back within 3e-9 rad.)
    if joints[4].sin().abs() < 1e-7 {
        hit(Band::Wrist);
    }
    // On the axis-1 line θ1 is arbitrary. Off it θ1 = atan2(y, x) of a
    // wrist centre known to a fraction of 1e-12 mm, an error of that over
    // r. (Measured: θ1 off by 2e-10 rad at r = 1e-3 mm, 4e-7 rad at
    // 1e-6 mm, 5e-4 rad at 1e-9 mm; the seed's θ1 below that.)
    if w.x.hypot(w.y) < 1e-3 {
        hit(Band::Shoulder);
    }
    // The elbow angle is an arc-cosine, with the same 1.5e-8 floor near 0
    // and π and an error near 1e-15 / sin above it. (Measured: one elbow
    // solution listed up to 1e-8 rad from straight; at 1e-6 the joints
    // come back within 3e-9 rad.)
    if (joints[2] + p.chi()).sin().abs() < 1e-6 {
        hit(Band::Elbow);
    }
    // `ik::quadrant` counts an angle up to 1e-9 of a quadrant below a
    // boundary as on it; the solver's angle differs from the generator's
    // by about 1e-12 and can fall on the other side of that line.
    for axis in [0, 3, 5] {
        let quadrants = joints[axis].to_degrees() / 90.0;
        if (quadrants - quadrants.round()).abs() < 1e-8 {
            hit(Band::QuadrantEdge(axis));
        }
    }
    match (count, found) {
        (0, _) | (_, None) => Band::Regular,
        (1, Some(b)) => b,
        _ => Band::Several,
    }
}

/// One generated target: a posture within a catalogue robot's limits, a
/// tool, and an unrelated posture to seed the solver with.
#[derive(Clone, Debug)]
struct Case {
    /// Index into [`models`].
    model: usize,
    /// The posture the target is built from; its configuration is the one
    /// requested.
    joints: [f64; 6],
    /// Tool frame on the flange (`tframe` of a `tooldata`).
    tool: Pose,
    /// What the solver is seeded with: any posture within limits.
    seed: [f64; 6],
}

/// The posture at fraction `unit` of each working range of `m`, `margin`
/// rad inside both ends.
fn posture(m: &RobotModel, unit: [f64; 6], margin: f64) -> [f64; 6] {
    std::array::from_fn(|i| {
        let l = m.limits[i];
        l.min + margin + unit[i] * (l.max - l.min - 2.0 * margin)
    })
}

/// A target that is reachable by construction, on any catalogue robot.
///
/// - joints: uniform over each working range, 0.05° inside both ends;
/// - tool: x and y in ±150 mm, z in 0–400 mm, turned by up to 180° about a
///   direction uniform on the sphere;
/// - seed: an independent uniform posture within limits. It is usually far
///   from the target, so the solution nearest to it is usually in another
///   configuration (`a_far_seed_alone_picks_another_configuration`): the
///   request, not the seed, has to pick the answer.
fn reachable_target() -> impl Strategy<Value = Case> {
    (
        0..models().len(),
        prop::array::uniform6(0.0f64..1.0),
        prop::array::uniform6(0.0f64..1.0),
        (-150.0f64..150.0, -150.0f64..150.0, 0.0f64..400.0),
        (-1.0f64..=1.0, 0.0f64..TAU, 0.0f64..=PI),
    )
        .prop_map(
            |(model, unit, seed_unit, (x, y, z), (axis_z, axis_turn, angle))| {
                let m = &models()[model];
                let ring = (1.0 - axis_z * axis_z).max(0.0).sqrt();
                let axis = DVec3::new(ring * axis_turn.cos(), ring * axis_turn.sin(), axis_z);
                Case {
                    model,
                    joints: posture(m, unit, GENERATOR_MARGIN),
                    tool: Pose {
                        translation: DVec3::new(x, y, z),
                        rotation: DQuat::from_axis_angle(axis.normalize(), angle),
                    },
                    seed: posture(m, seed_unit, 0.0),
                }
            },
        )
}

/// The TCP target of a case and the flange pose IK is asked for: `target ∘
/// tool⁻¹`, as the virtual controller computes it for a `robtarget`.
fn target_and_flange(m: &RobotModel, case: &Case) -> (Pose, Pose) {
    let target = fk::flange_pose(m, &case.joints).compose(case.tool);
    (target, target.compose(case.tool.inverse()))
}

fn conf_of(m: &RobotModel, joints: &[f64; 6]) -> ConfData {
    ik::conf_data(m, joints).expect("catalogue robots are offset-spherical-wrist arms")
}

fn config() -> ProptestConfig {
    // An explicit case count replaces proptest's own reading of
    // PROPTEST_CASES, so the variable is read here.
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_CASES);
    ProptestConfig {
        cases,
        // A failure prints its smallest input; turn it into a named test
        // instead of a regression file beside the sources.
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// The body of `ik_honours_the_requested_configuration`. Returns the kind
/// of match the solver reported, for the tests that stand inside a band.
fn check_requested_configuration(case: &Case) -> Result<ConfMatch, TestCaseError> {
    let m = &models()[case.model];
    prop_assert!(m.within_limits(&case.joints), "{}: generator", m.name);
    prop_assert!(m.within_limits(&case.seed), "{}: seed generator", m.name);
    let (target, flange) = target_and_flange(m, case);
    let want = conf_of(m, &case.joints);

    let solved = ik::solve_with_conf(m, &flange, &case.seed, want);
    let Ok(Some((sol, matched))) = solved else {
        return Err(TestCaseError::fail(format!(
            "{}: no solution for a pose built from in-limit joints {:?}: {solved:?}",
            m.name, case.joints
        )));
    };
    let band = band(m, &case.joints);
    let context = format!(
        "{} [{band:?}]: got {:?} ({matched:?}, {:?}); generated {:?} ({want:?})",
        m.name, sol.joints, sol.conf, case.joints
    );

    // Always: an in-limit posture whose TCP is the target.
    prop_assert!(m.within_limits(&sol.joints), "outside limits. {context}");
    let (d_mm, d_rad) = tcp_error(m, &sol.joints, case.tool, &target);
    prop_assert!(
        d_mm < POSE_TOL_MM && d_rad < POSE_TOL_RAD,
        "TCP off by {d_mm} mm, {d_rad} rad. {context}"
    );

    let off = |axes: &[usize]| max_diff(&sol.joints, &case.joints, axes);
    match band {
        Band::Regular => {
            prop_assert_eq!(matched, ConfMatch::Exact, "{}", context);
            prop_assert_eq!(sol.conf, want, "{}", context);
            prop_assert!(off(&ALL_AXES) < JOINT_TOL, "joints differ. {context}");
        }
        Band::QuadrantEdge(axis) => {
            // The solver's angle for this axis may fall on the other side
            // of the boundary. For axis 4 or 6 the right posture then comes
            // back as an `Arm` match. For axis 1 no candidate shares `cf1`
            // any more and the answer is the solution nearest the seed:
            // nothing but the pose is defined then.
            if matched == ConfMatch::Exact || axis != 0 {
                prop_assert_ne!(matched, ConfMatch::Nearest, "{}", context);
                prop_assert!(off(&ALL_AXES) < JOINT_TOL, "joints differ. {context}");
                prop_assert_eq!(sol.conf.cfx, want.cfx, "{}", context);
                for (i, got, wanted) in [
                    (0, sol.conf.cf1, want.cf1),
                    (3, sol.conf.cf4, want.cf4),
                    (5, sol.conf.cf6, want.cf6),
                ] {
                    prop_assert!(i == axis || got == wanted, "axis {}. {context}", i + 1);
                }
            }
        }
        // In the three singular bands a `cfx` bit of the request is not
        // defined, so the solver may find no candidate with the requested
        // `cfx` and answer with the solution nearest the seed
        // (`ConfMatch::Nearest`); only the pose is defined then. When it
        // does report a match, the joints the singularity leaves defined
        // must be the generator's.
        Band::Wrist => {
            if matched != ConfMatch::Nearest {
                prop_assert!(off(&[0, 1, 2]) < JOINT_TOL, "arm joints differ. {context}");
                // Sum, not difference: axis 5 of every catalogue robot
                // stays inside ±180°, so θ5 near 180° cannot occur.
                let sum = (sol.joints[3] + sol.joints[5]) - (case.joints[3] + case.joints[5]);
                prop_assert!(
                    ik::wrap_angle(sum).abs() < JOINT_TOL,
                    "θ4 + θ6 differs. {context}"
                );
            }
        }
        Band::Shoulder => {
            // θ1 may come from the seed, and θ4 to θ6 follow θ1.
            if matched != ConfMatch::Nearest {
                prop_assert!(off(&[1, 2]) < JOINT_TOL, "θ2, θ3 differ. {context}");
            }
        }
        Band::Elbow => {
            // The two elbows coincide: the solver lists one, or two a few
            // 1e-8 rad apart, because the elbow angle is an arc-cosine
            // near 1 and known to about 1e-7 rad here. A match is still
            // the generating posture. Axes 1, 2, 3 and 5 keep the joint
            // tolerance (measured over every catalogue robot: off by up to
            // 1.2e-7 rad). Axes 4 and 6 follow the arm through the wrist,
            // where that error grows by 1 / sin θ5 (measured: up to
            // 6e-8 rad / sin θ5), so their tolerance is scaled the same
            // way; this band alone means sin θ5 is at least 1e-7. They are
            // compared without wrapping: a wrong whole turn or a wrong
            // quadrant fails. `cf4` and `cf6` themselves are not compared,
            // because within that tolerance of a quadrant boundary the
            // right posture may come back as an `Arm` match.
            if matched != ConfMatch::Nearest {
                prop_assert!(
                    off(&[0, 1, 2, 4]) < JOINT_TOL,
                    "θ1, θ2, θ3 or θ5 differs. {context}"
                );
                let wrist_tol = JOINT_TOL / case.joints[4].sin().abs();
                prop_assert!(
                    off(&[3, 5]) < wrist_tol,
                    "θ4 or θ6 differs by more than {wrist_tol} rad. {context}"
                );
            }
        }
        Band::Several => {}
    }
    Ok(matched)
}

/// The body of `every_in_limit_configuration_can_be_requested`.
///
/// `turns` picks, per solution, one whole-turn variant of axes 4 and 6 to
/// request as well (their quadrant numbers go beyond ±180°).
fn check_every_configuration(case: &Case, turns: (i32, i32)) -> Result<(), TestCaseError> {
    let m = &models()[case.model];
    let (target, flange) = target_and_flange(m, case);
    let all = ik::solve_flange(m, &flange);
    let Ok(all) = all else {
        return Err(TestCaseError::fail(format!("{}: {all:?}", m.name)));
    };
    prop_assert!(all.reachable, "{}: {:?}", m.name, case.joints);

    // The generating posture is one of the solutions (axes 4 and 6 are
    // listed within one turn).
    if band(m, &case.joints) == Band::Regular {
        let listed = all.solutions.iter().any(|s| {
            max_diff(&s.joints, &case.joints, &[0, 1, 2, 4]) < JOINT_TOL
                && [3, 5]
                    .iter()
                    .all(|&i| ik::wrap_angle(s.joints[i] - case.joints[i]).abs() < JOINT_TOL)
        });
        prop_assert!(
            listed,
            "{}: {:?} is not among {:?}",
            m.name,
            case.joints,
            all.solutions
        );
    }

    for s in &all.solutions {
        // Every listed solution is a legal posture with the TCP on target.
        prop_assert!(m.within_limits(&s.joints), "{}: {:?}", m.name, s.joints);
        let (d_mm, d_rad) = tcp_error(m, &s.joints, case.tool, &target);
        prop_assert!(
            d_mm < POSE_TOL_MM && d_rad < POSE_TOL_RAD,
            "{}: {:?} is off by {d_mm} mm, {d_rad} rad",
            m.name,
            s.joints
        );
        if band(m, &s.joints) != Band::Regular {
            continue;
        }

        // The solution as listed, then one whole-turn variant of it.
        let mut turned = s.joints;
        turned[3] += f64::from(turns.0) * TAU;
        turned[5] += f64::from(turns.1) * TAU;
        let mut requests = vec![s.joints];
        if turns != (0, 0) && m.within_limits(&turned) {
            requests.push(turned);
        }
        for joints in requests {
            let want = conf_of(m, &joints);
            let solved = ik::solve_with_conf(m, &flange, &case.seed, want);
            let Ok(Some((sol, matched))) = solved else {
                return Err(TestCaseError::fail(format!(
                    "{}: {want:?} of {joints:?} gave {solved:?}",
                    m.name
                )));
            };
            let context = format!(
                "{}: asked {want:?} of {joints:?}; got {:?} ({matched:?}, {:?})",
                m.name, sol.joints, sol.conf
            );
            prop_assert_eq!(matched, ConfMatch::Exact, "{}", context);
            prop_assert_eq!(sol.conf, want, "{}", context);
            prop_assert!(
                max_diff(&sol.joints, &joints, &ALL_AXES) < JOINT_TOL,
                "joints differ. {context}"
            );
            let (d_mm, d_rad) = tcp_error(m, &sol.joints, case.tool, &target);
            prop_assert!(
                d_mm < POSE_TOL_MM && d_rad < POSE_TOL_RAD,
                "TCP off by {d_mm} mm, {d_rad} rad. {context}"
            );
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(config())]

    /// The acceptance property. For a reachable TCP target on any catalogue
    /// robot, asked for with the configuration of the posture it was built
    /// from and seeded with an unrelated posture: the answer puts the TCP
    /// on the target within 0.01 mm / 0.01°, and outside the singular
    /// bands it is an exact match with the generating joints.
    ///
    /// This shows the solver and `conf_data` agree with each other, not
    /// that `cfx` is numbered as ABB's figures number it (A17).
    #[test]
    fn ik_honours_the_requested_configuration(case in reachable_target()) {
        check_requested_configuration(&case)?;
    }

    /// The stronger reading of "the requested configuration": any
    /// configuration the pose has, not only the generator's. Every
    /// in-limit solution of the target, and one whole-turn variant of its
    /// axes 4 and 6, comes back exactly when its own `confdata` is
    /// requested. It fails when two solutions share a `confdata`.
    #[test]
    fn every_in_limit_configuration_can_be_requested(
        case in reachable_target(),
        turns in (-1i32..=1, -1i32..=1),
    ) {
        check_every_configuration(&case, turns)?;
    }
}

/// What "outside the bands, the request is met exactly" rests on, per
/// catalogue robot. `confdata` tells axes 1, 4 and 6 apart by quadrant
/// number and the other axes only through `cfx`, so:
///
/// - axes 2, 3 and 5 must span less than a whole turn, or one `confdata`
///   would fit two postures a turn apart;
/// - axis 5 must stay inside ±180°, or its sign (a `cfx` bit) would no
///   longer tell the two wrist solutions apart, and θ5 near 180° (the
///   other wrist singularity) could occur;
/// - axes 4 and 6 must stay inside ±540°, the range `solve_with_conf`
///   covers by trying one whole turn either way.
#[test]
fn axes_without_quadrant_span_less_than_a_turn() {
    assert_eq!(models().len(), robots::catalog().len());
    assert!(models().len() >= 6, "the catalogue lost robots");
    for m in models() {
        for axis in [1, 2, 4] {
            let l = m.limits[axis];
            assert!(
                l.max - l.min < TAU,
                "{}: axis {} spans {:.1}°",
                m.name,
                axis + 1,
                (l.max - l.min).to_degrees()
            );
        }
        let axis5 = m.limits[4];
        assert!(
            -PI < axis5.min && axis5.max < PI,
            "{}: axis 5 leaves ±180°",
            m.name
        );
        for axis in [3, 5] {
            let l = m.limits[axis];
            assert!(
                -3.0 * PI <= l.min && l.max < 3.0 * PI,
                "{}: axis {} leaves ±540°",
                m.name,
                axis + 1
            );
        }
    }
}

/// The properties above mean something only if the seed does not pick the
/// configuration by itself. Over a fixed sample of the same targets, the
/// solution nearest the seed is in another configuration most of the time
/// (490 of 512 when this was written); the test asks for three quarters.
#[test]
fn a_far_seed_alone_picks_another_configuration() {
    const SAMPLE: usize = 512;
    let strategy = reachable_target();
    let mut runner = TestRunner::deterministic();
    let mut other = 0;
    for _ in 0..SAMPLE {
        let case = strategy.new_tree(&mut runner).unwrap().current();
        let m = &models()[case.model];
        let (_, flange) = target_and_flange(m, &case);
        let nearest = ik::nearest_to_seed(m, &flange, &case.seed)
            .unwrap()
            .unwrap();
        if nearest.conf != conf_of(m, &case.joints) {
            other += 1;
        }
    }
    assert!(
        other * 4 > SAMPLE * 3,
        "the nearest solution had another configuration in only {other} of {SAMPLE} cases"
    );
}

/// `band` on postures chosen to stand in each band and beside it.
#[test]
fn band_names_the_singular_postures() {
    let m = irb4600_40_255();
    let chi = m.offset_wrist_params().unwrap().chi();
    let regular = [0.3, 0.2, 0.1, 0.4, 0.6, -0.2];
    assert_eq!(band(&m, &regular), Band::Regular);
    assert_eq!(band(&m, &[0.3, 0.2, 0.1, 0.4, 0.0, -0.2]), Band::Wrist);
    assert_eq!(band(&m, &[0.3, 0.2, 0.1, 0.4, 1e-6, -0.2]), Band::Regular);
    assert_eq!(band(&m, &[0.3, 0.5, -chi, 0.4, 0.6, -0.2]), Band::Elbow);
    assert_eq!(
        band(&m, &[0.3, 0.5, 1e-5 - chi, 0.4, 0.6, -0.2]),
        Band::Regular
    );
    let quarter = std::f64::consts::FRAC_PI_2;
    for axis in [0, 3, 5] {
        let mut on_edge = regular;
        on_edge[axis] = quarter;
        assert_eq!(band(&m, &on_edge), Band::QuadrantEdge(axis));
        on_edge[axis] = quarter - 1e-6;
        assert_eq!(band(&m, &on_edge), Band::Regular);
    }
    // Axis 5 at 0° and axis 4 on a boundary at once.
    assert_eq!(
        band(&m, &[0.3, 0.2, 0.1, quarter, 0.0, -0.2]),
        Band::Several
    );
}

/// A posture of `m` whose wrist centre is `radius` mm in front of the
/// axis-1 line, or `None` when axis 2 cannot put it there: `base` with
/// axis 2 moved, found by bisection over axis 2's working range.
fn posture_beside_axis1(m: &RobotModel, base: [f64; 6], radius: f64) -> Option<[f64; 6]> {
    let excess = |theta2: f64| {
        let mut joints = base;
        joints[1] = theta2;
        let w = fk::wrist_center(m, &joints).expect("offset-spherical-wrist arm");
        let (s1, c1) = base[0].sin_cos();
        c1 * w.x + s1 * w.y - radius
    };
    let range = m.limits[1];
    let step = (range.max - range.min) / 200.0;
    let start = (0..200)
        .map(|k| range.min + f64::from(k) * step)
        .find(|&lo| excess(lo) < 0.0 && excess(lo + step) >= 0.0)?;
    let (mut lo, mut hi) = (start, start + step);
    for _ in 0..100 {
        let mid = 0.5 * (lo + hi);
        if excess(mid) < 0.0 {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mut joints = base;
    joints[1] = hi;
    Some(joints)
}

/// The tools of the deterministic band tests: none, and two with an offset
/// and a turn.
fn sample_tools() -> [Pose; 3] {
    [
        Pose::IDENTITY,
        Pose {
            translation: DVec3::new(120.0, -80.0, 350.0),
            rotation: DQuat::from_axis_angle(DVec3::new(0.3, -0.5, 0.8).normalize(), 2.1),
        },
        Pose {
            translation: DVec3::new(-140.0, 30.0, 10.0),
            rotation: DQuat::from_axis_angle(DVec3::new(-0.9, 0.1, 0.2).normalize(), 0.7),
        },
    ]
}

/// Two seeds of `m` far from the postures the deterministic band tests
/// stand on.
fn far_seeds(m: &RobotModel) -> [[f64; 6]; 2] {
    [
        posture(m, [0.1, 0.8, 0.3, 0.9, 0.2, 0.7], 0.0),
        posture(m, [0.9, 0.2, 0.7, 0.1, 0.6, 0.2], 0.0),
    ]
}

/// The band widths are wide enough: on the edge of every band, the worst
/// place still called regular, each catalogue robot meets the request
/// exactly and returns the generating joints within 1e-6 rad, with and
/// without a tool and from two far seeds.
///
/// The edges, 1 % outside each band: axis 5 at ±1.01e-7 rad; the elbow
/// ±1.01e-6 rad from straight; axes 1, 4 and 6 at 1.01e-8 of a quadrant
/// either side of 90°; the wrist centre 1.01e-3 mm from the axis-1 line.
/// (No catalogue robot can fold its elbow flat within its limits.)
#[test]
fn just_outside_each_band_the_request_is_met_exactly() {
    let tools = sample_tools();
    let quarter = std::f64::consts::FRAC_PI_2;
    for (model, m) in models().iter().enumerate() {
        let chi = m.offset_wrist_params().unwrap().chi();
        // A posture clear of every band, and two seeds far from it.
        let base = posture(m, [0.6, 0.45, 0.55, 0.6, 0.8, 0.4], 0.0);
        assert_eq!(band(m, &base), Band::Regular, "{}", m.name);
        let seeds = far_seeds(m);

        let with = |axis: usize, value: f64| {
            let mut joints = base;
            joints[axis] = value;
            joints
        };
        let mut edges = vec![
            ("axis 5 just above 0", with(4, 1.01e-7)),
            ("axis 5 just below 0", with(4, -1.01e-7)),
            ("elbow just before straight", with(2, 1.01e-6 - chi)),
            ("elbow just past straight", with(2, -1.01e-6 - chi)),
            ("axis 1 just above 90°", with(0, quarter * (1.0 + 1.01e-8))),
            ("axis 1 just below 90°", with(0, quarter * (1.0 - 1.01e-8))),
            ("axis 4 just above 90°", with(3, quarter * (1.0 + 1.01e-8))),
            ("axis 4 just below 90°", with(3, quarter * (1.0 - 1.01e-8))),
            ("axis 6 just above 90°", with(5, quarter * (1.0 + 1.01e-8))),
            ("axis 6 just below 90°", with(5, quarter * (1.0 - 1.01e-8))),
        ];
        let Some(beside) = posture_beside_axis1(m, base, 1.01e-3) else {
            panic!(
                "{}: axis 2 cannot put the wrist centre beside the axis-1 line from {base:?}",
                m.name
            );
        };
        edges.push(("wrist centre just off the axis-1 line", beside));

        for (label, joints) in edges {
            assert!(m.within_limits(&joints), "{}: {label}", m.name);
            assert_eq!(band(m, &joints), Band::Regular, "{}: {label}", m.name);
            for tool in tools {
                for seed in seeds {
                    let case = Case {
                        model,
                        joints,
                        tool,
                        seed,
                    };
                    if let Err(why) = check_requested_configuration(&case) {
                        panic!("{}: {label}: {why}", m.name);
                    }
                }
            }
        }
    }
}

/// Inside the wrist band: axis 5 at exactly 0°. Axes 4 and 6 are in line,
/// so only their sum is defined; the solver takes θ4 from the seed. The
/// arm configuration is still honoured, and the pose is kept.
#[test]
fn wrist_singular_target_keeps_the_pose() {
    let m = irb4600_40_255();
    let joints = [0.3, 0.2, 0.1, 0.4, 0.0, -0.2];
    assert!(m.within_limits(&joints));
    assert_eq!(band(&m, &joints), Band::Wrist);
    let flange = fk::flange_pose(&m, &joints);
    let want = conf_of(&m, &joints);
    // A far seed whose axis 4 (2.0 rad) is in another quadrant than the
    // generator's (0.4 rad).
    let seed = [-1.0, 0.9, -0.6, 2.0, 0.5, 2.0];
    assert!(m.within_limits(&seed));

    let (sol, matched) = ik::solve_with_conf(&m, &flange, &seed, want)
        .unwrap()
        .unwrap();
    assert!(sol.wrist_singular, "{sol:?}");
    let (d_mm, d_rad) = tcp_error(&m, &sol.joints, Pose::IDENTITY, &flange);
    assert!(d_mm < 1e-6 && d_rad < 1e-9, "{d_mm} mm, {d_rad} rad");
    // The arm configuration is the requested one; the wrist quadrants
    // follow the seed's split, so the match is not exact.
    assert_eq!(matched, ConfMatch::Arm, "{sol:?}");
    assert_eq!((sol.conf.cfx, sol.conf.cf1), (want.cfx, want.cf1));
    assert!(max_diff(&sol.joints, &joints, &[0, 1, 2]) < 1e-9, "{sol:?}");
    assert!(sol.joints[4].abs() < 1e-15, "{sol:?}");
    // θ4 is the seed's, and θ4 + θ6 is the generator's.
    assert!(
        ik::wrap_angle(sol.joints[3] - seed[3]).abs() < 1e-12,
        "{sol:?}"
    );
    let sum = (sol.joints[3] + sol.joints[5]) - (joints[3] + joints[5]);
    assert!(ik::wrap_angle(sum).abs() < 1e-9, "{sol:?}");

    // The same holds for every listed solution on a singular wrist.
    let all = ik::solve_flange_seeded(&m, &flange, Some(&seed)).unwrap();
    let singular: Vec<_> = all.solutions.iter().filter(|s| s.wrist_singular).collect();
    assert!(!singular.is_empty());
    for s in singular {
        assert!(ik::wrap_angle(s.joints[3] - seed[3]).abs() < 1e-12, "{s:?}");
        assert!(s.joints[4].abs() < 1e-15, "{s:?}");
    }

    // A hair either side of 0° (1e-10 rad): the solver sees axis 5 at 0°
    // and the axis-5 bit of the request is noise. Above zero the request
    // still names an arm configuration the solver has (`Arm`). Below zero
    // it names one with axis 5 negative, the solver has none, and the
    // answer is the solution nearest the seed (`Nearest`), which may be on
    // another arm configuration. Either way the pose is kept, and that is
    // all this asserts, so the solver may get better here.
    for hair in [1e-10, -1e-10] {
        let mut near = joints;
        near[4] = hair;
        assert_eq!(band(&m, &near), Band::Wrist);
        let flange = fk::flange_pose(&m, &near);
        let (sol, _) = ik::solve_with_conf(&m, &flange, &seed, conf_of(&m, &near))
            .unwrap()
            .unwrap();
        assert!(m.within_limits(&sol.joints), "{sol:?}");
        let (d_mm, d_rad) = tcp_error(&m, &sol.joints, Pose::IDENTITY, &flange);
        assert!(
            d_mm < POSE_TOL_MM && d_rad < POSE_TOL_RAD,
            "axis 5 at {hair}: {d_mm} mm, {d_rad} rad"
        );
    }
}

/// A flange pose whose wrist centre is exactly on the axis-1 line and that
/// `m` can take within its limits when axis 1 is the seed's, or `None`.
///
/// The pose is built directly, not from joints, so the wrist centre's x
/// and y are exactly 0: the flange normal is straight down, then straight
/// up, and the wrist centre climbs the axis-1 line in 5 mm steps over the
/// arm's vertical reach.
fn shoulder_singular_flange(m: &RobotModel, seed: &[f64; 6]) -> Option<Pose> {
    let p = m.offset_wrist_params()?;
    let reach = p.a2 + p.l2();
    // Half a turn about Y, written out so the normal is exactly −Z.
    let down = DQuat::from_xyzw(0.0, 1.0, 0.0, 0.0);
    for rotation in [down, DQuat::IDENTITY] {
        let normal = rotation * DVec3::Z;
        let mut z = p.d1 - reach;
        while z <= p.d1 + reach {
            let flange = Pose {
                translation: DVec3::new(0.0, 0.0, z) + p.d6 * normal,
                rotation,
            };
            let solved = ik::solve_flange_seeded(m, &flange, Some(seed)).ok()?;
            if !solved.solutions.is_empty() {
                return Some(flange);
            }
            z += 5.0;
        }
    }
    None
}

/// Inside the shoulder band, for every catalogue robot: the wrist centre
/// exactly on the axis-1 line. Axis 1 is free there and the solver takes
/// it from the seed; the pose is kept.
#[test]
fn shoulder_singular_target_takes_axis1_from_the_seed() {
    for m in models() {
        let seed = [0.7, 0.1, -0.2, 0.3, 0.4, -0.5];
        assert!(m.within_limits(&seed), "{}", m.name);
        let Some(flange) = shoulder_singular_flange(m, &seed) else {
            panic!(
                "{}: found no pose with the wrist centre on the axis-1 line that the robot can \
                 take within its limits; this test would prove nothing",
                m.name
            );
        };

        // A second seed shows axis 1 really follows the seed.
        for seed in [seed, [-1.1, 0.1, -0.2, 0.3, 0.4, -0.5]] {
            let all = ik::solve_flange_seeded(m, &flange, Some(&seed)).unwrap();
            assert!(all.shoulder_singular, "{}", m.name);
            assert!(all.reachable, "{}", m.name);
            assert!(!all.solutions.is_empty(), "{}: seed {seed:?}", m.name);
            for s in &all.solutions {
                assert!(
                    (s.joints[0] - ik::wrap_angle(seed[0])).abs() < 1e-12,
                    "{}: {:?}",
                    m.name,
                    s.joints
                );
                assert!(m.within_limits(&s.joints), "{}: {:?}", m.name, s.joints);
                // The solution's own wrist centre is on the axis-1 line.
                // (`Several`: the vertical flange normal lies in the arm's
                // plane, so axis 4 is at 0° or 180°, a quadrant boundary.)
                let w = fk::wrist_center(m, &s.joints).unwrap();
                assert!(w.x.hypot(w.y) < 1e-9, "{}: wrist centre {w}", m.name);
                assert!(
                    matches!(band(m, &s.joints), Band::Shoulder | Band::Several),
                    "{}: {:?}",
                    m.name,
                    s.joints
                );
                let (d_mm, d_rad) = tcp_error(m, &s.joints, Pose::IDENTITY, &flange);
                assert!(
                    d_mm < POSE_TOL_MM && d_rad < POSE_TOL_RAD,
                    "{}: {:?} is off by {d_mm} mm, {d_rad} rad",
                    m.name,
                    s.joints
                );
            }

            let nearest = ik::nearest_to_seed(m, &flange, &seed).unwrap().unwrap();
            assert!(
                (nearest.joints[0] - ik::wrap_angle(seed[0])).abs() < 1e-12,
                "{}: {:?}",
                m.name,
                nearest.joints
            );

            // With axis 1 taken from the same seed, each solution's own
            // configuration can be requested.
            for s in &all.solutions {
                let (sol, matched) = ik::solve_with_conf(m, &flange, &seed, s.conf)
                    .unwrap()
                    .unwrap();
                assert_eq!(matched, ConfMatch::Exact, "{}: {:?}", m.name, s.conf);
                assert!(
                    max_diff(&sol.joints, &s.joints, &ALL_AXES) < 1e-12,
                    "{}: {:?} vs {:?}",
                    m.name,
                    sol.joints,
                    s.joints
                );
            }
        }
    }
}

/// Inside the elbow band: the arm stretched straight (θ3 = −χ). Both elbow
/// solutions coincide, so the pose has one elbow solution, not a second
/// copy with the "behind the lower arm" bit flipped.
#[test]
fn stretched_elbow_target() {
    let m = irb4600_40_255();
    let chi = m.offset_wrist_params().unwrap().chi();
    let joints = [0.3, 0.5, -chi, 0.4, 0.6, -0.2];
    assert!(m.within_limits(&joints));
    assert_eq!(band(&m, &joints), Band::Elbow);
    let flange = fk::flange_pose(&m, &joints);
    let want = conf_of(&m, &joints);

    let all = ik::solve_flange(&m, &flange).unwrap();
    assert!(all.reachable);
    for s in &all.solutions {
        let (d_mm, d_rad) = tcp_error(&m, &s.joints, Pose::IDENTITY, &flange);
        assert!(d_mm < 1e-6 && d_rad < 1e-9, "{:?}: {d_mm} mm", s.joints);
    }
    // On the generator's side of axis 1 the pose has the two wrist
    // solutions of the one elbow.
    let same_side: Vec<_> = all
        .solutions
        .iter()
        .filter(|s| s.conf.cf1 == want.cf1 && s.conf.cfx & 4 == want.cfx & 4)
        .collect();
    assert_eq!(same_side.len(), 2, "{:?}", all.solutions);
    assert_ne!(same_side[0].conf.cfx & 1, same_side[1].conf.cfx & 1);
    assert_eq!(same_side[0].conf.cfx & 2, same_side[1].conf.cfx & 2);
    // No two listed solutions are one posture.
    for (i, a) in all.solutions.iter().enumerate() {
        for b in &all.solutions[i + 1..] {
            let apart = (0..6)
                .map(|k| ik::wrap_angle(a.joints[k] - b.joints[k]).abs())
                .fold(0.0, f64::max);
            assert!(
                apart > 1e-3,
                "{:?} and {:?} are one posture",
                a.joints,
                b.joints
            );
        }
    }

    // Asked for from a far seed, the generator's posture comes back. Both
    // elbows are the same posture here, so the joints are compared a
    // little wider than elsewhere.
    let seed = [-1.0, 0.9, -0.6, 2.0, 0.5, 2.0];
    let (sol, matched) = ik::solve_with_conf(&m, &flange, &seed, want)
        .unwrap()
        .unwrap();
    assert_ne!(matched, ConfMatch::Nearest, "{sol:?}");
    assert!(
        max_diff(&sol.joints, &joints, &ALL_AXES) < 1e-5,
        "{:?} vs {joints:?}",
        sol.joints
    );
    let (d_mm, d_rad) = tcp_error(&m, &sol.joints, Pose::IDENTITY, &flange);
    assert!(d_mm < 1e-6 && d_rad < 1e-9, "{d_mm} mm, {d_rad} rad");
}

/// Inside the elbow band, for every catalogue robot: the arm up to
/// 0.99e-6 rad either side of straight, with and without a tool and from
/// two far seeds. This runs the property's own check where a random posture
/// almost never lands, so what it asserts in the band is put to work.
///
/// On the side where the "behind the lower arm" bit of the request is clear
/// (straight, and bent the calibration-pose way) the solver has a solution
/// with the requested `cfx`: a match must come back, and the check then
/// requires the generating posture, the turns of axes 4 and 6 included. On
/// the other side the request may name a configuration no solution has
/// (`Nearest`), and only the pose is asserted.
#[test]
fn inside_the_elbow_band_a_match_is_the_generating_posture() {
    // Distances from straight (rad): on it, below the arc-cosine's floor
    // (one elbow solution listed), around it, and up to the band's edge.
    let distances = [1e-12, 1e-9, 1e-8, 3e-8, 1e-7, 5e-7, 9.9e-7];
    let bends: Vec<f64> = std::iter::once(0.0)
        .chain(distances)
        .chain(distances.map(|d| -d))
        .collect();
    for (model, m) in models().iter().enumerate() {
        let chi = m.offset_wrist_params().unwrap().chi();
        // Two postures clear of every other band: axis 5 positive and
        // negative, axes 4 and 6 in different quadrants.
        let bases = [
            posture(m, [0.6, 0.45, 0.55, 0.6, 0.8, 0.4], 0.0),
            posture(m, [0.3, 0.6, 0.55, 0.2, 0.25, 0.7], 0.0),
        ];
        assert!(bases[0][4] > 0.0 && bases[1][4] < 0.0, "{}", m.name);
        let seeds = far_seeds(m);
        for base in bases {
            for &bend in &bends {
                let mut joints = base;
                joints[2] = bend - chi;
                let label = format!("{}: elbow {bend:e} rad from straight", m.name);
                assert!(m.within_limits(&joints), "{label}");
                assert_eq!(band(m, &joints), Band::Elbow, "{label}");
                for tool in sample_tools() {
                    for seed in seeds {
                        let case = Case {
                            model,
                            joints,
                            tool,
                            seed,
                        };
                        let matched = match check_requested_configuration(&case) {
                            Ok(matched) => matched,
                            Err(why) => panic!("{label}: {why}"),
                        };
                        if bend >= 0.0 {
                            assert_ne!(
                                matched,
                                ConfMatch::Nearest,
                                "{label}: the solver has this configuration"
                            );
                        }
                    }
                }
            }
        }
    }
}
