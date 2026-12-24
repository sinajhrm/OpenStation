//! `ai.models` (M8 stage 2, package M8-2a10): a provider's models as it
//! last reported them, and `refresh=true` to read them again from its
//! models endpoint. Reading reaches the provider, so it is refused while
//! "Use the assistant" is off, as `ai.provider.test` is. The window reads
//! the list on a thread of its own (`ui::aimodels`); without a window the
//! command waits for it. Never offered to AI clients (`crate::agent` hides
//! `ai.*`).

use super::{ApiError, Args, Ctx, Outcome};
use crate::assistant::models;
use ai_core::providers::Provider;

/// The provider `id` names (none: the default), with what signing in to it
/// takes.
type Signed = (
    Provider,
    std::sync::Arc<dyn ai_core::secrets::SecretStore>,
    std::sync::Arc<dyn ai_core::auth::Env>,
);

/// The provider of `ai.models provider=` in the settings.
///
/// # Errors
/// No such provider, or none set up.
pub(crate) fn provider_of(
    ai: &crate::assistant::AiSettings,
    id: Option<&str>,
) -> Result<Provider, ApiError> {
    ai.provider(id).cloned().ok_or_else(|| {
        ApiError::new(match id {
            Some(id) => format!("there is no provider {id} (ai.provider.list shows them)"),
            None => "no provider is set up (ai.provider.add)".to_owned(),
        })
    })
}

/// `ai.models`.
pub(super) fn models(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let refresh = a.flag_or("refresh", false)?;
    let id = a.text("provider").map(str::to_owned);
    if refresh {
        super::netcmds::need_assistant(ctx)?;
    }
    let (p, store, env): Signed = super::assistcmds::with_ai(ctx, false, |ai| {
        Ok((provider_of(ai, id.as_deref())?, ai.secrets(), ai.env()))
    })?;
    let mut read = None;
    if refresh {
        let transport = ai_core::http::system();
        let helpers = ai_core::secrets::Helpers::default();
        let client = ai_core::Client {
            transport: transport.as_ref(),
            secrets: store.as_ref(),
            helpers: &helpers,
            env: env.as_ref(),
        };
        let list = models::read(&client, &p, &std::sync::atomic::AtomicBool::new(false))
            .map_err(ApiError::new)?;
        read = Some(list.models.len());
        // `ai.json` does not change: the list has its own file.
        super::assistcmds::with_ai(ctx, false, |ai| {
            ai.keep_models(&p.id, list).map_err(ApiError::new)
        })?;
    }
    super::assistcmds::with_ai(ctx, false, |ai| {
        let (said, rows) = models::report(&p, &ai.models, &ai.prices());
        Ok(Outcome {
            message: read.map_or(said, |n| read_words(&p.id, n)),
            rows,
            reloaded: false,
        })
    })
}

/// What a reading of `id`'s models list says when it worked.
#[must_use]
pub(crate) fn read_words(id: &str, n: usize) -> String {
    crate::i18n::fill(
        crate::i18n::tw(crate::i18n::WorkText::AiModelsRead),
        &[id, &n.to_string()],
    )
}
