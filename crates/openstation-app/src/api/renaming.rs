//! The `rename` command: one thing (`name= to=`), several with their own
//! new names (`to=A,B,C`), or many from a template with a counter, text
//! before and after and a find-and-replace — and the targets of the paths
//! named with them (`targets=`). One undo step (a backup: one edit and one
//! build); `dry=true` only says what each name would become.

use super::refs::{self, Moves, Targets};
use super::{ApiError, Args, Call, Ctx, Outcome};
use crate::rename::{Batch, Item, Pattern, Plan};
use crate::selection::SelKey;
use crate::state::AppState;
use std::collections::HashSet;

/// The things a list names, in order: names and patterns (`*`) of paths,
/// targets, work objects and parts (a backup's routines and data), `@sel`
/// (what is selected), moves (`Path:1-3`: their targets, with their path)
/// and `path:Name` / `wobj:Name` (the targets of a path, of a work
/// object).
///
/// # Errors
/// When an entry names nothing that can be renamed.
pub(crate) fn items(state: &AppState, list: &str) -> Result<Vec<Item>, ApiError> {
    let mut out: Vec<Item> = Vec::new();
    let mut seen: HashSet<crate::rename::Thing> = HashSet::new();
    let mut push = |out: &mut Vec<Item>, it: Item| {
        if seen.insert(it.thing.clone()) {
            out.push(it);
        }
    };
    for e in list.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let lower = e.to_ascii_lowercase();
        if lower == "@sel" || lower == "@selection" {
            for key in selection_keys(state) {
                if let Some(it) = state.rename_item(key) {
                    push(&mut out, it);
                }
            }
        } else if lower.starts_with("path:") || lower.starts_with("wobj:") {
            let keys: Vec<SelKey> = match refs::targets(state, e)? {
                Targets::Station(v) => v.into_iter().map(SelKey::Target).collect(),
                Targets::Cell(v) => v.into_iter().map(SelKey::CellTarget).collect(),
            };
            for key in keys {
                if let Some(it) = state.rename_item(key) {
                    push(&mut out, it);
                }
            }
        } else if e.contains(':') {
            let keys: Vec<SelKey> = match refs::moves(state, e)? {
                Moves::Station(v) => v.into_iter().map(|(p, k)| SelKey::Move(p, k)).collect(),
                Moves::Cell(v) => v.into_iter().map(SelKey::CellMove).collect(),
            };
            for key in keys {
                if let Some(it) = state.rename_item(key) {
                    push(&mut out, it);
                }
            }
        } else {
            let found = state.rename_items_named(e);
            if found.is_empty() {
                return Err(ApiError::new(crate::paths::fill(
                    crate::i18n::tw(crate::i18n::WorkText::RenameNothing),
                    &[&e],
                )));
            }
            for it in found {
                push(&mut out, it);
            }
        }
    }
    Ok(out)
}

/// What is selected, paths first (a station's or a backup's), then
/// targets, objects and moves.
fn selection_keys(state: &AppState) -> Vec<SelKey> {
    let s = &state.selection;
    let mut keys: Vec<SelKey> = s.paths.iter().map(|&p| SelKey::Path(p)).collect();
    keys.extend(s.cell_routines.iter().map(|&r| SelKey::CellRoutine(r)));
    keys.extend(s.targets.iter().map(|&t| SelKey::Target(t)));
    keys.extend(s.cell_targets.iter().map(|&t| SelKey::CellTarget(t)));
    keys.extend(s.objects.iter().map(|&o| SelKey::Object(o)));
    keys.extend(s.path_moves.iter().map(|&(p, k)| SelKey::Move(p, k)));
    keys.extend(s.cell_moves.iter().map(|&m| SelKey::CellMove(m)));
    keys
}

/// A whole number (arithmetic allowed; negative too), or `default`.
fn int_or(a: &Args<'_>, key: &str, default: i64) -> Result<i64, ApiError> {
    match a.text(key) {
        None => Ok(default),
        Some(v) => crate::calc::eval(v)
            .filter(|x| x.is_finite() && x.fract() == 0.0 && x.abs() < 1e15)
            .map(|x| {
                #[allow(clippy::cast_possible_truncation, reason = "checked whole and small")]
                let n = x as i64;
                n
            })
            .ok_or_else(|| ApiError::new(format!("{key}={v} is not a whole number"))),
    }
}

/// The batch a call asks for.
///
/// # Errors
/// A value that is not a number, or nothing asked of the names.
pub(crate) fn batch(a: &Args<'_>) -> Result<Batch, ApiError> {
    let text = |k: &str| a.text(k).unwrap_or("").to_owned();
    let pattern = Pattern {
        template: a.text("template").unwrap_or("{name}").to_owned(),
        prefix: text("prefix"),
        suffix: text("suffix"),
        find: text("find"),
        replace: text("replace"),
        match_case: a.flag_or("case", false)?,
        start: int_or(a, "start", 1)?,
        step: int_or(a, "step", 1)?,
        digits: a.count_or("digits", 0)?.min(12),
    };
    let to: Vec<String> = a
        .text("to")
        .map(|t| t.split(',').map(|s| s.trim().to_owned()).collect())
        .unwrap_or_default();
    if !to.is_empty() && !pattern.keeps_names() {
        return Err(ApiError::new(
            "give to= or a template (prefix, suffix, find), not both",
        ));
    }
    let targets = match a.text("targets") {
        Some(t) => Some(Pattern {
            template: t.to_owned(),
            start: int_or(a, "tstart", 10)?,
            step: int_or(a, "tstep", 10)?,
            digits: a.count_or("tdigits", 0)?.min(12),
            ..Pattern::default()
        }),
        None => None,
    };
    if to.is_empty() && pattern.keeps_names() && targets.is_none() {
        return Err(ApiError::new(
            "rename needs to=, a template=, prefix=, suffix=, find= or targets=",
        ));
    }
    Ok(Batch {
        pattern,
        to,
        targets,
        each: a.flag_or("each", true)?,
    })
}

/// One line per name: `old -> new`, and why not when it cannot be.
fn rows(plan: &Plan) -> Vec<String> {
    plan.rows
        .iter()
        .map(|r| {
            let mut line = format!("{} -> {}", r.old, r.new);
            if r.sub {
                line.push_str("  (target)");
            }
            if let Some(p) = &r.problem {
                line.push_str("  ! ");
                line.push_str(p);
            } else if let Some(n) = &r.note {
                line.push_str("  · ");
                line.push_str(n);
            }
            line
        })
        .collect()
}

/// What a `rename` call would do, row by row (the Rename window's
/// preview); nothing changes. `taken`: the names in use, when known
/// (they take a while to gather in a large backup).
///
/// # Errors
/// What the command would refuse with.
pub(crate) fn plan(
    state: &AppState,
    call: &Call,
    taken: Option<&HashSet<String>>,
) -> Result<Plan, ApiError> {
    let a = Args { call };
    let found = items(state, a.need("name")?)?;
    if found.is_empty() {
        return Err(ApiError::new("names nothing to rename"));
    }
    let batch = batch(&a)?;
    let plan = match taken {
        Some(t) => state.rename_plan_taken(&found, &batch, t)?,
        None => state.rename_plan(&found, &batch)?,
    };
    Ok(plan)
}

pub(super) fn rename(ctx: &mut Ctx<'_>, a: &Args<'_>) -> Result<Outcome, ApiError> {
    let list = a.need("name")?;
    let state = &ctx.app.state;
    let found = items(state, list)?;
    if found.is_empty() {
        return Err(ApiError::new(format!("{list} names nothing to rename")));
    }
    let batch = batch(a)?;
    let plan = state.rename_plan(&found, &batch)?;
    if a.flag_or("dry", false)? {
        return Ok(Outcome {
            message: format!(
                "would rename {} ({} unchanged, {} problem(s))",
                plan.changed(),
                plan.unchanged(),
                plan.problems()
            ),
            rows: rows(&plan),
            reloaded: false,
        });
    }
    let n = ctx.app.state.apply_rename_plan(&plan)?;
    let changed: Vec<_> = plan.rows.iter().filter(|r| r.changes()).collect();
    let message = match changed.as_slice() {
        [one] => format!(
            "renamed {} {} to {}",
            one.thing.renamed().word(),
            one.old,
            one.new
        ),
        _ => format!("renamed {n}"),
    };
    Ok(Outcome {
        message,
        rows: rows(&plan),
        reloaded: false,
    })
}
