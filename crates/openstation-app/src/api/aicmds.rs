//! Commands for changes tried on a copy and for the MCP server (M8):
//!
//! - `preview command="…"` tries a command on a copy of the station and
//!   keeps what it would do under an id; `apply id=…` makes it, if the
//!   station has not changed since;
//! - `mcp.serve`, `mcp.mode`, `mcp.setup`: the user's switches for AI
//!   applications (never offered to an AI client: [`crate::agent`]).

use super::{ApiError, Args, Call, Ctx, Outcome};
use crate::agent::{self, Snapshot};
use crate::settings::PermissionMode;

/// `preview`.
pub(super) fn preview(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let call = Call::parse(a.need("command")?)?;
    let spec = super::find(&call.name)
        .ok_or_else(|| ApiError::new(format!("there is no command '{}'", call.name)))?;
    if matches!(spec.name, "preview" | "apply") || !spec.edits {
        return Err(ApiError::new(format!(
            "{} changes nothing to preview (it runs as it is)",
            spec.name
        )));
    }
    // What is left changes the station: an `Edit` is tried on a copy, a
    // `File` command (open, import, a new station) is not.
    if agent::always_asks(spec) {
        return Err(ApiError::new(format!(
            "{} works with files: it is not tried on a copy",
            spec.name
        )));
    }
    let changes = agent::try_on_copy(ctx.app, &call)?;
    let id = agent::store_preview(ctx.app, call, changes.rows.clone());
    Ok(Outcome {
        message: format!("{id}: {} (apply id={id} makes it)", changes.summary()),
        rows: changes.rows,
        reloaded: false,
    })
}

/// `apply`.
pub(super) fn apply(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let id = a.need("id")?;
    let i = ctx
        .app
        .previews
        .iter()
        .position(|p| p.id.eq_ignore_ascii_case(id))
        .ok_or_else(|| ApiError::new(format!("there is no preview {id} (preview makes one)")))?;
    let p = ctx.app.previews[i].clone();
    if Snapshot::take(&ctx.app.state).fingerprint() != p.fingerprint {
        ctx.app.previews.remove(i);
        return Err(ApiError::new(format!(
            "the station changed since {id} was tried: preview it again"
        )));
    }
    let o = super::run(ctx, &p.call)?;
    ctx.app.previews.retain(|x| x.id != p.id);
    Ok(Outcome {
        message: format!("{id} applied: {}", o.message),
        rows: p.rows,
        reloaded: o.reloaded,
    })
}

pub(super) fn settings<'a>(
    ctx: &'a mut Ctx<'_>,
    what: &str,
) -> Result<&'a mut crate::settings::Settings, ApiError> {
    ctx.settings.as_deref_mut().ok_or_else(|| {
        ApiError::new(format!(
            "{what} changes the window's preferences (open OpenStation)"
        ))
    })
}

/// `mcp.serve`.
pub(super) fn mcp_serve(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let on = a.flag_or("on", true)?;
    let s = settings(ctx, "mcp.serve")?;
    s.set_mcp_server(on).map_err(ApiError::new)?;
    netguard::set_policy(s.net_policy());
    Ok(Outcome::say(if on {
        format!(
            "AI applications on this computer may connect (MCP, port {}; changes: {} mode)",
            s.api_port(),
            s.ai_mode().id()
        )
    } else {
        "AI applications may not connect (MCP is off)".to_owned()
    }))
}

/// `mcp.mode`.
pub(super) fn mcp_mode(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let word = a.need("mode")?;
    let mode = PermissionMode::from_id(word)
        .ok_or_else(|| ApiError::new(format!("mode={word} is not plan, ask or auto")))?;
    let s = settings(ctx, "mcp.mode")?;
    s.set_ai_mode(mode).map_err(ApiError::new)?;
    Ok(Outcome::say(match mode {
        PermissionMode::Plan => "AI clients read and propose: nothing changes (Plan)",
        PermissionMode::Ask => "AI clients' changes wait for you (Ask)",
        PermissionMode::Auto => "AI clients' changes go straight in, one undo step each (Auto)",
    }))
}

/// `mcp.setup`.
pub(super) fn mcp_setup(_: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let client = a.need("client")?;
    let c = crate::mcpserve::setup::Client::from_id(client).ok_or_else(|| {
        ApiError::new(format!(
            "client={client} is not one of {}",
            crate::mcpserve::setup::Client::ALL
                .iter()
                .map(|c| c.id())
                .collect::<Vec<_>>()
                .join(", ")
        ))
    })?;
    let exe = std::env::current_exe()
        .map_err(|e| ApiError::new(format!("cannot find OpenStation's program file: {e}")))?;
    if a.flag_or("write", false)? {
        let done = crate::mcpserve::setup::write(c, &exe).map_err(ApiError::new)?;
        return Ok(Outcome::say(done));
    }
    let s = crate::mcpserve::setup::show(c, &exe);
    Ok(Outcome {
        message: if s.note.is_empty() {
            s.title
        } else {
            format!("{}. {}", s.title, s.note)
        },
        rows: s.lines,
        reloaded: false,
    })
}
