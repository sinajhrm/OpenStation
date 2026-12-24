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
use super::{OpenStationApp, SmokeMode, Startup};
use crate::api::{ApiError, Call, Outcome};
use crate::render::SceneFrame;
use eframe::App as _;
use eframe::egui;
use glam::DVec2;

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
        }
    }

    /// The window's size for the next frames: a tall window lays out a
    /// long panel whole (egui draws no label outside the window).
    pub fn set_size(&mut self, size: egui::Vec2) {
        self.size = size;
    }

    /// Show the Run tab of what is open, as a click on Simulation does: the
    /// station's Run panel, or an opened backup's Run tab.
    pub fn show_run_tab(&mut self) {
        if self.app.automation.state.cell.is_some() {
            self.app.cell_ui.tab = super::cell::CellTab::Run;
        } else {
            self.app.station_tab = super::StationTab::Simulation;
        }
        self.app.show_properties = true;
    }

    /// Run `n` frames, 1/60 s apart, at the window's size ([`SIZE`] unless
    /// [`Headless::set_size`] changed it).
    pub fn frames(&mut self, n: usize) {
        for _ in 0..n {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                time: Some(self.t),
                predicted_dt: FRAME_S as f32,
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
            self.shapes = out.shapes;
            self.t += FRAME_S;
        }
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

    /// Start the Assistant panel's verification scene (`--demo-menu
    /// assistant|assistantauto`: a scripted provider, no network) in what
    /// is open now, the demo station or an opened backup alike.
    pub fn start_assistant_demo(&mut self, which: &str) {
        self.app.assistant_demo(which);
    }

    /// The assistant is still at work and not waiting for the user.
    #[must_use]
    pub fn assistant_settling(&self) -> bool {
        self.app.assistant_settling()
    }

    /// The status bar's sentence.
    #[must_use]
    pub fn status(&self) -> &str {
        &self.app.status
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
}
