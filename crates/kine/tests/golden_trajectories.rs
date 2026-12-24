//! M3 acceptance: golden trajectory fixtures for MoveJ, MoveL, MoveC and
//! blended corners, compared as sampled joint streams within 0.01 mm.
//!
//! The acceptance line is "Golden trajectory fixtures for MoveJ / MoveL /
//! MoveC / blended-corner cases (sampled joint streams within 0.01 mm)"
//! (`docs/milestones/m3-kinematics.md`). Each case below plans one motion
//! with kine's public planners ([`JointMove`], [`plan_joint_chain`],
//! [`path::plan_path`]) for the IRB 4600-40/2.55 with a 200 mm tool, and
//! compares the joint samples with a committed file in `tests/golden/`.
//!
//! How two trajectories are compared, sample by sample (the golden line
//! against the new one):
//! 1. the same number of samples (lines);
//! 2. the sample times within 1e-9 s;
//! 3. the TCP pose (forward kinematics of the joints, then the tool)
//!    within 0.01 mm and 0.01°: the acceptance's "within 0.01 mm", on the
//!    pose the robot really takes, not on the joint numbers;
//! 4. the same `confdata`, except where axis 5 is within 1e-6 of 0 or
//!    180° (there axes 4 and 6 have no defined quadrants): this catches a
//!    change of configuration that keeps the pose.
//!
//! A failure names the case, the first differing line, the largest
//! difference over the file, how many samples are outside the tolerance
//! and the command that blesses.
//!
//! Run: `cargo test -p kine --test golden_trajectories`.
//!
//! Bless (rewrite the files after a deliberate change of the planners;
//! the change says why, naming every case that changed): set
//! `OPENSTATION_BLESS=1` for one run, then run again without it.
//! PowerShell: `$env:OPENSTATION_BLESS = '1'; cargo test -p kine --test
//! golden_trajectories; Remove-Item Env:OPENSTATION_BLESS`; sh:
//! `OPENSTATION_BLESS=1 cargo test -p kine --test golden_trajectories`.
//! CI never sets the variable; a difference that shows only on one system
//! is investigated, never blessed from a CI result.
//!
//! The file format (UTF-8, LF), six header lines then one line per sample:
//!
//! ```text
//! # openstation golden trajectory 1
//! # case: blended-corner-z50
//! # model: IRB 4600-40/2.55
//! # tool: 0 0 200 1 0 0 0
//! # sample_dt: 0.004
//! # columns: t_s q1 q2 q3 q4 q5 q6 (rad)
//! 0.000000000 0.000000000000 0.349065850399 ...
//! ```
//!
//! The tool line is x y z in mm and the quaternion scalar first. Times
//! are written with 9 decimals and joints with 12 (1e-12 rad moves the
//! TCP of this robot by about 3e-9 mm). There is no date or note in a
//! file, so a re-bless changes only the lines whose numbers changed.

mod common;

use std::cell::RefCell;
use std::f64::consts::PI;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use common::golden;
use glam::{DQuat, DVec3};
use kine::fk::flange_pose;
use kine::ik;
use kine::model::RobotModel;
use kine::motion::{JointLeg, JointMove, LinearSample, plan_joint_chain};
use kine::path::{self, PathOptions, Segment};
use station_model::robots;
use station_model::scene::Pose;

/// First line of every fixture: the format and its version.
const FORMAT_LINE: &str = "# openstation golden trajectory 1";
/// Header lines before the first sample.
const HEADER_LINES: usize = 6;
/// The tool of every case: its TCP 200 mm out along the flange normal.
const TOOL_Z_MM: f64 = 200.0;
/// Sample spacing of the joint moves (s).
const JOINT_DT: f64 = 0.01;
/// Sample spacing of the linear and circular moves (s), as the virtual
/// controller samples them.
const PATH_DT: f64 = 0.004;
/// The posture the start joints of a Cartesian case are picked next to
/// (rad), the same as in `motion_limits.rs`.
const START_NEAR: [f64; 6] = [0.0, 0.3, -0.2, 0.0, 0.6, 0.0];
/// Reorientation speed of every predefined `vN` speed data: 500°/s.
/// Source: 3HAC050917-001 rev AC §3.75, as held in
/// `virtual_controller::sysdata` ("v5…v7000 are `[N, 500, 5000, 1000]`").
const V_ORI_DEG_S: f64 = 500.0;

// --- Comparison tolerances ------------------------------------------------

/// TCP position (mm): the acceptance's 0.01 mm.
const TCP_TOL_MM: f64 = 0.01;
/// TCP orientation (degrees): the milestone's pose tolerance, 0.01°.
const ROT_TOL_DEG: f64 = 0.01;
/// Sample time (s): one unit of the written 9th decimal …
const TIME_TOL_S: f64 = 1e-9;
/// … plus room for reading two decimals back into binary numbers.
const TIME_READ_SLACK_S: f64 = 1e-12;
/// Below this `|sin θ5|` the quadrants of axes 4 and 6 (and the wrist bit
/// of `cfx`) are not defined, so `confdata` is not compared there.
const WRIST_SIN_TOL: f64 = 1e-6;
/// A stretch whose length lies within this much (s) of a whole number of
/// sample steps would make the sample count depend on the last bits of
/// its duration: a case like that is refused, so it cannot be committed.
const GRID_EDGE_S: f64 = 1e-6;

/// One row of zone data as a robot without external axes uses it.
#[derive(Clone, Copy, Debug)]
struct ZoneRow {
    /// `pzone_tcp` (mm).
    tcp_mm: f64,
    /// `pzone_ori` (mm).
    ori_mm: f64,
    /// `zone_ori` (degrees).
    ori_deg: f64,
}

/// The predefined zones the cases use. Source: the table of
/// 3HAC050917-001 rev AC §3.102 p. 1825, as held in
/// `virtual_controller::sysdata::ZONES` (z50 is 50 mm, 75 mm, 7.5°; z20 is
/// 20 mm, 30 mm, 3°).
const Z50: ZoneRow = ZoneRow {
    tcp_mm: 50.0,
    ori_mm: 75.0,
    ori_deg: 7.5,
};
const Z20: ZoneRow = ZoneRow {
    tcp_mm: 20.0,
    ori_mm: 30.0,
    ori_deg: 3.0,
};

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

/// The folder of the fixtures.
fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
}

fn fixture(case: &str) -> PathBuf {
    golden_dir().join(format!("{case}.traj"))
}

/// The bless command, for failure messages.
const BLESS_HINT: &str = "after a deliberate change of the planners, bless with \
                          OPENSTATION_BLESS=1 cargo test -p kine --test golden_trajectories \
                          and say why in the change";

// --- A sampled trajectory and its file -------------------------------------

/// A sampled trajectory, ready to be written.
struct Traj {
    /// The case name: the file name without `.traj`.
    case: &'static str,
    sample_dt: f64,
    samples: Vec<LinearSample>,
    /// Where each stretch that is sampled from its own start ends (s,
    /// ascending; the last is the end). A plan of linear and circular
    /// moves is one stretch, stop points included; a chain of joint moves
    /// starts a new stretch after every stop.
    stretch_ends: Vec<f64>,
}

impl Traj {
    /// The file text: the header, then `t q1 … q6` per sample.
    fn render(&self) -> String {
        let mut out = String::new();
        out.push_str(FORMAT_LINE);
        out.push('\n');
        out.push_str(&format!("# case: {}\n", self.case));
        out.push_str(&format!("# model: {}\n", robots::IRB4600_40_255.name));
        let t = tool();
        out.push_str(&format!(
            "# tool: {} {} {} {} {} {} {}\n",
            t.translation.x,
            t.translation.y,
            t.translation.z,
            t.rotation.w,
            t.rotation.x,
            t.rotation.y,
            t.rotation.z
        ));
        out.push_str(&format!("# sample_dt: {}\n", self.sample_dt));
        out.push_str("# columns: t_s q1 q2 q3 q4 q5 q6 (rad)\n");
        for s in &self.samples {
            out.push_str(&sample_line(s.t, &s.joints));
            out.push('\n');
        }
        out
    }

    /// The samples start at 0 and ascend, and no stretch ends within
    /// [`GRID_EDGE_S`] of a whole number of sample steps (where a
    /// difference in the last bits of a duration between two systems
    /// could add or drop a sample).
    fn check_sample_grid(&self) -> Result<(), String> {
        let case = self.case;
        let Some(first) = self.samples.first() else {
            return Err(format!("{case}: the plan has no samples"));
        };
        if first.t != 0.0 {
            return Err(format!(
                "{case}: the first sample is at {} s, not 0",
                first.t
            ));
        }
        if let Some(w) = self.samples.windows(2).find(|w| w[1].t <= w[0].t) {
            return Err(format!(
                "{case}: sample times do not ascend ({} s then {} s)",
                w[0].t, w[1].t
            ));
        }
        let mut start = 0.0;
        for &end in &self.stretch_ends {
            let length = end - start;
            let steps = length / self.sample_dt;
            let off = (steps - steps.round()).abs() * self.sample_dt;
            if off < GRID_EDGE_S {
                return Err(format!(
                    "{case}: the stretch from {start:.9} s to {end:.9} s lasts {length:.12} s, \
                     within {off:.1e} s of a whole number of {} s steps; its sample count could \
                     differ between systems, so change the case's inputs a little",
                    self.sample_dt
                ));
            }
            start = end;
        }
        Ok(())
    }
}

/// One data line: the time with 9 decimals, the joints with 12.
fn sample_line(t: f64, joints: &[f64; 6]) -> String {
    let mut line = format!("{t:.9}");
    for q in joints {
        line.push_str(&format!(" {q:.12}"));
    }
    line
}

/// The numbers of a data line.
fn parse_sample(line: &str) -> Result<(f64, [f64; 6]), String> {
    let mut numbers = [0.0f64; 7];
    let mut count = 0usize;
    for word in line.split_whitespace() {
        let value: f64 = word
            .parse()
            .map_err(|_| format!("`{word}` is not a number"))?;
        if !value.is_finite() {
            return Err(format!("`{word}` is not a finite number"));
        }
        if count < numbers.len() {
            numbers[count] = value;
        }
        count += 1;
    }
    if count != numbers.len() {
        return Err(format!("{count} numbers where t and six joints (7) belong"));
    }
    let [t, q1, q2, q3, q4, q5, q6] = numbers;
    Ok((t, [q1, q2, q3, q4, q5, q6]))
}

/// Angle (rad) between two orientations, accurate for small angles too
/// (from the vector part, not from `acos` of a dot product).
fn angle_between(a: DQuat, b: DQuat) -> f64 {
    let d = (a.inverse() * b).normalize();
    2.0 * DVec3::new(d.x, d.y, d.z).length().atan2(d.w.abs())
}

// --- Comparing a golden sample with a new one -------------------------------

/// How one new sample differs from its golden sample.
struct SampleDiff {
    time_s: f64,
    tcp_mm: f64,
    rot_deg: f64,
    /// The two `confdata`s when they differ where they are defined.
    conf: Option<(Option<ik::ConfData>, Option<ik::ConfData>)>,
}

impl SampleDiff {
    fn between(golden: &(f64, [f64; 6]), actual: &(f64, [f64; 6])) -> Self {
        let m = model();
        let (tg, qg) = golden;
        let (ta, qa) = actual;
        let pg = flange_pose(m, qg).compose(tool());
        let pa = flange_pose(m, qa).compose(tool());
        let wrist_defined =
            qg[4].sin().abs() >= WRIST_SIN_TOL && qa[4].sin().abs() >= WRIST_SIN_TOL;
        let (cg, ca) = (ik::conf_data(m, qg), ik::conf_data(m, qa));
        Self {
            time_s: (ta - tg).abs(),
            tcp_mm: (pa.translation - pg.translation).length(),
            rot_deg: angle_between(pg.rotation, pa.rotation).to_degrees(),
            conf: (wrist_defined && cg != ca).then_some((cg, ca)),
        }
    }

    /// Why the sample is outside the tolerance, or `None`.
    fn reason(&self) -> Option<String> {
        let mut why = Vec::new();
        if self.time_s > TIME_TOL_S + TIME_READ_SLACK_S {
            why.push(format!(
                "time differs by {:.3e} s, more than {TIME_TOL_S:e} s",
                self.time_s
            ));
        }
        if self.tcp_mm > TCP_TOL_MM {
            why.push(format!(
                "TCP position differs by {:.6} mm, more than {TCP_TOL_MM} mm",
                self.tcp_mm
            ));
        }
        if self.rot_deg > ROT_TOL_DEG {
            why.push(format!(
                "TCP rotation differs by {:.6}°, more than {ROT_TOL_DEG}°",
                self.rot_deg
            ));
        }
        if let Some((g, a)) = &self.conf {
            why.push(format!("confdata differs: golden {g:?}, now {a:?}"));
        }
        (!why.is_empty()).then(|| why.join("; "))
    }
}

/// The largest differences met over a file.
#[derive(Default)]
struct Worst {
    compared: usize,
    offending: usize,
    time_s: f64,
    tcp_mm: f64,
    rot_deg: f64,
    conf_flips: usize,
}

/// The per-line comparator of the trajectory files, gathering the largest
/// differences for the failure message.
#[derive(Default)]
struct TrajCompare {
    worst: RefCell<Worst>,
}

impl TrajCompare {
    /// Header lines must be equal; data lines are compared within the
    /// tolerances.
    fn line(&self, _line: usize, golden: &str, actual: &str) -> Result<(), String> {
        if golden.starts_with('#') || actual.starts_with('#') {
            return if golden == actual {
                Ok(())
            } else {
                Err("header lines must be equal".to_owned())
            };
        }
        let g = parse_sample(golden).map_err(|e| format!("the golden line: {e}"))?;
        let a = parse_sample(actual).map_err(|e| format!("the new line: {e}"))?;
        let diff = SampleDiff::between(&g, &a);
        let reason = diff.reason();
        let mut worst = self.worst.borrow_mut();
        worst.compared += 1;
        worst.time_s = worst.time_s.max(diff.time_s);
        worst.tcp_mm = worst.tcp_mm.max(diff.tcp_mm);
        worst.rot_deg = worst.rot_deg.max(diff.rot_deg);
        if diff.conf.is_some() {
            worst.conf_flips += 1;
        }
        match reason {
            None => Ok(()),
            Some(reason) => {
                worst.offending += 1;
                Err(reason)
            }
        }
    }

    /// The helper's message with the case and the figures over the file.
    /// Without a golden file (nothing compared) the helper's message
    /// already says how to make one.
    fn explain(&self, case: &str, message: &str) -> String {
        let w = self.worst.borrow();
        if w.compared == 0 {
            return format!("golden trajectory {case}: {message}");
        }
        format!(
            "golden trajectory {case}: {message}. Over {} compared samples: largest TCP \
             difference {:.6} mm and {:.6}°, largest time difference {:.3e} s, {} confdata \
             change(s); {} sample(s) outside the tolerance ({TCP_TOL_MM} mm, {ROT_TOL_DEG}°, \
             {TIME_TOL_S:e} s, the same confdata). {BLESS_HINT}",
            w.compared, w.tcp_mm, w.rot_deg, w.time_s, w.conf_flips, w.offending
        )
    }
}

/// Compare a case with its fixture (or bless it).
fn check(traj: Result<Traj, String>) -> Result<(), String> {
    let traj = traj?;
    traj.check_sample_grid()?;
    let compare = TrajCompare::default();
    golden::compare_or_bless_with(&fixture(traj.case), &traj.render(), &|n, g, a| {
        compare.line(n, g, a)
    })
    .map_err(|e| compare.explain(traj.case, &e))
}

// --- The cases --------------------------------------------------------------

/// Start and end of the two synchronized joint moves (rad).
const MOVEJ_FROM: [f64; 6] = [0.0, 0.2, -0.3, 0.0, 0.6, 0.0];
const MOVEJ_TO: [f64; 6] = [1.0, 0.5, -0.8, 1.5, -0.4, 2.0];

/// The three postures of the joint fly-by (rad): a real corner in space,
/// with large wrist turns so the axes, not a TCP speed, set the time
/// (measured for M3-c6: flange chords of 497 mm and 370 mm).
const FLYBY_FROM: [f64; 6] = [0.0, 0.3, -0.2, 0.0, 0.5, 0.0];
const FLYBY_VIA: [f64; 6] = [0.3, 0.3, -0.2, 1.4, -0.6, -1.2];
const FLYBY_TO: [f64; 6] = [0.3, 0.6, -0.5, -0.2, 0.7, 0.9];

/// A joint move sampled the way [`plan_joint_chain`] samples a stretch:
/// every `dt` from its start, and a last sample at its end.
fn joint_move_traj(case: &'static str, mv: &JointMove) -> Traj {
    let duration = mv.duration;
    let mut samples = vec![LinearSample {
        t: 0.0,
        joints: mv.sample(0.0),
    }];
    if duration > 0.0 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let steps = (duration / JOINT_DT).ceil().max(1.0) as usize;
        for k in 1..=steps {
            #[allow(clippy::cast_precision_loss)]
            let t = (k as f64 * JOINT_DT).min(duration);
            samples.push(LinearSample {
                t,
                joints: mv.sample(t),
            });
        }
    }
    Traj {
        case,
        sample_dt: JOINT_DT,
        samples,
        stretch_ends: vec![duration],
    }
}

/// `movej-sync`: one synchronized joint move at the axis limits.
fn movej_sync() -> Result<Traj, String> {
    let mv = JointMove::plan(model(), MOVEJ_FROM, MOVEJ_TO, 1.0)
        .map_err(|e| format!("movej-sync: {e}"))?;
    Ok(joint_move_traj("movej-sync", &mv))
}

/// `movej-override-stretched`: the same move at a speed override of 0.5,
/// then slowed evenly to 1.3 times its time.
fn movej_override_stretched() -> Result<Traj, String> {
    let mv = JointMove::plan(model(), MOVEJ_FROM, MOVEJ_TO, 0.5)
        .map_err(|e| format!("movej-override-stretched: {e}"))?;
    let mv = mv.stretched_to(1.3 * mv.duration);
    Ok(joint_move_traj("movej-override-stretched", &mv))
}

/// `movej-flyby-z50`: two joint moves through a z50 fly-by point
/// ([`plan_joint_chain`], M3-c6).
fn movej_flyby_z50() -> Result<Traj, String> {
    let case = "movej-flyby-z50";
    let legs = [
        JointLeg {
            zone_mm: Z50.tcp_mm,
            ..JointLeg::new(FLYBY_VIA)
        },
        JointLeg::new(FLYBY_TO),
    ];
    let chain = plan_joint_chain(model(), &FLYBY_FROM, &legs, tool().translation, JOINT_DT)
        .map_err(|e| format!("{case}: {e}"))?;
    // The case is about the corner: it must really be flown, with the
    // whole z50 zone.
    if chain.stop_after != [false, true] || chain.zone_used_mm.first() != Some(&Z50.tcp_mm) {
        return Err(format!(
            "{case}: the via point is not flown with the full zone (stops {:?}, zones {:?} mm)",
            chain.stop_after, chain.zone_used_mm
        ));
    }
    let stretch_ends = chain
        .seg_end_times
        .iter()
        .zip(&chain.stop_after)
        .filter_map(|(t, stop)| stop.then_some(*t))
        .collect();
    Ok(Traj {
        case,
        sample_dt: JOINT_DT,
        samples: chain.samples,
        stretch_ends,
    })
}

/// A TCP pose.
fn tcp(x: f64, y: f64, z: f64, rotation: DQuat) -> Pose {
    Pose {
        translation: DVec3::new(x, y, z),
        rotation: rotation.normalize(),
    }
}

/// The tool pointing straight down.
fn down() -> DQuat {
    DQuat::from_rotation_y(PI)
}

/// A line between two TCP poses with a predefined speed's TCP speed and
/// zone (`None` for `fine`), the zone's reorientation components
/// included.
fn line(from: &Pose, to: &Pose, v_tcp: f64, zone: Option<ZoneRow>) -> Segment {
    let v_ori = V_ORI_DEG_S.to_radians();
    match zone {
        None => Segment::line(from, to, v_tcp, v_ori, 0.0),
        Some(z) => Segment::line(from, to, v_tcp, v_ori, z.tcp_mm)
            .with_reorientation_zone(z.ori_mm, z.ori_deg.to_radians()),
    }
}

/// A circular move through `cir`, like [`line`].
fn arc(
    case: &str,
    from: &Pose,
    cir: &Pose,
    to: &Pose,
    v_tcp: f64,
    zone: Option<ZoneRow>,
) -> Result<Segment, String> {
    let v_ori = V_ORI_DEG_S.to_radians();
    let zone_mm = zone.map_or(0.0, |z| z.tcp_mm);
    let (segment, flags) = Segment::arc(from, cir, to, v_tcp, v_ori, zone_mm)
        .map_err(|e| format!("{case}: arc refused: {e}"))?;
    if flags.collinear {
        return Err(format!("{case}: the arc's three points count as in line"));
    }
    Ok(match zone {
        None => segment,
        Some(z) => segment.with_reorientation_zone(z.ori_mm, z.ori_deg.to_radians()),
    })
}

/// Plan a chain of linear and circular moves from the TCP pose `start`,
/// and check that its points stop or fly by as the case intends.
fn plan_cartesian(
    case: &'static str,
    start: &Pose,
    segments: &[Segment],
    stops: &[bool],
) -> Result<Traj, String> {
    let m = model();
    let tcp_to_flange = tool().inverse();
    let start_joints = ik::nearest_to_seed(m, &start.compose(tcp_to_flange), &START_NEAR)
        .map_err(|e| format!("{case}: start pose: {e}"))?
        .ok_or_else(|| format!("{case}: the start pose has no solution within the axis ranges"))?
        .joints;
    let mut opts = PathOptions::new(m, PATH_DT);
    opts.tcp_to_flange = tcp_to_flange;
    let plan = path::plan_path(m, start_joints, segments, &opts)
        .map_err(|e| format!("{case}: {e} ({e:?})"))?;
    if plan.stop_after != stops {
        return Err(format!(
            "{case}: the points stop as {:?}, the case intends {stops:?}",
            plan.stop_after
        ));
    }
    // Near a singularity the joints change fast for a small TCP change,
    // so small numerical differences between systems grow there: the
    // cases keep clear of it, and of the planner's whole-path slow-down
    // that such a pass causes.
    if plan.passed_wrist_singularity || plan.time_scale > path::RESIDUAL_STRETCH {
        return Err(format!(
            "{case}: the path comes near the wrist singularity (slowed as a whole by {}); \
             choose a pose further from it",
            plan.time_scale
        ));
    }
    Ok(Traj {
        case,
        sample_dt: PATH_DT,
        samples: plan.samples,
        stretch_ends: vec![plan.duration],
    })
}

/// `movel-reorient`: one line of 400 mm turning the tool 40° about an
/// axis tilted between the tool's X and Z, at v500 (500 mm/s, 500°/s).
fn movel_reorient() -> Result<Traj, String> {
    let from = tcp(1250.0, -200.0, 1050.0, down());
    let tilted = DVec3::new(0.6, 0.0, 0.8);
    let to = tcp(
        1250.0,
        200.0,
        1050.0,
        down() * DQuat::from_axis_angle(tilted, 40.0f64.to_radians()),
    );
    plan_cartesian(
        "movel-reorient",
        &from,
        &[line(&from, &to, 500.0, None)],
        &[true],
    )
}

/// `movec-quarter`: a quarter circle of radius 300 mm about a vertical
/// axis, circle point at 45°, the tool turning with the path (its
/// orientation fixed relative to the circle), at v300.
fn movec_quarter() -> Result<Traj, String> {
    let case = "movec-quarter";
    let center = DVec3::new(1200.0, 0.0, 1000.0);
    let r = 300.0;
    let at = |deg: f64| {
        let a = deg.to_radians();
        center + r * DVec3::new(a.cos(), a.sin(), 0.0)
    };
    let q0 = down() * DQuat::from_rotation_z(0.3);
    let along = |deg: f64| DQuat::from_rotation_z(deg.to_radians()) * q0;
    let pose = |p: DVec3, q: DQuat| tcp(p.x, p.y, p.z, q);
    let from = pose(at(-90.0), along(0.0));
    let cir = pose(at(-45.0), along(45.0));
    let to = pose(at(0.0), along(90.0));
    let segment = arc(case, &from, &cir, &to, 300.0, None)?;
    plan_cartesian(case, &from, &[segment], &[true])
}

/// `blended-corner-z50`: three lines at v1000 with z50 corners (the whole
/// z50 row: 50 mm, 75 mm, 7.5°); the tool turns 20° on the middle line,
/// so one side of each corner turns and the other does not.
fn blended_corner_z50() -> Result<Traj, String> {
    let q20 = down() * DQuat::from_rotation_x(20.0f64.to_radians());
    let p0 = tcp(1100.0, -350.0, 950.0, down());
    let p1 = tcp(1500.0, -350.0, 950.0, down());
    let p2 = tcp(1500.0, 150.0, 1150.0, q20);
    let p3 = tcp(1100.0, 150.0, 1150.0, q20);
    plan_cartesian(
        "blended-corner-z50",
        &p0,
        &[
            line(&p0, &p1, 1000.0, Some(Z50)),
            line(&p1, &p2, 1000.0, Some(Z50)),
            line(&p2, &p3, 1000.0, None),
        ],
        &[false, false, true],
    )
}

/// `blended-line-arc-z20`: a line at v1000, a quarter circle at v300 and a
/// line at v1000, with z20 corners (20 mm, 30 mm, 3°) that really turn
/// (about 31° and 24°).
fn blended_line_arc_z20() -> Result<Traj, String> {
    let case = "blended-line-arc-z20";
    let center = DVec3::new(1300.0, -100.0, 1000.0);
    let r = 300.0;
    let at = |deg: f64| {
        let a = deg.to_radians();
        center + r * DVec3::new(a.cos(), a.sin(), 0.0)
    };
    let q_end = down() * DQuat::from_rotation_z(0.4);
    let p0 = tcp(1000.0, -550.0, 1100.0, down());
    let p1 = tcp(at(-90.0).x, at(-90.0).y, at(-90.0).z, down());
    let cir = tcp(
        at(-45.0).x,
        at(-45.0).y,
        at(-45.0).z,
        down().slerp(q_end, 0.5),
    );
    let p2 = tcp(at(0.0).x, at(0.0).y, at(0.0).z, q_end);
    let p3 = tcp(1450.0, 300.0, 900.0, q_end * DQuat::from_rotation_x(0.2));
    let segments = [
        line(&p0, &p1, 1000.0, Some(Z20)),
        arc(case, &p1, &cir, &p2, 300.0, Some(Z20))?,
        line(&p2, &p3, 1000.0, None),
    ];
    plan_cartesian(case, &p0, &segments, &[false, false, true])
}

/// `fine-junction`: two lines at v800 with a stop point between them; the
/// tool turns 15° on the second.
fn fine_junction() -> Result<Traj, String> {
    let p0 = tcp(1200.0, -300.0, 900.0, down());
    let p1 = tcp(1200.0, 100.0, 900.0, down());
    let p2 = tcp(
        1500.0,
        100.0,
        1200.0,
        down() * DQuat::from_rotation_y(15.0f64.to_radians()),
    );
    plan_cartesian(
        "fine-junction",
        &p0,
        &[line(&p0, &p1, 800.0, None), line(&p1, &p2, 800.0, None)],
        &[true, true],
    )
}

// --- The golden tests ---------------------------------------------------------

#[test]
fn golden_movej_sync() -> Result<(), String> {
    check(movej_sync())
}

#[test]
fn golden_movej_override_stretched() -> Result<(), String> {
    check(movej_override_stretched())
}

#[test]
fn golden_movej_flyby_z50() -> Result<(), String> {
    check(movej_flyby_z50())
}

#[test]
fn golden_movel_reorient() -> Result<(), String> {
    check(movel_reorient())
}

#[test]
fn golden_movec_quarter() -> Result<(), String> {
    check(movec_quarter())
}

#[test]
fn golden_blended_corner_z50() -> Result<(), String> {
    check(blended_corner_z50())
}

#[test]
fn golden_blended_line_arc_z20() -> Result<(), String> {
    check(blended_line_arc_z20())
}

#[test]
fn golden_fine_junction() -> Result<(), String> {
    check(fine_junction())
}

// --- Self-tests ---------------------------------------------------------------

/// A fresh, empty folder under the system's temporary folder.
fn scratch(name: &str) -> Result<PathBuf, String> {
    let dir = std::env::temp_dir().join(format!(
        "openstation-kine-golden-{}-{name}",
        std::process::id()
    ));
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| format!("cannot clear {}: {e}", dir.display()))?;
    }
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir)
}

/// `text` with data sample `index` (0 = the first sample) replaced.
fn with_sample(text: &str, index: usize, t: f64, joints: &[f64; 6]) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines[HEADER_LINES + index] = sample_line(t, joints);
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// Compare `text` with the golden file `path` through the trajectory
/// comparator, never blessing.
fn compare_trajectory(path: &Path, text: &str) -> Result<(), String> {
    let compare = TrajCompare::default();
    golden::compare_or_bless_impl(path, text, false, &|n, g, a| compare.line(n, g, a))
        .map_err(|e| compare.explain("self-test", &e))
}

/// A golden trajectory in a scratch folder, its text, and the sample the
/// tests change (the middle one).
fn scratch_golden(name: &str) -> Result<(PathBuf, PathBuf, String, usize, LinearSample), String> {
    let dir = scratch(name)?;
    let traj = movel_reorient()?;
    let text = traj.render();
    let path = dir.join("movel-reorient.traj");
    golden::compare_or_bless_impl(&path, &text, true, &golden::exact_line)?;
    let index = traj.samples.len() / 2;
    Ok((dir, path, text, index, traj.samples[index]))
}

#[test]
fn comparison_catches_a_0_02_mm_change() -> Result<(), String> {
    let (dir, path, text, index, sample) = scratch_golden("shift")?;
    let m = model();
    let tcp_here = flange_pose(m, &sample.joints).compose(tool()).translation;
    let radius = tcp_here.x.hypot(tcp_here.y);
    for (shift_mm, caught) in [(0.02, true), (0.005, false)] {
        // Turn axis 1 so the TCP moves `shift_mm` on its circle about the
        // axis-1 line (a chord of that length); the tool turns by only
        // shift / radius, about 1e-3°, far inside 0.01°.
        let mut q = sample.joints;
        q[0] += 2.0 * (shift_mm / (2.0 * radius)).asin();
        let moved = (flange_pose(m, &q).compose(tool()).translation - tcp_here).length();
        assert!(
            (moved - shift_mm).abs() < 1e-6,
            "the change moves the TCP {moved} mm, not {shift_mm} mm"
        );
        let result = compare_trajectory(&path, &with_sample(&text, index, sample.t, &q));
        if caught {
            let message = result
                .err()
                .ok_or("a 0.02 mm change passed the comparison")?;
            let line = HEADER_LINES + index + 1;
            assert!(
                message.contains(&format!(":{line}: expected")),
                "the message does not name line {line}: {message}"
            );
            assert!(
                message.contains("TCP position differs by 0.0200"),
                "the message does not give the 0.02 mm: {message}"
            );
            assert!(
                message.contains("1 sample(s) outside the tolerance"),
                "the message does not count one sample: {message}"
            );
            assert!(
                message.contains("OPENSTATION_BLESS=1"),
                "the message does not say how to bless: {message}"
            );
        } else {
            result.map_err(|e| format!("a 0.005 mm change failed the comparison: {e}"))?;
        }
    }
    // The unchanged text passes.
    compare_trajectory(&path, &text)?;
    let _ = fs::remove_dir_all(dir);
    Ok(())
}

#[test]
fn comparison_catches_a_turn_a_late_sample_and_another_configuration() -> Result<(), String> {
    let (dir, path, text, index, sample) = scratch_golden("turn")?;
    let m = model();
    let pose_here = flange_pose(m, &sample.joints).compose(tool());

    // Axis 6 turns the tool about its own axis, on which the TCP lies: the
    // TCP stays where it is and only the orientation changes.
    for (turn_deg, caught) in [(0.02f64, true), (0.005, false)] {
        let mut q = sample.joints;
        q[5] += turn_deg.to_radians();
        let moved =
            (flange_pose(m, &q).compose(tool()).translation - pose_here.translation).length();
        assert!(moved < 1e-9, "turning axis 6 moved the TCP {moved} mm");
        let result = compare_trajectory(&path, &with_sample(&text, index, sample.t, &q));
        match (caught, result) {
            (true, Err(message)) => assert!(
                message.contains("TCP rotation differs by 0.0200"),
                "the message does not give the 0.02°: {message}"
            ),
            (true, Ok(())) => return Err("a 0.02° turn passed the comparison".to_owned()),
            (false, result) => {
                result.map_err(|e| format!("a 0.005° turn failed the comparison: {e}"))?;
            }
        }
    }

    // A sample 3e-9 s late.
    let message = compare_trajectory(
        &path,
        &with_sample(&text, index, sample.t + 3e-9, &sample.joints),
    )
    .err()
    .ok_or("a sample 3e-9 s late passed the comparison")?;
    assert!(message.contains("time differs"), "{message}");

    // The same TCP pose in another configuration: the pose checks pass,
    // the confdata check does not.
    let flange = pose_here.compose(tool().inverse());
    let own = ik::conf_data(m, &sample.joints);
    let other = ik::solve_flange(m, &flange)
        .map_err(|e| format!("the sample's pose: {e}"))?
        .solutions
        .into_iter()
        .find(|s| Some(s.conf) != own && s.joints[4].sin().abs() > 1e-3)
        .ok_or("the sample's pose has no second configuration within the axis ranges")?;
    let message = compare_trajectory(&path, &with_sample(&text, index, sample.t, &other.joints))
        .err()
        .ok_or("another configuration of the same pose passed the comparison")?;
    assert!(message.contains("confdata differs"), "{message}");
    assert!(
        !message.contains("TCP position differs") && !message.contains("TCP rotation differs"),
        "the other configuration should reach the same pose: {message}"
    );

    // A changed header line fails although every number agrees.
    let renamed = text.replacen("# case: movel-reorient", "# case: movel-other", 1);
    let message = compare_trajectory(&path, &renamed)
        .err()
        .ok_or("a changed header passed the comparison")?;
    assert!(message.contains(":2: expected"), "{message}");
    assert!(message.contains("header lines must be equal"), "{message}");

    let _ = fs::remove_dir_all(dir);
    Ok(())
}

#[test]
fn golden_helper_reports_the_first_differing_line() -> Result<(), String> {
    let dir = scratch("helper")?;
    let path = dir.join("lines.txt");
    let exact = &golden::exact_line;
    // Blessing writes the text with LF line endings and creates the folder.
    let nested = dir.join("new-folder").join("lines.txt");
    golden::compare_or_bless_impl(&nested, "one\r\ntwo\r\n", true, exact)?;
    let written = fs::read_to_string(&nested).map_err(|e| e.to_string())?;
    assert_eq!(written, "one\ntwo\n");

    golden::compare_or_bless_impl(&path, "one\ntwo\nthree\nfour\n", true, exact)?;
    golden::compare_or_bless_impl(&path, "one\ntwo\nthree\nfour\n", false, exact)?;

    // Line 3 differs.
    let message = golden::compare_or_bless_impl(&path, "one\ntwo\nTHREE\nfour\n", false, exact)
        .err()
        .ok_or("a different line 3 passed")?;
    assert!(
        message.contains("lines.txt:3: expected `three` got `THREE`"),
        "{message}"
    );

    // The output is shorter: the first line past it is line 3, and both
    // counts are named.
    let message = golden::compare_or_bless_impl(&path, "one\ntwo\n", false, exact)
        .err()
        .ok_or("a shorter output passed")?;
    assert!(
        message.contains("lines.txt:3: expected `three` got (nothing)"),
        "{message}"
    );
    assert!(
        message.contains("the golden file has 4 lines, the output 2"),
        "{message}"
    );

    // The output is longer.
    let message =
        golden::compare_or_bless_impl(&path, "one\ntwo\nthree\nfour\nfive\n", false, exact)
            .err()
            .ok_or("a longer output passed")?;
    assert!(
        message.contains("lines.txt:5: expected (nothing) got `five`"),
        "{message}"
    );
    assert!(
        message.contains("the golden file has 4 lines, the output 5"),
        "{message}"
    );

    // An earlier difference wins over the count, which is still named.
    let message = golden::compare_or_bless_impl(&path, "one\nTWO\n", false, exact)
        .err()
        .ok_or("a shorter, different output passed")?;
    assert!(message.contains("lines.txt:2: expected `two`"), "{message}");
    assert!(
        message.contains("the golden file has 4 lines, the output 2"),
        "{message}"
    );

    // The comparator sees every common line, also after a difference.
    let seen = RefCell::new(Vec::new());
    let counting = |n: usize, g: &str, a: &str| {
        seen.borrow_mut().push(n);
        golden::exact_line(n, g, a)
    };
    let message = golden::compare_or_bless_impl(&path, "one\nTWO\nthree\nFOUR\n", false, &counting)
        .err()
        .ok_or("two different lines passed")?;
    assert!(message.contains("lines.txt:2:"), "{message}");
    assert_eq!(*seen.borrow(), vec![1, 2, 3, 4]);

    // A golden file checked out with CRLF line endings still compares.
    fs::write(&path, "one\r\ntwo\r\n").map_err(|e| e.to_string())?;
    golden::compare_or_bless_impl(&path, "one\ntwo\n", false, exact)?;
    // So does the form that reads OPENSTATION_BLESS (an equal text passes
    // whether this run blesses or not).
    golden::compare_or_bless(&path, "one\ntwo\n")?;

    // No golden file: the message says how to make one.
    let message = golden::compare_or_bless_impl(&dir.join("missing.txt"), "one\n", false, exact)
        .err()
        .ok_or("a missing golden file passed")?;
    assert!(message.contains("no golden file"), "{message}");
    assert!(
        message.contains("bless with OPENSTATION_BLESS=1 (see docs/testing.md)"),
        "{message}"
    );

    let _ = fs::remove_dir_all(dir);
    Ok(())
}
