//! E2E SC-M3-02 and the collision commands: `collision.check` and
//! `collision.matrix` through the OpenStation engine, on a station built
//! with engine commands and on an opened backup (the synthetic sample,
//! written into a temporary folder), with the expected contact time
//! computed by an oracle in this file (plane geometry of a rotation about
//! axis 1), never copied from a run. The same commands through a script
//! (`--exec`), the program itself and the MCP tool layer. The check that
//! follows every station run (`simulate collisions=`), the live
//! highlight's setting (`collision.live`) and its kept scene.
//!
//! Numbers: contact times are compared with the oracle within 1 ms and the
//! contact point within 0.05 mm (the scenario's tolerances); nothing is
//! compared bit for bit with a stored value.

// The tests print the oracle's angles, the times and the check's time for
// the package's notes.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use glam::DVec3;
use kine::collide::BodyKey;
use openstation_app::api::{self, ApiError, Call, Ctx, Outcome};
use openstation_app::hook::AppAutomation;
use openstation_app::state::AppState;
use station_model::scene::Pose;
use std::path::PathBuf;
use virtual_controller::exec::TrajSample;

/// Run one command line on `app` as the Command line and `--exec` do.
fn try_run(app: &mut AppAutomation, line: &str) -> Result<Outcome, ApiError> {
    let call = Call::parse(line).unwrap();
    api::run(
        &mut Ctx {
            app,
            settings: None,
        },
        &call,
    )
}

fn run(app: &mut AppAutomation, line: &str) -> Outcome {
    try_run(app, line).unwrap_or_else(|e| panic!("{line}: {e}"))
}

/// A temporary folder of this test's own.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openstation_collision_e2e_{tag}_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The wall of the scenario: x 0..3000, y 1000..1200, z 0..2500 in the
/// robot's base frame, made with `shape` (whose `at` is the box's minimum
/// corner) and, on a station, renamed `Wall`. With a backup open `rename`
/// renames the backup's routines and data, not the station's parts, so
/// there the wall keeps the name `shape` gave it. Returns the wall's name.
const WALL_SIZE: [f64; 3] = [3000.0, 200.0, 2500.0];
const WALL_Y: f64 = 1000.0;

fn add_wall(app: &mut AppAutomation, base: DVec3) -> String {
    let at = base + DVec3::new(0.0, WALL_Y, 0.0);
    let made = run(
        app,
        &format!(
            "shape kind=box size={},{},{} at={},{},{}",
            WALL_SIZE[0], WALL_SIZE[1], WALL_SIZE[2], at.x, at.y, at.z
        ),
    );
    let name = made.message.strip_prefix("created ").unwrap().to_owned();
    if app.state.cell.is_some() {
        return name;
    }
    run(app, &format!("rename name=\"{name}\" to=Wall"));
    assert!(app.state.object_by_name("Wall").is_ok());
    "Wall".to_owned()
}

/// Where the robot stands before the turn: every axis 0 but axis 5 at 10
/// degrees. At the all-zero pose the wrist is singular (axes 4 and 6 in
/// line) and the virtual controller's inverse kinematics reaches the
/// turned target with axes 4 and 6 turned by -90 and +90 degrees, so the
/// run would not turn axis 1 alone; a slightly bent wrist keeps the turn
/// about the base's Z exact.
const START: &str = "robot.joints deg=0,0,0,0,10,0";
/// The same turned 35 degrees about the base's Z.
const TURNED: &str = "robot.joints deg=35,0,0,0,10,0";

/// The smallest turn of axis 1 (rad, from where the points are now) at
/// which one of `points` (robot-base coordinates; axis 1 is the base's Z
/// through its origin) reaches the plane y = `y_face`, with that point
/// after the turn; `None` when no point ever reaches it in a turn below
/// a quarter. A convex piece turning about Z first touches the plane at a
/// vertex: its largest y is at a vertex, and y = r sin(phi + theta) at
/// each one.
fn first_turn(points: &[DVec3], y_face: f64) -> Option<(f64, DVec3)> {
    let mut best: Option<(f64, DVec3)> = None;
    for p in points {
        let r = p.x.hypot(p.y);
        let phi = p.y.atan2(p.x);
        // y grows with the turn only while phi + theta < pi/2.
        if r < y_face || phi.abs() >= std::f64::consts::FRAC_PI_2 {
            continue;
        }
        let theta = (y_face / r).asin() - phi;
        assert!(
            theta >= 0.0,
            "a point is already past the plane before the turn: {p:?}"
        );
        if best.is_none_or(|(b, _)| theta < b) {
            let (s, c) = theta.sin_cos();
            let turned = DVec3::new(c * p.x - s * p.y, s * p.x + c * p.y, p.z);
            best = Some((theta, turned));
        }
    }
    best
}

/// Every vertex of the robot's bodies at the joints `q`, in robot-base
/// coordinates, by body: links 1 to 6 from the shell pieces, and the
/// tool's collision pieces (the default tip clearance cut off).
fn body_points(state: &AppState, q: &[f64; 6]) -> Vec<(BodyKey, Vec<DVec3>)> {
    let robot = state.robot.as_ref().unwrap();
    let posed = kine::fk::link_transforms(&robot.model, q);
    let shells = station_model::robots::shell_pieces(robot.description);
    let mut out = Vec::new();
    for k in 1..=6_u8 {
        let pts = shells[usize::from(k)]
            .iter()
            .flat_map(|m| m.positions().iter())
            .map(|v| posed[usize::from(k)].transform_point(v.as_dvec3()))
            .collect();
        out.push((BodyKey::Link(k), pts));
    }
    let tool = robot.tool.as_ref().unwrap();
    let pts = tool
        .pieces(openstation_app::collision::DEFAULT_TIP_CLEARANCE_MM)
        .iter()
        .flat_map(|m| m.positions().iter())
        .map(|v| posed[6].transform_point(robot.model.flange_zero.transform_point(v.as_dvec3())))
        .collect();
    out.push((BodyKey::Tool, pts));
    out
}

/// The time at which axis 1, interpolated linearly through the run's own
/// samples, has turned by `theta` from its value at the first sample.
fn time_axis1_turned(traj: &[TrajSample], theta: f64) -> f64 {
    let a0 = traj[0].joints[0];
    for w in traj.windows(2) {
        let (x0, x1) = (w[0].joints[0] - a0, w[1].joints[0] - a0);
        if x0 <= theta && theta <= x1 && x1 > x0 {
            return w[0].t + (theta - x0) / (x1 - x0) * (w[1].t - w[0].t);
        }
    }
    panic!("axis 1 never turns by {theta} rad in the run");
}

/// 35 degrees: the turn of the scenario.
fn turn() -> f64 {
    35.0_f64.to_radians()
}

/// What the scenario checks the first run against: the oracle's contact
/// time of the tool, after asserting that the run turns axis 1 only (from
/// `q0`, by 35 degrees) and that every other body stays clear of the wall
/// by the oracle.
struct Expected {
    t_tool: f64,
    point: DVec3,
}

fn expect_from_oracle(state: &AppState, traj: &[TrajSample], base: DVec3, label: &str) -> Expected {
    // The run turns axis 1 only, from where it starts to 35 degrees more,
    // up to the sample where it gets there. To 1e-5 rad: the taught
    // targets reach the virtual controller as RAPID robtargets with their
    // numbers rounded, and its inverse kinematics lands within some 1e-6
    // rad of the taught axes (measured: 1.5e-6 rad on axis 5); 1e-5 rad
    // moves the tool's tip by at most 0.02 mm, inside the scenario's
    // 0.05 mm and 1 ms.
    const SAME_RAD: f64 = 1e-5;
    let q0 = traj[0].joints;
    let reached = traj
        .iter()
        .position(|s| (s.joints[0] - q0[0] - turn()).abs() < SAME_RAD)
        .unwrap_or_else(|| {
            panic!(
                "{label}: axis 1 never reaches +35 degrees: {:?}",
                traj.iter()
                    .step_by((traj.len() / 12).max(1))
                    .map(|s| (s.t, s.joints.map(f64::to_degrees)))
                    .collect::<Vec<_>>()
            )
        });
    for s in &traj[..=reached] {
        for k in 1..6 {
            assert!(
                (s.joints[k] - q0[k]).abs() < SAME_RAD,
                "{label}: axis {} moves at {} s ({} vs {})",
                k + 1,
                s.t,
                s.joints[k],
                q0[k]
            );
        }
    }
    let bodies = body_points(state, &q0);
    let mut tool = None;
    for (key, pts) in &bodies {
        let first = first_turn(pts, WALL_Y);
        eprintln!(
            "{label}: theta* of {key:?} = {:?} rad (35 deg = {:.4})",
            first.map(|f| f.0),
            turn()
        );
        if *key == BodyKey::Tool {
            tool = first;
        } else {
            // Every other body stays out of the wall's way by a clear
            // margin, so "exactly one event" follows from the oracle.
            assert!(
                first.is_none_or(|(theta, _)| theta > turn() + 0.01),
                "{label}: {key:?} reaches the wall at {first:?} rad"
            );
        }
    }
    let (theta, point) = tool.unwrap_or_else(|| panic!("{label}: the tool never reaches the wall"));
    assert!(
        theta < turn() - 0.01,
        "{label}: the tool reaches the wall only at {theta} rad"
    );
    // The point where it touches lies on the wall's face, inside its x and
    // z ranges, so the plane's answer is the wall's.
    assert!((0.0..=WALL_SIZE[0]).contains(&point.x), "{point:?}");
    assert!((0.0..=WALL_SIZE[2]).contains(&point.z), "{point:?}");
    Expected {
        t_tool: time_axis1_turned(&traj[..=reached], theta),
        point: point + base,
    }
}

/// One source of the scenario: a station or an opened backup.
struct Source<'a> {
    label: &'a str,
    /// The wall's name.
    wall: String,
    /// Where the station file is saved.
    file: PathBuf,
    /// The command that runs the program.
    simulate: &'a str,
}

/// THEN of the first WHEN: exactly one event, the tool against the wall,
/// at the oracle's time to 1 ms, on the face to 0.05 mm; the report is
/// kept with the run and the row names both bodies.
fn assert_the_one_event(app: &AppAutomation, out: &Outcome, want: &Expected, src: &Source<'_>) {
    let label = src.label;
    let report = app.collisions.as_ref().unwrap();
    assert_eq!(
        report.run,
        Some(app.last_sim.as_ref().unwrap().run_id()),
        "{label}"
    );
    assert_eq!(report.events.len(), 1, "{label}: {:?}", report.events);
    let e = &report.events[0];
    assert_eq!(
        (e.a.as_str(), e.b.as_str()),
        ("tTool", src.wall.as_str()),
        "{label}"
    );
    assert_eq!(e.a_key, BodyKey::Tool);
    assert!(e.contact && !e.approximate && !e.starts_in_contact, "{e:?}");
    let t = e.t_contact.unwrap_or(e.t);
    eprintln!(
        "{label}: contact at {t:.6} s, oracle {:.6} s, point {:?}",
        want.t_tool, e.point
    );
    assert!(
        (t - want.t_tool).abs() <= 1e-3,
        "{label}: contact at {t} s, the oracle says {} s",
        want.t_tool
    );
    assert!(
        (e.point.y - want.point.y).abs() <= 0.05,
        "{label}: {:?}",
        e.point
    );
    assert!(
        out.message.starts_with("1 collision in "),
        "{label}: {}",
        out.message
    );
    assert!(
        out.rows[0].contains(&format!("tTool - {}  contact at", src.wall)),
        "{label}: {:?}",
        out.rows
    );
}

/// The steps of SC-M3-02 after the first check, the same for a station and
/// a backup: the pair off, undo, saved and opened again, reset, the pose.
fn matrix_undo_save_reset_pose(app: &mut AppAutomation, want: &Expected, src: &Source<'_>) {
    let (label, wall) = (src.label, src.wall.as_str());
    let samples = app.last_sim.as_ref().unwrap().report.trajectory.len();
    // WHEN the pair is turned off and the run checked again: no event.
    let off_line = format!("collision.matrix a=tTool b=\"{wall}\" on=false");
    let off = run(app, &off_line);
    assert_eq!(off.message, "1 pair turned off", "{label}");
    assert_eq!(off.rows, [format!("tTool - {wall}: off")], "{label}");
    let clear = run(app, "collision.check");
    assert!(
        clear
            .message
            .starts_with(&format!("no collision in {samples} positions")),
        "{label}: {}",
        clear.message
    );
    assert!(app.collisions.as_ref().unwrap().events.is_empty());
    // WHEN undo: the event is back.
    run(app, "undo");
    let back = run(app, "collision.check");
    assert_the_one_event(app, &back, want, src);
    // WHEN off again, saved and opened again: still off.
    run(app, &off_line);
    run(app, &format!("save path=\"{}\"", src.file.display()));
    let text = std::fs::read_to_string(&src.file).unwrap();
    assert!(text.contains("\"collision\""), "{label}");
    run(app, &format!("open path=\"{}\"", src.file.display()));
    let wall_id = app.state.object_by_name(wall).unwrap();
    assert_eq!(
        app.state.collision.overrides,
        [(BodyKey::Tool, BodyKey::Object(wall_id.0), false)],
        "{label}"
    );
    let listed = run(app, "collision.matrix");
    assert!(
        listed
            .rows
            .contains(&format!("tTool - {wall}: off (you turned it off)")),
        "{label}: {:?}",
        listed.rows
    );
    run(app, START);
    run(app, src.simulate);
    assert!(
        run(app, "collision.check")
            .message
            .starts_with("no collision")
    );
    // collision.matrix reset=true turns it on again.
    let reset = run(app, "collision.matrix reset=true");
    assert_eq!(reset.message, "every pair back to its default", "{label}");
    assert!(app.state.collision.overrides.is_empty());
    let again = run(app, "collision.check");
    assert_eq!(again.message.split(" in ").next(), Some("1 collision"));
    // The robot at the event's joints and 0.01 rad further on axis 1: the
    // pose check reports the pair.
    let report = app.collisions.clone().unwrap();
    let traj = &app.last_sim.as_ref().unwrap().report.trajectory;
    let mut q = openstation_app::program::joints_at(traj, report.events[0].t).unwrap();
    q[0] += 0.01;
    let deg: Vec<String> = q.iter().map(|j| j.to_degrees().to_string()).collect();
    run(app, &format!("robot.joints deg={}", deg.join(",")));
    let pose = run(app, "collision.check what=pose");
    assert_eq!(
        pose.message, "1 pair in contact at the robot's pose",
        "{label}: {:?}",
        pose.rows
    );
    assert!(
        pose.rows[0].starts_with(&format!("tTool - {wall}  contact at")),
        "{label}"
    );
}

#[test]
fn sc_m3_02_collision_check_reports_the_pair_and_contact_time() {
    let dir = scratch("sc_m3_02");
    let mut app = AppAutomation::default();
    // GIVEN a new station: the IRB 4600 with the default tool (TCP 300 mm
    // out), the wall, and a path with a MoveJ from where the robot stands
    // to the same target turned 35 degrees about the base's Z.
    run(&mut app, "station.new");
    {
        let robot = app.state.robot.as_ref().unwrap();
        assert_eq!(robot.joints, [0.0; 6]);
        assert_eq!(robot.tool.as_ref().unwrap().name, "tTool");
        assert_eq!(
            app.state.station.world_pose(robot.base).unwrap(),
            Pose::IDENTITY
        );
    }
    let src = Source {
        label: "station",
        wall: add_wall(&mut app, DVec3::ZERO),
        file: dir.join("sc_m3_02.ostation"),
        simulate: "simulate",
    };
    run(&mut app, "path.new name=Turn");
    run(&mut app, START);
    run(
        &mut app,
        "path.teach path=Turn kind=j name=pTurnFrom zone=fine",
    );
    run(&mut app, TURNED);
    run(
        &mut app,
        "path.teach path=Turn kind=j name=pTurnTo zone=fine",
    );
    run(&mut app, START);
    // WHEN simulate; collision.check
    run(&mut app, src.simulate);
    let traj = app.last_sim.as_ref().unwrap().report.trajectory.clone();
    let want = expect_from_oracle(&app.state, &traj, DVec3::ZERO, src.label);
    let out = run(&mut app, "collision.check");
    eprintln!("station: {}", out.message);
    assert_the_one_event(&app, &out, &want, &src);
    matrix_undo_save_reset_pose(&mut app, &want, &src);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sc_m3_02_on_an_opened_backup() {
    let dir = scratch("sc_m3_02_backup");
    let backup = dir.join("SampleCell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let mut app = AppAutomation::default();
    // GIVEN the synthetic backup, opened through the engine, with the
    // default tool mounted (no engine command mounts a tool), the wall
    // and two MoveJ taught at the start of Seam_1: where the robot stands
    // and the same turned 35 degrees about the base's Z.
    run(&mut app, &format!("open path=\"{}\"", backup.display()));
    assert!(app.state.cell.is_some());
    {
        let AppState { robot, station, .. } = &mut app.state;
        robot
            .as_mut()
            .unwrap()
            .set_tool(station, Some(openstation_app::robot::ToolDef::default()))
            .unwrap();
    }
    let base = {
        let robot = app.state.robot.as_ref().unwrap();
        let pose = app.state.station.world_pose(robot.base).unwrap();
        // The wall is placed in world axes: the oracle needs the base
        // turned by nothing.
        assert!(pose.rotation.angle_between(glam::DQuat::IDENTITY) < 1e-12);
        pose.translation
    };
    let src = Source {
        label: "backup",
        wall: add_wall(&mut app, base),
        file: dir.join("sc_m3_02_backup.ostation"),
        simulate: "simulate entry=Seam_1",
    };
    run(&mut app, START);
    run(
        &mut app,
        "path.teach path=Seam_1 kind=j before=Seam_1:1 name=pTurnFrom zone=fine",
    );
    run(&mut app, TURNED);
    run(
        &mut app,
        "path.teach path=Seam_1 kind=j after=Seam_1:1 name=pTurnTo zone=fine",
    );
    run(&mut app, START);
    // WHEN simulate (the routine); collision.check
    run(&mut app, src.simulate);
    let traj = app.last_sim.as_ref().unwrap().report.trajectory.clone();
    let want = expect_from_oracle(&app.state, &traj, base, src.label);
    let out = run(&mut app, "collision.check");
    eprintln!("backup: {}", out.message);
    assert_the_one_event(&app, &out, &want, &src);
    assert!(
        out.rows
            .iter()
            .any(|r| r.starts_with("note: a backup is checked")),
        "{:?}",
        out.rows
    );
    matrix_undo_save_reset_pose(&mut app, &want, &src);
    assert!(app.state.cell.is_some(), "the backup is open again");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The demo station in the engine, as it opens: the IRB 4600 without a
/// tool (a station's robot without one has no tool body), the Table and
/// the Plate.
fn demo_without_tool() -> AppAutomation {
    AppAutomation::new(AppState::demo())
}

/// The demo station with the default tool mounted (TCP 300 mm out; no
/// engine command mounts a tool): the IRB 4600 with `tTool`, the Table and
/// the Plate.
fn demo() -> AppAutomation {
    let mut app = demo_without_tool();
    {
        let AppState { robot, station, .. } = &mut app.state;
        robot
            .as_mut()
            .unwrap()
            .set_tool(station, Some(openstation_app::robot::ToolDef::default()))
            .unwrap();
    }
    app
}

#[test]
fn the_demo_run_is_checked_through_the_engine() {
    // The demo station with the default tool, its program run, then
    // checked by the command (the time is printed for the package's notes,
    // in a debug and an optimized build; timings are not asserted).
    let mut app = demo();
    run(&mut app, "simulate");
    let out = run(&mut app, "collision.check");
    let report = app.collisions.as_ref().unwrap();
    eprintln!(
        "demo run via collision.check: {} ({} positions in {:.4} s, {} cores)",
        out.message,
        report.samples,
        report.elapsed_s,
        std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
    );
    // The demo's program is clear of the table and the plate.
    assert!(
        out.message.starts_with("no collision in "),
        "{}",
        out.message
    );
    assert!(!report.tool_stub);
}

/// The demo station as it opens (no tool mounted): `simulate` says its
/// check found nothing and the report has no event. The flange works on
/// the plate there; no stub stands for a tool on a station.
#[test]
fn the_demo_run_reports_no_collision() {
    let mut app = demo_without_tool();
    let out = run(&mut app, "simulate");
    assert!(out.message.starts_with("ran main: "), "{}", out.message);
    assert!(
        out.message.contains("; no collision in "),
        "{}",
        out.message
    );
    let run_id = app.last_sim.as_ref().unwrap().run_id();
    let report = app.collisions.as_ref().unwrap();
    assert_eq!(report.run, Some(run_id));
    assert!(report.samples > 10);
    assert!(report.events.is_empty(), "{:?}", report.events);
    assert!(!report.tool_stub && report.no_tool_body);
    // The command's rows say what was checked, and no stub.
    let checked = run(&mut app, "collision.check");
    assert!(
        checked.message.starts_with("no collision in "),
        "{}",
        checked.message
    );
    assert!(
        checked.rows.contains(
            &"note: no tool is mounted: the robot's base and links were checked, nothing \
              beyond the flange, and link 6's last 5 mm before the flange's face (the TCP) were \
              left out as a tool's tip is"
                .to_owned()
        ),
        "{:?}",
        checked.rows
    );
    assert!(
        !checked.rows.iter().any(|r| r.contains("stub")),
        "{:?}",
        checked.rows
    );
}

/// On a station whose robot has no tool, `tip=` cuts link 6 before the
/// flange's face (the TCP): a tip that leaves none of it is refused by name,
/// limited to link 6 or not, at a pose or along the run; the note says how
/// much was left out, and that nothing was with `tip=0`.
#[test]
fn a_tip_that_leaves_none_of_link6_is_refused_by_the_engine() {
    let mut app = demo_without_tool();
    run(&mut app, "simulate collisions=false");
    for line in [
        "collision.check what=pose tip=30 bodies=IRB4600_link6",
        "collision.check what=pose tip=30",
        "collision.check tip=30 bodies=IRB4600_link6",
        "collision.check tip=30",
    ] {
        let err = try_run(&mut app, line).unwrap_err();
        assert!(
            err.message.starts_with(
                "IRB4600_link6 is not checked: a tip clearance of 30 mm leaves none of it"
            ),
            "{line}: {err}"
        );
        assert!(
            err.message.ends_with("give a smaller tip="),
            "{line}: {err}"
        );
    }
    assert!(app.collisions.is_none());
    // 20 mm takes the flange's disc whole and leaves the hub: checked, and
    // the note says so.
    let note = |out: &Outcome| {
        out.rows
            .iter()
            .find(|r| r.starts_with("note: no tool is mounted"))
            .cloned()
            .unwrap_or_default()
    };
    let deep = run(&mut app, "collision.check what=pose tip=20");
    let row = note(&deep);
    assert!(
        row.contains("link 6's last 20 mm before the flange's face (the TCP) were left out")
            && row.contains(" pieces whole)"),
        "{:?}",
        deep.rows
    );
    let whole = run(&mut app, "collision.check what=pose tip=0");
    assert_eq!(
        note(&whole),
        "note: no tool is mounted: the robot's base and links were checked, nothing beyond the \
         flange; link 6 was checked whole, up to the flange's face",
        "{:?}",
        whole.rows
    );
}

/// On a station whose robot has no tool, the tool names no body: every
/// collision command that names it (`tool`, `tool0`) is refused by name
/// with the reason, never answered "clear"; the matrix lists no pair of it
/// (a pair kept from when a tool was mounted comes back with the tool).
#[test]
fn a_station_without_a_tool_refuses_the_tool_by_name() {
    let mut app = demo_without_tool();
    run(&mut app, "simulate collisions=false");
    let undo_before = app.state.journal.undo_len();
    for (line, word) in [
        ("collision.check bodies=tool", "tool"),
        ("collision.check what=pose bodies=tool0", "tool0"),
        ("collision.check bodies=links,tool", "tool"),
        ("collision.matrix a=tool0 b=Table on=false", "tool0"),
        ("collision.matrix a=Table b=tool on=false", "tool"),
    ] {
        let err = try_run(&mut app, line).unwrap_err();
        assert!(
            err.message.starts_with(&format!(
                "{word} names no collision body here: no tool is mounted on the station's robot"
            )),
            "{line}: {err}"
        );
        assert!(err.message.contains("Robot tab's Tool section"), "{err}");
        assert!(err.unknown.is_none(), "{line}: a refusal, not a question");
    }
    assert_eq!(app.state.journal.undo_len(), undo_before);
    assert!(app.collisions.is_none());
    // A pair of the tool set while one was mounted: listed then, not once
    // the tool is off, back when it is mounted again.
    let tool = openstation_app::robot::ToolDef::default();
    let mount = |app: &mut AppAutomation, t: Option<openstation_app::robot::ToolDef>| {
        let AppState { robot, station, .. } = &mut app.state;
        robot.as_mut().unwrap().set_tool(station, t).unwrap();
    };
    mount(&mut app, Some(tool.clone()));
    run(&mut app, "collision.matrix a=tTool b=Table on=false");
    let pair = "tTool - Table: off (you turned it off)".to_owned();
    assert!(run(&mut app, "collision.matrix").rows.contains(&pair));
    mount(&mut app, None);
    let listed = run(&mut app, "collision.matrix");
    assert!(
        listed
            .message
            .starts_with("6 pairs off (6 by default, 0 by you)"),
        "{}",
        listed.message
    );
    assert!(
        !listed
            .rows
            .iter()
            .any(|r| r.to_ascii_lowercase().contains("tool")),
        "{:?}",
        listed.rows
    );
    mount(&mut app, Some(tool));
    assert!(run(&mut app, "collision.matrix").rows.contains(&pair));
}

#[test]
fn collision_matrix_acts_on_all_listed_pairs_in_one_step() {
    let mut app = demo();
    let undo_before = app.state.journal.undo_len();
    // Six links by two parts: twelve pairs, one step.
    let out = run(&mut app, "collision.matrix a=links b=parts on=false");
    assert_eq!(out.message, "12 pairs turned off");
    assert_eq!(out.rows.len(), 12);
    assert!(out.rows.contains(&"IRB4600_link3 - Table: off".to_owned()));
    assert_eq!(app.state.journal.undo_len(), undo_before + 1);
    let table = app.state.object_by_name("Table").unwrap();
    let plate = app.state.object_by_name("Plate").unwrap();
    for k in 1..=6 {
        for part in [table, plate] {
            assert!(
                app.state.collision.overrides.contains(&(
                    BodyKey::Link(k),
                    BodyKey::Object(part.0),
                    false
                )),
                "link {k} - {part:?}"
            );
        }
    }
    assert_eq!(app.state.collision.overrides.len(), 12);
    // Every pair is in the listing, with its reason.
    let listed = run(&mut app, "collision.matrix");
    assert!(
        listed
            .message
            .starts_with("19 pairs off (7 by default, 12 by you)"),
        "{}",
        listed.message
    );
    assert!(listed.rows.contains(
        &"IRB4600_link1 - IRB4600_link2: off (next to each other on the arm)".to_owned()
    ));
    // Within one list: every pair of the bodies named, the base and the
    // parts never (they are never checked against each other).
    let out = run(&mut app, "collision.matrix a=robot,parts on=true");
    assert!(
        out.message
            .starts_with("33 pairs turned on (3 left out: never checked)"),
        "{}",
        out.message
    );
    assert!(
        app.state.collision.overrides.len() == 6,
        "{:?}",
        app.state.collision.overrides
    );
    // The six neighbour pairs turned on against their default are kept.
    assert!(
        app.state
            .collision
            .overrides
            .iter()
            .all(|(a, b, on)| *on && a.is_robot() && b.is_robot())
    );
    assert_eq!(app.state.journal.undo_len(), undo_before + 2);
    run(&mut app, "undo");
    assert_eq!(app.state.collision.overrides.len(), 12);
}

#[test]
fn collision_matrix_rejects_unknown_names() {
    let mut app = demo();
    let undo_before = app.state.journal.undo_len();
    for line in [
        "collision.matrix a=Tabel b=tool on=false",
        "collision.matrix a=tool b=Pla*x on=false",
        "collision.check what=pose bodies=Tabel",
    ] {
        let err = try_run(&mut app, line).unwrap_err();
        assert!(err.unknown.is_some(), "{line}: {err:?}");
        assert!(
            err.message.contains("names no collision body"),
            "{line}: {err}"
        );
    }
    assert_eq!(app.state.journal.undo_len(), undo_before);
    assert!(app.state.collision.overrides.is_empty());
}

#[test]
fn collision_check_pose_without_run() {
    let mut app = demo();
    // The run's check needs a run; the pose's does not.
    let err = try_run(&mut app, "collision.check").unwrap_err();
    assert!(err.message.contains("simulate first"), "{err}");
    let clear = run(&mut app, "collision.check what=pose");
    assert_eq!(clear.message, "no pair in contact at the robot's pose");
    // A tool is mounted: no note says one is missing.
    assert!(
        !clear
            .rows
            .iter()
            .any(|r| r.starts_with("note: no tool is mounted")),
        "{:?}",
        clear.rows
    );
    // A box 25 mm out of the flange, inside the tool's body there.
    let flange = {
        let robot = app.state.robot.as_ref().unwrap();
        app.state
            .station
            .world_pose(robot.base)
            .unwrap()
            .compose(kine::fk::flange_pose(&robot.model, &robot.joints))
    };
    let centre = flange.transform_point(DVec3::new(0.0, 0.0, 25.0));
    let corner = centre - DVec3::splat(5.0);
    let made = run(
        &mut app,
        &format!(
            "shape kind=box size=10,10,10 at={},{},{}",
            corner.x, corner.y, corner.z
        ),
    );
    let name = made.message.strip_prefix("created ").unwrap().to_owned();
    let hit = run(&mut app, "collision.check what=pose");
    assert_eq!(hit.message, "1 pair in contact at the robot's pose");
    assert!(
        hit.rows[0].starts_with(&format!("tTool - {name}  contact at")),
        "{:?}",
        hit.rows
    );
    // Limited to the links, the tool's contact is not looked at.
    let links = run(&mut app, "collision.check what=pose bodies=links");
    assert_eq!(links.message, "no pair in contact at the robot's pose");
    // With a clearance, near misses come too (the clamp's neighbours on
    // the arm are within 100 mm of it).
    let near = run(&mut app, "collision.check what=pose clearance=100");
    assert!(
        near.message.contains("closer than 100 mm"),
        "{}",
        near.message
    );
    // A pose check keeps no report: reports belong to runs.
    assert!(app.collisions.is_none());
}

#[test]
fn collision_matrix_without_on_is_refused() {
    let mut app = demo();
    let undo_before = app.state.journal.undo_len();
    for (line, says) in [
        ("collision.matrix a=tool", "say on=true or on=false"),
        ("collision.matrix b=Table on=false", "b=… needs a=…"),
        ("collision.matrix on=false", "on=… needs a=…"),
        (
            "collision.matrix reset=true a=tool on=true",
            "it takes no a=…",
        ),
        ("collision.matrix a=tool on=false", "names one body"),
        ("collision.matrix a=Table b=Plate on=false", "never checked"),
        (
            "collision.matrix a=tool b=Table on=maybe",
            "not true or false",
        ),
        ("collision.matrix clearance=-1", "not a distance"),
        ("collision.check clearance=-2", "not a distance"),
        ("collision.check what=later", "is not one of run, pose"),
    ] {
        let err = try_run(&mut app, line).unwrap_err();
        assert!(err.message.contains(says), "{line}: {err}");
    }
    assert_eq!(app.state.journal.undo_len(), undo_before);
    // Without a robot there is no matrix.
    let mut empty = AppAutomation::default();
    let err = try_run(&mut empty, "collision.matrix").unwrap_err();
    assert!(err.message.contains("no robot"), "{err}");
}

#[test]
fn collision_matrix_is_one_undo_step() {
    let mut app = demo();
    let undo_before = app.state.journal.undo_len();
    let out = run(
        &mut app,
        "collision.matrix a=tool,links b=parts on=false clearance=5",
    );
    assert_eq!(out.message, "14 pairs turned off; clearance 5 mm");
    let after = app.state.collision.clone();
    assert_eq!(after.overrides.len(), 14);
    assert_eq!(after.clearance_mm, 5.0);
    assert_eq!(app.state.journal.undo_len(), undo_before + 1);
    // The same again changes nothing and records nothing.
    let again = run(
        &mut app,
        "collision.matrix a=tool,links b=parts on=false clearance=5",
    );
    assert!(
        again.message.starts_with("nothing changed"),
        "{}",
        again.message
    );
    assert_eq!(app.state.journal.undo_len(), undo_before + 1);
    // Undo puts back every pair the call changed and the clearance.
    run(&mut app, "undo");
    assert_eq!(
        app.state.collision,
        openstation_app::collision::CollisionSettings::default()
    );
    run(&mut app, "redo");
    assert_eq!(app.state.collision, after);
    // A check takes the station's clearance unless it says otherwise.
    let pose = run(&mut app, "collision.check what=pose");
    assert!(
        pose.rows
            .iter()
            .any(|r| r == "note: pairs closer than 5 mm are listed as near misses"),
        "{:?}",
        pose.rows
    );
    // The clearance alone, and a reset with it, are one step each.
    run(&mut app, "collision.matrix clearance=0");
    assert_eq!(app.state.journal.undo_len(), undo_before + 2);
    run(&mut app, "collision.matrix reset=true");
    assert!(app.state.collision.overrides.is_empty());
    assert_eq!(app.state.journal.undo_len(), undo_before + 3);
}

#[test]
fn collision_bodies_of_a_step_assembly_are_its_placed_parts() {
    let dir = scratch("assembly");
    let sample =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../e2e/samples/spline-assembly.step");
    let mut app = AppAutomation::default();
    run(&mut app, "station.new");
    run(&mut app, &format!("import path=\"{}\"", sample.display()));
    // Each placed part is a body of its own, by its name (spaces in it).
    let out = run(&mut app, "collision.matrix a=tool b=parts on=false");
    assert_eq!(out.message, "5 pairs turned off", "{:?}", out.rows);
    for name in [
        "SplinePlate",
        "SplinePlate 2",
        "Pillow",
        "Pillow 2",
        "InchBlock",
    ] {
        assert!(
            out.rows.contains(&format!("tTool - {name}: off")),
            "{name}: {:?}",
            out.rows
        );
    }
    let one = run(
        &mut app,
        "collision.matrix a=\"SplinePlate 2\" b=tool on=true",
    );
    assert_eq!(one.rows, ["tTool - SplinePlate 2: on"]);
    // Saved and opened again, the pairs name the same parts.
    let file = dir.join("assembly.ostation");
    run(&mut app, &format!("save path=\"{}\"", file.display()));
    run(&mut app, &format!("open path=\"{}\"", file.display()));
    let listed = run(&mut app, "collision.matrix");
    for name in ["SplinePlate", "Pillow", "Pillow 2", "InchBlock"] {
        assert!(
            listed
                .rows
                .contains(&format!("tTool - {name}: off (you turned it off)")),
            "{name}: {:?}",
            listed.rows
        );
    }
    assert!(
        !listed.rows.iter().any(|r| r.contains("SplinePlate 2")),
        "{:?}",
        listed.rows
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn collision_commands_run_from_a_script_as_from_the_command_line() {
    // What `--script` and `--exec` run: the engine's script runner.
    let mut app = AppAutomation::default();
    let done = api::run_script(
        &mut Ctx {
            app: &mut app,
            settings: None,
        },
        &format!(
            "station.new\nshape kind=box size=3000,200,2500 at=0,1000,0\n\
             rename name=Box_1 to=Wall\npath.new name=Turn\n{START}\n\
             path.teach path=Turn kind=j name=pA zone=fine\n{TURNED}\n\
             path.teach path=Turn kind=j name=pB zone=fine\n{START}\nsimulate\n\
             collision.check; collision.matrix a=tTool b=Wall on=false; collision.check"
        ),
    )
    .unwrap();
    let said: Vec<&str> = done.iter().map(|(_, o)| o.message.as_str()).collect();
    let n = said.len();
    assert!(said[n - 3].starts_with("1 collision in "), "{said:?}");
    assert_eq!(said[n - 2], "1 pair turned off");
    assert!(said[n - 1].starts_with("no collision in "), "{said:?}");
}

#[test]
fn collision_commands_run_through_exec_in_the_program() {
    let exe = env!("CARGO_BIN_EXE_openstation-app");
    let commands = format!(
        "station.new; shape kind=box size=3000,200,2500 at=0,1000,0; rename name=Box_1 to=Wall; \
         path.new name=Turn; {START}; path.teach path=Turn kind=j name=pA zone=fine; {TURNED}; \
         path.teach path=Turn kind=j name=pB zone=fine; {START}; simulate; collision.check; \
         collision.matrix a=tTool b=Wall on=false; collision.matrix; collision.check"
    );
    let out = std::process::Command::new(exe)
        .args(["--exec", &commands])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for want in [
        "> collision.check",
        "  1 collision in ",
        "tTool - Wall  contact at",
        "  1 pair turned off",
        "tTool - Wall: off (you turned it off)",
        "  no collision in ",
    ] {
        assert!(stdout.contains(want), "{want:?} not in:\n{stdout}");
    }
}

#[test]
fn collision_commands_are_tools_of_the_mcp_layer() {
    use mcp::{NoPeer, Session, json};
    use openstation_app::mcpserve::Headless;
    use openstation_app::settings::PermissionMode;
    let call = |h: &mut Headless, name: &str, args: mcp::Value| {
        let result = Session::new()
            .request(
                "tools/call",
                &json!({"name": name, "arguments": args}),
                h,
                &mut NoPeer,
            )
            .unwrap();
        result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    };
    // Asked first: the change is tried on a copy and shown, not made.
    let mut ask = Headless {
        app: demo(),
        mode: PermissionMode::Ask,
    };
    let listed = Session::new()
        .request("tools/list", &json!({}), &mut ask, &mut NoPeer)
        .unwrap();
    let names: Vec<&str> = listed["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"collision_check"), "{names:?}");
    assert!(names.contains(&"collision_matrix"), "{names:?}");
    let shown = call(
        &mut ask,
        "collision_matrix",
        json!({"a": "tool", "b": "Table", "on": false}),
    );
    assert!(shown.contains("the collision matrix changes"), "{shown}");
    assert!(ask.app.state.collision.overrides.is_empty());
    // In Auto the change is made, and the check reads at once.
    let mut auto = Headless {
        app: demo(),
        mode: PermissionMode::Auto,
    };
    call(
        &mut auto,
        "collision_matrix",
        json!({"a": "tool", "b": "Table", "on": false}),
    );
    assert_eq!(auto.app.state.collision.overrides.len(), 1);
    let pose = call(&mut auto, "collision_check", json!({"what": "pose"}));
    assert!(pose.contains("at the robot's pose"), "{pose}");
    call(&mut auto, "simulate", json!({}));
    let run_check = call(&mut auto, "collision_check", json!({}));
    assert!(run_check.contains(" positions ("), "{run_check}");
    assert!(auto.app.collisions.is_some());
}

/// SC-M3-02's station, made with engine commands: the IRB 4600 with the
/// default tool, the Wall, and the path that turns axis 1 by 35 degrees
/// into it (the tool reaches the wall on the way; the robot stands at the
/// start).
fn scenario_station(app: &mut AppAutomation) {
    run(app, "station.new");
    add_wall(app, DVec3::ZERO);
    run(app, "path.new name=Turn");
    run(app, START);
    run(app, "path.teach path=Turn kind=j name=pTurnFrom zone=fine");
    run(app, TURNED);
    run(app, "path.teach path=Turn kind=j name=pTurnTo zone=fine");
    run(app, START);
}

/// The station's run is checked for collisions by itself (decision D24):
/// `simulate` fills the run's report and says what it found; with
/// `collisions=false` it does not; an opened backup's run is not checked
/// by itself.
#[test]
fn station_simulate_runs_the_collision_check() {
    let mut app = AppAutomation::default();
    scenario_station(&mut app);
    // WHEN simulate: the run, then its check.
    let out = run(&mut app, "simulate");
    assert!(out.message.starts_with("ran main: "), "{}", out.message);
    assert!(out.message.contains("; 1 collision in "), "{}", out.message);
    let run_id = app.last_sim.as_ref().unwrap().run_id();
    let report = app.collisions.clone().unwrap();
    assert_eq!(report.run, Some(run_id));
    assert_eq!(report.events.len(), 1, "{:?}", report.events);
    assert_eq!(
        (report.events[0].a.as_str(), report.events[0].b.as_str()),
        ("tTool", "Wall")
    );
    // It is the check collision.check makes of that run (the same code on
    // the same run in this test: the same events).
    run(&mut app, "collision.check");
    assert_eq!(app.collisions.as_ref().unwrap().events, report.events);
    // WHEN simulate collisions=false: the run alone, nothing checked.
    let out = run(&mut app, "simulate collisions=false");
    assert!(!out.message.contains("collision"), "{}", out.message);
    assert!(app.collisions.is_none());
    assert_ne!(app.last_sim.as_ref().unwrap().run_id(), run_id);
    // A value that is not true or false is refused before anything runs.
    let before = app.last_sim.as_ref().unwrap().run_id();
    let err = try_run(&mut app, "simulate collisions=maybe").unwrap_err();
    assert!(err.message.contains("collisions=maybe"), "{err}");
    assert_eq!(app.last_sim.as_ref().unwrap().run_id(), before);
    // The station's clearance is the check's: near misses come too.
    run(&mut app, "collision.matrix clearance=5");
    run(&mut app, "simulate");
    assert_eq!(app.collisions.as_ref().unwrap().clearance_mm, 5.0);

    // An opened backup's run leaves the report empty; asked for, it says
    // how to check.
    let dir = scratch("simulate_checks");
    let backup = dir.join("SampleCell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let mut cell = AppAutomation::default();
    run(&mut cell, &format!("open path=\"{}\"", backup.display()));
    let out = run(&mut cell, "simulate");
    assert!(cell.collisions.is_none());
    assert!(!out.message.contains("collision"), "{}", out.message);
    let out = run(&mut cell, "simulate collisions=true");
    assert!(cell.collisions.is_none());
    assert!(
        out.message.contains("run collision.check"),
        "{}",
        out.message
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `collision.live` is a per-user setting: kept in the settings' text and
/// read back (on an in-memory settings value, as the smoke run keeps them:
/// never the user's file), off in a file without the line, and refused
/// without a window with the way to check a pose instead.
#[test]
fn collision_live_setting_round_trips() {
    use openstation_app::settings::Settings;
    let mut settings = Settings::in_memory();
    assert!(!settings.collision_live());
    let mut app = AppAutomation::default();
    let live = |app: &mut AppAutomation, s: &mut Settings, line: &str| {
        api::run(
            &mut Ctx {
                app,
                settings: Some(s),
            },
            &Call::parse(line).unwrap(),
        )
    };
    let on = live(&mut app, &mut settings, "collision.live on=true").unwrap();
    assert!(
        on.message.starts_with("live collision highlight on"),
        "{}",
        on.message
    );
    assert!(settings.collision_live());
    let text = settings.to_text();
    assert!(text.contains("collision_live = on"), "{text}");
    assert!(Settings::parse(&text).collision_live());
    // With nothing, it says whether it is on.
    let asked = live(&mut app, &mut settings, "collision.live").unwrap();
    assert_eq!(asked.message, on.message);
    let off = live(&mut app, &mut settings, "collision.live on=false").unwrap();
    assert_eq!(off.message, "live collision highlight off");
    assert!(!Settings::parse(&settings.to_text()).collision_live());
    // A settings file from before the switch loads with it off.
    assert!(!Settings::parse("theme = light\nscale = 1.2\n").collision_live());
    // A bad value changes nothing.
    assert!(live(&mut app, &mut settings, "collision.live on=maybe").is_err());
    assert!(!settings.collision_live());
    // It changes nothing of the station: no undo step.
    assert_eq!(app.state.journal.undo_len(), 0);
    // Without a window (a script, --exec) there is no highlight to switch.
    let err = try_run(&mut app, "collision.live on=true").unwrap_err();
    assert!(err.message.contains("collision.check what=pose"), "{err}");
}

/// The live highlight checks on a kept scene: jogging checks again on the
/// same scene; the scene is built again only when the station changes (an
/// edit, an undo, another station) or the highlight is switched on again.
#[test]
fn live_scene_is_rebuilt_only_when_the_station_changes() {
    use openstation_app::collision::LiveCheck;
    use std::time::Duration;
    let mut app = AppAutomation::default();
    scenario_station(&mut app);
    let mut live = LiveCheck::new();
    let settle = |live: &mut LiveCheck| assert!(live.wait(Duration::from_secs(120)));
    let tool_wall = |live: &LiveCheck| {
        live.hits()
            .iter()
            .any(|h| h.a_key == BodyKey::Tool && h.b == "Wall")
    };
    // Switched on: the scene is built (on the worker) and the pose checked.
    live.poll(&app.state, true);
    assert!(live.busy());
    settle(&mut live);
    assert_eq!(live.scene_builds(), 1);
    assert!(live.hits().is_empty(), "{:?}", live.hits());
    // Nothing changed: nothing is asked again.
    assert!(!live.poll(&app.state, true));
    assert!(!live.busy());
    // Jogged into the wall: checked on the same scene. Jogging is no edit.
    let generation = app.state.journal.generation();
    run(&mut app, TURNED);
    assert_eq!(app.state.journal.generation(), generation);
    live.poll(&app.state, true);
    assert!(live.busy());
    settle(&mut live);
    assert_eq!(live.scene_builds(), 1);
    assert!(tool_wall(&live), "{:?}", live.hits());
    // Jogged back: the same scene again, and clear.
    run(&mut app, START);
    live.poll(&app.state, true);
    settle(&mut live);
    assert_eq!(live.scene_builds(), 1);
    assert!(!tool_wall(&live));
    // An edit (the pair turned off) moves the generation on: built again,
    // and the matrix holds.
    run(&mut app, "collision.matrix a=tTool b=Wall on=false");
    run(&mut app, TURNED);
    live.poll(&app.state, true);
    settle(&mut live);
    assert_eq!(live.scene_builds(), 2);
    assert!(!tool_wall(&live), "{:?}", live.hits());
    // Undo is a change too.
    run(&mut app, "undo");
    live.poll(&app.state, true);
    settle(&mut live);
    assert_eq!(live.scene_builds(), 3);
    assert!(tool_wall(&live), "{:?}", live.hits());
    // Another station: built again, for it.
    run(&mut app, "station.new");
    live.poll(&app.state, true);
    settle(&mut live);
    assert_eq!(live.scene_builds(), 4);
    assert!(live.hits().is_empty());
    // Switched off: the pairs and the scene go; on again, built anew.
    run(&mut app, "robot.joints deg=0,-80,40,0,0,0");
    live.poll(&app.state, false);
    assert!(live.hits().is_empty());
    assert!(!live.busy());
    live.poll(&app.state, true);
    settle(&mut live);
    assert_eq!(live.scene_builds(), 5);
}

/// After the turn into the wall, the path Turn stops on a program error: a
/// division by zero, which no ERROR handler takes.
fn stop_after_the_turn(state: &mut AppState) {
    let turn = state
        .program
        .paths
        .iter_mut()
        .find(|p| p.name == "Turn")
        .unwrap();
    turn.instructions
        .push(openstation_app::program::PathInstruction {
            at: turn.rows.len(),
            text: "TPWrite \"stop\"\\Num:=1/0".to_owned(),
        });
}

/// The tool-against-wall pairs a report found.
fn pairs_of(report: &openstation_app::collision::CollisionReport) -> Vec<(String, String)> {
    report
        .events
        .iter()
        .map(|e| (e.a.clone(), e.b.clone()))
        .collect()
}

/// A station run that stops on a program error is checked for collisions
/// like any other (the robot moved until the error), by the engine, in the
/// window and for an AI client alike: the report is kept with that run and
/// finds the tool in the wall.
#[test]
fn a_run_stopped_by_a_program_error_is_checked_everywhere() {
    use openstation_app::ui::Startup;
    use openstation_app::ui::testkit::Headless;
    // The engine: the error, with what the check found.
    let mut app = AppAutomation::default();
    scenario_station(&mut app);
    stop_after_the_turn(&mut app.state);
    let e = try_run(&mut app, "simulate").unwrap_err();
    let sim = app.last_sim.as_ref().unwrap();
    assert!(sim.report.error.is_some(), "the run stops on the error");
    assert!(e.message.contains("; 1 collision in "), "{e}");
    let report = app.collisions.clone().unwrap();
    assert_eq!(report.run, Some(sim.run_id()));
    let pairs = pairs_of(&report);
    assert_eq!(pairs, [("tTool".to_owned(), "Wall".to_owned())]);

    // The window: its own run, then its check in the background.
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    h.run("station.new").unwrap();
    let made = h
        .run("shape kind=box size=3000,200,2500 at=0,1000,0")
        .unwrap();
    let wall = made.message.strip_prefix("created ").unwrap().to_owned();
    h.run(&format!("rename name=\"{wall}\" to=Wall")).unwrap();
    for line in [
        "path.new name=Turn",
        START,
        "path.teach path=Turn kind=j name=pTurnFrom zone=fine",
        TURNED,
        "path.teach path=Turn kind=j name=pTurnTo zone=fine",
        START,
    ] {
        h.run(line).unwrap();
    }
    stop_after_the_turn(&mut h.app.automation.state);
    h.run("simulate").unwrap();
    assert!(h.settle());
    let kept = |h: &Headless| {
        let shown = h.app.automation.last_sim.as_ref().map(|s| s.run_id());
        let r = h.app.automation.collisions.as_ref().unwrap();
        assert!(shown.is_some());
        assert_eq!(r.run, shown, "the report is the run's shown");
        pairs_of(r)
    };
    assert!(
        h.app
            .automation
            .last_sim
            .as_ref()
            .is_some_and(|s| s.report.error.is_some())
    );
    assert_eq!(kept(&h), pairs, "the window");

    // An AI client: the error with the check's sentence, the report kept.
    let rx = h.tool_call("simulate", mcp::Map::new());
    assert!(h.settle());
    let Ok(mcp::ToolReply::Done(result)) = rx.try_recv() else {
        panic!("no reply");
    };
    let text = format!("{:?}", result.content);
    assert!(result.is_error, "{text}");
    assert!(text.contains("; 1 collision in "), "{text}");
    assert_eq!(kept(&h), pairs, "an AI client");
}
