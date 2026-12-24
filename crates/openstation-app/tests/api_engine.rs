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

#[test]
fn snap_mode_command_sets_the_mode() {
    use viewport::snap::SnapMode;
    let mut app = AppAutomation::new(AppState::demo());
    assert_eq!(app.state.snap_mode, SnapMode::Free);
    let steps = app.state.journal.undo_len();
    for (word, mode) in [
        ("vertex", SnapMode::Vertex),
        ("edge", SnapMode::EdgeMidpoint),
        ("face", SnapMode::FaceOrigin),
        ("circle", SnapMode::CircleCentre),
        ("free", SnapMode::Free),
    ] {
        let out = run(&mut app, &format!("snap.mode mode={word}"));
        assert_eq!(app.state.snap_mode, mode, "{word}");
        assert!(out.message.contains(word), "{}", out.message);
    }
    // Capitals do not matter; the word must be one of the five.
    run(&mut app, "snap.mode mode=EDGE");
    assert_eq!(app.state.snap_mode, SnapMode::EdgeMidpoint);
    assert!(fails(&mut app, "snap.mode mode=corner").contains("not one of"));
    assert!(fails(&mut app, "snap.mode").contains("needs mode="));
    assert_eq!(app.state.snap_mode, SnapMode::EdgeMidpoint, "left as set");
    // A setting: not an undo step, and no unsaved work.
    assert_eq!(app.state.journal.undo_len(), steps);
    assert!(!app.state.is_dirty());
    // It is the mode the Place tool and target.snap use.
    run(&mut app, "robot.joints deg=-90,0,0,0,0,0");
    run(&mut app, "target.snap at=1550,-40,730 name=pEdge");
    assert_eq!(
        world(&app, "pEdge").translation,
        DVec3::new(1600.0, -100.0, 730.0)
    );
}

#[test]
fn target_snap_places_station_and_backup_targets() {
    use program_ir::ir::MotionKind;
    use viewport::snap::SnapMode;

    // ---- A station: a new target where the line of sight meets a surface.
    let mut app = AppAutomation::new(AppState::demo());
    // The arm aside, so nothing is between the view from above and the
    // plate (its top is 300 x 200 at z = 730, corner at 1450, -100).
    run(&mut app, "robot.joints deg=-90,0,0,0,0,0");
    let steps = app.state.journal.undo_len();
    // Free (the mode a new station starts in): the point itself.
    let out = run(&mut app, "target.snap at=1550,-40,730 name=pFree");
    assert!((world(&app, "pFree").translation - DVec3::new(1550.0, -40.0, 730.0)).length() < 1e-9);
    assert!(
        out.message.contains("pFree") && out.message.contains("on Plate"),
        "{}",
        out.message
    );
    assert!(out.message.contains("free snap"), "{}", out.message);
    // `at` need not be on the surface: the first surface on the line
    // through it counts (here from 200 mm above, and from inside the
    // table).
    run(&mut app, "target.snap at=1550,-40,930 name=pAbove");
    run(&mut app, "target.snap at=1550,-40,400 name=pBelow");
    // Where on the line `at` is does not matter, also far outside the
    // scene: 20 m under the floor, looking down the same line.
    run(&mut app, "target.snap at=1550,-40,-20000 name=pFarBelow");
    for name in ["pAbove", "pBelow", "pFarBelow"] {
        let p = world(&app, name).translation;
        assert!(
            (p - DVec3::new(1550.0, -40.0, 730.0)).length() < 1e-9,
            "{name}: {p}"
        );
    }
    // mode= is for this call only; the snap mode set stays.
    let out = run(&mut app, "target.snap at=1550,-40,730 mode=edge name=pEdge");
    assert_eq!(
        world(&app, "pEdge").translation,
        DVec3::new(1600.0, -100.0, 730.0)
    );
    assert!(out.message.contains("edge snap"), "{}", out.message);
    assert_eq!(app.state.snap_mode, SnapMode::Free);
    // The tool looks into the surface, X along world X.
    let q = world(&app, "pEdge").rotation;
    assert!((q * DVec3::Z - DVec3::NEG_Z).length() < 1e-12);
    assert!((q * DVec3::X - DVec3::X).length() < 1e-12);
    // In a work object: the same world point, its own value in the frame.
    run(
        &mut app,
        "target.snap at=1470,-85,730 mode=vertex name=pCorner wobj=wobj_plate",
    );
    let corner = app.state.target_by_name("pCorner").unwrap();
    let t = app.state.station.targets().iter().find(|t| t.id == corner);
    let t = t.unwrap();
    assert_eq!(t.frame, app.state.object_by_name("wobj_plate").ok());
    assert_eq!(t.pose.translation, DVec3::ZERO);
    assert_eq!(
        world(&app, "pCorner").translation,
        DVec3::new(1450.0, -100.0, 730.0)
    );
    // Looking sideways: the plate's +X side (x = 1750, 200 x 10), its
    // centre; the tool points along the look direction, into the side.
    run(
        &mut app,
        "target.snap at=1750,20,725 dir=-1,0,0 mode=face name=pSide",
    );
    let side = world(&app, "pSide");
    assert!((side.translation - DVec3::new(1750.0, 0.0, 725.0)).length() < 1e-9);
    assert!((side.rotation * DVec3::Z - DVec3::NEG_X).length() < 1e-12);
    // Each target is one undo step; undo takes the last one away.
    assert_eq!(app.state.journal.undo_len(), steps + 7);
    run(&mut app, "undo");
    assert_eq!(app.state.target_by_name("pSide"), None);
    assert!(app.state.target_by_name("pCorner").is_some());
    // Without a name: the next free Target_N.
    let out = run(&mut app, "target.snap at=1550,-40,730");
    assert!(out.message.contains("Target_50"), "{}", out.message);
    // A hidden part is not hit: the target lands on the table under it.
    run(&mut app, "object.hide objects=Plate");
    let out = run(&mut app, "target.snap at=1600,0,730 name=pUnder");
    assert!((world(&app, "pUnder").translation - DVec3::new(1600.0, 0.0, 720.0)).length() < 1e-9);
    assert!(out.message.contains("on Table"), "{}", out.message);
    run(&mut app, "object.show");

    // Refusals say what to do, and place nothing.
    let targets = app.state.station.targets().len();
    let undo = app.state.journal.undo_len();
    for (line, word) in [
        ("target.snap", "needs at="),
        ("target.snap at=1550,-40", "not x,y,z"),
        ("target.snap at=1550,-40,730 dir=0,0,0", "no length"),
        ("target.snap at=9000,9000,730", "No surface"),
        ("target.snap at=1550,-40,730 name=pEdge", "already used"),
        ("target.snap at=1550,-40,730 name=2nd", "not a RAPID name"),
        ("target.snap at=1550,-40,730 mode=corner", "not one of"),
        (
            "target.snap at=1550,-40,730 mode=circle",
            "no exact circles",
        ),
        (
            "target.snap at=1550,-40,730 wobj=Table",
            "not a work object",
        ),
        ("target.snap at=1550,-40,730 wobj=nope", "nope"),
        ("target.snap at=1550,-40,730 path=Path_10", "path.add"),
        (
            "target.snap at=1550,-40,730 after=Path_10:1",
            "opened backup",
        ),
    ] {
        let said = fails(&mut app, line);
        assert!(said.contains(word), "{line}: {said}");
    }
    assert_eq!(app.state.station.targets().len(), targets);
    assert_eq!(app.state.journal.undo_len(), undo);

    // ---- A backup: the target is a move of a routine.
    let dir = scratch("snap-backup");
    let cell_dir = dir.join("cell");
    write_sample_backup(&cell_dir).unwrap();
    let mut app = AppAutomation::default();
    run(&mut app, &format!("open path=\"{}\"", cell_dir.display()));
    // A plate to place on: its top in the plane of the backup's work
    // object wTable (origin 1300, -250, 500). The arm aside.
    let made = run(&mut app, "shape kind=box size=300,200,10 at=1300,-250,490").message;
    let plate = made.trim_start_matches("created ").to_owned();
    run(&mut app, "robot.joints deg=-90,0,0,0,0,0");
    let moves_of = |app: &AppAutomation, routine: &str| {
        let cell = app.state.cell.as_ref().unwrap();
        let r = cell.build.routine_by_name(routine).unwrap();
        cell.build.moves[cell.build.routines[r].moves.clone()].to_vec()
    };
    assert_eq!(moves_of(&app, "Seam_1").len(), 6);
    let steps = app.state.journal.undo_len();

    // path= is needed: it says so, and names what it does with it.
    let said = fails(&mut app, "target.snap at=1500,-100,500");
    assert!(
        said.contains("needs path=") && said.contains("as a move"),
        "{said}"
    );
    // At the end of the routine, written like its last move.
    let out = run(
        &mut app,
        "target.snap at=1500,-100,500 path=Seam_1 name=pNew",
    );
    assert!(
        out.message.contains("pNew") && out.message.contains(&format!("on {plate}")),
        "{}",
        out.message
    );
    assert!(out.message.contains("to Seam_1"), "{}", out.message);
    let moves = moves_of(&app, "Seam_1");
    assert_eq!(moves.len(), 7);
    let last = &moves[6];
    assert_eq!(last.target_label, "pNew");
    assert_eq!(last.kind, MotionKind::Linear);
    assert_eq!(
        (last.speed.as_str(), last.zone.as_str(), last.tool.as_str()),
        ("v500", "z20", "tTorch")
    );
    let cell = app.state.cell.as_ref().unwrap();
    assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
    // The robtarget is the snapped point, the tool square to the plate
    // and turned like the move before it (the sample's tool X runs along
    // world -X).
    let new = world(&app, "pNew");
    assert!((new.translation - DVec3::new(1500.0, -100.0, 500.0)).length() < 1e-6);
    assert!((new.rotation * DVec3::Z - DVec3::NEG_Z).length() < 1e-6);
    assert!((new.rotation * DVec3::X - DVec3::NEG_X).length() < 1e-6);
    // One undo step.
    assert_eq!(app.state.journal.undo_len(), steps + 1);

    // After a move of the routine, with a snap of its own and the next
    // free name: the plate's corner, written like that move.
    run(
        &mut app,
        "target.snap at=1310,-240,500 mode=vertex path=Seam_1 after=Seam_1:2",
    );
    let moves = moves_of(&app, "Seam_1");
    assert_eq!(moves.len(), 8);
    let third = &moves[2];
    assert_eq!(third.target_label, "Target_10");
    assert_eq!(
        (third.speed.as_str(), third.zone.as_str()),
        ("v200", "fine")
    );
    assert!(
        (world(&app, "Target_10").translation - DVec3::new(1300.0, -250.0, 500.0)).length() < 1e-6
    );
    assert!(app.state.cell.as_ref().unwrap().build.is_clean());
    run(&mut app, "undo");
    assert_eq!(moves_of(&app, "Seam_1").len(), 7);

    // Refusals.
    for (line, word) in [
        (
            "target.snap at=1500,-100,500 path=Seam_1 wobj=wTable",
            "for a station",
        ),
        ("target.snap at=1500,-100,500 path=Nope", "Nope"),
        ("target.snap at=9000,9000,500 path=Seam_1", "No surface"),
        (
            "target.snap at=1500,-100,500 path=Seam_1 name=pNew",
            "already used",
        ),
        // The same name rules as a station target, also for words the
        // backup's modules never use.
        (
            "target.snap at=1500,-100,500 path=Seam_1 name=WHILE",
            "RAPID reserves",
        ),
        (
            "target.snap at=1500,-100,500 path=Seam_1 name=Offs",
            "RAPID instruction",
        ),
        (
            "target.snap at=1500,-100,500 path=Seam_1 name=2nd",
            "not a RAPID name",
        ),
        (
            "target.snap at=1500,-100,500 path=Seam_1 after=GoHome:1",
            "not a move of that path",
        ),
    ] {
        let said = fails(&mut app, line);
        assert!(said.contains(word), "{line}: {said}");
    }
    assert_eq!(moves_of(&app, "Seam_1").len(), 7);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn robot_models_lists_the_catalog() {
    let mut app = AppAutomation::new(AppState::demo());
    let out = run(&mut app, "robot.models");
    let catalog = station_model::robots::catalog();
    assert_eq!(out.rows.len(), catalog.len());
    assert_eq!(out.rows.len(), 6);
    assert_eq!(out.message, "6 robot models this build carries");
    for (row, d) in out.rows.iter().zip(catalog) {
        assert!(
            row.starts_with(&format!("{}: ABB {}, ", d.id, d.name)),
            "{row}"
        );
        assert!(row.contains("shape approximate"), "{row}");
        assert!(
            row.contains(&format!(
                "source {} rev {}",
                d.source.document, d.source.revision
            )),
            "{row}"
        );
    }
    // The demo's robot is the IRB 4600-40/2.55: only its row is current.
    let current: Vec<&String> = out
        .rows
        .iter()
        .filter(|r| r.ends_with(", current"))
        .collect();
    assert_eq!(current.len(), 1, "{:?}", out.rows);
    assert!(current[0].starts_with("irb4600-40-2.55: "), "{current:?}");
    assert!(
        out.rows[0].starts_with(
            "irb1200-7-0.7: ABB IRB 1200-7/0.7, 7 kg, 0.7 m, IRC5, source 3HAC046982-001 rev V"
        ),
        "{}",
        out.rows[0]
    );
    // It only reads: nothing goes on the undo list.
    assert_eq!(app.state.journal.undo_len(), 0);
    // With a backup open and no station robot, the backup's robot is current.
    let dir = scratch("robot-models-backup");
    let backup = dir.join("SampleCell");
    write_sample_backup(&backup).unwrap();
    run(&mut app, &format!("open path=\"{}\"", backup.display()));
    app.state.robot = None;
    let out = run(&mut app, "robot.models");
    let current: Vec<&String> = out
        .rows
        .iter()
        .filter(|r| r.ends_with(", current"))
        .collect();
    assert_eq!(current.len(), 1, "{:?}", out.rows);
    assert!(current[0].starts_with("irb4600-40-2.55: "));
    // A backup whose robot line names no catalog robot: its 3D robot is
    // only a stand-in, so no row is current and the message names it.
    let other = dir.join("OtherRobot");
    write_sample_backup(&other).unwrap();
    let info = other.join("BACKINFO").join("backinfo.txt");
    let text = std::fs::read_to_string(&info).unwrap();
    assert!(text.contains("IRB 4600-40/2.55 Type C"));
    std::fs::write(
        &info,
        text.replace("IRB 4600-40/2.55 Type C", "IRB 6700-200/2.60 Type B"),
    )
    .unwrap();
    run(&mut app, &format!("open path=\"{}\"", other.display()));
    assert!(app.state.robot.is_some(), "the stand-in robot is drawn");
    let out = run(&mut app, "robot.models");
    assert_eq!(out.rows.len(), 6);
    assert!(
        out.rows.iter().all(|r| !r.ends_with(", current")),
        "{:?}",
        out.rows
    );
    assert_eq!(
        out.message,
        "6 robot models this build carries; the open backup's robot \
         IRB 6700-200/2.60 Type B is none of them"
    );
    let cell = app.state.cell.as_ref().unwrap();
    assert_eq!(
        cell.robot_label(),
        "IRB 6700-200/2.60 Type B (not modelled; the virtual controller cannot run it)"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn station_new_takes_a_robot() {
    let mut app = AppAutomation::new(AppState::demo());
    // By id, by name (quoted: it has a space), and the default.
    let out = run(&mut app, "station.new name=Small robot=irb1200-5-0.9");
    assert_eq!(out.message, "new station Small with an ABB IRB 1200-5/0.9");
    assert!(out.reloaded);
    let robot = app.state.robot.as_ref().unwrap();
    assert_eq!(robot.description.id, "irb1200-5-0.9");
    assert!(app.state.object_by_name("IRB1200").is_ok());
    assert!(app.state.object_by_name("IRB4600").is_err());
    run(
        &mut app,
        "station.new name=Named robot=\"IRB 4600-20/2.50\"",
    );
    assert_eq!(
        app.state.robot.as_ref().unwrap().description.id,
        "irb4600-20-2.50"
    );
    run(&mut app, "station.new name=Plain");
    assert_eq!(
        app.state.robot.as_ref().unwrap().description.id,
        "irb4600-40-2.55"
    );
    // An unknown robot is refused with the ids this build carries, and the
    // station stays as it was.
    let said = fails(&mut app, "station.new name=Big robot=irb6700");
    assert!(said.contains("'irb6700'"), "{said}");
    for d in station_model::robots::catalog() {
        assert!(said.contains(d.id), "{said}");
    }
    assert_eq!(app.state.station_name.as_deref(), Some("Plain"));
    assert_eq!(
        app.state.robot.as_ref().unwrap().description.id,
        "irb4600-40-2.55"
    );
}

#[test]
fn station_new_takes_robotware() {
    let mut app = AppAutomation::new(AppState::demo());
    // Given: the program is checked for it from the start, written as the
    // manuals write releases.
    run(&mut app, "station.new name=Later robotware=6.16.3");
    assert_eq!(app.state.program.robotware, "6.16.03");
    assert_eq!(app.state.journal.undo_len(), 0);
    // Not given: the default.
    run(&mut app, "station.new name=Default");
    assert_eq!(app.state.program.robotware, "6.10.01");
    // A text that is no version is refused naming it; the station stays.
    let said = fails(&mut app, "station.new name=Bad robotware=nine");
    assert!(said.contains("'nine'"), "{said}");
    assert_eq!(app.state.station_name.as_deref(), Some("Default"));
}

/// The SC-M3-13 program (four MoveLs, the second near the wrist
/// singularity, the fourth near the shoulder singularity), shared with the
/// scenario suites.
#[path = "common/singular_moves.rs"]
#[allow(dead_code)]
mod singular_moves;

/// The demo station with the SC-M3-13 program as its own, simulated.
fn station_with_a_singular_run() -> AppAutomation {
    use singular_moves::{MOVES, SingularMoves};
    let mut app = AppAutomation::new(AppState::demo());
    let robot = app.state.robot.as_ref().unwrap();
    let model = robot.model.clone();
    let base = app.state.station.world_pose(robot.base).unwrap();
    let text = format!(
        "MODULE M3Singular\n{}    PROC main()\n        Path_M3_13;\n    ENDPROC\n    \
         PROC Path_M3_13()\n{MOVES}    ENDPROC\nENDMODULE\n",
        SingularMoves::new(&model).decls(&model, &base)
    );
    let mut ctx = Ctx {
        app: &mut app,
        settings: None,
    };
    api::run(&mut ctx, &Call::new("rapid.write").with("text", &text)).unwrap();
    run(&mut app, "simulate");
    assert_eq!(app.last_sim.as_ref().unwrap().report.closest.len(), 4);
    app
}

#[test]
fn motion_singularities_lists_moves_below_the_limit() {
    let mut app = station_with_a_singular_run();
    let closest = app.last_sim.as_ref().unwrap().report.closest.clone();
    let listed = |out: &api::Outcome| -> Vec<String> {
        // "t=… s  MoveL pM313B  wrist: …" -> "pM313B wrist"
        out.rows
            .iter()
            .map(|r| {
                let mut words = r.split_whitespace().skip(3);
                let target = words.next().unwrap_or_default();
                let kind = words.next().unwrap_or_default().trim_end_matches(':');
                format!("{target} {kind}")
            })
            .collect()
    };

    // At the default limits: the two moves the program puts near.
    let out = run(&mut app, "motion.singularities");
    assert_eq!(listed(&out), ["pM313B wrist", "pM313D shoulder"]);
    // Every kind of a move under its limit is listed, all rows in time
    // order: with the shoulder limit far out, every move's shoulder row
    // comes in beside pM313B's wrist row.
    let out = run(&mut app, "motion.singularities shoulder=5000");
    let times: Vec<f64> = out
        .rows
        .iter()
        .map(|r| r[2..r.find(" s ").unwrap()].parse().unwrap())
        .collect();
    assert_eq!(out.rows.len(), 5, "{:#?}", out.rows);
    assert!(times.windows(2).all(|w| w[0] <= w[1]), "{times:?}");
    let mut rows = listed(&out);
    rows.sort();
    assert_eq!(
        rows,
        [
            "pM313A shoulder",
            "pM313B shoulder",
            "pM313B wrist",
            "pM313C shoulder",
            "pM313D shoulder"
        ]
    );
    assert!(
        out.message
            .starts_with("4 of 4 linear or circular moves came near a singularity"),
        "{}",
        out.message
    );
    // Limits take arithmetic, and a limit just above a move's minimum
    // lists it while one at the minimum does not (below, not at).
    let b_wrist = closest[1].wrist.0.to_degrees();
    let out = run(
        &mut app,
        &format!("motion.singularities wrist={:.9}+0.001 shoulder=0", b_wrist),
    );
    assert_eq!(listed(&out), ["pM313B wrist"]);
    let out = run(
        &mut app,
        &format!("motion.singularities wrist={:.9}-0.001 shoulder=0", b_wrist),
    );
    assert!(out.rows.is_empty(), "{:#?}", out.rows);
    assert!(
        out.message.starts_with("0 of 4 linear or circular moves"),
        "{}",
        out.message
    );
    // It only reads: nothing to undo, the run is kept.
    assert!(app.last_sim.is_some());
    assert_eq!(
        openstation_app::api::find("motion.singularities")
            .unwrap()
            .kind,
        api::CmdKind::Read
    );
}

#[test]
fn motion_singularities_without_a_run_says_so() {
    let mut app = AppAutomation::new(AppState::demo());
    let said = fails(&mut app, "motion.singularities");
    assert_eq!(said, "no simulation has run yet — run simulate first");
    // The same in an opened backup that has not run.
    let dir = scratch("sing-no-run");
    write_sample_backup(&dir.join("Cell")).unwrap();
    run(
        &mut app,
        &format!("open path=\"{}\"", dir.join("Cell").display()),
    );
    assert!(app.state.cell.is_some());
    let said = fails(&mut app, "motion.singularities");
    assert_eq!(said, "no simulation has run yet — run simulate first");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn motion_singularities_rejects_a_negative_limit() {
    let mut app = station_with_a_singular_run();
    for (line, key) in [
        ("motion.singularities wrist=-1", "wrist"),
        ("motion.singularities shoulder=-0.5", "shoulder"),
        ("motion.singularities elbow=2-3", "elbow"),
    ] {
        let said = fails(&mut app, line);
        assert!(
            said.starts_with(&format!("{key}=")) && said.contains("is not a limit: give 0 or more"),
            "{line}: {said}"
        );
    }
    // Not a number, or not finite, is refused naming the argument too.
    let said = fails(&mut app, "motion.singularities wrist=abc");
    assert_eq!(said, "wrist=abc is not a number");
    let said = fails(&mut app, "motion.singularities elbow=1/0");
    assert_eq!(said, "elbow=1/0 is not a number");
    let said = fails(&mut app, "motion.singularities speed=3");
    assert!(said.contains("has no argument speed="), "{said}");
}

// ---- The perf check (M2-b1, SC-M2-20's structural half) -------------------

#[test]
fn perf_model_writes_a_loadable_glb() {
    let dir = scratch("perf-model");
    let mut app = AppAutomation::new(AppState::demo());
    for (indexed, name, in_file) in [(true, "torus", 10_000), (false, "torus_soup", 60_000)] {
        let path = dir.join(format!("{name}.glb"));
        // GIVEN perf.model writes a 20 000-triangle torus (n = 100).
        let out = run(
            &mut app,
            &format!(
                "perf.model file=\"{}\" triangles=20000 indexed={indexed}",
                path.display()
            ),
        );
        let bytes = std::fs::metadata(&path).unwrap().len();
        assert_eq!(
            out.rows,
            [
                "n: 100 (quads around each way)".to_owned(),
                "triangles: 20000".to_owned(),
                format!("vertices: 10000 distinct, {in_file} in the file"),
                format!("bytes: {bytes}"),
            ]
        );
        // WHEN it is imported as File > Import imports it.
        let said = run(&mut app, &format!("import path=\"{}\"", path.display())).message;
        // THEN it has 2n² triangles, and its world bounds are the torus's:
        // ±(R + r) = ±500 mm in X and Y, ±r = ±100 mm in Z (glTF metres and
        // +Y up turned into millimetres and +Z up).
        assert!(said.contains("(20000 triangles"), "{said}");
        let s = &app.state;
        let id = s.object_by_name(name).unwrap();
        let b = s.station.world_bounds(id).unwrap();
        for (got, want) in [
            (b.min.x, -500.0),
            (b.max.x, 500.0),
            (b.min.y, -500.0),
            (b.max.y, 500.0),
            (b.min.z, -100.0),
            (b.max.z, 100.0),
        ] {
            assert!((got - want).abs() <= 1e-3, "{name}: {b:?}");
        }
    }
    // A count outside the range is refused and nothing is written.
    let none = dir.join("none.glb");
    let said = fails(
        &mut app,
        &format!("perf.model file=\"{}\" triangles=7", none.display()),
    );
    assert_eq!(said, "triangles=7 is outside 8..=20000000");
    assert!(!none.exists());
    // A folder that is not there is named.
    let nowhere = dir.join("missing").join("x.glb");
    let said = fails(
        &mut app,
        &format!("perf.model file=\"{}\" triangles=8", nowhere.display()),
    );
    assert!(said.starts_with("cannot write "), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn perf_orbit_refuses_without_a_window() {
    use openstation_app::i18n::{WorkText as W, tw};
    use openstation_app::perf::{ORBIT_MODES, PerfRequest};
    let mut app = AppAutomation::new(AppState::demo());
    // Without a window (a script, the local API, MCP headless): refused.
    assert_eq!(fails(&mut app, "perf.orbit"), tw(W::PerfOrbitNeedsWindow));
    assert!(app.perf_request.is_none());
    // With the window's settings it asks the window for the run.
    let mut settings = openstation_app::settings::Settings::in_memory();
    let mut window = |app: &mut AppAutomation, line: &str| {
        let mut ctx = Ctx {
            app,
            settings: Some(&mut settings),
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
    };
    window(&mut app, "perf.orbit").unwrap();
    assert_eq!(
        app.perf_request.take(),
        Some(PerfRequest::Orbit {
            seconds: 3.0,
            modes: ORBIT_MODES.iter().map(|m| (*m).to_owned()).collect(),
            out: None,
        })
    );
    window(
        &mut app,
        "perf.orbit seconds=1.5 modes=points,shaded out=o.json",
    )
    .unwrap();
    assert_eq!(
        app.perf_request.take(),
        Some(PerfRequest::Orbit {
            seconds: 1.5,
            modes: vec!["points".to_owned(), "shaded".to_owned()],
            out: Some(PathBuf::from("o.json")),
        })
    );
    // Bad values are refused and nothing is asked.
    for (line, said) in [
        ("perf.orbit seconds=0", "seconds=0 is outside 0.1..=60"),
        ("perf.orbit modes=flat", "modes: flat is not one of"),
    ] {
        let e = window(&mut app, line).unwrap_err();
        assert!(e.message.starts_with(said), "{line}: {}", e.message);
        assert!(app.perf_request.is_none());
    }
}

#[test]
fn perf_report_says_nothing_measured_yet() {
    use openstation_app::i18n::{WorkText as W, tw};
    let mut app = AppAutomation::new(AppState::demo());
    let out = run(&mut app, "perf.report");
    assert_eq!(out.message, tw(W::PerfNothingYet));
    assert!(out.rows.is_empty());
    // What was measured is listed.
    app.perf.last_pick = Some(openstation_app::perf::PickTime {
        ms: 1.5,
        what: "hover",
    });
    app.perf.last_import = Some(openstation_app::perf::LoadResult {
        what: "torus.glb".to_owned(),
        triangles: 20_000,
        vertices: 10_000,
        phases: vec![("read".to_owned(), 0.25), ("add".to_owned(), 0.5)],
        total_s: None,
    });
    let out = run(&mut app, "perf.report");
    assert_eq!(out.message, tw(W::PerfReportTitle));
    assert_eq!(
        out.rows,
        [
            "last import: torus.glb: not drawn (no renderer) (read 0.250, add 0.500); 20000 \
             triangles, 10000 vertices",
            "last pick (hover): 1.50 ms",
        ]
    );
}

/// M2-b6: `open` without a window times the station until it is built;
/// `perf.report` lists it with the archive's phases (nothing draws it).
#[test]
fn open_without_a_window_times_the_station_load() {
    let dir = scratch("perf-open");
    let file = dir.join("timed.ostation");
    let mut app = AppAutomation::new(AppState::demo());
    run(&mut app, &format!("save path=\"{}\"", file.display()));
    assert_eq!(app.perf.last_station_load, None, "a save is not a load");
    run(&mut app, &format!("open path=\"{}\"", file.display()));
    let load = app.perf.last_station_load.clone().expect("timed");
    assert_eq!(load.what, "timed.ostation");
    let phases: Vec<&str> = load.phases.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(phases, ["read", "parse", "meshes", "build", "cell"]);
    assert_eq!(load.total_s, None);
    let out = run(&mut app, "perf.report");
    assert_eq!(out.rows.len(), 1, "{:?}", out.rows);
    assert!(
        out.rows[0]
            .starts_with("last station load: timed.ostation: not drawn (no renderer) (read "),
        "{:?}",
        out.rows
    );
    assert!(out.rows[0].contains(", cell 0.000); "), "{:?}", out.rows);
    // A station that fails to open leaves the last figures as they were.
    let bad = dir.join("bad.ostation");
    std::fs::write(&bad, "not json").unwrap();
    let e = api::run(
        &mut Ctx {
            app: &mut app,
            settings: None,
        },
        &Call::parse(&format!("open path=\"{}\"", bad.display())).unwrap(),
    );
    assert!(e.is_err());
    assert_eq!(app.perf.last_station_load, Some(load));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn perf_commands_have_their_kinds() {
    use openstation_app::agent::{always_asks, is_reading};
    use openstation_app::api::CmdKind;
    let spec = |n: &str| api::find(n).unwrap();
    // perf.model writes a file the caller names: asked in every mode.
    assert_eq!(spec("perf.model").kind, CmdKind::File);
    assert!(always_asks(spec("perf.model")));
    // perf.orbit turns the user's view with vsync off: never a plain read.
    assert_eq!(spec("perf.orbit").kind, CmdKind::Setting);
    assert!(!is_reading(spec("perf.orbit")) && !always_asks(spec("perf.orbit")));
    // perf.report only reports.
    assert_eq!(spec("perf.report").kind, CmdKind::Read);
    assert!(is_reading(spec("perf.report")));
    for n in ["perf.model", "perf.orbit", "perf.report"] {
        assert!(!spec(n).edits, "{n}");
    }
}

// ---- Viewport playback of the last run (M2-a8)

const PLAYBACK: [&str; 4] = [
    "playback.seek t=1",
    "playback.play",
    "playback.pause",
    "playback.rewind",
];

/// Run a command as the window does: with the user's settings.
fn in_window(app: &mut AppAutomation, line: &str) -> Result<api::Outcome, String> {
    let mut settings = openstation_app::settings::Settings::in_memory();
    let mut ctx = Ctx {
        app,
        settings: Some(&mut settings),
    };
    api::run(&mut ctx, &Call::parse(line).unwrap()).map_err(|e| e.message)
}

/// The robot's joints now (radians).
fn robot_joints(app: &AppAutomation) -> [f64; 6] {
    app.state.robot.as_ref().unwrap().joints
}

fn assert_joints(got: [f64; 6], want: [f64; 6], what: &str) {
    for (i, (g, w)) in got.iter().zip(&want).enumerate() {
        assert!((g - w).abs() < 1e-12, "{what}: axis {} {g} != {w}", i + 1);
    }
}

/// The demo station, its program simulated through the engine.
fn simulated_demo() -> AppAutomation {
    let mut app = AppAutomation::new(AppState::demo());
    run(&mut app, "simulate");
    assert!(app.last_sim.as_ref().unwrap().report.trajectory.len() > 2);
    app
}

#[test]
fn playback_commands_refuse_without_a_run() {
    use openstation_app::hook::PLAYBACK_NO_RUN;
    let dir = scratch("playback-no-run");
    write_sample_backup(&dir.join("Cell")).unwrap();
    // The demo station, then the synthetic backup: neither has run.
    let mut app = AppAutomation::new(AppState::demo());
    for backup in [false, true] {
        if backup {
            run(
                &mut app,
                &format!("open path=\"{}\"", dir.join("Cell").display()),
            );
            assert!(app.state.cell.is_some());
        }
        let joints = robot_joints(&app);
        for line in PLAYBACK {
            // Without a window and in the window alike: "simulate first".
            assert_eq!(fails(&mut app, line), PLAYBACK_NO_RUN, "{line}");
            assert_eq!(in_window(&mut app, line).unwrap_err(), PLAYBACK_NO_RUN);
        }
        assert!(PLAYBACK_NO_RUN.contains("simulate first"));
        // Nothing moved, nothing plays.
        assert_eq!(robot_joints(&app), joints);
        assert!(!app.playback.playing);
    }
    // A view of the run: a setting, not an undo step.
    for line in PLAYBACK {
        let name = line.split_whitespace().next().unwrap();
        let spec = api::find(name).unwrap();
        assert_eq!(spec.kind, api::CmdKind::Setting, "{name}");
        assert!(!spec.edits, "{name}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn playback_play_refuses_headless_and_names_seek() {
    let mut app = simulated_demo();
    let cycle = app.last_sim.as_ref().unwrap().report.cycle_time_s;
    // A run here ends with the robot at its end, shown paused there.
    assert_eq!(app.playback.t, cycle);
    assert!(!app.playback.playing);
    // Without a window nothing would advance it: refused, naming the
    // command that works here.
    let said = fails(&mut app, "playback.play");
    assert!(said.contains("use playback.seek"), "{said}");
    assert!(!app.playback.playing);
    // In the window: from the start (it was at the end), playing, at the
    // rate given, which stays for later plays.
    let out = in_window(&mut app, "playback.play rate=2").unwrap();
    assert!(app.playback.playing);
    assert_eq!(app.playback.t, 0.0);
    assert_eq!(app.playback.rate, 2.0);
    assert!(out.message.contains("playing at 2x"), "{}", out.message);
    // Pause answers where it is.
    let out = in_window(&mut app, "playback.pause").unwrap();
    assert!(!app.playback.playing);
    assert_eq!(
        out.message,
        format!("paused the last run at 0.00 s of {cycle:.2} s, paused")
    );
    // Play again from the middle carries on from there.
    run(&mut app, "playback.seek at=0.5");
    in_window(&mut app, "playback.play").unwrap();
    assert!(app.playback.playing);
    assert!((app.playback.t - cycle / 2.0).abs() < 1e-12);
    assert_eq!(app.playback.rate, 2.0);
    // A speed that is not one is refused and changes nothing.
    for bad in ["rate=0", "rate=-1", "rate=1/0"] {
        let e = in_window(&mut app, &format!("playback.play {bad}")).unwrap_err();
        assert!(e.contains("rate="), "{bad}: {e}");
        assert_eq!(app.playback.rate, 2.0);
    }
}

#[test]
fn playback_rewind_puts_the_robot_at_the_first_sample() {
    for backup in [false, true] {
        let dir = scratch("playback-rewind");
        let mut app = if backup {
            write_sample_backup(&dir.join("Cell")).unwrap();
            let mut app = AppAutomation::default();
            run(
                &mut app,
                &format!("open path=\"{}\"", dir.join("Cell").display()),
            );
            run(&mut app, "simulate entry=main");
            app
        } else {
            simulated_demo()
        };
        let trajectory = app.last_sim.as_ref().unwrap().report.trajectory.clone();
        let (first, last) = (trajectory[0].joints, trajectory.last().unwrap().joints);
        assert!(
            first.iter().zip(&last).any(|(a, b)| (a - b).abs() > 1e-3),
            "the run must move the robot for this test to mean anything"
        );
        // The run left the robot at its end; it plays in the window.
        assert_joints(robot_joints(&app), last, "after the run");
        in_window(&mut app, "playback.play").unwrap();
        run(&mut app, "playback.seek at=0.7");
        in_window(&mut app, "playback.play").unwrap();
        assert!(app.playback.playing);
        // WHEN rewound: the first sample, paused, at time 0.
        let out = run(&mut app, "playback.rewind");
        assert_joints(robot_joints(&app), first, "after rewind");
        assert!(!app.playback.playing);
        assert_eq!(app.playback.t, 0.0);
        let deg: Vec<String> = first
            .iter()
            .map(|j| format!("{:.3}", j.to_degrees()))
            .collect();
        assert_eq!(out.rows, [format!("joints (deg): {}", deg.join(", "))]);
        // Nothing to undo: a view of the run.
        assert_eq!(app.state.journal.undo_len(), 0, "backup {backup}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn playback_seek_pauses() {
    use openstation_app::program::joints_at;
    let mut app = simulated_demo();
    let trajectory = app.last_sim.as_ref().unwrap().report.trajectory.clone();
    let cycle = app.last_sim.as_ref().unwrap().report.cycle_time_s;
    in_window(&mut app, "playback.play").unwrap();
    assert!(app.playback.playing);
    // WHEN a moment is shown: playback pauses there and the robot has the
    // run's joints of that moment (between samples, interpolated).
    let half = cycle / 2.0;
    let out = run(&mut app, &format!("playback.seek t={half}"));
    assert!(!app.playback.playing);
    assert_eq!(app.playback.t, half);
    assert_joints(
        robot_joints(&app),
        joints_at(&trajectory, half).unwrap(),
        "t=half",
    );
    assert_eq!(
        out.message,
        format!("showing the last run at {half:.2} s of {cycle:.2} s, paused")
    );
    // at= is a fraction of the run; t= outside it is clamped to its ends.
    run(&mut app, "playback.seek at=0.25");
    assert_eq!(app.playback.t, cycle * 0.25);
    run(&mut app, "playback.seek t=-5");
    assert_eq!(app.playback.t, 0.0);
    assert_joints(robot_joints(&app), trajectory[0].joints, "t=-5");
    run(&mut app, &format!("playback.seek t={cycle}+100"));
    assert_eq!(app.playback.t, cycle);
    assert_joints(
        robot_joints(&app),
        trajectory.last().unwrap().joints,
        "past the end",
    );
    // Exactly one of t= and at=; at= within 0..1. Refusals move nothing.
    let before = robot_joints(&app);
    for (line, said) in [
        ("playback.seek", "needs t="),
        ("playback.seek t=1 at=0.5", "not both"),
        (
            "playback.seek at=1.5",
            "at=1.5 is not a fraction of the run",
        ),
        ("playback.seek at=-0.1", "is not a fraction of the run"),
        ("playback.seek t=abc", "t=abc is not a number"),
    ] {
        let e = fails(&mut app, line);
        assert!(e.contains(said), "{line}: {e}");
    }
    assert_eq!(robot_joints(&app), before);
    assert_eq!(app.playback.t, cycle);
}

/// `path.teach` and `path.order` are Edit commands (one undo step, tried on
/// a copy for an AI client, not asked about in every mode) and tools of
/// the MCP layer under their tool names.
#[test]
fn teach_and_order_are_edit_commands_and_tools() {
    use openstation_app::agent::{always_asks, is_reading, spec_of};
    use openstation_app::api::CmdKind;
    for (command, tool) in [("path.teach", "path_teach"), ("path.order", "path_order")] {
        let spec = api::find(command).unwrap();
        assert_eq!(spec.kind, CmdKind::Edit, "{command}");
        assert!(spec.edits, "{command}");
        assert!(!always_asks(spec) && !is_reading(spec), "{command}");
        assert_eq!(spec_of(tool).map(|s| s.name), Some(command));
    }
}

/// The angle between two orientations, rad (the sign of a quaternion does
/// not matter).
fn turn_between(a: glam::DQuat, b: glam::DQuat) -> f64 {
    2.0 * a.dot(b).abs().min(1.0).acos()
}

/// `path.teach` on a station: the target is the robot's TCP in the work
/// object named, the move is the path's last with the kind's default
/// motion, one undo step; a name that is taken or not a RAPID name is
/// refused naming it, and nothing changes.
#[test]
fn path_teach_takes_a_name_and_refuses_a_duplicate() {
    use openstation_app::program::MoveKind;
    let mut app = AppAutomation::new(AppState::demo());
    run(&mut app, "robot.joints deg=10,-20,30,0,40,0");
    let tcp = app
        .state
        .robot
        .as_ref()
        .unwrap()
        .tcp_world(&app.state.station)
        .unwrap();
    let steps = app.state.journal.undo_len();
    let moves = app.state.program.paths[0].rows.len();

    let out = run(
        &mut app,
        "path.teach path=Path_10 kind=j name=pTaught wobj=wobj_plate",
    );
    assert_eq!(out.rows, ["pTaught"]);
    assert!(out.message.contains("pTaught"), "{}", out.message);
    assert_eq!(app.state.journal.undo_len(), steps + 1);
    let path = &app.state.program.paths[0];
    assert_eq!(path.rows.len(), moves + 1);
    let row = path.rows.last().unwrap();
    let id = app.state.target_by_name("pTaught").unwrap();
    assert_eq!(row.target, id);
    assert_eq!(row.kind, MoveKind::Joint);
    assert_eq!((row.speed.as_str(), row.zone.as_str()), ("v1000", "z50"));
    // In the work object named, where the TCP is (within 1e-9 mm).
    let wobj = app.state.object_by_name("wobj_plate").unwrap();
    let target = app
        .state
        .station
        .targets()
        .iter()
        .find(|t| t.id == id)
        .unwrap()
        .clone();
    assert_eq!(target.frame, Some(wobj));
    let world = app.state.station.target_world_pose(id).unwrap();
    assert!((world.translation - tcp.translation).length() < 1e-9);
    assert!(turn_between(world.rotation, tcp.rotation) < 1e-9);
    let local = app
        .state
        .station
        .world_pose(wobj)
        .unwrap()
        .inverse()
        .compose(tcp);
    assert!((target.pose.translation - local.translation).length() < 1e-9);

    // Taken names (any case, a part's, a path's) and names RAPID refuses.
    for bad in ["pTaught", "PTAUGHT", "Plate", "Path_10", "2nd", "MoveL"] {
        let err = fails(&mut app, &format!("path.teach path=Path_10 name={bad}"));
        assert!(err.contains(bad), "{bad}: {err}");
    }
    assert_eq!(app.state.journal.undo_len(), steps + 1);
    assert_eq!(app.state.program.paths[0].rows.len(), moves + 1);

    // Without a name: the next free Target_N, a MoveL with its defaults,
    // at a step given, in the world.
    let out = run(&mut app, "path.teach path=Path_10 step=1 wobj=world");
    let name = out.rows[0].clone();
    assert!(name.starts_with("Target_"), "{name}");
    let first = &app.state.program.paths[0].rows[0];
    assert_eq!(first.target, app.state.target_by_name(&name).unwrap());
    assert_eq!(first.kind, MoveKind::Linear);
    assert_eq!((first.speed.as_str(), first.zone.as_str()), ("v200", "z1"));
    assert_eq!(app.state.journal.undo_len(), steps + 2);

    // Undo takes the move and its target away in one step.
    app.state.undo().unwrap();
    assert!(app.state.target_by_name(&name).is_none());
    assert_eq!(app.state.program.paths[0].rows.len(), moves + 1);

    // One path only; a part is not a work object; tool= is a backup's.
    run(&mut app, "path.new name=Path_20");
    let steps = app.state.journal.undo_len();
    let err = fails(&mut app, "path.teach path=Path_10,Path_20 kind=l");
    assert!(err.contains("name one"), "{err}");
    let err = fails(&mut app, "path.teach path=Path_10 wobj=Plate");
    assert!(!err.is_empty());
    let err = fails(&mut app, "path.teach path=Path_10 tool=tool0");
    assert!(err.contains("tool="), "{err}");
    assert_eq!(app.state.journal.undo_len(), steps);

    // A work object's own name comes before the frame words: `wobj=World`
    // is the work object named World, not the world; a name two objects
    // share is refused naming it.
    let named = app
        .state
        .station
        .add_object("World", ObjectKind::WorkObject, Pose::IDENTITY, None)
        .unwrap();
    let out = run(&mut app, "path.teach path=Path_10 wobj=World");
    let id = app.state.target_by_name(&out.rows[0]).unwrap();
    let frame = app.state.station.targets().iter().find(|t| t.id == id);
    assert_eq!(frame.unwrap().frame, Some(named));
    assert_eq!(app.state.journal.undo_len(), steps + 1);
    app.state
        .station
        .add_object("wobj_plate", ObjectKind::WorkObject, Pose::IDENTITY, None)
        .unwrap();
    let err = fails(&mut app, "path.teach path=Path_10 wobj=wobj_plate");
    assert!(
        err.contains("more than one") && err.contains("wobj_plate"),
        "{err}"
    );
    assert_eq!(app.state.journal.undo_len(), steps + 1);
}

/// `path.teach` with a backup open: a robtarget where the TCP is, written
/// like the move it goes next to, as one edit (one build) and one undo
/// step; a taken name is refused; `path.order` is a station's.
#[test]
fn path_teach_on_a_backup_is_one_edit_and_one_build() {
    use program_ir::ir::MotionKind;
    let dir = scratch("teach-backup");
    let backup = dir.join("Cell");
    write_sample_backup(&backup).unwrap();
    let mut app = AppAutomation::new(AppState::default());
    run(&mut app, &format!("open path=\"{}\"", backup.display()));
    run(&mut app, "robot.joints deg=0,10,10,0,60,0");

    let cell = app.state.cell.as_ref().unwrap();
    let (revision, edits) = (cell.revision(), cell.edits().len());
    let r = cell.build.routine_by_name("Seam_1").unwrap();
    let moves = cell.build.routines[r].moves.len();
    let steps = app.state.journal.undo_len();
    let out = run(&mut app, "path.teach path=Seam_1 kind=j name=pTaught");
    assert_eq!(out.rows, ["pTaught"]);

    let cell = app.state.cell.as_ref().unwrap();
    assert_eq!(cell.revision(), revision + 1, "one build");
    assert_eq!(cell.edits().len(), edits + 1, "one edit");
    assert_eq!(app.state.journal.undo_len(), steps + 1);
    assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
    let rt = &cell.build.routines[r];
    assert_eq!(rt.moves.len(), moves + 1);
    let mv = &cell.build.moves[rt.moves.end - 1];
    assert_eq!(mv.target_label, "pTaught");
    assert_eq!(mv.kind, MotionKind::Joint);
    // Written like the move before it: its tool and work object.
    assert!(mv.tool.eq_ignore_ascii_case("tTorch"), "{}", mv.tool);
    assert_eq!(cell.frame_name(&mv.frame), "wTable");
    // The robtarget is where the TCP is (written with 5 decimals in mm and
    // 8 in the quaternion, so within 1e-4 mm and 1e-6 rad).
    let robot = app.state.robot.as_ref().unwrap();
    let flange = robot.flange_world(&app.state.station).unwrap();
    let tool = cell
        .build
        .tools
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case("tTorch"))
        .unwrap();
    let tcp = flange.compose(tool.tframe);
    let t = cell.build.target_by_name("pTaught").unwrap();
    let world = cell.build.targets[t].world.unwrap();
    assert!(
        (world.translation - tcp.translation).length() < 1e-4,
        "{:?} vs {:?}",
        world.translation,
        tcp.translation
    );
    assert!(turn_between(world.rotation, tcp.rotation) < 1e-6);

    // A name the program uses is refused naming it; nothing is written.
    let err = fails(&mut app, "path.teach path=Seam_1 name=pEdge");
    assert!(err.contains("pEdge"), "{err}");
    let cell = app.state.cell.as_ref().unwrap();
    assert_eq!(cell.revision(), revision + 1);

    // after= puts it second; wobj0 writes it in the world.
    let out = run(&mut app, "path.teach path=Seam_1 after=Seam_1:1 wobj=wobj0");
    let cell = app.state.cell.as_ref().unwrap();
    let second = &cell.build.moves[cell.build.routines[r].moves.start + 1];
    assert_eq!(second.target_label, out.rows[0]);
    assert_eq!(cell.frame_name(&second.frame), "wobj0");
    assert_eq!(second.kind, MotionKind::Linear);

    // Station paths only.
    let err = fails(&mut app, "path.order paths=Seam_1 up=true");
    assert!(err.contains("station paths"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// `path.order`: every path named moves at once, one undo step, past the
/// paths that do not move; nothing to move is refused; the selection
/// follows. `path.reverse` and `path.main` on several paths are one undo
/// step each too.
#[test]
fn path_order_moves_every_path_named_in_one_step() {
    let mut app = AppAutomation::new(AppState::demo());
    run(&mut app, "path.new name=Path_20");
    run(&mut app, "path.new name=Path_30");
    let order = |app: &AppAutomation| -> Vec<String> {
        app.state
            .program
            .paths
            .iter()
            .map(|p| p.name.clone())
            .collect()
    };
    assert_eq!(order(&app), ["Path_10", "Path_20", "Path_30"]);
    run(&mut app, "select paths=Path_10");
    let steps = app.state.journal.undo_len();

    let out = run(&mut app, "path.order paths=Path_30 up=true");
    assert_eq!(order(&app), ["Path_10", "Path_30", "Path_20"]);
    assert_eq!(out.rows, order(&app));
    // Both one place later, in one step.
    run(&mut app, "path.order paths=Path_10,Path_30 down=true");
    assert_eq!(order(&app), ["Path_20", "Path_10", "Path_30"]);
    assert_eq!(app.state.journal.undo_len(), steps + 2);
    // The selection is still Path_10, at its new place.
    assert_eq!(app.state.selection.paths, [1]);

    // A path first stays first; nothing moved is refused, nothing recorded.
    let err = fails(&mut app, "path.order paths=Path_20 up=true");
    assert!(err.contains("Path_20") && err.contains("first"), "{err}");
    // A path first and the one after it: neither can go up.
    let err = fails(&mut app, "path.order paths=Path_20,Path_10 up=true");
    assert!(err.contains("nothing moved"), "{err}");
    assert_eq!(app.state.journal.undo_len(), steps + 2);

    // To a place: 1 is first.
    run(&mut app, "path.order paths=Path_30 to=1");
    assert_eq!(order(&app), ["Path_30", "Path_20", "Path_10"]);
    for bad in [
        "path.order paths=Path_30",
        "path.order paths=Path_30 up=true down=true",
        "path.order paths=Path_30 to=0",
    ] {
        fails(&mut app, bad);
    }
    // One undo puts the order before back.
    app.state.undo().unwrap();
    assert_eq!(order(&app), ["Path_20", "Path_10", "Path_30"]);

    // Reverse and called-from-main on several paths: one undo step each.
    run(&mut app, "path.add path=Path_20 target=Target_10,Target_20");
    run(&mut app, "path.add path=Path_30 target=Target_20,Target_30");
    let steps = app.state.journal.undo_len();
    let targets = |app: &AppAutomation, i: usize| -> Vec<_> {
        app.state.program.paths[i]
            .rows
            .iter()
            .map(|r| r.target)
            .collect()
    };
    let (a, b) = (targets(&app, 0), targets(&app, 2));
    run(&mut app, "path.reverse paths=Path_20,Path_30");
    assert_eq!(app.state.journal.undo_len(), steps + 1);
    let rev = |v: Vec<_>| v.into_iter().rev().collect::<Vec<_>>();
    assert_eq!(targets(&app, 0), rev(a.clone()));
    assert_eq!(targets(&app, 2), rev(b.clone()));
    run(&mut app, "path.main paths=Path_20,Path_30 on=false");
    assert_eq!(app.state.journal.undo_len(), steps + 2);
    assert!(!app.state.program.paths[0].in_main && !app.state.program.paths[2].in_main);
    app.state.undo().unwrap();
    assert!(app.state.program.paths[0].in_main && app.state.program.paths[2].in_main);
    app.state.undo().unwrap();
    assert_eq!((targets(&app, 0), targets(&app, 2)), (a, b));
}

// ---- Transfer package (M7-a7)

/// Every file under `root`: forward-slash relative paths with their bytes.
fn files_under(root: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let rel = path.strip_prefix(root).unwrap().to_string_lossy();
                out.insert(rel.replace('\\', "/"), std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

#[test]
fn export_package_command() {
    let dir = scratch("export-package");
    // A station: the generated module, its program file, the list and the
    // station file. Not an undo step, and the station stays saved.
    let mut app = AppAutomation::new(AppState::demo());
    let undo = app.state.journal.undo_len();
    let pkg = dir.join("MainModule_package");
    let out = run(
        &mut app,
        &format!("export.package path=\"{}\"", pkg.display()),
    );
    assert!(
        out.message.starts_with(&format!(
            "Transfer package written to {} (4 files",
            pkg.display()
        )),
        "{}",
        out.message
    );
    assert_eq!(
        out.rows,
        ["task: T_ROB1", "module: RAPID/TASK1/PROGMOD/MainModule.mod"]
    );
    assert!(!out.reloaded);
    assert_eq!(app.state.journal.undo_len(), undo);
    let written = files_under(&pkg);
    let names: Vec<&str> = written.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "MANIFEST.sha256",
            "PACKAGE.txt",
            "RAPID/TASK1/PROGMOD/MainModule.mod",
            "RAPID/TASK1/PROGMOD/MainModule.pgf",
            "TRANSFER.txt",
            "station.osbackup",
        ]
    );
    assert_eq!(
        backup::package::transfer_list(&pkg).unwrap(),
        [(
            "T_ROB1".to_owned(),
            "RAPID/TASK1/PROGMOD/MainModule.mod".to_owned()
        )]
    );

    // The same folder again: refused, and the package is as it was.
    let e = fails(
        &mut app,
        &format!("export.package path=\"{}\"", pkg.display()),
    );
    assert!(e.starts_with("Cannot export the package: "), "{e}");
    assert!(e.contains("give a new or empty folder"), "{e}");
    assert_eq!(files_under(&pkg), written);

    // A list of folders is refused before anything is written, given as
    // two paths joined with a comma (as a list handed to a tool arrives) or
    // as path= twice.
    let (a, b) = (dir.join("a"), dir.join("b"));
    for line in [
        format!("export.package path=\"{},{}\"", a.display(), b.display()),
        format!("export.package path=\"{}, {}\"", a.display(), b.display()),
        format!(
            "export.package path=\"{}\" path=\"{}\"",
            a.display(),
            b.display()
        ),
    ] {
        let e = fails(&mut app, &line);
        assert!(e.starts_with("export.package writes one package"), "{e}");
        assert!(!a.exists() && !b.exists(), "{line}");
    }
    // A comma inside one folder name is a folder name.
    let comma = dir.join("cell 3, line 2");
    run(
        &mut app,
        &format!("export.package path=\"{}\"", comma.display()),
    );
    assert_eq!(backup::package::verify(&comma).unwrap(), 4);

    // With a backup open: the motion task's program modules in the
    // backup's order, as the controller's files hold them (CR LF, ISO
    // 8859-1), and a program file listing both; the system module stays
    // out. Same command, same menu entry.
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    run(&mut app, &format!("open path=\"{}\"", original.display()));
    let backup_pkg = dir.join("backup_package");
    assert_eq!(
        openstation_app::archive::package_folder_name(&app.state),
        "MainModule_package"
    );
    let out = run(
        &mut app,
        &format!("export.package path=\"{}\"", backup_pkg.display()),
    );
    assert_eq!(
        out.rows,
        [
            "task: T_ROB1",
            "module: RAPID/TASK1/PROGMOD/MainModule.mod",
            "module: RAPID/TASK1/PROGMOD/Seams.mod",
        ]
    );
    let written = files_under(&backup_pkg);
    let names: Vec<&str> = written.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "MANIFEST.sha256",
            "PACKAGE.txt",
            "RAPID/TASK1/PROGMOD/MainModule.mod",
            "RAPID/TASK1/PROGMOD/MainModule.pgf",
            "RAPID/TASK1/PROGMOD/Seams.mod",
            "TRANSFER.txt",
            "station.osbackup",
        ]
    );
    let cell = app.state.cell.as_ref().unwrap();
    for module in ["MainModule.mod", "Seams.mod"] {
        let text = &cell
            .modules
            .iter()
            .find(|m| m.file_name == module)
            .unwrap()
            .text;
        let want = text.replace("\r\n", "\n").replace('\n', "\r\n");
        assert_eq!(
            written[&format!("RAPID/TASK1/PROGMOD/{module}")],
            want.as_bytes(),
            "{module}"
        );
    }
    assert_eq!(
        written["RAPID/TASK1/PROGMOD/MainModule.pgf"],
        b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\" ?>\r\n<Program>\r\n\
          \t<Module>MainModule.mod</Module>\r\n\t<Module>Seams.mod</Module>\r\n</Program>\r\n"
    );
    assert_eq!(
        backup::package::transfer_list(&backup_pkg).unwrap().len(),
        2
    );
    // An edited module goes in with its edit.
    run(&mut app, "moves.set moves=Seam_1:2 speed=v300");
    let edited = dir.join("edited_package");
    run(
        &mut app,
        &format!("export.package path=\"{}\"", edited.display()),
    );
    let seams = files_under(&edited)["RAPID/TASK1/PROGMOD/Seams.mod"].clone();
    let seams = String::from_utf8(seams).unwrap();
    assert!(seams.contains("MoveL pStart,v300,fine"), "{seams}");
    assert!(!seams.contains("MoveL pStart,v200"), "{seams}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_package_always_asks() {
    use mcp::{Map, ToolCall, ToolReply, json};
    use openstation_app::agent::{
        Approval, Env, Next, always_asks, call, is_reading, tool_name, tried_on_copy,
    };
    use openstation_app::api::CmdKind;
    use openstation_app::settings::PermissionMode;
    let spec = api::find("export.package").unwrap();
    assert_eq!(spec.kind, CmdKind::File);
    assert!(!spec.edits);
    assert!(always_asks(spec) && !is_reading(spec) && !tried_on_copy(spec));
    // An AI client's call waits for the user in Ask and in Auto, and is only
    // reported in Plan; nothing is written in any mode.
    let dir = scratch("export-package-asks");
    let pkg = dir.join("pkg");
    let mut app = AppAutomation::new(AppState::demo());
    let tc = ToolCall {
        name: tool_name("export.package"),
        arguments: json!({ "path": pkg.display().to_string() })
            .as_object()
            .cloned()
            .unwrap(),
        answers: Map::new(),
        can_ask: false,
        client: "test".to_owned(),
    };
    for mode in [PermissionMode::Ask, PermissionMode::Auto] {
        let env = Env { mode, window: true };
        let next = call(&mut app, &env, &tc);
        assert!(
            matches!(next, Next::Approve(Approval { files: true, .. })),
            "{mode:?}: {next:?}"
        );
    }
    let env = Env {
        mode: PermissionMode::Plan,
        window: true,
    };
    let next = call(&mut app, &env, &tc);
    assert!(
        matches!(&next, Next::Reply(ToolReply::Done(r)) if !r.is_error),
        "Plan: {next:?}"
    );
    assert!(!pkg.exists(), "an AI client's call wrote the package");

    // A JSON list of folders is refused in every mode before the user is
    // asked, relative names included (joined with commas they would read as
    // one folder named "pkgA,pkgB"); a list of one is that one folder.
    let listed = |value: mcp::Value| ToolCall {
        name: tool_name("export.package"),
        arguments: json!({ "path": value }).as_object().cloned().unwrap(),
        answers: Map::new(),
        can_ask: false,
        client: "test".to_owned(),
    };
    let (a, b) = (dir.join("pkgA"), dir.join("pkgB"));
    for value in [
        json!(["pkgA", "pkgB"]),
        json!([a.display().to_string(), b.display().to_string()]),
    ] {
        for mode in [PermissionMode::Ask, PermissionMode::Auto] {
            let env = Env { mode, window: true };
            let next = call(&mut app, &env, &listed(value.clone()));
            let Next::Reply(ToolReply::Done(r)) = &next else {
                panic!("{mode:?} {value}: {next:?}");
            };
            assert!(r.is_error, "{mode:?} {value}: {next:?}");
            assert!(
                format!("{next:?}").contains("not a list of 2"),
                "{mode:?} {value}: {next:?}"
            );
        }
    }
    assert!(!a.exists() && !b.exists() && !dir.join("pkgA,pkgB").exists());
    for mode in [PermissionMode::Ask, PermissionMode::Auto] {
        let env = Env { mode, window: true };
        let next = call(&mut app, &env, &listed(json!([pkg.display().to_string()])));
        assert!(
            matches!(next, Next::Approve(Approval { files: true, .. })),
            "{mode:?}: {next:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- Station backups (M7-a5)

#[test]
fn backup_commands_create_verify_restore() {
    let dir = scratch("backup-commands");
    let file = dir.join("demo.osbackup");
    let mut app = AppAutomation::new(AppState::demo());
    let undo = app.state.journal.undo_len();
    // create: not an undo step; the rows are the run settings it holds.
    let out = run(
        &mut app,
        &format!("backup.create path=\"{}\"", file.display()),
    );
    assert!(
        out.message
            .starts_with(&format!("Station backup written to {} (", file.display())),
        "{}",
        out.message
    );
    assert!(out.message.contains("0 files of the controller backup"));
    assert!(!out.reloaded);
    assert_eq!(out.rows[0], "entry: main");
    assert!(
        out.rows[1].starts_with("start-joints-rad: "),
        "{:?}",
        out.rows
    );
    assert_eq!(app.state.journal.undo_len(), undo);
    let bytes = std::fs::read(&file).unwrap();

    // verify: what the backup says of itself and holds; nothing written.
    let out = run(
        &mut app,
        &format!("backup.verify path=\"{}\"", file.display()),
    );
    assert!(
        out.message.contains("is a sound station backup: format 1"),
        "{}",
        out.message
    );
    assert_eq!(out.rows[0], "format version: 1");
    assert!(
        out.rows.contains(&"station: station.ostation".to_owned()),
        "{:?}",
        out.rows
    );
    assert!(out.rows.contains(&"controller backup: no".to_owned()));
    assert_eq!(std::fs::read(&file).unwrap(), bytes);

    // restore (open=true by default): the station is opened from the
    // restored folder.
    let ws = dir.join("ws");
    let mut other = AppAutomation::default();
    let out = run(
        &mut other,
        &format!(
            "backup.restore path=\"{}\" to=\"{}\"",
            file.display(),
            ws.display()
        ),
    );
    assert!(out.reloaded);
    assert!(
        out.message
            .starts_with(&format!("Station backup restored into {}", ws.display())),
        "{}",
        out.message
    );
    let station = ws.join("station.ostation");
    assert_eq!(other.state.station_path.as_deref(), Some(station.as_path()));
    assert_eq!(
        other.state.program.paths.len(),
        app.state.program.paths.len()
    );
    assert!(ws.join(backup::restore::MARKER).is_file());

    // A folder with content: refused without replace=true (the earlier
    // restore's folder, with the hint), replaced with it.
    let e = fails(
        &mut other,
        &format!(
            "backup.restore path=\"{}\" to=\"{}\"",
            file.display(),
            ws.display()
        ),
    );
    assert!(e.starts_with("Cannot restore the station backup: "), "{e}");
    assert!(e.contains("give replace=true"), "{e}");
    let out = run(
        &mut other,
        &format!(
            "backup.restore path=\"{}\" to=\"{}\" replace=true",
            file.display(),
            ws.display()
        ),
    );
    assert!(
        out.message.contains("earlier restore was replaced"),
        "{}",
        out.message
    );
    // A folder OpenStation did not restore: refused even with replace=true,
    // and left as it was.
    let theirs = dir.join("theirs");
    std::fs::create_dir(&theirs).unwrap();
    std::fs::write(theirs.join("keep.txt"), b"mine").unwrap();
    for extra in ["", " replace=true"] {
        let e = fails(
            &mut other,
            &format!(
                "backup.restore path=\"{}\" to=\"{}\"{extra}",
                file.display(),
                theirs.display()
            ),
        );
        assert!(e.contains("not empty"), "{e}");
        assert_eq!(files_under(&theirs).len(), 1);
        assert_eq!(std::fs::read(theirs.join("keep.txt")).unwrap(), b"mine");
    }
    // open=false restores and leaves the app's station as it is.
    let before = other.state.station_path.clone();
    let out = run(
        &mut other,
        &format!(
            "backup.restore path=\"{}\" to=\"{}\" open=false",
            file.display(),
            dir.join("closed").display()
        ),
    );
    assert!(!out.reloaded);
    assert_eq!(other.state.station_path, before);
    assert!(dir.join("closed").join("station.ostation").is_file());

    // One file or folder per argument: a list is refused before anything
    // is read or written.
    let (a, b) = (dir.join("a.osbackup"), dir.join("b.osbackup"));
    for line in [
        format!("backup.create path=\"{},{}\"", a.display(), b.display()),
        format!(
            "backup.create path=\"{}\" path=\"{}\"",
            a.display(),
            b.display()
        ),
        format!(
            "backup.verify path=\"{}, {}\"",
            file.display(),
            file.display()
        ),
        format!(
            "backup.restore path=\"{}\" to=\"{},{}\"",
            file.display(),
            dir.join("x").display(),
            dir.join("y").display()
        ),
    ] {
        let e = fails(&mut app, &line);
        assert!(e.contains("takes one file or folder"), "{line}: {e}");
    }
    assert!(!a.exists() && !b.exists() && !dir.join("x").exists() && !dir.join("y").exists());

    // A changed byte: verify and restore name the file, nothing is written.
    let mut tampered = bytes.clone();
    let at = tampered.len() / 2;
    tampered[at] ^= 0x01;
    let bad = dir.join("bad.osbackup");
    std::fs::write(&bad, &tampered).unwrap();
    let e = fails(
        &mut app,
        &format!("backup.verify path=\"{}\"", bad.display()),
    );
    assert!(e.starts_with("The station backup cannot be used: "), "{e}");
    assert!(e.contains("byte"), "{e}");

    // With a controller backup open: it goes in, and the restored station
    // opens with it from the restored folder.
    let cell = dir.join("cell");
    write_sample_backup(&cell).unwrap();
    let mut with_cell = AppAutomation::default();
    run(&mut with_cell, &format!("open path=\"{}\"", cell.display()));
    let cell_file = dir.join("cell.osbackup");
    let out = run(
        &mut with_cell,
        &format!("backup.create path=\"{}\"", cell_file.display()),
    );
    assert!(
        !out.message.contains(" 0 files of the controller backup"),
        "{}",
        out.message
    );
    let out = run(
        &mut app,
        &format!("backup.verify path=\"{}\"", cell_file.display()),
    );
    assert!(
        out.rows.contains(&"controller backup: yes".to_owned()),
        "{:?}",
        out.rows
    );
    let cell_ws = dir.join("cell_ws");
    let mut restored = AppAutomation::default();
    run(
        &mut restored,
        &format!(
            "backup.restore path=\"{}\" to=\"{}\"",
            cell_file.display(),
            cell_ws.display()
        ),
    );
    let origin = &restored.state.cell.as_ref().unwrap().origin;
    assert_eq!(*origin, cell_ws.join("controller").join("cell"));
    // controller=false leaves its files out and says the link stays.
    let out = run(
        &mut with_cell,
        &format!(
            "backup.create path=\"{}\" controller=false",
            dir.join("thin.osbackup").display()
        ),
    );
    assert!(
        out.message.contains(" 0 files of the controller backup"),
        "{}",
        out.message
    );
    assert!(
        out.rows.last().unwrap().contains("left out"),
        "{:?}",
        out.rows
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A restore that wrote the folder but whose station cannot be opened says
/// both: where it restored and why it did not open.
#[test]
fn backup_restore_that_cannot_open_names_the_restored_folder() {
    use backup::safe_path::Limits;
    let dir = scratch("backup-restore-no-open");
    let file = dir.join("demo.osbackup");
    let mut app = AppAutomation::new(AppState::demo());
    run(
        &mut app,
        &format!("backup.create path=\"{}\"", file.display()),
    );
    // A sound backup whose station is of a format this build does not
    // open (the backup's own checks pass; only opening fails).
    let verified = backup::osbackup::open_file(&file, &Limits::DEFAULT).unwrap();
    let (header, mut files, dirs) = verified.into_parts();
    let station = String::from_utf8(files["station/station.json"].clone()).unwrap();
    let future = station.replacen("\"ostation\"", "\"ostation-from-the-future\"", 1);
    assert_ne!(future, station);
    files.insert("station/station.json".to_owned(), future.into_bytes());
    let files: Vec<(String, Vec<u8>)> = files.into_iter().collect();
    let odd = dir.join("future.osbackup");
    std::fs::write(
        &odd,
        backup::osbackup::create(&header, &files, &dirs, &Limits::DEFAULT).unwrap(),
    )
    .unwrap();
    let ws = dir.join("ws");
    let mut other = AppAutomation::default();
    let e = fails(
        &mut other,
        &format!(
            "backup.restore path=\"{}\" to=\"{}\"",
            odd.display(),
            ws.display()
        ),
    );
    assert!(
        e.starts_with(&format!("Station backup restored into {} (", ws.display())),
        "{e}"
    );
    assert!(
        e.contains("could not be opened (") && e.contains("ostation"),
        "{e}"
    );
    assert!(e.contains("replace=true"), "{e}");
    assert!(ws.join("station.ostation").is_file());
    assert!(ws.join(backup::restore::MARKER).is_file());
    assert_eq!(other.state.station_path, None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn backup_commands_always_ask() {
    use mcp::{Map, ToolCall, ToolReply, json};
    use openstation_app::agent::{
        Approval, Env, Next, always_asks, call, is_reading, tool_name, tools, tried_on_copy,
    };
    use openstation_app::api::CmdKind;
    use openstation_app::settings::PermissionMode;
    let dir = scratch("backup-asks");
    let file = dir.join("demo.osbackup");
    let mut app = AppAutomation::new(AppState::demo());
    run(
        &mut app,
        &format!("backup.create path=\"{}\"", file.display()),
    );
    let listed = tools();
    for (name, destructive) in [
        ("backup.create", false),
        ("backup.verify", false),
        ("backup.restore", true),
    ] {
        let spec = api::find(name).unwrap();
        assert_eq!(spec.kind, CmdKind::File, "{name}");
        assert_eq!(spec.edits, name == "backup.restore", "{name}");
        assert!(
            always_asks(spec) && !is_reading(spec) && !tried_on_copy(spec),
            "{name}"
        );
        let tool = listed
            .iter()
            .find(|t| t["name"] == tool_name(name))
            .unwrap_or_else(|| panic!("{name} is not offered"));
        assert_eq!(
            tool["annotations"]["destructiveHint"],
            json!(destructive),
            "{name}"
        );
        // An AI client's call waits for the user in Ask and in Auto; in
        // Plan it is only reported. Nothing is written or replaced.
        let mut args =
            json!({ "path": dir.join(format!("{name}.osbackup")).display().to_string() });
        if name == "backup.verify" || name == "backup.restore" {
            args["path"] = json!(file.display().to_string());
        }
        if name == "backup.restore" {
            args["to"] = json!(dir.join("ws").display().to_string());
        }
        let tc = ToolCall {
            name: tool_name(name),
            arguments: args.as_object().cloned().unwrap(),
            answers: Map::new(),
            can_ask: false,
            client: "test".to_owned(),
        };
        for mode in [PermissionMode::Ask, PermissionMode::Auto] {
            let next = call(&mut app, &Env { mode, window: true }, &tc);
            assert!(
                matches!(next, Next::Approve(Approval { files: true, .. })),
                "{name} {mode:?}: {next:?}"
            );
        }
        let next = call(
            &mut app,
            &Env {
                mode: PermissionMode::Plan,
                window: true,
            },
            &tc,
        );
        assert!(
            matches!(&next, Next::Reply(ToolReply::Done(r)) if !r.is_error),
            "{name} Plan: {next:?}"
        );
        // A JSON list of files is refused before the user is asked.
        let mut listed_args = tc.arguments.clone();
        listed_args.insert("path".to_owned(), json!(["a.osbackup", "b.osbackup"]));
        let next = call(
            &mut app,
            &Env {
                mode: PermissionMode::Auto,
                window: true,
            },
            &ToolCall {
                arguments: listed_args,
                ..tc.clone()
            },
        );
        assert!(
            matches!(&next, Next::Reply(ToolReply::Done(r)) if r.is_error),
            "{name} list: {next:?}"
        );
    }
    assert!(!dir.join("backup.create.osbackup").exists());
    assert!(!dir.join("ws").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The committed synthetic STEP assembly: five placed parts of three shapes.
fn spline_assembly() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../e2e/samples/spline-assembly.step")
}

/// The committed synthetic STEP plate: one part.
fn plate_step() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../e2e/samples/plasma-plate.step")
}

const ASSEMBLY_NAMES: [&str; 5] = [
    "SplinePlate",
    "SplinePlate 2",
    "Pillow",
    "Pillow 2",
    "InchBlock",
];

#[test]
fn import_as_one_and_parts() {
    let file = spline_assembly();
    let mut app = AppAutomation::new(AppState::demo());
    let objects = app.state.station.objects().len();
    let history = app.state.journal.undo_len();

    // as=parts, the default: five parts in one undo step.
    let out = run(&mut app, &format!("import path=\"{}\"", file.display()));
    // The triangles every part draws (how many depends on the tessellation).
    let triangles: usize = ASSEMBLY_NAMES
        .iter()
        .map(|n| {
            let id = app.state.object_by_name(n).unwrap();
            let mesh = app.state.station.object(id).unwrap().mesh.unwrap();
            app.state.station.mesh(mesh).unwrap().triangle_count()
        })
        .sum();
    assert!(
        out.message.starts_with(&format!(
            "imported spline-assembly: 5 parts (3 shapes), {triangles} triangles, 16 exact circles"
        )),
        "{}",
        out.message
    );
    assert!(out.rows.is_empty(), "no notes: {:?}", out.rows);
    assert_eq!(app.state.station.objects().len(), objects + 5);
    assert_eq!(app.state.journal.undo_len(), history + 1);
    for name in ASSEMBLY_NAMES {
        assert!(app.state.object_by_name(name).is_ok(), "{name}");
    }
    let listed = run(&mut app, "list what=parts").rows;
    assert!(
        ASSEMBLY_NAMES
            .iter()
            .all(|n| listed.iter().any(|r| r.contains(n))),
        "{listed:?}"
    );
    run(&mut app, "undo");
    assert_eq!(app.state.station.objects().len(), objects);

    // as=one: one part named after the file, every circle, the merge said.
    let out = run(
        &mut app,
        &format!("import path=\"{}\" as=ONE", file.display()),
    );
    assert!(
        out.message.starts_with(&format!(
            "imported spline-assembly ({triangles} triangles, 16 exact circles)"
        )),
        "{}",
        out.message
    );
    assert_eq!(
        out.rows,
        ["note: 5 parts merged with their assembly placements"]
    );
    assert_eq!(app.state.station.objects().len(), objects + 1);
    let one = app.state.object_by_name("spline-assembly").unwrap();
    let mesh = app.state.station.object(one).unwrap().mesh.unwrap();
    assert_eq!(app.state.station.circles(mesh).len(), 16);
    for name in ASSEMBLY_NAMES {
        assert!(app.state.object_by_name(name).is_err(), "{name}");
    }

    // A file of one part is one part either way.
    for how in ["parts", "one"] {
        let out = run(
            &mut app,
            &format!("import path=\"{}\" as={how}", plate_step().display()),
        );
        assert!(
            out.message.starts_with("imported plasma-plate ("),
            "{how}: {}",
            out.message
        );
        assert!(out.rows.is_empty(), "{how}: {:?}", out.rows);
    }
}

#[test]
fn import_check_reports_without_editing() {
    let mut app = AppAutomation::new(AppState::demo());
    let generation = app.state.journal.generation();
    let objects = app.state.station.objects().len();
    // Meshes are stored from id 0 up: the count is the first id not held.
    let mesh_count = |app: &AppAutomation| {
        (0..)
            .map_while(|i| app.state.station.mesh(station_model::scene::MeshId(i)))
            .count()
    };
    let meshes = mesh_count(&app);

    let out = run(
        &mut app,
        &format!("import.check path=\"{}\"", spline_assembly().display()),
    );
    assert!(
        out.message
            .starts_with("spline-assembly.step: 5 parts (3 shapes), 22 faces read, 0 skipped"),
        "{}",
        out.message
    );
    assert_eq!(out.rows[0], "faces read: 22");
    assert_eq!(out.rows[1], "faces skipped: 0");
    let parts: Vec<&String> = out.rows.iter().filter(|r| r.starts_with("part ")).collect();
    // Positions and turns rounded for reading (two and three decimals).
    let flat = "r [0.000, 0.000, 0.000] deg (about X, Y, Z)";
    let turned = "r [0.000, 0.000, 90.000] deg (about X, Y, Z)";
    assert_eq!(
        parts,
        [
            &format!("part SplinePlate (in Cell fixture): at [1000.00, 0.00, 0.00] mm, {flat}"),
            &format!(
                "part SplinePlate 2 (in Cell fixture): at [1000.00, 500.00, 0.00] mm, {turned}"
            ),
            &format!(
                "part Pillow (in Cell fixture > Pillow pair): at [0.00, 1000.00, 0.00] mm, {flat}"
            ),
            &format!(
                "part Pillow 2 (in Cell fixture > Pillow pair): at [300.00, 1000.00, 0.00] mm, \
                 {turned}"
            ),
            &format!("part InchBlock (in Cell fixture): at [-400.00, 0.00, 0.00] mm, {flat}"),
        ]
    );
    // Nothing changed: no undo step, no object, no mesh.
    assert_eq!(app.state.journal.generation(), generation);
    assert_eq!(app.state.station.objects().len(), objects);
    assert_eq!(mesh_count(&app), meshes);

    // A single part, and a file that is not there.
    let out = run(
        &mut app,
        &format!("import.check path=\"{}\"", plate_step().display()),
    );
    assert!(
        out.message
            .starts_with("plasma-plate.step: one part, 10 faces read, 0 skipped"),
        "{}",
        out.message
    );
    assert!(!out.rows.iter().any(|r| r.starts_with("part ")));
    let e = fails(&mut app, "import.check path=nowhere/missing.step");
    assert!(
        e.contains("missing.step") && e.contains("cannot read the file"),
        "{e}"
    );
    assert_eq!(app.state.journal.generation(), generation);
}

#[test]
fn import_check_groups_skipped_faces_by_reason() {
    // The sample plate with its planes (top, bottom, four sides) renamed to
    // a surface kind the reader leaves out, saying why; the hole walls are
    // still read.
    let dir = scratch("import-check-skips");
    let plate = std::fs::read_to_string(plate_step()).unwrap();
    let odd = plate.replace("PLANE('',", "OFFSET_SURFACE('',");
    let file = dir.join("odd.step");
    std::fs::write(&file, odd).unwrap();
    let mut app = AppAutomation::new(AppState::demo());
    let out = run(
        &mut app,
        &format!("import.check path=\"{}\"", file.display()),
    );
    let skipped: usize = out.rows[1]
        .strip_prefix("faces skipped: ")
        .unwrap()
        .parse()
        .unwrap();
    assert!(skipped >= 2, "{:?}", out.rows);
    // One row per reason, with its count: the counts add up.
    let counted: usize = out
        .rows
        .iter()
        .filter_map(|r| r.strip_prefix("  "))
        .map(|r| r.split(" x ").next().unwrap().parse::<usize>().unwrap())
        .sum();
    assert_eq!(counted, skipped, "{:?}", out.rows);
    assert!(
        out.rows
            .iter()
            .any(|r| r.starts_with("  ") && r.contains("OFFSET_SURFACE")),
        "{:?}",
        out.rows
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn import_refuses_unknown_as_value() {
    let mut app = AppAutomation::new(AppState::demo());
    let objects = app.state.station.objects().len();
    let generation = app.state.journal.generation();
    let e = fails(
        &mut app,
        &format!("import path=\"{}\" as=many", spline_assembly().display()),
    );
    assert!(e.contains("as=many is not one of parts, one"), "{e}");
    // The value is checked before anything is read or added.
    let e = fails(&mut app, "import path=nowhere/missing.step as=many");
    assert!(e.contains("as=many"), "{e}");
    assert_eq!(app.state.station.objects().len(), objects);
    assert_eq!(app.state.journal.generation(), generation);
    // help shows the choice.
    let help = run(&mut app, "help name=import").rows.join("\n");
    assert!(help.contains("parts|one"), "{help}");
}

#[test]
fn import_parts_survive_save_and_reload() {
    let dir = scratch("import-parts-save");
    // A station with an imported assembly, and one with a single part.
    let mut app = AppAutomation::new(AppState::demo());
    run(
        &mut app,
        &format!("import path=\"{}\"", spline_assembly().display()),
    );
    let assembly_file = dir.join("assembly.ostation");
    run(
        &mut app,
        &format!("save path=\"{}\"", assembly_file.display()),
    );
    let mut single = AppAutomation::new(AppState::demo());
    run(
        &mut single,
        &format!("import path=\"{}\"", plate_step().display()),
    );
    let single_file = dir.join("single.ostation");
    run(
        &mut single,
        &format!("save path=\"{}\"", single_file.display()),
    );

    // The format version written is the same (the writer picks it by what
    // the station holds): parts with poses sharing a mesh were already
    // station content.
    let json = |p: &std::path::Path| -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    };
    let (saved, other) = (json(&assembly_file), json(&single_file));
    assert!(saved["version"].is_number(), "{}", saved["version"]);
    assert_eq!(saved["version"], other["version"]);
    // The plates' mesh is written once: the demo's table and plate, then
    // plate, pillow and block shapes.
    assert_eq!(saved["meshes"].as_array().unwrap().len(), 5);

    // Opened again: five parts, poses as saved, the plates on one mesh.
    let mut fresh = AppAutomation::default();
    run(
        &mut fresh,
        &format!("open path=\"{}\"", assembly_file.display()),
    );
    for name in ASSEMBLY_NAMES {
        let was = app.state.object_by_name(name).unwrap();
        let now = fresh.state.object_by_name(name).unwrap();
        let (a, b) = (
            app.state.station.world_pose(was).unwrap(),
            fresh.state.station.world_pose(now).unwrap(),
        );
        assert!((a.translation - b.translation).length() < 1e-9, "{name}");
        assert!(a.rotation.angle_between(b.rotation) < 1e-12, "{name}");
    }
    let mesh = |n: &str| {
        let id = fresh.state.object_by_name(n).unwrap();
        fresh.state.station.object(id).unwrap().mesh.unwrap()
    };
    assert_eq!(mesh("SplinePlate"), mesh("SplinePlate 2"));
    assert_eq!(mesh("Pillow"), mesh("Pillow 2"));
    assert_eq!(fresh.state.station.circles(mesh("SplinePlate 2")).len(), 8);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn import_parts_with_a_backup_open() {
    // One window for every source: with a backup open the same command
    // adds the same five parts to the station around it, as one undo step.
    let dir = scratch("import-parts-backup");
    write_sample_backup(&dir.join("Cell")).unwrap();
    let mut app = AppAutomation::default();
    run(
        &mut app,
        &format!("open path=\"{}\"", dir.join("Cell").display()),
    );
    assert!(app.state.cell.is_some());
    let objects = app.state.station.objects().len();
    let out = run(
        &mut app,
        &format!("import path=\"{}\"", spline_assembly().display()),
    );
    assert!(
        out.message.contains("5 parts (3 shapes)"),
        "{}",
        out.message
    );
    assert_eq!(app.state.station.objects().len(), objects + 5);
    assert_eq!(app.state.selection.objects.len(), 5);
    // The selection is acted on as a whole: hide all five at once.
    run(&mut app, "display.set objects=@sel visible=false");
    for name in ASSEMBLY_NAMES {
        let id = app.state.object_by_name(name).unwrap();
        assert!(
            !app.state.station.object(id).unwrap().display.visible,
            "{name}"
        );
    }
    run(&mut app, "undo");
    run(&mut app, "undo");
    assert_eq!(app.state.station.objects().len(), objects);
    assert!(app.state.cell.is_some(), "the backup stays open");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn import_single_placed_part_is_named_after_the_file() {
    // A file whose one part ("Block", in inches) is placed away from its own
    // origin: the block's point (1, 0, 0) inch put at (500, 0, 0) mm. It is
    // one part like any single part: named after the file in the station,
    // the sentence and the undo step, standing at its placement.
    let dir = scratch("import-single-placed");
    let file = dir.join("bracket_v2.step");
    std::fs::write(
        &file,
        station_model::step::sample::assembly_step(
            station_model::step::sample::AssemblyLayout::MixedUnits,
        ),
    )
    .unwrap();
    let mut app = AppAutomation::new(AppState::demo());
    let objects = app.state.station.objects().len();
    let out = run(&mut app, &format!("import path=\"{}\"", file.display()));
    assert!(
        out.message.starts_with("imported bracket_v2 ("),
        "{}",
        out.message
    );
    assert_eq!(app.state.station.objects().len(), objects + 1);
    assert!(app.state.object_by_name("Block").is_err());
    let id = app.state.object_by_name("bracket_v2").unwrap();
    let pose = app.state.station.world_pose(id).unwrap();
    // 500 mm less the inch the block's point lies from its origin.
    let at = DVec3::new(500.0 - 25.4, 0.0, 0.0);
    assert!(
        (pose.translation - at).length() < 1e-9,
        "{:?}",
        pose.translation
    );
    assert!(
        pose.rotation.angle_between(glam::DQuat::IDENTITY) < 1e-12,
        "{:?}",
        pose.rotation
    );
    assert_eq!(app.state.journal.undo_label(), Some("Import bracket_v2"));
    run(&mut app, "undo");
    assert_eq!(app.state.station.objects().len(), objects);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn importing_an_assembly_twice_keeps_every_part_name_unique() {
    // The second import goes on counting after the first's names, so every
    // command that names a part finds exactly one.
    let mut app = AppAutomation::new(AppState::demo());
    let line = format!("import path=\"{}\"", spline_assembly().display());
    run(&mut app, &line);
    let first: Vec<_> = ASSEMBLY_NAMES
        .iter()
        .map(|n| app.state.object_by_name(n).unwrap())
        .collect();
    run(&mut app, &line);
    assert_eq!(
        app.state.journal.undo_label(),
        Some("Import spline-assembly (5 parts)")
    );
    let again = [
        "SplinePlate 3",
        "SplinePlate 4",
        "Pillow 3",
        "Pillow 4",
        "InchBlock 2",
    ];
    // The new parts are the selection.
    let mut selected = app.state.selection.objects.clone();
    selected.sort_unstable();
    let mut named: Vec<_> = again
        .iter()
        .map(|n| app.state.object_by_name(n).unwrap())
        .collect();
    named.sort_unstable();
    assert_eq!(selected, named);
    // The first import's parts keep their names and are found alone.
    for (name, id) in ASSEMBLY_NAMES.iter().zip(&first) {
        assert_eq!(app.state.object_by_name(name), Ok(*id), "{name}");
    }
    // A name the user moves by is not ambiguous.
    let id = app.state.object_by_name("SplinePlate 3").unwrap();
    let z = app.state.station.world_pose(id).unwrap().translation.z;
    run(&mut app, "move objects=\"SplinePlate 3\" d=0,0,10");
    let moved = app.state.station.world_pose(id).unwrap().translation.z;
    assert!((moved - z - 10.0).abs() < 1e-9, "{z} -> {moved}");
    // A part already called like a CAD product: the product takes a number.
    run(&mut app, "undo");
    run(&mut app, "undo");
    run(&mut app, "undo");
    let plate = app.state.object_by_name("SplinePlate").err();
    assert_eq!(plate, Some(0), "every import taken back");
    run(&mut app, "rename name=Plate to=Pillow");
    run(&mut app, &line);
    assert!(app.state.object_by_name("Pillow").is_ok());
    assert!(app.state.object_by_name("Pillow 2").is_ok());
    assert!(app.state.object_by_name("Pillow 3").is_ok());
}

/// SC-M8-20 (e2e/scenarios/SC-M8-20-developer-section-managed-python.md),
/// the engine's part (M8-4a1): `dev.enable`, `ext.python` and `ext.mode`
/// with settings in memory and folders of the test's own (no Python, no
/// uv anywhere). Install is refused while the switch is off and asks for
/// `yes=true` while it is on; no test here downloads anything.
#[test]
fn sc_m8_20_developer_switch_and_python_commands() {
    use openstation_app::ext::{ExtPaths, Sandbox};
    use openstation_app::settings::{PermissionMode, Settings};
    let dir = scratch("developer");
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = Settings::in_memory();
    let go = |app: &mut AppAutomation, s: &mut Settings, line: &str| {
        let mut ctx = Ctx {
            app,
            settings: Some(s),
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
    };
    // Settings in memory without folders of their own: refused, nothing
    // of the user's read.
    let e = go(&mut app, &mut s, "ext.python").unwrap_err();
    assert!(e.message.contains("in memory"), "{}", e.message);
    s.set_ext_sandbox(Some(Sandbox {
        paths: ExtPaths::temp(&dir),
        env: std::collections::BTreeMap::new(),
    }));
    // GIVEN the switch off: the status names what is missing and the pins.
    let o = go(&mut app, &mut s, "ext.python action=status").unwrap();
    assert!(
        o.rows.iter().any(|r| r == "Python: none found"),
        "{:?}",
        o.rows
    );
    assert!(
        o.rows.iter().any(|r| r == "uv: not installed"),
        "{:?}",
        o.rows
    );
    assert!(
        o.rows
            .iter()
            .any(|r| r.starts_with("pinned: uv 0.14.0, Python 3.14, ruff 0.17.8")),
        "{:?}",
        o.rows
    );
    // Install is refused before anything else while the switch is off.
    let e = go(&mut app, &mut s, "ext.python action=install yes=true").unwrap_err();
    assert_eq!(e.message, api::DEV_OFF);
    // WHEN switched on, THEN the setting and the network guard's flag
    // follow, and the answer says nothing is downloaded yet.
    let o = go(&mut app, &mut s, "dev.enable").unwrap();
    assert!(o.message.contains("nothing is downloaded"), "{}", o.message);
    assert!(s.dev_enabled() && s.net_policy().extensions);
    // Install without yes=true says what it would download, and where.
    let e = go(&mut app, &mut s, "ext.python action=install").unwrap_err();
    assert!(e.message.contains("uv 0.14.0 from GitHub"), "{}", e.message);
    assert!(e.message.contains("add yes=true"), "{}", e.message);
    assert!(
        e.message
            .contains(&dir.join("python").display().to_string()),
        "{}",
        e.message
    );
    // Update with nothing installed, a wrong action: refused.
    let e = go(&mut app, &mut s, "ext.python action=update yes=true").unwrap_err();
    assert!(e.message.starts_with("nothing to update"), "{}", e.message);
    let e = go(&mut app, &mut s, "ext.python action=fetch").unwrap_err();
    assert!(
        e.message.contains("status, install, update, use"),
        "{}",
        e.message
    );
    // Nothing was downloaded or started for Python setup.
    assert!(!dir.join("python").join("uv.exe").exists());
    assert!(!dir.join("python").join("uv").exists());
    assert!(
        !netguard::attempts()
            .iter()
            .any(|a| a.purpose == netguard::Purpose::PythonSetup),
        "{}",
        netguard::report_json()
    );
    // Another Python: a missing file is refused; a file is used.
    let missing = dir.join("no-python.exe");
    let e = go(
        &mut app,
        &mut s,
        &format!("ext.python action=use path=\"{}\"", missing.display()),
    )
    .unwrap_err();
    assert!(e.message.contains("is not a file"), "{}", e.message);
    let python = dir.join("python.exe");
    std::fs::write(&python, b"").unwrap();
    go(
        &mut app,
        &mut s,
        &format!("ext.python action=use path=\"{}\"", python.display()),
    )
    .unwrap();
    assert_eq!(s.python_path(), Some(python.as_path()));
    let o = go(&mut app, &mut s, "ext.python").unwrap();
    assert!(
        o.message.starts_with("Python for extensions is ready"),
        "{}",
        o.message
    );
    assert!(o.rows[0].contains("chosen in Preferences"), "{:?}", o.rows);
    let o = go(&mut app, &mut s, "dev.enable on=true").unwrap();
    assert!(o.message.contains("extensions may run"), "{}", o.message);
    let o = go(&mut app, &mut s, "ext.python action=use").unwrap();
    assert!(o.message.contains("OpenStation's own"), "{}", o.message);
    assert!(s.python_path().is_none());
    // The mode of extension runs.
    go(&mut app, &mut s, "ext.mode mode=auto").unwrap();
    assert_eq!(s.ext_mode(), PermissionMode::Auto);
    assert!(go(&mut app, &mut s, "ext.mode mode=later").is_err());
    assert_eq!(s.ext_mode(), PermissionMode::Auto);
    // WHEN switched off, THEN the flag goes and Install is refused again.
    let o = go(&mut app, &mut s, "dev.enable on=false").unwrap();
    assert!(o.message.contains("is off"), "{}", o.message);
    assert!(!s.dev_enabled() && !s.net_policy().extensions);
    let e = go(&mut app, &mut s, "ext.python action=install yes=true").unwrap_err();
    assert_eq!(e.message, api::DEV_OFF);
    // The commands are no AI client's to call.
    for name in ["dev_enable", "ext_python", "ext_mode"] {
        assert!(openstation_app::agent::spec_of(name).is_none(), "{name}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The real install into a temporary folder (M8-4a1): uv downloaded and
/// its hash checked, Python and ruff installed by it, Python run once,
/// then `uv sync --script` twice on a script with one library (online,
/// then offline), both timed, and the environment's layout listed. It
/// downloads uv, CPython, ruff and a library, so it runs only with
/// OPENSTATION_TEST_NETWORK=1 (ordinary runs stay offline).
#[test]
#[allow(clippy::print_stderr)]
fn managed_runtime_installs_into_a_temp_folder() {
    use openstation_app::ext::runtime::{Interpreter, Runner, Runtime, SystemRunner, uv_command};
    use openstation_app::ext::{Env, ExtPaths, source};
    use openstation_app::jobs::Progress;
    use std::sync::Arc;
    if std::env::var("OPENSTATION_TEST_NETWORK").as_deref() != Ok("1") {
        return;
    }
    let dir = scratch("managed-runtime");
    let paths = ExtPaths::temp(&dir);
    // Only what the lookups need from this process's environment: never
    // its OPENSTATION_PYTHON.
    let mut vars = std::collections::BTreeMap::new();
    if let Ok(root) = std::env::var("SystemRoot") {
        vars.insert("SystemRoot".to_owned(), root);
    }
    let env = Env::Map(vars);
    let rt = Runtime::new(paths.clone(), env.clone(), Arc::new(SystemRunner));
    netguard::allow(|p| p.extensions = true);
    let permit = netguard::permit(netguard::Purpose::PythonSetup).unwrap();
    let p = Progress::new();
    let http = ai_core::http::system();
    let done = rt.install(http.as_ref(), &p).unwrap();
    eprintln!("install: {done:?}");
    let python = rt.base_python(None).unwrap();
    assert!(matches!(python, Interpreter::Managed(_)), "{python:?}");
    assert!(python.path().starts_with(&paths.runtime), "{python:?}");
    let mut run = std::process::Command::new(python.path());
    run.args(["-c", "print(1)"]);
    let out = SystemRunner.run(run, netguard::Purpose::Spawn, &p).unwrap();
    assert_eq!(out.stdout.trim(), "1", "{out:?}");
    // A script with one library: built online, then again offline.
    let script = dir.join("one_lib.py");
    std::fs::write(
        &script,
        "# /// script\n# dependencies = [\"packaging\"]\n# ///\nimport packaging\n",
    )
    .unwrap();
    for (online, purpose) in [
        (true, netguard::Purpose::PythonSetup),
        (false, netguard::Purpose::Spawn),
    ] {
        let mut sync = uv_command(&paths, &rt.uv(), online, true, &env);
        sync.arg("sync")
            .arg("--script")
            .arg(&script)
            .arg("--python")
            .arg(python.path());
        let t = std::time::Instant::now();
        let out = SystemRunner.run(sync, purpose, &p).unwrap();
        eprintln!(
            "uv sync --script (online {online}): {:.2} s, exit {:?}",
            t.elapsed().as_secs_f64(),
            out.code
        );
        assert_eq!(out.code, Some(0), "{out:?}");
    }
    drop(permit);
    let ext = source::read_file(&script).unwrap();
    let site = rt.env_for(&ext, &python, false, &p).unwrap();
    let env_dir = site.env_dir.unwrap();
    for e in std::fs::read_dir(&env_dir).unwrap().flatten() {
        eprintln!("env: {}", e.path().display());
        if e.path().is_dir() {
            for f in std::fs::read_dir(e.path()).unwrap().flatten() {
                eprintln!("env:   {}", f.path().display());
            }
        }
    }
    // The layout env_for assumes: the standard venv one, and the folder
    // `uv python find --script` points into.
    let env_python = if cfg!(windows) {
        env_dir.join("Scripts").join("python.exe")
    } else {
        env_dir.join("bin").join("python")
    };
    assert!(env_python.is_file(), "{}", env_python.display());
    let mut find = uv_command(&paths, &rt.uv(), false, true, &env);
    find.arg("python").arg("find").arg("--script").arg(&script);
    let out = SystemRunner
        .run(find, netguard::Purpose::Spawn, &p)
        .unwrap();
    assert_eq!(out.code, Some(0), "{out:?}");
    let found = std::path::PathBuf::from(out.stdout.trim().lines().last().unwrap().trim());
    eprintln!("uv python find --script: {}", found.display());
    assert!(found.starts_with(&env_dir), "{found:?} not in {env_dir:?}");
    assert_eq!(found, env_python, "the interpreter env_for assumes");
    let _ = std::fs::remove_dir_all(&dir);
}
