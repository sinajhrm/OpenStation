//! E2E scenario suite (`docs/testing.md`): drives the real application
//! through the `automation-api` trait object — the same facade a CI
//! harness would hold — and asserts over domain state only. One test per
//! scenario file in `e2e/scenarios/`; test names carry the scenario id.
//!
//! GIVEN-state files are produced with the same public functions the UI
//! toolbar buttons call (`archive::save_file`, `archive::export_package`),
//! then everything observable goes through [`AutomationHook`].

#![allow(clippy::unwrap_used, clippy::panic)]

use automation_api::{
    AutomationHook, EntityId, JointValues, Probe, ProbeValue, SimulationRequest, StationOp,
};
use openstation_app::archive;
use openstation_app::hook::AppAutomation;
use openstation_app::state::AppState;
use std::path::PathBuf;

/// A fresh, empty scratch directory unique to this test.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("openstation-e2e-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The application behind the facade, as the harness holds it.
fn app() -> Box<dyn AutomationHook> {
    Box::new(AppAutomation::new(AppState::demo()))
}

fn entity_names(app: &dyn AutomationHook) -> Vec<String> {
    let ProbeValue::Entities(list) = app.probe(&Probe::EntityList).unwrap() else {
        panic!("EntityList answered with the wrong variant");
    };
    list.into_iter().map(|e| e.0).collect()
}

fn world_translation(app: &dyn AutomationHook, name: &str) -> [f64; 3] {
    let ProbeValue::Pose(pose) = app
        .probe(&Probe::EntityPose(EntityId(name.to_owned())))
        .unwrap()
    else {
        panic!("EntityPose answered with the wrong variant");
    };
    pose.translation_mm
}

fn joints_deg(app: &dyn AutomationHook, name: &str) -> Vec<f64> {
    let ProbeValue::Joints(j) = app
        .probe(&Probe::JointState(EntityId(name.to_owned())))
        .unwrap()
    else {
        panic!("JointState answered with the wrong variant");
    };
    j.0
}

fn simulate_main(app: &mut dyn AutomationHook) -> automation_api::SimulationReport {
    app.simulate(&SimulationRequest {
        entry: "main".to_owned(),
        timeout_s: 30.0,
    })
    .unwrap()
}

/// The committed synthetic STEP plate (`e2e/samples/plasma-plate.step`).
fn sample_step_plate() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../e2e/samples/plasma-plate.step")
}

#[test]
fn sc_m2_03_targets_snap_exactly_to_step_hole_centres() {
    use glam::{DQuat, DVec2, DVec3};
    use openstation_app::state::ClickTool;
    use station_model::scene::Pose;
    use viewport::camera::ViewPreset;
    use viewport::snap::SnapMode;

    let plate = station_model::step::sample::plasma_plate();
    let mut app = AppAutomation::new(AppState::demo());

    // GIVEN the plate imported from its STEP file and placed on the table,
    // the robot jogged out of the view (the UI's import, placement and
    // jog controls call these functions).
    let part = app.state.import_path(&sample_step_plate()).unwrap();
    assert_eq!(part.circles, 8);
    assert!(part.notes.is_empty(), "{:?}", part.notes);
    let at = DVec3::new(1450.0, 100.0, 720.0);
    assert!(
        app.state
            .set_object_pose(part.id, Pose::from_translation(at))
    );
    app.state.set_robot_joint(0, -std::f64::consts::FRAC_PI_2);

    // WHEN a target is placed beside each hole with the circle-centre snap,
    // clicking through the top view as a user would.
    app.state.snap_mode = SnapMode::CircleCentre;
    app.state.tool = ClickTool::PlaceTarget;
    let size = DVec2::new(1280.0, 800.0);
    app.state.camera.set_preset(ViewPreset::Top);
    let bounds = app.state.station.world_bounds(part.id).unwrap();
    app.state.camera.fit(bounds, size.x / size.y);
    let mut placed = Vec::new();
    for &(cx, cy, dia) in &plate.holes {
        let beside = at + DVec3::new(cx + dia / 2.0 + 4.0, cy, plate.thickness);
        let pixel = app.state.camera.project(beside, size).unwrap();
        let t = app.state.click_place_target(pixel, size).unwrap();
        placed.push((t.name, at + DVec3::new(cx, cy, plate.thickness)));
    }

    // THEN each target equals its CAD hole centre to the last bit and
    // approaches down the hole's axis (tool Z into the plate).
    let hook: &dyn AutomationHook = &app;
    for (name, centre) in &placed {
        let ProbeValue::Pose(p) = hook
            .probe(&Probe::EntityPose(EntityId(name.clone())))
            .unwrap()
        else {
            panic!("EntityPose answered with the wrong variant");
        };
        assert_eq!(p.translation_mm, centre.to_array(), "{name}");
        // A station target is the tool frame, as a robtarget is: the
        // tool's Z goes down the hole's axis into the plate.
        let [w, x, y, z] = p.rotation_wxyz;
        let tool = DQuat::from_xyzw(x, y, z, w);
        let tool_z = tool * DVec3::Z;
        assert!((tool_z - DVec3::NEG_Z).length() < 1e-12, "{name}: {tool_z}");
    }
    assert_eq!(placed.len(), 4);
}

fn display_of(app: &dyn AutomationHook, name: &str) -> automation_api::DisplayReport {
    let ProbeValue::Display(report) = app
        .probe(&Probe::Display(EntityId(name.to_owned())))
        .unwrap()
    else {
        panic!("Display answered with the wrong variant");
    };
    report
}

fn global_display(app: &dyn AutomationHook) -> Option<automation_api::DisplayStyle> {
    let ProbeValue::GlobalDisplay(mode) = app.probe(&Probe::GlobalDisplay).unwrap() else {
        panic!("GlobalDisplay answered with the wrong variant");
    };
    mode
}

fn set_display(app: &mut dyn AutomationHook, name: &str, change: automation_api::DisplayChange) {
    app.perform(StationOp::SetDisplay {
        id: EntityId(name.to_owned()),
        change,
    })
    .unwrap();
}

/// SetSnapMode, then PlaceTargetOnRay straight down from z = 5000 mm at
/// world (x, y).
fn place_from_above(
    app: &mut dyn AutomationHook,
    snap: automation_api::SnapStyle,
    name: &str,
    x: f64,
    y: f64,
) {
    app.perform(StationOp::SetSnapMode { mode: snap }).unwrap();
    app.perform(StationOp::PlaceTargetOnRay {
        name: Some(name.to_owned()),
        origin_mm: [x, y, 5000.0],
        direction: [0.0, 0.0, -1.0],
    })
    .unwrap();
}

#[test]
fn sc_m2_13_display_modes_toggle_and_three_snaps_give_exact_poses() {
    use automation_api::{DisplayChange, DisplayStyle, DrawnAs, SnapStyle};
    use glam::{DQuat, DVec2, DVec3};
    use openstation_app::api::{self, Call, Ctx};
    use openstation_app::state::ClickTool;
    use viewport::camera::ViewPreset;

    // What each mode draws for a part that is neither selected nor under
    // the pointer.
    let nothing = DrawnAs {
        hidden: false,
        fill: false,
        edges: false,
        points: false,
        bounding_box: false,
        transparent: false,
    };
    let modes = [
        (
            DisplayStyle::Shaded,
            DrawnAs {
                fill: true,
                ..nothing
            },
        ),
        (
            DisplayStyle::ShadedEdges,
            DrawnAs {
                fill: true,
                edges: true,
                ..nothing
            },
        ),
        (
            DisplayStyle::Wireframe,
            DrawnAs {
                edges: true,
                ..nothing
            },
        ),
        (
            DisplayStyle::Points,
            DrawnAs {
                points: true,
                ..nothing
            },
        ),
        (
            DisplayStyle::BoundingBox,
            DrawnAs {
                bounding_box: true,
                ..nothing
            },
        ),
    ];
    let drawn_in = |style: DisplayStyle| {
        modes
            .iter()
            .find(|(s, _)| *s == style)
            .map(|(_, d)| *d)
            .unwrap()
    };

    // GIVEN the demo station saved to a file and loaded through the hook,
    // the robot jogged aside so that nothing is between a ray from above
    // and the plate.
    let dir = scratch("sc-m2-13");
    let path = dir.join("demo.ostation");
    archive::save_file(&AppState::demo(), &path).unwrap();
    let mut app = AppAutomation::default();
    app.load_station(&path).unwrap();
    app.perform(StationOp::SetJointValues {
        id: EntityId("IRB4600".to_owned()),
        joints: JointValues(vec![-90.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    })
    .unwrap();
    let plate_at_first = display_of(&app, "Plate");
    let table_at_first = display_of(&app, "Table");
    assert_eq!(plate_at_first.own_mode, DisplayStyle::Shaded);
    assert_eq!(table_at_first.own_mode, DisplayStyle::Shaded);
    assert_eq!(global_display(&app), None);

    // WHEN the plate takes each display mode of its own
    // THEN it reports that mode as its own and as drawn, with what the
    // renderer is told to draw; the table stays as it was.
    for (mode, drawn) in modes {
        set_display(&mut app, "Plate", DisplayChange::Mode(mode));
        let plate = display_of(&app, "Plate");
        assert_eq!(plate.own_mode, mode);
        assert_eq!(plate.effective_mode, mode);
        assert_eq!(plate.drawn, drawn, "{mode:?}");
        assert_eq!(display_of(&app, "Table"), table_at_first, "{mode:?}");
    }

    // WHEN a global mode is set, each in turn
    // THEN the plate and the table are both drawn in it and keep their own
    // modes; without one they are drawn in their own again.
    set_display(
        &mut app,
        "Plate",
        DisplayChange::Mode(DisplayStyle::Wireframe),
    );
    for (mode, drawn) in modes {
        app.perform(StationOp::SetGlobalDisplay { mode: Some(mode) })
            .unwrap();
        assert_eq!(global_display(&app), Some(mode));
        let plate = display_of(&app, "Plate");
        let table = display_of(&app, "Table");
        assert_eq!(plate.effective_mode, mode);
        assert_eq!(table.effective_mode, mode);
        assert_eq!(plate.own_mode, DisplayStyle::Wireframe, "{mode:?}");
        assert_eq!(table.own_mode, DisplayStyle::Shaded, "{mode:?}");
        assert_eq!(plate.drawn, drawn, "{mode:?}");
        assert_eq!(table.drawn, drawn, "{mode:?}");
    }
    app.perform(StationOp::SetGlobalDisplay { mode: None })
        .unwrap();
    assert_eq!(global_display(&app), None);
    let plate = display_of(&app, "Plate");
    assert_eq!(plate.effective_mode, DisplayStyle::Wireframe);
    assert_eq!(plate.drawn, drawn_in(DisplayStyle::Wireframe));
    assert_eq!(display_of(&app, "Table"), table_at_first);
    set_display(&mut app, "Plate", DisplayChange::Mode(DisplayStyle::Shaded));
    assert_eq!(display_of(&app, "Plate"), plate_at_first);

    // WHEN the plate is hidden
    // THEN nothing is drawn for it, and a free target cast at its middle
    // lands on the table under it (z = 720): what is hidden is not hit.
    set_display(&mut app, "Plate", DisplayChange::Visible(false));
    let hidden = display_of(&app, "Plate");
    assert!(!hidden.visible);
    assert_eq!(
        hidden.drawn,
        DrawnAs {
            hidden: true,
            ..nothing
        }
    );
    place_from_above(&mut app, SnapStyle::Free, "pUnder", 1600.0, 0.0);
    let under = DVec3::from_array(world_translation(&app, "pUnder"));
    assert!(
        (under - DVec3::new(1600.0, 0.0, 720.0)).length() < 1e-9,
        "{under}"
    );
    set_display(&mut app, "Plate", DisplayChange::Visible(true));
    assert_eq!(display_of(&app, "Plate"), plate_at_first);

    // WHEN its opacity is 0.5, and its colour is changed
    // THEN it is drawn see-through, and both read back exactly.
    set_display(&mut app, "Plate", DisplayChange::Opacity(0.5));
    let glassy = display_of(&app, "Plate");
    assert_eq!(glassy.opacity, 0.5);
    assert_eq!(
        glassy.drawn,
        DrawnAs {
            transparent: true,
            ..drawn_in(DisplayStyle::Shaded)
        }
    );
    set_display(&mut app, "Plate", DisplayChange::Opacity(1.0));
    set_display(
        &mut app,
        "Plate",
        DisplayChange::ColorRgbLinear([0.25, 0.5, 0.75]),
    );
    assert_eq!(
        display_of(&app, "Plate").color_rgb_linear,
        [0.25, 0.5, 0.75]
    );
    set_display(
        &mut app,
        "Plate",
        DisplayChange::ColorRgbLinear(plate_at_first.color_rgb_linear),
    );
    assert_eq!(display_of(&app, "Plate"), plate_at_first);

    // WHEN three targets are placed on the plate's top face (300 x 200 at
    // z = 730, corner at world (1450, -100)) with three snap modes
    // THEN each is where its snap mode puts it. Vertex: the corner nearest
    // local (20, 15). Edge midpoint: local (100, 60) is 60 mm from the
    // y = 0 edge of the outline and 5.5 mm from the diagonal the mesh
    // splits the face along, so the midpoint is the edge's, (150, 0), not
    // the diagonal's. Face origin: the face's centre.
    let rays = [
        (SnapStyle::Vertex, "pVertex", 1470.0, -85.0),
        (SnapStyle::EdgeMidpoint, "pEdge", 1550.0, -40.0),
        (SnapStyle::FaceOrigin, "pFace", 1700.0, 50.0),
    ];
    for (snap, name, x, y) in rays {
        place_from_above(&mut app, snap, name, x, y);
    }
    // Exact to the last bit: a corner, and half of a whole number.
    assert_eq!(world_translation(&app, "pVertex"), [1450.0, -100.0, 730.0]);
    assert_eq!(world_translation(&app, "pEdge"), [1600.0, -100.0, 730.0]);
    // The centre is a mean of the face's triangles: within 1e-9 mm.
    let face = DVec3::from_array(world_translation(&app, "pFace"));
    assert!(
        (face - DVec3::new(1600.0, 0.0, 730.0)).length() < 1e-9,
        "{face}"
    );
    // Each target is the tool's frame: Z into the plate, X along world X.
    let tool_axes = |app: &dyn AutomationHook, name: &str| {
        let ProbeValue::Pose(p) = app
            .probe(&Probe::EntityPose(EntityId(name.to_owned())))
            .unwrap()
        else {
            panic!("EntityPose answered with the wrong variant");
        };
        let [w, x, y, z] = p.rotation_wxyz;
        let q = DQuat::from_xyzw(x, y, z, w);
        (q * DVec3::X, q * DVec3::Z)
    };
    for (_, name, _, _) in rays {
        let (tool_x, tool_z) = tool_axes(&app, name);
        assert!((tool_z - DVec3::NEG_Z).length() < 1e-12, "{name}: {tool_z}");
        assert!((tool_x - DVec3::X).length() < 1e-12, "{name}: {tool_x}");
    }

    // AND a click with the Place tool on the pixel each ray point projects
    // to, through the fitted Top view, gives the identical pose: the click
    // and the hook's ray share everything after the ray. (The one step
    // that reaches past the hook: it has no pixels.)
    let size = DVec2::new(1280.0, 800.0);
    app.state.tool = ClickTool::PlaceTarget;
    app.state.camera.set_preset(ViewPreset::Top);
    let plate_id = app.state.object_by_name("Plate").unwrap();
    let bounds = app.state.station.world_bounds(plate_id).unwrap();
    app.state.camera.fit(bounds, size.x / size.y);
    for (snap, name, x, y) in rays {
        app.perform(StationOp::SetSnapMode { mode: snap }).unwrap();
        let pixel = app
            .state
            .camera
            .project(DVec3::new(x, y, 730.0), size)
            .unwrap();
        let clicked = app.state.click_place_target(pixel, size).unwrap();
        assert_eq!(
            world_translation(&app, &clicked.name),
            world_translation(&app, name),
            "{name}"
        );
        let (click_x, click_z) = tool_axes(&app, &clicked.name);
        let (ray_x, ray_z) = tool_axes(&app, name);
        assert!((click_x - ray_x).length() < 1e-12, "{name}");
        assert!((click_z - ray_z).length() < 1e-12, "{name}");
    }

    // AND a display change is one undo step (the hook has no undo
    // operation: the engine's, on the same application).
    let engine = |app: &mut AppAutomation, line: &str| {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        api::run(&mut ctx, &Call::parse(line).unwrap()).unwrap()
    };
    let steps = app.state.journal.undo_len();
    engine(&mut app, "display.set objects=Plate mode=wireframe");
    assert_eq!(app.state.journal.undo_len(), steps + 1);
    assert_eq!(display_of(&app, "Plate").own_mode, DisplayStyle::Wireframe);
    engine(&mut app, "undo");
    assert_eq!(display_of(&app, "Plate"), plate_at_first);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A committed, hand-written mesh sample in `e2e/samples/`.
fn mesh_sample(file: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../e2e/samples")
        .join(file)
}

#[test]
fn sc_m2_14_mesh_parts_import_in_millimetres_z_up() {
    use automation_api::DisplayStyle;
    use glam::{DVec3, Vec3};
    use openstation_app::api::{self, ApiError, Call, Ctx, Outcome};

    let engine = |app: &mut AppAutomation, call: Call| -> Result<Outcome, ApiError> {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        api::run(&mut ctx, &call)
    };

    // GIVEN the demo station.
    let mut app = AppAutomation::new(AppState::demo());
    let names_at_first = entity_names(&app);
    let table_at_first = display_of(&app, "Table");

    // WHEN each sample is imported through the engine (the command the
    // File menu's Import, drag-drop and every client run): one part and
    // one undo step each, named after the file.
    let samples = [
        ("cube_stl.stl", "cube_stl", 12),
        ("cube_obj.obj", "cube_obj", 12),
        ("tri_gltf.gltf", "tri_gltf", 1),
    ];
    for (file, part, triangles) in samples {
        let steps = app.state.journal.undo_len();
        let out = engine(
            &mut app,
            Call::new("import").with("path", mesh_sample(file).display()),
        )
        .unwrap_or_else(|e| panic!("{file}: {}", e.message));
        assert_eq!(
            out.message,
            format!("imported {part} ({triangles} triangles, 0 exact circles)"),
            "{file}"
        );
        assert_eq!(app.state.journal.undo_len(), steps + 1, "{file}");
    }

    // THEN the hook lists the three parts, beside everything that was
    // there; each sits at the identity, so its mesh is in world millimetres.
    let names = entity_names(&app);
    assert_eq!(names.len(), names_at_first.len() + 3, "{names:?}");
    for (_, part, _) in samples {
        assert!(names.iter().any(|n| n == part), "{part} in {names:?}");
        let ProbeValue::Pose(pose) = app
            .probe(&Probe::EntityPose(EntityId(part.to_owned())))
            .unwrap()
        else {
            panic!("EntityPose answered with the wrong variant");
        };
        assert_eq!(pose.translation_mm, [0.0; 3], "{part}");
        assert_eq!(pose.rotation_wxyz, [1.0, 0.0, 0.0, 0.0], "{part}");
    }

    // AND the STL and OBJ cubes are 0..100 mm on each axis: neither format
    // carries units or an up axis, so they are read as millimetres, Z up,
    // and nothing is scaled (station_model::import defaults). The corners
    // are whole numbers, exact in f32: compared bit for bit.
    for part in ["cube_stl", "cube_obj"] {
        let id = app.state.object_by_name(part).unwrap();
        let bounds = app.state.station.world_bounds(id).unwrap();
        assert_eq!(bounds.min, Vec3::ZERO, "{part}");
        assert_eq!(bounds.max, Vec3::splat(100.0), "{part}");
    }

    // AND the glTF triangle is in millimetres with Z up (glTF 2.0, 3.4:
    // metres, +Y up, +Z forward): its vertices (0,0,0), (1,0,0), (0,0,-1)
    // under a node lifted 1 m along glTF +Y land at (0,0,1000),
    // (1000,0,1000) and (0,1000,1000) mm. The scale by 1000 and the
    // rotation are f32 arithmetic: within 1e-3 mm.
    let id = app.state.object_by_name("tri_gltf").unwrap();
    let mesh_id = app.state.station.object(id).unwrap().mesh.unwrap();
    let positions: Vec<DVec3> = app
        .state
        .station
        .mesh(mesh_id)
        .unwrap()
        .positions()
        .iter()
        .map(|p| p.as_dvec3())
        .collect();
    assert_eq!(positions.len(), 3, "{positions:?}");
    for expected in [
        DVec3::new(0.0, 0.0, 1000.0),
        DVec3::new(1000.0, 0.0, 1000.0),
        DVec3::new(0.0, 1000.0, 1000.0),
    ] {
        assert!(
            positions.iter().any(|p| (*p - expected).length() < 1e-3),
            "{expected} in {positions:?}"
        );
    }

    // AND each part is drawn Shaded until one display.set turns all three
    // to Wireframe in one undo step; the table is not touched.
    for (_, part, _) in samples {
        let report = display_of(&app, part);
        assert_eq!(report.own_mode, DisplayStyle::Shaded, "{part}");
        assert_eq!(report.effective_mode, DisplayStyle::Shaded, "{part}");
        assert!(report.drawn.fill && !report.drawn.edges, "{part}");
    }
    let steps = app.state.journal.undo_len();
    engine(
        &mut app,
        Call::parse("display.set objects=cube_stl,cube_obj,tri_gltf mode=wireframe").unwrap(),
    )
    .unwrap();
    assert_eq!(app.state.journal.undo_len(), steps + 1);
    for (_, part, _) in samples {
        let report = display_of(&app, part);
        assert_eq!(report.own_mode, DisplayStyle::Wireframe, "{part}");
        assert_eq!(report.effective_mode, DisplayStyle::Wireframe, "{part}");
        assert!(!report.drawn.fill && report.drawn.edges, "{part}");
    }
    assert_eq!(display_of(&app, "Table"), table_at_first);

    // AND a bad file is refused with a sentence that names it and says what
    // is wrong; nothing is added and nothing goes on the undo list.
    let dir = scratch("sc-m2-14");
    let broken = dir.join("broken_part.stl");
    std::fs::write(&broken, b"garbage").unwrap();
    // A file name may hold "{}": it stays in the name, and the reason
    // still goes after "failed:".
    let braces = dir.join("broken{}_part.stl");
    std::fs::write(&braces, b"garbage").unwrap();
    let missing = dir.join("missing_part.obj");
    let names = entity_names(&app);
    let steps = app.state.journal.undo_len();
    for (path, why) in [
        (&broken, "invalid Stl file"),
        (&braces, "invalid Stl file"),
        (&missing, "cannot read the file"),
    ] {
        let err = engine(&mut app, Call::new("import").with("path", path.display()))
            .err()
            .unwrap_or_else(|| panic!("{} was imported", path.display()));
        let shown = path.display().to_string();
        assert!(
            err.message
                .starts_with(&format!("Import of {shown} failed: ")),
            "{}",
            err.message
        );
        assert!(err.message.contains(why), "{}", err.message);
        assert_eq!(entity_names(&app), names);
        assert_eq!(app.state.journal.undo_len(), steps);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn sample_sat_plate() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../e2e/samples/plasma-plate.sat")
}

#[test]
fn sc_m2_06_a_sat_part_imports_with_exact_holes_like_step() {
    use glam::{DVec2, DVec3};
    use openstation_app::state::ClickTool;
    use station_model::scene::Pose;
    use viewport::camera::ViewPreset;
    use viewport::snap::SnapMode;

    let plate = station_model::step::sample::plasma_plate();
    let mut app = AppAutomation::new(AppState::demo());

    // GIVEN the same plate exported as SAT 7.0 (AutoCAD's layout), opened
    // through the import the File menu and drag-drop use, and placed.
    let part = app.state.import_path(&sample_sat_plate()).unwrap();
    assert_eq!(part.circles, 8);
    assert!(part.notes.is_empty(), "{:?}", part.notes);
    let at = DVec3::new(1450.0, 100.0, 720.0);
    assert!(
        app.state
            .set_object_pose(part.id, Pose::from_translation(at))
    );
    app.state.set_robot_joint(0, -std::f64::consts::FRAC_PI_2);

    // WHEN a target is placed beside each hole with the circle-centre snap.
    app.state.snap_mode = SnapMode::CircleCentre;
    app.state.tool = ClickTool::PlaceTarget;
    let size = DVec2::new(1280.0, 800.0);
    app.state.camera.set_preset(ViewPreset::Top);
    let bounds = app.state.station.world_bounds(part.id).unwrap();
    app.state.camera.fit(bounds, size.x / size.y);
    let mut placed = Vec::new();
    for &(cx, cy, dia) in &plate.holes {
        let beside = at + DVec3::new(cx + dia / 2.0 + 4.0, cy, plate.thickness);
        let pixel = app.state.camera.project(beside, size).unwrap();
        let t = app.state.click_place_target(pixel, size).unwrap();
        placed.push((t.name, at + DVec3::new(cx, cy, plate.thickness)));
    }

    // THEN each target is on its CAD hole centre to the last bit, as with
    // STEP.
    let hook: &dyn AutomationHook = &app;
    for (name, centre) in &placed {
        let ProbeValue::Pose(p) = hook
            .probe(&Probe::EntityPose(EntityId(name.clone())))
            .unwrap()
        else {
            panic!("EntityPose answered with the wrong variant");
        };
        assert_eq!(p.translation_mm, centre.to_array(), "{name}");
    }
    assert_eq!(placed.len(), 4);
}

#[test]
fn sc_m2_02_station_archive_round_trips_through_the_hook() {
    let dir = scratch("sc-m2-02");
    let path = dir.join("demo.ostation");

    // GIVEN a station saved to disk (what the "Save station" button does).
    let saved = AppState::demo();
    archive::save_file(&saved, &path).unwrap();

    // Reference answers from a live demo app.
    let reference = app();
    let want_entities = entity_names(reference.as_ref());
    let want_wobj = world_translation(reference.as_ref(), "wobj_plate");
    let want_target = world_translation(reference.as_ref(), "Target_20");

    // WHEN a fresh application loads it through the facade.
    let mut loaded = app();
    loaded.load_station(&path).unwrap();

    // THEN every entity is back under its name, at its world pose.
    assert_eq!(entity_names(loaded.as_ref()), want_entities);
    let got_wobj = world_translation(loaded.as_ref(), "wobj_plate");
    let got_target = world_translation(loaded.as_ref(), "Target_20");
    for i in 0..3 {
        assert!((got_wobj[i] - want_wobj[i]).abs() < 1e-9);
        assert!((got_target[i] - want_target[i]).abs() < 1e-9);
    }

    // And a missing file stays an actionable error, not a panic.
    let err = loaded
        .load_station(&dir.join("absent.ostation"))
        .unwrap_err();
    assert!(err.to_string().contains("absent.ostation"));
}

#[test]
fn sc_m3_01_jogging_through_the_hook_moves_the_links() {
    // GIVEN the demo station at home.
    let mut app = app();
    let home_flange = world_translation(app.as_ref(), "IRB4600_link6");

    // WHEN the robot is jogged through the facade.
    app.perform(StationOp::SetJointValues {
        id: EntityId("IRB4600".to_owned()),
        joints: JointValues(vec![10.0, -20.0, 30.0, 0.0, 15.0, 0.0]),
    })
    .unwrap();

    // THEN the joint state echoes the request and the flange link moved.
    let got = joints_deg(app.as_ref(), "IRB4600");
    let want = [10.0, -20.0, 30.0, 0.0, 15.0, 0.0];
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() < 1e-9, "joints {got:?}");
    }
    let flange = world_translation(app.as_ref(), "IRB4600_link6");
    let moved: f64 = (0..3).map(|i| (flange[i] - home_flange[i]).powi(2)).sum();
    assert!(moved.sqrt() > 100.0, "flange stayed at {flange:?}");

    // An out-of-range jog names the axis and leaves state unchanged.
    let err = app
        .perform(StationOp::SetJointValues {
            id: EntityId("IRB4600".to_owned()),
            joints: JointValues(vec![10.0, -20.0, 30.0, 0.0, 400.0, 0.0]),
        })
        .unwrap_err();
    assert!(err.to_string().contains("axis 5"), "{err}");
    assert_eq!(joints_deg(app.as_ref(), "IRB4600"), got);
}

#[test]
fn sc_m5_01_build_and_simulate_are_deterministic() {
    // GIVEN the demo station and its three-row program (MoveJ, MoveL, MoveC).
    let mut first = app();

    // WHEN the program is built and simulated through the facade.
    let build = first.build_program().unwrap();
    assert!(build.success, "diagnostics: {:?}", build.diagnostics);
    let report_a = simulate_main(first.as_mut());

    // THEN the run ends on the programmed pose with a non-trivial cycle
    // time, and a second fresh application reproduces the log exactly.
    assert!(report_a.cycle_time_s > 0.0);
    assert!(!report_a.log.is_empty());
    let (robot, joints) = &report_a.final_joints[0];
    assert_eq!(robot.0, "IRB4600");
    assert_eq!(joints.0.len(), 6);
    // The hook also drove the station robot to the end state.
    let shown = joints_deg(first.as_ref(), "IRB4600");
    for (a, b) in shown.iter().zip(&joints.0) {
        assert!((a - b).abs() < 1e-9);
    }

    let mut second = app();
    let report_b = simulate_main(second.as_mut());
    assert_eq!(report_a.log, report_b.log);
    assert_eq!(report_a.cycle_time_s, report_b.cycle_time_s);

    // The execution-log probe serves the same log afterwards.
    let ProbeValue::Log(log) = second.probe(&Probe::ExecutionLog).unwrap() else {
        panic!("ExecutionLog answered with the wrong variant");
    };
    assert_eq!(log, report_b.log);
}

/// SC-M5-02 (M5 acceptance 1): four targets on a fixture, a path to them,
/// synchronized to RAPID; one speed changed in the RAPID text reaches the
/// path's moves (what the path editor's grid shows) and its run, the 3D
/// path keeping its targets.
#[test]
fn sc_m5_02_a_speed_changed_in_the_rapid_text_reaches_the_path() {
    use glam::{DQuat, DVec3};
    use openstation_app::program::{MoveKind, generate_source, simulate_path};
    use openstation_app::workflow::RapidStatus;
    use station_model::scene::{ObjectKind, Pose};

    // GIVEN the demo station's fixture (the table) with a work object on
    // its top.
    let mut app = AppAutomation::new(AppState::demo());
    let table = app.state.object_by_name("Table").unwrap();
    assert_eq!(
        app.state.station.object(table).unwrap().kind,
        ObjectKind::Fixture
    );
    let (lo, hi) = app.state.exact_world_bounds(table).unwrap();
    let (wobj, wobj_name) = app
        .state
        .add_work_object(Pose::from_translation(DVec3::new(
            lo.x + 100.0,
            -250.0,
            hi.z,
        )))
        .unwrap();
    // WHEN four targets are created on it (the tool pointing down) …
    let down = DQuat::from_rotation_x(std::f64::consts::PI);
    let mut ids = Vec::new();
    for (x, y) in [(0.0, 0.0), (150.0, 0.0), (150.0, 100.0), (0.0, 100.0)] {
        let pose = Pose {
            translation: DVec3::new(x, y, 0.0),
            rotation: down,
        };
        ids.push(app.state.create_target("", pose, Some(wobj)).unwrap().0);
    }
    // … a path is built to them (MoveJ, then MoveL) and synchronized.
    let p = app.state.add_path();
    assert!(app.state.add_move(p, ids[0], MoveKind::Joint));
    for id in &ids[1..] {
        assert!(app.state.add_move(p, *id, MoveKind::Linear));
    }
    let name = app.state.program.paths[p].name.clone();
    app.state.sync_to_rapid().unwrap();
    let robot = app.state.robot.as_ref().unwrap();
    let before = simulate_path(&app.state.station, robot, &app.state.program, &name).unwrap();
    assert!(before.report.error.is_none(), "{:?}", before.report.error);
    let poses: Vec<Pose> = ids
        .iter()
        .map(|t| app.state.station.target_world_pose(*t).unwrap())
        .collect();
    // AND one speed is changed in the RAPID text: the move to the third
    // target, v200 to v50.
    let third = app
        .state
        .station
        .targets()
        .iter()
        .find(|t| t.id == ids[2])
        .unwrap()
        .name
        .clone();
    let text = app.state.rapid.as_ref().unwrap().text.clone();
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with(&format!("MoveL {third},")))
        .unwrap()
        .to_owned();
    assert!(line.contains(&format!("\\WObj:={wobj_name}")), "{line}");
    let slower = line.replacen(", v200,", ", v50,", 1);
    assert_ne!(line, slower, "{line}");
    app.state.rapid.as_mut().unwrap().text = text.replacen(&line, &slower, 1);
    assert_eq!(app.state.rapid_status(), RapidStatus::CodeEdited);
    let report = app.state.sync_from_rapid().unwrap();
    // THEN that move has the new speed and the others theirs, …
    assert!(report.changed, "{report:#?}");
    let speeds: Vec<&str> = app.state.program.paths[p]
        .rows
        .iter()
        .map(|r| r.speed.as_str())
        .collect();
    assert_eq!(speeds, ["v1000", "v200", "v50", "v200"]);
    // … the 3D path keeps its targets where they were, …
    assert_eq!((report.targets_changed, report.targets_added), (0, 0));
    for (t, was) in ids.iter().zip(&poses) {
        assert_eq!(app.state.station.target_world_pose(*t).unwrap(), *was);
    }
    // … the run takes longer for the slower move, …
    let robot = app.state.robot.as_ref().unwrap();
    let after = simulate_path(&app.state.station, robot, &app.state.program, &name).unwrap();
    assert!(after.report.error.is_none(), "{:?}", after.report.error);
    assert!(
        after.report.cycle_time_s > before.report.cycle_time_s,
        "{} vs {}",
        after.report.cycle_time_s,
        before.report.cycle_time_s
    );
    // … and code and station agree: the station writes the same move.
    assert_eq!(app.state.rapid_status(), RapidStatus::InSync);
    let again = generate_source(
        &app.state.station,
        app.state.robot.as_ref(),
        &app.state.program,
    )
    .unwrap();
    assert!(again.contains(slower.trim()), "{again}");
}

/// The module of SC-M5-03 (`e2e/scenarios/SC-M5-03-whole-module-rows.md`).
const SC_M5_03_MODULE: &str = "MODULE Fixture
    ! Corners of a fixture, with a retry and an interrupt.
    PERS tooldata tGun := [TRUE, [[0, 0, 200], [1, 0, 0, 0]], [2, [0, 0, 100], [1, 0, 0, 0], 0, 0, 0]];
    TASK PERS wobjdata wobjFix := [FALSE, TRUE, \"\", [[1200, -200, 600], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];
    CONST robtarget pA := [[0, 0, 0], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pB := [[150, 0, 0], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pC := [[150, 100, 0], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];
    CONST robtarget pD := [[0, 100, 0], [0, 1, 0, 0], [-1, 0, 1, 0], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]]; ! last corner
    VAR num nLoops := 0;
    VAR num nSignals := 0;

    PROC main()
        Corners;
    ENDPROC

    LOCAL PROC Corners()
        ! how often the wait was tried
        VAR num nTry := 0;
        MoveJ pA, v1000, z10, tGun \\WObj:=wobjFix;
        MoveL pB, v200, fine, tGun \\WObj:=wobjFix; ! first edge
        Set doGun; ! gun on
        WaitDI diReady, 1 \\MaxTime:=2;
        WaitTime 0.5;
        Blink 2;
        WHILE nLoops < 2 DO
            nLoops := nLoops + 1;
        ENDWHILE
        MoveL pC, v200, z10, tGun \\WObj:=wobjFix;
        MoveL pD, v200, fine, tGun \\WObj:=wobjFix;
        Reset doGun;
    ERROR
        IF ERRNO = ERR_WAIT_MAXTIME AND nTry < 1 THEN
            nTry := nTry + 1;
            RETRY;
        ENDIF
        RAISE;
    ENDPROC

    PROC Blink(num times)
        FOR i FROM 1 TO times DO
            PulseDO doLamp;
        ENDFOR
    ENDPROC

    TRAP trSignal
        nSignals := nSignals + 1;
    ENDTRAP
ENDMODULE
";

/// SC-M5-03: a whole module becomes rows and comes back the same. A module
/// with a tooldata, a work object, four targets, a LOCAL PROC with a local
/// num and an ERROR handler with RETRY, a TRAP, Set, WaitDI \MaxTime,
/// WaitTime, a call with an argument, a WHILE loop and comments is taken
/// into a new IRB 4600-40/2.55 station and written back.
#[test]
fn sc_m5_03_whole_module_to_rows_and_back() {
    use openstation_app::program::{PathKind, PathStep};
    use rapid_core::ast::normalize::normalized;
    use rapid_core::target::Target;

    // GIVEN a new station with the IRB 4600-40/2.55 and an empty program.
    let mut app = AppAutomation::default();
    engine(
        &mut app,
        "station.new name=SC-M5-03 robot=irb4600-40-2.55 robotware=6.10.01",
    )
    .unwrap();
    assert!(app.state.program.all_rows().next().is_none());
    // WHEN rapid.write puts the module, then program.sync writes the code.
    let mut ctx = openstation_app::api::Ctx {
        app: &mut app,
        settings: None,
    };
    let took = openstation_app::api::run(
        &mut ctx,
        &openstation_app::api::Call::new("rapid.write").with("text", SC_M5_03_MODULE),
    )
    .unwrap();
    assert!(
        took.message
            .contains("2 path(s), 4 move(s), 7 code row(s); targets 4 added"),
        "{}",
        took.message
    );
    engine(&mut app, "program.sync").unwrap();
    // THEN the station has the targets in the work object, …
    let wobj = app.state.object_by_name("wobjFix").unwrap();
    let wobj_pose = app.state.station.world_pose(wobj).unwrap();
    for (name, at) in [
        ("pA", [0.0, 0.0, 0.0]),
        ("pB", [150.0, 0.0, 0.0]),
        ("pC", [150.0, 100.0, 0.0]),
        ("pD", [0.0, 100.0, 0.0]),
    ] {
        let id = app.state.target_by_name(name).unwrap();
        let target = app
            .state
            .station
            .targets()
            .iter()
            .find(|t| t.id == id)
            .unwrap();
        assert_eq!(target.frame, Some(wobj), "{name}");
        let world = app.state.station.target_world_pose(id).unwrap();
        let want = wobj_pose.transform_point(glam::DVec3::from_array(at));
        assert!((world.translation - want).length() < 1e-9, "{name}");
    }
    // … the paths have their move rows (drawn in 3D) and instruction rows,
    // the trap routine is a trap path, …
    let program = &app.state.program;
    let shape: Vec<(&str, PathKind, usize, usize)> = program
        .paths
        .iter()
        .map(|p| (p.name.as_str(), p.kind, p.rows.len(), p.instructions.len()))
        .collect();
    assert_eq!(
        shape,
        [
            ("Corners", PathKind::Proc, 4, 6),
            ("trSignal", PathKind::Trap, 0, 1)
        ]
    );
    let corners = &program.paths[0];
    assert!(corners.local);
    assert_eq!(
        corners.locals,
        ["! how often the wait was tried\nVAR num nTry := 0;"]
    );
    assert_eq!(corners.error.as_ref().map(|h| h.steps.len()), Some(2));
    assert_eq!(
        corners.steps().get(2),
        Some(&PathStep::Instr("Set doGun; ! gun on".to_owned()))
    );
    for row in &corners.rows {
        assert!(app.state.station.target_world_pose(row.target).is_some());
    }
    let main = program.explicit_main().unwrap();
    assert_eq!(main.steps(), [PathStep::Call("Corners".to_owned())]);
    // … the written code is the module's syntax tree, …
    let code = app.state.rapid.as_ref().unwrap().text.clone();
    let rw = Target::parse("6.10.01").unwrap();
    let written = normalized(&code, Some(&rw)).unwrap();
    assert!(
        Some(&written) == normalized(SC_M5_03_MODULE, Some(&rw)).as_ref(),
        "{code}"
    );
    assert!(code.contains("\n    TRAP trSignal\n"), "{code}");
    // … and the comments are still in the text.
    for comment in [
        "! Corners of a fixture, with a retry and an interrupt.",
        "! last corner",
        "! how often the wait was tried",
        "! first edge",
        "! gun on",
    ] {
        assert!(code.contains(comment), "{comment}:\n{code}");
    }
    // The comparison can fail: a speed changed after the take is another
    // tree.
    app.state.program.paths[0].rows[1].speed = "v300".to_owned();
    engine(&mut app, "program.sync").unwrap();
    let changed = app.state.rapid.as_ref().unwrap().text.clone();
    assert!(normalized(&changed, Some(&rw)) != Some(written));
}

#[test]
fn sc_m2_04_a_placed_station_target_moves_and_the_program_follows() {
    use openstation_app::program::generate_source;
    // GIVEN the demo station: Target_20 in the plate's work object, used by
    // the MoveL row.
    let mut app = AppAutomation::new(AppState::demo());
    let source = |app: &AppAutomation| {
        generate_source(
            &app.state.station,
            app.state.robot.as_ref(),
            &app.state.program,
        )
        .unwrap()
    };
    let line_of = |text: &str, name: &str| {
        text.lines()
            .find(|l| l.contains(&format!("robtarget {name} ")))
            .unwrap()
            .to_owned()
    };
    let before = source(&app);
    let log_before = simulate_main(&mut app).log;
    let mut pose = {
        let ProbeValue::Pose(p) = app
            .probe(&Probe::EntityPose(EntityId("Target_20".to_owned())))
            .unwrap()
        else {
            panic!("EntityPose answered with the wrong variant");
        };
        p
    };

    // WHEN it is moved 20 mm along world X (the jog panel's target editor:
    // Apply, or Nudge +X with a 20 mm step).
    pose.translation_mm[0] += 20.0;
    app.perform(StationOp::SetEntityPose {
        id: EntityId("Target_20".to_owned()),
        pose,
    })
    .unwrap();

    // THEN it reads back there, the generated RAPID changes in that
    // target's declaration only, and the program builds and runs anew.
    let back = world_translation(&app, "Target_20");
    assert!((back[0] - pose.translation_mm[0]).abs() < 1e-9, "{back:?}");
    let after = source(&app);
    assert_ne!(line_of(&before, "Target_20"), line_of(&after, "Target_20"));
    for other in ["Target_10", "Target_30", "Target_40"] {
        assert_eq!(line_of(&before, other), line_of(&after, other), "{other}");
    }
    assert!(app.build_program().unwrap().success);
    app.perform(StationOp::SetJointValues {
        id: EntityId("IRB4600".to_owned()),
        joints: JointValues(vec![0.0; 6]),
    })
    .unwrap();
    let log_after = simulate_main(&mut app).log;
    assert_ne!(log_before, log_after);
}

/// A transfer package's module is the text with CR LF line ends, one byte
/// per character (ISO 8859-1), and decodes back to that text.
fn assert_controller_module(bytes: &[u8], text: &str, what: &str) {
    let want: Vec<u8> = text
        .replace("\r\n", "\n")
        .replace('\n', "\r\n")
        .chars()
        .map(|c| u8::try_from(u32::from(c)).unwrap())
        .collect();
    assert_eq!(bytes, want.as_slice(), "{what}");
    assert!(bytes.ends_with(b"\r\n"), "{what}");
    assert!(
        bytes
            .iter()
            .enumerate()
            .all(|(i, &b)| b != b'\n' || (i > 0 && bytes[i - 1] == b'\r')),
        "{what}: a line ends in LF alone"
    );
    let decoded: String = bytes.iter().map(|&b| char::from(b)).collect();
    assert_eq!(
        decoded.replace("\r\n", "\n"),
        text.replace("\r\n", "\n"),
        "{what}"
    );
}

#[test]
fn sc_m7_01_package_survives_restore_and_tampering_is_named() {
    use openstation_app::program::generate_source;
    let dir = scratch("sc-m7-01");
    let pkg = dir.join("MainModule_package");

    // GIVEN a transfer package exported from the demo station by the engine
    // command File > Export transfer package runs, before anything ran.
    let mut exporter = AppAutomation::new(AppState::demo());
    let said = engine(
        &mut exporter,
        &format!("export.package path=\"{}\"", pkg.display()),
    )
    .unwrap();
    assert_eq!(
        said.rows,
        ["task: T_ROB1", "module: RAPID/TASK1/PROGMOD/MainModule.mod"]
    );
    let files = 4;
    let reference_log = {
        let mut a = app();
        simulate_main(a.as_mut()).log
    };

    // THEN it holds exactly the layout a controller transfer reads: the
    // module, its program file, the list, the station file, the manifest
    // and the label; the list names task T_ROB1 and the module; the module
    // is the generated code with CR LF line ends in ISO 8859-1.
    let held: Vec<String> = tree(&pkg).into_keys().collect();
    assert_eq!(
        held,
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
    let demo = AppState::demo();
    let code = generate_source(&demo.station, demo.robot.as_ref(), &demo.program).unwrap();
    assert_controller_module(
        &std::fs::read(pkg.join("RAPID/TASK1/PROGMOD/MainModule.mod")).unwrap(),
        &code,
        "the station's module",
    );

    // WHEN the package is verified and restored elsewhere, its station
    // backup is verified and restored by the engine commands (and opened),
    // and the restored station is simulated.
    assert_eq!(backup::package::verify(&pkg).unwrap(), files);
    let restored = dir.join("restored");
    backup::package::restore(&pkg, &restored).unwrap();
    let mut after = AppAutomation::default();
    let station_backup = restored.join("station.osbackup");
    engine(
        &mut after,
        &format!("backup.verify path=\"{}\"", station_backup.display()),
    )
    .unwrap();
    engine(
        &mut after,
        &format!(
            "backup.restore path=\"{}\" to=\"{}\"",
            station_backup.display(),
            dir.join("ws").display()
        ),
    )
    .unwrap();
    let log = simulate_main(&mut after).log;

    // THEN the restored station runs the identical program.
    assert_eq!(log, reference_log);

    // And a single flipped byte in the shipped module is caught by name.
    let module = pkg
        .join("RAPID")
        .join("TASK1")
        .join("PROGMOD")
        .join("MainModule.mod");
    let mut bytes = std::fs::read(&module).unwrap();
    bytes[0] ^= 0x01;
    std::fs::write(&module, bytes).unwrap();
    let err = backup::package::verify(&pkg).unwrap_err();
    assert!(
        err.to_string().contains("MainModule.mod"),
        "tamper message does not name the file: {err}"
    );
    let err = backup::package::restore(&pkg, &dir.join("restored2")).unwrap_err();
    assert!(err.to_string().contains("MainModule.mod"));
    assert!(!dir.join("restored2").exists(), "a bad restore left files");
    // The list will not hand out a module that does not verify either.
    let err = backup::package::transfer_list(&pkg).unwrap_err();
    assert!(err.to_string().contains("MainModule.mod"), "{err}");

    // GIVEN an opened controller backup (the synthetic sample): the same
    // command writes its motion task's program modules, in the backup's
    // order, and the station file that links the backup; its system module
    // stays out (it is part of the controller's system).
    use openstation_app::imported::write_sample_backup;
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut cell_app = AppAutomation::default();
    cell_app.load_station(&original).unwrap();
    let cell_pkg = dir.join("cell_package");
    let said = engine(
        &mut cell_app,
        &format!("export.package path=\"{}\"", cell_pkg.display()),
    )
    .unwrap();
    assert_eq!(said.rows.len(), 3, "{:?}", said.rows);
    let cell_log = simulate_main(&mut cell_app).log;
    assert!(
        cell_log
            .iter()
            .any(|l| l.contains("Seam") || l.contains("Move")),
        "{cell_log:?}"
    );
    let held: Vec<String> = tree(&cell_pkg).into_keys().collect();
    assert_eq!(
        held,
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
    assert_eq!(
        backup::package::transfer_list(&cell_pkg).unwrap(),
        [
            (
                "T_ROB1".to_owned(),
                "RAPID/TASK1/PROGMOD/MainModule.mod".to_owned()
            ),
            (
                "T_ROB1".to_owned(),
                "RAPID/TASK1/PROGMOD/Seams.mod".to_owned()
            ),
        ]
    );
    for module in ["MainModule.mod", "Seams.mod"] {
        let text = cell_app
            .state
            .cell
            .as_ref()
            .unwrap()
            .modules
            .iter()
            .find(|m| m.file_name == module)
            .unwrap()
            .text
            .clone();
        assert_controller_module(
            &std::fs::read(cell_pkg.join("RAPID/TASK1/PROGMOD").join(module)).unwrap(),
            &text,
            module,
        );
    }
    // THEN the station backup in it restores (with the controller backup
    // inside it) and runs the identical program, even with the opened
    // backup's folder gone: both runs are made here, in this test run.
    std::fs::remove_dir_all(&original).unwrap();
    let mut reloaded = AppAutomation::default();
    engine(
        &mut reloaded,
        &format!(
            "backup.restore path=\"{}\" to=\"{}\"",
            cell_pkg.join("station.osbackup").display(),
            dir.join("cell_ws").display()
        ),
    )
    .unwrap();
    assert!(
        reloaded.state.cell.is_some(),
        "the backup did not come back"
    );
    assert_eq!(simulate_main(&mut reloaded).log, cell_log);
}

/// Every file under `root`, as forward-slash relative paths with bytes.
fn tree(root: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn walk(
        root: &std::path::Path,
        dir: &std::path::Path,
        out: &mut std::collections::BTreeMap<String, Vec<u8>>,
    ) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path.strip_prefix(root).unwrap().to_string_lossy();
                out.insert(rel.replace('\\', "/"), std::fs::read(&path).unwrap());
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(root, root, &mut out);
    out
}

// ---- Station backups (M7-a5): SC-M7-19 (first form), SC-M7-20, SC-M7-21

/// One run of `main` through the engine's `simulate`: the hash of its
/// canonical log, the log itself, its report log, final joints and I/O
/// trace.
type RunSeen = (
    String,
    String,
    Vec<String>,
    [f64; 6],
    Vec<(f64, String, String)>,
);

// ---- SC-M7-19 on the north-star stations (M7-a6) ---------------------------

/// The repository's root.
fn repo_root() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

/// The committed folder of a north-star demo: `e2e/northstar/<demo>`.
fn northstar_dir(demo: &str) -> PathBuf {
    repo_root().join("e2e").join("northstar").join(demo)
}

/// One run of `main` through the engine's `simulate`, which writes the
/// run's canonical execution log and its JSON report into `logs` as
/// `<name>.log` and `<name>.json`. The hash is the SHA-256 of the canonical
/// log (`AppAutomation::last_exec_log_text`, the text
/// `controller.execlog hash=true` hashes); the log file the engine wrote
/// must be that text and the report's `log_sha256` that hash.
fn run_seen(app: &mut AppAutomation, logs: &std::path::Path, name: &str) -> RunSeen {
    use openstation_app::jsonio::{self, Json};
    let log = logs.join(format!("{name}.log"));
    let report_file = logs.join(format!("{name}.json"));
    engine(
        app,
        &format!(
            "simulate log=\"{}\" report=\"{}\"",
            log.display(),
            report_file.display()
        ),
    )
    .unwrap();
    let text = app.last_exec_log_text().unwrap();
    let hash = backup::sha256::hex_digest(text.as_bytes());
    assert_eq!(std::fs::read_to_string(&log).unwrap(), text, "{name}");
    let written = jsonio::parse(&std::fs::read_to_string(&report_file).unwrap()).unwrap();
    assert_eq!(
        written.get("log_sha256").and_then(Json::str),
        Some(hash.as_str()),
        "{name}"
    );
    let report = &app.last_sim.as_ref().unwrap().report;
    (
        hash,
        text,
        report.log.clone(),
        report.final_joints,
        report
            .io_trace
            .iter()
            .map(|e| (e.t, e.name.clone(), format!("{:?}", e.value)))
            .collect(),
    )
}

/// `sim.expect` with a north-star demo's committed `expected.json` on the
/// app's last run: it must meet every check the file holds.
fn northstar_expect_passes(app: &mut AppAutomation, demo: &str, what: &str) {
    use openstation_app::expect::Expectations;
    let expected = northstar_dir(demo).join("expected.json");
    let checks = Expectations::load(&expected).unwrap().checks();
    let said = engine(app, &format!("sim.expect path=\"{}\"", expected.display()))
        .unwrap_or_else(|e| panic!("{demo} ({what}): {e}"));
    assert!(
        said.message.contains(" meets ")
            && said
                .message
                .ends_with(&format!("({} check(s))", checks.len())),
        "{demo} ({what}): {}",
        said.message
    );
}

/// PlasmaCut-01's whole-millimetre hole centres in world (work object
/// (1200, -400, 700) plus each robtarget: the plate corner (1450, -100,
/// 700) plus the hole, exactly).
const PIERCE_CENTRES: [(&str, [f64; 3]); 4] = [
    ("pH1", [1510.0, -45.0, 710.0]),
    ("pH2", [1600.0, -50.0, 710.0]),
    ("pH3", [1690.0, -45.0, 710.0]),
    ("pH4", [1600.0, 50.0, 710.0]),
];

/// The north-star check 7 on an opened PlasmaCut-01 station: each pierce
/// target stands on the centre of its hole's top rim from the plate's CAD
/// circles, bit for bit, and on the whole-millimetre centre; and the
/// expectations' own pierce check finds nothing.
fn plasmacut_check_7(app: &AppAutomation, what: &str) {
    use openstation_app::expect::{self, Expectations, RunFacts};
    use openstation_app::samples;
    let state = &app.state;
    let plate = state.object_by_name(samples::PLASMA_PLATE).unwrap();
    let pose = state.station.world_pose(plate).unwrap();
    let mesh = state.station.object(plate).unwrap().mesh.unwrap();
    let circles = state.station.circles(mesh);
    for (name, want) in PIERCE_CENTRES {
        let t = state.target_by_name(name).unwrap();
        let at = state.station.target_world_pose(t).unwrap().translation;
        assert_eq!(at.to_array(), want, "{what}: {name}");
        let top = circles
            .iter()
            .map(|c| pose.transform_point(c.centre))
            .filter(|c| (c.x - want[0]).abs() < 1.0 && (c.y - want[1]).abs() < 1.0)
            .max_by(|p, q| p.z.total_cmp(&q.z))
            .unwrap_or_else(|| panic!("{what}: no CAD circle under {name}"));
        assert_eq!(at.to_array(), top.to_array(), "{what}: {name}");
    }
    let exp = Expectations::load(&northstar_dir("plasmacut-01").join("expected.json"))
        .unwrap()
        .only(&["pierce"]);
    assert_eq!(exp.pierce.as_ref().map(Vec::len), Some(4), "{what}");
    let facts = RunFacts::from_app(app).unwrap();
    let found = expect::check(&facts, state, &exp);
    assert!(found.is_empty(), "{what}: {found:#?}");
}

#[test]
fn sc_m7_19_northstar_backup_wipe_restore_runs_hash_identical() {
    use openstation_app::station_backup;
    let dir = scratch("sc-m7-19");
    // The committed north-star files are only read: their bytes before the
    // test, to hold them to at its end.
    let committed = tree(&repo_root().join("e2e").join("northstar"));
    // The workspaces: the demo station; a station linked to the synthetic
    // sample controller backup kept inside its workspace; and each
    // north-star station, copied from its committed file.
    for case in ["demo", "linked", "plasmacut-01", "pickandplace-01"] {
        let northstar = case.contains('-');
        let ws = dir.join(format!("ws-{case}"));
        std::fs::create_dir_all(&ws).unwrap();
        let station_file = ws.join("station.ostation");
        if case == "demo" {
            archive::save_file(&AppState::demo(), &station_file).unwrap();
        } else if case == "linked" {
            let cell = ws.join("Cell_1");
            openstation_app::imported::write_sample_backup(&cell).unwrap();
            let mut maker = AppAutomation::default();
            engine(&mut maker, &format!("open path=\"{}\"", cell.display())).unwrap();
            engine(
                &mut maker,
                &format!("save path=\"{}\"", station_file.display()),
            )
            .unwrap();
        } else {
            std::fs::copy(northstar_dir(case).join("station.ostation"), &station_file).unwrap();
        }
        // The runs' log files and reports go beside the workspaces, never
        // into them.
        let logs = dir.join(format!("logs-{case}"));
        std::fs::create_dir_all(&logs).unwrap();

        // WHEN the station is opened and run: hash A.
        let mut app = AppAutomation::default();
        engine(
            &mut app,
            &format!("open path=\"{}\"", station_file.display()),
        )
        .unwrap();
        assert_eq!(app.state.cell.is_some(), case == "linked");
        let a = run_seen(&mut app, &logs, "a");
        if northstar {
            // The run backed up is the north-star run.
            northstar_expect_passes(&mut app, case, "before the backup");
        }
        if case == "plasmacut-01" {
            plasmacut_check_7(&app, "before the backup");
        }
        // A station backup is written outside the workspace.
        let file = dir.join(format!("{case}.osbackup"));
        engine(
            &mut app,
            &format!("backup.create path=\"{}\"", file.display()),
        )
        .unwrap();
        // The workspace is wiped and the app dropped.
        drop(app);
        std::fs::remove_dir_all(&ws).unwrap();
        assert!(!ws.exists());

        // A fresh app verifies and restores it into the same path: hash B.
        let mut fresh = AppAutomation::new(AppState::default());
        engine(
            &mut fresh,
            &format!("backup.verify path=\"{}\"", file.display()),
        )
        .unwrap();
        engine(
            &mut fresh,
            &format!(
                "backup.restore path=\"{}\" to=\"{}\" open=true",
                file.display(),
                ws.display()
            ),
        )
        .unwrap();
        assert_eq!(fresh.state.cell.is_some(), case == "linked", "{case}");
        let b = run_seen(&mut fresh, &logs, "b");
        // And into a different folder: hash C.
        let elsewhere = dir.join(format!("elsewhere-{case}"));
        let mut third = AppAutomation::new(AppState::default());
        engine(
            &mut third,
            &format!(
                "backup.restore path=\"{}\" to=\"{}\"",
                file.display(),
                elsewhere.display()
            ),
        )
        .unwrap();
        let c = run_seen(&mut third, &logs, "c");

        // THEN A == B == C (hashes taken in this test run), and the logs,
        // final joints and I/O traces are equal.
        assert!(!a.1.is_empty(), "{case}: the run logged nothing");
        assert_eq!(a.0, b.0, "{case}: A and B");
        assert_eq!(b.0, c.0, "{case}: B and C");
        assert_eq!(a.1, b.1, "{case}");
        assert_eq!(a.1, c.1, "{case}");
        assert_eq!(a.2, b.2, "{case}");
        assert_eq!(a.2, c.2, "{case}");
        assert_eq!(a.3, b.3, "{case}");
        assert_eq!(a.3, c.3, "{case}");
        assert_eq!(a.4, b.4, "{case}");
        assert_eq!(a.4, c.4, "{case}");
        if northstar {
            // The north-star run: its expectations hold on both restored
            // stations, all of their checks (the north-star brief's request).
            northstar_expect_passes(&mut fresh, case, "restored in place");
            northstar_expect_passes(&mut third, case, "restored elsewhere");
            assert!(!a.4.is_empty(), "{case}: the run changed no signal");
        }
        if case == "plasmacut-01" {
            // Check 7 on both restored stations: the pierce targets on the
            // CAD hole centres, bit for bit.
            for (restored, what) in [
                (&fresh, "restored in place"),
                (&third, "restored elsewhere"),
            ] {
                plasmacut_check_7(restored, what);
            }
        }
        // No log line of any of the three runs holds either workspace path
        // (the canonical log, as the engine wrote it to its file too, and
        // the report log).
        for path in [&ws, &elsewhere] {
            let shown = path.display().to_string();
            let slashed = shown.replace('\\', "/");
            for (_, text, log, _, _) in [&a, &b, &c] {
                for line in text.lines().chain(log.iter().map(String::as_str)) {
                    assert!(
                        !line.contains(&shown) && !line.contains(&slashed),
                        "{case}: {line}"
                    );
                }
            }
        }
        // The restored station's RAPID is the archive's rapid/.
        let verified =
            backup::osbackup::open_file(&file, &backup::safe_path::Limits::DEFAULT).unwrap();
        let saved: Vec<(String, Vec<u8>)> = verified
            .files()
            .iter()
            .filter(|(k, _)| k.starts_with("rapid/"))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        assert!(!saved.is_empty(), "{case}");
        for restored in [&fresh, &third] {
            let mut given = station_backup::rapid_files(&restored.state);
            given.sort();
            assert_eq!(given, saved, "{case}");
        }
        if northstar {
            // And that RAPID is the demo's hand-written module, as the
            // station runs it (its code as written).
            let module = if case == "plasmacut-01" {
                openstation_app::samples::PLASMACUT01_MOD
            } else {
                openstation_app::samples::PICKPLACE01_MOD
            };
            assert_eq!(saved.len(), 1, "{case}: {saved:?}");
            let text = String::from_utf8(saved[0].1.clone()).unwrap();
            assert_eq!(
                text.trim_end(),
                module.replace("\r\n", "\n").trim_end(),
                "{case}"
            );
        }
        // The linked case: the controller backup came from the archive, not
        // from the wiped workspace.
        if case == "linked" {
            assert_eq!(
                third.state.cell.as_ref().unwrap().origin,
                elsewhere.join("controller").join("Cell_1")
            );
        }
    }
    // The committed north-star files are as they were, byte for byte: the
    // test worked on copies in its scratch folder and wrote nothing there.
    assert!(committed.keys().any(|k| k.ends_with("expected.json")));
    assert!(
        tree(&repo_root().join("e2e").join("northstar")) == committed,
        "a committed north-star file changed during the test"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sc_m7_20_flipped_byte_rejected_precisely() {
    let dir = scratch("sc-m7-20");
    // GIVEN a station backup made by backup.create from the demo station.
    let file = dir.join("demo.osbackup");
    let mut app = AppAutomation::new(AppState::demo());
    engine(
        &mut app,
        &format!("backup.create path=\"{}\"", file.display()),
    )
    .unwrap();
    let good = std::fs::read(&file).unwrap();
    let tar = backup::tar::TarArchive::parse(good.clone()).unwrap();
    let entry = |pred: &dyn Fn(&str) -> bool| {
        tar.entries()
            .iter()
            .find(|e| pred(&e.path))
            .unwrap()
            .clone()
    };
    let geometry = entry(&|p| p.starts_with("geometry/"));
    let station = entry(&|p| p == "station/station.json");
    let manifest = entry(&|p| p == "MANIFEST.sha256");
    let padded = tar
        .entries()
        .iter()
        .find(|e| e.kind == backup::tar::EntryKind::File && !tar.data(e).len().is_multiple_of(512))
        .unwrap()
        .clone();
    let pad_at = padded.data_offset() + tar.data(&padded).len();
    let end_at = good.len() - 100;
    let h = station.header_offset();
    // Each region: where the byte is flipped, and what the message holds.
    let cases: Vec<(&str, usize, Vec<String>)> = vec![
        (
            "geometry data",
            geometry.data_offset() + 3,
            vec![
                format!("{:?}", geometry.path),
                "was modified or corrupted".to_owned(),
            ],
        ),
        (
            "station data",
            station.data_offset() + 5,
            vec![
                "\"station/station.json\"".to_owned(),
                "was modified or corrupted".to_owned(),
            ],
        ),
        (
            "header name byte",
            h,
            vec![
                format!("damaged at byte {h}"),
                "header does not match".to_owned(),
            ],
        ),
        (
            "checksum trailing byte",
            h + 155,
            vec![
                format!("damaged at byte {}", h + 155),
                "not in the one form OpenStation writes".to_owned(),
            ],
        ),
        (
            "manifest",
            manifest.data_offset() + 10,
            vec!["manifest itself is damaged".to_owned()],
        ),
        (
            "padding",
            pad_at,
            vec![
                format!("{:?}", padded.path),
                format!("at byte {pad_at} are not zero"),
            ],
        ),
        (
            "end marker",
            end_at,
            vec![
                format!("damaged at byte {end_at}"),
                "two empty 512-byte blocks".to_owned(),
            ],
        ),
    ];
    // A marked workspace from an earlier restore, to show a failed replace
    // leaves it as it was.
    let marked = dir.join("marked");
    engine(
        &mut app,
        &format!(
            "backup.restore path=\"{}\" to=\"{}\" open=false",
            file.display(),
            marked.display()
        ),
    )
    .unwrap();
    let marked_before = tree(&marked);
    for (what, at, words) in &cases {
        // WHEN one byte is flipped in that region.
        let mut bytes = good.clone();
        bytes[*at] ^= 0x01;
        let bad = dir.join("bad.osbackup");
        std::fs::write(&bad, &bytes).unwrap();
        // THEN verify fails, naming the file or the byte offset.
        let verify = engine(
            &mut app,
            &format!("backup.verify path=\"{}\"", bad.display()),
        )
        .unwrap_err();
        let reason = verify
            .strip_prefix("The station backup cannot be used: ")
            .unwrap_or_else(|| panic!("{what}: {verify}"));
        for w in words {
            assert!(reason.contains(w.as_str()), "{what}: {reason} (wanted {w})");
        }
        // restore fails with the same message, and the target folder does
        // not exist afterwards.
        let to = dir.join("never");
        let restore = engine(
            &mut app,
            &format!(
                "backup.restore path=\"{}\" to=\"{}\"",
                bad.display(),
                to.display()
            ),
        )
        .unwrap_err();
        assert_eq!(
            restore.strip_prefix("Cannot restore the station backup: "),
            Some(reason),
            "{what}"
        );
        assert!(!to.exists(), "{what}: a refused restore left a folder");
        // A marked folder is byte-identical after a refused replace.
        engine(
            &mut app,
            &format!(
                "backup.restore path=\"{}\" to=\"{}\" replace=true",
                bad.display(),
                marked.display()
            ),
        )
        .unwrap_err();
        assert_eq!(tree(&marked), marked_before, "{what}");
    }
    // The unmodified file still verifies.
    std::fs::write(&file, &good).unwrap();
    engine(
        &mut app,
        &format!("backup.verify path=\"{}\"", file.display()),
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every file and folder name under `root` with each file's bytes (folders
/// as names ending in `/`), for a byte-for-byte comparison of a folder and
/// what is beside it.
fn snapshot(root: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                out.insert(format!("{rel}/"), Vec::new());
                stack.push(path);
            } else {
                out.insert(rel, std::fs::read(&path).unwrap());
            }
        }
    }
    out
}

#[test]
fn sc_m7_21_restore_all_or_nothing() {
    use backup::restore::{Fault, MARKER, recover};
    use openstation_app::station_backup::restore_with;
    let dir = scratch("sc-m7-21");
    // GIVEN a workspace made by an earlier restore of the demo station, and
    // a station backup of a different station (the demo with a STEP plate).
    let old_file = dir.join("old.osbackup");
    let mut app = AppAutomation::new(AppState::demo());
    engine(
        &mut app,
        &format!("backup.create path=\"{}\"", old_file.display()),
    )
    .unwrap();
    let new_file = dir.join("new.osbackup");
    let mut other = AppState::demo();
    other.add_demo_step_plate().unwrap();
    let mut other = AppAutomation::new(other);
    engine(
        &mut other,
        &format!("backup.create path=\"{}\"", new_file.display()),
    )
    .unwrap();
    let new_tree = {
        let probe = dir.join("probe");
        restore_with(&new_file, &probe, false, Fault::None).unwrap();
        let t = tree(&probe);
        std::fs::remove_dir_all(&probe).unwrap();
        t
    };
    let pid = std::process::id();
    // WHEN the restore engine is driven with each fault.
    for fault in Fault::every(1) {
        let root = dir.join("root");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let ws = root.join("ws");
        restore_with(&old_file, &ws, false, Fault::None).unwrap();
        let before = snapshot(&root);
        let result = restore_with(&new_file, &ws, true, fault);
        // A crash is finished or undone by the next restore's first step.
        if fault.is_crash() {
            let _ = recover(&ws).unwrap();
        }
        let names: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        // A crash before the journal leaves its stage (it is named, never
        // deleted); a holder that could not be removed is reported.
        if fault == Fault::CrashAfterStaging {
            let stage = root.join(format!(".ws.osrestore-{pid}-0"));
            assert!(stage.is_dir(), "{fault:?}: {names:?}");
            std::fs::remove_dir_all(stage).unwrap();
        }
        if fault == Fault::RemoveOld {
            let notes = &result.as_ref().unwrap().notes;
            assert!(notes.iter().any(|n| n.contains(".ws.osold-")), "{notes:?}");
            for n in names.iter().filter(|n| n.starts_with(".ws.osold-")) {
                std::fs::remove_dir_all(root.join(n)).unwrap();
            }
        }
        // THEN the workspace holds the old content or the new, nothing in
        // between, and nothing else is left beside it.
        let after = snapshot(&root);
        let is_old = after == before;
        let left: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        let is_new = left == ["ws"] && tree(&ws) == new_tree;
        let want_new = matches!(fault, Fault::AfterSwap | Fault::RemoveOld);
        assert!(is_old || is_new, "{fault:?}: {result:?}\n{left:?}");
        assert_eq!(is_new, want_new, "{fault:?}: {result:?}");
        assert!(
            !left.iter().any(|n| n.contains(".osrestore-")),
            "{fault:?}: {left:?}"
        );
        assert_eq!(
            result.is_ok(),
            want_new && !fault.is_crash(),
            "{fault:?}: {result:?}"
        );
        // After the crash between the two renames, recover brought the old
        // workspace back.
        if fault == Fault::BetweenRenames {
            assert!(is_old && ws.join(MARKER).is_file());
        }
    }
    // A successful replace leaves only the restored files and the mark.
    let root = dir.join("root");
    let ws = root.join("ws");
    let _ = std::fs::remove_dir_all(&root);
    restore_with(&old_file, &ws, false, Fault::None).unwrap();
    let report = restore_with(&new_file, &ws, true, Fault::None).unwrap();
    assert!(report.replaced);
    assert_eq!(tree(&ws), new_tree);
    let mut names: Vec<String> = new_tree.keys().cloned().collect();
    names.sort();
    assert_eq!(names, [MARKER, "station.ostation"]);
    // A folder with content OpenStation did not restore is refused and
    // left as it was.
    let theirs = root.join("theirs");
    std::fs::create_dir_all(&theirs).unwrap();
    std::fs::write(theirs.join("report.docx"), b"theirs").unwrap();
    let before = snapshot(&root);
    let err = restore_with(&new_file, &theirs, true, Fault::None).unwrap_err();
    assert!(err.contains("did not restore"), "{err}");
    assert_eq!(snapshot(&root), before);
    // A file in the workspace held open with no sharing (Windows): the
    // replace completes, or the workspace is as it was; no stage remains.
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        let ws = root.join("locked");
        restore_with(&old_file, &ws, false, Fault::None).unwrap();
        let before = snapshot(&ws);
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(ws.join("station.ostation"))
            .unwrap();
        let result = restore_with(&new_file, &ws, true, Fault::None);
        drop(held);
        match &result {
            Ok(_) => assert_eq!(tree(&ws), new_tree),
            Err(e) => {
                assert_eq!(snapshot(&ws), before, "{e}");
            }
        }
        let left: Vec<String> = std::fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".osrestore-") || n.contains(".osold-"))
            .collect();
        assert!(left.is_empty(), "{left:?}: {result:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sc_m7_03_backup_targets_snap_onto_cad_hole_centres() {
    use glam::DVec3;
    use openstation_app::holes::HoleFit;
    use openstation_app::imported::write_sample_backup;
    use station_model::scene::Pose;
    let dir = scratch("sc-m7-03");
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    app.load_station(&original).unwrap();

    // GIVEN the STEP plate imported from its file (the drag-drop path) and
    // placed so its first hole's centre — (60, 55) on the 10 mm top face —
    // lies 0.8 mm / −0.3 mm beside the pierce point pStart.
    let part = app.state.import_path(&sample_step_plate()).unwrap();
    let start = DVec3::from_array(world_translation(&app, "pStart"));
    let hole = start + DVec3::new(0.8, -0.3, 0.0);
    let at = hole - DVec3::new(60.0, 55.0, 10.0);
    assert!(
        app.state
            .set_object_pose(part.id, Pose::from_translation(at))
    );

    // WHEN the targets are checked against the CAD holes (Edit tab).
    let found = app.state.hole_matches();
    // THEN pStart is near that centre and no other target relates to a hole.
    let ps = app
        .state
        .cell
        .as_ref()
        .unwrap()
        .build
        .target_by_name("pStart");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        (Some(found[0].target), found[0].fit),
        (ps, HoleFit::NearCentre)
    );
    assert!((found[0].distance - 0.73f64.sqrt()).abs() < 1e-9);

    // WHEN "Snap 1 near target onto its hole centre" is pressed.
    assert_eq!(app.state.snap_targets_to_holes(None).unwrap(), 1);

    // THEN pStart reads back through the hook on the centre, the program
    // still builds, and the check now says "on the centre".
    let now = DVec3::from_array(world_translation(&app, "pStart"));
    assert!((now - hole).length() < 1e-4, "{now} vs {hole}");
    assert!(app.build_program().unwrap().success);
    assert_eq!(app.state.hole_matches()[0].fit, HoleFit::OnCentre);

    // AND the written backup carries exactly that: one line of Seams.mod,
    // pStart's position in its work object, orientation untouched.
    let exported = dir.join("cell-snapped");
    let outcome = app.state.cell.as_ref().unwrap().export(&exported).unwrap();
    assert_eq!(outcome.changed, ["RAPID/TASK1/PROGMOD/Seams.mod"]);
    let module = "RAPID/TASK1/PROGMOD/Seams.mod";
    let old = std::fs::read_to_string(original.join(module)).unwrap();
    let new = std::fs::read_to_string(exported.join(module)).unwrap();
    let diff: Vec<(&str, &str)> = old
        .split("\r\n")
        .zip(new.split("\r\n"))
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(diff.len(), 1, "{diff:?}");
    assert!(
        diff[0].1.contains("pStart:=[[100.8,99.7,0],[0,0,1,0],"),
        "{diff:?}"
    );
    let mut again = AppAutomation::default();
    again.load_station(&exported).unwrap();
    let reloaded = DVec3::from_array(world_translation(&again, "pStart"));
    assert!((reloaded - hole).length() < 1e-4, "{reloaded}");
}

#[test]
fn sc_m7_04_a_targets_configuration_is_chosen_and_written_back() {
    use openstation_app::imported::{Reach, write_sample_backup};
    let dir = scratch("sc-m7-04");
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    app.load_station(&original).unwrap();

    // GIVEN pEdge, reached by MoveL from pStart and programmed [0,0,0,0],
    // which the robot cannot take there: the reach check says "other arm".
    let cell = app.state.cell.as_ref().unwrap();
    let pe = cell.build.target_by_name("pEdge").unwrap();
    assert_eq!(cell.preflight().unwrap()[pe], Reach::OtherArm);

    // WHEN the Edit tab lists its configurations (seeded from the robot).
    let seed = app.state.robot.as_ref().unwrap().joints;
    let found = cell.conf_options(pe, &seed).unwrap();
    // THEN none is the programmed one, and the MoveL from pStart arrives in
    // a definite one.
    assert!(found.options.iter().all(|o| !o.programmed));
    assert_eq!(found.previous.as_deref(), Some("pStart"));
    let arrived = found.options[found.arrives.unwrap()];

    // WHEN "Show" is pressed on it: the robot stands there (JointState).
    {
        let state = &mut app.state;
        state
            .robot
            .as_mut()
            .unwrap()
            .set_joints(&mut state.station, arrived.joints);
    }
    let shown = joints_deg(&app, "IRB4600");
    for (a, b) in shown.iter().zip(arrived.joints) {
        assert!((a - b.to_degrees()).abs() < 1e-9, "{shown:?}");
    }

    // WHEN "Use" is pressed on it.
    let cell = app.state.cell.as_mut().unwrap();
    cell.set_target_conf(pe, arrived.conf).unwrap();
    // THEN the target is reached in its programmed configuration, the
    // MoveL arrives in it, and the program builds and runs.
    assert_eq!(cell.preflight().unwrap()[pe], Reach::Exact);
    let again = cell.conf_options(pe, &seed).unwrap();
    assert!(again.options[again.arrives.unwrap()].programmed);
    assert!(app.build_program().unwrap().success);
    app.perform(StationOp::SetJointValues {
        id: EntityId("IRB4600".to_owned()),
        joints: JointValues(vec![0.0; 6]),
    })
    .unwrap();
    // (A run that fails comes back as an error, and simulate_main unwraps.)
    assert!(simulate_main(&mut app).cycle_time_s > 0.0);

    // AND the written backup differs by one line: pEdge's robconf, its
    // position and orientation literals untouched.
    let exported = dir.join("cell-conf");
    let outcome = app.state.cell.as_ref().unwrap().export(&exported).unwrap();
    assert_eq!(outcome.changed, ["RAPID/TASK1/PROGMOD/Seams.mod"]);
    assert!(outcome.report.contains("configuration [0, 0, 0, 0] to ["));
    let module = "RAPID/TASK1/PROGMOD/Seams.mod";
    let old = std::fs::read_to_string(original.join(module)).unwrap();
    let new = std::fs::read_to_string(exported.join(module)).unwrap();
    let diff: Vec<(&str, &str)> = old
        .split("\r\n")
        .zip(new.split("\r\n"))
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(diff.len(), 1, "{diff:?}");
    let c = arrived.conf;
    let want = format!(
        "pEdge:=[[400,100,0],[0,0,1,0],[{},{},{},{}],[9E+09",
        c.cf1, c.cf4, c.cf6, c.cfx
    );
    assert!(diff[0].1.contains(&want), "{diff:?}");
}

#[test]
fn sc_m7_05_a_routine_is_auto_configured_in_one_step() {
    use openstation_app::imported::{ConfChange, write_sample_backup};
    let dir = scratch("sc-m7-05");
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    app.load_station(&original).unwrap();
    let seed = app.state.robot.as_ref().unwrap().joints;

    // GIVEN the routine that moves to pEdge (Seam_1: an approach computed
    // by Offs, then MoveL/MoveC along the seam).
    let cell = app.state.cell.as_mut().unwrap();
    let pe = cell.build.target_by_name("pEdge").unwrap();
    let routine = cell
        .build
        .moves
        .iter()
        .find(|m| m.target == Some(pe))
        .unwrap()
        .routine;

    // WHEN Auto-configure previews it.
    let plan = cell.auto_configure(routine, &seed).unwrap();
    // THEN it follows every MoveL/MoveC, four of them to declared targets,
    // two arriving as written; pStart and pEdge arrive in another axis-1
    // quadrant. The model has no [0,0,0,0] at either, so neither is
    // pre-selected, and nothing blocks writing them.
    assert_eq!(
        (plan.followed, plan.to_targets, plan.as_programmed),
        (5, 4, 2),
        "{plan:#?}"
    );
    assert!(plan.skipped.is_empty(), "{plan:#?}");
    let names: Vec<&str> = plan
        .rows
        .iter()
        .map(|r| cell.build.targets[r.target].name.as_str())
        .collect();
    assert_eq!(names, ["pStart", "pEdge"]);
    for r in &plan.rows {
        assert_eq!(r.change, ConfChange::Axis1, "{r:#?}");
        assert!(!r.programmed_possible && !r.suggested, "{r:#?}");
        assert_eq!(r.blocked, None, "{r:#?}");
    }
    // The proposal for pEdge is what the configuration chooser says the
    // MoveL from pStart arrives in.
    let found = cell.conf_options(pe, &seed).unwrap();
    assert_eq!(
        plan.rows[1].arrives,
        found.options[found.arrives.unwrap()].conf
    );

    // WHEN "Select all" and "Write 2 configuration(s)" are pressed.
    let chosen: Vec<_> = plan.rows.iter().map(|r| (r.target, r.arrives)).collect();
    assert_eq!(cell.set_target_confs(&chosen).unwrap(), 2);
    // THEN the change list names both targets (one undo step, below), a
    // new preview has nothing left to propose, and the program builds and
    // main runs.
    assert_eq!(cell.edits().len(), 2, "{:?}", cell.edits());
    assert!(
        cell.edits()
            .iter()
            .all(|e| e.contains("configuration [0, 0, 0, 0] to [")),
        "{:?}",
        cell.edits()
    );
    let after = cell.auto_configure(routine, &seed).unwrap();
    assert!(after.rows.is_empty(), "{after:#?}");
    assert_eq!(after.as_programmed, 4);
    assert!(app.build_program().unwrap().success);
    assert!(simulate_main(&mut app).cycle_time_s > 0.0);

    // AND the written backup differs in two lines of Seams.mod, each only
    // in its robconf.
    let exported = dir.join("cell-auto");
    let outcome = app.state.cell.as_ref().unwrap().export(&exported).unwrap();
    assert_eq!(outcome.changed, ["RAPID/TASK1/PROGMOD/Seams.mod"]);
    let module = "RAPID/TASK1/PROGMOD/Seams.mod";
    let old = std::fs::read_to_string(original.join(module)).unwrap();
    let new = std::fs::read_to_string(exported.join(module)).unwrap();
    let diff: Vec<(&str, &str)> = old
        .split("\r\n")
        .zip(new.split("\r\n"))
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(diff.len(), 2, "{diff:?}");
    for (a, b) in &diff {
        // [[x,y,z],[q],[conf],[extax]]: only the third group changes.
        let (a, b): (Vec<&str>, Vec<&str>) = (a.split("],[").collect(), b.split("],[").collect());
        assert_eq!(a.len(), b.len(), "{a:?} {b:?}");
        for (i, (x, y)) in a.iter().zip(&b).enumerate() {
            assert_eq!(x == y, i != 2, "group {i}: {x} / {y}");
        }
    }

    // AND one undo takes both back.
    let cell = app.state.cell.as_mut().unwrap();
    cell.undo().unwrap();
    assert!(cell.edits().is_empty());
    assert_eq!(cell.auto_configure(routine, &seed).unwrap().rows.len(), 2);
}

#[test]
fn sc_m2_05_gizmo_drags_parts_and_backup_targets_in_one_undo_history() {
    use glam::{DVec2, DVec3};
    use openstation_app::imported::write_sample_backup;
    use openstation_app::transform::{Space, Subject};
    use viewport::camera::ViewPreset;
    use viewport::gizmo::{AXIS_PX, Handle, Mode, Steps};
    const SIZE: DVec2 = DVec2::new(1280.0, 760.0);
    let dir = scratch("sc-m2-05");
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    app.load_station(&original).unwrap();
    let state = &mut app.state;
    state.add_demo_step_plate().unwrap();
    let plate = state.object_by_name("PlasmaPlate").unwrap();
    let pe = state
        .cell
        .as_ref()
        .unwrap()
        .build
        .target_by_name("pEdge")
        .unwrap();
    let texts = |s: &AppState| -> Vec<String> {
        s.cell
            .as_ref()
            .unwrap()
            .modules
            .iter()
            .map(|m| m.text.clone())
            .collect()
    };
    let imported_text = texts(state);
    let plate_start = state.station.world_pose(plate).unwrap();
    let pe_start = state.cell.as_ref().unwrap().build.targets[pe]
        .world
        .unwrap();
    let circles = |s: &AppState| {
        let m = s.station.object(plate).unwrap().mesh.unwrap();
        s.station.circles(m).len()
    };
    let holes = circles(state);
    assert!(holes > 0);
    // A top view centred on what is dragged; returns the gizmo's centre
    // and its axis length in mm.
    let look = |s: &mut AppState, subject: Subject, mode: Mode| {
        let at = s.subject_world(subject).unwrap().translation;
        s.camera.target = at;
        s.camera.set_preset(ViewPreset::Top);
        let g = s.gizmo_for(subject, mode, Space::World).unwrap();
        let l = g.layout(&s.camera, SIZE).unwrap();
        (l.centre, l.length)
    };

    // WHEN the STEP plate is dragged by its Y arrow, one axis length.
    let (c, len) = look(state, Subject::Object(plate), Mode::Move);
    assert!(state.begin_transform(
        Subject::Object(plate),
        Mode::Move,
        Space::World,
        Handle::Axis(1),
        c + DVec2::new(30.0, 0.0),
        SIZE
    ));
    state.drag_transform(c + DVec2::new(30.0 + AXIS_PX, 0.0), SIZE, None);
    state.finish_transform().unwrap();
    // THEN it moved that far along world Y, nothing else.
    let moved = state.station.world_pose(plate).unwrap();
    assert!((moved.translation - plate_start.translation - DVec3::Y * len).length() < 1e-6);

    // WHEN the backup's pEdge is dragged along world Y holding Ctrl
    // (10 mm steps).
    let (c, len) = look(state, Subject::CellTarget(pe), Mode::Move);
    assert!(state.begin_transform(
        Subject::CellTarget(pe),
        Mode::Move,
        Space::World,
        Handle::Axis(1),
        c + DVec2::new(30.0, 0.0),
        SIZE
    ));
    state.drag_transform(
        c + DVec2::new(30.0 + AXIS_PX, 3.0),
        SIZE,
        Some(Steps::default()),
    );
    // (Previewed, not yet patched.)
    assert_eq!(texts(state), imported_text);
    let status = state.finish_transform().unwrap().unwrap();
    assert!(status.contains("pEdge"), "{status}");
    // THEN its declaration moved it by a whole number of 10 mm steps,
    // the program still builds, and one line of one module changed.
    let step = (len / 10.0).round() * 10.0;
    let cell = state.cell.as_ref().unwrap();
    assert!(cell.build.is_clean());
    let now = cell.build.targets[pe].world.unwrap();
    assert!((now.translation - pe_start.translation - DVec3::Y * step).length() < 1e-6);
    let after_drag = texts(state);
    let changed: usize = imported_text
        .iter()
        .zip(&after_drag)
        .map(|(a, b)| a.lines().zip(b.lines()).filter(|(x, y)| x != y).count())
        .sum();
    assert_eq!(changed, 1);

    // WHEN the plate is scaled ×2 by its centre handle.
    let (c, _) = look(state, Subject::Object(plate), Mode::Scale);
    assert!(state.begin_transform(
        Subject::Object(plate),
        Mode::Scale,
        Space::World,
        Handle::Uniform,
        c + DVec2::new(10.0, 0.0),
        SIZE
    ));
    state.drag_transform(c + DVec2::new(20.0, 0.0), SIZE, None);
    state.finish_transform().unwrap();
    // THEN its holes stay exact circles.
    assert_eq!(circles(state), holes);

    // THEN Ctrl+Z walks back the scale, the program edit, the move, in
    // that order, and Ctrl+Y redoes the program edit to the same text.
    let mesh = |s: &AppState| s.station.object(plate).unwrap().mesh;
    let scaled_mesh = mesh(state);
    state.undo().unwrap();
    assert_ne!(mesh(state), scaled_mesh);
    assert_eq!(texts(state), after_drag);
    state.undo().unwrap();
    assert_eq!(texts(state), imported_text);
    assert!(state.cell.as_ref().unwrap().edits().is_empty());
    assert_eq!(state.station.world_pose(plate).unwrap(), moved);
    state.undo().unwrap();
    assert_eq!(state.station.world_pose(plate).unwrap(), plate_start);
    state.redo().unwrap();
    state.redo().unwrap();
    assert_eq!(texts(state), after_drag);
}

#[test]
fn sc_m7_02_backup_import_edit_simulate_export() {
    use openstation_app::imported::write_sample_backup;
    let dir = scratch("sc-m7-02");
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();

    // WHEN the backup folder is loaded through the facade.
    let mut app = AppAutomation::default();
    app.load_station(&original).unwrap();

    // THEN the robot, the work object and the targets are entities, and a
    // target sits at work object + local position in world coordinates.
    let names = entity_names(&app);
    for want in ["IRB4600", "wTable", "pStart", "pEdge", "pArcEnd", "pHome"] {
        assert!(names.iter().any(|n| n == want), "{want} missing: {names:?}");
    }
    assert_eq!(world_translation(&app, "wTable"), [1300.0, -250.0, 500.0]);
    let edge = world_translation(&app, "pEdge");
    assert_eq!(edge, [1700.0, -150.0, 500.0]);

    // The program builds and main runs: the torch goes on and off.
    let built = app.build_program().unwrap();
    assert!(built.success, "diagnostics: {:?}", built.diagnostics);
    let first = simulate_main(&mut app);
    assert!(first.cycle_time_s > 0.0);
    let torch: Vec<bool> = first
        .io_trace
        .iter()
        .filter(|(_, name, _)| name == "doTorch")
        .map(|(_, _, v)| *v == automation_api::SignalValue::Digital(true))
        .collect();
    assert_eq!(torch, [true, false], "torch trace {:?}", first.io_trace);

    // WHEN a target is moved 5 mm up in world Z.
    let ProbeValue::Pose(mut pose) = app
        .probe(&Probe::EntityPose(EntityId("pEdge".to_owned())))
        .unwrap()
    else {
        panic!("EntityPose answered with the wrong variant");
    };
    pose.translation_mm[2] += 5.0;
    app.perform(StationOp::SetEntityPose {
        id: EntityId("pEdge".to_owned()),
        pose,
    })
    .unwrap();

    // THEN it reads back at the new pose, still builds and still runs.
    let moved = world_translation(&app, "pEdge");
    assert!((moved[2] - 505.0).abs() < 1e-6, "pEdge at {moved:?}");
    assert!(app.build_program().unwrap().success);
    // A run starts from the robot's current joints: start this one from
    // the zero pose a freshly loaded cell starts from, to compare below.
    app.perform(StationOp::SetJointValues {
        id: EntityId("IRB4600".to_owned()),
        joints: JointValues(vec![0.0; 6]),
    })
    .unwrap();
    let second = simulate_main(&mut app);
    assert!(second.cycle_time_s > 0.0);

    // Refusals are actionable and change nothing.
    let err = app
        .perform(StationOp::SetEntityPose {
            id: EntityId("pEdge".to_owned()),
            pose: automation_api::Pose {
                translation_mm: [0.0; 3],
                rotation_wxyz: [0.0; 4],
            },
        })
        .unwrap_err();
    assert!(err.to_string().contains("quaternion"), "{err}");
    let err = app
        .perform(StationOp::SetEntityPose {
            id: EntityId("pNowhere".to_owned()),
            pose,
        })
        .unwrap_err();
    assert!(err.to_string().contains("pNowhere"), "{err}");
    assert!((world_translation(&app, "pEdge")[2] - 505.0).abs() < 1e-6);

    // WHEN the cell is exported (what the "Export backup" button calls).
    let cell = app.state.cell.as_ref().unwrap();
    let exported = dir.join("cell-edited");
    let outcome = cell.export(&exported).unwrap();
    assert_eq!(outcome.changed, ["RAPID/TASK1/PROGMOD/Seams.mod"]);
    assert!(outcome.report_path.is_file());
    assert!(outcome.report.contains("pEdge"), "{}", outcome.report);

    // THEN only the edited module differs, by exactly the edited line.
    let before = tree(&original);
    let after = tree(&exported);
    assert_eq!(
        before.keys().collect::<Vec<_>>(),
        after.keys().collect::<Vec<_>>()
    );
    for (path, bytes) in &before {
        if path == "RAPID/TASK1/PROGMOD/Seams.mod" {
            continue;
        }
        assert_eq!(&after[path], bytes, "{path} changed");
    }
    let old = String::from_utf8(before["RAPID/TASK1/PROGMOD/Seams.mod"].clone()).unwrap();
    let new = String::from_utf8(after["RAPID/TASK1/PROGMOD/Seams.mod"].clone()).unwrap();
    let diff: Vec<(&str, &str)> = old
        .split("\r\n")
        .zip(new.split("\r\n"))
        .filter(|(a, b)| a != b)
        .collect();
    assert_eq!(diff.len(), 1, "{diff:?}");
    assert!(diff[0].0.contains("pEdge:=[[400,100,0]"), "{diff:?}");
    assert!(diff[0].1.contains("pEdge:=[[400,100,5]"), "{diff:?}");
    assert_eq!(old.split("\r\n").count(), new.split("\r\n").count());

    // Exports never overwrite; a folder-read backup also exports as a
    // .tar, which reads back with the same edited module.
    let err = cell.export(&exported).unwrap_err();
    assert!(err.to_string().contains("exist"), "{err}");
    let tar = cell.export(&dir.join("cell-edited.tar")).unwrap();
    assert_eq!(tar.changed, ["RAPID/TASK1/PROGMOD/Seams.mod"]);
    let from_tar = openstation_app::imported::ImportedCell::open(&tar.dest).unwrap();
    let seams = from_tar
        .modules
        .iter()
        .find(|m| m.file_name == "Seams.mod")
        .unwrap();
    assert_eq!(seams.text, new);

    // And the export loads again with the edit in place and runs.
    let mut again = AppAutomation::default();
    again.load_station(&exported).unwrap();
    let reloaded = world_translation(&again, "pEdge");
    assert!((reloaded[2] - 505.0).abs() < 1e-6, "pEdge at {reloaded:?}");
    let third = simulate_main(&mut again);
    assert_eq!(third.log, second.log);
    assert_eq!(third.cycle_time_s, second.cycle_time_s);
}

#[test]
fn sc_m2_07_a_new_station_is_programmed_from_part_edges() {
    use glam::DVec3;
    use openstation_app::edgepath::{Direction, EdgePathSettings};
    use openstation_app::modeling::{AxisAlign, NewStation};
    use openstation_app::program::MoveKind;
    use station_model::scene::{ObjectKind, Pose};
    use station_model::shapes::ShapeSpec;
    use station_model::toolpath::{Lead, LeadKind, Seg, Side, ToolpathOptions};

    let dir = scratch("sc-m2-07");
    // GIVEN File ▸ New station with the dialog's robot and a table.
    let spec = NewStation {
        name: "EdgeCell".to_owned(),
        table: true,
        ..NewStation::default()
    };
    let mut app = AppAutomation::new(AppState::new_station(&spec).unwrap());
    assert!(entity_names(&app).iter().any(|n| n == "Table"));

    // WHEN a 400 × 300 × 20 plate is created on the table, and a Ø80 boss
    // created elsewhere is aligned centred on top of the plate.
    let (plate, plate_name) = app
        .state
        .add_shape(
            &ShapeSpec::Box {
                size: DVec3::new(400.0, 300.0, 20.0),
            },
            ObjectKind::Part,
            Pose::from_translation(DVec3::new(1400.0, -150.0, 720.0)),
        )
        .unwrap();
    let (boss, boss_name) = app
        .state
        .add_shape(
            &ShapeSpec::Cylinder {
                radius: 40.0,
                height: 30.0,
            },
            ObjectKind::Part,
            Pose::from_translation(DVec3::new(900.0, 700.0, 0.0)),
        )
        .unwrap();
    app.state
        .align_object(
            boss,
            plate,
            [AxisAlign::Centre, AxisAlign::Centre, AxisAlign::After],
        )
        .unwrap();
    // THEN, read through the hook, the boss stands centred on the plate.
    let at = DVec3::from_array(world_translation(&app, &boss_name));
    assert!(
        (at - DVec3::new(1600.0, 0.0, 740.0)).length() < 1e-9,
        "{at}"
    );
    assert_eq!(
        world_translation(&app, &plate_name),
        [1400.0, -150.0, 720.0]
    );

    // WHEN the Path from edges tool takes the plate's top loop from one
    // click on its front edge, and the boss's top rim from a click at 45°;
    // clockwise from the clicks, an outside arc lead-in, a line lead-out
    // and 5 mm overlap.
    app.state.ensure_edge_curves();
    let front = DVec3::new(1500.0, -150.0, 740.0);
    let pick = app.state.edge_near(plate, front, DVec3::Z).unwrap();
    let mut picks = app.state.edge_loop(&pick);
    assert_eq!(picks.len(), 4, "the plate's four top edges");
    let h = 40.0 * std::f64::consts::FRAC_1_SQRT_2;
    let rim_at = DVec3::new(1600.0 + h, h, 770.0);
    picks.push(app.state.edge_near(boss, rim_at, DVec3::Z).unwrap());
    let s = EdgePathSettings {
        name: "Outline".to_owned(),
        direction: Direction::Cw,
        toolpath: ToolpathOptions {
            lead_in: Lead {
                kind: LeadKind::Arc,
                size: 15.0,
                side: Side::Outside,
            },
            lead_out: Lead {
                kind: LeadKind::Line,
                size: 10.0,
                side: Side::Outside,
            },
            overlap_mm: 5.0,
            ..ToolpathOptions::default()
        },
        ..EdgePathSettings::default()
    };
    let plan = app.state.plan_edge_path(&picks, &s).unwrap();
    assert_eq!(plan.contours.len(), 2);
    assert!(
        plan.contours.iter().all(|c| c.area_about(DVec3::Z) < 0.0),
        "both clockwise seen from above"
    );
    assert_eq!(plan.unreachable(), 0, "{:?}", plan.reach);
    let made = app.state.create_edge_path(&picks, &s).unwrap();

    // THEN one new path with its targets, every one reached; it approaches
    // with a joint move, cuts the rim with MoveC and ends on a stop point;
    // each contour starts where it was clicked.
    assert_eq!((made.name.as_str(), made.unreachable), ("Outline", 0));
    let path = app.state.program.paths.last().unwrap();
    assert_eq!(path.name, "Outline");
    assert_eq!(path.rows.len(), made.moves);
    assert_eq!(path.rows[0].kind, MoveKind::Joint);
    let arcs = path
        .rows
        .iter()
        .filter(|r| matches!(r.kind, MoveKind::Circular { .. }))
        .count();
    assert!(arcs >= 3, "lead-in arcs and the rim: {arcs}");
    assert_eq!(path.rows.last().unwrap().zone, "fine");
    let names = entity_names(&app);
    let targets: Vec<&String> = names.iter().filter(|n| n.starts_with("Target_")).collect();
    assert_eq!(targets.len(), made.targets);
    let has_target_at = |p: DVec3| {
        targets
            .iter()
            .any(|n| (DVec3::from_array(world_translation(&app, n)) - p).length() < 1e-6)
    };
    assert!(
        has_target_at(front),
        "the plate contour starts at the click"
    );
    assert!(has_target_at(rim_at), "the rim starts at the click");

    // AND the program builds and main runs it on the virtual controller.
    let build = app.build_program().unwrap();
    assert!(build.success, "{:?}", build.diagnostics);
    let run = simulate_main(&mut app);
    assert!(run.cycle_time_s > 0.0);
    let moves = |log: &[String]| log.iter().filter(|l| l.starts_with("Move")).count();
    assert_eq!(moves(&run.log), made.moves, "{:?}", run.log);
    assert!(
        run.log.iter().any(|l| l.starts_with("MoveC")),
        "{:?}",
        run.log
    );

    // AND saved and reopened, the station keeps its name, its paths in
    // order and the boss's exact rim; the program still builds and runs.
    let file = dir.join("edge-cell.ostation");
    archive::save_file(&app.state, &file).unwrap();
    let mut again = AppAutomation::default();
    again.load_station(&file).unwrap();
    assert_eq!(again.state.station_name.as_deref(), Some("EdgeCell"));
    let paths: Vec<(&str, usize)> = again
        .state
        .program
        .paths
        .iter()
        .map(|p| (p.name.as_str(), p.rows.len()))
        .collect();
    assert_eq!(paths, [("Path_10", 0), ("Outline", made.moves)]);
    assert!(again.build_program().unwrap().success);
    assert_eq!(moves(&simulate_main(&mut again).log), made.moves);
    let boss_again = again
        .state
        .station
        .objects()
        .iter()
        .find(|o| o.name == boss_name)
        .unwrap()
        .id;
    again.state.ensure_edge_curves();
    let rim = again.state.edge_near(boss_again, rim_at, DVec3::Z).unwrap();
    let replanned = again.state.plan_edge_path(&[rim], &s).unwrap();
    assert!(
        replanned.contours[0]
            .segs
            .iter()
            .all(|g| matches!(g, Seg::Arc { .. })),
        "the rim is still exact arcs"
    );

    // AND one undo takes the path and all its targets away.
    app.state.undo().unwrap();
    assert!(app.state.program.paths.iter().all(|p| p.name != "Outline"));
    assert!(entity_names(&app).iter().all(|n| !n.starts_with("Target_")));
}

#[test]
fn sc_m7_06_a_path_from_part_edges_goes_into_a_backup() {
    use glam::DVec3;
    use openstation_app::edgepath::{BackupTarget, EdgePathSettings};
    use openstation_app::imported::write_sample_backup;
    use station_model::scene::{ObjectKind, Pose};
    use station_model::shapes::ShapeSpec;
    use station_model::toolpath::{Lead, LeadKind, Side, ToolpathOptions};

    let dir = scratch("sc-m7-06");
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    app.load_station(&original).unwrap();

    // GIVEN the synthetic sample backup open, and a 300 × 200 × 10 plate
    // created on its work object wTable, 50 mm in from the frame's origin.
    let wobj = DVec3::from_array(world_translation(&app, "wTable"));
    let corner = wobj + DVec3::new(50.0, 50.0, 0.0);
    let (plate, _) = app
        .state
        .add_shape(
            &ShapeSpec::Box {
                size: DVec3::new(300.0, 200.0, 10.0),
            },
            ObjectKind::Part,
            Pose::from_translation(corner),
        )
        .unwrap();

    // WHEN the plate's top loop is picked with one click and made into a
    // new procedure Outline in Seams.mod, with the backup's torch in
    // wTable and a 10 mm outside line lead-in.
    app.state.ensure_edge_curves();
    let click = corner + DVec3::new(150.0, 0.0, 10.0);
    let pick = app.state.edge_near(plate, click, DVec3::Z).unwrap();
    let picks = app.state.edge_loop(&pick);
    assert_eq!(picks.len(), 4);
    let cell = app.state.cell.as_ref().unwrap();
    let module = cell
        .modules
        .iter()
        .position(|m| m.file_name == "Seams.mod")
        .unwrap();
    let frame = cell.build.frames.iter().position(|f| f.name == "wTable");
    assert!(frame.is_some());
    let into = BackupTarget {
        module,
        tool: "tTorch".to_owned(),
        frame,
    };
    // The panel offers exactly these first: what the backup's moves use most.
    assert_eq!(app.state.backup_defaults(), Some(into.clone()));
    let s = EdgePathSettings {
        name: "Outline".to_owned(),
        toolpath: ToolpathOptions {
            lead_in: Lead {
                kind: LeadKind::Line,
                size: 10.0,
                side: Side::Outside,
            },
            ..ToolpathOptions::default()
        },
        ..EdgePathSettings::default()
    };
    let made = app
        .state
        .create_edge_path_in_backup(&picks, &s, &into)
        .unwrap();

    // THEN the robot reaches every target with the torch, the backup
    // builds, and the new procedure runs on its own on the virtual
    // controller, as main still does.
    assert_eq!((made.name.as_str(), made.unreachable), ("Outline", 0));
    assert!(made.targets >= made.moves);
    let build = app.build_program().unwrap();
    assert!(build.success, "{:?}", build.diagnostics);
    let run = app
        .simulate(&SimulationRequest {
            entry: "Outline".to_owned(),
            timeout_s: 30.0,
        })
        .unwrap();
    let moves = run.log.iter().filter(|l| l.starts_with("Move")).count();
    assert_eq!(moves, made.moves, "{:?}", run.log);
    simulate_main(&mut app);

    // AND every target sits in the plate's top face or above it, the four
    // corners among them, read back through the hook in world.
    let top = corner.z + 10.0;
    let names: Vec<String> = (1..=made.targets)
        .map(|k| format!("Outline_{}", k * 10))
        .collect();
    let world: Vec<DVec3> = names
        .iter()
        .map(|n| DVec3::from_array(world_translation(&app, n)))
        .collect();
    assert!(
        world
            .iter()
            .all(|p| p.z > top - 1e-6 && p.z < top + 50.0 + 1e-6)
    );
    for c in [
        DVec3::new(0.0, 0.0, 10.0),
        DVec3::new(300.0, 0.0, 10.0),
        DVec3::new(300.0, 200.0, 10.0),
        DVec3::new(0.0, 200.0, 10.0),
    ] {
        let want = corner + c;
        assert!(
            world.iter().any(|p| (*p - want).length() < 1e-6),
            "corner {want}"
        );
    }

    // AND the written backup differs only in Seams.mod, only by added
    // lines: the declarations before the first routine, the procedure
    // before ENDMODULE, every line ending CRLF like the controller's.
    let exported = dir.join("cell-outline");
    let outcome = app.state.cell.as_ref().unwrap().export(&exported).unwrap();
    assert_eq!(outcome.changed, ["RAPID/TASK1/PROGMOD/Seams.mod"]);
    let rel = "RAPID/TASK1/PROGMOD/Seams.mod";
    let old = std::fs::read_to_string(original.join(rel)).unwrap();
    let new = std::fs::read_to_string(exported.join(rel)).unwrap();
    assert!(!new.replace("\r\n", "").contains('\n'), "mixed line ends");
    let mut rest = new.split("\r\n");
    for line in old.split("\r\n") {
        assert!(rest.any(|l| l == line), "{line:?} lost or moved");
    }
    let decl = new.find("CONST robtarget Outline_10").unwrap();
    let seam = new.find("PROC Seam_1()").unwrap();
    let proc_at = new.find("PROC Outline()").unwrap();
    let end = new.find("ENDMODULE").unwrap();
    assert!(decl < seam && seam < proc_at && proc_at < end, "{new}");
    assert_eq!(
        new.matches("CONST robtarget Outline_").count(),
        made.targets
    );
    assert!(new.contains("tTorch \\WObj:=wTable;"), "{new}");

    // AND the export opens again, builds, and its targets are where they
    // were made.
    let mut again = AppAutomation::default();
    again.load_station(&exported).unwrap();
    assert!(again.build_program().unwrap().success);
    for (n, p) in names.iter().zip(&world) {
        let q = DVec3::from_array(world_translation(&again, n));
        assert!((q - *p).length() < 1e-3, "{n}: {q} vs {p}");
    }

    // AND one undo takes the procedure and its targets out again.
    app.state.undo().unwrap();
    let cell = app.state.cell.as_ref().unwrap();
    assert!(cell.name_free("Outline") && cell.name_free("Outline_10"));
    assert_eq!(cell.modules[module].text, cell.modules[module].original);
}

#[test]
fn sc_m7_07_an_imported_backups_path_is_edited_like_a_stations() {
    use glam::{DQuat, DVec3};
    use openstation_app::imported::{InsertAt, write_sample_backup};
    use program_ir::ir::MotionKind;
    use station_model::scene::Pose;

    let dir = scratch("sc-m7-07");
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    app.load_station(&original).unwrap();
    let seam = |app: &AppAutomation| {
        let c = app.state.cell.as_ref().unwrap();
        let r = c.build.routine_by_name("Seam_1").unwrap();
        (r, c.build.routines[r].moves.clone())
    };
    let (r, moves) = seam(&app);
    let before = moves.len();

    // WHEN the robot is put on pEdge and a MoveL is taught at the end of
    // Seam_1, a MoveJ to pStart is added after the first move, that move
    // is moved one place later, the routine is reversed, and the whole
    // path is turned 5° about its centre and moved 20 mm along Y.
    let cell = app.state.cell.as_ref().unwrap();
    let edge = cell.build.target_by_name("pEdge").unwrap();
    let start = cell.build.target_by_name("pStart").unwrap();
    let (joints, _) = cell.joints_for_target(edge, &[0.0; 6]).unwrap().unwrap();
    let edge_world = cell.build.targets[edge].world.unwrap();
    let robot = app.state.robot.as_mut().unwrap();
    robot.set_joints(&mut app.state.station, joints);
    let style = app.state.backup_move_style(r, None).unwrap();
    let taught = app.state.backup_teach(InsertAt::End(r), &style).unwrap();
    let mut j = style.clone();
    j.kind = MotionKind::Joint;
    let added = app
        .state
        .backup_add_move(InsertAt::After(moves.start), &j, start)
        .unwrap();
    assert_eq!(added.index, moves.start + 1);
    let cell = app.state.cell.as_mut().unwrap();
    assert_eq!(
        cell.shift_move(added.index, false).unwrap(),
        added.index + 1
    );
    cell.reverse_routine(r).unwrap();
    let centre = cell.routine_centre(r).unwrap();
    let turn = DQuat::from_rotation_z(5f64.to_radians());
    let delta = Pose {
        rotation: turn,
        translation: centre - turn * centre + DVec3::new(0.0, 20.0, 0.0),
    };
    let targets = cell.routine_targets(r).len();
    assert_eq!(
        app.state.backup_transform_routine(r, delta).unwrap(),
        targets
    );

    // THEN the backup builds with two more moves; the taught target is
    // the TCP's whole pose (position and orientation) moved with the path;
    // Seam_1 and main still run on the virtual controller.
    let build = app.build_program().unwrap();
    assert!(build.success, "{:?}", build.diagnostics);
    let (_, moves) = seam(&app);
    assert_eq!(moves.len(), before + 2);
    let cell = app.state.cell.as_ref().unwrap();
    let t10 = cell.build.target_by_name(&taught.target).unwrap();
    let got = cell.build.targets[t10].world.unwrap();
    let want = delta.compose(edge_world);
    assert!((got.translation - want.translation).length() < 1e-3);
    assert!(got.rotation.angle_between(want.rotation) < 1e-5);
    let run = app
        .simulate(&SimulationRequest {
            entry: "Seam_1".to_owned(),
            timeout_s: 30.0,
        })
        .unwrap();
    assert_eq!(
        run.log.iter().filter(|l| l.starts_with("Move")).count(),
        before + 2,
        "{:?}",
        run.log
    );
    simulate_main(&mut app);

    // AND every edit was one undo step of the one history, and the
    // written backup reopens, builds, and has the new target.
    assert_eq!(app.state.journal.undo_len(), 5);
    let exported = dir.join("cell-edited");
    let outcome = app.state.cell.as_ref().unwrap().export(&exported).unwrap();
    assert_eq!(outcome.changed, ["RAPID/TASK1/PROGMOD/Seams.mod"]);
    let mut again = AppAutomation::default();
    again.load_station(&exported).unwrap();
    assert!(again.build_program().unwrap().success);
    let reopened = again.state.cell.as_ref().unwrap();
    let t = reopened.build.target_by_name(&taught.target).unwrap();
    let w = reopened.build.targets[t].world.unwrap();
    assert!((w.translation - got.translation).length() < 1e-3);
    for _ in 0..5 {
        app.state.undo().unwrap();
    }
    assert!(!app.state.cell.as_ref().unwrap().is_changed());
}

#[test]
fn sc_m2_08_a_program_from_scratch_goes_to_a_controller_backup_tar() {
    use glam::{DQuat, DVec3};
    use openstation_app::imported::{ImportedCell, write_sample_backup};
    use openstation_app::modeling::NewStation;
    use openstation_app::program::MoveKind;
    use openstation_app::robot::ToolDef;
    use openstation_app::workflow::{Pattern, RapidStatus};
    use station_model::scene::Pose;

    let dir = scratch("sc-m2-08");
    // GIVEN an empty new station whose robot carries a 250 mm torch.
    let tool = ToolDef {
        name: "tTorch".to_owned(),
        tframe: Pose::from_translation(DVec3::new(0.0, 0.0, 250.0)),
        mass_kg: 2.5,
        cog: DVec3::new(0.0, 0.0, 100.0),
    };
    let spec = NewStation {
        name: "Scratch".to_owned(),
        tool: Some(tool),
        ..NewStation::default()
    };
    let mut app = AppAutomation::new(AppState::new_station(&spec).unwrap());
    assert!(!entity_names(&app).iter().any(|n| n == "Table"));

    // WHEN two targets are created (tool pointing down) with MoveL moves,
    // the path is repeated 3 × 2 at 60 / 80 mm, synchronized to RAPID, and
    // written into the sample controller backup as a .tar.
    let down = DQuat::from_rotation_x(std::f64::consts::PI);
    for p in [
        DVec3::new(1300.0, -100.0, 600.0),
        DVec3::new(1300.0, 50.0, 600.0),
    ] {
        let (id, _) = app
            .state
            .create_target(
                "",
                Pose {
                    translation: p,
                    rotation: down,
                },
                None,
            )
            .unwrap();
        assert!(app.state.add_move(0, id, MoveKind::Linear));
    }
    let made = app
        .state
        .pattern_path(
            0,
            &Pattern {
                count_a: 3,
                step_a: DVec3::new(60.0, 0.0, 0.0),
                count_b: 2,
                step_b: DVec3::new(0.0, 0.0, 80.0),
                in_work_object: false,
                ..Pattern::default()
            },
        )
        .unwrap();
    assert_eq!((made.paths.len(), made.targets, made.moves), (5, 10, 10));
    app.state.sync_to_rapid().unwrap();
    assert_eq!(app.state.rapid_status(), RapidStatus::InSync);
    let base = dir.join("controller");
    write_sample_backup(&base).unwrap();
    let dest = dir.join("scratch.tar");
    let (out, removed) = app.state.write_into_backup(&base, &dest).unwrap();

    // THEN the program builds and runs with the torch: all six paths, each
    // move ending with the TCP on its target's whole pose.
    let build = app.build_program().unwrap();
    assert!(build.success, "{:?}", build.diagnostics);
    let run = simulate_main(&mut app);
    assert_eq!(run.log.iter().filter(|l| l.starts_with("Move")).count(), 12);
    // AND the .tar holds the code as the task's program: the module with
    // main replaced, the other program module gone, the system module
    // kept; it opens again, builds, and declares the torch.
    assert_eq!(out.changed, ["RAPID/TASK1/PROGMOD/MainModule.mod"]);
    assert_eq!(removed, ["Seams.mod"]);
    let cell = ImportedCell::open(&dest).unwrap();
    assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
    let main = cell
        .modules
        .iter()
        .find(|m| m.file_name == "MainModule.mod")
        .unwrap();
    assert!(
        main.text
            .contains("PERS tooldata tTorch := [TRUE, [[0, 0, 250]")
    );
    assert!(main.text.contains("MoveL Target_10, v200, z1, tTorch;"));
    assert_eq!(
        cell.build
            .routines
            .iter()
            .filter(|r| r.name.starts_with("Path_"))
            .count(),
        6
    );
    // AND without any backup, the program goes into a package .tar of its
    // own that opens again, builds, and runs main.
    let pkg = app
        .state
        .write_program_tar(&dir.join("Package.tar"))
        .unwrap();
    assert!(pkg.files.iter().any(|f| f.ends_with("MainModule.pgf")));
    let mut own = ImportedCell::open(&pkg.dest).unwrap();
    assert!(own.build.is_clean(), "{:#?}", own.build.diagnostics);
    let report = own
        .simulate(&openstation_app::imported::RunSettings::default())
        .unwrap();
    assert!(report.error.is_none(), "{:?}", report.error);
    // AND a later change in the visual program is flagged until synced.
    app.state.program.paths[0].rows[0].speed = "v50".to_owned();
    assert_eq!(app.state.rapid_status(), RapidStatus::VisualChanged);
}

#[test]
fn sc_m7_08_tool_orientation_is_optimized_and_a_work_object_is_measured() {
    use glam::DVec3;
    use openstation_app::imported::{ImportedCell, RunSettings, write_sample_backup};
    use openstation_app::optimize::{SpinOptions, best_profile, verdict};

    let dir = scratch("sc-m7-08");
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    app.load_station(&original).unwrap();
    let cell = app.state.cell.as_ref().unwrap();
    let seam = cell.build.routine_by_name("Seam_1").unwrap();

    // WHEN Seam_1's turn map is made and a profile chosen (with one point
    // pinned 60° off), and the turns are applied.
    let o = SpinOptions::default();
    let plan = app.state.spin_plan_backup(seam, &o).unwrap();
    assert_eq!(plan.map.spins_deg.len(), 72);
    let mut pins = vec![None; plan.points.len()];
    pins[2] = Some(plan.map.spin_index(60.0));
    let profile = best_profile(&plan.map, &o, &pins).unwrap();
    let v = verdict(&plan.map, &profile, &o);
    assert_eq!((v.unreachable, v.flips), (0, 0));
    assert_eq!(profile[2], plan.map.spin_index(60.0));
    let turned = app.state.apply_spins(&plan, &profile).unwrap();
    assert!(turned >= 1);

    // AND a work object is measured from three points.
    let o3 = DVec3::new(1200.0, -300.0, 500.0);
    let name = app
        .state
        .work_object_from_points(
            "wJig",
            [o3, o3 + DVec3::X * 250.0, o3 + DVec3::Y * 150.0],
            Some(0),
        )
        .unwrap();

    // THEN the backup builds and main runs; every point keeps its place
    // and tool axis; the written configuration is the planned one; the
    // work object sits on the measured origin; the export reopens.
    assert!(app.build_program().unwrap().success);
    simulate_main(&mut app);
    let cell = app.state.cell.as_ref().unwrap();
    for (i, p) in plan.points.iter().enumerate() {
        let openstation_app::optimize::SpinPoint::Cell(t) = p else {
            panic!("a backup plan has backup targets")
        };
        let now = cell.build.targets[*t].world.unwrap();
        let joints = plan.map.cells[i][profile[i]].joints.unwrap();
        let c = kine::ik::conf_data(cell.robot(), &joints).unwrap();
        assert_eq!(
            cell.build.targets[*t].robconf,
            [c.cf1, c.cf4, c.cf6, c.cfx].map(f64::from)
        );
        let spun = openstation_app::optimize::spun(
            ImportedCell::open(&original).unwrap().build.targets[*t]
                .world
                .unwrap(),
            plan.map.spins_deg[profile[i]],
        );
        assert!((now.translation - spun.translation).length() < 1e-3);
        assert!(now.rotation.angle_between(spun.rotation) < 1e-6);
    }
    let f = cell.build.frames.iter().find(|f| f.name == name).unwrap();
    assert!((f.world.translation - o3).length() < 1e-6);
    let out = cell.export(&dir.join("optimized")).unwrap();
    assert_eq!(out.changed.len(), 2);
    let mut again = ImportedCell::open(&out.dest).unwrap();
    assert!(again.build.is_clean());
    assert!(
        again
            .simulate(&RunSettings::default())
            .unwrap()
            .error
            .is_none()
    );
    // AND both edits undo, one step each.
    assert!(app.state.undo().is_ok());
    assert!(app.state.undo().is_ok());
    assert!(!app.state.cell.as_ref().unwrap().is_changed());
}

/// SC-M7-09: the Code tab's index offers routines declared in other
/// modules, goes to their definitions, and an edit made with them builds,
/// runs and exports.
#[test]
fn sc_m7_09_code_completion_offers_routines_from_other_modules() {
    use openstation_app::codeassist::{CodeIndex, SymbolKind, insertion};
    use openstation_app::imported::{ImportedCell, RunSettings, write_sample_backup};
    use openstation_app::program::{SPEEDS, ZONES};

    let dir = scratch("sc-m7-09");
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    app.load_station(&original).unwrap();
    let owned: Vec<(String, String)> = app
        .state
        .cell
        .as_ref()
        .unwrap()
        .modules
        .iter()
        .map(|m| (m.file_name.clone(), m.text.clone()))
        .collect();
    let list: Vec<(String, &str)> = owned.iter().map(|(n, t)| (n.clone(), t.as_str())).collect();
    let index = CodeIndex::build(&list, &SPEEDS, &ZONES);

    // WHEN "To" is typed in MainModule.
    let offered = index.complete("To", 12);
    let names: Vec<&str> = offered.iter().map(|s| s.name.as_str()).collect();
    // THEN Service.sys's two routines come first, as procedures there.
    assert_eq!(names[..2], ["TorchOn", "TorchOff"]);
    for s in &offered[..2] {
        assert_eq!(s.kind, SymbolKind::Procedure);
        assert_eq!(s.module.as_deref(), Some("Service.sys"));
    }
    // AND the manual's names follow (tooldata, a data type).
    assert!(
        offered
            .iter()
            .any(|s| s.name == "tooldata" && s.kind == SymbolKind::DataType)
    );
    // AND go to definition finds Seam_1 in Seams.mod, on its PROC line.
    let def = index.definition("seam_1").unwrap();
    assert_eq!(def.module.as_deref(), Some("Seams.mod"));
    assert_eq!(def.line, Some(7));
    let seams = def.module_index.unwrap();
    assert!(list[seams].1[def.offset.unwrap()..].starts_with("Seam_1"));

    // WHEN both suggestions are inserted into main and applied.
    let main_i = list
        .iter()
        .position(|(_, t)| t.contains("PROC main("))
        .unwrap();
    let mut text = owned[main_i].1.clone();
    let at = text.find("PROC main()").unwrap() + "PROC main()\n".len();
    let calls = format!(
        "        {}\n        {}\n",
        insertion(offered[0]),
        insertion(offered[1])
    );
    assert_eq!(calls.trim(), "TorchOn;\n        TorchOff;");
    text.insert_str(at, &calls);
    app.state
        .edit_backup(|c| c.set_module_text(main_i, text))
        .unwrap();

    // THEN it builds clean and main runs.
    assert!(app.build_program().unwrap().success);
    simulate_main(&mut app);
    // AND the export changes MainModule only; one undo returns.
    let out = app
        .state
        .cell
        .as_ref()
        .unwrap()
        .export(&dir.join("coded"))
        .unwrap();
    assert_eq!(out.changed.len(), 1);
    let mut again = ImportedCell::open(&out.dest).unwrap();
    assert!(again.build.is_clean());
    assert!(
        again
            .simulate(&RunSettings::default())
            .unwrap()
            .error
            .is_none()
    );
    assert!(app.state.undo().is_ok());
    assert!(!app.state.cell.as_ref().unwrap().is_changed());
}

/// SC-M7-10: copy, paste and drag in the program, calls between paths,
/// the reach and configuration check with a run, a backup's routines
/// copied, pasted and moved, parts exported as STL, unsaved work kept.
#[test]
fn sc_m7_10_clipboard_calls_reach_check_and_exports() {
    use glam::{DQuat, DVec3};
    use openstation_app::clipboard::PasteAt;
    use openstation_app::imported::{ImportedCell, InsertAt, RunSettings, write_sample_backup};
    use openstation_app::program::{MoveKind, PathStep, ProgramPath, ProgramRow};
    use openstation_app::reach::{Verdict, check_station};
    use openstation_app::recovery::Recovery;
    use station_model::scene::Pose;

    let dir = scratch("sc-m7-10");
    let mut app = AppAutomation::new(AppState::demo());

    // GIVEN the demo station. WHEN Path_10 is copied and pasted after it.
    let clip = app.state.copy_paths(&[0]).unwrap();
    assert!(clip.text.starts_with("PROC Path_10()"), "{}", clip.text);
    let pasted = app
        .state
        .paste(
            &clip,
            PasteAt {
                path: Some(0),
                pos: None,
            },
        )
        .unwrap();
    // THEN Path_10_2 follows it, with the same moves (same targets).
    assert_eq!(app.state.program.paths[pasted.paths[0]].name, "Path_10_2");
    // WHEN the copy is dropped on a new path (a call), and a target is
    // dropped on that path before the call.
    let caller = app.state.add_path();
    app.state.add_call(caller, 1, None).unwrap();
    let t20 = app.state.target_by_name("Target_20").unwrap();
    app.state
        .insert_steps(
            caller,
            Some(0),
            vec![PathStep::Move(ProgramRow::new(
                t20,
                MoveKind::Joint,
                "v1000",
                "z50",
            ))],
            "drop",
        )
        .unwrap();
    // THEN the RAPID calls Path_10_2 after the move, and main runs.
    let src = openstation_app::program::generate_source(
        &app.state.station,
        app.state.robot.as_ref(),
        &app.state.program,
    )
    .unwrap();
    let body = &src[src.find("PROC Path_20()").unwrap()..];
    assert!(body.find("MoveJ Target_20").unwrap() < body.find("Path_10_2;").unwrap());
    let report = simulate_main(&mut app);
    assert!(report.cycle_time_s > 0.0);
    // AND the copy cannot call its caller back (a loop).
    assert!(app.state.add_call(1, caller, None).is_err());
    // AND the reach check made with the run is clean.
    let check = check_station(&app.state, None).unwrap();
    assert!(check.is_clean(), "{check:#?}");

    // WHEN a line behind the robot needs the other arm configuration.
    let tool_down = DQuat::from_rotation_x(std::f64::consts::PI);
    let at = |deg: f64| {
        let r = deg.to_radians();
        Pose {
            translation: DVec3::new(1000.0 * r.cos(), 1000.0 * r.sin(), 1600.0),
            rotation: tool_down,
        }
    };
    let s = app.state.station.add_target("Behind_left", at(170.0), None);
    let e = app
        .state
        .station
        .add_target("Behind_right", at(-170.0), None);
    let mut behind = ProgramPath::new("Behind");
    behind.rows = vec![
        ProgramRow::new(s, MoveKind::Joint, "v1000", "fine"),
        ProgramRow::new(e, MoveKind::Linear, "v200", "fine"),
    ];
    app.state.program.paths.push(behind);
    let i = app.state.program.paths.len() - 1;
    let robot = app.state.robot.as_ref().unwrap();
    let facing = kine::ik::solve_flange(&robot.model, &robot.flange_for_target(at(170.0)))
        .unwrap()
        .solutions
        .into_iter()
        .find(|x| x.joints[0] > 2.5)
        .unwrap();
    app.state.program.confs.insert(s, facing.conf);
    // THEN the check suggests another configuration where it starts …
    let check = check_station(&app.state, Some(i)).unwrap();
    assert_eq!(check.rows[1].verdict, Verdict::Suggest, "{check:#?}");
    let suggestions = check.suggestions();
    assert_eq!(suggestions[0].target, s);
    // … and with it applied the path runs.
    assert_eq!(app.state.apply_conf_suggestions(&suggestions), 1);
    assert!(check_station(&app.state, Some(i)).unwrap().is_clean());
    let robot = app.state.robot.as_ref().unwrap();
    let run = openstation_app::program::simulate_path(
        &app.state.station,
        robot,
        &app.state.program,
        "Behind",
    )
    .unwrap();
    assert!(run.report.error.is_none(), "{:?}", run.report.error);

    // WHEN the station is saved and opened again: calls and the given
    // configuration come back (format 4), and the RAPID is the same.
    let file = dir.join("calls.ostation");
    archive::save_file(&app.state, &file).unwrap();
    let back = archive::load_file(&file).unwrap();
    assert_eq!(back.program.paths[caller].calls.len(), 1);
    assert_eq!(back.program.confs.len(), 1);
    let again = openstation_app::program::generate_source(
        &back.station,
        back.robot.as_ref(),
        &back.program,
    )
    .unwrap();
    let now = openstation_app::program::generate_source(
        &app.state.station,
        app.state.robot.as_ref(),
        &app.state.program,
    )
    .unwrap();
    assert_eq!(again, now);

    // WHEN the parts are exported as STL.
    let stl = dir.join("parts.stl");
    let x = app.state.export_geometry(&[], &stl).unwrap();
    // THEN they read back with the same triangles.
    let read = station_model::import::import_file(&stl, None).unwrap();
    assert_eq!(read.mesh.triangle_count(), x.triangles);

    // WHEN unsaved work is copied by the autosave and the run ends badly.
    let saves = dir.join("autosave");
    let crashed = Recovery::start(saves.clone(), "77");
    crashed
        .save(&archive::save_text(&app.state).unwrap())
        .unwrap();
    drop(crashed);
    let next = Recovery::start(saves, "78");
    // THEN the next run finds it (Windows: by its free lock) and it opens.
    if cfg!(windows) {
        let left = next.left_behind();
        assert_eq!(left.len(), 1);
        let recovered = archive::load_file(&left[0]).unwrap();
        assert_eq!(recovered.program.paths.len(), app.state.program.paths.len());
    }

    // GIVEN the sample backup. WHEN Seam_1's first two moves are copied
    // and pasted into a new routine, and its last move is dragged there.
    let original = dir.join("cell");
    write_sample_backup(&original).unwrap();
    let mut app = AppAutomation::default();
    app.load_station(&original).unwrap();
    let cell = app.state.cell.as_ref().unwrap();
    let seam = cell.build.routine_by_name("Seam_1").unwrap();
    let first = cell.build.routines[seam].moves.start;
    let module = cell.routine_module(seam).unwrap();
    let lines = cell.moves_text(&[first, first + 1]).unwrap();
    let name = app.state.edit_backup(|c| c.add_path(module, "")).unwrap();
    let path = app
        .state
        .cell
        .as_ref()
        .unwrap()
        .build
        .routine_by_name(&name)
        .unwrap();
    app.state
        .edit_backup(|c| c.insert_lines(InsertAt::End(path), &lines))
        .unwrap();
    let cell = app.state.cell.as_ref().unwrap();
    let last = cell.build.routines[seam].moves.end - 1;
    app.state
        .edit_backup(|c| c.move_moves(&[last], InsertAt::End(path)))
        .unwrap();
    // AND main calls it (a routine dropped on main), and Seam_1 is copied
    // and pasted under a new name.
    let main = app
        .state
        .cell
        .as_ref()
        .unwrap()
        .build
        .routine_by_name("main")
        .unwrap();
    app.state
        .edit_backup(|c| c.insert_call(InsertAt::End(main), &name))
        .unwrap();
    let (_, seam_text) = app.state.cell.as_ref().unwrap().routine_text(seam).unwrap();
    let copy = app
        .state
        .edit_backup(|c| c.paste_routine(module, Some(seam), &seam_text))
        .unwrap();
    assert_eq!(copy, "Seam_1_2");
    // THEN it builds, main runs, and the export reopens and runs.
    assert!(app.build_program().unwrap().success);
    simulate_main(&mut app);
    let out = app
        .state
        .cell
        .as_ref()
        .unwrap()
        .export(&dir.join("edited"))
        .unwrap();
    let mut reopened = ImportedCell::open(&out.dest).unwrap();
    assert!(reopened.build.is_clean());
    assert!(
        reopened
            .simulate(&RunSettings::default())
            .unwrap()
            .error
            .is_none()
    );
    // AND every edit undoes, back to the backup as it was.
    while app.state.undo().is_ok() {}
    assert!(!app.state.cell.as_ref().unwrap().is_changed());
}

/// SC-M7-11: the station taken from its virtual controller's code (Code to
/// station), a part's corner and a path put onto frames in position and
/// orientation, a backup routine moved onto a frame, and where a click
/// snaps (the face outline, the hole rim).
#[test]
fn sc_m7_11_code_to_station_align_to_frames_and_snap_preview() {
    use glam::{DQuat, DVec3};
    use openstation_app::align::{self, AlignOptions, FrameChoice};
    use openstation_app::imported::write_sample_backup;
    use openstation_app::workflow::RapidStatus;
    use station_model::scene::Pose;
    use viewport::camera::Ray;
    use viewport::snap::SnapMode;

    let dir = scratch("sc-m7-11");
    let mut app = AppAutomation::new(AppState::demo());

    // GIVEN the demo station's code on its virtual controller.
    app.state.sync_to_rapid().unwrap();
    let text = app.state.rapid.as_ref().unwrap().text.clone();
    // WHEN the code is edited — Target_20 15 mm further along Y in its work
    // object, a new procedure Approach that main calls first — and Code to
    // station runs.
    let line = text
        .lines()
        .find(|l| l.contains("robtarget Target_20 :="))
        .unwrap()
        .to_owned();
    let moved = line.replacen("[[250, 150, 0]", "[[250, 165, 0]", 1);
    assert_ne!(line, moved, "{line}");
    let tool = app
        .state
        .robot
        .as_ref()
        .and_then(|r| r.tool.as_ref())
        .map_or("tool0".to_owned(), |t| t.name.clone());
    let edited = text
        .replacen(&line, &moved, 1)
        .replacen("    PROC main()\n", "    PROC main()\n        Approach;\n", 1)
        .replacen(
            "ENDMODULE",
            &format!(
                "\n    PROC Approach()\n        MoveJ Target_30, v500, z20, {tool} \\WObj:=wobj_plate;\n    ENDPROC\nENDMODULE"
            ),
            1,
        );
    app.state.rapid.as_mut().unwrap().text = edited;
    let report = app.state.sync_from_rapid().unwrap();
    // THEN the station has the change, main calls Approach first, and the
    // code and the station are in sync.
    assert!(report.changed, "{report:#?}");
    assert_eq!(
        (report.targets_changed, report.targets_added),
        (1, 0),
        "{report:#?}"
    );
    let t20 = app.state.target_by_name("Target_20").unwrap();
    let local = app
        .state
        .station
        .targets()
        .iter()
        .find(|t| t.id == t20)
        .unwrap()
        .pose
        .translation;
    assert!((local - DVec3::new(250.0, 165.0, 0.0)).length() < 1e-9);
    // (main is kept as written, so it calls Approach first; the paths stand
    // in the module's order.)
    let first = app.state.program.main_calls()[0];
    assert_eq!(app.state.program.paths[first].name, "Approach");
    assert!((0..app.state.program.paths.len()).all(|i| app.state.program.in_main(i)));
    assert!(app.state.program.paths.iter().all(|p| p.in_main));
    assert_eq!(app.state.rapid_status(), RapidStatus::InSync);
    // AND the station's program runs, and writes the change back.
    assert!(simulate_main(&mut app).cycle_time_s > 0.0);
    let src = openstation_app::program::generate_source(
        &app.state.station,
        app.state.robot.as_ref(),
        &app.state.program,
    )
    .unwrap();
    assert!(
        src.contains("PROC Approach()") && src.contains("[[250, 165, 0]"),
        "{src}"
    );
    // AND one undo takes the code's change out of the station.
    app.state.undo().unwrap();
    assert!(app.state.program.path_index("Approach").is_none());
    let back = app
        .state
        .station
        .targets()
        .iter()
        .find(|t| t.id == t20)
        .unwrap()
        .pose
        .translation;
    assert!((back - DVec3::new(250.0, 150.0, 0.0)).length() < 1e-9);

    // WHEN the plate's far top corner is put onto Target_40, upright (Z
    // flipped against the target's, which points into the plate) and
    // turned 30° about it.
    let plate = app.state.object_by_name("Plate").unwrap();
    let world = app.state.station.world_pose(plate).unwrap();
    let corner = DVec3::new(300.0, 200.0, 10.0);
    let from = Pose {
        translation: world.transform_point(corner),
        rotation: world.rotation,
    };
    let t40 = app.state.target_by_name("Target_40").unwrap();
    let to = app.state.frame_pose(FrameChoice::Target(t40)).unwrap();
    let o = AlignOptions {
        flip: true,
        turn_deg: 30.0,
        ..AlignOptions::default()
    };
    app.state.align_object_to(plate, from, to, &o).unwrap();
    // THEN the corner is on the target, the plate upright, turned 30°.
    let after = app.state.station.world_pose(plate).unwrap();
    assert!((after.transform_point(corner) - to.translation).length() < 1e-9);
    assert!((after.rotation * DVec3::Z - DVec3::Z).length() < 1e-9);
    let turned = (after.rotation * DVec3::X)
        .angle_between(DVec3::X)
        .to_degrees();
    assert!((turned - 30.0).abs() < 1e-9, "{turned}");
    // AND one undo puts it back.
    app.state.undo().unwrap();
    assert_eq!(app.state.station.world_pose(plate).unwrap(), world);

    // WHEN Path_10's first target is put onto a frame picked on the table,
    // turned 90° about its Z.
    let first = app.state.program.paths[0].rows[0].target;
    let from = app.state.frame_pose(FrameChoice::Target(first)).unwrap();
    let to = Pose {
        translation: DVec3::new(1330.0, 170.0, 730.0),
        rotation: DQuat::from_rotation_x(std::f64::consts::PI),
    };
    let o = AlignOptions {
        turn_deg: 90.0,
        ..AlignOptions::default()
    };
    let d = align::alignment(from, to, &o);
    let others: Vec<_> = app
        .state
        .path_targets(0)
        .into_iter()
        .map(|t| (t, app.state.frame_pose(FrameChoice::Target(t)).unwrap()))
        .collect();
    let moved = app.state.transform_path(0, d).unwrap();
    // THEN every target of the path moved as one body: the first is on
    // the frame, the others kept their places relative to it.
    assert_eq!(moved.targets, others.len());
    let now = app.state.frame_pose(FrameChoice::Target(first)).unwrap();
    assert!((now.translation - to.translation).length() < 1e-9);
    for (t, was) in &others {
        let p = app.state.frame_pose(FrameChoice::Target(*t)).unwrap();
        let want = d.compose(*was);
        assert!((p.translation - want.translation).length() < 1e-9);
    }
    app.state.undo().unwrap();
    let again = app.state.frame_pose(FrameChoice::Target(first)).unwrap();
    assert!((again.translation - from.translation).length() < 1e-9);

    // WHEN an opened backup's routine is moved so its first target lands
    // 20 mm along X, −10 along Y and 5 up from where it is.
    let backup = dir.join("SampleCell");
    write_sample_backup(&backup).unwrap();
    let mut cell_state = AppState::default();
    cell_state.import_backup(&backup).unwrap();
    let cell = cell_state.cell.as_ref().unwrap();
    let r = cell
        .build
        .routines
        .iter()
        .position(|x| x.runnable && !x.moves.is_empty() && !x.name.eq_ignore_ascii_case("main"))
        .unwrap();
    let first = cell.routine_targets(r)[0];
    let from = cell_state
        .frame_pose(FrameChoice::CellTarget(first))
        .unwrap();
    let to = Pose {
        translation: from.translation + DVec3::new(20.0, -10.0, 5.0),
        rotation: from.rotation,
    };
    let d = align::alignment(from, to, &AlignOptions::default());
    assert!(cell_state.backup_transform_routine(r, d).unwrap() >= 1);
    // THEN the backup's first target is there (as written in its module).
    let now = cell_state
        .frame_pose(FrameChoice::CellTarget(first))
        .unwrap();
    assert!(
        (now.translation - to.translation).length() < 1e-3,
        "{now:?}"
    );
    assert!(cell_state.cell.as_ref().unwrap().build.is_clean());

    // WHEN the pointer is over the STEP plate's top face beside a hole,
    // with Circle centre snapping.
    let mut s = AppState::demo();
    let part = s.add_demo_step_plate().unwrap();
    let (_, rim) = s
        .station
        .world_circles()
        .into_iter()
        .filter(|(o, c)| *o == part.id && c.axis.z.abs() > 0.99)
        .max_by(|a, b| a.1.centre.z.total_cmp(&b.1.centre.z))
        .unwrap();
    let ray = |p: DVec3| Ray {
        origin: p + DVec3::Z * 500.0,
        dir: DVec3::NEG_Z,
    };
    let beside = rim.centre + DVec3::X * (rim.radius + 3.0);
    let hit = viewport::pick::pick(&s.station, ray(beside)).unwrap();
    s.snap_mode = SnapMode::CircleCentre;
    // THEN the click would snap to the rim's exact centre, and the rim the
    // preview draws is that hole's.
    let snap = s.snap_hit(&hit).unwrap();
    assert_eq!(snap.point, rim.centre);
    let shown = viewport::snap::snapped_circle(&s.station, &hit).unwrap();
    assert_eq!(shown.centre, rim.centre);
    assert!((shown.radius - rim.radius).abs() < 1e-12);
    // AND with Vertex snapping the preview's face outline holds the corner
    // the click would take.
    s.snap_mode = SnapMode::Vertex;
    let snap = s.snap_hit(&hit).unwrap();
    let outline = s.snap_face_outline(&hit);
    assert!(!outline.is_empty());
    assert!(
        outline
            .iter()
            .any(|[a, b]| (*a - snap.point).length() < 1e-9 || (*b - snap.point).length() < 1e-9),
        "{outline:?}"
    );
}

#[test]
fn sc_m2_09_box_selection_filters_and_station_separate_from_program() {
    use glam::{DVec2, DVec3};
    use openstation_app::archive;
    use openstation_app::imported::write_sample_backup;
    use openstation_app::selection::{self, CellPickOpts, SelectionFilter};
    use viewport::camera::ViewPreset;

    let dir = scratch("sc-m2-09");
    let vp = DVec2::new(1200.0, 800.0);

    // GIVEN the demo station viewed from above.
    let mut app = AppAutomation::new(AppState::demo());
    app.state.camera.set_preset(ViewPreset::Top);
    app.state.fit_camera(vp.x / vp.y);

    // WHEN the user drags a box over the scene under each selection mode:
    // Targets, Paths, and 3D shapes.
    let sel_targets = selection::box_select(
        &app.state,
        DVec2::ZERO,
        vp,
        vp,
        SelectionFilter::Targets,
        CellPickOpts::default(),
    );
    assert_eq!(sel_targets.targets.len(), 4);
    assert!(sel_targets.objects.is_empty());
    assert!(sel_targets.path_moves.is_empty());

    let sel_paths = selection::box_select(
        &app.state,
        vp,
        DVec2::ZERO,
        vp,
        SelectionFilter::Paths,
        CellPickOpts::default(),
    );
    assert_eq!(sel_paths.path_moves.len(), 3);
    assert!(sel_paths.targets.is_empty());
    assert!(sel_paths.objects.is_empty());

    let sel_shapes = selection::box_select(
        &app.state,
        vp,
        DVec2::ZERO,
        vp,
        SelectionFilter::Shapes,
        CellPickOpts::default(),
    );
    assert!(sel_shapes.objects.len() >= 2);
    assert!(sel_shapes.targets.is_empty());
    assert!(sel_shapes.path_moves.is_empty());

    // AND bulk-moves all selected targets as one undo step.
    let before: Vec<DVec3> = sel_targets
        .targets
        .iter()
        .map(|id| {
            app.state
                .station
                .target_world_pose(*id)
                .unwrap()
                .translation
        })
        .collect();
    let delta = DVec3::new(15.0, -10.0, 5.0);
    assert_eq!(app.state.translate_targets(&sel_targets.targets, delta), 4);
    for (id, b) in sel_targets.targets.iter().zip(&before) {
        let now = app
            .state
            .station
            .target_world_pose(*id)
            .unwrap()
            .translation;
        assert!((now - (*b + delta)).length() < 1e-9);
    }
    app.state.undo().unwrap();
    for (id, b) in sel_targets.targets.iter().zip(&before) {
        let now = app
            .state
            .station
            .target_world_pose(*id)
            .unwrap()
            .translation;
        assert!((now - *b).length() < 1e-9);
    }

    // GIVEN a controller backup opened in OpenStation, with an imported 3D
    // part added to the station and a program edit in the backup.
    let backup_dir = dir.join("RobotBackup");
    write_sample_backup(&backup_dir).unwrap();
    let mut cell_state = AppState::default();
    cell_state.import_backup(&backup_dir).unwrap();
    let part = cell_state.add_demo_step_plate().unwrap();
    let orig_mod = cell_state.cell.as_ref().unwrap().modules[0].text.clone();
    let edited_mod = format!("! edited while in station\n{orig_mod}");
    cell_state
        .cell
        .as_mut()
        .unwrap()
        .set_module_text(0, edited_mod.clone())
        .unwrap();

    // WHEN the user saves the station as a `.ostation` file (separate from
    // exporting the robot's `.tar` backup).
    let station_file = dir.join("MyCell.ostation");
    archive::save_file(&cell_state, &station_file).unwrap();

    // THEN the original backup on disk is untouched, and reopening the
    // `.ostation` file restores BOTH the 3D part and the backup with its edits.
    let reloaded = archive::load_file(&station_file).unwrap();
    assert!(reloaded.load_notes.is_empty(), "{:?}", reloaded.load_notes);
    assert!(reloaded.object_by_name(&part.name).is_ok());
    let cell2 = reloaded.cell.as_ref().unwrap();
    assert_eq!(cell2.modules[0].text, edited_mod);
    assert!(cell2.modules[0].is_changed());

    // AND exporting the robot program writes a separate `.tar` controller
    // backup without touching the `.ostation` file.
    let tar_file = dir.join("RobotProgram.tar");
    let out = cell2.export(&tar_file).unwrap();
    assert!(tar_file.exists());
    assert!(!out.changed.is_empty());
}

#[test]
fn sc_m2_10_hierarchical_call_tree_and_bulk_olp_target_move_tools() {
    use glam::{DQuat, DVec3};
    use openstation_app::imported::write_sample_backup;
    use openstation_app::program::MoveKind;
    use openstation_app::program_ops;
    use station_model::scene::Pose;

    let dir = scratch("sc-m2-10");

    // 1. Hierarchical call tree for an opened controller backup: `main` sits
    //    at the root and its callees (`Seam_1`, `GoHome`) nest inside it.
    let backup_dir = dir.join("CallTreeCell");
    write_sample_backup(&backup_dir).unwrap();
    let mut cell_state = AppState::default();
    cell_state.import_backup(&backup_dir).unwrap();
    let cell = cell_state.cell.as_ref().unwrap();
    let roots = program_ops::cell_call_roots(&cell.build);
    let main_idx = cell.build.routine_by_name("main").unwrap();
    let seam_idx = cell.build.routine_by_name("Seam_1").unwrap();
    assert_eq!(roots.roots.first().copied(), Some(main_idx));
    assert!(!roots.roots.contains(&seam_idx));
    assert!(program_ops::cell_routine_callees(&cell.build, main_idx).contains(&seam_idx));
    assert!(program_ops::cell_routine_length_mm(&cell.build, seam_idx) > 0.0);

    // 2. Bulk local tool-Z standoff + bulk move motion edit on the backup
    //    targets & moves (one undo step each, clean build afterward).
    let seam_targets = cell.routine_targets(seam_idx);
    assert!(!seam_targets.is_empty());
    let first_t = seam_targets[0];
    let before_w = cell.build.targets[first_t].world.unwrap();
    let delta = Pose {
        translation: DVec3::new(0.0, 0.0, -5.0),
        rotation: DQuat::IDENTITY,
    };
    let moved = cell_state
        .cell
        .as_mut()
        .unwrap()
        .transform_targets_local(&seam_targets, delta, "Standoff -5 mm")
        .unwrap();
    assert_eq!(moved, seam_targets.len());
    let after_w = cell_state.cell.as_ref().unwrap().build.targets[first_t]
        .world
        .unwrap();
    let expected = before_w.compose(delta);
    assert!((after_w.translation - expected.translation).length() < 1e-2);
    assert!(cell_state.cell.as_ref().unwrap().build.is_clean());

    let seam_moves: Vec<usize> = cell_state.cell.as_ref().unwrap().build.routines[seam_idx]
        .moves
        .clone()
        .collect();
    let patched = cell_state
        .cell
        .as_mut()
        .unwrap()
        .set_moves_motion(&seam_moves, Some("v50"), Some("z5"))
        .unwrap();
    assert!(patched > 0);
    assert!(cell_state.cell.as_ref().unwrap().build.is_clean());

    // 3. Station mode: create a path from selected targets (nearest-neighbor),
    //    orient along path tangent, flip Z, and bulk-edit move speed/zone/kind.
    let mut state = AppState::demo();
    let down = DQuat::from_rotation_x(std::f64::consts::PI);
    let t1 = state.station.add_target(
        "Hole_1",
        Pose {
            translation: DVec3::new(1400.0, -100.0, 740.0),
            rotation: down,
        },
        None,
    );
    let t3 = state.station.add_target(
        "Hole_3",
        Pose {
            translation: DVec3::new(1600.0, -100.0, 740.0),
            rotation: down,
        },
        None,
    );
    let t2 = state.station.add_target(
        "Hole_2",
        Pose {
            translation: DVec3::new(1500.0, -100.0, 740.0),
            rotation: down,
        },
        None,
    );
    let (pi, _) = state.create_path_from_targets(&[t1, t3, t2], true).unwrap();
    assert_eq!(state.program.paths[pi].rows[1].target, t2);
    assert_eq!(state.program.paths[pi].rows[2].target, t3);
    assert_eq!(state.orient_path_along_tangent(pi), 3);
    let p1 = state.station.target_world_pose(t1).unwrap();
    assert!(((p1.rotation * DVec3::X) - DVec3::X).length() < 1e-9);
    let changed = state.set_station_moves_props(
        &[(pi, 1), (pi, 2)],
        Some("v100"),
        Some("fine"),
        Some(MoveKind::Linear),
    );
    assert_eq!(changed, 2);
    assert_eq!(state.program.paths[pi].rows[1].speed, "v100");
    assert_eq!(state.program.paths[pi].rows[2].zone, "fine");
}

#[test]
fn sc_m2_11_multi_edge_per_edge_leads_instructions_and_docking() {
    use glam::DVec3;
    use openstation_app::archive;
    use openstation_app::edgepath::{
        EdgeInstruction, EdgePathSettings, EdgeSegmentSpec, HookPoint,
    };
    use openstation_app::imported::{ImportedCell, write_sample_backup};
    use openstation_app::modeling::NewStation;
    use openstation_app::program;
    use openstation_app::state::AppState;
    use station_model::scene::{ObjectKind, Pose};
    use station_model::shapes::ShapeSpec;
    use station_model::toolpath::{Lead, LeadKind, Side};

    // 1. Station mode: pick a straight box edge + a circular cylinder rim with
    //    distinct per-edge leads, speeds, and hook-point instructions into ONE path.
    let mut state = AppState::new_station(&NewStation::default()).unwrap();
    let (bx, _) = state
        .add_shape(
            &ShapeSpec::Box {
                size: DVec3::new(300.0, 200.0, 20.0),
            },
            ObjectKind::Part,
            Pose::from_translation(DVec3::new(1400.0, -100.0, 720.0)),
        )
        .unwrap();
    let (cyl, _) = state
        .add_shape(
            &ShapeSpec::Cylinder {
                radius: 30.0,
                height: 40.0,
            },
            ObjectKind::Part,
            Pose::from_translation(DVec3::new(1550.0, 0.0, 740.0)),
        )
        .unwrap();
    state.ensure_edge_curves();
    let straight = state
        .edge_near(bx, DVec3::new(1550.0, -100.0, 740.0), DVec3::Z)
        .unwrap();
    let circle = state
        .edge_near(cyl, DVec3::new(1580.0, 0.0, 780.0), DVec3::Z)
        .unwrap();

    let mut s1 = EdgePathSettings::default();
    s1.toolpath.lead_in = Lead {
        kind: LeadKind::Line,
        size: 10.0,
        side: Side::Outside,
    };
    s1.process_speed = "v100".to_owned();
    let mut s2 = EdgePathSettings::default();
    s2.toolpath.lead_in = Lead {
        kind: LeadKind::Arc,
        size: 6.0,
        side: Side::Outside,
    };
    s2.process_speed = "v250".to_owned();

    let segs = vec![
        EdgeSegmentSpec {
            picks: vec![straight],
            settings: s1,
            instructions: vec![
                EdgeInstruction {
                    hook: HookPoint::BeforeLeadIn,
                    statement: "WaitTime 0.1;".to_owned(),
                },
                EdgeInstruction {
                    hook: HookPoint::AfterLeadOut,
                    statement: "WaitTime 0.2;".to_owned(),
                },
            ],
        },
        EdgeSegmentSpec {
            picks: vec![circle],
            settings: s2,
            instructions: vec![
                EdgeInstruction {
                    hook: HookPoint::AfterApproach,
                    statement: "WaitTime 0.3;".to_owned(),
                },
                EdgeInstruction {
                    hook: HookPoint::AfterDepart,
                    statement: "WaitTime 0.4;".to_owned(),
                },
            ],
        },
    ];

    let made = state
        .create_multi_edge_path(&segs, "CombinedEdgePath", None)
        .unwrap();
    let idx = made.index.unwrap();
    assert_eq!(state.program.paths[idx].instructions.len(), 4);
    let built = program::build(&state.station, state.robot.as_ref(), &state.program).unwrap();
    assert!(built.module.is_some(), "{:?}", built.diagnostics);
    let p0 = built.source.find("WaitTime 0.1;").unwrap();
    let p1 = built.source.find("WaitTime 0.2;").unwrap();
    let p2 = built.source.find("WaitTime 0.3;").unwrap();
    let p3 = built.source.find("WaitTime 0.4;").unwrap();
    assert!(p0 < p1 && p1 < p2 && p2 < p3);

    // Round-trips cleanly through `.ostation`.
    let text = archive::save_text(&state).unwrap();
    let reloaded = archive::load_text(&text).unwrap();
    assert_eq!(
        reloaded.program.paths[idx].instructions,
        state.program.paths[idx].instructions
    );

    // 2. Backup mode: multi-edge single procedure with cross-module proc calls.
    let dir = std::env::temp_dir().join(format!("openstation_sc_m2_11_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    write_sample_backup(&dir).unwrap();
    let mut bstate = AppState::demo();
    bstate.cell = Some(ImportedCell::open(&dir).unwrap());
    let (part, _) = bstate
        .add_shape(
            &ShapeSpec::Box {
                size: DVec3::new(200.0, 150.0, 20.0),
            },
            ObjectKind::Part,
            Pose::from_translation(DVec3::new(1350.0, -50.0, 500.0)),
        )
        .unwrap();
    bstate.ensure_edge_curves();
    let e1 = bstate
        .edge_near(part, DVec3::new(1450.0, -50.0, 520.0), DVec3::Z)
        .unwrap();
    let e2 = bstate
        .edge_near(part, DVec3::new(1350.0, 25.0, 520.0), DVec3::Z)
        .unwrap();
    let bsegs = vec![
        EdgeSegmentSpec {
            picks: vec![e1],
            settings: EdgePathSettings::default(),
            instructions: vec![EdgeInstruction {
                hook: HookPoint::BeforeApproach,
                statement: "GoHome;".to_owned(),
            }],
        },
        EdgeSegmentSpec {
            picks: vec![e2],
            settings: EdgePathSettings::default(),
            instructions: vec![EdgeInstruction {
                hook: HookPoint::AfterDepart,
                statement: "GoHome;".to_owned(),
            }],
        },
    ];
    let into = bstate.backup_defaults().unwrap();
    let bmade = bstate
        .create_multi_edge_path_in_backup(&bsegs, "MultiFromEdges", &into)
        .unwrap();
    assert_eq!(bmade.name, "MultiFromEdges");
    let cell = bstate.cell.as_ref().unwrap();
    assert!(cell.build.is_clean());
    let rt = cell.build.routine_by_name("MultiFromEdges").unwrap();
    assert_eq!(cell.build.routines[rt].calls.len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sc_m2_12_offset_in_a_frame_ortho_pick_and_one_click_plate_programs() {
    use glam::{DQuat, DVec2, DVec3};
    use openstation_app::align::OffsetFrame;
    use openstation_app::process::{ProcessTemplate, speed_name_for};
    use openstation_app::program;
    use station_model::scene::{ObjectKind, Pose};
    use station_model::shapes::ShapeSpec;
    use station_model::toolpath::Role;

    let mut state = AppState::demo();

    // 1. Offset a target by typed values in its work object's axes, then
    //    in its own (tool) axes; each is one undo step.
    let t10 = state.target_by_name("Target_10").unwrap();
    let before = state.station.target_world_pose(t10).unwrap();
    state
        .offset_targets(
            &[t10],
            OffsetFrame::WorkObject,
            DVec3::new(0.0, 0.0, 15.0),
            DQuat::IDENTITY,
        )
        .unwrap();
    let wobj_z = state.station.target_world_pose(t10).unwrap();
    // The demo's work object is not turned: its +Z is the world's +Z.
    assert!((wobj_z.translation - before.translation - DVec3::new(0.0, 0.0, 15.0)).length() < 1e-6);
    state
        .offset_targets(
            &[t10],
            OffsetFrame::Own,
            DVec3::new(0.0, 0.0, 15.0),
            DQuat::IDENTITY,
        )
        .unwrap();
    // The target's own Z points down onto the plate: back where it was.
    let own_z = state.station.target_world_pose(t10).unwrap();
    assert!(
        (own_z.translation - before.translation).length() < 1e-6,
        "{own_z:?}"
    );
    state.undo().unwrap();
    state.undo().unwrap();
    let undone = state.station.target_world_pose(t10).unwrap();
    assert!((undone.translation - before.translation).length() < 1e-9);

    // 2. The plate under the cursor is picked in an orthographic view too.
    let plasma = state.add_demo_step_plate().unwrap();
    let plate = station_model::step::sample::plasma_plate();
    let top = openstation_app::state::DEMO_STEP_PLATE_AT + DVec3::new(20.0, 20.0, plate.thickness);
    state.camera.orthographic = true;
    state.camera.target = top;
    let vp = DVec2::new(1200.0, 800.0);
    let px = state.camera.project(top, vp).unwrap();
    let hit = state.hit_at(px, vp).unwrap();
    assert_eq!(hit.object, plasma.id);
    assert!((hit.point - top).length() < 1e-3, "{:?}", hit.point);

    // 3. One click on that face: the whole program from the template.
    let template = ProcessTemplate::plasma_example();
    let f = state
        .plate_features(hit.object, hit.point, hit.normal)
        .unwrap();
    assert_eq!(f.holes(), plate.holes.len());
    let first = state.program_plate(&f, &template, "", None).unwrap();
    let (want, _) = speed_name_for(template.cut_speed_for(plate.thickness).unwrap());
    assert_eq!(first.process_speed, want);
    let i = first.created.index.unwrap();
    let path = &state.program.paths[i];
    let tag = path.process.as_ref().unwrap();
    assert_eq!(tag.template, template.name);
    for (row, role) in path.rows.iter().zip(&tag.roles) {
        if *role == Role::Approach || *role == Role::Depart {
            assert_eq!(row.speed, template.roles.approach.speed);
        } else if *role == Role::Process {
            assert_eq!(row.speed, want);
        }
    }

    // 4. Another plate (another shape and thickness): the same single
    //    click, the same procedure, the table's speed for 6 mm.
    let (other, _) = state
        .add_shape(
            &ShapeSpec::Box {
                size: DVec3::new(240.0, 160.0, 6.0),
            },
            ObjectKind::Part,
            Pose::from_translation(DVec3::new(1300.0, -350.0, 720.0)),
        )
        .unwrap();
    state.ensure_edge_curves();
    let g = state
        .plate_features(other, DVec3::new(1310.0, -340.0, 726.0), DVec3::Z)
        .unwrap();
    assert_eq!(g.holes(), 0);
    assert!((g.thickness_mm - 6.0).abs() < 1e-6, "{}", g.thickness_mm);
    let second = state.program_plate(&g, &template, "", None).unwrap();
    let (want6, _) = speed_name_for(template.cut_speed_for(6.0).unwrap());
    assert_eq!(second.process_speed, want6);
    assert_ne!(second.created.name, first.created.name);
    let built = program::build(&state.station, state.robot.as_ref(), &state.program).unwrap();
    assert!(built.module.is_some(), "{:?}", built.diagnostics);
    assert!(built.source.contains("Set doTorch;"));

    // 5. Speed for one section: the moves between two instructions.
    let j = second.created.index.unwrap();
    let path = &state.program.paths[j];
    let k = path
        .process
        .as_ref()
        .unwrap()
        .roles
        .iter()
        .position(|r| *r == Role::Process)
        .unwrap();
    let section = path.section_of(k);
    assert!(section.contains(&k) && section.len() > 1 && section.len() < path.rows.len());
    let moves: Vec<(usize, usize)> = section.clone().map(|m| (j, m)).collect();
    let n = state.set_station_moves_props(&moves, Some("v30"), None, None);
    assert!(n > 0);
    let path = &state.program.paths[j];
    assert!(section.clone().all(|m| path.rows[m].speed == "v30"));
    assert!(
        (0..path.rows.len())
            .filter(|m| !section.contains(m))
            .all(|m| path.rows[m].speed != "v30")
    );

    // 6. A changed template goes back into every path made with it.
    let mut faster = template.clone();
    faster.roles.approach.speed = "v1500".to_owned();
    faster.roles.depart.speed = "v1500".to_owned();
    assert!(state.reapply_template(&faster) > 0);
    for idx in [i, j] {
        let p = &state.program.paths[idx];
        let roles = &p.process.as_ref().unwrap().roles;
        assert!(
            p.rows
                .iter()
                .zip(roles)
                .filter(|(_, r)| **r == Role::Approach)
                .all(|(row, _)| row.speed == "v1500")
        );
    }

    // 7. The templates' tags and the program's own speeds survive a save.
    let text = archive::save_text(&state).unwrap();
    let back = archive::load_text(&text).unwrap();
    assert_eq!(
        back.program.paths[i].process,
        state.program.paths[i].process
    );
    assert_eq!(back.program.speeds, state.program.speeds);
}

/// SC-M7-12: Shift/Ctrl selection in the trees, properties of everything
/// selected at once, the Move window's preview equal to what it applies
/// (station and backup, one undo step), configuration previews, several
/// backup runs computed at once, and the trace setting.
#[test]
fn sc_m7_12_tree_ranges_bulk_properties_move_preview_conf_ghosts_and_runs() {
    use glam::{DQuat, DVec3};
    use openstation_app::align::{MoveChange, MoveItem, OffsetFrame};
    use openstation_app::imported::{RunSettings, write_sample_backup};
    use openstation_app::program::MoveKind;
    use openstation_app::selection::{SelKey, SelectionSet, tree_click};
    use openstation_app::settings::{Settings, TraceMode};
    use program_ir::ir::MotionKind;

    let mut state = AppState::demo();

    // 1. The tree: click the first move, Shift+click the third: the three
    //    moves; Ctrl+click the second: out; Ctrl+Shift+click a target row:
    //    added, the moves stay. The keys follow the rows as drawn.
    let rows = state.program.paths[0].rows.len();
    assert!(rows >= 3, "the demo path has {rows} moves");
    let t_last = state.program.paths[0].rows[rows - 1].target;
    let order: Vec<SelKey> = std::iter::once(SelKey::Path(0))
        .chain((0..rows).map(|k| SelKey::Move(0, k)))
        .chain(std::iter::once(SelKey::Target(t_last)))
        .collect();
    let (sel, anchor) = tree_click(
        &SelectionSet::default(),
        &order,
        None,
        SelKey::Move(0, 0),
        false,
        false,
    );
    let (sel, anchor) = tree_click(&sel, &order, Some(anchor), SelKey::Move(0, 2), false, true);
    assert_eq!(sel.path_moves, vec![(0, 0), (0, 1), (0, 2)]);
    assert_eq!(anchor, SelKey::Move(0, 0), "a Shift range keeps its anchor");
    let (sel, anchor) = tree_click(&sel, &order, Some(anchor), SelKey::Move(0, 1), true, false);
    assert_eq!(sel.path_moves, vec![(0, 0), (0, 2)]);
    let (sel, _) = tree_click(
        &sel,
        &order,
        Some(anchor),
        SelKey::Target(t_last),
        true,
        true,
    );
    assert_eq!(
        sel.path_moves,
        vec![(0, 0), (0, 2)],
        "a range keeps to its kind"
    );
    assert!(sel.targets.contains(&t_last));

    // 2. A path selected covers its moves and targets; a MoveC's circle
    //    point goes with its move.
    let via = state.program.paths[0].rows[0].target;
    state.program.paths[0].rows[1].kind = MoveKind::Circular { via };
    let whole = SelectionSet::only(SelKey::Path(0));
    assert_eq!(whole.station_moves(&state).len(), rows);
    let one = SelectionSet::only(SelKey::Move(0, 1));
    let targets = one.station_targets(&state);
    assert!(targets.contains(&state.program.paths[0].rows[1].target));
    assert!(targets.contains(&via), "the MoveC's circle point moves too");
    state.program.paths[0].rows[1].kind = MoveKind::Linear;

    // 3. Speed, zone and type of several moves at once.
    let changed = state.set_station_moves_props(
        &whole.station_moves(&state),
        Some("v300"),
        Some("z20"),
        Some(MoveKind::Linear),
    );
    assert_eq!(changed, rows);
    assert!(
        state.program.paths[0]
            .rows
            .iter()
            .all(|r| r.speed == "v300" && r.zone == "z20")
    );

    // 4. The Move window: what the preview shows is what Apply does — a
    //    part and two targets offset in each one's work object, one undo
    //    step for all of them.
    let plate = state.object_by_name("Plate").unwrap();
    let t0 = state.program.paths[0].rows[0].target;
    let items = [
        MoveItem::Object(plate),
        MoveItem::Target(t0),
        MoveItem::Target(t_last),
    ];
    let change = MoveChange::Offset {
        frame: OffsetFrame::WorkObject,
        d: DVec3::new(12.0, -4.0, 6.0),
        turn: DQuat::from_rotation_z(0.2),
    };
    let preview = state.plan_move(&items, change);
    assert_eq!(preview.len(), 3);
    let before: Vec<_> = preview.iter().map(|(_, b, _)| *b).collect();
    assert_eq!(state.apply_move(&items, change, "Offset").unwrap(), 3);
    let after = [
        state.station.world_pose(plate).unwrap(),
        state.station.target_world_pose(t0).unwrap(),
        state.station.target_world_pose(t_last).unwrap(),
    ];
    for ((_, _, shown), now) in preview.iter().zip(after) {
        assert!((shown.translation - now.translation).length() < 1e-6);
        assert!(shown.rotation.angle_between(now.rotation) < 1e-9);
    }
    state.undo().unwrap();
    assert!(
        (state.station.world_pose(plate).unwrap().translation - before[0].translation).length()
            < 1e-9
    );
    assert!(
        (state.station.target_world_pose(t_last).unwrap().translation - before[2].translation)
            .length()
            < 1e-9
    );

    // 5. A configuration under the pointer: the preview robot's axes put
    //    the TCP on the target, in that configuration.
    let sol = state.move_robot_to_target(t0).unwrap();
    let ghost = state.station_conf_joints(t0, sol.conf).unwrap();
    let robot = state.robot.as_ref().unwrap();
    let base = state.station.world_pose(robot.base).unwrap();
    let tcp = base
        .compose(kine::fk::flange_pose(&robot.model, &ghost))
        .compose(robot.tframe());
    let goal = state.station.target_world_pose(t0).unwrap();
    assert!(
        (tcp.translation - goal.translation).length() < 1e-3,
        "{tcp:?}"
    );
    assert_eq!(kine::ik::conf_data(&robot.model, &ghost), Some(sol.conf));

    // 6. A backup: a routine's targets moved along their own tool Z with
    //    the preview equal to the result; its moves' type changed at once;
    //    both undo; auto-configure's rows carry the axes they show.
    let dir = scratch("sc-m7-12");
    let backup = dir.join("Cell");
    write_sample_backup(&backup).unwrap();
    let mut app = AppState::default();
    app.import_backup(&backup).unwrap();
    let seam = app
        .cell
        .as_ref()
        .unwrap()
        .build
        .routine_by_name("Seam_1")
        .unwrap();
    let cell_targets = app.cell.as_ref().unwrap().routine_targets(seam);
    let items: Vec<MoveItem> = cell_targets
        .iter()
        .map(|t| MoveItem::CellTarget(*t))
        .collect();
    let standoff = MoveChange::Offset {
        frame: OffsetFrame::Own,
        d: DVec3::new(0.0, 0.0, -5.0),
        turn: DQuat::IDENTITY,
    };
    let shown = app.plan_move(&items, standoff);
    assert_eq!(shown.len(), cell_targets.len());
    app.apply_move(&items, standoff, "Standoff").unwrap();
    for (item, _, want) in &shown {
        let MoveItem::CellTarget(t) = item else {
            unreachable!()
        };
        let now = app.cell.as_ref().unwrap().build.targets[*t].world.unwrap();
        assert!(
            (now.translation - want.translation).length() < 1e-2,
            "{now:?} vs {want:?}"
        );
    }
    let moves: Vec<usize> = app.cell.as_ref().unwrap().build.routines[seam]
        .moves
        .clone()
        .collect();
    let linear: Vec<usize> = moves
        .iter()
        .copied()
        .filter(|m| app.cell.as_ref().unwrap().build.moves[*m].kind == MotionKind::Linear)
        .collect();
    assert!(!linear.is_empty());
    let n = app
        .edit_backup(|cell| cell.set_moves_kind(&linear, MotionKind::Joint))
        .unwrap();
    assert_eq!(n, linear.len());
    let cell = app.cell.as_ref().unwrap();
    assert!(cell.build.is_clean());
    assert!(
        linear
            .iter()
            .all(|m| cell.build.moves[*m].kind == MotionKind::Joint)
    );
    // The data a bulk combo offers: what the program declares.
    let first = &cell.build.targets[cell_targets[0]].name;
    assert!(
        cell.declared_data_names("robtarget")
            .iter()
            .any(|n| n == first)
    );
    app.undo().unwrap();
    app.undo().unwrap();
    assert!(!app.cell.as_ref().unwrap().is_changed());

    // 7. Two runs computed at once on threads, both complete.
    let cell = app.cell.as_ref().unwrap();
    let jobs = [
        cell.job(&RunSettings::default()).unwrap(),
        cell.job(&RunSettings {
            entry: "Seam_1".to_owned(),
            ..RunSettings::default()
        })
        .unwrap(),
    ];
    let handles: Vec<_> = jobs
        .into_iter()
        .map(|j| std::thread::spawn(move || j.run()))
        .collect();
    for h in handles {
        let (report, insights) = h.join().unwrap();
        assert!(report.error.is_none(), "{:?}", report.error);
        assert!(insights.stats.cycle_s > 0.0);
    }

    // 8. The trace setting: stays, fades (seconds) or waits for Clear.
    let s = Settings::parse("trace = fade\ntrace_fade_s = 5\n");
    assert_eq!(s.trace(), TraceMode::Fade);
    assert!((s.trace_fade_s() - 5.0).abs() < 1e-12);
    assert_eq!(Settings::parse(&s.to_text()), s);
    assert_eq!(
        Settings::parse("trace = until_cleared\n").trace(),
        TraceMode::UntilCleared
    );
}

#[test]
fn sc_m2_21_a_station_with_an_irb_1200_from_the_catalog() {
    use glam::DVec3;
    use openstation_app::api::{self, ApiError, Call, Ctx, Outcome};
    use openstation_app::jsonio::{self, Json};

    let engine = |app: &mut AppAutomation, line: &str| -> Result<Outcome, ApiError> {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
    };
    let ok = |app: &mut AppAutomation, line: &str| -> Outcome {
        engine(app, line).unwrap_or_else(|e| panic!("{line}: {}", e.message))
    };
    let current = |out: &Outcome| -> Vec<String> {
        out.rows
            .iter()
            .filter(|r| r.ends_with(", current"))
            .cloned()
            .collect()
    };

    // GIVEN a fresh app (no station robot, no user settings).
    let mut app = AppAutomation::default();

    // WHEN the engine lists the robot models, THEN six rows come back and
    // the IRB 1200-7/0.7 row names its specification and its approximate
    // shape.
    let models = ok(&mut app, "robot.models");
    assert_eq!(models.rows.len(), 6, "{:?}", models.rows);
    let row = models
        .rows
        .iter()
        .find(|r| r.starts_with("irb1200-7-0.7: "))
        .unwrap();
    assert!(row.contains("ABB IRB 1200-7/0.7"), "{row}");
    assert!(row.contains("3HAC046982-001 rev V"), "{row}");
    assert!(row.contains("approximate"), "{row}");

    // WHEN a new station is made with the IRB 1200 and a table, THEN the
    // robot, its six links and the table are entities, the robot stands at
    // the world origin and its flange is at (433, 0, 791.1) (a1 + d4 + d6,
    // d1 + a2 + a3; PS IRB 1200 p. 23), and its row is now current.
    let out = ok(
        &mut app,
        "station.new name=PickCell robot=irb1200-7-0.7 table=true",
    );
    assert_eq!(
        out.message,
        "new station PickCell with an ABB IRB 1200-7/0.7"
    );
    let names = entity_names(&app);
    for name in [
        "IRB1200",
        "IRB1200_link1",
        "IRB1200_link2",
        "IRB1200_link3",
        "IRB1200_link4",
        "IRB1200_link5",
        "IRB1200_link6",
        "Table",
    ] {
        assert!(names.iter().any(|n| n == name), "{name} in {names:?}");
    }
    assert!(!names.iter().any(|n| n.starts_with("IRB4600")), "{names:?}");
    assert_eq!(world_translation(&app, "IRB1200"), [0.0; 3]);
    let robot = app.state.robot.as_ref().unwrap();
    let flange = robot.flange_world(&app.state.station).unwrap();
    assert!(
        (flange.translation - DVec3::new(433.0, 0.0, 791.1)).length() < 1e-9,
        "{:?}",
        flange.translation
    );
    let models = ok(&mut app, "robot.models");
    assert_eq!(current(&models).len(), 1, "{:?}", models.rows);
    assert!(current(&models)[0].starts_with("irb1200-7-0.7: "));

    // WHEN the axes go to the table's Pos3 (axis 2 +90, axis 3 -83), THEN
    // the wrist centre (82 mm behind the flange along the flange's Z) is at
    // X 703, Z 398 (PS IRB 1200 p. 57, the table rounds to 1 mm and the
    // stretched axis-3 angle to 1 degree).
    ok(&mut app, "robot.joints deg=0,90,-83,0,30,0");
    let robot = app.state.robot.as_ref().unwrap();
    let flange = robot.flange_world(&app.state.station).unwrap();
    let wrist = flange.translation - flange.rotation * DVec3::new(0.0, 0.0, 82.0);
    assert!((wrist.x - 703.0).abs() <= 1.5, "{wrist:?}");
    assert!(wrist.y.abs() < 1e-9, "{wrist:?}");
    assert!((wrist.z - 398.0).abs() <= 1.5, "{wrist:?}");

    // WHEN axes beyond this robot's ranges are asked for, THEN they stop at
    // its limits: axis 2 at +135, axis 4 at +270 (PS IRB 1200 p. 56).
    ok(&mut app, "robot.joints deg=0,140,0,300,0,0");
    let joints = joints_deg(&app, "IRB1200");
    let want = [0.0, 135.0, 0.0, 270.0, 0.0, 0.0];
    for (got, want) in joints.iter().zip(want) {
        assert!((got - want).abs() < 1e-9, "{joints:?}");
    }

    // WHEN the station is saved and opened again, THEN the file is at the
    // robot-model version and names the robot by its id, and the robot
    // comes back with its name and axes.
    let dir = scratch("sc-m2-21");
    let path = dir.join("PickCell.ostation");
    ok(&mut app, &format!("save path=\"{}\"", path.display()));
    let text = std::fs::read_to_string(&path).unwrap();
    let doc = jsonio::parse(&text).unwrap();
    assert_eq!(
        doc.get("version").and_then(Json::num),
        Some(archive::V_ROBOT_MODEL)
    );
    assert_eq!(
        doc.get("robot")
            .and_then(|r| r.get("model"))
            .and_then(Json::str),
        Some("irb1200-7-0.7")
    );
    let mut reopened = AppAutomation::default();
    reopened.load_station(&path).unwrap();
    assert!(entity_names(&reopened).iter().any(|n| n == "IRB1200"));
    assert_eq!(
        reopened.state.robot.as_ref().unwrap().description.id,
        "irb1200-7-0.7"
    );
    let again = joints_deg(&reopened, "IRB1200");
    for (a, b) in again.iter().zip(&joints) {
        assert!((a - b).abs() < 1e-9, "{again:?} vs {joints:?}");
    }

    // WHEN a copy naming a robot this build does not carry is opened, THEN
    // it is refused with the unknown-model sentence and the open station
    // stays.
    let bad = dir.join("Unknown.ostation");
    std::fs::write(
        &bad,
        text.replace("\"model\":\"irb1200-7-0.7\"", "\"model\":\"irb9999\""),
    )
    .unwrap();
    let names_before = entity_names(&reopened);
    let err = reopened.load_station(&bad).unwrap_err().to_string();
    assert!(
        err.contains("robot model 'irb9999' is not one this build carries"),
        "{err}"
    );
    assert!(err.contains("irb1200-7-0.7"), "{err}");
    assert_eq!(entity_names(&reopened), names_before);
    assert_eq!(
        reopened.state.robot.as_ref().unwrap().description.id,
        "irb1200-7-0.7"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M1-01: the arguments of a builtin instruction are checked against
/// the RobotWare 6 instructions manual, through the same commands in a
/// station and in an opened backup. `MoveL \ID:=11, <target>, …` puts the
/// optional `\ID` before the required `ToPoint` it follows in the manual's
/// Syntax block (3HAC050917-001 rev AC, p. 466).
#[test]
fn sc_m1_01_builtin_arguments_are_checked_against_the_manual() {
    use openstation_app::api::{self, Call, Ctx};
    use openstation_app::imported::write_sample_backup;
    use rapid_core::target::{BuiltinKind, Target, rw6_signature};

    fn run(app: &mut AppAutomation, call: Call) -> Result<api::Outcome, String> {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        api::run(&mut ctx, &call).map_err(|e| e.message)
    }
    fn read(app: &mut AppAutomation, module: Option<&str>) -> Vec<String> {
        let call = Call::new("rapid.read").with_opt("module", module);
        run(app, call).unwrap().rows
    }
    /// `text` with its first `MoveL <target>, …` line rewritten by
    /// `slip(target, rest)`; the line before and after.
    fn rewrite_first_movel(
        text: &[String],
        slip: impl Fn(&str, &str) -> String,
    ) -> (String, String, String) {
        let i = text
            .iter()
            .position(|l| l.trim_start().starts_with("MoveL "))
            .unwrap_or_else(|| panic!("no MoveL in {text:#?}"));
        let line = &text[i];
        let indent = &line[..line.len() - line.trim_start().len()];
        let args = line.trim_start()["MoveL ".len()..].trim_start();
        let (target, rest) = args.split_once(',').unwrap();
        let new_line = format!("{indent}MoveL {}", slip(target.trim(), rest));
        let mut lines = text.to_vec();
        lines[i] = new_line.clone();
        (line.clone(), new_line, lines.join("\n") + "\n")
    }
    let slipped = |target: &str, rest: &str| format!("\\ID:=11, {target},{rest}");
    let in_order = |target: &str, rest: &str| format!("{target} \\ID:=11,{rest}");

    // The page the messages must name comes from the generated table.
    let page = rw6_signature("MoveL", BuiltinKind::Instruction)
        .unwrap()
        .page;
    assert_eq!(page, 466);
    let cite = format!("syntax p. {page}");

    // --- Station -------------------------------------------------------
    // GIVEN a new demo station, its program for RobotWare 6.10.01.
    let mut app = AppAutomation::new(AppState::demo());
    assert_eq!(app.state.program.robotware, "6.10.01");
    let rw = Target::parse(&app.state.program.robotware).unwrap();
    assert!(
        rw.builtin_signature("MoveL", BuiltinKind::Instruction)
            .is_some(),
        "the station's RobotWare must be one whose builtin arguments are judged"
    );
    let before = read(&mut app, None);
    let code_before = app.state.rapid.as_ref().map(|c| c.text.clone());
    let undo_before = app.state.journal.undo_len();
    // WHEN one MoveL puts \ID before its target and the text is written.
    let (line, bad_line, bad) = rewrite_first_movel(&before, slipped);
    assert_ne!(line, bad_line);
    let err = run(&mut app, Call::new("rapid.write").with("text", &bad)).unwrap_err();
    // THEN the write is refused with the manual's order rule and page …
    assert!(err.contains("parameter order"), "{err}");
    assert!(err.contains(&cite), "{err}");
    // … and the program is unchanged.
    assert_eq!(read(&mut app, None), before);
    assert_eq!(
        app.state.rapid.as_ref().map(|c| c.text.clone()),
        code_before,
        "a refused text became the code"
    );
    assert_eq!(app.state.journal.undo_len(), undo_before);
    // WHEN \ID follows the target, as the manual orders it.
    let (_, good_line, good) = rewrite_first_movel(&before, in_order);
    let done = run(&mut app, Call::new("rapid.write").with("text", &good));
    // THEN the text is taken: it is the station's program now.
    assert!(done.is_ok(), "{good_line}: {done:?}");
    let now = read(&mut app, None);
    assert!(now.contains(&good_line), "{now:#?}");

    // --- Backup --------------------------------------------------------
    // GIVEN the synthetic sample backup (RobotWare 6.10.01), opened.
    let dir = scratch("sc-m1-01");
    let backup = dir.join("Cell");
    write_sample_backup(&backup).unwrap();
    let mut app = AppAutomation::default();
    run(
        &mut app,
        Call::new("open").with("path", backup.display().to_string()),
    )
    .unwrap();
    let cell = app.state.cell.as_ref().unwrap();
    let rw = cell.robotware.clone().unwrap();
    assert!(rw.starts_with("6.10"), "{rw}");
    assert!(
        Target::parse(&rw)
            .unwrap()
            .builtin_signature("MoveL", BuiltinKind::Instruction)
            .is_some(),
        "the backup's RobotWare {rw} must be one whose builtin arguments are judged"
    );
    let check = |app: &mut AppAutomation| run(app, Call::new("program.check")).unwrap();
    assert!(check(&mut app).message.starts_with("builds"));
    let original = read(&mut app, Some("Seams"));
    // WHEN the Seams module gets the same slip and the program is checked.
    let (_, bad_line, bad) = rewrite_first_movel(&original, slipped);
    let said = run(
        &mut app,
        Call::new("rapid.write")
            .with("module", "Seams")
            .with("text", &bad),
    )
    .unwrap();
    // THEN the text is kept (a module that does not build is kept, its
    // diagnostics say why) …
    assert!(said.message.contains("written"), "{}", said.message);
    assert!(
        read(&mut app, Some("Seams")).contains(&bad_line),
        "the slipped line was not kept"
    );
    // … and the check names the order rule and the manual page.
    let report = check(&mut app);
    assert!(
        report.message.starts_with("does not build"),
        "{}",
        report.message
    );
    let rows: Vec<&String> = report
        .rows
        .iter()
        .filter(|r| r.contains("parameter order") && r.contains(&cite))
        .collect();
    assert_eq!(rows.len(), 1, "{:#?}", report.rows);
    assert!(rows[0].starts_with("error"), "{}", rows[0]);
    // … and it is the report's only row: the slip says nothing else.
    assert_eq!(report.rows.len(), 1, "{:#?}", report.rows);
    // WHEN \ID follows the target instead, nothing is said about the
    // builtin's arguments.
    let (_, _, ordered) = rewrite_first_movel(&original, in_order);
    run(
        &mut app,
        Call::new("rapid.write")
            .with("module", "Seams")
            .with("text", &ordered),
    )
    .unwrap();
    let report = check(&mut app);
    assert!(
        report.rows.iter().all(|r| !r.contains("syntax p.")),
        "{:#?}",
        report.rows
    );
    // WHEN the corrected text is written back.
    let corrected = original.join("\n") + "\n";
    run(
        &mut app,
        Call::new("rapid.write")
            .with("module", "Seams")
            .with("text", &corrected),
    )
    .unwrap();
    // THEN the program builds again.
    let report = check(&mut app);
    assert!(
        report.message.starts_with("builds"),
        "{}: {:#?}",
        report.message,
        report.rows
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Run one engine command as a script or a client does (no window).
fn engine(app: &mut AppAutomation, line: &str) -> Result<openstation_app::api::Outcome, String> {
    use openstation_app::api::{self, Call, Ctx};
    let call = Call::parse(line).map_err(|e| e.message)?;
    let mut ctx = Ctx {
        app,
        settings: None,
    };
    api::run(&mut ctx, &call).map_err(|e| e.message)
}

/// SC-M2-15, the engine half: hide, show everything, show only. The
/// right-click Hide and the hover highlight in the window are
/// `tests/ui_headless.rs::sc_m2_15_right_click_hide_and_hover_in_the_window`.
#[test]
fn sc_m2_15_hide_show_only_and_show_everything() {
    use station_model::scene::ObjectKind;

    let visible = |app: &AppAutomation, name: &str| display_of(app, name).visible;
    let robot_shown = |app: &AppAutomation| {
        let objects = app.state.station.objects();
        let robot: Vec<_> = objects
            .iter()
            .filter(|o| matches!(o.kind, ObjectKind::Robot | ObjectKind::RobotLink))
            .collect();
        assert!(robot.len() >= 7, "the robot and its links");
        robot.iter().all(|o| o.display.visible)
    };

    // GIVEN the demo station, the robot turned out of a view from above
    // the plate (A4).
    let mut app = AppAutomation::new(AppState::demo());
    engine(&mut app, "robot.joints deg=-90,0,0,0,0,0").unwrap();
    let steps = |app: &AppAutomation| app.state.journal.undo_len();
    let at_first = steps(&app);

    // WHEN the plate is hidden.
    let out = engine(&mut app, "object.hide objects=Plate").unwrap();
    // THEN it reports hidden, in one undo step; the table stays.
    assert_eq!(out.message, "hid 1 part");
    assert!(!visible(&app, "Plate") && visible(&app, "Table"));
    assert!(display_of(&app, "Plate").drawn.hidden);
    assert_eq!(steps(&app), at_first + 1);
    // AND a hidden part is not hit: a free target cast down through the
    // plate's middle lands on the table under it (z = 720; the plate's top
    // is at 730). A ray/triangle point: within 1e-9 mm.
    let out = engine(
        &mut app,
        "target.snap at=1600,0,730 mode=free name=pThrough",
    )
    .unwrap();
    assert!(out.message.contains("on Table"), "{}", out.message);
    let [x, y, z] = world_translation(&app, "pThrough");
    assert!((x - 1600.0).abs() < 1e-9 && y.abs() < 1e-9, "{x} {y}");
    assert!((z - 720.0).abs() < 1e-9, "{z}");
    engine(&mut app, "undo").unwrap();
    assert_eq!(steps(&app), at_first + 1);

    // WHEN everything is shown.
    let out = engine(&mut app, "object.show").unwrap();
    // THEN all is visible and it says how many it showed; one undo step.
    assert_eq!(out.message, "showed 1 part");
    assert!(visible(&app, "Plate") && visible(&app, "Table"));
    assert_eq!(steps(&app), at_first + 2);

    // WHEN only the table is shown.
    let out = engine(&mut app, "display.show-only objects=Table").unwrap();
    // THEN the table, the robot and the work object stay, the plate goes;
    // one undo step.
    assert!(out.message.contains("hid 1 part"), "{}", out.message);
    assert!(visible(&app, "Table") && visible(&app, "wobj_plate"));
    assert!(robot_shown(&app));
    assert!(!visible(&app, "Plate"));
    assert_eq!(steps(&app), at_first + 3);

    // WHEN everything is shown again, and that is undone.
    let out = engine(&mut app, "object.show").unwrap();
    assert_eq!(out.message, "showed 1 part");
    assert!(visible(&app, "Plate"));
    assert_eq!(steps(&app), at_first + 4);
    engine(&mut app, "undo").unwrap();
    // THEN undo goes back to "only the table".
    assert!(!visible(&app, "Plate") && visible(&app, "Table"));
    assert_eq!(steps(&app), at_first + 3);
    // AND showing what is shown changes nothing and records nothing.
    engine(&mut app, "object.show").unwrap();
    let out = engine(&mut app, "object.show").unwrap();
    assert_eq!(out.message, "showed 0 parts");
    assert_eq!(steps(&app), at_first + 4);
}

/// SC-M2-16: Open recent through the engine, with the list kept in a file.
/// The File menu showing the same list is
/// `tests/ui_headless.rs::sc_m2_16_open_recent_in_the_file_menu_and_through_the_window`.
#[test]
fn sc_m2_16_open_recent_lists_opens_and_forgets() {
    use openstation_app::recent::RecentFiles;

    let dir = scratch("sc-m2-16");
    let store = dir.join("settings").join("recent.txt");
    let stored = || -> Vec<PathBuf> {
        std::fs::read_to_string(&store)
            .unwrap_or_default()
            .lines()
            .map(PathBuf::from)
            .collect()
    };
    let target_names = |app: &AppAutomation| -> Vec<String> {
        app.state
            .station
            .targets()
            .iter()
            .map(|t| t.name.clone())
            .collect()
    };

    // GIVEN two saved stations A and B, each with a target of its own.
    let a = dir.join("station_a.ostation");
    let b = dir.join("station_b.ostation");
    for (path, target) in [(&a, "pA"), (&b, "pB")] {
        let mut maker = AppAutomation::new(AppState::demo());
        engine(
            &mut maker,
            &format!("target.create name={target} at=10,20,30"),
        )
        .unwrap();
        archive::save_file(&maker.state, path).unwrap();
    }
    // AND a facade whose Open recent is kept in a scratch file.
    let mut app = AppAutomation::new(AppState::demo());
    app.recent = RecentFiles::load(store.clone());

    // WHEN A, then B, are opened.
    engine(&mut app, &format!("open path=\"{}\"", a.display())).unwrap();
    engine(&mut app, &format!("open path=\"{}\"", b.display())).unwrap();
    // THEN the list is B, A: newest first, numbered, and in the file.
    let out = engine(&mut app, "recent.list").unwrap();
    assert_eq!(
        out.rows,
        [format!("1  {}", b.display()), format!("2  {}", a.display())]
    );
    assert_eq!(
        out.message,
        "2 recent files, newest first (recent.open n=… opens one)"
    );
    assert_eq!(stored(), [b.clone(), a.clone()]);

    // WHEN the second is opened.
    let out = engine(&mut app, "recent.open n=2").unwrap();
    // THEN it is A, as `open` would load it, and A is on top.
    assert!(out.reloaded);
    assert_eq!(out.message, format!("opened {}", a.display()));
    let names = target_names(&app);
    assert!(names.iter().any(|n| n == "pA"), "{names:?}");
    assert!(!names.iter().any(|n| n == "pB"), "{names:?}");
    assert_eq!(app.state.station_path.as_deref(), Some(a.as_path()));
    assert_eq!(stored(), [a.clone(), b.clone()]);

    // WHEN B's file is deleted and the second entry (now B) is opened.
    std::fs::remove_file(&b).unwrap();
    let err = engine(&mut app, "recent.open n=2").unwrap_err();
    // THEN it is refused, named, and taken off the list and its file; A
    // stays open.
    assert_eq!(
        err,
        format!(
            "{} is no longer there; it was taken off Open recent.",
            b.display()
        )
    );
    assert_eq!(app.recent.paths(), std::slice::from_ref(&a));
    assert_eq!(stored(), std::slice::from_ref(&a));
    assert_eq!(app.state.station_path.as_deref(), Some(a.as_path()));
    // AND a number past the list's end is refused with what it takes.
    let err = engine(&mut app, "recent.open n=2").unwrap_err();
    assert!(err.contains("from 1 to 1"), "{err}");
    let err = engine(&mut app, "recent.open n=0").unwrap_err();
    assert!(err.contains("from 1 to 1"), "{err}");

    // WHEN the list is cleared.
    let out = engine(&mut app, "recent.clear").unwrap();
    // THEN it is empty, and so is its file.
    assert_eq!(out.message, "Open recent cleared (1 file taken off)");
    assert!(app.recent.paths().is_empty());
    assert_eq!(std::fs::read_to_string(&store).unwrap(), "");
    let err = engine(&mut app, "recent.open n=1").unwrap_err();
    assert!(err.contains("Open recent is empty"), "{err}");
    assert_eq!(
        engine(&mut app, "recent.list").unwrap().message,
        "Open recent is empty"
    );

    // AND a station saved under a new name goes on top, as one opened does.
    let c = dir.join("station_c.ostation");
    engine(&mut app, &format!("save path=\"{}\"", c.display())).unwrap();
    assert_eq!(stored(), std::slice::from_ref(&c));

    // AND an imported part goes on top too; opening it from the list
    // imports it again, as File > Open recent does, and the station stays.
    let part = mesh_sample("cube_stl.stl");
    engine(&mut app, &format!("import path=\"{}\"", part.display())).unwrap();
    assert_eq!(stored().len(), 2);
    assert!(stored()[0].ends_with("cube_stl.stl"), "{:?}", stored());
    let parts_before = entity_names(&app).len();
    let out = engine(&mut app, "recent.open n=1").unwrap();
    assert_eq!(
        out.message,
        "imported cube_stl (12 triangles, 0 exact circles)"
    );
    assert!(!out.reloaded);
    assert_eq!(entity_names(&app).len(), parts_before + 1);
    assert_eq!(app.state.station_path.as_deref(), Some(c.as_path()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M2-19: the station's target RobotWare is changed after the station
/// was made, saved, reloaded, refused when it is no version, undone, and
/// refused with a backup open (a backup's RobotWare comes from its index).
/// The Controller card doing the same in the window is
/// `tests/ui_headless.rs::sc_m2_19_the_controller_card_edits_the_station_robotware`.
#[test]
fn sc_m2_19_the_target_robotware_is_changed_saved_and_reloaded() {
    use openstation_app::program;
    use rapid_core::target::Target;

    let dir = scratch("sc-m2-19");
    // GIVEN the demo station, its program for RobotWare 6.10.01.
    let mut app = AppAutomation::new(AppState::demo());
    assert_eq!(app.state.program.robotware, "6.10.01");
    let steps = app.state.journal.undo_len();

    // WHEN its target is changed to RobotWare 6.16.03.
    let out = engine(&mut app, "station.robotware version=6.16.03").unwrap();
    // THEN the answer names the version, its rows are what this build
    // verifies for it, it is one undo step, and the program builds for it.
    assert_eq!(
        out.message,
        "target RobotWare 6.16.03: the program is checked for it from now on"
    );
    assert_eq!(out.rows, Target::parse("6.16.03").unwrap().notes());
    assert_eq!(out.rows.len(), 3);
    assert_eq!(app.state.program.robotware, "6.16.03");
    assert_eq!(app.state.journal.undo_len(), steps + 1);
    let built = program::build(
        &app.state.station,
        app.state.robot.as_ref(),
        &app.state.program,
    )
    .unwrap();
    assert!(built.is_clean(), "{:?}", built.diagnostics);
    // AND the same version again changes nothing and records nothing.
    let out = engine(&mut app, "station.robotware version=6.16.3").unwrap();
    assert_eq!(out.message, "target RobotWare is already 6.16.03");
    assert_eq!(app.state.journal.undo_len(), steps + 1);

    // WHEN it is saved and loaded through the facade in a fresh app.
    let file = dir.join("robotware.ostation");
    engine(&mut app, &format!("save path=\"{}\"", file.display())).unwrap();
    let mut fresh = AppAutomation::new(AppState::demo());
    fresh.load_station(&file).unwrap();
    // THEN the reloaded station is for RobotWare 6.16.03.
    assert_eq!(fresh.state.program.robotware, "6.16.03");

    // WHEN a text that is no version is given there.
    let fresh_steps = fresh.state.journal.undo_len();
    let err = engine(&mut fresh, "station.robotware version=nine").unwrap_err();
    // THEN it is refused naming the text, and nothing changes.
    assert_eq!(
        err,
        "'nine' is not a RobotWare version this build understands (for example 6.10.01)."
    );
    assert_eq!(fresh.state.program.robotware, "6.16.03");
    assert_eq!(fresh.state.journal.undo_len(), fresh_steps);

    // WHEN the change is undone in the first app.
    engine(&mut app, "undo").unwrap();
    // THEN its program is for RobotWare 6.10.01 again.
    assert_eq!(app.state.program.robotware, "6.10.01");
    assert_eq!(app.state.journal.undo_len(), steps);

    // GIVEN the synthetic sample backup opened (RobotWare from its index).
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    engine(&mut app, &format!("open path=\"{}\"", backup.display())).unwrap();
    let cell_rw = app.state.cell.as_ref().unwrap().robotware.clone();
    let station_rw = app.state.program.robotware.clone();
    let backup_steps = app.state.journal.undo_len();
    // WHEN the command is given.
    let err = engine(&mut app, "station.robotware version=6.16.03").unwrap_err();
    // THEN it is refused, saying where a backup's RobotWare comes from, and
    // neither the backup's nor the station's RobotWare changes.
    assert_eq!(
        err,
        "A backup is open: its RobotWare comes from the backup's index and is not changed here."
    );
    assert_eq!(app.state.cell.as_ref().unwrap().robotware, cell_rw);
    assert_eq!(app.state.program.robotware, station_rw);
    assert_eq!(app.state.journal.undo_len(), backup_steps);
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// M3 motion through the app: SC-M3-10 to SC-M3-13, SC-M3-15.
//
// RAPID motion instructions and the arguments `\V`, `\T`, `\Z` take effect
// only where the code runs as written: a routine of an opened backup. A
// station's program is generated from its paths, and Code to Station keeps
// moves, targets, work objects and the tool, nothing else. So SC-M3-10 and
// SC-M3-12 run in the synthetic sample backup, and SC-M3-11 (plain MoveJ
// and MoveL with predefined data) in the station. Every target is worked
// out from joint angles or walked to with the IK and checked with
// `ik::solve_with_conf`, so no scenario depends on a lucky pose.
//
// These run in CI on Windows, Linux and macOS: every tolerance is far
// above what different maths libraries can change, and small rotations
// are measured from the vector part of the relative quaternion
// (`m3::angle`), never with an arc-cosine.

/// Helpers of the M3 motion scenarios.
mod m3 {
    use super::scratch;
    use glam::{DQuat, DVec3};
    use kine::fk;
    use kine::ik::{self, ConfData, ConfMatch};
    use kine::model::RobotModel;
    use openstation_app::api::{self, Call, Ctx, Outcome};
    use openstation_app::hook::AppAutomation;
    use openstation_app::imported::{ImportedCell, RunInsights, write_sample_backup};
    use station_model::scene::Pose;
    use std::path::PathBuf;

    /// Run one engine command as the Code tab and the command line do.
    pub fn run(app: &mut AppAutomation, call: Call) -> Result<Outcome, String> {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        api::run(&mut ctx, &call).map_err(|e| e.message)
    }

    /// A RAPID number: nine decimals, trailing zeros trimmed. A billionth
    /// of a millimetre, of a degree or of a quaternion part is far below
    /// every tolerance of these scenarios.
    fn num(v: f64) -> String {
        let mut s = format!("{v:.9}");
        while s.contains('.') && s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
        if s == "-0" { "0".to_owned() } else { s }
    }

    /// A `robtarget` literal as the sample backup writes them: position,
    /// orientation scalar first, robot configuration, external axes
    /// unused.
    pub fn robtarget(pose: &Pose, conf: ConfData) -> String {
        let (t, q) = (pose.translation, pose.rotation.normalize());
        format!(
            "[[{},{},{}],[{},{},{},{}],[{},{},{},{}],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]]",
            num(t.x),
            num(t.y),
            num(t.z),
            num(q.w),
            num(q.x),
            num(q.y),
            num(q.z),
            conf.cf1,
            conf.cf4,
            conf.cf6,
            conf.cfx,
        )
    }

    /// A `jointtarget` literal: axes 1 to 6 in degrees, external axes
    /// unused.
    pub fn jointtarget(joints: &[f64; 6]) -> String {
        let axes: Vec<String> = joints.iter().map(|j| num(j.to_degrees())).collect();
        format!(
            "[[{}],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]]",
            axes.join(",")
        )
    }

    /// Walk the flange in `steps` equal steps along the straight line from
    /// `from` to `to` (the orientation turning evenly), chaining the
    /// nearest IK solution from `seed`, as a linear move does. The axes at
    /// `to`.
    pub fn walk(model: &RobotModel, seed: [f64; 6], from: Pose, to: Pose, steps: u32) -> [f64; 6] {
        let mut joints = seed;
        for k in 1..=steps {
            let f = f64::from(k) / f64::from(steps);
            let flange = Pose {
                translation: from.translation.lerp(to.translation, f),
                rotation: from.rotation.slerp(to.rotation, f),
            };
            joints = ik::nearest_to_seed(model, &flange, &joints)
                .unwrap()
                .unwrap_or_else(|| {
                    panic!("no in-limit solution at step {k} of {steps} toward {to:?}")
                })
                .joints;
        }
        joints
    }

    /// The configuration of `joints`, checked: the IK asked for their
    /// flange pose with that configuration, from the home posture, gives
    /// exactly that configuration and pose back.
    pub fn checked_conf(model: &RobotModel, joints: &[f64; 6]) -> ConfData {
        let flange = fk::flange_pose(model, joints);
        let conf = ik::conf_data(model, joints).unwrap();
        let (sol, matched) = ik::solve_with_conf(model, &flange, &[0.0; 6], conf)
            .unwrap()
            .unwrap_or_else(|| panic!("{flange:?} has no in-limit solution"));
        assert_eq!(matched, ConfMatch::Exact, "{flange:?} in {conf:?}");
        assert_eq!(sol.conf, conf);
        let back = fk::flange_pose(model, &sol.joints);
        assert!((back.translation - flange.translation).length() < 1e-6);
        assert!(angle(back.rotation, flange.rotation) < 1e-9);
        conf
    }

    /// The angle between two orientations (rad), from the vector part of
    /// the relative quaternion: exact for small angles, where an
    /// arc-cosine (`DQuat::angle_between`) reads about 2e-8 rad for two
    /// equal orientations.
    pub fn angle(a: DQuat, b: DQuat) -> f64 {
        let d = (a.inverse() * b).normalize();
        2.0 * DVec3::new(d.x, d.y, d.z).length().atan2(d.w.abs())
    }

    /// The synthetic sample backup, written to a scratch folder and opened
    /// with `open`, as File > Open does.
    pub fn open_sample_backup(test: &str) -> (PathBuf, AppAutomation) {
        let dir = scratch(test);
        let backup = dir.join("Cell");
        write_sample_backup(&backup).unwrap();
        let mut app = AppAutomation::default();
        run(
            &mut app,
            Call::new("open").with("path", backup.display().to_string()),
        )
        .unwrap();
        assert!(app.state.cell.is_some(), "the backup did not open");
        (dir, app)
    }

    /// Add declarations and routines to the sample's program module
    /// `Seams` with `rapid.write` (its own routine stays, so `main` still
    /// builds), and check that the program builds.
    pub fn add_to_seams(app: &mut AppAutomation, decls: &str, procs: &str) {
        let lines = run(app, Call::new("rapid.read").with("module", "Seams"))
            .unwrap()
            .rows;
        let head = lines
            .iter()
            .position(|l| l.trim_start().starts_with("MODULE Seams"))
            .unwrap_or_else(|| panic!("no MODULE line in {lines:#?}"));
        let end = lines
            .iter()
            .rposition(|l| l.trim() == "ENDMODULE")
            .unwrap_or_else(|| panic!("no ENDMODULE in {lines:#?}"));
        let mut text = String::new();
        for line in &lines[..=head] {
            text.push_str(line);
            text.push('\n');
        }
        text.push_str(decls);
        for line in &lines[head + 1..end] {
            text.push_str(line);
            text.push('\n');
        }
        text.push_str(procs);
        for line in &lines[end..] {
            text.push_str(line);
            text.push('\n');
        }
        let said = run(
            app,
            Call::new("rapid.write")
                .with("module", "Seams")
                .with("text", &text),
        )
        .unwrap();
        assert!(said.message.contains("written"), "{}", said.message);
        let check = run(app, Call::new("program.check")).unwrap();
        assert!(
            check.message.starts_with("builds"),
            "{}: {:#?}",
            check.message,
            check.rows
        );
    }

    /// The open backup.
    pub fn cell(app: &AppAutomation) -> &ImportedCell {
        app.state.cell.as_ref().unwrap()
    }

    /// The last run's insights, which must be of `entry` and clean.
    pub fn insights<'a>(app: &'a AppAutomation, entry: &str) -> &'a RunInsights {
        let insights = cell(app).insights.as_ref().unwrap();
        assert_eq!(insights.entry, entry);
        assert!(insights.clean, "the run of {entry} did not end cleanly");
        insights
    }

    /// Start and end time (s) of the one executed move to `label` in the
    /// last run.
    pub fn move_span(app: &AppAutomation, label: &str) -> (f64, f64) {
        let cell = cell(app);
        let insights = cell.insights.as_ref().unwrap();
        let spans: Vec<(f64, f64)> = insights
            .marks
            .iter()
            .filter(|m| {
                m.mv.and_then(|i| cell.build.moves.get(i))
                    .is_some_and(|mv| mv.target_label == label)
            })
            .map(|m| (m.t_start, m.t_end))
            .collect();
        assert_eq!(spans.len(), 1, "moves to {label}: {spans:?}");
        spans[0]
    }

    /// The TCP speeds (mm/s) of the last run over trace steps that lie
    /// wholly inside `[from, to]` (s).
    pub fn speeds_within(insights: &RunInsights, from: f64, to: f64) -> Vec<f64> {
        let mut out = Vec::new();
        for (i, speed) in insights.tcp_speed.iter().enumerate().skip(1) {
            let (t0, t1) = (insights.tcp_world[i - 1].0, insights.tcp_world[i].0);
            if t0 >= from
                && t1 <= to
                && let Some(v) = speed
            {
                out.push(*v);
            }
        }
        out
    }

    /// The last run's log.
    pub fn log(app: &AppAutomation) -> Vec<String> {
        app.last_sim.as_ref().unwrap().report.log.clone()
    }

    /// The log line of the move to `name` (`MoveL pA: 0.612 s (t=…)…`).
    pub fn move_line<'a>(log: &'a [String], label: &str, name: &str) -> &'a str {
        let head = format!("{label} {name}:");
        let lines: Vec<&String> = log.iter().filter(|l| l.starts_with(&head)).collect();
        assert_eq!(lines.len(), 1, "log lines of {name}: {log:#?}");
        lines[0]
    }
}

/// SC-M3-10: a short near-singular stretch in a blended chain slows only
/// itself. M3-c1 replaced the planner's one stretch of the whole path by
/// local caps: the axis speeds are checked along the path, and only the
/// stretch where an axis binds runs slower.
#[test]
fn sc_m3_10_near_singular_stretch_slows_only_itself() {
    use glam::DVec3;
    use kine::fk;
    use openstation_app::api::Call;
    use station_model::scene::Pose;

    // GIVEN the synthetic sample backup, opened.
    let (dir, mut app) = m3::open_sample_backup("sc-m3-10");
    let model = m3::cell(&app).robot().clone();
    let base = m3::cell(&app).base;
    // The near-singular recipe (docs/plan/m3-tests-motion.md, as M3-c1
    // chose it for this scenario): the posture with axis 5 at 0.5°, its
    // flange pose P. B runs 200 mm along x through P with P's orientation;
    // A (600 mm along y) leads into it and C (600 mm along y) out of it,
    // one orientation throughout. Worked out in the robot's base frame and
    // written in world coordinates through the cell's base.
    let near = [-0.5, 0.0, -0.2, 2.6, 0.5f64.to_radians(), 0.2];
    let mid = fk::flange_pose(&model, &near);
    let at = |p: DVec3| Pose {
        translation: p,
        rotation: mid.rotation,
    };
    let b0 = mid.translation - 100.0 * DVec3::X;
    let b1 = mid.translation + 100.0 * DVec3::X;
    let a0 = b0 - 600.0 * DVec3::Y;
    let c1 = b1 + 600.0 * DVec3::Y;
    // The axes along the chain, walked from the near-singular posture so
    // every target is in the configuration the run passes it in.
    let j_b0 = m3::walk(&model, near, mid, at(b0), 100);
    let j_a0 = m3::walk(&model, j_b0, at(b0), at(a0), 300);
    let j_b1 = m3::walk(&model, near, mid, at(b1), 100);
    let j_c1 = m3::walk(&model, j_b1, at(b1), at(c1), 300);
    // Passing the wrist singularity turns axes 4 and 6 by about 164° each,
    // so B's two ends lie in different cf4/cf6 quadrants. The controller's
    // configuration supervision still lets the linear move B go from one
    // to the other: for a 6-axis robot axes 1, 4 and 6 may turn up to 180°
    // and cfx must not change (ConfL\On; 3HAC050917-001 rev AC §1.55
    // pp. 160-161 and §3.20 p. 1651, the rule `reach` applies).
    let (conf_b0, conf_b1) = (
        m3::checked_conf(&model, &j_b0),
        m3::checked_conf(&model, &j_b1),
    );
    assert_eq!(conf_b0.cfx, conf_b1.cfx, "B's ends: {j_b0:?} and {j_b1:?}");
    for k in [0usize, 3, 5] {
        assert!(
            (j_b1[k] - j_b0[k]).abs() < 170f64.to_radians(),
            "axis {} turns {:.1}° along B",
            k + 1,
            (j_b1[k] - j_b0[k]).abs().to_degrees()
        );
    }
    // A and C start and end far from the wrist singularity.
    for j in [&j_a0, &j_c1] {
        assert!(j[4].abs() > 5f64.to_radians(), "axis 5 at {j:?}");
    }
    let target = |name: &str, p: DVec3, joints: &[f64; 6]| {
        format!(
            "    CONST robtarget {name}:={};\n",
            m3::robtarget(&base.compose(at(p)), m3::checked_conf(&model, joints))
        )
    };
    let decls = format!(
        "    CONST jointtarget jM310Start:={};\n{}{}{}",
        m3::jointtarget(&j_a0),
        target("pM310A", b0, &j_b0),
        target("pM310B", b1, &j_b1),
        target("pM310C", c1, &j_c1),
    );
    let procs = "    PROC Sc_M3_10()\n\
                 \x20       MoveAbsJ jM310Start,v1000,fine,tool0;\n\
                 \x20       MoveL pM310A,v1000,z10,tool0;\n\
                 \x20       MoveL pM310B,v1000,z10,tool0;\n\
                 \x20       MoveL pM310C,v1000,fine,tool0;\n\
                 \x20   ENDPROC\n";
    m3::add_to_seams(&mut app, &decls, procs);

    // WHEN the routine is simulated.
    let out = m3::run(&mut app, Call::new("simulate").with("entry", "Sc_M3_10")).unwrap();
    assert!(out.message.starts_with("ran Sc_M3_10"), "{}", out.message);

    // THEN it ran without an error …
    let report = &app.last_sim.as_ref().unwrap().report;
    assert!(report.error.is_none(), "{:?}", report.error);
    let insights = m3::insights(&app, "Sc_M3_10");
    // … only B's log line says an axis held it back, and no line carries
    // the old whole-path stretch …
    let log = m3::log(&app);
    let line = |name: &str| m3::move_line(&log, "MoveL", name);
    assert!(
        line("pM310B").contains(", held back by joint speed +"),
        "{}",
        line("pM310B")
    );
    for other in ["pM310A", "pM310C"] {
        assert!(!line(other).contains("held back"), "{}", line(other));
    }
    assert!(
        !log.iter().any(|l| l.contains("joint-speed limited x")),
        "{log:#?}"
    );
    // … both corners are fly-by points (one blended chain) …
    for zoned in ["pM310A", "pM310B"] {
        assert!(line(zoned).contains(", fly-by"), "{}", line(zoned));
    }
    // … A and C reach their programmed 1000 mm/s within 1 % in the middle
    // 80 % of their time, while B runs slower than that in its middle.
    let middle = |label: &str, share: f64| -> Vec<f64> {
        let (t0, t1) = m3::move_span(&app, label);
        let margin = (t1 - t0) * (1.0 - share) / 2.0;
        let speeds = m3::speeds_within(insights, t0 + margin, t1 - margin);
        assert!(speeds.len() >= 5, "{label}: {speeds:?}");
        speeds
    };
    let peak = |v: &[f64]| v.iter().copied().fold(f64::MIN, f64::max);
    for label in ["pM310A", "pM310C"] {
        let top = peak(&middle(label, 0.8));
        assert!(
            (990.0..=1010.0).contains(&top),
            "{label}: peak {top:.2} mm/s"
        );
    }
    let slowest = middle("pM310B", 0.8).into_iter().fold(f64::MAX, f64::min);
    assert!(slowest < 990.0, "B never slowed: {slowest:.2} mm/s");
    // … and the run really took B within 0.5° of the wrist singularity:
    // the smallest |axis 5| over the joint samples inside B's span (it read
    // 0.4255° when this was written).
    let (b_start, b_end) = m3::move_span(&app, "pM310B");
    let closest_axis5 = report
        .trajectory
        .iter()
        .filter(|s| s.t >= b_start && s.t <= b_end)
        .map(|s| s.joints[4].abs())
        .fold(f64::MAX, f64::min);
    assert!(
        closest_axis5 <= 0.5f64.to_radians(),
        "B's closest axis 5: {:.4}°",
        closest_axis5.to_degrees()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M3-11: a large reorientation starts at the reorientation zone, not
/// before it (M3-c2: `pzone_ori` and `zone_ori` of zonedata, 3HAC050917-001
/// §3.102 pp. 1822-1826; the blend's shape is A-M3-3). In a station: the
/// moves are plain MoveJ and MoveL with predefined data, which Code to
/// Station keeps.
#[test]
fn sc_m3_11_reorientation_starts_at_the_zone() {
    use glam::{DQuat, DVec3};
    use kine::{fk, ik};
    use openstation_app::api::Call;
    use openstation_app::program::MoveKind;
    use station_model::scene::Pose;

    // GIVEN the demo station.
    let mut app = AppAutomation::new(AppState::demo());
    let robot = app.state.robot.as_ref().unwrap();
    let model = robot.model.clone();
    let base = app.state.station.world_pose(robot.base).unwrap();
    // P1 -> P2: 400 mm along y, the tool pointing down, no reorientation.
    // P2 -> P3: 400 mm up, the tool turning 30° about its own z. The tool
    // down is [0, 0, 1, 0], exact in the six decimals the station writes
    // its program with, so P1's orientation is the same in the run.
    let down = DQuat::from_xyzw(0.0, 1.0, 0.0, 0.0);
    let turned = down * DQuat::from_rotation_z(30f64.to_radians());
    let p1 = Pose {
        translation: DVec3::new(1200.0, -400.0, 1000.0),
        rotation: down,
    };
    let p2 = Pose {
        translation: DVec3::new(1200.0, 0.0, 1000.0),
        rotation: down,
    };
    let p3 = Pose {
        translation: DVec3::new(1200.0, 0.0, 1400.0),
        rotation: turned,
    };
    let j1 = ik::nearest_to_seed(&model, &p1, &[0.0, 0.0, 0.0, 0.0, 1.5, 0.0])
        .unwrap()
        .unwrap()
        .joints;
    let j2 = m3::walk(&model, j1, p1, p2, 200);
    let j3 = m3::walk(&model, j2, p2, p3, 200);
    let target = |name: &str, pose: &Pose, joints: &[f64; 6]| {
        format!(
            "    CONST robtarget {name}:={};\n",
            m3::robtarget(&base.compose(*pose), m3::checked_conf(&model, joints))
        )
    };
    let text = format!(
        "MODULE M3Reorient\n{}{}{}\
         \x20   PROC main()\n\
         \x20       Path_M3_11;\n\
         \x20   ENDPROC\n\
         \x20   PROC Path_M3_11()\n\
         \x20       MoveJ P1,v1000,fine,tool0;\n\
         \x20       MoveL P2,v100,z50,tool0;\n\
         \x20       MoveL P3,v100,fine,tool0;\n\
         \x20   ENDPROC\n\
         ENDMODULE\n",
        target("P1", &p1, &j1),
        target("P2", &p2, &j2),
        target("P3", &p3, &j3),
    );
    let said = m3::run(&mut app, Call::new("rapid.write").with("text", &text)).unwrap();
    assert!(
        said.message
            .starts_with("the RAPID is now the station's program"),
        "{}",
        said.message
    );
    // The station's program is now that path, with its data as written.
    let path = app
        .state
        .program
        .paths
        .iter()
        .find(|p| p.name == "Path_M3_11")
        .unwrap_or_else(|| panic!("no Path_M3_11 in {:#?}", app.state.program.paths));
    let rows: Vec<(bool, &str, &str)> = path
        .rows
        .iter()
        .map(|r| {
            (
                matches!(r.kind, MoveKind::Joint),
                r.speed.as_str(),
                r.zone.as_str(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (true, "v1000", "fine"),
            (false, "v100", "z50"),
            (false, "v100", "fine")
        ]
    );
    assert!(
        path.rows[1..]
            .iter()
            .all(|r| matches!(r.kind, MoveKind::Linear))
    );

    // WHEN the station is simulated.
    let out = m3::run(&mut app, Call::new("simulate")).unwrap();
    assert!(out.message.starts_with("ran main"), "{}", out.message);

    // THEN the run is clean, P2 is a fly-by point …
    let report = &app.last_sim.as_ref().unwrap().report;
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(
        m3::move_line(&report.log, "MoveL", "P2").contains(", fly-by"),
        "{:#?}",
        report.log
    );
    // … and along the line P1 -> P2 (from the start of the move to P2)
    // the tool keeps P1's orientation while the TCP is 77 mm or more from
    // P2. The reorientation zone of z50 is 75 mm on this side (pzone_ori;
    // the move does not turn the tool) and 75 mm on the other
    // (min(75 mm, 7.5° / 30° of 400 mm)), so the tool starts to turn at
    // 75 mm: the first sample at 70 mm or nearer has turned more than
    // 1e-3° (the cubic blend starts slowly; 0.019° at 68.5 mm when this
    // scenario was written).
    assert_eq!(report.marks.len(), 3, "{:#?}", report.marks);
    let from_t = report.marks[1].t_start;
    let (w1, w2) = (base.compose(p1), base.compose(p2));
    let along = (w2.translation - w1.translation).normalize();
    let length = (w2.translation - w1.translation).length();
    let (mut kept, mut first_near) = (0usize, None);
    for s in report.trajectory.iter().filter(|s| s.t >= from_t) {
        let tcp = base.compose(fk::flange_pose(&model, &s.joints));
        let rel = tcp.translation - w1.translation;
        let u = rel.dot(along);
        let off_line = (rel - u * along).length();
        if off_line > 1e-4 || !(-1e-4..=length + 1e-4).contains(&u) {
            continue;
        }
        let d = length - u;
        let turn = m3::angle(w1.rotation, tcp.rotation);
        if d >= 77.0 {
            assert!(
                turn < 1e-6f64.to_radians(),
                "turned {:.3e}° at {d:.3} mm before P2 (t={:.3} s)",
                turn.to_degrees(),
                s.t
            );
            kept += 1;
        } else if d > 50.0 && d <= 70.0 && first_near.is_none() {
            first_near = Some((d, turn));
        }
    }
    // v100 with the station's 20 ms samples: one sample every 2 mm, and
    // the robot stands at P1 at the start.
    assert!(kept >= 150, "only {kept} samples 77 mm or more before P2");
    let (d, turn) = first_near.unwrap_or_else(|| panic!("no sample 50 to 70 mm before P2"));
    assert!(
        turn > 1e-3f64.to_radians(),
        "only {:.3e}° turned at {d:.3} mm before P2",
        turn.to_degrees()
    );
    // AND the run ends on P3 with P3's orientation (written with six
    // decimals by the station, so within 1e-5 rad).
    let fin = base.compose(fk::flange_pose(&model, &report.final_joints));
    let w3 = base.compose(p3);
    assert!((fin.translation - w3.translation).length() < 0.01);
    assert!(m3::angle(fin.rotation, w3.rotation) < 1e-5);
}

/// SC-M3-12: motion settings and motion arguments change the run (M3-c3):
/// `AccSet` halves the acceleration of the moves after it, `\T` gives a
/// move its time and `\V` its TCP speed (3HAC050917-001 rev AC: AccSet
/// p. 27, MoveL `\V` and `\T` p. 463). In the synthetic backup: a station's
/// program would not keep these instructions.
#[test]
fn sc_m3_12_motion_settings_change_the_run() {
    use glam::{DQuat, DVec3};
    use kine::ik;
    use openstation_app::api::Call;
    use station_model::scene::Pose;

    // GIVEN the synthetic sample backup, opened.
    let (dir, mut app) = m3::open_sample_backup("sc-m3-12");
    let model = m3::cell(&app).robot().clone();
    let base = m3::cell(&app).base;
    // Start -> A -> B: two straight 500 mm moves along y, the tool down.
    let down = DQuat::from_xyzw(0.0, 1.0, 0.0, 0.0);
    let at = |y: f64| Pose {
        translation: DVec3::new(1000.0, y, 1000.0),
        rotation: down,
    };
    let j0 = ik::nearest_to_seed(&model, &at(-500.0), &[0.0, 0.0, 0.0, 0.0, 1.5, 0.0])
        .unwrap()
        .unwrap()
        .joints;
    let ja = m3::walk(&model, j0, at(-500.0), at(0.0), 250);
    let jb = m3::walk(&model, ja, at(0.0), at(500.0), 250);
    let target = |name: &str, y: f64, joints: &[f64; 6]| {
        format!(
            "    CONST robtarget {name}:={};\n",
            m3::robtarget(&base.compose(at(y)), m3::checked_conf(&model, joints))
        )
    };
    let decls = format!(
        "{}{}{}",
        target("pM312Start", -500.0, &j0),
        target("pM312A", 0.0, &ja),
        target("pM312B", 500.0, &jb),
    );
    // One routine with AccSet 50, 100 before the two moves, one without.
    let procs = "    PROC Sc_M3_12_AccSet()\n\
                 \x20       MoveJ pM312Start,v1000,fine,tool0;\n\
                 \x20       AccSet 50, 100;\n\
                 \x20       MoveL pM312A,v1000\\T:=5,fine,tool0;\n\
                 \x20       MoveL pM312B,v1000\\V:=300,fine,tool0;\n\
                 \x20   ENDPROC\n\
                 \x20   PROC Sc_M3_12_Default()\n\
                 \x20       MoveJ pM312Start,v1000,fine,tool0;\n\
                 \x20       MoveL pM312A,v1000\\T:=5,fine,tool0;\n\
                 \x20       MoveL pM312B,v1000\\V:=300,fine,tool0;\n\
                 \x20   ENDPROC\n";
    m3::add_to_seams(&mut app, &decls, procs);

    /// What one run gives: the three moves' (start, end) and the `\V`
    /// move's TCP speeds in the middle half of its time.
    struct Run {
        start: (f64, f64),
        timed: (f64, f64),
        fast: (f64, f64),
        fast_speeds: Vec<f64>,
        log: Vec<String>,
    }
    let simulate = |app: &mut AppAutomation, entry: &str| -> Run {
        let out = m3::run(app, Call::new("simulate").with("entry", entry)).unwrap();
        assert!(
            out.message.starts_with(&format!("ran {entry}")),
            "{}",
            out.message
        );
        let report = &app.last_sim.as_ref().unwrap().report;
        assert!(report.error.is_none(), "{entry}: {:?}", report.error);
        let insights = m3::insights(app, entry);
        let fast = m3::move_span(app, "pM312B");
        let quarter = (fast.1 - fast.0) / 4.0;
        Run {
            start: m3::move_span(app, "pM312Start"),
            timed: m3::move_span(app, "pM312A"),
            fast,
            fast_speeds: m3::speeds_within(insights, fast.0 + quarter, fast.1 - quarter),
            log: m3::log(app),
        }
    };
    let duration = |span: (f64, f64)| span.1 - span.0;

    // WHEN the routine without AccSet runs, then the one with it, then the
    // one without again. A run starts where the robot stands, so the last
    // two both start where a run of the routine ends.
    let first = simulate(&mut app, "Sc_M3_12_Default");
    let slow = simulate(&mut app, "Sc_M3_12_AccSet");
    let plain = simulate(&mut app, "Sc_M3_12_Default");

    // THEN every run ended without an error (checked in `simulate`), and
    // nothing in a log says an argument or a setting was passed over.
    for run in [&first, &slow, &plain] {
        assert!(
            !run.log
                .iter()
                .any(|l| l.contains("is ignored") || l.contains("not available")),
            "{:#?}",
            run.log
        );
    }
    // The timed move takes its 5 s and a little more: from and to a stop
    // point the ramps add to the programmed time (p. 463); at 100 mm/s they
    // take hundredths of a second.
    for (name, run) in [("AccSet", &slow), ("default", &plain)] {
        let t = duration(run.timed);
        assert!(
            (5.0..=5.2).contains(&t),
            "{name}: the timed move took {t:.4} s"
        );
    }
    // The \V move holds 300 mm/s within 1 % in the middle half of its time.
    for (name, run) in [("AccSet", &slow), ("default", &plain)] {
        assert!(run.fast_speeds.len() >= 10, "{name}: {:?}", run.fast_speeds);
        for v in &run.fast_speeds {
            assert!(
                (297.0..=303.0).contains(v),
                "{name}: the \\V move ran at {v:.2} mm/s"
            );
        }
    }
    // AccSet 50 halves the acceleration of the moves after it: the \V move
    // speeds up and brakes at 7 500 instead of 15 000 mm/s2, which costs
    // 300 / 7 500 - 300 / 15 000 = 0.02 s more (the planning acceleration,
    // A24). The move before AccSet is not affected.
    let extra = duration(slow.fast) - duration(plain.fast);
    assert!(
        (0.01..=0.03).contains(&extra),
        "the \\V move took {extra:.4} s longer after AccSet 50"
    );
    assert!(
        duration(slow.timed) > duration(plain.timed),
        "the timed move: {:.4} s after AccSet 50, {:.4} s without",
        duration(slow.timed),
        duration(plain.timed)
    );
    assert!(
        (duration(slow.start) - duration(plain.start)).abs() < 1e-9,
        "the MoveJ before AccSet: {:.6} s and {:.6} s",
        duration(slow.start),
        duration(plain.start)
    );
    // AND AccSet does not outlive its run: the settings are back at their
    // defaults when a run starts (AccSet p. 28), so the run after it moves
    // exactly as the run before it.
    for (what, a, b) in [
        ("timed", first.timed, plain.timed),
        ("\\V", first.fast, plain.fast),
    ] {
        assert!(
            (duration(a) - duration(b)).abs() < 1e-9,
            "the {what} move: {:.6} s before the AccSet run, {:.6} s after it",
            duration(a),
            duration(b)
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The program of SC-M3-13, shared with the window check in
/// `ui_headless.rs`.
#[path = "common/singular_moves.rs"]
#[allow(dead_code)]
mod singular_moves;

/// SC-M3-13: singularities are reported per move (M3-c4 measures, M3-c8
/// reports): the run log, `motion.singularities` and the Run tabs' Closest
/// approaches name the moves that came near a singularity, for a station
/// and for an opened backup alike. The distances and the limits (2°,
/// 50 mm, 2°) are OpenStation's (A-M3-6).
#[test]
fn sc_m3_13_singularities_reported_per_move() {
    use openstation_app::api::Call;
    use singular_moves::{MOVES, SingularMoves};
    use virtual_controller::exec::MoveClosest;

    let deg = |d: f64| d.to_radians();
    let targets = |closest: &[MoveClosest]| -> Vec<(&'static str, String)> {
        closest
            .iter()
            .map(|c| (c.label, c.target.clone()))
            .collect()
    };
    let four = [
        ("MoveL", "pM313A".to_owned()),
        ("MoveL", "pM313B".to_owned()),
        ("MoveL", "pM313C".to_owned()),
        ("MoveL", "pM313D".to_owned()),
    ];
    let wrist_row = |c: &MoveClosest| {
        format!(
            "t={:.3} s  MoveL {}  wrist: axis 5 {:.2}° from 0° or 180°",
            c.wrist.1,
            c.target,
            c.wrist.0.to_degrees()
        )
    };
    let shoulder_row = |c: &MoveClosest| {
        format!(
            "t={:.3} s  MoveL {}  shoulder: wrist centre {:.1} mm from axis 1",
            c.shoulder.1, c.target, c.shoulder.0
        )
    };
    let summary = "2 of 4 linear or circular moves came near a singularity in the last run \
                   (limits: wrist 2°, shoulder 50 mm, elbow 2°)";

    // GIVEN the demo station with a program of four MoveLs (Code to
    // Station keeps plain moves to declared targets with predefined data):
    // the second near the wrist singularity, the fourth near the shoulder
    // singularity, the first and third far from all.
    let mut app = AppAutomation::new(AppState::demo());
    let robot = app.state.robot.as_ref().unwrap();
    let model = robot.model.clone();
    let base = app.state.station.world_pose(robot.base).unwrap();
    let moves = SingularMoves::new(&model);
    let text = format!(
        "MODULE M3Singular\n{}\
         \x20   PROC main()\n\
         \x20       Path_M3_13;\n\
         \x20   ENDPROC\n\
         \x20   PROC Path_M3_13()\n{MOVES}\
         \x20   ENDPROC\n\
         ENDMODULE\n",
        moves.decls(&model, &base),
    );
    let said = m3::run(&mut app, Call::new("rapid.write").with("text", &text)).unwrap();
    assert!(
        said.message
            .starts_with("the RAPID is now the station's program"),
        "{}",
        said.message
    );

    // WHEN the station is simulated.
    let out = m3::run(&mut app, Call::new("simulate")).unwrap();
    assert!(out.message.starts_with("ran main"), "{}", out.message);

    // THEN the run is clean and has one closest approach per MoveL.
    let report = app.last_sim.as_ref().unwrap().report.clone();
    assert!(report.error.is_none(), "{:?}", report.error);
    assert_eq!(targets(&report.closest), four);
    let (a, b, c, d) = (
        &report.closest[0],
        &report.closest[1],
        &report.closest[2],
        &report.closest[3],
    );
    // The far moves are far from every singularity …
    for far in [a, c] {
        assert!(far.wrist.0 > deg(5.0), "{far:?}");
        assert!(far.shoulder.0 > 200.0, "{far:?}");
        assert!(far.elbow.0 > deg(5.0), "{far:?}");
    }
    // … the second comes within 0.5° of the wrist singularity and is far
    // from the others …
    assert!(b.wrist.0 <= deg(0.5) + 1e-6, "{b:?}");
    assert!(b.shoulder.0 > 200.0 && b.elbow.0 > deg(5.0), "{b:?}");
    // … and the fourth's wrist centre passes 30 mm from axis 1 at the
    // middle of its line: the samples (10 mm apart at v500) read 30 mm to
    // sqrt(30² + 5²) = 30.41 mm.
    assert!(d.shoulder.0 >= 30.0 - 1e-6 && d.shoulder.0 <= 30.5, "{d:?}");
    assert!(d.wrist.0 > deg(5.0) && d.elbow.0 > deg(5.0), "{d:?}");

    // WHEN the moves near a singularity are asked for.
    let out = m3::run(&mut app, Call::new("motion.singularities")).unwrap();
    // THEN exactly the second (wrist) and the fourth (shoulder) are listed,
    // in time order, with their time and closest value.
    assert_eq!(out.message, summary);
    assert_eq!(out.rows, [wrist_row(b), shoulder_row(d)]);
    // AND the run log has one note for each of those two moves, none for
    // the others.
    let notes: Vec<&String> = report
        .log
        .iter()
        .filter(|l| l.starts_with("note: ") && l.contains(" singularity "))
        .collect();
    assert_eq!(notes.len(), 2, "{notes:#?}");
    assert!(
        notes[0].starts_with("note: MoveL pM313B: near the wrist singularity (axis 5 at "),
        "{}",
        notes[0]
    );
    assert!(
        notes[1]
            .starts_with("note: MoveL pM313D: near the shoulder singularity (wrist centre 30 mm"),
        "{}",
        notes[1]
    );

    // WHEN the wrist limit is 0.25°.
    let out = m3::run(
        &mut app,
        Call::parse("motion.singularities wrist=0.25").unwrap(),
    )
    .unwrap();
    // THEN the second move is listed only if it came within 0.25° (worked
    // out from the run, not assumed).
    let expected: Vec<String> = if b.wrist.0 < deg(0.25) {
        vec![wrist_row(b), shoulder_row(d)]
    } else {
        vec![shoulder_row(d)]
    };
    assert_eq!(out.rows, expected);
    assert!(
        out.message
            .ends_with("(limits: wrist 0.25°, shoulder 50 mm, elbow 2°)"),
        "{}",
        out.message
    );
    let station_rows = (b.clone(), d.clone());

    // AND the same program as a routine of the synthetic backup.
    let (dir, mut app) = m3::open_sample_backup("sc-m3-13");
    let model = m3::cell(&app).robot().clone();
    let base = m3::cell(&app).base;
    let moves = SingularMoves::new(&model);
    m3::add_to_seams(
        &mut app,
        &moves.decls(&model, &base),
        &format!("    PROC Sc_M3_13()\n{MOVES}    ENDPROC\n"),
    );
    let out = m3::run(&mut app, Call::new("simulate").with("entry", "Sc_M3_13")).unwrap();
    assert!(out.message.starts_with("ran Sc_M3_13"), "{}", out.message);
    let insights = m3::insights(&app, "Sc_M3_13");
    // The backup keeps the run's closest approaches with its insights.
    assert_eq!(
        insights.closest,
        app.last_sim.as_ref().unwrap().report.closest
    );
    assert_eq!(targets(&insights.closest), four);
    let (bb, bd) = (insights.closest[1].clone(), insights.closest[3].clone());
    // The same moves came as close as in the station (the same axes from
    // the robot's base; the station writes its program with six decimals).
    let (sb, sd) = station_rows;
    assert!((bb.wrist.0 - sb.wrist.0).abs() < deg(0.01), "{bb:?} {sb:?}");
    assert!(
        (bd.shoulder.0 - sd.shoulder.0).abs() < 0.05,
        "{bd:?} {sd:?}"
    );
    let out = m3::run(&mut app, Call::new("motion.singularities")).unwrap();
    // THEN it lists the same two moves (one window, both sources).
    assert_eq!(out.message, summary);
    assert_eq!(out.rows, [wrist_row(&bb), shoulder_row(&bd)]);
    // AND its run log has the same two notes: B's wrist, D's shoulder.
    let notes: Vec<String> = m3::log(&app)
        .into_iter()
        .filter(|l| l.starts_with("note: ") && l.contains(" singularity "))
        .collect();
    assert_eq!(notes.len(), 2, "{notes:#?}");
    assert!(
        notes[0].starts_with("note: MoveL pM313B: near the wrist singularity (axis 5 at "),
        "{}",
        notes[0]
    );
    assert!(
        notes[1]
            .starts_with("note: MoveL pM313D: near the shoulder singularity (wrist centre 30 mm"),
        "{}",
        notes[1]
    );

    // AND after an edit of the backup the run is stale: still listed,
    // and said.
    m3::run(
        &mut app,
        Call::parse("move targets=pM313A0 d=0,0,1").unwrap(),
    )
    .unwrap();
    let out = m3::run(&mut app, Call::new("motion.singularities")).unwrap();
    assert_eq!(out.rows, [wrist_row(&bb), shoulder_row(&bd)]);
    assert_eq!(
        out.message,
        format!("{summary} — the backup changed since this run; simulate again for current values")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M3-15: zoned joint moves fly by (M3-c6). A zone between two joint
/// moves is a corner the robot cuts without stopping; where the axes, not
/// the speed data, set the time of the moves, not stopping saves time. A
/// zone between a joint move and a linear move stays a stop point, and the
/// log says so once. The corner's shape is OpenStation's model (A-M3-12),
/// not ABB's; the postures and the reason for them are in docs/decisions.md,
/// package M3-c9.
#[test]
fn sc_m3_15_zoned_joint_moves_fly_by() {
    use glam::DVec3;
    use kine::fk;
    use openstation_app::api::Call;

    // Three postures (rad) of the IRB 4600-40/2.55. From each to the next
    // the flange travels more than 300 mm while the wrist axes turn far,
    // so at v1000 the axes set the time of the moves (checked below); at
    // v200 the speed data sets it.
    const P1: [f64; 6] = [0.0, 0.3, -0.2, 0.0, 0.5, 0.0];
    const P2: [f64; 6] = [0.3, 0.3, -0.2, 1.4, -0.6, -1.2];
    const P3: [f64; 6] = [0.3, 0.6, -0.5, -0.2, 0.7, 0.9];
    // The mixed-corner note of the virtual controller, as the log writes it.
    const MIXED: &str = "note: a zone between a joint move and a linear or circular move runs \
                         as a stop point (OpenStation does not blend mixed corners)";
    /// The closest a TCP trace comes to `point` (mm).
    fn closest(trace: impl Iterator<Item = DVec3>, point: DVec3) -> f64 {
        trace
            .map(|p| (p - point).length())
            .fold(f64::INFINITY, f64::min)
    }

    // GIVEN the synthetic sample backup, opened, with robtargets at the
    // three postures (the flange poses with their configurations, checked
    // with the IK, in world coordinates through the cell's base) …
    let (dir, mut app) = m3::open_sample_backup("sc-m3-15");
    let model = m3::cell(&app).robot().clone();
    let base = m3::cell(&app).base;
    let world = |q: &[f64; 6]| base.compose(fk::flange_pose(&model, q));
    let (w1, w2, w3) = (world(&P1), world(&P2), world(&P3));
    let chords = (
        (w2.translation - w1.translation).length(),
        (w3.translation - w2.translation).length(),
    );
    assert!(chords.0 >= 300.0 && chords.1 >= 300.0, "chords {chords:?}");
    let target = |name: &str, q: &[f64; 6]| {
        format!(
            "    CONST robtarget {name}:={};\n",
            m3::robtarget(&world(q), m3::checked_conf(&model, q))
        )
    };
    let decls = format!(
        "{}{}{}",
        target("pM315A", &P1),
        target("pM315B", &P2),
        target("pM315C", &P3)
    );
    // … and routines that differ only in the corner at pM315B and the
    // speed: a z50 zone, a stop point, a joint move into a linear move.
    let routine = |name: &str, speed: &str, zone: &str, last: &str| {
        format!(
            "    PROC {name}()\n\
             \x20       MoveJ pM315A,{speed},fine,tool0;\n\
             \x20       MoveJ pM315B,{speed},{zone},tool0;\n\
             \x20       {last} pM315C,{speed},fine,tool0;\n\
             \x20   ENDPROC\n"
        )
    };
    let procs = [
        routine("Sc_M3_15_Zone", "v1000", "z50", "MoveJ"),
        routine("Sc_M3_15_Fine", "v1000", "fine", "MoveJ"),
        routine("Sc_M3_15_Mixed", "v1000", "z50", "MoveL"),
        routine("Sc_M3_15_Zone200", "v200", "z50", "MoveJ"),
        routine("Sc_M3_15_Fine200", "v200", "fine", "MoveJ"),
    ]
    .concat();
    m3::add_to_seams(&mut app, &decls, &procs);

    /// What one run gives.
    struct Run {
        /// The closest the TCP came to pM315B after leaving pM315A (mm).
        off: f64,
        /// The time from leaving pM315A to standing at pM315C (s): the
        /// moves to pM315B and pM315C. A run starts where the robot
        /// stands, so the move to pM315A is left out.
        took: f64,
        /// The moves to pM315B and pM315C, each (start, end) (s).
        spans: [(f64, f64); 2],
        log: Vec<String>,
    }
    let simulate = |app: &mut AppAutomation, entry: &str| -> Run {
        let out = m3::run(app, Call::new("simulate").with("entry", entry)).unwrap();
        assert!(
            out.message.starts_with(&format!("ran {entry}")),
            "{}",
            out.message
        );
        let report = &app.last_sim.as_ref().unwrap().report;
        assert!(report.error.is_none(), "{entry}: {:?}", report.error);
        let insights = m3::insights(app, entry);
        let spans = [m3::move_span(app, "pM315B"), m3::move_span(app, "pM315C")];
        // From leaving pM315A on: where the run starts (where the last run
        // left the robot) plays no part.
        let off = closest(
            insights
                .tcp_world
                .iter()
                .filter(|s| s.0 >= spans[0].0)
                .map(|s| s.1),
            w2.translation,
        );
        Run {
            off,
            took: spans[1].1 - spans[0].0,
            spans,
            log: m3::log(app),
        }
    };
    let mixed_notes = |run: &Run| run.log.iter().filter(|l| *l == MIXED).count();

    // WHEN each routine is simulated.
    let zone = simulate(&mut app, "Sc_M3_15_Zone");
    let fine = simulate(&mut app, "Sc_M3_15_Fine");
    let mixed = simulate(&mut app, "Sc_M3_15_Mixed");
    let zone200 = simulate(&mut app, "Sc_M3_15_Zone200");
    let fine200 = simulate(&mut app, "Sc_M3_15_Fine200");

    // THEN every run ended without an error (checked in `simulate`).
    // With the zone the robot never reaches pM315B: it cuts the corner
    // inside the 50 mm zone, more than 0.2 × 50 mm off the point, and the
    // log calls the move a fly-by point. (The trace is sampled every 20 ms,
    // so its closest sample can lie a few millimetres farther off than the
    // path itself; it read 15.7 mm when this scenario was written.)
    assert!(
        zone.off > 10.0 && zone.off < 50.0,
        "zone: closest {:.3} mm",
        zone.off
    );
    assert!(
        m3::move_line(&zone.log, "MoveJ", "pM315B").ends_with(", fly-by"),
        "{:#?}",
        zone.log
    );
    // With a stop point the robot stands at pM315B, and no fly-by is said.
    assert!(fine.off < 0.5, "fine: closest {:.4} mm", fine.off);
    assert!(
        !m3::move_line(&fine.log, "MoveJ", "pM315B").contains("fly-by"),
        "{:#?}",
        fine.log
    );
    // The axes set the time here: between stops each move takes longer
    // than its straight line at 1000 mm/s …
    for (k, chord) in [chords.0, chords.1].into_iter().enumerate() {
        let (t0, t1) = fine.spans[k];
        assert!(
            t1 - t0 > chord / 1000.0 + 0.01,
            "move {} took {:.4} s, its line at 1000 mm/s {:.4} s",
            k + 2,
            t1 - t0,
            chord / 1000.0
        );
    }
    // … so flying by is faster: from pM315A to pM315C the zoned run is
    // shorter than the run with the stop point.
    assert!(
        zone.took < fine.took - 0.01,
        "pM315A to pM315C: {:.4} s flying by, {:.4} s stopping",
        zone.took,
        fine.took
    );
    // At v200 the speed data sets the time: the zone still rounds the
    // corner, and the time from pM315A to pM315C stays the same (both are
    // the straight lines over 200 mm/s, A20).
    assert!(
        zone200.off > 10.0 && zone200.off < 50.0,
        "zone at v200: closest {:.3} mm",
        zone200.off
    );
    assert!(
        (zone200.took - fine200.took).abs() < 1e-6,
        "at v200: {:.6} s flying by, {:.6} s stopping",
        zone200.took,
        fine200.took
    );
    assert!(
        (fine200.took - (chords.0 + chords.1) / 200.0).abs() < 1e-6,
        "at v200: {:.6} s, the lines {:.6} s",
        fine200.took,
        (chords.0 + chords.1) / 200.0
    );
    // A zone between the joint move and a linear move runs as a stop
    // point: the robot stands at pM315B, and the log says why, once.
    assert_eq!(mixed_notes(&mixed), 1, "{:#?}", mixed.log);
    assert!(mixed.off < 0.5, "mixed: closest {:.4} mm", mixed.off);
    assert!(
        !m3::move_line(&mixed.log, "MoveJ", "pM315B").contains("fly-by"),
        "{:#?}",
        mixed.log
    );
    // No run of joint moves alone carries that note.
    for (name, run) in [
        ("zone", &zone),
        ("fine", &fine),
        ("zone at v200", &zone200),
        ("fine at v200", &fine200),
    ] {
        assert_eq!(mixed_notes(run), 0, "{name}: {:#?}", run.log);
    }
    let _ = std::fs::remove_dir_all(&dir);

    // AND the same in the demo station (one window for every source):
    // Code to Station keeps plain MoveJ to declared targets with predefined
    // speed and zone data, so the station runs the same corner.
    let station_run = |zone: &str| -> (f64, f64, Vec<String>) {
        let mut app = AppAutomation::new(AppState::demo());
        let robot = app.state.robot.as_ref().unwrap();
        let model = robot.model.clone();
        let base = app.state.station.world_pose(robot.base).unwrap();
        let world = |q: &[f64; 6]| base.compose(fk::flange_pose(&model, q));
        let target = |name: &str, q: &[f64; 6]| {
            format!(
                "    CONST robtarget {name}:={};\n",
                m3::robtarget(&world(q), m3::checked_conf(&model, q))
            )
        };
        let text = format!(
            "MODULE M3FlyBy\n{}{}{}\
             \x20   PROC main()\n\
             \x20       Path_M3_15;\n\
             \x20   ENDPROC\n\
             \x20   PROC Path_M3_15()\n\
             \x20       MoveJ P1,v1000,fine,tool0;\n\
             \x20       MoveJ P2,v1000,{zone},tool0;\n\
             \x20       MoveJ P3,v1000,fine,tool0;\n\
             \x20   ENDPROC\n\
             ENDMODULE\n",
            target("P1", &P1),
            target("P2", &P2),
            target("P3", &P3),
        );
        let said = m3::run(&mut app, Call::new("rapid.write").with("text", &text)).unwrap();
        assert!(
            said.message
                .starts_with("the RAPID is now the station's program"),
            "{}",
            said.message
        );
        let out = m3::run(&mut app, Call::new("simulate")).unwrap();
        assert!(out.message.starts_with("ran main"), "{}", out.message);
        let report = &app.last_sim.as_ref().unwrap().report;
        assert!(report.error.is_none(), "{zone}: {:?}", report.error);
        assert_eq!(report.marks.len(), 3, "{:#?}", report.marks);
        let p2 = world(&P2).translation;
        let off = closest(
            report
                .trajectory
                .iter()
                .filter(|s| s.t >= report.marks[1].t_start)
                .map(|s| world(&s.joints).translation),
            p2,
        );
        let took = report.marks[2].t_end - report.marks[1].t_start;
        (off, took, report.log.clone())
    };
    let (s_zone_off, s_zone_took, s_zone_log) = station_run("z50");
    let (s_fine_off, s_fine_took, s_fine_log) = station_run("fine");
    assert!(
        s_zone_off > 10.0 && s_zone_off < 50.0,
        "station zone: closest {s_zone_off:.3} mm"
    );
    assert!(
        m3::move_line(&s_zone_log, "MoveJ", "P2").ends_with(", fly-by"),
        "{s_zone_log:#?}"
    );
    assert!(s_fine_off < 0.5, "station fine: closest {s_fine_off:.4} mm");
    assert!(
        !m3::move_line(&s_fine_log, "MoveJ", "P2").contains("fly-by"),
        "{s_fine_log:#?}"
    );
    assert!(
        s_zone_took < s_fine_took - 0.01,
        "station P1 to P3: {s_zone_took:.4} s flying by, {s_fine_took:.4} s stopping"
    );
    // The station writes its program with six decimals, the backup's
    // routine was written with nine: the same corner, within a millimetre
    // and a millisecond.
    assert!(
        (s_zone_off - zone.off).abs() < 1.0,
        "closest {s_zone_off:.3} mm in the station, {:.3} mm in the backup",
        zone.off
    );
    assert!(
        (s_zone_took - zone.took).abs() < 1e-3 && (s_fine_took - fine.took).abs() < 1e-3,
        "station {s_zone_took:.4} s / {s_fine_took:.4} s, backup {:.4} s / {:.4} s",
        zone.took,
        fine.took
    );
}

// ---------------------------------------------------------------------------
// SC-M7-22: the robot base comes from the backup's MOC.cfg.

/// A synthetic MOC.cfg in the layout of ABB's `moc.cfg` example (type
/// line, indented `-attr value` pairs, `\` continuations, CRLF as backups
/// write it): one `ROBOT` with `attrs` after its name. The robot name,
/// robot type and every number are invented.
fn moc_cfg(attrs: &str) -> String {
    let mut text = String::from(
        "MOC:CFG_1.0:6:0::\r\n#\r\nROBOT:\r\n\r\n      -name \"ROB_1\" -use_robot_type \"ROB1_X\"",
    );
    if !attrs.is_empty() {
        text.push_str("\\\r\n      ");
        text.push_str(attrs);
    }
    text.push_str("\r\n");
    text
}

/// The angle of the rotation between two `[w, x, y, z]` quaternions (rad),
/// through atan2 of the relative rotation: exact near zero on every
/// platform.
fn turn_between(a: [f64; 4], b: [f64; 4]) -> f64 {
    let qa = glam::DQuat::from_xyzw(a[1], a[2], a[3], a[0]);
    let qb = glam::DQuat::from_xyzw(b[1], b[2], b[3], b[0]);
    let r = qa.inverse() * qb;
    2.0 * r.xyz().length().atan2(r.w.abs())
}

fn entity_pose(app: &dyn AutomationHook, name: &str) -> automation_api::Pose {
    let ProbeValue::Pose(pose) = app
        .probe(&Probe::EntityPose(EntityId(name.to_owned())))
        .unwrap()
    else {
        panic!("EntityPose answered with the wrong variant");
    };
    pose
}

/// SC-M7-22: an opened backup places its robot where its MOC.cfg puts the
/// base frame; a program whose work objects and wobj0 targets moved with
/// the base runs exactly as before; a MOC.cfg that sets no base, or one
/// whose values cannot be used, leaves the robot at the world origin and
/// says so.
#[test]
fn sc_m7_22_robot_base_from_moc_cfg() {
    use openstation_app::imported::write_sample_backup;
    let dir = scratch("sc-m7-22");
    let make = |name: &str, moc: Option<String>, twin: bool| -> PathBuf {
        let backup = dir.join(name);
        write_sample_backup(&backup).unwrap();
        if let Some(moc) = moc {
            std::fs::write(backup.join("SYSPAR/MOC.cfg"), moc).unwrap();
        }
        // The work object's user frame and pHome (programmed without a
        // work object) moved by the same base: (x, y, z) turned 90 degrees
        // about Z, plus (1500, -250, 100).
        let rewrites: &[(&str, &str, &str)] = if twin {
            &[
                (
                    "RAPID/TASK1/PROGMOD/MainModule.mod",
                    "[[1300,-250,500],[1,0,0,0]]",
                    "[[1750,1050,600],[0.7071067811865476,0,0,0.7071067811865476]]",
                ),
                (
                    "RAPID/TASK1/SYSMOD/Service.sys",
                    "[[1100,0,1300],[0,0,1,0]",
                    "[[1500,850,1400],[0,-0.7071067811865476,0.7071067811865476,0]",
                ),
            ]
        } else {
            &[]
        };
        for (file, from, to) in rewrites {
            let path = backup.join(file);
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(text.contains(from), "{file} must hold {from}");
            std::fs::write(&path, text.replacen(from, to, 1)).unwrap();
        }
        backup
    };
    let moved = "-base_frame_pos_x 1.5 -base_frame_pos_y -0.25 -base_frame_pos_z 0.1\\\r\n      \
                 -base_frame_orient_u0 0.7071068 -base_frame_orient_u3 0.7071068";

    // GIVEN the synthetic sample backup and its twin, whose MOC.cfg moves
    // the base and whose work object and wobj0 target moved with it.
    let plain_dir = make("plain", None, false);
    let twin_dir = make("twin", Some(moc_cfg(moved)), true);

    // WHEN each is opened through the hook, built and simulated.
    let mut plain = AppAutomation::default();
    plain.load_station(&plain_dir).unwrap();
    let mut twin = AppAutomation::default();
    twin.load_station(&twin_dir).unwrap();

    // THEN the robot entity stands at the base pose.
    let base = entity_pose(&twin, "IRB4600");
    for (got, want) in base.translation_mm.iter().zip([1500.0, -250.0, 100.0]) {
        assert!((got - want).abs() < 1e-9, "{base:?}");
    }
    let half = std::f64::consts::FRAC_1_SQRT_2;
    assert!(
        turn_between(base.rotation_wxyz, [half, 0.0, 0.0, half]) < 1e-9,
        "{base:?}"
    );
    let origin = entity_pose(&plain, "IRB4600");
    assert_eq!(origin.translation_mm, [0.0; 3]);
    assert!(turn_between(origin.rotation_wxyz, [1.0, 0.0, 0.0, 0.0]) < 1e-12);
    // The engine's overview reads the same base.
    let overview = engine(&mut twin, "overview").unwrap();
    assert!(
        overview
            .rows
            .iter()
            .any(|r| r.contains("base at (1500.0, -250.0, 100.0)")),
        "{:?}",
        overview.rows
    );

    // AND both build and produce identical logs and final joints.
    assert!(plain.build_program().unwrap().success);
    assert!(twin.build_program().unwrap().success);
    let a = simulate_main(&mut plain);
    let b = simulate_main(&mut twin);
    assert!(a.cycle_time_s > 0.0);
    assert_eq!(a.log, b.log);
    let tolerance_deg = 1e-9_f64.to_degrees();
    for (x, y) in a.final_joints[0].1.0.iter().zip(&b.final_joints[0].1.0) {
        assert!(
            (x - y).abs() < tolerance_deg,
            "{:?} vs {:?}",
            a.final_joints,
            b.final_joints
        );
    }

    // AND the cell notes name MOC.cfg.
    let notes = &twin.state.cell.as_ref().unwrap().notes;
    let base_note = notes
        .iter()
        .find(|n| n.contains("placed from MOC.cfg"))
        .unwrap_or_else(|| panic!("{notes:?}"));
    assert!(
        base_note.contains("(robot ROB_1): X 1500.0 Y -250.0 Z 100.0 mm, turned 90.00 degrees"),
        "{base_note}"
    );

    // GIVEN a MOC.cfg whose robot sets no base-frame attribute: the robot
    // stays at the world origin and the note says it is the default.
    let default_dir = make("default", Some(moc_cfg("")), false);
    let mut app = AppAutomation::default();
    app.load_station(&default_dir).unwrap();
    let pose = entity_pose(&app, "IRB4600");
    assert_eq!(pose.translation_mm, [0.0; 3]);
    assert!(turn_between(pose.rotation_wxyz, [1.0, 0.0, 0.0, 0.0]) < 1e-12);
    let notes = &app.state.cell.as_ref().unwrap().notes;
    assert!(
        notes
            .iter()
            .any(|n| n.contains("MOC.cfg sets no base frame for robot ROB_1")
                && n.contains("the default")),
        "{notes:?}"
    );
    assert_eq!(simulate_main(&mut app).log, a.log);

    // GIVEN a non-unit quaternion: the world origin and a note naming the
    // attribute.
    let bad_dir = make(
        "bad",
        Some(moc_cfg("-base_frame_orient_u0 1 -base_frame_orient_u3 1")),
        false,
    );
    let mut app = AppAutomation::default();
    app.load_station(&bad_dir).unwrap();
    let pose = entity_pose(&app, "IRB4600");
    assert_eq!(pose.translation_mm, [0.0; 3]);
    let notes = &app.state.cell.as_ref().unwrap().notes;
    assert!(
        notes
            .iter()
            .any(|n| n.contains("cannot be used") && n.contains("base_frame_orient_u0")),
        "{notes:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Joint values in degrees, as the facade reports them.
fn degrees(joints: &[f64; 6]) -> Vec<f64> {
    joints.iter().map(|j| j.to_degrees()).collect()
}

fn assert_shown(app: &dyn AutomationHook, want_deg: &[f64], what: &str) {
    let shown = joints_deg(app, "IRB4600");
    assert_eq!(shown.len(), 6, "{what}");
    for (i, (s, w)) in shown.iter().zip(want_deg).enumerate() {
        assert!(
            (s - w).abs() < 1e-9,
            "{what}: axis {} shows {s}, want {w}",
            i + 1
        );
    }
}

/// SC-M2-18: playback places the robot along the last run, for a station's
/// run and for an opened backup's alike (one window for every source). The
/// window advancing a played run frame by frame is
/// `tests/ui_headless.rs::playback_play_advances_in_the_window`.
#[test]
fn sc_m2_18_playback_puts_the_robot_where_the_run_was() {
    use openstation_app::hook::PLAYBACK_NO_RUN;
    use openstation_app::imported::write_sample_backup;
    use openstation_app::program::joints_at;

    let dir = scratch("sc-m2-18");
    let backup = dir.join("Cell");
    write_sample_backup(&backup).unwrap();
    for source in ["station", "backup"] {
        // GIVEN the demo station or the synthetic backup, not run yet:
        // every playback command is refused, naming simulate.
        let mut app = if source == "backup" {
            let mut app = AppAutomation::default();
            app.load_station(&backup).unwrap();
            app
        } else {
            AppAutomation::new(AppState::demo())
        };
        for line in [
            "playback.seek at=0",
            "playback.play",
            "playback.pause",
            "playback.rewind",
        ] {
            assert_eq!(engine(&mut app, line).unwrap_err(), PLAYBACK_NO_RUN);
        }

        // GIVEN it simulated once through the hook.
        let report = simulate_main(&mut app);
        let (robot, final_joints) = &report.final_joints[0];
        assert_eq!(robot.0, "IRB4600", "{source}");
        let trajectory = app.last_sim.as_ref().unwrap().report.trajectory.clone();
        let cycle = report.cycle_time_s;
        assert!(trajectory.len() > 2 && cycle > 0.0, "{source}");
        let first = degrees(&trajectory[0].joints);
        assert!(
            first
                .iter()
                .zip(&final_joints.0)
                .any(|(a, b)| (a - b).abs() > 0.1),
            "{source}: the run must move the robot"
        );

        // WHEN playback.seek at=0: the trajectory's first sample.
        engine(&mut app, "playback.seek at=0").unwrap();
        assert_shown(&app, &first, &format!("{source} at=0"));
        // at=1: the report's final joints.
        engine(&mut app, "playback.seek at=1").unwrap();
        assert_shown(&app, &final_joints.0, &format!("{source} at=1"));
        // t = half the cycle: the run's joints then, between samples.
        let half = cycle / 2.0;
        engine(&mut app, &format!("playback.seek t={half}")).unwrap();
        let want = degrees(&joints_at(&trajectory, half).unwrap());
        assert_shown(&app, &want, &format!("{source} t=half"));
        assert!(!app.playback.playing);
        // t=-5: clamped to the first sample.
        engine(&mut app, "playback.seek t=-5").unwrap();
        assert_shown(&app, &first, &format!("{source} t=-5"));

        // playback.seek t=half then rewind: the first sample, paused.
        engine(&mut app, &format!("playback.seek t={half}")).unwrap();
        app.playback.playing = true;
        engine(&mut app, "playback.rewind").unwrap();
        assert_shown(&app, &first, &format!("{source} rewind"));
        assert!(!app.playback.playing);
        assert_eq!(app.playback.t, 0.0);

        // Headless play is refused and names playback.seek; nothing moves.
        let e = engine(&mut app, "playback.play").unwrap_err();
        assert!(e.contains("playback.seek"), "{source}: {e}");
        assert!(!app.playback.playing);
        assert_shown(&app, &first, &format!("{source} after headless play"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M2-17 (e2e/scenarios/SC-M2-17-tree-actions-and-teach.md): the Paths
/// & targets tree's right-click actions and Teach, in the window without a
/// window (`ui::testkit::Headless`), on the demo station and on the
/// synthetic sample backup. Each menu entry is what the tree's menu maps it
/// to (`objmenu::path_entry_act`), run as the window runs a menu's choice:
/// through the engine, a backup's edit in the background.
#[test]
fn sc_m2_17_tree_menu_actions_and_teach_through_the_engine() {
    use openstation_app::program::{MoveKind, ProgramRow};
    use openstation_app::ui::Startup;
    use openstation_app::ui::testkit::{Headless, PathEntry as E};
    use program_ir::ir::MotionKind;

    fn undo_len(h: &Headless) -> usize {
        h.app.automation.state.journal.undo_len()
    }
    fn rows(h: &Headless, path: &str) -> Vec<ProgramRow> {
        let p = &h.app.automation.state.program;
        p.paths[p.path_index(path).unwrap()].rows.clone()
    }
    fn order(h: &Headless) -> Vec<String> {
        let p = &h.app.automation.state.program;
        p.paths.iter().map(|x| x.name.clone()).collect()
    }
    fn text(c: Option<openstation_app::api::Call>) -> String {
        c.map(|c| c.to_text()).unwrap_or_default()
    }

    // GIVEN the demo station (Path_10 with three moves) and a second path.
    let mut h = Headless::new(Startup::default());
    h.frames(2);
    h.run("path.new name=Path_20").unwrap();

    // WHEN each path-menu entry runs: THEN it changes what it says, as one
    // undo step.
    let n = undo_len(&h);
    let c = h
        .choose_path_entry(&["Path_10"], E::SpeedAll("v200".into()))
        .unwrap();
    assert_eq!(text(c), "moves.set moves=Path_10:* speed=v200");
    assert!(rows(&h, "Path_10").iter().all(|r| r.speed == "v200"));
    assert_eq!(undo_len(&h), n + 1);
    let c = h
        .choose_path_entry(&["Path_10"], E::ZoneAll("fine".into()))
        .unwrap();
    assert_eq!(text(c), "moves.set moves=Path_10:* zone=fine");
    assert!(rows(&h, "Path_10").iter().all(|r| r.zone == "fine"));
    assert_eq!(undo_len(&h), n + 2);
    h.choose_path_entry(&["Path_10"], E::KindAll("l")).unwrap();
    assert!(
        rows(&h, "Path_10")
            .iter()
            .all(|r| r.kind == MoveKind::Linear)
    );
    assert_eq!(undo_len(&h), n + 3);
    let before: Vec<_> = rows(&h, "Path_10").iter().map(|r| r.target).collect();
    let c = h.choose_path_entry(&["Path_10"], E::Reverse).unwrap();
    assert_eq!(text(c), "path.reverse paths=Path_10");
    let after: Vec<_> = rows(&h, "Path_10").iter().map(|r| r.target).collect();
    assert_eq!(after, before.iter().rev().copied().collect::<Vec<_>>());
    assert_eq!(undo_len(&h), n + 4);
    // Earlier / later in main.
    let c = h.choose_path_entry(&["Path_20"], E::Earlier).unwrap();
    assert_eq!(text(c), "path.order paths=Path_20 up=true");
    assert_eq!(order(&h), ["Path_20", "Path_10"]);
    h.choose_path_entry(&["Path_20"], E::Later).unwrap();
    assert_eq!(order(&h), ["Path_10", "Path_20"]);
    assert_eq!(undo_len(&h), n + 6);
    // Already last: nothing moves, nothing is recorded, the status says so.
    h.choose_path_entry(&["Path_20"], E::Later).unwrap();
    assert_eq!(undo_len(&h), n + 6);
    assert!(h.status().contains("nothing moved"), "{}", h.status());

    // Teach: the robot jogged, then path.teach as the Command line, the
    // menus and the keys run it.
    h.run("robot.joints deg=10,-20,30,0,40,0").unwrap();
    let tcp = {
        let s = &h.app.automation.state;
        s.robot.as_ref().unwrap().tcp_world(&s.station).unwrap()
    };
    let out = h
        .run("path.teach path=Path_10 kind=j wobj=wobj_plate")
        .unwrap();
    let taught = out.rows[0].clone();
    assert_eq!(undo_len(&h), n + 7);
    let last = rows(&h, "Path_10").last().unwrap().clone();
    let s = &h.app.automation.state;
    let id = s.target_by_name(&taught).unwrap();
    assert_eq!(last.target, id);
    assert_eq!(last.kind, MoveKind::Joint);
    assert_eq!((last.speed.as_str(), last.zone.as_str()), ("v1000", "z50"));
    // Through the hook: the target's world pose is the TCP (1e-9 mm), and
    // it is expressed in the teaching work object.
    let hook: &dyn AutomationHook = &h.app.automation;
    let pose = entity_pose(hook, &taught);
    let got = glam::DVec3::from_array(pose.translation_mm);
    assert!(
        (got - tcp.translation).length() < 1e-9,
        "{got} vs {}",
        tcp.translation
    );
    // ... and its orientation the TCP's (within 1e-9 rad).
    let q = tcp.rotation;
    let turn = turn_between(pose.rotation_wxyz, [q.w, q.x, q.y, q.z]);
    assert!(turn < 1e-9, "turned {turn} rad from the TCP");
    let s = &h.app.automation.state;
    let wobj = s.object_by_name("wobj_plate").unwrap();
    let target = s.station.targets().iter().find(|t| t.id == id).unwrap();
    assert_eq!(target.frame, Some(wobj));
    let local = s.station.world_pose(wobj).unwrap().inverse().compose(tcp);
    assert!((target.pose.translation - local.translation).length() < 1e-9);
    let q = local.rotation;
    let r = target.pose.rotation;
    let turn = turn_between([r.w, r.x, r.y, r.z], [q.w, q.x, q.y, q.z]);
    assert!(turn < 1e-9, "turned {turn} rad in wobj_plate");
    // The key's id typed in the Command line builds the same command for
    // the selected path (the last one a menu was opened on: Path_20).
    h.type_line("path.teach_l");
    let typed = h.console_commands();
    assert!(
        typed
            .iter()
            .any(|c| c.starts_with("path.teach path=Path_20 kind=l")),
        "{typed:?}"
    );
    let r20 = rows(&h, "Path_20");
    assert_eq!(r20.len(), 1);
    assert_eq!(r20[0].kind, MoveKind::Linear);
    assert_eq!(undo_len(&h), n + 8);

    // Several paths at once: one command, one undo step; an entry for one
    // path is refused for a list, and so is path.teach.
    let c = h
        .choose_path_entry(&["Path_10", "Path_20"], E::SpeedAll("v300".into()))
        .unwrap();
    assert_eq!(text(c), "moves.set moves=Path_10:*,Path_20:* speed=v300");
    assert!(
        rows(&h, "Path_10")
            .iter()
            .chain(&rows(&h, "Path_20"))
            .all(|r| r.speed == "v300")
    );
    assert_eq!(undo_len(&h), n + 9);
    for one in [E::Simulate, E::Repeat, E::Optimize] {
        assert!(
            h.choose_path_entry(&["Path_10", "Path_20"], one.clone())
                .is_err(),
            "{one:?}"
        );
    }
    let err = h.run("path.teach path=Path_10,Path_20").unwrap_err();
    assert!(err.message.contains("name one"), "{}", err.message);
    assert_eq!(undo_len(&h), n + 9);

    // Rename: the menu opens the Rename window, its answer is `rename`.
    assert_eq!(h.choose_path_entry(&["Path_20"], E::Rename), Ok(None));
    let c = h.answer_rename("Contour").unwrap();
    assert_eq!(c.to_text(), "rename name=Path_20 template=Contour");
    assert_eq!(order(&h), ["Path_10", "Contour"]);
    assert_eq!(undo_len(&h), n + 10);

    // Delete: the question's answer deletes the path and its own target.
    let own = h
        .app
        .automation
        .state
        .station
        .targets()
        .iter()
        .find(|t| t.id == r20[0].target)
        .unwrap()
        .name
        .clone();
    assert_eq!(h.choose_path_entry(&["Contour"], E::Delete), Ok(None));
    let calls = h.answer_delete().unwrap();
    assert_eq!(
        calls[0].to_text(),
        "path.delete paths=Contour calls=true targets=true"
    );
    assert_eq!(order(&h), ["Path_10"]);
    assert!(h.app.automation.state.target_by_name(&own).is_none());
    assert_eq!(undo_len(&h), n + 11);
    // One undo brings the path back with its move and target.
    h.run("undo").unwrap();
    assert_eq!(order(&h), ["Path_10", "Contour"]);
    assert!(h.app.automation.state.target_by_name(&own).is_some());

    // A work object named like a frame word (`World`) as the work frame:
    // the Teach key teaches in that work object, not in the world.
    h.run("frame.work frame=wobj_plate").unwrap();
    h.run("rename name=wobj_plate template=World").unwrap();
    let world_wobj = h.app.automation.state.object_by_name("World").unwrap();
    assert_eq!(h.app.automation.state.work_object(), Some(world_wobj));
    h.choose_path_entry(&["Path_10"], E::SpeedAll("v300".into()))
        .unwrap();
    let n = undo_len(&h);
    h.type_line("path.teach_l");
    assert_eq!(undo_len(&h), n + 1, "{:?}", h.console_commands());
    let last = rows(&h, "Path_10").last().unwrap().clone();
    let s = &h.app.automation.state;
    let target = s.station.targets().iter().find(|t| t.id == last.target);
    assert_eq!(target.unwrap().frame, Some(world_wobj));
    let world = s.station.target_world_pose(last.target).unwrap();
    assert!((world.translation - tcp.translation).length() < 1e-9);
    // The Command line names it the same way: an object's own name comes
    // before the frame words.
    let out = h.run("path.teach path=Path_10 wobj=World").unwrap();
    let s = &h.app.automation.state;
    let id = s.target_by_name(&out.rows[0]).unwrap();
    let target = s.station.targets().iter().find(|t| t.id == id);
    assert_eq!(target.unwrap().frame, Some(world_wobj));

    // GIVEN the synthetic sample backup opened in the same window.
    let dir = scratch("sc-m2-17");
    let backup = dir.join("Cell");
    openstation_app::imported::write_sample_backup(&backup).unwrap();
    h.run(&format!("open path=\"{}\"", backup.display()))
        .unwrap();
    h.settle();
    assert!(h.app.automation.state.cell.is_some());
    let edits = |h: &Headless| h.app.automation.state.cell.as_ref().unwrap().edits().len();
    let moves_of = |h: &Headless, routine: &str| {
        let cell = h.app.automation.state.cell.as_ref().unwrap();
        let r = cell.build.routine_by_name(routine).unwrap();
        cell.build.moves[cell.build.routines[r].moves.clone()].to_vec()
    };

    // WHEN the same entries run on a routine: THEN one edit (one undo
    // step) each, the change in its RAPID.
    let (n, e) = (undo_len(&h), edits(&h));
    let c = h
        .choose_path_entry(&["Seam_1"], E::SpeedAll("v200".into()))
        .unwrap();
    assert_eq!(text(c), "moves.set moves=Seam_1:* speed=v200");
    assert!(moves_of(&h, "Seam_1").iter().all(|m| m.speed == "v200"));
    h.choose_path_entry(&["Seam_1"], E::ZoneAll("fine".into()))
        .unwrap();
    assert!(moves_of(&h, "Seam_1").iter().all(|m| m.zone == "fine"));
    // MoveL for all: the MoveJ becomes a MoveL; the MoveC stays a MoveC
    // (it would become two moves).
    h.choose_path_entry(&["Seam_1"], E::KindAll("l")).unwrap();
    let kinds: Vec<MotionKind> = moves_of(&h, "Seam_1").iter().map(|m| m.kind).collect();
    assert!(
        kinds
            .iter()
            .all(|k| matches!(k, MotionKind::Linear | MotionKind::Circular)),
        "{kinds:?}"
    );
    assert_eq!(
        kinds.iter().filter(|k| **k == MotionKind::Circular).count(),
        1
    );
    let labels = |h: &Headless| -> Vec<String> {
        moves_of(h, "Seam_1")
            .iter()
            .map(|m| m.target_label.clone())
            .collect()
    };
    let before = labels(&h);
    h.choose_path_entry(&["Seam_1"], E::Reverse).unwrap();
    let after = labels(&h);
    assert_eq!(after.first(), before.last(), "{after:?}");
    assert_eq!(after.last(), before.first(), "{after:?}");
    assert_eq!((undo_len(&h), edits(&h)), (n + 4, e + 4));
    // The order in main is a station's: not offered for a routine.
    assert!(h.choose_path_entry(&["Seam_1"], E::Earlier).is_err());
    // Two routines at once: one command, one edit.
    h.choose_path_entry(&["Seam_1", "GoHome"], E::SpeedAll("v100".into()))
        .unwrap();
    assert!(
        moves_of(&h, "Seam_1")
            .iter()
            .chain(&moves_of(&h, "GoHome"))
            .all(|m| m.speed == "v100")
    );
    assert_eq!((undo_len(&h), edits(&h)), (n + 5, e + 5));
    // Rename through its window.
    assert_eq!(h.choose_path_entry(&["Seam_1"], E::Rename), Ok(None));
    h.answer_rename("Seam_Front").unwrap();
    let cell = h.app.automation.state.cell.as_ref().unwrap();
    assert!(cell.build.routine_by_name("Seam_Front").is_some());
    assert!(cell.build.routine_by_name("Seam_1").is_none());
    assert_eq!((undo_len(&h), edits(&h)), (n + 6, e + 6));

    // Teach on the routine: one move to a robtarget where the TCP is, one
    // edit and one build.
    h.run("robot.joints deg=0,10,10,0,60,0").unwrap();
    let count = moves_of(&h, "Seam_Front").len();
    let revision = h.app.automation.state.cell.as_ref().unwrap().revision();
    let out = h.run("path.teach path=Seam_Front kind=j").unwrap();
    let cell = h.app.automation.state.cell.as_ref().unwrap();
    assert_eq!(cell.revision(), revision + 1, "one build");
    assert_eq!((undo_len(&h), edits(&h)), (n + 7, e + 7));
    let moves = moves_of(&h, "Seam_Front");
    assert_eq!(moves.len(), count + 1);
    let mv = moves.last().unwrap();
    assert_eq!(mv.target_label, out.rows[0]);
    assert_eq!(mv.kind, MotionKind::Joint);
    let s = &h.app.automation.state;
    let cell = s.cell.as_ref().unwrap();
    let tool = cell
        .build
        .tools
        .iter()
        .find(|t| t.name.eq_ignore_ascii_case(&mv.tool))
        .unwrap();
    let tcp = s
        .robot
        .as_ref()
        .unwrap()
        .flange_world(&s.station)
        .unwrap()
        .compose(tool.tframe);
    let t = cell.build.target_by_name(&out.rows[0]).unwrap();
    let world = cell.build.targets[t].world.unwrap();
    // Written with 5 decimals (mm): within 1e-4 mm.
    assert!((world.translation - tcp.translation).length() < 1e-4);
    // The key's id (Teach MoveL) on the routine the menus last opened on,
    // through the engine in the background.
    h.type_line("path.teach_l");
    assert!(
        h.console_commands()
            .iter()
            .any(|c| c.starts_with("path.teach path=Seam_Front kind=l")),
        "{:?}",
        h.console_commands()
    );
    assert_eq!(moves_of(&h, "Seam_Front").len(), count + 2);
    assert_eq!((undo_len(&h), edits(&h)), (n + 8, e + 8));

    // Delete a new routine through the question.
    let made = h.run("path.new module=Seams").unwrap();
    let name = made.message.trim_start_matches("new routine ").to_owned();
    assert_eq!(h.choose_path_entry(&[&name], E::Delete), Ok(None));
    h.answer_delete().unwrap();
    let cell = h.app.automation.state.cell.as_ref().unwrap();
    assert!(cell.build.routine_by_name(&name).is_none(), "{name}");
    assert_eq!((undo_len(&h), edits(&h)), (n + 10, e + 10));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The committed synthetic STEP assembly (`e2e/samples/spline-assembly.step`,
/// written by `station_model::step::sample::spline_assembly_step`).
fn sample_spline_assembly() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../e2e/samples/spline-assembly.step")
}

/// The parts of the assembly sample as the file places them, written out
/// here (not taken from the reader): name, translation (mm), turned +90°
/// about Z.
const ASSEMBLY_PARTS: [(&str, [f64; 3], bool); 5] = [
    ("SplinePlate", [1000.0, 0.0, 0.0], false),
    ("SplinePlate 2", [1000.0, 500.0, 0.0], true),
    ("Pillow", [0.0, 1000.0, 0.0], false),
    ("Pillow 2", [300.0, 1000.0, 0.0], true),
    ("InchBlock", [-400.0, 0.0, 0.0], false),
];

/// +90° about Z as the integer matrix a quarter turn is: x to y, y to -x.
fn quarter_turn(v: glam::DVec3) -> glam::DVec3 {
    glam::DVec3::new(-v.y, v.x, v.z)
}

/// Every triangle edge, matched by position, is shared by exactly two
/// triangles: the mesh is closed, with no cracks between faces.
fn assert_watertight(mesh: &station_model::mesh::Mesh, what: &str) {
    let key = |p: glam::Vec3| p.to_array().map(f32::to_bits);
    let mut count: std::collections::HashMap<[[u32; 3]; 2], usize> =
        std::collections::HashMap::new();
    let p = mesh.positions();
    for t in mesh.triangles() {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let (ka, kb) = (key(p[a as usize]), key(p[b as usize]));
            if ka != kb {
                *count
                    .entry(if ka < kb { [ka, kb] } else { [kb, ka] })
                    .or_default() += 1;
            }
        }
    }
    let open = count.values().filter(|&&n| n != 2).count();
    assert_eq!(open, 0, "{what}: {open} edges not shared by two triangles");
}

#[test]
#[allow(clippy::too_many_lines)]
fn sc_m2_22_step_assembly_lands_as_placed_parts_with_spline_faces() {
    use glam::{DQuat, DVec3};

    let mut app = AppAutomation::new(AppState::demo());
    let objects_before = app.state.station.objects().len();
    let undo_before = app.state.journal.undo_len();

    // WHEN the assembly is imported as drag and drop imports a file.
    let part = app.state.import_path(&sample_spline_assembly()).unwrap();

    // THEN five parts, named after their products, no skipped face, no note.
    assert!(part.notes.is_empty(), "{:?}", part.notes);
    assert_eq!(part.ids.len(), 5);
    assert_eq!(part.shapes, 3);
    assert_eq!(part.circles, 16);
    assert_eq!(app.state.station.objects().len(), objects_before + 5);
    let station = &app.state.station;
    let quarter = DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2);
    for (&id, (name, at, turned)) in part.ids.iter().zip(ASSEMBLY_PARTS) {
        let o = station.object(id).unwrap();
        assert_eq!(o.name, name);
        assert_eq!(o.kind, station_model::scene::ObjectKind::Part);
        assert_eq!(o.parent, None, "{name}: a top-level part");
        // Each world pose is its composed CAD placement.
        let pose = station.world_pose(id).unwrap();
        let want = DVec3::from_array(at);
        if name == "SplinePlate" {
            assert_eq!(pose.translation, want, "the first plate to the bit");
        } else {
            assert!((pose.translation - want).length() < 1e-9, "{name}");
        }
        let rotation = if turned { quarter } else { DQuat::IDENTITY };
        assert!(
            pose.rotation.angle_between(rotation) < 1e-12,
            "{name}: {:?}",
            pose.rotation
        );
        assert_watertight(station.mesh(o.mesh.unwrap()).unwrap(), name);
    }
    // Both plates share one mesh, both pillows another.
    let mesh_of = |k: usize| station.object(part.ids[k]).unwrap().mesh.unwrap();
    assert_eq!(mesh_of(0), mesh_of(1));
    assert_eq!(mesh_of(2), mesh_of(3));
    assert_ne!(mesh_of(0), mesh_of(2));
    assert_ne!(mesh_of(4), mesh_of(0));
    // The new parts are selected.
    assert_eq!(app.state.selection.objects, part.ids);

    // 16 plate circles in the world, each the CAD rim moved by its plate's
    // placement: R·c + t with R the integer quarter turn for the second.
    let plate = station_model::step::sample::plasma_plate();
    let world = station.world_circles();
    for (k, turned) in [(0, false), (1, true)] {
        let id = part.ids[k];
        let mine: Vec<_> = world.iter().filter(|(o, _)| *o == id).collect();
        assert_eq!(mine.len(), 8, "plate {k}");
        let t = DVec3::from_array(ASSEMBLY_PARTS[k].1);
        for &(cx, cy, dia) in &plate.holes {
            for z in [0.0, plate.thickness] {
                let c = DVec3::new(cx, cy, z);
                let want = if turned { quarter_turn(c) } else { c } + t;
                assert!(
                    mine.iter().any(|(_, w)| {
                        (w.centre - want).length() < 1e-9
                            && (w.radius - dia / 2.0).abs() < 1e-12
                            && (w.axis.dot(DVec3::Z).abs() - 1.0).abs() < 1e-12
                    }),
                    "plate {k}: no circle at {want}"
                );
            }
        }
    }
    assert_eq!(
        world
            .iter()
            .filter(|(o, _)| part.ids[..2].contains(o))
            .count(),
        16
    );

    // Every selected part is acted on in one step: one move, one undo.
    let undo_len = app.state.journal.undo_len();
    engine(&mut app, "move objects=@sel frame=world d=0,0,100").unwrap();
    assert_eq!(app.state.journal.undo_len(), undo_len + 1);
    for (&id, (name, at, _)) in part.ids.iter().zip(ASSEMBLY_PARTS) {
        let z = app.state.station.world_pose(id).unwrap().translation;
        assert!(
            (z - DVec3::from_array(at) - DVec3::Z * 100.0).length() < 1e-9,
            "{name}"
        );
    }
    app.state.undo().unwrap();

    // One Undo removes all five.
    app.state.undo().unwrap();
    assert_eq!(app.state.station.objects().len(), objects_before);
    assert_eq!(app.state.journal.undo_len(), undo_before);
    for (name, _, _) in ASSEMBLY_PARTS {
        assert!(app.state.object_by_name(name).is_err(), "{name} is gone");
    }

    // AND "as=one" adds one part with all 16 circles and says it merged.
    let file = sample_spline_assembly();
    let out = engine(
        &mut app,
        &format!("import path=\"{}\" as=one", file.display()),
    )
    .unwrap();
    assert_eq!(app.state.station.objects().len(), objects_before + 1);
    let one = app.state.object_by_name("spline-assembly").unwrap();
    let mesh = app.state.station.object(one).unwrap().mesh.unwrap();
    assert_eq!(app.state.station.circles(mesh).len(), 16);
    assert_eq!(
        out.rows,
        ["note: 5 parts merged with their assembly placements"]
    );
    // AND import.check lists five parts and no skipped face.
    let check = engine(
        &mut app,
        &format!("import.check path=\"{}\"", file.display()),
    )
    .unwrap();
    assert!(
        check.rows.contains(&"faces skipped: 0".to_owned()),
        "{:?}",
        check.rows
    );
    let parts: Vec<&String> = check
        .rows
        .iter()
        .filter(|r| r.starts_with("part "))
        .collect();
    assert_eq!(parts.len(), 5, "{:?}", check.rows);
    assert!(
        check.message.contains("5 parts (3 shapes)"),
        "{}",
        check.message
    );
}

#[test]
fn sc_m2_23_circle_snap_on_a_rotated_assembly_instance() {
    use glam::{DQuat, DVec2, DVec3};
    use openstation_app::state::ClickTool;
    use viewport::camera::ViewPreset;
    use viewport::snap::SnapMode;

    // GIVEN the assembly imported; the robot jogged out of the view.
    let mut app = AppAutomation::new(AppState::demo());
    let part = app.state.import_path(&sample_spline_assembly()).unwrap();
    let plate2 = part.ids[1];
    assert_eq!(
        app.state.station.object(plate2).unwrap().name,
        "SplinePlate 2"
    );
    app.state.set_robot_joint(0, -std::f64::consts::FRAC_PI_2);

    // WHEN a target is placed beside the hole at (150, 150) of the turned
    // plate with the Circle-centre snap, clicking through the top view.
    app.state.snap_mode = SnapMode::CircleCentre;
    app.state.tool = ClickTool::PlaceTarget;
    let size = DVec2::new(1280.0, 800.0);
    app.state.camera.set_preset(ViewPreset::Top);
    let bounds = app.state.station.world_bounds(plate2).unwrap();
    app.state.camera.fit(bounds, size.x / size.y);
    let t = DVec3::new(1000.0, 500.0, 0.0);
    // Beside the hole on the plate's top, in the plate's own coordinates,
    // then turned and moved as the file places the plate.
    let beside = quarter_turn(DVec3::new(150.0 + 15.0 + 4.0, 150.0, 10.0)) + t;
    let pixel = app.state.camera.project(beside, size).unwrap();
    let placed = app.state.click_place_target(pixel, size).unwrap();

    // THEN the target is R·c + t of the hole's top rim, its tool Z down
    // the hole's axis.
    assert_eq!(placed.object, plate2, "the click lands on the turned plate");
    let want = quarter_turn(DVec3::new(150.0, 150.0, 10.0)) + t;
    let hook: &dyn AutomationHook = &app;
    let ProbeValue::Pose(p) = hook
        .probe(&Probe::EntityPose(EntityId(placed.name.clone())))
        .unwrap()
    else {
        panic!("EntityPose answered with the wrong variant");
    };
    let got = DVec3::from_array(p.translation_mm);
    assert!((got - want).length() < 1e-9, "{got} vs {want}");
    let [w, x, y, z] = p.rotation_wxyz;
    let tool_z = DQuat::from_xyzw(x, y, z, w) * DVec3::Z;
    assert!((tool_z - DVec3::NEG_Z).length() < 1e-12, "{tool_z}");
}

// ---- SC-M2-20: a generated million-triangle glTF (structural half) -------

/// `(triangle, t, u, v)` with `t`, `u`, `v` as their bit patterns, so two
/// hits computed in this run compare exactly.
type HitBits = (usize, [u64; 3]);

/// The nearest hit of `ray` (in the mesh's frame) by testing every triangle
/// in index order and keeping the first strict minimum `t`: the brute-force
/// loop the pick tree must agree with, written out here rather than taken
/// from the pick code.
fn brute_force_hit(
    ray: viewport::camera::Ray,
    mesh: &station_model::mesh::Mesh,
) -> Option<HitBits> {
    let mut best: Option<(usize, f64, f64, f64)> = None;
    for i in 0..mesh.triangle_count() {
        let Some([a, b, c]) = mesh.triangle(i) else {
            continue;
        };
        let Some((t, u, v)) =
            viewport::pick::ray_triangle(ray, a.as_dvec3(), b.as_dvec3(), c.as_dvec3())
        else {
            continue;
        };
        if best.is_none_or(|(_, bt, _, _)| t < bt) {
            best = Some((i, t, u, v));
        }
    }
    best.map(|(i, t, u, v)| (i, [t, u, v].map(f64::to_bits)))
}

/// A pick's mesh hit as [`HitBits`]: `u` and `v` are the barycentric
/// weights of the triangle's second and third corners.
fn mesh_hit_bits(hit: viewport::pick::MeshHit) -> HitBits {
    let w = hit.barycentric;
    (hit.triangle, [hit.t, w.y, w.z].map(f64::to_bits))
}

/// Wait until the import's background prewarm has built the mesh's pick
/// tree and edge list, without asking for either (asking would build it on
/// this thread). The bound only stops a hang; nothing is timed.
fn wait_for_prewarm(mesh: &station_model::mesh::Mesh, what: &str) {
    let start = std::time::Instant::now();
    while mesh.bvh_if_built().is_none() || mesh.display_edges_if_built().is_none() {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(120),
            "{what}: no pick tree and edge list 120 s after the import (no background prewarm?)"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// SC-M2-20, the structural half: the generated torus, indexed and not,
/// imported as the window imports it, with its counts, bounds, cached edges
/// and picks through the camera equal to the brute-force loop. The window
/// half (load time and frame intervals with vsync off) is `--perf-check`,
/// run by the launcher's `perf` on a real GPU: timing is never asserted in
/// `cargo test` (docs/decisions.md, package M2-b5).
#[test]
#[allow(clippy::too_many_lines)]
fn sc_m2_20_generated_gltf_imports_with_caches_and_fast_picks() {
    use glam::{DVec2, DVec3};
    use openstation_app::i18n::{WorkText as W, tw};
    use openstation_app::state::{ImportAs, read_part_timed};
    use viewport::camera::{Ray, ViewPreset};
    use viewport::pick::{BVH_PICK_MIN_TRIANGLES, ray_mesh};

    let dir = scratch("sc-m2-20");
    // The cargo-test size: 20 000 triangles asked for gives n = 100, a
    // multiple of 4, so the torus has vertices on its extremes.
    let n = station_model::gltf_sample::torus_n_for(20_000);
    assert_eq!(n, 100);
    let triangles = 2 * (n as usize).pow(2);
    let vertices = (n as usize).pow(2);
    assert!(
        triangles > BVH_PICK_MIN_TRIANGLES,
        "the pick must use the tree"
    );
    // Per model: its positions as sorted bit patterns, and the hit of the
    // camera pick, so the two files can be compared with each other.
    let mut seen: Vec<(Vec<[u32; 3]>, HitBits)> = Vec::new();

    for (indexed, name) in [(true, "torus"), (false, "torus_soup")] {
        let mut app = AppAutomation::new(AppState::demo());
        // The robot turned away, so nothing of it stands above the ring.
        app.state.set_robot_joint(0, -std::f64::consts::FRAC_PI_2);

        // GIVEN perf.model writes the torus .glb into a temporary folder.
        let path = dir.join(format!("{name}.glb"));
        engine(
            &mut app,
            &format!(
                "perf.model file=\"{}\" triangles=20000 indexed={indexed}",
                path.display()
            ),
        )
        .unwrap();

        // WHEN it is imported through the window's import path: read as the
        // background task reads it, then added on the window's side.
        let (read, _phases) = read_part_timed(&path);
        let part = app
            .state
            .add_read_part(&path, read.unwrap(), ImportAs::Parts)
            .unwrap();
        assert_eq!(part.ids, [part.id], "{name}: one part");
        assert_eq!(part.triangles, triangles, "{name}");
        let mesh_id = app.state.station.object(part.id).unwrap().mesh.unwrap();
        let mesh = app.state.station.mesh_arc(mesh_id).unwrap();
        // AND the background prewarm the import started has finished.
        wait_for_prewarm(&mesh, name);

        // THEN 2n² triangles and n² vertices, also for the unindexed file
        // (three vertices per triangle in the file, welded on import).
        assert_eq!(mesh.triangle_count(), triangles, "{name}");
        assert_eq!(mesh.positions().len(), vertices, "{name}: n² vertices");
        // Display edges from the cache: a closed torus has E = 1.5 T.
        let edges = mesh.display_edges();
        assert_eq!(
            2 * edges.len(),
            3 * triangles,
            "{name}: 1.5 edges per triangle"
        );
        assert!(
            std::sync::Arc::ptr_eq(&edges, mesh.display_edges_if_built().unwrap()),
            "{name}: the edges come from the prewarmed cache"
        );
        // World bounds: ±(R + r) = ±500 mm in X and Y, ±r = ±100 mm in Z.
        let b = app.state.station.world_bounds(part.id).unwrap();
        for (got, want) in [
            (b.min.x, -500.0),
            (b.max.x, 500.0),
            (b.min.y, -500.0),
            (b.max.y, 500.0),
            (b.min.z, -100.0),
            (b.max.z, 100.0),
        ] {
            assert!((f64::from(got) - want).abs() <= 1e-3, "{name}: {b:?}");
        }

        // WHEN a pick is made through the camera at the top of the ring.
        let size = DVec2::new(1280.0, 800.0);
        app.state.camera.set_preset(ViewPreset::Top);
        app.state.camera.fit(b, size.x / size.y);
        // Above the tube's top at (0, 400, 100), a little off its vertex.
        let aim = DVec3::new(7.0, 403.0, 100.0);
        let pixel = app.state.camera.project(aim, size).unwrap();
        let hit = app.state.hit_at(pixel, size).unwrap();
        assert_eq!(hit.object, part.id, "{name}: the pick lands on the torus");
        // The hit is on the ring's upper side, on the torus: its distance
        // from the tube's centre circle is r = 100 mm less at most the
        // facets' sag, (R + r)(1 - cos(π/n)) ≈ 0.25 mm for n = 100.
        let p = hit.point;
        let from_centre_circle = DVec2::new(p.truncate().length() - 400.0, p.z).length();
        assert!(
            (from_centre_circle - 100.0).abs() < 0.3 && p.z > 99.0,
            "{name}: {p}"
        );
        assert!(
            (p.truncate() - aim.truncate()).length() < 1.0,
            "{name}: {p}"
        );
        // THEN it is the brute-force loop's hit: the same triangle, t, u, v.
        let world = app.state.station.world_pose(part.id).unwrap();
        let to_local = |ray: Ray| {
            let inv = world.inverse();
            Ray {
                origin: inv.transform_point(ray.origin),
                dir: inv.rotation * ray.dir,
            }
        };
        let ray = to_local(app.state.camera.ray_through(pixel, size).unwrap());
        let picked = mesh_hit_bits(hit.local);
        assert_eq!(Some(picked), brute_force_hit(ray, &mesh), "{name}");

        // AND more picks through the camera, each the tree's answer against
        // the brute-force loop's (hits and misses alike): a grid over the
        // whole view, and pixels aimed at triangles on the ring's upper
        // side (at a corner, where triangles meet, at an edge's middle and
        // inside), so most comparisons are between hits.
        let mut pixels: Vec<DVec2> = Vec::new();
        for i in 0..=16 {
            for j in 0..=10 {
                pixels.push(DVec2::new(
                    size.x * f64::from(i) / 16.0,
                    size.y * f64::from(j) / 10.0,
                ));
            }
        }
        let grid = pixels.len();
        let mut k = 0;
        while pixels.len() < grid + 96 {
            let tri = (k * 2087) % triangles;
            k += 1;
            let [a, b, c] = mesh
                .triangle(tri)
                .unwrap()
                .map(|q| world.transform_point(q.as_dvec3()));
            if (a + b + c).z / 3.0 < 30.0 {
                continue; // the lower side or the outer and inner rims
            }
            let at = match pixels.len() % 3 {
                0 => a,
                1 => (a + b) * 0.5,
                _ => (a + b + c) / 3.0,
            };
            pixels.push(app.state.camera.project(at, size).unwrap());
        }
        // The prewarmed tree itself is queried too, so the comparison goes
        // through the tree even if `ray_mesh` stopped using it (that it
        // does use it is pinned by `viewport::pick::tests`, which checks a
        // fresh mesh holds a tree after a pick).
        let bvh = std::sync::Arc::clone(mesh.bvh_if_built().unwrap());
        let tree_query = |ray: Ray| -> Option<HitBits> {
            bvh.ray_nearest(ray.origin, ray.dir, |i| {
                let [a, b, c] = mesh.triangle(i as usize)?;
                viewport::pick::ray_triangle(ray, a.as_dvec3(), b.as_dvec3(), c.as_dvec3())
            })
            .map(|(i, t, u, v)| (i as usize, [t, u, v].map(f64::to_bits)))
        };
        assert_eq!(Some(picked), tree_query(ray), "{name}: the tree's query");
        let mut aimed_hits = 0;
        for (index, &p) in pixels.iter().enumerate() {
            let ray = to_local(app.state.camera.ray_through(p, size).unwrap());
            let brute = brute_force_hit(ray, &mesh);
            let tree = ray_mesh(ray, &mesh).map(mesh_hit_bits);
            assert_eq!(tree, brute, "{name}: pixel {p}");
            assert_eq!(
                tree_query(ray),
                brute,
                "{name}: the tree's query, pixel {p}"
            );
            if index >= grid {
                aimed_hits += usize::from(tree.is_some());
            }
        }
        assert!(
            aimed_hits >= 90,
            "{name}: {aimed_hits} of 96 aimed rays hit"
        );

        // AND perf.orbit without a window refuses and asks for nothing.
        assert_eq!(
            engine(&mut app, "perf.orbit").err().as_deref(),
            Some(tw(W::PerfOrbitNeedsWindow))
        );
        assert!(app.perf_request.is_none(), "{name}");

        let mut bits: Vec<[u32; 3]> = mesh
            .positions()
            .iter()
            .map(|p| p.to_array().map(f32::to_bits))
            .collect();
        bits.sort_unstable();
        seen.push((bits, picked));
    }

    // The welded file holds exactly the indexed file's vertices, bit for
    // bit, and the same pick finds the same triangle at the same t, u, v
    // (the weld keeps the triangles in file order).
    let [(indexed_bits, indexed_hit), (soup_bits, soup_hit)] = &seen[..] else {
        panic!("two models expected, got {}", seen.len());
    };
    assert!(indexed_bits == soup_bits, "the welded vertices differ");
    assert_eq!(indexed_hit, soup_hit);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Triangles of the small torus of the frame-cost test (n = 280: 2n²
/// triangles, n² vertices); the large one has four times as many (n = 560).
/// Big enough that a walk over the part's vertices or edges in every frame
/// stands out of the window's own work (its panels and menus), which does
/// not depend on the part.
const FRAME_COST_TRIANGLES: u64 = 156_800;
/// Frames of each window before a combination is measured (the mode or the
/// selection has just changed).
const FRAME_COST_WARM_UP: usize = 3;
/// Frames of each window measured per combination.
const FRAME_COST_FRAMES: usize = 15;
/// The budget: in every combination, the median frame of the large part
/// may cost at most this many times the small part's median frame. A frame
/// whose work grew with the part would cost about four times as much in
/// the parts of it that walk the part; the factor, and the measurements it
/// was chosen from, are in docs/decisions.md, package M2-b5a.
const FRAME_COST_FACTOR: f64 = 1.6;
/// Measurements of a combination at most: one, and two more while it is
/// over the budget. It fails only when every one of them is over.
const FRAME_COST_ATTEMPTS: usize = 3;

/// One window of the frame-cost test: the demo station with a generated
/// torus, opened as File > Import opens it, its background prewarm done.
struct FrameScene {
    h: openstation_app::ui::testkit::Headless,
    label: &'static str,
    mesh: usize,
    own: std::sync::Arc<station_model::mesh::Mesh>,
    edges: std::sync::Arc<[[u32; 2]]>,
    bvh: std::sync::Arc<station_model::bvh::Bvh>,
    /// The exact-bounds walks when this combination's frames began.
    walks: u64,
    /// The camera's turn after the last frame.
    yaw: f64,
    /// This combination's frame times, ms.
    ms: Vec<f64>,
}

impl FrameScene {
    fn open(label: &'static str, triangles: u64) -> Self {
        use openstation_app::api::Call;
        use openstation_app::ui::{Startup, testkit::Headless};
        let dir = scratch(&format!("frame-cost-{label}"));
        let file = dir.join("torus.glb");
        let mut h = Headless::new(Startup::default());
        h.frames(3);
        h.call(
            &Call::new("perf.model")
                .with("file", file.display().to_string())
                .with("triangles", triangles.to_string()),
        )
        .unwrap();
        h.call(&Call::new("open").with("path", file.display().to_string()))
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let state = &h.app.automation.state;
        let id = state.object_by_name("torus").unwrap();
        let mesh = state.station.object(id).unwrap().mesh.unwrap().0;
        let own = h
            .app
            .automation
            .state
            .station
            .mesh_arc(station_model::scene::MeshId(mesh))
            .unwrap();
        // The background prewarm the import started, waited for without
        // asking for either cache (asking would build it here). The bound
        // only stops a hang; nothing is timed.
        let start = std::time::Instant::now();
        while own.bvh_if_built().is_none() || own.display_edges_if_built().is_none() {
            assert!(
                start.elapsed() < std::time::Duration::from_secs(300),
                "{label}: no pick tree and edge list 300 s after the import"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let edges = own.display_edges_if_built().unwrap().clone();
        let bvh = own.bvh_if_built().unwrap().clone();
        let mut scene = Self {
            h,
            label,
            mesh,
            own,
            edges,
            bvh,
            walks: 0,
            yaw: 0.0,
            ms: Vec::new(),
        };
        // The first frames hand the renderer every mesh, once.
        scene.h.frames(2);
        let first = scene.h.scene_frame();
        assert!(
            first.new_meshes.iter().any(|(i, _)| *i == mesh),
            "{label}: the torus was never handed over"
        );
        scene.walks = scene.h.exact_bounds_walks();
        scene.yaw = scene.h.app.automation.state.camera.yaw();
        scene
    }

    /// Both windows run the same engine command (the mode, the selection).
    fn run(&mut self, line: &str) {
        self.h.run(line).unwrap();
    }

    /// One frame of the window: `ui()` and the draw list the renderer is
    /// handed (`build_frame`), timed together when `keep`. What the frame
    /// hands over and asks for is counted into `failures`, every frame.
    fn frame(&mut self, keep: bool, moving: bool, failures: &mut Vec<String>, combo: &str) {
        let start = std::time::Instant::now();
        self.h.frames(1);
        let frame = self.h.scene_frame();
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        if keep {
            self.ms.push(ms);
        }
        let label = self.label;
        // No mesh is handed over again, as a copy or otherwise.
        if !frame.new_meshes.is_empty() {
            failures.push(format!(
                "{label} {combo}: a frame handed {} meshes over again",
                frame.new_meshes.len()
            ));
        }
        // No frame drops the renderer's meshes: a reset has the renderer
        // upload every mesh again and build its edge segments again. (The
        // renderer itself keeps which meshes hold their segments; a frame
        // that builds a mode's edge list again on the CPU shows only in the
        // ratio.)
        if frame.reset_meshes {
            failures.push(format!(
                "{label} {combo}: a frame dropped the renderer's meshes"
            ));
        }
        // The camera turns in every frame of an orbit, and in none while
        // the view stands still (after the button is pressed: the warm-up).
        let yaw = self.h.app.automation.state.camera.yaw();
        if keep && moving == (yaw == self.yaw) {
            failures.push(format!(
                "{label} {combo}: the camera {} in a frame",
                if moving { "stood still" } else { "turned" }
            ));
        }
        self.yaw = yaw;
        drop(frame);
    }

    /// What this combination's frames walked or built of the part: by the
    /// caches' own probes and the window's exact-bounds counter.
    fn counts(&self, failures: &mut Vec<String>, combo: &str) {
        let label = self.label;
        let walks = self.h.exact_bounds_walks() - self.walks;
        if walks > 0 {
            failures.push(format!(
                "{label} {combo}: frames walked a part's vertices {walks} times for its exact bounds"
            ));
        }
        let edges_now = self.own.display_edges_if_built();
        if !edges_now.is_some_and(|e| std::sync::Arc::ptr_eq(e, &self.edges)) {
            failures.push(format!(
                "{label} {combo}: the torus's edge list was built again"
            ));
        }
        let bvh_now = self.own.bvh_if_built();
        if !bvh_now.is_some_and(|b| std::sync::Arc::ptr_eq(b, &self.bvh)) {
            failures.push(format!(
                "{label} {combo}: the torus's pick tree was built again"
            ));
        }
    }

    fn median(&self) -> f64 {
        let mut v = self.ms.clone();
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    }
}

/// Run `warm_up` and then `FRAME_COST_FRAMES` frames of both windows, in
/// turn (which goes first changes every frame, so a busy machine slows
/// both alike), and give the large window's median frame over the small
/// one's, with a line for the table.
fn frame_cost_ratio(
    small: &mut FrameScene,
    large: &mut FrameScene,
    warm_up: usize,
    moving: bool,
    failures: &mut Vec<String>,
    combo: &str,
) -> (f64, String) {
    small.ms.clear();
    large.ms.clear();
    for k in 0..warm_up + FRAME_COST_FRAMES {
        let keep = k >= warm_up;
        let pair: [&mut FrameScene; 2] = if k % 2 == 0 {
            [&mut *small, &mut *large]
        } else {
            [&mut *large, &mut *small]
        };
        for s in pair {
            s.frame(keep, moving, failures, combo);
        }
    }
    let (s, l) = (small.median(), large.median());
    let ratio = l / s;
    (
        ratio,
        format!("small {s:.2} ms, large {l:.2} ms, ratio {ratio:.2}"),
    )
}

/// SC-M2-20, the CPU half (M2-b5a): a frame of the real window (`ui()`
/// and the draw list it hands the renderer, no GPU) does no work that
/// grows with the part in the station, in every display mode, with the
/// part selected and not, while the view turns (the perf orbit's scripted
/// drag) and while it stands still.
///
/// Two kinds of evidence, both from this run. Counts, every frame: no mesh
/// handed over again, the renderer's meshes never dropped, the part's edge
/// list and pick tree never built again, no walk of its vertices for exact
/// bounds; and each combination really is what it says (the mode drawn,
/// its edges drawn or not, the part focused or not, the camera turning or
/// not). And, for what no counter sees (a frame that builds a mode's edge
/// list again on the CPU among it), a same-run ratio: two windows, one with
/// a torus of 156 800 triangles and one with 627 200, measured frame by
/// frame in turn (so a busy machine slows both), whose median frames may
/// differ by at most `FRAME_COST_FACTOR` in each combination. No time is
/// compared with a number (docs/decisions.md, package M2-b5a).
///
/// Without a renderer a window's frame stops before `refresh_measures` and
/// the overlays painted over the scene (gizmo, pivot, measures, labels and
/// bars); the test does not time them. In the state measured here (the
/// Select tool, no measures, no backup, no window open, no hover) they draw
/// nothing of the part.
///
/// Every combination of the five display modes, the part selected or not
/// and the view turning or still is measured. The view is never hovered
/// here: a hover picks only when the pointer moves, through the pick tree
/// (`viewport::pick::tests::large_mesh_pick_matches_linear`), and an orbit
/// drag picks once, at its start (its pivot), through the same tree.
#[test]
#[allow(clippy::too_many_lines, clippy::print_stdout)] // the medians, for the run's log
fn sc_m2_20_a_frame_costs_the_same_for_a_small_and_a_large_part() {
    use station_model::scene::DisplayMode;
    const MODES: [(&str, Option<DisplayMode>); 5] = [
        ("shaded", Some(DisplayMode::Shaded)),
        ("shaded_edges", Some(DisplayMode::ShadedEdges)),
        ("wireframe", Some(DisplayMode::Wireframe)),
        ("points", Some(DisplayMode::Points)),
        // Drawn as lines of its box: no draw item of the mesh.
        ("bounding_box", None),
    ];
    // GIVEN two windows, each with the demo station and a generated torus
    // opened as File > Import opens it, the second with four times the
    // triangles.
    let mut small = FrameScene::open("small", FRAME_COST_TRIANGLES);
    let mut large = FrameScene::open("large", 4 * FRAME_COST_TRIANGLES);
    assert_eq!(
        large.own.triangle_count(),
        4 * small.own.triangle_count(),
        "four times the triangles"
    );
    assert_eq!(large.own.positions().len(), 4 * small.own.positions().len());

    let mut failures: Vec<String> = Vec::new();
    let mut table: Vec<String> = Vec::new();
    for selected in [false, true] {
        for moving in [false, true] {
            for s in [&mut small, &mut large] {
                s.run(if selected {
                    "select objects=torus"
                } else {
                    "select.clear"
                });
                if moving {
                    s.h.start_orbit();
                }
            }
            for (mode, drawn) in MODES {
                let combo = format!(
                    "[{mode}, {}, {}]",
                    if selected { "selected" } else { "not selected" },
                    if moving { "orbiting" } else { "still" }
                );
                for s in [&mut small, &mut large] {
                    s.run(&format!("display.global mode={mode}"));
                    s.walks = s.h.exact_bounds_walks();
                }
                // WHEN frames run, the two windows in turn; a combination
                // over the budget is measured again, at most twice more (a
                // burst of load on a shared machine passes, work that grows
                // with the part is over the budget every time).
                let mut ratios = Vec::new();
                for attempt in 0..FRAME_COST_ATTEMPTS {
                    let warm_up = if attempt == 0 { FRAME_COST_WARM_UP } else { 0 };
                    let (ratio, line) = frame_cost_ratio(
                        &mut small,
                        &mut large,
                        warm_up,
                        moving,
                        &mut failures,
                        &combo,
                    );
                    table.push(format!("{combo}: {line}"));
                    ratios.push(ratio);
                    if ratio <= FRAME_COST_FACTOR {
                        break;
                    }
                }
                // THEN each window is in the combination it claims …
                for s in [&mut small, &mut large] {
                    let label = s.label;
                    let focused = s.h.focused_part();
                    if focused.as_deref() != selected.then_some("torus") {
                        failures.push(format!("{label} {combo}: the focus is on {focused:?}"));
                    }
                    let frame = s.h.scene_frame();
                    let modes: Vec<DisplayMode> = frame
                        .items
                        .iter()
                        .filter(|i| i.mesh == s.mesh)
                        .map(|i| i.mode)
                        .collect();
                    if modes != drawn.into_iter().collect::<Vec<_>>() {
                        failures.push(format!("{label} {combo}: the torus is drawn as {modes:?}"));
                    }
                    // Its edges are drawn exactly in the modes that draw
                    // them: never in shaded or points, selected or not (a
                    // mesh this large without a CAD outline is never
                    // outlined, so the selection only tints it).
                    let edged: Vec<bool> = frame
                        .items
                        .iter()
                        .filter(|i| i.mesh == s.mesh)
                        .map(|i| i.edges.is_some())
                        .collect();
                    let want = matches!(mode, "shaded_edges" | "wireframe");
                    if edged.iter().any(|e| *e != want) {
                        failures.push(format!(
                            "{label} {combo}: the torus's edges drawn: {edged:?}"
                        ));
                    }
                    // … and its frames walked and built nothing of the part.
                    s.counts(&mut failures, &combo);
                }
                // AND the large part's frame costs about what the small
                // one's does.
                let best = ratios.iter().copied().fold(f64::INFINITY, f64::min);
                if best > FRAME_COST_FACTOR {
                    failures.push(format!(
                        "{combo}: the large part's median frame costs {best:.2} times the small one's at best, in {} measurements (budget {FRAME_COST_FACTOR})",
                        ratios.len()
                    ));
                }
            }
            if moving {
                for s in [&mut small, &mut large] {
                    s.h.end_orbit();
                }
            }
        }
    }
    let table = table.join("\n");
    println!("frame cost, large part against small part:\n{table}");
    assert!(
        failures.is_empty(),
        "{}\n\nmedians:\n{table}",
        failures.join("\n")
    );
}

/// SC-M2-20, the station-load step (M2-b6): the demo station with the
/// generated torus is saved and opened again, through the archive's timed
/// load and through the engine's `open`; the mesh comes back bit for bit,
/// every phase of the load is timed and `perf.report` lists it. The window
/// half (the load until every mesh is drawn, under 1 s on the optimized
/// build) is the `--perf-check` station lines; nothing is timed here.
#[test]
fn sc_m2_20_station_with_the_generated_mesh_reloads_exactly() {
    use openstation_app::state::{ImportAs, read_part_timed};
    use std::time::Duration;

    let dir = scratch("sc-m2-20-station");
    // GIVEN the demo station with the generated torus (n = 100), imported
    // as the window imports it, saved through the engine.
    let mut app = AppAutomation::new(AppState::demo());
    let glb = dir.join("torus.glb");
    engine(
        &mut app,
        &format!("perf.model file=\"{}\" triangles=20000", glb.display()),
    )
    .unwrap();
    let (read, _) = read_part_timed(&glb);
    let part = app
        .state
        .add_read_part(&glb, read.unwrap(), ImportAs::Parts)
        .unwrap();
    let mesh_of = |state: &AppState| {
        let id = state.object_by_name("torus").unwrap();
        let mesh = state.station.object(id).and_then(|o| o.mesh).unwrap();
        state.station.mesh_arc(mesh).unwrap()
    };
    let before = mesh_of(&app.state);
    assert_eq!(part.triangles, 20_000);
    assert_eq!(before.positions().len(), 10_000);
    let file = dir.join("with-torus.ostation");
    engine(&mut app, &format!("save path=\"{}\"", file.display())).unwrap();

    // WHEN it is opened again through the archive's timed load.
    let (loaded, timing) = archive::load_file_timed(&file);
    let loaded = loaded.unwrap();
    // THEN the torus is the same mesh, bit for bit (positions are stored
    // exactly, f32 through f64 and back).
    let after = mesh_of(&loaded);
    let bits = |m: &station_model::mesh::Mesh| -> Vec<[u32; 3]> {
        m.positions()
            .iter()
            .map(|p| p.to_array().map(f32::to_bits))
            .collect()
    };
    assert!(bits(&before) == bits(&after), "positions differ");
    assert!(before.triangles() == after.triangles(), "triangles differ");
    // AND every phase that ran is timed; no backup is linked, so no cell.
    for (name, d) in timing.phases() {
        if name == "cell" {
            assert_eq!(d, Duration::ZERO);
        } else {
            assert!(d > Duration::ZERO, "{name}: {timing:?}");
        }
    }
    // AND saving the reopened station writes the same file again.
    let text = std::fs::read_to_string(&file).unwrap();
    let again = archive::save_text(&loaded).unwrap();
    assert_eq!(
        archive::save_text(&archive::load_text(&again).unwrap()).unwrap(),
        again
    );
    assert!(text.contains("\"positions\":["), "number arrays");

    // WHEN the engine opens it (a script, the local API, MCP headless).
    let mut fresh = AppAutomation::new(AppState::demo());
    engine(&mut fresh, &format!("open path=\"{}\"", file.display())).unwrap();
    // THEN perf.report lists the station load with its phases and counts.
    let report = engine(&mut fresh, "perf.report").unwrap();
    let row = report
        .rows
        .iter()
        .find(|r| r.starts_with("last station load: with-torus.ostation: "))
        .unwrap_or_else(|| panic!("{:?}", report.rows));
    for phase in ["read ", "parse ", "meshes ", "build ", "cell "] {
        assert!(row.contains(phase), "{phase}: {row}");
    }
    let load = fresh.perf.last_station_load.clone().unwrap();
    assert!(load.triangles > 20_000, "the torus and the demo: {load:?}");
    assert!(row.ends_with(&format!(
        "; {} triangles, {} vertices",
        load.triangles, load.vertices
    )));
    let _ = std::fs::remove_dir_all(&dir);
}
