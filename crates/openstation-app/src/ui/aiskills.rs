//! The assistant's skills in the window (M8 stage 5): Preferences, AI,
//! Skills (each skill with where it comes from, on or off, what could not
//! be read; New skill, Open folder, Reload, other assistants' skills), the
//! `/name` entries of the Assistant panel's input, and the `aiskills`
//! verification scene. Every action is an engine command (`ai.skill.*`),
//! shown in the Command line.

use super::OpenStationApp;
use crate::api::Call;
use crate::assistant::skills::Catalog;
use crate::i18n::{WorkText as W, tw};
use eframe::egui;

/// The skills section's state.
#[derive(Default)]
pub(super) struct SkillsUi {
    /// The settings' skills as last read for Preferences (`/` offers the
    /// open chat's: the Assistant panel opens a chat before it shows its
    /// input). Read again only when none are kept: when
    /// Preferences open, after a command that changes them
    /// ([`forgets_skills`]) and on Reload, never every few frames (each read
    /// walks the skills folders and reads every `SKILL.md`).
    catalog: Option<Catalog>,
    /// The window's pass in which Preferences last drew this section: a
    /// later pass that is not the next one opens them again.
    drawn_pass: Option<u64>,
    /// New skill: the name and the description typed.
    new_name: String,
    new_desc: String,
    /// Scroll Preferences to this section once.
    pub(super) scroll: bool,
    /// What the section showed in its last frame: a row per skill
    /// ([`crate::api::skill_row`]), its notes, the problems.
    pub(super) rows: Vec<String>,
}

/// The skills the user may use whose name starts with what is typed after
/// `/` (while the name is still being typed): each name and its
/// description, short.
pub(super) fn slash_matches(input: &str, catalog: Option<&Catalog>) -> Vec<(String, String)> {
    let (Some(typed), Some(c)) = (input.strip_prefix('/'), catalog) else {
        return Vec::new();
    };
    if typed.contains(char::is_whitespace) {
        return Vec::new();
    }
    c.usable()
        .filter(|s| s.name.starts_with(typed))
        .map(|s| (s.name.clone(), crate::assistant::short(&s.description, 200)))
        .collect()
}

/// `/name args` naming a skill the user may use: the `ai.skill.use` call it
/// stands for; `None` for any other text (it goes to the model as written).
pub(super) fn slash_call(text: &str, catalog: Option<&Catalog>) -> Option<Call> {
    let rest = text.trim().strip_prefix('/')?;
    let (name, args) = rest
        .split_once(char::is_whitespace)
        .map_or((rest, ""), |(n, a)| (n, a.trim()));
    catalog?.usable().find(|s| s.name == name)?;
    let call = Call::new("ai.skill.use").with("name", name);
    Some(if args.is_empty() {
        call
    } else {
        call.with("args", args)
    })
}

/// After this command the skills the window keeps are read again: it may
/// have added one, switched one or changed which folders are read.
pub(super) fn forgets_skills(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "ai.skill.new" | "ai.skill.enable" | "ai.skill.disable" | "ai.skill.reload"
    )
}

impl OpenStationApp {
    /// The window keeps no skills: the next that needs them reads them.
    pub(super) fn forget_skills(&mut self) {
        self.assist.skills.catalog = None;
    }

    /// Preferences, AI, Skills.
    pub(super) fn skills_prefs(&mut self, ui: &mut egui::Ui) {
        let head = ui
            .strong(tw(W::SkillsPrefLabel))
            .on_hover_text(tw(W::SkillsPrefTip));
        if std::mem::take(&mut self.assist.skills.scroll) {
            ui.scroll_to_rect(
                head.rect.expand2(egui::vec2(0.0, 12.0)),
                Some(egui::Align::TOP),
            );
        }
        // Read when Preferences open (this section was not drawn in the
        // pass before) or when none are kept; else as kept.
        let pass = ui.ctx().cumulative_pass_nr();
        let opened = self
            .assist
            .skills
            .drawn_pass
            .is_none_or(|p| pass > p.saturating_add(1));
        self.assist.skills.drawn_pass = Some(pass);
        let catalog = match self.assist.skills.catalog.take() {
            Some(c) if !opened => c,
            _ => self.settings.ai.skill_catalog(),
        };
        let mut calls: Vec<Call> = Vec::new();
        let mut rows: Vec<String> = Vec::new();
        let mut others = self.settings.ai.skills.other;
        if ui
            .checkbox(&mut others, tw(W::SkillsPrefOthers))
            .on_hover_text(tw(W::SkillsPrefOthersTip))
            .changed()
        {
            calls.push(Call::new("ai.skill.reload").with("others", others));
        }
        if catalog.skills.is_empty() {
            ui.label(egui::RichText::new(tw(W::SkillsPrefNone)).small().weak());
        }
        let (warn, error) = (ui.visuals().warn_fg_color, ui.visuals().error_fg_color);
        for s in &catalog.skills {
            ui.horizontal(|ui| {
                let mut on = s.enabled;
                if ui
                    .checkbox(&mut on, "")
                    .on_hover_text(tw(W::SkillsPrefOnTip))
                    .changed()
                {
                    let name = if on {
                        "ai.skill.enable"
                    } else {
                        "ai.skill.disable"
                    };
                    calls.push(Call::new(name).with("name", &s.name));
                }
                ui.strong(&s.name);
                ui.label(egui::RichText::new(s.source.word()).small().weak());
            });
            ui.indent(("skill", s.name.as_str()), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(&s.description).small()).wrap());
                for n in &s.notes {
                    ui.add(egui::Label::new(egui::RichText::new(n).small().color(warn)).wrap());
                }
            });
            rows.push(crate::api::skill_row(s));
            rows.extend(s.notes.iter().map(|n| format!("  note: {n}")));
        }
        for p in &catalog.problems {
            ui.add(egui::Label::new(egui::RichText::new(p).small().color(error)).wrap());
            rows.push(format!("problem: {p}"));
        }
        let folder = self.settings.ai.skills_dir();
        if folder.is_none() {
            ui.label(
                egui::RichText::new(tw(W::SkillsPrefInMemory))
                    .small()
                    .weak(),
            );
        }
        let ui_state = &mut self.assist.skills;
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut ui_state.new_name)
                    .hint_text(tw(W::SkillsPrefNewName))
                    .desired_width(130.0),
            );
            ui.add(
                egui::TextEdit::singleline(&mut ui_state.new_desc)
                    .hint_text(tw(W::SkillsPrefNewDesc))
                    .desired_width(200.0),
            );
            let ready = folder.is_some()
                && !ui_state.new_name.trim().is_empty()
                && !ui_state.new_desc.trim().is_empty();
            if ui
                .add_enabled(ready, egui::Button::new(tw(W::SkillsPrefNew)))
                .on_hover_text(tw(W::SkillsPrefNewTip))
                .clicked()
            {
                calls.push(
                    Call::new("ai.skill.new")
                        .with("name", ui_state.new_name.trim())
                        .with("description", ui_state.new_desc.trim()),
                );
                ui_state.new_name.clear();
                ui_state.new_desc.clear();
            }
        });
        ui.horizontal(|ui| {
            if ui
                .add_enabled(folder.is_some(), egui::Button::new(tw(W::SkillsPrefFolder)))
                .on_hover_text(tw(W::SkillsPrefFolderTip))
                .clicked()
            {
                calls.push(Call::new("ai.skill.folder"));
            }
            if ui
                .button(tw(W::SkillsPrefReload))
                .on_hover_text(tw(W::SkillsPrefReloadTip))
                .clicked()
            {
                calls.push(Call::new("ai.skill.reload"));
            }
        });
        self.assist.skills.rows = rows;
        // Kept for the next frame; read again once the calls ran.
        self.assist.skills.catalog = Some(catalog);
        if !calls.is_empty() {
            self.forget_skills();
            self.run_calls(calls);
        }
    }

    /// Verification scene `--demo-menu aiskills`: the assistant loads a
    /// built-in skill (a scripted provider, no network), its tool row in the
    /// Assistant panel, and Preferences open at Skills. In memory only.
    pub(super) fn skills_demo(&mut self) {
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
        self.settings.ai.mode = crate::settings::PermissionMode::Auto;
        let script = vec![
            super::assistant::canned_turn(
                "A plate is to be programmed: load the plate skill first.",
                "",
                Some((
                    "toolu_1",
                    crate::assistant::skills::SKILL_TOOL,
                    mcp::json!({"name": "openstation-plate"}),
                )),
            ),
            super::assistant::canned_turn(
                "",
                "The plate skill is loaded. Next: describe the plate, program it with \
                 plate.program, then simulate and check reach.",
                None,
            ),
        ];
        self.set_assistant_transport(std::sync::Arc::new(super::assistant::Canned(
            std::sync::Mutex::new(script),
        )));
        self.focus_dock_panel(super::dock::DockPanel::Assistant);
        self.open_prefs(super::prefs::PrefsPage::Skills);
        self.assist.skills.scroll = true;
        let _ = self.run_call(&Call::new("ai.ask").with("text", "Program the plate."));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn slash_names_a_skill_the_user_may_use() {
        let c = crate::assistant::skills::scan(None, None, false, &BTreeSet::new());
        let m = slash_matches("/openstation-p", Some(&c));
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].0, "openstation-plate");
        assert!(slash_matches("/openstation-plate now", Some(&c)).is_empty());
        assert!(slash_matches("openstation", Some(&c)).is_empty());
        assert!(slash_matches("/o", None).is_empty());
        let call = slash_call("/openstation-plate  the top plate ", Some(&c)).unwrap();
        assert_eq!(call.name, "ai.skill.use");
        assert_eq!(call.get("name"), Some("openstation-plate"));
        assert_eq!(call.get("args"), Some("the top plate"));
        assert_eq!(
            slash_call("/openstation-reach", Some(&c))
                .unwrap()
                .get("args"),
            None
        );
        // Anything else goes to the model as written.
        assert!(slash_call("/no-such-skill x", Some(&c)).is_none());
        assert!(slash_call("plain words", Some(&c)).is_none());
        // A skill switched off is not offered.
        let off: BTreeSet<String> = ["openstation-plate".to_owned()].into_iter().collect();
        let c = crate::assistant::skills::scan(None, None, false, &off);
        assert!(slash_call("/openstation-plate", Some(&c)).is_none());
        assert!(slash_matches("/openstation-p", Some(&c)).is_empty());
    }
}
