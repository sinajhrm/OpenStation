//! The providers' models in the window (M8 stage 2, package M8-2a10): the
//! Assistant panel's model picker and effort control, Preferences' Models
//! section of each provider and the summary model, and `ai.models
//! refresh=true` read on a thread of its own.
//!
//! Everything a click changes runs through an engine command: `ai.model
//! provider= model=` and `ai.model effort=`, `ai.models refresh=true`,
//! `ai.budget summary=`. A reading of a models list is planned here (the
//! engine's refusals came first, in `run_call`), runs on a worker thread,
//! and ends back here, where a failure writes the engine's failure line
//! (`api::log_failure`) once.

use super::OpenStationApp;
use super::shell::fill;
use crate::api::{ApiError, Call, Outcome};
use crate::assistant::models;
use crate::i18n::{WorkText as W, tw};
use ai_core::Effort;
use ai_core::providers::Provider;
use eframe::egui;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

/// A reading of a models list on its way.
struct Reading {
    /// The call, for its failure line at the end.
    call: Call,
    /// Whose list.
    provider: String,
    /// The answer.
    rx: Receiver<Result<models::ModelList, String>>,
}

/// The window's part of the models lists.
#[derive(Default)]
pub(super) struct ModelsUi {
    /// The reading running (one at a time).
    reading: Option<Reading>,
    /// The last failed reading's words, per provider.
    failed: Vec<(String, String)>,
    /// Preferences: the summary model being typed (none: not edited).
    summary: Option<String>,
    /// Preferences scrolls to the first Models section once (the ribbon's
    /// Models button).
    pub(super) scroll: bool,
    /// The verification scene opens the Models sections.
    demo_open: bool,
}

/// The verification scene's models endpoint (no network): any request is
/// answered with one page in Anthropic's documented shape, the Claude rows
/// of the price table with their context and output limits (no effort
/// levels: the price table does not hold them).
struct CannedModels;

impl ai_core::http::Transport for CannedModels {
    fn send(
        &self,
        _: &ai_core::http::HttpRequest,
        sink: &mut dyn FnMut(&[u8]) -> bool,
        _: &std::sync::atomic::AtomicBool,
    ) -> Result<ai_core::http::HttpHead, ai_core::http::HttpError> {
        let data: Vec<mcp::Value> = ai_core::usage::PriceTable::default()
            .entries()
            .iter()
            .filter(|m| m.id.starts_with("claude-"))
            .map(|m| {
                mcp::json!({"type": "model", "id": m.id, "max_input_tokens": m.context,
                    "max_tokens": m.max_output})
            })
            .collect();
        let body = mcp::json!({"data": data, "has_more": false}).to_string();
        sink(body.as_bytes());
        Ok(ai_core::http::HttpHead {
            status: 200,
            headers: Vec::new(),
        })
    }
}

/// How many of a list's models Preferences lists (a router lists hundreds;
/// `ai.models` lists all).
const SHOWN: usize = 40;

/// `true` for the engine's words of a true flag.
fn is_true(v: Option<&str>) -> bool {
    v.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "true" | "yes" | "on" | "1"
        )
    })
}

impl OpenStationApp {
    /// `ai.models` in the window: `refresh=true` reads the list on a
    /// thread of its own (the status bar says when it is in); without it,
    /// the engine's answer from the lists kept.
    pub(super) fn assistant_models_call(&mut self, call: &Call) -> Result<Outcome, ApiError> {
        if !is_true(call.get("refresh")) {
            let mut ctx = crate::api::Ctx {
                app: &mut self.automation,
                settings: Some(&mut self.settings),
            };
            // `run_call` writes this call's log lines.
            return crate::api::run_unlogged(&mut ctx, call);
        }
        if !self.settings.ai_enabled() {
            return Err(ApiError::new(tw(W::AiOff)));
        }
        let id = call
            .get("provider")
            .map(str::trim)
            .filter(|i| !i.is_empty());
        let p = crate::api::models_provider(&self.settings.ai, id)?;
        // A route without a models list is refused at once.
        ai_core::providers::models_request(&p, None).map_err(ApiError::new)?;
        if let Some(r) = &self.assist.models.reading {
            return Err(ApiError::new(fill(tw(W::AiModelsBusy), &[&r.provider])));
        }
        let (tx, rx) = mpsc::channel();
        let store = self.settings.ai.secrets();
        let env = self.settings.ai.env();
        let transport = self.assistant_transport_now();
        let helpers = self.assistant_helpers();
        let wake = {
            let ctx = self.egui.clone();
            move || ctx.request_repaint()
        };
        let who = p.id.clone();
        std::thread::Builder::new()
            .name("openstation-ai-models".to_owned())
            .spawn(move || {
                let client = ai_core::Client {
                    transport: transport.as_ref(),
                    secrets: store.as_ref(),
                    helpers: &helpers,
                    env: env.as_ref(),
                };
                let cancel = std::sync::atomic::AtomicBool::new(false);
                let _ = tx.send(models::read(&client, &p, &cancel));
                wake();
            })
            .map_err(|e| ApiError::new(e.to_string()))?;
        self.assist.models.reading = Some(Reading {
            call: call.clone(),
            provider: who.clone(),
            rx,
        });
        Ok(Outcome::say(fill(tw(W::AiModelsReading), &[&who])))
    }

    /// Each frame: a models list that came in is kept, a failure said (and
    /// logged once, as the engine logs a failed call).
    pub(super) fn assistant_models_tick(&mut self) {
        let answer = match &self.assist.models.reading {
            None => return,
            Some(r) => match r.rx.try_recv() {
                Ok(a) => a,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err(tw(W::AiModelsNoAnswer).to_owned()),
            },
        };
        let Some(r) = self.assist.models.reading.take() else {
            return;
        };
        let answer = answer.and_then(|list| {
            let n = list.models.len();
            self.settings.ai.keep_models(&r.provider, list).map(|()| n)
        });
        self.assist.models.failed.retain(|(p, _)| p != &r.provider);
        match answer {
            Ok(n) => {
                self.status = crate::api::models_read_words(&r.provider, n);
                self.assist_retune();
            }
            Err(e) => {
                crate::api::log_failure(&r.call, &ApiError::new(e.clone()));
                self.assist
                    .models
                    .failed
                    .push((r.provider.clone(), e.clone()));
                self.status = e;
            }
        }
    }

    /// A models list is being read for the provider `id`.
    fn models_reading(&self, id: &str) -> bool {
        self.assist
            .models
            .reading
            .as_ref()
            .is_some_and(|r| r.provider == id)
    }

    /// The Assistant panel's header: the chat's model (picked from the
    /// provider's list, or the list read) and its effort.
    pub(super) fn assist_model_row(&self, ui: &mut egui::Ui, p: &Provider, calls: &mut Vec<Call>) {
        let lists = Arc::clone(&self.settings.ai.models);
        let list = lists.get(&p.id);
        let listed = ai_core::providers::models_request(p, None).is_ok();
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(tw(W::AssistModel)).small());
            egui::ComboBox::from_id_salt("assistant_model")
                .selected_text(&p.model)
                .width(170.0)
                .show_ui(ui, |ui| {
                    match list {
                        Some(l) if !l.models.is_empty() => {
                            for m in &l.models {
                                let r = ui
                                    .selectable_label(m.id == p.model, &m.id)
                                    .on_hover_text(models::model_row(m, m.id == p.model));
                                if r.clicked() && m.id != p.model {
                                    calls.push(
                                        Call::new("ai.model")
                                            .with("provider", &p.id)
                                            .with("model", &m.id),
                                    );
                                }
                            }
                        }
                        _ => {
                            ui.label(egui::RichText::new(tw(W::AssistModelNone)).small().weak());
                        }
                    }
                    if listed {
                        ui.separator();
                        if ui
                            .add_enabled(
                                !self.models_reading(&p.id),
                                egui::Button::new(tw(W::AssistModelRead)),
                            )
                            .on_hover_text(fill(tw(W::AssistModelReadTip), &[&p.id]))
                            .clicked()
                        {
                            calls.push(
                                Call::new("ai.models")
                                    .with("provider", &p.id)
                                    .with("refresh", "true"),
                            );
                        }
                    }
                })
                .response
                .on_hover_text(fill(tw(W::AssistModelTip), &[&p.id]));
            if self.models_reading(&p.id) {
                ui.add(egui::Spinner::new().size(12.0));
            }
        });
        let (levels, reported) = models::efforts(p, &lists);
        let mut options: Vec<(Option<Effort>, &str)> = vec![(None, tw(W::AssistEffortDefault))];
        options.extend(levels.iter().map(|e| (Some(*e), e.id())));
        let mut now = p.effort;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(tw(W::AssistEffort)).small())
                .on_hover_text(effort_tip(&p.id, reported));
            if super::kit::segmented(ui, &mut now, &options) && now != p.effort {
                calls.push(
                    Call::new("ai.model")
                        .with("provider", &p.id)
                        .with("effort", now.map_or("default", Effort::id)),
                );
            }
        });
    }

    /// Preferences, a provider's Models section: its list and when it was
    /// read, Read again, the model picker, the context window chats use.
    pub(super) fn models_prefs(&mut self, ui: &mut egui::Ui, p: &Provider, calls: &mut Vec<Call>) {
        let lists = Arc::clone(&self.settings.ai.models);
        let list = lists.get(&p.id);
        let head_text = match list {
            Some(l) => fill(
                tw(W::AiPrefModelsRead),
                &[&l.models.len().to_string(), &models::when_text(l.read_at)],
            ),
            None => tw(W::AiPrefModelsNone).to_owned(),
        };
        let header = egui::CollapsingHeader::new(fill(tw(W::AiPrefModels), &[&head_text]))
            .id_salt(("ai_models", p.id.as_str()))
            .default_open(self.assist.models.demo_open)
            .show(ui, |ui| {
                if ai_core::providers::models_request(p, None).is_err() {
                    let why = fill(tw(W::AiPrefModelsNoList), &[&p.id]);
                    ui.add(egui::Label::new(egui::RichText::new(why).small().weak()).wrap());
                    return;
                }
                let reading = self.models_reading(&p.id);
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            !reading && self.settings.ai_enabled(),
                            egui::Button::new(tw(W::AiPrefModelsRefresh)),
                        )
                        .on_hover_text(tw(W::AiPrefModelsRefreshTip))
                        .clicked()
                    {
                        calls.push(
                            Call::new("ai.models")
                                .with("provider", &p.id)
                                .with("refresh", "true"),
                        );
                    }
                    if reading {
                        ui.add(egui::Spinner::new().size(12.0));
                    }
                });
                if let Some((_, why)) = self.assist.models.failed.iter().find(|(id, _)| id == &p.id)
                {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(why.as_str())
                                .small()
                                .color(ui.visuals().error_fg_color),
                        )
                        .wrap(),
                    );
                }
                let Some(l) = list.filter(|l| !l.models.is_empty()) else {
                    return;
                };
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(tw(W::AssistModel)).small());
                    egui::ComboBox::from_id_salt(("ai_models_pick", p.id.as_str()))
                        .selected_text(&p.model)
                        .width(190.0)
                        .show_ui(ui, |ui| {
                            for m in &l.models {
                                if ui
                                    .selectable_label(m.id == p.model, &m.id)
                                    .on_hover_text(models::model_row(m, m.id == p.model))
                                    .clicked()
                                    && m.id != p.model
                                {
                                    calls.push(
                                        Call::new("ai.model")
                                            .with("provider", &p.id)
                                            .with("model", &m.id),
                                    );
                                }
                            }
                        });
                });
                for m in l.models.iter().take(SHOWN) {
                    ui.label(
                        egui::RichText::new(models::model_row(m, m.id == p.model))
                            .small()
                            .weak(),
                    );
                }
                if l.models.len() > SHOWN {
                    ui.label(
                        egui::RichText::new(fill(
                            tw(W::AiPrefModelsMore),
                            &[&(l.models.len() - SHOWN).to_string(), &p.id],
                        ))
                        .small()
                        .weak(),
                    );
                }
                let win = models::window(p, &lists, &self.settings.ai.prices());
                ui.label(
                    egui::RichText::new(fill(
                        tw(W::AiPrefModelsWindow),
                        &[&p.model, &win.to_string()],
                    ))
                    .small(),
                );
            });
        if std::mem::take(&mut self.assist.models.scroll) {
            ui.scroll_to_rect(
                header.header_response.rect.expand2(egui::vec2(0.0, 12.0)),
                Some(egui::Align::TOP),
            );
        }
    }

    /// Preferences: the model summaries go to (`ai.budget summary=`), and
    /// the price table with its sources. Its Keep runs at once, shown in
    /// the Command line (Preferences' budget fields apply quietly).
    pub(super) fn summary_prefs(&mut self, ui: &mut egui::Ui) {
        let now = self
            .settings
            .ai
            .summary
            .as_ref()
            .map(|t| match &t.provider {
                Some(p) => format!("{p}:{}", t.model),
                None => t.model.clone(),
            })
            .unwrap_or_default();
        let mut keep: Option<String> = None;
        ui.horizontal(|ui| {
            ui.label(tw(W::AiPrefSummary))
                .on_hover_text(tw(W::AiPrefSummaryTip));
            let edit = self
                .assist
                .models
                .summary
                .get_or_insert_with(|| now.clone());
            ui.add(
                egui::TextEdit::singleline(edit)
                    .hint_text(tw(W::AiPrefSummaryHint))
                    .desired_width(180.0),
            )
            .on_hover_text(tw(W::AiPrefSummaryTip));
            let changed = edit.trim() != now;
            if ui
                .add_enabled(changed, egui::Button::new(tw(W::AiPrefSummaryKeep)))
                .clicked()
            {
                keep = Some(edit.trim().to_owned());
            }
        });
        egui::CollapsingHeader::new(tw(W::AiPrefCatalogue))
            .id_salt("ai_price_table")
            .show(ui, |ui| {
                let prices = self.settings.ai.prices();
                for m in prices.entries() {
                    let price = m.price.as_ref().map_or_else(
                        || tw(W::AiPrefCatalogueNoPrice).to_owned(),
                        |pr| {
                            fill(
                                tw(W::AiPrefCataloguePrice),
                                &[&pr.input.to_string(), &pr.output.to_string()],
                            )
                        },
                    );
                    ui.label(
                        egui::RichText::new(fill(
                            tw(W::AiPrefCatalogueRow),
                            &[
                                &m.id,
                                &m.context.to_string(),
                                &m.max_output.to_string(),
                                &price,
                            ],
                        ))
                        .small(),
                    )
                    .on_hover_text(m.source.as_str());
                }
            });
        if let Some(text) = keep {
            self.assist.models.summary = None;
            self.run_calls(vec![Call::new("ai.budget").with("summary", text)]);
        }
    }
}

impl OpenStationApp {
    /// The `aiproviders` verification scene (settings in memory only): the
    /// first provider's models list read from [`CannedModels`] by the same
    /// reader `ai.models refresh=true` uses (here at once, with a key of
    /// the scene's own: the scene's `ai.key` is kept in the background and
    /// may not be in yet), its Models section open.
    pub(super) fn models_prefs_demo(&mut self) {
        if !self.settings.ai.in_memory_only() {
            return;
        }
        self.assist.models.demo_open = true;
        let Some(p) = self.settings.ai.providers.first().cloned() else {
            return;
        };
        let store = ai_core::secrets::MemoryStore::default();
        let _ = ai_core::secrets::SecretStore::set(
            &store,
            &ai_core::secrets::key_name(&p.id),
            "sk-demo-not-a-key",
        );
        let helpers = ai_core::secrets::Helpers::default();
        let env = ai_core::auth::MapEnv::default();
        let client = ai_core::Client {
            transport: &CannedModels,
            secrets: &store,
            helpers: &helpers,
            env: &env,
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        match models::read(&client, &p, &cancel) {
            Ok(list) => {
                let _ = self.settings.ai.keep_models(&p.id, list);
            }
            Err(e) => self.status = e,
        }
    }
}

/// The effort control's tooltip.
fn effort_tip(id: &str, reported: bool) -> String {
    let mut tip = tw(W::AssistEffortTip).to_owned();
    tip.push('\n');
    tip.push_str(&if reported {
        fill(tw(W::AssistEffortReported), &[&id])
    } else {
        tw(W::AssistEffortAll).to_owned()
    });
    tip
}
