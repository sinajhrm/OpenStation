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
//! error.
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
use fuzzkit::golden;
use glam::DVec3;
use openstation_app::api::{self, Call, Ctx, Outcome};
use openstation_app::archive;
use openstation_app::expect::{self, Expectations, IoFact, PierceExpect, RunFacts};
use openstation_app::hook::AppAutomation;
use openstation_app::jsonio::{self, Json};
use openstation_app::program;
use openstation_app::samples::{self, Variant};
use std::path::{Path, PathBuf};
use std::process::Command;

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
    samples::PLASMACUT01_MOD
        .lines()
        .enumerate()
        .find_map(|(i, line)| {
            let col = line.find(statement)?;
            line[..col]
                .chars()
                .all(char::is_whitespace)
                .then(|| format!("PlasmaCut01:{}:{}", i + 1, col + 1))
        })
        .unwrap_or_else(|| panic!("PlasmaCut01.mod has no statement {statement}"))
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
