//! Programming from scratch, the UI: the robot's tool (Robot tab and New
//! station), Create target, Repeat path (nesting), and writing the
//! program's RAPID code into a controller backup `.tar`. The domain work
//! is in [`crate::workflow`] and [`crate::robot::ToolDef`].

use super::shell::fill;
use super::{Focus, OpenStationApp, ProgramTab, StationTab};
use crate::i18n::{WorkText as W, tw};
use crate::imported::InsertAt;
use crate::program::MoveKind;
use crate::robot::ToolDef;
use crate::workflow::{Pattern, RapidStatus};
use eframe::egui;
use glam::{DQuat, DVec3, EulerRot};
use station_model::scene::{ObjectId, Pose};
use std::path::PathBuf;

/// A tool being edited: the definition, its TCP turn as Z, Y, X degrees,
/// and what it was loaded from.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ToolFields {
    pub tool: ToolDef,
    pub rot: [f64; 3],
    pub from: Option<ToolDef>,
}

impl ToolFields {
    pub(super) fn load(tool: Option<&ToolDef>) -> Self {
        let t = tool.cloned().unwrap_or_default();
        let (z, y, x) = t.tframe.rotation.to_euler(EulerRot::ZYX);
        Self {
            rot: [z.to_degrees(), y.to_degrees(), x.to_degrees()],
            tool: t,
            from: tool.cloned(),
        }
    }

    /// The tool the fields say.
    pub(super) fn tool(&self) -> ToolDef {
        let mut t = self.tool.clone();
        t.tframe.rotation = DQuat::from_euler(
            EulerRot::ZYX,
            self.rot[0].to_radians(),
            self.rot[1].to_radians(),
            self.rot[2].to_radians(),
        );
        t
    }
}

/// Name, TCP, turn, mass and centre of gravity.
pub(super) fn tool_editor(ui: &mut egui::Ui, f: &mut ToolFields, salt: &str) {
    egui::Grid::new((salt, "tool"))
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            ui.label(tw(W::ToolName));
            ui.add(egui::TextEdit::singleline(&mut f.tool.name).desired_width(140.0));
            ui.end_row();
            ui.label(tw(W::ToolTcp));
            ui.horizontal(|ui| {
                let t = &mut f.tool.tframe.translation;
                for (v, a) in [&mut t.x, &mut t.y, &mut t.z]
                    .into_iter()
                    .zip(["X", "Y", "Z"])
                {
                    ui.label(a);
                    ui.add(crate::ui::kit::num(v).speed(0.5).max_decimals(3));
                }
            });
            ui.end_row();
            ui.label(tw(W::ToolTurn));
            ui.horizontal(|ui| {
                for (v, a) in f.rot.iter_mut().zip(["Z", "Y", "X"]) {
                    ui.label(a);
                    ui.add(
                        crate::ui::kit::num(v)
                            .speed(0.2)
                            .max_decimals(3)
                            .suffix("°"),
                    );
                }
            });
            ui.end_row();
            ui.label(tw(W::ToolMass));
            ui.add(
                crate::ui::kit::num(&mut f.tool.mass_kg)
                    .speed(0.1)
                    .range(0.001..=1000.0)
                    .max_decimals(3)
                    .suffix(" kg"),
            );
            ui.end_row();
            ui.label(tw(W::ToolCog));
            ui.horizontal(|ui| {
                let c = &mut f.tool.cog;
                for (v, a) in [&mut c.x, &mut c.y, &mut c.z]
                    .into_iter()
                    .zip(["X", "Y", "Z"])
                {
                    ui.label(a);
                    ui.add(crate::ui::kit::num(v).speed(0.5).max_decimals(1));
                }
            });
            ui.end_row();
        });
    ui.label(egui::RichText::new(tw(W::ToolHint)).small().weak());
}

/// The Create target window's fields.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct CreateTargetUi {
    pub name: String,
    pub pos: [f64; 3],
    /// Degrees about Z, then Y, then X.
    pub rot: [f64; 3],
    /// Station work object (`None`: world).
    pub frame: Option<ObjectId>,
    /// Backup work object (`None`: wobj0), with a backup open.
    pub cell_frame: Option<usize>,
    /// Add a move to it in the selected path.
    pub add_move: bool,
    pub linear: bool,
    pub error: Option<String>,
}

impl Default for CreateTargetUi {
    fn default() -> Self {
        Self {
            name: String::new(),
            pos: [1200.0, 0.0, 800.0],
            // The tool pointing straight down.
            rot: [0.0, 0.0, 180.0],
            frame: None,
            cell_frame: None,
            add_move: true,
            linear: true,
            error: None,
        }
    }
}

impl CreateTargetUi {
    fn pose(&self) -> Pose {
        Pose {
            translation: DVec3::from_array(self.pos),
            rotation: DQuat::from_euler(
                EulerRot::ZYX,
                self.rot[0].to_radians(),
                self.rot[1].to_radians(),
                self.rot[2].to_radians(),
            ),
        }
    }

    fn set_pose(&mut self, p: Pose) {
        self.pos = p.translation.to_array();
        let (z, y, x) = p.rotation.to_euler(EulerRot::ZYX);
        self.rot = [z.to_degrees(), y.to_degrees(), x.to_degrees()];
    }
}

/// The Work object from 3 points window's fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Frame3Ui {
    pub name: String,
    /// Origin, a point on X, a point in the XY plane (world, mm).
    pub points: [[f64; 3]; 3],
    pub error: Option<String>,
}

/// The Export to controller backup window's fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ExportUi {
    /// Into an existing controller backup (else a program package).
    pub into_backup: bool,
    pub base: String,
    pub dest: String,
    pub error: Option<String>,
}

/// Three numbers in a row.
fn xyz(ui: &mut egui::Ui, v: &mut [f64; 3], labels: [&str; 3], suffix: &str, speed: f64) {
    for (x, a) in v.iter_mut().zip(labels) {
        ui.label(a);
        ui.add(
            crate::ui::kit::num(x)
                .speed(speed)
                .max_decimals(3)
                .suffix(suffix),
        );
    }
}

impl OpenStationApp {
    /// The Robot tab's Tool section (without a backup).
    pub(super) fn robot_tool_section(&mut self, ui: &mut egui::Ui) {
        let Some(robot) = self.automation.state.robot.as_ref() else {
            return;
        };
        let current = robot.tool.clone();
        egui::CollapsingHeader::new(fill(tw(W::ToolSection), &[&robot.tool_name()]))
            .id_salt("robot_tool")
            .default_open(true)
            .show(ui, |ui| {
                if self
                    .work
                    .tool_fields
                    .as_ref()
                    .is_none_or(|f| f.from != current)
                {
                    self.work.tool_fields = Some(ToolFields::load(current.as_ref()));
                }
                let Some(fields) = self.work.tool_fields.as_mut() else {
                    return;
                };
                tool_editor(ui, fields, "robot");
                let wanted = fields.tool();
                let mut set: Option<Option<ToolDef>> = None;
                ui.horizontal_wrapped(|ui| {
                    let label = if current.is_some() {
                        tw(W::ToolApply)
                    } else {
                        tw(W::ToolMount)
                    };
                    if ui
                        .add_enabled(current.as_ref() != Some(&wanted), egui::Button::new(label))
                        .clicked()
                    {
                        set = Some(Some(wanted.clone()));
                    }
                    if ui
                        .add_enabled(current.is_some(), egui::Button::new(tw(W::ToolRemove)))
                        .on_hover_text(tw(W::ToolRemoveHint))
                        .clicked()
                    {
                        set = Some(None);
                    }
                });
                if let Some(tool) = set {
                    self.status = match self.automation.state.set_robot_tool(tool) {
                        Ok(()) => fill(
                            tw(W::StatusTool),
                            &[&self
                                .automation
                                .state
                                .robot
                                .as_ref()
                                .map_or("tool0", |r| r.tool_name())],
                        ),
                        Err(e) => e,
                    };
                    self.work.tool_fields = None;
                }
            });
    }

    /// Open Create target (Path menu, Program tab).
    pub(super) fn open_create_target(&mut self) {
        let mut ui = CreateTargetUi::default();
        // Start where the TCP is now, in the world.
        let state = &self.automation.state;
        if let Some(tcp) = state
            .robot
            .as_ref()
            .and_then(|r| r.tcp_world(&state.station))
        {
            ui.set_pose(tcp);
        }
        if let Some(cell) = state.cell.as_ref() {
            ui.cell_frame = state.backup_defaults().and_then(|d| d.frame);
            if let Some(f) = ui.cell_frame.and_then(|i| cell.build.frames.get(i))
                && let Some(tcp) = state
                    .robot
                    .as_ref()
                    .and_then(|r| r.tcp_world(&state.station))
            {
                ui.set_pose(f.world.inverse().compose(tcp));
            }
        } else {
            ui.frame = state.work_object();
            if let Some(f) = ui.frame.and_then(|f| state.station.world_pose(f))
                && let Some(tcp) = state
                    .robot
                    .as_ref()
                    .and_then(|r| r.tcp_world(&state.station))
            {
                ui.set_pose(f.inverse().compose(tcp));
            }
        }
        self.work.create_target = Some(ui);
        self.show_properties = true;
    }

    /// Open Repeat path for the selected path.
    pub(super) fn open_pattern(&mut self) {
        // The selected path, or a backup's selected routine.
        let index = match &self.automation.state.cell {
            Some(cell) => self
                .cell_ui
                .selected_routine()
                .or_else(|| cell.build.routines.iter().position(|r| !r.moves.is_empty())),
            None => {
                let n = self.automation.state.program.paths.len();
                (n > 0).then(|| self.work.selected_path.min(n - 1))
            }
        };
        self.open_pattern_for(index);
    }

    /// Open Repeat path for one path (a backup's routine index with a
    /// backup open).
    pub(super) fn open_pattern_for(&mut self, index: Option<usize>) {
        match index {
            Some(i) => self.work.pattern = Some((i, Pattern::default(), None)),
            None => self.status = tw(W::NoPathsYet).to_owned(),
        }
    }

    /// Open Export to controller backup.
    pub(super) fn open_export_backup(&mut self) {
        // Beside the station file, else in the user's Documents folder.
        let folder = self
            .automation
            .state
            .station_path
            .as_ref()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .or_else(|| std::env::var_os("HOME"))
                    .map(|h| PathBuf::from(h).join("Documents"))
                    .filter(|d| d.is_dir())
            });
        let dest = folder
            .map(|d| {
                d.join(format!("{}.tar", self.station_stem()))
                    .display()
                    .to_string()
            })
            .unwrap_or_default();
        self.work.export = Some(ExportUi {
            dest,
            ..ExportUi::default()
        });
    }
    fn station_stem(&self) -> String {
        let state = &self.automation.state;
        state
            .station_name
            .clone()
            .or_else(|| {
                state
                    .station_path
                    .as_ref()
                    .and_then(|p| p.file_stem())
                    .map(|s| s.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "program".to_owned())
            .replace(
                |c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'),
                "_",
            )
    }

    /// Open Work object from 3 points.
    pub(super) fn open_frame3(&mut self) {
        let mut f = Frame3Ui::default();
        let state = &self.automation.state;
        if let Some(tcp) = state
            .robot
            .as_ref()
            .and_then(|r| r.tcp_world(&state.station))
        {
            let p = tcp.translation;
            f.points = [
                p.to_array(),
                (p + DVec3::X * 300.0).to_array(),
                (p + DVec3::Y * 200.0).to_array(),
            ];
        }
        self.work.frame3 = Some(f);
    }

    fn frame3_window(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.work.frame3.take() else {
            return;
        };
        let mut open = true;
        let mut create = false;
        let mut use_tcp: Option<usize> = None;
        egui::Window::new(tw(W::Frame3Title))
            .open(&mut open)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .collapsible(false)
            .resizable(false)
            .default_width(440.0)
            .show(ctx, |ui| {
                ui.label(egui::RichText::new(tw(W::Frame3Hint)).small().weak());
                ui.add_space(4.0);
                egui::Grid::new("frame3")
                    .num_columns(3)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(tw(W::NewStationName));
                        ui.add(
                            egui::TextEdit::singleline(&mut f.name)
                                .hint_text(tw(W::NameAutoFree))
                                .desired_width(150.0),
                        );
                        ui.end_row();
                        for (k, label) in [W::Frame3Origin, W::Frame3OnX, W::Frame3InXy]
                            .into_iter()
                            .enumerate()
                        {
                            ui.label(tw(label));
                            ui.horizontal(|ui| xyz(ui, &mut f.points[k], ["X", "Y", "Z"], "", 1.0));
                            if ui
                                .small_button(tw(W::UseTcpShort))
                                .on_hover_text(tw(W::UseTcpHint))
                                .clicked()
                            {
                                use_tcp = Some(k);
                            }
                            ui.end_row();
                        }
                    });
                if let Some(e) = &f.error {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                ui.add_space(4.0);
                if super::kit::primary(ui, tw(W::Create), true).clicked() {
                    create = true;
                }
            });
        if let Some(k) = use_tcp {
            let state = &self.automation.state;
            if let Some(tcp) = state
                .robot
                .as_ref()
                .and_then(|r| r.tcp_world(&state.station))
                && let Some(p) = f.points.get_mut(k)
            {
                *p = tcp.translation.to_array();
            }
        }
        if create {
            let module = self
                .automation
                .state
                .cell
                .as_ref()
                .and_then(|c| c.routine_module(self.cell_ui.selected_routine_index()?))
                .or_else(|| self.automation.state.backup_defaults().map(|d| d.module));
            let pts = f.points.map(DVec3::from_array);
            match self
                .automation
                .state
                .work_object_from_points(&f.name, pts, module)
            {
                Ok(name) => {
                    self.status = fill(tw(W::StatusFrame3), &[&name]);
                    if let Some(cell) = self.automation.state.cell.as_ref() {
                        self.cell_ui.after_edit(&cell.build);
                    }
                    open = false;
                }
                Err(e) => f.error = Some(e),
            }
        }
        if open {
            self.work.frame3 = Some(f);
        }
    }

    /// The windows of this module.
    #[allow(clippy::too_many_lines)]
    pub(super) fn programming_windows(&mut self, ctx: &egui::Context) {
        self.frame3_window(ctx);
        self.create_target_window(ctx);
        self.pattern_window(ctx);
        self.export_window(ctx);
    }

    #[allow(clippy::too_many_lines)]
    fn create_target_window(&mut self, ctx: &egui::Context) {
        let Some(mut f) = self.work.create_target.take() else {
            return;
        };
        let mut open = true;
        let mut create = false;
        let mut use_tcp = false;
        let state = &self.automation.state;
        let cell_mode = state.cell.is_some();
        // Frames keyed by a number: a backup's index, or a station object id.
        let frames: Vec<(Option<u64>, String)> = if cell_mode {
            state
                .backup_frames()
                .into_iter()
                .map(|(k, n)| (k.map(|i| i as u64), n))
                .collect()
        } else {
            let mut v = vec![(None, tw(W::WorldGroup).to_owned())];
            v.extend(
                state
                    .work_objects()
                    .into_iter()
                    .map(|(id, n)| (Some(id.0), n)),
            );
            v
        };
        let path_name = if cell_mode {
            state
                .cell
                .as_ref()
                .and_then(|c| c.build.routines.get(self.cell_ui.selected_routine_index()?))
                .map(|r| r.name.clone())
        } else {
            state
                .program
                .paths
                .get(self.work.selected_path)
                .map(|p| p.name.clone())
        };
        egui::Window::new(tw(W::CreateTargetTitle))
            .open(&mut open)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .show(ctx, |ui| {
                egui::Grid::new("create_target")
                    .num_columns(2)
                    .spacing([8.0, 5.0])
                    .show(ui, |ui| {
                        ui.label(tw(W::NewStationName));
                        ui.add(
                            egui::TextEdit::singleline(&mut f.name)
                                .hint_text(tw(W::NameAuto))
                                .desired_width(160.0),
                        );
                        ui.end_row();
                        ui.label(tw(W::Reference));
                        let current = if cell_mode {
                            f.cell_frame.map(|i| i as u64)
                        } else {
                            f.frame.map(|o| o.0)
                        };
                        let shown = frames
                            .iter()
                            .find(|(k, _)| *k == current)
                            .map_or_else(String::new, |(_, n)| n.clone());
                        egui::ComboBox::from_id_salt("create_target_frame")
                            .selected_text(shown)
                            .show_ui(ui, |ui| {
                                for (k, n) in &frames {
                                    if ui.selectable_label(*k == current, n).clicked() {
                                        if cell_mode {
                                            f.cell_frame = k.and_then(|i| usize::try_from(i).ok());
                                        } else {
                                            f.frame = k.map(ObjectId);
                                        }
                                    }
                                }
                            });
                        ui.end_row();
                        ui.label(tw(W::PositionLabel));
                        ui.horizontal(|ui| xyz(ui, &mut f.pos, ["X", "Y", "Z"], "", 1.0));
                        ui.end_row();
                        ui.label(tw(W::OrientationLabel));
                        ui.horizontal(|ui| xyz(ui, &mut f.rot, ["Z", "Y", "X"], "°", 0.5));
                        ui.end_row();
                    });
                ui.label(egui::RichText::new(tw(W::CreateTargetHint)).small().weak());
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(
                        &mut f.add_move,
                        fill(
                            tw(W::AddMoveToPath),
                            &[&path_name.clone().unwrap_or_default()],
                        ),
                    );
                    ui.selectable_value(&mut f.linear, false, "MoveJ");
                    ui.selectable_value(&mut f.linear, true, "MoveL");
                });
                if let Some(e) = &f.error {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if ui.button(tw(W::Create)).clicked() {
                        create = true;
                    }
                    if ui
                        .button(tw(W::UseTcp))
                        .on_hover_text(tw(W::UseTcpHint))
                        .clicked()
                    {
                        use_tcp = true;
                    }
                });
            });
        if use_tcp {
            let state = &self.automation.state;
            let frame = if cell_mode {
                f.cell_frame
                    .and_then(|i| state.cell.as_ref()?.build.frames.get(i).map(|x| x.world))
            } else {
                f.frame.and_then(|o| state.station.world_pose(o))
            };
            if let Some(tcp) = state
                .robot
                .as_ref()
                .and_then(|r| r.tcp_world(&state.station))
            {
                f.set_pose(frame.unwrap_or(Pose::IDENTITY).inverse().compose(tcp));
            }
        }
        if create {
            f.error = None;
            let local = f.pose();
            if cell_mode {
                self.create_backup_target(&mut f, local);
            } else {
                let state = &mut self.automation.state;
                match state.create_target(&f.name, local, f.frame) {
                    Ok((id, name)) => {
                        let mut note = String::new();
                        if f.add_move && path_name.is_some() {
                            let kind = if f.linear {
                                MoveKind::Linear
                            } else {
                                MoveKind::Joint
                            };
                            if state.add_move(self.work.selected_path, id, kind) {
                                note = fill(
                                    tw(W::AndMoveAdded),
                                    &[&path_name.clone().unwrap_or_default()],
                                );
                            }
                        }
                        self.status = fill(tw(W::StatusTargetCreated), &[&name, &note]);
                        self.set_focus(Focus::Target(id));
                        f.name.clear();
                    }
                    Err(e) => f.error = Some(e),
                }
            }
        }
        if open {
            self.work.create_target = Some(f);
        }
    }

    /// Create target with a backup open: a move to a new robtarget in the
    /// selected path (a backup's targets are declared with their moves).
    fn create_backup_target(&mut self, f: &mut CreateTargetUi, local: Pose) {
        let state = &self.automation.state;
        let Some(cell) = state.cell.as_ref() else {
            return;
        };
        let Some(at) = self.cell_ui.insert_at(&cell.build) else {
            f.error = Some(tw(W::PlaceNeedsPath).to_owned());
            return;
        };
        let routine = match at {
            InsertAt::Before(m) | InsertAt::After(m) => {
                cell.build.moves.get(m).map_or(0, |x| x.routine)
            }
            InsertAt::End(r) => r,
        };
        let frame_world = f
            .cell_frame
            .and_then(|i| cell.build.frames.get(i))
            .map_or(Pose::IDENTITY, |x| x.world);
        let Some(mut style) = state.backup_move_style(routine, self.cell_ui.selected_move()) else {
            return;
        };
        style.frame = f.cell_frame;
        style.kind = if f.linear {
            program_ir::ir::MotionKind::Linear
        } else {
            program_ir::ir::MotionKind::Joint
        };
        let world = frame_world.compose(local);
        let state = &mut self.automation.state;
        match state.backup_add_target_at(at, &style, world) {
            Ok(added) => {
                if let Some(cell) = state.cell.as_ref() {
                    self.cell_ui.after_edit(&cell.build);
                    self.cell_ui.select_move(&cell.build, added.index);
                }
                self.focus = Focus::Cell;
                self.status = fill(tw(W::StatusTargetCreated), &[&added.target, &""]);
                self.check_reach();
            }
            Err(e) => f.error = Some(e),
        }
    }

    fn pattern_window(&mut self, ctx: &egui::Context) {
        let Some((index, mut p, mut error)) = self.work.pattern.take() else {
            return;
        };
        let mut open = true;
        let mut apply = false;
        // Station paths, or a backup's routines (with moves): (index, name).
        let names: Vec<(usize, String)> = match &self.automation.state.cell {
            Some(cell) => cell
                .build
                .routines
                .iter()
                .enumerate()
                .filter(|(_, r)| !r.moves.is_empty())
                .map(|(i, r)| (i, r.name.clone()))
                .collect(),
            None => self
                .automation
                .state
                .program
                .paths
                .iter()
                .enumerate()
                .map(|(i, x)| (i, x.name.clone()))
                .collect(),
        };
        let mut index = if names.iter().any(|(i, _)| *i == index) {
            index
        } else {
            names.first().map_or(0, |(i, _)| *i)
        };
        let name_of = |i: usize| {
            names
                .iter()
                .find(|(k, _)| *k == i)
                .map(|(_, n)| n.clone())
                .unwrap_or_default()
        };
        // Over the right panel, so the copies stay in view in 3D.
        egui::Window::new(tw(W::PatternTitle))
            .open(&mut open)
            .default_pos(ctx.content_rect().right_top() + egui::vec2(-500.0, 165.0))
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tw(W::PathLabel));
                    egui::ComboBox::from_id_salt("pattern_path")
                        .selected_text(name_of(index))
                        .show_ui(ui, |ui| {
                            for (i, n) in &names {
                                ui.selectable_value(&mut index, *i, n);
                            }
                        });
                });
                egui::Grid::new("pattern")
                    .num_columns(2)
                    .spacing([8.0, 5.0])
                    .show(ui, |ui| {
                        ui.label(tw(W::PatternA));
                        ui.horizontal(|ui| {
                            ui.add(crate::ui::kit::num(&mut p.count_a).range(1..=100));
                            ui.label("×");
                            let mut v = p.step_a.to_array();
                            xyz(ui, &mut v, ["X", "Y", "Z"], " mm", 1.0);
                            p.step_a = DVec3::from_array(v);
                        });
                        ui.end_row();
                        ui.label(tw(W::PatternB));
                        ui.horizontal(|ui| {
                            ui.add(crate::ui::kit::num(&mut p.count_b).range(1..=100));
                            ui.label("×");
                            let mut v = p.step_b.to_array();
                            xyz(ui, &mut v, ["X", "Y", "Z"], " mm", 1.0);
                            p.step_b = DVec3::from_array(v);
                        });
                        ui.end_row();
                        ui.label(tw(W::PatternTurn));
                        ui.add(
                            crate::ui::kit::num(&mut p.turn_deg)
                                .speed(0.5)
                                .max_decimals(3)
                                .suffix("°"),
                        );
                        ui.end_row();
                    });
                ui.checkbox(&mut p.in_work_object, tw(W::PatternInWobj));
                ui.horizontal(|ui| {
                    ui.radio_value(&mut p.separate, true, tw(W::PatternSeparate));
                    ui.radio_value(&mut p.separate, false, tw(W::PatternOnePath));
                });
                // The pattern as it will be: click a copy to leave it out.
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(tw(W::PatternLayout)).strong());
                    if ui
                        .add_enabled(
                            !p.skip.is_empty(),
                            egui::Button::new(tw(W::PatternKeepAll)).small(),
                        )
                        .clicked()
                    {
                        p.skip.clear();
                    }
                    if ui.small_button(tw(W::PatternInvert)).clicked() {
                        let all: Vec<(usize, usize)> = (0..p.count_b)
                            .flat_map(|b| (0..p.count_a).map(move |a| (a, b)))
                            .filter(|ab| *ab != (0, 0))
                            .collect();
                        p.skip = all.into_iter().filter(|ab| !p.skip.contains(ab)).collect();
                    }
                });
                pattern_layout(ui, &mut p);
                let kept = p.instances().len();
                ui.label(
                    egui::RichText::new(fill(tw(W::PatternSummary), &[&(kept + 1), &kept]))
                        .small()
                        .weak(),
                );
                ui.label(
                    egui::RichText::new(tw(W::PatternPreviewNote))
                        .small()
                        .weak(),
                );
                if let Some(e) = &error {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                ui.separator();
                if super::kit::primary(ui, tw(W::PatternApply), true).clicked() {
                    apply = true;
                }
            });
        if apply {
            // Through the command engine: the Command line shows it.
            let v = |d: DVec3| format!("{},{},{}", d.x, d.y, d.z);
            let call = crate::api::Call::new("path.repeat")
                .with("path", name_of(index))
                .with("count_a", p.count_a)
                .with("step_a", v(p.step_a))
                .with("count_b", p.count_b)
                .with("step_b", v(p.step_b))
                .with("turn", p.turn_deg)
                .with("in_wobj", p.in_work_object)
                .with("separate", p.separate);
            let skipped: Vec<String> = p
                .skip
                .iter()
                .filter(|(a, b)| *a < p.count_a && *b < p.count_b)
                .map(|(a, b)| format!("{}:{}", a + 1, b + 1))
                .collect();
            let call = if skipped.is_empty() {
                call
            } else {
                call.with("skip", skipped.join(","))
            };
            match self.run_call_maybe_background(&call) {
                Some(Ok(outcome)) => {
                    self.status = fill(
                        tw(W::StatusPatternedCmd),
                        &[&name_of(index), &outcome.message],
                    );
                    if self.automation.state.cell.is_none() {
                        self.station_tab = StationTab::Program;
                        self.program_tab = ProgramTab::Rows;
                    }
                    open = false;
                }
                Some(Err(e)) => error = Some(e.message),
                // A backup's copies are made in the background.
                None => open = false,
            }
        }
        if open {
            self.work.pattern = Some((index, p, error));
        }
    }

    fn export_window(&mut self, ctx: &egui::Context) {
        let Some(mut x) = self.work.export.take() else {
            return;
        };
        let mut open = true;
        let mut write = false;
        let mut sync = false;
        let status = self.automation.state.rapid_status();
        let stem = self.station_stem();
        egui::Window::new(tw(W::ExportTitle))
            .open(&mut open)
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .collapsible(false)
            .resizable(false)
            .default_width(520.0)
            .show(ctx, |ui| {
                ui.radio_value(&mut x.into_backup, false, tw(W::ExportPackageMode));
                ui.radio_value(&mut x.into_backup, true, tw(W::ExportIntoMode));
                let hint = if x.into_backup {
                    tw(W::ExportHint)
                } else {
                    tw(W::ExportPackageHint)
                };
                ui.label(egui::RichText::new(hint).small().weak());
                ui.separator();
                rapid_status_line(ui, status);
                if status != RapidStatus::InSync && ui.button(tw(W::SyncToRapid)).clicked() {
                    sync = true;
                }
                ui.separator();
                egui::Grid::new("export_paths")
                    .num_columns(2)
                    .spacing([8.0, 6.0])
                    .show(ui, |ui| {
                        if x.into_backup {
                            ui.label(tw(W::ExportBase));
                            ui.horizontal(|ui| {
                                chosen_path(ui, &x.base);
                                if ui.button(tw(W::BrowseFolder)).clicked()
                                    && let Some(p) = rfd::FileDialog::new().pick_folder()
                                {
                                    x.base = p.display().to_string();
                                }
                                if ui.button(tw(W::BrowseTar)).clicked()
                                    && let Some(p) = rfd::FileDialog::new()
                                        .add_filter("tar", &["tar"])
                                        .pick_file()
                                {
                                    x.base = p.display().to_string();
                                }
                            });
                            ui.end_row();
                        }
                        ui.label(tw(W::ExportDest));
                        ui.horizontal(|ui| {
                            chosen_path(ui, &x.dest);
                            if ui.button(tw(W::BrowseSave)).clicked()
                                && let Some(p) = rfd::FileDialog::new()
                                    .add_filter("tar", &["tar"])
                                    .set_file_name(format!("{stem}.tar"))
                                    .save_file()
                            {
                                x.dest = p.display().to_string();
                            }
                        });
                        ui.end_row();
                    });
                if x.into_backup {
                    ui.label(egui::RichText::new(tw(W::ExportNote)).small().weak());
                }
                if let Some(e) = &x.error {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                ui.separator();
                // Without a destination yet, Write asks for one.
                let ready = !x.into_backup || !x.base.trim().is_empty();
                if ui
                    .add_enabled(ready, egui::Button::new(tw(W::ExportWrite)))
                    .clicked()
                {
                    write = true;
                }
            });
        if sync {
            self.sync_to_rapid_asked();
        }
        if write && x.dest.trim().is_empty() {
            match rfd::FileDialog::new()
                .set_title(tw(W::ExportTitle))
                .add_filter("tar", &["tar"])
                .set_file_name(format!("{stem}.tar"))
                .save_file()
            {
                Some(p) => x.dest = p.display().to_string(),
                None => write = false,
            }
        }
        if write {
            x.error = None;
            let base = PathBuf::from(x.base.trim().trim_matches('"'));
            let mut dest = PathBuf::from(x.dest.trim().trim_matches('"'));
            if dest.extension().is_none() {
                dest.set_extension("tar");
            }
            // The user's hooks (M8-5b2): the program package goes through
            // the engine (`export.program`, its `export.before` there); the
            // program written into a backup has no command of its own yet,
            // so its `export.before` is fired here.
            let result = if x.into_backup {
                if self.export_may_go_on("export.program", &dest) {
                    self.automation
                        .state
                        .write_into_backup(&base, &dest)
                        .map(|(out, removed)| {
                            fill(
                                tw(W::StatusExported),
                                &[&out.dest.display(), &out.files, &removed.len()],
                            )
                        })
                } else {
                    Err(self.status.clone())
                }
            } else {
                self.run_call(&crate::api::Call::new("export.program").with("path", dest.display()))
                    .map(|o| o.message)
                    .map_err(|e| e.message)
            };
            match result {
                Ok(message) => {
                    self.status = message;
                    open = false;
                }
                Err(e) => x.error = Some(e),
            }
        }
        if open {
            self.work.export = Some(x);
        }
    }
}
/// How the RAPID code stands, in one coloured line.
pub(super) fn rapid_status_line(ui: &mut egui::Ui, status: RapidStatus) {
    let (text, warn) = match status {
        RapidStatus::NotSynced => (tw(W::RapidNotSynced), true),
        RapidStatus::InSync => (tw(W::RapidInSync), false),
        RapidStatus::VisualChanged => (tw(W::RapidVisualChanged), true),
        RapidStatus::CodeEdited => (tw(W::RapidCodeEdited), false),
    };
    if warn {
        ui.colored_label(ui.visuals().warn_fg_color, text);
    } else {
        ui.label(text);
    }
}

/// The row "Runs the RAPID code as written" at the top of the Program
/// panel's RAPID tab: a station's choice (`program.runs`); with a backup
/// open the same row, on and disabled (a backup always runs its code), so
/// the tab looks the same for every source. Returns the choice clicked.
pub(super) fn runs_code_row(
    ui: &mut egui::Ui,
    runs_code: bool,
    backup: bool,
) -> Option<crate::program::RunsFrom> {
    use crate::program::RunsFrom;
    let mut on = runs_code || backup;
    let hint = if backup {
        tw(W::RunsCodeBackup)
    } else {
        tw(W::RunsCodeHint)
    };
    let clicked = ui
        .add_enabled(!backup, egui::Checkbox::new(&mut on, tw(W::RunsCodeRow)))
        .on_hover_text(hint)
        .on_disabled_hover_text(hint)
        .changed();
    (clicked && !backup).then_some(if on { RunsFrom::Code } else { RunsFrom::Paths })
}

/// A path the user chose with a dialog, shown (not typed); "not chosen"
/// while empty.
fn chosen_path(ui: &mut egui::Ui, path: &str) {
    let text = if path.trim().is_empty() {
        egui::RichText::new(tw(W::NotChosen)).weak()
    } else {
        egui::RichText::new(path).monospace()
    };
    ui.add_sized([260.0, 20.0], egui::Label::new(text).truncate())
        .on_hover_text(path);
}

/// The pattern as it will be, seen from above (the steps' X and Y; a grid
/// of A across and B down when they are vertical): every instance a dot —
/// the original marked, the copies kept filled, the ones left out hollow
/// and crossed. A click leaves a copy out or puts it back.
fn pattern_layout(ui: &mut egui::Ui, p: &mut crate::workflow::Pattern) {
    let (na, nb) = (p.count_a.max(1), p.count_b.max(1));
    #[allow(clippy::cast_precision_loss, reason = "instance indices")]
    let real = |a: usize, b: usize| {
        let v = p.step_a * a as f64 + p.step_b * b as f64;
        glam::DVec2::new(v.x, -v.y)
    };
    let mut points: Vec<(usize, usize, glam::DVec2)> = Vec::with_capacity(na * nb);
    for b in 0..nb {
        for a in 0..na {
            points.push((a, b, real(a, b)));
        }
    }
    // Instances that land on one spot from above: a schematic grid.
    let spread = |pts: &[(usize, usize, glam::DVec2)]| {
        let mut min_d = f64::INFINITY;
        for (i, x) in pts.iter().enumerate() {
            for y in pts.iter().skip(i + 1) {
                min_d = min_d.min(x.2.distance(y.2));
            }
        }
        min_d
    };
    #[allow(clippy::cast_precision_loss, reason = "instance indices")]
    if points.len() > 1 && spread(&points) < 1e-6 {
        for pt in &mut points {
            pt.2 = glam::DVec2::new(pt.0 as f64, pt.1 as f64);
        }
    }
    let (lo, hi) = points.iter().fold(
        (
            glam::DVec2::splat(f64::INFINITY),
            glam::DVec2::splat(f64::NEG_INFINITY),
        ),
        |(lo, hi), (_, _, v)| (lo.min(*v), hi.max(*v)),
    );
    let width = ui.available_width().clamp(200.0, 360.0);
    let size = hi - lo;
    let aspect = if size.x > 1e-9 {
        (size.y / size.x).clamp(0.15, 1.2)
    } else {
        1.0
    };
    #[allow(clippy::cast_possible_truncation, reason = "a screen size")]
    let height = ((f64::from(width) * aspect) as f32).clamp(56.0, 180.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, ui.visuals().extreme_bg_color);
    let margin = 18.0_f64;
    let sx = if size.x > 1e-9 {
        (f64::from(rect.width()) - 2.0 * margin) / size.x
    } else {
        f64::INFINITY
    };
    let sy = if size.y > 1e-9 {
        (f64::from(rect.height()) - 2.0 * margin) / size.y
    } else {
        f64::INFINITY
    };
    let scale = sx.min(sy);
    let centre = |v: glam::DVec2| {
        let d = if scale.is_finite() {
            (v - (lo + hi) * 0.5) * scale
        } else {
            glam::DVec2::ZERO
        };
        #[allow(clippy::cast_possible_truncation, reason = "screen coordinates")]
        let at = rect.center() + egui::vec2(d.x as f32, d.y as f32);
        at
    };
    let gap = if points.len() > 1 && scale.is_finite() {
        (spread(&points) * scale).max(1.0)
    } else {
        40.0
    };
    #[allow(clippy::cast_possible_truncation, reason = "a screen size")]
    let r = ((gap * 0.32) as f32).clamp(3.0, 11.0);
    let accent = ui.visuals().selection.bg_fill;
    let text = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    let mut toggle = None;
    for (a, b, v) in &points {
        let c = centre(*v);
        let hit = egui::Rect::from_center_size(c, egui::Vec2::splat((r * 2.0).max(14.0)));
        let id = ui.scope_id().with(("pattern_dot", *a, *b));
        let resp = ui.interact(hit, id, egui::Sense::click());
        let original = (*a, *b) == (0, 0);
        let kept = p.keeps(*a, *b);
        let hover = resp.hovered() && !original;
        if original {
            painter.circle_filled(c, r + 1.5, accent);
            painter.circle_stroke(c, r + 4.0, egui::Stroke::new(1.5, accent));
        } else if kept {
            painter.circle_filled(c, r, if hover { accent } else { text });
        } else {
            painter.circle_stroke(c, r, egui::Stroke::new(1.5, weak));
            let d = r * 0.6;
            let s = egui::Stroke::new(1.5, weak);
            painter.line_segment([c + egui::vec2(-d, -d), c + egui::vec2(d, d)], s);
            painter.line_segment([c + egui::vec2(-d, d), c + egui::vec2(d, -d)], s);
        }
        let tip = if original {
            tw(W::PatternDotOriginal).to_owned()
        } else {
            fill(
                tw(if kept {
                    W::PatternDotKept
                } else {
                    W::PatternDotSkipped
                }),
                &[&(a + 1), &(b + 1)],
            )
        };
        let resp = resp.on_hover_text(tip);
        if resp.clicked() && !original {
            toggle = Some((*a, *b));
        }
    }
    if let Some((a, b)) = toggle {
        p.toggle(a, b);
    }
}
