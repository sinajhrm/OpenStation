//! Where AWS access keys come from (brief `docs/plan/m8-s3-clouds.md` §5):
//! the environment, the profiles of the shared `config` and `credentials`
//! files (static keys, `credential_process`, IAM Identity Center in
//! [`sso`]), the AWS CLI for everything else it resolves, and a key pair
//! kept in the OS store.
//!
//! Sources of the facts (AWS SDKs and Tools Reference Guide):
//! - file locations and the variables that move them: "Location of the
//!   shared config and credentials files";
//! - the format, `[default]` / `[profile name]` / bare names in
//!   `credentials`, and "the keys in the credentials file take precedence":
//!   "The shared config and credentials files" (format page; see
//!   [`super::ini`]);
//! - `credential_process`, its JSON, `Version` 1, `Expiration` and the
//!   quoting rules: "Process credential provider";
//! - `region`, `AWS_REGION`, `AWS_DEFAULT_REGION` and no default: "AWS
//!   Region";
//! - `aws configure export-credentials`, whose default output is the
//!   process format: AWS CLI Command Reference.
//!
//! Nothing a program prints reaches an error message or a log: errors name
//! the program, the profile and what to do.

mod sso;

use super::ini::{self, Section, SectionKind};
use super::sigv4::AwsCredentials;
use super::{AuthCtx, Cached, Cred, Env, SignInError};
use crate::providers::{AwsSource, Provider};
use std::path::{Path, PathBuf};

/// How a profile gives its keys, as [`profiles`] lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ProfileHow {
    /// `aws_access_key_id` and `aws_secret_access_key` in the files.
    Keys,
    /// A `credential_process` program.
    Process,
    /// IAM Identity Center through the `[sso-session name]` section the
    /// profile names (`sso_session`).
    SsoSession(String),
    /// IAM Identity Center in the legacy form (`sso_start_url` in the
    /// profile; not refreshed automatically).
    SsoLegacy,
    /// A role (`role_arn`, `credential_source`, `web_identity_token_file`):
    /// used through the AWS CLI.
    Role,
    /// `aws login` (`login_session`): used through the AWS CLI.
    Login,
    /// Nothing OpenStation reads itself.
    Unknown,
}

impl ProfileHow {
    /// Its words in a list (`keys`, `process`, `sso-session corp`,
    /// `sso (legacy)`, `role (through AWS CLI)`,
    /// `aws login (through AWS CLI)`, `unknown`).
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Keys => "keys".to_owned(),
            Self::Process => "process".to_owned(),
            Self::SsoSession(name) => format!("sso-session {name}"),
            Self::SsoLegacy => "sso (legacy)".to_owned(),
            Self::Role => "role (through AWS CLI)".to_owned(),
            Self::Login => "aws login (through AWS CLI)".to_owned(),
            Self::Unknown => "unknown".to_owned(),
        }
    }
}

/// A profile of the AWS files, for a list to choose from. Holds no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileInfo {
    /// The profile's name (`default`, `dev`).
    pub name: String,
    /// How it gives its keys.
    pub how: ProfileHow,
    /// Its `region` setting in the `config` file.
    pub region: Option<String>,
}

/// Every profile of the AWS `config` and `credentials` files, in the order
/// they first appear (`config` first). Reads only files; runs nothing.
#[must_use]
pub fn profiles(env: &dyn Env) -> Vec<ProfileInfo> {
    let files = Files::load(env);
    let mut names: Vec<String> = Vec::new();
    let config = files.config.iter().filter_map(config_profile_name);
    let credentials = files
        .credentials
        .iter()
        .filter_map(credentials_profile_name);
    for name in config.chain(credentials) {
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    names
        .into_iter()
        .map(|name| {
            let how = match files.profile(&name).map(|p| p.plan()) {
                Some(Plan::Keys | Plan::PartialKeys(_)) => ProfileHow::Keys,
                Some(Plan::Process(_)) => ProfileHow::Process,
                Some(Plan::SsoSession(session)) => ProfileHow::SsoSession(session),
                Some(Plan::SsoLegacy) => ProfileHow::SsoLegacy,
                Some(Plan::Role) => ProfileHow::Role,
                Some(Plan::Login) => ProfileHow::Login,
                Some(Plan::Nothing) | None => ProfileHow::Unknown,
            };
            let region = files.config_region(&name);
            ProfileInfo { name, how, region }
        })
        .collect()
}

/// The region to fill in for a provider signed with `source`: the profile's
/// `region` (in the `config` file), else `AWS_REGION`, else
/// `AWS_DEFAULT_REGION`. `None` when none is set: AWS has no default, so
/// the user types it.
#[must_use]
pub fn region_for(env: &dyn Env, source: &AwsSource) -> Option<String> {
    let profile = match source {
        AwsSource::Profile(n) | AwsSource::Cli(n) => Some(n.clone()),
        AwsSource::Default => Some(default_profile(env)),
        AwsSource::Env | AwsSource::Stored | AwsSource::Unknown(_) => None,
    };
    profile
        .and_then(|n| Files::load(env).config_region(&n))
        .or_else(|| env.var("AWS_REGION").map(|r| r.trim().to_owned()))
        .or_else(|| env.var("AWS_DEFAULT_REGION").map(|r| r.trim().to_owned()))
        .filter(|r| !r.is_empty())
}

/// A `credential_process` line split into the program and its arguments by
/// AWS's rules: elements are separated by spaces, and an element holding a
/// space is surrounded by double quotation marks (which are removed).
///
/// # Errors
/// A quotation mark without its pair.
// ASSUMPTION: a backslash is kept as written (AWS's Windows example is
// `"C:\Path\To\credentials.cmd"`), and there is no way to put a quotation
// mark inside an element: AWS documents none.
pub fn split_command(line: &str) -> Result<Vec<String>, String> {
    let mut argv = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut in_element = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                in_element = true;
            }
            c if c.is_whitespace() && !quoted => {
                if in_element {
                    argv.push(std::mem::take(&mut current));
                    in_element = false;
                }
            }
            c => {
                current.push(c);
                in_element = true;
            }
        }
    }
    if quoted {
        return Err("a quotation mark has no closing pair".to_owned());
    }
    if in_element {
        argv.push(current);
    }
    Ok(argv)
}

/// The AWS credentials `source` gives for provider `p` (the cache was
/// already asked by the caller). Credentials from a program are kept in
/// the cache until shortly before they run out.
pub(super) fn resolve(
    p: &Provider,
    source: &AwsSource,
    ctx: &AuthCtx<'_>,
) -> Result<AwsCredentials, SignInError> {
    // The environment, the files and the key store are read on every
    // request (cheap, and a changed key takes effect at once); what a
    // program gives is cached.
    match source {
        AwsSource::Env => super::aws_from_env(ctx.env).ok_or_else(|| {
            SignInError::Missing(
                "the environment variables AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY are not set"
                    .to_owned(),
            )
        }),
        AwsSource::Default => {
            if let Some(c) = super::aws_from_env(ctx.env) {
                return Ok(c);
            }
            let name = default_profile(ctx.env);
            from_profile(p, source, &name, ctx).map_err(|e| match e {
                SignInError::Missing(m) => SignInError::Missing(format!(
                    "no AWS credentials were found: AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY \
                     are not set, and {m}"
                )),
                other => other,
            })
        }
        AwsSource::Profile(name) => from_profile(p, source, name, ctx),
        AwsSource::Cli(name) => from_cli(p, source, name, ctx),
        AwsSource::Stored => super::aws_from_store(p, ctx.secrets),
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

/// The profile `AWS_PROFILE` names, else `default`.
fn default_profile(env: &dyn Env) -> String {
    env.var("AWS_PROFILE")
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "default".to_owned())
}

/// The credentials of a profile of the files.
fn from_profile(
    p: &Provider,
    source: &AwsSource,
    name: &str,
    ctx: &AuthCtx<'_>,
) -> Result<AwsCredentials, SignInError> {
    let files = Files::load(ctx.env);
    let Some(profile) = files.profile(name) else {
        return Err(SignInError::Missing(files.not_found(name, ctx.env)));
    };
    match profile.plan() {
        Plan::Keys => Ok(AwsCredentials {
            access_key_id: profile.get("aws_access_key_id").unwrap_or_default(),
            secret_access_key: profile.get("aws_secret_access_key").unwrap_or_default(),
            session_token: profile.get("aws_session_token"),
            expires_at: None,
        }),
        Plan::PartialKeys(missing) => Err(SignInError::Failed(format!(
            "AWS profile {name} has only one of its two keys: {missing} is missing. Add it to \
             the AWS files, or remove the other key"
        ))),
        Plan::Process(line) => from_process(p, source, name, &line, ctx),
        Plan::SsoSession(session) => {
            let settings = sso::Settings::read(name, &profile, &files, Some(&session))?;
            sso::credentials(p, source, &settings, ctx)
        }
        Plan::SsoLegacy => {
            let settings = sso::Settings::read(name, &profile, &files, None)?;
            sso::credentials(p, source, &settings, ctx)
        }
        Plan::Role | Plan::Login => Err(SignInError::Missing(format!(
            "AWS profile {name} assumes a role or uses `aws login`; choose \"through the AWS \
             CLI\" (aws-cli:{name})"
        ))),
        Plan::Nothing => Err(SignInError::Missing(format!(
            "AWS profile {name} has no keys, no credential_process and no other setting \
             OpenStation can sign in with; add them to the AWS files, or choose \"through the \
             AWS CLI\" (aws-cli:{name})"
        ))),
    }
}

/// Run a profile's `credential_process` and read what it prints.
fn from_process(
    p: &Provider,
    source: &AwsSource,
    profile: &str,
    line: &str,
    ctx: &AuthCtx<'_>,
) -> Result<AwsCredentials, SignInError> {
    let setting = || format!("the credential_process setting of AWS profile {profile}");
    let argv = split_command(line)
        .map_err(|e| SignInError::Failed(format!("{} cannot be read: {e}", setting())))?;
    let Some(program) = argv.first().filter(|p| !p.trim().is_empty()) else {
        return Err(SignInError::Failed(format!("{} is empty", setting())));
    };
    if program.starts_with('~') {
        return Err(SignInError::Failed(format!(
            "{} starts with ~: write the full path of the program (AWS: \"Don't specify the \
             home folder as ~\")",
            setting()
        )));
    }
    let name = file_name(program);
    let shown = format!("the credential_process program {name} of AWS profile {profile}");
    let out = ctx.env.run(&argv, false).map_err(|e| {
        // The run error names the program as written; only its file name is
        // shown (its folder may be private).
        let e = if name == *program {
            e
        } else {
            e.replace(program.as_str(), &name)
        };
        SignInError::Failed(format!("{shown} could not be run: {e}"))
    })?;
    if !out.status_ok {
        // Its error text is not shown: AWS warns that such tools may write
        // secrets there.
        return Err(SignInError::Failed(format!(
            "{shown} reported an error. Run it in a terminal to see its message"
        )));
    }
    let creds = parse_process_output(&out.stdout, ctx.now)
        .map_err(|why| SignInError::Failed(format!("{shown} {why}")))?;
    keep(p, source, &creds, ctx);
    Ok(creds)
}

/// Ask the AWS CLI for a profile's credentials
/// (`aws configure export-credentials`).
fn from_cli(
    p: &Provider,
    source: &AwsSource,
    profile: &str,
    ctx: &AuthCtx<'_>,
) -> Result<AwsCredentials, SignInError> {
    if profile.starts_with('-') {
        return Err(SignInError::Failed(format!(
            "{profile} is not a profile name the AWS CLI can be asked for"
        )));
    }
    // ASSUMPTION: the AWS CLI starts as the program `aws` found on PATH
    // (on Windows an `aws.exe`), so it is started directly, without a
    // shell.
    let argv: Vec<String> = [
        "aws",
        "configure",
        "export-credentials",
        "--profile",
        profile,
        "--format",
        "process",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let out = ctx.env.run(&argv, false).map_err(|e| {
        SignInError::Failed(format!(
            "the AWS CLI could not be run for profile {profile}: {e}. Install the AWS CLI, or \
             choose another source"
        ))
    })?;
    if !out.status_ok {
        return Err(SignInError::Failed(format!(
            "the AWS CLI could not give credentials for profile {profile}. Run `aws configure \
             export-credentials --profile {profile}` in a terminal to see why"
        )));
    }
    let creds = parse_process_output(&out.stdout, ctx.now)
        .map_err(|why| SignInError::Failed(format!("the AWS CLI {why} for profile {profile}")))?;
    keep(p, source, &creds, ctx);
    Ok(creds)
}

/// Keep credentials a program gave until shortly before they run out (no
/// `Expiration`: long-term, kept until a refusal).
fn keep(p: &Provider, source: &AwsSource, creds: &AwsCredentials, ctx: &AuthCtx<'_>) {
    ctx.helpers.creds.put(
        &super::aws_cache_key(p, source),
        Cached {
            value: Cred::Aws(creds.clone()),
            expires_at: creds.expires_at,
            from_cache_source: true,
        },
    );
}

/// Credentials from the JSON a `credential_process` program prints:
/// `Version` 1, `AccessKeyId`, `SecretAccessKey`, optional `SessionToken`
/// and `Expiration` (RFC 3339; absent: long-term). The error completes a
/// sentence ("… printed no AccessKeyId") and never quotes the output.
fn parse_process_output(stdout: &str, now: u64) -> Result<AwsCredentials, String> {
    let v: serde_json::Value = serde_json::from_str(stdout.trim())
        .ok()
        .filter(serde_json::Value::is_object)
        .ok_or_else(|| {
            "did not print the JSON AWS describes (Version, AccessKeyId, SecretAccessKey)"
                .to_owned()
        })?;
    match v.get("Version") {
        Some(n) if n.as_u64() == Some(1) => {}
        Some(n) if n.is_u64() => {
            return Err(format!(
                "printed Version {n}; OpenStation reads Version 1, the one AWS documents"
            ));
        }
        Some(_) => return Err("printed a Version that is not the number 1".to_owned()),
        None => return Err("printed no Version (AWS requires Version 1)".to_owned()),
    }
    let text = |k: &str| {
        v.get(k)
            .and_then(serde_json::Value::as_str)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    };
    let access_key_id = text("AccessKeyId").ok_or_else(|| "printed no AccessKeyId".to_owned())?;
    let secret_access_key =
        text("SecretAccessKey").ok_or_else(|| "printed no SecretAccessKey".to_owned())?;
    let expires_at = match v.get("Expiration") {
        None | Some(serde_json::Value::Null) => None,
        Some(e) => Some(
            e.as_str()
                .and_then(crate::timefmt::parse_rfc3339)
                .ok_or_else(|| "printed an Expiration that is not an RFC 3339 time".to_owned())?,
        ),
    };
    if expires_at.is_some_and(|at| at <= now) {
        return Err("printed credentials that have already expired".to_owned());
    }
    Ok(AwsCredentials {
        access_key_id,
        secret_access_key,
        session_token: text("SessionToken"),
        expires_at,
    })
}

/// The last part of a program's path, for messages.
fn file_name(program: &str) -> String {
    program
        .rsplit(['/', '\\'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(program)
        .to_owned()
}

/// A `config` section's profile name: `[default]` or `[profile name]`.
fn config_profile_name(s: &Section) -> Option<&str> {
    matches!(s.kind, SectionKind::Default | SectionKind::Profile).then_some(s.name.as_str())
}

/// A `credentials` section's profile name: `[default]` or `[name]`
/// (profile sections there "don't begin with the word `profile`").
fn credentials_profile_name(s: &Section) -> Option<&str> {
    matches!(s.kind, SectionKind::Default | SectionKind::Plain).then_some(s.name.as_str())
}

/// The two AWS files, read.
struct Files {
    config_path: Option<PathBuf>,
    credentials_path: Option<PathBuf>,
    config: Vec<Section>,
    credentials: Vec<Section>,
}

impl Files {
    /// `AWS_CONFIG_FILE` / `AWS_SHARED_CREDENTIALS_FILE`, else
    /// `<home>/.aws/config` and `<home>/.aws/credentials`. A missing file
    /// reads as empty.
    fn load(env: &dyn Env) -> Self {
        let path = |var: &str, file: &str| {
            env.var(var)
                .map(|v| PathBuf::from(v.trim()))
                .or_else(|| env.home().map(|h| h.join(".aws").join(file)))
        };
        let config_path = path("AWS_CONFIG_FILE", "config");
        let credentials_path = path("AWS_SHARED_CREDENTIALS_FILE", "credentials");
        let read = |p: &Option<PathBuf>| {
            p.as_deref()
                .and_then(|p| env.read(p))
                .map(|t| ini::parse(&t))
                .unwrap_or_default()
        };
        Self {
            config: read(&config_path),
            credentials: read(&credentials_path),
            config_path,
            credentials_path,
        }
    }

    /// A profile merged from both files, the `credentials` file's settings
    /// winning; `None` when neither file has it.
    fn profile(&self, name: &str) -> Option<Profile> {
        let mut entries = Vec::new();
        let mut found = false;
        let config = self
            .config
            .iter()
            .filter(|s| config_profile_name(s) == Some(name));
        let credentials = self
            .credentials
            .iter()
            .filter(|s| credentials_profile_name(s) == Some(name));
        // `config` first: a later entry wins, so the credentials file's
        // settings take precedence.
        for s in config.chain(credentials) {
            found = true;
            entries.extend(s.entries.iter().cloned());
        }
        found.then_some(Profile { entries })
    }

    /// The settings of the `config` file's `[sso-session name]` section
    /// (merged when it is given twice, later settings winning); `None`
    /// when there is none.
    fn sso_session(&self, name: &str) -> Option<Profile> {
        let mut sections = self
            .config
            .iter()
            .filter(|s| s.kind == SectionKind::SsoSession && s.name == name)
            .peekable();
        sections.peek()?;
        Some(Profile {
            entries: sections.flat_map(|s| s.entries.iter().cloned()).collect(),
        })
    }

    /// A profile's `region` in the `config` file.
    fn config_region(&self, name: &str) -> Option<String> {
        self.config
            .iter()
            .filter(|s| config_profile_name(s) == Some(name))
            .filter_map(|s| s.get("region"))
            .map(str::trim)
            .rfind(|r| !r.is_empty())
            .map(str::to_owned)
    }

    /// Why profile `name` was not found, with where OpenStation looked.
    fn not_found(&self, name: &str, env: &dyn Env) -> String {
        let named = if env.var("AWS_PROFILE").is_some() && name == default_profile(env) {
            format!("no AWS profile {name} (named by AWS_PROFILE) was found")
        } else {
            format!("no AWS profile {name} was found")
        };
        let shown = |p: &Option<PathBuf>| p.as_deref().map(Path::display).map(|d| d.to_string());
        match (shown(&self.config_path), shown(&self.credentials_path)) {
            (None, None) => format!(
                "{named}: the home folder is not known and neither AWS_CONFIG_FILE nor \
                 AWS_SHARED_CREDENTIALS_FILE is set"
            ),
            (Some(a), Some(b)) => format!("{named} in {a} or {b}"),
            (Some(a), None) | (None, Some(a)) => format!("{named} in {a}"),
        }
    }
}

/// A profile's settings from both files, later ones winning.
struct Profile {
    entries: Vec<(String, String)>,
}

/// What a profile's settings say to do, in OpenStation's order.
enum Plan {
    /// Both static keys.
    Keys,
    /// One static key without the other (the one missing).
    PartialKeys(&'static str),
    /// A `credential_process` line.
    Process(String),
    /// IAM Identity Center through an `[sso-session name]` section (the
    /// name).
    SsoSession(String),
    /// IAM Identity Center in the legacy form (`sso_start_url`).
    SsoLegacy,
    /// A role.
    Role,
    /// `aws login`.
    Login,
    /// None of these.
    Nothing,
}

impl Profile {
    /// A setting's value (the last one given, trimmed; empty is unset).
    fn get(&self, key: &str) -> Option<String> {
        self.entries
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    }

    fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// The first of: static keys, `credential_process`, IAM Identity
    /// Center (`sso_session`, its synonym `sso-session`, or the legacy
    /// `sso_start_url`), a role or `aws login`.
    fn plan(&self) -> Plan {
        match (
            self.has("aws_access_key_id"),
            self.has("aws_secret_access_key"),
        ) {
            (true, true) => return Plan::Keys,
            (true, false) => return Plan::PartialKeys("aws_secret_access_key"),
            (false, true) => return Plan::PartialKeys("aws_access_key_id"),
            (false, false) => {}
        }
        if let Some(line) = self.get("credential_process") {
            return Plan::Process(line);
        }
        // ASSUMPTION: a profile naming an sso-session uses that section even
        // when it also has a legacy `sso_start_url` of its own (AWS's page
        // shows the two forms apart and says nothing about both at once).
        if let Some(session) = self.get("sso_session").or_else(|| self.get("sso-session")) {
            return Plan::SsoSession(session);
        }
        if self.has("sso_start_url") {
            return Plan::SsoLegacy;
        }
        if ["role_arn", "credential_source", "web_identity_token_file"]
            .iter()
            .any(|k| self.has(k))
        {
            return Plan::Role;
        }
        if self.has("login_session") {
            return Plan::Login;
        }
        Plan::Nothing
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::super::{CmdOut, MapEnv, REFRESH_MARGIN_S, apply, forget};
    use super::*;
    use crate::http::{HttpRequest, Unavailable};
    use crate::providers::{Auth, presets};
    use crate::secrets::{Helpers, MemoryStore, SecretStore, key_name};
    use std::sync::atomic::AtomicBool;

    /// 2015-08-30T12:36:00Z, the time of AWS's signing examples.
    const NOW: u64 = 1_440_938_160;

    fn home() -> PathBuf {
        PathBuf::from("fakehome")
    }

    fn config_path() -> PathBuf {
        home().join(".aws").join("config")
    }

    fn credentials_path() -> PathBuf {
        home().join(".aws").join("credentials")
    }

    fn provider(source: AwsSource) -> Provider {
        let mut p = presets().remove(0).provider;
        p.id = "bedrock".to_owned();
        p.auth = Auth::AwsSigV4 {
            source,
            region: "us-east-1".to_owned(),
            service: "bedrock".to_owned(),
        };
        p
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

        fn ctx<'a>(&'a self, env: &'a dyn Env, now: u64) -> AuthCtx<'a> {
            AuthCtx {
                secrets: &self.store,
                helpers: &self.helpers,
                transport: &Unavailable,
                env,
                now,
                cancel: &self.stop,
            }
        }
    }

    /// The access key id the request was signed with.
    fn signed_with(p: &Provider, cx: &AuthCtx<'_>) -> Result<String, SignInError> {
        let mut r =
            HttpRequest::post_json("https://example.amazonaws.com/x", &serde_json::json!({}));
        apply(p, &mut r, cx)?;
        let auth = r
            .headers
            .iter()
            .find(|(k, _)| k == "Authorization")
            .map(|(_, v)| v.clone())
            .unwrap();
        let id = auth
            .split("Credential=")
            .nth(1)
            .and_then(|s| s.split('/').next())
            .unwrap();
        Ok(id.to_owned())
    }

    fn token_of(p: &Provider, cx: &AuthCtx<'_>) -> Option<String> {
        let mut r =
            HttpRequest::post_json("https://example.amazonaws.com/x", &serde_json::json!({}));
        apply(p, &mut r, cx).unwrap();
        r.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("x-amz-security-token"))
            .map(|(_, v)| v.clone())
    }

    fn ok(stdout: &str) -> CmdOut {
        CmdOut {
            status_ok: true,
            stdout: stdout.to_owned(),
            stderr_first_line: String::new(),
        }
    }

    fn missing(e: Result<String, SignInError>) -> String {
        match e {
            Err(SignInError::Missing(m)) => m,
            other => panic!("expected Missing, got {other:?}"),
        }
    }

    fn failed(e: Result<String, SignInError>) -> String {
        match e {
            Err(SignInError::Failed(m)) => m,
            other => panic!("expected Failed, got {other:?}"),
        }
    }

    #[test]
    fn credentials_file_keys_win() {
        let w = World::new();
        let env = MapEnv::empty()
            .with_home(home())
            .with_file(
                config_path(),
                "[profile dev]\naws_access_key_id = AKIDCONFIG\naws_secret_access_key = c\n\
                 aws_session_token = config-token\nregion = eu-west-1\n",
            )
            .with_file(
                credentials_path(),
                "[dev]\naws_access_key_id = AKIDCREDS\naws_secret_access_key = k\n\
                 [profile dev]\naws_access_key_id = AKIDNOTAPROFILE\n",
            );
        let p = provider(AwsSource::Profile("dev".to_owned()));
        let cx = w.ctx(&env, NOW);
        assert_eq!(signed_with(&p, &cx).unwrap(), "AKIDCREDS");
        // A setting only the config file has still counts.
        assert_eq!(token_of(&p, &cx).as_deref(), Some("config-token"));
        // A profile only in the config file.
        let env = MapEnv::empty().with_home(home()).with_file(
            config_path(),
            "[default]\naws_access_key_id = AKIDDEFAULT\naws_secret_access_key = d\n",
        );
        let cx = w.ctx(&env, NOW);
        let p = provider(AwsSource::Profile("default".to_owned()));
        assert_eq!(signed_with(&p, &cx).unwrap(), "AKIDDEFAULT");
        assert_eq!(token_of(&p, &cx), None);
        // Static keys are read each time, never cached, and never retried.
        assert!(!forget(&p, &cx));
        assert!(env.ran().is_empty());
    }

    #[test]
    fn env_beats_profiles_for_default() {
        let w = World::new();
        let files = || {
            MapEnv::empty().with_home(home()).with_file(
                credentials_path(),
                "[default]\naws_access_key_id = AKIDFILEDEFAULT\naws_secret_access_key = f\n\
                 [ops]\naws_access_key_id = AKIDOPS\naws_secret_access_key = o\n",
            )
        };
        let p = provider(AwsSource::Default);
        let both = files()
            .with_var("AWS_ACCESS_KEY_ID", "AKIDENV")
            .with_var("AWS_SECRET_ACCESS_KEY", "e");
        assert_eq!(signed_with(&p, &w.ctx(&both, NOW)).unwrap(), "AKIDENV");
        // Only half of the pair in the environment: the profile is used.
        let half = files().with_var("AWS_ACCESS_KEY_ID", "AKIDENV");
        assert_eq!(
            signed_with(&p, &w.ctx(&half, NOW)).unwrap(),
            "AKIDFILEDEFAULT"
        );
        let named = files().with_var("AWS_PROFILE", "ops");
        assert_eq!(signed_with(&p, &w.ctx(&named, NOW)).unwrap(), "AKIDOPS");
        // The source Env never reads the files.
        assert!(
            missing(signed_with(
                &provider(AwsSource::Env),
                &w.ctx(&files(), NOW)
            ))
            .contains("AWS_ACCESS_KEY_ID")
        );
        // Nothing anywhere: both places are named.
        let gone = MapEnv::empty().with_var("AWS_PROFILE", "nope");
        let m = missing(signed_with(&p, &w.ctx(&gone, NOW)));
        assert!(
            m.starts_with(
                "no AWS credentials were found: AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY are \
                 not set, and no AWS profile nope (named by AWS_PROFILE) was found"
            ),
            "{m}"
        );
        let m = missing(signed_with(&p, &w.ctx(&MapEnv::empty(), NOW)));
        assert!(
            m.ends_with(
                "no AWS profile default was found: the home folder is not known and neither \
                 AWS_CONFIG_FILE nor AWS_SHARED_CREDENTIALS_FILE is set"
            ),
            "{m}"
        );
    }

    #[test]
    fn aws_profile_and_file_overrides() {
        let w = World::new();
        let elsewhere = PathBuf::from("elsewhere");
        let env = MapEnv::empty()
            .with_home(home())
            .with_var(
                "AWS_CONFIG_FILE",
                &elsewhere.join("cfg").display().to_string(),
            )
            .with_var(
                "AWS_SHARED_CREDENTIALS_FILE",
                &elsewhere.join("creds").display().to_string(),
            )
            .with_var("AWS_PROFILE", "moved")
            // The home folder's files are not read once the variables
            // point elsewhere.
            .with_file(
                credentials_path(),
                "[moved]\naws_access_key_id = AKIDHOME\naws_secret_access_key = h\n",
            )
            .with_file(
                elsewhere.join("cfg"),
                "[profile moved]\nregion = ap-south-1\n",
            )
            .with_file(
                elsewhere.join("creds"),
                "[moved]\naws_access_key_id = AKIDMOVED\naws_secret_access_key = m\n",
            );
        let cx = w.ctx(&env, NOW);
        assert_eq!(
            signed_with(&provider(AwsSource::Default), &cx).unwrap(),
            "AKIDMOVED"
        );
        let m = missing(signed_with(
            &provider(AwsSource::Profile("other".to_owned())),
            &cx,
        ));
        assert_eq!(
            m,
            format!(
                "no AWS profile other was found in {} or {}",
                elsewhere.join("cfg").display(),
                elsewhere.join("creds").display()
            )
        );
        // The region: the profile's, then AWS_REGION, then
        // AWS_DEFAULT_REGION; none by default.
        assert_eq!(
            region_for(&env, &AwsSource::Default).as_deref(),
            Some("ap-south-1")
        );
        let env = MapEnv::empty()
            .with_home(home())
            .with_file(config_path(), "[profile dev]\nregion = eu-west-1\n")
            .with_var("AWS_REGION", "us-west-2")
            .with_var("AWS_DEFAULT_REGION", "ca-central-1");
        let dev = AwsSource::Profile("dev".to_owned());
        assert_eq!(region_for(&env, &dev).as_deref(), Some("eu-west-1"));
        assert_eq!(
            region_for(&env, &AwsSource::Cli("dev".to_owned())).as_deref(),
            Some("eu-west-1")
        );
        assert_eq!(
            region_for(&env, &AwsSource::Env).as_deref(),
            Some("us-west-2")
        );
        let env = MapEnv::empty().with_var("AWS_DEFAULT_REGION", "ca-central-1");
        assert_eq!(region_for(&env, &dev).as_deref(), Some("ca-central-1"));
        assert_eq!(region_for(&MapEnv::empty(), &dev), None);
    }

    const PROCESS_LINE: &str =
        "\"C:\\Path\\To\\credentials.cmd\" parameterWithoutSpaces \"parameter with spaces\"";

    fn process_env(stdout: CmdOut) -> MapEnv {
        MapEnv::empty()
            .with_home(home())
            .with_file(
                config_path(),
                &format!("[profile proc]\ncredential_process = {PROCESS_LINE}\n"),
            )
            .answer_run(
                &[
                    "C:\\Path\\To\\credentials.cmd",
                    "parameterWithoutSpaces",
                    "parameter with spaces",
                ],
                stdout,
            )
    }

    #[test]
    fn credential_process_quoting_splits_argv() {
        // AWS's Windows example: three elements.
        assert_eq!(
            split_command(PROCESS_LINE).unwrap(),
            vec![
                "C:\\Path\\To\\credentials.cmd",
                "parameterWithoutSpaces",
                "parameter with spaces"
            ]
        );
        assert_eq!(
            split_command("  /opt/bin/creds   --profile  x ").unwrap(),
            vec!["/opt/bin/creds", "--profile", "x"]
        );
        assert_eq!(
            split_command("tool \"\" a\"b c\"d").unwrap(),
            vec!["tool", "", "ab cd"]
        );
        assert!(split_command("").unwrap().is_empty());
        assert_eq!(
            split_command("\"C:\\Program Files\\tool.exe").unwrap_err(),
            "a quotation mark has no closing pair"
        );
    }

    #[test]
    fn credential_process_json_version_and_expiry() {
        let w = World::new();
        let p = provider(AwsSource::Profile("proc".to_owned()));
        let env = process_env(ok(r#"{"Version": 1, "AccessKeyId": "AKIDPROC",
                "SecretAccessKey": "s", "SessionToken": "proc-token",
                "Expiration": "2015-08-30T13:36:00Z", "AccountId": "123456789012"}"#));
        let cx = w.ctx(&env, NOW);
        assert_eq!(signed_with(&p, &cx).unwrap(), "AKIDPROC");
        assert_eq!(token_of(&p, &cx).as_deref(), Some("proc-token"));
        // Started without a shell, as split; and only once: the answer is
        // kept until shortly before 13:36.
        assert_eq!(env.ran().len(), 1);
        let kept = w
            .helpers
            .creds
            .get_fresh(&super::super::aws_cache_key(&p, &p_source(&p)), NOW, 0)
            .unwrap();
        assert_eq!(kept.expires_at, Some(NOW + 3600));
        assert!(kept.from_cache_source);

        // No Expiration: long-term, kept with no expiry.
        let w = World::new();
        let env = process_env(ok(
            r#"{"Version": 1, "AccessKeyId": "AKIDLONG", "SecretAccessKey": "s"}"#,
        ));
        let cx = w.ctx(&env, NOW);
        assert_eq!(signed_with(&p, &cx).unwrap(), "AKIDLONG");
        assert_eq!(token_of(&p, &cx), None);
        let kept = w
            .helpers
            .creds
            .get_fresh(
                &super::super::aws_cache_key(&p, &p_source(&p)),
                u64::MAX - 1,
                0,
            )
            .unwrap();
        assert_eq!(kept.expires_at, None);
        assert_eq!(env.ran().len(), 1);

        // What is refused, and how it reads.
        for (stdout, why) in [
            (
                r#"{"Version": 2, "AccessKeyId": "A", "SecretAccessKey": "s"}"#,
                "printed Version 2; OpenStation reads Version 1, the one AWS documents",
            ),
            (
                r#"{"Version": "1", "AccessKeyId": "A", "SecretAccessKey": "s"}"#,
                "printed a Version that is not the number 1",
            ),
            (
                r#"{"AccessKeyId": "A", "SecretAccessKey": "s"}"#,
                "printed no Version (AWS requires Version 1)",
            ),
            (
                r#"{"Version": 1, "SecretAccessKey": "s"}"#,
                "printed no AccessKeyId",
            ),
            (
                r#"{"Version": 1, "AccessKeyId": "A"}"#,
                "printed no SecretAccessKey",
            ),
            (
                r#"{"Version": 1, "AccessKeyId": "A", "SecretAccessKey": "s", "Expiration": "soon"}"#,
                "printed an Expiration that is not an RFC 3339 time",
            ),
            (
                r#"{"Version": 1, "AccessKeyId": "A", "SecretAccessKey": "s", "Expiration": "2015-08-30T12:36:00Z"}"#,
                "printed credentials that have already expired",
            ),
            (
                "SECRET-LOOKING OUTPUT",
                "did not print the JSON AWS describes (Version, AccessKeyId, SecretAccessKey)",
            ),
        ] {
            let w = World::new();
            let env = process_env(ok(stdout));
            let m = failed(signed_with(&p, &w.ctx(&env, NOW)));
            assert_eq!(
                m,
                format!("the credential_process program credentials.cmd of AWS profile proc {why}")
            );
            assert!(!m.contains("SECRET-LOOKING"));
        }
    }

    fn p_source(p: &Provider) -> AwsSource {
        match &p.auth {
            Auth::AwsSigV4 { source, .. } => source.clone(),
            other => panic!("{other:?}"),
        }
    }

    /// Files from a [`MapEnv`]; every program fails to start with the
    /// sentence `process::run_limited` writes, which names the program as
    /// written.
    struct CannotStart(MapEnv);

    impl Env for CannotStart {
        fn var(&self, name: &str) -> Option<String> {
            self.0.var(name)
        }
        fn home(&self) -> Option<PathBuf> {
            self.0.home()
        }
        fn read(&self, path: &Path) -> Option<String> {
            self.0.read(path)
        }
        fn write_atomic(&self, path: &Path, text: &str) -> Result<(), String> {
            self.0.write_atomic(path, text)
        }
        fn run(&self, argv: &[String], _shell: bool) -> Result<CmdOut, String> {
            let program = argv.first().cloned().unwrap_or_default();
            Err(format!("{program} could not start: program not found"))
        }
    }

    #[test]
    fn credential_process_errors_show_the_file_name_not_the_folder() {
        let p = provider(AwsSource::Profile("proc".to_owned()));
        let w = World::new();
        let env = CannotStart(MapEnv::empty().with_home(home()).with_file(
            config_path(),
            "[profile proc]\ncredential_process = /opt/private-team/get-creds --account 1\n",
        ));
        let m = failed(signed_with(&p, &w.ctx(&env, NOW)));
        assert_eq!(
            m,
            "the credential_process program get-creds of AWS profile proc could not be run: \
             get-creds could not start: program not found"
        );
        assert!(!m.contains("private-team") && !m.contains("--account"));
        // A program named without a folder reads as written.
        let env = CannotStart(MapEnv::empty().with_home(home()).with_file(
            config_path(),
            "[profile proc]\ncredential_process = get-creds\n",
        ));
        assert_eq!(
            failed(signed_with(&p, &w.ctx(&env, NOW))),
            "the credential_process program get-creds of AWS profile proc could not be run: \
             get-creds could not start: program not found"
        );
    }

    #[test]
    fn credential_process_failure_says_why() {
        let p = provider(AwsSource::Profile("proc".to_owned()));
        // A non-zero exit: the profile, the program and what to do; never
        // its error text.
        let w = World::new();
        let env = process_env(CmdOut {
            status_ok: false,
            stdout: "partial secret-ish".to_owned(),
            stderr_first_line: "token sk-SECRET expired".to_owned(),
        });
        let m = failed(signed_with(&p, &w.ctx(&env, NOW)));
        assert_eq!(
            m,
            "the credential_process program credentials.cmd of AWS profile proc reported an \
             error. Run it in a terminal to see its message"
        );
        assert!(!m.contains("SECRET") && !m.contains("secret-ish"));
        assert!(
            w.helpers
                .creds
                .get_fresh(&super::super::aws_cache_key(&p, &p_source(&p)), NOW, 0)
                .is_none(),
            "nothing is kept after a failure"
        );
        // It cannot be started (here: verification runs start nothing).
        let env = MapEnv::empty().with_home(home()).with_file(
            config_path(),
            "[profile proc]\ncredential_process = /opt/tools/get-creds --account 1\n",
        );
        let m = failed(signed_with(&p, &w.ctx(&env, NOW)));
        assert_eq!(
            m,
            "the credential_process program get-creds of AWS profile proc could not be run: \
             commands are not run in verification runs"
        );
        assert_eq!(
            env.ran(),
            vec![vec!["/opt/tools/get-creds", "--account", "1"]]
        );
        // Lines AWS's rules do not allow are refused before anything runs.
        for (line, why) in [
            (
                "\"C:\\Program Files\\tool.exe",
                "the credential_process setting of AWS profile proc cannot be read: a quotation \
                 mark has no closing pair",
            ),
            (
                "~/bin/creds",
                "the credential_process setting of AWS profile proc starts with ~: write the full \
                 path of the program (AWS: \"Don't specify the home folder as ~\")",
            ),
            (
                "\"\" --flag",
                "the credential_process setting of AWS profile proc is empty",
            ),
        ] {
            let env = MapEnv::empty().with_home(home()).with_file(
                config_path(),
                &format!("[profile proc]\ncredential_process = {line}\n"),
            );
            assert_eq!(failed(signed_with(&p, &w.ctx(&env, NOW))), why);
            assert!(env.ran().is_empty());
        }
    }

    #[test]
    fn role_profiles_point_to_the_aws_cli() {
        let w = World::new();
        let env = MapEnv::empty().with_home(home()).with_file(
            config_path(),
            "[profile admin]\nrole_arn = arn:aws:iam::123456789012:role/Admin\n\
             source_profile = default\n\
             [profile ci]\nweb_identity_token_file = /tmp/t\nrole_arn = arn:aws:iam::1:role/Ci\n\
             [profile ec2]\ncredential_source = Ec2InstanceMetadata\n\
             [profile console]\nlogin_session = arn:aws:sts::1:assumed-role/x\n\
             [profile empty]\nregion = us-east-1\n",
        );
        let cx = w.ctx(&env, NOW);
        for name in ["admin", "ci", "ec2", "console"] {
            let m = missing(signed_with(
                &provider(AwsSource::Profile(name.to_owned())),
                &cx,
            ));
            assert_eq!(
                m,
                format!(
                    "AWS profile {name} assumes a role or uses `aws login`; choose \"through \
                     the AWS CLI\" (aws-cli:{name})"
                )
            );
        }
        let m = missing(signed_with(
            &provider(AwsSource::Profile("empty".to_owned())),
            &cx,
        ));
        assert!(m.contains("has no keys"), "{m}");
        // Half a key pair is a mistake to fix, not a reason to look further.
        let env = MapEnv::empty().with_home(home()).with_file(
            credentials_path(),
            "[half]\naws_access_key_id = AKIDHALF\ncredential_process = /bin/never\n",
        );
        let m = failed(signed_with(
            &provider(AwsSource::Profile("half".to_owned())),
            &w.ctx(&env, NOW),
        ));
        assert!(m.contains("aws_secret_access_key is missing"), "{m}");
        assert!(env.ran().is_empty(), "no program ran for any of them");
    }

    fn cli_argv(profile: &str) -> Vec<&str> {
        vec![
            "aws",
            "configure",
            "export-credentials",
            "--profile",
            profile,
            "--format",
            "process",
        ]
    }

    #[test]
    fn aws_cli_source_reads_export_credentials() {
        let w = World::new();
        let p = provider(AwsSource::Cli("admin".to_owned()));
        let env = MapEnv::empty().answer_run(
            &cli_argv("admin"),
            ok(
                r#"{"Version": 1, "AccessKeyId": "ASIACLI", "SecretAccessKey": "s",
                  "SessionToken": "cli-token", "Expiration": "2015-08-30T12:51:00+00:00"}"#,
            ),
        );
        let cx = w.ctx(&env, NOW);
        assert_eq!(signed_with(&p, &cx).unwrap(), "ASIACLI");
        assert_eq!(token_of(&p, &cx).as_deref(), Some("cli-token"));
        // Asked once (the CLI reads its own files; OpenStation reads none
        // for this source), started directly with these arguments.
        let want: Vec<Vec<String>> =
            vec![cli_argv("admin").iter().map(|s| (*s).to_owned()).collect()];
        assert_eq!(env.ran(), want);
        // Refused by the provider: forgotten, so the CLI is asked again.
        assert!(forget(&p, &cx));
        assert_eq!(signed_with(&p, &cx).unwrap(), "ASIACLI");
        assert_eq!(env.ran().len(), 2);

        // The CLI fails, or is not there.
        let w = World::new();
        let env = MapEnv::empty().answer_run(
            &cli_argv("admin"),
            CmdOut {
                status_ok: false,
                stdout: String::new(),
                stderr_first_line: "The SSO session has expired sk-SECRET".to_owned(),
            },
        );
        let m = failed(signed_with(&p, &w.ctx(&env, NOW)));
        assert_eq!(
            m,
            "the AWS CLI could not give credentials for profile admin. Run `aws configure \
             export-credentials --profile admin` in a terminal to see why"
        );
        let m = failed(signed_with(&p, &w.ctx(&MapEnv::empty(), NOW)));
        assert_eq!(
            m,
            "the AWS CLI could not be run for profile admin: commands are not run in \
             verification runs. Install the AWS CLI, or choose another source"
        );
        let env = MapEnv::empty().answer_run(&cli_argv("admin"), ok("{\"Version\": 1}"));
        assert_eq!(
            failed(signed_with(&p, &w.ctx(&env, NOW))),
            "the AWS CLI printed no AccessKeyId for profile admin"
        );
        // A name the CLI would read as an option is not passed to it.
        let odd = MapEnv::empty();
        let m = failed(signed_with(
            &provider(AwsSource::Cli("--debug".to_owned())),
            &w.ctx(&odd, NOW),
        ));
        assert!(m.contains("not a profile name"), "{m}");
        assert!(odd.ran().is_empty());
    }

    #[test]
    fn stored_key_pair_signs() {
        let w = World::new();
        let p = provider(AwsSource::Stored);
        let env = MapEnv::empty()
            .with_var("AWS_ACCESS_KEY_ID", "AKIDENVIRONMENT")
            .with_var("AWS_SECRET_ACCESS_KEY", "e");
        let cx = w.ctx(&env, NOW);
        assert!(missing(signed_with(&p, &cx)).contains("no AWS key pair is kept for bedrock"));
        w.store
            .set(
                &key_name("bedrock"),
                r#"{"access_key_id":"AKIDKEPT","secret_access_key":"kept","session_token":"kept-token"}"#,
            )
            .unwrap();
        // The kept pair, never the environment's keys.
        assert_eq!(signed_with(&p, &cx).unwrap(), "AKIDKEPT");
        assert_eq!(token_of(&p, &cx).as_deref(), Some("kept-token"));
        assert!(!forget(&p, &cx), "a kept pair is not tried again");
    }

    #[test]
    fn role_credentials_refresh_before_expiry() {
        let w = World::new();
        let p = provider(AwsSource::Cli("admin".to_owned()));
        let expiry = NOW + 3600;
        let env = MapEnv::empty().answer_run(
            &cli_argv("admin"),
            ok(
                r#"{"Version": 1, "AccessKeyId": "ASIAROLE", "SecretAccessKey": "s",
                  "SessionToken": "t", "Expiration": "2015-08-30T13:36:00Z"}"#,
            ),
        );
        assert_eq!(signed_with(&p, &w.ctx(&env, NOW)).unwrap(), "ASIAROLE");
        assert_eq!(env.ran().len(), 1);
        // Six minutes before it runs out: still kept.
        signed_with(&p, &w.ctx(&env, expiry - 6 * 60)).unwrap();
        assert_eq!(env.ran().len(), 1);
        // Exactly at the margin, and past it: the CLI is asked again.
        signed_with(&p, &w.ctx(&env, expiry - REFRESH_MARGIN_S)).unwrap();
        assert_eq!(env.ran().len(), 2);
        // The new answer has the same expiry, so the next request inside the
        // margin asks again too (here it is one minute past the margin).
        signed_with(&p, &w.ctx(&env, expiry - REFRESH_MARGIN_S + 60)).unwrap();
        assert_eq!(env.ran().len(), 3);
        // Past the expiry the old answer is refused outright.
        let m = failed(signed_with(&p, &w.ctx(&env, expiry)));
        assert!(m.contains("already expired"), "{m}");
    }

    #[test]
    fn profiles_list_has_no_secrets() {
        let env = MapEnv::empty()
            .with_home(home())
            .with_file(
                config_path(),
                "[default]\nregion = us-east-1\n\
                 [profile dev]\nregion = eu-west-1\ncredential_process = /bin/creds --key SECRETARG\n\
                 [profile admin]\nrole_arn = arn:aws:iam::1:role/A\nsource_profile = default\n\
                 [profile console]\nlogin_session = arn:aws:sts::1:x\n\
                 [profile corp]\nsso_session = corp\n\
                 [sso-session corp]\nsso_region = us-east-1\n\
                 [profile old]\nsso_start_url = https://example.awsapps.com/start\n\
                 [services s]\n",
            )
            .with_file(
                credentials_path(),
                "[default]\naws_access_key_id = AKIDDEFAULTSECRET\n\
                 aws_secret_access_key = wJalrSECRET\naws_session_token = TOKENSECRET\n\
                 [ops]\naws_access_key_id = AKIDOPS\naws_secret_access_key = OPSSECRET\n\
                 [profile notone]\n",
            );
        let list = profiles(&env);
        let rows: Vec<_> = list
            .iter()
            .map(|p| (p.name.as_str(), p.how.label(), p.region.as_deref()))
            .collect();
        let want: Vec<(&str, String, Option<&str>)> = vec![
            ("default", "keys".into(), Some("us-east-1")),
            ("dev", "process".into(), Some("eu-west-1")),
            ("admin", "role (through AWS CLI)".into(), None),
            ("console", "aws login (through AWS CLI)".into(), None),
            ("corp", "sso-session corp".into(), None),
            ("old", "sso (legacy)".into(), None),
            ("ops", "keys".into(), None),
        ];
        assert_eq!(rows, want);
        let text = format!("{list:?}");
        for secret in [
            "SECRET",
            "AKIDDEFAULT",
            "wJalr",
            "TOKEN",
            "AKIDOPS",
            "/bin/creds",
        ] {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
        assert!(env.ran().is_empty(), "listing runs nothing");
        assert!(profiles(&MapEnv::empty()).is_empty());
    }
}
