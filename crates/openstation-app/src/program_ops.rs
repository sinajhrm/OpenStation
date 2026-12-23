//! Industrial OLP program and target utilities, UI-free and unit-tested:
//!
//! - **Call-tree hierarchy** for both station programs (`main` → called paths
//!   → nested sub-path calls) and opened controller backups (root/entry
//!   routines → nested `CellStep::Call` children, cycle-safe).
//! - **Path length metrics** for station paths and backup routines.
//! - **Target orientation & local tool-frame operations** (single or bulk,
//!   one undo step): flip tool Z (180° about local X), spin around local tool
//!   Z, shift along local tool Z (approach / retract / standoff), and align
//!   all targets of a path with the path travel tangent (+X along path, +Z
//!   preserved).
//! - **Path creation from selected targets** (as-ordered or nearest-neighbor
//!   greedy ordering).
//! - **Bulk move editing** (set speed, zone, or MoveJ/MoveL across any set of
//!   selected station moves in one undo step).

use crate::i18n::{EditText as E, WorkText as W, te, tw};
use crate::imported::{CellBuild, CellStep};
use crate::journal::Step;
use crate::paths::default_motion;
use crate::program::{MoveKind, Program, ProgramPath, ProgramRow};
use crate::state::AppState;
use glam::{DMat3, DQuat, DVec3};
use station_model::scene::{Pose, TargetId};
use std::collections::HashSet;

// ---- Call-tree hierarchy ---------------------------------------------------

/// Top-level partition of a station program's paths for the hierarchical tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StationCallRoots {
    /// Paths called directly from `main` (`in_main == true`), in program order.
    pub main_paths: Vec<usize>,
    /// Standalone paths (`in_main == false`) that are not called by any path
    /// reachable from `main` (and not called by another standalone path unless
    /// cyclic).
    pub other_paths: Vec<usize>,
}

/// Partition station paths into `main`'s children and standalone uncalled
/// paths, so called sub-paths appear nested inside their parent path rather
/// than duplicated at the top level.
#[must_use]
pub fn station_call_roots(program: &Program) -> StationCallRoots {
    let main_paths: Vec<usize> = program
        .paths
        .iter()
        .enumerate()
        .filter(|(_, p)| p.in_main)
        .map(|(i, _)| i)
        .collect();
    // Mark every path reachable from `main` (including nested PathCalls).
    let mut reached = HashSet::new();
    let mut stack: Vec<usize> = main_paths.clone();
    while let Some(i) = stack.pop() {
        if !reached.insert(i) {
            continue;
        }
        if let Some(p) = program.paths.get(i) {
            for c in &p.calls {
                if let Some(callee) = program.path_index(&c.path) {
                    stack.push(callee);
                }
            }
        }
    }
    // Among non-main paths, prefer those that are not called by another
    // non-main path as roots; if a cycle leaves some unreached, include them.
    let unreached: Vec<usize> = (0..program.paths.len())
        .filter(|i| !reached.contains(i))
        .collect();
    let mut called_within_other = HashSet::new();
    for &i in &unreached {
        if let Some(p) = program.paths.get(i) {
            for c in &p.calls {
                if let Some(callee) = program.path_index(&c.path)
                    && callee != i
                {
                    called_within_other.insert(callee);
                }
            }
        }
    }
    let mut other_paths: Vec<usize> = unreached
        .iter()
        .copied()
        .filter(|i| !called_within_other.contains(i))
        .collect();
    // Ensure every unreached path is reachable from at least one root (handles
    // mutual cycles among standalone paths).
    let mut seen_other = HashSet::new();
    let mut s2 = other_paths.clone();
    while let Some(i) = s2.pop() {
        if !seen_other.insert(i) {
            continue;
        }
        if let Some(p) = program.paths.get(i) {
            for c in &p.calls {
                if let Some(callee) = program.path_index(&c.path)
                    && !reached.contains(&callee)
                {
                    s2.push(callee);
                }
            }
        }
    }
    for &i in &unreached {
        if !seen_other.contains(&i) {
            other_paths.push(i);
            let mut s3 = vec![i];
            while let Some(k) = s3.pop() {
                if !seen_other.insert(k) {
                    continue;
                }
                if let Some(p) = program.paths.get(k) {
                    for c in &p.calls {
                        if let Some(callee) = program.path_index(&c.path)
                            && !reached.contains(&callee)
                        {
                            s3.push(callee);
                        }
                    }
                }
            }
        }
    }
    StationCallRoots {
        main_paths,
        other_paths,
    }
}

/// Top-level partition of a controller backup's routines for the call tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CellCallRoots {
    /// Entry / root routines (`main` first when present, then any runnable
    /// routine that is not called by another routine).
    pub roots: Vec<usize>,
    /// Remaining routines not reachable from `roots` (e.g. non-runnable
    /// parameterised helpers not called statically, or mutual cycles).
    pub others: Vec<usize>,
}

/// Resolved callee routine indices of `routine` in written order (`r.order`).
#[must_use]
pub fn cell_routine_callees(build: &CellBuild, routine: usize) -> Vec<usize> {
    let Some(r) = build.routines.get(routine) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for step in &r.order {
        if let CellStep::Call(name) = step
            && let Some(idx) = build.routine_by_name(name)
            && !out.contains(&idx)
        {
            out.push(idx);
        }
    }
    out
}

/// Build the root routine list for a controller backup's hierarchical call
/// tree: `main` first (when present), then other uncalled runnable routines,
/// then any unreached routines under `others`.
#[must_use]
pub fn cell_call_roots(build: &CellBuild) -> CellCallRoots {
    let n = build.routines.len();
    let mut called = vec![false; n];
    for i in 0..n {
        for callee in cell_routine_callees(build, i) {
            if callee != i
                && let Some(slot) = called.get_mut(callee)
            {
                *slot = true;
            }
        }
    }
    let mut roots = Vec::new();
    if let Some(main_idx) = build.routine_by_name("main") {
        roots.push(main_idx);
    }
    for (i, r) in build.routines.iter().enumerate() {
        if !roots.contains(&i) && !called[i] && r.runnable {
            roots.push(i);
        }
    }
    // Walk from roots to see which routines are already nested in the call tree.
    let mut reached = vec![false; n];
    let mut stack = roots.clone();
    while let Some(i) = stack.pop() {
        if reached.get(i).copied().unwrap_or(true) {
            continue;
        }
        reached[i] = true;
        for callee in cell_routine_callees(build, i) {
            stack.push(callee);
        }
    }
    let mut others = Vec::new();
    // Uncalled non-runnable helpers first, then any remaining cyclic routines.
    for i in 0..n {
        if !reached[i] && !called[i] {
            others.push(i);
            let mut s = vec![i];
            while let Some(k) = s.pop() {
                if reached.get(k).copied().unwrap_or(true) {
                    continue;
                }
                reached[k] = true;
                for callee in cell_routine_callees(build, k) {
                    s.push(callee);
                }
            }
        }
    }
    for i in 0..n {
        if !reached[i] {
            others.push(i);
            let mut s = vec![i];
            while let Some(k) = s.pop() {
                if reached.get(k).copied().unwrap_or(true) {
                    continue;
                }
                reached[k] = true;
                for callee in cell_routine_callees(build, k) {
                    s.push(callee);
                }
            }
        }
    }
    CellCallRoots { roots, others }
}

// ---- Path length metrics ---------------------------------------------------

/// Total linear/arc polyline length (mm) of one station path.
#[must_use]
pub fn station_path_length_mm(state: &AppState, path_idx: usize) -> f64 {
    let Some(path) = state.program.paths.get(path_idx) else {
        return 0.0;
    };
    let mut total = 0.0;
    let mut prev: Option<DVec3> = None;
    for row in &path.rows {
        let Some(to) = state.station.target_world_pose(row.target) else {
            prev = None;
            continue;
        };
        if let Some(a) = prev {
            match row.kind {
                MoveKind::Joint | MoveKind::Linear => {
                    total += a.distance(to.translation);
                }
                MoveKind::Circular { via } => {
                    if let Some(v) = state.station.target_world_pose(via) {
                        total += a.distance(v.translation) + v.translation.distance(to.translation);
                    } else {
                        total += a.distance(to.translation);
                    }
                }
            }
        }
        prev = Some(to.translation);
    }
    total
}

/// Total polyline length (mm) of one backup routine's drawn moves.
#[must_use]
pub fn cell_routine_length_mm(build: &CellBuild, routine: usize) -> f64 {
    let Some(r) = build.routines.get(routine) else {
        return 0.0;
    };
    let mut total = 0.0;
    for m in build.moves.get(r.moves.clone()).unwrap_or_default() {
        for w in m.points.windows(2) {
            if let [a, b] = w {
                total += a.distance(*b);
            }
        }
    }
    total
}

/// Compact distance label (`382 mm` below 1 m, `1.42 m` at or above 1 m).
#[must_use]
pub fn format_length(mm: f64) -> String {
    if !mm.is_finite() || mm <= 0.0 {
        return String::new();
    }
    if mm >= 1000.0 {
        format!("{:.2} m", mm / 1000.0)
    } else {
        format!("{mm:.0} mm")
    }
}

// ---- Target orientation, standoff, path creation & bulk move edits ---------

impl AppState {
    /// Transform multiple station targets in each target's own local tool
    /// frame (`world ∘ local_delta`) in one undo step. Returns how many
    /// targets changed.
    pub fn transform_targets_local(
        &mut self,
        ids: &[TargetId],
        local_delta: Pose,
        label: String,
    ) -> usize {
        if !(local_delta.translation.is_finite() && local_delta.rotation.is_finite()) {
            return 0;
        }
        let mut undo = Vec::new();
        let mut seen = HashSet::new();
        for &id in ids {
            if !seen.insert(id) {
                continue;
            }
            let Some(world) = self.station.target_world_pose(id) else {
                continue;
            };
            let Some(before) = self
                .station
                .targets()
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.pose)
            else {
                continue;
            };
            let after = world.compose(local_delta);
            if self.station.set_target_world_pose(id, after) {
                undo.push(Step::TargetPose { id, pose: before });
            }
        }
        let n = undo.len();
        if n > 0 {
            self.journal.record(Step::Batch(undo), label, None);
        }
        n
    }

    /// Flip tool +Z (180° about each target's local X axis) on all given
    /// station targets in one undo step.
    pub fn flip_targets_z(&mut self, ids: &[TargetId]) -> usize {
        let delta = Pose {
            translation: DVec3::ZERO,
            rotation: DQuat::from_rotation_x(std::f64::consts::PI),
        };
        let label = format!("Flip Z ({} target(s))", ids.len());
        self.transform_targets_local(ids, delta, label)
    }

    /// Rotate all given station targets around their own local tool Z axis by
    /// `deg` degrees in one undo step.
    pub fn spin_targets_z(&mut self, ids: &[TargetId], deg: f64) -> usize {
        if !deg.is_finite() || deg.abs() < 1e-9 {
            return 0;
        }
        let delta = Pose {
            translation: DVec3::ZERO,
            rotation: DQuat::from_rotation_z(deg.to_radians()),
        };
        let label = format!("Spin Z {deg:+.1}° ({} target(s))", ids.len());
        self.transform_targets_local(ids, delta, label)
    }

    /// Shift all given station targets along their own local tool Z axis by
    /// `mm` (standoff / approach / retract) in one undo step.
    pub fn offset_targets_local_z(&mut self, ids: &[TargetId], mm: f64) -> usize {
        if !mm.is_finite() || mm.abs() < 1e-9 {
            return 0;
        }
        let delta = Pose {
            translation: DVec3::new(0.0, 0.0, mm),
            rotation: DQuat::IDENTITY,
        };
        let label = format!("Tool Z offset {mm:+.1} mm ({} target(s))", ids.len());
        self.transform_targets_local(ids, delta, label)
    }

    /// Align every target in `path_idx` so its local +X points along the path
    /// travel direction (projected perpendicular to each target's existing
    /// tool +Z axis, keeping surface approach normal intact), in one undo step.
    /// Returns how many targets were reoriented.
    pub fn orient_path_along_tangent(&mut self, path_idx: usize) -> usize {
        let Some(rows) = self
            .program
            .paths
            .get(path_idx)
            .map(|p| p.rows.iter().map(|r| r.target).collect::<Vec<_>>())
        else {
            return 0;
        };
        if rows.len() < 2 {
            return 0;
        }
        let poses: Vec<Option<Pose>> = rows
            .iter()
            .map(|&id| self.station.target_world_pose(id))
            .collect();
        let mut updates: Vec<(TargetId, Pose)> = Vec::new();
        let mut seen = HashSet::new();
        for i in 0..rows.len() {
            let id = rows[i];
            if !seen.insert(id) {
                continue;
            }
            let Some(cur) = poses[i] else { continue };
            // Tangent: forward segment, else backward segment for the last move.
            let dir = if i + 1 < rows.len() {
                poses[i + 1]
                    .map(|next| next.translation - cur.translation)
                    .filter(|v| v.length() > 1e-6)
                    .or_else(|| {
                        i.checked_sub(1)
                            .and_then(|j| poses[j])
                            .map(|prev| cur.translation - prev.translation)
                    })
            } else {
                i.checked_sub(1)
                    .and_then(|j| poses[j])
                    .map(|prev| cur.translation - prev.translation)
            };
            let Some(tangent) = dir.filter(|v| v.length() > 1e-6) else {
                continue;
            };
            let z = (cur.rotation * DVec3::Z).normalize_or_zero();
            if z.length_squared() < 0.5 {
                continue;
            }
            // Project tangent into the plane perpendicular to tool +Z.
            let x_proj = tangent - z * tangent.dot(z);
            let Some(x) = (x_proj.length() > 1e-6).then(|| x_proj.normalize()) else {
                continue;
            };
            let y = z.cross(x).normalize_or_zero();
            if y.length_squared() < 0.5 {
                continue;
            }
            let rot = DQuat::from_mat3(&DMat3::from_cols(x, y, z)).normalize();
            updates.push((
                id,
                Pose {
                    translation: cur.translation,
                    rotation: rot,
                },
            ));
        }
        let mut undo = Vec::new();
        for (id, after) in updates {
            let Some(before) = self
                .station
                .targets()
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.pose)
            else {
                continue;
            };
            if self.station.set_target_world_pose(id, after) {
                undo.push(Step::TargetPose { id, pose: before });
            }
        }
        let n = undo.len();
        if n > 0 {
            let pname = self
                .program
                .paths
                .get(path_idx)
                .map_or_else(String::new, |p| p.name.clone());
            self.journal.record(
                Step::Batch(undo),
                format!("Orient along path {pname} ({n} target(s))"),
                None,
            );
        }
        n
    }

    /// Create a new station `ProgramPath` visiting all `targets` with `MoveL`
    /// (first move `MoveJ`) in one undo step. When `nearest_neighbor` is true,
    /// orders the targets greedily by 3D Euclidean distance starting from the
    /// first target (great for box-selected clouds of holes/points). Returns
    /// the new path index and its name.
    pub fn create_path_from_targets(
        &mut self,
        targets: &[TargetId],
        nearest_neighbor: bool,
    ) -> Option<(usize, String)> {
        let mut valid: Vec<(TargetId, DVec3)> = Vec::new();
        let mut seen = HashSet::new();
        for &id in targets {
            if seen.insert(id)
                && let Some(w) = self.station.target_world_pose(id)
            {
                valid.push((id, w.translation));
            }
        }
        if valid.is_empty() {
            return None;
        }
        let ordered: Vec<TargetId> = if nearest_neighbor && valid.len() > 2 {
            let mut rest = valid;
            let mut chain = Vec::with_capacity(rest.len());
            let mut cur = rest.remove(0);
            chain.push(cur.0);
            while !rest.is_empty() {
                let best_idx = rest
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| {
                        a.1.distance_squared(cur.1)
                            .total_cmp(&b.1.distance_squared(cur.1))
                    })
                    .map_or(0, |(i, _)| i);
                cur = rest.remove(best_idx);
                chain.push(cur.0);
            }
            chain
        } else {
            valid.into_iter().map(|(id, _)| id).collect()
        };

        let before = self.program.clone();
        let name = self.unique_path_name("Path");
        let mut path = ProgramPath::new(name.clone());
        for (k, id) in ordered.into_iter().enumerate() {
            let kind = if k == 0 {
                MoveKind::Joint
            } else {
                MoveKind::Linear
            };
            let (speed, zone) = default_motion(kind);
            path.rows.push(ProgramRow {
                target: id,
                kind,
                speed: speed.to_owned(),
                zone: zone.to_owned(),
            });
        }
        self.program.paths.push(path);
        let idx = self.program.paths.len() - 1;
        self.record_program(before, tw(W::JournalNewPath).replacen("{}", &name, 1));
        Some((idx, name))
    }

    /// Set speed, zone, and/or move kind (Joint/Linear) on a list of selected
    /// station moves `(path_idx, row_idx)` in one undo step. Returns how many
    /// rows changed.
    pub fn set_station_moves_props(
        &mut self,
        moves: &[(usize, usize)],
        speed: Option<&str>,
        zone: Option<&str>,
        kind: Option<MoveKind>,
    ) -> usize {
        if moves.is_empty() {
            return 0;
        }
        let before = self.program.clone();
        let mut changed = 0usize;
        let mut seen = HashSet::new();
        for &(pi, ri) in moves {
            if !seen.insert((pi, ri)) {
                continue;
            }
            if let Some(row) = self
                .program
                .paths
                .get_mut(pi)
                .and_then(|p| p.rows.get_mut(ri))
            {
                let mut touched = false;
                if let Some(s) = speed
                    && row.speed != s
                {
                    s.clone_into(&mut row.speed);
                    touched = true;
                }
                if let Some(z) = zone
                    && row.zone != z
                {
                    z.clone_into(&mut row.zone);
                    touched = true;
                }
                if let Some(k) = kind
                    && row.kind != k
                {
                    row.kind = k;
                    touched = true;
                }
                if touched {
                    changed += 1;
                }
            }
        }
        if changed > 0 {
            self.record_program(before, format!("{} ({changed} move(s))", te(E::MenuEdit)));
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::imported;
    use crate::program::PathCall;

    #[test]
    fn station_call_roots_nests_called_subpaths_and_handles_cycles() {
        let mut prog = Program::default();
        let mut p1 = ProgramPath::new("Path_10");
        p1.in_main = true;
        p1.calls.push(PathCall {
            at: 0,
            path: "Sub_A".to_owned(),
        });
        let mut sub_a = ProgramPath::new("Sub_A");
        sub_a.in_main = false;
        let mut orphan = ProgramPath::new("Standalone");
        orphan.in_main = false;
        let mut cyc1 = ProgramPath::new("Cyc1");
        cyc1.in_main = false;
        cyc1.calls.push(PathCall {
            at: 0,
            path: "Cyc2".to_owned(),
        });
        let mut cyc2 = ProgramPath::new("Cyc2");
        cyc2.in_main = false;
        cyc2.calls.push(PathCall {
            at: 0,
            path: "Cyc1".to_owned(),
        });
        prog.paths = vec![p1, sub_a, orphan, cyc1, cyc2];

        let roots = station_call_roots(&prog);
        assert_eq!(roots.main_paths, vec![0]);
        // Sub_A is nested under Path_10, so NOT in other_paths!
        assert!(!roots.other_paths.contains(&1));
        assert!(roots.other_paths.contains(&2));
        // One of the cycle nodes is included so nothing vanishes.
        assert!(roots.other_paths.contains(&3) || roots.other_paths.contains(&4));
    }

    #[test]
    fn cell_call_roots_puts_main_at_root_and_nests_callees() {
        let dir = std::env::temp_dir().join("openstation_test_call_roots");
        let _ = std::fs::remove_dir_all(&dir);
        imported::write_sample_backup(&dir).unwrap();
        let cell = imported::ImportedCell::open(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let roots = cell_call_roots(&cell.build);
        let main_idx = cell.build.routine_by_name("main").unwrap();
        assert_eq!(roots.roots.first().copied(), Some(main_idx));
        // Seam_1 and GoHome are called by main -> they are children, NOT top-level roots.
        let seam = cell.build.routine_by_name("Seam_1").unwrap();
        assert!(!roots.roots.contains(&seam));
        assert!(cell_routine_callees(&cell.build, main_idx).contains(&seam));
    }

    #[test]
    fn flip_spin_standoff_and_orient_along_path_round_trip_undo() {
        let mut state = AppState::demo();
        let ids: Vec<TargetId> = state.station.targets().iter().map(|t| t.id).collect();
        let before_z: Vec<DVec3> = ids
            .iter()
            .map(|id| state.station.target_world_pose(*id).unwrap().rotation * DVec3::Z)
            .collect();

        // Flip Z reverses tool Z on all 4 targets in one undo step.
        assert_eq!(state.flip_targets_z(&ids), 4);
        for (id, bz) in ids.iter().zip(&before_z) {
            let nz = state.station.target_world_pose(*id).unwrap().rotation * DVec3::Z;
            assert!((nz + *bz).length() < 1e-9);
        }
        state.undo().unwrap();
        for (id, bz) in ids.iter().zip(&before_z) {
            let nz = state.station.target_world_pose(*id).unwrap().rotation * DVec3::Z;
            assert!((nz - *bz).length() < 1e-9);
        }

        // Local tool Z standoff shifts along each target's tool Z (-Z world in demo).
        let before_p: Vec<DVec3> = ids
            .iter()
            .map(|id| state.station.target_world_pose(*id).unwrap().translation)
            .collect();
        assert_eq!(state.offset_targets_local_z(&ids, -10.0), 4);
        for (id, bp) in ids.iter().zip(&before_p) {
            let np = state.station.target_world_pose(*id).unwrap().translation;
            // Demo targets point straight down (-Z world), so -10 mm along local +Z lifts +10 mm in world Z!
            assert!((np - (*bp + DVec3::new(0.0, 0.0, 10.0))).length() < 1e-9);
        }
        state.undo().unwrap();

        // Spin Z by 90 deg rotates local +X to local +Y.
        let before_x = state.station.target_world_pose(ids[0]).unwrap().rotation * DVec3::X;
        assert_eq!(state.spin_targets_z(&ids[..1], 90.0), 1);
        let after_x = state.station.target_world_pose(ids[0]).unwrap().rotation * DVec3::X;
        assert!(before_x.dot(after_x).abs() < 1e-9);
        state.undo().unwrap();

        // Orient along path aligns Target_10's local +X toward Target_20 while keeping tool Z.
        assert_eq!(state.orient_path_along_tangent(0), 3);
        let p1 = state.station.target_world_pose(ids[0]).unwrap();
        let p2 = state.station.target_world_pose(ids[1]).unwrap();
        let expected_dir = (p2.translation - p1.translation).normalize();
        let got_x = p1.rotation * DVec3::X;
        assert!((got_x - expected_dir).length() < 1e-9);
        assert!(((p1.rotation * DVec3::Z) - before_z[0]).length() < 1e-9);
    }

    #[test]
    fn create_path_from_targets_supports_nearest_neighbor() {
        let mut state = AppState::demo();
        let t_a = state.station.add_target(
            "P_A",
            Pose::from_translation(DVec3::new(1000.0, 0.0, 500.0)),
            None,
        );
        let t_c = state.station.add_target(
            "P_C",
            Pose::from_translation(DVec3::new(1200.0, 0.0, 500.0)),
            None,
        );
        let t_b = state.station.add_target(
            "P_B",
            Pose::from_translation(DVec3::new(1100.0, 0.0, 500.0)),
            None,
        );

        // Passing out-of-order [A, C, B] with nearest_neighbor=true produces [A, B, C]!
        let (idx, _) = state
            .create_path_from_targets(&[t_a, t_c, t_b], true)
            .unwrap();
        let rows = &state.program.paths[idx].rows;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].target, t_a);
        assert_eq!(rows[0].kind, MoveKind::Joint);
        assert_eq!(rows[1].target, t_b);
        assert_eq!(rows[1].kind, MoveKind::Linear);
        assert_eq!(rows[2].target, t_c);
        assert!((station_path_length_mm(&state, idx) - 200.0).abs() < 1e-9);
    }

    #[test]
    fn bulk_set_station_moves_props_is_one_undo_step() {
        let mut state = AppState::demo();
        let n = state.set_station_moves_props(
            &[(0, 0), (0, 1)],
            Some("v50"),
            Some("fine"),
            Some(MoveKind::Linear),
        );
        assert_eq!(n, 2);
        assert_eq!(state.program.paths[0].rows[0].speed, "v50");
        assert_eq!(state.program.paths[0].rows[1].zone, "fine");
        assert_eq!(state.program.paths[0].rows[0].kind, MoveKind::Linear);
        state.undo().unwrap();
        assert_eq!(state.program.paths[0].rows[0].speed, "v1000");
        assert_eq!(state.program.paths[0].rows[0].kind, MoveKind::Joint);
    }
}
