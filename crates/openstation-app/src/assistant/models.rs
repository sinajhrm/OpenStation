//! The models each provider says it has, the model and effort a chat uses,
//! and the cheaper model for summaries (M8 stage 2, package M8-2a10).
//!
//! - **Models lists.** `ai.models provider=<id> refresh=true` reads the
//!   provider's models endpoint ([`ai_core::providers::models`]) and keeps
//!   the list with the time it was read in `ai-models.json` beside `ai.json`
//!   (in memory for settings in memory): `{"<provider id>": {"read_at": <s
//!   since 1970>, "models": [{"id", "context", "max_output", "effort",
//!   "images"}]}}`. The window reads it on a thread of its own and keeps it
//!   when it comes; a script waits for it.
//! - **The context window** of a chat's model ([`window`]): the provider's
//!   own setting first, then what the provider reported for the model, then
//!   the price table, then 128 000.
//! - **Effort levels** offered for a model ([`efforts`]): those the provider
//!   reported, else every level OpenStation knows. Changing the effort
//!   restarts the provider's prompt cache (Anthropic: "Changing the
//!   top-level `effort` between requests does invalidate the prompt cache").
//! - **Summaries with a cheaper model** (`ai.budget summary=provider:model`,
//!   [`summary_provider`]): a chat's summary goes to that model when it is
//!   set (a model named without a provider is the chat's own provider's,
//!   even while the chat is kept on a fallback); to the model that serves
//!   the chat otherwise, and also when the summary's provider is gone or
//!   over its budget, or its request fails (the transcript says so). Its
//!   effort is `low` unless the models list says otherwise
//!   ([`summary_effort`]).
//!
//! The full story: docs/decisions.md, package M8-2a10.

use crate::i18n::{WorkText as W, fill, tw};
use ai_core::Effort;
use ai_core::providers::{FallbackTarget, Provider, ReportedModel};
use ai_core::usage::PriceTable;
use mcp::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

/// One provider's models list as it was read.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModelList {
    /// When it was read (s since 1970).
    pub read_at: u64,
    /// The models, in the provider's order.
    pub models: Vec<ReportedModel>,
}

/// Every provider's last models list, by provider id (`ai-models.json`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModelLists {
    lists: BTreeMap<String, ModelList>,
}

impl ModelLists {
    /// The list of the provider `id` (its case ignored), when one was read.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&ModelList> {
        self.lists
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(id))
            .map(|(_, l)| l)
    }

    /// Keep `list` as the provider `id`'s (an earlier one goes).
    pub fn set(&mut self, id: &str, list: ModelList) {
        self.lists.retain(|k, _| !k.eq_ignore_ascii_case(id));
        self.lists.insert(id.to_owned(), list);
    }

    /// What the provider `id` reported about `model` (exact id, case
    /// ignored).
    #[must_use]
    pub fn find(&self, id: &str, model: &str) -> Option<&ReportedModel> {
        self.get(id)?
            .models
            .iter()
            .find(|m| m.id.eq_ignore_ascii_case(model.trim()))
    }

    /// As `ai-models.json` holds them.
    #[must_use]
    pub fn to_json(&self) -> Value {
        Value::Object(
            self.lists
                .iter()
                .map(|(id, l)| {
                    (
                        id.clone(),
                        json!({
                            "read_at": l.read_at,
                            "models": l.models.iter().map(ReportedModel::to_json).collect::<Vec<_>>(),
                        }),
                    )
                })
                .collect(),
        )
    }

    /// From `ai-models.json`'s text; what cannot be read is left out.
    #[must_use]
    pub fn from_json(v: &Value) -> Self {
        let lists = v
            .as_object()
            .map(|m| {
                m.iter()
                    .map(|(id, x)| {
                        (
                            id.clone(),
                            ModelList {
                                read_at: x.get("read_at").and_then(Value::as_u64).unwrap_or(0),
                                models: x
                                    .get("models")
                                    .and_then(Value::as_array)
                                    .map(|a| {
                                        a.iter().filter_map(ReportedModel::from_json).collect()
                                    })
                                    .unwrap_or_default(),
                            },
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self { lists }
    }

    /// The lists kept at `path` (none: empty; a file that cannot be read
    /// is as none).
    #[must_use]
    pub fn load(path: Option<&Path>) -> Self {
        path.and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map_or_else(Self::default, |v| Self::from_json(&v))
    }

    /// Keep them at `path`.
    ///
    /// # Errors
    /// The file cannot be written (its path and the system's words).
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::fs::write(
            path,
            serde_json::to_string_pretty(&self.to_json()).unwrap_or_default(),
        )
        .map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// The file beside `ai.json` that keeps the lists.
pub const MODELS_FILE: &str = "ai-models.json";

impl super::AiSettings {
    /// Where the models lists are kept (none in memory).
    #[must_use]
    pub fn models_path(&self) -> Option<std::path::PathBuf> {
        self.where_
            .as_ref()
            .and_then(|p| p.parent().map(|d| d.join(MODELS_FILE)))
    }

    /// Keep `list` as the provider `id`'s models list, on disk too when
    /// these settings have a folder.
    ///
    /// # Errors
    /// The file cannot be written (the list is kept in memory all the same).
    pub fn keep_models(&mut self, id: &str, list: ModelList) -> Result<(), String> {
        std::sync::Arc::make_mut(&mut self.models).set(id, list);
        match self.models_path() {
            Some(path) => self.models.save(&path),
            None => Ok(()),
        }
    }
}

/// When nothing says how large a model's context is (tokens).
pub const DEFAULT_WINDOW: u64 = 128_000;

/// The context window of `p`'s model (tokens): the provider's own setting,
/// else what the provider reported for the model, else the price table,
/// else [`DEFAULT_WINDOW`].
#[must_use]
pub fn window(p: &Provider, lists: &ModelLists, prices: &PriceTable) -> u64 {
    p.context_window
        .or_else(|| lists.find(&p.id, &p.model).and_then(|m| m.context))
        .or_else(|| prices.lookup(&p.model).map(|m| m.context))
        .unwrap_or(DEFAULT_WINDOW)
}

/// The effort levels to offer for `p`'s model, and whether the provider
/// said them: the reported ones when its list names some, else every level
/// OpenStation knows.
#[must_use]
pub fn efforts(p: &Provider, lists: &ModelLists) -> (Vec<Effort>, bool) {
    match lists.find(&p.id, &p.model).map(ReportedModel::efforts) {
        Some(levels) if !levels.is_empty() => (levels, true),
        _ => (Effort::ALL.to_vec(), false),
    }
}

/// Read `ai.budget summary=`: empty, `none` or `off` clears it (summaries
/// go to the chat's model); `provider:model` is that model of that
/// provider, when the part before the first `:` is the id of a provider set
/// up; anything else is a model of the provider that serves the chat
/// (`qwen3:8b` stays whole, as in `ai.fallback models=`).
#[must_use]
pub fn parse_summary(text: &str, providers: &[Provider]) -> Option<FallbackTarget> {
    let t = text.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("off") {
        return None;
    }
    if let Some((id, model)) = t.split_once(':')
        && let Some(p) = providers
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(id.trim()))
        && !model.trim().is_empty()
    {
        return Some(FallbackTarget {
            provider: Some(p.id.clone()),
            model: model.trim().to_owned(),
        });
    }
    Some(FallbackTarget {
        provider: None,
        model: t.to_owned(),
    })
}

/// The summary model in words: `claude-haiku-5-5 (anthropic)`, or the
/// model alone with "the chat's provider".
#[must_use]
pub fn summary_text(t: &FallbackTarget) -> String {
    match &t.provider {
        Some(p) => format!("{} ({p})", t.model),
        None => format!("{} (the chat's provider)", t.model),
    }
}

/// A note for `ai.budget`'s answer when `target` (read by
/// [`parse_summary`] from `text`) names no provider although `text` holds a
/// `:`: the part before it is no provider set up, so the whole is taken for
/// a model of the chat's provider `own` (right for `qwen3:8b`, wrong for a
/// misspelt provider). No note when `own`'s models list names the model.
#[must_use]
pub fn summary_note(target: &FallbackTarget, own: &Provider, lists: &ModelLists) -> Option<String> {
    if target.provider.is_some() {
        return None;
    }
    let (before, _) = target.model.split_once(':')?;
    if lists.find(&own.id, &target.model).is_some() {
        return None;
    }
    Some(fill(
        tw(W::AiSummaryNoProvider),
        &[before.trim(), &target.model, &own.id],
    ))
}

/// The effort a summary asks `p`'s model for: `low`, unless `p`'s models
/// list says otherwise. A model the list names with levels gets `low` when
/// it takes it, else its lowest level; a model it names with none, in a
/// list that names levels for other models (the provider reports them), is
/// asked with no effort at all.
#[must_use]
pub fn summary_effort(p: &Provider, lists: &ModelLists) -> Option<Effort> {
    let low = Some(Effort::Low);
    let Some(list) = lists.get(&p.id) else {
        return low;
    };
    let Some(m) = list
        .models
        .iter()
        .find(|m| m.id.eq_ignore_ascii_case(p.model.trim()))
    else {
        return low;
    };
    let levels = m.efforts();
    if levels.is_empty() {
        if list.models.iter().any(|m| !m.efforts().is_empty()) {
            None
        } else {
            low
        }
    } else if levels.contains(&Effort::Low) {
        low
    } else {
        levels.first().copied()
    }
}

/// The provider a chat's summary goes to: `target`'s model on its provider
/// (none: the chat's own provider `own`, never a fallback the chat is kept
/// on), its own fallback models not followed. `serving` is the provider
/// that serves the chat now. `allowed(provider id)` is false when that
/// provider's budget is reached.
///
/// # Errors
/// The words for the transcript when the target cannot be used (its
/// provider is not set up, or its budget is reached): the summary then goes
/// to `serving`.
pub fn summary_provider(
    target: &FallbackTarget,
    own: &Provider,
    serving: &Provider,
    providers: &[Provider],
    allowed: &dyn Fn(&str) -> bool,
) -> Result<Provider, String> {
    let base = match target.provider.as_deref() {
        None => Some(own),
        Some(id) if id.eq_ignore_ascii_case(&own.id) => Some(own),
        Some(id) if id.eq_ignore_ascii_case(&serving.id) => Some(serving),
        Some(id) => providers.iter().find(|p| p.id.eq_ignore_ascii_case(id)),
    };
    let Some(base) = base else {
        return Err(format!(
            "the summary model {} is not used: no such provider is set up; the chat's own model summarizes",
            summary_text(target)
        ));
    };
    if !allowed(&base.id) {
        return Err(format!(
            "the summary model {} is not used: its budget is reached; the chat's own model summarizes",
            summary_text(target)
        ));
    }
    let mut p = base.clone();
    p.model.clone_from(&target.model);
    p.fallbacks = Vec::new();
    Ok(p)
}

/// A time as `2026-12-24 10:03 UTC`.
#[must_use]
pub fn when_text(unix_s: u64) -> String {
    let days = i64::try_from(unix_s / 86_400).unwrap_or(i64::MAX);
    let (y, m, d) = ai_core::timefmt::civil_from_days(days);
    let s = unix_s % 86_400;
    let at = format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", s / 3600, s / 60 % 60);
    fill(tw(W::AiModelsWhenUtc), &[&at])
}

/// One reported model as a row: `claude-opus-5-5 (in use): context 1000000,
/// output 128000, effort low medium high xhigh max, pictures yes`; what the
/// provider did not say is left out. Its words are the UI's
/// ([`crate::i18n`]).
#[must_use]
pub fn model_row(m: &ReportedModel, in_use: bool) -> String {
    let mut facts = Vec::new();
    if let Some(c) = m.context {
        facts.push(fill(tw(W::AiModelRowContext), &[&c.to_string()]));
    }
    if let Some(o) = m.max_output {
        facts.push(fill(tw(W::AiModelRowOutput), &[&o.to_string()]));
    }
    if !m.effort.is_empty() {
        facts.push(fill(tw(W::AiModelRowEffort), &[&m.effort.join(" ")]));
    }
    if let Some(i) = m.images {
        facts.push(
            tw(if i {
                W::AiModelRowPicturesYes
            } else {
                W::AiModelRowPicturesNo
            })
            .to_owned(),
        );
    }
    let head = if in_use {
        fill(tw(W::AiModelRowInUse), &[&m.id])
    } else {
        m.id.clone()
    };
    if facts.is_empty() {
        head
    } else {
        fill(tw(W::AiModelRowFacts), &[&head, &facts.join(", ")])
    }
}

/// What `ai.models` says about `p`: its sentence and a row per model (the
/// model in use marked), then the context window the chats use.
#[must_use]
pub fn report(p: &Provider, lists: &ModelLists, prices: &PriceTable) -> (String, Vec<String>) {
    let win = window(p, lists, prices);
    let Some(list) = lists.get(&p.id) else {
        return (
            format!(
                "no list of {}'s models has been read yet (ai.models provider={} refresh=true reads it)",
                p.id, p.id
            ),
            vec![format!(
                "{} uses {}, context window {win} tokens",
                p.id, p.model
            )],
        );
    };
    let mut rows: Vec<String> = list
        .models
        .iter()
        .map(|m| model_row(m, m.id.eq_ignore_ascii_case(&p.model)))
        .collect();
    if lists.find(&p.id, &p.model).is_none() {
        rows.push(format!(
            "{} uses {}, which its list does not name",
            p.id, p.model
        ));
    }
    rows.push(format!("context window of {}: {win} tokens", p.model));
    (
        format!(
            "{}: {} models, read {}",
            p.id,
            list.models.len(),
            when_text(list.read_at)
        ),
        rows,
    )
}

/// Read `p`'s models list now (the caller's thread waits): through
/// `client`, as a turn is signed in. Failures in the words the Assistant
/// panel uses ([`super::reach::failure_words`]).
///
/// # Errors
/// The list could not be read.
pub fn read(
    client: &ai_core::Client<'_>,
    p: &Provider,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<ModelList, String> {
    let models = client
        .models(p, cancel)
        .map_err(|e| super::reach::failure_words(&p.id, &e))?;
    Ok(ModelList {
        read_at: ai_core::usage::now(),
        models,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn provider(id: &str, model: &str) -> Provider {
        let mut p = ai_core::providers::presets().remove(0).provider;
        p.id = id.to_owned();
        p.model = model.to_owned();
        p
    }

    fn reported(id: &str, context: Option<u64>, effort: &[&str]) -> ReportedModel {
        ReportedModel {
            id: id.to_owned(),
            context,
            max_output: None,
            effort: effort.iter().map(|e| (*e).to_owned()).collect(),
            images: None,
        }
    }

    #[test]
    fn window_prefers_reported_over_catalogue() {
        let prices = PriceTable::default();
        // A model the price table knows (1 000 000 tokens there).
        let mut p = provider("anthropic", "claude-opus-5-5");
        let known = prices.lookup("claude-opus-5-5").unwrap().context;
        let mut lists = ModelLists::default();
        assert_eq!(window(&p, &lists, &prices), known);
        // The provider reports another window: that one wins.
        lists.set(
            "anthropic",
            ModelList {
                read_at: 1,
                models: vec![reported("claude-opus-5-5", Some(400_000), &[])],
            },
        );
        assert_eq!(window(&p, &lists, &prices), 400_000);
        // Another provider's list says nothing about this one.
        let other = provider("gateway", "claude-opus-5-5");
        assert_eq!(window(&other, &lists, &prices), known);
        // A reported model without a context: the price table.
        lists.set(
            "anthropic",
            ModelList {
                read_at: 2,
                models: vec![reported("claude-opus-5-5", None, &[])],
            },
        );
        assert_eq!(window(&p, &lists, &prices), known);
        // The provider's own setting beats everything.
        p.context_window = Some(9_000);
        assert_eq!(window(&p, &lists, &prices), 9_000);
        // Nothing known at all.
        let unknown = provider("x", "no-such-model");
        assert_eq!(window(&unknown, &lists, &prices), DEFAULT_WINDOW);
        // Ids match whatever their case.
        lists.set(
            "X",
            ModelList {
                read_at: 3,
                models: vec![reported("No-Such-Model", Some(77_000), &[])],
            },
        );
        assert_eq!(window(&unknown, &lists, &prices), 77_000);
    }

    #[test]
    fn efforts_come_from_the_list_when_it_names_them() {
        let p = provider("anthropic", "m");
        let mut lists = ModelLists::default();
        assert_eq!(efforts(&p, &lists), (Effort::ALL.to_vec(), false));
        lists.set(
            "anthropic",
            ModelList {
                read_at: 1,
                models: vec![reported("m", None, &["low", "high"])],
            },
        );
        assert_eq!(efforts(&p, &lists), (vec![Effort::Low, Effort::High], true));
        // A model that names none: every level.
        lists.set(
            "anthropic",
            ModelList {
                read_at: 1,
                models: vec![reported("m", None, &[])],
            },
        );
        assert!(!efforts(&p, &lists).1);
    }

    #[test]
    fn lists_round_trip_and_survive_a_bad_file() {
        let mut lists = ModelLists::default();
        lists.set(
            "anthropic",
            ModelList {
                read_at: 1_766_000_000,
                models: vec![
                    reported("a", Some(5), &["low"]),
                    ReportedModel {
                        id: "b".into(),
                        context: None,
                        max_output: Some(9),
                        effort: Vec::new(),
                        images: Some(false),
                    },
                ],
            },
        );
        assert_eq!(ModelLists::from_json(&lists.to_json()), lists);
        let dir = std::env::temp_dir().join(format!(
            "openstation-models-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let path = dir.join("ai-models.json");
        assert_eq!(ModelLists::load(Some(&path)), ModelLists::default());
        lists.save(&path).unwrap();
        assert_eq!(ModelLists::load(Some(&path)), lists);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(ModelLists::load(Some(&path)), ModelLists::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn summary_targets_read_and_resolve() {
        let a = provider("anthropic", "claude-opus-5-5");
        let o = provider("openai", "gpt-6.2-sol");
        let all = [a.clone(), o.clone()];
        assert_eq!(parse_summary("", &all), None);
        assert_eq!(parse_summary(" none ", &all), None);
        assert_eq!(
            parse_summary("OpenAI:gpt-mini", &all),
            Some(FallbackTarget {
                provider: Some("openai".into()),
                model: "gpt-mini".into()
            })
        );
        // Not a provider before the colon: a model name of the chat's
        // provider.
        assert_eq!(
            parse_summary("qwen3:8b", &all),
            Some(FallbackTarget {
                provider: None,
                model: "qwen3:8b".into()
            })
        );
        let yes = |_: &str| true;
        // The chat's provider, with the summary's model and no fallbacks.
        let mut serving = a.clone();
        serving.fallbacks = vec![FallbackTarget {
            provider: None,
            model: "x".into(),
        }];
        let same = FallbackTarget {
            provider: None,
            model: "claude-haiku-5-5".into(),
        };
        let p = summary_provider(&same, &serving, &serving, &all, &yes).unwrap();
        assert_eq!(
            (p.id.as_str(), p.model.as_str()),
            ("anthropic", "claude-haiku-5-5")
        );
        assert!(p.fallbacks.is_empty());
        // Another provider set up.
        let there = parse_summary("openai:gpt-mini", &all).unwrap();
        let p = summary_provider(&there, &serving, &serving, &all, &yes).unwrap();
        assert_eq!((p.id.as_str(), p.model.as_str()), ("openai", "gpt-mini"));
        assert_eq!(p.base_url, o.base_url);
        // Gone, or over its budget: refused in words.
        let gone = FallbackTarget {
            provider: Some("removed".into()),
            model: "m".into(),
        };
        assert!(
            summary_provider(&gone, &serving, &serving, &all, &yes)
                .unwrap_err()
                .contains("no such provider")
        );
        let over = |id: &str| id != "openai";
        assert!(
            summary_provider(&there, &serving, &serving, &all, &over)
                .unwrap_err()
                .contains("budget is reached")
        );
    }

    #[test]
    fn a_summary_model_without_a_provider_goes_to_the_chats_own_provider() {
        // The chat's provider is anthropic; the chat is kept on a local
        // fallback after an overload. A model named without a provider is
        // the chat's own provider's, not the fallback's.
        let own = provider("anthropic", "claude-opus-5-5");
        let mut local = provider("ollama", "qwen3:8b");
        local.base_url = "http://127.0.0.1:11434/v1".into();
        let all = [own.clone(), local.clone()];
        let yes = |_: &str| true;
        let t = parse_summary("claude-haiku-5-5", &all).unwrap();
        let p = summary_provider(&t, &own, &local, &all, &yes).unwrap();
        assert_eq!(
            (p.id.as_str(), p.model.as_str(), p.base_url.as_str()),
            ("anthropic", "claude-haiku-5-5", own.base_url.as_str())
        );
        // Named with the serving fallback's provider: that one.
        let t = parse_summary("ollama:qwen3:4b", &all).unwrap();
        let p = summary_provider(&t, &own, &local, &all, &yes).unwrap();
        assert_eq!((p.id.as_str(), p.model.as_str()), ("ollama", "qwen3:4b"));
    }

    #[test]
    fn a_summary_asks_low_effort_unless_the_list_says_otherwise() {
        let p = provider("anthropic", "small");
        let mut lists = ModelLists::default();
        // No list, or a list that does not name the model: low.
        assert_eq!(summary_effort(&p, &lists), Some(Effort::Low));
        lists.set(
            "anthropic",
            ModelList {
                read_at: 1,
                models: vec![reported("big", None, &["low", "high"])],
            },
        );
        assert_eq!(summary_effort(&p, &lists), Some(Effort::Low));
        // The provider reports levels, and names this model with none:
        // no effort at all.
        lists.set(
            "anthropic",
            ModelList {
                read_at: 2,
                models: vec![
                    reported("big", None, &["low", "high"]),
                    reported("Small", None, &[]),
                ],
            },
        );
        assert_eq!(summary_effort(&p, &lists), None);
        // A list that reports no levels for any model (OpenAI's ids only):
        // low, as before.
        lists.set(
            "anthropic",
            ModelList {
                read_at: 3,
                models: vec![reported("small", None, &[]), reported("big", None, &[])],
            },
        );
        assert_eq!(summary_effort(&p, &lists), Some(Effort::Low));
        // Levels without low: the lowest named.
        lists.set(
            "anthropic",
            ModelList {
                read_at: 4,
                models: vec![reported("small", None, &["high", "max"])],
            },
        );
        assert_eq!(summary_effort(&p, &lists), Some(Effort::High));
    }

    #[test]
    fn a_colon_without_a_provider_is_noted() {
        let own = provider("anthropic", "claude-opus-5-5");
        let all = [own.clone(), provider("openai", "gpt-6.2-sol")];
        let mut lists = ModelLists::default();
        // A misspelt provider: read as a model of the chat's provider, and
        // said.
        let t = parse_summary("opnai:gpt-mini", &all).unwrap();
        assert_eq!(t.provider, None);
        let note = summary_note(&t, &own, &lists).unwrap();
        assert_eq!(
            note,
            "opnai is not a provider set up: opnai:gpt-mini goes to anthropic as a model name (provider:model names another provider)"
        );
        // A provider named, or no colon: nothing to say.
        let named = parse_summary("openai:gpt-mini", &all).unwrap();
        assert_eq!(summary_note(&named, &own, &lists), None);
        let plain = parse_summary("claude-haiku-5-5", &all).unwrap();
        assert_eq!(summary_note(&plain, &own, &lists), None);
        // The chat's provider lists the model: nothing to say either.
        lists.set(
            "anthropic",
            ModelList {
                read_at: 1,
                models: vec![reported("opnai:gpt-mini", None, &[])],
            },
        );
        assert_eq!(summary_note(&t, &own, &lists), None);
    }

    #[test]
    fn the_report_names_the_list_and_the_window() {
        let prices = PriceTable::default();
        let p = provider("anthropic", "claude-test");
        let mut lists = ModelLists::default();
        let (said, rows) = report(&p, &lists, &prices);
        assert!(said.starts_with("no list of anthropic's models"), "{said}");
        assert_eq!(
            rows,
            ["anthropic uses claude-test, context window 128000 tokens"]
        );
        lists.set(
            "anthropic",
            ModelList {
                // 2026-12-24 10:03:00 UTC.
                read_at: 1_798_106_580,
                models: vec![
                    ReportedModel {
                        id: "claude-test".into(),
                        context: Some(300_000),
                        max_output: Some(64_000),
                        effort: vec!["low".into(), "max".into()],
                        images: Some(true),
                    },
                    reported("other", None, &[]),
                ],
            },
        );
        let (said, rows) = report(&p, &lists, &prices);
        assert_eq!(said, "anthropic: 2 models, read 2026-12-24 10:03 UTC");
        assert_eq!(
            rows,
            [
                "claude-test (in use): context 300000, output 64000, effort low max, pictures yes",
                "other",
                "context window of claude-test: 300000 tokens",
            ]
        );
    }
}
