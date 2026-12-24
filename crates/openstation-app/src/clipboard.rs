//! Copy, cut, paste and duplicate inside OpenStation: station objects
//! (parts, fixtures, obstacles, work objects), targets, whole paths and the
//! steps of a path (moves and calls).
//!
//! What is copied is a [`Clip`]: a snapshot that keeps everything it
//! needs. Pasted into the station it came from, it shares that station's
//! meshes and targets; pasted into another station (one opened later) it
//! brings its geometry along, and paths and moves bring their targets,
//! at the same world poses, in a work object of the same name when the
//! station has one. Every paste is one undo step, and what it made is
//! returned so the UI can select it.
//!
//! The same copy goes to the system clipboard as text — RAPID for
//! targets, paths and moves — so it also pastes into other programs. An
//! opened controller backup copies RAPID text instead ([`CellClip`],
//! pasted by [`crate::imported`]'s edits).

use crate::i18n::{WorkText as W, tw};
use crate::journal::Step;
use crate::paths::{fill, insert_steps};
use crate::program::{self, MoveKind, PathStep, ProgramPath};
use crate::state::AppState;
use station_model::mesh::{CircleFeature, Mesh};
use station_model::scene::{ObjectId, ObjectKind, Pose, StationObject, Target, TargetId};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

/// Which station a clip came from: every station the app makes or loads
/// gets its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StationUid(u64);

static NEXT_UID: AtomicU64 = AtomicU64::new(1);

impl StationUid {
    /// A new identity, never handed out before in this run.
    #[must_use]
    pub fn fresh() -> Self {
        Self(NEXT_UID.fetch_add(1, Ordering::Relaxed))
    }
}

impl Default for StationUid {
    fn default() -> Self {
        Self::fresh()
    }
}

/// One copied object: the object as it was, where it stood in the world,
/// and its geometry (to paste into another station).
#[derive(Debug, Clone)]
pub struct ClipObject {
    object: StationObject,
    world: Pose,
    geometry: Option<(Mesh, Vec<CircleFeature>)>,
}

/// One copied target: as it was in its work object, where it stood in the
/// world, and its work object's name.
#[derive(Debug, Clone)]
pub struct ClipTarget {
    target: Target,
    world: Pose,
    frame_name: Option<String>,
}

/// A backup target copied: its declaration and the world pose of the work
/// object its moves use (so a paste can move it as it stood there).
#[derive(Debug, Clone, PartialEq)]
pub struct CellTargetClip {
    /// The target's name.
    pub name: String,
    /// Its declaration (`CONST robtarget …;`).
    pub text: String,
    /// Its work object's world pose.
    pub frame: Pose,
}

/// RAPID text copied from an opened controller backup.
#[derive(Debug, Clone, PartialEq)]
pub enum CellClip {
    /// Whole instruction lines of a routine (moves, calls, …).
    Lines(String),
    /// A whole routine: its name and its text (`PROC` … `ENDPROC`).
    Routine {
        /// The routine's name.
        name: String,
        /// Its text.
        text: String,
    },
    /// Several whole routines: (name, text) each, in order.
    Routines(Vec<(String, String)>),
    /// Targets of the backup, with where they stood.
    Targets(Vec<CellTargetClip>),
    /// A target's declaration (`CONST robtarget …;`).
    Target {
        /// The target's name.
        name: String,
        /// The declaration.
        text: String,
    },
}

/// What a clip holds.
#[derive(Debug, Clone)]
pub enum ClipBody {
    /// Station objects.
    Objects(Vec<ClipObject>),
    /// Station targets.
    Targets(Vec<ClipTarget>),
    /// Whole paths.
    Paths(Vec<ProgramPath>),
    /// Steps of a path, in order.
    Steps(Vec<PathStep>),
    /// RAPID from an opened backup.
    Cell(CellClip),
}

/// A copy: what it holds, where it came from, and the text the system
/// clipboard got.
#[derive(Debug, Clone)]
pub struct Clip {
    /// The station it was copied from.
    pub from: StationUid,
    /// What it holds.
    pub body: ClipBody,
    /// The targets its paths and steps use, to bring them into another
    /// station.
    targets: Vec<ClipTarget>,
    /// The text for the system clipboard.
    pub text: String,
}

impl Clip {
    /// A clip of RAPID copied from a backup.
    #[must_use]
    pub fn cell(body: CellClip, text: String) -> Self {
        Self {
            from: StationUid(0),
            body: ClipBody::Cell(body),
            targets: Vec::new(),
            text,
        }
    }

    /// Whether a paste of it asks new or shared targets (paths, moves, a
    /// backup's routine).
    #[must_use]
    pub fn has_targets_choice(&self) -> bool {
        matches!(
            self.body,
            ClipBody::Paths(_)
                | ClipBody::Steps(_)
                | ClipBody::Cell(CellClip::Routine { .. } | CellClip::Routines(_))
        )
    }

    /// Whether a paste of it can be placed elsewhere (everything but a
    /// backup's instruction lines).
    #[must_use]
    pub fn can_be_placed(&self) -> bool {
        !matches!(self.body, ClipBody::Cell(CellClip::Lines(_)))
    }

    /// What it holds, for menus and the status line ("2 targets").
    #[must_use]
    pub fn describe(&self) -> String {
        let (n, one, many) = match &self.body {
            ClipBody::Objects(v) => (v.len(), W::ClipObject, W::ClipObjects),
            ClipBody::Targets(v) => (v.len(), W::ClipTarget, W::ClipTargets),
            ClipBody::Paths(v) => (v.len(), W::ClipPath, W::ClipPaths),
            ClipBody::Steps(v) => (v.len(), W::ClipStep, W::ClipSteps),
            ClipBody::Cell(CellClip::Lines(t)) => (t.lines().count(), W::ClipLine, W::ClipLines),
            ClipBody::Cell(CellClip::Routine { .. }) => (1, W::ClipRoutine, W::ClipRoutine),
            ClipBody::Cell(CellClip::Target { .. }) => (1, W::ClipTarget, W::ClipTargets),
            ClipBody::Cell(CellClip::Targets(v)) => (v.len(), W::ClipTarget, W::ClipTargets),
            ClipBody::Cell(CellClip::Routines(v)) => (v.len(), W::ClipRoutine, W::ClipRoutines),
        };
        if n == 1 {
            tw(one).to_owned()
        } else {
            fill(tw(many), &[&n])
        }
    }
}

/// Where a paste puts paths and steps: after this path, and (for steps)
/// at this step position of it ([`ProgramPath::order`]; `None`: its end).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PasteAt {
    /// The path the steps go into, or the new paths follow.
    pub path: Option<usize>,
    /// The step position in that path.
    pub pos: Option<usize>,
}

/// What a paste made, to select it and say so.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Pasted {
    /// New objects.
    pub objects: Vec<ObjectId>,
    /// New targets (pasted ones, and those paths brought along).
    pub targets: Vec<TargetId>,
    /// New paths, by index.
    pub paths: Vec<usize>,
    /// Steps put into a path: (path, first position, count).
    pub steps: Option<(usize, usize, usize)>,
    /// A sentence for the status line.
    pub message: String,
}

/// A clip of an opened backup's targets: their declarations, each with the
/// world pose of the work object its moves use.
///
/// # Errors
/// A sentence when nothing is given or a declaration shares its line.
pub fn cell_targets_clip(
    cell: &crate::imported::ImportedCell,
    targets: &[usize],
) -> Result<Clip, String> {
    let mut list = Vec::with_capacity(targets.len());
    for &t in targets {
        let (name, text) = cell.target_text(t).map_err(|e| e.to_string())?;
        let frame = cell
            .build
            .targets
            .get(t)
            .and_then(|x| cell.frame_world(&x.frame))
            .unwrap_or(Pose::IDENTITY);
        list.push(CellTargetClip { name, text, frame });
    }
    if list.is_empty() {
        return Err(tw(W::NothingToCopy).to_owned());
    }
    let mut text = String::new();
    for c in &list {
        text.push_str(c.text.trim_end());
        text.push('\n');
    }
    Ok(Clip::cell(CellClip::Targets(list), text))
}
/// How a paste places what it brings (Paste ▸ the Paste window, the
/// `paste` command).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PasteOptions {
    /// Paths and moves pasted into the station they came from get copies of
    /// their targets (else they share the originals' targets).
    pub new_targets: bool,
    /// The world motion applied to what is pasted: identity leaves it where
    /// it was; `to ∘ from⁻¹` puts it on frame `to` as it sat on `from`.
    pub motion: Pose,
    /// New targets go into this work object (`Some(None)`: the world);
    /// `None`: their own, or one of the same name.
    pub into: Option<Option<ObjectId>>,
}

impl Default for PasteOptions {
    fn default() -> Self {
        Self {
            new_targets: false,
            motion: Pose::IDENTITY,
            into: None,
        }
    }
}

impl PasteOptions {
    /// Nothing moves.
    fn stays(&self) -> bool {
        let m = self.motion;
        m.translation.length() < 1e-9 && m.rotation.angle_between(glam::DQuat::IDENTITY) < 1e-12
    }
}

/// RAPID names are at most 32 characters (kernel §2.3).
const NAME_MAX: usize = 32;

/// `base_2`, `base_3`, …: the first name `taken` does not refuse, cut to
/// fit RAPID's 32 characters.
pub(crate) fn copy_name(base: &str, taken: &dyn Fn(&str) -> bool) -> String {
    for k in 2u32.. {
        let suffix = format!("_{k}");
        let room = NAME_MAX.saturating_sub(suffix.len());
        let stem: String = base.chars().take(room).collect();
        let name = format!("{stem}{suffix}");
        if !taken(&name) {
            return name;
        }
        if k > 100_000 {
            break;
        }
    }
    base.to_owned()
}

impl AppState {
    /// Whether any object, target or path of the station is called `name`
    /// (RAPID names ignore case).
    fn name_taken(&self, name: &str) -> bool {
        self.name_in_use(name) || self.program.path_index(name).is_some()
    }

    fn clip_target(&self, id: TargetId) -> Option<ClipTarget> {
        let target = self.station.targets().iter().find(|t| t.id == id)?.clone();
        let world = self.station.target_world_pose(id)?;
        let frame_name = target
            .frame
            .and_then(|f| self.station.object(f))
            .map(|o| o.name.clone());
        Some(ClipTarget {
            target,
            world,
            frame_name,
        })
    }

    /// Copy station objects (parts, fixtures, obstacles, work objects).
    ///
    /// # Errors
    /// A sentence when nothing is given, an object is gone, or it is the
    /// robot or its tool (set up in the Robot tab).
    pub fn copy_objects(&self, ids: &[ObjectId]) -> Result<Clip, String> {
        let mut out = Vec::new();
        for id in ids {
            let obj = self
                .station
                .object(*id)
                .ok_or_else(|| tw(W::NothingToCopy).to_owned())?;
            if matches!(
                obj.kind,
                ObjectKind::Robot | ObjectKind::RobotLink | ObjectKind::Tool
            ) {
                return Err(fill(tw(W::CopyRobotRefused), &[&obj.name]));
            }
            let world = self.station.world_pose(*id).unwrap_or(obj.local_pose);
            let geometry = obj.mesh.and_then(|m| {
                self.station
                    .mesh(m)
                    .map(|mesh| (mesh.clone(), self.station.circles(m).to_vec()))
            });
            out.push(ClipObject {
                object: obj.clone(),
                world,
                geometry,
            });
        }
        if out.is_empty() {
            return Err(tw(W::NothingToCopy).to_owned());
        }
        let text = out
            .iter()
            .map(|o| o.object.name.clone())
            .collect::<Vec<_>>()
            .join("\n");
        Ok(Clip {
            from: self.uid,
            body: ClipBody::Objects(out),
            targets: Vec::new(),
            text,
        })
    }

    /// Copy station targets. The system clipboard gets their `CONST
    /// robtarget` declarations.
    ///
    /// # Errors
    /// A sentence when nothing is given or a target is gone.
    pub fn copy_targets(&self, ids: &[TargetId]) -> Result<Clip, String> {
        let list: Vec<ClipTarget> = ids.iter().filter_map(|id| self.clip_target(*id)).collect();
        if list.is_empty() || list.len() != ids.len() {
            return Err(tw(W::NothingToCopy).to_owned());
        }
        let text = ids
            .iter()
            .filter_map(|id| program::robtarget_text(&self.station, self.robot.as_ref(), *id).ok())
            .collect::<Vec<_>>()
            .join("\n");
        Ok(Clip {
            from: self.uid,
            body: ClipBody::Targets(list),
            targets: Vec::new(),
            text,
        })
    }

    /// The targets steps use, for a clip.
    fn targets_of(&self, steps: &[PathStep]) -> Vec<ClipTarget> {
        let mut ids: Vec<TargetId> = Vec::new();
        for s in steps {
            if let PathStep::Move(row) = s {
                if let MoveKind::Circular { via } = row.kind
                    && !ids.contains(&via)
                {
                    ids.push(via);
                }
                if !ids.contains(&row.target) {
                    ids.push(row.target);
                }
            }
        }
        ids.into_iter()
            .filter_map(|id| self.clip_target(id))
            .collect()
    }

    /// Copy whole paths (by index). The system clipboard gets their RAPID
    /// procedures.
    ///
    /// # Errors
    /// A sentence when nothing is given or a path is gone.
    pub fn copy_paths(&self, indices: &[usize]) -> Result<Clip, String> {
        let paths: Vec<ProgramPath> = indices
            .iter()
            .filter_map(|i| {
                let mut copy = self.program.paths.get(*i).cloned()?;
                // The copy says whether main calls it, whatever main is.
                copy.in_main = self.program.in_main(*i);
                Some(copy)
            })
            .collect();
        if paths.is_empty() || paths.len() != indices.len() {
            return Err(tw(W::NothingToCopy).to_owned());
        }
        let steps: Vec<PathStep> = paths.iter().flat_map(ProgramPath::steps).collect();
        let text = indices
            .iter()
            .filter_map(|i| {
                program::path_text(&self.station, self.robot.as_ref(), &self.program, *i).ok()
            })
            .collect::<Vec<_>>()
            .join("\n");
        Ok(Clip {
            from: self.uid,
            body: ClipBody::Paths(paths),
            targets: self.targets_of(&steps),
            text,
        })
    }

    /// Copy steps of a path by step position ([`ProgramPath::order`]). The
    /// system clipboard gets them as RAPID instruction lines.
    ///
    /// # Errors
    /// A sentence when nothing is given, or the path or a step is gone.
    pub fn copy_steps(&self, path: usize, positions: &[usize]) -> Result<Clip, String> {
        let p = self
            .program
            .paths
            .get(path)
            .ok_or_else(|| tw(W::NoSuchPath).to_owned())?;
        let all = p.steps();
        let mut picked: Vec<usize> = positions.to_vec();
        picked.sort_unstable();
        picked.dedup();
        let steps: Vec<PathStep> = picked.iter().filter_map(|i| all.get(*i).cloned()).collect();
        if steps.is_empty() || steps.len() != picked.len() {
            return Err(tw(W::NothingToCopy).to_owned());
        }
        let mut text = String::new();
        for s in &steps {
            match s {
                PathStep::Move(row) => {
                    if let Ok(t) = program::rows_text(
                        &self.station,
                        self.robot.as_ref(),
                        std::slice::from_ref(row),
                    ) {
                        text.push_str(&t);
                    }
                }
                PathStep::Call(name) => {
                    text.push_str(name);
                    text.push_str(";\n");
                }
                PathStep::Instr(stmt) => {
                    let s = stmt.trim();
                    text.push_str(s);
                    if !s.ends_with(';') && !s.starts_with('!') {
                        text.push(';');
                    }
                    text.push('\n');
                }
            }
        }
        Ok(Clip {
            from: self.uid,
            targets: self.targets_of(&steps),
            body: ClipBody::Steps(steps),
            text,
        })
    }

    /// Paste a clip: objects and targets into the station, paths after
    /// `at.path` (or at the end), steps into `at.path` at `at.pos`. One
    /// undo step.
    ///
    /// # Errors
    /// A sentence when the clip cannot go here (steps with no path to go
    /// into, RAPID from a backup) or nothing of it could be pasted.
    pub fn paste(&mut self, clip: &Clip, at: PasteAt) -> Result<Pasted, String> {
        self.paste_with(clip, at, &PasteOptions::default())
    }

    /// Paste a clip placed by `opts`: moved by its motion, its new targets
    /// in its work object, a path's targets copied or shared. One undo
    /// step.
    ///
    /// # Errors
    /// As [`AppState::paste`]; also shared targets asked to move (they
    /// belong to the originals).
    pub fn paste_with(
        &mut self,
        clip: &Clip,
        at: PasteAt,
        opts: &PasteOptions,
    ) -> Result<Pasted, String> {
        if !(opts.motion.translation.is_finite() && opts.motion.rotation.is_finite()) {
            return Err(tw(W::BadNumber).to_owned());
        }
        let shares = !opts.new_targets && clip.from == self.uid;
        if shares && !opts.stays() && matches!(clip.body, ClipBody::Paths(_) | ClipBody::Steps(_)) {
            return Err(tw(W::PasteSharedStays).to_owned());
        }
        match &clip.body {
            ClipBody::Objects(list) => self.paste_objects(clip.from, list, opts),
            ClipBody::Targets(list) => self.paste_targets(clip.from, list, opts),
            ClipBody::Paths(paths) => self.paste_paths(clip, paths, at, opts),
            ClipBody::Steps(steps) => self.paste_steps(clip, steps, at, opts),
            ClipBody::Cell(_) => Err(tw(W::PasteCellIntoStation).to_owned()),
        }
    }

    fn paste_objects(
        &mut self,
        from: StationUid,
        list: &[ClipObject],
        opts: &PasteOptions,
    ) -> Result<Pasted, String> {
        let same = from == self.uid;
        let mut made: Vec<ObjectId> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for c in list {
            // Its own mesh when it came from here; else its geometry.
            let mesh = match (c.object.mesh, &c.geometry) {
                (Some(m), _) if same && self.station.mesh(m).is_some() => Some(m),
                (_, Some((mesh, circles))) => Some(
                    self.station
                        .add_mesh_with_circles(mesh.clone(), circles.clone()),
                ),
                _ => None,
            };
            let name = copy_name(&c.object.name, &|n| {
                self.name_taken(n) || names.iter().any(|m| m.eq_ignore_ascii_case(n))
            });
            // Under its parent when that is here, else where it stood.
            let parent = c
                .object
                .parent
                .filter(|p| same && self.station.object(*p).is_some());
            let world = opts.motion.compose(c.world);
            let pose = match parent.and_then(|p| self.station.world_pose(p)) {
                Some(pw) if !opts.stays() => pw.inverse().compose(world),
                Some(_) => c.object.local_pose,
                None => world,
            };
            let Ok(id) = self
                .station
                .add_object(name.clone(), c.object.kind, pose, mesh)
            else {
                continue;
            };
            if let Some(obj) = self.station.object_mut(id) {
                obj.parent = parent;
                obj.display = c.object.display;
            }
            made.push(id);
            names.push(name);
        }
        if made.is_empty() {
            return Err(tw(W::NothingPasted).to_owned());
        }
        let undo: Vec<Step> = made
            .iter()
            .rev()
            .map(|id| Step::RemoveObject(*id))
            .collect();
        let label = fill(tw(W::JournalPaste), &[&names.join(", ")]);
        self.journal.record(Step::Batch(undo), label, None);
        self.update_scene_radius();
        Ok(Pasted {
            message: fill(tw(W::StatusPastedObjects), &[&names.join(", ")]),
            objects: made,
            ..Pasted::default()
        })
    }

    /// Make a target from a clip in this station: in its own work object
    /// when it came from here, else in a work object of the same name,
    /// else in the world — at the same world pose.
    fn make_target(
        &mut self,
        from: StationUid,
        c: &ClipTarget,
        taken: &[String],
        opts: &PasteOptions,
    ) -> TargetId {
        let own = c
            .target
            .frame
            .filter(|f| from == self.uid && self.station.object(*f).is_some());
        let by_name = || {
            c.frame_name.as_ref().and_then(|n| {
                self.station
                    .objects()
                    .iter()
                    .find(|o| o.kind == ObjectKind::WorkObject && o.name.eq_ignore_ascii_case(n))
                    .map(|o| o.id)
            })
        };
        let frame = match opts.into {
            Some(into) => into,
            None => own.or_else(by_name),
        };
        let world = opts.motion.compose(c.world);
        let pose = match frame.and_then(|f| self.station.world_pose(f)) {
            Some(fw) => fw.inverse().compose(world),
            None => world,
        };
        let frame = frame.filter(|f| self.station.world_pose(*f).is_some());
        let name = copy_name(&c.target.name, &|n| {
            self.name_taken(n) || taken.iter().any(|m| m.eq_ignore_ascii_case(n))
        });
        self.station.add_target(name, pose, frame)
    }

    fn paste_targets(
        &mut self,
        from: StationUid,
        list: &[ClipTarget],
        opts: &PasteOptions,
    ) -> Result<Pasted, String> {
        let mut made: Vec<TargetId> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        for c in list {
            let id = self.make_target(from, c, &names, opts);
            if let Some(t) = self.station.targets().iter().find(|t| t.id == id) {
                names.push(t.name.clone());
            }
            made.push(id);
        }
        if made.is_empty() {
            return Err(tw(W::NothingPasted).to_owned());
        }
        let undo: Vec<Step> = made
            .iter()
            .rev()
            .map(|id| Step::RemoveTarget(*id))
            .collect();
        let label = fill(tw(W::JournalPaste), &[&names.join(", ")]);
        self.journal.record(Step::Batch(undo), label, None);
        Ok(Pasted {
            message: fill(tw(W::StatusPastedTargets), &[&names.join(", ")]),
            targets: made,
            ..Pasted::default()
        })
    }

    /// The targets steps use, here: those of this station still here keep
    /// their ids; the others are made from the clip. Returns the id map
    /// and the targets made.
    fn bring_targets(
        &mut self,
        clip: &Clip,
        steps: &[PathStep],
        opts: &PasteOptions,
    ) -> (HashMap<TargetId, TargetId>, Vec<TargetId>) {
        let mut map = HashMap::new();
        let mut made = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let mut used: Vec<TargetId> = Vec::new();
        for s in steps {
            if let PathStep::Move(row) = s {
                if let MoveKind::Circular { via } = row.kind {
                    used.push(via);
                }
                used.push(row.target);
            }
        }
        for id in used {
            if map.contains_key(&id) {
                continue;
            }
            if !opts.new_targets
                && clip.from == self.uid
                && self.station.target_world_pose(id).is_some()
            {
                map.insert(id, id);
                continue;
            }
            let Some(c) = clip.targets.iter().find(|c| c.target.id == id) else {
                continue;
            };
            let new = self.make_target(clip.from, c, &names, opts);
            if let Some(t) = self.station.targets().iter().find(|t| t.id == new) {
                names.push(t.name.clone());
            }
            map.insert(id, new);
            made.push(new);
        }
        (map, made)
    }

    /// Steps with their targets remapped; moves whose targets could not be
    /// brought are left out.
    fn remap(steps: &[PathStep], map: &HashMap<TargetId, TargetId>) -> Vec<PathStep> {
        steps
            .iter()
            .filter_map(|s| match s {
                PathStep::Move(row) => {
                    let target = *map.get(&row.target)?;
                    let kind = match row.kind {
                        MoveKind::Circular { via } => MoveKind::Circular {
                            via: *map.get(&via)?,
                        },
                        k => k,
                    };
                    let mut row = row.clone();
                    row.target = target;
                    row.kind = kind;
                    Some(PathStep::Move(row))
                }
                PathStep::Call(name) => Some(PathStep::Call(name.clone())),
                PathStep::Instr(stmt) => Some(PathStep::Instr(stmt.clone())),
            })
            .collect()
    }

    /// Record a program change and the targets it made as one undo step.
    fn record_with_targets(&mut self, before: program::Program, made: &[TargetId], label: String) {
        let mut undo = vec![Step::Program(Box::new(before))];
        undo.extend(made.iter().rev().map(|id| Step::RemoveTarget(*id)));
        self.journal.record(Step::Batch(undo), label, None);
    }

    fn paste_paths(
        &mut self,
        clip: &Clip,
        paths: &[ProgramPath],
        at: PasteAt,
        opts: &PasteOptions,
    ) -> Result<Pasted, String> {
        let before = self.program.clone();
        let all: Vec<PathStep> = paths.iter().flat_map(ProgramPath::steps).collect();
        let (map, made) = self.bring_targets(clip, &all, opts);
        // New names first, so calls among the pasted paths follow them.
        let mut renamed: Vec<(String, String)> = Vec::new();
        for p in paths {
            let taken: Vec<String> = renamed.iter().map(|(_, n)| n.clone()).collect();
            let name = copy_name(&p.name, &|n| {
                self.name_taken(n) || taken.iter().any(|m| m.eq_ignore_ascii_case(n))
            });
            renamed.push((p.name.clone(), name));
        }
        let first = at
            .path
            .map_or(self.program.paths.len(), |i| i + 1)
            .min(self.program.paths.len());
        let mut indices = Vec::new();
        let mut dropped = 0usize;
        for (k, (p, (_, name))) in paths.iter().zip(&renamed).enumerate() {
            let insert_at = first + k;
            let steps = Self::remap(&p.steps(), &map);
            dropped += p.steps().len() - steps.len();
            let mut new = ProgramPath::new(name.clone());
            new.in_main = p.in_main;
            let steps: Vec<PathStep> = steps
                .into_iter()
                .filter_map(|s| match s {
                    PathStep::Call(c) => {
                        // A call of a pasted path calls its copy.
                        let callee = renamed
                            .iter()
                            .find(|(old, _)| old.eq_ignore_ascii_case(&c))
                            .map_or(c, |(_, new)| new.clone());
                        let ok = self.program.path_index(&callee).is_some()
                            || renamed.iter().any(|(_, n)| n.eq_ignore_ascii_case(&callee));
                        if ok {
                            Some(PathStep::Call(callee))
                        } else {
                            dropped += 1;
                            None
                        }
                    }
                    m => Some(m),
                })
                .collect();
            new.set_steps(steps);
            self.program.paths.insert(insert_at, new);
            // Called from main as the copied path was: a main as written
            // gets the call (a module without a main stays without one).
            if p.in_main && self.program.explicit_main().is_some() {
                self.program.set_in_main(insert_at, true);
            }
            indices.push(insert_at);
        }
        // A loop among copies cannot happen unless the originals looped;
        // refuse rather than write a program that never ends.
        if let Some(chain) = self.program.call_cycle() {
            self.program = before;
            for id in made.iter().rev() {
                let _ = self.station.remove_target(*id);
            }
            return Err(program::ProgramError::RecursiveCall(chain).to_string());
        }
        let names: Vec<String> = renamed.into_iter().map(|(_, n)| n).collect();
        let label = fill(tw(W::JournalPaste), &[&names.join(", ")]);
        self.record_with_targets(before, &made, label);
        let mut message = fill(tw(W::StatusPastedPaths), &[&names.join(", ")]);
        if !made.is_empty() {
            message.push_str(&fill(tw(W::StatusTargetsBrought), &[&made.len()]));
        }
        if dropped > 0 {
            message.push_str(&fill(tw(W::StatusStepsDropped), &[&dropped]));
        }
        Ok(Pasted {
            targets: made,
            paths: indices,
            message,
            ..Pasted::default()
        })
    }

    fn paste_steps(
        &mut self,
        clip: &Clip,
        steps: &[PathStep],
        at: PasteAt,
        opts: &PasteOptions,
    ) -> Result<Pasted, String> {
        let path = at
            .path
            .filter(|p| *p < self.program.paths.len())
            .ok_or_else(|| tw(W::PasteNeedsPath).to_owned())?;
        let before = self.program.clone();
        let (map, made) = self.bring_targets(clip, steps, opts);
        let mapped = Self::remap(steps, &map);
        let mut dropped = steps.len() - mapped.len();
        // Calls of paths that are not here, or that would loop, stay out.
        let mut kept = Vec::with_capacity(mapped.len());
        let mut why: Option<String> = None;
        for s in mapped {
            if let PathStep::Call(name) = &s {
                match self.program.path_index(name) {
                    Some(callee) => {
                        if let Some(p) = self.program.call_problem(path, callee) {
                            why.get_or_insert_with(|| p.to_string());
                            dropped += 1;
                            continue;
                        }
                    }
                    None => {
                        why.get_or_insert_with(|| fill(tw(W::CalleeGone), &[name]));
                        dropped += 1;
                        continue;
                    }
                }
            }
            kept.push(s);
        }
        if kept.is_empty() {
            for id in made.iter().rev() {
                let _ = self.station.remove_target(*id);
            }
            return Err(why.unwrap_or_else(|| tw(W::NothingPasted).to_owned()));
        }
        let len = self.program.paths[path].order().len();
        let first = at.pos.unwrap_or(len).min(len);
        let count = kept.len();
        insert_steps(&mut self.program.paths[path], Some(first), kept);
        let name = self.program.paths[path].name.clone();
        let label = fill(tw(W::JournalPasteSteps), &[&count, &name]);
        self.record_with_targets(before, &made, label);
        let mut message = fill(tw(W::StatusPastedSteps), &[&count, &name]);
        if !made.is_empty() {
            message.push_str(&fill(tw(W::StatusTargetsBrought), &[&made.len()]));
        }
        if dropped > 0 {
            message.push_str(&fill(tw(W::StatusStepsDropped), &[&dropped]));
            if let Some(w) = why {
                message.push_str(&format!(" ({w})"));
            }
        }
        Ok(Pasted {
            targets: made,
            steps: Some((path, first, count)),
            message,
            ..Pasted::default()
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::program::simulate;

    fn names(s: &AppState) -> Vec<String> {
        s.station.objects().iter().map(|o| o.name.clone()).collect()
    }

    #[test]
    fn copy_names_count_up_and_fit_rapid() {
        let taken = |n: &str| ["Target_10_2", "Target_10_3"].contains(&n);
        assert_eq!(copy_name("Target_10", &taken), "Target_10_4");
        let long = "x".repeat(40);
        let name = copy_name(&long, &|_| false);
        assert_eq!(name.len(), 32);
        assert!(name.ends_with("_2"));
    }

    #[test]
    fn a_part_pastes_beside_itself_and_undo_takes_it_back() {
        let mut state = AppState::demo();
        let plate = state.object_by_name("Plate").unwrap();
        let clip = state.copy_objects(&[plate]).unwrap();
        assert_eq!(clip.text, "Plate");
        let pasted = state.paste(&clip, PasteAt::default()).unwrap();
        assert_eq!(pasted.objects.len(), 1);
        let copy = state.station.object(pasted.objects[0]).unwrap();
        assert_eq!(copy.name, "Plate_2");
        // Same place, same mesh (same station: shared), same display.
        let orig = state.station.object(plate).unwrap();
        assert_eq!(copy.mesh, orig.mesh);
        assert_eq!(copy.display, orig.display);
        let a = state.station.world_pose(plate).unwrap();
        let b = state.station.world_pose(pasted.objects[0]).unwrap();
        assert!(a.translation.distance(b.translation) < 1e-9);
        // Twice: Plate_3.
        let again = state.paste(&clip, PasteAt::default()).unwrap();
        assert_eq!(
            state.station.object(again.objects[0]).unwrap().name,
            "Plate_3"
        );
        state.undo().unwrap();
        state.undo().unwrap();
        assert!(!names(&state).iter().any(|n| n.starts_with("Plate_")));
        state.redo().unwrap();
        assert!(names(&state).contains(&"Plate_2".to_owned()));
    }

    #[test]
    fn the_robot_is_not_copied() {
        let state = AppState::demo();
        let robot = state
            .station
            .objects()
            .iter()
            .find(|o| o.kind == ObjectKind::Robot)
            .unwrap()
            .id;
        assert!(state.copy_objects(&[robot]).is_err());
    }

    #[test]
    fn a_part_from_another_station_brings_its_geometry() {
        let source = AppState::demo();
        let plate = source.object_by_name("Plate").unwrap();
        let clip = source.copy_objects(&[plate]).unwrap();
        let mut other = AppState::demo();
        let meshes_before = other.station.objects().len();
        let pasted = other.paste(&clip, PasteAt::default()).unwrap();
        assert_eq!(other.station.objects().len(), meshes_before + 1);
        let id = pasted.objects[0];
        let mesh = other.station.object(id).unwrap().mesh.unwrap();
        let src_mesh = source
            .station
            .mesh(source.station.object(plate).unwrap().mesh.unwrap())
            .unwrap();
        assert_eq!(other.station.mesh(mesh).unwrap(), src_mesh);
        // At the world pose it had.
        let a = source.station.world_pose(plate).unwrap();
        let b = other.station.world_pose(id).unwrap();
        assert!(a.translation.distance(b.translation) < 1e-9);
    }

    #[test]
    fn targets_paste_in_their_work_object_with_rapid_text() {
        let mut state = AppState::demo();
        let t = state.target_by_name("Target_20").unwrap();
        let clip = state.copy_targets(&[t]).unwrap();
        assert!(
            clip.text.starts_with("CONST robtarget Target_20 := ["),
            "{}",
            clip.text
        );
        let pasted = state.paste(&clip, PasteAt::default()).unwrap();
        let new = pasted.targets[0];
        let copy = state
            .station
            .targets()
            .iter()
            .find(|x| x.id == new)
            .unwrap();
        let orig = state.station.targets().iter().find(|x| x.id == t).unwrap();
        assert_eq!(copy.name, "Target_20_2");
        assert_eq!(copy.frame, orig.frame);
        assert_eq!(copy.pose, orig.pose);
        // Unused, so undo removes it.
        state.undo().unwrap();
        assert!(state.station.target_world_pose(new).is_none());
    }

    #[test]
    fn a_path_pastes_after_itself_sharing_its_targets() {
        let mut state = AppState::demo();
        let targets = state.station.targets().len();
        let clip = state.copy_paths(&[0]).unwrap();
        assert!(clip.text.starts_with("PROC Path_10()"), "{}", clip.text);
        let pasted = state
            .paste(
                &clip,
                PasteAt {
                    path: Some(0),
                    pos: None,
                },
            )
            .unwrap();
        assert_eq!(pasted.paths, vec![1]);
        assert_eq!(state.program.paths[1].name, "Path_10_2");
        assert_eq!(state.program.paths[1].rows, state.program.paths[0].rows);
        // Same station: no new targets.
        assert_eq!(state.station.targets().len(), targets);
        let robot = state.robot.as_ref().unwrap();
        let sim = simulate(&state.station, robot, &state.program).unwrap();
        assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
        state.undo().unwrap();
        assert_eq!(state.program.paths.len(), 1);
    }

    #[test]
    fn a_path_pasted_into_another_station_brings_its_targets() {
        let source = AppState::demo();
        let clip = source.copy_paths(&[0]).unwrap();
        let mut other = AppState::default();
        // A station with no work object: the targets go to the world at
        // the same world poses.
        let pasted = other.paste(&clip, PasteAt::default()).unwrap();
        assert_eq!(
            pasted.targets.len(),
            4,
            "three destinations and a circle point"
        );
        assert_eq!(other.program.paths[0].rows.len(), 3);
        for (s, o) in source.program.paths[0]
            .rows
            .iter()
            .zip(&other.program.paths[0].rows)
        {
            let a = source.station.target_world_pose(s.target).unwrap();
            let b = other.station.target_world_pose(o.target).unwrap();
            assert!(a.translation.distance(b.translation) < 1e-9);
            assert!(a.rotation.angle_between(b.rotation) < 1e-9);
        }
        // One undo takes the path and its targets back.
        other.undo().unwrap();
        assert!(other.program.paths.is_empty());
        assert!(other.station.targets().is_empty());
    }

    #[test]
    fn moves_and_calls_paste_into_a_path_where_asked() {
        let mut state = AppState::demo();
        let second = state.add_path();
        state.add_call(second, 0, None).unwrap();
        // Copy Path_10's first two moves; paste them into the second path
        // before its call.
        let clip = state.copy_steps(0, &[0, 1]).unwrap();
        assert!(
            clip.text.starts_with("MoveJ Target_10, v1000, z50, tool0"),
            "{}",
            clip.text
        );
        let pasted = state
            .paste(
                &clip,
                PasteAt {
                    path: Some(second),
                    pos: Some(0),
                },
            )
            .unwrap();
        assert_eq!(pasted.steps, Some((second, 0, 2)));
        let steps = state.program.paths[second].steps();
        assert!(matches!(steps[0], PathStep::Move(_)));
        assert!(matches!(steps[1], PathStep::Move(_)));
        assert_eq!(steps[2], PathStep::Call("Path_10".to_owned()));
        // A call of Path_10 copied into Path_10 itself is refused.
        let call = state.copy_steps(second, &[2]).unwrap();
        let err = state
            .paste(
                &call,
                PasteAt {
                    path: Some(0),
                    pos: None,
                },
            )
            .unwrap_err();
        assert!(err.contains("Path_10 > Path_10"), "{err}");
        // Steps need a path.
        assert!(state.paste(&clip, PasteAt::default()).is_err());
    }

    #[test]
    fn calls_among_pasted_paths_follow_their_copies() {
        let mut state = AppState::demo();
        let second = state.add_path();
        state
            .add_move(
                second,
                state.target_by_name("Target_20").unwrap(),
                MoveKind::Joint,
            )
            .then_some(())
            .unwrap();
        state.add_call(second, 0, None).unwrap();
        let clip = state.copy_paths(&[0, second]).unwrap();
        let pasted = state.paste(&clip, PasteAt::default()).unwrap();
        let copy_of_second = &state.program.paths[pasted.paths[1]];
        assert_eq!(copy_of_second.name, "Path_20_2");
        assert_eq!(copy_of_second.calls[0].path, "Path_10_2");
    }
}
