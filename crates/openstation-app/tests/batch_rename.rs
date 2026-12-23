//! Renaming many at once through the OpenStation API (`rename`), as the
//! Rename window, the in-place tree rename and a script do it: templates
//! with a counter, text before and after, find and replace, the targets of
//! the paths named numbered again in each path, moves renamed by their
//! targets, swaps, a preview that changes nothing, refusals that change
//! nothing — each rename one undo step, a backup's one edit and one build.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use openstation_app::api::{self, Call, Ctx};
use openstation_app::hook::AppAutomation;
use openstation_app::imported::write_sample_backup;
use openstation_app::state::AppState;
use std::path::PathBuf;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("openstation-rename-{tag}-{}", std::process::id()));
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

fn path_names(app: &AppAutomation) -> Vec<String> {
    app.state
        .program
        .paths
        .iter()
        .map(|p| p.name.clone())
        .collect()
}

/// Two paths of two targets each, one target shared.
fn station() -> AppAutomation {
    let mut app = AppAutomation::new(AppState::demo());
    for line in [
        "target.create name=pA at=1500,0,730",
        "target.create name=pB at=1600,0,730",
        "target.create name=pC at=1600,100,730",
        "path.new name=Cut",
        "path.add path=Cut target=pA kind=j",
        "path.add path=Cut target=pB",
        "path.new name=Weld",
        "path.add path=Weld target=pB",
        "path.add path=Weld target=pC",
    ] {
        run(&mut app, line);
    }
    app
}

#[test]
fn paths_and_their_targets_take_a_template_in_one_undo_step() {
    let mut app = station();
    let before = path_names(&app);
    let undo = app.state.journal.undo_len();

    // The preview: every old and new name, nothing changed.
    let dry = run(
        &mut app,
        "rename name=Cut,Weld template=Seam_{n:2} targets={path}_{n} tstart=10 tstep=10 dry=true",
    );
    assert_eq!(dry.message, "would rename 5 (0 unchanged, 0 problem(s))");
    assert_eq!(
        dry.rows,
        [
            "Cut -> Seam_01",
            "Weld -> Seam_02",
            "pA -> Seam_01_10  (target)",
            "pB -> Seam_01_20  (target)",
            "pC -> Seam_02_10  (target)",
        ]
    );
    assert_eq!(path_names(&app), before);
    assert_eq!(app.state.journal.undo_len(), undo);

    // Done: one undo step, calls and moves follow.
    let out = run(
        &mut app,
        "rename name=Cut,Weld template=Seam_{n:2} targets={path}_{n}",
    );
    assert_eq!(out.message, "renamed 5");
    assert_eq!(app.state.journal.undo_len(), undo + 1);
    assert!(app.state.program.path_index("Seam_01").is_some());
    assert!(app.state.program.path_index("Seam_02").is_some());
    for t in ["Seam_01_10", "Seam_01_20", "Seam_02_10"] {
        assert!(app.state.target_by_name(t).is_some(), "{t}");
    }
    // The program builds with the new names (main calls them).
    let s = &app.state;
    let src = openstation_app::program::generate_source(&s.station, s.robot.as_ref(), &s.program)
        .unwrap();
    assert!(src.contains("PROC Seam_01()"), "{src}");
    assert!(src.contains("Seam_01_20"), "{src}");

    // One undo puts every name back.
    run(&mut app, "undo");
    assert_eq!(path_names(&app), before);
    assert!(app.state.target_by_name("pA").is_some());
    assert!(app.state.target_by_name("Seam_01_10").is_none());
}

#[test]
fn names_swap_moves_rename_their_targets_and_text_is_replaced() {
    let mut app = station();
    // A↔B at once.
    run(&mut app, "rename name=Cut,Weld to=Weld,Cut");
    let names = path_names(&app);
    let (cut, weld) = (
        names.iter().position(|n| n == "Cut").unwrap(),
        names.iter().position(|n| n == "Weld").unwrap(),
    );
    assert!(weld < cut, "{names:?}");

    // A move renames its target: {path} is the move's path.
    let out = run(
        &mut app,
        "rename name=Cut:1-2 template={path}_{n} start=5 step=5",
    );
    // pB is the other path's too: its moves follow, and the row says so.
    assert!(
        out.rows[0].starts_with("pB -> Cut_5") && out.rows[0].contains("also used by Weld"),
        "{:?}",
        out.rows
    );
    assert_eq!(out.rows[1], "pC -> Cut_10");
    assert!(app.state.target_by_name("Cut_10").is_some());

    // Find and replace (capitals ignored), text before, {num}, after.
    run(
        &mut app,
        "rename name=Cut_5,Cut_10 find=cut replace=T prefix=x",
    );
    assert!(app.state.target_by_name("xT_5").is_some());
    let out = run(&mut app, "rename name=xT_* template=p{num}");
    assert!(
        out.rows[0].starts_with("xT_5 -> p5  · used by "),
        "{:?}",
        out.rows
    );
    assert!(
        out.rows[1].starts_with("xT_10 -> p10  · used by "),
        "{:?}",
        out.rows
    );
    let out = run(&mut app, "rename name=p5 suffix=_a");
    assert_eq!(out.message, "renamed target p5 to p5_a");

    // The selection.
    run(&mut app, "select paths=Cut,Weld");
    run(&mut app, "rename name=@sel suffix=_v2");
    assert!(app.state.program.path_index("Cut_v2").is_some());
    assert!(app.state.program.path_index("Weld_v2").is_some());
}

#[test]
fn bad_names_are_refused_and_nothing_changes() {
    let mut app = station();
    let undo = app.state.journal.undo_len();
    let before = path_names(&app);
    // The same name twice.
    let e = fails(&mut app, "rename name=Cut,Weld template=Same");
    assert!(e.contains("given twice"), "{e}");
    // A RAPID word, a name not RAPID, main, a name in use.
    assert!(fails(&mut app, "rename name=Cut to=MoveL").contains("RAPID instruction"));
    assert!(fails(&mut app, "rename name=Cut to=ENDPROC").contains("RAPID reserves"));
    assert!(fails(&mut app, "rename name=Cut,Weld to=2x,y").contains("not a RAPID name"));
    assert!(fails(&mut app, "rename name=Cut,Weld to=main,y").contains("main"));
    assert!(fails(&mut app, "rename name=Cut,Weld to=pA,y").contains("already used"));
    // Templates and lists that do not fit.
    assert!(fails(&mut app, "rename name=Cut template={what}").contains("not a token"));
    assert!(fails(&mut app, "rename name=Cut template={n").contains("no }"));
    assert!(fails(&mut app, "rename name=Cut,Weld to=A").contains("1 new names for 2"));
    assert!(fails(&mut app, "rename name=Nothing* prefix=x").contains("Nothing"));
    assert!(fails(&mut app, "rename name=Cut").contains("needs"));
    assert_eq!(path_names(&app), before);
    assert_eq!(app.state.journal.undo_len(), undo);
    // A preview says what is wrong, row by row.
    let dry = run(&mut app, "rename name=Cut,Weld template=Same dry=true");
    assert_eq!(dry.message, "would rename 0 (0 unchanged, 2 problem(s))");
    assert!(
        dry.rows.iter().all(|r| r.contains("given twice")),
        "{:?}",
        dry.rows
    );
}

#[test]
fn a_backups_routines_and_targets_rename_in_one_edit() {
    let dir = scratch("cell");
    let cell_dir = dir.join("cell");
    write_sample_backup(&cell_dir).unwrap();
    let mut app = AppAutomation::default();
    run(&mut app, &format!("open path=\"{}\"", cell_dir.display()));
    let undo = app.state.journal.undo_len();
    let out = run(
        &mut app,
        "rename name=Seam_1 template=Weld_{n} targets={path}_{n} tstart=10 tstep=10",
    );
    assert!(out.message.starts_with("renamed "), "{}", out.message);
    let cell = app.state.cell.as_ref().unwrap();
    assert!(cell.build.is_clean());
    assert!(cell.build.routine_by_name("Weld_1").is_some());
    assert!(cell.build.routine_by_name("Seam_1").is_none());
    assert!(cell.build.target_by_name("Weld_1_10").is_some());
    assert!(cell.build.target_by_name("pStart").is_none());
    let main = cell.build.routine_by_name("main").unwrap();
    assert!(
        cell.build.routines[main]
            .calls
            .iter()
            .any(|c| c == "Weld_1")
    );
    assert_eq!(app.state.journal.undo_len(), undo + 1);

    // Two routines swap names; main keeps its name.
    run(&mut app, "rename name=Weld_1,GoHome to=GoHome,Weld_1");
    let cell = app.state.cell.as_ref().unwrap();
    assert!(cell.build.is_clean());
    assert!(fails(&mut app, "rename name=main to=Start").contains("main"));

    // Undo: one step each.
    run(&mut app, "undo");
    run(&mut app, "undo");
    let cell = app.state.cell.as_ref().unwrap();
    assert!(cell.build.routine_by_name("Seam_1").is_some());
    assert!(cell.build.target_by_name("pStart").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[allow(clippy::print_stderr)] // the time it took, for the progress log
fn twelve_hundred_targets_of_a_backup_rename_in_one_build() {
    let dir = scratch("large");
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
    let undo = app.state.journal.undo_len();
    let started = std::time::Instant::now();
    let out = run(
        &mut app,
        "rename name=path:Seam_1 template=t{n:4} start=10 step=10",
    );
    let took = started.elapsed();
    eprintln!("1200 backup targets renamed in {:.3} s", took.as_secs_f64());
    assert_eq!(out.message, "renamed 1200");
    assert_eq!(app.state.journal.undo_len(), undo + 1);
    let cell = app.state.cell.as_ref().unwrap();
    assert!(cell.build.is_clean());
    assert!(cell.build.target_by_name("t0010").is_some());
    assert!(cell.build.target_by_name("t12000").is_some());
    assert!(cell.build.target_by_name("p0").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
