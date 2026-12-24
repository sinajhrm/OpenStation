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
//! a name, a pattern or `@sel`). Parts and work objects also take
//! `id:<n>`: the one object with that id, whatever it is called (names
//! need not be unique; `display.list` shows the ids of those that are not).
//! The collision commands name bodies ([`bodies`]): the robot's base, links
//! and tool and the visible parts, by name or by group.

use super::ApiError;
use crate::align::{FrameChoice, MoveItem};
use crate::state::AppState;
use kine::collide::BodyKey;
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

/// The number of an `id:<n>` entry: one object by its id, whatever it is
/// called. `None` for anything else (an entry such as `id:left` is a name).
fn id_entry(e: &str) -> Option<u64> {
    let (word, digits) = e.split_once(':')?;
    if !word.eq_ignore_ascii_case("id")
        || digits.is_empty()
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    digits.parse().ok()
}

/// The station's objects of a list: names (`*` wildcards), `@sel`, `@all`
/// (the parts and work objects, not the robot), and `id:<n>` — exactly the
/// object with that id, for when a name is not enough (two objects with
/// one name, a name with a comma in it).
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
        } else if let Some(n) = id_entry(e) {
            let id = ObjectId(n);
            if state.station.object(id).is_none() {
                return Err(ApiError::unknown_name(
                    e,
                    format!("the station has no object with id {n} (display.list shows the ids)"),
                ));
            }
            push_unique(&mut out, id);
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

/// What is selected among the station's objects, as `@sel` reads it.
fn selected_objects(state: &AppState) -> Vec<ObjectId> {
    let mut out = state.selection.objects.clone();
    if let Some(id) = state.selected {
        push_unique(&mut out, id);
    }
    out
}

/// One object as a list entry that names it and nothing else: its name
/// when that reads back as exactly this object, else `id:<n>` (another
/// object has the name, or the name has a comma, a `*` or reads as a
/// keyword).
pub(crate) fn object_entry(state: &AppState, id: ObjectId) -> String {
    let by_id = format!("id:{}", id.0);
    let Some(obj) = state.station.object(id) else {
        return by_id;
    };
    let name = obj.name.as_str();
    let plain = !name.is_empty() && name.trim() == name && !name.contains([',', '*']);
    if plain && objects(state, name).is_ok_and(|found| found == [id]) {
        name.to_owned()
    } else {
        by_id
    }
}

/// `objects=` for a command on exactly these objects, as a window writes
/// it: `@sel` when they are what is selected, else one entry each
/// ([`objects`] reads it back as these objects and no others).
pub(crate) fn object_list(state: &AppState, ids: &[ObjectId]) -> String {
    let selected = selected_objects(state);
    if !ids.is_empty() && ids.len() == selected.len() && ids.iter().all(|id| selected.contains(id))
    {
        return "@sel".to_owned();
    }
    ids.iter()
        .map(|id| object_entry(state, *id))
        .collect::<Vec<_>>()
        .join(",")
}

/// The words that name groups of collision bodies.
const BODY_GROUPS: [&str; 4] = ["robot", "links", "tool", "parts"];

/// The bodies of the collision check a list names (`collision.check
/// bodies=`, `collision.matrix a= b=`): the robot's base (its name, such
/// as `IRB4600`), its links (`IRB4600_link1` …), its tool (the tool's name,
/// or in an opened backup `tool0`, the stub, without one) and the visible
/// parts, fixtures and obstacles, by name (`*` wildcards) or `id:<n>`; the
/// groups `robot` (base and links), `links`, `tool` and `parts`; `@sel`
/// and `@all` (or `all`). A body whose name is exactly a group word is that
/// body, not the group. A part the check leaves out (hidden, hanging under
/// the arm or the tool, or without a shape) is refused with the reason
/// when named, and left out of groups and patterns. On a station whose
/// robot has no tool, `tool` and `tool0` name no body and are refused with
/// the reason ([`crate::collision::NO_TOOL_BODY`]).
pub(crate) fn bodies(state: &AppState, list: &str) -> Result<Vec<BodyKey>, ApiError> {
    if state.robot.is_none() {
        return Err(ApiError::new(
            "there is no robot: the collision check's bodies are a robot's base, links and tool \
             and the parts around it (add a robot first)",
        ));
    }
    use crate::collision::{ToolBody, Unchecked};
    let known = crate::collision::bodies(state);
    let no_tool = crate::collision::tool_body(state) == Some(ToolBody::Absent);
    let visible = || known.iter().filter(|b| b.unchecked.is_none());
    // A body the check leaves out is refused, with the reason, rather than
    // resolved: the check would turn every pair off and read as "clear".
    let refusal = |b: &crate::collision::BodyEntry| {
        let name = &b.name;
        ApiError::new(match b.unchecked {
            Some(Unchecked::MovesWithArm) => format!(
                "{name} hangs under the robot's arm or tool, so it moves with it and is not \
                 checked for collisions (give it another parent to check it)"
            ),
            Some(Unchecked::NoShape) => format!(
                "{name} has no shape to check for collisions (no mesh, or one without triangles)"
            ),
            _ => format!(
                "{name} is hidden, and hidden objects are not checked for collisions \
                 (object.show objects={name} first)"
            ),
        })
    };
    let mut out = Vec::new();
    if entries(list).next().is_none() {
        return Err(ApiError::new(
            "name at least one body: a part, the robot's base, a link or the tool, or a group \
             (robot, links, tool, parts)",
        ));
    }
    for e in entries(list) {
        // A station's robot without a tool has no tool body: the group and
        // the flange's name are refused by name, never read as "clear"
        // (a part named so is still that part).
        if no_tool
            && (e.eq_ignore_ascii_case("tool") || e.eq_ignore_ascii_case("tool0"))
            && !known.iter().any(|b| b.name.eq_ignore_ascii_case(e))
        {
            return Err(ApiError::new(format!(
                "{e} names no collision body here: {}",
                crate::collision::NO_TOOL_BODY
            )));
        }
        let exact: Vec<&crate::collision::BodyEntry> = if e.contains('*') {
            Vec::new()
        } else {
            known
                .iter()
                .filter(|b| b.name.eq_ignore_ascii_case(e))
                .collect()
        };
        if !exact.is_empty() {
            if let [first, ..] = exact.as_slice()
                && exact.iter().all(|b| b.unchecked.is_some())
            {
                return Err(refusal(first));
            }
            exact
                .iter()
                .filter(|b| b.unchecked.is_none())
                .for_each(|b| push_unique(&mut out, b.key));
        } else if let Some(group) = BODY_GROUPS.iter().find(|g| g.eq_ignore_ascii_case(e)) {
            visible()
                .filter(|b| match *group {
                    "robot" => matches!(b.key, BodyKey::Link(_)),
                    "links" => matches!(b.key, BodyKey::Link(k) if k > 0),
                    "tool" => b.key == BodyKey::Tool,
                    _ => matches!(b.key, BodyKey::Object(_)),
                })
                .for_each(|b| push_unique(&mut out, b.key));
        } else if is_all(e) || e.eq_ignore_ascii_case("all") {
            visible().for_each(|b| push_unique(&mut out, b.key));
        } else if is_sel(e) {
            let selected = selected_objects(state);
            let found: Vec<BodyKey> = visible()
                .filter(|b| b.object.is_some_and(|id| selected.contains(&id)))
                .map(|b| b.key)
                .collect();
            if found.is_empty() {
                return Err(ApiError::new(
                    "nothing selected is a collision body (a visible part, the robot's base, a \
                     link or the tool)",
                ));
            }
            found.into_iter().for_each(|k| push_unique(&mut out, k));
        } else if let Some(n) = id_entry(e) {
            let body = known
                .iter()
                .find(|b| b.object.is_some_and(|id| id.0 == n))
                .ok_or_else(|| {
                    ApiError::unknown_name(
                        e,
                        format!(
                            "no collision body has id {n} (bodies are the robot's base, links \
                             and tool and the parts, fixtures and obstacles)"
                        ),
                    )
                })?;
            if body.unchecked.is_some() {
                return Err(refusal(body));
            }
            push_unique(&mut out, body.key);
        } else {
            let found: Vec<BodyKey> = visible()
                .filter(|b| glob(e, &b.name))
                .map(|b| b.key)
                .collect();
            if found.is_empty() {
                if let Some(h) = known
                    .iter()
                    .find(|b| b.unchecked.is_some() && glob(e, &b.name))
                {
                    return Err(refusal(h));
                }
                return Err(ApiError::unknown_name(
                    e,
                    format!(
                        "{e} names no collision body: a visible part, the robot's base, a link, \
                         the tool, or a group (robot, links, tool, parts)"
                    ),
                ));
            }
            found.into_iter().for_each(|k| push_unique(&mut out, k));
        }
    }
    if out.is_empty() {
        return Err(ApiError::new(format!(
            "{list} names no collision body (a group with nothing in it)"
        )));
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

    #[test]
    fn an_object_is_named_by_its_id_whatever_it_is_called() {
        use station_model::scene::Pose;
        let mut state = AppState::demo();
        let plate = state.object_by_name("Plate").unwrap();
        let mut add = |name: &str| {
            state
                .station
                .add_object(name, ObjectKind::Part, Pose::IDENTITY, None)
                .unwrap()
        };
        let twin = add("plate");
        let comma = add("bracket, v2");
        // By name, both plates; by id, one.
        assert_eq!(objects(&state, "Plate").unwrap(), [plate, twin]);
        assert_eq!(objects(&state, &format!("id:{}", twin.0)).unwrap(), [twin]);
        assert_eq!(
            objects(&state, &format!("ID:{}, id:{}", comma.0, plate.0)).unwrap(),
            [comma, plate]
        );
        // The name with a comma reads as two names, neither a part.
        assert!(objects(&state, "bracket, v2").is_err());
        // An id no object has is refused, by that word.
        let err = objects(&state, "id:987654").unwrap_err();
        assert_eq!(err.unknown.as_deref(), Some("id:987654"));
        assert!(err.message.contains("no object with id 987654"), "{err}");
        // Only digits make an id: anything else is a name.
        assert_eq!(id_entry("id:12"), Some(12));
        for name in ["id:", "id:left", "id:-1", "id:1.5", "wid:3", "12"] {
            assert_eq!(id_entry(name), None, "{name}");
        }
        assert!(
            objects(&state, "id:left")
                .unwrap_err()
                .message
                .contains("no part id:left")
        );

        // An entry that names one object and nothing else.
        let table = state.object_by_name("Table").unwrap();
        assert_eq!(object_entry(&state, table), "Table");
        assert_eq!(object_entry(&state, plate), format!("id:{}", plate.0));
        assert_eq!(object_entry(&state, twin), format!("id:{}", twin.0));
        assert_eq!(object_entry(&state, comma), format!("id:{}", comma.0));
        assert_eq!(object_entry(&state, ObjectId(987_654)), "id:987654");
        // A list reads back as exactly its objects.
        let ids = [comma, table, twin];
        let list = object_list(&state, &ids);
        assert_eq!(list, format!("id:{},Table,id:{}", comma.0, twin.0));
        assert_eq!(objects(&state, &list).unwrap(), ids);
        // What is selected is `@sel`, in any order.
        state.selected = Some(twin);
        state.selection.objects = vec![table];
        assert_eq!(object_list(&state, &[twin, table]), "@sel");
        assert_eq!(objects(&state, "@sel").unwrap(), [table, twin]);
        assert_eq!(object_list(&state, &[table]), "Table");
        assert_eq!(object_list(&state, &[]), "");
    }

    #[test]
    fn bodies_resolves_groups_globs_and_exact_names_first() {
        use station_model::scene::Pose;
        let links = |from: u8| (from..=6).map(BodyKey::Link).collect::<Vec<_>>();
        // The demo station's robot has no tool: no tool body, so the
        // group and the flange's name are refused by name with the reason,
        // alone or in a list; everything else resolves without a tool.
        let bare = AppState::demo();
        for list in ["tool0", "TOOL", "tool, links", "IRB4600_link3, tool0"] {
            let err = bodies(&bare, list).unwrap_err();
            assert!(
                err.message.contains("names no collision body here"),
                "{err}"
            );
            assert!(
                err.message.contains(crate::collision::NO_TOOL_BODY),
                "{err}"
            );
            assert_eq!(err.unknown, None, "{list}: a refusal, not a question");
        }
        assert_eq!(bodies(&bare, "robot").unwrap(), links(0));
        assert_eq!(bodies(&bare, "@all").unwrap().len(), 9);
        assert!(!bodies(&bare, "all").unwrap().contains(&BodyKey::Tool));
        // With the default tool mounted (no engine command mounts one).
        let mut state = AppState::demo();
        {
            let AppState { robot, station, .. } = &mut state;
            robot
                .as_mut()
                .unwrap()
                .set_tool(station, Some(crate::robot::ToolDef::default()))
                .unwrap();
        }
        let link3 = state.robot.as_ref().unwrap().links[2];
        let table = BodyKey::Object(state.object_by_name("Table").unwrap().0);
        let plate_id = state.object_by_name("Plate").unwrap();
        let plate = BodyKey::Object(plate_id.0);
        // Names, case ignored, in the order given; the tool by its name.
        assert_eq!(
            bodies(&state, "table, IRB4600_LINK3, ttool").unwrap(),
            [table, BodyKey::Link(3), BodyKey::Tool]
        );
        // The groups.
        assert_eq!(bodies(&state, "robot").unwrap(), links(0));
        assert_eq!(bodies(&state, "LINKS").unwrap(), links(1));
        assert_eq!(bodies(&state, "tool").unwrap(), [BodyKey::Tool]);
        let mut parts = bodies(&state, "parts").unwrap();
        parts.sort();
        let mut want = vec![table, plate];
        want.sort();
        assert_eq!(parts, want);
        // A pattern over every body's name, and everything.
        assert_eq!(bodies(&state, "IRB4600_link*").unwrap(), links(1));
        assert_eq!(bodies(&state, "@all").unwrap().len(), 10);
        assert_eq!(bodies(&state, "all").unwrap().len(), 10);
        // What is selected, of the bodies; nothing selected is refused.
        assert!(bodies(&state, "@sel").is_err());
        state.selected = Some(link3);
        state.selection.objects = vec![plate_id];
        let mut sel = bodies(&state, "@sel").unwrap();
        sel.sort();
        assert_eq!(sel, [BodyKey::Link(3), plate]);
        // By id.
        assert_eq!(
            bodies(&state, &format!("id:{}", plate_id.0)).unwrap(),
            [plate]
        );
        // A body named exactly like a group is that body, not the group.
        let cube = |state: &mut AppState| {
            state.station.add_mesh(station_model::mesh::Mesh::cuboid(
                glam::Vec3::splat(-5.0),
                glam::Vec3::splat(5.0),
            ))
        };
        let mesh = cube(&mut state);
        let named_parts = state
            .station
            .add_object("Parts", ObjectKind::Obstacle, Pose::IDENTITY, Some(mesh))
            .unwrap();
        assert_eq!(
            bodies(&state, "parts").unwrap(),
            [BodyKey::Object(named_parts.0)]
        );
        // A part without a shape is not in the check: named, it is refused
        // with the reason (a check limited to it would read as clear);
        // groups, patterns and everything leave it out.
        let empty = state
            .station
            .add_object("Ghost", ObjectKind::Obstacle, Pose::IDENTITY, None)
            .unwrap();
        let err = bodies(&state, "Ghost").unwrap_err();
        assert!(err.message.contains("Ghost has no shape"), "{err}");
        assert!(bodies(&state, &format!("id:{}", empty.0)).is_err());
        assert!(bodies(&state, "Gho*").is_err());
        assert!(
            !bodies(&state, "@all")
                .unwrap()
                .contains(&BodyKey::Object(empty.0))
        );
        // A part that hangs under a link moves with the arm: refused too.
        let mesh = cube(&mut state);
        let carried = state
            .station
            .add_object("Carried", ObjectKind::Part, Pose::IDENTITY, Some(mesh))
            .unwrap();
        assert_eq!(
            bodies(&state, "Carried").unwrap(),
            [BodyKey::Object(carried.0)]
        );
        state.station.set_parent(carried, Some(link3)).unwrap();
        let err = bodies(&state, "Carried").unwrap_err();
        assert!(err.message.contains("moves with it"), "{err}");
        assert!(bodies(&state, "Car*").is_err());
        assert!(
            !bodies(&state, "@all")
                .unwrap()
                .contains(&BodyKey::Object(carried.0))
        );
        // A misspelt name is a question about that name.
        let err = bodies(&state, "Tabel").unwrap_err();
        assert_eq!(err.unknown.as_deref(), Some("Tabel"));
        assert!(err.message.contains("names no collision body"), "{err}");
        // A hidden part is not checked: named, it is refused with the way
        // to show it; the groups leave it out.
        state.station.object_mut(plate_id).unwrap().display.visible = false;
        let err = bodies(&state, "Plate").unwrap_err();
        assert!(err.message.contains("Plate is hidden"), "{err}");
        assert!(err.message.contains("object.show objects=Plate"), "{err}");
        assert!(bodies(&state, "Pla*").is_err());
        assert!(!bodies(&state, "parts,table").unwrap().contains(&plate));
        assert!(!bodies(&state, "@all").unwrap().contains(&plate));
        // Without a robot there are no bodies.
        let err = bodies(&AppState::default(), "all").unwrap_err();
        assert!(err.message.contains("there is no robot"), "{err}");
        assert!(bodies(&state, " , ").is_err());
    }
}
