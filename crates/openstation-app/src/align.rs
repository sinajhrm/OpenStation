//! Align to a frame: carry a frame of a part or a path onto another frame
//! — the world, a station target, a work object, a part, a point picked
//! in 3D, an opened backup's target or work object — in position,
//! orientation or both; flipped, turned about and offset along the
//! destination's Z.
//!
//! A frame is a pose in world coordinates. [`alignment`] gives the rigid
//! motion `D` (applied on the left, `world' = D ∘ world`) that carries the
//! source frame onto the destination. A part takes it as its new world
//! pose ([`AppState::align_object_to`]); a path takes it on every target
//! it moves to or through ([`AppState::transform_path`] for the station's
//! paths, [`AppState::backup_transform_routine`] for a backup's routines).

use crate::i18n::{WorkText as W, tw};
use crate::journal::Step;
use crate::paths::fill;
use crate::program::MoveKind;
use crate::state::AppState;
use glam::{DQuat, DVec3};
use station_model::scene::{ObjectId, ObjectKind, Pose, TargetId};

/// How a frame is carried onto another.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlignOptions {
    /// Carry the source's origin onto the destination's.
    pub position: bool,
    /// Turn the source's axes onto the destination's.
    pub orientation: bool,
    /// Half a turn about the destination's X first: the source's Z then
    /// points against the destination's (a part set onto a target, whose
    /// Z points into the surface).
    pub flip: bool,
    /// Turn about the destination's Z, degrees.
    pub turn_deg: f64,
    /// Move along the destination's Z, mm.
    pub offset_mm: f64,
}

impl Default for AlignOptions {
    fn default() -> Self {
        Self {
            position: true,
            orientation: true,
            flip: false,
            turn_deg: 0.0,
            offset_mm: 0.0,
        }
    }
}

/// A rotation from angles about X, Y and Z (degrees), applied Z, then Y,
/// then X — as the pose fields show orientations, the Move window turns
/// and commands take `r=rx,ry,rz`.
#[must_use]
pub fn turn_xyz(r: [f64; 3]) -> DQuat {
    DQuat::from_euler(
        glam::EulerRot::ZYX,
        r[2].to_radians(),
        r[1].to_radians(),
        r[0].to_radians(),
    )
}

/// The frame the source is carried onto: `to`, moved `offset_mm` along its
/// Z, turned `turn_deg` about its Z and, with `flip`, half a turn about
/// its X.
#[must_use]
pub fn destination(to: Pose, o: &AlignOptions) -> Pose {
    let mut turn = DQuat::from_rotation_z(o.turn_deg.to_radians());
    if o.flip {
        turn *= DQuat::from_rotation_x(std::f64::consts::PI);
    }
    let dest = to.compose(Pose {
        translation: DVec3::new(0.0, 0.0, o.offset_mm),
        rotation: turn,
    });
    Pose {
        translation: dest.translation,
        rotation: dest.rotation.normalize(),
    }
}

/// The rigid motion that carries `from` onto `to` with the options: both
/// position and orientation (`D ∘ from` is the destination), the position
/// alone (a translation), or the orientation alone (a turn about `from`'s
/// origin, which stays where it is). The identity when neither is asked
/// for.
#[must_use]
pub fn alignment(from: Pose, to: Pose, o: &AlignOptions) -> Pose {
    let dest = destination(to, o);
    let turn = (dest.rotation * from.rotation.normalize().inverse()).normalize();
    let d = match (o.position, o.orientation) {
        (true, true) => dest.compose(from.inverse()),
        (true, false) => Pose::from_translation(dest.translation - from.translation),
        (false, true) => Pose {
            translation: from.translation - turn * from.translation,
            rotation: turn,
        },
        (false, false) => Pose::IDENTITY,
    };
    Pose {
        translation: d.translation,
        rotation: d.rotation.normalize(),
    }
}

/// How far a motion carries the source's origin (mm) and how far it
/// turns (degrees, 0–180).
#[must_use]
pub fn motion_size(from: Pose, d: Pose) -> (f64, f64) {
    let moved = (d.transform_point(from.translation) - from.translation).length();
    let (_, angle) = d.rotation.normalize().to_axis_angle();
    let mut deg = angle.to_degrees().abs() % 360.0;
    if deg > 180.0 {
        deg = 360.0 - deg;
    }
    (moved, deg)
}

/// Which axes an offset is given in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OffsetFrame {
    /// A frame in the scene (world pose): the same axes for every target.
    Fixed(Pose),
    /// Each target's own axes (its tool frame).
    Own,
    /// Each target's work object (the world's axes without one).
    WorkObject,
}

/// A pose moved by `d` along the axes `axes` and turned by `turn` about
/// axes parallel to them through the pose's own origin — an offset given
/// in a reference frame (`axes` is that frame's orientation).
#[must_use]
pub fn offset_in_frame(world: Pose, axes: DQuat, d: DVec3, turn: DQuat) -> Pose {
    let axes = axes.normalize();
    let turn_world = (axes * turn.normalize() * axes.inverse()).normalize();
    Pose {
        translation: world.translation + axes * d,
        rotation: (turn_world * world.rotation).normalize(),
    }
}

/// A pose expressed in a frame: `frame⁻¹ ∘ world`.
#[must_use]
pub fn relative_to(frame: Pose, world: Pose) -> Pose {
    let rel = frame.inverse().compose(world);
    Pose {
        translation: rel.translation,
        rotation: rel.rotation.normalize(),
    }
}

/// A frame in the scene, by what it belongs to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FrameChoice {
    /// The world frame.
    World,
    /// A station object's own frame (a part, a fixture, a work object).
    Object(ObjectId),
    /// A station target (a tool frame: its Z is the approach, into the
    /// surface).
    Target(TargetId),
    /// An opened backup's target (index into its targets).
    CellTarget(usize),
    /// An opened backup's work object (index into its work objects).
    CellFrame(usize),
    /// A point picked in 3D, with its axes.
    Picked(Pose),
    /// The robot's base frame.
    RobotBase,
    /// The robot's tool centre point where the robot is now.
    Tcp,
}

/// What moving a path did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathMoved {
    /// Targets moved.
    pub targets: usize,
    /// Of those, the ones other paths use too (they move with it).
    pub shared: usize,
}

impl AppState {
    /// A frame's world pose; `None` when what it belongs to is gone or
    /// cannot be placed.
    #[must_use]
    pub fn frame_pose(&self, f: FrameChoice) -> Option<Pose> {
        match f {
            FrameChoice::World => Some(Pose::IDENTITY),
            FrameChoice::Object(id) => self.station.world_pose(id),
            FrameChoice::Target(id) => self.station.target_world_pose(id),
            FrameChoice::CellTarget(i) => self.cell.as_ref()?.build.targets.get(i)?.world,
            FrameChoice::CellFrame(i) => self.cell.as_ref()?.build.frames.get(i).map(|f| f.world),
            FrameChoice::Picked(p) => Some(p),
            FrameChoice::RobotBase => {
                let robot = self.robot.as_ref()?;
                self.station.world_pose(robot.base)
            }
            FrameChoice::Tcp => self.robot.as_ref()?.tcp_world(&self.station),
        }
    }

    /// What a frame is called in the lists.
    #[must_use]
    pub fn frame_label(&self, f: FrameChoice) -> String {
        let gone = || "?".to_owned();
        match f {
            FrameChoice::World => tw(W::FrameWorld).to_owned(),
            FrameChoice::Object(id) => self.station.object(id).map_or_else(gone, |o| {
                let key = if o.kind == ObjectKind::WorkObject {
                    W::FrameWobj
                } else {
                    W::FramePart
                };
                fill(tw(key), &[&o.name])
            }),
            FrameChoice::Target(id) => self
                .station
                .targets()
                .iter()
                .find(|t| t.id == id)
                .map_or_else(gone, |t| fill(tw(W::FrameTarget), &[&t.name])),
            FrameChoice::CellTarget(i) => self
                .cell
                .as_ref()
                .and_then(|c| c.build.targets.get(i))
                .map_or_else(gone, |t| fill(tw(W::FrameCellTarget), &[&t.name])),
            FrameChoice::CellFrame(i) => self
                .cell
                .as_ref()
                .and_then(|c| c.build.frames.get(i))
                .map_or_else(gone, |f| fill(tw(W::FrameCellWobj), &[&f.name])),
            FrameChoice::Picked(p) => {
                let t = p.translation;
                fill(
                    tw(W::FramePicked),
                    &[&format!("[{:.1}, {:.1}, {:.1}]", t.x, t.y, t.z)],
                )
            }
            FrameChoice::RobotBase => tw(W::FrameRobotBase).to_owned(),
            FrameChoice::Tcp => tw(W::FrameTcp).to_owned(),
        }
    }

    /// Every frame offered to align to, in list order: the world, work
    /// objects, parts and fixtures, station targets, then an opened
    /// backup's work objects and its targets that are placed.
    #[must_use]
    pub fn frame_choices(&self) -> Vec<FrameChoice> {
        let mut out = vec![FrameChoice::World];
        let objects = self.station.objects();
        out.extend(
            objects
                .iter()
                .filter(|o| o.kind == ObjectKind::WorkObject)
                .map(|o| FrameChoice::Object(o.id)),
        );
        out.extend(
            objects
                .iter()
                .filter(|o| {
                    matches!(
                        o.kind,
                        ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle
                    )
                })
                .map(|o| FrameChoice::Object(o.id)),
        );
        out.extend(
            self.station
                .targets()
                .iter()
                .map(|t| FrameChoice::Target(t.id)),
        );
        if let Some(cell) = &self.cell {
            out.extend((0..cell.build.frames.len()).map(FrameChoice::CellFrame));
            out.extend(
                cell.build
                    .targets
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.world.is_some())
                    .map(|(i, _)| FrameChoice::CellTarget(i)),
            );
        }
        out
    }

    /// Carry `from` (a frame on the object, world) onto `to` (world) with
    /// the options, the object moving with it (one undo step). Returns the
    /// motion.
    ///
    /// # Errors
    /// A sentence when the object cannot be placed or a number is not
    /// finite; nothing changes then.
    pub fn align_object_to(
        &mut self,
        id: ObjectId,
        from: Pose,
        to: Pose,
        o: &AlignOptions,
    ) -> Result<Pose, String> {
        let Some(world) = self.station.world_pose(id) else {
            return Err(tw(W::CannotPlace).to_owned());
        };
        let d = alignment(from, to, o);
        if !(d.translation.is_finite() && d.rotation.is_finite()) {
            return Err(tw(W::BadNumber).to_owned());
        }
        let moved = d.compose(world);
        let moved = Pose {
            translation: moved.translation,
            rotation: moved.rotation.normalize(),
        };
        if self.set_object_world(id, moved) {
            Ok(d)
        } else {
            Err(tw(W::CannotPlace).to_owned())
        }
    }

    /// Offset station targets: `d` mm along the axes of `frame` and `turn`
    /// about axes parallel to them through each target's own origin. Each
    /// target stays in its work object; one undo step. Returns how many
    /// moved.
    ///
    /// # Errors
    /// A sentence when a number is not finite; nothing changes then.
    pub fn offset_targets(
        &mut self,
        ids: &[TargetId],
        frame: OffsetFrame,
        d: DVec3,
        turn: DQuat,
    ) -> Result<usize, String> {
        if !(d.is_finite() && turn.is_finite() && turn.length_squared() > 1e-12) {
            return Err(tw(W::BadNumber).to_owned());
        }
        let mut undo = Vec::new();
        let mut seen: Vec<TargetId> = Vec::new();
        for &id in ids {
            if seen.contains(&id) {
                continue;
            }
            seen.push(id);
            let Some(target) = self.station.targets().iter().find(|t| t.id == id) else {
                continue;
            };
            let wobj = match target.frame {
                Some(f) => match self.station.world_pose(f) {
                    Some(p) => p,
                    None => continue,
                },
                None => Pose::IDENTITY,
            };
            let Some(world) = self.station.target_world_pose(id) else {
                continue;
            };
            let axes = match frame {
                OffsetFrame::Fixed(p) => p.rotation,
                OffsetFrame::Own => world.rotation,
                OffsetFrame::WorkObject => wobj.rotation,
            };
            let moved = offset_in_frame(world, axes, d, turn);
            let local = relative_to(wobj, moved);
            if let Some(before) = self.station.set_target_pose(id, local) {
                undo.push(Step::TargetPose { id, pose: before });
            }
        }
        let n = undo.len();
        if n > 0 {
            self.journal.record(
                Step::Batch(undo),
                fill(tw(W::JournalOffsetTargets), &[&n]),
                None,
            );
        }
        Ok(n)
    }

    /// The targets a station path moves to or through, each once, in the
    /// order it first uses them (a MoveC's circle point before its
    /// destination).
    #[must_use]
    pub fn path_targets(&self, index: usize) -> Vec<TargetId> {
        let mut out = Vec::new();
        let Some(path) = self.program.paths.get(index) else {
            return out;
        };
        for row in &path.rows {
            if let MoveKind::Circular { via } = row.kind
                && !out.contains(&via)
            {
                out.push(via);
            }
            if !out.contains(&row.target) {
                out.push(row.target);
            }
        }
        out
    }

    /// Move a station path as one body: each target it moves to or through
    /// gets the world pose `delta ∘ pose`, kept in its work object (one
    /// undo step). Targets other paths use move with it.
    ///
    /// # Errors
    /// A sentence for an unknown or empty path or a motion that is not
    /// finite; nothing changes then.
    pub fn transform_path(&mut self, index: usize, delta: Pose) -> Result<PathMoved, String> {
        let Some(name) = self.program.paths.get(index).map(|p| p.name.clone()) else {
            return Err(tw(W::AlignNoPath).to_owned());
        };
        if !(delta.translation.is_finite() && delta.rotation.is_finite()) {
            return Err(tw(W::BadNumber).to_owned());
        }
        let targets = self.path_targets(index);
        if targets.is_empty() {
            return Err(fill(tw(W::AlignPathEmpty), &[&name]));
        }
        let mut undo = Vec::new();
        for id in &targets {
            let Some(target) = self.station.targets().iter().find(|t| t.id == *id) else {
                continue;
            };
            let frame = match target.frame {
                Some(f) => match self.station.world_pose(f) {
                    Some(fw) => fw,
                    None => continue,
                },
                None => Pose::IDENTITY,
            };
            let Some(world) = self.station.target_world_pose(*id) else {
                continue;
            };
            let local = frame.inverse().compose(delta.compose(world));
            let local = Pose {
                translation: local.translation,
                rotation: local.rotation.normalize(),
            };
            if let Some(before) = self.station.set_target_pose(*id, local) {
                undo.push(Step::TargetPose {
                    id: *id,
                    pose: before,
                });
            }
        }
        let shared = targets
            .iter()
            .filter(|id| {
                self.program
                    .paths
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| *i != index)
                    .any(|(_, p)| {
                        p.rows.iter().any(|r| {
                            r.target == **id
                                || matches!(r.kind, MoveKind::Circular { via } if via == **id)
                        })
                    })
            })
            .count();
        let moved = undo.len();
        if !undo.is_empty() {
            self.journal.record(
                Step::Batch(undo),
                fill(tw(W::JournalAlignPath), &[&name]),
                None,
            );
        }
        Ok(PathMoved {
            targets: moved,
            shared,
        })
    }
}

/// One thing the Move window moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MoveItem {
    /// A station object (a part, a fixture, a work object).
    Object(ObjectId),
    /// A station target.
    Target(TargetId),
    /// An opened backup's target (index into its targets).
    CellTarget(usize),
}

/// How the Move window moves its items.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MoveChange {
    /// `d` mm along and `turn` about the axes of a frame, each item through
    /// its own origin.
    Offset {
        /// The axes: a fixed frame, each item's own, or each item's work
        /// object (an object's: what it hangs on).
        frame: OffsetFrame,
        /// Along the axes, mm.
        d: DVec3,
        /// About the axes.
        turn: DQuat,
    },
    /// The first item to this world pose (the others stay).
    Place(Pose),
    /// Every item by one rigid motion of the world (`D ∘ world`), as a
    /// body: an alignment.
    Motion(Pose),
}

/// Kinds the Move window moves (not the robot, its links or its tool).
#[must_use]
pub fn movable_kind(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle | ObjectKind::WorkObject
    )
}

fn unit(p: Pose) -> Pose {
    Pose {
        translation: p.translation,
        rotation: p.rotation.normalize(),
    }
}

/// Two motions are the same (to well under a micrometre and a microdegree).
fn same_motion(a: Pose, b: Pose) -> bool {
    (a.translation - b.translation).length() < 1e-9
        && a.rotation.normalize().dot(b.rotation.normalize()).abs() > 1.0 - 1e-15
}

impl AppState {
    /// An item's world pose and its work object's world pose (an object's:
    /// what it hangs on; the world without one).
    #[must_use]
    pub fn move_item_poses(&self, item: MoveItem) -> Option<(Pose, Pose)> {
        match item {
            MoveItem::Object(id) => {
                let o = self.station.object(id)?;
                if !movable_kind(o.kind) {
                    return None;
                }
                let parent = match o.parent {
                    Some(p) => self.station.world_pose(p)?,
                    None => Pose::IDENTITY,
                };
                Some((self.station.world_pose(id)?, parent))
            }
            MoveItem::Target(id) => {
                let t = self.station.targets().iter().find(|t| t.id == id)?;
                let wobj = match t.frame {
                    Some(f) => self.station.world_pose(f)?,
                    None => Pose::IDENTITY,
                };
                Some((self.station.target_world_pose(id)?, wobj))
            }
            MoveItem::CellTarget(i) => {
                let cell = self.cell.as_ref()?;
                let t = cell.build.targets.get(i)?;
                let wobj = match t.frame {
                    crate::imported::FrameRef::Frame(f) => cell.build.frames.get(f)?.world,
                    _ => Pose::IDENTITY,
                };
                Some((t.world?, wobj))
            }
        }
    }

    /// Where each item would go: `(item, world now, world after)`, for the
    /// items that can be placed — the 3D preview, and what
    /// [`AppState::apply_move`] writes.
    #[must_use]
    pub fn plan_move(&self, items: &[MoveItem], change: MoveChange) -> Vec<(MoveItem, Pose, Pose)> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::with_capacity(items.len());
        for (k, &item) in items.iter().enumerate() {
            if !seen.insert(item) {
                continue;
            }
            let Some((world, wobj)) = self.move_item_poses(item) else {
                continue;
            };
            let after = match change {
                MoveChange::Offset { frame, d, turn } => {
                    let axes = match frame {
                        OffsetFrame::Fixed(p) => p.rotation,
                        OffsetFrame::Own => world.rotation,
                        OffsetFrame::WorkObject => wobj.rotation,
                    };
                    offset_in_frame(world, axes, d, turn)
                }
                MoveChange::Place(p) if k == 0 => p,
                MoveChange::Place(_) => continue,
                MoveChange::Motion(d) => d.compose(world),
            };
            out.push((item, world, unit(after)));
        }
        out
    }

    /// Move the items (see [`AppState::plan_move`]): the station's in one
    /// undo step, a backup's in one edit per distinct motion (usually one).
    /// Returns how many moved.
    ///
    /// # Errors
    /// A sentence when nothing can be moved, a number is not finite or the
    /// backup refuses an edit (what the station moved stays moved).
    pub fn apply_move(
        &mut self,
        items: &[MoveItem],
        change: MoveChange,
        label: &str,
    ) -> Result<usize, String> {
        let plan = self.plan_move(items, change);
        if plan.is_empty() {
            return Err(tw(W::CannotPlace).to_owned());
        }
        if plan
            .iter()
            .any(|(_, _, p)| !(p.translation.is_finite() && p.rotation.is_finite()))
        {
            return Err(tw(W::BadNumber).to_owned());
        }
        let mut undo = Vec::new();
        // A backup's targets: by one motion (a shift, an alignment) when
        // they all share it, else each to its own pose — either way one
        // edit, one build (1200 targets turned about their own axes used
        // to be 1200 builds).
        let mut one_motion: Option<Pose> = None;
        let mut shared = true;
        let mut cell_list: Vec<(usize, Pose)> = Vec::new();
        for &(item, before, after) in &plan {
            match item {
                MoveItem::Object(id) => {
                    let parent = self
                        .station
                        .object(id)
                        .and_then(|o| o.parent)
                        .and_then(|p| self.station.world_pose(p))
                        .unwrap_or(Pose::IDENTITY);
                    let local = unit(parent.inverse().compose(after));
                    if let Some(o) = self.station.object_mut(id) {
                        let was = std::mem::replace(&mut o.local_pose, local);
                        undo.push(Step::ObjectPose { id, pose: was });
                    }
                }
                MoveItem::Target(id) => {
                    let Some((_, wobj)) = self.move_item_poses(item) else {
                        continue;
                    };
                    if let Some(was) = self.station.set_target_pose(id, relative_to(wobj, after)) {
                        undo.push(Step::TargetPose { id, pose: was });
                    }
                }
                MoveItem::CellTarget(i) => {
                    let delta = unit(after.compose(before.inverse()));
                    match one_motion {
                        None => one_motion = Some(delta),
                        Some(d) if same_motion(d, delta) => {}
                        Some(_) => shared = false,
                    }
                    cell_list.push((i, after));
                }
            }
        }
        let mut n = undo.len();
        if n > 0 {
            self.journal
                .record(Step::Batch(undo), label.to_owned(), None);
        }
        if !cell_list.is_empty() {
            let ix: Vec<usize> = cell_list.iter().map(|(i, _)| *i).collect();
            n += match one_motion {
                Some(delta) if shared => {
                    self.edit_backup(|cell| cell.transform_targets(&ix, delta, label))?
                }
                _ => self.edit_backup(|cell| cell.set_targets_world(&cell_list, label))?,
            };
        }
        Ok(n)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    #[test]
    fn the_move_window_moves_parts_and_targets_in_one_undo_step() {
        let mut state = AppState::demo();
        let plate = state.object_by_name("Plate").unwrap();
        let t = state.station.targets()[0].id;
        let items = [MoveItem::Object(plate), MoveItem::Target(t)];
        let p0 = state.station.world_pose(plate).unwrap();
        let t0 = state.station.target_world_pose(t).unwrap();
        // Planned: 25 mm along world X, nothing moved yet.
        let change = MoveChange::Offset {
            frame: OffsetFrame::Fixed(Pose::IDENTITY),
            d: DVec3::new(25.0, 0.0, 0.0),
            turn: DQuat::IDENTITY,
        };
        let plan = state.plan_move(&items, change);
        assert_eq!(plan.len(), 2);
        assert!(close(
            plan[0].2.translation,
            p0.translation + DVec3::X * 25.0
        ));
        assert!(close(
            plan[1].2.translation,
            t0.translation + DVec3::X * 25.0
        ));
        assert!(close(
            state.station.world_pose(plate).unwrap().translation,
            p0.translation
        ));
        // Applied: both moved, as planned; one undo puts both back.
        assert_eq!(state.apply_move(&items, change, "Offset").unwrap(), 2);
        assert!(close(
            state.station.world_pose(plate).unwrap().translation,
            plan[0].2.translation
        ));
        assert!(close(
            state.station.target_world_pose(t).unwrap().translation,
            plan[1].2.translation
        ));
        state.undo().unwrap();
        assert!(close(
            state.station.world_pose(plate).unwrap().translation,
            p0.translation
        ));
        assert!(close(
            state.station.target_world_pose(t).unwrap().translation,
            t0.translation
        ));
        // Own axes: a target turned half a turn about its own X keeps its
        // origin and flips its Z.
        let flip = MoveChange::Offset {
            frame: OffsetFrame::Own,
            d: DVec3::ZERO,
            turn: DQuat::from_rotation_x(std::f64::consts::PI),
        };
        let p = state.plan_move(&[MoveItem::Target(t)], flip);
        assert!(close(p[0].2.translation, t0.translation));
        assert!(close(p[0].2.rotation * DVec3::Z, -(t0.rotation * DVec3::Z)));
        // Place: only the first item goes, exactly there.
        let goal = pose(
            DVec3::new(100.0, 200.0, 300.0),
            DQuat::from_rotation_z(FRAC_PI_2),
        );
        let p = state.plan_move(&items, MoveChange::Place(goal));
        assert_eq!(p.len(), 1);
        assert!(close(p[0].2.translation, goal.translation));
        // A rigid motion carries both as a body: their distance stays.
        let d = pose(DVec3::new(10.0, -5.0, 3.0), DQuat::from_rotation_z(0.3));
        let p = state.plan_move(&items, MoveChange::Motion(d));
        let before = (p0.translation - t0.translation).length();
        let after = (p[0].2.translation - p[1].2.translation).length();
        assert!((before - after).abs() < 1e-9);
        // The robot is not moved by it.
        let robot = state.robot.as_ref().map(|r| r.base).unwrap();
        assert!(
            state
                .plan_move(&[MoveItem::Object(robot)], change)
                .is_empty()
        );
    }

    fn close(a: DVec3, b: DVec3) -> bool {
        (a - b).length() < 1e-9
    }

    fn same_turn(a: DQuat, b: DQuat) -> bool {
        a.normalize().dot(b.normalize()).abs() > 1.0 - 1e-12
    }

    fn pose(t: DVec3, r: DQuat) -> Pose {
        Pose {
            translation: t,
            rotation: r,
        }
    }

    #[test]
    fn the_source_frame_lands_on_the_destination() {
        let from = pose(
            DVec3::new(10.0, 20.0, 30.0),
            DQuat::from_rotation_z(0.4) * DQuat::from_rotation_x(0.2),
        );
        let to = pose(DVec3::new(-100.0, 50.0, 700.0), DQuat::from_rotation_y(1.1));
        let o = AlignOptions::default();
        let d = alignment(from, to, &o);
        let landed = d.compose(from);
        assert!(close(landed.translation, to.translation));
        assert!(same_turn(landed.rotation, to.rotation));
        // Position only: the axes stay; orientation only: the origin stays.
        let p = alignment(
            from,
            to,
            &AlignOptions {
                orientation: false,
                ..o
            },
        );
        let landed = p.compose(from);
        assert!(close(landed.translation, to.translation));
        assert!(same_turn(landed.rotation, from.rotation));
        let r = alignment(
            from,
            to,
            &AlignOptions {
                position: false,
                ..o
            },
        );
        let landed = r.compose(from);
        assert!(close(landed.translation, from.translation));
        assert!(same_turn(landed.rotation, to.rotation));
        // Neither: nothing moves.
        let none = AlignOptions {
            position: false,
            orientation: false,
            ..o
        };
        assert_eq!(alignment(from, to, &none), Pose::IDENTITY);
    }

    #[test]
    fn flip_turn_and_offset_work_in_the_destinations_axes() {
        let to = pose(
            DVec3::new(0.0, 0.0, 100.0),
            DQuat::from_rotation_x(std::f64::consts::PI),
        );
        // Offset along the destination's Z (which points down here).
        let d = destination(
            to,
            &AlignOptions {
                offset_mm: 10.0,
                ..AlignOptions::default()
            },
        );
        assert!(close(d.translation, DVec3::new(0.0, 0.0, 90.0)));
        // Flip: the Z points against the destination's (up again).
        let f = destination(
            to,
            &AlignOptions {
                flip: true,
                ..AlignOptions::default()
            },
        );
        assert!(close(f.rotation * DVec3::Z, DVec3::Z));
        // Turn 90° about the destination's Z: its X goes to its Y.
        let t = destination(
            Pose::IDENTITY,
            &AlignOptions {
                turn_deg: 90.0,
                ..AlignOptions::default()
            },
        );
        assert!(close(t.rotation * DVec3::X, DVec3::Y));
        let (moved, turned) = motion_size(
            Pose::IDENTITY,
            alignment(Pose::IDENTITY, to, &AlignOptions::default()),
        );
        assert!((moved - 100.0).abs() < 1e-9);
        assert!((turned - 180.0).abs() < 1e-9);
    }

    #[test]
    fn a_parts_corner_goes_onto_a_target_in_its_orientation_and_undoes() {
        let mut state = AppState::demo();
        let plate = state
            .station
            .objects()
            .iter()
            .find(|o| o.name == "Plate")
            .map(|o| o.id)
            .unwrap();
        let t10 = state
            .station
            .targets()
            .iter()
            .find(|t| t.name == "Target_10")
            .map(|t| t.id)
            .unwrap();
        let before = state.station.world_pose(plate).unwrap();
        // The plate's far corner (local 300, 200, 10), with the plate's axes.
        let corner = pose(
            before.transform_point(DVec3::new(300.0, 200.0, 10.0)),
            before.rotation,
        );
        let target = state.frame_pose(FrameChoice::Target(t10)).unwrap();
        let o = AlignOptions {
            flip: true,
            ..AlignOptions::default()
        };
        state.align_object_to(plate, corner, target, &o).unwrap();
        let after = state.station.world_pose(plate).unwrap();
        // The corner is on the target; the plate's Z against the target's
        // (the target points down into the plate: the plate stays upright).
        assert!(close(
            after.transform_point(DVec3::new(300.0, 200.0, 10.0)),
            target.translation
        ));
        assert!(close(
            after.rotation * DVec3::Z,
            -(target.rotation * DVec3::Z)
        ));
        assert!(close(after.rotation * DVec3::Z, DVec3::Z));
        state.undo().unwrap();
        assert_eq!(state.station.world_pose(plate).unwrap(), before);
    }

    #[test]
    fn a_path_moves_as_one_body_in_one_undo_step() {
        let mut state = AppState::demo();
        let targets = state.path_targets(0);
        assert!(!targets.is_empty());
        let worlds: Vec<Pose> = targets
            .iter()
            .map(|t| state.station.target_world_pose(*t).unwrap())
            .collect();
        let frames: Vec<_> = state.station.targets().iter().map(|t| t.frame).collect();
        // A quarter turn about world Z through the first target, 50 mm up.
        let pivot = worlds[0].translation;
        let turn = DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2);
        let delta = pose(pivot - turn * pivot + DVec3::new(0.0, 0.0, 50.0), turn);
        let moved = state.transform_path(0, delta).unwrap();
        assert_eq!(moved.targets, targets.len());
        assert_eq!(moved.shared, 0);
        for (t, w) in targets.iter().zip(&worlds) {
            let now = state.station.target_world_pose(*t).unwrap();
            let want = delta.compose(*w);
            assert!(close(now.translation, want.translation));
            assert!(same_turn(now.rotation, want.rotation));
        }
        // Each target stays in its work object.
        let after: Vec<_> = state.station.targets().iter().map(|t| t.frame).collect();
        assert_eq!(after, frames);
        state.undo().unwrap();
        for (t, w) in targets.iter().zip(&worlds) {
            let now = state.station.target_world_pose(*t).unwrap();
            assert!(close(now.translation, w.translation));
        }
        assert!(state.transform_path(9, delta).is_err());
    }

    #[test]
    fn offsets_follow_the_chosen_frames_axes_and_undo() {
        let mut state = AppState::demo();
        let t10 = state.target_by_name("Target_10").unwrap();
        let t20 = state.target_by_name("Target_20").unwrap();
        let before10 = state.station.target_world_pose(t10).unwrap();
        let before20 = state.station.target_world_pose(t20).unwrap();
        // A frame turned 90° about Z: its X is the world's Y.
        let frame = pose(
            DVec3::new(500.0, 0.0, 0.0),
            DQuat::from_rotation_z(FRAC_PI_2),
        );
        let n = state
            .offset_targets(
                &[t10, t20, t10],
                OffsetFrame::Fixed(frame),
                DVec3::new(10.0, 0.0, 5.0),
                DQuat::IDENTITY,
            )
            .unwrap();
        assert_eq!(n, 2);
        let now = state.station.target_world_pose(t10).unwrap();
        assert!(close(
            now.translation,
            before10.translation + DVec3::new(0.0, 10.0, 5.0)
        ));
        assert!(same_turn(now.rotation, before10.rotation));
        // Own axes: the target points down (Z down), so +Z is world −Z.
        state
            .offset_targets(
                &[t20],
                OffsetFrame::Own,
                DVec3::new(0.0, 0.0, 20.0),
                DQuat::IDENTITY,
            )
            .unwrap();
        let now20 = state.station.target_world_pose(t20).unwrap();
        let first = before20.translation + DVec3::new(0.0, 10.0, 5.0);
        assert!(close(
            now20.translation,
            first + DVec3::new(0.0, 0.0, -20.0)
        ));
        // A turn about the frame's Z (world Z here) through the target's
        // own origin keeps it where it is.
        let at = now20.translation;
        state
            .offset_targets(
                &[t20],
                OffsetFrame::Fixed(frame),
                DVec3::ZERO,
                DQuat::from_rotation_z(FRAC_PI_2),
            )
            .unwrap();
        let turned = state.station.target_world_pose(t20).unwrap();
        assert!(close(turned.translation, at));
        assert!(close(
            turned.rotation * DVec3::X,
            DQuat::from_rotation_z(FRAC_PI_2) * (now20.rotation * DVec3::X)
        ));
        // Expressed in the frame and back.
        let rel = relative_to(frame, turned);
        assert!(close(frame.compose(rel).translation, turned.translation));
        // Each offset is one undo step.
        for _ in 0..3 {
            state.undo().unwrap();
        }
        assert!(close(
            state.station.target_world_pose(t20).unwrap().translation,
            before20.translation
        ));
        assert!(
            state
                .offset_targets(
                    &[t10],
                    OffsetFrame::Own,
                    DVec3::splat(f64::NAN),
                    DQuat::IDENTITY
                )
                .is_err()
        );
    }

    #[test]
    fn the_frame_list_names_everything_once() {
        let state = AppState::demo();
        let all = state.frame_choices();
        assert_eq!(all[0], FrameChoice::World);
        assert!(all.iter().any(|f| matches!(f, FrameChoice::Target(_))));
        assert!(all.iter().any(|f| matches!(f, FrameChoice::Object(_))));
        for f in &all {
            assert!(state.frame_pose(*f).is_some(), "{f:?}");
            assert!(!state.frame_label(*f).contains('?'), "{f:?}");
        }
    }
}
