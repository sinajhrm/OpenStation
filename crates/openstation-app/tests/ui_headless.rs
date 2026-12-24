//! The window driven without a window ([`openstation_app::ui::testkit`]):
//! real frames, real egui pointer events through the real menus, no GPU
//! and nothing of the user's touched. The window-test level of
//! `docs/testing.md`, before screenshots.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use openstation_app::i18n::{EditText as E, Text, fill, te, tr};
use openstation_app::render::SceneFrame;
use openstation_app::ui::Startup;
use openstation_app::ui::testkit::Headless;
use station_model::scene::{DisplayMode, ObjectKind};
use std::path::PathBuf;

/// A fresh, empty scratch directory unique to this test.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("openstation-ui-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The index of a part's mesh in the station.
fn mesh_of(h: &Headless, name: &str) -> usize {
    let s = &h.app.automation.state;
    let id = s.object_by_name(name).unwrap();
    s.station.object(id).unwrap().mesh.unwrap().0
}

fn items_of(frame: &SceneFrame, mesh: usize) -> Vec<DisplayMode> {
    frame
        .items
        .iter()
        .filter(|i| i.mesh == mesh)
        .map(|i| i.mode)
        .collect()
}

fn visible(h: &Headless, name: &str) -> bool {
    let s = &h.app.automation.state;
    let id = s.object_by_name(name).unwrap();
    s.station.object(id).unwrap().display.visible
}

#[test]
fn the_window_runs_frames_headless() {
    let mut h = Headless::new(Startup::default());
    h.frames(10);
    // The window laid itself out: the menu bar, and the 3D view saying it
    // has no renderer (no GPU here); the status bar greets.
    assert_eq!(h.status(), tr(Text::StatusReady));
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == te(E::MenuFile)), "{texts:?}");
    assert!(
        texts.iter().any(|t| t == tr(Text::RendererMissing)),
        "{texts:?}"
    );
    // Nothing of the user's: Open recent is in memory.
    assert_eq!(h.app.automation.recent.store(), None);
    // The demo station is loaded and nothing is on the undo list.
    assert!(h.app.automation.state.object_by_name("Plate").is_ok());
    assert_eq!(h.app.automation.state.journal.undo_len(), 0);
}

/// REL-b4: File > About OpenStation, opened with the pointer, shows the one
/// version line `--version`, the diagnostics bundle and crash reports show
/// (`diag::version_line`), not a version of its own.
#[test]
fn the_about_window_shows_the_version_line() {
    let line = openstation_app::diag::version_line();
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    assert!(!h.texts().contains(&line), "shown before About opened");
    assert!(h.click_text(te(E::MenuFile)), "{:#?}", h.texts());
    assert!(h.click_text(te(E::MenuAbout)), "{:#?}", h.texts());
    h.frames(2);
    let texts = h.texts();
    assert!(texts.contains(&line), "{line:?} not in {texts:#?}");
}

/// The perf orbit in the window (M2-b1): `perf.orbit` typed as in the
/// Command line turns the 3D view by a scripted drag through the real input
/// path, counts the frames of each stage after the skipped ones, and puts
/// everything back. The harness has no wgpu surface, so the run records
/// the present mode as not controllable and never passes.
#[test]
fn orbit_step_turns_the_camera_and_counts_frames() {
    use openstation_app::perf::{FLOOR, SKIP_FRAMES};
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    let yaw_before = h.app.automation.state.camera.yaw();
    // WHEN a short orbit in one mode runs (0.5 s at the harness's 60 frames
    // a second: 30 frames per stage).
    h.run("perf.orbit seconds=0.5 modes=wireframe").unwrap();
    let mut frames = 0;
    let mut yaw_during = yaw_before;
    let mut wireframe_seen = false;
    while h.app.automation.perf.last_orbit.is_none() && frames < 400 {
        h.frames(1);
        frames += 1;
        let state = &h.app.automation.state;
        if state.camera.yaw() != yaw_before {
            yaw_during = state.camera.yaw();
        }
        wireframe_seen |= state.station.global_mode == Some(DisplayMode::Wireframe);
    }
    let orbit = h
        .app
        .automation
        .perf
        .last_orbit
        .clone()
        .expect("the orbit ended");
    // THEN the drag turned the camera, and the mode was drawn through
    // display.global.
    assert!(
        (yaw_during - yaw_before).abs() > 1e-3,
        "the camera never turned"
    );
    assert!(wireframe_seen);
    // Each stage counted 30 intervals after the skipped frames: the floor
    // (10 skipped + 30 counted + its release), then wireframe.
    let floor = orbit.floor.as_ref().unwrap();
    assert_eq!((floor.mode.as_str(), floor.frames), (FLOOR, 30));
    assert_eq!(orbit.modes.len(), 1);
    assert_eq!(
        (orbit.modes[0].mode.as_str(), orbit.modes[0].frames),
        ("wireframe", 30)
    );
    assert!(frames >= 2 * (1 + SKIP_FRAMES + 30), "{frames}");
    // No wgpu surface here: the present mode was not controllable, so the
    // run does not pass, and the status bar and Command line say so.
    assert_eq!(orbit.context.present_mode, None);
    assert!(orbit.failures()[0].starts_with("present mode not controllable"));
    assert!(
        h.status()
            .starts_with("Perf orbit done: FAIL - present mode not controllable"),
        "{}",
        h.status()
    );
    // Everything is back: each part's own mode, the Select tool kept.
    assert_eq!(h.app.automation.state.station.global_mode, None);
    // The orbit let go of the pointer: a few frames later it is no longer
    // scripted.
    h.frames(3);
    assert!(h.pointer_in_view().is_none());
    let report = h.run("perf.report").unwrap();
    assert!(
        report.rows.iter().any(|r| r.contains("wireframe")),
        "{:?}",
        report.rows
    );
}

/// Every import is timed (M2-b1, phases of the reader since M2-b3): the
/// window's own import records the reader's read, parse, weld and convert
/// phases and its add phase, and without a renderer it settles as not drawn.
#[test]
fn an_import_in_the_window_is_timed_for_perf_report() {
    let dir = scratch("perf-import");
    let file = dir.join("small_torus.glb");
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    // GIVEN a small generated torus (n = 24: 1152 triangles, 576 vertices).
    let model = openstation_app::api::Call::new("perf.model")
        .with("file", file.display().to_string())
        .with("triangles", "1000");
    h.call(&model).unwrap();
    // WHEN it is opened in the window as File > Import does.
    h.call(&openstation_app::api::Call::new("open").with("path", file.display().to_string()))
        .unwrap();
    assert!(visible(&h, "small_torus"));
    // THEN the next frame settles the load: the reader's phases and the add
    // timed, no draw phase and no total without a renderer.
    h.frames(1);
    let load = h.app.automation.perf.last_import.clone().expect("timed");
    assert_eq!(load.what, "small_torus.glb");
    assert_eq!((load.triangles, load.vertices), (1152, 576));
    let phases: Vec<&str> = load.phases.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(phases, ["read", "parse", "weld", "convert", "add"]);
    // An indexed file is not welded; it is read, parsed and converted.
    let took = |name: &str| load.phases.iter().find(|(n, _)| n == name).map(|p| p.1);
    assert_eq!(took("weld"), Some(0.0));
    for name in ["read", "parse", "convert"] {
        assert!(took(name).is_some_and(|s| s > 0.0), "{name}: {load:?}");
    }
    assert_eq!(load.total_s, None);
    let report = h.run("perf.report").unwrap();
    let row = report
        .rows
        .iter()
        .find(|r| r.starts_with("last import: small_torus.glb: not drawn (no renderer) (read "))
        .unwrap_or_else(|| panic!("{:?}", report.rows));
    assert!(row.contains(", add "), "{row}");
    assert!(row.ends_with("; 1152 triangles, 576 vertices"), "{row}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every station opened in the window is timed (M2-b6): the archive's
/// read, parse, meshes, build and cell phases and the window's swap; without
/// a renderer it settles as not drawn (no upload phase, no total).
#[test]
fn a_station_opened_in_the_window_is_timed_for_perf_report() {
    let dir = scratch("perf-station");
    let file = dir.join("timed.ostation");
    let demo = openstation_app::state::AppState::demo();
    std::fs::write(&file, openstation_app::archive::save_text(&demo).unwrap()).unwrap();
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    assert!(h.app.automation.perf.last_station_load.is_none());
    // WHEN it is opened in the window as File > Open does.
    h.call(&openstation_app::api::Call::new("open").with("path", file.display().to_string()))
        .unwrap();
    assert_eq!(
        h.app.automation.state.station_path.as_deref(),
        Some(file.as_path())
    );
    // THEN the next frame settles it.
    h.frames(1);
    let load = h
        .app
        .automation
        .perf
        .last_station_load
        .clone()
        .expect("timed");
    assert_eq!(load.what, "timed.ostation");
    let phases: Vec<&str> = load.phases.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(phases, ["read", "parse", "meshes", "build", "cell", "swap"]);
    let took = |name: &str| load.phases.iter().find(|(n, _)| n == name).map(|p| p.1);
    // No linked backup: no cell phase.
    assert_eq!(took("cell"), Some(0.0));
    for name in ["read", "parse", "meshes", "build"] {
        assert!(took(name).is_some_and(|s| s > 0.0), "{name}: {load:?}");
    }
    assert_eq!(load.total_s, None);
    // The station's meshes, each once, the robot's links among them.
    let station = &h.app.automation.state.station;
    let meshes: std::collections::BTreeSet<_> =
        station.objects().iter().filter_map(|o| o.mesh).collect();
    let triangles: usize = meshes
        .iter()
        .map(|&m| station.mesh(m).unwrap().triangle_count())
        .sum();
    assert_eq!(load.triangles, triangles);
    assert!(meshes.len() > 2, "{meshes:?}");
    // The import slot is untouched.
    assert!(h.app.automation.perf.last_import.is_none());
    let report = h.run("perf.report").unwrap();
    assert!(
        report.rows.iter().any(|r| r
            .starts_with("last station load: timed.ostation: not drawn (no renderer) (read ")
            && r.contains(", swap ")),
        "{:?}",
        report.rows
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M2-22 in the window, with the demo station and with a backup open:
/// a STEP assembly opened as File > Import opens a part file lands as five
/// parts, all selected and focused together, the status bar says so, and
/// the import is timed with every part's triangles; typed in the Command
/// line, `import` does the same.
#[test]
fn a_step_assembly_imported_in_the_window_is_five_selected_parts() {
    const NAMES: [&str; 5] = [
        "SplinePlate",
        "SplinePlate 2",
        "Pillow",
        "Pillow 2",
        "InchBlock",
    ];
    let file =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../e2e/samples/spline-assembly.step");
    let dir = scratch("assembly-window");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let mut h = Headless::new(Startup::default());
        h.frames(3);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            h.frames(2);
            assert!(h.app.automation.state.cell.is_some());
        }
        let what = if with_backup { "backup" } else { "station" };
        for typed in [false, true] {
            let line = if typed {
                format!("import path=\"{}\"", file.display())
            } else {
                format!("open path=\"{}\"", file.display())
            };
            h.run(&line).unwrap();
            h.frames(1);
            let s = &h.app.automation.state;
            let ids: Vec<_> = NAMES
                .iter()
                .map(|n| {
                    s.object_by_name(n)
                        .unwrap_or_else(|_| panic!("{what}: {n}"))
                })
                .collect();
            assert_eq!(s.selection.objects, ids, "{what}");
            assert!(h.multi_focused(), "{what}: the five parts have the focus");
            let (mut triangles, mut vertices) = (0, 0);
            for &id in &ids {
                let m = s
                    .station
                    .mesh(s.station.object(id).unwrap().mesh.unwrap())
                    .unwrap();
                triangles += m.triangle_count();
                vertices += m.positions().len();
            }
            if typed {
                assert!(
                    h.status()
                        .starts_with("imported spline-assembly: 5 parts (3 shapes)"),
                    "{what}: {}",
                    h.status()
                );
            } else {
                let want = fill(
                    tr(Text::StatusImportedAssembly),
                    &["spline-assembly", "5", "3", &triangles.to_string(), "16"],
                );
                assert_eq!(h.status(), want, "{what}");
                let load = h.app.automation.perf.last_import.clone().expect("timed");
                assert_eq!((load.triangles, load.vertices), (triangles, vertices));
            }
            // The plates' one mesh is drawn twice, once per plate.
            let plate = mesh_of(&h, "SplinePlate");
            assert_eq!(mesh_of(&h, "SplinePlate 2"), plate);
            assert_eq!(items_of(&h.scene_frame(), plate).len(), 2, "{what}");
            // One undo takes all five away again.
            h.run("undo").unwrap();
            h.frames(1);
            for n in NAMES {
                assert!(
                    h.app.automation.state.object_by_name(n).is_err(),
                    "{what}: {n}"
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn display_mode_change_reaches_the_frame() {
    let mut h = Headless::new(Startup::default());
    h.frames(3);
    let plate = mesh_of(&h, "Plate");
    let before = h.scene_frame();
    assert_eq!(items_of(&before, plate), [DisplayMode::Shaded]);

    // WHEN the plate is set to Bounding box as a window control sets it.
    h.run("display.set objects=Plate mode=bounding_box")
        .unwrap();
    h.frames(1);
    let boxed = h.scene_frame();
    // THEN the very next frame draws no mesh for it, but its box: the 12
    // edges of an axis-aligned box, two line vertices each.
    assert!(items_of(&boxed, plate).is_empty(), "{:?}", boxed.items);
    assert_eq!(boxed.lines.len(), before.lines.len() + 12 * 2);
    assert_eq!(boxed.items.len(), before.items.len() - 1);

    // WHEN every part is drawn as points.
    h.run("display.global mode=points").unwrap();
    h.frames(1);
    let points = h.scene_frame();
    // THEN every mesh is drawn as points, the plate too (the global mode
    // wins over its own), and its box is gone.
    assert!(!points.items.is_empty());
    assert!(
        points.items.iter().all(|i| i.mode == DisplayMode::Points),
        "{:?}",
        points.items.iter().map(|i| i.mode).collect::<Vec<_>>()
    );
    assert_eq!(items_of(&points, plate), [DisplayMode::Points]);
    assert_eq!(points.lines.len(), before.lines.len());

    // AND back to each part's own mode: the plate's box again.
    h.run("display.global mode=own").unwrap();
    let own = h.scene_frame();
    assert!(items_of(&own, plate).is_empty());
    assert_eq!(own.lines.len(), boxed.lines.len());
}

#[test]
fn sc_m2_15_right_click_hide_and_hover_in_the_window() {
    // GIVEN the demo station with the plate selected, parts only
    // selectable (what `--demo-menu hide` sets up), and the robot turned
    // out of the way (A4).
    let mut h = Headless::new(Startup {
        demo_menu: Some("hide".to_owned()),
        ..Startup::default()
    });
    h.run("robot.joints deg=-90,0,0,0,0,0").unwrap();
    let steps = h.app.automation.state.journal.undo_len();
    assert!(visible(&h, "Plate"));

    // WHEN the pointer right-clicks the plate and clicks Hide in its menu.
    assert!(h.run_demo("hide", 600), "the hide script did not finish");

    // THEN the plate is hidden, in one undo step, and the status bar names it.
    assert!(!visible(&h, "Plate"));
    assert!(visible(&h, "Table"));
    assert_eq!(h.app.automation.state.journal.undo_len(), steps + 1);
    assert_eq!(h.status(), fill(te(E::CtxHidden), &["Plate"]));

    // GIVEN a fresh window, the robot turned out of the way.
    let mut h = Headless::new(Startup::default());
    h.run("robot.joints deg=-90,0,0,0,0,0").unwrap();
    // WHEN the pointer rests over the first part that is not selected.
    assert!(h.run_demo("hover", 600), "the hover script did not finish");
    // THEN what the window highlights is what a pick at that pixel hits,
    // and it is a part or a fixture (A6: the table or the plate on it).
    let (pixel, size) = h.pointer_in_view().unwrap();
    let state = &h.app.automation.state;
    let hit = state
        .hit_at(pixel, size)
        .expect("something under the pointer");
    let object = state.station.object(hit.object).unwrap();
    assert!(
        matches!(object.kind, ObjectKind::Part | ObjectKind::Fixture),
        "{:?}",
        object.kind
    );
    assert_eq!(h.hovered_name(), Some(object.name.as_str()));
}

#[test]
fn sc_m2_16_open_recent_in_the_file_menu_and_through_the_window() {
    let dir = scratch("sc-m2-16-window");
    // GIVEN two saved stations A and B.
    let a = dir.join("station_a.ostation");
    let b = dir.join("station_b.ostation");
    let mut state = openstation_app::state::AppState::demo();
    openstation_app::archive::save_file(&state, &a).unwrap();
    state.station.global_mode = Some(DisplayMode::Wireframe);
    openstation_app::archive::save_file(&state, &b).unwrap();
    let mut h = Headless::new(Startup::default());
    h.frames(2);

    // WHEN both are opened as the window opens them, then File > Open
    // recent is opened with the pointer.
    h.run(&format!("open path=\"{}\"", a.display())).unwrap();
    h.run(&format!("open path=\"{}\"", b.display())).unwrap();
    assert!(
        h.run_demo("recent", 600),
        "the recent script did not finish"
    );

    // THEN the menu lists B, then A, numbered as recent.list numbers them.
    let texts = h.texts();
    assert!(
        texts.iter().any(|t| t == "1  station_b.ostation"),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "2  station_a.ostation"),
        "{texts:?}"
    );
    let listed = h.run("recent.list").unwrap();
    assert_eq!(listed.rows.len(), 2, "{:?}", listed.rows);
    assert!(listed.rows[0].starts_with("1  ") && listed.rows[0].ends_with("station_b.ostation"));

    // WHEN the second is opened from the list: the window opens A its own
    // way (the window's sentence, not the engine's "opened …").
    let out = h.run("recent.open n=2").unwrap();
    let loaded = tr(Text::StatusStationLoaded).replacen("{}", &a.display().to_string(), 1);
    assert_eq!(out.message, loaded);
    assert_eq!(h.status(), loaded);
    assert_eq!(
        h.app.automation.state.station_path.as_deref(),
        Some(a.as_path())
    );
    assert_eq!(h.app.automation.state.station.global_mode, None);

    // WHEN B's file is gone and the list's second entry (now B) is opened:
    // refused, named, and taken off the list; A stays open.
    std::fs::remove_file(&b).unwrap();
    let err = h.run("recent.open n=2").unwrap_err();
    assert!(
        err.message.contains("station_b.ostation"),
        "{}",
        err.message
    );
    assert_eq!(h.status(), err.message);
    assert_eq!(h.app.automation.recent.paths().len(), 1);
    assert_eq!(
        h.app.automation.state.station_path.as_deref(),
        Some(a.as_path())
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M2-19 in the window: the Controller tab's Virtual controller card
/// edits a station's target RobotWare by typing into its field, shows what
/// is verified for the version in force, and shows an opened backup's
/// RobotWare (from the backup's index) without a field. The engine half is
/// `tests/e2e_scenarios.rs::sc_m2_19_the_target_robotware_is_changed_saved_and_reloaded`.
#[test]
fn sc_m2_19_the_controller_card_edits_the_station_robotware() {
    use openstation_app::i18n::{WorkText as W, tw};
    use rapid_core::target::Target;
    let notes = |v: &str| Target::parse(v).unwrap().notes();

    // GIVEN the demo station (RobotWare 6.10.01) and the Controller tab.
    let mut h = Headless::new(Startup::default());
    h.set_size(eframe::egui::vec2(1280.0, 1600.0));
    h.show_controller_tab();
    h.frames(3);
    // THEN the card shows the version in its field and what is verified
    // for it, one line per area.
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "6.10.01"), "{texts:#?}");
    for line in notes("6.10.01") {
        assert!(texts.contains(&line), "{line:?} not in {texts:#?}");
    }
    let steps = h.app.automation.state.journal.undo_len();

    // WHEN a text that is no version is typed and Enter pressed.
    assert!(h.type_into(Headless::robotware_field(), "nine"));
    // THEN it is refused under the field, naming the text (and, as every
    // status sentence, in the status bar and the event log); nothing
    // changes.
    let refusal = fill(tw(W::BadRobotWare), &["nine"]);
    let shown = |h: &Headless| h.texts().iter().filter(|t| **t == refusal).count();
    assert_eq!(shown(&h), 3, "{:#?}", h.texts());
    assert_eq!(h.status(), refusal);
    assert_eq!(h.app.automation.state.program.robotware, "6.10.01");
    assert_eq!(h.app.automation.state.journal.undo_len(), steps);

    // WHEN RobotWare 7.1 is typed over it and Enter pressed.
    assert!(h.type_into(Headless::robotware_field(), "7.1"));
    // THEN the station's program is for 7.1, in one undo step; the refusal
    // is gone from under the field and the status bar (the event log keeps
    // it) and the card lists what is (not) verified for 7.1 instead.
    assert_eq!(h.app.automation.state.program.robotware, "7.1");
    assert_eq!(h.app.automation.state.journal.undo_len(), steps + 1);
    assert!(
        h.status().starts_with("target RobotWare 7.1"),
        "{}",
        h.status()
    );
    assert_eq!(shown(&h), 1, "{:#?}", h.texts());
    let texts = h.texts();
    for line in notes("7.1") {
        assert!(texts.contains(&line), "{line:?} not in {texts:#?}");
    }
    assert!(!texts.contains(&notes("6.10.01")[0]), "{texts:#?}");

    // WHEN that is undone: the field follows the station back.
    h.run("undo").unwrap();
    h.frames(2);
    assert_eq!(h.app.automation.state.program.robotware, "6.10.01");
    assert!(h.texts().iter().any(|t| t == "6.10.01"));

    // WHEN the same release is typed spelled another way (6.10.1).
    let steps = h.app.automation.state.journal.undo_len();
    assert!(h.type_into(Headless::robotware_field(), "6.10.1"));
    // THEN it is no change: nothing recorded, the answer says so, and the
    // field shows the station's spelling again (not the typed one, which
    // would leave Apply on for a version already set).
    assert_eq!(h.app.automation.state.program.robotware, "6.10.01");
    assert_eq!(h.app.automation.state.journal.undo_len(), steps);
    assert_eq!(h.status(), "target RobotWare is already 6.10.01");
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "6.10.01"), "{texts:#?}");
    assert!(!texts.iter().any(|t| t == "6.10.1"), "{texts:#?}");

    // GIVEN the synthetic backup opened in the same window.
    let dir = scratch("sc-m2-19-window");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    h.run(&format!("open path=\"{}\"", backup.display()))
        .unwrap();
    h.show_controller_tab();
    h.frames(3);
    // THEN the same card shows the backup's RobotWare as its index names it,
    // says where it comes from, lists what is verified for it, and has no
    // field to type into; the command is refused with the same sentence.
    let rw = h
        .app
        .automation
        .state
        .cell
        .as_ref()
        .unwrap()
        .robotware
        .clone()
        .unwrap();
    let texts = h.texts();
    assert!(texts.contains(&rw), "{rw} not in {texts:#?}");
    assert!(
        texts.iter().any(|t| t == tw(W::VcRobotWareBackup)),
        "{texts:#?}"
    );
    for line in notes(&rw) {
        assert!(texts.contains(&line), "{line:?} not in {texts:#?}");
    }
    assert!(!h.type_into(Headless::robotware_field(), "6.16.03"));
    let err = h.run("station.robotware version=6.16.03").unwrap_err();
    assert_eq!(err.message, tw(W::RobotWareFromBackup));
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M2-19, the RAPID tab: a Check made for one RobotWare is not shown
/// once the station's target RobotWare changes, so the tab never says it
/// builds clean for a version it was not checked against.
#[test]
fn sc_m2_19_a_rapid_check_for_another_robotware_is_not_shown() {
    let clean_line = |v: &str| tr(Text::ProgramChecksClean).replacen("{}", v, 1);
    let says_clean = |h: &Headless| {
        let prefix = tr(Text::ProgramChecksClean).replacen("{}.", "", 1);
        h.texts().iter().any(|t| t.starts_with(&prefix))
    };

    // GIVEN the demo station's program written as RAPID, on the RAPID tab.
    let mut h = Headless::new(Startup::default());
    h.set_size(eframe::egui::vec2(1280.0, 1600.0));
    h.app.automation.state.sync_to_rapid().unwrap();
    h.show_rapid_tab();
    h.frames(3);
    assert!(!says_clean(&h), "{:#?}", h.texts());
    // WHEN Check is clicked.
    assert!(
        h.click_text(tr(Text::ProgramCheck)),
        "one Check button: {:#?}",
        h.texts()
    );
    // THEN the tab says it builds clean for RobotWare 6.10.01.
    assert!(
        h.texts().contains(&clean_line("6.10.01")),
        "{:#?}",
        h.texts()
    );

    // WHEN the station's target RobotWare is changed to 6.16.03.
    h.run("station.robotware version=6.16.03").unwrap();
    h.frames(2);
    // THEN the check made for 6.10.01 is gone: no "builds clean" line, for
    // either version, until Check runs again.
    assert!(!says_clean(&h), "{:#?}", h.texts());
    // AND a new Check says it builds clean for 6.16.03.
    assert!(h.click_text(tr(Text::ProgramCheck)));
    assert!(
        h.texts().contains(&clean_line("6.16.03")),
        "{:#?}",
        h.texts()
    );
}

/// The RAPID tab's row "Runs the RAPID code as written" chooses what a
/// station runs, through the engine (`program.runs`, one undo step); the
/// window's Simulate then runs the code as written. With a backup open the
/// same row is there, on and disabled: a backup always runs its code.
#[test]
fn the_rapid_tab_chooses_what_a_station_runs() {
    use openstation_app::i18n::{WorkText as W, tw};
    use openstation_app::program::RunsFrom;
    use openstation_app::ui::testkit::CheckState;
    let row = tw(W::RunsCodeRow);
    // GIVEN the demo station's code, written and given a line the paths
    // cannot hold, on the RAPID tab.
    let mut h = Headless::new(Startup::default());
    h.set_size(eframe::egui::vec2(1280.0, 1600.0));
    h.app.automation.state.sync_to_rapid().unwrap();
    if let Some(code) = h.app.automation.state.rapid.as_mut() {
        code.text = code
            .text
            .replacen("PROC main()\n", "PROC main()\n        Set doCode;\n", 1);
    }
    h.show_rapid_tab();
    h.frames(3);
    assert_eq!(h.app.automation.state.program.runs, RunsFrom::Paths);
    let clickable = |ticked| CheckState {
        ticked,
        enabled: true,
    };
    assert_eq!(h.checkbox(row), Some(clickable(false)));
    // WHEN the row is clicked.
    assert!(h.click_text(row), "one row: {:#?}", h.texts());
    // THEN the station runs its code, by the engine's command, and the row
    // shows it.
    assert_eq!(h.app.automation.state.program.runs, RunsFrom::Code);
    assert_eq!(h.checkbox(row), Some(clickable(true)));
    assert!(
        h.console_commands()
            .iter()
            .any(|c| c == "program.runs from=code"),
        "{:?}",
        h.console_commands()
    );
    // AND the window's Simulate runs the code as written.
    h.run("simulate").unwrap();
    assert!(h.settle());
    let sim = h.app.automation.last_sim.as_ref().unwrap();
    assert!(
        sim.report.io_trace.iter().any(|e| e.name == "doCode"),
        "{:?}",
        sim.report.io_trace
    );
    // AND one undo takes the choice back.
    h.run("undo").unwrap();
    assert_eq!(h.app.automation.state.program.runs, RunsFrom::Paths);

    // GIVEN a backup open: the same row, on and disabled.
    let dir = scratch("runs-code-row");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    h.run(&format!("open path=\"{}\"", backup.display()))
        .unwrap();
    h.frames(2);
    h.show_backup_text_tab();
    h.frames(2);
    assert!(h.texts().iter().any(|t| t == row), "{:#?}", h.texts());
    let greyed = CheckState {
        ticked: true,
        enabled: false,
    };
    assert_eq!(h.checkbox(row), Some(greyed));
    let commands = h.console_commands().len();
    // WHEN it is clicked, THEN nothing is run and it stays as it was.
    h.click_text(row);
    assert_eq!(h.console_commands().len(), commands);
    assert_eq!(h.checkbox(row), Some(greyed));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The program of SC-M3-13, shared with the engine scenario.
#[path = "common/singular_moves.rs"]
#[allow(dead_code)]
mod singular_moves;

/// What the Closest approaches section draws for a run: its title, the
/// shoulder and elbow rows, the header of the moves near a singularity and
/// one row per such move (each row as the section writes it, Go time
/// included).
fn closest_texts(
    stats: &openstation_app::imported::PathStats,
    closest: &[virtual_controller::exec::MoveClosest],
) -> Vec<String> {
    use openstation_app::i18n::{CellText as C, tc};
    let go = |text: String, t: f64| format!("{text}   t = {t:.1} s");
    let (mm, t) = stats.shoulder.unwrap();
    let (elbow, t_elbow) = stats.elbow.unwrap();
    let limits = fill(tc(C::NearLimits), &["2", "50", "2"]);
    let mut out = vec![
        tc(C::Insights).to_owned(),
        go(fill(tc(C::ShoulderLine), &[&format!("{mm:.0}")]), t),
        go(
            fill(tc(C::ElbowLine), &[&format!("{:.1}", elbow.to_degrees())]),
            t_elbow,
        ),
        fill(tc(C::NearHeader), &["2", "4", limits.as_str()]),
    ];
    let (b, d) = (&closest[1], &closest[3]);
    out.push(go(
        fill(
            tc(C::NearWrist),
            &["MoveL", "pM313B", &format!("{:.2}", b.wrist.0.to_degrees())],
        ),
        b.wrist.1,
    ));
    out.push(go(
        fill(
            tc(C::NearShoulder),
            &["MoveL", "pM313D", &format!("{:.1}", d.shoulder.0)],
        ),
        d.shoulder.1,
    ));
    out
}

/// SC-M3-13 in the window: the station's Run tab and an opened backup's
/// Run tab show the same Closest approaches section (one window for every
/// source), with the shoulder and elbow rows and the moves near a
/// singularity that `motion.singularities` lists.
#[test]
fn sc_m3_13_closest_approaches_in_both_run_tabs() {
    use openstation_app::api::Call;
    use singular_moves::{MOVES, SingularMoves};

    // GIVEN the window, tall enough to lay the Run tab out whole, with the
    // SC-M3-13 program as the station's program.
    let mut h = Headless::new(Startup::default());
    h.set_size(eframe::egui::vec2(1280.0, 4000.0));
    h.frames(2);
    let robot = h.app.automation.state.robot.as_ref().unwrap();
    let model = robot.model.clone();
    let base = h
        .app
        .automation
        .state
        .station
        .world_pose(robot.base)
        .unwrap();
    let text = format!(
        "MODULE M3Singular\n{}    PROC main()\n        Path_M3_13;\n    ENDPROC\n    \
         PROC Path_M3_13()\n{MOVES}    ENDPROC\nENDMODULE\n",
        SingularMoves::new(&model).decls(&model, &base)
    );
    h.call(&Call::new("rapid.write").with("text", &text))
        .unwrap();

    // WHEN it is simulated as the window simulates, and the Run tab shown.
    h.run("simulate").unwrap();
    h.show_run_tab();
    h.frames(3);

    // THEN the Run tab draws the section with the run's numbers.
    let report = h.app.automation.last_sim.as_ref().unwrap().report.clone();
    assert!(report.error.is_none(), "{:?}", report.error);
    let stats = openstation_app::imported::station_path_stats(&model, &report);
    let texts = h.texts();
    for expected in closest_texts(&stats, &report.closest) {
        assert!(texts.contains(&expected), "{expected:?} not in {texts:#?}");
    }

    // GIVEN the synthetic backup opened in the window, with the same
    // program as a routine of its module Seams.
    let dir = scratch("sc-m3-13-window");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    h.run(&format!("open path=\"{}\"", backup.display()))
        .unwrap();
    let cell = h.app.automation.state.cell.as_ref().unwrap();
    let model = cell.robot().clone();
    let base = cell.base;
    let seams = h.run("rapid.read module=Seams").unwrap().rows;
    let end = seams.iter().rposition(|l| l.trim() == "ENDMODULE").unwrap();
    let head = seams
        .iter()
        .position(|l| l.trim_start().starts_with("MODULE Seams"))
        .unwrap();
    let mut text = String::new();
    for line in &seams[..=head] {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(&SingularMoves::new(&model).decls(&model, &base));
    for line in &seams[head + 1..end] {
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(&format!(
        "    PROC Sc_M3_13()\n{MOVES}    ENDPROC\nENDMODULE\n"
    ));
    h.call(
        &Call::new("rapid.write")
            .with("module", "Seams")
            .with("text", &text),
    )
    .unwrap();

    // WHEN the routine runs and the backup's Run tab is shown.
    h.run("simulate entry=Sc_M3_13").unwrap();
    h.show_run_tab();
    h.frames(3);

    // THEN the backup's Run tab draws the same section from its run (the
    // moves as the virtual controller reported them).
    let report = h.app.automation.last_sim.as_ref().unwrap().report.clone();
    let insights = h
        .app
        .automation
        .state
        .cell
        .as_ref()
        .unwrap()
        .insights
        .clone()
        .unwrap();
    assert!(insights.clean);
    let texts = h.texts();
    for expected in closest_texts(&insights.path, &report.closest) {
        assert!(texts.contains(&expected), "{expected:?} not in {texts:#?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_station_that_does_not_load_is_refused_by_the_window_as_headless() {
    use openstation_app::api::{self, Call, Ctx};
    let dir = scratch("open-corrupt");
    // GIVEN a station file that is there but is not a station.
    let bad = dir.join("broken.ostation");
    std::fs::write(&bad, "not a station file\n").unwrap();
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    h.app.automation.recent.add(&bad).unwrap();

    // WHEN the window opens it from Open recent, and by its path.
    let from_recent = h.run("recent.open n=1").unwrap_err();
    // THEN it is refused with the status bar's sentence, naming the file,
    // and the demo station stays open.
    assert_eq!(h.status(), from_recent.message);
    assert!(
        from_recent.message.contains(&bad.display().to_string()),
        "{}",
        from_recent.message
    );
    assert_eq!(h.app.automation.state.station_path, None);
    assert!(h.app.automation.state.object_by_name("Plate").is_ok());
    let by_path = h
        .run(&format!("open path=\"{}\"", bad.display()))
        .unwrap_err();
    assert_eq!(by_path.message, from_recent.message);

    // AND the engine without a window refuses the same call too.
    let mut app =
        openstation_app::hook::AppAutomation::new(openstation_app::state::AppState::demo());
    app.recent.add(&bad).unwrap();
    let mut ctx = Ctx {
        app: &mut app,
        settings: None,
    };
    assert!(api::run(&mut ctx, &Call::parse("recent.open n=1").unwrap()).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The Assistant panel's lines under each answer, with the demo station
/// and with an opened backup: the scripted provider's four turns, each
/// "21.4k in, 18.2k cached, 180 out" by claude-opus-5-5, priced from the
/// dated table.
#[test]
fn sc_m8_02_each_answer_shows_its_cost_in_the_panel_for_every_source() {
    let price = ai_core::usage::PriceTable::default()
        .lookup("claude-opus-5-5")
        .unwrap()
        .price
        .unwrap();
    let cost = price.cost(&ai_core::Usage {
        input: 21_400,
        cache_read: 18_200,
        cache_write: 0,
        output: 180,
    });
    let line = format!("21.4k in, 18.2k cached, 180 out, ${cost:.4}, claude-opus-5-5");
    let dir = scratch("assistant-meta");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        // GIVEN the window, tall enough to lay the chat out whole, with the
        // demo station or the synthetic backup open.
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 6000.0));
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        // WHEN the scripted assistant answers in Auto, to the end.
        h.start_assistant_demo("assistantauto");
        let mut frames = 0;
        h.frames(2);
        while h.assistant_settling() && frames < 2000 {
            h.frames(1);
            frames += 1;
        }
        h.frames(3);
        // THEN every answer has its line under it.
        let texts = h.texts();
        let shown = texts.iter().filter(|t| **t == line).count();
        assert_eq!(
            shown, 4,
            "backup open: {with_backup}; {line:?} not 4 times in {texts:#?}"
        );
        // AND a note is pinned, but an empty one (a tool-only answer's
        // entry has no text) is refused, not added to the chat's pins.
        h.run("ai.pin text=keep").unwrap();
        for empty in ["ai.pin text=\"\"", "ai.pin text=\"   \""] {
            let e = h.run(empty).unwrap_err();
            assert!(e.message.contains("ai.pin needs text="), "{empty}: {e:?}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M8-02 (M8-2a9): the scripted answer of `--demo-menu assistantmd`
/// shows as Markdown under tool rows folded to one line, with the demo
/// station and with the synthetic backup open alike: a click on a tool row
/// shows it whole and folds it again; "Open in Code tab" on the RAPID block
/// hands the block to the Code tab's editor.
#[test]
fn sc_m8_02_markdown_answers_and_folded_tool_rows_for_every_source() {
    use openstation_app::i18n::{WorkText as W, fill, tw};
    let dir = scratch("assistant-markdown");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        // GIVEN the window with either source and the scene's chat answered
        // (wide enough that the docked Assistant lies beside the 3D view, not
        // over it: a click on its rows must reach them).
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1800.0, 6000.0));
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        h.start_assistant_demo("assistantmd");
        let mut frames = 0;
        h.frames(2);
        while h.assistant_settling() && frames < 2000 {
            h.frames(1);
            frames += 1;
        }
        h.frames(3);
        // THEN the answer is Markdown: its heading alone, bold and code in
        // the line, list markers, the RAPID block with its buttons.
        let texts = h.texts();
        assert!(
            texts.iter().any(|t| t == "Path_10 is in reach"),
            "backup open: {with_backup}; {texts:#?}"
        );
        assert!(texts.iter().any(|t| t == "•"));
        assert!(texts.iter().any(|t| t == "1."));
        assert!(texts.iter().any(|t| t.starts_with("MODULE Path10Check\n")));
        assert!(!texts.iter().any(|t| t.contains("## ") || t.contains("```")));
        // AND each tool row is one line until clicked.
        let row = texts
            .iter()
            .find(|t| t.starts_with("+ describe  "))
            .cloned()
            .unwrap_or_else(|| panic!("backup open: {with_backup}; no folded row"));
        assert!(texts.iter().any(|t| t.starts_with("+ reach_check  ")));
        assert!(!texts.iter().any(|t| t == "name=Path_10"));
        // The whole width of a row takes the click: click near the panel's
        // right edge, on the row's line (the start of the line can lie
        // under the 3D view's own area in this window without a window).
        let on_row = |h: &Headless, text: &str| {
            let [c] = h.text_centres(text)[..] else {
                panic!("{text:?} is not drawn once");
            };
            eframe::egui::pos2(1800.0 - 30.0, c.y)
        };
        let at = on_row(&h, &row);
        h.click_at(at);
        h.frames(2);
        let texts = h.texts();
        assert!(texts.iter().any(|t| t == "− describe"), "{texts:#?}");
        assert!(texts.iter().any(|t| t == "name=Path_10"));
        let at = on_row(&h, "− describe");
        h.click_at(at);
        h.frames(2);
        let texts = h.texts();
        assert!(texts.iter().any(|t| t.starts_with("+ describe  ")));
        assert!(!texts.iter().any(|t| t == "name=Path_10"));
        // AND "Open in Code tab" puts the block into the Code tab's editor.
        assert!(
            h.click_text(tw(W::MdOpenCode)),
            "backup open: {with_backup}"
        );
        h.frames(2);
        let loaded = if with_backup {
            fill(tw(W::StatusModuleLoadedBackup), &[tw(W::TabAssistant)])
        } else {
            fill(tw(W::StatusModuleLoaded), &[tw(W::TabAssistant)])
        };
        assert_eq!(h.status(), loaded, "backup open: {with_backup}");
        if !with_backup {
            let rapid = h.run("rapid.read").unwrap();
            let all = format!("{}\n{}", rapid.message, rapid.rows.join("\n"));
            assert!(all.contains("MODULE Path10Check"), "{all}");
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A key typed in the Command line never shows there, with the demo station
/// and with an opened backup alike: the call is shown masked, and a line
/// that holds the key elsewhere (a file name that failed) is scrubbed. The
/// same lines for both (one window for every source).
#[test]
fn a_key_never_shows_in_the_command_line_for_every_source() {
    let planted = "osk-window-mask-4d3c2b1a0f9e-planted";
    let dir = scratch("command-line-mask");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let mut shown = Vec::new();
    for with_backup in [false, true] {
        // GIVEN the window (settings in memory) with the Command line open.
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 2400.0));
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        h.type_line("view.command_line");
        // WHEN the user types a key, then a script whose name holds it.
        h.type_line("ai.provider.add preset=anthropic id=maskwin");
        h.type_line(&format!("ai.key provider=maskwin key={planted}"));
        h.type_line(&format!("run path=\"nowhere/{planted}.oscmd\""));
        h.frames(3);
        // THEN neither the log nor the window shows it.
        let commands: Vec<String> = h
            .console_commands()
            .into_iter()
            .filter(|c| c.starts_with("ai.") || c.starts_with("run"))
            .collect();
        assert_eq!(
            commands,
            [
                "ai.provider.add preset=anthropic id=maskwin",
                "ai.key provider=maskwin key=••••",
                "run path=nowhere/••••.oscmd",
            ],
            "backup open: {with_backup}"
        );
        let texts = h.texts();
        assert!(
            texts.iter().any(|t| t.contains("key=••••")),
            "backup open: {with_backup}: {texts:#?}"
        );
        assert!(
            texts.iter().any(|t| t.contains("nowhere/••••.oscmd:")),
            "the failure is shown, scrubbed: {texts:#?}"
        );
        assert!(
            texts.iter().all(|t| !t.contains(planted)),
            "backup open: {with_backup}: {texts:#?}"
        );
        shown.push(commands);
    }
    assert_eq!(shown[0], shown[1], "the same lines with a backup open");
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M8-02 in the window, with the demo station and with an opened
/// backup: the line under the assistant's input shows today's spending
/// against the day's limit (the chat's provider's own when it has one,
/// else the total) and the chat's cost; Preferences shows the budget of
/// the scope picked and a bar per limit.
#[test]
fn sc_m8_02_budget_footer_and_bars_for_every_source() {
    use openstation_app::i18n::{WorkText as W, tw};
    // What the scripted demo chat costs: four answers of 21.4k in, 18.2k
    // cached and 180 out on claude-opus-5-5, priced from the dated table.
    let one = ai_core::usage::PriceTable::default()
        .lookup("claude-opus-5-5")
        .unwrap()
        .price
        .unwrap()
        .cost(&ai_core::Usage {
            input: 21_400,
            cache_read: 18_200,
            cache_write: 0,
            output: 180,
        });
    let spent = format!("${:.2}", 4.0 * one);
    let dir = scratch("assistant-budget");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        // GIVEN the window with the demo station or the synthetic backup
        // open, and the scripted assistant's chat answered to the end.
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 6000.0));
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        h.start_assistant_demo("assistantauto");
        let mut frames = 0;
        h.frames(2);
        while h.assistant_settling() && frames < 2000 {
            h.frames(1);
            frames += 1;
        }
        // No limit yet: today's spending and the chat's.
        h.frames(2);
        let plain = fill(
            tw(W::AssistFooter),
            &[
                &fill(tw(W::AssistFooterToday), &[&spent]),
                &fill(tw(W::AssistFooterChat), &[&spent]),
            ],
        );
        assert!(
            h.texts().contains(&plain),
            "backup open: {with_backup}; {plain:?} not in {:#?}",
            h.texts()
        );
        // WHEN a total day limit is set, THEN the line measures against it.
        h.run("ai.budget day_usd=5").unwrap();
        h.frames(2);
        let total = fill(
            tw(W::AssistFooter),
            &[
                &fill(tw(W::AssistFooterToday), &[&format!("{spent} of $5.00")]),
                &fill(tw(W::AssistFooterChat), &[&spent]),
            ],
        );
        assert!(
            h.texts().contains(&total),
            "{total:?} not in {:#?}",
            h.texts()
        );
        // WHEN the chat's provider has a day limit of its own, THEN that one
        // is shown, by the provider's id.
        h.run("ai.budget provider=demo day_usd=2 month_tokens=1000000")
            .unwrap();
        h.frames(2);
        let own = fill(
            tw(W::AssistFooter),
            &[
                &fill(
                    tw(W::AssistFooterTodayOf),
                    &["demo", &format!("{spent} of $2.00")],
                ),
                &fill(tw(W::AssistFooterChat), &[&spent]),
            ],
        );
        assert!(h.texts().contains(&own), "{own:?} not in {:#?}", h.texts());
        // AND Preferences shows the provider's limits with a bar each: the
        // day's dollars and the month's tokens.
        h.show_ai_preferences(Some("demo"));
        h.frames(4);
        let texts = h.texts();
        let combo = fill(tw(W::AiPrefBudgetOwn), &["demo"]);
        assert!(texts.contains(&combo), "{combo:?} not in {texts:#?}");
        assert!(
            texts.contains(&format!("{spent} of $2.00")),
            "the day's bar: {texts:#?}"
        );
        assert!(
            texts.iter().any(|t| t.ends_with("of 1000000 tokens")),
            "the month's bar: {texts:#?}"
        );
        // AND for all providers together: the total's one limit.
        h.show_ai_preferences(None);
        h.frames(4);
        let texts = h.texts();
        assert!(
            texts.iter().any(|t| t == tw(W::AiPrefBudgetAll)),
            "{texts:#?}"
        );
        assert!(
            texts.contains(&format!("{spent} of $5.00")),
            "the total's bar: {texts:#?}"
        );
        assert!(!texts.iter().any(|t| t.ends_with("of 1000000 tokens")));
        // AND limits above what the fields drag to stay as set: showing
        // Preferences for either scope changes nothing by itself.
        h.run("ai.budget day_usd=250000").unwrap();
        h.run("ai.budget provider=demo month_tokens=2000000000")
            .unwrap();
        for scope in [None, Some("demo"), None] {
            h.show_ai_preferences(scope);
            h.frames(4);
        }
        let total = h.run("ai.budget").unwrap();
        assert!(
            total
                .rows
                .iter()
                .any(|r| r == "per day: $250000.00, none tokens"),
            "the total's day limit: {:?}",
            total.rows
        );
        let own = h.run("ai.budget provider=demo").unwrap();
        assert!(
            own.rows
                .iter()
                .any(|r| r == "per month: none, 2000000000 tokens"),
            "demo's month limit: {:?}",
            own.rows
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A scripted provider for the window: each request gets the next stream
/// (status 200), and where it went is kept.
struct Scripted {
    answers: std::sync::Mutex<Vec<String>>,
    urls: std::sync::Mutex<Vec<String>>,
}

impl ai_core::http::Transport for Scripted {
    fn send(
        &self,
        req: &ai_core::http::HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        _: &std::sync::atomic::AtomicBool,
    ) -> Result<ai_core::http::HttpHead, ai_core::http::HttpError> {
        self.urls.lock().unwrap().push(req.url.clone());
        let body = self.answers.lock().unwrap().remove(0);
        sink(body.as_bytes());
        Ok(ai_core::http::HttpHead {
            status: 200,
            headers: Vec::new(),
        })
    }
}

/// SC-M8-03 in the window, with the demo station and with an opened
/// backup: after Anthropic declines and its fallback (OpenAI) answers, the
/// Assistant panel's header says the chat answers with the fallback and
/// offers "Back to anthropic", which `ai.fallback reset=true` (the
/// button's command) takes away; Preferences lists the provider's fallback
/// models with the row to add one.
#[test]
fn sc_m8_03_fallback_header_and_preferences_for_every_source() {
    use openstation_app::i18n::{WorkText as W, tw};
    // Streams built from the documented event shapes (Anthropic's refusal
    // reference, OpenAI's Responses streaming events); not captured.
    let declined = [
        r#"{"type":"message_start","message":{"model":"claude-opus-5-5","usage":{"input_tokens":1000,"output_tokens":1}}}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"refusal","stop_details":{"type":"refusal","category":"cyber","explanation":null}},"usage":{"output_tokens":3}}"#,
        r#"{"type":"message_stop"}"#,
    ]
    .iter()
    .map(|d| format!("data: {d}\n\n"))
    .collect::<String>();
    let answered = [
        r#"{"type":"response.created","response":{"id":"resp_1","status":"in_progress","output":[],"usage":null}}"#,
        r#"{"type":"response.output_text.delta","item_id":"msg_1","output_index":0,"content_index":0,"delta":"The table is a fixture."}"#,
        r#"{"type":"response.completed","response":{"id":"resp_1","status":"completed","output":[{"type":"message","id":"msg_1","role":"assistant","status":"completed","content":[{"type":"output_text","text":"The table is a fixture.","annotations":[]}]}],"usage":{"input_tokens":1000,"input_tokens_details":{"cached_tokens":0},"output_tokens":40,"total_tokens":1040}}}"#,
    ]
    .iter()
    .map(|d| format!("data: {d}\n\n"))
    .collect::<String>();
    let sticky = fill(tw(W::AssistStickyLine), &["gpt-6.2-sol (openai)"]);
    let back = fill(tw(W::AssistBackTo), &["anthropic"]);
    let dir = scratch("assistant-fallback");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        // GIVEN the window (tall enough to lay everything out) with a
        // scripted provider, the demo station or the synthetic backup
        // open, and Anthropic set up with OpenAI's gpt-6.2-sol as its
        // fallback, both at local addresses and signing in with nothing.
        let t = std::sync::Arc::new(Scripted {
            answers: std::sync::Mutex::new(vec![declined.clone(), answered.clone()]),
            urls: std::sync::Mutex::new(Vec::new()),
        });
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 6000.0));
        h.use_assistant_transport(t.clone());
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9 auth=none")
            .unwrap();
        h.run("ai.provider.add preset=openai url=http://127.0.0.1:9/v1 auth=none")
            .unwrap();
        h.run("ai.fallback provider=anthropic models=openai:gpt-6.2-sol")
            .unwrap();
        // The assistant is off until the user turns it on (verification
        // runs keep the settings in memory, with the defaults): asking is
        // refused and reaches no provider.
        let off = h.run("ai.ask text=\"Where is the table?\"").unwrap_err();
        assert_eq!(off.message, tw(W::AiOff));
        assert!(t.urls.lock().unwrap().is_empty());
        h.run("ai.enable").unwrap();
        // WHEN the user asks and Anthropic declines.
        h.run("ai.ask text=\"Where is the table?\"").unwrap();
        let mut frames = 0;
        h.frames(2);
        while h.assistant_settling() && frames < 2000 {
            h.frames(1);
            frames += 1;
        }
        h.frames(3);
        // THEN OpenAI answered and the header says the chat stays on it,
        // with the way back.
        let u = t.urls.lock().unwrap().clone();
        assert_eq!(u.len(), 2, "{u:?}");
        assert!(u[0].ends_with("/v1/messages") && u[1].ends_with("/responses"));
        let texts = h.texts();
        assert!(
            texts.contains(&"The table is a fixture.".to_owned()),
            "{texts:#?}"
        );
        assert!(
            texts.contains(&sticky) && texts.contains(&back),
            "backup open: {with_backup}; {sticky:?} / {back:?} not in {texts:#?}"
        );
        // WHEN the user goes back (the button's command), THEN the line
        // goes and a second time says there is nothing to go back from.
        let r = h.run("ai.fallback reset=true").unwrap();
        assert_eq!(
            r.message,
            fill(tw(W::AssistBackDone), &["claude-opus-5-5 (anthropic)"])
        );
        h.frames(2);
        let texts = h.texts();
        assert!(
            !texts.contains(&sticky) && !texts.contains(&back),
            "{texts:#?}"
        );
        assert_eq!(
            h.run("ai.fallback reset=true").unwrap().message,
            fill(tw(W::AssistBackAlready), &["claude-opus-5-5 (anthropic)"])
        );
        // AND Preferences lists Anthropic's fallback model with the row to
        // add another.
        h.show_ai_preferences(None);
        h.frames(4);
        let texts = h.texts();
        for want in [
            tw(W::AiPrefFallbacks),
            "1. gpt-6.2-sol (openai)",
            tw(W::AiPrefFallbackAdd),
        ] {
            assert!(
                texts.iter().any(|t| t == want),
                "backup open: {with_backup}; {want:?} not in {texts:#?}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// "Use the assistant" in the window, with the demo station and with an
/// opened backup: the Assistant panel says the assistant is off and offers
/// to turn it on, asking is refused, `net.report` runs from the Command
/// line, the panel's button runs `ai.enable`, and Preferences' AI section
/// starts with the switch and lists the network activity of the session.
#[test]
fn the_assistant_switch_and_network_activity_for_every_source() {
    use openstation_app::i18n::{WorkText as W, tw};
    let dir = scratch("assistant-switch");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        // GIVEN the window (defaults in memory: the assistant off) with
        // the demo station or the synthetic backup, the Assistant panel
        // shown.
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 6000.0));
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        h.type_line("view.assistant");
        h.frames(3);
        let texts = h.texts();
        for want in [tw(W::AssistOff), tw(W::AssistTurnOn)] {
            assert!(
                texts.iter().any(|t| t == want),
                "backup open: {with_backup}; {want:?} not in {texts:#?}"
            );
        }
        // WHEN the user asks, THEN it is refused with where to switch it on.
        let e = h.run("ai.ask text=hello").unwrap_err();
        assert_eq!(e.message, tw(W::AiOff));
        // `net.report` from the Command line.
        h.type_line("net.report");
        assert!(
            h.console_commands().iter().any(|c| c == "net.report"),
            "{:?}",
            h.console_commands()
        );
        assert!(h.status().contains("in this session"), "{}", h.status());
        // WHEN the user presses the panel's button, THEN the switch is on
        // (through the engine) and the panel goes on to the provider setup.
        assert!(
            h.click_text(tw(W::AssistTurnOn)),
            "backup open: {with_backup}"
        );
        h.frames(3);
        assert!(
            h.console_commands()
                .iter()
                .any(|c| c == "ai.enable on=true"),
            "{:?}",
            h.console_commands()
        );
        let texts = h.texts();
        assert!(
            texts.iter().any(|t| t == tw(W::AssistNoProvider)),
            "backup open: {with_backup}; {texts:#?}"
        );
        // AND Preferences' AI section starts with the switch and lists the
        // network activity.
        h.show_ai_preferences(None);
        h.frames(4);
        let texts = h.texts();
        for want in [tw(W::AiEnable), tw(W::NetActivity)] {
            assert!(
                texts.iter().any(|t| t == want),
                "backup open: {with_backup}; {want:?} not in {texts:#?}"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The model hint of the fallback row whose provider combo box is at
/// `combo` (the text field right of it, on the same line).
fn fallback_model_field(h: &Headless, combo: eframe::egui::Pos2) -> eframe::egui::Pos2 {
    use openstation_app::i18n::{WorkText as W, tw};
    let hints = h.text_centres(tw(W::AiPrefFallbackModel));
    *hints
        .iter()
        .find(|p| (p.y - combo.y).abs() < 6.0 && p.x > combo.x)
        .unwrap_or_else(|| panic!("no model field beside {combo:?} in {hints:?}"))
}

/// SC-M8-03, Preferences by pointer and keyboard, with the demo station and
/// with an opened backup: with two providers set up (neither with a fallback
/// yet, so both draw their add row every frame), the user types a model into
/// Anthropic's row and presses Add fallback, then picks Anthropic in
/// OpenAI's provider combo box (its model comes in) and presses Add
/// fallback there. Each row keeps what was typed or picked, and each press
/// is the `ai.fallback` the settings show.
#[test]
fn sc_m8_03_preferences_add_fallback_rows_by_pointer() {
    use openstation_app::i18n::{WorkText as W, tw};
    let anthropic_model = ai_core::providers::presets()
        .into_iter()
        .find(|p| p.provider.id == "anthropic")
        .unwrap()
        .provider
        .model;
    let dir = scratch("assistant-fallback-rows");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        // GIVEN Preferences at AI providers (tall enough to lay everything
        // out) with Anthropic and OpenAI set up, in that order.
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 6000.0));
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9 auth=none")
            .unwrap();
        h.run("ai.provider.add preset=openai url=http://127.0.0.1:9/v1 auth=none")
            .unwrap();
        h.show_ai_preferences(None);
        h.frames(4);
        let combos = h.text_centres(tw(W::AiPrefFallbackSame));
        assert_eq!(combos.len(), 2, "one add row per provider: {combos:?}");
        // WHEN the user clicks Anthropic's model field and types a model.
        let typed_shown = h.text_centres("claude-sonnet-5-6").len();
        let field = fallback_model_field(&h, combos[0]);
        h.click_at(field);
        h.type_text("claude-sonnet-5-6");
        h.frames(2);
        // THEN it stays typed (OpenAI's row, drawn the same frames, leaves
        // it alone).
        assert_eq!(
            h.text_centres("claude-sonnet-5-6").len(),
            typed_shown + 1,
            "backup open: {with_backup}; {:#?}",
            h.texts()
        );
        // WHEN the user presses Anthropic's Add fallback.
        let adds = h.text_centres(tw(W::AiPrefFallbackAdd));
        assert_eq!(adds.len(), 2, "{adds:?}");
        h.click_at(adds[0]);
        h.frames(2);
        // THEN Anthropic falls back to that model, of its own.
        assert_eq!(
            h.run("ai.fallback provider=anthropic").unwrap().rows,
            ["1. claude-sonnet-5-6 (anthropic)"],
            "backup open: {with_backup}"
        );
        assert!(h.text_centres("1. claude-sonnet-5-6 (anthropic)").len() == 1);
        // WHEN the user opens OpenAI's provider combo box and picks
        // Anthropic (the list opens above the window: its entry comes
        // last), then presses OpenAI's Add fallback.
        let combos = h.text_centres(tw(W::AiPrefFallbackSame));
        assert_eq!(combos.len(), 2, "{combos:?}");
        let model_shown = h.text_centres(&anthropic_model).len();
        h.click_at(combos[1]);
        h.frames(2);
        let entry = *h
            .text_centres("anthropic")
            .last()
            .unwrap_or_else(|| panic!("no anthropic entry in {:#?}", h.texts()));
        h.click_at(entry);
        h.frames(2);
        // THEN Anthropic's own model came into OpenAI's row.
        assert_eq!(
            h.text_centres(&anthropic_model).len(),
            model_shown + 1,
            "backup open: {with_backup}; {:#?}",
            h.texts()
        );
        let adds = h.text_centres(tw(W::AiPrefFallbackAdd));
        assert_eq!(adds.len(), 2, "{adds:?}");
        h.click_at(adds[1]);
        h.frames(2);
        // AND OpenAI falls back to Anthropic's model; Anthropic's list is
        // as it was.
        assert_eq!(
            h.run("ai.fallback provider=openai").unwrap().rows,
            [format!("1. {anthropic_model} (anthropic)")],
            "backup open: {with_backup}"
        );
        assert_eq!(
            h.run("ai.fallback provider=anthropic").unwrap().rows,
            ["1. claude-sonnet-5-6 (anthropic)"]
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M2-18, the window half: `playback.play` run as the window runs it
/// (with the window's settings) lets the frame clock advance the run, the
/// robot following frame by frame; pause holds it; at the end it stops. The
/// same for a station's run and for an opened backup's.
#[test]
fn playback_play_advances_in_the_window() {
    use openstation_app::program::joints_at;

    let dir = scratch("playback-window");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let mut h = Headless::new(Startup::default());
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        // GIVEN a run made as the window makes it: a station's at once, a
        // backup's on a thread the frames collect. (Without the collision
        // check that follows a station run: what it finds would take the
        // status bar this test reads.)
        h.run("simulate collisions=false").unwrap();
        for _ in 0..600 {
            if h.app.automation.last_sim.is_some() {
                break;
            }
            h.frames(1);
        }
        let sim = h.app.automation.last_sim.clone().unwrap();
        let cycle = sim.report.cycle_time_s;
        assert!(cycle > 1.0, "backup {with_backup}: cycle {cycle}");
        // WHEN rewound: frames go by and nothing advances.
        h.run("playback.rewind").unwrap();
        h.frames(5);
        assert_eq!(h.app.automation.playback.t, 0.0);
        assert!(!h.app.automation.playback.playing);

        // WHEN played: each of 30 frames advances it by egui's frame time
        // (1/60 s, which egui keeps as an f32) at rate 1, and the robot has
        // the run's joints of the time shown.
        h.run("playback.play rate=1").unwrap();
        assert!(h.app.automation.playback.playing);
        h.frames(30);
        let t = h.app.automation.playback.t;
        let frame_s = f64::from(1.0_f32 / 60.0);
        assert!(
            (t - 30.0 * frame_s).abs() < 1e-9,
            "backup {with_backup}: t = {t}"
        );
        let want = joints_at(&sim.report.trajectory, t).unwrap();
        let shown = h.app.automation.state.robot.as_ref().unwrap().joints;
        for (s, w) in shown.iter().zip(&want) {
            assert!(
                (s - w).abs() < 1e-12,
                "backup {with_backup}: {shown:?} != {want:?}"
            );
        }
        // The status bar answers as the command did.
        assert!(
            h.status().starts_with("showing the last run at 0.00 s of"),
            "{}",
            h.status()
        );

        // WHEN paused: it holds.
        h.run("playback.pause").unwrap();
        h.frames(10);
        assert_eq!(h.app.automation.playback.t, t);
        // WHEN played fast: it reaches the end and stops there.
        h.run(&format!("playback.play rate={}", cycle * 10.0))
            .unwrap();
        h.frames(10);
        assert_eq!(h.app.automation.playback.t, cycle);
        assert!(!h.app.automation.playback.playing);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M2-18 with an opened backup: the playback commands (Play/Pause,
/// Space, the slider, Rewind, the Go buttons) change nothing, so RAPID
/// typed in the backup's text tab but not applied is still there after
/// them.
#[test]
fn playback_keeps_rapid_typed_but_not_applied() {
    let dir = scratch("playback-keeps-text");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    h.run(&format!("open path=\"{}\"", backup.display()))
        .unwrap();
    // GIVEN a backup's run, collected by the frames.
    h.run("simulate").unwrap();
    for _ in 0..600 {
        if h.app.automation.last_sim.is_some() {
            break;
        }
        h.frames(1);
    }
    let cycle = h
        .app
        .automation
        .last_sim
        .as_ref()
        .unwrap()
        .report
        .cycle_time_s;
    // AND the text tab's module with a line typed into it, not applied.
    h.show_backup_text_tab();
    h.frames(2);
    let module = h.backup_text_buf().clone();
    let cell = h.app.automation.state.cell.as_ref().unwrap();
    assert!(cell.modules.iter().any(|m| m.text == module), "{module}");
    let typed = format!("{module}! typed, not applied\n");
    h.backup_text_buf().clone_from(&typed);
    h.frames(1);

    // WHEN the playback commands run as the window runs them.
    h.show_run_tab();
    h.frames(1);
    for line in [
        "playback.play rate=1".to_owned(),
        "playback.pause".to_owned(),
        format!("playback.seek t={}", cycle / 2.0),
        "playback.rewind".to_owned(),
    ] {
        h.run(&line).unwrap();
        h.frames(1);
    }

    // THEN the text tab still holds what was typed.
    h.show_backup_text_tab();
    h.frames(2);
    assert_eq!(*h.backup_text_buf(), typed);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Mount the default tool (TCP 300 mm out) on the window's robot, as the
/// verification scene `--demo-menu collisions` does: no engine command
/// mounts a tool.
fn mount_default_tool(h: &mut Headless) {
    let openstation_app::state::AppState { robot, station, .. } = &mut h.app.automation.state;
    robot
        .as_mut()
        .unwrap()
        .set_tool(station, Some(openstation_app::robot::ToolDef::default()))
        .unwrap();
}

/// The demo station as it opens (no tool mounted) run in the window: the
/// collision check that follows by itself finds nothing (no stub stands
/// for a tool on a station), so the status bar keeps the run's sentence
/// and the panel shown stays the one that was shown, the Simulation
/// section's Run tab as much as its I/O tab; the card says no collision
/// and shows no stub note.
#[test]
fn the_demo_run_in_the_window_keeps_the_run_sentence_and_the_panel() {
    use openstation_app::i18n::{WorkText as W, tw};
    for io in [false, true] {
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 4000.0));
        h.frames(2);
        assert!(
            h.app
                .automation
                .state
                .robot
                .as_ref()
                .unwrap()
                .tool
                .is_none()
        );
        if io {
            h.show_io_tab();
        } else {
            h.show_run_tab();
        }
        h.frames(1);
        let panel = h.panel_shown();
        // WHEN the program runs, as the window runs it.
        h.run("simulate").unwrap();
        let said = h.status().to_owned();
        assert!(!said.contains("collision"), "io {io}: {said}");
        // THEN its check follows in the background and finds nothing.
        h.frames(1);
        assert!(
            h.task_running(tw(W::CollisionTask)),
            "io {io}: {}",
            h.status()
        );
        assert!(h.settle());
        let run = h.app.automation.last_sim.as_ref().unwrap().run_id();
        let report = h.app.automation.collisions.clone().unwrap();
        assert_eq!(report.run, Some(run));
        assert!(report.events.is_empty(), "io {io}: {:?}", report.events);
        let commands = h.console_commands();
        assert_eq!(
            &commands[commands.len() - 2..],
            ["simulate", "collision.check"],
            "io {io}"
        );
        // AND the status bar keeps the run's sentence, and the panel stays.
        h.frames(2);
        assert_eq!(h.status(), said, "io {io}");
        assert_eq!(h.panel_shown(), panel, "io {io}");
        let texts = h.texts();
        if io {
            assert!(texts.contains(&tw(W::IoTabSignals).to_uppercase()));
        } else {
            // AND the card says no collision, with no stub note.
            assert!(
                texts
                    .iter()
                    .any(|t| t.starts_with("No collision in ") && t.ends_with(" s).")),
                "{texts:#?}"
            );
        }
        assert!(!texts.iter().any(|t| t == tw(W::CollisionStubNote)));
    }
}

/// The collision check in the window: the same card and button in a
/// station's Simulation tab and in an opened backup's Run tab. A click
/// starts it in the background (a task in the status bar, the frames go
/// on), and its report lands in `AppAutomation::collisions` for the run
/// shown, with a row naming both bodies.
#[test]
fn collision_check_runs_in_the_background_for_every_source() {
    use glam::DVec3;
    use openstation_app::i18n::{WorkText as W, tw};

    let dir = scratch("collisions-window");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 4000.0));
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        } else {
            // The station with the default tool (no engine command mounts
            // one): a station's robot without a tool has no tool body.
            mount_default_tool(&mut h);
        }
        // The tool's body: the station's tool, the backup's stub (the
        // backup opens with no tool mounted).
        let tool = if with_backup { "tool0" } else { "tTool" };
        // GIVEN a run, made as the window makes it (without the check
        // that follows a station run by itself: this test is the button's).
        h.run("simulate collisions=false").unwrap();
        for _ in 0..600 {
            if h.app.automation.last_sim.is_some() {
                break;
            }
            h.frames(1);
        }
        let sim = h.app.automation.last_sim.clone().unwrap();
        // AND a 10 mm block 25 mm out of the flange where the run ends:
        // inside the station's tool and on the backup's stub.
        let state = &mut h.app.automation.state;
        let robot = state.robot.as_ref().unwrap();
        let last = sim.report.trajectory.last().unwrap().joints;
        let flange = state
            .station
            .world_pose(robot.base)
            .unwrap()
            .compose(kine::fk::flange_pose(&robot.model, &last));
        let at = flange.transform_point(DVec3::new(0.0, 0.0, 25.0));
        let mesh = state.station.add_mesh(station_model::mesh::Mesh::cuboid(
            glam::Vec3::splat(-5.0),
            glam::Vec3::splat(5.0),
        ));
        state
            .station
            .add_object(
                "Clamp",
                ObjectKind::Obstacle,
                station_model::scene::Pose::from_translation(at),
                Some(mesh),
            )
            .unwrap();

        // WHEN the card's Collisions button is clicked with the pointer.
        h.show_run_tab();
        h.frames(2);
        let buttons = h.text_centres(tw(W::BtnCollisions));
        assert!(!buttons.is_empty(), "backup {with_backup}: no button");
        h.click_at(buttons[0]);

        // THEN it works in the background: a task in the status bar and no
        // report yet on the frame that started it (finished tasks are
        // collected at the start of a later frame).
        assert!(
            h.task_running(tw(W::CollisionTask)),
            "backup {with_backup}: no task, status {}",
            h.status()
        );
        assert!(h.app.automation.collisions.is_none());
        // AND the frames collect it.
        let mut frames = 0;
        while h.app.automation.collisions.is_none() && frames < 1200 {
            h.frames(1);
            frames += 1;
        }
        let report = h.app.automation.collisions.clone().unwrap();
        assert_eq!(report.run, Some(sim.run_id()), "backup {with_backup}");
        assert_eq!(report.samples, sim.report.trajectory.len());
        assert_eq!(report.tool_stub, with_backup);
        assert!(
            report
                .events
                .iter()
                .any(|e| e.a == tool && e.b == "Clamp" && e.contact),
            "backup {with_backup}: {:?}",
            report.events
        );
        assert!(
            h.status().contains("collision(s) in"),
            "backup {with_backup}: {}",
            h.status()
        );
        // AND the card lists the pair by name.
        h.frames(2);
        let texts = h.texts();
        assert!(
            texts.iter().any(|t| t.contains(&format!("{tool} - Clamp"))),
            "backup {with_backup}: {texts:#?}"
        );
        if with_backup {
            assert!(texts.iter().any(|t| t == tw(W::CollisionBackupNote)));
        }
        // The stub's note only where the stub stood for a tool.
        assert_eq!(
            texts.iter().any(|t| t == tw(W::CollisionStubNote)),
            with_backup,
            "backup {with_backup}"
        );
        // AND the button ran the engine's command: the Command line shows
        // it, as every command a window runs.
        assert!(
            h.console_commands().iter().any(|c| c == "collision.check"),
            "backup {with_backup}: {:?}",
            h.console_commands()
        );
        // WHEN the pair is turned off and the check typed in the Command
        // line: the matrix change is made on the window's station (with a
        // backup open too: it is not a change of the backup's RAPID), and
        // the typed check runs in the background as the button's does.
        let undo_before = h.app.automation.state.journal.undo_len();
        h.type_line(&format!("collision.matrix a={tool} b=Clamp on=false"));
        assert_eq!(
            h.app.automation.state.collision.overrides.len(),
            1,
            "backup {with_backup}: {}",
            h.status()
        );
        assert_eq!(h.app.automation.state.journal.undo_len(), undo_before + 1);
        h.type_line_without_waiting("collision.check");
        assert!(
            h.task_running(tw(W::CollisionTask)),
            "backup {with_backup}: typed, no task, status {}",
            h.status()
        );
        assert!(h.settle(), "backup {with_backup}: the check did not end");
        let report = h.app.automation.collisions.clone().unwrap();
        assert!(
            !report.events.iter().any(|e| e.a == tool && e.b == "Clamp"),
            "backup {with_backup}: {:?}",
            report.events
        );
        assert_eq!(
            h.console_commands()
                .iter()
                .filter(|c| *c == "collision.check")
                .count(),
            2
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every collision check in the window is background work, wherever it
/// comes from: a typed check of the pose, a line of the local API and an
/// AI client's tool call. The frames go on while it runs; the client's
/// answer comes when it ends (and the API's commands after it run then).
#[test]
fn collision_checks_from_the_api_and_ai_clients_run_in_the_background() {
    use glam::DVec3;
    use openstation_app::i18n::{WorkText as W, tw};
    use std::sync::mpsc::TryRecvError;

    let mut h = Headless::new(Startup::default());
    h.frames(2);
    // GIVEN a run of the demo station with the default tool (without the
    // check that follows a station run by itself) and a 10 mm block inside
    // the tool's body, 25 mm out of the flange where the run ends.
    mount_default_tool(&mut h);
    h.run("simulate collisions=false").unwrap();
    for _ in 0..600 {
        if h.app.automation.last_sim.is_some() {
            break;
        }
        h.frames(1);
    }
    let sim = h.app.automation.last_sim.clone().unwrap();
    let state = &mut h.app.automation.state;
    let robot = state.robot.as_ref().unwrap();
    let last = sim.report.trajectory.last().unwrap().joints;
    let flange = state
        .station
        .world_pose(robot.base)
        .unwrap()
        .compose(kine::fk::flange_pose(&robot.model, &last));
    let mesh = state.station.add_mesh(station_model::mesh::Mesh::cuboid(
        glam::Vec3::splat(-5.0),
        glam::Vec3::splat(5.0),
    ));
    state
        .station
        .add_object(
            "Clamp",
            ObjectKind::Obstacle,
            station_model::scene::Pose::from_translation(
                flange.transform_point(DVec3::new(0.0, 0.0, 25.0)),
            ),
            Some(mesh),
        )
        .unwrap();
    let found_clamp = |h: &Headless| {
        h.app
            .automation
            .collisions
            .as_ref()
            .is_some_and(|r| r.events.iter().any(|e| e.a == "tTool" && e.b == "Clamp"))
    };

    // WHEN the pose check is typed: a task on the frame it starts.
    h.type_line_without_waiting("collision.check what=pose");
    assert!(h.task_running(tw(W::CollisionTask)), "{}", h.status());
    assert!(h.settle());
    assert!(h.status().contains("at the robot's pose"), "{}", h.status());

    // WHEN a local API client sends a check.
    let rx = h.api_request("collision.check");
    // THEN the check is a task, and the client waits for its answer.
    assert!(h.task_running(tw(W::CollisionTask)), "{}", h.status());
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    assert!(h.settle());
    let json = rx.try_recv().unwrap();
    // AND the answer is the check's, and the window keeps its report.
    assert!(json.contains("\"ok\":true"), "{json}");
    assert!(json.contains("tTool - Clamp"), "{json}");
    assert!(found_clamp(&h), "{:?}", h.app.automation.collisions);
    // AND a check that cannot start answers at once, with the reason.
    let rx = h.api_request("collision.check bodies=Nope; collision.matrix");
    let json = rx.try_recv().unwrap();
    assert!(json.contains("\"ok\":false"), "{json}");
    assert!(json.contains("Nope"), "{json}");
    assert!(!h.task_running(tw(W::CollisionTask)));

    // WHEN an AI client calls the check as a tool.
    h.app.automation.collisions = None;
    let rx = h.tool_call("collision_check", mcp::Map::new());
    // THEN it is a task too, and the reply waits for it.
    assert!(h.task_running(tw(W::CollisionTask)), "{}", h.status());
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    assert!(h.settle());
    let Ok(mcp::ToolReply::Done(result)) = rx.try_recv() else {
        panic!("no reply");
    };
    assert!(!result.is_error, "{result:?}");
    let text = format!("{:?}", result.content);
    assert!(text.contains("tTool - Clamp"), "{text}");
    assert!(found_clamp(&h));

    // WHEN an API line holds a command after the check.
    let rx = h.api_request("collision.check; collision.matrix");
    assert!(h.task_running(tw(W::CollisionTask)), "{}", h.status());
    assert_eq!(rx.try_recv(), Err(TryRecvError::Empty));
    assert!(h.settle());
    // THEN it ran when the check ended, and its answer is the client's.
    let json = rx.try_recv().unwrap();
    assert!(json.contains("\"ok\":true"), "{json}");
    assert!(json.contains("every other pair is checked"), "{json}");
    // AND the Command line shows each check, as every command a window runs.
    assert_eq!(
        h.console_commands(),
        [
            "simulate collisions=false",
            "collision.check what=pose",
            "collision.check",
            "collision.check bodies=Nope",
            "collision.check",
            "collision.check",
            "collision.matrix"
        ]
    );
}

/// SC-M3-02's station, made in the window with engine commands: the IRB
/// 4600 with the default tool, a wall x 0..3000, y 1000..1200, z 0..2500,
/// and a path that turns axis 1 by 35 degrees into it (the robot at the
/// start, its wrist bent 10 degrees so the turn is axis 1's alone).
fn scenario_in_window(h: &mut Headless) {
    h.run("station.new").unwrap();
    let made = h
        .run("shape kind=box size=3000,200,2500 at=0,1000,0")
        .unwrap();
    let name = made.message.strip_prefix("created ").unwrap().to_owned();
    h.run(&format!("rename name=\"{name}\" to=Wall")).unwrap();
    for line in [
        "path.new name=Turn",
        "robot.joints deg=0,0,0,0,10,0",
        "path.teach path=Turn kind=j name=pTurnFrom zone=fine",
        "robot.joints deg=35,0,0,0,10,0",
        "path.teach path=Turn kind=j name=pTurnTo zone=fine",
        "robot.joints deg=0,0,0,0,10,0",
    ] {
        h.run(line).unwrap();
    }
}

/// The colour a frame draws a mesh with (its first item).
fn rgb_of(frame: &SceneFrame, mesh: usize) -> [f32; 3] {
    let c = frame
        .items
        .iter()
        .find(|i| i.mesh == mesh)
        .unwrap_or_else(|| panic!("mesh {mesh} is not drawn"))
        .color;
    [c[0], c[1], c[2]]
}

/// An object's own colour (its display colour).
fn own_rgb(h: &Headless, name: &str) -> [f32; 3] {
    let s = &h.app.automation.state;
    let c = s
        .station
        .object(s.object_by_name(name).unwrap())
        .unwrap()
        .display
        .color
        .0;
    [c[0], c[1], c[2]]
}

/// The colour a body in contact is tinted toward, from how it is drawn:
/// halfway from its own colour, so `2 x drawn - own`.
fn toward(drawn: [f32; 3], own: [f32; 3]) -> [f32; 3] {
    [
        2.0 * drawn[0] - own[0],
        2.0 * drawn[1] - own[1],
        2.0 * drawn[2] - own[2],
    ]
}

/// The check that follows a station run by itself, the contact highlight
/// during playback (the bodies tinted, a label naming both), the event
/// log's lines, and the live highlight while the robot is jogged.
#[test]
fn collision_tint_and_label_show_during_playback() {
    use openstation_app::i18n::{WorkText as W, tw};
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    // GIVEN SC-M3-02's station.
    scenario_in_window(&mut h);
    // WHEN the program runs, as the window runs it.
    h.run("simulate").unwrap();
    // THEN its collision check follows by itself, in the background (from
    // the next frame on).
    h.frames(1);
    assert!(h.task_running(tw(W::CollisionTask)), "{}", h.status());
    assert!(h.settle());
    let sim = h.app.automation.last_sim.clone().unwrap();
    let report = h.app.automation.collisions.clone().unwrap();
    assert_eq!(report.run, Some(sim.run_id()));
    assert_eq!(report.events.len(), 1, "{:?}", report.events);
    let e = report.events[0].clone();
    assert_eq!((e.a.as_str(), e.b.as_str()), ("tTool", "Wall"));
    assert!(e.t_exit.is_none(), "the tool stays in the wall to the end");
    // AND the Command line shows the check after the run, and the status
    // bar what it found.
    let commands = h.console_commands();
    let k = commands.iter().rposition(|c| c == "simulate").unwrap();
    assert_eq!(
        commands.get(k + 1).map(String::as_str),
        Some("collision.check")
    );
    assert!(h.status().contains("collision(s) in"), "{}", h.status());
    // AND the event log has the event, as a warning, and the summary.
    let log = h.event_log();
    assert!(
        log.iter().any(|(t, warn)| *warn
            && t.starts_with("Collision at ")
            && t.ends_with(" s: tTool - Wall")),
        "{log:#?}"
    );
    assert!(
        log.iter()
            .any(|(t, _)| t.starts_with("Collision check of the run: 1 collision in ")),
        "{log:#?}"
    );
    let label = fill(tw(W::CollisionLabel), &["tTool", "Wall"]);
    let tool_mesh = mesh_of(&h, "tTool");
    let wall_mesh = mesh_of(&h, "Wall");
    let link1_mesh = mesh_of(&h, "IRB4600_link1");

    // WHEN playback shows a moment inside the contact.
    let t_in = (e.t_contact.unwrap_or(e.t) + sim.report.cycle_time_s) * 0.5;
    h.run(&format!("playback.seek t={t_in}")).unwrap();
    h.frames(2);
    // THEN the label names both bodies.
    assert!(h.texts().contains(&label), "{:#?}", h.texts());
    // AND the tool and the wall are tinted toward the collision colour
    // (a red), the same for both; a link not in contact keeps its colour.
    let frame = h.scene_frame();
    let (tool_own, wall_own) = (own_rgb(&h, "tTool"), own_rgb(&h, "Wall"));
    let tool_drawn = rgb_of(&frame, tool_mesh);
    assert_ne!(tool_drawn, tool_own);
    let red = toward(tool_drawn, tool_own);
    assert!(red[0] > red[1] && red[0] > red[2], "{red:?}");
    let wall_red = toward(rgb_of(&frame, wall_mesh), wall_own);
    for (a, b) in red.iter().zip(wall_red) {
        assert!((a - b).abs() < 1e-5, "{red:?} vs {wall_red:?}");
    }
    assert_eq!(rgb_of(&frame, link1_mesh), own_rgb(&h, "IRB4600_link1"));

    // WHEN playback shows a moment before the contact: no label, no tint.
    h.run(&format!(
        "playback.seek t={}",
        e.t_contact.unwrap_or(e.t) * 0.5
    ))
    .unwrap();
    h.frames(2);
    assert!(!h.texts().contains(&label));
    assert_eq!(rgb_of(&h.scene_frame(), tool_mesh), own_rgb(&h, "tTool"));

    // WHEN the live highlight is on and the robot is jogged into the wall
    // (playback stays before the contact, so only the live check can
    // tint): the label shows once the background check is in.
    let logged = h.event_log().len();
    h.run("collision.live on=true").unwrap();
    h.run("robot.joints deg=35,0,0,0,10,0").unwrap();
    let mut frames = 0;
    while !h.texts().contains(&label) && frames < 1200 {
        h.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(2));
        frames += 1;
    }
    assert!(h.texts().contains(&label), "live: {:#?}", h.texts());
    assert_ne!(rgb_of(&h.scene_frame(), tool_mesh), own_rgb(&h, "tTool"));
    // AND it writes nothing to the event log but what the commands said.
    assert!(
        h.event_log()[logged..]
            .iter()
            .all(|(t, _)| !t.starts_with("Collision at ")),
        "{:#?}",
        h.event_log()
    );
    // WHEN it is switched off: the label goes.
    h.run("collision.live on=false").unwrap();
    h.frames(2);
    assert!(!h.texts().contains(&label));
}

/// An AI client's `simulate` of a station (the engine's run, so the client
/// gets its result) is checked for collisions in the background, never
/// inside the call on the window's thread; the reply holds the run and its
/// check, and the window keeps both. A station's run of another entry than
/// main is refused before anything runs. `collisions=false` belongs to the
/// run it was given with only.
#[test]
fn engine_station_runs_in_the_window_are_checked_in_the_background() {
    use openstation_app::i18n::{WorkText as W, tw};
    use std::sync::mpsc::TryRecvError;
    let wall_found = |h: &Headless| {
        let sim = h.app.automation.last_sim.as_ref().map(|s| s.run_id());
        h.app.automation.collisions.as_ref().is_some_and(|r| {
            r.run.is_some()
                && r.run == sim
                && r.events.iter().any(|e| e.a == "tTool" && e.b == "Wall")
        })
    };
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    // GIVEN SC-M3-02's station (its path Turn takes the tool into the wall).
    scenario_in_window(&mut h);

    // WHEN a path's run is typed: refused before anything runs, no check.
    let refused = h.run("simulate entry=Turn").unwrap_err();
    assert!(refused.message.contains("unknown entry"), "{refused:?}");
    h.frames(2);
    assert!(h.app.automation.last_sim.is_none());
    assert!(!h.task_running(tw(W::CollisionTask)));

    // WHEN an AI client calls simulate as a tool.
    let rx = h.tool_call("simulate", mcp::Map::new());
    // THEN the call ran no check (the run is there, no report yet), the
    // check is a task, and the reply waits for it.
    assert!(h.app.automation.last_sim.is_some());
    assert!(h.app.automation.collisions.is_none());
    assert!(h.task_running(tw(W::CollisionTask)), "{}", h.status());
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    assert!(h.settle());
    let Ok(mcp::ToolReply::Done(result)) = rx.try_recv() else {
        panic!("no reply");
    };
    assert!(!result.is_error, "{result:?}");
    // AND the reply holds the run and its check, as the engine says them.
    let text = format!("{:?}", result.content);
    assert!(text.contains("ran main: "), "{text}");
    assert!(text.contains("; 1 collision in "), "{text}");
    // AND the window keeps the run and its report (not put aside).
    assert!(wall_found(&h), "{:?}", h.app.automation.collisions);
    // AND the Command line shows the check after the run.
    let commands = h.console_commands();
    assert_eq!(
        &commands[commands.len() - 2..],
        ["simulate", "collision.check"]
    );

    // WHEN the client asks with collisions=false: the reply comes at once,
    // with no check.
    let mut args = mcp::Map::new();
    args.insert("collisions".to_owned(), mcp::Value::Bool(false));
    let rx = h.tool_call("simulate", args);
    assert!(!h.task_running(tw(W::CollisionTask)));
    let Ok(mcp::ToolReply::Done(result)) = rx.try_recv() else {
        panic!("no reply at once");
    };
    assert!(!result.is_error, "{result:?}");
    assert!(h.app.automation.last_sim.is_some());
    assert!(h.app.automation.collisions.is_none());

    // WHEN the window runs without the check, then with it: only the
    // second is checked (the choice goes with its run).
    h.run("simulate collisions=false").unwrap();
    h.frames(2);
    assert!(!h.task_running(tw(W::CollisionTask)));
    assert!(h.app.automation.collisions.is_none());
    h.run("simulate").unwrap();
    h.frames(1);
    assert!(h.task_running(tw(W::CollisionTask)), "{}", h.status());
    assert!(h.settle());
    assert!(wall_found(&h));
}

/// The window's station run with its report, `h`'s last run checked: the
/// report kept belongs to the run shown and finds the wall.
fn wall_found_for_the_run_shown(h: &Headless) -> bool {
    let sim = h.app.automation.last_sim.as_ref().map(|s| s.run_id());
    h.app.automation.collisions.as_ref().is_some_and(|r| {
        r.run.is_some() && r.run == sim && r.events.iter().any(|e| e.a == "tTool" && e.b == "Wall")
    })
}

/// An AI client's station run made while a check runs waits for that check
/// and is then checked itself, as the window's own runs are: the reply
/// comes when its check has ended, holds the check's sentence, and the
/// report kept is its run's (docs/decisions.md, package ENG-3).
#[test]
fn an_ai_clients_run_waits_for_the_running_check_and_is_then_checked() {
    use openstation_app::i18n::{WorkText as W, tw};
    use std::sync::mpsc::TryRecvError;
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    scenario_in_window(&mut h);
    h.run("simulate").unwrap();
    assert!(h.settle());
    // GIVEN a typed check of that run, still running.
    h.type_line_without_waiting("collision.check");
    assert!(h.task_running(tw(W::CollisionTask)), "{}", h.status());
    // WHEN an AI client runs the program.
    let rx = h.tool_call("simulate", mcp::Map::new());
    // THEN no reply yet: its check waits for the one running.
    assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
    assert!(h.settle());
    let Ok(mcp::ToolReply::Done(result)) = rx.try_recv() else {
        panic!("no reply after the checks");
    };
    assert!(!result.is_error, "{result:?}");
    let text = format!("{:?}", result.content);
    assert!(text.contains("ran main: "), "{text}");
    assert!(text.contains("; 1 collision in "), "{text}");
    // AND the report kept is the run's shown.
    assert!(
        wall_found_for_the_run_shown(&h),
        "{:?}",
        h.app.automation.collisions
    );
}

/// A run asked for without the check drops a check still waiting for an
/// earlier run: with a check running, `simulate` then `simulate
/// collisions=false` leave no report for the run shown.
#[test]
fn a_run_without_the_check_drops_the_check_waiting_for_an_earlier_run() {
    use openstation_app::i18n::{WorkText as W, tw};
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    scenario_in_window(&mut h);
    // GIVEN a check of the robot's pose, running.
    h.type_line_without_waiting("collision.check what=pose");
    assert!(h.task_running(tw(W::CollisionTask)), "{}", h.status());
    // WHEN the window runs with its check (it waits), then without.
    h.run("simulate").unwrap();
    h.run("simulate collisions=false").unwrap();
    assert!(h.settle());
    // THEN no report is kept for the run shown.
    let shown = h.app.automation.last_sim.as_ref().map(|s| s.run_id());
    assert!(shown.is_some());
    assert!(
        h.app
            .automation
            .collisions
            .as_ref()
            .is_none_or(|r| r.run != shown),
        "{:?}",
        h.app.automation.collisions
    );
}

/// A run with a speed of its own typed in the window runs at that speed and
/// is checked in the background: the call returns before the check, which
/// starts as a task (the window never checks on its own thread).
#[test]
fn a_typed_run_at_a_speed_of_its_own_is_checked_in_the_background() {
    use openstation_app::i18n::{WorkText as W, tw};
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    scenario_in_window(&mut h);
    let out = h.run("simulate speed=50").unwrap();
    assert!(
        out.message.starts_with("ran main at 50 % speed: "),
        "{}",
        out.message
    );
    // THEN the call ran no check: the run is there, no report yet.
    assert!(h.app.automation.last_sim.is_some());
    assert!(
        h.app.automation.collisions.is_none(),
        "checked inside the call"
    );
    h.frames(1);
    assert!(h.task_running(tw(W::CollisionTask)), "{}", h.status());
    assert!(h.settle());
    assert!(
        wall_found_for_the_run_shown(&h),
        "{:?}",
        h.app.automation.collisions
    );
}

/// A read by an AI client or the local API keeps the station's last run and
/// its report: `simulate`, then `io.trace`, then `io.value` all answer, and
/// the run stays.
#[test]
fn reads_by_ai_clients_and_the_local_api_keep_the_last_run() {
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    h.run("io.signal.add names=doLamp type=do").unwrap();
    // An AI client.
    let rx = h.tool_call("simulate", mcp::Map::new());
    assert!(h.settle());
    let Ok(mcp::ToolReply::Done(ran)) = rx.try_recv() else {
        panic!("no reply to simulate");
    };
    assert!(!ran.is_error, "{ran:?}");
    let run = h.app.automation.last_sim.as_ref().map(|s| s.run_id());
    assert!(run.is_some());
    assert!(h.app.automation.collisions.is_some());
    let mut value = mcp::Map::new();
    value.insert("signal".to_owned(), mcp::Value::from("doLamp"));
    for (tool, args) in [("io_trace", mcp::Map::new()), ("io_value", value)] {
        let rx = h.tool_call(tool, args);
        let Ok(mcp::ToolReply::Done(r)) = rx.try_recv() else {
            panic!("no reply to {tool}");
        };
        assert!(!r.is_error, "{tool}: {r:?}");
        h.frames(1);
    }
    assert_eq!(h.app.automation.last_sim.as_ref().map(|s| s.run_id()), run);
    assert!(h.app.automation.collisions.is_some(), "the report stays");
    // The local API: a run, then two reads.
    let rx = h.api_request("simulate collisions=false");
    assert!(h.settle());
    assert!(rx.try_recv().unwrap().contains("\"ok\":true"));
    let run = h.app.automation.last_sim.as_ref().map(|s| s.run_id());
    assert!(run.is_some());
    for line in ["io.trace", "io.value signal=doLamp"] {
        let json = h.api_request(line).try_recv().unwrap();
        assert!(json.contains("\"ok\":true"), "{line}: {json}");
        h.frames(1);
    }
    assert_eq!(h.app.automation.last_sim.as_ref().map(|s| s.run_id()), run);
}

/// The automatic answer set while a background edit of the backup runs
/// (here through the local API) stays when the edit's copy takes the
/// backup's place.
#[test]
fn the_automatic_answer_set_during_a_background_edit_stays() {
    let dir = scratch("answer-during-edit");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    h.run(&format!("open path=\"{}\"", backup.display()))
        .unwrap();
    h.type_line_without_waiting("path.reverse paths=Seam_1");
    assert!(
        h.task_running("path.reverse paths=Seam_1"),
        "{}",
        h.status()
    );
    let json = h.api_request("io.answer s=2").try_recv().unwrap();
    assert!(json.contains("\"ok\":true"), "{json}");
    assert!(h.settle());
    let cell = h.app.automation.state.cell.as_ref().unwrap();
    assert_eq!(cell.response_s, Some(2.0));
    // AND the edit itself was kept.
    assert!(
        h.console_commands()
            .iter()
            .any(|c| c == "path.reverse paths=Seam_1")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// A station backup command of the local API that fails leaves the
/// Command line's queue alone: a line typed while it ran still runs.
#[test]
fn a_failing_local_api_backup_command_keeps_the_typed_lines() {
    let dir = scratch("api-backup-queue");
    let damaged = dir.join("damaged.osbackup");
    std::fs::write(&damaged, b"not a station backup").unwrap();
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    let rx = h.api_request(&format!("backup.verify path=\"{}\"", damaged.display()));
    // A line typed while it runs waits for it.
    h.type_line_without_waiting("path.new name=Typed_After");
    assert!(
        h.app
            .automation
            .state
            .program
            .path_index("Typed_After")
            .is_none()
    );
    assert!(h.settle());
    let json = rx.try_recv().unwrap();
    assert!(json.contains("\"ok\":false"), "{json}");
    // THEN the typed line ran when the backup command ended.
    assert!(
        h.app
            .automation
            .state
            .program
            .path_index("Typed_After")
            .is_some(),
        "{:?}",
        h.console_commands()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// The verification scene `--demo-menu collisions` (the lead's screenshot)
/// shows a contact: the demo's run with the default tool and a block in
/// its way, checked by itself, playback paused inside the first contact,
/// the tool and the block tinted and the label naming both.
#[test]
fn the_collisions_screenshot_scene_shows_a_contact() {
    use openstation_app::i18n::{WorkText as W, tw};
    let mut h = Headless::new(Startup {
        demo_menu: Some("collisions".to_owned()),
        ..Startup::default()
    });
    assert!(h.settle());
    h.frames(2);
    let report = h.app.automation.collisions.clone().unwrap();
    assert!(!report.events.is_empty());
    assert!(
        report
            .events
            .iter()
            .all(|e| e.a == "tTool" && e.b == "Clamp")
    );
    assert!(!h.app.automation.playback.playing);
    let label = fill(tw(W::CollisionLabel), &["tTool", "Clamp"]);
    assert!(h.texts().contains(&label), "{:#?}", h.texts());
    let frame = h.scene_frame();
    assert_ne!(rgb_of(&frame, mesh_of(&h, "Clamp")), own_rgb(&h, "Clamp"));
    assert_ne!(rgb_of(&frame, mesh_of(&h, "tTool")), own_rgb(&h, "tTool"));
}

/// While a run plays with the live highlight on, each frame that shows new
/// joints asks for a check of that pose in the background, on the one kept
/// scene: the scene is built once, not per frame. Prints a frame's time
/// with the highlight off and on (the whole window's frame without a GPU,
/// in the test build this runs in) for the package's notes; times are not
/// asserted.
#[test]
#[allow(clippy::print_stderr)]
fn live_highlight_during_playback_builds_its_scene_once() {
    use std::time::Instant;
    const FRAMES: u32 = 120;
    let frame_ms = |h: &mut Headless| {
        let start = Instant::now();
        for _ in 0..FRAMES {
            h.frames(1);
        }
        start.elapsed().as_secs_f64() * 1000.0 / f64::from(FRAMES)
    };
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    h.run("simulate collisions=false").unwrap();
    h.run("playback.rewind").unwrap();
    h.run("playback.play rate=1").unwrap();
    let off = frame_ms(&mut h);
    assert_eq!(h.live_scene_builds(), 0);
    h.run("playback.rewind").unwrap();
    h.run("collision.live on=true").unwrap();
    h.run("playback.play rate=1").unwrap();
    let on = frame_ms(&mut h);
    // The robot moved on every frame; the scene was built once.
    assert!(h.app.automation.playback.t > 1.0);
    assert_eq!(h.live_scene_builds(), 1);
    eprintln!(
        "demo playback, a frame: live off {off:.2} ms, live on {on:.2} ms ({FRAMES} frames each)"
    );
}

/// The collision matrix editor: a click on a pair's box runs
/// `collision.matrix` through the engine (one undo step, shown in the
/// Command line), a click on a name turns all of that body's pairs, Reset
/// to defaults puts them back; the same window with a backup open.
#[test]
fn matrix_editor_click_runs_collision_matrix() {
    use kine::collide::BodyKey;
    use openstation_app::i18n::{WorkText as W, tw};
    let dir = scratch("collision-matrix-editor");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let mut h = Headless::new(Startup::default());
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        h.open_collision_matrix();
        h.frames(3);
        // The tool's row: the backup's stub (it opens with no tool
        // mounted); a station's robot without a tool has none, until one is
        // mounted.
        let tool_row = |h: &Headless| h.texts().iter().any(|t| t.contains(". Tool ("));
        if with_backup {
            assert!(h.texts().contains(&"8. Tool (tool0)".to_owned()));
        } else {
            assert!(!tool_row(&h), "{:#?}", h.texts());
            assert!(
                h.collision_matrix_cell(BodyKey::Tool, BodyKey::Link(3))
                    .is_none()
            );
            assert!(
                h.collision_matrix_cell(BodyKey::Link(1), BodyKey::Link(3))
                    .is_some()
            );
            mount_default_tool(&mut h);
            h.frames(2);
            assert!(h.texts().contains(&"8. Tool (tTool)".to_owned()));
        }
        let tool = if with_backup { "tool" } else { "tTool" };
        let undo = h.app.automation.state.journal.undo_len();
        let overrides = |h: &Headless| h.app.automation.state.collision.overrides.clone();
        // WHEN the box of the tool and link 3 is clicked.
        let at = h
            .collision_matrix_cell(BodyKey::Tool, BodyKey::Link(3))
            .unwrap_or_else(|| panic!("backup {with_backup}: no box for the tool and link 3"));
        h.click_at(at);
        // THEN the pair is off, in one undo step, by the engine's command.
        assert_eq!(
            h.console_commands().last().map(String::as_str),
            Some(format!("collision.matrix a={tool} b=IRB4600_link3 on=false").as_str()),
            "backup {with_backup}: {}",
            h.status()
        );
        assert_eq!(h.app.automation.state.journal.undo_len(), undo + 1);
        assert_eq!(overrides(&h), [(BodyKey::Link(3), BodyKey::Tool, false)]);
        // WHEN it is clicked again: on, one more step.
        h.frames(1);
        let at = h
            .collision_matrix_cell(BodyKey::Tool, BodyKey::Link(3))
            .unwrap();
        h.click_at(at);
        assert_eq!(
            h.console_commands().last().map(String::as_str),
            Some(format!("collision.matrix a={tool} b=IRB4600_link3 on=true").as_str())
        );
        assert_eq!(h.app.automation.state.journal.undo_len(), undo + 2);
        assert!(overrides(&h).is_empty());
        // WHEN Link 3's name is clicked: every pair of link 3 the check
        // looks at goes off, in one step.
        h.frames(1);
        assert!(h.click_text("4. Link 3"), "backup {with_backup}");
        assert_eq!(h.app.automation.state.journal.undo_len(), undo + 3);
        let off = overrides(&h);
        assert!(!off.is_empty());
        assert!(
            off.iter()
                .all(|(a, b, on)| !on && (*a == BodyKey::Link(3) || *b == BodyKey::Link(3))),
            "{off:?}"
        );
        assert!(off.contains(&(BodyKey::Link(3), BodyKey::Tool, false)));
        // WHEN Reset to defaults is clicked: every pair back, one step.
        h.frames(1);
        assert!(h.click_text(tw(W::CollMatrixReset)), "backup {with_backup}");
        assert!(overrides(&h).is_empty());
        assert_eq!(h.app.automation.state.journal.undo_len(), undo + 4);
        assert_eq!(
            h.console_commands().last().map(String::as_str),
            Some("collision.matrix reset=true")
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Building a frame hands the renderer the station's own meshes (shared,
/// no vertex copied) and builds no edge list: the renderer builds a mesh's
/// edges the first time it draws them, so a part only ever shaded never
/// pays for them. What is drawn stays the same: the same items.
#[test]
fn a_frame_hands_over_the_stations_meshes_without_copies_or_edges() {
    use glam::DVec3;
    use station_model::scene::{MeshId, Pose};
    use station_model::shapes::ShapeSpec;
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    // GIVEN a new part, drawn with edges (the edge display mode).
    let (id, _) = h
        .app
        .automation
        .state
        .add_shape(
            &ShapeSpec::Cylinder {
                radius: 60.0,
                height: 200.0,
            },
            ObjectKind::Part,
            Pose::from_translation(DVec3::new(800.0, 300.0, 0.0)),
        )
        .unwrap();
    h.run("display.global mode=shaded_edges").unwrap();
    let state = &h.app.automation.state;
    let mesh_id = state.station.object(id).unwrap().mesh.unwrap();
    let own = state.station.mesh_arc(mesh_id).unwrap();
    assert!(own.display_edges_if_built().is_none());
    // WHEN the first frame is built.
    let frame = h.scene_frame();
    // THEN every mesh goes over once, as the station's own handle …
    assert!(frame.new_meshes.len() > 1);
    for (i, m) in &frame.new_meshes {
        let station_own = h.app.automation.state.station.mesh_arc(MeshId(*i));
        assert!(std::sync::Arc::ptr_eq(m, &station_own.unwrap()), "{i}");
    }
    let (_, handed) = frame
        .new_meshes
        .iter()
        .find(|(i, _)| *i == mesh_id.0)
        .unwrap();
    assert!(std::sync::Arc::ptr_eq(handed, &own));
    // … the part is drawn with its edges, yet no edge list was built.
    let item = frame.items.iter().find(|i| i.mesh == mesh_id.0).unwrap();
    assert_eq!(item.mode, DisplayMode::ShadedEdges);
    assert!(item.edges.is_some());
    assert!(own.display_edges_if_built().is_none());
    // The renderer builds the part's edges for this frame (it holds every
    // mesh without edges yet), and not again once they are built.
    let build = openstation_app::render::edges_to_build(&frame.items, |_| Some(false));
    assert!(build.contains(&mesh_id.0), "{build:?}");
    let again = openstation_app::render::edges_to_build(&frame.items, |_| Some(true));
    assert!(again.is_empty());
    // The next frame hands nothing over again and draws the same items.
    let next = h.scene_frame();
    assert!(next.new_meshes.is_empty());
    assert_eq!(next.items, frame.items);
    // Shaded only: no frame asks for any mesh's edges.
    h.run("display.global mode=shaded").unwrap();
    let shaded = h.scene_frame();
    assert!(shaded.items.iter().any(|i| i.mesh == mesh_id.0));
    let none = openstation_app::render::edges_to_build(&shaded.items, |_| Some(false));
    assert!(
        shaded
            .items
            .iter()
            .filter(|i| i.mesh == mesh_id.0)
            .all(|i| i.edges.is_none())
    );
    assert!(!none.contains(&mesh_id.0), "{none:?}");
}

/// SC-M8-20 (e2e/scenarios/SC-M8-20-developer-section-managed-python.md),
/// the window's part (M8-4a1): with the demo station and with a backup
/// open, Preferences shows the Developer section; switching it on with no
/// Python found offers the install card once; Not now closes it;
/// `ext.python action=install` typed without `yes=true` opens the card
/// again; nothing is downloaded and no task starts; switched off, the card
/// goes and Install is refused.
#[test]
fn sc_m8_20_developer_section_offers_the_install_card_for_every_source() {
    use openstation_app::ext::{ExtPaths, Sandbox};
    use openstation_app::i18n::{WorkText as W, tw};
    let dir = scratch("developer");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        // GIVEN the window with folders and an environment of its own (no
        // Python anywhere), the demo station or the synthetic backup.
        let root = dir.join(format!("ext-{with_backup}"));
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 6000.0));
        h.use_ext_sandbox(Sandbox {
            paths: ExtPaths::temp(&root),
            env: std::collections::BTreeMap::new(),
        });
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        // Preferences open on their first page; Developer is a click away
        // in the list on the left.
        h.show_preferences();
        h.frames(2);
        assert!(h.click_text(tw(W::PrefsDeveloper)), "{:#?}", h.texts());
        h.frames(3);
        assert_eq!(h.preferences_page(), "developer");
        let texts = h.texts();
        assert!(
            texts.iter().any(|t| t == tw(W::DevPrefLabel))
                && texts.iter().any(|t| t == tw(W::DevPrefOn)),
            "backup {with_backup}: {texts:#?}"
        );
        assert!(!h.ext_card_open());
        // WHEN the Developer section is switched on (the checkbox's
        // command).
        let o = h.run("dev.enable on=true").unwrap();
        assert!(
            o.message.contains("no Python for extensions"),
            "{}",
            o.message
        );
        h.frames(3);
        // THEN the card is offered, saying what is downloaded and where.
        assert!(h.ext_card_open());
        let texts = h.texts();
        assert!(
            texts.iter().any(|t| t == tw(W::ExtCardTitle))
                && texts.iter().any(|t| t.contains("uv 0.14.0"))
                && texts.iter().any(|t| t == tw(W::ExtCardInstall)),
            "backup {with_backup}: {texts:#?}"
        );
        // And Preferences show the runtime's status with Install.
        assert!(
            texts.iter().any(|t| t == "Python: none found")
                && texts.iter().any(|t| t == tw(W::DevInstall)),
            "backup {with_backup}: {texts:#?}"
        );
        // WHEN Not now is pressed, THEN the card goes, nothing started.
        assert!(h.click_text(tw(W::ExtCardNotNow)), "{:#?}", h.texts());
        assert!(!h.ext_card_open());
        assert!(!h.task_running(tw(W::ExtInstallTask)));
        // WHEN Install is typed with a misspelt argument, or a yes that is
        // neither true nor false, THEN it is refused as headless refuses
        // it, and no card opens.
        let e = h.run("ext.python action=install yse=true").unwrap_err();
        assert!(e.message.contains("has no argument yse="), "{}", e.message);
        let e = h.run("ext.python action=install yes=maybe").unwrap_err();
        assert!(
            e.message.contains("yes=maybe is not true or false"),
            "{}",
            e.message
        );
        assert!(!h.ext_card_open());
        // WHEN Install is typed without yes=true, THEN the card asks again.
        let o = h.run("ext.python action=install").unwrap();
        assert_eq!(o.message, tw(W::ExtCardAsked));
        h.frames(2);
        assert!(h.ext_card_open());
        assert!(!h.task_running(tw(W::ExtInstallTask)));
        assert!(!root.join("python").join("uv.exe").exists());
        assert!(!root.join("python").join("uv").exists());
        // WHEN a background install ends in an error (the real one
        // downloads, so its end is given), THEN the runtime's status is
        // read again, the error is in the status bar and the call is shown
        // once in the Command line.
        assert!(h.ext_status_known());
        let before = h.console_commands().len();
        let failed = "Python for extensions was not set up: uv python install failed (exit code 2)";
        h.finish_ext_install(
            "ext.python action=install yes=true",
            &Err(openstation_app::api::ApiError::new(failed)),
        )
        .unwrap();
        assert!(!h.ext_status_known());
        assert_eq!(h.status(), failed);
        let commands = h.console_commands();
        assert_eq!(commands.len(), before + 1, "{commands:?}");
        h.frames(2);
        assert!(h.ext_status_known(), "read again by Preferences");
        // WHEN the section is switched off, THEN the card goes and Install
        // is refused with the engine's sentence.
        h.run("dev.enable on=false").unwrap();
        h.frames(2);
        assert!(!h.ext_card_open());
        let e = h.run("ext.python action=install yes=true").unwrap_err();
        assert_eq!(e.message, openstation_app::api::DEV_OFF);
        assert!(!h.task_running(tw(W::ExtInstallTask)));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M0-03 in the window, with the demo station and with a backup open:
/// a real click on Preferences' Log detail row runs `log.level`, File >
/// Open the log folder runs `log.folder` (a verification window keeps its
/// log in memory, so it names no folder and starts nothing), and the
/// window's bundle and its saved file show the same sections for both.
#[test]
fn sc_m0_03_log_detail_and_diagnostics_in_the_window_for_every_source() {
    use openstation_app::i18n::{WorkText as W, tw};
    let dir = scratch("diagnostics-window");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let what = if with_backup { "backup" } else { "station" };
        let mut h = Headless::new(Startup {
            preferences: true,
            ..Startup::default()
        });
        h.frames(3);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            h.frames(2);
            assert!(h.app.automation.state.cell.is_some());
        }
        // Preferences, Developer, Log detail: "debug".
        assert!(
            h.click_text(tw(W::PrefsDeveloper)),
            "{what}: no Developer page in the list"
        );
        h.frames(2);
        assert!(h.click_text("debug"), "{what}: no Log detail row drawn");
        h.frames(1);
        assert!(
            h.console_commands()
                .iter()
                .any(|c| c == "log.level level=debug"),
            "{what}: {:?}",
            h.console_commands()
        );
        let shown = h.run("diagnostics").unwrap();
        assert!(
            shown.rows.iter().any(|r| r == "log detail: debug"),
            "{what}: {:#?}",
            shown.rows
        );
        let open = if with_backup {
            "what: a controller backup"
        } else {
            "what: the built-in demo station"
        };
        assert!(
            shown.rows.iter().any(|r| r == open),
            "{what}: {:#?}",
            shown.rows
        );
        // File > Open the log folder, clicked.
        assert!(h.click_text(te(E::MenuFile)), "{what}: no File menu");
        assert!(
            h.texts().iter().any(|t| t == tw(W::MenuSaveDiagnostics)),
            "{what}: no Save diagnostics entry"
        );
        assert!(
            h.click_text(tw(W::MenuOpenLogFolder)),
            "{what}: no Open the log folder entry"
        );
        assert!(
            h.console_commands().iter().any(|c| c == "log.folder"),
            "{what}: {:?}",
            h.console_commands()
        );
        assert!(h.status().contains("memory only"), "{what}: {}", h.status());
        // The saved file has the same sections.
        let file = dir.join(format!("{what}.txt"));
        h.run(&format!("diagnostics.save path=\"{}\"", file.display()))
            .unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        for section in [
            "[versions]",
            "[settings]",
            "[network]",
            "[open]",
            "[log of this run]",
        ] {
            assert!(text.contains(section), "{what}: {section} in\n{text}");
        }
        assert!(text.contains(open), "{what}: {text}");
    }
    openstation_app::diag::log::set_level(log::LevelFilter::Info);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- The I/O tab (M4-a3b): Simulation > I/O, one tab for every source ----

/// The texts that make up the I/O tab's layout, whatever is open: the four
/// cards' titles (drawn in capitals), the signal table's headers, the
/// editors' words and buttons.
fn io_tab_layout() -> Vec<String> {
    use openstation_app::i18n::{CellText as C, WorkText as W, tc, tw};
    let mut out: Vec<String> = [
        W::IoTabSignals,
        W::IoTabRules,
        W::IoTabAnswerTitle,
        W::IoTabTraceTitle,
    ]
    .iter()
    .map(|k| tw(*k).to_uppercase())
    .collect();
    out.extend(
        [
            tc(C::TabRun),
            tc(C::TabIo),
            tc(C::IoSignal),
            tc(C::IoType),
            tw(W::IoTabStartsAt),
            tc(C::IoNow),
            tw(W::IoTabFrom),
            tw(W::IoTabUsedBy),
            tw(W::IoTabProblem),
            tw(W::IoTabSelectHint),
            tw(W::IoTabAddLabel),
            tw(W::IoTabAddSignals),
            tw(W::IoTabRulesHint),
            tw(W::IoTabAt),
            tw(W::IoTabAddAt),
            tw(W::IoTabWhen),
            tw(W::IoTabAddReact),
            tw(W::IoTabAnswerOn),
            tw(W::IoTabApply),
            tw(W::IoTabDeleteRules),
        ]
        .map(str::to_owned),
    );
    out
}

/// Run frames until the window holds a run (a station's comes at once, a
/// backup's on a thread the frames collect).
fn wait_for_run(h: &mut Headless) {
    for _ in 0..1200 {
        if h.app.automation.last_sim.is_some() {
            return;
        }
        h.frames(1);
    }
    panic!("no run: {}", h.status());
}

/// The I/O tab is one window for a station and an opened backup: the same
/// cards, table headers, editors and buttons in both, each with its own
/// rows (the station's own signals; the backup's EIO.cfg signals) and its
/// last run's trace, opened by the Controller's I/O button in both.
#[test]
fn io_tab_shows_the_same_sections_in_station_and_backup_mode() {
    use openstation_app::i18n::{WorkText as W, tw};

    let dir = scratch("io-tab-sections");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let mut layouts: Vec<Vec<String>> = Vec::new();
    for with_backup in [false, true] {
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 4000.0));
        // The panel as wide as it goes: the signal table whole.
        h.set_right_dock_width(620.0);
        h.frames(2);
        // GIVEN a station with two signals and a timed input, or the sample
        // backup with a reaction that answers its torch's WaitDI.
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
            h.run("io.react when=doTorch becomes=1 after=0.2 signal=diArcOk value=1")
                .unwrap();
        } else {
            h.run("io.signal.add names=doLamp type=do").unwrap();
            h.run("io.signal.add names=diStart type=di").unwrap();
            h.run("io.at t=0.25 signal=diStart value=1").unwrap();
        }
        // AND a run made as the window makes it, with the work it starts in
        // the background (a station run's collision check) ended: a check
        // that ends after the click below would bring its card forward.
        h.run("simulate").unwrap();
        wait_for_run(&mut h);
        assert!(h.settle());

        // WHEN the Controller's I/O button is pressed.
        h.show_controller_tab();
        h.frames(2);
        let io_button = h.text_centres(tw(W::BtnIo));
        assert!(!io_button.is_empty(), "backup {with_backup}: no I/O button");
        h.click_at(io_button[0]);
        h.frames(3);

        // THEN the I/O tab shows every part of its layout.
        let texts = h.texts();
        let shown: Vec<String> = io_tab_layout()
            .into_iter()
            .filter(|t| texts.contains(t))
            .collect();
        assert_eq!(
            shown,
            io_tab_layout(),
            "backup {with_backup}: missing from the I/O tab: {texts:#?}"
        );
        layouts.push(shown);
        // AND its own rows: where each signal comes from, and the hint
        // that says what the list means for this source.
        let (rows, from, hint, other_hint) = if with_backup {
            (
                vec!["doTorch", "diArcOk", "doBeacon"],
                tw(W::IoTabFromEio),
                tw(W::IoTabBackupHint),
                tw(W::IoTabStationHint),
            )
        } else {
            (
                vec!["doLamp", "diStart"],
                tw(W::IoTabFromStation),
                tw(W::IoTabStationHint),
                tw(W::IoTabBackupHint),
            )
        };
        for r in rows {
            assert!(
                texts.iter().any(|t| t == r),
                "backup {with_backup}: {r} not in {texts:#?}"
            );
        }
        assert!(texts.iter().any(|t| t == from), "backup {with_backup}");
        assert!(texts.iter().any(|t| t == hint), "backup {with_backup}");
        assert!(
            !texts.iter().any(|t| t == other_hint),
            "backup {with_backup}"
        );
        // AND the last run's trace, line by line, as `io.trace` words it.
        let report = h.app.automation.last_sim.as_ref().unwrap().report.clone();
        assert!(report.error.is_none(), "{:?}", report.error);
        let trace = openstation_app::io::trace_lines(&report);
        assert!(!trace.is_empty(), "backup {with_backup}: no signal changed");
        for line in &trace {
            assert!(
                texts.contains(line),
                "backup {with_backup}: {line:?} not in {texts:#?}"
            );
        }
        if with_backup {
            assert!(trace.iter().any(|l| l.ends_with("diArcOk = 1  (rule 1)")));
        } else {
            // The timed input at 0.25 s (a literal: no arithmetic).
            assert!(trace.contains(&"0.250 s  diStart = 1  (rule 1)".to_owned()));
            // WHEN the station's code starts to use doLamp, THEN its row
            // says so: the program's uses are found again after a change.
            assert!(!texts.iter().any(|t| t == "SetDO"));
            h.call(&openstation_app::api::Call::new("rapid.write").with(
                "text",
                "MODULE MainModule\n  PROC main()\n    SetDO doLamp, 1;\n  ENDPROC\nENDMODULE\n",
            ))
            .unwrap();
            h.frames(2);
            assert!(h.texts().iter().any(|t| t == "SetDO"), "{:#?}", h.texts());
        }
    }
    assert_eq!(layouts[0], layouts[1]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The I/O tab's Last run card shows a run's trap routines and the
/// interrupts that waited in the queue or were ignored while asleep, with
/// their count, the same for a station's code and an opened backup's task:
/// the same program and timed inputs give the same lines in both.
#[test]
fn io_tab_shows_trap_lines_and_interrupt_counts_for_station_and_backup() {
    use openstation_app::i18n::{WorkText as W, tw};

    // The eye rises while interrupts are disabled (queued; its trap
    // routine runs at IEnable) and while the interrupt sleeps (ignored).
    // The tool and work object stay for the backup's other modules.
    const MODULE: &str = "MODULE MainModule
  PERS tooldata tTorch:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];
  TASK PERS wobjdata wTable:=[FALSE,TRUE,\"\",[[1300,-250,500],[1,0,0,0]],[[0,0,0],[1,0,0,0]]];
  VAR intnum irEye;
  PROC main()
    CONNECT irEye WITH trEye;
    ISignalDI diEye, 1, irEye;
    IDisable;
    WaitTime 0.5;
    IEnable;
    WaitTime 0.5;
    ISleep irEye;
    WaitTime 0.5;
  ENDPROC
  TRAP trEye
    SetDO doLamp, 1;
  ENDTRAP
ENDMODULE
";
    let dir = scratch("io-tab-traps");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let mut shown_lines: Vec<Vec<String>> = Vec::new();
    for with_backup in [false, true] {
        let what = if with_backup { "backup" } else { "station" };
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 4000.0));
        h.set_right_dock_width(620.0);
        h.frames(2);
        // GIVEN the program and three timed inputs on the eye.
        let write = openstation_app::api::Call::new("rapid.write").with("text", MODULE);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
            h.call(&write.with("module", "MainModule")).unwrap();
        } else {
            h.call(&write).unwrap();
        }
        // One rise waits in the queue, two are ignored: counts that differ,
        // so a card or a message that swapped them would show it.
        for l in [
            "io.at t=0.25 signal=diEye value=1",
            "io.at t=0.5 signal=diEye value=0",
            "io.at t=1.25 signal=diEye value=1",
            "io.at t=1.3 signal=diEye value=0",
            "io.at t=1.4 signal=diEye value=1",
        ] {
            h.run(l).unwrap();
        }
        // WHEN it runs as the window runs it: a station's RAPID tab's Run
        // button, a backup's simulate.
        if with_backup {
            h.run("simulate entry=main").unwrap();
        } else {
            h.show_rapid_tab();
            h.frames(2);
            assert!(
                h.click_text(tr(Text::ProgramRunText)),
                "{what}: one Run button: {:#?}",
                h.texts()
            );
        }
        wait_for_run(&mut h);
        let report = h.app.automation.last_sim.as_ref().unwrap().report.clone();
        assert!(report.error.is_none(), "{what}: {:?}", report.error);
        // AND the I/O tab is shown.
        h.show_io_tab();
        h.frames(3);
        let texts = h.texts();
        // THEN its Last run card shows the trap routine, the interrupt that
        // waited and the one ignored, in time order, and how many.
        let lines = openstation_app::io::trace_lines(&report);
        assert_eq!(
            lines,
            [
                "0.250 s  diEye = 1  (rule 1)",
                "0.250 s  interrupt 1 queued",
                "0.500 s  diEye = 0  (rule 2)",
                "0.500 s  doLamp = 1  (program)",
                "0.500 s  TRAP trEye for interrupt 1 (returned at 0.500 s)",
                "1.250 s  diEye = 1  (rule 3)",
                "1.250 s  interrupt 1 ignored: ISleep",
                "1.300 s  diEye = 0  (rule 4)",
                "1.400 s  diEye = 1  (rule 5)",
                "1.400 s  interrupt 1 ignored: ISleep",
            ],
            "{what}"
        );
        for l in &lines {
            assert!(texts.contains(l), "{what}: {l:?} not in {texts:#?}");
        }
        assert_eq!(
            openstation_app::io::interrupt_counts(&report),
            openstation_app::io::InterruptCounts {
                queued: 1,
                ignored: 2
            },
            "{what}"
        );
        for count in [
            fill(tw(W::IoTabTraceCount), &["6", "1"]),
            fill(tw(W::IoTabInterruptCount), &["1", "2"]),
        ] {
            assert!(
                texts.contains(&count),
                "{what}: {count:?} not in {texts:#?}"
            );
        }
        // AND io.trace words the same counts.
        let message = h.run("io.trace").unwrap().message;
        assert!(
            message.contains("1 interrupt queued")
                && message.contains("2 interrupts ignored while asleep"),
            "{what}: {message}"
        );
        shown_lines.push(lines);
    }
    assert_eq!(shown_lines[0], shown_lines[1]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The I/O tab's buttons run the `io.*` commands: Add signals runs
/// `io.signal.add` with the typed names and the chosen type (one undo step,
/// in the Command line); the ticked signals get `io.signal.edit` and
/// `io.signal.delete`, which a scripted input on them refuses until the
/// button that adds `rules=true` is pressed. The same for a station and an
/// opened backup.
#[test]
fn io_tab_add_signal_button_runs_io_signal_add() {
    use openstation_app::api::Call;
    use openstation_app::i18n::{WorkText as W, tw};
    use openstation_app::io::RowSource;

    let dir = scratch("io-tab-add");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 4000.0));
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
        }
        let rows = |h: &Headless| {
            let s = &h.app.automation.state;
            s.io.rows(s.cell.as_ref())
        };
        let listed_before = rows(&h).len();
        h.show_io_tab();
        h.frames(3);

        // WHEN names are typed into the Add field and Add signals clicked
        // (the type left at its first choice, DI).
        let field = h.text_centres(tw(W::IoTabNamesHint));
        assert_eq!(field.len(), 1, "backup {with_backup}");
        h.click_at(field[0]);
        h.type_text("diPart, diClamp");
        assert!(h.click_text(tw(W::IoTabAddSignals)), "backup {with_backup}");

        // THEN io.signal.add ran with them, in the Command line and as one
        // undo step, and the signals are the station's rows.
        let add = Call::new("io.signal.add")
            .with("names", "diPart,diClamp")
            .with("type", "di")
            .masked();
        assert_eq!(
            h.console_commands().last(),
            Some(&add),
            "backup {with_backup}: {}",
            h.status()
        );
        assert_eq!(
            h.app.automation.state.journal.undo_label(),
            Some(add.as_str())
        );
        let now = rows(&h);
        assert_eq!(now.len(), listed_before + 2, "backup {with_backup}");
        for name in ["diPart", "diClamp"] {
            let r = now.iter().find(|r| r.name == name).unwrap();
            assert_eq!(r.source, RowSource::Station);
            assert_eq!(r.type_label, "DI");
        }
        // AND the field is empty again (its hint shows).
        h.frames(1);
        assert_eq!(h.text_centres(tw(W::IoTabNamesHint)).len(), 1);
        // AND in the panel's first width the table's first columns show
        // without scrolling sideways (the value now among them).
        {
            use openstation_app::i18n::{CellText as C, tc};
            for head in [
                tc(C::IoSignal),
                tc(C::IoType),
                tw(W::IoTabStartsAt),
                tc(C::IoNow),
            ] {
                assert!(!h.text_centres(head).is_empty(), "{head} not shown");
            }
        }

        // WHEN both are ticked and a start value is typed (Enter).
        assert!(h.click_text("diPart"), "backup {with_backup}");
        assert!(h.click_text("diClamp"), "backup {with_backup}");
        assert!(h.texts().iter().any(|t| t == "2 selected:"));
        assert!(h.type_into(Headless::io_field("edit_initial"), "1"));
        // THEN one io.signal.edit set both.
        let edit = Call::new("io.signal.edit")
            .with("names", "diPart,diClamp")
            .with("initial", "1")
            .masked();
        assert_eq!(h.console_commands().last(), Some(&edit));
        assert!(
            rows(&h)
                .iter()
                .filter(|r| r.name.starts_with("di") && r.source == RowSource::Station)
                .all(|r| r.initial == 1.0)
        );

        // WHEN a timed input on diPart is added with the At line's fields.
        assert!(h.type_into(Headless::io_field("at_t"), "1.5"));
        assert!(h.type_into(Headless::io_field("at_signal"), "diPart"));
        assert!(h.type_into(Headless::io_field("at_value"), "0"));
        let at = Call::new("io.at")
            .with("t", "1.5")
            .with("signal", "diPart")
            .with("value", "0")
            .masked();
        assert_eq!(h.console_commands().last(), Some(&at));
        assert_eq!(h.app.automation.state.io.rules.len(), 1);

        // WHEN the ticked signals are deleted: refused (the input uses
        // diPart), with the refusal shown and a button to delete it too.
        assert!(h.click_text(tw(W::IoTabDelete)), "backup {with_backup}");
        let delete = Call::new("io.signal.delete")
            .with("names", "diPart,diClamp")
            .masked();
        assert_eq!(h.console_commands().last(), Some(&delete));
        assert_eq!(rows(&h).len(), listed_before + 2);
        let refusal = h.status().to_owned();
        assert!(refusal.contains("rules=true"), "{refusal}");
        assert!(h.texts().contains(&refusal));
        assert!(
            h.click_text(tw(W::IoTabDeleteWithRules)),
            "backup {with_backup}"
        );
        let with_rules = Call::new("io.signal.delete")
            .with("names", "diPart,diClamp")
            .with("rules", "true")
            .masked();
        assert_eq!(h.console_commands().last(), Some(&with_rules));
        assert_eq!(rows(&h).len(), listed_before);
        assert!(h.app.automation.state.io.rules.is_empty());
        // AND the refusal is gone from the tab.
        h.frames(1);
        assert!(!h.texts().contains(&refusal));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The reaction line, the automatic answer and the scripted inputs' list
/// run their commands: `io.react` with the chosen occurrence, `io.answer`
/// from the check box and the seconds field, `io.rule.delete` for the
/// ticked inputs. A station's answer starts off, a backup's at 0.5 s.
#[test]
fn io_tab_reaction_answer_and_rule_delete_run_their_commands() {
    use openstation_app::api::Call;
    use openstation_app::i18n::{WorkText as W, fill, tw};

    let dir = scratch("io-tab-react");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 4000.0));
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
        } else {
            h.run("io.signal.add names=doTorch type=do").unwrap();
            h.run("io.signal.add names=diArcOk type=di").unwrap();
        }
        let answer = |h: &Headless| {
            let s = &h.app.automation.state;
            match &s.cell {
                Some(c) => c.response_s,
                None => s.io.answer_s,
            }
        };
        h.show_io_tab();
        h.frames(3);

        // WHEN the When line is filled in, "from the n-th time on" chosen
        // with n = 2, and Add reaction clicked.
        assert!(h.type_into(Headless::io_field("react_when"), "doTorch"));
        assert!(h.type_into(Headless::io_field("react_becomes"), "1"));
        assert!(h.type_into(Headless::io_field("react_after"), "0.2"));
        assert!(h.type_into(Headless::io_field("react_signal"), "diArcOk"));
        assert!(h.type_into(Headless::io_field("react_value"), "1"));
        assert!(h.click_text(tw(W::IoTabEvery)), "backup {with_backup}");
        h.frames(2);
        let choice = h.text_centres(tw(W::IoTabFromNth));
        assert!(!choice.is_empty(), "backup {with_backup}: no choice");
        h.click_at(*choice.last().unwrap());
        h.frames(1);
        assert!(h.type_into(Headless::io_field("react_n"), "2"));
        assert!(h.click_text(tw(W::IoTabAddReact)), "backup {with_backup}");
        let react = Call::new("io.react")
            .with("when", "doTorch")
            .with("becomes", "1")
            .with("after", "0.2")
            .with("signal", "diArcOk")
            .with("value", "1")
            .with("from", "2")
            .masked();
        assert_eq!(
            h.console_commands().last(),
            Some(&react),
            "backup {with_backup}: {}",
            h.status()
        );
        let rules = h.app.automation.state.io.rules.clone();
        assert_eq!(rules.len(), 1);

        // WHEN the answer's check box is clicked: a station's goes on at
        // the field's 0.5 s, a backup's goes off.
        assert_eq!(answer(&h), if with_backup { Some(0.5) } else { None });
        assert!(h.click_text(tw(W::IoTabAnswerOn)), "backup {with_backup}");
        let toggled = if with_backup {
            Call::new("io.answer").with("off", "true")
        } else {
            Call::new("io.answer").with("s", "0.5")
        };
        assert_eq!(h.console_commands().last(), Some(&toggled.masked()));
        assert_eq!(answer(&h), if with_backup { None } else { Some(0.5) });
        // AND seconds typed into its field (Enter) set it on at that time.
        h.frames(1);
        assert!(h.type_into(Headless::io_field("answer"), "0.75"));
        let typed = Call::new("io.answer").with("s", "0.75").masked();
        assert_eq!(h.console_commands().last(), Some(&typed));
        assert_eq!(answer(&h), Some(0.75));

        // WHEN the reaction is ticked in the list and deleted.
        let row = fill(
            tw(W::IoTabRuleRow),
            &[
                &rules[0].id.to_string(),
                &openstation_app::io::rule_text(&rules[0]),
            ],
        );
        assert!(h.click_text(&row), "backup {with_backup}: {row}");
        assert!(h.click_text(tw(W::IoTabDeleteRules)));
        let delete = Call::new("io.rule.delete")
            .with("ids", rules[0].id.to_string())
            .masked();
        assert_eq!(h.console_commands().last(), Some(&delete));
        assert!(h.app.automation.state.io.rules.is_empty());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// `--demo-menu io` (the verification screenshots' scene) sets the I/O of
/// the demo station, or of a backup opened at the start, up through the
/// commands, runs it and shows the I/O tab with the run's trace.
#[test]
fn io_demo_scene_sets_up_the_tab_through_the_commands() {
    use openstation_app::i18n::{WorkText as W, tw};

    let dir = scratch("io-demo");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let mut h = Headless::new(Startup {
            demo_menu: Some("io".to_owned()),
            open: if with_backup {
                vec![backup.clone()]
            } else {
                Vec::new()
            },
            ..Startup::default()
        });
        h.set_size(eframe::egui::vec2(1280.0, 4000.0));
        assert_eq!(h.app.automation.state.cell.is_some(), with_backup);
        wait_for_run(&mut h);
        // The station's run is checked for collisions by itself, and finds
        // nothing (no stub stands for a tool on a station), so the I/O tab
        // stays; a backup's run is not checked by itself.
        assert!(h.settle());
        h.frames(3);
        let report = h.app.automation.collisions.clone();
        if with_backup {
            assert!(report.is_none());
        } else {
            let ran = h.console_commands();
            assert!(ran.iter().any(|l| l == "simulate"), "{ran:?}");
            assert!(ran.iter().any(|l| l == "collision.check"), "{ran:?}");
            let report = report.unwrap();
            assert!(report.events.is_empty(), "{:?}", report.events);
        }
        let (commands, row, line): (&[&str], &str, &str) = if with_backup {
            (
                &[
                    "io.signal.add names=diDoorClosed type=di initial=1",
                    "io.react when=doTorch becomes=1 after=0.2 signal=diArcOk value=1",
                ],
                "diDoorClosed",
                "diArcOk = 1  (rule 1)",
            )
        } else {
            (
                &[
                    "io.signal.add names=doGripper type=do",
                    "io.signal.add names=diPartPresent type=di",
                    "io.at t=0.5 signal=diPartPresent value=1",
                    "io.answer s=0.3",
                ],
                "doGripper",
                "0.500 s  diPartPresent = 1  (rule 1)",
            )
        };
        let ran = h.console_commands();
        for c in commands {
            assert!(ran.iter().any(|l| l == c), "{c} not in {ran:?}");
        }
        let texts = h.texts();
        assert!(texts.contains(&tw(W::IoTabSignals).to_uppercase()));
        assert!(texts.iter().any(|t| t == row), "{texts:#?}");
        assert!(
            texts.iter().any(|t| t.ends_with(line)),
            "backup {with_backup}: {line} not in {texts:#?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The signal table's Now column keeps one width for the whole run, so a
/// value that grows while the playback moves (`0`, then `1 (answered)`)
/// never runs into the From column, not even in the frame in which it
/// changes: the grid places a cell by the last frame's column widths (the
/// `--demo-menu io` screenshot of 2026-12-24 showed the overlap).
#[test]
fn io_tab_now_column_keeps_one_width_while_the_playback_moves() {
    use openstation_app::i18n::{CellText as C, WorkText as W, fill, tc, tw};

    let mut h = Headless::new(Startup {
        demo_menu: Some("io".to_owned()),
        ..Startup::default()
    });
    h.set_size(eframe::egui::vec2(1280.0, 4000.0));
    wait_for_run(&mut h);
    assert!(h.settle());
    h.app.automation.playback.playing = false;
    h.app.automation.playback.t = 0.0;
    h.frames(3);
    let answered = fill(tc(C::IoSimulated), &["1"]);
    assert!(h.text_rects(&answered).is_empty(), "{:#?}", h.texts());
    let from = tw(W::IoTabFromStation);
    let before = h.text_rects(from);
    assert_eq!(before.len(), 2, "{:#?}", h.texts());
    // The input is set at 0.5 s: the first frame after the jump.
    h.app.automation.playback.t = 1.0;
    h.frames(1);
    let now = h.text_rects(&answered);
    assert_eq!(now.len(), 1, "{:#?}", h.texts());
    let now = now[0];
    let after = h.text_rects(from);
    assert_eq!(after, before, "the From column moved");
    let same_row = after
        .iter()
        .find(|r| r.center().y > now.top() && r.center().y < now.bottom())
        .expect("the From cell of the row");
    assert!(
        now.right() < same_row.left(),
        "Now {now:?} runs into From {same_row:?}"
    );
}

/// `--tab` (the verification screenshots' start flag) shows the same tab
/// for a station as for an opened backup: `rapid` is Program ▸ RAPID with
/// its "Runs the RAPID code as written" row, `io` is Simulation ▸ I/O.
#[test]
fn tab_flag_shows_the_same_tab_for_a_station_and_a_backup() {
    use openstation_app::i18n::{WorkText as W, tw};

    for with_backup in [false, true] {
        for (flag, panel) in [("rapid", "Program"), ("io", "Simulation")] {
            let mut h = Headless::new(Startup {
                tab: Some(flag.to_owned()),
                sample_cell: with_backup,
                ..Startup::default()
            });
            h.set_size(eframe::egui::vec2(1280.0, 2000.0));
            h.frames(3);
            let shown = h.panel_shown();
            if with_backup {
                assert!(h.app.automation.state.cell.is_some());
            } else {
                assert!(
                    shown.contains(&format!("station tab {panel}")),
                    "{flag}: {shown}"
                );
            }
            let texts = h.texts();
            let want = if flag == "rapid" {
                tw(W::RunsCodeRow).to_owned()
            } else {
                tw(W::IoTabSignals).to_uppercase()
            };
            assert!(
                texts.contains(&want),
                "backup {with_backup}, --tab {flag}: {want:?} not drawn ({shown})"
            );
        }
    }
}

/// The automatic answer has one editor, the I/O tab: the Run tab shows it
/// and leads there, and drawing the Run tab never writes it back (a
/// backup's Run tab once kept its own copy, which overwrote the I/O tab's
/// change and its undo). The same for a station and an opened backup.
#[test]
fn io_tab_answer_holds_when_the_run_tab_is_shown() {
    use openstation_app::i18n::{WorkText as W, fill, tw};

    let dir = scratch("io-tab-answer-run");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 4000.0));
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
        }
        let answer = |h: &Headless| {
            let s = &h.app.automation.state;
            match &s.cell {
                Some(c) => c.response_s,
                None => s.io.answer_s,
            }
        };
        let shown_on = |s: f64| fill(tw(W::IoTabAnswerIs), &[&openstation_app::io::fmt_value(s)]);
        // GIVEN the Run tab drawn once (a backup's Run tab used to cache
        // the answer when first drawn).
        h.show_run_tab();
        h.frames(3);

        // WHEN 0.75 s is typed into the I/O tab's answer field.
        h.show_io_tab();
        h.frames(3);
        assert!(h.type_into(Headless::io_field("answer"), "0.75"));
        assert_eq!(answer(&h), Some(0.75), "backup {with_backup}");
        // AND the Run tab is shown for a few frames.
        h.show_run_tab();
        h.frames(5);
        // THEN the answer holds, and the Run tab says so.
        assert_eq!(answer(&h), Some(0.75), "backup {with_backup}");
        assert!(
            h.texts().contains(&shown_on(0.75)),
            "backup {with_backup}: {:#?}",
            h.texts()
        );

        // WHEN the answer is turned off in the I/O tab and the Run tab shown.
        h.show_io_tab();
        h.frames(2);
        assert!(h.click_text(tw(W::IoTabAnswerOn)), "backup {with_backup}");
        assert_eq!(answer(&h), None, "backup {with_backup}");
        h.show_run_tab();
        h.frames(5);
        // THEN it stays off.
        assert_eq!(answer(&h), None, "backup {with_backup}");
        assert!(
            h.texts().iter().any(|t| t == tw(W::IoTabAnswerOff)),
            "backup {with_backup}"
        );

        // WHEN that is undone with the Run tab shown.
        h.run("undo").unwrap();
        h.frames(5);
        // THEN the undone value holds.
        assert_eq!(answer(&h), Some(0.75), "backup {with_backup}");

        // WHEN the Run tab's Change in I/O is clicked, THEN the I/O tab
        // shows, with the answer's card.
        assert!(
            h.click_text(tw(W::IoTabAnswerChange)),
            "backup {with_backup}"
        );
        h.frames(2);
        assert!(
            h.texts().contains(&tw(W::IoTabAnswerTitle).to_uppercase()),
            "backup {with_backup}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The ticked signals' line: Change type runs `io.signal.edit type=`, and
/// when every ticked signal is the station's own analog (or group) signal
/// the line offers its limits (or its width), each through
/// `io.signal.edit`. The same for a station and an opened backup.
#[test]
fn io_tab_ticked_signals_get_type_limits_and_width() {
    use openstation_app::api::Call;
    use openstation_app::i18n::{WorkText as W, tw};

    let dir = scratch("io-tab-limits");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 4000.0));
        h.set_right_dock_width(620.0);
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
        }
        // GIVEN an analog input added without limits.
        h.run("io.signal.add names=aiPressure type=ai").unwrap();
        let row = |h: &Headless| {
            let s = &h.app.automation.state;
            s.io.rows(s.cell.as_ref())
                .into_iter()
                .find(|r| r.name == "aiPressure")
                .unwrap()
        };
        assert_eq!((row(&h).min, row(&h).max), (None, None));
        h.show_io_tab();
        h.frames(3);
        // No limits offered before it is ticked.
        assert!(!h.type_into(Headless::io_field("edit_min"), "0"));

        // WHEN it is ticked and its limits typed (Enter in each field).
        assert!(h.click_text("aiPressure"), "backup {with_backup}");
        assert!(h.type_into(Headless::io_field("edit_min"), "0"));
        assert!(h.type_into(Headless::io_field("edit_max"), "10"));
        // THEN io.signal.edit set them.
        let limits = Call::new("io.signal.edit")
            .with("names", "aiPressure")
            .with("min", "0")
            .with("max", "10")
            .masked();
        assert_eq!(
            h.console_commands().last(),
            Some(&limits),
            "backup {with_backup}: {}",
            h.status()
        );
        assert_eq!((row(&h).min, row(&h).max), (Some(0.0), Some(10.0)));
        // AND no width is offered for an analog signal.
        assert!(!h.type_into(Headless::io_field("edit_bits"), "8"));

        // WHEN GI is chosen in the line's type choice and Change type
        // clicked (the line's choice is the DI just left of Change type).
        let change = h.text_centres(tw(W::IoTabChangeType));
        assert_eq!(change.len(), 1, "backup {with_backup}");
        let choice = h
            .text_centres("DI")
            .into_iter()
            .filter(|p| (p.y - change[0].y).abs() < 4.0 && p.x < change[0].x)
            .max_by(|a, b| a.x.total_cmp(&b.x));
        let Some(choice) = choice else {
            panic!("backup {with_backup}: no type choice beside Change type");
        };
        h.click_at(choice);
        h.frames(2);
        let gi = h.text_centres("GI");
        assert!(!gi.is_empty(), "backup {with_backup}: no GI choice");
        h.click_at(*gi.last().unwrap());
        h.frames(1);
        assert!(h.click_text(tw(W::IoTabChangeType)), "backup {with_backup}");
        let retype = Call::new("io.signal.edit")
            .with("names", "aiPressure")
            .with("type", "gi")
            .masked();
        assert_eq!(
            h.console_commands().last(),
            Some(&retype),
            "backup {with_backup}: {}",
            h.status()
        );
        assert_eq!(row(&h).type_label, "GI", "backup {with_backup}");

        // THEN the line offers a width, not limits; a width typed is set.
        h.frames(1);
        assert!(!h.type_into(Headless::io_field("edit_min"), "0"));
        assert!(h.type_into(Headless::io_field("edit_bits"), "8"));
        let width = Call::new("io.signal.edit")
            .with("names", "aiPressure")
            .with("bits", "8")
            .masked();
        assert_eq!(
            h.console_commands().last(),
            Some(&width),
            "backup {with_backup}: {}",
            h.status()
        );
        assert_eq!(row(&h).bits, Some(8), "backup {with_backup}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Ticks and a refusal belong to what was open: another station or a
/// backup opened shows its I/O tab afresh, so its scripted input 1 is not
/// ticked because the last one's input 1 was.
#[test]
fn io_tab_starts_afresh_when_another_source_opens() {
    use openstation_app::i18n::{WorkText as W, fill, tw};

    let dir = scratch("io-tab-afresh");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let mut h = Headless::new(Startup::default());
    h.set_size(eframe::egui::vec2(1280.0, 4000.0));
    h.frames(2);
    // GIVEN a station whose input 1 and signal diA are ticked, and whose
    // delete of diA was refused (input 1 uses it).
    h.run("io.signal.add names=diA type=di").unwrap();
    h.run("io.at t=1 signal=diA value=1").unwrap();
    h.show_io_tab();
    h.frames(3);
    let rule_row = |h: &Headless| {
        let r = h.app.automation.state.io.rules[0].clone();
        fill(
            tw(W::IoTabRuleRow),
            &[&r.id.to_string(), &openstation_app::io::rule_text(&r)],
        )
    };
    assert!(h.click_text(&rule_row(&h)));
    assert!(h.click_text("diA"));
    assert!(h.click_text(tw(W::IoTabDelete)));
    let refusal = h.status().to_owned();
    assert!(h.texts().contains(&refusal), "{refusal}");

    // WHEN a backup is opened and given its own input 1.
    h.run(&format!("open path=\"{}\"", backup.display()))
        .unwrap();
    h.run("io.at t=1 signal=diArcOk value=1").unwrap();
    assert_eq!(h.app.automation.state.io.rules[0].id, 1);
    h.show_io_tab();
    h.frames(3);
    // THEN the old refusal is gone, and Delete selected inputs does
    // nothing: nothing is ticked in this backup.
    assert!(!h.texts().contains(&refusal));
    assert!(!h.texts().iter().any(|t| t == tw(W::IoTabDeleteWithRules)));
    assert!(h.click_text(tw(W::IoTabDeleteRules)));
    assert_eq!(h.app.automation.state.io.rules.len(), 1);
    // AND ticking it deletes it, as before.
    assert!(h.click_text(&rule_row(&h)));
    assert!(h.click_text(tw(W::IoTabDeleteRules)));
    assert!(h.app.automation.state.io.rules.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The station's signal uses are found again after any change of its
/// RAPID text, also one that keeps the text's length and makes no undo
/// step (as typing in the code editor does).
#[test]
fn io_tab_finds_uses_again_after_a_same_length_code_edit() {
    use openstation_app::i18n::{WorkText as W, tw};

    let mut h = Headless::new(Startup::default());
    h.set_size(eframe::egui::vec2(1280.0, 4000.0));
    h.set_right_dock_width(620.0);
    h.frames(2);
    // GIVEN a station that lists doLamp, whose code sets it.
    h.run("io.signal.add names=doLamp type=do").unwrap();
    let code = "MODULE MainModule\n  PROC main()\n    SetDO doLamp, 1;\n  ENDPROC\nENDMODULE\n";
    h.call(&openstation_app::api::Call::new("rapid.write").with("text", code))
        .unwrap();
    h.show_io_tab();
    h.frames(3);
    assert!(h.texts().iter().any(|t| t == "SetDO"), "{:#?}", h.texts());
    assert!(!h.texts().iter().any(|t| t == "doLmap"));
    let generation = h.app.automation.state.journal.generation();

    // WHEN the code is changed to set doLmap: the same length, no undo step.
    let rapid = h.app.automation.state.rapid.as_mut().unwrap();
    let before = rapid.text.len();
    rapid.text = rapid.text.replace("doLamp", "doLmap");
    assert_eq!(rapid.text.len(), before);
    assert_eq!(h.app.automation.state.journal.generation(), generation);
    h.frames(2);

    // THEN doLmap shows as a signal the list does not have, and doLamp is
    // no longer used.
    let texts = h.texts();
    assert!(texts.iter().any(|t| t == "doLmap"), "{texts:#?}");
    assert!(
        texts.iter().any(|t| t == tw(W::IoTabNotListed)),
        "{texts:#?}"
    );
}
/// E2E SC-M0-03, the next start's card: a stop of an earlier run is
/// offered once, its report shown through `crash.show`, and OK marks it
/// seen; the same card with the demo station and with a backup open.
#[test]
fn sc_m0_03_the_next_start_card_for_a_station_and_a_backup() {
    use openstation_app::diag::crash::{self, CrashInfo, PanicFacts};
    use openstation_app::i18n::{WorkText as W, tw};
    let dir = scratch("crash-card");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let what = if with_backup { "backup" } else { "station" };
        // GIVEN a folder with a stop of the window and a task's panic.
        let root = dir.join(what);
        let crashes = openstation_app::diag::DiagDirs::new(root.clone()).crashes();
        let tail: Vec<String> = Vec::new();
        let stop = PanicFacts {
            message: "the window stopped on purpose",
            location: "crates/openstation-app/src/ui.rs:12:5",
            thread: "main",
            backtrace: "",
            tail: &tail,
        };
        let info = CrashInfo::of_this_build();
        crash::write_report(&crashes, &stop, &info, 1_798_000_000, 21).unwrap();
        let task = PanicFacts {
            message: "a task stopped",
            thread: "<unnamed>",
            ..stop
        };
        crash::write_report(&crashes, &task, &info, 1_798_000_100, 21).unwrap();
        let mut h = Headless::new(Startup::default());
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            h.frames(2);
            assert!(h.app.automation.state.cell.is_some());
        }
        // WHEN the window starts with that folder ...
        h.offer_crash_reports(root.clone());
        h.frames(2);
        // ... THEN the card says when OpenStation stopped (the stop, not
        // the task's panic) and offers its three buttons.
        assert!(h.crash_card_open(), "{what}");
        let said = openstation_app::i18n::fill(tw(W::CrashCardText), &["2026-12-23 04:26:40"]);
        let texts = h.texts();
        assert!(texts.contains(&said), "{what}: {texts:#?}");
        assert!(!texts.iter().any(|t| t.contains("times since")), "{what}");
        for button in [tw(W::MenuSaveDiagnostics), tw(W::CrashCardShow)] {
            assert!(texts.iter().any(|t| t == button), "{what}: {button}");
        }
        // Show the report: crash.show, its text in a window.
        assert!(h.click_text(tw(W::CrashCardShow)), "{what}");
        assert!(
            h.console_commands()
                .iter()
                .any(|c| c == "crash.show name=crash-1798000000-21.txt"),
            "{what}: {:?}",
            h.console_commands()
        );
        let texts = h.texts();
        assert!(
            texts
                .iter()
                .any(|t| t.contains("message: the window stopped on purpose")),
            "{what}: {texts:#?}"
        );
        // Another OpenStation stops while the card is up: its stop was not
        // offered, so OK must leave it for the next start.
        let later = PanicFacts {
            message: "another window stopped",
            ..stop
        };
        crash::write_report(&crashes, &later, &info, 1_798_000_200, 22).unwrap();
        // OK: the offered stop is seen; the card goes; the report window
        // stays until closed.
        assert!(h.click_text(tw(W::CrashCardOk)), "{what}");
        assert!(!h.crash_card_open(), "{what}");
        let pending = crash::pending_stops(&crashes);
        assert_eq!(pending.len(), 1, "{what}: {pending:?}");
        assert_eq!(pending[0].file, "crash-1798000200-22.txt", "{what}");
        // The next start offers that one; its OK leaves none.
        h.offer_crash_reports(root.clone());
        assert!(h.crash_card_open(), "{what}");
        h.frames(2);
        assert!(h.click_text(tw(W::CrashCardOk)), "{what}");
        assert!(crash::pending_stops(&crashes).is_empty(), "{what}");
        assert!(h.click_text(tw(W::CrashReportClose)), "{what}");
        assert!(
            !h.texts()
                .iter()
                .any(|t| t.contains("message: the window stopped on purpose")),
            "{what}"
        );
        h.offer_crash_reports(root.clone());
        assert!(!h.crash_card_open(), "{what}");
        // Every report stays listed.
        assert_eq!(h.run("crash.list").unwrap().rows.len(), 3, "{what}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A key store for the window that counts its reads, notes which threads
/// asked, and answers only once it is let go (each wait bounded at 10 s,
/// after which the read fails), or fails while broken: a key ring whose
/// unlock dialog nobody answers yet, then a locked one. Its clones share
/// one state, so a test keeps a handle on a store it wrapped in
/// [`ai_core::secrets::Cached`].
#[derive(Default, Clone)]
struct SlowKeys(std::sync::Arc<SlowState>);

#[derive(Default)]
struct SlowState {
    store: ai_core::secrets::MemoryStore,
    gets: std::sync::atomic::AtomicUsize,
    askers: std::sync::Mutex<Vec<std::thread::ThreadId>>,
    open: std::sync::atomic::AtomicBool,
    broken: std::sync::atomic::AtomicBool,
}

impl ai_core::secrets::SecretStore for SlowKeys {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        use std::sync::atomic::Ordering::SeqCst;
        let s = &self.0;
        s.askers.lock().unwrap().push(std::thread::current().id());
        s.gets.fetch_add(1, SeqCst);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !s.open.load(SeqCst) {
            if std::time::Instant::now() > deadline {
                return Err("never let go".to_owned());
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        if s.broken.load(SeqCst) {
            return Err("the key ring is locked".to_owned());
        }
        s.store.get(name)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.0.store.set(name, value)
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        self.0.store.delete(name)
    }
}

/// Frames until the window shows `text` (at most 10 s); whether it did.
fn frames_until(h: &mut Headless, text: &str) -> bool {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !h.texts().iter().any(|t| t == text) {
        if std::time::Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
        h.frames(1);
    }
    true
}

/// REL-c3, with the demo station and with an opened backup, with a store
/// asked each time (Windows' Credential Manager) and one that remembers its
/// answers ([`ai_core::secrets::Cached`], macOS and Linux): Preferences, AI
/// providers never ask the key store on the window's thread (on macOS and
/// Linux each read starts a program that may wait for the key ring's unlock
/// dialog; Windows takes the same path). The row says "checking the key
/// store" until a read on another thread answers. A read that failed is not
/// started again on any frame: only when Preferences opens again, or after
/// a key is kept or forgotten through the engine. One read at a time: the
/// start's read is Preferences' first, a reopening waits for the read still
/// running, and so does a key change. A remembering store is not asked
/// again for what it knows.
#[test]
fn preferences_read_the_key_store_off_the_window_thread_for_every_source() {
    use ai_core::secrets::{Cached, SecretStore, key_name};
    use openstation_app::i18n::{WorkText as W, tw};
    use std::sync::Arc;
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::{Duration, Instant};
    let dir = scratch("key-rows");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let window = std::thread::current().id();
    for (cached, with_backup) in [(false, false), (false, true), (true, false), (true, true)] {
        let what = format!("remembering store: {cached}, backup open: {with_backup}");
        // GIVEN the window with a provider whose key is kept in a store that
        // does not answer yet.
        let slow = SlowKeys::default();
        let cache = cached.then(|| Arc::new(Cached::new(slow.clone())));
        let store: Arc<dyn SecretStore> = match &cache {
            Some(c) => c.clone(),
            None => Arc::new(slow.clone()),
        };
        let keys = &slow.0;
        let gets = || keys.gets.load(SeqCst);
        let wait_gets = |n: usize| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while gets() < n && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let shows = |h: &Headless, word: W| h.texts().iter().any(|t| t == tw(word));
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 6000.0));
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        h.use_key_store(store);
        h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9")
            .unwrap();
        // A made-up key, put straight into the store.
        keys.store
            .set(&key_name("anthropic"), "osk-keyrows-1a2b3c4d5e6f-made-up")
            .unwrap();
        // The start's read ("Use the assistant" on) is running.
        h.prime_keys();
        wait_gets(1);
        assert_eq!(gets(), 1, "{what}");
        // WHEN Preferences opens, THEN the frames go on while the store is
        // silent, the row says it is checking, and the start's read is the
        // only one.
        h.show_ai_preferences(None);
        let started = Instant::now();
        h.frames(20);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{what}: the window waited for the key store"
        );
        assert!(shows(&h, W::AiPrefKeyChecking), "{what}: {:#?}", h.texts());
        assert_eq!(gets(), 1, "{what}: a second read beside the start's");
        // WHEN Preferences closes and opens again while that read runs, THEN
        // no second read starts.
        h.close_preferences();
        h.frames(2);
        h.show_ai_preferences(None);
        h.frames(20);
        assert!(shows(&h, W::AiPrefKeyChecking), "{what}");
        assert_eq!(gets(), 1, "{what}: a reopening started a second read");
        // WHEN the store answers that the key ring is locked, THEN the row
        // says the store could not be read ...
        keys.broken.store(true, SeqCst);
        keys.open.store(true, SeqCst);
        assert!(frames_until(&mut h, tw(W::AiPrefKeyUnread)), "{what}");
        // ... and no frame asks again.
        h.frames(60);
        assert_eq!(
            gets(),
            1,
            "{what}: a failed read was tried again on a frame"
        );
        // WHEN Preferences closes and opens again (the unlock dialog not
        // answered yet), THEN it is asked once more, and the row says it is
        // checking while that read runs (also where the store remembers the
        // failure).
        h.close_preferences();
        h.frames(2);
        keys.open.store(false, SeqCst);
        keys.broken.store(false, SeqCst);
        h.show_ai_preferences(None);
        h.frames(2);
        wait_gets(2);
        h.frames(10);
        assert!(shows(&h, W::AiPrefKeyChecking), "{what}: {:#?}", h.texts());
        assert_eq!(gets(), 2, "{what}");
        // WHEN the key ring is unlocked, THEN the row says the key is kept.
        keys.open.store(true, SeqCst);
        assert!(frames_until(&mut h, tw(W::AiPrefKeyKept)), "{what}");
        h.frames(30);
        assert_eq!(gets(), 2, "{what}");
        // WHEN Preferences opens again, THEN a store that remembers is not
        // asked; one that does not is asked once.
        h.close_preferences();
        h.frames(2);
        h.show_ai_preferences(None);
        let after_reopen = if cached { 2 } else { 3 };
        wait_gets(after_reopen);
        assert!(frames_until(&mut h, tw(W::AiPrefKeyKept)), "{what}");
        h.frames(30);
        assert_eq!(gets(), after_reopen, "{what}");
        // GIVEN a read running when Preferences opens (the remembering store
        // made to forget, as after keys changed outside OpenStation) ...
        keys.open.store(false, SeqCst);
        if let Some(c) = &cache {
            c.forget_all();
        }
        h.close_preferences();
        h.frames(2);
        h.show_ai_preferences(None);
        h.frames(2);
        wait_gets(after_reopen + 1);
        h.frames(10);
        assert_eq!(gets(), after_reopen + 1, "{what}");
        // WHEN the key is forgotten through the engine (the Command line)
        // meanwhile, THEN no second read starts while the first runs ...
        h.run("ai.key provider=anthropic key=").unwrap();
        h.frames(30);
        assert_eq!(
            gets(),
            after_reopen + 1,
            "{what}: a key change started a second read beside the running one"
        );
        // The key is forgotten in the background, after the read that runs
        // (REL-c3b: no write of the key store beside a read of it).
        assert!(
            keys.store.get(&key_name("anthropic")).unwrap().is_some(),
            "{what}: the key was forgotten beside a running read"
        );
        // ... and once it ends, the row follows the change: a store that
        // remembers knows it, one that does not is asked once more.
        keys.open.store(true, SeqCst);
        assert!(frames_until(&mut h, tw(W::AiPrefNoKey)), "{what}");
        h.frames(30);
        let at_end = after_reopen + if cached { 1 } else { 2 };
        assert_eq!(gets(), at_end, "{what}");
        // The window's own thread never asked the store.
        assert!(
            !keys.askers.lock().unwrap().contains(&window),
            "{what}: the window asked the key store on its own thread"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A key store whose writes and deletes wait until the test lets each one
/// go (one message on a channel; each wait bounded at 10 s, after which
/// the write fails), noting which threads wrote and how many writes ran at
/// once: a key ring whose unlock dialog nobody has answered yet. Reads
/// answer at once.
#[derive(Clone)]
struct GatedKeys(std::sync::Arc<GatedState>);

struct GatedState {
    store: ai_core::secrets::MemoryStore,
    go: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    writers: std::sync::Mutex<Vec<std::thread::ThreadId>>,
    /// Writes and deletes started.
    started: std::sync::atomic::AtomicUsize,
    /// In a write now, and the most at once.
    now: std::sync::atomic::AtomicUsize,
    most: std::sync::atomic::AtomicUsize,
    /// While set, reads wait until it is cleared (at most 10 s): a read
    /// of the store still running (REL-c3b's Cancel step).
    hold_reads: std::sync::atomic::AtomicBool,
}

impl GatedKeys {
    fn new(go: std::sync::mpsc::Receiver<()>) -> Self {
        Self(std::sync::Arc::new(GatedState {
            store: ai_core::secrets::MemoryStore::default(),
            go: std::sync::Mutex::new(go),
            writers: std::sync::Mutex::default(),
            started: std::sync::atomic::AtomicUsize::new(0),
            now: std::sync::atomic::AtomicUsize::new(0),
            most: std::sync::atomic::AtomicUsize::new(0),
            hold_reads: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    fn started(&self) -> usize {
        self.0.started.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Wait for the test's word, counted as a write running.
    fn wait_turn(&self) -> Result<(), String> {
        use std::sync::atomic::Ordering::SeqCst;
        let s = &self.0;
        s.writers.lock().unwrap().push(std::thread::current().id());
        let now = s.now.fetch_add(1, SeqCst) + 1;
        s.most.fetch_max(now, SeqCst);
        s.started.fetch_add(1, SeqCst);
        let told =
            s.go.lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(10));
        s.now.fetch_sub(1, SeqCst);
        told.map_err(|_| "never let go".to_owned())
    }
}

impl ai_core::secrets::SecretStore for GatedKeys {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while self.0.hold_reads.load(std::sync::atomic::Ordering::SeqCst)
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        self.0.store.get(name)
    }
    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.wait_turn()?;
        self.0.store.set(name, value)
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        self.wait_turn()?;
        self.0.store.delete(name)
    }
}

/// REL-c3b, with the demo station and with an opened backup, with a store
/// asked each time (Windows' Credential Manager) and one that remembers
/// its answers (macOS and Linux): keeping or forgetting a key never waits
/// for the key store on the window's thread. Keep the key in Preferences
/// and `ai.key` in the Command line run in the background: the frames go
/// on while the store waits (for its unlock dialog, say), the row says the
/// key is being kept, a second `ai.key` waits for the first (never two
/// writes at once), and the row shows the key kept when it has ended.
/// Remove forgets the key the same way.
#[test]
fn keeping_a_key_runs_off_the_window_thread_for_every_source() {
    use ai_core::secrets::{Cached, SecretStore, key_name};
    use openstation_app::i18n::{WorkText as W, tw};
    use std::sync::Arc;
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::{Duration, Instant};
    let dir = scratch("key-writes");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    let window = std::thread::current().id();
    let first = "osk-gated-first-1a2b3c4d5e6f-made-up";
    let second = "osk-gated-second-6f5e4d3c2b1a-made-up";
    for (cached, with_backup) in [(false, false), (false, true), (true, false), (true, true)] {
        let what = format!("remembering store: {cached}, backup open: {with_backup}");
        // GIVEN the window with a provider without a key, and a key store
        // whose writes wait for the test.
        let (go, turns) = std::sync::mpsc::channel();
        let gated = GatedKeys::new(turns);
        let store: Arc<dyn SecretStore> = if cached {
            Arc::new(Cached::new(gated.clone()))
        } else {
            Arc::new(gated.clone())
        };
        let shows = |h: &Headless, word: W| h.texts().iter().any(|t| t == tw(word));
        // Frames until the store has seen `n` writes (at most 10 s).
        let frames_until_writes = |h: &mut Headless, n: usize| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while gated.started() < n && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
                h.frames(1);
            }
            gated.started() == n
        };
        let mut h = Headless::new(Startup::default());
        h.set_size(eframe::egui::vec2(1280.0, 6000.0));
        h.frames(2);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            assert!(h.app.automation.state.cell.is_some());
        }
        h.use_key_store(store.clone());
        h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9")
            .unwrap();

        // WHEN ai.key is typed while Preferences' first read of the store
        // still runs, and Cancel is pressed in the status bar while the
        // task waits for that read, THEN the store is never asked to write,
        // no key change is counted, and the status bar and the Command line
        // say it was cancelled (the log line: tests/diagnostics.rs).
        gated.0.hold_reads.store(true, SeqCst);
        h.show_ai_preferences(None);
        assert!(frames_until(&mut h, tw(W::AiPrefKeyChecking)), "{what}");
        let counted = h.key_writes();
        h.type_line_without_waiting("ai.key provider=anthropic key=osk-cancelled-0a1b2c-made-up");
        h.frames(5);
        assert!(h.task_running("Keeping the key of anthropic"), "{what}");
        assert!(h.click_text(tw(W::TaskCancel)), "{what}: {:#?}", h.texts());
        assert!(h.settle(), "{what}: the cancelled task never ended");
        assert_eq!(gated.started(), 0, "{what}: the store was asked");
        assert_eq!(h.key_writes(), counted, "{what}: a key change counted");
        assert_eq!(
            h.status(),
            "Keeping the key of anthropic: cancelled before the key store was asked; nothing changed",
            "{what}"
        );
        gated.0.hold_reads.store(false, SeqCst);
        assert!(frames_until(&mut h, tw(W::AiPrefNoKey)), "{what}");

        // WHEN a key is typed into the key field and Keep the key clicked.
        let field = h.text_centres(tw(W::AiPrefKey));
        assert_eq!(field.len(), 1, "{what}: the key field's hint");
        h.click_at(field[0]);
        h.type_text(first);
        assert!(h.click_text(tw(W::AiPrefKeySave)), "{what}");
        assert!(frames_until_writes(&mut h, 1), "{what}: never asked");
        // THEN the frames go on while the store waits, the window's thread
        // did not ask it, and the row says the key is being kept.
        let started = Instant::now();
        h.frames(20);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{what}: the window waited for the key store"
        );
        assert!(shows(&h, W::AiPrefKeyKeeping), "{what}: {:#?}", h.texts());
        assert!(h.task_running("Keeping the key of anthropic"), "{what}");
        assert!(!gated.0.writers.lock().unwrap().contains(&window), "{what}");

        // WHEN ai.key is typed in the Command line while the first runs,
        // THEN it waits for it: no second write beside the first.
        h.type_line_without_waiting(&format!("ai.key provider=anthropic key={second}"));
        h.frames(20);
        assert_eq!(gated.started(), 1, "{what}: two writes at once");
        // WHEN the store keeps the first, THEN the second starts (and the
        // row says it is being kept again).
        go.send(()).unwrap();
        assert!(
            frames_until_writes(&mut h, 2),
            "{what}: the second never ran"
        );
        h.frames(2);
        assert!(shows(&h, W::AiPrefKeyKeeping), "{what}");
        assert_eq!(
            store.get(&key_name("anthropic")).unwrap().as_deref(),
            Some(first),
            "{what}"
        );
        // WHEN the store keeps the second, THEN the row shows the key kept,
        // the newer key is the one kept, and the Command line shows both
        // calls, the key hidden.
        go.send(()).unwrap();
        assert!(frames_until(&mut h, tw(W::AiPrefKeyKept)), "{what}");
        assert!(h.settle(), "{what}");
        assert_eq!(
            store.get(&key_name("anthropic")).unwrap().as_deref(),
            Some(second),
            "{what}"
        );
        assert_eq!(gated.0.most.load(SeqCst), 1, "{what}: two writes at once");
        let keys = h
            .console_commands()
            .into_iter()
            .filter(|c| c.starts_with("ai.key"))
            .collect::<Vec<_>>();
        // The cancelled call first, then the two kept.
        assert_eq!(keys, ["ai.key provider=anthropic key=••••"; 3], "{what}");
        assert_eq!(
            h.status(),
            "the key of anthropic is kept in memory (this run only)"
        );

        // WHEN Remove is clicked, THEN the key is forgotten in the
        // background as well, and the row says so while the store waits.
        assert!(h.click_text(tw(W::AiPrefRemove)), "{what}");
        assert!(frames_until_writes(&mut h, 3), "{what}: never asked");
        h.frames(5);
        assert!(
            shows(&h, W::AiPrefKeyForgetting),
            "{what}: {:#?}",
            h.texts()
        );
        assert!(h.task_running("Removing the provider anthropic"), "{what}");
        go.send(()).unwrap();
        assert!(frames_until(&mut h, tw(W::AiPrefNone)), "{what}");
        assert_eq!(store.get(&key_name("anthropic")).unwrap(), None, "{what}");
        assert_eq!(
            h.run("ai.provider.list").unwrap().message,
            "0 provider(s)",
            "{what}"
        );

        // WHEN the local API keeps a key and lists the providers in one
        // request, THEN the answer waits for the key store, and the listing
        // runs after the key is kept.
        h.run("ai.provider.add preset=anthropic url=http://127.0.0.1:9")
            .unwrap();
        let answer = h.api_request(&format!(
            "ai.key provider=anthropic key={first}; ai.provider.list"
        ));
        assert!(frames_until_writes(&mut h, 4), "{what}: never asked");
        h.frames(10);
        assert!(
            answer.try_recv().is_err(),
            "{what}: answered before the store"
        );
        go.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let json = loop {
            if let Ok(json) = answer.try_recv() {
                break json;
            }
            assert!(Instant::now() < deadline, "{what}: no answer");
            std::thread::sleep(Duration::from_millis(2));
            h.frames(1);
        };
        assert!(json.contains("\"ok\":true"), "{what}: {json}");
        assert!(
            json.contains("anthropic") && json.contains("key kept"),
            "{what}: {json}"
        );
        assert!(!json.contains(first), "{what}: the key in the answer");

        // The window's own thread never wrote to the store.
        assert!(
            !gated.0.writers.lock().unwrap().contains(&window),
            "{what}: the window wrote to the key store on its own thread"
        );
        assert_eq!(gated.started(), 4, "{what}");
        assert_eq!(gated.0.most.load(SeqCst), 1, "{what}: two writes at once");

        // WHEN a Command-line ai.key waits on the store and two local-API
        // requests keep a key meanwhile (they do not wait in the Command
        // line's queue), THEN the store is asked one write at a time and in
        // the order the calls came: the Command line's, then the first
        // request's, then the second's, so the newest key is the one kept;
        // each request is answered once its own write has ended.
        let line = [
            "osk-line-one-a1b2c3d4-made-up",
            "osk-line-two-e5f6a7b8-made-up",
            "osk-line-three-c9d0e1f2-made-up",
        ];
        h.type_line_without_waiting(&format!("ai.key provider=anthropic key={}", line[0]));
        assert!(frames_until_writes(&mut h, 5), "{what}: never asked");
        let answers = [
            h.api_request(&format!("ai.key provider=anthropic key={}", line[1])),
            h.api_request(&format!("ai.key provider=anthropic key={}", line[2])),
        ];
        h.frames(20);
        assert_eq!(gated.started(), 5, "{what}: two writes at once");
        for (n, key) in line.iter().enumerate() {
            go.send(()).unwrap();
            if n + 1 < line.len() {
                // The next write starts once this one has been kept.
                assert!(
                    frames_until_writes(&mut h, 6 + n),
                    "{what}: write {} never ran",
                    n + 2
                );
            } else {
                assert!(h.settle(), "{what}");
            }
            assert_eq!(
                store.get(&key_name("anthropic")).unwrap().as_deref(),
                Some(*key),
                "{what}: write {} out of turn",
                n + 1
            );
        }
        for answer in &answers {
            let deadline = Instant::now() + Duration::from_secs(10);
            let json = loop {
                if let Ok(json) = answer.try_recv() {
                    break json;
                }
                assert!(Instant::now() < deadline, "{what}: no answer");
                std::thread::sleep(Duration::from_millis(2));
                h.frames(1);
            };
            assert!(json.contains("\"ok\":true"), "{what}: {json}");
            assert!(line.iter().all(|k| !json.contains(k)), "{what}: {json}");
        }
        assert_eq!(gated.started(), 7, "{what}");
        assert_eq!(gated.0.most.load(SeqCst), 1, "{what}: two writes at once");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// An extension run in the window (M8-4a2-1), with the demo station and with
/// a backup open: `ext.run` goes to the background (the window's frames go
/// on while the extension works), the extension's edit reaches the live
/// station through the window's thread as one undo step, the Command line
/// shows the extension's answer, and Cancel in the status bar ends a hang.
/// Needs a Python as `tests/ext_runtime.rs` does (`OPENSTATION_PYTHON`, else
/// `python` on PATH; `OPENSTATION_TEST_SKIP_PYTHON=1` skips it and says so).
#[test]
fn an_extension_runs_in_the_background_on_the_live_station_for_every_source() {
    use std::time::{Duration, Instant};
    let resolved = |program: &str| -> Option<PathBuf> {
        let out = std::process::Command::new(program)
            .args(["-c", "import sys; print(sys.executable)"])
            .output()
            .ok()?;
        let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        (out.status.success() && p.is_file()).then_some(p)
    };
    let python = std::env::var_os("OPENSTATION_PYTHON")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .or_else(|| resolved("python"))
        .or_else(|| resolved("python3"));
    let Some(python) = python else {
        assert!(
            std::env::var("OPENSTATION_TEST_SKIP_PYTHON").as_deref() == Ok("1"),
            "this test needs Python 3.10 or newer: set OPENSTATION_PYTHON, or put python on PATH \
             (OPENSTATION_TEST_SKIP_PYTHON=1 skips it)"
        );
        return;
    };
    let dir = scratch("ext-window");
    let paths = openstation_app::ext::ExtPaths::temp(&dir);
    std::fs::create_dir_all(&paths.extensions).unwrap();
    std::fs::write(
        paths.extensions.join("demo.py"),
        "# /// script\n# dependencies = []\n# [tool.openstation]\n# access = \"edit\"\n# ///\n\
         import time\nfrom openstation import command, station\n\n\
         @command\ndef flip():\n    \"\"\"Flip every target.\"\"\"\n    \
         station.run('target.flip targets=@all')\n    return 'flipped by the extension'\n\n\
         @command(edits=False)\ndef hang():\n    \"\"\"Never end.\"\"\"\n    while True:\n        \
         time.sleep(0.05)\n",
    )
    .unwrap();
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    for with_backup in [false, true] {
        let what = if with_backup { "backup" } else { "station" };
        let mut h = Headless::new(Startup::default());
        h.use_ext_sandbox(openstation_app::ext::Sandbox {
            paths: paths.clone(),
            env: std::collections::BTreeMap::from([(
                "OPENSTATION_PYTHON".to_owned(),
                python.display().to_string(),
            )]),
        });
        h.frames(3);
        if with_backup {
            h.run(&format!("open path=\"{}\"", backup.display()))
                .unwrap();
            h.frames(2);
            assert!(h.app.automation.state.cell.is_some(), "{what}");
        }
        h.run("dev.enable on=true").unwrap();
        let undo = h.app.automation.state.journal.undo_len();
        // WHEN the run is typed, THEN it is a background task at once ...
        h.type_line_without_waiting("ext.run line=x.demo.flip");
        assert!(
            h.task_running("Extension: ext.run"),
            "{what}: {}",
            h.status()
        );
        // ... AND its edit reaches the live station, one undo step, its
        // answer shown.
        assert!(h.settle(), "{what}: the run never ended");
        assert_eq!(h.status(), "flipped by the extension", "{what}");
        assert_eq!(
            h.app.automation.state.journal.undo_len(),
            undo + 1,
            "{what}"
        );
        assert!(
            h.console_lines()
                .iter()
                .any(|l| l.contains("flipped by the extension")),
            "{what}: {:?}",
            h.console_lines()
        );
        // WHEN a hang is cancelled in the status bar, THEN the run ends
        // within four seconds and the station is as it was.
        let undo = h.app.automation.state.journal.undo_len();
        h.type_line_without_waiting("ext.run line=x.demo.hang");
        h.frames(3);
        assert!(
            h.click_text(openstation_app::i18n::tw(
                openstation_app::i18n::WorkText::TaskCancel
            )),
            "{what}"
        );
        let pressed = Instant::now();
        assert!(h.settle(), "{what}: the cancelled run never ended");
        assert!(
            pressed.elapsed() < Duration::from_secs(4),
            "{what}: {:?}",
            pressed.elapsed()
        );
        assert_eq!(h.status(), openstation_app::api::RUN_CANCELLED, "{what}");
        assert_eq!(h.app.automation.state.journal.undo_len(), undo, "{what}");
        if let Some(host) = h.app.automation.ext.take() {
            host.stop_all();
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
