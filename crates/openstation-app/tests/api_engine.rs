//! The OpenStation API driven as a script would drive it: the same
//! commands on a station and on an opened backup, each change one undo
//! step, arithmetic in numbers, and a large backup edited in one build.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use glam::DVec3;
use openstation_app::api::{self, Call, Ctx};
use openstation_app::hook::AppAutomation;
use openstation_app::imported::write_sample_backup;
use openstation_app::state::AppState;
use std::path::PathBuf;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("openstation-api-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(app: &mut AppAutomation, line: &str) -> api::Outcome {
    let mut ctx = Ctx {
        app,
        settings: None,
    };
    api::run(&mut ctx, &Call::parse(line).unwrap())
        .unwrap_or_else(|e| panic!("{line}: {}", e.message))
}

fn fails(app: &mut AppAutomation, line: &str) -> String {
    let mut ctx = Ctx {
        app,
        settings: None,
    };
    match api::run(&mut ctx, &Call::parse(line).unwrap()) {
        Ok(o) => panic!("{line} should fail, it said {}", o.message),
        Err(e) => e.message,
    }
}

fn world(app: &AppAutomation, name: &str) -> station_model::scene::Pose {
    if let Some(cell) = &app.state.cell {
        let t = cell.build.target_by_name(name).unwrap();
        return cell.build.targets[t].world.unwrap();
    }
    let t = app.state.target_by_name(name).unwrap();
    app.state.station.target_world_pose(t).unwrap()
}

#[test]
fn a_station_is_programmed_by_commands_each_one_undo_step() {
    let mut app = AppAutomation::new(AppState::demo());
    let paths_before = app.state.program.paths.len();
    let undo_before = app.state.journal.undo_len();

    // Targets, a path, its moves: arithmetic in the numbers.
    run(&mut app, "target.create name=pA at=1500,0,730");
    run(&mut app, "target.create name=pB at=1500+100,0,700+30");
    assert!((world(&app, "pB").translation - DVec3::new(1600.0, 0.0, 730.0)).length() < 1e-9);
    run(&mut app, "path.new name=Cut");
    run(&mut app, "path.add path=Cut target=pA kind=j");
    run(&mut app, "path.add path=Cut target=pB speed=v200 zone=fine");
    let cut = app.state.program.path_index("Cut").unwrap();
    assert_eq!(app.state.program.paths[cut].rows.len(), 2);
    assert_eq!(app.state.program.paths[cut].rows[1].speed, "v200");

    // Batch: both moves' speed at once.
    run(&mut app, "moves.set moves=Cut:1-2 speed=v300 zone=z5");
    assert!(
        app.state.program.paths[cut]
            .rows
            .iter()
            .all(|r| r.speed == "v300" && r.zone == "z5")
    );

    // Turn both about their own tool Z, then shift the selection.
    let q = world(&app, "pA").rotation;
    run(&mut app, "target.spin targets=pA,pB deg=45*2");
    let turned = world(&app, "pA").rotation;
    assert!((turned.angle_between(q).to_degrees() - 90.0).abs() < 1e-6);
    run(&mut app, "select targets=pA,pB");
    assert_eq!(app.state.selection.targets.len(), 2);
    let a0 = world(&app, "pA").translation;
    run(&mut app, "move targets=@sel frame=world d=10,0,-5");
    assert!((world(&app, "pA").translation - a0 - DVec3::new(10.0, 0.0, -5.0)).length() < 1e-9);

    // Nest: three along X.
    let out = run(&mut app, "path.repeat path=Cut count_a=3 step_a=50,0,0");
    assert_eq!(out.rows.len(), 2, "two new paths");
    assert_eq!(app.state.program.paths.len(), paths_before + 3);
    // Every command above that changed something is one undo step.
    assert_eq!(app.state.journal.undo_len(), undo_before + 9);
    run(&mut app, "undo");
    assert_eq!(app.state.program.paths.len(), paths_before + 1);
    run(&mut app, "redo");
    assert_eq!(app.state.program.paths.len(), paths_before + 3);

    // Queries and refusals.
    assert!(run(&mut app, "list what=moves path=Cut").rows.len() == 2);
    assert!(run(&mut app, "get name=pA").message.contains("pA at"));
    assert!(fails(&mut app, "moves.set moves=Cut:9 speed=v100").contains("not a move position"));
    assert!(fails(&mut app, "target.spin targets=nope deg=5").contains("no target nope"));
    assert!(fails(&mut app, "path.repeat path=Cut bogus=1").contains("has no argument bogus"));
    assert!(fails(&mut app, "target.spin targets=pA deg=1/0").contains("not a number"));
    assert!(fails(&mut app, "path.repaet path=Cut").contains("no command"));
    assert!(fails(&mut app, "target.conf targets=pA conf=0,0,0,0").contains("backup"));
}

#[test]
fn the_same_commands_edit_an_opened_backup() {
    let dir = scratch("backup");
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    let out = run(&mut app, &format!("open path=\"{}\"", original.display()));
    assert!(out.reloaded);
    assert_eq!(run(&mut app, "list what=moves path=Seam_1").rows.len(), 6);

    // Speed and zone of three moves in one edit.
    run(&mut app, "moves.set moves=Seam_1:2-4 speed=v300 zone=z5");
    let cell = app.state.cell.as_ref().unwrap();
    let seam = cell.build.routine_by_name("Seam_1").unwrap();
    let first = cell.build.routines[seam].moves.start;
    for mv in &cell.build.moves[first + 1..first + 4] {
        assert_eq!(mv.speed, "v300");
        assert_eq!(mv.zone, "z5");
    }

    // Every target of the path turned about its own Z: one edit.
    let history = app.state.journal.undo_len();
    let q = world(&app, "pEdge").rotation;
    run(&mut app, "target.spin targets=path:Seam_1 deg=30");
    assert_eq!(app.state.journal.undo_len(), history + 1);
    assert!((world(&app, "pEdge").rotation.angle_between(q).to_degrees() - 30.0).abs() < 1e-3);

    // Nest the routine; the copy runs after it from main.
    let out = run(&mut app, "path.repeat path=Seam_1 count_a=2 step_a=0,150,0");
    assert_eq!(out.rows, ["Seam_1_2"]);
    let shifted = world(&app, "pStart_2").translation - world(&app, "pStart").translation;
    assert!(
        (shifted - DVec3::new(0.0, 150.0, 0.0)).length() < 1e-6,
        "{shifted}"
    );
    assert!(run(&mut app, "program.check").message.starts_with("builds"));

    // Auto-configure lists, and the export writes the edited backup.
    run(&mut app, "autoconf path=Seam_1");
    let dest = dir.join("out");
    run(
        &mut app,
        &format!("export.backup path=\"{}\"", dest.display()),
    );
    assert!(dest.join("RAPID").exists());
    assert!(fails(&mut app, "path.main paths=Seam_1").contains("station paths"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_script_runs_in_order_and_stops_at_the_first_failure() {
    let mut app = AppAutomation::new(AppState::demo());
    {
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        let done = api::run_script(
        &mut ctx,
        "# make two targets\ntarget.create name=s1 at=1500,0,730; target.create name=s2 at=1550,0,730\n",
    )
    .unwrap();
        assert_eq!(done.len(), 2);
        let err = api::run_script(
            &mut ctx,
            "target.create name=s3 at=1,2,3\nnot.a.command\nundo\n",
        )
        .unwrap_err();
        assert!(err.message.starts_with("line 2"), "{}", err.message);
    }
    assert!(
        app.state.target_by_name("s3").is_some(),
        "line 1 stays done"
    );
}

/// Duplicate a path to new targets (copies at the same places, its own)
/// or to the same targets (shared), in a station and in a backup.
#[test]
fn a_path_duplicates_with_new_or_shared_targets() {
    // Station.
    let mut app = AppAutomation::new(AppState::demo());
    run(&mut app, "target.create name=dA at=1500,0,730");
    run(&mut app, "target.create name=dB at=1550,0,730");
    run(&mut app, "path.new name=Dup");
    run(&mut app, "path.add path=Dup target=dA");
    run(&mut app, "path.add path=Dup target=dB");
    let targets = app.state.station.targets().len();
    let same = run(&mut app, "path.duplicate path=Dup targets=same");
    assert_eq!(
        app.state.station.targets().len(),
        targets,
        "shared: no new targets"
    );
    let copy = app.state.program.path_index(&same.rows[0]).unwrap();
    let orig = app.state.program.path_index("Dup").unwrap();
    assert_eq!(
        app.state.program.paths[copy].rows[0].target,
        app.state.program.paths[orig].rows[0].target
    );
    let new = run(&mut app, "path.duplicate path=Dup targets=new");
    assert_eq!(app.state.station.targets().len(), targets + 2, "two copies");
    let copy = app.state.program.path_index(&new.rows[0]).unwrap();
    let (a, b) = (
        app.state.program.paths[copy].rows[0].target,
        app.state.program.paths[orig].rows[0].target,
    );
    assert_ne!(a, b);
    let (wa, wb) = (
        app.state.station.target_world_pose(a).unwrap(),
        app.state.station.target_world_pose(b).unwrap(),
    );
    assert!(
        (wa.translation - wb.translation).length() < 1e-9,
        "same place"
    );

    // Backup.
    let dir = scratch("dup");
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    run(&mut app, &format!("open path=\"{}\"", original.display()));
    let targets = app.state.cell.as_ref().unwrap().build.targets.len();
    let out = run(&mut app, "path.duplicate path=Seam_1 targets=same");
    let cell = app.state.cell.as_ref().unwrap();
    assert_eq!(cell.build.targets.len(), targets);
    assert!(cell.build.routine_by_name(&out.rows[0]).is_some());
    let out = run(&mut app, "path.duplicate path=Seam_1 targets=new");
    let cell = app.state.cell.as_ref().unwrap();
    assert_eq!(cell.build.targets.len(), targets + 5);
    assert!(cell.build.is_clean());
    assert!(cell.build.routine_by_name(&out.rows[0]).is_some());
    // Not called anywhere: main is as it was.
    let main = cell.build.routine_by_name("main").unwrap();
    assert_eq!(cell.build.routines[main].calls.len(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 1200 targets of a backup turned about their own axes: one edit, one
/// undo step (it used to be one build per target).
#[test]
fn twelve_hundred_backup_targets_turn_in_one_edit() {
    let dir = scratch("big");
    let cell_dir = dir.join("cell");
    write_sample_backup(&cell_dir).unwrap();
    let mut module = String::from("MODULE Seams\r\n");
    for i in 0..1200 {
        let (x, y) = (50 + (i % 40) * 15, 50 + (i / 40) * 15);
        module.push_str(&format!(
            "    CONST robtarget p{i}:=[[{x},{y},0],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];\r\n"
        ));
    }
    module.push_str("    PROC Seam_1()\r\n");
    for i in 0..1200 {
        module.push_str(&format!(
            "        MoveL p{i},v100,z1,tTorch\\WObj:=wTable;\r\n"
        ));
    }
    module.push_str("    ENDPROC\r\nENDMODULE\r\n");
    std::fs::write(cell_dir.join("RAPID/TASK1/PROGMOD/Seams.mod"), module).unwrap();
    let mut app = AppAutomation::default();
    run(&mut app, &format!("open path=\"{}\"", cell_dir.display()));
    let history = app.state.journal.undo_len();
    let out = run(&mut app, "target.spin targets=path:Seam_1 deg=15");
    assert_eq!(out.message, "Spin Z: 1200 targets");
    assert_eq!(app.state.journal.undo_len(), history + 1);
    assert!(app.state.cell.as_ref().unwrap().build.is_clean());
    let _ = std::fs::remove_dir_all(&dir);
}
