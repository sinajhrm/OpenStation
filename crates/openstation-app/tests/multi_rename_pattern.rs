//! E2E SC-M7-16: several things at once are all acted on (calls of many
//! paths, moves to many targets, moved steps, copied routines), a pattern
//! with copies left out, one rename for every kind of name, the mouse mode
//! — each through the OpenStation API, each change one undo step, on a
//! station and on an opened backup.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use openstation_app::api::{self, Call, Ctx};
use openstation_app::hook::AppAutomation;
use openstation_app::imported::write_sample_backup;
use openstation_app::settings::{NavMode, Settings};
use openstation_app::state::AppState;
use std::path::PathBuf;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("openstation-r5-{tag}-{}", std::process::id()));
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

/// A station with paths A, B, C and Main, and targets t1..t4.
fn station() -> AppAutomation {
    let mut app = AppAutomation::new(AppState::demo());
    for (i, x) in [(1, 1450), (2, 1500), (3, 1550), (4, 1600)] {
        run(&mut app, &format!("target.create name=t{i} at={x},0,800"));
    }
    for p in ["PA", "PB", "PC", "Main2"] {
        run(&mut app, &format!("path.new name={p}"));
    }
    app
}

#[test]
fn several_paths_and_targets_are_all_added_in_one_step() {
    let mut app = station();
    let undo = app.state.journal.undo_len();
    // Three paths dropped on Main2: three calls, one undo step.
    let out = run(&mut app, "path.call from=Main2 to=PA,PB,PC");
    assert_eq!(out.message, "added 3 calls");
    let m = app.state.program.path_index("Main2").unwrap();
    let calls: Vec<&str> = app.state.program.paths[m]
        .calls
        .iter()
        .map(|c| c.path.as_str())
        .collect();
    assert_eq!(calls, ["PA", "PB", "PC"]);
    assert_eq!(app.state.journal.undo_len(), undo + 1);
    // A path calling itself is left out, the others go in.
    let out = run(&mut app, "path.call from=PA to=PA,PB");
    assert!(out.message.contains("added 1 call"), "{}", out.message);
    // Four targets: four moves in order, one undo step.
    let out = run(&mut app, "path.add path=PB target=t1,t2,t3,t4 kind=l");
    assert_eq!(out.message, "added 4 moves");
    let pb = app.state.program.path_index("PB").unwrap();
    assert_eq!(app.state.program.paths[pb].rows.len(), 4);
    // Before a move, by name.
    run(&mut app, "path.add path=PB target=t4 before=PB:1");
    let first = app.state.program.paths[pb].rows[0].target;
    assert_eq!(first, app.state.target_by_name("t4").unwrap());
    // Steps moved to another path, then copied back.
    let out = run(&mut app, "moves.move moves=PB:1-2 to=PC");
    assert_eq!(out.message, "moved 2 moves");
    let pc = app.state.program.path_index("PC").unwrap();
    assert_eq!(app.state.program.paths[pc].rows.len(), 2);
    let out = run(&mut app, "steps.move path=PC steps=* to=PB copy=yes");
    assert_eq!(out.message, "copied 2 steps");
    // One target named where one is needed.
    assert!(fails(&mut app, "robot.to target=t1,t2").contains("name one target"));
}

#[test]
fn a_pattern_leaves_out_the_copies_asked() {
    let mut app = station();
    run(&mut app, "path.add path=PA target=t1,t2");
    let before = app.state.program.paths.len();
    // 3 x 2 = 6 places; leave out two copies: three new paths.
    let out = run(
        &mut app,
        "path.repeat path=PA count_a=3 step_a=0,60,0 count_b=2 step_b=-80,0,0 skip=3:1,2:2",
    );
    assert_eq!(out.rows.len(), 3, "{:?}", out.rows);
    assert_eq!(app.state.program.paths.len(), before + 3);
    assert!(fails(&mut app, "path.repeat path=PA count_a=2 skip=0:1").contains("skip="));
}

#[test]
fn every_kind_of_name_renames_and_its_uses_follow() {
    let mut app = station();
    run(&mut app, "path.add path=PA target=t1");
    run(&mut app, "path.call from=Main2 to=PA");
    let undo = app.state.journal.undo_len();
    run(&mut app, "rename name=PA to=Cut_1");
    run(&mut app, "rename name=t1 to=pFirst");
    assert_eq!(app.state.journal.undo_len(), undo + 2);
    let m = app.state.program.path_index("Main2").unwrap();
    assert_eq!(app.state.program.paths[m].calls[0].path, "Cut_1");
    assert!(app.state.target_by_name("pFirst").is_some());
    assert!(fails(&mut app, "rename name=pFirst to=t2").contains("t2"));
    assert!(fails(&mut app, "rename name=nothing to=x").contains("nothing"));

    // A backup: a routine and its calls, a target and its moves.
    let dir = scratch("rename");
    let cell = dir.join("cell");
    write_sample_backup(&cell).unwrap();
    let mut app = AppAutomation::default();
    run(&mut app, &format!("open path=\"{}\"", cell.display()));
    let out = run(&mut app, "rename name=Seam_1 to=SeamFront");
    assert_eq!(out.message, "renamed routine Seam_1 to SeamFront");
    run(&mut app, "rename name=pEdge to=pEdgeFront");
    let c = app.state.cell.as_ref().unwrap();
    assert!(c.build.is_clean());
    let main = c.build.routine_by_name("main").unwrap();
    assert!(
        c.build.routines[main]
            .calls
            .iter()
            .any(|x| x == "SeamFront")
    );
    assert!(c.build.target_by_name("pEdgeFront").is_some());
    // Several routines copied and pasted together.
    run(&mut app, "copy paths=SeamFront,GoHome");
    let out = run(&mut app, "paste targets=same");
    assert!(
        out.message.starts_with("pasted routines"),
        "{}",
        out.message
    );
    // Several routines called from main at once, in order.
    run(&mut app, "path.new name=Extra");
    let out = run(&mut app, "path.call from=main to=Extra,GoHome");
    assert_eq!(out.message, "added 2 calls");
    assert!(app.state.cell.as_ref().unwrap().build.is_clean());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_mouse_mode_is_set_by_command() {
    let mut app = AppAutomation::new(AppState::demo());
    let mut settings = Settings::in_memory();
    {
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut settings),
        };
        api::run(
            &mut ctx,
            &Call::parse("settings.navigation mode=cad pivot=centre invert=yes").unwrap(),
        )
        .unwrap();
    }
    assert_eq!(settings.nav(), NavMode::CadMiddle);
    assert!(!settings.orbit_at_pointer());
    assert!(settings.invert_zoom());
    assert!(settings.zoom_at_pointer(), "unchanged");
}
