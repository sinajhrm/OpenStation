//! IAM Identity Center (single sign-on) for AWS profiles (brief
//! `docs/plan/m8-s3-clouds.md` §5): the AWS tools' token cache file, its
//! refresh and write-back, and the role credentials from the sign-in
//! portal. For the full story: docs/decisions.md, package M8-3b-5b.
//!
//! Sources of the facts:
//! - the settings `sso_session`, `sso_account_id`, `sso_role_name`, the
//!   `[sso-session name]` section with `sso_region` and `sso_start_url`, the
//!   legacy form with all four in the profile, the cache folder
//!   `~/.aws/sso/cache` "with a file name based on the session name" (on
//!   the `sso_start_url` for the legacy form, whose session "cannot be
//!   refreshed automatically"): AWS SDKs and Tools Reference Guide, "IAM
//!   Identity Center credential provider";
//! - the file name, the lowercase hex SHA-1 of that name plus `.json`, and
//!   the fields of the file (`accessToken`, `expiresAt`, `refreshToken`,
//!   `clientId`, `clientSecret`, `registrationExpiresAt`, `region`,
//!   `startUrl`; names read whatever their case): AWS SDK for Rust,
//!   `aws-config` `src/sso/cache.rs`;
//! - the refresh: botocore `tokens.py` `SSOTokenProvider` (a 15-minute
//!   window, the four refresh fields and a registration that has not run
//!   out, the fields written back, `expiresAt` as `%Y-%m-%dT%H:%M:%SZ`, and
//!   "The cached token may still be valid even if refresh fails"), through
//!   the IAM Identity Center OIDC API `CreateToken`
//!   (`POST https://oidc.<region>.amazonaws.com/token`, a JSON body);
//! - the replacement of the file: botocore `utils.py` `JSONFileCache` (see
//!   [`super::super::Env::write_atomic`]);
//! - the role credentials: IAM Identity Center Portal API
//!   `GetRoleCredentials` (`GET https://portal.sso.<region>.amazonaws.com/federation/credentials`
//!   with `account_id` and `role_name`, the header
//!   `x-amz-sso_bearer_token`, `expiration` in milliseconds, 401 for an
//!   invalid token); botocore's `UnauthorizedSSOTokenError` for the words
//!   of the expired sign-in.
//!
//! The cache file belongs to the AWS tools. Its content never reaches an
//! error message, a log or a `Debug` text; it is written only after a
//! successful refresh, with the fields botocore writes, replaced at once.

use super::super::sigv4::{AwsCredentials, uri_encode};
use super::super::{AuthCtx, Cached, Cred, SignInError, token_request};
use super::{Files, Profile, keep};
use crate::crypto;
use crate::http::{self, HttpError};
use crate::providers::{AwsSource, Provider};
use crate::timefmt;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// The access token is refreshed when less than this is left (seconds).
// ASSUMPTION: botocore's window (`_REFRESH_WINDOW = 15 * 60`); AWS states no
// rule for other programs (brief A-c7).
const REFRESH_WINDOW_S: u64 = 15 * 60;

/// A refreshed token is written back into the AWS tools' cache file, as the
/// AWS CLI and botocore do, so the CLI goes on with the new token (and a
/// new refresh token, where the service gave one).
///
/// `false` is the brief's fallback (its Question 1, still open with the
/// user): the refreshed token is kept in memory only. The fallback is
/// built and tested either way; docs/decisions.md, package M8-3b-5b.
const WRITE_BACK: bool = true;

/// A profile's IAM Identity Center settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Settings {
    /// The profile's name (for messages).
    profile: String,
    /// The `[sso-session name]` it uses; `None`: the legacy form.
    session: Option<String>,
    /// `sso_start_url`.
    start_url: String,
    /// `sso_region`.
    region: String,
    /// `sso_account_id`.
    account_id: String,
    /// `sso_role_name`.
    role_name: String,
}

impl Settings {
    /// Read the settings of profile `name`: through the `[sso-session]`
    /// section `session` names, or (`None`) the legacy form with every
    /// setting in the profile.
    ///
    /// # Errors
    /// The section or a setting is missing, or `sso_region` is not a
    /// region name (it becomes part of a host name).
    pub(super) fn read(
        name: &str,
        profile: &Profile,
        files: &Files,
        session: Option<&str>,
    ) -> Result<Self, SignInError> {
        let (start_url, region, place) = match session {
            Some(s) => {
                let section = files.sso_session(s).ok_or_else(|| {
                    SignInError::Failed(format!(
                        "AWS profile {name} signs in with the sso-session {s}, but the AWS \
                         config file has no [sso-session {s}] section. Add it to the file"
                    ))
                })?;
                (
                    section.get("sso_start_url"),
                    section.get("sso_region"),
                    format!(" (in [sso-session {s}])"),
                )
            }
            None => (
                profile.get("sso_start_url"),
                profile.get("sso_region"),
                String::new(),
            ),
        };
        let account_id = profile.get("sso_account_id");
        let role_name = profile.get("sso_role_name");
        let mut missing = Vec::new();
        if start_url.is_none() {
            missing.push(format!("sso_start_url{place}"));
        }
        if region.is_none() {
            missing.push(format!("sso_region{place}"));
        }
        if account_id.is_none() {
            missing.push("sso_account_id".to_owned());
        }
        if role_name.is_none() {
            missing.push("sso_role_name".to_owned());
        }
        let (Some(start_url), Some(region), Some(account_id), Some(role_name)) =
            (start_url, region, account_id, role_name)
        else {
            return Err(SignInError::Failed(format!(
                "AWS profile {name} signs in with IAM Identity Center but lacks {}. Add {} to \
                 the AWS config file",
                missing.join(", "),
                if missing.len() == 1 { "it" } else { "them" }
            )));
        };
        let is_region = !region.is_empty()
            && region
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if !is_region {
            return Err(SignInError::Failed(format!(
                "the sso_region of AWS profile {name} is not an AWS region name (us-east-1 say). \
                 Correct it in the AWS config file"
            )));
        }
        Ok(Self {
            profile: name.to_owned(),
            session: session.map(str::to_owned),
            start_url,
            region,
            account_id,
            role_name,
        })
    }

    /// What the cache file's name is made from: the session name, or the
    /// start URL in the legacy form.
    fn cache_key(&self) -> &str {
        self.session.as_deref().unwrap_or(&self.start_url)
    }

    /// The sign-in ran out; only `aws sso login` renews it.
    fn expired(&self) -> SignInError {
        let p = &self.profile;
        SignInError::Expired {
            what: format!("The AWS sign-in (IAM Identity Center) for profile {p} has expired"),
            fix: format!("Run `aws sso login --profile {p}`, then try again"),
        }
    }
}

/// The token cache file of a sign-in: `<home>/.aws/sso/cache/<hex SHA-1 of
/// key>.json`, `key` being the session name (or the legacy start URL).
fn cache_file(home: &Path, key: &str) -> PathBuf {
    home.join(".aws").join("sso").join("cache").join(format!(
        "{}.json",
        crypto::hex(&crypto::sha1(key.as_bytes()))
    ))
}

/// The name a refreshed token is kept under in memory when it is not in
/// the file (not written back, or the write failed).
fn memory_key(file: &Path) -> String {
    format!("aws-sso-token:{}", file.display())
}

/// The fields of a cache file OpenStation uses.
#[derive(Clone, PartialEq, Eq)]
struct Token {
    access_token: String,
    /// `expiresAt` (seconds since 1970).
    expires_at: u64,
    refresh_token: Option<String>,
    client_id: Option<String>,
    client_secret: Option<String>,
    /// `registrationExpiresAt` as written: kept as it is when written back.
    registration_expires_at: Option<String>,
}

impl std::fmt::Debug for Token {
    /// Only when it runs out and which refresh fields are there.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Token")
            .field("expires_at", &self.expires_at)
            .field("refresh_token", &self.refresh_token.is_some())
            .field("client", &self.client_id.is_some())
            .field("registration_expires_at", &self.registration_expires_at)
            .finish_non_exhaustive()
    }
}

impl Token {
    /// The token of a cache file's text; `None` when it is not a JSON
    /// object with an `accessToken` and an RFC 3339 `expiresAt`.
    fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let v: Value = serde_json::from_str(text).ok()?;
        let object = v.as_object()?;
        let field = |name: &str| {
            object
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .and_then(|(_, v)| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        };
        Some(Self {
            access_token: field("accessToken")?,
            expires_at: timefmt::parse_rfc3339(&field("expiresAt")?)?,
            refresh_token: field("refreshToken"),
            client_id: field("clientId"),
            client_secret: field("clientSecret"),
            registration_expires_at: field("registrationExpiresAt"),
        })
    }

    /// Register its secrets (the access and refresh tokens, the client
    /// secret) with the [`crate::secrets::Redactor`] before any is sent.
    fn register(&self) {
        use crate::secrets::Redactor;
        Redactor::register(&self.access_token);
        for s in [&self.refresh_token, &self.client_secret]
            .into_iter()
            .flatten()
        {
            Redactor::register(s);
        }
    }

    /// It can be refreshed at `now`: the four refresh fields are there and
    /// the registration has not run out.
    fn refreshable(&self, now: u64) -> bool {
        self.refresh_token.is_some()
            && self.client_id.is_some()
            && self.client_secret.is_some()
            && self
                .registration_expires_at
                .as_deref()
                .and_then(timefmt::parse_rfc3339)
                .is_some_and(|at| at > now)
    }

    /// The text of the cache file for this token: the fields botocore
    /// writes after a refresh (`startUrl` and `region` from the settings,
    /// `accessToken`, `expiresAt`, `clientId`, `clientSecret`,
    /// `registrationExpiresAt`, `refreshToken`) and nothing else.
    fn file_text(&self, s: &Settings) -> String {
        let mut m = Map::new();
        let mut put = |k: &str, v: &str| {
            m.insert(k.to_owned(), Value::String(v.to_owned()));
        };
        put("startUrl", &s.start_url);
        put("region", &s.region);
        put("accessToken", &self.access_token);
        put("expiresAt", &timefmt::format_rfc3339(self.expires_at));
        for (k, v) in [
            ("clientId", &self.client_id),
            ("clientSecret", &self.client_secret),
            ("registrationExpiresAt", &self.registration_expires_at),
            ("refreshToken", &self.refresh_token),
        ] {
            if let Some(v) = v {
                put(k, v);
            }
        }
        Value::Object(m).to_string()
    }
}

/// Why no token could be had from the file or memory.
enum Absent {
    /// The home folder is not known.
    NoHome,
    /// There is no cache file.
    NoFile,
    /// The cache file is not the JSON the AWS tools write.
    Unreadable,
}

impl Absent {
    fn error(&self, s: &Settings) -> SignInError {
        let p = &s.profile;
        match self {
            Self::NoHome => SignInError::Missing(format!(
                "the home folder is not known, so the AWS sign-in (IAM Identity Center) of \
                 profile {p} cannot be found"
            )),
            Self::NoFile => SignInError::Missing(format!(
                "no AWS sign-in (IAM Identity Center) was found for profile {p} on this \
                 computer: run `aws sso login --profile {p}`, then try again"
            )),
            Self::Unreadable => SignInError::Failed(format!(
                "the AWS sign-in cache of profile {p} cannot be read: run `aws sso login \
                 --profile {p}`, then try again"
            )),
        }
    }
}

/// Signing in was stopped by the user.
fn stopped() -> SignInError {
    SignInError::Failed("signing in to AWS was stopped".to_owned())
}

/// The AWS credentials of an IAM Identity Center profile: the cached token
/// (refreshed when it runs out within 15 minutes and the session form
/// allows it), then the role credentials from the portal, which are kept
/// until shortly before they run out.
pub(super) fn credentials(
    p: &Provider,
    source: &AwsSource,
    s: &Settings,
    ctx: &AuthCtx<'_>,
) -> Result<AwsCredentials, SignInError> {
    credentials_with(p, source, s, ctx, WRITE_BACK)
}

/// [`credentials`], writing a refreshed token back into the cache file only
/// when `write_back` is set.
fn credentials_with(
    p: &Provider,
    source: &AwsSource,
    s: &Settings,
    ctx: &AuthCtx<'_>,
    write_back: bool,
) -> Result<AwsCredentials, SignInError> {
    let home = ctx.env.home().ok_or_else(|| Absent::NoHome.error(s))?;
    let file = cache_file(&home, s.cache_key());
    let mut token = current_token(&file, ctx).map_err(|a| a.error(s))?;
    // Only the session form refreshes; the legacy session "cannot be
    // refreshed automatically".
    let window_end = ctx.now.saturating_add(REFRESH_WINDOW_S);
    if s.session.is_some() && token.expires_at < window_end && token.refreshable(ctx.now) {
        match refresh(s, &token, ctx) {
            Ok(fresh) => {
                store(&file, &fresh, s, ctx, write_back);
                token = fresh;
            }
            Err(Refresh::Stopped) => return Err(stopped()),
            // The cached token may still be valid (botocore).
            Err(Refresh::Failed) => {}
        }
    }
    if token.expires_at <= ctx.now {
        return Err(s.expired());
    }
    let creds = role_credentials(s, &token, ctx)?;
    keep(p, source, &creds, ctx);
    Ok(creds)
}

/// The newest token: the cache file's, or one refreshed earlier and kept
/// in memory when it runs out later than the file's (a new `aws sso login`
/// replaces the file with a later one, which then wins).
fn current_token(file: &Path, ctx: &AuthCtx<'_>) -> Result<Token, Absent> {
    let from_file = match ctx.env.read(file) {
        None => Err(Absent::NoFile),
        Some(text) => Token::parse(&text).ok_or(Absent::Unreadable),
    };
    let from_memory = match ctx.helpers.creds.get_fresh(&memory_key(file), ctx.now, 0) {
        Some(Cached {
            value: Cred::Token(text),
            ..
        }) => Token::parse(&text),
        _ => None,
    };
    match (from_file, from_memory) {
        (Ok(f), Some(m)) if m.expires_at > f.expires_at => Ok(m),
        (Ok(f), _) => Ok(f),
        (Err(_), Some(m)) => Ok(m),
        (Err(a), None) => Err(a),
    }
}

/// Keep a refreshed token: in the cache file (`write_back`), or in memory
/// when it is not written back or the write fails. A failed write is not
/// an error: the request goes on with the new token.
fn store(file: &Path, token: &Token, s: &Settings, ctx: &AuthCtx<'_>, write_back: bool) {
    let text = token.file_text(s);
    if write_back && ctx.env.write_atomic(file, &text).is_ok() {
        ctx.helpers.creds.remove(&memory_key(file));
        return;
    }
    // Kept with no expiry of its own: its refresh token stays usable after
    // the access token runs out, and `current_token` compares `expiresAt`.
    ctx.helpers.creds.put(
        &memory_key(file),
        Cached {
            value: Cred::Token(text),
            expires_at: None,
            from_cache_source: false,
        },
    );
}

/// Why a refresh gave no token.
enum Refresh {
    /// The user stopped it.
    Stopped,
    /// No answer, an error answer, or an answer without a token.
    Failed,
}

/// Ask IAM Identity Center for a new access token with the refresh token
/// (`CreateToken`, grant `refresh_token`; not signed).
fn refresh(s: &Settings, old: &Token, ctx: &AuthCtx<'_>) -> Result<Token, Refresh> {
    old.register();
    let (Some(client_id), Some(client_secret), Some(refresh_token)) =
        (&old.client_id, &old.client_secret, &old.refresh_token)
    else {
        return Err(Refresh::Failed);
    };
    let body = serde_json::json!({
        "clientId": client_id,
        "clientSecret": client_secret,
        "grantType": "refresh_token",
        "refreshToken": refresh_token,
    });
    let req = token_request(
        "POST",
        &format!("https://oidc.{}.amazonaws.com/token", s.region),
        vec![("Content-Type".to_owned(), "application/json".to_owned())],
        body.to_string().into_bytes(),
    );
    let (head, bytes) = match http::fetch(ctx.transport, &req, ctx.cancel) {
        Ok(answer) => answer,
        Err(HttpError::Cancelled) => return Err(Refresh::Stopped),
        Err(_) => return Err(Refresh::Failed),
    };
    if !(200..300).contains(&head.status) {
        return Err(Refresh::Failed);
    }
    let v: Value = serde_json::from_slice(&bytes).map_err(|_| Refresh::Failed)?;
    let text = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
    };
    let access_token = text("accessToken").ok_or(Refresh::Failed)?;
    let expires_in = crate::oauth::token::seconds(&v, "expiresIn").ok_or(Refresh::Failed)?;
    Ok(Token {
        access_token,
        expires_at: ctx.now.saturating_add(expires_in),
        // A new refresh token replaces the old one only when the answer
        // has one (brief §5).
        refresh_token: text("refreshToken").or_else(|| old.refresh_token.clone()),
        client_id: old.client_id.clone(),
        client_secret: old.client_secret.clone(),
        registration_expires_at: old.registration_expires_at.clone(),
    })
}

/// The role credentials of the profile's account and role from the
/// sign-in portal (`GetRoleCredentials`; not signed).
fn role_credentials(
    s: &Settings,
    token: &Token,
    ctx: &AuthCtx<'_>,
) -> Result<AwsCredentials, SignInError> {
    token.register();
    let p = &s.profile;
    let url = format!(
        "https://portal.sso.{}.amazonaws.com/federation/credentials?account_id={}&role_name={}",
        s.region,
        uri_encode(s.account_id.as_bytes(), false),
        uri_encode(s.role_name.as_bytes(), false)
    );
    let req = token_request(
        "GET",
        &url,
        vec![(
            "x-amz-sso_bearer_token".to_owned(),
            token.access_token.clone(),
        )],
        Vec::new(),
    );
    let (head, body) = http::fetch(ctx.transport, &req, ctx.cancel).map_err(|e| match e {
        HttpError::Cancelled => stopped(),
        e => SignInError::Failed(format!(
            "the AWS sign-in portal could not be reached for profile {p}: {e}"
        )),
    })?;
    match head.status {
        200..=299 => parse_role_credentials(&body, ctx.now).map_err(|why| {
            SignInError::Failed(format!("the AWS sign-in portal {why} for profile {p}"))
        }),
        401 => Err(s.expired()),
        429 => Err(SignInError::Failed(format!(
            "the AWS sign-in portal is asked too often (HTTP 429) for profile {p}: try again in \
             a moment"
        ))),
        status => Err(SignInError::Failed(format!(
            "the AWS sign-in portal gave no role credentials for profile {p} (HTTP {status}): \
             check that its sso_account_id and sso_role_name name an account and a role you \
             are assigned to"
        ))),
    }
}

/// `{"roleCredentials": {"accessKeyId", "secretAccessKey", "sessionToken",
/// "expiration"}}`, `expiration` in milliseconds since 1970. The error
/// completes a sentence and never quotes the answer.
fn parse_role_credentials(body: &[u8], now: u64) -> Result<AwsCredentials, String> {
    let v: Value = serde_json::from_slice(body).map_err(|_| "answered no JSON".to_owned())?;
    let c = v
        .get("roleCredentials")
        .filter(|c| c.is_object())
        .ok_or_else(|| "answered without roleCredentials".to_owned())?;
    let text = |k: &str| {
        c.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
    };
    let access_key_id = text("accessKeyId").ok_or_else(|| "gave no accessKeyId".to_owned())?;
    let secret_access_key =
        text("secretAccessKey").ok_or_else(|| "gave no secretAccessKey".to_owned())?;
    let expires_at = match c.get("expiration") {
        None | Some(Value::Null) => None,
        Some(Value::Number(n)) => {
            let ms = n
                .as_u64()
                .or_else(|| {
                    n.as_f64()
                        .filter(|f| f.is_finite() && *f >= 0.0)
                        .map(|f| f as u64)
                })
                .ok_or_else(|| "gave an expiration that is not a time".to_owned())?;
            Some(ms / 1000)
        }
        Some(_) => return Err("gave an expiration that is not a number".to_owned()),
    };
    if expires_at.is_some_and(|at| at <= now) {
        return Err("gave credentials that have already expired".to_owned());
    }
    Ok(AwsCredentials {
        access_key_id,
        secret_access_key,
        session_token: text("sessionToken"),
        expires_at,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::super::super::{CmdOut, Env, MapEnv, SystemEnv, apply, forget};
    use super::*;
    use crate::http::{HttpHead, HttpRequest, Transport};
    use crate::providers::{Auth, presets};
    use crate::secrets::{Helpers, MemoryStore};
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// 2015-08-30T12:36:00Z.
    const NOW: u64 = 1_440_938_160;
    /// SHA-1 of `my-sso` (brief fact 43).
    const MY_SSO_FILE: &str = "0ad374308c5a4e22f723adf10145eafad7c4031c.json";
    /// SHA-1 of `https://my-sso-portal.awsapps.com/start` (brief fact 43).
    const LEGACY_FILE: &str = "c7aaaf71fcc8777ae2475525ed049d39fe16c484.json";
    const START_URL: &str = "https://my-sso-portal.awsapps.com/start";

    fn home() -> PathBuf {
        PathBuf::from("fakehome")
    }

    fn cache(name: &str) -> PathBuf {
        home().join(".aws").join("sso").join("cache").join(name)
    }

    const CONFIG: &str = "[profile dev]\nsso_session = my-sso\nsso_account_id = 111122223333\n\
         sso_role_name = Dev Ops+1\nregion = us-east-1\n\
         [sso-session my-sso]\nsso_region = us-east-1\n\
         sso_start_url = https://my-sso-portal.awsapps.com/start\n\
         sso_registration_scopes = sso:account:access\n\
         [profile old]\nsso_start_url = https://my-sso-portal.awsapps.com/start\n\
         sso_region = eu-west-1\nsso_account_id = 444455556666\nsso_role_name = Reader\n";

    /// A cache file as the AWS CLI leaves it after `aws sso login`.
    fn token_file(expires_at: u64, refreshable: bool) -> String {
        let mut v = serde_json::json!({
            "startUrl": START_URL,
            "region": "us-east-1",
            "accessToken": "old-access",
            "expiresAt": timefmt::format_rfc3339(expires_at),
        });
        if refreshable {
            v["clientId"] = "client-1".into();
            v["clientSecret"] = "client-secret-1".into();
            v["registrationExpiresAt"] = "2015-11-28T12:36:00Z".into();
            v["refreshToken"] = "old-refresh".into();
        }
        v.to_string()
    }

    fn env_with(file: &str, text: &str) -> MapEnv {
        MapEnv::empty()
            .with_home(home())
            .with_file(home().join(".aws").join("config"), CONFIG)
            .with_file(cache(file), text)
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

        /// No answer at all (the connection fails).
        fn no_answer(self) -> Self {
            self.answers.lock().unwrap().push_back(None);
            self
        }

        fn seen(&self) -> Vec<HttpRequest> {
            self.seen.lock().unwrap().clone()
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

    fn portal(access_key: &str, expiration_ms: &str) -> String {
        format!(
            r#"{{"roleCredentials":{{"accessKeyId":"{access_key}","secretAccessKey":"portal-secret",
                "sessionToken":"portal-session","expiration":{expiration_ms}}}}}"#
        )
    }

    fn portal_ok() -> String {
        portal("ASIAPORTAL", &((NOW + 3600) * 1000).to_string())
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

    fn provider(profile: &str) -> Provider {
        let mut p = presets().remove(0).provider;
        p.id = "bedrock".to_owned();
        p.auth = Auth::AwsSigV4 {
            source: AwsSource::Profile(profile.to_owned()),
            region: "us-east-1".to_owned(),
            service: "bedrock".to_owned(),
        };
        p
    }

    /// The request signed, or why not.
    fn sign(p: &Provider, cx: &AuthCtx<'_>) -> Result<HttpRequest, SignInError> {
        let mut r =
            HttpRequest::post_json("https://example.amazonaws.com/x", &serde_json::json!({}));
        apply(p, &mut r, cx)?;
        Ok(r)
    }

    fn header<'a>(r: &'a HttpRequest, name: &str) -> Option<&'a str> {
        r.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn portal_url(region: &str, account: &str, role: &str) -> String {
        format!(
            "https://portal.sso.{region}.amazonaws.com/federation/credentials?account_id={account}&role_name={role}"
        )
    }

    #[test]
    fn sso_session_cache_file_name_is_sha1_of_the_session() {
        assert_eq!(cache_file(&home(), "my-sso"), cache(MY_SSO_FILE));
        assert_eq!(
            cache_file(&home(), "corp"),
            cache("ee0bfd2552fbd840c02cc48b6e823320543c450f.json")
        );
        // The session's file is the one read (and its start URL's is not).
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &token_file(NOW + 3600, false))
            .with_file(cache(LEGACY_FILE), "not this one");
        let t = Script::default().answer(200, &portal_ok());
        let r = sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap();
        assert!(
            header(&r, "Authorization")
                .unwrap()
                .contains("Credential=ASIAPORTAL/")
        );
        assert_eq!(header(&r, "x-amz-security-token"), Some("portal-session"));
        let seen = t.seen();
        assert_eq!(seen.len(), 1, "a valid token needs no refresh");
        assert_eq!(seen[0].method, "GET");
        // The role name is encoded as AWS encodes URI parts.
        assert_eq!(
            seen[0].url,
            portal_url("us-east-1", "111122223333", "Dev%20Ops%2B1")
        );
        assert_eq!(
            seen[0].headers,
            vec![("x-amz-sso_bearer_token".to_owned(), "old-access".to_owned())]
        );
        assert!(seen[0].body.is_empty());
        // Field names are read whatever their case.
        let odd = format!(
            r#"{{"ACCESSTOKEN":"odd-access","expiresat":"{}"}}"#,
            timefmt::format_rfc3339(NOW + 3600)
        );
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &odd);
        let t = Script::default().answer(200, &portal_ok());
        sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap();
        assert_eq!(
            header(&t.seen()[0], "x-amz-sso_bearer_token"),
            Some("odd-access")
        );
    }

    #[test]
    fn legacy_sso_uses_the_start_url() {
        assert_eq!(cache_file(&home(), START_URL), cache(LEGACY_FILE));
        let w = World::new();
        // Near its end and with refresh fields: the legacy form is still
        // not refreshed.
        let env = env_with(LEGACY_FILE, &token_file(NOW + 60, true));
        let t = Script::default().answer(200, &portal_ok());
        let r = sign(&provider("old"), &w.ctx(&env, &t, NOW)).unwrap();
        assert!(
            header(&r, "Authorization")
                .unwrap()
                .contains("Credential=ASIAPORTAL/")
        );
        let seen = t.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            seen[0].url,
            portal_url("eu-west-1", "444455556666", "Reader")
        );
        assert_eq!(
            env.written(&cache(LEGACY_FILE)),
            Some(token_file(NOW + 60, true)),
            "the legacy file is never written"
        );
        // Past its end: only `aws sso login` helps.
        let w = World::new();
        let env = env_with(LEGACY_FILE, &token_file(NOW - 1, true));
        let t = Script::default();
        let e = sign(&provider("old"), &w.ctx(&env, &t, NOW)).unwrap_err();
        assert!(e.to_string().contains("aws sso login --profile old"), "{e}");
        assert!(t.seen().is_empty());
    }

    /// The refresh request a test expects, checked field by field.
    fn assert_refresh_request(r: &HttpRequest) {
        assert_eq!(r.method, "POST");
        assert_eq!(r.url, "https://oidc.us-east-1.amazonaws.com/token");
        // JSON, and not signed.
        assert_eq!(
            r.headers,
            vec![("Content-Type".to_owned(), "application/json".to_owned())]
        );
        let body: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "clientId": "client-1",
                "clientSecret": "client-secret-1",
                "grantType": "refresh_token",
                "refreshToken": "old-refresh",
            })
        );
    }

    #[test]
    fn sso_token_near_expiry_is_refreshed_and_written_back() {
        let w = World::new();
        // Ten minutes left: inside the 15-minute window.
        let env = env_with(MY_SSO_FILE, &token_file(NOW + 600, true));
        let t = Script::default()
            .answer(
                200,
                r#"{"accessToken":"new-access","expiresIn":28800,"tokenType":"Bearer",
                    "refreshToken":"new-refresh","idToken":"id"}"#,
            )
            .answer(200, &portal_ok());
        let r = sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap();
        assert!(
            header(&r, "Authorization")
                .unwrap()
                .contains("Credential=ASIAPORTAL/")
        );
        let seen = t.seen();
        assert_eq!(seen.len(), 2);
        assert_refresh_request(&seen[0]);
        // The portal is asked with the new token.
        assert_eq!(
            header(&seen[1], "x-amz-sso_bearer_token"),
            Some("new-access")
        );
        // Written back: botocore's eight fields, nothing else.
        let written: Value =
            serde_json::from_str(&env.written(&cache(MY_SSO_FILE)).unwrap()).unwrap();
        let object = written.as_object().unwrap();
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec![
                "accessToken",
                "clientId",
                "clientSecret",
                "expiresAt",
                "refreshToken",
                "region",
                "registrationExpiresAt",
                "startUrl"
            ]
        );
        assert_eq!(written["startUrl"], START_URL);
        assert_eq!(written["region"], "us-east-1");
        assert_eq!(written["accessToken"], "new-access");
        // `expiresAt` = now + expiresIn, as YYYY-MM-DDTHH:MM:SSZ.
        assert_eq!(written["expiresAt"], "2015-08-30T20:36:00Z");
        assert_eq!(written["clientId"], "client-1");
        assert_eq!(written["clientSecret"], "client-secret-1");
        assert_eq!(written["registrationExpiresAt"], "2015-11-28T12:36:00Z");
        assert_eq!(written["refreshToken"], "new-refresh");
        // Nothing is kept in memory once the file has it.
        assert!(
            w.helpers
                .creds
                .get_fresh(&memory_key(&cache(MY_SSO_FILE)), NOW, 0)
                .is_none()
        );

        // An answer without a refresh token keeps the old one.
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &token_file(NOW + 600, true));
        let t = Script::default()
            .answer(200, r#"{"accessToken":"new-access","expiresIn":"3600"}"#)
            .answer(200, &portal_ok());
        sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap();
        let written: Value =
            serde_json::from_str(&env.written(&cache(MY_SSO_FILE)).unwrap()).unwrap();
        assert_eq!(written["refreshToken"], "old-refresh");
        assert_eq!(written["expiresAt"], "2015-08-30T13:36:00Z");

        // Sixteen minutes left: outside the window, no refresh.
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &token_file(NOW + 16 * 60, true));
        let t = Script::default().answer(200, &portal_ok());
        sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap();
        assert_eq!(t.seen().len(), 1);
        assert_eq!(
            env.written(&cache(MY_SSO_FILE)),
            Some(token_file(NOW + 16 * 60, true))
        );

        // Exactly fifteen minutes left: the window ends there, no refresh.
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &token_file(NOW + 900, true));
        let t = Script::default().answer(200, &portal_ok());
        sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap();
        let seen = t.seen();
        assert_eq!(seen.len(), 1, "no refresh at exactly 900 s");
        assert_eq!(
            header(&seen[0], "x-amz-sso_bearer_token"),
            Some("old-access")
        );

        // One second less: inside the window, refreshed.
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &token_file(NOW + 899, true));
        let t = Script::default()
            .answer(200, r#"{"accessToken":"new-access","expiresIn":3600}"#)
            .answer(200, &portal_ok());
        sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap();
        let seen = t.seen();
        assert_eq!(seen.len(), 2, "refreshed at 899 s");
        assert_refresh_request(&seen[0]);
        assert_eq!(
            header(&seen[1], "x-amz-sso_bearer_token"),
            Some("new-access")
        );
    }

    #[test]
    fn sso_token_near_expiry_is_refreshed_in_memory_when_not_written_back() {
        let refreshed =
            r#"{"accessToken":"new-access","expiresIn":28800,"refreshToken":"new-refresh"}"#;
        let original = token_file(NOW + 600, true);
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &original);
        let t = Script::default()
            .answer(200, refreshed)
            .answer(200, &portal_ok());
        let p = provider("dev");
        let cx = w.ctx(&env, &t, NOW);
        let s = settings(&env, "dev");
        credentials_with(&p, &AwsSource::Profile("dev".to_owned()), &s, &cx, false).unwrap();
        // The file is as it was; the new token is in memory.
        assert_eq!(env.written(&cache(MY_SSO_FILE)), Some(original));
        // The role credentials are dropped: the next request uses the
        // memory token for the portal, with no second refresh.
        assert!(forget(&p, &cx));
        let t2 = Script::default().answer(200, &portal_ok());
        let cx = w.ctx(&env, &t2, NOW + 60);
        credentials_with(&p, &AwsSource::Profile("dev".to_owned()), &s, &cx, false).unwrap();
        let seen = t2.seen();
        assert_eq!(seen.len(), 1);
        assert_eq!(
            header(&seen[0], "x-amz-sso_bearer_token"),
            Some("new-access")
        );

        // The user runs `aws sso login` again: the new cache file runs out
        // later than the memory token (NOW + 28800), so the file wins.
        let mut relogin: Value = serde_json::from_str(&token_file(NOW + 30_000, true)).unwrap();
        relogin["accessToken"] = "relogin-access".into();
        let env = env_with(MY_SSO_FILE, &relogin.to_string());
        assert!(forget(&p, &w.ctx(&env, &t2, NOW + 120)));
        let t3 = Script::default().answer(200, &portal_ok());
        let cx = w.ctx(&env, &t3, NOW + 120);
        credentials_with(&p, &AwsSource::Profile("dev".to_owned()), &s, &cx, false).unwrap();
        let seen = t3.seen();
        assert_eq!(
            seen.len(),
            1,
            "no refresh: the file's token is far from its end"
        );
        assert_eq!(
            header(&seen[0], "x-amz-sso_bearer_token"),
            Some("relogin-access")
        );
    }

    #[test]
    fn a_failed_write_keeps_the_refreshed_token_in_memory() {
        /// A [`MapEnv`] whose files cannot be written.
        struct ReadOnly(MapEnv);
        impl Env for ReadOnly {
            fn var(&self, name: &str) -> Option<String> {
                self.0.var(name)
            }
            fn home(&self) -> Option<PathBuf> {
                self.0.home()
            }
            fn read(&self, path: &Path) -> Option<String> {
                self.0.read(path)
            }
            fn write_atomic(&self, _: &Path, _: &str) -> Result<(), String> {
                Err("the file is in use".to_owned())
            }
            fn run(&self, argv: &[String], shell: bool) -> Result<CmdOut, String> {
                self.0.run(argv, shell)
            }
        }
        let w = World::new();
        let env = ReadOnly(env_with(MY_SSO_FILE, &token_file(NOW + 600, true)));
        let t = Script::default()
            .answer(
                200,
                r#"{"accessToken":"new-access","expiresIn":28800,"refreshToken":"rotated"}"#,
            )
            .answer(200, &portal_ok());
        let p = provider("dev");
        sign(&p, &w.ctx(&env, &t, NOW)).unwrap();
        let kept = w
            .helpers
            .creds
            .get_fresh(&memory_key(&cache(MY_SSO_FILE)), NOW, 0)
            .unwrap();
        let Cred::Token(text) = kept.value else {
            panic!("a token is kept")
        };
        let token = Token::parse(&text).unwrap();
        assert_eq!(token.access_token, "new-access");
        assert_eq!(token.refresh_token.as_deref(), Some("rotated"));
        // Hours later the memory token is near its end: its rotated
        // refresh token is the one sent.
        let later = NOW + 28800 - 60;
        assert!(forget(&p, &w.ctx(&env, &t, later)));
        let t2 = Script::default()
            .answer(200, r#"{"accessToken":"newer","expiresIn":28800}"#)
            .answer(
                200,
                &portal("ASIALATER", &((later + 3600) * 1000).to_string()),
            );
        let r = sign(&p, &w.ctx(&env, &t2, later)).unwrap();
        assert!(
            header(&r, "Authorization")
                .unwrap()
                .contains("Credential=ASIALATER/")
        );
        let body: Value = serde_json::from_slice(&t2.seen()[0].body).unwrap();
        assert_eq!(body["refreshToken"], "rotated");
        assert_eq!(
            header(&t2.seen()[1], "x-amz-sso_bearer_token"),
            Some("newer")
        );
    }

    fn settings(env: &dyn Env, profile: &str) -> Settings {
        let files = Files::load(env);
        let pr = files.profile(profile).unwrap();
        let session = pr.get("sso_session");
        Settings::read(profile, &pr, &files, session.as_deref()).unwrap()
    }

    #[test]
    fn sso_refresh_failure_keeps_a_valid_token() {
        for (label, t) in [
            (
                "invalid_grant",
                Script::default().answer(400, r#"{"error":"invalid_grant"}"#),
            ),
            ("no answer", Script::default().no_answer()),
            ("server error", Script::default().answer(500, "{}")),
            (
                "no token",
                Script::default().answer(200, r#"{"expiresIn":3600}"#),
            ),
            (
                "no lifetime",
                Script::default().answer(200, r#"{"accessToken":"x"}"#),
            ),
        ] {
            let t = t.answer(200, &portal_ok());
            let w = World::new();
            let original = token_file(NOW + 300, true);
            let env = env_with(MY_SSO_FILE, &original);
            let r = sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap();
            assert!(
                header(&r, "Authorization")
                    .unwrap()
                    .contains("Credential=ASIAPORTAL/"),
                "{label}"
            );
            let seen = t.seen();
            assert_eq!(seen.len(), 2, "{label}");
            assert_refresh_request(&seen[0]);
            // The old token is used, and the file is left alone.
            assert_eq!(
                header(&seen[1], "x-amz-sso_bearer_token"),
                Some("old-access"),
                "{label}"
            );
            assert_eq!(env.written(&cache(MY_SSO_FILE)), Some(original), "{label}");
        }
        // Stopped by the user: nothing more is asked.
        let w = World::new();
        w.stop.store(true, Ordering::Relaxed);
        let env = env_with(MY_SSO_FILE, &token_file(NOW + 300, true));
        let t = Script::default();
        let e = sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap_err();
        assert_eq!(
            e,
            SignInError::Failed("signing in to AWS was stopped".to_owned())
        );
        assert_eq!(t.seen().len(), 1);
    }

    #[test]
    fn expired_sso_says_aws_sso_login() {
        let want = SignInError::Expired {
            what: "The AWS sign-in (IAM Identity Center) for profile dev has expired".to_owned(),
            fix: "Run `aws sso login --profile dev`, then try again".to_owned(),
        };
        // Expired, no refresh fields: nothing is sent at all.
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &token_file(NOW - 1, false));
        let t = Script::default();
        let e = sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap_err();
        assert_eq!(e, want);
        assert_eq!(
            e.to_string(),
            "The AWS sign-in (IAM Identity Center) for profile dev has expired. Run `aws sso \
             login --profile dev`, then try again."
        );
        assert!(t.seen().is_empty());
        // Expired and the refresh fails: the same.
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &token_file(NOW - 1, true));
        let t = Script::default().answer(400, r#"{"error":"invalid_grant"}"#);
        assert_eq!(
            sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap_err(),
            want
        );
        assert_eq!(t.seen().len(), 1, "only the refresh was tried");
        // Expired with a registration that ran out: no refresh is tried.
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &token_file(NOW - 1, true));
        let t = Script::default();
        let late = timefmt::parse_rfc3339("2015-11-28T12:36:00Z").unwrap();
        assert_eq!(
            sign(&provider("dev"), &w.ctx(&env, &t, late)).unwrap_err(),
            want
        );
        assert!(t.seen().is_empty());
        // One second before the registration runs out: refreshed.
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &token_file(NOW - 1, true));
        let t = Script::default()
            .answer(200, r#"{"accessToken":"new-access","expiresIn":3600}"#)
            .answer(
                200,
                &portal("ASIAPORTAL", &((late + 3600) * 1000).to_string()),
            );
        sign(&provider("dev"), &w.ctx(&env, &t, late - 1)).unwrap();
        let seen = t.seen();
        assert_eq!(seen.len(), 2);
        assert_refresh_request(&seen[0]);
        // Expired but refreshable: refreshed and used (botocore refreshes
        // a token that has run out while its registration holds).
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &token_file(NOW - 3600, true));
        let t = Script::default()
            .answer(200, r#"{"accessToken":"new-access","expiresIn":3600}"#)
            .answer(200, &portal_ok());
        sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap();
        assert_eq!(
            header(&t.seen()[1], "x-amz-sso_bearer_token"),
            Some("new-access")
        );
        // No cache file, an unreadable one, no home folder: what to do.
        let w = World::new();
        let t = Script::default();
        let env = MapEnv::empty()
            .with_home(home())
            .with_file(home().join(".aws").join("config"), CONFIG);
        let e = sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap_err();
        assert!(
            matches!(&e, SignInError::Missing(m) if m.contains("aws sso login --profile dev")),
            "{e}"
        );
        let env = env_with(MY_SSO_FILE, "{\"accessToken\": \"SECRET-IN-FILE\"");
        let e = sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap_err();
        assert!(
            matches!(&e, SignInError::Failed(m) if m.contains("cannot be read")),
            "{e}"
        );
        assert!(!e.to_string().contains("SECRET-IN-FILE"));
        assert!(!format!("{e:?}").contains("SECRET-IN-FILE"));
        let env = MapEnv::empty().with_var(
            "AWS_CONFIG_FILE",
            &home().join(".aws").join("config").display().to_string(),
        );
        let env = env.with_file(home().join(".aws").join("config"), CONFIG);
        let e = sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap_err();
        assert!(e.to_string().contains("home folder is not known"), "{e}");
        assert!(t.seen().is_empty());
    }

    #[test]
    fn portal_role_credentials_expiration_in_ms() {
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &token_file(NOW + 3600, false));
        // 13:36:00.999 written in milliseconds.
        let t = Script::default().answer(200, &portal("ASIAPORTAL", "1440941760999"));
        let p = provider("dev");
        let cx = w.ctx(&env, &t, NOW);
        let r = sign(&p, &cx).unwrap();
        assert!(
            header(&r, "Authorization")
                .unwrap()
                .contains("Credential=ASIAPORTAL/")
        );
        let kept = w
            .helpers
            .creds
            .get_fresh(
                &format!("aws:bedrock:{}", AwsSource::Profile("dev".to_owned()).id()),
                NOW,
                0,
            )
            .unwrap();
        assert_eq!(kept.expires_at, Some(NOW + 3600));
        assert!(kept.from_cache_source);
        // Kept: the next request asks nobody.
        sign(&p, &w.ctx(&env, &t, NOW + 60)).unwrap();
        assert_eq!(t.seen().len(), 1);
        // Within five minutes of their end they are fetched again.
        let t2 = Script::default().answer(200, &portal("ASIANEXT", "1440945360000"));
        let r = sign(&p, &w.ctx(&env, &t2, NOW + 3600 - 300)).unwrap();
        assert!(
            header(&r, "Authorization")
                .unwrap()
                .contains("Credential=ASIANEXT/")
        );
        assert_eq!(t2.seen().len(), 1);
        // Answers that are not role credentials.
        for (body, why) in [
            ("<html>SECRET-PAGE</html>", "answered no JSON"),
            ("{}", "answered without roleCredentials"),
            (
                r#"{"roleCredentials":{"secretAccessKey":"s"}}"#,
                "gave no accessKeyId",
            ),
            (
                r#"{"roleCredentials":{"accessKeyId":"A"}}"#,
                "gave no secretAccessKey",
            ),
            (
                r#"{"roleCredentials":{"accessKeyId":"A","secretAccessKey":"s","expiration":"soon"}}"#,
                "gave an expiration that is not a number",
            ),
            (
                r#"{"roleCredentials":{"accessKeyId":"A","secretAccessKey":"s","expiration":1440938160000}}"#,
                "gave credentials that have already expired",
            ),
        ] {
            let w = World::new();
            let t = Script::default().answer(200, body);
            let e = sign(&p, &w.ctx(&env, &t, NOW)).unwrap_err();
            assert_eq!(
                e,
                SignInError::Failed(format!("the AWS sign-in portal {why} for profile dev"))
            );
        }
    }

    #[test]
    fn portal_401_says_aws_sso_login() {
        let w = World::new();
        let env = env_with(MY_SSO_FILE, &token_file(NOW + 3600, false));
        let t = Script::default().answer(
            401,
            r#"{"message":"Session token not found or invalid SECRET-ECHO"}"#,
        );
        let e = sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap_err();
        assert_eq!(
            e,
            SignInError::Expired {
                what: "The AWS sign-in (IAM Identity Center) for profile dev has expired"
                    .to_owned(),
                fix: "Run `aws sso login --profile dev`, then try again".to_owned(),
            }
        );
        // Other refusals say what to check; none quotes the answer.
        for (status, word) in [
            (403, "sso_account_id"),
            (404, "sso_role_name"),
            (429, "too often"),
        ] {
            let w = World::new();
            let t = Script::default().answer(status, r#"{"message":"SECRET-ECHO"}"#);
            let e = sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap_err();
            let m = e.to_string();
            assert!(
                m.contains(word) && m.contains(&format!("HTTP {status}")),
                "{m}"
            );
            assert!(!m.contains("SECRET-ECHO"), "{m}");
        }
        // No answer at all.
        let w = World::new();
        let t = Script::default().no_answer();
        let e = sign(&provider("dev"), &w.ctx(&env, &t, NOW)).unwrap_err();
        assert_eq!(
            e,
            SignInError::Failed(
                "the AWS sign-in portal could not be reached for profile dev: the connection \
                 was reset"
                    .to_owned()
            )
        );
        // Nothing was kept after any of these.
        assert!(!forget(&provider("dev"), &w.ctx(&env, &t, NOW)));
    }

    #[test]
    fn sso_settings_that_are_missing_say_which() {
        let w = World::new();
        let t = Script::default();
        let failed = |config: &str, profile: &str| {
            let env = MapEnv::empty()
                .with_home(home())
                .with_file(home().join(".aws").join("config"), config);
            match sign(&provider(profile), &w.ctx(&env, &t, NOW)) {
                Err(SignInError::Failed(m)) => m,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(
            failed("[profile a]\nsso_session = nowhere\n", "a"),
            "AWS profile a signs in with the sso-session nowhere, but the AWS config file has \
             no [sso-session nowhere] section. Add it to the file"
        );
        assert_eq!(
            failed(
                "[profile a]\nsso-session = s\nsso_role_name = R\n[sso-session s]\nsso_region = us-east-1\n",
                "a"
            ),
            "AWS profile a signs in with IAM Identity Center but lacks sso_start_url (in \
             [sso-session s]), sso_account_id. Add them to the AWS config file"
        );
        assert_eq!(
            failed(
                "[profile a]\nsso_start_url = https://x.example/start\nsso_region = us-east-1\n\
                 sso_account_id = 1\n",
                "a"
            ),
            "AWS profile a signs in with IAM Identity Center but lacks sso_role_name. Add it to \
             the AWS config file"
        );
        // The region becomes part of a host name: only a region name.
        for region in ["evil.example.com/x", "US-EAST-1", "us east"] {
            let m = failed(
                &format!(
                    "[profile a]\nsso_session = s\nsso_account_id = 1\nsso_role_name = R\n\
                     [sso-session s]\nsso_region = {region}\nsso_start_url = https://x.example/s\n"
                ),
                "a",
            );
            assert!(m.contains("not an AWS region name"), "{m}");
        }
        assert!(t.seen().is_empty(), "nothing is sent for any of them");
    }

    /// The real files under a temporary folder as the home folder; no
    /// variables, no programs.
    struct FolderEnv(PathBuf);

    impl Env for FolderEnv {
        fn var(&self, _: &str) -> Option<String> {
            None
        }
        fn home(&self) -> Option<PathBuf> {
            Some(self.0.clone())
        }
        fn read(&self, path: &Path) -> Option<String> {
            SystemEnv.read(path)
        }
        fn write_atomic(&self, path: &Path, text: &str) -> Result<(), String> {
            SystemEnv.write_atomic(path, text)
        }
        fn run(&self, _: &[String], _: bool) -> Result<CmdOut, String> {
            Err("commands are not run in this test".to_owned())
        }
    }

    #[test]
    fn sso_write_back_replaces_a_real_file_in_a_temporary_folder() {
        let dir = std::env::temp_dir().join(format!("openstation-sso-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache_dir = dir.join(".aws").join("sso").join("cache");
        std::fs::create_dir_all(&cache_dir).unwrap();
        std::fs::write(dir.join(".aws").join("config"), CONFIG).unwrap();
        let file = cache_dir.join(MY_SSO_FILE);
        std::fs::write(&file, token_file(NOW + 600, true)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let env = FolderEnv(dir.clone());
        let w = World::new();
        let t = Script::default()
            .answer(
                200,
                r#"{"accessToken":"new-access","expiresIn":28800,"refreshToken":"new-refresh"}"#,
            )
            .answer(200, &portal_ok());
        let result = sign(&provider("dev"), &w.ctx(&env, &t, NOW));
        let written = std::fs::read_to_string(&file);
        let names: Vec<String> = std::fs::read_dir(&cache_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777
        };
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
        let v: Value = serde_json::from_str(&written.unwrap()).unwrap();
        assert_eq!(v["accessToken"], "new-access");
        assert_eq!(v["refreshToken"], "new-refresh");
        assert_eq!(v["expiresAt"], "2015-08-30T20:36:00Z");
        assert_eq!(v.as_object().unwrap().len(), 8);
        // One file in the folder: no temporary file is left beside it.
        assert_eq!(names, vec![MY_SSO_FILE.to_owned()]);
        #[cfg(unix)]
        assert_eq!(mode, 0o600, "readable by its owner only");
    }

    #[test]
    fn token_debug_text_hides_the_tokens() {
        let token = Token::parse(&token_file(NOW, true)).unwrap();
        let text = format!("{token:?}");
        for secret in ["old-access", "old-refresh", "client-1", "client-secret-1"] {
            assert!(!text.contains(secret), "{text}");
        }
        assert!(text.contains(&NOW.to_string()), "{text}");
        // The memory copy's Debug text hides it too.
        let cached = Cred::Token(token_file(NOW, true));
        assert!(!format!("{cached:?}").contains("old-access"));
    }
}
