//! The hook commands (M8 stage 5): add, list, remove, switch and try the
//! user's hooks ([`crate::hooks`]). Never offered to AI clients
//! ([`crate::agent`] hides `hook.*`): only the user sets hooks. They change
//! the hooks of this run ([`crate::hook::AppAutomation::hooks`]) and, when
//! the run keeps the user's, `hooks.json` beside the settings (read again
//! first, so another OpenStation's change is kept).

use super::{ApiError, Args, CmdKind, Ctx, Outcome};
use crate::events::{self, Event, EventKind};
use crate::hooks::{self, Hook};

/// The hooks as they are now on disk (another OpenStation may have changed
/// them), for a change.
fn current(ctx: &mut Ctx<'_>) -> Vec<Hook> {
    ctx.app.hooks.reload();
    ctx.app.hooks.hooks().to_vec()
}

/// The refusal for a name no hook has.
fn no_such(name: &str, ctx: &Ctx<'_>) -> ApiError {
    let names: Vec<&str> = ctx
        .app
        .hooks
        .hooks()
        .iter()
        .map(|h| h.name.as_str())
        .collect();
    ApiError::new(if names.is_empty() {
        format!("there is no hook {name}: there are no hooks (hook.add makes one)")
    } else {
        format!(
            "there is no hook {name} (there are: {}; hook.list)",
            names.join(", ")
        )
    })
}

/// Where the hooks are kept, for a sentence.
fn kept_where(ctx: &Ctx<'_>) -> String {
    match ctx.app.hooks.store() {
        Some(p) => format!("kept in {}", p.display()),
        None => "kept in memory for this run".to_owned(),
    }
}

/// `hook.add name= event= run= [when=] [blocks=]`.
pub(super) fn add(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let name = a.need("name")?.trim().to_owned();
    let event_id = a.need("event")?;
    let event = EventKind::from_id(event_id).ok_or_else(|| {
        ApiError::new(format!(
            "event={event_id} is no event (station.opened, station.saved, export.before, \
             simulation.finished, tool.before)"
        ))
    })?;
    let hook = Hook {
        name: name.clone(),
        event,
        run: a.need("run")?.trim().to_owned(),
        when: a.text("when").map(str::to_owned),
        blocks: a.flag_or("blocks", false)?,
        enabled: true,
    };
    hooks::check(&hook)?;
    let mut list = current(ctx);
    let replaced = match list.iter().position(|h| h.name.eq_ignore_ascii_case(&name)) {
        Some(i) => {
            list[i] = hook;
            true
        }
        None => {
            if list.len() >= hooks::MAX_HOOKS {
                return Err(ApiError::new(format!(
                    "there are {} hooks already, the most kept: remove one first",
                    hooks::MAX_HOOKS
                )));
            }
            list.push(hook);
            false
        }
    };
    ctx.app.hooks.replace(list).map_err(ApiError::new)?;
    Ok(Outcome::say(format!(
        "{} hook {name} on {} ({})",
        if replaced { "replaced" } else { "added" },
        event.id(),
        kept_where(ctx)
    )))
}

/// `hook.list`.
pub(super) fn list(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    ctx.app.hooks.reload();
    let set = &ctx.app.hooks;
    let mut rows: Vec<String> = set.hooks().iter().map(Hook::row).collect();
    if let Some(p) = set.problem() {
        rows.push(format!("problem: {p}"));
    }
    Ok(Outcome {
        message: format!("{} hooks ({})", set.hooks().len(), kept_where(ctx)),
        rows,
        reloaded: false,
    })
}

/// `hook.remove name=`.
pub(super) fn remove(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let name = a.need("name")?.trim().to_owned();
    let mut list = current(ctx);
    let before = list.len();
    list.retain(|h| !h.name.eq_ignore_ascii_case(&name));
    if list.len() == before {
        return Err(no_such(&name, ctx));
    }
    ctx.app.hooks.replace(list).map_err(ApiError::new)?;
    Ok(Outcome::say(format!("removed hook {name}")))
}

/// `hook.enable` / `hook.disable`.
fn switch(ctx: &mut Ctx<'_>, a: &Args<'_>, on: bool) -> Result<Outcome, ApiError> {
    let name = a.need("name")?.trim().to_owned();
    let mut list = current(ctx);
    let Some(h) = list.iter_mut().find(|h| h.name.eq_ignore_ascii_case(&name)) else {
        return Err(no_such(&name, ctx));
    };
    let was = h.enabled;
    h.enabled = on;
    let shown = h.name.clone();
    if was != on {
        ctx.app.hooks.replace(list).map_err(ApiError::new)?;
    }
    Ok(Outcome::say(format!(
        "hook {shown} is {}{}",
        if on { "on" } else { "off" },
        if was == on { " (it was already)" } else { "" }
    )))
}

/// `hook.enable name=`.
pub(super) fn enable(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    switch(ctx, a, true)
}

/// `hook.disable name=`.
pub(super) fn disable(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    switch(ctx, a, false)
}

/// The words `hook.test` tries a hook with: what is open now, where there
/// is something to take, else plain examples.
fn sample(ctx: &Ctx<'_>, kind: EventKind) -> Event {
    let state = &ctx.app.state;
    let open = state
        .station_path
        .clone()
        .or_else(|| state.cell.as_ref().map(|c| c.origin.clone()));
    match kind {
        EventKind::StationOpened => events::opened(open.as_deref()),
        EventKind::StationSaved => events::saved(
            state
                .station_path
                .as_deref()
                .unwrap_or_else(|| std::path::Path::new("station.ostation")),
        ),
        EventKind::ExportBefore => events::export_before("export.program", "test.tar"),
        EventKind::SimulationFinished => match &ctx.app.last_sim {
            Some(s) => events::simulation_finished(&s.report),
            None => Event::new(kind)
                .with("ok", true)
                .with("cycle_s", "0.000")
                .with("moves", 0),
        },
        EventKind::ToolBefore => {
            events::tool_before("overview", "hook.test", &super::Call::new("overview"))
        }
        EventKind::Selection | EventKind::Changed => Event::new(kind),
    }
}

/// `hook.test name=`: the hook's commands for sample words, tried on a copy
/// of the station (its hooks empty, so nothing fires). A command that
/// reads or changes the station runs on the copy; one that writes a file,
/// changes a setting or acts on a controller is listed, not run. The rows
/// say what ran and what it said, and whether the hook would stop the
/// export or the call.
pub(super) fn test(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let name = a.need("name")?.trim().to_owned();
    ctx.app.hooks.reload();
    let hook = ctx
        .app
        .hooks
        .get(&name)
        .cloned()
        .ok_or_else(|| no_such(&name, ctx))?;
    let ev = sample(ctx, hook.event);
    let mut rows: Vec<String> = ev
        .vars
        .iter()
        .map(|(k, v)| format!("${{{k}}} = {v}"))
        .collect();
    let calls = hooks::commands_for(&hook, &ev)
        .map_err(|e| ApiError::new(format!("hook {}: {}", hook.name, e.message)))?;
    let mut copy = ctx.app.trial_copy();
    let mut stopped = None;
    for call in calls {
        let shown = call.masked();
        if let Err(e) = hooks::allowed(hook.event, &call) {
            rows.push(format!("{shown} - refused: {}", e.message));
            stopped = Some(e.message);
            break;
        }
        let tried = super::find(&call.name).is_some_and(|spec| {
            (crate::agent::helper_may_run(spec) || spec.kind == CmdKind::Edit)
                && !crate::agent::names_files(spec, &call)
        });
        if !tried {
            rows.push(format!(
                "{shown} - would run (not tried here: it writes a file, changes a setting or acts on a controller)"
            ));
            continue;
        }
        let mut on_copy = Ctx {
            app: &mut copy,
            settings: None,
        };
        match super::run(&mut on_copy, &call) {
            Ok(o) => rows.push(format!("{shown} - {}", o.message)),
            Err(e) => {
                rows.push(format!("{shown} - failed: {}", e.message));
                stopped = Some(format!("{}: {}", call.name, e.message));
                break;
            }
        }
    }
    let verdict = match (&stopped, hook.blocks && hook.event.can_block()) {
        (Some(why), true) => format!("it would stop the {}: {why}", hook.event.id()),
        (Some(_), false) => "a command failed; it does not block, so nothing would stop".to_owned(),
        (None, true) => format!("it would let the {} go on", hook.event.id()),
        (None, false) => "every command ran".to_owned(),
    };
    Ok(Outcome {
        message: format!(
            "hook {} on {} tried on a copy of the station: {verdict}",
            hook.name,
            hook.event.id()
        ),
        rows,
        reloaded: false,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use crate::api::{self, Call, Ctx};
    use crate::hook::AppAutomation;

    fn run(app: &mut AppAutomation, line: &str) -> Result<api::Outcome, api::ApiError> {
        let mut ctx = Ctx {
            app,
            settings: None,
        };
        api::run(&mut ctx, &Call::parse(line).unwrap())
    }

    #[test]
    fn hook_commands_add_list_switch_test_and_remove() {
        let dir = std::env::temp_dir().join(format!(
            "openstation-hookcmds-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let store = dir.join("hooks.json");
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        app.hooks = crate::hooks::HookSet::load(store.clone());
        let said = run(
            &mut app,
            "hook.add name=check event=export.before run=\"program.check strict=true\" blocks=true",
        )
        .unwrap();
        assert!(
            said.message
                .starts_with("added hook check on export.before (kept in ")
        );
        // Kept in the file: another run reads it.
        assert_eq!(crate::hooks::HookSet::load(store.clone()).hooks().len(), 1);
        run(
            &mut app,
            "hook.add name=after event=simulation.finished run=\"measure.list\"",
        )
        .unwrap();
        let list = run(&mut app, "hook.list").unwrap();
        assert!(list.message.starts_with("2 hooks"), "{}", list.message);
        assert_eq!(
            list.rows,
            [
                "check  export.before  blocks  run: program.check strict=true",
                "after  simulation.finished  run: measure.list",
            ]
        );
        // The same name replaces.
        let said = run(
            &mut app,
            "hook.add name=AFTER event=simulation.finished run=\"overview\"",
        )
        .unwrap();
        assert!(said.message.starts_with("replaced hook AFTER"));
        assert_eq!(app.hooks.hooks().len(), 2);
        // Off and on again.
        assert_eq!(
            run(&mut app, "hook.disable name=after").unwrap().message,
            "hook AFTER is off"
        );
        assert!(!app.hooks.get("after").unwrap().enabled);
        assert!(run(&mut app, "hook.list").unwrap().rows[1].contains("  off  "));
        run(&mut app, "hook.enable name=after").unwrap();
        // Tried on a copy: the demo station builds, so the check lets the
        // export go on; nothing of the station changed.
        let before = crate::agent::Snapshot::take(&app.state);
        let tried = run(&mut app, "hook.test name=check").unwrap();
        assert!(
            tried
                .message
                .ends_with("it would let the export.before go on"),
            "{}",
            tried.message
        );
        assert!(
            tried
                .rows
                .iter()
                .any(|r| r.starts_with("program.check strict=true - builds"))
        );
        assert_eq!(crate::agent::Snapshot::take(&app.state), before);
        // A hook that would write a file is listed, not run.
        run(
            &mut app,
            "hook.add name=write event=station.saved run=\"export.geometry path=${path}.stl\"",
        )
        .unwrap();
        let tried = run(&mut app, "hook.test name=write").unwrap();
        assert!(
            tried.rows.iter().any(|r| r.ends_with("would run (not tried here: it writes a file, changes a setting or acts on a controller)")),
            "{:?}",
            tried.rows
        );
        assert!(!std::path::Path::new("station.ostation.stl").exists());
        // Refusals in words.
        let e = run(&mut app, "hook.remove name=nope").unwrap_err();
        assert!(
            e.message
                .contains("there is no hook nope (there are: check"),
            "{e}"
        );
        let e = run(&mut app, "hook.add name=x event=opened run=overview").unwrap_err();
        assert!(e.message.contains("event=opened is no event"), "{e}");
        let e = run(
            &mut app,
            "hook.add name=x event=selection.changed run=overview",
        )
        .unwrap_err();
        assert_eq!(e.message, crate::hooks::TOO_OFTEN);
        run(&mut app, "hook.remove name=write").unwrap();
        run(&mut app, "hook.remove name=check").unwrap();
        run(&mut app, "hook.remove name=after").unwrap();
        assert!(crate::hooks::HookSet::load(store).hooks().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hook_commands_are_hidden_from_ai_clients() {
        for s in api::specs().iter().filter(|s| s.name.starts_with("hook.")) {
            assert!(
                crate::agent::spec_of(&crate::agent::tool_name(s.name)).is_none(),
                "{} is offered to AI clients",
                s.name
            );
            assert!(!crate::agent::is_reading(s), "{}", s.name);
        }
        let names: Vec<String> = crate::agent::tools()
            .iter()
            .filter_map(|t| {
                t.get("name")
                    .and_then(mcp::Value::as_str)
                    .map(str::to_owned)
            })
            .collect();
        assert!(names.iter().all(|n| !n.starts_with("hook_")), "{names:?}");
        assert_eq!(
            api::specs()
                .iter()
                .filter(|s| s.name.starts_with("hook."))
                .count(),
            6
        );
        assert_eq!(api::find("hook.list").unwrap().kind, api::CmdKind::Read);
        assert_eq!(api::find("hook.test").unwrap().kind, api::CmdKind::Read);
        for n in ["hook.add", "hook.remove", "hook.enable", "hook.disable"] {
            assert_eq!(api::find(n).unwrap().kind, api::CmdKind::Setting, "{n}");
        }
    }
}
