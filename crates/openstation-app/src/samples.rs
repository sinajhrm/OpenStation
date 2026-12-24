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
//! invented for the project (docs/north-star.md). The cell's behaviour
//! (the arc answers 0.3 s after the torch is switched on, and drops 0.05 s
//! after it is switched off) is a simulation convention, not a measured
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

/// The hand-written program of PickAndPlace-01 (its station follows in a
/// later package).
pub const PICKPLACE01_MOD: &str =
    include_str!("../../../e2e/northstar/pickandplace-01/PickPlace01.mod");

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
