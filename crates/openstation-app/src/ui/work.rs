//! Programming a station from scratch: File ▸ New station, the Paths &
//! Targets tree (left), and the path editor (Program tab): paths as
//! procedures, their moves, teaching from the robot, adding any target.

use super::clip::TreePick;
use super::shell::fill;
use super::{BrowserTab, Focus, OpenStationApp, ProgramTab, StationTab, Tool};
use crate::align::FrameChoice;
use crate::i18n::{Text, WorkText as W, tr, tw};
use crate::modeling::{NewStation, robot_choices, robot_label, robot_name};
use crate::program::{self, MoveKind, ProgramRow, StepRef};
use crate::selection::SelKey;
use crate::state::AppState;
use eframe::egui;
use glam::DVec3;
use station_model::scene::{ObjectId, ObjectKind, Pose, TargetId};
use station_model::shapes::ShapeSpec;
use station_model::toolpath::{Lead, LeadKind, Side};

/// The `--demo-work` scenes: the New station window, the Geometry tab,
/// edges picked with the path previewed, the path made and simulated.
/// `newlist` is the New station window with its robot list open.
pub const DEMO_WORK: [&str; 13] = [
    "optimize", "frame3", "new", "newlist", "geometry", "edges", "path", "tool", "target",
    "pattern", "export", "calls", "reach",
];

/// The UI state of the work features (new station, paths, geometry, paths
/// from edges).
#[derive(Debug, Default)]
pub(super) struct WorkUi {
    /// The path the Program tab edits and the tree highlights.
    pub selected_path: usize,
    /// What the tree or the path editor picked last (copy takes it).
    pub tree_pick: Option<super::clip::TreePick>,
    /// The target the Add move buttons use.
    pub add_target: Option<TargetId>,
    /// The move selected in the Paths editor.
    pub selected_row: Option<usize>,
    /// The New station window, open when set.
    pub new_station: Option<NewStation>,
    /// `--demo-work newlist`: hold the window's robot list open for a
    /// verification screenshot.
    pub demo_robot_list: bool,
    /// Why the last New station attempt failed.
    pub new_station_error: Option<String>,
    /// The Geometry tab.
    pub geometry: super::shapes::GeometryUi,
    /// Path from edges.
    pub edges: super::edges::EdgesUi,
    /// The Robot tab's tool fields.
    pub tool_fields: Option<super::programming::ToolFields>,
    /// The New station window's tool fields (`None`: tool0).
    pub new_tool: Option<super::programming::ToolFields>,
    /// The Create target window, open when set.
    pub create_target: Option<super::programming::CreateTargetUi>,
    /// The Repeat path window: path, pattern, last error.
    pub pattern: Option<(usize, crate::workflow::Pattern, Option<String>)>,
    /// The Export to controller backup window.
    pub export: Option<super::programming::ExportUi>,
    /// The Work object from 3 points window.
    pub frame3: Option<super::programming::Frame3Ui>,
    /// The orientation optimizer.
    pub opt: super::optimizer::OptState,
    /// Search filter for the station Paths & targets browser.
    pub tree_filter: String,
    /// The speed override of the station's runs from the window
    /// (Simulation ▸ Run, Program ▸ Simulate), as an opened backup's Run
    /// tab has one.
    pub run_speed: RunSpeed,
}

/// A speed override in percent, 1 to 100 (100 by default).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RunSpeed(pub f64);

impl Default for RunSpeed {
    fn default() -> Self {
        Self(100.0)
    }
}

impl RunSpeed {
    /// The override as `simulate speed=` takes it: whole percent, 1 to 100.
    pub(super) fn pct(self) -> u8 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let pct = self.0.round().clamp(1.0, 100.0) as u8;
        pct
    }
}

impl OpenStationApp {
    /// Set up a `--demo-work` scene (see [`DEMO_WORK`]).
    pub(super) fn demo_work(&mut self, name: &str) {
        if name == "new" || name == "newlist" {
            self.open_new_station();
            self.work.demo_robot_list = name == "newlist";
            return;
        }
        let spec = NewStation {
            name: "Demo cell".to_owned(),
            table: true,
            ..NewStation::default()
        };
        let Ok(mut state) = AppState::new_station(&spec) else {
            return;
        };
        state.station.global_mode = self.automation.state.station.global_mode;
        let plate = state
            .add_shape(
                &ShapeSpec::Box {
                    size: DVec3::new(400.0, 300.0, 20.0),
                },
                ObjectKind::Part,
                Pose::from_translation(DVec3::new(1400.0, -150.0, 720.0)),
            )
            .map(|(id, _)| id);
        let boss = state
            .add_shape(
                &ShapeSpec::Cylinder {
                    radius: 40.0,
                    height: 30.0,
                },
                ObjectKind::Part,
                Pose::from_translation(DVec3::new(1680.0, 0.0, 740.0)),
            )
            .map(|(id, _)| id);
        self.automation.state = state;
        self.reset_after_load();
        self.station_tab = StationTab::Program;
        self.browser_tab = BrowserTab::Program;
        let (Ok(plate), Ok(boss)) = (plate, boss) else {
            return;
        };
        if name == "geometry" {
            self.station_tab = StationTab::Geometry;
            self.set_focus(Focus::Object(boss));
            return;
        }
        // The plate's top outline from its front edge, and the boss's rim as
        // two separate edge segments in one combined path.
        let state = &mut self.automation.state;
        let plate_loop = state
            .edge_near(plate, DVec3::new(1500.0, -150.0, 740.0), DVec3::Z)
            .map(|p| state.edge_loop(&p))
            .unwrap_or_default();
        let boss_rim = state
            .edge_near(boss, DVec3::new(1640.0, 0.0, 770.0), DVec3::Z)
            .map(|p| vec![p])
            .unwrap_or_default();
        let e = &mut self.work.edges;
        e.clear();
        e.settings.toolpath.lead_in = Lead {
            kind: LeadKind::Arc,
            size: 15.0,
            side: Side::Outside,
        };
        e.settings.toolpath.lead_out = Lead {
            kind: LeadKind::Line,
            size: 10.0,
            side: Side::Outside,
        };
        e.settings.toolpath.overlap_mm = 5.0;
        e.push_segment(plate_loop);
        e.push_segment(boss_rim);
        if name == "edges"
            && let Some(seg) = e.segments.last_mut()
        {
            seg.instructions.push(crate::edgepath::EdgeInstruction {
                hook: crate::edgepath::HookPoint::BeforeLeadIn,
                statement: "WaitTime 0.2;".to_owned(),
            });
        }
        self.set_tool(Tool::Edges);
        self.update_edge_preview();
        if matches!(name, "optimize" | "frame3") {
            self.create_edge_path_now();
            self.set_tool(Tool::Select);
            self.station_tab = StationTab::Program;
            if name == "optimize" {
                self.program_tab = ProgramTab::Optimize;
                self.analyze_now();
            } else {
                self.program_tab = ProgramTab::Rows;
                self.open_frame3();
            }
            return;
        }
        if matches!(name, "calls" | "reach") {
            // The path from edges, a second path to drop it on (or main
            // run with its reach check).
            self.create_edge_path_now();
            self.set_tool(Tool::Select);
            self.station_tab = StationTab::Program;
            self.program_tab = ProgramTab::Rows;
            self.browser_tab = BrowserTab::Program;
            if name == "calls" {
                let i = self.automation.state.add_path();
                self.work.selected_path = i;
            } else {
                self.station_tab = StationTab::Simulation;
                self.run_simulation();
                self.automation.playback.playing = false;
            }
            return;
        }
        if matches!(name, "tool" | "target" | "pattern" | "export") {
            self.create_edge_path_now();
            self.set_tool(Tool::Select);
            self.station_tab = StationTab::Program;
            self.program_tab = ProgramTab::Rows;
            match name {
                "tool" => self.station_tab = StationTab::Robot,
                "target" => self.open_create_target(),
                "pattern" => self.open_pattern(),
                _ => {
                    let _ = self.automation.state.sync_to_rapid();
                    self.program_tab = ProgramTab::Rapid;
                    self.open_export_backup();
                }
            }
            return;
        }
        if name == "path" {
            self.create_edge_path_now();
            let i = self.work.selected_path;
            self.run_path_simulation(i);
            self.automation.playback.playing = false;
            if let Some(sim) = &self.automation.last_sim {
                self.automation.playback.t = sim.report.cycle_time_s.max(0.0) * 0.55;
            }
            self.apply_playback();
            self.set_tool(Tool::Select);
            self.station_tab = StationTab::Program;
            self.program_tab = ProgramTab::Rows;
        }
    }

    /// File ▸ New station: open the window.
    pub(super) fn open_new_station(&mut self) {
        let mut spec = NewStation::default();
        // Suggest a name nothing open uses.
        if let Some(n) = &self.automation.state.station_name
            && n == &spec.name
        {
            spec.name = "Station_2".to_owned();
        }
        self.work.new_tool = spec
            .tool
            .as_ref()
            .map(|t| super::programming::ToolFields::load(Some(t)));
        self.work.new_station = Some(spec);
        self.work.new_station_error = None;
        self.work.demo_robot_list = false;
    }

    /// The New station window.
    pub(super) fn new_station_window(&mut self, ctx: &egui::Context) {
        let demo_list = self.work.demo_robot_list;
        let Some(spec) = self.work.new_station.as_mut() else {
            return;
        };
        let mut open = true;
        let mut create = false;
        let mut cancel = false;
        egui::Window::new(tw(W::NewStationTitle))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                egui::Grid::new("new_station")
                    .num_columns(2)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(tw(W::NewStationName));
                        ui.add(egui::TextEdit::singleline(&mut spec.name).desired_width(240.0));
                        ui.end_row();
                        ui.label(tw(W::NewStationRobot));
                        let combo = egui::ComboBox::from_id_salt("new_station_robot")
                            .selected_text(robot_label(spec.robot))
                            .width(240.0)
                            .show_ui(ui, |ui| {
                                for r in robot_choices() {
                                    if ui
                                        .selectable_label(spec.robot.id == r.id, robot_label(r))
                                        .clicked()
                                    {
                                        spec.robot = r;
                                    }
                                }
                            });
                        if demo_list {
                            // egui keeps a combo box's list open under its
                            // button id + "popup"; shown from the next frame.
                            egui::Popup::open_id(ui.ctx(), combo.response.id.with("popup"));
                        }
                        ui.end_row();
                        ui.label("");
                        ui.label(
                            egui::RichText::new(tw(W::NewStationRobotHint))
                                .small()
                                .weak(),
                        );
                        ui.end_row();
                        ui.label("");
                        ui.label(egui::RichText::new(tw(W::RobotShapeApprox)).small().weak());
                        ui.end_row();
                        ui.label(tw(W::NewStationRobotWare));
                        ui.add(
                            egui::TextEdit::singleline(&mut spec.robotware).desired_width(120.0),
                        );
                        ui.end_row();
                        ui.label(tw(W::NewStationBase));
                        ui.horizontal(|ui| {
                            for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
                                ui.label(*axis);
                                ui.add(
                                    crate::ui::kit::num(&mut spec.base[i])
                                        .speed(5.0)
                                        .max_decimals(1)
                                        .suffix(" mm"),
                                );
                            }
                        });
                        ui.end_row();
                        ui.label("");
                        ui.checkbox(&mut spec.table, tw(W::NewStationTable));
                        ui.end_row();
                    });
                ui.separator();
                let mut mount = self.work.new_tool.is_some();
                ui.checkbox(&mut mount, tw(W::NewStationTool));
                if mount && self.work.new_tool.is_none() {
                    self.work.new_tool = Some(super::programming::ToolFields::load(Some(
                        &crate::robot::ToolDef::default(),
                    )));
                } else if !mount {
                    self.work.new_tool = None;
                }
                if let Some(f) = self.work.new_tool.as_mut() {
                    super::programming::tool_editor(ui, f, "new_station");
                }
                spec.tool = self
                    .work
                    .new_tool
                    .as_ref()
                    .map(super::programming::ToolFields::tool);
                if let Some(e) = &self.work.new_station_error {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(tw(W::Create)).clicked() {
                        create = true;
                    }
                    if ui.button(tw(W::Cancel)).clicked() {
                        cancel = true;
                    }
                });
            });
        if create {
            let spec = spec.clone();
            match AppState::new_station(&spec) {
                Ok(mut state) => {
                    state.station.global_mode = self.automation.state.station.global_mode;
                    self.automation.state = state;
                    self.reset_after_load();
                    self.set_focus(Focus::None);
                    self.work.selected_path = 0;
                    self.work.edges.clear();
                    // Next: make or import the parts.
                    self.station_tab = StationTab::Geometry;
                    self.program_tab = ProgramTab::Rows;
                    self.browser_tab = BrowserTab::Station;
                    self.status = fill(
                        tw(W::StatusNewStation),
                        &[&spec.name.trim(), &robot_name(spec.robot)],
                    );
                    self.work.new_station = None;
                    // The user's hooks (M8-5b2): a new station is open.
                    self.after_station_replaced(None);
                }
                Err(e) => self.work.new_station_error = Some(e),
            }
        } else if cancel || !open {
            self.work.new_station = None;
        }
    }

    /// The Paths & Targets tree (left panel, without a backup). Paths
    /// list their moves and calls in the order they run. Drag a path onto
    /// another path (or onto one of its steps) to call it there; drag
    /// moves or calls to move them (hold Ctrl to copy); drag a target onto
    /// a path to add a move to it. Ctrl+click and Shift+click pick several
    /// steps.
    #[allow(clippy::too_many_lines)]
    pub(super) fn paths_browser(&mut self, ui: &mut egui::Ui) {
        enum Act {
            Select(usize),
            /// Every move of a section (between I/O, waits and calls) to
            /// one speed.
            SectionSpeed(usize, std::ops::Range<usize>, String),
            FocusTarget(usize, TargetId),
            /// A Ctrl or Shift click on a row (see `treesel`).
            Sel(SelKey, egui::Modifiers),
            /// A plain click on a move: (path, step position, row, target).
            FocusStep(usize, usize, usize, TargetId),
            TargetClip(TargetId, super::shell::Command),
            PickStep(usize, usize, egui::Modifiers),
            RemoveStep(usize, usize),
            RowUp(usize, usize),
            RowDown(usize, usize),
            GoToPath(String),
            Drop(TreeDrag, usize, Option<usize>, bool),
            /// From a right-click menu (`objmenu`).
            Menu(super::objmenu::MenuAct),
        }
        let mut act: Option<Act> = None;
        let mut new_path = false;
        let mut edges = false;
        let mut create_target = false;
        let mut repeat = false;
        ui.horizontal(|ui| {
            ui.menu_button(tw(W::AddMenu), |ui| {
                let ctx = ui.ctx().clone();
                let key = |c: super::shell::Command| {
                    super::shell::shortcut_text(&ctx, c).unwrap_or_default()
                };
                use super::shell::Command as K;
                if ui
                    .add(egui::Button::new(tw(W::NewPathMenu)).shortcut_text(key(K::NewPath)))
                    .clicked()
                {
                    new_path = true;
                }
                if ui
                    .add(
                        egui::Button::new(tw(W::CreateTargetMenu))
                            .shortcut_text(key(K::CreateTarget)),
                    )
                    .clicked()
                {
                    create_target = true;
                }
                if ui
                    .add(
                        egui::Button::new(tw(W::PathFromEdgesMenu))
                            .shortcut_text(key(K::Tool(Tool::Edges))),
                    )
                    .clicked()
                {
                    edges = true;
                }
                if ui
                    .add(egui::Button::new(tw(W::PatternMenu)).shortcut_text(key(K::RepeatPath)))
                    .clicked()
                {
                    repeat = true;
                }
            });
        });
        let expand_cmd = super::tree::tree_toolbar_with_help(
            ui,
            &mut self.work.tree_filter,
            tw(W::TreeSearchHint),
            tw(W::TreeExpandAll),
            tw(W::TreeCollapseAll),
            Some(tw(W::TreeDragHelpTip)),
        );
        let needle = self.work.tree_filter.trim().to_ascii_lowercase();
        let ctrl = ui.input(|i| i.modifiers.command);
        let dragging = egui::DragAndDrop::payload::<TreeDrag>(ui.ctx());
        let state = &self.automation.state;
        let sel = self.work.selected_path;
        let picked = self.work.tree_pick.clone();
        let name_of = |id: TargetId| {
            state
                .station
                .targets()
                .iter()
                .find(|t| t.id == id)
                .map_or_else(|| "?".to_owned(), |t| t.name.clone())
        };
        let accent = ui.visuals().hyperlink_color;
        let mut drop_hint: Option<String> = None;
        let (mut mark0, mut mark1) = (None, None);
        let mut set_tree_pick: Option<TreePick> = None;
        let mut focus_frame: Option<(ObjectId, egui::Modifiers)> = None;
        let mut rows: Vec<SelKey> = Vec::new();

        // Helper context passed to recursive station path node renderer.
        struct PathRenderCtx<'a> {
            state: &'a AppState,
            sel: usize,
            picked: &'a Option<TreePick>,
            needle: &'a str,
            ctrl: bool,
            accent: egui::Color32,
            expand_cmd: super::tree::ExpandCmd,
            drop_hint: &'a mut Option<String>,
            mark0: &'a mut Option<egui::Rect>,
            mark1: &'a mut Option<egui::Rect>,
            set_tree_pick: &'a mut Option<TreePick>,
            act: &'a mut Option<Act>,
            /// The selectable rows, in the order drawn.
            rows: &'a mut Vec<SelKey>,
        }

        fn path_matches(state: &AppState, i: usize, needle: &str, depth: usize) -> bool {
            if needle.is_empty() || depth > 8 {
                return true;
            }
            let Some(p) = state.program.paths.get(i) else {
                return false;
            };
            if p.name.to_ascii_lowercase().contains(needle) {
                return true;
            }
            for row in &p.rows {
                let tn = state
                    .station
                    .targets()
                    .iter()
                    .find(|t| t.id == row.target)
                    .map_or("", |t| t.name.as_str());
                if tn.to_ascii_lowercase().contains(needle) {
                    return true;
                }
            }
            for c in &p.calls {
                if c.path.to_ascii_lowercase().contains(needle) {
                    return true;
                }
                if let Some(ci) = state.program.path_index(&c.path)
                    && path_matches(state, ci, needle, depth + 1)
                {
                    return true;
                }
            }
            false
        }

        #[allow(clippy::too_many_lines)]
        fn render_station_path(
            ui: &mut egui::Ui,
            ctx: &mut PathRenderCtx<'_>,
            i: usize,
            call_site: Option<(usize, usize)>,
            visited: &mut Vec<usize>,
        ) {
            let Some(path) = ctx.state.program.paths.get(i) else {
                return;
            };
            let id_salt = ("st_path", call_site, i, visited.len());
            if visited.contains(&i) {
                ui.horizontal(|ui| {
                    ui.add_space(17.0);
                    ui.label(
                        egui::RichText::new(fill(tw(W::TreeCycleNote), &[&path.name]))
                            .small()
                            .color(ctx.accent),
                    );
                });
                return;
            }
            let order = path.order();
            let has_children = !order.is_empty();
            let len_str = crate::program_ops::format_length(
                crate::program_ops::station_path_length_mm(ctx.state, i),
            );
            let mut badge = format!("{}", path.rows.len());
            if !len_str.is_empty() {
                badge.push_str(" · ");
                badge.push_str(&len_str);
            }
            if !path.calls.is_empty() {
                badge.push_str(&format!(" · +{}", path.calls.len()));
            }
            let whole = ctx.picked.as_ref() == Some(&TreePick::Path(i));
            let label = if call_site.is_some() {
                egui::RichText::new(&path.name).color(ctx.accent)
            } else if i == ctx.sel || whole {
                egui::RichText::new(&path.name).strong()
            } else {
                egui::RichText::new(&path.name)
            };
            let default_open = (i == ctx.sel && call_site.is_none()) || !ctx.needle.is_empty();
            let icon = if call_site.is_some() {
                super::tree::NodeIcon::Call
            } else {
                super::tree::NodeIcon::Path
            };
            let multi = call_site.is_none() && ctx.state.selection.paths.contains(&i);
            let node = super::tree::tree_node_icon(
                ui,
                id_salt,
                icon,
                label,
                Some(&badge),
                has_children,
                default_open,
                whole || multi || (i == ctx.sel && call_site.is_none()),
                ctx.expand_cmd,
            );
            let head = &node.response;
            if !ctx.rows.contains(&SelKey::Path(i)) {
                ctx.rows.push(SelKey::Path(i));
            }
            // A slow second click on its name (or F2) renames it in place
            // (a call row too: the path it calls).
            super::inline_rename::row(
                ui,
                head,
                super::inline_rename::RowKey::Sel(SelKey::Path(i)),
                super::inline_rename::NODE_TEXT_X,
            );
            let n = ctx.state.program.paths.len();
            if call_site.is_none() {
                if i + 2 == n {
                    *ctx.mark0 = Some(head.rect);
                } else if i + 1 == n {
                    *ctx.mark1 = Some(head.rect);
                }
            }
            // The row itself drags (a drag-only widget on top would take
            // every click: no expanding, selecting or menus).
            let grab = head.interact(egui::Sense::click_and_drag());
            grab.dnd_set_drag_payload(TreeDrag::Paths(drag_paths(ctx.state, i)));
            if let Some(d) = grab.dnd_hover_payload::<TreeDrag>() {
                drop_marker(ui, head.rect, ctx.accent, true);
                *ctx.drop_hint = Some(drop_text(&d, &path.name, ctx.ctrl, ctx.state));
            }
            if let Some(d) = grab.dnd_release_payload::<TreeDrag>() {
                *ctx.act = Some(Act::Drop((*d).clone(), i, None, ctx.ctrl));
            }
            if head.clicked() {
                let m = ui.input(|inp| inp.modifiers);
                *ctx.act = Some(if super::treesel::extends(m) {
                    Act::Sel(SelKey::Path(i), m)
                } else {
                    Act::Select(i)
                });
            }
            head.context_menu(|ui| {
                if let Some((parent_path, pos)) = call_site {
                    if ui.button(tw(W::GoToPath)).clicked() {
                        *ctx.act = Some(Act::GoToPath(path.name.clone()));
                    }
                    if ui.button(tw(W::RemoveCall)).clicked() {
                        *ctx.act = Some(Act::RemoveStep(parent_path, pos));
                    }
                    ui.separator();
                }
                // Everything a path can do, on the selected paths when this
                // one is one of them (`objmenu`).
                let sel_paths = &ctx.state.selection.paths;
                let scope: Vec<usize> =
                    if call_site.is_none() && sel_paths.len() > 1 && sel_paths.contains(&i) {
                        sel_paths.clone()
                    } else {
                        vec![i]
                    };
                let names: Vec<String> = scope
                    .iter()
                    .filter_map(|&k| ctx.state.program.paths.get(k).map(|p| p.name.clone()))
                    .collect();
                let speeds: Vec<String> = ctx
                    .state
                    .program
                    .speeds
                    .keys()
                    .cloned()
                    .chain(program::SPEEDS.iter().map(|s| (*s).to_owned()))
                    .collect();
                let zones: Vec<String> = program::ZONES.iter().map(|z| (*z).to_owned()).collect();
                let spec = super::objmenu::PathMenu {
                    index: i,
                    names,
                    keys: scope.iter().map(|&k| SelKey::Path(k)).collect(),
                    moves: path.rows.len(),
                    backup: false,
                    runnable: true,
                    in_main: Some(ctx.state.program.in_main(i)),
                    speeds: &speeds,
                    zones: &zones,
                };
                if let Some(m) = super::objmenu::path_menu(ui, &spec) {
                    if matches!(m, super::objmenu::MenuAct::Window(_)) {
                        *ctx.set_tree_pick = Some(TreePick::Path(i));
                    }
                    *ctx.act = Some(Act::Menu(m));
                }
            });

            if node.is_open {
                visited.push(i);
                super::tree::tree_children(ui, id_salt, |ui| {
                    for (pos, step) in order.iter().enumerate() {
                        match *step {
                            StepRef::Call(c) => {
                                let callee_name = &path.calls[c].path;
                                if let Some(ci) = ctx.state.program.path_index(callee_name) {
                                    if path_matches(ctx.state, ci, ctx.needle, 0) {
                                        ui.push_id(("st_call", pos), |ui| {
                                            render_station_path(
                                                ui,
                                                ctx,
                                                ci,
                                                Some((i, pos)),
                                                visited,
                                            );
                                        });
                                    }
                                    continue;
                                }
                                let on = matches!(
                                    ctx.picked,
                                    Some(TreePick::Steps { path: p, positions })
                                        if *p == i && positions.contains(&pos)
                                );
                                let r = super::tree::tree_leaf(
                                    ui,
                                    super::tree::NodeIcon::Call,
                                    egui::RichText::new(callee_name).color(ctx.accent),
                                    None,
                                    on,
                                )
                                .on_hover_text(tw(W::CallRowHint));
                                if r.clicked() {
                                    let m = ui.input(|inp| inp.modifiers);
                                    *ctx.act = Some(Act::PickStep(i, pos, m));
                                }
                                r.context_menu(|ui| {
                                    if ui.button(tw(W::RemoveCall)).clicked() {
                                        *ctx.act = Some(Act::RemoveStep(i, pos));
                                    }
                                });
                            }
                            StepRef::Instr(k) => {
                                let stmt = path
                                    .instructions
                                    .get(k)
                                    .map_or("?", |ins| ins.text.as_str());
                                if !ctx.needle.is_empty()
                                    && !stmt.to_ascii_lowercase().contains(ctx.needle)
                                    && !path.name.to_ascii_lowercase().contains(ctx.needle)
                                {
                                    continue;
                                }
                                let on = matches!(
                                    ctx.picked,
                                    Some(TreePick::Steps { path: p, positions })
                                        if *p == i && positions.contains(&pos)
                                );
                                let r = super::tree::tree_leaf(
                                    ui,
                                    super::tree::NodeIcon::Instr,
                                    egui::RichText::new(stmt)
                                        .monospace()
                                        .small()
                                        .color(egui::Color32::from_rgb(245, 195, 95)),
                                    None,
                                    on,
                                );
                                if r.clicked() {
                                    let m = ui.input(|inp| inp.modifiers);
                                    *ctx.act = Some(Act::PickStep(i, pos, m));
                                }
                                r.context_menu(|ui| {
                                    if ui.button(tw(W::RemoveMove)).clicked() {
                                        *ctx.act = Some(Act::RemoveStep(i, pos));
                                    }
                                });
                            }
                            StepRef::Move(k) => {
                                let row = &path.rows[k];
                                let tname = ctx
                                    .state
                                    .station
                                    .targets()
                                    .iter()
                                    .find(|t| t.id == row.target)
                                    .map_or("?", |t| t.name.as_str());
                                if !ctx.needle.is_empty()
                                    && !tname.to_ascii_lowercase().contains(ctx.needle)
                                    && !path.name.to_ascii_lowercase().contains(ctx.needle)
                                {
                                    continue;
                                }
                                let on = matches!(
                                    ctx.picked,
                                    Some(TreePick::Steps { path: p, positions })
                                        if *p == i && positions.contains(&pos)
                                ) || ctx.state.selection.path_moves.contains(&(i, k));
                                let micon = match row.kind {
                                    MoveKind::Joint => super::tree::NodeIcon::MoveJ,
                                    MoveKind::Linear => super::tree::NodeIcon::MoveL,
                                    MoveKind::Circular { .. } => super::tree::NodeIcon::MoveC,
                                };
                                let m_badge = format!("{} {}", row.speed, row.zone);
                                let r = super::tree::tree_leaf(
                                    ui,
                                    micon,
                                    egui::RichText::new(tname).small(),
                                    Some(&m_badge),
                                    on,
                                )
                                .on_hover_text(format!(
                                    "{} {}  {} {}",
                                    kind_word(row.kind),
                                    tname,
                                    row.speed,
                                    row.zone
                                ));
                                let grab = r.interact(egui::Sense::click_and_drag());
                                if grab.drag_started() {
                                    let positions = match ctx.picked {
                                        Some(TreePick::Steps { path: p, positions })
                                            if *p == i && positions.contains(&pos) =>
                                        {
                                            positions.clone()
                                        }
                                        _ => vec![pos],
                                    };
                                    egui::DragAndDrop::set_payload(
                                        ui.ctx(),
                                        TreeDrag::Steps { path: i, positions },
                                    );
                                }
                                if let Some(d) = grab.dnd_hover_payload::<TreeDrag>() {
                                    drop_marker(ui, r.rect, ctx.accent, false);
                                    *ctx.drop_hint =
                                        Some(drop_text(&d, &path.name, ctx.ctrl, ctx.state));
                                }
                                if let Some(d) = grab.dnd_release_payload::<TreeDrag>() {
                                    *ctx.act =
                                        Some(Act::Drop((*d).clone(), i, Some(pos + 1), ctx.ctrl));
                                }
                                if !ctx.rows.contains(&SelKey::Move(i, k)) {
                                    ctx.rows.push(SelKey::Move(i, k));
                                }
                                // Its target's name, in place.
                                super::inline_rename::row(
                                    ui,
                                    &r,
                                    super::inline_rename::RowKey::Sel(SelKey::Move(i, k)),
                                    super::inline_rename::LEAF_TEXT_X,
                                );
                                if r.clicked() {
                                    let m = ui.input(|inp| inp.modifiers);
                                    *ctx.act = Some(if super::treesel::extends(m) {
                                        Act::Sel(SelKey::Move(i, k), m)
                                    } else {
                                        Act::FocusStep(i, pos, k, row.target)
                                    });
                                }
                                r.context_menu(|ui| {
                                    // Speed, zone and type of this move, or of every
                                    // selected move when it is one of them.
                                    let sel_moves = &ctx.state.selection.path_moves;
                                    let scope: Vec<(usize, usize)> =
                                        if sel_moves.len() > 1 && sel_moves.contains(&(i, k)) {
                                            sel_moves.clone()
                                        } else {
                                            vec![(i, k)]
                                        };
                                    let refs: Vec<String> = scope
                                        .iter()
                                        .filter_map(|&(p, r)| {
                                            ctx.state
                                                .program
                                                .paths
                                                .get(p)
                                                .map(|x| format!("{}:{}", x.name, r + 1))
                                        })
                                        .collect();
                                    let speeds: Vec<String> = ctx
                                        .state
                                        .program
                                        .speeds
                                        .keys()
                                        .cloned()
                                        .chain(program::SPEEDS.iter().map(|s| (*s).to_owned()))
                                        .collect();
                                    let zones: Vec<String> =
                                        program::ZONES.iter().map(|z| (*z).to_owned()).collect();
                                    let spec = super::objmenu::MoveMenu {
                                        refs,
                                        speed: &row.speed,
                                        zone: &row.zone,
                                        target: Some(SelKey::Target(row.target)),
                                        speeds: &speeds,
                                        zones: &zones,
                                    };
                                    if let Some(m) = super::objmenu::move_menu(ui, &spec) {
                                        if matches!(m, super::objmenu::MenuAct::Window(_)) && !on {
                                            *ctx.set_tree_pick = Some(TreePick::Steps {
                                                path: i,
                                                positions: vec![pos],
                                            });
                                        }
                                        *ctx.act = Some(Act::Menu(m));
                                    }
                                    let section = path.section_of(k);
                                    if section.len() > 1 {
                                        let own: Vec<String> =
                                            ctx.state.program.speeds.keys().cloned().collect();
                                        ui.menu_button(
                                            fill(tw(W::TreeSectionSpeed), &[&section.len()]),
                                            |ui| {
                                                ui.label(
                                                    egui::RichText::new(tw(W::TreeSectionSpeedTip))
                                                        .small()
                                                        .weak(),
                                                );
                                                egui::ScrollArea::vertical()
                                                    .max_height(300.0)
                                                    .show(ui, |ui| {
                                                        for s in own
                                                            .iter()
                                                            .map(String::as_str)
                                                            .chain(program::SPEEDS)
                                                        {
                                                            if ui.radio(row.speed == s, s).clicked()
                                                            {
                                                                *ctx.act = Some(Act::SectionSpeed(
                                                                    i,
                                                                    section.clone(),
                                                                    s.to_owned(),
                                                                ));
                                                            }
                                                        }
                                                    });
                                            },
                                        );
                                    }
                                    ui.separator();
                                    if ui.button(tw(W::RowUp)).clicked() {
                                        *ctx.act = Some(Act::RowUp(i, k));
                                    }
                                    if ui.button(tw(W::RowDown)).clicked() {
                                        *ctx.act = Some(Act::RowDown(i, k));
                                    }
                                    if ui.button(tw(W::RemoveMove)).clicked() {
                                        *ctx.act = Some(Act::RemoveStep(i, pos));
                                    }
                                });
                            }
                        }
                    }
                });
                visited.pop();
            }
        }

        let roots = crate::program_ops::station_call_roots(&state.program);
        let visible_main: Vec<usize> = roots
            .main_paths
            .iter()
            .copied()
            .filter(|&i| path_matches(state, i, &needle, 0))
            .collect();
        let visible_other: Vec<usize> = roots
            .other_paths
            .iter()
            .copied()
            .filter(|&i| path_matches(state, i, &needle, 0))
            .collect();
        let any_paths = !visible_main.is_empty() || !visible_other.is_empty();

        // Program hierarchy: `main (Program)` contains the paths called from
        // main (with nested sub-path calls inside their parents); standalone
        // paths follow under `Other paths`.
        let mut rctx = PathRenderCtx {
            state,
            sel,
            picked: &picked,
            needle: &needle,
            ctrl,
            accent,
            expand_cmd,
            drop_hint: &mut drop_hint,
            mark0: &mut mark0,
            mark1: &mut mark1,
            set_tree_pick: &mut set_tree_pick,
            act: &mut act,
            rows: &mut rows,
        };
        let main_open = super::tree::section_header(
            ui,
            "tree_program_main",
            tw(W::TreeProgramMain),
            !visible_main.is_empty(),
            true,
            expand_cmd,
        );
        if main_open {
            super::tree::tree_children(ui, "tree_program_main_body", |ui| {
                let mut visited = Vec::new();
                for i in visible_main {
                    render_station_path(ui, &mut rctx, i, None, &mut visited);
                }
            });
        }
        if !visible_other.is_empty() {
            let other_title = fill(tw(W::TreeOtherPaths), &[&visible_other.len()]);
            let other_open = super::tree::section_header(
                ui,
                "tree_other_paths",
                &other_title,
                true,
                true,
                expand_cmd,
            );
            if other_open {
                super::tree::tree_children(ui, "tree_other_paths_body", |ui| {
                    let mut visited = Vec::new();
                    for i in visible_other {
                        render_station_path(ui, &mut rctx, i, None, &mut visited);
                    }
                });
            }
        }
        if !any_paths {
            ui.indent("no_paths_note", |ui| {
                ui.weak(tw(W::NoPathsYet));
            });
        }

        // Suppress unused binding warning from earlier name_of helper.
        let _ = name_of;
        ui.add_space(4.0);

        // Targets, grouped under their work objects (empty work objects show
        // no disclosure triangle).
        let mut groups: Vec<(Option<ObjectId>, String)> =
            vec![(None, tw(W::WorldGroup).to_owned())];
        groups.extend(
            state
                .work_objects()
                .into_iter()
                .map(|(id, n)| (Some(id), n)),
        );
        let path_name = state.program.paths.get(sel).map(|p| p.name.clone());
        let total_targets = state.station.targets().len();
        let targets_title = fill(tw(W::GroupTargets), &[&total_targets]);
        let targets_open = super::tree::section_header(
            ui,
            "tree_targets",
            &targets_title,
            total_targets > 0 || groups.len() > 1,
            true,
            expand_cmd,
        );
        if targets_open {
            super::tree::tree_children(ui, "tree_targets_body", |ui| {
                for (frame, title) in groups {
                    let targets: Vec<(TargetId, String)> = state
                        .station
                        .targets()
                        .iter()
                        .filter(|t| {
                            t.frame == frame
                                && (needle.is_empty()
                                    || t.name.to_ascii_lowercase().contains(&needle)
                                    || title.to_ascii_lowercase().contains(&needle))
                        })
                        .map(|t| (t.id, t.name.clone()))
                        .collect();
                    if targets.is_empty() && (frame.is_none() || !needle.is_empty()) {
                        continue;
                    }
                    let count_badge = format!("{}", targets.len());
                    let frame_node = super::tree::tree_node_icon(
                        ui,
                        ("tree_frame", frame.map_or(0, |f| f.0 + 1)),
                        super::tree::NodeIcon::WorkObject,
                        egui::RichText::new(&title).strong(),
                        Some(&count_badge),
                        !targets.is_empty(),
                        true,
                        frame.is_some_and(|f| {
                            self.focus == Focus::Object(f) || state.selection.objects.contains(&f)
                        }),
                        expand_cmd,
                    );
                    if let Some(fid) = frame {
                        rows.push(SelKey::Object(fid));
                        super::inline_rename::row(
                            ui,
                            &frame_node.response,
                            super::inline_rename::RowKey::Sel(SelKey::Object(fid)),
                            super::inline_rename::NODE_TEXT_X,
                        );
                        if frame_node.response.clicked() {
                            focus_frame = Some((fid, ui.input(|i| i.modifiers)));
                        }
                        frame_node.response.context_menu(|ui| {
                            if let Some(m) = super::objmenu::wobj_menu(
                                ui,
                                Some(SelKey::Object(fid)),
                                Some(fid),
                                &title,
                            ) {
                                act = Some(Act::Menu(m));
                            }
                        });
                    }
                    if frame_node.is_open {
                        super::tree::tree_children(
                            ui,
                            ("tree_frame_body", frame.map_or(0, |f| f.0 + 1)),
                            |ui| {
                                for (id, name) in targets {
                                    let used = state.rows_using(id).unwrap_or(0);
                                    let on = self.focus == Focus::Target(id)
                                        || state.selection.targets.contains(&id);
                                    let tcol = if used > 0 {
                                        egui::Color32::from_rgb(90, 200, 145)
                                    } else {
                                        ui.visuals().weak_text_color()
                                    };
                                    let label = if used == 0 {
                                        egui::RichText::new(&name).italics()
                                    } else {
                                        egui::RichText::new(&name)
                                    };
                                    let use_badge = if used > 0 {
                                        format!("×{used}")
                                    } else {
                                        String::new()
                                    };
                                    let r = super::tree::tree_leaf(
                                        ui,
                                        super::tree::NodeIcon::Target(tcol),
                                        label,
                                        (!use_badge.is_empty()).then_some(use_badge.as_str()),
                                        on,
                                    )
                                    .on_hover_text(fill(tw(W::TargetUses), &[&used]));
                                    let grab = r.interact(egui::Sense::click_and_drag());
                                    grab.dnd_set_drag_payload(TreeDrag::Targets(drag_targets(
                                        state, id,
                                    )));
                                    rows.push(SelKey::Target(id));
                                    super::inline_rename::row(
                                        ui,
                                        &r,
                                        super::inline_rename::RowKey::Sel(SelKey::Target(id)),
                                        super::inline_rename::LEAF_TEXT_X,
                                    );
                                    if r.clicked() {
                                        let m = ui.input(|i| i.modifiers);
                                        act = Some(if super::treesel::extends(m) {
                                            Act::Sel(SelKey::Target(id), m)
                                        } else {
                                            Act::FocusTarget(sel, id)
                                        });
                                    }
                                    r.context_menu(|ui| {
                                        // Everything a target can do, on the
                                        // selected targets when it is one of them.
                                        let sel_t = &state.selection.targets;
                                        let scope: Vec<TargetId> =
                                            if sel_t.len() > 1 && sel_t.contains(&id) {
                                                sel_t.clone()
                                            } else {
                                                vec![id]
                                            };
                                        let names: Vec<String> = scope
                                            .iter()
                                            .filter_map(|t| {
                                                state
                                                    .station
                                                    .targets()
                                                    .iter()
                                                    .find(|x| x.id == *t)
                                                    .map(|x| x.name.clone())
                                            })
                                            .collect();
                                        let spec = super::objmenu::TargetMenu {
                                            names,
                                            keys: scope
                                                .iter()
                                                .map(|&t| SelKey::Target(t))
                                                .collect(),
                                            key: SelKey::Target(id),
                                            add_to: path_name.clone(),
                                            used,
                                            backup: false,
                                        };
                                        if let Some(m) = super::objmenu::target_menu(ui, &spec) {
                                            act = Some(match m {
                                                super::objmenu::MenuAct::Window(cmd) => {
                                                    Act::TargetClip(id, cmd)
                                                }
                                                other => Act::Menu(other),
                                            });
                                        }
                                    });
                                }
                            },
                        );
                    }
                }
            });
        }
        if let Some(tp) = set_tree_pick {
            self.work.tree_pick = Some(tp);
        }
        if let Some(r) = mark0 {
            self.marks.insert(super::context::MARK_TREE_PATH0, r);
        }
        if let Some(r) = mark1 {
            self.marks.insert(super::context::MARK_TREE_PATH1, r);
        }
        // While dragging: what letting go here would do, at the pointer.
        if let (Some(d), Some(pos)) = (&dragging, ui.ctx().pointer_latest_pos()) {
            let text = drop_hint.unwrap_or_else(|| drag_text(d, state));
            let painter = ui.ctx().layer_painter(egui::LayerId::new(
                egui::Order::Tooltip,
                egui::Id::unique("tree_drag_label"),
            ));
            let galley = painter.layout_no_wrap(
                text,
                egui::FontId::proportional(13.0),
                egui::Color32::WHITE,
            );
            let at = pos + egui::vec2(16.0, 10.0);
            let bg = egui::Rect::from_min_size(at, galley.size() + egui::vec2(12.0, 6.0));
            painter.rect_filled(bg, 5.0, accent.gamma_multiply(0.92));
            painter.galley(at + egui::vec2(6.0, 3.0), galley, egui::Color32::WHITE);
        }

        self.tree_rows_drawn(rows);
        if let Some((fid, m)) = focus_frame {
            if super::treesel::extends(m) {
                self.tree_select(SelKey::Object(fid), m);
            } else {
                self.set_focus(Focus::Object(fid));
                self.tree_plain(SelKey::Object(fid));
            }
        }
        if new_path {
            let i = self.automation.state.add_path();
            self.work.selected_path = i;
            let name = self.automation.state.program.paths[i].name.clone();
            self.status = fill(tw(W::StatusPathAdded), &[&name]);
        }
        if edges {
            self.set_tool(Tool::Edges);
        }
        if create_target {
            self.open_create_target();
        }
        if repeat {
            self.open_pattern();
        }
        let Some(act) = act else {
            return;
        };
        let state = &mut self.automation.state;
        match act {
            Act::Select(i) => {
                self.work.selected_path = i;
                self.station_tab = StationTab::Program;
                self.program_tab = ProgramTab::Rows;
                self.tree_plain(SelKey::Path(i));
                self.apply_selection_sync();
            }
            Act::Sel(key, m) => self.tree_select(key, m),
            Act::SectionSpeed(i, section, speed) => {
                let moves: Vec<(usize, usize)> = section.map(|k| (i, k)).collect();
                let n = state.set_station_moves_props(&moves, Some(&speed), None, None);
                self.status = fill(tw(W::StatusSectionSpeed), &[&n, &speed]);
                self.after_change();
            }
            Act::FocusTarget(i, id) => {
                self.work.selected_path = i;
                self.set_focus(Focus::Target(id));
                self.tree_plain(SelKey::Target(id));
                self.work.add_target = Some(id);
                if self.follow_robot {
                    let name = self
                        .automation
                        .state
                        .subject_name(crate::transform::Subject::Target(id));
                    self.move_robot_to(id, &name);
                }
            }
            Act::FocusStep(i, pos, k, id) => {
                // The move's target gets the focus (gizmo, Properties); the
                // step is what copy takes, the move what is selected.
                self.work.selected_path = i;
                self.set_focus(Focus::Target(id));
                self.tree_plain(SelKey::Move(i, k));
                self.work.add_target = Some(id);
                self.work.tree_pick = Some(TreePick::Steps {
                    path: i,
                    positions: vec![pos],
                });
                if self.follow_robot {
                    let name = self
                        .automation
                        .state
                        .subject_name(crate::transform::Subject::Target(id));
                    self.move_robot_to(id, &name);
                }
            }
            Act::TargetClip(id, cmd) => {
                self.set_focus(Focus::Target(id));
                self.run_command(ui.ctx(), cmd);
            }
            Act::PickStep(i, pos, m) => {
                self.work.selected_path = i;
                let mut positions = match &self.work.tree_pick {
                    Some(TreePick::Steps { path, positions }) if *path == i => positions.clone(),
                    _ => Vec::new(),
                };
                if m.shift {
                    let from = positions.last().copied().unwrap_or(pos);
                    let (a, b) = (from.min(pos), from.max(pos));
                    for p in a..=b {
                        if !positions.contains(&p) {
                            positions.push(p);
                        }
                    }
                } else if m.command {
                    if let Some(k) = positions.iter().position(|p| *p == pos) {
                        positions.remove(k);
                    } else {
                        positions.push(pos);
                    }
                } else {
                    positions = vec![pos];
                }
                positions.sort_unstable();
                self.work.tree_pick = Some(TreePick::Steps { path: i, positions });
            }
            Act::RemoveStep(i, pos) => {
                state.remove_steps(i, &[pos]);
                self.work.tree_pick = None;
                self.after_change();
            }
            Act::RowUp(i, k) => edit_rows(state, i, |p| {
                if k > 0 && k < p.rows.len() {
                    p.rows.swap(k, k - 1);
                }
            }),
            Act::RowDown(i, k) => edit_rows(state, i, |p| {
                if k + 1 < p.rows.len() {
                    p.rows.swap(k, k + 1);
                }
            }),
            Act::GoToPath(name) => {
                if let Some(i) = state.program.path_index(&name) {
                    self.work.selected_path = i;
                    self.work.tree_pick = Some(TreePick::Path(i));
                    self.station_tab = StationTab::Program;
                    self.program_tab = ProgramTab::Rows;
                }
            }
            Act::Drop(drag, path, pos, copy) => self.apply_tree_drop(drag, path, pos, copy),
            Act::Menu(m) => self.run_menu(m),
        }
    }

    /// Something dropped on a path (at a step position, or its end): as
    /// commands of the engine, every dragged thing in one edit.
    pub(super) fn apply_tree_drop(
        &mut self,
        drag: TreeDrag,
        to: usize,
        pos: Option<usize>,
        copy: bool,
    ) {
        let state = &self.automation.state;
        let Some(to_name) = state.program.paths.get(to).map(|p| p.name.clone()) else {
            return;
        };
        let with_step = |call: crate::api::Call| match pos {
            Some(p) => call.with("step", p + 1),
            None => call,
        };
        let call = match &drag {
            TreeDrag::Paths(v) => {
                let names: Vec<String> = v
                    .iter()
                    .filter_map(|p| state.program.paths.get(*p).map(|x| x.name.clone()))
                    .collect();
                with_step(
                    crate::api::Call::new("path.call")
                        .with("from", &to_name)
                        .with("to", names.join(",")),
                )
            }
            TreeDrag::Targets(v) => {
                let names: Vec<String> = state
                    .station
                    .targets()
                    .iter()
                    .filter(|t| v.contains(&t.id))
                    .map(|t| t.name.clone())
                    .collect();
                // A path's first move is a MoveJ (it comes from anywhere).
                let first = state.program.paths[to].rows.is_empty();
                with_step(
                    crate::api::Call::new("path.add")
                        .with("path", &to_name)
                        .with("target", names.join(","))
                        .with("kind", if first { "j" } else { "l" }),
                )
            }
            TreeDrag::Steps { path, positions } => {
                let from = state
                    .program
                    .paths
                    .get(*path)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                let list: Vec<String> = positions.iter().map(|p| (p + 1).to_string()).collect();
                with_step(
                    crate::api::Call::new("steps.move")
                        .with("path", &from)
                        .with("steps", list.join(","))
                        .with("to", &to_name)
                        .with("copy", copy),
                )
            }
        };
        self.run_calls(vec![call]);
        self.work.selected_path = to;
        self.work.tree_pick = Some(TreePick::Path(to));
        self.after_change();
    }
    /// The Program tab's Paths view: the selected path's moves as a table,
    /// the selected move's settings, adding and teaching moves, simulating.
    #[allow(clippy::too_many_lines)]
    pub(super) fn path_editor(&mut self, ui: &mut egui::Ui) {
        let n = self.automation.state.program.paths.len();
        if n == 0 {
            ui.label(egui::RichText::new(tw(W::NoPathsYet)).weak());
            if ui.button(tw(W::NewPath)).clicked() {
                self.work.selected_path = self.automation.state.add_path();
            }
            return;
        }
        let sel = self.work.selected_path.min(n - 1);
        self.work.selected_path = sel;
        let targets: Vec<(TargetId, String)> = self
            .automation
            .state
            .station
            .targets()
            .iter()
            .map(|t| (t.id, t.name.clone()))
            .collect();
        let frames = self.automation.state.work_objects();
        let name_of = |id: TargetId| {
            targets
                .iter()
                .find(|(t, _)| *t == id)
                .map_or_else(|| "?".to_owned(), |(_, n)| n.clone())
        };

        // Which path, and what to do with it.
        let mut pick: Option<usize> = None;
        let mut add_path = false;
        let mut sim_path = false;
        let mut sim_all = false;
        let mut repeat = false;
        ui.horizontal(|ui| {
            ui.label(tw(W::PathLabel));
            let names: Vec<String> = self
                .automation
                .state
                .program
                .paths
                .iter()
                .map(|p| p.name.clone())
                .collect();
            egui::ComboBox::from_id_salt("path_pick")
                .selected_text(names.get(sel).cloned().unwrap_or_default())
                .width(150.0)
                .show_ui(ui, |ui| {
                    for (i, name) in names.iter().enumerate() {
                        if ui.selectable_label(i == sel, name).clicked() {
                            pick = Some(i);
                        }
                    }
                });
            if ui
                .button(tw(W::NewPath))
                .on_hover_text(tw(W::NewPathHint))
                .clicked()
            {
                add_path = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(tw(W::SimulatePath))
                .on_hover_text(tw(W::SimulatePathHint))
                .clicked()
            {
                sim_path = true;
            }
            if ui
                .button(tw(W::SimulateMain))
                .on_hover_text(tw(W::SimulateMainHint))
                .clicked()
            {
                sim_all = true;
            }
            if ui.button(tw(W::PatternMenu)).clicked() {
                repeat = true;
            }
        });
        if let Some(i) = pick {
            self.work.selected_path = i;
            self.work.selected_row = None;
            return;
        }
        if add_path {
            self.work.selected_path = self.automation.state.add_path();
            self.work.selected_row = None;
            return;
        }
        if sim_path {
            self.run_path_simulation(sel);
        }
        if sim_all {
            self.run_simulation();
        }
        if repeat {
            self.work.pattern = Some((sel, crate::workflow::Pattern::default(), None));
        }

        // The moves, one aligned line each.
        ui.add_space(4.0);
        let rows: Vec<ProgramRow> = self.automation.state.program.paths[sel].rows.clone();
        ui.strong(fill(tw(W::MovesTitle), &[&rows.len()]));
        if rows.is_empty() {
            ui.label(egui::RichText::new(tw(W::PathEmptyHint)).weak());
        }
        let chosen = self.work.selected_row.filter(|k| *k < rows.len());
        let mut click: Option<usize> = None;
        let mut remove_call: Option<usize> = None;
        let mut dropped: Option<(TreeDrag, usize, bool)> = None;
        let order = self.automation.state.program.paths[sel].order();
        let calls = self.automation.state.program.paths[sel].calls.clone();
        let instrs = self.automation.state.program.paths[sel]
            .instructions
            .clone();
        let accent = ui.visuals().hyperlink_color;
        let ctrl = ui.input(|i| i.modifiers.command);
        egui::ScrollArea::vertical()
            .id_salt("path_rows")
            .max_height(260.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (pos, step) in order.iter().enumerate() {
                    let r = match *step {
                        StepRef::Move(k) => {
                            let row = &rows[k];
                            let to = match row.kind {
                                MoveKind::Circular { via } => {
                                    format!("{} – {}", name_of(via), name_of(row.target))
                                }
                                _ => name_of(row.target),
                            };
                            let text = format!(
                                "{:>3}  {} {to}  {} {}",
                                k + 1,
                                kind_word(row.kind),
                                row.speed,
                                row.zone
                            );
                            let r = ui.add(
                                egui::Button::selectable(
                                    chosen == Some(k),
                                    egui::RichText::new(text).monospace(),
                                )
                                .truncate(),
                            );
                            if r.clicked() {
                                click = Some(k);
                            }
                            r
                        }
                        StepRef::Call(c) => {
                            let name = calls.get(c).map_or("?", |x| x.path.as_str());
                            ui.horizontal(|ui| {
                                let r = ui
                                    .label(
                                        egui::RichText::new(fill(tw(W::CallRow), &[&name]))
                                            .monospace()
                                            .color(accent),
                                    )
                                    .on_hover_text(tw(W::CallRowHint));
                                if ui
                                    .small_button(tw(W::RemoveCall))
                                    .on_hover_text(tw(W::RemoveCall))
                                    .clicked()
                                {
                                    remove_call = Some(pos);
                                }
                                r
                            })
                            .inner
                        }
                        StepRef::Instr(k) => {
                            let stmt = instrs.get(k).map_or("?", |x| x.text.as_str());
                            ui.horizontal(|ui| {
                                let r = ui.label(
                                    egui::RichText::new(format!("> {stmt}"))
                                        .monospace()
                                        .color(egui::Color32::from_rgb(245, 195, 95)),
                                );
                                if ui.small_button("×").clicked() {
                                    remove_call = Some(pos);
                                }
                                r
                            })
                            .inner
                        }
                    };
                    // Drag a step to reorder (or onto a path in the tree);
                    // drop after this one.
                    let grab = r.interact(egui::Sense::click_and_drag());
                    grab.dnd_set_drag_payload(TreeDrag::Steps {
                        path: sel,
                        positions: vec![pos],
                    });
                    if grab.dnd_hover_payload::<TreeDrag>().is_some() {
                        drop_marker(ui, r.rect, accent, false);
                    }
                    if let Some(d) = grab.dnd_release_payload::<TreeDrag>() {
                        dropped = Some(((*d).clone(), pos + 1, ctrl));
                    }
                }
            });
        if let Some(k) = click {
            self.work.selected_row = Some(k);
            if let Some(row) = rows.get(k) {
                self.set_focus(Focus::Target(row.target));
            }
            if let Some(pos) = self.automation.state.program.paths[sel].position_of_move(k) {
                self.work.tree_pick = Some(TreePick::Steps {
                    path: sel,
                    positions: vec![pos],
                });
            }
        }
        if let Some(pos) = remove_call {
            self.automation.state.remove_steps(sel, &[pos]);
            self.after_change();
            return;
        }
        if let Some((d, pos, copy)) = dropped {
            self.apply_tree_drop(d, sel, Some(pos), copy);
            self.work.selected_row = None;
            return;
        }
        let chosen = self.work.selected_row.filter(|k| *k < rows.len());
        let state = &mut self.automation.state;
        ui.horizontal(|ui| {
            let some = chosen.is_some();
            if ui
                .add_enabled(some && chosen != Some(0), egui::Button::new(tw(W::RowUp)))
                .clicked()
                && let Some(k) = chosen
            {
                edit_rows(state, sel, |p| p.rows.swap(k, k - 1));
                self.work.selected_row = Some(k - 1);
            }
            if ui
                .add_enabled(
                    chosen.is_some_and(|k| k + 1 < rows.len()),
                    egui::Button::new(tw(W::RowDown)),
                )
                .clicked()
                && let Some(k) = chosen
            {
                edit_rows(state, sel, |p| p.rows.swap(k, k + 1));
                self.work.selected_row = Some(k + 1);
            }
            if ui
                .add_enabled(some, egui::Button::new(tw(W::RemoveMove)))
                .clicked()
                && let Some(k) = chosen
            {
                edit_rows(state, sel, |p| {
                    p.remove_row(k);
                });
                self.work.selected_row = None;
            }
        });

        // The selected move's settings.
        if let Some(k) = self.work.selected_row.filter(|k| *k < rows.len()) {
            ui.separator();
            ui.strong(fill(
                tw(W::PathMoveTitle),
                &[&(k + 1), &kind_word(rows[k].kind)],
            ));
            let before = state.program.clone();
            if let Some(row) = state
                .program
                .paths
                .get_mut(sel)
                .and_then(|p| p.rows.get_mut(k))
            {
                row_editor(ui, row, &targets, k);
            }
            let label = fill(tw(W::JournalEditPath), &[&state.program.paths[sel].name]);
            state.record_program(before, label);
        }

        // Add a move to any target.
        ui.separator();
        egui::CollapsingHeader::new(tw(W::AddMovesTitle))
            .id_salt("station_add_moves")
            .default_open(true)
            .show(ui, |ui| {
                if targets.is_empty() {
                    ui.label(egui::RichText::new(tw(W::NoTargetsHint)).weak());
                } else {
                    if self
                        .work
                        .add_target
                        .is_none_or(|t| !targets.iter().any(|(id, _)| *id == t))
                    {
                        self.work.add_target = targets.last().map(|(id, _)| *id);
                    }
                    let mut add: Option<MoveKind> = None;
                    ui.horizontal_wrapped(|ui| {
                        let shown = self.work.add_target.map_or_else(String::new, name_of);
                        egui::ComboBox::from_id_salt("add_move_target")
                            .selected_text(shown)
                            .width(140.0)
                            .height(320.0)
                            .show_ui(ui, |ui| {
                                for (id, name) in &targets {
                                    ui.selectable_value(&mut self.work.add_target, Some(*id), name);
                                }
                            });
                        if ui.button(tr(Text::ProgramAddMoveJ)).clicked() {
                            add = Some(MoveKind::Joint);
                        }
                        if ui.button(tr(Text::ProgramAddMoveL)).clicked() {
                            add = Some(MoveKind::Linear);
                        }
                    });
                    if let (Some(kind), Some(t)) = (add, self.work.add_target) {
                        self.automation.state.add_move(sel, t, kind);
                    }
                }
                ui.add_space(4.0);
                let mut teach: Option<MoveKind> = None;
                ui.horizontal(|ui| {
                    ui.label(tw(W::InFrame));
                    let mut current = self.automation.state.work_object();
                    let shown = current
                        .and_then(|f| frames.iter().find(|(id, _)| *id == f))
                        .map_or_else(|| tw(W::WorldGroup).to_owned(), |(_, n)| n.clone());
                    let before = current;
                    egui::ComboBox::from_id_salt("teach_frame")
                        .selected_text(shown)
                        .width(110.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut current, None, tw(W::WorldGroup));
                            for (id, name) in &frames {
                                ui.selectable_value(&mut current, Some(*id), name);
                            }
                        })
                        .response
                        .on_hover_text(tw(W::WorkFrameTip));
                    if current != before {
                        self.set_work_frame(
                            current.map_or(FrameChoice::World, FrameChoice::Object),
                        );
                    }
                });
                ui.horizontal(|ui| {
                    if ui
                        .button(tw(W::TeachL))
                        .on_hover_text(tw(W::TeachHint))
                        .clicked()
                    {
                        teach = Some(MoveKind::Linear);
                    }
                    if ui
                        .button(tw(W::TeachJ))
                        .on_hover_text(tw(W::TeachHint))
                        .clicked()
                    {
                        teach = Some(MoveKind::Joint);
                    }
                });
                // Through the engine (`path.teach`), in the frame above.
                if let Some(call) =
                    teach.and_then(|k| station_teach_call(&self.automation.state, sel, k))
                {
                    self.run_menu(super::objmenu::MenuAct::Call(call));
                }
            });
    }
    /// Simulate one path on its own (Program tab, tree).
    pub(super) fn run_path_simulation(&mut self, index: usize) {
        self.build_failure = None;
        let name = self
            .automation
            .state
            .program
            .paths
            .get(index)
            .map(|p| p.name.clone())
            .unwrap_or_default();
        // The run's start, as every other window run logs it (its end is
        // logged where the run is kept).
        crate::diag::log_run_start(&name);
        // The one station run, from the path's routine (of the text the
        // station runs: its paths' or its code as written), at the Run
        // tab's speed override, as Simulate main runs.
        let result = program::run_station(
            &self.automation.state,
            &program::RunConfig::new(&name, self.work.run_speed.pct()),
            &program::RunControls::default(),
        );
        match result {
            Ok(sim) => self.accept_simulation(sim, super::fill_run_label(&name)),
            Err(e) => {
                self.status = tr(Text::StatusSimBuildFailed).replacen("{}", &e.to_string(), 1);
                if let program::SimError::Build(b) = e {
                    self.build_failure = Some(*b);
                }
            }
        }
        self.station_reach(Some(index));
    }
}

impl OpenStationApp {
    /// A path command from the keyboard or the Path menu, without a
    /// backup: on the selected path of the station program. `Err` says
    /// why nothing happened.
    pub(super) fn station_path_command(
        &mut self,
        cmd: super::shell::Command,
    ) -> Result<(), String> {
        use super::shell::Command as K;
        let sel = self.work.selected_path;
        let state = &mut self.automation.state;
        let focus_target = match self.focus {
            Focus::Target(t) => Some(t),
            _ => None,
        };
        let path_name = state.program.paths.get(sel).map(|p| p.name.clone());
        let need_path = || tw(W::NoSuchPath).to_owned();
        // The row of the selected path whose target has the focus.
        let row = state
            .program
            .paths
            .get(sel)
            .and_then(|p| focus_target.and_then(|t| p.rows.iter().position(|r| r.target == t)));
        match cmd {
            K::NewPath => {
                let i = state.add_path();
                self.work.selected_path = i;
                let name = state.program.paths[i].name.clone();
                self.station_tab = StationTab::Program;
                self.program_tab = ProgramTab::Rows;
                self.status = fill(tw(W::StatusPathAdded), &[&name]);
            }
            K::TeachL | K::TeachJ => {
                // The keys (ids path.teach_l / path.teach_j) build the
                // engine's `path.teach` for the selected path.
                let kind = if cmd == K::TeachJ {
                    MoveKind::Joint
                } else {
                    MoveKind::Linear
                };
                let call = station_teach_call(state, sel, kind).ok_or_else(need_path)?;
                self.run_menu(super::objmenu::MenuAct::Call(call));
            }
            K::NextMove | K::PrevMove => {
                let p = state.program.paths.get(sel).ok_or_else(need_path)?;
                if p.rows.is_empty() {
                    return Err(tw(W::PathEmpty).to_owned());
                }
                let last = p.rows.len() - 1;
                let k = match (row, cmd == K::NextMove) {
                    (None, true) => 0,
                    (None, false) => last,
                    (Some(k), true) => (k + 1).min(last),
                    (Some(k), false) => k.saturating_sub(1),
                };
                let t = p.rows[k].target;
                self.set_focus(Focus::Target(t));
            }
            K::MoveUp | K::MoveDown => {
                let k = row.ok_or_else(|| tw(W::NeedsMove).to_owned())?;
                let up = cmd == K::MoveUp;
                edit_rows(state, sel, |p| {
                    if up && k > 0 {
                        p.rows.swap(k, k - 1);
                    } else if !up && k + 1 < p.rows.len() {
                        p.rows.swap(k, k + 1);
                    }
                });
            }
            K::ReversePath => {
                let n = state.reverse_path(sel).ok_or_else(need_path)?;
                self.status = fill(tw(W::StatusReversed), &[&n]);
            }
            K::SimulatePath => {
                path_name.ok_or_else(need_path)?;
                self.run_path_simulation(sel);
            }
            K::RobotToTarget => {
                let t = focus_target.ok_or_else(|| tw(W::NeedsMove).to_owned())?;
                let name = state
                    .station
                    .targets()
                    .iter()
                    .find(|x| x.id == t)
                    .map(|x| x.name.clone())
                    .unwrap_or_default();
                self.move_robot_to(t, &name);
            }
            _ => {}
        }
        Ok(())
    }

    /// After `path.teach` ran (the Teach buttons and keys, a menu, the
    /// Command line), here or in the background: what it made is selected:
    /// the station's new target, or in a backup the move to it.
    pub(super) fn after_teach(&mut self, rows: &[String]) {
        let Some(name) = rows.first() else {
            return;
        };
        if let Some(cell) = self.automation.state.cell.as_ref() {
            if let Some(mv) = cell
                .build
                .moves
                .iter()
                .rposition(|m| m.target_label.eq_ignore_ascii_case(name))
            {
                self.cell_ui.after_edit(&cell.build);
                self.cell_ui.select_move(&cell.build, mv);
                self.cell_ui.tab = super::cell::CellTab::Path;
            }
            self.focus = Focus::Cell;
        } else if let Some(t) = self.automation.state.target_by_name(name) {
            self.set_focus(Focus::Target(t));
        }
        self.after_change();
    }
}

/// The engine's `path.teach` for station path `path`: a new target where
/// the robot's TCP is, in the work frame chosen (the Teach card's frame;
/// the world when it is not a part or work object). No `wobj=`: without it
/// the engine teaches in the work frame itself, so a work object named like
/// a frame word (`World`, `wobj`) or sharing its name with another object
/// is still the one taught in.
fn station_teach_call(state: &AppState, path: usize, kind: MoveKind) -> Option<crate::api::Call> {
    let name = &state.program.paths.get(path)?.name;
    let kind = if matches!(kind, MoveKind::Joint) {
        "j"
    } else {
        "l"
    };
    Some(
        crate::api::Call::new("path.teach")
            .with("path", name)
            .with("kind", kind),
    )
}

/// Change a path's moves as one undo step (a move removed through
/// [`program::ProgramPath::remove_row`] keeps the calls in their places).
fn edit_rows(state: &mut AppState, path: usize, f: impl FnOnce(&mut program::ProgramPath)) {
    let before = state.program.clone();
    let Some(p) = state.program.paths.get_mut(path) else {
        return;
    };
    f(p);
    let label = fill(tw(W::JournalEditPath), &[&p.name]);
    state.record_program(before, label);
}

/// What is dragged in the Paths & targets tree and the path editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum TreeDrag {
    /// Whole paths (the dragged one, or every selected path when it is
    /// one of them): dropped on a path, that path calls each.
    Paths(Vec<usize>),
    /// Steps of a path (moves and calls), by step position.
    Steps {
        /// The path they belong to.
        path: usize,
        /// Their positions, in order.
        positions: Vec<usize>,
    },
    /// Targets (the dragged one, or every selected target when it is one
    /// of them): dropped on a path, a move to each.
    Targets(Vec<TargetId>),
}

/// What dragging path `i` drags: every selected path when it is one of
/// them (in tree order), else itself.
pub(super) fn drag_paths(state: &AppState, i: usize) -> Vec<usize> {
    let sel = &state.selection.paths;
    if sel.len() > 1 && sel.contains(&i) {
        let mut v = sel.clone();
        v.sort_unstable();
        v.dedup();
        v
    } else {
        vec![i]
    }
}

/// What dragging target `id` drags: every selected target when it is one
/// of them (in the station's order), else itself.
pub(super) fn drag_targets(state: &AppState, id: TargetId) -> Vec<TargetId> {
    let sel = &state.selection.targets;
    if sel.len() > 1 && sel.contains(&id) {
        state
            .station
            .targets()
            .iter()
            .map(|t| t.id)
            .filter(|t| sel.contains(t))
            .collect()
    } else {
        vec![id]
    }
}

/// Where a drop would land: a line under a step (after it), or a frame
/// round a path's header (at its end).
pub(super) fn drop_marker(ui: &egui::Ui, rect: egui::Rect, color: egui::Color32, whole: bool) {
    let painter = ui.painter();
    if whole {
        painter.rect_stroke(
            rect.expand(1.0),
            4.0,
            egui::Stroke::new(2.0, color),
            egui::StrokeKind::Outside,
        );
    } else {
        painter.line_segment(
            [
                egui::pos2(rect.left(), rect.bottom() + 1.0),
                egui::pos2(rect.right(), rect.bottom() + 1.0),
            ],
            egui::Stroke::new(2.5, color),
        );
    }
}

/// What dropping `d` on `path` does, in a few words.
pub(super) fn drop_text(d: &TreeDrag, path: &str, ctrl: bool, state: &AppState) -> String {
    match d {
        TreeDrag::Paths(v) => {
            let callee = v
                .iter()
                .filter_map(|p| state.program.paths.get(*p).map(|x| x.name.as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            fill(tw(W::DropCall), &[&path, &callee])
        }
        TreeDrag::Steps { positions, .. } => fill(
            tw(if ctrl { W::DropCopy } else { W::DropMove }),
            &[&positions.len(), &path],
        ),
        TreeDrag::Targets(v) => {
            let name = state
                .station
                .targets()
                .iter()
                .filter(|x| v.contains(&x.id))
                .map(|x| x.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            fill(tw(W::DropTarget), &[&name, &path])
        }
    }
}

/// What is being dragged, when it is over no path.
pub(super) fn drag_text(d: &TreeDrag, state: &AppState) -> String {
    match d {
        TreeDrag::Paths(v) => fill(
            tw(W::DragPath),
            &[&v.iter()
                .filter_map(|p| state.program.paths.get(*p).map(|x| x.name.as_str()))
                .collect::<Vec<_>>()
                .join(", ")],
        ),
        TreeDrag::Steps { positions, .. } => fill(tw(W::DragSteps), &[&positions.len()]),
        TreeDrag::Targets(v) => fill(tw(W::DragTargets), &[&v.len()]),
    }
}

/// The instruction word of a move.
pub(super) fn kind_word(kind: MoveKind) -> &'static str {
    match kind {
        MoveKind::Joint => "MoveJ",
        MoveKind::Linear => "MoveL",
        MoveKind::Circular { .. } => "MoveC",
    }
}

/// One row's kind, circle point, target, speed and zone, as a labelled form.
fn row_editor(ui: &mut egui::Ui, row: &mut ProgramRow, targets: &[(TargetId, String)], i: usize) {
    let name = |id: TargetId| {
        targets
            .iter()
            .find(|(t, _)| *t == id)
            .map_or_else(String::new, |(_, n)| n.clone())
    };
    egui::Grid::new(("row_form", i))
        .num_columns(2)
        .spacing([10.0, 5.0])
        .show(ui, |ui| {
            ui.label(tw(W::KindLabel));
            ui.horizontal(|ui| {
                let joint = matches!(row.kind, MoveKind::Joint);
                if ui.selectable_label(joint, "MoveJ").clicked() && !joint {
                    row.kind = MoveKind::Joint;
                }
                let linear = matches!(row.kind, MoveKind::Linear);
                if ui.selectable_label(linear, "MoveL").clicked() && !linear {
                    row.kind = MoveKind::Linear;
                }
                let circular = matches!(row.kind, MoveKind::Circular { .. });
                if ui.selectable_label(circular, "MoveC").clicked() && !circular {
                    // The row's own target is only the initial circle point;
                    // the Through combo picks the real one.
                    row.kind = MoveKind::Circular { via: row.target };
                }
            });
            ui.end_row();
            // MoveC shows its circle point before the destination, as the
            // instruction's arguments run (§1.145).
            if let MoveKind::Circular { via } = &mut row.kind {
                ui.label(tw(W::ViaLabel));
                egui::ComboBox::from_id_salt(("prog_via", i))
                    .selected_text(name(*via))
                    .width(150.0)
                    .height(320.0)
                    .show_ui(ui, |ui| {
                        for (id, n) in targets {
                            ui.selectable_value(via, *id, n);
                        }
                    })
                    .response
                    .on_hover_text(tr(Text::ProgramViaHint));
                ui.end_row();
            }
            ui.label(tw(W::ToLabel));
            egui::ComboBox::from_id_salt(("prog_target", i))
                .selected_text(name(row.target))
                .width(150.0)
                .height(320.0)
                .show_ui(ui, |ui| {
                    for (id, n) in targets {
                        ui.selectable_value(&mut row.target, *id, n);
                    }
                });
            ui.end_row();
            ui.label(tw(W::SpeedLabel));
            egui::ComboBox::from_id_salt(("prog_speed", i))
                .selected_text(row.speed.clone())
                .width(80.0)
                .height(320.0)
                .show_ui(ui, |ui| {
                    for s in program::SPEEDS {
                        ui.selectable_value(&mut row.speed, s.to_owned(), s);
                    }
                });
            ui.end_row();
            ui.label(tw(W::ZoneLabel));
            egui::ComboBox::from_id_salt(("prog_zone", i))
                .selected_text(row.zone.clone())
                .width(80.0)
                .height(320.0)
                .show_ui(ui, |ui| {
                    for z in program::ZONES {
                        ui.selectable_value(&mut row.zone, z.to_owned(), z);
                    }
                });
            ui.end_row();
        });
}
