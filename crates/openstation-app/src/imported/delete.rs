//! Deleting several things of an opened backup at once: targets (with the
//! moves that use them, when asked) and routines (with their calls and the
//! targets only they use, when asked). Every delete is one patch set: one
//! build and one undo step however many things go — a delete of 50
//! targets used to be 50 builds.

use std::collections::{HashMap, HashSet};

use rapid_core::lexer::Span;

use super::pathedit::{blank_line_before, own_lines, shown};
use super::{CellError, ImportedCell, Patch, Step, local_of};

/// What deleting a routine would take with it (the Delete path question).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoutineUse {
    /// The routines that call it, each once.
    pub callers: Vec<String>,
    /// How many call instructions there are.
    pub calls: usize,
    /// Its targets nothing else uses (they can go with it).
    pub own_targets: Vec<usize>,
    /// Its targets something else uses too (they stay).
    pub shared_targets: usize,
}

/// What [`ImportedCell::delete_routines`] removed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoutinesDeleted {
    /// The routines' names.
    pub routines: Vec<String>,
    /// Call instructions removed from other routines.
    pub calls: usize,
    /// Target declarations removed.
    pub targets: usize,
}

/// Count the identifiers of RAPID text (lower case), outside strings and
/// comments.
fn word_counts(text: &str, into: &mut HashMap<String, usize>) {
    let mut word = String::new();
    let mut in_string = false;
    let mut in_comment = false;
    for c in text.chars() {
        if in_comment {
            in_comment = c != '\n';
            continue;
        }
        if in_string {
            in_string = c != '"';
            continue;
        }
        if c.is_ascii_alphanumeric() || c == '_' {
            word.push(c.to_ascii_lowercase());
            continue;
        }
        if !word.is_empty() {
            *into.entry(std::mem::take(&mut word)).or_default() += 1;
        }
        match c {
            '"' => in_string = true,
            '!' => in_comment = true,
            _ => {}
        }
    }
    if !word.is_empty() {
        *into.entry(word).or_default() += 1;
    }
}

impl ImportedCell {
    /// A routine's whole lines (and one blank line beside them when there
    /// is a blank line on both sides): its module and that span.
    fn routine_lines(&self, routine: usize) -> Result<(usize, Span), CellError> {
        let r = self
            .build
            .routines
            .get(routine)
            .ok_or_else(|| CellError::Unknown(format!("routine #{routine}")))?;
        let (module, span) = local_of(&self.build.image, r.span)
            .ok_or_else(|| CellError::NotLiteral(format!("routine {}", r.name)))?;
        let text = self.module_text(module)?;
        let start = text
            .get(..span.start)
            .and_then(|t| t.rfind('\n'))
            .map_or(0, |i| i + 1);
        let mut end = text
            .get(span.end..)
            .and_then(|t| t.find('\n'))
            .map_or(text.len(), |i| span.end + i + 1);
        let own_line = text
            .get(start..span.start)
            .is_some_and(|t| t.trim().is_empty())
            && text
                .get(span.end..end)
                .is_some_and(|t| t.trim().is_empty() || t.trim().starts_with('!'));
        if !own_line {
            return Err(CellError::NotLiteral(format!(
                "routine {} shares a line with something else, so removing it",
                r.name
            )));
        }
        if blank_line_before(text, start)
            && let Some(rest) = text.get(end..)
        {
            let line_len = rest.find('\n').map_or(rest.len(), |i| i + 1);
            if line_len > 0 && rest.get(..line_len).is_some_and(|l| l.trim().is_empty()) {
                end += line_len;
            }
        }
        Ok((module, Span { start, end }))
    }

    /// Every call instruction of the routine `name`: the calling routine,
    /// the module and the instruction's span there.
    fn calls_of(&self, name: &str) -> Vec<(usize, usize, Span)> {
        let mut out = Vec::new();
        for (caller, r) in self.build.outline.routines.iter().enumerate() {
            for s in &r.steps {
                if let Step::Call { name: n, span, .. } = s
                    && n.eq_ignore_ascii_case(name)
                    && let Some((module, local)) = local_of(&self.build.image, *span)
                {
                    out.push((caller, module, local));
                }
            }
        }
        out
    }

    /// The targets the moves of `routines` use, split into those nothing
    /// else names (not another routine, not other data) and how many
    /// others there are.
    fn targets_only_of(&self, routines: &[usize]) -> (Vec<usize>, usize) {
        let mut candidates: Vec<usize> = Vec::new();
        for &r in routines {
            for t in self.routine_targets(r) {
                if !candidates.contains(&t) {
                    candidates.push(t);
                }
            }
        }
        if candidates.is_empty() {
            return (Vec::new(), 0);
        }
        let mut total = HashMap::new();
        for m in &self.modules {
            word_counts(&m.text, &mut total);
        }
        let mut inside = HashMap::new();
        for &r in routines {
            if let Ok((m, lines)) = self.routine_lines(r)
                && let Some(t) = self
                    .modules
                    .get(m)
                    .and_then(|x| x.text.get(lines.start..lines.end))
            {
                word_counts(t, &mut inside);
            }
        }
        let mut own = Vec::new();
        let mut shared = 0;
        for t in candidates {
            let Some(name) = self
                .build
                .targets
                .get(t)
                .map(|x| x.name.to_ascii_lowercase())
            else {
                continue;
            };
            let left = total.get(&name).copied().unwrap_or(0)
                - inside
                    .get(&name)
                    .copied()
                    .unwrap_or(0)
                    .min(total.get(&name).copied().unwrap_or(0));
            // Only its declaration is left outside the routines.
            if left <= 1 {
                own.push(t);
            } else {
                shared += 1;
            }
        }
        (own, shared)
    }

    /// What deleting a routine would take with it: who calls it and which
    /// of its targets nothing else uses.
    #[must_use]
    pub fn routine_use(&self, routine: usize) -> RoutineUse {
        let Some(r) = self.build.routines.get(routine) else {
            return RoutineUse::default();
        };
        let calls: Vec<(usize, usize, Span)> = self
            .calls_of(&r.name)
            .into_iter()
            .filter(|(caller, ..)| *caller != routine)
            .collect();
        let mut callers: Vec<String> = Vec::new();
        for (caller, ..) in &calls {
            if let Some(c) = self.build.routines.get(*caller)
                && !callers.iter().any(|n| n.eq_ignore_ascii_case(&c.name))
            {
                callers.push(c.name.clone());
            }
        }
        let (own_targets, shared_targets) = self.targets_only_of(&[routine]);
        RoutineUse {
            callers,
            calls: calls.len(),
            own_targets,
            shared_targets,
        }
    }

    /// The declaration lines of a target: its module and span.
    fn declaration_lines(&self, target: usize) -> Result<(usize, Span), CellError> {
        let t = self
            .build
            .targets
            .get(target)
            .ok_or_else(|| CellError::Unknown(format!("target #{target}")))?;
        let not_literal = || CellError::NotLiteral(format!("the declaration of {}", t.name));
        let (module, span) = self
            .build
            .outline
            .data
            .iter()
            .find(|d| d.index == t.data)
            .and_then(|d| local_of(&self.build.image, d.span))
            .ok_or_else(not_literal)?;
        let lines = own_lines(self.module_text(module)?, span).ok_or_else(not_literal)?;
        Ok((module, lines))
    }

    /// Delete routines (their whole lines), with `calls` the call
    /// instructions of them in other routines, with `targets` the targets
    /// only they use. One build, one undo step.
    ///
    /// # Errors
    /// [`CellError`] for an unknown routine, a routine other routines call
    /// when `calls` is off, an instruction that shares its line, or when
    /// the program would stop building; nothing changes then.
    pub fn delete_routines(
        &mut self,
        routines: &[usize],
        calls: bool,
        targets: bool,
    ) -> Result<RoutinesDeleted, CellError> {
        self.require_built()?;
        let mut list = routines.to_vec();
        list.sort_unstable();
        list.dedup();
        if list.is_empty() {
            return Err(CellError::Nothing("no path to delete".to_owned()));
        }
        let total = list.len() * 2 + 1;
        let mut patches = Vec::new();
        let mut logs = Vec::new();
        let mut regions: Vec<(usize, Span)> = Vec::new();
        let mut names = Vec::new();
        for (k, &r) in list.iter().enumerate() {
            self.step("Deleting paths", k, total)?;
            let (module, lines) = self.routine_lines(r)?;
            let routine = self
                .build
                .routines
                .get(r)
                .ok_or_else(|| CellError::Unknown(format!("routine #{r}")))?;
            logs.push(format!(
                "Removed routine {} ({}, {} move(s))",
                routine.name,
                self.describe_at(routine.at),
                routine.moves.len()
            ));
            names.push(routine.name.clone());
            regions.push((module, lines));
            patches.push(Patch {
                module,
                span: lines,
                text: String::new(),
            });
        }
        let inside = |m: usize, s: Span| {
            regions
                .iter()
                .any(|(rm, rs)| *rm == m && rs.start <= s.start && s.end <= rs.end)
        };
        let mut removed_calls = 0;
        let mut callers_left: Vec<String> = Vec::new();
        for (k, name) in names.iter().enumerate() {
            self.step("Deleting paths", list.len() + k, total)?;
            for (caller, module, stmt) in self.calls_of(name) {
                if list.contains(&caller) || inside(module, stmt) {
                    continue;
                }
                let caller_name = self
                    .build
                    .routines
                    .get(caller)
                    .map_or_else(String::new, |c| c.name.clone());
                if !calls {
                    if !callers_left.contains(&caller_name) {
                        callers_left.push(caller_name);
                    }
                    continue;
                }
                let lines = own_lines(self.module_text(module)?, stmt).ok_or_else(|| {
                    CellError::NotLiteral(format!(
                        "the call of {name} in {caller_name} shares its line with something \
                         else, so removing it"
                    ))
                })?;
                patches.push(Patch {
                    module,
                    span: lines,
                    text: String::new(),
                });
                logs.push(format!("{caller_name} no longer calls {name}"));
                removed_calls += 1;
            }
        }
        if !callers_left.is_empty() {
            return Err(CellError::BadValue(format!(
                "{} {} called by {} — remove those calls with it, or first",
                shown(&names),
                if names.len() == 1 { "is" } else { "are" },
                shown(&callers_left)
            )));
        }
        let mut removed_targets = 0;
        if targets {
            let (own, _) = self.targets_only_of(&list);
            for t in own {
                let Ok((module, lines)) = self.declaration_lines(t) else {
                    continue;
                };
                if inside(module, lines) {
                    continue;
                }
                patches.push(Patch {
                    module,
                    span: lines,
                    text: String::new(),
                });
                removed_targets += 1;
            }
            if removed_targets > 0 {
                logs.push(format!(
                    "Removed {removed_targets} target(s) only they used"
                ));
            }
        }
        self.step("Deleting paths", total - 1, total)?;
        self.apply(patches, logs)?;
        Ok(RoutinesDeleted {
            routines: names,
            calls: removed_calls,
            targets: removed_targets,
        })
    }

    /// Remove every call of these routines from the other routines (the
    /// routines stay). One build, one undo step. Returns how many calls
    /// went.
    ///
    /// # Errors
    /// [`CellError`] for a call that shares its line, or when the program
    /// would stop building; nothing changes then.
    pub fn remove_calls_to(&mut self, routines: &[usize]) -> Result<usize, CellError> {
        self.require_built()?;
        let mut patches = Vec::new();
        let mut logs = Vec::new();
        let mut seen: HashSet<(usize, usize)> = HashSet::new();
        for &r in routines {
            let Some(name) = self.build.routines.get(r).map(|x| x.name.clone()) else {
                continue;
            };
            for (caller, module, stmt) in self.calls_of(&name) {
                if caller == r || !seen.insert((module, stmt.start)) {
                    continue;
                }
                let caller_name = self
                    .build
                    .routines
                    .get(caller)
                    .map_or_else(String::new, |c| c.name.clone());
                let lines = own_lines(self.module_text(module)?, stmt).ok_or_else(|| {
                    CellError::NotLiteral(format!(
                        "the call of {name} in {caller_name} shares its line with something \
                         else, so removing it"
                    ))
                })?;
                patches.push(Patch {
                    module,
                    span: lines,
                    text: String::new(),
                });
                logs.push(format!("{caller_name} no longer calls {name}"));
            }
        }
        if patches.is_empty() {
            return Ok(0);
        }
        let n = patches.len();
        self.apply(patches, logs)?;
        Ok(n)
    }

    /// Delete target declarations; with `with_moves` also the moves that
    /// go to or through them (else a used target refuses the delete).
    /// One build, one undo step. Returns how many targets and moves went.
    ///
    /// # Errors
    /// [`CellError`] for an unknown target, a used one without
    /// `with_moves`, a declaration or move that shares its line, or when
    /// the program would stop building; nothing changes then.
    pub fn delete_targets(
        &mut self,
        targets: &[usize],
        with_moves: bool,
    ) -> Result<(usize, usize), CellError> {
        self.require_built()?;
        let mut list = targets.to_vec();
        list.sort_unstable();
        list.dedup();
        if list.is_empty() {
            return Err(CellError::Nothing("no target to delete".to_owned()));
        }
        let set: HashSet<usize> = list.iter().copied().collect();
        let moves: Vec<usize> = self
            .build
            .moves
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                m.target.is_some_and(|t| set.contains(&t))
                    || m.via.is_some_and(|t| set.contains(&t))
            })
            .map(|(i, _)| i)
            .collect();
        if !moves.is_empty() && !with_moves {
            let used: Vec<String> = list
                .iter()
                .filter_map(|t| self.build.targets.get(*t))
                .filter(|t| t.uses > 0)
                .map(|t| t.name.clone())
                .collect();
            return Err(CellError::BadValue(format!(
                "{} {} used by {} move(s) — delete those moves with them, or retarget them first",
                shown(&used),
                if used.len() == 1 { "is" } else { "are" },
                moves.len()
            )));
        }
        let total = list.len() + moves.len();
        let mut patches = Vec::with_capacity(total);
        let mut names = Vec::with_capacity(list.len());
        for (k, &t) in list.iter().enumerate() {
            self.step("Deleting targets", k, total)?;
            let (module, lines) = self.declaration_lines(t)?;
            if let Some(x) = self.build.targets.get(t) {
                names.push(x.name.clone());
            }
            patches.push(Patch {
                module,
                span: lines,
                text: String::new(),
            });
        }
        for (k, &mv) in moves.iter().enumerate() {
            self.step("Deleting targets", list.len() + k, total)?;
            let (module, _, lines) = self.move_lines(mv)?;
            patches.push(Patch {
                module,
                span: lines,
                text: String::new(),
            });
        }
        let mut log = format!("Removed target(s) {}", shown(&names));
        if !moves.is_empty() {
            log.push_str(&format!(" and the {} move(s) using them", moves.len()));
        }
        self.apply(patches, vec![log])?;
        Ok((list.len(), moves.len()))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn sample() -> (ImportedCell, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "openstation-bulk-delete-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        crate::imported::write_sample_backup(&dir).unwrap();
        (ImportedCell::open(&dir).unwrap(), dir)
    }

    #[test]
    fn words_skip_strings_and_comments() {
        let mut m = HashMap::new();
        word_counts(
            "MoveL pA, v10; ! pA here\nTPWrite \"pA\"; pA := pB;",
            &mut m,
        );
        assert_eq!(m.get("pa"), Some(&2));
        assert_eq!(m.get("pb"), Some(&1));
        assert_eq!(m.get("here"), None);
    }

    #[test]
    fn a_called_routine_goes_with_its_calls_and_own_targets_in_one_step() {
        let (mut cell, dir) = sample();
        let seam = cell.build.routine_by_name("Seam_1").unwrap();
        let usage = cell.routine_use(seam);
        assert_eq!(usage.callers, ["main"]);
        assert!(usage.calls >= 1);
        // Without its calls: refused, nothing changed.
        let before = cell.revision();
        let err = cell.delete_routines(&[seam], false, false).unwrap_err();
        assert!(err.to_string().contains("called by main"), "{err}");
        assert_eq!(cell.revision(), before);
        // With its calls and targets: one edit.
        let history = cell.history.len();
        let targets_before = cell.build.targets.len();
        let made = cell.delete_routines(&[seam], true, true).unwrap();
        assert_eq!(made.calls, usage.calls);
        assert_eq!(made.targets, usage.own_targets.len());
        assert_eq!(cell.history.len(), history + 1);
        assert!(cell.build.is_clean());
        assert!(cell.build.routine_by_name("Seam_1").is_none());
        assert_eq!(
            cell.build.targets.len(),
            targets_before - usage.own_targets.len()
        );
        // Undo brings all of it back.
        cell.undo().unwrap();
        assert!(cell.build.routine_by_name("Seam_1").is_some());
        assert_eq!(cell.build.targets.len(), targets_before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn used_targets_go_with_their_moves_only_when_asked() {
        let (mut cell, dir) = sample();
        let seam = cell.build.routine_by_name("Seam_1").unwrap();
        let targets = cell.routine_targets(seam);
        assert!(targets.len() >= 2);
        let err = cell.delete_targets(&targets, false).unwrap_err();
        assert!(err.to_string().contains("used by"), "{err}");
        let moves_before = cell.build.moves.len();
        let history = cell.history.len();
        let (t, m) = cell.delete_targets(&targets, true).unwrap();
        assert_eq!(t, targets.len());
        assert!(m >= 2);
        assert_eq!(cell.build.moves.len(), moves_before - m);
        assert_eq!(cell.history.len(), history + 1, "one undo step");
        assert!(cell.build.is_clean());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn calls_alone_can_go() {
        let (mut cell, dir) = sample();
        let seam = cell.build.routine_by_name("Seam_1").unwrap();
        let n = cell.remove_calls_to(&[seam]).unwrap();
        assert!(n >= 1);
        let seam = cell.build.routine_by_name("Seam_1").unwrap();
        assert!(cell.routine_use(seam).callers.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
