//! Azure: a token from the Azure CLI for [`Auth::AzureCli`], and the
//! addresses of an Azure resource for the Azure OpenAI and Claude in
//! Microsoft Foundry presets.
//!
//! The token comes from `az account get-access-token --resource <resource>
//! -o json` (the command Anthropic's Foundry page shows, with JSON output in
//! place of `--query accessToken -o tsv`), whose answer holds `accessToken`
//! and `expires_on`, a POSIX time that Microsoft recommends over the local
//! `expiresOn`. The token is kept in [`super::CredCache`] until five minutes
//! before it runs out. The CLI is started directly (never through a shell),
//! with a time limit and a cap on what is read; what it prints never reaches
//! an error message or a log (docs/decisions.md, package M8-3b-7).
//!
//! [`Auth::AzureCli`]: crate::providers::Auth::AzureCli

use super::{AuthCtx, Cached, Cred, REFRESH_MARGIN_S, RunLimits, SignInError};
use crate::http::HttpRequest;
use crate::providers::{KeyPlace, Provider};
use serde_json::Value;
use std::time::Duration;

/// The Microsoft Entra resource of Azure OpenAI and of Claude in Microsoft
/// Foundry: Microsoft's Entra scope for the v1 API is
/// `https://ai.azure.com/.default`, and Anthropic's Foundry page asks the
/// Azure CLI for `--resource https://ai.azure.com`.
pub const AI_RESOURCE: &str = "https://ai.azure.com";

/// The longest the Azure CLI may take to answer.
// ASSUMPTION: OpenStation's choice. Microsoft documents no answer time; the
// CLI starts a Python program and may renew its own sign-in on the way.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(60);

/// The most bytes read from each of the CLI's outputs (its answer is one
/// small JSON object).
// ASSUMPTION: OpenStation's choice, far above the size of an answer with a
// token in it.
pub const MAX_OUTPUT: usize = 64 * 1024;

/// How long a token is used when the answer gives no readable `expires_on`.
// ASSUMPTION: brief A-c17 ("fall back to now + 5 min if missing"). With the
// five-minute refresh margin such a token serves the request at hand and
// the CLI is asked again for the next one.
const NO_EXPIRY_S: u64 = 5 * 60;

/// The resource is an `https://` address made only of letters, digits and
/// `-` `.` `_` `~` `:` `/`, with a host. It is the one value of the CLI's
/// command line that comes from the settings; on Windows the CLI is a `.cmd`
/// program, which the system runs through `cmd.exe`, so quotes, spaces,
/// `%`, `&` and the like are refused before anything starts.
///
/// # Errors
/// What is wrong, as a sentence for the user.
pub fn check_resource(resource: &str) -> Result<(), String> {
    let bad = |why: &str| {
        Err(format!(
            "the Azure resource {resource:?} cannot be used: {why} (the resource of Azure OpenAI \
             and Claude in Microsoft Foundry is {AI_RESOURCE})"
        ))
    };
    if resource.is_empty() {
        return bad("it is empty");
    }
    let Some(rest) = resource.strip_prefix("https://") else {
        return bad("it does not start with https://");
    };
    if !rest
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~' | ':' | '/'))
    {
        return bad("only letters, digits and - . _ ~ : / are allowed in it");
    }
    if !rest.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return bad("it names no host");
    }
    match crate::http::Url::parse(resource) {
        Ok(u) if !u.host.is_empty() => Ok(()),
        _ => bad("it is not an address"),
    }
}

/// The command line asked of the Azure CLI for a token for `resource`.
#[must_use]
pub fn command(resource: &str) -> Vec<String> {
    [
        "az",
        "account",
        "get-access-token",
        "--resource",
        resource,
        "-o",
        "json",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

/// The name a provider's Azure CLI token is cached under.
fn cache_key(p: &Provider, resource: &str) -> String {
    format!("azure-cli:{}:{resource}", p.id)
}

/// The token in the CLI's answer and when it runs out (seconds since 1970):
/// `accessToken` and `expires_on` (a number or a string of digits; missing
/// or unreadable: [`NO_EXPIRY_S`] from `now`). The error says what is wrong
/// without quoting the answer.
fn parse_answer(stdout: &str, now: u64) -> Result<(String, u64), &'static str> {
    let v: Value = serde_json::from_str(stdout.trim()).map_err(|_| "it is not JSON")?;
    let token = v
        .get("accessToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or("it holds no accessToken")?;
    if token.chars().any(char::is_control) || token.contains(' ') {
        return Err("its accessToken is not a single word");
    }
    // ASSUMPTION: brief A-c17. Microsoft's page says `expires_on` is a POSIX
    // time but not whether the JSON holds it as a number or a string.
    let expires_on = match v.get("expires_on") {
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(s)) => s.trim().parse::<u64>().ok(),
        _ => None,
    };
    Ok((
        token.to_owned(),
        expires_on.unwrap_or_else(|| now.saturating_add(NO_EXPIRY_S)),
    ))
}

/// The provider's token for `resource`: kept while more than five minutes
/// are left, else asked of the Azure CLI.
///
/// # Errors
/// The resource is refused, the CLI cannot run or answer in time, it fails
/// (the user must run `az login`) or its answer cannot be read.
pub fn token(p: &Provider, resource: &str, ctx: &AuthCtx<'_>) -> Result<String, SignInError> {
    let resource = resource.trim();
    check_resource(resource).map_err(SignInError::Missing)?;
    let key = cache_key(p, resource);
    if let Some(Cached {
        value: Cred::Token(t),
        ..
    }) = ctx.helpers.creds.get_fresh(&key, ctx.now, REFRESH_MARGIN_S)
    {
        return Ok(t);
    }
    let limits = RunLimits {
        timeout: RUN_TIMEOUT,
        max_output: MAX_OUTPUT,
        cancel: Some(ctx.cancel),
    };
    let out = ctx
        .env
        .run_limited(&command(resource), &limits)
        .map_err(|e| {
            SignInError::Failed(format!(
                "the Azure CLI gave no token for {}: {e}. Check that the Azure CLI is installed \
                 and signed in (`az login`), then try again",
                p.id
            ))
        })?;
    if !out.status_ok {
        // What it printed is left out on purpose: it may hold a secret.
        return Err(SignInError::Expired {
            what: format!(
                "Azure CLI sign-in failed for {resource} (az ended with an error; what it \
                 printed is not shown)"
            ),
            fix: "Run `az login`, then try again".to_owned(),
        });
    }
    let (token, expires_at) = parse_answer(&out.stdout, ctx.now).map_err(|why| {
        SignInError::Failed(format!(
            "the Azure CLI's answer for {} cannot be read: {why}. Update the Azure CLI, then \
             try again",
            p.id
        ))
    })?;
    ctx.helpers.creds.put(
        &key,
        Cached {
            value: Cred::Token(token.clone()),
            expires_at: Some(expires_at),
            from_cache_source: true,
        },
    );
    Ok(token)
}

/// Sign `req` in with the provider's Azure CLI token
/// (`Authorization: Bearer`, as Microsoft and Anthropic show it).
///
/// # Errors
/// See [`token`].
pub fn apply(
    p: &Provider,
    resource: &str,
    req: &mut HttpRequest,
    ctx: &AuthCtx<'_>,
) -> Result<(), SignInError> {
    let token = token(p, resource, ctx)?;
    req.headers.push(KeyPlace::Bearer.header(&token));
    Ok(())
}

/// After the provider refused the token: drop it, so the CLI is asked
/// again. `true` when one was kept.
pub fn forget(p: &Provider, resource: &str, ctx: &AuthCtx<'_>) -> bool {
    ctx.helpers
        .creds
        .remove(&cache_key(p, resource.trim()))
        .is_some_and(|c| c.from_cache_source)
}

/// An Azure resource name: letters, digits and hyphens (brief §10).
fn resource_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        Ok(name)
    } else {
        Err(format!(
            "the Azure resource name {name:?} cannot be used: only lower-case letters, digits \
             and hyphens (the name in the resource's address)"
        ))
    }
}

/// The base address of an Azure OpenAI resource's v1 API:
/// `https://<name>.openai.azure.com/openai/v1` (requests go to
/// `/openai/v1/responses`; Microsoft's v1 API needs no `api-version`).
///
/// # Errors
/// The name is not a resource name.
pub fn openai_base_url(name: &str) -> Result<String, String> {
    Ok(format!(
        "https://{}.openai.azure.com/openai/v1",
        resource_name(name)?
    ))
}

/// The base address of Claude in a Microsoft Foundry resource:
/// `https://<name>.services.ai.azure.com/anthropic` (requests go to
/// `/anthropic/v1/messages`).
///
/// # Errors
/// The name is not a resource name.
pub fn foundry_base_url(name: &str) -> Result<String, String> {
    Ok(format!(
        "https://{}.services.ai.azure.com/anthropic",
        resource_name(name)?
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::auth::{CmdOut, Env, MapEnv};
    use crate::chat::{ChatRequest, Message};
    use crate::http::Unavailable;
    use crate::providers::{Auth, Kind, presets};
    use crate::secrets::{Helpers, MemoryStore, SecretStore, key_name};
    use std::sync::atomic::AtomicBool;

    const NOW: u64 = 1_800_000_000;

    fn ctx<'a>(
        store: &'a MemoryStore,
        helpers: &'a Helpers,
        env: &'a dyn Env,
        cancel: &'a AtomicBool,
        now: u64,
    ) -> AuthCtx<'a> {
        AuthCtx {
            secrets: store,
            helpers,
            transport: &Unavailable,
            env,
            now,
            cancel,
        }
    }

    fn preset(id: &str) -> Provider {
        presets()
            .into_iter()
            .map(|p| p.provider)
            .find(|p| p.id == id)
            .unwrap()
    }

    fn with_cli(id: &str) -> Provider {
        let mut p = preset(id);
        p.auth = Auth::AzureCli {
            resource: AI_RESOURCE.to_owned(),
        };
        p
    }

    fn answer(stdout: &str) -> CmdOut {
        CmdOut {
            status_ok: true,
            stdout: stdout.to_owned(),
            stderr_first_line: String::new(),
        }
    }

    fn az_env(stdout: &str) -> MapEnv {
        let argv = command(AI_RESOURCE);
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        MapEnv::empty().answer_run(&argv, answer(stdout))
    }

    /// What a limited run was asked with: time limit, cap, and the address
    /// of the Stop flag.
    type SeenLimits = (Duration, usize, Option<usize>);

    /// [`MapEnv`] that also records the limits of every limited run and,
    /// with `press_stop`, presses Stop during the run (as the user would
    /// while the CLI is slow) and gives up as `SystemEnv` does.
    struct LimitsEnv {
        inner: MapEnv,
        seen: std::sync::Mutex<Vec<SeenLimits>>,
        press_stop: bool,
    }

    impl LimitsEnv {
        fn new(inner: MapEnv, press_stop: bool) -> Self {
            Self {
                inner,
                seen: std::sync::Mutex::new(Vec::new()),
                press_stop,
            }
        }

        fn seen(&self) -> Vec<SeenLimits> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl Env for LimitsEnv {
        fn var(&self, name: &str) -> Option<String> {
            self.inner.var(name)
        }
        fn home(&self) -> Option<std::path::PathBuf> {
            self.inner.home()
        }
        fn read(&self, path: &std::path::Path) -> Option<String> {
            self.inner.read(path)
        }
        fn write_atomic(&self, path: &std::path::Path, text: &str) -> Result<(), String> {
            self.inner.write_atomic(path, text)
        }
        fn run(&self, argv: &[String], shell: bool) -> Result<CmdOut, String> {
            self.inner.run(argv, shell)
        }
        fn run_limited(&self, argv: &[String], limits: &RunLimits<'_>) -> Result<CmdOut, String> {
            self.seen.lock().unwrap().push((
                limits.timeout,
                limits.max_output,
                limits.cancel.map(|c| std::ptr::from_ref(c) as usize),
            ));
            if self.press_stop {
                if let Some(c) = limits.cancel {
                    c.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                return Err(format!("{} was stopped", argv[0]));
            }
            self.inner.run_limited(argv, limits)
        }
    }

    /// The request a provider sends for "hi", signed in.
    fn signed_request(p: &Provider, cx: &AuthCtx<'_>) -> Result<HttpRequest, SignInError> {
        let msgs = [Message::user("hi")];
        let mut r = crate::providers::request(
            p,
            &ChatRequest {
                model: &p.model,
                system: "",
                messages: &msgs,
                tools: &[],
                max_output: 100,
                effort: None,
            },
        );
        crate::auth::apply(p, &mut r, cx)?;
        Ok(r)
    }

    fn header<'r>(r: &'r HttpRequest, name: &str) -> Option<&'r str> {
        r.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn azure_cli_token_and_expires_on() {
        // The command Anthropic's Foundry page shows, answering JSON.
        assert_eq!(
            command(AI_RESOURCE),
            [
                "az",
                "account",
                "get-access-token",
                "--resource",
                "https://ai.azure.com",
                "-o",
                "json"
            ]
        );
        // `expires_on` as a number and as a string; other fields ignored.
        assert_eq!(
            parse_answer(
                r#"{"accessToken":"tok-1","expiresOn":"2027-01-15 10:00:00.000000","expires_on":1800003600,"tokenType":"Bearer"}"#,
                NOW
            ),
            Ok(("tok-1".to_owned(), 1_800_003_600))
        );
        assert_eq!(
            parse_answer(
                "\r\n{\"accessToken\": \" tok-2 \", \"expires_on\": \"1800001234\"}\r\n",
                NOW
            ),
            Ok(("tok-2".to_owned(), 1_800_001_234))
        );
        // Missing or unreadable: five minutes from now.
        for text in [
            r#"{"accessToken":"t"}"#,
            r#"{"accessToken":"t","expires_on":"soon"}"#,
            r#"{"accessToken":"t","expires_on":-5}"#,
        ] {
            assert_eq!(parse_answer(text, NOW), Ok(("t".to_owned(), NOW + 300)));
        }
        // What cannot be used, said without quoting the answer.
        assert_eq!(
            parse_answer("ERROR: tok-secret", NOW),
            Err("it is not JSON")
        );
        assert_eq!(
            parse_answer(r#"{"token":"tok-secret"}"#, NOW),
            Err("it holds no accessToken")
        );
        assert_eq!(
            parse_answer(r#"{"accessToken":"  "}"#, NOW),
            Err("it holds no accessToken")
        );
        assert_eq!(
            parse_answer(r#"{"accessToken":"a\r\nX-Evil: 1"}"#, NOW),
            Err("its accessToken is not a single word")
        );
        // Through the sign-in step: the token as Bearer, cached until then.
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let stop = AtomicBool::new(false);
        let env = LimitsEnv::new(
            az_env(r#"{"accessToken":"tok-cli","expires_on":"1800003600"}"#),
            false,
        );
        let p = with_cli("foundry-claude");
        let r = signed_request(&p, &ctx(&store, &helpers, &env, &stop, NOW)).unwrap();
        assert_eq!(header(&r, "authorization"), Some("Bearer tok-cli"));
        let kept = helpers
            .creds
            .get_fresh(&cache_key(&p, AI_RESOURCE), NOW, 0)
            .unwrap();
        assert_eq!(kept.expires_at, Some(1_800_003_600));
        assert!(kept.from_cache_source);
        assert_eq!(env.inner.ran(), vec![command(AI_RESOURCE)]);
        // Run with the time limit, the cap and this turn's Stop flag.
        assert_eq!(
            env.seen(),
            vec![(
                RUN_TIMEOUT,
                MAX_OUTPUT,
                Some(std::ptr::from_ref(&stop) as usize)
            )]
        );
    }

    #[test]
    fn stop_during_the_azure_cli_run_is_a_stop_not_a_sign_in_error() {
        use crate::client::{Client, TurnError};
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let stop = AtomicBool::new(false);
        let p = with_cli("foundry-claude");
        // Through the sign-in step: the run gives up, nothing is kept.
        let env = LimitsEnv::new(az_env(r#"{"accessToken":"t"}"#), true);
        let e = token(&p, AI_RESOURCE, &ctx(&store, &helpers, &env, &stop, NOW)).unwrap_err();
        assert!(
            matches!(&e, SignInError::Failed(m) if m.contains("az was stopped")),
            "{e:?}"
        );
        assert!(
            helpers
                .creds
                .get_fresh(&cache_key(&p, AI_RESOURCE), NOW, 0)
                .is_none()
        );
        // Through a turn: Stop pressed while the CLI runs ends the turn as
        // stopped, not as a sign-in failure telling the user to `az login`.
        let stop = AtomicBool::new(false);
        let env = LimitsEnv::new(az_env(r#"{"accessToken":"t"}"#), true);
        let c = Client {
            transport: &Unavailable,
            secrets: &store,
            helpers: &helpers,
            env: &env,
        };
        let msgs = [Message::user("hi")];
        let e = c
            .turn(
                &p,
                &ChatRequest {
                    model: &p.model,
                    system: "",
                    messages: &msgs,
                    tools: &[],
                    max_output: 100,
                    effort: None,
                },
                &stop,
                &mut |_| {},
            )
            .unwrap_err();
        assert!(matches!(e, TurnError::Cancelled), "{e:?}");
        assert_eq!(env.seen().len(), 1);
        // Without Stop, a failed run is still a sign-in failure.
        let stop = AtomicBool::new(false);
        let empty = MapEnv::empty();
        let c = Client {
            transport: &Unavailable,
            secrets: &store,
            helpers: &helpers,
            env: &empty,
        };
        let e = c
            .turn(
                &p,
                &ChatRequest {
                    model: &p.model,
                    system: "",
                    messages: &msgs,
                    tools: &[],
                    max_output: 100,
                    effort: None,
                },
                &stop,
                &mut |_| {},
            )
            .unwrap_err();
        assert!(
            matches!(&e, TurnError::SignIn(m) if m.contains("az login")),
            "{e:?}"
        );
    }

    #[test]
    fn stop_during_sign_in_inside_a_chain_is_a_stop_and_no_other_model_is_asked() {
        use crate::chat::Event;
        use crate::client::{Client, TurnError};
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let p = with_cli("foundry-claude");
        // A fallback that has its key and would be asked.
        let fallback = presets().remove(0).provider;
        store.set(&key_name(&fallback.id), "sk").unwrap();
        let msgs = [Message::user("hi")];
        // The transport refuses every request, so an entry that got as far
        // as sending would end the turn as a network error.
        let chain_turn = |env: &dyn Env, stop: &AtomicBool| {
            let c = Client {
                transport: &Unavailable,
                secrets: &store,
                helpers: &helpers,
                env,
            };
            let mut switched = 0;
            let r = c.turn_chain(
                &[p.clone(), fallback.clone()],
                &ChatRequest {
                    model: &p.model,
                    system: "",
                    messages: &msgs,
                    tools: &[],
                    max_output: 100,
                    effort: None,
                },
                stop,
                &mut |e| {
                    if matches!(e, Event::Fallback { .. }) {
                        switched += 1;
                    }
                },
            );
            (r.map(|_| ()), switched)
        };
        // Stop pressed while the Azure CLI runs for the first entry: the
        // turn is stopped; the chain does not take the stop for a failure
        // of that entry and go on to the next.
        let stop = AtomicBool::new(false);
        let env = LimitsEnv::new(az_env(r#"{"accessToken":"t"}"#), true);
        let (r, switched) = chain_turn(&env, &stop);
        assert_eq!(r, Err(TurnError::Cancelled));
        assert_eq!(switched, 0);
        assert_eq!(env.seen().len(), 1, "the CLI ran once");
        // Without Stop, a sign-in that fails ends the chain as a sign-in
        // failure, and no other model hides it either.
        let stop = AtomicBool::new(false);
        let (r, switched) = chain_turn(&MapEnv::empty(), &stop);
        assert!(
            matches!(&r, Err(TurnError::SignIn(m)) if m.contains("az login")),
            "{r:?}"
        );
        assert_eq!(switched, 0);
    }

    #[test]
    fn azure_cli_refreshes_before_expiry() {
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let stop = AtomicBool::new(false);
        let expires = NOW + 3600;
        let env = az_env(&format!(r#"{{"accessToken":"t","expires_on":{expires}}}"#));
        let p = with_cli("azure-openai");
        let ask = |now: u64| {
            token(&p, AI_RESOURCE, &ctx(&store, &helpers, &env, &stop, now)).unwrap();
            env.ran().len()
        };
        assert_eq!(ask(NOW), 1);
        assert_eq!(ask(NOW + 60), 1, "kept while fresh");
        // Six minutes before it runs out: still kept.
        assert_eq!(ask(expires - 6 * 60), 1);
        // Inside the five-minute margin: the CLI is asked again.
        assert_eq!(ask(expires - 5 * 60), 2);
        assert_eq!(ask(expires - 4 * 60), 3, "the answer runs out as soon");
        // Refused by the provider: forgotten, so the CLI is asked again.
        let cx = ctx(&store, &helpers, &env, &stop, NOW);
        token(&p, AI_RESOURCE, &cx).unwrap();
        let before = env.ran().len();
        assert!(crate::auth::forget(&p, &cx));
        assert!(!crate::auth::forget(&p, &cx), "nothing left to drop");
        token(&p, AI_RESOURCE, &cx).unwrap();
        assert_eq!(env.ran().len(), before + 1);
        // A token per provider: another one asks for its own.
        let mut other = p.clone();
        other.id = "azure-2".to_owned();
        token(&other, AI_RESOURCE, &cx).unwrap();
        assert_eq!(env.ran().len(), before + 2);
    }

    #[test]
    fn azure_cli_failure_says_az_login() {
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let stop = AtomicBool::new(false);
        let p = with_cli("foundry-claude");
        let argv = command(AI_RESOURCE);
        let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
        // The CLI fails: what it printed stays out of the message.
        let env = MapEnv::empty().answer_run(
            &argv,
            CmdOut {
                status_ok: false,
                stdout: "planted-stdout-secret".to_owned(),
                stderr_first_line: "ERROR: planted-stderr-secret".to_owned(),
            },
        );
        let e = signed_request(&p, &ctx(&store, &helpers, &env, &stop, NOW)).unwrap_err();
        assert!(
            matches!(&e, SignInError::Expired { fix, .. } if fix == "Run `az login`, then try again"),
            "{e:?}"
        );
        let text = e.to_string();
        assert!(text.contains("Azure CLI sign-in failed for https://ai.azure.com"));
        assert!(text.ends_with("Run `az login`, then try again."), "{text}");
        assert!(!text.contains("planted"), "{text}");
        assert!(
            helpers
                .creds
                .get_fresh(&cache_key(&p, AI_RESOURCE), NOW, 0)
                .is_none()
        );
        // The CLI cannot run (here: verification runs run nothing).
        let empty = MapEnv::empty();
        let e = token(&p, AI_RESOURCE, &ctx(&store, &helpers, &empty, &stop, NOW)).unwrap_err();
        assert!(
            matches!(&e, SignInError::Failed(m) if m.contains("the Azure CLI gave no token for foundry-claude")
                && m.contains("commands are not run in verification runs")
                && m.contains("az login")),
            "{e:?}"
        );
        // An answer that is not the expected JSON: not quoted.
        let garbled = az_env("planted-garbled-secret");
        let e = token(
            &p,
            AI_RESOURCE,
            &ctx(&store, &helpers, &garbled, &stop, NOW),
        )
        .unwrap_err();
        assert!(
            matches!(&e, SignInError::Failed(m) if m.contains("cannot be read: it is not JSON")),
            "{e:?}"
        );
        assert!(!e.to_string().contains("planted"));
    }

    #[test]
    fn azure_resource_with_quotes_is_refused() {
        for good in [
            "https://ai.azure.com",
            "https://cognitiveservices.azure.com/",
            "https://ai.azure.com:443/x_y~z",
        ] {
            assert_eq!(check_resource(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "https://ai.azure.com\" & calc",
            "https://ai.azure.com\"",
            "https://ai.azure.com'",
            "https://ai.azure.com x",
            "https://ai.azure.com&whoami",
            "https://ai.azure.com|x",
            "https://%PATH%",
            "https://ai.azure.com^x",
            "https://ai.azure.com\n",
            "http://ai.azure.com",
            "ai.azure.com",
            "https://",
            "https:///x",
            "https://-x",
        ] {
            assert!(check_resource(bad).is_err(), "{bad:?}");
        }
        assert!(
            check_resource("https://ai.azure.com\" & calc")
                .unwrap_err()
                .contains("only letters, digits and - . _ ~ : / are allowed")
        );
        // Refused before anything runs, also through the sign-in step.
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let stop = AtomicBool::new(false);
        let env = MapEnv::empty();
        let mut p = with_cli("azure-openai");
        p.auth = Auth::AzureCli {
            resource: "https://ai.azure.com\" & calc".to_owned(),
        };
        let e = signed_request(&p, &ctx(&store, &helpers, &env, &stop, NOW)).unwrap_err();
        assert!(matches!(&e, SignInError::Missing(m) if m.contains("cannot be used")));
        p.auth = Auth::AzureCli {
            resource: String::new(),
        };
        let e = signed_request(&p, &ctx(&store, &helpers, &env, &stop, NOW)).unwrap_err();
        assert!(e.to_string().contains("it is empty"), "{e}");
        assert!(env.ran().is_empty(), "nothing was run");
        // Resource names for the addresses.
        assert!(openai_base_url("My Resource").is_err());
        assert!(foundry_base_url("r1.evil.example/x").is_err());
        assert!(foundry_base_url("").is_err());
    }

    #[test]
    fn azure_openai_v1_request_with_api_key_header() {
        let p = preset("azure-openai");
        assert_eq!(p.kind, Kind::OpenAiResponses);
        assert_eq!(
            p.auth,
            Auth::StoredKey(KeyPlace::Header("api-key".to_owned()))
        );
        assert_eq!(
            openai_base_url(" my-resource ").unwrap(),
            p.base_url,
            "the preset's example address is the one a resource name gives"
        );
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let stop = AtomicBool::new(false);
        let env = MapEnv::empty();
        store.set(&key_name(&p.id), "azure-key-1").unwrap();
        let r = signed_request(&p, &ctx(&store, &helpers, &env, &stop, NOW)).unwrap();
        assert_eq!(r.method, "POST");
        assert_eq!(
            r.url,
            "https://my-resource.openai.azure.com/openai/v1/responses"
        );
        assert!(!r.url.contains("api-version"));
        assert_eq!(header(&r, "api-key"), Some("azure-key-1"));
        assert_eq!(header(&r, "authorization"), None);
        let body: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!(body["model"], "my-deployment", "the deployment's name");
        // Signed in through the Azure CLI instead: a Bearer token, no key.
        let p = with_cli("azure-openai");
        let env = az_env(r#"{"accessToken":"entra-1","expires_on":1800003600}"#);
        let r = signed_request(&p, &ctx(&store, &helpers, &env, &stop, NOW)).unwrap();
        assert_eq!(header(&r, "authorization"), Some("Bearer entra-1"));
        assert_eq!(header(&r, "api-key"), None);
    }

    #[test]
    fn foundry_claude_request_has_no_fallbacks_and_takes_x_api_key() {
        let p = preset("foundry-claude");
        assert_eq!(p.kind, Kind::Anthropic);
        assert_eq!(p.auth, Auth::StoredKey(KeyPlace::XApiKey));
        assert_eq!(foundry_base_url("my-resource").unwrap(), p.base_url);
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let stop = AtomicBool::new(false);
        let env = MapEnv::empty();
        store.set(&key_name(&p.id), "foundry-key-1").unwrap();
        let r = signed_request(&p, &ctx(&store, &helpers, &env, &stop, NOW)).unwrap();
        assert_eq!(
            r.url,
            "https://my-resource.services.ai.azure.com/anthropic/v1/messages"
        );
        assert_eq!(header(&r, "x-api-key"), Some("foundry-key-1"));
        assert_eq!(header(&r, "anthropic-version"), Some("2026-10-21"));
        assert_eq!(header(&r, "anthropic-beta"), None);
        let body: Value = serde_json::from_slice(&r.body).unwrap();
        assert!(body.get("fallbacks").is_none(), "{body}");
        assert_eq!(body["model"], "claude-opus-5-5");
        // The Azure CLI: Bearer, still no fallbacks.
        let p = with_cli("foundry-claude");
        let env = az_env(r#"{"accessToken":"entra-2","expires_on":1800003600}"#);
        let r = signed_request(&p, &ctx(&store, &helpers, &env, &stop, NOW)).unwrap();
        assert_eq!(header(&r, "authorization"), Some("Bearer entra-2"));
        assert_eq!(header(&r, "x-api-key"), None);
        let body: Value = serde_json::from_slice(&r.body).unwrap();
        assert!(body.get("fallbacks").is_none());
    }

    #[test]
    fn azure_cli_sign_in_round_trips_in_settings() {
        let p = with_cli("foundry-claude");
        let v = p.to_json();
        assert_eq!(v["auth"]["type"], "azure-cli");
        assert_eq!(v["auth"]["resource"], AI_RESOURCE);
        assert_eq!(Provider::from_json(&v).unwrap(), p);
        // No secret is written to the settings.
        assert!(!v.to_string().contains("token"));
    }

    #[test]
    fn a_refused_azure_token_is_asked_for_again_once() {
        use crate::client::Client;
        use crate::http::{HttpError, HttpHead, Transport};
        use std::sync::Mutex;
        // Two 401s at most, then the answer.
        struct Script(Mutex<Vec<u16>>, Mutex<Vec<HttpRequest>>);
        impl Transport for Script {
            fn send(
                &self,
                req: &HttpRequest,
                sink: &mut dyn FnMut(&[u8]) -> bool,
                _: &AtomicBool,
            ) -> Result<HttpHead, HttpError> {
                self.1.lock().unwrap().push(req.clone());
                let status = self.0.lock().unwrap().remove(0);
                let body: &[u8] = if status == 200 {
                    b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5,\"output_tokens\":1}}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hi\"}}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n"
                } else {
                    br#"{"error":{"code":"401","message":"token expired"}}"#
                };
                sink(body);
                Ok(HttpHead {
                    status,
                    headers: Vec::new(),
                })
            }
        }
        let now = crate::usage::now();
        let env = az_env(&format!(
            r#"{{"accessToken":"fresh","expires_on":{}}}"#,
            now + 3600
        ));
        let helpers = Helpers::default();
        let mut p = with_cli("foundry-claude");
        p.base_url = "http://127.0.0.1:9/anthropic".to_owned();
        // A token kept from before, which the provider refuses.
        helpers.creds.put(
            &cache_key(&p, AI_RESOURCE),
            Cached {
                value: Cred::Token("stale".to_owned()),
                expires_at: Some(now + 3600),
                from_cache_source: true,
            },
        );
        let t = Script(Mutex::new(vec![401, 200]), Mutex::new(Vec::new()));
        let store = MemoryStore::default();
        let c = Client {
            transport: &t,
            secrets: &store,
            helpers: &helpers,
            env: &env,
        };
        let msgs = [Message::user("hi")];
        let turn = c
            .turn(
                &p,
                &ChatRequest {
                    model: &p.model,
                    system: "",
                    messages: &msgs,
                    tools: &[],
                    max_output: 100,
                    effort: None,
                },
                &AtomicBool::new(false),
                &mut |_| {},
            )
            .unwrap();
        assert_eq!(turn.message.text(), "Hi");
        let sent = t.1.lock().unwrap().clone();
        assert_eq!(sent.len(), 2);
        assert_eq!(header(&sent[0], "authorization"), Some("Bearer stale"));
        assert_eq!(header(&sent[1], "authorization"), Some("Bearer fresh"));
        assert_eq!(env.ran().len(), 1, "the CLI was asked once, after the 401");
    }
}
