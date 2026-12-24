//! The egui application shell: panels, the 3D viewport widget, camera
//! input, and the smoke/screenshot flags used by CI and session
//! verification. All domain work happens in [`crate::state::AppState`];
//! this module only turns input into state calls and state into draws.

use crate::hook::AppAutomation;
use crate::i18n::{Text, tr};
use crate::look::{Pen, Role};
use crate::program::{self, MoveKind};
use crate::render::geometry::{self, LineVertex};
use crate::render::plan::{self, EdgeLook, ObjectDraw};
use crate::render::{DrawItem, EdgeStyle, Globals, SceneCallback, SceneFrame, SceneRenderer};
use crate::state::{AppState, ClickTool};
use crate::transform::{Space, Subject};
use eframe::egui;
use glam::{DVec2, DVec3};
use rapid_core::diag::Severity;
use station_model::scene::{DisplayMode, ObjectId, ObjectKind, Pose, Rgba, TargetId};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use viewport::gizmo::{Handle, Mode, Steps};
use viewport::snap::SnapMode;

mod aiwin;
mod align;
mod assistant;
mod browser;
mod cell;
mod clip;
mod closest;
mod code;
mod collmatrix;
mod console;
mod context;
mod controller;
mod crashcard;
mod delete;
mod displayview;
mod dock;
mod edges;
mod ext;
mod guard;
mod handles;
mod icons;
mod inline_rename;
mod io;
mod keys;
mod kit;
mod linesview;
mod markdown;
mod measurewin;
mod movewin;
mod navigation;
mod objmenu;
mod optimizer;
mod pastewin;
mod perfrun;
mod process;
mod programming;
mod reachview;
mod rename;
mod ribbon;
mod selectview;
mod shapes;
mod shell;
mod simman;
mod simview;
mod snapview;
mod tasks;
#[doc(hidden)]
pub mod testkit;
mod tree;
mod treesel;
mod work;

pub use context::DEMO_MENUS;
pub use work::DEMO_WORK;

/// What the user works on: the gizmo's subject and what the Properties tab
/// shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Focus {
    /// Nothing.
    #[default]
    None,
    /// A station object.
    Object(ObjectId),
    /// A station target.
    Target(TargetId),
    /// The opened backup's selection (target, move, routine, work object).
    Cell,
    /// Multiple selected entities (or station path move(s)) in `state.selection`.
    Multi,
}

/// What the left mouse button does in the viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tool {
    /// Pick things.
    #[default]
    Select,
    /// Drag a rectangle in 3D to select multiple targets, paths or 3D shapes.
    BoxSelect,
    /// Pick, and drag the gizmo's arrows and planes.
    Move,
    /// Pick, and drag the gizmo's rings.
    Rotate,
    /// Pick, and drag the gizmo's scale handles (parts).
    Scale,
    /// Put a target on the surface under the click (snap mode).
    Place,
    /// Pick edges of parts to make a path along them.
    Edges,
}

impl Tool {
    fn gizmo_mode(self) -> Option<Mode> {
        match self {
            Self::Move => Some(Mode::Move),
            Self::Rotate => Some(Mode::Rotate),
            Self::Scale => Some(Mode::Scale),
            Self::Select | Self::BoxSelect | Self::Place | Self::Edges => None,
        }
    }

    /// From a `--tool` value (`TOOL_FLAGS`).
    fn from_flag(flag: &str) -> Option<Self> {
        match flag {
            "select" => Some(Self::Select),
            "box" | "box_select" => Some(Self::BoxSelect),
            "move" => Some(Self::Move),
            "rotate" => Some(Self::Rotate),
            "scale" => Some(Self::Scale),
            "place" => Some(Self::Place),
            "edges" => Some(Self::Edges),
            _ => None,
        }
    }
}

/// The `--tool` values.
pub const TOOL_FLAGS: [&str; 7] = ["select", "box", "move", "rotate", "scale", "place", "edges"];

/// The right panel's tabs without a backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum StationTab {
    #[default]
    Properties,
    Geometry,
    Program,
    Simulation,
    Robot,
}

/// The left panel's tabs: the program (a backup's tree, or the station's
/// paths and targets) and the station's objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum BrowserTab {
    #[default]
    Program,
    Station,
}

/// How the app should drive itself for verification runs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SmokeMode {
    /// Normal interactive run.
    #[default]
    Off,
    /// Render two frames, print the marker, exit (M0's `--smoke`).
    Smoke,
    /// Like `Smoke`, but save a PNG screenshot first (`--smoke-shot`).
    Shot(PathBuf),
    /// Driven by a test without a window ([`testkit::Headless`]): like the
    /// other verification runs, settings, recent files and templates are in
    /// memory, and there is no autosave, no system clipboard and no local
    /// API; the app never asks to close and takes no screenshot.
    Headless,
    /// The perf check (`--perf-check`, [`Startup::perf_check`]): like the
    /// other verification runs, but the import goes through the background
    /// task as the user's does; writes the generated torus, imports it,
    /// orbits it in every display mode with vsync off, then closes.
    PerfCheck,
}

/// Screenshot request progress for [`SmokeMode::Shot`].
const SHOT_IDLE: u8 = 0;
const SHOT_REQUESTED: u8 = 1;
const SHOT_DONE: u8 = 2;

/// How long a smoke screenshot waits for an open window to fade in (s).
const WINDOW_SETTLE_S: f64 = 0.8;

/// Which view of the program the Program panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ProgramTab {
    /// The paths and their moves.
    #[default]
    Rows,
    /// Paths from edges of parts.
    Edges,
    /// The RAPID text editor (edit, check, simulate module text directly).
    Rapid,
    /// The orientation optimizer.
    Optimize,
}

/// The eframe application.
pub struct OpenStationApp {
    /// The automation facade owning the domain state (`docs/architecture.md`
    /// "Test-automation hook": the UI and the E2E harness drive the same
    /// state).
    pub automation: AppAutomation,
    smoke: SmokeMode,
    frames: u64,
    shot_state: Arc<AtomicU8>,
    status: String,
    renderer_ok: bool,
    fitted: bool,
    /// Frame the selected object on the next viewport frame ("Fit
    /// selected").
    fit_selection: bool,
    /// How many station meshes were already handed to the renderer. Station
    /// meshes are append-only, so a count suffices.
    sent_meshes: usize,
    /// Target picked in the jog panel's "Move to" combo: also the station
    /// target being edited, highlighted in 3D.
    jog_target: Option<TargetId>,
    /// The last failed build, kept so its diagnostics stay visible.
    build_failure: Option<program::BuildResult>,
    /// Tell the renderer to drop resident meshes (a new station loaded).
    reset_meshes: bool,
    /// Which program view is open.
    program_tab: ProgramTab,
    /// The RAPID tab's last Check/Simulate build outcome (its diagnostics
    /// stay visible under the editor), with the RobotWare it was built for:
    /// once the station's target RobotWare changes it is dropped, so the tab
    /// never says "builds clean" for a version it was not checked against.
    rapid_check: Option<(String, program::BuildResult)>,
    /// Color the TCP trace by speed (blue slow → red fast) instead of
    /// traversed/ahead orange.
    trace_by_speed: bool,
    /// The imported cell's UI state (controller backups).
    cell_ui: cell::CellUi,
    /// What the user works on.
    focus: Focus,
    /// The cell's (target, work object) selection last frame: a change
    /// made by the cell's own panels moves the focus to the cell.
    last_cell_pick: (Option<usize>, Option<usize>),
    /// An opacity or colour that was dragged in Properties and is written
    /// as one `display.set` command when the drag ends (`displayview`).
    display_drag: Option<displayview::DisplayDrag>,
    /// What the left mouse button does in the viewport.
    tool: Tool,
    /// The gizmo's axes for Move and Rotate.
    space: Space,
    /// Snap increments of gizmo drags.
    steps: Steps,
    /// Drags snap without Ctrl (Ctrl then drags freely).
    snap_on: bool,
    /// The gizmo handle under the pointer.
    hover_handle: Option<Handle>,
    /// After Esc cancelled a drag: ignore the held button until released.
    swallow_drag: bool,
    /// The Properties tab's scale factor field.
    scale_factor: f64,
    /// Windows and panels shown.
    show_shortcuts: bool,
    show_about: bool,
    show_preferences: bool,
    /// The shortcuts window waits for the keys of this command.
    capturing: Option<shell::Command>,
    show_browser: bool,
    show_properties: bool,
    /// Dockable panel layout (Left / Right / Bottom / independent OS windows)
    /// and user-chosen pane widths immune to main-window resize drift.
    dock: dock::DockState,
    open_path_window: bool,
    /// File > Restore station backup's question about the folder chosen,
    /// while it waits.
    backup_ask: Option<shell::RestoreAsk>,
    /// The right panel's tab without a backup.
    station_tab: StationTab,
    /// The left panel's tab with a backup.
    browser_tab: BrowserTab,
    /// Where the 3D view was last frame (screen points).
    viewport_rect: egui::Rect,
    /// A scripted gizmo drag (`--demo-drag`).
    demo_drag: Option<handles::DemoDrag>,
    /// A scripted menu opening (`--demo-menu`).
    demo_pointer: Option<context::DemoPointer>,
    /// Where named widgets were laid out this frame (for the scripted
    /// pointer).
    marks: std::collections::HashMap<&'static str, egui::Rect>,
    /// Theme, accent, interface size and the user's shortcuts.
    settings: crate::settings::Settings,
    /// What the pointer is over in the 3D view, and where it was picked.
    hover: Option<context::Hover>,
    hover_at: Option<DVec2>,
    /// New station, paths, geometry, paths from edges.
    work: work::WorkUi,
    /// The ribbon tab shown.
    ribbon: ribbon::RibbonTab,
    /// The virtual controller's state and event log.
    vc: controller::VcState,
    /// The Code tab.
    code: code::CodeUi,
    /// The Simulation ▸ I/O tab (station and backup alike).
    io_ui: io::IoUi,
    /// The Measure tool, while open.
    measure: Option<measurewin::MeasureTool>,
    /// What the kept measurements and the live one read this frame.
    measure_view: measurewin::MeasureView,
    /// Line styles being dragged in Preferences (kept on release).
    lines_draft: Option<crate::look::Strokes>,
    /// The Move window's Align tab, while open.
    align: Option<align::AlignUi>,
    /// The Move window (offsets, pose, nudges, tool axis, align), while open.
    movewin: Option<movewin::MoveUi>,
    /// Last frame's preview robot axes (see `CellUi::ghost`).
    ghost_prev: Option<[f64; 6]>,
    /// A preview robot that stays (verification screenshots only).
    demo_ghost: Option<[f64; 6]>,
    /// Every run computing or computed, and the kept tool traces.
    sims: simman::SimManager,
    /// The Program a plate window, while open.
    plate: Option<process::PlateUi>,
    /// Where the last right-click in the 3D view was (pixel, viewport size):
    /// the menu's Program this plate uses the face there.
    menu_pick: Option<(DVec2, DVec2)>,
    /// The process templates (a library file beside the settings).
    process_lib: crate::process::ProcessLibrary,
    /// Where a click at the pointer would snap, while a point is picked.
    snap_preview: Option<snapview::SnapPreview>,
    /// Where the next view image goes, while it is being taken.
    view_image: Option<PathBuf>,
    /// The reach and configuration check made with the last simulation
    /// of the station program.
    reach: Option<crate::reach::ReachReport>,
    /// What waits for the answer about unsaved work.
    pending: Option<guard::Pending>,
    /// Leaving unsaved work was answered (Don't save, or it was saved).
    leave_ok: bool,
    /// This run's autosave (none in verification runs).
    recovery: Option<Arc<crate::recovery::Recovery>>,
    /// Work a run that did not end normally left behind, offered once.
    recover_offer: Option<PathBuf>,
    last_autosave: std::time::Instant,
    /// The window title last set.
    last_title: String,
    /// An active marquee (box-select) drag on the 3D view.
    marquee: Option<selectview::MarqueeDrag>,
    /// Sort selected targets by nearest neighbor when creating a path.
    multi_nearest_path: bool,
    /// Search filter for the Station objects browser tab.
    station_filter: String,
    /// 3D viewport overlay visibility flags.
    show_grid: bool,
    show_targets: bool,
    show_paths: bool,
    show_frames: bool,
    show_reach_envelope: bool,
    /// Automatically drive the robot via IK when selecting a target or move.
    follow_robot: bool,
    /// The trees' selectable rows in the order drawn this frame, and last
    /// frame's: Shift+click selects a range of them.
    tree_rows: Vec<crate::selection::SelKey>,
    tree_rows_prev: Vec<crate::selection::SelKey>,
    /// The row of the last plain or Ctrl click in a tree: Shift+click
    /// ranges from it.
    tree_anchor: Option<crate::selection::SelKey>,
    /// The Command line (the API typed; what the windows ran).
    console: console::ConsoleUi,
    /// This frame's egui context (commands run outside a frame's closures
    /// need it).
    egui: egui::Context,
    /// Work running in the background (progress bars in the status bar).
    tasks: tasks::Tasks,
    /// Duplicate asks about these paths: new targets or the same.
    dup_ask: Option<Vec<String>>,
    /// A delete's question (calls and targets of a path, moves of targets).
    delete_ask: Option<delete::DeleteAsk>,
    /// The Paste window (kept between pastes: it remembers the answer).
    paste_ui: pastewin::PasteUi,
    /// The Rename window, while open.
    rename_ask: Option<rename::RenameAsk>,
    /// The point the view turns about while it is turned (under the
    /// pointer where the drag began).
    orbit_pivot: Option<DVec3>,
    /// The OpenStation API for other programs on this computer, while on.
    api: Option<crate::server::Server>,
    /// Why it could not start.
    api_error: Option<String>,
    /// Requests it answered (a `--api` screenshot waits for one).
    api_served: u64,
    /// When it answered the last (the window's clock, s).
    api_last_t: f64,
    /// AI applications' requests (MCP: change cards, questions, pictures).
    ai: aiwin::AiUi,
    /// The Assistant panel (M8).
    assist: assistant::AssistUi,
    /// MCP on for this run whatever the preference (`--mcp-window`).
    mcp_forced: bool,
    /// The configuration fields for several backup targets (for which).
    multi_conf: Option<(Vec<usize>, [i64; 4])>,
    /// Where the renderer stamps the last frame that uploaded a mesh
    /// (`None` without a renderer).
    resident: Option<Arc<std::sync::atomic::AtomicU64>>,
    /// An import timed until the renderer holds it (`perf.report`).
    pending_load: Option<perfrun::PendingLoad>,
    /// A perf orbit in progress (`perf.orbit`).
    perf_run: Option<perfrun::PerfRun>,
    /// `--perf-check` in progress.
    perf_check: Option<perfrun::PerfCheck>,
    /// The 3D view draws no part (the perf orbit's empty-scene floor).
    perf_blank: bool,
    /// The scripted pointer is the perf orbit's (dropped when it is done).
    perf_pointer: bool,
    /// The last frame's `ui()` time, ms.
    last_ui_ms: f32,
    /// The Developer section: its Preferences and the install card
    /// (M8-4a1).
    ext: ext::ExtUi,
    /// The collision check in the window: the matrix editor, the contact
    /// highlight, the live highlight, the check after each station run.
    coll: collmatrix::CollisionUi,
    /// The card about a stop of an earlier run, and a crash report shown.
    crash: crashcard::CrashUi,
    /// `--crash-test`: stop on purpose on the first frame.
    crash_test: bool,
}

/// How the app starts: the command-line flags (`main.rs` documents them).
#[derive(Debug, Clone, Default)]
pub struct Startup {
    /// Smoke / screenshot driving (`--smoke`, `--smoke-shot`).
    pub smoke: SmokeMode,
    /// Global display override preset (`--demo-mode`), used by smoke
    /// screenshots and E2E runs to verify each draw path.
    pub demo_mode: Option<DisplayMode>,
    /// Simulate at startup and park playback at this fraction of the
    /// cycle (`--demo-sim`): the opened backup's entry routine, else the
    /// demo program.
    pub demo_sim: Option<f64>,
    /// What to open, in order (`--open`, repeatable): a controller backup
    /// (folder or `.tar`) or a `.ostation` replaces the station; a part
    /// file (`.step`, `.stl`, …) is imported into it.
    pub open: Vec<PathBuf>,
    /// Put the selected object (a just-imported part) at this world
    /// position, mm (`--place x,y,z`, dev).
    pub place: Option<glam::DVec3>,
    /// A target of the opened backup to select, so its editor shows, or
    /// else a station object to select and frame (`--select`).
    pub select: Option<String>,
    /// Start with the TCP trace colored by speed (`--speed-colors`).
    pub speed_colors: bool,
    /// Runs of the opened backup start where a cycle ends
    /// (`--warm-start`).
    pub warm_start: bool,
    /// The cell panel tab to show (`--tab`: run, edit, rapid, io,
    /// export).
    pub tab: Option<String>,
    /// Open the synthetic sample backup first (`--sample-cell`), as
    /// File ▸ Open sample cell does.
    pub sample_cell: bool,
    /// The viewport tool to start with (`--tool`: select, move, rotate,
    /// scale, place).
    pub tool: Option<String>,
    /// Open the keyboard-shortcuts window at startup (`--shortcuts`).
    pub shortcuts: bool,
    /// Drag the selection's gizmo with scripted mouse events
    /// (`--demo-drag`), for verification screenshots.
    pub demo_drag: bool,
    /// Open Auto-configure for the selected routine, its preview computed
    /// (`--auto-conf`, Tools ▸ Auto-configure routine).
    pub auto_conf: bool,
    /// Open a menu with scripted pointer events (`--demo-menu`: context,
    /// recent; or hover a part that is not selected: hover), for
    /// verification screenshots.
    pub demo_menu: Option<String>,
    /// Set up a scene of the work features for verification screenshots
    /// (--demo-work: new, geometry, edges, path).
    pub demo_work: Option<String>,
    /// The ribbon tab to start on (`--ribbon`: home, geometry, simulation,
    /// controller, code).
    pub ribbon: Option<String>,
    /// The theme to start with (`--theme`: dark, light, contrast); kept
    /// in memory only, like everything a verification run sets.
    pub theme: Option<String>,
    /// Open the Preferences window at startup (`--preferences`).
    pub preferences: bool,
    /// Serve the local API on this port for this run (`--api`), the
    /// preference unchanged; its connection file (`--api-file`, else the
    /// usual place).
    pub api: Option<(u16, Option<PathBuf>)>,
    /// MCP on for this run (`--mcp-window`), the preference unchanged.
    pub mcp: bool,
    /// Preferences opened at AI applications (`--preferences-ai`).
    pub preferences_ai: bool,
    /// What `--perf-check` runs (with [`SmokeMode::PerfCheck`]; the
    /// default model when `None`).
    pub perf_check: Option<crate::perf::CheckSpec>,
    /// Stop on purpose on the first frame (`--crash-test`), to check the
    /// crash report.
    pub crash_test: bool,
}

/// The `--tab` values: the backup panel's tabs.
pub const TAB_FLAGS: [&str; 12] = [
    "properties",
    "edit",
    "path",
    "paths",
    "optimize",
    "run",
    "rapid",
    "io",
    "export",
    "robot",
    "geometry",
    "edges",
];

impl OpenStationApp {
    /// Build the app and register the scene renderer with egui's wgpu
    /// callback resources, then apply the startup flags.
    #[must_use]
    pub fn new(cc: &eframe::CreationContext<'_>, startup: Startup) -> Self {
        let Startup {
            smoke,
            demo_mode,
            demo_sim,
            open,
            place,
            select,
            speed_colors,
            warm_start,
            tab,
            sample_cell,
            tool,
            shortcuts,
            demo_drag,
            auto_conf,
            demo_menu,
            demo_work,
            theme,
            preferences,
            ribbon,
            api,
            mcp,
            preferences_ai,
            perf_check,
            crash_test,
        } = startup;
        // Verification runs keep their preferences in memory: they must
        // not change the user's.
        let mut settings = match (&smoke, crate::settings::default_store()) {
            (SmokeMode::Off, Some(store)) => crate::settings::Settings::load(store),
            _ => crate::settings::Settings::in_memory(),
        };
        if let Some(t) = theme.as_deref().and_then(crate::settings::Theme::from_id) {
            // In memory (a flag is not a preference): ignore the save.
            let _ = settings.set_theme(t);
        }
        keys::apply(&cc.egui_ctx, &settings);
        // The network guard follows the preferences from the first frame
        // (and on every change: `change_settings` and the engine's
        // switches); `--api` and `--mcp-window` add theirs for this run.
        netguard::set_policy(settings.net_policy());
        if api.is_some() {
            netguard::allow(|p| p.local_api = true);
        }
        if mcp {
            netguard::allow(|p| p.mcp = true);
        }
        // Verification runs keep their list in memory: they must not change
        // the user's Open recent.
        let recent = match (&smoke, crate::recent::default_store()) {
            (SmokeMode::Off, Some(store)) => crate::recent::RecentFiles::load(store),
            _ => crate::recent::RecentFiles::in_memory(),
        };
        // Verification runs keep the process templates in memory too.
        let process_lib = match (&smoke, crate::process::default_store()) {
            (SmokeMode::Off, Some(store)) => crate::process::ProcessLibrary::load(store),
            _ => crate::process::ProcessLibrary::in_memory(),
        };
        let resident = cc.wgpu_render_state.as_ref().map(|rs| {
            // Sample count 1 matches `NativeOptions::multisampling = 0`
            // in main.rs; both must change together.
            let renderer = SceneRenderer::new(&rs.device, rs.target_format, 1);
            let resident = renderer.resident_frame();
            rs.renderer.write().callback_resources.insert(renderer);
            resident
        });
        let renderer_ok = resident.is_some();
        // The graphics adapter, for the log and the diagnostics bundle.
        if let Some(rs) = cc.wgpu_render_state.as_ref() {
            let info = rs.adapter.get_info();
            let gpu = format!(
                "{} ({:?}, driver {} {})",
                info.name, info.backend, info.driver, info.driver_info
            );
            log::info!(target: "openstation", "graphics: {gpu}");
            crate::diag::set_gpu(gpu);
        }
        let mut state = AppState::demo();
        state.station.global_mode = demo_mode;
        let mut automation = AppAutomation::new(state);
        // File ▸ Open recent and the `recent.*` commands share the list.
        automation.recent = recent;
        // The log and crash folders: the user's, unless this is a
        // verification run (they keep everything in memory).
        if smoke == SmokeMode::Off {
            automation.diag = crate::diag::DiagDirs::user_default()
                .map(|d| crate::diag::DiagDirs { window: true, ..d });
            // Source mode's commands work in the user's source folders.
            automation.source = crate::source::Place::User;
        }
        let mut app = Self {
            automation,
            smoke,
            frames: 0,
            shot_state: Arc::new(AtomicU8::new(SHOT_IDLE)),
            status: tr(Text::StatusReady).to_owned(),
            renderer_ok,
            fitted: false,
            fit_selection: false,
            sent_meshes: 0,
            jog_target: None,
            build_failure: None,
            reset_meshes: false,
            program_tab: ProgramTab::default(),
            rapid_check: None,
            trace_by_speed: speed_colors,
            cell_ui: cell::CellUi::default(),
            focus: Focus::None,
            last_cell_pick: (None, None),
            display_drag: None,
            tool: Tool::Select,
            space: Space::World,
            steps: Steps::default(),
            snap_on: false,
            hover_handle: None,
            swallow_drag: false,
            scale_factor: 1.0,
            show_shortcuts: false,
            show_about: false,
            show_preferences: preferences,
            capturing: None,
            show_browser: true,
            show_properties: true,
            dock: dock::DockState::default(),
            open_path_window: false,
            backup_ask: None,
            station_tab: StationTab::Properties,
            browser_tab: BrowserTab::Program,
            viewport_rect: egui::Rect::NOTHING,
            demo_drag: None,
            demo_pointer: demo_menu
                .as_deref()
                .and_then(context::DemoPointer::for_menu),
            marks: std::collections::HashMap::new(),
            settings,
            hover: None,
            hover_at: None,
            work: work::WorkUi::default(),
            ribbon: ribbon::RibbonTab::default(),
            vc: controller::VcState::default(),
            code: code::CodeUi::default(),
            io_ui: io::IoUi::default(),
            measure: None,
            measure_view: measurewin::MeasureView::default(),
            lines_draft: None,
            align: None,
            snap_preview: None,
            movewin: None,
            ghost_prev: None,
            demo_ghost: None,
            sims: simman::SimManager::default(),
            plate: None,
            menu_pick: None,
            process_lib,
            view_image: None,
            reach: None,
            pending: None,
            leave_ok: false,
            recovery: None,
            recover_offer: None,
            last_autosave: std::time::Instant::now(),
            last_title: String::new(),
            marquee: None,
            multi_nearest_path: true,
            station_filter: String::new(),
            show_grid: true,
            show_targets: true,
            show_paths: true,
            show_frames: true,
            show_reach_envelope: false,
            follow_robot: false,
            tree_rows: Vec::new(),
            tree_rows_prev: Vec::new(),
            tree_anchor: None,
            console: console::ConsoleUi::default(),
            egui: cc.egui_ctx.clone(),
            tasks: tasks::Tasks::default(),
            dup_ask: None,
            delete_ask: None,
            paste_ui: pastewin::PasteUi::default(),
            rename_ask: None,
            orbit_pivot: None,
            api: None,
            api_error: None,
            api_served: 0,
            api_last_t: 0.0,
            ai: aiwin::AiUi::scrolled(preferences_ai),
            assist: assistant::AssistUi::default(),
            mcp_forced: mcp,
            multi_conf: None,
            resident,
            pending_load: None,
            perf_run: None,
            perf_check: None,
            perf_blank: false,
            perf_pointer: false,
            last_ui_ms: 0.0,
            ext: ext::ExtUi::default(),
            coll: collmatrix::CollisionUi::default(),
            crash: crashcard::CrashUi::default(),
            crash_test,
        };
        if app.smoke == SmokeMode::PerfCheck {
            app.perf_check = Some(perfrun::PerfCheck::new(perf_check.unwrap_or_default()));
        }
        if app.smoke == SmokeMode::Off
            && let Some(dir) = crate::recovery::default_dir()
        {
            let r = crate::recovery::Recovery::start(dir, &std::process::id().to_string());
            app.recover_offer = r.left_behind().into_iter().next();
            app.recovery = Some(Arc::new(r));
        }
        // An earlier run that stopped on an error: its card (shown with the
        // recovery offer when both apply). Verification runs have no
        // diagnostics folder.
        if app.smoke == SmokeMode::Off {
            app.offer_crash_reports();
        }
        app.assistant_prime_keys();
        if sample_cell {
            app.open_sample_cell();
        }
        for path in &open {
            if crate::state::is_backup_path(path) {
                app.open_backup(path);
            } else if station_model::import::Format::from_path(path).is_some() {
                // A mesh or STEP part joins the station opened so far.
                app.import_file(path);
            } else {
                app.load_station_file(path);
            }
        }
        app.show_shortcuts = shortcuts;
        app.demo_drag = demo_drag.then(handles::DemoDrag::default);
        if sample_cell || !open.is_empty() {
            app.automation.state.station.global_mode = demo_mode;
            app.cell_ui.warm_start = warm_start;
        }
        if let Some(at) = place
            && let Some(id) = app.automation.state.selected
        {
            let rotation = app
                .automation
                .state
                .station
                .object(id)
                .map_or(glam::DQuat::IDENTITY, |o| o.local_pose.rotation);
            let pose = Pose {
                translation: at,
                rotation,
            };
            app.automation.state.set_object_pose(id, pose);
        }
        if let Some(frac) = demo_sim {
            if app.automation.state.cell.is_some() {
                app.run_cell_now();
            } else {
                app.run_simulation();
            }
            app.automation.playback.playing = false;
            if let Some(sim) = &app.automation.last_sim {
                app.automation.playback.t = sim.report.cycle_time_s.max(0.0) * frac.clamp(0.0, 1.0);
            }
            app.apply_playback();
        }
        if let Some(name) = select {
            if app.select_cell_target(&name) {
                app.focus = Focus::Cell;
            } else if let Some(t) = app.automation.state.target_by_name(&name) {
                app.set_focus(Focus::Target(t));
            } else {
                // Otherwise a station object by name, framed (verification
                // shots of an imported part).
                match app.automation.state.object_by_name(&name) {
                    Ok(id) => {
                        app.set_focus(Focus::Object(id));
                        app.fit_selection = true;
                    }
                    Err(_) => {
                        app.status = crate::i18n::tc(crate::i18n::CellText::SelectMissing)
                            .replacen("{}", &name, 1);
                    }
                }
            }
            app.last_cell_pick = app.cell_ui.pick_key();
        }
        if let Some(t) = tab.as_deref().and_then(cell::CellTab::from_flag) {
            app.cell_ui.tab = t;
            if t == cell::CellTab::Optimize {
                app.analyze_now();
            }
        }
        if auto_conf {
            app.run_command(&cc.egui_ctx, shell::Command::AutoConfigure);
        }
        // After the selection, so its status line says what the tool needs.
        if let Some(t) = tool.as_deref().and_then(Tool::from_flag) {
            app.set_tool(t);
        }
        if let Some(name) = demo_work.as_deref() {
            app.demo_work(name);
        }
        if let Some(tab) = ribbon.as_deref().and_then(|r| {
            ribbon::RibbonTab::ALL
                .into_iter()
                .find(|t| t.label().eq_ignore_ascii_case(r))
        }) {
            app.set_ribbon(tab);
            if tab == ribbon::RibbonTab::Code && app.automation.state.cell.is_none() {
                let _ = app.automation.state.sync_to_rapid();
            }
            if tab == ribbon::RibbonTab::Code && demo_menu.as_deref() == Some("complete") {
                app.code_demo_completion();
            }
        }
        if demo_menu.as_deref() == Some("measure") {
            app.demo_measures();
        }
        if demo_menu.as_deref() == Some("lines") {
            let first = app
                .automation
                .state
                .program
                .paths
                .first()
                .map(|p| p.name.clone());
            let mut calls = vec![
                crate::api::Call::new("view.lines")
                    .with("weight", "bold")
                    .with("scheme", "vivid"),
            ];
            if let Some(p) = first {
                calls.push(crate::api::Call::new("select").with("paths", p));
            }
            app.run_calls(calls);
        }
        if demo_menu.as_deref() == Some("collisions") {
            app.demo_collisions();
        }
        // The unsaved-work question, the recovery offer, and a copy and
        // paste of the demo plate, for verification screenshots.
        match demo_menu.as_deref() {
            Some("unsaved") => app.pending = Some(guard::Pending::Quit),
            Some("recover") => app.recover_offer = Some(PathBuf::from("demo-autosave.ostation")),
            // Right-click, then Hide, on the demo plate. The demo's path
            // runs over the plate's centre, where the scripted pointer
            // aims: with every kind selectable the click takes a move of
            // that path, whose menu has no Hide. Parts only, so the click
            // takes the plate.
            Some("hide") => {
                if let Ok(id) = app.automation.state.object_by_name("Plate") {
                    app.set_focus(Focus::Object(id));
                }
                app.automation.state.selection_filter = crate::selection::SelectionFilter::Shapes;
            }
            // The plate's Opacity slider in Properties, dragged by the
            // scripted pointer; the Command line open to show what the
            // drag became.
            Some("opacity") => {
                if let Ok(id) = app.automation.state.object_by_name("Plate") {
                    app.set_focus(Focus::Object(id));
                }
                app.console.open = true;
            }
            Some("clip") => {
                if let Ok(id) = app.automation.state.object_by_name("Plate") {
                    app.set_focus(Focus::Object(id));
                    app.copy_selection(&cc.egui_ctx, false);
                    app.paste_command();
                }
            }
            // The Place tool's snap preview: the demo plate's corner
            // (Vertex), the STEP plate's hole rim (Circle centre).
            Some("snap") => {
                if let Ok(id) = app.automation.state.object_by_name("Plate") {
                    app.set_focus(Focus::Object(id));
                }
                app.automation.state.snap_mode = SnapMode::Vertex;
                app.set_tool(Tool::Place);
            }
            Some("snaprim") => {
                app.run_command(&cc.egui_ctx, shell::Command::AddStepPlate);
                if let Ok(id) = app.automation.state.object_by_name("PlasmaPlate") {
                    app.set_focus(Focus::Object(id));
                    app.fit_selection = true;
                }
                app.automation.state.snap_mode = SnapMode::CircleCentre;
                app.set_tool(Tool::Place);
            }
            Some("align") => app.demo_align(false),
            Some("alignpath") => app.demo_align(true),
            Some("tostation") => app.demo_code_to_station(),
            Some("ortho") => app.automation.state.camera.orthographic = true,
            Some(m @ ("movewin" | "confghost" | "treeshift")) => app.demo_move_scene(m),
            Some("simman") => app.demo_sim_manager(),
            // The I/O tab set up through the io.* commands, after a run.
            Some("io") => app.demo_io(),
            // Two paths selected, one of them dragged onto a third: both
            // are called (the scripted drag below).
            Some("dragcalls") => {
                for name in ["Cut_A", "Cut_B"] {
                    if let Ok(call) = crate::api::Call::parse(&format!("path.new name={name}")) {
                        let _ = app.run_call(&call);
                    }
                }
                if let Ok(call) = crate::api::Call::parse("select paths=Path_10,Cut_A") {
                    let _ = app.run_call(&call);
                }
            }
            // Renamed in place: paths to click on (the scripted clicks,
            // typing and Tab below).
            Some("inlinerename" | "inlinebad") if app.automation.state.cell.is_none() => {
                for name in ["Cut_A", "Cut_B"] {
                    if let Ok(call) = crate::api::Call::parse(&format!("path.new name={name}")) {
                        let _ = app.run_call(&call);
                    }
                }
            }
            Some(
                m @ ("console" | "repeat" | "dupask" | "multitargets" | "tasks" | "delpath"
                | "deltargets" | "paste" | "selecttargets" | "rename" | "batchrename"),
            ) => {
                app.demo_round(m);
            }
            // An AI application's change card or question (MCP).
            Some(m @ ("aicard" | "aiask" | "aisetup")) if app.automation.state.cell.is_none() => {
                app.mcp_demo(m);
            }
            // The assistant at work with a scripted provider (no network).
            Some(m @ ("assistant" | "assistantauto" | "assistantmd"))
                if app.automation.state.cell.is_none() =>
            {
                app.assistant_demo(m);
            }
            Some("aiproviders") => {
                app.show_preferences = true;
                app.assistant_prefs_demo();
            }
            Some(m @ ("plate" | "platemenu" | "platealign")) => {
                app.run_command(&cc.egui_ctx, shell::Command::AddStepPlate);
                if let Ok(id) = app.automation.state.object_by_name("PlasmaPlate") {
                    app.set_focus(Focus::Object(id));
                    app.fit_selection = true;
                }
                if m != "platemenu" {
                    app.open_plate();
                }
                if m == "platealign"
                    && let Some(p) = app.plate.as_mut()
                {
                    p.align_on = true;
                    p.align.x = crate::process::AlignX::TowardRobot;
                    p.align.lead_deg = 5.0;
                }
            }
            _ => {}
        }
        // The local API, when the user switched it on (never in
        // verification runs: their settings are in memory, off).
        if let Some((port, file)) = api {
            // `--api`: this run only (a screenshot waits for a client).
            let ctx = app.egui.clone();
            let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || ctx.request_repaint());
            match crate::server::Server::start(
                port,
                file.or_else(crate::server::default_file),
                wake,
                netguard::Purpose::LocalApi,
            ) {
                Ok(s) => {
                    s.set_mcp(app.mcp_forced || app.settings.mcp_server());
                    app.api = Some(s);
                }
                Err(e) => app.api_error = Some(e.to_string()),
            }
        } else if (app.settings.api_server() || app.settings.mcp_server())
            && app.smoke == SmokeMode::Off
        {
            app.start_api();
        }
        // The journal starts empty: what the flags set up is the start.
        app.automation.state.journal = crate::journal::Journal::default();
        app
    }

    fn state(&mut self) -> &mut AppState {
        &mut self.automation.state
    }

    // ---- Panels -------------------------------------------------------

    fn mode_label(mode: DisplayMode) -> &'static str {
        match mode {
            DisplayMode::Shaded => tr(Text::ModeShaded),
            DisplayMode::ShadedEdges => tr(Text::ModeShadedEdges),
            DisplayMode::Wireframe => tr(Text::ModeWireframe),
            DisplayMode::Points => tr(Text::ModePoints),
            DisplayMode::BoundingBox => tr(Text::ModeBoundingBox),
        }
    }

    fn snap_label(mode: SnapMode) -> &'static str {
        match mode {
            SnapMode::Vertex => tr(Text::SnapVertex),
            SnapMode::EdgeMidpoint => tr(Text::SnapEdgeMidpoint),
            SnapMode::FaceOrigin => tr(Text::SnapFaceOrigin),
            SnapMode::CircleCentre => tr(Text::SnapCircleCentre),
            SnapMode::Free => tr(Text::SnapFree),
        }
    }

    /// Reset the view-side state after the whole station was replaced.
    fn reset_after_load(&mut self) {
        self.automation.last_sim = None;
        self.automation.collisions = None;
        self.forget_runs();
        self.build_failure = None;
        self.jog_target = None;
        self.automation.playback.playing = false;
        self.automation.playback.t = 0.0;
        self.automation.playback.rate = 1.0;
        self.fitted = false;
        self.sent_meshes = 0;
        self.reset_meshes = true;
        self.rapid_check = None;
    }

    // ---- Station archive (save / load / transfer package) ---------------

    /// Save to where the station was loaded from, or `station.ostation` in
    /// the working directory on first save.
    fn save_station(&mut self) {
        let path = self
            .automation
            .state
            .station_path
            .clone()
            .unwrap_or_else(|| {
                std::env::current_dir()
                    .unwrap_or_default()
                    .join("station.ostation")
            });
        match crate::archive::save_file(&self.automation.state, &path) {
            Ok(()) => {
                self.automation.state.station_path = Some(path.clone());
                self.status =
                    tr(Text::StatusStationSaved).replacen("{}", &path.display().to_string(), 1);
                self.remember(&path);
                self.saved_now();
            }
            Err(e) => {
                self.status = tr(Text::StatusStationSaveFailed).replacen("{}", &e.to_string(), 1);
            }
        }
    }

    /// Replace the whole app state with a station loaded from `path`;
    /// whether it loaded (the status bar says what happened either way).
    fn load_station_file(&mut self, path: &std::path::Path) -> bool {
        // Timed from here until every mesh of it is drawn (`perf.report`).
        let started = std::time::Instant::now();
        let (loaded, timing) = crate::archive::load_file_timed(path);
        match loaded {
            Ok(mut state) => {
                let load = crate::perf::LoadResult::station(path, &timing, &state);
                state.station_path = Some(path.to_path_buf());
                let notes = std::mem::take(&mut state.load_notes);
                let restored_cell = state
                    .cell
                    .as_ref()
                    .map(|c| cell::CellUi::for_cell(c, c.origin.display().to_string()));
                self.automation.state = state;
                self.reset_after_load();
                if let Some(cu) = restored_cell {
                    self.cell_ui = cu;
                    self.check_reach();
                } else {
                    self.cell_ui = cell::CellUi::default();
                }
                let mut msg =
                    tr(Text::StatusStationLoaded).replacen("{}", &path.display().to_string(), 1);
                if !notes.is_empty() {
                    msg.push_str("  ");
                    msg.push_str(&notes.join(" "));
                }
                self.status = msg;
                self.remember(path);
                self.note_station_load(started, load);
                true
            }
            Err(e) => {
                self.status = tr(Text::StatusStationLoadFailed)
                    .replacen("{}", &path.display().to_string(), 1)
                    .replacen("{}", &e.to_string(), 1);
                false
            }
        }
    }

    pub(super) fn robot_panel(&mut self, ui: &mut egui::Ui) {
        if self.automation.state.cell.is_none() {
            self.robot_tool_section(ui);
            ui.separator();
        }
        let state = &mut self.automation.state;
        let Some(robot) = &mut state.robot else {
            return;
        };

        // Joint sliders (degrees, clamped by the verified limits).
        let mut changed: Option<(usize, f64)> = None;
        for (i, lim) in robot.model.limits.iter().enumerate() {
            let mut deg = robot.joints[i].to_degrees();
            let label = tr(Text::JogAxis).replacen("{}", &(i + 1).to_string(), 1);
            ui.horizontal(|ui| {
                ui.label(label);
                let resp = ui.add(
                    crate::ui::kit::slider(&mut deg, lim.min.to_degrees()..=lim.max.to_degrees())
                        .suffix("°"),
                );
                if resp.changed() {
                    changed = Some((i, deg.to_radians()));
                }
            });
        }
        if let Some((axis, value)) = changed {
            robot.set_joint(&mut state.station, axis, value);
        }
        if ui.button(tr(Text::JogHome)).clicked() {
            robot.set_joints(&mut state.station, [0.0; 6]);
        }
        ui.separator();

        // Flange and configuration readout.
        if let Some(f) = robot.flange_world(&state.station) {
            ui.monospace(format_flange_status(f.translation));
        }
        if robot.tool.is_some()
            && let Some(tcp) = robot.tcp_world(&state.station)
        {
            let (z, y, x) = tcp.rotation.to_euler(glam::EulerRot::ZYX);
            ui.monospace(format!(
                "TCP {}: ({:.1}, {:.1}, {:.1}) mm  Z {:.1}° Y {:.1}° X {:.1}°",
                robot.tool_name(),
                tcp.translation.x,
                tcp.translation.y,
                tcp.translation.z,
                z.to_degrees(),
                y.to_degrees(),
                x.to_degrees()
            ));
        }
        if let Some(conf) = kine::ik::conf_data(&robot.model, &robot.joints) {
            ui.monospace(
                tr(Text::JogConf)
                    .replacen("{}", &conf.cf1.to_string(), 1)
                    .replacen("{}", &conf.cf4.to_string(), 1)
                    .replacen("{}", &conf.cf6.to_string(), 1)
                    .replacen("{}", &conf.cfx.to_string(), 1),
            );
        }
        ui.separator();

        // An imported cell's targets are moved to from its Edit tab ("Move
        // robot here", with the target's tool and configuration).
        if state.cell.is_some() {
            return;
        }

        // Move the flange onto a programmed target.
        let targets: Vec<(TargetId, String)> = state
            .station
            .targets()
            .iter()
            .map(|t| (t.id, t.name.clone()))
            .collect();
        if targets.is_empty() {
            ui.label(tr(Text::JogNoTargets));
            return;
        }
        if self
            .jog_target
            .is_none_or(|sel| !targets.iter().any(|(id, _)| *id == sel))
        {
            self.jog_target = targets.first().map(|(id, _)| *id);
        }
        let selected_name = self
            .jog_target
            .and_then(|sel| targets.iter().find(|(id, _)| *id == sel))
            .map_or(String::new(), |(_, name)| name.clone());
        let mut do_move: Option<(TargetId, String)> = None;
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("jog_target")
                .selected_text(&selected_name)
                .show_ui(ui, |ui| {
                    for (id, name) in &targets {
                        ui.selectable_value(&mut self.jog_target, Some(*id), name);
                    }
                });
            if ui.button(tr(Text::JogMoveToTarget)).clicked()
                && let Some(sel) = self.jog_target
            {
                do_move = Some((sel, selected_name.clone()));
            }
        });
        if let Some((target, name)) = do_move {
            self.move_robot_to(target, &name);
        }
    }

    /// Jog the robot onto a station target and say how it stands there.
    fn move_robot_to(&mut self, target: TargetId, name: &str) {
        self.status = match self.automation.state.move_robot_to_target(target) {
            Ok(sol) => {
                let c = sol.conf;
                tr(Text::StatusRobotMoved)
                    .replacen("{}", name, 1)
                    .replacen("{}", &c.cf1.to_string(), 1)
                    .replacen("{}", &c.cf4.to_string(), 1)
                    .replacen("{}", &c.cf6.to_string(), 1)
                    .replacen("{}", &c.cfx.to_string(), 1)
            }
            Err(e) => tr(Text::StatusRobotMoveFailed)
                .replacen("{}", name, 1)
                .replacen("{}", &e.to_string(), 1),
        };
    }

    // ---- Program panel (M5 slice) ---------------------------------------

    fn program_panel(&mut self, ui: &mut egui::Ui) {
        use crate::i18n::{WorkText as W, tw};
        kit::segmented(
            ui,
            &mut self.program_tab,
            &[
                (ProgramTab::Rows, tw(W::TabPaths)),
                (ProgramTab::Edges, tw(W::TabFromEdges)),
                (ProgramTab::Optimize, tw(W::TabOptimize)),
                (ProgramTab::Rapid, tr(Text::ProgramTabRapid)),
            ],
        );
        ui.add_space(6.0);

        match self.program_tab {
            ProgramTab::Optimize => {
                self.optimizer_panel(ui);
                return;
            }
            ProgramTab::Rows => self.path_editor(ui),
            ProgramTab::Edges => {
                self.edge_path_panel(ui);
                return;
            }
            ProgramTab::Rapid => self.program_rapid_tab(ui),
        }

        self.reach_card(ui);
        self.station_sim_results(ui);
    }

    /// The last run of the station program: cycle time, playback, log,
    /// source; or a failed build's diagnostics.
    fn station_sim_results(&mut self, ui: &mut egui::Ui) {
        // Results shared by both tabs: a failed row build's diagnostics, or
        // the last run (whichever path produced it).
        if let Some(failed) = &self.build_failure {
            show_diagnostics(ui, &failed.diagnostics, "prog_fail_diags");
            show_source(ui, &failed.source, "prog_fail_src");
            return;
        }
        let mut play_act = simman::PlayRowAct::Nothing;
        if let Some(sim) = &self.automation.last_sim {
            let dur = sim.report.cycle_time_s.max(0.0);
            ui.separator();
            ui.monospace(tr(Text::ProgramCycleTime).replacen("{}", &format!("{dur:.2}"), 1));
            play_act = simman::play_row(ui, &mut self.automation.playback, dur);
            if !sim.diagnostics.is_empty() {
                show_diagnostics(ui, &sim.diagnostics, "prog_diags");
            }
            let log_title =
                tr(Text::ProgramLog).replacen("{}", &sim.report.log.len().to_string(), 1);
            egui::CollapsingHeader::new(log_title)
                .id_salt("prog_log_h")
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("prog_log_s")
                        .max_height(160.0)
                        .min_scrolled_height(160.0)
                        .show(ui, |ui| {
                            for line in &sim.report.log {
                                ui.monospace(line);
                            }
                        });
                });
            show_source(ui, &sim.source, "prog_src");
        }
        self.do_play_row(play_act);
    }

    /// The RAPID text editor (the RAPID tab): edit module text directly,
    /// regenerate it from the rows, check it with the real toolchain, or
    /// simulate it as written (entry `main`).
    fn program_rapid_tab(&mut self, ui: &mut egui::Ui) {
        use crate::i18n::{WorkText as W, tw};
        let robotware = self.automation.state.program.robotware.clone();
        let status = self.automation.state.rapid_status();
        programming::rapid_status_line(ui, status);
        let mut sync = false;
        let mut to_station = false;
        let mut export = false;
        ui.horizontal_wrapped(|ui| {
            let key = shell::shortcut_text(ui.ctx(), shell::Command::SyncRapid).unwrap_or_default();
            if ui
                .button(tw(W::SyncToRapid))
                .on_hover_text(format!("{}  {key}", tw(W::SyncHint)))
                .clicked()
            {
                sync = true;
            }
            let has = self.automation.state.rapid.is_some();
            let key =
                shell::shortcut_text(ui.ctx(), shell::Command::SyncStation).unwrap_or_default();
            if ui
                .add_enabled(has, egui::Button::new(tw(W::SyncToStation)))
                .on_hover_text(format!("{}  {key}", tw(W::BtnToStationTip)))
                .clicked()
            {
                to_station = true;
            }
            if ui
                .add_enabled(has, egui::Button::new(tr(Text::ProgramCheck)))
                .clicked()
            {
                self.check_rapid_text(&robotware);
            }
            if ui
                .add_enabled(has, egui::Button::new(tr(Text::ProgramRunText)))
                .clicked()
            {
                self.run_rapid_text(&robotware);
            }
            if ui
                .add_enabled(has, egui::Button::new(tw(W::ExportMenu)))
                .clicked()
            {
                export = true;
            }
        });
        if sync {
            self.sync_to_rapid_asked();
        }
        if to_station {
            self.sync_station_from_code();
        }
        if export {
            self.open_export_backup();
        }
        match self.automation.state.rapid.as_mut() {
            Some(code) => {
                egui::ScrollArea::vertical()
                    .id_salt("rapid_edit")
                    .max_height(320.0)
                    .min_scrolled_height(320.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut code.text)
                                .code_editor()
                                .desired_width(f32::INFINITY)
                                .desired_rows(18),
                        );
                    });
            }
            None => {
                ui.label(egui::RichText::new(tw(W::RapidEmptyHint)).weak());
            }
        }
        if self
            .rapid_check
            .as_ref()
            .is_some_and(|(built_for, _)| *built_for != robotware)
        {
            self.rapid_check = None;
        }
        if let Some((_, check)) = &self.rapid_check {
            if !check.diagnostics.is_empty() {
                show_diagnostics(ui, &check.diagnostics, "rapid_diags");
            }
            if check.is_clean() {
                ui.label(tr(Text::ProgramChecksClean).replacen("{}", &robotware, 1));
            }
        }
        if self.code.sync_report.is_some() {
            ui.add_space(4.0);
            self.code_sync_report(ui);
        }
    }
    /// Run the parse/check/lower pipeline on the RAPID tab's text and keep
    /// the outcome for the tab.
    fn check_rapid_text(&mut self, robotware: &str) {
        let text = self
            .automation
            .state
            .rapid
            .as_ref()
            .map(|c| c.text.clone())
            .unwrap_or_default();
        match program::build_source(text, robotware) {
            Ok(built) => {
                let errors = built
                    .diagnostics
                    .iter()
                    .filter(|d| d.severity == Severity::Error)
                    .count();
                self.status = if built.is_clean() {
                    tr(Text::StatusCheckOk).replacen("{}", robotware, 1)
                } else {
                    tr(Text::StatusCheckFailed).replacen("{}", &format!("{errors} error(s)"), 1)
                };
                self.rapid_check = Some((robotware.to_owned(), built));
            }
            Err(e) => {
                self.status = tr(Text::StatusCheckFailed).replacen("{}", &e.to_string(), 1);
                self.rapid_check = None;
            }
        }
    }

    /// Simulate the RAPID tab's text as written.
    fn run_rapid_text(&mut self, robotware: &str) {
        self.build_failure = None;
        self.rapid_check = None;
        crate::diag::log_run_start(crate::i18n::tw(crate::i18n::WorkText::RunLabelRapid));
        let result = {
            let state = &self.automation.state;
            match state.robot.as_ref() {
                Some(robot) => program::simulate_source_with(
                    &state.station,
                    robot,
                    state
                        .rapid
                        .as_ref()
                        .map(|c| c.text.clone())
                        .unwrap_or_default(),
                    robotware,
                    "main",
                    &program::RunControls {
                        io: state.io.setup_for_run(None),
                        ..program::RunControls::default()
                    },
                ),
                None => Err(program::SimError::Program(program::ProgramError::NoRobot)),
            }
        };
        match result {
            Ok(sim) => self.accept_simulation(
                sim,
                fill_run_label(crate::i18n::tw(crate::i18n::WorkText::RunLabelRapid)),
            ),
            Err(e) => {
                self.status = tr(Text::StatusSimBuildFailed).replacen("{}", &e.to_string(), 1);
                if let program::SimError::Build(b) = e {
                    // The text tab shows its own diagnostics under the editor.
                    self.rapid_check = Some((robotware.to_owned(), *b));
                }
            }
        }
    }

    /// Build + run the station program on the virtual controller and keep
    /// the outcome for the panel, the probes and playback; its collision
    /// check follows (D24).
    fn run_simulation(&mut self) {
        self.run_station_simulation(true);
    }

    /// [`Self::run_simulation`]; `check` says whether the collision check
    /// follows this run (`simulate collisions=false` says no). The choice
    /// travels with the run, so another run finishing first does not take
    /// it.
    fn run_station_simulation(&mut self, check: bool) {
        self.build_failure = None;
        crate::diag::log_run_start("main");
        // Verification runs simulate at once (the screenshot shows it).
        if self.smoke != SmokeMode::Off {
            let result = {
                let state = &self.automation.state;
                match state.robot.as_ref() {
                    Some(robot) => program::simulate_with(
                        &state.station,
                        robot,
                        &state.program,
                        &program::RunControls {
                            io: state.io.setup_for_run(None),
                            ..program::RunControls::default()
                        },
                    ),
                    None => Err(program::SimError::Program(program::ProgramError::NoRobot)),
                }
            };
            self.finish_simulation(result, check);
            return;
        }
        // The RAPID is written here (quick); building and running it go to
        // the background with the robot time reached and Cancel.
        let state = &self.automation.state;
        let prepared = match state.robot.as_ref() {
            Some(robot) => program::generate_source(&state.station, Some(robot), &state.program)
                .map(|source| {
                    (
                        robot.model.clone(),
                        state
                            .station
                            .world_pose(robot.base)
                            .unwrap_or(station_model::scene::Pose::IDENTITY),
                        robot.joints,
                        source,
                        state.program.robotware.clone(),
                        state.io.setup_for_run(None),
                    )
                })
                .map_err(program::SimError::Program),
            None => Err(program::SimError::Program(program::ProgramError::NoRobot)),
        };
        let (model, base, joints, source, robotware, io) = match prepared {
            Ok(p) => p,
            Err(e) => {
                self.finish_simulation(Err(e), check);
                return;
            }
        };
        let label = shell::fill(
            crate::i18n::tw(crate::i18n::WorkText::TaskSimulating),
            &[&"main"],
        );
        self.spawn_task(label, false, move |progress| {
            let ms = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            // The task's Cancel stops the run; its bar shows the robot time.
            let watch = {
                let (ms, stop, progress) = (
                    std::sync::Arc::clone(&ms),
                    std::sync::Arc::clone(&stop),
                    std::sync::Arc::clone(&progress),
                );
                std::thread::spawn(move || {
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        if progress.cancelled() {
                            stop.store(true, std::sync::atomic::Ordering::Relaxed);
                            break;
                        }
                        #[allow(clippy::cast_precision_loss, reason = "seconds shown")]
                        let s = ms.load(std::sync::atomic::Ordering::Relaxed) as f64 / 1000.0;
                        progress.set_phase(&format!("{s:.1} s of robot time"));
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                })
            };
            let controls = program::RunControls {
                stop: Some(std::sync::Arc::clone(&stop)),
                progress_ms: Some(ms),
                io,
            };
            let result =
                program::run_source(&model, base, joints, source, &robotware, "main", &controls);
            let cancelled = progress.cancelled();
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = watch.join();
            Box::new(move |app: &mut OpenStationApp| {
                if cancelled {
                    app.status =
                        crate::i18n::tw(crate::i18n::WorkText::StatusSimCancelled).to_owned();
                } else {
                    app.finish_simulation(result, check);
                }
            })
        });
    }

    /// A station run finished (or could not start); `check`: its collision
    /// check follows.
    fn finish_simulation(
        &mut self,
        result: Result<program::Simulation, program::SimError>,
        check: bool,
    ) {
        match result {
            Ok(sim) => self.accept_station_run(sim, fill_run_label("main"), check),
            Err(e) => {
                self.status = tr(Text::StatusSimBuildFailed).replacen("{}", &e.to_string(), 1);
                if let program::SimError::Build(b) = e {
                    self.build_failure = Some(*b);
                }
            }
        }
        // The reach and configuration check goes with every run.
        self.station_reach(None);
    }

    /// Keep a finished run for the panel, the probes, playback and the
    /// viewport's TCP trace.
    fn accept_simulation(&mut self, sim: program::Simulation, label: String) {
        self.accept_station_run(sim, label, true);
    }

    /// [`Self::accept_simulation`]; `check`: the collision check follows.
    fn accept_station_run(&mut self, sim: program::Simulation, label: String, check: bool) {
        self.status = match &sim.report.error {
            None => {
                tr(Text::StatusSimOk).replacen("{}", &format!("{:.2}", sim.report.cycle_time_s), 1)
            }
            Some(e) => tr(Text::StatusSimRunFailed).replacen("{}", &e.message, 1),
        };
        let rate = self.automation.playback.rate;
        self.install_run(label, sim, None, rate, true);
        // Every station run is checked for collisions, in the background
        // (D24), unless this one was asked for without.
        self.check_after_station_run(check);
    }

    /// Drive the robot to the run's joints at the playback time, as
    /// `playback.seek` does (without a run, or a run with no motion, the
    /// robot stays where it is).
    fn apply_playback(&mut self) {
        let t = self.automation.playback.t;
        let _ = self.automation.seek(t);
    }

    /// Advance playback once per frame while playing.
    fn tick_playback(&mut self, ctx: &egui::Context) {
        let playback = &mut self.automation.playback;
        if !playback.playing {
            return;
        }
        let Some(dur) = self
            .automation
            .last_sim
            .as_ref()
            .map(|s| s.report.cycle_time_s)
        else {
            playback.playing = false;
            return;
        };
        playback.t += f64::from(ctx.input(|i| i.stable_dt)) * playback.rate;
        if playback.t >= dur {
            playback.t = dur;
            playback.playing = false;
        }
        self.apply_playback();
        self.follow_pointer();
        ctx.request_repaint();
    }

    // ---- Viewport -----------------------------------------------------

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let size = ui.available_size();
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        if rect.width() < 1.0 || rect.height() < 1.0 {
            return;
        }
        self.viewport_rect = rect;
        let vp = DVec2::new(f64::from(rect.width()), f64::from(rect.height()));
        let aspect = vp.x / vp.y;

        if !self.fitted {
            self.state().fit_camera(aspect);
            self.fitted = true;
        }
        if self.fit_selection {
            self.state().fit_camera_to_selection(aspect);
            self.fit_selection = false;
        }

        // The gizmo takes the pointer first: a drag that starts on a
        // handle moves the focused thing, not the camera.
        let gizmo_took = self.gizmo_input(ui, &response, rect, vp);
        // Box selection takes the pointer next (left-drag in BoxSelect, or
        // Ctrl+left-drag in Select).
        let marquee_took = if gizmo_took {
            false
        } else {
            self.marquee_input(ui, &response, rect, vp)
        };

        // Turning, panning and zooming, in the mode the user chose.
        self.navigate(ui, &response, rect, vp, gizmo_took || marquee_took);

        // What the pointer is over: tinted, and named beside the pointer.
        let hover_t = crate::perf::span("vp.hover");
        self.update_hover(&response, rect, vp, gizmo_took || marquee_took);
        // With the Edges tool: the edge under the pointer.
        let over = response
            .hover_pos()
            .map(|p| DVec2::new(f64::from(p.x - rect.min.x), f64::from(p.y - rect.min.y)));
        self.edge_hover(over, vp);
        // While a point is picked: where a click would snap.
        let still = !gizmo_took && !marquee_took && !response.dragged();
        self.snap_hover(over.filter(|_| still), vp);
        self.measure_hover(over.filter(|_| still), vp);
        // While a plate is awaited: what a click there would program.
        self.plate_hover(over.filter(|_| still), vp);
        drop(hover_t);

        // Click actions, using the position relative to the viewport rect.
        if !gizmo_took
            && !marquee_took
            && response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let pixel = DVec2::new(f64::from(pos.x - rect.min.x), f64::from(pos.y - rect.min.y));
            let tool = self.state().tool;
            let mods = ui.input(|i| i.modifiers);
            if self.plate_click(pixel, vp) {
                // Programming a plate took the click.
            } else if self.align_click(pixel, vp) {
                // Picking a frame to align took the click.
            } else if self.measure_click(pixel, vp) {
                // Measuring took the click.
            } else if self.place_click(pixel, vp) {
                // Point-to-point placement took the click.
            } else if self.tool == Tool::Edges {
                self.edge_click(pixel, vp, mods.shift, mods.command);
            } else {
                match tool {
                    ClickTool::Select => self.select_at(pixel, vp, mods.command),
                    ClickTool::PlaceTarget if self.automation.state.cell.is_some() => {
                        self.cell_place_click(pixel, vp);
                    }
                    ClickTool::PlaceTarget => {
                        self.status = match self.state().click_place_target(pixel, vp) {
                            Some(t) => {
                                self.set_focus(Focus::Target(t.id));
                                format_target_status(&t.name, t.point)
                            }
                            None if self.state().snap_mode == SnapMode::CircleCentre
                                && self.state().hit_at(pixel, vp).is_some() =>
                            {
                                tr(Text::StatusNoCircles).to_owned()
                            }
                            None => tr(Text::StatusNoSurface).to_owned(),
                        };
                    }
                }
            }
        }
        // A right-click selects what is under the pointer (unless a multi-
        // selection is already active, so its context menu stays intact).
        if response.secondary_clicked()
            && !self.automation.state.selection.is_multi()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let pixel = DVec2::new(f64::from(pos.x - rect.min.x), f64::from(pos.y - rect.min.y));
            self.menu_pick = Some((pixel, vp));
            self.select_at(pixel, vp, false);
        }
        response.context_menu(|ui| self.viewport_menu(ui));
        // The perf orbit's empty-scene floor measures presenting and pacing,
        // not the scene's per-frame work: that waits for the modes.
        if !self.perf_blank {
            // The scripted pointer's marks, only while a step of it still
            // aims at one (nothing else reads them).
            if self
                .demo_pointer
                .as_ref()
                .is_some_and(context::DemoPointer::reads_marks)
            {
                self.viewport_marks(rect, vp);
            }
            let _t = crate::perf::span("vp.scene_radius");
            self.state().update_scene_radius();
        }
        // Bodies in contact: which ones (the frame tints them and marks the
        // contact).
        self.collision_contacts();
        if !self.renderer_ok {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                tr(Text::RendererMissing),
                egui::FontId::proportional(16.0),
                ui.visuals().error_fg_color,
            );
            // Their labels need no renderer.
            self.collision_labels(ui, rect, vp);
            return;
        }
        // egui redoes a pass when a widget needs a sizing pass (a Grid's
        // first appearance, for one) and drops the first pass's paint
        // callbacks. Building the frame then would hand the renderer's
        // one-time mesh uploads to a callback that never runs, and the
        // meshes would never be drawn.
        if ui.ctx().will_discard() {
            return;
        }
        self.refresh_measures();
        let frame = {
            let _t = crate::perf::span("vp.build_frame");
            self.build_frame(vp)
        };
        // A gradient behind the scene (the renderer draws over it without
        // clearing), as CAD and robot programs show their 3D views.
        if self.settings.gradient() {
            let (top, bottom) = keys::viewport_gradient(self.settings.theme());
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
                SceneCallback { frame },
            ));
        let _overlays = crate::perf::span("vp.overlays");
        self.cell_overlay(ui, rect);
        self.edges_overlay(ui, rect);
        self.measure_overlay(ui, rect, vp);
        self.align_overlay(ui, rect, vp);
        self.plate_overlay(ui, rect, vp);
        self.draw_gizmo(ui, rect, vp);
        self.snap_overlay(ui, rect, vp);
        self.mcp_overlay(ui, rect, vp);
        self.marquee_overlay(ui, rect, vp);
        self.pivot_overlay(ui, rect, vp);
        // Over the scene: the labels of the bodies in contact.
        self.collision_labels(ui, rect, vp);
        self.axis_triad(ui, rect);
        self.tool_hint(ui, rect);
        if self.snap_preview.is_none() && self.marquee.is_none() {
            self.hover_label(ui);
        }
        self.snap_bar(ui, rect);
        self.selection_bar(ui, rect);
    }

    /// The scripted pointer's marks in the 3D view (`rect`; `vp` its size),
    /// timed (the perf check's question A-P8: what makes slow frames slow).
    /// Called only while the scripted pointer still needs one.
    fn viewport_marks(&mut self, rect: egui::Rect, vp: DVec2) {
        let _marks_t = crate::perf::span("vp.marks");
        // The scripted right-click (`--demo-menu context`) aims at the
        // selected part.
        let subject = match self.focus {
            Focus::Object(id) => self
                .automation
                .state
                .station
                .world_bounds(id)
                .and_then(|b| {
                    let c = (b.min.as_dvec3() + b.max.as_dvec3()) * 0.5;
                    self.automation.state.camera.project(c, vp)
                })
                .map(|p| rect.min + egui::vec2(p.x as f32, p.y as f32)),
            _ => None,
        }
        .unwrap_or_else(|| rect.center());
        self.marks.insert(
            context::MARK_SUBJECT,
            egui::Rect::from_center_size(subject, egui::Vec2::splat(2.0)),
        );
        // And the scripted hover (`--demo-menu hover`) at the first part or
        // fixture that is not selected.
        let state = &self.automation.state;
        let other = state
            .station
            .objects()
            .iter()
            .filter(|o| {
                o.display.visible
                    && matches!(o.kind, ObjectKind::Part | ObjectKind::Fixture)
                    && self.focus != Focus::Object(o.id)
            })
            .find_map(|o| {
                let b = state.station.world_bounds(o.id)?;
                let c = (b.min.as_dvec3() + b.max.as_dvec3()) * 0.5;
                state.camera.project(c, vp)
            })
            .map_or_else(
                || rect.center(),
                |p| rect.min + egui::vec2(p.x as f32, p.y as f32),
            );
        self.marks.insert(
            context::MARK_OTHER,
            egui::Rect::from_center_size(other, egui::Vec2::splat(2.0)),
        );
        // The scripted snap hovers (`--demo-menu snap|snaprim`): on the
        // selected part's top face near a corner, and just outside its
        // largest top hole rim.
        if let Focus::Object(id) = self.focus {
            let state = &self.automation.state;
            let at = |p: DVec3| {
                state.camera.project(p, vp).map(|s| {
                    egui::Rect::from_center_size(
                        rect.min + egui::vec2(s.x as f32, s.y as f32),
                        egui::Vec2::splat(2.0),
                    )
                })
            };
            let exact = {
                let _t = crate::perf::span("vp.exact_bounds");
                state.exact_world_bounds(id)
            };
            if let Some((lo, hi)) = exact
                && let Some(r) = at(DVec3::new(
                    hi.x - 0.04 * (hi.x - lo.x),
                    hi.y - 0.06 * (hi.y - lo.y),
                    hi.z,
                ))
            {
                self.marks.insert(context::MARK_NEAR_CORNER, r);
            }
            let rim = state
                .station
                .world_circles()
                .into_iter()
                .filter(|(o, c)| *o == id && c.axis.z.abs() > 0.99)
                .map(|(_, c)| c)
                .max_by(|a, b| {
                    (a.radius, a.centre.z)
                        .partial_cmp(&(b.radius, b.centre.z))
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            if let Some(c) = rim
                && let Some(r) = at(c.centre + DVec3::new(0.7, -0.7, 0.0) * (c.radius + 4.0))
            {
                self.marks.insert(context::MARK_NEAR_RIM, r);
            }
        }
    }

    /// Select what is under a viewport pixel, respecting `selection_filter`.
    /// When `ctrl` is held, toggles the hit item in the multi-selection set.
    fn select_at(&mut self, pixel: DVec2, vp: DVec2, ctrl: bool) {
        use crate::selection::{self, SelectionFilter};
        let filter = self.automation.state.selection_filter;
        if self.pick_in_cell(pixel, vp, ctrl) {
            return;
        }
        if filter.allows_targets()
            && let Some(t) = self.pick_station_target(pixel, vp)
        {
            if ctrl {
                self.automation.state.selection.toggle_target(t);
                self.apply_selection_sync();
                let s = self.automation.state.selection.summary();
                self.status = if s.is_empty() {
                    tr(Text::StatusNothingSelected).to_owned()
                } else {
                    shell::fill(
                        crate::i18n::tw(crate::i18n::WorkText::StatusSelectedMulti),
                        &[&s],
                    )
                };
            } else {
                self.set_focus(Focus::Target(t));
                let name = self.automation.state.subject_name(Subject::Target(t));
                self.status = tr(Text::StatusSelected).replace("{}", &name);
                if self.follow_robot {
                    self.move_robot_to(t, &name);
                }
            }
        } else if self.automation.state.cell.is_none()
            && filter.allows_paths()
            && let Some(mv) = selection::pick_station_move(&self.automation.state, pixel, vp, 6.0)
        {
            if ctrl {
                self.automation.state.selection.toggle_path_move(mv);
            } else {
                self.automation.state.selection.set_single_path_move(mv);
            }
            self.apply_selection_sync();
            let s = self.automation.state.selection.summary();
            self.status = if s.is_empty() {
                tr(Text::StatusNothingSelected).to_owned()
            } else {
                shell::fill(
                    crate::i18n::tw(crate::i18n::WorkText::StatusSelectedMulti),
                    &[&s],
                )
            };
        } else if filter.allows_shapes() {
            let shapes_only = filter == SelectionFilter::Shapes;
            let picked = selection::pick_shape(&self.automation.state, pixel, vp, shapes_only);
            if ctrl {
                if let Some(id) = picked {
                    self.automation.state.selection.toggle_object(id);
                    self.apply_selection_sync();
                    let s = self.automation.state.selection.summary();
                    self.status = if s.is_empty() {
                        tr(Text::StatusNothingSelected).to_owned()
                    } else {
                        shell::fill(
                            crate::i18n::tw(crate::i18n::WorkText::StatusSelectedMulti),
                            &[&s],
                        )
                    };
                }
            } else {
                self.automation.state.selected = picked;
                self.set_focus(picked.map_or(Focus::None, Focus::Object));
                self.status = match picked
                    .and_then(|id| self.state().station.object(id).map(|o| o.name.clone()))
                {
                    Some(name) => tr(Text::StatusSelected).replace("{}", &name),
                    None => tr(Text::StatusNothingSelected).to_owned(),
                };
            }
        } else if !ctrl {
            self.clear_all_selection();
            self.status = tr(Text::StatusNothingSelected).to_owned();
        }
        // With Move/Rotate/Scale on, say why no handles show.
        if self.gizmo_subject().is_some() {
            self.explain_gizmo();
        }
    }

    /// The station target nearest the pointer, within a few pixels.
    fn pick_station_target(&self, pixel: DVec2, size: DVec2) -> Option<TargetId> {
        const PICK_PX: f64 = 9.0;
        let state = &self.automation.state;
        let mut best: Option<(f64, TargetId)> = None;
        for target in state.station.targets() {
            let Some(world) = state.station.target_world_pose(target.id) else {
                continue;
            };
            let Some(p) = state.camera.project(world.translation, size) else {
                continue;
            };
            let d = p.distance(pixel);
            if d <= PICK_PX && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, target.id));
            }
        }
        best.map(|(_, id)| id)
    }

    /// Assemble everything this frame draws from the station and camera.
    fn build_frame(&mut self, viewport_px: DVec2) -> SceneFrame {
        let reset_meshes = std::mem::take(&mut self.reset_meshes);
        // Where the Move window would put things (see-through copies), and
        // the robot in a configuration under the pointer.
        let ghosts = self.move_preview();
        let robot_ghost = self.cell_ui.ghost.or(self.ghost_prev).or(self.demo_ghost);
        // Repeat path's copies before Create copies.
        let pattern_ghost = self
            .work
            .pattern
            .as_ref()
            .map(|(i, p, _)| self.automation.state.pattern_preview(*i, p))
            .unwrap_or_default();
        let mut trace_lines = Vec::new();
        self.push_traces(&mut trace_lines);
        // Measurements: dimension lines (made before state is borrowed).
        let mut measure_lines = Vec::new();
        self.push_measure_lines(
            &self.automation.state.camera,
            viewport_px,
            &mut measure_lines,
        );
        let state = &mut self.automation.state;
        let camera = &state.camera;
        let aspect = viewport_px.x / viewport_px.y;
        let eye = camera.eye();
        let globals = Globals {
            view_proj: camera.view_projection(aspect).as_mat4().to_cols_array_2d(),
            eye: [eye.x as f32, eye.y as f32, eye.z as f32, 0.0],
            light: {
                let l = DVec3::new(0.35, 0.25, 1.0).normalize();
                [l.x as f32, l.y as f32, l.z as f32, 0.0]
            },
            misc: [3.0, viewport_px.x as f32, viewport_px.y as f32, 1.0],
            halo: crate::look::halo_color(),
            pens: crate::look::gpu_pens(),
        };

        let mut lines: Vec<LineVertex> = if self.show_grid {
            geometry::grid_lines(10, 500.0, 2)
        } else {
            Vec::new()
        };
        // How parts' edges are drawn: the pens' widths and colours.
        let edge_w = crate::look::width(Pen::Edge);
        let sel_w = crate::look::width(Pen::Selected);
        let hover_w = crate::look::width(Pen::Hover);
        let edge_role = crate::look::color(Role::Edge);
        let sel_lin = linear(crate::look::color(Role::Selected));
        let hover_lin = linear(crate::look::color(Role::Hover));
        let mut items = Vec::new();
        let mut new_meshes = Vec::new();
        let preview = state.transform_preview();
        let focus = self.focus;
        let hovered = self.hover.as_ref().map(|h| h.what);
        // Bodies in contact (the collision check during playback, the live
        // highlight): a handful at most.
        let contacts = &self.coll.contacts;

        for obj in state.station.objects() {
            let selected =
                state.selected == Some(obj.id) || state.selection.objects.contains(&obj.id);
            let in_contact = contacts.iter().any(|c| c.ids.contains(&Some(obj.id)));
            // Under the pointer (the selection is not also "hovered").
            let hover = !selected && hovered == Some(Focus::Object(obj.id));
            // Edges: the selection outlined bold (a CAD part's real edges,
            // or a small mesh's), the part under the pointer outlined, the
            // edge display modes as the Edge pen says.
            let outlined = obj
                .mesh
                .and_then(|m| state.station.mesh(m))
                .is_some_and(plan::outlined);
            // What this object draws, from the station as it is this frame
            // (hidden, its own or the global display mode, its opacity).
            let draw = plan::object_draw(&state.station, obj.id, selected, hover, outlined);
            if draw == ObjectDraw::Hidden {
                continue;
            }
            let Some(world) = state.station.world_pose(obj.id) else {
                continue;
            };
            if obj.kind == ObjectKind::WorkObject && self.show_frames {
                let pen = if selected { Pen::Selected } else { Pen::Frame };
                geometry::push_triad(&mut lines, world, 150.0, pen);
            }
            let Some(mesh_id) = obj.mesh else { continue };
            let (mode, opacity) = match draw {
                ObjectDraw::Hidden | ObjectDraw::NoGeometry => continue,
                ObjectDraw::BoundingBox { .. } => {
                    if let Some(mesh) = state.station.mesh(mesh_id)
                        && let Some(bounds) = mesh.bounds()
                    {
                        let Rgba([r, g, b, _]) = obj.display.color;
                        let color = if selected {
                            crate::look::color(Role::Selected)
                        } else {
                            [(r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8, 255]
                        };
                        let pen = if selected {
                            Pen::Selected
                        } else {
                            Pen::Envelope
                        };
                        geometry::push_aabb(&mut lines, bounds, world, color, pen);
                    }
                    continue;
                }
                ObjectDraw::Mesh { mode, opacity, .. } => (mode, opacity),
            };
            let Rgba([r, g, b, _]) = obj.display.color;
            // In contact: toward the collision colour first, then the
            // selected and hover tints over it.
            let [r, g, b] = if in_contact {
                crate::look::collision_tint([r, g, b])
            } else {
                [r, g, b]
            };
            // Selected: toward orange; under the pointer: toward light blue.
            let tint = |c: f32, toward: f32, hot: f32| {
                if selected {
                    c * 0.55 + toward * 0.45
                } else if hover {
                    c * 0.7 + hot * 0.3
                } else {
                    c
                }
            };
            let color = [
                tint(r, 1.0, 0.55),
                tint(g, 0.55, 0.8),
                tint(b, 0.1, 1.0),
                opacity,
            ];
            // A scale drag in progress shows the part stretched about its
            // own origin; the mesh is only rebuilt on release.
            let mut affine = world.to_affine();
            if let Some(p) = &preview
                && p.subject == Subject::Object(obj.id)
                && p.scale != DVec3::ONE
            {
                affine *= glam::DAffine3::from_scale(p.scale);
            }
            let own = if edge_role[3] > 0 {
                linear(edge_role)
            } else if mode == DisplayMode::Wireframe {
                [color[0], color[1], color[2], 1.0]
            } else {
                [color[0] * 0.25, color[1] * 0.25, color[2] * 0.25, 1.0]
            };
            let edges = plan::edge_look(mode, selected, hover, outlined).map(|look| match look {
                EdgeLook::Selected => EdgeStyle {
                    color: sel_lin,
                    width: sel_w * 0.75,
                    halo: true,
                },
                EdgeLook::Hovered => EdgeStyle {
                    color: hover_lin,
                    width: hover_w * 0.6,
                    halo: false,
                },
                EdgeLook::Own => EdgeStyle {
                    color: own,
                    width: edge_w,
                    halo: false,
                },
            });
            items.push(DrawItem {
                mesh: mesh_id.0,
                model: glam::DMat4::from(affine).as_mat4().to_cols_array_2d(),
                color,
                mode,
                depth: (world.translation - eye).length(),
                edges,
            });
        }

        // A cross where each pair in contact touches.
        for c in contacts {
            cell::push_cross(
                &mut lines,
                c.point,
                30.0,
                crate::look::color(Role::Collision),
                Pen::Selected,
            );
        }

        // Station targets; focused or multi-selected ones stand out.
        if self.show_targets {
            for target in state.station.targets() {
                if let Some(pose) = state.station.target_world_pose(target.id) {
                    if focus == Focus::Target(target.id)
                        || state.selection.targets.contains(&target.id)
                    {
                        geometry::push_triad(&mut lines, pose, 110.0, Pen::Selected);
                        cell::push_cross(
                            &mut lines,
                            pose.translation,
                            25.0,
                            cell::color_selected(),
                            Pen::Selected,
                        );
                    } else if hovered == Some(Focus::Target(target.id)) {
                        geometry::push_triad(&mut lines, pose, 85.0, Pen::Hover);
                        cell::push_cross(
                            &mut lines,
                            pose.translation,
                            20.0,
                            crate::look::color(Role::Hover),
                            Pen::Hover,
                        );
                    } else {
                        geometry::push_triad(&mut lines, pose, 60.0, Pen::Target);
                    }
                }
            }
        }
        // The station program's path as programmed (an imported cell
        // draws its own below).
        if state.cell.is_none() && self.show_paths {
            push_program_path(state, &mut lines);
        }

        // Optional verified wrist-reach envelope of the robot (computed
        // directly from the robot model's verified OffsetWristParams).
        if self.show_reach_envelope
            && let Some(robot) = &state.robot
        {
            push_reach_envelope(state, robot, &mut lines);
        }

        // Flange triad: where the robot's mounting flange is right now.
        if let Some(robot) = &state.robot
            && let Some(flange) = robot.flange_world(&state.station)
        {
            geometry::push_triad(&mut lines, flange, 120.0, Pen::Frame);
        }

        // An imported cell: work objects, paths and targets (cached), then
        // the move under the program pointer and the tool on the flange.
        let play_t = self.automation.playback.t;
        cell::push_cell_lines(&mut self.cell_ui, state, &mut lines);
        let pointer_t = self.automation.last_sim.as_ref().map(|_| play_t);
        cell::push_cell_live(state, pointer_t, &mut lines);
        // A backup target or work object being dragged: it is patched on
        // release, so until then a ghost shows where it goes, tied to
        // where it was.
        if let Some(p) = &preview
            && matches!(p.subject, Subject::CellTarget(_) | Subject::CellFrame(_))
        {
            let size = if matches!(p.subject, Subject::CellFrame(_)) {
                150.0
            } else {
                90.0
            };
            geometry::push_triad(&mut lines, p.world, size, Pen::Selected);
            cell::push_cross(
                &mut lines,
                p.world.translation,
                25.0,
                cell::color_selected(),
                Pen::Selected,
            );
            let f = |v: DVec3| glam::Vec3::new(v.x as f32, v.y as f32, v.z as f32);
            geometry::push_segment(
                &mut lines,
                f(p.start.translation),
                f(p.world.translation),
                cell::color_selected(),
                Pen::Preview,
            );
        }

        // A whole backup path being dragged: its moves where they go.
        if let Some((routine, delta)) = state.path_drag_delta()
            && let Some(cell) = state.cell.as_ref()
            && let Some(r) = cell.build.routines.get(routine)
        {
            let f = |v: DVec3| {
                let w = delta.transform_point(v);
                glam::Vec3::new(w.x as f32, w.y as f32, w.z as f32)
            };
            let sel = cell::color_selected();
            for m in cell.build.moves.get(r.moves.clone()).unwrap_or_default() {
                for w in m.points.windows(2) {
                    if let [a, b] = w {
                        geometry::push_segment(&mut lines, f(*a), f(*b), sel, Pen::Selected);
                    }
                }
            }
            for t in cell.routine_targets(routine) {
                if let Some(w) = cell.build.targets.get(t).and_then(|x| x.world) {
                    cell::push_cross(
                        &mut lines,
                        delta.transform_point(w.translation),
                        12.0,
                        sel,
                        Pen::Selected,
                    );
                }
            }
        }

        // The tool's trace: the run playing and what is kept of earlier
        // runs, as Preferences ▸ Trace says (made before state was
        // borrowed).
        lines.append(&mut trace_lines);
        lines.append(&mut measure_lines);

        // The Move window's preview: where things go before Apply.
        if !ghosts.is_empty() {
            movewin::push_move_ghosts(state, &ghosts, eye, &mut items, &mut lines);
        }
        if let Some(joints) = &robot_ghost {
            movewin::push_robot_ghost(state, joints, eye, &mut items, &mut lines);
        }
        let ghost = movewin::ghost();
        for copy in &pattern_ghost {
            let f = |v: DVec3| glam::Vec3::new(v.x as f32, v.y as f32, v.z as f32);
            for w in copy.windows(2) {
                if let [a, b] = w {
                    geometry::push_segment(&mut lines, f(*a), f(*b), ghost, Pen::Preview);
                }
            }
            for p in copy {
                cell::push_cross(&mut lines, *p, 10.0, ghost, Pen::Preview);
            }
        }

        // Hand the renderer the meshes it does not hold yet, as shared
        // handles (no vertex is copied here, and no edge list is built:
        // the renderer builds a mesh's edges when it first draws them).
        // `sent_meshes` keeps the per-frame cost at zero once everything is
        // resident; the renderer additionally ignores repeats.
        let mesh_count = state
            .station
            .objects()
            .iter()
            .filter_map(|o| o.mesh)
            .map(|m| m.0 + 1)
            .max()
            .unwrap_or(0);
        for id in 0..mesh_count {
            if self.sent_meshes <= id
                && let Some(mesh) = state.station.mesh_arc(station_model::scene::MeshId(id))
            {
                new_meshes.push((id, mesh));
            }
        }
        self.sent_meshes = self.sent_meshes.max(mesh_count);
        // The perf orbit's empty-scene floor: no part drawn (meshes are
        // still handed over, lines still drawn).
        if self.perf_blank {
            items.clear();
        }

        let mut frame = SceneFrame {
            globals,
            items,
            lines,
            new_meshes,
            reset_meshes,
            frame_no: self.frames,
        };
        frame.sort();
        frame
    }

    // ---- Smoke / screenshot driving ------------------------------------

    fn drive_smoke(&mut self, ctx: &egui::Context) {
        self.frames = self.frames.saturating_add(1);
        match &self.smoke {
            // The test owns the frames: nothing to close or capture. The
            // perf check closes itself (`perfrun`).
            SmokeMode::Off | SmokeMode::Headless | SmokeMode::PerfCheck => {}
            SmokeMode::Smoke => {
                if self.frames >= 2 {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    ctx.request_repaint();
                }
            }
            SmokeMode::Shot(path) => {
                // A window fades in and sizes itself over a fraction of a
                // second, however fast the frames come.
                let settled = (!(self.show_shortcuts
                    || self.show_about
                    || self.show_preferences
                    || self.work.create_target.is_some()
                    || self.work.pattern.is_some()
                    || self.work.export.is_some()
                    || self.work.frame3.is_some()
                    || self.work.new_station.is_some())
                    || ctx.input(|i| i.time) >= WINDOW_SETTLE_S)
                    && self.demo_drag.as_ref().is_none_or(|d| d.done)
                    && self
                        .demo_pointer
                        .as_ref()
                        .is_none_or(|d| d.done(ctx.input(|i| i.time)))
                    && !self.cell_ui.settling()
                    // The assistant: until it waits for the user (at most 30 s).
                    && (!self.assistant_settling() || ctx.input(|i| i.time) > 30.0)
                    // `--api`: after a client's commands (at most 30 s).
                    && (self.api.is_none()
                        || (self.api_served > 0 && ctx.input(|i| i.time) - self.api_last_t > 1.5)
                        || ctx.input(|i| i.time) > 30.0);
                // Timing: enough frames to see the steady ones.
                let frames_first = if crate::perf::on() { 60 } else { 2 };
                if self.frames >= frames_first
                    && settled
                    && self.shot_state.load(Ordering::SeqCst) == SHOT_IDLE
                {
                    let path = path.clone();
                    let flag = Arc::clone(&self.shot_state);
                    self.shot_state.store(SHOT_REQUESTED, Ordering::SeqCst);
                    ctx.request_screenshot(move |image| {
                        let [w, h] = image.resolution();
                        // A write failure surfaces as the marker file
                        // missing; the smoke runner checks for it.
                        let _ = crate::shot::write_png(&path, w, h, image.as_raw());
                        flag.store(SHOT_DONE, Ordering::SeqCst);
                    });
                }
                if self.shot_state.load(Ordering::SeqCst) == SHOT_DONE {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                } else {
                    // The screenshot callback fires during a later present;
                    // keep frames coming until it lands.
                    ctx.request_repaint();
                }
            }
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for file in dropped {
            let path = file.path().to_path_buf();
            // A picture goes to the Assistant, for the next message (it is
            // no part to import).
            if crate::assistant::pictures::is_picture_path(&path) {
                self.assist_attach_file(&path);
                continue;
            }
            // A station or a backup replaces what is open (asking first
            // when it has unsaved work).
            if crate::state::is_backup_path(&path)
                || path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("ostation"))
            {
                self.open_any(&path);
                continue;
            }
            self.import_file(&path);
        }
    }

    /// Import a mesh or exact-CAD file into the station. False when it
    /// failed at once (the status bar says why); a read started in the
    /// background is true and reports when it is done.
    fn import_file(&mut self, path: &std::path::Path) -> bool {
        // Timed from here until the part is drawn (`perf.report`).
        let started = std::time::Instant::now();
        // Read in the background (a large STEP or SAT takes a while);
        // verification runs read it at once, but the perf check reads as
        // the user's import does.
        if matches!(self.smoke, SmokeMode::Off | SmokeMode::PerfCheck) {
            let p = path.to_path_buf();
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into(),
            );
            self.spawn_task(
                tr(Text::TaskImporting).replacen("{}", &name, 1),
                false,
                move |progress| {
                    progress.set_phase(tr(Text::TaskImportingPhase));
                    let (read, reading) = crate::state::read_part_timed(&p);
                    let read_s = started.elapsed().as_secs_f64();
                    Box::new(move |app: &mut OpenStationApp| {
                        let adding = std::time::Instant::now();
                        let result = read.and_then(|r| {
                            app.state()
                                .add_read_part(&p, r, crate::state::ImportAs::Parts)
                        });
                        if let Ok(part) = &result {
                            let add_s = adding.elapsed().as_secs_f64();
                            app.note_import(&p, started, read_s, reading, add_s, part);
                        }
                        let ok = result.is_ok();
                        app.report_import(&p.display().to_string(), result);
                        if ok {
                            app.remember(&p);
                        }
                    })
                },
            );
            return true;
        }
        let (read, reading) = crate::state::read_part_timed(path);
        let read_s = started.elapsed().as_secs_f64();
        let adding = std::time::Instant::now();
        let result = read.and_then(|r| {
            self.state()
                .add_read_part(path, r, crate::state::ImportAs::Parts)
        });
        if let Ok(part) = &result {
            let add_s = adding.elapsed().as_secs_f64();
            self.note_import(path, started, read_s, reading, add_s, part);
        }
        let ok = result.is_ok();
        self.report_import(&path.display().to_string(), result);
        if ok {
            self.remember(path);
        }
        ok
    }

    fn report_import(
        &mut self,
        what: &str,
        result: Result<crate::state::ImportedPart, station_model::import::ImportError>,
    ) {
        match result {
            Ok(part) => {
                self.fitted = false;
                // The new part has the focus (its handles, its properties),
                // and the Browser shows where it went; the parts of an
                // assembly are all selected (the import selected them), so
                // a menu or a command acts on every one.
                if part.ids.len() > 1 {
                    self.apply_selection_sync();
                } else {
                    self.set_focus(Focus::Object(part.id));
                }
                self.browser_tab = BrowserTab::Station;
                self.status = format_imported_status(&part);
            }
            Err(e) => {
                self.status =
                    crate::i18n::fill(tr(Text::StatusImportFailed), &[what, &e.to_string()]);
            }
        }
    }
}

/// Heat color for a speed fraction in `[0, 1]`: blue → cyan → green →
/// yellow → red.
/// A station run's name in the Simulations list.
fn fill_run_label(entry: &str) -> String {
    shell::fill(
        crate::i18n::tw(crate::i18n::WorkText::RunLabelStation),
        &[&entry],
    )
}

fn speed_color(x: f64) -> [u8; 4] {
    const STOPS: [[f64; 3]; 5] = [
        [40.0, 90.0, 255.0],
        [0.0, 220.0, 255.0],
        [60.0, 230.0, 90.0],
        [250.0, 220.0, 40.0],
        [255.0, 60.0, 40.0],
    ];
    let x = if x.is_finite() {
        x.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let pos = x * (STOPS.len() - 1) as f64;
    let i = (pos.floor() as usize).min(STOPS.len() - 2);
    let f = pos - i as f64;
    let (a, b) = (STOPS[i], STOPS[i + 1]);
    let mix = |k: usize| (a[k] + (b[k] - a[k]) * f).round().clamp(0.0, 255.0) as u8;
    [mix(0), mix(1), mix(2), 255]
}

fn format_target_status(name: &str, point: DVec3) -> String {
    // The template has one `{}` and three `{:.3}` slots.
    tr(Text::StatusTargetCreated)
        .replacen("{}", name, 1)
        .replacen("{:.3}", &format!("{:.3}", point.x), 1)
        .replacen("{:.3}", &format!("{:.3}", point.y), 1)
        .replacen("{:.3}", &format!("{:.3}", point.z), 1)
}

fn format_imported_status(part: &crate::state::ImportedPart) -> String {
    let mut s = if part.ids.len() > 1 {
        crate::i18n::fill(
            tr(Text::StatusImportedAssembly),
            &[
                &part.name,
                &part.ids.len().to_string(),
                &part.shapes.to_string(),
                &part.triangles.to_string(),
                &part.circles.to_string(),
            ],
        )
    } else if part.circles > 0 {
        tr(Text::StatusImportedCad)
            .replacen("{}", &part.name, 1)
            .replacen("{}", &part.triangles.to_string(), 1)
            .replacen("{}", &part.circles.to_string(), 1)
    } else {
        tr(Text::StatusImported)
            .replacen("{}", &part.name, 1)
            .replacen("{}", &part.triangles.to_string(), 1)
    };
    if !part.notes.is_empty() {
        s.push_str(&tr(Text::StatusImportNotes).replacen("{}", &part.notes.join("; "), 1));
    }
    s
}

fn format_flange_status(p: DVec3) -> String {
    tr(Text::JogFlange)
        .replacen("{:.1}", &format!("{:.1}", p.x), 1)
        .replacen("{:.1}", &format!("{:.1}", p.y), 1)
        .replacen("{:.1}", &format!("{:.1}", p.z), 1)
}

/// Build diagnostics, colored by severity.
fn show_diagnostics(ui: &mut egui::Ui, diags: &[rapid_core::diag::Diagnostic], salt: &str) {
    let title = tr(Text::ProgramDiagnostics).replacen("{}", &diags.len().to_string(), 1);
    egui::CollapsingHeader::new(title)
        .id_salt((salt, "h"))
        .default_open(true)
        .show(ui, |ui| {
            for d in diags {
                let color = match d.severity {
                    Severity::Error => ui.visuals().error_fg_color,
                    Severity::Warning => ui.visuals().warn_fg_color,
                };
                ui.colored_label(color, format!("{}: {}", d.severity, d.message));
            }
        });
}

/// A fingerprint of a pose's exact bits: editor fields reload when the
/// pose changes by any other way (FNV-1a over the seven components).
fn pose_key(p: Pose) -> u64 {
    let q = p.rotation;
    let t = p.translation;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for v in [t.x, t.y, t.z, q.x, q.y, q.z, q.w] {
        h ^= v.to_bits();
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The station program's path as programmed, from the robot's flange to
/// each row's target: MoveJ grey, MoveL cyan, MoveC violet along the arc
/// the executor runs (yellow when selected). Uses the exact polylines that
/// 3D click- and box-picking test against.
fn push_program_path(state: &AppState, out: &mut Vec<LineVertex>) {
    for mv in crate::selection::station_move_polylines(state) {
        let selected = state.selection.path_moves.contains(&(mv.path, mv.row))
            || state.selection.paths.contains(&mv.path);
        let (color, pen) = if selected {
            (cell::color_selected(), Pen::Selected)
        } else {
            let role = match mv.kind {
                MoveKind::Joint => Role::Joint,
                MoveKind::Linear => Role::Linear,
                MoveKind::Circular { .. } => Role::Circular,
            };
            (crate::look::color(role), Pen::Path)
        };
        for w in mv.points.windows(2) {
            if let [a, b] = w {
                geometry::push_segment(out, a.as_vec3(), b.as_vec3(), color, pen);
            }
        }
    }
}

/// An sRGB colour as the renderer's linear colour.
fn linear(c: [u8; 4]) -> [f32; 4] {
    let [r, g, b] = plan::linear_from_srgb([c[0], c[1], c[2]]);
    [r, g, b, f32::from(c[3]) / 255.0]
}

/// Draw the robot's verified maximum wrist reach envelope as three subtle
/// wireframe circles (horizontal at shoulder height, vertical XZ, vertical YZ),
/// computed directly from `OffsetWristParams` (no invented dimensions).
fn push_reach_envelope(
    state: &AppState,
    robot: &crate::robot::RobotInstance,
    out: &mut Vec<LineVertex>,
) {
    let kine::model::Family::OffsetSphericalWrist(p) = robot.model.family else {
        return;
    };
    let base = state
        .station
        .world_pose(robot.base)
        .unwrap_or(Pose::IDENTITY);
    let reach = p.a1 + p.a2 + p.l2();
    let centre = DVec3::new(0.0, 0.0, p.d1);
    const SEGMENTS: u32 = 72;
    let [r, g, b, _] = crate::look::color(Role::Envelope);
    let color = [r, g, b, 160];
    let ring = |out: &mut Vec<LineVertex>, u: DVec3, v: DVec3| {
        for k in 0..SEGMENTS {
            let a0 = std::f64::consts::TAU * f64::from(k) / f64::from(SEGMENTS);
            let a1 = std::f64::consts::TAU * f64::from(k + 1) / f64::from(SEGMENTS);
            let p0 = base.transform_point(centre + (u * a0.cos() + v * a0.sin()) * reach);
            let p1 = base.transform_point(centre + (u * a1.cos() + v * a1.sin()) * reach);
            geometry::push_segment(out, p0.as_vec3(), p1.as_vec3(), color, Pen::Envelope);
        }
    };
    ring(out, DVec3::X, DVec3::Y);
    ring(out, DVec3::X, DVec3::Z);
    ring(out, DVec3::Y, DVec3::Z);
}

/// The generated RAPID module text, read-only.
fn show_source(ui: &mut egui::Ui, source: &str, salt: &str) {
    egui::CollapsingHeader::new(tr(Text::ProgramSource))
        .id_salt((salt, "h"))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt((salt, "s"))
                .max_height(200.0)
                .min_scrolled_height(200.0)
                .show(ui, |ui| {
                    for line in source.lines() {
                        ui.monospace(line);
                    }
                });
        });
}

impl eframe::App for OpenStationApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        keys::viewport_background(self.settings.theme())
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // Verification runs leave the user's clipboard alone.
        if self.smoke == SmokeMode::Off {
            clip::bridge_paste(raw_input);
        }
        self.demo_drag_events(raw_input);
        self.demo_pointer_events(raw_input);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.crash_test {
            crate::diag::crash::crash_test("--crash-test, the first frame");
        }
        // First: the perf check's clock (a load drawn by now, the orbit's
        // frame interval), before this frame does any work.
        self.perf_tick(&ctx, frame);
        // Filled again as the panels lay themselves out.
        self.marks.clear();
        self.tree_rows_prev = std::mem::take(&mut self.tree_rows);
        // The preview robot: set again this frame by whatever is under the
        // pointer (a panel in another OS window draws after the 3D view, so
        // last frame's stays one frame more).
        self.ghost_prev = self.cell_ui.ghost.take();
        if self.ghost_prev.is_some() {
            ctx.request_repaint();
        }
        self.egui = ctx.clone();
        // How lines look this frame (Preferences, View > Lines, view.lines).
        crate::look::sync(
            self.strokes_now(),
            self.settings.theme() == crate::settings::Theme::Light,
        );
        let frame_start = std::time::Instant::now();
        {
            let _t = crate::perf::span("input+jobs");
            // First: a display drag that ended last frame becomes its
            // command before anything else changes the station.
            self.settle_display_drag(&ctx);
            self.handle_drops(&ctx);
            self.serve_api();
            self.serve_mcp();
            self.assistant_tick();
            self.poll_cell_job(&ctx);
            self.poll_tasks(&ctx);
            self.tick_playback(&ctx);
            self.collision_tick(&ctx);
            // Before the shortcuts: Esc while renaming in place ends only that.
            self.inline_rename_tick(&ctx);
            self.handle_shortcuts(&ctx);
            self.clipboard_keys(&ctx);
            self.track_focus(&ctx);
            self.guard_frame(&ctx);
        }

        {
            let _t = crate::perf::span("menu+ribbon");
            egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
            egui::Panel::top("ribbon")
                .frame(
                    egui::Frame::new()
                        .fill(ui.visuals().window_fill)
                        .inner_margin(egui::Margin::symmetric(8, 4)),
                )
                .show(ui, |ui| self.ribbon_body(ui));
        }
        let code_mode = self.ribbon == ribbon::RibbonTab::Code;
        {
            let _t = crate::perf::span("status+console");
            egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
            if self.console.open {
                egui::Panel::bottom("console")
                    .resizable(false)
                    .show(ui, |ui| self.console_panel(ui));
            }
        }
        {
            let _t = crate::perf::span("panels");
            self.render_dock_layout(ui, code_mode);
        }
        if code_mode {
            let _t = crate::perf::span("code");
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(ui.visuals().extreme_bg_color)
                        .inner_margin(egui::Margin::same(8)),
                )
                .show(ui, |ui| self.code_editor(ui));
        } else {
            let _t = crate::perf::span("viewport");
            egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));
        }
        {
            let _t = crate::perf::span("windows");
            self.render_undocked_windows(&ctx);
            self.log_status(&ctx);
            self.windows(&ctx);
            self.collision_matrix_window(&ctx);
            self.new_station_window(&ctx);
            self.programming_windows(&ctx);
            self.duplicate_window(&ctx);
            self.delete_window(&ctx);
            self.paste_window(&ctx);
            self.rename_window(&ctx);
            self.move_window(&ctx);
            self.measure_window(&ctx);
            self.plate_window(&ctx);
            self.sync_ask_window(&ctx);
            self.guard_windows(&ctx);
            self.crash_windows(&ctx);
            self.mcp_cards(&ctx);
        }
        self.mcp_capture_tick(&ctx);
        if self.smoke == SmokeMode::Off {
            clip::forward_copies(&ctx);
        }

        self.drive_smoke(&ctx);
        let took = frame_start.elapsed();
        self.last_ui_ms = took.as_secs_f32() * 1000.0;
        crate::perf::frame_end(self.frames, took);
    }
}
