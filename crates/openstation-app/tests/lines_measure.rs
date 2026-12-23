//! SC-M7-17: clearer 3D lines and the measuring tool, driven through the
//! engine as the windows drive them — line weights, colours and what shows
//! behind solids kept in the settings; measurements of every kind read in
//! a chosen frame and unit, kept so they follow what they measure, saved
//! with the station; the station's work frame as their default; and
//! scaling parts and targets by a measurement in one undo step (a
//! backup's targets in one edit).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use glam::DVec3;
use openstation_app::align::FrameChoice;
use openstation_app::api::{self, Call, Ctx};
use openstation_app::hook::AppAutomation;
use openstation_app::imported::write_sample_backup;
use openstation_app::look::{Hidden, Pen, Role, Scheme, Weight};
use openstation_app::measure::{LengthUnit, Measure};
use openstation_app::settings::Settings;
use openstation_app::state::AppState;
use std::path::PathBuf;

fn scratch(tag: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("openstation-measure-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_with(app: &mut AppAutomation, settings: Option<&mut Settings>, line: &str) -> api::Outcome {
    let mut ctx = Ctx { app, settings };
    api::run(&mut ctx, &Call::parse(line).unwrap())
        .unwrap_or_else(|e| panic!("{line}: {}", e.message))
}

fn run(app: &mut AppAutomation, line: &str) -> api::Outcome {
    run_with(app, None, line)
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

fn target(app: &AppAutomation, name: &str) -> DVec3 {
    let t = app.state.target_by_name(name).unwrap();
    app.state.station.target_world_pose(t).unwrap().translation
}

/// The number at the start of a value text (`1036.40 mm`).
fn number(text: &str) -> f64 {
    let t = text.rsplit(": ").next().unwrap();
    t.split_whitespace()
        .find_map(|w| w.trim_end_matches('°').parse::<f64>().ok())
        .unwrap()
}

#[test]
fn line_weights_colours_and_lines_behind_solids_are_kept_in_the_settings() {
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = Settings::in_memory();
    run_with(
        &mut app,
        Some(&mut s),
        "view.lines weight=heavy scheme=colourblind halo=false",
    );
    assert_eq!(s.strokes().weight, Weight::Heavy);
    assert_eq!(s.strokes().scheme, Scheme::ColourBlind);
    assert!(!s.strokes().halo);
    // Heavy is 2.2 times the pen's width.
    let path = s.strokes().width(Pen::Path);
    assert!(
        (path - Pen::Path.default_width() * 2.2).abs() < 1e-4,
        "{path}"
    );
    // Several pens at once; the width is kept within its range.
    run_with(
        &mut app,
        Some(&mut s),
        "view.lines pen=path,target width=7.5 hidden=show",
    );
    assert!((s.strokes().base_width(Pen::Target) - 7.5).abs() < 1e-6);
    assert_eq!(s.strokes().hidden(Pen::Path), Hidden::Show);
    run_with(&mut app, Some(&mut s), "view.lines pen=grid width=99");
    assert!((s.strokes().base_width(Pen::Grid) - 12.0).abs() < 1e-6);
    // A colour of one's own (typed without the #, which starts a comment).
    run_with(&mut app, Some(&mut s), "view.lines role=movel color=ff8800");
    assert_eq!(s.strokes().color(Role::Linear, false), [255, 136, 0, 255]);
    run_with(
        &mut app,
        Some(&mut s),
        "view.lines role=movel color=\"#00ff00\"",
    );
    assert_eq!(s.strokes().color(Role::Linear, false), [0, 255, 0, 255]);
    // Kept as text and read back the same.
    let mut back = openstation_app::look::Strokes::default();
    for line in s.strokes().to_lines().lines() {
        let (n, v) = line.split_once('=').unwrap();
        assert!(back.read_line(n.trim(), v.trim()), "{line}");
    }
    assert_eq!(back, *s.strokes());
    // Wrong words are refused, nothing changes.
    let mut ctx = Ctx {
        app: &mut app,
        settings: Some(&mut s),
    };
    for bad in [
        "view.lines width=3",
        "view.lines pen=nothing width=3",
        "view.lines role=movel color=orange",
        "view.lines weight=huge",
        "view.lines reset=some",
    ] {
        assert!(
            api::run(&mut ctx, &Call::parse(bad).unwrap()).is_err(),
            "{bad}"
        );
    }
    run_with(&mut app, Some(&mut s), "view.lines reset=all");
    assert_eq!(*s.strokes(), openstation_app::look::Strokes::default());
    // Without a window there are no settings to change.
    assert!(fails(&mut app, "view.lines weight=bold").contains("settings"));
}

#[test]
fn every_kind_of_measurement_reads_in_a_frame_and_a_unit() {
    let mut app = AppAutomation::new(AppState::demo());
    let (a, b) = (target(&app, "Target_10"), target(&app, "Target_20"));
    // A distance, its parts along the world's axes.
    let out = run(
        &mut app,
        "measure a=target:Target_10 b=target:Target_20 frame=world",
    );
    assert!(
        (number(&out.message) - a.distance(b)).abs() < 0.01,
        "{}",
        out.message
    );
    assert!(out.rows.iter().any(|r| r.starts_with("ΔX")));
    // Along Z only, in inches.
    let out = run(
        &mut app,
        "measure a=target:Target_10 b=target:Target_20 axis=z units=in frame=world",
    );
    assert!(out.message.ends_with(" in"), "{}", out.message);
    assert!((number(&out.message) * 25.4 - (b.z - a.z).abs()).abs() < 0.01);
    // In the work object's frame: the parts follow its axes.
    let wobj = app.state.object_by_name("wobj_plate").unwrap();
    let w = app.state.station.world_pose(wobj).unwrap();
    let m = Measure::Distance {
        a: openstation_app::measure::Anchor::Frame(FrameChoice::Target(
            app.state.target_by_name("Target_10").unwrap(),
        )),
        b: openstation_app::measure::Anchor::Frame(FrameChoice::Target(
            app.state.target_by_name("Target_20").unwrap(),
        )),
        axis: None,
    };
    let r = app.state.read_measure(&m, w).unwrap();
    assert!((r.delta.unwrap() - w.rotation.inverse() * (b - a)).length() < 1e-9);
    // A point's coordinates, an angle, a closed chain, a circle through
    // three points, frame to frame, a clearance.
    let out = run(&mut app, "measure kind=point a=100,200,300 frame=world");
    assert!(out.rows.iter().any(|r| r == "X = 100.00"));
    let out = run(&mut app, "measure a=10,0,0 vertex=0,0,0 b=10,10,0");
    assert!(
        (number(&out.message) - 45.0).abs() < 1e-6,
        "{}",
        out.message
    );
    let out = run(
        &mut app,
        "measure points=\"0,0,0|30,0,0|30,40,0\" closed=true",
    );
    assert!((number(&out.message) - 120.0).abs() < 1e-6);
    assert!(out.rows.iter().any(|r| r.starts_with("Area = 600.00")));
    let out = run(
        &mut app,
        "measure kind=circle points=\"10,0,0|0,10,0|-10,0,0\"",
    );
    assert!(out.message.contains("Ø 20.00 mm"), "{}", out.message);
    let out = run(&mut app, "measure kind=frames a=world b=target:Target_10");
    assert!((number(&out.message) - a.length()).abs() < 0.01);
    let out = run(&mut app, "measure kind=clearance a=tcp part=Plate");
    assert!(number(&out.message) >= 0.0);
    // Refused: points in a line for a circle, a frame that is not there,
    // a clearance to nothing.
    assert!(fails(&mut app, "measure kind=circle points=\"0,0,0|1,0,0|2,0,0\"").contains("line"));
    assert!(fails(&mut app, "measure a=nowhere b=0,0,0").contains("not a frame"));
    assert!(fails(&mut app, "measure kind=clearance a=tcp part=wobj_plate").contains("no shape"));
}

#[test]
fn an_exact_cad_hole_is_measured_by_its_number_or_a_point_near_it() {
    let mut app = AppAutomation::new(AppState::demo());
    let step =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../e2e/samples/plasma-plate.step");
    let part = app.state.import_path(&step).unwrap();
    assert!(part.circles > 0);
    let name = app.state.station.object(part.id).unwrap().name.clone();
    let (_, c) = app
        .state
        .station
        .world_circles()
        .into_iter()
        .find(|(o, _)| *o == part.id)
        .unwrap();
    // By its number on the part.
    let out = run(&mut app, &format!("measure circle=\"{name}:0\""));
    assert!(
        out.message.contains(&format!("Ø {:.2} mm", 2.0 * c.radius)),
        "{}",
        out.message
    );
    // By a point on its rim: the same hole, its centre's coordinates.
    let rim = c.centre + c.axis.any_orthonormal_vector() * c.radius;
    let out = run(
        &mut app,
        &format!("measure circle={},{},{} frame=world", rim.x, rim.y, rim.z),
    );
    assert!(out.message.contains(&format!("Ø {:.2} mm", 2.0 * c.radius)));
    assert!(
        out.rows
            .iter()
            .any(|r| r.contains(&format!("{:.2}", c.centre.x))),
        "{:?}",
        out.rows
    );
    // Kept, the part scaled the same along all axes: the hole grows with it.
    run(&mut app, &format!("measure circle=\"{name}:0\" keep=true"));
    run(
        &mut app,
        &format!("scale objects=\"{name}\" factor=2 about=centre"),
    );
    let now = number(&run(&mut app, "measure.list").rows[0]);
    assert!((now - 4.0 * c.radius).abs() < 0.01, "{now}");
    // A number past its holes is refused.
    assert!(!fails(&mut app, &format!("measure circle=\"{name}:999\"")).is_empty());
}

#[test]
fn kept_measurements_follow_what_they_measure_and_are_saved_with_the_station() {
    let dir = scratch("keep");
    let mut app = AppAutomation::new(AppState::demo());
    // From a target to a fixed point, along Z.
    let out = run(
        &mut app,
        "measure a=target:Target_10 b=0,0,2000 axis=z keep=true",
    );
    assert!(out.message.starts_with("M1 "), "{}", out.message);
    run(
        &mut app,
        "measure kind=clearance a=tcp part=Plate keep=true",
    );
    let before = number(&run(&mut app, "measure.list").rows[0]);
    // The work object moves 50 mm up: its target with it, M1 is 50 less.
    run(&mut app, "move objects=wobj_plate d=0,0,50");
    let after = number(&run(&mut app, "measure.list").rows[0]);
    assert!((before - after - 50.0).abs() < 0.01, "{before} -> {after}");
    // Hidden, shown, removed; numbers are not used again.
    run(&mut app, "measure.show ids=M2 visible=false");
    assert!(!app.state.measures.get(2).unwrap().visible);
    run(&mut app, "measure.show ids=all");
    assert!(app.state.measures.kept.iter().all(|k| k.visible));
    // The work frame is the default reading frame, and both are saved.
    run(&mut app, "frame.work frame=wobj_plate");
    let wobj = app.state.object_by_name("wobj_plate").unwrap();
    assert_eq!(app.state.work_frame, FrameChoice::Object(wobj));
    assert_eq!(app.state.measure_frame().0, FrameChoice::Object(wobj));
    run(&mut app, "measure.frame frame=world");
    assert_eq!(app.state.measure_frame().0, FrameChoice::World);
    assert!(fails(&mut app, "frame.work frame=tcp").contains("stays put"));
    let text = openstation_app::archive::save_text(&app.state).unwrap();
    let back = openstation_app::archive::load_text(&text).unwrap();
    assert_eq!(
        back.work_frame,
        FrameChoice::Object(back.object_by_name("wobj_plate").unwrap())
    );
    assert_eq!(back.measures.kept.len(), 2);
    assert_eq!(back.measures.frame, Some(FrameChoice::World));
    let (_, f) = back.measure_frame();
    let again = back
        .read_measure(&back.measures.kept[0].measure, f)
        .unwrap();
    assert!((again.value - after).abs() < 0.01);
    // CSV for a spreadsheet.
    let csv = dir.join("m.csv");
    run(
        &mut app,
        &format!("measure.export file=\"{}\" units=cm", csv.display()),
    );
    let text = std::fs::read_to_string(&csv).unwrap();
    assert!(text.starts_with("name,kind,value,unit,dx,dy,dz,frame"));
    assert!(text.contains("M1,distance,") && text.contains(",cm,"));
    run(&mut app, "measure.delete ids=M1");
    assert!(app.state.measures.get(1).is_none());
    let out = run(&mut app, "measure a=0,0,0 b=1,0,0 keep=true");
    assert!(out.message.starts_with("M3 "), "{}", out.message);
    run(&mut app, "measure.delete ids=all");
    assert!(app.state.measures.kept.is_empty());
}

#[test]
fn the_units_are_the_users_and_change_with_a_command() {
    let mut app = AppAutomation::new(AppState::demo());
    let mut s = Settings::in_memory();
    run_with(
        &mut app,
        Some(&mut s),
        "measure.units length=ft angle=rad decimals=3",
    );
    let u = s.measure_units();
    assert_eq!(u.length, LengthUnit::Ft);
    assert_eq!(u.decimals, Some(3));
    let out = run_with(&mut app, Some(&mut s), "measure a=0,0,0 b=304.8,0,0");
    assert!(out.message.ends_with("1.000 ft"), "{}", out.message);
    let out = run_with(
        &mut app,
        Some(&mut s),
        "measure a=10,0,0 vertex=0,0,0 b=0,10,0",
    );
    assert!(out.message.contains("rad"), "{}", out.message);
    run_with(
        &mut app,
        Some(&mut s),
        "measure.units length=um decimals=auto",
    );
    let out = run_with(&mut app, Some(&mut s), "measure a=0,0,0 b=0.25,0,0");
    assert!(out.message.ends_with("250 µm"), "{}", out.message);
}

#[test]
fn scaling_by_a_measurement_is_one_undo_step() {
    let mut app = AppAutomation::new(AppState::demo());
    let plate = app.state.object_by_name("Plate").unwrap();
    let size = |app: &AppAutomation| {
        let b = app.state.station.world_bounds(plate).unwrap();
        b.size().as_dvec3()
    };
    let s0 = size(&app);
    let history = app.state.journal.undo_len();
    // Twice as long along the world's X, about its centre.
    run(
        &mut app,
        "scale objects=Plate factor=2 along=x frame=world about=centre",
    );
    let s1 = size(&app);
    assert!(
        (s1.x - 2.0 * s0.x).abs() < 1e-3 && (s1.y - s0.y).abs() < 1e-3,
        "{s0} -> {s1}"
    );
    assert_eq!(app.state.journal.undo_len(), history + 1);
    app.state.undo().unwrap();
    assert!((size(&app) - s0).length() < 1e-6);
    // Make a kept measurement read a length: the targets of a path spread
    // apart about the first.
    let first = target(&app, "Target_10");
    run(
        &mut app,
        "measure a=target:Target_10 b=target:Target_20 keep=true",
    );
    run(
        &mut app,
        &format!(
            "scale targets=Target_10,Target_20 to=500 measure=M1 about={},{},{}",
            first.x, first.y, first.z
        ),
    );
    assert!((target(&app, "Target_10") - first).length() < 1e-6);
    assert!((target(&app, "Target_10").distance(target(&app, "Target_20")) - 500.0).abs() < 1e-6);
    // Refused: nothing named, nothing to scale by, a factor of zero.
    assert!(fails(&mut app, "scale factor=2").contains("name what"));
    assert!(fails(&mut app, "scale objects=Plate").contains("factor"));
    assert!(fails(&mut app, "scale objects=Plate factor=0").contains("number"));
    // The same along every axis fits any frame, turned or not.
    let before = size(&app);
    run(
        &mut app,
        "scale objects=Plate factor=1.5 frame=tcp about=centre",
    );
    assert!(
        (size(&app).x - 1.5 * before.x).abs() < 1e-3
            || (size(&app).y - 1.5 * before.y).abs() < 1e-3
    );
}

#[test]
fn a_backups_targets_scale_in_one_edit() {
    let dir = scratch("backup");
    let cell_dir = dir.join("cell");
    write_sample_backup(&cell_dir).unwrap();
    let mut app = AppAutomation::default();
    run(&mut app, &format!("open path=\"{}\"", cell_dir.display()));
    let world = |app: &AppAutomation, name: &str| {
        let cell = app.state.cell.as_ref().unwrap();
        cell.build.targets[cell.build.target_by_name(name).unwrap()]
            .world
            .unwrap()
            .translation
    };
    let (a0, b0) = (world(&app, "pStart"), world(&app, "pEdge"));
    let d0 = run(&mut app, "measure a=target:pStart b=target:pEdge keep=true");
    let history = app.state.journal.undo_len();
    run(
        &mut app,
        &format!(
            "scale targets=pStart,pEdge factor=2 frame=world about={},{},{}",
            a0.x, a0.y, a0.z
        ),
    );
    assert_eq!(app.state.journal.undo_len(), history + 1);
    assert!((world(&app, "pStart") - a0).length() < 1e-3);
    assert!((world(&app, "pEdge") - (a0 + (b0 - a0) * 2.0)).length() < 1e-3);
    // The kept measurement reads twice as much.
    let now = number(&run(&mut app, "measure.list").rows[0]);
    assert!((now - 2.0 * number(&d0.message)).abs() < 0.01, "{now}");
    // A backup work object is a frame to measure in.
    let wobj = app.state.cell.as_ref().unwrap().build.frames[0]
        .name
        .clone();
    run(&mut app, &format!("measure.frame frame=wobj:{wobj}"));
    assert_eq!(app.state.measure_frame().0, FrameChoice::CellFrame(0));
}
