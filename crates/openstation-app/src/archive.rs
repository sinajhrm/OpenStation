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
use crate::program::{
    DeclKey, Handler, LayoutItem, MainDef, MoveExtra, MoveKind, PathCall, PathInstruction,
    PathKind, Program, ProgramPath, ProgramRow, Remembered, SpeedDef,
};
use crate::robot;
use crate::state::AppState;
use glam::{DQuat, DVec3, Vec3};
use kine::collide::BodyKey;
use station_model::mesh::{CircleFeature, Mesh};
use station_model::robots::{self, RobotDescription};
use station_model::scene::{DisplayMode, ObjectId, ObjectKind, Pose, Rgba, TargetId};
use std::collections::{HashMap, HashSet};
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
/// Version 8 ([`V_LOSSLESS`]): the program holds a whole module
/// ([`crate::program::Program::uses_lossless_fields`]; docs/decisions.md,
/// package M5-a2a). A move may name its tool (`tool`), carry optional
/// arguments (`extras[]`: `after`, `after_wobj`, `text`), write `wobj0`
/// (`wobj0`) and end in a comment (`comment`); a call may stand after
/// instructions at its place (`calls[].after`); a path may be a trap
/// (`kind`: `"trap"`), `local`, and have routine data (`locals[]`) and
/// `error` (`errors[]`, `steps[]`), `backward[]` and `undo[]` sections; a
/// speed may keep its other three values (`program.speed_rest`); `main`
/// may be written out (`program.main`: a path) or absent (`"absent"`); and
/// the module keeps its attributes, the order of its declarations, the
/// declarations as the code wrote them and its closing comments
/// (`program.doc`: `attributes[]`, `layout[]`, `remembered[]`, `tail`).
/// Written only for a program that holds one of these; other stations
/// keep their version and their bytes.
///
/// A file is written with the lowest version that holds its content; a
/// later format change adds its own condition above the others in
/// `save_text` (highest version first).
pub const VERSION: f64 = V_LOSSLESS;
/// The version that added path calls, instructions, process tags, given
/// configurations and the program's own speeds.
const V4: f64 = 4.0;
/// The version that added robots other than the IRB 4600-40/2.55.
pub const V_ROBOT_MODEL: f64 = 5.0;
/// The version that added the collision settings.
pub const V_COLLISION: f64 = 6.0;
/// The version that added stations that run their code as written.
pub const V_RUNS_FROM_CODE: f64 = 7.0;
/// The version that added programs that hold a whole module: what rows
/// cannot express, carried as written.
pub const V_LOSSLESS: f64 = 8.0;
/// Every version this build reads.
const READABLE_VERSIONS: [f64; 8] = [
    1.0,
    2.0,
    3.0,
    V4,
    V_ROBOT_MODEL,
    V_COLLISION,
    V_RUNS_FROM_CODE,
    V_LOSSLESS,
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
    let paths: Vec<Json> = state.program.paths.iter().map(path_json).collect();
    // The lowest version that holds the content, so an older build refuses
    // the file instead of dropping something without a word: a program
    // that holds a whole module needs version 8; a robot other than the
    // IRB 4600-40/2.55 needs version 5; calls, instructions, given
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
    // What is written of the module's doc decides with the rest of the
    // program (a doc of nothing but things that are gone writes nothing).
    let module_doc = doc_json(state);
    let lossless = module_doc.is_some() || state.program.uses_lossless_fields_beyond_doc();
    let version = if lossless {
        V_LOSSLESS
    } else if runs_code {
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
                    .map(|(n, s)| (n.clone(), Json::Num(f64::from(s.tcp_tenths) / 10.0)))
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
    // What a program that holds a whole module adds (version 8), each
    // written only when it is there.
    lossless_program_fields(state, module_doc, &mut program_fields);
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

/// A list of texts.
fn strings_json(list: &[String]) -> Json {
    Json::Arr(list.iter().map(|s| Json::Str(s.clone())).collect())
}

/// One move of a path. What a move carried from code adds (version 8) is
/// written only when it is there, so other moves keep their exact bytes.
#[allow(clippy::cast_precision_loss)]
fn row_json(row: &ProgramRow) -> Json {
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
    if let Some(tool) = &row.tool {
        fields.push(("tool".to_owned(), Json::Str(tool.clone())));
    }
    if !row.extras.is_empty() {
        let extras = row
            .extras
            .iter()
            .map(|e| {
                let mut extra = vec![("after".to_owned(), Json::Num(f64::from(e.after)))];
                if e.after_wobj {
                    extra.push(("after_wobj".to_owned(), Json::Bool(true)));
                }
                extra.push(("text".to_owned(), Json::Str(e.text.clone())));
                Json::Obj(extra)
            })
            .collect();
        fields.push(("extras".to_owned(), Json::Arr(extras)));
    }
    if row.wobj0 {
        fields.push(("wobj0".to_owned(), Json::Bool(true)));
    }
    if let Some(comment) = &row.comment {
        fields.push(("comment".to_owned(), Json::Str(comment.clone())));
    }
    Json::Obj(fields)
}

/// One path (or a `main` as written). Calls, instructions, the process tag
/// and what a routine carried from code adds (version 8) are written only
/// when they are there, so other paths keep their exact bytes (and their
/// version).
#[allow(clippy::cast_precision_loss)]
fn path_json(p: &ProgramPath) -> Json {
    let mut fields = vec![
        ("name".to_owned(), Json::Str(p.name.clone())),
        ("main".to_owned(), Json::Bool(p.in_main)),
        (
            "rows".to_owned(),
            Json::Arr(p.rows.iter().map(row_json).collect()),
        ),
    ];
    if !p.calls.is_empty() {
        fields.push((
            "calls".to_owned(),
            Json::Arr(
                p.calls
                    .iter()
                    .map(|c| {
                        let mut call = vec![
                            ("at".to_owned(), Json::Num(c.at.min(p.rows.len()) as f64)),
                            ("path".to_owned(), Json::Str(c.path.clone())),
                        ];
                        if c.after > 0 {
                            call.push(("after".to_owned(), Json::Num(c.after as f64)));
                        }
                        Json::Obj(call)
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
    if p.kind == PathKind::Trap {
        fields.push(("kind".to_owned(), Json::Str("trap".to_owned())));
    }
    if p.local {
        fields.push(("local".to_owned(), Json::Bool(true)));
    }
    if !p.locals.is_empty() {
        fields.push(("locals".to_owned(), strings_json(&p.locals)));
    }
    if let Some(handler) = &p.error {
        fields.push((
            "error".to_owned(),
            Json::Obj(vec![
                ("errors".to_owned(), strings_json(&handler.errors)),
                ("steps".to_owned(), strings_json(&handler.steps)),
            ]),
        ));
    }
    if let Some(steps) = &p.backward {
        fields.push(("backward".to_owned(), strings_json(steps)));
    }
    if let Some(steps) = &p.undo {
        fields.push(("undo".to_owned(), strings_json(steps)));
    }
    Json::Obj(fields)
}

/// What a program that holds a whole module adds to `program` (version
/// 8): the other three values of its speeds, a `main` as written or its
/// absence, and the module's doc. Each only when it is there.
fn lossless_program_fields(state: &AppState, doc: Option<Json>, fields: &mut Vec<(String, Json)>) {
    let program = &state.program;
    let rests: Vec<(String, Json)> = program
        .speeds
        .iter()
        .filter_map(|(name, s)| Some((name.clone(), Json::Arr(s.rest?.map(Json::Num).to_vec()))))
        .collect();
    if !rests.is_empty() {
        fields.push(("speed_rest".to_owned(), Json::Obj(rests)));
    }
    match &program.main {
        MainDef::Generated => {}
        MainDef::Explicit(main) => fields.push(("main".to_owned(), path_json(main))),
        MainDef::Absent => fields.push(("main".to_owned(), Json::Str(MAIN_ABSENT.to_owned()))),
    }
    if let Some(doc) = doc {
        fields.push(("doc".to_owned(), doc));
    }
}

/// `program.main` of a module without a `main`.
const MAIN_ABSENT: &str = "absent";

/// What a layout item or a remembered declaration is of, as the file
/// names it.
#[allow(clippy::cast_precision_loss)]
fn decl_key_fields(key: &DeclKey) -> Vec<(String, Json)> {
    let item = |word: &str| ("item".to_owned(), Json::Str(word.to_owned()));
    match key {
        DeclKey::Tool => vec![item("tool")],
        DeclKey::Speed(name) => vec![item("speed"), ("name".to_owned(), Json::Str(name.clone()))],
        DeclKey::WorkObject(id) => {
            vec![item("wobj"), ("object".to_owned(), Json::Num(id.0 as f64))]
        }
        DeclKey::Target(id) => {
            vec![
                item("target"),
                ("target".to_owned(), Json::Num(id.0 as f64)),
            ]
        }
    }
}

/// The module's doc (`program.doc`), `None` when there is nothing of it to
/// write. A layout item or a remembered declaration of a work object or a
/// target that is gone is left out (a load refuses an id the file does not
/// hold).
fn doc_json(state: &AppState) -> Option<Json> {
    let doc = &state.program.doc;
    if doc.is_empty() {
        return None;
    }
    let station = &state.station;
    let objects: HashSet<ObjectId> = station.objects().iter().map(|o| o.id).collect();
    let targets: HashSet<TargetId> = station.targets().iter().map(|t| t.id).collect();
    // Whether what a declaration is of is still there.
    let there = |key: &DeclKey| match key {
        DeclKey::Tool | DeclKey::Speed(_) => true,
        DeclKey::WorkObject(id) => objects.contains(id),
        DeclKey::Target(id) => targets.contains(id),
    };
    let mut fields = Vec::new();
    if !doc.attributes.is_empty() {
        fields.push(("attributes".to_owned(), strings_json(&doc.attributes)));
    }
    let item = |word: &str| ("item".to_owned(), Json::Str(word.to_owned()));
    let layout: Vec<Json> = doc
        .layout
        .iter()
        .filter_map(|entry| {
            let key = match entry {
                LayoutItem::Tool => DeclKey::Tool,
                LayoutItem::Speed(name) => DeclKey::Speed(name.clone()),
                LayoutItem::WorkObject(id) => DeclKey::WorkObject(*id),
                LayoutItem::Target(id) => DeclKey::Target(*id),
                LayoutItem::Main => return Some(Json::Obj(vec![item("main")])),
                LayoutItem::Path(name) => {
                    return Some(Json::Obj(vec![
                        item("path"),
                        ("name".to_owned(), Json::Str(name.clone())),
                    ]));
                }
                LayoutItem::Code(text) => {
                    return Some(Json::Obj(vec![
                        item("code"),
                        ("text".to_owned(), Json::Str(text.clone())),
                    ]));
                }
            };
            there(&key).then(|| Json::Obj(decl_key_fields(&key)))
        })
        .collect();
    if !layout.is_empty() {
        fields.push(("layout".to_owned(), Json::Arr(layout)));
    }
    let remembered: Vec<Json> = doc
        .remembered
        .iter()
        .filter(|(key, _)| there(key))
        .map(|(key, r)| {
            let mut entry = decl_key_fields(key);
            entry.push(("text".to_owned(), Json::Str(r.text.clone())));
            entry.push(("fingerprint".to_owned(), Json::Str(r.fingerprint.clone())));
            if !r.lead.is_empty() {
                entry.push(("lead".to_owned(), Json::Str(r.lead.clone())));
            }
            if let Some(extax) = &r.extax {
                entry.push(("extax".to_owned(), Json::Str(extax.clone())));
            }
            Json::Obj(entry)
        })
        .collect();
    if !remembered.is_empty() {
        fields.push(("remembered".to_owned(), Json::Arr(remembered)));
    }
    if !doc.tail.is_empty() {
        fields.push(("tail".to_owned(), Json::Str(doc.tail.clone())));
    }
    (!fields.is_empty()).then_some(Json::Obj(fields))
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
            // Instruction text: carried with LF line ends from version 8
            // on; an older file's stays as the file has it.
            let carry = version >= V_LOSSLESS;
            for (i, path) in paths.iter().enumerate() {
                let out = read_path(path, &format!("program.paths[{i}]"), &target_map, carry)?;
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
                state
                    .program
                    .speeds
                    .insert(name.clone(), SpeedDef::tcp(tenths.max(1)));
            }
        }
        // A program that holds a whole module (version 8); absent in every
        // other file, which loads as it always did: a generated main, the
        // generator's own order, plain paths and moves.
        read_lossless_program(p, &mut state.program, &target_map, &object_map)?;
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
        let mut out = ProgramRow::new(
            target,
            kind,
            row.get("speed")
                .and_then(Json::str)
                .ok_or_else(|| schema(format!("{ctx}.speed is missing")))?,
            row.get("zone")
                .and_then(Json::str)
                .ok_or_else(|| schema(format!("{ctx}.zone is missing")))?,
        );
        // What a move carried from code adds (version 8); a move without it
        // costs four lookups and nothing else.
        if let Some(tool) = row.get("tool") {
            out.tool = read_text(Some(tool), &format!("{ctx}.tool"))?;
        }
        for (k, extra) in row
            .get("extras")
            .and_then(Json::arr)
            .unwrap_or(&[])
            .iter()
            .enumerate()
        {
            let ectx = format!("{ctx}.extras[{k}]");
            let after = read_u64(extra.get("after"), &format!("{ectx}.after"))?;
            let text = read_text(extra.get("text"), &format!("{ectx}.text"))?
                .ok_or_else(|| schema(format!("{ectx}.text is missing")))?;
            out.extras.push(MoveExtra {
                // A move has five required arguments at most.
                after: u8::try_from(after.min(5)).unwrap_or(5),
                after_wobj: extra
                    .get("after_wobj")
                    .and_then(Json::boolean)
                    .unwrap_or(false),
                text,
            });
        }
        out.wobj0 = row.get("wobj0").and_then(Json::boolean).unwrap_or(false);
        if let Some(comment) = row.get("comment") {
            out.comment = read_text(Some(comment), &format!("{ctx}.comment"))?;
        }
        rows.push(out);
    }
    Ok(rows)
}

/// An optional text of the file that the program carries: with LF line
/// ends ([`crate::program::carried`]). Absent or `null`: `None`.
fn read_text(v: Option<&Json>, ctx: &str) -> Result<Option<String>, ArchiveError> {
    match v {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Str(s)) => Ok(Some(crate::program::carried(s))),
        Some(_) => Err(schema(format!("{ctx} is not a text"))),
    }
}

/// A list of carried texts; absent: `None`.
fn read_texts(v: Option<&Json>, ctx: &str) -> Result<Option<Vec<String>>, ArchiveError> {
    match v {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Arr(list)) => list
            .iter()
            .enumerate()
            .map(|(i, item)| {
                read_text(Some(item), &format!("{ctx}[{i}]"))?
                    .ok_or_else(|| schema(format!("{ctx}[{i}] is not a text")))
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some),
        Some(_) => Err(schema(format!("{ctx} is not a list of texts"))),
    }
}

/// One path of the file (or its `main` as written). With `carry` its
/// instruction text is kept with LF line ends, as every text that came
/// with version 8 is ([`read_text`]); without, as the file has it: a file
/// older than version 8 keeps its bytes when it is saved again.
fn read_path(
    path: &Json,
    ctx: &str,
    target_map: &HashMap<u64, TargetId>,
    carry: bool,
) -> Result<ProgramPath, ArchiveError> {
    let name = path
        .get("name")
        .and_then(Json::str)
        .ok_or_else(|| schema(format!("{ctx}.name is missing")))?;
    let mut out = ProgramPath::new(name);
    out.in_main = path.get("main").and_then(Json::boolean).unwrap_or(true);
    out.rows = read_rows(
        path.get("rows").and_then(Json::arr).unwrap_or(&[]),
        &format!("{ctx}.rows"),
        target_map,
    )?;
    let place = |at: u64| usize::try_from(at).unwrap_or(usize::MAX);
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
        // How many instructions at its place stand before it (version 8);
        // absent: none, as always.
        let after = match call.get("after") {
            None | Some(Json::Null) => 0,
            Some(v) => place(read_u64(Some(v), &format!("{cctx}.after"))?),
        };
        out.calls.push(PathCall {
            at: place(at).min(out.rows.len()),
            path: callee.to_owned(),
            after,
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
        out.instructions.push(PathInstruction {
            at: place(at).min(out.rows.len()),
            text: if carry {
                crate::program::carried(text)
            } else {
                text.to_owned()
            },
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
        if let (Some(template), Some(roles)) = (tag.get("template").and_then(Json::str), roles) {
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
    // What a routine carried from code adds (version 8).
    out.kind = match path.get("kind") {
        None | Some(Json::Null) => PathKind::Proc,
        Some(kind) => match kind.str() {
            Some("proc") => PathKind::Proc,
            Some("trap") => PathKind::Trap,
            other => {
                return Err(schema(format!(
                    "{ctx}.kind is {}: it is \"proc\" or \"trap\"",
                    other.map_or_else(|| "not a word".to_owned(), jsonio::shown)
                )));
            }
        },
    };
    out.local = path.get("local").and_then(Json::boolean).unwrap_or(false);
    out.locals = read_texts(path.get("locals"), &format!("{ctx}.locals"))?.unwrap_or_default();
    if let Some(handler) = path.get("error").filter(|h| !h.is_null()) {
        out.error = Some(Handler {
            errors: read_texts(handler.get("errors"), &format!("{ctx}.error.errors"))?
                .unwrap_or_default(),
            steps: read_texts(handler.get("steps"), &format!("{ctx}.error.steps"))?
                .unwrap_or_default(),
        });
    }
    out.backward = read_texts(path.get("backward"), &format!("{ctx}.backward"))?;
    out.undo = read_texts(path.get("undo"), &format!("{ctx}.undo"))?;
    Ok(out)
}

/// What a program that holds a whole module adds to `program` (version
/// 8): the other three values of its speeds, `main`, and the module's doc
/// with its ids as this load numbered them.
fn read_lossless_program(
    p: &Json,
    program: &mut Program,
    target_map: &HashMap<u64, TargetId>,
    object_map: &HashMap<u64, ObjectId>,
) -> Result<(), ArchiveError> {
    if let Some(Json::Obj(rests)) = p.get("speed_rest") {
        for (name, v) in rests {
            let ctx = format!("program.speed_rest member {}", jsonio::shown(name));
            let rest = v
                .arr()
                .map(|list| list.iter().filter_map(Json::num).collect::<Vec<f64>>())
                .and_then(|n| <[f64; 3]>::try_from(n).ok())
                .filter(|r| r.iter().all(|x| x.is_finite()))
                .ok_or_else(|| schema(format!("{ctx} is not three numbers")))?;
            let Some(speed) = program.speeds.get_mut(name) else {
                return Err(schema(format!(
                    "{ctx} names a speed program.speeds does not hold"
                )));
            };
            speed.rest = Some(rest);
        }
    }
    match p.get("main") {
        None | Some(Json::Null) => {}
        Some(Json::Str(word)) if word == MAIN_ABSENT => program.main = MainDef::Absent,
        Some(main @ Json::Obj(_)) => {
            // A `main` as written came with version 8: all its text is
            // carried.
            program.main =
                MainDef::Explicit(Box::new(read_path(main, "program.main", target_map, true)?));
        }
        Some(_) => {
            return Err(schema(
                "program.main is neither a path nor \"absent\"".to_owned(),
            ));
        }
    }
    let Some(doc) = p.get("doc").filter(|d| !d.is_null()) else {
        return Ok(());
    };
    program.doc.attributes =
        read_texts(doc.get("attributes"), "program.doc.attributes")?.unwrap_or_default();
    program.doc.tail = read_text(doc.get("tail"), "program.doc.tail")?.unwrap_or_default();
    // What an entry is of: `None` for the items that are not declarations
    // of something the station owns (main, a path, carried code).
    let key = |entry: &Json, ctx: &str| -> Result<Option<DeclKey>, ArchiveError> {
        let name = || {
            entry
                .get("name")
                .and_then(Json::str)
                .map(str::to_owned)
                .ok_or_else(|| schema(format!("{ctx}.name is missing")))
        };
        match entry.get("item").and_then(Json::str) {
            Some("tool") => Ok(Some(DeclKey::Tool)),
            Some("speed") => Ok(Some(DeclKey::Speed(name()?))),
            Some("wobj") => {
                let id = read_u64(entry.get("object"), &format!("{ctx}.object"))?;
                object_map
                    .get(&id)
                    .map(|o| Some(DeclKey::WorkObject(*o)))
                    .ok_or_else(|| {
                        schema(format!(
                            "{ctx}.object references a missing work object ({id})"
                        ))
                    })
            }
            Some("target") => {
                let id = read_u64(entry.get("target"), &format!("{ctx}.target"))?;
                target_map
                    .get(&id)
                    .map(|t| Some(DeclKey::Target(*t)))
                    .ok_or_else(|| {
                        schema(format!("{ctx}.target references a missing target ({id})"))
                    })
            }
            Some("main" | "path" | "code") => Ok(None),
            Some(other) => Err(schema(format!(
                "{ctx}.item is unknown ({})",
                jsonio::shown(other)
            ))),
            None => Err(schema(format!("{ctx}.item is missing"))),
        }
    };
    for (i, entry) in doc
        .get("layout")
        .and_then(Json::arr)
        .unwrap_or(&[])
        .iter()
        .enumerate()
    {
        let ctx = format!("program.doc.layout[{i}]");
        let item = match key(entry, &ctx)? {
            Some(DeclKey::Tool) => LayoutItem::Tool,
            Some(DeclKey::Speed(name)) => LayoutItem::Speed(name),
            Some(DeclKey::WorkObject(id)) => LayoutItem::WorkObject(id),
            Some(DeclKey::Target(id)) => LayoutItem::Target(id),
            None => match entry.get("item").and_then(Json::str) {
                Some("main") => LayoutItem::Main,
                Some("path") => LayoutItem::Path(
                    entry
                        .get("name")
                        .and_then(Json::str)
                        .ok_or_else(|| schema(format!("{ctx}.name is missing")))?
                        .to_owned(),
                ),
                _ => LayoutItem::Code(
                    read_text(entry.get("text"), &format!("{ctx}.text"))?
                        .ok_or_else(|| schema(format!("{ctx}.text is missing")))?,
                ),
            },
        };
        program.doc.layout.push(item);
    }
    for (i, entry) in doc
        .get("remembered")
        .and_then(Json::arr)
        .unwrap_or(&[])
        .iter()
        .enumerate()
    {
        let ctx = format!("program.doc.remembered[{i}]");
        let Some(key) = key(entry, &ctx)? else {
            return Err(schema(format!(
                "{ctx}.item is not a tool, a speed, a work object or a target"
            )));
        };
        let text = |member: &str| {
            read_text(entry.get(member), &format!("{ctx}.{member}"))?
                .ok_or_else(|| schema(format!("{ctx}.{member} is missing")))
        };
        program.doc.remembered.insert(
            key,
            Remembered {
                text: text("text")?,
                fingerprint: text("fingerprint")?,
                lead: read_text(entry.get("lead"), &format!("{ctx}.lead"))?.unwrap_or_default(),
                extax: read_text(entry.get("extax"), &format!("{ctx}.extax"))?,
            },
        );
    }
    Ok(())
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
        for version in [1.0, 2.0, 3.0, V4, V_ROBOT_MODEL, V_COLLISION, 7.0, 8.0] {
            let text = format!("{{\"format\":\"ostation\",\"version\":{version}}}");
            assert!(load_text(&text).is_ok(), "version {version}");
        }
        assert_eq!(
            READABLE_VERSIONS,
            [1.0, 2.0, 3.0, V4, V_ROBOT_MODEL, V_COLLISION, 7.0, 8.0]
        );
        assert_eq!(V_RUNS_FROM_CODE, 7.0);
        assert_eq!(V_LOSSLESS, 8.0);
        assert_eq!(VERSION, V_LOSSLESS);
        let newer = V_LOSSLESS + 1.0;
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

    // ---- A program that holds a whole module (version 8) -------------------

    /// One member of a station file, as its bytes.
    fn member(text: &str, name: &str) -> String {
        let doc = jsonio::parse(text).unwrap();
        let value = doc.get(name).unwrap_or_else(|| panic!("no member {name}"));
        jsonio::write(value).unwrap()
    }

    /// The demo station with everything a station file held before version
    /// 8 in its program: a call, an instruction, a process tag, a path main
    /// does not call, a given configuration and a speed of its own.
    fn v4_station() -> AppState {
        use station_model::toolpath::Role;
        let mut state = AppState::demo();
        let t10 = state.target_by_name("Target_10").unwrap();
        let i = state.add_path();
        state.add_call(i, 0, None).unwrap();
        state.program.paths[i].in_main = false;
        let first = &mut state.program.paths[0];
        first.instructions.push(PathInstruction {
            at: 1,
            text: "WaitTime 0.5;".to_owned(),
        });
        first.process = Some(program::ProcessTag {
            template: "Plasma".to_owned(),
            roles: vec![Role::Approach, Role::Process, Role::Depart],
            thickness_tenths: Some(100),
        });
        state.program.confs.insert(
            t10,
            kine::ik::ConfData {
                cf1: 0,
                cf4: -1,
                cf6: 0,
                cfx: 1,
            },
        );
        state
            .program
            .speeds
            .insert("vOwn".to_owned(), SpeedDef::tcp(125));
        state
    }

    /// Stations of every version a file had before version 8, each with the
    /// version its content needs.
    fn stations_before_v8() -> Vec<(AppState, f64)> {
        let (v6, _) = demo_with_a_pair_off();
        vec![
            (AppState::demo(), 3.0),
            (v4_station(), V4),
            (station_with(&robots::IRB1200_7_07), V_ROBOT_MODEL),
            (v6, V_COLLISION),
            (code_station(), V_RUNS_FROM_CODE),
        ]
    }

    /// A program is what it was before it could hold a whole module: a
    /// generated main, no doc, plain paths, moves and calls, speeds without
    /// their other values.
    fn assert_defaults(p: &Program, what: &str) {
        assert_eq!(p.main, MainDef::Generated, "{what}");
        assert!(p.doc.is_empty(), "{what}");
        assert_eq!(p.doc, program::ModuleDoc::default(), "{what}");
        for path in &p.paths {
            assert_eq!(path.kind, PathKind::Proc, "{what}");
            assert!(!path.local && path.locals.is_empty(), "{what}");
            assert!(
                path.error.is_none() && path.backward.is_none() && path.undo.is_none(),
                "{what}"
            );
            for row in &path.rows {
                assert!(row.tool.is_none() && row.extras.is_empty(), "{what}");
                assert!(!row.wobj0 && row.comment.is_none(), "{what}");
            }
            assert!(path.calls.iter().all(|c| c.after == 0), "{what}");
        }
        assert!(p.speeds.values().all(|s| s.rest.is_none()), "{what}");
        assert!(!p.uses_lossless_fields(), "{what}");
    }

    #[test]
    fn older_station_versions_load_with_defaults() {
        // Files as older builds wrote them: versions 1 and 2 by hand (one
        // row list; paths), 3 to 7 as this build still writes them.
        let target = "\"targets\":[{\"id\":7,\"name\":\"T\",\"pose\":{\"t\":[1,2,3],\
                      \"q\":[1,0,0,0]},\"frame\":null}]";
        let v1 = format!(
            "{{\"format\":\"ostation\",\"version\":1,{target},\"program\":{{\"module\":\"M\",\
             \"rows\":[{{\"target\":7,\"linear\":true,\"speed\":\"v100\",\"zone\":\"fine\"}}]}}}}"
        );
        let v2 = format!(
            "{{\"format\":\"ostation\",\"version\":2,{target},\"program\":{{\"module\":\"M\",\
             \"paths\":[{{\"name\":\"Cut\",\"main\":false,\"rows\":[{{\"target\":7,\
             \"kind\":\"movej\",\"speed\":\"v100\",\"zone\":\"z1\"}}]}}]}}}}"
        );
        let mut files: Vec<(String, f64)> = vec![(v1, 1.0), (v2, 2.0)];
        for (state, version) in stations_before_v8() {
            let text = save_text(&state).unwrap();
            assert_eq!(version_of(&text), version);
            files.push((text, version));
        }
        for (text, version) in &files {
            let what = format!("version {version}");
            let loaded = load_text(text).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_defaults(&loaded.program, &what);
            // Saved again it is no version-8 file.
            let again = save_text(&loaded).unwrap();
            assert!(version_of(&again) < V_LOSSLESS, "{what}");
            if *version >= 3.0 {
                assert_eq!(&again, text, "{what}");
            }
        }
        // What the old files held is all there.
        let v1 = load_text(&files[0].0).unwrap();
        assert_eq!(v1.program.paths.len(), 1);
        assert_eq!(v1.program.paths[0].name, "Path_10");
        assert!(v1.program.in_main(0));
        assert_eq!(v1.program.paths[0].rows[0].kind, MoveKind::Linear);
        let v2 = load_text(&files[1].0).unwrap();
        assert_eq!(v2.program.paths[0].name, "Cut");
        assert!(!v2.program.in_main(0));
        let v4 = load_text(&files[3].0).unwrap();
        assert_eq!(v4.program, v4_station().program);
        assert_eq!(v4.program.speeds["vOwn"], SpeedDef::tcp(125));
    }

    #[test]
    fn station_without_new_fields_saves_its_old_bytes() {
        // The program of a station as files have always held it, member by
        // member and byte for byte.
        let state = v4_station();
        let id = |name: &str| state.target_by_name(name).unwrap().0;
        let (t10, t20, t30, t40) = (
            id("Target_10"),
            id("Target_20"),
            id("Target_30"),
            id("Target_40"),
        );
        let text = save_text(&state).unwrap();
        assert_eq!(version_of(&text), V4);
        assert_eq!(
            member(&text, "program"),
            format!(
                "{{\"module\":\"MainModule\",\"paths\":[{{\"name\":\"Path_10\",\"main\":true,\
                 \"rows\":[{{\"target\":{t10},\"kind\":\"movej\",\"speed\":\"v1000\",\"zone\":\"z50\"}},\
                 {{\"target\":{t20},\"kind\":\"movel\",\"speed\":\"v500\",\"zone\":\"z10\"}},\
                 {{\"target\":{t40},\"kind\":\"movec\",\"via\":{t30},\"speed\":\"v500\",\"zone\":\"fine\"}}],\
                 \"instructions\":[{{\"at\":1,\"text\":\"WaitTime 0.5;\"}}],\
                 \"process\":{{\"template\":\"Plasma\",\"thickness_mm\":10,\
                 \"roles\":[\"approach\",\"process\",\"depart\"]}}}},\
                 {{\"name\":\"Path_20\",\"main\":false,\"rows\":[],\
                 \"calls\":[{{\"at\":0,\"path\":\"Path_10\"}}]}}],\
                 \"confs\":[{{\"target\":{t10},\"conf\":[0,-1,0,1]}}],\
                 \"speeds\":{{\"vOwn\":12.5}}}}"
            )
        );
        // The committed north-star stations were written before version 8
        // existed (one runs its code: version 7; one has no program yet:
        // version 3). Built again, each has the version and the program,
        // targets, code and robot it has in its file, byte for byte. (The
        // whole files are compared by the north-star tests, which allow for
        // the mesh rounding of other systems.)
        let files = [
            (
                crate::samples::plasmacut_01().unwrap(),
                include_str!("../../../e2e/northstar/plasmacut-01/station.ostation"),
                V_RUNS_FROM_CODE,
            ),
            (
                crate::samples::plasmacut_01_bare().unwrap(),
                include_str!("../../../e2e/northstar/plasmacut-01/bare.ostation"),
                3.0,
            ),
        ];
        for (state, file, version) in &files {
            let text = save_text(state).unwrap();
            assert_eq!(version_of(file), *version);
            for name in ["version", "program", "targets", "rapid", "robot"] {
                assert_eq!(member(&text, name), member(file, name), "{name}");
            }
        }
        // No station of an older version gains a member or a version: saved,
        // loaded and saved again it has the same bytes, and nothing version
        // 8 adds is in its program.
        for (state, version) in stations_before_v8() {
            let text = save_text(&state).unwrap();
            assert_eq!(version_of(&text), version);
            assert_eq!(save_text(&load_text(&text).unwrap()).unwrap(), text);
            let program = member(&text, "program");
            for added in [
                "\"tool\"",
                "\"extras\"",
                "\"wobj0\"",
                "\"comment\"",
                "\"after\"",
                "\"kind\":\"trap\"",
                "\"local\"",
                "\"locals\"",
                "\"error\"",
                "\"backward\"",
                "\"undo\"",
                "\"speed_rest\"",
                "\"doc\"",
            ] {
                assert!(!program.contains(added), "{added} in {program}");
            }
            let doc = jsonio::parse(&text).unwrap();
            assert!(
                doc.get("program").and_then(|p| p.get("main")).is_none(),
                "{program}"
            );
        }
        // The check can fail: one new field, and the station is no longer
        // one of an older version.
        let mut state = v4_station();
        state.program.paths[0].rows[0].wobj0 = true;
        let changed = save_text(&state).unwrap();
        assert_eq!(version_of(&changed), V_LOSSLESS);
        assert_ne!(member(&changed, "program"), member(&text, "program"));
    }

    /// The demo station with a program that holds everything version 8
    /// adds.
    fn lossless_station() -> AppState {
        let mut state = v4_station();
        state
            .set_robot_tool(Some(robot::ToolDef::default()))
            .unwrap();
        let t10 = state.target_by_name("Target_10").unwrap();
        let t20 = state.target_by_name("Target_20").unwrap();
        let wobj = state.object_by_name("wobj_plate").unwrap();
        // The arc's two targets in no work object, where they are.
        for name in ["Target_30", "Target_40"] {
            let id = state.target_by_name(name).unwrap();
            let world = state.station.target_world_pose(id).unwrap();
            state.station.set_target_frame(id, None, world).unwrap();
        }
        state.program.speeds.insert(
            "vCut".to_owned(),
            SpeedDef {
                tcp_tenths: 400,
                rest: Some([300.0, 2500.5, 800.0]),
            },
        );
        let path = &mut state.program.paths[0];
        path.process = None;
        path.rows[0].extras = vec![
            MoveExtra {
                after: 0,
                after_wobj: false,
                text: "\\Conc".to_owned(),
            },
            MoveExtra {
                after: 4,
                after_wobj: true,
                text: "\\TLoad:=load0".to_owned(),
            },
        ];
        path.rows[1].tool = Some("tGun".to_owned());
        path.rows[1].speed = "vCut".to_owned();
        path.rows[1].comment = Some("! across".to_owned());
        path.rows[2].wobj0 = true;
        path.local = true;
        path.locals = vec!["VAR num nTries := 0;".to_owned()];
        path.error = Some(Handler {
            errors: vec!["ERR_WAIT_MAXTIME".to_owned()],
            steps: vec![
                "IF nTries < 2 THEN\n    nTries := nTries + 1;\n    RETRY;\nENDIF".to_owned(),
                "RAISE;".to_owned(),
            ],
        });
        path.backward = Some(Vec::new());
        path.undo = Some(vec!["Reset doTorch;".to_owned()]);
        // A call after the instruction at its place.
        let mut steps = path.steps();
        steps.insert(2, program::PathStep::Call("Path_20".to_owned()));
        path.set_steps(steps);
        state.program.paths[1].calls.clear();
        let mut trap = ProgramPath::new("trSensor");
        trap.kind = PathKind::Trap;
        trap.instructions.push(PathInstruction {
            at: 0,
            text: "nSeen := nSeen + 1;".to_owned(),
        });
        state.program.paths.push(trap);
        let mut main = ProgramPath::main();
        main.set_steps(vec![
            program::PathStep::Instr("CONNECT intSensor WITH trSensor;".to_owned()),
            program::PathStep::Call("Path_10".to_owned()),
            program::PathStep::Instr("IDelete intSensor;".to_owned()),
        ]);
        state.program.main = MainDef::Explicit(Box::new(main));
        state.program.doc.attributes = vec!["NOSTEPIN".to_owned()];
        state.program.doc.tail = "! the end".to_owned();
        state.program.doc.layout = vec![
            LayoutItem::Code("VAR intnum intSensor;".to_owned()),
            LayoutItem::Code("! seen so far\nVAR num nSeen := 0;".to_owned()),
            LayoutItem::Code(
                "PERS tooldata tGun := [TRUE, [[0, 0, 200], [1, 0, 0, 0]], [2, [0, 0, 80], [1, 0, 0, 0], 0, 0, 0]];"
                    .to_owned(),
            ),
            LayoutItem::Tool,
            LayoutItem::Speed("vCut".to_owned()),
            LayoutItem::WorkObject(wobj),
            LayoutItem::Target(t20),
            LayoutItem::Target(t10),
            LayoutItem::Path("trSensor".to_owned()),
            LayoutItem::Main,
            LayoutItem::Path("Path_10".to_owned()),
        ];
        program::remember(
            &state.station,
            state.robot.as_ref(),
            &mut state.program,
            vec![
                (
                    DeclKey::Target(t20),
                    "PERS robtarget Target_20:=[[250,150,0],[0,1,0,0],[0,0,0,0],[7,9E9,9E9,9E9,9E9,9E9]];"
                        .to_owned(),
                    "! the far corner".to_owned(),
                ),
                (
                    DeclKey::Target(t10),
                    "CONST robtarget Target_10:=[[50,50,0],[0,1,0,0],[0,-1,0,1],[9E9,9E9,9E9,9E9,9E9,9E9]];"
                        .to_owned(),
                    String::new(),
                ),
                (
                    DeclKey::WorkObject(wobj),
                    "PERS wobjdata wobj_plate:=[FALSE,TRUE,\"\",[[1450,-100,730],[1,0,0,0]],[[0,0,0],[1,0,0,0]]];"
                        .to_owned(),
                    String::new(),
                ),
                (
                    DeclKey::Speed("vCut".to_owned()),
                    "CONST speeddata vCut:=[40,300,2500.5,800];".to_owned(),
                    String::new(),
                ),
                (
                    DeclKey::Tool,
                    "PERS tooldata tTool:=[TRUE,[[0,0,300],[1,0,0,0]],[3,[0,0,120],[1,0,0,0],0,0,0]];"
                        .to_owned(),
                    String::new(),
                ),
            ],
        )
        .unwrap();
        state
    }

    /// The RAPID a station's program writes.
    fn rapid_of(state: &AppState) -> String {
        program::generate_source(&state.station, state.robot.as_ref(), &state.program).unwrap()
    }

    #[test]
    fn lossless_fields_round_trip_and_take_the_new_version() {
        let state = lossless_station();
        assert!(state.program.uses_lossless_fields());
        let text = save_text(&state).unwrap();
        // The version allocated for them, the highest this build writes: an
        // older build refuses the file instead of dropping what it holds.
        assert_eq!(version_of(&text), V_LOSSLESS);
        assert_eq!(V_LOSSLESS, 8.0);
        assert!(version_of(&text) > V_RUNS_FROM_CODE);
        // Loaded: the same program, field for field, and the same RAPID.
        let loaded = load_text(&text).unwrap();
        assert_eq!(loaded.program, state.program);
        let rapid = rapid_of(&state);
        assert_eq!(rapid_of(&loaded), rapid);
        // The module is what the model says: the layout's order, the
        // declarations as the code wrote them, the sections, the trap.
        for part in [
            "MODULE MainModule(NOSTEPIN)\n    VAR intnum intSensor;\n    ! seen so far\n    VAR num nSeen := 0;\n",
            "    ! the far corner\n    PERS robtarget Target_20:=[[250,150,0],",
            "    CONST speeddata vCut:=[40,300,2500.5,800];\n",
            "\n    TRAP trSensor\n        nSeen := nSeen + 1;\n    ENDTRAP\n",
            "        CONNECT intSensor WITH trSensor;\n        Path_10;\n        IDelete intSensor;\n",
            "\n    LOCAL PROC Path_10()\n        VAR num nTries := 0;\n        MoveJ \\Conc, Target_10, v1000, z50, tTool \\WObj:=wobj_plate \\TLoad:=load0;\n        WaitTime 0.5;\n        Path_20;\n        MoveL Target_20, vCut, z10, tGun \\WObj:=wobj_plate; ! across\n",
            "        MoveC Target_30, Target_40, v500, fine, tTool \\WObj:=wobj0;\n    BACKWARD\n    ERROR (ERR_WAIT_MAXTIME)\n        IF nTries < 2 THEN\n",
            "    UNDO\n        Reset doTorch;\n    ENDPROC\n",
            "    ! the end\nENDMODULE\n",
        ] {
            assert!(rapid.contains(part), "{part:?} not in:\n{rapid}");
        }
        let built = program::build_source(rapid, "6.10.01").unwrap();
        assert!(
            built.is_clean(),
            "{:#?}\n{}",
            built.diagnostics,
            built.source
        );
        // Save, load, save: the same bytes.
        assert_eq!(save_text(&loaded).unwrap(), text);

        // Each thing version 8 adds needs it by itself, and comes back.
        type Change = fn(&mut AppState);
        let alone: [(&str, Change); 17] = [
            ("a move's tool", |s| {
                s.program.paths[0].rows[0].tool = Some("tool0".to_owned());
            }),
            ("a move's optional argument", |s| {
                s.program.paths[0].rows[0].extras.push(MoveExtra {
                    after: 2,
                    after_wobj: false,
                    text: "\\V:=900".to_owned(),
                });
            }),
            ("a move's comment", |s| {
                s.program.paths[0].rows[0].comment = Some("! in".to_owned());
            }),
            ("a call after an instruction", |s| {
                s.program.paths[0].calls.push(PathCall {
                    at: 1,
                    path: "Path_20".to_owned(),
                    after: 1,
                });
                s.program.paths[1].calls.clear();
            }),
            ("a trap", |s| s.program.paths[1].kind = PathKind::Trap),
            ("a local path", |s| s.program.paths[0].local = true),
            ("routine data", |s| {
                s.program.paths[0].locals.push("VAR num n;".to_owned());
            }),
            ("an error handler", |s| {
                s.program.paths[0].error = Some(Handler::default());
            }),
            ("a backward section", |s| {
                s.program.paths[0].backward = Some(vec!["WaitTime 0.1;".to_owned()]);
            }),
            ("an undo section", |s| {
                s.program.paths[0].undo = Some(Vec::new());
            }),
            ("a speed's other values", |s| {
                if let Some(speed) = s.program.speeds.get_mut("vOwn") {
                    speed.rest = Some([1.0, 2.0, 3.0]);
                }
            }),
            ("a main as written", |s| s.program.make_main_explicit()),
            ("no main", |s| s.program.main = MainDef::Absent),
            ("module attributes", |s| {
                s.program.doc.attributes.push("SYSMODULE".to_owned());
            }),
            ("a layout", |s| s.program.doc.layout.push(LayoutItem::Main)),
            ("a closing comment", |s| {
                s.program.doc.tail = "! end".to_owned();
            }),
            ("a remembered declaration", |s| {
                let id = s.target_by_name("Target_30").unwrap();
                program::remember(
                    &s.station,
                    s.robot.as_ref(),
                    &mut s.program,
                    vec![(
                        DeclKey::Target(id),
                        "CONST robtarget Target_30:=[[1,2,3],[1,0,0,0],[0,0,0,0],[9E9,9E9,9E9,9E9,9E9,9E9]];"
                            .to_owned(),
                        String::new(),
                    )],
                )
                .unwrap();
            }),
        ];
        for (what, change) in alone {
            let mut state = v4_station();
            let before = save_text(&state).unwrap();
            change(&mut state);
            let text = save_text(&state).unwrap();
            assert_eq!(version_of(&text), V_LOSSLESS, "{what}");
            assert_ne!(text, before, "{what}");
            let loaded = load_text(&text).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(loaded.program, state.program, "{what}");
            assert_eq!(save_text(&loaded).unwrap(), text, "{what}");
        }
        // An explicit wobj0 on a move to a target in no work object.
        let mut state = lossless_station();
        state.program.main = MainDef::Generated;
        let loaded = load_text(&save_text(&state).unwrap()).unwrap();
        assert!(loaded.program.paths[0].rows[2].wobj0);
        assert_eq!(loaded.program.main, MainDef::Generated);
    }

    #[test]
    fn lossless_files_are_read_with_care() {
        let state = lossless_station();
        let text = save_text(&state).unwrap();
        // Text the file carries is kept with LF line ends, wherever it came
        // from.
        let crlf = text
            .replacen(
                "\"tail\":\"! the end\"",
                "\"tail\":\"! the end\\r\\n! really\"",
                1,
            )
            .replacen("! seen so far\\nVAR", "! seen so far\\r\\nVAR", 1)
            .replacen(
                "\"locals\":[\"VAR num nTries := 0;\"]",
                "\"locals\":[\"VAR num nTries := 0;\\r\"]",
                1,
            )
            // An instruction of a path and one of main: the statements a
            // file has always held are carried the same way in a version 8
            // file.
            .replacen(
                "\"text\":\"WaitTime 0.5;\"",
                "\"text\":\"IF nTries > 0 THEN\\r\\n    WaitTime 0.5;\\r\\nENDIF\"",
                1,
            )
            .replacen(
                "\"text\":\"IDelete intSensor;\"",
                "\"text\":\"IDelete intSensor;\\r\"",
                1,
            );
        assert_eq!(
            crlf.matches("\\r").count(),
            6,
            "the fixture has the five texts"
        );
        let loaded = load_text(&crlf).unwrap();
        let doc = &loaded.program.doc;
        assert_eq!(doc.tail, "! the end\n! really");
        assert_eq!(
            doc.layout[1],
            LayoutItem::Code("! seen so far\nVAR num nSeen := 0;".to_owned())
        );
        assert_eq!(loaded.program.paths[0].locals, ["VAR num nTries := 0;\n"]);
        assert_eq!(
            loaded.program.paths[0].instructions[0].text,
            "IF nTries > 0 THEN\n    WaitTime 0.5;\nENDIF"
        );
        assert_eq!(
            loaded
                .program
                .explicit_main()
                .map(|m| m.instructions[1].text.as_str()),
            Some("IDelete intSensor;\n")
        );
        let rapid = rapid_of(&loaded);
        assert!(!rapid.contains('\r'));
        assert!(
            rapid.contains(
                "        IF nTries > 0 THEN\n            WaitTime 0.5;\n        ENDIF\n        Path_20;\n"
            ),
            "{rapid}"
        );
        // Saved again the file holds no CR, and stays as it is from then on.
        let saved = save_text(&loaded).unwrap();
        assert!(!saved.contains("\\r"), "{saved}");
        assert_eq!(save_text(&load_text(&saved).unwrap()).unwrap(), saved);
        // A file older than version 8 keeps its instruction text as it has
        // it, and so its bytes; the RAPID written from it has LF line ends
        // all the same.
        let old = save_text(&v4_station()).unwrap();
        let old_crlf = old.replacen(
            "\"text\":\"WaitTime 0.5;\"",
            "\"text\":\"IF TRUE THEN\\r\\n    WaitTime 0.5;\\r\\nENDIF\"",
            1,
        );
        assert_ne!(old_crlf, old);
        assert_eq!(version_of(&old_crlf), V4);
        let loaded = load_text(&old_crlf).unwrap();
        assert_eq!(
            loaded.program.paths[0].instructions[0].text,
            "IF TRUE THEN\r\n    WaitTime 0.5;\r\nENDIF"
        );
        assert_eq!(save_text(&loaded).unwrap(), old_crlf);
        let rapid = rapid_of(&loaded);
        assert!(!rapid.contains('\r'));
        assert!(
            rapid.contains("        IF TRUE THEN\n            WaitTime 0.5;\n        ENDIF\n"),
            "{rapid}"
        );
        // What a file says wrongly is refused with its place named.
        let refused = |from: &str, to: &str| {
            let bad = text.replacen(from, to, 1);
            assert_ne!(bad, text, "the fixture holds {from}");
            match load_text(&bad) {
                Err(e) => e.to_string(),
                Ok(_) => panic!("{to} must be refused"),
            }
        };
        let err = refused("\"item\":\"main\"", "\"item\":\"mane\"");
        assert!(
            err.contains("program.doc.layout[9].item is unknown (\"mane\")"),
            "{err}"
        );
        let err = refused("\"kind\":\"trap\"", "\"kind\":\"func\"");
        assert!(err.contains("program.paths[2].kind is \"func\""), "{err}");
        assert!(err.contains("\"proc\" or \"trap\""), "{err}");
        let err = refused(
            "\"main\":{\"name\":\"main\"",
            "\"main\":7,\"was\":{\"name\":\"main\"",
        );
        assert!(
            err.contains("program.main is neither a path nor \"absent\""),
            "{err}"
        );
        let err = refused("\"speed_rest\":{\"vCut\"", "\"speed_rest\":{\"vNone\"");
        assert!(err.contains("program.speed_rest member \"vNone\""), "{err}");
        assert!(err.contains("program.speeds does not hold"), "{err}");
        let err = refused(
            "\"speed_rest\":{\"vCut\":[300,",
            "\"speed_rest\":{\"vCut\":[\"x\",",
        );
        assert!(err.contains("is not three numbers"), "{err}");
        let t20 = state.target_by_name("Target_20").unwrap().0;
        let err = refused(
            &format!("\"item\":\"target\",\"target\":{t20}}}"),
            "\"item\":\"target\",\"target\":987654}",
        );
        assert!(
            err.contains("program.doc.layout[6].target references a missing target (987654)"),
            "{err}"
        );
        let err = refused("\"comment\":\"! across\"", "\"comment\":5");
        assert!(
            err.contains("program.paths[0].rows[1].comment is not a text"),
            "{err}"
        );
        // A target that is gone since: its layout item and its remembered
        // declaration are not written, the rest is.
        let mut gone = lossless_station();
        let t20 = gone.target_by_name("Target_20").unwrap();
        gone.delete_targets(&[t20], true).unwrap();
        let text = save_text(&gone).unwrap();
        assert!(!text.contains("Target_20"), "{text}");
        let loaded = load_text(&text).unwrap();
        assert_eq!(loaded.program.doc.layout.len(), 10);
        assert_eq!(loaded.program.doc.remembered.len(), 4);
        // The same bytes from the first load on (a load numbers the targets
        // without the gap the deleted one left).
        let again = save_text(&loaded).unwrap();
        assert_eq!(save_text(&load_text(&again).unwrap()).unwrap(), again);
        // A doc that holds nothing but things that are gone writes nothing,
        // and such a station keeps the version its other content needs.
        let mut stale = v4_station();
        stale.program.doc.layout = vec![
            LayoutItem::Target(TargetId(u64::MAX)),
            LayoutItem::WorkObject(ObjectId(u64::MAX)),
        ];
        let text = save_text(&stale).unwrap();
        assert_eq!(text, save_text(&v4_station()).unwrap());
    }
}
