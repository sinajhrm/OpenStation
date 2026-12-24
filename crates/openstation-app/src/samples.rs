//! The north-star demo stations, built by engine commands.
//!
//! Each builder drives the same commands a user types (`station.new`,
//! `shape`, `import`, `place`, `rapid.write`, `io.signal.add`, `io.react`,
//! `program.runs`) on a fresh [`AppAutomation`] through [`api::run`], so
//! every step it takes is a step of the Command line, a script or an AI
//! client. The committed station files under `e2e/northstar/` are what
//! these builders save (`archive::save_text`); a test keeps them equal and
//! `OPENSTATION_BLESS=1` writes them again.
//!
//! The demos are synthetic: every name, signal, dimension and timing is
//! invented for the project (docs/north-star.md). The cells' behaviour
//! (PlasmaCut-01: the arc answers 0.3 s after the torch is switched on, and
//! drops 0.05 s after it is switched off; PickAndPlace-01: the feeder, the
//! photo-eye and a stray object) is a simulation convention, not a measured
//! cell.
// ASSUMPTION: A-NS1 - the arc-on (0.3 s) and arc-off (0.05 s) answers of
// the PlasmaCut-01 cell are invented simulation timings, not the timing of
// any real torch or controller (docs/decisions.md, package M4-d1b).
// ASSUMPTION: A-NS2 - the tool data the two programs write (tTorch 400 mm
// and 4 kg, tGripper 120 mm and 0.8 kg) are plausible invented values; only
// the structure of tooldata is from the manual (docs/decisions.md, package
// M4-d1b).
// ASSUMPTION: A-NS3 - the torch cuts on the CAD edge with no kerf offset, so
// that "the cut lies on the hole's edge" is literal; a real plasma program
// offsets by half the kerf (docs/decisions.md, package M4-d1b).

use crate::api::{self, Call, Ctx, Outcome};
use crate::hook::AppAutomation;
use crate::state::AppState;

/// The hand-written program of PlasmaCut-01 (the authoritative text).
pub const PLASMACUT01_MOD: &str =
    include_str!("../../../e2e/northstar/plasmacut-01/PlasmaCut01.mod");

/// The hand-written program of PickAndPlace-01 (the authoritative text).
pub const PICKPLACE01_MOD: &str =
    include_str!("../../../e2e/northstar/pickandplace-01/PickPlace01.mod");

/// The robot of PickAndPlace-01: the IRB 1200-7/0.7 of the catalogue of
/// verified robots.
pub const PICKPLACE_ROBOT: &str = "irb1200-7-0.7";

/// The bench of PickAndPlace-01.
pub const BENCH: &str = "Bench";

/// The nest the part is picked from in PickAndPlace-01.
pub const PICK_NEST: &str = "PickNest";

/// The nest the part is placed in in PickAndPlace-01.
pub const PLACE_NEST: &str = "PlaceNest";

/// The photo-eye beside the pick nest in PickAndPlace-01 (drawn only; the
/// signal it stands for is `diPartPresent`).
pub const PHOTO_EYE: &str = "PhotoEye";

/// The STEP plate of PlasmaCut-01: the committed sample part, 300 x 200 x
/// 10 mm with four 30 mm holes (kept equal to its generator by a test of
/// `station-model`).
const PLASMA_PLATE_STEP: &str = include_str!("../../../e2e/samples/plasma-plate.step");

/// The name of the plate part in PlasmaCut-01.
pub const PLASMA_PLATE: &str = "PlasmaPlate";

/// The name of the cutting table in PlasmaCut-01.
pub const CUT_TABLE: &str = "CutTable";

/// A built station and what each command said while building it.
pub struct Built {
    /// The station.
    pub state: AppState,
    /// Each command the builder ran, with its outcome, in order.
    pub said: Vec<(Call, Outcome)>,
}

/// The steps of a build on one [`AppAutomation`].
struct Builder {
    app: AppAutomation,
    said: Vec<(Call, Outcome)>,
}

impl Builder {
    fn new() -> Self {
        Self {
            app: AppAutomation::default(),
            said: Vec::new(),
        }
    }

    /// Run one command; its refusal names the command.
    fn run(&mut self, call: Call) -> Result<&Outcome, String> {
        let mut ctx = Ctx {
            app: &mut self.app,
            settings: None,
        };
        let outcome = api::run(&mut ctx, &call)
            .map_err(|e| format!("building the sample failed at {}: {e}", call.outline()))?;
        self.said.push((call, outcome));
        self.said
            .last()
            .map(|(_, o)| o)
            .ok_or_else(|| "building the sample lost a step".to_owned())
    }

    /// The name of the object added last.
    fn last_object(&self) -> Result<String, String> {
        self.app
            .state
            .station
            .objects()
            .last()
            .map(|o| o.name.clone())
            .ok_or_else(|| "building the sample made no object".to_owned())
    }

    fn done(self) -> Built {
        Built {
            state: self.app.state,
            said: self.said,
        }
    }
}

/// PlasmaCut-01 without its program: the robot (IRB 4600-40/2.55, target
/// RobotWare 6.10.01, start joints 0, 0, 0, 0, 30, 0 degrees), the cutting
/// table, the STEP plate, the signals `doTorchOn` and `diArcOk` and the two
/// scripted inputs of the arc. No code, no tool, no work object: the start
/// of the station built visually.
///
/// # Errors
/// The command that failed, with its reason.
pub fn plasmacut_01_bare_built() -> Result<Built, String> {
    let mut b = Builder::new();
    plasmacut_cell(&mut b)?;
    Ok(b.done())
}

/// PlasmaCut-01 complete: the bare station, its program
/// ([`PLASMACUT01_MOD`], taken into the station by `rapid.write`), run as
/// written (`program.runs from=code`).
///
/// # Errors
/// The command that failed, with its reason.
pub fn plasmacut_01_built() -> Result<Built, String> {
    let mut b = Builder::new();
    plasmacut_cell(&mut b)?;
    b.run(Call::new("rapid.write").with("text", PLASMACUT01_MOD))?;
    b.run(Call::new("program.runs").with("from", "code"))?;
    Ok(b.done())
}

/// [`plasmacut_01_built`]'s station.
///
/// # Errors
/// As [`plasmacut_01_built`].
pub fn plasmacut_01() -> Result<AppState, String> {
    plasmacut_01_built().map(|b| b.state)
}

/// A failure-injection variant of PlasmaCut-01: the same station, with the
/// arc's answer to the torch scripted so that hole 3's strike fails.
///
/// The k-th time `doTorchOn` becomes 1 is the k-th strike: hole 1 is the
/// first, hole 2 the second, hole 3 the third; a strike again from the
/// error handler is the fourth, and hole 4 then strikes fifth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    /// The arc answers strikes 1, 2 and from 4 on: hole 3's first strike
    /// times out, the handler strikes again and `RETRY` succeeds.
    ArcRetry,
    /// The arc answers strikes 1 and 2 only: hole 3 times out twice and
    /// the run stops with the timeout's error.
    ArcFails,
}

impl Variant {
    /// The variant's name, as its files are named (`variants/<name>.*`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::ArcRetry => "arc-retry",
            Self::ArcFails => "arc-fails",
        }
    }

    /// The strikes the arc answers, as `io.react`'s occurrence arguments.
    fn strikes(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::ArcRetry => &[("nth", "1"), ("nth", "2"), ("from", "4")],
            Self::ArcFails => &[("nth", "1"), ("nth", "2")],
        }
    }
}

/// [`plasmacut_01_variant_built`]'s station.
///
/// # Errors
/// As [`plasmacut_01_variant_built`].
pub fn plasmacut_01_variant(variant: Variant) -> Result<AppState, String> {
    plasmacut_01_variant_built(variant).map(|b| b.state)
}

/// PlasmaCut-01 with the arc's answer of `variant`: the complete station
/// (program run as written), with one scripted input per answered strike
/// (`io.react ... nth=` / `from=`) in place of the one that answers every
/// strike; the arc still drops 0.05 s after the torch is switched off.
///
/// # Errors
/// The command that failed, with its reason.
pub fn plasmacut_01_variant_built(variant: Variant) -> Result<Built, String> {
    let mut b = Builder::new();
    plasmacut_cell_with(&mut b, variant.strikes())?;
    b.run(Call::new("rapid.write").with("text", PLASMACUT01_MOD))?;
    b.run(Call::new("program.runs").with("from", "code"))?;
    Ok(b.done())
}

/// [`plasmacut_01_bare_built`]'s station.
///
/// # Errors
/// As [`plasmacut_01_bare_built`].
pub fn plasmacut_01_bare() -> Result<AppState, String> {
    plasmacut_01_bare_built().map(|b| b.state)
}

/// The cell of PlasmaCut-01: everything but the program; the arc answers
/// every strike.
fn plasmacut_cell(b: &mut Builder) -> Result<(), String> {
    plasmacut_cell_with(b, &[])
}

/// The cell of PlasmaCut-01 with the arc answering the strikes `strikes`
/// names (`io.react`'s `nth=` / `from=`, one scripted input each); none
/// named: one scripted input that answers every strike.
fn plasmacut_cell_with(b: &mut Builder, strikes: &[(&str, &str)]) -> Result<(), String> {
    b.run(
        Call::new("station.new")
            .with("name", "PlasmaCut-01")
            .with("table", "false")
            .with("robot", "irb4600-40-2.55")
            .with("robotware", "6.10.01"),
    )?;
    b.run(Call::new("robot.joints").with("deg", "0,0,0,0,30,0"))?;
    // The table: 800 x 600 mm, its top at z = 700, its corner at world
    // (1200, -400); a box has its low corner at `at`.
    b.run(
        Call::new("shape")
            .with("kind", "box")
            .with("size", "800,600,700")
            .with("at", "1200,-400,0"),
    )?;
    let table = b.last_object()?;
    b.run(
        Call::new("rename")
            .with("name", table)
            .with("to", CUT_TABLE),
    )?;
    import_plate(b)?;
    let plate = b.last_object()?;
    b.run(
        Call::new("rename")
            .with("name", plate)
            .with("to", PLASMA_PLATE),
    )?;
    // The plate's corner at world (1450, -100, 700): on the table, at
    // (250, 300, 0) of the work object the program puts on the table's
    // corner.
    b.run(
        Call::new("place")
            .with("objects", PLASMA_PLATE)
            .with("at", "1450,-100,700")
            .with("frame", "world"),
    )?;
    b.run(
        Call::new("io.signal.add")
            .with("names", "doTorchOn")
            .with("type", "do"),
    )?;
    b.run(
        Call::new("io.signal.add")
            .with("names", "diArcOk")
            .with("type", "di"),
    )?;
    let arc_on = || {
        Call::new("io.react")
            .with("when", "doTorchOn")
            .with("becomes", "1")
            .with("after", "0.3")
            .with("signal", "diArcOk")
            .with("value", "1")
    };
    if strikes.is_empty() {
        b.run(arc_on())?;
    }
    for (occurrence, k) in strikes {
        b.run(arc_on().with(occurrence, k))?;
    }
    b.run(
        Call::new("io.react")
            .with("when", "doTorchOn")
            .with("becomes", "0")
            .with("after", "0.05")
            .with("signal", "diArcOk")
            .with("value", "0"),
    )?;
    Ok(())
}

/// PickAndPlace-01 without its program: the robot (IRB 1200-7/0.7, target
/// RobotWare 6.10.01, start joints 0, 0, 0, 0, 30, 0 degrees), the bench,
/// the two nests, the photo-eye, the signals `doGripper`, `doFeedReq` and
/// `diPartPresent` and the four scripted inputs of the cell. No code, no
/// work object, and New station's default tool in place of the program's
/// gripper: the start of the station built visually.
///
/// # Errors
/// The command that failed, with its reason.
pub fn pickandplace_01_bare_built() -> Result<Built, String> {
    let mut b = Builder::new();
    pickandplace_cell(&mut b)?;
    Ok(b.done())
}

/// [`pickandplace_01_bare_built`]'s station.
///
/// # Errors
/// As [`pickandplace_01_bare_built`].
pub fn pickandplace_01_bare() -> Result<AppState, String> {
    pickandplace_01_bare_built().map(|b| b.state)
}

/// PickAndPlace-01 complete: the bare station, its program
/// ([`PICKPLACE01_MOD`], taken into the station by `rapid.write`), run as
/// written (`program.runs from=code`).
///
/// # Errors
/// The command that failed, with its reason.
pub fn pickandplace_01_built() -> Result<Built, String> {
    let mut b = Builder::new();
    pickandplace_cell(&mut b)?;
    b.run(Call::new("rapid.write").with("text", PICKPLACE01_MOD))?;
    b.run(Call::new("program.runs").with("from", "code"))?;
    Ok(b.done())
}

/// [`pickandplace_01_built`]'s station.
///
/// # Errors
/// As [`pickandplace_01_built`].
pub fn pickandplace_01() -> Result<AppState, String> {
    pickandplace_01_built().map(|b| b.state)
}

/// Make a box of `size` with its low corner at `at` (world) and name it.
fn named_box(b: &mut Builder, name: &str, size: &str, at: &str) -> Result<(), String> {
    b.run(
        Call::new("shape")
            .with("kind", "box")
            .with("size", size)
            .with("at", at),
    )?;
    let made = b.last_object()?;
    b.run(Call::new("rename").with("name", made).with("to", name))?;
    Ok(())
}

/// The cell of PickAndPlace-01: everything but the program.
///
/// The feeder brings a part 1.5 s after the request; the photo-eye sees it
/// until the gripper has lifted it out of the beam (0.4 s after the grip);
/// a stray object crosses the beam 0.8 s to 0.9 s after the grip, which the
/// program's interrupt reports as unexpected.
// ASSUMPTION: A-NS6 - the PickAndPlace-01 cell's timings (the part 1.5 s
// after the request, out of the beam 0.4 s after the grip, the stray object
// 0.8 s to 0.9 s after it) are invented simulation timings, not any cell's
// (docs/decisions.md, package M4-d3).
fn pickandplace_cell(b: &mut Builder) -> Result<(), String> {
    b.run(
        Call::new("station.new")
            .with("name", "PickAndPlace-01")
            .with("table", "false")
            .with("robot", PICKPLACE_ROBOT)
            .with("robotware", "6.10.01"),
    )?;
    b.run(Call::new("robot.joints").with("deg", "0,0,0,0,30,0"))?;
    // The bench: 400 x 800 mm, its top at z = 100, its corner at world
    // (250, -400); a box has its low corner at `at`.
    named_box(b, BENCH, "400,800,100", "250,-400,0")?;
    // The nests: 100 x 100 x 20 mm on the bench, their top at z = 120 and
    // their corners where the program's work objects are.
    named_box(b, PICK_NEST, "100,100,20", "350,-250,100")?;
    named_box(b, PLACE_NEST, "100,100,20", "350,200,100")?;
    // The photo-eye: a cylinder of radius 10 mm and height 40 mm standing on
    // the bench beside the pick nest (a cylinder stands on its base centre).
    b.run(
        Call::new("shape")
            .with("kind", "cylinder")
            .with("radius", "10")
            .with("height", "40")
            .with("at", "470,-200,100"),
    )?;
    let eye = b.last_object()?;
    b.run(Call::new("rename").with("name", eye).with("to", PHOTO_EYE))?;
    for (name, kind) in [
        ("doGripper", "do"),
        ("doFeedReq", "do"),
        ("diPartPresent", "di"),
    ] {
        b.run(
            Call::new("io.signal.add")
                .with("names", name)
                .with("type", kind),
        )?;
    }
    for (when, after, value) in [
        ("doFeedReq", "1.5", "1"),
        ("doGripper", "0.4", "0"),
        ("doGripper", "0.8", "1"),
        ("doGripper", "0.9", "0"),
    ] {
        b.run(
            Call::new("io.react")
                .with("when", when)
                .with("becomes", "1")
                .with("after", after)
                .with("signal", "diPartPresent")
                .with("value", value),
        )?;
    }
    Ok(())
}

/// Import the committed plate through `import`, from a copy in a folder of
/// its own under the system's temporary folder (the command reads a file;
/// the part is named after it, `plasma-plate`). The copy is removed after.
fn import_plate(b: &mut Builder) -> Result<(), String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("openstation-sample-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| {
        format!(
            "building the sample failed: the folder {} cannot be made ({e})",
            dir.display()
        )
    })?;
    let file = dir.join("plasma-plate.step");
    let result = std::fs::write(&file, PLASMA_PLATE_STEP)
        .map_err(|e| {
            format!(
                "building the sample failed: {} cannot be written ({e})",
                file.display()
            )
        })
        .and_then(|()| {
            b.run(Call::new("import").with("path", file.display()))
                .map(|_| ())
        });
    // A copy left behind in the temporary folder harms nothing.
    let _ = std::fs::remove_dir_all(&dir);
    result
}

// ---- The bundled samples (File > Open sample, `sample.open`) ----------------
//
// PlasmaCut-01 ships inside the program: the committed station file, read
// at build time, so an installed copy needs no repository folder and no
// download. It opens as an untitled station (no file path), so nothing is
// written until the user saves, and Save asks where. A test keeps the file
// equal to what `plasmacut_01()` builds (docs/decisions.md, package REL-a5).

/// PlasmaCut-01's station file, as committed (`station.ostation`: meshes
/// inline, so it needs no other file).
pub const PLASMACUT_01: &str = include_str!("../../../e2e/northstar/plasmacut-01/station.ostation");

/// The names `sample.open name=` takes, in the order `help` lists them.
pub const SAMPLE_NAMES: [&str; 3] = ["plasmacut-01", "demo", "cell"];

/// A sample OpenStation carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleId {
    /// The north-star demo PlasmaCut-01: robot, table, plate, signals and
    /// the cutting program, run as written.
    PlasmaCut01,
    /// The small built-in demo station the window starts with.
    Demo,
    /// The synthetic controller backup (File > Open sample cell).
    Cell,
}

impl SampleId {
    /// The sample of a `sample.open name=` word (case ignored).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "plasmacut-01" => Some(Self::PlasmaCut01),
            "demo" => Some(Self::Demo),
            "cell" => Some(Self::Cell),
            _ => None,
        }
    }

    /// Its `sample.open name=` word.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::PlasmaCut01 => "plasmacut-01",
            Self::Demo => "demo",
            Self::Cell => "cell",
        }
    }
}

/// The folder the synthetic sample backup is written to before it opens:
/// `OpenStation/sample-cell` under the system's temporary folder (never a
/// folder of the user's).
#[must_use]
pub fn sample_cell_dir() -> std::path::PathBuf {
    std::env::temp_dir().join("OpenStation").join("sample-cell")
}

/// Open a sample as a station without a file path: PlasmaCut-01 from the
/// file inside the program, the demo station, or the sample backup (written
/// to [`sample_cell_dir`] once, then opened from there).
///
/// # Errors
/// Why the sample could not be read or written, as a sentence.
pub fn open_sample(id: SampleId) -> Result<AppState, String> {
    let mut state = match id {
        SampleId::PlasmaCut01 => crate::archive::load_text(PLASMACUT_01).map_err(|e| {
            format!("the sample PlasmaCut-01 inside this program cannot be read: {e}")
        })?,
        SampleId::Demo => AppState::demo(),
        SampleId::Cell => {
            let dir = sample_cell_dir();
            write_sample_cell(&dir)?;
            let cell = crate::imported::ImportedCell::open(&dir).map_err(|e| {
                format!("the sample cell in {} cannot be opened: {e}", dir.display())
            })?;
            AppState::from_backup(cell)
        }
    };
    state.station_path = None;
    state.mark_saved();
    Ok(state)
}

/// Write the sample backup into `dir` unless it is there: into a folder of
/// its own beside it first, then renamed, so that another OpenStation (or
/// test) opening the sample at the same moment never reads half of it.
fn write_sample_cell(dir: &std::path::Path) -> Result<(), String> {
    if dir.exists() {
        return Ok(());
    }
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let fresh = dir.with_file_name(format!("sample-cell-{}-{n}.part", std::process::id()));
    let _ = std::fs::remove_dir_all(&fresh);
    if let Err(e) = crate::imported::write_sample_backup(&fresh) {
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(format!(
            "the sample cell cannot be written to {}: {e}",
            fresh.display()
        ));
    }
    match std::fs::rename(&fresh, dir) {
        Ok(()) => Ok(()),
        // Another one was faster: its copy is the same.
        Err(_) if dir.exists() => {
            let _ = std::fs::remove_dir_all(&fresh);
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&fresh);
            Err(format!(
                "the sample cell cannot be put in {}: {e}",
                dir.display()
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::api::{self, Call, Ctx};
    use crate::hook::AppAutomation;

    /// The file inside the program is one this build reads, its station is
    /// PlasmaCut-01 as the builder makes it (the robot, the table, the
    /// plate, the signals, the program run as written), and its program
    /// builds with no error.
    #[test]
    fn embedded_sample_loads_and_builds_clean() {
        let state = open_sample(SampleId::PlasmaCut01).unwrap();
        assert_eq!(state.station_path, None);
        assert!(!state.is_dirty());
        assert_eq!(state.station_name.as_deref(), Some("PlasmaCut-01"));
        assert_eq!(
            state.robot.as_ref().map(|r| r.description.id),
            Some("irb4600-40-2.55")
        );
        for part in [PLASMA_PLATE, CUT_TABLE] {
            assert!(state.object_by_name(part).is_ok(), "{part}");
        }
        let signals: Vec<&str> = state.io.signals.iter().map(|s| s.name.as_str()).collect();
        assert!(
            signals.contains(&"doTorchOn") && signals.contains(&"diArcOk"),
            "{signals:?}"
        );
        let mut app = AppAutomation::new(state);
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        let checked = api::run(&mut ctx, &Call::new("program.check")).unwrap();
        assert!(
            checked.message.starts_with("builds"),
            "{}: {:?}",
            checked.message,
            checked.rows
        );
    }

    /// Every name `sample.open` lists is a sample, and only those.
    #[test]
    fn sample_names_and_ids_agree() {
        for name in SAMPLE_NAMES {
            let id = SampleId::from_name(name).unwrap();
            assert_eq!(id.name(), name);
        }
        assert_eq!(
            SampleId::from_name("PlasmaCut-01"),
            Some(SampleId::PlasmaCut01)
        );
        assert_eq!(SampleId::from_name("nope"), None);
    }
}
