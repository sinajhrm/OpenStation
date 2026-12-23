//! The OpenStation API driven as a script would drive it: the same
//! commands on a station and on an opened backup, each change one undo
//! step, arithmetic in numbers, and a large backup edited in one build.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use glam::DVec3;
use openstation_app::api::{self, Call, Ctx};
use openstation_app::hook::AppAutomation;
use openstation_app::imported::write_sample_backup;
use openstation_app::render::plan;
use openstation_app::state::AppState;
use station_model::scene::{DisplayMode, DisplayProps, ObjectKind, Pose, Rgba};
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

// ---- Display: `display.set|global|list|show-only`, `object.hide|show` -------

/// How a station object is displayed.
fn display(app: &AppAutomation, name: &str) -> DisplayProps {
    let id = app
        .state
        .object_by_name(name)
        .unwrap_or_else(|n| panic!("{n} objects are called {name}"));
    app.state.station.object(id).unwrap().display
}

/// `display.list`'s row for one object.
fn listed(app: &mut AppAutomation, name: &str) -> String {
    let rows = run(app, &format!("display.list objects={name}")).rows;
    assert_eq!(rows.len(), 2, "{rows:?}");
    rows[1].clone()
}

#[test]
fn display_commands_act_on_every_listed_part() {
    let mut app = AppAutomation::new(AppState::demo());
    let before = (display(&app, "Plate"), display(&app, "Table"));
    let link_before = display(&app, "IRB4600_link1");
    assert!(!app.state.is_dirty());
    let undo = app.state.journal.undo_len();

    // Four properties of two parts: one command, one undo step.
    let out = run(
        &mut app,
        "display.set objects=Plate,Table color=ff8000 opacity=1/4 mode=wireframe visible=true",
    );
    assert_eq!(
        out.message,
        "display of 2 parts: mode wireframe, shown, opacity 0.25, colour #ff8000"
    );
    let [r, g, b] = plan::linear_from_srgb([0xff, 0x80, 0x00]);
    for name in ["Plate", "Table"] {
        let d = display(&app, name);
        assert_eq!(d.mode, DisplayMode::Wireframe, "{name}");
        assert_eq!(d.opacity(), 0.25, "{name}");
        assert_eq!(d.color, Rgba([r, g, b, 1.0]), "{name}");
        assert!(d.visible, "{name}");
    }
    assert_eq!(app.state.journal.undo_len(), undo + 1);
    assert!(app.state.is_dirty(), "a display change is unsaved work");
    assert_eq!(
        display(&app, "IRB4600_link1"),
        link_before,
        "a part not listed"
    );

    // One undo takes all of it back, for both.
    run(&mut app, "undo");
    assert_eq!((display(&app, "Plate"), display(&app, "Table")), before);
    run(&mut app, "redo");
    assert_eq!(display(&app, "Table").mode, DisplayMode::Wireframe);

    // Without objects= it is the selection; a pattern names several.
    run(&mut app, "select objects=Plate,Table");
    let steps = app.state.journal.undo_len();
    run(&mut app, "display.set mode=points");
    assert_eq!(display(&app, "Plate").mode, DisplayMode::Points);
    assert_eq!(display(&app, "Table").mode, DisplayMode::Points);
    assert_eq!(app.state.journal.undo_len(), steps + 1);
    run(&mut app, "display.set objects=IRB4600_link* opacity=0.5");
    for n in 1..=6 {
        assert_eq!(display(&app, &format!("IRB4600_link{n}")).opacity(), 0.5);
    }
    assert_eq!(
        display(&app, "IRB4600").opacity(),
        1.0,
        "the base is no link"
    );
    assert_eq!(app.state.journal.undo_len(), steps + 2);

    // Parts that already look so are left alone, and said so; when none
    // changes there is no undo step.
    let out = run(&mut app, "display.set objects=Plate,wobj_plate mode=points");
    assert_eq!(out.message, "display of 1 part: mode points (1 already so)");
    assert_eq!(app.state.journal.undo_len(), steps + 3);
    let out = run(&mut app, "display.set objects=Plate,Table mode=points");
    assert_eq!(
        out.message,
        "nothing to change: 2 parts already mode points"
    );
    assert_eq!(app.state.journal.undo_len(), steps + 3);
}

#[test]
fn display_set_without_a_property_is_refused() {
    let mut app = AppAutomation::new(AppState::demo());
    let before = display(&app, "Plate");
    let why = fails(&mut app, "display.set objects=Plate");
    for key in ["mode=", "visible=", "opacity=", "color="] {
        assert!(why.contains(key), "{why}");
    }
    // Bad values are refused by name, and a good value beside a bad one is
    // not applied either.
    let opacity = fails(
        &mut app,
        "display.set objects=Plate mode=points opacity=1.5",
    );
    assert!(
        opacity.contains("opacity=1.5") && opacity.contains("between 0 and 1"),
        "{opacity}"
    );
    assert!(fails(&mut app, "display.set objects=Plate opacity=0-0.1").contains("between 0 and 1"));
    let colour = fails(&mut app, "display.set objects=Plate mode=points color=red");
    assert!(
        colour.contains("color=red") && colour.contains("rrggbb"),
        "{colour}"
    );
    assert!(fails(&mut app, "display.set objects=Plate color=ff80").contains("rrggbb"));
    let mode = fails(&mut app, "display.set objects=Plate mode=glass");
    assert!(
        mode.contains("mode=glass") && mode.contains("shaded_edges"),
        "{mode}"
    );
    assert!(
        fails(&mut app, "display.set objects=Plate visible=maybe").contains("not true or false")
    );
    assert!(fails(&mut app, "display.set objects=nope mode=points").contains("no part nope"));
    assert_eq!(display(&app, "Plate"), before);
    assert_eq!(app.state.journal.undo_len(), 0);
    assert!(!app.state.is_dirty());
}

#[test]
fn display_set_with_nothing_selected_is_refused() {
    let mut app = AppAutomation::new(AppState::demo());
    assert!(app.state.selection.objects.is_empty() && app.state.selected.is_none());
    for line in [
        "display.set mode=wireframe",
        "display.set objects=@sel mode=wireframe",
        "display.show-only objects=@sel",
    ] {
        let why = fails(&mut app, line);
        assert!(
            why.contains("nothing is selected") && why.contains("objects="),
            "{line}: {why}"
        );
    }
    assert_eq!(app.state.journal.undo_len(), 0);
    assert_eq!(display(&app, "Plate").mode, DisplayMode::Shaded);
    assert!(display(&app, "Plate").visible);
    // With a selection the same line works.
    run(&mut app, "select objects=Plate");
    run(&mut app, "display.set mode=wireframe");
    assert_eq!(display(&app, "Plate").mode, DisplayMode::Wireframe);
    assert_eq!(display(&app, "Table").mode, DisplayMode::Shaded);
}

#[test]
fn display_global_own_clears_the_override() {
    let mut app = AppAutomation::new(AppState::demo());
    let plate = app.state.object_by_name("Plate").unwrap();
    run(&mut app, "display.set objects=Plate mode=points");
    app.state.mark_saved();
    let steps = app.state.journal.undo_len();

    for (word, mode) in [
        ("shaded", DisplayMode::Shaded),
        ("shaded_edges", DisplayMode::ShadedEdges),
        ("wireframe", DisplayMode::Wireframe),
        ("points", DisplayMode::Points),
        ("bounding_box", DisplayMode::BoundingBox),
    ] {
        let out = run(&mut app, &format!("display.global mode={word}"));
        assert!(out.message.contains(word), "{}", out.message);
        assert_eq!(app.state.station.global_mode, Some(mode));
        assert_eq!(app.state.station.effective_mode(plate), Some(mode));
        // What the next frame draws follows at once (no GPU needed).
        let drawn = plan::object_draw(&app.state.station, plate, false, false, true);
        match mode {
            DisplayMode::BoundingBox => {
                assert_eq!(drawn, plan::ObjectDraw::BoundingBox { selected: false });
            }
            _ => assert!(
                matches!(drawn, plan::ObjectDraw::Mesh { mode: m, .. } if m == mode),
                "{word}: {drawn:?}"
            ),
        }
        // The part keeps its own mode under the override.
        assert_eq!(display(&app, "Plate").mode, DisplayMode::Points);
    }
    // A setting of the view: no undo step, no unsaved work.
    assert_eq!(app.state.journal.undo_len(), steps);
    assert!(!app.state.is_dirty());

    // `own` clears it: each part is drawn in its own mode again.
    run(&mut app, "display.global mode=own");
    assert_eq!(app.state.station.global_mode, None);
    assert_eq!(
        app.state.station.effective_mode(plate),
        Some(DisplayMode::Points)
    );
    assert!(matches!(
        plan::object_draw(&app.state.station, plate, false, false, true),
        plan::ObjectDraw::Mesh {
            mode: DisplayMode::Points,
            points: true,
            fill: false,
            ..
        }
    ));
    // Undo does not bring a global mode back: it undoes the part's mode.
    run(&mut app, "display.global mode=wireframe");
    run(&mut app, "undo");
    assert_eq!(app.state.station.global_mode, Some(DisplayMode::Wireframe));
    assert_eq!(display(&app, "Plate").mode, DisplayMode::Shaded);

    assert!(fails(&mut app, "display.global").contains("mode="));
    assert!(fails(&mut app, "display.global mode=glass").contains("own, shaded"));
    assert_eq!(app.state.station.global_mode, Some(DisplayMode::Wireframe));
}

#[test]
fn display_list_includes_robot_links_and_uses_archive_words() {
    let dir = scratch("display-list");
    let mut app = AppAutomation::new(AppState::demo());
    let out = run(&mut app, "display.list");
    // The global mode first, then every object: the robot and its six
    // links too, which `@all` leaves out.
    assert_eq!(out.rows[0], "global: own");
    assert_eq!(out.rows.len(), 1 + app.state.station.objects().len());
    assert_eq!(out.message, "10 parts; the global display mode is own");
    for n in 1..=6 {
        let start = format!("IRB4600_link{n}: shaded, shown, opacity 1.00, #");
        assert!(out.rows.iter().any(|r| r.starts_with(&start)), "{start}");
    }
    let all = run(&mut app, "display.list objects=@all").rows;
    assert_eq!(all.len(), 1 + 3, "{all:?}");
    assert!(all.iter().all(|r| !r.starts_with("IRB4600")), "{all:?}");

    // The colour is the stored linear colour as sRGB, not its values
    // written as bytes.
    let Rgba([r, g, b, _]) = display(&app, "Plate").color;
    let hex = plan::hex_from_linear([r, g, b]);
    assert_eq!(
        listed(&mut app, "Plate"),
        format!("Plate: shaded, shown, opacity 1.00, #{hex}")
    );
    assert_ne!(hex, "b88c4d", "the linear values taken as bytes");
    assert_eq!(
        plan::srgb_from_hex(&hex),
        Some(plan::srgb_from_linear([r, g, b]))
    );

    // Each mode is listed by the word the command takes.
    for word in [
        "shaded",
        "shaded_edges",
        "wireframe",
        "points",
        "bounding_box",
    ] {
        run(&mut app, &format!("display.set objects=Plate mode={word}"));
        let row = listed(&mut app, "Plate");
        assert!(row.starts_with(&format!("Plate: {word}, shown")), "{row}");
    }
    // Under a global mode: what is drawn, and the part's own mode.
    run(
        &mut app,
        "display.set objects=Plate visible=false opacity=0.5",
    );
    run(&mut app, "display.global mode=points");
    assert_eq!(
        listed(&mut app, "Plate"),
        format!("Plate: points (own bounding_box), hidden, opacity 0.50, #{hex}")
    );
    assert_eq!(run(&mut app, "display.list").rows[0], "global: points");

    // Listing changes nothing.
    let steps = app.state.journal.undo_len();
    run(&mut app, "display.list");
    assert_eq!(app.state.journal.undo_len(), steps);

    // The station file holds the same words: saved, opened in a fresh
    // program and listed, the rows are the same.
    let rows = run(&mut app, "display.list").rows;
    let file = dir.join("display.ostation");
    run(&mut app, &format!("save path=\"{}\"", file.display()));
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("bounding_box"),
        "the file's word for the mode"
    );
    let mut fresh = AppAutomation::default();
    run(&mut fresh, &format!("open path=\"{}\"", file.display()));
    assert_eq!(run(&mut fresh, "display.list").rows, rows);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_part_is_named_by_its_id_when_its_name_is_not_its_alone() {
    // Two parts may have one name (a file imported twice). A name then
    // means both; `id:<n>` means one, and `display.list` shows the ids.
    let mut app = AppAutomation::new(AppState::demo());
    let first = app.state.object_by_name("Plate").unwrap();
    let second = app
        .state
        .station
        .add_object("Plate", ObjectKind::Part, Pose::IDENTITY, None)
        .unwrap();
    let shown = |app: &AppAutomation, id| app.state.station.object(id).unwrap().display.visible;

    let rows = run(&mut app, "display.list objects=Plate").rows;
    assert_eq!(rows.len(), 3, "{rows:?}");
    for (row, id) in rows[1..].iter().zip([first, second]) {
        let start = format!("Plate (id:{}): shaded, shown, opacity 1.00, #", id.0);
        assert!(row.starts_with(&start), "{row}");
    }
    // A name only one object has is listed as before.
    assert!(listed(&mut app, "Table").starts_with("Table: shaded, shown"));

    // By id: that one part, one undo step.
    let steps = app.state.journal.undo_len();
    let out = run(
        &mut app,
        &format!("display.set objects=id:{} visible=false", second.0),
    );
    assert_eq!(out.message, "display of 1 part: hidden");
    assert!(shown(&app, first) && !shown(&app, second));
    assert_eq!(app.state.journal.undo_len(), steps + 1);
    let row = listed(&mut app, &format!("id:{}", second.0));
    assert!(
        row.starts_with(&format!("Plate (id:{}): shaded, hidden", second.0)),
        "{row}"
    );
    // The other display commands take it too, mixed with names.
    let out = run(
        &mut app,
        &format!("display.show-only objects=id:{},Table", second.0),
    );
    assert!(
        out.message.starts_with("only Plate, Table shown"),
        "{out:?}"
    );
    assert!(!shown(&app, first) && shown(&app, second));
    assert_eq!(
        run(&mut app, &format!("object.show objects=ID:{}", first.0)).message,
        "showed 1 part"
    );
    // By name: both, as before.
    assert_eq!(
        run(&mut app, "object.hide objects=Plate").message,
        "hid 2 parts"
    );
    assert!(!shown(&app, first) && !shown(&app, second));

    // An id no object has is refused and nothing changes.
    let steps = app.state.journal.undo_len();
    let why = fails(&mut app, "display.set objects=Table,id:424242 mode=points");
    assert!(why.contains("no object with id 424242"), "{why}");
    assert_eq!(app.state.journal.undo_len(), steps);
    assert_eq!(display(&app, "Table").mode, DisplayMode::Shaded);
}

#[test]
fn hide_show_and_show_only_are_one_undo_step_each() {
    let mut app = AppAutomation::new(AppState::demo());
    let shown = |app: &AppAutomation, name: &str| display(app, name).visible;
    run(&mut app, "select objects=Plate,Table");
    let steps = app.state.journal.undo_len();

    // Hiding is an undo step now, and what is hidden is not selected.
    let out = run(&mut app, "object.hide objects=Plate,Table");
    assert_eq!(out.message, "hid 2 parts");
    assert!(!shown(&app, "Plate") && !shown(&app, "Table"));
    assert!(app.state.selection.objects.is_empty());
    assert_eq!(app.state.journal.undo_len(), steps + 1);
    assert!(app.state.is_dirty());
    assert_eq!(
        run(&mut app, "object.hide objects=Plate").message,
        "1 part already hidden"
    );
    assert_eq!(app.state.journal.undo_len(), steps + 1);

    // Show one part by name: the other stays hidden.
    assert_eq!(
        run(&mut app, "object.show objects=Table").message,
        "showed 1 part"
    );
    assert!(shown(&app, "Table") && !shown(&app, "Plate"));
    assert_eq!(app.state.journal.undo_len(), steps + 2);
    // Show everything.
    assert_eq!(run(&mut app, "object.show").message, "showed 1 part");
    assert!(shown(&app, "Plate"));
    assert_eq!(app.state.journal.undo_len(), steps + 3);

    // Show only the table: the plate goes; the robot and the work object
    // stay.
    let out = run(&mut app, "display.show-only objects=Table");
    assert_eq!(
        out.message,
        "only Table shown, with the robot and the work objects; hid 1 part"
    );
    assert!(shown(&app, "Table") && !shown(&app, "Plate"));
    for name in ["IRB4600", "IRB4600_link4", "wobj_plate"] {
        assert!(shown(&app, name), "{name}");
    }
    assert_eq!(app.state.journal.undo_len(), steps + 4);

    // Each step undoes on its own, back to the start.
    run(&mut app, "undo");
    assert!(shown(&app, "Plate") && shown(&app, "Table"));
    run(&mut app, "undo");
    assert!(!shown(&app, "Plate") && shown(&app, "Table"));
    run(&mut app, "undo");
    assert!(!shown(&app, "Plate") && !shown(&app, "Table"));
    run(&mut app, "undo");
    assert!(shown(&app, "Plate") && shown(&app, "Table"));
    assert_eq!(app.state.journal.undo_len(), steps);
    assert!(fails(&mut app, "object.hide").contains("objects="));
    assert!(fails(&mut app, "object.show objects=nope").contains("no part nope"));
}

#[test]
fn display_commands_work_with_a_backup_open() {
    // One window for every source: the same commands with a backup open.
    let dir = scratch("display-backup");
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    run(&mut app, &format!("open path=\"{}\"", original.display()));
    assert!(app.state.cell.is_some());
    let link_id = app.state.robot.as_ref().unwrap().links[2];
    let link = app.state.station.object(link_id).unwrap().name.clone();
    let steps = app.state.journal.undo_len();

    run(
        &mut app,
        &format!("display.set objects={link} visible=false"),
    );
    assert!(!display(&app, &link).visible);
    assert_eq!(app.state.journal.undo_len(), steps + 1);
    run(&mut app, "display.global mode=wireframe");
    assert_eq!(app.state.station.global_mode, Some(DisplayMode::Wireframe));
    assert_eq!(
        listed(&mut app, &link),
        format!(
            "{link}: wireframe (own shaded), hidden, opacity 1.00, #{}",
            {
                let Rgba([r, g, b, _]) = display(&app, &link).color;
                plan::hex_from_linear([r, g, b])
            }
        )
    );
    let rows = run(&mut app, "display.list").rows;
    assert_eq!(rows.len(), 1 + app.state.station.objects().len());

    // The backup's program is not touched, and undo brings the link back.
    assert!(app.state.cell.as_ref().unwrap().edits().is_empty());
    run(&mut app, "undo");
    assert!(display(&app, &link).visible);
    assert_eq!(app.state.station.global_mode, Some(DisplayMode::Wireframe));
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
