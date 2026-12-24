//! The window without a window: tests drive the real [`OpenStationApp`]
//! frame by frame, with real egui events, and no GPU, no native window
//! and nothing of the user's touched.
//!
//! This is the window-test level `docs/testing.md` names before
//! screenshots: menus, right-click menus, hover, the Command line and what
//! the 3D view would draw. Everything later packages need to drive the
//! window goes here as a small method, rather than into a second harness.
//!
//! ```no_run
//! use openstation_app::ui::{Startup, testkit::Headless};
//! let mut h = Headless::new(Startup::default());
//! h.frames(10);
//! assert!(h.status().starts_with("Ready."));
//! h.run("display.set objects=Plate mode=wireframe").unwrap();
//! assert!(h.run_demo("context", 600)); // the right-click menu, by pointer
//! ```
//!
//! How it works: eframe's hidden test constructors
//! (`CreationContext::_new_kittest`, `Frame::_new_kittest`, eframe 0.38,
//! `epi.rs`) build the app as `main` does, with no wgpu state, so the 3D
//! view paints "renderer missing" after its picking, hover, menus and
//! scripted-pointer marks (they come first). Each frame calls
//! `raw_input_hook`, then `logic` and `ui` inside `Context::run_ui`, as
//! eframe's own loop does. A bare `egui::Context` embeds undocked
//! sections as windows inside the root (egui's default), so they need no
//! native window either. The constructors are `#[doc(hidden)]` in eframe:
//! an eframe upgrade may change them, and these tests are the first place
//! that would show it.
//!
//! The app runs as [`SmokeMode::Headless`]: settings, Open recent and the
//! process templates are in memory; no autosave, no system clipboard, no
//! local API or MCP server, no screenshot, no file dialogs.

use super::context::DemoPointer;
use super::objmenu::{self, MenuAct};
use super::{OpenStationApp, SmokeMode, Startup};
use crate::api::{ApiError, Call, Outcome};
use crate::render::SceneFrame;
use crate::selection::SelKey;
use eframe::App as _;
use eframe::egui;
use glam::DVec2;
use std::time::{Duration, Instant};

pub use super::objmenu::{MoveEntry, PathEntry, TargetEntry};

/// How long [`Headless::settle`] waits for background work at most.
const SETTLE_LIMIT: Duration = Duration::from_secs(120);

/// The window's size, points: the size the verification screenshots use.
pub const SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);

/// Seconds between frames (egui's own default).
const FRAME_S: f64 = 1.0 / 60.0;

/// The real application window, driven by a test.
pub struct Headless {
    ctx: egui::Context,
    frame: eframe::Frame,
    /// The application: its state ([`OpenStationApp::automation`]) can be
    /// read and set between frames.
    pub app: OpenStationApp,
    /// egui time, s.
    t: f64,
    /// What the last frame drew.
    shapes: Vec<egui::epaint::ClippedShape>,
    /// The window's size for the next frames ([`SIZE`] unless set).
    size: egui::Vec2,
    /// Input events for the next frame ([`Headless::click_at`],
    /// [`Headless::type_text`]).
    events: Vec<egui::Event>,
    /// Files dropped on the window with the next frame
    /// ([`Headless::drop_files`]).
    drops: Vec<egui::DroppedFileHandle>,
    /// The widgets the last frame laid out, as a screen reader is told of
    /// them, when that frame asked for them ([`Headless::checkbox`]).
    access: Option<egui::accesskit::TreeUpdate>,
}

/// A check box as the window laid it out ([`Headless::checkbox`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckState {
    /// It shows a tick.
    pub ticked: bool,
    /// It can be clicked (not greyed out).
    pub enabled: bool,
}

/// A file dropped by a test: its path, read when egui asks.
#[derive(Debug)]
struct TestDrop(std::path::PathBuf);

impl egui::DroppedFile for TestDrop {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

impl Headless {
    /// The app as `main` builds it from these flags (`startup.smoke` is
    /// always [`SmokeMode::Headless`]). Flags that set up a scene (for
    /// example `demo_menu: Some("hide")` selects the plate) do so here;
    /// no frame has run yet.
    #[must_use]
    pub fn new(startup: Startup) -> Self {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let app = OpenStationApp::new(
            &cc,
            Startup {
                smoke: SmokeMode::Headless,
                ..startup
            },
        );
        Self {
            ctx,
            frame: eframe::Frame::_new_kittest(),
            app,
            t: 0.0,
            shapes: Vec::new(),
            size: SIZE,
            events: Vec::new(),
            drops: Vec::new(),
            access: None,
        }
    }

    /// Drop these files on the window, as the system does when the user
    /// lets go of them over it (one frame).
    pub fn drop_files(&mut self, paths: &[std::path::PathBuf]) {
        self.drops = paths
            .iter()
            .map(|p| -> egui::DroppedFileHandle { std::sync::Arc::new(TestDrop(p.clone())) })
            .collect();
        self.frames(1);
    }

    /// The id of the Assistant panel's input, for [`Headless::type_into`]
    /// (Enter there sends, as the user's does).
    #[must_use]
    pub fn assistant_input_field() -> egui::Id {
        super::assistant::input_field()
    }

    /// The pictures attached in the Assistant panel for the next message:
    /// each one's label (`name, w x h, size`).
    #[must_use]
    pub fn assistant_attached(&self) -> Vec<String> {
        self.app.assist.attach.iter().map(|p| p.label()).collect()
    }

    /// The Assistant panel's 3D view button, pressed: a picture of the 3D
    /// view asked for, attached when it comes (no frame is drawn here).
    pub fn attach_view_picture(&mut self) {
        self.app.assist_attach_view();
    }

    /// How many answers the Assistant panel has laid out as Markdown so far
    /// (frames that only show what was laid out add none).
    #[must_use]
    pub fn assistant_markdown_layouts(&self) -> usize {
        self.app.assistant_markdown_layouts()
    }

    /// The window's size for the next frames: a tall window lays out a
    /// long panel whole (egui draws no label outside the window).
    pub fn set_size(&mut self, size: egui::Vec2) {
        self.size = size;
    }

    /// The right dock's width, points, as the user drags its splitter: a
    /// wide one lays a wide table out whole (egui draws nothing outside
    /// the panel).
    pub fn set_right_dock_width(&mut self, width: f32) {
        self.app.dock.right_width = width;
    }

    /// Show the Run tab of what is open, as a click on Simulation does: the
    /// station's Run panel, or an opened backup's Run tab.
    pub fn show_run_tab(&mut self) {
        // Run | I/O is one choice for both (the I/O tab is shared).
        self.app.cell_ui.tab = super::cell::CellTab::Run;
        if self.app.automation.state.cell.is_none() {
            self.app.station_tab = super::StationTab::Simulation;
        }
        self.app.show_properties = true;
    }

    /// Show the Simulation section's I/O tab of what is open, as the
    /// Controller's I/O button does: the same tab for a station and an
    /// opened backup.
    pub fn show_io_tab(&mut self) {
        self.app.show_io_tab();
    }

    /// The id of one of the I/O tab's text fields, for
    /// [`Headless::type_into`]: `add_names`, `add_initial`, `edit_initial`,
    /// `edit_min`, `edit_max`, `edit_bits`, `at_t`, `at_signal`, `at_value`, `react_when`, `react_becomes`,
    /// `react_after`, `react_signal`, `react_value`, `react_n`, `answer`,
    /// `force_signal`, `force_value`.
    #[must_use]
    pub fn io_field(which: &str) -> egui::Id {
        super::io::field(which)
    }

    /// Show the Controller tab's panel (the virtual controller's cards), as
    /// a click on the ribbon's Controller tab does; the same panel for a
    /// station and for an opened backup.
    pub fn show_controller_tab(&mut self) {
        self.app.ribbon = super::ribbon::RibbonTab::Controller;
        self.app.show_properties = true;
    }

    /// Show the Code tab (the program's modules in the editor), as a click
    /// on the ribbon's Code tab does; a station's code is written first
    /// when it has none, as the verification scene does.
    pub fn show_code_tab(&mut self) {
        self.app.set_ribbon(super::ribbon::RibbonTab::Code);
        if self.app.automation.state.cell.is_none() && self.app.automation.state.rapid.is_none() {
            let _ = self.app.automation.state.sync_to_rapid();
        }
    }

    /// Show the Code tab's module `name` (its file name, or that without
    /// its extension). Returns false when no module has the name.
    pub fn show_code_module(&mut self, name: &str) -> bool {
        let modules = self.app.code_modules();
        let Some(i) = modules.iter().position(|(file, _)| {
            file.eq_ignore_ascii_case(name)
                || file
                    .rsplit_once('.')
                    .is_some_and(|(stem, _)| stem.eq_ignore_ascii_case(name))
        }) else {
            return false;
        };
        self.app.code.module = i;
        true
    }

    /// The text the Code tab shows in its editor, typed and not applied
    /// included, to change as typing does.
    pub fn code_text_mut(&mut self) -> Option<&mut String> {
        self.app.code_text_mut()
    }

    /// Where the Code tab marked the controller's pointers in the last
    /// frame: (module shown, program pointer line, motion pointer line,
    /// whether a loaded program's pointers were left out because the text
    /// shown is not the text it was loaded from).
    #[must_use]
    pub fn code_markers(&self) -> (usize, Option<u32>, Option<u32>, bool) {
        let m = self.app.code.markers;
        (m.module, m.pp, m.mp, m.stale)
    }

    /// Choose "Move the program pointer here" in the Code tab editor's
    /// right-click menu on line `line` of the module shown, and run it as
    /// the menu does.
    pub fn code_menu_pp_here(&mut self, line: u32) {
        self.app.code_pp_to_line(line);
        self.frames(1);
    }

    /// Choose "Watch" in the Code tab editor's right-click menu on the name
    /// `name`, and run it as the menu does.
    pub fn code_menu_watch(&mut self, name: &str) {
        self.app.vc_watch(name);
        self.frames(1);
    }

    /// The name of the run the Simulations manager plays (the active
    /// run), if any, and how many earlier runs it keeps.
    #[must_use]
    pub fn simulations(&self) -> (Option<String>, usize) {
        (
            self.app
                .sims
                .active
                .as_ref()
                .map(|(_, label)| label.clone()),
            self.app.sims.parked.len(),
        )
    }

    /// The id of the Controller tab's Watch field, for
    /// [`Headless::type_into`] (Enter there watches the name).
    #[must_use]
    pub fn watch_field() -> egui::Id {
        super::controller::watch_field()
    }

    /// How the live run of the developer flags (`Startup::run_live`) ended,
    /// once it has: the lines `main` prints and whether it failed.
    #[must_use]
    pub fn live_run_end(&self) -> Option<super::LiveRunEnd> {
        self.app.live_run_end().cloned()
    }

    /// Set the station Run tab's speed override slider to `pct`, as a drag
    /// of it does (Program ▸ Simulate runs at it).
    pub fn set_station_run_speed(&mut self, pct: f64) {
        self.app.work.run_speed.0 = pct;
    }

    /// Open the Command line at the bottom of the window, as its shortcut
    /// does.
    pub fn show_console(&mut self) {
        self.app.console.show();
    }

    /// Show a station's Program ▸ RAPID tab (the module text with Check and
    /// Simulate text), as Synchronize to RAPID does after it writes the
    /// code.
    pub fn show_rapid_tab(&mut self) {
        self.app.ribbon = super::ribbon::RibbonTab::Home;
        self.app.station_tab = super::StationTab::Program;
        self.app.program_tab = super::ProgramTab::Rapid;
        self.app.show_properties = true;
    }

    /// Show an opened backup's Program ▸ RAPID tab, as a click on the tab
    /// does: the module shown before, its buffer as it was left.
    pub fn show_backup_text_tab(&mut self) {
        self.app.cell_ui.tab = super::cell::CellTab::Text;
        self.app.show_properties = true;
    }

    /// What an opened backup's RAPID tab holds now, typed but not applied
    /// included.
    pub fn backup_text_buf(&mut self) -> &mut String {
        self.app.cell_ui.text_buf_mut()
    }

    /// Click, with the primary button, the middle of the one text the last
    /// frame drew that reads exactly `text` (a button's caption), as a user
    /// does: move there, press, release. Returns false, clicking nothing,
    /// when no text or more than one reads so.
    pub fn click_text(&mut self, text: &str) -> bool {
        fn walk(shape: &egui::Shape, text: &str, out: &mut Vec<egui::Pos2>) {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    out.push(t.pos + t.galley.rect.center().to_vec2());
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, text, out)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        for clipped in &self.shapes {
            walk(&clipped.shape, text, &mut found);
        }
        let [pos] = found[..] else {
            return false;
        };
        let button = |pressed: bool| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.frame_with(vec![egui::Event::PointerMoved(pos)]);
        self.frame_with(vec![button(true)]);
        self.frame_with(vec![button(false)]);
        self.frames(1);
        true
    }

    /// The check box labelled exactly `label` as the window lays it out in
    /// one more frame: whether it is ticked and whether it can be clicked
    /// (egui's own account of the widget, the one a screen reader gets).
    /// None when no check box, or more than one, has that label.
    pub fn checkbox(&mut self, label: &str) -> Option<CheckState> {
        use egui::accesskit::{Role, Toggled};
        self.ctx.enable_accesskit();
        self.frame_with(Vec::new());
        self.ctx.disable_accesskit();
        let update = self.access.take()?;
        let found: Vec<CheckState> = update
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::CheckBox && n.label() == Some(label))
            .map(|(_, n)| CheckState {
                ticked: n.toggled() == Some(Toggled::True),
                enabled: !n.is_disabled(),
            })
            .collect();
        match found[..] {
            [one] => Some(one),
            _ => None,
        }
    }

    /// The id of the Controller card's RobotWare field (a station's; a
    /// backup's RobotWare is shown, not edited), for
    /// [`Headless::type_into`].
    #[must_use]
    pub fn robotware_field() -> egui::Id {
        super::controller::robotware_field()
    }

    /// Type into a text field the last frame laid out, as a user does:
    /// focus it, select what it holds (Ctrl+A, Cmd+A on macOS), type
    /// `text` over it, press Enter. Returns false when the field did not
    /// take the focus (it is not on screen).
    pub fn type_into(&mut self, field: egui::Id, text: &str) -> bool {
        let key = |key: egui::Key, modifiers: egui::Modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        self.ctx.memory_mut(|m| m.request_focus(field));
        self.frame_with(Vec::new());
        if !self.ctx.memory(|m| m.has_focus(field)) {
            return false;
        }
        self.frame_with(vec![
            key(egui::Key::A, egui::Modifiers::COMMAND),
            egui::Event::Text(text.to_owned()),
        ]);
        self.frame_with(vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        self.frames(1);
        true
    }

    /// Run `n` frames, 1/60 s apart, at the window's size ([`SIZE`] unless
    /// [`Headless::set_size`] changed it).
    pub fn frames(&mut self, n: usize) {
        for _ in 0..n {
            // The events queued for the next frame go with it.
            let events = std::mem::take(&mut self.events);
            self.frame_with(events);
        }
    }

    /// One frame with these input events (keys, typed text), as the system
    /// sends them to the window.
    fn frame_with(&mut self, events: Vec<egui::Event>) {
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            time: Some(self.t),
            predicted_dt: FRAME_S as f32,
            events,
            dropped_files: std::mem::take(&mut self.drops),
            ..egui::RawInput::default()
        };
        self.app.raw_input_hook(&self.ctx, &mut raw);
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut out = self.ctx.run_ui(raw, |ui| {
            app.logic(ui.ctx(), frame);
            app.ui(ui, frame);
        });
        // No painter takes the font and image uploads here.
        out.textures_delta.clear();
        self.access = out.platform_output.accesskit_update.take();
        self.shapes = out.shapes;
        self.t += FRAME_S;
    }

    /// Play a `--demo-menu` script (`context`, `hide`, `hover`, `recent`,
    /// `pathmenu`, …: [`super::context::DEMO_MENUS`]) with real pointer
    /// events, from its first step, until it is done and what it opened
    /// has settled. A script whose scene `--demo-menu` sets up (`hide`
    /// selects the plate first) needs the same `demo_menu` in
    /// [`Headless::new`]'s flags.
    ///
    /// Returns false for a menu with no script, or when the script was not
    /// done within `max_frames` frames (a mark it waits for never showed).
    pub fn run_demo(&mut self, menu: &str, max_frames: usize) -> bool {
        let Some(pointer) = DemoPointer::for_menu(menu) else {
            return false;
        };
        self.app.demo_pointer = Some(pointer);
        for _ in 0..max_frames {
            self.frames(1);
            if self
                .app
                .demo_pointer
                .as_ref()
                .is_some_and(|d| d.done(self.t))
            {
                return true;
            }
        }
        false
    }

    /// Run a command as the window's menus and Command line do
    /// ([`OpenStationApp::run_call`]: `open` and `recent.open` open in the
    /// window's own way; the status bar and the Command line show it).
    ///
    /// # Errors
    /// A line that does not parse, or the command's own refusal.
    pub fn run(&mut self, line: &str) -> Result<Outcome, ApiError> {
        let call = Call::parse(line)?;
        self.app.run_call(&call)
    }

    /// [`Headless::run`] for a call already built (a value with line
    /// breaks, such as a module's text for `rapid.write`).
    ///
    /// # Errors
    /// The command's own refusal.
    pub fn call(&mut self, call: &Call) -> Result<Outcome, ApiError> {
        self.app.run_call(call)
    }

    /// Type a line in the Command line and press Enter, as a user does:
    /// engine commands, and the window's own commands by their shortcut
    /// ids (`path.teach_j`); background work it starts is waited for.
    pub fn type_line(&mut self, text: &str) {
        self.app.run_console_text(text);
        self.settle();
    }

    /// [`Headless::type_line`] without waiting: background work it starts
    /// is still running when this returns (no frame has run since).
    pub fn type_line_without_waiting(&mut self, text: &str) {
        self.app.run_console_text(text);
    }

    /// A line of the local API, as the window serves one from a client
    /// (the server itself is off here): the receiver gets its JSON answer,
    /// at once or, when background work is waited for, on a later frame.
    pub fn api_request(&mut self, text: &str) -> std::sync::mpsc::Receiver<String> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.app.serve_api_text(
            text,
            Box::new(move |json| {
                let _ = tx.send(json);
            }),
        );
        rx
    }

    /// An AI client's tool call, as the window serves one (an MCP client's
    /// or the Assistant's), in Auto mode: the receiver gets the reply, at
    /// once or, when background work is waited for, on a later frame.
    pub fn tool_call(
        &mut self,
        name: &str,
        arguments: mcp::Map<String, mcp::Value>,
    ) -> std::sync::mpsc::Receiver<mcp::ToolReply> {
        let (tx, rx) = std::sync::mpsc::channel();
        let call = mcp::ToolCall {
            name: name.to_owned(),
            arguments,
            answers: mcp::Map::new(),
            can_ask: false,
            client: "test".to_owned(),
        };
        let env = crate::agent::Env {
            mode: crate::settings::PermissionMode::Auto,
            window: true,
        };
        let next = crate::agent::call(&mut self.app.automation, &env, &call);
        self.app.mcp_next(next, tx);
        rx
    }

    /// The commands the Command line shows, oldest first, in their text
    /// form: what the menus, buttons, keys and typing ran.
    #[must_use]
    pub fn console_commands(&self) -> Vec<String> {
        self.app.console.commands()
    }

    /// Every line the Command line shows, oldest first: commands, what they
    /// said, their rows and refusals, and the user's hooks' lines
    /// (`hook <name>: <command> - <said>`).
    #[must_use]
    pub fn console_lines(&self) -> Vec<String> {
        self.app.console.lines()
    }

    /// Start the hooks scene (`--demo-menu aihooks`: two hooks in memory, a
    /// run of the station, the Command line and Preferences at Hooks).
    pub fn start_hooks_demo(&mut self) {
        self.app.hooks_demo();
    }

    /// What Preferences, Hooks showed in its last frame: a row per hook.
    #[must_use]
    pub fn hook_rows(&self) -> Vec<String> {
        self.app.hooks_ui.rows.clone()
    }

    /// The last `hook.test` Preferences, Hooks shows: the hook and the
    /// lines of its answer.
    #[must_use]
    pub fn hook_test_shown(&self) -> Option<(String, Vec<String>)> {
        self.app.hooks_ui.tested.clone()
    }

    /// Open a controller backup as the window run normally does: read on
    /// another thread, installed by a frame when it is done (verification
    /// runs read it at once otherwise). [`Headless::settle`] waits for it.
    pub fn open_backup_in_background(&mut self, path: &std::path::Path) {
        self.app.open_backup_in_background(path);
    }

    /// With a backup open: its revision now, and the one the reach colours
    /// were checked for (equal when they show the backup as it is).
    #[must_use]
    pub fn backup_reach_revisions(&self) -> Option<(u64, Option<u64>)> {
        let cell = self.app.automation.state.cell.as_ref()?;
        Some((cell.revision(), self.app.cell_ui.reach_checked_at()))
    }

    /// Save the station to `path` as File, Save does (the window's own
    /// save, not the engine's `save`).
    pub fn save_station_as(&mut self, path: &std::path::Path) {
        self.app.automation.state.station_path = Some(path.to_path_buf());
        self.app.save_station();
    }

    /// Run frames until no background task runs (a backup's edit runs on
    /// a copy and is put in place by a frame), at most two minutes. Returns
    /// false when work was still running then.
    pub fn settle(&mut self) -> bool {
        let deadline = Instant::now() + SETTLE_LIMIT;
        loop {
            self.frames(1);
            if !self.app.tasks.any() {
                return true;
            }
            if Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Choose `entry` in the Paths & targets tree's right-click menu on
    /// these paths (a station's paths, or an opened backup's routines), as
    /// a right-click on the first of them does while all of them are
    /// selected, and run it as the window runs a menu's choice: an edit as
    /// a command of the engine (a backup's in the background, waited for
    /// here), a question or a window (Rename, Delete) opened.
    ///
    /// Returns the engine command the entry sent (`None` for an entry that
    /// opens a question or a window).
    ///
    /// # Errors
    /// A name that is no path, or an entry the menu shows disabled for
    /// these paths: nothing is run then.
    pub fn choose_path_entry(
        &mut self,
        paths: &[&str],
        entry: PathEntry,
    ) -> Result<Option<Call>, String> {
        let state = &self.app.automation.state;
        let keys = paths
            .iter()
            .map(|n| {
                match state.cell.as_ref() {
                    Some(c) => c.build.routine_by_name(n).map(SelKey::CellRoutine),
                    None => state.program.path_index(n).map(SelKey::Path),
                }
                .ok_or_else(|| format!("{n} names no path"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let info = self
            .app
            .path_menu_info(&keys)
            .ok_or_else(|| "name at least one path".to_owned())?;
        let act = objmenu::path_entry_act(&info, entry.clone())
            .ok_or_else(|| format!("{entry:?} is disabled for {}", paths.join(", ")))?;
        let call = match &act {
            MenuAct::Call(c) => Some(c.clone()),
            _ => None,
        };
        self.app.select_keys(&keys);
        self.app.run_menu(act);
        self.settle();
        Ok(call)
    }

    /// Answer the open Rename window with a new name (or template) and
    /// press Rename, as a user does. Returns the `rename` command it ran;
    /// `None` when no Rename window is open.
    pub fn answer_rename(&mut self, to: &str) -> Option<Call> {
        let mut ask = self.app.rename_ask.take()?;
        to.clone_into(&mut ask.template);
        let call = ask.call();
        self.app.rename_go(&ask);
        self.settle();
        Some(call)
    }

    /// Press the open delete question's main button (Delete; for targets,
    /// with their moves) as the question is answered when it opens.
    /// Returns the commands it ran; `None` when no question is open or its
    /// button is disabled (the question stays open then).
    pub fn answer_delete(&mut self) -> Option<Vec<Call>> {
        let ask = self.app.delete_ask.take()?;
        let Some(calls) = ask.answer() else {
            self.app.delete_ask = Some(ask);
            return None;
        };
        self.app.delete_go(calls.clone());
        self.settle();
        Some(calls)
    }

    /// Start the Assistant panel's verification scene (`--demo-menu
    /// assistant|assistantauto`: a scripted provider, no network) in what
    /// is open now, the demo station or an opened backup alike.
    pub fn start_assistant_demo(&mut self, which: &str) {
        self.app.assistant_demo(which);
    }

    /// Open Preferences scrolled to AI providers, as the ribbon's
    /// Providers button does, with the budget block showing the limits of
    /// `scope` (a provider's id; none: all providers together), as its
    /// combo box picks them.
    pub fn show_ai_preferences(&mut self, scope: Option<&str>) {
        self.app.open_prefs(super::prefs::PrefsPage::Ai);
        self.app.assist.scroll_prefs = true;
        self.app.set_budget_scope(scope);
    }

    /// Give the Assistant panel this transport for the chats it starts
    /// from now on (a scripted provider: no network), as the verification
    /// scenes bring their own.
    pub fn use_assistant_transport(&mut self, t: std::sync::Arc<dyn ai_core::http::Transport>) {
        self.app.set_assistant_transport(t);
    }

    /// Start the skills scene (`--demo-menu aiskills`: the assistant loads a
    /// built-in skill with a scripted provider, no network; Preferences open
    /// at Skills) in the demo station.
    pub fn start_skills_demo(&mut self) {
        self.app.skills_demo();
    }

    /// Preferences, AI, Skills as its last frame drew it: a row per skill
    /// (`name  source  on|off  description`), its notes (`  note: …`), the
    /// problems (`problem: …`). Empty before Preferences was drawn.
    #[must_use]
    pub fn skill_rows(&self) -> Vec<String> {
        self.app.assist.skills.rows.clone()
    }

    /// Start the subagents scene (`--demo-menu aiagents`: in Auto mode the
    /// assistant asks two subagents in one turn, a scripted provider, no
    /// network) in the demo station.
    pub fn start_agents_demo(&mut self) {
        self.app.agents_demo();
    }

    /// The open chat's subagent rows as the panel draws them, one line each
    /// (`Subagent <kind>: <task> | <n> tool calls | <status>`).
    #[must_use]
    pub fn agent_rows(&self) -> Vec<String> {
        self.app.assistant_agent_rows()
    }

    /// How many of the open chat's subagents run now (their threads; those
    /// waiting for a place are not counted).
    #[must_use]
    pub fn agents_running(&self) -> usize {
        self.app.assistant_agents_running()
    }

    /// The assistant is still at work and not waiting for the user.
    #[must_use]
    pub fn assistant_settling(&self) -> bool {
        self.app.assistant_settling()
    }

    /// The open chat's id and the handles of the results it keeps whole
    /// (`None`: no chat is open).
    #[must_use]
    pub fn assistant_open_chat(&self) -> Option<(String, Vec<String>)> {
        self.app.assistant_open_chat()
    }

    /// How many change and question cards of AI clients (the Assistant's
    /// included) wait for the user.
    #[must_use]
    pub fn ai_cards_waiting(&self) -> usize {
        self.app.ai_cards_waiting()
    }

    /// The titles of the cards waiting for the user, the one shown first
    /// (M8-5a2).
    #[must_use]
    pub fn ai_card_titles(&self) -> Vec<String> {
        self.app.ai_card_titles()
    }

    /// Answer the card shown, as its buttons do: Apply, Answer or Keep
    /// (`yes`), else Skip or Cancel.
    pub fn answer_ai_card(&mut self, yes: bool) {
        self.app.answer_first_card(yes);
    }

    /// Start the memory scene (`--demo-menu airemember`: in Ask mode the
    /// assistant asks to remember a rule of the user's, a scripted provider,
    /// no network; its Remember card waits) in the demo station.
    pub fn start_memory_demo(&mut self) {
        self.app.memory_demo();
    }

    /// The status bar's sentence.
    #[must_use]
    pub fn status(&self) -> &str {
        &self.app.status
    }

    /// Which panel the window shows, in words: the ribbon's tab, the
    /// station panel's tab, the Simulation section's tab (Run, I/O …) and
    /// whether the panel is open. Two equal answers are the same panel.
    #[must_use]
    pub fn panel_shown(&self) -> String {
        format!(
            "ribbon {:?}, station tab {:?}, section tab {:?}, panel open {}",
            self.app.ribbon, self.app.station_tab, self.app.cell_ui.tab, self.app.show_properties
        )
    }

    /// Open the collision matrix editor, as Simulation ▸ Collision matrix
    /// does (it shows from the next frame).
    pub fn open_collision_matrix(&mut self) {
        self.app.open_collision_matrix();
    }

    /// The middle of the box of the pair `a`, `b` (either order) in the
    /// collision matrix editor as the last frame drew it; `None` when the
    /// editor is closed or the pair has no box (never checked).
    #[must_use]
    pub fn collision_matrix_cell(
        &self,
        a: kine::collide::BodyKey,
        b: kine::collide::BodyKey,
    ) -> Option<egui::Pos2> {
        self.app.collision_matrix_cell(a, b)
    }

    /// How many times the live collision highlight built its scene.
    #[must_use]
    pub fn live_scene_builds(&self) -> u64 {
        self.app.coll.live.scene_builds()
    }

    /// The Controller tab's event log, oldest first: each line's text and
    /// whether it is a warning.
    #[must_use]
    pub fn event_log(&self) -> Vec<(String, bool)> {
        self.app
            .vc
            .events
            .iter()
            .map(|e| (e.text.clone(), e.warn))
            .collect()
    }

    /// Several things have the focus together (the multi-selection:
    /// Properties, menus and the Move window act on all of them).
    #[must_use]
    pub fn multi_focused(&self) -> bool {
        self.app.focus == super::Focus::Multi
    }

    /// A background task with this label is listed in the status bar.
    #[must_use]
    pub fn task_running(&self, label: &str) -> bool {
        self.app.tasks.running(label)
    }

    /// The name of what the pointer is over in the 3D view (the hover
    /// highlight), if anything.
    #[must_use]
    pub fn hovered_name(&self) -> Option<&str> {
        self.app.hover.as_ref().map(|h| h.name.as_str())
    }

    /// Where the scripted pointer is in the 3D view: the pixel from the
    /// view's top-left corner and the view's size (what picking takes), once
    /// a script has moved the pointer and a frame has laid out the view.
    #[must_use]
    pub fn pointer_in_view(&self) -> Option<(DVec2, DVec2)> {
        let at = self.app.demo_pointer.as_ref()?.at()?;
        let rect = self.app.viewport_rect;
        if !rect.is_positive() {
            return None;
        }
        let pixel = DVec2::new(f64::from(at.x - rect.min.x), f64::from(at.y - rect.min.y));
        let size = DVec2::new(f64::from(rect.width()), f64::from(rect.height()));
        Some((pixel, size))
    }

    /// What the 3D view draws now, at its size in the last frame (the whole
    /// window before the first): the same draw list the renderer is handed
    /// each frame, built on the CPU.
    pub fn scene_frame(&mut self) -> SceneFrame {
        let rect = self.app.viewport_rect;
        let size = if rect.is_positive() {
            rect.size()
        } else {
            SIZE
        };
        self.app
            .build_frame(DVec2::new(f64::from(size.x), f64::from(size.y)))
    }

    /// Start turning the 3D view the way the perf orbit does: the scripted
    /// drag ([`DemoPointer::orbit`]) with the turn of the navigation mode in
    /// use, through the real input path, from the next frames on and until
    /// [`Headless::end_orbit`].
    pub fn start_orbit(&mut self) {
        let (button, modifiers) = super::navigation::orbit_input(self.app.settings.nav())
            .unwrap_or((egui::PointerButton::Primary, egui::Modifiers::NONE));
        self.app.demo_pointer = Some(DemoPointer::orbit(
            button,
            modifiers,
            super::perfrun::ORBIT_PX,
            super::perfrun::ORBIT_FRAMES_CAP,
        ));
    }

    /// End the turn [`Headless::start_orbit`] began: the button is let go
    /// (a frame or two) and the pointer leaves the window, so nothing is
    /// under it afterwards.
    pub fn end_orbit(&mut self) {
        if let Some(d) = self.app.demo_pointer.as_mut() {
            d.stop_orbit();
        }
        for _ in 0..4 {
            if self
                .app
                .demo_pointer
                .as_ref()
                .is_none_or(DemoPointer::finished)
            {
                break;
            }
            self.frames(1);
        }
        self.app.demo_pointer = None;
        self.events.push(egui::Event::PointerGone);
        self.frames(1);
    }

    /// How many times the window has walked a part's vertices to work out
    /// its exact bounds (each time [`crate::modeling::ExactBoundsCache`]
    /// could not answer): a count the frame-cost test reads, not a timer.
    #[must_use]
    pub fn exact_bounds_walks(&self) -> u64 {
        self.app
            .automation
            .state
            .exact_bounds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .misses()
    }

    /// The name of the one part that has the focus (what the status bar
    /// names and the 3D view's marks aim at), if a part has it.
    #[must_use]
    pub fn focused_part(&self) -> Option<String> {
        let super::Focus::Object(id) = self.app.focus else {
            return None;
        };
        let obj = self.app.automation.state.station.object(id)?;
        Some(obj.name.clone())
    }

    /// The centres of the texts equal to `text` the last frame drew where
    /// they can be seen (inside their clip rectangle), in drawing order:
    /// later layers (an open combo box's list, a menu) come last.
    #[must_use]
    pub fn text_centres(&self, text: &str) -> Vec<egui::Pos2> {
        fn walk(shape: &egui::Shape, clip: egui::Rect, text: &str, out: &mut Vec<egui::Pos2>) {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    let c = t.galley.rect.translate(t.pos.to_vec2()).center();
                    if clip.contains(c) {
                        out.push(c);
                    }
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, clip, text, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &self.shapes {
            walk(&clipped.shape, clipped.clip_rect, text, &mut out);
        }
        out
    }

    /// The rectangles of the texts equal to `text` the last frame drew,
    /// clipped or not, in drawing order.
    #[must_use]
    pub fn text_rects(&self, text: &str) -> Vec<egui::Rect> {
        fn walk(shape: &egui::Shape, text: &str, out: &mut Vec<egui::Rect>) {
            match shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    out.push(t.galley.rect.translate(t.pos.to_vec2()));
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, text, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &self.shapes {
            walk(&clipped.shape, text, &mut out);
        }
        out
    }

    /// A click of the primary button at `at` with real pointer events:
    /// the pointer moves there, presses and lets go, one frame each.
    pub fn click_at(&mut self, at: egui::Pos2) {
        self.events.push(egui::Event::PointerMoved(at));
        self.frames(1);
        for pressed in [true, false] {
            self.events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            self.frames(1);
        }
    }

    /// Type `text` into what has the keyboard (one frame).
    pub fn type_text(&mut self, text: &str) {
        self.events.push(egui::Event::Text(text.to_owned()));
        self.frames(1);
    }

    /// Every text the last frame drew (labels, menu entries, the status
    /// bar), in drawing order.
    #[must_use]
    pub fn texts(&self) -> Vec<String> {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &self.shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }

    /// Give the window's settings folders and an environment of their own
    /// for extensions (M8-4a1), so nothing of the user's is read or
    /// written.
    pub fn use_ext_sandbox(&mut self, sandbox: crate::ext::Sandbox) {
        self.app.settings.set_ext_sandbox(Some(sandbox));
    }

    /// The Python install card is open.
    #[must_use]
    pub fn ext_card_open(&self) -> bool {
        self.app.ext_card_open()
    }

    /// Open the Preferences window, as Edit, Preferences does.
    pub fn show_preferences(&mut self) {
        self.app.show_preferences = true;
    }

    /// Open the Preferences window at a page by its short name
    /// (`appearance`, `view`, `input`, `measuring`, `automation`, `ai`,
    /// `skills`, `apps`, `developer`), as the buttons that lead to a page
    /// do; false for a name that is no page.
    pub fn show_preferences_page(&mut self, page: &str) -> bool {
        match super::prefs::PrefsPage::from_id(page) {
            Some(p) => {
                self.app.open_prefs(p);
                true
            }
            None => false,
        }
    }

    /// The short name of the page the Preferences window shows.
    #[must_use]
    pub fn preferences_page(&self) -> &'static str {
        self.app.prefs.page.id()
    }

    /// Close the Preferences window, as its close button does (from the
    /// next frame).
    pub fn close_preferences(&mut self) {
        self.app.show_preferences = false;
    }

    /// Keep the window's keys in `store` (a test's own: a counting or a
    /// slow one) in place of memory. The assistant's settings start again,
    /// in memory with that store, so call it before setting providers up.
    pub fn use_key_store(&mut self, store: std::sync::Arc<dyn ai_core::secrets::SecretStore>) {
        self.app.settings.ai = crate::assistant::AiSettings::with_store(None, store);
    }

    /// Read the kept keys on a thread of their own, as the window does at
    /// start with "Use the assistant" on (call it after
    /// [`Headless::use_key_store`] and setting providers up).
    pub fn prime_keys(&mut self) {
        self.app.assistant_prime_keys_now();
    }

    /// The key changes the window has counted
    /// ([`crate::assistant::AiSettings::key_writes`]): a key kept or
    /// forgotten moves it, a cancelled one does not (REL-c3b).
    #[must_use]
    pub fn key_writes(&self) -> u64 {
        self.app.settings.ai.key_writes()
    }

    /// End a background Python install as its task does, with this result
    /// (the real install downloads, so tests give its end instead).
    ///
    /// # Errors
    /// A line that does not parse.
    pub fn finish_ext_install(
        &mut self,
        line: &str,
        result: &Result<Outcome, ApiError>,
    ) -> Result<(), ApiError> {
        let call = Call::parse(line)?;
        self.app.ext_install_done(&call, result);
        Ok(())
    }

    /// The window holds a status of the managed runtime read earlier (it
    /// reads it again when it holds none).
    #[must_use]
    pub fn ext_status_known(&self) -> bool {
        self.app.ext_status_known()
    }

    /// Give the window a diagnostics folder of the test's own (its crash
    /// reports and logs below it) and offer its stops as the window does at
    /// its start (a verification window has none of its own).
    pub fn offer_crash_reports(&mut self, root: std::path::PathBuf) {
        self.app.automation.diag = Some(crate::diag::DiagDirs::new(root));
        self.app.offer_crash_reports();
    }

    /// The card about an earlier stop is up.
    #[must_use]
    pub fn crash_card_open(&self) -> bool {
        self.app.crash_card_open()
    }

    /// Start a background task that panics on purpose, as a task with a
    /// defect would: the status bar shows that it stopped, the window goes
    /// on.
    pub fn spawn_panicking_task(&mut self, label: &str) {
        self.app.spawn_task(label.to_owned(), false, |_| {
            crate::diag::crash::crash_test("a background task")
        });
    }

    // ---- The first run (REL-a5)

    /// Press and release a key with these modifiers, as the keyboard does
    /// (a shortcut such as F5 runs its command), then one frame more.
    pub fn press_key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        let event = |pressed: bool| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        self.frame_with(vec![event(true)]);
        self.frame_with(vec![event(false)]);
        self.frames(1);
    }

    /// The welcome card is up (it may wait behind a card that comes first).
    #[must_use]
    pub fn welcome_card_open(&self) -> bool {
        self.app.welcome.open
    }

    /// The preference "show the welcome card at start" as this window
    /// keeps it (in memory).
    #[must_use]
    pub fn welcome_at_start(&self) -> bool {
        self.app.settings.welcome()
    }

    /// The window's name of what is open, as its title bar shows it
    /// without the unsaved mark ("PlasmaCut-01 (sample)").
    #[must_use]
    pub fn document_name(&self) -> String {
        self.app.document_name()
    }
}
