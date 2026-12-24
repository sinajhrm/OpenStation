//! The Developer section and the managed Python (M8-4a1):
//!
//! - `dev.enable on=`: the Developer switch (Preferences, Developer).
//!   Extensions run, and their Python may be set up, only while it is on;
//!   the network guard follows it at once (its extensions flag);
//! - `ext.python action=status|install|update|use path= yes=`: what the
//!   runtime folder holds and which Python extensions start with; Install
//!   and Update (the only actions of this stage that use the network,
//!   decision D7) need the switch on and `yes=true`; in the window they ask
//!   with a card first; `use path=` chooses another Python (no path: the
//!   managed one again);
//! - `ext.mode mode=plan|ask|auto`: what a run of an extension the user
//!   starts may change without asking (runs come with later packages).
//!
//! None of them is offered to AI clients ([`crate::agent`]): they change
//! the user's preferences or download programs. The full story:
//! docs/decisions.md, package M8-4a1.

use super::{ApiError, Args, Call, Ctx, Outcome};
use crate::ext::runtime::{
    PYTHON_REQUEST, RUFF_VERSION, Runtime, SystemRunner, UV_VERSION, UV_WINDOWS_ZIP_BYTES,
};
use crate::settings::{PermissionMode, Settings};
use std::sync::Arc;

/// The refusal of Install and Update while the Developer switch is off.
pub const DEV_OFF: &str = "the Developer section is off: switch it on first (dev.enable on=true, \
                           or Preferences, Developer); nothing was downloaded";

/// Run `f` on the window's settings, else on those on disk (saved there).
fn with_settings<R>(
    ctx: &mut Ctx<'_>,
    f: impl FnOnce(&mut Settings) -> Result<R, ApiError>,
) -> Result<R, ApiError> {
    match ctx.settings.as_deref_mut() {
        Some(s) => f(s),
        None => {
            let store = crate::settings::default_store().ok_or_else(|| {
                ApiError::new(
                    "there is no settings folder on this computer (APPDATA on Windows, HOME \
                     elsewhere, is not set)",
                )
            })?;
            let mut s = Settings::load(store);
            f(&mut s)
        }
    }
}

/// The runtime these settings name (their folders and environment), with
/// the system starting the programs.
fn runtime_of(s: &Settings) -> Result<Runtime, ApiError> {
    let (paths, env) = crate::ext::place(s).map_err(|e| ApiError::new(e.to_string()))?;
    Ok(Runtime::new(paths, env, Arc::new(SystemRunner)))
}

/// `dev.enable`.
pub(super) fn dev_enable(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let on = a.flag_or("on", true)?;
    let (policy, python) = with_settings(ctx, |s| {
        s.set_dev_enabled(on).map_err(ApiError::new)?;
        // Which Python extensions would start with (no download: at most
        // the managed uv asked, offline).
        let python = if on {
            runtime_of(s)
                .ok()
                .map(|rt| rt.status(s.python_path()).ready())
        } else {
            None
        };
        Ok((s.net_policy(), python))
    })?;
    netguard::set_policy(policy);
    Ok(Outcome::say(match (on, python) {
        (false, _) => {
            "the Developer section is off: no extension runs and OpenStation sets up no Python"
                .to_owned()
        }
        (true, Some(true)) => {
            "the Developer section is on: extensions may run (ext.python action=status shows \
             their Python)"
                .to_owned()
        }
        (true, _) => "the Developer section is on; no Python for extensions is installed yet: \
                      ext.python action=install yes=true (in the window: Install on the card) \
                      downloads it, nothing is downloaded before that"
            .to_owned(),
    }))
}

/// The refusals of `ext.python action=install|update` that come before
/// asking: the switch off, no folder, nothing to update. The window asks
/// its card only when there are none.
///
/// # Errors
/// The sentence of the first refusal.
pub fn python_setup_refusal(s: &Settings, update: bool) -> Result<(), ApiError> {
    if !s.dev_enabled() {
        return Err(ApiError::new(DEV_OFF));
    }
    let rt = runtime_of(s)?;
    if update && !rt.uv().is_file() {
        return Err(ApiError::new(
            "nothing to update: Python for extensions is not installed yet (ext.python \
             action=install yes=true)",
        ));
    }
    Ok(())
}

/// `ext.python action=install|update` is one of the network actions.
#[must_use]
pub fn is_python_setup(call: &Call) -> bool {
    call.name.eq_ignore_ascii_case("ext.python")
        && call
            .get("action")
            .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "install" | "update"))
}

/// `yes=` of `ext.python action=install|update`, after the refusals the
/// engine gives before running it (an unknown or misspelt argument, a
/// `yes` that is not true or false), so the window refuses what headless
/// refuses before it asks with its card.
///
/// # Errors
/// That refusal.
pub fn python_setup_yes(call: &Call) -> Result<bool, ApiError> {
    super::check_call(call)?;
    let a = Args { call };
    a.choice("action", &["status", "install", "update", "use"])?;
    a.flag_or("yes", false)
}

/// `ext.python`.
pub(super) fn python(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let action = a
        .choice("action", &["status", "install", "update", "use"])?
        .unwrap_or_else(|| "status".to_owned());
    match action.as_str() {
        "install" | "update" => install(ctx, a, action == "update"),
        "use" => {
            let path = a.text("path").map(std::path::PathBuf::from);
            if let Some(p) = &path
                && !p.is_file()
            {
                return Err(ApiError::new(format!(
                    "path={} is not a file: name the Python program (python.exe on Windows, \
                     python3 elsewhere)",
                    p.display()
                )));
            }
            with_settings(ctx, |s| {
                s.set_python_path(path.clone()).map_err(ApiError::new)
            })?;
            Ok(Outcome::say(match path {
                Some(p) => format!("extensions start with {}", p.display()),
                None => "extensions start with OpenStation's own Python again".to_owned(),
            }))
        }
        _ => with_settings(ctx, |s| {
            let rt = runtime_of(s)?;
            let st = rt.status(s.python_path());
            Ok(Outcome {
                message: if st.ready() {
                    format!(
                        "Python for extensions is ready{}",
                        if s.dev_enabled() {
                            ""
                        } else {
                            " (the Developer section is off)"
                        }
                    )
                } else if st.supported {
                    "no Python for extensions is installed (ext.python action=install yes=true)"
                        .to_owned()
                } else {
                    "no Python for extensions: OpenStation pins no uv for this system (ext.python \
                     action=use path=<python>)"
                        .to_owned()
                },
                rows: st.rows(),
                reloaded: false,
            })
        }),
    }
}

/// Install or Update: the switch on, then `yes=true`, then the download
/// with the network guard's permit for Python setup held.
fn install(ctx: &mut Ctx<'_>, a: &Args<'_>, update: bool) -> Result<Outcome, ApiError> {
    let yes = a.flag_or("yes", false)?;
    let word = if update { "update" } else { "install" };
    with_settings(ctx, |s| {
        python_setup_refusal(s, update)?;
        let rt = runtime_of(s)?;
        if !yes {
            #[allow(clippy::cast_precision_loss, reason = "a size in words")]
            let mb = UV_WINDOWS_ZIP_BYTES as f64 / 1e6;
            return Err(ApiError::new(format!(
                "ext.python action={word} downloads uv {UV_VERSION} from GitHub (about {mb:.0} MB \
                 on Windows), then Python {PYTHON_REQUEST} and ruff {RUFF_VERSION} through uv, into \
                 {}: add yes=true to go ahead (in the window: Install on the card)",
                rt.paths().runtime.display()
            )));
        }
        // The user's action: Python setup is allowed while it runs.
        let _permit =
            netguard::permit(netguard::Purpose::PythonSetup).map_err(|d| ApiError::new(d.why))?;
        let progress = crate::ext::current_progress();
        let http = ai_core::http::system();
        let done = rt
            .install(http.as_ref(), &progress)
            .map_err(|e| ApiError::new(format!("Python for extensions was not set up: {e}")))?;
        let mut rows = done;
        rows.extend(rt.status(s.python_path()).rows());
        Ok(Outcome {
            message: format!(
                "Python {PYTHON_REQUEST} and ruff {RUFF_VERSION} are ready for extensions (in {})",
                rt.paths().runtime.display()
            ),
            rows,
            reloaded: false,
        })
    })
}

/// `ext.mode`.
pub(super) fn mode(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let word = a.need("mode")?;
    let m = PermissionMode::from_id(word)
        .ok_or_else(|| ApiError::new(format!("mode={word} is plan, ask or auto")))?;
    with_settings(ctx, |s| s.set_ext_mode(m).map_err(ApiError::new))?;
    Ok(Outcome::say(match m {
        PermissionMode::Plan => {
            "runs of extensions will show what they would change and change nothing"
        }
        PermissionMode::Ask => "each run of an extension will wait for Keep or Undo",
        PermissionMode::Auto => "runs of extensions will be kept at once (one undo step each)",
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use crate::agent::{spec_of, tool_name};
    use crate::api::{self, Call, CmdKind};

    /// The three commands are settings, and no AI client sees them.
    #[test]
    fn developer_commands_are_settings_hidden_from_ai_clients() {
        for name in ["dev.enable", "ext.python", "ext.mode"] {
            let spec = api::find(name).unwrap();
            assert_eq!(spec.kind, CmdKind::Setting, "{name}");
            assert!(!spec.edits, "{name}");
            assert!(spec_of(&tool_name(name)).is_none(), "{name}");
        }
        assert!(super::is_python_setup(
            &Call::parse("ext.python action=Install").unwrap()
        ));
        assert!(super::is_python_setup(
            &Call::parse("ext.python action=update yes=true").unwrap()
        ));
        assert!(!super::is_python_setup(&Call::parse("ext.python").unwrap()));
        assert!(!super::is_python_setup(
            &Call::parse("ext.python action=status").unwrap()
        ));
    }
}
