//! The ribbon: tabs of grouped commands with large icon buttons, as in
//! the robot programming tools users know. Home holds the station and path
//! programming, Geometry the 3D objects and their placing, Simulation the
//! runs and checks, Controller the virtual controller's state, Code the
//! RAPID editor. Every button runs a [`Command`] (so it has one
//! implementation and its shortcut) or a ribbon action.

use super::icons::{self, Icon};
use super::shell::{Command, fill, shortcut_text};
use super::{BrowserTab, Focus, OpenStationApp, ProgramTab, StationTab, Tool};
use crate::i18n::{CellText as C, EditText as E, Text, WorkText as W, tc, te, tr, tw};
use crate::transform::Space;
use eframe::egui;
use station_model::scene::DisplayMode;
use viewport::camera::ViewPreset;
use viewport::snap::SnapMode;

/// The ribbon's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum RibbonTab {
    /// Station and path programming.
    #[default]
    Home,
    /// 3D objects: create, import, place, measure.
    Geometry,
    /// Runs and checks.
    Simulation,
    /// The virtual controller.
    Controller,
    /// The RAPID editor.
    Code,
    /// The assistant and AI applications (M8).
    Ai,
    /// The look: theme, accent, size, panels, the 3D view.
    View,
}

impl RibbonTab {
    pub(super) const ALL: [Self; 7] = [
        Self::Home,
        Self::Geometry,
        Self::Simulation,
        Self::Controller,
        Self::Code,
        Self::Ai,
        Self::View,
    ];

    pub(super) fn label(self) -> &'static str {
        tw(match self {
            Self::Home => W::RibbonHome,
            Self::Geometry => W::RibbonGeometry,
            Self::Simulation => W::RibbonSimulation,
            Self::Controller => W::RibbonController,
            Self::Code => W::RibbonCode,
            Self::Ai => W::RibbonAi,
            Self::View => W::RibbonView,
        })
    }
}

/// What a ribbon button asks for, beyond the commands.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Act {
    Cmd(Command),
    Shape(super::shapes::ShapeKind),
    PlacePoints,
    Measure,
    Lines(super::linesview::LinesAct),
    Snap(SnapMode),
    Display(Option<DisplayMode>),
    SpeedColors,
    Collisions,
    CollisionMatrix,
    Screenshot,
    Robot,
    Controller(super::controller::VcAct),
    Code(super::code::CodeAct),
    Ai(super::assistant::AiAct),
    Theme(crate::settings::Theme),
    Accent(crate::settings::Accent),
    /// Interface size: a step bigger or smaller, or back to 100 %.
    Scale(Option<f32>),
    /// The 3D view's background: a gradient or one colour.
    Gradient(bool),
    ReachCheck,
    ToggleTargets,
    TogglePaths,
    ToggleFrames,
    ToggleGrid,
    ToggleReachEnv,
    ToggleFollowRobot,
    ResetLayout,
}

/// A large button: icon above, label below.
fn big(ui: &mut egui::Ui, icon: Icon, label: &str, tip: &str, enabled: bool, on: bool) -> bool {
    big_marked(ui, icon, label, tip, enabled, on, false)
}

/// [`big`], outlined in the accent colour when `marked` (the Run button
/// while the sample waits for its first run, REL-a5).
fn big_marked(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    tip: &str,
    enabled: bool,
    on: bool,
    marked: bool,
) -> bool {
    let size = egui::vec2(64.0, 70.0);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let v = ui.visuals().clone();
    let painter = ui.painter_at(rect);
    if on {
        painter.rect_filled(rect, 7.0, v.selection.bg_fill.gamma_multiply(0.55));
    } else if resp.hovered() && enabled {
        painter.rect_filled(rect, 7.0, v.widgets.hovered.weak_bg_fill);
    }
    let fg = if enabled {
        v.text_color()
    } else {
        v.weak_text_color().gamma_multiply(0.6)
    };
    let accent = if enabled { v.hyperlink_color } else { fg };
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 19.0),
        egui::vec2(28.0, 28.0),
    );
    icons::paint(&painter, icon_rect, icon, fg, accent);
    let galley = painter.layout(
        label.to_owned(),
        egui::FontId::proportional(11.0),
        fg,
        size.x - 4.0,
    );
    let pos = egui::pos2(rect.center().x - galley.size().x / 2.0, rect.top() + 36.0);
    painter.galley(pos, galley, fg);
    if marked {
        painter.rect_stroke(
            rect.shrink(1.0),
            7.0,
            egui::Stroke::new(2.0, v.hyperlink_color),
            egui::StrokeKind::Inside,
        );
    }
    let resp = resp.on_hover_text(tip);
    enabled && resp.clicked()
}

/// A small button: icon and label in one row.
pub(super) fn small(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    tip: &str,
    enabled: bool,
    on: bool,
) -> bool {
    let v = ui.visuals().clone();
    let font = egui::FontId::proportional(12.5);
    let fg = if enabled {
        v.text_color()
    } else {
        v.weak_text_color().gamma_multiply(0.6)
    };
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, fg);
    let size = egui::vec2(galley.size().x + 30.0, 22.0);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let painter = ui.painter_at(rect);
    if on {
        painter.rect_filled(rect, 5.0, v.selection.bg_fill.gamma_multiply(0.55));
    } else if resp.hovered() && enabled {
        painter.rect_filled(rect, 5.0, v.widgets.hovered.weak_bg_fill);
    }
    let accent = if enabled { v.hyperlink_color } else { fg };
    icons::paint(
        &painter,
        egui::Rect::from_min_size(rect.min + egui::vec2(5.0, 3.0), egui::vec2(16.0, 16.0)),
        icon,
        fg,
        accent,
    );
    painter.galley(
        egui::pos2(rect.left() + 25.0, rect.center().y - galley.size().y / 2.0),
        galley,
        fg,
    );
    let resp = resp.on_hover_text(tip);
    enabled && resp.clicked()
}

/// An icon-only button (the quick-access bar).
pub(super) fn icon_button(ui: &mut egui::Ui, icon: Icon, tip: &str, enabled: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(24.0, 22.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let v = ui.visuals().clone();
    let painter = ui.painter_at(rect);
    if resp.hovered() && enabled {
        painter.rect_filled(rect, 5.0, v.widgets.hovered.weak_bg_fill);
    }
    let fg = if enabled {
        v.text_color()
    } else {
        v.weak_text_color().gamma_multiply(0.6)
    };
    icons::paint(
        &painter,
        egui::Rect::from_center_size(rect.center(), egui::vec2(16.0, 16.0)),
        icon,
        fg,
        if enabled { v.hyperlink_color } else { fg },
    );
    let resp = resp.on_hover_text(tip);
    enabled && resp.clicked()
}

/// A tool's icon that stays lit while the tool is on (the Freehand grid).
fn icon_toggle(ui: &mut egui::Ui, icon: Icon, tip: &str, on: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
    let v = ui.visuals().clone();
    let painter = ui.painter_at(rect);
    if on {
        painter.rect_filled(rect, 6.0, v.selection.bg_fill.gamma_multiply(0.7));
    } else if resp.hovered() {
        painter.rect_filled(rect, 6.0, v.widgets.hovered.weak_bg_fill);
    }
    icons::paint(
        &painter,
        egui::Rect::from_center_size(rect.center(), egui::vec2(20.0, 20.0)),
        icon,
        v.text_color(),
        v.hyperlink_color,
    );
    resp.on_hover_text(tip).clicked()
}

/// One ribbon group: its buttons, its caption under them, a divider.
fn group(ui: &mut egui::Ui, caption: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        let row = ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.set_min_height(70.0);
                add(ui);
            })
            .response;
        let width = row.rect.width().max(40.0);
        ui.add_sized(
            [width, 14.0],
            egui::Label::new(
                egui::RichText::new(caption)
                    .small()
                    .color(ui.visuals().weak_text_color()),
            )
            .selectable(false),
        );
    });
    let top = ui.min_rect().top();
    let x = ui.cursor().left() + 4.0;
    ui.painter().line_segment(
        [egui::pos2(x, top + 6.0), egui::pos2(x, top + 86.0)],
        egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
    );
    ui.add_space(10.0);
}
/// Small buttons stacked in a column.
fn column(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        add(ui);
    });
}

impl OpenStationApp {
    /// Switch the ribbon tab, and bring up the panels it works with.
    pub(super) fn set_ribbon(&mut self, tab: RibbonTab) {
        self.ribbon = tab;
        let cell = self.automation.state.cell.is_some();
        match tab {
            RibbonTab::Home => {
                self.station_tab = StationTab::Program;
                self.program_tab = ProgramTab::Rows;
                if cell {
                    self.cell_ui.tab = super::cell::CellTab::Path;
                }
                self.browser_tab = BrowserTab::Program;
            }
            RibbonTab::Geometry => {
                self.station_tab = StationTab::Geometry;
                if cell {
                    self.cell_ui.tab = super::cell::CellTab::Geometry;
                }
                self.browser_tab = BrowserTab::Station;
            }
            RibbonTab::Simulation => {
                self.station_tab = StationTab::Simulation;
                // Run | I/O is one choice for a station and a backup.
                self.cell_ui.tab = super::cell::CellTab::Run;
            }
            RibbonTab::Controller | RibbonTab::Code | RibbonTab::Ai | RibbonTab::View => {}
        }
    }

    /// The ribbon's body for the current tab.
    #[allow(clippy::too_many_lines)]
    pub(super) fn ribbon_body(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let tip = |c: Command, text: &str| match shortcut_text(&ctx, c) {
            Some(s) => format!("{text}  ({s})"),
            None => text.to_owned(),
        };
        let cell = self.automation.state.cell.is_some();
        let mut act: Option<Act> = None;
        let mut go = |a: Act| act = Some(a);
        egui::ScrollArea::horizontal()
            .id_salt("ribbon_scroll")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_height(92.0);
                    match self.ribbon {
                        RibbonTab::Home => {
                            let can_copy = self.can_copy();
                            let can_paste =
                                self.automation.clip.is_some() || crate::osclip::AVAILABLE;
                            group(ui, tw(W::GroupClipboard), |ui| {
                                if big(
                                    ui,
                                    Icon::Paste,
                                    tw(W::MenuPaste),
                                    &tip(Command::Paste, tw(W::PasteTip)),
                                    can_paste,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::Paste));
                                }
                                column(ui, |ui| {
                                    for (c, icon, label) in [
                                        (Command::Cut, Icon::Cut, tw(W::MenuCut)),
                                        (Command::Copy, Icon::Copy, tw(W::MenuCopy)),
                                        (Command::Duplicate, Icon::Duplicate, tw(W::MenuDuplicate)),
                                    ] {
                                        if small(ui, icon, label, &tip(c, label), can_copy, false) {
                                            go(Act::Cmd(c));
                                        }
                                    }
                                });
                            });
                            group(ui, tw(W::GroupStation), |ui| {
                                if big(
                                    ui,
                                    Icon::New,
                                    tw(W::BtnNew),
                                    &tip(Command::NewStation, tw(W::MenuNewStation)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::NewStation));
                                }
                                if big(
                                    ui,
                                    Icon::Open,
                                    tw(W::BtnOpen),
                                    &tip(Command::Open, te(E::MenuOpen)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::Open));
                                }
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Import,
                                        tw(W::BtnImportShort),
                                        &tip(Command::ImportPart, te(E::MenuImport)),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::ImportPart));
                                    }
                                    if small(
                                        ui,
                                        Icon::Save,
                                        tw(W::BtnSaveShort),
                                        &tip(Command::Save, tr(Text::SaveStation)),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::Save));
                                    }
                                    if small(
                                        ui,
                                        Icon::Tool,
                                        tw(W::BtnTool),
                                        tw(W::BtnToolTip),
                                        !cell,
                                        false,
                                    ) {
                                        go(Act::Robot);
                                    }
                                });
                            });
                            group(ui, tw(W::GroupPathProgramming), |ui| {
                                if big(
                                    ui,
                                    Icon::Target,
                                    tw(W::BtnTarget),
                                    &tip(Command::CreateTarget, tw(W::CreateTargetMenu)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::CreateTarget));
                                }
                                if big(
                                    ui,
                                    Icon::Teach,
                                    tw(W::BtnTeach),
                                    &tip(Command::TeachL, tw(W::TeachL)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::TeachL));
                                }
                                if big(
                                    ui,
                                    Icon::Path,
                                    tw(W::BtnPath),
                                    &tip(Command::NewPath, tw(W::NewPathMenu)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::NewPath));
                                }
                                if big(
                                    ui,
                                    Icon::AutoPath,
                                    tw(W::BtnAutoPath),
                                    &tip(Command::Tool(Tool::Edges), tw(W::PathFromEdgesMenu)),
                                    true,
                                    self.tool == Tool::Edges,
                                ) {
                                    go(Act::Cmd(Command::Tool(Tool::Edges)));
                                }
                                if big(
                                    ui,
                                    Icon::Plate,
                                    tw(W::BtnPlate),
                                    &tip(Command::ProgramPlate, tw(W::BtnPlateTip)),
                                    true,
                                    self.plate.as_ref().is_some_and(|p| p.picking),
                                ) {
                                    go(Act::Cmd(Command::ProgramPlate));
                                }
                                // Making paths here; checking and tuning
                                // them under Program. The same rows with a
                                // backup open (Repeat path nests a
                                // routine there).
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Repeat,
                                        tw(W::BtnRepeat),
                                        &tip(Command::RepeatPath, tw(W::PatternMenu)),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::RepeatPath));
                                    }
                                    if small(
                                        ui,
                                        Icon::Frame,
                                        tw(W::BtnFrame3Short),
                                        &tip(Command::WorkObject3, tw(W::Frame3Menu)),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::WorkObject3));
                                    }
                                    if small(
                                        ui,
                                        Icon::Optimize,
                                        tw(W::BtnOptimize),
                                        &tip(Command::Optimize, tw(W::OptMenu)),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::Optimize));
                                    }
                                });
                            });
                            group(ui, tw(W::GroupFreehand), |ui| {
                                // Icons only (the tool's name is in its tooltip
                                // and the status bar): the ribbon fits a
                                // 1280-wide window.
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(2.0, 3.0);
                                    ui.add_space(2.0);
                                    ui.horizontal(|ui| {
                                        for (t, icon) in [
                                            (Tool::Select, Icon::Select),
                                            (Tool::BoxSelect, Icon::BoxSelect),
                                            (Tool::Move, Icon::Move),
                                            (Tool::Rotate, Icon::Rotate),
                                        ] {
                                            if icon_toggle(
                                                ui,
                                                icon,
                                                &tip(Command::Tool(t), t.label()),
                                                self.tool == t,
                                            ) {
                                                go(Act::Cmd(Command::Tool(t)));
                                            }
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        if icon_toggle(
                                            ui,
                                            Icon::Place,
                                            &tip(Command::Tool(Tool::Place), Tool::Place.label()),
                                            self.tool == Tool::Place,
                                        ) {
                                            go(Act::Cmd(Command::Tool(Tool::Place)));
                                        }
                                        let space = match self.space {
                                            Space::World => te(E::SpaceWorld),
                                            Space::Local => te(E::SpaceLocal),
                                        };
                                        if icon_toggle(
                                            ui,
                                            Icon::Frame,
                                            &tip(
                                                Command::ToggleSpace,
                                                &format!("{space} · {}", te(E::SpaceHint)),
                                            ),
                                            self.space == Space::Local,
                                        ) {
                                            go(Act::Cmd(Command::ToggleSpace));
                                        }
                                        if icon_toggle(
                                            ui,
                                            Icon::Snap,
                                            &tip(Command::ToggleSnap, te(E::SnapStepsHint)),
                                            self.snap_on,
                                        ) {
                                            go(Act::Cmd(Command::ToggleSnap));
                                        }
                                        // Typed offsets, poses, nudges, align:
                                        // the Move window.
                                        if icon_toggle(
                                            ui,
                                            Icon::MoveWindow,
                                            &tip(Command::MoveWindow, tw(W::MoveWinOpenTip)),
                                            self.movewin.is_some(),
                                        ) {
                                            go(Act::Cmd(Command::MoveWindow));
                                        }
                                    });
                                });
                            });
                            group(ui, tw(W::GroupProgram), |ui| {
                                // Run and write first; then make the RAPID,
                                // check reach and configurations. The same
                                // buttons with a backup open (its edits are
                                // written into its RAPID as they are made).
                                if big_marked(
                                    ui,
                                    Icon::Play,
                                    tw(W::BtnRun),
                                    &tip(Command::Simulate, te(E::RunHint)),
                                    !self.cell_ui.is_running(),
                                    false,
                                    self.simulate_outlined(),
                                ) {
                                    go(Act::Cmd(Command::Simulate));
                                }
                                if big(
                                    ui,
                                    Icon::Export,
                                    tw(W::BtnExport),
                                    &tip(Command::ExportBackup, tw(W::ExportMenu)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::ExportBackup));
                                }
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Sync,
                                        tw(W::BtnSyncShort),
                                        &tip(Command::SyncRapid, tw(W::SyncToRapid)),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::SyncRapid));
                                    }
                                    if small(
                                        ui,
                                        Icon::Reach,
                                        tw(W::BtnReach),
                                        tw(W::BtnReachTip),
                                        true,
                                        false,
                                    ) {
                                        go(Act::ReachCheck);
                                    }
                                    if small(
                                        ui,
                                        Icon::Gear,
                                        tc(C::RibbonAutoConf),
                                        &tip(Command::AutoConfigure, tc(C::MenuAutoConf)),
                                        !cell || self.cell_ui.has_routine(),
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::AutoConfigure));
                                    }
                                });
                            });
                        }
                        RibbonTab::Geometry => {
                            use super::shapes::ShapeKind;
                            group(ui, tw(W::GroupCreate), |ui| {
                                for (k, icon, label) in [
                                    (ShapeKind::Box, Icon::Box, tw(W::BtnBox)),
                                    (ShapeKind::Cylinder, Icon::Cylinder, tw(W::BtnCylinder)),
                                    (ShapeKind::Cone, Icon::Cone, tw(W::BtnCone)),
                                    (ShapeKind::Sphere, Icon::Sphere, tw(W::BtnSphere)),
                                ] {
                                    if big(ui, icon, label, tw(W::BtnShapeTip), true, false) {
                                        go(Act::Shape(k));
                                    }
                                }
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Frame,
                                        tw(W::BtnFrame3),
                                        &tip(Command::WorkObject3, tw(W::Frame3Menu)),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::WorkObject3));
                                    }
                                    if small(
                                        ui,
                                        Icon::Import,
                                        tw(W::BtnImport),
                                        &tip(Command::ImportPart, te(E::MenuImport)),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::ImportPart));
                                    }
                                    if small(
                                        ui,
                                        Icon::Export,
                                        tw(W::BtnExportGeometry),
                                        &tip(Command::ExportGeometry, tw(W::DialogExportGeometry)),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::ExportGeometry));
                                    }
                                });
                            });
                            group(ui, tw(W::GroupModify), |ui| {
                                for (t, icon) in [
                                    (Tool::Move, Icon::Move),
                                    (Tool::Rotate, Icon::Rotate),
                                    (Tool::Scale, Icon::Scale),
                                ] {
                                    if big(
                                        ui,
                                        icon,
                                        t.label(),
                                        &tip(Command::Tool(t), t.label()),
                                        true,
                                        self.tool == t,
                                    ) {
                                        go(Act::Cmd(Command::Tool(t)));
                                    }
                                }
                                if big(
                                    ui,
                                    Icon::Align,
                                    tw(W::BtnPlacePoints),
                                    tw(W::BtnPlacePointsTip),
                                    true,
                                    self.work.geometry.place != super::shapes::PlacePick::Off,
                                ) {
                                    go(Act::PlacePoints);
                                }
                                let move_tab = self.movewin.as_ref().map(|m| m.tab);
                                if big(
                                    ui,
                                    Icon::MoveWindow,
                                    tw(W::BtnMoveWin),
                                    &tip(Command::MoveWindow, tw(W::MoveWinOpenTip)),
                                    true,
                                    move_tab == Some(super::movewin::MoveTab::Offset),
                                ) {
                                    go(Act::Cmd(Command::MoveWindow));
                                }
                                if big(
                                    ui,
                                    Icon::AlignFrame,
                                    tw(W::BtnAlign),
                                    &tip(Command::AlignFrame, tw(W::BtnAlignTip)),
                                    true,
                                    move_tab == Some(super::movewin::MoveTab::Align),
                                ) {
                                    go(Act::Cmd(Command::AlignFrame));
                                }
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Delete,
                                        te(E::MenuDelete),
                                        &tip(Command::Delete, te(E::MenuDelete)),
                                        matches!(
                                            self.focus,
                                            Focus::Object(_) | Focus::Target(_) | Focus::Multi
                                        ),
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::Delete));
                                    }
                                    if small(
                                        ui,
                                        Icon::Hide,
                                        te(E::CtxHide),
                                        &tip(Command::Hide, te(E::CtxHide)),
                                        matches!(self.focus, Focus::Object(_))
                                            || (self.focus == Focus::Multi
                                                && !self
                                                    .automation
                                                    .state
                                                    .selection
                                                    .objects
                                                    .is_empty()),
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::Hide));
                                    }
                                    if small(
                                        ui,
                                        Icon::ShowAll,
                                        te(E::CtxShowAll),
                                        &tip(Command::ShowAll, te(E::CtxShowAll)),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::ShowAll));
                                    }
                                });
                            });
                            group(ui, tw(W::GroupSnap), |ui| {
                                let now = self.automation.state.snap_mode;
                                column(ui, |ui| {
                                    for m in [
                                        SnapMode::Vertex,
                                        SnapMode::EdgeMidpoint,
                                        SnapMode::FaceOrigin,
                                    ] {
                                        if small(
                                            ui,
                                            Icon::Snap,
                                            Self::snap_label(m),
                                            Self::snap_label(m),
                                            true,
                                            now == m,
                                        ) {
                                            go(Act::Snap(m));
                                        }
                                    }
                                });
                                column(ui, |ui| {
                                    for m in [SnapMode::CircleCentre, SnapMode::Free] {
                                        if small(
                                            ui,
                                            Icon::Snap,
                                            Self::snap_label(m),
                                            Self::snap_label(m),
                                            true,
                                            now == m,
                                        ) {
                                            go(Act::Snap(m));
                                        }
                                    }
                                });
                            });
                            group(ui, tw(W::GroupMeasure), |ui| {
                                if big(
                                    ui,
                                    Icon::Measure,
                                    tw(W::BtnMeasure),
                                    &tip(Command::Measure, tw(W::BtnMeasureTip)),
                                    true,
                                    self.measure.is_some(),
                                ) {
                                    go(Act::Measure);
                                }
                            });
                            // Fit is on Home, the View tab, the 3D right-click
                            // menu and the Home key: the Geometry tab keeps its
                            // width for Align, Snap and Measure.
                        }
                        RibbonTab::Simulation => {
                            let has_run = self.automation.last_sim.is_some();
                            group(ui, tw(W::GroupRun), |ui| {
                                if big_marked(
                                    ui,
                                    Icon::Play,
                                    tw(W::BtnRun),
                                    &tip(Command::Simulate, te(E::RunHint)),
                                    !self.cell_ui.is_running(),
                                    false,
                                    self.simulate_outlined(),
                                ) {
                                    go(Act::Cmd(Command::Simulate));
                                }
                                if big(
                                    ui,
                                    Icon::Path,
                                    tw(W::BtnRunPath),
                                    &tip(Command::SimulatePath, tw(W::SimulatePath)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::SimulatePath));
                                }
                                let (icon, label) = if self.automation.playback.playing {
                                    (Icon::Pause, tr(Text::ProgramPause))
                                } else {
                                    (Icon::Play, tr(Text::ProgramPlay))
                                };
                                if big(
                                    ui,
                                    icon,
                                    label,
                                    &tip(Command::PlayPause, label),
                                    has_run,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::PlayPause));
                                }
                                if big(
                                    ui,
                                    Icon::Rewind,
                                    te(E::MenuRewind),
                                    &tip(Command::Rewind, te(E::MenuRewind)),
                                    has_run,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::Rewind));
                                }
                            });
                            group(ui, tw(W::GroupCheck), |ui| {
                                if big(
                                    ui,
                                    Icon::Reach,
                                    tw(W::BtnReach),
                                    tw(W::BtnReachTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::ReachCheck);
                                }
                                if big(
                                    ui,
                                    Icon::Collision,
                                    tw(W::BtnCollisions),
                                    tw(W::BtnCollisionsTip),
                                    has_run,
                                    false,
                                ) {
                                    go(Act::Collisions);
                                }
                                if big(
                                    ui,
                                    Icon::Collision,
                                    tw(W::BtnCollisionMatrix),
                                    tw(W::BtnCollisionMatrixTip),
                                    self.automation.state.robot.is_some(),
                                    self.coll.matrix_open,
                                ) {
                                    go(Act::CollisionMatrix);
                                }
                                if big(
                                    ui,
                                    Icon::Optimize,
                                    tw(W::BtnOptimize),
                                    &tip(Command::Optimize, tw(W::OptMenu)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::Optimize));
                                }
                            });
                            group(ui, tw(W::GroupTrace), |ui| {
                                if big(
                                    ui,
                                    Icon::Path,
                                    tw(W::BtnSpeedColors),
                                    te(E::MenuSpeedColors),
                                    true,
                                    self.trace_by_speed,
                                ) {
                                    go(Act::SpeedColors);
                                }
                                if big(
                                    ui,
                                    Icon::Camera,
                                    tw(W::BtnScreenshot),
                                    tw(W::BtnScreenshotTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::Screenshot);
                                }
                            });
                        }
                        RibbonTab::Controller => {
                            use super::controller::VcAct;
                            // What the buttons show is the controller's
                            // own state, as its host last showed it.
                            let shown = self.controller_shown();
                            group(ui, tw(W::GroupVc), |ui| {
                                if big(
                                    ui,
                                    Icon::Reset,
                                    tw(W::BtnRestart),
                                    tw(W::BtnRestartTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::Controller(VcAct::Restart));
                                }
                                if big(
                                    ui,
                                    Icon::Motors,
                                    // Like the mode: the label is the state, the highlight too.
                                    if shown.motors_on {
                                        tw(W::BtnMotorsOn)
                                    } else {
                                        tw(W::BtnMotorsOff)
                                    },
                                    tw(W::BtnMotorsTip),
                                    true,
                                    shown.motors_on,
                                ) {
                                    go(Act::Controller(VcAct::Motors));
                                }
                                if big(
                                    ui,
                                    Icon::Gear,
                                    super::controller::mode_label(shown.mode),
                                    tw(W::BtnModeTip),
                                    true,
                                    shown.mode == controller_api::OperatingMode::Auto,
                                ) {
                                    go(Act::Controller(VcAct::Mode));
                                }
                            });
                            group(ui, tw(W::GroupExecution), |ui| {
                                if big(
                                    ui,
                                    Icon::Play,
                                    tw(W::BtnStart),
                                    tw(W::BtnStartTip),
                                    shown.motors_on && !shown.running,
                                    shown.running,
                                ) {
                                    go(Act::Controller(VcAct::Start));
                                }
                                if big(
                                    ui,
                                    Icon::Stop,
                                    tw(W::BtnStop),
                                    tw(W::BtnStopTip),
                                    shown.running || has_run_or_running(self),
                                    false,
                                ) {
                                    go(Act::Controller(VcAct::Stop));
                                }
                                if big(
                                    ui,
                                    Icon::Path,
                                    tw(W::BtnStep),
                                    tw(W::BtnStepTip),
                                    shown.motors_on && !shown.running,
                                    false,
                                ) {
                                    go(Act::Controller(VcAct::Step));
                                }
                                if big(
                                    ui,
                                    Icon::Reset,
                                    tw(W::BtnPpMain),
                                    tw(W::BtnPpMainTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::Controller(VcAct::PpToMain));
                                }
                            });
                            group(ui, tw(W::GroupSync), |ui| {
                                if big(
                                    ui,
                                    Icon::Sync,
                                    tw(W::BtnSync),
                                    &tip(Command::SyncRapid, tw(W::SyncToRapid)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::SyncRapid));
                                }
                                if big(
                                    ui,
                                    Icon::ToStation,
                                    tw(W::BtnToStation),
                                    &tip(Command::SyncStation, tw(W::BtnToStationTip)),
                                    cell || self.automation.state.rapid.is_some(),
                                    false,
                                ) {
                                    go(Act::Cmd(Command::SyncStation));
                                }
                            });
                            group(ui, tw(W::GroupTransfer), |ui| {
                                if big(
                                    ui,
                                    Icon::Backup,
                                    tw(W::BtnOpenBackup),
                                    &tip(Command::OpenBackupFolder, te(E::MenuOpenBackup)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::OpenBackupFolder));
                                }
                                if big(
                                    ui,
                                    Icon::Export,
                                    tw(W::BtnExport),
                                    &tip(Command::ExportBackup, tw(W::ExportMenu)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::ExportBackup));
                                }
                            });
                            group(ui, tw(W::GroupTools), |ui| {
                                if big(
                                    ui,
                                    Icon::Log,
                                    tw(W::BtnEventLog),
                                    tw(W::BtnEventLogTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::Controller(VcAct::ClearLog));
                                }
                                if big(
                                    ui,
                                    Icon::Io,
                                    tw(W::BtnIo),
                                    tw(W::IoTabButtonTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::Controller(VcAct::Io));
                                }
                            });
                        }
                        RibbonTab::Code => {
                            use super::code::CodeAct;
                            group(ui, tw(W::GroupCodeProgram), |ui| {
                                if big(
                                    ui,
                                    Icon::Sync,
                                    tw(W::BtnSync),
                                    &tip(Command::SyncRapid, tw(W::SyncToRapid)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::SyncRapid));
                                }
                                if big(
                                    ui,
                                    Icon::ToStation,
                                    tw(W::BtnToStation),
                                    &tip(Command::SyncStation, tw(W::BtnToStationTip)),
                                    cell || self.automation.state.rapid.is_some(),
                                    false,
                                ) {
                                    go(Act::Cmd(Command::SyncStation));
                                }
                                if big(
                                    ui,
                                    Icon::Check,
                                    tw(W::BtnCheck),
                                    tw(W::BtnCheckTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::Code(CodeAct::Check));
                                }
                                if big(
                                    ui,
                                    Icon::Code,
                                    tw(W::BtnApply),
                                    tw(W::BtnApplyTip),
                                    cell,
                                    false,
                                ) {
                                    go(Act::Code(CodeAct::Apply));
                                }
                                if big(
                                    ui,
                                    Icon::Play,
                                    tw(W::BtnRunCode),
                                    tw(W::BtnRunCodeTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::Code(CodeAct::Run));
                                }
                            });
                            group(ui, tw(W::GroupEdit), |ui| {
                                if big(
                                    ui,
                                    Icon::Insert,
                                    tw(W::BtnInsert),
                                    tw(W::BtnInsertTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::Code(CodeAct::Complete));
                                }
                                if big(
                                    ui,
                                    Icon::Find,
                                    tw(W::BtnFind),
                                    tw(W::BtnFindTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::Code(CodeAct::Find));
                                }
                                if big(
                                    ui,
                                    Icon::Definition,
                                    tw(W::BtnDefinition),
                                    tw(W::BtnDefinitionTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::Code(CodeAct::Definition));
                                }
                                if big(
                                    ui,
                                    Icon::Align,
                                    tw(W::BtnFormat),
                                    tw(W::BtnFormatTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::Code(CodeAct::Format));
                                }
                            });
                            group(ui, tw(W::GroupTransfer), |ui| {
                                if big(
                                    ui,
                                    Icon::Export,
                                    tw(W::BtnExport),
                                    &tip(Command::ExportBackup, tw(W::ExportMenu)),
                                    true,
                                    false,
                                ) {
                                    go(Act::Cmd(Command::ExportBackup));
                                }
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Open,
                                        tw(W::BtnOpenModule),
                                        tw(W::BtnOpenModuleTip),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Code(CodeAct::OpenFile));
                                    }
                                    if small(
                                        ui,
                                        Icon::Save,
                                        tw(W::BtnSaveModule),
                                        tw(W::BtnSaveModuleTip),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Code(CodeAct::SaveFile));
                                    }
                                });
                            });
                        }
                        RibbonTab::Ai => {
                            use super::assistant::AiAct;
                            use crate::settings::PermissionMode;
                            let shown = self.assistant_shown();
                            let chat = self.assistant_state();
                            group(ui, tw(W::GroupAssistant), |ui| {
                                if big(
                                    ui,
                                    Icon::Assistant,
                                    tw(W::BtnAssistant),
                                    &tip(Command::ToggleAssistant, tw(W::BtnAssistantTip)),
                                    true,
                                    shown,
                                ) {
                                    go(Act::Cmd(Command::ToggleAssistant));
                                }
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::New,
                                        tw(W::BtnNewChat),
                                        tw(W::AssistNewChatTip),
                                        chat.0,
                                        false,
                                    ) {
                                        go(Act::Ai(AiAct::New));
                                    }
                                    if small(
                                        ui,
                                        Icon::Optimize,
                                        tw(W::AssistCompact),
                                        tw(W::AssistCompactTip),
                                        chat.1,
                                        false,
                                    ) {
                                        go(Act::Ai(AiAct::Compact));
                                    }
                                    if small(
                                        ui,
                                        Icon::Stop,
                                        tw(W::AssistStop),
                                        tw(W::BtnStopChatTip),
                                        chat.2,
                                        false,
                                    ) {
                                        go(Act::Ai(AiAct::Stop));
                                    }
                                });
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Log,
                                        tw(W::AssistChats),
                                        tw(W::AssistChatsTip),
                                        chat.0,
                                        false,
                                    ) {
                                        go(Act::Ai(AiAct::Chats));
                                    }
                                    if small(
                                        ui,
                                        Icon::Export,
                                        tw(W::BtnExportChat),
                                        tw(W::BtnExportChatTip),
                                        chat.3,
                                        false,
                                    ) {
                                        go(Act::Ai(AiAct::Export));
                                    }
                                });
                            });
                            group(ui, tw(W::GroupAiMode), |ui| {
                                let mode = self.settings.ai.mode;
                                column(ui, |ui| {
                                    for (m, label, hint) in [
                                        (
                                            PermissionMode::Plan,
                                            tw(W::McpModePlan),
                                            tw(W::AssistModePlanTip),
                                        ),
                                        (
                                            PermissionMode::Ask,
                                            tw(W::McpModeAsk),
                                            tw(W::AssistModeAskTip),
                                        ),
                                        (
                                            PermissionMode::Auto,
                                            tw(W::McpModeAuto),
                                            tw(W::AssistModeAutoTip),
                                        ),
                                    ] {
                                        if small(ui, Icon::Check, label, hint, true, mode == m) {
                                            go(Act::Ai(AiAct::Mode(m)));
                                        }
                                    }
                                });
                            });
                            group(ui, tw(W::GroupAiProviders), |ui| {
                                if big(
                                    ui,
                                    Icon::Gear,
                                    tw(W::BtnProviders),
                                    tw(W::BtnProvidersTip),
                                    true,
                                    false,
                                ) {
                                    go(Act::Ai(AiAct::Providers));
                                }
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Log,
                                        tw(W::BtnUsage),
                                        tw(W::BtnUsageTip),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Ai(AiAct::Usage));
                                    }
                                    // M8-2a10: the providers' models.
                                    if small(
                                        ui,
                                        Icon::Gear,
                                        tw(W::BtnModels),
                                        tw(W::BtnModelsTip),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Ai(AiAct::Models));
                                    }
                                });
                            });
                            group(ui, tw(W::GroupAiApps), |ui| {
                                let on = self.settings.mcp_server();
                                if big(ui, Icon::Apps, tw(W::BtnMcp), tw(W::BtnMcpTip), true, on) {
                                    go(Act::Ai(AiAct::Mcp(!on)));
                                }
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Insert,
                                        tw(W::BtnAddApp),
                                        tw(W::BtnAddAppTip),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Ai(AiAct::Apps));
                                    }
                                });
                            });
                        }
                        RibbonTab::View => {
                            use crate::settings::{Accent, Theme};
                            let now = self.settings.theme();
                            group(ui, tw(W::GroupTheme), |ui| {
                                for t in Theme::ALL {
                                    if theme_tile(ui, t, now == t) {
                                        go(Act::Theme(t));
                                    }
                                }
                            });
                            group(ui, tw(W::GroupAccent), |ui| {
                                let accent = self.settings.accent();
                                for pair in Accent::ALL.chunks(3) {
                                    column(ui, |ui| {
                                        for a in pair {
                                            if accent_swatch(ui, *a, accent == *a) {
                                                go(Act::Accent(*a));
                                            }
                                        }
                                    });
                                }
                            });
                            group(ui, tw(W::GroupSize), |ui| {
                                let pct = (self.settings.scale() * 100.0).round();
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Zoom,
                                        tw(W::BtnLarger),
                                        tw(W::BtnLarger),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Scale(Some(0.1)));
                                    }
                                    if small(
                                        ui,
                                        Icon::Zoom,
                                        tw(W::BtnSmaller),
                                        tw(W::BtnSmaller),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Scale(Some(-0.1)));
                                    }
                                    if small(
                                        ui,
                                        Icon::Reset,
                                        &fill(tw(W::BtnSizeReset), &[&pct]),
                                        tw(W::BtnSizeResetTip),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Scale(None));
                                    }
                                });
                            });
                            group(ui, tw(W::GroupPanels), |ui| {
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Panels,
                                        tw(W::BtnBrowser),
                                        &tip(Command::ToggleBrowser, te(E::MenuShowBrowser)),
                                        true,
                                        self.show_browser,
                                    ) {
                                        go(Act::Cmd(Command::ToggleBrowser));
                                    }
                                    if small(
                                        ui,
                                        Icon::Panels,
                                        tw(W::BtnProperties),
                                        &tip(Command::ToggleProperties, te(E::MenuShowProperties)),
                                        true,
                                        self.show_properties,
                                    ) {
                                        go(Act::Cmd(Command::ToggleProperties));
                                    }
                                    if small(
                                        ui,
                                        Icon::Code,
                                        tw(W::BtnConsole),
                                        &tip(Command::ToggleConsole, tw(W::ConsoleToggle)),
                                        true,
                                        self.console.open,
                                    ) {
                                        go(Act::Cmd(Command::ToggleConsole));
                                    }
                                    if small(
                                        ui,
                                        Icon::Assistant,
                                        tw(W::BtnAssistant),
                                        &tip(Command::ToggleAssistant, tw(W::BtnAssistantTip)),
                                        true,
                                        self.assistant_shown(),
                                    ) {
                                        go(Act::Cmd(Command::ToggleAssistant));
                                    }
                                    if small(
                                        ui,
                                        Icon::Reset,
                                        tw(W::DockReset),
                                        tw(W::DockResetTip),
                                        true,
                                        false,
                                    ) {
                                        go(Act::ResetLayout);
                                    }
                                });
                            });
                            group(ui, tw(W::GroupView3d), |ui| {
                                let gradient = self.settings.gradient();
                                column(ui, |ui| {
                                    // On: a gradient behind the scene; off: one colour.
                                    if small(
                                        ui,
                                        Icon::Theme,
                                        tw(W::BtnGradient),
                                        &format!(
                                            "{} / {}",
                                            tw(W::BtnGradientTip),
                                            tw(W::BtnPlainTip)
                                        ),
                                        true,
                                        gradient,
                                    ) {
                                        go(Act::Gradient(!gradient));
                                    }
                                    if small(
                                        ui,
                                        Icon::Fit,
                                        tr(Text::FitView),
                                        &tip(Command::FitAll, te(E::FitAllHint)),
                                        true,
                                        false,
                                    ) {
                                        go(Act::Cmd(Command::FitAll));
                                    }
                                    // Parallel projection on or off (Fit is on
                                    // the Geometry tab, Home and the 3D
                                    // right-click menu).
                                    if small(
                                        ui,
                                        Icon::Camera,
                                        tw(W::MenuProjection),
                                        &tip(Command::ToggleProjection, tw(W::ProjectionTip)),
                                        true,
                                        self.automation.state.camera.orthographic,
                                    ) {
                                        go(Act::Cmd(Command::ToggleProjection));
                                    }
                                });
                                // The display mode every part is drawn in:
                                // as each is set, or one of the five modes.
                                column(ui, |ui| {
                                    let now = self.automation.state.station.global_mode;
                                    ui.label(
                                        egui::RichText::new(tr(Text::PanelDisplayModes))
                                            .small()
                                            .color(ui.visuals().weak_text_color()),
                                    );
                                    egui::ComboBox::from_id_salt("ribbon_display_mode")
                                        .width(120.0)
                                        .selected_text(Self::global_display_label(now))
                                        .show_ui(ui, |ui| {
                                            for m in super::displayview::GLOBAL_CHOICES {
                                                if ui
                                                    .selectable_label(
                                                        now == m,
                                                        Self::global_display_label(m),
                                                    )
                                                    .clicked()
                                                {
                                                    go(Act::Display(m));
                                                }
                                            }
                                        })
                                        .response
                                        .on_hover_text(tw(W::DisplayGlobalTip));
                                });
                                column(ui, |ui| {
                                    for v in [ViewPreset::Iso, ViewPreset::Front, ViewPreset::Top] {
                                        if small(
                                            ui,
                                            Icon::Camera,
                                            super::shell::view_label(v),
                                            &tip(Command::View(v), super::shell::view_label(v)),
                                            true,
                                            false,
                                        ) {
                                            go(Act::Cmd(Command::View(v)));
                                        }
                                    }
                                });
                            });
                            group(ui, tw(W::GroupLines), |ui| {
                                if let Some(a) = self.lines_group(ui) {
                                    go(Act::Lines(a));
                                }
                            });
                            group(ui, tw(W::GroupOverlays), |ui| {
                                column(ui, |ui| {
                                    let show_t = if cell {
                                        self.cell_ui.shows_targets()
                                    } else {
                                        self.show_targets
                                    };
                                    if small(
                                        ui,
                                        Icon::Target,
                                        tw(W::BtnShowTargets),
                                        tw(W::BtnShowTargets),
                                        true,
                                        show_t,
                                    ) {
                                        go(Act::ToggleTargets);
                                    }
                                    let show_p = if cell {
                                        self.cell_ui.shows_all_paths()
                                    } else {
                                        self.show_paths
                                    };
                                    if small(
                                        ui,
                                        Icon::Path,
                                        tw(W::BtnShowPaths),
                                        tw(W::BtnShowPaths),
                                        true,
                                        show_p,
                                    ) {
                                        go(Act::TogglePaths);
                                    }
                                    if small(
                                        ui,
                                        Icon::Frame,
                                        tw(W::BtnShowFrames),
                                        tw(W::BtnShowFrames),
                                        true,
                                        self.show_frames,
                                    ) {
                                        go(Act::ToggleFrames);
                                    }
                                });
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Box,
                                        tw(W::BtnShowGrid),
                                        tw(W::BtnShowGrid),
                                        true,
                                        self.show_grid,
                                    ) {
                                        go(Act::ToggleGrid);
                                    }
                                    if small(
                                        ui,
                                        Icon::Reach,
                                        tw(W::BtnShowReach),
                                        tw(W::BtnShowReachTip),
                                        true,
                                        self.show_reach_envelope,
                                    ) {
                                        go(Act::ToggleReachEnv);
                                    }
                                    if small(
                                        ui,
                                        Icon::Teach,
                                        tw(W::BtnFollowRobot),
                                        tw(W::BtnFollowRobotTip),
                                        true,
                                        self.follow_robot,
                                    ) {
                                        go(Act::ToggleFollowRobot);
                                    }
                                });
                            });
                            group(ui, tw(W::GroupSettings), |ui| {
                                column(ui, |ui| {
                                    if small(
                                        ui,
                                        Icon::Gear,
                                        tw(W::BtnPreferences),
                                        &tip(Command::Preferences, tw(W::MenuPreferences)),
                                        true,
                                        self.show_preferences,
                                    ) {
                                        go(Act::Cmd(Command::Preferences));
                                    }
                                    if small(
                                        ui,
                                        Icon::Log,
                                        tw(W::BtnShortcuts),
                                        &tip(Command::Shortcuts, te(E::MenuShortcuts)),
                                        true,
                                        self.show_shortcuts,
                                    ) {
                                        go(Act::Cmd(Command::Shortcuts));
                                    }
                                });
                            });
                        }
                    }
                });
            });
        let Some(act) = act else {
            return;
        };
        match act {
            Act::Cmd(c) => self.run_command(&ctx, c),
            Act::Shape(k) => {
                self.work.geometry.set_shape(k);
                self.station_tab = StationTab::Geometry;
                if self.automation.state.cell.is_some() {
                    self.cell_ui.tab = super::cell::CellTab::Geometry;
                }
                self.show_properties = true;
                self.status = tw(W::StatusShapeReady).to_owned();
            }
            Act::PlacePoints => {
                self.work.geometry.place = super::shapes::PlacePick::From;
                self.status = tw(W::PlaceFromHint).to_owned();
            }
            Act::Measure => self.toggle_measure(),
            Act::Lines(a) => self.lines_act(a),
            Act::Snap(m) => self.set_snap_mode(m),
            Act::Display(m) => self.set_global_display(m),
            Act::SpeedColors => self.trace_by_speed = !self.trace_by_speed,
            Act::Collisions => self.check_collisions(),
            Act::CollisionMatrix => self.open_collision_matrix(),
            Act::Screenshot => self.request_view_image(&ctx),
            Act::Robot => {
                self.station_tab = StationTab::Robot;
                self.show_properties = true;
            }
            Act::Controller(a) => self.controller_act(&ctx, a),
            Act::Code(a) => self.code_act(&ctx, a),
            Act::Ai(a) => self.ai_act(a),
            Act::Theme(t) => {
                self.change_settings(&ctx, |s| s.set_theme(t));
                self.status = fill(tw(W::StatusTheme), &[&super::keys::theme_label(t)]);
            }
            Act::Accent(a) => self.change_settings(&ctx, |s| s.set_accent(a)),
            Act::Scale(step) => {
                let to = step.map_or(1.0, |d| self.settings.scale() + d);
                self.change_settings(&ctx, |s| s.set_scale(to));
                self.status = fill(
                    tw(W::StatusSize),
                    &[&(self.settings.scale() * 100.0).round()],
                );
            }
            Act::Gradient(on) => self.change_settings(&ctx, |s| s.set_gradient(on)),
            Act::ReachCheck => self.reach_check_now(),
            Act::ToggleTargets => {
                if self.automation.state.cell.is_some() {
                    self.cell_ui.toggle_targets();
                } else {
                    self.show_targets = !self.show_targets;
                }
            }
            Act::TogglePaths => {
                if self.automation.state.cell.is_some() {
                    self.cell_ui.toggle_all_paths();
                } else {
                    self.show_paths = !self.show_paths;
                }
            }
            Act::ToggleFrames => self.show_frames = !self.show_frames,
            Act::ToggleGrid => self.show_grid = !self.show_grid,
            Act::ToggleReachEnv => self.show_reach_envelope = !self.show_reach_envelope,
            Act::ToggleFollowRobot => self.follow_robot = !self.follow_robot,
            Act::ResetLayout => {
                self.dock.reset();
                self.show_browser = true;
                self.show_properties = true;
            }
        }
    }
}

/// A theme as a small picture of a window in its colours, its name below.
fn theme_tile(ui: &mut egui::Ui, theme: crate::settings::Theme, on: bool) -> bool {
    use crate::settings::Theme;
    let size = egui::vec2(76.0, 70.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let v = ui.visuals().clone();
    let painter = ui.painter_at(rect);
    if on {
        painter.rect_filled(rect, 7.0, v.selection.bg_fill.gamma_multiply(0.55));
    } else if resp.hovered() {
        painter.rect_filled(rect, 7.0, v.widgets.hovered.weak_bg_fill);
    }
    let rgb = egui::Color32::from_rgb;
    let (panel, window, text, view) = match theme {
        Theme::Dark => (
            rgb(26, 28, 32),
            rgb(40, 44, 50),
            rgb(200, 204, 210),
            rgb(30, 34, 40),
        ),
        Theme::Light => (
            rgb(240, 242, 245),
            rgb(255, 255, 255),
            rgb(60, 64, 72),
            rgb(110, 122, 140),
        ),
        Theme::HighContrast => (
            egui::Color32::BLACK,
            egui::Color32::BLACK,
            egui::Color32::WHITE,
            egui::Color32::BLACK,
        ),
    };
    let pic = egui::Rect::from_min_size(rect.min + egui::vec2(10.0, 6.0), egui::vec2(56.0, 36.0));
    painter.rect_filled(pic, 4.0, panel);
    painter.rect_stroke(
        pic,
        4.0,
        egui::Stroke::new(1.0, v.widgets.noninteractive.bg_stroke.color),
        egui::StrokeKind::Inside,
    );
    let bar = egui::Rect::from_min_size(pic.min, egui::vec2(pic.width(), 7.0));
    painter.rect_filled(bar, 4.0, window);
    painter.rect_filled(
        egui::Rect::from_min_size(pic.min + egui::vec2(4.0, 2.0), egui::vec2(12.0, 3.0)),
        1.0,
        v.hyperlink_color,
    );
    for k in 0..3 {
        #[allow(clippy::cast_precision_loss)]
        let y = pic.min.y + 12.0 + 6.0 * k as f32;
        painter.line_segment(
            [
                egui::pos2(pic.min.x + 4.0, y),
                egui::pos2(pic.min.x + 18.0, y),
            ],
            egui::Stroke::new(1.5, text),
        );
    }
    painter.rect_filled(
        egui::Rect::from_min_max(
            pic.min + egui::vec2(22.0, 10.0),
            pic.max - egui::vec2(3.0, 3.0),
        ),
        2.0,
        view,
    );
    let fg = v.text_color();
    let galley = painter.layout(
        super::keys::theme_label(theme).to_owned(),
        egui::FontId::proportional(11.0),
        fg,
        size.x - 4.0,
    );
    painter.galley(
        egui::pos2(rect.center().x - galley.size().x / 2.0, rect.top() + 48.0),
        galley,
        fg,
    );
    resp.on_hover_text(super::keys::theme_label(theme))
        .clicked()
}

/// An accent colour as a round swatch with its name.
fn accent_swatch(ui: &mut egui::Ui, accent: crate::settings::Accent, on: bool) -> bool {
    let v = ui.visuals().clone();
    let label = super::keys::accent_label(accent);
    let font = egui::FontId::proportional(12.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, v.text_color());
    let size = egui::vec2(galley.size().x + 30.0, 22.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let painter = ui.painter_at(rect);
    if on {
        painter.rect_filled(rect, 5.0, v.selection.bg_fill.gamma_multiply(0.55));
    } else if resp.hovered() {
        painter.rect_filled(rect, 5.0, v.widgets.hovered.weak_bg_fill);
    }
    let [r, g, b] = accent.rgb();
    let centre = egui::pos2(rect.left() + 13.0, rect.center().y);
    painter.circle_filled(centre, 7.0, egui::Color32::from_rgb(r, g, b));
    if on {
        painter.circle_stroke(centre, 8.5, egui::Stroke::new(1.5, v.strong_text_color()));
    }
    painter.galley(
        egui::pos2(rect.left() + 25.0, rect.center().y - galley.size().y / 2.0),
        galley,
        v.text_color(),
    );
    resp.clicked()
}

fn has_run_or_running(app: &OpenStationApp) -> bool {
    app.automation.playback.playing || app.cell_ui.is_running()
}
