//! The collision check: the robot's links, its tool and the station's
//! parts, fixtures and obstacles, along the last run or at one pose.
//!
//! This module is the app's adapter over `kine::collide`, where the
//! geometry and the arithmetic live: it builds a [`CollisionScene`] from
//! the station (the robot's shell pieces, the tool's pieces, every visible
//! part as its exact triangles), applies the user's collision settings to
//! the scene's matrix, checks a run in chunks on every core and names the
//! bodies of each event the way the station names its objects.
//!
//! What is checked, and what that means:
//!
//! - The robot's base and links are the drawn shells
//!   ([`station_model::robots::shell_pieces`], one convex piece per
//!   primitive) and the tool is the drawn tool ([`ToolDef::pieces`]): a
//!   collision means "the drawn shapes touch", not the real robot. The
//!   shapes are OpenStation's approximations, not ABB CAD.
//! - The tool's last `tip_clearance_mm` (5 mm by default) before the TCP
//!   is left out, as the TCP itself works on (or just above) the part.
//! - Without a mounted tool ([`tool_body`], the one place that decides
//!   it): a station's robot has no tool body, since its TCP is then the
//!   flange and its targets put the flange on the parts; its base and
//!   links are checked, nothing beyond the flange, and link 6's last
//!   `tip_clearance_mm` before the flange's face (where the TCP is) is left
//!   out as a tool's tip is (a tip clearance that leaves none of link 6 is
//!   refused, never answered "clear"). An opened backup's
//!   robot gets a thin stub of 50 mm out of the flange, since its moves
//!   name `tooldata` the check does not read.
//! - Between two samples of the run the joints move in a straight line in
//!   joint space, which is what playback shows; contact times are exact
//!   for that motion and never late (`kine::collide::sweep`).
//! - Hidden objects are not checked, nor objects that move with the arm
//!   (under one of its links or its tool in the station tree). Objects
//!   under the robot's base stand still during a run and are checked.
//! - A backup is checked the same way: the robot where the station places
//!   it and the station's mounted tool (none when a backup opens: the
//!   stub), not the `tooldata` each RAPID move names.
//!
//! The engine's `collision.check` and `collision.matrix` (`api`) run
//! through this module, and the window's check runs the same command.
//! Every station run is checked by itself (`simulate collisions=`); the
//! window tints the bodies in contact at the time playback shows
//! ([`active_at`]) and, with the live highlight on, where the robot stands
//! ([`LiveCheck`], on a worker thread and a kept scene).
//!
//! For the full story: docs/decisions.md, packages M3-b3, M3-b4a, M3-b4b
//! and M3-b4c.

use crate::hook::AppAutomation;
use crate::i18n::{WorkText as W, tw};
use crate::jobs::{self, Progress};
use crate::state::AppState;
use glam::{DVec3, Vec3};
use kine::collide::{
    BodyKey, CollisionScene, ConvexPolytope, MovingBody, Sample, StaticBody, SweepOptions, TriMesh,
    chunk_ranges, merge_chunks,
};
use kine::model::RobotModel;
use station_model::mesh::Mesh;
use station_model::robots::{self, RobotDescription};
use station_model::scene::{ObjectId, ObjectKind, Pose, Station};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;
use virtual_controller::exec::TrajSample;

/// How much of the tool before its TCP is left out of the check (mm),
/// unless the caller says otherwise. OpenStation's choice (the old check's
/// value, kept).
pub const DEFAULT_TIP_CLEARANCE_MM: f64 = 5.0;

/// How far out of the flange the stub that stands for a missing tool
/// reaches (mm). OpenStation's choice (the old check's value, kept).
pub const TOOL0_STUB_MM: f64 = 50.0;

// ASSUMPTION: the stub's radius and its number of sides are OpenStation's
// choices: the old check modelled the stub as a line; a thin prism keeps
// it a solid the narrow phase can take. Logged with the collision
// assumptions in docs/decisions.md, package M3-b3.
/// The stub's radius (mm).
const TOOL0_STUB_RADIUS_MM: f32 = 1.0;
/// The stub's sides.
const TOOL0_STUB_SEGMENTS: u32 = 8;

/// Chunks of a run per core: enough that a core whose chunk is quick
/// takes another, few enough that joining them costs nothing.
const CHUNKS_PER_CORE: usize = 4;

/// The user's part of the collision settings, saved with the station:
/// pairs turned on or off over the default matrix, and the clearance a
/// check reports near misses at. One undo step swaps the whole value
/// ([`crate::journal::Step::CollisionMatrix`]).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CollisionSettings {
    /// Pairs the user turned on (`true`) or off (`false`), applied in
    /// order over the scene's default matrix.
    pub overrides: Vec<(BodyKey, BodyKey, bool)>,
    /// Pairs closer than this (mm) are reported as near misses; 0 reports
    /// contacts only.
    pub clearance_mm: f64,
}

/// How a check is made.
#[derive(Debug, Clone, PartialEq)]
pub struct CollisionOptions {
    /// Pairs closer than this (mm) are reported as near misses; 0 reports
    /// contacts only.
    pub clearance_mm: f64,
    /// How much of the tool before its TCP is left out (mm).
    pub tip_clearance_mm: f64,
    /// Only pairs with at least one of these bodies; `None`: every pair.
    pub bodies: Option<Vec<BodyKey>>,
}

impl Default for CollisionOptions {
    fn default() -> Self {
        Self {
            clearance_mm: 0.0,
            tip_clearance_mm: DEFAULT_TIP_CLEARANCE_MM,
            bodies: None,
        }
    }
}

impl CollisionOptions {
    /// The options a check takes from the station's settings: their
    /// clearance, the default tip clearance, every pair.
    #[must_use]
    pub fn from_settings(settings: &CollisionSettings) -> Self {
        Self {
            clearance_mm: settings.clearance_mm,
            ..Self::default()
        }
    }
}

/// One stretch during which two bodies touch (or, with a clearance, come
/// closer than it).
#[derive(Debug, Clone, PartialEq)]
pub struct CollisionEvent {
    /// When the stretch begins (s of robot time): the contact time, or with
    /// a clearance the time the pair comes within it. Never later than the
    /// true time unless [`Self::approximate`].
    pub t: f64,
    /// When the bodies first touch inside the stretch (s); `None` for a
    /// near miss.
    pub t_contact: Option<f64>,
    /// When the pair is clear again (s); `None` while it lasts to the end
    /// of the run.
    pub t_exit: Option<f64>,
    /// The first body's name (the robot's bodies come first).
    pub a: String,
    /// The second body's name.
    pub b: String,
    /// The first body in the matrix's terms.
    pub a_key: BodyKey,
    /// The second body in the matrix's terms.
    pub b_key: BodyKey,
    /// The station object of the first body; `None` for the stub that
    /// stands for a missing tool.
    pub a_id: Option<ObjectId>,
    /// The station object of the second body.
    pub b_id: Option<ObjectId>,
    /// Where (world, mm): at the contact, between the nearest points.
    pub point: DVec3,
    /// The bodies touch (`false`: a near miss within the clearance).
    pub contact: bool,
    /// The smallest distance seen (mm), sampled; 0 when they overlap.
    pub min_distance: f64,
    /// The pair already touches at the run's first position.
    pub starts_in_contact: bool,
    /// The time rests on sampling inside an interval, not on the proof:
    /// it may be late.
    pub approximate: bool,
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CollisionReport {
    /// Positions of the run checked (its samples; every interval between
    /// two of them is checked, not only the positions).
    pub samples: usize,
    /// The events by time: at most the earliest 200.
    pub events: Vec<CollisionEvent>,
    /// There were more events than the list keeps.
    pub truncated: bool,
    /// The check was cancelled: the list covers the run up to where it
    /// stopped.
    pub stopped: bool,
    /// Intervals of a pair that were sampled rather than proven (their
    /// events are approximate; a very short touch there may be missed).
    pub ca_fallbacks: u64,
    /// Intervals that could not be checked (a sample that is not a number).
    pub invalid_intervals: usize,
    /// The clearance the check used (mm).
    pub clearance_mm: f64,
    /// An opened backup's robot has no tool mounted: the 50 mm stub stood
    /// for one ([`ToolBody::Stub`]).
    pub tool_stub: bool,
    /// A station's robot has no tool mounted: nothing beyond the flange
    /// was checked ([`ToolBody::Absent`]).
    pub no_tool_body: bool,
    /// With [`Self::no_tool_body`]: how much of link 6 before the flange's
    /// face was left out; `None` when link 6 was checked whole.
    pub flange_cut: Option<FlangeCut>,
    /// The run checked ([`crate::program::Simulation::run_id`]); `None`
    /// for a trajectory that is not a run of the window.
    pub run: Option<u64>,
    /// How long the check took (s of wall-clock time).
    pub elapsed_s: f64,
}

impl CollisionReport {
    /// Events where the bodies touch (not near misses).
    #[must_use]
    pub fn contacts(&self) -> usize {
        self.events.iter().filter(|e| e.contact).count()
    }
}

/// A pair in contact at one pose, with its bodies named.
#[derive(Debug, Clone, PartialEq)]
pub struct PairHitNamed {
    /// The first body's name.
    pub a: String,
    /// The second body's name.
    pub b: String,
    /// The first body in the matrix's terms.
    pub a_key: BodyKey,
    /// The second body in the matrix's terms.
    pub b_key: BodyKey,
    /// The first body's station object.
    pub a_id: Option<ObjectId>,
    /// The second body's station object.
    pub b_id: Option<ObjectId>,
    /// The distance (mm), never above the true one; 0 when they overlap.
    pub distance: f64,
    /// Where (world, mm).
    pub point: DVec3,
}

/// How much of link 6 a check of a station's robot without a tool left
/// out before the flange's face, which holds the TCP there
/// ([`ToolBody::Absent`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlangeCut {
    /// The tip clearance left out before the flange's face (mm).
    pub tip_mm: f64,
    /// Link 6's convex pieces.
    pub pieces: usize,
    /// Of them, those that lay wholly within the tip clearance and so were
    /// left out whole (never all: such a check is refused).
    pub pieces_left_out: usize,
}

/// What the check takes for the robot's tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolBody {
    /// A tool is mounted: its drawn pieces
    /// ([`crate::robot::ToolDef::pieces`]).
    Mounted,
    /// No tool is mounted on an opened backup's robot: its moves name
    /// `tooldata` the check does not read, so a thin 50 mm stub on the
    /// flange stands for the tool ([`tool0_stub_pieces`]).
    Stub,
    /// No tool is mounted on a station's robot: the TCP is the flange
    /// (`tool0`), so there is no tool body and no name for one; the base
    /// and the links are checked, nothing beyond the flange, and link 6's
    /// last tip clearance before the flange's face is left out (the face
    /// works on the part there, as a tool's tip would).
    Absent,
}

/// Why a station's robot without a tool has no tool body, for refusals
/// that name the tool (`bodies=tool`, `tool0`): never "clear" for a body
/// that is not there.
pub const NO_TOOL_BODY: &str = "no tool is mounted on the station's robot, so the collision check \
                                has no tool body (the TCP is the flange): its base and links are \
                                checked, nothing beyond the flange; mount a tool in the Robot \
                                tab's Tool section to check one";

/// The one place that decides what stands for the robot's tool in every
/// check (of a run, of a pose, the live highlight, the check after a run,
/// the bodies a command can name and the matrix editor's rows): a mounted
/// tool is itself; without one, an opened backup (`state.cell`) gets the
/// stub and a station gets nothing. `None` without a robot. For the full
/// story: docs/decisions.md, package M3-b4c.
#[must_use]
pub fn tool_body(state: &AppState) -> Option<ToolBody> {
    let robot = state.robot.as_ref()?;
    Some(if robot.tool.is_some() {
        ToolBody::Mounted
    } else if state.cell.is_some() {
        ToolBody::Stub
    } else {
        ToolBody::Absent
    })
}

/// The stub that stands for a missing tool in an opened backup, in the
/// flange frame: a thin prism along the flange's Z out to
/// [`TOOL0_STUB_MM`] less the tip clearance; nothing when the clearance
/// takes it all.
#[must_use]
pub fn tool0_stub_pieces(tip_clearance_mm: f64) -> Vec<Mesh> {
    let tip = if tip_clearance_mm.is_finite() {
        tip_clearance_mm.max(0.0)
    } else {
        0.0
    };
    let len = TOOL0_STUB_MM - tip;
    // A shorter stub would be a sliver (`capped_cylinder` makes a
    // zero-length axis 1 mm long).
    if len < 1e-3 {
        return Vec::new();
    }
    #[allow(clippy::cast_possible_truncation, reason = "at most 50 mm")]
    let top = Vec3::new(0.0, 0.0, len as f32);
    vec![Mesh::capped_cylinder(
        Vec3::ZERO,
        top,
        TOOL0_STUB_RADIUS_MM,
        TOOL0_STUB_RADIUS_MM,
        TOOL0_STUB_SEGMENTS,
    )]
}

/// The name and station object of a body of the robot or the station.
#[derive(Debug, Clone, PartialEq)]
struct BodyName {
    name: String,
    object: Option<ObjectId>,
}

/// Everything a scene is built from, gathered from the station on the
/// window's thread (cheap: the meshes are shared, not copied), so that
/// building the scene and checking can run on another thread.
#[derive(Debug, Clone)]
struct Prepared {
    model: RobotModel,
    description: &'static RobotDescription,
    base_world: Pose,
    /// The tool's pieces in the flange frame (none for
    /// [`ToolBody::Absent`]).
    tool: Vec<Mesh>,
    tool_body: ToolBody,
    /// With [`ToolBody::Absent`] the flange carries the TCP: how much of
    /// link 6 before the flange's face is left out (the tip clearance), as
    /// a tool's tip is, and link 6's pieces so cut (never none: such a
    /// check is refused); `None` leaves link 6 whole.
    flange_cut: Option<(FlangeCut, Vec<ConvexPolytope>)>,
    statics: Vec<(BodyKey, Arc<Mesh>, Pose)>,
    names: BTreeMap<BodyKey, BodyName>,
    overrides: Vec<(BodyKey, BodyKey, bool)>,
    bodies: Option<Vec<BodyKey>>,
}

/// What of a convex piece of link 6 (at the zero pose, in the base frame)
/// lies at least `tip_mm` before the flange's face, the plane through the
/// flange frame's origin across its Z: with `tool0` that origin is the TCP,
/// and what lies within the tip clearance of it is left out as a tool's
/// tip is. The piece cut by that plane (its kept vertices and the points
/// where the segments between a kept and a cut vertex cross the plane:
/// their hull is the cut hull); `None` when nothing is left.
fn cut_before_flange(
    piece: &ConvexPolytope,
    model: &RobotModel,
    tip_mm: f64,
) -> Option<ConvexPolytope> {
    let origin = model.flange_zero.transform_point(DVec3::ZERO);
    let axis = (model.flange_zero.transform_point(DVec3::Z) - origin).normalize_or_zero();
    // Above 0: within the tip clearance of the face, or beyond it.
    let height = |v: DVec3| (v - origin).dot(axis) + tip_mm;
    let vertices = piece.vertices();
    let (kept, cut): (Vec<DVec3>, Vec<DVec3>) =
        vertices.iter().copied().partition(|v| height(*v) <= 0.0);
    if cut.is_empty() || kept.is_empty() {
        // Whole, or nothing left.
        return ConvexPolytope::new(kept);
    }
    let mut points = kept.clone();
    for &a in &kept {
        for &b in &cut {
            // ha <= 0 < hb: the crossing lies on the segment.
            let (ha, hb) = (height(a), height(b));
            points.push(a + (b - a) * (ha / (ha - hb)));
        }
    }
    ConvexPolytope::new(points)
}

/// Why a part, fixture or obstacle of the station is not in the scene a
/// check builds: a collision command that names it is refused rather than
/// reporting "clear" for a body that was never looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unchecked {
    /// It is hidden: hidden objects are not checked.
    Hidden,
    /// It hangs under one of the robot's links or its tool, so it moves
    /// with the arm (not a part that stays where it is).
    MovesWithArm,
    /// It has no shape to check: no mesh, a mesh without triangles, or no
    /// place in the world.
    NoShape,
}

/// What moves during a run: the robot's six links and its tool's object.
/// The base stands still, so its other children are statics like any part.
fn movers(robot: &crate::robot::RobotInstance) -> Vec<ObjectId> {
    let mut movers: Vec<ObjectId> = robot.links.to_vec();
    movers.extend(robot.tool_object);
    movers
}

/// Whether the scene holds the station object `o` (a part, fixture or
/// obstacle), and why not: the one rule [`Prepared::gather`] and
/// [`bodies`] share.
fn unchecked(
    station: &Station,
    o: &station_model::scene::StationObject,
    movers: &[ObjectId],
) -> Option<Unchecked> {
    if !o.display.visible {
        return Some(Unchecked::Hidden);
    }
    // ASSUMPTION (OpenStation's choice, docs/decisions.md, package M3-b3):
    // what hangs under a link or the tool moves with the arm, so it is not
    // a part that stays where it is; it is left out rather than checked
    // where it stood when the check began.
    if moves_with(station, o.id, movers) {
        return Some(Unchecked::MovesWithArm);
    }
    let has_triangles = o
        .mesh
        .and_then(|m| station.mesh(m))
        .is_some_and(|m| m.triangle_count() > 0);
    if !has_triangles || station.world_pose(o.id).is_none() {
        return Some(Unchecked::NoShape);
    }
    None
}

/// The object `id` is one of `movers` or its parent chain reaches one of
/// them.
fn moves_with(station: &Station, id: ObjectId, movers: &[ObjectId]) -> bool {
    let mut cursor = Some(id);
    // A parent chain is at most as long as the object list (no cycles).
    for _ in 0..=station.objects().len() {
        match cursor {
            None => return false,
            Some(p) if movers.contains(&p) => return true,
            Some(p) => cursor = station.object(p).and_then(|o| o.parent),
        }
    }
    false
}

/// The name and object of every body the scene of `state` can hold.
fn body_names(state: &AppState) -> BTreeMap<BodyKey, BodyName> {
    let station = &state.station;
    let named = |id: ObjectId| BodyName {
        name: station
            .object(id)
            .map_or_else(|| format!("object {}", id.0), |o| o.name.clone()),
        object: Some(id),
    };
    let mut names = BTreeMap::new();
    if let Some(robot) = &state.robot {
        names.insert(BodyKey::Link(0), named(robot.base));
        for (k, id) in (1_u8..).zip(robot.links) {
            names.insert(BodyKey::Link(k), named(id));
        }
        // A station's robot without a tool has no tool body to name.
        if tool_body(state) != Some(ToolBody::Absent) {
            let tool = match robot.tool_object {
                Some(id) => named(id),
                None => BodyName {
                    name: robot.tool_name().to_owned(),
                    object: None,
                },
            };
            names.insert(BodyKey::Tool, tool);
        }
    }
    for o in station.objects() {
        if matches!(
            o.kind,
            ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle
        ) {
            names.insert(BodyKey::Object(o.id.0), named(o.id));
        }
    }
    names
}

impl Prepared {
    fn gather(state: &AppState, opts: &CollisionOptions) -> Result<Self, String> {
        let station = &state.station;
        let robot = state
            .robot
            .as_ref()
            .ok_or_else(|| "there is no robot to check: add one to the station first".to_owned())?;
        let base_world = station.world_pose(robot.base).ok_or_else(|| {
            "the robot's base is missing from the station: open the station again".to_owned()
        })?;
        if opts.bodies.as_ref().is_some_and(Vec::is_empty) {
            // An empty list would turn every pair off and read as "clear".
            return Err(
                "no bodies to check: name at least one, or leave the list out to check every pair"
                    .to_owned(),
            );
        }
        let tool_body = tool_body(state).unwrap_or(ToolBody::Absent);
        let tool = match (&robot.tool, tool_body) {
            (Some(t), _) => t.pieces(opts.tip_clearance_mm),
            (None, ToolBody::Stub) => tool0_stub_pieces(opts.tip_clearance_mm),
            (None, _) => Vec::new(),
        };
        let movers = movers(robot);
        let statics: Vec<(BodyKey, Arc<Mesh>, Pose)> = station
            .objects()
            .iter()
            .filter(|o| {
                matches!(
                    o.kind,
                    ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle
                ) && unchecked(station, o, &movers).is_none()
            })
            .filter_map(|o| {
                let mesh = station.mesh_arc(o.mesh?)?;
                let world = station.world_pose(o.id)?;
                Some((BodyKey::Object(o.id.0), mesh, world))
            })
            .collect();
        // A body named for the check must be in the scene: limited to bodies
        // the scene does not hold, every pair would be off and the check
        // would read as "clear" for something it never looked at. The
        // engine's resolver refuses such names first (`refs::bodies`); this
        // holds for any other caller.
        if let Some(only) = &opts.bodies {
            for key in only {
                let held = match key {
                    BodyKey::Link(k) => *k <= 6,
                    BodyKey::Tool => !tool.is_empty(),
                    BodyKey::Object(_) => statics.iter().any(|(k, ..)| k == key),
                };
                if !held {
                    let (name, _) = name_of(&body_names(state), *key);
                    return Err(match key {
                        BodyKey::Tool if tool_body == ToolBody::Absent => {
                            format!("{} names no body: {NO_TOOL_BODY}", robot.tool_name())
                        }
                        BodyKey::Tool => format!(
                            "{name} is not checked: the tip clearance leaves none of it (give a \
                             smaller tip=)"
                        ),
                        _ => format!(
                            "{name} is not in the collision check (hidden, moving with the arm, \
                             or without a shape)"
                        ),
                    });
                }
            }
        }
        // ASSUMPTION (OpenStation's choice, docs/decisions.md, package
        // M3-b4c): with `tool0` the flange's face holds the TCP and so lies
        // on the part at every target on its surface; its last tip clearance
        // is left out as a tool's tip is, else every such program would
        // report link 6 touching the part.
        let tip = opts.tip_clearance_mm;
        let flange_cut = if tool_body == ToolBody::Absent && tip.is_finite() && tip > 0.0 {
            Some(cut_link6(state, robot, tip)?)
        } else {
            None
        };
        Ok(Self {
            model: robot.model.clone(),
            description: robot.description,
            base_world,
            tool,
            tool_body,
            flange_cut,
            statics,
            names: body_names(state),
            overrides: state.collision.overrides.clone(),
            bodies: opts.bodies.clone(),
        })
    }

    /// The scene, with the user's pairs over the default matrix and, when
    /// the check is limited to some bodies, every other pair off.
    fn scene(&self) -> CollisionScene {
        let shells = robots::shell_pieces(self.description);
        let mut moving: Vec<MovingBody> = (0_u8..)
            .zip(shells.iter())
            .map(|(k, pieces)| {
                let hulls = match &self.flange_cut {
                    // The flange carries the TCP: its face's tip is left
                    // out, as a tool's is (cut once, when gathered).
                    Some((_, cut)) if k == 6 => cut.clone(),
                    _ => pieces
                        .iter()
                        .filter_map(ConvexPolytope::from_mesh)
                        .collect(),
                };
                MovingBody::link(k, hulls)
            })
            .collect();
        let tool: Vec<ConvexPolytope> = self
            .tool
            .iter()
            .filter_map(ConvexPolytope::from_mesh)
            .collect();
        if !tool.is_empty() {
            moving.push(MovingBody::tool(&self.model, &tool));
        }
        let statics = self
            .statics
            .iter()
            .filter_map(|(key, mesh, world)| {
                Some(StaticBody {
                    key: *key,
                    mesh: Arc::new(TriMesh::new(Arc::clone(mesh))?),
                    world: *world,
                })
            })
            .collect();
        let mut scene = CollisionScene::new(&self.model, self.base_world, moving, statics);
        for &(a, b, on) in &self.overrides {
            scene.matrix.set(a, b, on);
        }
        if let Some(only) = &self.bodies {
            let keys: Vec<BodyKey> = scene
                .moving()
                .iter()
                .map(|m| m.key)
                .chain(scene.statics().iter().map(|s| s.key))
                .collect();
            for (i, &a) in keys.iter().enumerate() {
                for &b in &keys[i + 1..] {
                    if !only.contains(&a) && !only.contains(&b) {
                        scene.matrix.set(a, b, false);
                    }
                }
            }
        }
        scene
    }

    fn name(&self, key: BodyKey) -> (String, Option<ObjectId>) {
        name_of(&self.names, key)
    }

    /// How much of link 6 the check leaves out, for its report.
    fn flange_cut(&self) -> Option<FlangeCut> {
        self.flange_cut.as_ref().map(|(cut, _)| *cut)
    }
}

/// Link 6's pieces cut by the tip clearance `tip_mm` before the flange's
/// face ([`cut_before_flange`]), and how much was left out.
///
/// # Errors
/// When the tip clearance leaves none of link 6: a check without it would
/// read as "clear" for a body it never looked at, so it is refused, as a
/// tool the tip clearance takes whole is.
fn cut_link6(
    state: &AppState,
    robot: &crate::robot::RobotInstance,
    tip_mm: f64,
) -> Result<(FlangeCut, Vec<ConvexPolytope>), String> {
    let shells = robots::shell_pieces(robot.description);
    let whole: Vec<ConvexPolytope> = shells[6]
        .iter()
        .filter_map(ConvexPolytope::from_mesh)
        .collect();
    let kept: Vec<ConvexPolytope> = whole
        .iter()
        .filter_map(|h| cut_before_flange(h, &robot.model, tip_mm))
        .collect();
    if kept.is_empty() {
        let (name, _) = name_of(&body_names(state), BodyKey::Link(6));
        // How far link 6 reaches behind the flange's face, for the sentence.
        let origin = robot.model.flange_zero.transform_point(DVec3::ZERO);
        let axis = (robot.model.flange_zero.transform_point(DVec3::Z) - origin).normalize_or_zero();
        let depth = whole
            .iter()
            .flat_map(|h| h.vertices().iter())
            .map(|v| (origin - *v).dot(axis))
            .fold(0.0_f64, f64::max);
        return Err(format!(
            "{name} is not checked: a tip clearance of {tip_mm} mm leaves none of it (it reaches \
             {depth:.1} mm behind the flange's face, which holds the TCP while no tool is \
             mounted): give a smaller tip="
        ));
    }
    let cut = FlangeCut {
        tip_mm,
        pieces: whole.len(),
        pieces_left_out: whole.len() - kept.len(),
    };
    Ok((cut, kept))
}

fn name_of(names: &BTreeMap<BodyKey, BodyName>, key: BodyKey) -> (String, Option<ObjectId>) {
    names.get(&key).map_or_else(
        || {
            let name = match key {
                BodyKey::Link(0) => "base".to_owned(),
                BodyKey::Link(k) => format!("link {k}"),
                BodyKey::Tool => "tool".to_owned(),
                BodyKey::Object(id) => format!("object {id}"),
            };
            (name, None)
        },
        |n| (n.name.clone(), n.object),
    )
}

/// The name and station object of a body, as reports and the matrix name
/// it (the robot's base and link objects, the tool's object or its RAPID
/// name, a part's name).
#[must_use]
pub fn body_name(state: &AppState, key: BodyKey) -> (String, Option<ObjectId>) {
    name_of(&body_names(state), key)
}

/// One body a collision command can name.
#[derive(Debug, Clone, PartialEq)]
pub struct BodyEntry {
    /// The body in the matrix's terms.
    pub key: BodyKey,
    /// Its name, as reports give it.
    pub name: String,
    /// Its station object; `None` for the stub that stands for a missing
    /// tool in an opened backup.
    pub object: Option<ObjectId>,
    /// A part, fixture or obstacle the scene does not hold, and why (the
    /// same rule as the check's); `None` for every body that is checked.
    pub unchecked: Option<Unchecked>,
}

/// Every body of the station's collision check, in the matrix's order:
/// the robot's base, links and tool (in an opened backup the stub without
/// one; a station's robot without one has no tool body), then every part,
/// fixture and obstacle (those the check leaves out marked with the
/// reason). Empty without a robot.
#[must_use]
pub fn bodies(state: &AppState) -> Vec<BodyEntry> {
    let Some(robot) = &state.robot else {
        return Vec::new();
    };
    let movers = movers(robot);
    body_names(state)
        .into_iter()
        .map(|(key, n)| BodyEntry {
            key,
            unchecked: n
                .object
                .filter(|_| !key.is_robot())
                .and_then(|id| state.station.object(id))
                .and_then(|o| unchecked(&state.station, o, &movers)),
            name: n.name,
            object: n.object,
        })
        .collect()
}

/// The matrix the robot's check starts from: its neighbours on the arm and
/// the robot pairs that touch at the all-zero pose are off (with the tool
/// as checked with the default tip clearance). Pairs of a robot body and a
/// part are never off by default.
///
/// # Errors
/// A sentence when there is no robot.
pub fn default_matrix(state: &AppState) -> Result<kine::collide::Matrix, String> {
    let mut prepared = Prepared::gather(state, &CollisionOptions::default())?;
    // The defaults are the robot's own: building the parts' shapes would
    // only cost time.
    prepared.statics.clear();
    prepared.overrides.clear();
    Ok(prepared.scene().matrix)
}

/// What a check at one pose found.
#[derive(Debug, Clone, PartialEq)]
pub struct PoseCheck {
    /// The joints checked (rad).
    pub joints: [f64; 6],
    /// The pairs in contact (or, with a clearance, closer than it).
    pub hits: Vec<PairHitNamed>,
    /// An opened backup's robot has no tool mounted: the 50 mm stub stood
    /// for one ([`ToolBody::Stub`]).
    pub tool_stub: bool,
    /// A station's robot has no tool mounted: nothing beyond the flange
    /// was checked ([`ToolBody::Absent`]).
    pub no_tool_body: bool,
    /// With [`Self::no_tool_body`]: how much of link 6 before the flange's
    /// face was left out; `None` when link 6 was checked whole.
    pub flange_cut: Option<FlangeCut>,
}

/// Check the robot where it stands now against itself and the station,
/// with the station's collision settings and `opts`.
///
/// # Errors
/// A sentence when there is no robot or `opts.bodies` is an empty list.
pub fn check_current_pose(state: &AppState, opts: &CollisionOptions) -> Result<PoseCheck, String> {
    Ok(PoseJob::for_current_pose(state, opts)?.check(None))
}

/// A check of the robot where it stands, ready to run on any thread: what
/// the station holds and the robot's joints, gathered when it was made.
/// Building the scene (every visible part's triangles) can take long for a
/// large part, so the window runs it in the background as it runs a check
/// of a run.
#[derive(Debug, Clone)]
pub struct PoseJob {
    prepared: Prepared,
    joints: [f64; 6],
    clearance_mm: f64,
}

impl PoseJob {
    /// A check of the robot's current pose against the station as it is
    /// now, with the station's collision settings and `opts`.
    ///
    /// # Errors
    /// A sentence when there is no robot or `opts.bodies` names nothing the
    /// scene holds.
    pub fn for_current_pose(state: &AppState, opts: &CollisionOptions) -> Result<Self, String> {
        Ok(Self {
            prepared: Prepared::gather(state, opts)?,
            joints: state.robot.as_ref().map_or([0.0; 6], |r| r.joints),
            clearance_mm: opts.clearance_mm,
        })
    }

    /// The clearance the check reports near misses at (mm).
    #[must_use]
    pub fn clearance_mm(&self) -> f64 {
        self.clearance_mm
    }

    /// Check: build the scene and look at the one pose. `progress`
    /// (optional) gets the phase.
    #[must_use]
    pub fn check(&self, progress: Option<&Progress>) -> PoseCheck {
        if let Some(p) = progress {
            p.set_phase(tw(W::CollisionPhasePreparing));
        }
        let scene = self.prepared.scene();
        if let Some(p) = progress {
            p.set_phase(tw(W::CollisionPhaseChecking));
        }
        let hits = scene
            .check_pose(&self.joints, self.clearance_mm)
            .into_iter()
            .map(|hit| {
                let (a, a_id) = self.prepared.name(hit.a);
                let (b, b_id) = self.prepared.name(hit.b);
                PairHitNamed {
                    a,
                    b,
                    a_key: hit.a,
                    b_key: hit.b,
                    a_id,
                    b_id,
                    distance: hit.distance,
                    point: hit.point,
                }
            })
            .collect();
        PoseCheck {
            joints: self.joints,
            hits,
            tool_stub: self.prepared.tool_body == ToolBody::Stub,
            no_tool_body: self.prepared.tool_body == ToolBody::Absent,
            flange_cut: self.prepared.flange_cut(),
        }
    }
}

/// The scene of the station as it is now, with its settings and `opts`;
/// `None` without a robot or with an empty `opts.bodies`. Parts share the station's meshes and the BVH
/// cached on each mesh; nothing else is kept between calls.
#[must_use]
pub fn scene_for(state: &AppState, opts: &CollisionOptions) -> Option<CollisionScene> {
    Prepared::gather(state, opts).ok().map(|p| p.scene())
}

/// The pairs in contact at the joint vector `q` (rad) in `scene` (built by
/// [`scene_for`] from `state`), with their bodies named.
#[must_use]
pub fn check_pose(
    scene: &CollisionScene,
    state: &AppState,
    q: &[f64; 6],
    clearance_mm: f64,
) -> Vec<PairHitNamed> {
    let names = body_names(state);
    scene
        .check_pose(q, clearance_mm)
        .into_iter()
        .map(|hit| {
            let (a, a_id) = name_of(&names, hit.a);
            let (b, b_id) = name_of(&names, hit.b);
            PairHitNamed {
                a,
                b,
                a_key: hit.a,
                b_key: hit.b,
                a_id,
                b_id,
                distance: hit.distance,
                point: hit.point,
            }
        })
        .collect()
}

/// A check ready to run, on any thread: what the station holds, gathered
/// when it was made, and the run's samples.
#[derive(Debug, Clone)]
pub struct CollisionJob {
    prepared: Prepared,
    samples: Vec<Sample>,
    clearance_mm: f64,
    run: Option<u64>,
}

impl CollisionJob {
    /// A check of `trajectory` against the station as it is now.
    ///
    /// # Errors
    /// A sentence when there is no robot to check.
    pub fn for_trajectory(
        state: &AppState,
        trajectory: &[TrajSample],
        opts: &CollisionOptions,
    ) -> Result<Self, String> {
        Ok(Self {
            prepared: Prepared::gather(state, opts)?,
            samples: trajectory
                .iter()
                .map(|s| Sample {
                    t: s.t,
                    joints: s.joints,
                })
                .collect(),
            clearance_mm: opts.clearance_mm,
            run: None,
        })
    }

    /// A check of the last run (a station's or an opened backup's).
    ///
    /// # Errors
    /// A sentence when nothing has run or there is no robot.
    pub fn for_last_run(app: &AppAutomation, opts: &CollisionOptions) -> Result<Self, String> {
        let sim = app.last_sim.as_ref().ok_or_else(|| {
            "nothing has run yet: simulate first (simulate, or Simulate in the window)".to_owned()
        })?;
        let mut job = Self::for_trajectory(&app.state, &sim.report.trajectory, opts)?;
        job.run = Some(sim.run_id());
        Ok(job)
    }

    /// The run this check is of ([`crate::program::Simulation::run_id`]).
    #[must_use]
    pub fn run(&self) -> Option<u64> {
        self.run
    }

    /// Check: build the scene, sweep the run in chunks on every core and
    /// join them. `progress` (optional) gets the phase and the chunks done,
    /// and its Cancel stops the check, which then returns what it found up
    /// to there ([`CollisionReport::stopped`]).
    #[must_use]
    pub fn check(&self, progress: Option<&Progress>) -> CollisionReport {
        let started = Instant::now();
        if let Some(p) = progress {
            p.set_phase(tw(W::CollisionPhasePreparing));
        }
        let scene = self.prepared.scene();
        let sweep = SweepOptions {
            clearance_mm: self.clearance_mm,
            ..SweepOptions::default()
        };
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        let ranges = chunk_ranges(self.samples.len(), cores * CHUNKS_PER_CORE);
        if let Some(p) = progress {
            p.set_phase(tw(W::CollisionPhaseChecking));
            p.set_total(ranges.len());
        }
        let done = AtomicUsize::new(0);
        let stop = progress.map(Progress::cancel_flag);
        let chunks = jobs::par_map(&ranges, |range| {
            let chunk = scene.sweep_range(&self.samples, range.clone(), &sweep, stop);
            let n = done.fetch_add(1, Ordering::Relaxed) + 1;
            if let Some(p) = progress {
                p.set_done(n);
            }
            chunk
        });
        let merged = merge_chunks(chunks, sweep.max_events);
        let events = merged
            .events
            .iter()
            .map(|e| {
                let (a, a_id) = self.prepared.name(e.a);
                let (b, b_id) = self.prepared.name(e.b);
                CollisionEvent {
                    t: e.t_enter,
                    t_contact: e.t_contact,
                    t_exit: e.t_exit,
                    a,
                    b,
                    a_key: e.a,
                    b_key: e.b,
                    a_id,
                    b_id,
                    point: e.point,
                    contact: e.contact,
                    min_distance: e.min_distance,
                    starts_in_contact: e.starts_in_contact,
                    approximate: e.approximate,
                }
            })
            .collect();
        CollisionReport {
            samples: self.samples.len(),
            events,
            truncated: merged.truncated,
            stopped: merged.stopped,
            ca_fallbacks: merged.ca_fallbacks,
            invalid_intervals: merged.invalid_intervals,
            clearance_mm: self.clearance_mm,
            tool_stub: self.prepared.tool_body == ToolBody::Stub,
            no_tool_body: self.prepared.tool_body == ToolBody::Absent,
            flange_cut: self.prepared.flange_cut(),
            run: self.run,
            elapsed_s: started.elapsed().as_secs_f64(),
        }
    }
}

/// Check `trajectory` against the station as it is now: the one function
/// the window's background task and the engine command call.
///
/// # Errors
/// A sentence when there is no robot to check.
pub fn check_run(
    state: &AppState,
    trajectory: &[TrajSample],
    opts: &CollisionOptions,
    progress: Option<&Progress>,
) -> Result<CollisionReport, String> {
    Ok(CollisionJob::for_trajectory(state, trajectory, opts)?.check(progress))
}

/// Check the last run (a station's or an opened backup's).
///
/// # Errors
/// A sentence when nothing has run or there is no robot.
pub fn check_last_run(
    app: &AppAutomation,
    opts: &CollisionOptions,
    progress: Option<&Progress>,
) -> Result<CollisionReport, String> {
    Ok(CollisionJob::for_last_run(app, opts)?.check(progress))
}

/// Pairs the check never looks at, whatever the matrix says: a body with
/// itself, two parts (they do not move during a run), and the robot's base
/// with a part (a robot standing on a floor part would touch it always).
#[must_use]
pub fn never_checked(x: BodyKey, y: BodyKey) -> bool {
    x == y
        || (matches!(x, BodyKey::Object(_)) && matches!(y, BodyKey::Object(_)))
        || matches!(
            (x, y),
            (BodyKey::Link(0), BodyKey::Object(_)) | (BodyKey::Object(_), BodyKey::Link(0))
        )
}

/// The contacts of a run's check going on at `play_t` (s of robot time):
/// every event where the bodies touch (not near misses) from the moment
/// they first touch (`t_contact`, else `t`) to `t_exit`, both ends
/// included, or to `run_end` when the stretch lasts to the end of the run.
/// What the 3D view tints during playback. The events are in time order,
/// so the walk stops at the first one that begins later: its cost follows
/// the events, never the meshes.
#[must_use]
pub fn active_at(events: &[CollisionEvent], play_t: f64, run_end: f64) -> Vec<&CollisionEvent> {
    let mut out = Vec::new();
    for e in events {
        if e.t > play_t {
            break;
        }
        if !e.contact {
            continue;
        }
        let from = e.t_contact.unwrap_or(e.t);
        let to = e.t_exit.unwrap_or(run_end);
        if from <= play_t && play_t <= to {
            out.push(e);
        }
    }
    out
}

mod live;
pub use live::LiveCheck;

impl AppState {
    /// Replace the collision settings as one undo step labelled `label`.
    /// Returns false (and records nothing) when they are already so.
    pub fn set_collision_settings(
        &mut self,
        settings: CollisionSettings,
        label: impl Into<String>,
    ) -> bool {
        if self.collision == settings {
            return false;
        }
        let before = std::mem::replace(&mut self.collision, settings);
        self.journal.record(
            crate::journal::Step::CollisionMatrix(Box::new(before)),
            label,
            None,
        );
        true
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::api::{self, Call, Ctx};
    use crate::robot::{self, ToolDef};
    use kine::collide::OffReason;
    use kine::fk;

    /// The demo station with the default tool (TCP 300 mm out).
    fn demo_with_tool() -> AppState {
        let mut state = AppState::demo();
        let AppState { robot, station, .. } = &mut state;
        robot
            .as_mut()
            .unwrap()
            .set_tool(station, Some(ToolDef::default()))
            .unwrap();
        state
    }

    /// An empty station with the IRB 4600 at the origin, with or without
    /// the default tool.
    fn bare_robot(tool: bool) -> AppState {
        let mut state = AppState::default();
        state.robot = robot::spawn_irb4600(&mut state.station, Pose::IDENTITY).ok();
        if tool {
            let AppState { robot, station, .. } = &mut state;
            robot
                .as_mut()
                .unwrap()
                .set_tool(station, Some(ToolDef::default()))
                .unwrap();
        }
        state
    }

    /// A cube of half-size `half` (mm) centred on `centre` (world).
    fn add_block(
        state: &mut AppState,
        name: &str,
        kind: ObjectKind,
        centre: DVec3,
        half: f32,
    ) -> ObjectId {
        let mesh = state
            .station
            .add_mesh(Mesh::cuboid(Vec3::splat(-half), Vec3::splat(half)));
        state
            .station
            .add_object(name, kind, Pose::from_translation(centre), Some(mesh))
            .unwrap()
    }

    /// The flange in the world at the joints `q`.
    fn flange_at(state: &AppState, q: &[f64; 6]) -> Pose {
        let robot = state.robot.as_ref().unwrap();
        state
            .station
            .world_pose(robot.base)
            .unwrap()
            .compose(fk::flange_pose(&robot.model, q))
    }

    /// Axis 1 from `from` to `to` rad over 1 s in `n` equal intervals,
    /// every other axis 0.
    fn axis1_sweep(from: f64, to: f64, n: usize) -> Vec<TrajSample> {
        (0..=n)
            .map(|k| {
                #[allow(clippy::cast_precision_loss)]
                let u = k as f64 / n as f64;
                TrajSample {
                    t: u,
                    joints: [from + (to - from) * u, 0.0, 0.0, 0.0, 0.0, 0.0],
                }
            })
            .collect()
    }

    fn engine(app: &mut AppAutomation, line: &str) -> api::Outcome {
        let call = Call::parse(line).unwrap();
        api::run(
            &mut Ctx {
                app,
                settings: None,
            },
            &call,
        )
        .unwrap()
    }

    #[test]
    #[allow(clippy::print_stderr)] // the time the check took, for the progress log
    fn a_tool_through_a_part_is_found_and_a_clear_run_is_clear() {
        let mut state = demo_with_tool();
        // The demo program runs over the plate: the tool works on its top.
        let sim = crate::program::simulate(
            &state.station,
            state.robot.as_ref().unwrap(),
            &state.program,
        )
        .unwrap();
        assert!(sim.report.error.is_none());
        let opts = CollisionOptions::default();
        let clear = check_run(&state, &sim.report.trajectory, &opts, None).unwrap();
        assert!(clear.samples > 10);
        assert!(clear.events.is_empty(), "{:?}", clear.events);
        // The old test's block: 40 mm across where the tool's body passes
        // at the end of the run. The line check found it once; the tool now
        // has its volume (some 22 mm in radius there), which also clips the
        // block's corner on the linear move across the plate and is clear
        // of it again before the arc brings the tool back into it to the
        // end: two stretches of the same pair (for the user to confirm, see
        // the package's notes).
        let last = sim.report.trajectory.last().unwrap().joints;
        let mid = flange_at(&state, &last).transform_point(DVec3::new(0.0, 0.0, 150.0));
        let clamp = add_block(&mut state, "Clamp", ObjectKind::Obstacle, mid, 20.0);
        let hit = check_run(&state, &sim.report.trajectory, &opts, None).unwrap();
        // Speed is a standing wish: the time of the demo run's check, for
        // the package's notes (debug and optimized builds).
        eprintln!(
            "demo run check: {} positions, clear in {:.4} s, with the clamp in {:.4} s, {} cores",
            clear.samples,
            clear.elapsed_s,
            hit.elapsed_s,
            std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
        );
        for e in &hit.events {
            eprintln!(
                "40 mm clamp: {} - {} from {:.4} s until {:?} s",
                e.a, e.b, e.t, e.t_exit
            );
        }
        assert_eq!(hit.events.len(), 2, "{:?}", hit.events);
        assert!(hit.events.iter().all(|e| e.a == "tTool" && e.b == "Clamp"));
        assert!(hit.events.iter().all(|e| e.contact && !e.approximate));
        assert!(hit.events[0].t_exit.is_some_and(|x| x < hit.events[1].t));
        assert!(hit.events[1].t_exit.is_none(), "it lasts to the end");
        // Where the tool touches the block: on its surface, to half the
        // contact tolerance (bodies count as touching 0.01 mm apart, and
        // the point is midway between their nearest points).
        let on_surface = |half: f64, e: &CollisionEvent| {
            let d = (e.point - mid).abs();
            assert!(
                d.max_element() <= half + 0.5 * kine::collide::CONTACT_TOL_MM + 1e-6,
                "{d:?}"
            );
        };
        for e in &hit.events {
            on_surface(20.0, e);
        }
        // A 20 mm block at the same place is clear of the linear move and
        // found once, at the end.
        let mesh = state
            .station
            .add_mesh(Mesh::cuboid(Vec3::splat(-10.0), Vec3::splat(10.0)));
        state.station.set_object_mesh(clamp, Some(mesh)).unwrap();
        let small = check_run(&state, &sim.report.trajectory, &opts, None).unwrap();
        assert_eq!(small.events.len(), 1, "{:?}", small.events);
        assert_eq!(small.events[0].b, "Clamp");
        assert_eq!(small.events[0].a, "tTool");
        on_surface(10.0, &small.events[0]);
        assert!(small.events[0].contact && !small.events[0].approximate);
        assert!(small.events[0].t_exit.is_none(), "it lasts to the end");
    }

    #[test]
    fn an_arm_link_through_a_part_is_found() {
        let mut state = demo_with_tool();
        let sim = crate::program::simulate(
            &state.station,
            state.robot.as_ref().unwrap(),
            &state.program,
        )
        .unwrap();
        // A block in the middle of link 3's first piece where the run ends.
        let robot = state.robot.as_ref().unwrap();
        let last = sim.report.trajectory.last().unwrap().joints;
        let shells = robots::shell_pieces(robot.description);
        let b = shells[3][0].bounds().unwrap();
        let centre = ((b.min + b.max) * 0.5).as_dvec3();
        let base = state.station.world_pose(robot.base).unwrap();
        let link3 = base.compose(fk::link_transforms(&robot.model, &last)[3]);
        let link3_name = format!("{}_link3", robot.description.object_name);
        add_block(
            &mut state,
            "Block",
            ObjectKind::Part,
            link3.transform_point(centre),
            15.0,
        );
        let report = check_run(
            &state,
            &sim.report.trajectory,
            &CollisionOptions::default(),
            None,
        )
        .unwrap();
        assert!(
            report
                .events
                .iter()
                .any(|e| e.a == link3_name && e.b == "Block" && e.a_key == BodyKey::Link(3)),
            "{:?}",
            report.events
        );
        // The tool works far from it.
        assert!(report.events.iter().all(|e| e.a_key != BodyKey::Tool));
    }

    #[test]
    fn hidden_parts_are_not_checked() {
        let mut state = demo_with_tool();
        let sim = crate::program::simulate(
            &state.station,
            state.robot.as_ref().unwrap(),
            &state.program,
        )
        .unwrap();
        let last = sim.report.trajectory.last().unwrap().joints;
        let mid = flange_at(&state, &last).transform_point(DVec3::new(0.0, 0.0, 150.0));
        let clamp = add_block(&mut state, "Clamp", ObjectKind::Obstacle, mid, 10.0);
        let traj = &sim.report.trajectory;
        let opts = CollisionOptions::default();
        state.station.object_mut(clamp).unwrap().display.visible = false;
        assert!(
            check_run(&state, traj, &opts, None)
                .unwrap()
                .events
                .is_empty()
        );
        // Shown again, it is found: hiding was the reason.
        state.station.object_mut(clamp).unwrap().display.visible = true;
        assert_eq!(
            check_run(&state, traj, &opts, None).unwrap().events.len(),
            1
        );
    }

    /// The synthetic backup opened into a fresh state (written into a
    /// temporary folder of the test's own, `tag`), with no tool mounted.
    fn opened_backup(tag: &str) -> (AppState, std::path::PathBuf) {
        let dir = scratch(tag);
        let backup = dir.join("SampleCell");
        crate::imported::write_sample_backup(&backup).unwrap();
        let mut state = AppState::default();
        state.import_backup(&backup).unwrap();
        assert!(state.cell.is_some());
        assert!(state.robot.as_ref().unwrap().tool.is_none());
        (state, dir)
    }

    #[test]
    fn tool0_stub_only_in_a_backup() {
        // Axis 1 turns by 0.3 rad into a block 30 mm out of the flange.
        let traj = axis1_sweep(-0.3, 0.0, 15);
        let with_block = |state: &mut AppState, out_mm: f64| {
            let at = flange_at(state, &[0.0; 6]);
            add_block(
                state,
                "Clamp",
                ObjectKind::Obstacle,
                at.transform_point(DVec3::new(0.0, 0.0, out_mm)),
                5.0,
            );
        };
        // A station's robot without a tool: no stub, so nothing reaches
        // the block (the flange is the TCP there).
        let mut station = bare_robot(false);
        assert_eq!(tool_body(&station), Some(ToolBody::Absent));
        with_block(&mut station, 30.0);
        let report = check_run(&station, &traj, &CollisionOptions::default(), None).unwrap();
        assert!(!report.tool_stub && report.no_tool_body);
        assert!(report.events.is_empty(), "{:?}", report.events);
        // An opened backup's robot without a tool: the stub stands for the
        // tool its moves name, and finds the block.
        let (mut state, dir) = opened_backup("stub");
        assert_eq!(tool_body(&state), Some(ToolBody::Stub));
        with_block(&mut state, 30.0);
        let report = check_run(&state, &traj, &CollisionOptions::default(), None).unwrap();
        assert!(report.tool_stub && !report.no_tool_body);
        assert_eq!(report.events.len(), 1, "{:?}", report.events);
        let e = &report.events[0];
        assert_eq!((e.a.as_str(), e.b.as_str()), ("tool0", "Clamp"));
        assert_eq!((e.a_key, e.a_id), (BodyKey::Tool, None));
        assert!(e.t > 0.0 && e.t <= 1.0, "{}", e.t);
        // A block beyond the stub's 45 mm (50 less the 5 mm tip) is clear.
        let (mut far, far_dir) = opened_backup("stub_far");
        with_block(&mut far, 52.0);
        let clear = check_run(&far, &traj, &CollisionOptions::default(), None).unwrap();
        assert!(clear.events.is_empty(), "{:?}", clear.events);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&far_dir);
    }

    /// Every source in one rule: a station (no tool body), an opened
    /// backup (the stub) and a station file that links a backup, which
    /// opens with that backup (the stub, as the backup's moves name
    /// `tooldata`); a mounted tool is itself in each.
    #[test]
    fn a_station_file_that_links_a_backup_keeps_the_stub() {
        let (opened, dir) = opened_backup("linked");
        let backup = dir.join("SampleCell");
        let mut station = AppState::demo();
        assert_eq!(tool_body(&station), Some(ToolBody::Absent));
        station.cell = Some(crate::imported::ImportedCell::open(&backup).unwrap());
        let mut linked =
            crate::archive::load_text(&crate::archive::save_text(&station).unwrap()).unwrap();
        assert!(linked.cell.is_some(), "{:?}", linked.load_notes);
        for (label, state) in [("backup", &opened), ("linked station file", &linked)] {
            assert_eq!(tool_body(state), Some(ToolBody::Stub), "{label}");
            let tool = bodies(state)
                .into_iter()
                .find(|b| b.key == BodyKey::Tool)
                .unwrap_or_else(|| panic!("{label}: no tool body"));
            assert_eq!(
                (tool.name.as_str(), tool.object),
                ("tool0", None),
                "{label}"
            );
            let scene = scene_for(state, &CollisionOptions::default()).unwrap();
            assert_eq!(scene.moving().len(), 8, "{label}");
        }
        // A tool mounted on the linked station is itself.
        let AppState { robot, station, .. } = &mut linked;
        robot
            .as_mut()
            .unwrap()
            .set_tool(station, Some(ToolDef::default()))
            .unwrap();
        assert_eq!(tool_body(&linked), Some(ToolBody::Mounted));
        assert_eq!(body_name(&linked, BodyKey::Tool).0, "tTool");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_flange_face_is_left_out_by_the_tip_on_a_station_without_a_tool() {
        // A 5 mm cube on the flange's axis where the robot stands, reaching
        // 0.5 mm into the flange's face (its centre 2 mm out).
        let link6_hit = |state: &AppState, tip: f64| {
            let opts = CollisionOptions {
                tip_clearance_mm: tip,
                ..CollisionOptions::default()
            };
            check_current_pose(state, &opts)
                .unwrap()
                .hits
                .iter()
                .any(|h| h.a_key == BodyKey::Link(6) && h.b == "Clamp")
        };
        let on_face = |state: &mut AppState, out_mm: f64, half: f32| {
            let q = state.robot.as_ref().unwrap().joints;
            let at = flange_at(state, &q).transform_point(DVec3::new(0.0, 0.0, out_mm));
            add_block(state, "Clamp", ObjectKind::Obstacle, at, half)
        };
        // A station without a tool: the flange carries the TCP, so its
        // face within the tip clearance is left out, as a tool's tip is.
        let mut station = bare_robot(false);
        let clamp = on_face(&mut station, 2.0, 2.5);
        assert!(!link6_hit(&station, DEFAULT_TIP_CLEARANCE_MM));
        // Without a tip clearance the face is checked, and touches it.
        assert!(link6_hit(&station, 0.0));
        // Deeper than the tip clearance: found.
        station.station.remove_object(clamp).unwrap();
        on_face(&mut station, -10.0, 3.0);
        assert!(link6_hit(&station, DEFAULT_TIP_CLEARANCE_MM));
        // With a tool mounted the tool carries the TCP: link 6 is whole.
        let mut tooled = bare_robot(true);
        on_face(&mut tooled, 2.0, 2.5);
        assert!(link6_hit(&tooled, DEFAULT_TIP_CLEARANCE_MM));
        // So it is in an opened backup, where the stub stands for the tool.
        let (mut backup, dir) = opened_backup("flange_face");
        on_face(&mut backup, 2.0, 2.5);
        assert!(link6_hit(&backup, DEFAULT_TIP_CLEARANCE_MM));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_station_without_a_tool_has_no_stub() {
        let mut state = AppState::demo();
        assert_eq!(tool_body(&state), Some(ToolBody::Absent));
        // No tool body: not among the bodies a command names, not in the
        // scene, and a check limited to it is refused with the reason.
        assert!(bodies(&state).iter().all(|b| b.key != BodyKey::Tool));
        let opts = CollisionOptions::default();
        let scene = scene_for(&state, &opts).unwrap();
        assert_eq!(scene.moving().len(), 7, "base and six links");
        let only_tool = CollisionOptions {
            bodies: Some(vec![BodyKey::Tool]),
            ..CollisionOptions::default()
        };
        let err = check_current_pose(&state, &only_tool).unwrap_err();
        assert!(err.contains(NO_TOOL_BODY), "{err}");
        // The demo's run puts the flange on the plate: clear without the
        // stub that stood for a tool there.
        let sim = crate::program::simulate(
            &state.station,
            state.robot.as_ref().unwrap(),
            &state.program,
        )
        .unwrap();
        assert!(sim.report.error.is_none());
        let traj = &sim.report.trajectory;
        let clear = check_run(&state, traj, &opts, None).unwrap();
        assert!(clear.samples > 10);
        assert!(clear.events.is_empty(), "{:?}", clear.events);
        assert!(!clear.tool_stub && clear.no_tool_body);
        // A block on the flange's axis 25 mm out where the run ends (on
        // the stub, were there one) is not reported.
        let last = traj.last().unwrap().joints;
        let out = flange_at(&state, &last).transform_point(DVec3::new(0.0, 0.0, 25.0));
        add_block(&mut state, "Clamp", ObjectKind::Obstacle, out, 5.0);
        let report = check_run(&state, traj, &opts, None).unwrap();
        assert!(report.events.is_empty(), "{:?}", report.events);
        // A block that link 6 passes through is: on the flange's axis 20 mm
        // behind its face where the run ends (inside the flange, beyond
        // the 5 mm tip clearance).
        let robot = state.robot.as_ref().unwrap();
        let link6_name = format!("{}_link6", robot.description.object_name);
        let centre = flange_at(&state, &last).transform_point(DVec3::new(0.0, 0.0, -20.0));
        add_block(&mut state, "Block", ObjectKind::Part, centre, 5.0);
        let report = check_run(&state, traj, &opts, None).unwrap();
        assert!(
            report
                .events
                .iter()
                .any(|e| e.a_key == BodyKey::Link(6) && e.a == link6_name && e.b == "Block"),
            "{:?}",
            report.events
        );
        assert!(report.events.iter().all(|e| e.b != "Clamp"));
        assert!(report.events.iter().all(|e| e.a_key != BodyKey::Tool));
    }

    /// A tip clearance that leaves none of link 6 on a station without a
    /// tool is refused, never a "clear" answer for a body the check did not
    /// hold; one that leaves part of it says how much was left out.
    #[test]
    fn a_tip_that_leaves_none_of_link6_is_refused() {
        let mut state = AppState::demo();
        assert_eq!(tool_body(&state), Some(ToolBody::Absent));
        let robot = state.robot.as_ref().unwrap();
        let link6_name = format!("{}_link6", robot.description.object_name);
        // Link 6 runs from 0.8 d6 to d6 past the wrist (the shells'
        // proportions): 27 mm on the demo's IRB 4600-40/2.55.
        let link6_mm = 0.2 * robot.description.links.d6;
        // A block in link 6's hub 20 mm behind the flange's face where the
        // robot stands (beyond the disc, inside the hub).
        let q = robot.joints;
        let centre = flange_at(&state, &q).transform_point(DVec3::new(0.0, 0.0, -20.0));
        add_block(&mut state, "Block", ObjectKind::Part, centre, 3.0);
        let with = |tip: f64, bodies: Option<Vec<BodyKey>>| CollisionOptions {
            tip_clearance_mm: tip,
            bodies,
            ..CollisionOptions::default()
        };
        let only6 = Some(vec![BodyKey::Link(6)]);
        // The default tip: found, a part of link 6 left out.
        let found =
            check_current_pose(&state, &with(DEFAULT_TIP_CLEARANCE_MM, only6.clone())).unwrap();
        assert!(
            found
                .hits
                .iter()
                .any(|h| h.a_key == BodyKey::Link(6) && h.b == "Block"),
            "{:?}",
            found.hits
        );
        let cut = found.flange_cut.unwrap();
        assert_eq!(cut.tip_mm, DEFAULT_TIP_CLEARANCE_MM);
        assert!(
            cut.pieces >= 1 && cut.pieces_left_out < cut.pieces,
            "{cut:?}"
        );
        // A tip longer than link 6: limited to link 6, or every pair, at a
        // pose or along a run, the check is refused by name with the reason.
        let tip = link6_mm + 3.0;
        let sim = crate::program::simulate(
            &state.station,
            state.robot.as_ref().unwrap(),
            &state.program,
        )
        .unwrap();
        let traj = &sim.report.trajectory;
        for bodies in [only6.clone(), None] {
            let err = check_current_pose(&state, &with(tip, bodies.clone())).unwrap_err();
            assert!(
                err.starts_with(&format!(
                    "{link6_name} is not checked: a tip clearance of {tip} mm leaves none of it"
                )),
                "{err}"
            );
            assert!(err.ends_with("give a smaller tip="), "{err}");
            let err = check_run(&state, traj, &with(tip, bodies), None).unwrap_err();
            assert!(err.starts_with(&link6_name), "{err}");
        }
        // A tip that takes the flange's disc whole but leaves the hub:
        // checked, the block found, and the pieces left out whole counted.
        let deep = check_current_pose(&state, &with(link6_mm - 10.0, only6.clone())).unwrap();
        assert!(deep.hits.iter().any(|h| h.b == "Block"), "{:?}", deep.hits);
        let cut = deep.flange_cut.unwrap();
        assert!(cut.pieces_left_out >= 1, "{cut:?}");
        // No tip clearance: link 6 whole, nothing left out.
        let whole = check_current_pose(&state, &with(0.0, only6)).unwrap();
        assert!(whole.no_tool_body && whole.flange_cut.is_none());
        // A mounted tool carries the TCP: link 6 is whole at any tip.
        let AppState { robot, station, .. } = &mut state;
        robot
            .as_mut()
            .unwrap()
            .set_tool(station, Some(ToolDef::default()))
            .unwrap();
        let tooled = check_current_pose(&state, &with(tip, Some(vec![BodyKey::Link(6)]))).unwrap();
        assert!(tooled.flange_cut.is_none() && !tooled.no_tool_body);
        assert!(
            tooled.hits.iter().any(|h| h.b == "Block"),
            "{:?}",
            tooled.hits
        );
    }

    /// The largest coordinate along the TCP direction over every vertex.
    fn reach_along(pieces: &[Mesh], dir: Vec3) -> f32 {
        pieces
            .iter()
            .flat_map(|m| m.positions().iter())
            .map(|p| p.dot(dir))
            .fold(f32::NEG_INFINITY, f32::max)
    }

    #[test]
    fn tool_pieces_stop_short_of_the_tcp_by_the_tip() {
        let tool = ToolDef::default(); // TCP 300 mm out along Z
        let z = Vec3::Z;
        // Uncut, the pieces are the drawn tool's parts, vertex for vertex.
        let whole = tool.pieces(0.0);
        assert_eq!(whole.len(), 3);
        let drawn = tool.mesh();
        let mut a: Vec<[u32; 3]> = whole
            .iter()
            .flat_map(|m| m.positions().iter().map(|p| p.to_array().map(f32::to_bits)))
            .collect();
        let mut b: Vec<[u32; 3]> = drawn
            .positions()
            .iter()
            .map(|p| p.to_array().map(f32::to_bits))
            .collect();
        a.sort_unstable();
        b.sort_unstable();
        assert_eq!(a, b);
        // The body ends at 15 + 0.8 * 285 = 243 mm; the tip is 57 mm long.
        // (clearance, pieces left, how far they reach)
        for (tip, count, reach) in [
            (0.0, 3, 300.0),
            (5.0, 3, 295.0),
            (50.0, 3, 250.0),
            (57.0, 2, 243.0),
            (100.0, 2, 200.0),
            (285.0, 1, 15.0),
            (290.0, 1, 10.0),
        ] {
            let pieces = tool.pieces(tip);
            assert_eq!(pieces.len(), count, "tip {tip}");
            let got = reach_along(&pieces, z);
            assert!(
                (got - reach).abs() < 1e-3,
                "tip {tip}: reaches {got}, not {reach}"
            );
        }
        // The tip's end radius shrinks in proportion: 5 mm short of the TCP
        // of a 57 mm cone from r 20 to r 3.
        let cut = tool.pieces(5.0);
        let end_r = cut[2]
            .positions()
            .iter()
            .filter(|p| (p.z - 295.0).abs() < 1e-3)
            .map(|p| p.truncate().length())
            .fold(0.0_f32, f32::max);
        let want = 20.0 - 17.0 * (52.0 / 57.0);
        assert!((end_r - want).abs() < 1e-3, "{end_r} vs {want}");
        // When the clearance reaches the flange, nothing is checked.
        assert!(tool.pieces(300.0).is_empty());
        assert!(tool.pieces(400.0).is_empty());
        // A short tool (|TCP| <= 30 mm) is only its disc, cut the same way.
        let short = ToolDef {
            tframe: Pose::from_translation(DVec3::new(0.0, 0.0, 20.0)),
            ..ToolDef::default()
        };
        assert!((reach_along(&short.pieces(5.0), z) - 15.0).abs() < 1e-3);
        assert!((reach_along(&short.pieces(10.0), z) - 10.0).abs() < 1e-3);
        assert!(short.pieces(20.0).is_empty());
        // Nonsense clearances count as none.
        assert_eq!(tool.pieces(f64::NAN).len(), 3);
        assert_eq!(tool.pieces(-4.0).len(), 3);
        // The stub without a tool: 45 mm, or nothing.
        assert!((reach_along(&tool0_stub_pieces(5.0), z) - 45.0).abs() < 1e-3);
        assert!(tool0_stub_pieces(50.0).is_empty());
    }

    #[test]
    fn contact_time_is_between_samples() {
        let mut state = bare_robot(true);
        // The scripted scene's wall: x 0..3000, y 1000..1200, z 0..2500.
        let mesh = state.station.add_mesh(Mesh::cuboid(
            Vec3::new(0.0, 1000.0, 0.0),
            Vec3::new(3000.0, 1200.0, 2500.0),
        ));
        state
            .station
            .add_object("Wall", ObjectKind::Obstacle, Pose::IDENTITY, Some(mesh))
            .unwrap();
        // Axis 1 from 0 to 1 rad in 10 steps of 0.1 s.
        let traj = axis1_sweep(0.0, 1.0, 10);
        let report = check_run(&state, &traj, &CollisionOptions::default(), None).unwrap();
        let tool = report
            .events
            .iter()
            .find(|e| e.a_key == BodyKey::Tool)
            .unwrap_or_else(|| panic!("no tool event in {:?}", report.events));
        assert_eq!(tool.b, "Wall");
        assert!(!tool.approximate);
        // Strictly inside an interval: more than 1 ms from every sample.
        assert!(
            traj.iter().all(|s| (s.t - tool.t).abs() > 1e-3),
            "{} is at a sample",
            tool.t
        );
        // Touching just after it, clear 5 ms before (the tool's tip moves
        // at about 1.9 m/s: some 9 mm).
        let scene = scene_for(&state, &CollisionOptions::default()).unwrap();
        let q = |t: f64| crate::program::joints_at(&traj, t).unwrap();
        let tool_wall = |hits: &[PairHitNamed]| {
            hits.iter()
                .any(|h| h.a_key == BodyKey::Tool && h.b == "Wall")
        };
        assert!(tool_wall(&check_pose(
            &scene,
            &state,
            &q(tool.t + 1e-4),
            0.0
        )));
        assert!(!tool_wall(&check_pose(
            &scene,
            &state,
            &q(tool.t - 5e-3),
            0.0
        )));
    }

    /// A temporary folder of this test's own.
    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation_collision_{tag}_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn backup_mode_check_runs() {
        let dir = scratch("backup");
        let backup = dir.join("SampleCell");
        crate::imported::write_sample_backup(&backup).unwrap();
        let mut app = AppAutomation::new(AppState::default());
        app.state.import_backup(&backup).unwrap();
        assert!(app.state.cell.is_some());
        engine(&mut app, "simulate");
        let sim = app.last_sim.as_ref().unwrap();
        let samples = sim.report.trajectory.len();
        let run = sim.run_id();
        let last = sim.report.trajectory.last().unwrap().joints;
        assert!(samples > 10);
        let opts = CollisionOptions::default();
        let report = check_last_run(&app, &opts, None).unwrap();
        assert_eq!(report.samples, samples);
        assert_eq!(report.run, Some(run));
        // A backup opens with no tool: the stub stands for one.
        assert!(report.tool_stub);
        // A block on the stub where the run ends is found.
        let at = flange_at(&app.state, &last).transform_point(DVec3::new(0.0, 0.0, 25.0));
        add_block(&mut app.state, "Clamp", ObjectKind::Obstacle, at, 5.0);
        let hit = check_last_run(&app, &opts, None).unwrap();
        assert!(
            hit.events.iter().any(|e| e.a == "tool0" && e.b == "Clamp"),
            "{:?}",
            hit.events
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_station_uses_its_own_mesh() {
        // Two stations whose first mesh is a box of 12 triangles, at the
        // same place, of different sizes: only the second reaches the tool.
        let station_with_box = |size: f32| {
            let mut state = AppState::default();
            let mesh = state
                .station
                .add_mesh(Mesh::cuboid(Vec3::ZERO, Vec3::splat(size)));
            assert_eq!(mesh.0, 0);
            assert_eq!(state.station.mesh(mesh).unwrap().triangle_count(), 12);
            state
                .station
                .add_object(
                    "Box",
                    ObjectKind::Part,
                    Pose::from_translation(DVec3::new(1700.0, -150.0, 1600.0)),
                    Some(mesh),
                )
                .unwrap();
            state.robot = robot::spawn_irb4600(&mut state.station, Pose::IDENTITY).ok();
            let AppState { robot, station, .. } = &mut state;
            robot
                .as_mut()
                .unwrap()
                .set_tool(station, Some(ToolDef::default()))
                .unwrap();
            state
        };
        let small = station_with_box(10.0);
        let big = station_with_box(300.0);
        let opts = CollisionOptions::default();
        let hits_box = |state: &AppState| {
            let scene = scene_for(state, &opts).unwrap();
            check_pose(&scene, state, &[0.0; 6], 0.0)
                .iter()
                .any(|h| h.b == "Box")
        };
        assert!(!hits_box(&small));
        assert!(hits_box(&big));
        assert!(!hits_box(&small));
    }

    #[test]
    fn report_cleared_with_the_run() {
        let mut app = AppAutomation::new(demo_with_tool());
        engine(&mut app, "simulate collisions=false");
        let first = app.last_sim.as_ref().unwrap().run_id();
        let report = check_last_run(&app, &CollisionOptions::default(), None).unwrap();
        assert_eq!(report.run, Some(first));
        app.collisions = Some(report);
        // A new run (not checked by itself): the check of the old one goes.
        engine(&mut app, "simulate collisions=false");
        assert!(app.collisions.is_none());
        assert_ne!(app.last_sim.as_ref().unwrap().run_id(), first);
        // A run checked by itself (the default) holds its own check.
        engine(&mut app, "simulate");
        let run = app.last_sim.as_ref().unwrap().run_id();
        assert_eq!(app.collisions.as_ref().unwrap().run, Some(run));
        // So does a new station.
        app.collisions = Some(CollisionReport::default());
        engine(&mut app, "station.new");
        assert!(app.collisions.is_none());
        // A trial copy never carries one.
        app.collisions = Some(CollisionReport::default());
        assert!(app.trial_copy().collisions.is_none());
    }

    /// An event of a check, for `active_at`: a stretch from `t` (first
    /// touch at `t_contact`) to `t_exit`.
    fn event(
        name: &str,
        t: f64,
        t_contact: Option<f64>,
        t_exit: Option<f64>,
        contact: bool,
    ) -> CollisionEvent {
        CollisionEvent {
            t,
            t_contact,
            t_exit,
            a: "tTool".to_owned(),
            b: name.to_owned(),
            a_key: BodyKey::Tool,
            b_key: BodyKey::Object(1),
            a_id: None,
            b_id: Some(ObjectId(1)),
            point: DVec3::ZERO,
            contact,
            min_distance: 0.0,
            starts_in_contact: false,
            approximate: false,
        }
    }

    #[test]
    fn active_at_lists_bodies_in_contact_at_play_t() {
        // In time order, as a report keeps them: a closed stretch, a near
        // miss, a stretch whose first touch comes after its start (with a
        // clearance), and one that lasts to the end of the run (open).
        let events = [
            event("Closed", 1.0, None, Some(2.0), true),
            event("Near", 2.5, None, Some(3.0), false),
            event("Late", 3.0, Some(3.5), Some(4.0), true),
            event("Open", 5.0, None, None, true),
        ];
        let names = |t: f64| -> Vec<String> {
            active_at(&events, t, 6.0)
                .iter()
                .map(|e| e.b.clone())
                .collect()
        };
        assert!(names(0.5).is_empty(), "before every stretch");
        // Both ends of a closed stretch belong to it.
        assert_eq!(names(1.0), ["Closed"]);
        assert_eq!(names(1.5), ["Closed"]);
        assert_eq!(names(2.0), ["Closed"]);
        assert!(names(2.0 + 1e-9).is_empty(), "just after its exit");
        // A near miss is not a contact: never tinted.
        assert!(names(2.75).is_empty());
        // From the first touch, not from the stretch's start.
        assert!(names(3.25).is_empty());
        assert_eq!(names(3.5), ["Late"]);
        assert_eq!(names(4.0), ["Late"]);
        // An open stretch lasts to the end of the run, not beyond.
        assert_eq!(names(5.0), ["Open"]);
        assert_eq!(names(6.0), ["Open"]);
        assert!(names(6.5).is_empty());
        // Two at once.
        let overlap = [
            event("A", 1.0, None, Some(3.0), true),
            event("B", 2.0, None, None, true),
        ];
        let both: Vec<&str> = active_at(&overlap, 2.5, 4.0)
            .iter()
            .map(|e| e.b.as_str())
            .collect();
        assert_eq!(both, ["A", "B"]);
        assert!(active_at(&[], 1.0, 2.0).is_empty());
    }

    #[test]
    fn every_catalog_robot_builds_a_scene() {
        for desc in robots::catalog() {
            for tool in [false, true] {
                let mut state = AppState::default();
                state.robot = robot::spawn_robot(&mut state.station, desc, Pose::IDENTITY).ok();
                if tool {
                    let AppState { robot, station, .. } = &mut state;
                    robot
                        .as_mut()
                        .unwrap()
                        .set_tool(station, Some(ToolDef::default()))
                        .unwrap();
                }
                let scene = scene_for(&state, &CollisionOptions::default())
                    .unwrap_or_else(|| panic!("{}: no scene", desc.id));
                // Base, six links and the tool (a station's robot without
                // one has no tool body).
                let bodies = if tool { 8 } else { 7 };
                assert_eq!(scene.moving().len(), bodies, "{}", desc.id);
                assert_eq!(
                    scene.matrix.reason(BodyKey::Link(1), BodyKey::Link(2)),
                    Some(OffReason::Adjacent)
                );
                let robot_pairs: Vec<_> = check_pose(&scene, &state, &[0.0; 6], 0.0)
                    .into_iter()
                    .filter(|h| h.a_key.is_robot() && h.b_key.is_robot())
                    .collect();
                assert!(robot_pairs.is_empty(), "{}: {robot_pairs:?}", desc.id);
                // That holds by construction (pairs touching at home are
                // turned off), so the pairs turned off for it are checked
                // too: no catalog robot's shells (nor the tool) touch a
                // body other than their neighbours at home. A shell piece
                // put in the wrong place shows up here.
                let at_home: Vec<_> = scene
                    .matrix
                    .off_pairs()
                    .filter(|p| p.2 == OffReason::TouchAtHome)
                    .collect();
                assert!(at_home.is_empty(), "{} tool {tool}: {at_home:?}", desc.id);
                // Only the neighbours are off: base-1 ... 5-6, and 6-tool
                // with a tool.
                let neighbours = if tool { 7 } else { 6 };
                assert_eq!(scene.matrix.off_pairs().count(), neighbours, "{}", desc.id);
            }
        }
    }

    #[test]
    fn settings_and_bodies_limit_the_pairs() {
        let mut state = bare_robot(true);
        let at = flange_at(&state, &[0.0; 6]);
        let clamp = add_block(
            &mut state,
            "Clamp",
            ObjectKind::Obstacle,
            at.transform_point(DVec3::new(0.0, 0.0, 150.0)),
            20.0,
        );
        let traj = axis1_sweep(-0.3, 0.0, 15);
        let opts = CollisionOptions::default();
        assert_eq!(
            check_run(&state, &traj, &opts, None).unwrap().events.len(),
            1
        );
        // The pair turned off in the station's settings: nothing.
        state.collision.overrides = vec![(BodyKey::Object(clamp.0), BodyKey::Tool, false)];
        assert!(
            check_run(&state, &traj, &opts, None)
                .unwrap()
                .events
                .is_empty()
        );
        // On again: found again.
        state
            .collision
            .overrides
            .push((BodyKey::Tool, BodyKey::Object(clamp.0), true));
        assert_eq!(
            check_run(&state, &traj, &opts, None).unwrap().events.len(),
            1
        );
        // Limited to link 3, the tool's contact is not looked at.
        let only_link3 = CollisionOptions {
            bodies: Some(vec![BodyKey::Link(3)]),
            ..CollisionOptions::default()
        };
        assert!(
            check_run(&state, &traj, &only_link3, None)
                .unwrap()
                .events
                .is_empty()
        );
        // Limited to the tool, it is.
        let only_tool = CollisionOptions {
            bodies: Some(vec![BodyKey::Tool]),
            ..CollisionOptions::default()
        };
        assert_eq!(
            check_run(&state, &traj, &only_tool, None)
                .unwrap()
                .events
                .len(),
            1
        );
        // An empty list would turn every pair off and read as clear: it is
        // refused.
        let none = CollisionOptions {
            bodies: Some(Vec::new()),
            ..CollisionOptions::default()
        };
        let err = check_run(&state, &traj, &none, None).unwrap_err();
        assert!(err.contains("no bodies to check"), "{err}");
        assert!(scene_for(&state, &none).is_none());
    }

    #[test]
    fn a_check_limited_to_bodies_the_scene_does_not_hold_is_refused() {
        let mut state = bare_robot(true);
        let link6 = state.robot.as_ref().unwrap().links[5];
        let at = flange_at(&state, &[0.0; 6]);
        let traj = axis1_sweep(-0.3, 0.0, 15);
        // A part with no mesh, a part with an empty mesh, a part carried
        // by link 6 and a hidden part: none is in the scene.
        let ghost = state
            .station
            .add_object("Ghost", ObjectKind::Obstacle, Pose::IDENTITY, None)
            .unwrap();
        let empty_mesh = state.station.add_mesh(Mesh::default());
        let empty = state
            .station
            .add_object("Empty", ObjectKind::Part, Pose::IDENTITY, Some(empty_mesh))
            .unwrap();
        let carried = add_block(
            &mut state,
            "Carried",
            ObjectKind::Part,
            at.transform_point(DVec3::new(0.0, 0.0, 150.0)),
            20.0,
        );
        state.station.set_parent(carried, Some(link6)).unwrap();
        let hidden = add_block(
            &mut state,
            "Hidden",
            ObjectKind::Part,
            DVec3::new(3000.0, 0.0, 0.0),
            20.0,
        );
        state.station.object_mut(hidden).unwrap().display.visible = false;
        let entries = bodies(&state);
        let reason = |id: ObjectId| {
            entries
                .iter()
                .find(|b| b.object == Some(id))
                .and_then(|b| b.unchecked)
        };
        assert_eq!(reason(ghost), Some(Unchecked::NoShape));
        assert_eq!(reason(empty), Some(Unchecked::NoShape));
        assert_eq!(reason(carried), Some(Unchecked::MovesWithArm));
        assert_eq!(reason(hidden), Some(Unchecked::Hidden));
        assert!(
            entries
                .iter()
                .filter(|b| b.key.is_robot())
                .all(|b| b.unchecked.is_none())
        );
        // Limited to any of them, the check would turn every pair off and
        // read as clear: refused, for a run and for the pose.
        for id in [ghost, empty, carried, hidden] {
            let only = CollisionOptions {
                bodies: Some(vec![BodyKey::Object(id.0)]),
                ..CollisionOptions::default()
            };
            let err = check_run(&state, &traj, &only, None).unwrap_err();
            assert!(err.contains("is not in the collision check"), "{err}");
            assert!(check_current_pose(&state, &only).is_err());
        }
        // The tool when the tip clearance leaves none of it.
        let no_tool = CollisionOptions {
            bodies: Some(vec![BodyKey::Tool]),
            tip_clearance_mm: 400.0,
            ..CollisionOptions::default()
        };
        let err = check_run(&state, &traj, &no_tool, None).unwrap_err();
        assert!(err.contains("tip clearance leaves none"), "{err}");
        // With a body the scene holds among them, the check runs.
        let mixed = CollisionOptions {
            bodies: Some(vec![BodyKey::Tool, BodyKey::Link(3)]),
            ..CollisionOptions::default()
        };
        assert!(check_run(&state, &traj, &mixed, None).is_ok());
    }

    #[test]
    fn what_hangs_under_the_base_is_checked_and_under_the_arm_is_not() {
        let mut state = bare_robot(true);
        let robot = state.robot.as_ref().unwrap();
        let (base, link6) = (robot.base, robot.links[5]);
        let at = flange_at(&state, &[0.0; 6]);
        let traj = axis1_sweep(-0.3, 0.0, 15);
        let opts = CollisionOptions::default();
        let clamp = add_block(
            &mut state,
            "Clamp",
            ObjectKind::Obstacle,
            at.transform_point(DVec3::new(0.0, 0.0, 150.0)),
            20.0,
        );
        // Under the base (which stands still): checked where it is.
        state.station.set_parent(clamp, Some(base)).unwrap();
        let report = check_run(&state, &traj, &opts, None).unwrap();
        assert_eq!(report.events.len(), 1, "{:?}", report.events);
        assert_eq!(report.events[0].b, "Clamp");
        // Under link 6, it moves with the arm: left out.
        state.station.set_parent(clamp, Some(link6)).unwrap();
        let report = check_run(&state, &traj, &opts, None).unwrap();
        assert!(report.events.is_empty(), "{:?}", report.events);
        // Under the tool: the same.
        let tool = state.robot.as_ref().unwrap().tool_object.unwrap();
        state.station.set_parent(clamp, Some(tool)).unwrap();
        let report = check_run(&state, &traj, &opts, None).unwrap();
        assert!(report.events.is_empty(), "{:?}", report.events);
    }

    #[test]
    fn progress_counts_chunks_and_cancel_stops_the_check() {
        let mut state = bare_robot(true);
        let at = flange_at(&state, &[0.0; 6]);
        add_block(
            &mut state,
            "Clamp",
            ObjectKind::Obstacle,
            at.transform_point(DVec3::new(0.0, 0.0, 150.0)),
            20.0,
        );
        let traj = axis1_sweep(-0.3, 0.0, 60);
        let opts = CollisionOptions::default();
        let progress = Progress::new();
        let done = check_run(&state, &traj, &opts, Some(&progress)).unwrap();
        assert!(!done.stopped);
        assert_eq!(done.events.len(), 1);
        assert_eq!(progress.fraction(), Some(1.0));
        assert_eq!(progress.phase(), tw(W::CollisionPhaseChecking));
        // Cancelled before it starts: a stopped report with nothing in it.
        let cancelled = Progress::new();
        cancelled.cancel();
        let stopped = check_run(&state, &traj, &opts, Some(&cancelled)).unwrap();
        assert!(stopped.stopped);
        assert!(stopped.events.is_empty(), "{:?}", stopped.events);
    }

    #[test]
    fn no_robot_is_an_actionable_refusal() {
        let state = AppState::default();
        let err = check_run(
            &state,
            &axis1_sweep(0.0, 1.0, 2),
            &CollisionOptions::default(),
            None,
        )
        .unwrap_err();
        assert!(err.contains("no robot"), "{err}");
        assert!(scene_for(&state, &CollisionOptions::default()).is_none());
        let app = AppAutomation::new(demo_with_tool());
        let err = check_last_run(&app, &CollisionOptions::default(), None).unwrap_err();
        assert!(err.contains("simulate first"), "{err}");
    }
}
