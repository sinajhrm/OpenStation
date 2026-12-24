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
//!
//! The extensions themselves (M8-4a2-1): `ext.list`, `ext.enable`,
//! `ext.disable`, `ext.reload`, `ext.run` and `ext.log` (see the section
//! below; docs/decisions.md, package M8-4a2-1).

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
    // Switched off: every extension process ends (M8-4a2-1).
    if !on && let Some(host) = ctx.app.ext.take() {
        host.stop_all();
    }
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

// ---- The extensions' processes and runs (M8-4a2-1) --------------------------
//
// - `ext.list`: the extensions found, their state, access and commands;
// - `ext.enable name=` / `ext.disable name=`: switch one on or off (a
//   preference; switched off it stops);
// - `ext.reload name=<n>|@all`: end and start again (one row each);
// - `ext.run line=<x.ext.cmd k=v ...>|<panel ext panel button>`: run an
//   extension's command, or press a panel's button, on the station;
// - `ext.log name= lines=`: the end of an extension's log.
//
// Extensions run only with the Developer section on. In the window `ext.run`
// and `ext.reload` work in the background (the extension never holds the
// window's thread): the window plans them ([`ext_plan`]), a task runs them
// ([`ExtJob::run`]) and what the extension asks of the station comes back to
// the window's thread through the host's bridge.

use crate::ext::host::{BridgeStation, ExtHost};
use crate::ext::registry::{DynKind, DynSpec};
use crate::ext::{ExtUi, NoWindow, Station};
use crate::hook::AppAutomation;
use crate::jobs::Progress;
use crate::state::AppState;
use serde_json::{Map, Value, json};

/// The refusal of every extension command while the Developer section is
/// off.
pub const DEV_OFF_RUN: &str = "the Developer section is off: switch it on first (dev.enable \
                               on=true, or Preferences, Developer); no extension runs";

/// The extensions of `app` with settings `s`: the host it holds (made now
/// when it has none), told the settings' Python and switched-off names.
///
/// # Errors
/// The Developer section is off, or there is no folder for extensions.
pub(crate) fn host_for(app: &mut AppAutomation, s: &Settings) -> Result<Arc<ExtHost>, ApiError> {
    if !s.dev_enabled() {
        return Err(ApiError::new(DEV_OFF_RUN));
    }
    let host = match &app.ext {
        Some(h) => Arc::clone(h),
        None => {
            let (paths, env) = crate::ext::place(s).map_err(|e| ApiError::new(e.to_string()))?;
            let h = Arc::new(ExtHost::new(paths, env, Arc::new(SystemRunner)));
            app.ext = Some(Arc::clone(&h));
            h
        }
    };
    host.set_config(
        s.python_path().map(std::path::Path::to_path_buf),
        s.ext_disabled().to_vec(),
    );
    Ok(host)
}

/// [`host_for`] with the window's settings, else those on disk.
fn host_of(ctx: &mut Ctx<'_>) -> Result<Arc<ExtHost>, ApiError> {
    let Ctx { app, settings } = ctx;
    match settings.as_deref() {
        Some(s) => host_for(app, s),
        None => {
            let store =
                crate::settings::default_store().ok_or_else(|| ApiError::new(DEV_OFF_RUN))?;
            host_for(app, &Settings::load(store))
        }
    }
}

/// The sentence of a run that Cancel stopped.
pub const RUN_CANCELLED: &str = "cancelled: the extension's run was stopped";

fn err(e: &crate::ext::ExtError) -> ApiError {
    match e {
        crate::ext::ExtError::Cancelled => ApiError::new(RUN_CANCELLED),
        other => ApiError::new(other.to_string()),
    }
}

/// `ext.list`.
pub(super) fn list(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let host = host_of(ctx)?;
    let rows = host.list();
    let n = host.registry().exts().len();
    let folder = host.paths().extensions.display().to_string();
    Ok(Outcome {
        message: if n == 0 {
            format!("no extensions in {folder} (an extension is a .py file there)")
        } else {
            format!("{n} extension(s) in {folder}")
        },
        rows,
        reloaded: false,
    })
}

/// `ext.enable` and `ext.disable`.
fn switch(ctx: &mut Ctx<'_>, a: &Args<'_>, on: bool) -> Result<Outcome, ApiError> {
    let name = a.need("name")?.to_ascii_lowercase();
    let host = host_of(ctx)?;
    host.rescan();
    if host.registry().ext(&name).is_none() {
        return Err(ApiError::new(format!(
            "there is no extension {name} in {} (ext.list shows them)",
            host.paths().extensions.display()
        )));
    }
    let (python, disabled) = with_settings(ctx, |s| {
        s.set_ext_enabled(&name, on).map_err(ApiError::new)?;
        Ok((
            s.python_path().map(std::path::Path::to_path_buf),
            s.ext_disabled().to_vec(),
        ))
    })?;
    host.set_config(python, disabled);
    if !on {
        host.end(&name);
    }
    host.rescan();
    Ok(Outcome::say(if on {
        format!("{name} is switched on (it starts when one of its commands runs)")
    } else {
        format!("{name} is switched off and stopped")
    }))
}

/// `ext.enable`.
pub(super) fn enable(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    switch(ctx, a, true)
}

/// `ext.disable`.
pub(super) fn disable(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    switch(ctx, a, false)
}

/// `ext.log`.
pub(super) fn log(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let name = a.need("name")?.to_ascii_lowercase();
    let lines = a.count_or("lines", 40)?;
    let host = host_of(ctx)?;
    let rows = host.log_tail(&name, lines).map_err(|e| err(&e))?;
    Ok(Outcome {
        message: if rows.is_empty() {
            format!("{name} has written nothing to its log yet")
        } else {
            format!("the last {} line(s) of {name}'s log", rows.len())
        },
        rows,
        reloaded: false,
    })
}

/// `ext.reload` and `ext.run`, on `station` (the live station headless; the
/// window's through the bridge in the background).
fn run_parts(
    host: &ExtHost,
    call: &Call,
    station: &mut dyn Station,
    ui: &dyn ExtUi,
    progress: &Progress,
) -> Result<Outcome, ApiError> {
    let a = Args { call };
    if call.name.eq_ignore_ascii_case("ext.reload") {
        let names: Vec<String> = match a.text("name") {
            None => Vec::new(),
            Some(n) if n.eq_ignore_ascii_case("@all") => Vec::new(),
            Some(n) => n
                .split(',')
                .map(|x| x.trim().to_ascii_lowercase())
                .filter(|x| !x.is_empty())
                .collect(),
        };
        let rows = host.reload(&names, progress).map_err(|e| err(&e))?;
        return Ok(Outcome {
            message: format!("{} extension(s) started again", rows.len()),
            rows,
            reloaded: false,
        });
    }
    let line = a.need("line")?;
    let (what, reply) = host
        .run_line(line, station, ui, progress)
        .map_err(|e| err(&e))?;
    Ok(Outcome {
        message: if reply.message.is_empty() {
            format!("{what} ran")
        } else {
            reply.message
        },
        rows: reply.rows,
        reloaded: false,
    })
}

/// `ext.reload`.
pub(super) fn reload(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let host = host_of(ctx)?;
    run_parts(
        &host,
        a.call(),
        ctx.app,
        &NoWindow,
        &crate::ext::current_progress(),
    )
}

/// `ext.run`.
pub(super) fn run(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let host = host_of(ctx)?;
    run_parts(
        &host,
        a.call(),
        ctx.app,
        &NoWindow,
        &crate::ext::current_progress(),
    )
}

/// A call the window runs in the background ([`ext_plan`]): `ext.run` and
/// `ext.reload` start and wait for extension processes.
#[must_use]
pub fn ext_runs_in_background(call: &Call) -> bool {
    call.name.eq_ignore_ascii_case("ext.run") || call.name.eq_ignore_ascii_case("ext.reload")
}

/// What the window's task runs: the call and its extensions.
pub struct ExtJob {
    host: Arc<ExtHost>,
    call: Call,
}

/// The window's plan of `ext.run` or `ext.reload`, on its own thread: the
/// engine's refusals first (an unknown argument, a missing value), then the
/// Developer section and the folder. Starts nothing.
///
/// # Errors
/// That refusal.
pub fn ext_plan(
    app: &mut AppAutomation,
    settings: &Settings,
    call: &Call,
) -> Result<ExtJob, ApiError> {
    super::check_call(call)?;
    let host = host_for(app, settings)?;
    Ok(ExtJob {
        host,
        call: call.clone(),
    })
}

/// The window's answer to an extension: it has no questions or file
/// approvals to show yet.
struct WindowSoFar;

impl ExtUi for WindowSoFar {
    fn has_window(&self) -> bool {
        true
    }

    fn ask(&self, title: &str, _: &[Value], _: &Progress) -> Result<Value, crate::ext::ExtError> {
        Err(crate::ext::ExtError::Unsupported(format!(
            "the extension asks \"{title}\": the window cannot show an extension's questions yet"
        )))
    }

    fn notify(&self, _: &str) {}

    fn allow_file(&self, ext: &str, call: &Call) -> Result<(), String> {
        Err(format!(
            "{ext} wants to run {}, a command that reads or writes files: the window cannot ask \
             you about that yet, so it was refused",
            call.name
        ))
    }
}

impl ExtJob {
    /// Run it on a task's thread: the extension's calls go to the window's
    /// thread through the bridge (served each frame).
    ///
    /// # Errors
    /// As the engine's `ext.run` / `ext.reload`.
    pub fn run(&self, progress: &Progress) -> Result<Outcome, ApiError> {
        let mut station = BridgeStation {
            bridge: self.host.bridge(),
            progress,
        };
        run_parts(&self.host, &self.call, &mut station, &WindowSoFar, progress)
    }
}

/// The names of what a list of a moving kind names, resolved now.
fn names_of(s: &AppState, kind: &DynKind, list: &str) -> Result<Vec<String>, ApiError> {
    use super::refs;
    Ok(match kind {
        DynKind::Targets => match refs::targets(s, list)? {
            refs::Targets::Station(v) => v
                .into_iter()
                .filter_map(|t| s.station.targets().iter().find(|x| x.id == t))
                .map(|t| t.name.clone())
                .collect(),
            refs::Targets::Cell(v) => s.cell.as_ref().map_or_else(Vec::new, |c| {
                v.into_iter()
                    .filter_map(|t| c.build.targets.get(t).map(|x| x.name.clone()))
                    .collect()
            }),
        },
        DynKind::Paths => {
            let list = refs::paths(s, list)?;
            match &s.cell {
                Some(c) => list
                    .into_iter()
                    .filter_map(|r| c.build.routines.get(r).map(|x| x.name.clone()))
                    .collect(),
                None => list
                    .into_iter()
                    .filter_map(|p| s.program.paths.get(p).map(|x| x.name.clone()))
                    .collect(),
            }
        }
        DynKind::Objects => refs::objects(s, list)?
            .into_iter()
            .filter_map(|o| s.station.object(o).map(|x| x.name.clone()))
            .collect(),
        DynKind::Moves => match refs::moves(s, list)? {
            refs::Moves::Station(v) => v
                .into_iter()
                .filter_map(|(p, row)| {
                    s.program
                        .paths
                        .get(p)
                        .map(|x| format!("{}:{}", x.name, row + 1))
                })
                .collect(),
            refs::Moves::Cell(v) => s.cell.as_ref().map_or_else(Vec::new, |c| {
                v.into_iter()
                    .filter_map(|m| {
                        c.build
                            .routines
                            .iter()
                            .find(|r| r.moves.contains(&m))
                            .map(|r| format!("{}:{}", r.name, m - r.moves.start + 1))
                    })
                    .collect()
            }),
        },
        _ => Vec::new(),
    })
}

/// The typed arguments of a call of an extension's command: numbers and
/// whole numbers through the engine's arithmetic, true or false as the
/// engine reads them, `x,y,z` as three numbers, a choice as its word, and
/// targets, paths, moves and parts as the names the engine's reference
/// reader finds now (so `@sel` is what is selected at the call). An
/// argument not given gets the command's default when it has one.
///
/// # Errors
/// A value that is not of its argument's kind (the engine's words).
pub(crate) fn ext_args(s: &AppState, spec: &DynSpec, call: &Call) -> Result<Value, ApiError> {
    let a = Args { call };
    let mut out = Map::new();
    for p in &spec.params {
        let key = p.key.as_str();
        let Some(v) = a.text(key) else {
            if let Some(d) = &p.default {
                out.insert(p.key.clone(), d.clone());
            }
            continue;
        };
        let value = match &p.kind {
            DynKind::Number => json!(a.num(key)?.unwrap_or_default()),
            DynKind::Integer => json!(
                crate::calc::eval_int(v)
                    .ok_or_else(|| ApiError::new(format!("{key}={v} is not a whole number")))?
            ),
            DynKind::Bool => json!(a.flag_or(key, false)?),
            DynKind::Text | DynKind::Frame | DynKind::File => json!(v),
            DynKind::Vec3 => {
                let d = a.vec3(key)?.unwrap_or_default();
                json!([d.x, d.y, d.z])
            }
            DynKind::Choice(words) => {
                let w: Vec<&str> = words.iter().map(String::as_str).collect();
                a.choice(key, &w)?;
                // The word as the extension wrote it.
                json!(words.iter().find(|x| x.eq_ignore_ascii_case(v)))
            }
            kind => json!(names_of(s, kind, v)?),
        };
        out.insert(p.key.clone(), value);
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use crate::agent::{spec_of, tool_name};
    use crate::api::{self, Call, CmdKind};

    /// The extension commands refuse while the Developer section is off and
    /// without a folder; with a folder and no extension they list nothing
    /// and run nothing, starting no process. Their kinds, and which AI
    /// clients see.
    #[test]
    fn extension_commands_need_the_switch_and_a_folder() {
        use crate::ext::{ExtPaths, Sandbox};
        use crate::hook::AppAutomation;
        use crate::settings::Settings;
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        let mut s = Settings::in_memory();
        let go = |app: &mut AppAutomation, s: &mut Settings, line: &str| {
            let mut ctx = api::Ctx {
                app,
                settings: Some(s),
            };
            api::run(&mut ctx, &Call::parse(line).unwrap())
        };
        for line in [
            "ext.list",
            "ext.run line=x.demo.hello",
            "ext.reload",
            "ext.log name=demo",
            "ext.enable name=demo",
        ] {
            let e = go(&mut app, &mut s, line).unwrap_err();
            assert_eq!(e.message, super::DEV_OFF_RUN, "{line}");
        }
        assert!(app.ext.is_none(), "no host while the switch is off");
        s.set_dev_enabled(true).unwrap();
        let e = go(&mut app, &mut s, "ext.list").unwrap_err();
        assert!(e.message.contains("in memory"), "{e}");
        let dir = std::env::temp_dir().join(format!(
            "openstation-extcmds-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        s.set_ext_sandbox(Some(Sandbox {
            paths: ExtPaths::temp(&dir),
            env: std::collections::BTreeMap::new(),
        }));
        let o = go(&mut app, &mut s, "ext.list").unwrap();
        assert!(o.message.starts_with("no extensions in "), "{o:?}");
        let e = go(&mut app, &mut s, "ext.run line=x.demo.hello").unwrap_err();
        assert!(
            e.message.starts_with("there is no extension demo in "),
            "{e}"
        );
        let e = go(
            &mut app,
            &mut s,
            "ext.run line=\"target.flip targets=@all\"",
        )
        .unwrap_err();
        assert!(
            e.message.starts_with(
                "target.flip is no extension's command: they are named x.<extension>.<command>"
            ),
            "{e}"
        );
        let e = go(&mut app, &mut s, "ext.run line=\"panel demo\"").unwrap_err();
        assert!(
            e.message.starts_with("a panel's button is pressed as"),
            "{e}"
        );
        let e = go(&mut app, &mut s, "ext.disable name=demo").unwrap_err();
        assert!(e.message.starts_with("there is no extension demo"), "{e}");
        assert!(app.ext.is_some(), "the host was made for the folder");
        // Kinds: reading, settings (hidden from AI clients), edits.
        for (name, kind) in [
            ("ext.list", CmdKind::Read),
            ("ext.log", CmdKind::Read),
            ("ext.enable", CmdKind::Setting),
            ("ext.disable", CmdKind::Setting),
            ("ext.reload", CmdKind::Edit),
            ("ext.run", CmdKind::Edit),
        ] {
            assert_eq!(api::find(name).unwrap().kind, kind, "{name}");
        }
        assert!(spec_of(&tool_name("ext.list")).is_some());
        assert!(spec_of(&tool_name("ext.log")).is_some());
        for hidden in ["ext.enable", "ext.disable", "ext.run", "ext.reload"] {
            assert!(spec_of(&tool_name(hidden)).is_none(), "{hidden}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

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
