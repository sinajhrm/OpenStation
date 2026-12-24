//! Undo and redo for everything the user changes in the station — object
//! and target poses, scaled geometry, imports, placed targets, deletions,
//! how an object is displayed — and, in the same order, the opened backup's
//! program edits.
//!
//! Each entry is the operation that takes one change back; applying it
//! yields the operation that redoes it (and the other way round), so one
//! [`AppState::apply_step`] serves both directions. The backup keeps its
//! own text history ([`ImportedCell::undo`]); the journal only orders it
//! among the station's changes ([`Journal::sync_cell`]).

use crate::i18n::{EditText as E, te};
use crate::imported::ImportedCell;
use crate::state::AppState;
use station_model::scene::{DisplayProps, MeshId, ObjectId, Pose, StationObject, Target, TargetId};

/// One reversible operation on the state.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Put an object at this local pose.
    ObjectPose {
        /// The object.
        id: ObjectId,
        /// Its local pose.
        pose: Pose,
    },
    /// Put a station target at this pose in its work object.
    TargetPose {
        /// The target.
        id: TargetId,
        /// Its pose in its work object.
        pose: Pose,
    },
    /// Put a station target in this work object (or the world) at this
    /// pose in it.
    TargetFrame {
        /// The target.
        id: TargetId,
        /// The work object.
        frame: Option<ObjectId>,
        /// Its pose there.
        pose: Pose,
    },
    /// Give an object this mesh (its geometry before or after a scale).
    ObjectMesh {
        /// The object.
        id: ObjectId,
        /// The mesh.
        mesh: Option<MeshId>,
    },
    /// Put a removed object back.
    InsertObject {
        /// Its place in the object list.
        index: usize,
        /// The object.
        object: Box<StationObject>,
    },
    /// Remove an object.
    RemoveObject(ObjectId),
    /// Put a removed target back.
    InsertTarget {
        /// Its place in the target list.
        index: usize,
        /// The target.
        target: Box<Target>,
    },
    /// Remove a target.
    RemoveTarget(TargetId),
    /// Give a station target this name.
    TargetName {
        /// The target.
        id: TargetId,
        /// Its name.
        name: String,
    },
    /// Give a station object this name.
    ObjectName {
        /// The object.
        id: ObjectId,
        /// Its name.
        name: String,
    },
    /// Draw a station object this way (its display mode, whether it is
    /// shown, its opacity and colour).
    ObjectDisplay {
        /// The object.
        id: ObjectId,
        /// How it is drawn.
        display: DisplayProps,
    },
    /// Undo the opened backup's last program edit.
    CellUndo,
    /// Redo the opened backup's last undone program edit.
    CellRedo,
    /// Put this station program back (paths and their rows).
    Program(Box<crate::program::Program>),
    /// Several steps as one: applied in order, undone in reverse.
    Batch(Vec<Step>),
    /// Mount this tool on the robot (`None`: tool0).
    RobotTool(Option<Box<crate::robot::ToolDef>>),
    /// Put these collision settings back (the pairs turned on or off over
    /// the default matrix, and the clearance): the whole value is swapped.
    CollisionMatrix(Box<crate::collision::CollisionSettings>),
    /// Put this I/O model back (signals, scripted inputs, start values,
    /// the station's automatic answer): the whole value is swapped.
    Io(Box<crate::io::IoModel>),
    /// Give the opened backup this automatic answer to waits
    /// ([`ImportedCell::response_s`]).
    CellResponse(Option<f64>),
}

/// A step with what the Edit menu calls it.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    step: Step,
    label: String,
    /// Consecutive records with the same key fold into the first (typing
    /// or dragging a number field), until [`Journal::seal`].
    merge: Option<u64>,
}

/// The undo and redo stacks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Journal {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    sealed: bool,
    /// Counts every change, undo and redo: the work is unsaved while it
    /// differs from what it was at the last save.
    generation: u64,
}

/// Most entries kept; the oldest go first.
const MAX_ENTRIES: usize = 500;

/// Longest label shown for a program edit (characters).
const CELL_LABEL_CHARS: usize = 70;

impl Journal {
    /// Record the step that takes a change just made back. A new change
    /// drops what could be redone.
    pub fn record(&mut self, step: Step, label: impl Into<String>, merge: Option<u64>) {
        self.generation += 1;
        let fold =
            !self.sealed && merge.is_some() && self.undo.last().is_some_and(|e| e.merge == merge);
        self.sealed = false;
        self.redo.retain(|e| e.step == Step::CellRedo);
        // The backup's own redo is dropped by its next edit; station
        // changes drop only the station's.
        if fold {
            return;
        }
        self.undo.push(Entry {
            step,
            label: label.into(),
            merge,
        });
        if self.undo.len() > MAX_ENTRIES {
            self.undo.remove(0);
        }
    }

    /// Make the last `n` recorded steps one (they undo together), labelled
    /// `label`. Backup edits are joined by the backup itself.
    pub fn join_last(&mut self, n: usize, label: impl Into<String>) {
        if n < 2 || self.undo.len() < n {
            return;
        }
        let tail = self.undo.split_off(self.undo.len() - n);
        if tail
            .iter()
            .any(|e| matches!(e.step, Step::CellUndo | Step::CellRedo))
        {
            self.undo.extend(tail);
            return;
        }
        let steps: Vec<Step> = tail.into_iter().rev().map(|e| e.step).collect();
        self.undo.push(Entry {
            step: Step::Batch(steps),
            label: label.into(),
            merge: None,
        });
    }

    /// End merging: the next record is a step of its own (the pointer was
    /// released, a field lost focus).
    pub fn seal(&mut self) {
        self.sealed = true;
    }

    /// What Undo would take back.
    #[must_use]
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|e| e.label.as_str())
    }

    /// What Redo would put back.
    #[must_use]
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|e| e.label.as_str())
    }

    /// A number that changes with every change, undo and redo.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Steps that can be undone.
    #[must_use]
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// Steps that can be redone.
    #[must_use]
    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// Bring the backup's program edits into the journal: an edit made
    /// (or undone) through the backup's own buttons since the last sync is
    /// added (or dropped) here, so Ctrl+Z walks one history.
    pub fn sync_cell(&mut self, cell: Option<&ImportedCell>) {
        let (cu, cr) = cell.map_or((0, 0), |c| (c.undo_depth(), c.redo_depth()));
        let count = |v: &[Entry], s: &Step| v.iter().filter(|e| e.step == *s).count();
        let ju = count(&self.undo, &Step::CellUndo);
        if cu > ju {
            let label = cell
                .and_then(|c| c.edits().last())
                .map_or_else(String::new, |l| shorten(l, CELL_LABEL_CHARS));
            for _ in ju..cu {
                self.undo.push(Entry {
                    step: Step::CellUndo,
                    label: label.clone(),
                    merge: None,
                });
            }
            // A new program edit: nothing undone can come back.
            self.redo.clear();
            self.generation += 1;
        } else if cu < ju {
            drop_last(&mut self.undo, &Step::CellUndo, ju - cu);
            self.generation += 1;
        }
        let jr = count(&self.redo, &Step::CellRedo);
        if cr > jr {
            for _ in jr..cr {
                self.redo.push(Entry {
                    step: Step::CellRedo,
                    label: String::new(),
                    merge: None,
                });
            }
        } else if cr < jr {
            drop_last(&mut self.redo, &Step::CellRedo, jr - cr);
        }
    }

    fn pop_undo(&mut self) -> Option<Entry> {
        self.sealed = true;
        self.generation += 1;
        self.undo.pop()
    }

    fn pop_redo(&mut self) -> Option<Entry> {
        self.sealed = true;
        self.generation += 1;
        self.redo.pop()
    }
}

/// Remove the last `n` entries holding `step`.
fn drop_last(v: &mut Vec<Entry>, step: &Step, mut n: usize) {
    let mut i = v.len();
    while n > 0 && i > 0 {
        i -= 1;
        if v[i].step == *step {
            v.remove(i);
            n -= 1;
        }
    }
}

/// The first `max` characters, with an ellipsis when cut.
fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

impl AppState {
    /// Apply a step, returning the step that reverses it.
    ///
    /// # Errors
    /// A sentence when the step no longer fits the state (its object is
    /// gone, the backup has nothing to undo); nothing changes then.
    pub fn apply_step(&mut self, step: Step) -> Result<Step, String> {
        let gone = || te(E::StepGone).to_owned();
        match step {
            Step::RobotTool(tool) => {
                let robot = self.robot.as_mut().ok_or_else(gone)?;
                let before = robot.tool.clone().map(Box::new);
                robot.set_tool(&mut self.station, tool.map(|t| *t))?;
                Ok(Step::RobotTool(before))
            }
            Step::ObjectPose { id, pose } => {
                let obj = self.station.object_mut(id).ok_or_else(gone)?;
                let before = std::mem::replace(&mut obj.local_pose, pose);
                Ok(Step::ObjectPose { id, pose: before })
            }
            Step::TargetPose { id, pose } => {
                let before = self.station.set_target_pose(id, pose).ok_or_else(gone)?;
                Ok(Step::TargetPose { id, pose: before })
            }
            Step::TargetFrame { id, frame, pose } => {
                let (frame_was, pose_was) = self
                    .station
                    .set_target_frame(id, frame, pose)
                    .ok_or_else(gone)?;
                Ok(Step::TargetFrame {
                    id,
                    frame: frame_was,
                    pose: pose_was,
                })
            }
            Step::ObjectMesh { id, mesh } => {
                let before = self
                    .station
                    .set_object_mesh(id, mesh)
                    .map_err(|e| e.to_string())?;
                Ok(Step::ObjectMesh { id, mesh: before })
            }
            Step::InsertObject { index, object } => {
                let id = object.id;
                self.station
                    .insert_object(index, *object)
                    .map_err(|e| e.to_string())?;
                Ok(Step::RemoveObject(id))
            }
            Step::RemoveObject(id) => {
                let (index, object) = self.station.remove_object(id).map_err(|e| e.to_string())?;
                if self.selected == Some(id) {
                    self.selected = None;
                }
                Ok(Step::InsertObject {
                    index,
                    object: Box::new(object),
                })
            }
            Step::InsertTarget { index, target } => {
                let id = target.id;
                self.station
                    .insert_target(index, *target)
                    .map_err(|e| e.to_string())?;
                Ok(Step::RemoveTarget(id))
            }
            Step::RemoveTarget(id) => {
                if let Some(rows) = self.rows_using(id) {
                    return Err(te(E::RowsUseTarget).replacen("{}", &rows.to_string(), 1));
                }
                let (index, target) = self.station.remove_target(id).ok_or_else(gone)?;
                Ok(Step::InsertTarget {
                    index,
                    target: Box::new(target),
                })
            }
            Step::TargetName { id, name } => {
                let before = self.station.rename_target(id, &name).ok_or_else(gone)?;
                Ok(Step::TargetName { id, name: before })
            }
            Step::ObjectName { id, name } => {
                let obj = self.station.object_mut(id).ok_or_else(gone)?;
                let before = std::mem::replace(&mut obj.name, name);
                Ok(Step::ObjectName { id, name: before })
            }
            Step::ObjectDisplay { id, display } => {
                let obj = self.station.object_mut(id).ok_or_else(gone)?;
                let before = std::mem::replace(&mut obj.display, display);
                Ok(Step::ObjectDisplay {
                    id,
                    display: before,
                })
            }
            Step::CellUndo => {
                let cell = self.cell.as_mut().ok_or_else(gone)?;
                cell.undo().map_err(|e| e.to_string())?;
                Ok(Step::CellRedo)
            }
            Step::CellRedo => {
                let cell = self.cell.as_mut().ok_or_else(gone)?;
                cell.redo().map_err(|e| e.to_string())?;
                Ok(Step::CellUndo)
            }
            Step::Program(program) => {
                let before = std::mem::replace(&mut self.program, *program);
                Ok(Step::Program(Box::new(before)))
            }
            Step::CollisionMatrix(settings) => {
                let before = std::mem::replace(&mut self.collision, *settings);
                Ok(Step::CollisionMatrix(Box::new(before)))
            }
            Step::Io(model) => {
                let before = std::mem::replace(&mut self.io, *model);
                Ok(Step::Io(Box::new(before)))
            }
            Step::CellResponse(response) => {
                let cell = self.cell.as_mut().ok_or_else(gone)?;
                let before = std::mem::replace(&mut cell.response_s, response);
                Ok(Step::CellResponse(before))
            }
            Step::Batch(steps) => {
                let mut inverses: Vec<Step> = Vec::with_capacity(steps.len());
                for step in steps {
                    match self.apply_step(step) {
                        Ok(inverse) => inverses.push(inverse),
                        Err(e) => {
                            // Take back what was applied: all or nothing.
                            for inverse in inverses.into_iter().rev() {
                                let _ = self.apply_step(inverse);
                            }
                            return Err(e);
                        }
                    }
                }
                inverses.reverse();
                Ok(Step::Batch(inverses))
            }
        }
    }

    /// How many program rows use a station target (as destination or circle
    /// point), when any do.
    #[must_use]
    pub fn rows_using(&self, id: TargetId) -> Option<usize> {
        let n = self.program.rows_using(id);
        (n > 0).then_some(n)
    }

    /// Undo the last change. Returns what was undone.
    ///
    /// # Errors
    /// A sentence when there is nothing to undo or the step failed (it is
    /// dropped then: the state it belonged to is gone).
    pub fn undo(&mut self) -> Result<String, String> {
        self.journal.sync_cell(self.cell.as_ref());
        let entry = self
            .journal
            .pop_undo()
            .ok_or_else(|| te(E::NothingToUndo).to_owned())?;
        let label = if entry.step == Step::CellUndo {
            self.cell
                .as_ref()
                .and_then(|c| c.edits().last())
                .map_or_else(|| entry.label.clone(), |l| shorten(l, CELL_LABEL_CHARS))
        } else {
            entry.label.clone()
        };
        let inverse = self.apply_step(entry.step)?;
        self.journal.redo.push(Entry {
            step: inverse,
            label: label.clone(),
            merge: None,
        });
        // The backup's own counts moved with the step.
        self.journal.sync_cell(self.cell.as_ref());
        Ok(label)
    }

    /// Redo the last undone change. Returns what was redone.
    ///
    /// # Errors
    /// A sentence when there is nothing to redo or the step failed.
    pub fn redo(&mut self) -> Result<String, String> {
        self.journal.sync_cell(self.cell.as_ref());
        let entry = self
            .journal
            .pop_redo()
            .ok_or_else(|| te(E::NothingToRedo).to_owned())?;
        let label = entry.label.clone();
        let inverse = self.apply_step(entry.step)?;
        let label = if inverse == Step::CellUndo {
            self.cell
                .as_ref()
                .and_then(|c| c.edits().last())
                .map_or(label, |l| shorten(l, CELL_LABEL_CHARS))
        } else {
            label
        };
        self.journal.undo.push(Entry {
            step: inverse,
            label: label.clone(),
            merge: None,
        });
        self.journal.sync_cell(self.cell.as_ref());
        Ok(label)
    }

    /// Take back the merge with this key — what a slider or colour being
    /// dragged has changed — when it is the last change, and forget it (it
    /// cannot be redone). A drag sealed half-way left two steps with the
    /// key, one on the other: both go. The window does this when a drag
    /// ends, then makes the whole change again as one command, so the
    /// Command line shows it. `false` when the last change is not that
    /// merge (nothing changes then) or its objects are gone.
    pub(crate) fn take_back_merged(&mut self, key: u64) -> bool {
        let ours = |j: &Journal| j.undo.last().is_some_and(|e| e.merge == Some(key));
        if !ours(&self.journal) {
            return false;
        }
        while ours(&self.journal) {
            let Some(entry) = self.journal.pop_undo() else {
                break;
            };
            if self.apply_step(entry.step).is_err() {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use glam::DVec3;

    #[test]
    fn a_pose_change_undoes_and_redoes_and_number_drags_fold() {
        let mut state = AppState::demo();
        let id = state.object_by_name("Table").unwrap();
        let start = state.station.object(id).unwrap().local_pose;
        let moved = |x: f64| Pose {
            translation: start.translation + DVec3::new(x, 0.0, 0.0),
            rotation: start.rotation,
        };
        // A field dragged through three values is one step.
        for x in [10.0, 20.0, 30.0] {
            assert!(state.set_object_pose_merged(id, moved(x), 7));
        }
        state.journal.seal();
        assert!(state.set_object_pose(id, moved(50.0)));
        assert_eq!(state.journal.undo_len(), 2);
        let pose = |s: &AppState| s.station.object(id).unwrap().local_pose;
        state.undo().unwrap();
        assert_eq!(pose(&state), moved(30.0));
        state.undo().unwrap();
        assert_eq!(pose(&state), start);
        assert!(state.undo().is_err());
        state.redo().unwrap();
        assert_eq!(pose(&state), moved(30.0));
        // A new change drops the redo.
        state.set_object_pose(id, moved(1.0));
        assert!(state.redo().is_err());
    }

    #[test]
    fn a_deleted_part_comes_back_and_a_used_target_stays() {
        let mut state = AppState::demo();
        let plate = state.object_by_name("Plate").unwrap();
        let names = |s: &AppState| -> Vec<String> {
            s.station.objects().iter().map(|o| o.name.clone()).collect()
        };
        let before = names(&state);
        state.delete_object(plate).unwrap();
        assert!(!names(&state).contains(&"Plate".to_owned()));
        state.undo().unwrap();
        assert_eq!(names(&state), before);
        state.redo().unwrap();
        assert!(!names(&state).contains(&"Plate".to_owned()));
        // The demo program uses its targets: they are not deleted.
        let t = state.target_by_name("Target_20").unwrap();
        let err = state.delete_target(t).unwrap_err();
        assert!(err.contains("program row"), "{err}");
    }

    #[test]
    fn collision_matrix_step_undoes_and_redoes() {
        use crate::collision::CollisionSettings;
        use kine::collide::BodyKey;
        let mut state = AppState::demo();
        let start = state.collision.clone();
        assert_eq!(start, CollisionSettings::default());
        let first = CollisionSettings {
            overrides: vec![(BodyKey::Tool, BodyKey::Object(7), false)],
            clearance_mm: 0.0,
        };
        let second = CollisionSettings {
            overrides: vec![
                (BodyKey::Tool, BodyKey::Object(7), false),
                (BodyKey::Link(2), BodyKey::Link(0), true),
            ],
            clearance_mm: 8.5,
        };
        assert!(state.set_collision_settings(first.clone(), "Collisions: off"));
        assert!(state.set_collision_settings(second.clone(), "Collisions: on"));
        // The same value again is no change and no step.
        assert!(!state.set_collision_settings(second.clone(), "again"));
        assert_eq!(state.journal.undo_len(), 2);
        assert_eq!(state.journal.undo_label(), Some("Collisions: on"));
        state.undo().unwrap();
        assert_eq!(state.collision, first);
        state.undo().unwrap();
        assert_eq!(state.collision, start);
        state.redo().unwrap();
        assert_eq!(state.collision, first);
        state.redo().unwrap();
        assert_eq!(state.collision, second);
        assert!(state.redo().is_err());
    }
}
