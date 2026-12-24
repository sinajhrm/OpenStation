//! Programming a station from scratch, the RobotStudio way: create
//! targets, repeat (nest) a path several times at relative offsets,
//! synchronize the visual program to RAPID code, and write that code into
//! a controller backup as a `.tar` ready for the controller.
//!
//! The RAPID code is its own thing once synchronized: it can be edited in
//! the RAPID tab, and [`AppState::rapid_status`] says when the visual
//! program has moved on since. Export writes the code, as synchronized
//! (and edited).

use crate::i18n::{WorkText as W, tw};
use crate::imported::{CellError, ExportOutcome, ImportedCell};
use crate::journal::Step;
use crate::paths::fill;
use crate::program::{self, MoveKind, ProgramPath, ProgramRow};
use crate::state::AppState;
use backup::irc5::{TextEncoding, encode_text};
use glam::{DQuat, DVec3};
use rapid_core::diag::Severity;
use station_model::scene::{ObjectId, Pose, TargetId};
use std::collections::HashMap;
use std::path::Path;

/// The program's RAPID code: what was last synchronized from the visual
/// program, and the text as the user has it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RapidCode {
    /// The module text (editable in the RAPID tab).
    pub text: String,
    /// The text the visual program generated at the last
    /// synchronization.
    pub synced_from: String,
    /// The code text the station was last made to match (Code →
    /// Station, [`crate::codesync`]): while the code is still that text
    /// and the station has not changed since, the two are in sync even
    /// where the code holds more than the station program writes
    /// (comments, I/O, other instructions).
    pub station_from: Option<String>,
}

/// How the RAPID code stands against the visual program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RapidStatus {
    /// Never synchronized.
    NotSynced,
    /// The code is what the visual program generates.
    InSync,
    /// The visual program changed since the last synchronization.
    VisualChanged,
    /// The code was edited by hand since (the visual program did not
    /// change).
    CodeEdited,
}

/// Repeat a path: `count_a` × `count_b` instances, each shifted by
/// `step_a` and `step_b` (and turned by `turn_deg` about the vertical of
/// the path's centre per step along A) from the one before.
#[derive(Debug, Clone, PartialEq)]
pub struct Pattern {
    /// Instances along the first direction (≥ 1, the original counts).
    pub count_a: usize,
    /// Offset between instances along it, mm.
    pub step_a: DVec3,
    /// Instances along the second direction (≥ 1).
    pub count_b: usize,
    /// Offset between instances along it, mm.
    pub step_b: DVec3,
    /// Turn per step along A about Z through the path's centre, degrees.
    pub turn_deg: f64,
    /// Offsets in the targets' work object axes (else world).
    pub in_work_object: bool,
    /// Each instance its own path (else all in the original path).
    pub separate: bool,
    /// Instances left out, `(a, b)` from 0 (the original, (0, 0), always
    /// stays): a pattern that is not a full box.
    pub skip: Vec<(usize, usize)>,
}

impl Default for Pattern {
    fn default() -> Self {
        Self {
            count_a: 3,
            step_a: DVec3::new(100.0, 0.0, 0.0),
            count_b: 1,
            step_b: DVec3::new(0.0, 100.0, 0.0),
            turn_deg: 0.0,
            in_work_object: true,
            separate: true,
            skip: Vec::new(),
        }
    }
}

/// What a pattern made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patterned {
    /// The new paths (empty when the instances went into the original).
    pub paths: Vec<String>,
    /// New targets.
    pub targets: usize,
    /// New moves.
    pub moves: usize,
}

/// The largest pattern OpenStation makes in one go (our limit).
pub const MAX_INSTANCES: usize = 400;

impl Pattern {
    /// The pattern's numbers are usable (counts ≥ 1, at most
    /// [`MAX_INSTANCES`] in all, finite steps).
    ///
    /// # Errors
    /// The sentence the Repeat path window shows.
    pub fn check(&self) -> Result<usize, String> {
        let full = self.count_a.saturating_mul(self.count_b);
        if self.count_a == 0 || self.count_b == 0 || full > MAX_INSTANCES {
            return Err(fill(tw(W::PatternCounts), &[&MAX_INSTANCES]));
        }
        if !(self.step_a.is_finite() && self.step_b.is_finite() && self.turn_deg.is_finite()) {
            return Err(tw(W::BadNumber).to_owned());
        }
        // The original and the instances kept.
        Ok(1 + self.instances().len())
    }

    /// Instance `(a, b)` is made (inside the box and not left out).
    #[must_use]
    pub fn keeps(&self, a: usize, b: usize) -> bool {
        a < self.count_a && b < self.count_b && ((a, b) == (0, 0) || !self.skip.contains(&(a, b)))
    }

    /// Leave instance `(a, b)` out, or put it back (the original stays).
    pub fn toggle(&mut self, a: usize, b: usize) {
        if (a, b) == (0, 0) {
            return;
        }
        if let Some(i) = self.skip.iter().position(|x| *x == (a, b)) {
            self.skip.remove(i);
        } else {
            self.skip.push((a, b));
        }
    }

    /// The instances other than the original, `(a, b)` in creation order.
    #[must_use]
    pub fn instances(&self) -> Vec<(usize, usize)> {
        (0..self.count_b)
            .flat_map(|b| (0..self.count_a).map(move |a| (a, b)))
            .filter(|&(a, b)| (a != 0 || b != 0) && !self.skip.contains(&(a, b)))
            .collect()
    }

    /// Where a target at `world` goes in instance `(a, b)`: shifted by the
    /// steps and turned about Z through `centre`, both in `axes` (the
    /// target's work object, or the world).
    #[must_use]
    pub fn place(&self, world: Pose, centre: DVec3, axes: DQuat, a: usize, b: usize) -> Pose {
        #[allow(clippy::cast_precision_loss)]
        let (fa, fb) = (a as f64, b as f64);
        let shift = axes * (self.step_a * fa + self.step_b * fb);
        let turn = DQuat::from_axis_angle(axes * DVec3::Z, (self.turn_deg * fa).to_radians());
        Pose {
            translation: centre + turn * (world.translation - centre) + shift,
            rotation: turn * world.rotation,
        }
    }
}

impl AppState {
    /// Add a target at `local` in work object `frame` (`None`: world), as
    /// one undo step. An empty name takes the next free `Target_N`.
    ///
    /// # Errors
    /// A sentence when the name is not a RAPID name or is taken, the frame
    /// is not a work object, or the pose is not finite.
    pub fn create_target(
        &mut self,
        name: &str,
        local: Pose,
        frame: Option<ObjectId>,
    ) -> Result<(TargetId, String), String> {
        if !(local.translation.is_finite()
            && local.rotation.is_finite()
            && local.rotation.length_squared() > 1e-12)
        {
            return Err(tw(W::BadNumber).to_owned());
        }
        // The frame must be a work object (checked by local_in_frame).
        self.local_in_frame(Pose::IDENTITY, frame)?;
        let name = if name.trim().is_empty() {
            self.new_target_name()
        } else {
            let n = name.trim().to_owned();
            program::check_ident(&n).map_err(|e| e.to_string())?;
            if self.name_in_use(&n) || self.program.path_index(&n).is_some() {
                return Err(fill(tw(W::NameTaken), &[&n]));
            }
            n
        };
        let local = Pose {
            translation: local.translation,
            rotation: local.rotation.normalize(),
        };
        let id = self.station.add_target(name.clone(), local, frame);
        self.journal.record(
            Step::RemoveTarget(id),
            fill(tw(W::JournalCreateTarget), &[&name]),
            None,
        );
        Ok((id, name))
    }

    /// Repeat path `index` as `p` asks: copies of its targets, shifted, and
    /// their moves, as new paths or appended to it. One undo step.
    ///
    /// # Errors
    /// A sentence for no such path, an empty one, counts of 0 or above
    /// [`MAX_INSTANCES`] in all, non-finite offsets, or a target whose
    /// work object is gone.
    #[allow(clippy::too_many_lines)]
    pub fn pattern_path(&mut self, index: usize, p: &Pattern) -> Result<Patterned, String> {
        let path = self
            .program
            .paths
            .get(index)
            .cloned()
            .ok_or_else(|| tw(W::NoSuchPath).to_owned())?;
        if path.rows.is_empty() {
            return Err(tw(W::PathEmpty).to_owned());
        }
        let total = p.check()?;
        if total == 1 {
            return Ok(Patterned {
                paths: Vec::new(),
                targets: 0,
                moves: 0,
            });
        }
        // The path's targets, in first-use order, and their centre.
        let mut ids: Vec<TargetId> = Vec::new();
        for row in &path.rows {
            if let MoveKind::Circular { via } = row.kind
                && !ids.contains(&via)
            {
                ids.push(via);
            }
            if !ids.contains(&row.target) {
                ids.push(row.target);
            }
        }
        let mut worlds = Vec::with_capacity(ids.len());
        for id in &ids {
            worlds.push(
                self.station
                    .target_world_pose(*id)
                    .ok_or_else(|| tw(W::NotAWorkObject).to_owned())?,
            );
        }
        #[allow(clippy::cast_precision_loss)]
        let centre = worlds.iter().map(|w| w.translation).sum::<DVec3>() / worlds.len() as f64;

        let before = self.program.clone();
        let mut created: Vec<TargetId> = Vec::new();
        let mut new_paths = Vec::new();
        let mut appended: Vec<ProgramRow> = Vec::new();
        let mut moves = 0;
        {
            for (a, b) in p.instances() {
                let mut map: HashMap<TargetId, TargetId> = HashMap::new();
                for (id, world) in ids.iter().zip(&worlds) {
                    let Some(t) = self.station.targets().iter().find(|t| t.id == *id) else {
                        continue;
                    };
                    let frame = t.frame;
                    let frame_world = match frame {
                        Some(f) => self
                            .station
                            .world_pose(f)
                            .ok_or_else(|| tw(W::NotAWorkObject).to_owned())?,
                        None => Pose::IDENTITY,
                    };
                    // Offsets and the turn axis in the chosen axes.
                    let axes = if p.in_work_object {
                        frame_world.rotation
                    } else {
                        DQuat::IDENTITY
                    };
                    let moved = p.place(*world, centre, axes, a, b);
                    let local = frame_world.inverse().compose(moved);
                    let name = self.new_target_name();
                    let nid = self.station.add_target(name, local, frame);
                    created.push(nid);
                    map.insert(*id, nid);
                }
                let rows: Vec<ProgramRow> = path
                    .rows
                    .iter()
                    // A repeated move keeps everything but its targets (its
                    // tool and optional arguments too).
                    .map(|r| ProgramRow {
                        target: map.get(&r.target).copied().unwrap_or(r.target),
                        kind: match r.kind {
                            MoveKind::Circular { via } => MoveKind::Circular {
                                via: map.get(&via).copied().unwrap_or(via),
                            },
                            k => k,
                        },
                        ..r.clone()
                    })
                    .collect();
                moves += rows.len();
                if p.separate {
                    let name = self.unique_path_name(&path.name);
                    let mut np = ProgramPath::new(name.clone());
                    np.rows = rows;
                    // Called from main as the original is.
                    let called = self.program.in_main(index);
                    np.in_main = called;
                    self.program.paths.push(np);
                    let at = self.program.paths.len() - 1;
                    self.program.set_in_main(at, called);
                    new_paths.push(name);
                } else {
                    appended.extend(rows);
                }
            }
        }
        if !p.separate
            && let Some(orig) = self.program.paths.get_mut(index)
        {
            orig.rows.extend(appended);
        }
        let targets = created.len();
        let mut undo = vec![Step::Program(Box::new(before))];
        undo.extend(created.into_iter().map(Step::RemoveTarget));
        self.journal.record(
            Step::Batch(undo),
            fill(tw(W::JournalPattern), &[&path.name, &total]),
            None,
        );
        Ok(Patterned {
            paths: new_paths,
            targets,
            moves,
        })
    }

    /// Repeat a path (a station path, or a backup's routine when a backup
    /// is open: `index` is then the routine's): copies with their own
    /// targets, one undo step.
    ///
    /// # Errors
    /// As [`AppState::pattern_path`] and
    /// [`crate::imported::ImportedCell::repeat_routine`].
    pub fn repeat_path(&mut self, index: usize, p: &Pattern) -> Result<Patterned, String> {
        if self.cell.is_some() {
            self.edit_backup(|cell| cell.repeat_routine(index, p))
        } else {
            self.pattern_path(index, p)
        }
    }

    /// Duplicate a path (a backup's routine with a backup open): its copy
    /// goes to copies of its targets at the same places (`new_targets`),
    /// or to the very same targets. One undo step. Returns the copy's
    /// name.
    ///
    /// # Errors
    /// A sentence when the path is unknown or empty, or the copy cannot
    /// be written.
    pub fn duplicate_path(&mut self, index: usize, new_targets: bool) -> Result<String, String> {
        if self.cell.is_some() {
            return if new_targets {
                self.edit_backup(|c| c.duplicate_routine_new_targets(index))
            } else {
                self.edit_backup(|c| c.duplicate_routine_same_targets(index))
            };
        }
        if index >= self.program.paths.len() {
            return Err(tw(W::NoSuchPath).to_owned());
        }
        if new_targets {
            let p = Pattern {
                count_a: 2,
                step_a: DVec3::ZERO,
                count_b: 1,
                step_b: DVec3::ZERO,
                turn_deg: 0.0,
                in_work_object: true,
                separate: true,
                skip: Vec::new(),
            };
            let made = self.pattern_path(index, &p)?;
            return made
                .paths
                .into_iter()
                .next()
                .ok_or_else(|| tw(W::PathEmpty).to_owned());
        }
        let clip = self.copy_paths(&[index])?;
        let pasted = self.paste(
            &clip,
            crate::clipboard::PasteAt {
                path: Some(index),
                pos: None,
            },
        )?;
        pasted
            .paths
            .first()
            .and_then(|&i| self.program.paths.get(i))
            .map(|p| p.name.clone())
            .ok_or_else(|| tw(W::PathEmpty).to_owned())
    }

    /// The copies a pattern would make, each as the polyline of its moves'
    /// destinations (world, mm): the 3D preview before Create copies.
    #[must_use]
    pub fn pattern_preview(&self, index: usize, p: &Pattern) -> Vec<Vec<DVec3>> {
        if p.check().is_err() {
            return Vec::new();
        }
        // The path's destinations in order and each one's work-object axes;
        // the centre is that of its distinct targets (as the copies make).
        let mut points: Vec<(Pose, DQuat)> = Vec::new();
        let mut distinct: Vec<DVec3> = Vec::new();
        if let Some(cell) = &self.cell {
            let Some(r) = cell.build.routines.get(index) else {
                return Vec::new();
            };
            let mut seen: Vec<usize> = Vec::new();
            for m in cell.build.moves.get(r.moves.clone()).unwrap_or(&[]) {
                for t in [m.via, m.target].into_iter().flatten() {
                    let Some(ct) = cell.build.targets.get(t) else {
                        continue;
                    };
                    let Some(w) = ct.world else { continue };
                    if !seen.contains(&t) {
                        seen.push(t);
                        distinct.push(w.translation);
                    }
                    let axes = match ct.frame {
                        crate::imported::FrameRef::Frame(f) if p.in_work_object => cell
                            .build
                            .frames
                            .get(f)
                            .map_or(DQuat::IDENTITY, |fr| fr.world.rotation),
                        _ => DQuat::IDENTITY,
                    };
                    points.push((w, axes));
                }
            }
        } else {
            let Some(path) = self.program.paths.get(index) else {
                return Vec::new();
            };
            let mut seen: Vec<TargetId> = Vec::new();
            for row in &path.rows {
                let ids = match row.kind {
                    MoveKind::Circular { via } => vec![via, row.target],
                    _ => vec![row.target],
                };
                for id in ids {
                    let Some(w) = self.station.target_world_pose(id) else {
                        continue;
                    };
                    if !seen.contains(&id) {
                        seen.push(id);
                        distinct.push(w.translation);
                    }
                    let frame = self
                        .station
                        .targets()
                        .iter()
                        .find(|t| t.id == id)
                        .and_then(|t| t.frame);
                    let axes = match frame {
                        Some(f) if p.in_work_object => self
                            .station
                            .world_pose(f)
                            .map_or(DQuat::IDENTITY, |fw| fw.rotation),
                        _ => DQuat::IDENTITY,
                    };
                    points.push((w, axes));
                }
            }
        }
        if points.is_empty() {
            return Vec::new();
        }
        #[allow(clippy::cast_precision_loss)]
        let centre = distinct.iter().copied().sum::<DVec3>() / distinct.len() as f64;
        p.instances()
            .into_iter()
            .map(|(a, b)| {
                points
                    .iter()
                    .map(|(w, axes)| p.place(*w, centre, *axes, a, b).translation)
                    .collect()
            })
            .collect()
    }

    /// Generate the RAPID code from the visual program and make it the
    /// program's code (the RAPID tab's text).
    ///
    /// # Errors
    /// A sentence when the program cannot be written as RAPID.
    pub fn sync_to_rapid(&mut self) -> Result<(), String> {
        let text = program::generate_source(&self.station, self.robot.as_ref(), &self.program)
            .map_err(|e| e.to_string())?;
        self.rapid = Some(RapidCode {
            synced_from: text.clone(),
            text,
            station_from: None,
        });
        Ok(())
    }

    /// How the RAPID code stands against the visual program.
    #[must_use]
    pub fn rapid_status(&self) -> RapidStatus {
        let Some(code) = &self.rapid else {
            return RapidStatus::NotSynced;
        };
        let now = program::generate_source(&self.station, self.robot.as_ref(), &self.program);
        match now {
            Ok(text) if text != code.synced_from => RapidStatus::VisualChanged,
            Err(_) => RapidStatus::VisualChanged,
            Ok(_)
                if code.text != code.synced_from
                    && code.station_from.as_deref() != Some(code.text.as_str()) =>
            {
                RapidStatus::CodeEdited
            }
            Ok(_) => RapidStatus::InSync,
        }
    }

    /// The code export writes: the synchronized (and edited) RAPID code.
    ///
    /// # Errors
    /// A sentence when the program was never synchronized.
    pub fn rapid_for_export(&self) -> Result<String, String> {
        self.rapid
            .as_ref()
            .map(|c| c.text.clone())
            .ok_or_else(|| tw(W::SyncFirst).to_owned())
    }

    /// A work object from three measured points (world, mm): a station
    /// work object, or with a backup open a `TASK PERS wobjdata` in the
    /// module of the selected routine (`module`). One undo step. Returns
    /// its name.
    ///
    /// # Errors
    /// A sentence when the points do not define a frame, the name is
    /// taken or not a RAPID name, or the backup refuses the edit.
    pub fn work_object_from_points(
        &mut self,
        name: &str,
        points: [DVec3; 3],
        module: Option<usize>,
    ) -> Result<String, String> {
        let frame = frame_from_points(points[0], points[1], points[2])?;
        if self.cell.is_some() {
            let module = module.unwrap_or(0);
            return self.edit_backup(|cell| cell.add_work_object(module, name, frame));
        }
        let (id, auto) = self.add_work_object(frame)?;
        let wanted = name.trim();
        if wanted.is_empty() || wanted == auto {
            return Ok(auto);
        }
        program::check_ident(wanted).map_err(|e| e.to_string())?;
        if self.name_in_use(wanted) {
            // Keep the automatic name rather than fail after adding.
            return Ok(auto);
        }
        if let Some(o) = self.station.object_mut(id) {
            o.name = wanted.to_owned();
        }
        Ok(wanted.to_owned())
    }

    /// Write the program as a package of its own, a `.tar` at `dest` (which
    /// must not exist), needing no controller backup: one folder named
    /// after the file holding the program module in the controller's
    /// layout (`RAPID/TASK1/PROGMOD/<Module>.mod`), a program file beside
    /// it (`<Module>.pgf`, to load the program on the controller), an index
    /// (`BACKINFO/backinfo.txt`: RobotWare version, robot, task T_ROB1 and
    /// its module, so OpenStation opens the package again) and a README.
    /// It is the program only — not a system backup, which holds the
    /// controller's own system files — and says so. The code is the
    /// synchronized RAPID code (synchronized now if it never was).
    ///
    /// # Errors
    /// A sentence when the program cannot be written as RAPID or does not
    /// build, holds a character ISO 8859-1 cannot store, `dest` exists, or
    /// writing fails.
    pub fn write_program_tar(&mut self, dest: &Path) -> Result<ProgramPackage, String> {
        if self.rapid.is_none() {
            self.sync_to_rapid()?;
        }
        let code = self.rapid_for_export()?;
        ensure_builds(&code, &self.program.robotware)?;
        if dest.exists() {
            return Err(fill(tw(W::DestExists), &[&dest.display()]));
        }
        let stem = dest
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "program".to_owned())
            .replace(
                |c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'),
                "_",
            );
        let module = self.program.module_name.clone();
        let module_file = format!("{module}.mod");
        // The station's robot, named as product specifications and backups
        // name it (what `ImportedCell::open` matches when the package is
        // reopened).
        let robot = self
            .robot
            .as_ref()
            .map_or(station_model::robots::IRB4600_40_255.name, |r| {
                r.description.name
            });
        let index = crlf(&format!(
            "# OpenStation program package: the program only, not a controller system backup.\n\
             # Load {module}.pgf on the controller (see README.txt); do not restore this as a backup.\n\
             >>PRODUCTS_ID:\n\
             RobotWare Version: {}\n\
             {robot}\n\
             \n\
             >>TASK1: (T_ROB1,,)\n\
             PROGMOD\\{module_file} @ \n\
             \n\
             >>EOF:\n",
            self.program.robotware
        ));
        let readme = crlf(&fill(
            tw(W::PackageReadme),
            &[
                &module,
                &self.program.robotware,
                &robot,
                &format!("RAPID/TASK1/PROGMOD/{module}.pgf"),
            ],
        ));
        let module_bytes = controller_module_bytes(&code)?;
        let dirs = [
            format!("{stem}/"),
            format!("{stem}/BACKINFO/"),
            format!("{stem}/HOME/"),
            format!("{stem}/RAPID/"),
            format!("{stem}/RAPID/TASK1/"),
            format!("{stem}/RAPID/TASK1/PROGMOD/"),
        ];
        let files: Vec<(String, Vec<u8>)> = vec![
            (format!("{stem}/README.txt"), readme.into_bytes()),
            (format!("{stem}/BACKINFO/backinfo.txt"), index.into_bytes()),
            (
                format!("{stem}/RAPID/TASK1/PROGMOD/{module_file}"),
                module_bytes,
            ),
            (
                format!("{stem}/RAPID/TASK1/PROGMOD/{module}.pgf"),
                program_file(std::slice::from_ref(&module_file)).into_bytes(),
            ),
        ];
        let mut members: Vec<(&str, Option<&[u8]>)> =
            dirs.iter().map(|d| (d.as_str(), None)).collect();
        members.extend(files.iter().map(|(p, d)| (p.as_str(), Some(d.as_slice()))));
        let bytes = backup::tar::build(&members).map_err(|e| e.to_string())?;
        if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        crate::fsutil::write_atomic(dest, &bytes)
            .map_err(|e| format!("{}: {e}", dest.display()))?;
        Ok(ProgramPackage {
            dest: dest.to_path_buf(),
            files: files.into_iter().map(|(p, _)| p).collect(),
        })
    }

    /// Write the RAPID code into a copy of a controller backup (`base`:
    /// its folder or `.tar`) at `dest` (a `.tar`, or a folder). The code
    /// becomes the motion task's program: it replaces the program module
    /// that holds `main` (else the one named like the program's module),
    /// with that module's line endings, and the task's other program
    /// modules leave the copy (files and index lines); system modules,
    /// configuration and every other file stay as they were. Refused when
    /// the task would not build. Returns the outcome and the modules that
    /// left.
    ///
    /// # Errors
    /// A sentence when nothing was synchronized, the backup cannot be
    /// read, has no such module, does not build with the code, or cannot
    /// be written.
    pub fn write_into_backup(
        &self,
        base: &Path,
        dest: &Path,
    ) -> Result<(ExportOutcome, Vec<String>), String> {
        let code = self.rapid_for_export()?;
        let full = ImportedCell::open(base).map_err(|e| e.to_string())?;
        let keep = main_module(&full, &self.program.module_name)
            .ok_or_else(|| tw(W::NoMainModule).to_owned())?;
        let kept_path = full
            .modules
            .get(keep)
            .map(|m| m.path.clone())
            .unwrap_or_default();
        let removed: Vec<String> = full
            .modules
            .iter()
            .enumerate()
            .filter(|(i, m)| *i != keep && m.kind == backup::irc5::ModuleKind::Program)
            .map(|(_, m)| m.file_name.clone())
            .collect();
        let mut cell = full.only_program_module(keep).map_err(|e| e.to_string())?;
        let module = cell
            .modules
            .iter()
            .position(|m| m.path == kept_path)
            .ok_or_else(|| tw(W::NoMainModule).to_owned())?;
        let crlf = cell
            .modules
            .get(module)
            .is_some_and(|m| m.text.contains("\r\n"));
        let text = if crlf {
            code.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            code
        };
        cell.set_module_text(module, text)
            .map_err(|e| e.to_string())?;
        if !cell.build.is_clean() {
            let first = cell
                .build
                .diagnostics
                .iter()
                .find(|d| d.severity == Severity::Error)
                .map(|d| format!("{}: {}", cell.describe_at(d.at), d.message))
                .unwrap_or_default();
            return Err(fill(tw(W::BackupWouldNotBuild), &[&first]));
        }
        let out = cell.export(dest).map_err(|e: CellError| e.to_string())?;
        Ok((out, removed))
    }
}

/// The frame three measured points define (the "3-point" work object
/// calibration): its origin at `origin`, X toward `on_x`, Y in the plane
/// of the three points on `in_xy`'s side, Z = X × Y.
///
/// # Errors
/// A sentence when a point is not finite or the points are (nearly) on one
/// line (closer than 1 mm to it).
pub fn frame_from_points(origin: DVec3, on_x: DVec3, in_xy: DVec3) -> Result<Pose, String> {
    if !(origin.is_finite() && on_x.is_finite() && in_xy.is_finite()) {
        return Err(tw(W::BadNumber).to_owned());
    }
    let x = on_x - origin;
    if x.length() < 1.0 {
        return Err(tw(W::ThreePointsInLine).to_owned());
    }
    let x = x.normalize();
    let v = in_xy - origin;
    let y = v - x * v.dot(x);
    if y.length() < 1.0 {
        return Err(tw(W::ThreePointsInLine).to_owned());
    }
    let y = y.normalize();
    let z = x.cross(y);
    Ok(Pose {
        translation: origin,
        rotation: DQuat::from_mat3(&glam::DMat3::from_cols(x, y, z)).normalize(),
    })
}

/// What [`AppState::write_program_tar`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramPackage {
    /// The `.tar` file.
    pub dest: std::path::PathBuf,
    /// Its files, as stored.
    pub files: Vec<String>,
}

/// The program file (`.pgf`) listing the modules, in order, for loading the
/// program on the controller.
// ASSUMPTION: A38 — the RobotWare 6 program file is this small XML list of
// the program's modules (as RobotStudio and the FlexPendant write it); not
// verified against an ABB manual (docs/decisions.md).
pub(crate) fn program_file(module_files: &[String]) -> String {
    let mut text =
        String::from("<?xml version=\"1.0\" encoding=\"ISO-8859-1\" ?>\r\n<Program>\r\n");
    for file in module_files {
        text.push_str("\t<Module>");
        text.push_str(file);
        text.push_str("</Module>\r\n");
    }
    text.push_str("</Program>\r\n");
    text
}

/// Text with the controller's line ends.
fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// A module's text as the controller's files hold it: CR LF line ends,
/// ISO 8859-1. Used by every export that writes a module for a controller
/// (the program package, the transfer package).
///
/// # Errors
/// A sentence when the text holds a character ISO 8859-1 cannot store.
pub(crate) fn controller_module_bytes(text: &str) -> Result<Vec<u8>, String> {
    encode_text(&crlf(text), TextEncoding::Latin1).ok_or_else(|| tw(W::NotLatin1).to_owned())
}

/// The station's RAPID code builds clean for `robotware`.
///
/// # Errors
/// A sentence naming the first error when it does not.
pub(crate) fn ensure_builds(code: &str, robotware: &str) -> Result<(), String> {
    let built = program::build_source(code.to_owned(), robotware).map_err(|e| e.to_string())?;
    if built.is_clean() {
        return Ok(());
    }
    let first = built
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
        .map(|d| d.message.clone())
        .unwrap_or_default();
    Err(fill(tw(W::CodeDoesNotBuild), &[&first]))
}

/// The backup's program module to replace: the one declaring `main`, else
/// the one named like the program's module.
pub(crate) fn main_module(cell: &ImportedCell, module_name: &str) -> Option<usize> {
    let declares_main = |text: &str| {
        text.lines().any(|l| {
            let words: Vec<String> = l
                .split(|c: char| c.is_whitespace() || c == '(')
                .filter(|w| !w.is_empty())
                .take(3)
                .map(str::to_ascii_lowercase)
                .collect();
            matches!(words.as_slice(), [p, m, ..] if p == "proc" && m == "main")
                || matches!(words.as_slice(), [l, p, m, ..] if l == "local" && p == "proc" && m == "main")
        })
    };
    let program = |m: &&crate::imported::CellModule| m.kind == backup::irc5::ModuleKind::Program;
    cell.modules
        .iter()
        .enumerate()
        .filter(|(_, m)| program(m))
        .find(|(_, m)| declares_main(&m.text))
        .or_else(|| {
            cell.modules
                .iter()
                .enumerate()
                .filter(|(_, m)| program(m))
                .find(|(_, m)| {
                    m.file_name
                        .rsplit_once('.')
                        .map_or(m.file_name.as_str(), |(stem, _)| stem)
                        .eq_ignore_ascii_case(module_name)
                })
        })
        .map(|(i, _)| i)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::imported::write_sample_backup;

    #[test]
    fn three_points_make_a_frame_in_the_station_and_in_a_backup() {
        let o = DVec3::new(1000.0, 100.0, 700.0);
        // X along world Y, the plane the world's YZ plane: Z along −X.
        let f = frame_from_points(
            o,
            o + DVec3::Y * 300.0,
            o + DVec3::Z * 200.0 + DVec3::Y * 50.0,
        )
        .unwrap();
        assert!((f.translation - o).length() < 1e-12);
        assert!((f.rotation * DVec3::X - DVec3::Y).length() < 1e-12);
        assert!((f.rotation * DVec3::Y - DVec3::Z).length() < 1e-12);
        assert!((f.rotation * DVec3::Z - DVec3::X).length() < 1e-12);
        assert!(frame_from_points(o, o + DVec3::X, o + DVec3::X * 2.0).is_err());
        assert!(frame_from_points(o, o, o + DVec3::Y).is_err());

        let mut state = AppState::demo();
        let name = state
            .work_object_from_points("wFixture", [o, o + DVec3::Y * 300.0, o + DVec3::Z], None)
            .unwrap();
        assert_eq!(name, "wFixture");
        let id = state.object_by_name("wFixture").unwrap();
        let w = state.station.world_pose(id).unwrap();
        assert!((w.rotation * DVec3::X - DVec3::Y).length() < 1e-9);

        // In a backup: a TASK PERS wobjdata the build places where measured.
        let root = std::env::temp_dir().join(format!(
            "openstation-wobj3-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let backup = root.join("cell");
        write_sample_backup(&backup).unwrap();
        let mut cell_state = AppState::default();
        cell_state.import_backup(&backup).unwrap();
        let name = cell_state
            .work_object_from_points("wJig", [o, o + DVec3::Y * 300.0, o + DVec3::Z], Some(0))
            .unwrap();
        let cell = cell_state.cell.as_ref().unwrap();
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        let f = cell.build.frames.iter().find(|f| f.name == name).unwrap();
        assert!((f.world.translation - o).length() < 1e-6);
        assert!((f.world.rotation * DVec3::X - DVec3::Y).length() < 1e-6);
        assert!(cell_state.undo().is_ok());
        assert!(!cell_state.cell.as_ref().unwrap().is_changed());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_target_is_created_in_a_work_object_and_undone() {
        let mut state = AppState::demo();
        let wobj = state.object_by_name("wobj_plate").unwrap();
        let local = Pose {
            translation: DVec3::new(10.0, 20.0, 0.0),
            rotation: DQuat::from_rotation_x(std::f64::consts::PI),
        };
        let (id, name) = state.create_target("", local, Some(wobj)).unwrap();
        assert_eq!(name, "Target_50");
        let world = state.station.target_world_pose(id).unwrap();
        let frame = state.station.world_pose(wobj).unwrap();
        assert!((world.translation - frame.compose(local).translation).length() < 1e-9);
        assert!(state.create_target("Target_50", local, None).is_err());
        assert!(state.create_target("2bad", local, None).is_err());
        assert!(state.undo().is_ok());
        assert!(state.station.target_world_pose(id).is_none());
    }

    #[test]
    fn a_new_stations_program_runs_with_its_tool_onto_the_targets_whole_pose() {
        use crate::modeling::NewStation;
        let mut state = AppState::new_station(&NewStation::default()).unwrap();
        let target = Pose {
            translation: DVec3::new(1400.0, 200.0, 700.0),
            rotation: DQuat::from_rotation_z(0.3) * DQuat::from_rotation_x(std::f64::consts::PI),
        };
        let (id, _) = state.create_target("", target, None).unwrap();
        assert!(state.add_move(0, id, MoveKind::Linear));
        let src =
            program::generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap();
        assert!(
            src.contains("PERS tooldata tTool := [TRUE, [[0, 0, 300], [1, 0, 0, 0]]"),
            "{src}"
        );
        assert!(src.contains(", tTool;"), "{src}");
        let robot = state.robot.as_ref().unwrap();
        let sim = program::simulate(&state.station, robot, &state.program).unwrap();
        assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
        let base = state.station.world_pose(robot.base).unwrap();
        let tcp = base
            .compose(kine::fk::flange_pose(
                &robot.model,
                &sim.report.final_joints,
            ))
            .compose(robot.tframe());
        assert!(
            (tcp.translation - target.translation).length() < 0.1,
            "{tcp:?}"
        );
        assert!(tcp.rotation.angle_between(target.rotation) < 1e-3);
        // Teaching there gives the same pose back.
        let joints = sim.report.final_joints;
        let AppState { robot, station, .. } = &mut state;
        robot.as_mut().unwrap().set_joints(station, joints);
        let (taught, _) = state.teach_target(0, MoveKind::Linear, None).unwrap();
        let w = state.station.target_world_pose(taught).unwrap();
        assert!((w.translation - target.translation).length() < 0.1);
        assert!(w.rotation.angle_between(target.rotation) < 1e-3);
    }
    #[test]
    fn a_path_is_nested_in_a_grid_of_shifted_copies() {
        let mut state = AppState::demo();
        let n_targets = state.station.targets().len();
        let rows = state.program.paths[0].rows.clone();
        let p = Pattern {
            count_a: 3,
            step_a: DVec3::new(50.0, 0.0, 0.0),
            count_b: 2,
            step_b: DVec3::new(0.0, 40.0, 0.0),
            ..Pattern::default()
        };
        let made = state.pattern_path(0, &p).unwrap();
        // 6 instances: the original and 5 copies, each its own path.
        assert_eq!(made.paths.len(), 5);
        assert_eq!(made.moves, 5 * rows.len());
        assert_eq!(made.targets, 5 * n_targets);
        // Instance (2, 1) is 100 mm along X and 40 along Y, same turn.
        let last = state.program.paths.last().unwrap().clone();
        let orig = state.station.target_world_pose(rows[0].target).unwrap();
        let copy = state
            .station
            .target_world_pose(last.rows[0].target)
            .unwrap();
        let d = copy.translation - orig.translation;
        assert!((d - DVec3::new(100.0, 40.0, 0.0)).length() < 1e-9, "{d}");
        assert!(copy.rotation.angle_between(orig.rotation) < 1e-9);
        // The MoveC keeps its circle point, copied too.
        if let (MoveKind::Circular { via: a }, MoveKind::Circular { via: b }) =
            (rows[2].kind, last.rows[2].kind)
        {
            assert_ne!(a, b);
        } else {
            panic!("the demo's third move is a MoveC");
        }
        // It all builds and simulates.
        let robot = state.robot.as_ref().unwrap();
        let sim = program::simulate(&state.station, robot, &state.program).unwrap();
        assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
        // One undo step.
        assert!(state.undo().is_ok());
        assert_eq!(state.program.paths.len(), 1);
        assert_eq!(state.station.targets().len(), n_targets);
        // In one path, turned 90° per step about the centre.
        let one = Pattern {
            count_a: 2,
            turn_deg: 90.0,
            separate: false,
            ..Pattern::default()
        };
        state.pattern_path(0, &one).unwrap();
        assert_eq!(state.program.paths[0].rows.len(), 2 * rows.len());
        assert!(
            state
                .pattern_path(
                    0,
                    &Pattern {
                        count_a: 0,
                        ..one.clone()
                    }
                )
                .is_err()
        );
        assert!(
            state
                .pattern_path(
                    0,
                    &Pattern {
                        count_a: 401,
                        ..one
                    }
                )
                .is_err()
        );
    }

    #[test]
    fn a_program_package_tar_is_written_from_nothing_and_opens_again() {
        let mut state = AppState::demo();
        let root = std::env::temp_dir().join(format!(
            "openstation-package-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let dest = root.join("out").join("Plate cell.tar");
        // Never synchronized: the package synchronizes first.
        let pkg = state.write_program_tar(&dest).unwrap();
        assert_eq!(state.rapid_status(), RapidStatus::InSync);
        assert_eq!(
            pkg.files,
            [
                "Plate_cell/README.txt",
                "Plate_cell/BACKINFO/backinfo.txt",
                "Plate_cell/RAPID/TASK1/PROGMOD/MainModule.mod",
                "Plate_cell/RAPID/TASK1/PROGMOD/MainModule.pgf",
            ]
        );
        // OpenStation opens it as a cell: it builds and main runs.
        let mut cell = ImportedCell::open(&dest).unwrap();
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        assert_eq!(cell.task_name, "T_ROB1");
        assert!(cell.robot_modeled);
        let report = cell
            .simulate(&crate::imported::RunSettings::default())
            .unwrap();
        assert!(report.error.is_none(), "{:?}", report.error);
        let module = &cell.modules[0];
        assert!(module.text.contains("\r\n") && !module.text.replace("\r\n", "").contains('\n'));
        // Never over an existing file; code that does not build is refused.
        assert!(state.write_program_tar(&dest).is_err());
        if let Some(c) = state.rapid.as_mut() {
            c.text = c.text.replace("ENDMODULE", "");
        }
        assert!(state.write_program_tar(&root.join("broken.tar")).is_err());
        assert!(!root.join("broken.tar").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rapid_code_is_synchronized_edited_and_written_into_a_backup() {
        let mut state = AppState::demo();
        assert_eq!(state.rapid_status(), RapidStatus::NotSynced);
        assert!(state.rapid_for_export().is_err());
        state.sync_to_rapid().unwrap();
        assert_eq!(state.rapid_status(), RapidStatus::InSync);
        // A hand edit, then a change in the visual program.
        if let Some(code) = state.rapid.as_mut() {
            code.text = code.text.replace("v1000", "v800");
        }
        assert_eq!(state.rapid_status(), RapidStatus::CodeEdited);
        state.program.paths[0].rows[0].speed = "v500".to_owned();
        assert_eq!(state.rapid_status(), RapidStatus::VisualChanged);
        state.sync_to_rapid().unwrap();
        assert_eq!(state.rapid_status(), RapidStatus::InSync);

        // Into the synthetic backup, as a .tar from its folder.
        let root = std::env::temp_dir().join(format!(
            "openstation-workflow-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let base = root.join("cell");
        write_sample_backup(&base).unwrap();
        let dest = root.join("program.tar");
        let (out, removed) = state.write_into_backup(&base, &dest).unwrap();
        assert_eq!(out.changed, ["RAPID/TASK1/PROGMOD/MainModule.mod"]);
        // The sample's other program module left; its system module stayed.
        assert_eq!(removed, ["Seams.mod"]);
        let again = ImportedCell::open(&dest).unwrap();
        let names: Vec<&str> = again.modules.iter().map(|m| m.file_name.as_str()).collect();
        assert_eq!(names, ["MainModule.mod", "Service.sys"]);
        let index = std::fs::read_to_string(base.join("BACKINFO/backinfo.txt")).unwrap();
        assert!(index.contains("Seams.mod"));
        assert!(again.build.is_clean(), "{:#?}", again.build.diagnostics);
        let main = again
            .modules
            .iter()
            .find(|m| m.file_name == "MainModule.mod")
            .unwrap();
        assert!(main.text.contains("MoveJ Target_10, v500, z50, tool0"));
        assert!(main.text.contains("\r\n") && !main.text.replace("\r\n", "").contains('\n'));
        // The demo's main runs from the backup on the virtual controller.
        assert!(again.build.routine_by_name("Path_10").is_some());
        // Refused: a destination that exists.
        assert!(state.write_into_backup(&base, &dest).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
