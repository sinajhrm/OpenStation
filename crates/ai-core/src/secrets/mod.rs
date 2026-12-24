//! Keys and tokens (ADR-013: the OS credential store).
//!
//! - Windows: Credential Manager, a generic credential per provider
//!   (`OpenStation/ai/<provider id>`), kept for this user on this computer
//!   (`windows`).
//! - macOS: the login Keychain, through the system's `security` program
//!   ([`keychain`]).
//! - Linux and other Unix systems: the Secret Service (GNOME Keyring,
//!   KWallet), through the `secret-tool` program ([`secret_tool`]).
//! - Environment variables and token helper commands work everywhere.
//!
//! The two programs are started through one bounded runner (`child`): all
//! three of their streams piped, a time limit, killed and waited for when
//! they run past it, the secret on standard input only, never on a command
//! line. Because each read starts a program, both stores are wrapped in
//! [`Cached`], which answers repeated reads from memory. Neither store has
//! run against a real Keychain or Secret Service on the development PC:
//! their opt-in tests run in dedicated CI jobs (docs/decisions.md, package
//! REL-c3a).
//!
//! Secrets never go into settings, logs, chats or station files. The
//! [`Redactor`] is the one place that guarantees it for text: every secret
//! value OpenStation hands out is registered there, and every text that
//! leaves for a file, a log, a chat or the screen is scrubbed by it.

pub mod cached;
mod child;
pub mod keychain;
pub mod secret_tool;
#[cfg(windows)]
mod windows;

pub use cached::Cached;
pub use keychain::Keychain;
pub use secret_tool::SecretTool;

use crate::auth::CredCache;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// The secret values known to this process, longest first, each once.
fn registry() -> MutexGuard<'static, Vec<String>> {
    static REGISTRY: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        // The list is only ever pushed to and sorted: a holder that
        // panicked left it whole.
        .unwrap_or_else(PoisonError::into_inner)
}

/// The base of every redaction (docs/decisions.md, package M8-3c3): a
/// process-wide list of the secret values handed out in this run (keys,
/// tokens, cloud credentials, the local API's key), and the scrubbing of
/// any text against it.
///
/// Values are registered where they are handed out: the sign-in step
/// ([`crate::auth::apply`]), the credential cache
/// ([`crate::auth::CredCache::put`]), the OAuth token cache, and in the app
/// where a key is stored or the local API's key is made. Text is scrubbed
/// where outside text comes in ([`crate::Client`]: model text, thinking,
/// tool arguments, errors) and again at every file and log it goes to.
///
/// A value shorter than [`Redactor::MIN_CHARS`] characters is not
/// registered: it would scrub ordinary words.
#[derive(Debug, Clone, Copy, Default)]
pub struct Redactor;

impl Redactor {
    /// What a secret value is replaced with.
    pub const MASK: &'static str = "••••";

    /// The shortest value registered (characters).
    // ASSUMPTION: OpenStation's choice (brief m8-s6-everywhere, "No secret
    // leaks"): every key and token OpenStation handles is longer, and a
    // shorter value would scrub ordinary words.
    pub const MIN_CHARS: usize = 8;

    /// Remember a secret value, so it is scrubbed from every text from now
    /// on. Surrounding spaces are left out; a value shorter than
    /// [`Redactor::MIN_CHARS`] characters is ignored.
    pub fn register(value: &str) {
        let v = value.trim();
        if v.chars().count() < Self::MIN_CHARS {
            return;
        }
        let mut list = registry();
        if list.iter().any(|known| known == v) {
            return;
        }
        list.push(v.to_owned());
        // Longest first: a value that holds a shorter one is replaced
        // whole.
        list.sort_by_key(|known| std::cmp::Reverse(known.len()));
    }

    /// `text` with every registered value replaced by [`Redactor::MASK`];
    /// borrowed when it holds none.
    #[must_use]
    pub fn scrub(text: &str) -> Cow<'_, str> {
        let list = registry();
        let mut out = Cow::Borrowed(text);
        for v in list.iter() {
            if out.contains(v.as_str()) {
                out = Cow::Owned(out.replace(v.as_str(), Self::MASK));
            }
        }
        out
    }

    /// Scrub every string of a JSON value (and every member name) in place.
    pub fn scrub_json(v: &mut serde_json::Value) {
        use serde_json::Value;
        match v {
            Value::String(s) => {
                if let Cow::Owned(clean) = Self::scrub(s) {
                    *s = clean;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(Self::scrub_json),
            Value::Object(members) => {
                let dirty: Vec<String> = members
                    .keys()
                    .filter(|k| matches!(Self::scrub(k), Cow::Owned(_)))
                    .cloned()
                    .collect();
                for k in dirty {
                    if let Some(value) = members.remove(&k) {
                        members.insert(Self::scrub(&k).into_owned(), value);
                    }
                }
                members.values_mut().for_each(Self::scrub_json);
            }
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }

    /// How many bytes at the end of `text` could be the start of a
    /// registered value (the longest such end, shorter than the value).
    fn held_back(text: &str) -> usize {
        let list = registry();
        let mut longest = 0;
        for v in list.iter() {
            // Every proper prefix of `v` that ends on a character boundary,
            // longest first; the first that `text` ends with wins for `v`.
            let most = (v.len() - 1).min(text.len());
            for k in (longest + 1..=most).rev() {
                if v.is_char_boundary(k) && text.ends_with(&v[..k]) {
                    longest = k;
                    break;
                }
            }
        }
        longest
    }
}

/// Scrubbing for text that arrives in pieces (a model's answer streamed
/// delta by delta): a secret split across two pieces is still caught. The
/// end of the text that could be the start of a secret is held back until
/// the next piece shows what it is, or until [`ScrubStream::finish`].
#[derive(Debug, Default)]
pub struct ScrubStream {
    pending: String,
}

impl ScrubStream {
    /// Take the next piece; what may be shown now, scrubbed.
    pub fn push(&mut self, piece: &str) -> String {
        self.pending.push_str(piece);
        let clean = Redactor::scrub(&self.pending).into_owned();
        let keep = Redactor::held_back(&clean);
        let (now, later) = clean.split_at(clean.len() - keep);
        let now = now.to_owned();
        later.clone_into(&mut self.pending);
        now
    }

    /// The text held back, scrubbed: the stream ended.
    pub fn finish(&mut self) -> String {
        let rest = std::mem::take(&mut self.pending);
        Redactor::scrub(&rest).into_owned()
    }
}

/// Where keys are kept.
pub trait SecretStore: Send + Sync {
    /// The secret of this name, if one is kept.
    ///
    /// # Errors
    /// The store cannot be read.
    fn get(&self, name: &str) -> Result<Option<String>, String>;
    /// Keep a secret.
    ///
    /// # Errors
    /// The store cannot be written.
    fn set(&self, name: &str, value: &str) -> Result<(), String>;
    /// Forget a secret (none kept is fine).
    ///
    /// # Errors
    /// The store cannot be written.
    fn delete(&self, name: &str) -> Result<(), String>;

    /// What is known about the secret of this name without asking the
    /// store, so it never waits (a window that shows "key kept" on every
    /// frame calls it):
    ///
    /// - `None`: nothing known yet; call [`SecretStore::get`] (on a thread
    ///   of its own when the store may be slow). Every store that is fast to
    ///   read answers this, the default.
    /// - `Some(Some(true))`: a secret is kept; `Some(Some(false))`: none is.
    /// - `Some(None)`: the last read failed; the next `get` asks again.
    ///
    /// [`Cached`] answers from what it remembers.
    fn peek(&self, _name: &str) -> Option<Option<bool>> {
        None
    }

    /// The secret of this name as the store holds it now, never an answer
    /// remembered from an earlier read: for a value another OpenStation
    /// program may have changed meanwhile (an OAuth sign-in it renewed or
    /// ended, [`crate::oauth::store`]). A store that remembers nothing
    /// answers it with [`SecretStore::get`], the default; [`Cached`] asks
    /// its store and remembers that answer (docs/decisions.md, package
    /// REL-c3b).
    ///
    /// # Errors
    /// The store cannot be read.
    fn get_fresh(&self, name: &str) -> Result<Option<String>, String> {
        self.get(name)
    }
}

/// The name a provider's key is kept under.
#[must_use]
pub fn key_name(provider_id: &str) -> String {
    format!("OpenStation/ai/{provider_id}")
}

/// Secrets in memory (tests, verification runs).
#[derive(Debug, Default)]
pub struct MemoryStore(Mutex<HashMap<String, String>>);

impl SecretStore for MemoryStore {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().map_err(|e| e.to_string())?.get(name).cloned())
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.0
            .lock()
            .map_err(|e| e.to_string())?
            .insert(name.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        self.0.lock().map_err(|e| e.to_string())?.remove(name);
        Ok(())
    }
}

/// No store on this system.
#[derive(Debug, Default)]
pub struct NoStore;

impl SecretStore for NoStore {
    fn get(&self, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        Err("this system has no credential store in OpenStation yet: use an environment variable or a token command".to_owned())
    }

    fn delete(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

/// The credential store of this system: Credential Manager on Windows, the
/// Keychain (through `security`) on macOS, the Secret Service (through
/// `secret-tool`) on other Unix systems, none elsewhere. The two program
/// stores are wrapped in [`Cached`]. Starts nothing.
#[must_use]
pub fn system() -> Box<dyn SecretStore> {
    #[cfg(windows)]
    {
        Box::new(windows::Credentials)
    }
    #[cfg(target_os = "macos")]
    {
        Box::new(Cached::new(Keychain::system()))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Box::new(Cached::new(SecretTool::system()))
    }
    #[cfg(not(any(windows, unix)))]
    {
        Box::new(NoStore)
    }
}

/// The sign-in caches, shared by the chats of a window
/// (`Session::with_helpers` in the app): tokens from helper commands, kept
/// while fresh, cloud credentials with an expiry, and the tokens of OAuth
/// sign-ins.
#[derive(Default)]
pub struct Helpers {
    /// Token commands' output and when it was read, by command line.
    tokens: Mutex<HashMap<String, (String, Instant)>>,
    /// Cloud credentials (AWS keys, tokens) with their expiry.
    pub creds: CredCache,
    /// The tokens of OAuth sign-ins, renewed before they run out. Give it
    /// the settings folder (`oauth.set_lock_dir`) so that two OpenStation
    /// programs never renew one sign-in at the same time.
    pub oauth: crate::oauth::TokenCache,
}

impl std::fmt::Debug for Helpers {
    /// How much is kept, never what.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let tokens = self.tokens.lock().map(|m| m.len()).unwrap_or_default();
        f.debug_struct("Helpers")
            .field("tokens", &tokens)
            .field("creds", &self.creds)
            .field("oauth", &self.oauth)
            .finish()
    }
}

impl Helpers {
    /// The token a command prints (cached for `ttl`).
    ///
    /// # Errors
    /// The command cannot run, fails, or prints nothing.
    pub fn token(&self, command: &str, ttl: Duration) -> Result<String, String> {
        if let Ok(map) = self.tokens.lock()
            && let Some((t, at)) = map.get(command)
            && at.elapsed() < ttl
        {
            return Ok(t.clone());
        }
        // The token command may go online itself: the network guard allows
        // it only while the assistant is on (the shell is recorded, not the
        // command line).
        netguard::check(
            netguard::Purpose::TokenHelper,
            netguard::Reach::Spawn {
                program: if cfg!(windows) { "cmd" } else { "sh" }.to_owned(),
            },
        )
        .map_err(|d| d.to_string())?;
        let mut cmd = if cfg!(windows) {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", command]);
            c
        } else {
            let mut c = std::process::Command::new("sh");
            c.args(["-c", command]);
            c
        };
        // No console window from the optimized Windows program.
        crate::auth::no_window(&mut cmd);
        let out = cmd
            .output()
            .map_err(|e| format!("the token command could not start: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            // The message reaches the chat and the Command line: no secret
            // in it.
            let first = err.lines().next().unwrap_or("no message").trim();
            return Err(format!(
                "the token command failed: {}",
                Redactor::scrub(first)
            ));
        }
        let token = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if token.is_empty() {
            return Err("the token command printed nothing".to_owned());
        }
        if let Ok(mut map) = self.tokens.lock() {
            map.insert(command.to_owned(), (token.clone(), Instant::now()));
        }
        Ok(token)
    }

    /// Forget a command's token (after the provider refused it); `true`
    /// when one was kept.
    pub fn forget(&self, command: &str) -> bool {
        self.tokens
            .lock()
            .is_ok_and(|mut map| map.remove(command).is_some())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    // The tests of the sign-in headers moved to `auth` with the code
    // (`auth::tests::keys_come_from_where_the_provider_says`).

    // The registry is shared by every test of this binary that runs at the
    // same time: each test registers values of its own, which no other
    // test's text holds.

    #[test]
    fn redactor_scrubs_registered_values_only() {
        let secret = "osk-redactor-1f2e3d4c5b6a-planted";
        let other = "osk-redactor-never-registered-value";
        let before = format!("key {secret} and {other}, twice {secret}.");
        assert_eq!(Redactor::scrub(&before), before, "nothing registered yet");
        Redactor::register(&format!("  {secret}\n"));
        Redactor::register(secret);
        let after = Redactor::scrub(&before);
        assert_eq!(after, format!("key •••• and {other}, twice ••••."));
        assert!(!after.contains(secret));
        // A text without a registered value comes back as it was, borrowed.
        let plain = format!("nothing here but {other}");
        assert!(matches!(Redactor::scrub(&plain), Cow::Borrowed(_)));
        // A value that holds a shorter registered one is replaced whole.
        let inner = "osk-redactor-inner-0a0b0c0d";
        let outer = format!("{inner}-and-more-0e0f");
        Redactor::register(inner);
        Redactor::register(&outer);
        assert_eq!(
            Redactor::scrub(&format!("[{outer}] [{inner}]")),
            "[••••] [••••]"
        );
        // JSON: strings at any depth and member names.
        let mut v = serde_json::json!({
            "text": format!("echo {secret}"),
            "list": [1, {"deep": secret}],
            secret: true,
        });
        Redactor::scrub_json(&mut v);
        let text = v.to_string();
        assert!(!text.contains(secret), "{text}");
        assert_eq!(v["text"], "echo ••••");
        assert_eq!(v["list"][1]["deep"], "••••");
        assert_eq!(v["••••"], true);
    }

    #[test]
    fn short_values_are_not_registered() {
        // Seven characters: ordinary words would be scrubbed.
        Redactor::register("x7a5q2z");
        Redactor::register("  x7a5q2z  ");
        assert_eq!(Redactor::scrub("say x7a5q2z"), "say x7a5q2z");
        // Seven characters of four bytes each are still seven characters.
        Redactor::register("ééééééé");
        assert_eq!(Redactor::scrub("ééééééé"), "ééééééé");
        // Eight are registered.
        Redactor::register("x7a5q2z8");
        assert_eq!(Redactor::scrub("say x7a5q2z8"), "say ••••");
        // An empty value is nothing.
        Redactor::register("");
        assert_eq!(Redactor::scrub("plain words"), "plain words");
    }

    #[test]
    fn a_secret_split_across_pieces_is_caught() {
        let secret = "osk-stream-9a8b7c6d5e4f-planted";
        Redactor::register(secret);
        let text = format!("Your key is {secret}, keep it safe.");
        // Every way of cutting the text in two, and one byte at a time.
        for cut in 1..text.len() {
            let mut s = ScrubStream::default();
            let mut shown = s.push(&text[..cut]);
            assert!(!shown.contains(secret));
            shown.push_str(&s.push(&text[cut..]));
            shown.push_str(&s.finish());
            assert_eq!(shown, "Your key is ••••, keep it safe.", "cut at {cut}");
        }
        let mut s = ScrubStream::default();
        let mut shown = String::new();
        for c in text.chars() {
            let now = s.push(&c.to_string());
            // Never a piece of the secret longer than what is held back.
            assert!(!now.contains("osk-stream-9a8b"), "{now}");
            shown.push_str(&now);
        }
        shown.push_str(&s.finish());
        assert_eq!(shown, "Your key is ••••, keep it safe.");
        // A start that never became the secret is shown at the end.
        let mut s = ScrubStream::default();
        assert_eq!(s.push("see osk-stream-9a"), "see ");
        assert_eq!(s.finish(), "osk-stream-9a");
    }

    /// The stores that answer fast keep the default `peek`: nothing known,
    /// ask `get` (which a caller then does, as before).
    #[test]
    fn uncached_stores_peek_none() {
        let memory = MemoryStore::default();
        memory.set("OpenStation/ai/peek", "sk-peek-value").unwrap();
        assert_eq!(memory.peek("OpenStation/ai/peek"), None);
        assert_eq!(memory.peek("OpenStation/ai/never"), None);
        assert_eq!(NoStore.peek("OpenStation/ai/peek"), None);
        // Through the trait object a window holds, too.
        let boxed: Box<dyn SecretStore> = Box::new(MemoryStore::default());
        assert_eq!(boxed.peek("OpenStation/ai/peek"), None);
        // A wrapped store answers once it was asked.
        let cached: Box<dyn SecretStore> = Box::new(Cached::new(memory));
        assert_eq!(cached.peek("OpenStation/ai/peek"), None);
        assert_eq!(
            cached.get("OpenStation/ai/peek").unwrap().as_deref(),
            Some("sk-peek-value")
        );
        assert_eq!(cached.peek("OpenStation/ai/peek"), Some(Some(true)));
    }
}
