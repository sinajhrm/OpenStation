//! The Developer section in the window (M8-4a1): Preferences > Developer
//! (the switch, the trust text, the Python for extensions with Install,
//! Update and "Use another Python", the mode of extension runs) and the
//! first-use card that asks before anything is downloaded.
//!
//! Everything runs through the engine: the switch is `dev.enable`, the
//! buttons `ext.python` and `ext.mode`. Install and Update are the only
//! network actions: `ext.python action=install` without `yes=true` opens
//! the card here (the engine refuses it headless); the card's Install runs
//! it with `yes=true` as a background task with progress and Cancel. The
//! card is offered once when the Developer section is switched on and no
//! Python is found.

use super::OpenStationApp;
use crate::api::{self, ApiError, Call, Ctx, Outcome};
use crate::ext::runtime::{
    PYTHON_REQUEST, RUFF_VERSION, Runtime, RuntimeStatus, SystemRunner, UV_VERSION,
    UV_WINDOWS_ZIP_BYTES,
};
use crate::hook::AppAutomation;
use crate::i18n::{WorkText as W, fill, tw};
use crate::settings::PermissionMode;
use eframe::egui;
use std::sync::Arc;

/// The window's part of the Developer section.
#[derive(Default)]
pub(super) struct ExtUi {
    /// The install card is open: for Install (`false`) or Update (`true`).
    card: Option<bool>,
    /// The runtime's status as last read (`None`: read it again).
    status: Option<Result<RuntimeStatus, String>>,
    /// The "Use another Python" field.
    use_path: String,
}

impl OpenStationApp {
    /// What the runtime folder holds and which Python extensions would
    /// start with, as last read (read now when it is not known).
    fn ext_status(&mut self) -> &Result<RuntimeStatus, String> {
        let settings = &self.settings;
        self.ext.status.get_or_insert_with(|| {
            let (paths, env) = crate::ext::place(settings).map_err(|e| e.to_string())?;
            let rt = Runtime::new(paths, env, Arc::new(SystemRunner));
            Ok(rt.status(settings.python_path()))
        })
    }

    /// After `dev.enable` or `ext.python` ran in the window: the status is
    /// read again; switched on with no Python found, the install card is
    /// offered (nothing is downloaded before its Install).
    pub(super) fn ext_after_call(&mut self, call: &Call) {
        self.ext.status = None;
        if call.name.eq_ignore_ascii_case("dev.enable") && self.settings.dev_enabled() {
            let offer = matches!(self.ext_status(), Ok(s) if !s.ready() && s.supported);
            if offer {
                self.ext.card = Some(false);
            }
        }
        if call.name.eq_ignore_ascii_case("dev.enable") && !self.settings.dev_enabled() {
            self.ext.card = None;
        }
    }

    /// `ext.python action=install|update` in the window: refused as the
    /// engine refuses it (an unknown argument, a `yes` that is not true or
    /// false, the switch off, no folder); without `yes=true` the card
    /// asks; with it, the install runs in the background and `None` says
    /// so (the Command line shows it once, when it ends).
    ///
    /// The background run goes through the engine's `run`, which logs it.
    /// What ends here (a refusal, the card's question) never reaches `run`,
    /// so its log lines are written here, as `run` writes them.
    pub(super) fn ext_python_in_window(
        &mut self,
        call: &Call,
    ) -> Result<Option<Outcome>, ApiError> {
        let result = self.ext_python_start(call);
        match &result {
            Ok(None) => {}
            Ok(Some(_)) => api::log_call(call),
            Err(e) => {
                api::log_call(call);
                api::log_failure(call, e);
            }
        }
        result
    }

    /// [`Self::ext_python_in_window`] without the log lines.
    fn ext_python_start(&mut self, call: &Call) -> Result<Option<Outcome>, ApiError> {
        let update = call
            .get("action")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("update"));
        let yes = api::python_setup_yes(call)?;
        api::python_setup_refusal(&self.settings, update)?;
        if !yes {
            self.ext.card = Some(update);
            return Ok(Some(Outcome::say(tw(W::ExtCardAsked))));
        }
        let label = tw(W::ExtInstallTask).to_owned();
        if self.tasks.running(&label) {
            return Err(ApiError::new(tw(W::ExtInstallRunning)));
        }
        self.ext.card = None;
        let mut settings = self.settings.clone();
        let call = call.clone();
        self.spawn_task(label, false, move |progress| {
            let result = crate::ext::with_progress(progress, || {
                let mut app = AppAutomation::new(crate::state::AppState::default());
                let mut ctx = Ctx {
                    app: &mut app,
                    settings: Some(&mut settings),
                };
                api::run(&mut ctx, &call)
            });
            Box::new(move |app: &mut OpenStationApp| {
                app.ext_install_done(&call, &result);
            })
        });
        Ok(None)
    }

    /// The background install or update ended, well or not: what the
    /// runtime folder holds is read again either way (a failed step may
    /// have left uv in place), then the call is shown once.
    pub(super) fn ext_install_done(&mut self, call: &Call, result: &Result<Outcome, ApiError>) {
        self.ext.status = None;
        if result.is_err() {
            self.console_failed();
        }
        self.after_call(call, result);
    }

    /// Preferences > Developer.
    pub(super) fn ext_prefs(&mut self, ui: &mut egui::Ui) {
        ui.strong(tw(W::DevPrefLabel));
        let mut on = self.settings.dev_enabled();
        if ui
            .checkbox(&mut on, tw(W::DevPrefOn))
            .on_hover_text(tw(W::DevPrefTip))
            .changed()
        {
            self.run_calls(vec![Call::new("dev.enable").with("on", on)]);
        }
        ui.label(egui::RichText::new(tw(W::DevTrust)).small().weak());
        if !self.settings.dev_enabled() {
            return;
        }
        ui.label(tw(W::DevRuntimeLabel));
        let mut calls = Vec::new();
        let (rows, installed, supported) = match self.ext_status() {
            Ok(s) => (s.rows(), s.uv_present, s.supported),
            Err(e) => (vec![e.clone()], false, false),
        };
        for row in &rows {
            ui.label(egui::RichText::new(row).small());
        }
        ui.horizontal_wrapped(|ui| {
            if supported && !installed && ui.button(tw(W::DevInstall)).clicked() {
                self.ext.card = Some(false);
            }
            if installed && ui.button(tw(W::DevUpdate)).clicked() {
                self.ext.card = Some(true);
            }
            if ui.button(tw(W::DevRecheck)).clicked() {
                self.ext.status = None;
            }
        });
        ui.horizontal(|ui| {
            ui.label(tw(W::DevUsePython));
            ui.add(
                egui::TextEdit::singleline(&mut self.ext.use_path)
                    .hint_text(tw(W::DevUseHint))
                    .desired_width(180.0),
            );
            if ui
                .add_enabled(
                    !self.ext.use_path.trim().is_empty(),
                    egui::Button::new(tw(W::DevUse)),
                )
                .clicked()
            {
                calls.push(
                    Call::new("ext.python")
                        .with("action", "use")
                        .with("path", self.ext.use_path.trim()),
                );
            }
        });
        if self.settings.python_path().is_some() && ui.button(tw(W::DevUseManaged)).clicked() {
            calls.push(Call::new("ext.python").with("action", "use"));
        }
        ui.horizontal(|ui| {
            ui.label(tw(W::DevModeLabel));
            let mut mode = self.settings.ext_mode();
            let before = mode;
            super::kit::segmented(
                ui,
                &mut mode,
                &[
                    (PermissionMode::Plan, tw(W::DevModePlan)),
                    (PermissionMode::Ask, tw(W::DevModeAsk)),
                    (PermissionMode::Auto, tw(W::DevModeAuto)),
                ],
            );
            if mode != before {
                calls.push(Call::new("ext.mode").with("mode", mode.id()));
            }
        })
        .response
        .on_hover_text(tw(W::DevModeTip));
        if !calls.is_empty() {
            self.run_calls(calls);
        }
    }

    /// The install card: what is downloaded, from where, into which folder;
    /// Install (or Update) and Not now.
    pub(super) fn ext_install_card(&mut self, ctx: &egui::Context) {
        let Some(update) = self.ext.card else {
            return;
        };
        let into = crate::ext::place(&self.settings)
            .map(|(p, _)| p.runtime.display().to_string())
            .unwrap_or_else(|e| e.to_string());
        #[allow(clippy::cast_precision_loss, reason = "a size in words")]
        let mb = format!("{:.0}", UV_WINDOWS_ZIP_BYTES as f64 / 1e6);
        let mut open = true;
        let mut go = false;
        let mut later = false;
        egui::Window::new(tw(W::ExtCardTitle))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                let body = if update {
                    fill(
                        tw(W::ExtCardUpdateBody),
                        &[UV_VERSION, PYTHON_REQUEST, RUFF_VERSION],
                    )
                } else {
                    fill(
                        tw(W::ExtCardBody),
                        &[UV_VERSION, &mb, PYTHON_REQUEST, RUFF_VERSION],
                    )
                };
                ui.label(body);
                ui.label(egui::RichText::new(&into).monospace().small());
                ui.label(egui::RichText::new(tw(W::ExtCardPlaces)).small());
                ui.label(egui::RichText::new(tw(W::ExtCardProxy)).small().weak());
                ui.label(egui::RichText::new(tw(W::DevTrust)).small().weak());
                ui.horizontal(|ui| {
                    let caption = if update {
                        tw(W::ExtCardUpdate)
                    } else {
                        tw(W::ExtCardInstall)
                    };
                    if ui.button(caption).clicked() {
                        go = true;
                    }
                    if ui.button(tw(W::ExtCardNotNow)).clicked() {
                        later = true;
                    }
                });
            });
        if go {
            self.ext.card = None;
            let action = if update { "update" } else { "install" };
            self.run_calls(vec![
                Call::new("ext.python")
                    .with("action", action)
                    .with("yes", true),
            ]);
        } else if later || !open {
            self.ext.card = None;
        }
    }

    /// The install card is open (tests).
    pub(super) fn ext_card_open(&self) -> bool {
        self.ext.card.is_some()
    }

    /// A status of the runtime read earlier is held (tests).
    pub(super) fn ext_status_known(&self) -> bool {
        self.ext.status.is_some()
    }
}
