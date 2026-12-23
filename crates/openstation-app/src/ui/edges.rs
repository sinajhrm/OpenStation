//! Path from edges: pick one or multiple straight/circular edges (or whole face
//! loops) in 3D to generate a single combined path. Each picked edge keeps its
//! own lead-in/out, direction, overlap, approach/depart, approximation, offsets,
//! speeds/zones, and optional custom module instructions/calls inserted before
//! or after approach, lead-in, lead-out, or depart.

use super::shell::fill;
use super::{OpenStationApp, ProgramTab, StationTab, Tool};
use crate::edgepath::{
    BackupTarget, Direction, EdgeInstruction, EdgePathSettings, EdgePick, EdgeSegmentSpec,
    HookPoint, MultiEdgePathPlan,
};
use crate::i18n::{WorkText as W, tw};
use crate::program;
use eframe::egui;
use glam::{DVec2, DVec3};
use station_model::scene::{ObjectId, Pose};
use station_model::toolpath::{Lead, LeadKind, MoveType, Orientation, Role, Side};

/// Picked edges: orange.
const PICKED: egui::Color32 = egui::Color32::from_rgb(255, 150, 40);
/// The active picked edge being edited: bright gold.
const ACTIVE_EDGE: egui::Color32 = egui::Color32::from_rgb(255, 232, 110);
/// The edge under the pointer: light blue.
const HOVER: egui::Color32 = egui::Color32::from_rgb(140, 205, 255);

/// The Path from edges state.
#[derive(Debug)]
pub(super) struct EdgesUi {
    /// Picked edge segments in execution order; each carries its own settings
    /// and hook instructions and combines into ONE single path.
    pub segments: Vec<EdgeSegmentSpec>,
    /// Which segment in `segments` is currently selected for editing (`None`
    /// edits the default settings for newly picked edges).
    pub selected: Option<usize>,
    /// Default settings copied into newly picked edges, plus the output path
    /// name and station work object.
    pub settings: EdgePathSettings,
    /// When `true`, clicking an edge adds it as a new segment to the single
    /// path instead of replacing previous picks.
    pub multi_add: bool,
    /// When `true`, a click picks the whole loop around the clicked face; when
    /// `false`, a click picks a single straight or circular edge.
    pub loops: bool,
    /// Hook point chosen in the "Add instruction" row.
    pub new_hook: HookPoint,
    /// Statement text typed in the "Add instruction" row.
    pub new_instr: String,
    /// The edge under the pointer (and where the pointer was).
    pub hover: Option<EdgePick>,
    hover_px: Option<DVec2>,
    /// Where a path goes with a backup open.
    pub backup: BackupTarget,
    /// The backup `backup` was defaulted for.
    backup_for: Option<std::path::PathBuf>,
    /// The plan of the current segments and settings.
    pub preview: Option<Result<MultiEdgePathPlan, String>>,
    /// What the preview was computed from.
    preview_key: Option<(Vec<EdgeSegmentSpec>, Vec<Pose>, Pose)>,
}

impl Default for EdgesUi {
    fn default() -> Self {
        Self {
            segments: Vec::new(),
            selected: None,
            settings: EdgePathSettings::default(),
            multi_add: true,
            loops: false,
            new_hook: HookPoint::BeforeLeadIn,
            new_instr: String::new(),
            hover: None,
            hover_px: None,
            backup: BackupTarget {
                module: 0,
                tool: "tool0".to_owned(),
                frame: None,
            },
            backup_for: None,
            preview: None,
            preview_key: None,
        }
    }
}

impl EdgesUi {
    /// Whether no edges are picked.
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    /// Clear all picked edges and preview cache.
    pub fn clear(&mut self) {
        self.segments.clear();
        self.selected = None;
        self.preview = None;
        self.preview_key = None;
    }

    /// Push a picked edge or loop as a new segment inheriting `self.settings`.
    pub fn push_segment(&mut self, picks: Vec<EdgePick>) {
        if picks.is_empty() {
            return;
        }
        let settings = self.settings.clone();
        self.segments.push(EdgeSegmentSpec {
            picks,
            settings,
            instructions: Vec::new(),
        });
        self.selected = Some(self.segments.len() - 1);
    }

    /// All picked curves across every segment.
    fn contains_pick(&self, pick: &EdgePick) -> Option<usize> {
        self.segments
            .iter()
            .position(|seg| seg.picks.iter().any(|p| same(p, pick)))
    }
}

fn same(a: &EdgePick, b: &EdgePick) -> bool {
    a.object == b.object && a.curve == b.curve
}

pub(super) fn direction_label(d: Direction) -> &'static str {
    tw(match d {
        Direction::Ccw => W::DirCcw,
        Direction::Cw => W::DirCw,
        Direction::AsPicked => W::DirAsPicked,
        Direction::Reversed => W::DirReversed,
    })
}

pub(super) fn lead_label(k: LeadKind) -> &'static str {
    tw(match k {
        LeadKind::None => W::LeadNone,
        LeadKind::Line => W::LeadLine,
        LeadKind::Arc => W::LeadArc,
    })
}

pub(super) fn hook_label(h: HookPoint) -> &'static str {
    tw(match h {
        HookPoint::BeforeApproach => W::HookBeforeApproach,
        HookPoint::AfterApproach => W::HookAfterApproach,
        HookPoint::BeforeLeadIn => W::HookBeforeLeadIn,
        HookPoint::AfterLeadIn => W::HookAfterLeadIn,
        HookPoint::BeforeLeadOut => W::HookBeforeLeadOut,
        HookPoint::AfterLeadOut => W::HookAfterLeadOut,
        HookPoint::AfterDepart => W::HookAfterDepart,
    })
}

fn role_color(role: Role) -> egui::Color32 {
    match role {
        Role::Approach | Role::Depart => egui::Color32::from_rgb(160, 165, 180),
        Role::LeadIn => egui::Color32::from_rgb(80, 220, 120),
        Role::Process => egui::Color32::from_rgb(70, 200, 235),
        Role::LeadOut => egui::Color32::from_rgb(235, 110, 200),
    }
}

/// A lead's kind, size and side.
fn lead_editor(ui: &mut egui::Ui, lead: &mut Lead, salt: &str) {
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt((salt, "kind"))
            .selected_text(lead_label(lead.kind))
            .width(70.0)
            .show_ui(ui, |ui| {
                for k in [LeadKind::None, LeadKind::Line, LeadKind::Arc] {
                    ui.selectable_value(&mut lead.kind, k, lead_label(k));
                }
            });
        if lead.kind != LeadKind::None {
            if lead.size <= 0.0 {
                lead.size = 10.0;
            }
            ui.add(
                crate::ui::kit::num(&mut lead.size)
                    .range(0.1..=500.0)
                    .speed(0.5)
                    .max_decimals(2)
                    .suffix(" mm"),
            )
            .on_hover_text(tw(W::LeadSizeHint));
            ui.radio_value(&mut lead.side, Side::Outside, tw(W::SideOutside));
            ui.radio_value(&mut lead.side, Side::Inside, tw(W::SideInside));
        }
    });
}

impl OpenStationApp {
    /// Show the panel where Path from edges lives (with a backup: its tab;
    /// without: the Program tab's From edges view).
    pub(super) fn show_edges_panel(&mut self) {
        self.focus_dock_panel(super::dock::DockPanel::Program);
        if self.automation.state.cell.is_some() {
            self.cell_ui.tab = super::cell::CellTab::Edges;
        } else {
            self.station_tab = StationTab::Program;
            self.program_tab = ProgramTab::Edges;
        }
    }

    /// A click with the Edges tool.
    pub(super) fn edge_click(&mut self, pixel: DVec2, vp: DVec2, add: bool, one: bool) {
        let state = &mut self.automation.state;
        let Some(pick) = state.pick_edge(pixel, vp) else {
            self.status = tw(W::NoEdgeThere).to_owned();
            return;
        };
        let new = if self.work.edges.loops && !one {
            state.edge_loop(&pick)
        } else {
            vec![pick]
        };
        let e = &mut self.work.edges;
        if let Some(existing) = e.contains_pick(&pick) {
            if add {
                // Shift+click on an already-picked edge removes it.
                e.segments.remove(existing);
                e.selected = if e.segments.is_empty() {
                    None
                } else {
                    Some(existing.min(e.segments.len() - 1))
                };
            } else {
                // Plain click on an already-picked edge focuses it for editing.
                e.selected = Some(existing);
            }
        } else if e.multi_add || add || one {
            e.push_segment(new);
        } else {
            e.segments.clear();
            e.push_segment(new);
        }
        let n = e.segments.len();
        self.update_edge_preview();
        let length = match &self.work.edges.preview {
            Some(Ok(multi)) => multi
                .plan
                .contours
                .iter()
                .map(station_model::toolpath::Contour::length)
                .sum(),
            _ => 0.0,
        };
        self.status = fill(tw(W::StatusEdgesPicked), &[&n, &format!("{length:.1}")]);
        self.show_edges_panel();
    }

    /// Track the edge under the pointer while the Edges tool is on.
    pub(super) fn edge_hover(&mut self, pixel: Option<DVec2>, vp: DVec2) {
        if self.tool != Tool::Edges {
            self.work.edges.hover = None;
            return;
        }
        let Some(pixel) = pixel else {
            self.work.edges.hover = None;
            self.work.edges.hover_px = None;
            return;
        };
        if self
            .work
            .edges
            .hover_px
            .is_some_and(|p| p.distance(pixel) < 0.5)
        {
            return;
        }
        self.work.edges.hover_px = Some(pixel);
        self.work.edges.hover = self.automation.state.pick_edge(pixel, vp);
    }

    /// Re-plan when the picked segments, settings or a part moved.
    pub(super) fn update_edge_preview(&mut self) {
        let e = &mut self.work.edges;
        if e.segments.is_empty() {
            e.preview = None;
            e.preview_key = None;
            return;
        }
        let state = &self.automation.state;
        let poses: Vec<Pose> = e
            .segments
            .iter()
            .flat_map(|seg| seg.picks.iter())
            .map(|p| state.station.world_pose(p.object).unwrap_or(Pose::IDENTITY))
            .collect();
        let tool = if state.cell.is_some() {
            state
                .backup_tool(&e.backup.tool)
                .map_or(Pose::IDENTITY, |t| t.1)
        } else {
            state.robot.as_ref().map_or(Pose::IDENTITY, |r| r.tframe())
        };
        let key = (e.segments.clone(), poses, tool);
        if e.preview_key.as_ref() == Some(&key) {
            return;
        }
        e.preview = Some(state.plan_multi_edge_path_with(&e.segments, tool));
        e.preview_key = Some(key);
    }

    /// The Path from edges panel.
    #[allow(clippy::too_many_lines)]
    pub(super) fn edge_path_panel(&mut self, ui: &mut egui::Ui) {
        let cell_mode = self.automation.state.cell.is_some();
        let state = &self.automation.state;
        let e = &mut self.work.edges;
        if let Some(cell) = state.cell.as_ref()
            && e.backup_for.as_ref() != Some(&cell.origin)
        {
            if let Some(d) = state.backup_defaults() {
                e.backup = d;
            }
            e.backup_for = Some(cell.origin.clone());
        }
        if let Some(sel) = e.selected
            && sel >= e.segments.len()
        {
            e.selected = e.segments.len().checked_sub(1);
        }

        ui.label(egui::RichText::new(tw(W::EdgesIntro)).small().weak());
        let mut tool_on = false;
        let mut clear = false;
        ui.horizontal_wrapped(|ui| {
            let on = self.tool == Tool::Edges;
            if ui
                .selectable_label(on, tw(W::ToolEdges))
                .on_hover_text(tw(W::ToolEdgesHint))
                .clicked()
                && !on
            {
                tool_on = true;
            }
            if ui
                .add_enabled(
                    !self.work.edges.is_empty(),
                    egui::Button::new(tw(W::ClearPicks)),
                )
                .clicked()
            {
                clear = true;
            }
            ui.weak(fill(tw(W::PickedCount), &[&self.work.edges.segments.len()]));
        });
        if tool_on {
            self.set_tool(Tool::Edges);
        }
        if clear {
            self.work.edges.clear();
        }
        self.edge_path_summary(ui, cell_mode);

        // Pick mode: Single edge (straight or circular) vs Face loop, plus
        // multi-edge accumulation toggle.
        let frames = self.automation.state.work_objects();
        let avail_procs = self.automation.state.available_module_procs();
        let seg_meta: Vec<(&'static str, f64)> = self
            .work
            .edges
            .segments
            .iter()
            .map(|seg| self.automation.state.edge_segment_summary(&seg.picks))
            .collect();

        let e = &mut self.work.edges;
        super::kit::segmented(
            ui,
            &mut e.loops,
            &[(false, tw(W::EdgePickSingle)), (true, tw(W::EdgePickLoop))],
        );
        ui.checkbox(&mut e.multi_add, tw(W::EdgeMultiAdd))
            .on_hover_text(tw(W::EdgeMultiAddHint));

        // Picked edges list: reorder, select to edit individual properties, or
        // remove; plus "Apply to all" to copy the active edge's settings.
        if !e.segments.is_empty() {
            ui.add_space(4.0);
            let mut move_up: Option<usize> = None;
            let mut move_down: Option<usize> = None;
            let mut remove_idx: Option<usize> = None;
            let mut apply_all = false;
            super::kit::card(
                ui,
                &fill(tw(W::EdgeListTitle), &[&e.segments.len()]),
                |ui| {
                    let count = e.segments.len();
                    for (idx, seg) in e.segments.iter().enumerate() {
                        let (kind, len) = seg_meta.get(idx).copied().unwrap_or(("Edge", 0.0));
                        let is_sel = e.selected == Some(idx);
                        let has_lead = seg.settings.toolpath.lead_in.kind != LeadKind::None
                            || seg.settings.toolpath.lead_out.kind != LeadKind::None;
                        let n_ins = seg
                            .instructions
                            .iter()
                            .filter(|i| !i.statement.trim().is_empty())
                            .count();
                        let mut label = format!("#{} · {} · {:.1} mm", idx + 1, kind, len);
                        if has_lead {
                            label.push_str(" · Lead");
                        }
                        if n_ins > 0 {
                            label.push_str(&format!(" · +{n_ins}"));
                        }
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let avail = (ui.available_width() - 82.0).max(80.0);
                            if ui
                                .add_sized(
                                    [avail, 20.0],
                                    egui::Button::selectable(is_sel, label).truncate(),
                                )
                                .clicked()
                            {
                                e.selected = Some(idx);
                            }
                            if ui
                                .add_enabled(idx > 0, egui::Button::new("^").small())
                                .clicked()
                            {
                                move_up = Some(idx);
                            }
                            if ui
                                .add_enabled(idx + 1 < count, egui::Button::new("v").small())
                                .clicked()
                            {
                                move_down = Some(idx);
                            }
                            if ui.small_button("×").clicked() {
                                remove_idx = Some(idx);
                            }
                        });
                    }
                    if e.segments.len() > 1 && e.selected.is_some() {
                        ui.add_space(3.0);
                        if ui
                            .small_button(tw(W::EdgeApplyAll))
                            .on_hover_text(tw(W::EdgeApplyAllTip))
                            .clicked()
                        {
                            apply_all = true;
                        }
                    }
                },
            );
            if let Some(i) = move_up {
                e.segments.swap(i - 1, i);
                e.selected = Some(i - 1);
            }
            if let Some(i) = move_down {
                e.segments.swap(i, i + 1);
                e.selected = Some(i + 1);
            }
            if let Some(i) = remove_idx {
                e.segments.remove(i);
                e.selected = if e.segments.is_empty() {
                    None
                } else {
                    Some(i.min(e.segments.len() - 1))
                };
            }
            if apply_all && let Some(sel) = e.selected {
                let template_s = e.segments[sel].settings.clone();
                let template_i = e.segments[sel].instructions.clone();
                for (i, seg) in e.segments.iter_mut().enumerate() {
                    if i != sel {
                        seg.settings = template_s.clone();
                        seg.instructions = template_i.clone();
                    }
                }
            }
        }

        // Heading showing whether controls edit one specific edge or defaults.
        let editing_sel = e.selected.filter(|&i| i < e.segments.len());
        let header_note = if let Some(sel) = editing_sel {
            let (kind, len) = seg_meta.get(sel).copied().unwrap_or(("Edge", 0.0));
            fill(
                tw(W::EdgeEditingOne),
                &[&(sel + 1), &kind, &format!("{len:.1}")],
            )
        } else {
            tw(W::EdgeEditingDefaults).to_owned()
        };
        ui.label(
            egui::RichText::new(header_note)
                .small()
                .strong()
                .color(ui.visuals().selection.bg_fill),
        );

        let s: &mut EdgePathSettings = match editing_sel {
            Some(sel) => &mut e.segments[sel].settings,
            None => &mut e.settings,
        };

        egui::CollapsingHeader::new(tw(W::SectionDirection))
            .id_salt("edge_dir")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for d in Direction::ALL {
                        ui.selectable_value(&mut s.direction, d, direction_label(d));
                    }
                });
                ui.checkbox(&mut s.start_at_pick, tw(W::StartAtClick))
                    .on_hover_text(tw(W::StartAtClickHint));
                let mut follow = s.toolpath.orientation == Orientation::FollowPath;
                ui.horizontal_wrapped(|ui| {
                    ui.radio_value(&mut follow, false, tw(W::OrientFixed))
                        .on_hover_text(tw(W::OrientFixedHint));
                    ui.radio_value(&mut follow, true, tw(W::OrientFollow))
                        .on_hover_text(tw(W::OrientFollowHint));
                });
                s.toolpath.orientation = if follow {
                    Orientation::FollowPath
                } else {
                    Orientation::Fixed(DVec3::X)
                };
            });

        egui::CollapsingHeader::new(tw(W::SectionLeads))
            .id_salt("edge_leads")
            .default_open(true)
            .show(ui, |ui| {
                ui.label(tw(W::LeadIn));
                lead_editor(ui, &mut s.toolpath.lead_in, "lead_in");
                ui.label(tw(W::LeadOut));
                lead_editor(ui, &mut s.toolpath.lead_out, "lead_out");
                egui::Grid::new("edge_heights")
                    .num_columns(2)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(tw(W::Overlap)).on_hover_text(tw(W::OverlapHint));
                        ui.add(
                            crate::ui::kit::num(&mut s.toolpath.overlap_mm)
                                .range(0.0..=1000.0)
                                .speed(0.5)
                                .suffix(" mm"),
                        );
                        ui.end_row();
                        ui.label(tw(W::Approach)).on_hover_text(tw(W::ApproachHint));
                        ui.add(
                            crate::ui::kit::num(&mut s.toolpath.approach_mm)
                                .range(0.0..=2000.0)
                                .speed(1.0)
                                .suffix(" mm"),
                        );
                        ui.end_row();
                        ui.label(tw(W::Depart));
                        ui.add(
                            crate::ui::kit::num(&mut s.toolpath.depart_mm)
                                .range(0.0..=2000.0)
                                .speed(1.0)
                                .suffix(" mm"),
                        );
                        ui.end_row();
                    });
            });

        // Per-edge custom module instructions & calls (before/after approach,
        // lead-in, lead-out, or depart).
        if let Some(sel) = editing_sel {
            let instrs = &mut e.segments[sel].instructions;
            let mut drop_ins: Option<usize> = None;
            egui::CollapsingHeader::new(format!("{} ({})", tw(W::EdgeInstrTitle), instrs.len()))
                .id_salt("edge_instrs")
                .default_open(true)
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(tw(W::EdgeInstrHint)).small().weak());
                    if instrs.is_empty() {
                        ui.weak(tw(W::EdgeInstrEmpty));
                    } else {
                        for (k, ins) in instrs.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 3.0;
                                egui::ComboBox::from_id_salt(("edge_ins_hook", sel, k))
                                    .selected_text(hook_label(ins.hook))
                                    .width(102.0)
                                    .show_ui(ui, |ui| {
                                        for h in HookPoint::ALL {
                                            ui.selectable_value(&mut ins.hook, h, hook_label(h));
                                        }
                                    });
                                let w = (ui.available_width() - 26.0).max(70.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut ins.statement)
                                        .font(egui::TextStyle::Monospace)
                                        .desired_width(w),
                                );
                                if ui.small_button("×").clicked() {
                                    drop_ins = Some(k);
                                }
                            });
                        }
                    }
                    if let Some(k) = drop_ins {
                        instrs.remove(k);
                    }
                    ui.add_space(3.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        egui::ComboBox::from_id_salt("edge_new_hook")
                            .selected_text(hook_label(e.new_hook))
                            .width(108.0)
                            .show_ui(ui, |ui| {
                                for h in HookPoint::ALL {
                                    ui.selectable_value(&mut e.new_hook, h, hook_label(h));
                                }
                            });
                        if !avail_procs.is_empty() {
                            egui::ComboBox::from_id_salt("edge_pick_proc")
                                .selected_text(tw(W::EdgeInstrFromModule))
                                .width(116.0)
                                .show_ui(ui, |ui| {
                                    for (pname, mname) in &avail_procs {
                                        let label = format!("{pname} ({mname})");
                                        if ui.selectable_label(false, label).clicked() {
                                            instrs.push(EdgeInstruction {
                                                hook: e.new_hook,
                                                statement: format!("{pname};"),
                                            });
                                        }
                                    }
                                });
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        let w = (ui.available_width() - 52.0).max(80.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut e.new_instr)
                                .hint_text(tw(W::EdgeInstrPlaceholder))
                                .font(egui::TextStyle::Monospace)
                                .desired_width(w),
                        );
                        let enter =
                            resp.lost_focus() && ui.input(|inp| inp.key_pressed(egui::Key::Enter));
                        let can_add = !e.new_instr.trim().is_empty();
                        if (ui
                            .add_enabled(can_add, egui::Button::new(tw(W::EdgeInstrAdd)))
                            .clicked()
                            || (enter && can_add))
                            && can_add
                        {
                            instrs.push(EdgeInstruction {
                                hook: e.new_hook,
                                statement: e.new_instr.trim().to_owned(),
                            });
                            e.new_instr.clear();
                        }
                    });
                });
        }

        let s: &mut EdgePathSettings = match editing_sel {
            Some(sel) => &mut e.segments[sel].settings,
            None => &mut e.settings,
        };

        egui::CollapsingHeader::new(tw(W::SectionApprox))
            .id_salt("edge_approx")
            .default_open(false)
            .show(ui, |ui| {
                use station_model::toolpath::Approximation as A;
                let mut mode = match s.toolpath.approximation {
                    A::Circular => 0,
                    A::Linear { .. } => 1,
                    A::Constant { .. } => 2,
                };
                ui.horizontal_wrapped(|ui| {
                    ui.radio_value(&mut mode, 0, tw(W::ApproxCircular))
                        .on_hover_text(tw(W::ApproxCircularHint));
                    ui.radio_value(&mut mode, 1, tw(W::ApproxLinear))
                        .on_hover_text(tw(W::ApproxLinearHint));
                    ui.radio_value(&mut mode, 2, tw(W::ApproxConstant))
                        .on_hover_text(tw(W::ApproxConstantHint));
                });
                s.toolpath.approximation = match (mode, s.toolpath.approximation) {
                    (0, _) => A::Circular,
                    (1, l @ A::Linear { .. }) | (2, l @ A::Constant { .. }) => l,
                    (1, _) => A::Linear {
                        tolerance_mm: 0.1,
                        min_distance_mm: 3.0,
                    },
                    _ => A::Constant { step_mm: 5.0 },
                };
                egui::Grid::new("edge_approx_grid")
                    .num_columns(2)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        let mm = |ui: &mut egui::Ui, v: &mut f64, lo: f64| {
                            ui.add(
                                crate::ui::kit::num(v)
                                    .range(lo..=10_000.0)
                                    .speed(0.1)
                                    .max_decimals(3)
                                    .suffix(" mm"),
                            );
                        };
                        match &mut s.toolpath.approximation {
                            A::Circular => {}
                            A::Linear {
                                tolerance_mm,
                                min_distance_mm,
                            } => {
                                ui.label(tw(W::ApproxTolerance));
                                mm(ui, tolerance_mm, 0.001);
                                ui.end_row();
                                ui.label(tw(W::ApproxMinDistance));
                                mm(ui, min_distance_mm, 0.0);
                                ui.end_row();
                            }
                            A::Constant { step_mm } => {
                                ui.label(tw(W::ApproxStep));
                                mm(ui, step_mm, 0.01);
                                ui.end_row();
                            }
                        }
                        ui.label(tw(W::StartOffset))
                            .on_hover_text(tw(W::OffsetHint));
                        mm(ui, &mut s.toolpath.start_offset_mm, 0.0);
                        ui.end_row();
                        ui.label(tw(W::EndOffset)).on_hover_text(tw(W::OffsetHint));
                        mm(ui, &mut s.toolpath.end_offset_mm, 0.0);
                        ui.end_row();
                    });
            });

        egui::CollapsingHeader::new(tw(W::SectionSpeeds))
            .id_salt("edge_speeds")
            .default_open(false)
            .show(ui, |ui| {
                egui::Grid::new("edge_speed_grid")
                    .num_columns(3)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        for (label, speed, zone, salt) in [
                            (
                                W::ProcessMotion,
                                &mut s.process_speed,
                                &mut s.process_zone,
                                "p",
                            ),
                            (
                                W::TravelMotion,
                                &mut s.travel_speed,
                                &mut s.travel_zone,
                                "t",
                            ),
                        ] {
                            ui.label(tw(label));
                            egui::ComboBox::from_id_salt(("edge_speed", salt))
                                .selected_text(speed.clone())
                                .width(70.0)
                                .show_ui(ui, |ui| {
                                    for v in program::SPEEDS {
                                        ui.selectable_value(speed, v.to_owned(), v);
                                    }
                                });
                            egui::ComboBox::from_id_salt(("edge_zone", salt))
                                .selected_text(zone.clone())
                                .width(60.0)
                                .show_ui(ui, |ui| {
                                    for z in program::ZONES {
                                        ui.selectable_value(zone, z.to_owned(), z);
                                    }
                                });
                            ui.end_row();
                        }
                    });
                ui.label(egui::RichText::new(tw(W::FineHint)).small().weak());
            });

        let global_s = &mut e.settings;
        egui::CollapsingHeader::new(tw(W::SectionWhere))
            .id_salt("edge_where")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tw(W::PathName));
                    ui.add(
                        egui::TextEdit::singleline(&mut global_s.name)
                            .hint_text(tw(W::PathNameAuto))
                            .desired_width(140.0),
                    );
                });
                if let Some(cell) = self.automation.state.cell.as_ref() {
                    let b = &mut e.backup;
                    let modules: Vec<String> =
                        cell.modules.iter().map(|m| m.file_name.clone()).collect();
                    b.module = b.module.min(modules.len().saturating_sub(1));
                    let mut tools: Vec<String> =
                        cell.build.tools.iter().map(|t| t.name.clone()).collect();
                    if !tools.iter().any(|t| t.eq_ignore_ascii_case("tool0")) {
                        tools.insert(0, "tool0".to_owned());
                    }
                    egui::Grid::new("edge_backup")
                        .num_columns(2)
                        .spacing([8.0, 4.0])
                        .show(ui, |ui| {
                            ui.label(tw(W::IntoModule));
                            egui::ComboBox::from_id_salt("edge_module")
                                .selected_text(modules.get(b.module).cloned().unwrap_or_default())
                                .show_ui(ui, |ui| {
                                    for (i, m) in modules.iter().enumerate() {
                                        ui.selectable_value(&mut b.module, i, m);
                                    }
                                });
                            ui.end_row();
                            ui.label(tw(W::WithTool));
                            egui::ComboBox::from_id_salt("edge_tool")
                                .selected_text(b.tool.clone())
                                .show_ui(ui, |ui| {
                                    for t in &tools {
                                        ui.selectable_value(&mut b.tool, t.clone(), t);
                                    }
                                });
                            ui.end_row();
                            ui.label(tw(W::InFrame));
                            let bframes: Vec<(Option<usize>, String)> =
                                std::iter::once((None, "wobj0".to_owned()))
                                    .chain(
                                        cell.build
                                            .frames
                                            .iter()
                                            .enumerate()
                                            .map(|(i, f)| (Some(i), f.name.clone())),
                                    )
                                    .collect();
                            let shown = bframes
                                .iter()
                                .find(|(i, _)| *i == b.frame)
                                .map_or_else(String::new, |(_, n)| n.clone());
                            egui::ComboBox::from_id_salt("edge_wobj")
                                .selected_text(shown)
                                .show_ui(ui, |ui| {
                                    for (i, n) in &bframes {
                                        ui.selectable_value(&mut b.frame, *i, n);
                                    }
                                });
                            ui.end_row();
                        });
                    ui.label(egui::RichText::new(tw(W::BackupConfHint)).small().weak());
                } else {
                    ui.horizontal(|ui| {
                        ui.label(tw(W::InFrame));
                        let shown = global_s
                            .frame
                            .and_then(|f| frames.iter().find(|(id, _)| *id == f))
                            .map_or_else(|| tw(W::WorldGroup).to_owned(), |(_, n)| n.clone());
                        egui::ComboBox::from_id_salt("edge_frame")
                            .selected_text(shown)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut global_s.frame,
                                    None::<ObjectId>,
                                    tw(W::WorldGroup),
                                );
                                for (id, n) in &frames {
                                    ui.selectable_value(&mut global_s.frame, Some(*id), n);
                                }
                            });
                    });
                }
            });
    }

    /// What the picks will make (edges, moves, length, instructions, reach) and
    /// Create, kept at the top of the panel so they stay in view while editing.
    fn edge_path_summary(&mut self, ui: &mut egui::Ui, cell_mode: bool) {
        self.update_edge_preview();
        let mut ready = false;
        match &self.work.edges.preview {
            None => {
                ui.weak(tw(W::PickSomeEdges));
            }
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            Some(Ok(multi)) => {
                let length: f64 = multi
                    .plan
                    .contours
                    .iter()
                    .map(station_model::toolpath::Contour::length)
                    .sum();
                ui.label(fill(
                    tw(W::PreviewLineMulti),
                    &[
                        &multi.segments.len(),
                        &multi.plan.moves.len(),
                        &format!("{length:.1}"),
                        &multi.instructions.len(),
                    ],
                ));
                let bad = multi.plan.unreachable();
                if multi.plan.reach.is_none() {
                    ui.weak(tw(W::NoRobotReach));
                } else if bad > 0 {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        fill(tw(W::Unreachable), &[&bad]),
                    );
                } else {
                    ui.colored_label(egui::Color32::from_rgb(110, 210, 130), tw(W::AllReachable));
                }
                ready = true;
            }
        }
        let mut create = false;
        ui.horizontal_wrapped(|ui| {
            let label = if cell_mode {
                tw(W::CreateInBackup)
            } else {
                tw(W::CreatePath)
            };
            if super::kit::primary(ui, label, ready).clicked() {
                create = true;
            }
        });
        if create {
            self.create_edge_path_now();
        }
        ui.separator();
    }

    /// Make the previewed single path (station program or backup).
    pub(super) fn create_edge_path_now(&mut self) {
        let e = &self.work.edges;
        let (segments, path_name, frame, backup) = (
            e.segments.clone(),
            e.settings.name.clone(),
            e.settings.frame,
            e.backup.clone(),
        );
        let state = &mut self.automation.state;
        let result = if state.cell.is_some() {
            state.create_multi_edge_path_in_backup(&segments, &path_name, &backup)
        } else {
            state.create_multi_edge_path(&segments, &path_name, frame)
        };
        match result {
            Ok(made) => {
                let mut status = fill(
                    tw(W::StatusPathMade),
                    &[&made.name, &made.moves, &made.targets],
                );
                if made.unreachable > 0 {
                    status.push_str(&fill(tw(W::StatusSomeUnreachable), &[&made.unreachable]));
                }
                self.status = status;
                if let Some(i) = made.index {
                    self.work.selected_path = i;
                }
                self.work.edges.clear();
                self.work.edges.settings.name.clear();
                self.after_change();
                if self.automation.state.cell.is_some() {
                    self.after_backup_routine_added(&made.name);
                } else {
                    self.station_tab = StationTab::Program;
                    self.program_tab = ProgramTab::Rows;
                }
            }
            Err(e) => self.status = e,
        }
    }

    /// Draw the edge under the pointer, all picked segments (with active
    /// highlight + sequence number pills), and the combined planned path.
    pub(super) fn edges_overlay(&self, ui: &egui::Ui, rect: egui::Rect) {
        let e = &self.work.edges;
        if e.segments.is_empty() && e.hover.is_none() {
            return;
        }
        let state = &self.automation.state;
        let vp = DVec2::new(f64::from(rect.width()), f64::from(rect.height()));
        let painter = ui.painter_at(rect);
        let to_screen = |p: DVec3| {
            state
                .camera
                .project(p, vp)
                .map(|s| rect.min + egui::vec2(s.x as f32, s.y as f32))
        };
        let polyline = |pts: &[DVec3], width: f32, color: egui::Color32| {
            for w in pts.windows(2) {
                if let (Some(a), Some(b)) = (to_screen(w[0]), to_screen(w[1])) {
                    painter.line_segment([a, b], egui::Stroke::new(width, color));
                }
            }
        };
        if let Some(h) = &e.hover
            && e.contains_pick(h).is_none()
        {
            polyline(&state.edge_points(h), 3.0, HOVER);
        }
        for (idx, seg) in e.segments.iter().enumerate() {
            let is_sel = e.selected == Some(idx);
            let col = if is_sel { ACTIVE_EDGE } else { PICKED };
            let w = if is_sel { 4.5 } else { 3.2 };
            for p in &seg.picks {
                polyline(&state.edge_points(p), w, col);
            }
            if let Some(first) = seg.picks.first()
                && let Some(pos) = to_screen(first.point)
            {
                let tag = format!("#{}", idx + 1);
                let galley = painter.layout_no_wrap(
                    tag,
                    egui::FontId::proportional(11.0),
                    egui::Color32::BLACK,
                );
                let pill_min = pos + egui::vec2(6.0, -16.0);
                let pill =
                    egui::Rect::from_min_size(pill_min, galley.size() + egui::vec2(8.0, 4.0));
                painter.rect_filled(pill, 4.0, col);
                painter.galley(
                    pill_min + egui::vec2(4.0, 2.0),
                    galley,
                    egui::Color32::BLACK,
                );
            }
        }
        let Some(Ok(multi)) = &e.preview else {
            return;
        };
        let plan = &multi.plan;
        // The planned moves, coloured by role, with an arrow in each.
        let mut from: Option<DVec3> = None;
        for m in &plan.moves {
            let to = m.to.translation;
            let color = role_color(m.role);
            let Some(a) = from else {
                from = Some(to);
                if let Some(s) = to_screen(to) {
                    painter.circle_stroke(s, 5.0, egui::Stroke::new(2.0, color));
                }
                continue;
            };
            let pts: Vec<DVec3> = match m.kind {
                MoveType::Circular { via } => arc_points(a, via.translation, to),
                _ => vec![a, to],
            };
            let width = if m.role == Role::Process { 2.5 } else { 1.6 };
            polyline(&pts, width, color);
            let mid = pts.len() / 2;
            let (p, q) = if pts.len() > 2 {
                (pts[mid.saturating_sub(1)], pts[mid])
            } else {
                (a, (a + to) * 0.5)
            };
            if let (Some(sp), Some(sq)) = (to_screen(p), to_screen(q)) {
                let d = sq - sp;
                if d.length() > 0.5 {
                    let d = d.normalized();
                    let n = egui::vec2(-d.y, d.x);
                    let tip = sq;
                    painter.add(egui::Shape::convex_polygon(
                        vec![
                            tip + d * 6.0,
                            tip - d * 4.0 + n * 4.5,
                            tip - d * 4.0 - n * 4.5,
                        ],
                        color,
                        egui::Stroke::NONE,
                    ));
                }
            }
            if m.stop
                && let Some(s) = to_screen(to)
            {
                painter.circle_filled(s, 3.0, color);
            }
            from = Some(to);
        }
        if let Some(reach) = &plan.reach {
            for (m, ok) in plan.moves.iter().zip(reach) {
                if !ok && let Some(s) = to_screen(m.to.translation) {
                    painter.circle_stroke(
                        s,
                        7.0,
                        egui::Stroke::new(2.0, egui::Color32::from_rgb(240, 70, 60)),
                    );
                }
            }
        }
    }
}

/// Points along the circle through `a`, `via` and `b`, from `a` to `b`;
/// a straight line when the three are in a line.
fn arc_points(a: DVec3, via: DVec3, b: DVec3) -> Vec<DVec3> {
    let (u, v) = (via - a, b - a);
    let n = u.cross(v);
    let nn = n.length_squared();
    if nn < 1e-12 {
        return vec![a, b];
    }
    let centre = a + (v * u.length_squared() - u * v.length_squared()).cross(n) * (0.5 / nn);
    let axis = n / nn.sqrt();
    let (ra, rb) = (a - centre, b - centre);
    let mut sweep = axis.dot(ra.cross(rb)).atan2(ra.dot(rb));
    if sweep <= 0.0 {
        sweep += std::f64::consts::TAU;
    }
    let steps = ((sweep / 5f64.to_radians()).ceil() as usize).clamp(2, 128);
    (0..=steps)
        .map(|k| {
            #[allow(clippy::cast_precision_loss)]
            let t = sweep * k as f64 / steps as f64;
            centre + glam::DQuat::from_axis_angle(axis, t) * ra
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arc_points_pass_through_the_circle_point() {
        let a = DVec3::new(10.0, 0.0, 0.0);
        let via = DVec3::new(0.0, 10.0, 0.0);
        let b = DVec3::new(-10.0, 0.0, 0.0);
        let pts = arc_points(a, via, b);
        assert!(pts.iter().all(|p| (p.length() - 10.0).abs() < 1e-9));
        assert!(pts.iter().any(|p| p.distance(via) < 0.5));
        assert!(pts.last().is_some_and(|p| p.distance(b) < 1e-9));
        assert_eq!(arc_points(a, DVec3::ZERO, b).len(), 2);
    }
}
