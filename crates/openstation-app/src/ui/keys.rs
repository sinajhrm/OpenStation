//! Keyboard shortcuts the user can change, and the look of the app.
//!
//! Every [`Command`] has a stable id (`tool.move`) and default keys. The
//! user's changes are kept by id in [`Settings`]; the keys in force (the
//! keymap) are published in egui's context data, so a menu anywhere can
//! show a command's keys without reaching the app. The shortcuts window
//! edits them: Change, press the new keys (Esc cancels, Backspace leaves
//! the command without keys), Reset; a key taken by another command
//! moves to the new one and the window says so.
//!
//! Themes: dark, light and high contrast, with an accent colour and an
//! interface size — egui styles only, no new dependency.

use super::shell::{Command, command_label, fill};
use super::{OpenStationApp, Tool};
use crate::api::Call;
use crate::i18n::{EditText as E, WorkText as W, te, tw};
use crate::settings::{Accent, SCALE_RANGE, Settings, Theme};
use eframe::egui;
use egui::{Key, KeyboardShortcut as K, Modifiers as M};
use std::sync::Arc;
use viewport::camera::ViewPreset;

/// Every command, in the order the shortcuts window lists them.
pub(super) const ALL: &[Command] = &[
    Command::NewStation,
    Command::Open,
    Command::OpenBackupFolder,
    Command::OpenPath,
    Command::OpenSample,
    Command::ImportPart,
    Command::ExportGeometry,
    Command::AddStepPlate,
    Command::Save,
    Command::SaveAs,
    Command::ExportPackage,
    Command::BackupCreate,
    Command::BackupRestore,
    Command::BackupVerify,
    Command::WriteBackup,
    Command::CloseBackup,
    Command::Quit,
    Command::Undo,
    Command::Redo,
    Command::Delete,
    Command::Rename,
    Command::Copy,
    Command::Cut,
    Command::Paste,
    Command::Duplicate,
    Command::SelectAll,
    Command::Escape,
    Command::Preferences,
    Command::Tool(Tool::Select),
    Command::Tool(Tool::BoxSelect),
    Command::CycleSelectFilter,
    Command::Tool(Tool::Move),
    Command::Tool(Tool::Rotate),
    Command::Tool(Tool::Scale),
    Command::Tool(Tool::Place),
    Command::Tool(Tool::Edges),
    Command::Measure,
    Command::ToggleSpace,
    Command::ToggleSnap,
    Command::FitAll,
    Command::FitSelected,
    Command::View(ViewPreset::Iso),
    Command::View(ViewPreset::Front),
    Command::View(ViewPreset::Back),
    Command::View(ViewPreset::Right),
    Command::View(ViewPreset::Left),
    Command::View(ViewPreset::Top),
    Command::View(ViewPreset::Bottom),
    Command::ToggleProjection,
    Command::Hide,
    Command::ShowAll,
    Command::ToggleBrowser,
    Command::ToggleProperties,
    Command::ToggleConsole,
    Command::ToggleAssistant,
    Command::CycleTheme,
    Command::NewPath,
    Command::CreateTarget,
    Command::WorkObject3,
    Command::Optimize,
    Command::RepeatPath,
    Command::SyncRapid,
    Command::SyncStation,
    Command::ExportBackup,
    Command::AlignFrame,
    Command::MoveWindow,
    Command::ProgramPlate,
    Command::TeachL,
    Command::TeachJ,
    Command::PrevMove,
    Command::NextMove,
    Command::MoveUp,
    Command::MoveDown,
    Command::ReversePath,
    Command::RobotToTarget,
    Command::AutoConfigure,
    Command::Simulate,
    Command::SimulatePath,
    Command::PlayPause,
    Command::Rewind,
    Command::Shortcuts,
    Command::About,
    Command::SaveDiagnostics,
    Command::OpenLogFolder,
    // The first run (REL-a5).
    Command::OpenSampleStation,
    Command::Welcome,
];

impl Command {
    /// The id the settings file keeps the command's keys under.
    pub(super) fn id(self) -> &'static str {
        match self {
            Self::NewStation => "file.new",
            Self::Open => "file.open",
            Self::OpenBackupFolder => "file.open_backup",
            Self::OpenPath => "file.open_path",
            Self::OpenSample => "file.open_sample",
            Self::ImportPart => "file.import",
            Self::ExportGeometry => "file.export_geometry",
            Self::AddStepPlate => "file.step_plate",
            Self::Save => "file.save",
            Self::SaveAs => "file.save_as",
            Self::ExportPackage => "file.package",
            Self::BackupCreate => "file.backup_create",
            Self::BackupRestore => "file.backup_restore",
            Self::BackupVerify => "file.backup_verify",
            Self::WriteBackup => "file.write_backup",
            Self::CloseBackup => "file.close_backup",
            Self::Quit => "file.quit",
            Self::Undo => "edit.undo",
            Self::Redo => "edit.redo",
            Self::Delete => "edit.delete",
            Self::Rename => "edit.rename",
            Self::Copy => "edit.copy",
            Self::Cut => "edit.cut",
            Self::Paste => "edit.paste",
            Self::Duplicate => "edit.duplicate",
            Self::SelectAll => "edit.select_all",
            Self::Escape => "edit.escape",
            Self::Preferences => "edit.preferences",
            Self::Tool(Tool::Select) => "tool.select",
            Self::Tool(Tool::BoxSelect) => "tool.box_select",
            Self::CycleSelectFilter => "tool.select_filter",
            Self::Tool(Tool::Move) => "tool.move",
            Self::Tool(Tool::Rotate) => "tool.rotate",
            Self::Tool(Tool::Scale) => "tool.scale",
            Self::Tool(Tool::Place) => "tool.place",
            Self::Tool(Tool::Edges) => "tool.edges",
            Self::Measure => "tool.measure",
            Self::ToggleSpace => "tool.space",
            Self::ToggleSnap => "tool.snap",
            Self::FitAll => "view.fit_all",
            Self::FitSelected => "view.fit_selected",
            Self::View(ViewPreset::Iso) => "view.iso",
            Self::View(ViewPreset::Front) => "view.front",
            Self::View(ViewPreset::Back) => "view.back",
            Self::View(ViewPreset::Right) => "view.right",
            Self::View(ViewPreset::Left) => "view.left",
            Self::View(ViewPreset::Top) => "view.top",
            Self::View(ViewPreset::Bottom) => "view.bottom",
            Self::ToggleProjection => "view.projection",
            Self::Hide => "view.hide",
            Self::ShowAll => "view.show_all",
            Self::ToggleBrowser => "view.browser",
            Self::ToggleProperties => "view.properties",
            Self::ToggleConsole => "view.command_line",
            Self::ToggleAssistant => "view.assistant",
            Self::CycleTheme => "view.theme",
            Self::NewPath => "path.new",
            Self::CreateTarget => "path.create_target",
            Self::WorkObject3 => "path.wobj_3_points",
            Self::Optimize => "path.optimize",
            Self::RepeatPath => "path.repeat",
            Self::SyncRapid => "path.sync_rapid",
            Self::SyncStation => "path.sync_station",
            Self::AlignFrame => "edit.align_frame",
            Self::MoveWindow => "edit.move_window",
            Self::ProgramPlate => "path.program_plate",
            Self::ExportBackup => "file.export_backup",
            Self::TeachL => "path.teach_l",
            Self::TeachJ => "path.teach_j",
            Self::PrevMove => "path.previous_move",
            Self::NextMove => "path.next_move",
            Self::MoveUp => "path.move_up",
            Self::MoveDown => "path.move_down",
            Self::ReversePath => "path.reverse",
            Self::RobotToTarget => "path.robot_to_target",
            Self::AutoConfigure => "path.auto_configure",
            Self::Simulate => "sim.run",
            Self::SimulatePath => "sim.run_path",
            Self::PlayPause => "sim.play",
            Self::Rewind => "sim.rewind",
            Self::Shortcuts => "help.shortcuts",
            Self::About => "help.about",
            Self::SaveDiagnostics => "help.save_diagnostics",
            Self::OpenLogFolder => "help.log_folder",
            Self::OpenSampleStation => "file.open_sample_station",
            Self::Welcome => "help.welcome",
        }
    }
}

/// The keys a command has unless the user changes them.
pub(super) fn defaults() -> Vec<(Command, K)> {
    let c = M::COMMAND;
    let cs = M::COMMAND.plus(M::SHIFT);
    let n = M::NONE;
    vec![
        (Command::NewStation, K::new(c, Key::N)),
        (Command::Open, K::new(c, Key::O)),
        (Command::OpenBackupFolder, K::new(cs, Key::O)),
        (Command::ImportPart, K::new(c, Key::I)),
        (Command::Save, K::new(c, Key::S)),
        (Command::SaveAs, K::new(cs, Key::S)),
        (Command::Quit, K::new(c, Key::Q)),
        (Command::Undo, K::new(c, Key::Z)),
        (Command::Redo, K::new(c, Key::Y)),
        (Command::Redo, K::new(cs, Key::Z)),
        (Command::Delete, K::new(n, Key::Delete)),
        (Command::Rename, K::new(n, Key::F2)),
        (Command::Copy, K::new(c, Key::C)),
        (Command::Cut, K::new(c, Key::X)),
        (Command::Paste, K::new(c, Key::V)),
        (Command::Duplicate, K::new(c, Key::D)),
        (Command::SelectAll, K::new(c, Key::A)),
        (Command::Escape, K::new(n, Key::Escape)),
        (Command::Preferences, K::new(c, Key::Comma)),
        (Command::Tool(Tool::Select), K::new(n, Key::Q)),
        (Command::Tool(Tool::BoxSelect), K::new(n, Key::B)),
        (Command::CycleSelectFilter, K::new(n, Key::M)),
        (Command::Tool(Tool::Move), K::new(n, Key::W)),
        (Command::Tool(Tool::Rotate), K::new(n, Key::E)),
        (Command::Tool(Tool::Scale), K::new(n, Key::R)),
        (Command::Tool(Tool::Place), K::new(n, Key::T)),
        (Command::Tool(Tool::Edges), K::new(n, Key::P)),
        (Command::Measure, K::new(n, Key::D)),
        (Command::ToggleSpace, K::new(n, Key::X)),
        (Command::ToggleSnap, K::new(n, Key::S)),
        (Command::FitAll, K::new(n, Key::Home)),
        (Command::FitSelected, K::new(n, Key::F)),
        (Command::View(ViewPreset::Iso), K::new(n, Key::Num0)),
        (Command::View(ViewPreset::Front), K::new(n, Key::Num1)),
        (Command::View(ViewPreset::Back), K::new(c, Key::Num1)),
        (Command::View(ViewPreset::Right), K::new(n, Key::Num3)),
        (Command::View(ViewPreset::Left), K::new(c, Key::Num3)),
        (Command::View(ViewPreset::Top), K::new(n, Key::Num7)),
        (Command::View(ViewPreset::Bottom), K::new(c, Key::Num7)),
        (Command::ToggleProjection, K::new(n, Key::Num5)),
        (Command::Hide, K::new(n, Key::H)),
        (Command::ShowAll, K::new(M::SHIFT, Key::H)),
        (Command::ToggleBrowser, K::new(c, Key::B)),
        (Command::ToggleProperties, K::new(cs, Key::B)),
        (Command::ToggleConsole, K::new(c, Key::Backtick)),
        (Command::ToggleAssistant, K::new(c, Key::L)),
        (Command::CycleTheme, K::new(cs, Key::L)),
        (Command::NewPath, K::new(cs, Key::N)),
        (Command::CreateTarget, K::new(cs, Key::A)),
        (Command::WorkObject3, K::new(cs, Key::W)),
        (Command::Optimize, K::new(cs, Key::M)),
        (Command::RepeatPath, K::new(cs, Key::P)),
        (Command::SyncRapid, K::new(cs, Key::Y)),
        (Command::SyncStation, K::new(cs, Key::U)),
        (Command::AlignFrame, K::new(cs, Key::G)),
        (Command::MoveWindow, K::new(c, Key::M)),
        (Command::ProgramPlate, K::new(cs, Key::K)),
        (Command::ExportBackup, K::new(c, Key::E)),
        (Command::TeachL, K::new(c, Key::T)),
        (Command::TeachJ, K::new(cs, Key::T)),
        (Command::PrevMove, K::new(n, Key::PageUp)),
        (Command::NextMove, K::new(n, Key::PageDown)),
        (Command::MoveUp, K::new(M::ALT, Key::ArrowUp)),
        (Command::MoveDown, K::new(M::ALT, Key::ArrowDown)),
        (Command::ReversePath, K::new(cs, Key::R)),
        (Command::RobotToTarget, K::new(c, Key::J)),
        (Command::AutoConfigure, K::new(c, Key::K)),
        (Command::Simulate, K::new(n, Key::F5)),
        (Command::SimulatePath, K::new(c, Key::F5)),
        (Command::PlayPause, K::new(n, Key::Space)),
        (Command::Rewind, K::new(M::SHIFT, Key::F5)),
        (Command::Shortcuts, K::new(n, Key::F1)),
        // The first run (REL-a5).
        (Command::OpenSampleStation, K::new(cs, Key::F1)),
    ]
}

/// Keys as the settings file writes them: `Ctrl+Shift+Z` (Ctrl is ⌘ on a
/// Mac), the key by its egui name.
pub(super) fn key_text(k: &K) -> String {
    let m = k.modifiers;
    let mut parts: Vec<&str> = Vec::new();
    if m.command || m.ctrl || m.mac_cmd {
        parts.push("Ctrl");
    }
    if m.alt {
        parts.push("Alt");
    }
    if m.shift {
        parts.push("Shift");
    }
    parts.push(k.logical_key.name());
    parts.join("+")
}

/// The inverse of [`key_text`]; `None` for text it does not understand.
pub(super) fn parse_key(text: &str) -> Option<K> {
    let mut modifiers = M::NONE;
    let mut key = None;
    for part in text.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "cmd" | "command" => modifiers = modifiers.plus(M::COMMAND),
            "alt" | "option" => modifiers = modifiers.plus(M::ALT),
            "shift" => modifiers = modifiers.plus(M::SHIFT),
            _ => {
                if key.is_some() {
                    return None;
                }
                // egui's names are case-sensitive; a hand-edited file
                // need not be.
                key = Some(Key::from_name(part).or_else(|| {
                    Key::ALL
                        .iter()
                        .copied()
                        .find(|k| k.name().eq_ignore_ascii_case(part))
                })?);
            }
        }
    }
    Some(K::new(modifiers, key?))
}

/// Several keys as text (`Ctrl+Y, Ctrl+Shift+Z`).
fn keys_text(keys: &[K]) -> String {
    keys.iter().map(key_text).collect::<Vec<_>>().join(", ")
}

/// How many modifiers a shortcut holds: shortcuts with more are tried
/// first, because a pattern without Shift also matches with Shift held.
fn modifier_count(k: &K) -> usize {
    let m = k.modifiers;
    usize::from(m.command || m.ctrl || m.mac_cmd) + usize::from(m.alt) + usize::from(m.shift)
}

/// The keys in force: the defaults, with the user's changes.
pub(super) fn keymap(settings: &Settings) -> Vec<(Command, K)> {
    let defaults = defaults();
    let mut out = Vec::new();
    for &cmd in ALL {
        match settings.keys().get(cmd.id()) {
            Some(text) => out.extend(
                text.split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .filter_map(parse_key)
                    .map(|k| (cmd, k)),
            ),
            None => out.extend(defaults.iter().filter(|(c, _)| *c == cmd).copied()),
        }
    }
    out.sort_by_key(|(_, k)| std::cmp::Reverse(modifier_count(k)));
    out
}

/// The keymap in force, as the menus read it.
#[derive(Clone)]
struct Keymap(Arc<Vec<(Command, K)>>);

fn keymap_id() -> egui::Id {
    egui::Id::unique("openstation_keymap")
}

/// Make `settings`' keymap the one menus, tooltips and the keyboard use.
pub(super) fn publish(ctx: &egui::Context, settings: &Settings) {
    let map = Keymap(Arc::new(keymap(settings)));
    ctx.data_mut(|d| d.insert_temp(keymap_id(), map));
}

/// The keymap in force (the defaults before one is published).
pub(super) fn active(ctx: &egui::Context) -> Arc<Vec<(Command, K)>> {
    ctx.data(|d| d.get_temp::<Keymap>(keymap_id()))
        .map_or_else(|| Arc::new(keymap(&Settings::in_memory())), |k| k.0)
}

/// A command's keys in force.
pub(super) fn keys_of(ctx: &egui::Context, cmd: Command) -> Vec<K> {
    active(ctx)
        .iter()
        .filter(|(c, _)| *c == cmd)
        .map(|(_, k)| *k)
        .collect()
}

/// Give `cmd` the keys `k` (in addition to none: they replace its keys).
/// Another command holding `k` loses it. Returns the commands that lost
/// it.
pub(super) fn assign(
    settings: &mut Settings,
    cmd: Command,
    k: K,
) -> (Vec<Command>, Result<(), String>) {
    let map = keymap(settings);
    let mut losers = Vec::new();
    let mut saved = Ok(());
    for &other in ALL {
        if other == cmd {
            continue;
        }
        let keys: Vec<K> = map
            .iter()
            .filter(|(c, _)| *c == other)
            .map(|(_, x)| *x)
            .collect();
        if keys.contains(&k) {
            let rest: Vec<K> = keys.into_iter().filter(|x| *x != k).collect();
            losers.push(other);
            let r = settings.set_key(other.id(), Some(&keys_text(&rest)));
            if saved.is_ok() {
                saved = r;
            }
        }
    }
    let r = settings.set_key(cmd.id(), Some(&key_text(&k)));
    (losers, saved.and(r))
}

// ---------------------------------------------------------------------------
// Themes

/// Apply the theme, accent and interface size, and publish the keymap.
pub(super) fn apply(ctx: &egui::Context, settings: &Settings) {
    let theme = settings.theme();
    let [r, g, b] = settings.accent().rgb();
    let accent = egui::Color32::from_rgb(r, g, b);
    let egui_theme = match theme {
        Theme::Light => egui::Theme::Light,
        Theme::Dark | Theme::HighContrast => egui::Theme::Dark,
    };
    ctx.set_theme(egui_theme);
    ctx.style_mut_of(egui_theme, |style| {
        style.visuals = match egui_theme {
            egui::Theme::Light => egui::Visuals::light(),
            egui::Theme::Dark => egui::Visuals::dark(),
        };
        let v = &mut style.visuals;
        let rgb = egui::Color32::from_rgb;
        match theme {
            Theme::Dark => {
                // Layers: input wells < panels < cards < controls.
                v.panel_fill = rgb(26, 28, 32);
                v.window_fill = rgb(32, 35, 40);
                v.extreme_bg_color = rgb(17, 18, 21);
                v.faint_bg_color = rgb(34, 37, 43);
                v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, rgb(46, 50, 57));
                v.widgets.inactive.weak_bg_fill = rgb(44, 48, 55);
                v.widgets.inactive.bg_fill = rgb(44, 48, 55);
                v.widgets.hovered.weak_bg_fill = rgb(56, 61, 70);
                v.widgets.hovered.bg_fill = rgb(56, 61, 70);
                v.widgets.active.weak_bg_fill = rgb(64, 70, 80);
                v.window_stroke = egui::Stroke::new(1.0, rgb(52, 56, 64));
                v.selection.stroke = egui::Stroke::new(1.0, rgb(232, 240, 252));
            }
            Theme::Light => {
                v.panel_fill = rgb(240, 242, 245);
                v.window_fill = rgb(252, 252, 253);
                v.extreme_bg_color = rgb(255, 255, 255);
                v.faint_bg_color = rgb(250, 251, 252);
                v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, rgb(218, 222, 228));
                v.widgets.inactive.weak_bg_fill = rgb(228, 231, 236);
                v.widgets.inactive.bg_fill = rgb(228, 231, 236);
                v.widgets.hovered.weak_bg_fill = rgb(214, 219, 226);
                v.window_stroke = egui::Stroke::new(1.0, rgb(210, 214, 220));
                v.selection.stroke = egui::Stroke::new(1.0, rgb(20, 24, 32));
            }
            Theme::HighContrast => {
                let white = egui::Color32::WHITE;
                v.panel_fill = egui::Color32::BLACK;
                v.window_fill = egui::Color32::BLACK;
                v.extreme_bg_color = egui::Color32::BLACK;
                v.faint_bg_color = rgb(28, 28, 28);
                v.override_text_color = Some(white);
                v.selection.stroke = egui::Stroke::new(2.0, white);
                v.window_stroke = egui::Stroke::new(1.5, white);
                v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, rgb(200, 200, 200));
                for w in [
                    &mut v.widgets.inactive,
                    &mut v.widgets.hovered,
                    &mut v.widgets.active,
                    &mut v.widgets.open,
                ] {
                    w.bg_stroke = egui::Stroke::new(1.5, white);
                    w.fg_stroke = egui::Stroke::new(1.5, white);
                }
                v.widgets.inactive.weak_bg_fill = rgb(24, 24, 24);
                v.widgets.inactive.bg_fill = rgb(24, 24, 24);
                v.warn_fg_color = rgb(255, 220, 0);
                v.error_fg_color = rgb(255, 90, 90);
            }
        }
        v.selection.bg_fill = if theme == Theme::Light {
            accent.gamma_multiply(0.45)
        } else {
            accent.gamma_multiply(0.8)
        };
        v.hyperlink_color = accent;
        v.widgets.hovered.bg_stroke = egui::Stroke::new(
            if theme == Theme::HighContrast {
                2.0
            } else {
                1.0
            },
            accent,
        );
        // Flat controls with no outline until hovered: a calmer surface.
        if theme != Theme::HighContrast {
            v.widgets.inactive.bg_stroke = egui::Stroke::NONE;
        }
        let radius = egui::CornerRadius::same(6);
        v.widgets.noninteractive.corner_radius = radius;
        v.widgets.inactive.corner_radius = radius;
        v.widgets.hovered.corner_radius = radius;
        v.widgets.active.corner_radius = radius;
        v.widgets.open.corner_radius = radius;
        v.window_corner_radius = egui::CornerRadius::same(10);
        v.menu_corner_radius = egui::CornerRadius::same(8);
        v.window_shadow = egui::Shadow {
            offset: [0, 6],
            blur: 18,
            spread: 0,
            color: egui::Color32::from_black_alpha(if theme == Theme::Light { 40 } else { 110 }),
        };
        v.popup_shadow = egui::Shadow {
            offset: [0, 4],
            blur: 12,
            spread: 0,
            color: egui::Color32::from_black_alpha(if theme == Theme::Light { 30 } else { 90 }),
        };
        let s = &mut style.spacing;
        s.item_spacing = egui::vec2(8.0, 6.0);
        s.button_padding = egui::vec2(10.0, 4.0);
        s.interact_size.y = 24.0;
        s.menu_margin = egui::Margin::same(8);
        s.window_margin = egui::Margin::same(12);
        s.indent = 16.0;
    });
    ctx.set_zoom_factor(settings.scale());
    publish(ctx, settings);
}

/// The 3D view's background for a theme (sRGB): dark and high contrast
/// keep the near-black the line colours were chosen for; light uses a
/// slate grey on which they still read.
pub(super) fn viewport_background(theme: Theme) -> [f32; 4] {
    let c = match theme {
        Theme::Dark => egui::Color32::from_rgb(12, 12, 12),
        Theme::Light => egui::Color32::from_rgb(74, 82, 96),
        Theme::HighContrast => egui::Color32::BLACK,
    };
    c.to_normalized_gamma_f32()
}

/// The 3D view's background gradient for a theme: top and bottom colours.
/// The line colours of paths and frames read on both ends.
pub(super) fn viewport_gradient(theme: Theme) -> (egui::Color32, egui::Color32) {
    let rgb = egui::Color32::from_rgb;
    match theme {
        Theme::Dark => (rgb(58, 66, 80), rgb(16, 18, 22)),
        Theme::Light => (rgb(150, 164, 186), rgb(70, 80, 96)),
        Theme::HighContrast => (rgb(24, 24, 24), egui::Color32::BLACK),
    }
}

pub(super) fn theme_label(t: Theme) -> &'static str {
    tw(match t {
        Theme::Dark => W::ThemeDark,
        Theme::Light => W::ThemeLight,
        Theme::HighContrast => W::ThemeContrast,
    })
}

pub(super) fn accent_label(a: Accent) -> &'static str {
    tw(match a {
        Accent::Blue => W::AccentBlue,
        Accent::Teal => W::AccentTeal,
        Accent::Green => W::AccentGreen,
        Accent::Amber => W::AccentAmber,
        Accent::Red => W::AccentRed,
        Accent::Violet => W::AccentViolet,
    })
}

/// The shortcuts window's sections: (title, commands).
fn sections() -> Vec<(&'static str, Vec<Command>)> {
    let tools = [
        Tool::Select,
        Tool::Move,
        Tool::Rotate,
        Tool::Scale,
        Tool::Place,
        Tool::Edges,
    ];
    let views = [
        ViewPreset::Iso,
        ViewPreset::Front,
        ViewPreset::Back,
        ViewPreset::Right,
        ViewPreset::Left,
        ViewPreset::Top,
        ViewPreset::Bottom,
    ];
    let mut view: Vec<Command> = vec![Command::FitAll, Command::FitSelected];
    view.extend(views.map(Command::View));
    view.push(Command::ToggleProjection);
    view.extend([
        Command::Hide,
        Command::ShowAll,
        Command::ToggleBrowser,
        Command::ToggleProperties,
        Command::ToggleConsole,
        Command::ToggleAssistant,
        Command::CycleTheme,
    ]);
    let mut tool: Vec<Command> = tools.map(Command::Tool).to_vec();
    tool.extend([Command::Measure, Command::ToggleSpace, Command::ToggleSnap]);
    vec![
        (
            te(E::MenuFile),
            vec![
                Command::NewStation,
                Command::Open,
                Command::OpenBackupFolder,
                Command::OpenSampleStation,
                Command::ImportPart,
                Command::ExportGeometry,
                Command::Save,
                Command::SaveAs,
                Command::Quit,
            ],
        ),
        (
            te(E::MenuEdit),
            vec![
                Command::Undo,
                Command::Redo,
                Command::Copy,
                Command::Cut,
                Command::Paste,
                Command::Duplicate,
                Command::SelectAll,
                Command::Delete,
                Command::Rename,
                Command::MoveWindow,
                Command::AlignFrame,
                Command::Escape,
                Command::Preferences,
            ],
        ),
        (
            tw(W::KeysPaths),
            vec![
                Command::NewPath,
                Command::CreateTarget,
                Command::WorkObject3,
                Command::Optimize,
                Command::RepeatPath,
                Command::SyncRapid,
                Command::SyncStation,
                Command::ExportBackup,
                Command::ProgramPlate,
                Command::TeachL,
                Command::TeachJ,
                Command::PrevMove,
                Command::NextMove,
                Command::MoveUp,
                Command::MoveDown,
                Command::ReversePath,
                Command::RobotToTarget,
                Command::AutoConfigure,
            ],
        ),
        (
            te(E::MenuSimulation),
            vec![
                Command::Simulate,
                Command::SimulatePath,
                Command::PlayPause,
                Command::Rewind,
            ],
        ),
        (te(E::MenuTools), tool),
        (te(E::MenuView), view),
        (
            te(E::MenuHelp),
            vec![
                Command::Welcome,
                Command::Shortcuts,
                Command::SaveDiagnostics,
                Command::OpenLogFolder,
            ],
        ),
    ]
}

impl OpenStationApp {
    /// Change a preference and apply it at once; a failed save says so.
    pub(super) fn change_settings(
        &mut self,
        ctx: &egui::Context,
        f: impl FnOnce(&mut Settings) -> Result<(), String>,
    ) {
        if let Err(e) = f(&mut self.settings) {
            self.status = fill(tw(W::SettingsNotSaved), &[&e]);
        }
        apply(ctx, &self.settings);
        // The network guard follows every change of the switches.
        netguard::set_policy(self.settings.net_policy());
    }

    /// View ▸ Theme: the next theme.
    pub(super) fn cycle_theme(&mut self, ctx: &egui::Context) {
        let next = self.settings.theme().next();
        self.change_settings(ctx, |s| s.set_theme(next));
        self.status = fill(tw(W::StatusTheme), &[&theme_label(next)]);
    }

    /// The theme and accent choices, as radio buttons (View ▸ Theme and
    /// the Preferences window).
    pub(super) fn theme_choices(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut theme = self.settings.theme();
        ui.horizontal_wrapped(|ui| {
            for t in Theme::ALL {
                ui.radio_value(&mut theme, t, theme_label(t));
            }
        });
        if theme != self.settings.theme() {
            self.change_settings(&ctx, |s| s.set_theme(theme));
        }
        ui.separator();
        ui.label(tw(W::AccentLabel));
        let mut accent = self.settings.accent();
        ui.horizontal_wrapped(|ui| {
            for a in Accent::ALL {
                let [r, g, b] = a.rgb();
                let fill = egui::Color32::from_rgb(r, g, b);
                let stroke = if accent == a {
                    egui::Stroke::new(2.5, ui.visuals().strong_text_color())
                } else {
                    egui::Stroke::NONE
                };
                if ui
                    .add(
                        egui::Button::new("")
                            .fill(fill)
                            .stroke(stroke)
                            .min_size(egui::vec2(26.0, 20.0)),
                    )
                    .on_hover_text(accent_label(a))
                    .clicked()
                {
                    accent = a;
                }
            }
        });
        if accent != self.settings.accent() {
            self.change_settings(&ctx, |s| s.set_accent(accent));
        }
    }

    /// The Preferences and Keyboard shortcuts windows.
    pub(super) fn settings_windows(&mut self, ctx: &egui::Context) {
        if self.show_preferences {
            let mut open = true;
            let mut keys = false;
            let mut api_calls: Vec<Call> = Vec::new();
            egui::Window::new(tw(W::PreferencesTitle))
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(340.0)
                .show(ctx, |ui| {
                    // Taller than a small window: it scrolls.
                    let max_h = ctx.content_rect().height() * 0.8;
                    egui::ScrollArea::vertical()
                        .max_height(max_h)
                        .min_scrolled_height(max_h)
                        .show(ui, |ui| {
                            ui.strong(tw(W::ThemeLabel));
                            self.theme_choices(ui);
                            ui.separator();
                            ui.strong(tw(W::ScaleLabel));
                            let mut pct = self.settings.scale() * 100.0;
                            let changed = ui
                                .add(
                                    crate::ui::kit::slider(
                                        &mut pct,
                                        SCALE_RANGE.0 * 100.0..=SCALE_RANGE.1 * 100.0,
                                    )
                                    .step_by(5.0)
                                    .suffix(" %"),
                                )
                                .drag_stopped();
                            if changed {
                                self.change_settings(ctx, |s| s.set_scale(pct / 100.0));
                            }
                            ui.label(egui::RichText::new(tw(W::ScaleHint)).small().weak());
                            ui.separator();
                            // How much the log keeps: through the engine
                            // (`log.level`).
                            ui.strong(tw(W::LogPrefLabel))
                                .on_hover_text(tw(W::LogPrefTip));
                            let now = self.settings.log_level();
                            let mut chosen = crate::diag::log::level_word(now);
                            ui.horizontal_wrapped(|ui| {
                                for w in crate::diag::log::LEVEL_WORDS {
                                    ui.radio_value(&mut chosen, w, w)
                                        .on_hover_text(tw(W::LogPrefTip));
                                }
                            });
                            if chosen != crate::diag::log::level_word(now) {
                                api_calls.push(Call::new("log.level").with("level", chosen));
                            }
                            ui.separator();
                            // What stays of the tool's path after a run.
                            ui.strong(tw(W::TracePrefLabel));
                            let mut mode = self.settings.trace();
                            ui.horizontal_wrapped(|ui| {
                                for m in crate::settings::TraceMode::ALL {
                                    ui.radio_value(
                                        &mut mode,
                                        m,
                                        super::simman::trace_mode_label(m),
                                    )
                                    .on_hover_text(super::simman::trace_mode_tip(m));
                                }
                            });
                            if mode != self.settings.trace() {
                                self.change_settings(ctx, |s| s.set_trace(mode));
                                self.sims.from_t = 0.0;
                            }
                            let mut fade = self.settings.trace_fade_s();
                            ui.add_enabled_ui(mode == crate::settings::TraceMode::Fade, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(tw(W::TraceFadeLabel));
                                    let r = ui.add(
                                        crate::ui::kit::num(&mut fade)
                                            .range(
                                                crate::settings::TRACE_FADE_RANGE.0
                                                    ..=crate::settings::TRACE_FADE_RANGE.1,
                                            )
                                            .speed(0.1)
                                            .max_decimals(1)
                                            .suffix(" s"),
                                    );
                                    if r.changed() {
                                        self.change_settings(ctx, |s| s.set_trace_fade_s(fade));
                                    }
                                });
                            });
                            if ui
                                .button(tw(W::TraceClear))
                                .on_hover_text(tw(W::TraceClearTip))
                                .clicked()
                            {
                                self.clear_trace();
                            }
                            ui.separator();
                            self.navigation_prefs(ui, ctx);
                            ui.separator();
                            self.lines_prefs(ui);
                            ui.separator();
                            self.measure_prefs(ui);
                            ui.separator();
                            // Other programs on this computer may drive the
                            // window: through the engine (`api.serve`), which
                            // the network guard follows.
                            ui.strong(tw(W::ApiPrefLabel));
                            let mut on = self.settings.api_server();
                            if ui
                                .checkbox(&mut on, tw(W::ApiPrefOn))
                                .on_hover_text(tw(W::ApiPrefTip))
                                .changed()
                            {
                                api_calls.push(Call::new("api.serve").with("on", on));
                            }
                            ui.horizontal(|ui| {
                                ui.label(tw(W::ApiPrefPort));
                                let mut port = i64::from(self.settings.api_port());
                                if ui
                                    .add(crate::ui::kit::num(&mut port).range(1024..=65535))
                                    .lost_focus()
                                    && let Ok(p) = u16::try_from(port)
                                    && p != self.settings.api_port()
                                {
                                    api_calls.push(Call::new("api.serve").with("port", p));
                                }
                            });
                            match (&self.api, &self.api_error) {
                                (Some(s), _) => {
                                    ui.label(
                                        egui::RichText::new(fill(
                                            tw(W::ApiListening),
                                            &[
                                                &s.port(),
                                                &s.file().map_or_else(String::new, |p| {
                                                    p.display().to_string()
                                                }),
                                            ],
                                        ))
                                        .small()
                                        .weak(),
                                    );
                                }
                                (None, Some(e)) if on => {
                                    ui.colored_label(ui.visuals().warn_fg_color, e);
                                }
                                _ => {}
                            }
                            if ui
                                .button(tw(W::ApiCopyExample))
                                .on_hover_text(tw(W::ApiCopyExampleTip))
                                .clicked()
                            {
                                ctx.copy_text(crate::server::PYTHON_EXAMPLE.to_owned());
                                self.status = tw(W::ApiExampleCopied).to_owned();
                            }
                            ui.separator();
                            // Automation, Hooks: every change a `hook.*`
                            // command (M8-5b2).
                            self.hooks_prefs(ui, &mut api_calls);
                            ui.separator();
                            self.assistant_prefs(ui);
                            ui.separator();
                            self.skills_prefs(ui);
                            ui.separator();
                            // The assistant's memory (M8-5a2).
                            self.memory_prefs(ui);
                            ui.separator();
                            self.mcp_prefs(ui);
                            ui.separator();
                            self.ext_prefs(ui);
                            ui.separator();
                            ui.strong(tw(W::KeysLabel));
                            if ui.button(te(E::MenuShortcuts)).clicked() {
                                keys = true;
                            }
                            ui.label(egui::RichText::new(tw(W::SettingsWhere)).small().weak());
                        });
                });
            self.show_preferences = open;
            if !api_calls.is_empty() {
                // The window starts or stops the listener after each
                // (`restart_api`).
                self.run_calls(api_calls);
            }
            if keys {
                self.show_shortcuts = true;
            }
        } else {
            self.assistant_prefs_closed();
        }
        if self.show_shortcuts {
            self.shortcuts_window(ctx);
        }
        // The Developer section's install card (M8-4a1).
        self.ext_install_card(ctx);
    }

    /// The keyboard shortcuts, each with Change and Reset.
    #[allow(clippy::too_many_lines)]
    fn shortcuts_window(&mut self, ctx: &egui::Context) {
        // Capturing: the next key pressed is the command's new shortcut.
        if let Some(cmd) = self.capturing {
            let pressed = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        modifiers,
                        ..
                    } => Some((*key, *modifiers)),
                    _ => None,
                })
            });
            if let Some((key, mods)) = pressed {
                self.capturing = None;
                let plain = !(mods.command || mods.ctrl || mods.alt || mods.shift);
                if key == Key::Escape && plain {
                    self.status = tw(W::KeysUnchanged).to_owned();
                } else if key == Key::Backspace && plain {
                    let r = self.settings.set_key(cmd.id(), Some(""));
                    self.change_settings(ctx, |_| r);
                    self.status = fill(tw(W::KeysCleared), &[&command_label(cmd)]);
                } else {
                    let mut modifiers = M::NONE;
                    if mods.command || mods.ctrl || mods.mac_cmd {
                        modifiers = modifiers.plus(M::COMMAND);
                    }
                    if mods.alt {
                        modifiers = modifiers.plus(M::ALT);
                    }
                    if mods.shift {
                        modifiers = modifiers.plus(M::SHIFT);
                    }
                    let k = K::new(modifiers, key);
                    let (losers, saved) = assign(&mut self.settings, cmd, k);
                    self.change_settings(ctx, |_| saved);
                    let shown = ctx.format_shortcut(&k);
                    self.status = if losers.is_empty() {
                        fill(tw(W::KeysSet), &[&shown, &command_label(cmd)])
                    } else {
                        let names: Vec<String> = losers.iter().map(|c| command_label(*c)).collect();
                        fill(
                            tw(W::KeysMoved),
                            &[&shown, &command_label(cmd), &names.join(", ")],
                        )
                    };
                }
                // The key that was captured does nothing else.
                ctx.input_mut(|i| i.events.clear());
            }
        }
        let mut open = true;
        let mut change: Option<Command> = None;
        let mut reset: Option<Command> = None;
        let mut reset_all = false;
        let max_h = ctx.content_rect().height() * 0.8;
        let capturing = self.capturing;
        let customised: Vec<String> = self.settings.keys().keys().cloned().collect();
        egui::Window::new(te(E::MenuShortcuts))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(820.0)
            .default_height(max_h)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(tw(W::KeysHint)).weak());
                    if ui
                        .add_enabled(
                            !customised.is_empty(),
                            egui::Button::new(tw(W::KeysResetAll)),
                        )
                        .clicked()
                    {
                        reset_all = true;
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height(max_h)
                    .show(ui, |ui| {
                        let sections = sections();
                        let (left, right) = sections.split_at(3);
                        ui.columns(2, |cols| {
                            for (col, part) in cols.iter_mut().zip([left, right]) {
                                for (title, cmds) in part {
                                    col.strong(*title);
                                    egui::Grid::new(("keys", *title))
                                        .num_columns(3)
                                        .striped(true)
                                        .spacing([10.0, 3.0])
                                        .show(col, |ui| {
                                            for cmd in cmds {
                                                let keys = keys_of(ctx, *cmd);
                                                let text = if capturing == Some(*cmd) {
                                                    egui::RichText::new(tw(W::KeysPress))
                                                        .color(ui.visuals().warn_fg_color)
                                                } else if keys.is_empty() {
                                                    egui::RichText::new("—").weak()
                                                } else {
                                                    egui::RichText::new(
                                                        keys.iter()
                                                            .map(|k| ctx.format_shortcut(k))
                                                            .collect::<Vec<_>>()
                                                            .join(", "),
                                                    )
                                                    .monospace()
                                                };
                                                ui.label(text);
                                                ui.label(command_label(*cmd));
                                                ui.horizontal(|ui| {
                                                    if ui
                                                        .small_button(tw(W::KeysChange))
                                                        .on_hover_text(tw(W::KeysChangeHint))
                                                        .clicked()
                                                    {
                                                        change = Some(*cmd);
                                                    }
                                                    let mine =
                                                        customised.iter().any(|id| id == cmd.id());
                                                    if ui
                                                        .add_enabled(
                                                            mine,
                                                            egui::Button::new(tw(
                                                                W::KeysResetShort,
                                                            ))
                                                            .small(),
                                                        )
                                                        .on_hover_text(tw(W::KeysReset))
                                                        .clicked()
                                                    {
                                                        reset = Some(*cmd);
                                                    }
                                                });
                                                ui.end_row();
                                            }
                                        });
                                    col.add_space(8.0);
                                }
                            }
                            let col = &mut cols[0];
                            col.strong(te(E::MouseTitle));
                            egui::Grid::new("keys_mouse")
                                .num_columns(2)
                                .striped(true)
                                .spacing([14.0, 3.0])
                                .show(col, |ui| {
                                    for (keys, what) in [
                                        (te(E::MouseOrbitKeys), te(E::MouseOrbit)),
                                        (te(E::MousePanKeys), te(E::MousePan)),
                                        (te(E::MouseZoomKeys), te(E::MouseZoom)),
                                        (te(E::MouseSnapKeys), te(E::MouseSnap)),
                                    ] {
                                        ui.monospace(keys);
                                        ui.label(what);
                                        ui.end_row();
                                    }
                                });
                        });
                    });
            });
        if let Some(cmd) = change {
            self.capturing = Some(cmd);
            self.status = fill(tw(W::KeysPressFor), &[&command_label(cmd)]);
        }
        if let Some(cmd) = reset {
            self.change_settings(ctx, |s| s.set_key(cmd.id(), None));
            self.status = fill(tw(W::KeysDefault), &[&command_label(cmd)]);
        }
        if reset_all {
            self.change_settings(ctx, Settings::reset_keys);
            self.status = tw(W::KeysAllDefault).to_owned();
        }
        if !open {
            self.capturing = None;
        }
        self.show_shortcuts = open;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn every_command_has_a_unique_id() {
        let mut ids: Vec<&str> = ALL.iter().map(|c| c.id()).collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), n);
        // Every default belongs to a listed command, and no two commands
        // share a default key.
        let d = defaults();
        for (c, _) in &d {
            assert!(ALL.contains(c), "{c:?}");
        }
        for (i, (a, ka)) in d.iter().enumerate() {
            for (b, kb) in &d[i + 1..] {
                assert!(ka != kb || a == b, "{a:?} and {b:?} share {}", key_text(ka));
            }
        }
    }

    #[test]
    fn keys_round_trip_as_text() {
        for key in Key::ALL {
            let k = K::new(M::COMMAND.plus(M::SHIFT), *key);
            assert_eq!(parse_key(&key_text(&k)), Some(k), "{key:?}");
        }
        assert_eq!(key_text(&K::new(M::ALT, Key::ArrowUp)), "Alt+Up");
        assert_eq!(
            parse_key("ctrl+comma"),
            Some(K::new(M::COMMAND, Key::Comma))
        );
        assert_eq!(parse_key("Ctrl+"), None);
        assert_eq!(parse_key("Ctrl+A+B"), None);
        assert_eq!(parse_key("Hyper+A"), None);
    }

    #[test]
    fn the_users_keys_replace_the_defaults_and_take_a_key_from_its_owner() {
        let mut s = Settings::in_memory();
        let map = keymap(&s);
        // More modifiers first: Ctrl+Shift+Z is tried before Ctrl+Z.
        let pos = |cmd: Command, k: K| map.iter().position(|e| *e == (cmd, k)).unwrap();
        assert!(
            pos(Command::Redo, K::new(M::COMMAND.plus(M::SHIFT), Key::Z))
                < pos(Command::Undo, K::new(M::COMMAND, Key::Z))
        );
        // Give Move the Teach MoveL key: Teach MoveL loses it.
        let teach = K::new(M::COMMAND, Key::T);
        let (losers, saved) = assign(&mut s, Command::Tool(Tool::Move), teach);
        assert!(saved.is_ok());
        assert_eq!(losers, [Command::TeachL]);
        let map = keymap(&s);
        let of = |cmd: Command| -> Vec<K> {
            map.iter()
                .filter(|(c, _)| *c == cmd)
                .map(|(_, k)| *k)
                .collect()
        };
        assert_eq!(of(Command::Tool(Tool::Move)), [teach]);
        assert!(of(Command::TeachL).is_empty());
        // A command with two defaults keeps the other when one is taken.
        let (losers, _) = assign(&mut s, Command::Rewind, K::new(M::COMMAND, Key::Y));
        assert_eq!(losers, [Command::Redo]);
        assert_eq!(
            keymap(&s)
                .iter()
                .filter(|(c, _)| *c == Command::Redo)
                .count(),
            1
        );
        // Unreadable text in the file: the command has no keys, nothing breaks.
        s.set_key("sim.run", Some("Ctrl+Nonsense")).unwrap();
        assert!(keymap(&s).iter().all(|(c, _)| *c != Command::Simulate));
        s.reset_keys().unwrap();
        assert_eq!(keymap(&s), keymap(&Settings::in_memory()));
    }
}
