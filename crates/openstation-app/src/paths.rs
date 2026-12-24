//! The station program's paths as the user edits them: create, rename,
//! delete, reorder, reverse, call from `main` or not, teach a target from
//! the robot, add a move. Every change is one undo step: the program as it
//! was comes back whole ([`Step::Program`]), with the targets a change
//! created or removed ([`Step::Batch`]).

use crate::i18n::{WorkText as W, tw};
use crate::journal::Step;
use crate::program::{MoveKind, PathStep, Program, ProgramPath, ProgramRow};
use crate::state::AppState;
use station_model::scene::{ObjectId, ObjectKind, Pose, TargetId};

/// Put steps into a path at step position `pos` (its end when `None` or
/// past it).
pub(crate) fn insert_steps(path: &mut ProgramPath, pos: Option<usize>, new: Vec<PathStep>) {
    let mut steps = path.steps();
    let at = pos.unwrap_or(steps.len()).min(steps.len());
    for (k, s) in new.into_iter().enumerate() {
        steps.insert(at + k, s);
    }
    path.set_steps(steps);
}

/// The speed and zone a new move gets: joint moves travel, linear and
/// circular moves work (the user changes either in the row).
#[must_use]
pub fn default_motion(kind: MoveKind) -> (&'static str, &'static str) {
    match kind {
        MoveKind::Joint => ("v1000", "z50"),
        MoveKind::Linear | MoveKind::Circular { .. } => ("v200", "z1"),
    }
}

/// How a taught move is written ([`AppState::teach_target_with`]); the
/// default is what the Teach buttons write.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TeachHow<'a> {
    /// The new target's name (`None`: the next free `Target_N`).
    pub name: Option<&'a str>,
    /// Its place among the path's steps, calls and instructions counted
    /// (`None`: the end of the path).
    pub step: Option<usize>,
    /// Speed data other than the kind's default ([`default_motion`]).
    pub speed: Option<&'a str>,
    /// Zone data other than the kind's default.
    pub zone: Option<&'a str>,
}

/// Where [`AppState::order_paths`] puts paths in the order `main` calls
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathOrder {
    /// One place earlier.
    Up,
    /// One place later.
    Down,
    /// Together from this place (0 is first).
    To(usize),
}

/// Fill a `{}` template in order.
pub(crate) fn fill(template: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = template.to_owned();
    for a in args {
        out = out.replacen("{}", &a.to_string(), 1);
    }
    out
}

impl AppState {
    /// Record a program change already made: undo puts `before` back.
    /// Nothing is recorded when nothing changed.
    pub fn record_program(&mut self, before: Program, label: String) {
        if before != self.program {
            self.journal
                .record(Step::Program(Box::new(before)), label, None);
        }
    }

    /// Change the target RobotWare the station's program is written and
    /// checked for (ADR-009: the target can be changed later, and that
    /// re-checks everything: every build reads it from the program). The
    /// version is kept as the manuals write releases (`6.16.3` becomes
    /// `6.16.03`). One undo step; a version equal to the one set records
    /// nothing: versions are compared as versions (`6.16.3` equals
    /// `6.16.03`), so a station file that spells its RobotWare another way
    /// keeps its text. Returns whether it changed.
    ///
    /// # Errors
    /// A sentence naming the text when it is not a RobotWare version this
    /// build understands, or when a backup is open: a backup's RobotWare is
    /// the one its index names.
    pub fn set_robotware(&mut self, text: &str) -> Result<bool, String> {
        let text = text.trim();
        if self.cell.is_some() {
            return Err(tw(W::RobotWareFromBackup).to_owned());
        }
        let target = rapid_core::target::Target::parse(text)
            .map_err(|_| fill(tw(W::BadRobotWare), &[&text]))?;
        let same = rapid_core::target::Target::parse(&self.program.robotware)
            .is_ok_and(|now| now.version() == target.version());
        if same {
            return Ok(false);
        }
        let version = target.version().to_string();
        let before = self.program.clone();
        let old = std::mem::replace(&mut self.program.robotware, version.clone());
        self.record_program(before, fill(tw(W::JournalRobotWare), &[&old, &version]));
        Ok(true)
    }

    /// Choose which text the station's runs and builds use: its RAPID
    /// code as written, or the text its paths generate
    /// ([`crate::program::station_source`]). One undo step; the choice it
    /// already has records nothing. Returns whether it changed. A station
    /// may choose its code before it has any: a run then says what to do.
    ///
    /// # Errors
    /// A sentence when a backup is open and the paths are asked for: a
    /// backup always runs its own code.
    pub fn set_runs_from(&mut self, runs: crate::program::RunsFrom) -> Result<bool, String> {
        use crate::program::RunsFrom;
        if self.cell.is_some() {
            return match runs {
                RunsFrom::Code => Ok(false),
                RunsFrom::Paths => Err(tw(W::RunsCodeFromBackupPaths).to_owned()),
            };
        }
        if self.program.runs == runs {
            return Ok(false);
        }
        let before = self.program.clone();
        self.program.runs = runs;
        let label = match runs {
            RunsFrom::Code => tw(W::JournalRunsCode),
            RunsFrom::Paths => tw(W::JournalRunsPaths),
        };
        self.record_program(before, label.to_owned());
        Ok(true)
    }

    /// A name no station object, target or path uses (case-insensitive,
    /// as RAPID compares names): `base_10`, `base_20`, …
    #[must_use]
    pub fn unique_path_name(&self, base: &str) -> String {
        let taken = |n: &str| self.name_in_use(n);
        self.program.unique_path_name(base, &taken)
    }

    /// Whether a station object or target is called `name` (RAPID names
    /// ignore case).
    #[must_use]
    pub fn name_in_use(&self, name: &str) -> bool {
        self.station
            .objects()
            .iter()
            .any(|o| o.name.eq_ignore_ascii_case(name))
            || self
                .station
                .targets()
                .iter()
                .any(|t| t.name.eq_ignore_ascii_case(name))
    }

    /// What is wrong with `name` as the name of a new station target, if
    /// anything: a target is RAPID data, so it needs a free RAPID name that
    /// no part, target or path (a PROC of the same module) has.
    #[must_use]
    pub fn target_name_problem(&self, name: &str) -> Option<String> {
        let rules = crate::rename::Rules {
            rapid: true,
            path: false,
        };
        let taken = |n: &str| self.name_in_use(n) || self.program.path_index(n).is_some();
        crate::rename::name_problem(name, "", rules, taken)
    }

    /// A new target name: `Target_N` with N the next multiple of ten that
    /// nothing uses yet.
    pub fn new_target_name(&mut self) -> String {
        loop {
            let name = self.next_target_name();
            if !self.name_in_use(&name) && self.program.path_index(&name).is_none() {
                return name;
            }
        }
    }

    /// Add an empty path at the end, called from a generated `main` (a
    /// `main` as written stays as written: it calls the path once the path
    /// is marked for it, [`AppState::set_path_in_main`]). Returns its index.
    pub fn add_path(&mut self) -> usize {
        let name = self.unique_path_name("Path");
        let before = self.program.clone();
        self.program.paths.push(ProgramPath::new(name.clone()));
        self.record_program(before, fill(tw(W::JournalNewPath), &[&name]));
        self.program.paths.len() - 1
    }

    /// Add an empty path with this name (one undo step).
    ///
    /// # Errors
    /// As [`AppState::rename_path`] for the name.
    pub fn add_named_path(&mut self, name: &str) -> Result<usize, String> {
        let name = name.trim();
        if let Some(problem) = self.program.path_name_problem(name, None) {
            return Err(problem.to_string());
        }
        if self.name_in_use(name) {
            return Err(fill(tw(W::NameTaken), &[&name]));
        }
        let before = self.program.clone();
        self.program.paths.push(ProgramPath::new(name.to_owned()));
        self.record_program(before, fill(tw(W::JournalNewPath), &[&name]));
        Ok(self.program.paths.len() - 1)
    }

    /// Rename a path.
    ///
    /// # Errors
    /// A sentence when the name is not a RAPID name, is `main`, or is taken
    /// by another path, object or target.
    pub fn rename_path(&mut self, index: usize, name: &str) -> Result<(), String> {
        let name = name.trim();
        let Some(old) = self.program.paths.get(index).map(|p| p.name.clone()) else {
            return Err(tw(W::NoSuchPath).to_owned());
        };
        if old == name {
            return Ok(());
        }
        if let Some(problem) = self.program.path_name_problem(name, Some(index)) {
            return Err(problem.to_string());
        }
        if self.name_in_use(name) {
            return Err(fill(tw(W::NameTaken), &[&name]));
        }
        let before = self.program.clone();
        if let Some(p) = self.program.paths.get_mut(index) {
            name.clone_into(&mut p.name);
        }
        // The calls of the path follow it (a main as written included), and
        // its place in the module's layout.
        self.program.path_renamed(&old, name);
        self.record_program(before, fill(tw(W::JournalRenamePath), &[&old, &name]));
        Ok(())
    }

    /// Call path `callee` from path `caller` (one undo step): at step
    /// position `pos` of the caller ([`ProgramPath::order`]), or at its
    /// end.
    ///
    /// # Errors
    /// A sentence for an unknown path, a path calling itself, or a call
    /// that would come back to the caller.
    pub fn add_call(
        &mut self,
        caller: usize,
        callee: usize,
        pos: Option<usize>,
    ) -> Result<(), String> {
        if caller >= self.program.paths.len() || callee >= self.program.paths.len() {
            return Err(tw(W::NoSuchPath).to_owned());
        }
        if let Some(problem) = self.program.call_problem(caller, callee) {
            return Err(problem.to_string());
        }
        let name = self.program.paths[callee].name.clone();
        let before = self.program.clone();
        insert_steps(
            &mut self.program.paths[caller],
            pos,
            vec![PathStep::Call(name.clone())],
        );
        let into = self.program.paths[caller].name.clone();
        self.record_program(before, fill(tw(W::JournalAddCall), &[&into, &name]));
        Ok(())
    }

    /// Put steps into a path at step position `pos` (or the end), one undo
    /// step. Calls that would loop and moves to targets that are gone are
    /// left out; returns how many steps went in.
    ///
    /// # Errors
    /// A sentence for an unknown path, or when nothing could go in.
    pub fn insert_steps(
        &mut self,
        path: usize,
        pos: Option<usize>,
        steps: Vec<PathStep>,
        label: &str,
    ) -> Result<usize, String> {
        if path >= self.program.paths.len() {
            return Err(tw(W::NoSuchPath).to_owned());
        }
        let n = steps.len();
        let kept = self.usable_steps(path, steps)?;
        let count = kept.len();
        if count == 0 && n > 0 {
            return Err(tw(W::NothingToInsert).to_owned());
        }
        let before = self.program.clone();
        insert_steps(&mut self.program.paths[path], pos, kept);
        self.record_program(before, label.to_owned());
        Ok(count)
    }

    /// The steps that can go into `path`: moves whose targets exist, calls
    /// of existing paths that do not loop back to it.
    ///
    /// # Errors
    /// The first refused call's reason when every step is refused.
    fn usable_steps(&self, path: usize, steps: Vec<PathStep>) -> Result<Vec<PathStep>, String> {
        let mut kept = Vec::with_capacity(steps.len());
        let mut why: Option<String> = None;
        for s in steps {
            match &s {
                PathStep::Move(row) => {
                    let via_ok = match row.kind {
                        MoveKind::Circular { via } => self.station.target_world_pose(via).is_some(),
                        _ => true,
                    };
                    if self.station.target_world_pose(row.target).is_some() && via_ok {
                        kept.push(s);
                    } else {
                        why.get_or_insert_with(|| tw(W::TargetGoneSkipped).to_owned());
                    }
                }
                PathStep::Call(name) => match self.program.path_index(name) {
                    Some(callee) => match self.program.call_problem(path, callee) {
                        None => kept.push(s),
                        Some(p) => {
                            why.get_or_insert_with(|| p.to_string());
                        }
                    },
                    None => {
                        why.get_or_insert_with(|| fill(tw(W::CalleeGone), &[name]));
                    }
                },
                PathStep::Instr(_) => kept.push(s),
            }
        }
        match (kept.is_empty(), why) {
            (true, Some(w)) => Err(w),
            _ => Ok(kept),
        }
    }

    /// Move (or, with `copy`, copy) steps of one path to another place: in
    /// the same path or another, at step position `to_pos` of the
    /// destination (or its end). `from` are step positions in the source
    /// ([`ProgramPath::order`]); `to_pos` counts the destination's steps
    /// as they are before the move. One undo step. Returns how many went.
    ///
    /// # Errors
    /// A sentence for unknown paths or steps, or a call that would loop.
    pub fn move_steps(
        &mut self,
        from_path: usize,
        from: &[usize],
        to_path: usize,
        to_pos: Option<usize>,
        copy: bool,
    ) -> Result<usize, String> {
        let n = self.program.paths.len();
        if from_path >= n || to_path >= n {
            return Err(tw(W::NoSuchPath).to_owned());
        }
        let mut src = self.program.paths[from_path].steps();
        let mut picked: Vec<usize> = from.iter().copied().filter(|p| *p < src.len()).collect();
        picked.sort_unstable();
        picked.dedup();
        if picked.is_empty() {
            return Err(tw(W::NothingToInsert).to_owned());
        }
        let moving: Vec<PathStep> = picked.iter().map(|p| src[*p].clone()).collect();
        // Calls must not loop in the destination.
        for s in &moving {
            if let PathStep::Call(name) = s
                && let Some(callee) = self.program.path_index(name)
                && let Some(p) = self.program.call_problem(to_path, callee)
            {
                return Err(p.to_string());
            }
        }
        let before = self.program.clone();
        let label_from = self.program.paths[from_path].name.clone();
        let label_to = self.program.paths[to_path].name.clone();
        if from_path == to_path {
            // Within one path: take the steps out, then put them back where
            // the drop pointed (counted in the list before the removal).
            let at = to_pos.unwrap_or(src.len()).min(src.len());
            let shift = if copy {
                0
            } else {
                picked.iter().filter(|p| **p < at).count()
            };
            if !copy {
                for p in picked.iter().rev() {
                    src.remove(*p);
                }
            }
            let at = (at - shift).min(src.len());
            for (k, s) in moving.iter().enumerate() {
                src.insert(at + k, s.clone());
            }
            self.program.paths[from_path].set_steps(src);
        } else {
            if !copy {
                for p in picked.iter().rev() {
                    src.remove(*p);
                }
                self.program.paths[from_path].set_steps(src);
            }
            insert_steps(&mut self.program.paths[to_path], to_pos, moving.clone());
        }
        let label = if copy {
            fill(tw(W::JournalCopySteps), &[&moving.len(), &label_to])
        } else if from_path == to_path {
            fill(tw(W::JournalOrderSteps), &[&label_from])
        } else {
            fill(
                tw(W::JournalMoveSteps),
                &[&moving.len(), &label_from, &label_to],
            )
        };
        self.record_program(before, label);
        Ok(moving.len())
    }

    /// Remove steps of a path by step position (one undo step). Returns
    /// how many went.
    pub fn remove_steps(&mut self, path: usize, positions: &[usize]) -> usize {
        let Some(p) = self.program.paths.get(path) else {
            return 0;
        };
        let mut steps = p.steps();
        let mut picked: Vec<usize> = positions
            .iter()
            .copied()
            .filter(|i| *i < steps.len())
            .collect();
        picked.sort_unstable();
        picked.dedup();
        if picked.is_empty() {
            return 0;
        }
        let before = self.program.clone();
        for i in picked.iter().rev() {
            steps.remove(*i);
        }
        let name = p.name.clone();
        self.program.paths[path].set_steps(steps);
        self.record_program(
            before,
            fill(tw(W::JournalRemoveSteps), &[&picked.len(), &name]),
        );
        picked.len()
    }

    /// Delete a path; with `targets`, also the targets no other path uses.
    /// One undo step. Returns its name and how many targets went.
    ///
    /// # Errors
    /// A sentence for an unknown path.
    pub fn delete_path(&mut self, index: usize, targets: bool) -> Result<(String, usize), String> {
        if index >= self.program.paths.len() {
            return Err(tw(W::NoSuchPath).to_owned());
        }
        let before = self.program.clone();
        let Some(removed) = self.program.remove_path(index) else {
            return Err(tw(W::NoSuchPath).to_owned());
        };
        // Calls of the path go with it.
        for p in &mut self.program.paths {
            p.calls
                .retain(|c| !c.path.eq_ignore_ascii_case(&removed.name));
        }
        let mut undo: Vec<Step> = Vec::new();
        if targets {
            let mut ids: Vec<TargetId> = Vec::new();
            for row in &removed.rows {
                if let MoveKind::Circular { via } = row.kind
                    && !ids.contains(&via)
                {
                    ids.push(via);
                }
                if !ids.contains(&row.target) {
                    ids.push(row.target);
                }
            }
            for id in ids {
                if self.program.rows_using(id) == 0
                    && let Ok(inverse) = self.apply_step(Step::RemoveTarget(id))
                {
                    undo.push(inverse);
                }
            }
        }
        let gone = undo.len();
        // Undo: the targets back first (last removed first), then the
        // program that uses them.
        undo.reverse();
        undo.push(Step::Program(Box::new(before)));
        self.journal.record(
            Step::Batch(undo),
            fill(tw(W::JournalDeletePath), &[&removed.name]),
            None,
        );
        Ok((removed.name, gone))
    }

    /// Run a path the other way round (one undo step). Returns its name.
    pub fn reverse_path(&mut self, index: usize) -> Option<String> {
        let before = self.program.clone();
        let path = self.program.paths.get_mut(index)?;
        path.reverse();
        let name = path.name.clone();
        self.record_program(before, fill(tw(W::JournalReversePath), &[&name]));
        Some(name)
    }

    /// Run paths the other way round, all of them as one undo step.
    /// Returns how many there were.
    pub fn reverse_paths(&mut self, list: &[usize]) -> usize {
        let before = self.program.clone();
        let mut names = Vec::new();
        for &i in list {
            if let Some(path) = self.program.paths.get_mut(i) {
                path.reverse();
                names.push(path.name.clone());
            }
        }
        self.record_program(
            before,
            fill(tw(W::JournalReversePath), &[&names.join(", ")]),
        );
        names.len()
    }

    /// Put paths earlier or later in the order `main` calls them (the
    /// order of the program's paths), all of them at once and as one undo
    /// step: `Up` and `Down` move each one place, past the next path that
    /// is not moved (a path already first, or behind one that cannot move,
    /// stays); `To(k)` puts them together, in their order, from place `k`
    /// (0 is first) of the order without them. The selection's paths and
    /// moves follow. Returns the names of the paths whose place changed
    /// (none: nothing changed, nothing recorded).
    ///
    /// # Errors
    /// A sentence when the list is empty or names no path.
    pub fn order_paths(&mut self, list: &[usize], how: PathOrder) -> Result<Vec<String>, String> {
        let n = self.program.paths.len();
        let mut moving: Vec<usize> = list.to_vec();
        moving.sort_unstable();
        moving.dedup();
        if moving.is_empty() || moving.iter().any(|&i| i >= n) {
            return Err(tw(W::NoSuchPath).to_owned());
        }
        // order[place] = the index the path at that place has now.
        let mut order: Vec<usize> = (0..n).collect();
        match how {
            PathOrder::Up => {
                let mut floor = 0;
                for &i in &moving {
                    if i == floor {
                        floor += 1;
                    } else {
                        order.swap(i - 1, i);
                    }
                }
            }
            PathOrder::Down => {
                let mut end = n;
                for &i in moving.iter().rev() {
                    if i + 1 == end {
                        end -= 1;
                    } else {
                        order.swap(i, i + 1);
                    }
                }
            }
            PathOrder::To(place) => {
                let rest: Vec<usize> = (0..n).filter(|i| !moving.contains(i)).collect();
                let at = place.min(rest.len());
                order = rest[..at]
                    .iter()
                    .chain(&moving)
                    .chain(&rest[at..])
                    .copied()
                    .collect();
            }
        }
        let moved: Vec<String> = order
            .iter()
            .enumerate()
            .filter(|(place, old)| place != *old)
            .filter_map(|(_, &old)| self.program.paths.get(old).map(|p| p.name.clone()))
            .collect();
        if moved.is_empty() {
            return Ok(moved);
        }
        let before = self.program.clone();
        let mut slots: Vec<Option<ProgramPath>> = std::mem::take(&mut self.program.paths)
            .into_iter()
            .map(Some)
            .collect();
        self.program.paths = order.iter().filter_map(|&i| slots[i].take()).collect();
        // Where each path went (old index -> new place).
        let mut place_of = vec![0; n];
        for (place, &old) in order.iter().enumerate() {
            place_of[old] = place;
        }
        let sel = &mut self.selection;
        for p in &mut sel.paths {
            *p = place_of.get(*p).copied().unwrap_or(*p);
        }
        for (p, _) in &mut sel.path_moves {
            *p = place_of.get(*p).copied().unwrap_or(*p);
        }
        let named: Vec<String> = moving
            .iter()
            .map(|&i| before.paths[i].name.clone())
            .collect();
        self.record_program(before, fill(tw(W::JournalOrderPath), &[&named.join(", ")]));
        Ok(moved)
    }

    /// Move a path one place up or down in the order `main` calls them.
    /// `false` at the ends.
    pub fn move_path(&mut self, index: usize, up: bool) -> bool {
        let n = self.program.paths.len();
        let other = if up {
            index.checked_sub(1)
        } else {
            (index + 1 < n).then_some(index + 1)
        };
        let Some(other) = other.filter(|_| index < n) else {
            return false;
        };
        let before = self.program.clone();
        self.program.paths.swap(index, other);
        let name = self.program.paths[other].name.clone();
        self.record_program(before, fill(tw(W::JournalOrderPath), &[&name]));
        true
    }

    /// Whether `main` calls the path ([`Program::set_in_main`]: a `main`
    /// as written gets a call of it at its end, or loses its calls of it).
    pub fn set_path_in_main(&mut self, index: usize, on: bool) {
        let before = self.program.clone();
        let Some(name) = self.program.paths.get(index).map(|p| p.name.clone()) else {
            return;
        };
        self.program.set_in_main(index, on);
        self.record_program(before, fill(tw(W::JournalMainPath), &[&name]));
    }

    /// Whether `main` calls these paths, all of them as one undo step.
    /// Returns how many there were.
    pub fn set_paths_in_main(&mut self, list: &[usize], on: bool) -> usize {
        let before = self.program.clone();
        let mut names = Vec::new();
        for &i in list {
            if let Some(name) = self.program.paths.get(i).map(|p| p.name.clone()) {
                self.program.set_in_main(i, on);
                names.push(name);
            }
        }
        self.record_program(before, fill(tw(W::JournalMainPath), &[&names.join(", ")]));
        names.len()
    }

    /// Give every move of a path this speed and/or zone (one undo step).
    /// Returns how many moves changed.
    pub fn set_path_motion(
        &mut self,
        index: usize,
        speed: Option<&str>,
        zone: Option<&str>,
    ) -> usize {
        let before = self.program.clone();
        let Some(path) = self.program.paths.get_mut(index) else {
            return 0;
        };
        let mut changed = 0;
        for row in &mut path.rows {
            let old = (row.speed.clone(), row.zone.clone());
            if let Some(s) = speed {
                s.clone_into(&mut row.speed);
            }
            if let Some(z) = zone {
                z.clone_into(&mut row.zone);
            }
            if (row.speed.as_str(), row.zone.as_str()) != (old.0.as_str(), old.1.as_str()) {
                changed += 1;
            }
        }
        let name = path.name.clone();
        self.record_program(before, fill(tw(W::JournalPathMotion), &[&name]));
        changed
    }

    /// Append a move to a target at the end of a path (one undo step).
    /// `false` for an unknown path or target.
    pub fn add_move(&mut self, path: usize, target: TargetId, kind: MoveKind) -> bool {
        if path >= self.program.paths.len() || self.station.target_world_pose(target).is_none() {
            return false;
        }
        let (speed, zone) = default_motion(kind);
        let before = self.program.clone();
        let p = &mut self.program.paths[path];
        p.rows.push(ProgramRow::new(target, kind, speed, zone));
        let name = p.name.clone();
        self.record_program(before, fill(tw(W::JournalAddMove), &[&name]));
        true
    }

    /// Teach: a new target where the robot's flange is now (in `frame`, a
    /// work object, or the world), appended to `path` as a move of `kind`.
    /// One undo step. Returns the target and its name.
    ///
    /// # Errors
    /// A sentence when there is no robot, no such path, or `frame` is not a
    /// work object.
    pub fn teach_target(
        &mut self,
        path: usize,
        kind: MoveKind,
        frame: Option<ObjectId>,
    ) -> Result<(TargetId, String), String> {
        self.teach_target_with(path, kind, frame, TeachHow::default())
    }

    /// [`AppState::teach_target`], with the new target's name, the move's
    /// place among the path's steps and its speed and zone as `how` says.
    ///
    /// # Errors
    /// As [`AppState::teach_target`], and when the name is not a free RAPID
    /// name (the check every new target's name gets). Nothing changes then.
    pub fn teach_target_with(
        &mut self,
        path: usize,
        kind: MoveKind,
        frame: Option<ObjectId>,
        how: TeachHow<'_>,
    ) -> Result<(TargetId, String), String> {
        let tcp = self
            .robot
            .as_ref()
            .and_then(|r| r.tcp_world(&self.station))
            .ok_or_else(|| tw(W::NoRobotToTeach).to_owned())?;
        if path >= self.program.paths.len() {
            return Err(tw(W::NoSuchPath).to_owned());
        }
        let name = how.name.map(str::trim);
        if let Some(problem) = name.and_then(|n| self.target_name_problem(n)) {
            return Err(problem);
        }
        // The target is the frame the TCP (the flange with the robot's
        // tool) has now: position and orientation.
        let world = tcp;
        let local = self.local_in_frame(world, frame)?;
        let name = match name {
            Some(n) => n.to_owned(),
            None => self.new_target_name(),
        };
        let before = self.program.clone();
        let id = self.station.add_target(name.clone(), local, frame);
        let kind = match kind {
            // A taught point has no circle point of its own yet.
            MoveKind::Circular { .. } => MoveKind::Linear,
            k => k,
        };
        let (speed, zone) = default_motion(kind);
        let row = ProgramRow::new(
            id,
            kind,
            how.speed.unwrap_or(speed),
            how.zone.unwrap_or(zone),
        );
        let p = &mut self.program.paths[path];
        match how.step {
            None => p.rows.push(row),
            Some(at) => insert_steps(p, Some(at), vec![PathStep::Move(row)]),
        }
        self.journal.record(
            Step::Batch(vec![
                Step::Program(Box::new(before)),
                Step::RemoveTarget(id),
            ]),
            fill(tw(W::JournalTeach), &[&name]),
            None,
        );
        Ok((id, name))
    }

    /// A world pose expressed in a work object (or the world).
    ///
    /// # Errors
    /// A sentence when `frame` is not a work object of the station.
    pub fn local_in_frame(&self, world: Pose, frame: Option<ObjectId>) -> Result<Pose, String> {
        match frame {
            None => Ok(world),
            Some(f) => {
                let ok = self
                    .station
                    .object(f)
                    .is_some_and(|o| o.kind == ObjectKind::WorkObject);
                let frame_world = self.station.world_pose(f).filter(|_| ok);
                frame_world
                    .map(|fw| fw.inverse().compose(world))
                    .ok_or_else(|| tw(W::NotAWorkObject).to_owned())
            }
        }
    }

    /// The station's work objects, in list order.
    #[must_use]
    pub fn work_objects(&self) -> Vec<(ObjectId, String)> {
        self.station
            .objects()
            .iter()
            .filter(|o| o.kind == ObjectKind::WorkObject)
            .map(|o| (o.id, o.name.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::program;

    #[test]
    fn set_robotware_refuses_bad_text_and_backups() {
        let mut state = AppState::demo();
        assert_eq!(state.program.robotware, "6.10.01");
        // Text that is not a version, and a version of no known line, are
        // refused naming the text; nothing changes, nothing is recorded.
        for bad in ["nine", "6", "6.x", "9.1", ""] {
            let err = state.set_robotware(bad).unwrap_err();
            assert_eq!(err, fill(tw(W::BadRobotWare), &[&bad]), "{bad:?}");
        }
        assert_eq!(state.program.robotware, "6.10.01");
        assert_eq!(state.journal.undo_len(), 0);

        // With a backup open the backup's RobotWare stands: refused, even
        // for a good version, and the station's own is untouched.
        let root = std::env::temp_dir().join(format!(
            "openstation-paths-robotware-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let backup = root.join("SampleCell");
        crate::imported::write_sample_backup(&backup).unwrap();
        let mut state = AppState::default();
        state.import_backup(&backup).unwrap();
        let steps = state.journal.undo_len();
        let before = state.program.robotware.clone();
        assert_eq!(
            state.set_robotware("6.16.03").unwrap_err(),
            tw(W::RobotWareFromBackup)
        );
        assert_eq!(state.program.robotware, before);
        assert_eq!(state.journal.undo_len(), steps);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn set_robotware_is_one_undo_step() {
        let mut state = AppState::demo();
        // Written as the manuals write releases; surrounding spaces go.
        assert_eq!(state.set_robotware(" 6.16.3 "), Ok(true));
        assert_eq!(state.program.robotware, "6.16.03");
        assert_eq!(state.journal.undo_len(), 1);
        // The same version again records nothing.
        assert_eq!(state.set_robotware("6.16.03"), Ok(false));
        assert_eq!(state.journal.undo_len(), 1);
        // Every build reads the new target: the program builds for it.
        let built = program::build(&state.station, state.robot.as_ref(), &state.program).unwrap();
        assert!(built.is_clean(), "{:?}", built.diagnostics);
        // One undo puts the old version back, one redo the new one; the
        // step names both versions.
        let label = state.undo().unwrap();
        assert!(label.contains("RobotWare 6.10.01 to 6.16.03"), "{label:?}");
        assert_eq!(state.program.robotware, "6.10.01");
        assert_eq!(state.journal.undo_len(), 0);
        state.redo().unwrap();
        assert_eq!(state.program.robotware, "6.16.03");
    }

    #[test]
    fn set_robotware_compares_versions_not_spellings() {
        // A station file written by hand (or by an older build) keeps its
        // RobotWare as written: "6.16.3" loads as "6.16.3".
        let mut state = AppState::demo();
        state.program.robotware = "6.16.3".to_owned();
        // The same release spelled as the manuals write it is no change:
        // nothing recorded, the stored text untouched.
        for same in ["6.16.03", "6.16.3", " 6.16.003 "] {
            assert_eq!(state.set_robotware(same), Ok(false), "{same:?}");
        }
        assert_eq!(state.program.robotware, "6.16.3");
        assert_eq!(state.journal.undo_len(), 0);
        // Another release is a change, kept in the manuals' form.
        assert_eq!(state.set_robotware("6.16.4"), Ok(true));
        assert_eq!(state.program.robotware, "6.16.04");
        assert_eq!(state.journal.undo_len(), 1);
    }

    #[test]
    fn paths_are_added_renamed_reordered_and_each_change_undoes() {
        let mut state = AppState::demo();
        let i = state.add_path();
        assert_eq!(i, 1);
        assert_eq!(state.program.paths[1].name, "Path_20");
        // Bad and taken names are refused with a reason.
        assert!(state.rename_path(1, "2bad").is_err());
        assert!(state.rename_path(1, "main").is_err());
        assert!(state.rename_path(1, "path_10").is_err());
        assert!(state.rename_path(1, "Target_10").is_err());
        state.rename_path(1, "Contour").unwrap();
        assert!(state.move_path(1, true));
        assert_eq!(state.program.paths[0].name, "Contour");
        assert!(!state.move_path(0, true));
        state.set_path_in_main(0, false);
        assert!(!state.program.paths[0].in_main);
        // Four steps back: in main, order, name, the path itself.
        for _ in 0..4 {
            state.undo().unwrap();
        }
        assert_eq!(state.program.paths.len(), 1);
        assert_eq!(state.program.paths[0].name, "Path_10");
        state.redo().unwrap();
        assert_eq!(state.program.paths.len(), 2);
    }

    #[test]
    fn a_main_as_written_follows_renames_deletes_and_the_main_mark() {
        use crate::program::LayoutItem;
        let mut state = AppState::demo();
        let edge = state.add_named_path("Edge").unwrap();
        // main as written, calling both paths; the code has Edge first.
        state.program.make_main_explicit();
        state.program.doc.layout = vec![
            LayoutItem::Path("Edge".to_owned()),
            LayoutItem::Main,
            LayoutItem::Path("Path_10".to_owned()),
        ];
        let called = |state: &AppState| -> Vec<String> {
            let main = state.program.explicit_main().unwrap();
            main.calls.iter().map(|c| c.path.clone()).collect()
        };
        assert_eq!(called(&state), ["Path_10", "Edge"]);
        // Renamed: main's call follows, and the path keeps its place in the
        // module.
        state.rename_path(edge, "Rim").unwrap();
        assert_eq!(called(&state), ["Path_10", "Rim"]);
        assert_eq!(
            state.program.doc.layout[0],
            LayoutItem::Path("Rim".to_owned())
        );
        let robot = state.robot.as_ref();
        let text = program::generate_source(&state.station, robot, &state.program).unwrap();
        let (rim, main) = (text.find("PROC Rim()"), text.find("PROC main()"));
        assert!(rim.is_some() && rim < main, "{text}");
        assert!(
            text.contains("        Path_10;\n        Rim;\n    ENDPROC\n"),
            "{text}"
        );
        // Not called from main: main loses the call; one undo step.
        let steps = state.journal.undo_len();
        state.set_path_in_main(edge, false);
        assert_eq!(called(&state), ["Path_10"]);
        assert!(!state.program.in_main(edge) && state.program.in_main(0));
        assert_eq!(state.journal.undo_len(), steps + 1);
        // The same again changes nothing and records nothing.
        state.set_path_in_main(edge, false);
        assert_eq!(state.journal.undo_len(), steps + 1);
        state.undo().unwrap();
        assert_eq!(called(&state), ["Path_10", "Rim"]);
        // Several at once: all out, then all in again at main's end, in the
        // order given.
        assert_eq!(state.set_paths_in_main(&[0, edge], false), 2);
        assert!(called(&state).is_empty());
        assert_eq!(state.set_paths_in_main(&[edge, 0], true), 2);
        assert_eq!(called(&state), ["Rim", "Path_10"]);
        // Deleted: main's call and the path's place in the module go with
        // it, and come back with one undo.
        let (name, _) = state.delete_path(edge, false).unwrap();
        assert_eq!(name, "Rim");
        assert_eq!(called(&state), ["Path_10"]);
        assert_eq!(state.program.doc.layout.len(), 2);
        state.undo().unwrap();
        assert_eq!(called(&state), ["Rim", "Path_10"]);
        assert_eq!(state.program.doc.layout.len(), 3);
        // A trap routine: nothing calls it. main gets no call of it and no
        // undo step is recorded, alone or among paths that are called.
        let mut trap = ProgramPath::new("trSensor");
        trap.kind = program::PathKind::Trap;
        state.program.paths.push(trap);
        let trap = state.program.paths.len() - 1;
        let steps = state.journal.undo_len();
        state.set_path_in_main(trap, true);
        state.set_paths_in_main(&[trap, 0], true);
        state.set_path_in_main(trap, false);
        assert_eq!(called(&state), ["Rim", "Path_10"]);
        assert_eq!(state.journal.undo_len(), steps);
        // The command says why, and changes nothing: not the paths named
        // with the trap either.
        let mut app = crate::hook::AppAutomation::new(state);
        let run = |app: &mut crate::hook::AppAutomation, line: &str| {
            let mut ctx = crate::api::Ctx {
                app,
                settings: None,
            };
            crate::api::run(&mut ctx, &crate::api::Call::parse(line).unwrap())
                .map(|o| o.message)
                .map_err(|e| e.message)
        };
        run(&mut app, "path.main paths=Path_10 on=false").unwrap();
        let before = app.state.program.clone();
        let steps = app.state.journal.undo_len();
        let err = run(&mut app, "path.main paths=Path_10,trSensor on=true").unwrap_err();
        assert!(
            err.contains("main cannot call trSensor") && err.contains("trap routine"),
            "{err}"
        );
        assert!(!err.contains("Path_10"), "{err}");
        assert_eq!(app.state.program, before);
        // Not called from main is what a trap is: no refusal, no step.
        run(&mut app, "path.main paths=trSensor on=false").unwrap();
        assert_eq!(app.state.journal.undo_len(), steps);
        // The same under a generated main, where the trap's mark is read by
        // nothing and stays.
        app.state.program.main = program::MainDef::Generated;
        let before = app.state.program.clone();
        let err = run(&mut app, "path.main paths=trSensor").unwrap_err();
        assert!(err.contains("main cannot call trSensor"), "{err}");
        run(&mut app, "path.main paths=trSensor on=false").unwrap();
        assert_eq!(app.state.program, before);
        assert_eq!(app.state.journal.undo_len(), steps);
    }

    #[test]
    fn deleting_a_path_with_its_targets_undoes_in_one_step() {
        let mut state = AppState::demo();
        let targets = state.station.targets().len();
        let (name, gone) = state.delete_path(0, true).unwrap();
        assert_eq!(name, "Path_10");
        assert_eq!(gone, 4, "the three destinations and the circle point");
        assert_eq!(state.station.targets().len(), targets - 4);
        assert!(state.program.paths.is_empty());
        state.undo().unwrap();
        assert_eq!(state.station.targets().len(), targets);
        assert_eq!(state.program.paths[0].rows.len(), 3);
        // The program builds again: every row's target is back.
        let robot = state.robot.as_ref().unwrap();
        let sim = program::simulate(&state.station, robot, &state.program).unwrap();
        assert!(sim.report.error.is_none());
        state.redo().unwrap();
        assert_eq!(state.station.targets().len(), targets - 4);
    }

    #[test]
    fn a_taught_target_is_where_the_flange_is_and_the_program_reaches_it() {
        let mut state = AppState::demo();
        let t10 = state.target_by_name("Target_10").unwrap();
        state.move_robot_to_target(t10).unwrap();
        let wobj = state.object_by_name("wobj_plate").unwrap();
        let path = state.add_path();
        let (id, name) = state
            .teach_target(path, MoveKind::Joint, Some(wobj))
            .unwrap();
        assert_eq!(name, "Target_50");
        let a = state.station.target_world_pose(t10).unwrap();
        let b = state.station.target_world_pose(id).unwrap();
        assert!(a.translation.distance(b.translation) < 1e-6);
        assert!(a.rotation.angle_between(b.rotation) < 1e-6);
        assert!(state.add_move(path, t10, MoveKind::Linear));
        let robot = state.robot.as_ref().unwrap();
        let sim = program::simulate_path(&state.station, robot, &state.program, "Path_20").unwrap();
        assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
        // Undo the move, then the teach: the target goes with it.
        state.undo().unwrap();
        state.undo().unwrap();
        assert!(state.station.target_world_pose(id).is_none());
    }

    #[test]
    fn a_whole_path_gets_one_speed_and_zone() {
        let mut state = AppState::demo();
        let changed = state.set_path_motion(0, Some("v100"), None);
        assert_eq!(changed, 3);
        assert!(
            state.program.paths[0]
                .rows
                .iter()
                .all(|r| r.speed == "v100")
        );
        state.undo().unwrap();
        assert_eq!(state.program.paths[0].rows[0].speed, "v1000");
    }
}
