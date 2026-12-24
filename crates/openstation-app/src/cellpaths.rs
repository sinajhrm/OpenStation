//! Programming the paths of an opened backup the way a station's paths
//! are programmed: add a move to a target, teach one where the robot
//! stands, place one on a surface, and move or turn a whole path.
//!
//! The edits themselves are [`ImportedCell`]'s (text patches, one undo
//! step each); this module supplies what they need from the rest of the
//! application — the robot's pose, the surface under the pointer, the
//! undo history.

use crate::i18n::{WorkText as W, tw};
use crate::imported::{CellError, FrameRef, ImportedCell, InsertAt, MoveTo, NewMove};
use crate::state::AppState;
use glam::{DMat3, DQuat, DVec2, DVec3};
use kine::ik;
use program_ir::ir::MotionKind;
use station_model::scene::{ObjectId, Pose};
use viewport::camera::Ray;
use viewport::snap::SnapMode;

/// How a new move of a backup's routine is written.
#[derive(Debug, Clone, PartialEq)]
pub struct MoveStyle {
    /// `Joint` (MoveJ) or `Linear` (MoveL).
    pub kind: MotionKind,
    /// Speed data name.
    pub speed: String,
    /// Zone data name.
    pub zone: String,
    /// Tool name.
    pub tool: String,
    /// The work object (index into the backup's work objects); `None` for
    /// `wobj0`.
    pub frame: Option<usize>,
}

impl MoveStyle {
    /// The work object as the moves name it.
    #[must_use]
    pub fn frame_ref(&self) -> FrameRef {
        self.frame.map_or(FrameRef::World, FrameRef::Frame)
    }
}

/// A move added to a backup's routine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedMove {
    /// Its index in the build's moves.
    pub index: usize,
    /// The name of the target it goes to.
    pub target: String,
}

/// A move to a new robtarget placed on a surface.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedMove {
    /// The move added.
    pub added: AddedMove,
    /// The snapped world point in millimetres.
    pub point: DVec3,
    /// The object whose surface the target was put on.
    pub object: ObjectId,
}

fn fill(template: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = template.to_owned();
    for a in args {
        out = out.replacen("{}", &a.to_string(), 1);
    }
    out
}

/// A plain data name (not an expression), or `fallback`.
fn name_or(text: &str, fallback: &str) -> String {
    let plain = text.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if plain { text } else { fallback }.to_owned()
}

/// The tool frame `square` (Z into the surface) turned about its Z so its
/// X axis lies along `like`'s X axis as nearly as the surface allows: a
/// new target on a path keeps the wrist where its neighbours have it.
fn turned_like(square: Pose, like: Option<Pose>) -> Pose {
    let Some(like) = like else {
        return square;
    };
    let z = square.rotation * DVec3::Z;
    let wanted = like.rotation * DVec3::X;
    let x = wanted - z * wanted.dot(z);
    if x.length() < 1e-6 {
        return square;
    }
    let x = x.normalize();
    let y = z.cross(x);
    Pose {
        translation: square.translation,
        rotation: DQuat::from_mat3(&DMat3::from_cols(x, y, z)).normalize(),
    }
}

impl AppState {
    /// Run an edit of the opened backup and bring it into the one undo
    /// history.
    ///
    /// # Errors
    /// A sentence when there is no backup or the edit is refused.
    pub fn edit_backup<T>(
        &mut self,
        edit: impl FnOnce(&mut ImportedCell) -> Result<T, CellError>,
    ) -> Result<T, String> {
        let cell = self
            .cell
            .as_mut()
            .ok_or_else(|| tw(W::NoBackup).to_owned())?;
        let out = edit(cell).map_err(|e| e.to_string());
        self.journal.sync_cell(self.cell.as_ref());
        out
    }

    /// How a new move next to `near` (or at the end of `routine`) is
    /// written unless the user says otherwise: like that move, else like
    /// the routine's last move, else with the tool and work object the
    /// backup's moves use most.
    #[must_use]
    pub fn backup_move_style(&self, routine: usize, near: Option<usize>) -> Option<MoveStyle> {
        let cell = self.cell.as_ref()?;
        let like = near
            .or_else(|| {
                cell.build
                    .routines
                    .get(routine)
                    .and_then(|r| r.moves.clone().last())
            })
            .and_then(|m| cell.build.moves.get(m));
        if let Some(m) = like {
            return Some(MoveStyle {
                kind: match m.kind {
                    MotionKind::Joint | MotionKind::JointAbsolute => MotionKind::Joint,
                    MotionKind::Linear | MotionKind::Circular => MotionKind::Linear,
                },
                speed: name_or(&m.speed, "v200"),
                zone: name_or(&m.zone, "z10"),
                tool: name_or(&m.tool, "tool0"),
                frame: match &m.frame {
                    FrameRef::Frame(i) => Some(*i),
                    FrameRef::World | FrameRef::Unresolved(_) => None,
                },
            });
        }
        let defaults = self.backup_defaults()?;
        Some(MoveStyle {
            kind: MotionKind::Linear,
            speed: "v200".to_owned(),
            zone: "z10".to_owned(),
            tool: defaults.tool,
            frame: defaults.frame,
        })
    }

    /// Add a move to a declared target of the backup.
    ///
    /// # Errors
    /// A sentence when there is no backup or the edit is refused.
    pub fn backup_add_move(
        &mut self,
        at: InsertAt,
        style: &MoveStyle,
        target: usize,
    ) -> Result<AddedMove, String> {
        self.backup_insert(at, style, MoveTo::Target(target))
    }

    fn backup_insert(
        &mut self,
        at: InsertAt,
        style: &MoveStyle,
        to: MoveTo,
    ) -> Result<AddedMove, String> {
        let new = NewMove {
            kind: style.kind,
            to,
            speed: style.speed.clone(),
            zone: style.zone.clone(),
            tool: style.tool.clone(),
            frame: style.frame_ref(),
        };
        let index = self.edit_backup(|cell| cell.insert_move(at, &new))?;
        let target = self
            .cell
            .as_ref()
            .and_then(|c| c.build.moves.get(index))
            .map(|m| m.target_label.clone())
            .unwrap_or_default();
        Ok(AddedMove { index, target })
    }

    /// The TCP of `tool` in world coordinates where the robot stands now.
    fn backup_tcp_now(&self, tool: &str) -> Result<Pose, String> {
        let (_, tframe) = self
            .backup_tool(tool)
            .ok_or_else(|| fill(tw(W::UnknownTool), &[&tool]))?;
        let flange = self
            .robot
            .as_ref()
            .and_then(|r| r.flange_world(&self.station))
            .ok_or_else(|| tw(W::NoRobotToTeach).to_owned())?;
        Ok(flange.compose(tframe))
    }

    /// Teach a move: a new robtarget where the robot's TCP is now (in the
    /// style's tool and work object, with the configuration the robot is
    /// in), and a move to it.
    ///
    /// # Errors
    /// A sentence when there is no backup or robot, the tool is unknown,
    /// or the edit is refused.
    pub fn backup_teach(&mut self, at: InsertAt, style: &MoveStyle) -> Result<AddedMove, String> {
        self.backup_teach_named(at, style, "")
    }

    /// [`AppState::backup_teach`] with the new robtarget called `name`
    /// (empty: the next free `Target_N`), checked as every new target's
    /// name is. One edit of the backup, so one build.
    ///
    /// # Errors
    /// As [`AppState::backup_teach`], and when the name is not a free RAPID
    /// name. Nothing changes then.
    pub fn backup_teach_named(
        &mut self,
        at: InsertAt,
        style: &MoveStyle,
        name: &str,
    ) -> Result<AddedMove, String> {
        let name = name.trim();
        if let Some(problem) = self.backup_target_name_problem(name) {
            return Err(problem);
        }
        let world = self.backup_tcp_now(&style.tool)?;
        let conf = self
            .robot
            .as_ref()
            .and_then(|r| ik::conf_data(&r.model, &r.joints))
            .map_or([0; 4], |c| [c.cf1, c.cf4, c.cf6, c.cfx]);
        self.backup_insert(
            at,
            style,
            MoveTo::New {
                name: name.to_owned(),
                world,
                conf,
            },
        )
    }

    /// What is wrong with `name` as the name of a new robtarget of the
    /// opened backup, if anything: the same check as a station
    /// target's name (and every rename): a RAPID name, no reserved word or
    /// RW6 instruction, no word the task's modules already use. An empty
    /// name has no problem: the next free `Target_N` is taken.
    fn backup_target_name_problem(&self, name: &str) -> Option<String> {
        let cell = self.cell.as_ref()?;
        if name.is_empty() {
            return None;
        }
        let rules = crate::rename::Rules {
            rapid: true,
            path: false,
        };
        crate::rename::name_problem(name, "", rules, |n| !cell.name_free(n))
    }

    /// The configuration the modeled robot reaches a TCP pose in, nearest
    /// to where it stands; zeros when it does not reach.
    fn backup_conf_at(&self, tool: &str, tcp_world: Pose) -> [i32; 4] {
        let (Some(cell), Some((_, tframe))) = (self.cell.as_ref(), self.backup_tool(tool)) else {
            return [0; 4];
        };
        let flange = cell
            .base
            .inverse()
            .compose(tcp_world.compose(tframe.inverse()));
        let seed = self.robot.as_ref().map_or([0.0; 6], |r| r.joints);
        match ik::nearest_to_seed(cell.robot(), &flange, &seed) {
            Ok(Some(sol)) => [sol.conf.cf1, sol.conf.cf4, sol.conf.cf6, sol.conf.cfx],
            _ => [0; 4],
        }
    }

    /// Add a move to a new robtarget at a TCP pose given in world
    /// coordinates (the configuration is the one the modeled robot reaches
    /// it in, nearest to where it stands).
    ///
    /// # Errors
    /// A sentence when there is no backup or the edit is refused.
    pub fn backup_add_target_at(
        &mut self,
        at: InsertAt,
        style: &MoveStyle,
        tcp_world: Pose,
    ) -> Result<AddedMove, String> {
        self.backup_add_named_target_at(at, style, tcp_world, "")
    }

    /// [`AppState::backup_add_target_at`] with the new robtarget's name
    /// (empty: the next free `Target_N`).
    fn backup_add_named_target_at(
        &mut self,
        at: InsertAt,
        style: &MoveStyle,
        tcp_world: Pose,
        name: &str,
    ) -> Result<AddedMove, String> {
        let conf = self.backup_conf_at(&style.tool, tcp_world);
        self.backup_insert(
            at,
            style,
            MoveTo::New {
                name: name.trim().to_owned(),
                world: tcp_world,
                conf,
            },
        )
    }

    /// The Target tool in an opened backup: snap to the surface under the
    /// pixel and add a move to a new robtarget there — the tool square to
    /// the surface, turned like the move it is added next to. The click
    /// and [`AppState::backup_place_on_ray`] share everything after the
    /// ray through the pixel.
    ///
    /// # Errors
    /// A sentence when nothing is under the pointer, or as
    /// [`AppState::backup_add_target_at`].
    pub fn backup_place_click(
        &mut self,
        pixel: DVec2,
        size: DVec2,
        at: InsertAt,
        style: &MoveStyle,
    ) -> Result<(AddedMove, DVec3), String> {
        let ray = self
            .camera
            .ray_through(pixel, size)
            .ok_or_else(|| tw(W::NoSurfaceHere).to_owned())?;
        self.backup_place_on_ray(ray, at, style)
    }

    /// In an opened backup: add a move to a new robtarget where a world
    /// ray meets the first visible surface, snapped by the current snap
    /// mode — the tool square to the surface, turned like the move it is
    /// added next to. One undo step. Returns the move and the snapped
    /// world point.
    ///
    /// # Errors
    /// As [`AppState::backup_place_on_ray_as`].
    pub fn backup_place_on_ray(
        &mut self,
        ray: Ray,
        at: InsertAt,
        style: &MoveStyle,
    ) -> Result<(AddedMove, DVec3), String> {
        let mode = self.snap_mode;
        self.backup_place_on_ray_as(ray, at, style, mode, "")
            .map(|placed| (placed.added, placed.point))
    }

    /// [`AppState::backup_place_on_ray`] snapped by `mode`, whatever the
    /// current snap mode is, with the new robtarget called `name` (empty:
    /// the next free `Target_N`).
    ///
    /// # Errors
    /// A sentence when there is no backup, the ray is not usable or meets
    /// no surface the snap mode can use, the name is not a free RAPID
    /// name, or the edit is refused. Nothing changes then.
    pub fn backup_place_on_ray_as(
        &mut self,
        ray: Ray,
        at: InsertAt,
        style: &MoveStyle,
        mode: SnapMode,
        name: &str,
    ) -> Result<PlacedMove, String> {
        if self.cell.is_none() {
            return Err(tw(W::NoBackup).to_owned());
        }
        let ray = crate::state::unit_ray(ray.origin, ray.dir)?;
        let name = name.trim();
        if let Some(problem) = self.backup_target_name_problem(name) {
            return Err(problem);
        }
        let (hit, snap) = self.snap_on_ray(ray, mode)?;
        let like = self.cell.as_ref().and_then(|c| {
            let near = match at {
                InsertAt::Before(m) | InsertAt::After(m) => Some(m),
                InsertAt::End(r) => c.build.routines.get(r).and_then(|r| r.moves.clone().last()),
            };
            near.and_then(|m| c.build.moves.get(m)).and_then(|m| m.to)
        });
        // The snap gives the tool's frame (Z into the surface): what a
        // robtarget holds.
        let tcp = turned_like(snap.pose, like);
        let added = self.backup_add_named_target_at(at, style, tcp, name)?;
        Ok(PlacedMove {
            added,
            point: snap.point,
            object: hit.object,
        })
    }

    /// Move a backup routine's targets as one body: every world pose
    /// becomes `delta ∘ pose`. Returns how many targets changed.
    ///
    /// # Errors
    /// A sentence when there is no backup or the edit is refused.
    pub fn backup_transform_routine(
        &mut self,
        routine: usize,
        delta: Pose,
    ) -> Result<usize, String> {
        self.edit_backup(|cell| {
            let name = cell
                .build
                .routines
                .get(routine)
                .map(|r| r.name.clone())
                .ok_or_else(|| CellError::Unknown(format!("routine #{routine}")))?;
            let targets = cell.routine_targets(routine);
            cell.transform_targets(&targets, delta, &format!("Path {name}"))
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::imported::write_sample_backup;
    use std::path::PathBuf;

    fn sample(tag: &str) -> (PathBuf, AppState) {
        let root = std::env::temp_dir().join(format!(
            "openstation-cellpaths-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let backup = root.join("SampleCell");
        write_sample_backup(&backup).unwrap();
        let mut state = AppState::default();
        state.import_backup(&backup).unwrap();
        (root, state)
    }

    #[test]
    fn a_new_move_is_written_like_its_neighbour() {
        let (_root, state) = sample("style");
        let cell = state.cell.as_ref().unwrap();
        let seam = cell.build.routine_by_name("Seam_1").unwrap();
        let first = cell.build.routines[seam].moves.start;
        let table = cell.build.frames.iter().position(|f| f.name == "wTable");
        // Next to the MoveL to pStart: like it.
        let style = state.backup_move_style(seam, Some(first + 1)).unwrap();
        assert_eq!(
            style,
            MoveStyle {
                kind: MotionKind::Linear,
                speed: "v200".to_owned(),
                zone: "fine".to_owned(),
                tool: "tTorch".to_owned(),
                frame: table,
            }
        );
        // At the end of the routine: like its last move; a MoveC's
        // neighbour is linear.
        let end = state.backup_move_style(seam, None).unwrap();
        assert_eq!((end.speed.as_str(), end.zone.as_str()), ("v500", "z20"));
        let arc = state.backup_move_style(seam, Some(first + 3)).unwrap();
        assert_eq!(arc.kind, MotionKind::Linear);
        // A routine without moves: the tool and work object used most.
        let main = cell.build.routine_by_name("main").unwrap();
        let empty = state.backup_move_style(main, None).unwrap();
        assert_eq!(empty.tool, "tTorch");
        assert_eq!(empty.frame, table);
        assert_eq!(name_or("Offs(p,0,0,1)", "v200"), "v200");
    }

    #[test]
    fn teaching_writes_the_robots_tcp_and_configuration() {
        let (_root, mut state) = sample("teach");
        let seam = state
            .cell
            .as_ref()
            .unwrap()
            .build
            .routine_by_name("Seam_1")
            .unwrap();
        // Stand on pEdge, then teach at the end of the seam.
        let cell = state.cell.as_ref().unwrap();
        let edge = cell.build.target_by_name("pEdge").unwrap();
        let (joints, _) = cell
            .joints_for_target(edge, &[0.0; 6])
            .unwrap()
            .expect("the sample's targets are in reach");
        let edge_world = cell.build.targets[edge].world.unwrap();
        let AppState { robot, station, .. } = &mut state;
        robot.as_mut().unwrap().set_joints(station, joints);
        let style = state.backup_move_style(seam, None).unwrap();
        let added = state.backup_teach(InsertAt::End(seam), &style).unwrap();
        assert_eq!(added.target, "Target_10");
        let cell = state.cell.as_ref().unwrap();
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        let t = &cell.build.targets[cell.build.target_by_name("Target_10").unwrap()];
        let world = t.world.unwrap();
        assert!((world.translation - edge_world.translation).length() < 1e-3);
        assert!(world.rotation.angle_between(edge_world.rotation) < 1e-5);
        // The configuration is the robot's own.
        let conf = ik::conf_data(cell.robot(), &joints).unwrap();
        assert_eq!(
            t.robconf,
            [conf.cf1, conf.cf4, conf.cf6, conf.cfx].map(f64::from)
        );
        // The edit is in the one undo history.
        assert_eq!(state.journal.undo_len(), 1);
        assert!(state.undo().is_ok());
        assert!(!state.cell.as_ref().unwrap().is_changed());
        // An unknown tool is refused before anything changes.
        let bad = MoveStyle {
            tool: "tNone".to_owned(),
            ..style
        };
        assert!(state.backup_teach(InsertAt::End(seam), &bad).is_err());
    }

    #[test]
    fn a_whole_path_is_moved_as_one_undo_step() {
        let (_root, mut state) = sample("move");
        let cell = state.cell.as_ref().unwrap();
        let seam = cell.build.routine_by_name("Seam_1").unwrap();
        let start = cell.build.target_by_name("pStart").unwrap();
        let before = cell.build.targets[start].world.unwrap().translation;
        let delta = Pose {
            translation: DVec3::new(0.0, 25.0, 0.0),
            rotation: DQuat::IDENTITY,
        };
        assert_eq!(state.backup_transform_routine(seam, delta).unwrap(), 5);
        let cell = state.cell.as_ref().unwrap();
        let after = cell.build.targets[start].world.unwrap().translation;
        assert!((after - before - delta.translation).length() < 1e-6);
        assert_eq!(state.journal.undo_len(), 1);
        assert!(state.undo().is_ok());
        let cell = state.cell.as_ref().unwrap();
        assert!((cell.build.targets[start].world.unwrap().translation - before).length() < 1e-9);
    }

    #[test]
    fn a_placed_target_keeps_its_neighbours_wrist() {
        // Square to a floor (tool Z down), X along world −Y …
        let square = Pose {
            translation: DVec3::new(10.0, 20.0, 0.0),
            rotation: DQuat::from_mat3(&DMat3::from_cols(DVec3::NEG_Y, DVec3::NEG_X, DVec3::NEG_Z)),
        };
        // … next to a target whose X runs along world X, tilted a little.
        let like = Pose {
            translation: DVec3::ZERO,
            rotation: DQuat::from_rotation_y(std::f64::consts::PI + 0.2),
        };
        let out = turned_like(square, Some(like));
        assert_eq!(out.translation, square.translation);
        assert!((out.rotation * DVec3::Z - DVec3::NEG_Z).length() < 1e-9);
        let x = out.rotation * DVec3::X;
        assert!((x - DVec3::NEG_X).length() < 1e-9, "{x:?}");
        // Nothing to copy, or an X axis along the surface normal: as snapped.
        assert_eq!(turned_like(square, None), square);
        let along = Pose {
            translation: DVec3::ZERO,
            rotation: DQuat::from_rotation_y(std::f64::consts::FRAC_PI_2),
        };
        assert_eq!(turned_like(square, Some(along)), square);
    }
}
