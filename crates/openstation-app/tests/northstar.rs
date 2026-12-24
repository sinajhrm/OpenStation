//! The north-star demos as files and PlasmaCut-01 run headless (scenario
//! SC-M4-01): the station files are what the builders save, the builders
//! take the programs into the station as Code to Station reports, both
//! programs check clean for RobotWare 6.10.01, the pierce targets stand bit
//! for bit on the CAD hole centres, and the programs' configurations are
//! those of the station's own reach walk. PlasmaCut-01's run meets every
//! check of its expectations, matches its golden log and report, repeats
//! byte for byte when opened again on the same application, in an
//! application of its own and in a separate process
//! (`--script run.oscmd`), and its two failure variants (the arc answers
//! late once, or never on hole 3) retry once and stop with the timeout's
//! error. PickAndPlace-01 on the IRB 1200 runs headless too (scenario
//! SC-M4-04): its station files are what its builders save, the same bytes
//! build after build; its configurations are the reach walk's; its run
//! meets its expectations (the first wait times out once, one RETRY, the
//! interrupt's TRAP writes its line once, during the transfer), matches
//! its golden log and report, repeats byte for byte, and keeps its I/O order
//! at 25, 50, 75 and 100 % speed.
//!
//! Both demos run through the window's controller host too (scenario
//! SC-M4-05): pumped at real-time pace with irregular frames and a stall,
//! at 100 % and at 50 %, and with the speed override changed to 50 % in the
//! middle of the run, their execution logs are the headless runs' byte for
//! byte (the change replayed headless at the same virtual time); moves take
//! longer at 50 % while waits and the cell's reactions do not; the joints
//! the host publishes at every frame are the logged trajectory's at that
//! time; and the signal values it publishes (the I/O tab's live column)
//! show each scripted input when the run's virtual time reaches it. In a
//! window without a display the developer flags' live run goes through the
//! Controller tab's slider and Start and writes the headless log, a path's
//! own run takes the Run tab's speed override, the status bar says where
//! the controller is in the tab's words while the Command line keeps the
//! engine's sentence, and the I/O tab shows the live values and sets a
//! signal by hand (`io.force`).
//!
//! The golden log and report (`golden/`) are held by the workspace's one
//! golden helper (`fuzzkit::golden`): exactly on the machine that wrote
//! them in a debug build, closely everywhere else, since a move's times
//! pass through the platform's math library. Every other comparison of two
//! runs here is between runs of the same test, so it is exact on every
//! system. The golden files are written only with `OPENSTATION_BLESS=1`, on
//! the machine that wrote them (docs/decisions.md, package M4-d2).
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
use controller_api::{
    ControllerError, ErrorKind, ExecState, RobotController, RunMode, StartMode, StopCause,
};
use fuzzkit::golden;
use glam::DVec3;
use openstation_app::api::{self, Call, Ctx, Outcome};
use openstation_app::archive;
use openstation_app::controller_host::{HostCmd, HostCore};
use openstation_app::expect::{self, Expectations, IoFact, PierceExpect, RunFacts};
use openstation_app::hook::AppAutomation;
use openstation_app::i18n::{WorkText as W, tw};
use openstation_app::jsonio::{self, Json};
use openstation_app::program;
use openstation_app::samples::{self, Variant};
use openstation_app::ui::testkit::Headless;
use openstation_app::ui::{LiveRunFlags, Startup};
use openstation_app::vcbuild;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use virtual_controller::controller::{Pace, VirtualController};
use virtual_controller::exec::RunReport;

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
    // Code to station takes the module statement by statement (package
    // M5-a3): the torch routines' statements are code rows now (three in
    // TorchOn, two in TorchOff; the handler's two are in its section).
    for part in [
        "6 path(s), 24 move(s), 5 code row(s)",
        "targets 24 added",
        "work objects 1 added",
        "Robot tool: tTorch",
    ] {
        assert!(took.message.contains(part), "{part}: {}", took.message);
    }
    let program = &built.state.program;
    let paths: Vec<(&str, usize, usize)> = program
        .paths
        .iter()
        .map(|p| (p.name.as_str(), p.rows.len(), p.instructions.len()))
        .collect();
    for hole in ["Hole1", "Hole2", "Hole3", "Hole4"] {
        assert!(paths.contains(&(hole, 6, 0)), "{paths:?}");
    }
    // The torch's routines hold no move: their statements, as written.
    assert!(paths.contains(&("TorchOn", 0, 3)), "{paths:?}");
    assert!(paths.contains(&("TorchOff", 0, 2)), "{paths:?}");
    let torch_on = &program.paths[program.path_index("TorchOn").unwrap()];
    assert_eq!(torch_on.error.as_ref().map(|h| h.steps.len()), Some(2));
    // main as written; the station writes the original back as the same
    // syntax tree.
    assert!(program.explicit_main().is_some());
    let rw = rapid_core::target::Target::parse("6.10.01").unwrap();
    let same = |state: &openstation_app::state::AppState, original: &str| {
        let text =
            program::generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap();
        assert!(
            rapid_core::ast::normalize::normalized(&text, Some(&rw))
                == rapid_core::ast::normalize::normalized(original, Some(&rw)),
            "{text}"
        );
    };
    same(&built.state, samples::PLASMACUT01_MOD);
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
    // Its trap routine is a path too, its main is kept as written: four in
    // main, two each in Pick and Place, six in WaitForPart, one in the trap.
    for part in [
        "4 path(s), 6 move(s), 15 code row(s)",
        "targets 4 added",
        "work objects 2 added",
        "Robot tool: tGripper",
    ] {
        assert!(took.message.contains(part), "{part}: {}", took.message);
    }
    let program = &app.state.program;
    let trap = &program.paths[program.path_index("trSensor").unwrap()];
    assert_eq!(trap.kind, program::PathKind::Trap);
    same(&app.state, samples::PICKPLACE01_MOD);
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

// ---- PlasmaCut-01 headless, complete ---------------------------------------------

/// A file of a PlasmaCut-01 failure variant: `variants/<name>.<ext>`.
fn variant_file(variant: Variant, ext: &str) -> PathBuf {
    plasmacut("variants").join(format!("{}.{ext}", variant.name()))
}

/// The folder of PlasmaCut-01's golden log and report.
fn golden_dir() -> PathBuf {
    plasmacut("golden")
}

/// A fresh, empty folder for one test.
fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openstation-northstar-{test}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// One headless run: the application after it, what `simulate` said, and
/// the log and report it wrote.
struct Run {
    app: AppAutomation,
    said: String,
    log: String,
    report: String,
}

impl Run {
    fn facts(&self) -> RunFacts {
        RunFacts::from_app(&self.app).unwrap()
    }
}

/// Open `station` and simulate it, writing the log and the report into
/// `dir` as `<name>.log` and `<name>.json`. Every compared run starts this
/// way: a fresh open puts the robot at the joints the file saved, and
/// `simulate` leaves it at the run's end.
fn run_station_file(station: &Path, dir: &Path, name: &str, allow_failure: bool) -> Run {
    let mut app = AppAutomation::default();
    let (said, log, report) = open_and_simulate(&mut app, station, dir, name, allow_failure);
    Run {
        app,
        said,
        log,
        report,
    }
}

/// `open` then `simulate` on an application that may already have run:
/// what `simulate` said, and the log and the report it wrote into `dir` as
/// `<name>.log` and `<name>.json`. The window's runs go this way (open,
/// simulate, open, simulate on one application), so `open` has to put back
/// the saved start joints and the I/O and its rules' state (their `nth=` and
/// `from=` counts) of the file it opens.
fn open_and_simulate(
    app: &mut AppAutomation,
    station: &Path,
    dir: &Path,
    name: &str,
    allow_failure: bool,
) -> (String, String, String) {
    engine(app, &Call::new("open").with("path", station.display()));
    let log = dir.join(format!("{name}.log"));
    let report = dir.join(format!("{name}.json"));
    let call = Call::new("simulate")
        .with("log", log.display())
        .with("report", report.display());
    let call = if allow_failure {
        call.with("allow_failure", "true")
    } else {
        call
    };
    let said = engine(app, &call).message;
    (
        said,
        std::fs::read_to_string(&log).unwrap(),
        std::fs::read_to_string(&report).unwrap(),
    )
}

/// The commands of a committed script with `simulate`'s files moved into
/// `dir` (same file names). With `absolute`, the paths `open` and
/// `sim.expect` read are taken from the repository's root, for a run in
/// this process; without, they stay as written, for a program started in
/// the repository's root.
fn script_calls(script: &Path, dir: &Path, absolute: bool) -> Vec<Call> {
    let text = std::fs::read_to_string(script).unwrap();
    let calls: Vec<Call> = api::parse_script(&text)
        .unwrap()
        .into_iter()
        .map(|(_, call)| call)
        .collect();
    assert_eq!(
        calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["open", "simulate", "sim.expect"],
        "{}",
        script.display()
    );
    calls
        .into_iter()
        .map(|mut call| {
            for (key, value) in &mut call.args {
                let moved = match (call.name.as_str(), key.as_str()) {
                    ("simulate", "log" | "report") => {
                        let name = Path::new(value.as_str()).file_name().unwrap();
                        Some(dir.join(name))
                    }
                    ("open" | "sim.expect", "path") if absolute => Some(repo().join(&*value)),
                    _ => None,
                };
                if let Some(path) = moved {
                    *value = path.display().to_string();
                }
            }
            call
        })
        .collect()
}

/// What a script run in this process did: its run, and what `sim.expect`
/// said.
fn run_script_here(script: &Path, dir: &Path) -> (Run, String) {
    let calls = script_calls(script, dir, true);
    let mut app = AppAutomation::default();
    let said: Vec<String> = calls.iter().map(|c| engine(&mut app, c).message).collect();
    let simulate = &calls[1];
    let read = |key: &str| std::fs::read_to_string(simulate.get(key).unwrap()).unwrap();
    let run = Run {
        said: said[1].clone(),
        log: read("log"),
        report: read("report"),
        app,
    };
    (run, said[2].clone())
}

/// The program, started in the repository's root with `--script` on a copy
/// of a committed script whose `simulate` files go into `dir`, in a
/// temporary profile of its own (settings, home and local folders inside
/// `dir`, keys in memory): nothing of this computer's settings is read or
/// written. Returns (exit code, stdout, stderr) and the copy's calls.
fn run_script_in_child(script: &Path, dir: &Path) -> ((Option<i32>, String, String), Vec<Call>) {
    let calls = script_calls(script, dir, false);
    let copy = dir.join("script.oscmd");
    let text: String = calls.iter().map(|c| c.to_text() + "\n").collect();
    std::fs::write(&copy, text).unwrap();
    let profile = dir.join("profile");
    let home = profile.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_openstation-app"))
        .arg("--script")
        .arg(&copy)
        .current_dir(repo())
        .env("APPDATA", &profile)
        .env("LOCALAPPDATA", profile.join("local"))
        .env("XDG_CONFIG_HOME", &profile)
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("OPENSTATION_SECRET_STORE", "memory")
        .output()
        .unwrap();
    (
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        ),
        calls,
    )
}

/// One line of a canonical execution log:
/// `{seconds}.{micros:06} {seq} {kind} {routine} {where}[ {text}]`.
#[derive(Debug)]
struct Record {
    time: String,
    kind: String,
    routine: String,
    place: String,
    text: String,
}

fn records(log: &str) -> Vec<Record> {
    log.lines()
        .enumerate()
        .map(|(i, line)| {
            let mut parts = line.splitn(6, ' ');
            let mut next = || parts.next().unwrap_or_default().to_owned();
            let time = next();
            let seq = next();
            assert_eq!(seq, (i + 1).to_string(), "line {}: {line}", i + 1);
            Record {
                time,
                kind: next(),
                routine: next(),
                place: next(),
                text: next(),
            }
        })
        .collect()
}

/// Seconds as the canonical log prints them (integer microseconds).
fn log_time(t: f64) -> String {
    let us = virtual_controller::execlog::micros_of(t);
    format!("{}.{:06}", us / 1_000_000, us % 1_000_000)
}

/// Where the first statement of PlasmaCut01.mod that reads `statement`
/// (after its indentation) is, as the log writes a place:
/// `PlasmaCut01:<line>:<column>`.
fn place_of(statement: &str) -> String {
    place_in(samples::PLASMACUT01_MOD, "PlasmaCut01", statement)
}

/// Where the first statement of the module `text` (named `module`) that
/// reads `statement` (after its indentation) is, as the log writes a place:
/// `<module>:<line>:<column>`.
fn place_in(text: &str, module: &str, statement: &str) -> String {
    text.lines()
        .enumerate()
        .find_map(|(i, line)| {
            let col = line.find(statement)?;
            line[..col]
                .chars()
                .all(char::is_whitespace)
                .then(|| format!("{module}:{}:{}", i + 1, col + 1))
        })
        .unwrap_or_else(|| panic!("{module}.mod has no statement {statement}"))
}

/// The golden form of a run report (`simulate report=`): one member per
/// line (one I/O change per line), every number written with its point or
/// exponent, and without `log_sha256`. A number with a point is held within
/// the close tolerance on a machine that did not write the file, where a
/// last bit can turn a whole number into one with a point (an axis at
/// 0 against 1e-18 rad); and a hash cannot be held closely, so the golden
/// report leaves it out. The log it hashes is golden itself (`run.log`).
fn report_golden_text(report: &str) -> String {
    fn key(k: &str) -> String {
        jsonio::write(&Json::Str(k.to_owned())).unwrap()
    }
    fn inline(v: &Json) -> String {
        match v {
            Json::Num(n) => format!("{n:?}"),
            Json::Arr(items) => format!(
                "[{}]",
                items.iter().map(inline).collect::<Vec<_>>().join(", ")
            ),
            Json::Obj(members) => format!(
                "{{{}}}",
                members
                    .iter()
                    .map(|(k, v)| format!("{}: {}", key(k), inline(v)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            other => jsonio::write(other).unwrap(),
        }
    }
    let Json::Obj(members) = jsonio::parse(report).unwrap() else {
        panic!("a run report is an object: {report}");
    };
    let kept: Vec<&(String, Json)> = members.iter().filter(|(k, _)| k != "log_sha256").collect();
    let mut out = String::from("{\n");
    for (i, (k, v)) in kept.iter().enumerate() {
        let comma = if i + 1 < kept.len() { "," } else { "" };
        match v {
            Json::Arr(items) if items.iter().any(|x| matches!(x, Json::Obj(_))) => {
                out.push_str(&format!("  {}: [\n", key(k)));
                for (j, item) in items.iter().enumerate() {
                    let c = if j + 1 < items.len() { "," } else { "" };
                    out.push_str(&format!("    {}{c}\n", inline(item)));
                }
                out.push_str(&format!("  ]{comma}\n"));
            }
            _ => out.push_str(&format!("  {}: {}{comma}\n", key(k), inline(v))),
        }
    }
    out.push_str("}\n");
    out
}

/// The final joints (rad) a run report holds.
fn report_joints(report: &Json) -> Vec<f64> {
    report
        .get("final_joints_rad")
        .and_then(Json::arr)
        .unwrap()
        .iter()
        .map(|j| j.num().unwrap())
        .collect()
}

/// (signal, value, source) of an I/O trace.
fn trace_shape(io: &[IoFact]) -> Vec<(String, f64, String)> {
    io.iter()
        .map(|e| (e.signal.clone(), e.value, e.source.clone()))
        .collect()
}

#[test]
fn sc_m4_01_plasmacut_runs_headless_with_every_assertion() {
    let dir = scratch("headless");
    let station = plasmacut("station.ostation");
    let first = run_station_file(&station, &dir, "first", false);
    assert!(
        first.said.starts_with("ran main: 15.8 s of robot time"),
        "{}",
        first.said
    );

    // Checks 1 to 7 of the brief, through the committed expectations: the
    // build, no error, the final pose and configuration, the 16 I/O events
    // in order with their rules' delays, the cycle time against its bound
    // and its nominal time, the log's texts, the cuts on the CAD rims from
    // the joints, the pierce targets on the CAD centres bit for bit.
    let exp = Expectations::load(&plasmacut("expected.json")).unwrap();
    assert_eq!(exp.checks(), expect::CHECK_KEYS.to_vec());
    let cycle = exp.cycle.clone().unwrap();
    let (Some(lower), Some(nominal)) = (cycle.lower_bound_s, cycle.nominal_s) else {
        panic!("expected.json holds the cycle's bound and its nominal time: {cycle:?}");
    };
    assert!(lower < nominal);
    assert_eq!(exp.io.as_ref().map(Vec::len), Some(16));
    let facts = first.facts();
    let findings = expect::check(&facts, &first.app.state, &exp);
    assert!(findings.is_empty(), "{findings:#?}");
    // The nominal time is this run's (written to the microsecond from the
    // first verified run), within what another machine may differ by.
    assert!(
        (facts.cycle_time_s - nominal).abs() <= golden::CLOSE_ABS + golden::CLOSE_REL * nominal,
        "{} against {nominal}",
        facts.cycle_time_s
    );

    // The log file is the run's canonical log, and it holds every kind of
    // record the demo makes, in the order the program makes them.
    assert_eq!(
        Some(first.log.as_str()),
        first.app.last_exec_log_text().as_deref()
    );
    let recs = records(&first.log);
    let kinds = |kind: &str| recs.iter().filter(|r| r.kind == kind).collect::<Vec<_>>();
    assert_eq!(recs.first().map(|r| r.kind.as_str()), Some("start"));
    let end = recs.last().unwrap();
    assert_eq!(end.kind, "end");
    assert!(end.text.contains("cycle time"), "{end:?}");
    assert_eq!(end.time, log_time(facts.cycle_time_s));
    // Six moves per hole, each with its duration.
    let moves = kinds("move");
    assert_eq!(moves.len(), 24, "{moves:#?}");
    assert!(
        moves.iter().all(|r| r.text.contains(" s (t=")),
        "{moves:#?}"
    );
    // Every signal change, with its source, at its time, in the trace's
    // order.
    let io = kinds("io");
    assert_eq!(io.len(), facts.io.len());
    for (r, e) in io.iter().zip(&facts.io) {
        assert_eq!(r.time, log_time(e.t_s), "{r:?}");
        assert!(r.text.contains(&e.signal), "{r:?}");
        let by_rule = r.text.starts_with("Input ") && r.text.contains("(rule ");
        assert_eq!(by_rule, e.source == "rule", "{r:?}");
    }
    // The end of every wait for the arc, and no error.
    assert_eq!(kinds("wait").len(), 8);
    assert!(kinds("error").is_empty(), "{:#?}", kinds("error"));

    // The golden log and report.
    golden::compare_or_bless(&golden_dir().join("run.log"), &first.log);
    golden::compare_or_bless(
        &golden_dir().join("report.json"),
        &report_golden_text(&first.report),
    );
    // The final joints against the golden report's: within 1e-9 rad on
    // every system (the pose check above holds the posture itself).
    let golden_report =
        jsonio::parse(&golden::read_golden(&golden_dir().join("report.json"))).unwrap();
    let golden_joints = report_joints(&golden_report);
    assert_eq!(golden_joints.len(), 6);
    for (g, j) in golden_joints.iter().zip(facts.final_joints_rad.unwrap()) {
        assert!((g - j).abs() <= 1e-9, "{golden_joints:?} against {j}");
    }

    // Two runs give the same bytes: the log, the report (with the log's
    // hash) and the final joints, bit for bit. The second one opens the file
    // again on the application that has just simulated (open, simulate,
    // open, simulate, as in the window), so `open` must put back the start
    // joints the file saved and the I/O and its rules' state; and a third
    // run in an application of its own gives them too.
    let mut app = first.app;
    let (said, log, report) = open_and_simulate(&mut app, &station, &dir, "second", false);
    // (What `simulate` says holds the collision check's wall time and the
    // files' names: only its first part is the run's.)
    let robot_time = |said: &str| said.split(';').next().unwrap_or_default().to_owned();
    assert_eq!(robot_time(&said), robot_time(&first.said));
    assert_eq!(first.log.as_bytes(), log.as_bytes());
    assert_eq!(first.report.as_bytes(), report.as_bytes());
    let again = RunFacts::from_app(&app).unwrap();
    assert_eq!(facts.final_joints_rad, again.final_joints_rad);
    let third = run_station_file(&station, &dir, "third", false);
    assert_eq!(first.log.as_bytes(), third.log.as_bytes());
    assert_eq!(first.report.as_bytes(), third.report.as_bytes());
    assert_eq!(facts.final_joints_rad, third.facts().final_joints_rad);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn northstar_cli_log_equals_in_process_log() {
    let dir = scratch("cli");
    let here = run_station_file(&plasmacut("station.ostation"), &dir, "here", false);
    let ((code, stdout, stderr), calls) = run_script_in_child(&plasmacut("run.oscmd"), &dir);
    assert_eq!(code, Some(0), "stdout:\n{stdout}\nstderr:\n{stderr}");
    // The script ends with sim.expect, which met every check.
    assert!(
        stdout.contains(
            "the run of main meets e2e/northstar/plasmacut-01/expected.json: robotware, error, \
             final, io, rule_delays, cycle, log, rims, pierce (9 check(s))"
        ),
        "stdout:\n{stdout}"
    );
    // The separate process wrote the same log and report, byte for byte.
    let read = |key: &str| std::fs::read_to_string(calls[1].get(key).unwrap()).unwrap();
    assert_eq!(read("log").as_bytes(), here.log.as_bytes());
    assert_eq!(read("report").as_bytes(), here.report.as_bytes());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sc_m4_01_plasmacut_arc_retry_variant() {
    let dir = scratch("arc-retry");
    let nominal = run_station_file(&plasmacut("station.ostation"), &dir, "nominal", false);
    // The variant's script, run in this process: open, simulate, sim.expect.
    let (retry, checked) = run_script_here(&variant_file(Variant::ArcRetry, "oscmd"), &dir);
    assert!(
        checked.contains("meets") && checked.contains("arc-retry.expected.json"),
        "{checked}"
    );
    let (n, r) = (nominal.facts(), retry.facts());
    assert_eq!(r.error, None);

    // The trace: the nominal one with the handler's two changes and the
    // late arc in hole 3. Hole 3's strike (the 9th change) gets no arc; 2 s
    // later the wait times out and the handler switches the torch off, 0.5 s
    // later on again, and the arc answers 0.3 s after that.
    assert_eq!(r.io.len(), n.io.len() + 2);
    // Up to hole 3's strike the nominal run's changes at their times (the
    // scripted inputs that make them have other numbers).
    assert_eq!(trace_shape(&r.io[..9]), trace_shape(&n.io[..9]));
    for (a, b) in r.io[..9].iter().zip(&n.io[..9]) {
        assert_eq!(a.t_s, b.t_s, "{a:?} against {b:?}");
    }
    let (strike, off, again, arc) = (&r.io[8], &r.io[9], &r.io[10], &r.io[11]);
    assert_eq!(
        trace_shape(&r.io[8..12]),
        [
            ("doTorchOn".to_owned(), 1.0, "program".to_owned()),
            ("doTorchOn".to_owned(), 0.0, "program".to_owned()),
            ("doTorchOn".to_owned(), 1.0, "program".to_owned()),
            ("diArcOk".to_owned(), 1.0, "rule".to_owned()),
        ]
    );
    for (later, earlier, gap) in [(off, strike, 2.0), (again, off, 0.5), (arc, again, 0.3)] {
        assert!(
            (later.t_s - earlier.t_s - gap).abs() <= 1e-9,
            "{earlier:?} then {later:?}"
        );
    }
    // From there on the nominal run's changes, 2.5 s later.
    assert_eq!(trace_shape(&r.io[12..]), trace_shape(&n.io[10..]));
    for (a, b) in r.io[12..].iter().zip(&n.io[10..]) {
        assert!((a.t_s - b.t_s - 2.5).abs() <= 1e-9, "{a:?} against {b:?}");
    }

    // The motion is the nominal one, and the robot stands still while the
    // handler runs: the cycle is 2 s of timeout and 0.5 s of re-strike
    // longer, the same moves take the same time, the run ends in the same
    // joints.
    assert!(
        (r.cycle_time_s - (n.cycle_time_s + 2.0 + 0.5)).abs() <= 1e-6,
        "{} against {}",
        r.cycle_time_s,
        n.cycle_time_s
    );
    let moves = |f: &RunFacts| {
        f.motion
            .as_ref()
            .unwrap()
            .marks
            .iter()
            .filter(|m| m.text.starts_with("Move"))
            .map(|m| (m.text.clone(), m.t_end - m.t_start))
            .collect::<Vec<_>>()
    };
    let (n_moves, r_moves) = (moves(&n), moves(&r));
    assert_eq!(n_moves.len(), 24);
    assert_eq!(r_moves.len(), n_moves.len());
    for ((a, da), (b, db)) in r_moves.iter().zip(&n_moves) {
        assert_eq!(a, b);
        assert!((da - db).abs() <= 1e-9, "{a}: {da} against {db}");
    }
    let (rj, nj) = (r.final_joints_rad.unwrap(), n.final_joints_rad.unwrap());
    for (a, b) in rj.iter().zip(&nj) {
        assert!((a - b).abs() <= 1e-12, "{rj:?} against {nj:?}");
    }
    // No move runs from hole 3's strike until its arc answers, and the
    // robot holds the joints of the strike all that time.
    let motion = r.motion.as_ref().unwrap();
    for m in motion.marks.iter().filter(|m| m.text.starts_with("Move")) {
        assert!(
            m.t_end <= strike.t_s || m.t_start >= arc.t_s,
            "{} runs from {} s to {} s",
            m.text,
            m.t_start,
            m.t_end
        );
    }
    let at_strike = motion
        .trajectory
        .iter()
        .rev()
        .find(|s| s.t <= strike.t_s)
        .unwrap()
        .joints;
    // The trajectory has samples in that window (a wait ends with a hold
    // sample: the timed-out wait's 2 s after the strike, WaitTime's 0.5 s
    // after that), so the check below is not over an empty set; and the
    // joints read anywhere in the window, between samples too, are the
    // strike's.
    let held: Vec<f64> = motion
        .trajectory
        .iter()
        .filter(|s| s.t > strike.t_s && s.t < arc.t_s)
        .map(|s| {
            assert_eq!(s.joints, at_strike, "the robot moved at {} s", s.t);
            s.t
        })
        .collect();
    assert!(held.len() >= 2, "samples while the handler runs: {held:?}");
    for k in 1..20 {
        let t = strike.t_s + (arc.t_s - strike.t_s) * f64::from(k) / 20.0;
        let joints = virtual_controller::exec::joints_at(&motion.trajectory, t).unwrap();
        assert_eq!(joints, at_strike, "the robot moved at {t} s");
    }

    // The log: the timeout by name, the handler, one RETRY (the record of
    // the RETRY statement), then the wait again (RETRY runs the WaitDI that
    // failed) and the arc 0.3 s later.
    let recs = records(&retry.log);
    let errors: Vec<&Record> = recs.iter().filter(|r| r.kind == "error").collect();
    assert_eq!(errors.len(), 1, "{errors:#?}");
    assert!(errors[0].text.contains("ERR_WAIT_MAXTIME"), "{errors:#?}");
    assert_eq!(errors[0].routine, "TorchOn");
    let retry_at = place_of("RETRY;");
    let wait_at = place_of("WaitDI diArcOk, 1");
    let retries: Vec<usize> = recs
        .iter()
        .enumerate()
        .filter(|(_, r)| r.place == retry_at)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(retries.len(), 1, "{retry_at}");
    let at = retries[0];
    assert_eq!(recs[at].kind, "exec");
    assert!(recs.iter().position(|r| r.kind == "error") < Some(at));
    assert_eq!(
        (recs[at + 1].kind.as_str(), recs[at + 1].place.as_str()),
        ("exec", wait_at.as_str())
    );
    let wait_ends: Vec<&Record> = recs[at..]
        .iter()
        .filter(|r| r.kind == "wait" && r.place == wait_at)
        .collect();
    assert!(
        wait_ends
            .first()
            .is_some_and(|w| w.text.contains("WaitSignal diArcOk = 1: 0.300 s")),
        "{wait_ends:#?}"
    );
    // The nominal expectations do not hold for this run: its trace is not
    // the nominal one, nor is its cycle time within 2 %.
    let nominal_exp = Expectations::load(&plasmacut("expected.json")).unwrap();
    let found = expect::check(&r, &retry.app.state, &nominal_exp);
    let whats: Vec<&str> = found.iter().map(|f| f.what.as_str()).collect();
    assert!(whats.iter().any(|w| w.contains("I/O")), "{found:#?}");
    assert!(whats.iter().any(|w| w.contains("cycle")), "{found:#?}");

    // Open and simulate again on the same application: the late arc comes
    // again on hole 3, since `open` starts the rules' counts afresh (a count
    // kept from the first run would pass `nth=` and the arc would answer at
    // once). Then the nominal station on that application: its own rules
    // and joints, the nominal run byte for byte.
    let mut app = retry.app;
    let variant = variant_file(Variant::ArcRetry, "ostation");
    let (_, log, report) = open_and_simulate(&mut app, &variant, &dir, "retry-again", false);
    assert_eq!(retry.log.as_bytes(), log.as_bytes());
    assert_eq!(retry.report.as_bytes(), report.as_bytes());
    let station = plasmacut("station.ostation");
    let (_, log, report) = open_and_simulate(&mut app, &station, &dir, "nominal-after", false);
    assert_eq!(nominal.log.as_bytes(), log.as_bytes());
    assert_eq!(nominal.report.as_bytes(), report.as_bytes());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sc_m4_01_plasmacut_arc_fails_variant() {
    let dir = scratch("arc-fails");
    // The variant's script in a separate process: simulate allow_failure=true
    // goes on past the error to sim.expect, which checks it.
    let script = variant_file(Variant::ArcFails, "oscmd");
    let ((code, stdout, stderr), calls) = run_script_in_child(&script, &dir);
    assert_eq!(code, Some(0), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stdout.contains("ran main: the program stopped with unhandled error ERR_WAIT_MAXTIME"),
        "stdout:\n{stdout}"
    );
    assert!(
        stdout.contains(
            "the run of main meets e2e/northstar/plasmacut-01/variants/arc-fails.expected.json"
        ),
        "stdout:\n{stdout}"
    );
    let read = |key: &str| std::fs::read_to_string(calls[1].get(key).unwrap()).unwrap();
    let report = jsonio::parse(&read("report")).unwrap();
    let error = report.get("error").and_then(Json::str).unwrap();
    assert!(error.contains("ERR_WAIT_MAXTIME"), "{error}");
    let last = report
        .get("io")
        .and_then(Json::arr)
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(last.get("signal").and_then(Json::str), Some("doTorchOn"));
    assert_eq!(last.get("value").and_then(Json::num), Some(0.0));
    assert_eq!(last.get("source").and_then(Json::str), Some("program"));

    // The same run in this process: the same log; the run error names the
    // timeout; the trace ends with the handler's Reset; no cut of hole 3
    // and nothing of hole 4 ran.
    let here = run_station_file(
        &variant_file(Variant::ArcFails, "ostation"),
        &dir,
        "here",
        true,
    );
    assert_eq!(here.log.as_bytes(), read("log").as_bytes());
    let facts = here.facts();
    assert!(
        facts
            .error
            .as_deref()
            .is_some_and(|e| e.contains("ERR_WAIT_MAXTIME")),
        "{:?}",
        facts.error
    );
    let tail: Vec<(String, f64, String)> = trace_shape(&facts.io[facts.io.len() - 4..]);
    assert_eq!(
        tail,
        [
            ("doTorchOn".to_owned(), 1.0, "program".to_owned()),
            ("doTorchOn".to_owned(), 0.0, "program".to_owned()),
            ("doTorchOn".to_owned(), 1.0, "program".to_owned()),
            ("doTorchOn".to_owned(), 0.0, "program".to_owned()),
        ]
    );
    let marks = &facts.motion.as_ref().unwrap().marks;
    assert!(
        marks.iter().any(|m| m.text.starts_with("MoveL pH3,")),
        "{marks:#?}"
    );
    assert!(
        !marks
            .iter()
            .any(|m| m.text.starts_with("MoveC pH3E90") || m.text.contains("pH4")),
        "{marks:#?}"
    );
    // The log: two timeouts, each handled, one RETRY between them, then the
    // code-less RAISE and the unhandled error that ends the run.
    let recs = records(&here.log);
    let errors: Vec<&Record> = recs.iter().filter(|r| r.kind == "error").collect();
    assert_eq!(errors.len(), 3, "{errors:#?}");
    assert!(
        errors[..2]
            .iter()
            .all(|e| e.text.contains("handled in TorchOn"))
    );
    assert!(errors[2].text.contains("unhandled error ERR_WAIT_MAXTIME"));
    let raise_at = place_of("RAISE;");
    let retry_at = place_of("RETRY;");
    assert_eq!(recs.iter().filter(|r| r.place == retry_at).count(), 1);
    let last_two: Vec<&Record> = recs[recs.len() - 2..].iter().collect();
    assert_eq!(
        (last_two[0].kind.as_str(), last_two[0].place.as_str()),
        ("exec", raise_at.as_str())
    );
    assert_eq!(last_two[1].kind, "error");

    // The nominal expectations fail on this run, on the error first.
    let mut app = here.app;
    let mut ctx = Ctx {
        app: &mut app,
        settings: None,
    };
    let err = api::run(
        &mut ctx,
        &Call::new("sim.expect").with("path", plasmacut("expected.json").display()),
    )
    .unwrap_err();
    assert!(err.message.contains("error:"), "{}", err.message);
    assert!(err.message.contains("ERR_WAIT_MAXTIME"), "{}", err.message);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn northstar_variant_station_files_match_their_builders() {
    let nominal =
        jsonio::parse(&archive::save_text(&samples::plasmacut_01().unwrap()).unwrap()).unwrap();
    let without_io = |file: &Json| match file {
        Json::Obj(members) => {
            Json::Obj(members.iter().filter(|(k, _)| k != "io").cloned().collect())
        }
        other => panic!("a station file is an object: {other:?}"),
    };
    for (variant, answered) in [
        (
            Variant::ArcRetry,
            &[
                "(only the 1st time)",
                "(only the 2nd time)",
                "(from the 4th time)",
            ][..],
        ),
        (
            Variant::ArcFails,
            &["(only the 1st time)", "(only the 2nd time)"][..],
        ),
    ] {
        let file = variant_file(variant, "ostation");
        let built = samples::plasmacut_01_variant(variant).unwrap();
        let text = archive::save_text(&built).unwrap();
        compare_or_bless(&file, &text);
        // The variant is the complete station with other scripted inputs
        // for the arc: everything else is the nominal station's.
        let parsed = jsonio::parse(&text).unwrap();
        assert_eq!(
            json_difference(&without_io(&nominal), &without_io(&parsed), "", false),
            None,
            "{}",
            variant.name()
        );
        assert_ne!(parsed.get("io"), nominal.get("io"));
        let opened = archive::load_file(&file).unwrap();
        assert_eq!(opened.program.runs, program::RunsFrom::Code);
        let rules: Vec<String> = opened
            .io
            .rules
            .iter()
            .map(openstation_app::io::rule_text)
            .collect();
        assert_eq!(rules.len(), answered.len() + 1, "{rules:#?}");
        for (rule, occurrence) in rules.iter().zip(answered) {
            assert!(
                rule.starts_with("when doTorchOn becomes 1, 0.300 s later set diArcOk to 1")
                    && rule.ends_with(occurrence),
                "{rule}"
            );
        }
        assert_eq!(
            rules.last().map(String::as_str),
            Some("when doTorchOn becomes 0, 0.050 s later set diArcOk to 0"),
            "{rules:#?}"
        );
    }
}

// ---- PickAndPlace-01 headless (SC-M4-04) ------------------------------------------

/// A file of the PickAndPlace-01 demo.
fn pickandplace(file: &str) -> PathBuf {
    repo()
        .join("e2e")
        .join("northstar")
        .join("pickandplace-01")
        .join(file)
}

/// Where the first statement of PickPlace01.mod that reads `statement` is,
/// as the log writes a place.
fn pick_place_of(statement: &str) -> String {
    place_in(samples::PICKPLACE01_MOD, "PickPlace01", statement)
}

/// A log record's time (`{seconds}.{micros:06}`) in microseconds.
fn record_micros(r: &Record) -> u64 {
    let (s, us) = r.time.split_once('.').unwrap();
    s.parse::<u64>().unwrap() * 1_000_000 + us.parse::<u64>().unwrap()
}

/// The timed instruction of a run whose text starts with `start`, the
/// only one.
fn the_mark<'a>(facts: &'a RunFacts, start: &str) -> &'a expect::MarkFact {
    let marks: Vec<&expect::MarkFact> = facts
        .motion
        .as_ref()
        .unwrap()
        .marks
        .iter()
        .filter(|m| m.text.starts_with(start))
        .collect();
    assert_eq!(marks.len(), 1, "{start}: {marks:#?}");
    marks[0]
}

#[test]
fn northstar_pickandplace_station_files_match_their_builders() {
    // The builders save the same bytes run to run: two builds in this test
    // give the same file, byte for byte (no time, counter or folder of the
    // build enters it).
    let full = archive::save_text(&samples::pickandplace_01().unwrap()).unwrap();
    let again = archive::save_text(&samples::pickandplace_01().unwrap()).unwrap();
    assert_eq!(full.as_bytes(), again.as_bytes());
    let bare = archive::save_text(&samples::pickandplace_01_bare().unwrap()).unwrap();
    let bare_again = archive::save_text(&samples::pickandplace_01_bare().unwrap()).unwrap();
    assert_eq!(bare.as_bytes(), bare_again.as_bytes());
    assert_ne!(full, bare);
    compare_or_bless(&pickandplace("station.ostation"), &full);
    compare_or_bless(&pickandplace("bare.ostation"), &bare);

    // The committed file opens as the station the builder made: the IRB
    // 1200-7/0.7 of the catalogue at its start joints, the program as
    // written and run as written, the gripper, the two work objects, the
    // three signals and the four scripted inputs.
    let opened = archive::load_file(&pickandplace("station.ostation")).unwrap();
    let robot = opened.robot.as_ref().unwrap();
    assert_eq!(robot.description.id, samples::PICKPLACE_ROBOT);
    assert_eq!(robot.joints[..4], [0.0; 4]);
    assert!((robot.joints[4] - 30f64.to_radians()).abs() <= 1e-12);
    assert_eq!(robot.joints[5], 0.0);
    assert_eq!(
        robot.tool.as_ref().map(|t| t.name.as_str()),
        Some("tGripper")
    );
    assert_eq!(opened.program.robotware, "6.10.01");
    assert_eq!(opened.program.runs, program::RunsFrom::Code);
    assert_eq!(
        opened.rapid.as_ref().map(|c| c.text.trim_end()),
        Some(samples::PICKPLACE01_MOD.replace("\r\n", "\n").trim_end())
    );
    let signals: Vec<&str> = opened.io.signals.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(signals, ["doGripper", "doFeedReq", "diPartPresent"]);
    let rules: Vec<String> = opened
        .io
        .rules
        .iter()
        .map(openstation_app::io::rule_text)
        .collect();
    assert_eq!(
        rules,
        [
            "when doFeedReq becomes 1, 1.500 s later set diPartPresent to 1",
            "when doGripper becomes 1, 0.400 s later set diPartPresent to 0",
            "when doGripper becomes 1, 0.800 s later set diPartPresent to 1",
            "when doGripper becomes 1, 0.900 s later set diPartPresent to 0",
        ]
    );
    // The cell where the brief puts it: whole millimetres, exactly.
    let at = |state: &openstation_app::state::AppState, name: &str| {
        let id = state.object_by_name(name).unwrap();
        state.station.world_pose(id).unwrap().translation.to_array()
    };
    for (name, want) in [
        (samples::BENCH, [250.0, -400.0, 0.0]),
        (samples::PICK_NEST, [350.0, -250.0, 100.0]),
        (samples::PLACE_NEST, [350.0, 200.0, 100.0]),
        (samples::PHOTO_EYE, [470.0, -200.0, 100.0]),
        ("wobjPick", [350.0, -250.0, 120.0]),
        ("wobjPlace", [350.0, 200.0, 120.0]),
    ] {
        assert_eq!(at(&opened, name), want, "{name}");
    }
    // The gripper picks and places on the nests' top faces (z = 120).
    for (name, want) in [
        ("pPick", [400.0, -200.0, 120.0]),
        ("pPlace", [410.0, 240.0, 120.0]),
    ] {
        let t = opened.target_by_name(name).unwrap();
        let pose = opened.station.target_world_pose(t).unwrap();
        assert_eq!(pose.translation.to_array(), want, "{name}");
    }

    // The bare station: the same cell and its signals and scripted inputs,
    // with no program, no work object and not the program's tool (the robot
    // keeps New station's default tool).
    let bare_opened = archive::load_file(&pickandplace("bare.ostation")).unwrap();
    assert!(
        bare_opened.rapid.is_none(),
        "the bare station has no program"
    );
    assert_eq!(
        bare_opened
            .robot
            .as_ref()
            .unwrap()
            .tool
            .as_ref()
            .map(|t| &t.name),
        Some(&openstation_app::robot::ToolDef::default().name)
    );
    assert!(
        !bare_opened
            .station
            .objects()
            .iter()
            .any(|o| o.kind == station_model::scene::ObjectKind::WorkObject),
        "the bare station has no work object"
    );
    assert_eq!(bare_opened.io.signals.len(), 3);
    assert_eq!(bare_opened.io.rules.len(), 4);
    for name in [
        samples::BENCH,
        samples::PICK_NEST,
        samples::PLACE_NEST,
        samples::PHOTO_EYE,
    ] {
        assert_eq!(at(&bare_opened, name), at(&opened, name), "{name}");
    }
}

#[test]
fn pickandplace_confs_equal_the_reach_check_walk() {
    let state = samples::pickandplace_01().unwrap();
    // Code to Station pins a code configuration only where the station's
    // walk would write another one: none is pinned, so every one the module
    // writes is the walk's own on the IRB 1200.
    assert!(state.program.confs.is_empty(), "{:?}", state.program.confs);
    let written = robtarget_confs(samples::PICKPLACE01_MOD);
    assert_eq!(
        written,
        [
            ("pPickApp".to_owned(), "-1,0,1,0".to_owned()),
            ("pPick".to_owned(), "-1,0,1,0".to_owned()),
            ("pPlaceApp".to_owned(), "0,0,2,0".to_owned()),
            ("pPlace".to_owned(), "0,0,2,0".to_owned()),
        ]
    );
    let generated =
        program::generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap();
    let walked = robtarget_confs(&generated);
    assert_eq!(walked.len(), 4);
    for (name, conf) in &written {
        let theirs = walked.iter().find(|(n, _)| n == name).map(|(_, c)| c);
        assert_eq!(theirs, Some(conf), "{name}");
    }
    // The walk from the station's start joints reaches all six moves as
    // planned.
    let report = openstation_app::reach::check_station(&state, None).unwrap();
    assert!(report.is_clean(), "{}", report.summary());
    assert_eq!(report.rows.len(), 6);
    assert_eq!(report.count(openstation_app::reach::Verdict::Ok), 6);
}

#[test]
fn sc_m4_04_pickandplace_runs_headless_with_every_assertion() {
    let dir = scratch("pickandplace");
    let station = pickandplace("station.ostation");

    // N4 of the brief: the IRB 1200 reaches the layout. The reach check of
    // the opened station runs first and the test stops with its report if a
    // move is not reached as planned.
    let mut probe = AppAutomation::default();
    engine(
        &mut probe,
        &Call::new("open").with("path", station.display()),
    );
    let reach = engine(&mut probe, &Call::new("reach.check"));
    assert!(
        reach
            .message
            .starts_with("6 moves checked: 6 reached as planned")
            && reach
                .message
                .ends_with("0 with a suggestion, 0 out of reach"),
        "{}",
        reach.message
    );

    let first = run_station_file(&station, &dir, "first", false);
    assert!(
        first.said.starts_with("ran main: 4.7 s of robot time"),
        "{}",
        first.said
    );

    // Checks 1 to 5 and 8 of the brief, through the committed expectations:
    // the build, no error, the final pose and configuration on pPlaceApp,
    // the 9 I/O events in order with their rules' delays, the cycle time
    // against its bound and its nominal time, the log's texts in order and
    // their counts (one timeout, one handled error, one retry message, two
    // deliveries of the interrupt, one unexpected-sensor line).
    let exp = Expectations::load(&pickandplace("expected.json")).unwrap();
    assert_eq!(
        exp.checks(),
        [
            "robotware",
            "error",
            "final",
            "io",
            "rule_delays",
            "cycle",
            "log"
        ]
    );
    let cycle = exp.cycle.clone().unwrap();
    let (Some(lower), Some(nominal)) = (cycle.lower_bound_s, cycle.nominal_s) else {
        panic!("expected.json holds the cycle's bound and its nominal time: {cycle:?}");
    };
    assert!(lower < nominal);
    assert_eq!(exp.io.as_ref().map(Vec::len), Some(9));
    let facts = first.facts();
    let findings = expect::check(&facts, &first.app.state, &exp);
    assert!(findings.is_empty(), "{findings:#?}");
    assert!(
        (facts.cycle_time_s - nominal).abs() <= golden::CLOSE_ABS + golden::CLOSE_REL * nominal,
        "{} against {nominal}",
        facts.cycle_time_s
    );
    // The same through the engine command, as the script runs it.
    let mut app = first.app;
    let said = engine(
        &mut app,
        &Call::new("sim.expect").with("path", pickandplace("expected.json").display()),
    );
    assert!(said.message.contains("(7 check(s))"), "{}", said.message);

    // The log file is the run's canonical log, with every kind of record
    // the demo makes.
    assert_eq!(
        Some(first.log.as_str()),
        app.last_exec_log_text().as_deref()
    );
    let recs = records(&first.log);
    let kinds = |kind: &str| recs.iter().filter(|r| r.kind == kind).collect::<Vec<_>>();
    assert_eq!(recs.first().map(|r| r.kind.as_str()), Some("start"));
    let end = recs.last().unwrap();
    assert_eq!(end.kind, "end");
    assert!(end.text.contains("cycle time"), "{end:?}");
    assert_eq!(end.time, log_time(facts.cycle_time_s));
    let moves = kinds("move");
    assert_eq!(moves.len(), 6, "{moves:#?}");
    assert!(
        moves.iter().all(|r| r.text.contains(" s (t=")),
        "{moves:#?}"
    );
    let io = kinds("io");
    assert_eq!(io.len(), facts.io.len());
    for (r, e) in io.iter().zip(&facts.io) {
        assert_eq!(r.time, log_time(e.t_s), "{r:?}");
        assert!(r.text.contains(&e.signal), "{r:?}");
        let by_rule = r.text.starts_with("Input ") && r.text.contains("(rule ");
        assert_eq!(by_rule, e.source == "rule", "{r:?}");
    }
    // The waits: the timed-out wait, the wait RETRY ran again (the part came
    // 1.5 s after the request, 0.5 s into it), the two WaitTime.
    let waits: Vec<&str> = kinds("wait").iter().map(|r| r.text.as_str()).collect();
    assert_eq!(waits.len(), 4, "{waits:#?}");
    assert!(waits[0].starts_with("WaitSignal diPartPresent = 1: timed out after 1 s"));
    assert!(waits[1].starts_with("WaitSignal diPartPresent = 1: 0.500 s"));

    // Check 8, the error path: one ERR_WAIT_MAXTIME handled in WaitForPart,
    // its message, then one RETRY (the record of the RETRY statement), which
    // runs the WaitDI that failed again.
    let errors = kinds("error");
    assert_eq!(errors.len(), 1, "{errors:#?}");
    assert_eq!(errors[0].routine, "WaitForPart");
    assert!(errors[0].text.contains("ERR_WAIT_MAXTIME"), "{errors:#?}");
    let prints = kinds("print");
    assert_eq!(
        prints.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
        [
            "TPWrite: No part yet, waiting again, try 1",
            "TPWrite: Unexpected sensor signal, count 1"
        ]
    );
    let retry_at = pick_place_of("RETRY;");
    let wait_at = pick_place_of("WaitDI diPartPresent, 1");
    let retries: Vec<usize> = recs
        .iter()
        .enumerate()
        .filter(|(_, r)| r.place == retry_at)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(retries.len(), 1, "{retry_at}");
    let at = retries[0];
    assert_eq!(recs[at].kind, "exec");
    let error_at = recs.iter().position(|r| r.kind == "error").unwrap();
    let first_print = recs.iter().position(|r| r.kind == "print").unwrap();
    assert!(error_at < first_print && first_print < at);
    assert_eq!(
        (recs[at + 1].kind.as_str(), recs[at + 1].place.as_str()),
        ("exec", wait_at.as_str())
    );

    // Check 8, the interrupt: trSensor is delivered twice (the part coming
    // during the wait, when the TRAP writes nothing, and the stray object),
    // and exactly one delivery writes "Unexpected sensor signal, count 1":
    // the second, in the TRAP, during the transfer (after the MoveL to
    // pPickApp that lifts the part has begun, before the MoveL to pPlace),
    // while the robot moves, at the time the stray object crosses the beam.
    let deliveries: Vec<usize> = recs
        .iter()
        .enumerate()
        .filter(|(_, r)| r.kind == "interrupt" && r.text.starts_with("TRAP trSensor for interrupt"))
        .map(|(i, _)| i)
        .collect();
    assert_eq!(deliveries.len(), 2, "{:#?}", kinds("interrupt"));
    assert_eq!(
        kinds("interrupt")
            .iter()
            .filter(|r| r.text.starts_with("TRAP trSensor returned"))
            .count(),
        2
    );
    let unexpected = recs
        .iter()
        .position(|r| r.kind == "print" && r.text.contains("Unexpected sensor signal"))
        .unwrap();
    assert_eq!(recs[unexpected].routine, "trSensor");
    let delivery = deliveries[1];
    assert!(delivery < unexpected);
    assert!(
        recs[delivery + 1..unexpected]
            .iter()
            .all(|r| r.routine == "trSensor" && r.kind == "exec"),
        "{:#?}",
        &recs[delivery..=unexpected]
    );
    let trap_us = record_micros(&recs[unexpected]);
    assert_eq!(trap_us, record_micros(&recs[delivery]));
    let us = virtual_controller::execlog::micros_of;
    let lift = the_mark(&facts, "MoveL pPickApp,");
    let place = the_mark(&facts, "MoveL pPlace,");
    assert!(
        us(lift.t_start) <= trap_us && trap_us <= us(place.t_start),
        "the TRAP at {trap_us} us, the lift from {} s, the place from {} s",
        lift.t_start,
        place.t_start
    );
    let moving: Vec<&expect::MarkFact> = facts
        .motion
        .as_ref()
        .unwrap()
        .marks
        .iter()
        .filter(|m| m.text.starts_with("Move") && us(m.t_start) < trap_us && trap_us < us(m.t_end))
        .collect();
    assert_eq!(moving.len(), 1, "{moving:#?}");
    assert!(
        moving[0].text.starts_with("MoveJ pPlaceApp,"),
        "{moving:#?}"
    );
    // The stray object: the third scripted input, 0.8 s after the grip.
    let stray = &facts.io[6];
    assert_eq!(
        (stray.signal.as_str(), stray.value, stray.rule),
        ("diPartPresent", 1.0, Some(3))
    );
    assert_eq!(us(stray.t_s), trap_us);
    let grip = &facts.io[4];
    assert_eq!((grip.signal.as_str(), grip.value), ("doGripper", 1.0));
    assert!((stray.t_s - grip.t_s - 0.8).abs() <= 1e-9);

    // The golden log and report.
    let golden_dir = pickandplace("golden");
    golden::compare_or_bless(&golden_dir.join("run.log"), &first.log);
    golden::compare_or_bless(
        &golden_dir.join("report.json"),
        &report_golden_text(&first.report),
    );
    let golden_report =
        jsonio::parse(&golden::read_golden(&golden_dir.join("report.json"))).unwrap();
    let golden_joints = report_joints(&golden_report);
    assert_eq!(golden_joints.len(), 6);
    for (g, j) in golden_joints.iter().zip(facts.final_joints_rad.unwrap()) {
        assert!((g - j).abs() <= 1e-9, "{golden_joints:?} against {j}");
    }

    // The run repeats byte for byte: opened again on the application that
    // has just run it (open, simulate, open, simulate), in an application
    // of its own, and in a separate process (`--script` on a copy of
    // run.oscmd, which ends with sim.expect).
    let robot_time = |said: &str| said.split(';').next().unwrap_or_default().to_owned();
    let (said, log, report) = open_and_simulate(&mut app, &station, &dir, "second", false);
    assert_eq!(robot_time(&said), robot_time(&first.said));
    assert_eq!(first.log.as_bytes(), log.as_bytes());
    assert_eq!(first.report.as_bytes(), report.as_bytes());
    assert_eq!(
        facts.final_joints_rad,
        RunFacts::from_app(&app).unwrap().final_joints_rad
    );
    let third = run_station_file(&station, &dir, "third", false);
    assert_eq!(first.log.as_bytes(), third.log.as_bytes());
    assert_eq!(first.report.as_bytes(), third.report.as_bytes());
    assert_eq!(facts.final_joints_rad, third.facts().final_joints_rad);
    let ((code, stdout, stderr), calls) = run_script_in_child(&pickandplace("run.oscmd"), &dir);
    assert_eq!(code, Some(0), "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        stdout.contains(
            "the run of main meets e2e/northstar/pickandplace-01/expected.json: robotware, error, \
             final, io, rule_delays, cycle, log (7 check(s))"
        ),
        "stdout:\n{stdout}"
    );
    let read = |key: &str| std::fs::read_to_string(calls[1].get(key).unwrap()).unwrap();
    assert_eq!(read("log").as_bytes(), first.log.as_bytes());
    assert_eq!(read("report").as_bytes(), first.report.as_bytes());

    // The expectations can fail on this station: without the feeder's
    // answer the wait times out four times and the run stops with the
    // timeout's error, which the file finds in the error, the final pose,
    // the I/O trace and the log.
    app.state.io.rules.remove(0);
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
        &Call::new("sim.expect").with("path", pickandplace("expected.json").display()),
    )
    .unwrap_err();
    for what in ["error:", "final pose", "I/O event 3", "execution log"] {
        assert!(err.message.contains(what), "{what}: {}", err.message);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pickandplace_io_order_is_the_same_at_25_50_75_100_percent() {
    let station = pickandplace("station.ostation");
    let exp = Expectations::load(&pickandplace("expected.json")).unwrap();
    // What does not depend on the speed: the build, no error, the end on
    // pPlaceApp, the complete trace in order with the rules' delays, the
    // log's texts and counts (the TRAP writes its line once, in the
    // transfer). The cycle time does.
    let steady = exp.only(&["robotware", "error", "final", "io", "rule_delays", "log"]);
    let mut runs: Vec<(u8, RunFacts)> = Vec::new();
    for pct in [100u8, 75, 50, 25] {
        let mut app = AppAutomation::default();
        engine(&mut app, &Call::new("open").with("path", station.display()));
        engine(
            &mut app,
            &Call::new("simulate").with("speed", pct.to_string()),
        );
        let facts = RunFacts::from_app(&app).unwrap();
        let findings = expect::check(&facts, &app.state, &steady);
        assert!(findings.is_empty(), "{pct} %: {findings:#?}");
        // The stray object crosses the beam while the robot carries the
        // part, at every speed: after the lift has begun, before the place.
        let stray = facts.io[6].t_s;
        let lift = the_mark(&facts, "MoveL pPickApp,").t_start;
        let place = the_mark(&facts, "MoveL pPlace,").t_start;
        assert!(
            lift < stray && stray < place,
            "{pct} %: {lift} {stray} {place}"
        );
        runs.push((pct, facts));
    }
    let (_, full) = &runs[0];
    let moves = |f: &RunFacts| {
        f.motion
            .as_ref()
            .unwrap()
            .marks
            .iter()
            .filter(|m| m.text.starts_with("Move"))
            .map(|m| (m.text.clone(), m.t_end - m.t_start))
            .collect::<Vec<_>>()
    };
    let full_moves = moves(full);
    assert_eq!(full_moves.len(), 6);
    let mut cycle = full.cycle_time_s;
    for (pct, facts) in &runs[1..] {
        // The same I/O events in the same order, from the same sources.
        assert_eq!(trace_shape(&facts.io), trace_shape(&full.io), "{pct} %");
        // The waits and the cell do not scale: the part comes 1.5 s after
        // the request, the photo-eye's three changes 0.4, 0.8 and 0.9 s after
        // the grip, at every speed.
        for (later, earlier, gap) in [(2, 1, 1.5), (5, 4, 0.4), (6, 4, 0.8), (7, 4, 0.9)] {
            let d = facts.io[later].t_s - facts.io[earlier].t_s;
            assert!((d - gap).abs() <= 1e-9, "{pct} %: {d} against {gap}");
        }
        // Every move takes longer than at 100 %, and so does the cycle.
        let slow = moves(facts);
        assert_eq!(slow.len(), full_moves.len());
        for ((a, da), (b, db)) in slow.iter().zip(&full_moves) {
            assert_eq!(a, b);
            assert!(da > db, "{pct} %: {a} takes {da} s against {db} s");
        }
        assert!(facts.cycle_time_s > cycle, "{pct} %");
        cycle = facts.cycle_time_s;
    }
}

// ---- SC-M4-05: the demos through the window's controller host ---------------

/// The two demos' station files, by name.
fn demos() -> [(&'static str, PathBuf); 2] {
    [
        ("PlasmaCut-01", plasmacut("station.ostation")),
        ("PickAndPlace-01", pickandplace("station.ostation")),
    ]
}

/// An application with `station` opened: the robot at the joints the file
/// saved, its I/O and its rules as saved.
fn opened(station: &Path) -> AppAutomation {
    let mut app = AppAutomation::default();
    engine(&mut app, &Call::new("open").with("path", station.display()));
    app
}

/// The headless run of `station` (after a fresh open) at `pct` %: its
/// canonical execution log and its report.
fn headless(station: &Path, pct: u8) -> (String, RunReport) {
    let mut app = opened(station);
    engine(
        &mut app,
        &Call::new("simulate").with("speed", pct.to_string()),
    );
    let log = app.last_exec_log_text().unwrap();
    let report = app.last_sim.as_ref().unwrap().report.clone();
    (log, report)
}

/// A call of the controller services trait on a host, and its answer.
fn host_call(
    core: &mut HostCore,
    f: impl FnOnce(&mut dyn RobotController) -> Result<String, ControllerError> + Send + 'static,
) -> Result<String, ControllerError> {
    let (tx, rx) = mpsc::channel();
    core.apply(HostCmd::Call(Box::new(f), tx));
    rx.try_recv().unwrap()
}

/// A call of the virtual controller's own services on a host, and its
/// answer.
fn host_virtual(
    core: &mut HostCore,
    f: impl FnOnce(&mut VirtualController) -> Result<String, ControllerError> + Send + 'static,
) -> Result<String, ControllerError> {
    let (tx, rx) = mpsc::channel();
    core.apply(HostCmd::Virtual(Box::new(f), tx));
    rx.try_recv().unwrap()
}

/// The wall time of frame `i` of a host run, ms: 16.7, 33.4 and 8.3 in
/// turn, and one stall of 250 ms at the 40th.
fn frame_ms(i: usize) -> f64 {
    if i == 40 {
        250.0
    } else {
        [16.7, 33.4, 8.3][i % 3]
    }
}

/// What the host published after one frame: the controller's virtual
/// time, the robot's joints and the signals' values.
struct Frame {
    t: f64,
    joints: [f64; 6],
    signals: Vec<(String, f64)>,
}

/// A run through the window's host.
struct HostRun {
    /// The canonical execution log.
    log: String,
    report: RunReport,
    /// What the host published after each frame.
    frames: Vec<Frame>,
    /// The signals' values the host published before the start.
    start_signals: Vec<(String, f64)>,
    /// Where (virtual µs) the speed override was changed, when it was.
    changed_at_us: Option<u64>,
}

/// `station` opened, loaded and run through the core of the window's
/// controller host at real-time pace, pumped with the frames of
/// [`frame_ms`], at `pct` %. With `change = Some((k, to))` the speed
/// override goes to `to` % before frame `k`, while the program runs, as the
/// Controller tab's slider sets it.
fn host_run(station: &Path, pct: u8, change: Option<(usize, u8)>) -> HostRun {
    let app = opened(station);
    let program = vcbuild::open_program(&app.state, "main").unwrap();
    let mut vc = VirtualController::new(program.robot, program.base, program.start_joints);
    vc.load_built(program.built).unwrap();
    let mut core = HostCore::new(vc);
    core.apply(HostCmd::SetPace(Pace::RealTime(1.0)));
    let start_signals = core.view().signals.clone();
    host_call(&mut core, move |c| {
        c.set_speed_override(pct).map(|()| String::new())
    })
    .unwrap();
    host_call(&mut core, |c| {
        c.start(StartMode::Continue, RunMode::Once)
            .map(|()| String::new())
    })
    .unwrap();
    let mut frames = Vec::new();
    let mut changed_at_us = None;
    while core.view().state.exec == ExecState::Running {
        let i = frames.len();
        if let Some((k, to)) = change
            && i == k
        {
            let at = host_virtual(&mut core, move |vc| {
                let now = vc.now_us();
                vc.set_speed_override(to)?;
                Ok(now.to_string())
            })
            .unwrap();
            changed_at_us = Some(at.parse::<u64>().unwrap());
            assert_eq!(
                core.view().state.exec,
                ExecState::Running,
                "the change is made while the program runs"
            );
        }
        core.pump(Duration::from_secs_f64(frame_ms(i) / 1000.0));
        let view = core.view();
        frames.push(Frame {
            t: view.state.virtual_time_s.unwrap(),
            joints: view.joints_rad,
            signals: view.signals.clone(),
        });
        assert!(i < 1_000_000, "the run does not end");
    }
    let report = core
        .view_mut()
        .finished
        .take()
        .expect("the report of the run that ended");
    let log = host_virtual(&mut core, |vc| {
        vc.exec_log_text()
            .ok_or_else(|| ControllerError::new(ErrorKind::NotLoaded, "nothing loaded"))
    })
    .unwrap();
    HostRun {
        log,
        report,
        frames,
        start_signals,
        changed_at_us,
    }
}

/// Where two logs first differ, for a failure's message.
fn first_difference(window: &str, headless: &str) -> String {
    match window
        .lines()
        .zip(headless.lines())
        .enumerate()
        .find(|(_, (a, b))| a != b)
    {
        Some((i, (a, b))) => format!("line {}:\n  window:   {a}\n  headless: {b}", i + 1),
        None => format!(
            "the logs differ in length ({} lines against {})",
            window.lines().count(),
            headless.lines().count()
        ),
    }
}

/// A virtual time in whole microseconds as the canonical log and
/// `controller.wait until=` write it.
fn micros_text(us: u64) -> String {
    format!("{}.{:06}", us / 1_000_000, us % 1_000_000)
}

/// The rule-driven changes of a run's I/O trace, each with its delay from
/// the change the program made last before it (the change its rule
/// answers, in both demos).
fn rule_delays(report: &RunReport) -> Vec<(String, f64)> {
    use virtual_controller::io::IoSource;
    let trace = &report.io_trace;
    trace
        .iter()
        .enumerate()
        .filter(|(_, e)| matches!(e.source, IoSource::Rule(_)))
        .map(|(i, e)| {
            let cause = trace[..i]
                .iter()
                .rev()
                .find(|c| matches!(c.source, IoSource::Program))
                .expect("a program's change before a rule's");
            (e.name.clone(), e.t - cause.t)
        })
        .collect()
}

/// A window (no display) with `station` opened and the developer flags'
/// live run started, tall and wide enough that the panels lay out whole.
fn live_window(station: &Path, flags: LiveRunFlags) -> Headless {
    let mut h = Headless::new(Startup {
        open: vec![station.to_path_buf()],
        run_live: Some(flags),
        ..Startup::default()
    });
    h.set_size(eframe::egui::vec2(1280.0, 3200.0));
    h.set_right_dock_width(900.0);
    h
}

/// Frames until `done`, at most two minutes of wall time.
#[track_caller]
fn frames_until(h: &mut Headless, what: &str, mut done: impl FnMut(&mut Headless) -> bool) {
    let start = Instant::now();
    loop {
        h.frames(1);
        if done(h) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "{what} did not happen in the window"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// SC-M4-05, first part: each demo through the window's host at 100 % and
/// at 50 % gives the headless run's execution log byte for byte (and its
/// final joints and cycle time bit for bit); at 50 % every move takes
/// longer while the waits and the cell's reactions do not, and the I/O
/// order is the same. In a window, the developer flags' live run at 50 %
/// (the Controller tab's slider, then its Start) writes that same log.
#[test]
#[allow(clippy::too_many_lines)]
fn sc_m4_05_window_host_log_equals_headless_at_100_and_50() {
    for (demo, station) in demos() {
        let mut reports = Vec::new();
        for pct in [100u8, 50] {
            let host = host_run(&station, pct, None);
            let (log, report) = headless(&station, pct);
            assert!(
                host.report.error.is_none(),
                "{demo} at {pct} %: {:?}",
                host.report.error
            );
            // A real-time run cut into many frames, a stall among them.
            assert!(
                host.frames.len() > 100,
                "{demo} at {pct} %: {} frames",
                host.frames.len()
            );
            assert!(
                host.log == log,
                "{demo} at {pct} %: {}",
                first_difference(&host.log, &log)
            );
            assert_eq!(host.report.final_joints, report.final_joints, "{demo}");
            assert_eq!(
                host.report.cycle_time_s.to_bits(),
                report.cycle_time_s.to_bits(),
                "{demo} at {pct} %"
            );
            reports.push(host.report);
        }
        let (full, half) = (&reports[0], &reports[1]);
        // The same I/O events in the same order, from the same sources.
        let shape = |r: &RunReport| {
            r.io_trace
                .iter()
                .map(|e| (e.name.clone(), e.value, format!("{:?}", e.source)))
                .collect::<Vec<_>>()
        };
        assert_eq!(shape(half), shape(full), "{demo}");
        // The cell's reactions come as long after their cause at 50 %.
        let (a, b) = (rule_delays(full), rule_delays(half));
        assert!(!a.is_empty(), "{demo}: no rule-driven input");
        assert_eq!(a.len(), b.len(), "{demo}");
        for ((name, da), (_, db)) in a.iter().zip(&b) {
            assert!(
                (da - db).abs() <= 1e-9,
                "{demo}: {name} {da} s against {db} s"
            );
        }
        // Every move takes longer; every wait and every instant takes as
        // long as at 100 %.
        assert_eq!(full.marks.len(), half.marks.len(), "{demo}");
        let mut moves = 0;
        for (m, n) in full.marks.iter().zip(&half.marks) {
            assert_eq!(m.span, n.span, "{demo}");
            let (dm, dn) = (m.t_end - m.t_start, n.t_end - n.t_start);
            if m.speed_override.is_some() {
                moves += 1;
                assert!(
                    dn > dm,
                    "{demo}: a move takes {dn} s at 50 % and {dm} s at 100 %"
                );
            } else {
                assert!(
                    (dn - dm).abs() <= 1e-9,
                    "{demo}: a wait or an instant takes {dn} s at 50 % and {dm} s at 100 %"
                );
            }
        }
        assert!(moves >= 6, "{demo}: {moves} moves");
        assert!(half.cycle_time_s > full.cycle_time_s, "{demo}");
    }

    // In a window: the flags press the speed slider, then Start (which
    // loads the open program first), and the run's log is written when it
    // ends; it is the headless run's at the same speed.
    let dir = scratch("window-live");
    for (demo, station) in demos() {
        let log_path = dir.join(format!("{demo}.log"));
        let pace_path = dir.join(format!("{demo}-pace.txt"));
        let mut h = live_window(
            &station,
            LiveRunFlags {
                speed: Some(50),
                run_log: Some(log_path.clone()),
                pace_log: Some(pace_path.clone()),
                exit_after_run: false,
            },
        );
        assert_eq!(
            h.console_commands(),
            [
                "controller.speed pct=50",
                "controller.load",
                "controller.start"
            ],
            "{demo}"
        );
        h.frames(3);
        // As fast as it can be computed from here: the pace changes nothing
        // in what the run does.
        h.run("controller.pace rate=max").unwrap();
        frames_until(&mut h, "the end of the live run", |h| {
            h.live_run_end().is_some()
        });
        let end = h.live_run_end().unwrap();
        assert!(!end.failed, "{demo}: {:#?}", end.lines);
        assert!(
            end.lines
                .iter()
                .any(|l| l.contains("execution log written")),
            "{demo}: {:#?}",
            end.lines
        );
        let written = std::fs::read_to_string(&log_path).unwrap();
        let (log, report) = headless(&station, 50);
        assert!(
            written == log,
            "{demo} in the window: {}",
            first_difference(&written, &log)
        );
        // The run is the window's last run, the robot where it ended.
        let last = h.app.automation.last_sim.as_ref().expect("the last run");
        assert_eq!(last.report.final_joints, report.final_joints, "{demo}");
        assert_eq!(
            h.app.automation.state.robot.as_ref().unwrap().joints,
            report.final_joints,
            "{demo}"
        );
        // One line per frame: wall and virtual seconds since the start,
        // neither going back.
        let pace = std::fs::read_to_string(&pace_path).unwrap();
        let mut lines = pace.lines();
        assert_eq!(lines.next(), Some("# wall_s virtual_s"), "{demo}");
        let rows: Vec<(f64, f64)> = lines
            .map(|l| {
                let (w, v) = l.split_once(' ').unwrap();
                (w.parse().unwrap(), v.parse().unwrap())
            })
            .collect();
        assert!(rows.len() >= 3, "{demo}: {} lines", rows.len());
        assert!(
            rows.windows(2)
                .all(|p| p[1].0 >= p[0].0 && p[1].1 >= p[0].1),
            "{demo}: {pace}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// SC-M4-05, second part: the speed override changed to 50 % in the middle
/// of a run through the window's host is one line of its log, at the
/// virtual time of the change, and a headless replay of the same command at
/// that time (`controller.wait until=`, then `controller.speed`) gives the
/// same log byte for byte; the moves planned before the change keep 100 %,
/// those planned after it run at 50 %.
#[test]
fn sc_m4_05_mid_run_override_change_is_logged_and_replays_headless() {
    for (demo, station) in demos() {
        let host = host_run(&station, 100, Some((120, 50)));
        assert!(host.report.error.is_none(), "{demo}");
        let at = host.changed_at_us.expect("the change was made");
        // One record of the change, at its time; the report lists it.
        let changes: Vec<&str> = host
            .log
            .lines()
            .filter(|l| l.split(' ').nth(2) == Some("control") && l.contains("speed override"))
            .collect();
        assert_eq!(changes.len(), 1, "{demo}: {changes:#?}");
        assert!(
            changes[0].starts_with(&format!("{} ", micros_text(at))),
            "{demo}: {} against {}",
            changes[0],
            micros_text(at)
        );
        assert!(changes[0].contains("speed override 50 %"), "{demo}");
        assert_eq!(host.report.overrides, vec![(at, 50)], "{demo}");
        // The same command at the same virtual time, headless.
        let mut app = opened(&station);
        for line in [
            "controller.load".to_owned(),
            "controller.start".to_owned(),
            format!("controller.wait until={}", micros_text(at)),
            "controller.speed pct=50".to_owned(),
            "controller.start".to_owned(),
            "controller.wait".to_owned(),
        ] {
            engine(&mut app, &Call::parse(&line).unwrap());
        }
        let mut replay = engine(&mut app, &Call::new("controller.execlog"))
            .rows
            .join("\n");
        replay.push('\n');
        assert!(
            host.log == replay,
            "{demo}: {}",
            first_difference(&host.log, &replay)
        );
        // The moves planned before the change at 100 %, the later ones at
        // 50 %; and the run took longer than one at 100 % all the way.
        let planned: Vec<f64> = host
            .report
            .marks
            .iter()
            .filter_map(|m| m.speed_override)
            .collect();
        assert_eq!(planned.first(), Some(&1.0), "{demo}: {planned:?}");
        assert_eq!(planned.last(), Some(&0.5), "{demo}: {planned:?}");
        let (_, full) = headless(&station, 100);
        assert!(
            host.report.cycle_time_s > full.cycle_time_s,
            "{demo}: {} s against {} s",
            host.report.cycle_time_s,
            full.cycle_time_s
        );
    }
}

/// SC-M4-05, third part: at every frame of a run through the window's
/// host, the robot's joints it publishes (what the 3D view draws) are the
/// logged run's trajectory at the controller's virtual time, bit for bit:
/// the animation shows the run that was logged; at 100 % and with the
/// override changed in the middle.
#[test]
fn sc_m4_05_published_joints_follow_the_logged_trajectory() {
    for (demo, station) in demos() {
        for change in [None, Some((120, 50))] {
            let host = host_run(&station, 100, change);
            for f in &host.frames {
                assert_eq!(
                    program::joints_at(&host.report.trajectory, f.t),
                    Some(f.joints),
                    "{demo} ({change:?}): the joints published at {} s",
                    f.t
                );
            }
            // The robot moved while the frames went by, and the virtual
            // time never went back.
            assert!(
                host.frames.windows(2).any(|w| w[0].joints != w[1].joints),
                "{demo}: the robot did not move"
            );
            assert!(host.frames.windows(2).all(|w| w[1].t >= w[0].t), "{demo}");
        }
    }
}

/// The value of `name` in a list of signal values.
fn value_of(signals: &[(String, f64)], name: &str) -> Option<f64> {
    signals
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| *v)
}

/// The value the I/O tab's Now column shows for signal `name`: the second
/// number on the name's row (the first is its start value).
#[track_caller]
fn now_cell(h: &Headless, name: &str) -> String {
    let row = h
        .text_rects(name)
        .into_iter()
        .min_by(|a, b| a.center().y.total_cmp(&b.center().y))
        .unwrap_or_else(|| panic!("no row {name}: {:#?}", h.texts()));
    let mut cells: Vec<(f32, &str)> = ["0", "1"]
        .into_iter()
        .flat_map(|v| {
            h.text_rects(v)
                .into_iter()
                .filter(|r| (r.center().y - row.center().y).abs() < 4.0 && r.min.x > row.max.x)
                .map(move |r| (r.min.x, v))
        })
        .collect();
    cells.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert_eq!(cells.len(), 2, "{name}: {cells:?}");
    cells[1].1.to_owned()
}

/// SC-M4-05, fourth part: the signal values the window's host publishes
/// (the I/O tab's live Now column) are, at every frame, the run's own: the
/// start values, then each change from the moment the run's virtual time
/// reaches it, never before; so each input a scripted input sets shows at
/// its time. A signal is set by hand on the loaded program with `io.force`
/// (a line of the log; refused without a program). In a window the I/O tab
/// shows the live values and sets one by hand through its own field.
#[test]
#[allow(clippy::too_many_lines)]
fn sc_m4_05_signal_panel_shows_rule_inputs_at_their_times() {
    for (demo, station) in demos() {
        let host = host_run(&station, 100, None);
        let trace = &host.report.io_trace;
        assert!(!host.start_signals.is_empty(), "{demo}");
        for f in &host.frames {
            let mut want = host.start_signals.clone();
            for e in trace.iter().take_while(|e| e.t <= f.t) {
                match want
                    .iter_mut()
                    .find(|(n, _)| n.eq_ignore_ascii_case(&e.name))
                {
                    Some((_, v)) => *v = e.value,
                    None => want.push((e.name.clone(), e.value)),
                }
            }
            for (name, v) in &want {
                assert_eq!(
                    value_of(&f.signals, name),
                    Some(*v),
                    "{demo}: {name} at {} s",
                    f.t
                );
            }
            // One value per signal, however long the run.
            assert_eq!(f.signals.len(), want.len(), "{demo} at {} s", f.t);
        }
        // Each rule-driven input shows at the first frame at or after its
        // time, and not at the frame before it.
        let mut shown = 0;
        for e in trace
            .iter()
            .filter(|e| matches!(e.source, virtual_controller::io::IoSource::Rule(_)))
        {
            let k = host
                .frames
                .iter()
                .position(|f| f.t >= e.t)
                .expect("a frame after the input");
            assert_eq!(
                value_of(&host.frames[k].signals, &e.name),
                Some(e.value),
                "{demo}"
            );
            if k > 0 {
                assert_ne!(
                    value_of(&host.frames[k - 1].signals, &e.name),
                    Some(e.value),
                    "{demo}: {} shown before {} s",
                    e.name,
                    e.t
                );
            }
            shown += 1;
        }
        assert!(shown >= 4, "{demo}: {shown} rule-driven inputs");
    }

    // A signal set by hand, without a window (the controller in place).
    let station = plasmacut("station.ostation");
    let mut app = opened(&station);
    let mut ctx = Ctx {
        app: &mut app,
        settings: None,
    };
    let refused = api::run(
        &mut ctx,
        &Call::parse("io.force signal=diArcOk value=1").unwrap(),
    )
    .unwrap_err()
    .message;
    assert!(refused.contains("controller.load"), "{refused}");
    for line in [
        "controller.load",
        "controller.start",
        "controller.wait until=1",
    ] {
        engine(&mut app, &Call::parse(line).unwrap());
    }
    let said = engine(
        &mut app,
        &Call::parse("io.force signal=diarcok value=1").unwrap(),
    )
    .message;
    assert!(
        said.starts_with("signal diarcok set to 1 by hand — "),
        "{said}"
    );
    let handle = app.controller.handle().unwrap().clone();
    assert_eq!(value_of(&handle.signal_values(), "diArcOk"), Some(1.0));
    let log = engine(&mut app, &Call::new("controller.execlog")).rows;
    let by_hand: Vec<&String> = log
        .iter()
        .filter(|l| l.contains(" control ") && l.contains("set to 1 by hand"))
        .collect();
    assert_eq!(by_hand.len(), 1, "{log:#?}");
    assert!(by_hand[0].starts_with("1.000000 "), "{}", by_hand[0]);
    let mut ctx = Ctx {
        app: &mut app,
        settings: None,
    };
    for (line, says) in [
        ("io.force signal=diNowhere value=1", "no signal named"),
        ("io.force signal=diArcOk,doTorchOn value=1", "one signal"),
        ("io.force signal=diArcOk", "value"),
    ] {
        let e = api::run(&mut ctx, &Call::parse(line).unwrap()).unwrap_err();
        assert!(e.message.contains(says), "{line}: {}", e.message);
    }

    // In a window: the I/O tab's Now column shows the controller's values
    // while its run goes on (not before it starts), and sets a signal by
    // hand.
    let mut h = Headless::new(Startup {
        open: vec![station.clone()],
        ..Startup::default()
    });
    h.set_size(eframe::egui::vec2(1280.0, 3200.0));
    h.set_right_dock_width(900.0);
    h.show_io_tab();
    h.frames(2);
    let live_shown = |h: &Headless| {
        let head = tw(W::IoTabLiveHint).split("{}").next().unwrap_or_default();
        h.texts().iter().any(|t| t.starts_with(head))
    };
    assert!(!live_shown(&h), "live values before anything was loaded");
    h.run("controller.load").unwrap();
    h.frames(2);
    assert!(!live_shown(&h), "live values before the start");
    h.run("controller.pace rate=2").unwrap();
    h.run("controller.start").unwrap();
    let handle = h.app.automation.controller.handle().unwrap().clone();
    frames_until(&mut h, "the arc", |_| {
        value_of(&handle.signal_values(), "diArcOk") == Some(1.0)
    });
    h.run("controller.stop").unwrap();
    frames_until(&mut h, "the stop", |_| {
        handle.state().exec == ExecState::Stopped
    });
    h.frames(2);
    let state = handle.state();
    assert_eq!(state.cause, Some(StopCause::User));
    let hint = openstation_app::i18n::fill(
        tw(W::IoTabLiveHint),
        &[&format!("{:.3}", state.virtual_time_s.unwrap())],
    );
    assert!(h.texts().contains(&hint), "{hint}: {:#?}", h.texts());
    assert_eq!(now_cell(&h, "diArcOk"), "1");
    assert_eq!(now_cell(&h, "doTorchOn"), "1");
    // Set by hand through the tab's own field (Enter in the value runs it).
    assert!(h.type_into(Headless::io_field("force_signal"), "diArcOk"));
    assert!(h.type_into(Headless::io_field("force_value"), "0"));
    assert_eq!(
        h.console_commands().last().map(String::as_str),
        Some("io.force signal=diArcOk value=0")
    );
    frames_until(&mut h, "the value set by hand", |_| {
        value_of(&handle.signal_values(), "diArcOk") == Some(0.0)
    });
    h.frames(2);
    assert_eq!(now_cell(&h, "diArcOk"), "0");
    let log = h.run("controller.execlog").unwrap().rows;
    assert!(
        log.iter()
            .any(|l| l.contains(" control ") && l.contains("diArcOk set to 0 by hand")),
        "{log:#?}"
    );
}

/// A path's own run (Simulation, Simulate path) takes the Run tab's speed
/// override, as Simulate main does: it is the one station run
/// (`program::run_station`) of that path at that override, from the same
/// posture.
#[test]
fn a_paths_own_run_takes_the_run_tabs_speed_override() {
    let mut h = Headless::new(Startup::default());
    h.set_size(eframe::egui::vec2(1280.0, 3200.0));
    h.set_right_dock_width(560.0);
    h.show_run_tab();
    h.frames(2);
    let path = h.app.automation.state.program.paths[0].name.clone();
    // The one station run, of that path at 50 %, from the same posture.
    let want = program::run_station(
        &h.app.automation.state,
        &program::RunConfig::new(&path, 50),
        &program::RunControls::default(),
    )
    .unwrap();
    h.set_station_run_speed(50.0);
    h.frames(1);
    assert!(h.click_text(tw(W::SimulatePath)), "{:#?}", h.texts());
    assert!(h.settle());
    let sim = h.app.automation.last_sim.as_ref().expect("the path's run");
    assert!(sim.report.error.is_none());
    let run = sim.run().expect("the run's settings");
    assert!(run.entry.eq_ignore_ascii_case(&path), "{}", run.entry);
    assert_eq!(run.speed_override, 0.5);
    assert_eq!(sim.report.log, want.report.log);
    assert_eq!(
        sim.report.cycle_time_s.to_bits(),
        want.report.cycle_time_s.to_bits()
    );
}

/// The window's status bar says where the controller is in the Controller
/// tab's words (the virtual time to the millisecond, `Module:line in
/// Routine`) after a `controller.*` command, while the command's answer and
/// the Command line keep the engine's sentence (six decimals, the column).
#[test]
fn the_status_bar_words_the_controller_as_its_tab_and_the_engine_keeps_its_sentence() {
    let mut h = Headless::new(Startup {
        open: vec![plasmacut("station.ostation")],
        ..Startup::default()
    });
    h.show_console();
    h.frames(2);
    let said = h.run("controller.load").unwrap().message;
    let handle = h.app.automation.controller.handle().unwrap().clone();
    let pp = handle.state().program_pointer.unwrap();
    assert!(
        said.ends_with(&format!(
            " — stopped: not started at 0.000000 s, program pointer {}:{}:{} in {}",
            pp.module, pp.begin.0, pp.begin.1, pp.routine
        )),
        "{said}"
    );
    let what = said.split_once(" — ").unwrap().0;
    assert_eq!(
        h.status(),
        format!(
            "{what} — {} at 0.000 s, program pointer {}:{} in {}",
            tw(W::VcNotStarted),
            pp.module,
            pp.begin.0,
            pp.routine
        )
    );
    h.frames(1);
    assert!(
        h.console_lines().iter().any(|l| l.contains(&said)),
        "{:#?}",
        h.console_lines()
    );
    // Stopped in the middle of the run.
    h.run("controller.pace rate=4").unwrap();
    h.run("controller.start").unwrap();
    frames_until(&mut h, "half a second of the run", |_| {
        handle.state().virtual_time_s.unwrap_or(0.0) > 0.5
    });
    let said = h.run("controller.stop").unwrap().message;
    let state = handle.state();
    let t = state.virtual_time_s.unwrap();
    let pp = state.program_pointer.unwrap();
    assert!(
        said.contains(&format!(
            "stopped at {t:.6} s, program pointer {}:{}:",
            pp.module, pp.begin.0
        )),
        "{said}"
    );
    assert_eq!(
        h.status(),
        format!(
            "stopped — {} at {t:.3} s, program pointer {}:{} in {}",
            tw(W::VcStoppedUser),
            pp.module,
            pp.begin.0,
            pp.routine
        )
    );
}
