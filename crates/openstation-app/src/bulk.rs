//! What uses what, and deleting several station things at once: the
//! targets of paths and the paths and moves that use targets (Select its
//! targets / Select paths using it), targets deleted with the moves that
//! use them, and paths deleted with their calls and the targets only they
//! use — each one undo step. The opened backup's twins live in
//! [`crate::imported`] (`delete_targets`, `delete_routines`,
//! `routine_use`, `routines_using`).

use crate::i18n::{WorkText as W, tw};
use crate::imported::ImportedCell;
use crate::journal::Step;
use crate::paths::fill;
use crate::program::{MoveKind, PathStep, ProgramPath};
use crate::state::AppState;
use station_model::scene::TargetId;
use std::collections::HashSet;

/// What deleting a station path would take with it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PathUse {
    /// Who calls it: `main` (when main calls it) and the paths that do.
    pub callers: Vec<String>,
    /// How many calls there are (main's counts one).
    pub calls: usize,
    /// Its targets no other path uses (they can go with it).
    pub own_targets: Vec<TargetId>,
    /// Its targets other paths use too (they stay).
    pub shared_targets: usize,
}

/// What [`AppState::delete_paths`] removed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PathsDeleted {
    /// The paths' names.
    pub paths: Vec<String>,
    /// Calls removed from other paths (and from main).
    pub calls: usize,
    /// Targets removed.
    pub targets: usize,
}

/// The targets a path's moves go to or through, each once, in order.
#[must_use]
pub fn targets_of_path(p: &ProgramPath) -> Vec<TargetId> {
    let mut out = Vec::new();
    for row in &p.rows {
        if let MoveKind::Circular { via } = row.kind
            && !out.contains(&via)
        {
            out.push(via);
        }
        if !out.contains(&row.target) {
            out.push(row.target);
        }
    }
    out
}

fn uses_any(row: &crate::program::ProgramRow, set: &HashSet<TargetId>) -> bool {
    set.contains(&row.target)
        || matches!(row.kind, MoveKind::Circular { via } if set.contains(&via))
}

impl AppState {
    /// The targets the given paths' moves use, each once.
    #[must_use]
    pub fn paths_targets(&self, paths: &[usize]) -> Vec<TargetId> {
        let mut out: Vec<TargetId> = Vec::new();
        for &i in paths {
            if let Some(p) = self.program.paths.get(i) {
                for t in targets_of_path(p) {
                    if !out.contains(&t) {
                        out.push(t);
                    }
                }
            }
        }
        out
    }

    /// The paths with a move to or through any of the targets.
    #[must_use]
    pub fn paths_using(&self, targets: &[TargetId]) -> Vec<usize> {
        let set: HashSet<TargetId> = targets.iter().copied().collect();
        self.program
            .paths
            .iter()
            .enumerate()
            .filter(|(_, p)| p.rows.iter().any(|r| uses_any(r, &set)))
            .map(|(i, _)| i)
            .collect()
    }

    /// The moves (path, row) to or through any of the targets.
    #[must_use]
    pub fn moves_using(&self, targets: &[TargetId]) -> Vec<(usize, usize)> {
        let set: HashSet<TargetId> = targets.iter().copied().collect();
        let mut out = Vec::new();
        for (i, p) in self.program.paths.iter().enumerate() {
            for (k, r) in p.rows.iter().enumerate() {
                if uses_any(r, &set) {
                    out.push((i, k));
                }
            }
        }
        out
    }

    /// What deleting a path would take with it: who calls it and which of
    /// its targets no other path uses.
    #[must_use]
    pub fn path_use(&self, index: usize) -> PathUse {
        let Some(p) = self.program.paths.get(index) else {
            return PathUse::default();
        };
        let mut callers = Vec::new();
        let mut calls = 0;
        if p.in_main {
            callers.push("main".to_owned());
            calls += 1;
        }
        for (i, other) in self.program.paths.iter().enumerate() {
            if i == index {
                continue;
            }
            let n = other
                .calls
                .iter()
                .filter(|c| c.path.eq_ignore_ascii_case(&p.name))
                .count();
            if n > 0 {
                callers.push(other.name.clone());
                calls += n;
            }
        }
        let others: HashSet<TargetId> = self
            .program
            .paths
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != index)
            .flat_map(|(_, q)| targets_of_path(q))
            .collect();
        let mine = targets_of_path(p);
        let shared_targets = mine.iter().filter(|t| others.contains(t)).count();
        PathUse {
            callers,
            calls,
            own_targets: mine.into_iter().filter(|t| !others.contains(t)).collect(),
            shared_targets,
        }
    }

    /// Take the paths out of main and remove every call of them from
    /// other paths (the paths stay). One undo step. Returns how many
    /// calls went.
    pub fn remove_calls_to(&mut self, paths: &[usize]) -> usize {
        let names: Vec<String> = paths
            .iter()
            .filter_map(|i| self.program.paths.get(*i).map(|p| p.name.clone()))
            .collect();
        if names.is_empty() {
            return 0;
        }
        let before = self.program.clone();
        let mut removed = 0;
        for (i, p) in self.program.paths.iter_mut().enumerate() {
            if paths.contains(&i) && p.in_main {
                p.in_main = false;
                removed += 1;
            }
            let n = p.calls.len();
            p.calls
                .retain(|c| !names.iter().any(|x| x.eq_ignore_ascii_case(&c.path)));
            removed += n - p.calls.len();
        }
        if removed > 0 {
            self.record_program(before, fill(tw(W::JournalUncall), &[&names.join(", ")]));
        }
        removed
    }

    /// Delete paths; with `calls`, also every call of them in other paths
    /// (main's call goes with a path either way); with `targets`, the
    /// targets no remaining path uses. One undo step.
    ///
    /// # Errors
    /// A sentence for an unknown path, or one another path calls when
    /// `calls` is off; nothing changes then.
    pub fn delete_paths(
        &mut self,
        paths: &[usize],
        calls: bool,
        targets: bool,
    ) -> Result<PathsDeleted, String> {
        let mut list = paths.to_vec();
        list.sort_unstable();
        list.dedup();
        if list.is_empty() || list.iter().any(|i| *i >= self.program.paths.len()) {
            return Err(tw(W::NoSuchPath).to_owned());
        }
        let names: Vec<String> = list
            .iter()
            .map(|i| self.program.paths[*i].name.clone())
            .collect();
        let is_deleted = |n: &str| names.iter().any(|x| x.eq_ignore_ascii_case(n));
        // Who else calls them.
        let callers: Vec<String> = self
            .program
            .paths
            .iter()
            .enumerate()
            .filter(|(i, p)| !list.contains(i) && p.calls.iter().any(|c| is_deleted(&c.path)))
            .map(|(_, p)| p.name.clone())
            .collect();
        if !calls && !callers.is_empty() {
            return Err(fill(
                tw(W::DeletePathCalled),
                &[&names.join(", "), &callers.join(", ")],
            ));
        }
        let before = self.program.clone();
        let mine: Vec<TargetId> = self.paths_targets(&list);
        let mut removed_calls = list
            .iter()
            .filter(|i| self.program.paths[**i].in_main)
            .count();
        for i in list.iter().rev() {
            self.program.paths.remove(*i);
        }
        for p in &mut self.program.paths {
            let n = p.calls.len();
            p.calls.retain(|c| !is_deleted(&c.path));
            removed_calls += n - p.calls.len();
        }
        let mut undo: Vec<Step> = Vec::new();
        if targets {
            for id in mine {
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
            fill(tw(W::JournalDeletePath), &[&names.join(", ")]),
            None,
        );
        Ok(PathsDeleted {
            paths: names,
            calls: removed_calls,
            targets: gone,
        })
    }

    /// Delete station targets; with `with_moves` also the moves that go to
    /// or through them (else a used target refuses the delete). One undo
    /// step. Returns how many targets and moves went.
    ///
    /// # Errors
    /// A sentence for an unknown target, or a used one without
    /// `with_moves`; nothing changes then.
    pub fn delete_targets(
        &mut self,
        ids: &[TargetId],
        with_moves: bool,
    ) -> Result<(usize, usize), String> {
        let mut list: Vec<TargetId> = Vec::with_capacity(ids.len());
        for id in ids {
            if !list.contains(id) {
                list.push(*id);
            }
        }
        if list.is_empty() {
            return Err(tw(W::NothingToDelete).to_owned());
        }
        let set: HashSet<TargetId> = list.iter().copied().collect();
        let used = self.moves_using(&list);
        if !used.is_empty() && !with_moves {
            let names: Vec<String> = list
                .iter()
                .filter(|id| self.program.rows_using(**id) > 0)
                .map(|id| self.target_name(*id))
                .take(8)
                .collect();
            return Err(fill(
                tw(W::DeleteTargetsUsed),
                &[&names.join(", "), &used.len()],
            ));
        }
        let before = self.program.clone();
        if !used.is_empty() {
            for p in &mut self.program.paths {
                if !p.rows.iter().any(|r| uses_any(r, &set)) {
                    continue;
                }
                let steps: Vec<PathStep> = p
                    .steps()
                    .into_iter()
                    .filter(|s| !matches!(s, PathStep::Move(r) if uses_any(r, &set)))
                    .collect();
                p.set_steps(steps);
            }
        }
        let mut undo: Vec<Step> = Vec::new();
        for id in &list {
            match self.apply_step(Step::RemoveTarget(*id)) {
                Ok(inverse) => undo.push(inverse),
                Err(e) => {
                    for inverse in undo.into_iter().rev() {
                        let _ = self.apply_step(inverse);
                    }
                    self.program = before;
                    return Err(e);
                }
            }
        }
        let n = undo.len();
        undo.reverse();
        undo.push(Step::Program(Box::new(before)));
        let label = if n == 1 {
            fill(
                tw(W::JournalDeleteTargets),
                &[&self.journal_name_hint(&list)],
            )
        } else {
            fill(tw(W::JournalDeleteTargets), &[&format!("{n}")])
        };
        self.journal.record(Step::Batch(undo), label, None);
        Ok((n, used.len()))
    }

    /// Delete station objects (parts, fixtures, obstacles, work objects)
    /// as one undo step. Returns their names.
    ///
    /// # Errors
    /// A sentence when one cannot go (the robot or its tool, objects hang
    /// below it, targets are expressed in it); nothing changes then.
    pub fn delete_objects(
        &mut self,
        ids: &[station_model::scene::ObjectId],
    ) -> Result<Vec<String>, String> {
        use station_model::scene::ObjectKind;
        let mut undo: Vec<Step> = Vec::new();
        let mut names = Vec::new();
        for id in ids {
            let Some(obj) = self.station.object(*id) else {
                continue;
            };
            let name = obj.name.clone();
            let refused = if matches!(
                obj.kind,
                ObjectKind::Robot | ObjectKind::RobotLink | ObjectKind::Tool
            ) {
                Err(fill(tw(W::DeleteObjectRefused), &[&name]))
            } else {
                self.apply_step(Step::RemoveObject(*id))
                    .map_err(|e| format!("{name}: {e}"))
            };
            match refused {
                Ok(inverse) => {
                    undo.push(inverse);
                    names.push(name);
                }
                Err(e) => {
                    for inverse in undo.into_iter().rev() {
                        let _ = self.apply_step(inverse);
                    }
                    return Err(e);
                }
            }
        }
        if undo.is_empty() {
            return Err(tw(W::NothingToDelete).to_owned());
        }
        undo.reverse();
        self.journal.record(
            Step::Batch(undo),
            fill(tw(W::JournalDeleteObjects), &[&names.join(", ")]),
            None,
        );
        Ok(names)
    }

    /// A station target's name ("?" when gone).
    fn target_name(&self, id: TargetId) -> String {
        self.station
            .targets()
            .iter()
            .find(|t| t.id == id)
            .map_or_else(|| "?".to_owned(), |t| t.name.clone())
    }

    fn journal_name_hint(&self, list: &[TargetId]) -> String {
        list.first()
            .map_or_else(String::new, |id| self.target_name(*id))
    }
}

impl ImportedCell {
    /// The routines with a move to or through any of the targets.
    #[must_use]
    pub fn routines_using(&self, targets: &[usize]) -> Vec<usize> {
        let set: HashSet<usize> = targets.iter().copied().collect();
        let mut out: Vec<usize> = self
            .build
            .moves
            .iter()
            .filter(|m| {
                m.target.is_some_and(|t| set.contains(&t))
                    || m.via.is_some_and(|t| set.contains(&t))
            })
            .map(|m| m.routine)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The moves to or through any of the targets.
    #[must_use]
    pub fn moves_using(&self, targets: &[usize]) -> Vec<usize> {
        let set: HashSet<usize> = targets.iter().copied().collect();
        self.build
            .moves
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                m.target.is_some_and(|t| set.contains(&t))
                    || m.via.is_some_and(|t| set.contains(&t))
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// The targets the given routines' moves use, each once.
    #[must_use]
    pub fn routines_targets(&self, routines: &[usize]) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        for &r in routines {
            for t in self.routine_targets(r) {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
        out
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glam::DVec3;
    use station_model::scene::Pose;

    /// Two paths sharing one target; B calls A.
    fn station() -> (AppState, [TargetId; 3]) {
        let mut s = AppState::demo();
        let mk = |s: &mut AppState, name: &str, x: f64| {
            s.station.add_target(
                name.to_owned(),
                Pose::from_translation(DVec3::new(x, 0.0, 700.0)),
                None,
            )
        };
        let a1 = mk(&mut s, "bA1", 1500.0);
        let shared = mk(&mut s, "bS", 1550.0);
        let b1 = mk(&mut s, "bB1", 1600.0);
        let ia = s.add_named_path("PA").unwrap();
        let ib = s.add_named_path("PB").unwrap();
        for (p, t) in [(ia, a1), (ia, shared), (ib, shared), (ib, b1)] {
            assert!(s.add_move(p, t, MoveKind::Linear));
        }
        s.program.paths[ib].calls.push(crate::program::PathCall {
            at: 0,
            path: "PA".to_owned(),
        });
        (s, [a1, shared, b1])
    }

    #[test]
    fn related_things_are_found_both_ways() {
        let (s, [a1, shared, b1]) = station();
        let ia = s.program.path_index("PA").unwrap();
        let ib = s.program.path_index("PB").unwrap();
        assert_eq!(s.paths_targets(&[ia]), vec![a1, shared]);
        assert_eq!(s.paths_using(&[shared]), vec![ia, ib]);
        assert_eq!(s.paths_using(&[b1]), vec![ib]);
        assert_eq!(s.moves_using(&[shared]).len(), 2);
        let u = s.path_use(ia);
        assert_eq!(u.callers, ["main", "PB"]);
        assert_eq!(u.calls, 2);
        assert_eq!(u.own_targets, vec![a1]);
        assert_eq!(u.shared_targets, 1);
    }

    #[test]
    fn a_called_path_goes_with_its_calls_and_own_targets_in_one_undo_step() {
        let (mut s, [a1, shared, _]) = station();
        let ia = s.program.path_index("PA").unwrap();
        let err = s.delete_paths(&[ia], false, false).unwrap_err();
        assert!(err.contains("PB"), "{err}");
        let undo = s.journal.undo_len();
        let targets = s.station.targets().len();
        let made = s.delete_paths(&[ia], true, true).unwrap();
        assert_eq!(made.calls, 2, "main's and PB's");
        assert_eq!(made.targets, 1, "only its own");
        assert!(s.program.path_index("PA").is_none());
        assert!(s.station.target_world_pose(a1).is_none());
        assert!(s.station.target_world_pose(shared).is_some());
        assert_eq!(s.station.targets().len(), targets - 1);
        assert_eq!(s.journal.undo_len(), undo + 1);
        s.undo().unwrap();
        assert!(s.program.path_index("PA").is_some());
        assert!(s.station.target_world_pose(a1).is_some());
        let ib = s.program.path_index("PB").unwrap();
        assert_eq!(s.program.paths[ib].calls.len(), 1);
    }

    #[test]
    fn calls_alone_go_and_the_path_stays() {
        let (mut s, _) = station();
        let ia = s.program.path_index("PA").unwrap();
        assert_eq!(s.remove_calls_to(&[ia]), 2);
        assert!(!s.program.paths[ia].in_main);
        assert!(s.path_use(ia).callers.is_empty());
    }

    #[test]
    fn targets_go_with_their_moves_only_when_asked_in_one_undo_step() {
        let (mut s, [a1, shared, b1]) = station();
        let err = s.delete_targets(&[a1, shared], false).unwrap_err();
        assert!(err.contains("bA1"), "{err}");
        let undo = s.journal.undo_len();
        let (t, m) = s.delete_targets(&[a1, shared], true).unwrap();
        assert_eq!((t, m), (2, 3));
        assert_eq!(s.journal.undo_len(), undo + 1);
        let ib = s.program.path_index("PB").unwrap();
        assert_eq!(s.program.paths[ib].rows.len(), 1);
        assert_eq!(s.program.paths[ib].rows[0].target, b1);
        s.undo().unwrap();
        assert!(s.station.target_world_pose(a1).is_some());
        assert_eq!(s.program.paths[ib].rows.len(), 2);
    }
}
