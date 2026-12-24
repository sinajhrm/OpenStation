//! The Open recent commands: the files opened or saved last, newest first.
//!
//! - `recent.list` lists them, numbered from 1 (the newest);
//! - `recent.open n=` opens the n-th as `open` does; a file that is no
//!   longer there is taken off the list, and the call is refused naming it;
//! - `recent.clear` empties the list.
//!
//! The list is [`crate::hook::AppAutomation::recent`]: the user's file in
//! the window, in memory everywhere else (scripts, the local API, MCP
//! without a window, tests, trial copies). `open`, `save` and `import` put
//! their file on top ([`remember`]). The window runs `recent.open` through
//! its own opening (in the background, the view reset), with the same
//! [`path_to_open`].
//!
//! All three are File commands: the paths can name customers or projects,
//! so an AI client's call always asks the user ([`crate::agent`]).

use super::commands::names;
use super::{ApiError, Args, Ctx, Outcome};
use crate::i18n::{EditText as E, fill, te};
use crate::recent::RecentFiles;
use std::path::{Path, PathBuf};

/// Put `path` on top of Open recent. A list that could not be saved is
/// said after `message`; it is never an error of the command that opened
/// or saved the file.
pub(crate) fn remember(recent: &mut RecentFiles, path: &Path, message: &mut String) {
    if let Err(e) = recent.add(path) {
        message.push_str(&fill(te(E::RecentNotSaved), &[&e]));
    }
}

/// The file `recent.open n=…` names (`n` as typed).
///
/// # Errors
/// No `n`, not a number from 1 to the list's length, an empty list, or a
/// file that is no longer there: that one is taken off the list (and its
/// file) first, and the sentence names it.
pub(crate) fn path_to_open(recent: &mut RecentFiles, n: Option<&str>) -> Result<PathBuf, ApiError> {
    let text = n.map(str::trim).filter(|t| !t.is_empty()).ok_or_else(|| {
        ApiError::new("recent.open needs n=… (1 is the newest file; recent.list numbers them)")
    })?;
    let count = recent.paths().len();
    if count == 0 {
        return Err(ApiError::new(
            "recent.open: Open recent is empty (open or save a file first)",
        ));
    }
    let path = crate::calc::eval_int(text)
        .and_then(|v| usize::try_from(v).ok())
        .and_then(|v| v.checked_sub(1))
        .and_then(|i| recent.paths().get(i))
        .cloned()
        .ok_or_else(|| {
            ApiError::new(format!(
                "recent.open n={text}: give a number from 1 to {count} (recent.list numbers the \
                 files)"
            ))
        })?;
    if !path.exists() {
        let shown = path.display().to_string();
        let mut message = fill(te(E::RecentMissing), &[&shown]);
        if let Err(e) = recent.remove(&path) {
            message.push_str(&fill(te(E::RecentNotSaved), &[&e]));
        }
        return Err(ApiError::new(message));
    }
    Ok(path)
}

/// `recent.list`.
pub(super) fn list(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let paths = ctx.app.recent.paths();
    let rows: Vec<String> = paths
        .iter()
        .enumerate()
        .map(|(i, p)| format!("{}  {}", i + 1, p.display()))
        .collect();
    let message = if rows.is_empty() {
        "Open recent is empty".to_owned()
    } else {
        format!(
            "{}, newest first (recent.open n=… opens one)",
            names(rows.len(), "recent file")
        )
    };
    Ok(Outcome {
        message,
        rows,
        reloaded: false,
    })
}

/// `recent.open`: the n-th file of the list, as the File menu opens it: a
/// station or backup replaces what is open (`open`), a part file joins
/// the station (`import`).
pub(super) fn open(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let path = path_to_open(&mut ctx.app.recent, a.text("n"))?;
    let is_part = !crate::state::is_backup_path(&path)
        && station_model::import::Format::from_path(&path).is_some();
    if is_part {
        super::importcmds::import_path(ctx, &path)
    } else {
        super::commands::open_path(ctx, &path)
    }
}

/// `recent.clear`.
pub(super) fn clear(ctx: &mut Ctx<'_>, _: &Args<'_>) -> Result<Outcome, ApiError> {
    let had = ctx.app.recent.paths().len();
    let mut message = format!("Open recent cleared ({} taken off)", names(had, "file"));
    if let Err(e) = ctx.app.recent.clear() {
        message.push_str(&fill(te(E::RecentNotSaved), &[&e]));
    }
    Ok(Outcome::say(message))
}
