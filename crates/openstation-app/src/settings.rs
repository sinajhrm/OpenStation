//! The user's preferences, kept between runs: the theme, the accent
//! colour, the size of the interface and the keyboard shortcuts they
//! changed.
//!
//! A plain text file of `name = value` lines next to the recent-files list
//! ([`default_store`]). Lines it does not understand are skipped, so a
//! file from a newer build still loads; a missing or unreadable file is
//! the defaults, and a failed save leaves the settings in memory — the
//! preferences must never stop the app. Verification runs keep them in
//! memory only ([`Settings::in_memory`]).
//!
//! Shortcuts are stored by command id as text (`Ctrl+Shift+Z`); what the
//! ids and the keys mean is the UI's business (`ui::keys`).

use std::collections::BTreeMap;
use std::path::PathBuf;

/// What an AI client (an MCP client, later the assistant) may do without
/// asking (M8, ADR-013). In every mode files outside the work folder,
/// running code it just wrote and anything on a real controller ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PermissionMode {
    /// Reads and proposes: nothing changes.
    Plan,
    /// Reads freely; every change waits for the user (the default).
    #[default]
    Ask,
    /// Changes go straight in, one undo step each.
    Auto,
}

impl PermissionMode {
    /// Every mode, in menu order.
    pub const ALL: [Self; 3] = [Self::Plan, Self::Ask, Self::Auto];

    /// The name in the settings file and in commands.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Ask => "ask",
            Self::Auto => "auto",
        }
    }

    /// The mode of a name.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|m| m.id().eq_ignore_ascii_case(id.trim()))
    }
}

/// The look of the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Theme {
    /// Dark panels (the default).
    #[default]
    Dark,
    /// Light panels.
    Light,
    /// Black panels, white text and strong outlines.
    HighContrast,
}

impl Theme {
    /// Every theme, in menu order.
    pub const ALL: [Self; 3] = [Self::Dark, Self::Light, Self::HighContrast];

    /// The name in the settings file.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::HighContrast => "contrast",
        }
    }

    /// From its name in the settings file.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == id)
    }

    /// The theme after this one (View ▸ Theme cycles).
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::HighContrast,
            Self::HighContrast => Self::Dark,
        }
    }
}

/// The colour of selections, links and the active tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Accent {
    /// Blue (the default).
    #[default]
    Blue,
    /// Teal.
    Teal,
    /// Green.
    Green,
    /// Amber.
    Amber,
    /// Red.
    Red,
    /// Violet.
    Violet,
}

impl Accent {
    /// Every accent, in menu order.
    pub const ALL: [Self; 6] = [
        Self::Blue,
        Self::Teal,
        Self::Green,
        Self::Amber,
        Self::Red,
        Self::Violet,
    ];

    /// The name in the settings file.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Blue => "blue",
            Self::Teal => "teal",
            Self::Green => "green",
            Self::Amber => "amber",
            Self::Red => "red",
            Self::Violet => "violet",
        }
    }

    /// From its name in the settings file.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }

    /// The colour, sRGB.
    #[must_use]
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Blue => [56, 132, 230],
            Self::Teal => [22, 160, 160],
            Self::Green => [56, 160, 84],
            Self::Amber => [214, 140, 24],
            Self::Red => [214, 76, 70],
            Self::Violet => [140, 104, 226],
        }
    }
}

/// Smallest and largest interface scale.
pub const SCALE_RANGE: (f32, f32) = (0.8, 1.6);

/// What the 3D view keeps of where the robot's tool went (its TCP trace).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TraceMode {
    /// The last run's whole path stays: the part travelled bright, the rest
    /// dimmed (until the next run, or Clear trace).
    #[default]
    Stay,
    /// Only the last seconds behind the tool, fading out.
    Fade,
    /// Where the tool went stays, over run after run, until Clear trace.
    UntilCleared,
}

impl TraceMode {
    /// Every mode, in the order offered.
    pub const ALL: [Self; 3] = [Self::Stay, Self::Fade, Self::UntilCleared];

    /// The settings file's word.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Stay => "stay",
            Self::Fade => "fade",
            Self::UntilCleared => "until_cleared",
        }
    }

    /// The mode a settings-file word names.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.id() == id)
    }
}

/// Which mouse buttons (and keys) turn, pan and zoom the 3D view. The
/// wheel zooms in every mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NavMode {
    /// Left button turns, right or middle button pans (Shift+left pans).
    #[default]
    Standard,
    /// Middle button turns, Ctrl+middle pans, Shift+middle zooms; the left
    /// button selects (SolidWorks' middle-button scheme).
    CadMiddle,
    /// Ctrl+Shift+left turns, Ctrl+left pans, Ctrl+right zooms, middle
    /// pans; the left button alone selects.
    CtrlLeft,
    /// Middle button turns, Shift+middle pans, Ctrl+middle zooms.
    MiddleShift,
    /// Alt+left turns, Alt+middle pans, Alt+right zooms.
    AltButtons,
}

impl NavMode {
    /// Every mode, in the order offered.
    pub const ALL: [Self; 5] = [
        Self::Standard,
        Self::CadMiddle,
        Self::CtrlLeft,
        Self::MiddleShift,
        Self::AltButtons,
    ];

    /// The settings file's (and the engine's) word.
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::CadMiddle => "cad",
            Self::CtrlLeft => "ctrl",
            Self::MiddleShift => "middle",
            Self::AltButtons => "alt",
        }
    }

    /// The mode a word names.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.id() == id)
    }
}

/// Shortest and longest fading trace (seconds of the run).
pub const TRACE_FADE_RANGE: (f64, f64) = (0.2, 120.0);

fn clamp_fade(s: f64) -> f64 {
    if s.is_finite() {
        s.clamp(TRACE_FADE_RANGE.0, TRACE_FADE_RANGE.1)
    } else {
        3.0
    }
}

/// The preferences and where they are kept (`None`: memory only).
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    theme: Theme,
    accent: Accent,
    scale: f32,
    /// The 3D view's background: a gradient (the default) or one colour.
    gradient: bool,
    /// What stays of the tool's trace.
    trace: TraceMode,
    /// How long a fading trace is (seconds of the run).
    trace_fade_s: f64,
    /// Changed shortcuts: command id → keys as text; empty text means the
    /// command has no shortcut.
    keys: BTreeMap<String, String>,
    /// Mouse buttons for turning, panning and zooming the 3D view.
    nav: NavMode,
    /// Turn about the point under the pointer (else the view's centre).
    orbit_at_pointer: bool,
    /// Zoom toward the pointer (else the view's centre).
    zoom_at_pointer: bool,
    /// The wheel zooms the other way.
    invert_zoom: bool,
    /// Other programs on this computer may drive the window (`server`).
    api_server: bool,
    /// The port the API listens on.
    api_port: u16,
    /// AI applications on this computer may connect over MCP (M8).
    mcp_server: bool,
    /// "Use the assistant": the network is used for the assistant (its
    /// providers, sign-ins, credential commands) only while this is on.
    /// Off by default; see [`Settings::load`] for users who already had
    /// providers set up.
    ai_enabled: bool,
    /// What AI clients may do without asking.
    ai_mode: PermissionMode,
    /// The assistant's providers, default and budget (`ai.json` beside
    /// this file; in memory for verification runs).
    pub ai: crate::assistant::AiSettings,
    /// How lines look in the 3D view (widths, colours, hidden parts).
    strokes: crate::look::Strokes,
    /// Measuring: units and decimals.
    measure_units: crate::measure::Units,
    /// How much the log keeps (`log.level`; `OPENSTATION_LOG` overrides it
    /// for one run).
    log_level: log::LevelFilter,
    /// The live collision highlight: bodies in contact are tinted while
    /// the robot is jogged and while a run plays (`collision.live`). Off by
    /// default; a file without the line loads off.
    collision_live: bool,
    store: Option<PathBuf>,
    // ---- The Developer section and extensions (M8-4a1).
    /// The Developer switch: extensions may run, and their Python may be
    /// set up (by Install or Update only, decision D7). Off by default.
    dev_enabled: bool,
    /// What a run of an extension the user starts may change without
    /// asking.
    ext_mode: PermissionMode,
    /// "Use another Python": the interpreter extensions start with.
    python_path: Option<PathBuf>,
    /// The command that opens an extension's file (empty: the default).
    editor: String,
    /// The extensions switched off, by name.
    ext_disabled: Vec<String>,
    /// Folders and environment in place of the user's for this run
    /// (tests); never saved.
    ext_sandbox: Option<crate::ext::Sandbox>,
    // ---- The first run (REL-a5).
    /// The welcome card shows when the window starts (`welcome show=`). On
    /// by default; it goes off after the first run of the sample or when
    /// the user unticks "Show this at start".
    welcome: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            accent: Accent::default(),
            scale: 1.0,
            gradient: true,
            trace: TraceMode::default(),
            trace_fade_s: 3.0,
            keys: BTreeMap::new(),
            nav: NavMode::default(),
            orbit_at_pointer: true,
            zoom_at_pointer: true,
            invert_zoom: false,
            api_server: false,
            api_port: crate::server::DEFAULT_PORT,
            mcp_server: false,
            ai_enabled: false,
            ai_mode: PermissionMode::Ask,
            ai: crate::assistant::AiSettings::in_memory(),
            strokes: crate::look::Strokes::default(),
            measure_units: crate::measure::Units::default(),
            log_level: log::LevelFilter::Info,
            collision_live: false,
            store: None,
            dev_enabled: false,
            ext_mode: PermissionMode::Ask,
            python_path: None,
            editor: String::new(),
            ext_disabled: Vec::new(),
            ext_sandbox: None,
            welcome: true,
        }
    }
}

/// The settings file: `settings.txt` in the folder of the recent-files
/// list ([`crate::recent::default_store`]). `None` when the environment
/// names no such folder.
#[must_use]
pub fn default_store() -> Option<PathBuf> {
    crate::recent::default_store().map(|p| p.with_file_name("settings.txt"))
}

fn clamp_scale(scale: f32) -> f32 {
    if scale.is_finite() {
        scale.clamp(SCALE_RANGE.0, SCALE_RANGE.1)
    } else {
        1.0
    }
}

impl Settings {
    /// Defaults kept in memory only (verification runs, tests).
    #[must_use]
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// The settings stored at `store` (defaults where the file is missing,
    /// unreadable or says nothing); later changes are saved there.
    ///
    /// A file without an `ai_enabled` line, beside an `ai.json` with at
    /// least one provider, loads with the assistant on: whoever set up a
    /// provider before the switch existed keeps using it (decision D6).
    /// Without a provider it loads off. Either way the decision is written
    /// into the file at once (when the file could be read, or is not there
    /// yet), so a provider added later while the switch is off does not
    /// turn it on at the next start.
    #[must_use]
    pub fn load(store: PathBuf) -> Self {
        let read = std::fs::read_to_string(&store);
        let writable = match &read {
            Ok(_) => true,
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        };
        let (mut out, ai_line) = read
            .map(|text| Self::parse_lines(&text))
            .unwrap_or_default();
        out.ai =
            crate::assistant::AiSettings::load(store.parent().map(std::path::Path::to_path_buf));
        out.store = Some(store);
        if !ai_line {
            out.ai_enabled = !out.ai.providers.is_empty();
            if writable {
                // A failed write leaves the settings in memory; the next
                // start decides again.
                let _ = out.save();
            }
        }
        out
    }

    /// Read `name = value` lines; anything else is skipped.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        Self::parse_lines(text).0
    }

    /// [`Settings::parse`], and whether the text has an `ai_enabled` line.
    fn parse_lines(text: &str) -> (Self, bool) {
        let mut out = Self::default();
        let mut ai_line = false;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let (name, value) = (name.trim(), value.trim());
            match name {
                "theme" => {
                    if let Some(t) = Theme::from_id(value) {
                        out.theme = t;
                    }
                }
                "accent" => {
                    if let Some(a) = Accent::from_id(value) {
                        out.accent = a;
                    }
                }
                "scale" => {
                    if let Ok(s) = value.parse::<f32>() {
                        out.scale = clamp_scale(s);
                    }
                }
                "background" => match value {
                    "gradient" => out.gradient = true,
                    "plain" => out.gradient = false,
                    _ => {}
                },
                "trace" => {
                    if let Some(m) = TraceMode::from_id(value) {
                        out.trace = m;
                    }
                }
                "api_server" => out.api_server = value == "on",
                "mcp_server" => out.mcp_server = value == "on",
                "ai_enabled" => {
                    ai_line = true;
                    out.ai_enabled = value == "on";
                }
                "ai_mode" => {
                    if let Some(m) = PermissionMode::from_id(value) {
                        out.ai_mode = m;
                    }
                }
                "navigation" => {
                    if let Some(m) = NavMode::from_id(value) {
                        out.nav = m;
                    }
                }
                "orbit_about" => out.orbit_at_pointer = value != "centre",
                "zoom_toward" => out.zoom_at_pointer = value != "centre",
                "invert_zoom" => out.invert_zoom = value == "on",
                "api_port" => {
                    if let Ok(p) = value.parse::<u16>()
                        && p >= 1024
                    {
                        out.api_port = p;
                    }
                }
                "trace_fade_s" => {
                    if let Ok(s) = value.parse::<f64>() {
                        out.trace_fade_s = clamp_fade(s);
                    }
                }
                // The Developer section and extensions (M8-4a1).
                "dev_enabled" => out.dev_enabled = value == "on",
                "ext_mode" => {
                    if let Some(m) = PermissionMode::from_id(value) {
                        out.ext_mode = m;
                    }
                }
                "python_path" => {
                    out.python_path = (!value.is_empty()).then(|| PathBuf::from(value));
                }
                "editor" => value.clone_into(&mut out.editor),
                "ext_disabled" => {
                    out.ext_disabled = value
                        .split(',')
                        .map(str::trim)
                        .filter(|n| crate::ext::source::extension_name(n).is_ok())
                        .map(str::to_owned)
                        .collect();
                }
                "log_level" => {
                    if let Some(l) = crate::diag::log::level_from(value) {
                        out.log_level = l;
                    }
                }
                "collision_live" => out.collision_live = value == "on",
                // The first run (REL-a5): anything but `off` keeps it on.
                "welcome" => out.welcome = value != "off",
                _ if out.strokes.read_line(name, value) => {}
                _ if out.measure_units.read_line(name, value) => {}
                _ => {
                    if let Some(id) = name.strip_prefix("key.")
                        && !id.is_empty()
                        && id
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
                    {
                        out.keys.insert(id.to_owned(), value.to_owned());
                    }
                }
            }
        }
        (out, ai_line)
    }

    /// The file's text for these settings.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut text = String::from("# OpenStation preferences\n");
        text.push_str(&format!("theme = {}\n", self.theme.id()));
        text.push_str(&format!("accent = {}\n", self.accent.id()));
        text.push_str(&format!("scale = {}\n", self.scale));
        let background = if self.gradient { "gradient" } else { "plain" };
        text.push_str(&format!("background = {background}\n"));
        text.push_str(&format!("trace = {}\n", self.trace.id()));
        text.push_str(&format!("trace_fade_s = {}\n", self.trace_fade_s));
        text.push_str(&format!("navigation = {}\n", self.nav.id()));
        let at = |b: bool| if b { "pointer" } else { "centre" };
        text.push_str(&format!("orbit_about = {}\n", at(self.orbit_at_pointer)));
        text.push_str(&format!("zoom_toward = {}\n", at(self.zoom_at_pointer)));
        let inv = if self.invert_zoom { "on" } else { "off" };
        text.push_str(&format!("invert_zoom = {inv}\n"));
        let api = if self.api_server { "on" } else { "off" };
        text.push_str(&format!("api_server = {api}\n"));
        text.push_str(&format!("api_port = {}\n", self.api_port));
        let mcp = if self.mcp_server { "on" } else { "off" };
        text.push_str(&format!("mcp_server = {mcp}\n"));
        let assistant = if self.ai_enabled { "on" } else { "off" };
        text.push_str(&format!("ai_enabled = {assistant}\n"));
        text.push_str(&format!("ai_mode = {}\n", self.ai_mode.id()));
        text.push_str(&format!(
            "log_level = {}\n",
            crate::diag::log::level_word(self.log_level)
        ));
        text.push_str(&self.strokes.to_lines());
        text.push_str(&self.measure_units.to_lines());
        // The Developer section and extensions (M8-4a1).
        let dev = if self.dev_enabled { "on" } else { "off" };
        text.push_str(&format!("dev_enabled = {dev}\n"));
        text.push_str(&format!("ext_mode = {}\n", self.ext_mode.id()));
        if let Some(p) = &self.python_path {
            text.push_str(&format!("python_path = {}\n", p.display()));
        }
        if !self.editor.is_empty() {
            text.push_str(&format!("editor = {}\n", self.editor));
        }
        if !self.ext_disabled.is_empty() {
            text.push_str(&format!("ext_disabled = {}\n", self.ext_disabled.join(",")));
        }
        let live = if self.collision_live { "on" } else { "off" };
        text.push_str(&format!("collision_live = {live}\n"));
        // The first run (REL-a5).
        let welcome = if self.welcome { "on" } else { "off" };
        text.push_str(&format!("welcome = {welcome}\n"));
        for (id, keys) in &self.keys {
            text.push_str(&format!("key.{id} = {keys}\n"));
        }
        text
    }

    /// The theme.
    #[must_use]
    pub fn theme(&self) -> Theme {
        self.theme
    }

    /// The accent colour.
    #[must_use]
    pub fn accent(&self) -> Accent {
        self.accent
    }

    /// The interface scale (1 = the system's size).
    #[must_use]
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Whether the 3D view's background is a gradient.
    #[must_use]
    pub fn gradient(&self) -> bool {
        self.gradient
    }

    /// A gradient behind the 3D view, or one colour.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_gradient(&mut self, on: bool) -> Result<(), String> {
        self.gradient = on;
        self.save()
    }

    /// The mouse buttons of the 3D view.
    #[must_use]
    pub fn nav(&self) -> NavMode {
        self.nav
    }

    /// Turning about the point under the pointer.
    #[must_use]
    pub fn orbit_at_pointer(&self) -> bool {
        self.orbit_at_pointer
    }

    /// Zooming toward the pointer.
    #[must_use]
    pub fn zoom_at_pointer(&self) -> bool {
        self.zoom_at_pointer
    }

    /// The wheel zooms the other way.
    #[must_use]
    pub fn invert_zoom(&self) -> bool {
        self.invert_zoom
    }

    /// How the 3D view is turned, panned and zoomed (all at once).
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_navigation(
        &mut self,
        nav: NavMode,
        orbit_at_pointer: bool,
        zoom_at_pointer: bool,
        invert_zoom: bool,
    ) -> Result<(), String> {
        self.nav = nav;
        self.orbit_at_pointer = orbit_at_pointer;
        self.zoom_at_pointer = zoom_at_pointer;
        self.invert_zoom = invert_zoom;
        self.save()
    }

    /// Whether other programs on this computer may drive the window.
    #[must_use]
    pub fn api_server(&self) -> bool {
        self.api_server
    }

    /// The port the local API listens on.
    #[must_use]
    pub fn api_port(&self) -> u16 {
        self.api_port
    }

    /// Let other programs on this computer drive the window, or not.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_api_server(&mut self, on: bool) -> Result<(), String> {
        self.api_server = on;
        self.save()
    }

    /// The local API's port (1024 or above).
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_api_port(&mut self, port: u16) -> Result<(), String> {
        self.api_port = port.max(1024);
        self.save()
    }

    /// Whether AI applications may connect over MCP.
    #[must_use]
    pub fn mcp_server(&self) -> bool {
        self.mcp_server
    }

    /// Let AI applications on this computer connect over MCP, or not (it
    /// shares the local API's port and key).
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_mcp_server(&mut self, on: bool) -> Result<(), String> {
        self.mcp_server = on;
        self.save()
    }

    /// "Use the assistant": whether the assistant may use the network.
    #[must_use]
    pub fn ai_enabled(&self) -> bool {
        self.ai_enabled
    }

    /// Switch the assistant on or off. The caller passes
    /// [`Settings::net_policy`] to the network guard afterwards
    /// (`netguard::set_policy`).
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_ai_enabled(&mut self, on: bool) -> Result<(), String> {
        self.ai_enabled = on;
        self.save()
    }

    /// The network guard's switches as these settings set them: the one
    /// mapping every entry point uses (the window, `--script`/`--exec`,
    /// `--serve`, `--mcp`).
    #[must_use]
    pub fn net_policy(&self) -> netguard::Policy {
        netguard::Policy {
            assistant: self.ai_enabled,
            mcp: self.mcp_server,
            local_api: self.api_server,
            extensions: self.dev_enabled,
            ..netguard::Policy::default()
        }
    }

    /// What AI clients may do without asking.
    #[must_use]
    pub fn ai_mode(&self) -> PermissionMode {
        self.ai_mode
    }

    /// Choose what AI clients may do without asking.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_ai_mode(&mut self, mode: PermissionMode) -> Result<(), String> {
        self.ai_mode = mode;
        self.save()
    }

    /// How much the log keeps.
    #[must_use]
    pub fn log_level(&self) -> log::LevelFilter {
        self.log_level
    }

    /// Choose how much the log keeps (the caller also sets the live
    /// detail: `crate::diag::log::set_level`).
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_log_level(&mut self, level: log::LevelFilter) -> Result<(), String> {
        let before = self.log_level;
        self.log_level = level;
        // Not saved: the preference stays as it was (`log.level` changes
        // nothing then).
        self.save().inspect_err(|_| self.log_level = before)
    }

    /// How lines look in the 3D view.
    #[must_use]
    pub fn strokes(&self) -> &crate::look::Strokes {
        &self.strokes
    }

    /// Choose how lines look in the 3D view.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_strokes(&mut self, strokes: crate::look::Strokes) -> Result<(), String> {
        self.strokes = strokes;
        self.save()
    }

    /// The units measurements are shown in.
    #[must_use]
    pub fn measure_units(&self) -> crate::measure::Units {
        self.measure_units
    }

    /// Choose the units measurements are shown in.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_measure_units(&mut self, units: crate::measure::Units) -> Result<(), String> {
        if self.measure_units == units {
            return Ok(());
        }
        self.measure_units = units;
        self.save()
    }

    /// Whether the live collision highlight is on.
    #[must_use]
    pub fn collision_live(&self) -> bool {
        self.collision_live
    }

    /// Switch the live collision highlight on or off.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_collision_live(&mut self, on: bool) -> Result<(), String> {
        self.collision_live = on;
        self.save()
    }

    /// What stays of the tool's trace.
    #[must_use]
    pub fn trace(&self) -> TraceMode {
        self.trace
    }

    /// How long a fading trace is (seconds of the run).
    #[must_use]
    pub fn trace_fade_s(&self) -> f64 {
        self.trace_fade_s
    }

    /// Choose what stays of the tool's trace.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_trace(&mut self, mode: TraceMode) -> Result<(), String> {
        self.trace = mode;
        self.save()
    }

    /// How long a fading trace is (clamped to [`TRACE_FADE_RANGE`]).
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_trace_fade_s(&mut self, s: f64) -> Result<(), String> {
        self.trace_fade_s = clamp_fade(s);
        self.save()
    }

    /// The shortcuts the user changed: command id → keys as text (empty:
    /// no shortcut).
    #[must_use]
    pub fn keys(&self) -> &BTreeMap<String, String> {
        &self.keys
    }

    /// Choose the theme.
    ///
    /// # Errors
    /// Why the settings could not be saved; they are kept in memory.
    pub fn set_theme(&mut self, theme: Theme) -> Result<(), String> {
        self.theme = theme;
        self.save()
    }

    /// Choose the accent colour.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_accent(&mut self, accent: Accent) -> Result<(), String> {
        self.accent = accent;
        self.save()
    }

    /// Choose the interface scale (clamped to [`SCALE_RANGE`]).
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_scale(&mut self, scale: f32) -> Result<(), String> {
        self.scale = clamp_scale(scale);
        self.save()
    }

    /// Give a command other keys (`Some("")`: none), or its default back
    /// (`None`).
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_key(&mut self, id: &str, keys: Option<&str>) -> Result<(), String> {
        match keys {
            Some(k) => {
                self.keys.insert(id.to_owned(), k.trim().to_owned());
            }
            None => {
                self.keys.remove(id);
            }
        }
        self.save()
    }

    /// Every shortcut back to its default.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn reset_keys(&mut self) -> Result<(), String> {
        self.keys.clear();
        self.save()
    }

    fn save(&self) -> Result<(), String> {
        let Some(store) = &self.store else {
            return Ok(());
        };
        if let Some(dir) = store.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        // Write beside it, then replace: a crash never leaves half a file.
        let tmp = store.with_extension("txt.tmp");
        std::fs::write(&tmp, self.to_text()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, store).map_err(|e| format!("{}: {e}", store.display()))
    }
}

/// The Developer section and extensions (M8-4a1).
impl Settings {
    /// The Developer switch: whether extensions may run and their Python
    /// may be set up.
    #[must_use]
    pub fn dev_enabled(&self) -> bool {
        self.dev_enabled
    }

    /// Switch the Developer section on or off. The caller passes
    /// [`Settings::net_policy`] to the network guard afterwards.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_dev_enabled(&mut self, on: bool) -> Result<(), String> {
        self.dev_enabled = on;
        self.save()
    }

    /// What a run of an extension the user starts may change without
    /// asking.
    #[must_use]
    pub fn ext_mode(&self) -> PermissionMode {
        self.ext_mode
    }

    /// Choose what extension runs may change without asking.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_ext_mode(&mut self, mode: PermissionMode) -> Result<(), String> {
        self.ext_mode = mode;
        self.save()
    }

    /// The Python chosen in Preferences ("Use another Python").
    #[must_use]
    pub fn python_path(&self) -> Option<&std::path::Path> {
        self.python_path.as_deref()
    }

    /// Choose the Python extensions start with (`None`: OpenStation's own).
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_python_path(&mut self, path: Option<PathBuf>) -> Result<(), String> {
        self.python_path = path;
        self.save()
    }

    /// The command that opens an extension's file (empty: the default).
    #[must_use]
    pub fn editor(&self) -> &str {
        &self.editor
    }

    /// Choose the command that opens an extension's file.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_editor(&mut self, command: &str) -> Result<(), String> {
        command.trim().clone_into(&mut self.editor);
        self.save()
    }

    /// The extensions switched off, by name.
    #[must_use]
    pub fn ext_disabled(&self) -> &[String] {
        &self.ext_disabled
    }

    /// Switch an extension on or off by name.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_ext_enabled(&mut self, name: &str, on: bool) -> Result<(), String> {
        self.ext_disabled.retain(|n| n != name);
        if !on {
            self.ext_disabled.push(name.to_owned());
            self.ext_disabled.sort();
        }
        self.save()
    }

    /// The folders and environment in place of the user's, when this run
    /// has them.
    #[must_use]
    pub fn ext_sandbox(&self) -> Option<&crate::ext::Sandbox> {
        self.ext_sandbox.as_ref()
    }

    /// Give this run folders and an environment of its own for extensions
    /// (tests); never saved.
    pub fn set_ext_sandbox(&mut self, sandbox: Option<crate::ext::Sandbox>) {
        self.ext_sandbox = sandbox;
    }

    /// These settings are kept in a file (not a verification run's, kept
    /// in memory).
    #[must_use]
    pub fn kept_on_disk(&self) -> bool {
        self.store.is_some()
    }
}

/// The first run (REL-a5).
impl Settings {
    /// Whether the welcome card shows when the window starts.
    #[must_use]
    pub fn welcome(&self) -> bool {
        self.welcome
    }

    /// Show the welcome card at start, or not.
    ///
    /// # Errors
    /// As [`Settings::set_theme`].
    pub fn set_welcome(&mut self, on: bool) -> Result<(), String> {
        self.welcome = on;
        self.save()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openstation-settings-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn preferences_are_kept_between_runs() {
        let dir = scratch("keep");
        let store = dir.join("settings").join("settings.txt");
        let mut s = Settings::load(store.clone());
        assert_eq!(
            s,
            Settings {
                store: Some(store.clone()),
                // The assistant's settings live beside them (ai.json).
                ai: crate::assistant::AiSettings::load(
                    store.parent().map(std::path::Path::to_path_buf)
                ),
                ..Settings::default()
            }
        );
        s.set_theme(Theme::Light).unwrap();
        s.set_accent(Accent::Amber).unwrap();
        s.set_scale(1.25).unwrap();
        s.set_key("tool.move", Some("G")).unwrap();
        s.set_key("simulate", Some("")).unwrap();
        // A new run reads the same preferences.
        let again = Settings::load(store.clone());
        assert_eq!(again, s);
        assert_eq!(again.theme(), Theme::Light);
        assert_eq!(again.accent(), Accent::Amber);
        assert!((again.scale() - 1.25).abs() < 1e-6);
        assert_eq!(again.keys().get("tool.move").map(String::as_str), Some("G"));
        assert_eq!(again.keys().get("simulate").map(String::as_str), Some(""));
        // One default back, then all of them.
        s.set_key("simulate", None).unwrap();
        assert!(
            !Settings::load(store.clone())
                .keys()
                .contains_key("simulate")
        );
        s.reset_keys().unwrap();
        assert!(Settings::load(store).keys().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_trace_setting_is_kept_and_checked() {
        let dir = scratch("trace");
        let store = dir.join("settings.txt");
        let mut s = Settings::load(store.clone());
        assert_eq!(s.trace(), TraceMode::Stay);
        assert!((s.trace_fade_s() - 3.0).abs() < 1e-12);
        s.set_trace(TraceMode::Fade).unwrap();
        s.set_trace_fade_s(7.5).unwrap();
        let again = Settings::load(store.clone());
        assert_eq!(again.trace(), TraceMode::Fade);
        assert!((again.trace_fade_s() - 7.5).abs() < 1e-12);
        s.set_trace(TraceMode::UntilCleared).unwrap();
        assert_eq!(Settings::load(store).trace(), TraceMode::UntilCleared);
        // Out of range, not a number, an unknown word: kept in bounds.
        s.set_trace_fade_s(1e9).unwrap();
        assert!((s.trace_fade_s() - TRACE_FADE_RANGE.1).abs() < 1e-12);
        let p = Settings::parse("trace = sometimes\ntrace_fade_s = NaN\n");
        assert_eq!(p.trace(), TraceMode::Stay);
        assert!((p.trace_fade_s() - 3.0).abs() < 1e-12);
        for m in TraceMode::ALL {
            assert_eq!(TraceMode::from_id(m.id()), Some(m));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_log_level_is_kept_between_runs() {
        let dir = scratch("log-level");
        let store = dir.join("settings.txt");
        let mut s = Settings::load(store.clone());
        assert_eq!(s.log_level(), log::LevelFilter::Info);
        s.set_log_level(log::LevelFilter::Trace).unwrap();
        assert_eq!(
            Settings::load(store.clone()).log_level(),
            log::LevelFilter::Trace
        );
        assert!(
            std::fs::read_to_string(&store)
                .unwrap()
                .contains("log_level = trace\n")
        );
        // An unknown word keeps the default.
        assert_eq!(
            Settings::parse("log_level = loud\n").log_level(),
            log::LevelFilter::Info
        );
        assert_eq!(
            Settings::parse("log_level = OFF\n").log_level(),
            log::LevelFilter::Off
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_lines_and_bad_values_fall_back_to_defaults() {
        let s = Settings::parse(
            "# a comment\n\
             theme = neon\n\
             accent = violet\n\
             scale = 9\n\
             future.option = 3\n\
             key.view.top = Ctrl+7\n\
             key. = X\n\
             key.bad id = X\n\
             no equals sign\n",
        );
        assert_eq!(s.theme(), Theme::Dark);
        assert_eq!(s.accent(), Accent::Violet);
        assert!((s.scale() - SCALE_RANGE.1).abs() < 1e-6);
        assert_eq!(s.keys().len(), 1);
        assert_eq!(s.keys().get("view.top").map(String::as_str), Some("Ctrl+7"));
        // The text round-trips.
        assert_eq!(Settings::parse(&s.to_text()), s);
        assert_eq!(Settings::parse("scale = NaN").scale(), 1.0);
    }

    #[test]
    fn an_unwritable_store_keeps_the_settings_in_memory() {
        let dir = scratch("blocked");
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("settings");
        std::fs::write(&blocker, "not a folder").unwrap();
        let mut s = Settings::load(blocker.join("settings.txt"));
        assert!(s.set_theme(Theme::HighContrast).is_err());
        assert_eq!(s.theme(), Theme::HighContrast);
        // In memory: nothing is written.
        let mut memory = Settings::in_memory();
        memory.set_theme(Theme::Light).unwrap();
        assert_eq!(memory.theme(), Theme::Light);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ai_enable_round_trips_in_settings() {
        let dir = scratch("assistant");
        let store = dir.join("settings.txt");
        let mut s = Settings::load(store.clone());
        assert!(!s.ai_enabled(), "off by default");
        assert!(s.to_text().lines().any(|l| l == "ai_enabled = off"));
        s.set_ai_enabled(true).unwrap();
        let text = std::fs::read_to_string(&store).unwrap();
        assert!(text.lines().any(|l| l == "ai_enabled = on"), "{text}");
        assert!(Settings::load(store.clone()).ai_enabled());
        s.set_ai_enabled(false).unwrap();
        assert!(!Settings::load(store.clone()).ai_enabled());
        // Only "on" is on.
        assert!(Settings::parse("ai_enabled = on").ai_enabled());
        assert!(!Settings::parse("ai_enabled = sometimes").ai_enabled());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_with_providers_and_no_ai_line_load_as_on() {
        let dir = scratch("migrate");
        std::fs::create_dir_all(&dir).unwrap();
        let store = dir.join("settings.txt");
        let old = "theme = light\napi_server = off\n";
        let lines = |p: &std::path::Path| std::fs::read_to_string(p).unwrap();
        // A settings file written before the switch existed, beside a
        // provider set up then (ai.json; keys in memory): on, and the
        // decision is written into the file at once.
        std::fs::write(&store, old).unwrap();
        let mut ai = crate::assistant::AiSettings::with_store(
            Some(dir.clone()),
            std::sync::Arc::new(ai_core::secrets::MemoryStore::default()),
        );
        ai.providers
            .push(ai_core::providers::presets().remove(0).provider);
        ai.save().unwrap();
        let s = Settings::load(store.clone());
        assert!(s.ai_enabled());
        assert_eq!(s.theme(), Theme::Light, "the rest of the file is kept");
        let text = lines(&store);
        assert!(text.lines().any(|l| l == "ai_enabled = on"), "{text}");
        // Once the line is there, it decides, providers or not.
        std::fs::write(&store, "theme = light\nai_enabled = off\n").unwrap();
        assert!(!Settings::load(store.clone()).ai_enabled());

        // Without a provider: off, written at once, so a provider added
        // later (with the switch still off) does not turn it on.
        let fresh = scratch("migrate-fresh");
        std::fs::create_dir_all(&fresh).unwrap();
        let store = fresh.join("settings.txt");
        std::fs::write(&store, old).unwrap();
        assert!(!Settings::load(store.clone()).ai_enabled());
        let text = lines(&store);
        assert!(text.lines().any(|l| l == "ai_enabled = off"), "{text}");
        let mut later = crate::assistant::AiSettings::with_store(
            Some(fresh.clone()),
            std::sync::Arc::new(ai_core::secrets::MemoryStore::default()),
        );
        later.providers.clone_from(&ai.providers);
        later.save().unwrap();
        assert!(!Settings::load(store).ai_enabled());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&fresh);
    }

    #[test]
    fn net_policy_maps_every_switch() {
        let mut s = Settings::in_memory();
        assert_eq!(s.net_policy(), netguard::Policy::default());
        s.set_ai_enabled(true).unwrap();
        assert_eq!(
            s.net_policy(),
            netguard::Policy {
                assistant: true,
                ..netguard::Policy::default()
            }
        );
        s.set_api_server(true).unwrap();
        s.set_mcp_server(true).unwrap();
        // The settings never stand for `--mcp` (a process, not a switch);
        // the Developer switch is off here.
        assert_eq!(
            s.net_policy(),
            netguard::Policy {
                assistant: true,
                mcp: true,
                local_api: true,
                mcp_process: false,
                extensions: false,
            }
        );
        s.set_ai_enabled(false).unwrap();
        s.set_mcp_server(false).unwrap();
        assert_eq!(
            s.net_policy(),
            netguard::Policy {
                local_api: true,
                ..netguard::Policy::default()
            }
        );
    }

    #[test]
    fn developer_switch_sets_the_extensions_flag() {
        let mut s = Settings::in_memory();
        assert!(!s.dev_enabled(), "off by default");
        assert!(!s.net_policy().extensions);
        s.set_dev_enabled(true).unwrap();
        assert_eq!(
            s.net_policy(),
            netguard::Policy {
                extensions: true,
                ..netguard::Policy::default()
            }
        );
        // It moves no other switch, and no other switch moves it.
        s.set_ai_enabled(true).unwrap();
        let p = s.net_policy();
        assert!(p.extensions && p.assistant && !p.mcp && !p.local_api);
        s.set_dev_enabled(false).unwrap();
        assert_eq!(
            s.net_policy(),
            netguard::Policy {
                assistant: true,
                ..netguard::Policy::default()
            }
        );
    }

    #[test]
    fn developer_settings_round_trip() {
        let dir = scratch("developer");
        let store = dir.join("settings.txt");
        let mut s = Settings::load(store.clone());
        assert!(s.to_text().lines().any(|l| l == "dev_enabled = off"));
        assert!(s.kept_on_disk());
        s.set_dev_enabled(true).unwrap();
        s.set_ext_mode(PermissionMode::Auto).unwrap();
        s.set_python_path(Some(dir.join("py").join("python.exe")))
            .unwrap();
        s.set_editor(" code ").unwrap();
        s.set_ext_enabled("grid-tools", false).unwrap();
        s.set_ext_enabled("holes", false).unwrap();
        s.set_ext_enabled("holes", true).unwrap();
        // A sandbox is for this run only.
        s.set_ext_sandbox(Some(crate::ext::Sandbox {
            paths: crate::ext::ExtPaths::temp(&dir),
            env: BTreeMap::new(),
        }));
        let again = Settings::load(store.clone());
        assert!(again.dev_enabled());
        assert_eq!(again.ext_mode(), PermissionMode::Auto);
        assert_eq!(
            again.python_path(),
            Some(dir.join("py").join("python.exe").as_path())
        );
        assert_eq!(again.editor(), "code");
        assert_eq!(again.ext_disabled(), ["grid-tools"]);
        assert!(again.ext_sandbox().is_none());
        // Bad values fall back; a name that cannot be an extension's is
        // dropped.
        let p =
            Settings::parse("dev_enabled = yes\next_mode = later\next_disabled = ok, Bad2,,x-y\n");
        assert!(!p.dev_enabled());
        assert_eq!(p.ext_mode(), PermissionMode::Ask);
        assert_eq!(p.ext_disabled(), ["ok", "x-y"]);
        assert_eq!(Settings::parse(&p.to_text()), p);
        s.set_python_path(None).unwrap();
        assert!(Settings::load(store).python_path().is_none());
        assert!(!Settings::in_memory().kept_on_disk());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn themes_and_accents_have_stable_names() {
        for t in Theme::ALL {
            assert_eq!(Theme::from_id(t.id()), Some(t));
        }
        for a in Accent::ALL {
            assert_eq!(Accent::from_id(a.id()), Some(a));
        }
        assert_eq!(Theme::Dark.next().next().next(), Theme::Dark);
        if let Some(p) = default_store() {
            assert_eq!(p.file_name().unwrap(), "settings.txt");
        }
    }

    /// The welcome card's line (REL-a5): on by default and for a file
    /// without it, off kept between runs, on again when switched back.
    #[test]
    fn welcome_setting_round_trips() {
        assert!(Settings::in_memory().welcome());
        assert!(Settings::parse("theme = dark\n").welcome());
        assert!(!Settings::parse("welcome = off\n").welcome());
        // Only `off` switches it off: a hand-edited word keeps it on.
        assert!(Settings::parse("welcome = maybe\n").welcome());
        let dir = scratch("welcome");
        let store = dir.join("settings.txt");
        let mut s = Settings::load(store.clone());
        assert!(s.to_text().lines().any(|l| l == "welcome = on"));
        s.set_welcome(false).unwrap();
        let again = Settings::load(store.clone());
        assert!(!again.welcome());
        assert!(again.to_text().lines().any(|l| l == "welcome = off"));
        assert!(!Settings::parse(&again.to_text()).welcome());
        s.set_welcome(true).unwrap();
        assert!(Settings::load(store).welcome());
        // In memory: switched, nothing written.
        let mut m = Settings::in_memory();
        m.set_welcome(false).unwrap();
        assert!(!m.welcome() && !m.kept_on_disk());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
