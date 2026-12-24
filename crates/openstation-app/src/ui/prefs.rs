//! The Preferences window: the categories on the left under a search box,
//! one page at a time on the right, its settings in groups (the user's
//! choice of layout, 2026-12-24). The settings are drawn by the functions
//! of their features (`theme_choices`, `navigation_prefs`, `lines_prefs`,
//! `measure_prefs`, `hooks_prefs`, `assistant_prefs`, `skills_prefs`,
//! `memory_prefs`, `mcp_prefs`, `ext_prefs`); this file arranges them and
//! draws the few that have no file of their own: the interface size, the
//! tool's trace after a run, the local API and the log's detail.

use eframe::egui;

use super::OpenStationApp;
use super::shell::fill;
use crate::api::Call;
use crate::i18n::{EditText as E, WorkText as W, te, tw};
use crate::settings::SCALE_RANGE;

/// The pages, in the order the sidebar lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PrefsPage {
    /// Theme, accent colour, interface size.
    #[default]
    Appearance,
    /// 3D lines, the tool's trace after a run.
    View,
    /// Mouse navigation, keyboard shortcuts.
    Input,
    /// The Measure tool's units and decimals.
    Measuring,
    /// The local API, hooks.
    Automation,
    /// The assistant: network, providers, keys, models, budgets.
    Ai,
    /// The assistant's skills and memory.
    Skills,
    /// AI applications on this computer (MCP).
    Apps,
    /// Python extensions, the log's detail.
    Developer,
}

impl PrefsPage {
    /// Every page, in the sidebar's order.
    pub(crate) const ALL: [Self; 9] = [
        Self::Appearance,
        Self::View,
        Self::Input,
        Self::Measuring,
        Self::Automation,
        Self::Ai,
        Self::Skills,
        Self::Apps,
        Self::Developer,
    ];

    /// The page's name in the sidebar and over the page.
    pub(crate) fn title(self) -> &'static str {
        tw(match self {
            Self::Appearance => W::PrefsAppearance,
            Self::View => W::PrefsView,
            Self::Input => W::PrefsInput,
            Self::Measuring => W::PrefsMeasuring,
            Self::Automation => W::PrefsAutomation,
            Self::Ai => W::PrefsAi,
            Self::Skills => W::PrefsSkills,
            Self::Apps => W::PrefsApps,
            Self::Developer => W::PrefsDeveloper,
        })
    }

    /// One line under the page's name: what the page is for.
    fn blurb(self) -> &'static str {
        tw(match self {
            Self::Appearance => W::PrefsAppearanceBlurb,
            Self::View => W::PrefsViewBlurb,
            Self::Input => W::PrefsInputBlurb,
            Self::Measuring => W::PrefsMeasuringBlurb,
            Self::Automation => W::PrefsAutomationBlurb,
            Self::Ai => W::PrefsAiBlurb,
            Self::Skills => W::PrefsSkillsBlurb,
            Self::Apps => W::PrefsAppsBlurb,
            Self::Developer => W::PrefsDeveloperBlurb,
        })
    }

    /// What a search finds the page by besides its name and its line: the
    /// names of its groups and of their main settings.
    fn words(self) -> &'static [W] {
        match self {
            Self::Appearance => &[W::ThemeLabel, W::AccentLabel, W::ScaleLabel, W::ScaleHint],
            Self::View => &[W::LinesPrefTitle, W::LinesPrefHint, W::TracePrefLabel],
            Self::Input => &[W::NavPrefLabel, W::KeysLabel, W::PrefsKeysHint],
            Self::Measuring => &[W::MeasurePrefTitle, W::MeasureUnits, W::MeasureAngles],
            Self::Automation => &[W::ApiPrefLabel, W::ApiPrefOn, W::HooksPrefLabel],
            Self::Ai => &[W::AiPrefLabel, W::AiEnable],
            Self::Skills => &[W::SkillsPrefLabel, W::MemoryPrefLabel],
            Self::Apps => &[W::McpPrefLabel, W::McpPrefOn],
            Self::Developer => &[W::DevPrefLabel, W::DevPrefOn, W::LogPrefLabel],
        }
    }

    /// Whether the search `query` (trimmed, lower case) finds this page.
    fn matches(self, query: &str) -> bool {
        query.is_empty()
            || [self.title(), self.blurb()]
                .into_iter()
                .chain(self.words().iter().map(|w| tw(*w)))
                .any(|t| t.to_lowercase().contains(query))
    }

    /// The page's short name: `appearance`, `view`, `input`, `measuring`,
    /// `automation`, `ai`, `skills`, `apps`, `developer`.
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Appearance => "appearance",
            Self::View => "view",
            Self::Input => "input",
            Self::Measuring => "measuring",
            Self::Automation => "automation",
            Self::Ai => "ai",
            Self::Skills => "skills",
            Self::Apps => "apps",
            Self::Developer => "developer",
        }
    }

    /// The page of a short name ([`PrefsPage::id`]).
    pub(crate) fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }
}

/// What the window keeps while it is open and between openings.
#[derive(Debug, Default)]
pub(crate) struct PrefsUi {
    /// The page shown.
    pub(crate) page: PrefsPage,
    /// What is typed in the search box.
    search: String,
}

/// A group of settings: a rounded, lightly filled frame. Its first line
/// is the group's name in bold.
fn group<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    super::kit::card(ui, "", add)
}

/// A group's name, with a short line under it.
fn heading(ui: &mut egui::Ui, title: &str, hint: Option<&str>) {
    ui.strong(title);
    if let Some(hint) = hint {
        ui.label(egui::RichText::new(hint).small().weak());
    }
    ui.add_space(2.0);
}

/// A page in the sidebar: a full-width row, filled with the accent when it
/// is the page shown.
fn page_button(ui: &mut egui::Ui, title: &str, on: bool) -> egui::Response {
    let size = egui::vec2(ui.available_width(), 30.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let v = ui.visuals();
    let fill = if on {
        v.selection.bg_fill
    } else if response.hovered() {
        v.widgets.hovered.weak_bg_fill
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter()
        .rect_filled(rect, egui::CornerRadius::same(6), fill);
    let color = if on {
        v.strong_text_color()
    } else {
        v.text_color()
    };
    ui.painter().text(
        rect.left_center() + egui::vec2(10.0, 0.0),
        egui::Align2::LEFT_CENTER,
        title,
        egui::TextStyle::Button.resolve(ui.style()),
        color,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

impl OpenStationApp {
    /// Open Preferences at `page` (the menus, the ribbon, the assistant's
    /// buttons, the verification scenes).
    pub(super) fn open_prefs(&mut self, page: PrefsPage) {
        self.show_preferences = true;
        self.prefs.page = page;
        self.prefs.search.clear();
    }

    /// The Preferences window, while it is open. True when Keyboard
    /// shortcuts was asked for.
    pub(super) fn preferences_window(&mut self, ctx: &egui::Context) -> bool {
        let mut open = true;
        let mut keys = false;
        let mut api_calls: Vec<Call> = Vec::new();
        let screen = ctx.content_rect();
        // Most of the screen, as the old window's list took 80 % of its
        // height.
        let size = egui::vec2(
            (screen.width() * 0.7).clamp(560.0, 980.0),
            (screen.height() * 0.85).max(380.0),
        );
        let query = self.prefs.search.trim().to_lowercase();
        let shown: Vec<PrefsPage> = PrefsPage::ALL
            .into_iter()
            .filter(|p| p.matches(&query))
            .collect();
        if let Some(first) = shown.first()
            && !shown.contains(&self.prefs.page)
        {
            self.prefs.page = *first;
        }
        egui::Window::new(tw(W::PreferencesTitle))
            .id(egui::Id::unique("preferences_window"))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size(size)
            .min_width(560.0)
            .min_height(380.0)
            .default_pos(screen.center())
            .pivot(egui::Align2::CENTER_CENTER)
            .show(ctx, |ui| {
                egui::Panel::left("prefs_pages")
                    .resizable(false)
                    .exact_size(196.0)
                    .show(ui, |ui| self.prefs_sidebar(ui, &shown));
                egui::CentralPanel::default().show(ui, |ui| {
                    if shown.is_empty() {
                        ui.add_space(24.0);
                        ui.vertical_centered(|ui| ui.weak(tw(W::PrefsNoMatch)));
                        return;
                    }
                    self.prefs_page(ui, ctx, &mut keys, &mut api_calls);
                });
            });
        self.show_preferences = open;
        if !api_calls.is_empty() {
            // The window starts or stops the listener after each
            // (`restart_api`).
            self.run_calls(api_calls);
        }
        keys
    }

    /// The left side: the search box, the pages it finds, and where the
    /// settings are kept.
    fn prefs_sidebar(&mut self, ui: &mut egui::Ui, shown: &[PrefsPage]) {
        ui.add_space(4.0);
        ui.add(
            egui::TextEdit::singleline(&mut self.prefs.search)
                .hint_text(tw(W::PrefsSearchHint))
                .desired_width(f32::INFINITY),
        );
        ui.add_space(8.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        for page in shown {
            let on = self.prefs.page == *page;
            if page_button(ui, page.title(), on).clicked() {
                self.prefs.page = *page;
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(egui::RichText::new(tw(W::SettingsWhere)).small().weak()).wrap(),
            );
            ui.add(egui::Label::new(egui::RichText::new(tw(W::PrefsSaved)).small().weak()).wrap());
        });
    }

    /// The right side: the page's name, its line, and its groups.
    fn prefs_page(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        keys: &mut bool,
        api_calls: &mut Vec<Call>,
    ) {
        let page = self.prefs.page;
        ui.add_space(2.0);
        ui.label(egui::RichText::new(page.title()).heading().strong());
        ui.add(egui::Label::new(egui::RichText::new(page.blurb()).weak()).wrap());
        ui.add_space(8.0);
        egui::ScrollArea::vertical()
            .id_salt(("prefs_page", page.id()))
            .auto_shrink([false, false])
            .show(ui, |ui| match page {
                PrefsPage::Appearance => {
                    group(ui, |ui| {
                        heading(ui, tw(W::ThemeLabel), None);
                        self.theme_choices(ui);
                    });
                    group(ui, |ui| self.scale_prefs(ui, ctx));
                }
                PrefsPage::View => {
                    group(ui, |ui| self.lines_prefs(ui));
                    group(ui, |ui| self.trace_prefs(ui, ctx));
                }
                PrefsPage::Input => {
                    group(ui, |ui| self.navigation_prefs(ui, ctx));
                    group(ui, |ui| {
                        heading(ui, tw(W::KeysLabel), Some(tw(W::PrefsKeysHint)));
                        if ui.button(te(E::MenuShortcuts)).clicked() {
                            *keys = true;
                        }
                    });
                }
                PrefsPage::Measuring => {
                    group(ui, |ui| self.measure_prefs(ui));
                }
                PrefsPage::Automation => {
                    group(ui, |ui| self.api_prefs(ui, ctx, api_calls));
                    // Every change a `hook.*` command (M8-5b2).
                    group(ui, |ui| self.hooks_prefs(ui, api_calls));
                }
                PrefsPage::Ai => {
                    group(ui, |ui| self.assistant_prefs(ui));
                }
                PrefsPage::Skills => {
                    group(ui, |ui| self.skills_prefs(ui));
                    // The assistant's memory (M8-5a2).
                    group(ui, |ui| self.memory_prefs(ui));
                }
                PrefsPage::Apps => {
                    group(ui, |ui| self.mcp_prefs(ui));
                }
                PrefsPage::Developer => {
                    group(ui, |ui| self.ext_prefs(ui));
                    group(ui, |ui| self.log_prefs(ui, api_calls));
                }
            });
    }

    /// The interface size.
    fn scale_prefs(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        heading(ui, tw(W::ScaleLabel), Some(tw(W::ScaleHint)));
        let mut pct = self.settings.scale() * 100.0;
        ui.spacing_mut().slider_width = 280.0;
        let changed = ui
            .add(
                super::kit::slider(&mut pct, SCALE_RANGE.0 * 100.0..=SCALE_RANGE.1 * 100.0)
                    .step_by(5.0)
                    .suffix(" %"),
            )
            .drag_stopped();
        if changed {
            self.change_settings(ctx, |s| s.set_scale(pct / 100.0));
        }
    }

    /// What stays of the tool's path after a run.
    fn trace_prefs(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        heading(ui, tw(W::TracePrefLabel), None);
        let mut mode = self.settings.trace();
        ui.horizontal_wrapped(|ui| {
            for m in crate::settings::TraceMode::ALL {
                ui.radio_value(&mut mode, m, super::simman::trace_mode_label(m))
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
                    super::kit::num(&mut fade)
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
    }

    /// Other programs on this computer may drive the window: through the
    /// engine (`api.serve`), which the network guard follows.
    fn api_prefs(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, api_calls: &mut Vec<Call>) {
        heading(ui, tw(W::ApiPrefLabel), None);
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
                .add(super::kit::num(&mut port).range(1024..=65535))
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
                            &s.file()
                                .map_or_else(String::new, |p| p.display().to_string()),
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
    }

    /// How much the log keeps: through the engine (`log.level`).
    fn log_prefs(&mut self, ui: &mut egui::Ui, api_calls: &mut Vec<Call>) {
        ui.strong(tw(W::LogPrefLabel))
            .on_hover_text(tw(W::LogPrefTip));
        ui.label(egui::RichText::new(tw(W::LogPrefTip)).small().weak());
        ui.add_space(2.0);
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
    }
}

#[cfg(test)]
mod tests {
    use super::PrefsPage;

    #[test]
    fn every_page_has_its_own_short_name_and_comes_back_from_it() {
        for page in PrefsPage::ALL {
            assert_eq!(PrefsPage::from_id(page.id()), Some(page));
            assert!(!page.title().is_empty() && !page.blurb().is_empty());
        }
        let mut ids: Vec<&str> = PrefsPage::ALL.iter().map(|p| p.id()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), PrefsPage::ALL.len());
        assert_eq!(PrefsPage::from_id("nowhere"), None);
    }

    #[test]
    fn search_finds_a_page_by_its_groups_not_only_its_name() {
        assert!(PrefsPage::Developer.matches("log"));
        assert!(PrefsPage::Automation.matches("hooks"));
        assert!(PrefsPage::Appearance.matches("accent"));
        assert!(!PrefsPage::Appearance.matches("hooks"));
        assert!(PrefsPage::ALL.iter().all(|p| p.matches("")));
    }
}
