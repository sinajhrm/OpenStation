//! The commands that keep or forget a kept key in the system's credential
//! store (`ai.key`, `ai.provider.remove`), in three parts, so that the
//! window can ask the store on another thread: on macOS and Linux each
//! write starts a program (`security`, `secret-tool`) that may wait for the
//! key ring's unlock dialog, up to the store's 60 s limit, and the window
//! never waits for a key store on its own thread, on any system.
//!
//! - [`plan`] reads the settings and the call (which provider, which name
//!   in the store) and registers a key with the redactor;
//! - [`KeyStoreJob::run`] asks the store, on any thread;
//! - [`finish`] counts the key change and changes the settings.
//!
//! The engine's run of these commands is the three in a row on its own
//! thread ([`run_now`]: `--exec`, scripts, the local API without a window),
//! so its results and words are the same either way (docs/decisions.md,
//! package REL-c3b).

use super::{ApiError, Args, Call, Outcome};
use crate::assistant::AiSettings;
use crate::i18n::{WorkText as W, tw};
use crate::paths::fill;
use ai_core::secrets::{self, SecretStore};
use std::sync::Arc;

/// The commands of the engine that write or delete a kept key. Every one
/// the window runs goes through its background path for them.
pub const COMMANDS: [&str; 2] = ["ai.key", "ai.provider.remove"];

/// This call keeps or forgets a kept key ([`COMMANDS`]; names ignore case).
#[must_use]
pub fn runs_in_background(call: &Call) -> bool {
    COMMANDS.iter().any(|n| n.eq_ignore_ascii_case(&call.name))
}

/// What the store is asked to do.
enum What {
    /// `ai.key` with a key: keep it.
    Keep { key: String },
    /// `ai.key` without one: forget the kept key.
    Forget,
    /// `ai.provider.remove`: forget the kept key, then the provider.
    Remove,
}

/// One planned write of the key store ([`plan`]). Holds the key until it
/// is kept; it is never shown (no `Debug`).
pub struct KeyStoreJob {
    what: What,
    /// The provider's own id (from the settings, not as typed).
    provider: String,
    /// The id as the call gave it: `ai.provider.remove` answers with it.
    asked: String,
    /// The name in the store (`OpenStation/ai/<provider>`).
    name: String,
    store: Arc<dyn SecretStore>,
    /// The settings keep keys in memory ([`AiSettings::keys_in_memory`]).
    in_memory: bool,
}

/// The job of a call of [`COMMANDS`]: the refusals the engine gives before
/// the store is asked (no such provider), and the key registered with the
/// redactor, so it is scrubbed from every text from now on, even a key
/// that is never used in this run.
///
/// # Errors
/// A missing value, a provider that is not set up, or a call of another
/// command.
pub fn plan(ai: &AiSettings, call: &Call) -> Result<KeyStoreJob, ApiError> {
    let a = Args { call };
    let remove = call.name.eq_ignore_ascii_case("ai.provider.remove");
    if !remove && !call.name.eq_ignore_ascii_case("ai.key") {
        return Err(ApiError::new(format!(
            "{} does not keep or forget a key",
            call.name
        )));
    }
    let asked = a.need(if remove { "id" } else { "provider" })?.to_owned();
    let provider = if remove {
        ai.providers
            .iter()
            .find(|x| x.id.eq_ignore_ascii_case(&asked))
    } else {
        ai.provider(Some(&asked))
    }
    .ok_or_else(|| ApiError::new(format!("there is no provider {asked}")))?
    .id
    .clone();
    let what = if remove {
        What::Remove
    } else {
        match a.text("key") {
            Some(key) => {
                secrets::Redactor::register(key);
                What::Keep {
                    key: key.to_owned(),
                }
            }
            None => What::Forget,
        }
    };
    Ok(KeyStoreJob {
        what,
        name: secrets::key_name(&provider),
        provider,
        asked,
        store: ai.secrets(),
        in_memory: ai.keys_in_memory(),
    })
}

impl KeyStoreJob {
    /// Ask the store (any thread; it may wait for the key ring's unlock
    /// dialog). `ai.provider.remove` removes the provider whatever the
    /// store answered, as it always has.
    ///
    /// # Errors
    /// The store's own sentence, when it could not keep or forget the key.
    pub fn run(&self) -> Result<(), String> {
        match &self.what {
            What::Keep { key } => self.store.set(&self.name, key),
            What::Forget => self.store.delete(&self.name),
            What::Remove => {
                let _ = self.store.delete(&self.name);
                Ok(())
            }
        }
    }

    /// The name of the kept key in the store (`OpenStation/ai/<id>`).
    #[must_use]
    pub fn key_name(&self) -> &str {
        &self.name
    }

    /// It forgets the key (rather than keeping one).
    #[must_use]
    pub fn forgets(&self) -> bool {
        !matches!(self.what, What::Keep { .. })
    }

    /// What it does, for the status bar (the provider's own id: never a
    /// word as typed).
    #[must_use]
    pub fn label(&self) -> String {
        let word = match self.what {
            What::Keep { .. } => W::KeyStoreKeepTask,
            What::Forget => W::KeyStoreForgetTask,
            What::Remove => W::KeyStoreRemoveTask,
        };
        fill(tw(word), &[&self.provider])
    }

    /// The settings file changes when it ends (`ai.provider.remove`).
    #[must_use]
    pub fn changes_settings(&self) -> bool {
        matches!(self.what, What::Remove)
    }
}

/// The end of a job whose store was asked: the key change is counted
/// ([`AiSettings::key_writes`], whatever the store answered: a failed write
/// may still have changed what it holds) and the settings change. Not
/// saved here ([`finish_and_save`]).
///
/// # Errors
/// The store's sentence, or a provider removed meanwhile.
pub fn finish(
    ai: &mut AiSettings,
    job: &KeyStoreJob,
    done: Result<(), String>,
) -> Result<Outcome, ApiError> {
    // Preferences asks the key store again after each write, whatever the
    // store answered.
    ai.note_key_write();
    let pid = &job.provider;
    match job.what {
        What::Forget => {
            done.map_err(ApiError::new)?;
            Ok(Outcome::say(format!("the key of {pid} is forgotten")))
        }
        What::Keep { .. } => {
            done.map_err(ApiError::new)?;
            Ok(Outcome::say(format!(
                "the key of {} is kept in {}",
                pid,
                if job.in_memory {
                    "memory (this run only)"
                } else {
                    "the system's credential store"
                }
            )))
        }
        What::Remove => Ok(remove_provider(ai, &job.asked)?),
    }
}

/// [`finish`], then the settings saved when it changed them (as the
/// engine saves after `ai.provider.remove`).
///
/// # Errors
/// As [`finish`], or the settings file cannot be written.
pub fn finish_and_save(
    ai: &mut AiSettings,
    job: &KeyStoreJob,
    done: Result<(), String>,
) -> Result<Outcome, ApiError> {
    let outcome = finish(ai, job, done)?;
    if job.changes_settings() {
        ai.save().map_err(ApiError::new)?;
    }
    Ok(outcome)
}

/// The refusal of a job cancelled before the store was asked (nothing
/// changed, nothing counted).
#[must_use]
pub fn cancelled(job: &KeyStoreJob) -> ApiError {
    ApiError::new(fill(tw(W::KeyStoreCancelled), &[&job.label()]))
}

/// [`plan`], [`KeyStoreJob::run`] and [`finish`] in a row, on the thread
/// that runs the command: the engine's `ai.key` and `ai.provider.remove`.
///
/// # Errors
/// As [`plan`] and [`finish`].
pub(super) fn run_now(ai: &mut AiSettings, call: &Call) -> Result<Outcome, ApiError> {
    let job = plan(ai, call)?;
    let done = job.run();
    finish(ai, &job, done)
}

/// The provider `id` taken out of the settings with its spending limits,
/// its tool mode, the fallbacks to it and the default on it.
fn remove_provider(ai: &mut AiSettings, id: &str) -> Result<Outcome, ApiError> {
    let before = ai.providers.len();
    ai.providers.retain(|x| !x.id.eq_ignore_ascii_case(id));
    if ai.providers.len() == before {
        return Err(ApiError::new(format!("there is no provider {id}")));
    }
    let had_budget = ai.budgets.of(id).is_some();
    ai.budgets.set(id, ai_core::usage::Budget::default());
    ai.tool_modes.retain(|k, _| !k.eq_ignore_ascii_case(id));
    // Nobody falls back to a provider that is gone.
    for other in &mut ai.providers {
        other.fallbacks.retain(|t| {
            t.provider
                .as_deref()
                .is_none_or(|p| !p.eq_ignore_ascii_case(id))
        });
    }
    if ai
        .default
        .as_deref()
        .is_some_and(|d| d.eq_ignore_ascii_case(id))
    {
        ai.default = ai.providers.first().map(|p| p.id.clone());
    }
    Ok(Outcome::say(if had_budget {
        format!("provider {id}, its key and its spending limits removed")
    } else {
        format!("provider {id} and its key removed")
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use ai_core::secrets::MemoryStore;

    fn settings(store: &Arc<MemoryStore>) -> AiSettings {
        let mut ai = AiSettings::with_store(None, store.clone());
        let mut p = ai_core::providers::presets().remove(0).provider;
        p.id = "Work".to_owned();
        ai.providers.push(p);
        ai
    }

    #[test]
    fn the_parts_give_what_the_engine_gives_and_only_finish_counts() {
        let store = Arc::new(MemoryStore::default());
        let mut ai = settings(&store);
        // A key: planned on the settings, kept by run, counted by finish.
        let call = Call::parse("ai.key provider=work key=osk-parts-9a8b7c6d5e4f").unwrap();
        assert!(runs_in_background(&call));
        let job = plan(&ai, &call).unwrap();
        assert_eq!(job.key_name(), "OpenStation/ai/Work");
        assert!(!job.forgets());
        assert_eq!(job.label(), "Keeping the key of Work");
        assert_eq!(ai.key_writes(), 0, "planning counts nothing");
        assert_eq!(store.get("OpenStation/ai/Work").unwrap(), None);
        // Registered at once: a text holding it is scrubbed before it is
        // kept.
        assert!(
            !secrets::Redactor::scrub("osk-parts-9a8b7c6d5e4f").contains("9a8b7c"),
            "registered when planned"
        );
        job.run().unwrap();
        assert_eq!(
            store.get("OpenStation/ai/Work").unwrap().as_deref(),
            Some("osk-parts-9a8b7c6d5e4f")
        );
        assert_eq!(ai.key_writes(), 0, "the store's part counts nothing");
        let said = finish(&mut ai, &job, Ok(())).unwrap();
        assert_eq!(
            said.message,
            "the key of Work is kept in memory (this run only)"
        );
        assert_eq!(ai.key_writes(), 1);
        // A failed write is counted and refused with the store's words.
        let e = finish(&mut ai, &job, Err("the key ring is locked".to_owned())).unwrap_err();
        assert_eq!(e.message, "the key ring is locked");
        assert_eq!(ai.key_writes(), 2);
        // Forget, and the engine's run of the same calls.
        let forget = plan(&ai, &Call::parse("ai.key provider=WORK").unwrap()).unwrap();
        assert!(forget.forgets());
        assert_eq!(forget.label(), "Forgetting the key of Work");
        let said = run_now(&mut ai, &Call::parse("ai.key provider=WORK").unwrap()).unwrap();
        assert_eq!(said.message, "the key of Work is forgotten");
        assert_eq!(store.get("OpenStation/ai/Work").unwrap(), None);
        // Refusals before the store is asked.
        let e = plan(&ai, &Call::parse("ai.key provider=nobody key=x").unwrap())
            .err()
            .unwrap();
        assert_eq!(e.message, "there is no provider nobody");
        assert!(plan(&ai, &Call::parse("ai.provider.use id=Work").unwrap()).is_err());
        assert!(!runs_in_background(
            &Call::parse("ai.provider.use id=Work").unwrap()
        ));
        assert_eq!(ai.key_writes(), 3);
    }

    #[test]
    fn remove_forgets_the_providers_own_key_and_answers_with_the_id_given() {
        let store = Arc::new(MemoryStore::default());
        let mut ai = settings(&store);
        store
            .set("OpenStation/ai/Work", "osk-remove-1f2e3d4c")
            .unwrap();
        let call = Call::parse("ai.provider.remove id=work").unwrap();
        assert!(runs_in_background(&call));
        let job = plan(&ai, &call).unwrap();
        assert!(job.forgets() && job.changes_settings());
        assert_eq!(job.label(), "Removing the provider Work");
        // The key is kept under the provider's own id, whatever case the
        // call gave.
        assert_eq!(job.key_name(), "OpenStation/ai/Work");
        job.run().unwrap();
        assert_eq!(store.get("OpenStation/ai/Work").unwrap(), None);
        let said = finish(&mut ai, &job, Ok(())).unwrap();
        assert_eq!(said.message, "provider work and its key removed");
        assert!(ai.providers.is_empty());
        // Removed meanwhile (a second remove planned before the first
        // ended): refused at its end.
        let e = finish(&mut ai, &job, Ok(())).unwrap_err();
        assert_eq!(e.message, "there is no provider work");
        assert_eq!(ai.key_writes(), 2);
        assert_eq!(
            cancelled(&job).message.split(':').next(),
            Some("Removing the provider Work")
        );
    }
}
