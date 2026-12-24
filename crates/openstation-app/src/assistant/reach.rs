//! A provider that cannot be reached (M8 stage 2, the milestone's "offline
//! detection"): the words the Assistant panel, the status bar and
//! `ai.provider.test` show, and the provider on this computer the panel
//! offers instead.
//!
//! The fallback chain already moves to a fallback model on another provider
//! when the network fails ([`ai_core::client::FallbackReason::Network`]), one
//! on this computer included. What reaches the panel is a request that no
//! provider of its chain answered; the panel then offers a provider on this
//! computer that the request did not try: first one of the chat's own
//! fallback models, then any set up. Its button runs `ai.fallback use=<id>
//! model=<model>` with the model it offers, which sends the same request
//! again to that model in the same chat. Rules and choices:
//! docs/decisions.md, package M8-2a6.

use crate::i18n::{WorkText as W, fill, tw};
use ai_core::client::TurnError;
use ai_core::http::Reach;
use ai_core::providers::Provider;

/// A request no provider of its chain could reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unreachable {
    /// The host that could not be reached (the host alone, never a path
    /// or a query).
    pub host: String,
    /// Why.
    pub why: Reach,
    /// What the panel and the status bar say.
    pub words: String,
    /// A provider on this computer the request did not try (its id and the
    /// model it would answer with), offered instead.
    pub local: Option<(String, String)>,
}

/// "Cannot reach api.example.com: the name does not resolve. Check the
/// network connection or the proxy; providers on this computer still work."
#[must_use]
pub fn words(host: &str, why: Reach) -> String {
    let advice = why.advice();
    let mut chars = advice.chars();
    let advice = match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
        None => String::new(),
    };
    fill(tw(W::AssistUnreachable), &[host, why.sentence(), &advice])
}

/// A failed turn of `provider` in words: [`words`] when it could not be
/// reached (the sentence names the host), else the provider's id and the
/// error.
#[must_use]
pub fn failure_words(provider: &str, e: &TurnError) -> String {
    match e {
        TurnError::Offline { host, why } => words(host, *why),
        other => format!("{provider}: {other}"),
    }
}

/// The provider on this computer to offer when a request of a chat with
/// `own` could not reach its provider: the first of `own`'s fallback models
/// whose provider is on this computer, else the first such provider set up
/// (with its own model); never one the request tried (`tried`: provider
/// ids).
#[must_use]
pub fn local_offer(
    providers: &[Provider],
    own: &Provider,
    tried: &[String],
) -> Option<(String, String)> {
    let usable = |id: &str| {
        providers
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(id))
            .filter(|p| p.is_local() && !tried.iter().any(|t| t.eq_ignore_ascii_case(&p.id)))
    };
    own.fallbacks
        .iter()
        .find_map(|t| {
            let p = usable(t.provider.as_deref()?)?;
            Some((p.id.clone(), t.model.clone()))
        })
        .or_else(|| {
            providers
                .iter()
                .find_map(|p| usable(&p.id))
                .map(|p| (p.id.clone(), p.model.clone()))
        })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn provider(id: &str, url: &str, model: &str) -> Provider {
        let mut p = ai_core::providers::presets().remove(0).provider;
        p.id = id.to_owned();
        p.base_url = url.to_owned();
        p.model = model.to_owned();
        p
    }

    #[test]
    fn the_words_name_the_host_and_what_to_do() {
        assert_eq!(
            words("api.example.com", Reach::NoName),
            "Cannot reach api.example.com: the name does not resolve. Check the network \
             connection or the proxy; providers on this computer still work."
        );
        // Every case: the host, ai-core's sentence and its advice.
        for why in Reach::ALL {
            let w = words("h.example", why);
            assert!(w.starts_with("Cannot reach h.example: "), "{w}");
            assert!(w.contains(why.sentence()) && w.ends_with('.'), "{w}");
        }
        let offline = TurnError::Offline {
            host: "api.example.com".into(),
            why: Reach::TimedOut,
        };
        assert_eq!(
            failure_words("anthropic", &offline),
            words("api.example.com", Reach::TimedOut)
        );
        assert_eq!(
            failure_words("anthropic", &TurnError::Network("reset".into())),
            "anthropic: reset"
        );
    }

    #[test]
    fn the_offer_is_a_provider_on_this_computer_not_tried() {
        let mut cloud = provider("anthropic", "https://api.anthropic.com", "claude-opus-5-5");
        let other = provider("openai", "https://api.openai.com/v1", "gpt-6.2-sol");
        let ollama = provider("ollama", "http://localhost:11434/v1", "qwen3");
        let studio = provider("lmstudio", "http://127.0.0.1:1234/v1", "local-model");
        let all = vec![cloud.clone(), other.clone(), ollama.clone(), studio.clone()];
        let tried = vec!["anthropic".to_owned()];
        // No fallback models: the first provider on this computer.
        assert_eq!(
            local_offer(&all, &cloud, &tried),
            Some(("ollama".into(), "qwen3".into()))
        );
        // A fallback model on this computer comes first, with its model.
        cloud.fallbacks = vec![
            ai_core::providers::FallbackTarget {
                provider: Some("openai".into()),
                model: "gpt-6.2-sol".into(),
            },
            ai_core::providers::FallbackTarget {
                provider: Some("LMStudio".into()),
                model: "small".into(),
            },
        ];
        assert_eq!(
            local_offer(&all, &cloud, &tried),
            Some(("lmstudio".into(), "small".into()))
        );
        // One the request tried is never offered.
        let tried = vec!["anthropic".into(), "lmstudio".into(), "OLLAMA".into()];
        assert_eq!(local_offer(&all, &cloud, &tried), None);
        // None set up on this computer: nothing to offer.
        assert_eq!(
            local_offer(&[cloud.clone(), other], &cloud, &["anthropic".into()]),
            None
        );
    }
}
