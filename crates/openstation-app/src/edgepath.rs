//! Paths from edges: the user picks edges of parts in the 3D view (one
//! click takes the whole loop around a face, or single edges), chooses the
//! direction, where to start, lead-in and lead-out, overlap, approach and
//! depart heights, speeds and zones, and OpenStation makes the targets and
//! the moves — a new path of the station program, or a new procedure in a
//! module of the opened backup. One undo step either way.
//!
//! Edges come from [`station_model::curves`] (exact arcs where the part
//! came from CAD or was built here); the moves from
//! [`station_model::toolpath::plan`]. A target is the tool frame there
//! (Z into the worked face), as everywhere in the station
//! (`robot::flange_pose_for_target`).

use crate::i18n::{WorkText as W, tw};
use crate::imported::{CellError, FrameRef};
use crate::journal::Step;
use crate::paths::fill;
use crate::program::{self, MoveKind, PathCall, PathInstruction, ProgramPath, ProgramRow};
use crate::state::AppState;
use glam::{DVec2, DVec3};
use kine::ik;
use station_model::curves::{CurveShape, Curves, EdgeCurve};
use station_model::scene::{MeshId, ObjectId, ObjectKind, Pose, TargetId};
use station_model::toolpath::{self, Contour, MoveType, PlannedMove, Role, Seg, ToolpathOptions};
use std::collections::HashMap;

/// Edge ends closer than this (mm) join.
pub const JOIN_MM: f64 = 0.05;

/// How near the pointer an edge is picked (pixels).
pub const PICK_PX: f64 = 8.0;

/// One picked edge curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgePick {
    /// The part.
    pub object: ObjectId,
    /// The curve's index in the part's curves.
    pub curve: usize,
    /// Where it was clicked (world): a closed contour starts here.
    pub point: DVec3,
    /// Out of the face the tool works on (world, unit).
    pub side: DVec3,
}

/// Which way the tool runs along a contour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Counter-clockwise seen from the tool.
    Ccw,
    /// Clockwise seen from the tool.
    Cw,
    /// As the edges were found: an open chain from the end nearer the
    /// click.
    AsPicked,
    /// The other way.
    Reversed,
}

impl Direction {
    /// Every choice.
    pub const ALL: [Self; 4] = [Self::Ccw, Self::Cw, Self::AsPicked, Self::Reversed];
}

/// Everything the Path from edges panel sets.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgePathSettings {
    /// Leads, overlap, approach and depart, tool orientation.
    pub toolpath: ToolpathOptions,
    /// Which way round.
    pub direction: Direction,
    /// A closed contour starts where it was clicked (else where its edges
    /// start).
    pub start_at_pick: bool,
    /// Speed along the contour and the leads.
    pub process_speed: String,
    /// Zone along the contour.
    pub process_zone: String,
    /// Speed of the approach and depart.
    pub travel_speed: String,
    /// Zone of the approach and depart.
    pub travel_zone: String,
    /// The station work object the targets go in (`None`: the world).
    pub frame: Option<ObjectId>,
    /// The path's (procedure's) name; empty: the next free `Path_N`.
    pub name: String,
    /// A speed and zone for each section (a process template's); `None`:
    /// the process speed on the leads and the contour, the travel speed on
    /// the approach and depart.
    pub roles: Option<RoleMotions>,
}

/// A section's speed and zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionMotion {
    /// Speed data name.
    pub speed: String,
    /// Zone data name.
    pub zone: String,
}

impl SectionMotion {
    /// A section moving at `speed` with `zone`.
    #[must_use]
    pub fn new(speed: &str, zone: &str) -> Self {
        Self {
            speed: speed.to_owned(),
            zone: zone.to_owned(),
        }
    }
}

/// The speed and zone of each section of a contour's moves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleMotions {
    /// Toward the start and down onto it.
    pub approach: SectionMotion,
    /// The lead-in.
    pub lead_in: SectionMotion,
    /// Along the contour (the cut, the weld, the bead).
    pub process: SectionMotion,
    /// The lead-out.
    pub lead_out: SectionMotion,
    /// Up and away.
    pub depart: SectionMotion,
}

impl RoleMotions {
    /// The section of a move's role.
    #[must_use]
    pub fn of(&self, role: Role) -> &SectionMotion {
        match role {
            Role::Approach => &self.approach,
            Role::LeadIn => &self.lead_in,
            Role::Process => &self.process,
            Role::LeadOut => &self.lead_out,
            Role::Depart => &self.depart,
        }
    }

    /// The section of a move's role, to change.
    pub fn of_mut(&mut self, role: Role) -> &mut SectionMotion {
        match role {
            Role::Approach => &mut self.approach,
            Role::LeadIn => &mut self.lead_in,
            Role::Process => &mut self.process,
            Role::LeadOut => &mut self.lead_out,
            Role::Depart => &mut self.depart,
        }
    }
}

impl Default for EdgePathSettings {
    fn default() -> Self {
        Self {
            toolpath: ToolpathOptions::default(),
            direction: Direction::Ccw,
            start_at_pick: true,
            process_speed: "v100".to_owned(),
            process_zone: "z1".to_owned(),
            travel_speed: "v1000".to_owned(),
            travel_zone: "z20".to_owned(),
            frame: None,
            name: String::new(),
            roles: None,
        }
    }
}

/// Where a path goes in an opened backup.
#[derive(Debug, Clone, PartialEq)]
pub struct BackupTarget {
    /// The module (index into the cell's modules).
    pub module: usize,
    /// The tool the moves use (a name the task declares, or `tool0`).
    pub tool: String,
    /// The work object (index into the cell's frames; `None`: `wobj0`).
    pub frame: Option<usize>,
}

/// Where along an edge segment an extra instruction or procedure call from
/// another module is inserted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HookPoint {
    /// Before moving to the approach point above the edge.
    BeforeApproach,
    /// Right after reaching the safe approach height above the edge.
    AfterApproach,
    /// At the start/pierce point right before the lead-in move.
    BeforeLeadIn,
    /// Right after the lead-in finishes (at the edge start, before process).
    AfterLeadIn,
    /// At the edge end right before the lead-out move.
    BeforeLeadOut,
    /// Right after the lead-out finishes (before departing up).
    AfterLeadOut,
    /// After retracting to the depart height.
    AfterDepart,
}

impl HookPoint {
    /// Every hook point in execution order along an edge segment.
    pub const ALL: [Self; 7] = [
        Self::BeforeApproach,
        Self::AfterApproach,
        Self::BeforeLeadIn,
        Self::AfterLeadIn,
        Self::BeforeLeadOut,
        Self::AfterLeadOut,
        Self::AfterDepart,
    ];
}

/// An extra RAPID instruction or procedure call from another module attached
/// to a specific hook point of an edge segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeInstruction {
    /// Where along this edge segment the instruction runs.
    pub hook: HookPoint,
    /// RAPID statement or procedure call (e.g. `TorchOn;`, `WaitTime 0.2;`,
    /// `SetDO doGas, 1;`). A trailing `;` is added automatically when omitted.
    pub statement: String,
}

/// One picked edge (straight line or circular arc) or loop/chain inside a
/// multi-edge single path, with its own lead-in/out, process settings, and
/// optional instructions/calls from other modules.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeSegmentSpec {
    /// The picked edge curve(s) for this segment (1 straight/circular edge,
    /// or a face loop).
    pub picks: Vec<EdgePick>,
    /// Per-edge lead-in/out, overlap, approach, depart, direction, speeds,
    /// zones, offsets, and approximation.
    pub settings: EdgePathSettings,
    /// Extra instructions or external-module procedure calls around this edge.
    pub instructions: Vec<EdgeInstruction>,
}

/// A resolved instruction placed at a move boundary of a planned path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedInstruction {
    /// Index of the move in `MultiEdgePathPlan::plan.moves` immediately
    /// before which this instruction runs (`== moves.len()` means at the end).
    pub before_move: usize,
    /// Normalized statement text.
    pub statement: String,
}

/// Per-segment summary inside a [`MultiEdgePathPlan`].
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeSegmentPlanSummary {
    /// Number of contours built from this segment's picks.
    pub contours: usize,
    /// Slice of `plan.moves` belonging to this segment.
    pub move_range: std::ops::Range<usize>,
    /// Total contour length (mm) of this segment.
    pub length_mm: f64,
    /// Number of non-empty instructions attached to this segment.
    pub instructions: usize,
}

/// Planned single path built from one or more [`EdgeSegmentSpec`]s, each with
/// its own leads, approach/depart, speeds/zones, and injected instructions.
#[derive(Debug, Clone, PartialEq)]
pub struct MultiEdgePathPlan {
    /// Combined contours, moves, and continuous IK reach check.
    pub plan: EdgePathPlan,
    /// Per-segment move slices and lengths, aligned with the input segments.
    pub segments: Vec<EdgeSegmentPlanSummary>,
    /// Motion speed/zone per planned move (each segment can use its own).
    pub motion_props: Vec<(String, String)>,
    /// All injected instructions in execution order.
    pub instructions: Vec<PlannedInstruction>,
}

/// The planned path, before anything is created.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgePathPlan {
    /// The contours followed, in order, directed and started.
    pub contours: Vec<Contour>,
    /// The moves (tool frames, world).
    pub moves: Vec<PlannedMove>,
    /// Per move: the robot reaches it (and its circle point) — `None`
    /// without a robot.
    pub reach: Option<Vec<bool>>,
}

impl EdgePathPlan {
    /// Moves the robot cannot reach.
    #[must_use]
    pub fn unreachable(&self) -> usize {
        self.reach
            .as_ref()
            .map_or(0, |r| r.iter().filter(|ok| !**ok).count())
    }
}

/// What [`AppState::create_edge_path`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedPath {
    /// The path's (procedure's) name.
    pub name: String,
    /// Its index in the station program (`None` in a backup).
    pub index: Option<usize>,
    /// Targets created.
    pub targets: usize,
    /// Moves written.
    pub moves: usize,
    /// Moves the robot cannot reach.
    pub unreachable: usize,
    /// The section of each move (multi-edge paths; empty otherwise).
    pub roles: Vec<station_model::toolpath::Role>,
}

impl AppState {
    /// Build (once per mesh) the edge curves of every visible part.
    pub fn ensure_edge_curves(&mut self) {
        let wanted: Vec<MeshId> = self
            .station
            .objects()
            .iter()
            .filter(|o| {
                o.display.visible
                    && !matches!(
                        o.kind,
                        ObjectKind::Robot | ObjectKind::RobotLink | ObjectKind::Tool
                    )
            })
            .filter_map(|o| o.mesh)
            .filter(|m| !self.curve_cache.contains_key(&m.0))
            .collect();
        for mesh in wanted {
            if let Some(m) = self.station.mesh(mesh) {
                let curves = Curves::build(m, self.station.circles(mesh));
                self.curve_cache.insert(mesh.0, curves);
            }
        }
    }

    /// The edge curves built so far, by mesh index.
    #[must_use]
    pub fn edge_curves(&self) -> &HashMap<usize, Curves> {
        &self.curve_cache
    }

    /// A curve of `object` with its world pose.
    fn curve_of(&self, object: ObjectId, curve: usize) -> Option<(&Curves, &EdgeCurve, Pose)> {
        let mesh = self.station.object(object)?.mesh?;
        let set = self.curve_cache.get(&mesh.0)?;
        let c = set.curves.get(curve)?;
        Some((set, c, self.station.world_pose(object)?))
    }

    /// The edge under a viewport pixel. Its face is the one beside it that
    /// faces the viewer most.
    pub fn pick_edge(&mut self, pixel: DVec2, size: DVec2) -> Option<EdgePick> {
        self.ensure_edge_curves();
        let hit = viewport::edges::pick_curve(
            &self.station,
            &self.curve_cache,
            &self.camera,
            pixel,
            size,
            PICK_PX,
        )?;
        let toward = (self.camera.eye() - hit.point).normalize_or(DVec3::Z);
        let side = self
            .face_side(hit.object, hit.curve, hit.point, toward)
            .or(hit.surface)
            .unwrap_or(toward);
        Some(EdgePick {
            object: hit.object,
            curve: hit.curve,
            point: hit.point,
            side,
        })
    }

    /// The edge of `object` passing nearest a world point, its face the
    /// one beside it facing `toward` most: a pick made without the
    /// pointer (scripts, tests, the automation hook).
    pub fn edge_near(&mut self, object: ObjectId, point: DVec3, toward: DVec3) -> Option<EdgePick> {
        self.ensure_edge_curves();
        let mesh = self.station.object(object)?.mesh?;
        let world = self.station.world_pose(object)?;
        let set = self.curve_cache.get(&mesh.0)?;
        let local = world.inverse().transform_point(point);
        let (curve, _) = set
            .curves
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let d = c
                    .segments()
                    .map(|(a, b)| {
                        let ab = b - a;
                        let l2 = ab.length_squared();
                        let t = if l2 > 0.0 {
                            ((local - a).dot(ab) / l2).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        (a + ab * t).distance(local)
                    })
                    .fold(f64::INFINITY, f64::min);
                (i, d)
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        let side = self.face_side(object, curve, point, toward)?;
        Some(EdgePick {
            object,
            curve,
            point,
            side,
        })
    }

    /// The normal of the face beside a curve, near `point`, that points
    /// most along `toward` (world).
    fn face_side(
        &self,
        object: ObjectId,
        curve: usize,
        point: DVec3,
        toward: DVec3,
    ) -> Option<DVec3> {
        let (set, c, world) = self.curve_of(object, curve)?;
        let local = world.inverse().transform_point(point);
        let k = c
            .points
            .iter()
            .enumerate()
            .min_by(|a, b| a.1.distance(local).total_cmp(&b.1.distance(local)))
            .map(|(k, _)| k)?;
        let node = *c.nodes.get(k)?;
        let n = set.normal_near(node, world.rotation.inverse() * toward)?;
        Some((world.rotation * n).normalize_or(toward))
    }

    /// The whole loop (or open chain) around the face a picked edge
    /// borders, as picks in order, the picked edge first.
    #[must_use]
    pub fn edge_loop(&self, pick: &EdgePick) -> Vec<EdgePick> {
        let Some((set, _, world)) = self.curve_of(pick.object, pick.curve) else {
            return vec![*pick];
        };
        let side = world.rotation.inverse() * pick.side;
        set.loop_of(pick.curve, JOIN_MM, side)
            .into_iter()
            .map(|curve| EdgePick {
                curve,
                point: if curve == pick.curve {
                    pick.point
                } else {
                    set.curves
                        .get(curve)
                        .map_or(pick.point, |c| world.transform_point(c.start()))
                },
                ..*pick
            })
            .collect()
    }

    /// World points along a picked curve, for drawing it.
    #[must_use]
    pub fn edge_points(&self, pick: &EdgePick) -> Vec<DVec3> {
        let Some((_, c, world)) = self.curve_of(pick.object, pick.curve) else {
            return Vec::new();
        };
        let mut pts: Vec<DVec3> = c.points.iter().map(|p| world.transform_point(*p)).collect();
        if c.closed
            && let Some(first) = pts.first().copied()
        {
            pts.push(first);
        }
        pts
    }

    /// One picked curve as a contour piece in world coordinates: a line,
    /// an exact arc (from the part's circle), or a polyline; with the
    /// normal of the worked face at each point.
    fn edge_piece(&self, pick: &EdgePick) -> Option<Contour> {
        let (set, c, world) = self.curve_of(pick.object, pick.curve)?;
        let mesh = self.station.object(pick.object)?.mesh?;
        let side_local = world.rotation.inverse() * pick.side;
        let normal = |node: usize| {
            set.normal_near(node, side_local)
                .map_or(pick.side, |n| (world.rotation * n).normalize_or(pick.side))
        };
        let wp = |p: DVec3| world.transform_point(p);
        let first_node = *c.nodes.first()?;
        let last_node = if c.closed {
            first_node
        } else {
            *c.nodes.last()?
        };
        if c.points.len() < 2 {
            return None;
        }
        match c.shape {
            CurveShape::Line => Some(Contour {
                start: wp(c.start()),
                segs: vec![Seg::Line { to: wp(c.end()) }],
                normals: vec![normal(first_node), normal(last_node)],
            }),
            CurveShape::Arc { circle } => {
                let circ = self.station.circles(mesh).get(circle)?;
                let centre = wp(circ.centre);
                let axis = (world.rotation * circ.axis).normalize_or(DVec3::Z);
                let mut pts: Vec<DVec3> = c.points.iter().map(|p| wp(*p)).collect();
                if c.closed {
                    pts.push(pts[0]);
                }
                let turn = toolpath::turned_angle(&pts, centre, axis);
                let (start, end) = (pts[0], *pts.last()?);
                Some(Contour {
                    start,
                    segs: vec![toolpath::arc_seg(centre, axis, start, end, turn)],
                    normals: vec![normal(first_node), normal(last_node)],
                })
            }
            CurveShape::Polyline => {
                let mut segs = Vec::with_capacity(c.points.len());
                let mut normals = vec![normal(first_node)];
                for k in 1..c.points.len() {
                    segs.push(Seg::Line {
                        to: wp(c.points[k]),
                    });
                    normals.push(normal(c.nodes.get(k).copied().unwrap_or(first_node)));
                }
                if c.closed {
                    segs.push(Seg::Line {
                        to: wp(c.points[0]),
                    });
                    normals.push(normal(first_node));
                }
                Some(Contour {
                    start: wp(c.points[0]),
                    segs,
                    normals,
                })
            }
        }
    }

    /// The picked edges as contours: pieces joined end to end (in pick
    /// order where they do not touch), each turned the chosen way and, if
    /// closed, started at its click.
    ///
    /// # Errors
    /// A sentence when nothing usable is picked.
    pub fn edge_contours(
        &self,
        picks: &[EdgePick],
        s: &EdgePathSettings,
    ) -> Result<Vec<Contour>, String> {
        let mut left: Vec<(usize, Contour)> = picks
            .iter()
            .enumerate()
            .filter_map(|(i, p)| self.edge_piece(p).map(|c| (i, c)))
            .collect();
        if left.is_empty() {
            return Err(tw(W::NoEdgesPicked).to_owned());
        }
        let closes = |c: &Contour| !c.segs.is_empty() && c.end().distance(c.start) <= JOIN_MM;
        let mut out = Vec::new();
        while !left.is_empty() {
            let (first, mut chain) = left.remove(0);
            loop {
                if closes(&chain) {
                    break;
                }
                let (start, end) = (chain.start, chain.end());
                let near = |a: DVec3, b: DVec3| a.distance(b) <= JOIN_MM;
                if let Some(k) = left
                    .iter()
                    .position(|(_, p)| near(p.start, end) || near(p.end(), end))
                {
                    let (_, p) = left.remove(k);
                    let p = if near(p.start, end) { p } else { p.reversed() };
                    append(&mut chain, &p);
                    continue;
                }
                if let Some(k) = left
                    .iter()
                    .position(|(_, p)| near(p.end(), start) || near(p.start, start))
                {
                    let (_, p) = left.remove(k);
                    let mut p = if near(p.end(), start) {
                        p
                    } else {
                        p.reversed()
                    };
                    append(&mut p, &chain);
                    chain = p;
                    continue;
                }
                break;
            }
            // Close exactly.
            if closes(&chain)
                && let Some(last) = chain.segs.last_mut()
            {
                let start = chain.start;
                match last {
                    Seg::Line { to } | Seg::Arc { to, .. } => *to = start,
                }
            }
            let clicked = picks.get(first).map_or(chain.start, |p| p.point);
            out.push(directed(chain, clicked, s));
        }
        Ok(out)
    }

    /// Plan the moves for the picked edges, and check the robot reaches
    /// them with its flange as the tool (a station program's `tool0`),
    /// seeded move to move from its current joints.
    ///
    /// # Errors
    /// A sentence when nothing usable is picked or an option is out of
    /// range.
    pub fn plan_edge_path(
        &self,
        picks: &[EdgePick],
        s: &EdgePathSettings,
    ) -> Result<EdgePathPlan, String> {
        let tool = self.robot.as_ref().map_or(Pose::IDENTITY, |r| r.tframe());
        self.plan_edge_path_with(picks, s, tool)
    }

    /// As [`AppState::plan_edge_path`], the reach checked for a tool whose
    /// TCP is `tool` in the flange frame (a backup tool's `tframe`).
    ///
    /// # Errors
    /// As [`AppState::plan_edge_path`].
    pub fn plan_edge_path_with(
        &self,
        picks: &[EdgePick],
        s: &EdgePathSettings,
        tool: Pose,
    ) -> Result<EdgePathPlan, String> {
        let tool_inv = tool.inverse();
        let contours = self.edge_contours(picks, s)?;
        let moves = toolpath::plan(&contours, &s.toolpath).map_err(|e| e.to_string())?;
        let reach = self.robot.as_ref().map(|robot| {
            let base = self
                .station
                .world_pose(robot.base)
                .unwrap_or(Pose::IDENTITY)
                .inverse();
            let mut seed = robot.joints;
            let mut reaches = |tcp: Pose| -> bool {
                let flange = base.compose(tcp.compose(tool_inv));
                match ik::nearest_to_seed(&robot.model, &flange, &seed) {
                    Ok(Some(sol)) => {
                        seed = sol.joints;
                        true
                    }
                    _ => false,
                }
            };
            moves
                .iter()
                .map(|m| {
                    let via = match m.kind {
                        MoveType::Circular { via } => reaches(via),
                        _ => true,
                    };
                    reaches(m.to) && via
                })
                .collect()
        });
        Ok(EdgePathPlan {
            contours,
            moves,
            reach,
        })
    }

    /// The path's name: the one asked for, checked, or the next free one.
    fn edge_path_name(&self, s: &EdgePathSettings) -> Result<String, String> {
        let name = s.name.trim();
        if name.is_empty() {
            return Ok(self.unique_path_name("Path"));
        }
        if let Some(problem) = self.program.path_name_problem(name, None) {
            return Err(problem.to_string());
        }
        if self.name_in_use(name) {
            return Err(fill(tw(W::NameTaken), &[&name]));
        }
        Ok(name.to_owned())
    }

    /// Make the planned path in the station program: a target per point
    /// (in the chosen work object) and a move per planned move — joint to
    /// above the start, linear down, the leads and the contour at the
    /// process speed, fine points where the tool must stop. One undo step.
    ///
    /// # Errors
    /// A sentence when nothing usable is picked, an option is out of
    /// range, the name is not free, or the work object is not one.
    pub fn create_edge_path(
        &mut self,
        picks: &[EdgePick],
        s: &EdgePathSettings,
    ) -> Result<CreatedPath, String> {
        let plan = self.plan_edge_path(picks, s)?;
        let name = self.edge_path_name(s)?;
        // Checked before anything is added: nothing below can fail.
        let frame_world = match s.frame {
            None => Pose::IDENTITY,
            Some(f) => {
                self.local_in_frame(Pose::IDENTITY, Some(f))?;
                self.station.world_pose(f).unwrap_or(Pose::IDENTITY)
            }
        };
        let to_local = frame_world.inverse();
        let before = self.program.clone();
        let mut created: Vec<TargetId> = Vec::new();
        let mut rows = Vec::with_capacity(plan.moves.len());
        let last = plan.moves.len().saturating_sub(1);
        for (k, m) in plan.moves.iter().enumerate() {
            let mut add = |state: &mut Self, tool: Pose| -> TargetId {
                let local = to_local.compose(tool);
                let target_name = state.new_target_name();
                let id = state.station.add_target(target_name, local, s.frame);
                created.push(id);
                id
            };
            let kind = match m.kind {
                MoveType::Joint => MoveKind::Joint,
                MoveType::Linear => MoveKind::Linear,
                MoveType::Circular { via } => MoveKind::Circular {
                    via: add(self, via),
                },
            };
            let target = add(self, m.to);
            let (speed, zone) = motion(m, k == last, s);
            rows.push(ProgramRow {
                target,
                kind,
                speed,
                zone,
            });
        }
        let moves = rows.len();
        let mut path = ProgramPath::new(name.clone());
        path.rows = rows;
        self.program.paths.push(path);
        let targets = created.len();
        let mut undo = vec![Step::Program(Box::new(before))];
        undo.extend(created.into_iter().map(Step::RemoveTarget));
        self.journal.record(
            Step::Batch(undo),
            fill(tw(W::JournalEdgePath), &[&name]),
            None,
        );
        Ok(CreatedPath {
            name,
            index: Some(self.program.paths.len() - 1),
            targets,
            moves,
            unreachable: plan.unreachable(),
            roles: Vec::new(),
        })
    }

    /// Make the planned path in the opened backup: a new procedure with
    /// its own robtargets in a module, using the chosen tool and work
    /// object; configurations from the modeled robot where it reaches.
    /// One edit of the backup (one undo step).
    ///
    /// # Errors
    /// A sentence when there is no backup, nothing usable is picked, the
    /// name is taken, the tool or work object is unknown, or the program
    /// would stop building.
    pub fn create_edge_path_in_backup(
        &mut self,
        picks: &[EdgePick],
        s: &EdgePathSettings,
        into: &BackupTarget,
    ) -> Result<CreatedPath, String> {
        let Some(cell) = self.cell.as_ref() else {
            return Err(tw(W::NoBackup).to_owned());
        };
        let tool = self
            .backup_tool(&into.tool)
            .ok_or_else(|| fill(tw(W::UnknownTool), &[&into.tool]))?;
        let plan = self.plan_edge_path_with(picks, s, tool.1)?;
        let name = if s.name.trim().is_empty() {
            (1u32..)
                .map(|k| format!("Path_{}", k * 10))
                .find(|n| cell.name_free(n))
                .unwrap_or_else(|| "Path_OS".to_owned())
        } else {
            s.name.trim().to_owned()
        };
        program::check_ident(&name).map_err(|e| e.to_string())?;
        if !cell.name_free(&name) {
            return Err(fill(tw(W::NameTaken), &[&name]));
        }
        let (wobj, frame_world) = match into.frame {
            None => ("wobj0".to_owned(), Pose::IDENTITY),
            Some(i) => {
                let f = cell
                    .build
                    .frames
                    .get(i)
                    .ok_or_else(|| tw(W::NotAWorkObject).to_owned())?;
                (f.name.clone(), f.world)
            }
        };
        if cell.modules.get(into.module).is_none() {
            return Err(tw(W::NoSuchModule).to_owned());
        }
        // Configurations: the modeled robot, seeded move to move.
        let base = cell.base.inverse();
        let tool_inv = tool.1.inverse();
        let model = cell.robot().clone();
        let mut seed = self.robot.as_ref().map_or([0.0; 6], |r| r.joints);
        let mut conf_of = |tcp: Pose| -> [i32; 4] {
            let flange = base.compose(tcp.compose(tool_inv));
            match ik::nearest_to_seed(&model, &flange, &seed) {
                Ok(Some(sol)) => {
                    seed = sol.joints;
                    [sol.conf.cf1, sol.conf.cf4, sol.conf.cf6, sol.conf.cfx]
                }
                _ => [0, 0, 0, 0],
            }
        };
        let to_local = frame_world.inverse();
        let mut data = String::new();
        let mut body = String::new();
        let mut count = 0usize;
        let mut taken: Vec<String> = Vec::new();
        let next_name = |cell: &crate::imported::ImportedCell, taken: &mut Vec<String>| {
            let n = (1u32..)
                .map(|k| format!("{name}_{}", k * 10))
                .find(|n| cell.name_free(n) && !taken.contains(n))
                .unwrap_or_else(|| format!("{name}_x"));
            taken.push(n.clone());
            n
        };
        let mut declare = |tcp: Pose, data: &mut String, taken: &mut Vec<String>| -> String {
            let n = next_name(cell, taken);
            let local = to_local.compose(tcp);
            let c = conf_of(tcp);
            data.push_str(&format!(
                "    CONST robtarget {n} := [{}, {}, [{}, {}, {}, {}], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];\n",
                program::fmt_pos(local.translation),
                program::fmt_orient(local.rotation),
                c[0],
                c[1],
                c[2],
                c[3]
            ));
            n
        };
        let last = plan.moves.len().saturating_sub(1);
        let wobj_arg = if wobj.eq_ignore_ascii_case("wobj0") {
            String::new()
        } else {
            format!(" \\WObj:={wobj}")
        };
        for (k, m) in plan.moves.iter().enumerate() {
            let (speed, zone) = motion(m, k == last, s);
            let line = match m.kind {
                MoveType::Joint => {
                    let to = declare(m.to, &mut data, &mut taken);
                    format!("MoveJ {to}, {speed}, {zone}, {}{wobj_arg};", tool.0)
                }
                MoveType::Linear => {
                    let to = declare(m.to, &mut data, &mut taken);
                    format!("MoveL {to}, {speed}, {zone}, {}{wobj_arg};", tool.0)
                }
                MoveType::Circular { via } => {
                    let v = declare(via, &mut data, &mut taken);
                    let to = declare(m.to, &mut data, &mut taken);
                    format!("MoveC {v}, {to}, {speed}, {zone}, {}{wobj_arg};", tool.0)
                }
            };
            body.push_str("        ");
            body.push_str(&line);
            body.push('\n');
            count += 1;
        }
        let data = format!("    ! {}\n{data}", fill(tw(W::RapidComment), &[&name]));
        let routine = format!("\n    PROC {name}()\n{body}    ENDPROC\n");
        let targets = taken.len();
        let what = fill(tw(W::BackupPathLog), &[&name, &count]);
        let cell = self
            .cell
            .as_mut()
            .ok_or_else(|| tw(W::NoBackup).to_owned())?;
        cell.add_routine(into.module, &data, &routine, &what)
            .map_err(|e: CellError| e.to_string())?;
        Ok(CreatedPath {
            name,
            index: None,
            targets,
            moves: count,
            unreachable: plan.unreachable(),
            roles: Vec::new(),
        })
    }

    /// A backup tool by name (`tool0` is the flange): its declared name
    /// and its TCP in the flange frame.
    #[must_use]
    pub fn backup_tool(&self, name: &str) -> Option<(String, Pose)> {
        let cell = self.cell.as_ref()?;
        cell.build
            .tools
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(name))
            .map(|t| (t.name.clone(), t.tframe))
            .or_else(|| {
                name.eq_ignore_ascii_case("tool0")
                    .then(|| ("tool0".to_owned(), Pose::IDENTITY))
            })
    }

    /// Where a path made in the opened backup goes unless the user says
    /// otherwise: the module, tool and work object the backup's own moves
    /// use most (ties to the first). `None` without a backup.
    #[must_use]
    pub fn backup_defaults(&self) -> Option<BackupTarget> {
        let cell = self.cell.as_ref()?;
        let mut modules: HashMap<usize, usize> = HashMap::new();
        let mut tools: HashMap<String, usize> = HashMap::new();
        let mut frames: HashMap<Option<usize>, usize> = HashMap::new();
        for m in &cell.build.moves {
            if let Some(at) = cell.build.routines.get(m.routine).and_then(|r| r.at) {
                *modules.entry(at.module).or_default() += 1;
            }
            if let Some((name, _)) = self.backup_tool(&m.tool) {
                *tools.entry(name).or_default() += 1;
            }
            let frame = match &m.frame {
                FrameRef::Frame(i) => Some(*i),
                FrameRef::World | FrameRef::Unresolved(_) => None,
            };
            *frames.entry(frame).or_default() += 1;
        }
        fn most<K: Ord>(counts: HashMap<K, usize>) -> Option<K> {
            counts
                .into_iter()
                .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
                .map(|(k, _)| k)
        }
        Some(BackupTarget {
            module: most(modules).unwrap_or(0),
            tool: most(tools).unwrap_or_else(|| "tool0".to_owned()),
            frame: most(frames).flatten(),
        })
    }

    /// The backup's work objects as frame references, for the panel.
    #[must_use]
    pub fn backup_frames(&self) -> Vec<(Option<usize>, String)> {
        let mut out = vec![(None, "wobj0".to_owned())];
        if let Some(cell) = &self.cell {
            for i in 0..cell.build.frames.len() {
                out.push((Some(i), cell.frame_name(&FrameRef::Frame(i))));
            }
        }
        out
    }

    /// Short geometry classification (`"Arc"`, `"Line"`, `"Curve"`, `"Loop"`)
    /// and total length (mm) for a segment's picked edges.
    #[must_use]
    pub fn edge_segment_summary(&self, picks: &[EdgePick]) -> (&'static str, f64) {
        let mut len = 0.0;
        let mut has_arc = false;
        let mut has_line = false;
        for p in picks {
            if let Some((_, c, world)) = self.curve_of(p.object, p.curve) {
                match c.shape {
                    CurveShape::Arc { .. } => has_arc = true,
                    CurveShape::Line => has_line = true,
                    CurveShape::Polyline => {}
                }
                for (a, b) in c.segments() {
                    len += world.transform_point(a).distance(world.transform_point(b));
                }
            }
        }
        let kind = if picks.len() > 1 {
            if has_arc && !has_line {
                "Arc loop"
            } else {
                "Loop"
            }
        } else if has_arc {
            "Arc"
        } else if has_line {
            "Line"
        } else {
            "Curve"
        };
        (kind, len)
    }

    /// Procedures available to call from other modules (in backup mode: every
    /// `PROC` across all modules with its module filename; in station mode:
    /// every station path).
    #[must_use]
    pub fn available_module_procs(&self) -> Vec<(String, String)> {
        if let Some(cell) = &self.cell {
            cell.build
                .routines
                .iter()
                .enumerate()
                .map(|(ri, r)| {
                    let module = cell
                        .routine_module(ri)
                        .and_then(|mi| cell.modules.get(mi))
                        .map_or_else(|| "module".to_owned(), |m| m.file_name.clone());
                    (r.name.clone(), module)
                })
                .collect()
        } else {
            self.program
                .paths
                .iter()
                .map(|p| (p.name.clone(), "Station".to_owned()))
                .collect()
        }
    }

    /// Plan a single path spanning multiple [`EdgeSegmentSpec`]s, each with
    /// its own lead-in/out, overlap, approach/depart, direction, speeds/zones,
    /// and custom instructions, checked against the station robot's active tool.
    ///
    /// # Errors
    /// A sentence when no segments are picked or any segment fails planning.
    pub fn plan_multi_edge_path(
        &self,
        segments: &[EdgeSegmentSpec],
    ) -> Result<MultiEdgePathPlan, String> {
        let tool = self.robot.as_ref().map_or(Pose::IDENTITY, |r| r.tframe());
        self.plan_multi_edge_path_with(segments, tool)
    }

    /// As [`AppState::plan_multi_edge_path`], checking reach for a tool whose
    /// TCP is `tool` in the flange frame.
    ///
    /// # Errors
    /// As [`AppState::plan_multi_edge_path`].
    pub fn plan_multi_edge_path_with(
        &self,
        segments: &[EdgeSegmentSpec],
        tool: Pose,
    ) -> Result<MultiEdgePathPlan, String> {
        if segments.is_empty() || segments.iter().all(|s| s.picks.is_empty()) {
            return Err(tw(W::NoEdgesPicked).to_owned());
        }
        let mut all_contours = Vec::new();
        let mut all_moves = Vec::new();
        let mut motion_props = Vec::new();
        let mut summaries = Vec::with_capacity(segments.len());
        let mut planned_instrs = Vec::new();

        for (seg_idx, seg) in segments.iter().enumerate() {
            if seg.picks.is_empty() {
                summaries.push(EdgeSegmentPlanSummary {
                    contours: 0,
                    move_range: all_moves.len()..all_moves.len(),
                    length_mm: 0.0,
                    instructions: 0,
                });
                continue;
            }
            let contours = self.edge_contours(&seg.picks, &seg.settings)?;
            let moves =
                toolpath::plan(&contours, &seg.settings.toolpath).map_err(|e| e.to_string())?;
            let base = all_moves.len();
            let seg_len: f64 = contours.iter().map(Contour::length).sum();
            let is_last_seg = seg_idx + 1 == segments.len();
            let last_move = moves.len().saturating_sub(1);
            for (k, m) in moves.iter().enumerate() {
                motion_props.push(motion(m, is_last_seg && k == last_move, &seg.settings));
            }
            // Place each instruction at its exact hook point inside this
            // segment, preserving hook order then user list order.
            let mut seg_hooks: Vec<(usize, HookPoint, usize, String)> = seg
                .instructions
                .iter()
                .enumerate()
                .filter_map(|(ord, ins)| {
                    let stmt = ins.statement.trim();
                    if stmt.is_empty() {
                        return None;
                    }
                    let at = base + hook_move_index(&moves, ins.hook);
                    Some((at, ins.hook, ord, stmt.to_owned()))
                })
                .collect();
            seg_hooks.sort_by_key(|(at, hook, ord, _)| (*at, *hook, *ord));
            let instr_count = seg_hooks.len();
            for (at, _, _, statement) in seg_hooks {
                planned_instrs.push(PlannedInstruction {
                    before_move: at,
                    statement,
                });
            }
            let end = base + moves.len();
            let seg_contours = contours.len();
            all_contours.extend(contours);
            all_moves.extend(moves);
            summaries.push(EdgeSegmentPlanSummary {
                contours: seg_contours,
                move_range: base..end,
                length_mm: seg_len,
                instructions: instr_count,
            });
        }
        if all_moves.is_empty() {
            return Err(tw(W::NoEdgesPicked).to_owned());
        }
        let tool_inv = tool.inverse();
        let reach = self.robot.as_ref().map(|robot| {
            let base = self
                .station
                .world_pose(robot.base)
                .unwrap_or(Pose::IDENTITY)
                .inverse();
            let mut seed = robot.joints;
            let mut reaches = |tcp: Pose| -> bool {
                let flange = base.compose(tcp.compose(tool_inv));
                match ik::nearest_to_seed(&robot.model, &flange, &seed) {
                    Ok(Some(sol)) => {
                        seed = sol.joints;
                        true
                    }
                    _ => false,
                }
            };
            all_moves
                .iter()
                .map(|m| {
                    let via = match m.kind {
                        MoveType::Circular { via } => reaches(via),
                        _ => true,
                    };
                    reaches(m.to) && via
                })
                .collect()
        });
        Ok(MultiEdgePathPlan {
            plan: EdgePathPlan {
                contours: all_contours,
                moves: all_moves,
                reach,
            },
            segments: summaries,
            motion_props,
            instructions: planned_instrs,
        })
    }

    /// Create ONE station path covering all picked [`EdgeSegmentSpec`]s, with
    /// each edge's own leads, approach/depart, speeds/zones, and injected
    /// calls/instructions. One undo step.
    ///
    /// # Errors
    /// When planning fails, the path name is taken, or the work object is
    /// invalid.
    pub fn create_multi_edge_path(
        &mut self,
        segments: &[EdgeSegmentSpec],
        path_name: &str,
        frame: Option<ObjectId>,
    ) -> Result<CreatedPath, String> {
        let multi = self.plan_multi_edge_path(segments)?;
        let name_cfg = EdgePathSettings {
            name: path_name.to_owned(),
            frame,
            ..EdgePathSettings::default()
        };
        let name = self.edge_path_name(&name_cfg)?;
        let frame_world = match frame {
            None => Pose::IDENTITY,
            Some(f) => {
                self.local_in_frame(Pose::IDENTITY, Some(f))?;
                self.station.world_pose(f).unwrap_or(Pose::IDENTITY)
            }
        };
        let to_local = frame_world.inverse();
        let before = self.program.clone();
        let mut created: Vec<TargetId> = Vec::new();
        let mut rows = Vec::with_capacity(multi.plan.moves.len());
        for (m, (speed, zone)) in multi.plan.moves.iter().zip(multi.motion_props.iter()) {
            let mut add = |state: &mut Self, tool: Pose| -> TargetId {
                let local = to_local.compose(tool);
                let target_name = state.new_target_name();
                let id = state.station.add_target(target_name, local, frame);
                created.push(id);
                id
            };
            let kind = match m.kind {
                MoveType::Joint => MoveKind::Joint,
                MoveType::Linear => MoveKind::Linear,
                MoveType::Circular { via } => MoveKind::Circular {
                    via: add(self, via),
                },
            };
            let target = add(self, m.to);
            rows.push(ProgramRow {
                target,
                kind,
                speed: speed.clone(),
                zone: zone.clone(),
            });
        }
        let moves = rows.len();
        let mut path = ProgramPath::new(name.clone());
        path.rows = rows;
        for ins in &multi.instructions {
            let bare = ins.statement.trim().trim_end_matches(';').trim();
            if let Some(callee_idx) = self.program.path_index(bare) {
                let callee_name = self.program.paths[callee_idx].name.clone();
                path.calls.push(PathCall {
                    at: ins.before_move.min(moves),
                    path: callee_name,
                });
            } else {
                path.instructions.push(PathInstruction {
                    at: ins.before_move.min(moves),
                    text: normalize_rapid_stmt(&ins.statement),
                });
            }
        }
        self.program.paths.push(path);
        let targets = created.len();
        let mut undo = vec![Step::Program(Box::new(before))];
        undo.extend(created.into_iter().map(Step::RemoveTarget));
        self.journal.record(
            Step::Batch(undo),
            fill(tw(W::JournalEdgePath), &[&name]),
            None,
        );
        Ok(CreatedPath {
            name,
            index: Some(self.program.paths.len() - 1),
            targets,
            moves,
            unreachable: multi.plan.unreachable(),
            roles: multi.plan.moves.iter().map(|m| m.role).collect(),
        })
    }

    /// Create ONE backup procedure covering all picked [`EdgeSegmentSpec`]s,
    /// with each edge's own leads, approach/depart, speeds/zones, and custom
    /// module procedure calls / RAPID instructions injected at exact hook
    /// points. One undo step.
    ///
    /// # Errors
    /// When there is no backup, planning fails, the name is taken, or the
    /// resulting RAPID fails to build.
    pub fn create_multi_edge_path_in_backup(
        &mut self,
        segments: &[EdgeSegmentSpec],
        path_name: &str,
        into: &BackupTarget,
    ) -> Result<CreatedPath, String> {
        self.create_multi_edge_path_in_backup_with(segments, path_name, into, "")
    }

    /// [Self::create_multi_edge_path_in_backup] with declarations of the
    /// caller's (extra_data, whole lines: a custom speeddata) put before
    /// the path's targets.
    ///
    /// # Errors
    /// As [Self::create_multi_edge_path_in_backup].
    pub fn create_multi_edge_path_in_backup_with(
        &mut self,
        segments: &[EdgeSegmentSpec],
        path_name: &str,
        into: &BackupTarget,
        extra_data: &str,
    ) -> Result<CreatedPath, String> {
        let Some(cell) = self.cell.as_ref() else {
            return Err(tw(W::NoBackup).to_owned());
        };
        let tool = self
            .backup_tool(&into.tool)
            .ok_or_else(|| fill(tw(W::UnknownTool), &[&into.tool]))?;
        let multi = self.plan_multi_edge_path_with(segments, tool.1)?;
        let name = if path_name.trim().is_empty() {
            (1u32..)
                .map(|k| format!("Path_{}", k * 10))
                .find(|n| cell.name_free(n))
                .unwrap_or_else(|| "Path_OS".to_owned())
        } else {
            path_name.trim().to_owned()
        };
        program::check_ident(&name).map_err(|e| e.to_string())?;
        if !cell.name_free(&name) {
            return Err(fill(tw(W::NameTaken), &[&name]));
        }
        let (wobj, frame_world) = match into.frame {
            None => ("wobj0".to_owned(), Pose::IDENTITY),
            Some(i) => {
                let f = cell
                    .build
                    .frames
                    .get(i)
                    .ok_or_else(|| tw(W::NotAWorkObject).to_owned())?;
                (f.name.clone(), f.world)
            }
        };
        if cell.modules.get(into.module).is_none() {
            return Err(tw(W::NoSuchModule).to_owned());
        }
        let base = cell.base.inverse();
        let tool_inv = tool.1.inverse();
        let model = cell.robot().clone();
        let mut seed = self.robot.as_ref().map_or([0.0; 6], |r| r.joints);
        let mut conf_of = |tcp: Pose| -> [i32; 4] {
            let flange = base.compose(tcp.compose(tool_inv));
            match ik::nearest_to_seed(&model, &flange, &seed) {
                Ok(Some(sol)) => {
                    seed = sol.joints;
                    [sol.conf.cf1, sol.conf.cf4, sol.conf.cf6, sol.conf.cfx]
                }
                _ => [0, 0, 0, 0],
            }
        };
        let to_local = frame_world.inverse();
        let mut data = String::new();
        let mut body = String::new();
        let mut count = 0usize;
        let mut taken: Vec<String> = Vec::new();
        let next_name = |cell: &crate::imported::ImportedCell, taken: &mut Vec<String>| {
            let n = (1u32..)
                .map(|k| format!("{name}_{}", k * 10))
                .find(|n| cell.name_free(n) && !taken.contains(n))
                .unwrap_or_else(|| format!("{name}_x"));
            taken.push(n.clone());
            n
        };
        let mut declare = |tcp: Pose, data: &mut String, taken: &mut Vec<String>| -> String {
            let n = next_name(cell, taken);
            let local = to_local.compose(tcp);
            let c = conf_of(tcp);
            data.push_str(&format!(
                "    CONST robtarget {n} := [{}, {}, [{}, {}, {}, {}], [9E9, 9E9, 9E9, 9E9, 9E9, 9E9]];\n",
                program::fmt_pos(local.translation),
                program::fmt_orient(local.rotation),
                c[0],
                c[1],
                c[2],
                c[3]
            ));
            n
        };
        let wobj_arg = if wobj.eq_ignore_ascii_case("wobj0") {
            String::new()
        } else {
            format!(" \\WObj:={wobj}")
        };
        let emit_instrs = |at: usize, body: &mut String| {
            for ins in &multi.instructions {
                if ins.before_move == at {
                    body.push_str("        ");
                    body.push_str(&normalize_rapid_stmt(&ins.statement));
                    body.push('\n');
                }
            }
        };
        for (k, (m, (speed, zone))) in multi
            .plan
            .moves
            .iter()
            .zip(multi.motion_props.iter())
            .enumerate()
        {
            emit_instrs(k, &mut body);
            let line = match m.kind {
                MoveType::Joint => {
                    let to = declare(m.to, &mut data, &mut taken);
                    format!("MoveJ {to}, {speed}, {zone}, {}{wobj_arg};", tool.0)
                }
                MoveType::Linear => {
                    let to = declare(m.to, &mut data, &mut taken);
                    format!("MoveL {to}, {speed}, {zone}, {}{wobj_arg};", tool.0)
                }
                MoveType::Circular { via } => {
                    let v = declare(via, &mut data, &mut taken);
                    let to = declare(m.to, &mut data, &mut taken);
                    format!("MoveC {v}, {to}, {speed}, {zone}, {}{wobj_arg};", tool.0)
                }
            };
            body.push_str("        ");
            body.push_str(&line);
            body.push('\n');
            count += 1;
        }
        emit_instrs(multi.plan.moves.len(), &mut body);
        let data = format!(
            "    ! {}\n{extra_data}{data}",
            fill(tw(W::RapidComment), &[&name])
        );
        let routine = format!("\n    PROC {name}()\n{body}    ENDPROC\n");
        let targets = taken.len();
        let what = fill(tw(W::BackupPathLog), &[&name, &count]);
        let cell = self
            .cell
            .as_mut()
            .ok_or_else(|| tw(W::NoBackup).to_owned())?;
        cell.add_routine(into.module, &data, &routine, &what)
            .map_err(|e: CellError| e.to_string())?;
        Ok(CreatedPath {
            name,
            index: None,
            targets,
            moves: count,
            unreachable: multi.plan.unreachable(),
            roles: Vec::new(),
        })
    }
}

/// Normalize a user-supplied RAPID statement so it ends with `;` (unless it is
/// a `!` comment).
fn normalize_rapid_stmt(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() || s.ends_with(';') || s.starts_with('!') {
        s.to_owned()
    } else {
        format!("{s};")
    }
}

/// Exact move index inside one segment's planned moves where `hook` fires.
fn hook_move_index(moves: &[PlannedMove], hook: HookPoint) -> usize {
    let n = moves.len();
    let after_all_approach = moves
        .iter()
        .rposition(|m| m.role == Role::Approach)
        .map_or(0, |i| i + 1);
    let first_lead_in = moves.iter().position(|m| m.role == Role::LeadIn);
    let after_lead_in = moves
        .iter()
        .rposition(|m| m.role == Role::LeadIn)
        .map(|i| i + 1);
    let first_process = moves.iter().position(|m| m.role == Role::Process);
    let after_process = moves
        .iter()
        .rposition(|m| m.role == Role::Process)
        .map(|i| i + 1);
    let first_lead_out = moves.iter().position(|m| m.role == Role::LeadOut);
    let after_lead_out = moves
        .iter()
        .rposition(|m| m.role == Role::LeadOut)
        .map(|i| i + 1);
    let first_depart = moves.iter().position(|m| m.role == Role::Depart);

    match hook {
        HookPoint::BeforeApproach => 0,
        HookPoint::AfterApproach => {
            if moves.first().is_some_and(|m| m.role == Role::Approach) {
                1.min(n)
            } else {
                0
            }
        }
        HookPoint::BeforeLeadIn => first_lead_in.unwrap_or(after_all_approach).min(n),
        HookPoint::AfterLeadIn => after_lead_in
            .or(first_process)
            .unwrap_or(after_all_approach)
            .min(n),
        HookPoint::BeforeLeadOut => first_lead_out
            .or(after_process)
            .or(first_depart)
            .unwrap_or(n)
            .min(n),
        HookPoint::AfterLeadOut => after_lead_out
            .or(after_process)
            .or(first_depart)
            .unwrap_or(n)
            .min(n),
        HookPoint::AfterDepart => n,
    }
}

/// Speed and zone of a planned move: the leads and the contour at the
/// process speed, approach and depart at the travel speed; fine where the
/// tool must stop and at the very end.
fn motion(m: &PlannedMove, last: bool, s: &EdgePathSettings) -> (String, String) {
    // A template's speed and zone for each section.
    if let Some(r) = &s.roles {
        let sec = r.of(m.role);
        let zone = if m.stop || last {
            "fine"
        } else {
            sec.zone.as_str()
        };
        return (sec.speed.clone(), zone.to_owned());
    }
    let process = matches!(m.role, Role::LeadIn | Role::Process | Role::LeadOut);
    let speed = if process {
        &s.process_speed
    } else {
        &s.travel_speed
    };
    let zone = if m.stop || last {
        "fine"
    } else if process {
        &s.process_zone
    } else {
        &s.travel_zone
    };
    (speed.clone(), zone.to_owned())
}

/// `tail` appended to `chain` (it starts where `chain` ends).
fn append(chain: &mut Contour, tail: &Contour) {
    chain.segs.extend_from_slice(&tail.segs);
    chain.normals.extend(tail.normals.iter().skip(1).copied());
}

/// Turn a contour the chosen way and start it where it was clicked.
fn directed(c: Contour, clicked: DVec3, s: &EdgePathSettings) -> Contour {
    let closed = c.is_closed();
    // An open chain runs from the end nearer the click.
    let near_end = !closed && c.end().distance(clicked) < c.start.distance(clicked);
    let mut c = match s.direction {
        Direction::AsPicked if near_end && s.start_at_pick => c.reversed(),
        Direction::Reversed if !(near_end && s.start_at_pick) => c.reversed(),
        Direction::Ccw | Direction::Cw => {
            let area = c.area_about(c.mean_normal());
            let ccw = area > 0.0;
            if area.abs() > 1e-9 && ccw != (s.direction == Direction::Ccw) {
                c.reversed()
            } else {
                c
            }
        }
        _ => c,
    };
    if closed && s.start_at_pick {
        c = c.started_at(clicked);
    }
    c
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::modeling::NewStation;
    use station_model::shapes::ShapeSpec;
    use station_model::toolpath::{Lead, LeadKind, Side};

    /// A new station with a 300 × 200 × 20 box on the table and a
    /// Ø60 cylinder on it; the box's top loop and the cylinder's top rim
    /// picked as a user would (top face side).
    fn station() -> (AppState, ObjectId, ObjectId) {
        let mut state = AppState::new_station(&NewStation::default()).unwrap();
        let (bx, _) = state
            .add_shape(
                &ShapeSpec::Box {
                    size: DVec3::new(300.0, 200.0, 20.0),
                },
                ObjectKind::Part,
                Pose::from_translation(DVec3::new(1400.0, -100.0, 720.0)),
            )
            .unwrap();
        let (cyl, _) = state
            .add_shape(
                &ShapeSpec::Cylinder {
                    radius: 30.0,
                    height: 40.0,
                },
                ObjectKind::Part,
                Pose::from_translation(DVec3::new(1550.0, 0.0, 740.0)),
            )
            .unwrap();
        state.ensure_edge_curves();
        (state, bx, cyl)
    }

    /// The curve of `object` passing through `p` (world), its face the
    /// top one.
    fn pick_at(state: &mut AppState, object: ObjectId, p: DVec3) -> EdgePick {
        state.edge_near(object, p, DVec3::Z).unwrap()
    }

    #[test]
    fn one_click_takes_the_top_loop_of_a_box() {
        let (mut state, bx, _) = station();
        // The front top edge, clicked at its middle.
        let pick = pick_at(&mut state, bx, DVec3::new(1550.0, -100.0, 740.0));
        assert!((pick.side - DVec3::Z).length() < 1e-9);
        let lp = state.edge_loop(&pick);
        assert_eq!(lp.len(), 4, "the four top edges");
        let s = EdgePathSettings::default();
        let contours = state.edge_contours(&lp, &s).unwrap();
        assert_eq!(contours.len(), 1);
        let c = &contours[0];
        assert!(c.is_closed());
        assert!((c.length() - 1000.0).abs() < 1e-6);
        // Started at the click, counter-clockwise seen from above.
        assert!((c.start - DVec3::new(1550.0, -100.0, 740.0)).length() < 1e-6);
        assert!(c.area_about(DVec3::Z) > 0.0);
        let cw = EdgePathSettings {
            direction: Direction::Cw,
            ..EdgePathSettings::default()
        };
        let c2 = &state.edge_contours(&lp, &cw).unwrap()[0];
        assert!(c2.area_about(DVec3::Z) < 0.0);
        assert!((c2.start - c.start).length() < 1e-6);
    }

    #[test]
    fn a_rim_becomes_exact_arcs_and_the_path_runs_on_the_robot() {
        let (mut state, _, cyl) = station();
        // Clicked at 45° round the top rim.
        let h = 30.0 * std::f64::consts::FRAC_1_SQRT_2;
        let rim = pick_at(&mut state, cyl, DVec3::new(1550.0 + h, h, 780.0));
        let s = EdgePathSettings {
            toolpath: ToolpathOptions {
                lead_in: Lead {
                    kind: LeadKind::Arc,
                    size: 10.0,
                    side: Side::Outside,
                },
                lead_out: Lead {
                    kind: LeadKind::Line,
                    size: 8.0,
                    side: Side::Outside,
                },
                overlap_mm: 5.0,
                ..ToolpathOptions::default()
            },
            ..EdgePathSettings::default()
        };
        let plan = state.plan_edge_path(&[rim], &s).unwrap();
        let c = &plan.contours[0];
        assert_eq!(c.segs.len(), 2, "split at the click: two exact arcs");
        assert!(matches!(c.segs[0], Seg::Arc { .. }));
        let r = (c.start - DVec3::new(1550.0, 0.0, 780.0)).length();
        assert!((r - 30.0).abs() < 1e-9);
        assert_eq!(plan.unreachable(), 0, "{:?}", plan.reach);

        let made = state.create_edge_path(&[rim], &s).unwrap();
        assert_eq!(made.name, "Path_20");
        assert_eq!(made.unreachable, 0);
        let path = &state.program.paths[1];
        assert_eq!(path.rows.len(), made.moves);
        // Approach joint, down linear, then arcs; ends on a fine point.
        assert_eq!(path.rows[0].kind, MoveKind::Joint);
        assert!(
            path.rows
                .iter()
                .any(|r| matches!(r.kind, MoveKind::Circular { .. }))
        );
        assert_eq!(path.rows.last().unwrap().zone, "fine");
        // The tool points into the top face at the first contour point.
        let t = state
            .station
            .target_world_pose(path.rows[1].target)
            .unwrap();
        let tool = t;
        assert!((tool.rotation * DVec3::Z - DVec3::NEG_Z).length() < 1e-9);

        let robot = state.robot.as_ref().unwrap();
        let sim =
            program::simulate_path(&state.station, robot, &state.program, &made.name).unwrap();
        assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
        assert!(sim.diagnostics.is_empty(), "{:?}", sim.diagnostics);
        // The TCP passes 30 mm from the rim's centre.
        let base = state.station.world_pose(robot.base).unwrap();
        let on_rim = sim
            .report
            .tcp_trace
            .iter()
            .map(|p| base.transform_point(p.pos))
            .filter(|p| (p.z - 780.0).abs() < 1e-3)
            .filter(|p| {
                ((p.truncate() - glam::DVec2::new(1550.0, 0.0)).length() - 30.0).abs() < 0.05
            })
            .count();
        assert!(on_rim > 10, "{on_rim} trace points on the rim");

        // One undo takes the path and its targets.
        let targets = state.station.targets().len();
        state.undo().unwrap();
        assert_eq!(state.program.paths.len(), 1);
        assert_eq!(state.station.targets().len(), targets - made.targets);
        state.redo().unwrap();
        assert_eq!(state.program.paths.len(), 2);
    }

    #[test]
    fn targets_go_in_the_chosen_work_object_and_names_are_checked() {
        let (mut state, bx, _) = station();
        let (wobj, _) = state
            .add_work_object(Pose::from_translation(DVec3::new(1400.0, -100.0, 740.0)))
            .unwrap();
        let pick = pick_at(&mut state, bx, DVec3::new(1550.0, -100.0, 740.0));
        let lp = state.edge_loop(&pick);
        let s = EdgePathSettings {
            frame: Some(wobj),
            name: "Outline".to_owned(),
            toolpath: ToolpathOptions {
                approach_mm: 0.0,
                depart_mm: 0.0,
                ..ToolpathOptions::default()
            },
            ..EdgePathSettings::default()
        };
        let made = state.create_edge_path(&lp, &s).unwrap();
        assert_eq!(made.name, "Outline");
        let path = &state.program.paths[1];
        // A closed rectangle with no approach, started mid-side: the
        // start, then five sides (the clicked one in two).
        assert_eq!(path.rows.len(), 6);
        for row in &path.rows {
            let t = state
                .station
                .targets()
                .iter()
                .find(|t| t.id == row.target)
                .unwrap();
            assert_eq!(t.frame, Some(wobj));
            assert!(t.pose.translation.z.abs() < 1e-9, "on the frame's plane");
        }
        // The name is now taken; a bad one is refused.
        assert!(state.create_edge_path(&lp, &s).is_err());
        let bad = EdgePathSettings {
            name: "9lives".to_owned(),
            ..s
        };
        assert!(state.create_edge_path(&lp, &bad).is_err());
        assert!(
            state
                .create_edge_path(&[], &EdgePathSettings::default())
                .is_err()
        );
    }

    #[test]
    fn multi_edge_single_path_keeps_per_edge_leads_and_hook_instructions() {
        let (mut state, bx, cyl) = station();
        // Segment 1: one straight top edge of the box with a Line lead-in/out
        // and WaitTime instructions before lead-in and after lead-out.
        let straight = pick_at(&mut state, bx, DVec3::new(1550.0, -100.0, 740.0));
        let mut s1 = EdgePathSettings::default();
        s1.toolpath.lead_in = Lead {
            kind: LeadKind::Line,
            size: 10.0,
            side: Side::Outside,
        };
        s1.toolpath.lead_out = Lead {
            kind: LeadKind::Line,
            size: 8.0,
            side: Side::Outside,
        };
        s1.process_speed = "v100".to_owned();
        // Segment 2: circular top rim of the cylinder with an Arc lead-in/out,
        // a different process speed, and a station path call + WaitTime.
        let circle = pick_at(&mut state, cyl, DVec3::new(1580.0, 0.0, 780.0));
        let mut s2 = EdgePathSettings::default();
        s2.toolpath.lead_in = Lead {
            kind: LeadKind::Arc,
            size: 6.0,
            side: Side::Outside,
        };
        s2.toolpath.lead_out = Lead {
            kind: LeadKind::Arc,
            size: 6.0,
            side: Side::Outside,
        };
        s2.process_speed = "v200".to_owned();

        let segs = vec![
            EdgeSegmentSpec {
                picks: vec![straight],
                settings: s1,
                instructions: vec![
                    EdgeInstruction {
                        hook: HookPoint::BeforeLeadIn,
                        statement: "WaitTime 0.1".to_owned(),
                    },
                    EdgeInstruction {
                        hook: HookPoint::AfterLeadOut,
                        statement: "WaitTime 0.2;".to_owned(),
                    },
                ],
            },
            EdgeSegmentSpec {
                picks: vec![circle],
                settings: s2,
                instructions: vec![
                    EdgeInstruction {
                        hook: HookPoint::AfterApproach,
                        statement: "WaitTime 0.3".to_owned(),
                    },
                    EdgeInstruction {
                        hook: HookPoint::AfterDepart,
                        statement: "WaitTime 0.4".to_owned(),
                    },
                ],
            },
        ];

        let plan = state.plan_multi_edge_path(&segs).unwrap();
        assert_eq!(plan.segments.len(), 2);
        assert_eq!(plan.instructions.len(), 4);
        assert!(plan.instructions[0].before_move < plan.instructions[1].before_move);
        assert!(plan.instructions[1].before_move < plan.instructions[2].before_move);
        assert!(plan.instructions[2].before_move < plan.instructions[3].before_move);

        let before_paths = state.program.paths.len();
        let made = state
            .create_multi_edge_path(&segs, "MultiCut", None)
            .unwrap();
        assert_eq!(made.name, "MultiCut");
        assert_eq!(state.program.paths.len(), before_paths + 1);
        let idx = made.index.unwrap();
        let path = &state.program.paths[idx];
        assert_eq!(path.instructions.len(), 4);
        assert!(path.rows.iter().any(|r| r.speed == "v100"));
        assert!(path.rows.iter().any(|r| r.speed == "v200"));
        // Generated RAPID builds cleanly on the real M1 toolchain.
        let built = program::build(&state.station, state.robot.as_ref(), &state.program).unwrap();
        assert!(
            built.module.is_some(),
            "multi-edge RAPID should build clean: {:?}",
            built.diagnostics
        );
        let src = &built.source;
        let p0 = src.find("WaitTime 0.1;").unwrap();
        let p1 = src.find("WaitTime 0.2;").unwrap();
        let p2 = src.find("WaitTime 0.3;").unwrap();
        let p3 = src.find("WaitTime 0.4;").unwrap();
        assert!(p0 < p1 && p1 < p2 && p2 < p3, "{src}");

        // Round-trips cleanly through `.ostation` save/load.
        let saved = crate::archive::save_text(&state).unwrap();
        let reloaded = crate::archive::load_text(&saved).unwrap();
        let rpath = &reloaded.program.paths[idx];
        assert_eq!(rpath.instructions, path.instructions);

        // Single undo removes the whole path and all its targets.
        state.undo().unwrap();
        assert_eq!(state.program.paths.len(), before_paths);
    }

    #[test]
    fn multi_edge_in_backup_injects_cross_module_proc_calls_and_builds_clean() {
        let mut state = AppState::demo();
        let dir = std::env::temp_dir().join(format!(
            "openstation_multi_edge_backup_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        crate::imported::write_sample_backup(&dir).unwrap();
        state.cell = Some(crate::imported::ImportedCell::open(&dir).unwrap());
        let (bx, _) = state
            .add_shape(
                &ShapeSpec::Box {
                    size: DVec3::new(200.0, 150.0, 20.0),
                },
                ObjectKind::Part,
                Pose::from_translation(DVec3::new(1350.0, -50.0, 500.0)),
            )
            .unwrap();
        state.ensure_edge_curves();
        let e1 = pick_at(&mut state, bx, DVec3::new(1450.0, -50.0, 520.0));
        let e2 = pick_at(&mut state, bx, DVec3::new(1350.0, 25.0, 520.0));
        let procs = state.available_module_procs();
        assert!(procs.iter().any(|(n, _)| n.eq_ignore_ascii_case("GoHome")));
        let segs = vec![
            EdgeSegmentSpec {
                picks: vec![e1],
                settings: EdgePathSettings::default(),
                instructions: vec![EdgeInstruction {
                    hook: HookPoint::BeforeApproach,
                    statement: "GoHome".to_owned(),
                }],
            },
            EdgeSegmentSpec {
                picks: vec![e2],
                settings: EdgePathSettings::default(),
                instructions: vec![EdgeInstruction {
                    hook: HookPoint::AfterDepart,
                    statement: "GoHome;".to_owned(),
                }],
            },
        ];
        let into = state.backup_defaults().unwrap();
        let made = state
            .create_multi_edge_path_in_backup(&segs, "MultiBackup", &into)
            .unwrap();
        assert_eq!(made.name, "MultiBackup");
        let cell = state.cell.as_ref().unwrap();
        assert_eq!(cell.build.errors(), 0);
        let rt = cell.build.routine_by_name("MultiBackup").unwrap();
        assert_eq!(cell.build.routines[rt].calls.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
