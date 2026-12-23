//! Moving, turning and scaling things in 3D with the gizmo: station parts
//! and fixtures, station targets and work objects, and an opened backup's
//! targets, work objects and whole paths.
//!
//! A drag previews live and commits on release as one undo step. Station
//! things move during the drag; a backup's target or work object is a
//! literal in the program text, so it is drawn at its preview pose and
//! patched once, on release ([`ImportedCell::set_target_world`],
//! [`ImportedCell::set_frame_user`]). A scale is baked into a scaled copy
//! of the part's mesh on release (meshes are shared and append-only), so
//! the part's frame, targets and exact circles stay exact.
//!
//! [`ImportedCell::set_target_world`]: crate::imported::ImportedCell::set_target_world
//! [`ImportedCell::set_frame_user`]: crate::imported::ImportedCell::set_frame_user

use crate::i18n::{EditText as E, te};
use crate::journal::Step;
use crate::state::AppState;
use glam::{DMat3, DVec2, DVec3};
use station_model::scene::{ObjectId, ObjectKind, Pose, TargetId};
use viewport::gizmo::{Change, Drag, Gizmo, Handle, Mode, Steps};

/// Something the gizmo can grab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Subject {
    /// A station object (part, fixture, obstacle, work object).
    Object(ObjectId),
    /// A station target.
    Target(TargetId),
    /// A target of the opened backup (index into its build).
    CellTarget(usize),
    /// A work object of the opened backup (index into its build).
    CellFrame(usize),
    /// A whole path of the opened backup: every target its routine's moves
    /// use, grabbed at their centre (index into its build's routines).
    CellRoutine(usize),
}

/// Which axes the gizmo shows for Move and Rotate (Scale always uses the
/// subject's own).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Space {
    /// The world's X, Y, Z.
    #[default]
    World,
    /// The subject's own axes.
    Local,
}

/// A drag in progress.
#[derive(Debug, Clone, PartialEq)]
pub struct Transform {
    subject: Subject,
    drag: Drag,
    /// The subject's world pose when the drag began.
    start_world: Pose,
    /// Its pose in its parent (object) or work object (target) then.
    start_local: Pose,
    change: Option<Change>,
}

/// What a drag in progress shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Preview {
    /// What is dragged.
    pub subject: Subject,
    /// Where it was when the drag began (world).
    pub start: Pose,
    /// Where it is now (world).
    pub world: Pose,
    /// Its scale so far along its own axes (Scale; ones otherwise).
    pub scale: DVec3,
    /// The change so far, when the pointer has moved.
    pub change: Option<Change>,
}

/// Smallest change that counts as one (mm, radians, scale factor).
const NO_CHANGE: f64 = 1e-9;

fn fill(template: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = template.to_owned();
    for a in args {
        out = out.replacen("{}", &a.to_string(), 1);
    }
    out
}

/// A world vector as `[x, y, z]` with one decimal.
fn vec_text(v: DVec3) -> String {
    format!("[{:.1}, {:.1}, {:.1}]", v.x, v.y, v.z)
}

/// The words for one change ("by [10.0, 0.0, 0.0] mm", "by 15.0° about
/// Z", "× 2.000").
#[must_use]
pub fn change_text(change: Change) -> String {
    match change {
        Change::Move(d) => fill(te(E::ChangeMove), &[&vec_text(d)]),
        Change::Rotate { axis, angle } => {
            let deg = angle.to_degrees();
            // About a world axis, named (a turn about −Z is a negative
            // turn about Z); otherwise about the axis vector.
            let named = [("X", DVec3::X), ("Y", DVec3::Y), ("Z", DVec3::Z)]
                .iter()
                .find_map(|(n, a)| {
                    let d = axis.dot(*a);
                    (d.abs() > 1.0 - 1e-9).then_some((*n, d.signum()))
                });
            match named {
                Some((n, sign)) => fill(te(E::ChangeRotate), &[&format!("{:.1}", deg * sign), &n]),
                None => fill(
                    te(E::ChangeRotate),
                    &[&format!("{deg:.1}"), &vec_text(axis)],
                ),
            }
        }
        Change::Scale(s) => {
            if (s.x - s.y).abs() < NO_CHANGE && (s.y - s.z).abs() < NO_CHANGE {
                fill(te(E::ChangeScaleUniform), &[&format!("{:.3}", s.x)])
            } else {
                fill(
                    te(E::ChangeScale),
                    &[&format!("[{:.3}, {:.3}, {:.3}]", s.x, s.y, s.z)],
                )
            }
        }
    }
}

fn is_small(change: Change) -> bool {
    match change {
        Change::Move(d) => d.length() < NO_CHANGE,
        Change::Rotate { angle, .. } => angle.abs() < NO_CHANGE,
        Change::Scale(s) => (s - DVec3::ONE).abs().max_element() < NO_CHANGE,
    }
}

impl AppState {
    /// The subject's world pose, when it has one.
    #[must_use]
    pub fn subject_world(&self, s: Subject) -> Option<Pose> {
        match s {
            Subject::Object(id) => self.station.world_pose(id),
            Subject::Target(id) => self.station.target_world_pose(id),
            Subject::CellTarget(i) => self.cell.as_ref()?.build.targets.get(i)?.world,
            Subject::CellFrame(i) => self.cell.as_ref()?.build.frames.get(i).map(|f| f.world),
            Subject::CellRoutine(i) => self.cell.as_ref()?.routine_centre(i).map(|c| Pose {
                translation: c,
                rotation: glam::DQuat::IDENTITY,
            }),
        }
    }

    /// The subject's name as the user sees it.
    #[must_use]
    pub fn subject_name(&self, s: Subject) -> String {
        let name = match s {
            Subject::Object(id) => self.station.object(id).map(|o| o.name.clone()),
            Subject::Target(id) => self
                .station
                .targets()
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.name.clone()),
            Subject::CellTarget(i) => self
                .cell
                .as_ref()
                .and_then(|c| c.build.targets.get(i))
                .map(|t| t.name.clone()),
            Subject::CellFrame(i) => self
                .cell
                .as_ref()
                .and_then(|c| c.build.frames.get(i))
                .map(|f| f.name.clone()),
            Subject::CellRoutine(i) => self
                .cell
                .as_ref()
                .and_then(|c| c.build.routines.get(i))
                .map(|r| r.name.clone()),
        };
        name.unwrap_or_default()
    }

    /// Why the subject cannot be dragged in this mode, or `None` when it
    /// can.
    #[must_use]
    pub fn transform_refusal(&self, s: Subject, mode: Mode) -> Option<String> {
        let name = self.subject_name(s);
        match s {
            Subject::Object(id) => {
                let obj = self.station.object(id)?;
                if matches!(
                    obj.kind,
                    ObjectKind::Robot | ObjectKind::RobotLink | ObjectKind::Tool
                ) {
                    return Some(fill(te(E::RefuseRobot), &[&name]));
                }
                if mode == Mode::Scale && obj.mesh.is_none() {
                    return Some(fill(te(E::RefuseScaleNoMesh), &[&name]));
                }
                None
            }
            Subject::Target(_)
            | Subject::CellTarget(_)
            | Subject::CellFrame(_)
            | Subject::CellRoutine(_)
                if mode == Mode::Scale =>
            {
                Some(fill(te(E::RefuseScaleKind), &[&name]))
            }
            Subject::CellRoutine(i) => {
                let cell = self.cell.as_ref()?;
                let targets = cell.routine_targets(i);
                let all = |f: &dyn Fn(&crate::imported::CellTarget) -> bool| {
                    targets
                        .iter()
                        .filter_map(|t| cell.build.targets.get(*t))
                        .all(f)
                };
                if targets.is_empty() {
                    Some(fill(te(E::RefusePathEmpty), &[&name]))
                } else if !all(&|t| t.editable) {
                    Some(fill(te(E::RefuseCellLiteral), &[&name]))
                } else if !all(&|t| t.world.is_some()) {
                    Some(fill(te(E::RefuseUnplaced), &[&name]))
                } else {
                    None
                }
            }
            Subject::Target(id) => self
                .station
                .target_world_pose(id)
                .is_none()
                .then(|| fill(te(E::RefuseUnplaced), &[&name])),
            Subject::CellTarget(i) => {
                let t = self.cell.as_ref()?.build.targets.get(i)?;
                if !t.editable {
                    Some(fill(te(E::RefuseCellLiteral), &[&name]))
                } else if t.world.is_none() {
                    Some(fill(te(E::RefuseUnplaced), &[&name]))
                } else {
                    None
                }
            }
            Subject::CellFrame(i) => {
                let f = self.cell.as_ref()?.build.frames.get(i)?;
                if f.robhold {
                    Some(fill(te(E::RefuseFrameHeld), &[&name]))
                } else if !f.editable {
                    Some(fill(te(E::RefuseCellLiteral), &[&name]))
                } else {
                    None
                }
            }
        }
    }

    /// The gizmo for a subject: at its origin, with world or its own axes
    /// (Scale: always its own). `None` when it cannot be dragged.
    #[must_use]
    pub fn gizmo_for(&self, s: Subject, mode: Mode, space: Space) -> Option<Gizmo> {
        if self.transform_refusal(s, mode).is_some() {
            return None;
        }
        let world = self.subject_world(s)?;
        let axes = if mode == Mode::Scale || space == Space::Local {
            let m = DMat3::from_quat(world.rotation);
            [m.x_axis, m.y_axis, m.z_axis]
        } else {
            [DVec3::X, DVec3::Y, DVec3::Z]
        };
        Some(Gizmo {
            origin: world.translation,
            axes,
            mode,
        })
    }

    /// Start dragging `handle` of the subject's gizmo from the pointer at
    /// `pixel` (viewport pixels, `size` the viewport). False when the
    /// subject or handle cannot be dragged from this view.
    pub fn begin_transform(
        &mut self,
        s: Subject,
        mode: Mode,
        space: Space,
        handle: Handle,
        pixel: DVec2,
        size: DVec2,
    ) -> bool {
        let Some(gizmo) = self.gizmo_for(s, mode, space) else {
            return false;
        };
        let Some(drag) = Drag::begin(gizmo, handle, &self.camera, size, pixel) else {
            return false;
        };
        let Some(start_world) = self.subject_world(s) else {
            return false;
        };
        let start_local = match s {
            Subject::Object(id) => self.station.object(id).map(|o| o.local_pose),
            Subject::Target(id) => self
                .station
                .targets()
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.pose),
            Subject::CellTarget(_) | Subject::CellFrame(_) | Subject::CellRoutine(_) => {
                Some(start_world)
            }
        };
        let Some(start_local) = start_local else {
            return false;
        };
        self.transform = Some(Transform {
            subject: s,
            drag,
            start_world,
            start_local,
            change: None,
        });
        true
    }

    /// A drag is in progress.
    #[must_use]
    pub fn transforming(&self) -> bool {
        self.transform.is_some()
    }

    /// Follow the pointer: the change so far (snapped to `steps` when
    /// given). Station things move at once; a backup's are previewed.
    pub fn drag_transform(
        &mut self,
        pixel: DVec2,
        size: DVec2,
        steps: Option<Steps>,
    ) -> Option<Change> {
        let camera = self.camera;
        let t = self.transform.as_mut()?;
        if let Some(change) = t.drag.update(&camera, size, pixel, steps) {
            t.change = Some(change);
        }
        let (subject, change) = (t.subject, t.change?);
        let world = change.apply(t.start_world, t.drag.gizmo().origin);
        match (subject, change) {
            (_, Change::Scale(_)) => {}
            (Subject::Object(id), _) => self.place_object_world(id, world),
            (Subject::Target(id), _) => {
                self.station.set_target_world_pose(id, world);
            }
            (Subject::CellTarget(_) | Subject::CellFrame(_) | Subject::CellRoutine(_), _) => {}
        }
        Some(change)
    }

    /// What the drag in progress shows: where its subject is now.
    #[must_use]
    pub fn transform_preview(&self) -> Option<Preview> {
        let t = self.transform.as_ref()?;
        let (world, scale) = match t.change {
            Some(Change::Scale(s)) => (t.start_world, s),
            Some(c) => (c.apply(t.start_world, t.drag.gizmo().origin), DVec3::ONE),
            None => (t.start_world, DVec3::ONE),
        };
        Some(Preview {
            subject: t.subject,
            start: t.start_world,
            world,
            scale,
            change: t.change,
        })
    }

    /// The handle being dragged.
    #[must_use]
    pub fn transform_handle(&self) -> Option<Handle> {
        self.transform.as_ref().map(|t| t.drag.handle())
    }

    /// Put things back as they were before the drag (Esc).
    pub fn cancel_transform(&mut self) {
        let Some(t) = self.transform.take() else {
            return;
        };
        self.restore(&t);
    }

    fn restore(&mut self, t: &Transform) {
        match t.subject {
            Subject::Object(id) => {
                if let Some(o) = self.station.object_mut(id) {
                    o.local_pose = t.start_local;
                }
            }
            Subject::Target(id) => {
                self.station.set_target_pose(id, t.start_local);
            }
            Subject::CellTarget(_) | Subject::CellFrame(_) | Subject::CellRoutine(_) => {}
        }
    }

    /// End the drag: commit what it did as one undo step. Returns the
    /// status line, `None` when nothing changed.
    ///
    /// # Errors
    /// A sentence when the change cannot be kept (the backup's program
    /// would not build, …); the subject is back where it was then.
    pub fn finish_transform(&mut self) -> Result<Option<String>, String> {
        let Some(t) = self.transform.take() else {
            return Ok(None);
        };
        let Some(change) = t.change.filter(|c| !is_small(*c)) else {
            self.restore(&t);
            return Ok(None);
        };
        let name = self.subject_name(t.subject);
        let what = change_text(change);
        let label_key = match change {
            Change::Move(_) => E::JournalMove,
            Change::Rotate { .. } => E::JournalRotate,
            Change::Scale(_) => E::JournalScale,
        };
        let label = fill(te(label_key), &[&name]);
        let world = change.apply(t.start_world, t.drag.gizmo().origin);
        match (t.subject, change) {
            (Subject::Object(id), Change::Scale(s)) => {
                let note = self.scale_object(id, s)?;
                Ok(Some(format!("{label} {what}.{note}")))
            }
            (Subject::Object(id), _) => {
                self.journal.record(
                    Step::ObjectPose {
                        id,
                        pose: t.start_local,
                    },
                    label.clone(),
                    None,
                );
                Ok(Some(format!("{label} {what}.")))
            }
            (Subject::Target(id), _) => {
                self.journal.record(
                    Step::TargetPose {
                        id,
                        pose: t.start_local,
                    },
                    label.clone(),
                    None,
                );
                Ok(Some(format!("{label} {what}.")))
            }
            (Subject::CellTarget(i), _) => {
                let cell = self.cell.as_mut().ok_or_else(String::new)?;
                cell.set_target_world(i, world)
                    .map_err(|e| fill(te(E::CellEditFailed), &[&name, &e]))?;
                self.journal.sync_cell(self.cell.as_ref());
                Ok(Some(fill(te(E::CellPatched), &[&label, &what])))
            }
            (Subject::CellFrame(i), _) => {
                let cell = self.cell.as_mut().ok_or_else(String::new)?;
                let object = cell
                    .build
                    .frames
                    .get(i)
                    .map(|f| f.object)
                    .ok_or_else(String::new)?;
                // world = user ∘ object, so user = world ∘ object⁻¹.
                let user = world.compose(object.inverse());
                cell.set_frame_user(i, user)
                    .map_err(|e| fill(te(E::CellEditFailed), &[&name, &e]))?;
                self.journal.sync_cell(self.cell.as_ref());
                Ok(Some(fill(te(E::CellPatched), &[&label, &what])))
            }
            (Subject::CellRoutine(i), _) => {
                // The path's frame went from `start_world` to `world`:
                // every target follows by the same rigid motion.
                let delta = world.compose(t.start_world.inverse());
                let n = self
                    .backup_transform_routine(i, delta)
                    .map_err(|e| fill(te(E::CellEditFailed), &[&name, &e]))?;
                Ok(Some(fill(te(E::CellPathPatched), &[&label, &what, &n])))
            }
        }
    }

    /// The rigid motion a drag in progress gives a backup's whole path
    /// (world coordinates), for drawing its ghost.
    #[must_use]
    pub fn path_drag_delta(&self) -> Option<(usize, Pose)> {
        let t = self.transform.as_ref()?;
        let Subject::CellRoutine(i) = t.subject else {
            return None;
        };
        let change = t.change?;
        let world = change.apply(t.start_world, t.drag.gizmo().origin);
        Some((i, world.compose(t.start_world.inverse())))
    }

    /// Put an object at a world pose (its local pose under its parent),
    /// without an undo step: the drag records one when it ends.
    fn place_object_world(&mut self, id: ObjectId, world: Pose) {
        let parent = self
            .station
            .object(id)
            .and_then(|o| o.parent)
            .and_then(|p| self.station.world_pose(p))
            .unwrap_or(Pose::IDENTITY);
        if let Some(o) = self.station.object_mut(id)
            && world.translation.is_finite()
            && world.rotation.is_finite()
        {
            o.local_pose = parent.inverse().compose(world);
        }
    }

    /// Scale an object's geometry by `factors` along its own axes: a scaled
    /// copy of its mesh (with the exact circles that stay circles), as one
    /// undo step. Returns a note for the status line ("" or why exact
    /// circles were dropped).
    ///
    /// # Errors
    /// A sentence when the object has no mesh or the factors are not
    /// positive and finite.
    pub fn scale_object(&mut self, id: ObjectId, factors: DVec3) -> Result<String, String> {
        let name = self
            .station
            .object(id)
            .map(|o| o.name.clone())
            .unwrap_or_default();
        let mesh_id = self
            .station
            .object(id)
            .and_then(|o| o.mesh)
            .ok_or_else(|| fill(te(E::RefuseScaleNoMesh), &[&name]))?;
        if !(factors.is_finite() && factors.min_element() > 0.0) {
            return Err(fill(te(E::ScaleBadFactors), &[&vec_text(factors)]));
        }
        let mesh = self
            .station
            .mesh(mesh_id)
            .ok_or_else(|| fill(te(E::RefuseScaleNoMesh), &[&name]))?;
        let scaled = mesh.scaled(factors).map_err(|e| e.to_string())?;
        let circles = self.station.circles(mesh_id);
        let kept: Vec<_> = circles.iter().filter_map(|c| c.scaled(factors)).collect();
        let dropped = circles.len() - kept.len();
        let new_mesh = self.station.add_mesh_with_circles(scaled, kept);
        let old = self
            .station
            .set_object_mesh(id, Some(new_mesh))
            .map_err(|e| e.to_string())?;
        let label = fill(te(E::JournalScale), &[&name]);
        self.journal
            .record(Step::ObjectMesh { id, mesh: old }, label, None);
        Ok(if dropped > 0 {
            fill(te(E::ScaleCirclesDropped), &[&dropped])
        } else {
            String::new()
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use viewport::camera::ViewPreset;

    const SIZE: DVec2 = DVec2::new(1000.0, 800.0);

    /// The demo station seen from the top, centred on `at`.
    fn top_view(state: &mut AppState, at: DVec3) {
        state.camera.target = at;
        state.camera.set_preset(ViewPreset::Top);
    }

    #[test]
    fn a_part_dragged_along_y_moves_live_and_undoes_as_one_step() {
        let mut state = AppState::demo();
        let plate = state.object_by_name("Plate").unwrap();
        let start = state.station.world_pose(plate).unwrap();
        top_view(&mut state, start.translation);
        let g = state
            .gizmo_for(Subject::Object(plate), Mode::Move, Space::World)
            .unwrap();
        let layout = g.layout(&state.camera, SIZE).unwrap();
        let c = layout.centre;
        assert!(state.begin_transform(
            Subject::Object(plate),
            Mode::Move,
            Space::World,
            Handle::Axis(1),
            c + DVec2::new(40.0, 0.0),
            SIZE,
        ));
        for x in [60.0, 90.0, 136.0] {
            state.drag_transform(c + DVec2::new(x, 0.0), SIZE, None);
        }
        // Live: the plate is already there, one axis length along +Y.
        let live = state.station.world_pose(plate).unwrap();
        assert!((live.translation.y - start.translation.y - layout.length).abs() < 1e-6);
        assert_eq!(live.translation.x, start.translation.x);
        let status = state.finish_transform().unwrap().unwrap();
        assert!(status.starts_with("Move Plate"), "{status}");
        assert_eq!(state.journal.undo_len(), 1);
        state.undo().unwrap();
        assert_eq!(state.station.world_pose(plate).unwrap(), start);
    }

    #[test]
    fn esc_puts_a_turned_part_back_and_a_robot_is_refused() {
        let mut state = AppState::demo();
        let table = state.object_by_name("Table").unwrap();
        let start = state.station.object(table).unwrap().local_pose;
        top_view(&mut state, start.translation);
        let g = state
            .gizmo_for(Subject::Object(table), Mode::Rotate, Space::World)
            .unwrap();
        let c = g.layout(&state.camera, SIZE).unwrap().centre;
        let r = viewport::gizmo::AXIS_PX;
        assert!(state.begin_transform(
            Subject::Object(table),
            Mode::Rotate,
            Space::World,
            Handle::Ring(2),
            c + DVec2::new(r, 0.0),
            SIZE,
        ));
        let ch = state
            .drag_transform(c + DVec2::new(0.0, -r), SIZE, None)
            .unwrap();
        assert!(
            matches!(ch, Change::Rotate { angle, .. } if (angle - std::f64::consts::FRAC_PI_2).abs() < 1e-9)
        );
        assert_ne!(state.station.object(table).unwrap().local_pose, start);
        state.cancel_transform();
        assert_eq!(state.station.object(table).unwrap().local_pose, start);
        assert_eq!(state.journal.undo_len(), 0);

        let robot = state.robot.as_ref().unwrap().base;
        assert!(
            state
                .transform_refusal(Subject::Object(robot), Mode::Move)
                .is_some()
        );
        assert!(
            state
                .gizmo_for(Subject::Object(robot), Mode::Move, Space::World)
                .is_none()
        );
    }

    #[test]
    fn a_scale_is_baked_into_a_new_mesh_and_undone() {
        let mut state = AppState::demo();
        state.add_demo_step_plate().unwrap();
        let part = state.object_by_name("PlasmaPlate").unwrap();
        let mesh = state.station.object(part).unwrap().mesh.unwrap();
        let circles = state.station.circles(mesh).len();
        assert!(circles > 0);
        let size = |s: &AppState| {
            let m = s.station.object(part).unwrap().mesh.unwrap();
            s.station.mesh(m).unwrap().bounds().unwrap().size()
        };
        let before = size(&state);
        // Inches to millimetres: uniform, the holes stay exact.
        let note = state.scale_object(part, DVec3::splat(25.4)).unwrap();
        assert!(note.is_empty());
        let after = size(&state);
        assert!((after.x - before.x * 25.4).abs() < 1e-2, "{after:?}");
        let new_mesh = state.station.object(part).unwrap().mesh.unwrap();
        assert_ne!(new_mesh, mesh);
        assert_eq!(state.station.circles(new_mesh).len(), circles);
        // Stretched along X only: the round holes would be ellipses.
        let note = state.scale_object(part, DVec3::new(2.0, 1.0, 1.0)).unwrap();
        assert!(!note.is_empty());
        state.undo().unwrap();
        state.undo().unwrap();
        assert_eq!(state.station.object(part).unwrap().mesh, Some(mesh));
        assert!(state.scale_object(part, DVec3::new(0.0, 1.0, 1.0)).is_err());
    }

    #[test]
    fn a_station_target_turns_about_its_own_z() {
        let mut state = AppState::demo();
        let t = state.target_by_name("Target_10").unwrap();
        let start = state.station.target_world_pose(t).unwrap();
        top_view(&mut state, start.translation);
        let g = state
            .gizmo_for(Subject::Target(t), Mode::Rotate, Space::Local)
            .unwrap();
        let c = g.layout(&state.camera, SIZE).unwrap().centre;
        let r = viewport::gizmo::AXIS_PX;
        assert!(state.begin_transform(
            Subject::Target(t),
            Mode::Rotate,
            Space::Local,
            Handle::Ring(2),
            c + DVec2::new(r, 0.0),
            SIZE,
        ));
        // Snapped to 15°, a 40° turn reads 45°.
        let a = 40f64.to_radians();
        state.drag_transform(
            c + DVec2::new(a.cos(), -a.sin()) * r,
            SIZE,
            Some(Steps::default()),
        );
        state.finish_transform().unwrap();
        let now = state.station.target_world_pose(t).unwrap();
        assert!((now.translation - start.translation).length() < 1e-9);
        // Its own Z (the demo targets' Z is the world's).
        let turned = now.rotation * start.rotation.inverse();
        let (axis, angle) = turned.to_axis_angle();
        assert!(
            (angle.to_degrees() - 45.0).abs() < 1e-6,
            "{}",
            angle.to_degrees()
        );
        assert!(axis.z.abs() > 1.0 - 1e-9);
        state.undo().unwrap();
        assert_eq!(state.station.target_world_pose(t).unwrap(), start);
    }
}
