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

/// Every import is timed (M2-b1): the window's own import records its read
/// and add phases, and without a renderer it settles as not drawn.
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
    // THEN the next frame settles the load: read and add timed, no draw
    // phase and no total without a renderer.
    h.frames(1);
    let load = h.app.automation.perf.last_import.clone().expect("timed");
    assert_eq!(load.what, "small_torus.glb");
    assert_eq!((load.triangles, load.vertices), (1152, 576));
    let phases: Vec<&str> = load.phases.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(phases, ["read", "add"]);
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
