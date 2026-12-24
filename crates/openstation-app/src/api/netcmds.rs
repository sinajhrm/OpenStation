//! The network switches and what the network guard saw (M8-3c1):
//!
//! - `ai.enable on=`: "Use the assistant" (Preferences, AI providers). The
//!   assistant reaches its providers only while it is on; it works without
//!   a window too (a script switches it on and uses it in the same run);
//! - `api.serve on= port=`: the local API (Preferences, Automation); the
//!   window's preference, so refused without a window, and never offered
//!   to an AI client (an AI client must never open a listener);
//! - `net.report`: every connection, listener and program start of this
//!   session, allowed or refused (offered to AI clients: it reads only).
//!
//! Each switch hands the settings' switches to the network guard at once
//! ([`crate::settings::Settings::net_policy`]). The full story:
//! docs/decisions.md, package M8-3c1.

use super::{ApiError, Args, Ctx, Outcome};
use crate::i18n::{WorkText as W, tw};
use crate::settings::Settings;

/// Whether "Use the assistant" is on: the window's settings, else those on
/// disk (off when there are none).
pub(super) fn assistant_on(ctx: &Ctx<'_>) -> bool {
    match ctx.settings.as_deref() {
        Some(s) => s.ai_enabled(),
        None => crate::settings::default_store()
            .map(Settings::load)
            .is_some_and(|s| s.ai_enabled()),
    }
}

/// The refusal of a command that would reach a provider while the
/// assistant is off.
///
/// # Errors
/// When it is off: the sentence that says where to switch it on.
pub(super) fn need_assistant(ctx: &Ctx<'_>) -> Result<(), ApiError> {
    if assistant_on(ctx) {
        Ok(())
    } else {
        Err(ApiError::new(tw(W::AiOff)))
    }
}

/// `ai.enable`.
pub(super) fn ai_enable(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let on = a.flag_or("on", true)?;
    let policy = match ctx.settings.as_deref_mut() {
        Some(s) => {
            s.set_ai_enabled(on).map_err(ApiError::new)?;
            s.net_policy()
        }
        // Without a window: the settings on disk, as `ai.*` reads them.
        None => {
            let store = crate::settings::default_store().ok_or_else(|| {
                ApiError::new(
                    "there is no settings folder on this computer to keep the switch in \
                     (APPDATA on Windows, HOME elsewhere, is not set)",
                )
            })?;
            let mut s = Settings::load(store);
            s.set_ai_enabled(on).map_err(ApiError::new)?;
            s.net_policy()
        }
    };
    netguard::set_policy(policy);
    Ok(Outcome::say(if on {
        "the assistant is on: it may reach its AI providers over the network"
    } else {
        "the assistant is off: OpenStation opens no connection for it"
    }))
}

/// `api.serve`.
pub(super) fn api_serve(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let port = match a.text("port") {
        None => None,
        Some(v) => Some(
            crate::calc::eval_int(v)
                .and_then(|n| u16::try_from(n).ok())
                .filter(|p| *p >= 1024)
                .ok_or_else(|| {
                    ApiError::new(format!(
                        "port={v} is not a port from 1024 to 65535 (below 1024 needs an administrator)"
                    ))
                })?,
        ),
    };
    let on = a
        .call()
        .get("on")
        .map(|_| a.flag_or("on", true))
        .transpose()?;
    let s = super::aicmds::settings(ctx, "api.serve")?;
    if let Some(p) = port {
        s.set_api_port(p).map_err(ApiError::new)?;
    }
    // A port alone moves it and keeps it on or off; no argument switches
    // it on.
    let on = on.unwrap_or(port.is_none() || s.api_server());
    s.set_api_server(on).map_err(ApiError::new)?;
    netguard::set_policy(s.net_policy());
    Ok(Outcome::say(if on {
        format!(
            "the local API is on (127.0.0.1, port {}): programs on this computer may control OpenStation",
            s.api_port()
        )
    } else if s.mcp_server() {
        format!(
            "the local API is off; MCP for AI applications still listens on port {}",
            s.api_port()
        )
    } else {
        "the local API is off".to_owned()
    }))
}

/// `net.report`.
pub(super) fn net_report(_: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let list = netguard::attempts();
    let allowed = list.iter().filter(|a| a.allowed).count();
    let p = netguard::policy();
    let on = |b: bool| if b { "on" } else { "off" };
    let mut rows = vec![format!(
        "switches: assistant {}, local API {}, MCP {}",
        on(p.assistant),
        on(p.local_api),
        on(p.mcp)
    )];
    rows.extend(list.iter().map(netguard::Attempt::row));
    Ok(Outcome {
        message: if list.is_empty() {
            "no network attempt in this session".to_owned()
        } else {
            format!(
                "{} network attempt(s) in this session: {allowed} allowed, {} refused",
                list.len(),
                list.len() - allowed
            )
        },
        rows,
        reloaded: false,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use crate::agent::{is_reading, spec_of, tool_name};
    use crate::api::{self, Call, Ctx};
    use crate::hook::AppAutomation;
    use crate::i18n::{WorkText as W, tw};
    use crate::settings::Settings;
    use crate::state::AppState;

    fn run(ctx: &mut Ctx<'_>, line: &str) -> Result<api::Outcome, api::ApiError> {
        api::run(ctx, &Call::parse(line).unwrap())
    }

    #[test]
    fn api_serve_is_refused_headless_and_hidden_from_ai_clients() {
        let mut app = AppAutomation::new(AppState::demo());
        // Without a window: the preference is the window's.
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        let e = run(&mut ctx, "api.serve on=true").unwrap_err();
        assert_eq!(
            e.message,
            "api.serve changes the window's preferences (open OpenStation)"
        );
        // With the window's settings (in memory here): a port alone moves
        // it and keeps it off, no argument switches it on, on=false off.
        let mut s = Settings::in_memory();
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut s),
        };
        let o = run(&mut ctx, "api.serve port=48000").unwrap();
        assert_eq!(o.message, "the local API is off");
        let o = run(&mut ctx, "api.serve").unwrap();
        assert!(o.message.contains("port 48000"), "{}", o.message);
        run(&mut ctx, "api.serve on=false").unwrap();
        let e = run(&mut ctx, "api.serve port=80").unwrap_err();
        assert!(
            e.message.starts_with("port=80 is not a port"),
            "{}",
            e.message
        );
        assert!(run(&mut ctx, "api.serve port=70000").is_err());
        assert!(!s.api_server());
        assert_eq!(s.api_port(), 48000);
        assert!(!s.net_policy().local_api);
        // AI clients never see the switches; the report is theirs to read.
        for name in ["api.serve", "ai.enable"] {
            assert!(api::find(name).is_some(), "{name}");
            assert!(spec_of(&tool_name(name)).is_none(), "{name}");
        }
        let report = spec_of("net_report").unwrap();
        assert!(is_reading(report));
    }

    #[test]
    fn the_assistant_switch_governs_the_commands_that_reach_a_provider() {
        let mut app = AppAutomation::new(AppState::demo());
        let mut s = Settings::in_memory();
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut s),
        };
        run(
            &mut ctx,
            "ai.provider.add id=here kind=anthropic url=http://127.0.0.1:9 model=m auth=none",
        )
        .unwrap();
        // Off (the default): refused before any transport, with the
        // sentence that says where to switch it on.
        for line in [
            "ai.provider.test",
            "ai.test",
            "ai.ask text=hello",
            // M8-2a10: reading a models list reaches the provider.
            "ai.models refresh=true",
        ] {
            let e = run(&mut ctx, line).unwrap_err();
            assert_eq!(e.message, tw(W::AiOff), "{line}");
        }
        // Everything that stays on this computer still works while off.
        run(&mut ctx, "ai.provider.list").unwrap();
        run(&mut ctx, "net.report").unwrap();
        // On, then off again: the setting follows.
        let o = run(&mut ctx, "ai.enable").unwrap();
        assert!(
            o.message.starts_with("the assistant is on"),
            "{}",
            o.message
        );
        assert!(s.ai_enabled() && s.net_policy().assistant);
        let mut ctx = Ctx {
            app: &mut app,
            settings: Some(&mut s),
        };
        run(&mut ctx, "ai.enable on=false").unwrap();
        assert!(run(&mut ctx, "ai.test").is_err());
        assert!(!s.ai_enabled());
    }

    /// The command's sentence is the network guard's, word for word: the
    /// user reads the same words whichever stops the request.
    #[test]
    fn the_refusal_is_the_guards_sentence() {
        assert_eq!(tw(W::AiOff), netguard::ASSISTANT_OFF);
    }

    #[test]
    fn the_report_lists_the_switches_and_every_attempt() {
        let mut app = AppAutomation::new(AppState::demo());
        let mut ctx = Ctx {
            app: &mut app,
            settings: None,
        };
        // A program start is always allowed and recorded.
        netguard::check(
            netguard::Purpose::Spawn,
            netguard::Reach::Spawn {
                program: "report-test".to_owned(),
            },
        )
        .unwrap();
        let o = run(&mut ctx, "net.report").unwrap();
        assert!(
            o.message.contains("network attempt(s) in this session"),
            "{}",
            o.message
        );
        assert!(
            o.rows[0].starts_with("switches: assistant "),
            "{:?}",
            o.rows
        );
        assert!(
            o.rows
                .iter()
                .any(|r| r.starts_with("allowed  spawn  spawn report-test  ")),
            "{:?}",
            o.rows
        );
    }
}
