//! The assistant's commands (M8 stage 2): providers and keys, models,
//! asking, chats, usage, budgets and prices. Never offered to AI clients
//! ([`crate::agent`] hides `ai.*`): only the user sets these.
//!
//! Keys typed here are hidden in the Command line and its history
//! ([`super::Call::masked`]).

use super::{ApiError, Args, Ctx, Outcome};
use crate::assistant::{self, AiSettings};
use ai_core::providers::{self, Auth, KeyPlace, Kind, Provider};
use ai_core::{Effort, secrets};

/// Run `f` on the assistant's settings: the window's, else those on disk
/// (saved after a change).
pub(super) fn with_ai<R>(
    ctx: &mut Ctx<'_>,
    change: bool,
    f: impl FnOnce(&mut AiSettings) -> Result<R, ApiError>,
) -> Result<R, ApiError> {
    match ctx.settings.as_deref_mut() {
        Some(s) => {
            let r = f(&mut s.ai)?;
            if change {
                s.ai.save().map_err(ApiError::new)?;
            }
            Ok(r)
        }
        None => {
            let mut a = AiSettings::load(AiSettings::folder());
            let r = f(&mut a)?;
            if change {
                a.save().map_err(ApiError::new)?;
            }
            Ok(r)
        }
    }
}

fn default_place(kind: Kind) -> KeyPlace {
    match kind {
        Kind::Anthropic => KeyPlace::XApiKey,
        Kind::Gemini => KeyPlace::GoogApiKey,
        _ => KeyPlace::Bearer,
    }
}

fn place(word: &str) -> KeyPlace {
    match word.to_ascii_lowercase().as_str() {
        "x-api-key" => KeyPlace::XApiKey,
        "x-goog-api-key" => KeyPlace::GoogApiKey,
        "bearer" | "authorization" => KeyPlace::Bearer,
        other => KeyPlace::Header(other.strip_prefix("header:").unwrap_or(other).to_owned()),
    }
}

/// `auth=key|none|env:VAR|helper:<command>`.
fn auth(word: &str, kind: Kind, at: Option<&str>) -> Result<Auth, ApiError> {
    let p = at.map_or_else(|| default_place(kind), place);
    let w = word.trim();
    Ok(if w.eq_ignore_ascii_case("none") {
        Auth::None
    } else if w.eq_ignore_ascii_case("key") {
        Auth::StoredKey(p)
    } else if let Some(v) = w.strip_prefix("env:") {
        Auth::EnvKey(p, v.trim().to_owned())
    } else if let Some(c) = w.strip_prefix("helper:") {
        Auth::Helper {
            command: c.trim().to_owned(),
            place: p,
            ttl_s: 300,
        }
    } else {
        return Err(ApiError::new(format!(
            "auth={word} is not key, none, env:VAR or helper:<command>"
        )));
    })
}

/// `ai.provider.add`.
pub(super) fn provider_add(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let presets = providers::presets();
    let mut p = match a.text("preset") {
        Some(want) => {
            let by_number = want
                .parse::<usize>()
                .ok()
                .and_then(|n| presets.get(n.wrapping_sub(1)));
            let found = by_number.or_else(|| {
                presets.iter().find(|x| {
                    x.provider.id.eq_ignore_ascii_case(want)
                        || x.title
                            .to_ascii_lowercase()
                            .contains(&want.to_ascii_lowercase())
                })
            });
            found
                .ok_or_else(|| {
                    ApiError::new(format!(
                        "there is no preset {want} (1–{}: {})",
                        presets.len(),
                        presets
                            .iter()
                            .map(|x| x.provider.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                })?
                .provider
                .clone()
        }
        None => {
            let kind = Kind::from_id(a.need("kind")?).ok_or_else(|| {
                let kinds: Vec<&str> = Kind::ALL.iter().map(|k| k.id()).collect();
                ApiError::new(format!("kind= is one of: {}", kinds.join(", ")))
            })?;
            Provider {
                id: a.need("id")?.to_owned(),
                kind,
                base_url: a.need("url")?.to_owned(),
                model: a.need("model")?.to_owned(),
                auth: Auth::StoredKey(default_place(kind)),
                headers: Vec::new(),
                effort: None,
                max_output: 32_000,
                context_window: None,
                compact_tools: false,
                fallbacks: Vec::new(),
                // A provider added by kind speaks to the kind's own
                // address; the cloud routes come with their presets.
                route: ai_core::providers::Route::Standard,
                // The default wait (ai_core::providers::timeout_ms).
                timeout_s: None,
            }
        }
    };
    if let Some(id) = a.text("id") {
        id.clone_into(&mut p.id);
    }
    if let Some(u) = a.text("url") {
        u.clone_into(&mut p.base_url);
    }
    if let Some(m) = a.text("model") {
        m.clone_into(&mut p.model);
    }
    if let Some(w) = a.text("auth") {
        p.auth = auth(w, p.kind, a.text("place"))?;
    }
    if let Some(e) = a.text("effort") {
        p.effort = Some(
            Effort::from_id(e)
                .ok_or_else(|| ApiError::new("effort= is low, medium, high, xhigh or max"))?,
        );
    }
    if let Some(n) = a.num("max_output")? {
        p.max_output = n.clamp(256.0, 256_000.0) as u32;
    }
    if let Some(n) = a.num("context")? {
        p.context_window = Some(n.max(1000.0) as u64);
    }
    p.compact_tools = a.flag_or("compact", p.compact_tools)?;
    if let Some(n) = a.num("timeout")? {
        p.timeout_s = timeout_s(n)?;
    }
    ai_core::http::Url::parse(&p.base_url).map_err(|e| ApiError::new(e.to_string()))?;
    let make_default = a.flag_or("default", false)?;
    let fallbacks = a.text("fallbacks").map(str::to_owned);
    let id = p.id.clone();
    let local = p.is_local();
    let waits = p
        .timeout_s
        .map(|s| format!(" (waits up to {s} s for an answer)"));
    with_ai(ctx, true, |ai| {
        if let Some(list) = &fallbacks {
            p.fallbacks = assistant::parse_fallbacks(list, (&p.id, &p.model), &ai.providers)
                .map_err(|e| ApiError::new(format!("fallbacks=: {e}")))?;
        }
        ai.providers.retain(|x| !x.id.eq_ignore_ascii_case(&id));
        ai.providers.push(p);
        if make_default || ai.default.is_none() {
            ai.default = Some(id.clone());
        }
        Ok(Outcome::say(format!(
            "provider {id} set up{}{}",
            if local {
                " (on this computer or network: nothing leaves it)"
            } else {
                ""
            },
            waits.as_deref().unwrap_or("")
        )))
    })
}

/// The most seconds `ai.provider.add timeout=` takes.
// ASSUMPTION: an OpenStation choice: an hour without a byte of the answer is
// a connection that will not come back.
const MAX_TIMEOUT_S: u32 = 3_600;

/// `timeout=` in seconds: a whole number from 1 to [`MAX_TIMEOUT_S`], or 0
/// for the default (`None`: 300 s, 600 s for a provider on this computer;
/// `ai_core::providers::timeout_ms`).
fn timeout_s(n: f64) -> Result<Option<u32>, ApiError> {
    if !(0.0..=f64::from(MAX_TIMEOUT_S)).contains(&n) || n.fract() != 0.0 {
        return Err(ApiError::new(format!(
            "timeout= is the seconds a provider may take to answer: a whole number from 1 to \
             {MAX_TIMEOUT_S}, or 0 for the default ({} s, {} s for a provider on this computer)",
            providers::DEFAULT_TIMEOUT_S,
            providers::LOCAL_TIMEOUT_S
        )));
    }
    Ok((n > 0.0).then_some(n as u32))
}

/// `ai.provider.list`.
pub(super) fn provider_list(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    with_ai(ctx, false, |ai| {
        let store = ai.secrets();
        let rows: Vec<String> = ai
            .providers
            .iter()
            .map(|p| {
                let key = match &p.auth {
                    Auth::None => "no sign-in".to_owned(),
                    Auth::StoredKey(_) => {
                        if store
                            .get(&secrets::key_name(&p.id))
                            .ok()
                            .flatten()
                            .is_some()
                        {
                            "key kept".to_owned()
                        } else {
                            "no key yet (ai.key)".to_owned()
                        }
                    }
                    Auth::EnvKey(_, v) => format!("key from {v}"),
                    Auth::Helper { command, .. } => format!("token from `{command}`"),
                    Auth::AwsSigV4 { source, region, .. } => {
                        format!("signed for AWS ({}, region {region})", source.id())
                    }
                    Auth::AzureCli { resource } => {
                        format!("token from the Azure CLI ({resource})")
                    }
                    Auth::GoogleAdc { file: None } => {
                        "Google sign-in (Application Default Credentials)".to_owned()
                    }
                    Auth::GoogleAdc { file: Some(file) } => {
                        format!("Google sign-in with the credentials file {file}")
                    }
                    Auth::OAuth(_) => "OAuth sign-in".to_owned(),
                };
                format!(
                    "{}{} — {} {} at {} ({key}{}{})",
                    p.id,
                    if ai.default.as_deref() == Some(p.id.as_str()) {
                        " (default)"
                    } else {
                        ""
                    },
                    p.kind.id(),
                    p.model,
                    p.base_url,
                    if p.is_local() { ", local" } else { "" },
                    p.timeout_s
                        .map_or_else(String::new, |s| format!(", waits up to {s} s"))
                )
            })
            .collect();
        let presets: Vec<String> = providers::presets()
            .iter()
            .enumerate()
            .map(|(i, x)| format!("preset {}: {} — {}", i + 1, x.title, x.note))
            .collect();
        let mut all = rows.clone();
        all.extend(presets);
        Ok(Outcome {
            message: format!("{} provider(s)", rows.len()),
            rows: all,
            reloaded: false,
        })
    })
}

/// `ai.provider.remove`.
pub(super) fn provider_remove(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let id = a.need("id")?.to_owned();
    with_ai(ctx, true, |ai| {
        let before = ai.providers.len();
        ai.providers.retain(|x| !x.id.eq_ignore_ascii_case(&id));
        if ai.providers.len() == before {
            return Err(ApiError::new(format!("there is no provider {id}")));
        }
        let _ = ai.secrets().delete(&secrets::key_name(&id));
        ai.note_key_write();
        let had_budget = ai.budgets.of(&id).is_some();
        ai.budgets.set(&id, ai_core::usage::Budget::default());
        ai.tool_modes.retain(|k, _| !k.eq_ignore_ascii_case(&id));
        // Nobody falls back to a provider that is gone.
        for other in &mut ai.providers {
            other.fallbacks.retain(|t| {
                t.provider
                    .as_deref()
                    .is_none_or(|p| !p.eq_ignore_ascii_case(&id))
            });
        }
        if ai
            .default
            .as_deref()
            .is_some_and(|d| d.eq_ignore_ascii_case(&id))
        {
            ai.default = ai.providers.first().map(|p| p.id.clone());
        }
        Ok(Outcome::say(if had_budget {
            format!("provider {id}, its key and its spending limits removed")
        } else {
            format!("provider {id} and its key removed")
        }))
    })
}

/// `ai.provider.use`.
pub(super) fn provider_use(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let id = a.need("id")?.to_owned();
    with_ai(ctx, true, |ai| {
        let p = ai
            .provider(Some(&id))
            .ok_or_else(|| ApiError::new(format!("there is no provider {id}")))?
            .id
            .clone();
        ai.default = Some(p.clone());
        Ok(Outcome::say(format!("new chats use {p}")))
    })
}

/// `ai.key`.
pub(super) fn key(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let id = a.need("provider")?.to_owned();
    let key = a.text("key").unwrap_or("").to_owned();
    with_ai(ctx, false, |ai| {
        let pid = ai
            .provider(Some(&id))
            .ok_or_else(|| ApiError::new(format!("there is no provider {id}")))?
            .id
            .clone();
        let name = secrets::key_name(&pid);
        // Preferences asks the key store again after each write, whatever
        // the store answered.
        if key.is_empty() {
            let r = ai.secrets().delete(&name);
            ai.note_key_write();
            r.map_err(ApiError::new)?;
            return Ok(Outcome::say(format!("the key of {pid} is forgotten")));
        }
        // Scrubbed from every text from now on, even a key set and never
        // used in this run.
        secrets::Redactor::register(&key);
        let r = ai.secrets().set(&name, &key);
        ai.note_key_write();
        r.map_err(ApiError::new)?;
        Ok(Outcome::say(format!(
            "the key of {} is kept in {}",
            pid,
            if ai.keys_in_memory() {
                "memory (this run only)"
            } else {
                "the system's credential store"
            }
        )))
    })
}

/// `ai.model`.
pub(super) fn model(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let id = a.text("provider").map(str::to_owned);
    let model = a.text("model").map(str::to_owned);
    let effort = a
        .text("effort")
        .map(|e| {
            Effort::from_id(e)
                .ok_or_else(|| ApiError::new("effort= is low, medium, high, xhigh or max"))
        })
        .transpose()?;
    let tools = a
        .text("tools")
        .map(|t| {
            assistant::ToolMode::from_id(t)
                .ok_or_else(|| ApiError::new("tools= is full, deferred or compact"))
        })
        .transpose()?;
    with_ai(ctx, true, |ai| {
        let want = id.clone().or_else(|| ai.default.clone());
        let p = ai
            .providers
            .iter_mut()
            .find(|p| want.as_deref().is_none_or(|w| p.id.eq_ignore_ascii_case(w)))
            .ok_or_else(|| ApiError::new("no provider is set up (ai.provider.add)"))?;
        if let Some(m) = &model {
            m.clone_into(&mut p.model);
        }
        if effort.is_some() {
            p.effort = effort;
        }
        let pid = p.id.clone();
        if let Some(mode) = tools {
            ai.set_tool_mode(&pid, mode).map_err(ApiError::new)?;
        }
        let Some(p) = ai.provider(Some(&pid)) else {
            return Err(ApiError::new(format!("there is no provider {pid}")));
        };
        Ok(Outcome::say(format!(
            "{} uses {}{}, tools {}{}",
            p.id,
            p.model,
            p.effort
                .map_or_else(String::new, |e| format!(", effort {}", e.id())),
            ai.tool_mode(p).id(),
            if tools.is_some() {
                " (from the next new chat on)"
            } else {
                ""
            }
        )))
    })
}

/// `ai.provider.test` (and `ai.test`): one tiny request.
pub(super) fn test(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    super::netcmds::need_assistant(ctx)?;
    let id = a.text("provider").map(str::to_owned);
    let (p, secrets_store, env) = with_ai(ctx, false, |ai| {
        Ok((
            ai.provider(id.as_deref())
                .cloned()
                .ok_or_else(|| ApiError::new("no provider is set up (ai.provider.add)"))?,
            ai.secrets(),
            ai.env(),
        ))
    })?;
    let transport = ai_core::http::system();
    let helpers = ai_core::secrets::Helpers::default();
    let client = ai_core::Client {
        transport: transport.as_ref(),
        secrets: secrets_store.as_ref(),
        helpers: &helpers,
        env: env.as_ref(),
    };
    let msgs = [ai_core::Message::user("Reply with the single word OK.")];
    let started = std::time::Instant::now();
    let turn = client
        .turn(
            &p,
            &ai_core::ChatRequest {
                model: &p.model,
                system: "",
                messages: &msgs,
                tools: &[],
                max_output: 512,
                effort: Some(Effort::Low),
            },
            &std::sync::atomic::AtomicBool::new(false),
            &mut |_| {},
        )
        // A server that cannot be reached is said as the Assistant panel
        // says it.
        .map_err(|e| ApiError::new(assistant::reach::failure_words(&p.id, &e)))?;
    Ok(Outcome {
        message: format!(
            "{} answers ({} ms): {}",
            p.id,
            started.elapsed().as_millis(),
            assistant::short(&turn.message.text(), 60)
        ),
        rows: vec![format!(
            "tokens: {} in, {} out",
            turn.usage.total_input(),
            turn.usage.output
        )],
        reloaded: false,
    })
}

/// `ai.ask` without a window: a whole exchange, tools and all (Plan or
/// Auto; Ask works as Plan here, since nobody is there to approve).
pub(super) fn ask(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    super::netcmds::need_assistant(ctx)?;
    let text = a.need("text")?.to_owned();
    let id = a.text("provider").map(str::to_owned);
    let turns = a.count_or("max_turns", 12)?;
    if a.flag_or("attached", false)? {
        return Err(ApiError::new(
            "attached=true sends the pictures attached in the window's Assistant panel; \
             without the window, name the files with images=",
        ));
    }
    let pictures = match a.text("images") {
        Some(list) => assistant::pictures::from_list(list).map_err(ApiError::new)?,
        None => Vec::new(),
    };
    let ai = match ctx.settings.as_deref() {
        Some(s) => s.ai.clone(),
        None => AiSettings::load(AiSettings::folder()),
    };
    let mode = ai.mode;
    let p = ai
        .provider(id.as_deref())
        .cloned()
        .ok_or_else(|| ApiError::new("no provider is set up (ai.provider.add)"))?;
    let transport: std::sync::Arc<dyn ai_core::http::Transport> =
        std::sync::Arc::from(ai_core::http::system());
    let mut log = Vec::new();
    let images = pictures
        .iter()
        .map(assistant::pictures::Picture::part)
        .collect();
    let chat = assistant::ask_headless_with(
        ctx.app,
        &ai,
        transport,
        &p,
        &text,
        images,
        mode,
        turns,
        &mut |e| {
            if let ai_core::Event::Notice(n) = e {
                log.push(n.clone());
            }
        },
    )
    .map_err(ApiError::new)?;
    let mut rows = log;
    rows.extend(assistant::markdown(&chat).lines().map(str::to_owned));
    Ok(Outcome {
        message: format!(
            "answered with {} ({} tokens{})",
            p.id,
            chat.usage.total(),
            if chat.cost > 0.0 {
                format!(", ${:.4}", chat.cost)
            } else {
                String::new()
            }
        ),
        rows,
        reloaded: false,
    })
}

/// `ai.chat.list`.
pub(super) fn chat_list(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    with_ai(ctx, false, |ai| {
        let chats = ai
            .chats_dir()
            .map(|d| assistant::load_chats(&d))
            .unwrap_or_default();
        Ok(Outcome {
            message: format!("{} chat(s)", chats.len()),
            rows: chats
                .iter()
                .map(|c| {
                    format!(
                        "{} — {} ({}, {} tokens)",
                        c.id,
                        c.title,
                        c.provider,
                        c.usage.total()
                    )
                })
                .collect(),
            reloaded: false,
        })
    })
}

/// `ai.chat.export`.
pub(super) fn chat_export(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let id = a.need("id")?.to_owned();
    let path = a.need("path")?.to_owned();
    with_ai(ctx, false, |ai| {
        let chats = ai
            .chats_dir()
            .map(|d| assistant::load_chats(&d))
            .unwrap_or_default();
        let c = chats
            .iter()
            .find(|c| c.id == id)
            .ok_or_else(|| ApiError::new(format!("there is no chat {id}")))?;
        let form = if path.to_ascii_lowercase().ends_with(".json") {
            assistant::ChatForm::Json
        } else {
            assistant::ChatForm::Markdown
        };
        let text = assistant::chat_text(c, form);
        std::fs::write(&path, text).map_err(|e| ApiError::new(format!("{path}: {e}")))?;
        Ok(Outcome::say(format!("chat written to {path}")))
    })
}

/// `ai.result`: write a tool result the assistant kept whole when it cut it
/// (`handle=` as the cut result named it) to a file. The window writes the
/// open chat's from memory; this reads the kept chat.
pub(super) fn result(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let id = a.need("id")?.to_owned();
    let handle = a.need("handle")?.to_owned();
    let path = a.need("path")?.to_owned();
    with_ai(ctx, false, |ai| {
        let dir = ai
            .chats_dir()
            .ok_or_else(|| ApiError::new("chats are not kept in this run"))?;
        let mut chat = assistant::load_chats(&dir)
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| ApiError::new(format!("there is no chat {id} (ai.chat.list)")))?;
        assistant::results::write(&mut chat.stash, &id, &handle, &path)
            .map(Outcome::say)
            .map_err(ApiError::new)
    })
}

/// `ai.chat.delete`.
pub(super) fn chat_delete(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let id = a.need("id")?.to_owned();
    with_ai(ctx, false, |ai| {
        let dir = ai
            .chats_dir()
            .ok_or_else(|| ApiError::new("chats are not kept in this run"))?;
        let f = dir.join(format!("{id}.json"));
        std::fs::remove_file(&f).map_err(|_| ApiError::new(format!("there is no chat {id}")))?;
        // Its sent-data log goes with it (none is fine).
        let _ = std::fs::remove_file(assistant::sent_log::path(&dir, &id));
        Ok(Outcome::say(format!("chat {id} deleted")))
    })
}

/// The most days `ai.usage days=` lists (the ledger keeps 400).
const MAX_USAGE_DAYS: usize = 400;

/// A day number as `2026-12-23` (UTC).
fn day_text(day: u64) -> String {
    let (y, m, d) = ai_core::timefmt::civil_from_days(i64::try_from(day).unwrap_or(i64::MAX));
    format!("{y:04}-{m:02}-{d:02}")
}

/// `ai.usage`.
pub(super) fn usage(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let path = a.text("path").map(str::to_owned);
    let days = a.count_or("days", 7)?;
    if days > MAX_USAGE_DAYS {
        return Err(ApiError::new(format!(
            "days={days} is more than the ledger keeps: give at most {MAX_USAGE_DAYS}"
        )));
    }
    let provider = a.text("provider").map(str::to_owned);
    with_ai(ctx, false, |ai| {
        if let Some(p) = &provider
            && ai.provider(Some(p)).is_none()
        {
            return Err(ApiError::new(format!(
                "there is no provider {p} (ai.provider.list shows them)"
            )));
        }
        let ledger = ai.ledger();
        let now = ai_core::usage::now();
        let only = provider.as_deref();
        let (_, day, month) = ledger.totals_for("", only, now);
        if let Some(p) = &path {
            std::fs::write(p, ledger.csv()).map_err(|e| ApiError::new(format!("{p}: {e}")))?;
        }
        let said = |state: ai_core::usage::BudgetState| match state {
            ai_core::usage::BudgetState::Fine => "within the budget".to_owned(),
            ai_core::usage::BudgetState::Warn(s) => format!("near the budget: {s}"),
            ai_core::usage::BudgetState::Over(s) => format!("over the budget: {s}"),
        };
        let mut rows = vec![format!("turns kept: {}", ledger.entries().len())];
        match only {
            // The total and that provider's own limits, the worse of them.
            Some(p) => rows.push(said(ai.budgets.check(&ledger, "", p, now))),
            // The total, then each provider that has limits of its own.
            None => {
                rows.push(said(ai.budgets.total.check(&ledger, "", now)));
                for (id, b) in &ai.budgets.per_provider {
                    // The words of a reached limit name the provider.
                    rows.push(match b.check_scope(&ledger, "", Some(id), now) {
                        ai_core::usage::BudgetState::Fine => {
                            format!("{id}: within its own budget")
                        }
                        s => said(s),
                    });
                }
            }
        }
        if month.unpriced > 0 {
            rows.push(format!(
                "{} turn(s) this month without a price (ai.prices)",
                month.unpriced
            ));
        }
        if days > 0 {
            let per_day = ledger.per_day(now, days as u64, only);
            if per_day.is_empty() {
                rows.push(format!("no spending in the last {days} day(s)"));
            }
            for (d, t) in per_day {
                let mut r = format!("{}: {} tokens, ${:.4}", day_text(d), t.tokens, t.usd);
                if t.unpriced > 0 {
                    r.push_str(&format!(" ({} turn(s) without a price)", t.unpriced));
                }
                rows.push(r);
            }
        }
        // Each provider's last reported rate limits (shown, never used to
        // schedule a retry).
        for (id, (at, l)) in assistant::load_limits(ai.limits_path().as_deref()) {
            if only.is_some_and(|p| !p.eq_ignore_ascii_case(&id)) {
                continue;
            }
            rows.push(format!(
                "{id}: {} (reported {})",
                l.describe(),
                ai_core::timefmt::format_rfc3339(at)
            ));
        }
        if let Some(p) = &path {
            rows.push(format!("CSV written to {p}"));
        }
        Ok(Outcome {
            message: format!(
                "{}today {} tokens, ${:.2}; this month {} tokens, ${:.2}",
                only.map_or_else(String::new, |p| format!("{p}: ")),
                day.tokens,
                day.usd,
                month.tokens,
                month.usd
            ),
            rows,
            reloaded: false,
        })
    })
}

/// `ai.budget`.
pub(super) fn budget(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let f = |k: &str| -> Result<Option<Option<f64>>, ApiError> {
        Ok(a.num(k)?.map(|v| (v > 0.0).then_some(v)))
    };
    let (cu, du, mu) = (f("chat_usd")?, f("day_usd")?, f("month_usd")?);
    let (ct, dt, mt) = (f("chat_tokens")?, f("day_tokens")?, f("month_tokens")?);
    let at = a.num("compact_at")?;
    let provider = a.text("provider").map(str::to_owned);
    let clear = a.flag_or("clear", false)?;
    with_ai(ctx, true, |ai| {
        // Which limits: a provider's own (by its id as set up), else the
        // total for all providers together.
        let scope = match &provider {
            Some(p) => Some(
                ai.provider(Some(p))
                    .ok_or_else(|| {
                        ApiError::new(format!(
                            "there is no provider {p} (ai.provider.list shows them)"
                        ))
                    })?
                    .id
                    .clone(),
            ),
            None => None,
        };
        let mut b = if clear {
            ai_core::usage::Budget::default()
        } else {
            match &scope {
                Some(id) => ai.budgets.of(id).copied().unwrap_or_default(),
                None => ai.budgets.total,
            }
        };
        if let Some(v) = cu {
            b.chat_usd = v;
        }
        if let Some(v) = du {
            b.day_usd = v;
        }
        if let Some(v) = mu {
            b.month_usd = v;
        }
        if let Some(v) = ct {
            b.chat_tokens = v.map(|x| x as u64);
        }
        if let Some(v) = dt {
            b.day_tokens = v.map(|x| x as u64);
        }
        if let Some(v) = mt {
            b.month_tokens = v.map(|x| x as u64);
        }
        if let Some(v) = at {
            ai.compact_at = Some((if v > 1.0 { v / 100.0 } else { v }).clamp(0.3, 0.98));
        }
        match &scope {
            Some(id) => ai.budgets.set(id, b),
            None => ai.budgets.total = b,
        }
        let money = |v: Option<f64>| v.map_or_else(|| "none".to_owned(), |x| format!("${x:.2}"));
        let tokens = |v: Option<u64>| v.map_or_else(|| "none".to_owned(), |x| x.to_string());
        let whose = scope.as_deref().map_or_else(
            || "all providers together".to_owned(),
            |id| format!("{id} alone"),
        );
        let mut rows = vec![
            format!(
                "per chat: {}, {} tokens",
                money(b.chat_usd),
                tokens(b.chat_tokens)
            ),
            format!(
                "per day: {}, {} tokens",
                money(b.day_usd),
                tokens(b.day_tokens)
            ),
            format!(
                "per month: {}, {} tokens",
                money(b.month_usd),
                tokens(b.month_tokens)
            ),
        ];
        if scope.is_none() {
            let own: Vec<&str> = ai.budgets.per_provider.keys().map(String::as_str).collect();
            if !own.is_empty() {
                rows.push(format!(
                    "with limits of their own: {} (ai.budget provider=<id>)",
                    own.join(", ")
                ));
            }
        }
        rows.push(format!(
            "compact at {:.0} % of the context",
            ai.compact_at.unwrap_or(0.8) * 100.0
        ));
        Ok(Outcome {
            message: if b.is_empty() {
                format!("no spending limits for {whose}")
            } else {
                format!("budget for {whose} set (warn at 80 %, ask at 100 %)")
            },
            rows,
            reloaded: false,
        })
    })
}

/// `ai.prices`.
pub(super) fn prices(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let path = a.text("path").map(str::to_owned);
    with_ai(ctx, false, |ai| {
        let t = ai.prices();
        let rows: Vec<String> = t
            .entries()
            .iter()
            .map(|m| match m.price {
                Some(p) => format!(
                    "{}: ${} in, ${} cached, ${} out per 1M; {} tokens of context — {}",
                    m.id, p.input, p.cache_read, p.output, m.context, m.source
                ),
                None => format!(
                    "{}: no price; {} tokens of context — {}",
                    m.id, m.context, m.source
                ),
            })
            .collect();
        if let Some(p) = &path {
            let template: Vec<serde_json::Value> = t
                .entries()
                .iter()
                .filter_map(|m| {
                    let pr = m.price?;
                    Some(serde_json::json!({
                        "model": m.id, "input": pr.input, "cache_read": pr.cache_read,
                        "cache_write": pr.cache_write, "output": pr.output,
                        "context": m.context, "max_output": m.max_output, "source": m.source,
                    }))
                })
                .collect();
            std::fs::write(
                p,
                serde_json::to_string_pretty(&template).unwrap_or_default(),
            )
            .map_err(|e| ApiError::new(format!("{p}: {e}")))?;
        }
        Ok(Outcome {
            message: format!(
                "{} models priced (US$ per million tokens; check before relying on them){}",
                rows.len(),
                path.map_or_else(String::new, |p| format!(
                    "; table written to {p} (edit it, save as prices.json beside the settings)"
                ))
            ),
            rows,
            reloaded: false,
        })
    })
}

/// `ai.fallback`: a provider's fallback models (`models=`: set them, empty
/// clears; without it: list them). `reset=true` is for the open chat in the
/// window, which runs it itself.
pub(super) fn fallback(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    if a.flag_or("reset", false)? {
        return Err(ApiError::new(
            "reset=true takes the open chat in the Assistant panel (the OpenStation window) back to its own provider",
        ));
    }
    if a.text("use").is_some() {
        return Err(ApiError::new(
            "use= sends the open chat's waiting request again to that provider, in the Assistant panel (the OpenStation window)",
        ));
    }
    if a.text("model").is_some() {
        return Err(ApiError::new(
            "model= goes with use=: the model the open chat's waiting request goes to",
        ));
    }
    let id = a.text("provider").map(str::to_owned);
    // `models=` given empty clears (`text` would read it as not given).
    let models = a.call().get("models").map(|m| m.trim().to_owned());
    with_ai(ctx, models.is_some(), |ai| {
        let want = id.clone().or_else(|| ai.default.clone());
        let at = ai
            .providers
            .iter()
            .position(|p| want.as_deref().is_none_or(|w| p.id.eq_ignore_ascii_case(w)))
            .ok_or_else(|| match &id {
                Some(i) => ApiError::new(format!(
                    "there is no provider {i} (ai.provider.list shows them)"
                )),
                None => ApiError::new("no provider is set up (ai.provider.add)"),
            })?;
        if let Some(list) = &models {
            let p = &ai.providers[at];
            let targets = assistant::parse_fallbacks(list, (&p.id, &p.model), &ai.providers)
                .map_err(ApiError::new)?;
            ai.providers[at].fallbacks = targets;
        }
        let p = &ai.providers[at];
        let rows: Vec<String> = p
            .fallbacks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let mut row = format!("{}. {}", i + 1, assistant::fallback_text(t, &p.id));
                if let Some(other) = &t.provider
                    && !ai
                        .providers
                        .iter()
                        .any(|x| x.id.eq_ignore_ascii_case(other))
                {
                    row.push_str(" — no such provider is set up: it is skipped");
                }
                row
            })
            .collect();
        Ok(Outcome {
            message: match (p.fallbacks.is_empty(), models.is_some()) {
                (true, true) => format!("{} has no fallback models now", p.id),
                (true, false) => format!(
                    "{} has no fallback models (ai.fallback provider={} models=…)",
                    p.id, p.id
                ),
                (false, true) => format!(
                    "{} falls back to {} model(s) when it cannot answer or declines",
                    p.id,
                    p.fallbacks.len()
                ),
                (false, false) => format!("{}'s fallback models, in order", p.id),
            },
            rows,
            reloaded: false,
        })
    })
}

/// `ai.compact`, `ai.chat.new` (and `ai.new`), `ai.stop`, `ai.continue`,
/// `ai.pin`, `ai.instructions`, `ai.chat.open`: the window's Assistant
/// panel runs them (an open chat is there).
pub(super) fn window_only(_: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    Err(ApiError::new(
        "this is for the open chat in the Assistant panel (the OpenStation window)",
    ))
}

// ---- Allow rules, the sent-data log, the context (M8-2a7) -------------------

/// `ai.allow`: the commands the assistant runs without a change card in Ask
/// mode. `name=` adds one (refused, with the reason, for a command no rule
/// can cover: `agent::allow_refusal`), with `remove=true` takes it away;
/// without `name=` it lists them. `all=` is the open chat's "Apply all in
/// this chat", which the window runs.
pub(super) fn allow(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    if a.call().get("all").is_some() {
        return Err(ApiError::new(
            "all= applies the open chat's changes without asking, in the Assistant panel (the OpenStation window)",
        ));
    }
    let remove = a.flag_or("remove", false)?;
    let Some(name) = a.text("name").map(str::to_owned) else {
        if remove {
            return Err(ApiError::new(
                "remove=true needs name= (the rule to take away)",
            ));
        }
        return with_ai(ctx, false, |ai| {
            Ok(Outcome {
                message: if ai.allow.is_empty() {
                    "no allow rules: every change of the assistant waits for your Apply in Ask mode (ai.allow name=<command>)".to_owned()
                } else {
                    format!(
                        "{} allow rule(s): the assistant runs these changes without asking in Ask mode (files still ask)",
                        ai.allow.len()
                    )
                },
                rows: assistant::allow::rows(&ai.allow),
                reloaded: false,
            })
        });
    };
    if remove {
        return with_ai(ctx, true, |ai| {
            let before = ai.allow.len();
            ai.allow.retain(|n| !n.eq_ignore_ascii_case(&name));
            if ai.allow.len() == before {
                return Err(ApiError::new(format!(
                    "there is no allow rule for {name} (ai.allow lists them)"
                )));
            }
            Ok(Outcome::say(format!(
                "the assistant's {name} waits for your Apply again in Ask mode"
            )))
        });
    }
    // A command by its name, or by its tool name (`target_spin`).
    let spec = super::find(&name)
        .or_else(|| crate::agent::spec_of(&name))
        .ok_or_else(|| ApiError::new(format!("there is no command {name} (help lists them)")))?;
    if let Some(why) = crate::agent::allow_refusal(spec) {
        return Err(ApiError::new(why));
    }
    let own = spec.name;
    with_ai(ctx, true, |ai| {
        ai.allow.retain(|n| !n.eq_ignore_ascii_case(own));
        ai.allow.insert(own.to_owned());
        Ok(Outcome::say(format!(
            "the assistant runs {own} without asking in Ask mode (ai.allow name={own} remove=true takes it back)"
        )))
    })
}

/// `ai.sent`: a kept chat's sent-data log, one row per request (`path=`
/// writes it: CSV for a `.csv` file, else its JSON lines). The window gives
/// the open chat's.
pub(super) fn sent(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let id = a.text("id").map(str::to_owned).ok_or_else(|| {
        ApiError::new("ai.sent needs id=… (ai.chat.list), or the open chat in the Assistant panel")
    })?;
    let path = a.text("path").map(str::to_owned);
    with_ai(ctx, false, |ai| {
        let dir = ai
            .chats_dir()
            .ok_or_else(|| ApiError::new("chats are not kept in this run"))?;
        let lines = assistant::sent_log::read(&dir, &id);
        if lines.is_empty() && !dir.join(format!("{id}.json")).exists() {
            return Err(ApiError::new(format!(
                "there is no chat {id} (ai.chat.list)"
            )));
        }
        let (message, rows) =
            assistant::sent_log::answer(&id, &lines, path.as_deref()).map_err(ApiError::new)?;
        Ok(Outcome {
            message,
            rows,
            reloaded: false,
        })
    })
}

/// `ai.context`: how full a kept chat's context is, part by part. The
/// window gives the open chat's (with the provider's count folded in).
pub(super) fn context(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let id = a.text("id").map(str::to_owned).ok_or_else(|| {
        ApiError::new(
            "ai.context needs id=… (ai.chat.list), or the open chat in the Assistant panel",
        )
    })?;
    with_ai(ctx, false, |ai| {
        let dir = ai
            .chats_dir()
            .ok_or_else(|| ApiError::new("chats are not kept in this run"))?;
        let chat = assistant::load_chats(&dir)
            .into_iter()
            .find(|c| c.id == id)
            .ok_or_else(|| ApiError::new(format!("there is no chat {id} (ai.chat.list)")))?;
        let provider = ai
            .provider(Some(&chat.provider))
            .or_else(|| ai.provider(None))
            .cloned();
        let (window, model, tools) = match &provider {
            Some(p) => {
                let native =
                    assistant::chain_defers(&assistant::chain_in(&ai.providers, p, &|_| true).0).0;
                (
                    assistant::window(p, &ai.prices()),
                    p.model.clone(),
                    assistant::request_tools(&chat.tools, &chat.history, native),
                )
            }
            None => (128_000, chat.provider.clone(), chat.tools.clone()),
        };
        let (message, rows) =
            assistant::context_report::report(&assistant::context_report::ContextFacts {
                chat: &chat,
                tools: &tools,
                window,
                model: &model,
                share: ai.compact_share(),
                used: None,
            });
        Ok(Outcome {
            message,
            rows,
            reloaded: false,
        })
    })
}

/// `ai.mode`.
pub(super) fn mode(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let word = a.need("mode")?;
    let m = crate::settings::PermissionMode::from_id(word)
        .ok_or_else(|| ApiError::new(format!("mode={word} is plan, ask or auto")))?;
    with_ai(ctx, true, |ai| {
        ai.mode = m;
        Ok(Outcome::say(match m {
            crate::settings::PermissionMode::Plan => {
                "the assistant proposes changes and makes none"
            }
            crate::settings::PermissionMode::Ask => "the assistant's changes wait for your Apply",
            crate::settings::PermissionMode::Auto => {
                "the assistant's changes go straight in (one undo step each)"
            }
        }))
    })
}
