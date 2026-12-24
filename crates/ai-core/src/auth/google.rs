//! Google: Application Default Credentials for [`Auth::GoogleAdc`], and the
//! addresses of Claude and Gemini on Google Cloud (Vertex AI) for the
//! `vertex-claude` and `vertex-gemini` presets.
//!
//! Sources (brief `docs/plan/m8-s3-clouds.md`, facts 34 to 39; for the full
//! story docs/decisions.md, package M8-3b-6):
//! - where the credentials file is: Google's "Application Default
//!   Credentials" page (the `GOOGLE_APPLICATION_CREDENTIALS` variable, then
//!   the file `gcloud auth application-default login` writes:
//!   `$HOME/.config/gcloud/application_default_credentials.json` on Linux
//!   and macOS, `%APPDATA%\gcloud\application_default_credentials.json` on
//!   Windows), and google-auth-library-python `_cloud_sdk.get_config_path`
//!   (the `CLOUDSDK_CONFIG` variable replaces that folder; on Windows
//!   without `APPDATA` the folder is `%SystemDrive%\gcloud`). The metadata
//!   server of Google's own machines is not asked: OpenStation does not run
//!   on Google Cloud;
//! - the file: google-auth `credentials.py` `from_authorized_user_info`
//!   (`refresh_token`, `client_id` and `client_secret` are needed,
//!   `quota_project_id` "may not exist"), type `authorized_user`;
//! - the refresh: Google's OAuth 2.0 guide for installed applications
//!   ("Refreshing an access token": a form `POST` to
//!   `https://oauth2.googleapis.com/token` with `client_id`,
//!   `client_secret`, `refresh_token` and `grant_type=refresh_token`; the
//!   answer's `access_token`, `expires_in` and `token_type` `Bearer`;
//!   `invalid_grant` when "the token may have expired or has been
//!   invalidated"), and google-auth `_client.py` (`expires_in` may come as
//!   a string);
//! - the quota project: Google's system parameters page (the header
//!   `X-Goog-User-Project`, "A caller-specified project for quota and
//!   billing purposes");
//! - the addresses: Anthropic's page on Claude models on Google Cloud
//!   (Google managed) for the hosts and the `publishers/anthropic` path,
//!   Google's `streamGenerateContent` reference for Gemini.
//!
//! Other kinds of credentials files (service accounts, workload identity)
//! need Google's own libraries (a service account signs with RSA, which
//! ADR-013 leaves to a token command); OpenStation says so and names the
//! token command. The gcloud files are only read, never written. The
//! access token is kept in [`super::CredCache`] until five minutes before
//! it runs out; no token, refresh token or client secret reaches a message,
//! a log, the settings or a `Debug` text.
//!
//! [`Auth::GoogleAdc`]: crate::providers::Auth::GoogleAdc

use super::{AuthCtx, Cached, Cred, Env, REFRESH_MARGIN_S, SignInError, token_request};
use crate::crypto;
use crate::http::{self, HttpError, HttpRequest};
use crate::oauth::OAuthError;
use crate::providers::{KeyPlace, Provider};
use serde_json::Value;
use std::path::PathBuf;

/// Google's token endpoint (google-auth's `_GOOGLE_OAUTH2_TOKEN_ENDPOINT`,
/// the address of Google's guide).
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";

/// The name of the credentials file in the gcloud folder.
pub const ADC_FILE: &str = "application_default_credentials.json";

/// The command that signs in for Application Default Credentials.
pub const LOGIN: &str = "gcloud auth application-default login";

/// The token command for credentials files OpenStation does not read.
pub const PRINT_TOKEN: &str = "gcloud auth application-default print-access-token";

/// The header that names the project billed for quota.
pub const QUOTA_HEADER: &str = "x-goog-user-project";

/// How long an access token is used when the answer gives no readable
/// `expires_in`.
// ASSUMPTION: OpenStation's choice (Google's guide shows `expires_in` in
// every answer). With the five-minute refresh margin such a token serves
// the request at hand and the next request asks for a new one, so a token
// is never used past an end nobody told us.
const NO_EXPIRY_S: u64 = 5 * 60;

/// Where the credentials file was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// Named by the provider's sign-in.
    Provider,
    /// Named by `GOOGLE_APPLICATION_CREDENTIALS`.
    Variable,
    /// The file `gcloud auth application-default login` writes.
    Gcloud,
}

/// The gcloud settings folder: `CLOUDSDK_CONFIG` when set, else
/// `%APPDATA%\gcloud` (`windows`; without `APPDATA`, `%SystemDrive%\gcloud`)
/// or `$HOME/.config/gcloud`.
fn config_dir(env: &dyn Env, windows: bool) -> Option<PathBuf> {
    if let Some(dir) = env.var("CLOUDSDK_CONFIG") {
        return Some(PathBuf::from(dir));
    }
    if windows {
        env.var("APPDATA")
            .map(|a| PathBuf::from(a).join("gcloud"))
            .or_else(|| {
                env.var("SystemDrive")
                    .map(|d| PathBuf::from(format!("{}\\gcloud", d.trim_end_matches('\\'))))
            })
    } else {
        env.home().map(|h| h.join(".config").join("gcloud"))
    }
}

/// Where the Application Default Credentials file is when the provider
/// names none: `GOOGLE_APPLICATION_CREDENTIALS`, else
/// `application_default_credentials.json` in the gcloud folder
/// (`CLOUDSDK_CONFIG`, else `%APPDATA%\gcloud` on Windows (`windows`) and
/// `$HOME/.config/gcloud` elsewhere). `None` when neither the variable nor
/// the folder is known. The sign-in step calls it with `cfg!(windows)`;
/// tests call both branches on every system.
#[must_use]
pub fn adc_file(env: &dyn Env, windows: bool) -> Option<PathBuf> {
    locate(None, env, windows).map(|(path, _)| path)
}

/// The credentials file and where it was found: the provider's own file,
/// else [`adc_file`].
fn locate(file: Option<&str>, env: &dyn Env, windows: bool) -> Option<(PathBuf, Origin)> {
    if let Some(f) = file.map(str::trim).filter(|f| !f.is_empty()) {
        return Some((PathBuf::from(f), Origin::Provider));
    }
    if let Some(f) = env.var("GOOGLE_APPLICATION_CREDENTIALS") {
        return Some((PathBuf::from(f), Origin::Variable));
    }
    config_dir(env, windows).map(|d| (d.join(ADC_FILE), Origin::Gcloud))
}

/// The fields of an `authorized_user` file OpenStation uses.
#[derive(Clone, PartialEq, Eq)]
struct AuthorizedUser {
    client_id: String,
    client_secret: String,
    refresh_token: String,
    /// `quota_project_id`, when the file has one.
    quota_project: Option<String>,
}

impl std::fmt::Debug for AuthorizedUser {
    /// Only whether a quota project is set: the rest are secrets (the
    /// client id is not, but it says nothing useful either).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthorizedUser")
            .field("quota_project", &self.quota_project)
            .finish_non_exhaustive()
    }
}

/// What a credentials file holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FileKind {
    /// The `authorized_user` credentials of `gcloud auth
    /// application-default login`.
    User(AuthorizedUser),
    /// Another `type` (written as it is; empty when the file has none).
    Other(String),
}

/// A value that can go into a header as it is: printable ASCII, no space.
fn one_word(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic())
}

/// Read a credentials file. The error completes the sentence "the file …"
/// and never quotes the file.
fn parse_file(text: &str) -> Result<FileKind, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let v: Value = serde_json::from_str(text).map_err(|_| "is not JSON".to_owned())?;
    if !v.is_object() {
        return Err("is not a JSON object".to_owned());
    }
    let field = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let kind = field("type").unwrap_or_default();
    if kind != "authorized_user" {
        return Ok(FileKind::Other(kind));
    }
    let (client_id, client_secret, refresh_token) = (
        field("client_id"),
        field("client_secret"),
        field("refresh_token"),
    );
    let missing: Vec<&str> = [
        ("refresh_token", refresh_token.is_none()),
        ("client_id", client_id.is_none()),
        ("client_secret", client_secret.is_none()),
    ]
    .into_iter()
    .filter_map(|(name, gone)| gone.then_some(name))
    .collect();
    let (Some(client_id), Some(client_secret), Some(refresh_token)) =
        (client_id, client_secret, refresh_token)
    else {
        return Err(format!("lacks {}", missing.join(", ")));
    };
    let quota_project = field("quota_project_id");
    if quota_project.as_deref().is_some_and(|q| !one_word(q)) {
        return Err("has a quota_project_id that is not a project id".to_owned());
    }
    Ok(FileKind::User(AuthorizedUser {
        client_id,
        client_secret,
        refresh_token,
        quota_project,
    }))
}

/// The name a provider's access token is cached under: the provider and a
/// hash of the sign-in it was made from, so a new `gcloud auth
/// application-default login` (a new refresh token) is never answered with
/// the token of the one before. Only the hash is kept; it is never shown.
fn cache_key(p: &Provider, u: &AuthorizedUser) -> String {
    let mut signed_in = Vec::new();
    signed_in.extend_from_slice(u.client_id.as_bytes());
    signed_in.push(b'\n');
    signed_in.extend_from_slice(u.refresh_token.as_bytes());
    format!(
        "google-adc:{}:{}",
        p.id,
        crypto::hex(&crypto::sha256(&signed_in))
    )
}

/// The sign-in ran out; only the user can renew it.
fn expired() -> SignInError {
    SignInError::Expired {
        what: "Google sign-in has expired".to_owned(),
        fix: format!("Run `{LOGIN}`, then try again"),
    }
}

/// Signing in was stopped by the user.
fn stopped() -> SignInError {
    SignInError::Failed("signing in to Google was stopped".to_owned())
}

/// The provider's `authorized_user` credentials, from its file.
fn credentials(
    p: &Provider,
    file: Option<&str>,
    env: &dyn Env,
) -> Result<AuthorizedUser, SignInError> {
    let Some((path, origin)) = locate(file, env, cfg!(windows)) else {
        return Err(SignInError::Missing(format!(
            "no Google sign-in was found for {}: GOOGLE_APPLICATION_CREDENTIALS is not set and the \
             gcloud settings folder is not known. Run `{LOGIN}`, then try again",
            p.id
        )));
    };
    let shown = path.display();
    let text = env.read(&path).ok_or_else(|| {
        SignInError::Missing(match origin {
            Origin::Provider => format!(
                "the Google credentials file {shown} set for {} was not found or cannot be read",
                p.id
            ),
            Origin::Variable => format!(
                "GOOGLE_APPLICATION_CREDENTIALS names {shown}, which was not found or cannot be \
                 read"
            ),
            Origin::Gcloud => format!(
                "no Google sign-in was found on this computer ({shown} is missing). Run \
                 `{LOGIN}`, then try again"
            ),
        })
    })?;
    match parse_file(&text) {
        Ok(FileKind::User(u)) => Ok(u),
        Ok(FileKind::Other(kind)) => Err(SignInError::Missing(format!(
            "the Google credentials file {shown} is {}, which needs Google's own libraries; use \
             the token command `{PRINT_TOKEN}` instead",
            if kind.is_empty() {
                "of no type".to_owned()
            } else {
                format!("of type {kind}")
            }
        ))),
        Err(why) => Err(SignInError::Failed(format!(
            "the Google credentials file {shown} {why}. Run `{LOGIN}` again, then try again"
        ))),
    }
}

/// Exchange the refresh token for an access token; the token and when it
/// runs out (seconds since 1970).
fn refresh(u: &AuthorizedUser, ctx: &AuthCtx<'_>) -> Result<(String, u64), SignInError> {
    let req = token_request(
        "POST",
        TOKEN_URL,
        vec![("Content-Type".to_owned(), http::FORM_TYPE.to_owned())],
        http::form_urlencode(&[
            ("client_id", &u.client_id),
            ("client_secret", &u.client_secret),
            ("refresh_token", &u.refresh_token),
            ("grant_type", "refresh_token"),
        ])
        .into_bytes(),
    );
    let (head, body) = http::fetch(ctx.transport, &req, ctx.cancel).map_err(|e| match e {
        HttpError::Cancelled => stopped(),
        e => SignInError::Failed(format!(
            "Google's sign-in service could not be reached: {e}. Check the connection, then try \
             again"
        )),
    })?;
    let set = match crate::oauth::token::parse_token_response(head.status, &body, ctx.now) {
        Ok(set) => set,
        // "the token may have expired or has been invalidated".
        Err(OAuthError::InvalidGrant(_)) => return Err(expired()),
        Err(OAuthError::InvalidClient(_)) => {
            return Err(SignInError::Failed(format!(
                "Google refused the client named in the credentials file (invalid_client). Run \
                 `{LOGIN}`, then try again"
            )));
        }
        Err(OAuthError::Server { status, error, .. }) if (200..300).contains(&status) => {
            return Err(SignInError::Failed(format!(
                "Google's sign-in service answered without an access token{}. Try again later",
                error.map(|e| format!(" ({e})")).unwrap_or_default()
            )));
        }
        Err(OAuthError::Server { status, error, .. }) => {
            return Err(SignInError::Failed(format!(
                "Google's sign-in service gave no access token (HTTP {status}{}). Try again \
                 later; if it goes on, run `{LOGIN}`",
                error.map(|e| format!(", {e}")).unwrap_or_default()
            )));
        }
        Err(other) => {
            return Err(SignInError::Failed(format!(
                "Google's sign-in service gave no access token: {other}"
            )));
        }
    };
    if !set.token_type.is_empty() && !set.token_type.eq_ignore_ascii_case("bearer") {
        return Err(SignInError::Failed(format!(
            "Google's sign-in service gave a token of type {:?}, not a Bearer token",
            set.token_type.chars().take(40).collect::<String>()
        )));
    }
    if !one_word(&set.access_token) {
        return Err(SignInError::Failed(
            "Google's sign-in service gave an access token that is not a single word".to_owned(),
        ));
    }
    let expires_at = set
        .expires_at
        .unwrap_or_else(|| ctx.now.saturating_add(NO_EXPIRY_S));
    Ok((set.access_token, expires_at))
}

/// The provider's access token and quota project: the token kept while
/// more than five minutes are left, else a new one from Google's token
/// endpoint.
///
/// # Errors
/// No credentials file, one OpenStation does not read, the sign-in ran out
/// (`invalid_grant`: the user must sign in again), or Google could not be
/// reached or gave no token.
pub fn token(
    p: &Provider,
    file: Option<&str>,
    ctx: &AuthCtx<'_>,
) -> Result<(String, Option<String>), SignInError> {
    let u = credentials(p, file, ctx.env)?;
    let key = cache_key(p, &u);
    if let Some(Cached {
        value: Cred::Token(t),
        ..
    }) = ctx.helpers.creds.get_fresh(&key, ctx.now, REFRESH_MARGIN_S)
    {
        return Ok((t, u.quota_project));
    }
    let (token, expires_at) = refresh(&u, ctx)?;
    ctx.helpers.creds.put(
        &key,
        Cached {
            value: Cred::Token(token.clone()),
            expires_at: Some(expires_at),
            from_cache_source: true,
        },
    );
    Ok((token, u.quota_project))
}

/// Sign `req` in with the provider's Google access token
/// (`Authorization: Bearer`) and, when the credentials file names one, its
/// quota project (`x-goog-user-project`, unless the provider's own headers
/// already set it).
///
/// # Errors
/// See [`token`].
pub fn apply(
    p: &Provider,
    file: Option<&str>,
    req: &mut HttpRequest,
    ctx: &AuthCtx<'_>,
) -> Result<(), SignInError> {
    let (token, quota) = token(p, file, ctx)?;
    req.headers.push(KeyPlace::Bearer.header(&token));
    if let Some(project) = quota
        && !req
            .headers
            .iter()
            .any(|(k, _)| k.trim().eq_ignore_ascii_case(QUOTA_HEADER))
    {
        req.headers.push((QUOTA_HEADER.to_owned(), project));
    }
    Ok(())
}

/// After the provider refused the token: drop it, so the next request asks
/// for a new one. `true` when one was kept.
pub fn forget(p: &Provider, file: Option<&str>, ctx: &AuthCtx<'_>) -> bool {
    credentials(p, file, ctx.env).is_ok_and(|u| {
        ctx.helpers
            .creds
            .remove(&cache_key(p, &u))
            .is_some_and(|c| c.from_cache_source)
    })
}

/// The host of a Google Cloud location (Anthropic's page on Claude models
/// on Google Cloud): `global` is `aiplatform.googleapis.com`, the
/// multi-regions `us` and `eu` are `aiplatform.us.rep.googleapis.com` and
/// `aiplatform.eu.rep.googleapis.com`, a region (`europe-west1`) is
/// `europe-west1-aiplatform.googleapis.com`. Regional endpoints serve
/// Claude Sonnet 4.6 and earlier only, and the multi-region and regional
/// ones cost 10 percent more than global for Claude 4.5 and later.
#[must_use]
pub fn vertex_host(location: &str) -> String {
    match location {
        "global" => "aiplatform.googleapis.com".to_owned(),
        "us" | "eu" => format!("aiplatform.{location}.rep.googleapis.com"),
        region => format!("{region}-aiplatform.googleapis.com"),
    }
}

/// A Google Cloud project or location name: lower-case letters, digits and
/// hyphens (brief §10; it becomes part of a host name or a path).
fn cloud_name<'a>(what: &str, name: &'a str, example: &str) -> Result<&'a str, String> {
    let name = name.trim();
    if !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        Ok(name)
    } else {
        Err(format!(
            "the Google Cloud {what} {name:?} cannot be used: only lower-case letters, digits \
             and hyphens ({example})"
        ))
    }
}

/// `https://{host}/v1/projects/{project}/locations/{location}/publishers/{publisher}`.
fn vertex_base_url(project: &str, location: &str, publisher: &str) -> Result<String, String> {
    let project = cloud_name("project", project, "the project id, my-project say")?;
    let location = cloud_name("location", location, "global, us, eu or europe-west1 say")?;
    Ok(format!(
        "https://{}/v1/projects/{project}/locations/{location}/publishers/{publisher}",
        vertex_host(location)
    ))
}

/// The base address of Claude in a Google Cloud project at a location
/// (requests go to `{base}/models/{model}:streamRawPredict`).
///
/// # Errors
/// The project or the location is not a plain name.
pub fn vertex_claude_base_url(project: &str, location: &str) -> Result<String, String> {
    vertex_base_url(project, location, "anthropic")
}

/// The base address of Gemini in a Google Cloud project at a location
/// (the Gemini format adds `/models/{model}:streamGenerateContent?alt=sse`).
///
/// # Errors
/// The project or the location is not a plain name.
pub fn vertex_gemini_base_url(project: &str, location: &str) -> Result<String, String> {
    vertex_base_url(project, location, "google")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::auth::MapEnv;
    use crate::chat::{ChatRequest, Message};
    use crate::client::{Client, Framing, TurnError};
    use crate::http::{HttpHead, Transport};
    use crate::providers::{Auth, Kind, Route, presets};
    use crate::secrets::{Helpers, MemoryStore};
    use std::collections::VecDeque;
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A header a request carries (names ignore case).
    trait Sent {
        fn sent(&self, name: &str) -> Option<&str>;
    }

    impl Sent for HttpRequest {
        fn sent(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
        }
    }

    const NOW: u64 = 1_800_000_000;
    const FORM: &str = "application/x-www-form-urlencoded";
    /// An answer of the Anthropic format saying "Hi".
    const HI: &str = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n";

    fn user_file(refresh_token: &str, quota: Option<&str>) -> String {
        let mut v = serde_json::json!({
            "account": "",
            "client_id": "client-1.apps.example",
            "client_secret": "planted-client-secret",
            "refresh_token": refresh_token,
            "type": "authorized_user",
            "universe_domain": "googleapis.com",
        });
        if let Some(q) = quota {
            v["quota_project_id"] = q.into();
        }
        v.to_string()
    }

    fn token_answer(token: &str, expires_in: &str) -> String {
        format!(
            r#"{{"access_token":"{token}","expires_in":{expires_in},"scope":"https://www.googleapis.com/auth/cloud-platform","token_type":"Bearer"}}"#
        )
    }

    fn gcloud_dir() -> PathBuf {
        Path::new("fakehome").join("gcloud")
    }

    /// An environment whose gcloud folder (through `CLOUDSDK_CONFIG`, the
    /// same on every system) holds `text`.
    fn env_with(text: &str) -> MapEnv {
        MapEnv::empty()
            .with_var("CLOUDSDK_CONFIG", &gcloud_dir().display().to_string())
            .with_file(gcloud_dir().join(ADC_FILE), text)
    }

    /// A scripted server: the answers in order, every request kept.
    #[derive(Default)]
    struct Script {
        answers: Mutex<VecDeque<Option<(u16, String)>>>,
        seen: Mutex<Vec<HttpRequest>>,
    }

    impl Script {
        fn answer(self, status: u16, body: &str) -> Self {
            self.answers
                .lock()
                .unwrap()
                .push_back(Some((status, body.to_owned())));
            self
        }

        fn no_answer(self) -> Self {
            self.answers.lock().unwrap().push_back(None);
            self
        }

        fn seen(&self) -> Vec<HttpRequest> {
            self.seen.lock().unwrap().clone()
        }

        fn token_calls(&self) -> usize {
            self.seen().iter().filter(|r| r.url == TOKEN_URL).count()
        }
    }

    impl Transport for Script {
        fn send(
            &self,
            req: &HttpRequest,
            sink: &mut dyn FnMut(&[u8]) -> bool,
            cancel: &AtomicBool,
        ) -> Result<HttpHead, HttpError> {
            self.seen.lock().unwrap().push(req.clone());
            if cancel.load(Ordering::Relaxed) {
                return Err(HttpError::Cancelled);
            }
            match self.answers.lock().unwrap().pop_front() {
                Some(Some((status, body))) => {
                    sink(body.as_bytes());
                    Ok(HttpHead {
                        status,
                        headers: Vec::new(),
                    })
                }
                Some(None) => Err(HttpError::Io("the connection was reset".to_owned())),
                None => Err(HttpError::Io("nothing more is scripted".to_owned())),
            }
        }
    }

    struct World {
        store: MemoryStore,
        helpers: Helpers,
        stop: AtomicBool,
    }

    impl World {
        fn new() -> Self {
            Self {
                store: MemoryStore::default(),
                helpers: Helpers::default(),
                stop: AtomicBool::new(false),
            }
        }

        fn ctx<'a>(&'a self, env: &'a dyn Env, t: &'a dyn Transport, now: u64) -> AuthCtx<'a> {
            AuthCtx {
                secrets: &self.store,
                helpers: &self.helpers,
                transport: t,
                env,
                now,
                cancel: &self.stop,
            }
        }
    }

    fn preset(id: &str) -> Provider {
        presets()
            .into_iter()
            .map(|p| p.provider)
            .find(|p| p.id == id)
            .unwrap()
    }

    fn chat<'a>(p: &'a Provider, msgs: &'a [Message]) -> ChatRequest<'a> {
        ChatRequest {
            model: &p.model,
            system: "",
            messages: msgs,
            tools: &[],
            max_output: 100,
            effort: None,
        }
    }

    /// The request a provider sends for "hi", signed in.
    fn signed_request(p: &Provider, cx: &AuthCtx<'_>) -> Result<HttpRequest, SignInError> {
        let msgs = [Message::user("hi")];
        let mut r = crate::providers::request(p, &chat(p, &msgs));
        crate::auth::apply(p, &mut r, cx)?;
        Ok(r)
    }

    /// The fields of a form body, decoded.
    fn form_fields(body: &[u8]) -> Vec<(String, String)> {
        let decode = |s: &str| {
            let s = s.replace('+', " ");
            let bytes = s.as_bytes();
            let mut out = Vec::new();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'%' {
                    let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                    out.push(u8::from_str_radix(hex, 16).unwrap());
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            String::from_utf8(out).unwrap()
        };
        std::str::from_utf8(body)
            .unwrap()
            .split('&')
            .map(|pair| {
                let (k, v) = pair.split_once('=').unwrap();
                (decode(k), decode(v))
            })
            .collect()
    }

    #[test]
    fn adc_file_location_per_system() {
        let env = MapEnv::empty()
            .with_home("fakehome")
            .with_var("APPDATA", "appdata")
            .with_var("SystemDrive", "D:");
        // Windows: %APPDATA%\gcloud; elsewhere: $HOME/.config/gcloud.
        assert_eq!(
            adc_file(&env, true),
            Some(Path::new("appdata").join("gcloud").join(ADC_FILE))
        );
        assert_eq!(
            adc_file(&env, false),
            Some(
                Path::new("fakehome")
                    .join(".config")
                    .join("gcloud")
                    .join(ADC_FILE)
            )
        );
        // Windows without APPDATA: %SystemDrive%\gcloud.
        let no_appdata = MapEnv::empty()
            .with_home("fakehome")
            .with_var("SystemDrive", "D:");
        assert_eq!(
            adc_file(&no_appdata, true),
            Some(PathBuf::from("D:\\gcloud").join(ADC_FILE))
        );
        // Nothing known: nowhere (the environment of verification runs).
        assert_eq!(adc_file(&MapEnv::empty(), true), None);
        assert_eq!(adc_file(&MapEnv::empty(), false), None);
        // The sign-in step reads the file of this system's branch.
        let windows_file = Path::new("appdata").join("gcloud").join(ADC_FILE);
        let other_file = Path::new("fakehome")
            .join(".config")
            .join("gcloud")
            .join(ADC_FILE);
        let env = env
            .with_file(&windows_file, &user_file("refresh-windows", None))
            .with_file(&other_file, &user_file("refresh-elsewhere", None));
        let w = World::new();
        let t = Script::default().answer(200, &token_answer("t", "3600"));
        token(&preset("vertex-claude"), None, &w.ctx(&env, &t, NOW)).unwrap();
        let sent = form_fields(&t.seen()[0].body);
        let want = if cfg!(windows) {
            "refresh-windows"
        } else {
            "refresh-elsewhere"
        };
        assert!(
            sent.contains(&("refresh_token".to_owned(), want.to_owned())),
            "{sent:?}"
        );
    }

    #[test]
    fn adc_env_variable_wins() {
        let named = Path::new("fakehome").join("named.json");
        let env = MapEnv::empty()
            .with_home("fakehome")
            .with_var("APPDATA", "appdata")
            .with_var("CLOUDSDK_CONFIG", &gcloud_dir().display().to_string())
            .with_var(
                "GOOGLE_APPLICATION_CREDENTIALS",
                &named.display().to_string(),
            )
            .with_file(
                gcloud_dir().join(ADC_FILE),
                &user_file("refresh-gcloud", None),
            )
            .with_file(&named, &user_file("refresh-named", None));
        for windows in [true, false] {
            assert_eq!(adc_file(&env, windows), Some(named.clone()));
        }
        let w = World::new();
        let t = Script::default().answer(200, &token_answer("t", "3600"));
        let p = preset("vertex-claude");
        token(&p, None, &w.ctx(&env, &t, NOW)).unwrap();
        assert!(
            form_fields(&t.seen()[0].body)
                .contains(&("refresh_token".to_owned(), "refresh-named".to_owned()))
        );
        // The provider's own file wins over the variable.
        let own = Path::new("fakehome").join("own.json");
        let env = env.with_file(&own, &user_file("refresh-own", None));
        let w = World::new();
        let t = Script::default().answer(200, &token_answer("t", "3600"));
        let own_text = own.display().to_string();
        token(&p, Some(&own_text), &w.ctx(&env, &t, NOW)).unwrap();
        assert!(
            form_fields(&t.seen()[0].body)
                .contains(&("refresh_token".to_owned(), "refresh-own".to_owned()))
        );
        // A variable naming a missing file says so (and the gcloud file is
        // not read in its place).
        let env = MapEnv::empty()
            .with_var("GOOGLE_APPLICATION_CREDENTIALS", "nowhere.json")
            .with_var("CLOUDSDK_CONFIG", &gcloud_dir().display().to_string())
            .with_file(
                gcloud_dir().join(ADC_FILE),
                &user_file("refresh-gcloud", None),
            );
        let t = Script::default();
        let e = token(&p, None, &w.ctx(&env, &t, NOW)).unwrap_err();
        assert_eq!(
            e,
            SignInError::Missing(
                "GOOGLE_APPLICATION_CREDENTIALS names nowhere.json, which was not found or cannot \
                 be read"
                    .to_owned()
            )
        );
        let e = token(&p, Some("gone.json"), &w.ctx(&env, &t, NOW)).unwrap_err();
        assert!(
            matches!(&e, SignInError::Missing(m) if m.contains("gone.json set for vertex-claude")),
            "{e:?}"
        );
        assert!(t.seen().is_empty());
    }

    #[test]
    fn cloudsdk_config_moves_the_folder() {
        let env = MapEnv::empty()
            .with_home("fakehome")
            .with_var("APPDATA", "appdata")
            .with_var("CLOUDSDK_CONFIG", "elsewhere");
        for windows in [true, false] {
            assert_eq!(
                adc_file(&env, windows),
                Some(Path::new("elsewhere").join(ADC_FILE))
            );
        }
        // Without the file there: the gcloud sign-in is missing, with the fix.
        let w = World::new();
        let t = Script::default();
        let e = token(&preset("vertex-claude"), None, &w.ctx(&env, &t, NOW)).unwrap_err();
        let shown = Path::new("elsewhere").join(ADC_FILE).display().to_string();
        assert_eq!(
            e,
            SignInError::Missing(format!(
                "no Google sign-in was found on this computer ({shown} is missing). Run `gcloud \
                 auth application-default login`, then try again"
            ))
        );
        // Verification runs: nothing known, nothing read, nothing sent.
        let e = token(
            &preset("vertex-claude"),
            None,
            &w.ctx(&MapEnv::empty(), &t, NOW),
        )
        .unwrap_err();
        assert!(
            matches!(&e, SignInError::Missing(m) if m.starts_with("no Google sign-in was found for vertex-claude")
                && m.contains("gcloud auth application-default login")),
            "{e:?}"
        );
        assert!(t.seen().is_empty());
    }

    #[test]
    fn authorized_user_refresh_form_body() {
        let w = World::new();
        let env = env_with(&user_file("1//0refresh+token=", None));
        let t = Script::default().answer(200, &token_answer("ya29.fresh", "3599"));
        let p = preset("vertex-claude");
        let r = signed_request(&p, &w.ctx(&env, &t, NOW)).unwrap();
        let seen = t.seen();
        assert_eq!(seen.len(), 1, "only the token request is sent here");
        let call = &seen[0];
        assert_eq!(call.method, "POST");
        assert_eq!(call.url, "https://oauth2.googleapis.com/token");
        // A form, with nothing else: no sign-in header of its own.
        assert_eq!(
            call.headers,
            vec![("Content-Type".to_owned(), FORM.to_owned())]
        );
        // The fields in Google's order, encoded as a form.
        assert_eq!(
            std::str::from_utf8(&call.body).unwrap(),
            "client_id=client-1.apps.example&client_secret=planted-client-secret&\
             refresh_token=1%2F%2F0refresh%2Btoken%3D&grant_type=refresh_token"
        );
        assert_eq!(
            form_fields(&call.body),
            vec![
                ("client_id".to_owned(), "client-1.apps.example".to_owned()),
                (
                    "client_secret".to_owned(),
                    "planted-client-secret".to_owned()
                ),
                ("refresh_token".to_owned(), "1//0refresh+token=".to_owned()),
                ("grant_type".to_owned(), "refresh_token".to_owned()),
            ]
        );
        // The model request carries the access token as Bearer.
        assert_eq!(r.sent("authorization"), Some("Bearer ya29.fresh"));
        assert_eq!(r.sent(QUOTA_HEADER), None);
        // The redacted form for logs hides every secret of the call.
        let shown = String::from_utf8(call.redacted().body).unwrap();
        for secret in ["planted-client-secret", "0refresh"] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }

    #[test]
    fn adc_token_cached_until_expiry() {
        let w = World::new();
        let env = env_with(&user_file("r1", None));
        let t = Script::default()
            .answer(200, &token_answer("tok-1", "3600"))
            .answer(200, &token_answer("tok-2", "3600"))
            .answer(200, &token_answer("tok-3", "3600"));
        let p = preset("vertex-claude");
        let ask = |now: u64| token(&p, None, &w.ctx(&env, &t, now)).unwrap().0;
        assert_eq!(ask(NOW), "tok-1");
        assert_eq!(ask(NOW + 60), "tok-1", "kept while fresh");
        assert_eq!(t.token_calls(), 1);
        // Six minutes before it runs out: still kept.
        assert_eq!(ask(NOW + 3600 - 6 * 60), "tok-1");
        assert_eq!(t.token_calls(), 1);
        // Inside the five-minute margin: a new one.
        assert_eq!(ask(NOW + 3600 - 5 * 60), "tok-2");
        assert_eq!(t.token_calls(), 2);
        // A new sign-in (a new refresh token) is not answered with the token
        // of the one before.
        let env2 = env_with(&user_file("r2", None));
        assert_eq!(
            token(&p, None, &w.ctx(&env2, &t, NOW + 3600 - 5 * 60))
                .unwrap()
                .0,
            "tok-3"
        );
        assert_eq!(t.token_calls(), 3);

        // Through turns: the second turn sends no token request.
        let now = crate::usage::now();
        let helpers = Helpers::default();
        let store = MemoryStore::default();
        let t = Script::default()
            .answer(200, &token_answer("tok-turn", "3600"))
            .answer(200, HI)
            .answer(200, HI);
        let c = Client {
            transport: &t,
            secrets: &store,
            helpers: &helpers,
            env: &env,
        };
        let msgs = [Message::user("hi")];
        for _ in 0..2 {
            let turn = c
                .turn(&p, &chat(&p, &msgs), &AtomicBool::new(false), &mut |_| {})
                .unwrap();
            assert_eq!(turn.message.text(), "Hi");
        }
        let seen = t.seen();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].url, TOKEN_URL);
        for r in &seen[1..] {
            assert!(r.url.ends_with(":streamRawPredict"), "{}", r.url);
            assert_eq!(r.sent("authorization"), Some("Bearer tok-turn"));
        }
        // `Client::turn` reads the clock itself, so the kept token runs out
        // an hour after that reading, not after `now`: read it back rather
        // than assume the two readings fall in the same second.
        let later = crate::usage::now();
        let key = cache_key(
            &p,
            &match parse_file(&user_file("r1", None)).unwrap() {
                FileKind::User(u) => u,
                FileKind::Other(_) => panic!("a user file"),
            },
        );
        let expires_at = helpers
            .creds
            .get_fresh(&key, now, 0)
            .and_then(|c| c.expires_at)
            .unwrap();
        assert!(
            (now + 3600..=later + 3600).contains(&expires_at),
            "{now} {expires_at} {later}"
        );
        // One second before the margin of that token it is still kept; inside
        // the margin the next request asks again.
        let t2 = Script::default().answer(200, &token_answer("tok-later", "3600"));
        let w2 = World {
            helpers,
            ..World::new()
        };
        let edge = expires_at - REFRESH_MARGIN_S;
        let (tok, _) = token(&p, None, &w2.ctx(&env, &t2, edge - 1)).unwrap();
        assert_eq!(tok, "tok-turn");
        assert_eq!(t2.token_calls(), 0);
        let (tok, _) = token(&p, None, &w2.ctx(&env, &t2, edge)).unwrap();
        assert_eq!(tok, "tok-later");
        assert_eq!(t2.token_calls(), 1);
    }

    #[test]
    fn quota_project_header() {
        let w = World::new();
        let env = env_with(&user_file("r1", Some("billing-project-1")));
        let t = Script::default().answer(200, &token_answer("tok", "3600"));
        let p = preset("vertex-gemini");
        let r = signed_request(&p, &w.ctx(&env, &t, NOW)).unwrap();
        assert_eq!(r.sent(QUOTA_HEADER), Some("billing-project-1"));
        assert_eq!(r.sent("authorization"), Some("Bearer tok"));
        // From the cache too.
        let r = signed_request(&p, &w.ctx(&env, &t, NOW + 60)).unwrap();
        assert_eq!(r.sent(QUOTA_HEADER), Some("billing-project-1"));
        assert_eq!(t.token_calls(), 1);
        // A header the user set on the provider stays the only one.
        let mut own = p.clone();
        own.headers = vec![("X-Goog-User-Project".to_owned(), "mine".to_owned())];
        let r = signed_request(&own, &w.ctx(&env, &t, NOW + 60)).unwrap();
        let values: Vec<&str> = r
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(QUOTA_HEADER))
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(values, ["mine"]);
        // No quota project in the file: no header.
        let w = World::new();
        let env = env_with(&user_file("r1", None));
        let t = Script::default().answer(200, &token_answer("tok", "3600"));
        let r = signed_request(&p, &w.ctx(&env, &t, NOW)).unwrap();
        assert_eq!(r.sent(QUOTA_HEADER), None);
        // One that could break the request's head is refused.
        let env = env_with(&user_file("r1", Some("p1\r\nX-Evil: 1")));
        let e = signed_request(&p, &w.ctx(&env, &t, NOW)).unwrap_err();
        assert!(
            matches!(&e, SignInError::Failed(m) if m.contains("quota_project_id that is not a project id")),
            "{e:?}"
        );
    }

    #[test]
    fn expires_in_as_string() {
        let w = World::new();
        let env = env_with(&user_file("r1", None));
        let t = Script::default().answer(200, &token_answer("tok", r#""3920""#));
        let p = preset("vertex-claude");
        token(&p, None, &w.ctx(&env, &t, NOW)).unwrap();
        let key = cache_key(
            &p,
            &match parse_file(&user_file("r1", None)).unwrap() {
                FileKind::User(u) => u,
                FileKind::Other(_) => panic!("a user file"),
            },
        );
        let kept = w.helpers.creds.get_fresh(&key, NOW, 0).unwrap();
        assert_eq!(kept.expires_at, Some(NOW + 3920));
        assert!(kept.from_cache_source);
        // As a number the same.
        let w = World::new();
        let t = Script::default().answer(200, &token_answer("tok", "3920"));
        token(&p, None, &w.ctx(&env, &t, NOW)).unwrap();
        assert_eq!(
            w.helpers.creds.get_fresh(&key, NOW, 0).unwrap().expires_at,
            Some(NOW + 3920)
        );
        // Missing or unreadable: five minutes, so the next request asks
        // again.
        for answer in [
            r#"{"access_token":"tok","token_type":"Bearer"}"#,
            r#"{"access_token":"tok","expires_in":"soon","token_type":"Bearer"}"#,
        ] {
            let w = World::new();
            let t = Script::default().answer(200, answer).answer(200, answer);
            token(&p, None, &w.ctx(&env, &t, NOW)).unwrap();
            assert_eq!(
                w.helpers.creds.get_fresh(&key, NOW, 0).unwrap().expires_at,
                Some(NOW + 300)
            );
            token(&p, None, &w.ctx(&env, &t, NOW)).unwrap();
            assert_eq!(t.token_calls(), 2, "{answer}");
        }
    }

    #[test]
    fn invalid_grant_says_gcloud_login() {
        let w = World::new();
        let env = env_with(&user_file("planted-refresh", None));
        let t = Script::default().answer(
            400,
            r#"{"error":"invalid_grant","error_description":"Token has been expired or revoked."}"#,
        );
        let p = preset("vertex-claude");
        let e = signed_request(&p, &w.ctx(&env, &t, NOW)).unwrap_err();
        assert_eq!(
            e,
            SignInError::Expired {
                what: "Google sign-in has expired".to_owned(),
                fix: "Run `gcloud auth application-default login`, then try again".to_owned(),
            }
        );
        assert_eq!(
            e.to_string(),
            "Google sign-in has expired. Run `gcloud auth application-default login`, then try \
             again."
        );
        assert!(
            !crate::auth::forget(&p, &w.ctx(&env, &t, NOW)),
            "nothing was kept"
        );
        // Other failures say what they are and never quote a secret or the
        // answer.
        for (status, body, word) in [
            (
                401,
                r#"{"error":"invalid_client","error_description":"planted-echo"}"#,
                "invalid_client",
            ),
            (500, "<html>planted-echo</html>", "HTTP 500"),
            (
                503,
                r#"{"error":"temporarily_unavailable"}"#,
                "HTTP 503, temporarily_unavailable",
            ),
            (
                200,
                r#"{"expires_in":3600,"planted":"planted-echo"}"#,
                "answered without an access token",
            ),
            (
                200,
                r#"{"access_token":"planted-token","token_type":"MAC"}"#,
                "not a Bearer token",
            ),
            (
                200,
                r#"{"access_token":"a planted token","token_type":"Bearer"}"#,
                "not a single word",
            ),
        ] {
            let w = World::new();
            let t = Script::default().answer(status, body);
            let e = signed_request(&p, &w.ctx(&env, &t, NOW)).unwrap_err();
            let text = e.to_string();
            assert!(
                matches!(e, SignInError::Failed(_)) && text.contains(word),
                "{status}: {text}"
            );
            for secret in ["planted", "client-secret"] {
                assert!(!text.contains(secret), "{text}");
            }
        }
        // Unreachable, and stopped.
        let w = World::new();
        let t = Script::default().no_answer();
        let e = signed_request(&p, &w.ctx(&env, &t, NOW)).unwrap_err();
        assert_eq!(
            e,
            SignInError::Failed(
                "Google's sign-in service could not be reached: the connection was reset. Check \
                 the connection, then try again"
                    .to_owned()
            )
        );
        w.stop.store(true, Ordering::Relaxed);
        let e = signed_request(&p, &w.ctx(&env, &Script::default(), NOW)).unwrap_err();
        assert_eq!(
            e,
            SignInError::Failed("signing in to Google was stopped".to_owned())
        );
    }

    #[test]
    fn service_account_file_points_to_the_helper() {
        let p = preset("vertex-claude");
        for (text, kind) in [
            (
                r#"{"type":"service_account","private_key":"planted-key","client_email":"a@b"}"#,
                "of type service_account",
            ),
            (
                r#"{"type":"external_account","audience":"x"}"#,
                "of type external_account",
            ),
            (
                r#"{"type":"impersonated_service_account"}"#,
                "of type impersonated_service_account",
            ),
            (r#"{"refresh_token":"planted-refresh"}"#, "of no type"),
        ] {
            let w = World::new();
            let env = env_with(text);
            let t = Script::default();
            let e = signed_request(&p, &w.ctx(&env, &t, NOW)).unwrap_err();
            let shown = gcloud_dir().join(ADC_FILE).display().to_string();
            assert_eq!(
                e,
                SignInError::Missing(format!(
                    "the Google credentials file {shown} is {kind}, which needs Google's own \
                     libraries; use the token command `gcloud auth application-default \
                     print-access-token` instead"
                ))
            );
            assert!(t.seen().is_empty(), "nothing is sent for {kind}");
        }
        // A file that is not what gcloud writes: said without quoting it.
        for (text, why) in [
            ("{\"planted\": ", "is not JSON"),
            ("[\"planted\"]", "is not a JSON object"),
            (
                r#"{"type":"authorized_user","client_id":"c","refresh_token":"planted"}"#,
                "lacks client_secret",
            ),
            (
                r#"{"type":"authorized_user"}"#,
                "lacks refresh_token, client_id, client_secret",
            ),
        ] {
            let w = World::new();
            let env = env_with(text);
            let e = signed_request(&p, &w.ctx(&env, &Script::default(), NOW)).unwrap_err();
            let m = e.to_string();
            assert!(
                matches!(e, SignInError::Failed(_)) && m.contains(why),
                "{why}: {m}"
            );
            assert!(m.contains("gcloud auth application-default login"), "{m}");
            assert!(!m.contains("planted"), "{m}");
        }
        // A byte-order mark before the JSON is read past.
        let w = World::new();
        let env = env_with(&format!("\u{feff}{}", user_file("r1", None)));
        let t = Script::default().answer(200, &token_answer("tok", "3600"));
        assert!(signed_request(&p, &w.ctx(&env, &t, NOW)).is_ok());
        // The gcloud file is only read, never written.
        assert_eq!(
            env.written(&gcloud_dir().join(ADC_FILE)),
            Some(format!("\u{feff}{}", user_file("r1", None)))
        );
    }

    #[test]
    fn vertex_claude_url_and_body() {
        let p = preset("vertex-claude");
        assert_eq!(p.kind, Kind::Anthropic);
        assert_eq!(p.route, Route::VertexRawPredict);
        assert_eq!(p.auth, Auth::GoogleAdc { file: None });
        assert_eq!(
            vertex_claude_base_url("my-project", "global").unwrap(),
            p.base_url,
            "the preset's example address is the one the builder makes"
        );
        for (location, base) in [
            (
                "global",
                "https://aiplatform.googleapis.com/v1/projects/p1/locations/global/publishers/anthropic",
            ),
            (
                "us",
                "https://aiplatform.us.rep.googleapis.com/v1/projects/p1/locations/us/publishers/anthropic",
            ),
            (
                "europe-west1",
                "https://europe-west1-aiplatform.googleapis.com/v1/projects/p1/locations/europe-west1/publishers/anthropic",
            ),
        ] {
            let mut p = p.clone();
            p.base_url = vertex_claude_base_url(" p1 ", location).unwrap();
            assert_eq!(p.base_url, base);
            let w = World::new();
            let env = env_with(&user_file("r1", None));
            let t = Script::default().answer(200, &token_answer("ya29.v", "3600"));
            let r = signed_request(&p, &w.ctx(&env, &t, NOW)).unwrap();
            assert_eq!(r.method, "POST");
            assert_eq!(
                r.url,
                format!("{base}/models/claude-opus-5-5:streamRawPredict")
            );
            assert_eq!(r.sent("authorization"), Some("Bearer ya29.v"));
            assert_eq!(r.sent("anthropic-version"), None);
            assert_eq!(r.sent("anthropic-beta"), None);
            assert_eq!(r.sent("x-api-key"), None);
            let body: Value = serde_json::from_slice(&r.body).unwrap();
            assert!(body.get("model").is_none(), "{body}");
            assert_eq!(body["anthropic_version"], "2026-10-21");
            assert!(body.get("fallbacks").is_none(), "{body}");
            assert_eq!(body["stream"], true);
            assert_eq!(crate::providers::framing(&p), Framing::Sse);
        }
        assert_eq!(vertex_host("eu"), "aiplatform.eu.rep.googleapis.com");
        // Names that would change the host or the path are refused.
        for (project, location) in [
            ("My Project", "global"),
            ("p1/evil", "global"),
            ("", "global"),
            ("p1", "evil.example.com/x"),
            ("p1", "US"),
            ("p1", ""),
        ] {
            assert!(
                vertex_claude_base_url(project, location).is_err(),
                "{project:?} {location:?}"
            );
            assert!(vertex_gemini_base_url(project, location).is_err());
        }
        assert!(
            vertex_claude_base_url("p1", "US")
                .unwrap_err()
                .contains("Google Cloud location \"US\"")
        );
    }

    #[test]
    fn vertex_gemini_url_reuses_gemini_request() {
        let p = preset("vertex-gemini");
        assert_eq!(p.kind, Kind::Gemini);
        assert_eq!(p.route, Route::Standard);
        assert_eq!(p.auth, Auth::GoogleAdc { file: None });
        assert_eq!(
            vertex_gemini_base_url("my-project", "global").unwrap(),
            p.base_url
        );
        let mut p = p;
        p.base_url = vertex_gemini_base_url("p1", "us").unwrap();
        let w = World::new();
        let env = env_with(&user_file("r1", None));
        let t = Script::default().answer(200, &token_answer("ya29.g", "3600"));
        let r = signed_request(&p, &w.ctx(&env, &t, NOW)).unwrap();
        assert_eq!(
            r.url,
            format!(
                "https://aiplatform.us.rep.googleapis.com/v1/projects/p1/locations/us/publishers/google/models/{}:streamGenerateContent?alt=sse",
                p.model
            )
        );
        // The body is the Gemini API preset's, word for word.
        let mut api = preset("gemini");
        api.model.clone_from(&p.model);
        let msgs = [Message::user("hi")];
        let plain = crate::providers::request(&api, &chat(&api, &msgs));
        assert_eq!(r.body, plain.body);
        assert_eq!(
            plain.url.rsplit_once("/models/").unwrap().1,
            r.url.rsplit_once("/models/").unwrap().1
        );
        // Signed in with the Google token, not an API key.
        assert_eq!(r.sent("authorization"), Some("Bearer ya29.g"));
        assert_eq!(r.sent("x-goog-api-key"), None);
        assert_eq!(crate::providers::framing(&p), Framing::Sse);
    }

    #[test]
    fn adc_sign_in_round_trips_in_settings() {
        let mut p = preset("vertex-claude");
        let v = p.to_json();
        assert_eq!(v["auth"], serde_json::json!({"type": "adc", "file": null}));
        assert_eq!(Provider::from_json(&v).unwrap(), p);
        p.auth = Auth::GoogleAdc {
            file: Some("creds.json".to_owned()),
        };
        let v = p.to_json();
        assert_eq!(v["auth"]["file"], "creds.json");
        assert_eq!(Provider::from_json(&v).unwrap(), p);
        // An empty file name is no file.
        let mut blank = v.clone();
        blank["auth"]["file"] = "  ".into();
        assert_eq!(
            Provider::from_json(&blank).unwrap().auth,
            Auth::GoogleAdc { file: None }
        );
        // No secret is written to the settings.
        assert!(!v.to_string().contains("token"));
    }

    #[test]
    fn a_refused_google_token_is_renewed_once() {
        let now = crate::usage::now();
        let env = env_with(&user_file("r1", None));
        let helpers = Helpers::default();
        let p = preset("vertex-claude");
        // A token kept from before, which the provider refuses.
        let u = match parse_file(&user_file("r1", None)).unwrap() {
            FileKind::User(u) => u,
            FileKind::Other(_) => panic!("a user file"),
        };
        helpers.creds.put(
            &cache_key(&p, &u),
            Cached {
                value: Cred::Token("stale".to_owned()),
                expires_at: Some(now + 3600),
                from_cache_source: true,
            },
        );
        let t = Script::default()
            .answer(401, r#"{"error":{"code":401,"message":"planted"}}"#)
            .answer(200, &token_answer("fresh", "3600"))
            .answer(200, HI);
        let store = MemoryStore::default();
        let c = Client {
            transport: &t,
            secrets: &store,
            helpers: &helpers,
            env: &env,
        };
        let msgs = [Message::user("hi")];
        let turn = c
            .turn(&p, &chat(&p, &msgs), &AtomicBool::new(false), &mut |_| {})
            .unwrap();
        assert_eq!(turn.message.text(), "Hi");
        let seen = t.seen();
        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].sent("authorization"), Some("Bearer stale"));
        assert_eq!(seen[1].url, TOKEN_URL);
        assert_eq!(seen[2].sent("authorization"), Some("Bearer fresh"));
        // Stop pressed while the token is asked for ends the turn as
        // stopped, not as a sign-in failure.
        let stop = AtomicBool::new(true);
        let fresh = Helpers::default();
        let c = Client {
            transport: &t,
            secrets: &store,
            helpers: &fresh,
            env: &env,
        };
        let e = c
            .turn(&p, &chat(&p, &msgs), &stop, &mut |_| {})
            .unwrap_err();
        assert!(matches!(e, TurnError::Cancelled), "{e:?}");
    }

    #[test]
    fn debug_texts_hide_the_secrets() {
        let FileKind::User(u) = parse_file(&user_file("planted-refresh", Some("q1"))).unwrap()
        else {
            panic!("a user file")
        };
        let text = format!("{u:?}");
        for secret in ["planted-refresh", "planted-client-secret"] {
            assert!(!text.contains(secret), "{text}");
        }
        assert!(text.contains("q1"));
        let key = cache_key(&preset("vertex-claude"), &u);
        assert!(!key.contains("planted"), "{key}");
        assert!(key.starts_with("google-adc:vertex-claude:"));
    }
}
