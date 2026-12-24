//! The 3D view's right-click menu and hover highlight, and the scripted
//! pointer (`--demo-menu`) that opens a menu for verification screenshots.
//!
//! A right-click selects what is under the pointer, as a left click would,
//! then offers what can be done to it. Its entries go through
//! [`OpenStationApp::run_command`] where a command exists, so a menu entry
//! and its shortcut do the same thing.

use super::shell::{Command, shortcut_text, view_label};
use super::{Focus, OpenStationApp, Tool};
use crate::i18n::{EditText as E, Text, WorkText as W, te, tr, tw};
use crate::selection::SelKey;
use eframe::egui;
use glam::DVec2;
use station_model::scene::{DisplayMode, ObjectKind};
use viewport::camera::ViewPreset;

/// What the pointer is over in the 3D view.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Hover {
    /// An object or a station target.
    pub(super) what: Focus,
    pub(super) name: String,
}

/// Display modes in the order the menus list them.
const MODES: [DisplayMode; 5] = [
    DisplayMode::Shaded,
    DisplayMode::ShadedEdges,
    DisplayMode::Wireframe,
    DisplayMode::Points,
    DisplayMode::BoundingBox,
];

/// Views in the order the menus list them.
const VIEWS: [ViewPreset; 7] = [
    ViewPreset::Iso,
    ViewPreset::Front,
    ViewPreset::Back,
    ViewPreset::Left,
    ViewPreset::Right,
    ViewPreset::Top,
    ViewPreset::Bottom,
];

/// A menu entry for a command, with its shortcut.
fn item(ui: &mut egui::Ui, cmd: &mut Option<Command>, c: Command, label: &str, on: bool) {
    let mut b = egui::Button::new(label);
    if let Some(s) = shortcut_text(ui.ctx(), c) {
        b = b.shortcut_text(s);
    }
    if ui.add_enabled(on, b).clicked() {
        *cmd = Some(c);
    }
}

/// What one right-click menu entry asks for, done after the menu is drawn.
enum Act {
    Run(Command),
    Mode(DisplayMode),
    Hide,
    ShowOnly,
    ShowAll,
    /// Program the face under the right-click with the plate template.
    Plate,
}

impl OpenStationApp {
    /// Pick what the pointer is over (objects and station targets), unless
    /// a drag is on. Picks again only when the pointer moved.
    pub(super) fn update_hover(
        &mut self,
        response: &egui::Response,
        rect: egui::Rect,
        vp: DVec2,
        busy: bool,
    ) {
        let dragging = busy
            || response.dragged()
            || self.automation.state.transforming()
            || self.hover_handle.is_some();
        let Some(pos) = response.hover_pos().filter(|_| !dragging) else {
            self.hover = None;
            self.hover_at = None;
            return;
        };
        let px = DVec2::new(f64::from(pos.x - rect.min.x), f64::from(pos.y - rect.min.y));
        if self.hover_at == Some(px) {
            return;
        }
        self.hover_at = Some(px);
        let filter = self.automation.state.selection_filter;
        // Timed for `perf.report` (a pick is linear in triangles today).
        let started = std::time::Instant::now();
        let what = if filter.allows_targets()
            && let Some(t) = self.pick_station_target(px, vp)
        {
            Some(Focus::Target(t))
        } else if filter.allows_shapes() {
            let shapes_only = filter == crate::selection::SelectionFilter::Shapes;
            crate::selection::pick_shape(&self.automation.state, px, vp, shapes_only)
                .map(Focus::Object)
        } else {
            None
        };
        self.record_pick(started, "hover");
        self.hover = what.and_then(|w| {
            let name = match w {
                Focus::Object(id) => self.automation.state.station.object(id)?.name.clone(),
                Focus::Target(id) => self
                    .automation
                    .state
                    .subject_name(crate::transform::Subject::Target(id)),
                Focus::Cell | Focus::None | Focus::Multi => return None,
            };
            Some(Hover { what: w, name })
        });
    }

    /// The hovered thing's name beside the pointer (not for the selection,
    /// which the status bar names).
    pub(super) fn hover_label(&self, ui: &egui::Ui) {
        let Some(h) = &self.hover else { return };
        if h.what == self.focus {
            return;
        }
        let Some(pos) = ui.ctx().pointer_hover_pos() else {
            return;
        };
        let painter = ui.painter();
        let galley = painter.layout_no_wrap(
            h.name.clone(),
            egui::FontId::proportional(13.0),
            ui.visuals().strong_text_color(),
        );
        let at = pos + egui::vec2(16.0, 18.0);
        let frame = egui::Rect::from_min_size(at, galley.size()).expand2(egui::vec2(6.0, 3.0));
        painter.rect(
            frame,
            4.0,
            ui.visuals().window_fill.gamma_multiply(0.92),
            ui.visuals().window_stroke,
            egui::StrokeKind::Outside,
        );
        painter.galley(at, galley, ui.visuals().strong_text_color());
    }

    /// The right-click menu for what has the focus (set by the right-click).
    pub(super) fn viewport_menu(&mut self, ui: &mut egui::Ui) {
        let mut cmd: Option<Command> = None;
        let mut act: Option<Act> = None;
        let mut menu: Option<super::objmenu::MenuAct> = None;
        // What the menu is for, as the trees name it: the selection when
        // the thing clicked is in it.
        let sel = &self.automation.state.selection;
        let keys: Vec<SelKey> = match self.focus {
            Focus::Object(id) if sel.objects.len() > 1 && sel.objects.contains(&id) => {
                sel.objects.iter().map(|&o| SelKey::Object(o)).collect()
            }
            Focus::Object(id) => vec![SelKey::Object(id)],
            Focus::Target(id) if sel.targets.len() > 1 && sel.targets.contains(&id) => {
                sel.targets.iter().map(|&t| SelKey::Target(t)).collect()
            }
            Focus::Target(id) => vec![SelKey::Target(id)],
            Focus::Cell => self.cell_ui.picked_key().into_iter().collect(),
            Focus::Multi => sel.keys(),
            Focus::None => Vec::new(),
        };
        let tool_items = |ui: &mut egui::Ui, cmd: &mut Option<Command>, tools: &[Tool]| {
            for &t in tools {
                item(ui, cmd, Command::Tool(t), t.label(), true);
            }
        };
        match self.focus {
            Focus::Object(id) => {
                let Some(obj) = self.automation.state.station.object(id) else {
                    return;
                };
                let (name, kind, mode) = (obj.name.clone(), obj.kind, obj.display.mode);
                ui.label(egui::RichText::new(name).strong());
                ui.separator();
                tool_items(ui, &mut cmd, &[Tool::Move, Tool::Rotate, Tool::Scale]);
                let movable = matches!(
                    kind,
                    ObjectKind::Part
                        | ObjectKind::Fixture
                        | ObjectKind::Obstacle
                        | ObjectKind::WorkObject
                );
                if !movable {
                    item(ui, &mut cmd, Command::MoveWindow, tw(W::MoveWinOpen), false);
                }
                ui.separator();
                ui.menu_button(te(E::CtxDisplay), |ui| {
                    for m in MODES {
                        if ui.radio(mode == m, Self::mode_label(m)).clicked() {
                            act = Some(Act::Mode(m));
                        }
                    }
                });
                let hide = ui.button(te(E::CtxHide));
                self.marks.insert(MARK_CTX_HIDE, hide.rect);
                if hide.clicked() {
                    act = Some(Act::Hide);
                }
                if ui.button(te(E::CtxShowOnly)).clicked() {
                    act = Some(Act::ShowOnly);
                }
                ui.separator();
                // Everything a part or work object can do (`objmenu`); its
                // Program a plate… programs the face right-clicked here.
                if let Some(chosen) = self.menu_for_keys(ui, &keys) {
                    menu = match chosen {
                        Some(super::objmenu::MenuAct::Plate(_))
                            if matches!(kind, ObjectKind::Part | ObjectKind::Fixture)
                                && self.menu_pick.is_some() =>
                        {
                            act = Some(Act::Plate);
                            None
                        }
                        other => other,
                    };
                }
            }
            Focus::Target(id) => {
                let name = self
                    .automation
                    .state
                    .subject_name(crate::transform::Subject::Target(id));
                ui.label(egui::RichText::new(name).strong());
                ui.separator();
                tool_items(ui, &mut cmd, &[Tool::Move, Tool::Rotate]);
                item(
                    ui,
                    &mut cmd,
                    Command::FitSelected,
                    tr(Text::FitSelected),
                    true,
                );
                ui.separator();
                // Everything a target can do (`objmenu`).
                if let Some(chosen) = self.menu_for_keys(ui, &keys) {
                    menu = chosen;
                }
            }
            Focus::Cell => {
                if let Some(s) = self.gizmo_subject() {
                    let name = self.automation.state.subject_name(s);
                    ui.label(egui::RichText::new(name).strong());
                    ui.separator();
                }
                tool_items(ui, &mut cmd, &[Tool::Move, Tool::Rotate]);
                item(
                    ui,
                    &mut cmd,
                    Command::FitSelected,
                    tr(Text::FitSelected),
                    true,
                );
                ui.separator();
                // The backup's target, move or routine: its own menu.
                match self.menu_for_keys(ui, &keys) {
                    Some(chosen) => menu = chosen,
                    None => {
                        let movable = !self.move_items().is_empty();
                        item(
                            ui,
                            &mut cmd,
                            Command::MoveWindow,
                            tw(W::MoveWinOpen),
                            movable,
                        );
                        item(ui, &mut cmd, Command::AlignFrame, tw(W::MenuAlign), movable);
                    }
                }
            }
            Focus::Multi => {
                let summary = self.automation.state.selection.summary();
                ui.label(egui::RichText::new(summary).strong());
                ui.separator();
                // All of one kind: that kind's menu, on all of them.
                if let Some(chosen) = self.menu_for_keys(ui, &keys) {
                    ui.separator();
                    item(ui, &mut cmd, Command::Escape, tw(W::MultiSelClear), true);
                    if let Some(m) = chosen {
                        self.run_menu(m);
                    }
                    if let Some(c) = cmd {
                        self.menu_act(ui.ctx(), Act::Run(c));
                    }
                    return;
                }
                let movable = !self.move_items().is_empty();
                item(
                    ui,
                    &mut cmd,
                    Command::MoveWindow,
                    tw(W::MoveWinOpen),
                    movable,
                );
                item(ui, &mut cmd, Command::AlignFrame, tw(W::MenuAlign), movable);
                item(
                    ui,
                    &mut cmd,
                    Command::FitSelected,
                    tr(Text::FitSelected),
                    true,
                );
                if !self.automation.state.selection.objects.is_empty() {
                    item(ui, &mut cmd, Command::Hide, te(E::CtxHide), true);
                }
                ui.separator();
                clip_items(ui, &mut cmd, self.can_copy());
                item(ui, &mut cmd, Command::Delete, te(E::MenuDelete), true);
                ui.separator();
                item(ui, &mut cmd, Command::Escape, tw(W::MultiSelClear), true);
            }
            Focus::None => {
                item(ui, &mut cmd, Command::FitAll, te(E::FitAllHint), true);
                ui.menu_button(te(E::CtxViews), |ui| {
                    for v in VIEWS {
                        item(ui, &mut cmd, Command::View(v), view_label(v), true);
                    }
                    ui.separator();
                    let mut ortho = self.automation.state.camera.orthographic;
                    if ui.checkbox(&mut ortho, tw(W::MenuProjection)).clicked() {
                        cmd = Some(Command::ToggleProjection);
                    }
                });
                ui.separator();
                item(ui, &mut cmd, Command::Paste, tw(W::MenuPaste), true);
                item(ui, &mut cmd, Command::ImportPart, te(E::MenuImport), true);
                item(
                    ui,
                    &mut cmd,
                    Command::Tool(Tool::Place),
                    Tool::Place.label(),
                    true,
                );
            }
        }
        // Measure: from the point right-clicked, or any kind.
        ui.separator();
        let mut measure_kind = None;
        let mut from_here = false;
        ui.menu_button(tw(W::MeasureTitle), |ui| {
            if self.menu_pick.is_some() && ui.button(tw(W::MeasureFromHere)).clicked() {
                from_here = true;
                ui.close();
            }
            for k in crate::measure::Kind::ALL {
                if ui
                    .button(k.label())
                    .on_hover_text(super::measurewin::kind_tip(k))
                    .clicked()
                {
                    measure_kind = Some(k);
                    ui.close();
                }
            }
        });
        if let Some(k) = measure_kind {
            self.open_measure(k);
        }
        if from_here && let Some((pixel, vp)) = self.menu_pick {
            if self.measure.is_none() {
                self.open_measure(crate::measure::Kind::Distance);
            }
            self.measure_click(pixel, vp);
        }
        let hidden = self
            .automation
            .state
            .station
            .objects()
            .iter()
            .any(|o| !o.display.visible);
        if hidden {
            ui.separator();
            if ui.button(te(E::CtxShowAll)).clicked() {
                act = Some(Act::ShowAll);
            }
        }
        if let Some(c) = cmd {
            act = Some(Act::Run(c));
        }
        if let Some(a) = act {
            self.menu_act(ui.ctx(), a);
        }
        if let Some(m) = menu {
            self.run_menu(m);
        }
    }

    fn menu_act(&mut self, ctx: &egui::Context, act: Act) {
        // Display, Hide and Show only act on every selected part when the
        // part right-clicked is one of them, through the engine.
        let subjects = match self.focus {
            Focus::Object(id) => self.display_subjects(id),
            _ => Vec::new(),
        };
        match act {
            Act::Run(c) => self.run_command(ctx, c),
            Act::Mode(m) => self.set_display_mode(&subjects, m),
            Act::Hide => {
                if !subjects.is_empty() {
                    self.hide_parts(&subjects);
                }
            }
            Act::ShowOnly => self.show_only_parts(&subjects),
            Act::ShowAll => self.show_everything(),
            Act::Plate => {
                if let Some((pixel, vp)) = self.menu_pick {
                    self.program_plate_at(pixel, vp);
                }
            }
        }
    }
}

// ---- Scripted pointer (`--demo-menu`) ---------------------------------------

/// The menus `--demo-menu` can open.
/// `complete`: the Code tab's completion list (with `--ribbon code`).
/// `measure`: the Measure tool with kept measurements (an angle, a closed
/// chain, a clearance from the TCP) and a live distance, made through the
/// engine. `lines`: View ▸ Lines bold and vivid, a path selected.
/// `collisions`: the default tool on the demo's robot, a block in its way,
/// the demo's run checked by itself in the background, playback paused in
/// the first contact (the tool and the block tinted, the cross, the label).
/// `snap`, `snaprim`: the Place tool's snap preview near the plate's
/// corner, near the STEP plate's hole rim.
/// `align`, `alignpath`: Align to a frame with its preview (nothing
/// applied). `tostation`: the code edited, then Code → Station (with
/// `--ribbon code`). `plate`: Program a plate, then a real click on the
/// STEP plate's top face programs it. `platemenu`: the plate's right-click
/// menu (Program this plate). `movewin`: the Move window with an offset
/// typed and its see-through preview. `confghost`: the robot see-through
/// in another configuration. `treeshift`: a Shift range of moves in the
/// tree. `simman`: two runs in the Simulations card, the trace fading.
/// `pathmenu`: a path's right-click menu in the tree (station or backup).
/// `console`: the Command line after a few commands. `repeat`: Repeat
/// path with its see-through copies. `dupask`: Duplicate's question.
/// `multitargets`: three targets selected (their batch section).
/// `tasks`: a staged background task in the status bar. `delpath` /
/// `deltargets`: the delete questions. `paste`: the Paste window (a path,
/// from one frame onto another). `platealign`: Program a plate with its
/// targets aligned. `selecttargets`: a path's menu ▸ Select its targets
/// (the menu's own action). `rename`: the Rename window on a path.
/// `dragcalls`: two paths selected, one dragged onto a third (both are
/// called). `inlinerename`: a path renamed in place (a click, a slow
/// second click on its name, typing, Tab to the next path, typing).
/// `inlinebad`: a name with a problem while typing. `batchrename`: the
/// Rename window on every path and their targets. `opacity`: the plate's
/// Opacity slider in Properties dragged with the pointer (one `display.set`
/// in the Command line when the button comes up). `io`: the Simulation ▸
/// I/O tab with signals, scripted inputs and a run (station or backup).
/// `assistantmd`: an answer of the assistant as Markdown (a heading, a
/// list, a RAPID block with Copy and Open in Code tab) under its tool
/// rows, folded to one line each. `viewref`: the 3D scene alone, the
/// station `station.new table=true` builds from the iso side at 1280 x 800
/// pixels (the reference picture of `view` without the window).
/// `controller`: the Controller tab during a live run of what is open
/// (station or backup), a value watched.
/// `aiskills`: the assistant loads a built-in skill (its tool row in the
/// panel) and Preferences open at Skills.
/// `aiagents`: in Auto mode the assistant asks two subagents in one turn;
/// both rows work at once and each answers.
/// `aihooks`: two hooks in memory (a blocking program check before every
/// export, `measure.list` after every run), a run of the station, the
/// Command line with the hook's line, Preferences open at Hooks.
/// `welcome`: the welcome card as a first start shows it (a verification
/// run shows it only for this). `sample`: PlasmaCut-01 opened as File >
/// Open sample station opens it, before `--demo-sim` runs it.
/// `airemember`: in Ask mode the assistant asks to remember a rule of the
/// user's; its Remember card waits over the 3D view.
pub const DEMO_MENUS: [&str; 58] = [
    "context",
    "recent",
    "hover",
    "hide",
    "complete",
    "measure",
    "collisions",
    "dragcall",
    "unsaved",
    "recover",
    "clip",
    "snap",
    "snaprim",
    "align",
    "alignpath",
    "tostation",
    "treetoggle",
    "ortho",
    "plate",
    "platemenu",
    "movewin",
    "confghost",
    "treeshift",
    "simman",
    "pathmenu",
    "console",
    "repeat",
    "dupask",
    "multitargets",
    "tasks",
    "delpath",
    "deltargets",
    "paste",
    "platealign",
    "selecttargets",
    "rename",
    "dragcalls",
    "lines",
    "inlinerename",
    "inlinebad",
    "batchrename",
    "aicard",
    "aiask",
    "aisetup",
    "assistant",
    "assistantauto",
    "assistantmd",
    "aiproviders",
    "opacity",
    "io",
    "viewref",
    "controller",
    "aiskills",
    "aiagents",
    "aihooks",
    // The first run (REL-a5).
    "welcome",
    "sample",
    // The assistant's memory (M8-5a2).
    "airemember",
];

/// One scripted pointer event, at a place the UI reports while it lays
/// itself out (`OpenStationApp::marks`).
#[derive(Debug, Clone, Copy)]
enum Step {
    /// Move the pointer to the mark's centre.
    Hover(&'static str),
    /// Press and release a button there.
    Click(&'static str, egui::PointerButton),
    /// Press on the first mark, move to the second in steps, release
    /// there (drag and drop).
    Drag(&'static str, &'static str),
    /// A primary click 7 points in from the mark's left edge (a tree row's
    /// triangle).
    ClickLeft(&'static str),
    /// A primary click on a tree row's name (50 points in).
    ClickName(&'static str),
    /// Nothing for this long, s (egui time).
    Wait(f64),
    /// Typed text.
    Type(&'static str),
    /// A key pressed and released.
    Key(egui::Key, egui::Modifiers),
    /// Press `button` (with `modifiers` held) at the 3D view's centre, move
    /// `px_per_frame` sideways every frame (the direction turns every 60
    /// frames, so the view stays on the scene), release after `frames`
    /// moves or when [`DemoPointer::stop_orbit`] asks: a turn of the view
    /// through the real input path (the perf check's orbit). Needs no mark.
    Orbit {
        button: egui::PointerButton,
        modifiers: egui::Modifiers,
        px_per_frame: f32,
        frames: u32,
    },
}

/// A short scripted pointer sequence (dev, verification screenshots): real
/// events through eframe's input hook, one per frame, each waiting until
/// the UI has laid out its mark.
#[derive(Debug, Clone, Default)]
pub(super) struct DemoPointer {
    steps: Vec<Step>,
    /// Index of the next step; a click takes three frames.
    next: usize,
    phase: u8,
    /// When the last event was sent (egui time, s): menus open and fade
    /// in after it.
    sent_at: Option<f64>,
    /// Where the script put the pointer last.
    at: Option<egui::Pos2>,
    /// When a Wait step began.
    wait_from: Option<f64>,
    /// Moves an Orbit step has made.
    orbit_moves: u32,
    /// An Orbit step releases at its next frame.
    orbit_stop: bool,
}

/// How long a menu takes to open and fade in fully, s.
const MENU_SETTLE_S: f64 = 0.6;

/// Viewport mark: where the selected part is on screen (or the view's
/// centre).
pub(super) const MARK_SUBJECT: &str = "viewport-subject";
/// Viewport mark: the first part or fixture that is not selected (or the
/// view's centre).
pub(super) const MARK_OTHER: &str = "viewport-other";
/// The File menu button.
pub(super) const MARK_FILE: &str = "menu-file";
/// The Open recent entry inside the File menu.
pub(super) const MARK_RECENT: &str = "menu-file-recent";
/// The right-click menu's Hide entry.
const MARK_CTX_HIDE: &str = "context-hide";
/// The Paths & targets tree: the first path's header …
pub(super) const MARK_TREE_PATH0: &str = "tree-path-0";
/// … and the second's.
pub(super) const MARK_TREE_PATH1: &str = "tree-path-1";
/// Viewport mark: on the selected part's top face near a corner (the
/// scripted snap hover).
pub(super) const MARK_NEAR_CORNER: &str = "viewport-near-corner";
/// Viewport mark: on the selected part's top face just outside its
/// largest hole rim.
pub(super) const MARK_NEAR_RIM: &str = "viewport-near-rim";
/// Properties ▸ Display: on the Opacity slider near its right end …
pub(super) const MARK_OPACITY_FROM: &str = "props-opacity-from";
/// … and near its left end.
pub(super) const MARK_OPACITY_TO: &str = "props-opacity-to";
/// Frames a scripted drag takes from press to release.
const DRAG_FRAMES: u8 = 12;

impl DemoPointer {
    pub(super) fn for_menu(menu: &str) -> Option<Self> {
        let steps = match menu {
            "context" => vec![
                Step::Hover(MARK_SUBJECT),
                Step::Click(MARK_SUBJECT, egui::PointerButton::Secondary),
            ],
            "recent" => vec![
                Step::Click(MARK_FILE, egui::PointerButton::Primary),
                Step::Hover(MARK_RECENT),
            ],
            "hover" => vec![Step::Hover(MARK_OTHER)],
            // Measuring is on from the start: two clicks, two parts.
            // The pointer over another part: the snap under it, the
            // finished distance staying.
            "measure" => vec![Step::Hover(MARK_OTHER)],
            // Right-click the selected part, then Hide: it goes and the
            // status bar says so.
            "hide" => vec![
                Step::Hover(MARK_SUBJECT),
                Step::Click(MARK_SUBJECT, egui::PointerButton::Secondary),
                Step::Click(MARK_CTX_HIDE, egui::PointerButton::Primary),
            ],
            // Drag the first path onto the second: it calls it.
            "dragcall" | "dragcalls" => vec![Step::Drag(MARK_TREE_PATH0, MARK_TREE_PATH1)],
            // Hover where the Place tool would snap.
            "snap" => vec![Step::Hover(MARK_NEAR_CORNER)],
            "snaprim" => vec![Step::Hover(MARK_NEAR_RIM)],
            // A click on a path row's triangle in the Paths & targets tree.
            "treetoggle" => vec![Step::ClickLeft(MARK_TREE_PATH1)],
            // A right-click on a path row: its menu.
            "pathmenu" => vec![
                Step::Hover(MARK_TREE_PATH1),
                Step::Click(MARK_TREE_PATH1, egui::PointerButton::Secondary),
            ],
            // Program a plate is armed: one click on the plate's face.
            "plate" => vec![
                Step::Hover(MARK_NEAR_RIM),
                Step::Click(MARK_NEAR_RIM, egui::PointerButton::Primary),
            ],
            "platemenu" => vec![
                Step::Hover(MARK_NEAR_RIM),
                Step::Click(MARK_NEAR_RIM, egui::PointerButton::Secondary),
            ],
            // A click selects the path, a slow second click on its name
            // opens it for typing; Tab renames it and goes to the next.
            "inlinerename" => vec![
                Step::ClickName(MARK_TREE_PATH0),
                Step::Wait(0.7),
                Step::ClickName(MARK_TREE_PATH0),
                Step::Wait(0.6),
                Step::Type("Cut_Front"),
                Step::Key(egui::Key::Tab, egui::Modifiers::NONE),
                Step::Wait(0.3),
                Step::Type("Cut_Back"),
            ],
            "inlinebad" => vec![
                Step::ClickName(MARK_TREE_PATH1),
                Step::Wait(0.7),
                Step::ClickName(MARK_TREE_PATH1),
                Step::Wait(0.6),
                Step::Type("2nd cut"),
            ],
            // The selected part's Opacity slider dragged from high to low.
            "opacity" => vec![Step::Drag(MARK_OPACITY_FROM, MARK_OPACITY_TO)],
            _ => return None,
        };
        Some(Self {
            steps,
            ..Self::default()
        })
    }

    /// One [`Step::Orbit`].
    pub(super) fn orbit(
        button: egui::PointerButton,
        modifiers: egui::Modifiers,
        px_per_frame: f32,
        frames: u32,
    ) -> Self {
        Self {
            steps: vec![Step::Orbit {
                button,
                modifiers,
                px_per_frame,
                frames,
            }],
            ..Self::default()
        }
    }

    /// An Orbit step under way releases the button at its next frame.
    pub(super) fn stop_orbit(&mut self) {
        self.orbit_stop = true;
    }

    /// A step still to come aims at a mark the UI lays out (a turn of the
    /// view, a wait, typing or a key needs none). Only then are the 3D
    /// view's marks worked out, which takes the selected part's exact
    /// bounds: a frame nobody scripts pays nothing for them.
    pub(super) fn reads_marks(&self) -> bool {
        self.steps.iter().skip(self.next).any(|s| {
            !matches!(
                s,
                Step::Orbit { .. } | Step::Wait(_) | Step::Type(_) | Step::Key(..)
            )
        })
    }

    /// Every event sent (no settling time, unlike [`DemoPointer::done`]).
    pub(super) fn finished(&self) -> bool {
        self.next >= self.steps.len()
    }

    /// All events sent and the menu has had time to open (`now`: egui
    /// time, s).
    pub(super) fn done(&self, now: f64) -> bool {
        // Without a clock (no time in the input) there is nothing to wait
        // on.
        self.next >= self.steps.len() && self.sent_at.is_none_or(|t| now - t >= MENU_SETTLE_S)
    }

    /// Where the script put the pointer last (screen points), once it has
    /// moved it.
    pub(super) fn at(&self) -> Option<egui::Pos2> {
        self.at
    }

    /// The script drags the Opacity slider: Properties keeps its Display
    /// section open for it.
    pub(super) fn drags_opacity(&self) -> bool {
        self.steps
            .iter()
            .any(|s| matches!(s, Step::Drag(MARK_OPACITY_FROM, _)))
    }
}

impl OpenStationApp {
    /// Feed the next scripted event, once the UI has laid out its target.
    pub(super) fn demo_pointer_events(&mut self, raw: &mut egui::RawInput) {
        let before = raw.events.len();
        self.demo_pointer_step(raw);
        // The scripted pointer stays where the script put it: the real
        // mouse, wherever it is on the desktop the window opened on, does
        // not move it (a move of its own comes last and wins).
        if raw.events.len() == before
            && let Some(at) = self.demo_pointer.as_ref().and_then(|d| d.at)
        {
            raw.events.push(egui::Event::PointerMoved(at));
        }
    }

    fn demo_pointer_step(&mut self, raw: &mut egui::RawInput) {
        if self.frames < 3 {
            return;
        }
        let Some(d) = self.demo_pointer.as_mut() else {
            return;
        };
        let Some(&step) = d.steps.get(d.next) else {
            return;
        };
        // Steps that need no place on screen.
        match step {
            Step::Wait(s) => {
                let (Some(now), from) = (raw.time, d.wait_from) else {
                    d.next += 1;
                    return;
                };
                match from {
                    None => d.wait_from = Some(now),
                    Some(f) if now - f >= s => {
                        d.wait_from = None;
                        d.next += 1;
                    }
                    Some(_) => {}
                }
                return;
            }
            Step::Type(text) => {
                raw.events.push(egui::Event::Text(text.to_owned()));
                d.sent_at = raw.time;
                d.next += 1;
                return;
            }
            Step::Key(key, modifiers) => {
                let event = |pressed| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                };
                raw.events.push(event(d.phase == 0));
                d.sent_at = raw.time;
                d.phase += 1;
                if d.phase == 2 {
                    d.phase = 0;
                    d.next += 1;
                }
                return;
            }
            Step::Orbit {
                button,
                modifiers,
                px_per_frame,
                frames,
            } => {
                let view = self.viewport_rect;
                if !view.is_positive() {
                    return;
                }
                // egui keeps the keys held from `ModifiersChanged` events.
                let keys = !modifiers.is_none();
                let event = |pos, pressed| egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                };
                let at = d.at.unwrap_or_else(|| view.center());
                match d.phase {
                    0 => {
                        let c = view.center();
                        raw.events.push(egui::Event::PointerMoved(c));
                        d.at = Some(c);
                        d.orbit_moves = 0;
                        d.orbit_stop = false;
                        d.phase = 1;
                    }
                    1 => {
                        if keys {
                            raw.events.push(egui::Event::ModifiersChanged(modifiers));
                        }
                        raw.events.push(event(at, true));
                        d.phase = 2;
                    }
                    _ if d.orbit_moves >= frames || d.orbit_stop => {
                        raw.events.push(event(at, false));
                        if keys {
                            raw.events
                                .push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
                        }
                        d.phase = 0;
                        d.orbit_stop = false;
                        d.next += 1;
                    }
                    _ => {
                        let sign = if (d.orbit_moves / 60) % 2 == 0 {
                            1.0
                        } else {
                            -1.0
                        };
                        let to = at + egui::vec2(sign * px_per_frame, 0.0);
                        raw.events.push(egui::Event::PointerMoved(to));
                        d.at = Some(to);
                        d.orbit_moves += 1;
                    }
                }
                d.sent_at = raw.time;
                return;
            }
            _ => {}
        }
        let mark = match step {
            Step::Hover(m)
            | Step::Click(m, _)
            | Step::Drag(m, _)
            | Step::ClickLeft(m)
            | Step::ClickName(m) => m,
            Step::Wait(_) | Step::Type(_) | Step::Key(..) | Step::Orbit { .. } => return,
        };
        let Some(rect) = self.marks.get(mark) else {
            return;
        };
        d.sent_at = raw.time;
        let pos = match step {
            Step::ClickLeft(_) => egui::pos2(rect.left() + 7.0, rect.center().y),
            Step::ClickName(_) => egui::pos2(rect.left() + 50.0, rect.center().y),
            _ => rect.center(),
        };
        d.at = Some(match step {
            Step::Drag(_, to) => self.marks.get(to).map_or(rect.center(), |r| r.center()),
            _ => pos,
        });
        if let Step::Drag(_, to) = step {
            let Some(end) = self.marks.get(to).map(|r| r.center()) else {
                return;
            };
            let button = |at, pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            match d.phase {
                0 => raw.events.push(egui::Event::PointerMoved(pos)),
                1 => raw.events.push(button(pos, true)),
                p if p < DRAG_FRAMES => {
                    let u = f32::from(p - 1) / f32::from(DRAG_FRAMES - 2);
                    raw.events
                        .push(egui::Event::PointerMoved(pos + (end - pos) * u));
                }
                _ => raw.events.push(button(end, false)),
            }
            d.phase += 1;
            if d.phase > DRAG_FRAMES {
                d.phase = 0;
                d.next += 1;
            }
            return;
        }
        match step {
            Step::Hover(_) => {
                raw.events.push(egui::Event::PointerMoved(pos));
                d.next += 1;
            }
            Step::Drag(..) | Step::Wait(_) | Step::Type(_) | Step::Key(..) | Step::Orbit { .. } => {
            }
            Step::Click(..) | Step::ClickLeft(_) | Step::ClickName(_) => {
                let button = match step {
                    Step::Click(_, b) => b,
                    _ => egui::PointerButton::Primary,
                };
                let event = |pressed| egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                match d.phase {
                    0 => raw.events.push(egui::Event::PointerMoved(pos)),
                    1 => raw.events.push(event(true)),
                    _ => raw.events.push(event(false)),
                }
                d.phase += 1;
                if d.phase == 3 {
                    d.phase = 0;
                    d.next += 1;
                }
            }
        }
    }
}

/// The reference scene's 3D view, pixels: the size `view` without the
/// window draws at ([`crate::render::offscreen::DRAW_W`]).
pub(super) const VIEW_REF_SIZE: egui::Vec2 = egui::vec2(
    crate::render::offscreen::DRAW_W as f32,
    crate::render::offscreen::DRAW_H as f32,
);

impl OpenStationApp {
    /// `--demo-menu viewref`: the station `station.new table=true` builds,
    /// seen from the iso side with the camera a new station has (as `view
    /// view=iso` without the window sees it); the window then draws the 3D
    /// scene alone ([`OpenStationApp::view_ref_frame`]).
    pub(super) fn view_ref_scene(&mut self) {
        let _ = self.run_call(&crate::api::Call::new("station.new").with("table", "true"));
        self.automation.state.camera.set_preset(ViewPreset::Iso);
        self.view_ref = true;
    }

    /// The reference scene's frame: one pixel a point, the 3D view at
    /// [`VIEW_REF_SIZE`] in the window's top-left corner, painted as the 3D
    /// view paints it (the background, then the scene) and nothing over it:
    /// no gizmo, no labels, no triad, no hover. Its picture is the
    /// reference of the headless view's test (`tests/headless_view.rs`).
    pub(super) fn view_ref_frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if (ctx.pixels_per_point() - 1.0).abs() > f32::EPSILON {
            ctx.set_pixels_per_point(1.0);
            ctx.request_repaint();
        }
        let rect = egui::Rect::from_min_size(ui.max_rect().min, VIEW_REF_SIZE);
        ui.allocate_rect(rect, egui::Sense::hover());
        if !self.renderer_ok || ctx.will_discard() {
            return;
        }
        let vp = DVec2::new(f64::from(rect.width()), f64::from(rect.height()));
        let frame = self.build_frame(vp);
        // As the 3D view paints its gradient behind the scene.
        if self.settings.gradient() {
            let (top, bottom) = super::keys::viewport_gradient(self.settings.theme());
            let mut mesh = egui::Mesh::default();
            mesh.colored_vertex(rect.left_top(), top);
            mesh.colored_vertex(rect.right_top(), top);
            mesh.colored_vertex(rect.right_bottom(), bottom);
            mesh.colored_vertex(rect.left_bottom(), bottom);
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            ui.painter().add(egui::Shape::mesh(mesh));
        }
        ui.painter()
            .add(eframe::egui_wgpu::Callback::new_paint_callback(
                rect,
                crate::render::SceneCallback { frame },
            ));
    }
}

/// Cut, Copy, Paste and Duplicate in a right-click menu.
fn clip_items(ui: &mut egui::Ui, cmd: &mut Option<Command>, on: bool) {
    item(ui, cmd, Command::Cut, tw(W::MenuCut), on);
    item(ui, cmd, Command::Copy, tw(W::MenuCopy), on);
    item(ui, cmd, Command::Paste, tw(W::MenuPaste), true);
    item(ui, cmd, Command::Duplicate, tw(W::MenuDuplicate), on);
    ui.separator();
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::ui::Startup;
    use crate::ui::testkit::Headless;

    #[test]
    fn only_a_script_step_still_to_come_asks_for_the_3d_views_marks() {
        // Steps that aim at a mark, until they are sent.
        let mut hover = DemoPointer::for_menu("hover").unwrap();
        assert!(hover.reads_marks());
        hover.next = hover.steps.len();
        assert!(!hover.reads_marks());
        // A wait or typing first: the mark step after it still counts.
        let mut rename = DemoPointer::for_menu("inlinerename").unwrap();
        rename.next = 1;
        assert!(rename.reads_marks());
        rename.next = rename.steps.len() - 1;
        assert!(!rename.reads_marks());
        // A turn of the view aims at none.
        let orbit =
            DemoPointer::orbit(egui::PointerButton::Primary, egui::Modifiers::NONE, 8.0, 30);
        assert!(!orbit.reads_marks());
    }

    #[test]
    fn the_reference_scene_paints_the_scene_last_and_nothing_over_it() {
        // The reference picture of `view` without the window is the 3D
        // scene alone: the background, then the scene's paint callback, and
        // nothing painted after it (what is painted later lies over the 3D
        // picture in the real window, which this harness cannot see).
        let src = include_str!("context.rs");
        let start = src.find("fn view_ref_frame(").expect("the reference frame");
        let body = &src[start..];
        let body = &body[..body.find("\n    }\n").expect("its end")];
        let background = body.find("egui::Shape::mesh(mesh)").expect("the gradient");
        let scene = body.find("new_paint_callback(").expect("the scene");
        assert!(background < scene, "{background} before {scene}");
        assert_eq!(body.matches("painter()").count(), 2, "{body}");
        assert!(!body[scene..].contains(".add("), "nothing over the scene");
    }

    #[test]
    fn the_reference_scene_is_the_table_station_from_the_iso_side() {
        // GIVEN `--demo-menu viewref`.
        let mut h = Headless::new(Startup {
            demo_menu: Some("viewref".to_owned()),
            ..Startup::default()
        });
        // WHEN frames are drawn (no renderer here: nothing is painted).
        h.frames(3);
        // THEN the window shows the 3D scene alone, of the station
        // `station.new table=true` builds, with a new station's camera
        // turned to the iso side, as `view view=iso` sees it headless.
        assert!(h.app.view_ref);
        let state = &h.app.automation.state;
        assert!(state.object_by_name("Table").is_ok());
        assert!(state.robot.is_some());
        let mut iso = viewport::camera::Camera::default();
        iso.set_preset(ViewPreset::Iso);
        assert_eq!(
            (
                state.camera.target,
                state.camera.yaw(),
                state.camera.pitch()
            ),
            (iso.target, iso.yaw(), iso.pitch())
        );
        assert_eq!(state.camera.distance(), iso.distance());
        assert!(h.app.marks.is_empty(), "no panel was laid out");
    }

    #[test]
    fn a_frame_nobody_scripts_works_out_no_3d_view_marks() {
        // GIVEN the demo station, no script.
        let mut h = Headless::new(Startup::default());
        // WHEN frames are drawn.
        h.frames(4);
        // THEN the 3D view's marks (one takes the selected part's exact
        // bounds) are not worked out …
        assert!(!h.app.marks.contains_key(MARK_SUBJECT));
        assert!(!h.app.marks.contains_key(MARK_OTHER));
        // … until a script aims at one.
        h.app.demo_pointer = DemoPointer::for_menu("snap");
        h.frames(1);
        assert!(h.app.marks.contains_key(MARK_SUBJECT));
        assert!(h.app.marks.contains_key(MARK_OTHER));
    }
}
