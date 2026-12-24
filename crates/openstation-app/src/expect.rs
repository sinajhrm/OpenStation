//! Expectations of a run, and the check of a run against them
//! (`sim.expect`, the north-star tests).
//!
//! An expectations file (`expected.json`, format `openstation-expect`,
//! version 1) is written by hand. Every key is optional and a check runs
//! only when its key is there, so one checker serves every program: a
//! station's or a backup's run, a demo and its failure variants. A key that
//! is there but whose data the run does not have (a rim check on a run
//! without its trajectory) is a finding of its own; it never passes
//! silently. A key the format does not know is refused, so a misspelt key
//! cannot switch a check off.
//!
//! The checker works on neutral facts of a run ([`RunFacts`]), not on the
//! application, so that a run collected another way (restored from a
//! backup, observed through a controller's interface) is checked by the
//! same code. The format and the reasons for every tolerance are in
//! docs/decisions.md, package M4-d1b.
//!
//! The keys:
//!
//! - `robotware`: the program builds for this RobotWare with no diagnostic
//!   of any severity (a station: the text it runs; a backup: its task).
//! - `error`: `null` - the run ended without an error; a text - the run
//!   ended with an error whose message holds it.
//! - `final`: `{ "at_target", "tol_mm", "tol_deg" }` - the run ended without
//!   an error, with the tool's centre point on the station target (position
//!   and orientation within the tolerances, from the final joints through
//!   the robot model) in the configuration the target is written with.
//! - `io`: `[[signal, value, source], ...]` - the complete I/O trace in
//!   order, nothing more and nothing missing; `source` is `program`,
//!   `rule`, `answer`, `delayed`, `pulse` or `by hand`.
//! - `rule_delays`: `true` - every change a scripted input made came its
//!   rule's delay after the change that set it off (within 1e-9 s).
//! - `cycle`: `{ "lower_bound_s", "nominal_s", "tol_rel", "measured_with" }`:
//!   the cycle time is at least the bound, and within `tol_rel` (0.02 when
//!   not given) of the nominal one; either may be left out.
//! - `log`: `{ "must_contain_in_order", "must_not_contain", "exactly" }` -
//!   texts the execution log holds in this order, texts it never holds, and
//!   `[text, n]`: exactly `n` lines hold the text.
//! - `rims`: `[{ "part", "near_target", "moves", "start_target",
//!   "radius_mm", "tol_mm", "min_sweep_deg" }]` - the tool's centre point,
//!   computed from the joints of every sample of the named moves, lies on
//!   the part's hole edge nearest the target.
//! - `pierce`: `[{ "target", "part" }]` - the target stands exactly (bit
//!   for bit) on the centre of the part's hole edge nearest it, tool axis
//!   down.
//! - `note` (top level) and `cycle.measured_with`: words for the reader;
//!   not checked.

use crate::hook::AppAutomation;
use crate::jsonio::{self, Json};
use crate::state::AppState;
use glam::DVec3;
use station_model::scene::Pose;
use std::path::Path;
use virtual_controller::exec::TrajSample;

/// The `format` of an expectations file.
pub const FORMAT: &str = "openstation-expect";

/// The highest `version` this build reads.
pub const VERSION: f64 = 1.0;

/// The cycle-time tolerance when `cycle.tol_rel` is not given: 2 % of the
/// nominal cycle time (a project choice, docs/decisions.md, package
/// M4-d1b).
// ASSUMPTION: A-NS4 - 2 % is the project's choice for the cycle time of a
// deterministic run, not an ABB figure (docs/decisions.md, package M4-d1b).
pub const DEFAULT_CYCLE_TOL_REL: f64 = 0.02;

/// How close (s) a scripted input's delay must be to its rule's: the
/// virtual clock adds the delay exactly, so this only absorbs the last bit.
pub const RULE_DELAY_TOL_S: f64 = 1e-9;

/// How near (mm, in the plane) a target must be to a hole's centre for the
/// hole to be the target's.
pub const HOLE_SEARCH_MM: f64 = 1.0;

/// How exactly a pierce target's tool axis must point straight down: the
/// tool's Z against world -Z.
pub const PIERCE_AXIS_TOL: f64 = 1e-12;

/// The keys of an expectations file that name checks, in the order the
/// checks run.
pub const CHECK_KEYS: [&str; 9] = [
    "robotware",
    "error",
    "final",
    "io",
    "rule_delays",
    "cycle",
    "log",
    "rims",
    "pierce",
];

/// What a run is expected to show. Each field is one key of the file; a
/// field left `None` is a check that does not run.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Expectations {
    /// `robotware`: the RobotWare the program builds clean for.
    pub robotware: Option<String>,
    /// `error`: `Some(None)` - no error; `Some(Some(text))` - an error whose
    /// message holds the text.
    pub error: Option<Option<String>>,
    /// `final`: where the run ends.
    pub final_at: Option<FinalExpect>,
    /// `io`: the complete I/O trace in order.
    pub io: Option<Vec<IoExpect>>,
    /// `rule_delays`: scripted inputs come at their rules' delays.
    pub rule_delays: Option<bool>,
    /// `cycle`: the cycle time's bounds.
    pub cycle: Option<CycleExpect>,
    /// `log`: what the execution log holds.
    pub log: Option<LogExpect>,
    /// `rims`: cuts on the edges of holes.
    pub rims: Option<Vec<RimExpect>>,
    /// `pierce`: targets on the centres of holes.
    pub pierce: Option<Vec<PierceExpect>>,
}

/// `final`: the run ends on a target.
#[derive(Debug, Clone, PartialEq)]
pub struct FinalExpect {
    /// The station target the tool's centre point ends on.
    pub at_target: String,
    /// Position tolerance, mm.
    pub tol_mm: f64,
    /// Orientation tolerance, degrees.
    pub tol_deg: f64,
}

/// One expected change of a signal.
#[derive(Debug, Clone, PartialEq)]
pub struct IoExpect {
    /// The signal, as the program or the rule writes it.
    pub signal: String,
    /// The value it changes to.
    pub value: f64,
    /// Where the change comes from: `program`, `rule`, `answer`,
    /// `delayed`, `pulse` or `by hand`.
    pub source: String,
}

/// `cycle`: bounds of the cycle time.
#[derive(Debug, Clone, PartialEq)]
pub struct CycleExpect {
    /// The cycle time is at least this (s).
    pub lower_bound_s: Option<f64>,
    /// The cycle time measured on a verified run (s).
    pub nominal_s: Option<f64>,
    /// How far from `nominal_s` it may be, as a share of it.
    pub tol_rel: f64,
}

/// `log`: what the execution log holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogExpect {
    /// Texts found in this order (each after the one before it).
    pub must_contain_in_order: Vec<String>,
    /// Texts found nowhere.
    pub must_not_contain: Vec<String>,
    /// `(text, n)`: exactly `n` lines hold the text.
    pub exactly: Vec<(String, usize)>,
}

/// One cut on the edge of a hole.
#[derive(Debug, Clone, PartialEq)]
pub struct RimExpect {
    /// The part with the hole.
    pub part: String,
    /// The station target nearest the hole's centre (the pierce point).
    pub near_target: String,
    /// The moves of the cut: the start of their instruction text
    /// (`MoveC pH1E90`).
    pub moves: Vec<String>,
    /// The target the cut starts and ends on.
    pub start_target: String,
    /// The hole's radius, mm.
    pub radius_mm: f64,
    /// Every tolerance of the check, mm.
    pub tol_mm: f64,
    /// The cut sweeps at least this angle, degrees.
    pub min_sweep_deg: f64,
}

/// One pierce target on the centre of a hole.
#[derive(Debug, Clone, PartialEq)]
pub struct PierceExpect {
    /// The station target.
    pub target: String,
    /// The part with the hole.
    pub part: String,
}

/// One way a run did not meet its expectations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// What was checked.
    pub what: String,
    /// What was expected.
    pub expected: String,
    /// What the run gave.
    pub got: String,
}

impl Finding {
    fn new(what: impl Into<String>, expected: impl Into<String>, got: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            expected: expected.into(),
            got: got.into(),
        }
    }

    /// A check whose key is there but whose data this run does not have.
    fn unavailable(what: &str, data: &str) -> Self {
        Self::new(what, data, "not available from this run source".to_owned())
    }
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: expected {}, got {}",
            self.what, self.expected, self.got
        )
    }
}

/// One change of a signal in a run.
#[derive(Debug, Clone, PartialEq)]
pub struct IoFact {
    /// Virtual time, s.
    pub t_s: f64,
    /// The signal.
    pub signal: String,
    /// The value it changed to.
    pub value: f64,
    /// Where the change came from: `program`, `rule`, `answer`, `delayed`,
    /// `pulse` or `by hand` (a source a later controller adds: `other`).
    pub source: String,
    /// The scripted input's number, for a change a rule made.
    pub rule: Option<u32>,
}

/// One timed instruction of a run (a move, a wait, a signal change).
#[derive(Debug, Clone, PartialEq)]
pub struct MarkFact {
    /// When it started, s.
    pub t_start: f64,
    /// When it ended, s.
    pub t_end: f64,
    /// Its instruction text as written.
    pub text: String,
}

/// The robot's motion in a run.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MotionFacts {
    /// The sampled joints.
    pub trajectory: Vec<TrajSample>,
    /// The timed instructions, in order.
    pub marks: Vec<MarkFact>,
}

/// What a run showed, however it was collected.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RunFacts {
    /// The routine it ran.
    pub entry: String,
    /// The error that ended it, if one did.
    pub error: Option<String>,
    /// The joints it ended with (rad).
    pub final_joints_rad: Option<[f64; 6]>,
    /// Every signal change, in order.
    pub io: Vec<IoFact>,
    /// Its cycle time, s.
    pub cycle_time_s: f64,
    /// The canonical text of its execution log.
    pub log_text: Option<String>,
    /// Its motion, when the source has it.
    pub motion: Option<MotionFacts>,
}

impl RunFacts {
    /// The facts of the last run of `app` (the station's or the opened
    /// backup's); `None` before the first run. A backup's run has no
    /// motion facts: its instructions live in several modules.
    #[must_use]
    pub fn from_app(app: &AppAutomation) -> Option<Self> {
        let sim = app.last_sim.as_ref()?;
        let report = &sim.report;
        let io = report
            .io_trace
            .iter()
            .map(|e| {
                let (source, rule) = source_of(e.source);
                IoFact {
                    t_s: e.t,
                    signal: e.name.clone(),
                    value: e.value,
                    source,
                    rule,
                }
            })
            .collect();
        let motion = app.state.cell.is_none().then(|| MotionFacts {
            trajectory: report.trajectory.clone(),
            marks: report
                .marks
                .iter()
                .map(|m| MarkFact {
                    t_start: m.t_start,
                    t_end: m.t_end,
                    text: sim
                        .source
                        .get(m.span.start..m.span.end)
                        .unwrap_or_default()
                        .to_owned(),
                })
                .collect(),
        });
        Some(Self {
            entry: sim
                .run()
                .map_or_else(|| "main".to_owned(), |r| r.entry.clone()),
            error: report.error.as_ref().map(|e| e.message.clone()),
            final_joints_rad: Some(report.final_joints),
            io,
            cycle_time_s: report.cycle_time_s,
            log_text: app.last_exec_log_text(),
            motion,
        })
    }
}

/// The source word of a signal change, and the rule's number for one a
/// scripted input made.
fn source_of(source: virtual_controller::io::IoSource) -> (String, Option<u32>) {
    use virtual_controller::io::IoSource;
    match source {
        IoSource::Program => ("program".to_owned(), None),
        IoSource::Delayed => ("delayed".to_owned(), None),
        IoSource::Pulse => ("pulse".to_owned(), None),
        IoSource::Rule(n) => ("rule".to_owned(), Some(n)),
        IoSource::Answer => ("answer".to_owned(), None),
        IoSource::Forced => ("by hand".to_owned(), None),
        _ => ("other".to_owned(), None),
    }
}

/// The source words an `io` entry may name.
const SOURCE_WORDS: [&str; 6] = ["program", "rule", "answer", "delayed", "pulse", "by hand"];

// ---- Reading the file ---------------------------------------------------------

/// A key of an object, or `None`.
fn member<'a>(obj: &'a [(String, Json)], key: &str) -> Option<&'a Json> {
    obj.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Refuse a key of `obj` that is not in `known`; `place` names the object.
fn only_keys(obj: &[(String, Json)], known: &[&str], place: &str) -> Result<(), String> {
    match obj.iter().find(|(k, _)| !known.contains(&k.as_str())) {
        Some((k, _)) => Err(format!(
            "{place} has a key the format does not know: {} (it knows {})",
            jsonio::shown(k),
            known.join(", ")
        )),
        None => Ok(()),
    }
}

fn as_obj<'a>(v: &'a Json, place: &str) -> Result<&'a [(String, Json)], String> {
    match v {
        Json::Obj(o) => Ok(o),
        _ => Err(format!("{place} is not an object {{...}}")),
    }
}

fn as_arr<'a>(v: &'a Json, place: &str) -> Result<&'a [Json], String> {
    match v {
        Json::Arr(a) => Ok(a),
        _ => Err(format!("{place} is not a list [...]")),
    }
}

fn as_str(v: &Json, place: &str) -> Result<String, String> {
    match v {
        Json::Str(s) => Ok(s.clone()),
        _ => Err(format!("{place} is not a text in quotes")),
    }
}

fn as_num(v: &Json, place: &str) -> Result<f64, String> {
    match v {
        Json::Num(n) if n.is_finite() => Ok(*n),
        _ => Err(format!("{place} is not a number")),
    }
}

/// A number that is at least 0.
fn as_tol(v: &Json, place: &str) -> Result<f64, String> {
    let n = as_num(v, place)?;
    if n >= 0.0 {
        Ok(n)
    } else {
        Err(format!("{place} is a tolerance and cannot be below 0"))
    }
}

fn need<'a>(obj: &'a [(String, Json)], key: &str, place: &str) -> Result<&'a Json, String> {
    member(obj, key).ok_or_else(|| format!("{place} needs \"{key}\""))
}

fn texts(v: &Json, place: &str) -> Result<Vec<String>, String> {
    as_arr(v, place)?
        .iter()
        .enumerate()
        .map(|(i, t)| as_str(t, &format!("{place}[{i}]")))
        .collect()
}

impl Expectations {
    /// Read an expectations file's text.
    ///
    /// # Errors
    /// A sentence naming the place in the file: not JSON, another format
    /// or a later version, a key the format does not know, a value of the
    /// wrong kind.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let doc = jsonio::parse(text).map_err(|e| format!("it is not JSON: {e}"))?;
        let top = as_obj(&doc, "the file")?;
        match member(top, "format") {
            Some(Json::Str(f)) if f == FORMAT => {}
            _ => {
                return Err(format!(
                    "it is not an expectations file (\"format\" must be \"{FORMAT}\")"
                ));
            }
        }
        let version = as_num(need(top, "version", "the file")?, "\"version\"")?;
        if version > VERSION {
            return Err(format!(
                "it is version {version}; this OpenStation reads up to version {VERSION}"
            ));
        }
        let mut known: Vec<&str> = vec!["format", "version", "note"];
        known.extend(CHECK_KEYS);
        only_keys(top, &known, "the file")?;
        let mut exp = Self::default();
        if let Some(v) = member(top, "robotware") {
            exp.robotware = Some(as_str(v, "\"robotware\"")?);
        }
        if let Some(v) = member(top, "error") {
            exp.error = Some(match v {
                Json::Null => None,
                other => Some(as_str(other, "\"error\" (null or a text)")?),
            });
        }
        if let Some(v) = member(top, "final") {
            let o = as_obj(v, "\"final\"")?;
            only_keys(o, &["at_target", "tol_mm", "tol_deg"], "\"final\"")?;
            exp.final_at = Some(FinalExpect {
                at_target: as_str(need(o, "at_target", "\"final\"")?, "final.at_target")?,
                tol_mm: as_tol(need(o, "tol_mm", "\"final\"")?, "final.tol_mm")?,
                tol_deg: as_tol(need(o, "tol_deg", "\"final\"")?, "final.tol_deg")?,
            });
        }
        if let Some(v) = member(top, "io") {
            exp.io = Some(read_io(v)?);
        }
        if let Some(v) = member(top, "rule_delays") {
            exp.rule_delays = Some(match v {
                Json::Bool(b) => *b,
                _ => return Err("\"rule_delays\" is not true or false".to_owned()),
            });
        }
        if let Some(v) = member(top, "cycle") {
            exp.cycle = Some(read_cycle(v)?);
        }
        if let Some(v) = member(top, "log") {
            exp.log = Some(read_log(v)?);
        }
        if let Some(v) = member(top, "rims") {
            exp.rims = Some(
                as_arr(v, "\"rims\"")?
                    .iter()
                    .enumerate()
                    .map(|(i, r)| read_rim(r, &format!("rims[{i}]")))
                    .collect::<Result<_, _>>()?,
            );
        }
        if let Some(v) = member(top, "pierce") {
            exp.pierce = Some(
                as_arr(v, "\"pierce\"")?
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let place = format!("pierce[{i}]");
                        let o = as_obj(p, &place)?;
                        only_keys(o, &["target", "part"], &place)?;
                        Ok(PierceExpect {
                            target: as_str(need(o, "target", &place)?, &format!("{place}.target"))?,
                            part: as_str(need(o, "part", &place)?, &format!("{place}.part"))?,
                        })
                    })
                    .collect::<Result<_, String>>()?,
            );
        }
        Ok(exp)
    }

    /// Read an expectations file.
    ///
    /// # Errors
    /// A sentence naming the file: it cannot be read, or what
    /// [`Expectations::from_json`] refuses.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| {
            format!(
                "the expectations file {} cannot be read ({e})",
                path.display()
            )
        })?;
        Self::from_json(&text).map_err(|e| {
            format!(
                "the expectations file {} cannot be used: {e}",
                path.display()
            )
        })
    }

    /// These expectations with only the checks named in `keys` (names of
    /// [`CHECK_KEYS`]), for a caller whose run source has only some data.
    #[must_use]
    pub fn only(&self, keys: &[&str]) -> Self {
        let keep = |k: &str| keys.contains(&k);
        Self {
            robotware: self.robotware.clone().filter(|_| keep("robotware")),
            error: self.error.clone().filter(|_| keep("error")),
            final_at: self.final_at.clone().filter(|_| keep("final")),
            io: self.io.clone().filter(|_| keep("io")),
            rule_delays: self.rule_delays.filter(|_| keep("rule_delays")),
            cycle: self.cycle.clone().filter(|_| keep("cycle")),
            log: self.log.clone().filter(|_| keep("log")),
            rims: self.rims.clone().filter(|_| keep("rims")),
            pierce: self.pierce.clone().filter(|_| keep("pierce")),
        }
    }

    /// The checks that run: the keys present, in [`CHECK_KEYS`] order
    /// (`rule_delays` only when it is `true`: `false` runs nothing).
    #[must_use]
    pub fn checks(&self) -> Vec<&'static str> {
        let present = [
            self.robotware.is_some(),
            self.error.is_some(),
            self.final_at.is_some(),
            self.io.is_some(),
            self.rule_delays == Some(true),
            self.cycle.is_some(),
            self.log.is_some(),
            self.rims.is_some(),
            self.pierce.is_some(),
        ];
        CHECK_KEYS
            .iter()
            .zip(present)
            .filter(|(_, p)| *p)
            .map(|(k, _)| *k)
            .collect()
    }
}

fn read_io(v: &Json) -> Result<Vec<IoExpect>, String> {
    as_arr(v, "\"io\"")?
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let place = format!("io[{i}]");
            match as_arr(e, &place)? {
                [s, val, src] => {
                    let source = as_str(src, &format!("{place} source"))?;
                    if !SOURCE_WORDS.contains(&source.as_str()) {
                        return Err(format!(
                            "{place} source {} is not one of {}",
                            jsonio::shown(&source),
                            SOURCE_WORDS.join(", ")
                        ));
                    }
                    Ok(IoExpect {
                        signal: as_str(s, &format!("{place} signal"))?,
                        value: as_num(val, &format!("{place} value"))?,
                        source,
                    })
                }
                _ => Err(format!("{place} is not [signal, value, source]")),
            }
        })
        .collect()
}

fn read_cycle(v: &Json) -> Result<CycleExpect, String> {
    let o = as_obj(v, "\"cycle\"")?;
    only_keys(
        o,
        &["lower_bound_s", "nominal_s", "tol_rel", "measured_with"],
        "\"cycle\"",
    )?;
    let opt = |key: &str| {
        member(o, key)
            .map(|x| as_num(x, &format!("cycle.{key}")))
            .transpose()
    };
    let cycle = CycleExpect {
        lower_bound_s: opt("lower_bound_s")?,
        nominal_s: opt("nominal_s")?,
        tol_rel: member(o, "tol_rel")
            .map(|x| as_tol(x, "cycle.tol_rel"))
            .transpose()?
            .unwrap_or(DEFAULT_CYCLE_TOL_REL),
    };
    if let Some(n) = cycle.nominal_s
        && n <= 0.0
    {
        return Err(
            "cycle.nominal_s must be above 0 (leave it out until a run is verified)".to_owned(),
        );
    }
    if cycle.lower_bound_s.is_none() && cycle.nominal_s.is_none() {
        return Err("\"cycle\" needs lower_bound_s, nominal_s or both".to_owned());
    }
    Ok(cycle)
}

fn read_log(v: &Json) -> Result<LogExpect, String> {
    let o = as_obj(v, "\"log\"")?;
    only_keys(
        o,
        &["must_contain_in_order", "must_not_contain", "exactly"],
        "\"log\"",
    )?;
    let mut log = LogExpect::default();
    if let Some(x) = member(o, "must_contain_in_order") {
        log.must_contain_in_order = texts(x, "log.must_contain_in_order")?;
    }
    if let Some(x) = member(o, "must_not_contain") {
        log.must_not_contain = texts(x, "log.must_not_contain")?;
    }
    if let Some(x) = member(o, "exactly") {
        for (i, e) in as_arr(x, "log.exactly")?.iter().enumerate() {
            let place = format!("log.exactly[{i}]");
            match as_arr(e, &place)? {
                [t, n] => {
                    let n = as_num(n, &format!("{place} count"))?;
                    if n < 0.0 || n.fract() != 0.0 {
                        return Err(format!("{place} count is not a whole number"));
                    }
                    // A count is small and whole: the cast cannot lose it.
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    log.exactly.push((as_str(t, &place)?, n as usize));
                }
                _ => return Err(format!("{place} is not [text, count]")),
            }
        }
    }
    Ok(log)
}

fn read_rim(v: &Json, place: &str) -> Result<RimExpect, String> {
    let o = as_obj(v, place)?;
    only_keys(
        o,
        &[
            "part",
            "near_target",
            "moves",
            "start_target",
            "radius_mm",
            "tol_mm",
            "min_sweep_deg",
        ],
        place,
    )?;
    let text = |k: &str| as_str(need(o, k, place)?, &format!("{place}.{k}"));
    let rim = RimExpect {
        part: text("part")?,
        near_target: text("near_target")?,
        moves: texts(need(o, "moves", place)?, &format!("{place}.moves"))?,
        start_target: text("start_target")?,
        radius_mm: as_num(need(o, "radius_mm", place)?, &format!("{place}.radius_mm"))?,
        tol_mm: as_tol(need(o, "tol_mm", place)?, &format!("{place}.tol_mm"))?,
        min_sweep_deg: as_num(
            need(o, "min_sweep_deg", place)?,
            &format!("{place}.min_sweep_deg"),
        )?,
    };
    if rim.moves.is_empty() {
        return Err(format!("{place}.moves names no move"));
    }
    Ok(rim)
}

// ---- The checks ---------------------------------------------------------------

/// Check a run's facts against the expectations, on the station or backup
/// it ran on. Empty: the run meets every expectation.
#[must_use]
pub fn check(facts: &RunFacts, state: &AppState, exp: &Expectations) -> Vec<Finding> {
    let mut out = Vec::new();
    if let Some(version) = &exp.robotware {
        check_build(state, version, &mut out);
    }
    if let Some(error) = &exp.error {
        check_error(facts, error.as_deref(), &mut out);
    }
    if let Some(fin) = &exp.final_at {
        check_final(facts, state, fin, &mut out);
    }
    if let Some(io) = &exp.io {
        check_io(&facts.io, io, &mut out);
    }
    if exp.rule_delays == Some(true) {
        check_rule_delays(facts, state, &mut out);
    }
    if let Some(cycle) = &exp.cycle {
        check_cycle(facts.cycle_time_s, cycle, &mut out);
    }
    if let Some(log) = &exp.log {
        match &facts.log_text {
            Some(text) => check_log(text, log, &mut out),
            None => out.push(Finding::unavailable("log", "the execution log's text")),
        }
    }
    for rim in exp.rims.iter().flatten() {
        check_rim(facts, state, rim, &mut out);
    }
    for p in exp.pierce.iter().flatten() {
        check_pierce(state, p, &mut out);
    }
    out
}

/// Check 1: the program builds clean for the RobotWare.
fn check_build(state: &AppState, version: &str, out: &mut Vec<Finding>) {
    let what = "build";
    if let Some(cell) = &state.cell {
        let rw = cell.robotware.clone().unwrap_or_default();
        if !rw.starts_with(version) {
            out.push(Finding::new(
                what,
                format!("a backup of RobotWare {version}"),
                format!("RobotWare {}", if rw.is_empty() { "unknown" } else { &rw }),
            ));
        }
        if !cell.build.diagnostics.is_empty() {
            out.push(Finding::new(
                what,
                "no diagnostics",
                cell.build
                    .diagnostics
                    .iter()
                    .map(|d| format!("{}: {}", d.severity, d.message))
                    .collect::<Vec<_>>()
                    .join("; "),
            ));
        }
        return;
    }
    if state.program.robotware != version {
        out.push(Finding::new(
            what,
            format!("a program checked for RobotWare {version}"),
            format!("RobotWare {}", state.program.robotware),
        ));
    }
    match crate::program::build_station(state) {
        Err(e) => out.push(Finding::new(what, "a program that builds", e.to_string())),
        Ok(built) if !built.diagnostics.is_empty() => out.push(Finding::new(
            what,
            "no diagnostics",
            built
                .diagnostics
                .iter()
                .map(|d| format!("{}: {}", d.severity, d.message))
                .collect::<Vec<_>>()
                .join("; "),
        )),
        Ok(_) => {}
    }
}

/// The run's error against `error`: none, or one whose message holds it.
fn check_error(facts: &RunFacts, error: Option<&str>, out: &mut Vec<Finding>) {
    match (error, &facts.error) {
        (None, Some(got)) => out.push(Finding::new("error", "a run without an error", got)),
        (Some(want), None) => out.push(Finding::new(
            "error",
            format!(
                "a run that stops with an error holding {}",
                jsonio::shown(want)
            ),
            "a run without an error",
        )),
        (Some(want), Some(got)) if !got.contains(want) => out.push(Finding::new(
            "error",
            format!("an error holding {}", jsonio::shown(want)),
            got,
        )),
        _ => {}
    }
}

/// Check 2: the run ends on the target, in its written configuration.
fn check_final(facts: &RunFacts, state: &AppState, fin: &FinalExpect, out: &mut Vec<Finding>) {
    let what = format!("final pose at {}", fin.at_target);
    if let Some(e) = &facts.error {
        out.push(Finding::new(&what, "a run that ends without an error", e));
        return;
    }
    let Some(joints) = facts.final_joints_rad else {
        out.push(Finding::unavailable(&what, "the final joints"));
        return;
    };
    if state.cell.is_some() {
        out.push(Finding::unavailable(
            &what,
            "a station target (a backup's targets are checked in its own tools)",
        ));
        return;
    }
    let Some(robot) = state.robot.as_ref() else {
        out.push(Finding::new(&what, "a station with a robot", "no robot"));
        return;
    };
    let Some(target) = state.target_by_name(&fin.at_target) else {
        out.push(Finding::new(&what, "a station target of that name", "none"));
        return;
    };
    let (Some(goal), Some(base)) = (
        state.station.target_world_pose(target),
        state.station.world_pose(robot.base),
    ) else {
        out.push(Finding::new(
            &what,
            "a placed target and robot",
            "a missing frame",
        ));
        return;
    };
    let tcp = tcp_world(base, &robot.model, &joints, robot.tframe());
    let off_mm = tcp.translation.distance(goal.translation);
    if off_mm > fin.tol_mm {
        out.push(Finding::new(
            &what,
            format!(
                "the tool's centre point within {} mm of the target",
                fin.tol_mm
            ),
            format!("{off_mm:.6} mm away"),
        ));
    }
    let off_deg = tcp.rotation.angle_between(goal.rotation).to_degrees();
    if off_deg > fin.tol_deg {
        out.push(Finding::new(
            &what,
            format!(
                "the tool's orientation within {} deg of the target's",
                fin.tol_deg
            ),
            format!("{off_deg:.6} deg away"),
        ));
    }
    let written = crate::program::written_target_confs(&state.station, Some(robot), &state.program)
        .get(&target)
        .copied();
    let arrived = kine::ik::conf_data(&robot.model, &joints).map(|c| [c.cf1, c.cf4, c.cf6, c.cfx]);
    match (written, arrived) {
        (Some(w), Some(a)) if w != a => out.push(Finding::new(
            &what,
            format!("the configuration {w:?} the target is written with"),
            format!("{a:?}"),
        )),
        (None, _) => out.push(Finding::new(
            &what,
            "a target the program moves to",
            "a target no move uses",
        )),
        (_, None) => out.push(Finding::new(
            &what,
            "a configuration of the final joints",
            "none (the robot model has no configuration data)",
        )),
        _ => {}
    }
}

/// The tool's centre point in world for `joints`: base, flange, tool.
fn tcp_world(base: Pose, model: &kine::model::RobotModel, joints: &[f64; 6], tframe: Pose) -> Pose {
    base.compose(kine::fk::flange_pose(model, joints))
        .compose(tframe)
}

fn io_text(signal: &str, value: f64, source: &str) -> String {
    format!("{signal} {value} ({source})")
}

/// Check 3: the complete I/O trace, in order.
fn check_io(got: &[IoFact], want: &[IoExpect], out: &mut Vec<Finding>) {
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        if g.signal != w.signal || g.value != w.value || g.source != w.source {
            out.push(Finding::new(
                format!("I/O event {}", i + 1),
                io_text(&w.signal, w.value, &w.source),
                format!(
                    "{} at {:.6} s",
                    io_text(&g.signal, g.value, &g.source),
                    g.t_s
                ),
            ));
        }
    }
    for (i, w) in want.iter().enumerate().skip(got.len()) {
        out.push(Finding::new(
            format!("I/O event {}", i + 1),
            io_text(&w.signal, w.value, &w.source),
            "missing (the run has no more I/O events)",
        ));
    }
    for (i, g) in got.iter().enumerate().skip(want.len()) {
        out.push(Finding::new(
            format!("I/O event {}", i + 1),
            "no more I/O events",
            format!(
                "an extra event: {} at {:.6} s",
                io_text(&g.signal, g.value, &g.source),
                g.t_s
            ),
        ));
    }
}

/// Check 3, delays: every change a scripted input made came its rule's
/// delay after a change of the watched signal to the value the rule waits
/// for (any earlier one, not only the latest).
fn check_rule_delays(facts: &RunFacts, state: &AppState, out: &mut Vec<Finding>) {
    use virtual_controller::io::Trigger;
    for (i, e) in facts.io.iter().enumerate() {
        let Some(n) = e.rule else { continue };
        let what = format!("rule {n}'s delay at I/O event {}", i + 1);
        let Some(rule) = state.io.rules.iter().find(|r| r.id == n) else {
            out.push(Finding::new(
                &what,
                "a scripted input of that number",
                "none",
            ));
            continue;
        };
        let Trigger::When {
            signal,
            becomes,
            after_s,
            ..
        } = &rule.trigger
        else {
            // A rule at a fixed time has no delay to check.
            continue;
        };
        // Every earlier change to the awaited value may be the cause: the
        // watched signal can reach it again within the rule's delay, and
        // then the event belongs to an earlier change, not the latest.
        let causes: Vec<&IoFact> = facts.io[..i]
            .iter()
            .filter(|c| c.signal.eq_ignore_ascii_case(signal) && c.value == *becomes)
            .collect();
        let on_time = causes
            .iter()
            .any(|c| ((e.t_s - c.t_s) - after_s).abs() <= RULE_DELAY_TOL_S);
        match causes.last() {
            None => out.push(Finding::new(
                &what,
                format!("a change of {signal} to {becomes} before it"),
                "none",
            )),
            Some(_) if on_time => {}
            Some(c) => out.push(Finding::new(
                &what,
                format!("{after_s} s after a change of {signal} to {becomes}"),
                format!(
                    "no such change {after_s} s before it; {:.9} s after the latest",
                    e.t_s - c.t_s
                ),
            )),
        }
    }
}

/// Check 4: the cycle time's bounds.
fn check_cycle(cycle_s: f64, c: &CycleExpect, out: &mut Vec<Finding>) {
    if let Some(lower) = c.lower_bound_s
        && cycle_s < lower
    {
        out.push(Finding::new(
            "cycle time",
            format!("at least {lower} s (the lower bound)"),
            format!("{cycle_s:.6} s"),
        ));
    }
    if let Some(nominal) = c.nominal_s
        && (cycle_s - nominal).abs() > c.tol_rel * nominal
    {
        out.push(Finding::new(
            "cycle time",
            format!("{nominal} s within {} %", c.tol_rel * 100.0),
            format!("{cycle_s:.6} s"),
        ));
    }
}

/// Check 5 (c): what the execution log holds.
fn check_log(text: &str, log: &LogExpect, out: &mut Vec<Finding>) {
    let mut from = 0;
    for want in &log.must_contain_in_order {
        match text.get(from..).and_then(|rest| rest.find(want.as_str())) {
            Some(at) => from += at + want.len(),
            None => {
                let anywhere = text.contains(want.as_str());
                out.push(Finding::new(
                    "execution log",
                    format!("{} after the texts before it", jsonio::shown(want)),
                    if anywhere {
                        "found, but before a text that must come first".to_owned()
                    } else {
                        "not found".to_owned()
                    },
                ));
            }
        }
    }
    for never in &log.must_not_contain {
        if let Some(line) = text.lines().find(|l| l.contains(never.as_str())) {
            out.push(Finding::new(
                "execution log",
                format!("no line holding {}", jsonio::shown(never)),
                jsonio::shown(line),
            ));
        }
    }
    for (want, n) in &log.exactly {
        let count = text.lines().filter(|l| l.contains(want.as_str())).count();
        if count != *n {
            out.push(Finding::new(
                "execution log",
                format!("{n} line(s) holding {}", jsonio::shown(want)),
                format!("{count}"),
            ));
        }
    }
}

/// A hole's edge in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldCircle {
    /// Its centre.
    pub centre: DVec3,
    /// The unit normal of its plane.
    pub axis: DVec3,
    /// Its radius, mm.
    pub radius: f64,
}

/// The edge of `part`'s hole nearest `at` (world), as the checks choose it:
/// among the part's exact circles in world, those whose centre lies within
/// [`HOLE_SEARCH_MM`] of `at` in the world XY plane, the one highest in
/// world Z (the top rim).
fn hole_near(state: &AppState, part: &str, at: DVec3) -> Result<WorldCircle, (String, String)> {
    let Ok(id) = state.object_by_name(part) else {
        return Err((
            format!("a part named {part}"),
            "none (or several)".to_owned(),
        ));
    };
    let (Some(obj), Some(pose)) = (state.station.object(id), state.station.world_pose(id)) else {
        return Err((format!("a placed part named {part}"), "none".to_owned()));
    };
    let Some(mesh) = obj.mesh else {
        return Err((
            format!("{part} with geometry"),
            "a part without a mesh".to_owned(),
        ));
    };
    let near = state
        .station
        .circles(mesh)
        .iter()
        .map(|c| WorldCircle {
            centre: pose.transform_point(c.centre),
            axis: pose.rotation * c.axis,
            radius: c.radius,
        })
        .filter(|c| c.centre.truncate().distance(at.truncate()) <= HOLE_SEARCH_MM)
        .max_by(|a, b| a.centre.z.total_cmp(&b.centre.z));
    near.ok_or_else(|| {
        (
            format!("an exact hole edge of {part} within {HOLE_SEARCH_MM} mm of the target"),
            "none".to_owned(),
        )
    })
}

/// Check 7: the pierce target stands bit for bit on the hole's centre,
/// its tool axis straight down.
fn check_pierce(state: &AppState, p: &PierceExpect, out: &mut Vec<Finding>) {
    let what = format!("pierce target {}", p.target);
    let Some(id) = state.target_by_name(&p.target) else {
        out.push(Finding::new(&what, "a station target of that name", "none"));
        return;
    };
    let Some(pose) = state.station.target_world_pose(id) else {
        out.push(Finding::new(&what, "a placed target", "a missing frame"));
        return;
    };
    let hole = match hole_near(state, &p.part, pose.translation) {
        Ok(h) => h,
        Err((expected, got)) => {
            out.push(Finding::new(&what, expected, got));
            return;
        }
    };
    let t = pose.translation;
    if t.to_array() != hole.centre.to_array() {
        out.push(Finding::new(
            &what,
            format!(
                "exactly the hole's centre ({:?}, {:?}, {:?})",
                hole.centre.x, hole.centre.y, hole.centre.z
            ),
            format!("({:?}, {:?}, {:?})", t.x, t.y, t.z),
        ));
    }
    let tool_z = pose.rotation * DVec3::Z;
    if (tool_z.dot(DVec3::Z) + 1.0).abs() > PIERCE_AXIS_TOL {
        out.push(Finding::new(
            &what,
            "the tool's Z straight down (world -Z)",
            format!(
                "tool Z = ({:.12}, {:.12}, {:.12})",
                tool_z.x, tool_z.y, tool_z.z
            ),
        ));
    }
}

/// Check 6: the cut's tool centre point, from the joints, on the rim.
fn check_rim(facts: &RunFacts, state: &AppState, rim: &RimExpect, out: &mut Vec<Finding>) {
    let what = format!("cut around {}", rim.near_target);
    let Some(motion) = &facts.motion else {
        out.push(Finding::unavailable(
            &what,
            "the run's trajectory and moves",
        ));
        return;
    };
    let (Some(robot), Some(near), Some(start)) = (
        state.robot.as_ref(),
        state.target_by_name(&rim.near_target),
        state.target_by_name(&rim.start_target),
    ) else {
        out.push(Finding::new(
            &what,
            format!(
                "a station robot and the targets {} and {}",
                rim.near_target, rim.start_target
            ),
            "one of them is missing",
        ));
        return;
    };
    let (Some(near_pose), Some(start_pose), Some(base)) = (
        state.station.target_world_pose(near),
        state.station.target_world_pose(start),
        state.station.world_pose(robot.base),
    ) else {
        out.push(Finding::new(
            &what,
            "placed targets and robot",
            "a missing frame",
        ));
        return;
    };
    let hole = match hole_near(state, &rim.part, near_pose.translation) {
        Ok(h) => h,
        Err((expected, got)) => {
            out.push(Finding::new(&what, expected, got));
            return;
        }
    };
    let mut points = Vec::new();
    for m in &rim.moves {
        let Some(mark) = motion.marks.iter().find(|k| k.text.starts_with(m.as_str())) else {
            out.push(Finding::new(
                &what,
                format!("a move {m} in the run"),
                "none",
            ));
            return;
        };
        points.extend(
            motion
                .trajectory
                .iter()
                .filter(|s| s.t >= mark.t_start && s.t <= mark.t_end)
                .map(|s| tcp_world(base, &robot.model, &s.joints, robot.tframe()).translation),
        );
    }
    let circle = WorldCircle {
        radius: rim.radius_mm,
        ..hole
    };
    if (hole.radius - rim.radius_mm).abs() > rim.tol_mm {
        out.push(Finding::new(
            &what,
            format!("a hole of radius {} mm", rim.radius_mm),
            format!("the part's hole edge has radius {} mm", hole.radius),
        ));
    }
    out.extend(rim_findings(
        &what,
        &points,
        &circle,
        start_pose.translation,
        rim,
    ));
}

/// The cut's points against the hole's edge: each on the circle (in its
/// plane and at its radius), a least-squares circle through them at the
/// hole's centre and radius, the sweep at least `min_sweep_deg`, and the
/// first and last point on the start target.
#[must_use]
pub fn rim_findings(
    what: &str,
    points: &[DVec3],
    hole: &WorldCircle,
    start: DVec3,
    rim: &RimExpect,
) -> Vec<Finding> {
    let mut out = Vec::new();
    let tol = rim.tol_mm;
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        out.push(Finding::new(what, "samples of the cut", "none"));
        return out;
    };
    let axis = hole.axis.normalize_or_zero();
    if axis == DVec3::ZERO {
        out.push(Finding::new(what, "a hole edge with a plane", "none"));
        return out;
    }
    let u = axis.any_orthonormal_vector();
    let v = axis.cross(u);
    let mut worst_radial = 0.0_f64;
    let mut worst_axial = 0.0_f64;
    let mut flat = Vec::with_capacity(points.len());
    for p in points {
        let d = *p - hole.centre;
        let (x, y) = (d.dot(u), d.dot(v));
        worst_radial = worst_radial.max((x.hypot(y) - hole.radius).abs());
        worst_axial = worst_axial.max(d.dot(axis).abs());
        flat.push((x, y));
    }
    if worst_radial > tol {
        out.push(Finding::new(
            what,
            format!(
                "every sample within {tol} mm of the edge's radius {} mm",
                hole.radius
            ),
            format!("{worst_radial:.6} mm off"),
        ));
    }
    if worst_axial > tol {
        out.push(Finding::new(
            what,
            format!("every sample within {tol} mm of the edge's plane"),
            format!("{worst_axial:.6} mm off"),
        ));
    }
    match kasa_fit(&flat) {
        Some((cx, cy, r)) => {
            let off = cx.hypot(cy);
            if off > tol {
                out.push(Finding::new(
                    what,
                    format!("a fitted centre within {tol} mm of the hole's centre"),
                    format!("{off:.6} mm away"),
                ));
            }
            if (r - hole.radius).abs() > tol {
                out.push(Finding::new(
                    what,
                    format!("a fitted radius within {tol} mm of {} mm", hole.radius),
                    format!("{r:.6} mm"),
                ));
            }
        }
        None => out.push(Finding::new(
            what,
            "samples that fit a circle",
            "too few, or all on one line",
        )),
    }
    let sweep = sweep_deg(&flat);
    if sweep < rim.min_sweep_deg {
        out.push(Finding::new(
            what,
            format!("a sweep of at least {} deg", rim.min_sweep_deg),
            format!("{sweep:.4} deg"),
        ));
    }
    for (end, p) in [("first", first), ("last", last)] {
        let off = p.distance(start);
        if off > tol {
            out.push(Finding::new(
                what,
                format!("the {end} sample within {tol} mm of the start target"),
                format!("{off:.6} mm away"),
            ));
        }
    }
    out
}

/// The least-squares circle (Kasa) through points of a plane: centre and
/// radius, `None` for fewer than three points or points on one line.
fn kasa_fit(points: &[(f64, f64)]) -> Option<(f64, f64, f64)> {
    if points.len() < 3 {
        return None;
    }
    // x² + y² + D x + E y + F = 0, solved in the least-squares sense from
    // its normal equations (a symmetric 3 x 3 system).
    let (mut sxx, mut sxy, mut syy, mut sx, mut sy) = (0.0, 0.0, 0.0, 0.0, 0.0);
    let (mut sxz, mut syz, mut sz) = (0.0, 0.0, 0.0);
    #[allow(clippy::cast_precision_loss)]
    let n = points.len() as f64;
    for &(x, y) in points {
        let z = -(x * x + y * y);
        sxx += x * x;
        sxy += x * y;
        syy += y * y;
        sx += x;
        sy += y;
        sxz += x * z;
        syz += y * z;
        sz += z;
    }
    let m = glam::DMat3::from_cols(
        DVec3::new(sxx, sxy, sx),
        DVec3::new(sxy, syy, sy),
        DVec3::new(sx, sy, n),
    );
    let det = m.determinant();
    if det.abs() < 1e-12 * (sxx + syy).max(1.0).powi(2) {
        return None;
    }
    let s = m.inverse() * DVec3::new(sxz, syz, sz);
    let (cx, cy) = (-s.x / 2.0, -s.y / 2.0);
    let r2 = cx * cx + cy * cy - s.z;
    (r2 > 0.0).then(|| (cx, cy, r2.sqrt()))
}

/// The angle the points sweep about the origin, unwrapped (degrees).
fn sweep_deg(points: &[(f64, f64)]) -> f64 {
    let mut total = 0.0_f64;
    let mut prev: Option<f64> = None;
    for &(x, y) in points {
        let a = y.atan2(x);
        if let Some(p) = prev {
            let mut d = a - p;
            while d > std::f64::consts::PI {
                d -= std::f64::consts::TAU;
            }
            while d < -std::f64::consts::PI {
                d += std::f64::consts::TAU;
            }
            total += d;
        }
        prev = Some(a);
    }
    total.abs().to_degrees()
}

// ---- The engine command ---------------------------------------------------------

/// `sim.expect path=`: the last run against an expectations file. Returns
/// the sentence of a run that meets them.
///
/// # Errors
/// "simulate first" without a run; the file's problem; or every finding,
/// one per line.
pub fn run_command(app: &AppAutomation, path: &Path) -> Result<String, String> {
    let facts = RunFacts::from_app(app).ok_or_else(|| {
        "there is no run to check: simulate first (simulate, or Simulate in the window)".to_owned()
    })?;
    let exp = Expectations::load(path)?;
    let checks = exp.checks();
    if checks.is_empty() {
        return Err(format!(
            "the expectations file {} names no check (it knows {})",
            path.display(),
            CHECK_KEYS.join(", ")
        ));
    }
    let findings = check(&facts, &app.state, &exp);
    if findings.is_empty() {
        return Ok(format!(
            "the run of {} meets {}: {} ({} check(s))",
            facts.entry,
            path.display(),
            checks.join(", "),
            checks.len()
        ));
    }
    let mut message = format!(
        "the run of {} does not meet {}: {} finding(s)",
        facts.entry,
        path.display(),
        findings.len()
    );
    for f in &findings {
        message.push('\n');
        message.push_str(&f.to_string());
    }
    Err(message)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// Points on a circle of radius `r` about `c` in the XY plane, from
    /// angle 0 over `sweep_deg`, `n` of them.
    fn arc(c: DVec3, r: f64, sweep_deg: f64, n: usize) -> Vec<DVec3> {
        (0..=n)
            .map(|k| {
                #[allow(clippy::cast_precision_loss)]
                let a = (sweep_deg * k as f64 / n as f64).to_radians();
                c + DVec3::new(r * a.cos(), r * a.sin(), 0.0)
            })
            .collect()
    }

    fn rim() -> RimExpect {
        RimExpect {
            part: "PlasmaPlate".to_owned(),
            near_target: "pH1".to_owned(),
            moves: vec!["MoveC pH1E90".to_owned()],
            start_target: "pH1E0".to_owned(),
            radius_mm: 15.0,
            tol_mm: 0.01,
            min_sweep_deg: 359.9,
        }
    }

    fn hole(centre: DVec3, radius: f64) -> WorldCircle {
        WorldCircle {
            centre,
            axis: DVec3::Z,
            radius,
        }
    }

    #[test]
    fn tcp_edge_fit_detects_a_wrong_radius() {
        let c = DVec3::new(1510.0, -45.0, 710.0);
        let start = c + DVec3::new(15.0, 0.0, 0.0);
        let cut = arc(c, 15.0, 360.0, 720);
        // The right circle: no finding.
        assert!(rim_findings("cut", &cut, &hole(c, 15.0), start, &rim()).is_empty());
        // A cut of radius 15 against an edge of 15.5: every sample is off,
        // and the fitted radius too.
        let f = rim_findings("cut", &cut, &hole(c, 15.5), start, &rim());
        assert!(
            f.iter().any(|x| x.expected.contains("radius 15.5")),
            "{f:#?}"
        );
        assert!(
            f.iter().any(|x| x.expected.contains("fitted radius")),
            "{f:#?}"
        );
    }

    #[test]
    fn tcp_edge_fit_detects_a_wrong_centre() {
        let c = DVec3::new(1510.0, -45.0, 710.0);
        let start = c + DVec3::new(15.0, 0.0, 0.0);
        let cut = arc(c, 15.0, 360.0, 720);
        let shifted = c + DVec3::new(0.1, 0.0, 0.0);
        let f = rim_findings("cut", &cut, &hole(shifted, 15.0), start, &rim());
        assert!(
            f.iter().any(|x| x.expected.contains("fitted centre")),
            "{f:#?}"
        );
        // A cut above the plane by more than the tolerance.
        let lifted: Vec<DVec3> = cut.iter().map(|p| *p + DVec3::Z * 0.02).collect();
        let f = rim_findings(
            "cut",
            &lifted,
            &hole(c, 15.0),
            start + DVec3::Z * 0.02,
            &rim(),
        );
        assert!(f.iter().any(|x| x.expected.contains("plane")), "{f:#?}");
        // Half a cut: the sweep falls short; the end is not the start.
        let half = arc(c, 15.0, 180.0, 360);
        let f = rim_findings("cut", &half, &hole(c, 15.0), start, &rim());
        assert!(f.iter().any(|x| x.expected.contains("sweep")), "{f:#?}");
        assert!(
            f.iter().any(|x| x.expected.contains("last sample")),
            "{f:#?}"
        );
    }

    fn fact(signal: &str, value: f64, source: &str, t: f64) -> IoFact {
        IoFact {
            t_s: t,
            signal: signal.to_owned(),
            value,
            source: source.to_owned(),
            rule: None,
        }
    }

    fn want(signal: &str, value: f64, source: &str) -> IoExpect {
        IoExpect {
            signal: signal.to_owned(),
            value,
            source: source.to_owned(),
        }
    }

    #[test]
    fn io_order_extra_and_missing_events() {
        let expected = vec![want("doA", 1.0, "program"), want("diB", 1.0, "rule")];
        let mut out = Vec::new();
        check_io(
            &[
                fact("doA", 1.0, "program", 0.0),
                fact("diB", 1.0, "rule", 0.3),
            ],
            &expected,
            &mut out,
        );
        assert!(out.is_empty(), "{out:#?}");
        // The order swapped: both places differ.
        check_io(
            &[
                fact("diB", 1.0, "rule", 0.0),
                fact("doA", 1.0, "program", 0.3),
            ],
            &expected,
            &mut out,
        );
        assert_eq!(out.len(), 2, "{out:#?}");
        // One missing, then one extra.
        out.clear();
        check_io(&[fact("doA", 1.0, "program", 0.0)], &expected, &mut out);
        assert_eq!(out.len(), 1);
        assert!(out[0].got.contains("missing"), "{out:#?}");
        out.clear();
        check_io(
            &[
                fact("doA", 1.0, "program", 0.0),
                fact("diB", 1.0, "rule", 0.3),
                fact("doA", 0.0, "program", 0.4),
            ],
            &expected,
            &mut out,
        );
        assert_eq!(out.len(), 1);
        assert!(out[0].got.contains("extra"), "{out:#?}");
        // A wrong source is a difference too.
        out.clear();
        check_io(
            &[
                fact("doA", 1.0, "program", 0.0),
                fact("diB", 1.0, "answer", 0.3),
            ],
            &expected,
            &mut out,
        );
        assert_eq!(out.len(), 1, "{out:#?}");
    }

    #[test]
    fn cycle_time_bounds() {
        let c = CycleExpect {
            lower_bound_s: Some(14.0048),
            nominal_s: Some(20.0),
            tol_rel: 0.02,
        };
        let mut out = Vec::new();
        check_cycle(20.0, &c, &mut out);
        check_cycle(20.39, &c, &mut out);
        check_cycle(19.61, &c, &mut out);
        assert!(out.is_empty(), "{out:#?}");
        check_cycle(20.5, &c, &mut out);
        assert_eq!(out.len(), 1, "{out:#?}");
        out.clear();
        check_cycle(14.0, &c, &mut out);
        // Below the bound and far from the nominal time.
        assert_eq!(out.len(), 2, "{out:#?}");
        // Only a bound: anything at or above it passes.
        out.clear();
        let bound = CycleExpect {
            lower_bound_s: Some(14.0048),
            nominal_s: None,
            tol_rel: 0.02,
        };
        check_cycle(14.0048, &bound, &mut out);
        check_cycle(100.0, &bound, &mut out);
        assert!(out.is_empty(), "{out:#?}");
    }

    const ALL_KEYS: &str = r#"{
        "format": "openstation-expect", "version": 1,
        "robotware": "7.0",
        "error": null,
        "final": { "at_target": "pH4App", "tol_mm": 0.001, "tol_deg": 0.001 },
        "io": [ ["doTorchOn", 1, "program"] ],
        "rule_delays": true,
        "cycle": { "lower_bound_s": 14.0048, "nominal_s": 20, "measured_with": "x" },
        "log": { "must_contain_in_order": ["no such text"], "must_not_contain": ["error:"],
                 "exactly": [["TPWrite", 1]] },
        "rims": [ { "part": "PlasmaPlate", "near_target": "pH1", "moves": ["MoveC pH1E90"],
                    "start_target": "pH1E0", "radius_mm": 15, "tol_mm": 0.01,
                    "min_sweep_deg": 359.9 } ],
        "pierce": [ { "target": "pH1App", "part": "PlasmaPlate" } ]
    }"#;

    /// A run that meets nothing: an error, the robot at home, a stray
    /// change of a signal a rule made without its cause, a short cycle, a
    /// log with an error line, no motion.
    fn bad_facts() -> RunFacts {
        RunFacts {
            entry: "main".to_owned(),
            error: Some("ERR_WAIT_MAXTIME".to_owned()),
            final_joints_rad: Some([0.0; 6]),
            io: vec![IoFact {
                rule: Some(1),
                ..fact("diArcOk", 1.0, "rule", 0.2)
            }],
            cycle_time_s: 1.0,
            log_text: Some("0 x error: something\n".to_owned()),
            motion: None,
        }
    }

    #[test]
    fn every_check_reports_a_finding() {
        let state = crate::samples::plasmacut_01().unwrap();
        let exp = Expectations::from_json(ALL_KEYS).unwrap();
        assert_eq!(exp.checks().len(), CHECK_KEYS.len());
        let findings = check(&bad_facts(), &state, &exp);
        for what in [
            "build",
            "error",
            "final pose at pH4App",
            "I/O event 1",
            "rule 1's delay",
            "cycle time",
            "execution log",
            "cut around pH1",
            "pierce target pH1App",
        ] {
            assert!(
                findings.iter().any(|f| f.what.starts_with(what)),
                "no finding for {what}: {findings:#?}"
            );
        }
    }

    /// A change rule 1 (`doTorchOn` becomes 1, `diArcOk` 1 after 0.3 s)
    /// made at `t`.
    fn arc_ok(t: f64) -> IoFact {
        IoFact {
            rule: Some(1),
            ..fact("diArcOk", 1.0, "rule", t)
        }
    }

    #[test]
    fn rule_delays_pair_each_change_with_its_cause() {
        let state = crate::samples::plasmacut_01().unwrap();
        let delays = |io: Vec<IoFact>| {
            let mut out = Vec::new();
            let facts = RunFacts {
                io,
                ..RunFacts::default()
            };
            check_rule_delays(&facts, &state, &mut out);
            out
        };
        // On time after its cause.
        let out = delays(vec![fact("doTorchOn", 1.0, "program", 0.0), arc_ok(0.3)]);
        assert!(out.is_empty(), "{out:#?}");
        // The torch turned on again within the delay: the change belongs to
        // the first time, not the latest.
        let out = delays(vec![
            fact("doTorchOn", 1.0, "program", 0.0),
            fact("doTorchOn", 0.0, "program", 0.1),
            fact("doTorchOn", 1.0, "program", 0.2),
            arc_ok(0.3),
        ]);
        assert!(out.is_empty(), "{out:#?}");
        // At the wrong delay: a finding.
        let out = delays(vec![fact("doTorchOn", 1.0, "program", 0.0), arc_ok(0.25)]);
        assert_eq!(out.len(), 1, "{out:#?}");
        assert!(out[0].what.starts_with("rule 1's delay"), "{out:#?}");
        assert!(out[0].got.contains("0.250000000 s after"), "{out:#?}");
        // None of several earlier changes is the delay before it.
        let out = delays(vec![
            fact("doTorchOn", 1.0, "program", 0.0),
            fact("doTorchOn", 0.0, "program", 0.1),
            fact("doTorchOn", 1.0, "program", 0.2),
            arc_ok(0.45),
        ]);
        assert_eq!(out.len(), 1, "{out:#?}");
    }

    #[test]
    fn rule_delays_false_is_no_check() {
        let exp = Expectations::from_json(
            r#"{"format": "openstation-expect", "version": 1, "rule_delays": false}"#,
        )
        .unwrap();
        assert!(exp.checks().is_empty(), "{:?}", exp.checks());
        let exp = Expectations::from_json(
            r#"{"format": "openstation-expect", "version": 1, "rule_delays": true}"#,
        )
        .unwrap();
        assert_eq!(exp.checks(), vec!["rule_delays"]);
    }

    #[test]
    fn missing_part_is_a_finding() {
        let state = crate::samples::plasmacut_01().unwrap();
        let exp = Expectations {
            pierce: Some(vec![PierceExpect {
                target: "pH1".to_owned(),
                part: "NoSuchPlate".to_owned(),
            }]),
            rims: Some(vec![RimExpect {
                part: "NoSuchPlate".to_owned(),
                ..rim()
            }]),
            ..Expectations::default()
        };
        let facts = RunFacts {
            motion: Some(MotionFacts::default()),
            ..RunFacts::default()
        };
        let findings = check(&facts, &state, &exp);
        assert_eq!(findings.len(), 2, "{findings:#?}");
        assert!(findings.iter().all(|f| f.expected.contains("NoSuchPlate")));
        // The right part: the pierce target is on its hole's centre.
        let ok = Expectations {
            pierce: Some(vec![PierceExpect {
                target: "pH1".to_owned(),
                part: "PlasmaPlate".to_owned(),
            }]),
            ..Expectations::default()
        };
        assert!(check(&facts, &state, &ok).is_empty());
    }

    #[test]
    fn absent_keys_skip_their_checks() {
        let exp =
            Expectations::from_json(r#"{"format": "openstation-expect", "version": 1}"#).unwrap();
        assert!(exp.checks().is_empty());
        // Nothing to check: no finding, however bad the run and however
        // empty the station.
        assert!(check(&bad_facts(), &AppState::default(), &exp).is_empty());
        // `only` keeps the named checks and drops the others.
        let all = Expectations::from_json(ALL_KEYS).unwrap();
        let some = all.only(&["io", "cycle"]);
        assert_eq!(some.checks(), vec!["io", "cycle"]);
    }

    #[test]
    fn present_key_without_data_is_a_finding() {
        let exp = Expectations {
            log: Some(LogExpect::default()),
            rims: Some(vec![rim()]),
            final_at: Some(FinalExpect {
                at_target: "pH4App".to_owned(),
                tol_mm: 0.001,
                tol_deg: 0.001,
            }),
            ..Expectations::default()
        };
        let facts = RunFacts {
            final_joints_rad: None,
            log_text: None,
            motion: None,
            ..RunFacts::default()
        };
        let findings = check(&facts, &AppState::default(), &exp);
        assert_eq!(findings.len(), 3, "{findings:#?}");
        assert!(
            findings
                .iter()
                .all(|f| f.got == "not available from this run source"),
            "{findings:#?}"
        );
    }

    #[test]
    fn the_file_is_read_strictly() {
        let read = |s: &str| Expectations::from_json(s).unwrap_err();
        assert!(read("not json").contains("not JSON"));
        assert!(read(r#"{"format": "ostation", "version": 1}"#).contains("format"));
        assert!(read(r#"{"format": "openstation-expect", "version": 2}"#).contains("version 2"));
        let typo = read(r#"{"format": "openstation-expect", "version": 1, "rim": []}"#);
        assert!(typo.contains("\"rim\""), "{typo}");
        let src =
            read(r#"{"format": "openstation-expect", "version": 1, "io": [["a", 1, "rules"]]}"#);
        assert!(src.contains("io[0]"), "{src}");
        let nominal =
            read(r#"{"format": "openstation-expect", "version": 1, "cycle": {"nominal_s": 0}}"#);
        assert!(nominal.contains("nominal_s"), "{nominal}");
    }

    #[test]
    fn the_log_check_finds_order_absence_and_counts() {
        let text = "a start\nb TPWrite one\nc TPWrite two\nd end\n";
        let mut out = Vec::new();
        check_log(
            text,
            &LogExpect {
                must_contain_in_order: vec!["start".into(), "one".into(), "end".into()],
                must_not_contain: vec!["error:".into()],
                exactly: vec![("TPWrite".into(), 2)],
            },
            &mut out,
        );
        assert!(out.is_empty(), "{out:#?}");
        check_log(
            text,
            &LogExpect {
                must_contain_in_order: vec!["end".into(), "start".into()],
                must_not_contain: vec!["two".into()],
                exactly: vec![("TPWrite".into(), 1)],
            },
            &mut out,
        );
        assert_eq!(out.len(), 3, "{out:#?}");
        assert!(out[0].got.contains("before"), "{out:#?}");
    }
}
