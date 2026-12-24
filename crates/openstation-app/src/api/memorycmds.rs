//! The memory commands (M8 stage 5): show, add to, forget from and set the
//! assistant's memory, the user's own (`scope=user`, every chat) or the
//! open station's (`scope=station`, chats about it), and show the memory
//! folder. Never offered to AI clients ([`crate::agent`] hides `ai.*`): the
//! built-in assistant proposes through its `memory_write` tool, which
//! follows the user's mode, and the window's Keep runs these commands.
//!
//! The station is the open station's file, or the backup an opened backup
//! came from ([`memory::station_of`]); an unsaved station has no memory of
//! its own. Settings in memory keep the memory in memory too. A chat already
//! open is told of a change with its next message.

use super::assistcmds::with_ai;
use super::{ApiError, Args, Ctx, Outcome};
use crate::assistant::memory::{self, Edit, Scope};
use std::path::PathBuf;

/// The scope a call names (`scope=`; `None` when it names none).
fn scope_of(a: &Args<'_>) -> Result<Option<Scope>, ApiError> {
    a.text("scope")
        .map(|w| Scope::parse(w).map_err(ApiError::new))
        .transpose()
}

/// The scope a call must name.
fn need_scope(a: &Args<'_>) -> Result<Scope, ApiError> {
    scope_of(a)?.ok_or_else(|| {
        ApiError::new(format!(
            "{} needs scope=user (yours, every chat) or scope=station (the open station's)",
            a.call().name
        ))
    })
}

/// The station whose memory `scope=station` means now.
fn station(ctx: &Ctx<'_>) -> Option<PathBuf> {
    memory::station_of(&ctx.app.state)
}

/// "this station's memory (cell.ostation)", "your memory".
fn whose(scope: Scope, station: Option<&std::path::Path>) -> String {
    match (scope, station.and_then(|s| s.file_name())) {
        (Scope::Station, Some(name)) => {
            format!("{} ({})", scope.whose(), name.to_string_lossy())
        }
        _ => scope.whose().to_owned(),
    }
}

/// "1 line", "3 lines".
fn count(n: usize) -> String {
    if n == 1 {
        "1 line".to_owned()
    } else {
        format!("{n} lines")
    }
}

/// `ai.memory.show`: one scope (or both) with numbered lines.
pub(super) fn show(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let only = scope_of(a)?;
    let st = station(ctx);
    with_ai(ctx, false, |ai| {
        let place = ai.memory_place();
        let mut rows = Vec::new();
        let mut said = Vec::new();
        for scope in Scope::ALL
            .into_iter()
            .filter(|s| only.is_none_or(|o| o == *s))
        {
            let name = whose(scope, st.as_deref());
            match place.read(scope, st.as_deref()) {
                Ok(text) => {
                    let lines = memory::numbered(&text);
                    said.push(format!("{name}: {}", count(lines.len())));
                    rows.push(format!("{name}:"));
                    if lines.is_empty() {
                        rows.push("  (nothing remembered)".to_owned());
                    }
                    rows.extend(lines.into_iter().map(|l| format!("  {l}")));
                }
                // An unsaved station: said, not refused, when both are shown.
                Err(e) if only.is_none() => {
                    said.push(format!("{name}: none"));
                    rows.push(format!("{name}: {e}"));
                }
                Err(e) => return Err(ApiError::new(e)),
            }
        }
        Ok(Outcome {
            message: format!(
                "{} (sent at the start of each new chat, at most {} characters each)",
                said.join("; "),
                memory::MAX_SENT
            ),
            rows,
            reloaded: false,
        })
    })
}

/// Make the change `e` to one scope, and say it.
fn change(ctx: &mut Ctx<'_>, scope: Scope, e: &Edit, done: &str) -> Result<Outcome, ApiError> {
    let st = station(ctx);
    with_ai(ctx, false, |ai| {
        let text = ai
            .memory_place()
            .edit(scope, st.as_deref(), e)
            .map_err(ApiError::new)?;
        Ok(Outcome::say(format!(
            "{done} {} ({} now; new chats get it, an open chat with its next message)",
            whose(scope, st.as_deref()),
            count(memory::numbered(&text).len())
        )))
    })
}

/// `ai.memory.add`: a line added, or with `replace=` the one line that holds
/// those words replaced.
pub(super) fn add(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let scope = need_scope(a)?;
    let text = a.need("text")?.to_owned();
    match a.text("replace") {
        Some(old) => {
            let e = Edit::Replace {
                old: old.to_owned(),
                new: text,
            };
            change(ctx, scope, &e, "replaced a line of")
        }
        None => change(ctx, scope, &Edit::Add(text), "added to"),
    }
}

/// `ai.memory.forget`: the one line that holds the words removed.
pub(super) fn forget(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let scope = need_scope(a)?;
    let text = a.need("text")?.to_owned();
    change(ctx, scope, &Edit::Remove(text), "removed a line from")
}

/// `ai.memory.set`: the whole text of one scope (`text=""` forgets it all).
pub(super) fn set(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let scope = need_scope(a)?;
    let text = a
        .call()
        .get("text")
        .ok_or_else(|| {
            ApiError::new("ai.memory.set needs text=… (the whole memory; text=\"\" forgets it all)")
        })?
        .trim()
        .to_owned();
    let st = station(ctx);
    with_ai(ctx, false, |ai| {
        ai.memory_place()
            .write(scope, st.as_deref(), &text)
            .map_err(ApiError::new)?;
        let name = whose(scope, st.as_deref());
        Ok(Outcome::say(if text.is_empty() {
            format!("{name} is empty now")
        } else {
            format!(
                "{name} set: {} (new chats get it, an open chat with its next message)",
                count(memory::numbered(&text).len())
            )
        }))
    })
}

/// `ai.memory.folder`: the window shows the memory folder in the system's
/// file manager (made when missing); otherwise it says where it is.
pub(super) fn folder(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let window = ctx.settings.is_some() && ctx.app.diag.as_ref().is_some_and(|d| d.window);
    with_ai(ctx, false, |ai| {
        let dir = ai.memory_place().folder().ok_or_else(|| {
            ApiError::new("this run keeps its settings in memory: there is no memory folder")
        })?;
        if window {
            crate::diag::open_folder(&dir).map_err(ApiError::new)?;
            Ok(Outcome::say(format!(
                "opened the memory folder ({})",
                dir.display()
            )))
        } else {
            Ok(Outcome::say(format!(
                "the memory folder is {}",
                dir.display()
            )))
        }
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::api::{self, Call};
    use crate::assistant::AiSettings;
    use std::sync::Arc;

    #[test]
    fn memory_commands_show_add_forget_and_set_in_the_profile() {
        let dir = std::env::temp_dir().join(format!(
            "openstation-memorycmds-{}-{}",
            std::process::id(),
            mcp::random_hex()
        ));
        let mut settings = crate::settings::Settings::in_memory();
        settings.ai = AiSettings::with_store(
            Some(dir.clone()),
            Arc::new(ai_core::secrets::MemoryStore::default()),
        );
        let mut app = crate::hook::AppAutomation::new(crate::state::AppState::demo());
        let mut run = |app: &mut crate::hook::AppAutomation, line: &str| {
            let mut ctx = Ctx {
                app,
                settings: Some(&mut settings),
            };
            api::run(&mut ctx, &Call::parse(line).unwrap())
        };
        // The demo station is not saved: no memory of its own.
        let e = run(&mut app, "ai.memory.add scope=station text=x").unwrap_err();
        assert!(
            e.message.contains("save the station first"),
            "{}",
            e.message
        );
        let shown = run(&mut app, "ai.memory.show").unwrap();
        assert!(
            shown
                .message
                .starts_with("your memory: 0 lines; this station's memory: none"),
            "{}",
            shown.message
        );
        // The user's memory: added, shown, replaced, forgotten.
        let r = run(
            &mut app,
            "ai.memory.add scope=user text=\"lead-in 5 mm on plates\"",
        )
        .unwrap();
        assert!(
            r.message.starts_with("added to your memory (1 line now"),
            "{}",
            r.message
        );
        run(&mut app, "ai.memory.add scope=user text=\"holes first\"").unwrap();
        let text = std::fs::read_to_string(memory::user_file(&dir)).unwrap();
        assert_eq!(text, "- lead-in 5 mm on plates\n- holes first\n");
        let shown = run(&mut app, "ai.memory.show scope=user").unwrap();
        assert_eq!(
            shown.rows,
            [
                "your memory:",
                "  1: - lead-in 5 mm on plates",
                "  2: - holes first"
            ]
        );
        run(
            &mut app,
            "ai.memory.add scope=user text=\"lead-in 4 mm on plates\" replace=lead-in",
        )
        .unwrap();
        run(&mut app, "ai.memory.forget scope=user text=holes").unwrap();
        assert_eq!(
            std::fs::read_to_string(memory::user_file(&dir)).unwrap(),
            "- lead-in 4 mm on plates\n"
        );
        // The station's memory once the station has a file.
        let station = dir.join("cell.ostation");
        app.state.station_path = Some(station.clone());
        run(
            &mut app,
            "ai.memory.set scope=station text=\"- table at 600 mm\"",
        )
        .unwrap();
        assert!(memory::station_file(&dir, &station).exists());
        let shown = run(&mut app, "ai.memory.show scope=station").unwrap();
        assert_eq!(shown.rows[0], "this station's memory (cell.ostation):");
        assert_eq!(shown.rows[1], "  1: - table at 600 mm");
        // Emptied.
        let r = run(&mut app, "ai.memory.set scope=station text=\"\"").unwrap();
        assert!(r.message.ends_with("is empty now"), "{}", r.message);
        assert!(!memory::station_file(&dir, &station).exists());
        // Refusals in words.
        for (line, says) in [
            ("ai.memory.add text=x", "needs scope=… (user (yours"),
            ("ai.memory.add scope=them text=x", "not a memory"),
            (
                "ai.memory.forget scope=user text=nothing-like-this",
                "no line",
            ),
            (
                "ai.memory.add scope=user text=\"lead-in 4 mm on plates\"",
                "already",
            ),
            ("ai.memory.set scope=user", "needs text="),
        ] {
            let e = run(&mut app, line).unwrap_err();
            assert!(e.message.contains(says), "{line}: {}", e.message);
        }
        let shown = run(&mut app, "ai.memory.show scope=station").unwrap();
        assert_eq!(shown.rows[1], "  (nothing remembered)");
        // Without a window the folder is said, not opened.
        let f = run(&mut app, "ai.memory.folder").unwrap();
        assert!(
            f.message.starts_with("the memory folder is"),
            "{}",
            f.message
        );
        let _ = std::fs::remove_dir_all(&dir);
        // Settings in memory: the run's memory, no file, no folder.
        let mut mem = crate::settings::Settings::in_memory();
        let mut ctx = Ctx {
            app: &mut crate::hook::AppAutomation::default(),
            settings: Some(&mut mem),
        };
        api::run(
            &mut ctx,
            &Call::parse("ai.memory.add scope=user text=kept").unwrap(),
        )
        .unwrap();
        let shown = api::run(&mut ctx, &Call::parse("ai.memory.show scope=user").unwrap()).unwrap();
        assert_eq!(shown.rows[1], "  1: - kept");
        let e = api::run(&mut ctx, &Call::parse("ai.memory.folder").unwrap()).unwrap_err();
        assert!(e.message.contains("in memory"), "{}", e.message);
        assert!(mem.ai.memory_place().folder().is_none());
    }
}
