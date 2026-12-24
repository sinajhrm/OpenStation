//! The user's hooks in the window (M8 stage 5): the moments the window's
//! own paths fire ([`crate::events::emit`], one call per moment: a station,
//! station file or backup that became what is open, a save, a kept run, an
//! export the window writes itself), the hook lines in the Command line,
//! Preferences, Automation, Hooks, and the `aihooks` verification scene.
//! Every change of a hook is a `hook.*` command, shown in the Command line.

use super::OpenStationApp;
use crate::api::Call;
use crate::events::{self, Event, EventKind, Ran, Verdict};
use crate::i18n::{WorkText as W, tw};
use eframe::egui;
use std::path::Path;

/// The hooks section's state.
pub(super) struct HooksUi {
    /// The form: a hook's name, event, run line, tools and blocks.
    name: String,
    event: EventKind,
    run: String,
    when: String,
    blocks: bool,
    /// The last `hook.test`: the hook and what it said.
    pub(super) tested: Option<(String, Vec<String>)>,
    /// Scroll Preferences to this section in the next frames that draw it
    /// (more than one: a window that has just opened sizes itself first).
    pub(super) scroll: u8,
    /// What the section showed in its last frame, a row per hook
    /// ([`crate::hooks::Hook::row`]).
    pub(super) rows: Vec<String>,
    /// How many commands `run_call` is running now: a moment fired inside
    /// one keeps its hooks' lines in `waiting`, shown after the command's
    /// own line.
    in_call: u32,
    /// Hook lines waiting for the command that caused them to be shown.
    waiting: Vec<Ran>,
}

impl Default for HooksUi {
    fn default() -> Self {
        Self {
            name: String::new(),
            event: EventKind::SimulationFinished,
            run: String::new(),
            when: String::new(),
            blocks: false,
            tested: None,
            scroll: 0,
            rows: Vec::new(),
            in_call: 0,
            waiting: Vec::new(),
        }
    }
}

/// A command a hook ran that changed the station or the program: the
/// window's views catch up after it.
fn changed_something(r: &Ran) -> bool {
    r.result.is_ok()
        && r.call
            .as_ref()
            .and_then(|c| crate::api::find(&c.name))
            .is_some_and(|s| s.edits)
}

/// The events a hook can follow, in the order the form offers them.
fn hookable() -> impl Iterator<Item = EventKind> {
    EventKind::ALL.into_iter().filter(|k| k.hookable())
}

impl OpenStationApp {
    /// Tell the moment `ev` from one of the window's own paths: the user's
    /// hooks run (their lines go to the Command line); the verdict says
    /// whether what follows may go on.
    pub(super) fn fire_event(&mut self, ev: &Event) -> Verdict {
        let fired = events::emit(&mut self.automation, Some(&mut self.settings), ev);
        self.after_hook_runs(fired.ran);
        fired.verdict
    }

    /// What the user's hooks ran: the views catch up after a command of
    /// theirs that changed something (with a backup open its fields, the
    /// selection and the reach colours, as when a backup edit ends in the
    /// background; a station's views read it every frame), and the lines go
    /// to the Command line, at once or, inside a command `run_call` runs,
    /// after that command's own line.
    pub(super) fn after_hook_runs(&mut self, ran: Vec<Ran>) {
        if ran.iter().any(changed_something)
            && let Some(cell) = self.automation.state.cell.as_ref()
        {
            self.cell_ui.after_edit(&cell.build);
            self.check_reach();
        }
        if self.hooks_ui.in_call > 0 {
            self.hooks_ui.waiting.extend(ran);
        } else {
            self.show_hook_runs(&ran);
        }
    }

    /// `run_call` starts a command: hook lines wait for its line.
    pub(super) fn hooks_call_started(&mut self) {
        self.hooks_ui.in_call += 1;
    }

    /// `run_call` is done with a command (its line is shown): the hook
    /// lines that waited for it follow, once the outermost command is done.
    pub(super) fn hooks_call_done(&mut self) {
        self.hooks_ui.in_call = self.hooks_ui.in_call.saturating_sub(1);
        if self.hooks_ui.in_call == 0 {
            let waiting = std::mem::take(&mut self.hooks_ui.waiting);
            self.show_hook_runs(&waiting);
        }
    }

    /// The lines of commands the user's hooks ran, in the Command line.
    pub(super) fn show_hook_runs(&mut self, ran: &[Ran]) {
        for r in ran {
            self.console.hook_line(r);
        }
    }

    /// What hooks ran where nothing could show it (before an AI client's
    /// tool call): into the Command line, once.
    pub(super) fn show_unshown_hook_runs(&mut self) {
        let ran = self.automation.hooks.take_unshown();
        self.show_hook_runs(&ran);
    }

    /// The station was replaced by what was opened from `path` (`None`: a
    /// new empty station): `station.opened`. The one place for a `.ostation`
    /// loaded, a controller backup installed (read here or in the
    /// background) and File, New station; never `open_any`, which returns
    /// before a backup read in the background has loaded.
    pub(super) fn after_station_replaced(&mut self, path: Option<&Path>) {
        self.fire_event(&events::opened(path));
    }

    /// `export.before` for an export the window writes itself (with no
    /// engine command of its own yet): whether it may go on. A stop is said
    /// in the status bar.
    pub(super) fn export_may_go_on(&mut self, command: &str, path: &Path) -> bool {
        match self.fire_event(&events::export_before(command, &path.display().to_string())) {
            Verdict::Go => true,
            Verdict::Block { hook, why } => {
                self.status = crate::i18n::fill(tw(W::StatusExportStoppedByHook), &[&hook, &why]);
                false
            }
        }
    }

    /// Preferences, Automation, Hooks: each hook with its event, what it
    /// runs, whether it blocks and is on (On, Test, Edit, Remove), and the
    /// form to add one. Every change is a `hook.*` command (`calls`).
    pub(super) fn hooks_prefs(&mut self, ui: &mut egui::Ui, calls: &mut Vec<Call>) {
        let head = ui
            .strong(tw(W::HooksPrefLabel))
            .on_hover_text(tw(W::HooksPrefTip));
        if self.hooks_ui.scroll > 0 {
            self.hooks_ui.scroll -= 1;
            ui.scroll_to_rect(
                head.rect.expand2(egui::vec2(0.0, 12.0)),
                Some(egui::Align::TOP),
            );
        }
        let (weak, error) = (ui.visuals().weak_text_color(), ui.visuals().error_fg_color);
        let set = self.automation.hooks.clone();
        if let Some(p) = set.problem() {
            ui.add(egui::Label::new(egui::RichText::new(p).small().color(error)).wrap());
        }
        if set.hooks().is_empty() {
            ui.label(
                egui::RichText::new(tw(W::HooksPrefNone))
                    .small()
                    .color(weak),
            );
        }
        let mut rows = Vec::new();
        for h in set.hooks() {
            rows.push(h.row());
            ui.horizontal(|ui| {
                let mut on = h.enabled;
                if ui
                    .checkbox(&mut on, "")
                    .on_hover_text(tw(W::HooksPrefOnTip))
                    .changed()
                {
                    let name = if on { "hook.enable" } else { "hook.disable" };
                    calls.push(Call::new(name).with("name", &h.name));
                }
                ui.strong(&h.name);
                ui.label(egui::RichText::new(h.event.id()).small().monospace());
                if h.blocks {
                    ui.label(
                        egui::RichText::new(tw(W::HooksPrefBlocks))
                            .small()
                            .color(weak),
                    );
                }
                if ui
                    .small_button(tw(W::HooksPrefTest))
                    .on_hover_text(tw(W::HooksPrefTestTip))
                    .clicked()
                {
                    calls.push(Call::new("hook.test").with("name", &h.name));
                }
                if ui
                    .small_button(tw(W::HooksPrefEdit))
                    .on_hover_text(tw(W::HooksPrefEditTip))
                    .clicked()
                {
                    let f = &mut self.hooks_ui;
                    f.name.clone_from(&h.name);
                    f.event = h.event;
                    f.run.clone_from(&h.run);
                    f.when = h.when.clone().unwrap_or_default();
                    f.blocks = h.blocks;
                }
                if ui
                    .small_button(tw(W::HooksPrefRemove))
                    .on_hover_text(tw(W::HooksPrefRemoveTip))
                    .clicked()
                {
                    calls.push(Call::new("hook.remove").with("name", &h.name));
                }
            });
            ui.indent(("hook", h.name.as_str()), |ui| {
                let mut line = crate::api::masked_line(&h.run);
                if let Some(w) = &h.when {
                    line = crate::i18n::fill(tw(W::HooksPrefWhen), &[w, &line]);
                }
                ui.add(egui::Label::new(egui::RichText::new(line).small().monospace()).wrap());
            });
        }
        if let Some((name, said)) = &self.hooks_ui.tested
            && set.get(name).is_some()
        {
            ui.label(
                egui::RichText::new(crate::i18n::fill(tw(W::HooksPrefTested), &[name]))
                    .small()
                    .strong(),
            );
            for r in said {
                ui.add(egui::Label::new(egui::RichText::new(r).small().color(weak)).wrap());
            }
        }
        // The form: add a hook, or change one (the same name replaces it).
        let f = &mut self.hooks_ui;
        egui::Grid::new("hook_form")
            .num_columns(2)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                ui.label(tw(W::HooksPrefName));
                ui.add(egui::TextEdit::singleline(&mut f.name).desired_width(160.0));
                ui.end_row();
                ui.label(tw(W::HooksPrefEvent));
                egui::ComboBox::from_id_salt("hook_event")
                    .selected_text(f.event.id())
                    .show_ui(ui, |ui| {
                        for k in hookable() {
                            ui.selectable_value(&mut f.event, k, k.id());
                        }
                    });
                ui.end_row();
                ui.label(tw(W::HooksPrefRun));
                ui.add(
                    egui::TextEdit::singleline(&mut f.run)
                        .hint_text(tw(W::HooksPrefRunHint))
                        .font(egui::TextStyle::Monospace)
                        .desired_width(260.0),
                );
                ui.end_row();
                let tools = f.event == EventKind::ToolBefore;
                ui.label(tw(W::HooksPrefTools));
                ui.add_enabled(
                    tools,
                    egui::TextEdit::singleline(&mut f.when)
                        .hint_text(tw(W::HooksPrefToolsHint))
                        .desired_width(160.0),
                );
                ui.end_row();
            });
        let can_block = f.event.can_block();
        ui.add_enabled(
            can_block,
            egui::Checkbox::new(&mut f.blocks, tw(W::HooksPrefBlocksBox)),
        )
        .on_hover_text(tw(W::HooksPrefBlocksTip));
        ui.label(
            egui::RichText::new(crate::i18n::fill(
                tw(W::HooksPrefWords),
                &[&f.event
                    .vars()
                    .iter()
                    .map(|v| format!("${{{v}}}"))
                    .collect::<Vec<_>>()
                    .join(", ")],
            ))
            .small()
            .color(weak),
        );
        let ready = !f.name.trim().is_empty() && !f.run.trim().is_empty();
        if ui
            .add_enabled(ready, egui::Button::new(tw(W::HooksPrefAdd)))
            .on_hover_text(tw(W::HooksPrefAddTip))
            .clicked()
        {
            let mut call = Call::new("hook.add")
                .with("name", f.name.trim())
                .with("event", f.event.id())
                .with("run", f.run.trim());
            if f.event == EventKind::ToolBefore && !f.when.trim().is_empty() {
                call = call.with("when", f.when.trim());
            }
            if can_block && f.blocks {
                call = call.with("blocks", true);
            }
            calls.push(call);
        }
        if set.store().is_none() {
            ui.label(
                egui::RichText::new(tw(W::HooksPrefInMemory))
                    .small()
                    .color(weak),
            );
        }
        self.hooks_ui.rows = rows;
    }

    /// After a `hook.*` command ran in the window: a test's answer is kept
    /// for the Preferences section; a hook added clears the form.
    pub(super) fn hooks_after_call(&mut self, call: &Call, result: &crate::api::Outcome) {
        let name = call.name.to_ascii_lowercase();
        if name == "hook.test"
            && let Some(hook) = call.get("name")
        {
            let mut said = vec![result.message.clone()];
            said.extend(result.rows.iter().cloned());
            self.hooks_ui.tested = Some((hook.to_owned(), said));
        } else if name == "hook.add" {
            let f = &mut self.hooks_ui;
            f.name.clear();
            f.run.clear();
            f.when.clear();
            f.blocks = false;
        }
    }

    /// Verification scene `--demo-menu aihooks`: two hooks in memory (a
    /// blocking program check before every export, `measure.list` after
    /// every run), a run of the station, the Command line open with the
    /// hook's line, and Preferences open at Hooks.
    pub(super) fn hooks_demo(&mut self) {
        // Only in verification runs: the user's hooks are never touched.
        if self.automation.hooks.store().is_some() {
            return;
        }
        self.run_calls(vec![
            Call::new("hook.add")
                .with("name", "check-before-export")
                .with("event", "export.before")
                .with("run", "program.check strict=true")
                .with("blocks", true),
            Call::new("hook.add")
                .with("name", "after-run")
                .with("event", "simulation.finished")
                .with("run", "measure.list"),
            Call::new("simulate"),
        ]);
        self.console.open = true;
        self.open_prefs(super::prefs::PrefsPage::Automation);
        self.hooks_ui.scroll = 3;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_form_offers_the_five_hookable_events() {
        let ids: Vec<&str> = hookable().map(EventKind::id).collect();
        assert_eq!(
            ids,
            [
                "station.opened",
                "station.saved",
                "export.before",
                "simulation.finished",
                "tool.before"
            ]
        );
    }
}
