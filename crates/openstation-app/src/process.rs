//! Process templates and one-click programs for plates.
//!
//! A [`ProcessTemplate`] is how a process is programmed, once: the speed
//! and zone of each section of a contour's moves (approach, lead-in, the
//! process itself, lead-out, depart), the leads, approach and depart
//! heights, which way outer contours and holes are run, whether holes come
//! first, the instructions at the hook points (I/O switching, waits,
//! calls), and a table of the process speed by plate thickness. Templates
//! live in a library file beside the user's settings.
//!
//! [`AppState::plate_features`] reads a clicked face of a part: every edge
//! loop bounding it (the outer contour and each hole) and the part's
//! thickness along the face's normal. [`AppState::program_plate`] makes
//! one path of it with a template in one click: holes first (each from the
//! point nearest where the last one ended), then the outer contour, every
//! lead on the scrap side (inside a hole, outside the outer contour), the
//! process speed from the thickness table, the instructions at their hook
//! points, and configurations pinned where the reach check suggests them.
//! [`AppState::reapply_template`] gives the paths a template made its
//! speeds and zones again, section by section, after it was changed.
//!
//! The directions and the holes-first order are OpenStation's defaults for
//! cutting (the part stays held while its holes are cut; the part's side
//! of the kerf on one side of the travel); they are settings, not ABB or
//! torch-maker facts. The example table's speeds are placeholders to be
//! replaced by the torch maker's cut chart (A40).

use crate::edgepath::{
    CreatedPath, Direction, EdgeInstruction, EdgePathSettings, EdgePick, EdgeSegmentSpec,
    HookPoint, RoleMotions, SectionMotion,
};
use crate::i18n::{WorkText as W, tw};
use crate::jsonio::{self, Json};
use crate::paths::fill;
use crate::program::{self, ProcessTag};
use crate::state::AppState;
use glam::DVec3;
use station_model::scene::ObjectId;
use station_model::toolpath::{Lead, LeadKind, Role, Side, ToolpathOptions};
use std::path::PathBuf;

/// One row of a thickness table: plates up to this thick run at this
/// speed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutRow {
    /// Plates up to this thickness (mm).
    pub up_to_mm: f64,
    /// The process speed along the contour (mm/s).
    pub speed_mm_s: f64,
}

/// How a process is programmed, once for every part.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessTemplate {
    /// Its name in the library.
    pub name: String,
    /// The speed and zone of each section.
    pub roles: RoleMotions,
    /// Leads, overlap, approach and depart heights.
    pub toolpath: ToolpathOptions,
    /// Which way the outer contour is run (seen from the tool).
    pub outer: Direction,
    /// Which way holes are run.
    pub holes: Direction,
    /// Holes before the outer contour.
    pub holes_first: bool,
    /// Instructions at the hook points of every contour.
    pub instructions: Vec<EdgeInstruction>,
    /// The process speed by plate thickness (empty: the process section's
    /// speed).
    pub cut_table: Vec<CutRow>,
}

impl ProcessTemplate {
    /// An example plasma template. Its table's speeds are placeholders:
    /// replace them with the torch maker's cut chart (A40).
    #[must_use]
    pub fn plasma_example() -> Self {
        Self {
            name: "Plasma cut (example)".to_owned(),
            roles: RoleMotions {
                approach: SectionMotion::new("v1000", "z20"),
                lead_in: SectionMotion::new("v20", "z1"),
                process: SectionMotion::new("v50", "z1"),
                lead_out: SectionMotion::new("v20", "z1"),
                depart: SectionMotion::new("v1000", "z20"),
            },
            toolpath: ToolpathOptions {
                lead_in: Lead {
                    kind: LeadKind::Arc,
                    size: 5.0,
                    side: Side::Inside,
                },
                lead_out: Lead {
                    kind: LeadKind::Line,
                    size: 3.0,
                    side: Side::Inside,
                },
                overlap_mm: 2.0,
                approach_mm: 30.0,
                depart_mm: 30.0,
                ..ToolpathOptions::default()
            },
            outer: Direction::Cw,
            holes: Direction::Ccw,
            holes_first: true,
            // Torch on with a pierce wait before each lead-in, off after
            // each lead-out. The signal's name is an example: use the
            // cell's own (its EIO configuration).
            instructions: vec![
                EdgeInstruction {
                    hook: HookPoint::BeforeLeadIn,
                    statement: "Set doTorch;".to_owned(),
                },
                EdgeInstruction {
                    hook: HookPoint::BeforeLeadIn,
                    statement: "WaitTime 0.5;".to_owned(),
                },
                EdgeInstruction {
                    hook: HookPoint::AfterLeadOut,
                    statement: "Reset doTorch;".to_owned(),
                },
            ],
            cut_table: vec![
                CutRow {
                    up_to_mm: 3.0,
                    speed_mm_s: 60.0,
                },
                CutRow {
                    up_to_mm: 6.0,
                    speed_mm_s: 40.0,
                },
                CutRow {
                    up_to_mm: 12.0,
                    speed_mm_s: 25.0,
                },
                CutRow {
                    up_to_mm: 25.0,
                    speed_mm_s: 12.0,
                },
            ],
        }
    }

    /// An example template for tracing, gluing or deburring: no leads, one
    /// speed along the contour.
    #[must_use]
    pub fn trace_example() -> Self {
        Self {
            name: "Trace / glue (example)".to_owned(),
            roles: RoleMotions {
                approach: SectionMotion::new("v1000", "z20"),
                lead_in: SectionMotion::new("v100", "z1"),
                process: SectionMotion::new("v100", "z1"),
                lead_out: SectionMotion::new("v100", "z1"),
                depart: SectionMotion::new("v1000", "z20"),
            },
            toolpath: ToolpathOptions {
                lead_in: Lead::NONE,
                lead_out: Lead::NONE,
                overlap_mm: 0.0,
                approach_mm: 50.0,
                depart_mm: 50.0,
                ..ToolpathOptions::default()
            },
            outer: Direction::Ccw,
            holes: Direction::Ccw,
            holes_first: false,
            instructions: Vec::new(),
            cut_table: Vec::new(),
        }
    }

    /// The process speed (mm/s) for a plate this thick, from the table:
    /// the first row it fits under, the last row when it is thicker than
    /// all. `None` without a table.
    #[must_use]
    pub fn cut_speed_for(&self, thickness_mm: f64) -> Option<f64> {
        let mut rows = self.cut_table.clone();
        rows.retain(|r| r.up_to_mm.is_finite() && r.speed_mm_s.is_finite() && r.speed_mm_s > 0.0);
        rows.sort_by(|a, b| a.up_to_mm.total_cmp(&b.up_to_mm));
        rows.iter()
            .find(|r| thickness_mm <= r.up_to_mm + 1e-6)
            .or(rows.last())
            .map(|r| r.speed_mm_s)
    }

    /// The template's settings for one contour: leads on the scrap side
    /// (inside a hole, outside the outer contour), its direction, its
    /// sections' speeds with the process speed given.
    fn settings_for(
        &self,
        hole: bool,
        process_speed: &str,
        frame: Option<ObjectId>,
    ) -> EdgePathSettings {
        let side = if hole { Side::Inside } else { Side::Outside };
        let mut toolpath = self.toolpath;
        toolpath.lead_in.side = side;
        toolpath.lead_out.side = side;
        let mut roles = self.roles.clone();
        roles.process.speed = process_speed.to_owned();
        EdgePathSettings {
            toolpath,
            direction: if hole { self.holes } else { self.outer },
            start_at_pick: true,
            process_speed: process_speed.to_owned(),
            process_zone: roles.process.zone.clone(),
            travel_speed: roles.approach.speed.clone(),
            travel_zone: roles.approach.zone.clone(),
            frame,
            name: String::new(),
            roles: Some(roles),
        }
    }
}

/// The speed name for a TCP speed: a predefined `vN` when it is one,
/// else a name of the program's own (`vCut27`, `vCut27_5`) and its value
/// in tenths of mm/s.
#[must_use]
pub fn speed_name_for(mm_s: f64) -> (String, Option<u32>) {
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to a positive range first"
    )]
    let tenths = (mm_s.clamp(0.1, 100_000.0) * 10.0).round() as u32;
    let exact = f64::from(tenths) / 10.0;
    for name in program::SPEEDS {
        let v = virtual_controller::sysdata::lookup(name)
            .and_then(|d| virtual_controller::value::decode_speeddata(&d).ok())
            .map(|s| s.v_tcp);
        if v.is_some_and(|v| (v - exact).abs() < 1e-9) {
            return (name.to_owned(), None);
        }
    }
    let name = if tenths.is_multiple_of(10) {
        format!("vCut{}", tenths / 10)
    } else {
        format!("vCut{}_{}", tenths / 10, tenths % 10)
    };
    (name, Some(tenths))
}

/// The process library: the user's templates, kept in a file beside the
/// settings (verification runs keep them in memory).
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessLibrary {
    /// The templates, in list order.
    pub templates: Vec<ProcessTemplate>,
    store: Option<PathBuf>,
}

impl ProcessLibrary {
    /// The examples, saved nowhere.
    #[must_use]
    pub fn in_memory() -> Self {
        Self {
            templates: vec![
                ProcessTemplate::plasma_example(),
                ProcessTemplate::trace_example(),
            ],
            store: None,
        }
    }

    /// The library stored at `store` (the examples when it is missing or
    /// unreadable); saving writes there.
    #[must_use]
    pub fn load(store: PathBuf) -> Self {
        let templates = std::fs::read_to_string(&store)
            .ok()
            .and_then(|text| templates_from_json(&text).ok())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| Self::in_memory().templates);
        Self {
            templates,
            store: Some(store),
        }
    }

    /// Write the library (nothing for one kept in memory).
    ///
    /// # Errors
    /// A sentence when the file cannot be written.
    pub fn save(&self) -> Result<(), String> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        if let Some(dir) = store.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let text = templates_to_json(&self.templates)?;
        let tmp = store.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, store).map_err(|e| format!("{}: {e}", store.display()))
    }

    /// The template of that name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&ProcessTemplate> {
        self.templates.iter().find(|t| t.name == name)
    }
}

/// Where the library is kept for this user.
#[must_use]
pub fn default_store() -> Option<PathBuf> {
    crate::settings::default_store().map(|p| p.with_file_name("processes.json"))
}

fn dir_id(d: Direction) -> &'static str {
    match d {
        Direction::Ccw => "ccw",
        Direction::Cw => "cw",
        Direction::AsPicked => "as_picked",
        Direction::Reversed => "reversed",
    }
}

fn dir_from(s: &str) -> Direction {
    Direction::ALL
        .into_iter()
        .find(|d| dir_id(*d) == s)
        .unwrap_or(Direction::Ccw)
}

fn hook_id(h: HookPoint) -> &'static str {
    match h {
        HookPoint::BeforeApproach => "before_approach",
        HookPoint::AfterApproach => "after_approach",
        HookPoint::BeforeLeadIn => "before_lead_in",
        HookPoint::AfterLeadIn => "after_lead_in",
        HookPoint::BeforeLeadOut => "before_lead_out",
        HookPoint::AfterLeadOut => "after_lead_out",
        HookPoint::AfterDepart => "after_depart",
    }
}

fn lead_id(k: LeadKind) -> &'static str {
    match k {
        LeadKind::None => "none",
        LeadKind::Line => "line",
        LeadKind::Arc => "arc",
    }
}

fn lead_from(s: &str) -> LeadKind {
    match s {
        "line" => LeadKind::Line,
        "arc" => LeadKind::Arc,
        _ => LeadKind::None,
    }
}

const ROLES: [Role; 5] = [
    Role::Approach,
    Role::LeadIn,
    Role::Process,
    Role::LeadOut,
    Role::Depart,
];

fn template_json(t: &ProcessTemplate) -> Json {
    let num = Json::Num;
    let s = |v: &str| Json::Str(v.to_owned());
    let lead = |l: &Lead| {
        Json::Obj(vec![
            ("kind".to_owned(), s(lead_id(l.kind))),
            ("size".to_owned(), num(l.size)),
        ])
    };
    Json::Obj(vec![
        ("name".to_owned(), s(&t.name)),
        (
            "sections".to_owned(),
            Json::Obj(
                ROLES
                    .iter()
                    .map(|r| {
                        let m = t.roles.of(*r);
                        (
                            program::role_id(*r).to_owned(),
                            Json::Obj(vec![
                                ("speed".to_owned(), s(&m.speed)),
                                ("zone".to_owned(), s(&m.zone)),
                            ]),
                        )
                    })
                    .collect(),
            ),
        ),
        ("lead_in".to_owned(), lead(&t.toolpath.lead_in)),
        ("lead_out".to_owned(), lead(&t.toolpath.lead_out)),
        ("overlap_mm".to_owned(), num(t.toolpath.overlap_mm)),
        ("approach_mm".to_owned(), num(t.toolpath.approach_mm)),
        ("depart_mm".to_owned(), num(t.toolpath.depart_mm)),
        ("outer".to_owned(), s(dir_id(t.outer))),
        ("holes".to_owned(), s(dir_id(t.holes))),
        ("holes_first".to_owned(), Json::Bool(t.holes_first)),
        (
            "instructions".to_owned(),
            Json::Arr(
                t.instructions
                    .iter()
                    .map(|i| {
                        Json::Obj(vec![
                            ("hook".to_owned(), s(hook_id(i.hook))),
                            ("text".to_owned(), s(&i.statement)),
                        ])
                    })
                    .collect(),
            ),
        ),
        (
            "cut_table".to_owned(),
            Json::Arr(
                t.cut_table
                    .iter()
                    .map(|r| {
                        Json::Obj(vec![
                            ("up_to_mm".to_owned(), num(r.up_to_mm)),
                            ("speed_mm_s".to_owned(), num(r.speed_mm_s)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

fn template_from(j: &Json) -> Option<ProcessTemplate> {
    let mut t = ProcessTemplate::trace_example();
    t.name = j.get("name")?.str()?.to_owned();
    if let Some(sections) = j.get("sections") {
        for r in ROLES {
            if let Some(m) = sections.get(program::role_id(r)) {
                let sec = t.roles.of_mut(r);
                if let Some(v) = m.get("speed").and_then(Json::str) {
                    v.clone_into(&mut sec.speed);
                }
                if let Some(v) = m.get("zone").and_then(Json::str) {
                    v.clone_into(&mut sec.zone);
                }
            }
        }
    }
    let lead = |key: &str, into: &mut Lead| {
        if let Some(l) = j.get(key) {
            into.kind = lead_from(l.get("kind").and_then(Json::str).unwrap_or("none"));
            into.size = l.get("size").and_then(Json::num).unwrap_or(0.0).max(0.0);
        }
    };
    lead("lead_in", &mut t.toolpath.lead_in);
    lead("lead_out", &mut t.toolpath.lead_out);
    let n = |key: &str, d: f64| {
        j.get(key)
            .and_then(Json::num)
            .filter(|v| v.is_finite())
            .unwrap_or(d)
    };
    t.toolpath.overlap_mm = n("overlap_mm", 0.0).max(0.0);
    t.toolpath.approach_mm = n("approach_mm", 50.0).max(0.0);
    t.toolpath.depart_mm = n("depart_mm", 50.0).max(0.0);
    t.outer = dir_from(j.get("outer").and_then(Json::str).unwrap_or("ccw"));
    t.holes = dir_from(j.get("holes").and_then(Json::str).unwrap_or("ccw"));
    t.holes_first = j.get("holes_first").and_then(Json::boolean).unwrap_or(true);
    t.instructions = j
        .get("instructions")
        .and_then(Json::arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(|i| {
            let hook = HookPoint::ALL
                .into_iter()
                .find(|h| Some(hook_id(*h)) == i.get("hook").and_then(Json::str))?;
            Some(EdgeInstruction {
                hook,
                statement: i.get("text")?.str()?.to_owned(),
            })
        })
        .collect();
    t.cut_table = j
        .get("cut_table")
        .and_then(Json::arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(|r| {
            Some(CutRow {
                up_to_mm: r.get("up_to_mm")?.num()?,
                speed_mm_s: r.get("speed_mm_s")?.num()?,
            })
        })
        .collect();
    Some(t)
}

/// The library as text.
///
/// # Errors
/// A sentence when a number cannot be written.
pub fn templates_to_json(templates: &[ProcessTemplate]) -> Result<String, String> {
    let doc = Json::Obj(vec![
        (
            "format".to_owned(),
            Json::Str("openstation-processes".to_owned()),
        ),
        ("version".to_owned(), Json::Num(1.0)),
        (
            "templates".to_owned(),
            Json::Arr(templates.iter().map(template_json).collect()),
        ),
    ]);
    jsonio::write(&doc).map_err(|e| e.to_string())
}

/// Templates from the library's text (a template that cannot be read is
/// left out).
///
/// # Errors
/// A sentence when the text is not the library's JSON.
pub fn templates_from_json(text: &str) -> Result<Vec<ProcessTemplate>, String> {
    let doc = jsonio::parse(text).map_err(|e| e.to_string())?;
    Ok(doc
        .get("templates")
        .and_then(Json::arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(template_from)
        .collect())
}

/// What a clicked face of a part offers: its edge loops and the part's
/// thickness along the face's normal.
#[derive(Debug, Clone, PartialEq)]
pub struct PlateFeatures {
    /// The part.
    pub object: ObjectId,
    /// Out of the face (world, unit).
    pub normal: DVec3,
    /// Each edge loop bounding the face (the picks of its curves).
    pub loops: Vec<Vec<EdgePick>>,
    /// Which loop is the outer contour (the largest).
    pub outer: usize,
    /// The part's extent along the normal (mm).
    pub thickness_mm: f64,
}

impl PlateFeatures {
    /// The holes: every loop but the outer one.
    #[must_use]
    pub fn holes(&self) -> usize {
        self.loops.len().saturating_sub(1)
    }
}

/// Where the tool's X points on a plate program's targets (Program a plate
/// ▸ Align the targets).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AlignX {
    /// As the process template says.
    Template,
    /// Along the travel direction: it turns with the contour.
    AlongPath,
    /// As near this world direction as the tool axis allows (on a flat
    /// plate: never turning).
    Direction(DVec3),
    /// Toward the robot's base, from the plate's middle.
    TowardRobot,
    /// Away from the robot's base.
    AwayFromRobot,
}

/// How a plate program's targets are turned: the tool's X, then turns
/// about each target's own axes. Optional: without it the template's
/// orientation stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TargetAlign {
    /// Where the tool's X points.
    pub x: AlignX,
    /// A turn about the tool's Y (degrees): with X along the path, + tips
    /// the tool's Z toward the travel direction.
    pub lead_deg: f64,
    /// A turn about the tool's X (degrees), the side tilt.
    pub side_deg: f64,
    /// A further turn about the tool's Z (degrees).
    pub spin_deg: f64,
}

impl Default for TargetAlign {
    fn default() -> Self {
        Self {
            x: AlignX::Template,
            lead_deg: 0.0,
            side_deg: 0.0,
            spin_deg: 0.0,
        }
    }
}

impl TargetAlign {
    /// The turn about each target's own axes: about Z, then Y, then X.
    #[must_use]
    pub fn turn(&self) -> glam::DQuat {
        glam::DQuat::from_rotation_z(self.spin_deg.to_radians())
            * glam::DQuat::from_rotation_y(self.lead_deg.to_radians())
            * glam::DQuat::from_rotation_x(self.side_deg.to_radians())
    }

    /// Some target turns about its own axes.
    #[must_use]
    pub fn turns(&self) -> bool {
        [self.lead_deg, self.side_deg, self.spin_deg]
            .iter()
            .any(|d| d.abs() > 1e-9)
    }
}

/// What [`AppState::program_plate`] made.
#[derive(Debug, Clone, PartialEq)]
pub struct PlateProgram {
    /// The path.
    pub created: CreatedPath,
    /// Holes programmed.
    pub holes: usize,
    /// The plate's thickness (mm).
    pub thickness_mm: f64,
    /// The process speed written.
    pub process_speed: String,
    /// Configurations pinned from the reach check.
    pub pinned: usize,
}

impl AppState {
    /// The edge loops bounding the face of `object` through `point` with
    /// normal `normal` (world), and the part's thickness along it.
    ///
    /// # Errors
    /// A sentence when the part has no edges on that face.
    pub fn plate_features(
        &mut self,
        object: ObjectId,
        point: DVec3,
        normal: DVec3,
    ) -> Result<PlateFeatures, String> {
        let normal = normal
            .try_normalize()
            .ok_or_else(|| tw(W::BadNumber).to_owned())?;
        self.ensure_edge_curves();
        let (Some(obj), Some(world)) =
            (self.station.object(object), self.station.world_pose(object))
        else {
            return Err(tw(W::PlateNoEdges).to_owned());
        };
        let Some(mesh_id) = obj.mesh else {
            return Err(tw(W::PlateNoEdges).to_owned());
        };
        // The part's thickness along the normal, and a tolerance for
        // "on the face" that grows with it.
        let (lo, hi) = self.station.mesh(mesh_id).map_or((0.0, 0.0), |m| {
            m.positions()
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                    let d = world.transform_point(p.as_dvec3()).dot(normal);
                    (lo.min(d), hi.max(d))
                })
        });
        let thickness_mm = if hi >= lo { hi - lo } else { 0.0 };
        let tol = 0.05 + 1e-5 * thickness_mm.max(1.0);
        let level = point.dot(normal);
        let Some(curves) = self.edge_curves().get(&mesh_id.0) else {
            return Err(tw(W::PlateNoEdges).to_owned());
        };
        // Every curve lying in the face's plane.
        let on_face: Vec<(usize, DVec3)> = curves
            .curves
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                !c.points.is_empty()
                    && c.points
                        .iter()
                        .all(|p| (world.transform_point(*p).dot(normal) - level).abs() <= tol)
            })
            .map(|(i, c)| (i, world.transform_point(c.start())))
            .collect();
        if on_face.is_empty() {
            return Err(tw(W::PlateNoEdges).to_owned());
        }
        // Group them into loops.
        let mut left: Vec<usize> = on_face.iter().map(|(i, _)| *i).collect();
        let mut loops: Vec<Vec<EdgePick>> = Vec::new();
        while let Some(&first) = left.first() {
            let start = on_face
                .iter()
                .find(|(i, _)| *i == first)
                .map_or(point, |(_, p)| *p);
            let pick = EdgePick {
                object,
                curve: first,
                point: start,
                side: normal,
            };
            let mut lp: Vec<EdgePick> = self
                .edge_loop(&pick)
                .into_iter()
                .filter(|p| left.contains(&p.curve))
                .collect();
            if lp.is_empty() {
                lp.push(pick);
            }
            left.retain(|c| !lp.iter().any(|p| p.curve == *c));
            loops.push(lp);
        }
        // The outer contour: the loop enclosing the most area.
        let area = |lp: &Vec<EdgePick>| -> f64 {
            self.edge_contours(lp, &EdgePathSettings::default())
                .map_or(0.0, |cs| {
                    cs.iter().map(|c| c.area_about(normal).abs()).sum()
                })
        };
        let areas: Vec<f64> = loops.iter().map(area).collect();
        let outer = areas
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or(0, |(i, _)| i);
        Ok(PlateFeatures {
            object,
            normal,
            loops,
            outer,
            thickness_mm,
        })
    }

    /// One path for a plate's face with a process template, in one undo
    /// step (configurations the reach check suggests pinned in a second):
    /// holes first (or last), each started nearest where the last ended,
    /// then the outer contour; leads on the scrap side; the process speed
    /// from the thickness table; the template's instructions at their
    /// hook points.
    ///
    /// # Errors
    /// A sentence when planning or creating the path fails.
    pub fn program_plate(
        &mut self,
        f: &PlateFeatures,
        t: &ProcessTemplate,
        name: &str,
        frame: Option<ObjectId>,
    ) -> Result<PlateProgram, String> {
        self.program_plate_aligned(f, t, name, frame, None)
    }

    /// [`AppState::program_plate`] with the targets aligned: the tool's X
    /// as `align` says, then turned about their own axes — before the reach
    /// check, so the configurations it pins fit them. All one undo step.
    ///
    /// # Errors
    /// As [`AppState::program_plate`]; also a turn that is not finite.
    #[allow(clippy::too_many_lines)]
    pub fn program_plate_aligned(
        &mut self,
        f: &PlateFeatures,
        t: &ProcessTemplate,
        name: &str,
        frame: Option<ObjectId>,
        align: Option<&TargetAlign>,
    ) -> Result<PlateProgram, String> {
        let _timing = crate::perf::span("plate.program");
        if let Some(a) = align
            && !(a.lead_deg.is_finite() && a.side_deg.is_finite() && a.spin_deg.is_finite())
        {
            return Err(tw(W::BadNumber).to_owned());
        }
        // The tool's X: toward or away from the robot from the plate's
        // middle, or as asked.
        let middle = {
            let pts: Vec<DVec3> = f
                .loops
                .get(f.outer)
                .map(|l| l.iter().flat_map(|p| self.edge_points(p)).collect())
                .unwrap_or_default();
            #[allow(clippy::cast_precision_loss, reason = "a count of points")]
            let n = pts.len().max(1) as f64;
            pts.iter().copied().sum::<DVec3>() / n
        };
        let base = self
            .robot
            .as_ref()
            .and_then(|r| self.station.world_pose(r.base))
            .map_or(DVec3::ZERO, |p| p.translation);
        let toward = {
            let d = base - middle;
            let flat = d - f.normal * d.dot(f.normal);
            flat.try_normalize().unwrap_or(DVec3::X)
        };
        let orientation = align.and_then(|a| match a.x {
            AlignX::Template => None,
            AlignX::AlongPath => Some(station_model::toolpath::Orientation::FollowPath),
            AlignX::Direction(d) => d
                .try_normalize()
                .map(station_model::toolpath::Orientation::Fixed),
            AlignX::TowardRobot => Some(station_model::toolpath::Orientation::Fixed(toward)),
            AlignX::AwayFromRobot => Some(station_model::toolpath::Orientation::Fixed(-toward)),
        });
        let turn = align.filter(|a| a.turns()).map(TargetAlign::turn);
        let undo_before = self.journal.undo_len();
        let cell_before = self
            .cell
            .as_ref()
            .map(crate::imported::ImportedCell::history_len); // The process speed: the table's for this thickness, else the
        // template's process section's.
        let (speed, declare) = match t.cut_speed_for(f.thickness_mm) {
            Some(mm_s) => speed_name_for(mm_s),
            None => (t.roles.process.speed.clone(), None),
        };
        // Order: from where the robot is, the nearest loop start each time.
        let mut cursor = self
            .robot
            .as_ref()
            .and_then(|r| r.tcp_world(&self.station))
            .map_or_else(
                || {
                    f.loops
                        .first()
                        .and_then(|l| l.first())
                        .map_or(DVec3::ZERO, |p| p.point)
                },
                |p| p.translation,
            );
        let holes: Vec<usize> = (0..f.loops.len()).filter(|i| *i != f.outer).collect();
        let mut pending = holes.clone();
        let mut segments = Vec::new();
        let push_loop =
            |state: &Self, i: usize, cursor: &mut DVec3, segments: &mut Vec<EdgeSegmentSpec>| {
                let Some(lp) = f.loops.get(i) else { return };
                let hole = i != f.outer;
                // Start where the loop comes nearest the cursor.
                let start = lp
                    .iter()
                    .flat_map(|p| state.edge_points(p))
                    .min_by(|a, b| a.distance(*cursor).total_cmp(&b.distance(*cursor)))
                    .unwrap_or(*cursor);
                let mut picks = lp.clone();
                if let Some(first) = picks.first_mut() {
                    first.point = start;
                }
                // A closed loop ends where it starts.
                *cursor = start;
                let mut settings = t.settings_for(hole, &speed, frame);
                if let Some(o) = orientation {
                    settings.toolpath.orientation = o;
                }
                segments.push(EdgeSegmentSpec {
                    picks,
                    settings,
                    instructions: t.instructions.clone(),
                });
            };
        if !t.holes_first {
            push_loop(self, f.outer, &mut cursor, &mut segments);
        }
        while !pending.is_empty() {
            let near = |i: &usize| {
                f.loops[*i]
                    .iter()
                    .flat_map(|p| self.edge_points(p))
                    .map(|p| p.distance(cursor))
                    .fold(f64::INFINITY, f64::min)
            };
            let k = (0..pending.len())
                .min_by(|a, b| near(&pending[*a]).total_cmp(&near(&pending[*b])))
                .unwrap_or(0);
            let i = pending.remove(k);
            push_loop(self, i, &mut cursor, &mut segments);
        }
        if t.holes_first {
            push_loop(self, f.outer, &mut cursor, &mut segments);
        }
        // A controller backup open: a routine of its own in the backup's
        // most used module, tool and work object (as the Edges tool), the
        // custom cut speed declared beside it unless the task has it.
        if let Some(cell) = self.cell.as_ref() {
            let into = self
                .backup_defaults()
                .ok_or_else(|| tw(W::NoBackup).to_owned())?;
            let extra = match declare {
                Some(tenths) if cell.name_free(&speed) => format!(
                    "    CONST speeddata {speed} := {};\n",
                    program::speeddata_literal(tenths).map_err(|e| e.to_string())?
                ),
                _ => String::new(),
            };
            let created =
                self.create_multi_edge_path_in_backup_with(&segments, name, &into, &extra)?;
            if let Some(q) = turn {
                let cell = self
                    .cell
                    .as_mut()
                    .ok_or_else(|| tw(W::NoBackup).to_owned())?;
                let r = cell
                    .build
                    .routine_by_name(&created.name)
                    .ok_or_else(|| tw(W::NoSuchPath).to_owned())?;
                let turned: Vec<(usize, station_model::scene::Pose)> = cell
                    .routine_targets(r)
                    .into_iter()
                    .filter_map(|i| {
                        let w = cell.build.targets.get(i)?.world?;
                        Some((
                            i,
                            w.compose(station_model::scene::Pose {
                                translation: DVec3::ZERO,
                                rotation: q,
                            }),
                        ))
                    })
                    .collect();
                cell.set_targets_world(&turned, "Align the targets")
                    .map_err(|e| e.to_string())?;
                if let Some(from) = cell_before {
                    cell.join_edits_since(from);
                }
            }
            self.journal.sync_cell(self.cell.as_ref());
            return Ok(PlateProgram {
                created,
                holes: holes.len(),
                thickness_mm: f.thickness_mm,
                process_speed: speed,
                pinned: 0,
            });
        }
        if let Some(tenths) = declare {
            self.program.speeds.insert(speed.clone(), tenths.into());
        }
        let created = self.create_multi_edge_path(&segments, name, frame)?;
        // The section of every move, for the tag.
        let roles: Vec<Role> = created.roles.clone();
        if let Some(q) = turn
            && let Some(i) = created.index
        {
            let ids = self.path_targets(i);
            self.offset_targets(&ids, crate::align::OffsetFrame::Own, DVec3::ZERO, q)?;
        }
        if let Some(i) = created.index
            && let Some(p) = self.program.paths.get_mut(i)
            && p.rows.len() == roles.len()
        {
            p.process = Some(ProcessTag {
                template: t.name.clone(),
                roles,
                thickness_tenths: tenths_of(f.thickness_mm),
            });
        }
        // Configurations: what the reach check suggests, pinned.
        let pinned = match (
            created.index,
            crate::reach::check_station(self, created.index),
        ) {
            (Some(_), Ok(report)) => {
                let s = report.suggestions();
                if s.is_empty() {
                    0
                } else {
                    self.apply_conf_suggestions(&s)
                }
            }
            _ => 0,
        };
        let made = self.journal.undo_len().saturating_sub(undo_before);
        self.journal
            .join_last(made, fill(tw(W::JournalEdgePath), &[&created.name]));
        Ok(PlateProgram {
            created,
            holes: holes.len(),
            thickness_mm: f.thickness_mm,
            process_speed: speed,
            pinned,
        })
    }

    /// Give every path a template made its sections' speeds and zones
    /// again (stops and path ends keep `fine`; the process speed from the
    /// table for the plate's thickness). One undo step. Returns the moves
    /// changed.
    pub fn reapply_template(&mut self, t: &ProcessTemplate) -> usize {
        let before = self.program.clone();
        let mut changed = 0;
        let mut declare: Vec<(String, u32)> = Vec::new();
        for path in &mut self.program.paths {
            let Some(tag) = &path.process else { continue };
            if tag.template != t.name || tag.roles.len() != path.rows.len() {
                continue;
            }
            let process = tag
                .thickness_tenths
                .and_then(|th| t.cut_speed_for(f64::from(th) / 10.0))
                .map(speed_name_for);
            for (row, role) in path.rows.iter_mut().zip(&tag.roles) {
                let sec = t.roles.of(*role);
                let speed = match (&process, role) {
                    (Some((name, d)), Role::Process) => {
                        if let Some(tenths) = d {
                            declare.push((name.clone(), *tenths));
                        }
                        name.clone()
                    }
                    _ => sec.speed.clone(),
                };
                let zone = if row.zone == "fine" {
                    "fine".to_owned()
                } else {
                    sec.zone.clone()
                };
                if row.speed != speed || row.zone != zone {
                    row.speed = speed;
                    row.zone = zone;
                    changed += 1;
                }
            }
        }
        for (name, tenths) in declare {
            self.program.speeds.insert(name, tenths.into());
        }
        self.record_program(before, fill(tw(W::JournalReapply), &[&t.name]));
        changed
    }
}

/// A thickness in tenths of mm (`None` when not a positive number).
fn tenths_of(mm: f64) -> Option<u32> {
    (mm.is_finite() && mm > 0.0 && mm < 1e8).then(|| {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "checked positive and in range"
        )]
        let t = (mm * 10.0).round() as u32;
        t
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The demo station with the STEP plate (exact CAD: an outer outline
    /// and round holes), and a point on its top face.
    fn plate_station() -> (AppState, ObjectId, DVec3, f64) {
        let mut state = AppState::demo();
        let part = state.add_demo_step_plate().unwrap();
        let plate = station_model::step::sample::plasma_plate();
        let top = crate::state::DEMO_STEP_PLATE_AT + DVec3::new(20.0, 20.0, plate.thickness);
        (state, part.id, top, plate.thickness)
    }

    #[test]
    fn with_a_backup_open_the_plate_becomes_a_routine_of_the_backup() {
        let dir =
            std::env::temp_dir().join(format!("openstation-plate-backup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::imported::write_sample_backup(&dir).unwrap();
        let (mut state, id, top, thick) = plate_station();
        state.cell = Some(crate::imported::ImportedCell::open(&dir).unwrap());
        let paths_before = state.program.paths.len();
        let f = state.plate_features(id, top, DVec3::Z).unwrap();
        let t = ProcessTemplate::plasma_example();
        let made = state.program_plate(&f, &t, "PlateOne", None).unwrap();
        // Nothing in the station program; a routine in the backup that
        // builds, the custom cut speed declared once beside it.
        assert_eq!(state.program.paths.len(), paths_before);
        assert!(made.created.index.is_none());
        let cell = state.cell.as_ref().unwrap();
        assert!(cell.build.is_clean());
        let rt = cell.build.routine_by_name("PlateOne").unwrap();
        assert!(cell.build.routines[rt].at.is_some());
        let (want, tenths) = speed_name_for(t.cut_speed_for(thick).unwrap());
        assert_eq!(made.process_speed, want);
        assert!(
            tenths.is_some(),
            "the example's table speed is not predefined"
        );
        let text: String = cell.modules.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(
            text.matches(&format!("CONST speeddata {want} :=")).count(),
            1,
            "{text}"
        );
        assert!(text.contains("Set doTorch;"));
        // A second plate: the speed is not declared twice.
        let made2 = state.program_plate(&f, &t, "PlateTwo", None).unwrap();
        assert_eq!(made2.process_speed, want);
        let cell = state.cell.as_ref().unwrap();
        assert!(cell.build.is_clean());
        let text: String = cell.modules.iter().map(|m| m.text.as_str()).collect();
        assert_eq!(
            text.matches(&format!("CONST speeddata {want} :=")).count(),
            1
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plate_face_gives_its_outline_holes_and_thickness() {
        let (mut state, id, top, thick) = plate_station();
        let plate = station_model::step::sample::plasma_plate();
        let f = state.plate_features(id, top, DVec3::Z).unwrap();
        assert_eq!(f.holes(), plate.holes.len(), "{f:#?}");
        assert!((f.thickness_mm - thick).abs() < 1e-6, "{}", f.thickness_mm);
        // The outer loop is the plate's outline (four straight edges).
        assert_eq!(f.loops[f.outer].len(), 4, "{:?}", f.loops[f.outer]);
        // No edges in the plane of a point beside the part.
        assert!(
            state
                .plate_features(id, top + DVec3::Z * 50.0, DVec3::Z)
                .is_err()
        );
    }

    #[test]
    fn one_click_programs_holes_first_with_the_tables_speed_and_undoes() {
        let (mut state, id, top, thick) = plate_station();
        let f = state.plate_features(id, top, DVec3::Z).unwrap();
        let t = ProcessTemplate::plasma_example();
        let undo_before = state.journal.undo_len();
        let made = state.program_plate(&f, &t, "", None).unwrap();
        let i = made.created.index.unwrap();
        let path = &state.program.paths[i];
        // The table's speed for this thickness on the process moves.
        let (want, _) = speed_name_for(t.cut_speed_for(thick).unwrap());
        assert_eq!(made.process_speed, want);
        let tag = path.process.clone().unwrap();
        assert_eq!(tag.roles.len(), path.rows.len());
        for (row, role) in path.rows.iter().zip(&tag.roles) {
            match role {
                Role::Process => assert_eq!(row.speed, want),
                Role::LeadIn => assert_eq!(row.speed, "v20"),
                Role::Approach | Role::Depart => assert_eq!(row.speed, "v1000"),
                Role::LeadOut => assert_eq!(row.speed, "v20"),
            }
        }
        // Every contour has the template's instruction before its lead-in.
        let waits = path
            .instructions
            .iter()
            .filter(|ins| ins.text.contains("WaitTime"))
            .count();
        assert_eq!(waits, f.loops.len());
        let on = path
            .instructions
            .iter()
            .filter(|i| i.text.contains("Set doTorch"))
            .count();
        let off = path
            .instructions
            .iter()
            .filter(|i| i.text.contains("Reset doTorch"))
            .count();
        assert_eq!((on, off), (f.loops.len(), f.loops.len()));
        assert_eq!(made.holes, f.holes());
        // The program builds and runs.
        let robot = state.robot.as_ref().unwrap();
        let src = program::generate_source(&state.station, Some(robot), &state.program).unwrap();
        if want.starts_with("vCut") {
            assert!(
                src.contains(&format!("CONST speeddata {want} := [")),
                "{src}"
            );
        }
        let run =
            program::simulate_path(&state.station, robot, &state.program, &path.name).unwrap();
        assert!(run.report.error.is_none(), "{:?}", run.report.error);
        // Undo takes it away (the path, and any pinned configurations).
        while state.journal.undo_len() > undo_before {
            state.undo().unwrap();
        }
        assert!(state.program.path_index(&made.created.name).is_none());
    }

    #[test]
    fn a_changed_template_is_applied_again_section_by_section() {
        let (mut state, id, top, _) = plate_station();
        let f = state.plate_features(id, top, DVec3::Z).unwrap();
        let mut t = ProcessTemplate::plasma_example();
        let made = state.program_plate(&f, &t, "", None).unwrap();
        let i = made.created.index.unwrap();
        // Faster travel, slower leads.
        t.roles.approach.speed = "v1500".to_owned();
        t.roles.depart.speed = "v1500".to_owned();
        t.roles.lead_in.speed = "v10".to_owned();
        let n = state.reapply_template(&t);
        assert!(n > 0);
        let path = &state.program.paths[i];
        let tag = path.process.clone().unwrap();
        for (row, role) in path.rows.iter().zip(&tag.roles) {
            match role {
                Role::Approach | Role::Depart => assert_eq!(row.speed, "v1500"),
                Role::LeadIn => assert_eq!(row.speed, "v10"),
                _ => {}
            }
        }
        state.undo().unwrap();
        assert!(
            state.program.paths[i]
                .rows
                .iter()
                .all(|r| r.speed != "v1500")
        );
    }

    #[test]
    fn the_cut_table_picks_by_thickness_and_names_speeds() {
        let t = ProcessTemplate::plasma_example();
        assert_eq!(t.cut_speed_for(2.0), Some(60.0));
        assert_eq!(t.cut_speed_for(3.0), Some(60.0));
        assert_eq!(t.cut_speed_for(8.0), Some(25.0));
        assert_eq!(t.cut_speed_for(40.0), Some(12.0));
        assert_eq!(ProcessTemplate::trace_example().cut_speed_for(5.0), None);
        // 60 mm/s is the predefined v60; 27.5 is the program's own.
        assert_eq!(speed_name_for(60.0), ("v60".to_owned(), None));
        assert_eq!(speed_name_for(27.5), ("vCut27_5".to_owned(), Some(275)));
        assert_eq!(speed_name_for(12.0), ("vCut12".to_owned(), Some(120)));
    }

    #[test]
    fn the_library_round_trips_through_its_file_format() {
        let mut lib = ProcessLibrary::in_memory();
        lib.templates[0].instructions.push(EdgeInstruction {
            hook: HookPoint::AfterLeadOut,
            statement: "Reset doTorch;".to_owned(),
        });
        let text = templates_to_json(&lib.templates).unwrap();
        let back = templates_from_json(&text).unwrap();
        assert_eq!(back.len(), 2);
        let (a, b) = (&lib.templates[0], &back[0]);
        assert_eq!(a.name, b.name);
        assert_eq!(a.roles, b.roles);
        assert_eq!(a.instructions, b.instructions);
        assert_eq!(a.cut_table, b.cut_table);
        assert_eq!(a.outer, b.outer);
        assert_eq!(a.toolpath.lead_in.kind, b.toolpath.lead_in.kind);
        assert!((a.toolpath.approach_mm - b.toolpath.approach_mm).abs() < 1e-12);
        assert!(templates_from_json("not json").is_err());
    }
}
