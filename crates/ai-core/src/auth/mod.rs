//! The sign-in step: one place that turns a provider's [`Auth`] into what a
//! request needs (a key header, a token, an AWS signature), called by
//! [`crate::client::Client::turn`] on the finished request, after the wire
//! format and the provider's own headers are in place and just before it is
//! sent (brief `docs/plan/m8-s3-clouds.md` §0 and §3).
//!
//! - [`apply`] signs a request in; [`forget`] drops a cached credential
//!   after the provider refused it.
//! - [`AuthCtx`] is everything the step may use: the key store, the shared
//!   caches ([`Helpers`]), the transport (for the token calls of later
//!   sources), the environment ([`Env`]), the time and the Stop flag.
//! - [`Env`] is the one door to environment variables, the home folder,
//!   files and other programs. [`SystemEnv`] is the real one; [`MapEnv`]
//!   holds everything in memory, so tests and verification runs never read
//!   the user's environment, their `~/.aws` or run their commands.
//! - [`CredCache`] keeps credentials with an expiry (in [`Helpers`], shared
//!   per window).
//! - [`SignInError`] is the one sign-in error of this crate.
//!
//! Every secret value a cloud source gives passes through
//! [`CredCache::put`] or [`apply`]: the two places a redactor registers
//! them (D16).

pub mod sigv4;

use crate::http::{HttpRequest, Transport};
use crate::providers::{Auth, AwsSource, Provider};
use crate::secrets::{Helpers, SecretStore, key_name};
use sigv4::AwsCredentials;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// How long before their expiry cached cloud credentials count as gone, so
/// the source is asked again (seconds).
// ASSUMPTION: OpenStation's choice, not an AWS rule (brief A-c7: AWS role,
// process and CLI credentials refreshed 5 minutes before they run out).
pub const REFRESH_MARGIN_S: u64 = 5 * 60;

/// Everything the sign-in step may use.
pub struct AuthCtx<'a> {
    /// Keys kept by the user.
    pub secrets: &'a dyn SecretStore,
    /// Command tokens and cached cloud credentials.
    pub helpers: &'a Helpers,
    /// For the token calls of sign-in sources (none in this version).
    pub transport: &'a dyn Transport,
    /// Environment variables, the home folder, files, other programs.
    pub env: &'a dyn Env,
    /// Now (seconds since 1970; tests fix it).
    pub now: u64,
    /// Stop.
    pub cancel: &'a AtomicBool,
}

/// Why a provider could not be signed in to: the only sign-in error of this
/// crate. Its text is a sentence for the user, with what to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInError {
    /// Nothing to sign in with (no key kept, a variable not set, a source
    /// OpenStation does not read).
    Missing(String),
    /// A sign-in ran out and only the user can renew it.
    Expired {
        /// What ran out (a sentence without its full stop).
        what: String,
        /// What the user runs or does (a sentence without its full stop).
        fix: String,
    },
    /// Signing in failed (a command failed, a key cannot be read).
    Failed(String),
}

impl std::fmt::Display for SignInError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(m) | Self::Failed(m) => f.write_str(m),
            Self::Expired { what, fix } => write!(f, "{what}. {fix}."),
        }
    }
}

impl std::error::Error for SignInError {}

/// What a program printed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CmdOut {
    /// It ended with success (exit code 0).
    pub status_ok: bool,
    /// What it wrote to standard output.
    pub stdout: String,
    /// The first line it wrote to standard error (shown to the user only,
    /// never written to a log or a file: it may hold a secret).
    pub stderr_first_line: String,
}

/// The environment the sign-in step reads: variables, the home folder,
/// files, other programs.
pub trait Env: Send + Sync {
    /// An environment variable (unset and empty are both `None`).
    fn var(&self, name: &str) -> Option<String>;
    /// The home folder: `HOME`, then on Windows `USERPROFILE`, then
    /// `HOMEDRIVE` + `HOMEPATH` (the order AWS's SDKs use, brief fact 12).
    fn home(&self) -> Option<PathBuf>;
    /// A text file (`None` when missing or unreadable).
    fn read(&self, path: &Path) -> Option<String>;
    /// Replace a file at once: a temporary file in the same folder, then
    /// renamed over it (brief fact 50), so a reader never sees half of it.
    ///
    /// # Errors
    /// The file cannot be written.
    fn write_atomic(&self, path: &Path, text: &str) -> Result<(), String>;
    /// Run a program with no input and wait for it. `shell`: through
    /// `cmd /C` on Windows (for `.cmd` programs such as `az`); ignored
    /// elsewhere, where `argv` is run directly.
    ///
    /// # Errors
    /// The program cannot start.
    fn run(&self, argv: &[String], shell: bool) -> Result<CmdOut, String>;
}

/// The real environment of this process.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemEnv;

impl Env for SystemEnv {
    fn var(&self, name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }

    fn home(&self) -> Option<PathBuf> {
        home_from(|name| self.var(name), cfg!(windows))
    }

    fn read(&self, path: &Path) -> Option<String> {
        std::fs::read_to_string(path).ok()
    }

    fn write_atomic(&self, path: &Path, text: &str) -> Result<(), String> {
        // The same algorithm as the app's atomic write; ai-core cannot use
        // the app's copy (brief S16).
        let name = path
            .file_name()
            .ok_or_else(|| format!("{} is not a file name", path.display()))?;
        let mut temp_name = std::ffi::OsString::from(".");
        temp_name.push(name);
        temp_name.push(format!(".openstation-{}.tmp", std::process::id()));
        let temp = path.with_file_name(temp_name);
        std::fs::write(&temp, text)
            .map_err(|e| format!("{} cannot be written: {e}", path.display()))?;
        std::fs::rename(&temp, path).map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            format!("{} cannot be replaced: {e}", path.display())
        })
    }

    fn run(&self, argv: &[String], shell: bool) -> Result<CmdOut, String> {
        let Some((program, args)) = argv.split_first() else {
            return Err("no program to run".to_owned());
        };
        let mut cmd = if shell && cfg!(windows) {
            let mut c = std::process::Command::new("cmd");
            c.arg("/C").args(argv);
            c
        } else {
            let mut c = std::process::Command::new(program);
            c.args(args);
            c
        };
        let out = cmd
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("{program} could not start: {e}"))?;
        Ok(CmdOut {
            status_ok: out.status.success(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr_first_line: String::from_utf8_lossy(&out.stderr)
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_owned(),
        })
    }
}

/// The home folder from these variables (brief fact 12): `HOME` on every
/// platform; `USERPROFILE`, then `HOMEDRIVE` + `HOMEPATH`, on Windows only
/// (`windows`), as AWS's SDKs look.
fn home_from(var: impl Fn(&str) -> Option<String>, windows: bool) -> Option<PathBuf> {
    var("HOME")
        .or_else(|| windows.then(|| var("USERPROFILE")).flatten())
        .or_else(|| {
            windows
                .then(|| Some(format!("{}{}", var("HOMEDRIVE")?, var("HOMEPATH")?)))
                .flatten()
        })
        .map(PathBuf::from)
}

/// An environment held in memory: variables, files and scripted answers of
/// programs. [`MapEnv::empty`] (no home, no variables, no programs) is the
/// environment of verification runs; tests build theirs with the builder
/// methods.
#[derive(Debug, Default)]
pub struct MapEnv {
    vars: HashMap<String, String>,
    home: Option<PathBuf>,
    files: Mutex<HashMap<PathBuf, String>>,
    answers: Vec<(Vec<String>, CmdOut)>,
    ran: Mutex<Vec<Vec<String>>>,
}

impl MapEnv {
    /// No home, no variables, no files; every program is refused.
    #[must_use]
    pub fn empty() -> Self {
        Self::default()
    }

    /// With a variable.
    #[must_use]
    pub fn with_var(mut self, name: &str, value: &str) -> Self {
        self.vars.insert(name.to_owned(), value.to_owned());
        self
    }

    /// With a home folder.
    #[must_use]
    pub fn with_home(mut self, path: impl Into<PathBuf>) -> Self {
        self.home = Some(path.into());
        self
    }

    /// With a file.
    #[must_use]
    pub fn with_file(self, path: impl Into<PathBuf>, text: &str) -> Self {
        if let Ok(mut files) = self.files.lock() {
            files.insert(path.into(), text.to_owned());
        }
        self
    }

    /// A program run with exactly these arguments answers `out`.
    #[must_use]
    pub fn answer_run(mut self, argv: &[&str], out: CmdOut) -> Self {
        self.answers
            .push((argv.iter().map(|a| (*a).to_owned()).collect(), out));
        self
    }

    /// A file as it is now (written by [`Env::write_atomic`] or given).
    #[must_use]
    pub fn written(&self, path: &Path) -> Option<String> {
        self.files.lock().ok()?.get(path).cloned()
    }

    /// The programs asked for, in order (answered or not).
    #[must_use]
    pub fn ran(&self) -> Vec<Vec<String>> {
        self.ran.lock().map(|r| r.clone()).unwrap_or_default()
    }
}

impl Env for MapEnv {
    fn var(&self, name: &str) -> Option<String> {
        self.vars.get(name).filter(|v| !v.is_empty()).cloned()
    }

    fn home(&self) -> Option<PathBuf> {
        self.home.clone()
    }

    fn read(&self, path: &Path) -> Option<String> {
        self.written(path)
    }

    fn write_atomic(&self, path: &Path, text: &str) -> Result<(), String> {
        self.files
            .lock()
            .map_err(|_| "the files in memory cannot be written".to_owned())?
            .insert(path.to_path_buf(), text.to_owned());
        Ok(())
    }

    fn run(&self, argv: &[String], _shell: bool) -> Result<CmdOut, String> {
        if let Ok(mut ran) = self.ran.lock() {
            ran.push(argv.to_vec());
        }
        self.answers
            .iter()
            .find(|(a, _)| a.as_slice() == argv)
            .map(|(_, out)| out.clone())
            .ok_or_else(|| "commands are not run in verification runs".to_owned())
    }
}

/// A credential kept by [`CredCache`].
#[derive(Clone, PartialEq, Eq)]
pub enum Cred {
    /// AWS access keys.
    Aws(AwsCredentials),
    /// A bearer token.
    Token(String),
}

impl std::fmt::Debug for Cred {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Aws(c) => f.debug_tuple("Aws").field(c).finish(),
            Self::Token(_) => f.write_str("Token(••••)"),
        }
    }
}

/// A cached credential and when it runs out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cached {
    /// The credential.
    pub value: Cred,
    /// When it runs out (seconds since 1970); `None`: it does not.
    pub expires_at: Option<u64>,
    /// Its source can give a different one when asked again (a token
    /// command, a sign-in), so after a refusal it is worth forgetting it
    /// and trying once more.
    pub from_cache_source: bool,
}

/// Credentials with an expiry, by name; shared through [`Helpers`].
#[derive(Default)]
pub struct CredCache(Mutex<HashMap<String, Cached>>);

impl std::fmt::Debug for CredCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let n = self.0.lock().map(|m| m.len()).unwrap_or_default();
        write!(f, "CredCache({n} kept)")
    }
}

impl CredCache {
    /// The credential kept under `key` while more than `margin_s` seconds
    /// are left before it runs out; one inside its margin counts as
    /// missing, so the source is asked again.
    #[must_use]
    pub fn get_fresh(&self, key: &str, now: u64, margin_s: u64) -> Option<Cached> {
        let map = self.0.lock().ok()?;
        let c = map.get(key)?;
        match c.expires_at {
            Some(at) if at <= now.saturating_add(margin_s) => None,
            _ => Some(c.clone()),
        }
    }

    /// Keep a credential under `key` (the one before is replaced).
    pub fn put(&self, key: &str, cached: Cached) {
        if let Ok(mut map) = self.0.lock() {
            map.insert(key.to_owned(), cached);
        }
    }

    /// Drop the credential under `key`; what was kept, if anything.
    pub fn remove(&self, key: &str) -> Option<Cached> {
        self.0.lock().ok()?.remove(key)
    }
}

/// A request to a sign-in service (a token endpoint, a credentials
/// portal). Every such call of the sign-in sources is built here, so the
/// network guard can mark it as a sign-in in one place (brief §3a).
#[must_use]
pub fn token_request(
    method: &str,
    url: &str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
) -> HttpRequest {
    HttpRequest {
        method: method.to_owned(),
        url: url.to_owned(),
        headers,
        body,
    }
}

/// Sign `req` in for provider `p`: a key or token header, or the AWS
/// signature (which covers every header already on the request, so this
/// runs last, just before sending).
///
/// # Errors
/// See [`SignInError`].
pub fn apply(p: &Provider, req: &mut HttpRequest, ctx: &AuthCtx<'_>) -> Result<(), SignInError> {
    match &p.auth {
        Auth::None => {}
        Auth::StoredKey(place) => {
            let key = ctx
                .secrets
                .get(&key_name(&p.id))
                .map_err(SignInError::Failed)?
                .filter(|k| !k.trim().is_empty())
                .ok_or_else(|| {
                    SignInError::Missing(format!("no key is kept for {} (Preferences, AI)", p.id))
                })?;
            push(req, place.header(key.trim()));
        }
        Auth::EnvKey(place, var) => {
            let key = ctx
                .env
                .var(var)
                .filter(|k| !k.trim().is_empty())
                .ok_or_else(|| {
                    SignInError::Missing(format!("the environment variable {var} is not set"))
                })?;
            push(req, place.header(key.trim()));
        }
        Auth::Helper {
            command,
            place,
            ttl_s,
        } => {
            let token = ctx
                .helpers
                .token(command, Duration::from_secs(*ttl_s))
                .map_err(SignInError::Failed)?;
            push(req, place.header(&token));
        }
        Auth::AwsSigV4 {
            source,
            region,
            service,
        } => {
            if region.trim().is_empty() {
                return Err(SignInError::Missing(format!(
                    "no AWS region is set for {} (the region of the endpoint, us-east-1 say)",
                    p.id
                )));
            }
            let creds = aws_credentials(p, source, ctx)?;
            sigv4::sign(
                req,
                &creds,
                region.trim(),
                service.trim(),
                ctx.now,
                sigv4::SignOptions::default(),
            )
            .map_err(|e| {
                SignInError::Failed(format!("the request cannot be signed for AWS: {e}"))
            })?;
        }
    }
    Ok(())
}

/// After the provider refused the credential (401, or 403 from AWS): drop a
/// cached one. `true` when one was dropped whose source may give a
/// different one, so trying once more can help; `false` for keys the user
/// keeps or sets (asking again gives the same key).
pub fn forget(p: &Provider, ctx: &AuthCtx<'_>) -> bool {
    match &p.auth {
        Auth::Helper { command, .. } => ctx.helpers.forget(command),
        Auth::AwsSigV4 { source, .. } => ctx
            .helpers
            .creds
            .remove(&aws_cache_key(p, source))
            .is_some_and(|c| c.from_cache_source),
        Auth::None | Auth::StoredKey(_) | Auth::EnvKey(..) => false,
    }
}

fn push(req: &mut HttpRequest, (name, value): (String, String)) {
    req.headers.push((name, value));
}

/// The name a provider's AWS credentials are cached under.
fn aws_cache_key(p: &Provider, source: &AwsSource) -> String {
    format!("aws:{}:{}", p.id, source.id())
}

/// The AWS credentials of a provider: from the cache while fresh, else from
/// their source.
fn aws_credentials(
    p: &Provider,
    source: &AwsSource,
    ctx: &AuthCtx<'_>,
) -> Result<AwsCredentials, SignInError> {
    if let Some(Cached {
        value: Cred::Aws(c),
        ..
    }) = ctx
        .helpers
        .creds
        .get_fresh(&aws_cache_key(p, source), ctx.now, REFRESH_MARGIN_S)
    {
        return Ok(c);
    }
    // The environment and the key store are read on every request (cheap,
    // and a changed key takes effect at once); the sources that run
    // programs or sign in will cache their answers (`CredCache::put`).
    match source {
        AwsSource::Env => aws_from_env(ctx.env).ok_or_else(|| {
            SignInError::Missing(
                "the environment variables AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY are not set"
                    .to_owned(),
            )
        }),
        AwsSource::Default => aws_from_env(ctx.env).ok_or_else(|| {
            SignInError::Missing(
                "no AWS credentials were found: AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY \
                 are not set, and OpenStation does not read AWS profiles yet (keep a key pair \
                 for this provider, or set the two variables)"
                    .to_owned(),
            )
        }),
        AwsSource::Stored => aws_from_store(p, ctx.secrets),
        AwsSource::Profile(name) => Err(SignInError::Missing(format!(
            "the AWS profile {name} cannot be used yet: OpenStation does not read AWS profiles \
             in this version (keep a key pair for this provider, or set AWS_ACCESS_KEY_ID and \
             AWS_SECRET_ACCESS_KEY)"
        ))),
        AwsSource::Cli(name) => Err(SignInError::Missing(format!(
            "signing in through the AWS CLI (profile {name}) is not built yet in this version \
             (keep a key pair for this provider, or set AWS_ACCESS_KEY_ID and \
             AWS_SECRET_ACCESS_KEY)"
        ))),
        // Never the default chain: that could sign with other keys of the
        // environment (another account) without the user choosing them.
        AwsSource::Unknown(text) if text.trim().is_empty() => Err(SignInError::Missing(format!(
            "no AWS source is set for {} (choose where its AWS keys come from in Preferences, AI)",
            p.id
        ))),
        AwsSource::Unknown(text) => Err(SignInError::Missing(format!(
            "the AWS source {} is not known to this version of OpenStation (choose another \
             source for {} in Preferences, AI)",
            text.trim(),
            p.id
        ))),
    }
}

/// `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and `AWS_SESSION_TOKEN`
/// (brief fact 11).
fn aws_from_env(env: &dyn Env) -> Option<AwsCredentials> {
    let id = env.var("AWS_ACCESS_KEY_ID")?.trim().to_owned();
    let secret = env.var("AWS_SECRET_ACCESS_KEY")?.trim().to_owned();
    if id.is_empty() || secret.is_empty() {
        return None;
    }
    Some(AwsCredentials {
        access_key_id: id,
        secret_access_key: secret,
        session_token: env
            .var("AWS_SESSION_TOKEN")
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty()),
        expires_at: None,
    })
}

/// A key pair kept in the OS store under the provider's name, as JSON
/// `{"access_key_id", "secret_access_key", "session_token"?}`.
// ASSUMPTION: the JSON shape is OpenStation's own (brief §5, `Stored`); no
// AWS tool reads it.
fn aws_from_store(p: &Provider, store: &dyn SecretStore) -> Result<AwsCredentials, SignInError> {
    let text = store
        .get(&key_name(&p.id))
        .map_err(SignInError::Failed)?
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| {
            SignInError::Missing(format!(
                "no AWS key pair is kept for {} (Preferences, AI)",
                p.id
            ))
        })?;
    let unreadable = || {
        SignInError::Failed(format!(
            "the AWS key pair kept for {} cannot be read: keep it again",
            p.id
        ))
    };
    let v: serde_json::Value = serde_json::from_str(&text).map_err(|_| unreadable())?;
    let field = |k: &str| {
        v.get(k)
            .and_then(serde_json::Value::as_str)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    };
    Ok(AwsCredentials {
        access_key_id: field("access_key_id").ok_or_else(unreadable)?,
        secret_access_key: field("secret_access_key").ok_or_else(unreadable)?,
        session_token: field("session_token"),
        expires_at: None,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::http::Unavailable;
    use crate::providers::{KeyPlace, presets};
    use crate::secrets::MemoryStore;

    fn ctx<'a>(
        store: &'a MemoryStore,
        helpers: &'a Helpers,
        env: &'a dyn Env,
        cancel: &'a AtomicBool,
    ) -> AuthCtx<'a> {
        AuthCtx {
            secrets: store,
            helpers,
            transport: &Unavailable,
            env,
            now: 1_440_938_160,
            cancel,
        }
    }

    fn signed(p: &Provider, cx: &AuthCtx<'_>) -> Result<Vec<(String, String)>, SignInError> {
        let mut r =
            HttpRequest::post_json("https://example.amazonaws.com/x", &serde_json::json!({}));
        apply(p, &mut r, cx)?;
        r.headers.remove(0);
        Ok(r.headers)
    }

    fn aws(source: AwsSource) -> Provider {
        let mut p = presets().remove(0).provider;
        p.id = "bedrock".to_owned();
        p.auth = Auth::AwsSigV4 {
            source,
            region: "us-east-1".to_owned(),
            service: "bedrock".to_owned(),
        };
        p
    }

    /// The tests of the former `secrets::headers`, moved here with it.
    #[test]
    fn keys_come_from_where_the_provider_says() {
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let env = MapEnv::empty();
        let stop = AtomicBool::new(false);
        let cx = ctx(&store, &helpers, &env, &stop);
        let mut p = presets().remove(0).provider;
        assert_eq!(
            signed(&p, &cx).unwrap_err(),
            SignInError::Missing("no key is kept for anthropic (Preferences, AI)".to_owned())
        );
        store.set(&key_name(&p.id), "sk-test").unwrap();
        assert_eq!(
            signed(&p, &cx).unwrap(),
            vec![("x-api-key".to_owned(), "sk-test".to_owned())]
        );
        p.auth = Auth::Helper {
            command: "echo tok123".into(),
            place: KeyPlace::Bearer,
            ttl_s: 60,
        };
        assert_eq!(
            signed(&p, &cx).unwrap(),
            vec![("Authorization".to_owned(), "Bearer tok123".to_owned())]
        );
        // Refused: the cached token is dropped, so asking again may help.
        assert!(forget(&p, &cx));
        assert!(!forget(&p, &cx), "nothing left to drop");
        p.auth = Auth::EnvKey(KeyPlace::Bearer, "OPENSTATION_TEST_SURELY_UNSET_VAR".into());
        assert!(signed(&p, &cx).unwrap_err().to_string().contains("not set"));
        assert!(!forget(&p, &cx));
        p.auth = Auth::None;
        assert!(signed(&p, &cx).unwrap().is_empty());
        store.delete(&key_name("anthropic")).unwrap();
        assert!(store.get(&key_name("anthropic")).unwrap().is_none());
    }

    #[test]
    fn env_key_reads_the_injected_environment() {
        const VAR: &str = "OPENSTATION_TEST_INJECTED_ONLY_KEY";
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let stop = AtomicBool::new(false);
        let mut p = presets().remove(0).provider;
        p.auth = Auth::EnvKey(KeyPlace::Bearer, VAR.to_owned());
        let env = MapEnv::empty().with_var(VAR, "  from-the-map  ");
        assert_eq!(
            signed(&p, &ctx(&store, &helpers, &env, &stop)).unwrap(),
            vec![("Authorization".to_owned(), "Bearer from-the-map".to_owned())]
        );
        // The process environment was neither read nor changed.
        assert!(std::env::var(VAR).is_err());
        let empty = MapEnv::empty();
        assert_eq!(
            signed(&p, &ctx(&store, &helpers, &empty, &stop)).unwrap_err(),
            SignInError::Missing(format!("the environment variable {VAR} is not set"))
        );
        // An empty value counts as unset.
        let blank = MapEnv::empty().with_var(VAR, "   ");
        assert!(signed(&p, &ctx(&store, &helpers, &blank, &stop)).is_err());
    }

    #[test]
    fn aws_env_and_stored_sources_sign() {
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let stop = AtomicBool::new(false);
        let env = MapEnv::empty()
            .with_var("AWS_ACCESS_KEY_ID", "AKIDEXAMPLE")
            .with_var(
                "AWS_SECRET_ACCESS_KEY",
                "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY",
            )
            .with_var("AWS_SESSION_TOKEN", "session-1");
        let cx = ctx(&store, &helpers, &env, &stop);
        for source in [AwsSource::Env, AwsSource::Default] {
            let h = signed(&aws(source), &cx).unwrap();
            let get = |n: &str| {
                h.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(n))
                    .map(|(_, v)| v.as_str())
            };
            assert_eq!(get("x-amz-date"), Some("20150830T123600Z"));
            assert_eq!(get("x-amz-security-token"), Some("session-1"));
            assert!(
                get("authorization").unwrap().starts_with(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20150830/us-east-1/bedrock/aws4_request, \
                     SignedHeaders=content-type;host;x-amz-date;x-amz-security-token, Signature="
                ),
                "{h:?}"
            );
        }
        // Not cached: a changed variable takes effect at once, and a refusal
        // gives no reason to try again.
        assert!(!forget(&aws(AwsSource::Env), &cx));
        // The key store: JSON with the pair.
        let p = aws(AwsSource::Stored);
        let empty = MapEnv::empty();
        let cx = ctx(&store, &helpers, &empty, &stop);
        assert!(
            matches!(signed(&p, &cx), Err(SignInError::Missing(m)) if m.contains("no AWS key pair"))
        );
        store.set(&key_name("bedrock"), "not json").unwrap();
        let e = signed(&p, &cx).unwrap_err();
        assert!(
            matches!(&e, SignInError::Failed(m) if m.contains("cannot be read")),
            "{e}"
        );
        assert!(
            !e.to_string().contains("not json"),
            "the kept text is not shown"
        );
        store
            .set(
                &key_name("bedrock"),
                r#"{"access_key_id":"AKIDSTORED","secret_access_key":"s"}"#,
            )
            .unwrap();
        let h = signed(&p, &cx).unwrap();
        assert!(
            h.iter()
                .any(|(k, v)| k == "Authorization" && v.contains("Credential=AKIDSTORED/"))
        );
        assert!(
            !h.iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("x-amz-security-token"))
        );
    }

    #[test]
    fn aws_sources_not_built_yet_say_what_to_do() {
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let stop = AtomicBool::new(false);
        let env = MapEnv::empty();
        let cx = ctx(&store, &helpers, &env, &stop);
        for (source, word) in [
            (AwsSource::Default, "AWS_ACCESS_KEY_ID"),
            (AwsSource::Env, "AWS_ACCESS_KEY_ID"),
            (AwsSource::Profile("dev".to_owned()), "profile dev"),
            (AwsSource::Cli("dev".to_owned()), "AWS CLI (profile dev)"),
            (
                AwsSource::Unknown("sso:corp".to_owned()),
                "the AWS source sso:corp is not known",
            ),
            (AwsSource::Unknown(String::new()), "no AWS source is set"),
        ] {
            match signed(&aws(source), &cx) {
                Err(SignInError::Missing(m)) => assert!(m.contains(word), "{m}"),
                other => panic!("{other:?}"),
            }
        }
        let mut p = aws(AwsSource::Env);
        if let Auth::AwsSigV4 { region, .. } = &mut p.auth {
            region.clear();
        }
        assert!(matches!(signed(&p, &cx), Err(SignInError::Missing(m)) if m.contains("region")));
        // No program was run and no file read for any of them.
        assert!(env.ran().is_empty());
    }

    #[test]
    fn an_unknown_aws_source_never_signs_with_the_environment() {
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let stop = AtomicBool::new(false);
        // Keys of some other account are in the environment and kept.
        let env = MapEnv::empty()
            .with_var("AWS_ACCESS_KEY_ID", "AKIDOTHER")
            .with_var("AWS_SECRET_ACCESS_KEY", "other");
        store
            .set(
                &key_name("bedrock"),
                r#"{"access_key_id":"AKIDKEPT","secret_access_key":"s"}"#,
            )
            .unwrap();
        let cx = ctx(&store, &helpers, &env, &stop);
        let mut r =
            HttpRequest::post_json("https://example.amazonaws.com/x", &serde_json::json!({}));
        let before = r.headers.clone();
        let e = apply(&aws(AwsSource::Unknown("sso:corp".to_owned())), &mut r, &cx).unwrap_err();
        assert!(
            matches!(&e, SignInError::Missing(m) if m.contains("sso:corp")),
            "{e}"
        );
        assert_eq!(r.headers, before, "nothing was added to the request");
        assert!(!forget(
            &aws(AwsSource::Unknown("sso:corp".to_owned())),
            &cx
        ));
    }

    #[test]
    fn cached_credentials_are_used_while_fresh_and_forgotten_when_refused() {
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let stop = AtomicBool::new(false);
        let env = MapEnv::empty()
            .with_var("AWS_ACCESS_KEY_ID", "AKIDFRESH")
            .with_var("AWS_SECRET_ACCESS_KEY", "s");
        let p = aws(AwsSource::Env);
        let key = aws_cache_key(&p, &AwsSource::Env);
        let cached = |at: u64| Cached {
            value: Cred::Aws(AwsCredentials {
                access_key_id: "AKIDCACHED".to_owned(),
                secret_access_key: "c".to_owned(),
                session_token: None,
                expires_at: Some(at),
            }),
            expires_at: Some(at),
            from_cache_source: true,
        };
        let mut cx = ctx(&store, &helpers, &env, &stop);
        let id = |cx: &AuthCtx<'_>| {
            signed(&p, cx)
                .unwrap()
                .into_iter()
                .find(|(k, _)| k == "Authorization")
                .map(|(_, v)| v)
                .unwrap()
        };
        helpers
            .creds
            .put(&key, cached(cx.now + REFRESH_MARGIN_S + 60));
        assert!(id(&cx).contains("Credential=AKIDCACHED/"));
        // Inside the margin: the source is asked again.
        cx.now += 120;
        assert!(id(&cx).contains("Credential=AKIDFRESH/"));
        cx.now -= 120;
        assert!(id(&cx).contains("Credential=AKIDCACHED/"));
        assert!(forget(&p, &cx));
        assert!(id(&cx).contains("Credential=AKIDFRESH/"));
        assert!(!forget(&p, &cx));
        // Long-term credentials (no expiry) stay until forgotten.
        let mut long = cached(0);
        long.expires_at = None;
        long.from_cache_source = false;
        helpers.creds.put(&key, long);
        cx.now = u64::MAX - 1;
        assert!(id(&cx).contains("Credential=AKIDCACHED/"));
        assert!(!forget(&p, &cx), "its source would give the same again");
    }

    #[test]
    fn map_env_holds_files_programs_and_home() {
        let env = MapEnv::empty()
            .with_home("fakehome")
            .with_file(Path::new("fakehome").join("a.txt"), "text")
            .answer_run(
                &["az", "version"],
                CmdOut {
                    status_ok: true,
                    stdout: "{}".to_owned(),
                    stderr_first_line: String::new(),
                },
            );
        assert_eq!(env.home(), Some(PathBuf::from("fakehome")));
        assert_eq!(
            env.read(&Path::new("fakehome").join("a.txt")).as_deref(),
            Some("text")
        );
        let p = Path::new("fakehome").join("b.json");
        assert!(env.read(&p).is_none());
        env.write_atomic(&p, "{}").unwrap();
        assert_eq!(env.written(&p).as_deref(), Some("{}"));
        let argv = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(env.run(&argv(&["az", "version"]), true).unwrap().status_ok);
        assert_eq!(
            env.run(&argv(&["aws", "configure"]), false).unwrap_err(),
            "commands are not run in verification runs"
        );
        assert_eq!(
            env.ran(),
            vec![argv(&["az", "version"]), argv(&["aws", "configure"])]
        );
        let empty = MapEnv::empty();
        assert!(empty.home().is_none() && empty.var("PATH").is_none());
        // The home folder's order (brief fact 12).
        let vars = |list: &'static [(&'static str, &'static str)]| {
            move |n: &str| {
                list.iter()
                    .find(|(k, _)| *k == n)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        for windows in [true, false] {
            assert_eq!(
                home_from(vars(&[("USERPROFILE", "u"), ("HOME", "h")]), windows),
                Some(PathBuf::from("h"))
            );
        }
        assert_eq!(
            home_from(vars(&[("USERPROFILE", "u"), ("HOMEDRIVE", "C:")]), true),
            Some(PathBuf::from("u"))
        );
        assert_eq!(
            home_from(vars(&[("HOMEDRIVE", "D:"), ("HOMEPATH", "\\x")]), true),
            Some(PathBuf::from("D:\\x"))
        );
        assert_eq!(home_from(vars(&[("HOMEDRIVE", "D:")]), true), None);
        // Elsewhere only HOME counts ("(Windows platforms)" for the others).
        assert_eq!(
            home_from(
                vars(&[
                    ("USERPROFILE", "u"),
                    ("HOMEDRIVE", "D:"),
                    ("HOMEPATH", "\\x")
                ]),
                false
            ),
            None
        );
    }

    #[test]
    fn sign_in_errors_read_as_sentences() {
        let e = SignInError::Expired {
            what: "Google sign-in has expired".to_owned(),
            fix: "Run `gcloud auth application-default login`, then try again".to_owned(),
        };
        assert_eq!(
            e.to_string(),
            "Google sign-in has expired. Run `gcloud auth application-default login`, then try again."
        );
        let t = token_request("GET", "https://portal.example/x", Vec::new(), Vec::new());
        assert_eq!(
            (t.method.as_str(), t.url.as_str()),
            ("GET", "https://portal.example/x")
        );
        assert_eq!(format!("{:?}", Cred::Token("SECRET".into())), "Token(••••)");
    }
}
