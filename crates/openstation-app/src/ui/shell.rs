//! The application shell: menu bar, toolbar, status bar, keyboard
//! shortcuts (every one also a menu entry), the shortcuts window, native
//! file dialogs and the theme.
//!
//! Menus, toolbar buttons and shortcuts all go through
//! [`OpenStationApp::run_command`], so each action has one implementation.
//! The keys themselves, which the user can change, and the themes live in
//! `ui::keys`.

use super::{Focus, OpenStationApp, StationTab, Tool};
use crate::i18n::{CellText as C, EditText as E, Text, WorkText as W, tc, te, tr, tw};
use crate::transform::Space;
use eframe::egui;
use std::path::{Path, PathBuf};
use viewport::camera::ViewPreset;

/// Something the user can ask for from a menu, the toolbar or a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Command {
    NewStation,
    Open,
    OpenBackupFolder,
    OpenPath,
    OpenSample,
    ImportPart,
    ExportGeometry,
    AddStepPlate,
    Save,
    SaveAs,
    ExportPackage,
    WriteBackup,
    CloseBackup,
    Quit,
    Undo,
    Redo,
    Delete,
    Copy,
    Cut,
    Paste,
    Duplicate,
    SelectAll,
    Escape,
    Tool(Tool),
    CycleSelectFilter,
    ToggleSpace,
    ToggleSnap,
    FitAll,
    FitSelected,
    View(ViewPreset),
    ToggleProjection,
    AutoConfigure,
    Simulate,
    PlayPause,
    Rewind,
    Shortcuts,
    About,
    Preferences,
    CycleTheme,
    Hide,
    ShowAll,
    ToggleBrowser,
    ToggleProperties,
    NewPath,
    TeachL,
    TeachJ,
    NextMove,
    PrevMove,
    MoveUp,
    MoveDown,
    ReversePath,
    RobotToTarget,
    SimulatePath,
    CreateTarget,
    WorkObject3,
    Optimize,
    RepeatPath,
    SyncRapid,
    SyncStation,
    ExportBackup,
    AlignFrame,
    ProgramPlate,
    MoveWindow,
    ToggleConsole,
    /// The Assistant panel shown or hidden (Ctrl+L).
    ToggleAssistant,
    /// Rename what is picked (F2).
    Rename,
    /// The Measure tool on or off.
    Measure,
    /// Write the diagnostics bundle where a Save dialog says
    /// (`diagnostics.save`).
    SaveDiagnostics,
    /// Show the log folder in the file manager (`log.folder`).
    OpenLogFolder,
}

/// The shortcut text of a command, for menus and tooltips.
pub(super) fn shortcut_text(ctx: &egui::Context, cmd: Command) -> Option<String> {
    super::keys::keys_of(ctx, cmd)
        .first()
        .map(|k| ctx.format_shortcut(k))
}

/// The part files the importer reads (`station_model::import::Format`).
const PART_EXTENSIONS: [&str; 7] = ["step", "stp", "sat", "stl", "obj", "gltf", "glb"];

pub(super) fn view_label(v: ViewPreset) -> &'static str {
    tr(match v {
        ViewPreset::Front => Text::ViewFront,
        ViewPreset::Back => Text::ViewBack,
        ViewPreset::Left => Text::ViewLeft,
        ViewPreset::Right => Text::ViewRight,
        ViewPreset::Top => Text::ViewTop,
        ViewPreset::Bottom => Text::ViewBottom,
        ViewPreset::Iso => Text::ViewIso,
    })
}

impl Tool {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Select => te(E::ToolSelect),
            Self::BoxSelect => tw(W::ToolBoxSelect),
            Self::Move => te(E::ToolMove),
            Self::Rotate => te(E::ToolRotate),
            Self::Scale => te(E::ToolScale),
            Self::Place => te(E::ToolPlace),
            Self::Edges => tw(W::ToolEdges),
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Select => te(E::ToolSelectHint),
            Self::BoxSelect => tw(W::ToolBoxSelectHint),
            Self::Move => te(E::ToolMoveHint),
            Self::Rotate => te(E::ToolRotateHint),
            Self::Scale => te(E::ToolScaleHint),
            Self::Place => te(E::ToolPlaceHint),
            Self::Edges => tw(W::ToolEdgesHint),
        }
    }
}

impl OpenStationApp {
    /// Do what a menu entry, toolbar button or shortcut asks.
    #[allow(clippy::too_many_lines)]
    pub(super) fn run_command(&mut self, ctx: &egui::Context, cmd: Command) {
        let cell_mode = self.automation.state.cell.is_some();
        // These replace what is open: unsaved work is asked about first.
        if matches!(
            cmd,
            Command::NewStation | Command::OpenSample | Command::CloseBackup
        ) && self.ask_first(super::guard::Pending::Run(cmd))
        {
            return;
        }
        match cmd {
            Command::NewStation => self.open_new_station(),
            Command::Open => {
                let picked = rfd::FileDialog::new()
                    .set_title(te(E::DialogOpen))
                    .add_filter(
                        te(E::FilterAll),
                        &[
                            "ostation", "tar", "step", "stp", "sat", "stl", "obj", "gltf", "glb",
                        ],
                    )
                    .add_filter(te(E::FilterStation), &["ostation"])
                    .add_filter(te(E::FilterBackup), &["tar"])
                    .add_filter(te(E::FilterParts), &PART_EXTENSIONS)
                    .pick_file();
                if let Some(path) = picked {
                    self.open_any(&path);
                }
            }
            Command::OpenBackupFolder => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(te(E::DialogOpenBackup))
                    .pick_folder()
                {
                    self.open_any(&path);
                }
            }
            Command::OpenPath => self.open_path_window = true,
            Command::OpenSample => self.open_sample_cell(),
            Command::ImportPart => {
                if let Some(paths) = rfd::FileDialog::new()
                    .set_title(te(E::DialogImport))
                    .add_filter(te(E::FilterParts), &PART_EXTENSIONS)
                    .pick_files()
                {
                    for p in paths {
                        self.import_file(&p);
                    }
                }
            }
            Command::ExportGeometry => self.export_geometry_dialog(),
            Command::AddStepPlate => {
                let result = self.state().add_demo_step_plate();
                self.report_import("PlasmaPlate", result);
            }
            Command::Save => {
                // Saving the station (`.ostation`) is always separate from
                // exporting the robot's program / controller backup (`.tar`).
                if self.automation.state.station_path.is_some() {
                    self.save_station();
                } else {
                    self.run_command(ctx, Command::SaveAs);
                }
            }
            Command::SaveAs => {
                let suggested = self
                    .automation
                    .state
                    .station_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .or_else(|| {
                        self.automation
                            .state
                            .station_name
                            .as_ref()
                            .map(|n| format!("{n}.ostation"))
                    })
                    .or_else(|| {
                        self.automation
                            .state
                            .cell
                            .as_ref()
                            .and_then(|c| c.origin.file_stem())
                            .map(|s| format!("{}.ostation", s.to_string_lossy()))
                    })
                    .unwrap_or_else(|| "station.ostation".to_owned());
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(te(E::DialogSaveStation))
                    .add_filter(te(E::FilterStation), &["ostation"])
                    .set_file_name(suggested)
                    .save_file()
                {
                    self.automation.state.station_path = Some(with_extension(&path, "ostation"));
                    self.save_station();
                }
            }
            Command::ExportPackage => {
                // A station and an opened backup alike (export.package).
                if let Some(dir) = rfd::FileDialog::new()
                    .set_title(te(E::DialogPackage))
                    .pick_folder()
                {
                    self.export_package_to(&dir);
                }
            }
            Command::WriteBackup => {
                if cell_mode {
                    self.cell_ui.tab = super::cell::CellTab::Export;
                    self.show_properties = true;
                    self.status = te(E::StatusWriteBackupHint).to_owned();
                }
            }
            Command::CloseBackup => {
                if cell_mode {
                    self.close_cell();
                    self.focus = Focus::None;
                }
            }
            Command::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Command::Undo => self.undo_redo(true),
            Command::Redo => self.undo_redo(false),
            Command::Delete => self.delete_focus(),
            Command::Rename => self.ask_rename_focus(),
            Command::Measure => self.toggle_measure(),
            Command::Copy => self.copy_selection(ctx, false),
            Command::Cut => self.copy_selection(ctx, true),
            Command::Paste => self.paste_command(),
            Command::Duplicate => self.duplicate_selection(),
            Command::SelectAll => self.select_all_moves(),
            Command::Escape => {
                if self.marquee.take().is_some() {
                    self.status = te(E::StatusDragCancelled).to_owned();
                } else if self.automation.state.transforming() {
                    self.automation.state.cancel_transform();
                    self.status = te(E::StatusDragCancelled).to_owned();
                } else if let Some(p) = self.plate.as_mut().filter(|p| p.picking) {
                    p.picking = false;
                    self.status = tw(W::AlignPickCancelled).to_owned();
                } else if let Some(a) = self
                    .align
                    .as_mut()
                    .filter(|a| a.pick != super::align::AlignPick::Off)
                {
                    a.pick = super::align::AlignPick::Off;
                    self.status = tw(W::AlignPickCancelled).to_owned();
                } else if self.measure.is_some() {
                    self.toggle_measure();
                } else if self.work.geometry.place != super::shapes::PlacePick::Off {
                    self.work.geometry.place = super::shapes::PlacePick::Off;
                    self.status = tw(W::PlaceCancelled).to_owned();
                } else if self.tool == Tool::Edges && !self.work.edges.is_empty() {
                    self.work.edges.clear();
                    self.status = tw(W::PicksCleared).to_owned();
                } else if matches!(self.tool, Tool::Place | Tool::Edges | Tool::BoxSelect) {
                    self.set_tool(Tool::Select);
                } else {
                    self.clear_all_selection();
                    self.status = tr(Text::StatusNothingSelected).to_owned();
                }
            }
            Command::Tool(t) => self.set_tool(t),
            Command::CycleSelectFilter => {
                let next = self.automation.state.selection_filter.next();
                self.automation.state.selection_filter = next;
                self.hover = None;
                self.hover_at = None;
                self.status = fill(
                    tw(W::StatusSelectFilter),
                    &[&super::selectview::filter_label(next)],
                );
            }
            Command::ToggleSpace => {
                self.space = match self.space {
                    Space::World => Space::Local,
                    Space::Local => Space::World,
                };
            }
            Command::ToggleSnap => self.snap_on = !self.snap_on,
            Command::FitAll => self.fitted = false,
            Command::FitSelected => self.fit_focus(),
            Command::View(v) => self.state().camera.set_preset(v),
            Command::ToggleProjection => {
                let cam = &mut self.automation.state.camera;
                cam.orthographic = !cam.orthographic;
                self.status = tw(if cam.orthographic {
                    W::StatusOrthographic
                } else {
                    W::StatusPerspective
                })
                .to_owned();
            }
            Command::AutoConfigure => {
                if !cell_mode {
                    // A station's configurations come from the reach
                    // check (its suggestions apply with one click).
                    self.reach_check_now();
                } else if self.cell_ui.request_auto_conf() {
                    self.show_properties = true;
                    self.focus = Focus::Cell;
                } else {
                    self.status = tc(C::AutoNeedsRoutine).to_owned();
                }
            }
            Command::Simulate => {
                if cell_mode {
                    self.start_cell_run();
                } else {
                    self.run_simulation();
                }
            }
            // Through the engine: `playback.play` / `playback.pause` /
            // `playback.rewind` (the shortcut ids stay `sim.play` and
            // `sim.rewind`, which users may have rebound).
            Command::PlayPause => self.toggle_play(),
            Command::Rewind => self.rewind_playback(),
            Command::Shortcuts => self.show_shortcuts = !self.show_shortcuts,
            Command::About => self.show_about = true,
            // Both through the engine (`diagnostics.save`, `log.folder`).
            Command::SaveDiagnostics => {
                let name = format!(
                    "openstation-diagnostics-{}.txt",
                    crate::diag::file_stamp(crate::diag::now_ms())
                );
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(tw(W::DialogSaveDiagnostics))
                    .add_filter(tw(W::FilterText), &["txt"])
                    .set_file_name(name)
                    .save_file()
                {
                    self.run_calls(vec![
                        crate::api::Call::new("diagnostics.save")
                            .with("path", with_extension(&path, "txt").display()),
                    ]);
                }
            }
            Command::OpenLogFolder => {
                self.run_calls(vec![crate::api::Call::new("log.folder")]);
            }
            Command::Preferences => self.show_preferences = !self.show_preferences,
            Command::CycleTheme => self.cycle_theme(ctx),
            Command::ToggleBrowser => self.show_browser = !self.show_browser,
            Command::ToggleProperties => self.show_properties = !self.show_properties,
            // Every selected part, through the engine (`object.hide`,
            // `object.show`): one undo step each.
            Command::Hide => {
                let ids = match self.focus {
                    Focus::Object(id) => self.display_subjects(id),
                    Focus::Multi => self.automation.state.selection.objects.clone(),
                    _ => Vec::new(),
                };
                self.hide_parts(&ids);
            }
            Command::ShowAll => self.show_everything(),
            Command::CreateTarget => self.open_create_target(),
            Command::WorkObject3 => self.open_frame3(),
            Command::Optimize => {
                self.show_properties = true;
                if cell_mode {
                    self.cell_ui.tab = super::cell::CellTab::Optimize;
                } else {
                    self.station_tab = StationTab::Program;
                    self.program_tab = super::ProgramTab::Optimize;
                }
            }
            Command::RepeatPath => self.open_pattern(),
            Command::SyncRapid => {
                if cell_mode {
                    self.status = tw(W::SyncStationOnly).to_owned();
                } else {
                    self.sync_to_rapid_asked();
                    self.station_tab = StationTab::Program;
                    self.program_tab = super::ProgramTab::Rapid;
                    self.show_properties = true;
                }
            }
            Command::SyncStation => self.sync_station_from_code(),
            Command::AlignFrame => {
                self.align = None;
                self.open_move_tab(super::movewin::MoveTab::Align);
            }
            Command::MoveWindow => self.open_move_window(),
            Command::ToggleAssistant => self.toggle_assistant(),
            Command::ToggleConsole => {
                if self.console.open {
                    self.console.open = false;
                } else {
                    self.console.show();
                }
            }
            Command::ProgramPlate => self.open_plate(),
            Command::ExportBackup => {
                if cell_mode {
                    self.run_command(ctx, Command::WriteBackup);
                } else {
                    self.open_export_backup();
                }
            }
            Command::NewPath
            | Command::TeachL
            | Command::TeachJ
            | Command::NextMove
            | Command::PrevMove
            | Command::MoveUp
            | Command::MoveDown
            | Command::ReversePath
            | Command::RobotToTarget
            | Command::SimulatePath => {
                let done = if cell_mode {
                    self.cell_path_command(cmd)
                } else {
                    self.station_path_command(cmd)
                };
                if let Err(e) = done {
                    self.status = e;
                }
                if matches!(cmd, Command::NewPath | Command::TeachL | Command::TeachJ) {
                    self.show_properties = true;
                }
            }
        }
    }

    /// File ▸ Export geometry: the selected part (or every visible part) as
    /// STL or OBJ, where a Save dialog says.
    fn export_geometry_dialog(&mut self) {
        let ids: Vec<station_model::scene::ObjectId> = match self.focus {
            Focus::Object(id) => vec![id],
            _ => Vec::new(),
        };
        let name = ids
            .first()
            .and_then(|id| self.automation.state.station.object(*id))
            .map_or_else(|| "station".to_owned(), |o| o.name.clone());
        let Some(path) = rfd::FileDialog::new()
            .set_title(tw(W::DialogExportGeometry))
            .add_filter(tw(W::FilterStl), &["stl"])
            .add_filter(tw(W::FilterObj), &["obj"])
            .set_file_name(format!("{name}.stl"))
            .save_file()
        else {
            return;
        };
        let path = if path.extension().is_some() {
            path
        } else {
            path.with_extension("stl")
        };
        self.status = match self.automation.state.export_geometry(&ids, &path) {
            Ok(x) => fill(
                tw(W::StatusGeometryExported),
                &[&x.parts, &x.triangles, &path.display()],
            ),
            Err(e) => e,
        };
    }

    /// Open whatever a path names: a backup (folder or `.tar`), a station
    /// file, or a part to import. False when it failed at once (the status
    /// bar says why); waiting for the unsaved-work question, or a read
    /// started in the background, is true.
    pub(super) fn open_any(&mut self, path: &Path) -> bool {
        let replaces = crate::state::is_backup_path(path)
            || path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("ostation"));
        if replaces && self.ask_first(super::guard::Pending::Open(path.to_path_buf())) {
            return true;
        }
        let opened = if crate::state::is_backup_path(path) {
            self.cell_ui.open_path = path.display().to_string();
            self.open_backup(path)
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("ostation"))
        {
            self.load_station_file(path)
        } else {
            self.import_file(path)
        };
        self.focus = Focus::None;
        if self.automation.state.selection.is_multi() {
            // Several things selected (the parts of an assembly an import
            // added): the multi-selection keeps the focus.
            self.apply_selection_sync();
        } else if let Some(id) = self.automation.state.selected {
            self.focus = Focus::Object(id);
        }
        opened
    }

    pub(super) fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        self.automation.state.tool = if tool == Tool::Place {
            crate::state::ClickTool::PlaceTarget
        } else {
            crate::state::ClickTool::Select
        };
        if tool == Tool::Edges {
            self.automation.state.ensure_edge_curves();
            self.show_edges_panel();
            self.status = tw(W::ToolEdgesHint).to_owned();
        }
        self.explain_gizmo();
    }

    /// Say why no gizmo shows when a transform tool is on: nothing
    /// selected, or the selection cannot be dragged that way.
    pub(super) fn explain_gizmo(&mut self) {
        let Some(mode) = self.tool.gizmo_mode() else {
            return;
        };
        match self.gizmo_subject() {
            None => self.status = te(E::ToolNeedsFocus).to_owned(),
            Some(s) => {
                if let Some(why) = self.automation.state.transform_refusal(s, mode) {
                    self.status = why;
                }
            }
        }
    }

    /// Undo (or redo) the last change, whichever part of the app made it.
    pub(super) fn undo_redo(&mut self, undo: bool) {
        if self.automation.state.transforming() {
            self.automation.state.cancel_transform();
        }
        let state = &mut self.automation.state;
        let result = if undo { state.undo() } else { state.redo() };
        self.status = match result {
            Ok(label) => fill(
                te(if undo { E::StatusUndid } else { E::StatusRedid }),
                &[&label],
            ),
            Err(e) => e,
        };
        self.after_change();
    }

    /// Bring the views up to date after the station or program changed
    /// under them (undo, redo, delete, a drag).
    pub(super) fn after_change(&mut self) {
        let state = &self.automation.state;
        if let Some(cell) = state.cell.as_ref() {
            self.cell_ui.after_edit(&cell.build);
            self.check_reach();
        } else {
            // A target may have moved: the old trace no longer matches
            // (what it drew stays when traces are kept until cleared).
            self.drop_active_run();
        }
        if let Focus::Object(id) = self.focus
            && self.automation.state.station.object(id).is_none()
        {
            self.set_focus(Focus::None);
        }
        if let Focus::Target(id) = self.focus
            && self
                .automation
                .state
                .station
                .target_world_pose(id)
                .is_none()
        {
            self.set_focus(Focus::None);
        }
        let mut sel = std::mem::take(&mut self.automation.state.selection);
        sel.validate(&self.automation.state);
        self.automation.state.selection = sel;
        if self.focus == Focus::Multi && self.automation.state.selection.is_empty() {
            self.focus = Focus::None;
        }
    }

    /// Once per frame: keep the undo history in step with the backup's own,
    /// follow a pick made in the backup's tree or tabs, and close the
    /// running merge of number edits when the mouse button comes up.
    pub(super) fn track_focus(&mut self, ctx: &egui::Context) {
        let state = &mut self.automation.state;
        state.journal.sync_cell(state.cell.as_ref());
        let pick = self.cell_ui.pick_key();
        if pick != self.last_cell_pick {
            self.last_cell_pick = pick;
            if pick != (None, None) {
                self.focus = Focus::Cell;
                state.selected = None;
            } else if self.focus == Focus::Cell {
                self.focus = Focus::None;
            }
        }
        if ctx.input(|i| i.pointer.primary_released()) {
            state.journal.seal();
        }
    }

    /// Delete what has the focus (single item or multi-selection): each
    /// kind in one edit through the engine (a backup's in the background);
    /// paths and used targets ask what goes with them first.
    fn delete_focus(&mut self) {
        let state = &self.automation.state;
        let target_names = |sel: &crate::selection::SelectionSet| -> Vec<String> {
            let mut out: Vec<String> = sel
                .targets
                .iter()
                .filter_map(|id| {
                    state
                        .station
                        .targets()
                        .iter()
                        .find(|t| t.id == *id)
                        .map(|t| t.name.clone())
                })
                .collect();
            if let Some(cell) = state.cell.as_ref() {
                out.extend(
                    sel.cell_targets
                        .iter()
                        .filter_map(|t| cell.build.targets.get(*t).map(|x| x.name.clone())),
                );
            }
            out
        };
        let path_names = |sel: &crate::selection::SelectionSet| -> Vec<String> {
            let mut out: Vec<String> = sel
                .paths
                .iter()
                .filter_map(|i| state.program.paths.get(*i).map(|p| p.name.clone()))
                .collect();
            if let Some(cell) = state.cell.as_ref() {
                out.extend(
                    sel.cell_routines
                        .iter()
                        .filter_map(|r| cell.build.routines.get(*r).map(|x| x.name.clone())),
                );
            }
            out
        };
        if self.focus == Focus::Multi {
            let sel = state.selection.clone();
            let targets = target_names(&sel);
            let paths = path_names(&sel);
            let objects: Vec<String> = sel
                .objects
                .iter()
                .filter_map(|o| state.station.object(*o).map(|x| x.name.clone()))
                .collect();
            let mut calls = Vec::new();
            // Moves first: they are named by position, before anything
            // shifts them.
            if !sel.cell_moves.is_empty() || !sel.path_moves.is_empty() {
                calls.push(crate::api::Call::new("moves.delete").with("moves", "@sel"));
            }
            if !objects.is_empty() {
                calls.push(
                    crate::api::Call::new("object.delete").with("objects", objects.join(",")),
                );
            }
            self.clear_all_selection();
            if !calls.is_empty() {
                self.run_calls(calls);
            }
            // Targets and paths ask what goes with them.
            if !paths.is_empty() {
                self.ask_delete_paths(paths);
            }
            if !targets.is_empty() && self.delete_ask.is_none() {
                self.ask_delete_targets(targets);
            }
            self.after_change();
            return;
        }
        let state = &mut self.automation.state;
        let result = match self.focus {
            Focus::Object(id) => state.delete_object(id),
            Focus::Target(id) => {
                let name = state
                    .station
                    .targets()
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.name.clone());
                if let Some(n) = name {
                    self.ask_delete_targets(vec![n]);
                }
                return;
            }
            Focus::Cell => {
                if let Some(mv) = self.cell_ui.selected_move() {
                    self.apply_path_op(super::cell::PathOp::Delete(vec![mv]));
                    return;
                }
                let cell = state.cell.as_ref();
                let target = self
                    .cell_ui
                    .selected_target()
                    .and_then(|t| cell?.build.targets.get(t).map(|x| x.name.clone()));
                let routine = self
                    .cell_ui
                    .selected_routine_index()
                    .and_then(|r| cell?.build.routines.get(r).map(|x| x.name.clone()));
                if let Some(t) = target {
                    self.ask_delete_targets(vec![t]);
                    return;
                }
                if let Some(r) = routine {
                    self.ask_delete_paths(vec![r]);
                    return;
                }
                Err(te(E::DeleteCellHint).to_owned())
            }
            Focus::None | Focus::Multi => Err(te(E::DeleteNothing).to_owned()),
        };
        self.status = match result {
            Ok(name) => fill(te(E::StatusDeleted), &[&name]),
            Err(e) => fill(te(E::StatusDeleteRefused), &[&e]),
        };
        self.after_change();
    }
    /// Frame what has the focus (or everything).
    fn fit_focus(&mut self) {
        match self.focus {
            Focus::Object(id) => {
                self.automation.state.selected = Some(id);
                self.fit_selection = true;
            }
            Focus::Multi => {
                if self.automation.state.multi_selection_bounds().is_some() {
                    self.fit_selection = true;
                } else {
                    self.fitted = false;
                }
            }
            _ => {
                let at = self
                    .gizmo_subject()
                    .and_then(|s| self.automation.state.subject_world(s));
                match at {
                    Some(p) => {
                        let cam = &mut self.automation.state.camera;
                        cam.target = p.translation;
                        let d = cam.distance();
                        cam.zoom((1500.0 / d).clamp(1e-3, 1.0));
                    }
                    None => self.fitted = false,
                }
            }
        }
    }

    /// Write the transfer package into `dir`, in a folder named after the
    /// module, through the engine (`export.package`); its sentence goes to
    /// the status bar.
    fn export_package_to(&mut self, dir: &Path) {
        let dest = dir.join(crate::archive::package_folder_name(&self.automation.state));
        self.run_calls(vec![
            crate::api::Call::new("export.package").with("path", dest.display()),
        ]);
    }

    /// Keyboard shortcuts, unless a text field has the keyboard.
    pub(super) fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        // A text field has the keyboard, or the shortcuts window waits
        // for the keys of a command.
        if ctx.egui_wants_keyboard_input() || self.capturing.is_some() {
            return;
        }
        // The Measure tool's own keys go first while it is open.
        self.measure_keys(ctx);
        let keymap = super::keys::active(ctx);
        let mut fired = Vec::new();
        ctx.input_mut(|i| {
            for (cmd, k) in keymap.iter() {
                if i.consume_shortcut(k) {
                    fired.push(*cmd);
                }
            }
        });
        for cmd in fired {
            self.run_command(ctx, cmd);
        }
    }

    // ---- Menu bar ---------------------------------------------------------

    #[allow(clippy::too_many_lines)]
    pub(super) fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut cmd: Option<Command> = None;
        let cell_mode = self.automation.state.cell.is_some();
        let item =
            |ui: &mut egui::Ui, cmd: &mut Option<Command>, c: Command, label: &str, on: bool| {
                let mut b = egui::Button::new(label);
                if let Some(s) = shortcut_text(ui.ctx(), c) {
                    b = b.shortcut_text(s);
                }
                if ui.add_enabled(on, b).clicked() {
                    *cmd = Some(c);
                }
            };
        let mut ribbon_change: Option<super::ribbon::RibbonTab> = None;
        let mut open_recent: Option<usize> = None;
        let mut clear_recent = false;
        let mut global_display: Option<Option<station_model::scene::DisplayMode>> = None;
        let mut recent_rect = None;
        let mut file_rect = None;
        egui::MenuBar::new().ui(ui, |ui| {
            let file = ui.menu_button(te(E::MenuFile), |ui| {
                item(
                    ui,
                    &mut cmd,
                    Command::NewStation,
                    tw(W::MenuNewStation),
                    true,
                );
                item(ui, &mut cmd, Command::Open, te(E::MenuOpen), true);
                let recent = ui.menu_button(te(E::MenuRecent), |ui| {
                    let paths = self.automation.recent.paths();
                    if paths.is_empty() {
                        ui.add_enabled(false, egui::Button::new(te(E::RecentEmpty)));
                    }
                    for (i, p) in paths.iter().enumerate() {
                        let name = p.file_name().map_or_else(
                            || p.display().to_string(),
                            |n| n.to_string_lossy().into_owned(),
                        );
                        // Numbered as recent.list numbers them.
                        if ui
                            .button(format!("{}  {name}", i + 1))
                            .on_hover_text(p.display().to_string())
                            .clicked()
                        {
                            open_recent = Some(i + 1);
                        }
                    }
                    ui.separator();
                    if ui
                        .add_enabled(!paths.is_empty(), egui::Button::new(te(E::RecentClear)))
                        .clicked()
                    {
                        clear_recent = true;
                    }
                });
                recent_rect = Some(recent.response.rect);
                item(
                    ui,
                    &mut cmd,
                    Command::OpenBackupFolder,
                    te(E::MenuOpenBackup),
                    true,
                );
                item(ui, &mut cmd, Command::OpenPath, te(E::MenuOpenPath), true);
                item(ui, &mut cmd, Command::OpenSample, tc(C::OpenSample), true);
                ui.separator();
                item(ui, &mut cmd, Command::ImportPart, te(E::MenuImport), true);
                item(
                    ui,
                    &mut cmd,
                    Command::ExportGeometry,
                    tw(W::MenuExportGeometry),
                    true,
                );
                item(
                    ui,
                    &mut cmd,
                    Command::AddStepPlate,
                    tr(Text::DemoStepPlate),
                    true,
                );
                ui.separator();
                // Station file (.ostation): always available, separate from the
                // robot's program / controller backup (.tar).
                item(ui, &mut cmd, Command::Save, tr(Text::SaveStation), true);
                item(ui, &mut cmd, Command::SaveAs, te(E::MenuSaveAs), true);
                ui.separator();
                if cell_mode {
                    item(
                        ui,
                        &mut cmd,
                        Command::WriteBackup,
                        te(E::MenuWriteBackup),
                        true,
                    );
                    // The same entry as for a station (export.package).
                    item(
                        ui,
                        &mut cmd,
                        Command::ExportPackage,
                        te(E::MenuPackage),
                        true,
                    );
                    item(ui, &mut cmd, Command::CloseBackup, tc(C::CloseCell), true);
                } else {
                    item(ui, &mut cmd, Command::ExportBackup, tw(W::ExportMenu), true);
                    item(
                        ui,
                        &mut cmd,
                        Command::ExportPackage,
                        te(E::MenuPackage),
                        true,
                    );
                }
                ui.separator();
                item(
                    ui,
                    &mut cmd,
                    Command::Preferences,
                    tw(W::MenuPreferences),
                    true,
                );
                item(ui, &mut cmd, Command::Shortcuts, te(E::MenuShortcuts), true);
                item(ui, &mut cmd, Command::About, te(E::MenuAbout), true);
                // Help for support: the bundle and the log folder.
                item(
                    ui,
                    &mut cmd,
                    Command::SaveDiagnostics,
                    tw(W::MenuSaveDiagnostics),
                    true,
                );
                item(
                    ui,
                    &mut cmd,
                    Command::OpenLogFolder,
                    tw(W::MenuOpenLogFolder),
                    true,
                );
                ui.separator();
                item(ui, &mut cmd, Command::Quit, te(E::MenuQuit), true);
            });
            file_rect = Some(file.response.rect);
            let can_copy = self.can_copy();
            let can_paste = self.automation.clip.is_some() || crate::osclip::AVAILABLE;
            let (undo_n, redo_n) = {
                let j = &self.automation.state.journal;
                (j.undo_len(), j.redo_len())
            };
            ui.menu_button(te(E::MenuEdit), |ui| {
                item(ui, &mut cmd, Command::Undo, te(E::MenuUndo), undo_n > 0);
                item(ui, &mut cmd, Command::Redo, te(E::MenuRedo), redo_n > 0);
                ui.separator();
                item(ui, &mut cmd, Command::Cut, tw(W::MenuCut), can_copy);
                item(ui, &mut cmd, Command::Copy, tw(W::MenuCopy), can_copy);
                item(ui, &mut cmd, Command::Paste, tw(W::MenuPaste), can_paste);
                item(
                    ui,
                    &mut cmd,
                    Command::Duplicate,
                    tw(W::MenuDuplicate),
                    can_copy,
                );
                item(ui, &mut cmd, Command::Delete, te(E::MenuDelete), true);
                item(ui, &mut cmd, Command::Rename, tw(W::RenameMenu), true);
                ui.separator();
                item(ui, &mut cmd, Command::MoveWindow, tw(W::MoveWinOpen), true);
                item(ui, &mut cmd, Command::AlignFrame, tw(W::MenuAlign), true);
                ui.separator();
                item(ui, &mut cmd, Command::SelectAll, tw(W::MenuSelectAll), true);
                item(
                    ui,
                    &mut cmd,
                    Command::Tool(Tool::BoxSelect),
                    tw(W::ToolBoxSelect),
                    true,
                );
                ui.menu_button(tw(W::SelectModeLabel), |ui| {
                    let now = self.automation.state.selection_filter;
                    for f in crate::selection::SelectionFilter::ALL {
                        if ui
                            .radio(now == f, super::selectview::filter_label(f))
                            .clicked()
                        {
                            self.automation.state.selection_filter = f;
                            self.hover = None;
                            self.hover_at = None;
                            self.status = fill(
                                tw(W::StatusSelectFilter),
                                &[&super::selectview::filter_label(f)],
                            );
                        }
                    }
                });
                ui.separator();
                item(
                    ui,
                    &mut cmd,
                    Command::Preferences,
                    tw(W::MenuPreferences),
                    true,
                );
            });
            // View: the display mode every part is drawn in (the ribbon's
            // View tab has the same list).
            ui.menu_button(te(E::MenuView), |ui| {
                if let Some(mode) = self.display_modes_list(ui) {
                    global_display = Some(mode);
                }
            });
            // Quick access: save, undo, redo.
            ui.add_space(6.0);
            let j = &self.automation.state.journal;
            let (can_undo, can_redo) = (j.undo_len() > 0, j.redo_len() > 0);
            let undo_tip = j.undo_label().map_or_else(
                || te(E::MenuUndo).to_owned(),
                |l| format!("{} {l}", te(E::MenuUndo)),
            );
            let redo_tip = j.redo_label().map_or_else(
                || te(E::MenuRedo).to_owned(),
                |l| format!("{} {l}", te(E::MenuRedo)),
            );
            let tip_of = |c: Command, t: &str| match shortcut_text(&ctx, c) {
                Some(s) => format!("{t}  ({s})"),
                None => t.to_owned(),
            };
            if super::ribbon::icon_button(
                ui,
                super::icons::Icon::Save,
                &tip_of(Command::Save, tr(Text::SaveStation)),
                true,
            ) {
                cmd = Some(Command::Save);
            }
            if super::ribbon::icon_button(
                ui,
                super::icons::Icon::Undo,
                &tip_of(Command::Undo, &undo_tip),
                can_undo,
            ) {
                cmd = Some(Command::Undo);
            }
            if super::ribbon::icon_button(
                ui,
                super::icons::Icon::Redo,
                &tip_of(Command::Redo, &redo_tip),
                can_redo,
            ) {
                cmd = Some(Command::Redo);
            }
            ui.add_space(10.0);
            // The ribbon's tabs.
            let mut tab = self.ribbon;
            for t in super::ribbon::RibbonTab::ALL {
                let on = t == tab;
                let text = egui::RichText::new(t.label()).size(14.0);
                let text = if on { text.strong() } else { text };
                let r = ui.add(
                    egui::Button::new(text)
                        .fill(if on {
                            ui.visuals().window_fill
                        } else {
                            egui::Color32::TRANSPARENT
                        })
                        .stroke(egui::Stroke::NONE),
                );
                if on {
                    let rr = r.rect;
                    ui.painter().line_segment(
                        [
                            egui::pos2(rr.left() + 6.0, rr.bottom() + 1.0),
                            egui::pos2(rr.right() - 6.0, rr.bottom() + 1.0),
                        ],
                        egui::Stroke::new(2.5, ui.visuals().hyperlink_color),
                    );
                }
                if r.clicked() {
                    tab = t;
                }
            }
            if tab != self.ribbon {
                ribbon_change = Some(tab);
            }
            // Right: the look, settings, then what is open.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if super::ribbon::icon_button(
                    ui,
                    super::icons::Icon::Gear,
                    &tip_of(Command::Preferences, tw(W::MenuPreferences)),
                    true,
                ) {
                    cmd = Some(Command::Preferences);
                }
                let theme_tip = fill(
                    tw(W::ThemeNow),
                    &[&super::keys::theme_label(self.settings.theme())],
                );
                if super::ribbon::icon_button(
                    ui,
                    super::icons::Icon::Theme,
                    &tip_of(Command::CycleTheme, &theme_tip),
                    true,
                ) {
                    cmd = Some(Command::CycleTheme);
                }
                ui.add_space(8.0);
                if let Some(cell) = &self.automation.state.cell {
                    let name = cell.origin.file_name().map_or_else(
                        || cell.origin.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    );
                    if cell.is_changed() {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            fill(
                                tw(W::BackupHeaderPrefix),
                                &[&fill(te(E::TitleEdited), &[&name, &cell.edits().len()])],
                            ),
                        );
                    } else {
                        ui.weak(fill(tw(W::BackupHeaderPrefix), &[&name]));
                    }
                    if let Some(p) = &self.automation.state.station_path {
                        let sname = p.file_name().map_or_else(
                            || p.display().to_string(),
                            |n| n.to_string_lossy().into_owned(),
                        );
                        ui.weak("·");
                        ui.weak(fill(tw(W::StationHeaderPrefix), &[&sname]));
                    }
                } else if let Some(p) = &self.automation.state.station_path {
                    ui.weak(p.file_name().map_or_else(
                        || p.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    ));
                } else if let Some(name) = &self.automation.state.station_name {
                    ui.weak(name);
                } else {
                    ui.weak(te(E::TitleDemo));
                }
            });
        });
        // Where the scripted pointer (`--demo-menu recent`) goes.
        if let Some(r) = file_rect {
            self.marks.insert(super::context::MARK_FILE, r);
        }
        if let Some(r) = recent_rect {
            self.marks.insert(super::context::MARK_RECENT, r);
        }
        if let Some(tab) = ribbon_change {
            self.set_ribbon(tab);
        }
        if let Some(c) = cmd {
            self.run_command(&ctx, c);
        }
        if let Some(mode) = global_display {
            self.set_global_display(mode);
        }
        // Open recent through the engine (`recent.open`, `recent.clear`):
        // a file that is gone leaves the list and the status bar says so.
        if let Some(n) = open_recent {
            let _ = self.run_call(&crate::api::Call::new("recent.open").with("n", n));
        }
        if clear_recent {
            let _ = self.run_call(&crate::api::Call::new("recent.clear"));
        }
    }

    /// Put a file that opened (or was saved) at the top of Open recent.
    pub(super) fn remember(&mut self, path: &Path) {
        let saved = self.automation.recent.add(path);
        self.note_recent(saved);
    }

    /// Say so in the status line when the list could not be saved.
    fn note_recent(&mut self, saved: Result<(), String>) {
        if let Err(e) = saved {
            self.status.push_str(&fill(te(E::RecentNotSaved), &[&e]));
        }
    }

    // ---- Toolbar ------------------------------------------------------------

    // ---- Status bar ---------------------------------------------------------

    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            // Right to left: the chips first, so the message takes what is
            // left and truncates.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.mcp_status(ui);
                let snap = if self.snap_on {
                    fill(
                        te(E::ChipSnap),
                        &[
                            &format!("{}", self.steps.move_mm),
                            &format!("{:.0}", self.steps.angle.to_degrees()),
                        ],
                    )
                } else {
                    te(E::ChipFree).to_owned()
                };
                ui.weak(snap);
                ui.separator();
                let space = match self.space {
                    Space::World => te(E::SpaceWorld),
                    Space::Local => te(E::SpaceLocal),
                };
                ui.weak(format!("{} · {space}", self.tool.label()));
                ui.separator();
                let filter_text = format!(
                    "{} {}",
                    tw(W::SelectModeLabel),
                    super::selectview::filter_label(self.automation.state.selection_filter)
                );
                if ui
                    .small_button(filter_text)
                    .on_hover_text(tw(W::SelectModeCycle))
                    .clicked()
                {
                    let next = self.automation.state.selection_filter.next();
                    self.automation.state.selection_filter = next;
                    self.hover = None;
                    self.hover_at = None;
                }
                ui.separator();
                let focus = if self.focus == Focus::Multi {
                    self.automation.state.selection.summary()
                } else {
                    match self.gizmo_subject() {
                        Some(s) => self.automation.state.subject_name(s),
                        None => te(E::ChipNoSelection).to_owned(),
                    }
                };
                ui.label(focus);
                ui.separator();
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    // Work in the background first: its bar and Cancel.
                    if self.tasks.any() {
                        self.tasks_status(ui);
                    }
                    ui.add(egui::Label::new(&self.status).truncate());
                });
            });
        });
    }

    // ---- Windows ------------------------------------------------------------

    pub(super) fn windows(&mut self, ctx: &egui::Context) {
        self.settings_windows(ctx);
        if self.show_about {
            let mut open = true;
            egui::Window::new(te(E::MenuAbout))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.heading(format!("OpenStation {}", env!("CARGO_PKG_VERSION")));
                    ui.label(te(E::AboutText));
                });
            self.show_about = open;
        }
        if self.open_path_window {
            let mut open = true;
            let mut go: Option<PathBuf> = None;
            egui::Window::new(te(E::MenuOpenPath))
                .open(&mut open)
                .collapsible(false)
                .default_width(460.0)
                .show(ctx, |ui| {
                    ui.label(te(E::OpenPathHint));
                    ui.horizontal(|ui| {
                        if super::kit::primary(ui, tw(W::BrowseFile), true).clicked()
                            && let Some(p) = rfd::FileDialog::new()
                                .set_title(te(E::DialogOpen))
                                .add_filter(
                                    te(E::FilterAll),
                                    &[
                                        "ostation", "tar", "step", "stp", "sat", "stl", "obj",
                                        "gltf", "glb",
                                    ],
                                )
                                .pick_file()
                        {
                            go = Some(p);
                        }
                        if ui.button(tw(W::BrowseFolder)).clicked()
                            && let Some(p) = rfd::FileDialog::new()
                                .set_title(te(E::DialogOpenBackup))
                                .pick_folder()
                        {
                            go = Some(p);
                        }
                    });
                    ui.label(egui::RichText::new(tw(W::OrPastePath)).small().weak());
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.cell_ui.open_path)
                            .hint_text(tc(C::OpenHint))
                            .desired_width(f32::INFINITY),
                    );
                    let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.button(tc(C::OpenButton)).clicked() || enter {
                        go = Some(PathBuf::from(
                            self.cell_ui.open_path.trim().trim_matches('"'),
                        ));
                    }
                });
            if let Some(path) = go {
                if path.exists() {
                    self.open_any(&path);
                    open = false;
                } else {
                    self.status = fill(te(E::StatusNoSuchPath), &[&path.display()]);
                }
            }
            self.open_path_window = open;
        }
    }

    /// A one-line hint at the bottom of the viewport: the tool and what the
    /// mouse does now.
    pub(super) fn tool_hint(&self, ui: &egui::Ui, rect: egui::Rect) {
        let text = if self.marquee.is_some() {
            tw(W::SelectBoxHint).to_owned()
        } else if self.automation.state.transforming() {
            te(E::HintDragging).to_owned()
        } else if matches!(self.tool, Tool::Select | Tool::BoxSelect)
            && self.settings.nav() != crate::settings::NavMode::Standard
        {
            // Another mouse mode: what its buttons do.
            format!(
                "{}: {}",
                self.tool.label(),
                super::navigation::mode_hint(self.settings.nav())
            )
        } else {
            format!("{}: {}", self.tool.label(), self.tool.hint())
        };
        let painter = ui.painter_at(rect);
        let galley = painter.layout_no_wrap(
            text,
            egui::FontId::proportional(13.0),
            egui::Color32::from_rgb(225, 228, 235),
        );
        let pos = egui::pos2(
            rect.center().x - galley.size().x / 2.0,
            rect.max.y - galley.size().y - 12.0,
        );
        let bg = egui::Rect::from_min_size(
            pos - egui::vec2(8.0, 4.0),
            galley.size() + egui::vec2(16.0, 8.0),
        );
        painter.rect_filled(
            bg,
            egui::CornerRadius::same(5),
            egui::Color32::from_black_alpha(150),
        );
        painter.galley(pos, galley, egui::Color32::WHITE);
    }
}

/// What a command is called in the shortcuts window.
pub(super) fn command_label(cmd: Command) -> String {
    match cmd {
        Command::NewStation => tw(W::MenuNewStation).to_owned(),
        Command::Open => te(E::MenuOpen).to_owned(),
        Command::OpenBackupFolder => te(E::MenuOpenBackup).to_owned(),
        Command::OpenPath => te(E::MenuOpenPath).to_owned(),
        Command::OpenSample => tc(C::OpenSample).to_owned(),
        Command::ImportPart => te(E::MenuImport).to_owned(),
        Command::ExportGeometry => tw(W::MenuExportGeometry).to_owned(),
        Command::AddStepPlate => tr(Text::DemoStepPlate).to_owned(),
        Command::Save => te(E::SaveShortcut).to_owned(),
        Command::SaveAs => te(E::MenuSaveAs).to_owned(),
        Command::ExportPackage => te(E::MenuPackage).to_owned(),
        Command::WriteBackup => te(E::MenuWriteBackup).to_owned(),
        Command::CloseBackup => tc(C::CloseCell).to_owned(),
        Command::Quit => te(E::MenuQuit).to_owned(),
        Command::Undo => te(E::MenuUndo).to_owned(),
        Command::Redo => te(E::MenuRedo).to_owned(),
        Command::Delete => te(E::MenuDelete).to_owned(),
        Command::Rename => tw(W::RenameMenu).to_owned(),
        Command::Measure => tw(W::MeasureTitle).to_owned(),
        Command::Copy => tw(W::MenuCopy).to_owned(),
        Command::Cut => tw(W::MenuCut).to_owned(),
        Command::Paste => tw(W::MenuPaste).to_owned(),
        Command::Duplicate => tw(W::MenuDuplicate).to_owned(),
        Command::SelectAll => tw(W::MenuSelectAll).to_owned(),
        Command::Escape => te(E::EscapeShortcut).to_owned(),
        Command::Tool(t) => fill(te(E::ToolShortcut), &[&t.label()]),
        Command::CycleSelectFilter => tw(W::SelectModeCycle).to_owned(),
        Command::ToggleSpace => te(E::SpaceHint).to_owned(),
        Command::ToggleSnap => te(E::SnapStepsHint).to_owned(),
        Command::FitAll => te(E::FitAllHint).to_owned(),
        Command::FitSelected => tr(Text::FitSelected).to_owned(),
        Command::View(v) => fill(te(E::ViewShortcut), &[&view_label(v)]),
        Command::ToggleProjection => tw(W::MenuProjection).to_owned(),
        Command::AutoConfigure => tc(C::MenuAutoConf).to_owned(),
        Command::Simulate => te(E::RunHint).to_owned(),
        Command::PlayPause => te(E::PlayShortcut).to_owned(),
        Command::Rewind => te(E::MenuRewind).to_owned(),
        Command::Shortcuts => te(E::MenuShortcuts).to_owned(),
        Command::About => te(E::MenuAbout).to_owned(),
        Command::Preferences => tw(W::MenuPreferences).to_owned(),
        Command::CycleTheme => tw(W::NextTheme).to_owned(),
        Command::Hide => te(E::CtxHide).to_owned(),
        Command::ShowAll => te(E::CtxShowAll).to_owned(),
        Command::ToggleBrowser => te(E::MenuShowBrowser).to_owned(),
        Command::ToggleProperties => te(E::MenuShowProperties).to_owned(),
        Command::NewPath => tw(W::NewPathMenu).to_owned(),
        Command::TeachL => tw(W::TeachL).to_owned(),
        Command::TeachJ => tw(W::TeachJ).to_owned(),
        Command::NextMove => tw(W::NextMove).to_owned(),
        Command::PrevMove => tw(W::PrevMove).to_owned(),
        Command::MoveUp => tw(W::RowUp).to_owned(),
        Command::MoveDown => tw(W::RowDown).to_owned(),
        Command::ReversePath => tw(W::ReversePath).to_owned(),
        Command::RobotToTarget => tw(W::RobotToTarget).to_owned(),
        Command::SimulatePath => tw(W::SimulatePath).to_owned(),
        Command::CreateTarget => tw(W::CreateTargetMenu).to_owned(),
        Command::WorkObject3 => tw(W::Frame3Menu).to_owned(),
        Command::Optimize => tw(W::OptMenu).to_owned(),
        Command::RepeatPath => tw(W::PatternMenu).to_owned(),
        Command::SyncRapid => tw(W::SyncToRapid).to_owned(),
        Command::SyncStation => tw(W::SyncToStation).to_owned(),
        Command::ExportBackup => tw(W::ExportMenu).to_owned(),
        Command::AlignFrame => tw(W::MenuAlign).to_owned(),
        Command::ProgramPlate => tw(W::MenuPlate).to_owned(),
        Command::MoveWindow => tw(W::MoveWinOpen).to_owned(),
        Command::ToggleConsole => tw(W::ConsoleToggle).to_owned(),
        Command::ToggleAssistant => tw(W::AssistToggle).to_owned(),
        Command::SaveDiagnostics => tw(W::MenuSaveDiagnostics).to_owned(),
        Command::OpenLogFolder => tw(W::MenuOpenLogFolder).to_owned(),
    }
}

/// Fill the `{}` slots of a template in order.
pub(super) fn fill(template: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = template.to_owned();
    for a in args {
        out = out.replacen("{}", &a.to_string(), 1);
    }
    out
}

/// `path` with `ext` unless it already ends in it.
fn with_extension(path: &Path, ext: &str) -> PathBuf {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
    {
        path.to_path_buf()
    } else {
        path.with_extension(ext)
    }
}
