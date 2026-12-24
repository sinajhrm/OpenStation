//! The first run (docs/decisions.md, package REL-a5): the welcome card,
//! the hint strip under the ribbon after the sample opens, and the
//! window's title for a sample that is not saved anywhere yet.
//!
//! The card shows when the window starts while the preference `welcome`
//! is on (on by default), and from Help, Welcome. Verification runs
//! (`--smoke`, `--smoke-shot`, the window tests) keep their preferences in
//! memory and show it only for `--demo-menu welcome`. Its buttons run what
//! the File menu runs: Open the sample station is `sample.open`, New
//! station and Open… are the menu's commands, a recent file is
//! `recent.open n=`; "Show this at start" is `welcome show=`. The card is
//! an egui window, a layer of its own over the 3D view, so it is painted
//! over the scene whatever the order of the calls (the scene's paint
//! callback lies in the central panel's layer underneath).
//!
//! After the sample opens, a strip under the ribbon says to press Run and
//! the ribbon's Run buttons are outlined in the accent colour until the
//! first run finishes; then the strip gives the cycle time and what to
//! try next, and the preference goes off (`welcome show=false`; also when
//! the strip was closed before that run), so the card does not come back
//! at the next start.

use super::shell::{Command, fill};
use super::{OpenStationApp, SmokeMode};
use crate::api::Call;
use crate::i18n::{WorkText as W, tw};
use crate::samples::SampleId;
use eframe::egui;

/// How many recent files the card lists at most.
const RECENT_ON_CARD: usize = 5;

/// What the hint strip says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Hint {
    /// The sample is open and has not run: press Run.
    PressRun,
    /// The first run finished, in this many seconds of robot time.
    Done(f64),
}

/// The card, the hint and what is known about an open sample.
#[derive(Debug, Default)]
pub(super) struct WelcomeUi {
    /// The card is up.
    pub(super) open: bool,
    /// The card's first button takes the keyboard focus at its next frame
    /// (Enter then opens the sample).
    focus_first: bool,
    /// The card's own check box ran `welcome`: the card stays up.
    keep_open: bool,
    /// What is open is this bundled sample, not saved anywhere yet (the
    /// title says so until it is saved).
    pub(super) sample: Option<SampleId>,
    /// The strip under the ribbon.
    pub(super) hint: Option<Hint>,
    /// PlasmaCut-01 opened and has not finished a run without error yet:
    /// its first run turns the card off (`welcome show=false`), whether the
    /// strip is still shown or was closed.
    first_run_waits: bool,
    /// The unsaved-work question was answered for this `sample.open`: it
    /// runs without asking again, also when it waits in the command queue
    /// behind a background task.
    answered: Option<Call>,
}

/// A button of the card: large, the first one filled with the accent.
fn card_button(ui: &mut egui::Ui, text: &str, primary: bool) -> egui::Response {
    let size = egui::vec2(196.0, 44.0);
    let label = egui::RichText::new(text).size(15.0);
    if primary {
        let v = ui.visuals();
        let (fill, color) = (v.selection.bg_fill, v.strong_text_color());
        ui.add(
            egui::Button::new(label.strong().color(color))
                .fill(fill)
                .min_size(size)
                .corner_radius(egui::CornerRadius::same(6)),
        )
    } else {
        ui.add(
            egui::Button::new(label)
                .min_size(size)
                .corner_radius(egui::CornerRadius::same(6)),
        )
    }
}

/// `show=` of a `welcome` call as the engine reads it (true, yes, on, 1).
fn shown_by(call: &Call) -> bool {
    call.get("show").is_none_or(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "true" | "yes" | "on" | "1"
        )
    })
}

/// What a click on the card asks for.
enum CardAct {
    Sample,
    New,
    Open,
    Recent(usize),
    ShowAtStart(bool),
    Close,
}

impl OpenStationApp {
    /// At the window's start: the card when the preference says so, or in
    /// a verification run only when `--demo-menu welcome` asks for it.
    pub(super) fn welcome_at_start(&mut self, demo: bool) {
        let show = if self.smoke == SmokeMode::Off {
            self.settings.welcome()
        } else {
            demo
        };
        if show {
            self.show_welcome();
        }
    }

    /// Open the card (Help, Welcome; `welcome show=true`).
    pub(super) fn show_welcome(&mut self) {
        self.welcome.open = true;
        self.welcome.focus_first = true;
    }

    /// The card goes (Esc, its close button, any of its buttons).
    pub(super) fn close_welcome(&mut self) -> bool {
        std::mem::replace(&mut self.welcome.open, false)
    }

    /// The ribbon's Run buttons are outlined: the sample waits for its
    /// first run.
    pub(super) fn simulate_outlined(&self) -> bool {
        self.welcome.hint == Some(Hint::PressRun)
    }

    /// The window's name of what is open when it is a bundled sample not
    /// saved yet ("PlasmaCut-01 (sample)").
    pub(super) fn sample_title(&self) -> Option<String> {
        let state = &self.automation.state;
        if state.station_path.is_some() || state.cell.is_some() {
            return None;
        }
        self.welcome.sample?;
        // A sample without a name of its own (the demo station) keeps the
        // window's usual name for it.
        let name = state.station_name.as_deref()?;
        Some(fill(tw(W::SampleTitle), &[&name]))
    }

    /// Forget what is known about an open sample (another station opened;
    /// `sample.open` sets it again after this).
    pub(super) fn forget_sample(&mut self) {
        self.welcome.sample = None;
        self.welcome.hint = None;
        self.welcome.first_run_waits = false;
    }

    /// The unsaved-work question was answered for `call` (it runs now or
    /// waits in the command queue): a `sample.open` does not ask again.
    pub(super) fn sample_open_answered(&mut self, call: &Call) {
        if call.name.eq_ignore_ascii_case("sample.open") {
            self.welcome.answered = Some(call.clone());
        }
    }

    /// `call` runs now: true when it is the `sample.open` whose question was
    /// answered (the answer is used up).
    pub(super) fn take_sample_answer(&mut self, call: &Call) -> bool {
        if self.welcome.answered.as_ref() == Some(call) {
            self.welcome.answered = None;
            true
        } else {
            false
        }
    }

    /// An answer that no queued call waits for any more (it ran, or the
    /// queue was dropped after a failure) is forgotten: a later
    /// `sample.open` asks again.
    pub(super) fn forget_stale_sample_answer(&mut self) {
        if self
            .welcome
            .answered
            .as_ref()
            .is_some_and(|c| !self.console.queued(c))
        {
            self.welcome.answered = None;
        }
    }

    /// `sample.open` ran here (after the window reset its views for the
    /// new station): the card goes; a sample cell gets its panels as File >
    /// Open gives them; PlasmaCut-01 gets the hint to press Run.
    pub(super) fn after_sample_open(&mut self, call: &Call) {
        let id = call
            .get("name")
            .and_then(SampleId::from_name)
            .unwrap_or(SampleId::PlasmaCut01);
        self.close_welcome();
        self.forget_sample();
        if let Some(cell) = self.automation.state.cell.as_ref() {
            self.cell_ui = super::cell::CellUi::for_cell(cell, cell.origin.display().to_string());
            self.check_reach();
            return;
        }
        self.welcome.sample = Some(id);
        if id == SampleId::PlasmaCut01 {
            self.welcome.hint = Some(Hint::PressRun);
            self.welcome.first_run_waits = true;
        }
    }

    /// `welcome show=` ran here: the card opens or closes, unless its own
    /// check box ran it.
    pub(super) fn after_welcome_call(&mut self, call: &Call) {
        if std::mem::take(&mut self.welcome.keep_open) {
            return;
        }
        if shown_by(call) {
            self.show_welcome();
        } else {
            self.close_welcome();
        }
    }

    /// The sample's first run without error ended: the card has done its
    /// job (`welcome show=false`, whatever the strip shows or whether it
    /// was closed), and a strip that still says "press Run" gives the cycle
    /// time.
    fn welcome_first_run_tick(&mut self) {
        if !self.welcome.first_run_waits {
            return;
        }
        let Some(cycle) = self
            .automation
            .last_sim
            .as_ref()
            .filter(|sim| sim.report.error.is_none())
            .map(|sim| sim.report.cycle_time_s)
        else {
            return;
        };
        self.welcome.first_run_waits = false;
        if self.welcome.hint == Some(Hint::PressRun) {
            self.welcome.hint = Some(Hint::Done(cycle));
        }
        if self.settings.welcome() {
            self.run_calls(vec![Call::new("welcome").with("show", "false")]);
        }
    }

    /// The hint strip under the ribbon, while there is a hint; a finished
    /// run of the sample moves it on.
    pub(super) fn welcome_hint_panel(&mut self, ui: &mut egui::Ui) {
        self.welcome_first_run_tick();
        let Some(hint) = self.welcome.hint else {
            return;
        };
        let accent = ui.visuals().hyperlink_color;
        let mut close = false;
        egui::Panel::top("welcome_hint")
            .frame(
                egui::Frame::new()
                    .fill(ui.visuals().faint_bg_color)
                    .inner_margin(egui::Margin::symmetric(10, 4)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let text = match hint {
                        Hint::PressRun => tw(W::HintPressRun).to_owned(),
                        Hint::Done(s) => fill(tw(W::HintDone), &[&format!("{s:.2}")]),
                    };
                    ui.label(egui::RichText::new(text).color(accent).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button(tw(W::HintClose)).clicked() {
                            close = true;
                        }
                    });
                });
            });
        if close {
            self.welcome.hint = None;
        }
    }

    /// The card, while it is up (it waits while the crash card, the
    /// recovery offer or the unsaved-work question is up: they come first).
    pub(super) fn welcome_window(&mut self, ctx: &egui::Context) {
        if !self.welcome.open
            || self.crash_card_open()
            || self.recover_offer.is_some()
            || self.pending.is_some()
        {
            return;
        }
        let recent: Vec<(usize, String, String)> = self
            .automation
            .recent
            .paths()
            .iter()
            .take(RECENT_ON_CARD)
            .enumerate()
            .map(|(i, p)| {
                let name = p.file_name().map_or_else(
                    || p.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                );
                (i + 1, name, p.display().to_string())
            })
            .collect();
        let focus_first = std::mem::take(&mut self.welcome.focus_first);
        let mut show_at_start = self.settings.welcome();
        let mut open = true;
        let mut act: Option<CardAct> = None;
        egui::Window::new(tw(W::WelcomeTitle))
            .id(egui::Id::unique("openstation_welcome"))
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(tw(W::WelcomeLine));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let sample = card_button(ui, tw(W::WelcomeSample), true)
                        .on_hover_text(tw(W::WelcomeSampleTip));
                    if focus_first {
                        sample.request_focus();
                    }
                    if sample.clicked() {
                        act = Some(CardAct::Sample);
                    }
                    if card_button(ui, tw(W::WelcomeNew), false).clicked() {
                        act = Some(CardAct::New);
                    }
                    if card_button(ui, tw(W::WelcomeOpen), false).clicked() {
                        act = Some(CardAct::Open);
                    }
                });
                if !recent.is_empty() {
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new(tw(W::WelcomeRecent)).strong());
                    for (n, name, path) in &recent {
                        if ui.link(name).on_hover_text(path).clicked() {
                            act = Some(CardAct::Recent(*n));
                        }
                    }
                }
                ui.add_space(10.0);
                if ui
                    .checkbox(&mut show_at_start, tw(W::WelcomeShowAtStart))
                    .on_hover_text(tw(W::WelcomeShowAtStartTip))
                    .changed()
                {
                    act = Some(CardAct::ShowAtStart(show_at_start));
                }
            });
        if !open {
            act = Some(CardAct::Close);
        }
        match act {
            None => {}
            Some(CardAct::Close) => {
                self.close_welcome();
            }
            Some(CardAct::ShowAtStart(on)) => {
                self.welcome.keep_open = true;
                self.run_calls(vec![Call::new("welcome").with("show", on)]);
            }
            Some(CardAct::Sample) => {
                self.close_welcome();
                self.run_command(ctx, Command::OpenSampleStation);
            }
            Some(CardAct::New) => {
                self.close_welcome();
                self.run_command(ctx, Command::NewStation);
            }
            Some(CardAct::Open) => {
                self.close_welcome();
                self.run_command(ctx, Command::Open);
            }
            Some(CardAct::Recent(n)) => {
                self.close_welcome();
                let _ = self.run_call(&Call::new("recent.open").with("n", n));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    /// The card is a window (its own layer over the 3D view), drawn with
    /// the other windows after the central panel that holds the scene's
    /// paint callback; the hint strip is a panel under the ribbon, laid out
    /// before the central panel, so it never lies in the 3D view.
    #[test]
    fn the_card_is_a_window_over_the_scene_and_the_hint_a_panel_above_it() {
        let ui = include_str!("../ui.rs");
        let at = |what: &str| {
            ui.find(what)
                .unwrap_or_else(|| panic!("{what} not in ui.rs"))
        };
        let scene = at("new_paint_callback(");
        let central = at("egui::CentralPanel::no_frame().show(ui, |ui| self.viewport(ui));");
        let ribbon = at("egui::Panel::top(\"ribbon\")");
        let hint = at("self.welcome_hint_panel(ui);");
        let card = at("self.welcome_window(&ctx);");
        assert!(
            ribbon < hint && hint < central,
            "{ribbon} < {hint} < {central}"
        );
        assert!(central < card, "{central} < {card}");
        // The scene's callback is painted inside `viewport`, a function of
        // its own: the card's call is in the frame, after it is laid out.
        assert!(scene < at("fn ui(&mut self, ui: &mut egui::Ui, frame"));
    }

    /// Unsaved work, `sample.open` asked about, and the queue held by a
    /// background task when the answer comes: the call waits, and when it
    /// runs the question is not asked a second time; the answer is used up
    /// (the next `sample.open` with unsaved work asks again). File > Open
    /// sample cell asks once too: it is `sample.open name=cell`.
    #[test]
    fn an_answered_sample_open_that_waits_in_the_queue_does_not_ask_again() {
        use crate::ui::Startup;
        use crate::ui::guard::Pending;
        use crate::ui::testkit::Headless;
        use glam::DVec3;
        use station_model::scene::{ObjectKind, Pose};
        use station_model::shapes::ShapeSpec;

        let unsaved = |h: &mut Headless| {
            h.app
                .automation
                .state
                .add_shape(
                    &ShapeSpec::Box {
                        size: DVec3::new(40.0, 30.0, 20.0),
                    },
                    ObjectKind::Part,
                    Pose::from_translation(DVec3::new(700.0, 0.0, 0.0)),
                )
                .unwrap();
            assert!(h.app.automation.state.is_dirty());
        };
        let mut h = Headless::new(Startup::default());
        h.frames(2);
        // The question is asked as in the user's window (a verification run
        // never asks).
        h.app.smoke = SmokeMode::Off;
        unsaved(&mut h);
        let call = Call::new("sample.open").with("name", "plasmacut-01");
        h.app.run_calls(vec![call.clone()]);
        assert_eq!(h.app.pending, Some(Pending::Call(call.clone())));
        // The question's window is laid out (a window's first frame only
        // sizes it).
        h.frames(3);
        assert!(
            h.texts().iter().any(|t| t == tw(W::UnsavedDiscard)),
            "{:?}",
            h.texts()
        );

        // A background task on the backup holds the command queue.
        let (release, held) = std::sync::mpsc::channel::<()>();
        h.app.spawn_task("held".to_owned(), true, move |_| {
            let _ = held.recv();
            Box::new(|_: &mut OpenStationApp| {})
        });
        assert!(h.app.tasks.queue_busy().is_some());

        assert!(h.click_text(tw(W::UnsavedDiscard)), "Don't save");
        assert_eq!(h.app.pending, None);
        assert!(h.app.console.waiting(), "the call waits in the queue");

        release.send(()).unwrap();
        assert!(h.settle());
        h.frames(2);
        assert_eq!(h.app.pending, None, "the question came a second time");
        assert_eq!(
            h.app.automation.state.station_name.as_deref(),
            Some("PlasmaCut-01")
        );
        assert_eq!(h.app.welcome.answered, None);

        // Used up: unsaved work again, and the same call asks again.
        unsaved(&mut h);
        h.app.run_calls(vec![call.clone()]);
        assert_eq!(h.app.pending, Some(Pending::Call(call)));

        // File > Open sample cell asks once, as `sample.open name=cell`.
        h.app.pending = None;
        let ctx = h.app.egui.clone();
        h.app.run_command(&ctx, Command::OpenSample);
        assert_eq!(
            h.app.pending,
            Some(Pending::Call(Call::new("sample.open").with("name", "cell")))
        );
    }

    #[test]
    fn show_words_are_the_engines() {
        for (v, want) in [
            ("true", true),
            ("on", true),
            ("1", true),
            ("yes", true),
            ("false", false),
            ("off", false),
            ("0", false),
        ] {
            assert_eq!(shown_by(&Call::new("welcome").with("show", v)), want, "{v}");
        }
    }
}
