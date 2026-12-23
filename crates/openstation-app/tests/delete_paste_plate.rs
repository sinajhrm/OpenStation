//! E2E SC-M7-14: deleting with what goes with it, selecting what uses
//! what, copy and paste placed from one frame onto another, and plate
//! programs with aligned targets — each through the OpenStation API, each
//! one undo step, on a station and on an opened backup; and many backup
//! targets deleted in one edit.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use glam::DVec3;
use openstation_app::api::{self, Call, Ctx};
use openstation_app::hook::AppAutomation;
use openstation_app::imported::write_sample_backup;
use openstation_app::state::AppState;
use std::path::PathBuf;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("openstation-r3-{tag}-{}", std::process::id()));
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

/// A station with two work objects, a path PA in wA called by main and
/// by PB.
fn station() -> AppAutomation {
    let mut app = AppAutomation::new(AppState::demo());
    run(&mut app, "workobject.create name=wA at=1400,-300,700");
    run(
        &mut app,
        "workobject.create name=wB at=1400,300,700 r=0,0,90",
    );
    run(&mut app, "target.create name=a1 at=0,0,0 wobj=wA");
    run(&mut app, "target.create name=a2 at=100,0,0 wobj=wA");
    run(&mut app, "target.create name=s1 at=1500,0,800");
    run(&mut app, "path.new name=PA");
    run(&mut app, "path.add path=PA target=a1");
    run(&mut app, "path.add path=PA target=a2");
    run(&mut app, "path.add path=PA target=s1");
    run(&mut app, "path.new name=PB");
    run(&mut app, "path.add path=PB target=s1");
    run(&mut app, "path.call from=PB to=PA");
    app
}

#[test]
fn a_called_path_is_deleted_with_its_calls_and_own_targets_as_one_undo_step() {
    let mut app = station();
    // Select what it uses, and what uses a target.
    run(&mut app, "select targets=path:PA");
    assert_eq!(app.state.selection.targets.len(), 3);
    run(&mut app, "select paths=using:s1");
    assert_eq!(app.state.selection.paths.len(), 2);
    run(&mut app, "select moves=using:s1");
    assert_eq!(app.state.selection.path_moves.len(), 2);

    // Called by PB: refused unless its calls go too.
    assert!(fails(&mut app, "path.delete paths=PA").contains("PB"));
    let undo = app.state.journal.undo_len();
    let targets = app.state.station.targets().len();
    let out = run(&mut app, "path.delete paths=PA calls=yes targets=yes");
    assert!(out.message.contains("2 calls"), "{}", out.message);
    assert!(out.message.contains("2 targets"), "{}", out.message);
    assert!(app.state.program.path_index("PA").is_none());
    assert!(app.state.target_by_name("s1").is_some(), "shared with PB");
    assert_eq!(app.state.station.targets().len(), targets - 2);
    assert_eq!(app.state.journal.undo_len(), undo + 1);
    run(&mut app, "undo");
    assert!(app.state.program.path_index("PA").is_some());
    assert_eq!(app.state.station.targets().len(), targets);

    // Only the calls.
    run(&mut app, "path.uncall paths=PA");
    let pa = app.state.program.path_index("PA").unwrap();
    assert!(!app.state.program.paths[pa].in_main);
    assert!(app.state.path_use(pa).callers.is_empty());

    // Used targets go with their moves only when asked.
    assert!(fails(&mut app, "target.delete targets=a1,s1").contains("used by"));
    let out = run(&mut app, "target.delete targets=a1,s1 moves=yes");
    assert_eq!(out.message, "deleted 2 targets and 3 moves");
}

#[test]
fn a_path_pastes_onto_another_work_object_with_new_targets() {
    let mut app = station();
    run(&mut app, "copy paths=PA");
    // Shared targets cannot move.
    assert!(fails(&mut app, "paste targets=same from=wA to=wB").contains("Shared targets"));
    let undo = app.state.journal.undo_len();
    let out = run(&mut app, "paste targets=new from=wA to=wB");
    assert_eq!(app.state.journal.undo_len(), undo + 1, "one undo step");
    let copy = app.state.program.path_index(&out.rows[0]).unwrap();
    let pa = app.state.program.path_index("PA").unwrap();
    let wb = app.state.object_by_name("wB").unwrap();
    for (new, old) in app.state.program.paths[copy]
        .rows
        .iter()
        .zip(&app.state.program.paths[pa].rows)
        .take(2)
    {
        assert_ne!(new.target, old.target, "copies");
        let t = app
            .state
            .station
            .targets()
            .iter()
            .find(|t| t.id == new.target)
            .unwrap();
        let o = app
            .state
            .station
            .targets()
            .iter()
            .find(|t| t.id == old.target)
            .unwrap();
        // In wB, at the same place in it as the original in wA.
        assert_eq!(t.frame, Some(wb));
        assert!((t.pose.translation - o.pose.translation).length() < 1e-6);
    }
    // Targets with an offset along world X.
    run(&mut app, "copy targets=a1");
    let before = app
        .state
        .station
        .target_world_pose(app.state.target_by_name("a1").unwrap());
    let out = run(&mut app, "paste d=25,0,0");
    let made = app.state.target_by_name(&out.rows[0]).unwrap();
    let after = app.state.station.target_world_pose(made).unwrap();
    assert!((after.translation - before.unwrap().translation - DVec3::X * 25.0).length() < 1e-6);
}

#[test]
fn a_backup_deletes_and_pastes_in_one_edit_each() {
    let dir = scratch("cell");
    let cell = dir.join("cell");
    write_sample_backup(&cell).unwrap();
    let mut app = AppAutomation::default();
    run(&mut app, &format!("open path=\"{}\"", cell.display()));
    // What uses what.
    run(&mut app, "select targets=path:Seam_1");
    assert!(app.state.selection.cell_targets.len() >= 2);
    run(&mut app, "select paths=using:pEdge");
    assert!(!app.state.selection.cell_routines.is_empty());

    // Copy the seam's targets, paste them 100 mm up: new declarations.
    let targets = app.state.cell.as_ref().unwrap().build.targets.len();
    run(&mut app, "copy targets=path:Seam_1");
    let undo = app.state.journal.undo_len();
    let out = run(&mut app, "paste d=0,0,100");
    assert!(out.message.starts_with("pasted"), "{}", out.message);
    let c = app.state.cell.as_ref().unwrap();
    assert!(c.build.targets.len() > targets);
    assert!(c.build.is_clean());
    assert_eq!(app.state.journal.undo_len(), undo + 1, "one undo step");

    // A routine with new targets, moved; then the called routine deleted
    // with its calls and its own targets.
    run(&mut app, "copy paths=Seam_1");
    let out = run(&mut app, "paste targets=new d=0,200,0");
    assert!(out.message.starts_with("pasted routine"), "{}", out.message);
    assert!(fails(&mut app, "path.delete paths=Seam_1").contains("called by main"));
    let undo = app.state.journal.undo_len();
    run(&mut app, "path.delete paths=Seam_1 calls=yes targets=yes");
    let c = app.state.cell.as_ref().unwrap();
    assert!(c.build.routine_by_name("Seam_1").is_none());
    assert!(c.build.is_clean());
    assert_eq!(app.state.journal.undo_len(), undo + 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 300 used targets of a large backup deleted with their moves: one edit
/// and one undo step (it used to be one build per target).
#[test]
fn hundreds_of_backup_targets_go_with_their_moves_in_one_edit() {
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
    module.push_str("    PROC Grid()\r\n");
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
    let names: Vec<String> = (0..300).map(|i| format!("p{i}")).collect();
    let out = run(
        &mut app,
        &format!("target.delete targets={} moves=yes", names.join(",")),
    );
    assert_eq!(out.message, "deleted 300 targets and 300 moves");
    assert_eq!(app.state.journal.undo_len(), history + 1);
    let c = app.state.cell.as_ref().unwrap();
    assert!(c.build.is_clean());
    let grid = c.build.routine_by_name("Grid").unwrap();
    assert_eq!(c.build.routines[grid].moves.len(), 900);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_plate_is_programmed_with_its_targets_aligned_in_one_undo_step() {
    let mut state = AppState::demo();
    let part = state.add_demo_step_plate().unwrap();
    let name = state.station.object(part.id).unwrap().name.clone();
    let mut app = AppAutomation::new(state);
    let undo = app.state.journal.undo_len();
    let out = run(
        &mut app,
        &format!("plate.program part=\"{name}\" name=PlateA x=+x side=5"),
    );
    assert!(
        out.message.starts_with("programmed PlateA"),
        "{}",
        out.message
    );
    assert_eq!(app.state.journal.undo_len(), undo + 1, "one undo step");
    let i = app.state.program.path_index("PlateA").unwrap();
    let path = &app.state.program.paths[i];
    // The tool's X near world +X, then turned 5° about its own X: its Z
    // stays 5° off the plate's normal (straight down), X stays on +X.
    let row = &path.rows[path.rows.len() / 2];
    let w = app.state.station.target_world_pose(row.target).unwrap();
    let x = w.rotation * DVec3::X;
    let z = w.rotation * DVec3::Z;
    assert!(x.dot(DVec3::X) > 0.99, "{x}");
    let tilt = z.angle_between(-DVec3::Z).to_degrees();
    assert!((tilt - 5.0).abs() < 0.5, "{tilt}");
    run(&mut app, "undo");
    assert!(app.state.program.path_index("PlateA").is_none());
    // Without alignment: the template's orientation, as before.
    run(
        &mut app,
        &format!("plate.program part=\"{name}\" name=PlateB"),
    );
    assert!(app.state.program.path_index("PlateB").is_some());
}
