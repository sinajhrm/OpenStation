//! What the names in a command stand for: the station's targets, paths,
//! moves and parts, or — with a backup open — the backup's targets,
//! routines, moves and work objects.
//!
//! A list is comma separated. Each entry is a name (`*` matches any run
//! of characters, case ignored), `@sel` (what is selected), `@all`, or
//! for targets `path:Name` (the targets a path moves to) and `wobj:Name`
//! (the targets in a work object). Moves are
//! `Path:1-3,5` (1-based positions in the path; an entry without a path
//! continues the last one), `Path:*` or `@sel`. Paths and moves also take
//! `using:T` (those with a move to or through the targets `T` names:
//! a name, a pattern or `@sel`).

use super::ApiError;
use crate::align::{FrameChoice, MoveItem};
use crate::state::AppState;
use station_model::scene::{ObjectId, ObjectKind, TargetId};

/// Targets a command names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Targets {
    /// The station's.
    Station(Vec<TargetId>),
    /// The opened backup's (indices into its targets).
    Cell(Vec<usize>),
}

impl Targets {
    pub(crate) fn items(&self) -> Vec<MoveItem> {
        match self {
            Self::Station(v) => v.iter().map(|&t| MoveItem::Target(t)).collect(),
            Self::Cell(v) => v.iter().map(|&t| MoveItem::CellTarget(t)).collect(),
        }
    }
}

/// Moves a command names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Moves {
    /// The station's: `(path, row)`.
    Station(Vec<(usize, usize)>),
    /// The opened backup's (indices into its moves).
    Cell(Vec<usize>),
}

fn entries(list: &str) -> impl Iterator<Item = &str> {
    list.split(',').map(str::trim).filter(|e| !e.is_empty())
}

/// `name` matches `pattern` (`*` any run of characters, case ignored).
pub(crate) fn glob(pattern: &str, name: &str) -> bool {
    let p = pattern.to_ascii_lowercase();
    let n = name.to_ascii_lowercase();
    if !p.contains('*') {
        return p == n;
    }
    let parts: Vec<&str> = p.split('*').collect();
    let mut at = 0;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !n.starts_with(part) {
                return false;
            }
            at = part.len();
        } else if i == parts.len() - 1 {
            return n.len() >= at + part.len() && n.ends_with(part);
        } else {
            match n.get(at..).and_then(|rest| rest.find(part)) {
                Some(k) => at += k + part.len(),
                None => return false,
            }
        }
    }
    true
}

fn push_unique<T: PartialEq>(out: &mut Vec<T>, x: T) {
    if !out.contains(&x) {
        out.push(x);
    }
}

fn is_sel(e: &str) -> bool {
    e.eq_ignore_ascii_case("@sel") || e.eq_ignore_ascii_case("@selection")
}

fn is_all(e: &str) -> bool {
    e.eq_ignore_ascii_case("@all")
}

/// The targets of a list.
pub(crate) fn targets(state: &AppState, list: &str) -> Result<Targets, ApiError> {
    if let Some(cell) = &state.cell {
        let b = &cell.build;
        let mut out = Vec::new();
        for e in entries(list) {
            if is_sel(e) {
                for t in state.selection.backup_targets(state) {
                    push_unique(&mut out, t);
                }
            } else if is_all(e) {
                (0..b.targets.len()).for_each(|t| push_unique(&mut out, t));
            } else if let Some(p) = e.strip_prefix("path:") {
                for r in paths(state, p)? {
                    for t in cell.routine_targets(r) {
                        push_unique(&mut out, t);
                    }
                }
            } else if let Some(w) = e.strip_prefix("wobj:") {
                let f = b
                    .frames
                    .iter()
                    .position(|f| f.name.eq_ignore_ascii_case(w))
                    .ok_or_else(|| {
                        ApiError::unknown_name(w, format!("the backup has no work object {w}"))
                    })?;
                for (i, t) in b.targets.iter().enumerate() {
                    if t.frame == crate::imported::FrameRef::Frame(f) {
                        push_unique(&mut out, i);
                    }
                }
            } else {
                let found: Vec<usize> = b
                    .targets
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| glob(e, &t.name))
                    .map(|(i, _)| i)
                    .collect();
                if found.is_empty() {
                    return Err(ApiError::unknown_name(
                        e,
                        format!("the backup has no target {e}"),
                    ));
                }
                found.into_iter().for_each(|t| push_unique(&mut out, t));
            }
        }
        return Ok(Targets::Cell(out));
    }
    let mut out = Vec::new();
    for e in entries(list) {
        if is_sel(e) {
            for t in state.selection.station_targets(state) {
                push_unique(&mut out, t);
            }
        } else if is_all(e) {
            for t in state.station.targets() {
                push_unique(&mut out, t.id);
            }
        } else if let Some(p) = e.strip_prefix("path:") {
            for i in paths(state, p)? {
                for t in state.path_targets(i) {
                    push_unique(&mut out, t);
                }
            }
        } else if let Some(w) = e.strip_prefix("wobj:") {
            let id = state.object_by_name(w).map_err(|_| {
                ApiError::unknown_name(w, format!("the station has no work object {w}"))
            })?;
            for t in state.station.targets() {
                if t.frame == Some(id) {
                    push_unique(&mut out, t.id);
                }
            }
        } else {
            let found: Vec<TargetId> = state
                .station
                .targets()
                .iter()
                .filter(|t| glob(e, &t.name))
                .map(|t| t.id)
                .collect();
            if found.is_empty() {
                return Err(ApiError::unknown_name(
                    e,
                    format!("the station has no target {e}"),
                ));
            }
            found.into_iter().for_each(|t| push_unique(&mut out, t));
        }
    }
    Ok(Targets::Station(out))
}

/// The paths (a backup's routines) with a move to or through the targets
/// `list` names.
fn paths_using(state: &AppState, list: &str) -> Result<Vec<usize>, ApiError> {
    Ok(match targets(state, list)? {
        Targets::Station(v) => state.paths_using(&v),
        Targets::Cell(v) => state
            .cell
            .as_ref()
            .map(|c| c.routines_using(&v))
            .unwrap_or_default(),
    })
}

/// The paths of a list (a backup's routines with a backup open).
pub(crate) fn paths(state: &AppState, list: &str) -> Result<Vec<usize>, ApiError> {
    let names: Vec<String> = match &state.cell {
        Some(cell) => cell.build.routines.iter().map(|r| r.name.clone()).collect(),
        None => state.program.paths.iter().map(|p| p.name.clone()).collect(),
    };
    let mut out = Vec::new();
    for e in entries(list) {
        if is_sel(e) {
            let sel = if state.cell.is_some() {
                &state.selection.cell_routines
            } else {
                &state.selection.paths
            };
            sel.iter().for_each(|&i| push_unique(&mut out, i));
        } else if is_all(e) {
            (0..names.len()).for_each(|i| push_unique(&mut out, i));
        } else if let Some(t) = e.strip_prefix("using:") {
            paths_using(state, t)?
                .into_iter()
                .for_each(|i| push_unique(&mut out, i));
        } else {
            let found: Vec<usize> = names
                .iter()
                .enumerate()
                .filter(|(_, n)| glob(e, n))
                .map(|(i, _)| i)
                .collect();
            if found.is_empty() {
                return Err(ApiError::unknown_name(
                    e,
                    if state.cell.is_some() {
                        format!("the backup has no routine {e}")
                    } else {
                        format!("the station has no path {e}")
                    },
                ));
            }
            found.into_iter().for_each(|i| push_unique(&mut out, i));
        }
    }
    Ok(out)
}

/// Exactly one path.
pub(crate) fn path(state: &AppState, name: &str) -> Result<usize, ApiError> {
    match paths(state, name)?.as_slice() {
        [one] => Ok(*one),
        [] => Err(ApiError::unknown_name(
            name,
            format!("{name} names no path"),
        )),
        many => Err(ApiError::new(format!(
            "{name} names {} paths; name one",
            many.len()
        ))),
    }
}

/// 1-based positions `1-3`, `5`, `*` within `n` moves.
pub(crate) fn positions(spec: &str, n: usize) -> Result<Vec<usize>, ApiError> {
    if spec == "*" {
        return Ok((0..n).collect());
    }
    let bad = || ApiError::new(format!("{spec} is not a move position (1-{n})"));
    let one = |s: &str| -> Result<usize, ApiError> {
        let k = crate::calc::eval_int(s.trim())
            .and_then(|k| usize::try_from(k).ok())
            .ok_or_else(bad)?;
        if k == 0 || k > n {
            return Err(bad());
        }
        Ok(k - 1)
    };
    match spec.split_once('-') {
        Some((a, b)) if !a.trim().is_empty() => {
            let (a, b) = (one(a)?, one(b)?);
            Ok(if a <= b {
                (a..=b).collect()
            } else {
                (b..=a).rev().collect()
            })
        }
        _ => Ok(vec![one(spec)?]),
    }
}

/// The moves of a list.
pub(crate) fn moves(state: &AppState, list: &str) -> Result<Moves, ApiError> {
    let mut current: Option<usize> = None;
    if let Some(cell) = &state.cell {
        let mut out = Vec::new();
        for e in entries(list) {
            if is_sel(e) {
                state
                    .selection
                    .backup_moves(state)
                    .into_iter()
                    .for_each(|m| push_unique(&mut out, m));
                continue;
            }
            if let Some(t) = e.strip_prefix("using:") {
                if let Targets::Cell(v) = targets(state, t)? {
                    cell.moves_using(&v)
                        .into_iter()
                        .for_each(|m| push_unique(&mut out, m));
                }
                continue;
            }
            let (routine, spec) = match e.rsplit_once(':') {
                Some((p, s)) => {
                    let r = path(state, p)?;
                    current = Some(r);
                    (r, s)
                }
                None => (
                    current.ok_or_else(|| {
                        ApiError::new(format!("{e}: name the path first (Path:{e})"))
                    })?,
                    e,
                ),
            };
            let range = cell
                .build
                .routines
                .get(routine)
                .map(|r| r.moves.clone())
                .unwrap_or_default();
            for k in positions(spec, range.len())? {
                push_unique(&mut out, range.start + k);
            }
        }
        return Ok(Moves::Cell(out));
    }
    let mut out = Vec::new();
    for e in entries(list) {
        if is_sel(e) {
            state
                .selection
                .station_moves(state)
                .into_iter()
                .for_each(|m| push_unique(&mut out, m));
            continue;
        }
        if let Some(t) = e.strip_prefix("using:") {
            if let Targets::Station(v) = targets(state, t)? {
                state
                    .moves_using(&v)
                    .into_iter()
                    .for_each(|m| push_unique(&mut out, m));
            }
            continue;
        }
        let (p, spec) = match e.rsplit_once(':') {
            Some((p, s)) => {
                let i = path(state, p)?;
                current = Some(i);
                (i, s)
            }
            None => (
                current
                    .ok_or_else(|| ApiError::new(format!("{e}: name the path first (Path:{e})")))?,
                e,
            ),
        };
        let n = state.program.paths.get(p).map_or(0, |x| x.rows.len());
        for k in positions(spec, n)? {
            push_unique(&mut out, (p, k));
        }
    }
    Ok(Moves::Station(out))
}

/// The station's parts and work objects of a list (not the robot).
pub(crate) fn objects(state: &AppState, list: &str) -> Result<Vec<ObjectId>, ApiError> {
    let movable = |k: ObjectKind| crate::align::movable_kind(k);
    let mut out = Vec::new();
    for e in entries(list) {
        if is_sel(e) {
            state
                .selection
                .objects
                .iter()
                .chain(state.selected.iter())
                .for_each(|&o| push_unique(&mut out, o));
        } else if is_all(e) {
            state
                .station
                .objects()
                .iter()
                .filter(|o| movable(o.kind))
                .for_each(|o| push_unique(&mut out, o.id));
        } else {
            let found: Vec<ObjectId> = state
                .station
                .objects()
                .iter()
                .filter(|o| glob(e, &o.name))
                .map(|o| o.id)
                .collect();
            if found.is_empty() {
                return Err(ApiError::unknown_name(
                    e,
                    format!("the station has no part {e}"),
                ));
            }
            found.into_iter().for_each(|o| push_unique(&mut out, o));
        }
    }
    Ok(out)
}

/// Axes or a frame a command names.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Frame {
    /// The world.
    World,
    /// Each item's own axes.
    Own,
    /// Each item's work object (an object's: what it hangs on).
    WorkObject,
    /// A frame in the scene.
    Of(FrameChoice),
}

/// A frame: `world`, `own`, `wobj`, or the name of a target, work object
/// or part (the station's, or the backup's targets and work objects).
pub(crate) fn frame(state: &AppState, name: &str) -> Result<Frame, ApiError> {
    match name.to_ascii_lowercase().as_str() {
        "world" => return Ok(Frame::World),
        "own" | "tool" => return Ok(Frame::Own),
        "wobj" | "workobject" => return Ok(Frame::WorkObject),
        _ => {}
    }
    if let Some(cell) = &state.cell {
        if let Some(i) = cell
            .build
            .frames
            .iter()
            .position(|f| f.name.eq_ignore_ascii_case(name))
        {
            return Ok(Frame::Of(FrameChoice::CellFrame(i)));
        }
        if let Some(i) = cell.build.target_by_name(name) {
            return Ok(Frame::Of(FrameChoice::CellTarget(i)));
        }
    }
    if let Ok(id) = state.object_by_name(name) {
        return Ok(Frame::Of(FrameChoice::Object(id)));
    }
    if let Some(t) = state.target_by_name(name) {
        return Ok(Frame::Of(FrameChoice::Target(t)));
    }
    // `Part.top`, `Part.+x`, `Part.center` …: a frame on that face of a
    // part (an AI client says "onto the top of the table").
    if let Some((base, word)) = name.rsplit_once('.')
        && let Some(side) = crate::faces::Side::from_word(word)
    {
        let id = state
            .object_by_name(base)
            .map_err(|_| ApiError::unknown_name(base, format!("the station has no part {base}")))?;
        return crate::faces::face_frame(&state.station, id, side)
            .map(|p| Frame::Of(FrameChoice::Picked(p)))
            .ok_or_else(|| ApiError::new(format!("{base} has no {word} face (no shape)")));
    }
    Err(ApiError::unknown_name(
        name,
        format!(
            "{name} is not world, own, wobj, a target, work object or part, or Part.top / \
             Part.bottom / Part.+x … / Part.center"
        ),
    ))
}

/// What `targets=`, `objects=` and `paths=` name, as things to move (a
/// path: the targets it moves to).
pub(crate) fn move_items(
    state: &AppState,
    targets_list: Option<&str>,
    objects_list: Option<&str>,
    paths_list: Option<&str>,
) -> Result<Vec<MoveItem>, ApiError> {
    let mut out: Vec<MoveItem> = Vec::new();
    if let Some(l) = objects_list {
        if state.cell.is_some() {
            return Err(ApiError::new(
                "with a backup open, move its targets, work objects or paths",
            ));
        }
        objects(state, l)?
            .into_iter()
            .for_each(|o| push_unique(&mut out, MoveItem::Object(o)));
    }
    if let Some(l) = targets_list {
        targets(state, l)?
            .items()
            .into_iter()
            .for_each(|i| push_unique(&mut out, i));
    }
    if let Some(l) = paths_list {
        for p in paths(state, l)? {
            let items: Vec<MoveItem> = match &state.cell {
                Some(cell) => cell
                    .routine_targets(p)
                    .into_iter()
                    .map(MoveItem::CellTarget)
                    .collect(),
                None => state
                    .path_targets(p)
                    .into_iter()
                    .map(MoveItem::Target)
                    .collect(),
            };
            items.into_iter().for_each(|i| push_unique(&mut out, i));
        }
    }
    if out.is_empty() {
        return Err(ApiError::new(
            "name what to move: targets=…, objects=… or paths=…",
        ));
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn names_globs_and_positions() {
        assert!(glob("p*", "pStart"));
        assert!(glob("*End", "pArcEnd"));
        assert!(glob("p*c*d", "pArcMid"));
        assert!(!glob("p*x", "pStart"));
        assert!(glob("PSTART", "pStart"));
        assert_eq!(positions("2-4", 6).unwrap(), [1, 2, 3]);
        assert_eq!(positions("4-2", 6).unwrap(), [3, 2, 1]);
        assert_eq!(positions("*", 3).unwrap(), [0, 1, 2]);
        assert!(positions("7", 6).is_err());
        assert!(positions("0", 6).is_err());
    }
}
