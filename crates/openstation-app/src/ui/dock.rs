//! Dockable panel layout manager with independent OS windows for undocked
//! sections and fixed user-chosen dock widths that never drift when the main
//! window is resized.

use super::cell::CellTab;
use super::{BrowserTab, OpenStationApp, StationTab};
use crate::i18n::{EditText as E, Text, WorkText as W, te, tr, tw};
use eframe::egui;

/// Every dockable section of the OpenStation workbench.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum DockPanel {
    /// Paths, call tree, and targets browser.
    PathsTargets,
    /// Station objects, robot, parts, work objects, and targets browser.
    Station,
    /// Selected item / multi-selection inspector.
    Properties,
    /// Part creation, placement, and alignment.
    Geometry,
    /// Program paths, From edges, Optimize, RAPID, and Backup export.
    Program,
    /// Simulation run, trace, collisions, and I/O.
    Simulation,
    /// Robot joint jogging and tool setup.
    Robot,
    /// Virtual controller state and event log.
    Controller,
    /// The built-in AI assistant (M8).
    Assistant,
}

impl DockPanel {
    /// All panels in canonical tab order.
    pub const ALL: [Self; 9] = [
        Self::PathsTargets,
        Self::Station,
        Self::Properties,
        Self::Geometry,
        Self::Program,
        Self::Simulation,
        Self::Robot,
        Self::Controller,
        Self::Assistant,
    ];

    /// Display title for tabs and undocked window titles.
    pub fn title(self) -> &'static str {
        match self {
            Self::PathsTargets => tw(W::TabPathsTargets),
            Self::Station => te(E::TabStation),
            Self::Properties => te(E::TabProperties),
            Self::Geometry => tw(W::TabGeometry),
            Self::Program => tr(Text::PanelProgram),
            Self::Simulation => tw(W::TabSimulation),
            Self::Robot => tr(Text::PanelRobot),
            Self::Controller => tw(W::DockController),
            Self::Assistant => tw(W::TabAssistant),
        }
    }

    /// Default dock slot on startup / Reset layout.
    pub const fn default_slot(self) -> DockSlot {
        match self {
            Self::PathsTargets | Self::Station => DockSlot::Left,
            Self::Properties | Self::Geometry | Self::Program | Self::Simulation | Self::Robot => {
                DockSlot::Right
            }
            Self::Controller | Self::Assistant => DockSlot::Hidden,
        }
    }

    /// Home slot to re-dock into when an undocked window is closed.
    pub const fn home_slot(self) -> DockSlot {
        match self {
            Self::PathsTargets | Self::Station => DockSlot::Left,
            Self::Controller => DockSlot::Bottom,
            _ => DockSlot::Right,
        }
    }

    /// Default size when popped out into its own OS window.
    pub const fn window_size(self) -> [f32; 2] {
        match self {
            Self::PathsTargets | Self::Station => [320.0, 620.0],
            Self::Controller => [420.0, 520.0],
            Self::Assistant => [440.0, 720.0],
            _ => [400.0, 640.0],
        }
    }

    /// Stable viewport id for this panel's independent OS window.
    pub fn viewport_id(self) -> egui::ViewportId {
        let name = match self {
            Self::PathsTargets => "dock_win_paths_targets",
            Self::Station => "dock_win_station",
            Self::Properties => "dock_win_properties",
            Self::Geometry => "dock_win_geometry",
            Self::Program => "dock_win_program",
            Self::Simulation => "dock_win_simulation",
            Self::Robot => "dock_win_robot",
            Self::Controller => "dock_win_controller",
            Self::Assistant => "dock_win_assistant",
        };
        egui::ViewportId::from_hash_of(name)
    }

    /// Index in `DockState::slots`.
    const fn index(self) -> usize {
        match self {
            Self::PathsTargets => 0,
            Self::Station => 1,
            Self::Properties => 2,
            Self::Geometry => 3,
            Self::Program => 4,
            Self::Simulation => 5,
            Self::Robot => 6,
            Self::Controller => 7,
            Self::Assistant => 8,
        }
    }

    /// The panel scrolls inside itself (its input stays at the bottom).
    const fn own_scroll(self) -> bool {
        matches!(self, Self::Assistant)
    }
}

/// Where a dockable panel currently lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DockSlot {
    /// Docked in the left pane.
    Left,
    /// Docked in the right pane.
    Right,
    /// Docked in the bottom pane.
    Bottom,
    /// Undocked in its own independent OS window.
    Window,
    /// Closed / hidden (re-openable from View ▸ Panels or Ribbon).
    Hidden,
}

/// Minimum / maximum user-draggable sizes for docked panes.
const LEFT_MIN: f32 = 190.0;
const LEFT_MAX: f32 = 520.0;
const RIGHT_MIN: f32 = 240.0;
const RIGHT_MAX: f32 = 620.0;
const BOTTOM_MIN: f32 = 140.0;
const BOTTOM_MAX: f32 = 420.0;
/// Minimum central 3D viewport width kept clear on narrow windows.
const MIN_VIEWPORT_W: f32 = 240.0;
/// Width of the interactive resize splitter bar.
const SPLITTER_PX: f32 = 5.0;

/// Dock state owned by [`OpenStationApp`].
#[derive(Debug, Clone)]
pub(super) struct DockState {
    slots: [DockSlot; 9],
    /// The Assistant was picked last in its dock: it stays in front until
    /// another tab there, or a ribbon tab, is picked.
    pub assistant_front: bool,
    /// The tabs the ribbon and the commands set, as last seen (a change
    /// brings their panel in front of the Assistant).
    legacy_seen: Option<(BrowserTab, StationTab, CellTab, super::ribbon::RibbonTab)>,
    /// Active tab in the left dock.
    pub active_left: DockPanel,
    /// Active tab in the right dock.
    pub active_right: DockPanel,
    /// Active tab in the bottom dock.
    pub active_bottom: DockPanel,
    /// User-chosen left pane width (px); NEVER altered by main-window resize.
    pub left_width: f32,
    /// User-chosen right pane width (px); NEVER altered by main-window resize.
    pub right_width: f32,
    /// User-chosen bottom pane height (px); NEVER altered by main-window resize.
    pub bottom_height: f32,
}

impl Default for DockState {
    fn default() -> Self {
        let mut slots = [DockSlot::Hidden; 9];
        for p in DockPanel::ALL {
            slots[p.index()] = p.default_slot();
        }
        Self {
            slots,
            assistant_front: false,
            legacy_seen: None,
            active_left: DockPanel::PathsTargets,
            active_right: DockPanel::Properties,
            active_bottom: DockPanel::Controller,
            left_width: 280.0,
            right_width: 392.0,
            bottom_height: 210.0,
        }
    }
}

impl DockState {
    /// Current slot of `panel`.
    pub fn slot(&self, panel: DockPanel) -> DockSlot {
        self.slots[panel.index()]
    }

    /// Move `panel` to `slot` and make it active in that slot.
    pub fn set_slot(&mut self, panel: DockPanel, slot: DockSlot) {
        self.slots[panel.index()] = slot;
        match slot {
            DockSlot::Left => self.active_left = panel,
            DockSlot::Right => self.active_right = panel,
            DockSlot::Bottom => self.active_bottom = panel,
            DockSlot::Window | DockSlot::Hidden => {}
        }
    }

    /// Panels currently docked in `slot`, in canonical order.
    pub fn panels_in(&self, slot: DockSlot) -> Vec<DockPanel> {
        DockPanel::ALL
            .into_iter()
            .filter(|p| self.slot(*p) == slot)
            .collect()
    }

    /// Effective active panel for `slot`, falling back to the first panel in
    /// that slot if the stored active panel moved elsewhere.
    pub fn active_in(&self, slot: DockSlot) -> Option<DockPanel> {
        let list = self.panels_in(slot);
        if list.is_empty() {
            return None;
        }
        let pref = match slot {
            DockSlot::Left => self.active_left,
            DockSlot::Right => self.active_right,
            DockSlot::Bottom => self.active_bottom,
            DockSlot::Window | DockSlot::Hidden => return None,
        };
        if list.contains(&pref) {
            Some(pref)
        } else {
            list.first().copied()
        }
    }

    /// Reset all panels to their default docked positions and sizes.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Paint a crisp 12×12 "pop out to window" icon.
fn paint_undock_icon(painter: &egui::Painter, rect: egui::Rect, col: egui::Color32) {
    let c = rect.center();
    let box_r = egui::Rect::from_center_size(c + egui::vec2(-1.0, 1.0), egui::vec2(8.0, 8.0));
    painter.rect_stroke(
        box_r,
        1.5,
        egui::Stroke::new(1.1, col),
        egui::StrokeKind::Inside,
    );
    let a = egui::pos2(c.x, c.y);
    let b = egui::pos2(c.x + 4.5, c.y - 4.5);
    painter.line_segment([a, b], egui::Stroke::new(1.3, col));
    painter.line_segment([b, egui::pos2(b.x - 3.2, b.y)], egui::Stroke::new(1.2, col));
    painter.line_segment([b, egui::pos2(b.x, b.y + 3.2)], egui::Stroke::new(1.2, col));
}

/// Draw a sleek dock header bar with tab strip + Undock button + Dock menu (`...`).
/// Returns `(selected_panel, requested_move, reset_layout)`.
fn dock_header(
    ui: &mut egui::Ui,
    slot: DockSlot,
    panels: &[DockPanel],
    active: DockPanel,
) -> (DockPanel, Option<(DockPanel, DockSlot)>, bool) {
    let mut chosen = active;
    let mut move_req: Option<(DockPanel, DockSlot)> = None;
    let mut reset_req = false;

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let controls_w = 46.0;
        let tab_w = (ui.available_width() - controls_w).max(60.0);
        ui.allocate_ui_with_layout(
            egui::vec2(tab_w, 24.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                if panels.len() == 1 {
                    ui.label(egui::RichText::new(active.title()).strong());
                } else {
                    let opts: Vec<(DockPanel, &str)> =
                        panels.iter().map(|p| (*p, p.title())).collect();
                    super::kit::segmented(ui, &mut chosen, &opts);
                }
            },
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            // Dock position menu button ("...").
            ui.menu_button("...", |ui| {
                ui.label(egui::RichText::new(chosen.title()).small().weak());
                ui.separator();
                for (target, label) in [
                    (DockSlot::Left, tw(W::DockLeft)),
                    (DockSlot::Right, tw(W::DockRight)),
                    (DockSlot::Bottom, tw(W::DockBottom)),
                    (DockSlot::Window, tw(W::DockUndock)),
                ] {
                    if target != slot && ui.button(label).clicked() {
                        move_req = Some((chosen, target));
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button(tw(W::DockHide)).clicked() {
                    move_req = Some((chosen, DockSlot::Hidden));
                    ui.close();
                }
                if ui.button(tw(W::DockReset)).clicked() {
                    reset_req = true;
                    ui.close();
                }
            });
            // One-click Undock to independent OS window button.
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::click());
            if ui.is_rect_visible(rect) {
                let col = if resp.hovered() {
                    ui.painter()
                        .rect_filled(rect, 4.0, ui.visuals().widgets.hovered.weak_bg_fill);
                    ui.visuals().strong_text_color()
                } else {
                    ui.visuals().weak_text_color()
                };
                paint_undock_icon(ui.painter(), rect, col);
            }
            if resp.on_hover_text(tw(W::DockUndock)).clicked() {
                move_req = Some((chosen, DockSlot::Window));
            }
        });
    });
    ui.add_space(3.0);
    (chosen, move_req, reset_req)
}

impl OpenStationApp {
    /// Ensure `panel` is visible and focused (selecting it in its dock slot, or
    /// restoring it to its home slot if hidden).
    pub(super) fn focus_dock_panel(&mut self, panel: DockPanel) {
        let slot = self.dock.slot(panel);
        match slot {
            DockSlot::Left => {
                self.dock.active_left = panel;
                self.show_browser = true;
            }
            DockSlot::Right => {
                self.dock.active_right = panel;
                self.show_properties = true;
            }
            DockSlot::Bottom => {
                self.dock.active_bottom = panel;
            }
            DockSlot::Window => {}
            DockSlot::Hidden => {
                let home = panel.home_slot();
                self.dock.set_slot(panel, home);
                if home == DockSlot::Left {
                    self.show_browser = true;
                } else if home == DockSlot::Right {
                    self.show_properties = true;
                }
            }
        }
        self.sync_panel_selection(panel);
    }

    /// Synchronize legacy tab enums when the user selects a dock panel so
    /// keyboard shortcuts, ribbon tabs, and backup sub-tabs stay aligned.
    pub(super) fn sync_panel_selection(&mut self, panel: DockPanel) {
        if panel == DockPanel::Assistant {
            self.dock.assistant_front = true;
        } else if self.dock.slot(panel) == self.dock.slot(DockPanel::Assistant) {
            self.dock.assistant_front = false;
        }
        match panel {
            DockPanel::PathsTargets => self.browser_tab = BrowserTab::Program,
            DockPanel::Station => self.browser_tab = BrowserTab::Station,
            DockPanel::Properties => {
                self.station_tab = StationTab::Properties;
                self.cell_ui.tab = CellTab::Edit;
            }
            DockPanel::Geometry => {
                self.station_tab = StationTab::Geometry;
                self.cell_ui.tab = CellTab::Geometry;
            }
            DockPanel::Program => {
                self.station_tab = StationTab::Program;
                if !matches!(
                    self.cell_ui.tab,
                    CellTab::Path
                        | CellTab::Edges
                        | CellTab::Optimize
                        | CellTab::Text
                        | CellTab::Export
                ) {
                    self.cell_ui.tab = CellTab::Path;
                }
            }
            DockPanel::Simulation => {
                self.station_tab = StationTab::Simulation;
                if !matches!(self.cell_ui.tab, CellTab::Run | CellTab::Io) {
                    self.cell_ui.tab = CellTab::Run;
                }
            }
            DockPanel::Robot => {
                self.station_tab = StationTab::Robot;
                self.cell_ui.tab = CellTab::Robot;
            }
            DockPanel::Controller | DockPanel::Assistant => {}
        }
    }

    /// Sync dock active tabs from any legacy mutations of `browser_tab`,
    /// `station_tab`, or `cell_ui.tab` (e.g. ribbon tab switches, CLI `--tab`,
    /// or `--demo-work`).
    fn pull_legacy_tabs_into_dock(&mut self) {
        let seen = Some((
            self.browser_tab,
            self.station_tab,
            self.cell_ui.tab,
            self.ribbon,
        ));
        if self.dock.legacy_seen != seen {
            if self.dock.legacy_seen.is_some() {
                self.dock.assistant_front = false;
            }
            self.dock.legacy_seen = seen;
        }
        let front = if self.dock.assistant_front {
            self.dock.slot(DockPanel::Assistant)
        } else {
            DockSlot::Hidden
        };
        if front != DockSlot::Hidden {
            match front {
                DockSlot::Left => self.dock.active_left = DockPanel::Assistant,
                DockSlot::Right => self.dock.active_right = DockPanel::Assistant,
                DockSlot::Bottom => self.dock.active_bottom = DockPanel::Assistant,
                DockSlot::Window | DockSlot::Hidden => {}
            }
        }
        let desired_browser = match self.browser_tab {
            BrowserTab::Program => DockPanel::PathsTargets,
            BrowserTab::Station => DockPanel::Station,
        };
        if self.dock.slot(desired_browser) == DockSlot::Left && front != DockSlot::Left {
            self.dock.active_left = desired_browser;
        }
        let cell_mode = self.automation.state.cell.is_some();
        let desired_insp = if self.ribbon == super::ribbon::RibbonTab::Controller {
            if self.dock.slot(DockPanel::Controller) == DockSlot::Hidden {
                self.dock.set_slot(DockPanel::Controller, DockSlot::Right);
            }
            DockPanel::Controller
        } else if cell_mode {
            match self.cell_ui.tab {
                CellTab::Edit => DockPanel::Properties,
                CellTab::Geometry => DockPanel::Geometry,
                CellTab::Path
                | CellTab::Edges
                | CellTab::Optimize
                | CellTab::Text
                | CellTab::Export => DockPanel::Program,
                CellTab::Run | CellTab::Io => DockPanel::Simulation,
                CellTab::Robot => DockPanel::Robot,
            }
        } else {
            match self.station_tab {
                StationTab::Properties => DockPanel::Properties,
                StationTab::Geometry => DockPanel::Geometry,
                StationTab::Program => DockPanel::Program,
                StationTab::Simulation => DockPanel::Simulation,
                StationTab::Robot => DockPanel::Robot,
            }
        };
        let slot = self.dock.slot(desired_insp);
        if slot == front {
            return;
        }
        match slot {
            DockSlot::Right => self.dock.active_right = desired_insp,
            DockSlot::Left => self.dock.active_left = desired_insp,
            DockSlot::Bottom => self.dock.active_bottom = desired_insp,
            DockSlot::Window | DockSlot::Hidden => {}
        }
    }

    /// Render the interior body of one [`DockPanel`].
    pub(super) fn render_dock_panel_body(&mut self, ui: &mut egui::Ui, panel: DockPanel) {
        let cell_mode = self.automation.state.cell.is_some();
        let _t = crate::perf::span(match panel {
            DockPanel::PathsTargets => "panel.tree",
            DockPanel::Station => "panel.station",
            DockPanel::Properties => "panel.properties",
            DockPanel::Geometry => "panel.geometry",
            DockPanel::Program => "panel.program",
            DockPanel::Simulation => "panel.simulation",
            DockPanel::Robot => "panel.robot",
            DockPanel::Controller => "panel.controller",
            DockPanel::Assistant => "panel.assistant",
        });
        match panel {
            DockPanel::PathsTargets => {
                if cell_mode {
                    self.cell_tree_panel(ui);
                } else {
                    self.paths_browser(ui);
                }
            }
            DockPanel::Station => {
                self.station_browser(ui);
            }
            DockPanel::Properties => {
                if cell_mode {
                    if matches!(
                        self.focus,
                        super::Focus::Object(_) | super::Focus::Target(_) | super::Focus::Multi
                    ) {
                        self.station_properties(ui);
                    } else {
                        self.cell_edit_tab(ui);
                        // The selected backup routine: the Move window, as
                        // for the station (a target has the button inline).
                        if self.cell_ui.selected_target().is_none() && !self.move_items().is_empty()
                        {
                            ui.add_space(6.0);
                            self.move_card(ui);
                        }
                    }
                } else {
                    self.station_properties(ui);
                }
            }
            DockPanel::Geometry => {
                self.geometry_panel(ui);
            }
            DockPanel::Program => {
                if cell_mode {
                    self.cell_program_section(ui);
                } else {
                    self.program_panel(ui);
                }
            }
            DockPanel::Simulation => {
                if cell_mode {
                    self.cell_simulation_section(ui);
                } else {
                    self.simulation_panel(ui);
                }
            }
            DockPanel::Robot => {
                self.robot_panel(ui);
            }
            DockPanel::Controller => {
                self.controller_panel(ui);
            }
            DockPanel::Assistant => {
                self.assistant_panel(ui);
            }
        }
    }

    /// A panel's body in its dock: in a scroll area, unless it scrolls
    /// inside itself.
    /// `min`: the narrowest the body is laid out; `both`: it scrolls
    /// sideways too (the left dock only up and down, as wide as it is).
    fn dock_body(
        &mut self,
        ui: &mut egui::Ui,
        panel: DockPanel,
        salt: &'static str,
        both: bool,
        min: f32,
    ) {
        if panel.own_scroll() {
            self.render_dock_panel_body(ui, panel);
            return;
        }
        let area = if both {
            egui::ScrollArea::both()
        } else {
            egui::ScrollArea::vertical()
        };
        area.id_salt((salt, panel))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let w = if both {
                    ui.clip_rect().right() - ui.min_rect().left()
                } else {
                    ui.available_width()
                };
                ui.set_max_width(w.max(min));
                self.render_dock_panel_body(ui, panel);
            });
    }

    /// Render Left, Right, and Bottom docked panels with exact user-chosen
    /// widths (immune to main-window resize drift) and interactive splitters,
    /// plus any undocked panels in their own independent native OS windows.
    #[allow(clippy::too_many_lines)]
    pub(super) fn render_dock_layout(&mut self, ui: &mut egui::Ui, code_mode: bool) {
        self.pull_legacy_tabs_into_dock();

        let total_w = ui.available_width();
        let left_panels = if self.show_browser {
            self.dock.panels_in(DockSlot::Left)
        } else {
            Vec::new()
        };
        let right_panels = if self.show_properties && !code_mode {
            self.dock.panels_in(DockSlot::Right)
        } else {
            Vec::new()
        };
        let bottom_panels = if !code_mode {
            self.dock.panels_in(DockSlot::Bottom)
        } else {
            Vec::new()
        };

        // Compute effective pane widths for this frame WITHOUT mutating the
        // user's stored `left_width` / `right_width` — resizing the main
        // window can never cause the left pane to drift!
        let has_left = code_mode || !left_panels.is_empty();
        let has_right = !right_panels.is_empty();
        let want_left = if has_left {
            self.dock.left_width.clamp(LEFT_MIN, LEFT_MAX)
        } else {
            0.0
        };
        let want_right = if has_right {
            self.dock.right_width.clamp(RIGHT_MIN, RIGHT_MAX)
        } else {
            0.0
        };
        let budget = (total_w - MIN_VIEWPORT_W).max(LEFT_MIN);
        let (eff_left, eff_right) = if want_left + want_right <= budget {
            (want_left, want_right)
        } else if has_left && has_right {
            let scale = (budget / (want_left + want_right)).clamp(0.4, 1.0);
            (
                (want_left * scale).max(LEFT_MIN.min(budget * 0.45)),
                (want_right * scale).max(RIGHT_MIN.min(budget * 0.55)),
            )
        } else if has_left {
            (want_left.min(budget), 0.0)
        } else {
            (0.0, want_right.min(budget))
        };

        let mut pending_move: Option<(DockPanel, DockSlot)> = None;
        let mut reset_layout = false;

        // 1. Left docked pane (fixed exact width + explicit right-edge splitter).
        if has_left {
            let panel_resp = egui::Panel::left("dock_left")
                .resizable(false)
                .exact_size(eff_left)
                .show(ui, |ui| {
                    let inner_w = ui.available_width().max(120.0);
                    ui.set_max_width(inner_w);
                    if code_mode {
                        egui::ScrollArea::vertical()
                            .id_salt("dock_left_code")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_max_width(inner_w);
                                self.code_browser(ui);
                            });
                        return;
                    }
                    if let Some(active) = self.dock.active_in(DockSlot::Left) {
                        let (chosen, mv, rst) =
                            dock_header(ui, DockSlot::Left, &left_panels, active);
                        if chosen != active {
                            self.dock.active_left = chosen;
                            self.sync_panel_selection(chosen);
                        }
                        if mv.is_some() {
                            pending_move = mv;
                        }
                        reset_layout |= rst;
                        self.dock_body(ui, chosen, "dock_left_scroll", false, 100.0);
                    }
                });
            // Explicit splitter on the right edge of the left pane: updates
            // `dock.left_width` ONLY when the user drags it.
            let edge = panel_resp.response.rect;
            let split_rect = egui::Rect::from_min_max(
                egui::pos2(edge.right() - SPLITTER_PX * 0.5, edge.top()),
                egui::pos2(edge.right() + SPLITTER_PX * 0.5, edge.bottom()),
            );
            let split = ui.interact(
                split_rect,
                egui::Id::unique("dock_left_splitter"),
                egui::Sense::drag(),
            );
            if split.hovered() || split.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                let accent = ui.visuals().selection.bg_fill;
                ui.painter().line_segment(
                    [
                        egui::pos2(edge.right(), edge.top()),
                        egui::pos2(edge.right(), edge.bottom()),
                    ],
                    egui::Stroke::new(2.0, accent),
                );
            }
            if split.dragged() {
                let max_allowed = (total_w - eff_right - MIN_VIEWPORT_W).clamp(LEFT_MIN, LEFT_MAX);
                self.dock.left_width =
                    (self.dock.left_width + split.drag_delta().x).clamp(LEFT_MIN, max_allowed);
            }
        }

        // 2. Right docked pane (fixed exact width + explicit left-edge splitter).
        if has_right {
            let panel_resp = egui::Panel::right("dock_right")
                .resizable(false)
                .exact_size(eff_right)
                .show(ui, |ui| {
                    let inner_w = ui.available_width().max(160.0);
                    ui.set_max_width(inner_w);
                    if let Some(active) = self.dock.active_in(DockSlot::Right) {
                        let (chosen, mv, rst) =
                            dock_header(ui, DockSlot::Right, &right_panels, active);
                        if chosen != active {
                            self.dock.active_right = chosen;
                            self.sync_panel_selection(chosen);
                        }
                        if mv.is_some() {
                            pending_move = mv;
                        }
                        reset_layout |= rst;
                        self.dock_body(ui, chosen, "dock_right_scroll", true, 160.0);
                    }
                });
            let edge = panel_resp.response.rect;
            let split_rect = egui::Rect::from_min_max(
                egui::pos2(edge.left() - SPLITTER_PX * 0.5, edge.top()),
                egui::pos2(edge.left() + SPLITTER_PX * 0.5, edge.bottom()),
            );
            let split = ui.interact(
                split_rect,
                egui::Id::unique("dock_right_splitter"),
                egui::Sense::drag(),
            );
            if split.hovered() || split.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                let accent = ui.visuals().selection.bg_fill;
                ui.painter().line_segment(
                    [
                        egui::pos2(edge.left(), edge.top()),
                        egui::pos2(edge.left(), edge.bottom()),
                    ],
                    egui::Stroke::new(2.0, accent),
                );
            }
            if split.dragged() {
                let max_allowed = (total_w - eff_left - MIN_VIEWPORT_W).clamp(RIGHT_MIN, RIGHT_MAX);
                self.dock.right_width =
                    (self.dock.right_width - split.drag_delta().x).clamp(RIGHT_MIN, max_allowed);
            }
        }

        // 3. Bottom docked pane (only shown when at least one panel is docked at bottom).
        if !bottom_panels.is_empty() {
            let max_h = (ui.available_height() * 0.45).clamp(BOTTOM_MIN, BOTTOM_MAX);
            let eff_bottom = self.dock.bottom_height.clamp(BOTTOM_MIN, max_h);
            let panel_resp = egui::Panel::bottom("dock_bottom")
                .resizable(false)
                .exact_size(eff_bottom)
                .show(ui, |ui| {
                    if let Some(active) = self.dock.active_in(DockSlot::Bottom) {
                        let (chosen, mv, rst) =
                            dock_header(ui, DockSlot::Bottom, &bottom_panels, active);
                        if chosen != active {
                            self.dock.active_bottom = chosen;
                            self.sync_panel_selection(chosen);
                        }
                        if mv.is_some() {
                            pending_move = mv;
                        }
                        reset_layout |= rst;
                        self.dock_body(ui, chosen, "dock_bottom_scroll", true, 200.0);
                    }
                });
            let edge = panel_resp.response.rect;
            let split_rect = egui::Rect::from_min_max(
                egui::pos2(edge.left(), edge.top() - SPLITTER_PX * 0.5),
                egui::pos2(edge.right(), edge.top() + SPLITTER_PX * 0.5),
            );
            let split = ui.interact(
                split_rect,
                egui::Id::unique("dock_bottom_splitter"),
                egui::Sense::drag(),
            );
            if split.hovered() || split.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                let accent = ui.visuals().selection.bg_fill;
                ui.painter().line_segment(
                    [
                        egui::pos2(edge.left(), edge.top()),
                        egui::pos2(edge.right(), edge.top()),
                    ],
                    egui::Stroke::new(2.0, accent),
                );
            }
            if split.dragged() {
                self.dock.bottom_height =
                    (self.dock.bottom_height - split.drag_delta().y).clamp(BOTTOM_MIN, max_h);
            }
        }

        if reset_layout {
            self.dock.reset();
            self.show_browser = true;
            self.show_properties = true;
        } else if let Some((panel, target)) = pending_move {
            self.dock.set_slot(panel, target);
            if target != DockSlot::Hidden {
                self.sync_panel_selection(panel);
            }
        }
    }

    /// Render every undocked section (`DockSlot::Window`) in its own
    /// independent native OS window (`show_viewport_immediate`), falling back
    /// to an embedded `egui::Window` if a backend does not support multi-viewport.
    pub(super) fn render_undocked_windows(&mut self, ctx: &egui::Context) {
        let undocked = self.dock.panels_in(DockSlot::Window);
        for panel in undocked {
            let mut redock: Option<DockSlot> = None;
            let title = format!("OpenStation — {}", panel.title());
            let builder = egui::ViewportBuilder::default()
                .with_title(title.clone())
                .with_inner_size(panel.window_size())
                .with_min_inner_size([260.0, 220.0]);
            ctx.show_viewport_immediate(panel.viewport_id(), builder, |vui, class| {
                let mut draw_inner = |ui: &mut egui::Ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(egui::RichText::new(panel.title()).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button(tw(W::DockBottom)).clicked() {
                                redock = Some(DockSlot::Bottom);
                            }
                            if ui.small_button(tw(W::DockRight)).clicked() {
                                redock = Some(DockSlot::Right);
                            }
                            if ui.small_button(tw(W::DockLeft)).clicked() {
                                redock = Some(DockSlot::Left);
                            }
                        });
                    });
                    ui.separator();
                    self.dock_body(ui, panel, "undocked_scroll", true, 220.0);
                };

                if matches!(
                    class,
                    egui::ViewportClass::Immediate
                        | egui::ViewportClass::Deferred
                        | egui::ViewportClass::Root
                ) {
                    egui::CentralPanel::default().show(vui, |ui| draw_inner(ui));
                    if vui.input(|i| i.viewport().close_requested()) {
                        redock = Some(panel.home_slot());
                    }
                } else {
                    let mut open = true;
                    egui::Window::new(title.clone())
                        .id(egui::Id::unique(("dock_embed", panel)))
                        .default_size(panel.window_size())
                        .open(&mut open)
                        .show(vui.ctx(), |ui| draw_inner(ui));
                    if !open {
                        redock = Some(panel.home_slot());
                    }
                }
            });
            if let Some(slot) = redock {
                self.dock.set_slot(panel, slot);
                self.sync_panel_selection(panel);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_state_supports_undocking_redocking_and_reset() {
        let mut d = DockState::default();
        assert_eq!(d.slot(DockPanel::PathsTargets), DockSlot::Left);
        assert_eq!(d.slot(DockPanel::Program), DockSlot::Right);
        assert!(d.panels_in(DockSlot::Bottom).is_empty());

        d.set_slot(DockPanel::Program, DockSlot::Window);
        assert_eq!(d.slot(DockPanel::Program), DockSlot::Window);
        assert_eq!(d.panels_in(DockSlot::Window), vec![DockPanel::Program]);

        d.set_slot(DockPanel::Controller, DockSlot::Bottom);
        assert_eq!(d.active_in(DockSlot::Bottom), Some(DockPanel::Controller));

        d.left_width = 333.0;
        d.reset();
        assert_eq!(d.slot(DockPanel::Program), DockSlot::Right);
        assert_eq!(d.left_width, 280.0);
    }
}
