//! The north-star demos as files (scenario SC-M4-01, first part): the
//! station files are what the builders save, the builders take the
//! programs into the station as Code to Station reports, both programs
//! check clean for RobotWare 6.10.01, the pierce targets stand bit for bit
//! on the CAD hole centres, and the programs' configurations are those of
//! the station's own reach walk.
//!
//! The station files are written only with `OPENSTATION_BLESS=1`. They hold
//! the plate's tessellated mesh, whose coordinates come from the platform's
//! sine and cosine: on another system the file may differ in the last digit
//! of a mesh coordinate although nothing is wrong. The test compares bytes
//! first; when they differ it compares the files as JSON, numbers under a
//! mesh's `positions` within 1e-4 mm and everything else exactly, and says
//! so when that is what passed (docs/decisions.md, package M4-d1b).

// The bless and the mesh-rounding note are printed for the person running
// the tests.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use automation_api::AutomationHook;
use glam::DVec3;
use openstation_app::api::{self, Call, Ctx, Outcome};
use openstation_app::archive;
use openstation_app::expect::{self, Expectations, PierceExpect, RunFacts};
use openstation_app::hook::AppAutomation;
use openstation_app::jsonio::{self, Json};
use openstation_app::program;
use openstation_app::samples;
use std::path::{Path, PathBuf};

/// The repository's root.
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

/// A file of the PlasmaCut-01 demo.
fn plasmacut(file: &str) -> PathBuf {
    repo()
        .join("e2e")
        .join("northstar")
        .join("plasmacut-01")
        .join(file)
}

fn engine(app: &mut AppAutomation, call: &Call) -> Outcome {
    let mut ctx = Ctx {
        app,
        settings: None,
    };
    api::run(&mut ctx, call).unwrap_or_else(|e| panic!("{}: {e}", call.outline()))
}

// ---- Station files ------------------------------------------------------------

/// How far (mm) a tessellated mesh coordinate may be from the committed
/// one on another system.
// ASSUMPTION: A-NS5 - other systems' sine and cosine move a mesh coordinate
// of the plate by far less than 1e-4 mm; the first CI run on Linux and macOS
// shows whether they move it at all (docs/decisions.md, package M4-d1b).
const MESH_TOL_MM: f64 = 1e-4;

/// The key of a mesh whose numbers come from the platform's sine and cosine
/// (the tessellated vertex coordinates). `triangles` and `outline` hold
/// vertex indices and `circles` the CAD's exact circles: those stay exact.
const MESH_COMPUTED: &str = "positions";

/// Whether `place` (as [`json_difference`] builds it from the top, which
/// is `""`) is one mesh of the file's top-level `meshes`: `.meshes[<n>]`.
fn is_mesh(place: &str) -> bool {
    place
        .strip_prefix(".meshes[")
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
}

/// Compare two station files as JSON: equal structure and text, numbers
/// exactly, except numbers under a mesh's `positions`, which may differ
/// by [`MESH_TOL_MM`]. The first difference, with where it is.
fn json_difference(a: &Json, b: &Json, place: &str, loose: bool) -> Option<String> {
    match (a, b) {
        (Json::Num(x), Json::Num(y)) => {
            let ok = if loose {
                (x - y).abs() <= MESH_TOL_MM
            } else {
                x.to_bits() == y.to_bits()
            };
            (!ok).then(|| format!("{place}: {x:?} against {y:?}"))
        }
        (Json::Arr(x), Json::Arr(y)) => {
            if x.len() != y.len() {
                return Some(format!("{place}: {} items against {}", x.len(), y.len()));
            }
            x.iter()
                .zip(y)
                .enumerate()
                .find_map(|(i, (p, q))| json_difference(p, q, &format!("{place}[{i}]"), loose))
        }
        (Json::Obj(x), Json::Obj(y)) => {
            let keys = |o: &[(String, Json)]| o.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>();
            if keys(x) != keys(y) {
                return Some(format!("{place}: keys {:?} against {:?}", keys(x), keys(y)));
            }
            let mesh = is_mesh(place);
            x.iter().zip(y).find_map(|((k, p), (_, q))| {
                let computed = loose || (mesh && k == MESH_COMPUTED);
                json_difference(p, q, &format!("{place}.{k}"), computed)
            })
        }
        _ if a == b => None,
        _ => Some(format!("{place}: values of different kinds or text")),
    }
}

/// Hold `text` to the committed file at `path` (N10's rule above), or write
/// it with `OPENSTATION_BLESS=1`.
fn compare_or_bless(path: &Path, text: &str) {
    if std::env::var("OPENSTATION_BLESS").is_ok_and(|v| v == "1") {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        eprintln!("blessed {}", path.display());
        return;
    }
    let committed = std::fs::read_to_string(path).unwrap_or_else(|e| {
        panic!(
            "{} cannot be read ({e}); write it with OPENSTATION_BLESS=1",
            path.display()
        )
    });
    if committed.as_bytes() == text.as_bytes() {
        return;
    }
    let first = committed
        .lines()
        .zip(text.lines())
        .enumerate()
        .find(|(_, (a, b))| a != b)
        .map_or_else(
            || "the files differ in length".to_owned(),
            |(i, (a, b))| {
                let clip = |s: &str| s.chars().take(160).collect::<String>();
                format!(
                    "first differing line {}:\n  committed: {}\n  built:     {}",
                    i + 1,
                    clip(a),
                    clip(b)
                )
            },
        );
    let (Ok(a), Ok(b)) = (jsonio::parse(&committed), jsonio::parse(text)) else {
        panic!("{} differs from its builder; {first}", path.display());
    };
    match json_difference(&a, &b, "", false) {
        None => eprintln!(
            "note: {}: mesh rounding differs on this platform (within {MESH_TOL_MM} mm); \
             everything else is exact",
            path.display()
        ),
        Some(d) => panic!(
            "{} differs from its builder at {d}; {first}\n(re-bless with OPENSTATION_BLESS=1 \
             only for an intended change, with a note in the commit)",
            path.display()
        ),
    }
}

#[test]
fn northstar_station_files_match_their_builders() {
    let full = samples::plasmacut_01().unwrap();
    compare_or_bless(
        &plasmacut("station.ostation"),
        &archive::save_text(&full).unwrap(),
    );
    let bare = samples::plasmacut_01_bare().unwrap();
    compare_or_bless(
        &plasmacut("bare.ostation"),
        &archive::save_text(&bare).unwrap(),
    );
    // The committed file opens as the station the builder made: the same
    // program text, the same choice of what runs, the same signals and
    // scripted inputs.
    let opened = archive::load_file(&plasmacut("station.ostation")).unwrap();
    assert_eq!(
        opened.rapid.as_ref().map(|c| c.text.as_str()),
        full.rapid.as_ref().map(|c| c.text.as_str())
    );
    assert_eq!(opened.program.runs, program::RunsFrom::Code);
    assert_eq!(opened.io.signals.len(), 2);
    assert_eq!(opened.io.rules.len(), 2);
    let bare_opened = archive::load_file(&plasmacut("bare.ostation")).unwrap();
    assert!(
        bare_opened.rapid.is_none(),
        "the bare station has no program"
    );
    assert_eq!(bare_opened.io.rules.len(), 2);
    // The comparison itself can fail: a changed number outside a mesh is a
    // difference, however small.
    let text = archive::save_text(&full).unwrap();
    let a = jsonio::parse(&text).unwrap();
    let moved = text.replacen("\"robotware\":\"6.10.01\"", "\"robotware\":\"6.10.02\"", 1);
    assert_ne!(moved, text, "the station file names its RobotWare");
    let b = jsonio::parse(&moved).unwrap();
    assert!(json_difference(&a, &b, "", false).is_some());
    // N10's fallback runs: a mesh coordinate moved by far less than the
    // tolerance is no difference, one moved by more is.
    let nudged = |key: &str, by: f64| {
        let mut b = a.clone();
        let n = mesh_number(&mut b, key).unwrap_or_else(|| panic!("a mesh with {key}"));
        *n += by;
        b
    };
    let d = json_difference(&a, &nudged("positions", 1e-6), "", false);
    assert!(d.is_none(), "{d:?}");
    let d = json_difference(&a, &nudged("positions", 1e-3), "", false);
    assert!(
        d.as_deref()
            .is_some_and(|d| d.starts_with(".meshes[") && d.contains(".positions[")),
        "{d:?}"
    );
    // The mesh's other numbers stay exact.
    assert!(json_difference(&a, &nudged("triangles", 1e-6), "", false).is_some());
    assert!(is_mesh(".meshes[0]") && is_mesh(".meshes[12]"));
    assert!(!is_mesh("meshes[0]") && !is_mesh(".meshes[0].x") && !is_mesh(".meshes[]"));
}

/// The first number under `key` of the first mesh of the file's `meshes`
/// that has one.
fn mesh_number<'a>(file: &'a mut Json, key: &str) -> Option<&'a mut f64> {
    let Json::Obj(top) = file else { return None };
    let (_, Json::Arr(meshes)) = top.iter_mut().find(|(k, _)| k == "meshes")? else {
        return None;
    };
    meshes.iter_mut().find_map(|m| {
        let Json::Obj(fields) = m else { return None };
        let (_, Json::Arr(nums)) = fields.iter_mut().find(|(k, _)| k == key)? else {
            return None;
        };
        nums.iter_mut().find_map(|v| match v {
            Json::Num(x) => Some(x),
            _ => None,
        })
    })
}

// ---- What the builders took -----------------------------------------------------

#[test]
fn northstar_builders_report_what_code_to_station_took() {
    let built = samples::plasmacut_01_built().unwrap();
    let (_, took) = built
        .said
        .iter()
        .find(|(c, _)| c.name == "rapid.write")
        .unwrap();
    for part in [
        "6 path(s), 24 move(s)",
        "targets 24 added",
        "work objects 1 added",
        "Robot tool: tTorch",
    ] {
        assert!(took.message.contains(part), "{part}: {}", took.message);
    }
    let paths: Vec<(&str, usize)> = built
        .state
        .program
        .paths
        .iter()
        .map(|p| (p.name.as_str(), p.rows.len()))
        .collect();
    for hole in ["Hole1", "Hole2", "Hole3", "Hole4"] {
        assert!(paths.contains(&(hole, 6)), "{paths:?}");
    }
    // The torch's routines hold no move: empty paths the holes call.
    assert!(paths.contains(&("TorchOn", 0)), "{paths:?}");
    assert!(paths.contains(&("TorchOff", 0)), "{paths:?}");
    // PickAndPlace-01's program on an IRB 1200 station.
    let mut app = AppAutomation::default();
    engine(
        &mut app,
        &Call::new("station.new")
            .with("name", "PickAndPlace-01")
            .with("robot", "irb1200-7-0.7")
            .with("robotware", "6.10.01"),
    );
    let took = engine(
        &mut app,
        &Call::new("rapid.write").with("text", samples::PICKPLACE01_MOD),
    );
    for part in [
        "3 path(s), 6 move(s)",
        "targets 4 added",
        "work objects 2 added",
        "Robot tool: tGripper",
    ] {
        assert!(took.message.contains(part), "{part}: {}", took.message);
    }
}

#[test]
fn northstar_programs_check_clean_for_6_10_01() {
    let mut plasma = AppAutomation::new(samples::plasmacut_01().unwrap());
    assert_eq!(plasma.state.program.robotware, "6.10.01");
    assert_eq!(plasma.state.program.runs, program::RunsFrom::Code);
    let checked = engine(&mut plasma, &Call::new("program.check"));
    assert_eq!(checked.message, "builds (0 notes)", "{:?}", checked.rows);
    assert!(checked.rows.is_empty(), "{:?}", checked.rows);
    // The text checked is the module as written, not the paths' text.
    // (Code to Station keeps the text but not its last line break.)
    assert_eq!(
        program::station_source(&plasma.state).unwrap().trim_end(),
        samples::PLASMACUT01_MOD.replace("\r\n", "\n").trim_end()
    );
    let mut pick = AppAutomation::default();
    for call in [
        Call::new("station.new")
            .with("name", "PickAndPlace-01")
            .with("robot", "irb1200-7-0.7")
            .with("robotware", "6.10.01"),
        Call::new("rapid.write").with("text", samples::PICKPLACE01_MOD),
        Call::new("program.runs").with("from", "code"),
    ] {
        engine(&mut pick, &call);
    }
    let checked = engine(&mut pick, &Call::new("program.check"));
    assert_eq!(checked.message, "builds (0 notes)", "{:?}", checked.rows);
    assert!(checked.rows.is_empty(), "{:?}", checked.rows);
}

// ---- PlasmaCut-01's targets ----------------------------------------------------------

#[test]
fn plasmacut_pierce_targets_are_cad_hole_centres_bit_for_bit() {
    // The committed station, as a user opens it.
    let mut app = AppAutomation::default();
    app.load_station(&plasmacut("station.ostation")).unwrap();
    let state = &app.state;
    let plate = state.object_by_name(samples::PLASMA_PLATE).unwrap();
    let pose = state.station.world_pose(plate).unwrap();
    let mesh = state.station.object(plate).unwrap().mesh.unwrap();
    // Every coordinate is a whole number of millimetres: work object
    // (1200, -400, 700) plus robtarget (310, 355, 10) is plate corner
    // (1450, -100, 700) plus hole (60, 55, 10), exactly, in f64.
    let centres = [
        ("pH1", [1510.0, -45.0, 710.0]),
        ("pH2", [1600.0, -50.0, 710.0]),
        ("pH3", [1690.0, -45.0, 710.0]),
        ("pH4", [1600.0, 50.0, 710.0]),
    ];
    for (name, want) in centres {
        let t = state.target_by_name(name).unwrap();
        let tp = state.station.target_world_pose(t).unwrap();
        assert_eq!(tp.translation.to_array(), want, "{name}");
        // The top rim of the hole under it, from the CAD circles in world.
        let top = state
            .station
            .circles(mesh)
            .iter()
            .map(|c| pose.transform_point(c.centre))
            .filter(|c| (c.x - want[0]).abs() < 1.0 && (c.y - want[1]).abs() < 1.0)
            .max_by(|a, b| a.z.total_cmp(&b.z))
            .unwrap();
        assert_eq!(tp.translation.to_array(), top.to_array(), "{name}");
        let tool_z = tp.rotation * DVec3::Z;
        assert!(
            (tool_z.dot(DVec3::Z) + 1.0).abs() <= 1e-12,
            "{name}: {tool_z}"
        );
    }
    // The same check through the expectations' checker (check 7), and its
    // refusal of a target that is not on a centre.
    let exp = |target: &str| Expectations {
        pierce: Some(vec![PierceExpect {
            target: target.to_owned(),
            part: samples::PLASMA_PLATE.to_owned(),
        }]),
        ..Expectations::default()
    };
    let facts = RunFacts::default();
    for (name, _) in centres {
        let found = expect::check(&facts, state, &exp(name));
        assert!(found.is_empty(), "{name}: {found:#?}");
    }
    assert_eq!(expect::check(&facts, state, &exp("pH1E0")).len(), 1);
}

#[test]
fn plasmacut_run_meets_its_expected_json() {
    // The headless run of run.oscmd, in this process: open the committed
    // station, simulate, check the run against the committed expectations.
    let mut app = AppAutomation::default();
    engine(
        &mut app,
        &Call::new("open").with("path", plasmacut("station.ostation").display()),
    );
    engine(&mut app, &Call::new("simulate"));
    let expected = plasmacut("expected.json");
    let said = engine(
        &mut app,
        &Call::new("sim.expect").with("path", expected.display()),
    );
    assert!(said.message.contains("(9 check(s))"), "{}", said.message);
    // The same file against a run it does not describe fails: a run that
    // stops before its first cut (the arc never answers).
    app.state.io.rules.clear();
    engine(
        &mut app,
        &Call::new("simulate").with("allow_failure", "true"),
    );
    let mut ctx = Ctx {
        app: &mut app,
        settings: None,
    };
    let err = api::run(
        &mut ctx,
        &Call::new("sim.expect").with("path", expected.display()),
    )
    .unwrap_err();
    for what in ["error:", "final pose", "I/O event 2", "cut around pH1"] {
        assert!(err.message.contains(what), "{what}: {}", err.message);
    }
}

/// The configuration of each robtarget a module declares, by name.
fn robtarget_confs(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("CONST robtarget ")?;
            let (name, value) = rest.split_once(":=")?;
            // [[x, y, z], [q1, q2, q3, q4], [cf1, cf4, cf6, cfx], [...]]
            let groups: Vec<&str> = value.split('[').filter(|g| !g.trim().is_empty()).collect();
            let conf: String = groups
                .get(2)?
                .split(']')
                .next()?
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            Some((name.trim().to_owned(), conf))
        })
        .collect()
}

#[test]
fn plasmacut_confs_equal_the_reach_check_walk() {
    let state = samples::plasmacut_01().unwrap();
    // Code to Station pins a code configuration only where the station's
    // walk would write another one: none is pinned, so every one the module
    // writes is the walk's own.
    assert!(state.program.confs.is_empty(), "{:?}", state.program.confs);
    let written = robtarget_confs(samples::PLASMACUT01_MOD);
    assert_eq!(written.len(), 24);
    let generated =
        program::generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap();
    let walked = robtarget_confs(&generated);
    assert_eq!(walked.len(), 24);
    for (name, conf) in &written {
        let theirs = walked.iter().find(|(n, _)| n == name).map(|(_, c)| c);
        assert_eq!(theirs, Some(conf), "{name}");
    }
    // And the walk from the station's start joints reaches every move as
    // planned.
    let report = openstation_app::reach::check_station(&state, None).unwrap();
    assert!(report.is_clean(), "{}", report.summary());
    assert_eq!(report.rows.len(), 24);
}
