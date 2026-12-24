//! The `.ostation` station archive (format 1): one JSON document holding
//! the station (meshes, objects, targets), the robot setup, the program
//! and the target RobotWare — everything needed to reopen a station and
//! get the identical simulation back.
//!
//! Save → load → save is byte-identical (ordered members, exact `f64`
//! round-trip via [`crate::jsonio`]), which is what makes the archive
//! verifiable inside a hashed package (`backup` crate).
//!
//! The robot is stored as its catalog model, base pose, joints and tool
//! and respawned on load (its link geometry is generated, not data). v1 boundary: objects
//! attached to the robot (tools) are not archivable yet and refuse the
//! save with a clear message.

use crate::jsonio::{self, Json};
use crate::program::{MoveKind, ProgramPath, ProgramRow};
use crate::robot;
use crate::state::AppState;
use glam::{DQuat, DVec3, Vec3};
use kine::collide::BodyKey;
use station_model::mesh::{CircleFeature, Mesh};
use station_model::robots::{self, RobotDescription};
use station_model::scene::{DisplayMode, ObjectId, ObjectKind, Pose, Rgba, TargetId};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// Format marker inside the file.
pub const FORMAT: &str = "ostation";
/// Current format version: 2 since the program holds paths
/// (`program.paths[]`: `name`, `main`, `rows`). Version 1 files (one
/// `program.rows` list, run by `main`) still load: their rows become one
/// path, `Path_10`, called from `main`. Within a version, program rows
/// gained a `kind` field (`"movej"` / `"movel"` / `"movec"` + `via`) and the
/// loader keeps accepting the older `linear` bool.
///
/// Version 3: a target's pose is the tool frame, as a robtarget is (Z
/// into the surface; `robot::flange_pose_for_target`). Versions 1 and 2
/// kept Z out of the surface with the tool frame at target ∘ Rx(π); their
/// targets are turned by Rx(π) on loading, so they generate the same
/// RAPID as before.
///
/// Version 4: a path may call other paths (`program.paths[].calls[]`:
/// `at`, the number of the path's moves before the call, and `path`, the
/// callee's name). Written only by stations that have calls; the others
/// are still written as version 3, byte for byte as before.
///
/// Version 5 ([`V_ROBOT_MODEL`]): the robot may be any robot of the
/// catalog (`station_model::robots`); `robot.model` holds its id, for
/// example `irb1200-7-0.7`. Written only by stations whose robot is not
/// the IRB 4600-40/2.55; that robot keeps writing the model string older
/// files wrote (`IRB4600-40/2.55`), so its stations keep their version
/// and their exact bytes, and an older build refuses a station with
/// another robot instead of showing the wrong one.
///
/// Version 6 ([`V_COLLISION`]): the collision settings (`collision`:
/// `clearance` in mm and `pairs[]` of `a`, `b` and `on`, each body
/// `"base"`, `"link1"` … `"link6"`, `"tool"` or `{"object": id}`), the
/// pairs the user turned on or off over the default matrix. Written only
/// when they differ from the defaults; other stations keep their version
/// and their bytes.
///
/// Version 7 ([`V_RUNS_FROM_CODE`]): the station runs its RAPID code as
/// written (`program.runs`: `"code"`), not the text its paths generate.
/// Written only for such a station, so that an older build refuses the
/// file instead of running the paths; other stations keep their version
/// and their bytes (docs/decisions.md, package M4-d1a).
///
/// A file is written with the lowest version that holds its content; a
/// later format change adds its own condition above the others in
/// `save_text` (highest version first).
pub const VERSION: f64 = V_RUNS_FROM_CODE;
/// The version that added path calls, instructions, process tags, given
/// configurations and the program's own speeds.
const V4: f64 = 4.0;
/// The version that added robots other than the IRB 4600-40/2.55.
pub const V_ROBOT_MODEL: f64 = 5.0;
/// The version that added the collision settings.
pub const V_COLLISION: f64 = 6.0;
/// The version that added stations that run their code as written.
pub const V_RUNS_FROM_CODE: f64 = 7.0;
/// Every version this build reads.
const READABLE_VERSIONS: [f64; 7] = [
    1.0,
    2.0,
    3.0,
    V4,
    V_ROBOT_MODEL,
    V_COLLISION,
    V_RUNS_FROM_CODE,
];
/// The model string station files have always written for the
/// IRB 4600-40/2.55 (one of its aliases in the catalog); still written for
/// it, so its stations keep their bytes.
const LEGACY_MODEL: &str = "IRB4600-40/2.55";
/// The oldest version this build still reads.
const OLDEST_VERSION: f64 = 1.0;

/// Why a save or load failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveError {
    /// An OS-level file operation failed.
    Io {
        /// The file involved.
        path: String,
        /// The underlying error text.
        error: String,
    },
    /// The file is not valid JSON.
    Json(String),
    /// The JSON does not describe a loadable station.
    Schema(String),
}

impl std::fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, error } => write!(f, "{path}: {error}"),
            Self::Json(e) => write!(f, "not valid JSON ({e})"),
            Self::Schema(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ArchiveError {}

fn schema(msg: impl Into<String>) -> ArchiveError {
    ArchiveError::Schema(msg.into())
}

// ---- Saving --------------------------------------------------------------

/// The `robot.model` a station file holds for `robot`: its catalog id,
/// except the IRB 4600-40/2.55, which keeps the string older files wrote.
fn model_string(robot: &robot::RobotInstance) -> &'static str {
    if robot.description.id == robots::DEFAULT_ID {
        LEGACY_MODEL
    } else {
        robot.description.id
    }
}

/// The robot a station file's `robot.model` names: an id, name or alias of
/// the catalog. A file without one holds the IRB 4600-40/2.55 (every file
/// before the catalog wrote its string; a missing one is read leniently).
///
/// # Errors
/// [`ArchiveError::Schema`] naming the model and the robots this build
/// carries.
fn robot_from_model(model: Option<&str>) -> Result<&'static RobotDescription, ArchiveError> {
    let Some(model) = model else {
        return Ok(&robots::IRB4600_40_255);
    };
    // The sentence lists every robot this build carries, so the model is
    // shown by at most its first 40 characters.
    robots::find(model).ok_or_else(|| schema(unknown_robot_model(&jsonio::clipped_to(model, 40))))
}

/// The sentence for a robot model this build does not carry, listing the
/// ids it does.
#[must_use]
pub fn unknown_robot_model(model: &str) -> String {
    let ids: Vec<&str> = robots::catalog().iter().map(|d| d.id).collect();
    crate::paths::fill(
        crate::i18n::tw(crate::i18n::WorkText::UnknownRobotModel),
        &[&model, &ids.join(", ")],
    )
}

/// Serialize the state to `.ostation` JSON text.
///
/// # Errors
/// [`ArchiveError`] — notably when an object is attached to the robot
/// (not archivable yet).
pub fn save_text(state: &AppState) -> Result<String, ArchiveError> {
    let station = &state.station;
    // Objects belonging to the robot are respawned on load, not stored.
    let robot_ids: Vec<ObjectId> = state.robot.as_ref().map_or_else(Vec::new, |r| {
        let mut ids = vec![r.base];
        ids.extend(r.links);
        ids.extend(r.tool_object);
        ids
    });
    let mut mesh_ids: Vec<usize> = Vec::new();
    let mut objects = Vec::new();
    for o in station.objects() {
        if robot_ids.contains(&o.id) {
            continue;
        }
        if let Some(p) = o.parent
            && robot_ids.contains(&p)
        {
            return Err(schema(format!(
                "'{}' is attached to the robot; attaching parts to the robot is not \
                 archivable yet",
                o.name
            )));
        }
        let mesh_index = match o.mesh {
            Some(m) => {
                let idx = mesh_ids.iter().position(|x| *x == m.0).unwrap_or_else(|| {
                    mesh_ids.push(m.0);
                    mesh_ids.len() - 1
                });
                #[allow(clippy::cast_precision_loss)]
                Json::Num(idx as f64)
            }
            None => Json::Null,
        };
        #[allow(clippy::cast_precision_loss)]
        let parent = match o.parent {
            Some(p) => Json::Num(p.0 as f64),
            None => Json::Null,
        };
        #[allow(clippy::cast_precision_loss)]
        objects.push(Json::Obj(vec![
            ("id".to_owned(), Json::Num(o.id.0 as f64)),
            ("name".to_owned(), Json::Str(o.name.clone())),
            ("kind".to_owned(), Json::Str(kind_name(o.kind)?.to_owned())),
            ("pose".to_owned(), pose_json(o.local_pose)),
            ("parent".to_owned(), parent),
            ("mesh".to_owned(), mesh_index),
            (
                "display".to_owned(),
                Json::Obj(vec![
                    (
                        "mode".to_owned(),
                        Json::Str(mode_name(o.display.mode).to_owned()),
                    ),
                    ("visible".to_owned(), Json::Bool(o.display.visible)),
                    (
                        "opacity".to_owned(),
                        Json::Num(f64::from(o.display.opacity())),
                    ),
                    ("color".to_owned(), rgba_json(o.display.color)),
                ]),
            ),
        ]));
    }
    let meshes: Vec<Json> = mesh_ids
        .iter()
        .map(|idx| {
            let Some(mesh) = station.mesh(station_model::scene::MeshId(*idx)) else {
                return Err(schema("an object references a missing mesh"));
            };
            let mut positions = Vec::with_capacity(mesh.positions().len() * 3);
            for p in mesh.positions() {
                positions.push(Json::Num(f64::from(p.x)));
                positions.push(Json::Num(f64::from(p.y)));
                positions.push(Json::Num(f64::from(p.z)));
            }
            let mut triangles = Vec::with_capacity(mesh.triangles().len() * 3);
            for t in mesh.triangles() {
                for i in t {
                    triangles.push(Json::Num(f64::from(*i)));
                }
            }
            let mut fields = vec![
                ("positions".to_owned(), Json::Arr(positions)),
                ("triangles".to_owned(), Json::Arr(triangles)),
            ];
            // A CAD part's real edges and exact circles: written only when
            // present, so mesh-only stations keep their exact bytes.
            if let Some(outline) = mesh.outline() {
                let flat = outline
                    .iter()
                    .flatten()
                    .map(|i| Json::Num(f64::from(*i)))
                    .collect();
                fields.push(("outline".to_owned(), Json::Arr(flat)));
            }
            let circles = station.circles(station_model::scene::MeshId(*idx));
            if !circles.is_empty() {
                fields.push(("circles".to_owned(), circles_json(circles)));
            }
            Ok(Json::Obj(fields))
        })
        .collect::<Result<_, _>>()?;
    #[allow(clippy::cast_precision_loss)]
    let targets: Vec<Json> = station
        .targets()
        .iter()
        .map(|t| {
            let frame = match t.frame {
                Some(f) => Json::Num(f.0 as f64),
                None => Json::Null,
            };
            Json::Obj(vec![
                ("id".to_owned(), Json::Num(t.id.0 as f64)),
                ("name".to_owned(), Json::Str(t.name.clone())),
                ("pose".to_owned(), pose_json(t.pose)),
                ("frame".to_owned(), frame),
            ])
        })
        .collect();
    let rapid_json = match &state.rapid {
        Some(code) => {
            let mut fields = vec![
                ("text".to_owned(), Json::Str(code.text.clone())),
                (
                    "synced_from".to_owned(),
                    Json::Str(code.synced_from.clone()),
                ),
            ];
            // Written only when the station was taken from the code (an
            // optional key: readers that do not know it ignore it).
            if let Some(from) = &code.station_from {
                fields.push(("station_from".to_owned(), Json::Str(from.clone())));
            }
            Json::Obj(fields)
        }
        None => Json::Null,
    };
    let robot_json = match &state.robot {
        Some(r) => {
            let base_pose = station
                .object(r.base)
                .map(|o| o.local_pose)
                .unwrap_or(Pose::IDENTITY);
            Json::Obj(vec![
                ("model".to_owned(), Json::Str(model_string(r).to_owned())),
                ("base".to_owned(), pose_json(base_pose)),
                (
                    "joints".to_owned(),
                    Json::Arr(r.joints.iter().map(|j| Json::Num(*j)).collect()),
                ),
                (
                    "tool".to_owned(),
                    r.tool.as_ref().map_or(Json::Null, |t| {
                        Json::Obj(vec![
                            ("name".to_owned(), Json::Str(t.name.clone())),
                            ("tframe".to_owned(), pose_json(t.tframe)),
                            ("mass".to_owned(), Json::Num(t.mass_kg)),
                            (
                                "cog".to_owned(),
                                Json::Arr(t.cog.to_array().map(Json::Num).to_vec()),
                            ),
                        ])
                    }),
                ),
            ])
        }
        None => Json::Null,
    };
    #[allow(clippy::cast_precision_loss)]
    let row_json = |row: &ProgramRow| {
        let kind = match row.kind {
            MoveKind::Joint => "movej",
            MoveKind::Linear => "movel",
            MoveKind::Circular { .. } => "movec",
        };
        let mut fields = vec![
            ("target".to_owned(), Json::Num(row.target.0 as f64)),
            ("kind".to_owned(), Json::Str(kind.to_owned())),
        ];
        if let MoveKind::Circular { via } = row.kind {
            fields.push(("via".to_owned(), Json::Num(via.0 as f64)));
        }
        fields.push(("speed".to_owned(), Json::Str(row.speed.clone())));
        fields.push(("zone".to_owned(), Json::Str(row.zone.clone())));
        Json::Obj(fields)
    };
    #[allow(clippy::cast_precision_loss)]
    let paths: Vec<Json> = state
        .program
        .paths
        .iter()
        .map(|p| {
            let mut fields = vec![
                ("name".to_owned(), Json::Str(p.name.clone())),
                ("main".to_owned(), Json::Bool(p.in_main)),
                (
                    "rows".to_owned(),
                    Json::Arr(p.rows.iter().map(row_json).collect()),
                ),
            ];
            // Written only when there are calls, so other stations keep
            // their exact bytes (and their version).
            if !p.calls.is_empty() {
                fields.push((
                    "calls".to_owned(),
                    Json::Arr(
                        p.calls
                            .iter()
                            .map(|c| {
                                Json::Obj(vec![
                                    ("at".to_owned(), Json::Num(c.at.min(p.rows.len()) as f64)),
                                    ("path".to_owned(), Json::Str(c.path.clone())),
                                ])
                            })
                            .collect(),
                    ),
                ));
            }
            if !p.instructions.is_empty() {
                fields.push((
                    "instructions".to_owned(),
                    Json::Arr(
                        p.instructions
                            .iter()
                            .map(|ins| {
                                Json::Obj(vec![
                                    ("at".to_owned(), Json::Num(ins.at.min(p.rows.len()) as f64)),
                                    ("text".to_owned(), Json::Str(ins.text.clone())),
                                ])
                            })
                            .collect(),
                    ),
                ));
            }
            // The process template that made it, and each move's section.
            if let Some(tag) = &p.process {
                fields.push((
                    "process".to_owned(),
                    Json::Obj(vec![
                        ("template".to_owned(), Json::Str(tag.template.clone())),
                        (
                            "thickness_mm".to_owned(),
                            tag.thickness_tenths
                                .map_or(Json::Null, |t| Json::Num(f64::from(t) / 10.0)),
                        ),
                        (
                            "roles".to_owned(),
                            Json::Arr(
                                tag.roles
                                    .iter()
                                    .map(|r| Json::Str(crate::program::role_id(*r).to_owned()))
                                    .collect(),
                            ),
                        ),
                    ]),
                ));
            }
            Json::Obj(fields)
        })
        .collect();
    // The lowest version that holds the content, so an older build refuses
    // the file instead of dropping something without a word: a robot other
    // than the IRB 4600-40/2.55 needs version 5; calls, instructions, given
    // configurations and the program's own speeds need version 4.
    let other_robot = state
        .robot
        .as_ref()
        .is_some_and(|r| r.description.id != robots::DEFAULT_ID);
    let v4_content = state
        .program
        .paths
        .iter()
        .any(|p| !p.calls.is_empty() || !p.instructions.is_empty() || p.process.is_some())
        || !state.program.confs.is_empty()
        || !state.program.speeds.is_empty();
    let collision = collision_json(state);
    let runs_code = state.program.runs == crate::program::RunsFrom::Code;
    let version = if runs_code {
        V_RUNS_FROM_CODE
    } else if collision.is_some() {
        V_COLLISION
    } else if other_robot {
        V_ROBOT_MODEL
    } else if v4_content {
        V4
    } else {
        3.0
    };
    #[allow(clippy::cast_precision_loss)]
    let confs: Vec<Json> = state
        .program
        .confs
        .iter()
        .map(|(t, c)| {
            Json::Obj(vec![
                ("target".to_owned(), Json::Num(t.0 as f64)),
                (
                    "conf".to_owned(),
                    Json::Arr(
                        [c.cf1, c.cf4, c.cf6, c.cfx]
                            .iter()
                            .map(|v| Json::Num(f64::from(*v)))
                            .collect(),
                    ),
                ),
            ])
        })
        .collect();
    let mut program_fields = vec![
        (
            "module".to_owned(),
            Json::Str(state.program.module_name.clone()),
        ),
        ("paths".to_owned(), Json::Arr(paths)),
    ];
    if !confs.is_empty() {
        program_fields.push(("confs".to_owned(), Json::Arr(confs)));
    }
    // The program's own speeds: name and TCP speed (mm/s).
    if !state.program.speeds.is_empty() {
        program_fields.push((
            "speeds".to_owned(),
            Json::Obj(
                state
                    .program
                    .speeds
                    .iter()
                    .map(|(n, t)| (n.clone(), Json::Num(f64::from(*t) / 10.0)))
                    .collect(),
            ),
        ));
    }
    // Which text runs: written only for a station that runs its code.
    if runs_code {
        program_fields.push((
            "runs".to_owned(),
            Json::Str(crate::program::RunsFrom::Code.word().to_owned()),
        ));
    }
    let global_mode = match station.global_mode {
        Some(m) => Json::Str(mode_name(m).to_owned()),
        None => Json::Null,
    };
    let mut fields = vec![
        ("format".to_owned(), Json::Str(FORMAT.to_owned())),
        ("version".to_owned(), Json::Num(version)),
        (
            "robotware".to_owned(),
            Json::Str(state.program.robotware.clone()),
        ),
        ("global_mode".to_owned(), global_mode),
        ("meshes".to_owned(), Json::Arr(meshes)),
        ("objects".to_owned(), Json::Arr(objects)),
        ("targets".to_owned(), Json::Arr(targets)),
        ("rapid".to_owned(), rapid_json),
        ("robot".to_owned(), robot_json),
        ("program".to_owned(), Json::Obj(program_fields)),
    ];
    // Written only when set (File ▸ New station), so other stations keep
    // their exact bytes.
    if let Some(name) = &state.station_name {
        fields.insert(2, ("name".to_owned(), Json::Str(name.clone())));
    }
    // Linked controller backup (optional, additive): stored separately from
    // the backup's own `.tar`/folder so saving a station preserves 3D parts,
    // robot setup, and unsaved RAPID edits without overwriting the backup.
    if let Some(cell) = &state.cell {
        let mut backup_fields = vec![(
            "origin".to_owned(),
            Json::Str(cell.origin.to_string_lossy().into_owned()),
        )];
        let edits: Vec<Json> = cell
            .modules
            .iter()
            .filter(|m| m.is_changed())
            .map(|m| {
                Json::Obj(vec![
                    ("path".to_owned(), Json::Str(m.path.clone())),
                    ("text".to_owned(), Json::Str(m.text.clone())),
                ])
            })
            .collect();
        if !edits.is_empty() {
            backup_fields.push(("edits".to_owned(), Json::Arr(edits)));
        }
        fields.push(("backup".to_owned(), Json::Obj(backup_fields)));
    }
    // The work frame and the kept measurements (optional, additive; an
    // older build passes over them). Measurements are kept as the
    // `measure` commands that make them again.
    if state.work_frame != crate::align::FrameChoice::World
        && let Some(r) = crate::measure::frame_ref(state, state.work_frame)
    {
        fields.push(("work_frame".to_owned(), Json::Str(r)));
    }
    if !state.measures.kept.is_empty() {
        let kept: Vec<Json> = state
            .measures
            .kept
            .iter()
            .map(|k| Json::Str(k.measure.to_call(state).to_text()))
            .collect();
        fields.push(("measures".to_owned(), Json::Arr(kept)));
    }
    if let Some(r) = state
        .measures
        .frame
        .and_then(|f| crate::measure::frame_ref(state, f))
    {
        fields.push(("measure_frame".to_owned(), Json::Str(r)));
    }
    if let Some(c) = collision {
        fields.push(("collision".to_owned(), c));
    }
    // The simulated I/O (optional, additive, no new version: an older
    // build passes over it; written only when something is set up, so
    // other stations keep their bytes).
    if let Some(io) = crate::io::to_json(state) {
        fields.push(("io".to_owned(), io));
    }
    let doc = Json::Obj(fields);
    jsonio::write(&doc).map_err(|e| ArchiveError::Json(e.to_string()))
}

/// Save to a file.
///
/// # Errors
/// [`ArchiveError`] with the path on I/O failure.
pub fn save_file(state: &AppState, path: &Path) -> Result<(), ArchiveError> {
    let text = save_text(state)?;
    std::fs::write(path, text).map_err(|e| ArchiveError::Io {
        path: path.display().to_string(),
        error: e.to_string(),
    })
}

// ---- Loading ---------------------------------------------------------------

#[cfg(test)]
thread_local! {
    /// Stations loaded on this thread, for tests that show a station is
    /// built once.
    static LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times [`load_text`] ran on this thread (tests only).
#[cfg(test)]
pub(crate) fn loads_on_this_thread() -> usize {
    LOADS.with(std::cell::Cell::get)
}

/// How long the parts of a station load took (`perf.report`, the perf
/// check's station lines). A load that fails keeps the times of the parts
/// it reached.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoadTiming {
    /// Reading the file's text (zero for [`load_text_timed`]).
    pub read: Duration,
    /// Parsing the JSON.
    pub parse: Duration,
    /// Rebuilding the meshes from the parsed numbers or blobs.
    pub meshes: Duration,
    /// Everything else: objects, targets, robot, program, settings.
    pub build: Duration,
    /// Reopening a linked controller backup and putting its saved edits
    /// back (`ImportedCell::open` + `restore_module_texts`); zero without
    /// a linked backup.
    pub cell: Duration,
}

impl LoadTiming {
    /// The phases in order, by name.
    #[must_use]
    pub fn phases(&self) -> [(&'static str, Duration); 5] {
        [
            ("read", self.read),
            ("parse", self.parse),
            ("meshes", self.meshes),
            ("build", self.build),
            ("cell", self.cell),
        ]
    }

    /// The phases added up.
    #[must_use]
    pub fn total(&self) -> Duration {
        self.read + self.parse + self.meshes + self.build + self.cell
    }
}

/// Rebuild a full application state from `.ostation` text. The camera
/// starts fresh (view state is not part of the station).
///
/// # Errors
/// [`ArchiveError`] naming the first schema problem.
pub fn load_text(text: &str) -> Result<AppState, ArchiveError> {
    load_text_timed(text).0
}

/// [`load_text`], with how long its parts took.
pub fn load_text_timed(text: &str) -> (Result<AppState, ArchiveError>, LoadTiming) {
    let mut timing = LoadTiming::default();
    let started = Instant::now();
    let result = load_text_into(text, &mut timing);
    // Whatever was not parsing, meshes or the backup was building.
    timing.build = started
        .elapsed()
        .saturating_sub(timing.parse + timing.meshes + timing.cell);
    (result, timing)
}

fn load_text_into(text: &str, timing: &mut LoadTiming) -> Result<AppState, ArchiveError> {
    #[cfg(test)]
    LOADS.with(|n| n.set(n.get() + 1));
    let parse_started = Instant::now();
    let parsed = jsonio::parse(text).map_err(|e| ArchiveError::Json(e.to_string()));
    timing.parse = parse_started.elapsed();
    let doc = parsed?;
    // Text and numbers from the file are shown by `jsonio::shown` and
    // `shown_number`: short, without control characters (the
    // malformed-input harness found them copied whole; docs/decisions.md,
    // package REL-a3b).
    let format = doc.get("format").and_then(Json::str).unwrap_or_default();
    if format != FORMAT {
        return Err(schema(format!(
            "not an OpenStation station file (format {})",
            jsonio::shown(format)
        )));
    }
    let version = doc.get("version").and_then(Json::num).unwrap_or(0.0);
    if !READABLE_VERSIONS.contains(&version) {
        return Err(schema(format!(
            "station format version {} is not supported by this build \
             (expected {OLDEST_VERSION} to {VERSION})",
            shown_number(version)
        )));
    }

    let mut state = AppState::default();
    let station = &mut state.station;

    // Meshes, in file order; their index is the reference the objects use.
    let meshes_started = Instant::now();
    let mesh_ids = read_meshes(&doc, station);
    timing.meshes = meshes_started.elapsed();
    let mesh_ids = mesh_ids?;
    load_rest(&doc, version, state, &mesh_ids, timing)
}

/// The meshes of a parsed station file into `station`, in file order.
fn read_meshes(
    doc: &Json,
    station: &mut station_model::scene::Station,
) -> Result<Vec<station_model::scene::MeshId>, ArchiveError> {
    let mut mesh_ids = Vec::new();
    for (i, m) in doc
        .get("meshes")
        .and_then(Json::arr)
        .unwrap_or(&[])
        .iter()
        .enumerate()
    {
        let positions = read_vec3s(m.get("positions"), &format!("meshes[{i}].positions"))?;
        let triangles =
            read_u32_tuples::<3>(m.get("triangles"), &format!("meshes[{i}].triangles"))?;
        let mut mesh =
            Mesh::new(positions, triangles).map_err(|e| schema(format!("meshes[{i}]: {e}")))?;
        // A CAD part's real edges and exact circles (optional, additive).
        if m.get("outline").is_some() {
            let outline = read_u32_tuples::<2>(m.get("outline"), &format!("meshes[{i}].outline"))?;
            mesh = mesh
                .with_outline(outline)
                .map_err(|e| schema(format!("meshes[{i}]: {e}")))?;
        }
        let circles = read_circles(m.get("circles"), &format!("meshes[{i}].circles"))?;
        mesh_ids.push(station.add_mesh_with_circles(mesh, circles));
    }
    Ok(mesh_ids)
}

/// Everything after the meshes: objects, targets, robot, program, the
/// linked backup (timed as `cell`) and the settings.
#[allow(clippy::too_many_lines)]
fn load_rest(
    doc: &Json,
    version: f64,
    mut state: AppState,
    mesh_ids: &[station_model::scene::MeshId],
    timing: &mut LoadTiming,
) -> Result<AppState, ArchiveError> {
    let station = &mut state.station;
    // Objects: add in order, then wire parents and display properties.
    let mut object_map: HashMap<u64, ObjectId> = HashMap::new();
    let objects = doc.get("objects").and_then(Json::arr).unwrap_or(&[]);
    for (i, o) in objects.iter().enumerate() {
        let ctx = format!("objects[{i}]");
        let old_id = read_u64(o.get("id"), &format!("{ctx}.id"))?;
        let name = o
            .get("name")
            .and_then(Json::str)
            .ok_or_else(|| schema(format!("{ctx}.name is missing")))?;
        let kind = kind_from_name(
            o.get("kind")
                .and_then(Json::str)
                .ok_or_else(|| schema(format!("{ctx}.kind is missing")))?,
        )
        .ok_or_else(|| schema(format!("{ctx}.kind is unknown")))?;
        let pose = read_pose(o.get("pose"), &format!("{ctx}.pose"))?;
        let mesh = match o.get("mesh") {
            Some(Json::Null) | None => None,
            Some(v) => {
                let idx = read_u64(Some(v), &format!("{ctx}.mesh"))? as usize;
                Some(*mesh_ids.get(idx).ok_or_else(|| {
                    schema(format!("{ctx}.mesh points past the mesh list ({idx})"))
                })?)
            }
        };
        let id = station
            .add_object(name, kind, pose, mesh)
            .map_err(|e| schema(format!("{ctx}: {e}")))?;
        object_map.insert(old_id, id);
    }
    // Parents and display, second pass (parents may point forward).
    for (i, o) in objects.iter().enumerate() {
        let ctx = format!("objects[{i}]");
        let old_id = read_u64(o.get("id"), &format!("{ctx}.id"))?;
        let Some(&new_id) = object_map.get(&old_id) else {
            continue;
        };
        let parent = match o.get("parent") {
            Some(Json::Null) | None => None,
            Some(v) => {
                let pid = read_u64(Some(v), &format!("{ctx}.parent"))?;
                Some(*object_map.get(&pid).ok_or_else(|| {
                    schema(format!("{ctx}.parent references a missing object ({pid})"))
                })?)
            }
        };
        let Some(obj) = station.object_mut(new_id) else {
            continue;
        };
        obj.parent = parent;
        if let Some(d) = o.get("display") {
            if let Some(mode) = d.get("mode").and_then(Json::str) {
                obj.display.mode = mode_from_name(mode)
                    .ok_or_else(|| schema(format!("{ctx}.display.mode is unknown")))?;
            }
            if let Some(v) = d.get("visible").and_then(Json::boolean) {
                obj.display.visible = v;
            }
            if let Some(opacity) = d.get("opacity").and_then(Json::num) {
                #[allow(clippy::cast_possible_truncation)]
                obj.display.set_opacity(opacity as f32);
            }
            if let Some(c) = d.get("color") {
                obj.display.color = read_rgba(Some(c), &format!("{ctx}.display.color"))?;
            }
        }
    }

    // Targets.
    let mut target_map: HashMap<u64, TargetId> = HashMap::new();
    for (i, t) in doc
        .get("targets")
        .and_then(Json::arr)
        .unwrap_or(&[])
        .iter()
        .enumerate()
    {
        let ctx = format!("targets[{i}]");
        let old_id = read_u64(t.get("id"), &format!("{ctx}.id"))?;
        let name = t
            .get("name")
            .and_then(Json::str)
            .ok_or_else(|| schema(format!("{ctx}.name is missing")))?;
        let mut pose = read_pose(t.get("pose"), &format!("{ctx}.pose"))?;
        if version < 3.0 {
            pose = pose.compose(Pose {
                translation: glam::DVec3::ZERO,
                rotation: glam::DQuat::from_rotation_x(std::f64::consts::PI),
            });
        }
        let frame = match t.get("frame") {
            Some(Json::Null) | None => None,
            Some(v) => {
                let fid = read_u64(Some(v), &format!("{ctx}.frame"))?;
                Some(*object_map.get(&fid).ok_or_else(|| {
                    schema(format!(
                        "{ctx}.frame references a missing work object ({fid})"
                    ))
                })?)
            }
        };
        let id = station.add_target(name, pose, frame);
        target_map.insert(old_id, id);
    }

    // Global display mode.
    station.global_mode = match doc.get("global_mode") {
        Some(Json::Str(s)) => {
            Some(mode_from_name(s).ok_or_else(|| schema("global_mode is unknown".to_owned()))?)
        }
        _ => None,
    };

    // Robot: respawn and restore joints.
    if let Some(r) = doc.get("robot").filter(|r| !r.is_null()) {
        let base = read_pose(r.get("base"), "robot.base")?;
        let joints_json = r
            .get("joints")
            .and_then(Json::arr)
            .ok_or_else(|| schema("robot.joints is missing"))?;
        if joints_json.len() != 6 {
            return Err(schema(format!(
                "robot.joints has {} values (expected 6)",
                joints_json.len()
            )));
        }
        let mut joints = [0.0_f64; 6];
        for (i, j) in joints_json.iter().enumerate() {
            joints[i] = j
                .num()
                .ok_or_else(|| schema(format!("robot.joints[{i}] is not a number")))?;
        }
        let model = match r.get("model") {
            None | Some(Json::Null) => None,
            Some(m) => Some(
                m.str()
                    .ok_or_else(|| schema("robot.model is not a robot model's name"))?,
            ),
        };
        let desc = robot_from_model(model)?;
        let mut instance = robot::spawn_robot(station, desc, base)
            .map_err(|e| schema(format!("robot could not be respawned: {e}")))?;
        instance.set_joints(station, joints);
        if let Some(t) = r.get("tool").filter(|t| !t.is_null()) {
            let name = t
                .get("name")
                .and_then(Json::str)
                .ok_or_else(|| schema("robot.tool.name is missing".to_owned()))?;
            let tframe = read_pose(t.get("tframe"), "robot.tool.tframe")?;
            let mass_kg = t
                .get("mass")
                .and_then(Json::num)
                .ok_or_else(|| schema("robot.tool.mass is missing".to_owned()))?;
            let cog = t
                .get("cog")
                .and_then(Json::arr)
                .filter(|c| c.len() == 3)
                .and_then(|c| Some(glam::DVec3::new(c[0].num()?, c[1].num()?, c[2].num()?)))
                .ok_or_else(|| schema("robot.tool.cog needs three numbers".to_owned()))?;
            let tool = robot::ToolDef {
                name: name.to_owned(),
                tframe,
                mass_kg,
                cog,
            };
            instance
                .set_tool(station, Some(tool))
                .map_err(|e| schema(format!("robot.tool: {e}")))?;
        }
        state.robot = Some(instance);
    }

    // The synchronized RAPID code.
    if let Some(r) = doc.get("rapid").filter(|r| !r.is_null()) {
        let text = r
            .get("text")
            .and_then(Json::str)
            .ok_or_else(|| schema("rapid.text is missing".to_owned()))?;
        let synced_from = r
            .get("synced_from")
            .and_then(Json::str)
            .ok_or_else(|| schema("rapid.synced_from is missing".to_owned()))?;
        state.rapid = Some(crate::workflow::RapidCode {
            text: text.to_owned(),
            synced_from: synced_from.to_owned(),
            station_from: r.get("station_from").and_then(Json::str).map(str::to_owned),
        });
    }

    // Program.
    if let Some(p) = doc.get("program") {
        if let Some(name) = p.get("module").and_then(Json::str) {
            state.program.module_name = name.to_owned();
        }
        if let Some(paths) = p.get("paths").and_then(Json::arr) {
            for (i, path) in paths.iter().enumerate() {
                let ctx = format!("program.paths[{i}]");
                let name = path
                    .get("name")
                    .and_then(Json::str)
                    .ok_or_else(|| schema(format!("{ctx}.name is missing")))?;
                let mut out = ProgramPath::new(name);
                out.in_main = path.get("main").and_then(Json::boolean).unwrap_or(true);
                out.rows = read_rows(
                    path.get("rows").and_then(Json::arr).unwrap_or(&[]),
                    &format!("{ctx}.rows"),
                    &target_map,
                )?;
                for (k, call) in path
                    .get("calls")
                    .and_then(Json::arr)
                    .unwrap_or(&[])
                    .iter()
                    .enumerate()
                {
                    let cctx = format!("{ctx}.calls[{k}]");
                    let at = read_u64(call.get("at"), &format!("{cctx}.at"))?;
                    let callee = call
                        .get("path")
                        .and_then(Json::str)
                        .ok_or_else(|| schema(format!("{cctx}.path is missing")))?;
                    out.calls.push(crate::program::PathCall {
                        at: usize::try_from(at)
                            .unwrap_or(usize::MAX)
                            .min(out.rows.len()),
                        path: callee.to_owned(),
                    });
                }
                for (k, ins) in path
                    .get("instructions")
                    .and_then(Json::arr)
                    .unwrap_or(&[])
                    .iter()
                    .enumerate()
                {
                    let ictx = format!("{ctx}.instructions[{k}]");
                    let at = read_u64(ins.get("at"), &format!("{ictx}.at"))?;
                    let text = ins
                        .get("text")
                        .and_then(Json::str)
                        .ok_or_else(|| schema(format!("{ictx}.text is missing")))?;
                    out.instructions.push(crate::program::PathInstruction {
                        at: usize::try_from(at)
                            .unwrap_or(usize::MAX)
                            .min(out.rows.len()),
                        text: text.to_owned(),
                    });
                }
                if let Some(tag) = path.get("process") {
                    let roles: Option<Vec<_>> = tag
                        .get("roles")
                        .and_then(Json::arr)
                        .unwrap_or(&[])
                        .iter()
                        .map(|r| r.str().and_then(crate::program::role_from_id))
                        .collect();
                    if let (Some(template), Some(roles)) =
                        (tag.get("template").and_then(Json::str), roles)
                    {
                        #[allow(
                            clippy::cast_possible_truncation,
                            clippy::cast_sign_loss,
                            reason = "checked positive and in range"
                        )]
                        let thickness_tenths = tag
                            .get("thickness_mm")
                            .and_then(Json::num)
                            .filter(|v| v.is_finite() && *v > 0.0 && *v < 1e8)
                            .map(|v| (v * 10.0).round() as u32);
                        out.process = Some(crate::program::ProcessTag {
                            template: template.to_owned(),
                            roles,
                            thickness_tenths,
                        });
                    }
                }
                state.program.paths.push(out);
            }
        } else if let Some(rows) = p.get("rows").and_then(Json::arr) {
            // Version 1: one row list run by `main`.
            let mut out = ProgramPath::new("Path_10");
            out.rows = read_rows(rows, "program.rows", &target_map)?;
            if !out.rows.is_empty() {
                state.program.paths.push(out);
            }
        }
        if let Some(Json::Obj(speeds)) = p.get("speeds") {
            for (name, v) in speeds {
                let mm_s = v
                    .num()
                    .filter(|x| x.is_finite() && *x > 0.0 && *x < 1e6)
                    .ok_or_else(|| {
                        schema(format!(
                            "program.speeds member {} is not a speed",
                            jsonio::shown(name)
                        ))
                    })?;
                #[allow(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "checked positive and below 1e6"
                )]
                let tenths = (mm_s * 10.0).round() as u32;
                state.program.speeds.insert(name.clone(), tenths.max(1));
            }
        }
        for (i, c) in p
            .get("confs")
            .and_then(Json::arr)
            .unwrap_or(&[])
            .iter()
            .enumerate()
        {
            let ctx = format!("program.confs[{i}]");
            let tid = read_u64(c.get("target"), &format!("{ctx}.target"))?;
            let target = *target_map.get(&tid).ok_or_else(|| {
                schema(format!("{ctx}.target references a missing target ({tid})"))
            })?;
            let v: Vec<i32> = c
                .get("conf")
                .and_then(Json::arr)
                .unwrap_or(&[])
                .iter()
                .filter_map(Json::num)
                .filter(|n| n.fract() == 0.0 && n.abs() < 1e6)
                .map(|n| n as i32)
                .collect();
            let [cf1, cf4, cf6, cfx] = v[..] else {
                return Err(schema(format!("{ctx}.conf needs four whole numbers")));
            };
            state
                .program
                .confs
                .insert(target, kine::ik::ConfData { cf1, cf4, cf6, cfx });
        }
        // Which text runs (version 7); absent: the paths, as always.
        if let Some(runs) = p.get("runs").filter(|r| !r.is_null()) {
            state.program.runs = runs
                .str()
                .and_then(crate::program::RunsFrom::from_word)
                .ok_or_else(|| {
                    schema(format!(
                        "program.runs is {}: it is \"code\" or \"paths\"",
                        match runs.str() {
                            Some(s) => format!("\"{}\"", jsonio::shown(s)),
                            None => "not a word".to_owned(),
                        }
                    ))
                })?;
        }
    }
    if let Some(rw) = doc.get("robotware").and_then(Json::str) {
        state.program.robotware = rw.to_owned();
    }
    state.station_name = doc.get("name").and_then(Json::str).map(str::to_owned);
    // Linked controller backup (optional): reopen it and re-apply saved edits
    // while keeping all 3D station objects; if the backup moved/disappeared,
    // keep the 3D station and record a note.
    if let Some(b) = doc.get("backup").filter(|b| !b.is_null())
        && let Some(origin) = b.get("origin").and_then(Json::str)
    {
        // Timed only here: a station without a linked backup has no cell
        // phase at all (zero).
        let cell_started = Instant::now();
        let opened = crate::imported::ImportedCell::open(Path::new(origin));
        let opened = opened.map(|mut cell| {
            let edits: Vec<(String, String)> = b
                .get("edits")
                .and_then(Json::arr)
                .unwrap_or(&[])
                .iter()
                .filter_map(|e| {
                    Some((
                        e.get("path")?.str()?.to_owned(),
                        e.get("text")?.str()?.to_owned(),
                    ))
                })
                .collect();
            if !edits.is_empty() {
                cell.restore_module_texts(&edits);
            }
            cell
        });
        timing.cell = cell_started.elapsed();
        match opened {
            Ok(cell) => {
                // The station keeps the robot it was saved with; the
                // backup's own runs use the backup's robot, as always.
                if let Some(robot) = state.robot.as_ref()
                    && (!cell.robot_modeled || robot.description.id != cell.robot_desc.id)
                {
                    state.load_notes.push(crate::paths::fill(
                        crate::i18n::tw(crate::i18n::WorkText::LinkedBackupOtherRobot),
                        &[
                            &crate::modeling::robot_name(robot.description),
                            &cell.robot_label(),
                        ],
                    ));
                }
                state.cell = Some(cell);
            }
            Err(e) => {
                state.load_notes.push(format!(
                    "Linked robot backup at '{origin}' could not be opened ({e}); \
                     the 3D station loaded without it."
                ));
            }
        }
    }
    // The work frame and kept measurements: names that no longer resolve
    // are noted and left out.
    if let Some(r) = doc.get("work_frame").and_then(Json::str) {
        match crate::measure::parse_frame(&state, r) {
            Ok(f) => state.work_frame = f,
            Err(e) => state.load_notes.push(e),
        }
    }
    for m in doc.get("measures").and_then(Json::arr).unwrap_or(&[]) {
        let Some(text) = m.str() else { continue };
        let made = crate::api::Call::parse(text)
            .map_err(|e| e.to_string())
            .and_then(|call| crate::measure::from_call(&state, &call));
        match made {
            Ok(m) => {
                state.measures.add(m);
            }
            Err(e) => state.load_notes.push(format!("{text}: {e}")),
        }
    }
    if let Some(r) = doc.get("measure_frame").and_then(Json::str) {
        match crate::measure::parse_frame(&state, r) {
            Ok(f) => state.measures.frame = Some(f),
            Err(e) => state.load_notes.push(e),
        }
    }
    // The collision settings (version 6); a pair naming an object the file
    // does not hold is dropped.
    state.collision = read_collision(doc, &object_map)?;
    // The simulated I/O, after the linked backup (its automatic answer is
    // the backup's).
    if let Some(io) = doc.get("io").filter(|v| !v.is_null()) {
        let linked = doc
            .get("backup")
            .filter(|b| !b.is_null())
            .and_then(|b| b.get("origin"))
            .and_then(Json::str)
            .is_some();
        crate::io::from_json(&mut state, io, linked).map_err(schema)?;
    }
    #[allow(clippy::cast_possible_truncation)]
    state.restore_counters(state.station.targets().len() as u32);
    Ok(state)
}

/// What [`export_package`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferPackage {
    /// The task its list loads the modules into.
    pub task: String,
    /// The modules its list names, in load order (paths inside the
    /// package).
    pub modules: Vec<String>,
    /// The files it holds besides its manifest and its label.
    pub files: usize,
}

/// The station inside a transfer package: a station backup
/// ([`crate::station_backup`]), so the package carries the whole station,
/// and with a backup open the controller backup too.
pub const PACKAGE_STATION: &str = "station.osbackup";

/// The modules a transfer package carries: the task they load into, the
/// name of the program file, and each module's file name with its bytes as
/// the controller's files hold them.
struct PackageModules {
    task: String,
    program: String,
    modules: Vec<(String, Vec<u8>)>,
}

/// The station's program: its synchronized RAPID code (what the code
/// export writes), or the code generated from the program when it was
/// never synchronized; it must build. A backup: every program module of
/// the motion task with its current text, in the backup's order; the task
/// must build. System modules stay out: they belong to the controller's
/// system and are already on the controller the backup came from.
fn package_modules(state: &AppState) -> Result<PackageModules, String> {
    use crate::workflow::{controller_module_bytes, ensure_builds, main_module};
    if let Some(cell) = state.cell.as_ref() {
        if let Some(d) = cell
            .build
            .diagnostics
            .iter()
            .find(|d| d.severity == rapid_core::diag::Severity::Error)
        {
            let first = format!("{}: {}", cell.describe_at(d.at), d.message);
            return Err(crate::i18n::fill(
                crate::i18n::tw(crate::i18n::WorkText::PackageBackupDoesNotBuild),
                &[&first],
            ));
        }
        let mut modules = Vec::new();
        for m in cell
            .modules
            .iter()
            .filter(|m| m.kind == backup::irc5::ModuleKind::Program)
        {
            let bytes =
                controller_module_bytes(&m.text).map_err(|e| format!("{}: {e}", m.file_name))?;
            modules.push((m.file_name.clone(), bytes));
        }
        let main = main_module(cell, &state.program.module_name)
            .and_then(|i| cell.modules.get(i))
            .map(|m| m.file_name.as_str())
            .or_else(|| modules.first().map(|(f, _)| f.as_str()))
            .unwrap_or("program");
        let program = main
            .rsplit_once('.')
            .map_or(main, |(stem, _)| stem)
            .to_owned();
        return Ok(PackageModules {
            task: cell.task_name.clone(),
            program,
            modules,
        });
    }
    let code = match state.rapid_for_export() {
        Ok(code) => code,
        Err(_) => {
            crate::program::generate_source(&state.station, state.robot.as_ref(), &state.program)
                .map_err(|e| e.to_string())?
        }
    };
    ensure_builds(&code, &state.program.robotware)?;
    let module = state.program.module_name.clone();
    Ok(PackageModules {
        // The station's program runs in the motion task T_ROB1, as the
        // program package's index says (the task name of the controller
        // interface's own module-load example).
        task: "T_ROB1".to_owned(),
        modules: vec![(format!("{module}.mod"), controller_module_bytes(&code)?)],
        program: module,
    })
}

/// The folder name File > Export transfer package suggests:
/// `<module>_package`, after the program's module (with a backup open, the
/// module that declares `main`).
#[must_use]
pub fn package_folder_name(state: &AppState) -> String {
    let module = state
        .cell
        .as_ref()
        .and_then(|cell| {
            crate::workflow::main_module(cell, &state.program.module_name)
                .and_then(|i| cell.modules.get(i))
        })
        .map(|m| {
            m.file_name
                .rsplit_once('.')
                .map_or(m.file_name.as_str(), |(stem, _)| stem)
                .to_owned()
        })
        .unwrap_or_else(|| state.program.module_name.clone());
    format!("{module}_package")
}

/// Export a controller transfer package into the folder `dest` (missing or
/// empty): the program's modules in the controller's folder layout
/// (`RAPID/TASK1/PROGMOD/<file>`, built clean first, CR LF line ends,
/// ISO 8859-1), a program file (`<Module>.pgf`) listing them, the transfer
/// list (`TRANSFER.txt`: the task, then each module in load order) and the
/// station backup `station.osbackup` ([`crate::station_backup`]: the
/// station, and with a backup open the controller backup, in one checked
/// file), under the `backup` crate's SHA-256 manifest
/// and label. The folder is written in one step: it appears complete or
/// not at all. With a backup open the modules are its motion task's
/// program modules ([`package_modules`]).
///
/// Honesty boundary (M7): this is an OpenStation package, **not** a
/// RobotWare `.backup`, and its label says so; that a controller loads it
/// is unverified.
///
/// # Errors
/// [`ArchiveError`] when the program does not build, holds a character
/// ISO 8859-1 cannot store, a module's file name is not one the controller
/// accepts, or `dest` exists with content or cannot be written.
pub fn export_package(state: &AppState, dest: &Path) -> Result<TransferPackage, ArchiveError> {
    use backup::package::{MODULE_FOLDER, TRANSFER};
    let PackageModules {
        task,
        program,
        modules,
    } = package_modules(state).map_err(schema)?;
    let rels: Vec<String> = modules
        .iter()
        .map(|(file, _)| format!("{MODULE_FOLDER}/{file}"))
        .collect();
    let list = backup::package::transfer_text(&task, &rels).map_err(|e| schema(e.to_string()))?;
    let names: Vec<String> = modules.iter().map(|(file, _)| file.clone()).collect();
    let pgf = crate::workflow::program_file(&names);
    let settings = crate::station_backup::SimulationSettings::of_state(state);
    let (station_backup, _) =
        crate::station_backup::build(state, &settings, true).map_err(schema)?;
    let mut files: Vec<(String, Vec<u8>)> = rels
        .iter()
        .cloned()
        .zip(modules.into_iter().map(|(_, b)| b))
        .collect();
    files.push((format!("{MODULE_FOLDER}/{program}.pgf"), pgf.into_bytes()));
    files.push((TRANSFER.to_owned(), list.into_bytes()));
    files.push((PACKAGE_STATION.to_owned(), station_backup));
    let label = format!(
        "OpenStation transfer package (format 3): RAPID modules for RobotWare {}, the \
         program file, TRANSFER.txt (the task and the modules to load, in order) and the \
         station backup station.osbackup (backup.verify checks it, backup.restore restores \
         it). This is NOT a RobotWare .backup; verify with the MANIFEST.sha256 file.",
        state
            .cell
            .as_ref()
            .and_then(|c| c.robotware.clone())
            .unwrap_or_else(|| state.program.robotware.clone())
    );
    backup::package::create(dest, &files, &label).map_err(|e| package_error(dest, e))?;
    Ok(TransferPackage {
        task,
        modules: rels,
        files: files.len(),
    })
}

/// A package error as an [`ArchiveError`]: a failed disk operation (the
/// package crate's I/O error, or the restore engine failing to write, read
/// back or move the folder) is [`ArchiveError::Io`] with the path involved;
/// a refusal (a destination with content, a name the controller cannot
/// take) is [`ArchiveError::Schema`] with the package crate's text.
fn package_error(dest: &Path, e: backup::package::PackageError) -> ArchiveError {
    use backup::package::PackageError;
    use backup::restore::RestoreError;
    match e {
        PackageError::Io { path, error } => ArchiveError::Io {
            path: path.display().to_string(),
            error,
        },
        PackageError::Restore(
            e @ (RestoreError::Io { .. }
            | RestoreError::InUse { .. }
            | RestoreError::Reread { .. }
            | RestoreError::RollbackFailed { .. }),
        ) => ArchiveError::Io {
            path: dest.display().to_string(),
            error: e.to_string(),
        },
        other => schema(other.to_string()),
    }
}

/// The largest station file [`load_file`] reads: 1 GiB, the cap the backup
/// crate puts on archives.
// ASSUMPTION: 1 GiB is an OpenStation choice (the same cap as controller
// backups), not a format rule; see docs/decisions.md, package M7-a1.
pub const MAX_LOAD_BYTES: u64 = 1 << 30;

/// Load from a file (at most [`MAX_LOAD_BYTES`]). The large meshes' edges
/// and pick trees start building at once on one background thread
/// ([`AppState::prewarm_all_in_background`]); the station is usable at
/// once, and a pick that comes before the build is done waits for the rest
/// of that mesh's build instead of starting its own.
///
/// # Errors
/// [`ArchiveError`] with the path on I/O failure or when the file is
/// larger than the cap.
pub fn load_file(path: &Path) -> Result<AppState, ArchiveError> {
    load_file_timed(path).0
}

/// [`load_file`], with how long its parts took (the background prewarm it
/// starts is not part of the load).
pub fn load_file_timed(path: &Path) -> (Result<AppState, ArchiveError>, LoadTiming) {
    let (state, timing) = load_file_capped(path, MAX_LOAD_BYTES);
    if let Ok(s) = &state {
        let _ = s.prewarm_all_in_background();
    }
    (state, timing)
}

/// [`load_file_timed`] with an explicit cap in bytes, and no prewarm.
fn load_file_capped(path: &Path, cap: u64) -> (Result<AppState, ArchiveError>, LoadTiming) {
    let started = Instant::now();
    let text = read_capped(path, cap);
    let read = started.elapsed();
    let (state, mut timing) = match text {
        Ok(text) => load_text_timed(&text),
        Err(e) => (Err(e), LoadTiming::default()),
    };
    timing.read = read;
    (state, timing)
}

/// The text of a station file of at most `cap` bytes. Counts what is
/// really read, so a file that grows while it is read cannot slip past the
/// cap.
fn read_capped(path: &Path, cap: u64) -> Result<String, ArchiveError> {
    use std::io::Read as _;
    let io = |error: String| ArchiveError::Io {
        path: path.display().to_string(),
        error,
    };
    let limit = if cap >= 1 << 30 && cap.is_multiple_of(1 << 30) {
        format!("{} GiB", cap >> 30)
    } else if cap >= 1 << 20 && cap.is_multiple_of(1 << 20) {
        format!("{} MiB", cap >> 20)
    } else {
        format!("{cap} bytes")
    };
    let too_large = || {
        io(format!(
            "the file is larger than {limit}, more than a station file may be; \
             it is not an OpenStation station, or it is damaged"
        ))
    };
    let file = std::fs::File::open(path).map_err(|e| io(e.to_string()))?;
    if file.metadata().is_ok_and(|m| m.len() > cap) {
        return Err(too_large());
    }
    let mut text = String::new();
    file.take(cap.saturating_add(1))
        .read_to_string(&mut text)
        .map_err(|e| io(e.to_string()))?;
    if u64::try_from(text.len()).unwrap_or(u64::MAX) > cap {
        return Err(too_large());
    }
    Ok(text)
}

// ---- Shared pieces ---------------------------------------------------------

fn pose_json(p: Pose) -> Json {
    Json::Obj(vec![
        (
            "t".to_owned(),
            Json::Arr(vec![
                Json::Num(p.translation.x),
                Json::Num(p.translation.y),
                Json::Num(p.translation.z),
            ]),
        ),
        (
            "q".to_owned(),
            Json::Arr(vec![
                Json::Num(p.rotation.w),
                Json::Num(p.rotation.x),
                Json::Num(p.rotation.y),
                Json::Num(p.rotation.z),
            ]),
        ),
    ])
}

fn rgba_json(c: Rgba) -> Json {
    Json::Arr(c.0.iter().map(|v| Json::Num(f64::from(*v))).collect())
}

fn read_pose(v: Option<&Json>, ctx: &str) -> Result<Pose, ArchiveError> {
    let v = v.ok_or_else(|| schema(format!("{ctx} is missing")))?;
    let t = v
        .get("t")
        .and_then(Json::arr)
        .ok_or_else(|| schema(format!("{ctx}.t is missing")))?;
    let q = v
        .get("q")
        .and_then(Json::arr)
        .ok_or_else(|| schema(format!("{ctx}.q is missing")))?;
    if t.len() != 3 || q.len() != 4 {
        return Err(schema(format!("{ctx} has wrong arity")));
    }
    let num = |j: &Json, what: &str| {
        j.num()
            .ok_or_else(|| schema(format!("{ctx}.{what} is not a number")))
    };
    let rotation = DQuat::from_xyzw(
        num(&q[1], "q")?,
        num(&q[2], "q")?,
        num(&q[3], "q")?,
        num(&q[0], "q")?,
    );
    if !rotation.is_finite() || rotation.length_squared() < 1e-12 {
        return Err(schema(format!("{ctx}.q is not a usable quaternion")));
    }
    Ok(Pose {
        translation: DVec3::new(num(&t[0], "t")?, num(&t[1], "t")?, num(&t[2], "t")?),
        rotation,
    })
}

fn read_rgba(v: Option<&Json>, ctx: &str) -> Result<Rgba, ArchiveError> {
    let arr = v
        .and_then(Json::arr)
        .ok_or_else(|| schema(format!("{ctx} is missing")))?;
    if arr.len() != 4 {
        return Err(schema(format!("{ctx} needs 4 channels")));
    }
    let mut out = [0.0_f32; 4];
    for (i, c) in arr.iter().enumerate() {
        #[allow(clippy::cast_possible_truncation)]
        {
            out[i] = c
                .num()
                .ok_or_else(|| schema(format!("{ctx}[{i}] is not a number")))?
                as f32;
        }
    }
    Ok(Rgba(out))
}

/// Read one list of program rows, remapping target ids.
fn read_rows(
    list: &[Json],
    ctx: &str,
    target_map: &HashMap<u64, TargetId>,
) -> Result<Vec<ProgramRow>, ArchiveError> {
    let mut rows = Vec::with_capacity(list.len());
    for (i, row) in list.iter().enumerate() {
        let ctx = format!("{ctx}[{i}]");
        let tid = read_u64(row.get("target"), &format!("{ctx}.target"))?;
        let target = *target_map
            .get(&tid)
            .ok_or_else(|| schema(format!("{ctx}.target references a missing target ({tid})")))?;
        let kind = match row.get("kind").and_then(Json::str) {
            Some("movej") => MoveKind::Joint,
            Some("movel") => MoveKind::Linear,
            Some("movec") => {
                let vid = read_u64(row.get("via"), &format!("{ctx}.via"))?;
                let via = *target_map.get(&vid).ok_or_else(|| {
                    schema(format!("{ctx}.via references a missing target ({vid})"))
                })?;
                MoveKind::Circular { via }
            }
            Some(other) => {
                return Err(schema(format!(
                    "{ctx}.kind is unknown ({})",
                    jsonio::shown(other)
                )));
            }
            // Files written before MoveC support carry a `linear` bool.
            None => match row.get("linear").and_then(Json::boolean) {
                Some(true) => MoveKind::Linear,
                Some(false) => MoveKind::Joint,
                None => return Err(schema(format!("{ctx}.kind is missing"))),
            },
        };
        rows.push(ProgramRow {
            target,
            kind,
            speed: row
                .get("speed")
                .and_then(Json::str)
                .ok_or_else(|| schema(format!("{ctx}.speed is missing")))?
                .to_owned(),
            zone: row
                .get("zone")
                .and_then(Json::str)
                .ok_or_else(|| schema(format!("{ctx}.zone is missing")))?
                .to_owned(),
        });
    }
    Ok(rows)
}

fn read_u64(v: Option<&Json>, ctx: &str) -> Result<u64, ArchiveError> {
    let n = v
        .and_then(Json::num)
        .ok_or_else(|| schema(format!("{ctx} is not a number")))?;
    if n.fract() != 0.0 || n < 0.0 || n > 9e15 {
        return Err(schema(format!(
            "{ctx} is not a valid id ({})",
            shown_number(n)
        )));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(n as u64)
}

/// A number from the file as an error shows it: as written when it is
/// short, in exponent form when it is huge or tiny (Rust writes `1e308` out
/// as 309 digits).
fn shown_number(n: f64) -> String {
    if n == 0.0 || (1e-6..1e15).contains(&n.abs()) {
        format!("{n}")
    } else {
        format!("{n:e}")
    }
}

fn read_vec3s(v: Option<&Json>, ctx: &str) -> Result<Vec<Vec3>, ArchiveError> {
    let arr = v
        .and_then(Json::arr)
        .ok_or_else(|| schema(format!("{ctx} is missing")))?;
    if arr.len() % 3 != 0 {
        return Err(schema(format!("{ctx} length is not a multiple of 3")));
    }
    let mut out = Vec::with_capacity(arr.len() / 3);
    for chunk in arr.as_chunks::<3>().0 {
        let mut c = [0.0_f32; 3];
        for (i, j) in chunk.iter().enumerate() {
            #[allow(clippy::cast_possible_truncation)]
            {
                c[i] = j
                    .num()
                    .ok_or_else(|| schema(format!("{ctx} holds a non-number")))?
                    as f32;
            }
        }
        out.push(Vec3::from_array(c));
    }
    Ok(out)
}

fn read_u32_tuples<const N: usize>(
    v: Option<&Json>,
    ctx: &str,
) -> Result<Vec<[u32; N]>, ArchiveError> {
    let arr = v
        .and_then(Json::arr)
        .ok_or_else(|| schema(format!("{ctx} is missing")))?;
    if arr.len() % N != 0 {
        return Err(schema(format!("{ctx} length is not a multiple of {N}")));
    }
    let mut out = Vec::with_capacity(arr.len() / N);
    for chunk in arr.as_chunks::<N>().0 {
        let mut tuple = [0_u32; N];
        for (i, j) in chunk.iter().enumerate() {
            let n = j
                .num()
                .ok_or_else(|| schema(format!("{ctx} holds a non-number")))?;
            if n.fract() != 0.0 || n < 0.0 || n > f64::from(u32::MAX) {
                return Err(schema(format!(
                    "{ctx} holds an invalid index ({})",
                    shown_number(n)
                )));
            }
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            {
                tuple[i] = n as u32;
            }
        }
        out.push(tuple);
    }
    Ok(out)
}

fn dvec3_json(v: DVec3) -> Json {
    Json::Arr(vec![Json::Num(v.x), Json::Num(v.y), Json::Num(v.z)])
}

fn read_dvec3(v: Option<&Json>, ctx: &str) -> Result<DVec3, ArchiveError> {
    let arr = v
        .and_then(Json::arr)
        .ok_or_else(|| schema(format!("{ctx} is missing")))?;
    let n: Vec<f64> = arr.iter().filter_map(Json::num).collect();
    match n.as_slice() {
        [x, y, z] if n.iter().all(|c| c.is_finite()) => Ok(DVec3::new(*x, *y, *z)),
        _ => Err(schema(format!("{ctx} is not three numbers"))),
    }
}

/// A mesh's exact CAD circles (centre, axis, radius, covered angle).
fn circles_json(circles: &[CircleFeature]) -> Json {
    Json::Arr(
        circles
            .iter()
            .map(|c| {
                Json::Obj(vec![
                    ("c".to_owned(), dvec3_json(c.centre)),
                    ("a".to_owned(), dvec3_json(c.axis)),
                    ("r".to_owned(), Json::Num(c.radius)),
                    ("sweep".to_owned(), Json::Num(c.sweep)),
                ])
            })
            .collect(),
    )
}

fn read_circles(v: Option<&Json>, ctx: &str) -> Result<Vec<CircleFeature>, ArchiveError> {
    let Some(v) = v else {
        return Ok(Vec::new());
    };
    let arr = v
        .arr()
        .ok_or_else(|| schema(format!("{ctx} is not a list")))?;
    arr.iter()
        .enumerate()
        .map(|(i, c)| {
            let ctx = format!("{ctx}[{i}]");
            let num = |k: &str| {
                c.get(k)
                    .and_then(Json::num)
                    .filter(|x| x.is_finite() && *x > 0.0)
                    .ok_or_else(|| schema(format!("{ctx}.{k} is not a positive number")))
            };
            let axis = read_dvec3(c.get("a"), &format!("{ctx}.a"))?;
            if (axis.length() - 1.0).abs() > 1e-9 {
                return Err(schema(format!("{ctx}.a is not a unit vector")));
            }
            Ok(CircleFeature {
                centre: read_dvec3(c.get("c"), &format!("{ctx}.c"))?,
                axis,
                radius: num("r")?,
                sweep: num("sweep")?,
            })
        })
        .collect()
}

/// A collision body as the station file writes it: `"base"`, `"link1"` …
/// `"link6"`, `"tool"`, or `{"object": id}` with the id the file's object
/// list gives it.
fn body_json(key: BodyKey) -> Json {
    match key {
        BodyKey::Link(0) => Json::Str("base".to_owned()),
        BodyKey::Link(k) => Json::Str(format!("link{k}")),
        BodyKey::Tool => Json::Str("tool".to_owned()),
        #[allow(clippy::cast_precision_loss)]
        BodyKey::Object(id) => Json::Obj(vec![("object".to_owned(), Json::Num(id as f64))]),
    }
}

/// The `collision` section, when the station's collision settings differ
/// from the defaults. A pair naming an object the file does not hold (it
/// was deleted) is left out.
fn collision_json(state: &AppState) -> Option<Json> {
    let settings = &state.collision;
    let saved_object = |id: u64| {
        state.station.object(ObjectId(id)).is_some()
            && state.robot.as_ref().is_none_or(|r| {
                r.base.0 != id
                    && !r.links.iter().any(|l| l.0 == id)
                    && r.tool_object.map(|t| t.0) != Some(id)
            })
    };
    let keep = |k: BodyKey| match k {
        BodyKey::Object(id) => saved_object(id),
        _ => true,
    };
    let pairs: Vec<Json> = settings
        .overrides
        .iter()
        .filter(|(a, b, _)| keep(*a) && keep(*b))
        .map(|&(a, b, on)| {
            Json::Obj(vec![
                ("a".to_owned(), body_json(a)),
                ("b".to_owned(), body_json(b)),
                ("on".to_owned(), Json::Bool(on)),
            ])
        })
        .collect();
    if pairs.is_empty() && settings.clearance_mm == 0.0 {
        return None;
    }
    Some(Json::Obj(vec![
        ("clearance".to_owned(), Json::Num(settings.clearance_mm)),
        ("pairs".to_owned(), Json::Arr(pairs)),
    ]))
}

/// A collision body of the station file; `Ok(None)` for an object the
/// file does not hold (the pair is dropped: what it named is gone).
fn read_body(
    v: Option<&Json>,
    ctx: &str,
    object_map: &HashMap<u64, ObjectId>,
) -> Result<Option<BodyKey>, ArchiveError> {
    let bad = || {
        schema(format!(
            "{ctx} is not a collision body (\"base\", \"link1\" to \"link6\", \"tool\" or \
             {{\"object\": id}})"
        ))
    };
    match v {
        Some(Json::Str(s)) => match s.as_str() {
            "base" => Ok(Some(BodyKey::Link(0))),
            "tool" => Ok(Some(BodyKey::Tool)),
            other => other
                .strip_prefix("link")
                .and_then(|k| k.parse::<u8>().ok())
                .filter(|k| (1..=6).contains(k))
                .map(|k| Some(BodyKey::Link(k)))
                .ok_or_else(bad),
        },
        Some(o @ Json::Obj(_)) => {
            let old = read_u64(o.get("object"), &format!("{ctx}.object"))?;
            Ok(object_map.get(&old).map(|id| BodyKey::Object(id.0)))
        }
        _ => Err(bad()),
    }
}

/// The station's collision settings from the file's `collision` section
/// (none: the defaults).
fn read_collision(
    doc: &Json,
    object_map: &HashMap<u64, ObjectId>,
) -> Result<crate::collision::CollisionSettings, ArchiveError> {
    let mut out = crate::collision::CollisionSettings::default();
    let Some(c) = doc.get("collision").filter(|c| !c.is_null()) else {
        return Ok(out);
    };
    if let Some(v) = c.get("clearance") {
        out.clearance_mm = v
            .num()
            .filter(|x| x.is_finite() && *x >= 0.0)
            .ok_or_else(|| schema("collision.clearance is not a distance of 0 mm or more"))?;
    }
    for (i, p) in c
        .get("pairs")
        .and_then(Json::arr)
        .unwrap_or(&[])
        .iter()
        .enumerate()
    {
        let ctx = format!("collision.pairs[{i}]");
        let a = read_body(p.get("a"), &format!("{ctx}.a"), object_map)?;
        let b = read_body(p.get("b"), &format!("{ctx}.b"), object_map)?;
        let on = p
            .get("on")
            .and_then(Json::boolean)
            .ok_or_else(|| schema(format!("{ctx}.on is not true or false")))?;
        if let (Some(a), Some(b)) = (a, b) {
            out.overrides.push((a, b, on));
        }
    }
    Ok(out)
}

fn kind_name(kind: ObjectKind) -> Result<&'static str, ArchiveError> {
    Ok(match kind {
        ObjectKind::Tool => "tool",
        ObjectKind::WorkObject => "work_object",
        ObjectKind::Fixture => "fixture",
        ObjectKind::Obstacle => "obstacle",
        ObjectKind::Part => "part",
        ObjectKind::Robot | ObjectKind::RobotLink => {
            return Err(schema(
                "internal: robot objects are stored as the robot entry, not as objects",
            ));
        }
    })
}

fn kind_from_name(name: &str) -> Option<ObjectKind> {
    Some(match name {
        "tool" => ObjectKind::Tool,
        "work_object" => ObjectKind::WorkObject,
        "fixture" => ObjectKind::Fixture,
        "obstacle" => ObjectKind::Obstacle,
        "part" => ObjectKind::Part,
        _ => return None,
    })
}

/// A display mode's word in the station file. The engine's `display.*`
/// commands use the same words, so the file and the commands speak one
/// vocabulary.
pub(crate) fn mode_name(mode: DisplayMode) -> &'static str {
    match mode {
        DisplayMode::Shaded => "shaded",
        DisplayMode::ShadedEdges => "shaded_edges",
        DisplayMode::Wireframe => "wireframe",
        DisplayMode::Points => "points",
        DisplayMode::BoundingBox => "bounding_box",
    }
}

/// The display mode a word of the station file names ([`mode_name`]).
pub(crate) fn mode_from_name(name: &str) -> Option<DisplayMode> {
    Some(match name {
        "shaded" => DisplayMode::Shaded,
        "shaded_edges" => DisplayMode::ShadedEdges,
        "wireframe" => DisplayMode::Wireframe,
        "points" => DisplayMode::Points,
        "bounding_box" => DisplayMode::BoundingBox,
        _ => return None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::program;
    use glam::DVec3;

    #[test]
    fn oversize_file_refused() {
        let dir = std::env::temp_dir().join(format!(
            "openstation-archive-oversize-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 2 KiB of JSON whitespace around an empty object: refused by size
        // before it is parsed.
        let big = dir.join("big.ostation");
        let mut text = " ".repeat(2048 - 2);
        text.push_str("{}");
        std::fs::write(&big, &text).unwrap();
        let err = load_file_capped(&big, 1024).0.err().unwrap();
        let msg = err.to_string();
        assert!(msg.contains("big.ostation"), "{msg}");
        assert!(msg.contains("larger than 1024 bytes"), "{msg}");
        // The same file under a cap it fits is read and parsed (and then
        // refused for what it says, not for its size).
        let err = load_file_capped(&big, 2048).0.err().unwrap();
        assert!(!err.to_string().contains("larger than"), "{err}");
        // A real station under the cap loads.
        let small = dir.join("small.ostation");
        let saved = save_text(&AppState::demo()).unwrap();
        std::fs::write(&small, &saved).unwrap();
        let cap = saved.len() as u64;
        assert!(load_file_capped(&small, cap).0.is_ok());
        assert!(load_file_capped(&small, cap - 1).0.is_err());
        assert_eq!(MAX_LOAD_BYTES, 1 << 30);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A fresh scratch folder for one test.
    fn package_scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-archive-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Text as ISO 8859-1 bytes: every character below U+0100 is one byte.
    fn latin1(text: &str) -> Vec<u8> {
        text.chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap())
            .collect()
    }

    #[test]
    fn package_module_is_crlf_latin1() {
        let dir = package_scratch("pkg-latin1");
        // Never synchronized: the generated code, with the controller's
        // line ends.
        let state = AppState::demo();
        let generated =
            program::generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap();
        assert!(!generated.contains('\r'));
        let fresh = dir.join("fresh");
        export_package(&state, &fresh).unwrap();
        let bytes = std::fs::read(fresh.join("RAPID/TASK1/PROGMOD/MainModule.mod")).unwrap();
        assert_eq!(bytes, latin1(&generated.replace('\n', "\r\n")));
        // Synchronized and edited: the code as edited, with a comment that
        // holds characters outside ASCII, stored one byte each.
        let mut state = AppState::demo();
        state.sync_to_rapid().unwrap();
        let code = state.rapid.as_ref().unwrap().text.clone();
        let edited = code.replacen('\n', "\n    ! D\u{fc}se 30\u{b0}, \u{c5}\n", 1);
        state.rapid.as_mut().unwrap().text = edited.clone();
        let pkg = dir.join("pkg");
        export_package(&state, &pkg).unwrap();
        let bytes = std::fs::read(pkg.join("RAPID/TASK1/PROGMOD/MainModule.mod")).unwrap();
        assert_eq!(bytes, latin1(&edited.replace('\n', "\r\n")));
        // Every line ends in CR LF, and the three characters are the bytes
        // FC, B0 and C5 (not their UTF-8 forms).
        assert!(
            bytes
                .windows(2)
                .filter(|w| w[1] == b'\n')
                .all(|w| w[0] == b'\r')
        );
        assert!(bytes.ends_with(b"\r\n"));
        let comment = b"! D\xfcse 30\xb0, \xc5\r\n";
        assert!(bytes.windows(comment.len()).any(|w| w == comment));
        assert!(!bytes.windows(2).any(|w| w == [0xC3, 0xBC]));
        // A character ISO 8859-1 cannot store, or code that does not build,
        // is refused and nothing is written.
        state.rapid.as_mut().unwrap().text = code.replacen('\n', "\n    ! 5 \u{20ac}\n", 1);
        let refused = dir.join("refused");
        let err = export_package(&state, &refused).unwrap_err().to_string();
        assert!(err.contains("ISO 8859-1"), "{err}");
        assert!(!refused.exists());
        state.rapid.as_mut().unwrap().text = code.replacen("ENDPROC", "ENDPROCX", 1);
        let err = export_package(&state, &refused).unwrap_err().to_string();
        assert!(err.starts_with("The RAPID code does not build"), "{err}");
        assert!(!refused.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn package_has_pgf_not_listed_in_transfer() {
        let dir = package_scratch("pkg-pgf");
        let state = AppState::demo();
        let pkg = dir.join(package_folder_name(&state));
        assert!(pkg.ends_with("MainModule_package"));
        let out = export_package(&state, &pkg).unwrap();
        assert_eq!(out.task, "T_ROB1");
        assert_eq!(out.modules, ["RAPID/TASK1/PROGMOD/MainModule.mod"]);
        assert_eq!(out.files, 4);
        // Exactly these files.
        let mut names = Vec::new();
        let mut stack = vec![pkg.clone()];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    let rel = p.strip_prefix(&pkg).unwrap().to_string_lossy();
                    names.push(rel.replace('\\', "/"));
                }
            }
        }
        names.sort();
        assert_eq!(
            names,
            [
                "MANIFEST.sha256",
                "PACKAGE.txt",
                "RAPID/TASK1/PROGMOD/MainModule.mod",
                "RAPID/TASK1/PROGMOD/MainModule.pgf",
                "TRANSFER.txt",
                "station.osbackup",
            ]
        );
        // The station in it is a sound station backup.
        let checked = crate::station_backup::verify(&pkg.join(PACKAGE_STATION)).unwrap();
        assert!(!checked.has_controller);
        // The list names the module only; the program file lists it too.
        assert_eq!(
            std::fs::read_to_string(pkg.join("TRANSFER.txt")).unwrap(),
            "task: T_ROB1\nmodule: RAPID/TASK1/PROGMOD/MainModule.mod\n"
        );
        let list = backup::package::transfer_list(&pkg).unwrap();
        assert_eq!(
            list,
            [(
                "T_ROB1".to_owned(),
                "RAPID/TASK1/PROGMOD/MainModule.mod".to_owned()
            )]
        );
        assert!(!list.iter().any(|(_, rel)| rel.ends_with(".pgf")));
        assert_eq!(
            std::fs::read(pkg.join("RAPID/TASK1/PROGMOD/MainModule.pgf")).unwrap(),
            b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\" ?>\r\n<Program>\r\n\t<Module>MainModule.mod</Module>\r\n</Program>\r\n"
        );
        // Every file but the label is under the manifest.
        assert_eq!(backup::package::verify(&pkg).unwrap(), 4);
        // The folder is never written over; an empty one is used.
        // A refusal, not a disk failure; the words say a new or empty
        // folder will do.
        let err = export_package(&state, &pkg).unwrap_err();
        assert!(matches!(err, ArchiveError::Schema(_)), "{err:?}");
        let err = err.to_string();
        assert!(
            err.ends_with(
                "is a file, or a folder that is not empty — give a new or empty folder \
                 (nothing was touched)"
            ),
            "{err}"
        );
        let empty = dir.join("empty");
        std::fs::create_dir(&empty).unwrap();
        export_package(&state, &empty).unwrap();
        assert_eq!(backup::package::verify(&empty).unwrap(), 4);
        // A folder that cannot be made (its parent is a file) is a disk
        // failure: ArchiveError::Io, naming the folder.
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        let under = blocker.join("pkg");
        let err = export_package(&state, &under).unwrap_err();
        match &err {
            ArchiveError::Io { path, .. } => assert_eq!(*path, under.display().to_string()),
            other => panic!("not an Io error: {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_load_save_is_byte_identical() {
        let state = AppState::demo();
        let first = save_text(&state).unwrap();
        let loaded = load_text(&first).unwrap();
        let second = save_text(&loaded).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn a_step_part_keeps_its_edges_and_exact_circles() {
        let mut state = AppState::demo();
        let part = state.add_demo_step_plate().unwrap();
        let first = save_text(&state).unwrap();
        let loaded = load_text(&first).unwrap();
        // Loading renumbers object ids densely (the plate was added after the
        // robot's links, which are not saved), so the bytes are a fixed point
        // from the first reload on; the part's data is compared below.
        let second = save_text(&loaded).unwrap();
        assert_eq!(save_text(&load_text(&second).unwrap()).unwrap(), second);
        let mesh_of = |s: &AppState| {
            let id = s.object_by_name("PlasmaPlate").unwrap();
            s.station.object(id).unwrap().mesh.unwrap()
        };
        let (a, b) = (mesh_of(&state), mesh_of(&loaded));
        // Circles round-trip bit-exactly (f64 through the JSON writer).
        assert_eq!(state.station.circles(a), loaded.station.circles(b));
        assert_eq!(loaded.station.circles(b).len(), part.circles);
        assert_eq!(
            state.station.mesh(a).unwrap().outline(),
            loaded.station.mesh(b).unwrap().outline()
        );
        // A broken circle is refused with its place named.
        let bad = first.replacen("\"r\":15", "\"r\":-15", 1);
        assert_ne!(bad, first, "the fixture must contain a radius to corrupt");
        let Err(err) = load_text(&bad) else {
            panic!("a negative radius must be refused");
        };
        let err = err.to_string();
        assert!(err.contains("circles[0].r"), "{err}");
    }

    #[test]
    fn loaded_station_matches_the_original() {
        let state = AppState::demo();
        let loaded = load_text(&save_text(&state).unwrap()).unwrap();
        // Non-robot objects and all targets carry over by name and pose.
        let names = |s: &AppState| -> Vec<String> {
            s.station.objects().iter().map(|o| o.name.clone()).collect()
        };
        assert_eq!(names(&state), names(&loaded));
        for t in state.station.targets() {
            let got = loaded.target_by_name(&t.name).unwrap();
            let a = state.station.target_world_pose(t.id).unwrap();
            let b = loaded.station.target_world_pose(got).unwrap();
            assert_eq!(a.translation, b.translation, "{}", t.name);
        }
        // Program rows point at the right targets after id remapping — the
        // MoveC circle point included.
        let rows = &loaded.program.paths[0].rows;
        assert_eq!(rows.len(), 3);
        let t10 = loaded.target_by_name("Target_10").unwrap();
        assert_eq!(rows[0].target, t10);
        let t30 = loaded.target_by_name("Target_30").unwrap();
        let t40 = loaded.target_by_name("Target_40").unwrap();
        assert_eq!(rows[2].target, t40);
        assert_eq!(rows[2].kind, MoveKind::Circular { via: t30 });
        assert_eq!(loaded.program.robotware, "6.10.01");
        assert!(loaded.robot.is_some());
    }

    #[test]
    fn several_paths_keep_their_order_names_and_main_flag() {
        let mut state = AppState::demo();
        let mut second = state.program.paths[0].clone();
        second.name = "Path_20".to_owned();
        second.in_main = false;
        second.reverse();
        state.program.paths.push(second.clone());
        let loaded = load_text(&save_text(&state).unwrap()).unwrap();
        assert_eq!(loaded.program.paths.len(), 2);
        assert_eq!(loaded.program.paths[0].name, "Path_10");
        assert!(loaded.program.paths[0].in_main);
        let got = &loaded.program.paths[1];
        assert_eq!(got.name, "Path_20");
        assert!(!got.in_main);
        assert_eq!(got.rows.len(), second.rows.len());
        // Same generated RAPID (targets are remapped by name).
        let a = program::generate_source(&state.station, state.robot.as_ref(), &state.program);
        let b = program::generate_source(&loaded.station, loaded.robot.as_ref(), &loaded.program);
        assert_eq!(a.unwrap(), b.unwrap());
    }

    #[test]
    fn targets_of_older_files_are_turned_into_tool_frames() {
        // Versions 1 and 2 kept a target's Z out of the surface; the tool
        // frame was target ∘ Rx(π). Loaded now, the target is that tool
        // frame, so the robot and the RAPID see the same pose as before.
        for version in [1, 2] {
            let text = format!(
                "{{\"format\":\"ostation\",\"version\":{version},\
                 \"targets\":[{{\"id\":7,\"name\":\"T\",\"pose\":{{\"t\":[1,2,3],\
                 \"q\":[1,0,0,0]}},\"frame\":null}}]}}"
            );
            let loaded = load_text(&text).unwrap();
            let t = loaded.station.targets()[0].pose;
            assert_eq!(t.translation, glam::DVec3::new(1.0, 2.0, 3.0));
            let z = t.rotation * glam::DVec3::Z;
            assert!(
                (z - glam::DVec3::NEG_Z).length() < 1e-12,
                "v{version}: {z:?}"
            );
        }
        // A file written now keeps its targets as they are.
        let state = AppState::demo();
        let again = load_text(&save_text(&state).unwrap()).unwrap();
        for (a, b) in state.station.targets().iter().zip(again.station.targets()) {
            assert!(a.pose.rotation.angle_between(b.pose.rotation) < 1e-6);
        }
    }

    #[test]
    fn calls_between_paths_round_trip_as_version_4() {
        let mut state = AppState::demo();
        // Without calls the file stays version 3, as before.
        assert!(save_text(&state).unwrap().contains("\"version\":3"));
        let i = state.add_path();
        state.add_call(i, 0, None).unwrap();
        let text = save_text(&state).unwrap();
        assert!(text.contains("\"version\":4"), "{text}");
        assert!(
            text.contains("\"calls\":[{\"at\":0,\"path\":\"Path_10\"}]"),
            "{text}"
        );
        let loaded = load_text(&text).unwrap();
        assert_eq!(loaded.program, state.program);
        // Byte-identical when saved again.
        assert_eq!(save_text(&loaded).unwrap(), text);
        // The RAPID is the same: the new path calls Path_10.
        let a = program::generate_source(&state.station, state.robot.as_ref(), &state.program);
        let b = program::generate_source(&loaded.station, loaded.robot.as_ref(), &loaded.program);
        let a = a.unwrap();
        assert!(
            a.contains("PROC Path_20()\n        Path_10;\n    ENDPROC"),
            "{a}"
        );
        assert_eq!(a, b.unwrap());
    }

    fn station_with(robot: &'static RobotDescription) -> AppState {
        AppState::new_station(&crate::modeling::NewStation {
            robot,
            ..crate::modeling::NewStation::default()
        })
        .unwrap()
    }

    fn version_of(text: &str) -> f64 {
        jsonio::parse(text)
            .unwrap()
            .get("version")
            .and_then(Json::num)
            .unwrap()
    }

    fn model_of(text: &str) -> Option<String> {
        jsonio::parse(text)
            .unwrap()
            .get("robot")
            .and_then(|r| r.get("model"))
            .and_then(Json::str)
            .map(str::to_owned)
    }

    #[test]
    fn irb1200_station_round_trips_at_the_robot_model_version() {
        let mut state = station_with(&robots::IRB1200_7_07);
        state.set_robot_joint(1, 0.5);
        state.set_robot_joint(2, -3.2);
        let text = save_text(&state).unwrap();
        assert_eq!(version_of(&text), V_ROBOT_MODEL);
        assert_eq!(model_of(&text).as_deref(), Some("irb1200-7-0.7"));
        let loaded = load_text(&text).unwrap();
        let (a, b) = (
            state.robot.as_ref().unwrap(),
            loaded.robot.as_ref().unwrap(),
        );
        assert_eq!(b.description.id, "irb1200-7-0.7");
        assert_eq!(b.model, a.model);
        // Axis 3 below -180 degrees (the IRB 1200 goes to -200) survives.
        assert_eq!(b.joints, a.joints);
        assert!(b.joints[2] < -std::f64::consts::PI);
        assert!(loaded.object_by_name("IRB1200_link6").is_ok());
        assert_eq!(save_text(&loaded).unwrap(), text);
    }

    #[test]
    fn irb4600_40_255_station_still_writes_old_model_string() {
        // No calls: version 3, as before the catalog.
        let mut state = AppState::demo();
        let text = save_text(&state).unwrap();
        assert_eq!(version_of(&text), 3.0);
        assert!(text.contains("\"model\":\"IRB4600-40/2.55\""), "{text}");
        // A path call: version 4 (V4), not the newest version.
        let i = state.add_path();
        state.add_call(i, 0, None).unwrap();
        let text = save_text(&state).unwrap();
        assert_eq!(version_of(&text), V4);
        assert_ne!(V4, VERSION);
        assert_eq!(model_of(&text).as_deref(), Some(LEGACY_MODEL));
        let loaded = load_text(&text).unwrap();
        assert_eq!(
            loaded.robot.as_ref().unwrap().description.id,
            robots::DEFAULT_ID
        );
        // The legacy string is the catalog's alias for this robot.
        assert_eq!(
            robots::find(LEGACY_MODEL).map(|d| d.id),
            Some(robots::DEFAULT_ID)
        );
    }

    #[test]
    fn irb4600_variant_station_uses_the_robot_model_version() {
        let state = station_with(&robots::IRB4600_20_250);
        let text = save_text(&state).unwrap();
        assert_eq!(version_of(&text), V_ROBOT_MODEL);
        assert_eq!(model_of(&text).as_deref(), Some("irb4600-20-2.50"));
        let loaded = load_text(&text).unwrap();
        let robot = loaded.robot.as_ref().unwrap();
        assert_eq!(robot.description.id, "irb4600-20-2.50");
        // Same object names as every IRB 4600.
        assert!(loaded.object_by_name("IRB4600").is_ok());
        // A robot other than the default wins over version-4 content.
        let mut state = station_with(&robots::IRB1200_5_09);
        let i = state.add_path();
        state.add_call(i, 0, None).unwrap();
        assert_eq!(version_of(&save_text(&state).unwrap()), V_ROBOT_MODEL);
    }

    #[test]
    fn loader_accepts_every_listed_version() {
        // A literal list, not READABLE_VERSIONS: dropping an old version
        // from the constant must fail here.
        for version in [1.0, 2.0, 3.0, V4, V_ROBOT_MODEL, V_COLLISION, 7.0] {
            let text = format!("{{\"format\":\"ostation\",\"version\":{version}}}");
            assert!(load_text(&text).is_ok(), "version {version}");
        }
        assert_eq!(
            READABLE_VERSIONS,
            [1.0, 2.0, 3.0, V4, V_ROBOT_MODEL, V_COLLISION, 7.0]
        );
        assert_eq!(V_RUNS_FROM_CODE, 7.0);
        assert_eq!(VERSION, V_RUNS_FROM_CODE);
        let newer = V_RUNS_FROM_CODE + 1.0;
        let text = format!("{{\"format\":\"ostation\",\"version\":{newer}}}");
        let Err(err) = load_text(&text) else {
            panic!("a newer version must be refused");
        };
        let err = err.to_string();
        assert!(err.contains(&format!("version {newer}")), "{err}");
        assert!(err.contains("not supported by this build"), "{err}");
    }

    /// A demo station whose code is written (Synchronize to RAPID) and then
    /// edited by hand, set to run that code.
    fn code_station() -> AppState {
        let mut state = AppState::demo();
        state.sync_to_rapid().unwrap();
        if let Some(code) = state.rapid.as_mut() {
            code.text = code
                .text
                .replace("PROC main()", "PROC main()\n    Set doCode;");
        }
        state.program.runs = crate::program::RunsFrom::Code;
        state
    }

    #[test]
    fn runs_from_code_round_trips_and_bumps_the_version() {
        let state = code_station();
        let text = save_text(&state).unwrap();
        // The version allocated for it, the highest this build writes.
        assert_eq!(version_of(&text), V_RUNS_FROM_CODE);
        let doc = jsonio::parse(&text).unwrap();
        let program = doc.get("program").unwrap();
        assert_eq!(program.get("runs").and_then(Json::str), Some("code"));
        // Loaded: it runs its code, and the code is the edited text.
        let loaded = load_text(&text).unwrap();
        assert_eq!(loaded.program.runs, crate::program::RunsFrom::Code);
        assert_eq!(
            loaded.rapid.as_ref().map(|c| c.text.as_str()),
            state.rapid.as_ref().map(|c| c.text.as_str())
        );
        assert!(
            crate::program::station_source(&loaded)
                .unwrap()
                .contains("Set doCode;")
        );
        // Save, load, save: the same bytes.
        assert_eq!(save_text(&loaded).unwrap(), text);
        // It wins over every other content's version (collision settings
        // here, which alone need 6).
        let mut both = code_station();
        both.collision.clearance_mm = 1.0;
        assert_eq!(version_of(&save_text(&both).unwrap()), V_RUNS_FROM_CODE);
        // A word other than code or paths is refused with its place named.
        let bad = text.replacen("\"runs\":\"code\"", "\"runs\":\"tape\"", 1);
        assert_ne!(bad, text);
        let Err(err) = load_text(&bad) else {
            panic!("runs=tape must be refused");
        };
        let err = err.to_string();
        assert!(err.contains("program.runs"), "{err}");
        assert!(err.contains("\"code\" or \"paths\""), "{err}");
        // An older build (one that reads up to 6) refuses the file instead
        // of running the paths: the version is above what it knows.
        assert!(version_of(&text) > V_COLLISION);
    }

    #[test]
    fn paths_stations_keep_their_exact_bytes() {
        // Stations that run their paths, of every version the content
        // needs: no `runs` member, the version they had, and the same
        // bytes after the choice went to code and back.
        let mut v4 = AppState::demo();
        let i = v4.add_path();
        v4.add_call(i, 0, None).unwrap();
        let (v6, _) = demo_with_a_pair_off();
        let mut synced = AppState::demo();
        synced.sync_to_rapid().unwrap();
        for (mut state, version) in [
            (AppState::demo(), 3.0),
            (v4, V4),
            (station_with(&robots::IRB1200_7_07), V_ROBOT_MODEL),
            (v6, V_COLLISION),
            // Code written but the paths run: as before, version 3.
            (synced, 3.0),
        ] {
            assert_eq!(state.program.runs, crate::program::RunsFrom::Paths);
            let text = save_text(&state).unwrap();
            assert_eq!(version_of(&text), version, "{text}");
            assert!(!text.contains("\"runs\""), "{text}");
            state.program.runs = crate::program::RunsFrom::Code;
            assert_ne!(save_text(&state).unwrap(), text);
            state.program.runs = crate::program::RunsFrom::Paths;
            assert_eq!(save_text(&state).unwrap(), text);
            // Loaded, it runs its paths, and is written the same again.
            let loaded = load_text(&text).unwrap();
            assert_eq!(loaded.program.runs, crate::program::RunsFrom::Paths);
            assert_eq!(save_text(&loaded).unwrap(), text);
        }
    }

    #[test]
    fn unknown_robot_model_is_refused() {
        let text = save_text(&station_with(&robots::IRB1200_7_07)).unwrap();
        let bad = text.replace("\"model\":\"irb1200-7-0.7\"", "\"model\":\"irb9999\"");
        assert_ne!(bad, text);
        let Err(err) = load_text(&bad) else {
            panic!("an unknown robot model must be refused");
        };
        let err = err.to_string();
        assert!(matches!(load_text(&bad), Err(ArchiveError::Schema(_))));
        assert!(err.contains("'irb9999'"), "{err}");
        assert!(err.contains("not one this build carries"), "{err}");
        // The sentence lists what the build carries.
        for d in robots::catalog() {
            assert!(err.contains(d.id), "{err}");
        }
        // A model that is not text is refused too.
        let bad = text.replace("\"model\":\"irb1200-7-0.7\"", "\"model\":12");
        assert!(load_text(&bad).is_err());
    }

    #[test]
    fn missing_model_means_irb4600_40_255() {
        let text = save_text(&AppState::demo()).unwrap();
        let without = text.replace("\"model\":\"IRB4600-40/2.55\",", "");
        assert_ne!(without, text);
        assert!(!without.contains("\"model\""));
        let loaded = load_text(&without).unwrap();
        let robot = loaded.robot.as_ref().unwrap();
        assert_eq!(robot.description.id, robots::DEFAULT_ID);
        assert_eq!(robot.model, kine::model::RobotModel::irb4600_40_255());
        // Saved again, the file names the robot as files always did.
        assert_eq!(save_text(&loaded).unwrap(), text);
    }

    #[test]
    fn linked_backup_with_another_robot_adds_a_note() {
        let dir = std::env::temp_dir().join(format!(
            "openstation-archive-linked-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let backup = dir.join("SampleCell");
        crate::imported::write_sample_backup(&backup).unwrap();
        // An IRB 1200 station linked to the sample backup (an IRB 4600).
        let mut state = station_with(&robots::IRB1200_7_07);
        state.cell = Some(crate::imported::ImportedCell::open(&backup).unwrap());
        let loaded = load_text(&save_text(&state).unwrap()).unwrap();
        assert_eq!(
            loaded.robot.as_ref().unwrap().description.id,
            "irb1200-7-0.7"
        );
        let cell = loaded.cell.as_ref().unwrap();
        assert_eq!(cell.robot_desc.id, robots::DEFAULT_ID);
        assert!(
            loaded.load_notes.iter().any(|n| n
                == "The station's robot is ABB IRB 1200-7/0.7; the linked backup's robot is \
                    ABB IRB 4600-40/2.55. The station's robot is kept."),
            "{:?}",
            loaded.load_notes
        );
        // The same robot on both sides: no note.
        let mut same = AppState::demo();
        same.cell = Some(crate::imported::ImportedCell::open(&backup).unwrap());
        let loaded = load_text(&save_text(&same).unwrap()).unwrap();
        assert!(
            !loaded
                .load_notes
                .iter()
                .any(|n| n.contains("robot is kept")),
            "{:?}",
            loaded.load_notes
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_linear_rows_still_load() {
        // Files written before MoveC support spell the kind as a bool.
        let text = "{\"format\":\"ostation\",\"version\":1,\
                     \"targets\":[{\"id\":7,\"name\":\"T\",\"pose\":{\"t\":[0,0,0],\
                     \"q\":[1,0,0,0]},\"frame\":null}],\
                     \"program\":{\"rows\":[\
                     {\"target\":7,\"linear\":true,\"speed\":\"v100\",\"zone\":\"fine\"},\
                     {\"target\":7,\"linear\":false,\"speed\":\"v100\",\"zone\":\"fine\"}]}}";
        let loaded = load_text(text).unwrap();
        let rows = &loaded.program.paths[0].rows;
        assert_eq!(loaded.program.paths[0].name, "Path_10");
        assert_eq!(rows[0].kind, MoveKind::Linear);
        assert_eq!(rows[1].kind, MoveKind::Joint);
        // A row with neither spelling is named precisely.
        let bad = "{\"format\":\"ostation\",\"version\":1,\
                    \"targets\":[{\"id\":7,\"name\":\"T\",\"pose\":{\"t\":[0,0,0],\
                    \"q\":[1,0,0,0]},\"frame\":null}],\
                    \"program\":{\"rows\":[\
                    {\"target\":7,\"speed\":\"v100\",\"zone\":\"fine\"}]}}";
        let Err(err) = load_text(bad) else {
            panic!("a row with no kind must be refused");
        };
        assert!(err.to_string().contains("kind is missing"), "{err}");
    }

    #[test]
    fn simulation_is_identical_across_the_archive() {
        let state = AppState::demo();
        let robot = state.robot.as_ref().unwrap();
        let before = program::simulate(&state.station, robot, &state.program).unwrap();
        let loaded = load_text(&save_text(&state).unwrap()).unwrap();
        let robot2 = loaded.robot.as_ref().unwrap();
        let after = program::simulate(&loaded.station, robot2, &loaded.program).unwrap();
        assert_eq!(before.source, after.source);
        assert_eq!(before.report.log, after.report.log);
        assert_eq!(before.report.final_joints, after.report.final_joints);
        assert!(before.report.error.is_none());
    }

    #[test]
    fn joints_and_display_state_survive() {
        let mut state = AppState::demo();
        state.set_robot_joint(0, 0.5);
        state.set_robot_joint(4, -0.25);
        state.station.global_mode = Some(DisplayMode::Wireframe);
        let plate = state.object_by_name("Plate").unwrap();
        if let Some(o) = state.station.object_mut(plate) {
            o.display.visible = false;
            o.display.set_opacity(0.5);
        }
        let loaded = load_text(&save_text(&state).unwrap()).unwrap();
        let r = loaded.robot.as_ref().unwrap();
        assert!((r.joints[0] - 0.5).abs() < 1e-12);
        assert!((r.joints[4] + 0.25).abs() < 1e-12);
        assert_eq!(loaded.station.global_mode, Some(DisplayMode::Wireframe));
        let plate2 = loaded.object_by_name("Plate").unwrap();
        let o = loaded.station.objects().iter().find(|o| o.id == plate2);
        let d = &o.unwrap().display;
        assert!(!d.visible);
        assert!((d.opacity() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn wrong_files_are_refused_with_precise_messages() {
        let Err(err) = load_text("{}") else {
            panic!("an empty object must be refused");
        };
        assert!(err.to_string().contains("not an OpenStation"), "{err}");
        let Err(err) = load_text("{\"format\":\"ostation\",\"version\":99}") else {
            panic!("version 99 must be refused");
        };
        assert!(err.to_string().contains("version 99"), "{err}");
        let Err(err) = load_text("not json at all") else {
            panic!("non-JSON must be refused");
        };
        assert!(matches!(err, ArchiveError::Json(_)));
        // A program row pointing at a missing target is named.
        let text = "{\"format\":\"ostation\",\"version\":1,\"program\":{\"rows\":[\
                     {\"target\":5,\"linear\":false,\"speed\":\"v100\",\"zone\":\"fine\"}]}}";
        let Err(err) = load_text(text) else {
            panic!("a dangling program row must be refused");
        };
        assert!(err.to_string().contains("missing target"), "{err}");
    }

    #[test]
    fn a_station_with_an_untracked_world_target_round_trips() {
        let mut state = AppState::demo();
        state.station.add_target(
            "Free_1",
            Pose::from_translation(DVec3::new(1.0, 2.0, 3.0)),
            None,
        );
        let loaded = load_text(&save_text(&state).unwrap()).unwrap();
        let id = loaded.target_by_name("Free_1").unwrap();
        let p = loaded.station.target_world_pose(id).unwrap();
        assert_eq!(p.translation, DVec3::new(1.0, 2.0, 3.0));
    }

    #[test]
    fn station_with_linked_backup_and_3d_parts_round_trips() {
        let dir = std::env::temp_dir().join("openstation_test_station_backup_rt");
        let _ = std::fs::remove_dir_all(&dir);
        crate::imported::write_sample_backup(&dir).unwrap();

        let mut state = AppState::default();
        state.import_backup(&dir).unwrap();
        // Add a 3D part into the station alongside the opened backup.
        let part = state.add_demo_step_plate().unwrap();
        // Make a program edit in the backup too.
        let orig = state.cell.as_ref().unwrap().modules[0].text.clone();
        let edited = format!("! saved in station\n{orig}");
        state
            .cell
            .as_mut()
            .unwrap()
            .set_module_text(0, edited.clone())
            .unwrap();

        let text = save_text(&state).unwrap();
        let loaded = load_text(&text).unwrap();
        assert!(loaded.load_notes.is_empty(), "{:?}", loaded.load_notes);
        // Both the 3D part and the linked backup (with its edit) survive.
        assert!(loaded.object_by_name(&part.name).is_ok());
        let cell2 = loaded.cell.as_ref().unwrap();
        assert_eq!(cell2.modules[0].text, edited);
        assert!(cell2.modules[0].is_changed());
        // Byte-identical round-trip once loaded (object IDs normalize on first load).
        let text2 = save_text(&loaded).unwrap();
        let loaded2 = load_text(&text2).unwrap();
        assert_eq!(save_text(&loaded2).unwrap(), text2);

        // If the backup folder disappears, the 3D station still loads with a note.
        let _ = std::fs::remove_dir_all(&dir);
        let fallback = load_text(&text).unwrap();
        assert!(fallback.cell.is_none());
        assert!(fallback.object_by_name(&part.name).is_ok());
        assert!(!fallback.load_notes.is_empty());
    }

    /// M2-b6: a station load is timed by its parts. Without a linked backup
    /// there is no cell phase at all; with the sample backup linked, the
    /// reopen is timed as `cell`; the parts add up to no more than the wall
    /// time around the call; a file that fails keeps the parts it reached.
    #[test]
    fn load_file_timed_reports_every_phase() {
        let dir = std::env::temp_dir().join(format!(
            "openstation-archive-timed-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let plain = dir.join("demo.ostation");
        std::fs::write(&plain, save_text(&AppState::demo()).unwrap()).unwrap();
        let backup = dir.join("sample-cell");
        crate::imported::write_sample_backup(&backup).unwrap();
        let mut linked = AppState::demo();
        linked.cell = Some(crate::imported::ImportedCell::open(&backup).unwrap());
        let linked_file = dir.join("linked.ostation");
        std::fs::write(&linked_file, save_text(&linked).unwrap()).unwrap();

        let started = std::time::Instant::now();
        let (state, t) = load_file_timed(&plain);
        let wall = started.elapsed();
        assert!(state.unwrap().cell.is_none());
        // Every part that ran took some time; the cell phase never ran.
        for (name, d) in [
            ("read", t.read),
            ("parse", t.parse),
            ("meshes", t.meshes),
            ("build", t.build),
        ] {
            assert!(d > Duration::ZERO, "{name}: {t:?}");
        }
        assert_eq!(t.cell, Duration::ZERO, "{t:?}");
        assert!(t.total() <= wall, "{t:?} > {wall:?}");
        let names: Vec<&str> = t.phases().iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["read", "parse", "meshes", "build", "cell"]);
        assert_eq!(t.phases()[4].1, t.cell);

        let (state, t) = load_file_timed(&linked_file);
        assert!(state.unwrap().cell.is_some());
        assert!(t.cell > Duration::ZERO, "{t:?}");
        // The reopen is the cell phase, not part of building.
        assert!(t.total() >= t.cell + t.build);

        // Text that is not JSON: read and parsed, nothing built.
        let broken = dir.join("broken.ostation");
        std::fs::write(&broken, "{\"format\":").unwrap();
        let (state, t) = load_file_timed(&broken);
        assert!(matches!(state, Err(ArchiveError::Json(_))));
        assert!(t.read > Duration::ZERO && t.parse > Duration::ZERO, "{t:?}");
        assert_eq!((t.meshes, t.cell), (Duration::ZERO, Duration::ZERO));
        // A file that cannot be read has no phase but its read.
        let (state, t) = load_file_timed(&dir.join("missing.ostation"));
        assert!(matches!(state, Err(ArchiveError::Io { .. })));
        assert_eq!(t.parse + t.meshes + t.build + t.cell, Duration::ZERO);
        // load_text_timed has no read phase.
        let (_, t) = load_text_timed(&save_text(&AppState::demo()).unwrap());
        assert_eq!(t.read, Duration::ZERO);
        assert!(t.meshes > Duration::ZERO);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The demo station with the Table's pair with the tool turned off.
    fn demo_with_a_pair_off() -> (AppState, ObjectId) {
        let mut state = AppState::demo();
        let table = state.object_by_name("Table").unwrap();
        state.collision.overrides = vec![(BodyKey::Tool, BodyKey::Object(table.0), false)];
        (state, table)
    }

    #[test]
    fn collision_section_absent_keeps_old_version_bytes() {
        // Collision settings at their defaults: no section, and the version
        // the rest of the content needs (3 for the demo), byte for byte as
        // before this format change.
        let state = AppState::demo();
        let text = save_text(&state).unwrap();
        assert!(!text.contains("\"collision\""), "{text}");
        assert_eq!(version_of(&text), 3.0);
        // Turned off and back to the defaults: the same bytes again.
        let (mut changed, _) = demo_with_a_pair_off();
        assert_ne!(save_text(&changed).unwrap(), text);
        changed.collision = crate::collision::CollisionSettings::default();
        assert_eq!(save_text(&changed).unwrap(), text);
        // An older file without the section loads with the defaults.
        let loaded = load_text(&text).unwrap();
        assert_eq!(
            loaded.collision,
            crate::collision::CollisionSettings::default()
        );
        // A version-4 station stays version 4.
        let mut v4 = AppState::demo();
        let i = v4.add_path();
        v4.add_call(i, 0, None).unwrap();
        assert_eq!(version_of(&save_text(&v4).unwrap()), V4);
    }

    #[test]
    fn collision_section_writes_the_allocated_version() {
        let (mut state, _) = demo_with_a_pair_off();
        state
            .collision
            .overrides
            .push((BodyKey::Link(5), BodyKey::Link(6), true));
        state.collision.clearance_mm = 2.5;
        let text = save_text(&state).unwrap();
        // The number the format allocated for the section, not a literal
        // (a later format change, stations that run their code, took a
        // higher one).
        assert_eq!(version_of(&text), V_COLLISION);
        let section = jsonio::parse(&text).unwrap();
        let c = section.get("collision").unwrap();
        assert_eq!(c.get("clearance").and_then(Json::num), Some(2.5));
        let pairs = c.get("pairs").and_then(Json::arr).unwrap();
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0].get("a").and_then(Json::str), Some("tool"));
        assert_eq!(pairs[1].get("a").and_then(Json::str), Some("link5"));
        assert_eq!(pairs[1].get("b").and_then(Json::str), Some("link6"));
        // Loaded, the object key names the loaded Table (ids renumber).
        let loaded = load_text(&text).unwrap();
        let table2 = loaded.object_by_name("Table").unwrap();
        assert_eq!(
            loaded.collision.overrides,
            [
                (BodyKey::Tool, BodyKey::Object(table2.0), false),
                (BodyKey::Link(5), BodyKey::Link(6), true)
            ]
        );
        assert_eq!(loaded.collision.clearance_mm, 2.5);
        // A fixed point from the first load on.
        let again = save_text(&loaded).unwrap();
        assert_eq!(save_text(&load_text(&again).unwrap()).unwrap(), again);
        // A clearance alone also needs the section.
        let mut only = AppState::demo();
        only.collision.clearance_mm = 1.0;
        assert_eq!(version_of(&save_text(&only).unwrap()), V_COLLISION);
        // A broken section is refused with its place named.
        let bad = text.replacen("\"link5\"", "\"link9\"", 1);
        assert_ne!(bad, text);
        let Err(err) = load_text(&bad) else {
            panic!("link9 must be refused");
        };
        assert!(err.to_string().contains("collision.pairs[1].a"), "{err}");
        let bad = text.replacen("\"clearance\":2.5", "\"clearance\":-1", 1);
        assert_ne!(bad, text);
        assert!(load_text(&bad).is_err());
    }

    #[test]
    fn collision_pair_with_missing_object_is_dropped_on_load() {
        let (state, table) = demo_with_a_pair_off();
        let text = save_text(&state).unwrap();
        // The file names an object id no object of the file has.
        let missing = text.replacen(
            &format!("{{\"object\":{}}}", table.0),
            "{\"object\":987654}",
            1,
        );
        assert_ne!(missing, text, "the pair names the Table by its id");
        let loaded = load_text(&missing).unwrap();
        assert!(loaded.collision.overrides.is_empty());
        assert!(loaded.load_notes.is_empty(), "{:?}", loaded.load_notes);
        // An object deleted before saving: its pair is not written.
        let (mut deleted, table) = demo_with_a_pair_off();
        deleted.station.remove_object(table).unwrap();
        let text = save_text(&deleted).unwrap();
        assert!(!text.contains("\"collision\""), "{text}");
    }
}
