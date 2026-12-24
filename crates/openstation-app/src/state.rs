//! The application's domain state, UI-free and fully drivable headless:
//! the station, the camera, selection, snap settings, and the operations
//! the UI and the automation hook both call. The E2E suite exercises this
//! same code through [`crate::hook::AppAutomation`] without a window.

use crate::holes::{self, HoleFit, HoleMatch};
use crate::i18n::{EditText as E, WorkText as W, te, tw};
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
use viewport::camera::{Camera, Ray};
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
    /// The new object (the first of [`ImportedPart::ids`]).
    pub id: ObjectId,
    /// Every new object, in the order the file lists them: one, or one
    /// per placed part of a STEP assembly ([`ImportAs::Parts`]).
    pub ids: Vec<ObjectId>,
    /// The name of the import: the file's name without its extension (a
    /// single part is called so, also when its file places it away from its
    /// origin; an assembly's parts keep their CAD names, made unique in the
    /// station).
    pub name: String,
    /// Distinct meshes added: 1, or an assembly's distinct shapes (parts
    /// of one shape share its mesh).
    pub shapes: usize,
    /// Triangles drawn: every new object's mesh counted once per object.
    pub triangles: usize,
    /// Exact circles kept, counted once per object (STEP and SAT parts; 0
    /// for meshes).
    pub circles: usize,
    /// The reader's notes: faces skipped and why, units assumed, …
    pub notes: Vec<String>,
}

/// How an import adds a STEP file that places several parts (an
/// assembly). A file of one part is one station part either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImportAs {
    /// One station part per placed part, at its placement and with its
    /// CAD name; parts of one shape share one mesh (`import as=parts`, the
    /// default).
    #[default]
    Parts,
    /// The whole file as one station part at the origin, every part at its
    /// placement inside it (`import as=one`).
    One,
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
    /// The object whose surface it was put on.
    pub object: ObjectId,
}

/// A ray from `origin` along `direction` (world, mm), with the direction
/// made unit length: what picking expects.
///
/// # Errors
/// A sentence when a value of either is not a finite number, or the
/// direction has no length.
pub fn unit_ray(origin: DVec3, direction: DVec3) -> Result<Ray, String> {
    let shown = |v: DVec3| format!("{}, {}, {}", v.x, v.y, v.z);
    if !origin.is_finite() {
        return Err(tw(W::RayBadOrigin).replacen("{}", &shown(origin), 1));
    }
    // `try_normalize` is `None` for a vector without length and for one
    // with a value that is not finite.
    let dir = direction
        .try_normalize()
        .ok_or_else(|| tw(W::RayNoDirection).replacen("{}", &shown(direction), 1))?;
    Ok(Ray { origin, dir })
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

/// [`read_part`], with how long reading, parsing, welding and converting
/// took (`perf.report` shows them for the window's import).
pub fn read_part_timed(
    path: &Path,
) -> (Result<import::Imported, ImportError>, import::ImportTiming) {
    import::import_file_timed(path, None)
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
    /// Objects' exact world bounds, per object for its mesh and pose
    /// (`AppState::exact_world_bounds`, asked every frame by panels).
    pub(crate) exact_bounds: std::sync::Mutex<crate::modeling::ExactBoundsCache>,
    /// The station's work frame: the frame the user works in by default —
    /// measurements are read in it, new targets are taught in it (a work
    /// object, the world, or a backup's work object).
    pub work_frame: crate::align::FrameChoice,
    /// The measurements kept in the 3D view and the frame they are read in.
    pub measures: crate::measure::Book,
    /// The user's collision settings: pairs turned on or off over the
    /// default matrix, and the near-miss clearance (`collision`).
    pub collision: crate::collision::CollisionSettings,
    /// The simulated I/O the user set up (`io.*`): the station's own
    /// signals, the scripted inputs, start values for a backup's EIO.cfg
    /// signals, and a station's automatic answer. Every run of the
    /// station or the opened backup uses it
    /// ([`crate::io::IoModel::setup_for_run`]).
    pub io: crate::io::IoModel,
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
            exact_bounds: std::sync::Mutex::default(),
            work_frame: crate::align::FrameChoice::World,
            measures: crate::measure::Book::default(),
            collision: crate::collision::CollisionSettings::default(),
            io: crate::io::IoModel::default(),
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
            exact_bounds: std::sync::Mutex::default(),
            work_frame: self.work_frame,
            measures: self.measures.clone(),
            collision: self.collision.clone(),
            io: self.io.clone(),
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
        fresh.robot = robot::spawn_robot(&mut fresh.station, cell.robot_desc, cell.base).ok();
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

    /// Drive the robot to its description's home position (all axes 0
    /// for every robot of the catalog: the calibration pose).
    pub fn robot_home(&mut self) {
        if let Some(robot) = &mut self.robot {
            let home = robot.home();
            robot.set_joints(&mut self.station, home);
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
        self.import_path_as(path, ImportAs::Parts)
    }

    /// [`AppState::import_path`], saying how a STEP assembly is added.
    ///
    /// # Errors
    /// As [`AppState::import_path`].
    pub fn import_path_as(
        &mut self,
        path: &Path,
        how: ImportAs,
    ) -> Result<ImportedPart, ImportError> {
        let imported = read_part(path)?;
        self.add_read_part(path, imported, how)
    }

    /// Add a part read with [`read_part`] (on another thread, say) as
    /// [`AppState::import_path`] does: one undo step; several new parts are
    /// selected together. A STEP assembly becomes one part per placed part
    /// ([`ImportAs::Parts`]) or one part of everything ([`ImportAs::One`],
    /// with a note that its parts were merged).
    ///
    /// # Errors
    /// A scene error mapped into [`ImportError`].
    pub fn add_read_part(
        &mut self,
        path: &Path,
        mut imported: import::Imported,
        how: ImportAs,
    ) -> Result<ImportedPart, ImportError> {
        let name = path
            .file_stem()
            .map_or_else(|| "Part".to_owned(), |s| s.to_string_lossy().into_owned());
        let part = match (imported.assembly.take(), how) {
            (Some(assembly), ImportAs::Parts) => {
                self.add_assembly(name, assembly, imported.notes)?
            }
            (Some(assembly), ImportAs::One) => {
                imported.notes.push(match assembly.instances.len() {
                    1 => te(E::ImportShownPlaced).to_owned(),
                    n => te(E::ImportMerged).replacen("{}", &n.to_string(), 1),
                });
                self.add_imported(name, imported, Pose::IDENTITY)?
            }
            (None, _) => self.add_imported(name, imported, Pose::IDENTITY)?,
        };
        // The parts of an assembly are what the user works on next: all of
        // them are selected, so one move, display change or delete acts on
        // every one. (A single part is focused by the window, as before.)
        if part.ids.len() > 1 {
            self.selection.clear();
            for &id in &part.ids {
                self.selection.insert(crate::selection::SelKey::Object(id));
            }
            self.selected = Some(part.id);
        }
        Ok(part)
    }

    /// A STEP assembly as one station part per placed part, at the world
    /// level (no parent), each at its placement and with its CAD name made
    /// unique in the station ([`AppState::free_part_name`]); the parts of
    /// one shape share its mesh. One undo step removes them all. A file
    /// whose one part is placed away from its origin is one part named
    /// after the file, as every single part is, at that placement.
    fn add_assembly(
        &mut self,
        file: String,
        assembly: import::ImportedAssembly,
        notes: Vec<String>,
    ) -> Result<ImportedPart, ImportError> {
        let import::ImportedAssembly {
            shapes, instances, ..
        } = assembly;
        let single = instances.len() == 1;
        let shapes: Vec<(station_model::scene::MeshId, usize, usize)> = shapes
            .into_iter()
            .map(|(mesh, circles)| {
                let (triangles, count) = (mesh.triangle_count(), circles.len());
                (
                    self.station.add_mesh_with_circles(mesh, circles),
                    triangles,
                    count,
                )
            })
            .collect();
        let mut ids: Vec<ObjectId> = Vec::with_capacity(instances.len());
        let (mut triangles, mut circles) = (0, 0);
        for instance in &instances {
            let added = shapes
                .get(instance.shape)
                .ok_or_else(|| te(E::ImportNoShape).replacen("{}", &instance.name, 1))
                .and_then(|&(mesh, t, c)| {
                    let name = if single {
                        file.clone()
                    } else {
                        self.free_part_name(&instance.name)
                    };
                    let id = self
                        .station
                        .add_object(name, ObjectKind::Part, instance.pose, Some(mesh))
                        .map_err(|e| e.to_string())?;
                    Ok((id, t, c))
                });
            match added {
                Ok((id, t, c)) => {
                    ids.push(id);
                    triangles += t;
                    circles += c;
                }
                Err(why) => {
                    // All or nothing: the parts added so far go again.
                    for &id in ids.iter().rev() {
                        let _ = self.station.remove_object(id);
                    }
                    return Err(ImportError::Io(why));
                }
            }
        }
        let Some(&first) = ids.first() else {
            return Err(ImportError::NoTriangles);
        };
        // Drawable at once; the edges and pick trees of the large ones are
        // built meanwhile, on one thread for the whole batch.
        let meshes: Vec<station_model::scene::MeshId> = shapes.iter().map(|s| s.0).collect();
        let _ = self.prewarm_meshes_in_background(&meshes);
        let label = if single {
            te(E::JournalImport).replacen("{}", &file, 1)
        } else {
            crate::i18n::fill(te(E::JournalImportParts), &[&file, &ids.len().to_string()])
        };
        self.journal.record(
            Step::Batch(ids.iter().rev().map(|&id| Step::RemoveObject(id)).collect()),
            label,
            None,
        );
        Ok(ImportedPart {
            id: first,
            ids,
            name: file,
            shapes: shapes.len(),
            triangles,
            circles,
            notes,
        })
    }

    /// `name` when no object, target or path uses it yet (case ignored, as
    /// [`AppState::name_in_use`]); else the first free `<base> 2`,
    /// `<base> 3`, …, where `<base>` is `name` without a ` <number>` at its
    /// end (the STEP reader numbers repeats inside one file that way, so a
    /// second import of an assembly goes on counting: "SplinePlate 3").
    /// Every command that names a part then finds exactly one.
    fn free_part_name(&self, name: &str) -> String {
        let free = |n: &str| !self.name_in_use(n) && self.program.path_index(n).is_none();
        if free(name) {
            return name.to_owned();
        }
        let base = match name.rsplit_once(' ') {
            Some((base, n))
                if !base.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) =>
            {
                base
            }
            _ => name,
        };
        (2u32..=u32::MAX)
            .map(|k| format!("{base} {k}"))
            .find(|n| free(n))
            .unwrap_or_else(|| name.to_owned())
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
        // Drawable at once; its edges and pick tree are built meanwhile.
        let _ = self.prewarm_in_background(mesh);
        self.journal.record(
            Step::RemoveObject(id),
            te(E::JournalImport).replacen("{}", &name, 1),
            None,
        );
        Ok(ImportedPart {
            id,
            ids: vec![id],
            name,
            shapes: 1,
            triangles,
            circles,
            notes: imported.notes,
        })
    }

    /// Build a large mesh's display edges and pick tree on a background
    /// thread, so neither the first pick nor the first edge display waits
    /// for them on the window's thread. The mesh is shared with the thread,
    /// not copied; a pick that comes before the build is done waits for it
    /// (each cache is built once, whoever asks first). `None` (nothing
    /// started) for an unknown mesh, a mesh at or below
    /// [`pick::BVH_PICK_MIN_TRIANGLES`] triangles (picked without the tree),
    /// or when no thread could be started (then the caches are built on
    /// first use, as before). The handle is for tests; nothing waits on it.
    pub fn prewarm_in_background(
        &self,
        id: station_model::scene::MeshId,
    ) -> Option<std::thread::JoinHandle<()>> {
        let mesh = self.station.mesh_arc(id)?;
        if mesh.triangle_count() <= pick::BVH_PICK_MIN_TRIANGLES {
            return None;
        }
        std::thread::Builder::new()
            .name("mesh-prewarm".to_owned())
            .spawn(move || mesh.prewarm())
            .ok()
    }

    /// The large meshes of the station (above
    /// [`pick::BVH_PICK_MIN_TRIANGLES`] triangles), shared, in id order.
    fn large_meshes(&self) -> Vec<std::sync::Arc<Mesh>> {
        // Meshes are stored append-only from id 0 up, so the ids end at the
        // first one the station does not have.
        (0..)
            .map(station_model::scene::MeshId)
            .map_while(|id| self.station.mesh_arc(id))
            .filter(|m| m.triangle_count() > pick::BVH_PICK_MIN_TRIANGLES)
            .collect()
    }

    /// [`AppState::prewarm_in_background`] for every large mesh of the
    /// station (after a station file is opened), on ONE background thread
    /// that builds them in turn, so a station of many parts does not start
    /// a burst of threads beside the window's first frames. `None` when the
    /// station has no large mesh or no thread could be started (the caches
    /// are then built on first use). The handle is for tests.
    pub fn prewarm_all_in_background(&self) -> Option<std::thread::JoinHandle<()>> {
        Self::prewarm_on_one_thread(self.large_meshes())
    }

    /// [`AppState::prewarm_in_background`] for the large meshes among
    /// `ids` (the shapes of one import), on ONE background thread. `None`
    /// when none of them is large or no thread could be started.
    pub fn prewarm_meshes_in_background(
        &self,
        ids: &[station_model::scene::MeshId],
    ) -> Option<std::thread::JoinHandle<()>> {
        let meshes = ids
            .iter()
            .filter_map(|&id| self.station.mesh_arc(id))
            .filter(|m| m.triangle_count() > pick::BVH_PICK_MIN_TRIANGLES)
            .collect();
        Self::prewarm_on_one_thread(meshes)
    }

    /// Prewarm `meshes` in turn on one background thread (`None`: nothing
    /// to do, or no thread).
    fn prewarm_on_one_thread(
        meshes: Vec<std::sync::Arc<Mesh>>,
    ) -> Option<std::thread::JoinHandle<()>> {
        if meshes.is_empty() {
            return None;
        }
        std::thread::Builder::new()
            .name("mesh-prewarm".to_owned())
            .spawn(move || {
                for mesh in meshes {
                    mesh.prewarm();
                }
            })
            .ok()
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
    /// `viewport::snap`). The click and [`Self::place_target_on_ray`] share
    /// everything after the ray through the pixel. `None` when nothing was
    /// placed.
    pub fn click_place_target(&mut self, pixel: DVec2, size: DVec2) -> Option<PlacedTarget> {
        let ray = self.camera.ray_through(pixel, size)?;
        self.place_target_on_ray(ray, None).ok()
    }

    /// Place a station target where a world ray meets the first visible
    /// surface, snapped by the current snap mode: in the world frame, the
    /// tool's Z into the surface (`viewport::snap`). One undo step.
    ///
    /// `ray.dir` need not be unit length. `name`: the target's name, or
    /// `None` for the next free `Target_N`.
    ///
    /// # Errors
    /// A sentence when the ray is not usable (a value that is not finite,
    /// a direction without length), a backup is open (its targets belong
    /// to a routine: [`Self::backup_place_on_ray`]), the name is not a free
    /// RAPID name, or the ray meets no surface the snap mode can use.
    /// Nothing changes then.
    pub fn place_target_on_ray(
        &mut self,
        ray: Ray,
        name: Option<&str>,
    ) -> Result<PlacedTarget, String> {
        self.place_target_on_ray_in(ray, name, None, self.snap_mode)
    }

    /// [`Self::place_target_on_ray`] with the target expressed in work
    /// object `frame` (`None`: the world) and snapped by `mode`, whatever
    /// the current snap mode is.
    ///
    /// # Errors
    /// As [`Self::place_target_on_ray`], and when `frame` is not a work
    /// object.
    pub fn place_target_on_ray_in(
        &mut self,
        ray: Ray,
        name: Option<&str>,
        frame: Option<ObjectId>,
        mode: SnapMode,
    ) -> Result<PlacedTarget, String> {
        let ray = unit_ray(ray.origin, ray.dir)?;
        if self.cell.is_some() {
            return Err(tw(W::PlaceRayBackup).to_owned());
        }
        let name = name.map(str::trim);
        if let Some(problem) = name.and_then(|n| self.target_name_problem(n)) {
            return Err(problem);
        }
        // The frame must be a work object (checked by local_in_frame),
        // before anything is looked for.
        self.local_in_frame(Pose::IDENTITY, frame)?;
        let (hit, snap) = self.snap_on_ray(ray, mode)?;
        // The snap gives the tool's frame (Z into the surface): that is
        // the target, as a robtarget is (robot::flange_pose_for_target).
        let pose = self.local_in_frame(snap.pose, frame)?;
        let name = match name {
            Some(n) => n.to_owned(),
            None => self.new_target_name(),
        };
        let id = self.station.add_target(name.clone(), pose, frame);
        self.journal.record(
            Step::RemoveTarget(id),
            te(E::JournalPlace).replacen("{}", &name, 1),
            None,
        );
        Ok(PlacedTarget {
            id,
            name,
            point: snap.point,
            object: hit.object,
        })
    }

    /// The first visible surface a ray meets and where `mode` snaps on it.
    ///
    /// # Errors
    /// A sentence when the ray meets nothing, or the surface has nothing
    /// the mode snaps to (Circle centre on a part without exact circles).
    pub(crate) fn snap_on_ray(
        &mut self,
        ray: Ray,
        mode: SnapMode,
    ) -> Result<(SceneHit, Snap), String> {
        let hit = pick::pick(&self.station, ray).ok_or_else(|| tw(W::NoSurfaceHere).to_owned())?;
        match self.snap_hit_as(&hit, mode) {
            Some(snap) => Ok((hit, snap)),
            None if mode == SnapMode::CircleCentre => {
                let name = self
                    .station
                    .object(hit.object)
                    .map(|o| o.name.clone())
                    .unwrap_or_default();
                Err(tw(W::NoCircleOn).replacen("{}", &name, 1))
            }
            None => Err(tw(W::NoSurfaceHere).to_owned()),
        }
    }

    /// Snap a hit using the current snap mode ([`Self::snap_hit_as`]).
    pub fn snap_hit(&mut self, hit: &SceneHit) -> Option<Snap> {
        self.snap_hit_as(hit, self.snap_mode)
    }

    /// Snap a hit using `mode`, building (and caching) the hit mesh's face
    /// index when the mode needs one.
    ///
    /// Vertex, Edge midpoint and Face origin all work on the planar face
    /// under the hit (`viewport::snap`), so all three get the index: a
    /// click then takes a corner or an edge of the outline
    /// [`Self::snap_face_outline`] shows, never a vertex or a diagonal
    /// that only the triangulation put inside the face. Circle centre and
    /// Free do not look at the face.
    pub fn snap_hit_as(&mut self, hit: &SceneHit, mode: SnapMode) -> Option<Snap> {
        let mesh_id = self.station.object(hit.object)?.mesh?;
        let on_face = matches!(
            mode,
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
        snap::snap(&self.station, hit, mode, faces)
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

    /// A ray pointing straight down at the demo plate's top face.
    fn ray_onto_plate() -> Ray {
        Ray {
            origin: DVec3::new(1600.0, 0.0, 2000.0),
            dir: DVec3::new(0.0, 0.0, -1.0),
        }
    }

    #[test]
    fn hide_show_only_and_show_all_and_what_picking_sees() {
        // Hiding and showing live in `crate::display` (each one undo step);
        // this checks what picking sees of them.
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
        assert_eq!(state.show_only(&[table]), Ok(1));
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
    fn place_target_on_ray_refuses_a_zero_direction() {
        let (mut state, _) = demo_with_the_arm_aside();
        let targets = state.station.targets().len();
        let from = DVec3::new(1550.0, -40.0, 5000.0);
        let ray = |dir: DVec3| Ray { origin: from, dir };
        // No length, or a value that is not a number.
        for dir in [
            DVec3::ZERO,
            DVec3::new(0.0, f64::NAN, -1.0),
            DVec3::new(f64::INFINITY, 0.0, -1.0),
        ] {
            let err = state.place_target_on_ray(ray(dir), None).unwrap_err();
            assert!(err.contains("The direction"), "{dir:?}: {err}");
            assert!(err.contains("0,0,-1"), "it says what to give: {err}");
        }
        // A start that is not a number.
        let err = state
            .place_target_on_ray(
                Ray {
                    origin: DVec3::new(f64::NAN, 0.0, 0.0),
                    dir: DVec3::NEG_Z,
                },
                None,
            )
            .unwrap_err();
        assert!(err.contains("The point"), "{err}");
        // A ray that meets nothing.
        let err = state.place_target_on_ray(ray(DVec3::Z), None).unwrap_err();
        assert_eq!(err, tw(W::NoSurfaceHere));
        // Nothing was placed, recorded, or named.
        assert_eq!(state.station.targets().len(), targets);
        assert_eq!(state.journal.undo_len(), 0);
        // A direction of any other length is as good as a unit one.
        state.snap_mode = SnapMode::Free;
        let long = state
            .place_target_on_ray(ray(DVec3::new(0.0, 0.0, -1e6)), None)
            .unwrap();
        let short = state
            .place_target_on_ray(ray(DVec3::new(0.0, 0.0, -1e-6)), None)
            .unwrap();
        assert!((long.point - DVec3::new(1550.0, -40.0, 730.0)).length() < 1e-9);
        assert!((short.point - long.point).length() < 1e-9);
        // The counter was not used up by the refusals: the next free names.
        assert_eq!(
            (long.name.as_str(), short.name.as_str()),
            ("Target_50", "Target_60")
        );
    }

    #[test]
    fn place_target_on_ray_names_and_refuses_duplicates() {
        let (mut state, plate) = demo_with_the_arm_aside();
        state.snap_mode = SnapMode::EdgeMidpoint;
        let ray = ray_down_at(1550.0, -40.0);
        let placed = state.place_target_on_ray(ray, Some(" pEdge ")).unwrap();
        assert_eq!(placed.name, "pEdge", "the name, trimmed");
        assert_eq!(placed.point, DVec3::new(1600.0, -100.0, 730.0));
        assert_eq!(placed.object, plate);
        assert_eq!(state.target_by_name("pEdge"), Some(placed.id));
        // In the world frame, the tool's Z into the plate, X along world X.
        let target = state.station.targets().iter().find(|t| t.id == placed.id);
        let target = target.unwrap();
        assert_eq!(target.frame, None);
        assert_eq!(target.pose.translation, placed.point);
        assert!((target.pose.rotation * DVec3::Z - DVec3::NEG_Z).length() < 1e-12);
        assert!((target.pose.rotation * DVec3::X - DVec3::X).length() < 1e-12);
        // One undo step, and undo takes the target away again.
        assert_eq!(state.journal.undo_len(), 1);
        assert!(state.is_dirty());

        // A name something has already (RAPID names ignore case): a target,
        // a part, a path.
        let targets = state.station.targets().len();
        for taken in ["pEdge", "PEDGE", "Target_10", "Plate", "path_10"] {
            let err = state.place_target_on_ray(ray, Some(taken)).unwrap_err();
            assert!(err.contains("already used"), "{taken}: {err}");
            assert!(err.contains(taken), "{taken}: {err}");
        }
        // A name RAPID cannot take.
        for (bad, why) in [
            ("1st", "not a RAPID name"),
            ("two words", "not a RAPID name"),
            ("", "Give a name"),
            ("MoveL", "RAPID instruction"),
            ("WHILE", "RAPID reserves"),
        ] {
            let err = state.place_target_on_ray(ray, Some(bad)).unwrap_err();
            assert!(err.contains(why), "{bad:?}: {err}");
        }
        assert_eq!(state.station.targets().len(), targets);
        assert_eq!(state.journal.undo_len(), 1);

        // Without a name: the next free Target_N (the demo has 10 to 40).
        let auto = state.place_target_on_ray(ray, None).unwrap();
        assert_eq!(auto.name, "Target_50");
        assert!(state.undo().is_ok());
        assert_eq!(state.target_by_name("Target_50"), None);
        assert!(state.undo().is_ok());
        assert_eq!(state.target_by_name("pEdge"), None);
    }

    #[test]
    fn place_target_on_ray_in_a_work_object_with_a_snap_of_its_own() {
        let (mut state, _) = demo_with_the_arm_aside();
        let wobj = state.object_by_name("wobj_plate").unwrap();
        let table = state.object_by_name("Table").unwrap();
        // The current snap mode is not used when one is given.
        state.snap_mode = SnapMode::Free;
        let placed = state
            .place_target_on_ray_in(
                ray_down_at(1470.0, -85.0),
                Some("pCorner"),
                Some(wobj),
                SnapMode::Vertex,
            )
            .unwrap();
        assert_eq!(state.snap_mode, SnapMode::Free, "left as it was");
        // The plate's corner, which is the work object's origin: the world
        // point, and the target's own value in the work object.
        assert_eq!(placed.point, DVec3::new(1450.0, -100.0, 730.0));
        let target = state.station.targets().iter().find(|t| t.id == placed.id);
        let target = target.unwrap();
        assert_eq!(target.frame, Some(wobj));
        assert_eq!(target.pose.translation, DVec3::ZERO);
        let world = state.station.target_world_pose(placed.id).unwrap();
        assert_eq!(world.translation, placed.point);
        // Not a work object: refused before anything is placed.
        let err = state
            .place_target_on_ray_in(
                ray_down_at(1470.0, -85.0),
                None,
                Some(table),
                SnapMode::Vertex,
            )
            .unwrap_err();
        assert_eq!(err, tw(W::NotAWorkObject));
        // Circle centre on a part without exact circles says so.
        let err = state
            .place_target_on_ray_in(
                ray_down_at(1470.0, -85.0),
                None,
                None,
                SnapMode::CircleCentre,
            )
            .unwrap_err();
        assert!(
            err.contains("Plate") && err.contains("no exact circles"),
            "{err}"
        );
        assert_eq!(state.station.targets().len(), 5);
    }

    #[test]
    fn a_click_places_what_the_ray_through_its_pixel_places() {
        // The Place tool's click is the ray through the pixel and nothing
        // else: the same target either way.
        let (mut by_click, _) = demo_with_the_arm_aside();
        let (mut by_ray, _) = demo_with_the_arm_aside();
        let size = DVec2::new(1280.0, 800.0);
        for state in [&mut by_click, &mut by_ray] {
            state.snap_mode = SnapMode::EdgeMidpoint;
            state.camera.set_preset(viewport::camera::ViewPreset::Top);
            state.fit_camera(size.x / size.y);
        }
        let pixel = by_click
            .camera
            .project(DVec3::new(1550.0, -40.0, 730.0), size)
            .unwrap();
        let clicked = by_click.click_place_target(pixel, size).unwrap();
        let ray = by_ray.camera.ray_through(pixel, size).unwrap();
        let cast = by_ray.place_target_on_ray(ray, None).unwrap();
        assert_eq!(clicked, cast);
        assert_eq!(clicked.point, DVec3::new(1600.0, -100.0, 730.0));
        assert_eq!(
            by_click.station.target_world_pose(clicked.id),
            by_ray.station.target_world_pose(cast.id)
        );
        // A click beside everything places nothing.
        assert_eq!(
            by_click.click_place_target(DVec2::new(1.0, 1.0), size),
            None
        );
        assert_eq!(by_click.journal.undo_len(), 1);
    }

    #[test]
    fn place_target_on_ray_refuses_a_backup() {
        // A backup's targets belong to a routine: the station call refuses
        // and names the command that adds one there.
        let root = std::env::temp_dir().join(format!(
            "openstation-state-ray-backup-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let backup = root.join("SampleCell");
        crate::imported::write_sample_backup(&backup).unwrap();
        let mut state = AppState::default();
        state.import_backup(&backup).unwrap();
        // A box to aim at, so the refusal is not for want of a surface.
        let mesh = state.station.add_mesh(Mesh::cuboid(
            glam::Vec3::ZERO,
            glam::Vec3::new(300.0, 200.0, 10.0),
        ));
        state
            .station
            .add_object(
                "Box",
                ObjectKind::Part,
                Pose::from_translation(DVec3::new(1300.0, -250.0, 490.0)),
                Some(mesh),
            )
            .unwrap();
        let ray = ray_down_at(1400.0, -150.0);
        assert!(pick::pick(&state.station, ray).is_some());
        let undo_before = state.journal.undo_len();
        let err = state.place_target_on_ray(ray, None).unwrap_err();
        assert!(err.contains("backup"), "{err}");
        assert!(
            err.contains("target.snap") && err.contains("path="),
            "{err}"
        );
        assert!(state.station.targets().is_empty());
        assert_eq!(state.journal.undo_len(), undo_before);
        assert!(!state.cell.as_ref().unwrap().is_changed());
        // The Place tool's click goes the same way: nothing placed.
        let size = DVec2::new(1280.0, 800.0);
        state.fit_camera(size.x / size.y);
        let pixel = state
            .camera
            .project(DVec3::new(1400.0, -150.0, 500.0), size)
            .unwrap();
        assert_eq!(state.click_place_target(pixel, size), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Waits (up to a minute) until something has built the mesh's tree.
    fn tree_gets_built(mesh: &Mesh) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while std::time::Instant::now() < deadline {
            if mesh.bvh_if_built().is_some() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }

    /// A generated 20 000-triangle torus (n = 100) written to `dir`.
    fn torus_file(dir: &Path) -> std::path::PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let file = dir.join("torus.glb");
        let bytes = station_model::gltf_sample::torus_glb(100, false).unwrap();
        std::fs::write(&file, bytes).unwrap();
        file
    }

    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "openstation-state-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ))
    }

    #[test]
    fn prewarm_in_background_builds_the_bvh() {
        let dir = scratch_dir("prewarm");
        let file = torus_file(&dir);
        // The unindexed file is welded on the way in: n² vertices.
        let (read, timing) = read_part_timed(&file);
        let imported = read.unwrap();
        assert_eq!(imported.mesh.triangle_count(), 20_000);
        assert_eq!(imported.mesh.positions().len(), 10_000);
        assert!(timing.weld > std::time::Duration::ZERO, "{timing:?}");
        // A mesh stored without the import path has no tree yet; the
        // background build makes it, shared with the station's copy.
        let mut state = AppState::demo();
        let id = state.station.add_mesh(imported.mesh.clone());
        assert!(state.station.mesh(id).unwrap().bvh_if_built().is_none());
        let handle = state.prewarm_in_background(id).expect("a thread");
        handle.join().unwrap();
        let mesh = state.station.mesh(id).unwrap();
        assert!(mesh.bvh_if_built().is_some());
        assert!(std::sync::Arc::ptr_eq(
            mesh.bvh_if_built().unwrap(),
            state.station.mesh_arc(id).unwrap().bvh_if_built().unwrap()
        ));
        // Small meshes (picked without a tree) and unknown ids: nothing.
        let plate = state.object_by_name("Plate").unwrap();
        let plate_mesh = state.station.object(plate).unwrap().mesh.unwrap();
        assert!(state.prewarm_in_background(plate_mesh).is_none());
        assert!(
            state
                .prewarm_in_background(station_model::scene::MeshId(usize::MAX))
                .is_none()
        );
        // The window's import (read, then add) starts the build by itself:
        // nothing else here asks for the tree, yet it gets built.
        let part = state
            .add_read_part(&file, imported, ImportAs::Parts)
            .unwrap();
        let added = state.station.object(part.id).unwrap().mesh.unwrap();
        assert!(tree_gets_built(state.station.mesh(added).unwrap()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prewarm_of_an_import_batch_builds_its_large_meshes_on_one_thread() {
        let dir = scratch_dir("prewarm-batch");
        let file = torus_file(&dir);
        let mut state = AppState::demo();
        let big = [
            state.station.add_mesh(read_part(&file).unwrap().mesh),
            state.station.add_mesh(read_part(&file).unwrap().mesh),
        ];
        let plate = state.object_by_name("Plate").unwrap();
        let small = state.station.object(plate).unwrap().mesh.unwrap();
        let handle = state
            .prewarm_meshes_in_background(&[big[0], small, big[1]])
            .expect("one thread");
        handle.join().unwrap();
        for id in big {
            assert!(state.station.mesh(id).unwrap().bvh_if_built().is_some());
        }
        // Only small meshes (or none): no thread.
        assert!(state.prewarm_meshes_in_background(&[small]).is_none());
        assert!(state.prewarm_meshes_in_background(&[]).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn station_load_prewarms_every_large_mesh() {
        let dir = scratch_dir("prewarm-load");
        let file = torus_file(&dir);
        let mut state = AppState::demo();
        let part = state.import_path(&file).unwrap();
        let saved = dir.join("with-torus.ostation");
        crate::archive::save_file(&state, &saved).unwrap();
        // Opened again: the torus's tree is built without being asked for.
        let loaded = crate::archive::load_file(&saved).unwrap();
        let torus = loaded.object_by_name(&part.name).unwrap();
        let mesh = loaded.station.object(torus).unwrap().mesh.unwrap();
        assert!(tree_gets_built(loaded.station.mesh(mesh).unwrap()));
        // Every mesh above the pick threshold is built by ONE thread (the
        // handle is a single thread's), none other.
        let mut state = loaded;
        for _ in 0..3 {
            state.station.add_mesh(read_part(&file).unwrap().mesh);
        }
        let large: Vec<_> = (0..)
            .map(station_model::scene::MeshId)
            .map_while(|id| state.station.mesh(id))
            .filter(|m| m.triangle_count() > pick::BVH_PICK_MIN_TRIANGLES)
            .collect();
        assert!(large.len() >= 4);
        assert!(large.iter().skip(1).all(|m| m.bvh_if_built().is_none()));
        let handle = state.prewarm_all_in_background().expect("one thread");
        handle.join().unwrap();
        assert!(large.iter().all(|m| m.bvh_if_built().is_some()));
        // A station of small meshes only starts nothing.
        assert!(AppState::demo().prewarm_all_in_background().is_none());
        let _ = std::fs::remove_dir_all(&dir);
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
