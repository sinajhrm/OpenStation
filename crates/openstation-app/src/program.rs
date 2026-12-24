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
//!
//! **A whole module.** A program can also hold what rows cannot express,
//! so that a module taken from code is written back the same (the same
//! syntax tree once positions are left out; docs/decisions.md, package
//! M5-a2a): statements carried as written (instruction rows), routine
//! data and the ERROR, BACKWARD and UNDO sections of a path, trap
//! routines, a `main` with statements of its own ([`MainDef`]), and the
//! module's layout with the declarations as the code wrote them
//! ([`ModuleDoc`]). A program that uses none of it is written exactly as
//! before.

use crate::robot::RobotInstance;
use glam::{DQuat, DVec3};
use kine::ik;
use program_ir::ir::ModuleIr;
use rapid_core::diag::{Diagnostic, Severity};
use rapid_core::lexer::{self, Kw, TokenKind};
use rapid_core::target::Target;
use rapid_core::{check, lower, parser};
use station_model::scene::{ObjectId, Pose, Station, TargetId};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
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
    /// The tool the move names; `None`: the program's tool (the robot's
    /// tool, else `tool0`).
    pub tool: Option<String>,
    /// The move's optional arguments other than `\WObj`, as the code
    /// writes them, in written order.
    pub extras: Vec<MoveExtra>,
    /// The move writes `\WObj:=wobj0` although its target is in no work
    /// object (a target in a work object always names it).
    pub wobj0: bool,
    /// A comment at the end of the move's line, with its `!`.
    pub comment: Option<String>,
}

/// One optional argument of a move other than `\WObj`, where the code
/// wrote it. The required arguments of `MoveJ` and `MoveL` are ToPoint,
/// Speed, Zone and Tool, those of `MoveC` CirPoint, ToPoint, Speed, Zone
/// and Tool (3HAC050917-001 rev AC, Syntax blocks on pp. 442, 466 and
/// 412); an optional argument stands before the first of them (`\Conc`),
/// after one of them (`\ID`, `\V`, `\T`, `\Z`, `\Inpos`) or after the tool
/// (`\TLoad`, `\Corr`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveExtra {
    /// How many required arguments stand before it (0: before the first).
    pub after: u8,
    /// Written after the tool: whether it stands after `\WObj` (else
    /// before it).
    pub after_wobj: bool,
    /// The argument as written: `\V:=1200`, `\Conc`, `\TLoad:=part_load`.
    pub text: String,
}

impl ProgramRow {
    /// A move to `target` with nothing but its required arguments: the
    /// program's tool, the target's work object.
    #[must_use]
    pub fn new(target: TargetId, kind: MoveKind, speed: &str, zone: &str) -> Self {
        Self {
            target,
            kind,
            speed: speed.to_owned(),
            zone: zone.to_owned(),
            tool: None,
            extras: Vec::new(),
            wobj0: false,
            comment: None,
        }
    }

    /// Whether the row holds only what a row held before the program
    /// could carry a whole module: a target, how it moves, a speed and a
    /// zone.
    #[must_use]
    pub fn is_plain(&self) -> bool {
        self.tool.is_none() && self.extras.is_empty() && !self.wobj0 && self.comment.is_none()
    }

    /// How many required arguments stand before a move's zone, the zone
    /// counted: an optional argument written right after the zone has
    /// this [`MoveExtra::after`].
    fn zone_place(kind: MoveKind) -> u8 {
        match kind {
            MoveKind::Joint | MoveKind::Linear => 3,
            MoveKind::Circular { .. } => 4,
        }
    }

    /// The row a reversed path makes of two rows: how it is travelled
    /// (interpolation, speed, tool, and the optional arguments written
    /// with them) comes from `stretch`, how its target is passed (the
    /// target, its zone with the optional arguments written right after
    /// it, an explicit `wobj0`, the line's comment) from `at`.
    fn reversed(stretch: &Self, at: &Self) -> Self {
        let zone_from = Self::zone_place(at.kind);
        let zone_to = Self::zone_place(stretch.kind);
        let mut extras: Vec<MoveExtra> = stretch
            .extras
            .iter()
            .filter(|e| e.after != zone_to)
            .cloned()
            .collect();
        let zone_extras = at.extras.iter().filter(|e| e.after == zone_from);
        // Those of the zone stand after the ones written before it.
        let place = extras
            .iter()
            .position(|e| e.after > zone_to)
            .unwrap_or(extras.len());
        for (k, e) in zone_extras.enumerate() {
            extras.insert(
                place + k,
                MoveExtra {
                    after: zone_to,
                    ..e.clone()
                },
            );
        }
        Self {
            target: at.target,
            kind: stretch.kind,
            speed: stretch.speed.clone(),
            zone: at.zone.clone(),
            tool: stretch.tool.clone(),
            extras,
            wobj0: at.wobj0,
            comment: at.comment.clone(),
        }
    }

    /// Make a circular move a joint move (the first move of a reversed
    /// path): its optional arguments keep their places among one required
    /// argument fewer.
    fn circular_to_joint(&mut self) {
        if !matches!(self.kind, MoveKind::Circular { .. }) {
            return;
        }
        self.kind = MoveKind::Joint;
        for e in &mut self.extras {
            if e.after >= 2 {
                e.after -= 1;
            }
        }
    }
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
    /// How many of the instructions at the same place run before the call
    /// (0: the call runs before all of them, which is where a call stood
    /// before a path could keep calls and instructions in any order).
    pub after: usize,
}

impl PathCall {
    /// A call of `path` after `at` of the caller's moves, before the
    /// instructions at that place.
    #[must_use]
    pub fn new(at: usize, path: impl Into<String>) -> Self {
        Self {
            at,
            path: path.into(),
            after: 0,
        }
    }
}

/// A RAPID statement carried as written between the moves of a path:
/// everything that is neither a move row nor a call of a path. An
/// instruction (`WaitTime 0.5;`, `SetDO doWeld, 1;`), a procedure call
/// with arguments, an assignment, a compound statement with its inner
/// lines (`IF … ENDIF`, `WHILE`, `FOR`, `TEST`), or a comment line
/// (`! …`). Nothing else holds such a statement: a form that edits it
/// reads and writes this text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathInstruction {
    /// How many of the path's moves run before this instruction: 0 runs first,
    /// `rows.len()` (or more) runs last.
    pub at: usize,
    /// The RAPID statement text, with LF line ends ([`carried`]) when it
    /// came from code or from a station file of version 8. A station file
    /// older than that keeps its text as the file has it, so that the file
    /// keeps its bytes; the generator writes LF line ends either way. The
    /// `;` a statement needs is added when generating, when it has none.
    pub text: String,
}

/// Text carried from code, as the program keeps it: with LF line ends
/// (CRLF and a lone CR become LF), so that the text the program writes is
/// the same on every system.
#[must_use]
pub fn carried(text: &str) -> String {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.to_owned()
    }
}

/// What kind of routine a path is written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PathKind {
    /// `PROC name() … ENDPROC`.
    #[default]
    Proc,
    /// `TRAP name … ENDTRAP`: a trap routine has no parameter list
    /// (3HAC050917-001 rev AC p. 337, the ITimer example's `TRAP
    /// write_binfile`), and nothing calls it.
    Trap,
}

/// A routine's error handler: `ERROR [(numbers)]` and its statements.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Handler {
    /// The error numbers of `ERROR (e1, e2)`, as written; empty: no list.
    pub errors: Vec<String>,
    /// The handler's statements, each carried as written
    /// ([`PathInstruction::text`]'s rules).
    pub steps: Vec<String>,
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

/// One path: a RAPID routine of motion rows, calls of other paths, and
/// statements carried as written; with the routine data and the sections
/// a routine may have after its statements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramPath {
    /// Routine name (a RAPID identifier, not `main`; the routine of
    /// [`MainDef::Explicit`] is named `main`, as the code spells it).
    pub name: String,
    /// The motion rows, in execution order.
    pub rows: Vec<ProgramRow>,
    /// Calls of other paths between the rows, in order within one place.
    pub calls: Vec<PathCall>,
    /// Statements carried as written between the rows.
    pub instructions: Vec<PathInstruction>,
    /// A generated `main` calls it, in the order of the paths
    /// ([`MainDef::Generated`]). Not read otherwise: ask
    /// [`Program::in_main`].
    pub in_main: bool,
    /// Made from a process template: its name and each move's section,
    /// so the template's speeds can be applied to it again.
    pub process: Option<ProcessTag>,
    /// A procedure or a trap routine.
    pub kind: PathKind,
    /// `LOCAL PROC` / `LOCAL TRAP`.
    pub local: bool,
    /// The routine's data declarations, each as written, in order. They
    /// stand before its statements (the parser's order: declarations,
    /// statements, then BACKWARD, ERROR and UNDO).
    pub locals: Vec<String>,
    /// The ERROR section, when it has one.
    pub error: Option<Handler>,
    /// The statements of the BACKWARD section, when it has one.
    pub backward: Option<Vec<String>>,
    /// The statements of the UNDO section, when it has one.
    pub undo: Option<Vec<String>>,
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
            kind: PathKind::Proc,
            local: false,
            locals: Vec::new(),
            error: None,
            backward: None,
            undo: None,
        }
    }

    /// An empty `main` for [`MainDef::Explicit`].
    #[must_use]
    pub fn main() -> Self {
        Self {
            in_main: false,
            ..Self::new("main")
        }
    }

    /// Whether the path holds only what a path held before the program
    /// could carry a whole module: a procedure of plain moves, of calls
    /// that stand before the instructions at their place, and of
    /// instructions.
    #[must_use]
    pub fn is_plain(&self) -> bool {
        self.kind == PathKind::Proc
            && !self.local
            && self.locals.is_empty()
            && self.error.is_none()
            && self.backward.is_none()
            && self.undo.is_none()
            && self.rows.iter().all(ProgramRow::is_plain)
            && self.calls.iter().all(|c| c.after == 0)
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
    /// the path. At one place a call stands after as many of the
    /// instructions there as it says ([`PathCall::after`]): before all of
    /// them when it says none.
    #[must_use]
    pub fn order(&self) -> Vec<StepRef> {
        let n = self.rows.len();
        let mut out = Vec::with_capacity(n + self.calls.len() + self.instructions.len());
        for k in 0..=n {
            // Instructions passed at this place so far.
            let mut passed = 0usize;
            for (i, instr) in self.instructions.iter().enumerate() {
                if instr.at.min(n) != k {
                    continue;
                }
                for (c, call) in self.calls.iter().enumerate() {
                    if call.at.min(n) == k && call.after == passed {
                        out.push(StepRef::Call(c));
                    }
                }
                out.push(StepRef::Instr(i));
                passed += 1;
            }
            // The calls after the last instruction (all of them, where the
            // place has no instruction).
            for (c, call) in self.calls.iter().enumerate() {
                if call.at.min(n) == k && call.after >= passed {
                    out.push(StepRef::Call(c));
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

    /// Replace the moves, calls and instructions with these steps, in this
    /// order: a call written after instructions (with no move between)
    /// stays after them.
    pub fn set_steps(&mut self, steps: Vec<PathStep>) {
        self.rows.clear();
        self.calls.clear();
        self.instructions.clear();
        // Instructions since the last move.
        let mut passed = 0usize;
        for s in steps {
            match s {
                PathStep::Move(row) => {
                    self.rows.push(row);
                    passed = 0;
                }
                PathStep::Call(path) => self.calls.push(PathCall {
                    at: self.rows.len(),
                    path,
                    after: passed,
                }),
                PathStep::Instr(text) => {
                    self.instructions.push(PathInstruction {
                        at: self.rows.len(),
                        text,
                    });
                    passed += 1;
                }
            }
        }
    }

    /// Where move `k` stands among the steps ([`Self::order`]).
    #[must_use]
    pub fn position_of_move(&self, k: usize) -> Option<usize> {
        self.order().iter().position(|s| *s == StepRef::Move(k))
    }

    /// Take move `k` out; the calls and instructions around it keep their
    /// places among the other moves, and their order.
    pub fn remove_row(&mut self, k: usize) -> Option<ProgramRow> {
        let at = self.position_of_move(k)?;
        let mut steps = self.steps();
        if at >= steps.len() {
            return None;
        }
        let PathStep::Move(row) = steps.remove(at) else {
            return None;
        };
        self.set_steps(steps);
        Some(row)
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
    /// speed. A call or an instruction stays at the target where it runs
    /// (one made before the first move closes the reversed path), and the
    /// steps made at one target run the other way round. An imported
    /// backup's routine reverses the same way
    /// (`ImportedCell::reverse_routine`).
    pub fn reverse(&mut self) {
        let n = self.rows.len();
        if n < 2 {
            return;
        }
        // The calls and instructions by place: `between[i]` run after i
        // moves.
        let mut between: Vec<Vec<PathStep>> = vec![Vec::new(); n + 1];
        let mut moves = 0usize;
        for step in self.steps() {
            match step {
                PathStep::Move(_) => moves += 1,
                other => {
                    if let Some(group) = between.get_mut(moves) {
                        group.push(other);
                    }
                }
            }
        }
        let rows = &self.rows;
        let mut out = Vec::with_capacity(n);
        out.push(ProgramRow::reversed(&rows[0], &rows[n - 1]));
        // Row i ran from rows[i-1].target to rows[i].target.
        for i in (1..n).rev() {
            out.push(ProgramRow::reversed(&rows[i], &rows[i - 1]));
        }
        // A first row that was a MoveC cannot start the reversed path.
        if let Some(first) = out.first_mut() {
            first.circular_to_joint();
        }
        // A step made after move i-1 runs with the robot at that move's
        // target, which the reversed path reaches after n - i + 1 moves.
        let mut steps = Vec::with_capacity(n + self.calls.len() + self.instructions.len());
        for (j, row) in out.into_iter().enumerate() {
            if j >= 1
                && let Some(group) = between.get_mut(n + 1 - j)
            {
                steps.extend(group.drain(..).rev());
            }
            steps.push(PathStep::Move(row));
        }
        // The reversed path closes with what ran at the first target and,
        // after it, what ran before the first move.
        for i in [1, 0] {
            if let Some(group) = between.get_mut(i) {
                steps.extend(group.drain(..).rev());
            }
        }
        self.set_steps(steps);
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
    /// Speeds the program declares itself (`CONST speeddata`), by name.
    /// Declared when a move uses them (or when the module's layout holds
    /// them); the predefined `vN` need none.
    pub speeds: BTreeMap<String, SpeedDef>,
    /// Which text a run of the station runs: the one its paths generate,
    /// or its RAPID code as written ([`station_source`]).
    pub runs: RunsFrom,
    /// The module's `main`: generated from the paths, written with its own
    /// statements, or absent.
    pub main: MainDef,
    /// What the module holds besides the paths: its attributes, the order
    /// of its declarations, the declarations as the code wrote them, and
    /// what the station does not own (carried as written).
    pub doc: ModuleDoc,
}

/// A speed the program declares: `CONST speeddata name := [v_tcp, v_ori,
/// v_leax, v_reax];` (speeddata, 3HAC050917-001 §3.75).
#[derive(Debug, Clone, Copy)]
pub struct SpeedDef {
    /// The TCP speed in tenths of mm/s (exact, comparable).
    pub tcp_tenths: u32,
    /// `[v_ori, v_leax, v_reax]` as the code declares them; `None`: as the
    /// controller's predefined `v100` has them (what a speed made in the
    /// station is written with).
    pub rest: Option<[f64; 3]>,
}

impl SpeedDef {
    /// A speed by its TCP speed alone, in tenths of mm/s.
    #[must_use]
    pub fn tcp(tenths: u32) -> Self {
        Self {
            tcp_tenths: tenths,
            rest: None,
        }
    }
}

impl From<u32> for SpeedDef {
    /// [`SpeedDef::tcp`].
    fn from(tenths: u32) -> Self {
        Self::tcp(tenths)
    }
}

impl PartialEq for SpeedDef {
    /// Equal when written the same: the numbers bit for bit (a program is
    /// compared to know whether it changed, so `-0` and `0` differ and a
    /// NaN equals itself).
    fn eq(&self, other: &Self) -> bool {
        let bits = |r: Option<[f64; 3]>| r.map(|v| v.map(f64::to_bits));
        self.tcp_tenths == other.tcp_tenths && bits(self.rest) == bits(other.rest)
    }
}

impl Eq for SpeedDef {}

/// The module's `main`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MainDef {
    /// `PROC main()` calling the paths marked for it
    /// ([`ProgramPath::in_main`]), in the order of the paths: what a
    /// station made in the window has.
    #[default]
    Generated,
    /// `main` as written: its own moves, calls and statements, its data
    /// and sections; its name is `main` as the code spells it. A path is
    /// called from `main` when this routine calls it
    /// ([`Program::in_main`]).
    Explicit(Box<ProgramPath>),
    /// The module has no `main` (a module of routines for other modules).
    Absent,
}

/// What a module holds besides its paths, so that it is written back as
/// the code had it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModuleDoc {
    /// The module's attributes, as written: `SYSMODULE`, `NOSTEPIN`, …
    /// (`MODULE m(SYSMODULE, NOSTEPIN)`).
    pub attributes: Vec<String>,
    /// The module's declarations in the order the code has them. Without
    /// any item but carried declarations ([`LayoutItem::Code`]) the module
    /// is written in the generator's own order (see [`generate_source`]).
    pub layout: Vec<LayoutItem>,
    /// Declarations of things the station owns, as the code wrote them:
    /// written again as they were until the station changes what they
    /// say.
    pub remembered: BTreeMap<DeclKey, Remembered>,
    /// Comment lines after the module's last declaration.
    pub tail: String,
}

impl ModuleDoc {
    /// Whether it holds nothing: the module is written from the paths
    /// alone.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.attributes.is_empty()
            && self.layout.is_empty()
            && self.remembered.is_empty()
            && self.tail.is_empty()
    }

    /// Whether the layout sets no order: it holds carried declarations
    /// only, which the generator's own order writes after the targets.
    #[must_use]
    pub fn keeps_generator_order(&self) -> bool {
        self.layout
            .iter()
            .all(|item| matches!(item, LayoutItem::Code(_)))
    }
}

/// One declaration of the module, in the order the code has them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutItem {
    /// The robot's tool (`PERS tooldata`).
    Tool,
    /// A speed of [`Program::speeds`], by name.
    Speed(String),
    /// A station work object (`wobjdata`).
    WorkObject(ObjectId),
    /// A station target (`robtarget`).
    Target(TargetId),
    /// `main`.
    Main,
    /// A path, by name.
    Path(String),
    /// A declaration the station does not own, carried as written with the
    /// comment lines before it: other data, a record, an alias, a
    /// function, a procedure with parameters.
    Code(String),
}

/// A declaration of something the station owns.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DeclKey {
    /// The robot's tool.
    Tool,
    /// A speed of [`Program::speeds`], by its name there.
    Speed(String),
    /// A station work object.
    WorkObject(ObjectId),
    /// A station target.
    Target(TargetId),
}

/// A declaration as the code wrote it ([`remember`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remembered {
    /// The declaration as written, through its `;`.
    pub text: String,
    /// What the generator would write for the station's values when the
    /// text was remembered ([`canonical_decl`]). While it still writes
    /// that, the text is written as it was; once the station's values
    /// differ, the generator's own text is written, with the storage class
    /// and prefixes of `text`.
    pub fingerprint: String,
    /// The comment lines before the declaration: written before it either
    /// way.
    pub lead: String,
    /// A robtarget's external axes as written (its fourth component): kept
    /// when the generator's own text is written.
    pub extax: Option<String>,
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
            main: MainDef::Generated,
            doc: ModuleDoc::default(),
        }
    }
}

/// The index that names an explicit `main` where a routine of the program
/// is named by index ([`Program::routine`]); every other index is a path's.
pub const MAIN_ROUTINE: usize = usize::MAX;

impl Program {
    /// `main` as written, when the program has one of its own
    /// ([`MainDef::Explicit`]).
    #[must_use]
    pub fn explicit_main(&self) -> Option<&ProgramPath> {
        match &self.main {
            MainDef::Explicit(main) => Some(main),
            MainDef::Generated | MainDef::Absent => None,
        }
    }

    /// [`Program::explicit_main`], to change it.
    pub fn explicit_main_mut(&mut self) -> Option<&mut ProgramPath> {
        match &mut self.main {
            MainDef::Explicit(main) => Some(main),
            MainDef::Generated | MainDef::Absent => None,
        }
    }

    /// The routines that hold steps: an explicit `main` first, then the
    /// paths in their order.
    pub fn routines(&self) -> impl Iterator<Item = &ProgramPath> {
        self.explicit_main().into_iter().chain(self.paths.iter())
    }

    /// [`Program::routines`], to change them.
    pub fn routines_mut(&mut self) -> impl Iterator<Item = &mut ProgramPath> {
        let main = match &mut self.main {
            MainDef::Explicit(main) => Some(&mut **main),
            MainDef::Generated | MainDef::Absent => None,
        };
        main.into_iter().chain(self.paths.iter_mut())
    }

    /// A routine by index: a path, or with [`MAIN_ROUTINE`] the explicit
    /// `main`.
    #[must_use]
    pub fn routine(&self, index: usize) -> Option<&ProgramPath> {
        if index == MAIN_ROUTINE {
            self.explicit_main()
        } else {
            self.paths.get(index)
        }
    }

    /// Whether `main` calls path `index`: a generated `main` calls the
    /// procedures marked for it; a `main` as written calls the paths it
    /// has a call of; without a `main` nothing is called.
    #[must_use]
    pub fn in_main(&self, index: usize) -> bool {
        let Some(path) = self.paths.get(index) else {
            return false;
        };
        match &self.main {
            MainDef::Generated => path.in_main && path.kind == PathKind::Proc,
            MainDef::Explicit(main) => main.calls_of(&path.name) > 0,
            MainDef::Absent => false,
        }
    }

    /// The paths `main` calls, by index, in the order it calls them, each
    /// once.
    #[must_use]
    pub fn main_calls(&self) -> Vec<usize> {
        match &self.main {
            MainDef::Generated => (0..self.paths.len()).filter(|i| self.in_main(*i)).collect(),
            MainDef::Explicit(main) => {
                let mut out = Vec::new();
                for step in main.order() {
                    if let StepRef::Call(c) = step
                        && let Some(i) = main.calls.get(c).and_then(|c| self.path_index(&c.path))
                        && !out.contains(&i)
                    {
                        out.push(i);
                    }
                }
                out
            }
            MainDef::Absent => Vec::new(),
        }
    }

    /// How many calls `main` makes of path `index`: a generated `main`
    /// calls a procedure marked for it once; a `main` as written as often
    /// as it has a call of it; without a `main` none.
    #[must_use]
    pub fn main_calls_of(&self, index: usize) -> usize {
        let Some(path) = self.paths.get(index) else {
            return 0;
        };
        match &self.main {
            MainDef::Generated => usize::from(self.in_main(index)),
            MainDef::Explicit(main) => main.calls_of(&path.name),
            MainDef::Absent => 0,
        }
    }

    /// Have `main` call path `index`, or not. A generated `main` takes the
    /// path's mark; a `main` as written gets a call of the path at its end,
    /// or loses its calls of it; a module without a `main` gets one with
    /// that call when a path is to be called. A trap routine is never
    /// called (the checker refuses a call of one: an interrupt runs it), so
    /// `main` is not made to call one, and under a generated `main`, which
    /// does not read a trap's mark, the mark stays as it is; a `main` as
    /// written can still lose a call of a trap that a file gave it. Returns
    /// whether anything changed.
    pub fn set_in_main(&mut self, index: usize, on: bool) -> bool {
        let Some(path) = self.paths.get(index) else {
            return false;
        };
        if path.kind == PathKind::Trap && (on || matches!(self.main, MainDef::Generated)) {
            return false;
        }
        let name = path.name.clone();
        if on && matches!(self.main, MainDef::Absent) {
            self.main = MainDef::Explicit(Box::new(ProgramPath::main()));
        }
        match &mut self.main {
            MainDef::Generated => {
                let Some(path) = self.paths.get_mut(index) else {
                    return false;
                };
                let changed = path.in_main != on;
                path.in_main = on;
                changed
            }
            MainDef::Explicit(main) => {
                let called = main.calls_of(&name) > 0;
                if on && !called {
                    let mut steps = main.steps();
                    steps.push(PathStep::Call(name));
                    main.set_steps(steps);
                    true
                } else if !on && called {
                    main.calls.retain(|c| !c.path.eq_ignore_ascii_case(&name));
                    true
                } else {
                    false
                }
            }
            MainDef::Absent => false,
        }
    }

    /// Make `main` a routine as written ([`MainDef::Explicit`]) that does
    /// what it does now: a generated `main` becomes its calls, in order; a
    /// module without a `main` gets an empty one. The module is written
    /// the same before and after. What puts a statement of its own into
    /// `main` calls this first.
    pub fn make_main_explicit(&mut self) {
        let made = match &self.main {
            MainDef::Explicit(_) => return,
            MainDef::Absent => ProgramPath::main(),
            MainDef::Generated => {
                let mut main = ProgramPath::main();
                main.set_steps(
                    self.main_calls()
                        .into_iter()
                        .filter_map(|i| self.paths.get(i))
                        .map(|p| PathStep::Call(p.name.clone()))
                        .collect(),
                );
                main
            }
        };
        self.main = MainDef::Explicit(Box::new(made));
    }

    /// Take path `index` out of the program, with `main`'s calls of it
    /// (a `main` as written) and its place in the module's layout. The
    /// calls other paths make of it stay: whoever deletes a path decides
    /// about them.
    pub fn remove_path(&mut self, index: usize) -> Option<ProgramPath> {
        if index >= self.paths.len() {
            return None;
        }
        let removed = self.paths.remove(index);
        if let MainDef::Explicit(main) = &mut self.main {
            main.calls
                .retain(|c| !c.path.eq_ignore_ascii_case(&removed.name));
        }
        self.doc.layout.retain(
            |item| !matches!(item, LayoutItem::Path(n) if n.eq_ignore_ascii_case(&removed.name)),
        );
        Some(removed)
    }

    /// A path was renamed from `old` to `new`: the calls of it follow, in
    /// every path and in a `main` as written, and so does its place in the
    /// module's layout.
    pub fn path_renamed(&mut self, old: &str, new: &str) {
        for routine in self.routines_mut() {
            for call in &mut routine.calls {
                if call.path.eq_ignore_ascii_case(old) {
                    new.clone_into(&mut call.path);
                }
            }
        }
        for item in &mut self.doc.layout {
            if let LayoutItem::Path(name) = item
                && name.eq_ignore_ascii_case(old)
            {
                new.clone_into(name);
            }
        }
    }

    /// A speed the program declares, by name (RAPID names ignore case):
    /// its name as declared and its value.
    #[must_use]
    pub fn speed(&self, name: &str) -> Option<(&str, SpeedDef)> {
        self.speeds
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(n, def)| (n.as_str(), *def))
    }

    /// Whether the program holds something a program could not hold before
    /// it could carry a whole module: a station file needs the format
    /// version that added it (`archive`), and such a program is not
    /// promised to be written as an older build wrote it.
    #[must_use]
    pub fn uses_lossless_fields(&self) -> bool {
        !self.doc.is_empty() || self.uses_lossless_fields_beyond_doc()
    }

    /// [`Program::uses_lossless_fields`] of everything but the module's
    /// doc: `main`, the speeds and the paths.
    pub(crate) fn uses_lossless_fields_beyond_doc(&self) -> bool {
        !matches!(self.main, MainDef::Generated)
            || self.speeds.values().any(|s| s.rest.is_some())
            || !self.paths.iter().all(ProgramPath::is_plain)
    }

    /// Every row of every routine: those of a `main` as written first,
    /// then the paths' in path order.
    pub fn all_rows(&self) -> impl Iterator<Item = &ProgramRow> {
        self.routines().flat_map(|p| p.rows.iter())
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
/// **The order of the module.** With no layout taken from code
/// ([`ModuleDoc::keeps_generator_order`]) the generator's own: the
/// `MODULE` line with its attributes; the robot's tool, when a move uses
/// it; the program's speeds that moves use; the work objects of the
/// targets moves use; those targets, in the order moves first use them;
/// the carried declarations ([`LayoutItem::Code`]) in their order; `main`
/// (unless absent); every path in program order. With a layout: its items
/// in its order, each written whether a move uses it or not, without those
/// that are gone; then what the generator's own order would write and the
/// layout does not hold, each at its place: the tool first, a speed after
/// the last speed (without one: after the tool, else where a work object
/// goes), a work object before the first target, a target after the last
/// target (both, without a target: before the first routine), `main`
/// before the first routine, a path at the end. Either way a module keeps
/// the order RAPID asks for (type definitions, then data, then routines:
/// kernel §9.2, which the checker holds a module to): what is new stands
/// after the carried type definitions the module starts with.
///
/// **Declarations as the code wrote them.** A declaration the program
/// remembers ([`ModuleDoc::remembered`]) is written as it was while the
/// generator would still write what it wrote when the text was remembered;
/// once the station's values differ the generator's text is written, with
/// the remembered storage class and prefixes, a robtarget's external axes
/// as they were written, and the comment lines that led it.
///
/// # Errors
/// [`ProgramError`] when the program is empty, a row's target is gone, or
/// a needed station name is not a RAPID identifier. A program with a
/// generated `main` and no layout needs one move, as it always did
/// ([`ProgramError::NoRows`]); one with a `main` of its own or a layout is
/// written whatever it holds.
pub fn generate_source(
    station: &Station,
    robot: Option<&RobotInstance>,
    program: &Program,
) -> Result<String, ProgramError> {
    if nothing_to_write(program) {
        return Err(ProgramError::NoRows);
    }
    check_ident(&program.module_name)?;
    for (i, path) in program.paths.iter().enumerate() {
        if let Some(problem) = program.path_name_problem(&path.name, Some(i)) {
            return Err(problem);
        }
        if let Some(call) = unknown_call(program, path) {
            return Err(ProgramError::UnknownPath(call.to_owned()));
        }
    }
    if let Some(call) = program
        .explicit_main()
        .and_then(|main| unknown_call(program, main))
    {
        return Err(ProgramError::UnknownPath(call.to_owned()));
    }
    if let Some(chain) = program.call_cycle() {
        return Err(ProgramError::RecursiveCall(chain));
    }

    let tool = robot.and_then(|r| r.tool.as_ref());
    let writer = Writer::new(station, program, tool.map_or("tool0", |t| t.name.as_str()));
    let uses = writer.uses()?;
    let items = module_items(&writer, tool.is_some(), &uses);

    // The configurations of `written_target_confs`, when a robtarget is
    // written at all.
    let confs = if items
        .iter()
        .any(|item| matches!(item, Item::Decl(DeclKey::Target(_))))
    {
        written_target_confs(station, robot, program)
    } else {
        BTreeMap::new()
    };

    let mut out = String::new();
    out.push_str("MODULE ");
    out.push_str(&program.module_name);
    if !program.doc.attributes.is_empty() {
        out.push('(');
        out.push_str(&program.doc.attributes.join(", "));
        out.push(')');
    }
    out.push('\n');
    let mut after_routine = false;
    for item in &items {
        after_routine = false;
        match item {
            Item::Decl(key) => {
                let remembered = program.doc.remembered.get(key);
                if let Some(r) = remembered {
                    push_comment_lines(&mut out, &r.lead, MODULE_INDENT);
                }
                let canonical = writer.decl(robot, key, &confs)?;
                let text = match remembered {
                    None => Cow::Owned(canonical),
                    Some(r) if r.fingerprint == canonical => Cow::Borrowed(r.text.as_str()),
                    Some(r) => Cow::Owned(rewritten(&canonical, r)),
                };
                push_carried(&mut out, &text, MODULE_INDENT, false);
            }
            Item::Code(text) => {
                if code_kind(text) == CodeKind::Routine {
                    out.push('\n');
                    after_routine = true;
                }
                push_carried(&mut out, text, MODULE_INDENT, false);
            }
            // main calls the paths marked for it, in order; each path is a
            // routine of its own (a procedure call is the routine name
            // followed by `;`: ProcCall, 3HAC050917-001 p. 552 in the RW 6
            // catalog).
            Item::Main => {
                after_routine = true;
                match &program.main {
                    MainDef::Explicit(main) => writer.routine(&mut out, main)?,
                    MainDef::Generated => {
                        out.push_str("\n    PROC main()\n");
                        for i in program.main_calls() {
                            if let Some(path) = program.paths.get(i) {
                                out.push_str(BODY_INDENT);
                                out.push_str(&path.name);
                                out.push_str(";\n");
                            }
                        }
                        out.push_str("    ENDPROC\n");
                    }
                    MainDef::Absent => {}
                }
            }
            Item::Path(i) => {
                after_routine = true;
                if let Some(path) = program.paths.get(*i) {
                    writer.routine(&mut out, path)?;
                }
            }
        }
    }
    if !program.doc.tail.trim().is_empty() {
        if after_routine {
            out.push('\n');
        }
        push_comment_lines(&mut out, &program.doc.tail, MODULE_INDENT);
    }
    out.push_str("ENDMODULE\n");
    Ok(out)
}

/// The indentation of a module's declarations and of a routine's first and
/// last line.
const MODULE_INDENT: &str = "    ";
/// The indentation of a routine's data and statements.
const BODY_INDENT: &str = "        ";
/// The external axes a robtarget made in the station is written with: none
/// connected.
const NO_EXTAX: &str = "[9E9, 9E9, 9E9, 9E9, 9E9, 9E9]";

/// Whether there is nothing to write as a module. A program with a
/// generated `main` and no layout needs a move (the rule a station made in
/// the window always had); a program taken from code or given a `main` of
/// its own is written whatever it holds, unless it holds nothing at all.
fn nothing_to_write(program: &Program) -> bool {
    if program.all_rows().next().is_some() {
        return false;
    }
    let layout = &program.doc.layout;
    match &program.main {
        MainDef::Generated => layout.is_empty(),
        MainDef::Explicit(_) => false,
        MainDef::Absent => program.paths.is_empty() && layout.is_empty(),
    }
}

/// The first path `routine` calls that the program does not have.
fn unknown_call<'a>(program: &Program, routine: &'a ProgramPath) -> Option<&'a str> {
    routine
        .calls
        .iter()
        .find(|c| program.path_index(&c.path).is_none())
        .map(|c| c.path.as_str())
}

/// One thing a module is written of, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Item<'a> {
    /// A declaration of something the station owns.
    Decl(DeclKey),
    /// A declaration carried as written.
    Code(&'a str),
    /// `main`.
    Main,
    /// A path, by index.
    Path(usize),
}

/// What the rows of a program use, in the order they first use it.
struct Uses {
    /// The work objects of the targets.
    frames: Vec<ObjectId>,
    /// The targets (a MoveC's circle point before its destination, as the
    /// instruction writes them).
    targets: Vec<TargetId>,
    /// A row uses the robot's tool (it names no tool, or that one).
    robot_tool: bool,
}

/// The things a module is written of, in the order they are written (see
/// [`generate_source`]).
fn module_items<'a>(writer: &Writer<'a>, has_tool: bool, uses: &Uses) -> Vec<Item<'a>> {
    let (station, program) = (writer.station, writer.program);
    // What the layout holds that still exists, in its order, each once.
    let mut seq: Vec<Item<'a>> = Vec::with_capacity(program.doc.layout.len());
    let mut decls: HashSet<DeclKey> = HashSet::new();
    let mut paths: HashSet<usize> = HashSet::new();
    let mut main = false;
    let has_main = !matches!(program.main, MainDef::Absent);
    for item in &program.doc.layout {
        let key = match item {
            LayoutItem::Tool => has_tool.then_some(DeclKey::Tool),
            LayoutItem::Speed(name) => program
                .speed(name)
                .map(|(n, _)| DeclKey::Speed(n.to_owned())),
            LayoutItem::WorkObject(id) => station
                .object(*id)
                .is_some()
                .then_some(DeclKey::WorkObject(*id)),
            LayoutItem::Target(id) => writer
                .targets
                .contains_key(id)
                .then_some(DeclKey::Target(*id)),
            LayoutItem::Main => {
                if has_main && !main {
                    main = true;
                    seq.push(Item::Main);
                }
                None
            }
            LayoutItem::Path(name) => {
                if let Some(i) = program.path_index(name)
                    && paths.insert(i)
                {
                    seq.push(Item::Path(i));
                }
                None
            }
            LayoutItem::Code(text) => {
                seq.push(Item::Code(text));
                None
            }
        };
        if let Some(key) = key
            && decls.insert(key.clone())
        {
            seq.push(Item::Decl(key));
        }
    }

    // Where the layout's items of each kind stand.
    let place = |test: &dyn Fn(&Item<'a>) -> bool| seq.iter().position(test);
    let last = |test: &dyn Fn(&Item<'a>) -> bool| seq.iter().rposition(test).map(|i| i + 1);
    let is_target = |i: &Item<'a>| matches!(i, Item::Decl(DeclKey::Target(_)));
    let is_speed = |i: &Item<'a>| matches!(i, Item::Decl(DeclKey::Speed(_)));
    let is_tool = |i: &Item<'a>| matches!(i, Item::Decl(DeclKey::Tool));
    let is_routine = |i: &Item<'a>| match i {
        Item::Main | Item::Path(_) => true,
        Item::Code(text) => code_kind(text) == CodeKind::Routine,
        Item::Decl(_) => false,
    };
    let is_not_type =
        |i: &Item<'a>| !matches!(i, Item::Code(text) if code_kind(text) == CodeKind::Type);
    let end = seq.len();
    // Data starts after the type definitions the module starts with.
    let data_at = place(&is_not_type).unwrap_or(end);
    let (tool_at, speeds_at, frames_at, targets_at, main_at) =
        if program.doc.keeps_generator_order() {
            // The generator's own order: the station's declarations, then
            // what is carried, then main and the paths.
            (data_at, data_at, data_at, data_at, end)
        } else {
            let first_routine = place(&is_routine).unwrap_or(end);
            let frames_at = place(&is_target).unwrap_or(first_routine);
            let speeds_at = last(&is_speed).or(last(&is_tool)).unwrap_or(frames_at);
            let targets_at = last(&is_target).unwrap_or(first_routine);
            (data_at, speeds_at, frames_at, targets_at, first_routine)
        };

    // What the program needs written that the layout does not hold, each
    // with the place it goes to (before the layout item of that index), in
    // the generator's own order.
    let mut new: Vec<(usize, Item<'a>)> = Vec::new();
    if has_tool && uses.robot_tool && !decls.contains(&DeclKey::Tool) {
        new.push((tool_at, Item::Decl(DeclKey::Tool)));
    }
    if !program.speeds.is_empty() {
        let used: HashSet<String> = program
            .all_rows()
            .map(|r| r.speed.to_ascii_lowercase())
            .collect();
        for name in program.speeds.keys() {
            let key = DeclKey::Speed(name.clone());
            if used.contains(&name.to_ascii_lowercase()) && !decls.contains(&key) {
                new.push((speeds_at, Item::Decl(key)));
            }
        }
    }
    for frame in &uses.frames {
        let key = DeclKey::WorkObject(*frame);
        if !decls.contains(&key) {
            new.push((frames_at, Item::Decl(key)));
        }
    }
    for target in &uses.targets {
        let key = DeclKey::Target(*target);
        if !decls.contains(&key) {
            new.push((targets_at, Item::Decl(key)));
        }
    }
    if has_main && !main {
        new.push((main_at, Item::Main));
    }
    for i in 0..program.paths.len() {
        if !paths.contains(&i) {
            new.push((end, Item::Path(i)));
        }
    }
    if new.is_empty() {
        return seq;
    }
    // Stable: things for one place keep the generator's own order.
    new.sort_by_key(|(at, _)| *at);
    let mut out = Vec::with_capacity(seq.len() + new.len());
    let mut new = new.into_iter().peekable();
    for (k, item) in seq.into_iter().enumerate() {
        while let Some((_, added)) = new.next_if(|(at, _)| *at <= k) {
            out.push(added);
        }
        out.push(item);
    }
    out.extend(new.map(|(_, added)| added));
    out
}

/// What a carried declaration declares, as far as a module's order goes
/// (type definitions, then data, then routines: kernel §9.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeKind {
    /// `[LOCAL] RECORD … ENDRECORD` or `[LOCAL] ALIAS …`.
    Type,
    /// Anything else: a data declaration.
    Data,
    /// `[LOCAL] PROC|FUNC|TRAP …`.
    Routine,
}

/// What carried text declares: by the first words of its first line that
/// is not a comment.
fn code_kind(text: &str) -> CodeKind {
    let Some(line) = text
        .lines()
        .map(str::trim_start)
        .find(|l| !l.is_empty() && !l.starts_with('!'))
    else {
        return CodeKind::Data;
    };
    let mut words = line
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty());
    let mut word = words.next().unwrap_or("");
    if word.eq_ignore_ascii_case("LOCAL") {
        word = words.next().unwrap_or("");
    }
    let is = |list: &[&str]| list.iter().any(|k| word.eq_ignore_ascii_case(k));
    if is(&["PROC", "FUNC", "TRAP"]) {
        CodeKind::Routine
    } else if is(&["RECORD", "ALIAS"]) {
        CodeKind::Type
    } else {
        CodeKind::Data
    }
}

/// The declaration the generator writes for something the station owns,
/// from the station's values now: the one function that makes a
/// declaration's text, and so also what a remembered declaration is
/// compared with ([`Remembered::fingerprint`]). `confs` are the
/// configurations of [`written_target_confs`].
///
/// - the tool: [`crate::robot::ToolDef::rapid_decl`];
/// - a speed: `CONST speeddata` with its TCP speed and its other three
///   values, or those of the predefined `v100`;
/// - a work object: `TASK PERS wobjdata`, a fixed user frame at the station
///   object's world pose, the object frame identity (wobjdata layout per
///   §3.99);
/// - a target: `CONST robtarget` at its pose in its work object (a target
///   is the tool frame, `robot::flange_pose_for_target`), its
///   configuration, no external axes.
///
/// # Errors
/// [`ProgramError`] when the thing is gone, its name is not a RAPID
/// identifier, or the tool or the speed cannot be written.
pub fn canonical_decl(
    station: &Station,
    robot: Option<&RobotInstance>,
    program: &Program,
    key: &DeclKey,
    confs: &BTreeMap<TargetId, [i32; 4]>,
) -> Result<String, ProgramError> {
    Writer::new(station, program, "tool0").decl(robot, key, confs)
}

/// Remember declarations as the code wrote them: `(what, the declaration
/// through its `;`, the comment lines before it)`. Each is written again
/// as it was until the station's values say something else
/// ([`generate_source`]). Call it when the program and the station are as
/// the code describes them, configurations included: what is remembered
/// with each text is what the generator writes for the station then.
///
/// # Errors
/// As [`canonical_decl`]; nothing is remembered then.
pub fn remember(
    station: &Station,
    robot: Option<&RobotInstance>,
    program: &mut Program,
    decls: Vec<(DeclKey, String, String)>,
) -> Result<(), ProgramError> {
    let confs = written_target_confs(station, robot, program);
    remember_with(station, robot, program, decls, &confs)
}

/// [`remember`] with the configurations [`written_target_confs`] gives for
/// the program as it stands, when the caller has them already (the walk
/// behind them is the costly part of a large program).
///
/// # Errors
/// As [`remember`].
pub(crate) fn remember_with(
    station: &Station,
    robot: Option<&RobotInstance>,
    program: &mut Program,
    decls: Vec<(DeclKey, String, String)>,
    confs: &BTreeMap<TargetId, [i32; 4]>,
) -> Result<(), ProgramError> {
    let writer = Writer::new(station, program, "tool0");
    let mut made = Vec::with_capacity(decls.len());
    for (key, text, lead) in decls {
        let fingerprint = writer.decl(robot, &key, confs)?;
        let text = carried(text.trim());
        let extax = match key {
            DeclKey::Target(_) => fourth_component(&text),
            DeclKey::Tool | DeclKey::Speed(_) | DeclKey::WorkObject(_) => None,
        };
        made.push((
            key,
            Remembered {
                text,
                fingerprint,
                lead: carried(lead.trim()),
                extax,
            },
        ));
    }
    program.doc.remembered.extend(made);
    Ok(())
}

/// The generator's declaration with what a remembered one keeps when the
/// station's values changed: its storage class and prefixes (`LOCAL`,
/// `TASK`, `VAR` / `PERS` / `CONST`) and, for a robtarget, its external
/// axes as written.
fn rewritten(canonical: &str, remembered: &Remembered) -> String {
    let mut text = canonical.to_owned();
    if let Some(extax) = &remembered.extax
        && let Some(at) = text.rfind(NO_EXTAX)
    {
        text.replace_range(at..at + NO_EXTAX.len(), extax);
    }
    if let (Some(was), Some(now)) = (
        storage_prefix(&remembered.text),
        storage_prefix(canonical).map(str::len),
    ) {
        text.replace_range(..now, was);
    }
    text
}

/// The start of a data declaration through its storage class: `CONST`,
/// `LOCAL PERS`, `TASK VAR` (`[LOCAL] VAR|PERS|CONST` or `TASK VAR|PERS`:
/// the declaration grammar the parser reads). `None` when the text does
/// not start that way.
fn storage_prefix(text: &str) -> Option<&str> {
    let mut prefix = true;
    for token in lexer::lex(text) {
        match token.kind {
            kind if kind.is_trivia() => {}
            TokenKind::Keyword(Kw::Var | Kw::Pers | Kw::Const) => {
                return text.get(..token.span.end);
            }
            TokenKind::Keyword(Kw::Local) if prefix => prefix = false,
            TokenKind::Ident if prefix && token.text(text).eq_ignore_ascii_case("task") => {
                prefix = false;
            }
            _ => return None,
        }
    }
    None
}

/// The fourth component of the aggregate a declaration is given (`:= [a,
/// b, c, d]`), as written: a robtarget's external axes.
fn fourth_component(text: &str) -> Option<String> {
    let mut tokens = lexer::lex(text)
        .into_iter()
        .filter(|t| !t.kind.is_trivia())
        .skip_while(|t| t.kind != TokenKind::Assign)
        .skip(1);
    if tokens.next()?.kind != TokenKind::LBracket {
        return None;
    }
    let (mut depth, mut component) = (1usize, 0usize);
    let mut range: Option<(usize, usize)> = None;
    for token in tokens {
        match token.kind {
            TokenKind::RBracket if depth == 1 => break,
            TokenKind::Comma if depth == 1 => {
                component += 1;
                continue;
            }
            TokenKind::LBracket => depth += 1,
            TokenKind::RBracket => depth -= 1,
            _ => {}
        }
        if component == 3 {
            range = Some((range.map_or(token.span.start, |r| r.0), token.span.end));
        }
    }
    let (from, to) = range?;
    text.get(from..to).map(str::to_owned)
}

/// Comment lines (a declaration's lead, the module's tail), each at
/// `indent`.
fn push_comment_lines(out: &mut String, lines: &str, indent: &str) {
    for line in lines.lines().map(str::trim).filter(|l| !l.is_empty()) {
        out.push_str(indent);
        out.push_str(line);
        out.push('\n');
    }
}

/// Carried text at `indent`: one line as it is; several lines with the
/// first at `indent` and the others keeping their indentation among
/// themselves (what they all have is taken off first). A `statement` gets
/// the `;` it needs when it has none ([`terminated`]). Line ends are LF.
fn push_carried(out: &mut String, text: &str, indent: &str, statement: bool) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    let text = if statement {
        terminated(text)
    } else {
        Cow::Borrowed(text)
    };
    if !text.contains(['\n', '\r']) {
        out.push_str(indent);
        out.push_str(&text);
        out.push('\n');
        return;
    }
    let text = carried(&text);
    let mut lines = text.split('\n');
    out.push_str(indent);
    out.push_str(lines.next().unwrap_or("").trim_end());
    out.push('\n');
    let rest: Vec<&str> = lines.collect();
    let shared = rest
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    for line in rest {
        if !line.trim().is_empty() {
            out.push_str(indent);
            out.push_str(line.get(shared..).unwrap_or(line).trim_end());
        }
        out.push('\n');
    }
}

/// A statement with its `;`: added after its last token that is not a
/// comment when that token is not a `;` already, a label's `:`, or the
/// end of a compound statement (`ENDIF`, `ENDWHILE`, `ENDFOR`, `ENDTEST`),
/// which take none. Text that is only comments is left alone.
fn terminated(text: &str) -> Cow<'_, str> {
    // Nearly every statement: it ends in `;` and holds no comment.
    if text.ends_with(';') && !text.contains('!') {
        return Cow::Borrowed(text);
    }
    let Some(last) = lexer::lex(text)
        .into_iter()
        .rev()
        .find(|t| !t.kind.is_trivia())
    else {
        return Cow::Borrowed(text);
    };
    if matches!(
        last.kind,
        TokenKind::Semi
            | TokenKind::Colon
            | TokenKind::Keyword(Kw::Endif | Kw::Endwhile | Kw::Endfor | Kw::Endtest)
    ) {
        return Cow::Borrowed(text);
    }
    let (Some(code), Some(rest)) = (text.get(..last.span.end), text.get(last.span.end..)) else {
        return Cow::Borrowed(text);
    };
    Cow::Owned(format!("{code};{rest}"))
}

/// The configuration [`generate_source`] writes into each robtarget the
/// program moves to (destinations and circle points): the one the robot
/// arrives in when the program is walked from home (joint moves to the
/// nearest, linear moves followed), or the one given to the target
/// ([`Program::confs`]), so the written program matches what the moves do
/// (`reach`). Targets the walk does not reach are chained through IK in
/// first-use order; `[0, 0, 0, 0]` where IK has no answer. A target the
/// module's layout declares and no move uses gets the configuration given
/// to it, else the one nearest the home position: it depends on nothing
/// but the target itself.
pub(crate) fn written_target_confs(
    station: &Station,
    robot: Option<&RobotInstance>,
    program: &Program,
) -> BTreeMap<TargetId, [i32; 4]> {
    let mut order: Vec<TargetId> = Vec::new();
    let mut seen: HashSet<TargetId> = HashSet::new();
    for row in program.all_rows() {
        if let MoveKind::Circular { via } = row.kind
            && seen.insert(via)
        {
            order.push(via);
        }
        if seen.insert(row.target) {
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
    for item in &program.doc.layout {
        if let LayoutItem::Target(id) = item
            && seen.insert(*id)
        {
            let conf = match program.confs.get(id) {
                Some(c) => [c.cf1, c.cf4, c.cf6, c.cfx],
                None => conf_for(station, robot, *id, &mut [0.0_f64; 6]),
            };
            out.insert(*id, conf);
        }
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
    speed_literal(SpeedDef::tcp(tenths))
}

/// `[v_tcp, v_ori, v_leax, v_reax]` for a speed the program declares: its
/// other three values as the code declared them, else as the controller's
/// predefined `v100` carries them.
///
/// # Errors
/// As [`speeddata_literal`].
fn speed_literal(def: SpeedDef) -> Result<String, ProgramError> {
    if def.tcp_tenths == 0 {
        return Err(ProgramError::BadSpeed(
            "a TCP speed above 0 mm/s".to_owned(),
        ));
    }
    let rest = match def.rest {
        Some(rest) => rest,
        None => {
            let v100: Option<Vec<f64>> =
                virtual_controller::sysdata::lookup("v100").and_then(|v| {
                    let items = v.as_aggregate().ok()?;
                    items.get(1..4)?.iter().map(|x| x.as_num().ok()).collect()
                });
            let Some(rest) = v100.and_then(|v| <[f64; 3]>::try_from(v).ok()) else {
                return Err(ProgramError::BadSpeed(
                    "no predefined v100 to copy from".to_owned(),
                ));
            };
            rest
        }
    };
    Ok(format!(
        "[{}, {}, {}, {}]",
        fmt_num(f64::from(def.tcp_tenths) / 10.0),
        fmt_num(rest[0]),
        fmt_num(rest[1]),
        fmt_num(rest[2])
    ))
}

/// What writes a program's routines and moves: the station, the program,
/// the station's targets by id, and the program's tool.
struct Writer<'a> {
    station: &'a Station,
    program: &'a Program,
    /// The station's targets by id (a move's lookup).
    targets: HashMap<TargetId, &'a station_model::scene::Target>,
    /// The tool a move names when it names none: the robot's tool, else
    /// `tool0`.
    tool: &'a str,
}

impl<'a> Writer<'a> {
    fn new(station: &'a Station, program: &'a Program, tool: &'a str) -> Self {
        Self {
            station,
            program,
            targets: station.targets().iter().map(|t| (t.id, t)).collect(),
            tool,
        }
    }

    /// A row's target.
    fn target(&self, id: TargetId) -> Result<&'a station_model::scene::Target, ProgramError> {
        self.targets
            .get(&id)
            .copied()
            .ok_or(ProgramError::UnknownTarget)
    }

    /// [`canonical_decl`].
    fn decl(
        &self,
        robot: Option<&RobotInstance>,
        key: &DeclKey,
        confs: &BTreeMap<TargetId, [i32; 4]>,
    ) -> Result<String, ProgramError> {
        match key {
            DeclKey::Tool => {
                let Some(tool) = robot.and_then(|r| r.tool.as_ref()) else {
                    return Err(ProgramError::BadTool("the robot has no tool".to_owned()));
                };
                if let Some(why) = tool.problem() {
                    return Err(ProgramError::BadTool(why));
                }
                Ok(tool.rapid_decl())
            }
            DeclKey::Speed(name) => {
                let Some((name, def)) = self.program.speed(name) else {
                    return Err(ProgramError::BadSpeed(format!(
                        "the program declares no speed called '{name}'"
                    )));
                };
                check_ident(name)?;
                Ok(format!(
                    "CONST speeddata {name} := {};",
                    speed_literal(def)?
                ))
            }
            DeclKey::WorkObject(id) => {
                let Some(obj) = self.station.object(*id) else {
                    return Err(ProgramError::UnknownTarget);
                };
                check_ident(&obj.name)?;
                let pose = self.station.world_pose(*id).unwrap_or(Pose::IDENTITY);
                Ok(format!(
                    "TASK PERS wobjdata {} := [FALSE, TRUE, \"\", {}, [[0, 0, 0], [1, 0, 0, 0]]];",
                    obj.name,
                    fmt_pose(pose)
                ))
            }
            DeclKey::Target(id) => {
                let t = self.target(*id)?;
                check_ident(&t.name)?;
                let conf = confs.get(id).copied().unwrap_or([0, 0, 0, 0]);
                Ok(format!(
                    "CONST robtarget {} := [{}, {}, [{}, {}, {}, {}], {NO_EXTAX}];",
                    t.name,
                    fmt_pos(t.pose.translation),
                    fmt_orient(t.pose.rotation),
                    conf[0],
                    conf[1],
                    conf[2],
                    conf[3],
                ))
            }
        }
    }

    /// The targets and work-object frames the rows use, in first-use order,
    /// each once. A MoveC circle point is collected before its destination,
    /// matching the instruction's argument order.
    fn uses(&self) -> Result<Uses, ProgramError> {
        let mut uses = Uses {
            frames: Vec::new(),
            targets: Vec::new(),
            robot_tool: false,
        };
        let mut seen_targets: HashSet<TargetId> = HashSet::new();
        let mut seen_frames: HashSet<ObjectId> = HashSet::new();
        for row in self.program.all_rows() {
            uses.robot_tool |= row
                .tool
                .as_deref()
                .is_none_or(|t| t.eq_ignore_ascii_case(self.tool));
            let to = self.target(row.target);
            let via = match row.kind {
                MoveKind::Circular { via } => Some(self.target(via)?),
                MoveKind::Joint | MoveKind::Linear => None,
            };
            let to = to?;
            for t in via.into_iter().chain([to]) {
                if seen_targets.insert(t.id) {
                    uses.targets.push(t.id);
                }
                if let Some(frame) = t.frame
                    && seen_frames.insert(frame)
                {
                    uses.frames.push(frame);
                }
            }
            // A MoveC writes one \WObj for both its robtargets (§1.145), so
            // the circle point and the destination must share a work object.
            if let Some(via) = via
                && via.frame != to.frame
            {
                return Err(ProgramError::CircleFrameMismatch {
                    via: via.name.clone(),
                    to: to.name.clone(),
                });
            }
        }
        Ok(uses)
    }

    /// One routine: its first line, its data, its moves, calls and
    /// statements in order, its BACKWARD, ERROR and UNDO sections (the
    /// order the parser reads them in), its last line. A trap routine is
    /// written without a parameter list.
    fn routine(&self, out: &mut String, path: &ProgramPath) -> Result<(), ProgramError> {
        let (word, params, end) = match path.kind {
            PathKind::Proc => ("PROC ", "()\n", "    ENDPROC\n"),
            PathKind::Trap => ("TRAP ", "\n", "    ENDTRAP\n"),
        };
        out.push_str("\n    ");
        if path.local {
            out.push_str("LOCAL ");
        }
        out.push_str(word);
        out.push_str(&path.name);
        out.push_str(params);
        for local in &path.locals {
            push_carried(out, local, BODY_INDENT, false);
        }
        for step in path.order() {
            match step {
                StepRef::Move(k) => {
                    if let Some(row) = path.rows.get(k) {
                        self.row(out, row)?;
                    }
                }
                StepRef::Call(c) => {
                    let Some(call) = path.calls.get(c) else {
                        continue;
                    };
                    // Written with the callee's own spelling.
                    let callee = self
                        .program
                        .path_index(&call.path)
                        .and_then(|i| self.program.paths.get(i))
                        .ok_or_else(|| ProgramError::UnknownPath(call.path.clone()))?;
                    out.push_str(BODY_INDENT);
                    out.push_str(&callee.name);
                    out.push_str(";\n");
                }
                StepRef::Instr(i) => {
                    if let Some(ins) = path.instructions.get(i) {
                        push_carried(out, &ins.text, BODY_INDENT, true);
                    }
                }
            }
        }
        if let Some(steps) = &path.backward {
            out.push_str("    BACKWARD\n");
            for step in steps {
                push_carried(out, step, BODY_INDENT, true);
            }
        }
        if let Some(handler) = &path.error {
            out.push_str("    ERROR");
            if !handler.errors.is_empty() {
                out.push_str(" (");
                out.push_str(&handler.errors.join(", "));
                out.push(')');
            }
            out.push('\n');
            for step in &handler.steps {
                push_carried(out, step, BODY_INDENT, true);
            }
        }
        if let Some(steps) = &path.undo {
            out.push_str("    UNDO\n");
            for step in steps {
                push_carried(out, step, BODY_INDENT, true);
            }
        }
        out.push_str(end);
        Ok(())
    }

    /// One move instruction line: the required arguments in the
    /// instruction's order (MoveC: CirPoint, ToPoint, Speed, Zone, Tool,
    /// §1.145; MoveJ and MoveL without the circle point), each optional
    /// argument where the code wrote it, `\WObj` for the target's work
    /// object (or an explicit `wobj0`) after the tool, and the line's
    /// comment.
    fn row(&self, out: &mut String, row: &ProgramRow) -> Result<(), ProgramError> {
        let to = self.target(row.target)?;
        let (word, via) = match row.kind {
            MoveKind::Joint => ("MoveJ ", None),
            MoveKind::Linear => ("MoveL ", None),
            MoveKind::Circular { via } => ("MoveC ", Some(self.target(via)?)),
        };
        let tool = row.tool.as_deref().unwrap_or(self.tool);
        let required = via.map(|v| v.name.as_str()).into_iter().chain([
            to.name.as_str(),
            row.speed.as_str(),
            row.zone.as_str(),
            tool,
        ]);
        let count = if via.is_some() { 5 } else { 4 };
        out.push_str(BODY_INDENT);
        out.push_str(word);
        // What stands before the first required argument (`\Conc`).
        let mut leading = false;
        for text in extras_at(row, |e| e.after == 0) {
            if leading {
                out.push(' ');
            }
            out.push_str(text);
            leading = true;
        }
        if leading {
            out.push_str(", ");
        }
        for (k, argument) in required.enumerate() {
            if k > 0 {
                out.push_str(", ");
            }
            out.push_str(argument);
            let place = k + 1;
            if place < count {
                for text in extras_at(row, move |e| usize::from(e.after) == place) {
                    out.push(' ');
                    out.push_str(text);
                }
            }
        }
        // After the tool: what the code wrote before \WObj, \WObj, the rest.
        let tail = |after_wobj: bool| {
            extras_at(row, move |e| {
                usize::from(e.after) >= count && e.after_wobj == after_wobj
            })
        };
        for text in tail(false) {
            out.push(' ');
            out.push_str(text);
        }
        match to.frame.and_then(|f| self.station.object(f)) {
            Some(obj) => {
                out.push_str(" \\WObj:=");
                out.push_str(&obj.name);
            }
            None if row.wobj0 => out.push_str(" \\WObj:=wobj0"),
            None => {}
        }
        for text in tail(true) {
            out.push(' ');
            out.push_str(text);
        }
        out.push(';');
        if let Some(comment) = row.comment.as_deref().map(str::trim)
            && let Some(line) = comment.lines().next().filter(|l| !l.is_empty())
        {
            out.push_str(if line.starts_with('!') { " " } else { " ! " });
            out.push_str(line);
        }
        out.push('\n');
        Ok(())
    }
}

/// The optional arguments of a move that stand at one place, as written
/// (an empty one is nothing).
fn extras_at<'r>(
    row: &'r ProgramRow,
    at: impl Fn(&MoveExtra) -> bool + 'r,
) -> impl Iterator<Item = &'r str> + 'r {
    row.extras
        .iter()
        .filter(move |e| at(e))
        .map(|e| e.text.trim())
        .filter(|text| !text.is_empty())
}

/// One path as RAPID text (`PROC … ENDPROC`, or its trap routine), for
/// the clipboard: its data, its moves, calls and statements, its sections,
/// the tool the program uses.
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
    Writer::new(station, program, tool).routine(&mut out, path)?;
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
    // Moves name no path: any program serves.
    let program = Program::default();
    let writer = Writer::new(station, &program, tool);
    for row in rows {
        writer.row(&mut out, row)?;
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
                rows: vec![ProgramRow::new(
                    TargetId(u64::MAX),
                    MoveKind::Joint,
                    "v1000",
                    "fine",
                )],
                ..ProgramPath::new("Path_10")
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
                rows: vec![ProgramRow::new(
                    to,
                    MoveKind::Circular { via: free },
                    "v500",
                    "fine",
                )],
                ..ProgramPath::new("Path_10")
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
        second
            .rows
            .push(ProgramRow::new(t20, MoveKind::Joint, "v200", "fine"));
        second
            .rows
            .push(ProgramRow::new(t10, MoveKind::Linear, "v50", "z1"));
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
            PathStep::Move(ProgramRow::new(t20, MoveKind::Joint, "v1000", "z50")),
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
        state.program.paths[0].calls.push(PathCall::new(0, "Weave"));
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

    // ---- A whole module (docs/decisions.md, package M5-a2a) ----------------

    use rapid_core::ast::normalize::normalized;
    use rapid_core::ast::{Decl, Module, RoutineDecl, RoutineKind};

    /// The module a station writes.
    fn written(state: &AppState) -> String {
        generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap()
    }

    /// The syntax tree of a module's text without its positions; the text
    /// must parse for RobotWare 6.10.01.
    fn tree(text: &str) -> Module {
        let rw = Target::parse("6.10.01").unwrap();
        normalized(text, Some(&rw)).unwrap_or_else(|| panic!("the text does not parse:\n{text}"))
    }

    /// The text builds for RobotWare 6.10.01: parsed, checked and lowered
    /// without an error.
    fn builds(text: &str) {
        let built = build_source(text.to_owned(), "6.10.01").unwrap();
        assert!(built.is_clean(), "{:#?}\n{text}", built.diagnostics);
    }

    /// `text` holds `parts` one after the other, in this order.
    fn in_order(text: &str, parts: &[&str]) {
        let mut from = 0;
        for part in parts {
            let at = text[from..]
                .find(part)
                .unwrap_or_else(|| panic!("{part:?} is missing or out of order in:\n{text}"));
            from += at + part.len();
        }
    }

    /// The routine called `name` in a parsed module.
    fn routine<'a>(module: &'a Module, name: &str) -> &'a RoutineDecl {
        module
            .decls
            .iter()
            .find_map(|d| match d {
                Decl::Routine(r) if r.name.text == name => Some(r),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no routine {name}"))
    }

    /// The demo station with a tool on the robot and a speed of its own on
    /// the linear move.
    fn demo_with_tool_and_speed() -> AppState {
        let mut state = demo();
        state
            .set_robot_tool(Some(crate::robot::ToolDef::default()))
            .unwrap();
        state
            .program
            .speeds
            .insert("vSlow".to_owned(), SpeedDef::tcp(250));
        state.program.paths[0].rows[1].speed = "vSlow".to_owned();
        state
    }

    /// A pose on the plate with the tool pointing down, as the demo's
    /// targets have it.
    fn down(x: f64, y: f64) -> Pose {
        Pose {
            translation: DVec3::new(x, y, 0.0),
            rotation: DQuat::from_rotation_x(std::f64::consts::PI),
        }
    }

    /// Remember `text` as the declaration of `key`, with `lead` before it.
    fn remember_one(state: &mut AppState, key: DeclKey, text: &str, lead: &str) {
        remember(
            &state.station,
            state.robot.as_ref(),
            &mut state.program,
            vec![(key, text.to_owned(), lead.to_owned())],
        )
        .unwrap();
    }

    /// The generator as it was before a program could hold a whole module:
    /// its text, with the speeds read from their new type and the order of
    /// a path's steps written out as it was (calls at a place, then the
    /// instructions there, then the move). What
    /// [`a_program_without_new_fields_is_written_as_before`] holds the
    /// generator to.
    mod before {
        use super::super::*;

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
            let tool = robot.and_then(|r| r.tool.as_ref());
            if let Some(t) = tool {
                if let Some(why) = t.problem() {
                    return Err(ProgramError::BadTool(why));
                }
                out.push_str(&format!("    {}\n", t.rapid_decl()));
            }
            let tool_name = tool.map_or("tool0", |t| t.name.as_str());
            for (name, speed) in &program.speeds {
                if !program
                    .all_rows()
                    .any(|r| r.speed.eq_ignore_ascii_case(name))
                {
                    continue;
                }
                check_ident(name)?;
                out.push_str(&format!(
                    "    CONST speeddata {name} := {};\n",
                    speeddata_literal(speed.tcp_tenths)?
                ));
            }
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
            let confs = written_target_confs(station, robot, program);
            for id in &targets {
                let Some(t) = station.targets().iter().find(|t| t.id == *id) else {
                    return Err(ProgramError::UnknownTarget);
                };
                check_ident(&t.name)?;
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

        fn written_target_confs(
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

        fn push_path(
            out: &mut String,
            station: &Station,
            program: &Program,
            path: &ProgramPath,
            tool: &str,
        ) -> Result<(), ProgramError> {
            out.push_str(&format!("\n    PROC {}()\n", path.name));
            // The steps as a path ordered them: its calls at a place, then
            // its instructions there, then the move.
            let n = path.rows.len();
            for k in 0..=n {
                for call in path.calls.iter().filter(|c| c.at.min(n) == k) {
                    let callee = program
                        .path_index(&call.path)
                        .and_then(|i| program.paths.get(i))
                        .ok_or_else(|| ProgramError::UnknownPath(call.path.clone()))?;
                    out.push_str(&format!("        {};\n", callee.name));
                }
                for ins in path.instructions.iter().filter(|i| i.at.min(n) == k) {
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
                if let Some(row) = path.rows.get(k) {
                    push_row(out, station, row, tool)?;
                }
            }
            out.push_str("    ENDPROC\n");
            Ok(())
        }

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
                    let Some(v) = station.targets().iter().find(|t| t.id == via) else {
                        return Err(ProgramError::UnknownTarget);
                    };
                    out.push_str(&format!("        MoveC {}, {tail}\n", v.name));
                }
            }
            Ok(())
        }
    }

    /// Leave the program what Code to station took of a module before it
    /// took whole modules (package M5-a3): each procedure's moves and its
    /// calls of paths, a generated `main` calling the paths the code's main
    /// called, nothing carried as written.
    fn rows_only(state: &mut AppState) {
        let p = &mut state.program;
        p.paths.retain(|x| x.kind == PathKind::Proc);
        for path in &mut p.paths {
            let steps = path
                .steps()
                .into_iter()
                .filter_map(|s| match s {
                    PathStep::Move(row) => Some(PathStep::Move(ProgramRow::new(
                        row.target, row.kind, &row.speed, &row.zone,
                    ))),
                    PathStep::Call(name) => Some(PathStep::Call(name)),
                    PathStep::Instr(_) => None,
                })
                .collect();
            path.set_steps(steps);
            path.local = false;
            path.locals.clear();
            path.error = None;
            path.backward = None;
            path.undo = None;
        }
        p.main = MainDef::Generated;
        p.doc = ModuleDoc::default();
        for speed in p.speeds.values_mut() {
            speed.rest = None;
        }
    }

    /// A station with everything a program held before: a tool, speeds of
    /// its own (one no move uses), two work objects and a target in none,
    /// several paths (one main does not call, one empty), calls and
    /// instructions at the start, between moves, at the end and past it,
    /// instructions with and without their `;` and a comment line.
    fn busy_station() -> AppState {
        let mut state = with_call();
        state
            .set_robot_tool(Some(crate::robot::ToolDef::default()))
            .unwrap();
        state
            .program
            .speeds
            .insert("vSlow".to_owned(), SpeedDef::tcp(255));
        state
            .program
            .speeds
            .insert("vNever".to_owned(), SpeedDef::tcp(10));
        state.program.paths[0].rows[1].speed = "vslow".to_owned();
        let (second, _) = state
            .add_work_object(Pose::from_translation(DVec3::new(1450.0, 120.0, 730.0)))
            .unwrap();
        let in_second = state
            .station
            .add_target("Far_10", down(40.0, 30.0), Some(second));
        let free = state.station.add_target(
            "Free_10",
            Pose::from_translation(DVec3::new(1500.0, 0.0, 900.0)),
            None,
        );
        let free_via = state.station.add_target(
            "Free_20",
            Pose::from_translation(DVec3::new(1520.0, 30.0, 900.0)),
            None,
        );
        let mut mixed = ProgramPath::new("Mixed");
        mixed.rows = vec![
            ProgramRow::new(in_second, MoveKind::Joint, "v500", "z10"),
            ProgramRow::new(free, MoveKind::Linear, "v200", "fine"),
            ProgramRow::new(free, MoveKind::Circular { via: free_via }, "v100", "z1"),
        ];
        for (at, text) in [
            (0, "SetDO doA, 1;"),
            (0, "WaitTime 0.5"),
            (1, "! between the moves"),
            (1, "  TPWrite \"half way\"  "),
            (3, "Reset doA;"),
            (99, "WaitDI diB, 1"),
            (2, ""),
        ] {
            mixed.instructions.push(PathInstruction {
                at,
                text: text.to_owned(),
            });
        }
        for (at, path) in [
            (0, "path_10"),
            (1, "Path_10"),
            (3, "Path_10"),
            (7, "PATH_10"),
        ] {
            mixed.calls.push(PathCall::new(at, path));
        }
        state.program.paths.push(mixed);
        let mut spare = ProgramPath::new("Spare_10");
        spare.in_main = false;
        state.program.paths.push(spare);
        state
    }

    #[test]
    fn a_program_without_new_fields_is_written_as_before() {
        let both = |label: &str, state: &AppState| {
            let (station, robot, program) = (&state.station, state.robot.as_ref(), &state.program);
            assert!(!program.uses_lossless_fields(), "{label}");
            let old = before::generate_source(station, robot, program);
            let new = generate_source(station, robot, program);
            assert_eq!(new, old, "{label}");
            old
        };
        // Stations that are written: byte for byte the text they always
        // gave.
        let new_station = AppState::new_station(&crate::modeling::NewStation::default()).unwrap();
        let mut plasmacut = crate::samples::plasmacut_01().unwrap();
        rows_only(&mut plasmacut);
        for (label, state, moves) in [
            ("the demo", demo(), 3),
            ("a tool and a speed", demo_with_tool_and_speed(), 3),
            ("a call", with_call(), 4),
            ("everything", busy_station(), 7),
            ("PlasmaCut-01's rows", plasmacut, 24),
        ] {
            let text = both(label, &state).unwrap_or_else(|e| panic!("{label}: {e}"));
            assert_eq!(
                text.matches("        Move").count(),
                moves,
                "{label}:\n{text}"
            );
        }
        // The busy station is what it claims to be: the comparison saw
        // instructions given their `;`, a comment line left alone, calls
        // before the instructions at their place, the tool and one speed.
        let text = both("everything", &busy_station()).unwrap();
        in_order(
            &text,
            &[
                "    PERS tooldata tTool := ",
                "    CONST speeddata vSlow := [25.5, 500, 5000, 1000];\n",
                "\n    PROC Mixed()\n        Path_10;\n        SetDO doA, 1;\n        WaitTime 0.5;\n        MoveJ Far_10, ",
                "        Path_10;\n        ! between the moves\n        TPWrite \"half way\";\n        MoveL Free_10, v200, fine, tTool;\n",
                "        MoveC Free_20, Free_10, v100, z1, tTool;\n        Path_10;\n        Path_10;\n        Reset doA;\n        WaitDI diB, 1;\n    ENDPROC\n",
                "\n    PROC Spare_10()\n    ENDPROC\nENDMODULE\n",
            ],
        );
        assert!(!text.contains("vNever"), "{text}");
        builds(&text);
        // Stations that are refused: with the same reason.
        assert_eq!(both("no move yet", &new_station), Err(ProgramError::NoRows));
        let refused = |label: &str, change: &dyn Fn(&mut AppState)| {
            let mut state = busy_station();
            change(&mut state);
            both(label, &state).expect_err(label)
        };
        assert_eq!(
            refused("a row without its target", &|s| {
                s.program.paths[0].rows[0].target = TargetId(u64::MAX);
            }),
            ProgramError::UnknownTarget
        );
        assert!(matches!(
            refused("an arc through two work objects", &|s| {
                let via = s.target_by_name("Target_10").unwrap();
                s.program.paths[2].rows[2].kind = MoveKind::Circular { via };
            }),
            ProgramError::CircleFrameMismatch { .. }
        ));
        assert!(matches!(
            refused("a target that is no RAPID name", &|s| {
                let id = s.target_by_name("Far_10").unwrap();
                s.station.rename_target(id, "far 10");
            }),
            ProgramError::BadIdentifier(_)
        ));
        assert_eq!(
            refused("a call of no path", &|s| {
                s.program.paths[2].calls[1].path = "Gone".to_owned();
            }),
            ProgramError::UnknownPath("Gone".to_owned())
        );
        assert!(matches!(
            refused("a call that comes back", &|s| {
                s.program.paths[0].calls.push(PathCall::new(0, "Mixed"));
            }),
            ProgramError::RecursiveCall(_)
        ));
        assert!(matches!(
            refused("a speed of nothing", &|s| {
                s.program
                    .speeds
                    .insert("vSlow".to_owned(), SpeedDef::tcp(0));
            }),
            ProgramError::BadSpeed(_)
        ));
        assert!(matches!(
            refused("a tool without mass", &|s| {
                if let Some(tool) = s.robot.as_mut().and_then(|r| r.tool.as_mut()) {
                    tool.mass_kg = 0.0;
                }
            }),
            ProgramError::BadTool(_)
        ));
        assert!(matches!(
            refused("two paths of one name", &|s| {
                s.program.paths[3].name = "mixed".to_owned();
            }),
            ProgramError::DuplicatePath(_)
        ));
        assert!(matches!(
            refused("a module that is no RAPID name", &|s| {
                s.program.module_name = "My Module".to_owned();
            }),
            ProgramError::BadIdentifier(_)
        ));
    }

    #[test]
    fn calls_stand_where_they_were_put_among_instructions() {
        let state = demo();
        let rows = state.program.paths[0].rows.clone();
        let call = |name: &str| PathStep::Call(name.to_owned());
        let instr = |text: &str| PathStep::Instr(text.to_owned());
        // No move between them: each call keeps its place.
        let mut path = ProgramPath::new("P");
        let steps = vec![
            instr("CONNECT i WITH t;"),
            call("X"),
            instr("Reset do1;"),
            call("Y"),
            call("Z"),
            instr("IDelete i;"),
        ];
        path.set_steps(steps.clone());
        assert_eq!(path.steps(), steps);
        let after: Vec<usize> = path.calls.iter().map(|c| c.after).collect();
        assert_eq!(after, [1, 2, 2]);
        assert!(!path.is_plain(), "a call after an instruction is new");
        // A call that says nothing stands before the instructions, where a
        // call always stood.
        for c in &mut path.calls {
            c.after = 0;
        }
        assert!(path.is_plain());
        assert_eq!(
            path.steps(),
            vec![
                call("X"),
                call("Y"),
                call("Z"),
                instr("CONNECT i WITH t;"),
                instr("Reset do1;"),
                instr("IDelete i;"),
            ]
        );
        // Between moves, and when the move between two places goes.
        let mut path = ProgramPath::new("P");
        path.set_steps(vec![
            instr("A;"),
            PathStep::Move(rows[0].clone()),
            call("X"),
            instr("B;"),
            call("Y"),
            PathStep::Move(rows[1].clone()),
            instr("C;"),
        ]);
        assert_eq!(path.remove_row(0), Some(rows[0].clone()));
        assert_eq!(
            path.steps(),
            vec![
                instr("A;"),
                call("X"),
                instr("B;"),
                call("Y"),
                PathStep::Move(rows[1].clone()),
                instr("C;"),
            ]
        );
        assert_eq!(path.remove_row(5), None);
        // Removing a call leaves the others where they are.
        path.calls.retain(|c| c.path != "X");
        assert_eq!(
            path.steps(),
            vec![
                instr("A;"),
                instr("B;"),
                call("Y"),
                PathStep::Move(rows[1].clone()),
                instr("C;"),
            ]
        );
    }

    #[test]
    fn reversing_keeps_what_belongs_to_a_stretch_and_to_a_target() {
        let state = demo();
        let ids = |n: &str| state.target_by_name(n).unwrap();
        let extra = |after: u8, after_wobj: bool, text: &str| MoveExtra {
            after,
            after_wobj,
            text: text.to_owned(),
        };
        // J T10 · L T20 · L T40, each with arguments of its own.
        let mut first = ProgramRow::new(ids("Target_10"), MoveKind::Joint, "v1000", "z50");
        first.extras = vec![extra(0, false, "\\Conc"), extra(3, false, "\\Z:=40")];
        first.comment = Some("! start".to_owned());
        let mut second = ProgramRow::new(ids("Target_20"), MoveKind::Linear, "v500", "z10");
        second.tool = Some("tGun".to_owned());
        second.extras = vec![
            extra(2, false, "\\V:=450"),
            extra(4, true, "\\TLoad:=load0"),
        ];
        let mut third = ProgramRow::new(
            ids("Target_40"),
            MoveKind::Circular {
                via: ids("Target_30"),
            },
            "v200",
            "fine",
        );
        third.extras = vec![
            extra(3, false, "\\T:=4"),
            extra(4, false, "\\Inpos:=inpos20"),
        ];
        third.wobj0 = true;
        let mut path = ProgramPath::new("P");
        path.set_steps(vec![
            PathStep::Move(first.clone()),
            PathStep::Instr("Set do1;".to_owned()),
            PathStep::Call("X".to_owned()),
            PathStep::Move(second.clone()),
            PathStep::Move(third.clone()),
        ]);
        let original = path.clone();
        path.reverse();
        // Targets the other way round, each with its zone, the arguments
        // written after its zone, its comment and its explicit wobj0.
        let rows = &path.rows;
        assert_eq!(
            rows.iter().map(|r| r.target).collect::<Vec<_>>(),
            [ids("Target_40"), ids("Target_20"), ids("Target_10")]
        );
        assert_eq!(
            rows.iter().map(|r| r.zone.as_str()).collect::<Vec<_>>(),
            ["fine", "z10", "z50"]
        );
        assert!(rows[0].wobj0 && !rows[1].wobj0);
        assert_eq!(rows[2].comment.as_deref(), Some("! start"));
        // The first move takes the first row's stretch (a joint move with
        // \Conc) and the last target's zone argument, moved from after a
        // MoveC's zone (4) to after a MoveJ's (3).
        assert_eq!(rows[0].kind, MoveKind::Joint);
        assert_eq!(
            rows[0].extras,
            vec![
                extra(0, false, "\\Conc"),
                extra(3, false, "\\Inpos:=inpos20")
            ]
        );
        // The arc is run backwards with its own speed argument; the linear
        // stretch keeps its tool, its \V and its \TLoad, and ends at the
        // first target with that target's \Z.
        assert_eq!(
            rows[1].kind,
            MoveKind::Circular {
                via: ids("Target_30")
            }
        );
        assert_eq!(rows[1].extras, vec![extra(3, false, "\\T:=4")]);
        assert_eq!(rows[1].tool, None);
        assert_eq!(rows[2].kind, MoveKind::Linear);
        assert_eq!(rows[2].tool.as_deref(), Some("tGun"));
        assert_eq!(
            rows[2].extras,
            vec![
                extra(2, false, "\\V:=450"),
                extra(3, false, "\\Z:=40"),
                extra(4, true, "\\TLoad:=load0")
            ]
        );
        // What ran at the first target runs there again, the other way
        // round: the call, then the instruction.
        assert_eq!(
            path.steps()[3..],
            [
                PathStep::Call("X".to_owned()),
                PathStep::Instr("Set do1;".to_owned())
            ]
        );
        // Twice is the original.
        path.reverse();
        assert_eq!(path, original);
    }

    #[test]
    fn canonical_order_puts_module_data_after_targets() {
        let mut state = demo_with_tool_and_speed();
        let plain = written(&state);
        state
            .program
            .doc
            .layout
            .push(LayoutItem::Code("VAR num nArcRetries := 0;".to_owned()));
        assert!(state.program.doc.keeps_generator_order());
        let text = written(&state);
        in_order(
            &text,
            &[
                "MODULE MainModule\n",
                "    PERS tooldata tTool := ",
                "    CONST speeddata vSlow := [25, 500, 5000, 1000];\n",
                "    TASK PERS wobjdata wobj_plate := ",
                "    CONST robtarget Target_10 := ",
                "    CONST robtarget Target_20 := ",
                "    CONST robtarget Target_30 := ",
                "    CONST robtarget Target_40 := ",
                "    VAR num nArcRetries := 0;\n",
                "\n    PROC main()\n        Path_10;\n    ENDPROC\n",
                "\n    PROC Path_10()\n",
                "ENDMODULE\n",
            ],
        );
        builds(&text);
        // Apart from the data it is the module the station wrote before.
        assert_eq!(text.replace("    VAR num nArcRetries := 0;\n", ""), plain);
    }

    #[test]
    fn generate_follows_layout_and_appends_new_items() {
        let mut state = demo_with_tool_and_speed();
        let t10 = state.target_by_name("Target_10").unwrap();
        let t20 = state.target_by_name("Target_20").unwrap();
        let wobj = state.object_by_name("wobj_plate").unwrap();
        let spare = state
            .station
            .add_target("Spare", down(10.0, 10.0), Some(wobj));
        // A second path in a second work object: all new to the layout.
        let (wobj_b, wobj_b_name) = state
            .add_work_object(Pose::from_translation(DVec3::new(1450.0, 120.0, 730.0)))
            .unwrap();
        let t_b = state
            .station
            .add_target("T_b", down(40.0, 30.0), Some(wobj_b));
        let second = state.add_named_path("Path_20").unwrap();
        assert!(state.add_move(second, t_b, MoveKind::Joint));
        // The order some code had: its data first, two targets the other
        // way round, a target no move uses, the work object after them, the
        // path before main; and things that are gone since.
        state.program.doc.layout = vec![
            LayoutItem::Code("! counts the parts\nVAR num nCount := 0;".to_owned()),
            LayoutItem::Target(t20),
            LayoutItem::Speed("vGone".to_owned()),
            LayoutItem::Target(TargetId(u64::MAX)),
            LayoutItem::Target(t10),
            LayoutItem::Target(spare),
            LayoutItem::WorkObject(wobj),
            LayoutItem::WorkObject(ObjectId(u64::MAX)),
            LayoutItem::Path("Gone_10".to_owned()),
            LayoutItem::Path("path_10".to_owned()),
            LayoutItem::Main,
            LayoutItem::Target(t20),
        ];
        assert!(!state.program.doc.keeps_generator_order());
        let text = written(&state);
        in_order(
            &text,
            &[
                "MODULE MainModule\n",
                // New: the tool first.
                "    PERS tooldata tTool := ",
                "    ! counts the parts\n    VAR num nCount := 0;\n",
                // New: the speed and the work object before the first target.
                "    CONST speeddata vSlow := ",
                &format!("    TASK PERS wobjdata {wobj_b_name} := "),
                // The layout's targets in its order, the unused one too.
                "    CONST robtarget Target_20 := ",
                "    CONST robtarget Target_10 := ",
                "    CONST robtarget Spare := ",
                // New: the targets moves use, after the last target, in the
                // order moves first use them.
                "    CONST robtarget Target_30 := ",
                "    CONST robtarget Target_40 := ",
                "    CONST robtarget T_b := ",
                "    TASK PERS wobjdata wobj_plate := ",
                "\n    PROC Path_10()\n",
                "\n    PROC main()\n        Path_10;\n        Path_20;\n    ENDPROC\n",
                // New: the path at the end.
                "\n    PROC Path_20()\n",
                "ENDMODULE\n",
            ],
        );
        // Each thing once, nothing of what is gone.
        assert_eq!(text.matches("robtarget Target_20").count(), 1, "{text}");
        assert!(
            !text.contains("vGone") && !text.contains("Gone_10"),
            "{text}"
        );
        builds(&text);
        // A layout of nothing but routines: new data goes before the first
        // of them, a new main too.
        state.program.doc.layout = vec![
            LayoutItem::Code("FUNC num twice(num x)\n    RETURN 2 * x;\nENDFUNC".to_owned()),
            LayoutItem::Path("Path_20".to_owned()),
        ];
        let text = written(&state);
        in_order(
            &text,
            &[
                "    PERS tooldata tTool := ",
                "    CONST speeddata vSlow := ",
                "    TASK PERS wobjdata wobj_plate := ",
                "    CONST robtarget Target_10 := ",
                "    CONST robtarget T_b := ",
                "\n    PROC main()\n",
                "\n    FUNC num twice(num x)\n        RETURN 2 * x;\n    ENDFUNC\n",
                "\n    PROC Path_20()\n",
                "\n    PROC Path_10()\n",
                "ENDMODULE\n",
            ],
        );
        builds(&text);
        // RAPID wants type definitions first, then data, then routines (the
        // check refuses another order): what is new stands after the type
        // definitions a module starts with, in a layout and in the
        // generator's own order.
        let record = LayoutItem::Code("RECORD pair\n    num a;\n    num b;\nENDRECORD".to_owned());
        let data = LayoutItem::Code("VAR pair nPair;".to_owned());
        for layout in [
            vec![record.clone(), data.clone(), LayoutItem::Main],
            vec![record, data],
        ] {
            state.program.doc.layout = layout;
            let text = written(&state);
            in_order(
                &text,
                &[
                    "MODULE MainModule\n    RECORD pair\n        num a;\n        num b;\n    ENDRECORD\n    PERS tooldata tTool := ",
                    "    CONST robtarget T_b := ",
                    "\n    PROC main()\n",
                ],
            );
            assert!(text.contains("    VAR pair nPair;\n"), "{text}");
            builds(&text);
        }
    }

    #[test]
    fn remembered_declaration_written_verbatim_until_changed() {
        let mut state = demo_with_tool_and_speed();
        let t10 = state.target_by_name("Target_10").unwrap();
        let t20 = state.target_by_name("Target_20").unwrap();
        let wobj = state.object_by_name("wobj_plate").unwrap();
        let before = written(&state);
        // The declarations as some code wrote them: no spaces, numbers
        // spelled another way, another storage class.
        let texts = [
            (
                DeclKey::Target(t10),
                "CONST robtarget Target_10:=[[50.0,50,0],[0,1,0,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];",
            ),
            (
                DeclKey::WorkObject(wobj),
                "PERS wobjdata wobj_plate:=[FALSE,TRUE,\"\",[[1450,-100,730],[1,0,0,0]],[[0,0,0],[1,0,0,0]]];",
            ),
            (
                DeclKey::Tool,
                "PERS tooldata tTool:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];",
            ),
            (
                DeclKey::Speed("vSlow".to_owned()),
                "CONST speeddata vSlow:=[25,500,5000,1000];",
            ),
        ];
        let line = |k: usize| format!("    {}\n", texts[k].1);
        remember(
            &state.station,
            state.robot.as_ref(),
            &mut state.program,
            texts
                .iter()
                .map(|(key, text)| (key.clone(), format!("  {text}\r\n"), String::new()))
                .collect(),
        )
        .unwrap();
        let text = written(&state);
        for k in 0..texts.len() {
            assert!(text.contains(&line(k)), "{k}:\n{text}");
        }
        // Only those four lines differ from the generator's own text.
        let changed = text
            .lines()
            .zip(before.lines())
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!((changed, text.lines().count()), (4, before.lines().count()));
        builds(&text);
        // Another target moves: this one's text stays as it was written.
        state.station.set_target_pose(t20, down(255.0, 150.0));
        let text = written(&state);
        assert!(text.contains(&line(0)), "{text}");
        assert!(text.contains("CONST robtarget Target_20 := [[255, 150, 0]"));
        // The target itself moves: the generator's text, for it alone.
        let was = state
            .station
            .set_target_pose(t10, down(60.0, 50.0))
            .unwrap();
        let text = written(&state);
        assert!(!text.contains("Target_10:="), "{text}");
        assert!(
            text.contains("    CONST robtarget Target_10 := [[60, 50, 0], [0, 1, 0, 0], ["),
            "{text}"
        );
        for k in 1..texts.len() {
            assert!(text.contains(&line(k)), "{k}:\n{text}");
        }
        // Back where it was: as written again.
        state.station.set_target_pose(t10, was);
        assert!(written(&state).contains(&line(0)));
        // The same for a speed, the tool and a work object.
        state
            .program
            .speeds
            .insert("vSlow".to_owned(), SpeedDef::tcp(300));
        if let Some(tool) = state.robot.as_mut().and_then(|r| r.tool.as_mut()) {
            tool.mass_kg = 4.5;
        }
        if let Some(obj) = state.station.object_mut(wobj) {
            obj.local_pose.translation.z += 5.0;
        }
        let text = written(&state);
        in_order(
            &text,
            &[
                "    PERS tooldata tTool := [TRUE, [[0, 0, 300], [1, 0, 0, 0]], [4.5, ",
                "    CONST speeddata vSlow := [30, 500, 5000, 1000];\n",
                "    PERS wobjdata wobj_plate := [FALSE, TRUE, \"\", [[1450, -100, 735], ",
                &line(0),
            ],
        );
    }

    #[test]
    fn edited_target_rewritten_keeping_pers_storage() {
        let mut state = demo();
        let id = |n: &str| state.target_by_name(n).unwrap();
        let (t10, t20, t30) = (id("Target_10"), id("Target_20"), id("Target_30"));
        let wobj = state.object_by_name("wobj_plate").unwrap();
        let value = "[[1,2,3],[0,1,0,0],[0,0,0,0],[9E9,9E9,9E9,9E9,9E9,9E9]]";
        remember(
            &state.station,
            state.robot.as_ref(),
            &mut state.program,
            vec![
                (
                    DeclKey::Target(t10),
                    format!("LOCAL PERS robtarget Target_10:={value};"),
                    String::new(),
                ),
                (
                    DeclKey::Target(t20),
                    format!("task   pers robtarget Target_20:={value};"),
                    String::new(),
                ),
                (
                    DeclKey::Target(t30),
                    format!("VAR robtarget Target_30:={value};"),
                    String::new(),
                ),
                (
                    DeclKey::WorkObject(wobj),
                    "PERS wobjdata wobj_plate:=[FALSE,TRUE,\"\",[[0,0,0],[1,0,0,0]],[[0,0,0],[1,0,0,0]]];"
                        .to_owned(),
                    String::new(),
                ),
            ],
        )
        .unwrap();
        // Unchanged: as written, storage class and all.
        let text = written(&state);
        assert!(text.contains(&format!("    LOCAL PERS robtarget Target_10:={value};\n")));
        // Every one of them changes in the station.
        state.station.set_target_pose(t10, down(60.0, 50.0));
        state.station.set_target_pose(t20, down(255.0, 150.0));
        state.station.set_target_pose(t30, down(205.0, 100.0));
        if let Some(obj) = state.station.object_mut(wobj) {
            obj.local_pose.translation.x += 10.0;
        }
        let text = written(&state);
        in_order(
            &text,
            &[
                // The generator writes TASK PERS for a work object and
                // CONST for a target; these keep what the code had.
                "    PERS wobjdata wobj_plate := [FALSE, TRUE, \"\", [[1460, -100, 730], [1, 0, 0, 0]], [[0, 0, 0], [1, 0, 0, 0]]];\n",
                "    LOCAL PERS robtarget Target_10 := [[60, 50, 0], [0, 1, 0, 0], [",
                "    task   pers robtarget Target_20 := [[255, 150, 0], [0, 1, 0, 0], [",
                "    VAR robtarget Target_30 := [[205, 100, 0], [0, 1, 0, 0], [",
                // A declaration nothing was remembered of: the generator's.
                "    CONST robtarget Target_40 := [[150, 150, 0], ",
            ],
        );
        assert!(
            !text.contains("TASK PERS wobjdata") && !text.contains(value),
            "{text}"
        );
        builds(&text);
    }

    #[test]
    fn edited_target_keeps_extax_and_lead_comment() {
        let mut state = demo();
        let t10 = state.target_by_name("Target_10").unwrap();
        let extax = "[100.5, 9E9,9E9,9E9, 9E9,9E9]";
        let decl = format!("CONST robtarget Target_10:=[[50,50,0],[0,1,0,0],[0,0,0,0],{extax}];");
        remember_one(
            &mut state,
            DeclKey::Target(t10),
            &decl,
            "  ! where the cut starts\r\n\r\n        ! (measured)\n",
        );
        let remembered = &state.program.doc.remembered[&DeclKey::Target(t10)];
        assert_eq!(remembered.extax.as_deref(), Some(extax));
        assert_eq!(
            remembered.lead,
            "! where the cut starts\n\n        ! (measured)"
        );
        let lead = "    ! where the cut starts\n    ! (measured)\n";
        // As written, with its comment lines before it.
        let text = written(&state);
        assert!(text.contains(&format!("{lead}    {decl}\n")), "{text}");
        // Edited: the generator's text, with the comment lines and the
        // external axes the code had; the other targets have none.
        state.station.set_target_pose(t10, down(60.0, 50.0));
        let text = written(&state);
        let at = text
            .find(lead)
            .unwrap_or_else(|| panic!("no lead in:\n{text}"));
        let line = text[at + lead.len()..].lines().next().unwrap();
        assert!(
            line.starts_with("    CONST robtarget Target_10 := [[60, 50, 0], [0, 1, 0, 0], ["),
            "{line}"
        );
        assert!(line.ends_with(&format!("], {extax}];")), "{line}");
        assert_eq!(text.matches(NO_EXTAX).count(), 3, "{text}");
        assert_eq!(text.matches("100.5").count(), 1, "{text}");
        builds(&text);
        // A value that is no aggregate of four has no fourth component.
        assert_eq!(fourth_component("CONST robtarget p := pOther;"), None);
        assert_eq!(
            fourth_component("CONST robtarget p := [[1,2,3],[1,0,0,0]];"),
            None
        );
        assert_eq!(
            fourth_component("PERS robtarget p{2} := [[1], [2], [3], [[4, 5], 6] ] ;"),
            Some("[[4, 5], 6]".to_owned())
        );
    }

    #[test]
    fn extras_written_in_source_order() {
        let mut state = demo();
        let extra = |after: u8, after_wobj: bool, text: &str| MoveExtra {
            after,
            after_wobj,
            text: text.to_owned(),
        };
        let free = state.station.add_target(
            "Free_10",
            Pose::from_translation(DVec3::new(1500.0, 0.0, 900.0)),
            None,
        );
        let rows = &mut state.program.paths[0].rows;
        // MoveJ: before the point, after each required argument, and after
        // the tool on both sides of \WObj.
        rows[0].extras = vec![
            extra(0, false, "\\Conc"),
            extra(1, false, "\\ID:=10"),
            extra(2, false, " \\V:=1200 "),
            extra(3, false, "\\Z:=45"),
            extra(3, false, "\\Inpos:=inpos20"),
            extra(4, false, "\\Corr"),
            extra(4, true, "\\TLoad:=load0"),
        ];
        // MoveL: another tool, a comment at the end of the line.
        rows[1].tool = Some("tGun".to_owned());
        rows[1].comment = Some("across the plate".to_owned());
        // MoveC: one required argument more before each place.
        rows[2].extras = vec![
            extra(2, false, "\\ID:=20"),
            extra(3, false, "\\T:=5"),
            extra(5, true, "\\TLoad:=load0"),
            extra(9, true, ""),
        ];
        // A target in no work object: \WObj only when the code wrote wobj0.
        let mut plain = ProgramRow::new(free, MoveKind::Linear, "v200", "fine");
        rows.push(plain.clone());
        plain.wobj0 = true;
        plain.comment = Some("! back\nnever written".to_owned());
        rows.push(plain);
        state.program.doc.layout = vec![LayoutItem::Code(
            "PERS tooldata tGun := [TRUE, [[0, 0, 200], [1, 0, 0, 0]], [2, [0, 0, 80], [1, 0, 0, 0], 0, 0, 0]];"
                .to_owned(),
        )];
        let text = written(&state);
        in_order(
            &text,
            &[
                "        MoveJ \\Conc, Target_10 \\ID:=10, v1000 \\V:=1200, z50 \\Z:=45 \\Inpos:=inpos20, tool0 \\Corr \\WObj:=wobj_plate \\TLoad:=load0;\n",
                "        MoveL Target_20, v500, z10, tGun \\WObj:=wobj_plate; ! across the plate\n",
                "        MoveC Target_30, Target_40 \\ID:=20, v500 \\T:=5, fine, tool0 \\WObj:=wobj_plate \\TLoad:=load0;\n",
                "        MoveL Free_10, v200, fine, tool0;\n",
                "        MoveL Free_10, v200, fine, tool0 \\WObj:=wobj0; ! back\n",
                "    ENDPROC\n",
            ],
        );
        // The arguments are where they were put: the tree holds them in
        // this order, as switches between the required arguments.
        use rapid_core::ast::{Arg, Stmt};
        let module = tree(&text);
        let shape = |k: usize| -> String {
            let Stmt::Call { args, .. } = &routine(&module, "Path_10").body[k] else {
                panic!("statement {k} is no call");
            };
            args.iter()
                .map(|a| match a {
                    Arg::Positional(_) => "_".to_owned(),
                    Arg::Switch { name, .. } => name.text.clone(),
                    _ => "?".to_owned(),
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(shape(0), "Conc _ ID _ V _ Z Inpos _ Corr WObj TLoad");
        assert_eq!(shape(1), "_ _ _ _ WObj");
        assert_eq!(shape(2), "_ _ ID _ T _ _ WObj TLoad");
        assert_eq!(shape(4), "_ _ _ _ WObj");
        // The robot's tool is `tool0` here; a move that names its own tool
        // is written with that one, and the program needs both declared.
        assert!(state.program.uses_lossless_fields());
    }

    /// The demo station with a second path, a trap routine and a `main`
    /// that connects an interrupt, moves the robot itself, calls both paths
    /// with a statement between them and deletes the interrupt.
    fn with_explicit_main() -> AppState {
        let mut state = with_call();
        state.program.paths[1].in_main = true;
        let t10 = state.target_by_name("Target_10").unwrap();
        let mut trap = ProgramPath::new("trSensor");
        trap.kind = PathKind::Trap;
        trap.instructions.push(PathInstruction {
            at: 0,
            text: "IF NOT bExpect THEN\n    nSeen := nSeen + 1;\nENDIF".to_owned(),
        });
        state.program.paths.push(trap);
        let mut main = ProgramPath::main();
        main.locals.push("VAR num nRuns := 0;".to_owned());
        main.set_steps(vec![
            PathStep::Instr("CONNECT intSensor WITH trSensor;".to_owned()),
            PathStep::Instr("ISignalDI diPart, 1, intSensor;".to_owned()),
            PathStep::Move(ProgramRow::new(t10, MoveKind::Joint, "v1000", "fine")),
            PathStep::Call("Weave".to_owned()),
            PathStep::Instr("nRuns := nRuns + 1;".to_owned()),
            PathStep::Call("path_10".to_owned()),
            PathStep::Instr("IDelete intSensor;".to_owned()),
        ]);
        state.program.main = MainDef::Explicit(Box::new(main));
        state.program.doc.layout = vec![
            LayoutItem::Code("VAR intnum intSensor;".to_owned()),
            LayoutItem::Code("VAR bool bExpect := FALSE;".to_owned()),
            LayoutItem::Code("VAR num nSeen := 0;".to_owned()),
        ];
        state
    }

    #[test]
    fn explicit_main_keeps_its_statements() {
        let mut state = with_explicit_main();
        let text = written(&state);
        // Its data, its statements, its move and its calls where they
        // stand; each call with the callee's own spelling.
        assert!(
            text.contains(
                "\n    PROC main()\n\
                 \x20       VAR num nRuns := 0;\n\
                 \x20       CONNECT intSensor WITH trSensor;\n\
                 \x20       ISignalDI diPart, 1, intSensor;\n\
                 \x20       MoveJ Target_10, v1000, fine, tool0 \\WObj:=wobj_plate;\n\
                 \x20       Weave;\n\
                 \x20       nRuns := nRuns + 1;\n\
                 \x20       Path_10;\n\
                 \x20       IDelete intSensor;\n\
                 \x20   ENDPROC\n"
            ),
            "{text}"
        );
        assert_eq!(text.matches("PROC main()").count(), 1, "{text}");
        builds(&text);
        // The paths' marks say nothing now: main calls what it calls, in
        // its order.
        let p = &state.program;
        assert!(p.in_main(0) && p.in_main(1) && !p.in_main(2) && !p.in_main(9));
        assert_eq!(p.main_calls(), [1, 0]);
        assert_eq!(p.routines().count(), 4);
        assert_eq!(p.all_rows().count(), 5, "main's own move is a row");
        assert_eq!(
            p.routine(MAIN_ROUTINE).map(|r| r.name.as_str()),
            Some("main")
        );
        // The target main moves to is declared before the paths' (first
        // use), and its move is walked first: the run starts there.
        in_order(&text, &["robtarget Target_10 :=", "robtarget Target_20 :="]);
        let robot = state.robot.as_ref().unwrap();
        let sim = simulate(&state.station, robot, &state.program).unwrap();
        assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
        assert!(
            sim.report.log[1].contains("MoveJ Target_10"),
            "{:?}",
            sim.report.log
        );
        // Not called from main: main loses its call of it and nothing else.
        assert!(state.program.set_in_main(1, false));
        assert!(
            !state.program.set_in_main(1, false),
            "nothing more to remove"
        );
        let text = written(&state);
        assert!(!text.contains("        Weave;\n"), "{text}");
        assert!(text.contains(
            "        nRuns := nRuns + 1;\n        Path_10;\n        IDelete intSensor;\n"
        ));
        // Called again: a call at main's end.
        assert!(state.program.set_in_main(1, true));
        assert!(
            written(&state).contains("        IDelete intSensor;\n        Weave;\n    ENDPROC\n")
        );
        assert_eq!(state.program.main_calls_of(1), 1);
        // The trap routine is not called and main cannot be made to call
        // it (the checker refuses a call of one): nothing changes, and the
        // module still builds.
        let before = state.program.clone();
        assert_eq!(state.program.paths[2].kind, PathKind::Trap);
        assert!(!state.program.set_in_main(2, true));
        assert!(!state.program.set_in_main(2, false));
        assert_eq!(state.program, before);
        assert_eq!(state.program.main_calls_of(2), 0);
        let text = written(&state);
        assert!(!text.contains("        trSensor;\n"), "{text}");
        builds(&text);
        // A call of it that a file gave main can still be taken out.
        if let Some(main) = state.program.explicit_main_mut() {
            main.calls.push(PathCall::new(0, "TRSENSOR"));
        }
        assert!(state.program.in_main(2));
        assert!(state.program.set_in_main(2, false));
        assert_eq!(state.program, before);
        // A path that goes takes main's call of it along; a renamed one is
        // called by its new name.
        state.program.path_renamed("Weave", "Sweep");
        state.program.paths[1].name = "Sweep".to_owned();
        assert!(state.program.in_main(1));
        assert_eq!(
            state.program.remove_path(1).map(|p| p.name),
            Some("Sweep".to_owned())
        );
        let text = written(&state);
        assert!(!text.contains("Sweep") && !text.contains("Weave"), "{text}");
        builds(&text);
    }

    #[test]
    fn a_generated_main_made_explicit_is_written_the_same() {
        let mut state = busy_station();
        let before = written(&state);
        assert_eq!(state.program.main_calls(), [0, 2]);
        state.program.make_main_explicit();
        assert_eq!(
            state.program.explicit_main().map(ProgramPath::steps),
            Some(vec![
                PathStep::Call("Path_10".to_owned()),
                PathStep::Call("Mixed".to_owned())
            ])
        );
        assert_eq!(written(&state), before);
        assert!(state.program.uses_lossless_fields());
        // Again changes nothing; main can take a statement of its own now.
        let explicit = state.program.clone();
        state.program.make_main_explicit();
        assert_eq!(state.program, explicit);
        if let Some(main) = state.program.explicit_main_mut() {
            main.instructions.push(PathInstruction {
                at: 0,
                text: "TPWrite \"done\"".to_owned(),
            });
        }
        assert!(
            written(&state).contains("        Mixed;\n        TPWrite \"done\";\n    ENDPROC\n")
        );
        // An unknown path in main is named, as one in a path is.
        if let Some(main) = state.program.explicit_main_mut() {
            main.calls.push(PathCall::new(0, "Nowhere"));
        }
        assert_eq!(
            generate_source(&state.station, state.robot.as_ref(), &state.program),
            Err(ProgramError::UnknownPath("Nowhere".to_owned()))
        );
    }

    #[test]
    fn trap_and_handlers_written_in_kernel_order() {
        let mut state = demo();
        let path = &mut state.program.paths[0];
        path.local = true;
        path.locals = vec![
            "VAR num nTries := 0;".to_owned(),
            "  ! how often\r\n  VAR bool bDone;".to_owned(),
        ];
        path.instructions.push(PathInstruction {
            at: 99,
            text: "bDone := TRUE".to_owned(),
        });
        path.undo = Some(vec!["Reset doTorch".to_owned()]);
        path.error = Some(Handler {
            errors: vec!["ERR_WAIT_MAXTIME".to_owned(), "ERR_DIVZERO".to_owned()],
            steps: vec![
                "IF nTries < 2 THEN\n            nTries := nTries + 1;\n            RETRY;\n        ENDIF"
                    .to_owned(),
                "RAISE;".to_owned(),
            ],
        });
        path.backward = Some(vec![
            "MoveL Target_10, v100, fine, tool0 \\WObj:=wobj_plate;".to_owned(),
        ]);
        let text = written(&state);
        // Data, statements, then BACKWARD, ERROR and UNDO: the order the
        // parser reads a routine in, whatever order they were given in.
        assert!(
            text.contains(
                "\n    LOCAL PROC Path_10()\n\
                 \x20       VAR num nTries := 0;\n\
                 \x20       ! how often\n\
                 \x20       VAR bool bDone;\n\
                 \x20       MoveJ Target_10, v1000, z50, tool0 \\WObj:=wobj_plate;\n\
                 \x20       MoveL Target_20, v500, z10, tool0 \\WObj:=wobj_plate;\n\
                 \x20       MoveC Target_30, Target_40, v500, fine, tool0 \\WObj:=wobj_plate;\n\
                 \x20       bDone := TRUE;\n\
                 \x20   BACKWARD\n\
                 \x20       MoveL Target_10, v100, fine, tool0 \\WObj:=wobj_plate;\n\
                 \x20   ERROR (ERR_WAIT_MAXTIME, ERR_DIVZERO)\n\
                 \x20       IF nTries < 2 THEN\n\
                 \x20           nTries := nTries + 1;\n\
                 \x20           RETRY;\n\
                 \x20       ENDIF\n\
                 \x20       RAISE;\n\
                 \x20   UNDO\n\
                 \x20       Reset doTorch;\n\
                 \x20   ENDPROC\n"
            ),
            "{text}"
        );
        // The parser reads back what was put in.
        let module = tree(&text);
        let r = routine(&module, "Path_10");
        assert!(r.local && r.kind == RoutineKind::Proc);
        assert_eq!((r.locals.len(), r.body.len()), (2, 4));
        assert_eq!(r.backward.as_ref().map(Vec::len), Some(1));
        let (numbers, handler) = r.error.as_ref().unwrap();
        assert_eq!((numbers.len(), handler.len()), (2, 2));
        assert_eq!(r.undo.as_ref().map(Vec::len), Some(1));
        builds(&text);
        // A handler without a list, and sections that are there but empty.
        let path = &mut state.program.paths[0];
        path.error = Some(Handler::default());
        path.backward = Some(Vec::new());
        path.undo = None;
        let text = written(&state);
        assert!(
            text.contains("        bDone := TRUE;\n    BACKWARD\n    ERROR\n    ENDPROC\n"),
            "{text}"
        );
        let module = tree(&text);
        let r = routine(&module, "Path_10");
        assert_eq!(r.backward.as_ref().map(Vec::len), Some(0));
        assert_eq!(
            r.error.as_ref().map(|(n, s)| (n.len(), s.len())),
            Some((0, 0))
        );
        assert!(r.undo.is_none());
    }

    #[test]
    fn trap_written_without_parentheses() {
        let state = with_explicit_main();
        let text = written(&state);
        // A trap routine has no parameter list: `TRAP name()` does not
        // parse.
        assert!(
            text.contains(
                "\n    TRAP trSensor\n\
                 \x20       IF NOT bExpect THEN\n\
                 \x20           nSeen := nSeen + 1;\n\
                 \x20       ENDIF\n\
                 \x20   ENDTRAP\n"
            ),
            "{text}"
        );
        let rw = Target::parse("6.10.01").unwrap();
        assert!(
            normalized(
                &text.replace("TRAP trSensor\n", "TRAP trSensor()\n"),
                Some(&rw)
            )
            .is_none()
        );
        let module = tree(&text);
        assert_eq!(routine(&module, "trSensor").kind, RoutineKind::Trap);
        builds(&text);
        // Nothing calls a trap: a generated main leaves it out although a
        // new path is marked for main.
        let mut state = state;
        state.program.main = MainDef::Generated;
        assert!(state.program.paths[2].in_main);
        assert!(!state.program.in_main(2));
        assert_eq!(state.program.main_calls(), [0, 1]);
        let text = written(&state);
        assert!(!text.contains("        trSensor;"), "{text}");
        // Its mark is read by nothing, so it is neither set nor cleared;
        // and a module without a main gets none for a trap.
        let before = state.program.clone();
        assert!(!state.program.set_in_main(2, false));
        assert!(!state.program.set_in_main(2, true));
        assert_eq!(state.program, before);
        assert_eq!(
            (
                state.program.main_calls_of(0),
                state.program.main_calls_of(2)
            ),
            (1, 0)
        );
        let mut absent = state.program.clone();
        absent.main = MainDef::Absent;
        assert!(!absent.set_in_main(2, true));
        assert_eq!(absent.main, MainDef::Absent);
        assert_eq!(absent.main_calls_of(0), 0);
        // A local trap.
        state.program.paths[2].local = true;
        assert!(written(&state).contains("\n    LOCAL TRAP trSensor\n"));
        // The clipboard's text of it is the routine without the module's
        // indentation.
        let clip = path_text(&state.station, state.robot.as_ref(), &state.program, 2).unwrap();
        assert_eq!(
            clip,
            "LOCAL TRAP trSensor\n    IF NOT bExpect THEN\n        nSeen := nSeen + 1;\n    ENDIF\nENDTRAP\n"
        );
    }

    #[test]
    fn absent_main_writes_no_main() {
        let mut state = with_call();
        state.program.main = MainDef::Absent;
        let text = written(&state);
        assert!(!text.contains("PROC main"), "{text}");
        in_order(
            &text,
            &[
                "\n    PROC Path_10()\n",
                "\n    PROC Weave()\n",
                "ENDMODULE\n",
            ],
        );
        let module = tree(&text);
        assert_eq!(
            module
                .decls
                .iter()
                .filter(|d| matches!(d, Decl::Routine(_)))
                .count(),
            2
        );
        // Nothing is called from a main that is not there, whatever the
        // paths' marks say; nothing to take out either.
        assert!(state.program.paths[0].in_main);
        assert!(!state.program.in_main(0));
        assert!(state.program.main_calls().is_empty());
        assert!(!state.program.set_in_main(0, false));
        assert_eq!(state.program.main, MainDef::Absent);
        // A layout's place for main is passed over.
        state.program.doc.layout = vec![LayoutItem::Main, LayoutItem::Path("Weave".to_owned())];
        let text = written(&state);
        assert!(!text.contains("PROC main"), "{text}");
        in_order(&text, &["\n    PROC Weave()\n", "\n    PROC Path_10()\n"]);
        // Calling a path from main makes one, with that call, at the
        // layout's place for it.
        assert!(state.program.set_in_main(0, true));
        let text = written(&state);
        in_order(
            &text,
            &[
                "\n    PROC main()\n        Path_10;\n    ENDPROC\n",
                "\n    PROC Weave()\n",
                "\n    PROC Path_10()\n",
            ],
        );
        builds(&text);
        // A module of nothing at all is not written; one of carried
        // declarations alone is.
        let mut empty = demo();
        empty.program.paths.clear();
        empty.program.main = MainDef::Absent;
        assert_eq!(
            generate_source(&empty.station, None, &empty.program),
            Err(ProgramError::NoRows)
        );
        empty.program.doc.attributes = vec!["SYSMODULE".to_owned(), "NOSTEPIN".to_owned()];
        empty.program.doc.layout = vec![LayoutItem::Code(
            "  ! shared by every task\r\n  CONST num nLimit := 4;".to_owned(),
        )];
        empty.program.doc.tail = "! end of the limits\r\n".to_owned();
        let text = written(&empty);
        assert_eq!(
            text,
            "MODULE MainModule(SYSMODULE, NOSTEPIN)\n    ! shared by every task\n    CONST num nLimit := 4;\n    ! end of the limits\nENDMODULE\n"
        );
        let module = tree(&text);
        assert_eq!(module.attributes.len(), 2);
    }

    #[test]
    fn a_program_made_in_the_window_still_needs_a_move() {
        // A generated main and no layout: the rule a station always had,
        // whatever else its paths hold.
        let mut state = demo();
        state.program.paths[0].rows.clear();
        state.program.paths[0].instructions.push(PathInstruction {
            at: 0,
            text: "Set doTorch;".to_owned(),
        });
        state.program.paths[0].locals.push("VAR num n;".to_owned());
        let write = |s: &AppState| generate_source(&s.station, s.robot.as_ref(), &s.program);
        assert_eq!(write(&state), Err(ProgramError::NoRows));
        // With a main of its own, or anything in its layout, it is written
        // whatever it holds.
        let mut explicit = state.scratch();
        explicit.program.make_main_explicit();
        let text = write(&explicit).unwrap();
        assert!(
            text.contains(
                "\n    PROC Path_10()\n        VAR num n;\n        Set doTorch;\n    ENDPROC\n"
            ),
            "{text}"
        );
        assert!(
            !text.contains("robtarget") && !text.contains("wobjdata"),
            "{text}"
        );
        builds(&text);
        state.program.doc.layout.push(LayoutItem::Main);
        assert_eq!(write(&state).as_deref(), Ok(text.as_str()));
    }

    #[test]
    fn layout_without_tool_item_writes_no_robot_tool() {
        // A module taken from code that never names the station's tool: no
        // move, a counter and a main of its own.
        let mut state = demo();
        state
            .set_robot_tool(Some(crate::robot::ToolDef::default()))
            .unwrap();
        let t10 = state.target_by_name("Target_10").unwrap();
        let rows = std::mem::take(&mut state.program.paths[0].rows);
        state.program.paths.clear();
        let mut main = ProgramPath::main();
        main.instructions.push(PathInstruction {
            at: 0,
            text: "n := n + 1;".to_owned(),
        });
        state.program.main = MainDef::Explicit(Box::new(main));
        state.program.doc.layout = vec![
            LayoutItem::Code("VAR num n := 0;".to_owned()),
            LayoutItem::Main,
        ];
        let text = written(&state);
        assert_eq!(
            text,
            "MODULE MainModule\n    VAR num n := 0;\n\n    PROC main()\n        n := n + 1;\n    ENDPROC\nENDMODULE\n"
        );
        builds(&text);
        // The layout holds the tool: written where it stands, used or not.
        state.program.doc.layout.insert(1, LayoutItem::Tool);
        let text = written(&state);
        in_order(
            &text,
            &[
                "    VAR num n := 0;\n",
                "    PERS tooldata tTool := ",
                "\n    PROC main()\n",
            ],
        );
        // A move that names another tool does not bring the robot's tool
        // in; one that names none, or the robot's by name, does (first in
        // the module).
        state.program.doc.layout.remove(1);
        let mut row = rows[0].clone();
        row.tool = Some("tool0".to_owned());
        if let Some(main) = state.program.explicit_main_mut() {
            main.rows.push(row);
        }
        let text = written(&state);
        assert!(
            text.contains(", tool0 \\WObj:=wobj_plate;") && !text.contains("tooldata"),
            "{text}"
        );
        for named in [None, Some("ttool".to_owned())] {
            if let Some(main) = state.program.explicit_main_mut() {
                main.rows[0].tool = named;
            }
            let text = written(&state);
            in_order(
                &text,
                &[
                    "MODULE MainModule\n    PERS tooldata tTool := ",
                    "    VAR num n := 0;\n",
                ],
            );
        }
        // The targets a main's own move uses are declared, after the data.
        assert_eq!(state.program.rows_using(t10), 1);
        in_order(
            &written(&state),
            &[
                "    VAR num n := 0;\n",
                "    TASK PERS wobjdata wobj_plate",
                "    CONST robtarget Target_10 := ",
            ],
        );
    }

    #[test]
    fn a_speed_keeps_its_other_values() {
        let mut state = demo();
        state.program.speeds.insert(
            "vCut".to_owned(),
            SpeedDef {
                tcp_tenths: 400,
                rest: Some([300.0, 2500.5, 800.0]),
            },
        );
        state.program.paths[0].rows[1].speed = "vCut".to_owned();
        assert!(written(&state).contains("    CONST speeddata vCut := [40, 300, 2500.5, 800];\n"));
        assert!(state.program.uses_lossless_fields());
        // Edited in the station: the TCP speed changes, the rest stays.
        if let Some(speed) = state.program.speeds.get_mut("vCut") {
            speed.tcp_tenths = 455;
        }
        assert!(
            written(&state).contains("    CONST speeddata vCut := [45.5, 300, 2500.5, 800];\n")
        );
        // A speed made in the station has the predefined v100's.
        state
            .program
            .speeds
            .insert("vCut".to_owned(), SpeedDef::from(400));
        assert!(written(&state).contains("    CONST speeddata vCut := [40, 500, 5000, 1000];\n"));
        assert!(!state.program.uses_lossless_fields());
        assert_eq!(
            speeddata_literal(400).as_deref(),
            Ok("[40, 500, 5000, 1000]")
        );
        assert_eq!(
            state.program.speed("VCUT").map(|(n, s)| (n, s.tcp_tenths)),
            Some(("vCut", 400))
        );
        // Two speeds are the same when they are written the same.
        let with = |rest| SpeedDef {
            tcp_tenths: 1,
            rest,
        };
        assert_eq!(with(Some([1.0, 2.0, 3.0])), with(Some([1.0, 2.0, 3.0])));
        assert_ne!(with(Some([1.0, 2.0, 3.0])), with(Some([1.0, 2.0, 3.5])));
        assert_ne!(with(Some([1.0, 2.0, 3.0])), with(None));
    }

    #[test]
    fn a_statement_gets_its_semicolon_where_its_code_ends() {
        let t = |s: &str| terminated(s).into_owned();
        assert_eq!(t("WaitTime 0.5"), "WaitTime 0.5;");
        assert_eq!(t("WaitTime 0.5;"), "WaitTime 0.5;");
        assert_eq!(t("TorchOn"), "TorchOn;");
        // A comment is not code: the `;` goes before it, and a line that is
        // only a comment gets none.
        assert_eq!(t("! only a comment"), "! only a comment");
        assert_eq!(t("Set do1 ! on; really"), "Set do1; ! on; really");
        assert_eq!(t("Set do1; ! on"), "Set do1; ! on");
        assert_eq!(t("! first\nSet do1"), "! first\nSet do1;");
        // Text in a string is not a comment and not a `;`.
        assert_eq!(t("TPWrite \"a;b!\""), "TPWrite \"a;b!\";");
        assert_eq!(t("TPWrite \"wait!\";"), "TPWrite \"wait!\";");
        // A compound statement and a label end without one.
        for whole in [
            "IF a THEN\n    b;\nENDIF",
            "if a then b; endif ! done",
            "WHILE a DO\nENDWHILE",
            "FOR i FROM 1 TO 3 DO\n    b;\nENDFOR",
            "TEST n\nCASE 1:\n    b;\nENDTEST",
            "next:",
        ] {
            assert_eq!(t(whole), whole);
        }
        // Each of them parses where a statement stands.
        let mut state = demo();
        for text in [
            "IF TRUE THEN\n    WaitTime 0.1;\nENDIF",
            "WHILE FALSE DO\nENDWHILE",
            "FOR i FROM 1 TO 3 DO\n    WaitTime 0.1;\nENDFOR",
            "TEST 1\nCASE 1:\n    WaitTime 0.1;\nENDTEST",
            "Set do1 ! on; really",
            "TPWrite \"a;b!\"",
        ] {
            state.program.paths[0].instructions.push(PathInstruction {
                at: 0,
                text: text.to_owned(),
            });
        }
        builds(&written(&state));
    }

    #[test]
    fn carried_text_is_written_at_its_depth_with_lf() {
        let lines = |text: &str, indent: &str, statement: bool| {
            let mut out = String::new();
            push_carried(&mut out, text, indent, statement);
            out
        };
        // As a taker slices it out of code: the first line from the
        // statement's first character, the others with the code's
        // indentation and line ends.
        let sliced = "IF a THEN\r\n                b;\r\n\r\n            ELSE\r\n                  c;  \r\n            ENDIF";
        let once = lines(sliced, BODY_INDENT, true);
        assert_eq!(
            once,
            "        IF a THEN\n            b;\n\n        ELSE\n              c;\n        ENDIF\n"
        );
        // Written again from its own text: the same.
        assert_eq!(lines(once.trim_start(), BODY_INDENT, true), once);
        // Tabs are indentation like spaces: what every line has goes.
        assert_eq!(
            lines("IF a THEN\n\t\t\tb;\n\t\tENDIF", BODY_INDENT, true),
            "        IF a THEN\n        \tb;\n        ENDIF\n"
        );
        // One line: as it is, trimmed.
        assert_eq!(
            lines("  VAR num n;  ", MODULE_INDENT, false),
            "    VAR num n;\n"
        );
        assert_eq!(lines("   ", MODULE_INDENT, false), "");
        // A lone CR is a line end too; what is carried is kept with LF.
        assert_eq!(
            lines("RECORD pair\r    num a;\rENDRECORD", MODULE_INDENT, false),
            "    RECORD pair\n        num a;\n    ENDRECORD\n"
        );
        assert_eq!(carried("a\r\nb\rc\n"), "a\nb\nc\n");
        assert_eq!(carried("no line end"), "no line end");
        // What a carried declaration declares is told by its first words.
        for routine in [
            "PROC p()\nENDPROC",
            "local func num f()\n RETURN 1;\nENDFUNC",
            "! what it is for\n\n  TRAP t\nENDTRAP",
        ] {
            assert_eq!(code_kind(routine), CodeKind::Routine, "{routine}");
        }
        for ty in [
            "RECORD r\n num a;\nENDRECORD",
            "LOCAL ALIAS num level;",
            "! a pair\nrecord pair\n num a;\nendrecord",
        ] {
            assert_eq!(code_kind(ty), CodeKind::Type, "{ty}");
        }
        for data in [
            "VAR num n;",
            "LOCAL PERS num process := 1;",
            "TASK PERS num recordings := 0;",
            "! PROC",
            "",
        ] {
            assert_eq!(code_kind(data), CodeKind::Data, "{data}");
        }
    }

    #[test]
    fn north_star_originals_are_written_from_the_model() {
        let rw = Target::parse("6.10.01").unwrap();
        let same = |state: &AppState, original: &str| {
            let text = written(state);
            let (ours, theirs) = (
                normalized(&text, Some(&rw)),
                normalized(original, Some(&rw)),
            );
            assert!(theirs.is_some(), "the original parses");
            assert!(ours == theirs, "not the original's tree:\n{text}");
            builds(&text);
            text
        };
        let instr = |path: &mut ProgramPath, at: usize, text: &str| {
            path.instructions.push(PathInstruction {
                at,
                text: text.to_owned(),
            });
        };

        // PlasmaCut-01. Its station is left with the paths' moves and the
        // calls between the holes and the torch routines (Code to station
        // takes the whole module since package M5-a3); the rest is put into
        // the model here, as the visual tools will: the retry counter, the
        // torch routines' statements and the error handler.
        let mut state = crate::samples::plasmacut_01().unwrap();
        rows_only(&mut state);
        let p = &mut state.program;
        assert_eq!(
            p.paths.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
            ["Hole1", "Hole2", "Hole3", "Hole4", "TorchOn", "TorchOff"]
        );
        p.doc
            .layout
            .push(LayoutItem::Code("VAR num nArcRetries := 0;".to_owned()));
        let on = &mut p.paths[4];
        instr(on, 0, "nArcRetries := 0;");
        instr(on, 0, "Set doTorchOn;");
        instr(on, 0, "WaitDI diArcOk, 1 \\MaxTime:=2;");
        on.error = Some(Handler {
            errors: Vec::new(),
            steps: vec![
                "IF ERRNO = ERR_WAIT_MAXTIME THEN\n    Reset doTorchOn;\n    IF nArcRetries < 1 THEN\n        nArcRetries := nArcRetries + 1;\n        WaitTime 0.5;\n        Set doTorchOn;\n        RETRY;\n    ENDIF\nENDIF"
                    .to_owned(),
                "RAISE;".to_owned(),
            ],
        });
        let off = &mut p.paths[5];
        instr(off, 0, "Reset doTorchOn;");
        instr(off, 0, "WaitDI diArcOk, 0;");
        let text = same(&state, crate::samples::PLASMACUT01_MOD);
        // The generator's own order is the original's: tool, speed, work
        // object, targets, the counter, main, the paths.
        in_order(
            &text,
            &[
                "PERS tooldata tTorch",
                "CONST speeddata vCut",
                "TASK PERS wobjdata wobjTable",
                "CONST robtarget pH1App",
                "CONST robtarget pH4E270",
                "VAR num nArcRetries := 0;",
                "PROC main()",
                "PROC Hole1()",
                "PROC TorchOff()",
            ],
        );

        // PickAndPlace-01, on the demo station's robot (its own station
        // comes later; the program's text does not depend on the robot).
        // Its main connects an interrupt and calls the two paths between
        // statements, a path calls another before two statements, and a
        // trap routine counts.
        let mut state = demo();
        state
            .sync_from_code(crate::samples::PICKPLACE01_MOD)
            .unwrap();
        rows_only(&mut state);
        let p = &mut state.program;
        assert_eq!(
            p.paths.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
            ["Pick", "Place", "WaitForPart"]
        );
        for data in [
            "VAR intnum intSensor;",
            "VAR bool bExpectPart := FALSE;",
            "VAR num nUnexpected := 0;",
            "VAR num nFeedRetries := 0;",
        ] {
            p.doc.layout.push(LayoutItem::Code(data.to_owned()));
        }
        let mut main = ProgramPath::main();
        main.set_steps(vec![
            PathStep::Instr("CONNECT intSensor WITH trSensor;".to_owned()),
            PathStep::Instr("ISignalDI diPartPresent, 1, intSensor;".to_owned()),
            PathStep::Instr("Reset doGripper;".to_owned()),
            PathStep::Call("Pick".to_owned()),
            PathStep::Call("Place".to_owned()),
            PathStep::Instr("IDelete intSensor;".to_owned()),
        ]);
        p.main = MainDef::Explicit(Box::new(main));
        instr(&mut p.paths[0], 2, "Set doGripper;");
        instr(&mut p.paths[0], 2, "WaitTime 0.3;");
        instr(&mut p.paths[1], 2, "Reset doGripper;");
        instr(&mut p.paths[1], 2, "WaitTime 0.3;");
        let wait = &mut p.paths[2];
        for text in [
            "nFeedRetries := 0;",
            "bExpectPart := TRUE;",
            "Set doFeedReq;",
            "WaitDI diPartPresent, 1 \\MaxTime:=1;",
            "Reset doFeedReq;",
            "bExpectPart := FALSE;",
        ] {
            instr(wait, 0, text);
        }
        wait.error = Some(Handler {
            errors: Vec::new(),
            steps: vec![
                "IF ERRNO = ERR_WAIT_MAXTIME AND nFeedRetries < 3 THEN\n    nFeedRetries := nFeedRetries + 1;\n    TPWrite \"No part yet, waiting again, try \"\\Num:=nFeedRetries;\n    RETRY;\nENDIF"
                    .to_owned(),
                "RAISE;".to_owned(),
            ],
        });
        let mut trap = ProgramPath::new("trSensor");
        trap.kind = PathKind::Trap;
        instr(
            &mut trap,
            0,
            "IF NOT bExpectPart THEN\n    nUnexpected := nUnexpected + 1;\n    TPWrite \"Unexpected sensor signal, count \"\\Num:=nUnexpected;\nENDIF",
        );
        p.paths.push(trap);
        let text = same(&state, crate::samples::PICKPLACE01_MOD);
        assert!(text.contains("\n    TRAP trSensor\n"), "{text}");
        // The comparison can fail: one statement moved in main is another
        // tree.
        if let Some(main) = state.program.explicit_main_mut() {
            for call in &mut main.calls {
                call.after = 0;
            }
        }
        assert!(
            normalized(&written(&state), Some(&rw))
                != normalized(crate::samples::PICKPLACE01_MOD, Some(&rw))
        );
    }
}
