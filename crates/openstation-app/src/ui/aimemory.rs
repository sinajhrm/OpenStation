//! The assistant's memory in the window (M8 stage 5): the Memory view of
//! the Assistant panel and Preferences, AI, Memory (two editors, yours and
//! the open station's, with Save; the memory folder), the Remember card's
//! answer, and the `airemember` verification scene. Every change is an
//! engine command (`ai.memory.*`), shown in the Command line.

use super::OpenStationApp;
use super::shell::fill;
use crate::api::Call;
use crate::assistant::memory::{self, Proposal, Scope};
use crate::i18n::{WorkText as W, tw};
use eframe::egui;
use mcp::ToolResult;
use std::path::PathBuf;

/// The editors' texts as read, and as being edited.
struct Loaded {
    /// The station they were read for (none: never saved).
    station: Option<PathBuf>,
    /// Yours and the station's, as read.
    read: [String; 2],
    /// Yours and the station's, as being edited.
    edit: [String; 2],
}

/// The memory editors' state (the Assistant panel's Memory view and
/// Preferences share it).
#[derive(Default)]
pub(super) struct MemoryUi {
    /// The Assistant panel shows the Memory view.
    pub(super) open: bool,
    /// The texts; `None`: read them again (when the editors show next).
    loaded: Option<Loaded>,
    /// Scroll Preferences to this section once.
    pub(super) scroll: bool,
}

/// After this command the editors read the memory again.
pub(super) fn changes_memory(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(
        name.as_str(),
        "ai.memory.add" | "ai.memory.forget" | "ai.memory.set" | "save" | "open"
    )
}

/// The index of a scope in the editors' pairs.
fn slot(scope: Scope) -> usize {
    match scope {
        Scope::User => 0,
        Scope::Station => 1,
    }
}

impl OpenStationApp {
    /// The editors read the memory again when they show next.
    pub(super) fn forget_memory_editors(&mut self) {
        self.assist.memory.loaded = None;
    }

    /// The editors' texts, read when none are kept or when another station
    /// is open than the one they were read for (never every frame: each
    /// read opens the memory files).
    fn memory_loaded(&mut self) -> &mut Loaded {
        let station = memory::station_of(&self.automation.state);
        let stale = self
            .assist
            .memory
            .loaded
            .as_ref()
            .is_none_or(|l| l.station != station);
        if stale {
            let m = self.settings.ai.memory_place().load(station.as_deref());
            let read = [m.user.clone(), m.text(Scope::Station).to_owned()];
            self.assist.memory.loaded = Some(Loaded {
                station,
                edit: read.clone(),
                read,
            });
        }
        self.assist.memory.loaded.get_or_insert_with(|| Loaded {
            station: None,
            read: Default::default(),
            edit: Default::default(),
        })
    }

    /// The two editors with Save (`salt` keeps the panel's and Preferences'
    /// widgets apart): the calls Save asks for.
    fn memory_editors(&mut self, ui: &mut egui::Ui, salt: &str) -> Vec<Call> {
        let loaded = self.memory_loaded();
        let station = loaded.station.clone();
        let mut calls = Vec::new();
        let (warn, weak) = (ui.visuals().warn_fg_color, ui.visuals().weak_text_color());
        for scope in Scope::ALL {
            let i = slot(scope);
            let label = match (scope, station.as_ref().and_then(|s| s.file_name())) {
                (Scope::User, _) => tw(W::MemoryYou).to_owned(),
                (Scope::Station, Some(name)) => {
                    fill(tw(W::MemoryStation), &[&name.to_string_lossy()])
                }
                (Scope::Station, None) => {
                    ui.strong(tw(W::MemoryStationNone));
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(tw(W::MemoryStationUnsaved))
                                .small()
                                .weak(),
                        )
                        .wrap(),
                    );
                    continue;
                }
            };
            let n = loaded.edit[i].trim().chars().count();
            ui.horizontal(|ui| {
                ui.strong(label);
                let (said, color) = if n > memory::MAX_SENT {
                    (
                        fill(
                            tw(W::MemoryCountOver),
                            &[&n.to_string(), &memory::MAX_SENT.to_string()],
                        ),
                        warn,
                    )
                } else {
                    (
                        fill(
                            tw(W::MemoryCount),
                            &[&n.to_string(), &memory::MAX_SENT.to_string()],
                        ),
                        weak,
                    )
                };
                ui.label(egui::RichText::new(said).small().color(color));
            });
            ui.add(
                egui::TextEdit::multiline(&mut loaded.edit[i])
                    .id_salt(("memory_editor", salt, scope.word()))
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .hint_text(tw(W::MemoryHint)),
            );
        }
        ui.label(egui::RichText::new(tw(W::MemorySentNote)).small().weak());
        let changed: Vec<Scope> = Scope::ALL
            .into_iter()
            .filter(|s| loaded.edit[slot(*s)].trim() != loaded.read[slot(*s)].trim())
            .filter(|s| *s == Scope::User || station.is_some())
            .collect();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!changed.is_empty(), egui::Button::new(tw(W::MemorySave)))
                .on_hover_text(tw(W::MemorySaveTip))
                .clicked()
            {
                for s in &changed {
                    calls.push(
                        Call::new("ai.memory.set")
                            .with("scope", s.word())
                            .with("text", loaded.edit[slot(*s)].trim()),
                    );
                }
            }
            if ui
                .add_enabled(!changed.is_empty(), egui::Button::new(tw(W::MemoryRevert)))
                .on_hover_text(tw(W::MemoryRevertTip))
                .clicked()
            {
                loaded.edit = loaded.read.clone();
            }
        });
        calls
    }

    /// The Assistant panel's Memory view (the header's Memory button).
    pub(super) fn memory_view(&mut self, ui: &mut egui::Ui) {
        let mut back = false;
        ui.horizontal(|ui| {
            ui.strong(tw(W::MemoryTitle));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(tw(W::AssistBack)).clicked() {
                    back = true;
                }
            });
        });
        let mut calls = Vec::new();
        egui::ScrollArea::vertical()
            .id_salt("assistant_memory")
            .show(ui, |ui| {
                calls = self.memory_editors(ui, "panel");
            });
        if back {
            self.assist.memory.open = false;
        }
        if !calls.is_empty() {
            self.forget_memory_editors();
            self.run_calls(calls);
        }
    }

    /// Preferences, AI, Memory: the same editors, and the memory folder.
    pub(super) fn memory_prefs(&mut self, ui: &mut egui::Ui) {
        let head = ui
            .strong(tw(W::MemoryPrefLabel))
            .on_hover_text(tw(W::MemoryPrefTip));
        if std::mem::take(&mut self.assist.memory.scroll) {
            ui.scroll_to_rect(
                head.rect.expand2(egui::vec2(0.0, 12.0)),
                Some(egui::Align::TOP),
            );
        }
        let mut calls = self.memory_editors(ui, "prefs");
        let folder = self.settings.ai.memory_place().folder();
        if folder.is_none() {
            ui.label(
                egui::RichText::new(tw(W::MemoryPrefInMemory))
                    .small()
                    .weak(),
            );
        }
        if ui
            .add_enabled(folder.is_some(), egui::Button::new(tw(W::MemoryPrefFolder)))
            .on_hover_text(tw(W::MemoryPrefFolderTip))
            .clicked()
        {
            calls.push(Call::new("ai.memory.folder"));
        }
        if !calls.is_empty() {
            self.forget_memory_editors();
            self.run_calls(calls);
        }
    }

    /// The Remember card's answer: Keep runs the engine's memory command
    /// (shown in the Command line) for the station the change was asked
    /// about; Skip writes nothing. What the model is told.
    pub(super) fn remember_answer(&mut self, p: &Proposal, keep: bool) -> ToolResult {
        if !keep {
            self.status = fill(tw(W::AssistRememberSkipped), &[&p.describe()]);
            return ToolResult::text(format!(
                "The user chose not to remember this; nothing was written (it would {}).",
                p.describe()
            ));
        }
        if p.scope == Scope::Station && memory::station_of(&self.automation.state) != p.station {
            return ToolResult::error(
                "not written: another station is open now than the one this was asked about",
            );
        }
        match self.run_call(&p.call()) {
            Ok(_) => {
                self.assistant_memory_known(p.scope);
                self.forget_memory_editors();
                self.status = fill(tw(W::AssistRememberKept), &[&p.did()]);
                ToolResult::text(format!(
                    "Written: {}. The user can change it under Memory.",
                    p.did()
                ))
            }
            Err(e) => ToolResult::error(format!("not written: {}", e.message)),
        }
    }

    /// Verification scene `--demo-menu airemember`: in Ask mode the
    /// assistant asks to remember a rule of the user's (a scripted provider,
    /// no network); its Remember card waits. In memory only.
    pub(super) fn memory_demo(&mut self) {
        // Only in verification runs: the user's providers are never touched.
        if !self.settings.ai.in_memory_only() {
            return;
        }
        let _ = self.settings.set_ai_enabled(true);
        netguard::set_policy(self.settings.net_policy());
        let mut p = ai_core::providers::presets().remove(0).provider;
        p.id = "demo".to_owned();
        p.auth = ai_core::providers::Auth::None;
        self.settings.ai.providers = vec![p.clone()];
        self.settings.ai.default = Some(p.id);
        self.settings.ai.mode = crate::settings::PermissionMode::Ask;
        let script = vec![
            super::assistant::canned_turn(
                "The user wants this kept for every plate: ask to remember it.",
                "",
                Some((
                    "toolu_1",
                    memory::MEMORY_WRITE_TOOL,
                    mcp::json!({"scope": "user", "op": "add", "text": "Lead-ins on plates are 5 mm."}),
                )),
            ),
            super::assistant::canned_turn(
                "",
                "Noted: lead-ins on plates are 5 mm, in every new chat.",
                None,
            ),
        ];
        self.set_assistant_transport(std::sync::Arc::new(super::assistant::Canned(
            std::sync::Mutex::new(script),
        )));
        self.focus_dock_panel(super::dock::DockPanel::Assistant);
        let _ = self
            .run_call(&Call::new("ai.ask").with("text", "Remember: lead-ins on plates are 5 mm."));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_editors_read_again_after_a_memory_command() {
        for name in [
            "ai.memory.add",
            "AI.MEMORY.SET",
            "ai.memory.forget",
            "save",
            "open",
        ] {
            assert!(changes_memory(name), "{name}");
        }
        for name in ["ai.memory.show", "ai.memory.folder", "ai.skill.list"] {
            assert!(!changes_memory(name), "{name}");
        }
    }
}
