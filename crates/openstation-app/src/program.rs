//! Program building and simulation: the M5 slice.
//!
//! A [`Program`] is a list of paths, each an ordered list of motion rows
//! (joint, linear and circular moves) over station targets; each path is a
//! RAPID procedure and `main` calls the paths marked for it, in order.
//! From it this module generates
//! RAPID source text, runs the real M1 toolchain on it (parse + check
//! against the station's target RobotWare, then lower to IR — the
//! generated text gets no shortcuts), executes the IR on the M4 virtual
//! controller, and returns the run report whose sampled trajectory the UI
//! plays back on the robot. [`build_source`] and [`simulate_source`] run
//! the same pipeline on hand-written RAPID text (the RAPID tab).
//!
//! Identifier and literal syntax follows the RAPID kernel
//! (3HAC050946-001 rev L §2.3: a letter then letters/digits/underscore,
//! at most 32 characters). Name collisions with reserved words or between
//! station entities are not pre-checked here: the parser and checker
//! report them with precise spans, which is the honest surface for them.

use crate::robot::RobotInstance;
use glam::{DQuat, DVec3};
use kine::ik;
use program_ir::ir::ModuleIr;
use rapid_core::diag::{Diagnostic, Severity};
use rapid_core::target::Target;
use rapid_core::{check, lower, parser};
use station_model::scene::{ObjectId, Pose, Station, TargetId};
use std::collections::BTreeMap;
use virtual_controller::exec::{self, ExecOptions, RunReport};

/// The predefined TCP speeds offered by the program panel: every `vN` of
/// 3HAC050917-001 §3.75 (the executor's `sysdata` holds the same table).
pub const SPEEDS: [&str; 25] = [
    "v5", "v10", "v20", "v30", "v40", "v50", "v60", "v80", "v100", "v150", "v200", "v300", "v400",
    "v500", "v600", "v800", "v1000", "v1500", "v2000", "v2500", "v3000", "v4000", "v5000", "v6000",
    "v7000",
];

/// The zones offered by the program panel: `fine` and every `zN` of
/// 3HAC050917-001 §3.102. The virtual controller blends a fly-by zone
/// between two linear or circular moves as a corner zone and rounds one
/// between two joint moves in the joints (A-M3-12); a zone between a
/// joint move and a linear or circular move runs as a stop point, and the
/// run log says so.
pub const ZONES: [&str; 15] = [
    "fine", "z0", "z1", "z5", "z10", "z15", "z20", "z30", "z40", "z50", "z60", "z80", "z100",
    "z150", "z200",
];

/// Between the paths of a call loop in messages (`Path_10 > Weave >
/// Path_10`): plain ASCII, which every interface font draws.
const CALLS: &str = " > ";

/// How a program row moves to its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveKind {
    /// `MoveJ`: joint interpolation.
    Joint,
    /// `MoveL`: linear TCP interpolation.
    Linear,
    /// `MoveC`: circular TCP interpolation through a circle point
    /// (3HAC050917-001 §1.145).
    Circular {
        /// The circle point the arc passes through on the way to the
        /// row's destination.
        via: TargetId,
    },
}

/// One motion instruction of the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramRow {
    /// The destination target.
    pub target: TargetId,
    /// Joint, linear or circular interpolation.
    pub kind: MoveKind,
    /// speeddata name (one of [`SPEEDS`], or any predefined `vN`).
    pub speed: String,
    /// zonedata name (one of [`ZONES`], or any predefined zone).
    pub zone: String,
}

/// A call of another path from inside a path: the RAPID procedure call
/// `Path_20;` (ProcCall, 3HAC050917-001 p. 552 in the RW 6 catalog),
/// placed between the path's moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathCall {
    /// How many of the path's moves run before the call: 0 calls first,
    /// `rows.len()` (or more) calls last.
    pub at: usize,
    /// The called path's name.
    pub path: String,
}

/// A raw RAPID instruction or external-module procedure call placed between
/// moves of a path (e.g. `WaitTime 0.5;`, `SetDO doWeld, 1;`, `TorchOn;`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathInstruction {
    /// How many of the path's moves run before this instruction: 0 runs first,
    /// `rows.len()` (or more) runs last.
    pub at: usize,
    /// The RAPID statement text (a trailing `;` is ensured when generating).
    pub text: String,
}

/// One step of a path, owned: a move, a call, or a custom instruction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathStep {
    /// A motion instruction.
    Move(ProgramRow),
    /// A call of another path, by name.
    Call(String),
    /// A RAPID instruction or external-module procedure call.
    Instr(String),
}

/// A step of a path by its index into the path's own lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepRef {
    /// `rows[i]`.
    Move(usize),
    /// `calls[i]`.
    Call(usize),
    /// `instructions[i]`.
    Instr(usize),
}

/// One path: a RAPID procedure of motion rows, calls of other paths, and
/// optional inline RAPID instructions / external calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramPath {
    /// Procedure name (a RAPID identifier, not `main`).
    pub name: String,
    /// The motion rows, in execution order.
    pub rows: Vec<ProgramRow>,
    /// Calls of other paths between the rows, in order within one place.
    pub calls: Vec<PathCall>,
    /// Inline RAPID instructions / external-module calls between the rows.
    pub instructions: Vec<PathInstruction>,
    /// `main` calls it (in the order of the paths).
    pub in_main: bool,
    /// Made from a process template: its name and each move's section,
    /// so the template's speeds can be applied to it again.
    pub process: Option<ProcessTag>,
}

/// Which process template made a path, and the section of each of its moves
/// (aligned with `rows`; when moves are added or removed since, the tag no
/// longer matches and is not used).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessTag {
    /// The template's name.
    pub template: String,
    /// Each move's section (approach, lead-in, process, lead-out, depart).
    pub roles: Vec<station_model::toolpath::Role>,
    /// The plate's thickness it was made for, tenths of mm (the process
    /// speed by the template's table).
    pub thickness_tenths: Option<u32>,
}

/// The name a move's section is saved under.
#[must_use]
pub fn role_id(r: station_model::toolpath::Role) -> &'static str {
    use station_model::toolpath::Role;
    match r {
        Role::Approach => "approach",
        Role::LeadIn => "lead_in",
        Role::Process => "process",
        Role::LeadOut => "lead_out",
        Role::Depart => "depart",
    }
}

/// The section saved under a name.
#[must_use]
pub fn role_from_id(id: &str) -> Option<station_model::toolpath::Role> {
    use station_model::toolpath::Role;
    [
        Role::Approach,
        Role::LeadIn,
        Role::Process,
        Role::LeadOut,
        Role::Depart,
    ]
    .into_iter()
    .find(|r| role_id(*r) == id)
}

impl ProgramPath {
    /// An empty path called from `main`.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            rows: Vec::new(),
            calls: Vec::new(),
            instructions: Vec::new(),
            in_main: true,
            process: None,
        }
    }

    /// The moves of the section move `k` is in: from the instruction or
    /// call before it to the next one (an I/O switch, a wait, a call ends a
    /// section).
    #[must_use]
    pub fn section_of(&self, k: usize) -> std::ops::Range<usize> {
        let n = self.rows.len();
        if k >= n {
            return k..k;
        }
        let bounds = self
            .calls
            .iter()
            .map(|c| c.at.min(n))
            .chain(self.instructions.iter().map(|i| i.at.min(n)));
        let (mut start, mut end) = (0, n);
        for at in bounds {
            if at <= k {
                start = start.max(at);
            } else {
                end = end.min(at);
            }
        }
        start..end
    }

    /// The steps in execution order: the calls and instructions placed before
    /// move `k` come before it, in list order; those past the last move close
    /// the path.
    #[must_use]
    pub fn order(&self) -> Vec<StepRef> {
        let n = self.rows.len();
        let mut out = Vec::with_capacity(n + self.calls.len() + self.instructions.len());
        for k in 0..=n {
            for (c, call) in self.calls.iter().enumerate() {
                if call.at.min(n) == k {
                    out.push(StepRef::Call(c));
                }
            }
            for (i, instr) in self.instructions.iter().enumerate() {
                if instr.at.min(n) == k {
                    out.push(StepRef::Instr(i));
                }
            }
            if k < n {
                out.push(StepRef::Move(k));
            }
        }
        out
    }

    /// The steps in execution order, owned.
    #[must_use]
    pub fn steps(&self) -> Vec<PathStep> {
        self.order()
            .into_iter()
            .filter_map(|s| self.step(s))
            .collect()
    }

    /// One step, owned.
    #[must_use]
    pub fn step(&self, at: StepRef) -> Option<PathStep> {
        match at {
            StepRef::Move(k) => self.rows.get(k).cloned().map(PathStep::Move),
            StepRef::Call(c) => self.calls.get(c).map(|c| PathStep::Call(c.path.clone())),
            StepRef::Instr(i) => self
                .instructions
                .get(i)
                .map(|ins| PathStep::Instr(ins.text.clone())),
        }
    }

    /// Replace the moves, calls and instructions with these steps, in this order.
    pub fn set_steps(&mut self, steps: Vec<PathStep>) {
        self.rows.clear();
        self.calls.clear();
        self.instructions.clear();
        for s in steps {
            match s {
                PathStep::Move(row) => self.rows.push(row),
                PathStep::Call(path) => self.calls.push(PathCall {
                    at: self.rows.len(),
                    path,
                }),
                PathStep::Instr(text) => self.instructions.push(PathInstruction {
                    at: self.rows.len(),
                    text,
                }),
            }
        }
    }

    /// Where move `k` stands among the steps ([`Self::order`]).
    #[must_use]
    pub fn position_of_move(&self, k: usize) -> Option<usize> {
        self.order().iter().position(|s| *s == StepRef::Move(k))
    }

    /// Take move `k` out; the calls and instructions around it keep their places
    /// among the other moves.
    pub fn remove_row(&mut self, k: usize) -> Option<ProgramRow> {
        if k >= self.rows.len() {
            return None;
        }
        for call in &mut self.calls {
            if call.at > k {
                call.at -= 1;
            }
        }
        for instr in &mut self.instructions {
            if instr.at > k {
                instr.at -= 1;
            }
        }
        Some(self.rows.remove(k))
    }

    /// Calls this path makes of `name` (RAPID names ignore case).
    #[must_use]
    pub fn calls_of(&self, name: &str) -> usize {
        self.calls
            .iter()
            .filter(|c| c.path.eq_ignore_ascii_case(name))
            .count()
    }

    /// The same moves the other way round: from the last target back to
    /// the first. Each stretch keeps how it is travelled — its
    /// interpolation, its speed and, for a MoveC, its circle point (the
    /// arc is the same arc run backwards) — and each target keeps how it
    /// is passed: its zone travels with it, so a stop point stays a stop
    /// point. The first move keeps the first row's interpolation and
    /// speed. A call stays at the target where it runs (one made before
    /// the first move closes the reversed path). An imported backup's
    /// routine reverses the same way (`ImportedCell::reverse_routine`).
    pub fn reverse(&mut self) {
        let rows = &self.rows;
        let n = rows.len();
        if n < 2 {
            return;
        }
        // A call after move i-1 runs with the robot at that move's target,
        // which the reversed path reaches after n - i + 1 moves.
        let mut calls: Vec<PathCall> = self
            .calls
            .iter()
            .rev()
            .map(|c| PathCall {
                at: (n + 1).saturating_sub(c.at.min(n)).min(n),
                path: c.path.clone(),
            })
            .collect();
        calls.sort_by_key(|c| c.at);
        self.calls = calls;
        let mut instructions: Vec<PathInstruction> = self
            .instructions
            .iter()
            .rev()
            .map(|ins| PathInstruction {
                at: (n + 1).saturating_sub(ins.at.min(n)).min(n),
                text: ins.text.clone(),
            })
            .collect();
        instructions.sort_by_key(|ins| ins.at);
        self.instructions = instructions;
        let rows = &self.rows;
        let mut out = Vec::with_capacity(n);
        out.push(ProgramRow {
            target: rows[n - 1].target,
            kind: rows[0].kind,
            speed: rows[0].speed.clone(),
            zone: rows[n - 1].zone.clone(),
        });
        // Row i ran from rows[i-1].target to rows[i].target.
        for i in (1..n).rev() {
            out.push(ProgramRow {
                target: rows[i - 1].target,
                kind: rows[i].kind,
                speed: rows[i].speed.clone(),
                zone: rows[i - 1].zone.clone(),
            });
        }
        // A first row that was a MoveC cannot start the reversed path.
        if let Some(first) = out.first_mut()
            && matches!(first.kind, MoveKind::Circular { .. })
        {
            first.kind = MoveKind::Joint;
        }
        self.rows = out;
    }
}

/// The station's program: what the Program panel edits and simulates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// RAPID module name.
    pub module_name: String,
    /// Target RobotWare the generated source is checked against (ADR-009).
    pub robotware: String,
    /// The paths, in the order `main` calls them.
    pub paths: Vec<ProgramPath>,
    /// Configurations given to targets (a suggestion of the reach check
    /// applied): written into their robtargets instead of the one the
    /// walk finds ([`crate::reach::written_confs`]).
    pub confs: BTreeMap<TargetId, ik::ConfData>,
    /// Speeds the program declares itself (`CONST speeddata`): name to TCP
    /// speed in tenths of mm/s (exact, comparable). Declared when a move
    /// uses them; the predefined `vN` need none.
    pub speeds: BTreeMap<String, u32>,
    /// Which text a run of the station runs: the one its paths generate,
    /// or its RAPID code as written ([`station_source`]).
    pub runs: RunsFrom,
}

/// Which text a station's runs and builds use ([`station_source`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RunsFrom {
    /// The text the paths generate ([`generate_source`]): what a station
    /// has always run.
    #[default]
    Paths,
    /// The station's RAPID code as written (`AppState::rapid`), with
    /// everything the paths cannot hold: I/O, waits, error handlers,
    /// interrupts, routines that are not paths.
    Code,
}

impl RunsFrom {
    /// The word `program.runs from=` takes and the station file writes.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Paths => "paths",
            Self::Code => "code",
        }
    }

    /// The value of a word of [`RunsFrom::word`] (any case).
    #[must_use]
    pub fn from_word(word: &str) -> Option<Self> {
        if word.eq_ignore_ascii_case("paths") {
            Some(Self::Paths)
        } else if word.eq_ignore_ascii_case("code") {
            Some(Self::Code)
        } else {
            None
        }
    }
}

impl Default for Program {
    fn default() -> Self {
        Self {
            module_name: "MainModule".to_owned(),
            // RobotWare 6.10.01 is the release the toolchain is verified
            // against; the demo station checks against it.
            robotware: "6.10.01".to_owned(),
            paths: Vec::new(),
            confs: BTreeMap::new(),
            speeds: BTreeMap::new(),
            runs: RunsFrom::Paths,
        }
    }
}

impl Program {
    /// Every row of every path, in path order.
    pub fn all_rows(&self) -> impl Iterator<Item = &ProgramRow> {
        self.paths.iter().flat_map(|p| p.rows.iter())
    }

    /// How many rows use a target (as destination or circle point).
    #[must_use]
    pub fn rows_using(&self, id: TargetId) -> usize {
        self.all_rows()
            .filter(|r| r.target == id || matches!(r.kind, MoveKind::Circular { via } if via == id))
            .count()
    }

    /// The path with this name.
    #[must_use]
    pub fn path_index(&self, name: &str) -> Option<usize> {
        self.paths
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// A path name not taken yet: `base_10`, `base_20`, …
    #[must_use]
    pub fn unique_path_name(&self, base: &str, taken: &dyn Fn(&str) -> bool) -> String {
        (1..)
            .map(|k: u32| format!("{base}_{}", k * 10))
            .find(|n| self.path_index(n).is_none() && !taken(n))
            .unwrap_or_else(|| base.to_owned())
    }

    /// Why `name` cannot name a path (other than `except`), if it cannot:
    /// not a RAPID identifier, `main`, or taken.
    #[must_use]
    pub fn path_name_problem(&self, name: &str, except: Option<usize>) -> Option<ProgramError> {
        if check_ident(name).is_err() || name.eq_ignore_ascii_case("main") {
            return Some(ProgramError::BadIdentifier(name.to_owned()));
        }
        match self.path_index(name) {
            Some(i) if Some(i) != except => Some(ProgramError::DuplicatePath(name.to_owned())),
            _ => None,
        }
    }

    /// The paths path `from` calls, directly or through other paths, with
    /// the chain that reaches each (`from` first).
    fn reachable(&self, from: usize) -> Vec<(usize, Vec<usize>)> {
        let mut out: Vec<(usize, Vec<usize>)> = Vec::new();
        let mut todo: Vec<(usize, Vec<usize>)> = vec![(from, vec![from])];
        while let Some((at, chain)) = todo.pop() {
            let Some(path) = self.paths.get(at) else {
                continue;
            };
            for call in &path.calls {
                let Some(next) = self.path_index(&call.path) else {
                    continue;
                };
                if out.iter().any(|(p, _)| *p == next) {
                    continue;
                }
                let mut c = chain.clone();
                c.push(next);
                out.push((next, c.clone()));
                if next != from {
                    todo.push((next, c));
                }
            }
        }
        out
    }

    /// Why path `caller` cannot call path `callee`: an unknown path, the
    /// path itself, or a call that would come back to `caller` (the
    /// program would never end).
    #[must_use]
    pub fn call_problem(&self, caller: usize, callee: usize) -> Option<ProgramError> {
        let name = |i: usize| self.paths.get(i).map(|p| p.name.clone());
        let (Some(from), Some(_)) = (name(caller), name(callee)) else {
            return Some(ProgramError::UnknownPath(format!("#{callee}")));
        };
        if caller == callee {
            return Some(ProgramError::RecursiveCall(format!("{from}{CALLS}{from}")));
        }
        let back = self
            .reachable(callee)
            .into_iter()
            .find(|(p, _)| *p == caller);
        back.map(|(_, chain)| {
            let mut names = vec![from];
            names.extend(chain.into_iter().filter_map(name));
            ProgramError::RecursiveCall(names.join(CALLS))
        })
    }

    /// A path that runs itself again through its calls, with the loop
    /// (`Path_10 > Path_20 > Path_10`), if any does.
    #[must_use]
    pub fn call_cycle(&self) -> Option<String> {
        (0..self.paths.len()).find_map(|i| {
            self.reachable(i)
                .into_iter()
                .find(|(p, _)| *p == i)
                .map(|(_, chain)| {
                    chain
                        .into_iter()
                        .filter_map(|k| self.paths.get(k).map(|p| p.name.clone()))
                        .collect::<Vec<_>>()
                        .join(CALLS)
                })
        })
    }

    /// The paths that call `name`, by index.
    #[must_use]
    pub fn callers_of(&self, name: &str) -> Vec<usize> {
        self.paths
            .iter()
            .enumerate()
            .filter(|(_, p)| p.calls_of(name) > 0)
            .map(|(i, _)| i)
            .collect()
    }
}

/// Why program text could not be generated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgramError {
    /// The program has no rows.
    NoRows,
    /// A row references a target that no longer exists.
    UnknownTarget,
    /// A station name is not a legal RAPID identifier (kernel §2.3).
    BadIdentifier(String),
    /// The requested RobotWare target string is not understood.
    BadRobotWare(String),
    /// Simulation needs a robot in the station.
    NoRobot,
    /// A MoveC row's circle point and destination sit in different work
    /// objects; the instruction's one `\WObj` argument covers both
    /// robtargets (§1.145).
    CircleFrameMismatch {
        /// The circle point's name.
        via: String,
        /// The destination's name.
        to: String,
    },
    /// Two paths share a name.
    DuplicatePath(String),
    /// No path of that name to run.
    UnknownPath(String),
    /// The robot's tool cannot be written (why).
    BadTool(String),
    /// A path would run itself again through its calls (the loop).
    RecursiveCall(String),
    /// A speed the program declares cannot be written (why).
    BadSpeed(String),
    /// The station runs its RAPID code as written ([`RunsFrom::Code`]) and
    /// has no code.
    NoCode,
}

impl std::fmt::Display for ProgramError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoRows => write!(f, "the program has no moves yet"),
            Self::UnknownTarget => {
                write!(f, "a program row points at a target that no longer exists")
            }
            Self::BadIdentifier(name) => write!(
                f,
                "'{name}' is not a legal RAPID name (a letter, then letters, digits or \
                 '_', at most 32 characters) — rename it in the station"
            ),
            Self::BadRobotWare(s) => {
                write!(f, "'{s}' is not a RobotWare version this build understands")
            }
            Self::NoRobot => write!(f, "the station has no robot to simulate with"),
            Self::CircleFrameMismatch { via, to } => write!(
                f,
                "MoveC through '{via}' to '{to}': both targets must sit in the same \
                 work object (one \\WObj argument covers the circle point and the \
                 destination)"
            ),
            Self::DuplicatePath(name) => write!(f, "two paths are called '{name}'"),
            Self::UnknownPath(name) => write!(f, "there is no path called '{name}'"),
            Self::BadTool(why) => write!(f, "the robot's tool: {why}"),
            Self::BadSpeed(why) => write!(f, "a speed of the program: {why}"),
            Self::NoCode => write!(
                f,
                "the station runs its RAPID code as written, and it has no code yet — write \
                 it (rapid.write, or Synchronize to RAPID), or run the paths again \
                 (program.runs from=paths)"
            ),
            Self::RecursiveCall(chain) => write!(
                f,
                "{chain}: the path would run itself again without end — remove one of \
                 these calls"
            ),
        }
    }
}

/// What a build produced: the generated source, every diagnostic from
/// parse + check + lower, and the IR when nothing errored.
#[derive(Debug, Clone)]
pub struct BuildResult {
    /// The generated RAPID module text.
    pub source: String,
    /// Parse, check and lower diagnostics, in that order.
    pub diagnostics: Vec<Diagnostic>,
    /// The lowered module; `None` when any diagnostic is an error.
    pub module: Option<ModuleIr>,
}

impl BuildResult {
    /// True when nothing stops execution.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.module.is_some()
            && !self
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error)
    }
}

/// A finished simulation: the source it ran, build warnings, and the run
/// report (whose own `error` field is the runtime verdict).
#[derive(Debug, Clone)]
pub struct Simulation {
    /// The generated RAPID module text.
    pub source: String,
    /// Build diagnostics (warnings only; errors prevent simulation).
    pub diagnostics: Vec<Diagnostic>,
    /// The virtual controller's run report.
    pub report: RunReport,
    /// This run's Closest approaches, worked out the first time they are
    /// asked for. It belongs to the run, so a new run never shows an older
    /// run's numbers, however alike their timings.
    path_stats: std::sync::OnceLock<crate::imported::PathStats>,
    /// Which run this is: a number no other run of this process has (a
    /// copy of the run keeps it). A check made of a run in the background
    /// is kept only while the same run is shown.
    run_id: u64,
    /// How the run was started (entry, start joints, speed override, warm
    /// start), when whoever ran it knows; a station backup records it.
    run: Option<crate::imported::RunSettings>,
}

/// The next [`Simulation::run_id`].
static NEXT_RUN_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl Simulation {
    /// A finished run.
    #[must_use]
    pub fn new(source: String, diagnostics: Vec<Diagnostic>, report: RunReport) -> Self {
        Self {
            source,
            diagnostics,
            report,
            path_stats: std::sync::OnceLock::new(),
            run_id: NEXT_RUN_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            run: None,
        }
    }

    /// This run, recorded as started with `settings`.
    #[must_use]
    pub fn with_run(mut self, settings: crate::imported::RunSettings) -> Self {
        self.run = Some(settings);
        self
    }

    /// How the run was started, when that was recorded
    /// ([`Simulation::with_run`]).
    #[must_use]
    pub fn run(&self) -> Option<&crate::imported::RunSettings> {
        self.run.as_ref()
    }

    /// Which run this is (see the field): equal only for the same run and
    /// its copies.
    #[must_use]
    pub fn run_id(&self) -> u64 {
        self.run_id
    }

    /// The run's [`crate::imported::PathStats`] as a station's run gives
    /// them (computed once per run on `robot`, the robot it ran on).
    #[must_use]
    pub fn path_stats(&self, robot: &kine::model::RobotModel) -> crate::imported::PathStats {
        *self
            .path_stats
            .get_or_init(|| crate::imported::station_path_stats(robot, &self.report))
    }
}

/// Why a simulation could not run (a run that fails *inside* the virtual
/// controller is not this: it returns a [`Simulation`] whose report carries
/// the error).
#[derive(Debug, Clone)]
pub enum SimError {
    /// Text generation failed.
    Program(ProgramError),
    /// The generated source did not build; here is everything to show.
    Build(Box<BuildResult>),
}

impl std::fmt::Display for SimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Program(e) => e.fmt(f),
            Self::Build(b) => {
                let errors = b
                    .diagnostics
                    .iter()
                    .filter(|d| d.severity == Severity::Error)
                    .count();
                // The generated text, or code as written (a station that
                // runs its code, the RAPID tab's own run).
                write!(f, "the program's RAPID does not build ({errors} error(s))")
            }
        }
    }
}

/// Generate the RAPID module text for `program` over `station`.
///
/// Robtargets are written in the frame of the work object each target is
/// parented to (world / `wobj0` for frameless targets): a target's pose is
/// the tool frame, written as it is ([`crate::robot::flange_pose_for_target`]).
/// Configuration data is computed by IK when a robot is
/// given, seeded row to row from home; unreachable rows get `[0,0,0,0]`
/// and fail honestly at simulation time instead.
///
/// # Errors
/// [`ProgramError`] when the program is empty, a row's target is gone, or
/// a needed station name is not a RAPID identifier.
pub fn generate_source(
    station: &Station,
    robot: Option<&RobotInstance>,
    program: &Program,
) -> Result<String, ProgramError> {
    if program.all_rows().next().is_none() {
        return Err(ProgramError::NoRows);
    }
    check_ident(&program.module_name)?;
    for (i, path) in program.paths.iter().enumerate() {
        if let Some(problem) = program.path_name_problem(&path.name, Some(i)) {
            return Err(problem);
        }
        if let Some(call) = path
            .calls
            .iter()
            .find(|c| program.path_index(&c.path).is_none())
        {
            return Err(ProgramError::UnknownPath(call.path.clone()));
        }
    }
    if let Some(chain) = program.call_cycle() {
        return Err(ProgramError::RecursiveCall(chain));
    }

    // Collect the targets and work-object frames the rows use, in first-use
    // order, deduplicated. A MoveC circle point is collected before its
    // destination, matching the instruction's argument order.
    let mut frames: Vec<ObjectId> = Vec::new();
    let mut targets: Vec<TargetId> = Vec::new();
    for row in program.all_rows() {
        let mut ids: Vec<TargetId> = Vec::with_capacity(2);
        if let MoveKind::Circular { via } = row.kind {
            ids.push(via);
        }
        ids.push(row.target);
        let mut row_frames: Vec<(String, Option<ObjectId>)> = Vec::with_capacity(2);
        for id in ids {
            let t = station
                .targets()
                .iter()
                .find(|t| t.id == id)
                .ok_or(ProgramError::UnknownTarget)?;
            row_frames.push((t.name.clone(), t.frame));
            if !targets.contains(&t.id) {
                targets.push(t.id);
            }
            if let Some(frame) = t.frame
                && !frames.contains(&frame)
            {
                frames.push(frame);
            }
        }
        // A MoveC writes one \WObj for both its robtargets (§1.145), so the
        // circle point and the destination must share a work object.
        if row_frames.len() == 2 && row_frames[0].1 != row_frames[1].1 {
            let mut names = row_frames.into_iter().map(|(name, _)| name);
            return Err(ProgramError::CircleFrameMismatch {
                via: names.next().unwrap_or_default(),
                to: names.next().unwrap_or_default(),
            });
        }
    }

    let mut out = String::new();
    out.push_str(&format!("MODULE {}\n", program.module_name));
    // The robot's tool, when it has one (tool0 is predefined).
    let tool = robot.and_then(|r| r.tool.as_ref());
    if let Some(t) = tool {
        if let Some(why) = t.problem() {
            return Err(ProgramError::BadTool(why));
        }
        out.push_str(&format!("    {}\n", t.rapid_decl()));
    }
    let tool_name = tool.map_or("tool0", |t| t.name.as_str());

    // Speeds the program declares itself, those its moves use.
    for (name, tenths) in &program.speeds {
        if !program
            .all_rows()
            .any(|r| r.speed.eq_ignore_ascii_case(name))
        {
            continue;
        }
        check_ident(name)?;
        out.push_str(&format!(
            "    CONST speeddata {name} := {};\n",
            speeddata_literal(*tenths)?
        ));
    }

    // Work-object declarations: fixed user frame at the station object's
    // world pose, object frame identity (wobjdata layout per §3.99).
    for frame in &frames {
        let Some(obj) = station.object(*frame) else {
            return Err(ProgramError::UnknownTarget);
        };
        check_ident(&obj.name)?;
        let pose = station.world_pose(*frame).unwrap_or(Pose::IDENTITY);
        out.push_str(&format!(
            "    TASK PERS wobjdata {} := [FALSE, TRUE, \"\", {}, [[0, 0, 0], [1, 0, 0, 0]]];\n",
            obj.name,
            fmt_pose(pose)
        ));
    }

    // Robtarget declarations, with the configurations of
    // `written_target_confs`.
    let confs = written_target_confs(station, robot, program);
    for id in &targets {
        let Some(t) = station.targets().iter().find(|t| t.id == *id) else {
            return Err(ProgramError::UnknownTarget);
        };
        check_ident(&t.name)?;
        // A target is the tool frame (robot::flange_pose_for_target).
        let rt_pose = t.pose;
        let conf = confs.get(id).copied().unwrap_or([0, 0, 0, 0]);
        out.push_str(&format!(
            "    CONST robtarget {} := [{}, {}, [{}, {}, {}, {}], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];\n",
            t.name,
            fmt_pos(rt_pose.translation),
            fmt_orient(rt_pose.rotation),
            conf[0],
            conf[1],
            conf[2],
            conf[3],
        ));
    }

    // main calls the paths marked for it, in order; each path is a
    // procedure of its own (a procedure call is the routine name followed
    // by `;`: ProcCall, 3HAC050917-001 p. 552 in the RW 6 catalog).
    out.push_str("\n    PROC main()\n");
    for path in program.paths.iter().filter(|p| p.in_main) {
        out.push_str(&format!("        {};\n", path.name));
    }
    out.push_str("    ENDPROC\n");
    for path in &program.paths {
        push_path(&mut out, station, program, path, tool_name)?;
    }
    out.push_str("ENDMODULE\n");
    Ok(out)
}

/// The configuration [`generate_source`] writes into each robtarget the
/// program moves to (destinations and circle points): the one the robot
/// arrives in when the program is walked from home (joint moves to the
/// nearest, linear moves followed), or the one given to the target
/// ([`Program::confs`]), so the written program matches what the moves do
/// (`reach`). Targets the walk does not reach are chained through IK in
/// first-use order; `[0, 0, 0, 0]` where IK has no answer.
pub(crate) fn written_target_confs(
    station: &Station,
    robot: Option<&RobotInstance>,
    program: &Program,
) -> BTreeMap<TargetId, [i32; 4]> {
    let mut order: Vec<TargetId> = Vec::new();
    for row in program.all_rows() {
        if let MoveKind::Circular { via } = row.kind
            && !order.contains(&via)
        {
            order.push(via);
        }
        if !order.contains(&row.target) {
            order.push(row.target);
        }
    }
    let walked = robot.map(|r| crate::reach::written_confs(station, r, program));
    let mut seed = [0.0_f64; 6];
    let mut out = BTreeMap::new();
    for id in order {
        let chained = conf_for(station, robot, id, &mut seed);
        let conf = walked
            .as_ref()
            .and_then(|w| w.get(&id))
            .or_else(|| program.confs.get(&id))
            .map_or(chained, |c| [c.cf1, c.cf4, c.cf6, c.cfx]);
        out.insert(id, conf);
    }
    out
}

/// `[v_tcp, v_ori, v_leax, v_reax]` (speeddata, 3HAC050917-001 §3.75) for a
/// TCP speed in tenths of mm/s: the other three as the controller's
/// predefined `v100` carries them (its own table, `sysdata`).
///
/// # Errors
/// [`ProgramError::BadSpeed`] for a zero speed or when the table has no
/// `v100`.
pub(crate) fn speeddata_literal(tenths: u32) -> Result<String, ProgramError> {
    if tenths == 0 {
        return Err(ProgramError::BadSpeed(
            "a TCP speed above 0 mm/s".to_owned(),
        ));
    }
    let rest: Option<Vec<f64>> = virtual_controller::sysdata::lookup("v100").and_then(|v| {
        let items = v.as_aggregate().ok()?;
        items.get(1..4)?.iter().map(|x| x.as_num().ok()).collect()
    });
    let Some(rest) = rest else {
        return Err(ProgramError::BadSpeed(
            "no predefined v100 to copy from".to_owned(),
        ));
    };
    Ok(format!(
        "[{}, {}, {}, {}]",
        fmt_num(f64::from(tenths) / 10.0),
        fmt_num(rest[0]),
        fmt_num(rest[1]),
        fmt_num(rest[2])
    ))
}

/// One path's procedure: its moves and calls in order.
fn push_path(
    out: &mut String,
    station: &Station,
    program: &Program,
    path: &ProgramPath,
    tool: &str,
) -> Result<(), ProgramError> {
    out.push_str(&format!("\n    PROC {}()\n", path.name));
    for step in path.order() {
        match step {
            StepRef::Move(k) => {
                if let Some(row) = path.rows.get(k) {
                    push_row(out, station, row, tool)?;
                }
            }
            StepRef::Call(c) => {
                let Some(call) = path.calls.get(c) else {
                    continue;
                };
                // Written with the callee's own spelling.
                let callee = program
                    .path_index(&call.path)
                    .and_then(|i| program.paths.get(i))
                    .ok_or_else(|| ProgramError::UnknownPath(call.path.clone()))?;
                out.push_str(&format!("        {};\n", callee.name));
            }
            StepRef::Instr(i) => {
                let Some(ins) = path.instructions.get(i) else {
                    continue;
                };
                let stmt = ins.text.trim();
                if stmt.is_empty() {
                    continue;
                }
                if stmt.ends_with(';') || stmt.starts_with('!') {
                    out.push_str(&format!("        {stmt}\n"));
                } else {
                    out.push_str(&format!("        {stmt};\n"));
                }
            }
        }
    }
    out.push_str("    ENDPROC\n");
    Ok(())
}

/// One path as RAPID text (`PROC … ENDPROC`), for the clipboard: its
/// moves and calls, the tool the program uses.
///
/// # Errors
/// [`ProgramError`] for an unknown path or a step that cannot be written.
pub fn path_text(
    station: &Station,
    robot: Option<&RobotInstance>,
    program: &Program,
    index: usize,
) -> Result<String, ProgramError> {
    let path = program
        .paths
        .get(index)
        .ok_or_else(|| ProgramError::UnknownPath(format!("#{index}")))?;
    let tool = robot
        .and_then(|r| r.tool.as_ref())
        .map_or("tool0", |t| t.name.as_str());
    let mut out = String::new();
    push_path(&mut out, station, program, path, tool)?;
    // Without the module's indentation.
    Ok(out
        .trim_start_matches('\n')
        .lines()
        .map(|l| l.strip_prefix("    ").unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n")
}

/// Move rows as RAPID instruction lines (`MoveL Target_10, v200, z1,
/// tool0;`), for the clipboard.
///
/// # Errors
/// [`ProgramError::UnknownTarget`] when a row's target is gone.
pub fn rows_text(
    station: &Station,
    robot: Option<&RobotInstance>,
    rows: &[ProgramRow],
) -> Result<String, ProgramError> {
    let tool = robot
        .and_then(|r| r.tool.as_ref())
        .map_or("tool0", |t| t.name.as_str());
    let mut out = String::new();
    for row in rows {
        push_row(&mut out, station, row, tool)?;
    }
    Ok(out
        .lines()
        .map(str::trim_start)
        .collect::<Vec<_>>()
        .join("\n")
        + "\n")
}

/// A target's `CONST robtarget` declaration as the program writes it (its
/// work object's frame, configuration by IK from home), for the
/// clipboard.
///
/// # Errors
/// [`ProgramError`] for an unknown target or a name that is not a RAPID
/// identifier.
pub fn robtarget_text(
    station: &Station,
    robot: Option<&RobotInstance>,
    id: TargetId,
) -> Result<String, ProgramError> {
    let t = station
        .targets()
        .iter()
        .find(|t| t.id == id)
        .ok_or(ProgramError::UnknownTarget)?;
    check_ident(&t.name)?;
    let mut seed = [0.0_f64; 6];
    let conf = conf_for(station, robot, id, &mut seed);
    Ok(format!(
        "CONST robtarget {} := [{}, {}, [{}, {}, {}, {}], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];",
        t.name,
        fmt_pos(t.pose.translation),
        fmt_orient(t.pose.rotation),
        conf[0],
        conf[1],
        conf[2],
        conf[3],
    ))
}

/// One move instruction line.
fn push_row(
    out: &mut String,
    station: &Station,
    row: &ProgramRow,
    tool: &str,
) -> Result<(), ProgramError> {
    let Some(t) = station.targets().iter().find(|t| t.id == row.target) else {
        return Err(ProgramError::UnknownTarget);
    };
    let wobj = match t.frame.and_then(|f| station.object(f)) {
        Some(obj) => format!(" \\WObj:={}", obj.name),
        None => String::new(),
    };
    let tail = format!("{}, {}, {}, {tool}{wobj};", t.name, row.speed, row.zone);
    match row.kind {
        MoveKind::Joint => out.push_str(&format!("        MoveJ {tail}\n")),
        MoveKind::Linear => out.push_str(&format!("        MoveL {tail}\n")),
        MoveKind::Circular { via } => {
            // MoveC CirPoint, ToPoint, Speed, Zone, Tool (§1.145).
            let Some(v) = station.targets().iter().find(|t| t.id == via) else {
                return Err(ProgramError::UnknownTarget);
            };
            out.push_str(&format!("        MoveC {}, {tail}\n", v.name));
        }
    }
    Ok(())
}

/// Parse and check RAPID `source` against RobotWare `robotware`, then
/// lower to IR: the exact pipeline the program rows go through, usable on
/// hand-written module text (the RAPID tab). All diagnostics are returned
/// in source order of the stages.
///
/// # Errors
/// [`ProgramError::BadRobotWare`] when the version string is not
/// understood. Problems in the text itself are not an `Err`: they come
/// back as diagnostics inside the [`BuildResult`].
pub fn build_source(source: String, robotware: &str) -> Result<BuildResult, ProgramError> {
    let target =
        Target::parse(robotware).map_err(|_| ProgramError::BadRobotWare(robotware.to_owned()))?;
    let parsed = parser::parse_module_for(&source, &target);
    let mut diagnostics = parsed.diagnostics;
    let Some(ast) = parsed.module else {
        return Ok(BuildResult {
            source,
            diagnostics,
            module: None,
        });
    };
    diagnostics.extend(check::check_module_for(&ast, &target));
    if diagnostics.iter().any(|d| d.severity == Severity::Error) {
        return Ok(BuildResult {
            source,
            diagnostics,
            module: None,
        });
    }
    let lowered = lower::lower_module(&ast);
    diagnostics.extend(lowered.diagnostics);
    Ok(BuildResult {
        source,
        diagnostics,
        module: lowered.module,
    })
}

/// Generate and build: parse and check against the program's RobotWare
/// target, then lower to IR.
///
/// # Errors
/// [`ProgramError`] when the source could not even be generated.
pub fn build(
    station: &Station,
    robot: Option<&RobotInstance>,
    program: &Program,
) -> Result<BuildResult, ProgramError> {
    let source = generate_source(station, robot, program)?;
    build_source(source, &program.robotware)
}

/// The RAPID text a station runs and builds: its code as written when it
/// runs from code ([`RunsFrom::Code`]), else the text its paths generate.
/// Every station run (the window's, `simulate`, the controller the
/// `controller.*` commands host) and `program.check` take it from here.
///
/// # Errors
/// [`ProgramError::NoCode`] for a station that runs its code and has none;
/// otherwise what [`generate_source`] refuses.
pub fn station_source(state: &crate::state::AppState) -> Result<String, ProgramError> {
    match state.program.runs {
        RunsFrom::Code => state
            .rapid
            .as_ref()
            .map(|c| c.text.clone())
            .ok_or(ProgramError::NoCode),
        RunsFrom::Paths => generate_source(&state.station, state.robot.as_ref(), &state.program),
    }
}

/// Build what the station runs ([`station_source`]) for its RobotWare:
/// what `program.check` reports on a station.
///
/// # Errors
/// As [`station_source`], and [`ProgramError::BadRobotWare`].
pub fn build_station(state: &crate::state::AppState) -> Result<BuildResult, ProgramError> {
    build_source(station_source(state)?, &state.program.robotware)
}

/// Build RAPID text and run it on the virtual controller (entry `main`),
/// starting from the robot's current joints.
///
/// # Errors
/// [`SimError`] when the text does not build; a run that starts and then
/// fails returns `Ok` with the failure inside the report.
pub fn simulate_source(
    station: &Station,
    robot: &RobotInstance,
    source: String,
    robotware: &str,
) -> Result<Simulation, SimError> {
    simulate_source_entry(station, robot, source, robotware, "main")
}

/// [`simulate_source`] from another entry routine (one path).
///
/// # Errors
/// As [`simulate_source`].
pub fn simulate_source_entry(
    station: &Station,
    robot: &RobotInstance,
    source: String,
    robotware: &str,
    entry: &str,
) -> Result<Simulation, SimError> {
    simulate_source_with(
        station,
        robot,
        source,
        robotware,
        entry,
        &RunControls::default(),
    )
}

/// [`simulate_source_entry`] with `controls`: the simulated I/O of the run
/// ([`RunControls::io`]; the window's RAPID tab and the engine give the
/// station's, [`crate::io::IoModel::setup_for_run`]).
///
/// # Errors
/// As [`simulate_source`].
pub fn simulate_source_with(
    station: &Station,
    robot: &RobotInstance,
    source: String,
    robotware: &str,
    entry: &str,
    controls: &RunControls,
) -> Result<Simulation, SimError> {
    let base_pose = station.world_pose(robot.base).unwrap_or(Pose::IDENTITY);
    run_source(
        &robot.model,
        base_pose,
        robot.joints,
        source,
        robotware,
        entry,
        controls,
    )
}

/// What a run is given besides its program: the simulated I/O, and what
/// can watch and stop it from another thread.
#[derive(Debug, Clone, Default)]
pub struct RunControls {
    /// Set to stop the run at its next instruction.
    pub stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// The virtual time reached, in milliseconds.
    pub progress_ms: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
    /// The simulated I/O: the signal list, the scripted inputs and the
    /// automatic answer. The default has none of them (every signal name
    /// starts at 0, a wait nothing ends is an error).
    pub io: virtual_controller::io::IoSetup,
}

/// Build RAPID text and run `entry` with a robot model at `base_pose`,
/// from `start_joints` — everything it needs owned, so it runs on another
/// thread — watched and stoppable through `controls`.
///
/// # Errors
/// As [`simulate_source`].
pub fn run_source(
    model: &kine::model::RobotModel,
    base_pose: Pose,
    start_joints: [f64; 6],
    source: String,
    robotware: &str,
    entry: &str,
    controls: &RunControls,
) -> Result<Simulation, SimError> {
    run_with_options(
        model,
        source,
        robotware,
        run_options(base_pose, start_joints, entry, 100, controls),
    )
}

/// The options of a run of a station program: the one place they are
/// made. A plain run ([`run_source`], `simulate`), the run of one path and
/// the program a controller hosts ([`crate::vcbuild::station_program`])
/// all start from these, so the same source gives the same run whichever
/// way it is started. `speed_pct` is the speed override, 1 to 100 (a value
/// outside is taken as the nearer end).
#[must_use]
pub fn run_options(
    base_pose: Pose,
    start_joints: [f64; 6],
    entry: &str,
    speed_pct: u8,
    controls: &RunControls,
) -> ExecOptions {
    ExecOptions {
        entry: entry.to_owned(),
        base_pose,
        start_joints,
        // 100 % is the engine's own default, to the bit.
        speed_override: f64::from(speed_pct.clamp(1, 100)) / 100.0,
        stop: controls.stop.clone(),
        progress_ms: controls.progress_ms.clone(),
        io: controls.io.clone(),
        ..ExecOptions::default()
    }
}

/// How a station's program is run: the one configuration of
/// [`run_station`], and of the controller that hosts the program
/// ([`crate::vcbuild::station_program`]).
#[derive(Debug, Clone, PartialEq)]
pub struct RunConfig {
    /// The routine to run: `main`, or one of the paths (of a station that
    /// runs its code, any routine of the code).
    pub entry: String,
    /// The speed override in percent, 1 to 100 (a value outside is taken
    /// as the nearer end).
    pub speed_pct: u8,
    /// The trajectory's sampling period (s). The window never changes it:
    /// it shows the run between samples ([`joints_at`]).
    pub sample_dt: f64,
}

impl Default for RunConfig {
    /// `main` at 100 %, sampled as the engine samples by default.
    fn default() -> Self {
        Self {
            entry: "main".to_owned(),
            speed_pct: 100,
            sample_dt: ExecOptions::default().sample_dt,
        }
    }
}

impl RunConfig {
    /// `entry` at `speed_pct`, sampled as by default.
    #[must_use]
    pub fn new(entry: &str, speed_pct: u8) -> Self {
        Self {
            entry: entry.to_owned(),
            speed_pct,
            ..Self::default()
        }
    }
}

/// The options of a run of the station of `state` with `cfg`: its robot's
/// base and joints now (every run starts where the robot stands), the
/// station's simulated I/O ([`crate::io::IoModel::setup_for_run`],
/// whatever `controls.io` holds), the entry, the override and the sampling
/// of `cfg`. The one place a station run's options are made: [`run_station`]
/// and the controller that hosts the program take them from here. A
/// station without a robot gives the identity base and zero joints; whoever
/// runs it refuses such a station first.
#[must_use]
pub fn station_options(
    state: &crate::state::AppState,
    cfg: &RunConfig,
    controls: &RunControls,
) -> ExecOptions {
    let (base_pose, start_joints) = state
        .robot
        .as_ref()
        .map_or((Pose::IDENTITY, [0.0; 6]), |r| {
            (
                state.station.world_pose(r.base).unwrap_or(Pose::IDENTITY),
                r.joints,
            )
        });
    let controls = RunControls {
        io: state.io.setup_for_run(None),
        ..controls.clone()
    };
    ExecOptions {
        sample_dt: cfg.sample_dt,
        ..run_options(
            base_pose,
            start_joints,
            &cfg.entry,
            cfg.speed_pct,
            &controls,
        )
    }
}

/// [`station_options`] for `entry` at `speed_pct`, sampled as by default.
#[must_use]
pub fn station_run_options(
    state: &crate::state::AppState,
    entry: &str,
    speed_pct: u8,
    controls: &RunControls,
) -> ExecOptions {
    station_options(state, &RunConfig::new(entry, speed_pct), controls)
}

/// The routine a station run starts with, as the program spells it:
/// `main`; for a station that runs its paths, a path by its name (it must
/// exist, and have moves or calls); for a station that runs its code, the
/// name as given (the build says when the code has no such routine).
///
/// # Errors
/// [`ProgramError::UnknownPath`], [`ProgramError::NoRows`].
pub fn station_entry(state: &crate::state::AppState, entry: &str) -> Result<String, ProgramError> {
    if entry.eq_ignore_ascii_case("main") {
        return Ok("main".to_owned());
    }
    if state.program.runs == RunsFrom::Code {
        return Ok(entry.to_owned());
    }
    let program = &state.program;
    let Some(i) = program.path_index(entry) else {
        return Err(ProgramError::UnknownPath(entry.to_owned()));
    };
    let path = &program.paths[i];
    if path.rows.is_empty() && path.calls.is_empty() {
        return Err(ProgramError::NoRows);
    }
    Ok(path.name.clone())
}

/// A station run made ready on the thread that owns the station
/// ([`prepare_station_run`]): everything it needs owned, so it runs on
/// another thread ([`StationRun::run`]).
#[derive(Debug, Clone)]
pub struct StationRun {
    model: kine::model::RobotModel,
    source: String,
    robotware: String,
    options: ExecOptions,
}

impl StationRun {
    /// The text it runs ([`station_source`]).
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The options it runs with ([`station_options`]).
    #[must_use]
    pub fn options(&self) -> &ExecOptions {
        &self.options
    }

    /// Build the text and run it.
    ///
    /// # Errors
    /// [`SimError::Build`] when the text does not build; a run that starts
    /// and then fails returns `Ok` with the failure inside the report.
    pub fn run(self) -> Result<Simulation, SimError> {
        run_with_options(&self.model, self.source, &self.robotware, self.options)
    }
}

/// Make a run of the station of `state` ready: its robot, the text it runs
/// ([`station_source`]), the entry ([`station_entry`]) and the options
/// ([`station_options`]), with `controls` to watch and stop it.
///
/// # Errors
/// [`SimError::Program`]: no robot, no code to run, no such path, or text
/// that cannot be generated.
pub fn prepare_station_run(
    state: &crate::state::AppState,
    cfg: &RunConfig,
    controls: &RunControls,
) -> Result<StationRun, SimError> {
    let (model, source, options) = station_run_parts(state, cfg, controls)?;
    Ok(StationRun {
        model: model.clone(),
        source,
        robotware: state.program.robotware.clone(),
        options,
    })
}

/// What a station run needs, its robot borrowed: shared by
/// [`prepare_station_run`] and [`run_station`].
fn station_run_parts<'a>(
    state: &'a crate::state::AppState,
    cfg: &RunConfig,
    controls: &RunControls,
) -> Result<(&'a kine::model::RobotModel, String, ExecOptions), SimError> {
    let robot = state
        .robot
        .as_ref()
        .ok_or(SimError::Program(ProgramError::NoRobot))?;
    let entry = station_entry(state, &cfg.entry).map_err(SimError::Program)?;
    let source = station_source(state).map_err(SimError::Program)?;
    let cfg = RunConfig {
        entry,
        speed_pct: cfg.speed_pct,
        sample_dt: cfg.sample_dt,
    };
    Ok((&robot.model, source, station_options(state, &cfg, controls)))
}

/// Run the station of `state`: the one way a station's program is run
/// (docs/decisions.md, package M4-d1a). `simulate` and the automation
/// hook, the window's Simulate and its run of one path all end here, and
/// the controller that hosts the program is built from the same text and
/// options, so a run gives the same execution log whichever way it is
/// started.
///
/// # Errors
/// As [`prepare_station_run`] and [`StationRun::run`].
pub fn run_station(
    state: &crate::state::AppState,
    cfg: &RunConfig,
    controls: &RunControls,
) -> Result<Simulation, SimError> {
    let (model, source, options) = station_run_parts(state, cfg, controls)?;
    run_with_options(model, source, &state.program.robotware, options)
}

/// Build RAPID text and run it with `opts` as they are (from
/// [`run_options`]): what every station run ends in.
///
/// # Errors
/// As [`simulate_source`].
pub fn run_with_options(
    model: &kine::model::RobotModel,
    source: String,
    robotware: &str,
    opts: ExecOptions,
) -> Result<Simulation, SimError> {
    let built = build_source(source, robotware).map_err(SimError::Program)?;
    let Some(module) = built.module.clone() else {
        return Err(SimError::Build(Box::new(built)));
    };
    let report = exec::execute(&module, model, &opts);
    // A station run: no warm start.
    let run = crate::imported::RunSettings {
        entry: opts.entry.clone(),
        start_joints: opts.start_joints,
        speed_override: opts.speed_override,
        warm_start: false,
    };
    Ok(Simulation::new(built.source, built.diagnostics, report).with_run(run))
}

/// Build and run the program on the virtual controller, starting from the
/// robot's current joints.
///
/// # Errors
/// [`SimError`] when generation or the build fails; a run that starts and
/// then fails returns `Ok` with the failure inside the report.
pub fn simulate(
    station: &Station,
    robot: &RobotInstance,
    program: &Program,
) -> Result<Simulation, SimError> {
    simulate_with(station, robot, program, &RunControls::default())
}

/// [`simulate`] with `controls` (the station's simulated I/O, from
/// [`crate::io::IoModel::setup_for_run`]).
///
/// # Errors
/// As [`simulate`].
pub fn simulate_with(
    station: &Station,
    robot: &RobotInstance,
    program: &Program,
    controls: &RunControls,
) -> Result<Simulation, SimError> {
    let source = generate_source(station, Some(robot), program).map_err(SimError::Program)?;
    simulate_source_with(station, robot, source, &program.robotware, "main", controls)
}

/// Build the program and run one path on its own, from the robot's
/// current joints.
///
/// # Errors
/// [`SimError`] when the path does not exist, or generation or the build
/// fails.
pub fn simulate_path(
    station: &Station,
    robot: &RobotInstance,
    program: &Program,
    path: &str,
) -> Result<Simulation, SimError> {
    simulate_path_with(station, robot, program, path, &RunControls::default())
}

/// [`simulate_path`] with `controls` (the station's simulated I/O, from
/// [`crate::io::IoModel::setup_for_run`], as the window's run of one path
/// gives it).
///
/// # Errors
/// As [`simulate_path`].
pub fn simulate_path_with(
    station: &Station,
    robot: &RobotInstance,
    program: &Program,
    path: &str,
    controls: &RunControls,
) -> Result<Simulation, SimError> {
    let Some(i) = program.path_index(path) else {
        return Err(SimError::Program(ProgramError::UnknownPath(
            path.to_owned(),
        )));
    };
    if program.paths[i].rows.is_empty() && program.paths[i].calls.is_empty() {
        return Err(SimError::Program(ProgramError::NoRows));
    }
    let source = generate_source(station, Some(robot), program).map_err(SimError::Program)?;
    let entry = program.paths[i].name.clone();
    simulate_source_with(station, robot, source, &program.robotware, &entry, controls)
}

/// The joint vector at virtual time `t`, interpolated between trajectory
/// samples and clamped to the ends; `None` for an empty trajectory. The
/// virtual controller's own function: what playback shows of a finished
/// run at a time is, to the bit, what a controller that still computes
/// the run shows at that time.
pub use virtual_controller::exec::joints_at;

/// The confdata for a target, by seeded IK; `[0, 0, 0, 0]` when it cannot
/// be computed (no robot, unreachable) — simulation then reports the real
/// failure.
fn conf_for(
    station: &Station,
    robot: Option<&RobotInstance>,
    target: TargetId,
    seed: &mut [f64; 6],
) -> [i32; 4] {
    let fallback = [0, 0, 0, 0];
    let Some(robot) = robot else {
        return fallback;
    };
    let Some(world) = station.target_world_pose(target) else {
        return fallback;
    };
    let flange_world = robot.flange_for_target(world);
    let base = station.world_pose(robot.base).unwrap_or(Pose::IDENTITY);
    let flange = base.inverse().compose(flange_world);
    match ik::nearest_to_seed(&robot.model, &flange, seed) {
        Ok(Some(sol)) => {
            *seed = sol.joints;
            [sol.conf.cf1, sol.conf.cf4, sol.conf.cf6, sol.conf.cfx]
        }
        _ => fallback,
    }
}

/// Kernel §2.3: a letter, then letters/digits/underscore, at most 32
/// characters. (Reserved-word and duplicate-name collisions are left to
/// the parser/checker, which report them with spans.)
pub(crate) fn check_ident(name: &str) -> Result<(), ProgramError> {
    let mut chars = name.chars();
    let first_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    let rest_ok = name
        .chars()
        .skip(1)
        .all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !first_ok || !rest_ok || name.chars().count() > 32 {
        return Err(ProgramError::BadIdentifier(name.to_owned()));
    }
    Ok(())
}

/// A RAPID numeric literal: fixed notation, up to six decimals, trimmed.
pub(crate) fn fmt_num(v: f64) -> String {
    let mut s = format!("{v:.6}");
    while s.contains('.') && s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" { "0".to_owned() } else { s }
}

pub(crate) fn fmt_pos(p: DVec3) -> String {
    format!("[{}, {}, {}]", fmt_num(p.x), fmt_num(p.y), fmt_num(p.z))
}

/// Scalar-first orient literal (§3.50).
pub(crate) fn fmt_orient(q: DQuat) -> String {
    let q = q.normalize();
    format!(
        "[{}, {}, {}, {}]",
        fmt_num(q.w),
        fmt_num(q.x),
        fmt_num(q.y),
        fmt_num(q.z)
    )
}

fn fmt_pose(p: Pose) -> String {
    format!("[{}, {}]", fmt_pos(p.translation), fmt_orient(p.rotation))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::state::AppState;
    use kine::fk;
    use virtual_controller::exec::TrajSample;

    fn demo() -> AppState {
        AppState::demo()
    }

    #[test]
    fn identifiers_follow_kernel_2_3() {
        assert!(check_ident("Target_10").is_ok());
        assert!(check_ident("a").is_ok());
        assert!(check_ident("_x").is_err());
        assert!(check_ident("10a").is_err());
        assert!(check_ident("has space").is_err());
        assert!(check_ident("").is_err());
        assert!(check_ident(&"x".repeat(32)).is_ok());
        assert!(check_ident(&"x".repeat(33)).is_err());
    }

    #[test]
    fn numeric_literals_are_trimmed() {
        assert_eq!(fmt_num(1450.0), "1450");
        assert_eq!(fmt_num(-100.0), "-100");
        assert_eq!(fmt_num(0.5), "0.5");
        assert_eq!(fmt_num(-1e-9), "0");
        assert_eq!(fmt_num(0.123_456_71), "0.123457");
    }

    #[test]
    fn generated_source_matches_the_station() {
        let state = demo();
        let src = generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap();
        assert!(src.starts_with("MODULE MainModule\n"), "{src}");
        assert!(
            src.contains(
                "TASK PERS wobjdata wobj_plate := [FALSE, TRUE, \"\", \
                 [[1450, -100, 730], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];"
            ),
            "{src}"
        );
        // Flange-onto-target convention: identity target orientation flips
        // to the [0, 1, 0, 0] quaternion (180° about X).
        assert!(
            src.contains("CONST robtarget Target_10 := [[50, 50, 0], [0, 1, 0, 0],"),
            "{src}"
        );
        assert!(
            src.contains("CONST robtarget Target_20 := [[250, 150, 0], [0, 1, 0, 0],"),
            "{src}"
        );
        assert!(
            src.contains("CONST robtarget Target_30 := [[200, 100, 0], [0, 1, 0, 0],"),
            "{src}"
        );
        assert!(
            src.contains("CONST robtarget Target_40 := [[150, 150, 0], [0, 1, 0, 0],"),
            "{src}"
        );
        assert!(
            src.contains("MoveJ Target_10, v1000, z50, tool0 \\WObj:=wobj_plate;"),
            "{src}"
        );
        assert!(
            src.contains("MoveL Target_20, v500, z10, tool0 \\WObj:=wobj_plate;"),
            "{src}"
        );
        assert!(
            src.contains("MoveC Target_30, Target_40, v500, fine, tool0 \\WObj:=wobj_plate;"),
            "{src}"
        );
        // The circle point is declared before its destination.
        let d30 = src.find("Target_30 :=").unwrap();
        let d40 = src.find("Target_40 :=").unwrap();
        assert!(d30 < d40, "{src}");
        assert!(src.trim_end().ends_with("ENDMODULE"), "{src}");
    }

    #[test]
    fn generated_source_builds_clean_for_rw_6_10_01() {
        let state = demo();
        let built = build(&state.station, state.robot.as_ref(), &state.program).unwrap();
        assert!(
            built.diagnostics.is_empty(),
            "diagnostics on generated source: {:#?}\n{}",
            built.diagnostics,
            built.source
        );
        assert!(built.module.is_some());
        assert!(built.is_clean());
    }

    #[test]
    fn empty_programs_and_dead_targets_are_errors() {
        let state = demo();
        let empty = Program::default();
        assert_eq!(
            generate_source(&state.station, None, &empty),
            Err(ProgramError::NoRows)
        );
        let dead = Program {
            paths: vec![ProgramPath {
                name: "Path_10".to_owned(),
                rows: vec![ProgramRow {
                    target: TargetId(u64::MAX),
                    kind: MoveKind::Joint,
                    speed: "v1000".to_owned(),
                    zone: "fine".to_owned(),
                }],
                calls: Vec::new(),
                instructions: Vec::new(),
                in_main: true,
                process: None,
            }],
            ..Program::default()
        };
        assert_eq!(
            generate_source(&state.station, None, &dead),
            Err(ProgramError::UnknownTarget)
        );
    }

    #[test]
    fn movec_rows_demand_a_shared_work_object() {
        let mut state = demo();
        // A circle point outside the destination's work object cannot be
        // written with one \WObj argument (§1.145) and is refused by name.
        let free = state.station.add_target(
            "Free_Via",
            Pose::from_translation(DVec3::new(1500.0, 0.0, 800.0)),
            None,
        );
        let to = state.target_by_name("Target_40").unwrap();
        let program = Program {
            paths: vec![ProgramPath {
                name: "Path_10".to_owned(),
                rows: vec![ProgramRow {
                    target: to,
                    kind: MoveKind::Circular { via: free },
                    speed: "v500".to_owned(),
                    zone: "fine".to_owned(),
                }],
                calls: Vec::new(),
                instructions: Vec::new(),
                in_main: true,
                process: None,
            }],
            ..Program::default()
        };
        let err = generate_source(&state.station, None, &program).unwrap_err();
        assert!(matches!(err, ProgramError::CircleFrameMismatch { .. }));
        let msg = err.to_string();
        assert!(msg.contains("Free_Via"), "{msg}");
        assert!(msg.contains("Target_40"), "{msg}");
    }

    #[test]
    fn hand_written_rapid_builds_and_simulates_like_the_rows() {
        let state = demo();
        let robot = state.robot.as_ref().unwrap();
        let source = generate_source(&state.station, Some(robot), &state.program).unwrap();
        // The text path is the same pipeline as the row path.
        let text_sim = simulate_source(&state.station, robot, source.clone(), "6.10.01").unwrap();
        assert!(
            text_sim.report.error.is_none(),
            "{:?}",
            text_sim.report.error
        );
        let row_sim = simulate(&state.station, robot, &state.program).unwrap();
        assert_eq!(text_sim.report.log, row_sim.report.log);
        assert_eq!(text_sim.report.final_joints, row_sim.report.final_joints);
        // Broken text comes back as diagnostics, not a panic or an Err.
        let broken = source.replace("ENDMODULE", "");
        let built = build_source(broken, "6.10.01").unwrap();
        assert!(!built.is_clean());
        assert!(
            built
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error)
        );
        // An unknown RobotWare string is the one hard error.
        assert!(matches!(
            build_source(source, "potato"),
            Err(ProgramError::BadRobotWare(_))
        ));
    }

    #[test]
    fn simulation_runs_the_demo_program_to_the_last_target() {
        let state = demo();
        let robot = state.robot.as_ref().unwrap();
        let sim = simulate(&state.station, robot, &state.program).unwrap();
        assert!(
            sim.report.error.is_none(),
            "run failed: {:?}\nlog: {:#?}\nsource:\n{}",
            sim.report.error,
            sim.report.log,
            sim.source
        );
        assert!(sim.report.cycle_time_s > 0.0);
        assert!(sim.report.trajectory.len() > 2);
        // The robot ends on the last row's target (flange convention).
        let last = state.target_by_name("Target_40").unwrap();
        let world = state.station.target_world_pose(last).unwrap();
        let want = robot.flange_for_target(world);
        let got = fk::flange_pose(&robot.model, &sim.report.final_joints);
        assert!(
            (got.translation - want.translation).length() < 0.1,
            "flange at {:?}, wanted {:?}",
            got.translation,
            want.translation
        );
        assert!(got.rotation.angle_between(want.rotation) < 1e-3);
        // The log narrates all three moves by name, and the z10 linear move
        // into the arc is blended, not stopped.
        assert!(sim.report.log.iter().any(|l| l.contains("MoveJ Target_10")));
        assert!(
            sim.report
                .log
                .iter()
                .any(|l| l.contains("MoveL Target_20") && l.contains("fly-by"))
        );
        assert!(sim.report.log.iter().any(|l| l.contains("MoveC Target_40")));
        // The TCP trace is there for the viewport to draw.
        assert!(sim.report.tcp_trace.len() > 2);
    }

    #[test]
    fn trajectory_interpolation_clamps_and_lerps() {
        let traj = [
            TrajSample {
                t: 0.0,
                joints: [0.0; 6],
            },
            TrajSample {
                t: 1.0,
                joints: [1.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            },
        ];
        assert_eq!(joints_at(&traj, -1.0).unwrap()[0], 0.0);
        assert_eq!(joints_at(&traj, 2.0).unwrap()[0], 1.0);
        let mid = joints_at(&traj, 0.25).unwrap();
        assert!((mid[0] - 0.25).abs() < 1e-12);
        assert!(joints_at(&[], 0.0).is_none());
    }

    #[test]
    fn each_run_keeps_its_own_closest_approaches() {
        // Two runs alike in cycle time and in their counts of samples,
        // marks and closest approaches, but not in their joints: a target
        // turned about its tool axis between them.
        let run = |a5: f64| {
            let span = program_ir::ir::Span::new(20, 24);
            let report = RunReport {
                cycle_time_s: 2.5,
                marks: vec![exec::ExecMark {
                    t_start: 1.0,
                    t_end: 2.5,
                    span,
                    speed_override: None,
                }],
                closest: vec![exec::MoveClosest {
                    span,
                    label: "MoveL",
                    target: "p1".to_owned(),
                    wrist: (a5, 2.0),
                    shoulder: (900.0, 2.0),
                    elbow: (0.7, 2.0),
                }],
                trajectory: vec![
                    TrajSample {
                        t: 1.5,
                        joints: [0.0, 0.0, 0.0, 0.0, 0.8, 0.0],
                    },
                    TrajSample {
                        t: 2.0,
                        joints: [0.0, 0.0, 0.0, 0.0, a5, 0.0],
                    },
                ],
                ..RunReport::default()
            };
            Simulation::new(String::new(), Vec::new(), report)
        };
        let robot = kine::model::RobotModel::irb4600_40_255();
        let near = run(0.05);
        let far = run(0.6);
        assert_eq!(near.path_stats(&robot).wrist, Some((0.05, 2.0)));
        // The second run's numbers are its own, not the first run's.
        assert_eq!(far.path_stats(&robot).wrist, Some((0.6, 2.0)));
        assert_ne!(near.path_stats(&robot), far.path_stats(&robot));
        // A parked copy of a run is the same run: same numbers.
        assert_eq!(near.clone().path_stats(&robot), near.path_stats(&robot));
    }

    #[test]
    fn each_path_is_a_procedure_called_from_main_in_order() {
        let mut state = demo();
        let t10 = state.target_by_name("Target_10").unwrap();
        let t20 = state.target_by_name("Target_20").unwrap();
        let mut second = ProgramPath::new("Edge_10");
        second.rows.push(ProgramRow {
            target: t20,
            kind: MoveKind::Joint,
            speed: "v200".to_owned(),
            zone: "fine".to_owned(),
        });
        second.rows.push(ProgramRow {
            target: t10,
            kind: MoveKind::Linear,
            speed: "v50".to_owned(),
            zone: "z1".to_owned(),
        });
        state.program.paths.push(second);
        // An empty path is a procedure too, left out of main.
        let mut idle = ProgramPath::new("Spare_10");
        idle.in_main = false;
        state.program.paths.push(idle);
        let built = build(&state.station, state.robot.as_ref(), &state.program).unwrap();
        assert!(
            built.is_clean(),
            "{:#?}\n{}",
            built.diagnostics,
            built.source
        );
        let src = &built.source;
        let main = src.find("PROC main()").unwrap();
        let call_a = src.find("        Path_10;").unwrap();
        let call_b = src.find("        Edge_10;").unwrap();
        assert!(main < call_a && call_a < call_b, "{src}");
        assert!(!src.contains("Spare_10;"), "{src}");
        assert!(src.contains("PROC Spare_10()"), "{src}");
        assert!(src.contains("MoveL Target_10, v50, z1, tool0"), "{src}");
        // main runs both paths; one path runs alone.
        let robot = state.robot.as_ref().unwrap();
        let all = simulate(&state.station, robot, &state.program).unwrap();
        assert!(all.report.error.is_none(), "{:?}", all.report.error);
        let one = simulate_path(&state.station, robot, &state.program, "Edge_10").unwrap();
        assert!(one.report.error.is_none(), "{:?}", one.report.error);
        // Alone, the path runs only its own two moves (from the home pose,
        // so not necessarily faster).
        let moves = |log: &[String]| log.iter().filter(|l| l.starts_with("Move")).count();
        assert_eq!(moves(&all.report.log), 5, "{:?}", all.report.log);
        assert_eq!(moves(&one.report.log), 2, "{:?}", one.report.log);
        assert!(
            one.report.log[0].ends_with("Edge_10"),
            "{:?}",
            one.report.log
        );
        assert!(matches!(
            simulate_path(&state.station, robot, &state.program, "Nope"),
            Err(SimError::Program(ProgramError::UnknownPath(_)))
        ));
        assert!(matches!(
            simulate_path(&state.station, robot, &state.program, "Spare_10"),
            Err(SimError::Program(ProgramError::NoRows))
        ));
    }

    #[test]
    fn path_names_are_rapid_names_and_unique() {
        let state = demo();
        let p = &state.program;
        assert!(p.path_name_problem("Cut_1", None).is_none());
        assert!(matches!(
            p.path_name_problem("path_10", None),
            Some(ProgramError::DuplicatePath(_))
        ));
        // Renaming a path to its own name is fine.
        assert!(p.path_name_problem("Path_10", Some(0)).is_none());
        assert!(p.path_name_problem("main", None).is_some());
        assert!(p.path_name_problem("2fast", None).is_some());
        assert_eq!(p.unique_path_name("Path", &|_| false), "Path_20");
        assert_eq!(p.unique_path_name("Path", &|n| n == "Path_20"), "Path_30");
    }

    #[test]
    fn reversing_a_path_runs_the_same_moves_backwards() {
        let state = demo();
        let ids = |n: &str| state.target_by_name(n).unwrap();
        let mut path = state.program.paths[0].clone();
        // J T10 · L T20 · C via T30 to T40
        path.reverse();
        let targets: Vec<TargetId> = path.rows.iter().map(|r| r.target).collect();
        assert_eq!(
            targets,
            vec![ids("Target_40"), ids("Target_20"), ids("Target_10")]
        );
        assert_eq!(path.rows[0].kind, MoveKind::Joint);
        // The arc runs T40 → T20 through the same circle point.
        assert_eq!(
            path.rows[1].kind,
            MoveKind::Circular {
                via: ids("Target_30")
            }
        );
        assert_eq!(path.rows[2].kind, MoveKind::Linear);
        // Each target is passed as before: its zone came along.
        for row in &path.rows {
            let was = state.program.paths[0]
                .rows
                .iter()
                .find(|r| r.target == row.target)
                .unwrap();
            assert_eq!(row.zone, was.zone);
        }
        // Twice is the original.
        path.reverse();
        assert_eq!(path, state.program.paths[0]);
    }

    /// The demo program with a second path that calls the first after its
    /// first move.
    fn with_call() -> AppState {
        let mut state = demo();
        let t20 = state.target_by_name("Target_20").unwrap();
        let mut second = ProgramPath::new("Weave");
        second.in_main = false;
        second.set_steps(vec![
            PathStep::Move(ProgramRow {
                target: t20,
                kind: MoveKind::Joint,
                speed: "v1000".to_owned(),
                zone: "z50".to_owned(),
            }),
            PathStep::Call("path_10".to_owned()),
        ]);
        state.program.paths.push(second);
        state
    }

    #[test]
    fn a_path_calls_another_where_the_call_stands() {
        let state = with_call();
        let src = generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap();
        // The call is written with the callee's own spelling, after the
        // move it follows.
        let weave = src.find("PROC Weave()").unwrap();
        let body = &src[weave..];
        let movej = body.find("MoveJ Target_20").unwrap();
        let call = body.find("        Path_10;\n").unwrap();
        assert!(movej < call, "{src}");
        // main still calls only the paths marked for it.
        let main = &src[src.find("PROC main()").unwrap()..weave];
        assert!(
            main.contains("Path_10;") && !main.contains("Weave;"),
            "{src}"
        );
        // It builds, and running Weave runs Path_10's moves after its own:
        // longer, and it ends where Path_10 ends.
        let robot = state.robot.as_ref().unwrap();
        let alone = simulate_path(&state.station, robot, &state.program, "Path_10").unwrap();
        let weave = simulate_path(&state.station, robot, &state.program, "Weave").unwrap();
        assert!(weave.report.error.is_none(), "{:?}", weave.report.error);
        assert!(weave.report.cycle_time_s > alone.report.cycle_time_s);
        let end = |s: &Simulation| s.report.trajectory.last().unwrap().joints;
        for (a, b) in end(&weave).iter().zip(end(&alone)) {
            assert!(
                (a - b).abs() < 1e-6,
                "{:?} vs {:?}",
                end(&weave),
                end(&alone)
            );
        }
    }

    #[test]
    fn calls_that_loop_are_refused_with_the_loop() {
        let mut state = with_call();
        // Path_10 calling Weave would come back to itself.
        let problem = state.program.call_problem(0, 1).unwrap();
        assert!(matches!(problem, ProgramError::RecursiveCall(_)));
        assert!(
            problem.to_string().contains("Path_10 > Weave > Path_10"),
            "{problem}"
        );
        assert!(state.program.call_problem(1, 1).is_some());
        assert!(state.program.call_problem(1, 0).is_none());
        // Written anyway, the program refuses to generate.
        state.program.paths[0].calls.push(PathCall {
            at: 0,
            path: "Weave".to_owned(),
        });
        let err = generate_source(&state.station, None, &state.program).unwrap_err();
        assert!(matches!(err, ProgramError::RecursiveCall(_)), "{err}");
        // A call of a path that is gone is named.
        state.program.paths[0].calls[0].path = "Gone".to_owned();
        assert_eq!(
            generate_source(&state.station, None, &state.program),
            Err(ProgramError::UnknownPath("Gone".to_owned()))
        );
    }

    #[test]
    fn steps_keep_calls_between_moves_through_edits_and_reversal() {
        let state = demo();
        let mut path = state.program.paths[0].clone();
        let rows = path.rows.clone();
        // [R0, call A, R1, R2, call B]
        path.set_steps(vec![
            PathStep::Move(rows[0].clone()),
            PathStep::Call("A".to_owned()),
            PathStep::Move(rows[1].clone()),
            PathStep::Move(rows[2].clone()),
            PathStep::Call("B".to_owned()),
        ]);
        assert_eq!(path.calls[0].at, 1);
        assert_eq!(path.calls[1].at, 3);
        assert_eq!(path.position_of_move(1), Some(2));
        assert_eq!(path.calls_of("a"), 1);
        // Removing the first move keeps A before the old second move.
        let mut cut = path.clone();
        cut.remove_row(0);
        assert_eq!(
            cut.steps(),
            vec![
                PathStep::Call("A".to_owned()),
                PathStep::Move(rows[1].clone()),
                PathStep::Move(rows[2].clone()),
                PathStep::Call("B".to_owned()),
            ]
        );
        // Reversed, each call runs at the same target: A was made at
        // Target_10 (now reached last), B at Target_40 (now reached first).
        let mut back = path.clone();
        back.reverse();
        let order: Vec<String> = back
            .steps()
            .iter()
            .map(|s| match s {
                PathStep::Move(r) => state
                    .station
                    .targets()
                    .iter()
                    .find(|t| t.id == r.target)
                    .unwrap()
                    .name
                    .clone(),
                PathStep::Call(c) | PathStep::Instr(c) => c.clone(),
            })
            .collect();
        assert_eq!(order, ["Target_40", "B", "Target_20", "Target_10", "A"]);
        back.reverse();
        assert_eq!(back.steps(), path.steps());
    }

    #[test]
    fn clipboard_text_is_rapid() {
        let state = demo();
        let robot = state.robot.as_ref();
        let text = path_text(&state.station, robot, &state.program, 0).unwrap();
        assert!(text.starts_with("PROC Path_10()\n"), "{text}");
        assert!(
            text.contains("\n    MoveJ Target_10, v1000, z50, tool0"),
            "{text}"
        );
        assert!(text.trim_end().ends_with("ENDPROC"), "{text}");
        let rows = rows_text(&state.station, robot, &state.program.paths[0].rows[..1]).unwrap();
        assert_eq!(
            rows,
            "MoveJ Target_10, v1000, z50, tool0 \\WObj:=wobj_plate;\n"
        );
        let t = state.target_by_name("Target_10").unwrap();
        let decl = robtarget_text(&state.station, robot, t).unwrap();
        assert!(
            decl.starts_with("CONST robtarget Target_10 := [[50, 50, 0], [0, 1, 0, 0],"),
            "{decl}"
        );
    }

    /// The demo station with its code written from the paths, then given
    /// a line the paths cannot hold (a signal set at the start of main).
    fn demo_with_code() -> AppState {
        let mut state = demo();
        state.sync_to_rapid().unwrap();
        let code = state.rapid.as_mut().unwrap();
        code.text = code
            .text
            .replacen("PROC main()\n", "PROC main()\n        Set doCode;\n", 1);
        assert!(code.text.contains("Set doCode;"), "{}", code.text);
        state
    }

    /// Whether a run set `doCode` to 1 from the program.
    fn set_do_code(sim: &Simulation) -> bool {
        sim.report.io_trace.iter().any(|e| {
            e.name == "doCode"
                && e.value == 1.0
                && e.source == virtual_controller::io::IoSource::Program
        })
    }

    #[test]
    fn code_station_runs_its_code_not_its_paths() {
        let mut state = demo_with_code();
        // Running its paths (the default), the code's line is not run.
        assert_eq!(state.program.runs, RunsFrom::Paths);
        let paths = run_station(&state, &RunConfig::default(), &RunControls::default()).unwrap();
        assert!(paths.report.error.is_none(), "{:?}", paths.report.error);
        assert!(!set_do_code(&paths), "{:?}", paths.report.io_trace);
        assert!(!paths.source.contains("doCode"));
        // Running its code: the signal the paths cannot hold is set, and
        // the run's text is the code as written.
        state.program.runs = RunsFrom::Code;
        let code = run_station(&state, &RunConfig::default(), &RunControls::default()).unwrap();
        assert!(code.report.error.is_none(), "{:?}", code.report.error);
        assert!(set_do_code(&code), "{:?}", code.report.io_trace);
        assert_eq!(code.source, state.rapid.as_ref().unwrap().text);
        assert_eq!(station_source(&state).unwrap(), code.source);
        // The same moves either way: the code was written from the paths.
        assert_eq!(code.report.final_joints, paths.report.final_joints);
        // `program.check` builds what runs.
        let built = build_station(&state).unwrap();
        assert!(built.is_clean(), "{:?}", built.diagnostics);
        assert!(built.source.contains("Set doCode;"));
        // A routine of the code runs by its name, as the paths' do.
        let one = run_station(
            &state,
            &RunConfig::new("Path_10", 100),
            &RunControls::default(),
        )
        .unwrap();
        assert!(one.report.error.is_none(), "{:?}", one.report.error);
        assert!(!set_do_code(&one), "only main sets it");
        // A name the code has not: the run says so.
        let none = run_station(
            &state,
            &RunConfig::new("Nowhere", 100),
            &RunControls::default(),
        )
        .unwrap();
        let err = none.report.error.expect("no such routine");
        assert!(err.message.contains("Nowhere"), "{}", err.message);
    }

    #[test]
    fn code_station_without_code_is_an_error() {
        let mut state = demo();
        state.program.runs = RunsFrom::Code;
        assert!(state.rapid.is_none());
        assert_eq!(station_source(&state), Err(ProgramError::NoCode));
        assert_eq!(build_station(&state).unwrap_err(), ProgramError::NoCode);
        let Err(SimError::Program(ProgramError::NoCode)) =
            run_station(&state, &RunConfig::default(), &RunControls::default())
        else {
            panic!("a station that runs code it has not must not run");
        };
        // The sentence says what to do.
        let said = ProgramError::NoCode.to_string();
        assert!(said.contains("rapid.write"), "{said}");
        assert!(said.contains("program.runs from=paths"), "{said}");
        // The controller cannot be loaded with it either.
        let Err(host) = crate::vcbuild::station_program(&state, "main", &RunControls::default())
        else {
            panic!("the host must refuse a station without code");
        };
        assert!(host.contains("no code yet"), "{host}");
        // Its paths still run once it runs them again.
        state.program.runs = RunsFrom::Paths;
        assert!(run_station(&state, &RunConfig::default(), &RunControls::default()).is_ok());
    }

    #[test]
    fn simulate_with_and_the_host_builder_use_the_same_source() {
        use automation_api::{AutomationHook, SimulationRequest};
        for runs in [RunsFrom::Code, RunsFrom::Paths] {
            let mut state = demo_with_code();
            state.program.runs = runs;
            let source = station_source(&state).unwrap();
            // The controller the `controller.*` commands host.
            let hosted =
                crate::vcbuild::station_program(&state, "main", &RunControls::default()).unwrap();
            assert_eq!(hosted.source, source, "{runs:?}");
            // `simulate` through the automation hook.
            let mut app = crate::hook::AppAutomation::new(state.scratch());
            app.simulate(&SimulationRequest {
                entry: "main".to_owned(),
                timeout_s: 60.0,
            })
            .unwrap();
            let sim = app.last_sim.as_ref().unwrap();
            assert_eq!(sim.source, source, "{runs:?}");
            assert_eq!(set_do_code(sim), runs == RunsFrom::Code);
            // The same options: the run's own and the host's.
            let prepared =
                prepare_station_run(&state, &RunConfig::default(), &RunControls::default())
                    .unwrap();
            assert_eq!(prepared.source(), source);
            let (run, host) = (prepared.options(), &hosted.built.options);
            assert_eq!(run.entry, host.entry);
            assert_eq!(run.start_joints, host.start_joints);
            assert_eq!(run.base_pose, host.base_pose);
            assert_eq!(run.io, host.io);
            assert_eq!(run.sample_dt.to_bits(), host.sample_dt.to_bits());
            assert_eq!(run.speed_override.to_bits(), host.speed_override.to_bits());
            assert_eq!(run.max_exec_records, host.max_exec_records);
        }
    }

    #[test]
    fn run_station_runs_one_path_as_simulate_path_did() {
        let state = demo();
        let robot = state.robot.as_ref().unwrap();
        let before = simulate_path(&state.station, robot, &state.program, "Path_10").unwrap();
        let now = run_station(
            &state,
            &RunConfig::new("path_10", 100),
            &RunControls::default(),
        )
        .unwrap();
        assert_eq!(now.source, before.source);
        assert_eq!(now.report.log, before.report.log);
        assert_eq!(now.report.final_joints, before.report.final_joints);
        assert_eq!(
            now.run().map(|r| r.entry.as_str()),
            Some("Path_10"),
            "the path's name as the program spells it"
        );
        // An unknown path is refused before anything runs.
        assert!(matches!(
            run_station(
                &state,
                &RunConfig::new("Nowhere", 100),
                &RunControls::default()
            ),
            Err(SimError::Program(ProgramError::UnknownPath(_)))
        ));
        // A path with no moves and no calls is no entry: refused before
        // anything runs, and the hosted controller refuses it with the
        // same reason (not as a path it cannot find).
        let mut state = state;
        state.program.paths.push(ProgramPath::new("Spare_10"));
        assert!(matches!(
            run_station(
                &state,
                &RunConfig::new("Spare_10", 100),
                &RunControls::default()
            ),
            Err(SimError::Program(ProgramError::NoRows))
        ));
        let Err(host) =
            crate::vcbuild::station_program(&state, "spare_10", &RunControls::default())
        else {
            panic!("the host must refuse a path with no moves as its entry");
        };
        assert!(host.contains("cannot run 'spare_10'"), "{host}");
        assert!(host.contains("no moves"), "{host}");
        let Err(host) = crate::vcbuild::station_program(&state, "Nowhere", &RunControls::default())
        else {
            panic!("the host must refuse a path that is not there");
        };
        assert!(host.contains("no path named 'Nowhere'"), "{host}");
        // The configuration's sampling reaches the run.
        let coarse = RunConfig {
            sample_dt: 0.1,
            ..RunConfig::default()
        };
        let prepared = prepare_station_run(&state, &coarse, &RunControls::default()).unwrap();
        assert_eq!(prepared.options().sample_dt.to_bits(), 0.1_f64.to_bits());
        assert_eq!(RunConfig::default().sample_dt.to_bits(), 0.02_f64.to_bits());
    }
}
