//! One rename for everything that has a name (F2, a slow second click on
//! a tree row, every right-click menu, the `rename` command): a station's
//! paths (their calls follow), targets, work objects and parts; an opened
//! backup's routines and data (targets, work objects, tools, …: the
//! declaration and every use, in every module).
//!
//! Many at once: a [`Pattern`] gives each thing its new name from a
//! template (`{name}`, `{num}`, `{n}`, `{n:3}`, `{path}`, `{wobj}`), text
//! before and after, and a find-and-replace; the targets of the paths
//! named can be renamed with them (their own pattern, numbered again in
//! each path). [`AppState::rename_plan`] says what every name would
//! become and what is wrong with it before anything changes;
//! [`AppState::apply_rename_plan`] does it as one undo step (a backup's
//! as one edit and one build). Swapping names (A→B, B→A) works.

use crate::i18n::{WorkText as W, tw};
use crate::journal::Step;
use crate::paths::fill;
use crate::selection::SelKey;
use crate::state::AppState;
use station_model::scene::{ObjectId, ObjectKind, TargetId};
use std::collections::{HashMap, HashSet};

/// What a rename renamed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Renamed {
    /// A station path.
    Path,
    /// A station target.
    Target,
    /// A station object (a work object, a part, …).
    Object,
    /// Something an opened backup declares (`routine`, `robtarget`, …).
    Backup(String),
}

impl Renamed {
    /// In a few words.
    #[must_use]
    pub fn word(&self) -> &str {
        match self {
            Self::Path => "path",
            Self::Target => "target",
            Self::Object => "object",
            Self::Backup(k) => k.as_str(),
        }
    }
}

/// One thing a rename can rename.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Thing {
    /// A station path (its index).
    Path(usize),
    /// A station target.
    Target(TargetId),
    /// A station object: a part, fixture, obstacle or work object.
    Object(ObjectId),
    /// A routine or data an opened backup declares, by its kind word
    /// (`routine`, `robtarget`, `wobjdata`, …) and its name now.
    Backup(String, String),
}

impl Thing {
    /// What kind of thing it is, for messages.
    #[must_use]
    pub fn renamed(&self) -> Renamed {
        match self {
            Self::Path(_) => Renamed::Path,
            Self::Target(_) => Renamed::Target,
            Self::Object(_) => Renamed::Object,
            Self::Backup(kind, _) => Renamed::Backup(kind.clone()),
        }
    }
}

/// One thing to rename, with what its name may be built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// What it is.
    pub thing: Thing,
    /// Its name now.
    pub name: String,
    /// The path (a backup's routine) it is renamed for: a move's path, or
    /// the path whose targets these are (`{path}`).
    pub path: Option<String>,
}

/// What a name must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    /// A RAPID name: a letter, then letters, digits or `_`, at most 32;
    /// not a word RAPID reserves or one of its instructions, functions or
    /// data types.
    pub rapid: bool,
    /// A path or routine: not `main`.
    pub path: bool,
}

/// How many names a batch is given (a `{n}` counter, a template, text
/// before and after, a find-and-replace).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    /// The new name with tokens: `{name}` the name now (after Find and
    /// Replace), `{num}` the digits it ends with, `{n}` the counter
    /// (`{n:3}`: three digits at least), `{path}` the path it belongs to
    /// (a path: its own new name), `{wobj}` a target's work object.
    pub template: String,
    /// Put in front.
    pub prefix: String,
    /// Put after.
    pub suffix: String,
    /// Text to look for in the name now (empty: none).
    pub find: String,
    /// What it becomes.
    pub replace: String,
    /// Find only the same capitals.
    pub match_case: bool,
    /// The counter's first value.
    pub start: i64,
    /// What the counter goes up by.
    pub step: i64,
    /// The counter's digits at least (zeros in front).
    pub digits: usize,
}

impl Default for Pattern {
    fn default() -> Self {
        Self {
            template: NAME_TOKEN.to_owned(),
            prefix: String::new(),
            suffix: String::new(),
            find: String::new(),
            replace: String::new(),
            match_case: false,
            start: 1,
            step: 1,
            digits: 0,
        }
    }
}

const NAME_TOKEN: &str = "{name}";

/// The tokens a template knows, for menus and messages.
pub const TOKENS: [&str; 6] = ["{name}", "{num}", "{n}", "{n:3}", "{path}", "{wobj}"];

impl Pattern {
    /// A pattern that numbers: `template` from `start` by `step`.
    #[must_use]
    pub fn numbered(template: &str, start: i64, step: i64) -> Self {
        Self {
            template: template.to_owned(),
            start,
            step,
            ..Self::default()
        }
    }

    /// It leaves every name as it is.
    #[must_use]
    pub fn keeps_names(&self) -> bool {
        let t = self.template.trim();
        (t.is_empty() || t == NAME_TOKEN)
            && self.prefix.is_empty()
            && self.suffix.is_empty()
            && self.find.is_empty()
    }

    /// The template has a counter.
    #[must_use]
    pub fn counts(&self) -> bool {
        tokens(&self.template)
            .is_ok_and(|found| found.iter().any(|t| t == "n" || t.starts_with("n:")))
    }

    /// The template's tokens are all known.
    ///
    /// # Errors
    /// A sentence naming the first unknown token or an unclosed brace.
    pub fn check(&self) -> Result<(), String> {
        for t in tokens(&self.template)? {
            if !known_token(&t) {
                return Err(fill(tw(W::RenameBadToken), &[&format!("{{{t}}}")]));
            }
        }
        Ok(())
    }

    /// The name `name` becomes with the counter at `n`.
    ///
    /// # Errors
    /// The template's own mistakes ([`Pattern::check`]).
    pub fn apply(
        &self,
        name: &str,
        n: i64,
        path: Option<&str>,
        wobj: Option<&str>,
    ) -> Result<String, String> {
        let base = if self.find.is_empty() {
            name.to_owned()
        } else {
            replace_text(name, &self.find, &self.replace, self.match_case)
        };
        let template = if self.template.trim().is_empty() {
            NAME_TOKEN
        } else {
            self.template.as_str()
        };
        let mut out = self.prefix.clone();
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let after = &rest[open + 1..];
            let close = after
                .find('}')
                .ok_or_else(|| tw(W::RenameUnclosed).to_owned())?;
            let token = after[..close].trim().to_ascii_lowercase();
            match token.as_str() {
                "name" => out.push_str(&base),
                "num" => out.push_str(trailing_digits(&base)),
                "path" => out.push_str(path.unwrap_or("")),
                "wobj" => out.push_str(wobj.unwrap_or("")),
                "n" => out.push_str(&padded(n, self.digits)),
                t => match t
                    .strip_prefix("n:")
                    .and_then(|d| d.trim().parse::<usize>().ok())
                {
                    Some(d) if d <= 12 => out.push_str(&padded(n, d)),
                    _ => return Err(fill(tw(W::RenameBadToken), &[&format!("{{{token}}}")])),
                },
            }
            rest = &after[close + 1..];
        }
        out.push_str(rest);
        out.push_str(&self.suffix);
        Ok(out.trim().to_owned())
    }
}

/// The tokens of a template (without braces, lower case), in order.
fn tokens(template: &str) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let close = after
            .find('}')
            .ok_or_else(|| tw(W::RenameUnclosed).to_owned())?;
        found.push(after[..close].trim().to_ascii_lowercase());
        rest = &after[close + 1..];
    }
    Ok(found)
}

fn known_token(t: &str) -> bool {
    matches!(t, "name" | "num" | "n" | "path" | "wobj")
        || t.strip_prefix("n:")
            .and_then(|d| d.trim().parse::<usize>().ok())
            .is_some_and(|d| d <= 12)
}

/// `n` with `digits` digits at least.
fn padded(n: i64, digits: usize) -> String {
    format!("{n:0digits$}")
}

/// The digits a name ends with (`Target_120` → `120`).
fn trailing_digits(name: &str) -> &str {
    let keep = name.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    &name[keep..]
}

/// `text` with every `find` replaced by `with` (capitals ignored unless
/// `match_case`).
fn replace_text(text: &str, find: &str, with: &str, match_case: bool) -> String {
    if find.is_empty() {
        return text.to_owned();
    }
    if match_case {
        return text.replace(find, with);
    }
    // ASCII lower case keeps every byte where it was.
    let hay = text.to_ascii_lowercase();
    let needle = find.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (i, _) in hay.match_indices(&needle) {
        if i < at {
            continue;
        }
        out.push_str(&text[at..i]);
        out.push_str(with);
        at = i + needle.len();
    }
    out.push_str(&text[at..]);
    out
}

/// A RAPID name: a letter, then letters, digits or `_`, at most 32
/// characters (kernel §2.3, verified; [`crate::program`]).
fn is_rapid_name(name: &str) -> bool {
    crate::program::check_ident(name).is_ok()
}

/// A word RAPID reserves (the verified list, `rapid_core::lexer`).
fn reserved_word(name: &str) -> bool {
    rapid_core::lexer::Kw::from_ident(name).is_some()
}

/// An instruction, function or data type of the RobotWare 6 manual's
/// catalogue (`rapid_core::target::rw6_catalog`). Not a RAPID rule: an
/// OpenStation choice, so a target is never called `MoveL` or `Offs`.
fn builtin_name(name: &str) -> bool {
    use std::sync::OnceLock;
    static BUILTINS: OnceLock<HashSet<String>> = OnceLock::new();
    BUILTINS
        .get_or_init(|| {
            rapid_core::target::rw6_catalog()
                .map(|e| e.name.to_ascii_lowercase())
                .collect()
        })
        .contains(&name.to_ascii_lowercase())
}

/// What is wrong with `new` as the new name of something called `old`
/// (`None`: nothing). `taken` says whether a name (lower case) is used by
/// something else.
#[must_use]
pub fn name_problem(
    new: &str,
    old: &str,
    rules: Rules,
    taken: impl Fn(&str) -> bool,
) -> Option<String> {
    let new = new.trim();
    if new.is_empty() {
        return Some(tw(W::RenameEmpty).to_owned());
    }
    if rules.rapid {
        if !is_rapid_name(new) {
            return Some(fill(tw(W::RenameNotRapid), &[&new]));
        }
        if reserved_word(new) {
            return Some(fill(tw(W::RenameRapidWord), &[&new]));
        }
        if builtin_name(new) {
            return Some(fill(tw(W::RenameBuiltin), &[&new]));
        }
        if rules.path && new.eq_ignore_ascii_case("main") {
            return Some(tw(W::RenameMainTaken).to_owned());
        }
    }
    if !new.eq_ignore_ascii_case(old) && taken(&new.to_ascii_lowercase()) {
        return Some(fill(tw(W::RenameTaken), &[&new]));
    }
    None
}

/// One line of a plan: what a name becomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanRow {
    /// What it is.
    pub thing: Thing,
    /// Its name now.
    pub old: String,
    /// What it would be called.
    pub new: String,
    /// A target of a path the batch names (not named itself).
    pub sub: bool,
    /// The path it is renamed for.
    pub path: Option<String>,
    /// Worth knowing (other paths that use the target too).
    pub note: Option<String>,
    /// Why it cannot be renamed so (nothing changes while any row has
    /// one).
    pub problem: Option<String>,
}

impl PlanRow {
    /// The name changes.
    #[must_use]
    pub fn changes(&self) -> bool {
        self.problem.is_none() && self.new != self.old
    }
}

/// What a batch rename would do, row by row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Every thing named, then the targets of the paths named.
    pub rows: Vec<PlanRow>,
}

impl Plan {
    /// Names that change.
    #[must_use]
    pub fn changed(&self) -> usize {
        self.rows.iter().filter(|r| r.changes()).count()
    }

    /// Rows with a problem.
    #[must_use]
    pub fn problems(&self) -> usize {
        self.rows.iter().filter(|r| r.problem.is_some()).count()
    }

    /// Names that stay as they are.
    #[must_use]
    pub fn unchanged(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.problem.is_none() && r.new == r.old)
            .count()
    }

    /// The first problem, with its name.
    #[must_use]
    pub fn first_problem(&self) -> Option<String> {
        self.rows
            .iter()
            .find_map(|r| r.problem.as_ref().map(|p| format!("{}: {p}", r.old)))
    }
}

/// A batch: how the things named get their names, and their paths'
/// targets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Batch {
    /// For the things named.
    pub pattern: Pattern,
    /// Their new names one by one, instead of the pattern (as many as
    /// things named).
    pub to: Vec<String>,
    /// For the targets of the paths named (`None`: they keep theirs).
    pub targets: Option<Pattern>,
    /// The targets' counter starts again in each path.
    pub each: bool,
}

impl Default for Batch {
    fn default() -> Self {
        Self {
            pattern: Pattern::default(),
            to: Vec::new(),
            targets: None,
            each: true,
        }
    }
}

impl AppState {
    /// What a name names that can be renamed (a station path, target or
    /// object; with a backup open, a routine or data of it).
    #[must_use]
    pub fn renamable(&self, name: &str) -> Option<Renamed> {
        if let Some(cell) = &self.cell {
            return cell.declared_kind(name).map(Renamed::Backup);
        }
        if self.program.path_index(name).is_some() {
            return Some(Renamed::Path);
        }
        if self.target_by_name(name).is_some() {
            return Some(Renamed::Target);
        }
        self.station
            .objects()
            .iter()
            .any(|o| o.name.eq_ignore_ascii_case(name) && renamable_kind(o.kind))
            .then_some(Renamed::Object)
    }

    /// Rename what `old` names to `new`: the same checks and the same one
    /// undo step as a batch of one ([`AppState::rename_plan`]).
    ///
    /// # Errors
    /// A sentence when nothing renamable is called `old`, `new` is not a
    /// usable name (a RAPID name, not a word RAPID keeps, not `main` for a
    /// path) or it is taken; nothing changes then.
    pub fn rename(&mut self, old: &str, new: &str) -> Result<Renamed, String> {
        let (old, new) = (old.trim(), new.trim());
        if new.is_empty() {
            return Err(tw(W::RenameEmpty).to_owned());
        }
        let item = self
            .rename_items_named(old)
            .into_iter()
            .find(|i| i.name.eq_ignore_ascii_case(old))
            .ok_or_else(|| fill(tw(W::RenameNothing), &[&old]))?;
        let kind = item.thing.renamed();
        if new == item.name {
            return Ok(kind);
        }
        let batch = Batch {
            to: vec![new.to_owned()],
            ..Batch::default()
        };
        let plan = self.rename_plan(&[item], &batch)?;
        self.apply_rename_plan(&plan)?;
        Ok(kind)
    }

    // ---- Many at once ----------------------------------------------------

    /// Every name in use, lower case: a new name must be none of them (a
    /// station's paths, targets and objects; a backup's every word).
    #[must_use]
    pub fn names_taken(&self) -> HashSet<String> {
        if let Some(cell) = &self.cell {
            return cell.words_in_use();
        }
        self.program
            .paths
            .iter()
            .map(|p| p.name.as_str())
            .chain(self.station.targets().iter().map(|t| t.name.as_str()))
            .chain(self.station.objects().iter().map(|o| o.name.as_str()))
            .map(str::to_ascii_lowercase)
            .collect()
    }

    /// What a thing's name must be.
    #[must_use]
    pub fn rename_rules(&self, thing: &Thing) -> Rules {
        match thing {
            Thing::Path(_) => Rules {
                rapid: true,
                path: true,
            },
            Thing::Target(_) => Rules {
                rapid: true,
                path: false,
            },
            Thing::Object(id) => Rules {
                rapid: self
                    .station
                    .object(*id)
                    .is_some_and(|o| o.kind == ObjectKind::WorkObject),
                path: false,
            },
            Thing::Backup(kind, _) => Rules {
                rapid: true,
                path: kind == "routine",
            },
        }
    }

    /// What a tree row (or a selected thing) renames: a move renames its
    /// target (a backup's move only when it goes to a declared target).
    #[must_use]
    pub fn rename_item(&self, key: SelKey) -> Option<Item> {
        match key {
            SelKey::Path(i) => self.program.paths.get(i).map(|p| Item {
                thing: Thing::Path(i),
                name: p.name.clone(),
                path: None,
            }),
            SelKey::Target(id) => self.station_target_item(id, None),
            SelKey::Move(i, k) => {
                let path = self.program.paths.get(i)?;
                let row = path.rows.get(k)?;
                self.station_target_item(row.target, Some(path.name.clone()))
            }
            SelKey::Object(id) => {
                let o = self.station.object(id)?;
                renamable_kind(o.kind).then(|| Item {
                    thing: Thing::Object(id),
                    name: o.name.clone(),
                    path: None,
                })
            }
            SelKey::CellRoutine(r) => {
                let name = self.cell.as_ref()?.build.routines.get(r)?.name.clone();
                Some(Item {
                    thing: Thing::Backup("routine".to_owned(), name.clone()),
                    name,
                    path: None,
                })
            }
            SelKey::CellTarget(t) => self.cell_target_item(t, None),
            SelKey::CellMove(m) => {
                let cell = self.cell.as_ref()?;
                let mv = cell.build.moves.get(m)?;
                let routine = cell.build.routines.get(mv.routine)?.name.clone();
                self.cell_target_item(mv.target?, Some(routine))
            }
        }
    }

    /// A backup's work object (its index in the frames) as a thing to
    /// rename.
    #[must_use]
    pub fn rename_frame_item(&self, frame: usize) -> Option<Item> {
        let cell = self.cell.as_ref()?;
        let name = cell.build.frames.get(frame)?.name.clone();
        let kind = cell.declared_kind(&name)?;
        Some(Item {
            thing: Thing::Backup(kind, name.clone()),
            name,
            path: None,
        })
    }

    /// Every renamable thing whose name `pattern` matches (`*` any run of
    /// characters, capitals ignored), in the program's order: paths
    /// (routines), then targets, then objects (data).
    #[must_use]
    pub fn rename_items_named(&self, pattern: &str) -> Vec<Item> {
        let hit = |n: &str| crate::api::glob(pattern, n);
        let mut out = Vec::new();
        if let Some(cell) = &self.cell {
            for (r, routine) in cell.build.routines.iter().enumerate() {
                if hit(&routine.name)
                    && let Some(it) = self.rename_item(SelKey::CellRoutine(r))
                {
                    out.push(it);
                }
            }
            let mut names: HashSet<String> =
                out.iter().map(|i| i.name.to_ascii_lowercase()).collect();
            for d in &cell.build.outline.data {
                let name = &d.name.display;
                if hit(name) && names.insert(name.to_ascii_lowercase()) {
                    out.push(Item {
                        thing: Thing::Backup(d.type_name.clone(), name.clone()),
                        name: name.clone(),
                        path: None,
                    });
                }
            }
            return out;
        }
        for (i, p) in self.program.paths.iter().enumerate() {
            if hit(&p.name) {
                out.push(Item {
                    thing: Thing::Path(i),
                    name: p.name.clone(),
                    path: None,
                });
            }
        }
        for t in self.station.targets() {
            if hit(&t.name)
                && let Some(it) = self.station_target_item(t.id, None)
            {
                out.push(it);
            }
        }
        for o in self.station.objects() {
            if hit(&o.name) && renamable_kind(o.kind) {
                out.push(Item {
                    thing: Thing::Object(o.id),
                    name: o.name.clone(),
                    path: None,
                });
            }
        }
        out
    }

    fn station_target_item(&self, id: TargetId, path: Option<String>) -> Option<Item> {
        let t = self.station.targets().iter().find(|t| t.id == id)?;
        Some(Item {
            thing: Thing::Target(id),
            name: t.name.clone(),
            path,
        })
    }

    fn cell_target_item(&self, t: usize, path: Option<String>) -> Option<Item> {
        let name = self.cell.as_ref()?.build.targets.get(t)?.name.clone();
        Some(Item {
            thing: Thing::Backup("robtarget".to_owned(), name.clone()),
            name,
            path,
        })
    }

    /// A target's work object's name (`{wobj}`), when it has one.
    fn wobj_of(&self, thing: &Thing) -> Option<String> {
        match thing {
            Thing::Target(id) => {
                let frame = self.station.targets().iter().find(|t| t.id == *id)?.frame?;
                self.station.object(frame).map(|o| o.name.clone())
            }
            Thing::Backup(kind, name) if kind == "robtarget" => {
                let cell = self.cell.as_ref()?;
                let t = cell.build.target_by_name(name)?;
                match cell.build.targets.get(t)?.frame {
                    crate::imported::FrameRef::Frame(f) => {
                        cell.build.frames.get(f).map(|f| f.name.clone())
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The targets a path (a backup's routine) moves to or through, as
    /// things to rename, in the order its moves first use them.
    fn path_target_items(&self, path: &Thing) -> Vec<Item> {
        match path {
            Thing::Path(i) => {
                let name = self.program.paths.get(*i).map(|p| p.name.clone());
                self.path_targets(*i)
                    .into_iter()
                    .filter_map(|t| self.station_target_item(t, name.clone()))
                    .collect()
            }
            Thing::Backup(kind, name) if kind == "routine" => {
                let Some(cell) = self.cell.as_ref() else {
                    return Vec::new();
                };
                let Some(r) = cell.build.routine_by_name(name) else {
                    return Vec::new();
                };
                cell.routine_targets(r)
                    .into_iter()
                    .filter_map(|t| self.cell_target_item(t, Some(name.clone())))
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// The paths (routines) using a target, by name.
    fn paths_using_target(&self, thing: &Thing) -> Vec<String> {
        match thing {
            Thing::Target(id) => self
                .paths_using(&[*id])
                .into_iter()
                .filter_map(|i| self.program.paths.get(i).map(|p| p.name.clone()))
                .collect(),
            Thing::Backup(kind, name) if kind == "robtarget" => {
                let Some(cell) = self.cell.as_ref() else {
                    return Vec::new();
                };
                let Some(t) = cell.build.target_by_name(name) else {
                    return Vec::new();
                };
                cell.routines_using(&[t])
                    .into_iter()
                    .filter_map(|r| cell.build.routines.get(r).map(|x| x.name.clone()))
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// What `batch` would make of `items` (and their paths' targets),
    /// row by row, with what is wrong with each new name. Nothing
    /// changes.
    ///
    /// # Errors
    /// A sentence for a template with an unknown token or a list of new
    /// names that does not fit the things named.
    pub fn rename_plan(&self, items: &[Item], batch: &Batch) -> Result<Plan, String> {
        self.rename_plan_taken(items, batch, &self.names_taken())
    }

    /// [`AppState::rename_plan`] with the names in use already gathered
    /// ([`AppState::names_taken`]).
    ///
    /// # Errors
    /// As [`AppState::rename_plan`].
    #[allow(clippy::too_many_lines)]
    pub fn rename_plan_taken(
        &self,
        items: &[Item],
        batch: &Batch,
        taken: &HashSet<String>,
    ) -> Result<Plan, String> {
        batch.pattern.check()?;
        if let Some(t) = &batch.targets {
            t.check()?;
        }
        let mut seen: HashSet<Thing> = HashSet::new();
        let named: Vec<&Item> = items
            .iter()
            .filter(|it| seen.insert(it.thing.clone()))
            .collect();
        if !batch.to.is_empty() && batch.to.len() != named.len() {
            return Err(fill(
                tw(W::RenameCountMismatch),
                &[&batch.to.len(), &named.len()],
            ));
        }
        let mut rows: Vec<PlanRow> = Vec::new();
        let mut n = batch.pattern.start;
        for (k, it) in named.iter().enumerate() {
            let new = match batch.to.get(k) {
                Some(to) => to.trim().to_owned(),
                None => {
                    // A path's own `{path}` is its name.
                    let path = it
                        .path
                        .clone()
                        .or_else(|| is_path(&it.thing).then(|| it.name.clone()));
                    let wobj = self.wobj_of(&it.thing);
                    batch
                        .pattern
                        .apply(&it.name, n, path.as_deref(), wobj.as_deref())?
                }
            };
            n = n.saturating_add(batch.pattern.step);
            rows.push(PlanRow {
                thing: it.thing.clone(),
                old: it.name.clone(),
                new,
                sub: false,
                path: it.path.clone(),
                note: None,
                problem: None,
            });
        }
        // A path's new name, for its targets' `{path}`.
        let new_path_name: HashMap<String, String> = rows
            .iter()
            .filter(|r| is_path(&r.thing))
            .map(|r| (r.old.to_ascii_lowercase(), r.new.clone()))
            .collect();
        if let Some(tp) = &batch.targets {
            let mut m = tp.start;
            let paths: Vec<Thing> = named
                .iter()
                .filter(|it| is_path(&it.thing))
                .map(|it| it.thing.clone())
                .collect();
            for p in &paths {
                if batch.each {
                    m = tp.start;
                }
                for t in self.path_target_items(p) {
                    if !seen.insert(t.thing.clone()) {
                        continue;
                    }
                    let owner = t.path.clone().unwrap_or_default();
                    let path_new = new_path_name
                        .get(&owner.to_ascii_lowercase())
                        .cloned()
                        .unwrap_or(owner);
                    let wobj = self.wobj_of(&t.thing);
                    let new = tp.apply(&t.name, m, Some(&path_new), wobj.as_deref())?;
                    m = m.saturating_add(tp.step);
                    rows.push(PlanRow {
                        thing: t.thing.clone(),
                        old: t.name.clone(),
                        new,
                        sub: true,
                        path: Some(path_new),
                        note: None,
                        problem: None,
                    });
                }
            }
        }
        // Targets other paths use too: their moves follow the new name.
        let batch_paths: HashSet<String> = rows
            .iter()
            .filter(|r| is_path(&r.thing))
            .map(|r| r.old.to_ascii_lowercase())
            .collect();
        for r in &mut rows {
            if r.new == r.old || is_path(&r.thing) {
                continue;
            }
            let others: Vec<String> = self
                .paths_using_target(&r.thing)
                .into_iter()
                .filter(|p| !batch_paths.contains(&p.to_ascii_lowercase()))
                .filter(|p| {
                    r.path
                        .as_deref()
                        .is_none_or(|own| !own.eq_ignore_ascii_case(p))
                })
                .collect();
            if !others.is_empty() {
                // A path's target (or a move's): the other paths using it
                // follow too; a target named itself: the paths using it.
                let word = if r.path.is_some() {
                    W::RenameAlsoUsedBy
                } else {
                    W::RenameUsedBy
                };
                r.note = Some(fill(tw(word), &[&others.join(", ")]));
            }
        }
        self.check_plan(&mut rows, taken);
        Ok(Plan { rows })
    }

    /// Mark each row whose new name cannot be.
    fn check_plan(&self, rows: &mut [PlanRow], taken: &HashSet<String>) {
        // Names this batch takes away free up.
        let leaving: HashSet<String> = rows
            .iter()
            .filter(|r| r.new != r.old)
            .map(|r| r.old.to_ascii_lowercase())
            .collect();
        let mut count: HashMap<String, usize> = HashMap::new();
        for r in rows.iter() {
            *count.entry(r.new.to_ascii_lowercase()).or_default() += 1;
        }
        for r in rows.iter_mut() {
            if r.new == r.old {
                continue;
            }
            let lower = r.new.to_ascii_lowercase();
            if let Thing::Backup(kind, name) = &r.thing
                && kind == "routine"
                && name.eq_ignore_ascii_case("main")
            {
                r.problem = Some(tw(W::RenameMainStays).to_owned());
                continue;
            }
            let rules = self.rename_rules(&r.thing);
            r.problem = name_problem(&r.new, &r.old, rules, |n| {
                taken.contains(n) && !leaving.contains(n)
            });
            if r.problem.is_none() && count.get(&lower).copied().unwrap_or(0) > 1 {
                r.problem = Some(fill(tw(W::RenameTwice), &[&r.new]));
            }
        }
    }

    /// Do what a plan says, as one undo step (a backup: one edit and one
    /// build). Returns how many names changed.
    ///
    /// # Errors
    /// A sentence when a row has a problem or nothing would change;
    /// nothing changes then.
    pub fn apply_rename_plan(&mut self, plan: &Plan) -> Result<usize, String> {
        if let Some(p) = plan.first_problem() {
            return Err(p);
        }
        let changes: Vec<&PlanRow> = plan.rows.iter().filter(|r| r.changes()).collect();
        if changes.is_empty() {
            return Err(tw(W::RenameNoChange).to_owned());
        }
        let label = match changes.as_slice() {
            [one] => fill(tw(W::JournalRename), &[&one.old, &one.new]),
            many => fill(tw(W::JournalRenameMany), &[&many.len()]),
        };
        if self.cell.is_some() {
            let pairs: Vec<(String, String)> = changes
                .iter()
                .map(|r| (r.old.clone(), r.new.clone()))
                .collect();
            return self.edit_backup(|c| c.rename_many(&pairs));
        }
        let mut steps: Vec<Step> = Vec::new();
        // Paths and the calls to them, all at once (a swap stays a swap).
        let path_map: HashMap<String, String> = changes
            .iter()
            .filter(|r| matches!(r.thing, Thing::Path(_)))
            .map(|r| (r.old.to_ascii_lowercase(), r.new.clone()))
            .collect();
        if !path_map.is_empty() {
            steps.push(Step::Program(Box::new(self.program.clone())));
            for r in &changes {
                if let Thing::Path(i) = r.thing
                    && let Some(p) = self.program.paths.get_mut(i)
                {
                    p.name.clone_from(&r.new);
                }
            }
            // The calls follow (those of a main as written too), and the
            // paths' places in the module's layout.
            for p in self.program.routines_mut() {
                for c in &mut p.calls {
                    if let Some(new) = path_map.get(&c.path.to_ascii_lowercase()) {
                        c.path.clone_from(new);
                    }
                }
            }
            for item in &mut self.program.doc.layout {
                if let crate::program::LayoutItem::Path(name) = item
                    && let Some(new) = path_map.get(&name.to_ascii_lowercase())
                {
                    name.clone_from(new);
                }
            }
        }
        for r in &changes {
            match r.thing {
                Thing::Target(id) => {
                    if let Some(before) = self.station.rename_target(id, &r.new) {
                        steps.push(Step::TargetName { id, name: before });
                    }
                }
                Thing::Object(id) => {
                    if let Some(o) = self.station.object_mut(id) {
                        let before = std::mem::replace(&mut o.name, r.new.clone());
                        steps.push(Step::ObjectName { id, name: before });
                    }
                }
                Thing::Path(_) | Thing::Backup(..) => {}
            }
        }
        let n = changes.len();
        self.journal.record(Step::Batch(steps), label, None);
        Ok(n)
    }
}

fn is_path(thing: &Thing) -> bool {
    match thing {
        Thing::Path(_) => true,
        Thing::Backup(kind, _) => kind == "routine",
        _ => false,
    }
}

/// Objects a user names (not the robot's own parts).
fn renamable_kind(k: ObjectKind) -> bool {
    matches!(
        k,
        ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle | ObjectKind::WorkObject
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn station_things_rename_with_one_undo_step_each() {
        let mut s = AppState::demo();
        let path = s.program.paths[0].name.clone();
        let target = s.station.targets()[0].name.clone();
        let wobj = s
            .station
            .objects()
            .iter()
            .find(|o| o.kind == ObjectKind::WorkObject)
            .unwrap()
            .name
            .clone();
        let undo = s.journal.undo_len();
        assert_eq!(s.rename(&path, "Weld_A").unwrap(), Renamed::Path);
        assert_eq!(s.rename(&target, "pCorner").unwrap(), Renamed::Target);
        assert_eq!(s.rename(&wobj, "wFixture").unwrap(), Renamed::Object);
        assert_eq!(s.journal.undo_len(), undo + 3);
        assert!(s.program.path_index("Weld_A").is_some());
        assert!(s.target_by_name("pCorner").is_some());
        // Refused: taken, not a RAPID name, nothing of that name.
        assert!(s.rename("pCorner", "Weld_A").is_err());
        assert!(s.rename("pCorner", "2bad").is_err());
        assert!(s.rename("nothing", "x").is_err());
        // The program still builds with the new names.
        let robot = s.robot.as_ref().unwrap();
        let src = crate::program::generate_source(&s.station, Some(robot), &s.program).unwrap();
        assert!(src.contains("PROC Weld_A()"), "{src}");
        assert!(src.contains("pCorner"), "{src}");
        assert!(src.contains("wFixture"), "{src}");
        // Undo puts the target's name back.
        s.undo().unwrap();
        s.undo().unwrap();
        assert!(s.target_by_name(&target).is_some());
    }

    #[test]
    fn a_backup_name_changes_everywhere_in_one_edit() {
        let dir = std::env::temp_dir().join(format!("openstation-rename-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::imported::write_sample_backup(&dir).unwrap();
        let mut s = AppState::from_backup(crate::imported::ImportedCell::open(&dir).unwrap());
        let undo = s.journal.undo_len();
        assert_eq!(
            s.rename("Seam_1", "Seam_Front").unwrap(),
            Renamed::Backup("routine".to_owned())
        );
        assert_eq!(
            s.rename("pEdge", "pEdgeFront").unwrap(),
            Renamed::Backup("robtarget".to_owned())
        );
        let cell = s.cell.as_ref().unwrap();
        assert!(cell.build.is_clean());
        assert!(cell.build.routine_by_name("Seam_Front").is_some());
        assert!(cell.build.routine_by_name("Seam_1").is_none());
        assert!(cell.build.target_by_name("pEdgeFront").is_some());
        // main calls it by its new name.
        let main = cell.build.routine_by_name("main").unwrap();
        assert!(
            cell.build.routines[main]
                .calls
                .iter()
                .any(|c| c == "Seam_Front")
        );
        s.journal.sync_cell(s.cell.as_ref());
        assert_eq!(s.journal.undo_len(), undo + 2);
        assert!(s.rename("pEdgeFront", "pStart").is_err(), "taken");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_template_numbers_pads_keeps_numbers_and_replaces_text() {
        let p = Pattern::numbered("Cut_{n:2}", 1, 1);
        assert_eq!(p.apply("Path_10", 1, None, None).unwrap(), "Cut_01");
        assert_eq!(p.apply("Path_20", 12, None, None).unwrap(), "Cut_12");
        let p = Pattern::numbered("p{num}", 1, 1);
        assert_eq!(p.apply("Target_120", 1, None, None).unwrap(), "p120");
        let p = Pattern::numbered("{path}_{n}", 10, 10);
        assert_eq!(
            p.apply("Target_1", 20, Some("Cut_A"), None).unwrap(),
            "Cut_A_20"
        );
        let p = Pattern {
            prefix: "x".into(),
            suffix: "_old".into(),
            find: "TARGET".into(),
            replace: "t".into(),
            ..Pattern::default()
        };
        // Capitals ignored unless asked.
        assert_eq!(p.apply("Target_10", 1, None, None).unwrap(), "xt_10_old");
        let p = Pattern {
            find: "TARGET".into(),
            replace: "t".into(),
            match_case: true,
            ..Pattern::default()
        };
        assert_eq!(p.apply("Target_10", 1, None, None).unwrap(), "Target_10");
        assert!(Pattern::numbered("{what}", 1, 1).check().is_err());
        assert!(Pattern::numbered("Cut_{n", 1, 1).check().is_err());
        assert!(Pattern::numbered("Cut_{n:3}", 1, 1).counts());
        assert!(!Pattern::default().counts());
        assert!(Pattern::default().keeps_names());
    }

    #[test]
    fn many_names_with_their_targets_in_one_undo_step_and_swaps_work() {
        let mut s = AppState::demo();
        s.add_path();
        let names: Vec<String> = s.program.paths.iter().map(|p| p.name.clone()).collect();
        assert!(names.len() >= 2);
        let items: Vec<Item> = (0..names.len())
            .filter_map(|i| s.rename_item(SelKey::Path(i)))
            .collect();
        let batch = Batch {
            pattern: Pattern::numbered("Cut_{n:2}", 1, 1),
            targets: Some(Pattern::numbered("{path}_{n}", 10, 10)),
            ..Batch::default()
        };
        let plan = s.rename_plan(&items, &batch).unwrap();
        assert_eq!(plan.problems(), 0, "{:?}", plan.first_problem());
        assert_eq!(plan.rows[0].new, "Cut_01");
        let first_target = plan.rows.iter().find(|r| r.sub).unwrap();
        assert_eq!(first_target.new, "Cut_01_10");
        let undo = s.journal.undo_len();
        let n = s.apply_rename_plan(&plan).unwrap();
        assert_eq!(n, plan.changed());
        assert_eq!(s.journal.undo_len(), undo + 1);
        assert!(s.program.path_index("Cut_01").is_some());
        assert!(s.target_by_name("Cut_01_10").is_some());
        // Swap two names: A→B and B→A at once.
        let items: Vec<Item> = ["Cut_01", "Cut_02"]
            .iter()
            .flat_map(|n| s.rename_items_named(n))
            .collect();
        let swap = Batch {
            to: vec!["Cut_02".into(), "Cut_01".into()],
            ..Batch::default()
        };
        let plan = s.rename_plan(&items, &swap).unwrap();
        assert_eq!(plan.problems(), 0, "{:?}", plan.first_problem());
        s.apply_rename_plan(&plan).unwrap();
        assert_eq!(s.program.paths[0].name, "Cut_02");
        // One undo takes the swap back, another every name.
        s.undo().unwrap();
        assert_eq!(s.program.paths[0].name, "Cut_01");
        s.undo().unwrap();
        assert_eq!(s.program.paths[0].name, names[0]);
        // Problems: twice the same, a RAPID word, taken, main.
        let items = s.rename_items_named("*");
        let paths: Vec<Item> = items
            .iter()
            .filter(|i| matches!(i.thing, Thing::Path(_)))
            .cloned()
            .collect();
        let same = Batch {
            pattern: Pattern::numbered("Same", 1, 1),
            ..Batch::default()
        };
        let plan = s.rename_plan(&paths, &same).unwrap();
        assert!(plan.problems() >= 2);
        assert!(s.apply_rename_plan(&plan).is_err());
        let word = Batch {
            to: vec!["MoveL".into()],
            ..Batch::default()
        };
        let plan = s.rename_plan(&paths[..1], &word).unwrap();
        assert!(plan.rows[0].problem.is_some());
        let main = Batch {
            to: vec!["main".into()],
            ..Batch::default()
        };
        assert!(
            s.rename_plan(&paths[..1], &main).unwrap().rows[0]
                .problem
                .is_some()
        );
        let taken = s.station.targets()[0].name.clone();
        let clash = Batch {
            to: vec![taken],
            ..Batch::default()
        };
        assert!(
            s.rename_plan(&paths[..1], &clash).unwrap().rows[0]
                .problem
                .is_some()
        );
    }

    #[test]
    fn a_move_renames_its_target_and_names_its_path() {
        let s = AppState::demo();
        let item = s.rename_item(SelKey::Move(0, 0)).unwrap();
        assert!(matches!(item.thing, Thing::Target(_)));
        assert_eq!(item.path.as_deref(), Some(s.program.paths[0].name.as_str()));
        let plan = s
            .rename_plan(
                &[item],
                &Batch {
                    pattern: Pattern::numbered("{path}_{n}", 5, 5),
                    ..Batch::default()
                },
            )
            .unwrap();
        assert_eq!(plan.rows[0].new, format!("{}_5", s.program.paths[0].name));
    }
}
