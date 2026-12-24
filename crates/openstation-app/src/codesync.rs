//! Code → Station: make the station match the program's RAPID code.
//!
//! The reverse of Synchronize to RAPID ([`AppState::sync_to_rapid`]). The
//! program's code — the module the virtual controller runs, edited in the
//! Code tab — is built by the toolchain that builds an opened backup
//! ([`imported::build_texts`]: parsed and checked for the program's
//! RobotWare, lowered, outlined and placed in world coordinates), and the
//! station takes from it, as one undo step:
//!
//! - every fixed work object (a `wobjdata` the robot does not hold, with a
//!   programmed user frame) as the station work object of that name at
//!   `uframe ∘ oframe` — the frame Synchronize to RAPID writes as `uframe`
//!   with an identity `oframe`;
//! - every `robtarget` whose value is known before the program runs, in
//!   the work object of its first use, at the written pose;
//! - the tool most moves use as the robot's tool (`tool0`: none), with the
//!   mass and centre of gravity its `tload` writes;
//! - every procedure without parameters except `main` as a path of its
//!   `MoveJ`, `MoveL` and `MoveC` to declared targets and its calls of the
//!   other paths, in written order. The paths `main` calls are called from
//!   `main`, in its order; when `main` moves the robot itself (or calls a
//!   path twice) its moves and calls become a path of their own that
//!   `main` calls;
//! - the configurations the code writes, pinned where the program walk
//!   would write another one ([`Program::confs`]), so Synchronize to RAPID
//!   writes them back the same.
//!
//! What a station program cannot hold — I/O, waits, computed targets
//! (`Offs(…)`), `MoveAbsJ`, calls of routines that are not paths, `IF` and
//! loops — stays in the code and is named in the report
//! ([`CodeSync::notes`]). Speed and zone data the code declares itself
//! are taken as the nearest predefined data (by TCP speed, by zone radius,
//! both read from the controller's own predefined table) and named too.

use crate::i18n::{WorkText as W, tw};
use crate::imported::{self, CellBuild, CellMove, CellRoutine, CellStep, FrameRef};
use crate::journal::Step;
use crate::paths::fill;
use crate::program::{self, MoveKind, PathStep, Program, ProgramPath, ProgramRow};
use crate::robot::ToolDef;
use crate::state::AppState;
use crate::workflow::RapidCode;
use glam::DVec3;
use kine::ik::ConfData;
use program_ir::ir::MotionKind;
use rapid_core::diag::Severity;
use rapid_core::target::Target;
use station_model::scene::{ObjectId, ObjectKind, Pose, TargetId};
use std::collections::BTreeMap;
use virtual_controller::{sysdata, value};

/// What Code → Station changed, and what stays in the code only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeSync {
    /// Something in the station changed (one undo step was recorded).
    pub changed: bool,
    /// Paths of the station program now.
    pub paths: usize,
    /// Moves in them.
    pub moves: usize,
    /// Paths the station had that the code does not have.
    pub paths_removed: Vec<String>,
    /// Targets added.
    pub targets_added: usize,
    /// Targets moved or put in another work object.
    pub targets_changed: usize,
    /// Work objects added.
    pub frames_added: usize,
    /// Work objects moved.
    pub frames_moved: usize,
    /// The robot's new tool, when it changed (`tool0`: taken off).
    pub tool: Option<String>,
    /// Configurations kept as the code writes them (pinned).
    pub pinned: usize,
    /// What stays in the code only, one sentence each.
    pub notes: Vec<String>,
}

impl CodeSync {
    /// One line for the status bar.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut s = if self.changed {
            fill(
                tw(W::CodeSyncDone),
                &[
                    &self.paths,
                    &self.moves,
                    &self.targets_added,
                    &self.targets_changed,
                    &self.frames_added,
                    &self.frames_moved,
                ],
            )
        } else {
            tw(W::CodeSyncUnchanged).to_owned()
        };
        if let Some(tool) = &self.tool {
            s.push_str(&fill(tw(W::CodeSyncTool), &[tool]));
        }
        if self.pinned > 0 {
            s.push_str(&fill(tw(W::CodeSyncPinned), &[&self.pinned]));
        }
        if !self.paths_removed.is_empty() {
            s.push_str(&fill(
                tw(W::CodeSyncRemoved),
                &[&self.paths_removed.join(", ")],
            ));
        }
        if !self.notes.is_empty() {
            s.push_str(&fill(tw(W::CodeSyncNotes), &[&self.notes.len()]));
        }
        s
    }
}

/// The speed a move gets when its speed data is computed and its value is
/// not known before the program runs (the speed Teach gives new moves).
const FALLBACK_SPEED: &str = "v200";

impl AppState {
    /// Code → Station on the program's own code (the Code tab's text).
    ///
    /// # Errors
    /// A sentence when there is no code yet, no robot, or the code does not
    /// build; nothing changes then.
    pub fn sync_from_rapid(&mut self) -> Result<CodeSync, String> {
        let text = self
            .rapid
            .as_ref()
            .map(|c| c.text.clone())
            .ok_or_else(|| tw(W::CodeSyncNoCode).to_owned())?;
        self.sync_from_code(&text)
    }

    /// Make the station match `text`, a RAPID module, as one undo step;
    /// the text becomes the program's code, in sync with the station.
    ///
    /// # Errors
    /// A sentence when the station has no robot or the code does not
    /// build; nothing changes then.
    pub fn sync_from_code(&mut self, text: &str) -> Result<CodeSync, String> {
        let Some(robot) = self.robot.as_ref() else {
            return Err(tw(W::CodeSyncNoRobot).to_owned());
        };
        let module_name = module_name_of(text).unwrap_or_else(|| self.program.module_name.clone());
        let rw = Target::parse(&self.program.robotware).ok();
        let build = imported::build_texts(
            &[(format!("{module_name}.mod"), text.to_owned())],
            rw.as_ref(),
            &robot.model,
        );
        if build.errors() > 0 || build.module.is_none() {
            return Err(build_failure(&build));
        }
        let mut report = CodeSync::default();
        let mut undo: Vec<Step> = Vec::new();
        if let Err(e) = self.take_code(&build, &module_name, &mut report, &mut undo) {
            // All or nothing.
            for step in undo.into_iter().rev() {
                let _ = self.apply_step(step);
            }
            return Err(e);
        }
        report.paths = self.program.paths.len();
        report.moves = self.program.all_rows().count();
        report.changed = !undo.is_empty();
        if report.changed {
            undo.reverse();
            self.journal.record(
                Step::Batch(undo),
                tw(W::JournalCodeToStation).to_owned(),
                None,
            );
        }
        // The code stays as written, in sync with the station now.
        let generated = program::generate_source(&self.station, self.robot.as_ref(), &self.program)
            .unwrap_or_default();
        if !same_code(&generated, text, rw.as_ref()) {
            report.notes.push(tw(W::CodeSyncMore).to_owned());
        }
        self.rapid = Some(RapidCode {
            text: text.to_owned(),
            synced_from: generated,
            station_from: Some(text.to_owned()),
        });
        Ok(report)
    }

    /// Work objects, targets, the tool and the program from the build; each
    /// change made pushes the step that takes it back.
    fn take_code(
        &mut self,
        build: &CellBuild,
        module_name: &str,
        report: &mut CodeSync,
        undo: &mut Vec<Step>,
    ) -> Result<(), String> {
        let frame_ids = self.take_frames(build, report, undo)?;
        let target_ids = self.take_targets(build, &frame_ids, report, undo)?;

        // Paths: every procedure without parameters except main.
        let routines = &build.routines;
        let main = routines
            .iter()
            .position(|r| r.name.eq_ignore_ascii_case("main"));
        let mut path_routines = Vec::new();
        for (i, r) in routines.iter().enumerate() {
            if Some(i) == main {
                continue;
            }
            if r.runnable {
                path_routines.push(i);
            } else {
                report.notes.push(fill(tw(W::CodeSyncNotPath), &[&r.name]));
            }
        }
        let frames_of: BTreeMap<TargetId, Option<ObjectId>> = self
            .station
            .targets()
            .iter()
            .map(|t| (t.id, t.frame))
            .collect();
        let mut taking = Taking {
            build,
            targets: &target_ids,
            frames_of: &frames_of,
            path_names: path_routines
                .iter()
                .filter_map(|&i| routines.get(i).map(|r| r.name.clone()))
                .collect(),
            speeds: BTreeMap::new(),
            declared: BTreeMap::new(),
            zones: BTreeMap::new(),
            tools: BTreeMap::new(),
            notes: Vec::new(),
        };
        let mut paths: Vec<ProgramPath> = Vec::new();
        for &ri in &path_routines {
            let Some(r) = routines.get(ri) else { continue };
            let mut path = ProgramPath::new(r.name.clone());
            path.set_steps(taking.steps(r));
            path.in_main = false;
            paths.push(path);
        }

        // main: which paths it calls, in what order — or, when it moves the
        // robot itself or calls a path twice, a path of its own.
        let mut ordered: Vec<ProgramPath> = Vec::new();
        if let Some(r) = main.and_then(|i| routines.get(i)) {
            let steps = taking.steps(r);
            let mut called: Vec<String> = Vec::new();
            let calls_only = steps.iter().all(|s| match s {
                PathStep::Call(name) => {
                    let first = !called.iter().any(|c| c.eq_ignore_ascii_case(name));
                    called.push(name.clone());
                    first
                }
                PathStep::Move(_) | PathStep::Instr(_) => false,
            });
            if calls_only {
                for name in &called {
                    if let Some(at) = paths.iter().position(|p| p.name.eq_ignore_ascii_case(name)) {
                        let mut p = paths.remove(at);
                        p.in_main = true;
                        ordered.push(p);
                    }
                }
            } else {
                let name = self.main_path_name(build);
                let mut p = ProgramPath::new(name.clone());
                p.set_steps(steps);
                ordered.push(p);
                report.notes.push(fill(tw(W::CodeSyncMainPath), &[&name]));
            }
        }
        ordered.append(&mut paths);
        report.notes.append(&mut taking.notes);
        for (written, used) in &taking.speeds {
            report
                .notes
                .push(fill(tw(W::CodeSyncSpeed), &[written, used]));
        }
        for (written, used) in &taking.zones {
            report
                .notes
                .push(fill(tw(W::CodeSyncZone), &[written, used]));
        }

        // The tool most moves use.
        self.take_tool(build, &taking.tools, report, undo)?;

        // The program; the code's configurations pinned where the walk
        // would write others.
        let mut program = Program {
            module_name: module_name.to_owned(),
            robotware: self.program.robotware.clone(),
            paths: ordered,
            confs: self.program.confs.clone(),
            // The speeds the code declares that its taken moves use.
            speeds: std::mem::take(&mut taking.declared)
                .into_iter()
                .map(|(name, tenths)| (name, program::SpeedDef::tcp(tenths)))
                .collect(),
            // Which text runs is the user's choice; taking the code into
            // the station does not change it.
            runs: self.program.runs,
            // The paths as taken: a generated main, the generator's order.
            main: program::MainDef::Generated,
            doc: program::ModuleDoc::default(),
        };
        program
            .confs
            .retain(|id, _| !target_ids.values().any(|t| t == id));
        if let Some(chain) = program.call_cycle() {
            return Err(program::ProgramError::RecursiveCall(chain).to_string());
        }
        report.paths_removed = self
            .program
            .paths
            .iter()
            .filter(|old| program.path_index(&old.name).is_none())
            .map(|old| old.name.clone())
            .collect();
        let before = std::mem::replace(&mut self.program, program);
        report.pinned = self.pin_code_confs(build, &target_ids);
        if self.program != before {
            undo.push(Step::Program(Box::new(before)));
        }
        Ok(())
    }

    /// Fixed work objects: matched by name, moved or added.
    fn take_frames(
        &mut self,
        build: &CellBuild,
        report: &mut CodeSync,
        undo: &mut Vec<Step>,
    ) -> Result<BTreeMap<usize, ObjectId>, String> {
        let mut ids = BTreeMap::new();
        for (i, f) in build.frames.iter().enumerate() {
            if f.robhold {
                report
                    .notes
                    .push(fill(tw(W::CodeSyncFrameHeld), &[&f.name]));
                continue;
            }
            if !f.ufprog {
                report
                    .notes
                    .push(fill(tw(W::CodeSyncFrameMoving), &[&f.name]));
                continue;
            }
            let existing = self
                .station
                .objects()
                .iter()
                .find(|o| o.kind == ObjectKind::WorkObject && o.name.eq_ignore_ascii_case(&f.name))
                .map(|o| (o.id, o.parent));
            match existing {
                Some((id, parent)) => {
                    let now = self.station.world_pose(id).unwrap_or(Pose::IDENTITY);
                    if !same_pose(now, f.world) {
                        let local = match parent.and_then(|p| self.station.world_pose(p)) {
                            Some(pw) => pw.inverse().compose(f.world),
                            None => f.world,
                        };
                        undo.push(self.apply_step(Step::ObjectPose { id, pose: local })?);
                        report.frames_moved += 1;
                    }
                    ids.insert(i, id);
                }
                None => {
                    let id = self
                        .station
                        .add_object(f.name.clone(), ObjectKind::WorkObject, f.world, None)
                        .map_err(|e| e.to_string())?;
                    undo.push(Step::RemoveObject(id));
                    report.frames_added += 1;
                    ids.insert(i, id);
                }
            }
        }
        Ok(ids)
    }

    /// Targets: matched by name, moved (or put in their work object) or
    /// added.
    fn take_targets(
        &mut self,
        build: &CellBuild,
        frame_ids: &BTreeMap<usize, ObjectId>,
        report: &mut CodeSync,
        undo: &mut Vec<Step>,
    ) -> Result<BTreeMap<usize, TargetId>, String> {
        let mut ids = BTreeMap::new();
        for (i, t) in build.targets.iter().enumerate() {
            let existing = self
                .station
                .targets()
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(&t.name))
                .map(|s| (s.id, s.frame, s.pose));
            let frame = match &t.frame {
                // Unused in the code: no move says which work object its
                // values are in; a station target keeps its own.
                FrameRef::World if t.uses == 0 => existing.and_then(|(_, f, _)| f),
                FrameRef::World => None,
                FrameRef::Frame(fi) => match frame_ids.get(fi) {
                    Some(id) => Some(*id),
                    None => {
                        report
                            .notes
                            .push(fill(tw(W::CodeSyncTargetUnplaced), &[&t.name]));
                        continue;
                    }
                },
                FrameRef::Unresolved(_) => {
                    report
                        .notes
                        .push(fill(tw(W::CodeSyncTargetUnplaced), &[&t.name]));
                    continue;
                }
            };
            if t.mixed_frames {
                let kept = frame
                    .and_then(|f| self.station.object(f))
                    .map_or_else(|| "wobj0".to_owned(), |o| o.name.clone());
                report
                    .notes
                    .push(fill(tw(W::CodeSyncMixedFrames), &[&t.name, &kept]));
            }
            match existing {
                Some((id, f0, p0)) => {
                    if f0 != frame || !same_pose(p0, t.local) {
                        undo.push(self.apply_step(Step::TargetFrame {
                            id,
                            frame,
                            pose: t.local,
                        })?);
                        report.targets_changed += 1;
                    }
                    ids.insert(i, id);
                }
                None => {
                    let id = self.station.add_target(t.name.clone(), t.local, frame);
                    undo.push(Step::RemoveTarget(id));
                    report.targets_added += 1;
                    ids.insert(i, id);
                }
            }
        }
        Ok(ids)
    }

    /// The robot's tool: the one most moves use.
    fn take_tool(
        &mut self,
        build: &CellBuild,
        used: &BTreeMap<String, (String, usize)>,
        report: &mut CodeSync,
        undo: &mut Vec<Step>,
    ) -> Result<(), String> {
        let Some((written, count)) = used
            .values()
            .max_by_key(|(_, n)| *n)
            .map(|(w, n)| (w.clone(), *n))
        else {
            return Ok(());
        };
        let total: usize = used.values().map(|(_, n)| n).sum();
        let current = self.robot.as_ref().and_then(|r| r.tool.clone());
        let want: Option<ToolDef> = if written.eq_ignore_ascii_case("tool0") {
            None
        } else {
            let Some(ct) = build
                .tools
                .iter()
                .find(|t| t.name.eq_ignore_ascii_case(&written))
            else {
                return Ok(());
            };
            if !ct.robhold {
                report
                    .notes
                    .push(fill(tw(W::CodeSyncToolStationary), &[&ct.name]));
                return Ok(());
            }
            let fallback = current.clone().unwrap_or_default();
            let (mass_kg, cog) =
                tool_load(build, ct.data).unwrap_or((fallback.mass_kg, fallback.cog));
            let tool = ToolDef {
                name: ct.name.clone(),
                tframe: ct.tframe,
                mass_kg,
                cog,
            };
            if let Some(why) = tool.problem() {
                report
                    .notes
                    .push(fill(tw(W::CodeSyncToolRefused), &[&ct.name, &why]));
                return Ok(());
            }
            Some(tool)
        };
        let shown = want
            .as_ref()
            .map_or("tool0", |t| t.name.as_str())
            .to_owned();
        if total > count {
            report
                .notes
                .push(fill(tw(W::CodeSyncOtherTools), &[&(total - count), &shown]));
        }
        let same =
            current.as_ref().map(ToolDef::rapid_decl) == want.as_ref().map(ToolDef::rapid_decl);
        if !same {
            undo.push(self.apply_step(Step::RobotTool(want.map(Box::new)))?);
            report.tool = Some(shown);
        }
        Ok(())
    }

    /// Pin the code's configuration on every target the program moves to
    /// where Synchronize to RAPID would write another one. A pin changes
    /// how the robot arrives after it, so this runs again until nothing
    /// more differs.
    fn pin_code_confs(&mut self, build: &CellBuild, ids: &BTreeMap<usize, TargetId>) -> usize {
        let wanted: Vec<(TargetId, ConfData)> = ids
            .iter()
            .filter(|(_, id)| self.program.rows_using(**id) > 0)
            .filter_map(|(ci, id)| {
                build
                    .targets
                    .get(*ci)
                    .and_then(|t| imported::conf_of(t.robconf))
                    .map(|c| (*id, c))
            })
            .collect();
        let mut pinned = 0;
        for _ in 0..=wanted.len() {
            let written =
                program::written_target_confs(&self.station, self.robot.as_ref(), &self.program);
            let mut more = false;
            for (id, conf) in &wanted {
                let code = [conf.cf1, conf.cf4, conf.cf6, conf.cfx];
                if written.get(id) != Some(&code) && self.program.confs.get(id) != Some(conf) {
                    self.program.confs.insert(*id, *conf);
                    pinned += 1;
                    more = true;
                }
            }
            if !more {
                break;
            }
        }
        pinned
    }

    /// A path name for `main`'s own moves: `MainPath`, `MainPath_2`, …
    /// that nothing in the code or the station uses.
    fn main_path_name(&self, build: &CellBuild) -> String {
        let taken = |n: &str| {
            build
                .routines
                .iter()
                .any(|r| r.name.eq_ignore_ascii_case(n))
                || build
                    .outline
                    .data
                    .iter()
                    .any(|d| d.name.display.eq_ignore_ascii_case(n))
                || self.name_in_use(n)
        };
        (1u32..)
            .map(|k| {
                if k == 1 {
                    "MainPath".to_owned()
                } else {
                    format!("MainPath_{k}")
                }
            })
            .find(|n| !taken(n))
            .unwrap_or_else(|| "MainPath".to_owned())
    }
}

/// Turning one build's routines into path steps.
struct Taking<'a> {
    build: &'a CellBuild,
    /// Code target (index into the build's targets) → station target.
    targets: &'a BTreeMap<usize, TargetId>,
    /// Each station target's work object.
    frames_of: &'a BTreeMap<TargetId, Option<ObjectId>>,
    /// The procedures that become paths.
    path_names: Vec<String>,
    /// Speed data computed in the code → the predefined speed written.
    speeds: BTreeMap<String, String>,
    /// Speed data the code declares with a known value (name → tenths of
    /// mm/s): kept as the program's own speeds.
    declared: BTreeMap<String, u32>,
    /// Zone data declared in the code → the predefined zone written.
    zones: BTreeMap<String, String>,
    /// Tools the taken moves use: lower-case name → (as written, moves).
    tools: BTreeMap<String, (String, usize)>,
    /// What stays in the code only.
    notes: Vec<String>,
}

impl Taking<'_> {
    /// A routine's moves and path calls, in written order.
    fn steps(&mut self, r: &CellRoutine) -> Vec<PathStep> {
        let mut out = Vec::new();
        let (mut computed, mut absolute, mut circles, mut calls) = (0usize, 0usize, 0usize, 0usize);
        for step in &r.order {
            match step {
                CellStep::Move(mi) => {
                    let Some(mv) = self.build.moves.get(*mi) else {
                        continue;
                    };
                    match self.row(mv) {
                        Ok(row) => out.push(PathStep::Move(row)),
                        Err(Skip::Computed) => computed += 1,
                        Err(Skip::Absolute) => absolute += 1,
                        Err(Skip::CircleFrames) => circles += 1,
                    }
                }
                CellStep::Call(name) => {
                    match self
                        .path_names
                        .iter()
                        .find(|n| n.eq_ignore_ascii_case(name))
                    {
                        Some(n) => out.push(PathStep::Call(n.clone())),
                        None => calls += 1,
                    }
                }
            }
        }
        let name = &r.name;
        if computed > 0 {
            self.notes
                .push(fill(tw(W::CodeSyncComputed), &[name, &computed]));
        }
        if absolute > 0 {
            self.notes
                .push(fill(tw(W::CodeSyncAbsJ), &[name, &absolute]));
        }
        if circles > 0 {
            self.notes
                .push(fill(tw(W::CodeSyncCircleFrames), &[name, &circles]));
        }
        if calls > 0 {
            self.notes
                .push(fill(tw(W::CodeSyncOtherCalls), &[name, &calls]));
        }
        if r.has_branches {
            self.notes.push(fill(tw(W::CodeSyncBranches), &[name]));
        }
        out
    }

    /// One move as a program row.
    fn row(&mut self, mv: &CellMove) -> Result<ProgramRow, Skip> {
        let station = |i: Option<usize>| i.and_then(|i| self.targets.get(&i)).copied();
        let to = match mv.kind {
            MotionKind::JointAbsolute => return Err(Skip::Absolute),
            _ => station(mv.target).ok_or(Skip::Computed)?,
        };
        let kind = match mv.kind {
            MotionKind::Joint => MoveKind::Joint,
            MotionKind::Linear => MoveKind::Linear,
            MotionKind::Circular => {
                let via = station(mv.via).ok_or(Skip::Computed)?;
                // A MoveC writes one \WObj for both points.
                if self.frames_of.get(&via) != self.frames_of.get(&to) {
                    return Err(Skip::CircleFrames);
                }
                MoveKind::Circular { via }
            }
            MotionKind::JointAbsolute => return Err(Skip::Absolute),
        };
        let speed = self.speed(mv);
        let zone = self.zone(&mv.zone);
        self.tools
            .entry(mv.tool.to_ascii_lowercase())
            .or_insert_with(|| (mv.tool.clone(), 0))
            .1 += 1;
        Ok(ProgramRow::new(to, kind, &speed, &zone))
    }

    /// The speed written for a move: its own when predefined, else the
    /// predefined one nearest its TCP speed.
    fn speed(&mut self, mv: &CellMove) -> String {
        if let Some(name) = predefined(&mv.speed, "speeddata", &program::SPEEDS) {
            return name;
        }
        // A speed the code declares, with its value known: the station
        // declares it the same (`Program::speeds`).
        if let Some(s) = mv.speed_data
            && program::check_ident(&mv.speed).is_ok()
            && s.v_tcp.is_finite()
            && s.v_tcp > 0.0
            && s.v_tcp * 10.0 < f64::from(u32::MAX)
        {
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "checked positive and in range"
            )]
            let tenths = (s.v_tcp * 10.0).round() as u32;
            self.declared.insert(mv.speed.clone(), tenths.max(1));
            return mv.speed.clone();
        }
        let pick = mv
            .speed_data
            .map_or_else(|| FALLBACK_SPEED.to_owned(), |s| nearest_speed(s.v_tcp));
        self.speeds
            .entry(mv.speed.clone())
            .or_insert_with(|| pick.clone());
        pick
    }

    /// The zone written for a move: its own when predefined, else the
    /// predefined one nearest the declared radius (`fine` for a stop
    /// point or a value not known before the program runs).
    fn zone(&mut self, written: &str) -> String {
        if let Some(name) = predefined(written, "zonedata", &program::ZONES) {
            return name;
        }
        let declared = self
            .build
            .outline
            .data
            .iter()
            .find(|d| d.type_name == "zonedata" && d.name.display.eq_ignore_ascii_case(written))
            .and_then(|d| d.value.as_ref())
            .and_then(|v| value::decode_zonedata(v).ok());
        let pick = match declared {
            Some(z) if !z.fine => nearest_zone(z.pzone_tcp),
            _ => "fine".to_owned(),
        };
        self.zones
            .entry(written.to_owned())
            .or_insert_with(|| pick.clone());
        pick
    }
}

/// Why a move is not taken into a path.
enum Skip {
    /// Its target (or circle point) is computed or not declared.
    Computed,
    /// A `MoveAbsJ`.
    Absolute,
    /// A `MoveC` whose two points are in different work objects.
    CircleFrames,
}

/// `written` when it is predefined data of `type_name` (spelled as the
/// panel's list spells it, when it is in `list`).
fn predefined(written: &str, type_name: &str, list: &[&str]) -> Option<String> {
    let lower = written.to_ascii_lowercase();
    (sysdata::type_of(&lower) == Some(type_name)).then(|| {
        list.iter()
            .find(|s| s.eq_ignore_ascii_case(&lower))
            .map_or_else(|| written.to_owned(), |s| (*s).to_owned())
    })
}

/// The predefined speed (of [`program::SPEEDS`]) nearest a TCP speed; the
/// slower one on a tie.
fn nearest_speed(v_tcp: f64) -> String {
    let mut best: Option<(&str, f64)> = None;
    for name in program::SPEEDS {
        let Some(v) = sysdata::lookup(name)
            .and_then(|d| value::decode_speeddata(&d).ok())
            .map(|s| s.v_tcp)
        else {
            continue;
        };
        let d = (v - v_tcp).abs();
        if best.is_none_or(|(_, b)| d < b) {
            best = Some((name, d));
        }
    }
    best.map_or_else(|| FALLBACK_SPEED.to_owned(), |(n, _)| n.to_owned())
}

/// The predefined fly-by zone (of [`program::ZONES`]) nearest a TCP zone
/// radius; the smaller one on a tie.
fn nearest_zone(radius: f64) -> String {
    let mut best: Option<(&str, f64)> = None;
    for name in program::ZONES {
        let Some(z) = sysdata::lookup(name).and_then(|d| value::decode_zonedata(&d).ok()) else {
            continue;
        };
        if z.fine {
            continue;
        }
        let d = (z.pzone_tcp - radius).abs();
        if best.is_none_or(|(_, b)| d < b) {
            best = Some((name, d));
        }
    }
    best.map_or_else(|| "fine".to_owned(), |(n, _)| n.to_owned())
}

/// A tool's mass and centre of gravity from its `tload` (`[mass, [x, y,
/// z], …]`, the layout [`ToolDef::rapid_decl`] writes).
fn tool_load(build: &CellBuild, data: Option<usize>) -> Option<(f64, DVec3)> {
    let d = build.outline.data.iter().find(|d| Some(d.index) == data)?;
    let items = d.value.as_ref()?.as_aggregate().ok()?;
    let load = items.get(2)?.as_aggregate().ok()?;
    let mass = load.first()?.as_num().ok()?;
    let cog = load.get(1)?.as_aggregate().ok()?;
    let n = |i: usize| cog.get(i).and_then(|v| v.as_num().ok());
    Some((mass, DVec3::new(n(0)?, n(1)?, n(2)?)))
}

/// The module's name, from its `MODULE` line.
fn module_name_of(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        if !words.next()?.eq_ignore_ascii_case("MODULE") {
            return None;
        }
        let name: String = words
            .next()?
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        (!name.is_empty()).then_some(name)
    })
}

/// Two poses that RAPID writes the same (positions and orientations to
/// the six decimals Synchronize to RAPID writes; `q` and `-q` are one
/// orientation).
fn same_pose(a: Pose, b: Pose) -> bool {
    program::fmt_pos(a.translation) == program::fmt_pos(b.translation)
        && (program::fmt_orient(a.rotation) == program::fmt_orient(b.rotation)
            || program::fmt_orient(a.rotation) == program::fmt_orient(-b.rotation))
}

/// Two module texts that differ at most in layout (both formatted the
/// same way).
fn same_code(a: &str, b: &str, target: Option<&Target>) -> bool {
    let format = |t: &str| match target {
        Some(rw) => rapid_core::format::format_source_for(t, rw),
        None => rapid_core::format::format_source(t),
    };
    a == b || format(a).trim() == format(b).trim()
}

/// Why the code cannot be taken: the first error and where.
fn build_failure(build: &CellBuild) -> String {
    let first = build
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error);
    let line = first.and_then(|d| d.at).map_or(1, |a| a.line);
    let message = first.map_or_else(String::new, |d| d.message.clone());
    fill(
        tw(W::CodeSyncBuildFails),
        &[&build.errors().max(1), &line, &message],
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::workflow::RapidStatus;

    fn synced() -> AppState {
        let mut state = AppState::demo();
        state.sync_to_rapid().unwrap();
        state
    }

    fn code(state: &AppState) -> String {
        state.rapid.as_ref().unwrap().text.clone()
    }

    #[test]
    fn the_stations_own_code_changes_nothing() {
        let mut state = synced();
        let before = state.program.clone();
        let targets = state.station.targets().to_vec();
        let undo = state.journal.undo_len();
        let report = state.sync_from_rapid().unwrap();
        assert!(!report.changed, "{report:#?}");
        assert_eq!(report.pinned, 0, "{report:#?}");
        assert!(report.notes.is_empty(), "{report:#?}");
        assert_eq!(state.program, before);
        assert_eq!(state.station.targets(), &targets[..]);
        assert_eq!(state.journal.undo_len(), undo);
        assert_eq!(state.rapid_status(), RapidStatus::InSync);
    }

    #[test]
    fn edited_code_moves_targets_adds_paths_and_undoes_in_one_step() {
        let mut state = synced();
        let text = code(&state);
        let old_path = state.program.paths[0].name.clone();
        let t10 = state
            .station
            .targets()
            .iter()
            .find(|t| t.name == "Target_10")
            .map(|t| (t.id, t.pose))
            .unwrap();
        // Move Target_10 in the code, add a target and a path main calls.
        let line = text
            .lines()
            .find(|l| l.contains("robtarget Target_10 :="))
            .unwrap()
            .to_owned();
        let moved = line.replacen("[50, 50, 0]", "[60, 55, 5]", 1);
        assert_ne!(line, moved, "{line}");
        let mut edited = text.replacen(&line, &moved, 1);
        let new_target =
            moved
                .replacen("Target_10", "Target_99", 1)
                .replacen("[60, 55, 5]", "[120, 80, 0]", 1);
        edited = edited.replacen(&moved, &format!("{moved}\n{new_target}"), 1);
        edited = edited.replacen("    ENDPROC\n", "        Extra;\n    ENDPROC\n", 1);
        let wobj = state
            .station
            .targets()
            .iter()
            .find(|t| t.name == "Target_10")
            .and_then(|t| t.frame)
            .and_then(|f| state.station.object(f))
            .map(|o| o.name.clone())
            .unwrap();
        edited = edited.replacen(
            "ENDMODULE",
            &format!(
                "\n    PROC Extra()\n        MoveL Target_99, v100, z1, tTool \\WObj:={wobj};\n        MoveL Target_10, v100, fine, tTool \\WObj:={wobj};\n    ENDPROC\nENDMODULE"
            ),
            1,
        );
        let tool = state
            .robot
            .as_ref()
            .and_then(|r| r.tool.as_ref())
            .map_or("tool0".to_owned(), |t| t.name.clone());
        let edited = edited.replace("tTool", &tool);
        let report = state.sync_from_code(&edited).unwrap();
        assert!(report.changed, "{report:#?}");
        assert_eq!(report.targets_added, 1, "{report:#?}");
        assert_eq!(report.targets_changed, 1, "{report:#?}");
        // Target_10 moved in its work object.
        let now = state
            .station
            .targets()
            .iter()
            .find(|t| t.id == t10.0)
            .unwrap();
        assert!((now.pose.translation - DVec3::new(60.0, 55.0, 5.0)).length() < 1e-9);
        // Extra is a path main calls after the first one; the new target
        // is in the same work object.
        let extra = state.program.path_index("Extra").unwrap();
        assert!(state.program.paths[extra].in_main);
        assert!(state.program.path_index(&old_path).unwrap() < extra);
        assert_eq!(state.program.paths[extra].rows.len(), 2);
        let t99 = state
            .station
            .targets()
            .iter()
            .find(|t| t.name == "Target_99")
            .unwrap();
        assert_eq!(t99.frame, now.frame);
        // The station writes the code back with the change.
        let again =
            program::generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap();
        assert!(again.contains("PROC Extra()"), "{again}");
        assert!(again.contains("CONST robtarget Target_99"), "{again}");
        assert_eq!(state.rapid_status(), RapidStatus::InSync);
        // One undo step takes it all back.
        state.undo().unwrap();
        assert!(state.program.path_index("Extra").is_none());
        assert!(
            state
                .station
                .targets()
                .iter()
                .all(|t| t.name != "Target_99")
        );
        let back = state
            .station
            .targets()
            .iter()
            .find(|t| t.id == t10.0)
            .unwrap();
        assert_eq!(back.pose, t10.1);
        // And redo puts it back.
        state.redo().unwrap();
        assert!(state.program.path_index("Extra").is_some());
        assert!(
            state
                .station
                .targets()
                .iter()
                .any(|t| t.name == "Target_99")
        );
    }

    #[test]
    fn code_that_does_not_build_changes_nothing() {
        let mut state = synced();
        let before = state.program.clone();
        let broken = code(&state).replacen("ENDPROC", "ENDPRC", 1);
        let err = state.sync_from_code(&broken).unwrap_err();
        assert!(err.contains("line"), "{err}");
        assert_eq!(state.program, before);
    }

    #[test]
    fn main_with_its_own_moves_becomes_a_path_and_custom_data_the_nearest() {
        let mut state = synced();
        let text = code(&state);
        let tool = state
            .robot
            .as_ref()
            .and_then(|r| r.tool.as_ref())
            .map_or("tool0".to_owned(), |t| t.name.clone());
        let wobj = state
            .station
            .targets()
            .iter()
            .find(|t| t.name == "Target_10")
            .and_then(|t| t.frame)
            .and_then(|f| state.station.object(f))
            .map(|o| o.name.clone())
            .unwrap();
        // A speed and a zone of the code's own, a move in main, I/O.
        let decls = "    CONST speeddata vSlow := [230, 500, 5000, 1000];\n    CONST zonedata zMine := [FALSE, 12, 18, 18, 1.8, 18, 1.8];\n";
        let mut edited = text.replacen(
            "\n    PROC main()\n",
            &format!("\n{decls}\n    PROC main()\n"),
            1,
        );
        edited = edited.replacen(
            "    PROC main()\n",
            &format!(
                "    PROC main()\n        MoveL Target_10, vSlow, zMine, {tool} \\WObj:={wobj};\n        WaitTime 0.5;\n"
            ),
            1,
        );
        let report = state.sync_from_code(&edited).unwrap();
        let main_path = state
            .program
            .path_index("MainPath")
            .expect("main's moves are a path");
        let p = &state.program.paths[main_path];
        assert!(p.in_main);
        assert_eq!(main_path, 0);
        // Its first step is the move, then the calls main made.
        assert!(matches!(p.steps().first(), Some(PathStep::Move(_))));
        assert!(p.steps().iter().any(|s| matches!(s, PathStep::Call(_))));
        // The other paths are only called from it now.
        assert!(state.program.paths.iter().filter(|p| p.in_main).count() == 1);
        let row = &p.rows[0];
        assert_eq!(
            row.speed, "vSlow",
            "a speed the code declares is kept, name and value"
        );
        assert_eq!(
            state.program.speeds.get("vSlow"),
            Some(&program::SpeedDef::tcp(2300))
        );
        assert_eq!(row.zone, "z10", "12 mm is nearest z10 (10) — not z15");
        assert!(
            !report.notes.iter().any(|n| n.contains("vSlow")),
            "{report:#?}"
        );
        let src =
            program::generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap();
        assert!(src.contains("CONST speeddata vSlow := [230, "), "{src}");
        assert!(
            report.notes.iter().any(|n| n.contains("zMine")),
            "{report:#?}"
        );
        assert!(
            report.notes.iter().any(|n| n.contains("MainPath")),
            "{report:#?}"
        );
        // The code holds a WaitTime the station program does not.
        assert!(
            report.notes.contains(&tw(W::CodeSyncMore).to_owned()),
            "{report:#?}"
        );
        assert_eq!(state.rapid_status(), RapidStatus::InSync);
        // Editing the code again shows it as edited.
        if let Some(c) = state.rapid.as_mut() {
            c.text.push('\n');
        }
        assert_eq!(state.rapid_status(), RapidStatus::CodeEdited);
    }

    #[test]
    fn a_work_object_and_a_tool_come_from_the_code() {
        let mut state = synced();
        let text = code(&state);
        let wobj = state
            .station
            .targets()
            .iter()
            .find(|t| t.name == "Target_10")
            .and_then(|t| t.frame)
            .and_then(|f| state.station.object(f))
            .map(|o| (o.id, o.name.clone()))
            .unwrap();
        let before = state.station.world_pose(wobj.0).unwrap();
        // The work object 25 mm higher and a new tool every move uses.
        let line = text
            .lines()
            .find(|l| l.contains(&format!("wobjdata {} :=", wobj.1)))
            .unwrap()
            .to_owned();
        let z = program::fmt_num(before.translation.z);
        let raised = line.replacen(
            &format!(", {z}]"),
            &format!(", {}]", program::fmt_num(before.translation.z + 25.0)),
            1,
        );
        assert_ne!(line, raised, "{line}");
        let mut edited = text.replacen(&line, &raised, 1);
        let old_tool = state
            .robot
            .as_ref()
            .and_then(|r| r.tool.as_ref())
            .map(|t| t.name.clone());
        let decl = "    PERS tooldata tGun := [TRUE, [[0, 0, 250], [1, 0, 0, 0]], [2.5, [0, 0, 90], [1, 0, 0, 0], 0, 0, 0]];\n";
        edited = edited.replacen("\n    PROC main()", &format!("\n{decl}    PROC main()"), 1);
        edited = match &old_tool {
            Some(name) => edited.replace(&format!(", {name} "), ", tGun "),
            None => edited.replace(", tool0 ", ", tGun "),
        };
        let report = state.sync_from_code(&edited).unwrap();
        assert_eq!(report.frames_moved, 1, "{report:#?}");
        assert_eq!(report.tool.as_deref(), Some("tGun"), "{report:#?}");
        let after = state.station.world_pose(wobj.0).unwrap();
        assert!((after.translation.z - before.translation.z - 25.0).abs() < 1e-9);
        let tool = state.robot.as_ref().and_then(|r| r.tool.clone()).unwrap();
        assert_eq!(tool.name, "tGun");
        assert!((tool.mass_kg - 2.5).abs() < 1e-12);
        assert!((tool.cog.z - 90.0).abs() < 1e-12);
        assert!((tool.tframe.translation.z - 250.0).abs() < 1e-12);
        // Targets stay where they are in the work object.
        assert_eq!(report.targets_changed, 0, "{report:#?}");
        state.undo().unwrap();
        assert_eq!(state.station.world_pose(wobj.0).unwrap(), before);
        assert_eq!(
            state
                .robot
                .as_ref()
                .and_then(|r| r.tool.as_ref())
                .map(|t| t.name.clone()),
            old_tool
        );
    }

    #[test]
    fn module_names_and_poses_compare_as_written() {
        assert_eq!(
            module_name_of("! a comment\nMODULE Cell_1(SYSMODULE)\nENDMODULE"),
            Some("Cell_1".to_owned())
        );
        assert_eq!(module_name_of("no module here"), None);
        let a = Pose {
            translation: DVec3::new(1.0, 2.0, 3.0),
            rotation: glam::DQuat::from_rotation_x(1.0),
        };
        let mut b = a;
        b.translation.x += 1e-8;
        assert!(same_pose(a, b));
        b.rotation = -b.rotation;
        assert!(same_pose(a, b));
        b.translation.x += 1e-3;
        assert!(!same_pose(a, b));
    }
}
