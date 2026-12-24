//! Imported controller backups: the loop from a real cell's backup to an
//! edited backup for that controller (decisions.md, "User decisions —
//! 2026-12-04, fourth round").
//!
//! [`ImportedCell::open`] reads a RobotWare 6 backup (folder or `.tar`),
//! picks the motion task, links its modules into one task image and
//! builds it with the real toolchain for the backup's RobotWare. The build
//! ([`CellBuild`]) yields the cell's work objects, tools, targets and
//! per-routine moves in world coordinates — what the station view draws.
//!
//! Edits never regenerate a module. Each one is a patch of the original
//! text at a position the toolchain located (a target's position, a work
//! object's frame, a move's speed or zone): comments, layout and the
//! spelling of every untouched number survive, and an exported module
//! differs from the original exactly where something was changed.
//!
//! [`ImportedCell::job`] prepares a run of any procedure on the virtual
//! controller (runnable on another thread); [`ImportedCell::export`]
//! writes the backup again with only the changed module files replaced,
//! after checking each of them on its own.

use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use backup::irc5::{self, Irc5Backup, ModuleKind, SourceKind, TextEncoding};
use glam::{DQuat, DVec3};
use kine::ik::{self, ConfData, ConfMatch};
use kine::model::RobotModel;
use kine::{fk, path};
use program_ir::ir::{self as pir, ExprIr, LitIr, ModuleIr, MotionKind, Storage, UnOpIr};
use rapid_core::diag::{Diagnostic, LineIndex, Severity};
use rapid_core::lexer::Span;
use rapid_core::target::Target;
use rapid_core::task::{self, TaskImage, TaskModule};
use rapid_core::{check, lower, parser};
use station_model::robots::{self, RobotDescription};
use station_model::scene::Pose;
use virtual_controller::exec::{self, ExecOptions, RunReport, TrajSample};
use virtual_controller::inspect::{self, MotionStep, Operand, ProgramOutline, Step};
use virtual_controller::sysdata;
use virtual_controller::value::{self, Value};

/// The names of every robot OpenStation models (the catalog,
/// `station_model::robots`), as product specifications and backups name
/// them: `IRB 1200-7/0.7, IRB 1200-5/0.9, ...`.
#[must_use]
pub fn modeled_robots() -> String {
    robots::catalog()
        .iter()
        .map(|d| d.name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Default response time of simulated cell inputs (assumption A30): how
/// long a `WaitDI` on an input nothing in the program drives waits before
/// the simulator answers it.
pub const DEFAULT_RESPONSE_S: f64 = 0.5;

/// Virtual-time cap of an imported program's run: real production
/// programs run for tens of minutes.
const MAX_VIRTUAL_S: f64 = 6.0 * 3600.0;

/// Points sampled along a circular move for drawing.
const ARC_SAMPLES: usize = 24;

/// The I/O configuration inside a backup (sysparam p. 35: EIO.cfg holds
/// the I/O domain; backups keep it under `SYSPAR`).
const EIO_CFG: &str = "SYSPAR/EIO.cfg";

/// The motion configuration inside a backup: its `ROBOT` instances carry
/// the robot's base frame (System parameters, p. 478; read by
/// `backup::cfg::robot_base_frames`).
const MOC_CFG: &str = "SYSPAR/MOC.cfg";

mod delete;
mod pathedit;

pub use delete::{RoutineUse, RoutinesDeleted};
pub use pathedit::{InsertAt, MoveTo, NewMove};

// ---------------------------------------------------------------------------
// Errors

/// Why something in an imported cell could not be done.
#[derive(Debug, Clone, PartialEq)]
pub enum CellError {
    /// Reading or writing the backup failed.
    Backup(String),
    /// The backup has no task with program modules.
    NoMotionTask,
    /// The program does not build; edits, simulation and export need a
    /// clean build.
    NotBuilt {
        /// Error diagnostics in the current build.
        errors: usize,
    },
    /// No such target, work object, move or routine.
    Unknown(String),
    /// The value is computed by an expression in the text, not written as
    /// a literal, so it cannot be patched in place.
    NotLiteral(String),
    /// A value given for an edit is unusable.
    BadValue(String),
    /// The routine cannot be an entry point.
    NotRunnable(String),
    /// The backup's robot is not the robot OpenStation models.
    RobotMismatch(String),
    /// Edited text cannot be written back in the file's encoding.
    Encoding(String),
    /// Export refused: a changed module has new errors when checked on its
    /// own.
    ModuleChecks(Vec<String>),
    /// There is nothing to do (no edit to undo, nothing changed).
    Nothing(String),
}

impl fmt::Display for CellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Backup(e) => write!(f, "backup: {e}"),
            Self::NoMotionTask => write!(
                f,
                "the backup has no task with program modules — nothing to show or run"
            ),
            Self::NotBuilt { errors } => write!(
                f,
                "the program does not build ({errors} error(s)) — fix the errors listed \
                 under the program first"
            ),
            Self::Unknown(what) => write!(f, "{what} does not exist in the program"),
            Self::NotLiteral(what) => write!(
                f,
                "{what} is computed by an expression in the RAPID text, so it cannot be \
                 edited here — edit the text instead"
            ),
            Self::BadValue(why) => write!(f, "{why}"),
            Self::NotRunnable(name) => write!(
                f,
                "'{name}' cannot be run on its own — pick a procedure without required \
                 parameters"
            ),
            Self::RobotMismatch(robot) => write!(
                f,
                "the backup's robot is {robot}; OpenStation models only the {}, so it will \
                 not simulate or check reach for this cell",
                modeled_robots()
            ),
            Self::Encoding(module) => write!(
                f,
                "{module} now holds a character its file encoding cannot store — remove it \
                 before exporting"
            ),
            Self::ModuleChecks(errors) => write!(
                f,
                "export refused — checked on its own, a changed module has new errors: {}",
                errors.join("; ")
            ),
            Self::Nothing(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for CellError {}

// ---------------------------------------------------------------------------
// The model

/// Where something is written: a module of the cell and a 1-based line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct At {
    /// Index into [`ImportedCell::modules`].
    pub module: usize,
    /// 1-based line in that module.
    pub line: usize,
}

/// One RAPID module of the imported task.
#[derive(Debug, Clone)]
pub struct CellModule {
    /// Path inside the backup (`RAPID/TASK1/PROGMOD/Name.mod`).
    pub path: String,
    /// The file name alone.
    pub file_name: String,
    /// Program or system module.
    pub kind: ModuleKind,
    /// How the file's bytes map to characters (kept for export).
    pub encoding: TextEncoding,
    /// The text as read from the backup.
    pub original: String,
    /// The current text, with every edit applied.
    pub text: String,
}

impl CellModule {
    /// True when the text differs from the backup's.
    #[must_use]
    pub fn is_changed(&self) -> bool {
        self.text != self.original
    }
}

/// Which work object a move or target is programmed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameRef {
    /// No `\WObj`, or `wobj0`: the world frame.
    World,
    /// A work object of the task (index into [`CellBuild::frames`]).
    Frame(usize),
    /// A work object that cannot be placed statically; its name as
    /// written.
    Unresolved(String),
}

/// A work object (`wobjdata`) of the task.
#[derive(Debug, Clone, PartialEq)]
pub struct CellFrame {
    /// The declared name.
    pub name: String,
    /// Index into the outline's data.
    pub data: usize,
    /// Where it is declared.
    pub at: Option<At>,
    /// The user frame (`uframe`), in world coordinates.
    pub user: Pose,
    /// The object frame (`oframe`), in the user frame.
    pub object: Pose,
    /// `user ∘ object`: the frame targets are written in, in world
    /// coordinates.
    pub world: Pose,
    /// The robot holds the work object (then the frame moves with it).
    pub robhold: bool,
    /// A fixed user frame (`ufprog`).
    pub ufprog: bool,
    /// The user frame is written as a literal and can be edited here.
    pub editable: bool,
}

/// A tool (`tooldata`) the task's moves use.
#[derive(Debug, Clone, PartialEq)]
pub struct CellTool {
    /// The name (`tool0` for the predefined flange tool).
    pub name: String,
    /// Index into the outline's data; `None` for `tool0`.
    pub data: Option<usize>,
    /// Where it is declared.
    pub at: Option<At>,
    /// The TCP in the flange frame.
    pub tframe: Pose,
    /// The robot holds the tool (`FALSE`: a stationary tool).
    pub robhold: bool,
}

/// A target (`robtarget`) declared in the task.
#[derive(Debug, Clone, PartialEq)]
pub struct CellTarget {
    /// The declared name.
    pub name: String,
    /// Index into the outline's data.
    pub data: usize,
    /// Where it is declared.
    pub at: Option<At>,
    /// `CONST`, `PERS` or `VAR`.
    pub storage: Storage,
    /// The TCP pose in its work object, as written.
    pub local: Pose,
    /// `[cf1, cf4, cf6, cfx]` as written.
    pub robconf: [f64; 4],
    /// The work object of its first use (`World` when unused).
    pub frame: FrameRef,
    /// The tool of its first use (index into [`CellBuild::tools`]).
    pub tool: Option<usize>,
    /// The TCP pose in world coordinates; `None` when its work object
    /// cannot be placed.
    pub world: Option<Pose>,
    /// How many moves use it (as destination or circle point).
    pub uses: usize,
    /// Moves use it with more than one work object.
    pub mixed_frames: bool,
    /// Position and orientation are literals and can be edited here.
    pub editable: bool,
}

/// One motion instruction of a routine.
#[derive(Debug, Clone, PartialEq)]
pub struct CellMove {
    /// Index into [`CellBuild::routines`].
    pub routine: usize,
    /// Joint, linear, circular or absolute-joint.
    pub kind: MotionKind,
    /// The destination, when it is a declared target.
    pub target: Option<usize>,
    /// The circle point, when it is a declared target.
    pub via: Option<usize>,
    /// The destination as written (a name or `<expression>`).
    pub target_label: String,
    /// Speed data as written.
    pub speed: String,
    /// The speed data's value before the program runs, when it can be
    /// known statically (a predefined `v…` or a module's data; not a
    /// routine parameter).
    pub speed_data: Option<value::Speed>,
    /// Zone data as written.
    pub zone: String,
    /// The tool as written (`tool0` when omitted).
    pub tool: String,
    /// The work object.
    pub frame: FrameRef,
    /// The destination TCP pose in world coordinates, when known.
    pub to: Option<Pose>,
    /// The circle point in world coordinates, when known.
    pub via_pose: Option<Pose>,
    /// A MoveAbsJ's axes 1–6 (rad), when its joint target is known before
    /// the program runs.
    pub joints: Option<[f64; 6]>,
    /// Where the instruction is written.
    pub at: Option<At>,
    /// The programmed path from the previous move's destination, in world
    /// coordinates (just the destination for a routine's first move).
    pub points: Vec<DVec3>,
    speed_span: Option<(usize, Span)>,
    zone_span: Option<(usize, Span)>,
    /// Where the instruction and its operands are written (path edits).
    text: MoveText,
    /// Start of the instruction in the task image (links run marks).
    image_start: usize,
}

impl CellMove {
    /// Where the whole instruction is written, through its `;`: the module
    /// (index into the built texts) and the span of that module's text.
    /// Code to station finds the move of a statement by its start.
    #[must_use]
    pub fn stmt_span(&self) -> Option<(usize, Span)> {
        self.text.stmt
    }
}

/// Where a move's instruction and operands are written, as spans of its
/// module's text. Unlike `speed_span` / `zone_span` these are kept for
/// expressions too (`Offs(p,0,0,80)`): path edits move operand texts
/// around whole.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct MoveText {
    /// The whole instruction, through its `;`.
    stmt: Option<(usize, Span)>,
    /// The destination operand.
    target: Option<(usize, Span)>,
    /// The circle point operand of a MoveC.
    via: Option<(usize, Span)>,
    /// The zone operand.
    zone: Option<(usize, Span)>,
}

/// One routine of the task.
#[derive(Debug, Clone, PartialEq)]
pub struct CellRoutine {
    /// The declared name.
    pub name: String,
    /// Where it is declared.
    pub at: Option<At>,
    /// A procedure without required parameters: can be an entry point.
    pub runnable: bool,
    /// The body jumps (IF, loops): its moves are not necessarily executed
    /// once each, in order.
    pub has_branches: bool,
    /// Its moves: a range of [`CellBuild::moves`].
    pub moves: Range<usize>,
    /// The procedures it calls, in order.
    pub calls: Vec<String>,
    /// Its moves and calls in the order they are written.
    pub order: Vec<CellStep>,
    /// The signals it sets.
    pub signals: Vec<String>,
    /// How many signal waits it has.
    pub waits: usize,
    /// Its span in the task image.
    span: pir::Span,
}

/// A move or a call of a routine, in written order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CellStep {
    /// A move (index into [`CellBuild::moves`]).
    Move(usize),
    /// A procedure call, the name as written.
    Call(String),
}

/// A build diagnostic, located in the cell's own files.
#[derive(Debug, Clone, PartialEq)]
pub struct CellDiagnostic {
    /// Where, when the position maps into a module.
    pub at: Option<At>,
    /// 1-based column.
    pub col: usize,
    /// Error or warning.
    pub severity: Severity,
    /// What is wrong.
    pub message: String,
}

/// An I/O signal type: digital, analog or group, input or output
/// (sysparam p. 322).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignalKind {
    /// Digital input.
    Di,
    /// Digital output.
    Do,
    /// Analog input.
    Ai,
    /// Analog output.
    Ao,
    /// Group input.
    Gi,
    /// Group output.
    Go,
    /// A `-SignalType` value outside those six, as written.
    Other(String),
}

impl SignalKind {
    /// From EIO.cfg's `-SignalType` value.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        match text.to_ascii_uppercase().as_str() {
            "DI" => Self::Di,
            "DO" => Self::Do,
            "AI" => Self::Ai,
            "AO" => Self::Ao,
            "GI" => Self::Gi,
            "GO" => Self::Go,
            _ => Self::Other(text.to_owned()),
        }
    }

    /// The short name EIO.cfg uses.
    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::Di => "DI",
            Self::Do => "DO",
            Self::Ai => "AI",
            Self::Ao => "AO",
            Self::Gi => "GI",
            Self::Go => "GO",
            Self::Other(s) => s,
        }
    }

    /// The signal type a signal instruction works on.
    ///
    /// The data types are the manual's (3HAC050917-001 rev AC): `Set`
    /// p. 694, `Reset` p. 613, `InvertDO` p. 286, `WaitDO` p. 1043 take a
    /// `signaldo`, `WaitDI` p. 1037 a `signaldi` (this verifies what A34
    /// assumed). `SetDO`, `PulseDO`, `SetAO`, `SetGO`, `ISignalDI` and
    /// `ISignalDO` take the types the virtual controller checks for them
    /// (`signaldo`, `signaldo`, `signalao`, `signalgo`, `signaldi`,
    /// `signaldo`; docs/decisions.md, packages M4-a2a and M4-b1a).
    #[must_use]
    pub fn expected_by(instruction: &str) -> Option<Self> {
        match instruction.to_ascii_lowercase().as_str() {
            "set" | "reset" | "invertdo" | "waitdo" | "setdo" | "pulsedo" | "isignaldo" => {
                Some(Self::Do)
            }
            "waitdi" | "isignaldi" => Some(Self::Di),
            "setao" => Some(Self::Ao),
            "setgo" => Some(Self::Go),
            _ => None,
        }
    }
}

/// One signal of the backup's I/O configuration (`SYSPAR/EIO.cfg`).
#[derive(Debug, Clone, PartialEq)]
pub struct IoSignal {
    /// The signal name (RAPID compares it without case, sysparam p. 321).
    pub name: String,
    /// The signal type.
    pub kind: SignalKind,
    /// The I/O device it is mapped to, when given.
    pub device: Option<String>,
    /// The value it starts with, when its entry gives one (`-Default`);
    /// a controller's default is 0 (3HAC050948-001 rev AD p. 330).
    // ASSUMPTION: A-M4-U12 - the attribute is spelled `-Default` in
    // EIO.cfg; the manual on file prints no cfg names (docs/decisions.md,
    // package M4-a3a).
    pub default: Option<f64>,
    /// Line of its entry in EIO.cfg.
    pub line: usize,
}

/// The backup's I/O configuration, as far as OpenStation reads it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct IoConfig {
    /// `EIO_SIGNAL` entries in file order.
    pub signals: Vec<IoSignal>,
    /// Lines of EIO.cfg that could not be read (assumption A33).
    pub unreadable: usize,
}

impl IoConfig {
    /// Read EIO.cfg's text.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let file = backup::cfg::CfgFile::parse(text);
        let signals = file
            .instances("EIO_SIGNAL")
            .filter_map(|inst| {
                Some(IoSignal {
                    name: inst.get("Name")?.to_owned(),
                    kind: SignalKind::parse(inst.get("SignalType").unwrap_or_default()),
                    device: inst.get("Device").map(str::to_owned),
                    default: inst
                        .get("Default")
                        .and_then(|v| v.trim().parse::<f64>().ok())
                        .filter(|v| v.is_finite()),
                    line: inst.line,
                })
            })
            .collect();
        Self {
            signals,
            unreadable: file.unreadable.len(),
        }
    }

    /// The configured signal of that name (compared without case).
    #[must_use]
    pub fn signal(&self, name: &str) -> Option<&IoSignal> {
        self.signals
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }
}

/// A signal instruction of the program: `Set`, `Reset`, `InvertDO`,
/// `WaitDI`, `WaitDO`, and the system procedures whose first argument is a
/// signal written by name (`SetDO`, `PulseDO`, `SetAO`, `SetGO`,
/// `ISignalDI`, `ISignalDO`).
#[derive(Debug, Clone, PartialEq)]
pub struct SignalUse {
    /// The signal as written.
    pub signal: String,
    /// The instruction as written (`Set`, `WaitDI`, …).
    pub instruction: String,
    /// Index into [`CellBuild::routines`].
    pub routine: usize,
    /// Where it is written.
    pub at: Option<At>,
}

/// What is wrong with a signal instruction against the I/O configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IoIssue {
    /// The signal is not in EIO.cfg.
    NotConfigured,
    /// The instruction works on another signal type than the configured
    /// one (assumption A34).
    WrongKind {
        /// What the instruction works on.
        expected: SignalKind,
        /// What EIO.cfg says.
        configured: SignalKind,
    },
}

/// Everything one build of the task produced.
#[derive(Debug, Clone)]
pub struct CellBuild {
    /// The linked task image.
    pub image: TaskImage,
    /// Parse, check and lower diagnostics.
    pub diagnostics: Vec<CellDiagnostic>,
    /// The lowered task; `None` when the build has errors.
    pub module: Option<ModuleIr>,
    /// The static outline of the task.
    pub outline: ProgramOutline,
    /// Work objects.
    pub frames: Vec<CellFrame>,
    /// Tools used by moves.
    pub tools: Vec<CellTool>,
    /// Declared targets.
    pub targets: Vec<CellTarget>,
    /// Routines, in task order.
    pub routines: Vec<CellRoutine>,
    /// Every move, routine by routine.
    pub moves: Vec<CellMove>,
    /// Every signal instruction, routine by routine.
    pub signal_uses: Vec<SignalUse>,
    /// Facts about the build worth showing (skipped declarations, …).
    pub notes: Vec<String>,
}

impl CellBuild {
    /// Error diagnostics.
    #[must_use]
    pub fn errors(&self) -> usize {
        self.diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .count()
    }

    /// The task built without errors.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.module.is_some() && self.errors() == 0
    }

    /// A target by name (case-insensitive, as RAPID names are).
    #[must_use]
    pub fn target_by_name(&self, name: &str) -> Option<usize> {
        self.targets
            .iter()
            .position(|t| t.name.eq_ignore_ascii_case(name))
    }

    /// A routine by name (case-insensitive).
    #[must_use]
    pub fn routine_by_name(&self, name: &str) -> Option<usize> {
        self.routines
            .iter()
            .position(|r| r.name.eq_ignore_ascii_case(name))
    }

    /// The routine whose text holds a position of the task image.
    fn routine_at(&self, offset: usize) -> Option<usize> {
        self.routines
            .iter()
            .position(|r| r.span.start <= offset && offset < r.span.end)
    }
}

/// How well the robot reaches a target with its programmed configuration
/// (see [`ImportedCell::preflight`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Reachable in the programmed configuration.
    Exact,
    /// Reachable in the programmed arm configuration, but not in the
    /// programmed axis-4/axis-6 quadrants.
    OtherWrist,
    /// Reachable only in another arm configuration.
    OtherArm,
    /// Out of reach or outside the axis limits.
    Unreachable,
    /// Not decidable: the target is unused, its work object or tool cannot
    /// be placed, or the tool is stationary.
    Unknown,
}

/// Counts of a pre-flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReachSummary {
    /// [`Reach::Exact`].
    pub exact: usize,
    /// [`Reach::OtherWrist`].
    pub other_wrist: usize,
    /// [`Reach::OtherArm`].
    pub other_arm: usize,
    /// [`Reach::Unreachable`].
    pub unreachable: usize,
    /// [`Reach::Unknown`].
    pub unknown: usize,
}

impl ReachSummary {
    /// Count a pre-flight's results.
    #[must_use]
    pub fn of(reach: &[Reach]) -> Self {
        let mut s = Self::default();
        for r in reach {
            match r {
                Reach::Exact => s.exact += 1,
                Reach::OtherWrist => s.other_wrist += 1,
                Reach::OtherArm => s.other_arm += 1,
                Reach::Unreachable => s.unreachable += 1,
                Reach::Unknown => s.unknown += 1,
            }
        }
        s
    }
}

/// How to run the task.
#[derive(Debug, Clone, PartialEq)]
pub struct RunSettings {
    /// The entry procedure (`main`, or any runnable procedure).
    pub entry: String,
    /// Robot joints at the start (rad).
    pub start_joints: [f64; 6],
    /// Speed override in `(0, 1]`.
    pub speed_override: f64,
    /// Warm start: run the entry once from `start_joints`, then measure a
    /// second run from where the first one ended — the pose a cycle
    /// leaves the robot in, for a cyclic program.
    pub warm_start: bool,
}

impl Default for RunSettings {
    fn default() -> Self {
        Self {
            entry: "main".to_owned(),
            start_joints: [0.0; 6],
            speed_override: 1.0,
            warm_start: false,
        }
    }
}

/// Per-signal statistics of a run.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalStat {
    /// The signal name.
    pub name: String,
    /// How often the program switched it on.
    pub switched_on: usize,
    /// Virtual time it was on (s).
    pub on_s: f64,
    /// TCP path length travelled while it was on (mm) — for a process
    /// signal such as a torch, the processed length.
    pub on_path_mm: f64,
}

/// Statistics of a run.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RunStats {
    /// Total virtual time (s).
    pub cycle_s: f64,
    /// TCP path length (mm).
    pub path_mm: f64,
    /// Executed motion instructions.
    pub moves: usize,
    /// Virtual time spent in waits (s).
    pub wait_s: f64,
    /// Waits the simulator answered (assumption A30).
    pub simulated_inputs: usize,
    /// Output signals the program drove, by name.
    pub signals: Vec<SignalStat>,
    /// Virtual time in each routine's own instructions (s), by routine,
    /// in task order; routines without timed instructions are left out.
    pub routines: Vec<(String, f64)>,
}

/// One timed instruction of a run, for path statistics: when it ran and
/// whether the arm follows a Cartesian path in it (MoveL / MoveC: the
/// joints are solved from the TCP path all along, which is where a wrist
/// singularity bites; a joint move interpolates the axes directly).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionSpan {
    /// Virtual start time (s).
    pub t_start: f64,
    /// Virtual end time (s).
    pub t_end: f64,
    /// A linear or circular move.
    pub cartesian: bool,
    /// Which tool a move uses: equal ids are the same tool; `None` for
    /// what is not a move (a wait).
    pub tool: Option<usize>,
}

impl MotionSpan {
    /// Samples of one motion lie in `(t_start, t_end]`: the sample at its
    /// start belongs to what ran before (another tool, or the flange
    /// before the first motion).
    fn holds(&self, t: f64) -> bool {
        t > self.t_start + TIME_EPS && t <= self.t_end + TIME_EPS
    }
}

/// Times closer than this are the same instant (s).
const TIME_EPS: f64 = 1e-9;

/// Where a run comes closest to trouble: the moments a programmer looks
/// at first. Times are virtual seconds; angles are radians.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PathStats {
    /// Highest TCP speed (mm/s) and when.
    pub peak_speed: Option<(f64, f64)>,
    /// Highest TCP speed in linear and circular moves (mm/s) and when:
    /// the one to hold against the programmed speeds (in joint moves the
    /// TCP speed is whatever the axis motion makes it).
    pub peak_cartesian: Option<(f64, f64)>,
    /// Smallest |axis 5| during linear and circular moves, and when: the
    /// wrist is singular at axis 5 = 0 (axes 4 and 6 aligned).
    pub wrist: Option<(f64, f64)>,
    /// Smallest distance of the wrist centre from the axis-1 line during
    /// linear and circular moves (mm), and when: the shoulder singularity
    /// ([`kine::ik::SingularityDistance::shoulder_mm`]).
    pub shoulder: Option<(f64, f64)>,
    /// Smallest angle of the arm from stretched straight or folded flat
    /// during linear and circular moves (rad), and when: the elbow
    /// singularity ([`kine::ik::SingularityDistance::elbow_rad`]).
    pub elbow: Option<(f64, f64)>,
    /// Per axis, the smallest distance to either joint limit and when.
    pub limit_margin: [Option<(f64, f64)>; 6],
}

impl PathStats {
    /// Compute from a run's joint trajectory, world TCP trace, timed
    /// instructions and per-sample TCP speeds ([`tcp_speeds`]).
    #[must_use]
    pub fn of(
        robot: &RobotModel,
        trajectory: &[TrajSample],
        tcp: &[(f64, DVec3)],
        speeds: &[Option<f64>],
        motions: &[MotionSpan],
    ) -> Self {
        let mut s = Self::default();
        let lower = |slot: &mut Option<(f64, f64)>, v: f64, t: f64| {
            if v.is_finite() && slot.is_none_or(|(best, _)| v < best) {
                *slot = Some((v, t));
            }
        };
        let raise = |slot: &mut Option<(f64, f64)>, v: f64, t: f64| {
            if slot.is_none_or(|(best, _)| v > best) {
                *slot = Some((v, t));
            }
        };
        let cartesian: Vec<&MotionSpan> = motions.iter().filter(|m| m.cartesian).collect();
        // Samples come in time order, and so do the spans: whether `t`
        // lies in a linear or circular move, walking `c` forward.
        let in_cartesian = |c: &mut usize, t: f64| {
            while cartesian.get(*c).is_some_and(|m| m.t_end + TIME_EPS < t) {
                *c += 1;
            }
            cartesian.get(*c).is_some_and(|m| m.holds(t))
        };
        let mut c = 0usize;
        for sample in trajectory {
            if in_cartesian(&mut c, sample.t) {
                lower(&mut s.wrist, sample.joints[4].abs(), sample.t);
                if let Some(d) = ik::singularity_distance(robot, &sample.joints) {
                    lower(&mut s.shoulder, d.shoulder_mm, sample.t);
                    lower(&mut s.elbow, d.elbow_rad, sample.t);
                }
            }
            for (axis, slot) in s.limit_margin.iter_mut().enumerate() {
                if let Some(lim) = robot.limits.get(axis) {
                    let q = sample.joints[axis];
                    lower(slot, (q - lim.min).min(lim.max - q), sample.t);
                }
            }
        }
        let mut c = 0usize;
        for ((t, _), v) in tcp.iter().zip(speeds) {
            if let Some(v) = *v {
                raise(&mut s.peak_speed, v, *t);
                // A speed is only kept within one instruction, so its end
                // sample tells which.
                if in_cartesian(&mut c, *t) {
                    raise(&mut s.peak_cartesian, v, *t);
                }
            }
        }
        s
    }
}

/// A linear or circular move of a run with its speed data, for
/// [`slow_moves`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TimedMove {
    /// Index into [`RunInsights::marks`].
    pub mark: usize,
    /// Virtual start time (s).
    pub t_start: f64,
    /// Virtual end time (s).
    pub t_end: f64,
    /// Programmed TCP speed (mm/s), speed override applied.
    pub v_tcp: f64,
    /// Programmed reorientation speed (rad/s), speed override applied.
    pub v_ori: f64,
}

/// A move that took far longer in the run than its speed data allows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlowMove {
    /// Index into [`RunInsights::marks`].
    pub mark: usize,
    /// Virtual start time (s).
    pub t_start: f64,
    /// How long it took in the simulation (s).
    pub actual_s: f64,
    /// The least time its speed data allows: path length over the TCP
    /// speed or reorientation over the reorientation speed, whichever is
    /// longer (s).
    pub programmed_s: f64,
}

impl SlowMove {
    /// Time beyond what the speed data allows (s).
    #[must_use]
    pub fn over_s(&self) -> f64 {
        self.actual_s - self.programmed_s
    }
}

/// A move is slow when it took more than this many times what its speed
/// data allows …
const SLOW_FACTOR: f64 = 2.0;
/// … and at least this much longer (s). Acceleration alone makes short
/// stop-point moves slower than their speed data; these two thresholds
/// are OpenStation's, chosen to leave those out (not ABB values).
const SLOW_MIN_S: f64 = 0.5;

/// The moves of a run that took far longer than their speed data allows
/// (in our planner: joint-speed limits, typically near a singularity),
/// the most time lost first. `trajectory`, `tcp` and `speeds` as for
/// [`PathStats::of`].
#[must_use]
pub fn slow_moves(
    robot: &RobotModel,
    trajectory: &[TrajSample],
    tcp: &[(f64, DVec3)],
    speeds: &[Option<f64>],
    moves: &[TimedMove],
) -> Vec<SlowMove> {
    let joints_at = |t: f64| {
        let after = trajectory.partition_point(|s| s.t <= t + TIME_EPS);
        after
            .checked_sub(1)
            .and_then(|i| trajectory.get(i))
            .map(|s| s.joints)
    };
    let mut out: Vec<SlowMove> = moves
        .iter()
        .filter_map(|m| {
            // Path length: the motion steps arriving inside the move.
            let from = tcp.partition_point(|(t, _)| *t <= m.t_start + TIME_EPS);
            let to = tcp.partition_point(|(t, _)| *t <= m.t_end + TIME_EPS);
            let length: f64 = (from.max(1)..to)
                .filter(|i| speeds.get(*i).copied().flatten().is_some())
                .filter_map(|i| Some((tcp.get(i)?.1 - tcp.get(i - 1)?.1).length()))
                .sum();
            // Reorientation: the tool is rigid on the flange, so the
            // flange turns by the same angle.
            let angle = match (joints_at(m.t_start), joints_at(m.t_end)) {
                (Some(a), Some(b)) => fk::flange_pose(robot, &a)
                    .rotation
                    .angle_between(fk::flange_pose(robot, &b).rotation),
                _ => 0.0,
            };
            let programmed_s = (length / m.v_tcp).max(angle / m.v_ori);
            let actual_s = m.t_end - m.t_start;
            (programmed_s.is_finite()
                && actual_s > SLOW_FACTOR * programmed_s
                && actual_s - programmed_s > SLOW_MIN_S)
                .then_some(SlowMove {
                    mark: m.mark,
                    t_start: m.t_start,
                    actual_s,
                    programmed_s,
                })
        })
        .collect();
    out.sort_by(|a, b| b.over_s().total_cmp(&a.over_s()));
    out
}

/// Where a measured run started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RunStart {
    /// From the given joints.
    #[default]
    Given,
    /// Where a first run of the same entry ended (a warm start: the pose
    /// a cycle leaves the robot in).
    AfterFirstRun,
    /// A warm start was asked for but the first run stopped with an
    /// error, so the measured run started from the given joints.
    FirstRunFailed,
}

/// TCP speed (mm/s) arriving at each trace sample, aligned with `tcp`
/// and `motions` sorted by time: `None` for the first sample and
/// wherever the step is not motion of one tool: the first sample is the
/// flange, and a tool change moves the traced point without moving the
/// arm. A step across two back-to-back moves of one tool counts.
#[must_use]
pub fn tcp_speeds(tcp: &[(f64, DVec3)], motions: &[MotionSpan]) -> Vec<Option<f64>> {
    let mut out = Vec::with_capacity(tcp.len());
    out.extend(tcp.first().map(|_| None));
    let mut m = 0usize;
    for w in tcp.windows(2) {
        let speed = match w {
            [(t0, p0), (t1, p1)] => {
                while motions.get(m).is_some_and(|s| s.t_end + TIME_EPS < *t1) {
                    m += 1;
                }
                let same = |a: f64, b: f64| (a - b).abs() <= TIME_EPS;
                let motion = motions.get(m).filter(|s| s.holds(*t1)).is_some_and(|s| {
                    s.holds(*t0)
                        || m.checked_sub(1)
                            .and_then(|p| motions.get(p))
                            .is_some_and(|before| {
                                same(before.t_end, *t0)
                                    && same(before.t_end, s.t_start)
                                    && before.tool.is_some()
                                    && before.tool == s.tool
                            })
                });
                let dt = t1 - t0;
                let v = (*p1 - *p0).length() / dt;
                (motion && dt > TIME_EPS && v.is_finite()).then_some(v)
            }
            _ => None,
        };
        out.push(speed);
    }
    out
}

/// The TCP speed at each trace sample ([`tcp_speeds`]) and the
/// [`PathStats`] of a run: one computation for a backup's run
/// ([`ImportedCell::simulate`]) and a station's ([`station_path_stats`]),
/// so both Run tabs show the same Closest approaches. `tcp` in any one
/// frame (speeds do not depend on it), `motions` sorted by time.
#[must_use]
pub fn run_path_stats(
    robot: &RobotModel,
    trajectory: &[TrajSample],
    tcp: &[(f64, DVec3)],
    motions: &[MotionSpan],
) -> (Vec<Option<f64>>, PathStats) {
    let speeds = tcp_speeds(tcp, motions);
    let stats = PathStats::of(robot, trajectory, tcp, &speeds, motions);
    (speeds, stats)
}

/// The timed instructions of a station's run, for [`run_path_stats`]: a
/// station knows no moves by position as a backup's build does, so an
/// instruction that took time is a motion of the program's one tool (a
/// wait does not move the TCP, so it adds no speed), and it is linear or
/// circular when the run reported its closest approaches
/// ([`RunReport::closest`], one per executed `MoveL` / `MoveC`). A program
/// written in the RAPID tab that changes tools between back-to-back moves
/// would show the tool change as a speed here.
#[must_use]
pub fn station_motions(report: &RunReport) -> Vec<MotionSpan> {
    let cartesian: std::collections::HashSet<(usize, usize)> = report
        .closest
        .iter()
        .map(|c| (c.span.start, c.span.end))
        .collect();
    let mut motions: Vec<MotionSpan> = report
        .marks
        .iter()
        .filter(|m| m.t_end > m.t_start + TIME_EPS)
        .map(|m| MotionSpan {
            t_start: m.t_start,
            t_end: m.t_end,
            cartesian: cartesian.contains(&(m.span.start, m.span.end)),
            tool: Some(0),
        })
        .collect();
    motions.sort_by(|a, b| a.t_start.total_cmp(&b.t_start));
    motions
}

/// The [`PathStats`] of a station's run (its report as the virtual
/// controller gave it; the TCP trace stays in the robot's base frame).
#[must_use]
pub fn station_path_stats(robot: &RobotModel, report: &RunReport) -> PathStats {
    let tcp: Vec<(f64, DVec3)> = report.tcp_trace.iter().map(|s| (s.t, s.pos)).collect();
    run_path_stats(robot, &report.trajectory, &tcp, &station_motions(report)).1
}

/// One executed instruction, located in the cell's files.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarkAt {
    /// Virtual start time (s).
    pub t_start: f64,
    /// Virtual end time (s).
    pub t_end: f64,
    /// Where the instruction is written.
    pub at: Option<At>,
    /// The routine it belongs to (index into [`CellBuild::routines`]).
    pub routine: Option<usize>,
    /// The move it is, when it is one (index into [`CellBuild::moves`]).
    pub mv: Option<usize>,
}

/// What a run of the task means for the cell, beyond the raw report.
#[derive(Debug, Clone, PartialEq)]
pub struct RunInsights {
    /// The entry that ran.
    pub entry: String,
    /// The cell revision it ran on.
    pub revision: u64,
    /// The run ended without an error.
    pub clean: bool,
    /// Wall-clock duration of the simulation (s).
    pub wall_s: f64,
    /// Statistics.
    pub stats: RunStats,
    /// Executed instructions in execution order, located.
    pub marks: Vec<MarkAt>,
    /// Where the run failed, when it did.
    pub error_at: Option<At>,
    /// The TCP trace in world coordinates.
    pub tcp_world: Vec<(f64, DVec3)>,
    /// TCP speed arriving at each trace sample (mm/s), aligned with
    /// `tcp_world` ([`tcp_speeds`]).
    pub tcp_speed: Vec<Option<f64>>,
    /// Closest approaches to singularity and joint limits, peak speed.
    pub path: PathStats,
    /// How close each executed `MoveL` / `MoveC` came to each singularity
    /// ([`RunReport::closest`], copied): what `motion.singularities` and the
    /// Run tab list per move.
    pub closest: Vec<exec::MoveClosest>,
    /// Linear and circular moves far slower than their speed data, the
    /// most time lost first ([`slow_moves`]).
    pub slow: Vec<SlowMove>,
    /// Where the run started.
    pub start: RunStart,
    /// The settings the run was started with (before a warm start's
    /// first run).
    pub settings: RunSettings,
}

impl RunInsights {
    /// The instruction running at virtual time `t` (the last one started
    /// at or before `t`).
    #[must_use]
    pub fn mark_at(&self, t: f64) -> Option<&MarkAt> {
        let after = self.marks.partition_point(|m| m.t_start <= t);
        self.marks.get(after.checked_sub(1)?)
    }
}

/// A prepared run, independent of the cell: it can run on another thread.
#[derive(Debug, Clone)]
pub struct SimJob {
    module: ModuleIr,
    robot: RobotModel,
    opts: ExecOptions,
    build: CellBuild,
    lines: Vec<LineIndex>,
    revision: u64,
    base: Pose,
    warm_start: bool,
    /// The settings it was made with (a warm start changes `opts`).
    settings: RunSettings,
}

impl SimJob {
    /// Set to stop the run (another thread may; it ends at its next
    /// instruction with the error `stopped`).
    #[must_use]
    pub fn stop_flag(&self) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
        self.opts.stop.clone()
    }

    /// The virtual time the run has reached, in milliseconds (read from
    /// another thread while it runs).
    #[must_use]
    pub fn progress(&self) -> Option<std::sync::Arc<std::sync::atomic::AtomicU64>> {
        self.opts.progress_ms.clone()
    }

    /// Run on the virtual controller (twice for a warm start: the report
    /// is the second, measured run).
    #[must_use]
    pub fn run(mut self) -> (RunReport, RunInsights) {
        let started = std::time::Instant::now();
        let mut start = RunStart::Given;
        if self.warm_start {
            let first = exec::execute(&self.module, &self.robot, &self.opts);
            if first.error.is_none() {
                self.opts.start_joints = first.final_joints;
                start = RunStart::AfterFirstRun;
            } else {
                start = RunStart::FirstRunFailed;
            }
        }
        let report = exec::execute(&self.module, &self.robot, &self.opts);
        let wall_s = started.elapsed().as_secs_f64();
        let mut insights = insights(&self, &report, wall_s, self.opts.speed_override);
        insights.start = start;
        (report, insights)
    }

    /// The program, the robot and the run options of the job: what a
    /// controller that hosts the backup's program is loaded with
    /// ([`crate::vcbuild::open_program`]), so that it runs what
    /// [`SimJob::run`] runs.
    #[must_use]
    pub fn program_parts(&self) -> (&ModuleIr, &RobotModel, &ExecOptions) {
        (&self.module, &self.robot, &self.opts)
    }

    /// The revision of the cell the job was prepared from.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// What a run of this job's program means for the cell when the run
    /// was made elsewhere (on a hosted controller): the insights
    /// [`SimJob::run`] gives for its own run. `start_override` is the
    /// speed override the run started with, as a fraction (the changes
    /// made during the run are in the report): the insights' settings
    /// name it, whatever override the job was prepared with.
    #[must_use]
    pub fn insights_of(&self, report: &RunReport, wall_s: f64, start_override: f64) -> RunInsights {
        let mut insights = insights(self, report, wall_s, start_override);
        insights.settings.speed_override = start_override;
        insights
    }
}

/// What an export wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportOutcome {
    /// The written backup.
    pub dest: PathBuf,
    /// Files in it.
    pub files: usize,
    /// Paths inside it whose content changed.
    pub changed: Vec<String>,
    /// The change report.
    pub report: String,
    /// Where the change report was written (next to the backup).
    pub report_path: PathBuf,
}

/// The last run of the cell, for the change report.
#[derive(Debug, Clone, PartialEq)]
struct RunRecord {
    revision: u64,
    entry: String,
    clean: bool,
    cycle_s: f64,
}

/// One undo step: the module texts before it.
#[derive(Debug, Clone)]
struct Snapshot {
    texts: Vec<(usize, String)>,
    edits_len: usize,
}

/// One redo step: the module texts an undo took back, and its edit log.
#[derive(Debug, Clone)]
struct RedoStep {
    texts: Vec<(usize, String)>,
    log: Vec<String>,
}

/// A replacement of a span of one module's text.
#[derive(Debug, Clone)]
struct Patch {
    module: usize,
    span: Span,
    text: String,
}

/// An imported controller backup with its motion task.
#[derive(Debug, Clone)]
pub struct ImportedCell {
    /// Where the backup was read from.
    pub origin: PathBuf,
    backup: Irc5Backup,
    /// The task shown and run (`T_ROB1`).
    pub task_name: String,
    /// `RobotWare Version:` from the backup's index (`6.10.01.00`).
    pub robotware: Option<String>,
    target: Option<Target>,
    /// The robot type line from the index.
    pub robot_type: Option<String>,
    /// The robot is one OpenStation models (or the index names none).
    pub robot_modeled: bool,
    /// The catalog robot the cell is shown and simulated with: the one the
    /// robot type line names, else the IRB 4600-40/2.55 (as before the
    /// catalog; with a line that names no catalog robot `robot_modeled` is
    /// false and nothing is simulated).
    pub robot_desc: &'static RobotDescription,
    robot: RobotModel,
    /// The robot base in world coordinates.
    pub base: Pose,
    /// The task's modules, in index order.
    pub modules: Vec<CellModule>,
    /// Facts about the import worth showing.
    pub notes: Vec<String>,
    /// The current build.
    pub build: CellBuild,
    /// Response time of simulated inputs (s); `None` makes an unanswered
    /// wait an error (assumption A30).
    pub response_s: Option<f64>,
    /// The last run's insights (program pointer, statistics).
    pub insights: Option<RunInsights>,
    /// The I/O configuration from `SYSPAR/EIO.cfg`; `None` when the
    /// backup has none.
    pub io: Option<IoConfig>,
    edits: Vec<String>,
    history: Vec<Snapshot>,
    redo: Vec<RedoStep>,
    revision: u64,
    last_run: Option<RunRecord>,
    /// Where long edits report how far they are (work on another thread).
    progress: Option<std::sync::Arc<crate::jobs::Progress>>,
}

// ---------------------------------------------------------------------------
// Import and build

impl ImportedCell {
    /// Read a backup (folder or `.tar`) and build its motion task: the task
    /// named `T_ROB1`, else the first task with program modules.
    ///
    /// # Errors
    /// [`CellError::Backup`] when the backup cannot be read,
    /// [`CellError::NoMotionTask`] when no task has program modules. A task
    /// that does not build is *not* an error: the build's diagnostics say
    /// what is wrong.
    pub fn open(path: &Path) -> Result<Self, CellError> {
        let backup = Irc5Backup::open(path).map_err(|e| CellError::Backup(e.to_string()))?;
        Self::from_backup(backup, path)
    }

    /// The same backup without the motion task's program modules other
    /// than `keep` (system modules stay): their files go, and so do their
    /// lines in the backup's index.
    ///
    /// # Errors
    /// [`CellError`] when the copy cannot be made or built.
    pub fn only_program_module(&self, keep: usize) -> Result<Self, CellError> {
        let drop: Vec<String> = self
            .modules
            .iter()
            .enumerate()
            .filter(|(i, m)| *i != keep && m.kind == ModuleKind::Program)
            .map(|(_, m)| m.path.clone())
            .collect();
        let backup = self
            .backup
            .without_files(&drop)
            .map_err(|e| CellError::Backup(e.to_string()))?;
        Self::from_backup(backup, &self.origin)
    }

    /// Build a cell from a backup already read.
    fn from_backup(backup: Irc5Backup, path: &Path) -> Result<Self, CellError> {
        let has_program =
            |t: &irc5::TaskInfo| t.modules.iter().any(|m| m.kind == ModuleKind::Program);
        let tasks = backup.tasks();
        let task = tasks
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case("T_ROB1") && has_program(t))
            .or_else(|| tasks.iter().find(|t| has_program(t)))
            .ok_or(CellError::NoMotionTask)?;
        let task_name = task.name.clone();
        let mut notes = Vec::new();
        for other in tasks.iter().filter(|t| t.dir != task.dir) {
            notes.push(format!(
                "Task {} ({} module(s)) is kept unchanged and not simulated: OpenStation runs \
                 the motion task only.",
                other.name,
                other.modules.len()
            ));
        }
        for missing in &task.missing {
            notes.push(format!(
                "The backup's index lists {missing} for task {}, but the file is missing.",
                task.name
            ));
        }
        let mut modules = Vec::new();
        for m in &task.modules {
            let Some(bytes) = backup.file(&m.path) else {
                notes.push(format!("{} could not be read from the backup.", m.path));
                continue;
            };
            let (text, encoding) = irc5::decode_text(bytes);
            modules.push(CellModule {
                path: m.path.clone(),
                file_name: m.file_name.clone(),
                kind: m.kind,
                encoding,
                original: text.clone(),
                text,
            });
        }

        let info = backup.info();
        let robotware = info.robotware_version.clone();
        let target = match robotware.as_deref() {
            Some(v) => {
                // RobotWare versions are written with four components
                // (6.10.01.00); a check target takes major.minor.revision.
                let three: Vec<&str> = v.split('.').take(3).collect();
                match Target::parse(&three.join(".")) {
                    Ok(t) => Some(t),
                    Err(e) => {
                        notes.push(format!(
                            "RobotWare {v} is not a known check target ({e}); the program is \
                             checked against every RobotWare on file."
                        ));
                        None
                    }
                }
            }
            None => {
                notes.push(
                    "The backup's index names no RobotWare version; the program is checked \
                     against every RobotWare on file."
                        .to_owned(),
                );
                None
            }
        };
        let robot_type = info.robot_type().map(str::to_owned);
        // ASSUMPTION: A41 - a backup names its robot by the product
        // specification's designation followed by a revision suffix
        // (`robots::for_product_line`); seen for the IRB 4600-40/2.55 only.
        let (robot_desc, robot_modeled) = match robot_type.as_deref() {
            Some(t) => match robots::for_product_line(t) {
                Some(d) => (d, true),
                None => (&robots::IRB4600_40_255, false),
            },
            None => {
                notes.push(format!(
                    "The backup's index names no robot type; the cell is simulated as an \
                     {}.",
                    robots::IRB4600_40_255.name
                ));
                (&robots::IRB4600_40_255, true)
            }
        };
        let base = robot_base(&backup, &mut notes);
        let robot = RobotModel::from_description(robot_desc);
        let build = build(&modules, target.as_ref(), &robot, base);
        let io = backup
            .file(EIO_CFG)
            .map(|bytes| IoConfig::parse(&irc5::decode_text(bytes).0));
        match &io {
            None => notes.push(format!(
                "The backup has no {EIO_CFG}: the program's signals are not checked."
            )),
            Some(io) if io.unreadable > 0 => notes.push(format!(
                "{} line(s) of {EIO_CFG} could not be read; signals there may be missing from \
                 the I/O check (assumption A33).",
                io.unreadable
            )),
            Some(_) => {}
        }
        Ok(Self {
            origin: path.to_path_buf(),
            backup,
            task_name,
            robotware,
            target,
            robot_type,
            robot_modeled,
            robot_desc,
            robot,
            base,
            modules,
            notes,
            build,
            response_s: Some(DEFAULT_RESPONSE_S),
            insights: None,
            io,
            edits: Vec::new(),
            history: Vec::new(),
            redo: Vec::new(),
            revision: 0,
            last_run: None,
            progress: None,
        })
    }

    /// The robot model the cell is simulated with.
    #[must_use]
    pub fn robot(&self) -> &RobotModel {
        &self.robot
    }

    /// The backup's robot as the user should read it: the catalog name
    /// when its robot line names a catalog robot, else the line itself
    /// marked as not modelled (the 3D robot is then only a stand-in).
    #[must_use]
    pub fn robot_label(&self) -> String {
        if self.robot_modeled {
            crate::modeling::robot_name(self.robot_desc)
        } else {
            crate::paths::fill(
                crate::i18n::tw(crate::i18n::WorkText::BackupRobotNotModelled),
                &[&self.robot_type.as_deref().unwrap_or("?")],
            )
        }
    }

    /// The program's signal instructions checked against EIO.cfg: per
    /// signal use (index into [`CellBuild::signal_uses`]), what is wrong.
    /// Empty when the backup has no EIO.cfg (nothing to check against).
    #[must_use]
    pub fn io_issues(&self) -> Vec<(usize, IoIssue)> {
        let Some(io) = &self.io else {
            return Vec::new();
        };
        self.build
            .signal_uses
            .iter()
            .enumerate()
            .filter_map(|(i, u)| {
                let issue = match io.signal(&u.signal) {
                    None => IoIssue::NotConfigured,
                    Some(s) => {
                        let expected = SignalKind::expected_by(&u.instruction)?;
                        if expected == s.kind {
                            return None;
                        }
                        IoIssue::WrongKind {
                            expected,
                            configured: s.kind.clone(),
                        }
                    }
                };
                Some((i, issue))
            })
            .collect()
    }

    /// Folder or `.tar`.
    #[must_use]
    pub fn source_kind(&self) -> SourceKind {
        self.backup.kind()
    }

    /// The backup as it was read, held in memory (the `.tar` bytes or the
    /// folder's files), without the edits made since: a station backup
    /// copies it from here, not from `origin` on disk.
    #[must_use]
    pub fn backup_source(&self) -> irc5::Source<'_> {
        self.backup.source()
    }

    /// The edits made since import, oldest first, in words.
    #[must_use]
    pub fn edits(&self) -> &[String] {
        &self.edits
    }

    /// Counts every change to the module texts (edits, undo, revert).
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Some module differs from the backup.
    #[must_use]
    pub fn is_changed(&self) -> bool {
        self.modules.iter().any(CellModule::is_changed)
    }

    /// The world frame of a frame reference (`None` when unresolved).
    #[must_use]
    pub fn frame_world(&self, frame: &FrameRef) -> Option<Pose> {
        match frame {
            FrameRef::World => Some(Pose::IDENTITY),
            FrameRef::Frame(i) => self.build.frames.get(*i).map(|f| f.world),
            FrameRef::Unresolved(_) => None,
        }
    }

    /// A display name for a frame reference.
    #[must_use]
    pub fn frame_name(&self, frame: &FrameRef) -> String {
        match frame {
            FrameRef::World => "wobj0".to_owned(),
            FrameRef::Frame(i) => self
                .build
                .frames
                .get(*i)
                .map_or_else(|| "?".to_owned(), |f| f.name.clone()),
            FrameRef::Unresolved(name) => name.clone(),
        }
    }

    /// `Module.mod:12` for a location.
    #[must_use]
    pub fn describe_at(&self, at: Option<At>) -> String {
        match at.and_then(|a| self.modules.get(a.module).map(|m| (m, a.line))) {
            Some((m, line)) => format!("{}:{line}", m.file_name),
            None => "the task image".to_owned(),
        }
    }

    /// The text of the line at `at`, trimmed.
    #[must_use]
    pub fn line_text(&self, at: At) -> String {
        self.modules.get(at.module).map_or_else(String::new, |m| {
            LineIndex::new(&m.text)
                .line_text(&m.text, at.line)
                .trim()
                .to_owned()
        })
    }

    fn rebuild(&mut self) {
        if let Some(p) = &self.progress {
            p.set_phase("Building the program");
        }
        self.build = build(&self.modules, self.target.as_ref(), &self.robot, self.base);
    }

    /// Report how far long edits are to `progress` (work on another
    /// thread), or to nothing.
    pub fn set_progress(&mut self, progress: Option<std::sync::Arc<crate::jobs::Progress>>) {
        self.progress = progress;
    }

    /// Step `done` of `total` of a long edit; an error when stopping was
    /// asked for (nothing has changed yet then).
    fn step(&self, phase: &str, done: usize, total: usize) -> Result<(), CellError> {
        if let Some(p) = &self.progress {
            if p.cancelled() {
                return Err(CellError::Nothing("stopped: nothing changed".to_owned()));
            }
            if done == 0 {
                p.set_phase(phase);
                p.set_total(total);
            }
            p.set_done(done);
        }
        Ok(())
    }

    fn require_built(&self) -> Result<(), CellError> {
        if self.build.is_clean() {
            Ok(())
        } else {
            Err(CellError::NotBuilt {
                errors: self.build.errors().max(1),
            })
        }
    }
}

/// The robot base in world coordinates, from the backup's `SYSPAR/MOC.cfg`
/// (the base frame of its `ROBOT` instance, `backup::cfg::robot_base_frames`),
/// with a note saying where it came from. Programmed positions are related
/// to the world frame (System parameters, p. 478), so the virtual
/// controller, reach checks and drawing all go through this pose.
///
/// The world origin when MOC.cfg is missing, defines no robot or sets no
/// base frame (the defaults are not written in a cfg file; A32 for this
/// "absent" case), and when the values cannot be used (the note names the
/// attribute).
// ASSUMPTION: A-moc - with several ROBOT instances the first is the
// motion task's robot (the task to mechanical unit group to robot chain
// is not read), and a base moved by another unit stays where MOC.cfg puts
// it. docs/decisions.md, package M7-a4.
fn robot_base(backup: &Irc5Backup, notes: &mut Vec<String>) -> Pose {
    use crate::i18n::{WorkText as W, fill, tw};
    let Some(bytes) = backup.file(MOC_CFG) else {
        notes.push(tw(W::BaseNoMoc).to_owned());
        return Pose::IDENTITY;
    };
    let moc = backup::cfg::CfgFile::parse(&irc5::decode_text(bytes).0);
    let frames = backup::cfg::robot_base_frames(&moc);
    let Some(first) = frames.first() else {
        notes.push(tw(W::BaseNoRobot).to_owned());
        return Pose::IDENTITY;
    };
    let shown = |name: &str| {
        if name.is_empty() {
            "?".to_owned()
        } else {
            name.to_owned()
        }
    };
    if frames.len() > 1 {
        let names: Vec<String> = frames
            .iter()
            .map(|f| match f {
                Ok(b) => shown(&b.robot),
                Err((robot, _)) => shown(robot),
            })
            .collect();
        notes.push(fill(
            tw(W::BaseSeveralRobots),
            &[&frames.len().to_string(), &names.join(", ")],
        ));
    }
    let frame = match first {
        Ok(frame) => frame,
        Err((robot, e)) => {
            notes.push(fill(tw(W::BaseUnusable), &[&shown(robot), &e.to_string()]));
            return Pose::IDENTITY;
        }
    };
    let base = if frame.written {
        let [w, x, y, z] = frame.quat_wxyz;
        let pose = Pose {
            translation: DVec3::from_array(frame.pos_m) * 1000.0,
            rotation: DQuat::from_xyzw(x, y, z, w),
        };
        let mm = |v: f64| format!("{v:.1}");
        let (x_mm, y_mm, z_mm) = (
            mm(pose.translation.x),
            mm(pose.translation.y),
            mm(pose.translation.z),
        );
        let note = match base_turn(pose.rotation) {
            Some((angle_deg, axis)) => fill(
                tw(W::BaseFromMoc),
                &[
                    &shown(&frame.robot),
                    &x_mm,
                    &y_mm,
                    &z_mm,
                    &format!("{angle_deg:.2}"),
                    &format!("{:.3}, {:.3}, {:.3}", axis.x, axis.y, axis.z),
                ],
            ),
            None => fill(
                tw(W::BaseFromMocNoTurn),
                &[&shown(&frame.robot), &x_mm, &y_mm, &z_mm],
            ),
        };
        notes.push(note);
        pose
    } else {
        notes.push(fill(tw(W::BaseDefault), &[&shown(&frame.robot)]));
        Pose::IDENTITY
    };
    if let Some(unit) = &frame.moved_by {
        notes.push(fill(tw(W::BaseMovedBy), &[unit]));
    }
    if !frame.unread.is_empty() {
        notes.push(fill(tw(W::BaseUnread), &[&frame.unread.join(", ")]));
    }
    base
}

/// The base's turn for the note: (angle in degrees, unit axis), or `None`
/// when the note would show 0.00 degrees (below 0.005 degrees, the note's
/// display precision; an OpenStation choice). The angle is
/// `2 atan2(|xyz|, |w|)`, which stays exact for small turns on every system.
fn base_turn(rotation: DQuat) -> Option<(f64, DVec3)> {
    let v = DVec3::new(rotation.x, rotation.y, rotation.z);
    let len = v.length();
    let angle_deg = (2.0 * len.atan2(rotation.w.abs())).to_degrees();
    if angle_deg.is_nan() || angle_deg < 0.005 {
        return None;
    }
    let axis = if rotation.w < 0.0 { -v / len } else { v / len };
    Some((angle_deg, axis))
}

/// Build RAPID module texts (file name, text) the way a backup's task is
/// built — link, parse, check and lower for the RobotWare, then outline and
/// place everything in world coordinates — without a backup: the station's
/// own code (Code ▸ Sync to station).
#[must_use]
pub fn build_texts(
    texts: &[(String, String)],
    target: Option<&Target>,
    robot: &RobotModel,
) -> CellBuild {
    let modules: Vec<CellModule> = texts
        .iter()
        .map(|(name, text)| CellModule {
            path: name.clone(),
            file_name: name.clone(),
            kind: backup::irc5::ModuleKind::Program,
            encoding: backup::irc5::TextEncoding::Utf8,
            original: text.clone(),
            text: text.clone(),
        })
        .collect();
    // The base only places MoveAbsJ end poses, which Code to Station leaves
    // in the code (`codesync`): those stay in the robot's base frame here.
    build(&modules, target, robot, Pose::IDENTITY)
}

/// Build the task: link, parse, check and lower for the target RobotWare,
/// then outline and place everything in world coordinates (`base` is the
/// robot base in world coordinates, for poses reached by axis angles).
fn build(
    modules: &[CellModule],
    target: Option<&Target>,
    robot: &RobotModel,
    base: Pose,
) -> CellBuild {
    let inputs: Vec<TaskModule<'_>> = modules
        .iter()
        .map(|m| TaskModule {
            name: &m.file_name,
            source: &m.text,
        })
        .collect();
    let image = task::merge(&inputs);
    let lines: Vec<LineIndex> = modules.iter().map(|m| LineIndex::new(&m.text)).collect();
    let mut diagnostics: Vec<CellDiagnostic> = image
        .skipped
        .iter()
        .map(|s| CellDiagnostic {
            at: Some(At {
                module: s.module,
                line: 1,
            }),
            col: 1,
            severity: Severity::Error,
            message: s.reason.clone(),
        })
        .collect();
    let locate = |d: &Diagnostic| -> CellDiagnostic {
        let (at, col) = match image.locate_span(d.span) {
            Some((m, local)) => match (modules.get(m), lines.get(m)) {
                (Some(module), Some(index)) => {
                    let (line, col) = index.line_col(&module.text, local.start);
                    (Some(At { module: m, line }), col)
                }
                _ => (None, 1),
            },
            None => (None, 1),
        };
        CellDiagnostic {
            at,
            col,
            severity: d.severity,
            message: d.message.clone(),
        }
    };
    let parsed = match target {
        Some(t) => parser::parse_module_for(&image.source, t),
        None => parser::parse_module(&image.source),
    };
    diagnostics.extend(parsed.diagnostics.iter().map(&locate));
    let mut module = None;
    if let Some(ast) = parsed.module
        && !diagnostics.iter().any(|d| d.severity == Severity::Error)
    {
        let checked = match target {
            Some(t) => check::check_module_for(&ast, t),
            None => check::check_module(&ast),
        };
        diagnostics.extend(checked.iter().map(&locate));
        if !diagnostics.iter().any(|d| d.severity == Severity::Error) {
            let lowered = lower::lower_module(&ast);
            diagnostics.extend(lowered.diagnostics.iter().map(&locate));
            if !diagnostics.iter().any(|d| d.severity == Severity::Error) {
                module = lowered.module;
            }
        }
    }
    let mut out = CellBuild {
        image,
        diagnostics,
        module: None,
        outline: ProgramOutline::default(),
        frames: Vec::new(),
        tools: Vec::new(),
        targets: Vec::new(),
        routines: Vec::new(),
        moves: Vec::new(),
        signal_uses: Vec::new(),
        notes: Vec::new(),
    };
    if let Some(ir) = module {
        out.outline = inspect::outline(&ir, robot);
        place(&mut out, &ir, modules, &lines, robot, base);
        out.module = Some(ir);
    }
    out
}

fn to_lexer_span(s: pir::Span) -> Span {
    Span {
        start: s.start,
        end: s.end,
    }
}

/// Where an image span is written.
fn at_of(image: &TaskImage, lines: &[LineIndex], span: pir::Span) -> Option<At> {
    let (module, local) = image.locate_span(to_lexer_span(span))?;
    let line = lines.get(module)?.line_of(local.start);
    Some(At { module, line })
}

/// A signal instruction, located, with its instruction word as written.
fn signal_use(
    image: &TaskImage,
    lines: &[LineIndex],
    signal: &str,
    routine: usize,
    span: pir::Span,
) -> SignalUse {
    let instruction = image
        .source
        .get(span.start..)
        .map(|s| {
            s.chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect()
        })
        .unwrap_or_default();
    SignalUse {
        signal: signal.to_owned(),
        instruction,
        routine,
        at: at_of(image, lines, span),
    }
}

/// An image span as a span of a module's text.
fn local_of(image: &TaskImage, span: pir::Span) -> Option<(usize, Span)> {
    image.locate_span(to_lexer_span(span))
}

/// True for a literal number, possibly negated.
fn is_number(expr: &ExprIr) -> bool {
    match expr {
        ExprIr::Lit {
            value: LitIr::Num(_),
            ..
        } => true,
        ExprIr::Unary {
            op: UnOpIr::Neg,
            operand,
            ..
        } => matches!(
            operand.as_ref(),
            ExprIr::Lit {
                value: LitIr::Num(_),
                ..
            }
        ),
        _ => false,
    }
}

/// The aggregate at `path` inside a data initializer, when every leaf of
/// it is a literal number: something a patch can rewrite as a value.
fn numeric_aggregate<'m>(init: &'m ExprIr, path: &[usize]) -> Option<&'m ExprIr> {
    let mut expr = init;
    for &i in path {
        let ExprIr::Aggregate { items, .. } = expr else {
            return None;
        };
        expr = items.get(i)?;
    }
    let ExprIr::Aggregate { items, .. } = expr else {
        return None;
    };
    items.iter().all(is_number).then_some(expr)
}

fn decode_pose_at(v: &Value, i: usize) -> Option<Pose> {
    value::decode_pose(v.as_aggregate().ok()?.get(i)?).ok()
}

/// Fill frames, tools, targets, routines and moves from the outline.
fn place(
    out: &mut CellBuild,
    ir: &ModuleIr,
    modules: &[CellModule],
    lines: &[LineIndex],
    robot: &RobotModel,
    base: Pose,
) {
    let image = &out.image;
    let editable = |data: usize, paths: &[&[usize]]| -> bool {
        let Some(init) = ir.data.get(data).and_then(|d| d.init.as_ref()) else {
            return false;
        };
        paths.iter().all(|p| {
            numeric_aggregate(init, p)
                .and_then(|e| local_of(image, e.span()))
                .is_some_and(|(m, span)| {
                    modules
                        .get(m)
                        .and_then(|module| module.text.get(span.start..span.end))
                        .is_some_and(|t| t.starts_with('[') && t.ends_with(']'))
                })
        })
    };

    let mut frame_of_data = HashMap::new();
    let mut tool_of_data = HashMap::new();
    let mut target_of_data = HashMap::new();
    let mut skipped_targets = 0usize;
    for d in &out.outline.data {
        let at = at_of(image, lines, d.span);
        match d.type_name.as_str() {
            "wobjdata" if !d.is_array => {
                let Some(v) = &d.value else { continue };
                let (Ok(w), Some(user), Some(object)) = (
                    value::decode_wobjdata(v),
                    decode_pose_at(v, 3),
                    decode_pose_at(v, 4),
                ) else {
                    continue;
                };
                frame_of_data.insert(d.index, out.frames.len());
                out.frames.push(CellFrame {
                    name: d.name.display.clone(),
                    data: d.index,
                    at,
                    user,
                    object,
                    world: w.object_frame,
                    robhold: w.robhold,
                    ufprog: w.ufprog,
                    editable: editable(d.index, &[&[3, 0], &[3, 1]]),
                });
            }
            "tooldata" if !d.is_array => {
                let Some(Ok(t)) = d.value.as_ref().map(value::decode_tooldata) else {
                    continue;
                };
                tool_of_data.insert(d.index, out.tools.len());
                out.tools.push(CellTool {
                    name: d.name.display.clone(),
                    data: Some(d.index),
                    at,
                    tframe: t.tframe,
                    robhold: t.robhold,
                });
            }
            "robtarget" => {
                let decoded = (!d.is_array)
                    .then_some(d.value.as_ref())
                    .flatten()
                    .map(value::decode_robtarget);
                let Some(Ok(rt)) = decoded else {
                    skipped_targets += 1;
                    continue;
                };
                target_of_data.insert(d.index, out.targets.len());
                out.targets.push(CellTarget {
                    name: d.name.display.clone(),
                    data: d.index,
                    at,
                    storage: d.storage,
                    local: rt.pose(),
                    robconf: rt.robconf,
                    frame: FrameRef::World,
                    tool: None,
                    world: None,
                    uses: 0,
                    mixed_frames: false,
                    editable: editable(d.index, &[&[0], &[1]]),
                });
            }
            _ => {}
        }
    }
    if skipped_targets > 0 {
        out.notes.push(format!(
            "{skipped_targets} robtarget declaration(s) are arrays or have no static value; \
             they are not drawn."
        ));
    }

    let ctx = Placing {
        frames: &out.frames,
        frame_of_data: &frame_of_data,
        tool_of_data: &tool_of_data,
        target_of_data: &target_of_data,
        robot,
        base,
        image,
        lines,
    };
    for r in &out.outline.routines {
        let routine = out.routines.len();
        let first_move = out.moves.len();
        let mut calls = Vec::new();
        let mut order = Vec::new();
        let mut signals = Vec::new();
        let mut waits = 0;
        let mut prev_end: Option<Pose> = None;
        for step in &r.steps {
            match step {
                Step::Motion(m) => {
                    let mv = motion(&ctx, m, routine, &mut out.tools, prev_end);
                    for index in [mv.target, mv.via].into_iter().flatten() {
                        if let Some(t) = out.targets.get_mut(index) {
                            if t.uses == 0 {
                                t.frame = mv.frame.clone();
                                t.tool =
                                    resolve_tool(m.tool.as_ref(), &tool_of_data, &mut out.tools);
                            } else if t.frame != mv.frame {
                                t.mixed_frames = true;
                            }
                            t.uses += 1;
                        }
                    }
                    prev_end = mv.to;
                    order.push(CellStep::Move(out.moves.len()));
                    out.moves.push(mv);
                }
                Step::Call {
                    name, signal, span, ..
                } => {
                    calls.push(name.clone());
                    order.push(CellStep::Call(name.clone()));
                    if let Some(signal) = signal {
                        out.signal_uses
                            .push(signal_use(image, lines, signal, routine, *span));
                    }
                }
                Step::SetSignal { signal, span, .. } => {
                    if !signals.contains(signal) {
                        signals.push(signal.clone());
                    }
                    out.signal_uses
                        .push(signal_use(image, lines, signal, routine, *span));
                }
                Step::WaitSignal { signal, span } => {
                    waits += 1;
                    out.signal_uses
                        .push(signal_use(image, lines, signal, routine, *span));
                }
                Step::WaitTime { .. } => {}
            }
        }
        out.routines.push(CellRoutine {
            name: r.name.display.clone(),
            at: at_of(image, lines, r.span),
            runnable: r.runnable,
            has_branches: r.has_branches,
            moves: first_move..out.moves.len(),
            calls,
            order,
            signals,
            waits,
            span: r.span,
        });
    }

    // World poses: through the work object of each target's first use.
    let frames = out.frames.clone();
    for t in &mut out.targets {
        let frame = match &t.frame {
            FrameRef::World => Some(Pose::IDENTITY),
            FrameRef::Frame(i) => frames.get(*i).map(|f| f.world),
            FrameRef::Unresolved(_) => None,
        };
        t.world = frame.map(|f| f.compose(t.local));
    }
}

/// What placing moves needs from the build so far.
struct Placing<'a> {
    frames: &'a [CellFrame],
    frame_of_data: &'a HashMap<usize, usize>,
    tool_of_data: &'a HashMap<usize, usize>,
    target_of_data: &'a HashMap<usize, usize>,
    robot: &'a RobotModel,
    /// The robot base in world coordinates.
    base: Pose,
    image: &'a TaskImage,
    lines: &'a [LineIndex],
}

/// The tool a move uses (index into `tools`); `tool0` when none is given.
fn resolve_tool(
    op: Option<&Operand>,
    tool_of_data: &HashMap<usize, usize>,
    tools: &mut Vec<CellTool>,
) -> Option<usize> {
    match op {
        None => Some(ensure_tool0(tools)),
        Some(op) => match op.data.and_then(|d| tool_of_data.get(&d)) {
            Some(&i) => Some(i),
            None if op.name.eq_ignore_ascii_case("tool0") => Some(ensure_tool0(tools)),
            None => None,
        },
    }
}

/// The work object a move is programmed in.
fn resolve_frame(op: Option<&Operand>, frame_of_data: &HashMap<usize, usize>) -> FrameRef {
    match op {
        None => FrameRef::World,
        Some(op) => match op.data.and_then(|d| frame_of_data.get(&d)) {
            Some(&i) => FrameRef::Frame(i),
            None if op.name.eq_ignore_ascii_case("wobj0") => FrameRef::World,
            None => FrameRef::Unresolved(op.name.clone()),
        },
    }
}

fn ensure_tool0(tools: &mut Vec<CellTool>) -> usize {
    if let Some(i) = tools
        .iter()
        .position(|t| t.data.is_none() && t.name.eq_ignore_ascii_case("tool0"))
    {
        return i;
    }
    tools.push(CellTool {
        name: "tool0".to_owned(),
        data: None,
        at: None,
        tframe: Pose::IDENTITY,
        robhold: true,
    });
    tools.len() - 1
}

/// One move of the outline, placed in world coordinates.
fn motion(
    ctx: &Placing<'_>,
    m: &MotionStep,
    routine: usize,
    tools: &mut Vec<CellTool>,
    prev_end: Option<Pose>,
) -> CellMove {
    let frame = resolve_frame(m.wobj.as_ref(), ctx.frame_of_data);
    let frame_world = match &frame {
        FrameRef::World => Some(Pose::IDENTITY),
        FrameRef::Frame(i) => ctx.frames.get(*i).map(|f| f.world),
        // A computed work object: use its static value when there is one.
        FrameRef::Unresolved(_) => m
            .wobj
            .as_ref()
            .and_then(|w| w.value.as_ref())
            .and_then(|v| value::decode_wobjdata(v).ok())
            .map(|w| w.object_frame),
    };
    let tool =
        resolve_tool(m.tool.as_ref(), ctx.tool_of_data, tools).and_then(|i| tools.get(i).cloned());
    let cartesian = |op: &Operand| -> Option<Pose> {
        let rt = value::decode_robtarget(op.value.as_ref()?).ok()?;
        Some(frame_world?.compose(rt.pose()))
    };
    let joints = match m.kind {
        MotionKind::JointAbsolute => m
            .target
            .value
            .as_ref()
            .and_then(|v| value::decode_jointtarget(v).ok())
            .map(|deg| deg.map(f64::to_radians)),
        _ => None,
    };
    let to = match m.kind {
        // Joint targets: forward kinematics gives the flange in the robot's
        // base frame; the base puts it in the world, then the tool.
        MotionKind::JointAbsolute => joints.and_then(|j| {
            let tool = tool.as_ref()?;
            Some(
                ctx.base
                    .compose(fk::flange_pose(ctx.robot, &j))
                    .compose(tool.tframe),
            )
        }),
        _ => cartesian(&m.target),
    };
    let via_pose = m.via.as_ref().and_then(cartesian);
    let mut points = Vec::new();
    match (prev_end, to) {
        (Some(from), Some(end)) => {
            if m.kind == MotionKind::Circular
                && let Some(via) = via_pose
            {
                match path::Segment::arc(&from, &via, &end, 1.0, 1.0, 0.0) {
                    Ok((seg, _)) => {
                        for i in 0..=ARC_SAMPLES {
                            #[allow(clippy::cast_precision_loss, reason = "small sample counts")]
                            let u = i as f64 / ARC_SAMPLES as f64;
                            points.push(seg.geometry.point(u));
                        }
                    }
                    Err(_) => points.extend([from.translation, via.translation, end.translation]),
                }
            } else {
                points.extend([from.translation, end.translation]);
            }
        }
        (None, Some(end)) => points.push(end.translation),
        _ => {}
    }
    let label = |op: &Operand| op.name.clone();
    CellMove {
        routine,
        kind: m.kind,
        target: m
            .target
            .data
            .and_then(|d| ctx.target_of_data.get(&d).copied()),
        via: m
            .via
            .as_ref()
            .and_then(|v| v.data)
            .and_then(|d| ctx.target_of_data.get(&d).copied()),
        target_label: label(&m.target),
        speed: label(&m.speed),
        speed_data: m
            .speed
            .value
            .as_ref()
            .and_then(|v| value::decode_speeddata(v).ok()),
        zone: label(&m.zone),
        tool: m.tool.as_ref().map_or_else(|| "tool0".to_owned(), label),
        frame,
        to,
        via_pose,
        joints,
        at: at_of(ctx.image, ctx.lines, m.span),
        points,
        speed_span: name_span(ctx.image, &m.speed),
        zone_span: name_span(ctx.image, &m.zone),
        text: MoveText {
            stmt: local_of(ctx.image, m.span),
            target: local_of(ctx.image, m.target.span),
            via: m.via.as_ref().and_then(|v| local_of(ctx.image, v.span)),
            zone: local_of(ctx.image, m.zone.span),
        },
        image_start: m.span.start,
    }
}

/// The span of an operand that is a plain name (the only operands a
/// speed or zone edit rewrites).
fn name_span(image: &TaskImage, op: &Operand) -> Option<(usize, Span)> {
    if op.name.starts_with('<') {
        return None;
    }
    local_of(image, op.span)
}

// ---------------------------------------------------------------------------
// Number formatting for patches

/// A RAPID `num` literal: fixed-point, trailing zeros trimmed, never `-0`
/// and never an exponent (kernel §2.5 admits both forms; the fixed form is
/// what RobotStudio writes).
fn fmt_num(v: f64, decimals: usize) -> String {
    let mut s = format!("{v:.decimals$}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" { "0".to_owned() } else { s }
}

/// The separator an aggregate's text uses between items.
fn separator(text: &str) -> &'static str {
    if text.contains(", ") { ", " } else { "," }
}

fn fmt_pos(p: DVec3, sep: &str) -> String {
    format!(
        "[{}{sep}{}{sep}{}]",
        fmt_num(p.x, 5),
        fmt_num(p.y, 5),
        fmt_num(p.z, 5)
    )
}

/// Scalar-first orientation (3HAC050917-001 §3.50), normalized.
fn fmt_quat(q: DQuat, sep: &str) -> String {
    let q = q.normalize();
    format!(
        "[{}{sep}{}{sep}{}{sep}{}]",
        fmt_num(q.w, 8),
        fmt_num(q.x, 8),
        fmt_num(q.y, 8),
        fmt_num(q.z, 8)
    )
}

fn show_pos(p: DVec3) -> String {
    format!(
        "[{}, {}, {}]",
        fmt_num(p.x, 3),
        fmt_num(p.y, 3),
        fmt_num(p.z, 3)
    )
}

/// The same rotation with the sign nearest to `like` (q and −q are one
/// rotation; keeping the sign keeps the text change minimal).
fn same_sign(q: DQuat, like: DQuat) -> DQuat {
    if q.dot(like) < 0.0 { -q } else { q }
}

fn valid_pose(pose: &Pose) -> Result<Pose, CellError> {
    if !pose.translation.is_finite() {
        return Err(CellError::BadValue(
            "the position has a missing or infinite coordinate".to_owned(),
        ));
    }
    let q = pose.rotation;
    if !q.is_finite() || q.length_squared() < 1e-12 {
        return Err(CellError::BadValue(
            "the orientation is not a valid rotation".to_owned(),
        ));
    }
    Ok(Pose {
        translation: pose.translation,
        rotation: q.normalize(),
    })
}

/// A RAPID identifier (kernel §2.3): a letter, then letters, digits or
/// underscores; at most 32 characters.
fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && name.chars().count() <= 32
}

// ---------------------------------------------------------------------------
// Edits

impl ImportedCell {
    /// The span of the numeric aggregate at `path` inside data `data`'s
    /// initializer, in a module's text.
    fn literal_span(
        &self,
        data: usize,
        path: &[usize],
        what: &str,
    ) -> Result<(usize, Span), CellError> {
        let not_literal = || CellError::NotLiteral(what.to_owned());
        let module = self.build.module.as_ref().ok_or(CellError::NotBuilt {
            errors: self.build.errors().max(1),
        })?;
        let init = module
            .data
            .get(data)
            .and_then(|d| d.init.as_ref())
            .ok_or_else(not_literal)?;
        let expr = numeric_aggregate(init, path).ok_or_else(not_literal)?;
        let (m, span) = local_of(&self.build.image, expr.span()).ok_or_else(not_literal)?;
        let text = self
            .modules
            .get(m)
            .and_then(|module| module.text.get(span.start..span.end))
            .ok_or_else(not_literal)?;
        if text.starts_with('[') && text.ends_with(']') {
            Ok((m, span))
        } else {
            Err(not_literal())
        }
    }

    fn span_text(&self, module: usize, span: Span) -> &str {
        self.modules
            .get(module)
            .and_then(|m| m.text.get(span.start..span.end))
            .unwrap_or("")
    }

    /// Patches that rewrite a pose literal (`[[x,y,z],[q1,q2,q3,q4]]`
    /// parts at `trans_path` / `rot_path`) to `new`, touching only the
    /// parts that change. Returns the patches and a description.
    fn pose_patches(
        &self,
        data: usize,
        trans_path: &[usize],
        rot_path: &[usize],
        old: Pose,
        new: Pose,
        what: &str,
    ) -> Result<(Vec<Patch>, Vec<String>), CellError> {
        let mut patches = Vec::new();
        let mut changes = Vec::new();
        if (new.translation - old.translation).length() > 1e-9 {
            let (module, span) = self.literal_span(data, trans_path, what)?;
            let sep = separator(self.span_text(module, span));
            patches.push(Patch {
                module,
                span,
                text: fmt_pos(new.translation, sep),
            });
            changes.push(format!(
                "position {} to {} mm",
                show_pos(old.translation),
                show_pos(new.translation)
            ));
        }
        let angle = old.rotation.angle_between(new.rotation);
        if angle > 1e-9 {
            let (module, span) = self.literal_span(data, rot_path, what)?;
            let sep = separator(self.span_text(module, span));
            patches.push(Patch {
                module,
                span,
                text: fmt_quat(same_sign(new.rotation, old.rotation), sep),
            });
            changes.push(format!("orientation turned by {:.3}°", angle.to_degrees()));
        }
        Ok((patches, changes))
    }

    /// Set a target's pose in its work object.
    ///
    /// # Errors
    /// [`CellError`] when the program does not build, the target does not
    /// exist, its value is not a literal, or the pose is not finite.
    pub fn set_target_local(&mut self, target: usize, local: Pose) -> Result<(), CellError> {
        self.require_built()?;
        let local = valid_pose(&local)?;
        let t = self
            .build
            .targets
            .get(target)
            .cloned()
            .ok_or_else(|| CellError::Unknown(format!("target #{target}")))?;
        let what = format!("target {}", t.name);
        let (patches, changes) = self.pose_patches(t.data, &[0], &[1], t.local, local, &what)?;
        if patches.is_empty() {
            return Ok(());
        }
        let log = format!(
            "{} ({}): {} in {}",
            t.name,
            self.describe_at(t.at),
            changes.join(", "),
            self.frame_name(&t.frame)
        );
        self.apply(patches, vec![log])
    }

    /// Set a target's pose in world coordinates (converted into the work
    /// object of its first use).
    ///
    /// # Errors
    /// As [`ImportedCell::set_target_local`]; also when the target's work
    /// object cannot be placed.
    pub fn set_target_world(&mut self, target: usize, world: Pose) -> Result<(), CellError> {
        let t = self
            .build
            .targets
            .get(target)
            .ok_or_else(|| CellError::Unknown(format!("target #{target}")))?;
        let frame = self.frame_world(&t.frame).ok_or_else(|| {
            CellError::BadValue(format!(
                "the work object of target {} cannot be placed, so a world pose cannot be \
                 converted into it",
                t.name
            ))
        })?;
        let local = frame.inverse().compose(valid_pose(&world)?);
        self.set_target_local(target, local)
    }

    /// Set a target's configuration data (`robconf`, the third component
    /// of the robtarget): only that aggregate's text changes.
    ///
    /// # Errors
    /// [`CellError`] when the program does not build, the target does not
    /// exist, or its configuration is not written as a literal.
    pub fn set_target_conf(&mut self, target: usize, conf: ConfData) -> Result<(), CellError> {
        self.set_target_confs(&[(target, conf)]).map(|_| ())
    }

    /// Set several targets' configuration data in one undo step (only
    /// each `robconf` aggregate's text changes). Returns how many changed.
    ///
    /// # Errors
    /// As [`ImportedCell::set_target_conf`], for the first target that
    /// cannot be written; nothing changes then.
    pub fn set_target_confs(&mut self, confs: &[(usize, ConfData)]) -> Result<usize, CellError> {
        self.require_built()?;
        let mut patches = Vec::new();
        let mut logs = Vec::new();
        for &(target, conf) in confs {
            if let Some((patch, log)) = self.conf_patch(target, conf)? {
                patches.push(patch);
                logs.push(log);
            }
        }
        if patches.is_empty() {
            return Ok(0);
        }
        let n = patches.len();
        self.apply(patches, logs).map(|()| n)
    }

    /// The text patch writing `conf` into a target's `robconf`, with its
    /// change-log line; `None` when it already says that.
    fn conf_patch(
        &self,
        target: usize,
        conf: ConfData,
    ) -> Result<Option<(Patch, String)>, CellError> {
        let t = self
            .build
            .targets
            .get(target)
            .ok_or_else(|| CellError::Unknown(format!("target #{target}")))?;
        let new = [conf.cf1, conf.cf4, conf.cf6, conf.cfx].map(f64::from);
        if new == t.robconf {
            return Ok(None);
        }
        let what = format!("the configuration of target {}", t.name);
        let (module, span) = self.literal_span(t.data, &[2], &what)?;
        let sep = separator(self.span_text(module, span));
        let text = format!(
            "[{}{sep}{}{sep}{}{sep}{}]",
            conf.cf1, conf.cf4, conf.cf6, conf.cfx
        );
        let old: Vec<String> = t.robconf.iter().map(|v| fmt_num(*v, 3)).collect();
        let log = format!(
            "{} ({}): configuration [{}] to [{}, {}, {}, {}]",
            t.name,
            self.describe_at(t.at),
            old.join(", "),
            conf.cf1,
            conf.cf4,
            conf.cf6,
            conf.cfx
        );
        Ok(Some((Patch { module, span, text }, log)))
    }

    /// Shift targets by `delta` (mm): in each target's own work object when
    /// `in_work_object`, else in world coordinates. One undo step.
    ///
    /// # Errors
    /// As [`ImportedCell::set_target_local`], for the first target that
    /// cannot be shifted; nothing changes then.
    pub fn offset_targets(
        &mut self,
        targets: &[usize],
        delta: DVec3,
        in_work_object: bool,
    ) -> Result<usize, CellError> {
        self.require_built()?;
        if !delta.is_finite() {
            return Err(CellError::BadValue(
                "the offset is not a finite vector".to_owned(),
            ));
        }
        if delta.length() < 1e-9 || targets.is_empty() {
            return Ok(0);
        }
        let mut unique = targets.to_vec();
        unique.sort_unstable();
        unique.dedup();
        let mut patches = Vec::new();
        let mut names = Vec::new();
        for &i in &unique {
            let t = self
                .build
                .targets
                .get(i)
                .cloned()
                .ok_or_else(|| CellError::Unknown(format!("target #{i}")))?;
            let shift = if in_work_object {
                delta
            } else {
                let frame = self.frame_world(&t.frame).ok_or_else(|| {
                    CellError::BadValue(format!(
                        "the work object of target {} cannot be placed",
                        t.name
                    ))
                })?;
                frame.rotation.inverse() * delta
            };
            let new = Pose {
                translation: t.local.translation + shift,
                rotation: t.local.rotation,
            };
            let what = format!("target {}", t.name);
            let (p, _) = self.pose_patches(t.data, &[0], &[1], t.local, new, &what)?;
            patches.extend(p);
            names.push(t.name);
        }
        let shown: Vec<&str> = names.iter().take(8).map(String::as_str).collect();
        let more = names.len().saturating_sub(shown.len());
        let log = format!(
            "Shifted {} target(s) by {} mm {} — {}{}",
            names.len(),
            show_pos(delta),
            if in_work_object {
                "in each target's work object"
            } else {
                "in world coordinates"
            },
            shown.join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        );
        self.apply(patches, vec![log])?;
        Ok(names.len())
    }

    /// Apply a rigid transform in each target's own local tool frame
    /// (`local ∘ local_delta`) to all given targets in one undo step — used
    /// for flipping tool Z, spinning around tool Z, or shifting along local
    /// tool Z (standoff / approach).
    ///
    /// # Errors
    /// [`CellError`] when any target is unknown, non-literal, or the delta is
    /// not finite; nothing changes then.
    pub fn transform_targets_local(
        &mut self,
        targets: &[usize],
        local_delta: Pose,
        why: &str,
    ) -> Result<usize, CellError> {
        self.require_built()?;
        let local_delta = valid_pose(&local_delta)?;
        if targets.is_empty() {
            return Ok(0);
        }
        let mut unique = targets.to_vec();
        unique.sort_unstable();
        unique.dedup();
        let mut patches = Vec::new();
        let mut names = Vec::new();
        for &i in &unique {
            let t = self
                .build
                .targets
                .get(i)
                .cloned()
                .ok_or_else(|| CellError::Unknown(format!("target #{i}")))?;
            let new = t.local.compose(local_delta);
            let what = format!("target {}", t.name);
            let (p, _) = self.pose_patches(t.data, &[0], &[1], t.local, new, &what)?;
            patches.extend(p);
            names.push(t.name);
        }
        if patches.is_empty() {
            return Ok(0);
        }
        let log = format!("{why} on {} target(s)", names.len());
        self.apply(patches, vec![log])?;
        Ok(names.len())
    }

    /// Move targets' positions onto points given in world coordinates,
    /// each converted into the work object of the target's first use; the
    /// orientations stay as written. One undo step; `why` ends the log line
    /// (for instance "onto CAD hole centres").
    ///
    /// # Errors
    /// As [`ImportedCell::set_target_local`], for the first target that
    /// cannot be moved (unknown, not a literal, work object not placeable,
    /// a point not finite); nothing changes then.
    pub fn move_targets_to(
        &mut self,
        moves: &[(usize, DVec3)],
        why: &str,
    ) -> Result<usize, CellError> {
        self.require_built()?;
        let mut patches = Vec::new();
        let mut names = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for &(i, point) in moves {
            if !seen.insert(i) {
                continue;
            }
            if !point.is_finite() {
                return Err(CellError::BadValue(
                    "a destination point is not finite".to_owned(),
                ));
            }
            let t = self
                .build
                .targets
                .get(i)
                .cloned()
                .ok_or_else(|| CellError::Unknown(format!("target #{i}")))?;
            let frame = self.frame_world(&t.frame).ok_or_else(|| {
                CellError::BadValue(format!(
                    "the work object of target {} cannot be placed",
                    t.name
                ))
            })?;
            let new = Pose {
                translation: frame.inverse().transform_point(point),
                rotation: t.local.rotation,
            };
            let what = format!("target {}", t.name);
            let (p, changes) = self.pose_patches(t.data, &[0], &[1], t.local, new, &what)?;
            if !changes.is_empty() {
                patches.extend(p);
                names.push(t.name);
            }
        }
        if patches.is_empty() {
            return Ok(0);
        }
        let shown: Vec<&str> = names.iter().take(8).map(String::as_str).collect();
        let more = names.len().saturating_sub(shown.len());
        let log = format!(
            "Moved {} target(s) {why} — {}{}",
            names.len(),
            shown.join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        );
        self.apply(patches, vec![log])?;
        Ok(names.len())
    }

    /// Set a work object's user frame (world coordinates). Every target
    /// programmed in it moves along.
    ///
    /// # Errors
    /// [`CellError`] when the program does not build, the work object does
    /// not exist, or its user frame is not written as a literal.
    pub fn set_frame_user(&mut self, frame: usize, user: Pose) -> Result<(), CellError> {
        self.require_built()?;
        let user = valid_pose(&user)?;
        let f = self
            .build
            .frames
            .get(frame)
            .cloned()
            .ok_or_else(|| CellError::Unknown(format!("work object #{frame}")))?;
        let what = format!("work object {}", f.name);
        let (patches, changes) =
            self.pose_patches(f.data, &[3, 0], &[3, 1], f.user, user, &what)?;
        if patches.is_empty() {
            return Ok(());
        }
        let log = format!(
            "Work object {} ({}): user frame {}",
            f.name,
            self.describe_at(f.at),
            changes.join(", ")
        );
        self.apply(patches, vec![log])
    }

    /// Set the speed data of a move to a predefined (`v500`) or declared
    /// `speeddata` name.
    ///
    /// # Errors
    /// [`CellError`] for an unknown move or name, or a speed written as an
    /// expression.
    pub fn set_move_speed(&mut self, mv: usize, speed: &str) -> Result<(), CellError> {
        self.set_move_operand(mv, speed, "speeddata")
    }

    /// Set the zone data of a move to a predefined (`fine`, `z10`) or
    /// declared `zonedata` name.
    ///
    /// # Errors
    /// As [`ImportedCell::set_move_speed`].
    pub fn set_move_zone(&mut self, mv: usize, zone: &str) -> Result<(), CellError> {
        self.set_move_operand(mv, zone, "zonedata")
    }

    fn set_move_operand(&mut self, mv: usize, name: &str, ty: &str) -> Result<(), CellError> {
        self.require_built()?;
        let name = name.trim();
        let m = self
            .build
            .moves
            .get(mv)
            .cloned()
            .ok_or_else(|| CellError::Unknown(format!("move #{mv}")))?;
        let predefined = sysdata::lookup(&name.to_ascii_lowercase()).is_some()
            && sysdata::type_of(&name.to_ascii_lowercase()) == Some(ty);
        let declared = self
            .build
            .outline
            .data
            .iter()
            .any(|d| d.type_name == ty && d.name.display.eq_ignore_ascii_case(name));
        if !is_identifier(name) || !(predefined || declared) {
            return Err(CellError::BadValue(format!(
                "'{name}' is not a predefined or declared {ty}"
            )));
        }
        let (field, old, span) = if ty == "speeddata" {
            ("speed", m.speed.clone(), m.speed_span)
        } else {
            ("zone", m.zone.clone(), m.zone_span)
        };
        let (module, span) =
            span.ok_or_else(|| CellError::NotLiteral(format!("the {field} of this move")))?;
        if old == name {
            return Ok(());
        }
        let log = format!(
            "{} {} ({}): {field} {old} to {name}",
            kind_word(m.kind),
            m.target_label,
            self.describe_at(m.at)
        );
        self.apply(
            vec![Patch {
                module,
                span,
                text: name.to_owned(),
            }],
            vec![log],
        )
    }

    /// Replace a module's whole text (the RAPID editor). The cell rebuilds;
    /// a text that does not build is kept, and its diagnostics say why.
    ///
    /// # Errors
    /// [`CellError::Unknown`] for a module index out of range.
    pub fn set_module_text(&mut self, module: usize, text: String) -> Result<(), CellError> {
        let current = self
            .modules
            .get(module)
            .ok_or_else(|| CellError::Unknown(format!("module #{module}")))?;
        if current.text == text {
            return Ok(());
        }
        let (first, last) = changed_line_range(&current.text, &text);
        let log = format!("{}: text edited (lines {first}–{last})", current.file_name);
        let snapshot = Snapshot {
            texts: vec![(module, current.text.clone())],
            edits_len: self.edits.len(),
        };
        if let Some(m) = self.modules.get_mut(module) {
            m.text = text;
        }
        self.commit(snapshot, vec![log]);
        self.redo.clear();
        Ok(())
    }

    /// Apply saved edited module texts when restoring a `.ostation` station
    /// file that references this backup. Only modules whose path matches are
    /// updated, and the task is rebuilt once afterward (no undo entry is
    /// recorded, while [`CellModule::is_changed`] keeps reflecting edits
    /// against the original backup on disk).
    pub fn restore_module_texts(&mut self, edits: &[(String, String)]) {
        let mut changed = false;
        for (path, text) in edits {
            if let Some(m) = self.modules.iter_mut().find(|m| m.path == *path)
                && m.text != *text
            {
                m.text.clone_from(text);
                changed = true;
            }
        }
        if changed {
            self.rebuild();
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Whether no module of the task uses `name` as a word (RAPID names
    /// ignore case): a name a new declaration can take.
    #[must_use]
    pub fn name_free(&self, name: &str) -> bool {
        let want = name.to_ascii_lowercase();
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        !self.modules.iter().any(|m| {
            let lower = m.text.to_ascii_lowercase();
            lower.match_indices(&want).any(|(i, _)| {
                let before = lower[..i].chars().next_back().is_none_or(|c| !word(c));
                let after = lower[i + want.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !word(c));
                before && after
            })
        })
    }

    /// Add a procedure made in OpenStation (a path from edges) to a
    /// module: `data` (its robtarget declarations) after the module's data,
    /// before its first routine, and `routine` before `ENDMODULE`. One
    /// undo step; refused, and nothing changed, when the program would
    /// stop building.
    ///
    /// VERIFIED (RAPID kernel 3HAC098388-001 §2.22–§2.24, `docs/decisions.md`
    /// A8): a module body runs type definitions, then data, then routines.
    ///
    /// # Errors
    /// [`CellError`] for an unknown module, a module without `ENDMODULE`,
    /// or an addition that does not build.
    pub fn add_routine(
        &mut self,
        module: usize,
        data: &str,
        routine: &str,
        what: &str,
    ) -> Result<(), CellError> {
        let m = self
            .modules
            .get(module)
            .ok_or_else(|| CellError::Unknown(format!("module #{module}")))?;
        let (first_routine, end_module) = module_layout(&m.text);
        let end = end_module
            .ok_or_else(|| CellError::BadValue(format!("{} has no ENDMODULE line", m.file_name)))?;
        let data_at = first_routine.unwrap_or(end);
        // The new lines end as the module's lines do (controllers write CRLF).
        let crlf = m.text.contains("\r\n");
        let eol = |s: &str| {
            if crlf {
                s.replace("\r\n", "\n").replace('\n', "\r\n")
            } else {
                s.to_owned()
            }
        };
        let (data, routine) = (eol(data), eol(routine));
        let log = format!("{}: {what}", m.file_name);
        let patches = if data_at == end {
            vec![Patch {
                module,
                span: Span { start: end, end },
                text: format!("{data}{routine}"),
            }]
        } else {
            vec![
                Patch {
                    module,
                    span: Span {
                        start: data_at,
                        end: data_at,
                    },
                    text: data,
                },
                Patch {
                    module,
                    span: Span { start: end, end },
                    text: routine,
                },
            ]
        };
        self.apply(patches, vec![log])
    }

    /// Undo the last edit; [`ImportedCell::redo`] puts it back.
    ///
    /// # Errors
    /// [`CellError::Nothing`] when there is nothing to undo.
    pub fn undo(&mut self) -> Result<(), CellError> {
        let step = self
            .take_back()
            .ok_or_else(|| CellError::Nothing("there is no edit to undo".to_owned()))?;
        self.redo.push(step);
        Ok(())
    }

    /// Redo the last undone edit.
    ///
    /// # Errors
    /// [`CellError::Nothing`] when there is nothing to redo.
    pub fn redo(&mut self) -> Result<(), CellError> {
        let step = self
            .redo
            .pop()
            .ok_or_else(|| CellError::Nothing("there is no edit to redo".to_owned()))?;
        let snapshot = Snapshot {
            texts: step
                .texts
                .iter()
                .filter_map(|(m, _)| self.modules.get(*m).map(|module| (*m, module.text.clone())))
                .collect(),
            edits_len: self.edits.len(),
        };
        for (module, text) in step.texts {
            if let Some(m) = self.modules.get_mut(module) {
                m.text = text;
            }
        }
        self.commit(snapshot, step.log);
        Ok(())
    }

    /// How many edits [`ImportedCell::undo`] can take back.
    #[must_use]
    pub fn undo_depth(&self) -> usize {
        self.history.len()
    }

    /// How many undone edits [`ImportedCell::redo`] can put back.
    #[must_use]
    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    /// Take the last edit back, returning what redoes it.
    /// Take back every edit since history entry `from` for good (one
    /// build), as one that failed halfway.
    fn take_back_to(&mut self, from: usize) {
        if self.history.len() > from {
            self.squash_history(from);
            let _ = self.take_back();
        }
    }

    fn take_back(&mut self) -> Option<RedoStep> {
        let snapshot = self.history.pop()?;
        let mut texts = Vec::with_capacity(snapshot.texts.len());
        for (module, text) in snapshot.texts {
            if let Some(m) = self.modules.get_mut(module) {
                texts.push((module, std::mem::replace(&mut m.text, text)));
            }
        }
        let log = self
            .edits
            .split_off(snapshot.edits_len.min(self.edits.len()));
        self.revision += 1;
        self.rebuild();
        Some(RedoStep { texts, log })
    }

    /// Drop every edit: all modules back to the backup's text.
    pub fn revert_all(&mut self) {
        for m in &mut self.modules {
            m.text.clone_from(&m.original);
        }
        self.edits.clear();
        self.history.clear();
        self.redo.clear();
        self.revision += 1;
        self.rebuild();
    }

    /// Apply patches as one undo step.
    fn apply(&mut self, mut patches: Vec<Patch>, log: Vec<String>) -> Result<(), CellError> {
        // Validate everything before touching anything.
        patches.sort_by(|a, b| (a.module, b.span.start).cmp(&(b.module, a.span.start)));
        for pair in patches.windows(2) {
            if let [later, earlier] = pair
                && later.module == earlier.module
                && earlier.span.end > later.span.start
            {
                return Err(CellError::BadValue(
                    "two edits overlap in the text".to_owned(),
                ));
            }
        }
        for p in &patches {
            let ok = self.modules.get(p.module).is_some_and(|m| {
                p.span.start <= p.span.end
                    && m.text.is_char_boundary(p.span.start)
                    && m.text.is_char_boundary(p.span.end)
                    && p.span.end <= m.text.len()
            });
            if !ok {
                return Err(CellError::BadValue(
                    "an edit points outside its module's text".to_owned(),
                ));
            }
        }
        let mut touched: Vec<usize> = patches.iter().map(|p| p.module).collect();
        touched.dedup();
        let snapshot = Snapshot {
            texts: touched
                .iter()
                .filter_map(|&m| self.modules.get(m).map(|module| (m, module.text.clone())))
                .collect(),
            edits_len: self.edits.len(),
        };
        // Descending start within each module: earlier offsets stay valid.
        for p in patches {
            if let Some(m) = self.modules.get_mut(p.module) {
                m.text.replace_range(p.span.start..p.span.end, &p.text);
            }
        }
        let was_clean = self.build.is_clean();
        self.commit(snapshot, log);
        // A patch must never break a program that built: take it back.
        if was_clean && !self.build.is_clean() {
            let errors = self.build.errors().max(1);
            let first = self
                .build
                .diagnostics
                .iter()
                .find(|d| d.severity == Severity::Error)
                .map(|d| format!(" — {}: {}", self.describe_at(d.at), d.message))
                .unwrap_or_default();
            // Taken back for good: nothing to redo.
            self.take_back();
            return Err(CellError::BadValue(format!(
                "the edit would stop the program from building ({errors} error(s){first}); \
                 it was not applied"
            )));
        }
        self.redo.clear();
        Ok(())
    }

    /// How many edits can be undone (a mark for [`Self::join_edits_since`]).
    #[must_use]
    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    /// Make the edits made since `from` (a [`Self::history_len`]) one undo
    /// step.
    pub fn join_edits_since(&mut self, from: usize) {
        self.squash_history(from);
    }

    /// Take back the edits made since `from` (a [`Self::history_len`]) for
    /// good: a multi-part edit that failed halfway leaves nothing behind.
    pub fn discard_edits_since(&mut self, from: usize) {
        self.take_back_to(from);
    }

    /// Make the edits since history entry `from` one undo step: each
    /// module comes back to its text before the first of them.
    fn squash_history(&mut self, from: usize) {
        if self.history.len() <= from + 1 {
            return;
        }
        let tail: Vec<Snapshot> = self.history.drain(from..).collect();
        let edits_len = tail.first().map_or(self.edits.len(), |s| s.edits_len);
        let mut texts: Vec<(usize, String)> = Vec::new();
        for s in tail {
            for (m, t) in s.texts {
                if !texts.iter().any(|(k, _)| *k == m) {
                    texts.push((m, t));
                }
            }
        }
        self.history.push(Snapshot { texts, edits_len });
    }

    fn commit(&mut self, snapshot: Snapshot, log: Vec<String>) {
        self.history.push(snapshot);
        self.edits.extend(log);
        self.revision += 1;
        self.rebuild();
    }
}

/// Where a module's routines start and where it ends: the offsets of the
/// first `PROC` / `FUNC` / `TRAP` line and of the `ENDMODULE` line.
///
/// VERIFIED (RAPID kernel 3HAC098388-001 §2.22–§2.24, `docs/decisions.md`
/// A8): a module body runs type definitions, then data, then routines, so
/// new data goes before the first routine and a new routine before
/// `ENDMODULE`.
fn module_layout(text: &str) -> (Option<usize>, Option<usize>) {
    let mut line_start = 0;
    let mut first_routine: Option<usize> = None;
    let mut end_module: Option<usize> = None;
    for line in text.split_inclusive('\n') {
        let words: Vec<String> = line
            .split_whitespace()
            .take(2)
            .map(str::to_ascii_uppercase)
            .collect();
        let head = words.first().map_or("", String::as_str);
        let second = words.get(1).map_or("", String::as_str);
        let is_routine = |w: &str| matches!(w, "PROC" | "FUNC" | "TRAP");
        if first_routine.is_none() && (is_routine(head) || (head == "LOCAL" && is_routine(second)))
        {
            first_routine = Some(line_start);
        }
        if head == "ENDMODULE" {
            end_module = Some(line_start);
        }
        line_start += line.len();
    }
    (first_routine, end_module)
}

fn kind_word(kind: MotionKind) -> &'static str {
    match kind {
        MotionKind::Joint => "MoveJ",
        MotionKind::Linear => "MoveL",
        MotionKind::Circular => "MoveC",
        MotionKind::JointAbsolute => "MoveAbsJ",
    }
}

/// The first and last 1-based lines where two texts differ.
fn changed_line_range(old: &str, new: &str) -> (usize, usize) {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let prefix = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    // The common suffix may not reach into the common prefix.
    let room = a.len().min(b.len()) - prefix;
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count()
        .min(room);
    let last = (b.len() - suffix).max(prefix + 1);
    (prefix + 1, last)
}

/// 1-based line numbers whose text differs, when the line count is the
/// same; `None` when lines were added or removed.
fn changed_lines(old: &str, new: &str) -> Option<Vec<usize>> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    (a.len() == b.len()).then(|| {
        a.iter()
            .zip(&b)
            .enumerate()
            .filter(|(_, (x, y))| x != y)
            .map(|(i, _)| i + 1)
            .collect()
    })
}

// ---------------------------------------------------------------------------
// Simulation

impl ImportedCell {
    /// Prepare a run of `settings.entry` on the virtual controller, with
    /// the backup's own I/O: the signals of its EIO.cfg and the automatic
    /// answer of [`ImportedCell::response_s`], no scripted inputs
    /// ([`crate::io::IoModel::setup_for_run`] of an empty model).
    ///
    /// # Errors
    /// [`CellError`] when the program does not build, the robot is not the
    /// modeled one, or the entry is not a runnable procedure.
    pub fn job(&self, settings: &RunSettings) -> Result<SimJob, CellError> {
        self.job_with_io(
            settings,
            crate::io::IoModel::default().setup_for_run(Some(self)),
        )
    }

    /// [`ImportedCell::job`] with the simulated I/O `io`: what the window
    /// and the engine run, with the station's I/O model
    /// ([`crate::state::AppState::io`]) merged into the backup's.
    ///
    /// # Errors
    /// As [`ImportedCell::job`].
    pub fn job_with_io(
        &self,
        settings: &RunSettings,
        io: virtual_controller::io::IoSetup,
    ) -> Result<SimJob, CellError> {
        self.require_built()?;
        if !self.robot_modeled {
            return Err(CellError::RobotMismatch(
                self.robot_type.clone().unwrap_or_default(),
            ));
        }
        let routine = self
            .build
            .routine_by_name(&settings.entry)
            .and_then(|i| self.build.routines.get(i))
            .ok_or_else(|| CellError::Unknown(format!("routine '{}'", settings.entry)))?;
        if !routine.runnable {
            return Err(CellError::NotRunnable(routine.name.clone()));
        }
        let module = self
            .build
            .module
            .clone()
            .ok_or(CellError::NotBuilt { errors: 1 })?;
        let opts = ExecOptions {
            entry: routine.name.clone(),
            max_instructions: 50_000_000,
            max_virtual_s: MAX_VIRTUAL_S,
            sample_dt: 0.02,
            speed_override: settings.speed_override.clamp(0.01, 1.0),
            base_pose: self.base,
            start_joints: settings.start_joints,
            io,
            stop: Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
                false,
            ))),
            progress_ms: Some(std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0))),
            ..ExecOptions::default()
        };
        Ok(SimJob {
            module,
            robot: self.robot.clone(),
            opts,
            build: self.build.clone(),
            lines: self
                .modules
                .iter()
                .map(|m| LineIndex::new(&m.text))
                .collect(),
            revision: self.revision,
            base: self.base,
            warm_start: settings.warm_start,
            settings: RunSettings {
                entry: routine.name.clone(),
                speed_override: settings.speed_override.clamp(0.01, 1.0),
                ..settings.clone()
            },
        })
    }

    /// Run `settings.entry` now and keep its insights.
    ///
    /// # Errors
    /// As [`ImportedCell::job`].
    pub fn simulate(&mut self, settings: &RunSettings) -> Result<RunReport, CellError> {
        let (report, insights) = self.job(settings)?.run();
        self.record_run(insights);
        Ok(report)
    }

    /// Keep a finished run's insights (for a job run on another thread).
    pub fn record_run(&mut self, insights: RunInsights) {
        self.last_run = Some(RunRecord {
            revision: insights.revision,
            entry: insights.entry.clone(),
            clean: insights.clean,
            cycle_s: insights.stats.cycle_s,
        });
        self.insights = Some(insights);
    }
}

/// The insights of `report`, a run of `job`'s program that started with
/// the speed override `start_override` (a fraction).
fn insights(job: &SimJob, report: &RunReport, wall_s: f64, start_override: f64) -> RunInsights {
    let build = &job.build;
    let image = &build.image;
    let base = job.base;
    let tcp_world: Vec<(f64, DVec3)> = report
        .tcp_trace
        .iter()
        .map(|s| (s.t, base.rotation * s.pos + base.translation))
        .collect();
    let path_mm: f64 = tcp_world
        .windows(2)
        .map(|w| match w {
            [a, b] => (b.1 - a.1).length(),
            _ => 0.0,
        })
        .sum();

    // Locate every mark; attribute it to a routine and (when it is one) a
    // move, by its source position.
    let move_at: HashMap<usize, usize> = build
        .moves
        .iter()
        .enumerate()
        .map(|(i, m)| (m.image_start, i))
        .collect();
    let mut routine_time = vec![0.0_f64; build.routines.len()];
    let mut moves = 0usize;
    let mut wait_s = 0.0;
    let marks: Vec<MarkAt> = report
        .marks
        .iter()
        .map(|m| MarkAt {
            t_start: m.t_start,
            t_end: m.t_end,
            at: at_of(image, &job.lines, m.span),
            routine: build.routine_at(m.span.start),
            mv: move_at.get(&m.span.start).copied(),
        })
        .collect();
    // A trap routine runs while the routine it interrupted waits or while
    // the robot is still on that routine's move. The time of the trap
    // routine's own instructions (a wait in it) that falls inside such a
    // move was spent once, on the move: it counts for the move's routine
    // and not a second time for the trap routine, so that the times per
    // routine never add up to more than the cycle. Which marks belong to
    // a trap routine's run is read from the report's trap list.
    let moving: Vec<(f64, f64, Option<usize>)> = if report.traps.is_empty() {
        Vec::new()
    } else {
        marks
            .iter()
            .filter(|m| m.mv.is_some())
            .map(|m| (m.t_start, m.t_end, m.routine))
            .collect()
    };
    let in_trap_run = |m: &MarkAt| {
        m.routine
            .and_then(|r| build.routines.get(r))
            .is_some_and(|routine| {
                report.traps.iter().any(|run| {
                    run.trap.eq_ignore_ascii_case(&routine.name)
                        && run.t_start <= m.t_start
                        && (run.t_end.is_nan() || m.t_start <= run.t_end)
                })
            })
    };
    for m in &marks {
        let mut dt = (m.t_end - m.t_start).max(0.0);
        if dt > 0.0 && !moving.is_empty() && in_trap_run(m) {
            let on_a_move: f64 = moving
                .iter()
                .filter(|(_, _, routine)| *routine != m.routine)
                .map(|(from, to, _)| (to.min(m.t_end) - from.max(m.t_start)).max(0.0))
                .sum();
            dt = (dt - on_a_move).max(0.0);
        }
        if let Some(slot) = m.routine.and_then(|r| routine_time.get_mut(r)) {
            *slot += dt;
        }
        if m.mv.is_some() {
            moves += 1;
        } else if dt > 0.0 {
            wait_s += dt;
        }
    }
    let routines = build
        .routines
        .iter()
        .zip(&routine_time)
        .filter(|(_, t)| **t > 0.0)
        .map(|(r, t)| (r.name.clone(), *t))
        .collect();

    // Output signals: on-time and TCP path while on.
    let mut names: Vec<String> = Vec::new();
    for e in report.io_trace.iter().filter(|e| !e.simulated) {
        if !names.contains(&e.name) {
            names.push(e.name.clone());
        }
    }
    let end_t = report.cycle_time_s;
    let signals = names
        .into_iter()
        .map(|name| {
            let events: Vec<(f64, bool)> = report
                .io_trace
                .iter()
                .filter(|e| !e.simulated && e.name == name)
                .map(|e| (e.t, e.value != 0.0))
                .collect();
            let on_at = |t: f64| -> bool {
                let after = events.partition_point(|(et, _)| *et <= t);
                after
                    .checked_sub(1)
                    .and_then(|i| events.get(i))
                    .is_some_and(|(_, on)| *on)
            };
            let mut switched_on = 0;
            let mut on_s = 0.0;
            let mut last = (0.0, false);
            for &(t, on) in &events {
                if on && !last.1 {
                    switched_on += 1;
                }
                if last.1 {
                    on_s += t - last.0;
                }
                last = (t, on);
            }
            if last.1 {
                on_s += (end_t - last.0).max(0.0);
            }
            let on_path_mm = tcp_world
                .windows(2)
                .map(|w| match w {
                    [a, b] if on_at(a.0) => (b.1 - a.1).length(),
                    _ => 0.0,
                })
                .sum();
            SignalStat {
                name,
                switched_on,
                on_s,
                on_path_mm,
            }
        })
        .collect();
    let simulated_inputs = report.io_trace.iter().filter(|e| e.simulated).count();
    // RAPID names are case-insensitive: one id per tool name.
    let mut tools: Vec<String> = Vec::new();
    let mut motions: Vec<MotionSpan> = marks
        .iter()
        .filter(|m| m.t_end > m.t_start + TIME_EPS)
        .map(|m| {
            let mv = m.mv.and_then(|i| build.moves.get(i));
            let tool = mv.map(|mv| {
                let name = mv.tool.to_ascii_lowercase();
                tools.iter().position(|t| *t == name).unwrap_or_else(|| {
                    tools.push(name);
                    tools.len() - 1
                })
            });
            MotionSpan {
                t_start: m.t_start,
                t_end: m.t_end,
                cartesian: mv
                    .is_some_and(|mv| matches!(mv.kind, MotionKind::Linear | MotionKind::Circular)),
                tool,
            }
        })
        .collect();
    motions.sort_by(|a, b| a.t_start.total_cmp(&b.t_start));
    let (tcp_speed, path) = run_path_stats(&job.robot, &report.trajectory, &tcp_world, &motions);
    // The engine runs each move at speed data × the override the move was
    // planned with (exec.rs): the one in force when its instruction was
    // executed, which its mark carries. A change made on a hosted
    // controller does not reach the moves planned before it (a chain of
    // fly-by points is planned as a whole when its last move is executed),
    // though the robot may begin them long after the change; so a move is
    // not judged by the override in force when it began. A plain run has
    // one value for all its moves. (`marks` is `report.marks`, entry for
    // entry.)
    let start_ovr = start_override.clamp(1e-3, 1.0);
    let timed: Vec<TimedMove> = marks
        .iter()
        .zip(&report.marks)
        .enumerate()
        .filter_map(|(i, (m, mark))| {
            let mv = build.moves.get(m.mv?)?;
            let speed = mv.speed_data?;
            let ovr = mark
                .speed_override
                .map_or(start_ovr, |planned| planned.clamp(1e-3, 1.0));
            matches!(mv.kind, MotionKind::Linear | MotionKind::Circular).then_some(TimedMove {
                mark: i,
                t_start: m.t_start,
                t_end: m.t_end,
                v_tcp: speed.v_tcp * ovr,
                v_ori: speed.v_ori_deg.to_radians() * ovr,
            })
        })
        .collect();
    // Lengths (world trace) and angles (base-frame joints) are the same
    // in any frame.
    let slow = slow_moves(
        &job.robot,
        &report.trajectory,
        &tcp_world,
        &tcp_speed,
        &timed,
    );
    RunInsights {
        entry: job.opts.entry.clone(),
        revision: job.revision,
        clean: report.error.is_none(),
        wall_s,
        stats: RunStats {
            cycle_s: report.cycle_time_s,
            path_mm,
            moves,
            wait_s,
            simulated_inputs,
            signals,
            routines,
        },
        marks,
        error_at: report
            .error
            .as_ref()
            .and_then(|e| at_of(image, &job.lines, e.span)),
        tcp_world,
        tcp_speed,
        path,
        closest: report.closest.clone(),
        slow,
        start: RunStart::Given,
        settings: job.settings.clone(),
    }
}

// ---------------------------------------------------------------------------
// Pre-flight

impl ImportedCell {
    /// Check every target: can the robot reach it with the tool of its
    /// first use, in its programmed configuration? Index-aligned with
    /// [`CellBuild::targets`].
    ///
    /// # Errors
    /// [`CellError::RobotMismatch`] when the cell's robot is not modeled.
    pub fn preflight(&self) -> Result<Vec<Reach>, CellError> {
        if !self.robot_modeled {
            return Err(CellError::RobotMismatch(
                self.robot_type.clone().unwrap_or_default(),
            ));
        }
        let base_inv = self.base.inverse();
        // One solve per target, on every core.
        Ok(crate::jobs::par_map(&self.build.targets, |t| {
            let (Some(world), Some(tool)) = (t.world, t.tool.and_then(|i| self.build.tools.get(i)))
            else {
                return Reach::Unknown;
            };
            if t.uses == 0 || !tool.robhold {
                return Reach::Unknown;
            }
            let flange = base_inv.compose(world.compose(tool.tframe.inverse()));
            let Some(want) = conf_of(t.robconf) else {
                return Reach::Unknown;
            };
            match ik::solve_with_conf(&self.robot, &flange, &[0.0; 6], want) {
                Ok(Some((_, ConfMatch::Exact))) => Reach::Exact,
                Ok(Some((_, ConfMatch::Arm))) => Reach::OtherWrist,
                Ok(Some((_, ConfMatch::Nearest))) => Reach::OtherArm,
                Ok(None) => Reach::Unreachable,
                Err(_) => Reach::Unknown,
            }
        }))
    }

    /// Joints (rad) that put the TCP of the target's tool on the target,
    /// chosen as a `MoveJ` there would choose them (programmed
    /// configuration first, A31), seeded from `seed` for the wrist turns.
    /// `Ok(None)` when the robot cannot reach it.
    ///
    /// # Errors
    /// [`CellError::Unknown`] for a bad index, [`CellError::BadValue`] when
    /// the target's work object or tool cannot be placed, the tool is
    /// stationary, or the configuration is not written as integers;
    /// [`CellError::RobotMismatch`] for an unmodeled robot.
    pub fn joints_for_target(
        &self,
        target: usize,
        seed: &[f64; 6],
    ) -> Result<Option<([f64; 6], ConfMatch)>, CellError> {
        if !self.robot_modeled {
            return Err(CellError::RobotMismatch(
                self.robot_type.clone().unwrap_or_default(),
            ));
        }
        let t = self
            .build
            .targets
            .get(target)
            .ok_or_else(|| CellError::Unknown(format!("target #{target}")))?;
        let world = t.world.ok_or_else(|| {
            CellError::BadValue(format!(
                "{} is in a work object that cannot be placed",
                t.name
            ))
        })?;
        let flange = self.flange_for(t, world)?;
        let want = conf_of(t.robconf).ok_or_else(|| {
            CellError::BadValue(format!(
                "the configuration of {} is not written as integers",
                t.name
            ))
        })?;
        ik::solve_with_conf(&self.robot, &flange, seed, want)
            .map(|found| found.map(|(sol, how)| (sol.joints, how)))
            .map_err(|e| CellError::BadValue(format!("{}: {e}", t.name)))
    }

    /// The flange pose (robot base frame) that puts the TCP of the target's
    /// tool on `tcp_world`.
    fn flange_for(&self, target: &CellTarget, tcp_world: Pose) -> Result<Pose, CellError> {
        let tool = self.target_tool(target)?;
        self.flange_with(tool, &target.name, tcp_world)
    }

    /// The tool of a target's first use.
    fn target_tool(&self, target: &CellTarget) -> Result<&CellTool, CellError> {
        target
            .tool
            .and_then(|i| self.build.tools.get(i))
            .ok_or_else(|| CellError::BadValue(format!("no move uses {} with a tool", target.name)))
    }

    /// The flange pose (robot base frame) that puts `tool`'s TCP on
    /// `tcp_world`; `what` names the point in errors.
    fn flange_with(&self, tool: &CellTool, what: &str, tcp_world: Pose) -> Result<Pose, CellError> {
        if !tool.robhold {
            return Err(CellError::BadValue(format!(
                "{what} is used with a stationary tool; the robot carries the work object"
            )));
        }
        Ok(self
            .base
            .inverse()
            .compose(tcp_world.compose(tool.tframe.inverse())))
    }

    /// Every way the robot can stand at a target: each in-limit
    /// inverse-kinematics solution with its configuration data, plus what
    /// the program does with them — which one a `MoveJ` there uses (the
    /// programmed configuration or the closest, A31) and, when the target
    /// is reached by a linear or circular move, which one the robot
    /// arrives in by following that path from the previous point.
    ///
    /// `seed` stands for the robot's posture when nothing earlier in the
    /// routine says better (singular wrist splits, the previous point's
    /// own solution).
    ///
    /// # Errors
    /// As [`ImportedCell::joints_for_target`], except that a configuration
    /// written with non-integers is not an error here (nothing is then
    /// marked as programmed).
    pub fn conf_options(&self, target: usize, seed: &[f64; 6]) -> Result<ConfOptions, CellError> {
        if !self.robot_modeled {
            return Err(CellError::RobotMismatch(
                self.robot_type.clone().unwrap_or_default(),
            ));
        }
        let t = self
            .build
            .targets
            .get(target)
            .ok_or_else(|| CellError::Unknown(format!("target #{target}")))?;
        let world = t.world.ok_or_else(|| {
            CellError::BadValue(format!(
                "{} is in a work object that cannot be placed",
                t.name
            ))
        })?;
        let flange = self.flange_for(t, world)?;
        let bad = |e: ik::IkError| CellError::BadValue(format!("{}: {e}", t.name));

        // The previous point of the target's first use as a destination.
        let first = self
            .build
            .moves
            .iter()
            .position(|m| m.target == Some(target));
        let approach = first.and_then(|i| self.build.moves.get(i)).map(|m| m.kind);
        let previous = first
            .and_then(|i| i.checked_sub(1).map(|p| (i, p)))
            .and_then(|(i, p)| Some((self.build.moves.get(i)?, self.build.moves.get(p)?)))
            .filter(|(m, prev)| m.routine == prev.routine)
            .and_then(|(m, prev)| {
                let p = prev.target?;
                let joints = self.joints_for_target(p, seed).ok().flatten()?.0;
                let name = self.build.targets.get(p)?.name.clone();
                Some((m, p, name, joints))
            });
        let start = previous.as_ref().map_or(*seed, |(_, _, _, j)| *j);

        let all = ik::solve_flange_seeded(&self.robot, &flange, Some(&start)).map_err(bad)?;
        let want = conf_of(t.robconf);
        let mut options: Vec<ConfOption> = Vec::new();
        for sol in &all.solutions {
            for k4 in [0.0, -1.0, 1.0] {
                for k6 in [0.0, -1.0, 1.0] {
                    let mut joints = sol.joints;
                    joints[3] += k4 * std::f64::consts::TAU;
                    joints[5] += k6 * std::f64::consts::TAU;
                    if !self.robot.within_limits(&joints)
                        || options.iter().any(|o| same_joints(&o.joints, &joints))
                    {
                        continue;
                    }
                    let Some(conf) = ik::conf_data(&self.robot, &joints) else {
                        continue;
                    };
                    options.push(ConfOption {
                        joints,
                        conf,
                        programmed: want == Some(conf),
                        turned: k4 != 0.0 || k6 != 0.0,
                        wrist_singular: sol.wrist_singular,
                        tightest: tightest_axis(&self.robot, &joints),
                        from_previous: previous
                            .as_ref()
                            .map(|(_, _, _, from)| largest_change(from, &joints)),
                    });
                }
            }
        }
        options.sort_by_key(|o| (o.conf.cf1, o.conf.cfx, o.turned, o.conf.cf4, o.conf.cf6));
        let find = |joints: &[f64; 6]| options.iter().position(|o| same_joints(&o.joints, joints));

        let used = match want {
            Some(want) => ik::solve_with_conf(&self.robot, &flange, &start, want)
                .map_err(bad)?
                .and_then(|(sol, _)| find(&sol.joints)),
            None => None,
        };
        let arrives = match (&previous, approach) {
            (Some((m, p, _, from)), Some(MotionKind::Linear | MotionKind::Circular)) => {
                let via = m.via.and_then(|v| self.build.targets.get(v)?.world);
                self.build
                    .targets
                    .get(*p)
                    .and_then(|pt| pt.world)
                    .and_then(|from_world| {
                        let tool = self.target_tool(t).ok()?;
                        self.follow_path(tool, &t.name, from_world, via, world, from)
                            .ok()?
                    })
                    .and_then(|joints| find(&joints))
            }
            _ => None,
        };
        Ok(ConfOptions {
            options,
            used,
            arrives,
            approach,
            previous: previous.map(|(_, _, name, _)| name),
            reachable: all.reachable,
        })
    }

    /// Joints at the end of a straight (or, with `via`, circular) TCP path
    /// from `from` to `to` — the executor's interpolation — followed in
    /// small steps from `start` the way a robot on a linear move keeps its
    /// configuration. `None` when the path leaves the reachable space.
    fn follow_path(
        &self,
        tool: &CellTool,
        what: &str,
        from: Pose,
        via: Option<Pose>,
        to: Pose,
        start: &[f64; 6],
    ) -> Result<Option<[f64; 6]>, CellError> {
        // The executor's own interpolation (position and orientation).
        let seg = via
            .and_then(|v| path::Segment::arc(&from, &v, &to, 1.0, 1.0, 0.0).ok())
            .map_or_else(
                || path::Segment::line(&from, &to, 1.0, 1.0, 0.0),
                |(s, _)| s,
            );
        let length = seg.geometry.length();
        let turn = from.rotation.angle_between(to.rotation).to_degrees();
        let steps = ((length / FOLLOW_STEP_MM).max(turn / FOLLOW_STEP_DEG))
            .ceil()
            .clamp(8.0, FOLLOW_MAX_STEPS);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to a small positive count"
        )]
        let n = steps as usize;
        let mut joints = *start;
        for i in 1..=n {
            #[allow(clippy::cast_precision_loss, reason = "small step counts")]
            let u = i as f64 / n as f64;
            let tcp = Pose {
                translation: seg.geometry.point(u),
                rotation: seg.q_at(u),
            };
            let flange = self.flange_with(tool, what, tcp)?;
            match ik::nearest_to_seed(&self.robot, &flange, &joints) {
                Ok(Some(sol)) => joints = sol.joints,
                Ok(None) => return Ok(None),
                Err(e) => return Err(CellError::BadValue(format!("{what}: {e}"))),
            }
        }
        Ok(Some(joints))
    }

    /// Plan "auto-configure" for a routine: walk its moves in program
    /// order the way the robot moves and list every target that a MoveL or
    /// MoveC reaches in another configuration than the one written in it,
    /// with the configuration it arrives in. Nothing changes here;
    /// [`ImportedCell::set_target_confs`] writes the rows the user keeps.
    ///
    /// A MoveJ goes to its programmed configuration (or the closest, A31);
    /// a MoveL or MoveC is followed from the previous point in small steps
    /// (as in [`ImportedCell::conf_options`]), so its arrival is what the
    /// axes do on that path. The walk starts at `seed` (the robot's pose
    /// now) and restarts after a move whose start is unknown (`MoveAbsJ`,
    /// a destination computed while the program runs). Branches and loops
    /// are not followed: moves are taken in the order they are written.
    ///
    /// Which rows are pre-selected is OpenStation's choice (`suggested`):
    /// another arm configuration or axis-1 quadrant, where the model can
    /// put the robot in the programmed configuration at that pose (when it
    /// cannot, the model may be what is off — A32), for a target no other
    /// routine and no MoveJ of this one uses, reached the same way each
    /// time.
    ///
    /// # Errors
    /// [`CellError::RobotMismatch`] when the robot is not modeled,
    /// [`CellError::Unknown`] for a routine that does not exist.
    pub fn auto_configure(&self, routine: usize, seed: &[f64; 6]) -> Result<AutoConf, CellError> {
        if !self.robot_modeled {
            return Err(CellError::RobotMismatch(
                self.robot_type.clone().unwrap_or_default(),
            ));
        }
        let r = self
            .build
            .routines
            .get(routine)
            .ok_or_else(|| CellError::Unknown(format!("routine #{routine}")))?;
        let moves = self.build.moves.get(r.moves.clone()).unwrap_or_default();
        let mut plan = AutoConf {
            routine,
            rows: Vec::new(),
            followed: 0,
            to_targets: 0,
            as_programmed: 0,
            joint_moves: 0,
            joint_mismatch: 0,
            skipped: Vec::new(),
        };
        // (target, move index, previous point, joints on arrival).
        let mut arrivals: Vec<(usize, usize, String, [f64; 6])> = Vec::new();
        let mut joint_targets: Vec<usize> = Vec::new();
        // The robot's axes after the previous move, and that move's
        // destination as written.
        let mut posture: Option<([f64; 6], String)> = None;
        for (k, m) in moves.iter().enumerate() {
            let index = r.moves.start + k;
            let label = m.target_label.clone();
            if m.kind == MotionKind::JointAbsolute {
                // The axes are written: the walk goes on from them when
                // they are known before the program runs.
                posture = m.joints.map(|j| (j, label));
                continue;
            }
            let tool = self
                .build
                .tools
                .iter()
                .find(|t| t.name.eq_ignore_ascii_case(&m.tool));
            let (Some(to), Some(tool)) = (m.to, tool) else {
                plan.skipped.push((label, AutoSkip::Unknown));
                posture = None;
                continue;
            };
            let flange = match self.flange_with(tool, &label, to) {
                Ok(f) => f,
                Err(_) => {
                    plan.skipped.push((label, AutoSkip::StationaryTool));
                    posture = None;
                    continue;
                }
            };
            let want = m
                .target
                .and_then(|t| self.build.targets.get(t))
                .and_then(|t| conf_of(t.robconf));
            let start = posture.as_ref().map_or(*seed, |(p, _)| *p);
            let linear = matches!(m.kind, MotionKind::Linear | MotionKind::Circular);
            if linear && let Some((p, from_name)) = posture.as_ref() {
                plan.followed += 1;
                // Where this tool's TCP is now, in world coordinates as
                // `follow_path` takes it (the previous move may have used
                // another tool).
                let from = self
                    .base
                    .compose(fk::flange_pose(&self.robot, p))
                    .compose(tool.tframe);
                match self.follow_path(tool, &label, from, m.via_pose, to, p) {
                    Ok(Some(j)) => {
                        if let Some(t) = m.target {
                            plan.to_targets += 1;
                            if ik::conf_data(&self.robot, &j).is_some_and(|c| want == Some(c)) {
                                plan.as_programmed += 1;
                            }
                            arrivals.push((t, index, from_name.clone(), j));
                        }
                        posture = Some((j, label));
                        continue;
                    }
                    Ok(None) | Err(_) => plan.skipped.push((label.clone(), AutoSkip::OutOfReach)),
                }
            } else if linear {
                plan.skipped.push((label.clone(), AutoSkip::NoStart));
            }
            // A joint move (or a linear one whose start is unknown): the
            // robot is put in the programmed configuration.
            if m.kind == MotionKind::Joint {
                plan.joint_moves += 1;
                joint_targets.extend(m.target);
            }
            let joints = match want {
                Some(w) => match ik::solve_with_conf(&self.robot, &flange, &start, w) {
                    Ok(Some((sol, how))) => {
                        if how != ik::ConfMatch::Exact && m.kind == MotionKind::Joint {
                            plan.joint_mismatch += 1;
                        }
                        Some(sol.joints)
                    }
                    _ => None,
                },
                None => ik::nearest_to_seed(&self.robot, &flange, &start)
                    .ok()
                    .flatten()
                    .map(|s| s.joints),
            };
            posture = joints.map(|j| (j, label));
        }

        // One row per target whose arrival differs, in order of first
        // arrival.
        let mut seen: Vec<usize> = Vec::new();
        for (t, mv, from, joints) in &arrivals {
            if seen.contains(t) {
                continue;
            }
            seen.push(*t);
            let Some(target) = self.build.targets.get(*t) else {
                continue;
            };
            let Some(arrives) = ik::conf_data(&self.robot, joints) else {
                continue;
            };
            let all: Vec<ConfData> = arrivals
                .iter()
                .filter(|a| a.0 == *t)
                .filter_map(|a| ik::conf_data(&self.robot, &a.3))
                .collect();
            let programmed = conf_of(target.robconf);
            if programmed == Some(arrives) && all.iter().all(|c| *c == arrives) {
                continue;
            }
            let change = match programmed {
                None => ConfChange::Unreadable,
                Some(p) if p.cfx != arrives.cfx => ConfChange::Arm,
                Some(p) if p.cf1 != arrives.cf1 => ConfChange::Axis1,
                Some(_) => ConfChange::Wrist,
            };
            let in_routine = moves
                .iter()
                .map(|m| usize::from(m.target == Some(*t)) + usize::from(m.via == Some(*t)))
                .sum::<usize>();
            let blocked = if all.iter().any(|c| *c != arrives) {
                Some(AutoBlock::ArrivesDifferently)
            } else if joint_targets.contains(t) {
                Some(AutoBlock::JointDestination)
            } else if self.literal_span(target.data, &[2], "").is_err() {
                Some(AutoBlock::NotLiteral)
            } else {
                None
            };
            let programmed_joints = programmed.and_then(|want| {
                target
                    .world
                    .and_then(|w| self.flange_for(target, w).ok())
                    .and_then(|f| ik::solve_with_conf(&self.robot, &f, joints, want).ok()?)
                    .filter(|(_, how)| *how == ik::ConfMatch::Exact)
                    .map(|(sol, _)| sol.joints)
            });
            let programmed_possible = programmed_joints.is_some();
            let shared = target.uses > in_routine;
            plan.rows.push(AutoConfRow {
                target: *t,
                mv: *mv,
                from: from.clone(),
                programmed: target.robconf,
                arrives,
                arrives_joints: *joints,
                programmed_joints,
                change,
                programmed_possible,
                shared,
                blocked,
                suggested: blocked.is_none()
                    && programmed_possible
                    && !shared
                    && matches!(change, ConfChange::Arm | ConfChange::Axis1),
            });
        }
        Ok(plan)
    }
}

/// What [`ImportedCell::auto_configure`] found for a routine.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoConf {
    /// Index into [`CellBuild::routines`].
    pub routine: usize,
    /// Targets reached in another configuration than the written one.
    pub rows: Vec<AutoConfRow>,
    /// MoveL/MoveC followed from a known point.
    pub followed: usize,
    /// Of those, how many end at a declared target (the others end at a
    /// point computed by an expression, which has no configuration to
    /// write).
    pub to_targets: usize,
    /// Of those, how many arrive in the configuration written in their
    /// target.
    pub as_programmed: usize,
    /// MoveJ in the routine.
    pub joint_moves: usize,
    /// MoveJ whose programmed configuration the model cannot match exactly
    /// at that pose (the model, not the program, may be what is off: A32).
    pub joint_mismatch: usize,
    /// Moves that could not be followed, by destination as written.
    pub skipped: Vec<(String, AutoSkip)>,
}

/// One proposal of [`ImportedCell::auto_configure`].
#[derive(Debug, Clone, PartialEq)]
pub struct AutoConfRow {
    /// Index into [`CellBuild::targets`].
    pub target: usize,
    /// The move that first arrives at it (index into [`CellBuild::moves`]).
    pub mv: usize,
    /// That move's previous point, as written.
    pub from: String,
    /// `[cf1, cf4, cf6, cfx]` as written.
    pub programmed: [f64; 4],
    /// The configuration the robot arrives in.
    pub arrives: ConfData,
    /// The axes it arrives with (rad; for the preview robot).
    pub arrives_joints: [f64; 6],
    /// The axes of the written configuration at that pose, when the model
    /// can stand there that way (rad).
    pub programmed_joints: Option<[f64; 6]>,
    /// What differs.
    pub change: ConfChange,
    /// The model can put the robot in the written configuration at this
    /// pose.
    pub programmed_possible: bool,
    /// Moves of other routines use the target too.
    pub shared: bool,
    /// Why it should not be written, if it should not.
    pub blocked: Option<AutoBlock>,
    /// Pre-selected (see [`ImportedCell::auto_configure`]).
    pub suggested: bool,
}

/// How an arrival differs from the written configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfChange {
    /// Another arm configuration (`cfx`).
    Arm,
    /// The same arm configuration, another axis-1 quadrant.
    Axis1,
    /// Only the axis-4/6 quadrants.
    Wrist,
    /// The written configuration is not whole numbers.
    Unreadable,
}

/// Why a proposal is not one to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoBlock {
    /// The routine reaches the target in different configurations.
    ArrivesDifferently,
    /// A MoveJ of the routine goes to it in the written configuration.
    JointDestination,
    /// The configuration is not written as numbers.
    NotLiteral,
}

/// Why a move was not followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoSkip {
    /// The destination or tool is only known while the program runs.
    Unknown,
    /// A stationary tool (the robot carries the work object).
    StationaryTool,
    /// The path leaves the robot's reach.
    OutOfReach,
    /// A linear move with no known point before it.
    NoStart,
}

/// Path step of [`ImportedCell::follow_path`] (mm): small enough that
/// consecutive solutions stay on one branch away from singularities.
const FOLLOW_STEP_MM: f64 = 5.0;
/// Orientation step of [`ImportedCell::follow_path`] (degrees).
const FOLLOW_STEP_DEG: f64 = 2.0;
/// At most this many steps per followed move.
const FOLLOW_MAX_STEPS: f64 = 2000.0;

/// One way the robot can stand at a target ([`ImportedCell::conf_options`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConfOption {
    /// Axes 1–6 (rad), within limits.
    pub joints: [f64; 6],
    /// The configuration data these joints have.
    pub conf: ConfData,
    /// Equal to the target's programmed `robconf`.
    pub programmed: bool,
    /// Axis 4 or 6 a whole turn away from the solution within ±180°.
    pub turned: bool,
    /// Axes 4 and 6 are aligned (axis 5 at zero): their split is arbitrary.
    pub wrist_singular: bool,
    /// The axis nearest to one of its limits, and the margin (rad).
    pub tightest: (usize, f64),
    /// The largest single-axis change from the previous point's joints
    /// (axis, rad), when there is a previous point.
    pub from_previous: Option<(usize, f64)>,
}

/// Everything [`ImportedCell::conf_options`] found.
#[derive(Debug, Clone, PartialEq)]
pub struct ConfOptions {
    /// Sorted by axis-1 quadrant, arm configuration, then whole turns.
    pub options: Vec<ConfOption>,
    /// The option a `MoveJ` to the target uses (programmed or closest).
    pub used: Option<usize>,
    /// The option the robot arrives in on the linear or circular move into
    /// the target, followed from the previous point.
    pub arrives: Option<usize>,
    /// How the target is first reached.
    pub approach: Option<MotionKind>,
    /// The previous point of that move, by name.
    pub previous: Option<String>,
    /// False when no arm branch reaches the pose at all (before limits).
    pub reachable: bool,
}

fn same_joints(a: &[f64; 6], b: &[f64; 6]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
}

/// The axis nearest to one of its limits and the margin (rad).
fn tightest_axis(model: &RobotModel, joints: &[f64; 6]) -> (usize, f64) {
    let mut best = (0, f64::INFINITY);
    for (i, (j, lim)) in joints.iter().zip(&model.limits).enumerate() {
        let margin = (j - lim.min).min(lim.max - j);
        if margin < best.1 {
            best = (i, margin);
        }
    }
    best
}

/// The largest single-axis change between two joint vectors (axis, rad).
fn largest_change(from: &[f64; 6], to: &[f64; 6]) -> (usize, f64) {
    let mut best = (0, 0.0);
    for (i, (a, b)) in from.iter().zip(to).enumerate() {
        let d = (b - a).abs();
        if d > best.1 {
            best = (i, d);
        }
    }
    best
}

/// `[cf1, cf4, cf6, cfx]` as configuration data, when they are integers.
pub(crate) fn conf_of(robconf: [f64; 4]) -> Option<ConfData> {
    let int = |v: f64| -> Option<i32> {
        (v.is_finite() && v.fract() == 0.0 && v.abs() < 1000.0).then(|| {
            #[allow(
                clippy::cast_possible_truncation,
                reason = "checked to be a small integer"
            )]
            let i = v as i32;
            i
        })
    };
    Some(ConfData {
        cf1: int(robconf[0])?,
        cf4: int(robconf[1])?,
        cf6: int(robconf[2])?,
        cfx: int(robconf[3])?,
    })
}

// ---------------------------------------------------------------------------
// Export

impl ImportedCell {
    /// Changed modules checked on their own: errors the original text did
    /// not have, as `File.mod:line: message`.
    fn new_module_errors(&self) -> Vec<String> {
        let errors_of = |text: &str| -> Vec<(usize, String)> {
            let parsed = match &self.target {
                Some(t) => parser::parse_module_for(text, t),
                None => parser::parse_module(text),
            };
            let mut diags = parsed.diagnostics;
            if let Some(ast) = &parsed.module {
                diags.extend(match &self.target {
                    Some(t) => check::check_module_for(ast, t),
                    None => check::check_module(ast),
                });
            }
            let index = LineIndex::new(text);
            diags
                .into_iter()
                .filter(|d| d.severity == Severity::Error)
                .map(|d| (index.line_of(d.span.start), d.message))
                .collect()
        };
        let mut out = Vec::new();
        for m in self.modules.iter().filter(|m| m.is_changed()) {
            let before: Vec<String> = errors_of(&m.original).into_iter().map(|(_, e)| e).collect();
            for (line, message) in errors_of(&m.text) {
                if !before.contains(&message) {
                    out.push(format!("{}:{line}: {message}", m.file_name));
                }
            }
        }
        out
    }

    fn replacements(&self) -> Result<std::collections::BTreeMap<String, Vec<u8>>, CellError> {
        let mut out = std::collections::BTreeMap::new();
        for m in self.modules.iter().filter(|m| m.is_changed()) {
            let bytes = irc5::encode_text(&m.text, m.encoding)
                .ok_or_else(|| CellError::Encoding(m.file_name.clone()))?;
            out.insert(m.path.clone(), bytes);
        }
        Ok(out)
    }

    /// Write the backup to `dest` (which must not exist) with the changed
    /// modules replaced and every other file unchanged: a `.tar` when
    /// `dest` ends in `.tar` (only for a backup read from a `.tar`), a
    /// folder otherwise. The change report is written next to it.
    ///
    /// # Errors
    /// [`CellError`] when the task does not build, a changed module has
    /// new errors on its own, a text cannot be encoded, or writing fails.
    pub fn export(&self, dest: &Path) -> Result<ExportOutcome, CellError> {
        self.require_built()?;
        let errors = self.new_module_errors();
        if !errors.is_empty() {
            return Err(CellError::ModuleChecks(errors));
        }
        let replacements = self.replacements()?;
        let as_tar = dest
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("tar"));
        let summary = if as_tar {
            self.backup.export_tar(dest, &replacements)
        } else {
            self.backup.export_dir(dest, &replacements)
        }
        .map_err(|e| CellError::Backup(e.to_string()))?;
        let report = self.change_report(Some((dest, summary.files)));
        let report_path = report_path_for(dest);
        fs::write(&report_path, &report).map_err(|e| {
            CellError::Backup(format!(
                "the backup was written, but its change report could not be ({e})"
            ))
        })?;
        Ok(ExportOutcome {
            dest: dest.to_path_buf(),
            files: summary.files,
            changed: summary.changed,
            report,
            report_path,
        })
    }

    /// Write only the changed module files into the new folder `dir`, for
    /// loading them one by one on the controller. Returns the paths.
    ///
    /// # Errors
    /// As [`ImportedCell::export`]; [`CellError::Nothing`] when nothing
    /// changed.
    pub fn export_modules(&self, dir: &Path) -> Result<Vec<PathBuf>, CellError> {
        self.require_built()?;
        if !self.is_changed() {
            return Err(CellError::Nothing("no module has changed".to_owned()));
        }
        let errors = self.new_module_errors();
        if !errors.is_empty() {
            return Err(CellError::ModuleChecks(errors));
        }
        if dir.exists() {
            return Err(CellError::Backup(format!(
                "{} already exists — choose a new folder",
                dir.display()
            )));
        }
        let replacements = self.replacements()?;
        fs::create_dir_all(dir).map_err(|e| CellError::Backup(e.to_string()))?;
        let mut written = Vec::new();
        for m in self.modules.iter().filter(|m| m.is_changed()) {
            let Some(bytes) = replacements.get(&m.path) else {
                continue;
            };
            let path = dir.join(&m.file_name);
            fs::write(&path, bytes).map_err(|e| CellError::Backup(e.to_string()))?;
            written.push(path);
        }
        Ok(written)
    }

    /// The change report: what changed, how it was verified, and what is
    /// not verified.
    #[must_use]
    pub fn change_report(&self, written: Option<(&Path, usize)>) -> String {
        let mut r = String::new();
        let name_of = |p: &Path| {
            p.file_name().map_or_else(
                || p.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
        };
        r.push_str("OpenStation change report\n=========================\n\n");
        r.push_str(&format!(
            "Source backup: {} ({}, RobotWare {}, {})\nTask: {}\n",
            name_of(&self.origin),
            match self.backup.kind() {
                SourceKind::Tar => ".tar",
                SourceKind::Directory => "folder",
            },
            self.robotware.as_deref().unwrap_or("not stated"),
            self.robot_type
                .as_deref()
                .unwrap_or("robot type not stated"),
            self.task_name
        ));
        if let Some((dest, files)) = written {
            r.push_str(&format!(
                "Written: {} ({files} files; every file except the changed modules is \
                 byte-identical to the source)\n",
                name_of(dest)
            ));
        }
        r.push_str("\nChanged modules\n---------------\n");
        let changed: Vec<&CellModule> = self.modules.iter().filter(|m| m.is_changed()).collect();
        if changed.is_empty() {
            r.push_str("(none — the backup is unchanged)\n");
        }
        for m in &changed {
            match changed_lines(&m.original, &m.text) {
                Some(lines) => {
                    let shown: Vec<String> =
                        lines.iter().take(20).map(ToString::to_string).collect();
                    r.push_str(&format!(
                        "{}: {} line(s) changed (line {}{})\n",
                        m.path,
                        lines.len(),
                        shown.join(", "),
                        if lines.len() > shown.len() {
                            ", …"
                        } else {
                            ""
                        }
                    ));
                }
                None => r.push_str(&format!(
                    "{}: {} to {} lines\n",
                    m.path,
                    m.original.lines().count(),
                    m.text.lines().count()
                )),
            }
        }
        r.push_str("\nEdits, in order\n---------------\n");
        if self.edits.is_empty() {
            r.push_str("(none)\n");
        }
        for (i, e) in self.edits.iter().enumerate() {
            r.push_str(&format!("{}. {e}\n", i + 1));
        }
        r.push_str("\nVerification\n------------\n");
        r.push_str(&format!(
            "Build of the task for RobotWare {}: {} error(s), {} warning(s).\n",
            self.robotware.as_deref().unwrap_or("(any)"),
            self.build.errors(),
            self.build
                .diagnostics
                .iter()
                .filter(|d| d.severity == Severity::Warning)
                .count()
        ));
        let new_errors = self.new_module_errors();
        r.push_str(&format!(
            "Each changed module checked on its own: {} new error(s).\n",
            new_errors.len()
        ));
        match &self.last_run {
            Some(run) if run.revision == self.revision => r.push_str(&format!(
                "Simulation of '{}' on the virtual controller after the last edit: {} \
                 (cycle time {:.1} s).\n",
                run.entry,
                if run.clean {
                    "ran to the end without errors"
                } else {
                    "FAILED"
                },
                run.cycle_s
            )),
            Some(_) => {
                r.push_str("Simulation: the program was NOT simulated after the last edit.\n")
            }
            None => r.push_str("Simulation: the program was NOT simulated.\n"),
        }
        r.push_str(
            "\nNot verified\n------------\n\
             - That a controller restores a backup whose module text was edited is not yet \
             verified on a controller (assumption A29). Restore it on a virtual controller \
             first, or load the changed modules alone.\n\
             - The simulation models the robot's kinematics and the program's logic. It does \
             not model the process, the cell's devices (inputs a wait expects are answered \
             after a set response time — assumption A30), collisions, or the controller's \
             exact motion planner.\n\
             - Before running at full speed: step through the changed paths at low speed \
             with the real tool and work object.\n",
        );
        r
    }
}

/// `dest` with `.openstation-report.txt` appended to its file name.
fn report_path_for(dest: &Path) -> PathBuf {
    let mut name = dest
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".openstation-report.txt");
    dest.with_file_name(name)
}

// ---------------------------------------------------------------------------
// Sample backup

/// Write a small **synthetic** backup into the new folder `dir`: the same
/// layout as a RobotWare 6 backup (index, task modules, configuration), a
/// torch-cutting task with a seam of linear and circular moves in a work
/// object. Invented names and values; for demos and tests, never for a
/// controller (it has no system files).
///
/// # Errors
/// An I/O error when `dir` exists or cannot be written.
pub fn write_sample_backup(dir: &Path) -> std::io::Result<()> {
    if dir.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("{} already exists", dir.display()),
        ));
    }
    for (path, text) in SAMPLE_FILES {
        let file = dir.join(path);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(file, text.replace('\n', "\r\n"))?;
    }
    fs::create_dir_all(dir.join("HOME"))?;
    Ok(())
}

/// The sample backup's files (LF here; written with CRLF line ends, as
/// controllers write them).
const SAMPLE_FILES: [(&str, &str); 6] = [
    (
        "BACKINFO/backinfo.txt",
        "# Synthetic sample written by OpenStation: not a controller backup.\n\
         >>PRODUCTS_ID:\n\
         RobotWare Version: 6.10.01.00\n\
         \n  English\n  IRB 4600-40/2.55 Type C\n\n\
         >>HOME:\n\n\
         >>SYSPAR:\nMOC.cfg\nEIO.cfg\n\n\
         >>TASK1: (T_ROB1,,)\n\
         PROGMOD\\MainModule.mod @ \n\
         PROGMOD\\Seams.mod @ \n\
         SYSMOD\\Service.sys @ \n\n\
         >>EOF:\n",
    ),
    (
        "RAPID/TASK1/PROGMOD/MainModule.mod",
        "MODULE MainModule\n\
         \x20   ! Synthetic sample cell: a torch on a table.\n\
         \x20   PERS tooldata tTorch:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];\n\
         \x20   TASK PERS wobjdata wTable:=[FALSE,TRUE,\"\",[[1300,-250,500],[1,0,0,0]],[[0,0,0],[1,0,0,0]]];\n\
         \x20   PROC main()\n\
         \x20       GoHome;\n\
         \x20       Seam_1;\n\
         \x20       GoHome;\n\
         \x20   ENDPROC\n\
         ENDMODULE\n",
    ),
    (
        "RAPID/TASK1/PROGMOD/Seams.mod",
        "MODULE Seams\n\
         \x20   CONST robtarget pStart:=[[100,100,0],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];\n\
         \x20   CONST robtarget pEdge:=[[400,100,0],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];\n\
         \x20   CONST robtarget pArcMid:=[[500,200,0],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];\n\
         \x20   CONST robtarget pArcEnd:=[[400,300,0],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];\n\
         \x20   CONST robtarget pBack:=[[100,300,0],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];\n\
         \x20   PROC Seam_1()\n\
         \x20       MoveJ Offs(pStart,0,0,80),v1000,z20,tTorch\\WObj:=wTable;\n\
         \x20       MoveL pStart,v200,fine,tTorch\\WObj:=wTable;\n\
         \x20       TorchOn;\n\
         \x20       MoveL pEdge,v100,z1,tTorch\\WObj:=wTable;\n\
         \x20       MoveC pArcMid,pArcEnd,v100,z1,tTorch\\WObj:=wTable;\n\
         \x20       MoveL pBack,v100,fine,tTorch\\WObj:=wTable;\n\
         \x20       TorchOff;\n\
         \x20       MoveL Offs(pBack,0,0,80),v500,z20,tTorch\\WObj:=wTable;\n\
         \x20   ENDPROC\n\
         ENDMODULE\n",
    ),
    (
        "RAPID/TASK1/SYSMOD/Service.sys",
        "MODULE Service(SYSMODULE)\n\
         \x20   CONST robtarget pHome:=[[1100,0,1300],[0,0,1,0],[0,0,0,0],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];\n\
         \x20   PROC GoHome()\n\
         \x20       MoveJ pHome,v1000,fine,tTorch;\n\
         \x20   ENDPROC\n\
         \x20   PROC TorchOn()\n\
         \x20       Set doTorch;\n\
         \x20       WaitDI diArcOk,1;\n\
         \x20   ENDPROC\n\
         \x20   PROC TorchOff()\n\
         \x20       Reset doTorch;\n\
         \x20   ENDPROC\n\
         ENDMODULE\n",
    ),
    (
        "SYSPAR/MOC.cfg",
        "MOC:CFG_1.0:6:0::\n# Synthetic sample: no motion parameters.\n",
    ),
    (
        "SYSPAR/EIO.cfg",
        "EIO:CFG_1.0:6:1::\n# Synthetic sample: the signals the program uses, and a beacon it does not.\n\
         EIO_SIGNAL:\n\n\
         \x20     -Name \"doTorch\" -SignalType \"DO\"\\\n\
         \x20     -Access \"All\"\n\n\
         \x20     -Name \"diArcOk\" -SignalType \"DI\"\\\n\
         \x20     -Access \"All\"\n\n\
         \x20     -Name \"doBeacon\" -SignalType \"DO\"\\\n\
         \x20     -Access \"All\"\n",
    ),
];

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-cell-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample(tag: &str) -> (PathBuf, ImportedCell) {
        let root = scratch(tag);
        let backup = root.join("SampleCell");
        write_sample_backup(&backup).unwrap();
        let cell = ImportedCell::open(&backup).unwrap();
        (root, cell)
    }

    #[test]
    fn the_sample_imports_and_builds_cleanly() {
        let (_root, cell) = sample("import");
        assert_eq!(cell.task_name, "T_ROB1");
        assert_eq!(cell.robotware.as_deref(), Some("6.10.01.00"));
        assert!(cell.robot_modeled);
        assert_eq!(cell.modules.len(), 3);
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        let b = &cell.build;
        assert_eq!(b.frames.len(), 1);
        assert_eq!(b.frames[0].name, "wTable");
        assert!(b.frames[0].editable);
        assert_eq!(b.targets.len(), 6);
        assert!(b.targets.iter().all(|t| t.editable));
        let names: Vec<&str> = b.routines.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["main", "Seam_1", "GoHome", "TorchOn", "TorchOff"]);
        assert_eq!(b.routines[1].moves.len(), 6);
        assert_eq!(b.routines[1].calls, ["TorchOn", "TorchOff"]);
        assert_eq!(b.routines[3].signals, ["doTorch"]);
        assert_eq!(b.routines[3].waits, 1);
    }

    /// The sample backup with its robot line, and optionally its table and
    /// home, rewritten.
    fn sample_with_robot(tag: &str, line: &str, near: bool) -> (PathBuf, ImportedCell) {
        let root = scratch(tag);
        let backup = root.join("SampleCell");
        write_sample_backup(&backup).unwrap();
        let rewrite = |file: &str, from: &str, to: &str| {
            let path = backup.join(file);
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains(from), "{file} must hold {from}");
            fs::write(&path, text.replace(from, to)).unwrap();
        };
        rewrite("BACKINFO/backinfo.txt", "IRB 4600-40/2.55 Type C", line);
        if near {
            rewrite(
                "RAPID/TASK1/PROGMOD/MainModule.mod",
                "[[1300,-250,500],[1,0,0,0]]",
                "[[150,-200,100],[1,0,0,0]]",
            );
            rewrite(
                "RAPID/TASK1/SYSMOD/Service.sys",
                "[[1100,0,1300],[0,0,1,0]",
                "[[350,0,500],[0,0,1,0]",
            );
        }
        let cell = ImportedCell::open(&backup).unwrap();
        (root, cell)
    }

    #[test]
    fn backup_robot_line_selects_the_model() {
        let (_root, mut cell) = sample_with_robot("irb1200", "IRB 1200-7/0.7", true);
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        assert_eq!(cell.robot_desc.id, "irb1200-7-0.7");
        assert!(cell.robot_modeled);
        assert_eq!(cell.robot_label(), "ABB IRB 1200-7/0.7");
        assert_eq!(cell.robot().name, "IRB 1200-7/0.7");
        assert_eq!(
            *cell.robot(),
            RobotModel::from_description(&robots::IRB1200_7_07)
        );
        // Every programmed target is within this robot's reach with the
        // torch: an in-limit IK solution for the flange under it.
        let tool = cell
            .build
            .tools
            .iter()
            .find(|t| t.name == "tTorch")
            .unwrap()
            .tframe;
        for t in &cell.build.targets {
            let flange = t.world.unwrap().compose(tool.inverse());
            let solutions = ik::solve_flange(cell.robot(), &flange).unwrap();
            assert!(!solutions.solutions.is_empty(), "{} out of reach", t.name);
        }
        let reach = cell.preflight().unwrap();
        assert!(
            reach
                .iter()
                .all(|r| !matches!(r, Reach::Unreachable | Reach::Unknown)),
            "{reach:?}"
        );
        // The whole program runs on the IRB 1200.
        let report = cell.simulate(&RunSettings::default()).unwrap();
        assert!(report.error.is_none(), "{:#?}", report.log);
        assert_eq!(cell.insights.as_ref().unwrap().stats.moves, 8);
        // The same program at the IRB 4600's table is out of an IRB 1200's
        // reach: the robot matters.
        let (_far, mut far) = sample_with_robot("irb1200-far", "IRB 1200-7/0.7", false);
        assert!(far.robot_modeled);
        let ran = far.simulate(&RunSettings::default()).unwrap();
        assert!(ran.error.is_some(), "the far table cannot be reached");
    }

    #[test]
    fn unknown_robot_line_still_refuses_simulation() {
        let (_root, mut cell) = sample_with_robot("irb6700", "IRB 6700-200/2.60 Type B", false);
        assert!(!cell.robot_modeled);
        // The user reads the backup's own robot line, never the stand-in's
        // name.
        let label = cell.robot_label();
        assert!(
            label.starts_with("IRB 6700-200/2.60 Type B (not modelled"),
            "{label}"
        );
        assert!(!label.contains("4600"), "{label}");
        assert_eq!(cell.robot_desc.id, robots::DEFAULT_ID);
        assert_eq!(*cell.robot(), RobotModel::irb4600_40_255());
        // The 3D robot is the IRB 4600-40/2.55, as before the catalog.
        let state = crate::state::AppState::from_backup(cell.clone());
        assert_eq!(
            state.robot.as_ref().unwrap().description.id,
            robots::DEFAULT_ID
        );
        let err = cell.simulate(&RunSettings::default()).unwrap_err();
        assert!(matches!(err, CellError::RobotMismatch(_)), "{err}");
        let text = err.to_string();
        assert!(text.contains("IRB 6700-200/2.60 Type B"), "{text}");
        for d in robots::catalog() {
            assert!(text.contains(d.name), "{text}");
        }
    }

    #[test]
    fn a_station_runs_linear_moves_are_those_with_closest_approaches() {
        let mark = |t_start: f64, t_end: f64, at: usize| exec::ExecMark {
            t_start,
            t_end,
            span: pir::Span::new(at, at + 4),
            speed_override: None,
        };
        let report = RunReport {
            // A joint move, an instant signal change, a linear move.
            marks: vec![mark(0.0, 1.0, 0), mark(1.0, 1.0, 10), mark(1.0, 2.5, 20)],
            closest: vec![exec::MoveClosest {
                span: pir::Span::new(20, 24),
                label: "MoveL",
                target: "p1".to_owned(),
                wrist: (0.5, 2.0),
                shoulder: (900.0, 2.0),
                elbow: (0.7, 2.0),
            }],
            ..RunReport::default()
        };
        let motions = station_motions(&report);
        assert_eq!(
            motions,
            [
                MotionSpan {
                    t_start: 0.0,
                    t_end: 1.0,
                    cartesian: false,
                    tool: Some(0),
                },
                MotionSpan {
                    t_start: 1.0,
                    t_end: 2.5,
                    cartesian: true,
                    tool: Some(0),
                },
            ]
        );
        // Only the linear move's samples count for the wrist.
        let robot = RobotModel::irb4600_40_255();
        let report = RunReport {
            trajectory: vec![
                TrajSample {
                    t: 0.5,
                    joints: [0.0, 0.0, 0.0, 0.0, 0.01, 0.0],
                },
                TrajSample {
                    t: 2.0,
                    joints: [0.0, 0.0, 0.0, 0.0, 0.3, 0.0],
                },
            ],
            ..report
        };
        let s = station_path_stats(&robot, &report);
        assert_eq!(s.wrist, Some((0.3, 2.0)));
    }

    #[test]
    fn path_stats_find_the_closest_approaches() {
        let robot = RobotModel::irb4600_40_255();
        let point = |t: f64, a1: f64, a5: f64| TrajSample {
            t,
            joints: [a1, 0.0, 0.0, 0.0, a5, 0.0],
        };
        // A joint move over (0, 2], then a linear move over (2, 4] with
        // another tool.
        let mut motions = [
            MotionSpan {
                t_start: 0.0,
                t_end: 2.0,
                cartesian: false,
                tool: Some(0),
            },
            MotionSpan {
                t_start: 2.0,
                t_end: 4.0,
                cartesian: true,
                tool: Some(1),
            },
        ];
        let trajectory = [
            point(0.0, 0.0, 0.0),
            point(1.0, 0.0, 0.05),
            point(2.0, 3.0, 0.5),
            point(3.0, 0.0, 0.2),
            point(4.0, 0.0, -0.3),
        ];
        // The first sample is the flange; the jump to the tool point at
        // the first motion's start is not a speed. Same at t = 2 -> 3,
        // where another tool takes over.
        let tcp = [
            (0.0, DVec3::ZERO),
            (1.0, DVec3::new(900.0, 0.0, 0.0)),
            (2.0, DVec3::new(950.0, 0.0, 0.0)),
            (3.0, DVec3::new(5000.0, 0.0, 0.0)),
            (4.0, DVec3::new(5080.0, 0.0, 0.0)),
        ];
        let speeds = tcp_speeds(&tcp, &motions);
        assert_eq!(speeds, [None, None, Some(50.0), None, Some(80.0)]);
        let s = PathStats::of(&robot, &trajectory, &tcp, &speeds, &motions);
        // Axis 5 passed 0 in the joint move: only the linear move counts.
        assert_eq!(s.wrist, Some((0.2, 3.0)));
        assert_eq!(s.peak_speed, Some((80.0, 4.0)));
        assert_eq!(s.peak_cartesian, Some((80.0, 4.0)));
        // Shoulder and elbow: the linear move's samples only (axes 2 and 3
        // at 0 in both, so the first keeps the minimum).
        let d = ik::singularity_distance(&robot, &[0.0; 6]).unwrap();
        assert_eq!(s.shoulder, Some((d.shoulder_mm, 3.0)));
        assert_eq!(s.elbow, Some((d.elbow_rad, 3.0)));
        assert!(d.shoulder_mm > 100.0 && d.elbow_rad > 0.01, "{d:?}");
        let joint_only = [motions[0]];
        let s = PathStats::of(
            &robot,
            &trajectory,
            &tcp,
            &tcp_speeds(&tcp, &joint_only),
            &joint_only,
        );
        assert_eq!((s.peak_speed, s.peak_cartesian), (Some((50.0, 2.0)), None));
        assert_eq!((s.wrist, s.shoulder, s.elbow), (None, None, None));
        let s = PathStats::of(&robot, &trajectory, &tcp, &speeds, &motions);
        // Axis 1 came within (limit - 3.0 rad) of its upper limit at t = 2.
        let (margin, t) = s.limit_margin[0].unwrap();
        assert!((margin - (robot.limits[0].max - 3.0)).abs() < 1e-12);
        assert_eq!(t, 2.0);
        assert_eq!(
            PathStats::of(&robot, &[], &[], &[], &[]),
            PathStats::default()
        );
        assert!(tcp_speeds(&[], &motions).is_empty());
        // Back-to-back moves of one tool: the step across them is motion.
        motions[1].tool = Some(0);
        assert_eq!(tcp_speeds(&tcp, &motions)[3], Some(4050.0));
        // A wait between them breaks the chain.
        motions[1].t_start = 2.5;
        assert_eq!(tcp_speeds(&tcp, &motions)[3], None);

        // A real run fills them in, below any jump between tools.
        let (_root, mut cell) = sample("path-stats");
        cell.simulate(&RunSettings::default()).unwrap();
        let run = cell.insights.unwrap();
        let p = run.path;
        assert!(p.wrist.is_some(), "the sample has linear moves");
        assert_eq!(run.tcp_speed.len(), run.tcp_world.len());
        // The flange -> tool jump at the first motion's start is no speed.
        assert_eq!(run.tcp_speed.get(1), Some(&None));
        let (_, peak_t) = p.peak_speed.unwrap();
        assert!(run.mark_at(peak_t).is_some_and(|m| m.mv.is_some()));
        // Linear and circular moves keep to the programmed speeds; the
        // sample's fastest is v500.
        let (peak, _) = p.peak_cartesian.unwrap();
        assert!(peak > 100.0 && peak <= 500.0 + 1e-6, "{peak} mm/s");
        assert!(p.limit_margin.iter().all(Option::is_some));
    }

    #[test]
    fn a_patch_that_breaks_the_build_is_taken_back() {
        let (_root, mut cell) = sample("rollback");
        let before: Vec<String> = cell.modules.iter().map(|m| m.text.clone()).collect();
        let module = cell
            .modules
            .iter()
            .position(|m| m.file_name == "Seams.mod")
            .unwrap();
        let at = cell.modules[module].text.find("pEdge:=").unwrap();
        let err = cell
            .apply(
                vec![Patch {
                    module,
                    span: Span {
                        start: at,
                        end: at + "pEdge".len(),
                    },
                    text: "1bad".to_owned(),
                }],
                vec!["a broken edit".to_owned()],
            )
            .unwrap_err();
        assert!(err.to_string().contains("not applied"), "{err}");
        assert!(err.to_string().contains("Seams.mod"), "{err}");
        // Nothing of it remains: text, edit list, undo history, build.
        let after: Vec<String> = cell.modules.iter().map(|m| m.text.clone()).collect();
        assert_eq!(after, before);
        assert!(cell.edits().is_empty());
        assert!(cell.build.is_clean());
        assert!(matches!(cell.undo(), Err(CellError::Nothing(_))));
    }

    #[test]
    fn a_job_runs_on_another_thread_like_on_this_one() {
        let (_root, mut cell) = sample("thread");
        let settings = RunSettings::default();
        let job = cell.job(&settings).unwrap();
        // The UI runs jobs off the UI thread: a job owns everything it needs.
        let handle = std::thread::spawn(move || job.run());
        let (report, insights) = handle.join().unwrap();
        let here = cell.simulate(&settings).unwrap();
        assert_eq!(report.log, here.log);
        assert_eq!(report.cycle_time_s, here.cycle_time_s);
        assert!(insights.clean);
        assert_eq!(insights.revision, cell.revision());
        // Recording it makes it the cell's last run.
        cell.record_run(insights.clone());
        assert_eq!(cell.insights.as_ref(), Some(&insights));
    }

    #[test]
    fn signals_are_checked_against_the_io_configuration() {
        let (_root, mut cell) = sample("io");
        let io = cell.io.clone().unwrap();
        assert_eq!(io.unreadable, 0);
        let names: Vec<(&str, &str)> = io
            .signals
            .iter()
            .map(|s| (s.name.as_str(), s.kind.label()))
            .collect();
        assert_eq!(
            names,
            [("doTorch", "DO"), ("diArcOk", "DI"), ("doBeacon", "DO")]
        );
        assert!(io.signal("DOTORCH").is_some(), "names compare without case");
        let uses: Vec<(&str, &str)> = cell
            .build
            .signal_uses
            .iter()
            .map(|u| (u.instruction.as_str(), u.signal.as_str()))
            .collect();
        assert_eq!(
            uses,
            [
                ("Set", "doTorch"),
                ("WaitDI", "diArcOk"),
                ("Reset", "doTorch")
            ]
        );
        let at = cell.build.signal_uses[0].at.unwrap();
        assert_eq!(cell.describe_at(Some(at)), "Service.sys:7");
        assert!(cell.io_issues().is_empty());

        // A misspelled output and a wait on an output.
        let service = 2;
        let text = cell.modules[service]
            .text
            .replace("Reset doTorch;", "Reset doTorhc;")
            .replace("WaitDI diArcOk,1;", "WaitDI doTorch,1;");
        cell.set_module_text(service, text).unwrap();
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        let issues = cell.io_issues();
        assert_eq!(issues.len(), 2, "{issues:?}");
        assert_eq!(
            issues[0],
            (
                1,
                IoIssue::WrongKind {
                    expected: SignalKind::Di,
                    configured: SignalKind::Do
                }
            )
        );
        assert_eq!(issues[1], (2, IoIssue::NotConfigured));

        // Without an EIO.cfg there is nothing to check against.
        cell.io = None;
        assert!(cell.io_issues().is_empty());
        assert_eq!(SignalKind::expected_by("InvertDO"), Some(SignalKind::Do));
        assert_eq!(SignalKind::expected_by("MoveL"), None);
        assert_eq!(SignalKind::parse("gi"), SignalKind::Gi);
        assert_eq!(SignalKind::parse("XYZ").label(), "XYZ");
    }

    #[test]
    fn a_warm_start_measures_from_where_a_cycle_ends() {
        let (_root, mut cell) = sample("warm");
        let cold = cell.simulate(&RunSettings::default()).unwrap();
        assert_eq!(cell.insights.as_ref().unwrap().start, RunStart::Given);
        let warm_settings = RunSettings {
            warm_start: true,
            ..RunSettings::default()
        };
        let warm = cell.simulate(&warm_settings).unwrap();
        assert!(warm.error.is_none(), "{:#?}", warm.log);
        assert_eq!(
            cell.insights.as_ref().unwrap().start,
            RunStart::AfterFirstRun
        );
        // The measured run starts where the first one ended …
        assert_eq!(warm.trajectory[0].joints, cold.final_joints);
        // … and is the same run as a cold one from there.
        let from_end = cell
            .simulate(&RunSettings {
                start_joints: cold.final_joints,
                ..RunSettings::default()
            })
            .unwrap();
        assert_eq!(warm.log, from_end.log);
        assert_eq!(warm.cycle_time_s, from_end.cycle_time_s);

        // A first run that stops (nothing answers the torch's input):
        // the measured run starts as asked.
        cell.response_s = None;
        let report = cell.simulate(&warm_settings).unwrap();
        assert!(report.error.is_some());
        assert_eq!(report.trajectory[0].joints, [0.0; 6]);
        assert_eq!(
            cell.insights.as_ref().unwrap().start,
            RunStart::FirstRunFailed
        );
    }

    #[test]
    fn slow_moves_are_those_far_below_their_speed_data() {
        let robot = RobotModel::irb4600_40_255();
        let still = [0.0, 0.3, -0.2, 0.0, 0.8, 0.0];
        let turned = [0.0, 0.3, -0.2, 0.0, 0.8, 1.0];
        let at = |t: f64, joints: [f64; 6]| TrajSample { t, joints };
        let trajectory = [
            at(0.0, still),
            at(10.0, still),
            at(11.2, still),
            at(11.5, still),
            at(13.5, turned),
        ];
        // Straight along x: 100 mm in 10 s, 100 mm in 1.2 s, 10 mm in
        // 0.3 s, then 1 mm while the wrist turns by 1 rad in 2 s.
        let tcp = [
            (0.0, DVec3::ZERO),
            (10.0, DVec3::new(100.0, 0.0, 0.0)),
            (11.2, DVec3::new(200.0, 0.0, 0.0)),
            (11.5, DVec3::new(210.0, 0.0, 0.0)),
            (13.5, DVec3::new(211.0, 0.0, 0.0)),
        ];
        let span = |t_start: f64, t_end: f64| MotionSpan {
            t_start,
            t_end,
            cartesian: true,
            tool: Some(0),
        };
        let spans = [
            span(-1.0, 10.0),
            span(10.0, 11.2),
            span(11.2, 11.5),
            span(11.5, 13.5),
        ];
        let speeds = tcp_speeds(&tcp, &spans);
        let timed = |mark: usize, t_start: f64, t_end: f64| TimedMove {
            mark,
            t_start,
            t_end,
            v_tcp: 100.0,
            v_ori: 0.5,
        };
        let moves = [
            timed(0, -1.0, 10.0),
            timed(1, 10.0, 11.2),
            timed(2, 11.2, 11.5),
            timed(3, 11.5, 13.5),
        ];
        let slow = slow_moves(&robot, &trajectory, &tcp, &speeds, &moves);
        // Only the first: 11 s for what v100 does in 1 s. The second is
        // close to its speed data, the third only 0.2 s over (ramps), the
        // fourth is reorientation-bound (1 rad at 0.5 rad/s = 2 s).
        assert_eq!(slow.len(), 1, "{slow:?}");
        assert_eq!(slow[0].mark, 0);
        assert!((slow[0].programmed_s - 1.0).abs() < 1e-9);
        assert!((slow[0].actual_s - 11.0).abs() < 1e-9);
        assert!((slow[0].over_s() - 10.0).abs() < 1e-9);
        assert!(slow_moves(&robot, &[], &[], &[], &[]).is_empty());

        // The sample, run from the all-zero pose: no move held back.
        let (_root, mut cell) = sample("slow");
        cell.simulate(&RunSettings::default()).unwrap();
        let run = cell.insights.unwrap();
        assert!(run.slow.is_empty(), "{:?}", run.slow);
        assert!(cell.build.moves.iter().all(|m| m.speed_data.is_some()));
    }

    #[test]
    fn the_robot_can_be_put_on_a_target_with_its_tool() {
        let (_root, cell) = sample("on-target");
        let t = cell.build.target_by_name("pEdge").unwrap();
        let (joints, how) = cell.joints_for_target(t, &[0.0; 6]).unwrap().unwrap();
        assert!(cell.robot().within_limits(&joints));
        // FK with the tool lands the TCP on the target's world pose.
        let target = &cell.build.targets[t];
        let tool = &cell.build.tools[target.tool.unwrap()];
        let tcp = cell
            .base
            .compose(fk::flange_pose(cell.robot(), &joints))
            .compose(tool.tframe);
        let want = target.world.unwrap();
        assert!((tcp.translation - want.translation).length() < 1e-6);
        assert!(tcp.rotation.dot(want.rotation).abs() > 1.0 - 1e-9);
        // The answer says how the programmed configuration was honored.
        assert!(matches!(
            how,
            ConfMatch::Exact | ConfMatch::Arm | ConfMatch::Nearest
        ));
        assert!(matches!(
            cell.joints_for_target(99, &[0.0; 6]),
            Err(CellError::Unknown(_))
        ));
    }

    #[test]
    fn targets_and_paths_are_placed_in_world_coordinates() {
        let (_root, cell) = sample("world");
        let b = &cell.build;
        let start = &b.targets[b.target_by_name("pstart").unwrap()];
        assert_eq!(start.frame, FrameRef::Frame(0));
        assert_eq!(start.uses, 1);
        // wTable's user frame is at (1300, -250, 500): pStart (100, 100, 0)
        // lands at (1400, -150, 500).
        let world = start.world.unwrap();
        assert!((world.translation - DVec3::new(1400.0, -150.0, 500.0)).length() < 1e-9);
        // The home target is programmed without a work object: world.
        let home = &b.targets[b.target_by_name("pHome").unwrap()];
        assert_eq!(home.frame, FrameRef::World);
        assert_eq!(b.tools[home.tool.unwrap()].name, "tTorch");

        let seam = &b.routines[b.routine_by_name("Seam_1").unwrap()];
        let moves = &b.moves[seam.moves.clone()];
        // The approach is computed by Offs(pStart, 0, 0, 80): placed from
        // its static value, 80 mm above pStart.
        assert_eq!(moves[0].target_label, "<expression>");
        let approach = moves[0].to.unwrap().translation;
        assert!((approach - DVec3::new(1400.0, -150.0, 580.0)).length() < 1e-9);
        assert_eq!(
            moves[0].points.len(),
            1,
            "a routine's first move has no start"
        );
        // A linear move is a straight segment from the previous destination.
        assert_eq!(moves[1].points.len(), 2);
        // The circular move is sampled along its arc, through the circle point.
        let arc = &moves[3];
        assert_eq!(arc.kind, MotionKind::Circular);
        assert_eq!(arc.points.len(), ARC_SAMPLES + 1);
        let via = arc.via_pose.unwrap().translation;
        let nearest = arc
            .points
            .iter()
            .map(|p| (*p - via).length())
            .fold(f64::INFINITY, f64::min);
        assert!(nearest < 15.0, "{nearest}");
        assert_eq!(arc.at.map(|a| a.line), Some(12));
        assert_eq!(cell.describe_at(arc.at), "Seams.mod:12");
    }

    #[test]
    fn a_target_edit_patches_only_its_numbers() {
        let (_root, mut cell) = sample("edit");
        let i = cell.build.target_by_name("pEdge").unwrap();
        let mut local = cell.build.targets[i].local;
        local.translation.x += 12.5;
        cell.set_target_local(i, local).unwrap();
        let seams = cell
            .modules
            .iter()
            .find(|m| m.file_name == "Seams.mod")
            .unwrap();
        assert!(seams.is_changed());
        let lines = changed_lines(&seams.original, &seams.text).unwrap();
        assert_eq!(lines, [3]);
        assert!(
            seams
                .text
                .contains("CONST robtarget pEdge:=[[412.5,100,0],[0,0,1,0],[0,0,0,0],[9E+09,")
        );
        // Everything else is byte-identical.
        let others: Vec<&CellModule> = cell
            .modules
            .iter()
            .filter(|m| m.file_name != "Seams.mod")
            .collect();
        assert!(others.iter().all(|m| !m.is_changed()));
        // The build follows the edit, and the log says what happened.
        assert!(cell.build.is_clean());
        let t = &cell.build.targets[i];
        assert!((t.local.translation.x - 412.5).abs() < 1e-9);
        assert_eq!(cell.edits().len(), 1);
        assert!(cell.edits()[0].starts_with("pEdge (Seams.mod:3): position"));
        // Undo restores the original text exactly.
        let edited = cell.modules.clone();
        cell.undo().unwrap();
        assert!(!cell.is_changed());
        assert!(cell.edits().is_empty());
        assert!(cell.undo().is_err());
        // Redo puts the edit back, log and all; a new edit drops the redo.
        assert_eq!((cell.undo_depth(), cell.redo_depth()), (0, 1));
        cell.redo().unwrap();
        let texts = |m: &[CellModule]| m.iter().map(|m| m.text.clone()).collect::<Vec<_>>();
        assert_eq!(texts(&cell.modules), texts(&edited));
        assert!(cell.edits()[0].starts_with("pEdge (Seams.mod:3): position"));
        assert!((cell.build.targets[i].local.translation.x - 412.5).abs() < 1e-9);
        assert!(cell.redo().is_err());
        cell.undo().unwrap();
        cell.set_target_local(i, local).unwrap();
        assert_eq!((cell.undo_depth(), cell.redo_depth()), (1, 0));
    }

    #[test]
    fn rotations_world_poses_and_work_objects_edit_in_place() {
        let (_root, mut cell) = sample("rot");
        let i = cell.build.target_by_name("pArcEnd").unwrap();
        // Turn the tool 90° about the target's own Z.
        let mut local = cell.build.targets[i].local;
        local.rotation *= DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2);
        cell.set_target_local(i, local).unwrap();
        let t = &cell.build.targets[i];
        assert!(t.local.rotation.angle_between(local.rotation) < 1e-7);
        assert!((t.local.translation - DVec3::new(400.0, 300.0, 0.0)).length() < 1e-12);

        // A world pose is converted into the target's work object.
        let j = cell.build.target_by_name("pBack").unwrap();
        let mut world = cell.build.targets[j].world.unwrap();
        world.translation.z += 5.0;
        cell.set_target_world(j, world).unwrap();
        assert!((cell.build.targets[j].local.translation.z - 5.0).abs() < 1e-9);

        // Moving the work object moves every target in it, and only the
        // work object's text changes.
        let main_before = cell.modules[0].text.clone();
        let seams_before = cell.modules[1].text.clone();
        let mut user = cell.build.frames[0].user;
        user.translation.y += 100.0;
        cell.set_frame_user(0, user).unwrap();
        assert_ne!(cell.modules[0].text, main_before);
        assert_eq!(cell.modules[1].text, seams_before);
        let start = &cell.build.targets[cell.build.target_by_name("pStart").unwrap()];
        assert!((start.world.unwrap().translation.y - (-50.0)).abs() < 1e-9);
        assert!(cell.modules[0].text.contains("[[1300,-150,500],[1,0,0,0]]"));
        assert_eq!(cell.edits().len(), 3);
    }

    #[test]
    fn targets_move_onto_world_points_keeping_their_orientation() {
        let (_root, mut cell) = sample("moveto");
        // A turned work object, so world and work-object coordinates differ.
        let wt = cell
            .build
            .frames
            .iter()
            .position(|f| f.name == "wTable")
            .unwrap();
        let turned = Pose {
            translation: DVec3::new(1300.0, -250.0, 500.0),
            rotation: DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2),
        };
        cell.set_frame_user(wt, turned).unwrap();
        let ps = cell.build.target_by_name("pStart").unwrap();
        let pe = cell.build.target_by_name("pEdge").unwrap();
        let before = cell.build.targets[ps].clone();
        let goal = before.world.unwrap().translation + DVec3::new(0.8, -0.3, 0.0);
        let edge_now = cell.build.targets[pe].world.unwrap().translation;
        let text_before = cell.modules[1].text.clone();
        let n = cell
            .move_targets_to(
                &[(ps, goal), (ps, goal), (pe, edge_now)],
                "onto CAD hole centres",
            )
            .unwrap();
        assert_eq!(n, 1, "pStart once; pEdge is already there");
        assert_eq!(cell.edits().len(), 2);
        let after = &cell.build.targets[ps];
        assert!((after.world.unwrap().translation - goal).length() < 1e-4);
        assert_eq!(after.local.rotation, before.local.rotation);
        // One line changed: pStart's position; its orientation literal kept.
        let changed: Vec<(&str, &str)> = text_before
            .lines()
            .zip(cell.modules[1].text.lines())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(changed.len(), 1, "{changed:?}");
        assert!(changed[0].1.contains("pStart:=") && changed[0].1.contains(",[0,0,1,0],"));
        assert!(cell.edits()[1].contains("onto CAD hole centres"));
        cell.undo().unwrap();
        assert_eq!(cell.modules[1].text, text_before);
        assert!(matches!(
            cell.move_targets_to(&[(ps, DVec3::NAN)], "x"),
            Err(CellError::BadValue(_))
        ));
        assert!(matches!(
            cell.move_targets_to(&[(999, goal)], "x"),
            Err(CellError::Unknown(_))
        ));
    }

    #[test]
    fn auto_configure_proposes_the_arrivals_and_writes_them_in_one_step() {
        let (_root, mut cell) = sample("autoconf");
        let pe = cell.build.target_by_name("pEdge").unwrap();
        let first = cell
            .build
            .moves
            .iter()
            .position(|m| m.target == Some(pe))
            .unwrap();
        let routine = cell.build.moves[first].routine;
        let plan = cell.auto_configure(routine, &[0.0; 6]).unwrap();
        assert_eq!(plan.routine, routine);
        assert!(plan.followed >= 2, "{plan:#?}");
        assert!(plan.skipped.is_empty(), "{plan:#?}");

        // pEdge, reached by MoveL from pStart: the proposal is the
        // configuration the chooser says the robot arrives in.
        let found = cell.conf_options(pe, &[0.0; 6]).unwrap();
        let arrived = found.options[found.arrives.unwrap()].conf;
        let row = plan.rows.iter().find(|r| r.target == pe).unwrap();
        assert_eq!(row.arrives, arrived);
        assert_eq!(row.mv, first);
        assert_eq!(row.from, "pStart");
        // The preview robot stands as the row says: the axes it arrives
        // with are in that configuration; the written one's, when the
        // model can stand so, in the written configuration.
        for r in &plan.rows {
            assert_eq!(
                ik::conf_data(&cell.robot, &r.arrives_joints),
                Some(r.arrives)
            );
            if let Some(j) = r.programmed_joints {
                assert_eq!(ik::conf_data(&cell.robot, &j), conf_of(r.programmed));
            }
            assert_eq!(r.programmed_possible, r.programmed_joints.is_some());
        }
        assert_eq!(row.programmed, [0.0; 4]);
        let expected = if arrived.cfx != 0 {
            ConfChange::Arm
        } else if arrived.cf1 != 0 {
            ConfChange::Axis1
        } else {
            ConfChange::Wrist
        };
        assert_eq!(row.change, expected);
        // The model has no [0, 0, 0, 0] at pEdge (a MoveJ would use the
        // closest): such a row is listed but not pre-selected.
        let programmed_exists = found.options.iter().any(|o| o.programmed);
        assert_eq!(row.programmed_possible, programmed_exists);
        assert!(!row.suggested || programmed_exists);
        assert_eq!(row.blocked, None);
        // Every row differs from what is written.
        for r in &plan.rows {
            let written =
                [r.arrives.cf1, r.arrives.cf4, r.arrives.cf6, r.arrives.cfx].map(f64::from);
            assert_ne!(written, r.programmed, "{r:#?}");
        }

        // Writing every unblocked row: one undo step, the program builds,
        // and a new plan has nothing left for those targets.
        let write: Vec<(usize, ConfData)> = plan
            .rows
            .iter()
            .filter(|r| r.blocked.is_none())
            .map(|r| (r.target, r.arrives))
            .collect();
        assert!(!write.is_empty());
        let before: Vec<String> = cell.modules.iter().map(|m| m.text.clone()).collect();
        let depth = cell.undo_depth();
        assert_eq!(cell.set_target_confs(&write).unwrap(), write.len());
        assert_eq!(cell.undo_depth(), depth + 1);
        assert!(cell.build.is_clean());
        let changed: usize = before
            .iter()
            .zip(&cell.modules)
            .map(|(a, m)| {
                a.lines()
                    .zip(m.text.lines())
                    .filter(|(x, y)| x != y)
                    .count()
            })
            .sum();
        assert_eq!(changed, write.len());
        let again = cell.auto_configure(routine, &[0.0; 6]).unwrap();
        for (t, _) in &write {
            assert!(again.rows.iter().all(|r| r.target != *t), "{again:#?}");
        }
        // Writing them again changes nothing.
        assert_eq!(cell.set_target_confs(&write).unwrap(), 0);
        cell.undo().unwrap();
        let after: Vec<String> = cell.modules.iter().map(|m| m.text.clone()).collect();
        assert_eq!(before, after);
    }

    #[test]
    fn auto_configure_goes_on_from_a_move_abs_j() {
        let (_root, mut cell) = sample("autoconf-absj");
        let ps = cell.build.target_by_name("pStart").unwrap();
        // Axes that stand at pStart in another configuration than the
        // programmed [0, 0, 0, 0].
        let found = cell.conf_options(ps, &[0.0; 6]).unwrap();
        let o = *found.options.iter().find(|o| !o.programmed).unwrap();
        let deg: Vec<String> = o
            .joints
            .iter()
            .map(|j| format!("{:.9}", j.to_degrees()))
            .collect();
        // The approach becomes a MoveAbsJ to those axes.
        let seams = cell
            .modules
            .iter()
            .position(|m| m.path.ends_with("Seams.mod"))
            .unwrap();
        let text = &cell.modules[seams].text;
        let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let text = text
            .replacen(
                "    PROC Seam_1()",
                &format!(
                    "    CONST jointtarget jStart:=[[{}],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];{nl}    \
                     PROC Seam_1()",
                    deg.join(",")
                ),
                1,
            )
            .replacen(
                "MoveJ Offs(pStart,0,0,80),v1000,z20,tTorch\\WObj:=wTable;",
                "MoveAbsJ jStart,v1000,z20,tTorch;",
                1,
            );
        cell.set_module_text(seams, text).unwrap();
        assert!(cell.build.is_clean());
        let mv = cell
            .build
            .moves
            .iter()
            .position(|m| m.target == Some(ps))
            .unwrap();
        let abs = &cell.build.moves[mv - 1];
        assert_eq!(abs.kind, MotionKind::JointAbsolute);
        for (a, b) in abs.joints.unwrap().iter().zip(o.joints) {
            assert!((a - b).abs() < 1e-9, "{:?}", abs.joints);
        }

        // The MoveL into pStart is followed from the MoveAbsJ's axes (not
        // skipped for want of a start) and keeps their configuration.
        let routine = cell.build.moves[mv].routine;
        let plan = cell.auto_configure(routine, &[0.0; 6]).unwrap();
        assert!(plan.skipped.is_empty(), "{plan:#?}");
        assert_eq!(plan.followed, 5, "{plan:#?}");
        let row = plan.rows.iter().find(|r| r.target == ps).unwrap();
        assert_eq!(row.from, "jStart");
        assert_eq!(row.arrives, o.conf);
    }

    #[test]
    fn configurations_at_a_target_are_listed_and_one_is_written_back() {
        let (_root, mut cell) = sample("conf");
        let robot = RobotModel::irb4600_40_255();
        let pe = cell.build.target_by_name("pEdge").unwrap();
        let tool = cell.build.targets[pe].tool.unwrap();
        let tframe = cell.build.tools[tool].tframe;
        let world = cell.build.targets[pe].world.unwrap();
        let found = cell.conf_options(pe, &[0.0; 6]).unwrap();
        assert!(found.reachable);
        assert!(found.options.len() >= 2, "{found:#?}");
        for o in &found.options {
            // Every option puts the tool on the target, inside the limits,
            // and carries the configuration of its own joints.
            let tcp = fk::flange_pose(&robot, &o.joints).compose(tframe);
            assert!((tcp.translation - world.translation).length() < 1e-6);
            assert!(tcp.rotation.angle_between(world.rotation) < 1e-6);
            assert!(robot.within_limits(&o.joints));
            assert_eq!(Some(o.conf), ik::conf_data(&robot, &o.joints));
            assert_eq!(o.programmed, o.conf == ConfData::default());
        }
        // Reached by MoveL from pStart: the robot arrives in the option
        // nearest to pStart's posture, and a MoveJ would use the programmed
        // one.
        assert_eq!(found.approach, Some(MotionKind::Linear));
        assert_eq!(found.previous.as_deref(), Some("pStart"));
        let arrives = found.options[found.arrives.unwrap()];
        let nearest = found
            .options
            .iter()
            .map(|o| o.from_previous.unwrap().1)
            .fold(f64::INFINITY, f64::min);
        assert_eq!(arrives.from_previous.unwrap().1, nearest);
        let start = cell
            .joints_for_target(cell.build.target_by_name("pStart").unwrap(), &[0.0; 6])
            .unwrap()
            .unwrap()
            .0;
        let (used, _) = cell.joints_for_target(pe, &start).unwrap().unwrap();
        assert!(same_joints(
            &found.options[found.used.unwrap()].joints,
            &used
        ));
        // Axes 4 and 6 turn more than once around: their whole-turn
        // variants are listed apart from the four arm configurations.
        let principal = found.options.iter().filter(|o| !o.turned).count();
        assert_eq!(principal, 4, "{found:#?}");
        assert!(found.options.len() > principal);

        // The arc's end is reached by MoveC from pEdge; pHome by MoveJ
        // first thing in its routine (no previous point).
        let pa = cell.build.target_by_name("pArcEnd").unwrap();
        let arc = cell.conf_options(pa, &[0.0; 6]).unwrap();
        assert_eq!(arc.approach, Some(MotionKind::Circular));
        assert_eq!(arc.previous.as_deref(), Some("pEdge"));
        assert!(arc.arrives.is_some());
        let ph = cell.build.target_by_name("pHome").unwrap();
        let home = cell.conf_options(ph, &[0.0; 6]).unwrap();
        assert_eq!(home.approach, Some(MotionKind::Joint));
        assert_eq!((home.previous, home.arrives), (None, None));
        assert!(home.options.iter().all(|o| o.from_previous.is_none()));

        // Writing another configuration changes only the robconf literal.
        let other = found
            .options
            .iter()
            .find(|o| !o.programmed && !o.turned)
            .unwrap()
            .conf;
        let before = cell.modules[1].text.clone();
        cell.set_target_conf(pe, other).unwrap();
        let changed: Vec<(&str, &str)> = before
            .lines()
            .zip(cell.modules[1].text.lines())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(changed.len(), 1, "{changed:?}");
        let want = format!(
            "pEdge:=[[400,100,0],[0,0,1,0],[{},{},{},{}],[9E+09",
            other.cf1, other.cf4, other.cf6, other.cfx
        );
        assert!(changed[0].1.contains(&want), "{changed:?}");
        let log = cell.edits().last().unwrap();
        assert!(log.contains("configuration [0, 0, 0, 0] to ["), "{log}");
        let again = cell.conf_options(pe, &[0.0; 6]).unwrap();
        let now: Vec<ConfData> = again
            .options
            .iter()
            .filter(|o| o.programmed)
            .map(|o| o.conf)
            .collect();
        assert_eq!(now, [other]);
        // The same value again is no edit; undo restores the text.
        cell.set_target_conf(pe, other).unwrap();
        assert_eq!(cell.edits().len(), 1);
        cell.undo().unwrap();
        assert_eq!(cell.modules[1].text, before);
        assert!(matches!(
            cell.set_target_conf(999, other),
            Err(CellError::Unknown(_))
        ));
        assert!(matches!(
            cell.conf_options(999, &[0.0; 6]),
            Err(CellError::Unknown(_))
        ));
    }

    #[test]
    fn offsets_speeds_and_zones() {
        let (_root, mut cell) = sample("offset");
        let seam = cell.build.routine_by_name("Seam_1").unwrap();
        let targets: Vec<usize> = cell.build.moves[cell.build.routines[seam].moves.clone()]
            .iter()
            .flat_map(|m| [m.target, m.via])
            .flatten()
            .collect();
        let n = cell
            .offset_targets(&targets, DVec3::new(0.0, 0.0, -2.0), true)
            .unwrap();
        assert_eq!(n, 5, "each target once, however often it is used");
        assert_eq!(cell.edits().len(), 1);
        for name in ["pStart", "pEdge", "pArcMid", "pArcEnd", "pBack"] {
            let t = &cell.build.targets[cell.build.target_by_name(name).unwrap()];
            assert!((t.local.translation.z + 2.0).abs() < 1e-9, "{name}");
        }

        let mv = cell.build.routines[seam].moves.start + 2;
        cell.set_move_speed(mv, "v50").unwrap();
        cell.set_move_zone(mv, "fine").unwrap();
        let m = &cell.build.moves[mv];
        assert_eq!((m.speed.as_str(), m.zone.as_str()), ("v50", "fine"));
        assert!(cell.modules[1].text.contains("MoveL pEdge,v50,fine,tTorch"));
        assert!(matches!(
            cell.set_move_speed(mv, "v123"),
            Err(CellError::BadValue(_))
        ));
        assert!(matches!(
            cell.set_move_zone(mv, "v100"),
            Err(CellError::BadValue(_))
        ));
        assert_eq!(cell.edits().len(), 3);
    }

    #[test]
    fn computed_values_are_not_patched() {
        let (_root, mut cell) = sample("computed");
        // A target whose position is an expression.
        let seams = 1;
        let text = cell.modules[seams]
            .text
            .replace("pBack:=[[100,300,0]", "pBack:=[[100+0,300,0]");
        cell.set_module_text(seams, text).unwrap();
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        let i = cell.build.target_by_name("pBack").unwrap();
        assert!(!cell.build.targets[i].editable);
        let mut local = cell.build.targets[i].local;
        local.translation.x = 1.0;
        assert!(matches!(
            cell.set_target_local(i, local),
            Err(CellError::NotLiteral(_))
        ));
    }

    #[test]
    fn a_broken_text_edit_is_kept_with_located_errors() {
        let (_root, mut cell) = sample("broken");
        let text = cell.modules[1].text.replace("MoveL pEdge,", "MoveL pEdge ");
        cell.set_module_text(1, text).unwrap();
        assert!(!cell.build.is_clean());
        let first = cell
            .build
            .diagnostics
            .iter()
            .find(|d| d.severity == Severity::Error)
            .unwrap();
        assert_eq!(first.at.map(|a| (a.module, a.line)), Some((1, 11)));
        // Nothing that needs a clean build works now…
        assert!(matches!(
            cell.set_target_local(0, Pose::IDENTITY),
            Err(CellError::NotBuilt { .. })
        ));
        assert!(matches!(
            cell.job(&RunSettings::default()),
            Err(CellError::NotBuilt { .. })
        ));
        // … until the edit is undone.
        cell.undo().unwrap();
        assert!(cell.build.is_clean());
    }

    #[test]
    fn the_task_runs_on_the_virtual_controller() {
        let (_root, mut cell) = sample("run");
        let report = cell.simulate(&RunSettings::default()).unwrap();
        assert!(report.error.is_none(), "{:#?}", report.log);
        let insights = cell.insights.as_ref().unwrap();
        assert!(insights.clean);
        let s = &insights.stats;
        assert!(s.cycle_s > 1.0);
        // Eight moves: home, six in the seam, home again.
        assert_eq!(s.moves, 8);
        assert_eq!(s.simulated_inputs, 1);
        let torch = s.signals.iter().find(|x| x.name == "doTorch").unwrap();
        assert_eq!(torch.switched_on, 1);
        // The torch is on from the start of the cut to its end: the edge,
        // the half circle of radius 100 around (400, 200) and the way back
        // (300 + 100π + 300 mm), give or take the corner zones.
        let expected = 300.0 + std::f64::consts::PI * 100.0 + 300.0;
        assert!(
            (torch.on_path_mm - expected).abs() < 25.0,
            "{} vs {expected}",
            torch.on_path_mm
        );
        assert!(s.routines.iter().any(|(r, t)| r == "Seam_1" && *t > 0.0));
        // The program pointer: every mark is located in a module.
        assert!(insights.marks.iter().all(|m| m.at.is_some()));
        let mid = insights.mark_at(s.cycle_s / 2.0).unwrap();
        assert!(mid.routine.is_some());
        // Running a single procedure works too.
        let settings = RunSettings {
            entry: "GoHome".to_owned(),
            ..RunSettings::default()
        };
        assert!(cell.simulate(&settings).unwrap().error.is_none());
        let settings = RunSettings {
            entry: "NoSuch".to_owned(),
            ..RunSettings::default()
        };
        assert!(matches!(cell.job(&settings), Err(CellError::Unknown(_))));
    }

    #[test]
    fn preflight_classifies_every_target() {
        let (_root, cell) = sample("reach");
        let reach = cell.preflight().unwrap();
        assert_eq!(reach.len(), cell.build.targets.len());
        // Every sample target is used and in reach in some configuration.
        assert!(
            reach
                .iter()
                .all(|r| !matches!(r, Reach::Unreachable | Reach::Unknown)),
            "{reach:?}"
        );
        let summary = ReachSummary::of(&reach);
        assert_eq!(
            summary.exact + summary.other_wrist + summary.other_arm,
            reach.len()
        );
    }

    #[test]
    fn export_replaces_only_the_edited_module() {
        let (root, mut cell) = sample("export");
        let i = cell.build.target_by_name("pEdge").unwrap();
        let mut local = cell.build.targets[i].local;
        local.translation.y -= 3.0;
        cell.set_target_local(i, local).unwrap();
        cell.simulate(&RunSettings::default()).unwrap();
        let dest = root.join("Exported");
        let out = cell.export(&dest).unwrap();
        assert_eq!(out.changed, ["RAPID/TASK1/PROGMOD/Seams.mod"]);
        // The exported backup reads back with the edit, CRLF line ends kept.
        let again = ImportedCell::open(&dest).unwrap();
        let t = &again.build.targets[again.build.target_by_name("pEdge").unwrap()];
        assert!((t.local.translation.y - 97.0).abs() < 1e-9);
        let bytes = fs::read(dest.join("RAPID/TASK1/PROGMOD/Seams.mod")).unwrap();
        assert!(
            String::from_utf8(bytes)
                .unwrap()
                .contains("[[400,97,0],[0,0,1,0]")
        );
        for unchanged in [
            "RAPID/TASK1/PROGMOD/MainModule.mod",
            "BACKINFO/backinfo.txt",
            "SYSPAR/EIO.cfg",
        ] {
            assert_eq!(
                fs::read(dest.join(unchanged)).unwrap(),
                fs::read(root.join("SampleCell").join(unchanged)).unwrap(),
                "{unchanged}"
            );
        }
        // The report sits next to the backup and tells the truth.
        let report = fs::read_to_string(&out.report_path).unwrap();
        assert!(report.contains("RAPID/TASK1/PROGMOD/Seams.mod: 1 line(s) changed (line 3)"));
        assert!(report.contains("ran to the end without errors"));
        assert!(report.contains("A29"));
        // An existing destination is never overwritten.
        assert!(cell.export(&dest).is_err());
        // The changed modules alone.
        let mods = cell.export_modules(&root.join("Modules")).unwrap();
        assert_eq!(mods.len(), 1);
        assert!(mods[0].ends_with("Seams.mod"));
    }

    #[test]
    fn an_edit_after_the_last_run_is_reported_as_unsimulated() {
        let (_root, mut cell) = sample("stale");
        cell.simulate(&RunSettings::default()).unwrap();
        let i = cell.build.target_by_name("pStart").unwrap();
        let mut local = cell.build.targets[i].local;
        local.translation.x += 1.0;
        cell.set_target_local(i, local).unwrap();
        let report = cell.change_report(None);
        assert!(
            report.contains("NOT simulated after the last edit"),
            "{report}"
        );
    }

    #[test]
    fn numbers_are_written_as_rapid_literals() {
        assert_eq!(fmt_num(412.5, 5), "412.5");
        assert_eq!(fmt_num(-0.000_001, 5), "0");
        assert_eq!(fmt_num(100.0, 5), "100");
        assert_eq!(fmt_num(-12.345_678_9, 5), "-12.34568");
        assert_eq!(fmt_pos(DVec3::new(1.0, -2.5, 3.0), ","), "[1,-2.5,3]");
        assert_eq!(fmt_pos(DVec3::new(1.0, -2.5, 3.0), ", "), "[1, -2.5, 3]");
        assert_eq!(
            fmt_quat(DQuat::from_xyzw(0.0, 1.0, 0.0, 0.0), ","),
            "[0,0,1,0]"
        );
        assert_eq!(changed_line_range("a\nb\nc\n", "a\nB\nc\n"), (2, 2));
        assert_eq!(changed_lines("a\nb\nc", "a\nB\nC"), Some(vec![2, 3]));
        assert_eq!(changed_lines("a\nb", "a\nb\nc"), None);
        assert!(is_identifier("v100") && is_identifier("z_1"));
        assert!(!is_identifier("1v") && !is_identifier("v 1") && !is_identifier(""));
    }

    // -- The robot base from MOC.cfg --------------------------------------

    /// A synthetic MOC.cfg in the layout of ABB's `moc.cfg` example (type
    /// line, indented `-attr value` pairs, `\` continuations), one `ROBOT`
    /// instance with `attrs` after its name. Robot name, robot type and
    /// numbers are invented.
    fn moc_text(attrs: &str) -> String {
        let mut text = String::from(
            "MOC:CFG_1.0:6:0::\n#\nROBOT:\n\n      -name \"ROB_1\" -use_robot_type \"ROB1_X\"",
        );
        if !attrs.is_empty() {
            text.push_str("\\\n      ");
            text.push_str(attrs);
        }
        text.push('\n');
        text
    }

    /// 1.5 m, -0.25 m, 0.1 m and 90 degrees about Z (u1, u2 not written,
    /// read as 0: A-moc).
    const MOVED_BASE: &str = "-base_frame_pos_x 1.5 -base_frame_pos_y -0.25 \
         -base_frame_pos_z 0.1\\\n      -base_frame_orient_u0 0.7071068 -base_frame_orient_u3 0.7071068";

    fn moved_base() -> Pose {
        Pose {
            translation: DVec3::new(1500.0, -250.0, 100.0),
            rotation: DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2),
        }
    }

    /// The same position, turned 180 degrees about Z: only u3 written, u0
    /// at its default 0. Every number of this turn is exact in floating
    /// point, so a cell moved by it computes bit for bit what the plain one
    /// does in the robot's base frame.
    const HALF_TURN_BASE: &str = "-base_frame_pos_x 1.5 -base_frame_pos_y -0.25 \
         -base_frame_pos_z 0.1 -base_frame_orient_u3 1";

    fn half_turn_base() -> Pose {
        Pose {
            translation: DVec3::new(1500.0, -250.0, 100.0),
            rotation: DQuat::from_xyzw(0.0, 0.0, 1.0, 0.0),
        }
    }

    /// Rewrites (file, from, to) that move the sample's work object user
    /// frame and `pHome` (its one target programmed without a work object)
    /// by [`moved_base`], so everything stands where it stood relative to
    /// the robot.
    const TWIN_QUARTER: [(&str, &str, &str); 2] = [
        // (1300, -250, 500) turned 90 degrees about Z is (250, 1300, 500);
        // plus the base's (1500, -250, 100).
        (
            "RAPID/TASK1/PROGMOD/MainModule.mod",
            "[[1300,-250,500],[1,0,0,0]]",
            "[[1750,1050,600],[0.7071067811865476,0,0,0.7071067811865476]]",
        ),
        // (1100, 0, 1300) the same way; the orientation [0,0,1,0] turned by
        // the base is [0,-s,s,0].
        (
            "RAPID/TASK1/SYSMOD/Service.sys",
            "[[1100,0,1300],[0,0,1,0]",
            "[[1500,850,1400],[0,-0.7071067811865476,0.7071067811865476,0]",
        ),
    ];

    /// The same for [`half_turn_base`]: (x, y, z) becomes (1500 - x,
    /// -250 - y, z + 100); [1,0,0,0] becomes [0,0,0,1] and [0,0,1,0]
    /// becomes [0,-1,0,0].
    const TWIN_HALF: [(&str, &str, &str); 2] = [
        (
            "RAPID/TASK1/PROGMOD/MainModule.mod",
            "[[1300,-250,500],[1,0,0,0]]",
            "[[200,0,600],[0,0,0,1]]",
        ),
        (
            "RAPID/TASK1/SYSMOD/Service.sys",
            "[[1100,0,1300],[0,0,1,0]",
            "[[400,-250,1400],[0,-1,0,0]",
        ),
    ];

    /// The angle of the rotation from `a` to `b` (rad), through atan2 of
    /// the relative rotation: exact near zero on every platform.
    fn turn_between(a: DQuat, b: DQuat) -> f64 {
        let r = a.inverse() * b;
        2.0 * r.xyz().length().atan2(r.w.abs())
    }

    fn assert_pose_near(a: Pose, b: Pose, mm: f64, rad: f64) {
        let d = (a.translation - b.translation).length();
        let t = turn_between(a.rotation, b.rotation);
        assert!(d < mm && t < rad, "{a:?} vs {b:?}: {d} mm, {t} rad");
    }

    /// The sample backup with `moc` as its MOC.cfg (`None` keeps the
    /// sample's, which defines no robot) and the rewrites of `twin`
    /// ([`TWIN_QUARTER`], [`TWIN_HALF`] or none). With `park`, a routine
    /// `Park` with a `MoveAbsJ` is added.
    fn sample_on_base(
        tag: &str,
        moc: Option<&str>,
        twin: &[(&str, &str, &str)],
        park: bool,
    ) -> ImportedCell {
        let root = scratch(tag);
        let backup = root.join("SampleCell");
        write_sample_backup(&backup).unwrap();
        let rewrite = |file: &str, from: &str, to: &str| {
            let path = backup.join(file);
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains(from), "{file} must hold {from}");
            fs::write(&path, text.replacen(from, to, 1)).unwrap();
        };
        if let Some(moc) = moc {
            fs::write(backup.join(MOC_CFG), moc.replace('\n', "\r\n")).unwrap();
        }
        for (file, from, to) in twin {
            rewrite(file, from, to);
        }
        if park {
            rewrite(
                "RAPID/TASK1/SYSMOD/Service.sys",
                "    PROC GoHome()",
                "    CONST jointtarget jPark:=[[10,-20,30,40,50,60],\
                 [9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];\r\n    PROC GoHome()",
            );
            rewrite(
                "RAPID/TASK1/SYSMOD/Service.sys",
                "ENDMODULE",
                "    PROC Park()\r\n        MoveAbsJ jPark,v1000,fine,tTorch;\r\n    \
                 ENDPROC\r\nENDMODULE",
            );
        }
        let cell = ImportedCell::open(&backup).unwrap();
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        cell
    }

    fn base_notes(cell: &ImportedCell) -> Vec<&str> {
        cell.notes
            .iter()
            .map(String::as_str)
            .filter(|n| n.contains("MOC.cfg"))
            .collect()
    }

    #[test]
    fn moved_base_places_robot_and_targets_reach_same() {
        let moc = moc_text(MOVED_BASE);
        let mut plain = sample_on_base("base-plain", None, &[], false);
        let mut twin = sample_on_base("base-twin", Some(&moc), &TWIN_QUARTER, false);
        assert_eq!(plain.base, Pose::IDENTITY);
        assert_pose_near(twin.base, moved_base(), 1e-9, 1e-9);
        let notes = base_notes(&twin);
        assert_eq!(notes.len(), 1, "{:?}", twin.notes);
        assert!(notes[0].contains("placed from MOC.cfg"), "{notes:?}");
        assert!(
            notes[0].contains("X 1500.0 Y -250.0 Z 100.0 mm, turned 90.00 degrees"),
            "{notes:?}"
        );

        // The work object moved with the base: its targets did too, and the
        // robot reaches every one of them the same way.
        let pe = plain.build.target_by_name("pEdge").unwrap();
        assert_pose_near(
            twin.build.targets[pe].world.unwrap(),
            moved_base().compose(plain.build.targets[pe].world.unwrap()),
            1e-9,
            1e-9,
        );
        assert_eq!(plain.preflight().unwrap(), twin.preflight().unwrap());

        // The same run, to the same axes.
        let a = plain.simulate(&RunSettings::default()).unwrap();
        let b = twin.simulate(&RunSettings::default()).unwrap();
        assert!(a.error.is_none(), "{:?}", a.error);
        assert_eq!(a.log, b.log);
        for (x, y) in a.final_joints.iter().zip(b.final_joints) {
            assert!(
                (x - y).abs() < 1e-9,
                "{:?} vs {:?}",
                a.final_joints,
                b.final_joints
            );
        }

        // The world TCP trace is the plain one carried by the base. Turned
        // a quarter, the targets differ from the plain ones by rounding
        // (about 1e-13 mm), and the virtual controller amplifies that on
        // the MoveL after the first MoveJ of Seam_1 (about 4e-4 mm and 4 us
        // here): so this is checked on the half turn, whose arithmetic is
        // exact.
        let mut half = sample_on_base(
            "base-half",
            Some(&moc_text(HALF_TURN_BASE)),
            &TWIN_HALF,
            false,
        );
        assert_eq!(half.base, half_turn_base());
        assert_eq!(plain.preflight().unwrap(), half.preflight().unwrap());
        let h = half.simulate(&RunSettings::default()).unwrap();
        assert_eq!(a.log, h.log);
        for (x, y) in a.final_joints.iter().zip(h.final_joints) {
            assert!(
                (x - y).abs() < 1e-9,
                "{:?} vs {:?}",
                a.final_joints,
                h.final_joints
            );
        }
        let (pa, ph) = (
            plain.insights.as_ref().unwrap(),
            half.insights.as_ref().unwrap(),
        );
        assert_eq!(pa.tcp_world.len(), ph.tcp_world.len());
        assert!(pa.tcp_world.len() > 100);
        for ((ta, p), (th, q)) in pa.tcp_world.iter().zip(&ph.tcp_world) {
            assert!((ta - th).abs() < 1e-9, "{ta} vs {th}");
            let moved = half_turn_base().transform_point(*p);
            assert!((moved - *q).length() < 1e-6, "{moved:?} vs {q:?} at {ta} s");
        }

        // The base moved but not the work objects: the program no longer
        // stands where it did relative to the robot, and the note says why.
        let mut only = sample_on_base("base-only", Some(&moc), &[], false);
        assert!(base_notes(&only)[0].contains("placed from MOC.cfg"));
        let reach_differs = only.preflight().unwrap() != plain.preflight().unwrap();
        let c = only.simulate(&RunSettings::default());
        let log_differs = c.map_or(true, |c| c.log != a.log);
        assert!(reach_differs || log_differs);
    }

    #[test]
    fn base_turn_for_the_note() {
        assert_eq!(base_turn(DQuat::IDENTITY), None);
        // Below the note's 0.01-degree display step: no turn is shown.
        assert_eq!(
            base_turn(DQuat::from_rotation_x(0.004f64.to_radians())),
            None
        );
        let (deg, axis) = base_turn(half_turn_base().rotation).unwrap();
        assert!((deg - 180.0).abs() < 1e-9, "{deg}");
        assert!((axis - DVec3::Z).length() < 1e-12, "{axis:?}");
        // The same turn written with w < 0 shows the same axis and angle.
        let (deg, axis) = base_turn(-moved_base().rotation).unwrap();
        assert!((deg - 90.0).abs() < 1e-9, "{deg}");
        assert!((axis - DVec3::Z).length() < 1e-12, "{axis:?}");
    }

    #[test]
    fn absent_base_note_says_default() {
        // The sample's own MOC.cfg defines no robot.
        let cell = sample_on_base("base-none", None, &[], false);
        assert_eq!(cell.base, Pose::IDENTITY);
        assert_eq!(
            base_notes(&cell),
            [crate::i18n::tw(crate::i18n::WorkText::BaseNoRobot)]
        );

        // A robot with no base-frame attribute: every value is the default.
        let cell = sample_on_base("base-default", Some(&moc_text("")), &[], false);
        assert_eq!(cell.base, Pose::IDENTITY);
        let notes = base_notes(&cell);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].contains("sets no base frame for robot ROB_1"),
            "{notes:?}"
        );
        assert!(notes[0].contains("default"), "{notes:?}");

        // Values that cannot be used: the world origin, the attribute named.
        let bad = moc_text("-base_frame_orient_u0 1 -base_frame_orient_u3 1");
        let cell = sample_on_base("base-bad", Some(&bad), &[], false);
        assert_eq!(cell.base, Pose::IDENTITY);
        let notes = base_notes(&cell);
        assert!(notes[0].contains("cannot be used"), "{notes:?}");
        assert!(notes[0].contains("base_frame_orient_u0"), "{notes:?}");

        // Several robots: the first, named; a moving unit and an unread
        // setting are said.
        let several = format!(
            "{}\n      -name \"ROB_2\" -use_robot_type \"ROB2_X\"\n",
            moc_text(
                "-base_frame_pos_x 0.5 -base_frame_moved_by \"TRACK_1\" \
                 -base_frame_coordinated \"X\""
            )
        );
        let cell = sample_on_base("base-several", Some(&several), &[], false);
        assert_pose_near(
            cell.base,
            Pose::from_translation(DVec3::new(500.0, 0.0, 0.0)),
            1e-9,
            1e-12,
        );
        let notes = base_notes(&cell).join("\n");
        assert!(notes.contains("2 robots (ROB_1, ROB_2)"), "{notes}");
        assert!(notes.contains("moved by TRACK_1"), "{notes}");
        assert!(notes.contains("(base_frame_coordinated)"), "{notes}");
        // Only a position: the note does not speak of a turn.
        assert!(
            notes.contains("(robot ROB_1): X 500.0 Y 0.0 Z 0.0 mm, not turned"),
            "{notes}"
        );
        assert!(!notes.contains("degrees about"), "{notes}");

        // No MOC.cfg at all.
        let root = scratch("base-no-moc");
        let backup = root.join("SampleCell");
        write_sample_backup(&backup).unwrap();
        fs::remove_file(backup.join(MOC_CFG)).unwrap();
        let cell = ImportedCell::open(&backup).unwrap();
        assert_eq!(cell.base, Pose::IDENTITY);
        assert!(
            cell.notes
                .iter()
                .any(|n| n == crate::i18n::tw(crate::i18n::WorkText::BaseNoMoc)),
            "{:?}",
            cell.notes
        );
    }

    #[test]
    fn moveabsj_end_pose_drawn_in_world() {
        let moc = moc_text(MOVED_BASE);
        let plain = sample_on_base("absj-plain", None, &[], true);
        let moved = sample_on_base("absj-moved", Some(&moc), &[], true);
        let park = |cell: &ImportedCell| {
            cell.build
                .moves
                .iter()
                .find(|m| m.kind == MotionKind::JointAbsolute)
                .cloned()
                .unwrap()
        };
        let (a, b) = (park(&plain), park(&moved));
        let joints = a.joints.unwrap();
        assert_eq!(Some(joints), b.joints, "the axes do not depend on the base");
        // Plain: the flange by forward kinematics, then the torch.
        let tool = plain
            .build
            .tools
            .iter()
            .find(|t| t.name == "tTorch")
            .unwrap();
        let fk_tcp = fk::flange_pose(plain.robot(), &joints).compose(tool.tframe);
        assert_pose_near(a.to.unwrap(), fk_tcp, 1e-9, 1e-12);
        // Moved: the same pose carried by the base, in world coordinates.
        assert_pose_near(
            b.to.unwrap(),
            moved_base().compose(a.to.unwrap()),
            1e-9,
            1e-9,
        );
        let end = |m: &CellMove| *m.points.last().unwrap();
        assert!((end(&b) - b.to.unwrap().translation).length() < 1e-9);
        assert!((end(&b) - end(&a)).length() > 100.0);
    }

    #[test]
    fn auto_configure_unchanged_by_matching_base() {
        let moc = moc_text(MOVED_BASE);
        let mut plain = sample_on_base("autoconf-plain", None, &[], false);
        let mut twin = sample_on_base("autoconf-twin", Some(&moc), &TWIN_QUARTER, false);
        // As in `auto_configure_goes_on_from_a_move_abs_j`: the approach
        // becomes a MoveAbsJ to axes that stand at pStart in another
        // configuration, so the MoveL after it is followed from forward
        // kinematics of those axes.
        let ps = plain.build.target_by_name("pStart").unwrap();
        let found = plain.conf_options(ps, &[0.0; 6]).unwrap();
        let o = *found.options.iter().find(|o| !o.programmed).unwrap();
        let deg: Vec<String> = o
            .joints
            .iter()
            .map(|j| format!("{:.9}", j.to_degrees()))
            .collect();
        let mut plans = Vec::new();
        for cell in [&mut plain, &mut twin] {
            let seams = cell
                .modules
                .iter()
                .position(|m| m.path.ends_with("Seams.mod"))
                .unwrap();
            let text = &cell.modules[seams].text;
            let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
            let text = text
                .replacen(
                    "    PROC Seam_1()",
                    &format!(
                        "    CONST jointtarget jStart:=[[{}],[9E+09,9E+09,9E+09,9E+09,9E+09,9E+09]];{nl}    \
                         PROC Seam_1()",
                        deg.join(",")
                    ),
                    1,
                )
                .replacen(
                    "MoveJ Offs(pStart,0,0,80),v1000,z20,tTorch\\WObj:=wTable;",
                    "MoveAbsJ jStart,v1000,z20,tTorch;",
                    1,
                );
            cell.set_module_text(seams, text).unwrap();
            assert!(cell.build.is_clean());
            let routine = cell
                .build
                .routines
                .iter()
                .position(|r| r.name == "Seam_1")
                .unwrap();
            plans.push(cell.auto_configure(routine, &[0.0; 6]).unwrap());
        }
        let (a, b) = (&plans[0], &plans[1]);
        assert!(
            a.skipped.is_empty() && b.skipped.is_empty(),
            "{a:#?}\n{b:#?}"
        );
        assert_eq!(a.followed, 5);
        assert_eq!(
            (
                a.followed,
                a.to_targets,
                a.as_programmed,
                a.joint_moves,
                a.joint_mismatch
            ),
            (
                b.followed,
                b.to_targets,
                b.as_programmed,
                b.joint_moves,
                b.joint_mismatch
            )
        );
        assert_eq!(a.rows.len(), b.rows.len());
        assert!(a.rows.iter().any(|r| r.target == ps && r.from == "jStart"));
        for (x, y) in a.rows.iter().zip(&b.rows) {
            assert_eq!(
                (
                    x.target,
                    x.mv,
                    &x.from,
                    x.arrives,
                    x.change,
                    x.suggested,
                    x.blocked
                ),
                (
                    y.target,
                    y.mv,
                    &y.from,
                    y.arrives,
                    y.change,
                    y.suggested,
                    y.blocked
                )
            );
            for (p, q) in x.arrives_joints.iter().zip(y.arrives_joints) {
                assert!((p - q).abs() < 1e-9, "{x:?} vs {y:?}");
            }
        }
    }
}
