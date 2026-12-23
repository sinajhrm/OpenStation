//! The application's domain state, UI-free and fully drivable headless:
//! the station, the camera, selection, snap settings, and the operations
//! the UI and the automation hook both call. The E2E suite exercises this
//! same code through [`crate::hook::AppAutomation`] without a window.

use crate::holes::{self, HoleFit, HoleMatch};
use crate::i18n::{EditText as E, te};
use crate::imported::{CellError, FrameRef, ImportedCell};
use crate::journal::{Journal, Step};
use crate::program::{MoveKind, Program, ProgramPath, ProgramRow};
use crate::robot::{self, MoveError, RobotInstance};
use crate::transform::Transform;
use glam::{DVec2, DVec3};
use kine::ik::IkSolution;
use station_model::curves::Curves;
use station_model::import::{self, Format, ImportError, ImportOptions};
use station_model::mesh::{Aabb, Mesh};
use station_model::scene::{ObjectId, ObjectKind, Pose, Rgba, Station, TargetId};
use station_model::step;
use std::collections::HashMap;
use std::path::Path;
use viewport::camera::Camera;
use viewport::pick::{self, SceneHit};
use viewport::snap::{self, FaceIndex, Snap, SnapMode};

/// What a click in the viewport should do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClickTool {
    /// Select the object under the cursor.
    Select,
    /// Create a target on the surface under the cursor, using the snap mode.
    PlaceTarget,
}

/// Where [`AppState::add_demo_step_plate`] lays the plate: on the demo
/// table (x 1200–2000, y −300–300, top z 720), beside the demo plate.
pub const DEMO_STEP_PLATE_AT: DVec3 = DVec3::new(1450.0, 100.0, 720.0);

/// What an import added.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedPart {
    /// The new object.
    pub id: ObjectId,
    /// Its name.
    pub name: String,
    /// Triangles of its mesh.
    pub triangles: usize,
    /// Exact circles kept (STEP parts; 0 for meshes).
    pub circles: usize,
    /// The reader's notes: faces skipped and why, units assumed, …
    pub notes: Vec<String>,
}

/// Result of a target-placing click.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedTarget {
    /// The new target.
    pub id: TargetId,
    /// Its name.
    pub name: String,
    /// The snapped world point in millimetres.
    pub point: DVec3,
}

/// Read a part file (STEP, SAT, STL, OBJ, glTF) into a mesh with its exact
/// circles, without a station: the slow part of an import, which can run
/// on another thread ([`AppState::add_read_part`] adds it).
///
/// # Errors
/// [`ImportError`] from the reader.
pub fn read_part(path: &Path) -> Result<import::Imported, ImportError> {
    import::import_file(path, None)
}

/// The whole application state below the UI.
pub struct AppState {
    /// The loaded station.
    pub station: Station,
    /// The current selection.
    pub selected: Option<ObjectId>,
    /// Multi-selection set across 3D shapes, targets and path moves.
    pub selection: crate::selection::SelectionSet,
    /// What kinds of 3D entities clicking and box-selecting can pick.
    pub selection_filter: crate::selection::SelectionFilter,
    /// Notes produced while loading a station file (e.g. a linked backup that
    /// could not be found at its saved path).
    pub load_notes: Vec<String>,
    /// Snap mode for target placement.
    pub snap_mode: SnapMode,
    /// What a viewport click does.
    pub tool: ClickTool,
    /// The orbit camera.
    pub camera: Camera,
    /// The robot, when the station has one.
    pub robot: Option<RobotInstance>,
    /// The station's program (M5 slice: rows over targets).
    pub program: Program,
    /// Where this station was loaded from / last saved to.
    pub station_path: Option<std::path::PathBuf>,
    /// The imported controller backup, when the station was opened from
    /// one: its work objects, targets and moves are the cell's own (the
    /// cell is their single source of truth; the station holds the robot).
    pub cell: Option<ImportedCell>,
    /// Undo and redo of the user's changes (station and program).
    pub journal: Journal,
    /// The station's name (File ▸ New station), shown in the title.
    pub station_name: Option<String>,
    /// The program's RAPID code, once synchronized from the visual
    /// program (`workflow`).
    pub rapid: Option<crate::workflow::RapidCode>,
    /// The gizmo drag in progress.
    pub(crate) transform: Option<Transform>,
    /// This station's identity, so a paste knows whether a copy came from
    /// it (`clipboard`).
    pub uid: crate::clipboard::StationUid,
    /// The journal's generation when the work was last saved (or
    /// opened): unsaved while they differ.
    pub saved_generation: u64,
    target_seq: u32,
    face_cache: HashMap<usize, FaceIndex>,
    /// Edge curves of meshes, by mesh index (paths from edges).
    pub(crate) curve_cache: HashMap<usize, Curves>,
    /// The station's work frame: the frame the user works in by default —
    /// measurements are read in it, new targets are taught in it (a work
    /// object, the world, or a backup's work object).
    pub work_frame: crate::align::FrameChoice,
    /// The measurements kept in the 3D view and the frame they are read in.
    pub measures: crate::measure::Book,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            station: Station::new(),
            selected: None,
            selection: crate::selection::SelectionSet::default(),
            selection_filter: crate::selection::SelectionFilter::default(),
            load_notes: Vec::new(),
            snap_mode: SnapMode::Free,
            tool: ClickTool::Select,
            camera: Camera::default(),
            robot: None,
            program: Program::default(),
            station_path: None,
            cell: None,
            journal: Journal::default(),
            station_name: None,
            rapid: None,
            transform: None,
            uid: crate::clipboard::StationUid::fresh(),
            saved_generation: 0,
            target_seq: 0,
            face_cache: HashMap::new(),
            curve_cache: HashMap::new(),
            work_frame: crate::align::FrameChoice::World,
            measures: crate::measure::Book::default(),
        }
    }
}

impl AppState {
    /// A copy to try a command on (M8: an AI client's change is previewed
    /// on it before the user applies it). Everything that a command can
    /// read or change is copied; the copy's caches start empty.
    #[must_use]
    pub fn scratch(&self) -> Self {
        Self {
            station: self.station.clone(),
            selected: self.selected,
            selection: self.selection.clone(),
            selection_filter: self.selection_filter,
            load_notes: Vec::new(),
            snap_mode: self.snap_mode,
            tool: self.tool,
            camera: self.camera,
            robot: self.robot.clone(),
            program: self.program.clone(),
            station_path: self.station_path.clone(),
            cell: self.cell.clone(),
            journal: self.journal.clone(),
            station_name: self.station_name.clone(),
            rapid: self.rapid.clone(),
            transform: None,
            uid: self.uid,
            saved_generation: self.saved_generation,
            target_seq: self.target_seq,
            face_cache: HashMap::new(),
            curve_cache: HashMap::new(),
            work_frame: self.work_frame,
            measures: self.measures.clone(),
        }
    }
}

impl AppState {
    /// Whether there is work that has not been saved since it was opened
    /// or last saved.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.journal.generation() != self.saved_generation
    }

    /// What is open is saved as it is now.
    pub fn mark_saved(&mut self) {
        self.saved_generation = self.journal.generation();
    }
}

/// A path that names a controller backup rather than a station file or a
/// mesh: a folder, or a `.tar` archive.
#[must_use]
pub fn is_backup_path(path: &Path) -> bool {
    path.is_dir()
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("tar"))
}

impl AppState {
    /// Open a controller backup (folder or `.tar`) as a new station: the
    /// modeled robot at the cell's base, and the cell's program. Replaces
    /// the whole state; on error the current state is left as it was.
    ///
    /// # Errors
    /// [`CellError`] when the backup cannot be read or has no motion task.
    /// A program that does not build is not an error — the cell's build
    /// diagnostics say what is wrong.
    pub fn import_backup(&mut self, path: &Path) -> Result<(), CellError> {
        let cell = ImportedCell::open(path)?;
        *self = Self::from_backup(cell);
        Ok(())
    }

    /// A station made of an opened backup: the robot at its base, the
    /// backup's program (read elsewhere, e.g. on another thread).
    #[must_use]
    pub fn from_backup(cell: ImportedCell) -> Self {
        let mut fresh = Self::default();
        fresh.robot = robot::spawn_irb4600(&mut fresh.station, cell.base).ok();
        fresh.cell = Some(cell);
        fresh
    }

    /// A small built-in demo station, so the first window is never empty:
    /// an IRB 4600 at the origin, a table fixture in front of it, a plate
    /// part resting on the table, a work object on the plate corner, and
    /// one target in that work object.
    #[must_use]
    pub fn demo() -> Self {
        // A target on the plate: the tool points straight down into it
        // (robtarget orientation [0, 1, 0, 0]).
        let down = |p: DVec3| Pose {
            translation: p,
            rotation: glam::DQuat::from_rotation_x(std::f64::consts::PI),
        };
        let mut state = Self::default();
        let s = &mut state.station;
        let table_mesh = s.add_mesh(Mesh::cuboid(
            glam::Vec3::new(-400.0, -300.0, -720.0),
            glam::Vec3::new(400.0, 300.0, 0.0),
        ));
        let plate_mesh = s.add_mesh(Mesh::cuboid(
            glam::Vec3::ZERO,
            glam::Vec3::new(300.0, 200.0, 10.0),
        ));
        // Demo setup is infallible by construction: the meshes were just
        // added, so the ids are valid; ignore the impossible error branch
        // without panicking (no unwrap on any path, per conventions).
        let table = s
            .add_object(
                "Table",
                ObjectKind::Fixture,
                Pose::from_translation(DVec3::new(1600.0, 0.0, 720.0)),
                Some(table_mesh),
            )
            .ok();
        if let Some(table) = table
            && let Some(obj) = s.object_mut(table)
        {
            obj.display.color = Rgba([0.45, 0.48, 0.52, 1.0]);
        }
        let plate = s
            .add_object(
                "Plate",
                ObjectKind::Part,
                Pose::from_translation(DVec3::new(1450.0, -100.0, 720.0)),
                Some(plate_mesh),
            )
            .ok();
        if let Some(plate) = plate
            && let Some(obj) = s.object_mut(plate)
        {
            obj.display.color = Rgba([0.72, 0.55, 0.3, 1.0]);
        }
        let wobj = s
            .add_object(
                "wobj_plate",
                ObjectKind::WorkObject,
                Pose::from_translation(DVec3::new(1450.0, -100.0, 730.0)),
                None,
            )
            .ok();
        let t10 = s.add_target("Target_10", down(DVec3::new(50.0, 50.0, 0.0)), wobj);
        let t20 = s.add_target("Target_20", down(DVec3::new(250.0, 150.0, 0.0)), wobj);
        // Target_30 is the circle point of the demo's MoveC: together with
        // Target_20 (start) and Target_40 (end) it spans an exact half
        // circle of radius 50 mm around local (200, 150) on the plate, with
        // the circle point at 50 % of the arc (no restrict-placing warning).
        let t30 = s.add_target("Target_30", down(DVec3::new(200.0, 100.0, 0.0)), wobj);
        let t40 = s.add_target("Target_40", down(DVec3::new(150.0, 150.0, 0.0)), wobj);
        state.target_seq = 4;
        state.robot = robot::spawn_irb4600(s, Pose::IDENTITY).ok();
        // A three-move demo program over the plate: joint move in, linear
        // move across blending through a z10 corner zone into a half-circle
        // arc (speeds/zones are predefined names, program.rs).
        let mut path = ProgramPath::new("Path_10");
        path.rows = vec![
            ProgramRow {
                target: t10,
                kind: MoveKind::Joint,
                speed: "v1000".to_owned(),
                zone: "z50".to_owned(),
            },
            ProgramRow {
                target: t20,
                kind: MoveKind::Linear,
                speed: "v500".to_owned(),
                zone: "z10".to_owned(),
            },
            ProgramRow {
                target: t40,
                kind: MoveKind::Circular { via: t30 },
                speed: "v500".to_owned(),
                zone: "fine".to_owned(),
            },
        ];
        state.program.paths = vec![path];
        state
    }

    /// Set one robot joint (rad, clamped to its limit); no-op without a
    /// robot.
    pub fn set_robot_joint(&mut self, axis: usize, value: f64) {
        if let Some(robot) = &mut self.robot {
            robot.set_joint(&mut self.station, axis, value);
        }
    }

    /// Drive the robot to its all-zero calibration pose.
    pub fn robot_home(&mut self) {
        if let Some(robot) = &mut self.robot {
            robot.set_joints(&mut self.station, [0.0; 6]);
        }
    }

    /// Move the robot's flange onto a target (tool-less convention:
    /// flange normal against the target's +Z). Returns the IK solution.
    ///
    /// # Errors
    /// [`MoveError`] naming what failed; the robot does not move then.
    pub fn move_robot_to_target(&mut self, target: TargetId) -> Result<IkSolution, MoveError> {
        let pose = self
            .station
            .target_world_pose(target)
            .ok_or(MoveError::InvalidPose)?;
        let robot = self.robot.as_mut().ok_or(MoveError::NoBase)?;
        let flange = robot.flange_for_target(pose);
        robot.move_to_flange_world(&mut self.station, &flange)
    }

    /// Import a mesh or STEP file as a new `Part` at the world origin
    /// (place it from the object's panel). A STEP part keeps its exact
    /// circles for the circle-centre snap.
    ///
    /// # Errors
    /// [`ImportError`] from the underlying reader, or a mesh/scene error
    /// mapped into it.
    pub fn import_path(&mut self, path: &Path) -> Result<ImportedPart, ImportError> {
        let imported = read_part(path)?;
        self.add_read_part(path, imported)
    }

    /// Add a part read with [`read_part`] (on another thread, say) as
    /// [`AppState::import_path`] does: one undo step.
    ///
    /// # Errors
    /// A scene error mapped into [`ImportError`].
    pub fn add_read_part(
        &mut self,
        path: &Path,
        imported: import::Imported,
    ) -> Result<ImportedPart, ImportError> {
        let name = path
            .file_stem()
            .map_or_else(|| "Part".to_owned(), |s| s.to_string_lossy().into_owned());
        self.add_imported(name, imported, Pose::IDENTITY)
    }

    /// The synthetic "PlasmaCut-01" plate (docs/north-star.md: 300 × 200 ×
    /// 10 mm, four Ø30 mm holes) read through the STEP importer and laid
    /// on the demo table beside the demo plate — exact CAD to try the
    /// circle-centre snap on without a CAD file at hand.
    ///
    /// # Errors
    /// [`ImportError`] if the STEP reader rejects the generated file (a
    /// bug; tests guard it).
    pub fn add_demo_step_plate(&mut self) -> Result<ImportedPart, ImportError> {
        let text = step::sample::plate_step(&step::sample::plasma_plate());
        let imported = import::import_bytes(
            Format::Step,
            text.as_bytes(),
            None,
            ImportOptions::defaults_for(Format::Step),
        )?;
        let part = self.add_imported(
            "PlasmaPlate".to_owned(),
            imported,
            Pose::from_translation(DEMO_STEP_PLATE_AT),
        )?;
        if let Some(obj) = self.station.object_mut(part.id) {
            obj.display.color = Rgba([0.6, 0.66, 0.74, 1.0]);
        }
        Ok(part)
    }

    fn add_imported(
        &mut self,
        name: String,
        imported: import::Imported,
        pose: Pose,
    ) -> Result<ImportedPart, ImportError> {
        let triangles = imported.mesh.triangle_count();
        let circles = imported.circles.len();
        let mesh = self
            .station
            .add_mesh_with_circles(imported.mesh, imported.circles);
        let id = self
            .station
            .add_object(name.clone(), ObjectKind::Part, pose, Some(mesh))
            .map_err(|e| ImportError::Io(e.to_string()))?;
        self.journal.record(
            Step::RemoveObject(id),
            te(E::JournalImport).replacen("{}", &name, 1),
            None,
        );
        Ok(ImportedPart {
            id,
            name,
            triangles,
            circles,
            notes: imported.notes,
        })
    }

    /// Place an object (its pose relative to its parent, or the world), as
    /// one undo step. Robot links are driven by the joints and refuse it.
    /// `false` when the object does not exist or cannot be placed.
    pub fn set_object_pose(&mut self, id: ObjectId, pose: Pose) -> bool {
        self.place_object(id, pose, None)
    }

    /// [`AppState::set_object_pose`] from a number field being dragged or
    /// typed: changes with the same `key` fold into one undo step until
    /// the journal is sealed (the pointer released).
    pub fn set_object_pose_merged(&mut self, id: ObjectId, pose: Pose, key: u64) -> bool {
        self.place_object(id, pose, Some(key))
    }

    fn place_object(&mut self, id: ObjectId, pose: Pose, merge: Option<u64>) -> bool {
        let finite = pose.translation.is_finite() && pose.rotation.is_finite();
        let before = match self.station.object_mut(id) {
            Some(obj) if finite && !matches!(obj.kind, ObjectKind::RobotLink) => {
                std::mem::replace(&mut obj.local_pose, pose)
            }
            _ => return false,
        };
        if before != pose {
            let name = self
                .station
                .object(id)
                .map(|o| o.name.clone())
                .unwrap_or_default();
            self.journal.record(
                Step::ObjectPose { id, pose: before },
                te(E::JournalMove).replacen("{}", &name, 1),
                merge,
            );
        }
        true
    }

    /// Move a station target to a world pose (it stays in its work
    /// object), as one undo step. `false` for an unknown target, a work
    /// object that cannot be placed, or a pose that is not finite.
    pub fn set_station_target_world(&mut self, id: TargetId, world: Pose) -> bool {
        if !(world.translation.is_finite() && world.rotation.is_finite()) {
            return false;
        }
        let Some((before, name)) = self
            .station
            .targets()
            .iter()
            .find(|t| t.id == id)
            .map(|t| (t.pose, t.name.clone()))
        else {
            return false;
        };
        if !self.station.set_target_world_pose(id, world) {
            return false;
        }
        self.journal.record(
            Step::TargetPose { id, pose: before },
            te(E::JournalMove).replacen("{}", &name, 1),
            None,
        );
        true
    }

    /// Delete a station object, as one undo step. Returns its name.
    ///
    /// # Errors
    /// A sentence when it cannot go: a robot or its tool, objects hang
    /// below it, or targets are expressed in it.
    pub fn delete_object(&mut self, id: ObjectId) -> Result<String, String> {
        let obj = self
            .station
            .object(id)
            .ok_or_else(|| te(E::StepGone).to_owned())?;
        let name = obj.name.clone();
        if matches!(
            obj.kind,
            ObjectKind::Robot | ObjectKind::RobotLink | ObjectKind::Tool
        ) {
            return Err(te(E::RefuseDeleteRobot).replacen("{}", &name, 1));
        }
        let inverse = self
            .apply_step(Step::RemoveObject(id))
            .map_err(|e| format!("{name}: {e}"))?;
        self.journal
            .record(inverse, te(E::JournalDelete).replacen("{}", &name, 1), None);
        Ok(name)
    }

    /// Delete a station target, as one undo step. Returns its name.
    ///
    /// # Errors
    /// A sentence when program rows use it.
    pub fn delete_target(&mut self, id: TargetId) -> Result<String, String> {
        let name = self
            .station
            .targets()
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.name.clone())
            .ok_or_else(|| te(E::StepGone).to_owned())?;
        let inverse = self
            .apply_step(Step::RemoveTarget(id))
            .map_err(|e| format!("{name}: {e}"))?;
        self.journal
            .record(inverse, te(E::JournalDelete).replacen("{}", &name, 1), None);
        Ok(name)
    }

    /// Hide one object (right-click ▸ Hide); it is no longer selected.
    /// Returns its name.
    pub fn hide_object(&mut self, id: ObjectId) -> Option<String> {
        let obj = self.station.object_mut(id)?;
        obj.display.visible = false;
        let name = obj.name.clone();
        if self.selected == Some(id) {
            self.selected = None;
        }
        Some(name)
    }

    /// Show only `id`, the robot (links and tool) and the work objects
    /// (right-click ▸ Show only this). Returns its name.
    pub fn show_only(&mut self, id: ObjectId) -> Option<String> {
        let name = self.station.object(id)?.name.clone();
        let ids: Vec<ObjectId> = self.station.objects().iter().map(|o| o.id).collect();
        for other in ids {
            if let Some(o) = self.station.object_mut(other) {
                o.display.visible = other == id
                    || matches!(
                        o.kind,
                        ObjectKind::Robot
                            | ObjectKind::RobotLink
                            | ObjectKind::Tool
                            | ObjectKind::WorkObject
                    );
            }
        }
        Some(name)
    }

    /// Show every object again (right-click ▸ Show everything). Returns how
    /// many were hidden.
    pub fn show_all(&mut self) -> usize {
        let ids: Vec<ObjectId> = self.station.objects().iter().map(|o| o.id).collect();
        let mut shown = 0;
        for id in ids {
            if let Some(o) = self.station.object_mut(id)
                && !o.display.visible
            {
                o.display.visible = true;
                shown += 1;
            }
        }
        shown
    }

    /// Mount a tool on the robot (`None`: the flange, `tool0`), as one
    /// undo step.
    ///
    /// # Errors
    /// A sentence when there is no robot or the tool cannot be used.
    pub fn set_robot_tool(&mut self, tool: Option<crate::robot::ToolDef>) -> Result<(), String> {
        let robot = self
            .robot
            .as_mut()
            .ok_or_else(|| crate::i18n::tw(crate::i18n::WorkText::NoRobotToTeach).to_owned())?;
        let before = robot.tool.clone().map(Box::new);
        let label = tool.as_ref().map_or_else(
            || "Tool: tool0".to_owned(),
            |t| format!("Tool: {}", t.name.trim()),
        );
        robot.set_tool(&mut self.station, tool)?;
        self.journal
            .record(crate::journal::Step::RobotTool(before), label, None);
        Ok(())
    }

    /// The scene hit under a viewport pixel, if any. `pixel` is relative to
    /// the viewport's top-left corner, `size` is the viewport size.
    #[must_use]
    pub fn hit_at(&self, pixel: DVec2, size: DVec2) -> Option<SceneHit> {
        let ray = self.camera.ray_through(pixel, size)?;
        pick::pick(&self.station, ray)
    }

    /// Click with the select tool: select (and return) the object under the
    /// pixel, or clear the selection.
    pub fn click_select(&mut self, pixel: DVec2, size: DVec2) -> Option<ObjectId> {
        self.selected = self.hit_at(pixel, size).map(|h| h.object);
        self.selected
    }

    /// Click with the target tool: snap to the surface under the pixel and
    /// create a target there (world frame, approach orientation per
    /// `viewport::snap`).
    pub fn click_place_target(&mut self, pixel: DVec2, size: DVec2) -> Option<PlacedTarget> {
        let hit = self.hit_at(pixel, size)?;
        let snap = self.snap_hit(&hit)?;
        let name = self.new_target_name();
        // The snap gives the tool's frame (Z into the surface): that is
        // the target, as a robtarget is (robot::flange_pose_for_target).
        let pose = snap.pose;
        let id = self.station.add_target(name.clone(), pose, None);
        self.journal.record(
            Step::RemoveTarget(id),
            te(E::JournalPlace).replacen("{}", &name, 1),
            None,
        );
        Some(PlacedTarget {
            id,
            name,
            point: snap.point,
        })
    }

    /// Snap a hit using the current snap mode, building (and caching) the
    /// hit mesh's face index when the mode needs one.
    ///
    /// Vertex, Edge midpoint and Face origin all work on the planar face
    /// under the hit (`viewport::snap`), so all three get the index: a
    /// click then takes a corner or an edge of the outline
    /// [`Self::snap_face_outline`] shows, never a vertex or a diagonal
    /// that only the triangulation put inside the face. Circle centre and
    /// Free do not look at the face.
    pub fn snap_hit(&mut self, hit: &SceneHit) -> Option<Snap> {
        let mesh_id = self.station.object(hit.object)?.mesh?;
        let on_face = matches!(
            self.snap_mode,
            SnapMode::Vertex | SnapMode::EdgeMidpoint | SnapMode::FaceOrigin
        );
        let faces = if on_face {
            let mesh = self.station.mesh(mesh_id)?;
            Some(
                &*self
                    .face_cache
                    .entry(mesh_id.0)
                    .or_insert_with(|| FaceIndex::build(mesh)),
            )
        } else {
            None
        };
        snap::snap(&self.station, hit, self.snap_mode, faces)
    }

    /// The outline of the face under a hit, as the snap modes see it
    /// (world segments): the corners, edges and face a click snaps to.
    pub fn snap_face_outline(&mut self, hit: &SceneHit) -> Vec<[DVec3; 2]> {
        let Some(mesh_id) = self.station.object(hit.object).and_then(|o| o.mesh) else {
            return Vec::new();
        };
        let Some(mesh) = self.station.mesh(mesh_id) else {
            return Vec::new();
        };
        let faces = &*self
            .face_cache
            .entry(mesh_id.0)
            .or_insert_with(|| FaceIndex::build(mesh));
        snap::face_outline(&self.station, hit, Some(faces))
    }

    /// The bounds of everything drawn: the visible station objects plus,
    /// with an imported cell, its placed targets and work-object origins.
    #[must_use]
    pub fn scene_bounds(&self) -> Option<Aabb> {
        let station = self.station.visible_bounds();
        let cell = self.cell.as_ref().and_then(|cell| {
            let targets = cell.build.targets.iter().filter_map(|t| t.world);
            let frames = cell.build.frames.iter().map(|f| f.world);
            Aabb::from_points(
                targets
                    .chain(frames)
                    .map(|p| p.translation.as_vec3())
                    .filter(|p| p.is_finite()),
            )
        });
        match (station, cell) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (a, b) => a.or(b),
        }
    }

    /// Point the camera at the whole visible scene.
    pub fn fit_camera(&mut self, aspect: f64) {
        if let Some(bounds) = self.scene_bounds() {
            self.camera.fit(bounds, aspect);
        }
    }

    /// Every cell target's best relation to the exact CAD holes of the
    /// visible parts ([`holes::matches`]); empty without an opened backup
    /// or without exact holes.
    #[must_use]
    pub fn hole_matches(&self) -> Vec<HoleMatch> {
        let Some(cell) = &self.cell else {
            return Vec::new();
        };
        let circles = self.station.world_circles();
        if circles.is_empty() {
            return Vec::new();
        }
        let targets = cell
            .build
            .targets
            .iter()
            .enumerate()
            .filter_map(|(i, t)| t.world.map(|w| (i, w.translation)));
        holes::matches(targets, &circles)
    }

    /// Move the cell targets that sit near a CAD hole centre onto it,
    /// keeping their orientations: those in `only`, or all of them. One
    /// edit of the cell (one undo step); targets whose value is not a
    /// literal are left out. Returns how many moved.
    ///
    /// # Errors
    /// [`CellError`] from the edit (the program does not build, a work
    /// object cannot be placed); nothing changes then.
    pub fn snap_targets_to_holes(&mut self, only: Option<&[usize]>) -> Result<usize, CellError> {
        let matches = self.hole_matches();
        let Some(cell) = self.cell.as_mut() else {
            return Ok(0);
        };
        let moves: Vec<(usize, DVec3)> = matches
            .iter()
            .filter(|m| m.fit == HoleFit::NearCentre)
            .filter(|m| only.is_none_or(|o| o.contains(&m.target)))
            .filter(|m| cell.build.targets.get(m.target).is_some_and(|t| t.editable))
            .map(|m| (m.target, m.circle.centre))
            .collect();
        if moves.is_empty() {
            return Ok(0);
        }
        cell.move_targets_to(&moves, "onto CAD hole centres")
    }

    /// Put an object on a work object of the opened backup: its origin and
    /// axes on the work object's frame (`uframe ∘ oframe`). `false` when
    /// there is no such work object, it cannot be placed, or the object is
    /// not placeable.
    pub fn align_object_to_frame(&mut self, id: ObjectId, frame: usize) -> bool {
        let Some(world) = self
            .cell
            .as_ref()
            .and_then(|c| c.frame_world(&FrameRef::Frame(frame)))
        else {
            return false;
        };
        self.set_object_pose(id, world)
    }

    /// World bounds of the selected object, when it has geometry.
    #[must_use]
    pub fn selection_bounds(&self) -> Option<Aabb> {
        self.station.world_bounds(self.selected?)
    }

    /// Frame the selected object(s), keeping the view direction ("Fit
    /// selected"). `false` when nothing with geometry is selected.
    pub fn fit_camera_to_selection(&mut self, aspect: f64) -> bool {
        match self.multi_selection_bounds() {
            Some(bounds) => {
                self.camera.fit(bounds, aspect);
                true
            }
            None => false,
        }
    }

    /// Keep the clip planes covering the visible scene from the current
    /// camera target.
    pub fn update_scene_radius(&mut self) {
        if let Some(bounds) = self.scene_bounds() {
            let center_offset = (bounds.center().as_dvec3() - self.camera.target).length();
            self.camera
                .set_scene_radius(center_offset + f64::from(bounds.bounding_radius()));
        }
    }

    /// Find an object by its user-visible name. `Err` carries the count of
    /// matches (0 or >1) for an actionable message.
    ///
    /// # Errors
    /// The number of objects with that name, when it is not exactly one.
    pub fn object_by_name(&self, name: &str) -> Result<ObjectId, usize> {
        let mut matches = self.station.objects().iter().filter(|o| o.name == name);
        match (matches.next(), matches.next()) {
            (Some(o), None) => Ok(o.id),
            (None, _) => Err(0),
            (Some(_), Some(_)) => Err(2),
        }
    }

    /// The next `Target_N` by the counter (not checked against the station:
    /// [`AppState::new_target_name`] is).
    pub(crate) fn next_target_name(&mut self) -> String {
        self.target_seq += 1;
        format!("Target_{}", self.target_seq * 10)
    }

    /// Restore internal counters when rebuilding state from an archive
    /// (keeps later target names from colliding with loaded ones).
    pub(crate) fn restore_counters(&mut self, target_seq: u32) {
        self.target_seq = target_seq;
    }

    /// Find a target by name.
    #[must_use]
    pub fn target_by_name(&self, name: &str) -> Option<TargetId> {
        self.station
            .targets()
            .iter()
            .find(|t| t.name == name)
            .map(|t| t.id)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use viewport::camera::Ray;

    /// A ray pointing straight down at the demo plate's top face.
    fn ray_onto_plate() -> Ray {
        Ray {
            origin: DVec3::new(1600.0, 0.0, 2000.0),
            dir: DVec3::new(0.0, 0.0, -1.0),
        }
    }

    #[test]
    fn hide_show_only_and_show_all_and_what_picking_sees() {
        let mut state = AppState::demo();
        let plate = state.object_by_name("Plate").unwrap();
        let table = state.object_by_name("Table").unwrap();
        let visible = |s: &AppState, name: &str| {
            let id = s.object_by_name(name).unwrap();
            s.station.object(id).unwrap().display.visible
        };
        let picked = |s: &AppState| pick::pick(&s.station, ray_onto_plate()).map(|h| h.object);
        assert_eq!(picked(&state), Some(plate));

        // Show only the table: the plate goes, the robot and frames stay.
        assert_eq!(state.show_only(table).as_deref(), Some("Table"));
        assert!(visible(&state, "Table"));
        assert!(!visible(&state, "Plate"));
        assert!(visible(&state, "IRB4600_link3"));
        assert!(visible(&state, "wobj_plate"));
        // Picking goes through what is hidden.
        assert_eq!(picked(&state), Some(table));

        // Hide the selected table: nothing selected any more.
        state.selected = Some(table);
        assert_eq!(state.hide_object(table).as_deref(), Some("Table"));
        assert_eq!(state.selected, None);
        assert_eq!(picked(&state), None);

        assert_eq!(state.show_all(), 2);
        assert!(visible(&state, "Plate") && visible(&state, "Table"));
        assert_eq!(state.show_all(), 0);
    }

    #[test]
    fn demo_station_has_the_expected_entities() {
        let state = AppState::demo();
        let names: Vec<&str> = state
            .station
            .objects()
            .iter()
            .map(|o| o.name.as_str())
            .collect();
        assert_eq!(
            names,
            [
                "Table",
                "Plate",
                "wobj_plate",
                "IRB4600",
                "IRB4600_link1",
                "IRB4600_link2",
                "IRB4600_link3",
                "IRB4600_link4",
                "IRB4600_link5",
                "IRB4600_link6",
            ]
        );
        assert_eq!(state.station.targets().len(), 4);
        // The targets resolve through their work object to world coordinates.
        let t = state.station.targets()[0].id;
        let world = state.station.target_world_pose(t).unwrap();
        assert_eq!(world.translation, DVec3::new(1500.0, -50.0, 730.0));
        let t2 = state.station.targets()[1].id;
        let world2 = state.station.target_world_pose(t2).unwrap();
        assert_eq!(world2.translation, DVec3::new(1700.0, 50.0, 730.0));
        let t3 = state.station.targets()[2].id;
        let world3 = state.station.target_world_pose(t3).unwrap();
        assert_eq!(world3.translation, DVec3::new(1650.0, 0.0, 730.0));
        let t4 = state.station.targets()[3].id;
        let world4 = state.station.target_world_pose(t4).unwrap();
        assert_eq!(world4.translation, DVec3::new(1600.0, 50.0, 730.0));
        assert!(state.robot.is_some());
        // The demo program walks the targets in order and ends on the arc.
        let rows = &state.program.paths[0].rows;
        assert_eq!(state.program.paths.len(), 1);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].target, t);
        assert_eq!(rows[1].target, t2);
        assert_eq!(rows[2].target, t4);
        assert_eq!(rows[2].kind, MoveKind::Circular { via: t3 });
    }

    #[test]
    fn demo_robot_reaches_the_demo_target() {
        let mut state = AppState::demo();
        let t = state.station.targets()[0].id;
        let sol = state.move_robot_to_target(t).unwrap();
        let robot = state.robot.as_ref().unwrap();
        assert!(robot.model.within_limits(&sol.joints));
        let f = robot.flange_world(&state.station).unwrap();
        // Flange face on the target point, normal pointing down into it.
        assert!((f.translation - DVec3::new(1500.0, -50.0, 730.0)).length() < 0.01);
        let normal = f.rotation * DVec3::Z;
        assert!((normal - DVec3::new(0.0, 0.0, -1.0)).length() < 1e-6);
        // Jogging afterwards still works and clamps.
        state.set_robot_joint(0, 10.0);
        let j = state.robot.as_ref().unwrap().joints[0];
        assert!((j - f64::to_radians(180.0)).abs() < 1e-9);
        state.robot_home();
        assert_eq!(state.robot.as_ref().unwrap().joints, [0.0; 6]);
    }

    #[test]
    fn the_robot_takes_each_targets_position_and_orientation() {
        // A real cell's program: the TCP must coincide with the target's
        // whole frame — X on X, Y on Y, Z on Z — not just its point.
        let mut state = AppState::demo();
        let names = ["Target_10", "Target_20", "Target_30", "Target_40"];
        for name in names {
            let t = state.target_by_name(name).unwrap();
            // Turn the target about its Z, so a robot that only matched the
            // position (or only the tool axis) would show it.
            let mut world = state.station.target_world_pose(t).unwrap();
            world.rotation *= glam::DQuat::from_rotation_z(0.4);
            assert!(state.set_station_target_world(t, world));
            state.move_robot_to_target(t).unwrap();
            let robot = state.robot.as_ref().unwrap();
            let flange = robot.flange_world(&state.station).unwrap();
            assert!(
                (flange.translation - world.translation).length() < 1e-6,
                "{name}: at {:?}",
                flange.translation
            );
            for axis in [DVec3::X, DVec3::Y, DVec3::Z] {
                let got = flange.rotation * axis;
                let want = world.rotation * axis;
                assert!(
                    (got - want).length() < 1e-6,
                    "{name}: {axis:?} {got:?} vs {want:?}"
                );
            }
        }
    }

    #[test]
    fn object_lookup_reports_ambiguity() {
        let mut state = AppState::demo();
        assert!(state.object_by_name("Plate").is_ok());
        assert_eq!(state.object_by_name("missing"), Err(0));
        let mesh = state
            .station
            .add_mesh(Mesh::cuboid(glam::Vec3::ZERO, glam::Vec3::ONE));
        state
            .station
            .add_object("Plate", ObjectKind::Part, Pose::IDENTITY, Some(mesh))
            .unwrap();
        assert_eq!(state.object_by_name("Plate"), Err(2));
    }

    #[test]
    fn pick_and_place_target_snaps_to_face_origin() {
        let mut state = AppState::demo();
        state.snap_mode = SnapMode::FaceOrigin;
        let hit = pick::pick(&state.station, ray_onto_plate()).expect("ray hits the plate");
        let plate = state.object_by_name("Plate").unwrap();
        assert_eq!(hit.object, plate);
        let snap = state.snap_hit(&hit).expect("snap succeeds");
        // The plate's top face is 300x200 at z = 730, centred at (1600, 0).
        assert!((snap.point - DVec3::new(1600.0, 0.0, 730.0)).length() < 1e-6);
    }

    /// A ray straight down from z = 5000 at world (x, y).
    fn ray_down_at(x: f64, y: f64) -> Ray {
        Ray {
            origin: DVec3::new(x, y, 5000.0),
            dir: DVec3::NEG_Z,
        }
    }

    /// The demo station with the arm turned away from the plate (axis 1 at
    /// -90 degrees), so no robot link is between a ray from above and the
    /// plate's top face.
    fn demo_with_the_arm_aside() -> (AppState, ObjectId) {
        let mut state = AppState::demo();
        state.set_robot_joint(0, f64::to_radians(-90.0));
        let plate = state.object_by_name("Plate").unwrap();
        (state, plate)
    }

    #[test]
    fn edge_midpoint_on_the_demo_plate_ignores_the_triangulation_diagonal() {
        // The plate's top face (300 x 200 at z = 730, world corner
        // (1450, -100)) is two triangles split along the diagonal from
        // local (0, 0) to (300, 200). Local (100, 60) lies 5.5 mm from that
        // diagonal and 60 mm from the y = 0 edge, the nearest real edge.
        let (mut state, plate) = demo_with_the_arm_aside();
        state.snap_mode = SnapMode::EdgeMidpoint;
        let hit = pick::pick(&state.station, ray_down_at(1550.0, -40.0)).expect("hits the plate");
        assert_eq!(hit.object, plate);
        let on_the_edge = DVec3::new(1600.0, -100.0, 730.0);
        let on_the_diagonal = DVec3::new(1600.0, 0.0, 730.0);
        // The hit triangle alone would give the diagonal's midpoint: this
        // spot does tell the two rules apart.
        let triangle_only =
            snap::snap(&state.station, &hit, SnapMode::EdgeMidpoint, None).expect("snaps");
        assert_eq!(triangle_only.point, on_the_diagonal);
        // The app snaps to the face outline's nearest edge.
        let snap = state.snap_hit(&hit).expect("snaps");
        assert_eq!(snap.point, on_the_edge);
        assert_ne!(snap.point, on_the_diagonal);
        // The preview's outline holds that edge and no diagonal.
        let outline = state.snap_face_outline(&hit);
        assert_eq!(outline.len(), 4, "{outline:?}");
        assert!(
            outline.iter().any(|[a, b]| (*a + *b) * 0.5 == snap.point),
            "{outline:?}"
        );
        // A click with the Place tool's snap gives the tool frame on that
        // point: Z into the plate, X along world X.
        assert_eq!(snap.pose.translation, on_the_edge);
        assert!((snap.pose.rotation * DVec3::Z - DVec3::NEG_Z).length() < 1e-12);
        assert!((snap.pose.rotation * DVec3::X - DVec3::X).length() < 1e-12);
    }

    #[test]
    fn vertex_snap_ignores_interior_vertices() {
        // A 100 x 100 square at z = 0 fanned into four triangles around a
        // centre vertex, as a mesher may do. The centre is not a corner of
        // the face: all four triangles are one planar face and every spoke
        // is shared by two of them.
        let mesh = Mesh::new(
            vec![
                glam::Vec3::new(0.0, 0.0, 0.0),
                glam::Vec3::new(100.0, 0.0, 0.0),
                glam::Vec3::new(100.0, 100.0, 0.0),
                glam::Vec3::new(0.0, 100.0, 0.0),
                glam::Vec3::new(50.0, 50.0, 0.0),
            ],
            vec![[0, 1, 4], [1, 2, 4], [2, 3, 4], [3, 0, 4]],
        )
        .unwrap();
        let mut state = AppState::default();
        let mesh = state.station.add_mesh(mesh);
        let square = state
            .station
            .add_object("Square", ObjectKind::Part, Pose::IDENTITY, Some(mesh))
            .unwrap();
        state.snap_mode = SnapMode::Vertex;
        // (60, 30) is inside triangle [0, 1, 4], off every edge: 22.4 mm
        // from the centre vertex, 50 mm from the corner (100, 0).
        let hit = pick::pick(&state.station, ray_down_at(60.0, 30.0)).expect("hits the square");
        assert_eq!(hit.object, square);
        assert_eq!(hit.local.triangle, 0);
        let centre = DVec3::new(50.0, 50.0, 0.0);
        let corner = DVec3::new(100.0, 0.0, 0.0);
        // The hit triangle alone would give the centre vertex.
        let triangle_only =
            snap::snap(&state.station, &hit, SnapMode::Vertex, None).expect("snaps");
        assert_eq!(triangle_only.point, centre);
        // The app snaps to the nearest corner of the whole square.
        let snap = state.snap_hit(&hit).expect("snaps");
        assert_eq!(snap.point, corner);
        // The preview shows the square's four sides, none through the
        // centre, and the snapped corner is one of their ends.
        let outline = state.snap_face_outline(&hit);
        assert_eq!(outline.len(), 4, "{outline:?}");
        assert!(
            outline.iter().flatten().all(|p| *p != centre),
            "{outline:?}"
        );
        assert!(
            outline.iter().flatten().any(|p| *p == corner),
            "{outline:?}"
        );
        // Edge midpoint on the same hit. The hit triangle's nearest edge is
        // the spoke from (100, 0) to the centre, 7.1 mm away (the spoke
        // from (0, 0) is 21.2 mm away, the y = 0 side 30 mm): the triangle
        // alone would give that spoke's midpoint.
        let on_the_spoke = DVec3::new(75.0, 25.0, 0.0);
        let on_the_side = DVec3::new(50.0, 0.0, 0.0);
        let triangle_only =
            snap::snap(&state.station, &hit, SnapMode::EdgeMidpoint, None).expect("snaps");
        assert_eq!(triangle_only.point, on_the_spoke);
        // The app takes the y = 0 side, the nearest edge of the outline.
        state.snap_mode = SnapMode::EdgeMidpoint;
        assert_eq!(state.snap_hit(&hit).expect("snaps").point, on_the_side);
    }

    #[test]
    fn vertex_on_the_demo_plate_is_the_face_corner() {
        // A regression check only: it passes with or without the face
        // outline. The plate's top is a rectangle split in two, and every
        // point of either triangle is nearest to a corner that is also a
        // corner of the rectangle. `vertex_snap_ignores_interior_vertices`
        // is the test that tells the two rules apart.
        let (mut state, plate) = demo_with_the_arm_aside();
        state.snap_mode = SnapMode::Vertex;
        let hit = pick::pick(&state.station, ray_down_at(1470.0, -85.0)).expect("hits the plate");
        assert_eq!(hit.object, plate);
        let snap = state.snap_hit(&hit).expect("snaps");
        assert_eq!(snap.point, DVec3::new(1450.0, -100.0, 730.0));
    }

    #[test]
    fn free_and_face_origin_snaps_are_unchanged_by_the_outline_rule() {
        // Free is the hit point itself; Face origin already used the whole
        // face. Both on the spot the Edge midpoint test uses.
        let (mut state, plate) = demo_with_the_arm_aside();
        let hit = pick::pick(&state.station, ray_down_at(1550.0, -40.0)).expect("hits the plate");
        assert_eq!(hit.object, plate);
        state.snap_mode = SnapMode::Free;
        let free = state.snap_hit(&hit).expect("snaps");
        assert!((free.point - DVec3::new(1550.0, -40.0, 730.0)).length() < 1e-9);
        state.snap_mode = SnapMode::FaceOrigin;
        let face = state.snap_hit(&hit).expect("snaps");
        assert!((face.point - DVec3::new(1600.0, 0.0, 730.0)).length() < 1e-9);
    }

    #[test]
    fn import_of_a_missing_file_is_an_error_not_a_panic() {
        let mut state = AppState::default();
        let err = state
            .import_path(Path::new("does-not-exist.stl"))
            .unwrap_err();
        assert!(matches!(err, ImportError::Io(_)));
        let err = state
            .import_path(Path::new("wrong-extension.xyz"))
            .unwrap_err();
        assert!(matches!(err, ImportError::UnsupportedFormat(_)));
    }

    #[test]
    fn demo_step_plate_lands_on_the_table_and_snaps_to_hole_centres() {
        let mut state = AppState::demo();
        let part = state.add_demo_step_plate().unwrap();
        assert_eq!(part.circles, 8);
        assert!(part.notes.is_empty(), "{:?}", part.notes);
        let b = state.station.world_bounds(part.id).unwrap();
        assert!((b.min.as_dvec3() - DEMO_STEP_PLATE_AT).length() < 1e-3);
        assert!(
            (b.max.as_dvec3() - (DEMO_STEP_PLATE_AT + DVec3::new(300.0, 200.0, 10.0))).length()
                < 1e-3
        );
        state.snap_mode = SnapMode::CircleCentre;
        let hole = DVec3::new(150.0, 150.0, 10.0);
        let ray = viewport::camera::Ray {
            origin: DEMO_STEP_PLATE_AT + hole + DVec3::new(20.0, 0.0, 500.0),
            dir: DVec3::NEG_Z,
        };
        let hit = pick::pick(&state.station, ray).unwrap();
        assert_eq!(hit.object, part.id);
        let snap = state.snap_hit(&hit).unwrap();
        assert_eq!(snap.point, DEMO_STEP_PLATE_AT + hole);
        // Moved, the plate carries its exact centres along.
        let moved = Pose::from_translation(DVec3::new(1500.0, 120.0, 720.0));
        assert!(state.set_object_pose(part.id, moved));
        let ray = viewport::camera::Ray {
            origin: moved.translation + hole + DVec3::new(20.0, 0.0, 500.0),
            dir: DVec3::NEG_Z,
        };
        let hit = pick::pick(&state.station, ray).unwrap();
        assert_eq!(
            state.snap_hit(&hit).unwrap().point,
            moved.translation + hole
        );
        // Robot links are not placeable.
        let link = state.robot.as_ref().unwrap().links[0];
        assert!(!state.set_object_pose(link, Pose::IDENTITY));
        // "Fit selected" frames the plate, and does nothing without a
        // selection.
        state.selected = None;
        assert!(!state.fit_camera_to_selection(1.6));
        state.selected = Some(part.id);
        assert!(state.fit_camera_to_selection(1.6));
        let centre = state.station.world_bounds(part.id).unwrap().center();
        assert!((state.camera.target - centre.as_dvec3()).length() < 1e-3);
    }

    #[test]
    fn backup_targets_are_checked_against_cad_holes_and_snap_onto_them() {
        let root = std::env::temp_dir().join(format!(
            "openstation-state-holes-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let backup = root.join("SampleCell");
        crate::imported::write_sample_backup(&backup).unwrap();
        let mut state = AppState::default();
        state.import_backup(&backup).unwrap();
        assert!(state.hole_matches().is_empty(), "no CAD part yet");
        let part = state.add_demo_step_plate().unwrap();
        let (ps, start, wtable) = {
            let b = &state.cell.as_ref().unwrap().build;
            let ps = b.target_by_name("pStart").unwrap();
            let wtable = b.frames.iter().position(|f| f.name == "wTable").unwrap();
            (ps, b.targets[ps].world.unwrap().translation, wtable)
        };
        // The plate's first hole is at (60, 55) on its 10 mm top face: put
        // that centre 0.8 mm / −0.3 mm beside pStart.
        let at = start + DVec3::new(0.8, -0.3, 0.0) - DVec3::new(60.0, 55.0, 10.0);
        assert!(state.set_object_pose(part.id, Pose::from_translation(at)));
        let m = state.hole_matches();
        assert_eq!(m.len(), 1, "{m:?}");
        assert_eq!((m[0].target, m[0].fit), (ps, HoleFit::NearCentre));
        assert!((m[0].distance - 0.73f64.sqrt()).abs() < 1e-9);
        assert_eq!(m[0].circle.radius, 15.0);

        assert_eq!(state.snap_targets_to_holes(None).unwrap(), 1);
        let m = state.hole_matches();
        assert_eq!(m[0].fit, HoleFit::OnCentre);
        assert!(m[0].distance < 1e-4, "{}", m[0].distance);
        assert_eq!(state.cell.as_ref().unwrap().edits().len(), 1);
        assert_eq!(state.snap_targets_to_holes(None).unwrap(), 0);

        // Hidden, the part is not checked.
        state.station.object_mut(part.id).unwrap().display.visible = false;
        assert!(state.hole_matches().is_empty());
        // Aligned to the work object, the part's origin is on its frame.
        assert!(state.align_object_to_frame(part.id, wtable));
        let w = state.station.world_pose(part.id).unwrap();
        assert!((w.translation - DVec3::new(1300.0, -250.0, 500.0)).length() < 1e-9);
        assert!(!state.align_object_to_frame(part.id, 99));
        let _ = std::fs::remove_dir_all(&root);
    }
}
