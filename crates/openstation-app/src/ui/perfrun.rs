//! The perf check in the window (M2-b1, docs/plan/m2-perf.md, Approach 5):
//!
//! - an orbit run (`perf.orbit`): the 3D view is turned by a scripted
//!   pointer drag through the real input path ([`DemoPointer::orbit`]),
//!   first with no part drawn (the empty-scene floor, which shows a vsync
//!   cap), then in each display mode set through `display.global`; vsync
//!   is off for the run only (`Frame::set_wgpu_surface_config`, eframe
//!   0.38 `epi.rs`), and the wall interval between frames is recorded;
//! - the load time of every import: from before the file is read to the
//!   first frame after the renderer holds the mesh;
//! - `--perf-check`: writes the generated torus, imports it through the
//!   background import, orbits it, prints the summary and closes.
//!
//! Timing is never asserted by a cargo test: the state machines here are
//! (see the tests), the figures come from `openstation.cmd perf`.

use super::context::DemoPointer;
use super::{OpenStationApp, Tool, navigation};
use crate::api::{self, ApiError, Call, Ctx, Outcome};
use crate::i18n::{WorkText as W, fill, tw};
use crate::perf::{
    self, Adapter, CheckOutcome, CheckSpec, FLOOR, FrameStats, LoadResult, ModeResult,
    OrbitContext, OrbitResult, PerfRequest, SKIP_FRAMES,
};
use eframe::SurfaceConfig;
use eframe::egui;
use eframe::wgpu::PresentMode;
use station_model::scene::DisplayMode;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Instant;

/// Points the scripted orbit moves the pointer each frame.
pub(super) const ORBIT_PX: f32 = 8.0;
/// Moves an orbit step makes at most (the run releases it sooner).
pub(super) const ORBIT_FRAMES_CAP: u32 = 50_000_000;
/// Slack when comparing egui times, s.
const TIME_SLACK: f64 = 1e-6;
/// The longest a `--perf-check` may take before it gives up, s.
const CHECK_TIMEOUT_S: f64 = 900.0;

/// The present mode during a run: vsync off, the latency as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SurfaceSwitch {
    saved: Option<SurfaceConfig>,
}

impl SurfaceSwitch {
    /// Remember `current` and say what to ask for instead (`None`: the
    /// window has no wgpu surface, nothing to set).
    pub(super) fn start(current: Option<SurfaceConfig>) -> (Self, Option<SurfaceConfig>) {
        let ask = current.map(|c| SurfaceConfig {
            // "Chooses the first supported mode out of: 1. Immediate
            // 2. Mailbox 3. Fifo" (wgpu-types 30.0.2 `surface.rs`).
            present_mode: PresentMode::AutoNoVsync,
            ..c
        });
        (Self { saved: current }, ask)
    }

    /// What to put back.
    pub(super) fn restore(self) -> Option<SurfaceConfig> {
        self.saved
    }
}

/// What a run puts back when it ends or is stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Restore {
    /// The surface config (none to set without a wgpu surface).
    pub(super) surface: Option<SurfaceConfig>,
    /// The global display mode (`None`: each part's own).
    pub(super) global: Option<DisplayMode>,
    /// The viewport tool.
    pub(super) tool: Tool,
}

/// What the window does for a frame of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Act {
    /// Nothing new.
    Wait,
    /// Start stage `n` (0: the floor; `k`: the `k`-th mode): set its mode,
    /// press the orbit.
    Begin(usize),
    /// The stage is measured: release the orbit.
    Release,
    /// Every stage is measured.
    Done,
}

/// An orbit run in progress.
pub(super) struct PerfRun {
    seconds: f64,
    modes: Vec<String>,
    pub(super) out: Option<PathBuf>,
    surface: SurfaceSwitch,
    saved_global: Option<DisplayMode>,
    saved_tool: Tool,
    /// What presses the orbit in the user's navigation mode.
    pub(super) input: (egui::PointerButton, egui::Modifiers),
    /// 0: the floor; `k`: `modes[k - 1]`.
    stage: usize,
    begun: bool,
    skipped: usize,
    counting_since: Option<f64>,
    stats: FrameStats,
    floor: Option<ModeResult>,
    results: Vec<ModeResult>,
    releasing: bool,
    /// When the last frame began (the intervals).
    pub(super) last_entry: Option<Instant>,
    context: OrbitContext,
}

impl PerfRun {
    /// A run of `modes` (each `seconds` counted), started with the surface
    /// config, global mode and tool as they are; returns the config to ask
    /// for (vsync off), when there is a surface.
    pub(super) fn new(
        seconds: f64,
        modes: Vec<String>,
        out: Option<PathBuf>,
        current: (Option<SurfaceConfig>, Option<DisplayMode>, Tool),
        input: (egui::PointerButton, egui::Modifiers),
        mut context: OrbitContext,
    ) -> (Self, Option<SurfaceConfig>) {
        let (surface, ask) = SurfaceSwitch::start(current.0);
        context.present_mode = ask.map(|c| format!("{:?}", c.present_mode));
        let run = Self {
            seconds,
            modes,
            out,
            surface,
            saved_global: current.1,
            saved_tool: current.2,
            input,
            stage: 0,
            begun: false,
            skipped: 0,
            counting_since: None,
            stats: FrameStats::default(),
            floor: None,
            results: Vec::new(),
            releasing: false,
            last_entry: None,
            context,
        };
        (run, ask)
    }

    /// Stages: the floor, then each mode.
    pub(super) fn stages(&self) -> usize {
        1 + self.modes.len()
    }

    /// Stage `n`'s name: [`FLOOR`] or the mode's word.
    pub(super) fn stage_name(&self, n: usize) -> &str {
        match n {
            0 => FLOOR,
            k => self.modes.get(k - 1).map_or(FLOOR, String::as_str),
        }
    }

    /// One frame: the interval since the last frame began, eframe's CPU
    /// time and the `ui()` time of the frame before, the egui time now, and
    /// whether the orbit pointer has sent its last event.
    pub(super) fn frame(
        &mut self,
        interval_ms: Option<f32>,
        cpu_ms: Option<f32>,
        ui_ms: f32,
        t: f64,
        pointer_finished: bool,
    ) -> Act {
        if self.releasing {
            if !pointer_finished {
                return Act::Wait;
            }
            self.releasing = false;
            self.stage += 1;
            self.begun = false;
        }
        if self.stage >= self.stages() {
            return Act::Done;
        }
        if !self.begun {
            self.begun = true;
            self.skipped = 0;
            self.counting_since = None;
            self.stats = FrameStats::default();
            return Act::Begin(self.stage);
        }
        if self.skipped < SKIP_FRAMES {
            self.skipped += 1;
            return Act::Wait;
        }
        let t0 = *self.counting_since.get_or_insert(t);
        if t - t0 + TIME_SLACK < self.seconds {
            if let Some(i) = interval_ms {
                self.stats.push(i, cpu_ms, ui_ms);
            }
            return Act::Wait;
        }
        let summary = self.stats.summary(self.stage_name(self.stage));
        if self.stage == 0 {
            self.floor = Some(summary);
        } else {
            self.results.push(summary);
        }
        self.releasing = true;
        Act::Release
    }

    fn restore(&self) -> Restore {
        Restore {
            surface: self.surface.restore(),
            global: self.saved_global,
            tool: self.saved_tool,
        }
    }

    fn result(self, cancelled: bool) -> (Restore, OrbitResult) {
        let restore = self.restore();
        let result = OrbitResult {
            context: self.context,
            floor: self.floor,
            modes: self.results,
            cancelled,
        };
        (restore, result)
    }

    /// Every stage measured: what to put back, and the figures.
    pub(super) fn end(self) -> (Restore, OrbitResult) {
        self.result(false)
    }

    /// Stopped (Esc): what to put back, and what was measured so far.
    pub(super) fn cancel(self) -> (Restore, OrbitResult) {
        self.result(true)
    }
}

/// An import being timed until the renderer holds its mesh.
pub(super) struct PendingLoad {
    what: String,
    started: Instant,
    /// From `started` until the file was read and converted, s.
    read_s: f64,
    /// The reader's phases within that time.
    reading: station_model::import::ImportTiming,
    add_s: f64,
    /// The window frame it was added in.
    added_frame: u64,
    triangles: usize,
    vertices: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckStage {
    Start,
    Importing,
    Orbiting,
    Done,
}

/// A `--perf-check` run in progress.
pub(super) struct PerfCheck {
    spec: CheckSpec,
    stage: CheckStage,
    started_t: Option<f64>,
    file: PathBuf,
}

impl PerfCheck {
    pub(super) fn new(spec: CheckSpec) -> Self {
        let kind = if spec.indexed { "indexed" } else { "unindexed" };
        let file = std::env::temp_dir().join(format!(
            "openstation-perf-{}-{kind}.glb",
            std::process::id()
        ));
        Self {
            spec,
            stage: CheckStage::Start,
            started_t: None,
            file,
        }
    }
}

/// Whether an import added in window frame `added_frame` is settled: the
/// renderer's stamp (`None`: no renderer, it will never be drawn, so it
/// settles at once with no draw phase) says it uploaded a mesh in that frame
/// or later ([`crate::render::resident_stamp`] of that frame is one more
/// than it). An upload of an earlier frame does not count.
pub(super) fn load_settled(stamp: Option<u64>, added_frame: u64) -> bool {
    stamp.is_none_or(|s| s > added_frame)
}

/// The adapter of a wgpu render state.
fn adapter_of(frame: &eframe::Frame) -> Option<Adapter> {
    frame.wgpu_render_state().map(|rs| {
        let i = rs.adapter.get_info();
        let driver = format!("{} {}", i.driver, i.driver_info);
        Adapter {
            name: i.name,
            backend: format!("{:?}", i.backend),
            device_type: format!("{:?}", i.device_type),
            driver: driver.trim().to_owned(),
        }
    })
}

impl OpenStationApp {
    /// First thing each frame: the pending load, the check, the orbit.
    pub(super) fn perf_tick(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.settle_pending_load();
        self.perf_check_tick(ctx);
        self.perf_orbit_tick(ctx, frame);
    }

    /// A command through the engine, with the window's settings.
    fn perf_engine(&mut self, call: &Call) -> Result<Outcome, ApiError> {
        let mut ctx = Ctx {
            app: &mut self.automation,
            settings: Some(&mut self.settings),
        };
        api::run(&mut ctx, call)
    }

    /// How long a pick took, for `perf.report`.
    pub(super) fn record_pick(&mut self, started: Instant, what: &'static str) {
        self.automation.perf.last_pick = Some(perf::PickTime {
            ms: started.elapsed().as_secs_f64() * 1000.0,
            what,
        });
    }

    /// An import was added to the station: time it until it is drawn.
    /// `read_s` is the time until the file was read and converted, and
    /// `reading` the reader's phases within it.
    pub(super) fn note_import(
        &mut self,
        path: &std::path::Path,
        started: Instant,
        read_s: f64,
        reading: station_model::import::ImportTiming,
        add_s: f64,
        part: &crate::state::ImportedPart,
    ) {
        let station = &self.automation.state.station;
        // Every new object's mesh, once per object (as the triangles are
        // counted: an assembly's parts of one shape each count).
        let vertices = part
            .ids
            .iter()
            .filter_map(|&id| station.object(id).and_then(|o| o.mesh))
            .filter_map(|m| station.mesh(m))
            .map(|m| m.positions().len())
            .sum();
        self.pending_load = Some(PendingLoad {
            what: path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            ),
            started,
            read_s,
            reading,
            add_s,
            added_frame: self.frames,
            triangles: part.triangles,
            vertices,
        });
    }

    /// The pending load is drawn (or cannot be, without a renderer): keep
    /// its figures.
    fn settle_pending_load(&mut self) {
        let Some(p) = &self.pending_load else {
            return;
        };
        let stamp = self.resident.as_ref().map(|r| r.load(Ordering::Acquire));
        if !load_settled(stamp, p.added_frame) {
            return;
        }
        let Some(p) = self.pending_load.take() else {
            return;
        };
        let total = self
            .resident
            .is_some()
            .then(|| p.started.elapsed().as_secs_f64());
        let r = &p.reading;
        let mut phases: Vec<(String, f64)> = [
            ("read", r.read),
            ("parse", r.parse),
            ("weld", r.weld),
            ("convert", r.convert),
        ]
        .into_iter()
        .map(|(n, d)| (n.to_owned(), d.as_secs_f64()))
        .collect();
        phases.push(("add".to_owned(), p.add_s));
        if let Some(t) = total {
            // The rest of the total: handing the read part to the window's
            // thread, and from the add until the renderer held it.
            phases.push(("draw".to_owned(), (t - p.read_s - p.add_s).max(0.0)));
        }
        let load = LoadResult {
            what: p.what,
            triangles: p.triangles,
            vertices: p.vertices,
            phases,
            total_s: total,
        };
        perf::note(&format!("load {}", load.line()));
        self.automation.perf.last_import = Some(load);
    }

    /// The orbit run: picks up `perf.orbit`'s request, then one frame.
    fn perf_orbit_tick(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(PerfRequest::Orbit {
            seconds,
            modes,
            out,
        }) = self.automation.perf_request.take()
        {
            if self.perf_run.is_some() {
                self.status = tw(W::PerfOrbitBusy).to_owned();
            } else {
                self.start_orbit(ctx, frame, seconds, modes, out);
            }
        }
        if self.perf_run.is_none() {
            // A stopped run's orbit lets go of the button, then of the pointer.
            if self.perf_pointer && self.demo_pointer.as_ref().is_none_or(DemoPointer::finished) {
                self.demo_pointer = None;
                self.perf_pointer = false;
            }
            return;
        }
        ctx.request_repaint();
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.finish_orbit(frame, true);
            return;
        }
        let now = Instant::now();
        let cpu = frame.info().cpu_usage.map(|s| s * 1000.0);
        let t = ctx.input(|i| i.time);
        let finished = self.demo_pointer.as_ref().is_none_or(DemoPointer::finished);
        let ui_ms = self.last_ui_ms;
        let Some(run) = self.perf_run.as_mut() else {
            return;
        };
        let interval = run
            .last_entry
            .replace(now)
            .map(|was| (now - was).as_secs_f32() * 1000.0);
        match run.frame(interval, cpu, ui_ms, t, finished) {
            Act::Wait => {}
            Act::Begin(stage) => self.begin_stage(stage),
            Act::Release => {
                if let Some(d) = self.demo_pointer.as_mut() {
                    d.stop_orbit();
                }
            }
            Act::Done => self.finish_orbit(frame, false),
        }
    }

    fn start_orbit(
        &mut self,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
        seconds: f64,
        modes: Vec<String>,
        out: Option<PathBuf>,
    ) {
        let station = &self.automation.state.station;
        let (mut triangles, mut vertices) = (0, 0);
        for o in station.objects().iter().filter(|o| o.display.visible) {
            if let Some(m) = o.mesh.and_then(|m| station.mesh(m)) {
                triangles += m.triangle_count();
                vertices += m.positions().len();
            }
        }
        let size = ctx.content_rect().size();
        let context = OrbitContext {
            present_mode: None,
            adapter: adapter_of(frame),
            window: [size.x, size.y],
            optimized: !cfg!(debug_assertions),
            triangles,
            vertices,
        };
        // Every navigation mode has a turn (tested); the standard one else.
        let input = navigation::orbit_input(self.settings.nav())
            .unwrap_or((egui::PointerButton::Primary, egui::Modifiers::NONE));
        let current = (
            frame.wgpu_surface_config(),
            self.automation.state.station.global_mode,
            self.tool,
        );
        let (run, ask) = PerfRun::new(seconds, modes, out, current, input, context);
        if let Some(c) = ask {
            frame.set_wgpu_surface_config(c);
        }
        // The Select tool: no gizmo takes the drag. The Code tab hides the
        // 3D view: back to the view (the panels as they are).
        self.set_tool_quietly(Tool::Select);
        if self.ribbon == super::ribbon::RibbonTab::Code {
            self.ribbon = super::ribbon::RibbonTab::Home;
        }
        self.perf_run = Some(run);
    }

    /// The tool, without the status line `set_tool` writes.
    fn set_tool_quietly(&mut self, tool: Tool) {
        self.tool = tool;
        self.automation.state.tool = if tool == Tool::Place {
            crate::state::ClickTool::PlaceTarget
        } else {
            crate::state::ClickTool::Select
        };
    }

    fn begin_stage(&mut self, stage: usize) {
        let Some(run) = self.perf_run.as_ref() else {
            return;
        };
        let (name, count, input) = (run.stage_name(stage).to_owned(), run.stages(), run.input);
        self.perf_blank = stage == 0;
        if stage > 0 {
            let call = Call::new("display.global").with("mode", &name);
            if let Err(e) = self.perf_engine(&call) {
                self.status = e.message;
            }
        }
        self.demo_pointer = Some(DemoPointer::orbit(
            input.0,
            input.1,
            ORBIT_PX,
            ORBIT_FRAMES_CAP,
        ));
        self.perf_pointer = true;
        self.status = fill(
            tw(W::PerfOrbitRunning),
            &[&name, &(stage + 1).to_string(), &count.to_string()],
        );
    }

    /// The run ended or was stopped: everything back as it was, the
    /// figures kept and shown.
    fn finish_orbit(&mut self, frame: &mut eframe::Frame, cancelled: bool) {
        let Some(run) = self.perf_run.take() else {
            return;
        };
        let out = run.out.clone();
        let (restore, result) = if cancelled { run.cancel() } else { run.end() };
        if let Some(c) = restore.surface {
            frame.set_wgpu_surface_config(c);
        }
        let word = restore.global.map_or("own", crate::archive::mode_name);
        if let Err(e) = self.perf_engine(&Call::new("display.global").with("mode", word)) {
            self.status = e.message;
        }
        self.set_tool_quietly(restore.tool);
        self.perf_blank = false;
        // Let go of the button (a stopped run is mid-drag), then the pointer.
        if let Some(d) = self.demo_pointer.as_mut() {
            d.stop_orbit();
        }
        let lines = perf::summary_lines(&result, None);
        let verdict = lines.last().cloned().unwrap_or_default();
        self.status = if cancelled {
            tw(W::PerfOrbitStopped).to_owned()
        } else {
            fill(tw(W::PerfOrbitDone), &[&verdict])
        };
        let said = self.status.clone();
        self.console_report(&said, &lines);
        if let Some(path) = out {
            let json = perf::summary_json(&result, None);
            if let Err(e) = std::fs::write(&path, json) {
                self.status = fill(
                    tw(W::PerfOutFailed),
                    &[&path.display().to_string(), &e.to_string()],
                );
            }
        }
        for line in &lines {
            perf::note(&format!("orbit {line}"));
        }
        self.automation.perf.last_orbit = Some(result);
    }

    /// `--perf-check`: model, import, orbit, summary, close.
    fn perf_check_tick(&mut self, ctx: &egui::Context) {
        let Some(check) = self.perf_check.as_mut() else {
            return;
        };
        ctx.request_repaint();
        if self.frames < 3 || check.stage == CheckStage::Done {
            return;
        }
        let t = ctx.input(|i| i.time);
        let t0 = *check.started_t.get_or_insert(t);
        if t - t0 > CHECK_TIMEOUT_S {
            let stage = format!("{:?}", check.stage).to_ascii_lowercase();
            self.check_failed(ctx, &format!("timed out ({stage}, {CHECK_TIMEOUT_S} s)"));
            return;
        }
        let (stage, file, spec) = (check.stage, check.file.clone(), check.spec.clone());
        match stage {
            CheckStage::Start => {
                if !self.renderer_ok {
                    self.check_failed(
                        ctx,
                        "no renderer: the perf check needs a window drawn with wgpu",
                    );
                    return;
                }
                let call = Call::new("perf.model")
                    .with("file", file.display().to_string())
                    .with("triangles", spec.triangles.to_string())
                    .with("indexed", if spec.indexed { "true" } else { "false" });
                if let Err(e) = self.perf_engine(&call) {
                    self.check_failed(ctx, &e.message);
                    return;
                }
                self.automation.perf.last_import = None;
                if !self.import_file(&file) {
                    let why = self.status.clone();
                    self.check_failed(ctx, &why);
                    return;
                }
                self.set_check_stage(CheckStage::Importing);
            }
            CheckStage::Importing => {
                if let Some(load) = &self.automation.perf.last_import {
                    let _ = std::fs::remove_file(&file);
                    if load.total_s.is_none() {
                        self.check_failed(ctx, "the model was never drawn");
                        return;
                    }
                    if let Err(e) = self.perf_engine(&Call::new("perf.orbit")) {
                        self.check_failed(ctx, &e.message);
                        return;
                    }
                    self.set_check_stage(CheckStage::Orbiting);
                } else if self.pending_load.is_none() && !self.tasks.any() {
                    // The import finished without adding the part.
                    let why = self.status.clone();
                    self.check_failed(ctx, &why);
                }
            }
            CheckStage::Orbiting => {
                if self.perf_run.is_some() || self.automation.perf_request.is_some() {
                    return;
                }
                let (Some(orbit), Some(load)) = (
                    self.automation.perf.last_orbit.clone(),
                    self.automation.perf.last_import.clone(),
                ) else {
                    self.check_failed(ctx, "the orbit left no figures");
                    return;
                };
                let (t, v) = station_model::gltf_sample::torus_counts(
                    station_model::gltf_sample::torus_n_for(spec.triangles),
                );
                let kind = if spec.indexed { "indexed" } else { "unindexed" };
                let mut lines = vec![format!(
                    "model: generated torus, {t} triangles, {v} distinct vertices ({kind})"
                )];
                lines.extend(perf::summary_lines(&orbit, Some(&load)));
                let mut passed = perf::failures(&orbit, Some(&load)).is_empty();
                if let Some(out) = &spec.out
                    && let Err(e) = std::fs::write(out, perf::summary_json(&orbit, Some(&load)))
                {
                    lines.push(format!("FAIL - cannot write {}: {e}", out.display()));
                    passed = false;
                }
                perf::set_check_outcome(CheckOutcome {
                    lines: lines.into_iter().map(|l| format!("perf: {l}")).collect(),
                    passed,
                });
                self.set_check_stage(CheckStage::Done);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            CheckStage::Done => {}
        }
    }

    fn set_check_stage(&mut self, stage: CheckStage) {
        if let Some(c) = self.perf_check.as_mut() {
            c.stage = stage;
        }
    }

    /// The check cannot go on: say why, and close.
    fn check_failed(&mut self, ctx: &egui::Context, why: &str) {
        if let Some(c) = self.perf_check.as_ref() {
            let _ = std::fs::remove_file(&c.file);
        }
        self.status = fill(tw(W::PerfCheckFailed), &[why]);
        perf::set_check_outcome(CheckOutcome {
            lines: vec![format!("perf: FAIL - {why}")],
            passed: false,
        });
        self.set_check_stage(CheckStage::Done);
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn context() -> OrbitContext {
        OrbitContext {
            present_mode: None,
            adapter: None,
            window: [1280.0, 800.0],
            optimized: false,
            triangles: 12,
            vertices: 8,
        }
    }

    fn run_with(
        surface: Option<SurfaceConfig>,
        modes: &[&str],
    ) -> (PerfRun, Option<SurfaceConfig>) {
        PerfRun::new(
            0.5,
            modes.iter().map(|m| (*m).to_owned()).collect(),
            None,
            (surface, Some(DisplayMode::Wireframe), Tool::Move),
            (egui::PointerButton::Primary, egui::Modifiers::NONE),
            context(),
        )
    }

    #[test]
    fn perf_run_restores_the_surface_config() {
        let a = SurfaceConfig {
            present_mode: PresentMode::AutoVsync,
            desired_maximum_frame_latency: Some(1),
        };
        let (run, ask) = run_with(Some(a), &["shaded"]);
        // Vsync off for the run, with A's latency.
        assert_eq!(
            ask,
            Some(SurfaceConfig {
                present_mode: PresentMode::AutoNoVsync,
                desired_maximum_frame_latency: Some(1),
            })
        );
        let (restore, result) = run.end();
        // The end gives A back, and the global mode and the tool as they were.
        assert_eq!(
            restore,
            Restore {
                surface: Some(a),
                global: Some(DisplayMode::Wireframe),
                tool: Tool::Move,
            }
        );
        assert_eq!(result.context.present_mode.as_deref(), Some("AutoNoVsync"));
        assert!(!result.cancelled);
        // So does a stop.
        let (run, _) = run_with(Some(a), &["shaded"]);
        let (stopped, result) = run.cancel();
        assert_eq!(stopped, restore);
        assert!(result.cancelled);
        // Without a wgpu surface nothing is set, nothing put back, and the
        // run says the present mode was not controllable.
        let (run, ask) = run_with(None, &["shaded"]);
        assert_eq!(ask, None);
        let (restore, result) = run.end();
        assert_eq!(restore.surface, None);
        assert_eq!(result.context.present_mode, None);
        assert!(result.failures()[0].starts_with("present mode not controllable"));
    }

    #[test]
    fn a_load_settles_only_after_an_upload_of_its_own_frame() {
        use crate::render::resident_stamp;
        for added in [0_u64, 1, 7, 1000] {
            // The renderer uploaded the part in the frame it was added in,
            // or later: drawn.
            assert!(load_settled(Some(resident_stamp(added)), added), "{added}");
            assert!(load_settled(Some(resident_stamp(added + 3)), added));
            // A stamp equal to the frame is an earlier frame's upload (or
            // none at all for frame 0): not drawn yet.
            assert!(!load_settled(Some(added), added), "{added}");
            if let Some(before) = added.checked_sub(1) {
                assert!(!load_settled(Some(resident_stamp(before)), added));
            }
        }
        // Nothing uploaded yet.
        assert!(!load_settled(Some(0), 5));
        // No renderer: settles at once (with no draw phase).
        assert!(load_settled(None, 5));
    }

    /// The empty-scene floor measures presenting and pacing: no part drawn,
    /// and none of the scene's per-frame work (the Properties size row).
    /// The scripted pointer's marks, with the focused part's exact bounds,
    /// are worked out only while a scripted step still aims at one: the
    /// orbit aims at none, so no frame of a perf run works them out, as no
    /// frame of the user's own orbit does.
    #[test]
    fn the_empty_scene_floor_skips_the_scenes_vertex_scans() {
        use crate::ui::Startup;
        use crate::ui::context::MARK_SUBJECT;
        use crate::ui::testkit::Headless;
        // GIVEN the plate selected, its size row in Properties.
        let mut h = Headless::new(Startup {
            demo_menu: Some("hide".to_owned()),
            ..Startup::default()
        });
        h.frames(3);
        let size_row = |h: &Headless| {
            h.texts()
                .iter()
                .any(|t| t.ends_with(" mm") && t.contains(" × "))
        };
        // The script's right-click still aims at the selected part.
        assert!(h.app.marks.contains_key(MARK_SUBJECT));
        assert!(size_row(&h), "{:?}", h.texts());
        // WHEN a short orbit runs.
        h.run("perf.orbit seconds=0.2 modes=shaded").unwrap();
        let (mut blank_frames, mut mode_frames) = (0, 0);
        for _ in 0..200 {
            h.frames(1);
            if h.app.automation.perf.last_orbit.is_some() {
                break;
            }
            if h.app.perf_blank {
                // THEN while the floor is measured nothing is drawn and the
                // scans wait.
                blank_frames += 1;
                assert!(h.scene_frame().items.is_empty());
                assert!(!h.app.marks.contains_key(MARK_SUBJECT));
                assert!(!size_row(&h));
            } else if h.app.perf_run.is_some() {
                // The modes draw the scene as the user's window does: the
                // panels' work goes on, the orbit needs no marks.
                mode_frames += 1;
                assert!(!h.app.marks.contains_key(MARK_SUBJECT));
                assert!(size_row(&h));
            }
        }
        assert!(
            blank_frames > 0 && mode_frames > 0,
            "{blank_frames} {mode_frames}"
        );
        assert!(h.app.automation.perf.last_orbit.is_some());
        // And afterwards the window works as before, still without marks
        // nobody aims at.
        h.frames(1);
        assert!(!h.app.perf_blank);
        assert!(size_row(&h));
        assert!(!h.app.marks.contains_key(MARK_SUBJECT));
    }

    #[test]
    fn a_run_counts_each_stage_after_the_skipped_frames() {
        let (mut run, _) = run_with(None, &["shaded", "points"]);
        let mut acts = Vec::new();
        let mut t = 0.0;
        let mut finished = true;
        for _ in 0..400 {
            let act = run.frame(Some(4.0), Some(2.0), 1.0, t, finished);
            // The orbit lets go one frame after it is asked to.
            finished = act != Act::Release;
            t += 1.0 / 60.0;
            acts.push(act);
            if act == Act::Done {
                break;
            }
        }
        let begins: Vec<usize> = acts
            .iter()
            .filter_map(|a| match a {
                Act::Begin(n) => Some(*n),
                _ => None,
            })
            .collect();
        assert_eq!(begins, [0, 1, 2]);
        assert_eq!(acts.iter().filter(|a| **a == Act::Release).count(), 3);
        assert_eq!(acts.last(), Some(&Act::Done));
        // Stage 0 begins, skips 10 frames, counts 0.5 s at 60 frames a
        // second (30 frames), then releases.
        let release = acts.iter().position(|a| *a == Act::Release).unwrap();
        assert_eq!(release, 1 + SKIP_FRAMES + 30);
        let (_, result) = run.end();
        let floor = result.floor.unwrap();
        assert_eq!((floor.mode.as_str(), floor.frames), (FLOOR, 30));
        let names: Vec<(&str, usize)> = result
            .modes
            .iter()
            .map(|m| (m.mode.as_str(), m.frames))
            .collect();
        assert_eq!(names, [("shaded", 30), ("points", 30)]);
        assert_eq!(result.modes[0].p95_ms, 4.0);
        assert_eq!(result.modes[0].cpu_p50_ms, Some(2.0));
    }
}
