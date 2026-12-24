//! The imported-cell UI: open a controller backup, see its work objects,
//! targets and paths in 3D, edit them, run any procedure on the virtual
//! controller in the background with a live program pointer, and write the
//! backup again. Domain work lives in [`crate::imported`]; this module
//! only turns clicks into cell calls and the cell into draws.

use super::OpenStationApp;
use crate::holes::{HoleFit, HoleMatch, HoleSummary};
use crate::hook::AppAutomation;
use crate::i18n::{CellText as C, Text, WorkText as W, tc, tr, tw};
use crate::imported::{
    self, AutoBlock, AutoConf, AutoSkip, CellBuild, CellError, CellTool, ConfChange, ConfOptions,
    ExportOutcome, ImportedCell, InsertAt, IoIssue, Reach, ReachSummary, RunInsights, RunSettings,
    RunStart, SignalKind, SignalUse, SlowMove,
};
use crate::look::{Pen, Role};
use crate::program::{self, Simulation};
use crate::render::geometry::{self, LineVertex};
use crate::selection::SelKey;
use crate::state::AppState;
use eframe::egui;
use glam::{DQuat, DVec2, DVec3, EulerRot, Vec3};
use kine::ik::{ConfData, ConfMatch};
use program_ir::ir::{MotionKind, Storage};
use rapid_core::diag::Severity;
use station_model::scene::Pose;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use virtual_controller::exec::RunReport;

mod path;

pub(super) use path::PathOp;

/// Pick radius around a target, in pixels.
const PICK_TARGET_PX: f64 = 9.0;
/// Pick distance from a path segment, in pixels.
const PICK_PATH_PX: f64 = 5.0;
/// Playback rates offered (virtual seconds per wall second).
const RATES: [f64; 8] = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0];
/// Longest line text shown in the viewport overlay, in characters.
const OVERLAY_CHARS: usize = 150;
/// Slow moves listed in the Run tab (the most time lost first).
const SLOW_ROWS: usize = 5;
/// A signal that is on at the playback time (I/O tab).
const COLOR_SIGNAL_ON: egui::Color32 = egui::Color32::from_rgb(90, 220, 110);

// Line colors (sRGB, straight alpha): the look's (Preferences ▸ 3D lines),
// except the checks' own marks below.
/// The selection's colour in the look in use.
pub(super) fn color_selected() -> [u8; 4] {
    crate::look::color(Role::Selected)
}
const COLOR_APPROACH: [u8; 4] = [90, 120, 220, 255];
/// A target near (not on) a CAD hole centre: halo and the way to the centre.
const COLOR_HOLE_NEAR: [u8; 4] = [235, 70, 215, 255];
/// A target on a CAD hole centre.
const COLOR_HOLE_ON: [u8; 4] = [90, 225, 120, 255];
/// The configuration chooser flags axis 5 closer to 0 than this (degrees;
/// OpenStation's threshold, not an ABB value).
const CONF_WRIST_NEAR_DEG: f64 = 10.0;
/// … and an axis closer to one of its limits than this (degrees; ours).
const CONF_LIMIT_NEAR_DEG: f64 = 10.0;

/// Fill the `{}` slots of a template in order.
fn fill(template: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = String::with_capacity(template.len() + 32);
    let mut parts = template.split("{}");
    if let Some(first) = parts.next() {
        out.push_str(first);
    }
    let mut args = args.iter();
    for part in parts {
        match args.next() {
            Some(a) => {
                let _ = write!(out, "{a}");
            }
            None => out.push_str("{}"),
        }
        out.push_str(part);
    }
    out
}

fn kind_word(kind: MotionKind) -> &'static str {
    // RAPID instruction names: not translated.
    match kind {
        MotionKind::Joint => "MoveJ",
        MotionKind::Linear => "MoveL",
        MotionKind::Circular => "MoveC",
        MotionKind::JointAbsolute => "MoveAbsJ",
    }
}

fn storage_word(storage: Storage) -> &'static str {
    // RAPID keywords: not translated.
    match storage {
        Storage::Constant => "CONST",
        Storage::Persistent => "PERS",
        Storage::Variable => "VAR",
    }
}

fn kind_color(kind: MotionKind) -> [u8; 4] {
    crate::look::color(match kind {
        MotionKind::Linear => Role::Linear,
        MotionKind::Circular => Role::Circular,
        MotionKind::Joint | MotionKind::JointAbsolute => Role::Joint,
    })
}

fn dim(c: [u8; 4]) -> [u8; 4] {
    let d = |v: u8| (f32::from(v) * 0.3) as u8;
    [d(c[0]), d(c[1]), d(c[2]), c[3]]
}

fn reach_color(reach: Reach) -> [u8; 4] {
    match reach {
        Reach::Exact => [80, 220, 100, 255],
        Reach::OtherWrist => [240, 210, 60, 255],
        Reach::OtherArm => [255, 140, 40, 255],
        Reach::Unreachable => [255, 60, 60, 255],
        Reach::Unknown => [140, 140, 140, 255],
    }
}

fn reach_word(reach: Option<Reach>) -> &'static str {
    tc(match reach {
        Some(Reach::Exact) => C::ReachExact,
        Some(Reach::OtherWrist) => C::ReachOtherWrist,
        Some(Reach::OtherArm) => C::ReachOtherArm,
        Some(Reach::Unreachable) => C::ReachUnreachable,
        Some(Reach::Unknown) => C::ReachUnknown,
        None => C::ReachUnchecked,
    })
}

fn egui_color(c: [u8; 4]) -> egui::Color32 {
    egui::Color32::from_rgb(c[0], c[1], c[2])
}

fn v3(p: DVec3) -> Vec3 {
    p.as_vec3()
}

pub(super) fn push_cross(out: &mut Vec<LineVertex>, p: DVec3, half: f64, color: [u8; 4], pen: Pen) {
    for axis in [DVec3::X, DVec3::Y, DVec3::Z] {
        geometry::push_segment(out, v3(p - axis * half), v3(p + axis * half), color, pen);
    }
}

/// The routine's targets (destinations and circle points), each once.
fn routine_targets(build: &CellBuild, routine: usize) -> Vec<usize> {
    let mut out = Vec::new();
    if let Some(r) = build.routines.get(routine) {
        for m in build.moves.get(r.moves.clone()).unwrap_or_default() {
            for t in [m.target, m.via].into_iter().flatten() {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
    }
    out
}

/// A free path next to `origin` for a written backup: `<name>-edited`
/// (`.tar` kept), numbered when taken.
fn default_export_path(origin: &Path) -> PathBuf {
    let is_tar = origin
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("tar"));
    let stem = origin
        .file_stem()
        .map_or_else(|| "backup".to_owned(), |s| s.to_string_lossy().into_owned());
    let parent = origin.parent().map_or_else(PathBuf::new, Path::to_path_buf);
    let name = |n: u32| {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!("-{n}")
        };
        if is_tar {
            format!("{stem}-edited{suffix}.tar")
        } else {
            format!("{stem}-edited{suffix}")
        }
    };
    let mut n = 1;
    loop {
        let candidate = parent.join(name(n));
        if !candidate.exists() || n >= 999 {
            return candidate;
        }
        n += 1;
    }
}

/// One row of the Browser's target list: a work object's header (`None`:
/// the world, `wobj0`) with its count, or a target under it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TreeRow {
    Frame(Option<usize>, usize),
    Target(usize),
}

/// Which tab of the cell panel is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum CellTab {
    Run,
    /// The Properties tab: the selected target, move, routine or work
    /// object (or station object). A backup opens on it, as a station
    /// opens on Properties.
    #[default]
    Edit,
    Text,
    Io,
    Export,
    Robot,
    /// Shapes, and moving parts (as without a backup).
    Geometry,
    /// Paths from edges of parts, into a module of the backup.
    Edges,
    /// The path editor: a routine's moves.
    Path,
    /// The orientation optimizer for the selected routine.
    Optimize,
}

impl CellTab {
    /// From a `--tab` value (`ui::TAB_FLAGS`).
    pub(super) fn from_flag(flag: &str) -> Option<Self> {
        match flag {
            "run" => Some(Self::Run),
            "edit" | "properties" => Some(Self::Edit),
            "rapid" => Some(Self::Text),
            "io" => Some(Self::Io),
            "export" => Some(Self::Export),
            "robot" => Some(Self::Robot),
            "geometry" => Some(Self::Geometry),
            "edges" => Some(Self::Edges),
            "path" | "paths" => Some(Self::Path),
            "optimize" => Some(Self::Optimize),
            _ => None,
        }
    }
}

/// What is selected in the cell (indices into the current build).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Selection {
    target: Option<usize>,
    mv: Option<usize>,
    routine: Option<usize>,
    frame: Option<usize>,
}

/// What copy, cut and duplicate take in an opened backup: what was
/// picked last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CellSubject {
    /// Moves (indices into the build's moves).
    Moves(Vec<usize>),
    /// A routine.
    Routine(usize),
    /// A target.
    Target(usize),
}

/// Something picked in the tree, the 3D view or a diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Target(usize),
    Move(usize),
    Routine(usize),
    Frame(usize),
    Module(usize),
}

/// The pose editor's fields, loaded from one pose and kept while the user
/// types. `key` says what they were loaded from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PoseFields {
    pub(super) key: (usize, u64, bool),
    pos: [f64; 3],
    /// Degrees about Z, then Y, then X.
    rot: [f64; 3],
    loaded_pos: [f64; 3],
    loaded_rot: [f64; 3],
    loaded_q: DQuat,
}

impl PoseFields {
    pub(super) fn load(key: (usize, u64, bool), pose: Pose) -> Self {
        let (z, y, x) = pose.rotation.to_euler(EulerRot::ZYX);
        let rot = [z.to_degrees(), y.to_degrees(), x.to_degrees()];
        let pos = pose.translation.to_array();
        Self {
            key,
            pos,
            rot,
            loaded_pos: pos,
            loaded_rot: rot,
            loaded_q: pose.rotation,
        }
    }

    pub(super) fn changed(&self) -> bool {
        self.pos != self.loaded_pos || self.rot != self.loaded_rot
    }

    /// The edited pose. An untouched rotation keeps the loaded quaternion
    /// exactly, so the text patch leaves its numbers alone.
    pub(super) fn pose(&self) -> Pose {
        let rotation = if self.rot == self.loaded_rot {
            self.loaded_q
        } else {
            DQuat::from_euler(
                EulerRot::ZYX,
                self.rot[0].to_radians(),
                self.rot[1].to_radians(),
                self.rot[2].to_radians(),
            )
        };
        Pose {
            translation: DVec3::from_array(self.pos),
            rotation,
        }
    }

    /// Position and rotation fields; true when Apply was clicked.
    pub(super) fn show(&mut self, ui: &mut egui::Ui, salt: &str) -> PoseAction {
        let mut action = PoseAction::None;
        // Labels above the fields, axis letters beside them: three values
        // in a row fit the side panel's default width.
        ui.label(tc(C::Position));
        egui::Grid::new((salt, "pos"))
            .num_columns(6)
            .spacing([4.0, 4.0])
            .show(ui, |ui| {
                for (v, axis) in self.pos.iter_mut().zip(["X", "Y", "Z"]) {
                    ui.label(axis);
                    ui.add(crate::ui::kit::num(v).speed(0.5).max_decimals(3));
                }
                ui.end_row();
            });
        ui.label(tc(C::Rotation));
        egui::Grid::new((salt, "rot"))
            .num_columns(6)
            .spacing([4.0, 4.0])
            .show(ui, |ui| {
                for (v, axis) in self.rot.iter_mut().zip(["Z", "Y", "X"]) {
                    ui.label(axis);
                    ui.add(
                        crate::ui::kit::num(v)
                            .speed(0.2)
                            .max_decimals(4)
                            .suffix("°"),
                    );
                }
                ui.end_row();
            });
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.changed(), egui::Button::new(tc(C::Apply)))
                .clicked()
            {
                action = PoseAction::Apply;
            }
            if ui
                .add_enabled(self.changed(), egui::Button::new(tc(C::Reset)))
                .clicked()
            {
                action = PoseAction::Reset;
            }
        });
        action
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PoseAction {
    None,
    Apply,
    Reset,
}

/// A simulation running on its own thread.
/// A backup run computed on another thread.
pub(super) type JobHandle = JoinHandle<(RunReport, RunInsights)>;

#[derive(Debug)]
struct RunningJob {
    handle: JobHandle,
    started: Instant,
    /// The entry being run.
    entry: String,
    /// Set to stop the computation (it ends at its next instruction).
    stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// The virtual time it has reached (ms).
    progress: Option<std::sync::Arc<std::sync::atomic::AtomicU64>>,
}

impl RunningJob {
    /// Ask the computation to stop; its thread ends at its next
    /// instruction.
    fn stop(&self) {
        if let Some(s) = &self.stop {
            s.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

/// What the cached 3D lines were built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LinesKey {
    revision: u64,
    sel: Selection,
    reach: Option<u64>,
    show_all: bool,
    show_targets: bool,
    multi_hash: u64,
    /// The look's generation (colours changed in Preferences).
    look: u64,
}

/// One edit requested by the panel, applied after drawing it.
#[derive(Debug, Clone, PartialEq)]
enum EditAction {
    Undo,
    RevertAll,
    /// Open the Move window on the selection.
    OpenMove,
    RobotTo(usize),
    Speed(usize, String),
    Zone(usize, String),
    FrameUser(usize, Pose),
    ModuleText(usize, String),
    /// Snap near-centre targets onto their CAD hole centres: these, or
    /// all of them.
    SnapHoles(Option<Vec<usize>>),
    /// Put the robot in one of a target's configurations (a preview: the
    /// program does not change).
    ShowConf {
        target: usize,
        joints: [f64; 6],
        conf: ConfData,
    },
    /// Write a configuration into a target.
    UseConf(usize, ConfData),
    /// Write auto-configure's kept rows (one undo step).
    AutoConf(Vec<(usize, ConfData)>),
    /// From a right-click menu (`objmenu`).
    Menu(super::objmenu::MenuAct),
    /// A structural edit of a path (insert, remove, reorder, …).
    Path(PathOp),
    /// Commands of the engine (drag and drop).
    Calls(Vec<crate::api::Call>),
}

/// The reach and configuration check made when a run starts: every
/// routine the entry calls, walked the way the robot moves
/// ([`ImportedCell::auto_configure`]).
pub(super) struct RunCheck {
    /// The program revision it was made for.
    pub(super) revision: u64,
    /// The entry routine.
    pub(super) entry: String,
    /// (routine, its name, what the walk found).
    pub(super) routines: Vec<(usize, String, Result<imported::AutoConf, String>)>,
}

/// Auto-configure's last preview: for (routine, revision), and which rows
/// are ticked.
struct AutoUi {
    key: (usize, u64),
    plan: Result<AutoConf, String>,
    pick: Vec<bool>,
}

/// UI state of the imported cell (selection, editor fields, the running
/// simulation, cached geometry).
#[derive(Default)]
pub(super) struct CellUi {
    /// The path typed into the toolbar's backup box.
    pub(super) open_path: String,
    pub(super) tab: CellTab,
    sel: Selection,
    filter: String,
    /// The axes of the see-through preview robot this frame (rad): a
    /// configuration under the pointer, before it is shown or written.
    /// Cleared every frame; any panel may set it.
    pub(super) ghost: Option<[f64; 6]>,
    frame_fields: Option<PoseFields>,
    move_fields_for: Option<(usize, u64)>,
    /// How the path editor writes new moves, for (routine).
    style: Option<(usize, crate::cellpaths::MoveStyle)>,
    /// The target "Add a move" goes to.
    add_target: Option<usize>,
    /// The whole-path transform: move X, Y, Z (mm), turn about Z, Y, X (°).
    xf: [f64; 6],
    /// … in the path's work object (else world).
    xf_in_wobj: bool,
    /// The procedure "Add a call" inserts.
    call_name: String,
    speed_text: String,
    zone_text: String,
    entry: String,
    speed_pct: f64,
    /// Measure from where a first run ends ([`RunSettings::warm_start`]).
    pub(super) warm_start: bool,
    answer_inputs: bool,
    response_s: f64,
    running: Vec<RunningJob>,
    reach: Option<(u64, Vec<Reach>)>,
    show_all: bool,
    show_targets: bool,
    follow: bool,
    text_module: usize,
    text_buf: String,
    text_loaded: Option<(usize, u64)>,
    export_path: String,
    last_export: Option<(u64, ExportOutcome)>,
    lines_key: Option<LinesKey>,
    lines: Vec<LineVertex>,
    /// The configurations at the selected target, for (target, revision).
    confs: Option<((usize, u64), Result<ConfOptions, String>)>,
    /// Auto-configure's preview, when one was asked for.
    auto: Option<AutoUi>,
    /// Open auto-configure, computed and scrolled into view (Tools ▸
    /// Auto-configure routine), for this many more frames: the panel's
    /// scroll area learns its content height a frame late.
    auto_open: u8,
    /// List the whole-turn variants of axes 4 and 6 too.
    show_turned: bool,
    /// What was picked last (copy takes it), and more moves picked with
    /// Ctrl.
    picked: Option<Pick>,
    pub(super) more_moves: Vec<usize>,
    /// The reach and configuration check made with the last run.
    pub(super) run_check: Option<RunCheck>,
    /// Group the backup tree by module instead of by call hierarchy.
    tree_by_module: bool,
    /// Work-object groups currently collapsed in the virtualized target list.
    collapsed_frames: std::collections::HashSet<Option<usize>>,
}

impl CellUi {
    /// Fresh UI state for a newly opened cell.
    pub(super) fn for_cell(cell: &ImportedCell, open_path: String) -> Self {
        let runnable = |name: &str| {
            cell.build
                .routine_by_name(name)
                .and_then(|i| cell.build.routines.get(i))
                .is_some_and(|r| r.runnable)
        };
        let entry = if runnable("main") {
            "main".to_owned()
        } else {
            cell.build
                .routines
                .iter()
                .find(|r| r.runnable)
                .map_or_else(|| "main".to_owned(), |r| r.name.clone())
        };
        // The text tab opens on the module with the most moves.
        let mut moves_per_module = vec![0usize; cell.modules.len()];
        for m in &cell.build.moves {
            if let Some(slot) = m.at.and_then(|a| moves_per_module.get_mut(a.module)) {
                *slot += 1;
            }
        }
        let text_module = moves_per_module
            .iter()
            .enumerate()
            .max_by_key(|(_, n)| **n)
            .map_or(0, |(i, _)| i);
        Self {
            open_path,
            entry,
            speed_pct: 100.0,
            answer_inputs: cell.response_s.is_some(),
            response_s: cell.response_s.unwrap_or(imported::DEFAULT_RESPONSE_S),
            show_all: true,
            show_targets: true,
            follow: true,
            text_module,
            export_path: default_export_path(&cell.origin).display().to_string(),
            ..Self::default()
        }
    }

    /// Select nothing of the cell (the focus went to a station thing).
    pub(super) fn clear_selection(&mut self) {
        self.sel.target = None;
        self.sel.frame = None;
        self.sel.mv = None;
        self.picked = None;
        self.more_moves.clear();
    }

    /// Whether all routines' paths are drawn in 3D.
    pub(super) fn shows_all_paths(&self) -> bool {
        self.show_all
    }

    /// Toggle drawing all routines' paths vs active routine only.
    pub(super) fn toggle_all_paths(&mut self) {
        self.show_all = !self.show_all;
    }

    /// Whether backup targets are drawn in 3D.
    pub(super) fn shows_targets(&self) -> bool {
        self.show_targets
    }

    /// Toggle drawing backup targets in 3D.
    pub(super) fn toggle_targets(&mut self) {
        self.show_targets = !self.show_targets;
    }

    /// Select a backup target by index.
    pub(super) fn select_target_index(&mut self, build: &CellBuild, idx: usize) {
        if idx < build.targets.len() {
            self.apply_pick(build, Pick::Target(idx));
        }
    }

    /// What copy, cut and duplicate take: the moves (the selected one and
    /// those picked with Ctrl), the routine or the target picked last.
    pub(super) fn subject(&self, build: &CellBuild) -> Option<CellSubject> {
        match self.picked? {
            Pick::Move(_) => {
                let mut moves: Vec<usize> = self.sel.mv.into_iter().collect();
                for m in &self.more_moves {
                    if !moves.contains(m) {
                        moves.push(*m);
                    }
                }
                moves.retain(|m| *m < build.moves.len());
                moves.sort_unstable();
                (!moves.is_empty()).then_some(CellSubject::Moves(moves))
            }
            Pick::Routine(_) => self.sel.routine.map(CellSubject::Routine),
            Pick::Target(_) => self.sel.target.map(CellSubject::Target),
            Pick::Frame(_) | Pick::Module(_) => None,
        }
    }

    /// Add a move to the picked set (Ctrl+click), or take it out.
    pub(super) fn toggle_move(&mut self, build: &CellBuild, mv: usize) {
        if self.sel.mv.is_none() {
            self.apply_pick(build, Pick::Move(mv));
            return;
        }
        if self.sel.mv == Some(mv) {
            return;
        }
        if let Some(i) = self.more_moves.iter().position(|m| *m == mv) {
            self.more_moves.remove(i);
        } else {
            self.more_moves.push(mv);
        }
        self.picked = Some(Pick::Move(mv));
    }

    /// Whether a move is picked (the selected one or one picked with
    /// Ctrl).
    pub(super) fn move_picked(&self, mv: usize) -> bool {
        self.sel.mv == Some(mv) || self.more_moves.contains(&mv)
    }

    /// Where pasted lines go: after the selected move, else at the end of
    /// the selected routine.
    pub(super) fn paste_at(&self, build: &CellBuild) -> Option<InsertAt> {
        let last = self
            .more_moves
            .iter()
            .copied()
            .chain(self.sel.mv)
            .filter(|m| *m < build.moves.len())
            .max();
        match last {
            Some(mv) => Some(InsertAt::After(mv)),
            None => self.sel.routine.map(InsertAt::End),
        }
    }

    /// The module pasted routines and targets go to, and the routine a
    /// pasted routine follows: the selected routine's module, else the
    /// selected target's, else the one the text tab shows.
    pub(super) fn paste_module(&self, cell: &ImportedCell) -> (usize, Option<usize>) {
        if let Some(r) = self.sel.routine
            && let Some(m) = cell.routine_module(r)
        {
            return (m, Some(r));
        }
        let module = self
            .sel
            .target
            .and_then(|t| cell.build.targets.get(t))
            .and_then(|t| t.at)
            .map_or(self.text_module, |a| a.module);
        (module, None)
    }

    /// The selected target and work object, to notice a selection made by
    /// the cell's own panels.
    pub(super) fn pick_key(&self) -> (Option<usize>, Option<usize>) {
        (self.sel.target, self.sel.frame)
    }

    /// What the gizmo grabs in the cell: the selected target, else the
    /// selected work object, else a routine selected on its own (the
    /// whole path).
    pub(super) fn gizmo_subject(&self) -> Option<crate::transform::Subject> {
        use crate::transform::Subject;
        self.sel
            .target
            .map(Subject::CellTarget)
            .or(self.sel.frame.map(Subject::CellFrame))
            .or(self.sel.whole_path().map(Subject::CellRoutine))
    }

    /// Refresh after the program changed under the panels (undo, redo, a
    /// drag in 3D).
    /// The routine selected (or the routine of the selected move).
    pub(super) fn selected_routine(&self) -> Option<usize> {
        self.sel.routine
    }

    /// What is picked, as selection keys: the target, else the move,
    /// else the routine.
    pub(super) fn picked_key(&self) -> Option<SelKey> {
        self.sel
            .target
            .map(SelKey::CellTarget)
            .or(self.sel.mv.map(SelKey::CellMove))
            .or(self.sel.routine.map(SelKey::CellRoutine))
    }

    /// Select a routine (as a click on it in the tree does).
    pub(super) fn select_routine_index(&mut self, routine: usize) {
        self.picked = Some(Pick::Routine(routine));
        self.more_moves.clear();
        self.sel = Selection {
            routine: Some(routine),
            ..Selection::default()
        };
    }

    /// Show a module in the RAPID editor.
    pub(super) fn open_module(&mut self, module: usize) {
        self.text_module = module;
        self.text_loaded = None;
        self.tab = CellTab::Text;
    }

    pub(super) fn after_edit(&mut self, build: &CellBuild) {
        self.validate(build);
        self.text_loaded = None;
        self.move_fields_for = None;
    }

    /// A routine is selected (or a target or move of one), so it can be
    /// auto-configured.
    pub(super) fn has_routine(&self) -> bool {
        self.sel.routine.is_some()
    }

    /// Show auto-configure for the selected routine: the Edit tab, the
    /// section open and its preview computed. False with no routine
    /// selected.
    pub(super) fn request_auto_conf(&mut self) -> bool {
        if self.sel.routine.is_none() {
            return false;
        }
        self.tab = CellTab::Edit;
        self.auto_open = 8;
        true
    }

    /// Auto-configure is still being opened and scrolled into view (a
    /// smoke screenshot waits for it).
    pub(super) fn settling(&self) -> bool {
        self.auto_open > 0
    }

    /// What the next run starts with: the entry routine and the speed
    /// override (%).
    pub(super) fn set_run(&mut self, entry: &str, speed_pct: f64) {
        entry.clone_into(&mut self.entry);
        self.speed_pct = speed_pct.clamp(1.0, 100.0);
    }

    /// A simulation is running in the background.
    pub(super) fn is_running(&self) -> bool {
        !self.running.is_empty()
    }

    /// The runs being computed: (entry, seconds so far, robot seconds
    /// simulated so far).
    pub(super) fn job_list(&self) -> Vec<(String, f64, f64)> {
        self.running
            .iter()
            .map(|j| {
                #[allow(clippy::cast_precision_loss, reason = "milliseconds shown")]
                let sim = j.progress.as_ref().map_or(0.0, |p| {
                    p.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0
                });
                (j.entry.clone(), j.started.elapsed().as_secs_f64(), sim)
            })
            .collect()
    }

    /// The work object picked last in the tree, while it is the pick.
    pub(super) fn picked_frame(&self) -> Option<usize> {
        match self.picked {
            Some(Pick::Frame(f)) if self.sel.frame == Some(f) => Some(f),
            _ => None,
        }
    }

    /// Take every computation out (to abandon them).
    pub(super) fn take_jobs(&mut self) -> Vec<JobHandle> {
        std::mem::take(&mut self.running)
            .into_iter()
            .map(|j| {
                j.stop();
                j.handle
            })
            .collect()
    }

    /// Take one computation out (to abandon it).
    pub(super) fn take_job(&mut self, k: usize) -> Option<JobHandle> {
        (k < self.running.len()).then(|| {
            let j = self.running.remove(k);
            j.stop();
            j.handle
        })
    }

    /// Drop selections that no longer exist after a rebuild.
    fn validate(&mut self, build: &CellBuild) {
        let keep = |i: Option<usize>, n: usize| i.filter(|i| *i < n);
        self.sel.target = keep(self.sel.target, build.targets.len());
        self.sel.mv = keep(self.sel.mv, build.moves.len());
        self.sel.routine = keep(self.sel.routine, build.routines.len());
        self.sel.frame = keep(self.sel.frame, build.frames.len());
    }

    fn apply_pick(&mut self, build: &CellBuild, pick: Pick) {
        self.picked = Some(pick);
        self.more_moves.clear();
        match pick {
            Pick::Target(t) => {
                let current_uses = self
                    .sel
                    .mv
                    .and_then(|m| build.moves.get(m))
                    .is_some_and(|m| m.target == Some(t) || m.via == Some(t));
                if !current_uses {
                    self.sel.mv = build
                        .moves
                        .iter()
                        .position(|m| m.target == Some(t) || m.via == Some(t));
                }
                self.sel.routine = self
                    .sel
                    .mv
                    .and_then(|m| build.moves.get(m))
                    .map(|m| m.routine);
                self.sel.target = Some(t);
                self.sel.frame = None;
                self.tab = CellTab::Edit;
            }
            Pick::Move(m) => {
                let mv = build.moves.get(m);
                self.sel = Selection {
                    target: mv.and_then(|m| m.target),
                    mv: Some(m),
                    routine: mv.map(|m| m.routine),
                    frame: None,
                };
                self.tab = CellTab::Path;
            }
            Pick::Routine(r) => {
                self.sel = Selection {
                    routine: Some(r),
                    ..Selection::default()
                };
                self.tab = CellTab::Path;
            }
            Pick::Frame(f) => {
                self.sel = Selection {
                    frame: Some(f),
                    ..Selection::default()
                };
                self.tab = CellTab::Edit;
            }
            Pick::Module(m) => {
                self.text_module = m;
                self.text_loaded = None;
                self.tab = CellTab::Text;
            }
        }
    }

    /// The reach of a target, when the current check covers this revision.
    fn reach_of(&self, revision: u64, target: usize) -> Option<Reach> {
        self.reach
            .as_ref()
            .filter(|(r, _)| *r == revision)
            .and_then(|(_, reach)| reach.get(target).copied())
    }
}

// ---------------------------------------------------------------------------
// Opening and closing

impl OpenStationApp {
    /// Open a controller backup (folder or `.tar`) as the station; it goes
    /// on File ▸ Open recent. False when it failed at once (the status bar
    /// says why); a read started in the background is true and reports
    /// when it is done.
    pub(super) fn open_backup(&mut self, path: &Path) -> bool {
        // Read and built in the background (a large backup takes a
        // while); verification runs open it at once.
        if self.smoke == super::SmokeMode::Off {
            let p = path.to_path_buf();
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into(),
            );
            self.spawn_task(fill(tc(C::TaskOpening), &[&name]), false, move |progress| {
                progress.set_phase(tc(C::TaskOpeningPhase));
                let opened = ImportedCell::open(&p);
                Box::new(move |app: &mut OpenStationApp| {
                    if app.install_backup(&p, opened) {
                        app.remember(&p);
                    }
                })
            });
            return true;
        }
        let opened = self.load_backup(path);
        if opened {
            self.remember(path);
        }
        opened
    }

    /// Open a controller backup as the station; whether it opened.
    fn load_backup(&mut self, path: &Path) -> bool {
        let opened = ImportedCell::open(path);
        self.install_backup(path, opened)
    }

    /// A backup read (here or in the background) becomes the station.
    fn install_backup(
        &mut self,
        path: &Path,
        opened: Result<ImportedCell, imported::CellError>,
    ) -> bool {
        match opened.map(|cell| self.automation.state = AppState::from_backup(cell)) {
            Ok(()) => {
                self.reset_after_load();
                let Some(cell) = &self.automation.state.cell else {
                    return false;
                };
                // A run still going belongs to the old cell: dropping the
                // handle detaches it and its result is never used.
                self.cell_ui = CellUi::for_cell(cell, path.display().to_string());
                let build = if cell.build.is_clean() {
                    tc(C::BuildClean).to_owned()
                } else {
                    fill(tc(C::BuildErrors), &[&cell.build.errors()])
                };
                let name = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into(),
                );
                self.status = fill(
                    tc(C::StatusOpened),
                    &[
                        &name,
                        &cell.task_name,
                        &cell.modules.len(),
                        &cell.build.targets.len(),
                        &cell.build.moves.len(),
                        &build,
                    ],
                );
                self.check_reach();
                true
            }
            Err(e) => {
                self.status = fill(tc(C::StatusOpenFailed), &[&path.display(), &e]);
                false
            }
        }
    }

    /// Write the synthetic sample backup (once) and open it (not listed
    /// under Open recent: File ▸ Open sample cell is always there).
    pub(super) fn open_sample_cell(&mut self) {
        let dir = std::env::temp_dir().join("OpenStation").join("sample-cell");
        if !dir.exists()
            && let Err(e) = imported::write_sample_backup(&dir)
        {
            self.status = fill(tc(C::StatusSampleFailed), &[&dir.display(), &e]);
            return;
        }
        self.load_backup(&dir);
    }

    /// Leave the cell and return to the demo station.
    pub(super) fn close_cell(&mut self) {
        let mode = self.automation.state.station.global_mode;
        self.automation.state = AppState::demo();
        self.automation.state.station.global_mode = mode;
        self.reset_after_load();
        let open_path = std::mem::take(&mut self.cell_ui.open_path);
        self.cell_ui = CellUi {
            open_path,
            ..CellUi::default()
        };
        self.status = tr(Text::StatusReady).to_owned();
    }
}

// ---------------------------------------------------------------------------
// Left panel: the cell and its program tree

impl OpenStationApp {
    /// The cell summary and program tree (left panel).
    #[allow(clippy::too_many_lines)]
    pub(super) fn cell_tree_panel(&mut self, ui: &mut egui::Ui) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let cu = &mut self.cell_ui;
        let mut pick: Option<Pick> = None;
        let build = &cell.build;
        let revision = cell.revision();
        // Drag and drop, Ctrl+click, the clipboard from right-click menus.
        let mut drop: Option<(CellDrag, InsertAt)> = None;
        let mut clip_cmd: Option<super::shell::Command> = None;
        let accent = ui.visuals().hyperlink_color;
        let picked_moves: Vec<usize> = match cu.subject(build) {
            Some(CellSubject::Moves(m)) => m,
            _ => Vec::new(),
        };

        // Compact backup header card; full robot/view details fold cleanly inside.
        let origin = cell.origin.file_name().map_or_else(
            || cell.origin.display().to_string(),
            |n| n.to_string_lossy().into(),
        );
        let errors = build.errors();
        let warnings = build.diagnostics.len() - errors;
        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(8, 5))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let dot_col = if errors > 0 {
                        ui.visuals().error_fg_color
                    } else if cell.is_changed() {
                        ui.visuals().warn_fg_color
                    } else {
                        egui::Color32::from_rgb(90, 200, 130)
                    };
                    let (r, _) =
                        ui.allocate_exact_size(egui::vec2(8.0, 12.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 3.5, dot_col);
                    ui.add(egui::Label::new(egui::RichText::new(&origin).strong()).truncate());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let status = if errors > 0 {
                            format!("{errors} err")
                        } else if cell.is_changed() {
                            format!("{} edit", cell.edits().len())
                        } else {
                            "Clean".to_owned()
                        };
                        ui.label(egui::RichText::new(status).small().color(dot_col));
                    });
                });
                if !cell.robot_modeled {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        CellError::RobotMismatch(cell.robot_type.clone().unwrap_or_default())
                            .to_string(),
                    );
                }
                let sub = format!(
                    "{} · RW {} · {} err, {} warn",
                    cell.task_name,
                    cell.robotware.as_deref().unwrap_or("?"),
                    errors,
                    warnings
                );
                egui::CollapsingHeader::new(egui::RichText::new(sub).small().weak())
                    .id_salt("cell_details")
                    .show(ui, |ui| {
                        ui.label(fill(
                            tc(C::RobotLine),
                            &[&cell
                                .robot_type
                                .as_deref()
                                .unwrap_or_else(|| tc(C::RobotUnknown))],
                        ));
                        ui.checkbox(&mut cu.show_all, tc(C::ShowAllPaths));
                        ui.checkbox(&mut cu.show_targets, tc(C::ShowTargets));
                        ui.checkbox(&mut cu.follow, tc(C::FollowPointer));
                        ui.label(egui::RichText::new(tc(C::Legend)).small().weak());
                        for note in cell.notes.iter().chain(&build.notes) {
                            ui.label(egui::RichText::new(note).small());
                        }
                    });
            });
        ui.add_space(4.0);

        let mut act: Option<EditAction> = None;
        let mut create_target = false;
        // A Ctrl or Shift click (`treesel`), a plain one, and the rows drawn.
        let mut extend: Option<(SelKey, egui::Modifiers)> = None;
        let mut plain: Option<SelKey> = None;
        let mut rows: Vec<SelKey> = Vec::new();
        let mut routine_mark: Option<egui::Rect> = None;
        let mut call_mark: Option<egui::Rect> = None;
        let default_module = build
            .moves
            .first()
            .and_then(|m| m.at)
            .map_or(0, |a| a.module);
        {
            use crate::i18n::{WorkText as W, tw};
            ui.horizontal(|ui| {
                ui.menu_button(tw(W::AddMenu), |ui| {
                    if ui
                        .button(tw(W::NewPathMenu))
                        .on_hover_text(tw(W::NewPathBackupHint))
                        .clicked()
                    {
                        let module = cu
                            .sel
                            .routine
                            .and_then(|r| build.routines.get(r))
                            .and_then(|r| r.at)
                            .map_or(default_module, |a| a.module);
                        act = Some(EditAction::Path(PathOp::NewPath { module }));
                    }
                    if ui.button(tw(W::CreateTargetMenu)).clicked() {
                        create_target = true;
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if ui
                        .selectable_label(cu.tree_by_module, tw(W::TreeViewByModule))
                        .clicked()
                    {
                        cu.tree_by_module = true;
                    }
                    if ui
                        .selectable_label(!cu.tree_by_module, tw(W::TreeViewCallTree))
                        .clicked()
                    {
                        cu.tree_by_module = false;
                    }
                });
            });
        }
        let expand_cmd = super::tree::tree_toolbar(
            ui,
            &mut cu.filter,
            crate::i18n::tw(crate::i18n::WorkText::TreeSearchHint),
            crate::i18n::tw(crate::i18n::WorkText::TreeExpandAll),
            crate::i18n::tw(crate::i18n::WorkText::TreeCollapseAll),
        );
        match expand_cmd {
            super::tree::ExpandCmd::ExpandAll => cu.collapsed_frames.clear(),
            super::tree::ExpandCmd::CollapseAll => {
                cu.collapsed_frames.insert(None);
                for i in 0..build.frames.len() {
                    cu.collapsed_frames.insert(Some(i));
                }
            }
            super::tree::ExpandCmd::None => {}
        }
        let needle = cu.filter.trim().to_ascii_lowercase();

        // Recursive renderer for a backup routine node (shows moves AND nested
        // called routines in execution order; omits disclosure triangle when
        // empty).
        struct CellTreeCtx<'a> {
            cell: &'a ImportedCell,
            cu: &'a CellUi,
            multi_moves: &'a [usize],
            multi_routines: &'a [usize],
            picked_moves: &'a [usize],
            needle: &'a str,
            accent: egui::Color32,
            expand_cmd: super::tree::ExpandCmd,
            pick: &'a mut Option<Pick>,
            extend: &'a mut Option<(SelKey, egui::Modifiers)>,
            rows: &'a mut Vec<SelKey>,
            drop: &'a mut Option<(CellDrag, InsertAt)>,
            act: &'a mut Option<EditAction>,
            clip_cmd: &'a mut Option<super::shell::Command>,
            /// The last top-level routine row (scripted screenshots).
            mark: &'a mut Option<egui::Rect>,
            /// The first call row (a scripted click's place).
            mark_call: &'a mut Option<egui::Rect>,
        }

        fn routine_matches(cell: &ImportedCell, ri: usize, needle: &str, depth: usize) -> bool {
            if needle.is_empty() || depth > 10 {
                return true;
            }
            let Some(r) = cell.build.routines.get(ri) else {
                return false;
            };
            if r.name.to_ascii_lowercase().contains(needle) {
                return true;
            }
            for step in &r.order {
                match step {
                    imported::CellStep::Move(idx) => {
                        if cell
                            .move_target_text(*idx)
                            .to_ascii_lowercase()
                            .contains(needle)
                        {
                            return true;
                        }
                    }
                    imported::CellStep::Call(name) => {
                        if name.to_ascii_lowercase().contains(needle) {
                            return true;
                        }
                        if let Some(ci) = cell.build.routine_by_name(name)
                            && routine_matches(cell, ci, needle, depth + 1)
                        {
                            return true;
                        }
                    }
                }
            }
            false
        }

        #[allow(clippy::too_many_lines)]
        fn render_cell_routine(
            ui: &mut egui::Ui,
            ctx: &mut CellTreeCtx<'_>,
            ri: usize,
            call_pos: Option<usize>,
            visited: &mut Vec<usize>,
        ) {
            use crate::i18n::{WorkText as W, tw};
            let nested = call_pos.is_some();
            let build = &ctx.cell.build;
            let Some(r) = build.routines.get(ri) else {
                return;
            };
            if visited.contains(&ri) {
                ui.horizontal(|ui| {
                    ui.add_space(17.0);
                    ui.label(
                        egui::RichText::new(fill(tw(W::TreeCycleNote), &[&r.name]))
                            .small()
                            .color(ctx.accent),
                    );
                });
                return;
            }
            let id_salt = ("cell_rt", visited.clone(), call_pos, ri);
            let has_children = !r.order.is_empty() || !r.moves.is_empty() || !r.calls.is_empty();
            let selected = ctx.cu.sel.routine == Some(ri) || ctx.multi_routines.contains(&ri);
            if !ctx.rows.contains(&SelKey::CellRoutine(ri)) {
                ctx.rows.push(SelKey::CellRoutine(ri));
            }
            let len_str = crate::program_ops::format_length(
                crate::program_ops::cell_routine_length_mm(build, ri),
            );
            let mut badge = if r.moves.is_empty() && !r.calls.is_empty() {
                format!("+{}", r.calls.len())
            } else {
                format!("{}", r.moves.len())
            };
            if !len_str.is_empty() {
                badge.push_str(" · ");
                badge.push_str(&len_str);
            }
            if !r.moves.is_empty() && !r.calls.is_empty() {
                badge.push_str(&format!(" · +{}", r.calls.len()));
            }
            let label = if nested {
                let t = egui::RichText::new(&r.name).color(ctx.accent);
                if selected { t.strong() } else { t }
            } else if selected {
                egui::RichText::new(&r.name).strong()
            } else {
                egui::RichText::new(&r.name)
            };
            let default_open = (!nested && build.routines.len() <= 8)
                || r.name.eq_ignore_ascii_case("main")
                || !ctx.needle.is_empty();
            let icon = if nested {
                super::tree::NodeIcon::Call
            } else if r.name.eq_ignore_ascii_case("main") {
                super::tree::NodeIcon::Program
            } else {
                super::tree::NodeIcon::Path
            };
            let node = super::tree::tree_node_icon(
                ui,
                id_salt.clone(),
                icon,
                label,
                Some(&badge),
                has_children,
                default_open,
                selected,
                ctx.expand_cmd,
            );
            let head = &node.response;
            if !nested {
                *ctx.mark = Some(head.rect);
            } else if ctx.mark_call.is_none() {
                *ctx.mark_call = Some(head.rect);
            }
            // A slow second click on its name (or F2) renames it in place
            // (a call row too: the routine it calls).
            super::inline_rename::row(
                ui,
                head,
                super::inline_rename::RowKey::Sel(SelKey::CellRoutine(ri)),
                super::inline_rename::NODE_TEXT_X,
            );
            if head.clicked() {
                let m = ui.input(|i| i.modifiers);
                if super::treesel::extends(m) {
                    *ctx.extend = Some((SelKey::CellRoutine(ri), m));
                } else {
                    *ctx.pick = Some(Pick::Routine(ri));
                }
            }
            // The row itself drags (a drag-only widget on top would take
            // every click: no expanding, selecting or menus).
            let grab = head.interact(egui::Sense::click_and_drag());
            // Every selected routine when this one is one of them.
            let dragged = if ctx.multi_routines.len() > 1 && ctx.multi_routines.contains(&ri) {
                let mut v = ctx.multi_routines.to_vec();
                v.sort_unstable();
                v.dedup();
                v
            } else {
                vec![ri]
            };
            grab.dnd_set_drag_payload(CellDrag::Routines(dragged));
            if grab.dnd_hover_payload::<CellDrag>().is_some() {
                super::work::drop_marker(ui, head.rect, ctx.accent, true);
            }
            if let Some(d) = grab.dnd_release_payload::<CellDrag>() {
                *ctx.drop = Some(((*d).clone(), InsertAt::End(ri)));
            }
            head.context_menu(|ui| {
                // Everything a path can do, on the selected routines when
                // this one is one of them (`objmenu`).
                let scope: Vec<usize> = if !nested
                    && ctx.multi_routines.len() > 1
                    && ctx.multi_routines.contains(&ri)
                {
                    ctx.multi_routines.to_vec()
                } else {
                    vec![ri]
                };
                let names: Vec<String> = scope
                    .iter()
                    .filter_map(|&k| build.routines.get(k).map(|x| x.name.clone()))
                    .collect();
                let speeds = data_choices(ctx.cell, "speeddata", &program::SPEEDS);
                let zones = data_choices(ctx.cell, "zonedata", &program::ZONES);
                let spec = super::objmenu::PathMenu {
                    index: ri,
                    names,
                    keys: scope.iter().map(|&k| SelKey::CellRoutine(k)).collect(),
                    moves: r.moves.len(),
                    backup: true,
                    runnable: r.runnable,
                    in_main: None,
                    speeds: &speeds,
                    zones: &zones,
                };
                if let Some(m) = super::objmenu::path_menu(ui, &spec) {
                    if let super::objmenu::MenuAct::Window(cmd) = m {
                        *ctx.pick = Some(Pick::Routine(ri));
                        *ctx.clip_cmd = Some(cmd);
                    } else {
                        *ctx.act = Some(EditAction::Menu(m));
                    }
                }
            });

            if node.is_open {
                visited.push(ri);
                let first = r.moves.start;
                super::tree::tree_children(ui, id_salt, |ui| {
                    for (step_pos, step) in r.order.iter().enumerate() {
                        match step {
                            imported::CellStep::Call(callee_name) => {
                                if let Some(ci) = build.routine_by_name(callee_name) {
                                    if routine_matches(ctx.cell, ci, ctx.needle, 0) {
                                        ui.push_id(("cell_call", step_pos), |ui| {
                                            render_cell_routine(
                                                ui,
                                                ctx,
                                                ci,
                                                Some(step_pos),
                                                visited,
                                            );
                                        });
                                    }
                                } else if ctx.needle.is_empty()
                                    || callee_name.to_ascii_lowercase().contains(ctx.needle)
                                {
                                    super::tree::tree_leaf(
                                        ui,
                                        super::tree::NodeIcon::Instr,
                                        egui::RichText::new(callee_name).monospace().small().weak(),
                                        None,
                                        false,
                                    );
                                }
                            }
                            imported::CellStep::Move(idx_ref) => {
                                let idx = *idx_ref;
                                let Some(m) = build.moves.get(idx) else {
                                    continue;
                                };
                                let ttxt = ctx.cell.move_target_text(idx);
                                if !ctx.needle.is_empty()
                                    && !ttxt.to_ascii_lowercase().contains(ctx.needle)
                                    && !r.name.to_ascii_lowercase().contains(ctx.needle)
                                {
                                    continue;
                                }
                                let micon = match m.kind {
                                    MotionKind::Joint | MotionKind::JointAbsolute => {
                                        super::tree::NodeIcon::MoveJ
                                    }
                                    MotionKind::Linear => super::tree::NodeIcon::MoveL,
                                    MotionKind::Circular => super::tree::NodeIcon::MoveC,
                                };
                                let m_badge = format!("{} {}", m.speed, m.zone);
                                let is_picked =
                                    ctx.cu.move_picked(idx) || ctx.multi_moves.contains(&idx);
                                let row = super::tree::tree_leaf(
                                    ui,
                                    micon,
                                    egui::RichText::new(&ttxt).small(),
                                    Some(&m_badge),
                                    is_picked,
                                )
                                .on_hover_text(format!(
                                    "#{}  {} {}  {} {}",
                                    idx - first + 1,
                                    kind_word(m.kind),
                                    ttxt,
                                    m.speed,
                                    m.zone
                                ));
                                if !ctx.rows.contains(&SelKey::CellMove(idx)) {
                                    ctx.rows.push(SelKey::CellMove(idx));
                                }
                                // Its target's name, in place (a named target).
                                if m.target.is_some() {
                                    super::inline_rename::row(
                                        ui,
                                        &row,
                                        super::inline_rename::RowKey::Sel(SelKey::CellMove(idx)),
                                        super::inline_rename::LEAF_TEXT_X,
                                    );
                                }
                                if row.clicked() {
                                    let m = ui.input(|i| i.modifiers);
                                    if super::treesel::extends(m) {
                                        *ctx.extend = Some((SelKey::CellMove(idx), m));
                                    } else {
                                        *ctx.pick = Some(Pick::Move(idx));
                                    }
                                }
                                let grab = row.interact(egui::Sense::click_and_drag());
                                if grab.drag_started() {
                                    let moves = if ctx.picked_moves.contains(&idx) {
                                        ctx.picked_moves.to_vec()
                                    } else {
                                        vec![idx]
                                    };
                                    egui::DragAndDrop::set_payload(
                                        ui.ctx(),
                                        CellDrag::Moves(moves),
                                    );
                                }
                                if grab.dnd_hover_payload::<CellDrag>().is_some() {
                                    super::work::drop_marker(ui, row.rect, ctx.accent, false);
                                }
                                if let Some(d) = grab.dnd_release_payload::<CellDrag>() {
                                    *ctx.drop = Some(((*d).clone(), InsertAt::After(idx)));
                                }
                                let movable = ctx.cell.move_is_movable(idx);
                                row.context_menu(|ui| {
                                    // Speed, zone and type of this move, or of
                                    // every selected move when it is one of them.
                                    let scope: Vec<usize> = if ctx.multi_moves.len() > 1
                                        && ctx.multi_moves.contains(&idx)
                                    {
                                        ctx.multi_moves.to_vec()
                                    } else {
                                        vec![idx]
                                    };
                                    let refs: Vec<String> = scope
                                        .iter()
                                        .filter_map(|&mv| {
                                            let rt = build.moves.get(mv)?.routine;
                                            let rr = build.routines.get(rt)?;
                                            Some(format!(
                                                "{}:{}",
                                                rr.name,
                                                mv.checked_sub(rr.moves.start)? + 1
                                            ))
                                        })
                                        .collect();
                                    let speeds =
                                        data_choices(ctx.cell, "speeddata", &program::SPEEDS);
                                    let zones = data_choices(ctx.cell, "zonedata", &program::ZONES);
                                    let spec = super::objmenu::MoveMenu {
                                        refs,
                                        speed: &m.speed,
                                        zone: &m.zone,
                                        target: m.target.map(SelKey::CellTarget),
                                        speeds: &speeds,
                                        zones: &zones,
                                    };
                                    if let Some(choice) = super::objmenu::move_menu(ui, &spec) {
                                        match choice {
                                            super::objmenu::MenuAct::Window(cmd) => {
                                                if !ctx.picked_moves.contains(&idx) {
                                                    *ctx.pick = Some(Pick::Move(idx));
                                                }
                                                *ctx.clip_cmd = Some(cmd);
                                            }
                                            super::objmenu::MenuAct::RobotTo(
                                                SelKey::CellTarget(t),
                                            ) => {
                                                *ctx.act = Some(EditAction::RobotTo(t));
                                            }
                                            other => *ctx.act = Some(EditAction::Menu(other)),
                                        }
                                    }
                                    ui.separator();
                                    if ui
                                        .add_enabled(
                                            movable && idx > first,
                                            egui::Button::new(tw(W::RowUp)),
                                        )
                                        .clicked()
                                    {
                                        *ctx.act = Some(EditAction::Path(PathOp::Shift {
                                            mv: idx,
                                            earlier: true,
                                        }));
                                    }
                                    if ui
                                        .add_enabled(
                                            movable && idx + 1 < r.moves.end,
                                            egui::Button::new(tw(W::RowDown)),
                                        )
                                        .clicked()
                                    {
                                        *ctx.act = Some(EditAction::Path(PathOp::Shift {
                                            mv: idx,
                                            earlier: false,
                                        }));
                                    }
                                    ui.separator();
                                    if ui
                                        .add_enabled(movable, egui::Button::new(tw(W::RemoveMove)))
                                        .clicked()
                                    {
                                        *ctx.act =
                                            Some(EditAction::Path(PathOp::Delete(vec![idx])));
                                    }
                                });
                            }
                        }
                    }
                });
                visited.pop();
            }
        }

        // Paths / Procedures: either Call tree (nested under parent procedure)
        // or grouped By module.
        {
            use crate::i18n::{WorkText as W, tw};
            let tree_by_module = cu.tree_by_module;
            let paths_title = fill(tw(W::GroupPaths), &[&build.routines.len()]);
            let paths_open = super::tree::section_header(
                ui,
                "cell_tree",
                &paths_title,
                !build.routines.is_empty(),
                true,
                expand_cmd,
            );
            if paths_open {
                let mut tctx = CellTreeCtx {
                    cell,
                    cu,
                    multi_moves: &self.automation.state.selection.cell_moves,
                    multi_routines: &self.automation.state.selection.cell_routines,
                    picked_moves: &picked_moves,
                    needle: &needle,
                    accent,
                    expand_cmd,
                    pick: &mut pick,
                    extend: &mut extend,
                    rows: &mut rows,
                    drop: &mut drop,
                    act: &mut act,
                    clip_cmd: &mut clip_cmd,
                    mark: &mut routine_mark,
                    mark_call: &mut call_mark,
                };
                super::tree::tree_children(ui, "cell_tree_body", |ui| {
                    if tree_by_module {
                        for (mi, module) in cell.modules.iter().enumerate() {
                            let mod_routines: Vec<usize> = build
                                .routines
                                .iter()
                                .enumerate()
                                .filter(|(ri, _)| {
                                    cell.routine_module(*ri) == Some(mi)
                                        && routine_matches(cell, *ri, &needle, 0)
                                })
                                .map(|(ri, _)| ri)
                                .collect();
                            if !needle.is_empty() && mod_routines.is_empty() {
                                continue;
                            }
                            let mut title = module.file_name.clone();
                            if module.is_changed() {
                                title.push_str(" •");
                            }
                            let badge = format!("{}", mod_routines.len());
                            let mnode = super::tree::tree_node_icon(
                                ui,
                                ("cell_mod_group", mi),
                                super::tree::NodeIcon::Module,
                                egui::RichText::new(title).strong(),
                                Some(&badge),
                                !mod_routines.is_empty(),
                                true,
                                false,
                                expand_cmd,
                            );
                            if mnode.response.double_clicked() {
                                *tctx.pick = Some(Pick::Module(mi));
                            }
                            if mnode.is_open {
                                super::tree::tree_children(ui, ("cell_mod_body", mi), |ui| {
                                    let mut visited = Vec::new();
                                    for ri in mod_routines {
                                        render_cell_routine(ui, &mut tctx, ri, None, &mut visited);
                                    }
                                });
                            }
                        }
                    } else {
                        let roots = crate::program_ops::cell_call_roots(build);
                        let mut visited = Vec::new();
                        for ri in roots.roots {
                            if routine_matches(cell, ri, &needle, 0) {
                                render_cell_routine(ui, &mut tctx, ri, None, &mut visited);
                            }
                        }
                        let vis_other: Vec<usize> = roots
                            .others
                            .into_iter()
                            .filter(|&ri| routine_matches(cell, ri, &needle, 0))
                            .collect();
                        if !vis_other.is_empty() {
                            let otitle = fill(tw(W::TreeOtherRoutines), &[&vis_other.len()]);
                            let oopen = super::tree::section_header(
                                ui,
                                "cell_other_routines",
                                &otitle,
                                true,
                                false,
                                expand_cmd,
                            );
                            if oopen {
                                super::tree::tree_children(ui, "cell_other_body", |ui| {
                                    let mut v2 = Vec::new();
                                    for ri in vis_other {
                                        render_cell_routine(ui, &mut tctx, ri, None, &mut v2);
                                    }
                                });
                            }
                        }
                    }
                });
            }
        }
        // Modules: the files the paths are written in (double-click: its
        // RAPID).
        if !cu.tree_by_module {
            use crate::i18n::{WorkText as W, tw};
            let mod_title = fill(tw(W::GroupModules), &[&cell.modules.len()]);
            let mod_open = super::tree::section_header(
                ui,
                "cell_modules",
                &mod_title,
                !cell.modules.is_empty(),
                false,
                expand_cmd,
            );
            if mod_open {
                super::tree::tree_children(ui, "cell_modules_body", |ui| {
                    for (mi, module) in cell.modules.iter().enumerate() {
                        let mut title = module.file_name.clone();
                        if module.is_changed() {
                            title.push_str(" •");
                        }
                        let resp = super::tree::tree_leaf(
                            ui,
                            super::tree::NodeIcon::Module,
                            title,
                            None,
                            false,
                        )
                        .on_hover_text(tw(W::ModuleRowHint));
                        if resp.double_clicked() {
                            pick = Some(Pick::Module(mi));
                        }
                        resp.context_menu(|ui| {
                            if let Some(m) = super::objmenu::module_menu(ui, mi, &module.file_name)
                            {
                                act = Some(EditAction::Menu(m));
                            }
                        });
                    }
                });
            }
        }
        // Targets under their work objects: each work object is collapsible
        // and omits the triangle when empty, while staying virtualized for
        // large backups.
        let targets_title = fill(tc(C::Targets), &[&build.targets.len()]);
        let targets_open = super::tree::section_header(
            ui,
            "cell_targets",
            &targets_title,
            !build.targets.is_empty() || !build.frames.is_empty(),
            true,
            expand_cmd,
        );
        if targets_open {
            super::tree::tree_children(ui, "cell_targets_body", |ui| {
                let shown = |t: &imported::CellTarget| {
                    needle.is_empty() || t.name.to_ascii_lowercase().contains(&needle)
                };
                let frame_of = |t: &imported::CellTarget| match t.frame {
                    imported::FrameRef::Frame(i) => Some(i),
                    _ => None,
                };
                let mut list: Vec<TreeRow> = Vec::new();
                for group in std::iter::once(None).chain((0..build.frames.len()).map(Some)) {
                    let members: Vec<usize> = build
                        .targets
                        .iter()
                        .enumerate()
                        .filter(|(_, t)| frame_of(t) == group && shown(t))
                        .map(|(i, _)| i)
                        .collect();
                    if members.is_empty() && (group.is_none() || !needle.is_empty()) {
                        continue;
                    }
                    list.push(TreeRow::Frame(group, members.len()));
                    let collapsed = needle.is_empty() && cu.collapsed_frames.contains(&group);
                    if !collapsed {
                        rows.extend(members.iter().map(|t| SelKey::CellTarget(*t)));
                        list.extend(members.into_iter().map(TreeRow::Target));
                    }
                }
                let mut flip_frame: Option<Option<usize>> = None;
                let row = super::tree::ROW_H;
                egui::ScrollArea::vertical()
                    .id_salt("cell_target_rows")
                    .max_height(260.0)
                    .min_scrolled_height(140.0)
                    .show_rows(ui, row, list.len(), |ui, range| {
                        let accent = ui.visuals().selection.bg_fill;
                        let muted = ui.visuals().weak_text_color();
                        for entry in list.get(range).unwrap_or_default() {
                            let t = match *entry {
                                TreeRow::Frame(group, n) => {
                                    let name = group
                                        .and_then(|i| build.frames.get(i))
                                        .map_or("wobj0", |f| f.name.as_str());
                                    let on = group.is_some() && cu.sel.frame == group;
                                    let is_open =
                                        !needle.is_empty() || !cu.collapsed_frames.contains(&group);
                                    let vis_w = (ui.clip_rect().right() - ui.cursor().left() - 6.0)
                                        .max(80.0);
                                    let w = ui.available_width().min(vis_w).max(80.0);
                                    let (rect, resp) = ui.allocate_exact_size(
                                        egui::vec2(w, row),
                                        egui::Sense::click(),
                                    );
                                    let tri_rect = egui::Rect::from_min_size(
                                        rect.min,
                                        egui::vec2(super::tree::TWISTY_W, row),
                                    );
                                    if ui.is_rect_visible(rect) {
                                        let p = ui.painter();
                                        if on {
                                            p.rect_filled(rect, 4.0, accent.gamma_multiply(0.24));
                                        } else if resp.hovered() {
                                            p.rect_filled(
                                                rect,
                                                4.0,
                                                ui.visuals().widgets.hovered.weak_bg_fill,
                                            );
                                        }
                                        if n > 0 {
                                            let tc = if resp.hovered() || on {
                                                ui.visuals().strong_text_color()
                                            } else {
                                                muted
                                            };
                                            super::tree::paint_triangle(p, tri_rect, is_open, tc);
                                        }
                                        let icon_rect = egui::Rect::from_min_size(
                                            egui::pos2(
                                                rect.left() + super::tree::TWISTY_W + 2.0,
                                                rect.top() + (row - 14.0) * 0.5,
                                            ),
                                            egui::vec2(14.0, 14.0),
                                        );
                                        super::tree::paint_node_icon(
                                            p,
                                            icon_rect,
                                            super::tree::NodeIcon::WorkObject,
                                            accent,
                                            muted,
                                        );
                                        let bg = p.layout_no_wrap(
                                            format!("{n}"),
                                            egui::FontId::proportional(10.5),
                                            muted,
                                        );
                                        let bx = rect.right() - bg.size().x - 6.0;
                                        p.galley(
                                            egui::pos2(bx, rect.center().y - bg.size().y * 0.5),
                                            bg,
                                            muted,
                                        );
                                        let tg = p.layout_no_wrap(
                                            name.to_owned(),
                                            egui::FontId::proportional(12.5),
                                            ui.visuals().strong_text_color(),
                                        );
                                        p.galley(
                                            egui::pos2(
                                                icon_rect.right() + 4.0,
                                                rect.center().y - tg.size().y * 0.5,
                                            ),
                                            tg,
                                            ui.visuals().strong_text_color(),
                                        );
                                    }
                                    if resp.clicked() {
                                        let on_tri = n > 0
                                            && resp
                                                .interact_pointer_pos()
                                                .is_some_and(|p| p.x <= tri_rect.right() + 2.0);
                                        if on_tri {
                                            flip_frame = Some(group);
                                        } else if let Some(i) = group {
                                            pick = Some(Pick::Frame(i));
                                        } else if n > 0 {
                                            flip_frame = Some(group);
                                        }
                                    }
                                    if let Some(i) = group {
                                        super::inline_rename::row(
                                            ui,
                                            &resp,
                                            super::inline_rename::RowKey::CellFrame(i),
                                            super::inline_rename::NODE_TEXT_X,
                                        );
                                        resp.context_menu(|ui| {
                                            if let Some(m) =
                                                super::objmenu::wobj_menu(ui, None, None, name)
                                            {
                                                match m {
                                                    super::objmenu::MenuAct::Window(_) => {
                                                        pick = Some(Pick::Frame(i));
                                                        act = Some(EditAction::Menu(m));
                                                    }
                                                    other => act = Some(EditAction::Menu(other)),
                                                }
                                            }
                                        });
                                    }
                                    continue;
                                }
                                TreeRow::Target(t) => t,
                            };
                            let Some(target) = build.targets.get(t) else {
                                continue;
                            };
                            let color = cu
                                .reach_of(revision, t)
                                .map_or_else(|| crate::look::color(Role::Target), reach_color);
                            let sel_target = cu.sel.target == Some(t)
                                || self.automation.state.selection.cell_targets.contains(&t);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                ui.add_space(14.0);
                                let r = super::tree::tree_leaf(
                                    ui,
                                    super::tree::NodeIcon::Target(egui_color(color)),
                                    &target.name,
                                    None,
                                    sel_target,
                                );
                                super::inline_rename::row(
                                    ui,
                                    &r,
                                    super::inline_rename::RowKey::Sel(SelKey::CellTarget(t)),
                                    super::inline_rename::LEAF_TEXT_X,
                                );
                                if r.clicked() {
                                    let m = ui.input(|i| i.modifiers);
                                    if super::treesel::extends(m) {
                                        extend = Some((SelKey::CellTarget(t), m));
                                    } else {
                                        pick = Some(Pick::Target(t));
                                    }
                                }
                                let grab = r.interact(egui::Sense::click_and_drag());
                                // Every selected target when this one is one of them.
                                let sel_t = &self.automation.state.selection.cell_targets;
                                let dragged = if sel_t.len() > 1 && sel_t.contains(&t) {
                                    let mut v = sel_t.clone();
                                    v.sort_unstable();
                                    v.dedup();
                                    v
                                } else {
                                    vec![t]
                                };
                                grab.dnd_set_drag_payload(CellDrag::Targets(dragged));
                                r.context_menu(|ui| {
                                    // Everything a target can do, on the selected
                                    // targets when it is one of them.
                                    let sel_t = &self.automation.state.selection.cell_targets;
                                    let scope: Vec<usize> = if sel_t.len() > 1 && sel_t.contains(&t)
                                    {
                                        sel_t.clone()
                                    } else {
                                        vec![t]
                                    };
                                    let spec = super::objmenu::TargetMenu {
                                        names: scope
                                            .iter()
                                            .filter_map(|&k| {
                                                build.targets.get(k).map(|x| x.name.clone())
                                            })
                                            .collect(),
                                        keys: scope
                                            .iter()
                                            .map(|&k| SelKey::CellTarget(k))
                                            .collect(),
                                        key: SelKey::CellTarget(t),
                                        add_to: None,
                                        used: target.uses,
                                        backup: true,
                                    };
                                    match super::objmenu::target_menu(ui, &spec) {
                                        Some(super::objmenu::MenuAct::Window(cmd)) => {
                                            pick = Some(Pick::Target(t));
                                            clip_cmd = Some(cmd);
                                        }
                                        Some(super::objmenu::MenuAct::RobotTo(_)) => {
                                            act = Some(EditAction::RobotTo(t));
                                        }
                                        Some(other) => act = Some(EditAction::Menu(other)),
                                        None => {}
                                    }
                                });
                            });
                        }
                    });
                if let Some(g) = flip_frame
                    && !cu.collapsed_frames.remove(&g)
                {
                    cu.collapsed_frames.insert(g);
                }
            });
        }

        // Diagnostics, located; a click opens the module's text.
        if !build.diagnostics.is_empty() {
            egui::CollapsingHeader::new(fill(tc(C::Diagnostics), &[&build.diagnostics.len()]))
                .id_salt("cell_diags")
                .default_open(errors > 0)
                .show(ui, |ui| {
                    for d in &build.diagnostics {
                        let color = match d.severity {
                            Severity::Error => ui.visuals().error_fg_color,
                            Severity::Warning => ui.visuals().warn_fg_color,
                        };
                        let text = format!("{}:{}: {}", cell.describe_at(d.at), d.col, d.message);
                        let resp = ui.add(
                            egui::Label::new(egui::RichText::new(text).color(color))
                                .sense(egui::Sense::click()),
                        );
                        if resp.clicked()
                            && let Some(at) = d.at
                        {
                            pick = Some(Pick::Module(at.module));
                        }
                    }
                });
        }

        // A work object picked is the one thing selected.
        let frame_picked = matches!(pick, Some(Pick::Frame(_)));
        if let Some(p) = pick {
            cu.apply_pick(build, p);
            plain = match p {
                Pick::Target(t) => Some(SelKey::CellTarget(t)),
                Pick::Move(m) => Some(SelKey::CellMove(m)),
                Pick::Routine(r) => Some(SelKey::CellRoutine(r)),
                _ => None,
            };
            if self.follow_robot {
                match p {
                    Pick::Target(t) => act = Some(EditAction::RobotTo(t)),
                    Pick::Move(m) => {
                        if let Some(t) = build.moves.get(m).and_then(|x| x.target) {
                            act = Some(EditAction::RobotTo(t));
                        }
                    }
                    _ => {}
                }
            }
        }
        if let Some((d, at)) = drop {
            let ctrl = ui.input(|i| i.modifiers.command);
            let into = match at {
                InsertAt::End(r) => Some(r),
                InsertAt::Before(m) | InsertAt::After(m) => build.moves.get(m).map(|x| x.routine),
            };
            // As commands of the engine: every dragged thing, one edit.
            let routine_name = |r: usize| build.routines.get(r).map(|x| x.name.clone());
            let move_ref = |m: usize| {
                let mv = build.moves.get(m)?;
                let r = build.routines.get(mv.routine)?;
                Some(format!("{}:{}", r.name, m.checked_sub(r.moves.start)? + 1))
            };
            let place = |call: crate::api::Call| match at {
                InsertAt::Before(m) => move_ref(m).map(|r| call.with("before", r)),
                InsertAt::After(m) => move_ref(m).map(|r| call.with("after", r)),
                InsertAt::End(_) => Some(call),
            };
            let to = into.and_then(routine_name);
            let call = match (d, to) {
                (CellDrag::Routines(v), Some(to)) => {
                    // The routine dropped on is not called by itself.
                    let names: Vec<String> = v
                        .iter()
                        .filter(|r| Some(**r) != into)
                        .filter_map(|r| routine_name(*r))
                        .collect();
                    if names.is_empty() {
                        self.status =
                            crate::i18n::tw(crate::i18n::WorkText::CallsItself).to_owned();
                        None
                    } else {
                        place(
                            crate::api::Call::new("path.call")
                                .with("from", &to)
                                .with("to", names.join(",")),
                        )
                    }
                }
                (CellDrag::Moves(m), Some(to)) => {
                    let refs: Vec<String> = m.iter().filter_map(|x| move_ref(*x)).collect();
                    place(
                        crate::api::Call::new("moves.move")
                            .with("moves", refs.join(","))
                            .with("to", &to)
                            .with("copy", ctrl),
                    )
                }
                (CellDrag::Targets(v), Some(to)) => {
                    let names: Vec<String> = v
                        .iter()
                        .filter_map(|t| build.targets.get(*t).map(|x| x.name.clone()))
                        .collect();
                    place(
                        crate::api::Call::new("path.add")
                            .with("path", &to)
                            .with("target", names.join(",")),
                    )
                }
                _ => None,
            };
            if let Some(call) = call {
                act = Some(EditAction::Calls(vec![call]));
            }
        }
        self.tree_rows_drawn(rows);
        if let Some(r) = routine_mark {
            self.marks.insert(super::context::MARK_TREE_PATH1, r);
        }
        if let Some(r) = call_mark {
            self.marks.insert(super::context::MARK_TREE_PATH0, r);
        }
        if let Some(key) = plain {
            self.tree_plain(key);
            self.focus = super::Focus::Cell;
            self.automation.state.selected = None;
            self.last_cell_pick = self.cell_ui.pick_key();
        }
        if frame_picked {
            self.automation.state.selection.clear();
            self.focus = super::Focus::Cell;
        }
        if let Some((key, m)) = extend {
            self.tree_select(key, m);
        }
        if let Some(a) = act {
            self.apply_edit(a);
        }
        if let Some(cmd) = clip_cmd {
            self.focus = super::Focus::Cell;
            self.run_command(ui.ctx(), cmd);
        }
        if create_target {
            self.open_create_target();
        }
    }
}

// ---------------------------------------------------------------------------
// Right panel: run, edit, RAPID text, export

impl OpenStationApp {
    /// Backup Program section body (sub-tabs Paths | From edges | Optimize |
    /// RAPID | Backup) used inside the dockable Program panel.
    pub(super) fn cell_program_section(&mut self, ui: &mut egui::Ui) {
        use crate::i18n::{WorkText as W, tw};
        if !matches!(
            self.cell_ui.tab,
            CellTab::Path | CellTab::Edges | CellTab::Optimize | CellTab::Text | CellTab::Export
        ) {
            self.cell_ui.tab = CellTab::Path;
        }
        let subs = [
            (CellTab::Path, tw(W::TabPaths)),
            (CellTab::Edges, tw(W::TabFromEdges)),
            (CellTab::Optimize, tw(W::TabOptimize)),
            (CellTab::Text, tr(Text::ProgramTabRapid)),
            (CellTab::Export, tw(W::TabBackup)),
        ];
        super::kit::segmented(ui, &mut self.cell_ui.tab, &subs);
        ui.add_space(6.0);
        match self.cell_ui.tab {
            CellTab::Path => self.cell_path_tab(ui),
            CellTab::Edges => self.edge_path_panel(ui),
            CellTab::Optimize => self.optimizer_panel(ui),
            CellTab::Text => self.cell_text_tab(ui),
            CellTab::Export => self.cell_export_tab(ui),
            _ => self.cell_path_tab(ui),
        }
    }

    /// Backup Simulation section body (sub-tabs Run | I/O) used inside the
    /// dockable Simulation panel.
    pub(super) fn cell_simulation_section(&mut self, ui: &mut egui::Ui) {
        if !matches!(self.cell_ui.tab, CellTab::Run | CellTab::Io) {
            self.cell_ui.tab = CellTab::Run;
        }
        let subs = [(CellTab::Run, tc(C::TabRun)), (CellTab::Io, tc(C::TabIo))];
        super::kit::segmented(ui, &mut self.cell_ui.tab, &subs);
        ui.add_space(6.0);
        match self.cell_ui.tab {
            CellTab::Io => self.cell_io_tab(ui),
            _ => {
                self.cell_run_tab(ui);
                // Every run, computing or computed; the tool trace.
                ui.add_space(6.0);
                self.sim_manager_card(ui);
            }
        }
    }

    /// A procedure was added to the backup (a path from edges): select it,
    /// make it what Run starts, and show its moves.
    pub(super) fn after_backup_routine_added(&mut self, name: &str) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        self.cell_ui.after_edit(&cell.build);
        if let Some(i) = cell.build.routine_by_name(name) {
            self.cell_ui.sel = Selection {
                routine: Some(i),
                ..Selection::default()
            };
            self.cell_ui.entry = name.to_owned();
        }
        self.cell_ui.tab = CellTab::Edit;
        self.focus = super::Focus::Cell;
        self.browser_tab = super::BrowserTab::Program;
    }

    /// The I/O tab: EIO.cfg's signals against the program's signal
    /// instructions, and each signal's value at the playback time.
    fn cell_io_tab(&mut self, ui: &mut egui::Ui) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let uses = &cell.build.signal_uses;
        let issues = cell.io_issues();
        let mut show: Option<usize> = None;

        match &cell.io {
            None => {
                ui.colored_label(ui.visuals().warn_fg_color, tc(C::IoNoEio));
            }
            Some(io) => {
                ui.label(fill(
                    tc(C::IoSummary),
                    &[&io.signals.len(), &uses.len(), &issues.len()],
                ));
            }
        }

        // Problems first: each opens its line's module in the RAPID tab.
        if !issues.is_empty() {
            ui.separator();
            for (i, issue) in &issues {
                let Some(u) = uses.get(*i) else {
                    continue;
                };
                let place = cell.describe_at(u.at);
                let text = match issue {
                    IoIssue::NotConfigured => {
                        fill(tc(C::IoNotConfigured), &[&place, &u.instruction, &u.signal])
                    }
                    IoIssue::WrongKind {
                        expected,
                        configured,
                    } => fill(
                        tc(C::IoWrongKind),
                        &[
                            &place,
                            &u.instruction,
                            &u.signal,
                            &expected.label(),
                            &configured.label(),
                        ],
                    ),
                };
                ui.horizontal(|ui| {
                    if let Some(at) = u.at
                        && ui.small_button(tc(C::IoShow)).clicked()
                    {
                        show = Some(at.module);
                    }
                    ui.colored_label(ui.visuals().warn_fg_color, text);
                });
            }
        }

        // One row per signal: configured ones in EIO.cfg order, then the
        // program's signals EIO.cfg does not have.
        struct Row<'a> {
            name: &'a str,
            kind: Option<&'a SignalKind>,
            device: Option<&'a str>,
            uses: Vec<&'a SignalUse>,
        }
        let mut rows: Vec<Row<'_>> = cell
            .io
            .iter()
            .flat_map(|io| &io.signals)
            .map(|s| Row {
                name: &s.name,
                kind: Some(&s.kind),
                device: s.device.as_deref(),
                uses: Vec::new(),
            })
            .collect();
        for u in uses {
            match rows
                .iter_mut()
                .find(|r| r.name.eq_ignore_ascii_case(&u.signal))
            {
                Some(r) => r.uses.push(u),
                None => rows.push(Row {
                    name: &u.signal,
                    kind: None,
                    device: None,
                    uses: vec![u],
                }),
            }
        }
        let trace = self
            .automation
            .last_sim
            .as_ref()
            .map(|s| s.report.io_trace.as_slice())
            .unwrap_or_default();
        let play_t = self.play_t;
        ui.separator();
        ui.label(egui::RichText::new(tc(C::IoNowHint)).small().weak());
        egui::ScrollArea::vertical()
            .id_salt("cell_io_scroll")
            .show(ui, |ui| {
                egui::Grid::new("cell_io_grid")
                    .striped(true)
                    .num_columns(5)
                    .show(ui, |ui| {
                        ui.strong(tc(C::IoSignal));
                        ui.strong(tc(C::IoType));
                        ui.strong(tc(C::IoDevice));
                        ui.strong(tc(C::IoUsed));
                        ui.strong(tc(C::IoNow));
                        ui.end_row();
                        for r in &rows {
                            ui.monospace(r.name);
                            match r.kind {
                                Some(k) => ui.label(k.label()),
                                None => {
                                    ui.colored_label(ui.visuals().warn_fg_color, tc(C::IoNotInCfg))
                                }
                            };
                            ui.label(r.device.unwrap_or("–"));
                            if r.uses.is_empty() {
                                ui.label(egui::RichText::new(tc(C::IoUnused)).weak());
                            } else {
                                let mut words: Vec<&str> =
                                    r.uses.iter().map(|u| u.instruction.as_str()).collect();
                                words.dedup();
                                ui.label(format!("{} × {}", r.uses.len(), words.join(", ")))
                                    .on_hover_text(
                                        r.uses
                                            .iter()
                                            .map(|u| {
                                                format!(
                                                    "{}: {} {}",
                                                    cell.describe_at(u.at),
                                                    u.instruction,
                                                    u.signal
                                                )
                                            })
                                            .collect::<Vec<_>>()
                                            .join("\n"),
                                    );
                            }
                            // The value at the playback time: the last event
                            // at or before it.
                            let now = trace
                                .iter()
                                .rev()
                                .find(|e| e.t <= play_t && e.name.eq_ignore_ascii_case(r.name));
                            match now {
                                Some(e) => {
                                    let v = if e.value.fract() == 0.0 {
                                        format!("{:.0}", e.value)
                                    } else {
                                        format!("{:.2}", e.value)
                                    };
                                    let on = e.value != 0.0;
                                    let text = egui::RichText::new(if e.simulated {
                                        fill(tc(C::IoSimulated), &[&v])
                                    } else {
                                        v
                                    })
                                    .monospace();
                                    if on {
                                        ui.colored_label(COLOR_SIGNAL_ON, text);
                                    } else {
                                        ui.label(text);
                                    }
                                }
                                None => {
                                    ui.label("–");
                                }
                            }
                            ui.end_row();
                        }
                    });
            });

        if let Some(module) = show {
            let cu = &mut self.cell_ui;
            cu.text_module = module;
            cu.text_loaded = None;
            cu.tab = CellTab::Text;
        }
    }

    #[allow(clippy::too_many_lines)]
    fn cell_run_tab(&mut self, ui: &mut egui::Ui) {
        let AppAutomation {
            state, last_sim, ..
        } = &mut self.automation;
        let Some(cell) = state.cell.as_mut() else {
            return;
        };
        let cu = &mut self.cell_ui;
        let mut start = false;
        let mut preflight = false;
        let mut scrubbed = false;
        let mut jump: Option<f64> = None;
        let mut warm_again = false;

        let runnable: Vec<String> = cell
            .build
            .routines
            .iter()
            .filter(|r| r.runnable)
            .map(|r| r.name.clone())
            .collect();
        ui.horizontal(|ui| {
            ui.label(tc(C::Entry));
            egui::ComboBox::from_id_salt("cell_entry")
                .selected_text(cu.entry.clone())
                .show_ui(ui, |ui| {
                    for name in &runnable {
                        ui.selectable_value(&mut cu.entry, name.clone(), name);
                    }
                });
        });
        ui.horizontal(|ui| {
            ui.label(tc(C::SpeedOverride));
            ui.add(crate::ui::kit::slider(&mut cu.speed_pct, 1.0..=100.0).suffix(" %"));
        });
        ui.horizontal(|ui| {
            ui.label(tc(C::StartFrom));
            let word = |warm: bool| tc(if warm { C::StartWarm } else { C::StartPose });
            egui::ComboBox::from_id_salt("cell_start")
                .selected_text(word(cu.warm_start))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut cu.warm_start, false, word(false));
                    ui.selectable_value(&mut cu.warm_start, true, word(true));
                })
                .response
                .on_hover_text(tc(C::StartHint));
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut cu.answer_inputs, tc(C::SimInputs))
                .on_hover_text(tc(C::SimInputsHint));
            ui.add_enabled(
                cu.answer_inputs,
                crate::ui::kit::num(&mut cu.response_s)
                    .range(0.0..=60.0)
                    .speed(0.05)
                    .max_decimals(2)
                    .suffix(" s"),
            );
        });
        cell.response_s = cu.answer_inputs.then_some(cu.response_s);
        ui.horizontal(|ui| {
            // More runs may be computed at once (the Simulations card
            // lists them, stops them).
            for run in &cu.running {
                ui.spinner();
                ui.label(fill(
                    tc(C::Running),
                    &[&format!("{:.1}", run.started.elapsed().as_secs_f64())],
                ));
            }
            if cu.running.len() < super::simman::MAX_JOBS && ui.button(tc(C::Simulate)).clicked() {
                start = true;
            }
            if ui.button(tc(C::Preflight)).clicked() {
                preflight = true;
            }
        });
        let mut run_pick: Option<Pick> = None;
        let mut run_write: Option<Vec<(usize, ConfData)>> = None;
        if let Some(check) = &cu.run_check {
            run_check_card(ui, cell, check, &mut run_pick, &mut run_write);
        }
        if let Some((rev, reach)) = &cu.reach
            && *rev == cell.revision()
        {
            let s = ReachSummary::of(reach);
            ui.label(fill(
                tc(C::PreflightLine),
                &[
                    &s.exact,
                    &s.other_wrist,
                    &s.other_arm,
                    &s.unreachable,
                    &s.unknown,
                ],
            ));
        }

        if let Some(ins) = &cell.insights {
            ui.separator();
            if ins.revision != cell.revision() {
                ui.colored_label(ui.visuals().warn_fg_color, tc(C::Stale));
            }
            let st = &ins.stats;
            ui.monospace(fill(tc(C::Cycle), &[&format!("{:.2}", st.cycle_s)]));
            ui.monospace(fill(
                tc(C::PathLine),
                &[&format!("{:.2}", st.path_mm / 1000.0), &st.moves],
            ));
            ui.monospace(fill(
                tc(C::WaitLine),
                &[&format!("{:.1}", st.wait_s), &st.simulated_inputs],
            ));
            match ins.start {
                RunStart::Given => {}
                RunStart::AfterFirstRun => {
                    ui.label(egui::RichText::new(tc(C::WarmStarted)).small());
                }
                RunStart::FirstRunFailed => {
                    ui.colored_label(ui.visuals().warn_fg_color, tc(C::WarmFailed));
                }
            }
            if let Some(sim) = last_sim.as_ref()
                && let Some(err) = &sim.report.error
            {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    fill(
                        tc(C::RunFailedAt),
                        &[&cell.describe_at(ins.error_at), &err.message],
                    ),
                );
            }

            // Playback with the program pointer.
            let dur = st.cycle_s.max(0.0);
            ui.horizontal(|ui| {
                let label = if self.playing {
                    tr(Text::ProgramPause)
                } else {
                    tr(Text::ProgramPlay)
                };
                if ui.button(label).clicked() {
                    if !self.playing && self.play_t >= dur {
                        self.play_t = 0.0;
                    }
                    self.playing = !self.playing;
                }
                let resp = ui.add(
                    crate::ui::kit::slider(&mut self.play_t, 0.0..=dur.max(1e-9)).show_value(false),
                );
                scrubbed = resp.changed();
            });
            ui.horizontal(|ui| {
                ui.label(tc(C::PlaybackRate));
                egui::ComboBox::from_id_salt("cell_rate")
                    .selected_text(format!("{}", self.play_rate))
                    .width(60.0)
                    .show_ui(ui, |ui| {
                        for r in RATES {
                            ui.selectable_value(&mut self.play_rate, r, format!("{r}"));
                        }
                    });
                ui.monospace(fill(
                    tc(C::OverlayRun),
                    &[&format!("{:.1}", self.play_t), &format!("{dur:.1}")],
                ));
            });
            if let Some(mark) = ins.mark_at(self.play_t)
                && let Some(at) = mark.at
            {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(fill(
                            tc(C::PointerLine),
                            &[&cell.describe_at(Some(at)), &cell.line_text(at)],
                        ))
                        .monospace(),
                    )
                    .truncate(),
                );
            }

            // Closest approaches: where to look first, one click away.
            egui::CollapsingHeader::new(tc(C::Insights))
                .id_salt("cell_insights")
                .default_open(true)
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(tc(C::InsightsHint)).small().weak());
                    let near = |rad: f64| rad.to_degrees() < 5.0;
                    let mut row = |ui: &mut egui::Ui, text: String, warn: bool, t: f64| {
                        ui.horizontal(|ui| {
                            if ui.small_button(tc(C::Go)).clicked() {
                                jump = Some(t);
                            }
                            let text = format!("{text}   t = {t:.1} s");
                            if warn {
                                ui.colored_label(ui.visuals().warn_fg_color, text);
                            } else {
                                ui.label(text);
                            }
                        });
                    };
                    let p = &ins.path;
                    if let Some((v, t)) = p.peak_speed {
                        row(ui, fill(tc(C::PeakSpeed), &[&format!("{v:.0}")]), false, t);
                    }
                    if let Some((v, t)) = p.peak_cartesian {
                        row(ui, fill(tc(C::PeakPath), &[&format!("{v:.0}")]), false, t);
                    }
                    if let Some((a5, t)) = p.wrist {
                        let deg = format!("{:.1}", a5.to_degrees());
                        row(ui, fill(tc(C::WristLine), &[&deg]), near(a5), t);
                    }
                    for (axis, m) in p.limit_margin.iter().enumerate() {
                        if let Some((margin, t)) = m {
                            let deg = format!("{:.1}", margin.to_degrees());
                            row(
                                ui,
                                fill(tc(C::LimitLine), &[&(axis + 1), &deg]),
                                near(*margin),
                                *t,
                            );
                        }
                    }
                    // Where the cycle time goes: moves held back below
                    // their speed data.
                    if !ins.slow.is_empty() {
                        let over: f64 = ins.slow.iter().map(SlowMove::over_s).sum();
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            fill(tc(C::SlowHeader), &[&ins.slow.len(), &format!("{over:.1}")]),
                        )
                        .on_hover_text(tc(C::SlowHint));
                        if ins.start == RunStart::Given
                            && ui
                                .small_button(tc(C::WarmAgain))
                                .on_hover_text(tc(C::StartHint))
                                .clicked()
                        {
                            warm_again = true;
                        }
                        for s in ins.slow.iter().take(SLOW_ROWS) {
                            let at = ins.marks.get(s.mark).and_then(|m| m.at);
                            row(
                                ui,
                                fill(
                                    tc(C::SlowLine),
                                    &[
                                        &cell.describe_at(at),
                                        &format!("{:.1}", s.actual_s),
                                        &format!("{:.1}", s.programmed_s),
                                    ],
                                ),
                                true,
                                s.t_start,
                            );
                        }
                    }
                    ui.checkbox(&mut self.trace_by_speed, tc(C::SpeedColors));
                    if self.trace_by_speed
                        && let Some((v, _)) = p.peak_speed
                    {
                        ui.label(
                            egui::RichText::new(fill(tc(C::SpeedLegend), &[&format!("{v:.0}")]))
                                .small(),
                        );
                    }
                });

            if !st.signals.is_empty() {
                egui::CollapsingHeader::new(tc(C::Outputs))
                    .id_salt("cell_outputs")
                    .default_open(true)
                    .show(ui, |ui| {
                        egui::Grid::new("cell_signal_grid")
                            .striped(true)
                            .show(ui, |ui| {
                                ui.strong(tc(C::SigName));
                                ui.strong(tc(C::SigOn));
                                ui.strong(tc(C::SigTime));
                                ui.strong(tc(C::SigPath));
                                ui.end_row();
                                for s in &st.signals {
                                    ui.monospace(&s.name);
                                    ui.monospace(s.switched_on.to_string());
                                    ui.monospace(format!("{:.1} s", s.on_s));
                                    ui.monospace(format!("{:.2} m", s.on_path_mm / 1000.0));
                                    ui.end_row();
                                }
                            });
                    });
            }
            if !st.routines.is_empty() {
                egui::CollapsingHeader::new(tc(C::RoutineTimes))
                    .id_salt("cell_routine_times")
                    .show(ui, |ui| {
                        let mut rows: Vec<&(String, f64)> = st.routines.iter().collect();
                        rows.sort_by(|a, b| b.1.total_cmp(&a.1));
                        egui::ScrollArea::vertical()
                            .id_salt("cell_routine_times_s")
                            .max_height(200.0)
                            .min_scrolled_height(200.0)
                            .show(ui, |ui| {
                                egui::Grid::new("cell_routine_grid")
                                    .striped(true)
                                    .show(ui, |ui| {
                                        for (name, t) in rows {
                                            ui.monospace(name);
                                            ui.monospace(format!("{t:.1} s"));
                                            ui.end_row();
                                        }
                                    });
                            });
                    });
            }
            if let Some(sim) = last_sim.as_ref() {
                let title =
                    tr(Text::ProgramLog).replacen("{}", &sim.report.log.len().to_string(), 1);
                egui::CollapsingHeader::new(title)
                    .id_salt("cell_log")
                    .show(ui, |ui| {
                        let row = ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
                        egui::ScrollArea::vertical()
                            .id_salt("cell_log_s")
                            .max_height(220.0)
                            .min_scrolled_height(220.0)
                            .show_rows(ui, row, sim.report.log.len(), |ui, range| {
                                for line in sim.report.log.get(range).unwrap_or_default() {
                                    ui.monospace(line);
                                }
                            });
                    });
            }
        }

        if warm_again {
            self.cell_ui.warm_start = true;
            start = true;
        }
        if let Some(p) = run_pick
            && let Some(cell) = self.automation.state.cell.as_ref()
        {
            self.cell_ui.apply_pick(&cell.build, p);
            self.cell_ui.tab = CellTab::Run;
            self.focus = super::Focus::Cell;
        }
        if let Some(rows) = run_write {
            self.apply_edit(EditAction::AutoConf(rows));
            self.make_run_check();
        }
        if start {
            self.start_cell_run();
        }
        if preflight {
            self.check_reach();
            self.make_run_check();
        }
        if let Some(t) = jump {
            self.play_t = t;
            scrubbed = true;
        }
        if scrubbed {
            self.playing = false;
            self.apply_playback();
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(super) fn cell_edit_tab(&mut self, ui: &mut egui::Ui) {
        // Targets against the exact holes of the visible CAD parts.
        let has_cad = !self.automation.state.station.world_circles().is_empty();
        let holes = if has_cad {
            self.automation.state.hole_matches()
        } else {
            Vec::new()
        };
        // The robot's posture now: the configuration chooser's fallback seed.
        let seed = self
            .automation
            .state
            .robot
            .as_ref()
            .map_or([0.0; 6], |r| r.joints);
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let cu = &mut self.cell_ui;
        let build = &cell.build;
        let revision = cell.revision();
        let mut action: Option<EditAction> = None;

        // The backup's edits on one quiet line: how many (hover: which),
        // undo, revert all.
        if !cell.edits().is_empty() {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(fill(tc(C::Edits), &[&cell.edits().len()]))
                        .small()
                        .weak(),
                )
                .on_hover_ui(|ui| {
                    for e in cell.edits().iter().rev().take(24) {
                        ui.label(egui::RichText::new(e).small());
                    }
                });
                if ui.small_button(tc(C::Undo)).clicked() {
                    action = Some(EditAction::Undo);
                }
                if ui
                    .add_enabled(
                        cell.is_changed(),
                        egui::Button::new(tc(C::RevertAll)).small(),
                    )
                    .clicked()
                {
                    action = Some(EditAction::RevertAll);
                }
            });
            ui.separator();
        }
        let sel = cu.sel;
        let picked = cu.picked;
        let mut pick_after: Option<Pick> = None;
        let mut rename: Option<String> = None;
        match picked {
            // A move: how it moves, and the target it goes to.
            Some(Pick::Move(mi)) => {
                if let Some(m) = build.moves.get(mi) {
                    let routine = build.routines.get(m.routine);
                    let rname = routine.map_or("?", |r| r.name.as_str());
                    card_title(ui, kind_word(m.kind), &m.target_label, None);
                    let move_ref = routine.and_then(|r| {
                        mi.checked_sub(r.moves.start)
                            .map(|k| format!("{}:{}", r.name, k + 1))
                    });
                    let speeds = data_choices(cell, "speeddata", &program::SPEEDS);
                    let zones = data_choices(cell, "zonedata", &program::ZONES);
                    egui::Grid::new("cell_move_card")
                        .num_columns(2)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            prop_key(ui, tw(W::PropIn));
                            ui.label(rname);
                            ui.end_row();
                            for (label, value, list, key) in [
                                (tc(C::MoveSpeed), &m.speed, &speeds, "speed"),
                                (tc(C::MoveZone), &m.zone, &zones, "zone"),
                            ] {
                                prop_key(ui, label);
                                let mut chosen = value.clone();
                                egui::ComboBox::from_id_salt(("cell_move_card", key))
                                    .selected_text(value.as_str())
                                    .width(130.0)
                                    .show_ui(ui, |ui| {
                                        egui::ScrollArea::vertical().max_height(300.0).show(
                                            ui,
                                            |ui| {
                                                for o in list {
                                                    ui.selectable_value(&mut chosen, o.clone(), o);
                                                }
                                            },
                                        );
                                    });
                                if &chosen != value
                                    && let Some(r) = &move_ref
                                {
                                    action = Some(EditAction::Calls(vec![
                                        crate::api::Call::new("moves.set")
                                            .with("moves", r)
                                            .with(key, &chosen),
                                    ]));
                                }
                                ui.end_row();
                            }
                            if let Some(t) =
                                m.target.and_then(|t| build.targets.get(t).map(|x| (t, x)))
                            {
                                prop_key(ui, tw(W::PropTarget));
                                if ui
                                    .link(&t.1.name)
                                    .on_hover_text(tw(W::PropSelectTarget))
                                    .clicked()
                                {
                                    pick_after = Some(Pick::Target(t.0));
                                }
                                ui.end_row();
                            }
                        });
                    if let Some(at) = m.at {
                        source_line(ui, cell, at);
                    }
                }
            }
            // A target: where it is, what reaches it, how the robot stands.
            Some(Pick::Target(_)) => {
                if let Some(ti) = sel.target
                    && let Some(t) = build.targets.get(ti)
                {
                    if card_title(ui, tw(W::KindTarget), &t.name, Some(tw(W::RenameMenu))) {
                        rename = Some(t.name.clone());
                    }
                    let tool = t
                        .tool
                        .and_then(|i| build.tools.get(i))
                        .map_or("tool0", |tool| tool.name.as_str());
                    let reach = cu.reach_of(revision, ti);
                    egui::Grid::new("cell_target_card")
                        .num_columns(2)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            prop_key(ui, tw(W::PropDeclared));
                            ui.label(format!(
                                "{} · {}",
                                cell.describe_at(t.at),
                                storage_word(t.storage)
                            ));
                            ui.end_row();
                            prop_key(ui, tw(W::PropUsedBy));
                            ui.label(fill(tw(W::PropMoves), &[&t.uses]));
                            ui.end_row();
                            prop_key(ui, tw(W::PropFrameTool));
                            ui.label(format!("{} · {tool}", cell.frame_name(&t.frame)));
                            ui.end_row();
                            prop_key(ui, tw(W::PropConf));
                            ui.monospace(format!(
                                "[{}, {}, {}, {}]",
                                t.robconf[0], t.robconf[1], t.robconf[2], t.robconf[3]
                            ));
                            ui.end_row();
                            prop_key(ui, tw(W::PropReach));
                            ui.colored_label(
                                reach.map_or(ui.visuals().text_color(), |r| {
                                    egui_color(reach_color(r))
                                }),
                                reach_word(reach),
                            );
                            ui.end_row();
                            if let Some(m) = holes.iter().find(|m| m.target == ti) {
                                prop_key(ui, tw(W::PropHole));
                                let dia = short_mm(2.0 * m.circle.radius);
                                ui.horizontal(|ui| match m.fit {
                                    HoleFit::OnCentre => {
                                        ui.colored_label(
                                            egui_color(COLOR_HOLE_ON),
                                            fill(
                                                tc(C::TargetOnCentre),
                                                &[&dia, &format!("{:.4}", m.distance)],
                                            ),
                                        );
                                    }
                                    HoleFit::NearCentre => {
                                        ui.colored_label(
                                            egui_color(COLOR_HOLE_NEAR),
                                            fill(
                                                tc(C::TargetNearCentre),
                                                &[&format!("{:.3}", m.distance), &dia],
                                            ),
                                        );
                                        if t.editable && ui.small_button(tc(C::HolesSnap)).clicked()
                                        {
                                            action = Some(EditAction::SnapHoles(Some(vec![ti])));
                                        }
                                    }
                                    HoleFit::OnRim => {
                                        ui.label(fill(
                                            tc(C::TargetOnRim),
                                            &[&dia, &format!("{:+.3}", m.radial)],
                                        ));
                                    }
                                });
                                ui.end_row();
                            }
                        });
                    if t.mixed_frames {
                        ui.colored_label(ui.visuals().warn_fg_color, tc(C::TargetMixed));
                    }
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if t.editable {
                            // Its pose, offsets, nudges, tool axis, align: the
                            // Move window (as for every other thing that moves).
                            if super::movewin::move_button(ui) {
                                action = Some(EditAction::OpenMove);
                            }
                        }
                        if ui.button(tc(C::MoveRobotHere)).clicked() {
                            action = Some(EditAction::RobotTo(ti));
                        }
                    });
                    if !t.editable {
                        ui.label(egui::RichText::new(tc(C::TargetLocked)).small().weak());
                    }
                    if let Some(at) = t.at {
                        source_line(ui, cell, at);
                    }
                    ui.add_space(2.0);
                    if let Some(a) = conf_section(ui, cell, cu, ti, &seed) {
                        action = Some(a);
                    }
                }
            }
            // A work object: its user frame.
            Some(Pick::Frame(fi)) => {
                if let Some(f) = build.frames.get(fi) {
                    if card_title(ui, tw(W::KindWobj), &f.name, Some(tw(W::RenameMenu))) {
                        rename = Some(f.name.clone());
                    }
                    if let Some(at) = f.at {
                        source_line(ui, cell, at);
                    }
                    if f.editable {
                        ui.label(egui::RichText::new(tc(C::FrameUser)).small().weak());
                        let key = (fi, revision, true);
                        if cu.frame_fields.is_none_or(|ff| ff.key != key) {
                            cu.frame_fields = Some(PoseFields::load(key, f.user));
                        }
                        if let Some(fields) = &mut cu.frame_fields {
                            match fields.show(ui, "cell_frame_pose") {
                                PoseAction::Apply => {
                                    action = Some(EditAction::FrameUser(fi, fields.pose()));
                                }
                                PoseAction::Reset => *fields = PoseFields::load(key, f.user),
                                PoseAction::None => {}
                            }
                        }
                    } else {
                        ui.label(egui::RichText::new(tc(C::FrameLocked)).weak());
                    }
                }
            }
            // A routine: what it is, and auto-configure (editing and moving
            // the path is the Paths tab's and the menu's).
            Some(Pick::Routine(ri)) => {
                if let Some(r) = build.routines.get(ri) {
                    if card_title(ui, tw(W::KindRoutine), &r.name, Some(tw(W::RenameMenu))) {
                        rename = Some(r.name.clone());
                    }
                    let callers: Vec<&str> = build
                        .routines
                        .iter()
                        .filter(|o| o.calls.iter().any(|c| c.eq_ignore_ascii_case(&r.name)))
                        .map(|o| o.name.as_str())
                        .collect();
                    egui::Grid::new("cell_routine_card")
                        .num_columns(2)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            prop_key(ui, tw(W::PropDeclared));
                            ui.label(cell.describe_at(r.at));
                            ui.end_row();
                            prop_key(ui, tw(W::PropMovesKey));
                            ui.label(fill(tw(W::PropMoves), &[&r.moves.len()]));
                            ui.end_row();
                            prop_key(ui, tw(W::PropCalledBy));
                            ui.label(if callers.is_empty() {
                                "—".to_owned()
                            } else {
                                callers.join(", ")
                            });
                            ui.end_row();
                        });
                    let targets = routine_targets(build, ri);
                    if !targets.is_empty() {
                        ui.add_space(4.0);
                        let mut pick = None;
                        let opening = cu.auto_open > 0;
                        cu.auto_open = cu.auto_open.saturating_sub(1);
                        let shown =
                            egui::CollapsingHeader::new(fill(tc(C::AutoHeader), &[&r.name]))
                                .id_salt("cell_auto_conf")
                                .default_open(cu.auto.is_some())
                                .open(opening.then_some(true))
                                .show(ui, |ui| {
                                    if let Some(a) =
                                        auto_section(ui, cell, cu, ri, &seed, opening, &mut pick)
                                    {
                                        action = Some(a);
                                    }
                                });
                        if opening {
                            shown.header_response.scroll_to_me_animation(
                                Some(egui::Align::Min),
                                egui::style::ScrollAnimation::none(),
                            );
                        }
                        if let Some(p) = pick {
                            pick_after = Some(p);
                        }
                    }
                }
            }
            Some(Pick::Module(_)) | None => {
                ui.label(egui::RichText::new(tc(C::SelectHint)).weak());
            }
        }
        if let Some(p) = pick_after {
            cu.apply_pick(build, p);
        }
        if let Some(n) = rename {
            action = Some(EditAction::Menu(super::objmenu::MenuAct::Rename(vec![n])));
        }
        if has_cad {
            ui.separator();
            let mut pick = None;
            egui::CollapsingHeader::new(tc(C::Holes))
                .id_salt("cell_holes")
                .default_open(false)
                .show(ui, |ui| {
                    holes_section(ui, build, &holes, sel, &mut pick, &mut action);
                });
            if let Some(p) = pick {
                cu.apply_pick(build, p);
            }
        }

        if let Some(a) = action {
            self.apply_edit(a);
        }
    }

    fn cell_text_tab(&mut self, ui: &mut egui::Ui) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let cu = &mut self.cell_ui;
        let mut action: Option<EditAction> = None;
        if cu.text_module >= cell.modules.len() {
            cu.text_module = 0;
        }
        let Some(module) = cell.modules.get(cu.text_module) else {
            return;
        };
        let mut chosen = cu.text_module;
        ui.horizontal(|ui| {
            ui.label(tc(C::TextModule));
            egui::ComboBox::from_id_salt("cell_text_module")
                .selected_text(module.file_name.clone())
                .show_ui(ui, |ui| {
                    for (i, m) in cell.modules.iter().enumerate() {
                        let label = if m.is_changed() {
                            format!("{} ({})", m.file_name, tc(C::TextChanged))
                        } else {
                            m.file_name.clone()
                        };
                        ui.selectable_value(&mut chosen, i, label);
                    }
                });
        });
        if chosen != cu.text_module {
            cu.text_module = chosen;
            cu.text_loaded = None;
            return;
        }
        let key = (cu.text_module, cell.revision());
        if cu.text_loaded != Some(key) {
            cu.text_buf.clone_from(&module.text);
            cu.text_loaded = Some(key);
        }
        let dirty = cu.text_buf != module.text;
        ui.horizontal(|ui| {
            if ui
                .add_enabled(dirty, egui::Button::new(tc(C::TextApply)))
                .clicked()
            {
                action = Some(EditAction::ModuleText(cu.text_module, cu.text_buf.clone()));
            }
            if ui
                .add_enabled(dirty, egui::Button::new(tc(C::TextDiscard)))
                .clicked()
            {
                cu.text_buf.clone_from(&module.text);
            }
        });
        let here: Vec<_> = cell
            .build
            .diagnostics
            .iter()
            .filter(|d| d.at.map(|a| a.module) == Some(cu.text_module))
            .collect();
        if !here.is_empty() {
            egui::CollapsingHeader::new(fill(tc(C::TextDiagnostics), &[&here.len()]))
                .id_salt("cell_text_diags")
                .default_open(true)
                .show(ui, |ui| {
                    for d in here {
                        let color = match d.severity {
                            Severity::Error => ui.visuals().error_fg_color,
                            Severity::Warning => ui.visuals().warn_fg_color,
                        };
                        let line = d.at.map_or(0, |a| a.line);
                        ui.colored_label(color, format!("{line}:{}: {}", d.col, d.message));
                    }
                });
        }
        egui::ScrollArea::both()
            .id_salt("cell_text_edit")
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut cu.text_buf)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .desired_rows(30),
                );
            });
        if let Some(a) = action {
            self.apply_edit(a);
        }
    }

    fn cell_export_tab(&mut self, ui: &mut egui::Ui) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let cu = &mut self.cell_ui;
        let mut write: Option<PathBuf> = None;
        let mut modules: Option<PathBuf> = None;
        let mut exported = false;
        let suggested = PathBuf::from(cu.export_path.trim().trim_matches('"'));
        ui.horizontal_wrapped(|ui| {
            ui.label(tc(C::ExportDest));
            ui.add(
                egui::Label::new(egui::RichText::new(suggested.display().to_string()).monospace())
                    .truncate(),
            )
            .on_hover_text(suggested.display().to_string());
        });
        let clean = cell.build.is_clean();
        if !clean {
            ui.colored_label(ui.visuals().error_fg_color, tc(C::ExportNeedsBuild));
        }
        if !cell.is_changed() {
            ui.label(egui::RichText::new(tc(C::ExportNoChanges)).weak());
        }
        ui.horizontal_wrapped(|ui| {
            let start = suggested.parent().map(Path::to_path_buf);
            let file = suggested.file_name().map_or_else(
                || "backup.tar".to_owned(),
                |n| n.to_string_lossy().into_owned(),
            );
            if super::kit::primary(
                ui,
                crate::i18n::tw(crate::i18n::WorkText::ExportTarAs),
                clean,
            )
            .on_hover_text(crate::i18n::tw(crate::i18n::WorkText::ExportTarAsHint))
            .clicked()
            {
                let mut d = rfd::FileDialog::new()
                    .set_title(crate::i18n::tw(crate::i18n::WorkText::DialogWriteBackup))
                    .add_filter(crate::i18n::tw(crate::i18n::WorkText::FilterTar), &["tar"])
                    .set_file_name(&file);
                if let Some(dir) = &start {
                    d = d.set_directory(dir);
                }
                write = d.save_file().map(|p| {
                    if p.extension().is_some() {
                        p
                    } else {
                        p.with_extension("tar")
                    }
                });
            }
            if ui
                .add_enabled(
                    clean,
                    egui::Button::new(crate::i18n::tw(crate::i18n::WorkText::ExportFolderAs)),
                )
                .on_hover_text(crate::i18n::tw(crate::i18n::WorkText::ExportFolderAsHint))
                .clicked()
            {
                let mut d = rfd::FileDialog::new().set_title(crate::i18n::tw(
                    crate::i18n::WorkText::DialogWriteBackupFolder,
                ));
                if let Some(dir) = &start {
                    d = d.set_directory(dir);
                }
                let folder = suggested
                    .file_stem()
                    .map_or_else(|| "backup".to_owned(), |n| n.to_string_lossy().into_owned());
                write = d.pick_folder().map(|parent| parent.join(folder));
            }
            if ui
                .add_enabled(
                    clean && cell.is_changed(),
                    egui::Button::new(tc(C::ExportModules)),
                )
                .clicked()
            {
                let mut d = rfd::FileDialog::new()
                    .set_title(crate::i18n::tw(crate::i18n::WorkText::DialogModulesFolder));
                if let Some(dir) = &start {
                    d = d.set_directory(dir);
                }
                modules = d.pick_folder();
            }
        });
        ui.colored_label(ui.visuals().warn_fg_color, tc(C::ExportAdvice));
        let report = match &cu.last_export {
            Some((rev, out)) if *rev == cell.revision() => {
                Some((tc(C::ExportReport), out.report.clone()))
            }
            _ => None,
        };
        let (title, open) = match &report {
            Some((title, _)) => (*title, true),
            None => (tc(C::ExportPreview), false),
        };
        egui::CollapsingHeader::new(title)
            .id_salt(("cell_report", open))
            .default_open(open)
            .show(ui, |ui| {
                let text = report.map_or_else(|| cell.change_report(None), |(_, r)| r);
                egui::ScrollArea::vertical()
                    .id_salt("cell_report_s")
                    .max_height(320.0)
                    .min_scrolled_height(320.0)
                    .show(ui, |ui| {
                        for line in text.lines() {
                            ui.monospace(line);
                        }
                    });
            });

        if let Some(dest) = write {
            match cell.export(&dest) {
                Ok(out) => {
                    self.status = fill(
                        tc(C::StatusExported),
                        &[
                            &out.dest.display(),
                            &out.files,
                            &out.changed.len(),
                            &out.report_path.display(),
                        ],
                    );
                    cu.export_path = default_export_path(&cell.origin).display().to_string();
                    cu.last_export = Some((cell.revision(), out));
                    exported = true;
                }
                Err(e) => self.status = fill(tc(C::StatusExportFailed), &[&e]),
            }
        }
        if let Some(parent) = modules {
            let mut name = suggested
                .file_stem()
                .map_or_else(|| "backup".into(), std::ffi::OsStr::to_os_string);
            name.push("-modules");
            let dir = parent.join(name);
            match cell.export_modules(&dir) {
                Ok(paths) => {
                    self.status = fill(
                        tc(C::StatusModulesExported),
                        &[&paths.len(), &dir.display()],
                    );
                }
                Err(e) => self.status = fill(tc(C::StatusExportFailed), &[&e]),
            }
        }
        if exported {
            // What is open is written: nothing left to ask about.
            self.saved_now();
        }
    }
}

/// A speed or zone name: offered names, free text, Apply. True on Apply.
/// A length in mm without trailing zeros (30, 12.5, 6.35).
fn short_mm(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The Edit tab's "CAD holes" section: the summary, then the targets near
/// a centre (snap one or all) and those on a rim.
fn conf_text(c: ConfData) -> String {
    format!("[{}, {}, {}, {}]", c.cf1, c.cf4, c.cf6, c.cfx)
}

/// The same arm configuration (`cfx`) as programmed, with the axis-1, 4
/// and 6 quadrants at most one away: the kind of difference the user's
/// working programs show against OpenStation's model.
#[allow(
    clippy::float_cmp,
    reason = "robconf values are small integers written as literals"
)]
fn quadrants_only(c: ConfData, robconf: [f64; 4]) -> bool {
    let near = |a: i32, b: f64| (f64::from(a) - b).abs() <= 1.0;
    f64::from(c.cfx) == robconf[3]
        && near(c.cf1, robconf[0])
        && near(c.cf4, robconf[1])
        && near(c.cf6, robconf[2])
}

/// Axes 1–6 in whole degrees, for the chooser's rows.
fn joints_text(joints: &[f64; 6]) -> String {
    let mut s = String::new();
    for (i, j) in joints.iter().enumerate() {
        let _ = write!(
            s,
            "{}A{} {:.0}°",
            if i > 0 { "  " } else { "" },
            i + 1,
            j.to_degrees()
        );
    }
    s
}

/// What is dragged in a backup's tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CellDrag {
    /// Routines (the dragged one, or every selected routine when it is one
    /// of them): dropped on another, that one calls each.
    Routines(Vec<usize>),
    /// Moves: dropped on a routine or a move, they move there (Ctrl:
    /// copy).
    Moves(Vec<usize>),
    /// Targets (the dragged one, or every selected target when it is one
    /// of them): dropped on a routine or a move, a move to each.
    Targets(Vec<usize>),
}

/// The clipboard entries of a right-click menu.
/// The data of a type a backup's menus offer: the program's own first,
/// then the predefined ones (`v100`, `z10`, …).
fn data_choices(cell: &ImportedCell, ty: &str, predefined: &[&str]) -> Vec<String> {
    let mut out = cell.declared_data_names(ty);
    for p in predefined {
        if !out.iter().any(|x| x.eq_ignore_ascii_case(p)) {
            out.push((*p).to_owned());
        }
    }
    out
}

/// The routines a run of `entry` goes through: it, then what it calls
/// (directly or through others), each once, in the order they are met.
fn routines_of_run(build: &CellBuild, entry: &str) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    let mut todo: Vec<usize> = build.routine_by_name(entry).into_iter().collect();
    while let Some(r) = todo.pop() {
        if out.contains(&r) {
            continue;
        }
        out.push(r);
        if let Some(rt) = build.routines.get(r) {
            for c in rt.calls.iter().rev() {
                if let Some(i) = build.routine_by_name(c) {
                    todo.push(i);
                }
            }
        }
    }
    out
}

/// One line for a run's check: moves followed, suggestions, out of reach.
fn run_check_summary(check: &RunCheck) -> String {
    use crate::i18n::{WorkText as W, tw};
    let (mut followed, mut programmed, mut rows, mut suggested, mut out) = (0, 0, 0, 0, 0);
    for (_, _, plan) in &check.routines {
        if let Ok(p) = plan {
            followed += p.followed;
            programmed += p.as_programmed;
            rows += p.rows.len();
            suggested += p.rows.iter().filter(|r| r.suggested).count();
            out += p
                .skipped
                .iter()
                .filter(|(_, s)| *s == AutoSkip::OutOfReach)
                .count();
        }
    }
    fill(
        tw(W::RunCheckSummary),
        &[
            &check.entry,
            &check.routines.len(),
            &followed,
            &programmed,
            &rows,
            &suggested,
            &out,
        ],
    )
}

/// The check made with the run: per routine, what the walk found, the
/// suggested configurations and one write for them.
fn run_check_card(
    ui: &mut egui::Ui,
    cell: &ImportedCell,
    check: &RunCheck,
    pick: &mut Option<Pick>,
    write: &mut Option<Vec<(usize, ConfData)>>,
) {
    use crate::i18n::{WorkText as W, tw};
    super::kit::card(ui, &fill(tw(W::RunCheckTitle), &[&check.entry]), |ui| {
        if check.revision != cell.revision() {
            ui.colored_label(ui.visuals().warn_fg_color, tw(W::RunCheckStale));
        }
        let v = ui.visuals().clone();
        let summary = run_check_summary(check);
        let suggested: Vec<(usize, ConfData)> = check
            .routines
            .iter()
            .filter_map(|(_, _, p)| p.as_ref().ok())
            .flat_map(|p| p.rows.iter())
            .filter(|r| r.suggested && r.blocked.is_none())
            .map(|r| (r.target, r.arrives))
            .collect();
        let out_of_reach: usize = check
            .routines
            .iter()
            .filter_map(|(_, _, p)| p.as_ref().ok())
            .map(|p| {
                p.skipped
                    .iter()
                    .filter(|(_, s)| *s == AutoSkip::OutOfReach)
                    .count()
            })
            .sum();
        let differing = check
            .routines
            .iter()
            .filter_map(|(_, _, p)| p.as_ref().ok())
            .any(|p| !p.rows.is_empty());
        let color = if out_of_reach > 0 {
            v.error_fg_color
        } else if differing {
            v.warn_fg_color
        } else {
            egui::Color32::from_rgb(90, 200, 120)
        };
        ui.colored_label(color, summary);
        ui.label(egui::RichText::new(tw(W::RunCheckHint)).small().weak());
        if !suggested.is_empty()
            && super::kit::primary(
                ui,
                &fill(tw(W::RunCheckWrite), &[&suggested.len()]),
                check.revision == cell.revision(),
            )
            .on_hover_text(tc(C::AutoWriteHint))
            .clicked()
        {
            *write = Some(suggested.clone());
        }
        for (i, (_, name, plan)) in check.routines.iter().enumerate() {
            ui.push_id(("run_check", i), |ui| match plan {
                Err(e) => {
                    ui.label(egui::RichText::new(fill(tw(W::RunCheckFailed), &[name, e])).weak());
                }
                Ok(p) => {
                    let line = fill(
                        tw(W::RunCheckRoutine),
                        &[
                            name,
                            &p.followed,
                            &p.as_programmed,
                            &p.rows.len(),
                            &p.rows.iter().filter(|r| r.suggested).count(),
                        ],
                    );
                    let needs = !p.rows.is_empty() || !p.skipped.is_empty();
                    egui::CollapsingHeader::new(line)
                        .id_salt("run_check_routine")
                        .default_open(needs && check.routines.len() <= 3)
                        .show(ui, |ui| {
                            for (label, why) in &p.skipped {
                                let reason = tc(match why {
                                    AutoSkip::Unknown => C::AutoSkipUnknown,
                                    AutoSkip::StationaryTool => C::AutoSkipStationary,
                                    AutoSkip::OutOfReach => C::AutoSkipReach,
                                    AutoSkip::NoStart => C::AutoSkipNoStart,
                                });
                                let c = if *why == AutoSkip::OutOfReach {
                                    v.error_fg_color
                                } else {
                                    v.weak_text_color()
                                };
                                ui.colored_label(c, format!("{label}: {reason}"));
                            }
                            for r in &p.rows {
                                let tname = cell
                                    .build
                                    .targets
                                    .get(r.target)
                                    .map_or("?", |t| t.name.as_str());
                                ui.horizontal_wrapped(|ui| {
                                    if ui.link(tname).on_hover_text(tc(C::AutoRowPick)).clicked() {
                                        *pick = Some(Pick::Move(r.mv));
                                    }
                                    let written: Vec<String> =
                                        r.programmed.iter().map(ToString::to_string).collect();
                                    ui.monospace(fill(
                                        tc(C::AutoRowConf),
                                        &[
                                            &format!("[{}]", written.join(", ")),
                                            &conf_text(r.arrives),
                                        ],
                                    ));
                                    if r.suggested {
                                        ui.colored_label(v.warn_fg_color, tw(W::RunCheckSuggested));
                                    } else if r.blocked.is_some() {
                                        ui.weak(tw(W::RunCheckBlocked));
                                    }
                                });
                            }
                            if p.rows.is_empty() && p.skipped.is_empty() {
                                ui.label(egui::RichText::new(tc(C::AutoNone)).small().weak());
                            }
                        });
                }
            });
        }
    });
}

/// Auto-configure for the selected routine: which targets its MoveL/MoveC
/// reach in another configuration than the written one, rows to keep, and
/// one write. The preview is computed on request (`now`, or the Preview
/// button) and again after each edit while it is open.
fn auto_section(
    ui: &mut egui::Ui,
    cell: &ImportedCell,
    cu: &mut CellUi,
    routine: usize,
    seed: &[f64; 6],
    now: bool,
    pick: &mut Option<Pick>,
) -> Option<EditAction> {
    let build = &cell.build;
    ui.label(egui::RichText::new(tc(C::AutoHint)).weak().small());
    let key = (routine, cell.revision());
    let same_routine = cu.auto.as_ref().is_some_and(|a| a.key.0 == routine);
    if !same_routine {
        cu.auto = None;
    }
    let stale = cu.auto.as_ref().is_some_and(|a| a.key != key);
    if stale || (cu.auto.is_none() && (now || ui.button(tc(C::AutoPreview)).clicked())) {
        let plan = cell
            .auto_configure(routine, seed)
            .map_err(|e| e.to_string());
        let picks = plan.as_ref().map_or_else(
            |_| Vec::new(),
            |p| p.rows.iter().map(|r| r.suggested).collect(),
        );
        cu.auto = Some(AutoUi {
            key,
            plan,
            pick: picks,
        });
    }
    let AutoUi {
        plan, pick: picks, ..
    } = cu.auto.as_mut()?;
    let plan = match plan {
        Ok(p) => &*p,
        Err(e) => {
            ui.label(egui::RichText::new(fill(tc(C::AutoFailed), &[e])).weak());
            return None;
        }
    };
    let suggested = plan.rows.iter().filter(|r| r.suggested).count();
    ui.label(fill(
        tc(C::AutoSummary),
        &[
            &plan.followed,
            &plan.to_targets,
            &plan.as_programmed,
            &plan.rows.len(),
            &suggested,
        ],
    ));
    let model_off = plan.rows.iter().filter(|r| !r.programmed_possible).count();
    if model_off > 0 || plan.joint_mismatch > 0 {
        ui.colored_label(
            ui.visuals().warn_fg_color,
            fill(
                tc(C::AutoModelWarn),
                &[&model_off, &plan.joint_mismatch, &plan.joint_moves],
            ),
        );
    }
    if !plan.skipped.is_empty() {
        let why: Vec<String> = plan
            .skipped
            .iter()
            .map(|(name, s)| {
                let reason = tc(match s {
                    AutoSkip::Unknown => C::AutoSkipUnknown,
                    AutoSkip::StationaryTool => C::AutoSkipStationary,
                    AutoSkip::OutOfReach => C::AutoSkipReach,
                    AutoSkip::NoStart => C::AutoSkipNoStart,
                });
                format!("{name}: {reason}")
            })
            .collect();
        ui.label(
            egui::RichText::new(fill(tc(C::AutoSkipped), &[&plan.skipped.len()]))
                .weak()
                .small(),
        )
        .on_hover_text(why.join("\n"));
    }
    if plan.rows.is_empty() {
        ui.label(tc(C::AutoNone));
        return None;
    }
    ui.horizontal(|ui| {
        if ui.small_button(tc(C::AutoSelectSuggested)).clicked() {
            for (p, r) in picks.iter_mut().zip(&plan.rows) {
                *p = r.suggested;
            }
        }
        if ui.small_button(tc(C::AutoSelectAll)).clicked() {
            for (p, r) in picks.iter_mut().zip(&plan.rows) {
                *p = r.blocked.is_none();
            }
        }
        if ui.small_button(tc(C::AutoSelectNone)).clicked() {
            picks.iter_mut().for_each(|p| *p = false);
        }
    });
    let written = |c: [f64; 4]| {
        let v: Vec<String> = c.iter().map(|x| x.to_string()).collect();
        format!("[{}]", v.join(", "))
    };
    ui.label(egui::RichText::new(tc(C::AutoGhostHint)).weak().small());
    let mut ghost = None;
    egui::ScrollArea::vertical()
        .id_salt("cell_auto_rows")
        .max_height(280.0)
        .min_scrolled_height(280.0)
        .show(ui, |ui| {
            for (i, r) in plan.rows.iter().enumerate() {
                let Some(on) = picks.get_mut(i) else {
                    continue;
                };
                let name = build.targets.get(r.target).map_or("?", |t| t.name.as_str());
                let row = ui.horizontal(|ui| {
                    ui.add_enabled(r.blocked.is_none(), egui::Checkbox::without_text(on));
                    if ui.link(name).on_hover_text(tc(C::AutoRowPick)).clicked() {
                        *pick = Some(Pick::Move(r.mv));
                    }
                    ui.monospace(fill(
                        tc(C::AutoRowConf),
                        &[&written(r.programmed), &conf_text(r.arrives)],
                    ));
                });
                // Pointing at a row: the robot as it arrives there (what
                // writing the row makes the program say).
                if row.response.contains_pointer() {
                    ghost = Some(r.arrives_joints);
                }
                let kind = build.moves.get(r.mv).map_or("", |m| match m.kind {
                    MotionKind::Circular => "MoveC",
                    _ => "MoveL",
                });
                let from = if r.from == "<expression>" {
                    tc(C::AutoFromComputed)
                } else {
                    r.from.as_str()
                };
                let mut detail = vec![
                    fill(tc(C::AutoRowFrom), &[&kind, &from]),
                    tc(match r.change {
                        ConfChange::Arm => C::AutoChangeArm,
                        ConfChange::Axis1 => C::AutoChangeAxis1,
                        ConfChange::Wrist => C::AutoChangeWrist,
                        ConfChange::Unreadable => C::AutoChangeUnreadable,
                    })
                    .to_owned(),
                ];
                if !r.programmed_possible {
                    detail.push(tc(C::AutoModelCannot).to_owned());
                }
                if r.shared {
                    detail.push(tc(C::AutoShared).to_owned());
                }
                if let Some(b) = r.blocked {
                    detail.push(
                        tc(match b {
                            AutoBlock::ArrivesDifferently => C::AutoBlockedDifferent,
                            AutoBlock::JointDestination => C::AutoBlockedJoint,
                            AutoBlock::NotLiteral => C::AutoBlockedLiteral,
                        })
                        .to_owned(),
                    );
                }
                ui.label(egui::RichText::new(detail.join(" · ")).weak().small());
            }
        });
    if ghost.is_some() {
        cu.ghost = ghost;
    }
    let chosen: Vec<(usize, ConfData)> = plan
        .rows
        .iter()
        .zip(picks.iter())
        .filter(|(r, on)| **on && r.blocked.is_none())
        .map(|(r, _)| (r.target, r.arrives))
        .collect();
    if ui
        .add_enabled(
            !chosen.is_empty(),
            egui::Button::new(fill(tc(C::AutoWrite), &[&chosen.len()])),
        )
        .on_hover_text(tc(C::AutoWriteHint))
        .clicked()
    {
        return Some(EditAction::AutoConf(chosen));
    }
    None
}

/// The selected target's configurations: every way the robot can stand
/// there, what the program does with them, a preview and a write-back.
fn conf_section(
    ui: &mut egui::Ui,
    cell: &ImportedCell,
    cu: &mut CellUi,
    ti: usize,
    seed: &[f64; 6],
) -> Option<EditAction> {
    let key = (ti, cell.revision());
    if cu.confs.as_ref().is_none_or(|(k, _)| *k != key) {
        cu.confs = Some((key, cell.conf_options(ti, seed).map_err(|e| e.to_string())));
    }
    let Some((_, found)) = &cu.confs else {
        return None;
    };
    let found = match found {
        Ok(found) => found,
        Err(e) => {
            ui.label(egui::RichText::new(fill(tc(C::ConfsFailed), &[e])).weak());
            return None;
        }
    };
    let t = cell.build.targets.get(ti)?;
    let principal = found.options.iter().filter(|o| !o.turned).count();
    let turned = found.options.len() - principal;
    let programmed = format!(
        "[{}, {}, {}, {}]",
        t.robconf[0], t.robconf[1], t.robconf[2], t.robconf[3]
    );
    let previous = found.previous.as_deref().unwrap_or("?");
    let approach = found.approach.map_or("?", kind_word);
    let mut action = None;
    let mut ghost = None;
    let show_turned = &mut cu.show_turned;
    let shown = egui::CollapsingHeader::new(fill(tc(C::Confs), &[&principal]))
        .id_salt("cell_confs")
        .default_open(false)
        .show(ui, |ui| {
            if found.options.is_empty() {
                ui.colored_label(ui.visuals().warn_fg_color, tc(C::ConfsNone));
                return;
            }
            if let Some(arrived) = found.arrives.and_then(|a| found.options.get(a))
                && !arrived.programmed
            {
                let args: [&dyn std::fmt::Display; 4] =
                    [&approach, &previous, &conf_text(arrived.conf), &programmed];
                if quadrants_only(arrived.conf, t.robconf) {
                    // Real programs that run show such differences against
                    // the model (decisions.md, A17 evidence): a note, not a
                    // warning.
                    ui.label(
                        egui::RichText::new(fill(tc(C::ConfArrivesNear), &args))
                            .small()
                            .weak(),
                    );
                } else {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        fill(tc(C::ConfArrivesOther), &args),
                    );
                }
            }
            if turned > 0 {
                ui.checkbox(show_turned, fill(tc(C::ConfsTurned), &[&turned]));
            }
            for (i, o) in found.options.iter().enumerate() {
                let used = found.used == Some(i);
                let arrives = found.arrives == Some(i);
                if o.turned && !*show_turned && !o.programmed && !used && !arrives {
                    continue;
                }
                let row = ui.horizontal(|ui| {
                    let text = egui::RichText::new(conf_text(o.conf)).monospace();
                    if o.programmed {
                        ui.label(text.strong().color(egui_color(reach_color(Reach::Exact))));
                    } else {
                        ui.label(text);
                    }
                    if ui
                        .small_button(tc(C::ConfShow))
                        .on_hover_text(tc(C::ConfGhostTip))
                        .clicked()
                    {
                        action = Some(EditAction::ShowConf {
                            target: ti,
                            joints: o.joints,
                            conf: o.conf,
                        });
                    }
                    if !o.programmed
                        && ui
                            .add_enabled(t.editable, egui::Button::new(tc(C::ConfUse)).small())
                            .on_disabled_hover_text(tc(C::ConfUseLocked))
                            .clicked()
                    {
                        action = Some(EditAction::UseConf(ti, o.conf));
                    }
                });
                // Pointing at a configuration shows the robot standing that
                // way, see-through, before Show or Use.
                if row.response.contains_pointer() {
                    ghost = Some(o.joints);
                }
                let mut tags: Vec<String> = Vec::new();
                if o.programmed {
                    tags.push(tc(C::ConfProgrammed).to_owned());
                }
                if used {
                    tags.push(tc(C::ConfUsed).to_owned());
                }
                if arrives {
                    tags.push(fill(tc(C::ConfArrives), &[&approach, &previous]));
                }
                if !tags.is_empty() {
                    ui.label(egui::RichText::new(tags.join(" · ")).small().strong());
                }
                ui.label(
                    egui::RichText::new(joints_text(&o.joints))
                        .monospace()
                        .small()
                        .weak(),
                );
                if let Some((axis, d)) = o.from_previous {
                    ui.label(
                        egui::RichText::new(fill(
                            tc(C::ConfFromPrevious),
                            &[&format!("{:.0}", d.to_degrees()), &(axis + 1), &previous],
                        ))
                        .small()
                        .weak(),
                    );
                }
                if o.joints[4].to_degrees().abs() < CONF_WRIST_NEAR_DEG {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        egui::RichText::new(fill(tc(C::ConfWristNear), &[&CONF_WRIST_NEAR_DEG]))
                            .small(),
                    );
                }
                let (axis, margin) = o.tightest;
                if margin.to_degrees() < CONF_LIMIT_NEAR_DEG {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        egui::RichText::new(fill(
                            tc(C::ConfLimitNear),
                            &[&(axis + 1), &format!("{:.1}", margin.to_degrees())],
                        ))
                        .small(),
                    );
                }
                ui.add_space(3.0);
            }
        });
    // What the list means: on the header, not in the way.
    let _ = shown.header_response.on_hover_text(tc(C::ConfsHint));
    if ghost.is_some() {
        cu.ghost = ghost;
    }
    action
}

fn holes_section(
    ui: &mut egui::Ui,
    build: &CellBuild,
    holes: &[HoleMatch],
    sel: Selection,
    pick: &mut Option<Pick>,
    action: &mut Option<EditAction>,
) {
    let s = HoleSummary::of(holes);
    ui.label(fill(
        tc(C::HolesSummary),
        &[&s.on_centre, &s.near_centre, &s.on_rim],
    ));
    if s.on_rim > 0 {
        ui.label(fill(
            tc(C::HolesRimWorst),
            &[&format!("{:.3}", s.worst_rim_mm)],
        ));
    }
    ui.label(egui::RichText::new(tc(C::HolesHint)).weak().small());
    if holes.is_empty() {
        ui.label(tc(C::HolesNone));
        return;
    }
    let editable = |t: usize| build.targets.get(t).is_some_and(|x| x.editable);
    let snappable = holes
        .iter()
        .filter(|m| m.fit == HoleFit::NearCentre && editable(m.target))
        .count();
    if snappable > 0
        && ui
            .button(fill(tc(C::HolesSnapAll), &[&snappable]))
            .clicked()
    {
        *action = Some(EditAction::SnapHoles(None));
    }
    for (fit, title, grid) in [
        (HoleFit::NearCentre, C::HolesNear, "cell_holes_near"),
        (HoleFit::OnRim, C::HolesRim, "cell_holes_rim"),
    ] {
        let rows: Vec<&HoleMatch> = holes.iter().filter(|m| m.fit == fit).collect();
        if rows.is_empty() {
            continue;
        }
        ui.strong(tc(title));
        egui::Grid::new(grid).striped(true).show(ui, |ui| {
            for m in rows {
                let Some(t) = build.targets.get(m.target) else {
                    continue;
                };
                if ui
                    .selectable_label(sel.target == Some(m.target), &t.name)
                    .clicked()
                {
                    *pick = Some(Pick::Target(m.target));
                }
                ui.label(format!("Ø{}", short_mm(2.0 * m.circle.radius)));
                if fit == HoleFit::NearCentre {
                    ui.label(format!("{:.3} mm", m.distance));
                    if editable(m.target) {
                        if ui.small_button(tc(C::HolesSnap)).clicked() {
                            *action = Some(EditAction::SnapHoles(Some(vec![m.target])));
                        }
                    } else {
                        ui.weak(tc(C::HolesLocked));
                    }
                } else {
                    ui.label(format!("{:+.3} mm", m.radial));
                }
                ui.end_row();
            }
        });
    }
}

fn name_field(
    ui: &mut egui::Ui,
    label: &str,
    salt: &str,
    text: &mut String,
    offered: &[&str],
    current: &str,
) -> bool {
    let mut apply = false;
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(salt)
            .selected_text(text.clone())
            .width(80.0)
            .show_ui(ui, |ui| {
                for s in offered {
                    ui.selectable_value(text, (*s).to_owned(), *s);
                }
            });
        ui.add(egui::TextEdit::singleline(text).desired_width(90.0));
        apply = ui
            .add_enabled(text.trim() != current, egui::Button::new(tc(C::Apply)))
            .clicked();
    });
    apply
}

/// `File.mod:12: <code>` for a declaration or instruction, truncated.
fn source_line(ui: &mut egui::Ui, cell: &ImportedCell, at: imported::At) {
    ui.add(
        egui::Label::new(
            egui::RichText::new(fill(
                tc(C::SourceLine),
                &[&cell.describe_at(Some(at)), &cell.line_text(at)],
            ))
            .monospace()
            .weak(),
        )
        .truncate(),
    );
}

// ---------------------------------------------------------------------------
// Actions

impl OpenStationApp {
    /// Apply one edit and report it on the status line.
    fn apply_edit(&mut self, action: EditAction) {
        if action == EditAction::OpenMove {
            self.open_move_window();
            return;
        }
        if let EditAction::Menu(m) = action {
            self.run_menu(m);
            return;
        }
        if let EditAction::Calls(calls) = action {
            self.run_calls(calls);
            self.after_change();
            return;
        }
        if let EditAction::Path(op) = action {
            self.apply_path_op(op);
            return;
        }
        if let EditAction::SnapHoles(only) = action {
            // Needs the station's parts as well as the cell.
            self.status = match self.automation.state.snap_targets_to_holes(only.as_deref()) {
                Ok(0) => tc(C::StatusSnappedNone).to_owned(),
                Ok(n) => fill(tc(C::StatusSnapped), &[&n]),
                Err(e) => fill(tc(C::StatusEditFailed), &[&e]),
            };
            if let Some(cell) = self.automation.state.cell.as_ref() {
                self.cell_ui.validate(&cell.build);
            }
            self.cell_ui.text_loaded = None;
            self.cell_ui.move_fields_for = None;
            self.check_reach();
            return;
        }
        let AppState {
            cell,
            robot,
            station,
            ..
        } = &mut self.automation.state;
        let Some(cell) = cell.as_mut() else {
            return;
        };
        if let EditAction::RobotTo(t) = action {
            let name = cell
                .build
                .targets
                .get(t)
                .map_or_else(String::new, |x| x.name.clone());
            let seed = robot.as_ref().map_or([0.0; 6], |r| r.joints);
            self.status = match cell.joints_for_target(t, &seed) {
                Ok(Some((joints, how))) => {
                    if let Some(robot) = robot.as_mut() {
                        robot.set_joints(station, joints);
                    }
                    self.playing = false;
                    let how = tc(match how {
                        ConfMatch::Exact => C::HowExact,
                        ConfMatch::Arm => C::HowArm,
                        ConfMatch::Nearest => C::HowNearest,
                    });
                    fill(tc(C::StatusRobotOnTarget), &[&name, &how])
                }
                Ok(None) => fill(tc(C::StatusRobotNoReach), &[&name]),
                Err(e) => fill(tc(C::StatusRobotOnTargetFailed), &[&name, &e]),
            };
            return;
        }
        if let EditAction::ShowConf {
            target,
            joints,
            conf,
        } = action
        {
            if let Some(robot) = robot.as_mut() {
                robot.set_joints(station, joints);
            }
            self.playing = false;
            let name = cell
                .build
                .targets
                .get(target)
                .map_or("?", |x| x.name.as_str());
            self.status = fill(tc(C::StatusConfShown), &[&name, &conf_text(conf)]);
            return;
        }
        let result: Result<Option<String>, CellError> = match action {
            EditAction::Undo => cell.undo().map(|()| Some(tc(C::StatusUndone).to_owned())),
            EditAction::RevertAll => {
                cell.revert_all();
                Ok(Some(tc(C::StatusReverted).to_owned()))
            }
            EditAction::Speed(mv, speed) => cell.set_move_speed(mv, &speed).map(|()| None),
            EditAction::Zone(mv, zone) => cell.set_move_zone(mv, &zone).map(|()| None),
            EditAction::FrameUser(frame, pose) => cell.set_frame_user(frame, pose).map(|()| None),
            EditAction::ModuleText(module, text) => {
                cell.set_module_text(module, text).map(|()| None)
            }
            EditAction::UseConf(target, conf) => cell.set_target_conf(target, conf).map(|()| None),
            EditAction::AutoConf(list) => cell
                .set_target_confs(&list)
                .map(|n| Some(fill(tc(C::AutoWritten), &[&n]))),
            EditAction::RobotTo(_)
            | EditAction::OpenMove
            | EditAction::SnapHoles(_)
            | EditAction::ShowConf { .. }
            | EditAction::Menu(_)
            | EditAction::Calls(_)
            | EditAction::Path(_) => Ok(None),
        };
        self.status = match result {
            Ok(Some(message)) => message,
            Ok(None) => fill(
                tc(C::StatusEdited),
                &[&cell.edits().last().map_or("", String::as_str)],
            ),
            Err(e) => fill(tc(C::StatusEditFailed), &[&e]),
        };
        self.cell_ui.validate(&cell.build);
        self.cell_ui.text_loaded = None;
        self.cell_ui.move_fields_for = None;
        self.check_reach();
    }

    /// Rate every target's reach for the current revision (colors the 3D
    /// targets and the target list).
    pub(super) fn check_reach(&mut self) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        if self
            .cell_ui
            .reach
            .as_ref()
            .is_some_and(|(rev, _)| *rev == cell.revision())
        {
            return;
        }
        // An unmodeled robot has no reach to check; the panel says so.
        if let Ok(reach) = cell.preflight() {
            self.cell_ui.reach = Some((cell.revision(), reach));
        }
    }

    /// The Run tab's settings: from the robot's pose now.
    fn cell_run_settings(&self) -> RunSettings {
        RunSettings {
            entry: self.cell_ui.entry.clone(),
            start_joints: self
                .automation
                .state
                .robot
                .as_ref()
                .map_or([0.0; 6], |r| r.joints),
            speed_override: (self.cell_ui.speed_pct / 100.0).clamp(0.01, 1.0),
            warm_start: self.cell_ui.warm_start,
        }
    }

    /// Check the routines a run of the entry goes through, the way the
    /// robot moves (reach and configurations), for the Run tab.
    pub(super) fn make_run_check(&mut self) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let seed = self
            .automation
            .state
            .robot
            .as_ref()
            .map_or([0.0; 6], |r| r.joints);
        let entry = self.cell_ui.entry.clone();
        let routines = routines_of_run(&cell.build, &entry)
            .into_iter()
            .filter(|r| {
                cell.build
                    .routines
                    .get(*r)
                    .is_some_and(|x| !x.moves.is_empty())
            })
            .map(|r| {
                let name = cell.build.routines[r].name.clone();
                (
                    r,
                    name,
                    cell.auto_configure(r, &seed).map_err(|e| e.to_string()),
                )
            })
            .collect();
        self.cell_ui.run_check = Some(RunCheck {
            revision: cell.revision(),
            entry,
            routines,
        });
    }

    /// The Reach check button with a backup open: check the entry's
    /// routines now and show the Run tab.
    pub(super) fn cell_reach_check_now(&mut self) {
        self.make_run_check();
        self.cell_ui.tab = CellTab::Run;
        self.show_properties = true;
        if let Some(c) = &self.cell_ui.run_check {
            self.status = run_check_summary(c);
        }
    }

    /// Start a run of the chosen entry on another thread.
    pub(super) fn start_cell_run(&mut self) {
        if self.cell_ui.running.len() >= super::simman::MAX_JOBS {
            self.status = tc(C::StatusSimBusy).to_owned();
            return;
        }
        // The reach and configuration check goes with every run.
        self.make_run_check();
        let settings = self.cell_run_settings();
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let job = match cell.job(&settings) {
            Ok(job) => job,
            Err(e) => {
                self.status = fill(tc(C::StatusSimRefused), &[&e]);
                return;
            }
        };
        let (stop, progress) = (job.stop_flag(), job.progress());
        match std::thread::Builder::new()
            .name("openstation-cell-sim".to_owned())
            .spawn(move || job.run())
        {
            Ok(handle) => {
                self.cell_ui.running.push(RunningJob {
                    handle,
                    started: Instant::now(),
                    entry: settings.entry.clone(),
                    stop,
                    progress,
                });
                self.status = fill(tc(C::StatusSimStarted), &[&settings.entry]);
            }
            Err(e) => self.status = fill(tc(C::StatusSimRefused), &[&e]),
        }
    }

    /// Run the chosen entry now, on this thread (startup screenshots).
    pub(super) fn run_cell_now(&mut self) {
        self.make_run_check();
        let settings = self.cell_run_settings();
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        match cell.job(&settings) {
            Ok(job) => {
                let (report, insights) = job.run();
                self.accept_cell_run(report, insights, true);
            }
            Err(e) => self.status = fill(tc(C::StatusSimRefused), &[&e]),
        }
    }

    /// Collect finished background runs.
    pub(super) fn poll_cell_job(&mut self, ctx: &egui::Context) {
        self.reap_abandoned();
        if self.cell_ui.running.is_empty() {
            return;
        }
        let (done, going): (Vec<RunningJob>, Vec<RunningJob>) =
            std::mem::take(&mut self.cell_ui.running)
                .into_iter()
                .partition(|r| r.handle.is_finished());
        self.cell_ui.running = going;
        if !self.cell_ui.running.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        for run in done {
            match run.handle.join() {
                // A run computed while another plays waits in the list.
                Ok((report, insights)) => self.accept_cell_run(report, insights, false),
                Err(_) => self.status = tc(C::StatusSimCrashed).to_owned(),
            }
        }
    }

    fn accept_cell_run(&mut self, report: RunReport, insights: RunInsights, take_over: bool) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let st = &insights.stats;
        self.status = if insights.clean {
            fill(
                tc(C::StatusSimDone),
                &[
                    &insights.entry,
                    &format!("{:.1}", st.cycle_s),
                    &st.moves,
                    &format!("{:.2}", st.path_mm / 1000.0),
                    &format!("{:.2}", insights.wall_s),
                ],
            )
        } else {
            let message = report.error.as_ref().map_or("", |e| e.message.as_str());
            fill(
                tc(C::StatusSimFailed),
                &[
                    &insights.entry,
                    &cell.describe_at(insights.error_at),
                    &message,
                ],
            )
        };
        // Play a long program back fast enough to watch: about a minute.
        let rate = RATES
            .iter()
            .copied()
            .find(|r| st.cycle_s / r <= 60.0)
            .unwrap_or(RATES[RATES.len() - 1]);
        let label = fill(tc(C::RunLabel), &[&insights.entry]);
        self.install_run(
            label,
            Simulation {
                source: String::new(),
                diagnostics: Vec::new(),
                report,
            },
            Some(insights),
            rate,
            take_over,
        );
    }

    /// Select a target of the cell by name (the `--select` verification
    /// flag). False when there is no such target.
    pub(super) fn select_cell_target(&mut self, name: &str) -> bool {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return false;
        };
        let Some(t) = cell.build.target_by_name(name) else {
            return false;
        };
        self.cell_ui.apply_pick(&cell.build, Pick::Target(t));
        true
    }

    /// Pick a backup tree row as a plain click on it does (Tab while
    /// renaming in place).
    pub(super) fn pick_cell_row(&mut self, key: super::inline_rename::RowKey) {
        use super::inline_rename::RowKey;
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let pick = match key {
            RowKey::Sel(SelKey::CellTarget(t)) => Pick::Target(t),
            RowKey::Sel(SelKey::CellMove(m)) => Pick::Move(m),
            RowKey::Sel(SelKey::CellRoutine(r)) => Pick::Routine(r),
            RowKey::CellFrame(f) => Pick::Frame(f),
            RowKey::Sel(_) => return,
        };
        self.cell_ui.apply_pick(&cell.build, pick);
        if let RowKey::Sel(k) = key {
            self.tree_plain(k);
            self.automation.state.selected = None;
            self.last_cell_pick = self.cell_ui.pick_key();
        }
        self.focus = super::Focus::Cell;
    }

    /// While playing, keep the routine of the program pointer selected.
    pub(super) fn follow_pointer(&mut self) {
        if !self.cell_ui.follow || !self.playing {
            return;
        }
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        if let Some(routine) = cell
            .insights
            .as_ref()
            .and_then(|i| i.mark_at(self.play_t))
            .and_then(|m| m.routine)
            && self.cell_ui.sel.routine != Some(routine)
        {
            self.cell_ui.sel = Selection {
                routine: Some(routine),
                ..Selection::default()
            };
        }
    }
}

// ---------------------------------------------------------------------------
// Viewport: drawing and picking

impl OpenStationApp {
    /// Select the target or path under a click, respecting `selection_filter`.
    /// When `ctrl` is held, toggles the hit item in the multi-selection set.
    /// False when nothing of the cell is there (the station pick runs then).
    pub(super) fn pick_in_cell(&mut self, pixel: DVec2, size: DVec2, ctrl: bool) -> bool {
        let state = &self.automation.state;
        let Some(cell) = state.cell.as_ref() else {
            return false;
        };
        let filter = state.selection_filter;
        let build = &cell.build;
        let cu = &self.cell_ui;
        let camera = &state.camera;
        let mut best: Option<(f64, Pick)> = None;
        let offer = |best: &mut Option<(f64, Pick)>, d: f64, limit: f64, pick: Pick| {
            if d <= limit && best.is_none_or(|(bd, _)| d < bd) {
                *best = Some((d, pick));
            }
        };
        if filter.allows_targets() {
            for (i, t) in build.targets.iter().enumerate() {
                if !cu.show_targets
                    && cu.sel.target != Some(i)
                    && !state.selection.cell_targets.contains(&i)
                {
                    continue;
                }
                if let Some(w) = t.world
                    && let Some(px) = camera.project(w.translation, size)
                {
                    offer(
                        &mut best,
                        px.distance(pixel),
                        PICK_TARGET_PX,
                        Pick::Target(i),
                    );
                }
            }
        }
        if best.is_none() && filter.allows_paths() {
            for (i, m) in build.moves.iter().enumerate() {
                let shown = cu.show_all || cu.sel.routine.is_none_or(|r| r == m.routine);
                if !shown {
                    continue;
                }
                for w in m.points.windows(2) {
                    if let [a, b] = w
                        && let (Some(pa), Some(pb)) =
                            (camera.project(*a, size), camera.project(*b, size))
                    {
                        offer(
                            &mut best,
                            segment_distance(pixel, pa, pb),
                            PICK_PATH_PX,
                            Pick::Move(i),
                        );
                    }
                }
            }
        }
        let Some((_, pick)) = best else {
            return false;
        };
        if ctrl {
            match pick {
                Pick::Target(t) => {
                    self.automation.state.selection.toggle_cell_target(t);
                }
                Pick::Move(m) => {
                    self.automation.state.selection.toggle_cell_move(m);
                }
                _ => {}
            }
            self.apply_selection_sync();
            let s = self.automation.state.selection.summary();
            self.status = if s.is_empty() {
                tr(Text::StatusNothingSelected).to_owned()
            } else {
                fill(
                    crate::i18n::tw(crate::i18n::WorkText::StatusSelectedMulti),
                    &[&s],
                )
            };
            return true;
        }
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return false;
        };
        let build = &cell.build;
        self.cell_ui.apply_pick(build, pick);
        let (name, at) = match pick {
            Pick::Target(t) => build
                .targets
                .get(t)
                .map_or((String::new(), None), |x| (x.name.clone(), x.at)),
            Pick::Move(m) => build.moves.get(m).map_or((String::new(), None), |x| {
                (format!("{} {}", kind_word(x.kind), x.target_label), x.at)
            }),
            _ => (String::new(), None),
        };
        self.status = fill(tc(C::StatusPicked), &[&name, &cell.describe_at(at)]);
        match pick {
            Pick::Target(t) => self.automation.state.selection.set_single_cell_target(t),
            Pick::Move(m) => self.automation.state.selection.set_single_cell_move(m),
            _ => self.automation.state.selection.clear(),
        }
        self.focus = super::Focus::Cell;
        self.automation.state.selected = None;
        self.last_cell_pick = self.cell_ui.pick_key();
        true
    }

    /// The viewport's top-left overlay: virtual time and the program
    /// pointer while a run plays back (nothing before one).
    pub(super) fn cell_overlay(&self, ui: &egui::Ui, rect: egui::Rect) {
        let Some(cell) = self.automation.state.cell.as_ref() else {
            return;
        };
        let text = match (&cell.insights, &self.automation.last_sim) {
            (Some(ins), Some(sim)) => {
                let mut s = fill(
                    tc(C::OverlayRun),
                    &[
                        &format!("{:.1}", self.play_t),
                        &format!("{:.1}", sim.report.cycle_time_s),
                    ],
                );
                if let Some(mark) = ins.mark_at(self.play_t)
                    && let Some(at) = mark.at
                {
                    let code: String = cell.line_text(at).chars().take(OVERLAY_CHARS).collect();
                    s.push_str("   ");
                    s.push_str(&fill(
                        tc(C::PointerLine),
                        &[&cell.describe_at(Some(at)), &code],
                    ));
                }
                s
            }
            // Nothing over the view when no run plays: a backup's 3D view
            // looks as a station's (the status bar said what opened).
            _ => return,
        };
        let painter = ui.painter_at(rect);
        let galley = painter.layout_no_wrap(
            text,
            egui::FontId::monospace(13.0),
            egui::Color32::from_rgb(240, 240, 240),
        );
        let pos = rect.min + egui::vec2(12.0, 10.0);
        let bg = egui::Rect::from_min_size(
            pos - egui::vec2(6.0, 4.0),
            galley.size() + egui::vec2(12.0, 8.0),
        );
        painter.rect_filled(
            bg,
            egui::CornerRadius::same(4),
            egui::Color32::from_black_alpha(170),
        );
        painter.galley(pos, galley, egui::Color32::WHITE);
    }
}

/// Distance from `p` to the segment `a`–`b` (pixels).
fn segment_distance(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 <= f64::EPSILON {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// The cell's static geometry (work objects, paths, targets), cached until
/// the program, the selection or the reach check changes.
pub(super) fn push_cell_lines(cu: &mut CellUi, state: &AppState, out: &mut Vec<LineVertex>) {
    let Some(cell) = state.cell.as_ref() else {
        return;
    };
    let key = LinesKey {
        revision: cell.revision(),
        sel: cu.sel,
        reach: cu.reach.as_ref().map(|(r, _)| *r),
        show_all: cu.show_all,
        show_targets: cu.show_targets,
        multi_hash: state.selection.cell_fingerprint()
            ^ (cu.more_moves.len() as u64).rotate_left(7),
        look: crate::look::generation(),
    };
    if cu.lines_key != Some(key) {
        let mut lines = std::mem::take(&mut cu.lines);
        lines.clear();
        build_cell_lines(cell, cu, &state.selection, &mut lines);
        cu.lines = lines;
        cu.lines_key = Some(key);
    }
    out.extend_from_slice(&cu.lines);
}

fn build_cell_lines(
    cell: &ImportedCell,
    cu: &CellUi,
    multi: &crate::selection::SelectionSet,
    out: &mut Vec<LineVertex>,
) {
    let build = &cell.build;
    let sel = cu.sel;
    let selected_color = color_selected();
    for (i, f) in build.frames.iter().enumerate() {
        let pen = if sel.frame == Some(i) {
            Pen::Selected
        } else {
            Pen::Frame
        };
        geometry::push_triad(out, f.world, 200.0, pen);
    }
    for (i, m) in build.moves.iter().enumerate() {
        let in_routine = sel.routine.is_none_or(|r| r == m.routine);
        if !cu.show_all && !in_routine {
            continue;
        }
        let move_selected = sel.mv == Some(i)
            || cu.more_moves.contains(&i)
            || multi.cell_moves.contains(&i)
            || multi.cell_routines.contains(&m.routine);
        let (color, pen) = if move_selected {
            (selected_color, Pen::Selected)
        } else if in_routine {
            (kind_color(m.kind), Pen::Path)
        } else {
            (dim(kind_color(m.kind)), Pen::Path)
        };
        for w in m.points.windows(2) {
            if let [a, b] = w {
                geometry::push_segment(out, v3(*a), v3(*b), color, pen);
            }
        }
    }
    let revision = cell.revision();
    let target_color = crate::look::color(Role::Target);
    for (i, t) in build.targets.iter().enumerate() {
        let Some(w) = t.world else { continue };
        if sel.target == Some(i) || multi.cell_targets.contains(&i) {
            geometry::push_triad(out, w, 120.0, Pen::Selected);
            push_cross(out, w.translation, 25.0, selected_color, Pen::Selected);
            continue;
        }
        if !cu.show_targets {
            continue;
        }
        let color = cu.reach_of(revision, i).map_or(target_color, reach_color);
        push_cross(out, w.translation, 10.0, color, Pen::Target);
        // The tool's approach axis (target Z), toward the target.
        let z = w.rotation * DVec3::Z;
        geometry::push_segment(
            out,
            v3(w.translation - z * 40.0),
            v3(w.translation),
            COLOR_APPROACH,
            Pen::Marks,
        );
    }
}

/// Per-frame cell geometry: the move under the program pointer and the
/// active tool on the robot's flange.
pub(super) fn push_cell_live(state: &AppState, play_t: Option<f64>, out: &mut Vec<LineVertex>) {
    let Some(cell) = state.cell.as_ref() else {
        return;
    };
    let build = &cell.build;
    let pointer = play_t.and_then(|t| {
        cell.insights
            .as_ref()
            .and_then(|i| i.mark_at(t))
            .and_then(|m| m.mv)
            .and_then(|i| build.moves.get(i))
    });
    if let Some(mv) = pointer {
        let running = crate::look::color(Role::Tool);
        for w in mv.points.windows(2) {
            if let [a, b] = w {
                geometry::push_segment(out, v3(*a), v3(*b), running, Pen::Tool);
            }
        }
        if let Some(to) = mv.to {
            push_cross(out, to.translation, 20.0, running, Pen::Tool);
        }
    }
    let tool: Option<&CellTool> = pointer
        .and_then(|mv| {
            build
                .tools
                .iter()
                .find(|t| t.name.eq_ignore_ascii_case(&mv.tool))
        })
        .or_else(|| build.tools.iter().find(|t| t.robhold && t.data.is_some()));
    if let Some(tool) = tool.filter(|t| t.robhold)
        && let Some(robot) = &state.robot
        && let Some(flange) = robot.flange_world(&state.station)
    {
        let tcp = flange.compose(tool.tframe);
        geometry::push_segment(
            out,
            v3(flange.translation),
            v3(tcp.translation),
            crate::look::color(Role::Tool),
            Pen::Tool,
        );
        geometry::push_triad(out, tcp, 60.0, Pen::Frame);
    }
    push_hole_marks(&state.hole_matches(), out);
}

/// A card's first line: what kind of thing (small) and its name (large),
/// with an action on the right (Rename…). True when that was clicked.
fn card_title(ui: &mut egui::Ui, kind: &str, name: &str, action: Option<&str>) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(kind).small().weak());
        ui.label(egui::RichText::new(name).strong().size(16.0));
        if let Some(a) = action {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                clicked = ui.small_button(a).clicked();
            });
        }
    });
    ui.add_space(2.0);
    clicked
}

/// A property's name in a card's table.
fn prop_key(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text).small().weak());
}

/// Targets against CAD holes (per frame: parts move without the program
/// changing). A halo just outside the rim — green when the target is on
/// the centre, magenta when it is near it — and, for a near target, the
/// way to the centre plus a flag along the hole's axis, so sub-millimetre
/// offsets can be found from afar.
fn push_hole_marks(matches: &[HoleMatch], out: &mut Vec<LineVertex>) {
    const HALO_MM: f64 = 2.0;
    const LIFT_MM: f64 = 0.5;
    const FLAG_MM: f64 = 60.0;
    const SEGMENTS: u32 = 48;
    for m in matches {
        let color = match m.fit {
            HoleFit::OnCentre => COLOR_HOLE_ON,
            HoleFit::NearCentre => COLOR_HOLE_NEAR,
            HoleFit::OnRim => continue,
        };
        let c = &m.circle;
        let axis = c.axis.normalize_or_zero();
        let (u, w) = axis.any_orthonormal_pair();
        let r = c.radius + HALO_MM;
        // Half a millimetre off the face on both sides: the circle's axis
        // may point into the part or out of it, and a ring in the face
        // itself would flicker against it.
        for lift in [-LIFT_MM, LIFT_MM] {
            let at = |k: u32| {
                let a = std::f64::consts::TAU * f64::from(k) / f64::from(SEGMENTS);
                c.centre + axis * lift + (u * a.cos() + w * a.sin()) * r
            };
            for k in 0..SEGMENTS {
                geometry::push_segment(out, v3(at(k)), v3(at(k + 1)), color, Pen::Marks);
            }
        }
        if m.fit == HoleFit::NearCentre {
            geometry::push_segment(out, v3(m.point), v3(c.centre), color, Pen::Marks);
            // Through the hole both ways: the part hides the inner half.
            geometry::push_segment(
                out,
                v3(c.centre - axis * FLAG_MM),
                v3(c.centre + axis * FLAG_MM),
                color,
                Pen::Marks,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_arrival_one_quadrant_off_is_a_note_and_another_arm_a_warning() {
        let conf = |cf1, cf4, cf6, cfx| ConfData { cf1, cf4, cf6, cfx };
        let programmed = [0.0, -1.0, 0.0, 1.0];
        assert!(quadrants_only(conf(1, 0, -1, 1), programmed));
        assert!(quadrants_only(conf(0, -1, 0, 1), programmed));
        // Another arm configuration, or a quadrant two away: a warning.
        assert!(!quadrants_only(conf(0, -1, 0, 0), programmed));
        assert!(!quadrants_only(conf(2, -1, 0, 1), programmed));
        assert!(!quadrants_only(conf(0, -1, -2, 1), programmed));
        assert_eq!(
            conf_text(conf(-1, 0, 2, 5)),
            "[-1, 0, 2, 5]",
            "as RAPID writes it"
        );
    }
}
