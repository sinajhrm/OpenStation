//! `@module:Name` in a request to the assistant (M8-2a7): the RAPID text of
//! that module goes with the words, read through the engine's `rapid.read`
//! ("The RAPID of the station program, or of a backup module"), as
//! `<about name="module:Name">…</about>`. A text longer than a tool result
//! may be is cut as one is, with a `read_more` handle
//! ([`super::results::cap_result`]); a module that cannot be read is said
//! in the block ("not found: …"), so the request still goes.

use crate::hook::AppAutomation;

/// What an `@` mention of a module starts with.
pub const PREFIX: &str = "module:";

/// The module a mention names (`module:MainModule` gives `MainModule`;
/// the prefix ignores case), or `None` for any other mention.
#[must_use]
pub fn named(mention: &str) -> Option<&str> {
    let head = mention.get(..PREFIX.len())?;
    head.eq_ignore_ascii_case(PREFIX)
        .then(|| mention[PREFIX.len()..].trim())
}

/// The RAPID text of the module `name`: a module of the opened backup, or
/// the station's program when `name` is its module.
///
/// # Errors
/// The engine's refusal (no such module), in its words.
pub fn text(app: &mut AppAutomation, name: &str) -> Result<String, String> {
    if name.is_empty() {
        return Err("name the module after module: (@module:MainModule)".to_owned());
    }
    let call = crate::api::Call::new("rapid.read").with("module", name);
    let out = {
        let mut ctx = crate::api::Ctx {
            app: &mut *app,
            settings: None,
        };
        crate::api::run(&mut ctx, &call).map_err(|e| e.message)?
    };
    let text = out.rows.join("\n");
    // A station has one program: `rapid.read` gives it whatever module is
    // named, so the name is checked here.
    if app.state.cell.is_none()
        && let Some(own) = crate::api::module_name(&text)
        && !own.eq_ignore_ascii_case(name)
    {
        return Err(format!(
            "the station's program is the module {own}; there is no module {name}"
        ));
    }
    Ok(text)
}

/// The `<about>` block of `@module:<name>`: the module's text (cut with a
/// `read_more` handle kept in `stash` when the chat has one and the text is
/// long), or why it could not be read.
#[must_use]
pub fn about(
    app: &mut AppAutomation,
    name: &str,
    stash: Option<&mut super::results::ResultStore>,
) -> String {
    let body = match text(app, name) {
        Ok(t) => match stash {
            Some(store) => {
                let cut = super::results::cap_result(mcp::ToolResult::text(t), store);
                cut.content
                    .iter()
                    .filter_map(|c| c.get("text").and_then(mcp::Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            None => t,
        },
        Err(e) => format!("not found: {e}"),
    };
    format!("\n\n<about name=\"{PREFIX}{name}\">\n{body}\n</about>")
}

/// The modules an `@module:` mention may name now: those of the opened
/// backup (by the name after `MODULE`, else the file's), or the station
/// program's module.
#[must_use]
pub fn names(state: &crate::state::AppState) -> Vec<String> {
    if let Some(cell) = &state.cell {
        return cell
            .modules
            .iter()
            .map(|m| {
                crate::api::module_name(&m.text).map_or_else(
                    || {
                        m.file_name
                            .rsplit_once('.')
                            .map_or(m.file_name.as_str(), |(stem, _)| stem)
                            .to_owned()
                    },
                    str::to_owned,
                )
            })
            .collect();
    }
    // Asked on every frame while `@mod…` is typed: the station's own RAPID
    // is only scanned to its MODULE line, and a program not yet written as
    // RAPID is never generated for it (`program::generate_source` writes
    // `MODULE <Program::module_name>`).
    let name = match &state.rapid {
        Some(code) => crate::api::module_name(&code.text),
        None => Some(state.program.module_name.trim()).filter(|n| !n.is_empty()),
    };
    name.map(str::to_owned).into_iter().collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_module_mention_reads_the_module_or_says_why_not() {
        assert_eq!(named("module:MainModule"), Some("MainModule"));
        assert_eq!(named("Module:x"), Some("x"));
        assert_eq!(named("Path_10"), None);
        assert_eq!(named("mod"), None);
        // The station's program is one module.
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        let own = names(&app.state);
        assert_eq!(own.len(), 1, "{own:?}");
        let block = about(&mut app, &own[0], None);
        assert!(
            block.starts_with(&format!("\n\n<about name=\"module:{}\">\n", own[0])),
            "{block}"
        );
        assert!(block.contains(&format!("MODULE {}", own[0])), "{block}");
        assert!(block.ends_with("\n</about>"));
        let nope = about(&mut app, "Nope", None);
        assert!(
            nope.contains(
                "<about name=\"module:Nope\">\nnot found: the station's program is the module"
            ),
            "{nope}"
        );
        assert!(about(&mut app, "", None).contains("not found: name the module"));
    }

    /// The name the `@` completion offers for a station is the module its
    /// program is written as, read without writing the program (`names`
    /// runs on every frame while `@mod…` is typed), and a station's own
    /// RAPID names its module.
    #[test]
    fn a_station_offers_its_program_module_without_generating_it() {
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        app.state.program.module_name = "CellModule".to_owned();
        let s = &app.state;
        let written =
            crate::program::generate_source(&s.station, s.robot.as_ref(), &s.program).unwrap();
        assert_eq!(crate::api::module_name(&written), Some("CellModule"));
        assert_eq!(names(&app.state), ["CellModule"]);
        app.state.program.module_name = "  ".to_owned();
        assert!(names(&app.state).is_empty());
        let call = crate::api::Call::new("rapid.write").with(
            "text",
            "MODULE Typed\n  PROC main()\n  ENDPROC\nENDMODULE\n",
        );
        let mut ctx = crate::api::Ctx {
            app: &mut app,
            settings: None,
        };
        crate::api::run(&mut ctx, &call).unwrap();
        assert_eq!(names(&app.state), ["Typed"]);
    }

    #[test]
    fn a_long_module_is_cut_with_a_handle_like_a_tool_result() {
        use super::super::results::{RESULT_CAP, ResultStore};
        let mut app = AppAutomation::new(crate::state::AppState::demo());
        // A station program longer than a tool result may be.
        let rows: String = (0..1500)
            .map(|i| format!("  ! row {i:04} of a long module\n"))
            .collect();
        let text = format!("MODULE BigModule\n{rows}  PROC main()\n  ENDPROC\nENDMODULE\n");
        assert!(text.chars().count() > RESULT_CAP + 10_000);
        let call = crate::api::Call::new("rapid.write").with("text", &text);
        let mut ctx = crate::api::Ctx {
            app: &mut app,
            settings: None,
        };
        crate::api::run(&mut ctx, &call).unwrap();
        let mut stash = ResultStore::default();
        let block = about(&mut app, "BigModule", Some(&mut stash));
        assert!(block.contains("MODULE BigModule"), "{}", &block[..200]);
        assert!(
            block.contains("Call read_more with handle=r1 and from="),
            "{}",
            &block[block.len() - 300..]
        );
        assert!(block.chars().count() < RESULT_CAP + 400, "cut at the cap");
        // The whole text is kept for read_more.
        assert_eq!(stash.handles(), ["r1"]);
        assert!(stash.get("r1").unwrap().contains("row 1499"));
        // Without a chat that reads on, it goes whole.
        let whole = about(&mut app, "BigModule", None);
        assert!(whole.contains("row 1499") && !whole.contains("read_more"));
    }
}
