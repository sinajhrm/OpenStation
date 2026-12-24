//! The tokens of OAuth sign-ins while OpenStation runs: read from the
//! credential store once per provider, renewed before they run out, and
//! renewed by one thread and one OpenStation program at a time.
//!
//! - [`TokenCache::access_token`] is what the sign-in step asks for: the
//!   access token of a provider, renewed first when it is due
//!   ([`needs_refresh`]) or was refused ([`TokenCache::force`]).
//! - One slot per provider, behind its own lock: two chats of one window
//!   never renew the same sign-in twice.
//! - With a lock folder ([`TokenCache::set_lock_dir`]: the settings
//!   folder), a renewal also holds a lock file there, and reads the kept
//!   sign-in again once it holds it: when another OpenStation program (a
//!   second window, `--mcp`, `--serve`) renewed it meanwhile, its tokens are
//!   taken and nothing is renewed. Servers whose refresh tokens are used
//!   only once (OpenAI's Sign in with ChatGPT guide: "serialize refreshes
//!   for the same session so two processes do not race a rotating token")
//!   would otherwise end the sign-in.
//! - [`TokenCache::sign_out`] ends a sign-in on the server where it can
//!   and always forgets its tokens here.
//!
//! The full story: docs/decisions.md, package M8-3a4.

use super::flow::{self, Ctx, Record, Revoked};
use super::token::TokenSet;
use super::{OAuth, OAuthError, Profile, store};
use crate::crypto::{hex, sha256};
use crate::secrets::{Redactor, SecretStore};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// The least time before its end at which an access token is renewed
/// (seconds). OpenStation's choice (brief M8-3a4): a tenth of the token's
/// lifetime, at least this and at most [`MARGIN_MAX`].
pub const MARGIN_MIN: u64 = 60;

/// The most time before its end at which an access token is renewed
/// (seconds); see [`MARGIN_MIN`].
pub const MARGIN_MAX: u64 = 300;

/// How long a renewal waits for another program's lock file before it
/// gives up. OpenStation's choice (brief M8-3a4).
pub const LOCK_WAIT: Duration = Duration::from_secs(10);

/// A lock file older than this is taken to be left by a program that
/// ended without removing it, and is taken over. OpenStation's choice
/// (brief M8-3a4).
pub const LOCK_STALE: Duration = Duration::from_secs(120);

/// How often a waiting renewal looks at the lock file and at Stop.
const LOCK_POLL: Duration = Duration::from_millis(50);

/// How long before its end an access token is renewed: a tenth of its
/// lifetime, between [`MARGIN_MIN`] and [`MARGIN_MAX`] seconds.
#[must_use]
pub fn refresh_margin(t: &TokenSet) -> u64 {
    t.expires_at.map_or(MARGIN_MIN, |end| {
        (end.saturating_sub(t.saved_at) / 10).clamp(MARGIN_MIN, MARGIN_MAX)
    })
}

/// The access token has run out at `now` (unix seconds). A token whose
/// answer gave no lifetime never runs out here; the server says so with a
/// refusal.
#[must_use]
pub fn expired(t: &TokenSet, now: u64) -> bool {
    t.expires_at.is_some_and(|end| now >= end)
}

/// The access token is due for renewal at `now` (unix seconds): it has run
/// out, or it is within [`refresh_margin`] of its end and the server's
/// `earliest_refresh_at` (when it gave one) has passed.
// ASSUMPTION: `earliest_refresh_at` (Sign in with ChatGPT) is not
// explained by OpenAI's guide. It is read as "not before this time", and
// overridden only when the token has run out or was refused (brief M8-3a4,
// assumptions).
#[must_use]
pub fn needs_refresh(t: &TokenSet, now: u64) -> bool {
    let Some(end) = t.expires_at else {
        return false;
    };
    if now >= end {
        return true;
    }
    now.saturating_add(refresh_margin(t)) >= end && t.earliest_refresh_at.is_none_or(|at| now >= at)
}

/// The sign-in of one provider as this program knows it.
#[derive(Default)]
struct Slot {
    /// The kept sign-in (`None`: none is kept).
    rec: Option<Record>,
    /// `rec` was read from the store.
    loaded: bool,
    /// The provider refused the access token: renew it at the next use,
    /// whatever its time.
    forced: bool,
}

/// A lock that a panicked holder left behind is still usable: the data are
/// replaced as a whole, never left half-written.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The tokens of OAuth sign-ins, by provider id (see the top of this
/// file). One per credential store; it lives in
/// [`Helpers`](crate::secrets::Helpers).
#[derive(Default)]
pub struct TokenCache {
    slots: Mutex<HashMap<String, Arc<Mutex<Slot>>>>,
    lock_dir: OnceLock<PathBuf>,
    /// How long a renewal waits for another program's lock file (`None`:
    /// [`LOCK_WAIT`]; shorter in this file's tests).
    lock_wait: Option<Duration>,
}

impl std::fmt::Debug for TokenCache {
    /// How many sign-ins are known and whether renewals are locked across
    /// programs; never a token, an account or the folder.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenCache")
            .field("providers", &lock(&self.slots).len())
            .field("locked_across_programs", &self.lock_dir.get().is_some())
            .finish()
    }
}

/// What [`TokenCache::sign_out`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignedOut {
    /// The server ended the sign-in, and its tokens are gone here.
    Revoked,
    /// The server offers no way to end a sign-in (or nothing that could be
    /// ended was kept); the tokens are gone here.
    LocalOnly,
    /// The tokens are gone here, but the server did not confirm that it
    /// ended the sign-in: no answer, an error, or Stop.
    NotConfirmed(OAuthError),
    /// Nobody was signed in.
    WasNotSignedIn,
}

impl SignedOut {
    /// The sentence to add after a sign-out that the server did not
    /// confirm; `None` otherwise. `provider` is the provider's id.
    #[must_use]
    pub fn notice(&self, provider: &str, o: &OAuth) -> Option<String> {
        let Self::NotConfirmed(e) = self else {
            return None;
        };
        let elsewhere = match o.profile {
            Profile::ChatGpt => "you can disconnect the app in ChatGPT settings",
            _ => "you can end it in the account settings of the sign-in server",
        };
        let why = e.to_string();
        Some(format!(
            "The sign-in to {provider} was removed from this computer, but the sign-in server \
             did not confirm that it ended it ({}): {elsewhere}.",
            why.trim_end_matches('.')
        ))
    }
}

/// A lock file held for one renewal; removed when dropped.
struct LockFile(PathBuf);

impl Drop for LockFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The lock file of a provider's renewals in `dir`: named after a hash of
/// the provider id, so any id makes a valid file name.
#[must_use]
pub fn lock_path(dir: &Path, provider_id: &str) -> PathBuf {
    let digest = hex(&sha256(provider_id.as_bytes()));
    dir.join(format!("oauth-{}.lock", &digest[..16]))
}

/// The lock file was last written longer than [`LOCK_STALE`] ago.
fn is_stale(path: &Path) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| SystemTime::now().duration_since(at).ok())
        .is_some_and(|age| age >= LOCK_STALE)
}

/// The error that says another program holds the lock: the file exists, or
/// on Windows it cannot be opened (also while its removal is under way,
/// which Windows reports as access denied). Elsewhere a refused file is a
/// folder that cannot be written, and waiting would not help.
fn held_elsewhere(kind: ErrorKind) -> bool {
    kind == ErrorKind::AlreadyExists || (cfg!(windows) && kind == ErrorKind::PermissionDenied)
}

/// Hold the lock file of `provider_id`'s renewals in `dir`: made new (it
/// fails while another program holds it), waited for in steps of
/// [`LOCK_POLL`] up to `wait` ([`LOCK_WAIT`]), taken over when older than
/// [`LOCK_STALE`].
// ASSUMPTION: making a file with `create_new` is atomic on the local file
// systems of Windows, Linux and macOS (the standard library documents that
// it fails when the file exists; nothing is claimed for network drives).
// Two programs that find one stale file at the same moment can both take
// it over; reading the kept sign-in again after taking the lock still
// stops the second from renewing what the first renewed.
fn take_lock(
    dir: &Path,
    provider_id: &str,
    cancel: &AtomicBool,
    wait: Duration,
) -> Result<LockFile, OAuthError> {
    let path = lock_path(dir, provider_id);
    let started = Instant::now();
    let mut made_dir = false;
    loop {
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                // Who holds it, for a person looking at a left-behind file.
                let _ = writeln!(file, "{}", std::process::id());
                return Ok(LockFile(path));
            }
            Err(e) if e.kind() == ErrorKind::NotFound && !made_dir => {
                made_dir = true;
                std::fs::create_dir_all(dir).map_err(|e| {
                    OAuthError::Local(format!(
                        "the folder for the lock of renewing the sign-in to {provider_id} cannot \
                         be made ({e})"
                    ))
                })?;
                continue;
            }
            // Held by another program.
            Err(e) if held_elsewhere(e.kind()) => {
                if e.kind() == ErrorKind::AlreadyExists
                    && is_stale(&path)
                    && std::fs::remove_file(&path).is_ok()
                {
                    continue;
                }
            }
            Err(e) => {
                return Err(OAuthError::Local(format!(
                    "the lock for renewing the sign-in to {provider_id} cannot be made ({e})"
                )));
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(OAuthError::Cancelled);
        }
        if started.elapsed() >= wait {
            return Err(OAuthError::Local(format!(
                "another OpenStation program has been renewing the sign-in to {provider_id} for \
                 more than {} seconds; try again",
                wait.as_secs()
            )));
        }
        std::thread::sleep(LOCK_POLL);
    }
}

/// Register a kept sign-in's tokens (access, refresh, identity) with the
/// [`Redactor`] as they are taken into the cache. (The sign-in profiles
/// OpenStation has are public clients: there is no client secret to
/// register.)
fn register(rec: Option<&Record>) {
    if let Some(t) = rec.and_then(|r| r.tokens.as_ref()) {
        Redactor::register(&t.access_token);
        for s in [&t.refresh_token, &t.id_token].into_iter().flatten() {
            Redactor::register(s);
        }
    }
}

/// The sentence of a provider nobody is signed in to.
fn not_signed_in(provider_id: &str) -> OAuthError {
    OAuthError::NotSignedIn(format!(
        "not signed in to {provider_id}: Preferences, AI providers, Sign in (or \
         ai.provider.signin id={provider_id})"
    ))
}

impl TokenCache {
    /// Lock renewals across programs with lock files in `dir` (the
    /// settings folder). The first call wins; `false` when a folder was set
    /// already. Without one, renewals are locked within this cache only.
    pub fn set_lock_dir(&self, dir: PathBuf) -> bool {
        self.lock_dir.set(dir).is_ok()
    }

    /// The folder of the lock files, when one is set.
    #[must_use]
    pub fn lock_dir(&self) -> Option<&Path> {
        self.lock_dir.get().map(PathBuf::as_path)
    }

    fn wait(&self) -> Duration {
        self.lock_wait.unwrap_or(LOCK_WAIT)
    }

    fn slot(&self, provider_id: &str) -> Arc<Mutex<Slot>> {
        Arc::clone(lock(&self.slots).entry(provider_id.to_owned()).or_default())
    }

    /// Take a sign-in that was just made (and kept in the store by the
    /// caller).
    pub fn put(&self, provider_id: &str, rec: Record) {
        let slot = self.slot(provider_id);
        let mut slot = lock(&slot);
        register(Some(&rec));
        *slot = Slot {
            rec: Some(rec),
            loaded: true,
            forced: false,
        };
    }

    /// Forget what is known of a provider's sign-in here; it is read from
    /// the store again at its next use.
    pub fn drop_slot(&self, provider_id: &str) {
        lock(&self.slots).remove(provider_id);
    }

    /// The provider refused the access token: renew it at the next use.
    /// `true` when a refresh token is kept, so asking again can give a
    /// different access token; `false` when nothing would change.
    pub fn force(&self, provider_id: &str) -> bool {
        let Some(slot) = lock(&self.slots).get(provider_id).cloned() else {
            return false;
        };
        let mut slot = lock(&slot);
        let renewable = slot
            .rec
            .as_ref()
            .and_then(|r| r.tokens.as_ref())
            .is_some_and(|t| t.refresh_token.is_some());
        slot.forced = renewable;
        renewable
    }

    /// The access token of `provider_id`'s sign-in `o`, renewed first when
    /// it is due or was refused. `store` holds the kept sign-in; `cx` the
    /// transport, the time (unix seconds) and Stop.
    ///
    /// # Errors
    /// - [`OAuthError::NotSignedIn`] when nobody is signed in, or a sign-in
    ///   with ChatGPT may not use the plan
    ///   ([`profiles::plan_not_allowed`](super::profiles::plan_not_allowed));
    /// - [`OAuthError::RefreshEnded`] when the server no longer renews the
    ///   sign-in (its tokens are then forgotten, the issued client id and
    ///   the account kept), or the token ran out and nothing can renew it;
    /// - a renewal that failed while the access token is no longer usable
    ///   (it ran out, or was refused); while it still is, it is used;
    /// - [`OAuthError::Store`] when the store cannot be read, or the renewed
    ///   tokens cannot be kept (they are used by this program anyway);
    /// - [`OAuthError::Local`] when the lock file cannot be had and the
    ///   access token is no longer usable (while it still is, it is used);
    ///   [`OAuthError::Cancelled`] when Stop ends the wait for it.
    pub fn access_token(
        &self,
        provider_id: &str,
        o: &OAuth,
        store: &dyn SecretStore,
        cx: &Ctx,
    ) -> Result<String, OAuthError> {
        let slot = self.slot(provider_id);
        let mut slot = lock(&slot);
        if !slot.loaded {
            slot.rec = store::load(store, provider_id)?;
            slot.loaded = true;
            register(slot.rec.as_ref());
        }
        let mut tokens = slot
            .rec
            .as_ref()
            .and_then(|r| r.tokens.clone())
            .ok_or_else(|| not_signed_in(provider_id))?;
        // Sign in with ChatGPT without the plan scope: the sign-in is kept,
        // but no chat goes out with it (package M8-3a5).
        if o.profile == Profile::ChatGpt
            && slot.rec.as_ref().and_then(|r| r.plan_usage) == Some(false)
        {
            return Err(super::profiles::plan_not_allowed(provider_id));
        }
        if !slot.forced && !needs_refresh(&tokens, cx.now) {
            return Ok(tokens.access_token);
        }
        if tokens.refresh_token.is_none() {
            slot.forced = false;
            return if expired(&tokens, cx.now) {
                Err(OAuthError::RefreshEnded {
                    provider: provider_id.to_owned(),
                })
            } else {
                Ok(tokens.access_token)
            };
        }
        let _held = match self.lock_dir.get() {
            Some(dir) => {
                let held = match take_lock(dir, provider_id, cx.cancel, self.wait()) {
                    Ok(held) => held,
                    // The lock cannot be had (held too long elsewhere, or
                    // the folder refuses it): like a renewal that fails, a
                    // token still usable is used. Stop stays Stop.
                    Err(e @ OAuthError::Local(_)) => {
                        return if slot.forced || expired(&tokens, cx.now) {
                            Err(e)
                        } else {
                            Ok(tokens.access_token)
                        };
                    }
                    Err(e) => return Err(e),
                };
                // Another program may have renewed or ended it meanwhile.
                let kept = store::load(store, provider_id)?;
                let kept_access = kept
                    .as_ref()
                    .and_then(|r| r.tokens.as_ref())
                    .map(|t| t.access_token.as_str());
                if kept_access != Some(tokens.access_token.as_str()) {
                    register(kept.as_ref());
                    slot.rec = kept;
                    slot.forced = false;
                    tokens = slot
                        .rec
                        .as_ref()
                        .and_then(|r| r.tokens.clone())
                        .ok_or_else(|| not_signed_in(provider_id))?;
                    if !needs_refresh(&tokens, cx.now) || tokens.refresh_token.is_none() {
                        return Ok(tokens.access_token);
                    }
                }
                Some(held)
            }
            None => None,
        };
        let rec = slot.rec.clone().unwrap_or_default();
        match flow::refresh(cx, o, &rec) {
            Ok(renewed) => {
                let access = renewed.access_token.clone();
                let rec = Record {
                    tokens: Some(renewed),
                    ..rec
                };
                register(Some(&rec));
                slot.rec = Some(rec.clone());
                slot.forced = false;
                store::save(store, provider_id, &rec)?;
                Ok(access)
            }
            Err(OAuthError::InvalidGrant(_)) => {
                let ended = Record {
                    tokens: None,
                    ..rec
                };
                slot.rec = Some(ended.clone());
                slot.forced = false;
                // The sign-in is over either way; a store that cannot be
                // written now is met again at the next sign-in.
                let _ = store::save(store, provider_id, &ended);
                Err(OAuthError::RefreshEnded {
                    provider: provider_id.to_owned(),
                })
            }
            Err(
                e @ (OAuthError::Network(_) | OAuthError::Server { .. } | OAuthError::Discovery(_)),
            ) => {
                if slot.forced || expired(&tokens, cx.now) {
                    Err(e)
                } else {
                    Ok(tokens.access_token)
                }
            }
            Err(e) => Err(e),
        }
    }

    /// Sign out of `provider_id`: end the sign-in on the server when it
    /// offers that ([`flow::revoke`]), and forget its tokens here whatever
    /// the server answered (the issued client id is kept; the account is
    /// forgotten). Holds the provider's slot and lock file, so no renewal
    /// runs meanwhile.
    ///
    /// # Errors
    /// [`OAuthError::Store`] when the kept sign-in cannot be read or
    /// changed (the tokens are then kept here as well);
    /// [`OAuthError::Local`] or [`OAuthError::Cancelled`] from the lock
    /// file. A server that does not confirm is no error:
    /// [`SignedOut::NotConfirmed`].
    pub fn sign_out(
        &self,
        provider_id: &str,
        o: &OAuth,
        store: &dyn SecretStore,
        cx: &Ctx,
    ) -> Result<SignedOut, OAuthError> {
        let slot_arc = self.slot(provider_id);
        let mut slot = lock(&slot_arc);
        let _held = match self.lock_dir.get() {
            Some(dir) => Some(take_lock(dir, provider_id, cx.cancel, self.wait())?),
            None => None,
        };
        let kept = store::load(store, provider_id)?;
        let Some(rec) = kept.filter(|r| r.tokens.is_some()) else {
            *slot = Slot::default();
            drop(slot);
            self.drop_slot(provider_id);
            return Ok(SignedOut::WasNotSignedIn);
        };
        let outcome = match flow::revoke(cx, o, &rec) {
            Ok(Revoked::Done) => SignedOut::Revoked,
            Ok(Revoked::NotOffered) => SignedOut::LocalOnly,
            Err(e) => SignedOut::NotConfirmed(e),
        };
        let out = Record {
            tokens: None,
            client_id: rec.client_id,
            ..Record::default()
        };
        // Kept first, while this slot is still held: a thread that comes
        // later reads the signed-out record from the store, never the old
        // tokens. When it cannot be kept, nothing changes here either.
        store::save(store, provider_id, &out)?;
        // A thread waiting for this slot finds nobody signed in.
        *slot = Slot {
            rec: Some(out),
            loaded: true,
            forced: false,
        };
        drop(slot);
        self.drop_slot(provider_id);
        Ok(outcome)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn tokens(saved_at: u64, expires_in: Option<u64>) -> TokenSet {
        TokenSet {
            access_token: "a".to_owned(),
            token_type: "Bearer".to_owned(),
            saved_at,
            expires_at: expires_in.map(|s| saved_at + s),
            refresh_token: Some("r".to_owned()),
            id_token: None,
            scope: None,
            earliest_refresh_at: None,
        }
    }

    #[test]
    fn tokens_taken_into_the_cache_are_registered_with_the_redactor() {
        let access = "osk-oauth-access-6e5d4c3b2a19";
        let refresh = "osk-oauth-refresh-0a9b8c7d6e5f";
        let id = "osk-oauth-id-token-1f2e3d4c5b6a";
        for v in [access, refresh, id] {
            assert_eq!(Redactor::scrub(v), v, "{v} registered before the test");
        }
        let rec = Record {
            tokens: Some(TokenSet {
                access_token: access.to_owned(),
                refresh_token: Some(refresh.to_owned()),
                id_token: Some(id.to_owned()),
                ..tokens(1_900_000_000, Some(3600))
            }),
            ..Record::default()
        };
        TokenCache::default().put("registered", rec);
        for v in [access, refresh, id] {
            assert_eq!(Redactor::scrub(&format!("<{v}>")), "<••••>", "{v}");
        }
    }

    /// A sign-in with fixed endpoints on a port nothing listens on: no test
    /// here reaches a network.
    fn fixed_oauth() -> OAuth {
        use super::super::{Endpoints, LoopHost, Redirect};
        OAuth {
            profile: Profile::Oidc,
            client_id: "openstation-test".to_owned(),
            scopes: Vec::new(),
            resource: None,
            endpoints: Endpoints::Fixed {
                authorize: "http://127.0.0.1:1/authorize".to_owned(),
                token: "http://127.0.0.1:1/token".to_owned(),
                device: None,
                revoke: None,
                issuer: None,
                jwks: None,
                iss_param: false,
            },
            redirect: Redirect {
                host: LoopHost::Ip4,
                path: "/callback".to_owned(),
                preferred_port: 0,
            },
            place: crate::KeyPlace::Bearer,
            device: false,
        }
    }

    /// A transport that gives one fixed token answer, in memory.
    struct Canned(&'static [u8]);

    impl crate::http::Transport for Canned {
        fn send(
            &self,
            _req: &crate::http::HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            _cancel: &AtomicBool,
        ) -> Result<crate::http::HttpHead, crate::http::HttpError> {
            if !sink(self.0) {
                return Err(crate::http::HttpError::Cancelled);
            }
            Ok(crate::http::HttpHead {
                status: 200,
                headers: Vec::new(),
            })
        }
    }

    /// Every point where `access_token` takes tokens registers them: the
    /// first load from the store, the re-read after another program
    /// renewed the sign-in, and a renewal.
    #[test]
    fn access_token_registers_what_it_loads_rereads_and_renews() {
        use crate::http::Unavailable;
        use crate::secrets::MemoryStore;

        const T0: u64 = 1_900_000_000;
        let o = fixed_oauth();
        let idle = AtomicBool::new(false);
        let fresh = |access: &str| Record {
            tokens: Some(TokenSet {
                access_token: access.to_owned(),
                ..tokens(T0, Some(3600))
            }),
            ..Record::default()
        };

        // The first load: an unexpired sign-in kept in the store.
        let loaded = "osk-oauth-loaded-from-store-41c7d2";
        assert_eq!(Redactor::scrub(loaded), loaded, "registered before");
        let s = MemoryStore::default();
        store::save(&s, "loaded", &fresh(loaded)).unwrap();
        let cx = Ctx {
            transport: &Unavailable,
            now: T0,
            cancel: &idle,
        };
        let got = TokenCache::default().access_token("loaded", &o, &s, &cx);
        assert_eq!(got.unwrap(), loaded);
        assert_eq!(Redactor::scrub(&format!("<{loaded}>")), "<••••>");

        // The re-read: this program's token is due, another program kept a
        // renewed one meanwhile (found under the lock, nothing renewed).
        let reread = "osk-oauth-reread-under-lock-9b3e60";
        assert_eq!(Redactor::scrub(reread), reread, "registered before");
        let dir = std::env::temp_dir().join(format!(
            "openstation-oauth-unit-reread-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let s = MemoryStore::default();
        let cache = TokenCache::default();
        assert!(cache.set_lock_dir(dir.clone()));
        cache.put("reread", fresh("osk-oauth-old-due-token-5d1a"));
        let due = T0 + 3600 - 30;
        store::save(
            &s,
            "reread",
            &Record {
                tokens: Some(TokenSet {
                    access_token: reread.to_owned(),
                    ..tokens(due, Some(3600))
                }),
                ..Record::default()
            },
        )
        .unwrap();
        let cx = Ctx {
            transport: &Unavailable,
            now: due,
            cancel: &idle,
        };
        assert_eq!(cache.access_token("reread", &o, &s, &cx).unwrap(), reread);
        assert_eq!(Redactor::scrub(&format!("<{reread}>")), "<••••>");
        let _ = std::fs::remove_dir_all(&dir);

        // A renewal: the server's new access and refresh tokens.
        let renewed = "osk-oauth-renewed-access-2f8c4e";
        let rotated = "osk-oauth-rotated-refresh-7a0d13";
        for v in [renewed, rotated] {
            assert_eq!(Redactor::scrub(v), v, "{v} registered before");
        }
        let s = MemoryStore::default();
        let cache = TokenCache::default();
        cache.put("renewed", fresh("osk-oauth-due-before-renewal-c3"));
        let server = Canned(
            br#"{"access_token":"osk-oauth-renewed-access-2f8c4e","token_type":"Bearer","expires_in":3600,"refresh_token":"osk-oauth-rotated-refresh-7a0d13"}"#,
        );
        let cx = Ctx {
            transport: &server,
            now: due,
            cancel: &idle,
        };
        assert_eq!(cache.access_token("renewed", &o, &s, &cx).unwrap(), renewed);
        for v in [renewed, rotated] {
            assert_eq!(Redactor::scrub(&format!("<{v}>")), "<••••>", "{v}");
        }
    }

    #[test]
    fn the_margin_is_a_tenth_of_the_lifetime_within_bounds() {
        const T0: u64 = 1_900_000_000;
        // An hour: 360 s, cut to 300.
        assert_eq!(refresh_margin(&tokens(T0, Some(3600))), 300);
        // Half an hour: 180 s.
        assert_eq!(refresh_margin(&tokens(T0, Some(1800))), 180);
        // Five minutes: 30 s, raised to 60.
        assert_eq!(refresh_margin(&tokens(T0, Some(300))), 60);
        assert_eq!(refresh_margin(&tokens(T0, None)), 60);
        // An end before the start does not underflow.
        let mut odd = tokens(T0, Some(10));
        odd.saved_at = T0 + 100;
        assert_eq!(refresh_margin(&odd), 60);
    }

    #[test]
    fn renewal_is_due_inside_the_margin_and_after_the_end() {
        const T0: u64 = 1_900_000_000;
        let t = tokens(T0, Some(3600));
        let end = T0 + 3600;
        assert!(!needs_refresh(&t, T0));
        assert!(!needs_refresh(&t, end - 301));
        assert!(needs_refresh(&t, end - 300));
        assert!(needs_refresh(&t, end - 30));
        assert!(needs_refresh(&t, end));
        assert!(needs_refresh(&t, end + 10_000));
        assert!(!expired(&t, end - 1) && expired(&t, end));
        // No lifetime: never due by time.
        let forever = tokens(T0, None);
        assert!(!needs_refresh(&forever, u64::MAX) && !expired(&forever, u64::MAX));
        // Not before `earliest_refresh_at`, unless it ran out.
        let mut early = t.clone();
        early.earliest_refresh_at = Some(end - 10);
        assert!(!needs_refresh(&early, end - 30));
        assert!(needs_refresh(&early, end - 10));
        early.earliest_refresh_at = Some(end + 500);
        assert!(!needs_refresh(&early, end - 1));
        assert!(needs_refresh(&early, end));
    }

    #[test]
    fn lock_files_are_named_by_a_hash_of_the_id() {
        let dir = Path::new("settings");
        let a = lock_path(dir, "work");
        let b = lock_path(dir, "Work");
        assert_ne!(a, b);
        let name = a.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("oauth-") && name.ends_with(".lock"),
            "{name}"
        );
        assert_eq!(name.len(), "oauth-".len() + 16 + ".lock".len());
        // Any id makes a plain file name.
        let odd = lock_path(dir, "a/b\\c:d*?");
        assert_eq!(odd.parent(), Some(dir));
        let cache = TokenCache::default();
        assert!(cache.lock_dir().is_none());
        assert!(cache.set_lock_dir(PathBuf::from("first")));
        assert!(!cache.set_lock_dir(PathBuf::from("second")));
        assert_eq!(cache.lock_dir(), Some(Path::new("first")));
        let debug = format!("{cache:?}");
        assert!(!debug.contains("first"), "{debug}");
    }

    /// Only an existing file means "held by another program" everywhere;
    /// a refused file only on Windows (a removal under way).
    #[test]
    fn a_refused_lock_file_is_busy_only_on_windows() {
        assert!(held_elsewhere(ErrorKind::AlreadyExists));
        assert_eq!(held_elsewhere(ErrorKind::PermissionDenied), cfg!(windows));
        assert!(!held_elsewhere(ErrorKind::NotFound));
    }

    #[test]
    fn a_lock_held_elsewhere_leaves_a_usable_token_in_use() {
        use crate::http::Unavailable;
        use crate::secrets::MemoryStore;

        const T0: u64 = 1_900_000_000;
        const ID: &str = "unit-lock";
        let dir = std::env::temp_dir().join(format!(
            "openstation-oauth-unit-lock-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Another program holds the lock (a fresh file) and keeps it.
        std::fs::write(lock_path(&dir, ID), "1").unwrap();

        let o = fixed_oauth();
        let s = MemoryStore::default();
        let rec = Record {
            tokens: Some(tokens(T0, Some(3600))),
            ..Record::default()
        };
        store::save(&s, ID, &rec).unwrap();
        let mut cache = TokenCache {
            lock_wait: Some(Duration::from_millis(100)),
            ..TokenCache::default()
        };
        assert!(cache.set_lock_dir(dir.clone()));
        let idle = AtomicBool::new(false);
        let at = |now| Ctx {
            transport: &Unavailable,
            now,
            cancel: &idle,
        };

        // Due (30 s left) but the lock is not had: the token is still good.
        let r = cache.access_token(ID, &o, &s, &at(T0 + 3600 - 30));
        assert_eq!(r.unwrap(), "a");
        // Run out: the lock's sentence is the answer.
        let r = cache.access_token(ID, &o, &s, &at(T0 + 3600));
        assert!(
            matches!(&r, Err(OAuthError::Local(m)) if m.contains("another OpenStation program")),
            "{r:?}"
        );
        // Refused by the provider: the same, with time left.
        assert!(cache.force(ID));
        let r = cache.access_token(ID, &o, &s, &at(T0 + 3600 - 30));
        assert!(matches!(&r, Err(OAuthError::Local(_))), "{r:?}");
        // Stop while waiting stays Stop, even with a usable token.
        cache = TokenCache {
            lock_wait: Some(Duration::from_secs(5)),
            ..TokenCache::default()
        };
        assert!(cache.set_lock_dir(dir.clone()));
        let stop = AtomicBool::new(true);
        let cx = Ctx {
            transport: &Unavailable,
            now: T0 + 3600 - 30,
            cancel: &stop,
        };
        let r = cache.access_token(ID, &o, &s, &cx);
        assert!(matches!(&r, Err(OAuthError::Cancelled)), "{r:?}");
        assert!(lock_path(&dir, ID).exists(), "another program's lock stays");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
