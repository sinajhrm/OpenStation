//! 3D selection modes (filters), multi-selection sets, click-picking of
//! paths/targets/3D shapes, box (marquee) selection math, and bulk actions
//! on a selection — UI-free so everything is unit-tested without a window.
//!
//! Box selection follows standard CAD direction semantics:
//! - dragging left-to-right (**Window**) selects items completely inside the
//!   rectangle;
//! - dragging right-to-left (**Crossing**) selects items that touch or cross
//!   the rectangle.

use crate::i18n::{EditText as E, WorkText as W, te, tw};
use crate::journal::Step;
use crate::program::MoveKind;
use crate::state::AppState;
use glam::{DVec2, DVec3};
use station_model::mesh::Aabb;
use station_model::scene::{ObjectId, ObjectKind, Pose, TargetId};
use viewport::pick;

/// What kinds of 3D entities clicking, hovering and drag-selecting can pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SelectionFilter {
    /// Any selectable entity (3D shapes, targets, paths).
    #[default]
    All,
    /// Only 3D shapes (parts, fixtures, obstacles).
    Shapes,
    /// Only targets (station targets or opened backup targets).
    Targets,
    /// Only paths / moves (station program moves or opened backup moves).
    Paths,
}

impl SelectionFilter {
    /// Every filter, in UI order.
    pub const ALL: [Self; 4] = [Self::All, Self::Shapes, Self::Targets, Self::Paths];

    /// Whether 3D shapes (parts, fixtures, obstacles) are pickable.
    #[must_use]
    pub const fn allows_shapes(self) -> bool {
        matches!(self, Self::All | Self::Shapes)
    }

    /// Whether targets are pickable.
    #[must_use]
    pub const fn allows_targets(self) -> bool {
        matches!(self, Self::All | Self::Targets)
    }

    /// Whether paths / moves are pickable.
    #[must_use]
    pub const fn allows_paths(self) -> bool {
        matches!(self, Self::All | Self::Paths)
    }

    /// The next filter in order (for cycling from a status chip or key).
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::All => Self::Shapes,
            Self::Shapes => Self::Targets,
            Self::Targets => Self::Paths,
            Self::Paths => Self::All,
        }
    }
}

/// Visibility options of an opened controller backup for picking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CellPickOpts {
    /// Whether all routines' paths are drawn (else only `routine`).
    pub show_all: bool,
    /// Whether backup targets are drawn.
    pub show_targets: bool,
    /// Currently active routine (when `!show_all`).
    pub routine: Option<usize>,
}

impl Default for CellPickOpts {
    fn default() -> Self {
        Self {
            show_all: true,
            show_targets: true,
            routine: None,
        }
    }
}

/// A set of selected entities in the 3D scene.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectionSet {
    /// Selected station 3D objects (parts, fixtures, obstacles, work objects, …).
    pub objects: Vec<ObjectId>,
    /// Selected station targets.
    pub targets: Vec<TargetId>,
    /// Selected station program moves as `(path_index, row_index)`.
    pub path_moves: Vec<(usize, usize)>,
    /// Selected backup targets (indices into `CellBuild::targets`).
    pub cell_targets: Vec<usize>,
    /// Selected backup moves (indices into `CellBuild::moves`).
    pub cell_moves: Vec<usize>,
    /// Selected station paths (indices into the program's paths).
    pub paths: Vec<usize>,
    /// Selected backup routines (indices into `CellBuild::routines`).
    pub cell_routines: Vec<usize>,
}

/// One selectable item, as a row of a tree (or a pick in 3D) names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SelKey {
    /// A station object: a part, fixture, work object, the robot, …
    Object(ObjectId),
    /// A station target.
    Target(TargetId),
    /// A station path.
    Path(usize),
    /// A move of a station path: `(path, row)`.
    Move(usize, usize),
    /// A routine of an opened backup.
    CellRoutine(usize),
    /// A move of an opened backup.
    CellMove(usize),
    /// A target of an opened backup.
    CellTarget(usize),
}

impl SelKey {
    /// Both are the same kind of thing (a range of rows keeps to one kind).
    #[must_use]
    pub fn same_kind(self, other: Self) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }
}

/// What a click on a tree row selects, the way file lists do it:
/// - a click: that row alone (it becomes the anchor);
/// - Ctrl+click: that row in or out of the selection (the new anchor);
/// - Shift+click: every row of the same kind from the anchor to it, in the
///   order the tree shows them (the anchor stays);
/// - Ctrl+Shift+click: that range added to the selection.
///
/// `order` is the tree's rows as drawn; a row it does not hold (or no
/// anchor) makes a Shift+click select just that row. Returns the new
/// selection and the new anchor.
#[must_use]
pub fn tree_click(
    current: &SelectionSet,
    order: &[SelKey],
    anchor: Option<SelKey>,
    key: SelKey,
    ctrl: bool,
    shift: bool,
) -> (SelectionSet, SelKey) {
    if shift {
        let range: Vec<SelKey> = match (
            anchor.and_then(|a| order.iter().position(|k| *k == a)),
            order.iter().position(|k| *k == key),
        ) {
            (Some(a), Some(b)) => {
                let (lo, hi) = (a.min(b), a.max(b));
                order[lo..=hi]
                    .iter()
                    .copied()
                    .filter(|k| k.same_kind(key))
                    .collect()
            }
            _ => vec![key],
        };
        let mut out = if ctrl {
            current.clone()
        } else {
            SelectionSet::default()
        };
        for k in range {
            out.insert(k);
        }
        out.sort();
        return (out, anchor.unwrap_or(key));
    }
    if ctrl {
        let mut out = current.clone();
        out.toggle(key);
        out.sort();
        return (out, key);
    }
    (SelectionSet::only(key), key)
}

impl SelectionSet {
    /// A selection of one item.
    #[must_use]
    pub fn only(key: SelKey) -> Self {
        let mut out = Self::default();
        out.insert(key);
        out
    }

    /// Whether `key` is selected.
    #[must_use]
    pub fn contains(&self, key: SelKey) -> bool {
        match key {
            SelKey::Object(id) => self.objects.contains(&id),
            SelKey::Target(id) => self.targets.contains(&id),
            SelKey::Path(i) => self.paths.contains(&i),
            SelKey::Move(p, r) => self.path_moves.contains(&(p, r)),
            SelKey::CellRoutine(i) => self.cell_routines.contains(&i),
            SelKey::CellMove(i) => self.cell_moves.contains(&i),
            SelKey::CellTarget(i) => self.cell_targets.contains(&i),
        }
    }

    /// Select `key` too (no duplicates).
    pub fn insert(&mut self, key: SelKey) {
        fn add<T: PartialEq>(v: &mut Vec<T>, x: T) {
            if !v.contains(&x) {
                v.push(x);
            }
        }
        match key {
            SelKey::Object(id) => add(&mut self.objects, id),
            SelKey::Target(id) => add(&mut self.targets, id),
            SelKey::Path(i) => add(&mut self.paths, i),
            SelKey::Move(p, r) => add(&mut self.path_moves, (p, r)),
            SelKey::CellRoutine(i) => add(&mut self.cell_routines, i),
            SelKey::CellMove(i) => add(&mut self.cell_moves, i),
            SelKey::CellTarget(i) => add(&mut self.cell_targets, i),
        }
    }

    /// Deselect `key`.
    pub fn remove(&mut self, key: SelKey) {
        match key {
            SelKey::Object(id) => self.objects.retain(|x| *x != id),
            SelKey::Target(id) => self.targets.retain(|x| *x != id),
            SelKey::Path(i) => self.paths.retain(|x| *x != i),
            SelKey::Move(p, r) => self.path_moves.retain(|x| *x != (p, r)),
            SelKey::CellRoutine(i) => self.cell_routines.retain(|x| *x != i),
            SelKey::CellMove(i) => self.cell_moves.retain(|x| *x != i),
            SelKey::CellTarget(i) => self.cell_targets.retain(|x| *x != i),
        }
    }

    /// Select `key` or deselect it; true when it is now selected.
    pub fn toggle(&mut self, key: SelKey) -> bool {
        if self.contains(key) {
            self.remove(key);
            false
        } else {
            self.insert(key);
            true
        }
    }

    /// Empty the selection.
    pub fn clear(&mut self) {
        self.objects.clear();
        self.targets.clear();
        self.path_moves.clear();
        self.cell_targets.clear();
        self.cell_moves.clear();
        self.paths.clear();
        self.cell_routines.clear();
    }

    /// Everything selected, as keys (objects, targets, paths, moves, then
    /// the backup's targets, routines and moves).
    #[must_use]
    pub fn keys(&self) -> Vec<SelKey> {
        let mut out: Vec<SelKey> = self.objects.iter().map(|&o| SelKey::Object(o)).collect();
        out.extend(self.targets.iter().map(|&t| SelKey::Target(t)));
        out.extend(self.paths.iter().map(|&p| SelKey::Path(p)));
        out.extend(self.path_moves.iter().map(|&(p, r)| SelKey::Move(p, r)));
        out.extend(self.cell_targets.iter().map(|&t| SelKey::CellTarget(t)));
        out.extend(self.cell_routines.iter().map(|&r| SelKey::CellRoutine(r)));
        out.extend(self.cell_moves.iter().map(|&m| SelKey::CellMove(m)));
        out
    }

    /// Total number of selected items across all kinds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.objects.len()
            + self.targets.len()
            + self.path_moves.len()
            + self.cell_targets.len()
            + self.cell_moves.len()
            + self.paths.len()
            + self.cell_routines.len()
    }

    /// True when nothing is selected.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// True when more than one item is selected.
    #[must_use]
    pub fn is_multi(&self) -> bool {
        self.len() > 1
    }

    /// Add every item from `other` without duplicates.
    pub fn merge(&mut self, other: &Self) {
        for &id in &other.objects {
            if !self.objects.contains(&id) {
                self.objects.push(id);
            }
        }
        for &id in &other.targets {
            if !self.targets.contains(&id) {
                self.targets.push(id);
            }
        }
        for &mv in &other.path_moves {
            if !self.path_moves.contains(&mv) {
                self.path_moves.push(mv);
            }
        }
        for &t in &other.cell_targets {
            if !self.cell_targets.contains(&t) {
                self.cell_targets.push(t);
            }
        }
        for &m in &other.cell_moves {
            if !self.cell_moves.contains(&m) {
                self.cell_moves.push(m);
            }
        }
        for &p in &other.paths {
            if !self.paths.contains(&p) {
                self.paths.push(p);
            }
        }
        for &r in &other.cell_routines {
            if !self.cell_routines.contains(&r) {
                self.cell_routines.push(r);
            }
        }
        self.sort();
    }

    /// Remove every item present in `other`.
    pub fn subtract(&mut self, other: &Self) {
        self.objects.retain(|x| !other.objects.contains(x));
        self.targets.retain(|x| !other.targets.contains(x));
        self.path_moves.retain(|x| !other.path_moves.contains(x));
        self.cell_targets
            .retain(|x| !other.cell_targets.contains(x));
        self.cell_moves.retain(|x| !other.cell_moves.contains(x));
        self.paths.retain(|x| !other.paths.contains(x));
        self.cell_routines
            .retain(|x| !other.cell_routines.contains(x));
    }

    /// Keep indices deterministic.
    pub fn sort(&mut self) {
        self.objects.sort_by_key(|id| id.0);
        self.objects.dedup();
        self.targets.sort_by_key(|id| id.0);
        self.targets.dedup();
        self.path_moves.sort_unstable();
        self.path_moves.dedup();
        self.cell_targets.sort_unstable();
        self.cell_targets.dedup();
        self.cell_moves.sort_unstable();
        self.cell_moves.dedup();
        self.paths.sort_unstable();
        self.paths.dedup();
        self.cell_routines.sort_unstable();
        self.cell_routines.dedup();
    }

    /// Toggle one station object; returns true if it is now selected.
    pub fn toggle_object(&mut self, id: ObjectId) -> bool {
        if let Some(i) = self.objects.iter().position(|x| *x == id) {
            self.objects.remove(i);
            false
        } else {
            self.objects.push(id);
            true
        }
    }

    /// Toggle one station target; returns true if it is now selected.
    pub fn toggle_target(&mut self, id: TargetId) -> bool {
        if let Some(i) = self.targets.iter().position(|x| *x == id) {
            self.targets.remove(i);
            false
        } else {
            self.targets.push(id);
            true
        }
    }

    /// Toggle one station path move; returns true if it is now selected.
    pub fn toggle_path_move(&mut self, mv: (usize, usize)) -> bool {
        if let Some(i) = self.path_moves.iter().position(|x| *x == mv) {
            self.path_moves.remove(i);
            false
        } else {
            self.path_moves.push(mv);
            self.path_moves.sort_unstable();
            true
        }
    }

    /// Toggle one backup target; returns true if it is now selected.
    pub fn toggle_cell_target(&mut self, idx: usize) -> bool {
        if let Some(i) = self.cell_targets.iter().position(|x| *x == idx) {
            self.cell_targets.remove(i);
            false
        } else {
            self.cell_targets.push(idx);
            self.cell_targets.sort_unstable();
            true
        }
    }

    /// Toggle one backup move; returns true if it is now selected.
    pub fn toggle_cell_move(&mut self, idx: usize) -> bool {
        if let Some(i) = self.cell_moves.iter().position(|x| *x == idx) {
            self.cell_moves.remove(i);
            false
        } else {
            self.cell_moves.push(idx);
            self.cell_moves.sort_unstable();
            true
        }
    }

    /// Replace the whole selection with one station object.
    pub fn set_single_object(&mut self, id: ObjectId) {
        self.clear();
        self.objects.push(id);
    }

    /// Replace the whole selection with one station target.
    pub fn set_single_target(&mut self, id: TargetId) {
        self.clear();
        self.targets.push(id);
    }

    /// Replace the whole selection with one station path move.
    pub fn set_single_path_move(&mut self, mv: (usize, usize)) {
        self.clear();
        self.path_moves.push(mv);
    }

    /// Replace the whole selection with one backup target.
    pub fn set_single_cell_target(&mut self, idx: usize) {
        self.clear();
        self.cell_targets.push(idx);
    }

    /// Replace the whole selection with one backup move.
    pub fn set_single_cell_move(&mut self, idx: usize) {
        self.clear();
        self.cell_moves.push(idx);
    }

    /// Drop items that no longer exist in `state`.
    pub fn validate(&mut self, state: &AppState) {
        self.objects
            .retain(|id| state.station.object(*id).is_some());
        self.targets
            .retain(|id| state.station.target_world_pose(*id).is_some());
        self.path_moves.retain(|(p, r)| {
            state
                .program
                .paths
                .get(*p)
                .is_some_and(|path| *r < path.rows.len())
        });
        let np = state.program.paths.len();
        self.paths.retain(|p| *p < np);
        if let Some(cell) = state.cell.as_ref() {
            let nt = cell.build.targets.len();
            let nm = cell.build.moves.len();
            let nr = cell.build.routines.len();
            self.cell_targets.retain(|i| *i < nt);
            self.cell_moves.retain(|i| *i < nm);
            self.cell_routines.retain(|i| *i < nr);
        } else {
            self.cell_targets.clear();
            self.cell_moves.clear();
            self.cell_routines.clear();
        }
    }

    /// Every station move the selection covers: its moves and every move
    /// of its paths.
    #[must_use]
    pub fn station_moves(&self, state: &AppState) -> Vec<(usize, usize)> {
        let mut out = self.path_moves.clone();
        for &p in &self.paths {
            if let Some(path) = state.program.paths.get(p) {
                out.extend((0..path.rows.len()).map(|r| (p, r)));
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Every backup move the selection covers: its moves and every move of
    /// its routines.
    #[must_use]
    pub fn backup_moves(&self, state: &AppState) -> Vec<usize> {
        let mut out = self.cell_moves.clone();
        if let Some(cell) = state.cell.as_ref() {
            for &r in &self.cell_routines {
                if let Some(rt) = cell.build.routines.get(r) {
                    out.extend(rt.moves.clone());
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Every station target the selection covers: its targets and the
    /// targets of its moves and paths (each once, in that order).
    #[must_use]
    pub fn station_targets(&self, state: &AppState) -> Vec<TargetId> {
        let mut out = self.targets.clone();
        for (p, r) in self.station_moves(state) {
            let Some(row) = state.program.paths.get(p).and_then(|x| x.rows.get(r)) else {
                continue;
            };
            // A MoveC's circle point goes with it.
            let via = match row.kind {
                crate::program::MoveKind::Circular { via } => Some(via),
                _ => None,
            };
            for t in std::iter::once(row.target).chain(via) {
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
        out
    }

    /// Every backup target the selection covers: its targets and the
    /// targets of its moves and routines (each once, in that order).
    #[must_use]
    pub fn backup_targets(&self, state: &AppState) -> Vec<usize> {
        let mut out = self.cell_targets.clone();
        if let Some(cell) = state.cell.as_ref() {
            for m in self.backup_moves(state) {
                let Some(mv) = cell.build.moves.get(m) else {
                    continue;
                };
                // A MoveC's circle point goes with it.
                for t in mv.target.into_iter().chain(mv.via) {
                    if !out.contains(&t) {
                        out.push(t);
                    }
                }
            }
        }
        out
    }

    /// A fast hash of the backup-side selections, so the 3D cell line cache
    /// rebuilds whenever multi-selected backup targets or moves change.
    #[must_use]
    pub fn cell_fingerprint(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mut feed = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        };
        feed(self.cell_targets.len() as u64);
        for &t in &self.cell_targets {
            feed(t as u64);
        }
        feed(0xffff_ffff);
        feed(self.cell_moves.len() as u64);
        for &m in &self.cell_moves {
            feed(m as u64);
        }
        feed(0xffff_fffe);
        feed(self.cell_routines.len() as u64);
        for &r in &self.cell_routines {
            feed(r as u64);
        }
        h
    }

    /// Human-readable count summary (e.g. `"2 shapes, 4 targets"`).
    #[must_use]
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        let n_path = self.paths.len() + self.cell_routines.len();
        if n_path == 1 {
            parts.push("1 path".to_owned());
        } else if n_path > 1 {
            parts.push(format!("{n_path} paths"));
        }
        let n_obj = self.objects.len();
        if n_obj == 1 {
            parts.push("1 shape".to_owned());
        } else if n_obj > 1 {
            parts.push(format!("{n_obj} shapes"));
        }
        let n_tgt = self.targets.len() + self.cell_targets.len();
        if n_tgt == 1 {
            parts.push("1 target".to_owned());
        } else if n_tgt > 1 {
            parts.push(format!("{n_tgt} targets"));
        }
        let n_mv = self.path_moves.len() + self.cell_moves.len();
        if n_mv == 1 {
            parts.push("1 path move".to_owned());
        } else if n_mv > 1 {
            parts.push(format!("{n_mv} path moves"));
        }
        parts.join(", ")
    }
}

/// One drawn/pickable move of the station program: `(path_index, row_index,
/// move_kind, world_points)`.
#[derive(Debug, Clone, PartialEq)]
pub struct StationMovePolyline {
    /// Path index in `state.program.paths`.
    pub path: usize,
    /// Row index in `state.program.paths[path].rows`.
    pub row: usize,
    /// Move instruction kind (joint, linear, circular).
    pub kind: MoveKind,
    /// Sampled world-space polyline points (mm).
    pub points: Vec<DVec3>,
}

/// Build the world-space polylines for every move in the station program,
/// matching what the 3D viewport draws (so picking and rendering agree).
#[must_use]
pub fn station_move_polylines(state: &AppState) -> Vec<StationMovePolyline> {
    const ARC_SAMPLES: u32 = 24;
    let target = |id: TargetId| state.station.target_world_pose(id);
    let mut from = state
        .robot
        .as_ref()
        .and_then(|r| r.flange_world(&state.station));
    let mut out = Vec::new();
    for (pi, path) in state.program.paths.iter().enumerate() {
        for (ri, row) in path.rows.iter().enumerate() {
            let Some(to) = target(row.target) else {
                from = None;
                continue;
            };
            let mut points = Vec::new();
            if let Some(a) = from {
                match row.kind {
                    MoveKind::Joint | MoveKind::Linear => {
                        points.push(a.translation);
                        points.push(to.translation);
                    }
                    MoveKind::Circular { via } => {
                        let arc = target(via).and_then(|v| {
                            kine::path::Segment::arc(&a, &v, &to, 1.0, 1.0, 0.0).ok()
                        });
                        match arc {
                            Some((seg, _)) => {
                                points.reserve((ARC_SAMPLES + 1) as usize);
                                for k in 0..=ARC_SAMPLES {
                                    let u = f64::from(k) / f64::from(ARC_SAMPLES);
                                    points.push(seg.geometry.point(u));
                                }
                            }
                            None => {
                                points.push(a.translation);
                                points.push(to.translation);
                            }
                        }
                    }
                }
            }
            if points.len() >= 2 {
                out.push(StationMovePolyline {
                    path: pi,
                    row: ri,
                    kind: row.kind,
                    points,
                });
            }
            from = Some(to);
        }
    }
    out
}

/// Whether `kind` counts as a selectable 3D shape (non-robot geometry).
#[must_use]
pub const fn is_shape_kind(kind: ObjectKind) -> bool {
    matches!(
        kind,
        ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle
    )
}

/// True when `p` lies inside the axis-aligned rectangle `[min, max]`.
#[must_use]
pub fn in_rect(p: DVec2, min: DVec2, max: DVec2) -> bool {
    p.x >= min.x && p.x <= max.x && p.y >= min.y && p.y <= max.y
}

/// Euclidean distance from `p` to segment `a`–`b` in 2D pixels.
#[must_use]
pub fn segment_distance_2d(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let ab = b - a;
    let len2 = ab.length_squared();
    if len2 <= f64::EPSILON {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Exact Liang-Barsky test: true if the 2D segment `a`–`b` intersects (or
/// lies inside) the axis-aligned rectangle `[min, max]`.
#[must_use]
pub fn segment_intersects_rect(a: DVec2, b: DVec2, min: DVec2, max: DVec2) -> bool {
    if in_rect(a, min, max) || in_rect(b, min, max) {
        return true;
    }
    let d = b - a;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    let clip = |p: f64, q: f64, t0: &mut f64, t1: &mut f64| -> bool {
        if p.abs() <= f64::EPSILON {
            return q >= 0.0;
        }
        let r = q / p;
        if p < 0.0 {
            if r > *t1 {
                return false;
            }
            if r > *t0 {
                *t0 = r;
            }
        } else {
            if r < *t0 {
                return false;
            }
            if r < *t1 {
                *t1 = r;
            }
        }
        true
    };
    clip(-d.x, a.x - min.x, &mut t0, &mut t1)
        && clip(d.x, max.x - a.x, &mut t0, &mut t1)
        && clip(-d.y, a.y - min.y, &mut t0, &mut t1)
        && clip(d.y, max.y - a.y, &mut t0, &mut t1)
        && t0 <= t1
}

/// Pick the nearest station target within `tol_px` pixels.
#[must_use]
pub fn pick_station_target(
    state: &AppState,
    pixel: DVec2,
    size: DVec2,
    tol_px: f64,
) -> Option<TargetId> {
    let mut best: Option<(f64, TargetId)> = None;
    for target in state.station.targets() {
        let Some(world) = state.station.target_world_pose(target.id) else {
            continue;
        };
        let Some(p) = state.camera.project(world.translation, size) else {
            continue;
        };
        let d = p.distance(pixel);
        if d <= tol_px && best.is_none_or(|(b, _)| d < b) {
            best = Some((d, target.id));
        }
    }
    best.map(|(_, id)| id)
}

/// Pick the nearest station program move segment within `tol_px` pixels.
#[must_use]
pub fn pick_station_move(
    state: &AppState,
    pixel: DVec2,
    size: DVec2,
    tol_px: f64,
) -> Option<(usize, usize)> {
    let mut best: Option<(f64, (usize, usize))> = None;
    for mv in station_move_polylines(state) {
        for w in mv.points.windows(2) {
            if let [a, b] = w
                && let (Some(pa), Some(pb)) = (
                    state.camera.project(*a, size),
                    state.camera.project(*b, size),
                )
            {
                let d = segment_distance_2d(pixel, pa, pb);
                if d <= tol_px && best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, (mv.path, mv.row)));
                }
            }
        }
    }
    best.map(|(_, hit)| hit)
}

/// Pick the nearest visible 3D object under `pixel`. When `shapes_only` is
/// true, only non-robot 3D shapes (`Part`, `Fixture`, `Obstacle`) are
/// considered (robot links are ignored so parts behind the arm can be
/// picked cleanly).
#[must_use]
pub fn pick_shape(
    state: &AppState,
    pixel: DVec2,
    size: DVec2,
    shapes_only: bool,
) -> Option<ObjectId> {
    if !shapes_only {
        return state.hit_at(pixel, size).map(|h| h.object);
    }
    let ray = state.camera.ray_through(pixel, size)?;
    let mut best: Option<(f64, ObjectId)> = None;
    for obj in state
        .station
        .objects()
        .iter()
        .filter(|o| o.display.visible && is_shape_kind(o.kind))
    {
        let Some(mesh) = obj.mesh.and_then(|m| state.station.mesh(m)) else {
            continue;
        };
        let Some(world) = state.station.world_pose(obj.id) else {
            continue;
        };
        if let Some(wb) = state.station.world_bounds(obj.id)
            && pick::ray_aabb(ray, wb).is_none_or(|(enter, _)| best.is_some_and(|(d, _)| enter > d))
        {
            continue;
        }
        let inv = world.inverse();
        let local_ray = viewport::camera::Ray {
            origin: inv.transform_point(ray.origin),
            dir: inv.rotation * ray.dir,
        };
        let Some(hit) = pick::ray_mesh(local_ray, mesh) else {
            continue;
        };
        if best.is_none_or(|(d, _)| hit.t < d) {
            best = Some((hit.t, obj.id));
        }
    }
    best.map(|(_, id)| id)
}

/// The 12 edge pairs of the 8 corners of a box indexed by bitmask
/// `(x_hi << 0) | (y_hi << 1) | (z_hi << 2)`.
const BOX_EDGES: [(usize, usize); 12] = [
    (0, 1),
    (2, 3),
    (4, 5),
    (6, 7),
    (0, 2),
    (1, 3),
    (4, 6),
    (5, 7),
    (0, 4),
    (1, 5),
    (2, 6),
    (3, 7),
];

/// Test one polyline of 3D world points against the screen rectangle
/// `[min, max]`.
fn polyline_in_box(
    state: &AppState,
    points: &[DVec3],
    min: DVec2,
    max: DVec2,
    size: DVec2,
    crossing: bool,
) -> bool {
    if points.is_empty() {
        return false;
    }
    if !crossing {
        return points.iter().all(|p| {
            state
                .camera
                .project(*p, size)
                .is_some_and(|s| in_rect(s, min, max))
        });
    }
    if points.len() == 1 {
        return state
            .camera
            .project(points[0], size)
            .is_some_and(|s| in_rect(s, min, max));
    }
    for w in points.windows(2) {
        if let [a, b] = w
            && let (Some(pa), Some(pb)) = (
                state.camera.project(*a, size),
                state.camera.project(*b, size),
            )
            && segment_intersects_rect(pa, pb, min, max)
        {
            return true;
        }
    }
    false
}

/// Test one 3D shape object against the screen rectangle `[min, max]`.
fn shape_in_box(
    state: &AppState,
    id: ObjectId,
    min: DVec2,
    max: DVec2,
    size: DVec2,
    crossing: bool,
) -> bool {
    let Some(obj) = state.station.object(id) else {
        return false;
    };
    let Some(mesh) = obj.mesh.and_then(|m| state.station.mesh(m)) else {
        return false;
    };
    let Some(bounds) = mesh.bounds() else {
        return false;
    };
    let Some(world) = state.station.world_pose(id) else {
        return false;
    };
    let lo = bounds.min.as_dvec3();
    let hi = bounds.max.as_dvec3();
    let mut corners = [None; 8];
    for (idx, slot) in corners.iter_mut().enumerate() {
        let local = DVec3::new(
            if idx & 1 != 0 { hi.x } else { lo.x },
            if idx & 2 != 0 { hi.y } else { lo.y },
            if idx & 4 != 0 { hi.z } else { lo.z },
        );
        let w = world.transform_point(local);
        *slot = state.camera.project(w, size);
    }
    if !crossing {
        return corners
            .iter()
            .all(|c| c.is_some_and(|p| in_rect(p, min, max)));
    }
    // Crossing mode: quick reject on screen AABB of projected corners.
    let mut smin = DVec2::splat(f64::INFINITY);
    let mut smax = DVec2::splat(f64::NEG_INFINITY);
    let mut any = false;
    for p in corners.into_iter().flatten() {
        any = true;
        if in_rect(p, min, max) {
            return true;
        }
        smin = smin.min(p);
        smax = smax.max(p);
    }
    if any && (smax.x < min.x || smin.x > max.x || smax.y < min.y || smin.y > max.y) {
        return false;
    }
    // Any edge of the oriented bounding box crosses the marquee rectangle.
    for (i, j) in BOX_EDGES {
        if let (Some(a), Some(b)) = (corners[i], corners[j])
            && segment_intersects_rect(a, b, min, max)
        {
            return true;
        }
    }
    // Fallback when the marquee rectangle sits completely inside a large face
    // of the object: test a ray through the rectangle's centre against the mesh.
    let centre = (min + max) * 0.5;
    if let Some(ray) = state.camera.ray_through(centre, size) {
        let inv = world.inverse();
        let local_ray = viewport::camera::Ray {
            origin: inv.transform_point(ray.origin),
            dir: inv.rotation * ray.dir,
        };
        if pick::ray_mesh(local_ray, mesh).is_some() {
            return true;
        }
    }
    false
}

/// Select every visible entity inside (or crossing, when dragged
/// right-to-left) the marquee rectangle from `start_px` to `end_px` that
/// matches `filter`.
#[must_use]
pub fn box_select(
    state: &AppState,
    start_px: DVec2,
    end_px: DVec2,
    size: DVec2,
    filter: SelectionFilter,
    cell_opts: CellPickOpts,
) -> SelectionSet {
    let min = start_px.min(end_px);
    let max = start_px.max(end_px);
    let crossing = end_px.x < start_px.x;
    let mut out = SelectionSet::default();

    // 1. 3D shapes (parts, fixtures, obstacles).
    if filter.allows_shapes() {
        for obj in state
            .station
            .objects()
            .iter()
            .filter(|o| o.display.visible && is_shape_kind(o.kind))
        {
            if shape_in_box(state, obj.id, min, max, size, crossing) {
                out.objects.push(obj.id);
            }
        }
    }

    // 2. Targets (backup targets when a backup is open, station targets otherwise).
    if filter.allows_targets() {
        if let Some(cell) = state.cell.as_ref() {
            if cell_opts.show_targets {
                for (i, t) in cell.build.targets.iter().enumerate() {
                    if let Some(w) = t.world
                        && let Some(px) = state.camera.project(w.translation, size)
                        && in_rect(px, min, max)
                    {
                        out.cell_targets.push(i);
                    }
                }
            }
        } else {
            for t in state.station.targets() {
                if let Some(w) = state.station.target_world_pose(t.id)
                    && let Some(px) = state.camera.project(w.translation, size)
                    && in_rect(px, min, max)
                {
                    out.targets.push(t.id);
                }
            }
        }
    }

    // 3. Paths / moves.
    if filter.allows_paths() {
        if let Some(cell) = state.cell.as_ref() {
            for (i, m) in cell.build.moves.iter().enumerate() {
                let shown = cell_opts.show_all || cell_opts.routine.is_none_or(|r| r == m.routine);
                if shown && polyline_in_box(state, &m.points, min, max, size, crossing) {
                    out.cell_moves.push(i);
                }
            }
        } else {
            for mv in station_move_polylines(state) {
                if polyline_in_box(state, &mv.points, min, max, size, crossing) {
                    out.path_moves.push((mv.path, mv.row));
                }
            }
        }
    }

    out.sort();
    out
}

impl AppState {
    /// Combined world bounds of every item in [`AppState::selection`], falling
    /// back to [`AppState::selected`]. Used by "Fit selected".
    #[must_use]
    pub fn multi_selection_bounds(&self) -> Option<Aabb> {
        fn include(acc: &mut Option<Aabb>, b: Aabb) {
            *acc = Some(match *acc {
                Some(a) => a.union(b),
                None => b,
            });
        }
        fn include_point(acc: &mut Option<Aabb>, p: DVec3) {
            if p.is_finite() {
                let v = p.as_vec3();
                include(
                    acc,
                    Aabb {
                        min: v - glam::Vec3::splat(60.0),
                        max: v + glam::Vec3::splat(60.0),
                    },
                );
            }
        }
        let mut combined: Option<Aabb> = None;
        for &id in &self.selection.objects {
            if let Some(b) = self.station.world_bounds(id) {
                include(&mut combined, b);
            }
        }
        for &id in &self.selection.targets {
            if let Some(w) = self.station.target_world_pose(id) {
                include_point(&mut combined, w.translation);
            }
        }
        let moves = self.selection.station_moves(self);
        if !moves.is_empty() {
            for mv in station_move_polylines(self) {
                if moves.contains(&(mv.path, mv.row)) {
                    for p in mv.points {
                        include_point(&mut combined, p);
                    }
                }
            }
        }
        if let Some(cell) = self.cell.as_ref() {
            for &ti in &self.selection.cell_targets {
                if let Some(w) = cell.build.targets.get(ti).and_then(|t| t.world) {
                    include_point(&mut combined, w.translation);
                }
            }
            for mi in self.selection.backup_moves(self) {
                if let Some(m) = cell.build.moves.get(mi) {
                    for &p in &m.points {
                        include_point(&mut combined, p);
                    }
                }
            }
        }
        combined.or_else(|| self.selection_bounds())
    }

    /// Translate multiple station objects by `delta` (world mm) in one undo
    /// step. Returns how many movable objects moved.
    pub fn translate_objects(&mut self, ids: &[ObjectId], delta: DVec3) -> usize {
        if !delta.is_finite() || delta.length_squared() <= 1e-18 {
            return 0;
        }
        let mut undo = Vec::new();
        for &id in ids {
            let Some(obj) = self.station.object(id) else {
                continue;
            };
            if matches!(
                obj.kind,
                ObjectKind::Robot | ObjectKind::RobotLink | ObjectKind::Tool
            ) {
                continue;
            }
            let local_delta = match obj.parent.and_then(|p| self.station.world_pose(p)) {
                Some(pw) => pw.rotation.inverse() * delta,
                None => delta,
            };
            let before = obj.local_pose;
            let after = Pose {
                translation: before.translation + local_delta,
                rotation: before.rotation,
            };
            if let Some(o) = self.station.object_mut(id) {
                o.local_pose = after;
                undo.push(Step::ObjectPose { id, pose: before });
            }
        }
        let n = undo.len();
        if n > 0 {
            self.journal.record(
                Step::Batch(undo),
                te(E::JournalMove).replacen("{}", &format!("{n} objects"), 1),
                None,
            );
        }
        n
    }

    /// Translate multiple station targets by `delta` (world mm) in one undo
    /// step. Returns how many targets moved.
    pub fn translate_targets(&mut self, ids: &[TargetId], delta: DVec3) -> usize {
        if !delta.is_finite() || delta.length_squared() <= 1e-18 {
            return 0;
        }
        let mut undo = Vec::new();
        for &id in ids {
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
            let after = Pose {
                translation: world.translation + delta,
                rotation: world.rotation,
            };
            if self.station.set_target_world_pose(id, after) {
                undo.push(Step::TargetPose { id, pose: before });
            }
        }
        let n = undo.len();
        if n > 0 {
            self.journal.record(
                Step::Batch(undo),
                te(E::JournalMove).replacen("{}", &format!("{n} targets"), 1),
                None,
            );
        }
        n
    }

    /// Remove multiple station program moves `(path_idx, row_idx)` in one undo
    /// step. Returns how many rows were removed.
    pub fn delete_path_moves(&mut self, moves: &[(usize, usize)]) -> usize {
        if moves.is_empty() {
            return 0;
        }
        let before = self.program.clone();
        let mut sorted: Vec<(usize, usize)> = moves.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        let mut removed = 0usize;
        for (pi, ri) in sorted.into_iter().rev() {
            if let Some(path) = self.program.paths.get_mut(pi)
                && ri < path.rows.len()
            {
                path.rows.remove(ri);
                // Keep calls anchored cleanly after the removed row.
                for c in &mut path.calls {
                    if c.at > ri {
                        c.at -= 1;
                    }
                    c.at = c.at.min(path.rows.len());
                }
                removed += 1;
            }
        }
        if removed > 0 {
            self.journal.record(
                Step::Program(Box::new(before)),
                tw(W::JournalRemoveSteps).replacen("{}", &removed.to_string(), 1),
                None,
            );
        }
        removed
    }

    /// Hide multiple station objects at once; clears them from the selection.
    pub fn hide_objects(&mut self, ids: &[ObjectId]) -> usize {
        let mut hidden = 0usize;
        for &id in ids {
            if let Some(obj) = self.station.object_mut(id)
                && obj.display.visible
            {
                obj.display.visible = false;
                hidden += 1;
            }
            if self.selected == Some(id) {
                self.selected = None;
            }
            self.selection.objects.retain(|x| *x != id);
        }
        hidden
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::imported;
    use viewport::camera::ViewPreset;

    #[test]
    fn tree_clicks_select_like_a_file_list() {
        // A tree: path 0 (moves 0..3), a target, path 1 (moves 0..2).
        let order = [
            SelKey::Path(0),
            SelKey::Move(0, 0),
            SelKey::Move(0, 1),
            SelKey::Move(0, 2),
            SelKey::Target(TargetId(7)),
            SelKey::Path(1),
            SelKey::Move(1, 0),
            SelKey::Move(1, 1),
        ];
        let none = SelectionSet::default();
        // A click: that row alone, the anchor.
        let (s, anchor) = tree_click(&none, &order, None, SelKey::Move(0, 1), false, false);
        assert_eq!(s.path_moves, vec![(0, 1)]);
        assert_eq!(anchor, SelKey::Move(0, 1));
        // Shift+click further down: every move between, not the target or
        // the path between them; the anchor stays.
        let (s, anchor) = tree_click(&s, &order, Some(anchor), SelKey::Move(1, 0), false, true);
        assert_eq!(s.path_moves, vec![(0, 1), (0, 2), (1, 0)]);
        assert!(s.targets.is_empty() && s.paths.is_empty());
        assert_eq!(anchor, SelKey::Move(0, 1));
        // Shift+click above the anchor: the range flips, the old one goes.
        let (s, _) = tree_click(&s, &order, Some(anchor), SelKey::Move(0, 0), false, true);
        assert_eq!(s.path_moves, vec![(0, 0), (0, 1)]);
        // Ctrl+click: in, then out; the clicked row is the new anchor.
        let (s, anchor) = tree_click(&s, &order, Some(anchor), SelKey::Path(1), true, false);
        assert_eq!(s.paths, vec![1]);
        assert_eq!(s.path_moves, vec![(0, 0), (0, 1)]);
        assert_eq!(anchor, SelKey::Path(1));
        let (s2, _) = tree_click(&s, &order, Some(anchor), SelKey::Path(1), true, false);
        assert!(s2.paths.is_empty());
        // Ctrl+Shift+click adds a range: paths 1 back to 0 join the moves.
        let (s, _) = tree_click(&s, &order, Some(anchor), SelKey::Path(0), true, true);
        assert_eq!(s.paths, vec![0, 1]);
        assert_eq!(s.path_moves, vec![(0, 0), (0, 1)]);
        assert_eq!(s.len(), 4);
        // A row the tree did not draw, or no anchor: just that row.
        let (s, _) = tree_click(&s, &order, None, SelKey::CellMove(3), false, true);
        assert_eq!(s.cell_moves, vec![3]);
        assert_eq!(s.len(), 1);
        // contains / toggle / remove agree.
        let mut t = SelectionSet::only(SelKey::CellRoutine(2));
        assert!(t.contains(SelKey::CellRoutine(2)));
        assert!(!t.toggle(SelKey::CellRoutine(2)));
        assert!(t.is_empty());
        assert!(t.toggle(SelKey::Object(ObjectId(4))));
        t.remove(SelKey::Object(ObjectId(4)));
        assert!(t.is_empty());
        assert_eq!(
            SelectionSet::only(SelKey::Path(3)).summary(),
            "1 path".to_owned()
        );
    }

    #[test]
    fn selected_paths_cover_their_moves_and_targets() {
        let mut state = AppState::demo();
        let n = state.program.paths[0].rows.len();
        assert!(n > 1);
        state.selection = SelectionSet::only(SelKey::Path(0));
        assert_eq!(state.selection.station_moves(&state).len(), n);
        let targets = state.selection.station_targets(&state);
        // Every move's target, and a MoveC's circle point, each once.
        for row in &state.program.paths[0].rows {
            assert!(targets.contains(&row.target));
            if let crate::program::MoveKind::Circular { via } = row.kind {
                assert!(targets.contains(&via));
            }
        }
        let mut unique = targets.clone();
        unique.sort_unstable_by_key(|t| t.0);
        unique.dedup();
        assert_eq!(unique.len(), targets.len());
        assert!(state.multi_selection_bounds().is_some());
        // A path that went away is dropped.
        let mut sel = state.selection.clone();
        sel.paths.push(99);
        sel.validate(&state);
        assert_eq!(sel.paths, vec![0]);
    }

    #[test]
    fn segment_rect_intersection_cases() {
        let min = DVec2::new(10.0, 10.0);
        let max = DVec2::new(50.0, 50.0);
        // Inside.
        assert!(segment_intersects_rect(
            DVec2::new(20.0, 20.0),
            DVec2::new(30.0, 40.0),
            min,
            max
        ));
        // Diagonal crossing straight through without either endpoint inside.
        assert!(segment_intersects_rect(
            DVec2::new(0.0, 0.0),
            DVec2::new(60.0, 60.0),
            min,
            max
        ));
        // Completely outside.
        assert!(!segment_intersects_rect(
            DVec2::new(0.0, 60.0),
            DVec2::new(60.0, 80.0),
            min,
            max
        ));
        // Misses corner diagonally.
        assert!(!segment_intersects_rect(
            DVec2::new(0.0, 5.0),
            DVec2::new(5.0, 0.0),
            min,
            max
        ));
    }

    #[test]
    fn box_select_respects_filter_and_window_vs_crossing_on_station() {
        let mut state = AppState::demo();
        let vp = DVec2::new(1200.0, 800.0);
        state.camera.set_preset(ViewPreset::Top);
        state.fit_camera(vp.x / vp.y);

        // Project all 4 demo targets and compute a tight screen box around them.
        let pts: Vec<DVec2> = state
            .station
            .targets()
            .iter()
            .map(|t| {
                let w = state.station.target_world_pose(t.id).unwrap();
                state.camera.project(w.translation, vp).unwrap()
            })
            .collect();
        let mut lo = DVec2::splat(f64::INFINITY);
        let mut hi = DVec2::splat(f64::NEG_INFINITY);
        for p in &pts {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        let pad = DVec2::splat(8.0);
        let a = lo - pad;
        let b = hi + pad;

        // Filter: Targets only -> gets all 4 targets, zero shapes, zero path moves.
        let sel_t = box_select(
            &state,
            a,
            b,
            vp,
            SelectionFilter::Targets,
            CellPickOpts::default(),
        );
        assert_eq!(sel_t.targets.len(), 4);
        assert!(sel_t.objects.is_empty());
        assert!(sel_t.path_moves.is_empty());

        // Filter: Paths only (crossing, right-to-left) -> gets path moves, zero targets/shapes.
        let sel_p = box_select(
            &state,
            b,
            a,
            vp,
            SelectionFilter::Paths,
            CellPickOpts::default(),
        );
        assert!(!sel_p.path_moves.is_empty());
        assert!(sel_p.targets.is_empty());
        assert!(sel_p.objects.is_empty());

        // Filter: Shapes only (crossing, right-to-left) -> hits Plate and Table (not targets/moves).
        let sel_s = box_select(
            &state,
            b,
            a,
            vp,
            SelectionFilter::Shapes,
            CellPickOpts::default(),
        );
        let plate = state.object_by_name("Plate").unwrap();
        assert!(sel_s.objects.contains(&plate));
        assert!(sel_s.targets.is_empty());
        assert!(sel_s.path_moves.is_empty());

        // Window (left-to-right) with tight box around only targets does NOT include Table (bigger than box).
        let table = state.object_by_name("Table").unwrap();
        let sel_win = box_select(
            &state,
            a,
            b,
            vp,
            SelectionFilter::Shapes,
            CellPickOpts::default(),
        );
        assert!(!sel_win.objects.contains(&table));
    }

    #[test]
    fn box_select_works_on_backup_targets_and_paths() {
        let dir = std::env::temp_dir().join("openstation_test_box_sel_backup");
        let _ = std::fs::remove_dir_all(&dir);
        imported::write_sample_backup(&dir).unwrap();
        let mut state = AppState::default();
        state.import_backup(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let vp = DVec2::new(1200.0, 800.0);
        state.fit_camera(vp.x / vp.y);

        // Full viewport drag selects backup targets when filter is Targets.
        let sel_t = box_select(
            &state,
            DVec2::ZERO,
            vp,
            vp,
            SelectionFilter::Targets,
            CellPickOpts::default(),
        );
        assert!(
            !sel_t.cell_targets.is_empty(),
            "expected backup targets inside full-viewport drag"
        );
        assert!(sel_t.cell_moves.is_empty());

        // Full viewport drag selects backup moves when filter is Paths.
        let sel_p = box_select(
            &state,
            vp,
            DVec2::ZERO,
            vp,
            SelectionFilter::Paths,
            CellPickOpts::default(),
        );
        assert!(
            !sel_p.cell_moves.is_empty(),
            "expected backup moves inside full-viewport drag"
        );
        assert!(sel_p.cell_targets.is_empty());
    }

    #[test]
    fn translate_multiple_targets_is_one_undo_step() {
        let mut state = AppState::demo();
        let ids: Vec<TargetId> = state.station.targets().iter().map(|t| t.id).collect();
        let before: Vec<DVec3> = ids
            .iter()
            .map(|id| state.station.target_world_pose(*id).unwrap().translation)
            .collect();
        let moved = state.translate_targets(&ids, DVec3::new(10.0, -5.0, 20.0));
        assert_eq!(moved, ids.len());
        for (id, b) in ids.iter().zip(&before) {
            let now = state.station.target_world_pose(*id).unwrap().translation;
            assert!((now - (*b + DVec3::new(10.0, -5.0, 20.0))).length() < 1e-9);
        }
        state.undo().unwrap();
        for (id, b) in ids.iter().zip(&before) {
            let now = state.station.target_world_pose(*id).unwrap().translation;
            assert!((now - *b).length() < 1e-9);
        }
    }

    #[test]
    fn pick_station_move_hits_linear_segment() {
        let mut state = AppState::demo();
        let vp = DVec2::new(1200.0, 800.0);
        state.camera.set_preset(ViewPreset::Top);
        state.fit_camera(vp.x / vp.y);
        let polys = station_move_polylines(&state);
        assert!(!polys.is_empty());
        // Midpoint of the second move (MoveL from Target_10 to Target_20).
        let mv = &polys[1];
        let mid = (mv.points[0] + mv.points[1]) * 0.5;
        let px = state.camera.project(mid, vp).unwrap();
        let hit = pick_station_move(&state, px, vp, 6.0);
        assert_eq!(hit, Some((mv.path, mv.row)));
    }
}
