//! The orientation optimizer: a path's tool spin, chosen for the robot.
//!
//! A cutting or welding tool works the same whatever its turn about its
//! own axis, but the robot does not: one spin puts axis 5 through zero (the
//! wrist singularity), another runs axis 6 into its limit, a third flips
//! the arm between two points. [`spin_map`] solves every point of a path at
//! every spin (the inverse kinematics chained along the path, so each row
//! is one continuous motion) and rates each cell; [`best_profile`] finds,
//! by dynamic programming, the spin per point that keeps every point
//! reachable, away from limits and the singularity, and changes smoothly —
//! the cost a sum of per-cell penalties and per-step changes of spin and
//! joints. Points can be pinned to a spin by hand.
//!
//! The margins (10° from a limit, |A5| ≥ 10°) and the weights are
//! OpenStation's choices, not ABB values.

use glam::DQuat;
use kine::ik;
use kine::model::RobotModel;
use station_model::scene::Pose;

/// How a cell of the map rates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellState {
    /// Reached, clear of limits and the wrist singularity.
    Ok,
    /// Reached, but an axis is close to its limit.
    NearLimit,
    /// Reached, but axis 5 is close to zero (axes 4 and 6 aligned).
    NearWrist,
    /// No in-limit solution.
    Unreachable,
}

/// One point at one spin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cell {
    /// How it rates.
    pub state: CellState,
    /// The axes (rad), when reached.
    pub joints: Option<[f64; 6]>,
    /// The smallest distance of an axis to its limit, degrees.
    pub limit_margin_deg: f64,
    /// Axis 5, degrees.
    pub a5_deg: f64,
}

/// The optimizer's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpinOptions {
    /// Spins from −range to +range, degrees.
    pub range_deg: f64,
    /// Between spins, degrees.
    pub step_deg: f64,
    /// Closer to a limit than this is "near a limit", degrees.
    pub limit_margin_deg: f64,
    /// |A5| below this is "near the wrist singularity", degrees.
    pub wrist_margin_deg: f64,
    /// A larger change of any axis between two points counts as a flip,
    /// degrees.
    pub max_jump_deg: f64,
}

impl Default for SpinOptions {
    fn default() -> Self {
        Self {
            range_deg: 180.0,
            step_deg: 5.0,
            limit_margin_deg: 10.0,
            wrist_margin_deg: 10.0,
            max_jump_deg: 45.0,
        }
    }
}

/// Every point of a path at every spin.
#[derive(Debug, Clone, PartialEq)]
pub struct SpinMap {
    /// The spins, degrees, ascending; one row each.
    pub spins_deg: Vec<f64>,
    /// `cells[point][spin]`.
    pub cells: Vec<Vec<Cell>>,
}

impl SpinMap {
    /// The spin index nearest to `deg`.
    #[must_use]
    pub fn spin_index(&self, deg: f64) -> usize {
        self.spins_deg
            .iter()
            .enumerate()
            .min_by(|a, b| (a.1 - deg).abs().total_cmp(&(b.1 - deg).abs()))
            .map_or(0, |(i, _)| i)
    }

    /// How many points have no reachable spin at all.
    #[must_use]
    pub fn hopeless_points(&self) -> usize {
        self.cells
            .iter()
            .filter(|row| row.iter().all(|c| c.state == CellState::Unreachable))
            .count()
    }
}

/// A target turned by `spin_deg` about its own Z (the tool axis): the same
/// point and approach, another turn.
#[must_use]
pub fn spun(pose: Pose, spin_deg: f64) -> Pose {
    pose.compose(Pose {
        translation: glam::DVec3::ZERO,
        rotation: DQuat::from_rotation_z(spin_deg.to_radians()),
    })
}

fn rate(model: &RobotModel, joints: [f64; 6], o: &SpinOptions) -> Cell {
    let margin = model
        .limits
        .iter()
        .zip(joints)
        .map(|(l, j)| (j - l.min).min(l.max - j).to_degrees())
        .fold(f64::INFINITY, f64::min);
    let a5 = joints[4].to_degrees();
    let state = if a5.abs() < o.wrist_margin_deg {
        CellState::NearWrist
    } else if margin < o.limit_margin_deg {
        CellState::NearLimit
    } else {
        CellState::Ok
    };
    Cell {
        state,
        joints: Some(joints),
        limit_margin_deg: margin,
        a5_deg: a5,
    }
}

/// Solve every point (TCP poses, world) at every spin: the robot at
/// `base` with its TCP `tool` in the flange frame, each spin's row chained
/// along the path from `seed`.
#[must_use]
pub fn spin_map(
    model: &RobotModel,
    base: Pose,
    tool: Pose,
    points: &[Pose],
    seed: [f64; 6],
    o: &SpinOptions,
) -> SpinMap {
    let step = o.step_deg.clamp(0.5, 90.0);
    let range = o.range_deg.clamp(0.0, 180.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let n = (range / step).floor() as usize;
    #[allow(clippy::cast_precision_loss)]
    let mut spins_deg: Vec<f64> = (0..=2 * n).map(|k| -range + step * k as f64).collect();
    // −180° and +180° are one turn: keep one.
    if range >= 180.0 - 1e-9 && spins_deg.len() > 1 {
        spins_deg.pop();
    }
    let base_inv = base.inverse();
    let tool_inv = tool.inverse();
    // Each spin's row is chained along the path on its own: the rows run
    // on every core.
    let rows: Vec<Vec<Cell>> = crate::jobs::par_map(&spins_deg, |&s| {
        let mut chain = seed;
        points
            .iter()
            .map(|p| {
                let flange = base_inv.compose(spun(*p, s)).compose(tool_inv);
                match ik::nearest_to_seed(model, &flange, &chain) {
                    Ok(Some(sol)) => {
                        chain = sol.joints;
                        rate(model, sol.joints, o)
                    }
                    _ => Cell {
                        state: CellState::Unreachable,
                        joints: None,
                        limit_margin_deg: 0.0,
                        a5_deg: 0.0,
                    },
                }
            })
            .collect()
    });
    let mut cells = vec![Vec::with_capacity(spins_deg.len()); points.len()];
    for row in rows {
        for (i, cell) in row.into_iter().enumerate() {
            if let Some(r) = cells.get_mut(i) {
                r.push(cell);
            }
        }
    }
    SpinMap { spins_deg, cells }
}

/// A cell's own cost; `None` when it cannot be used.
fn cell_cost(c: &Cell, o: &SpinOptions) -> Option<f64> {
    if c.state == CellState::Unreachable {
        return None;
    }
    let mut cost = 0.0;
    if c.limit_margin_deg < o.limit_margin_deg {
        cost += 4.0 * (o.limit_margin_deg - c.limit_margin_deg) / o.limit_margin_deg;
    }
    if c.a5_deg.abs() < o.wrist_margin_deg {
        cost += 4.0 * (o.wrist_margin_deg - c.a5_deg.abs()) / o.wrist_margin_deg;
    }
    Some(cost)
}

/// The cost of going from one cell to the next.
fn step_cost(a: &Cell, b: &Cell, da_deg: f64, o: &SpinOptions) -> f64 {
    let jump = match (a.joints, b.joints) {
        (Some(x), Some(y)) => x
            .iter()
            .zip(y)
            .map(|(p, q)| (p - q).abs().to_degrees())
            .fold(0.0, f64::max),
        _ => 0.0,
    };
    let flip = if jump > o.max_jump_deg { 50.0 } else { 0.0 };
    0.02 * da_deg.abs() / o.step_deg.max(0.5) + 0.5 * jump / o.max_jump_deg.max(1.0) + flip
}

/// The spin (index into [`SpinMap::spins_deg`]) per point with the least
/// total cost; `pins[i]` forces point `i`'s spin. `None` when some point
/// has no usable cell (or its pin is not).
#[must_use]
pub fn best_profile(map: &SpinMap, o: &SpinOptions, pins: &[Option<usize>]) -> Option<Vec<usize>> {
    let n = map.cells.len();
    let s = map.spins_deg.len();
    if n == 0 || s == 0 {
        return Some(Vec::new());
    }
    let allowed = |i: usize, j: usize| pins.get(i).copied().flatten().is_none_or(|p| p == j);
    // A slight preference for the targets as written (spin 0).
    let zero = map.spin_index(0.0);
    let mut cost = vec![f64::INFINITY; s];
    for (j, c) in map.cells[0].iter().enumerate() {
        if let (true, Some(k)) = (allowed(0, j), cell_cost(c, o)) {
            cost[j] = k + 0.002 * map.spins_deg[j].abs() * f64::from(u8::from(j != zero));
        }
    }
    let mut back = vec![vec![0usize; s]; n];
    for i in 1..n {
        let mut next = vec![f64::INFINITY; s];
        for j in 0..s {
            if !allowed(i, j) {
                continue;
            }
            let Some(own) = cell_cost(&map.cells[i][j], o) else {
                continue;
            };
            let mut best = (f64::INFINITY, 0);
            for (k, prev) in cost.iter().enumerate() {
                if !prev.is_finite() {
                    continue;
                }
                let d = map.spins_deg[j] - map.spins_deg[k];
                let c = prev + step_cost(&map.cells[i - 1][k], &map.cells[i][j], d, o);
                if c < best.0 {
                    best = (c, k);
                }
            }
            if best.0.is_finite() {
                next[j] = best.0 + own;
                back[i][j] = best.1;
            }
        }
        cost = next;
    }
    let (mut j, c) = cost
        .iter()
        .enumerate()
        .min_by(|a, b| a.1.total_cmp(b.1))
        .map(|(j, c)| (j, *c))?;
    if !c.is_finite() {
        return None;
    }
    let mut out = vec![0; n];
    for i in (0..n).rev() {
        out[i] = j;
        j = back[i][j];
    }
    Some(out)
}

/// How a chosen profile rates: cells per state, and flips between points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProfileVerdict {
    /// Points clear of everything.
    pub ok: usize,
    /// Points near a limit.
    pub near_limit: usize,
    /// Points near the wrist singularity.
    pub near_wrist: usize,
    /// Points not reached.
    pub unreachable: usize,
    /// Steps where an axis jumps more than the flip threshold.
    pub flips: usize,
}

/// Rate a profile (spin index per point).
#[must_use]
pub fn verdict(map: &SpinMap, profile: &[usize], o: &SpinOptions) -> ProfileVerdict {
    let mut v = ProfileVerdict::default();
    let mut prev: Option<[f64; 6]> = None;
    for (i, &j) in profile.iter().enumerate() {
        let Some(c) = map.cells.get(i).and_then(|r| r.get(j)) else {
            continue;
        };
        match c.state {
            CellState::Ok => v.ok += 1,
            CellState::NearLimit => v.near_limit += 1,
            CellState::NearWrist => v.near_wrist += 1,
            CellState::Unreachable => v.unreachable += 1,
        }
        if let (Some(a), Some(b)) = (prev, c.joints) {
            let jump = a
                .iter()
                .zip(b)
                .map(|(x, y)| (x - y).abs().to_degrees())
                .fold(0.0, f64::max);
            if jump > o.max_jump_deg {
                v.flips += 1;
            }
        }
        prev = c.joints;
    }
    v
}

/// What a spin plan's points are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpinPoint {
    /// A station target.
    Station(station_model::scene::TargetId),
    /// A target of the opened backup (index into its build).
    Cell(usize),
}

/// A path's targets, their map, and where it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct SpinPlan {
    /// The path's name.
    pub path: String,
    /// Its targets, each once, in the order the path uses them.
    pub points: Vec<SpinPoint>,
    /// Their names.
    pub names: Vec<String>,
    /// The map.
    pub map: SpinMap,
    /// The options it was made with.
    pub options: SpinOptions,
}

impl crate::state::AppState {
    /// The spin map of station path `path`, with the robot's tool, from
    /// the robot's posture now.
    ///
    /// # Errors
    /// A sentence for no robot, no such path, or a path without targets.
    pub fn spin_plan_station(&self, path: usize, o: &SpinOptions) -> Result<SpinPlan, String> {
        use crate::i18n::{WorkText as W, tw};
        use crate::program::MoveKind;
        let robot = self
            .robot
            .as_ref()
            .ok_or_else(|| tw(W::NoRobotToTeach).to_owned())?;
        let p = self
            .program
            .paths
            .get(path)
            .ok_or_else(|| tw(W::NoSuchPath).to_owned())?;
        let mut ids = Vec::new();
        for row in &p.rows {
            if let MoveKind::Circular { via } = row.kind
                && !ids.contains(&via)
            {
                ids.push(via);
            }
            if !ids.contains(&row.target) {
                ids.push(row.target);
            }
        }
        if ids.is_empty() {
            return Err(tw(W::PathEmpty).to_owned());
        }
        let mut poses = Vec::with_capacity(ids.len());
        let mut names = Vec::with_capacity(ids.len());
        for id in &ids {
            poses.push(
                self.station
                    .target_world_pose(*id)
                    .ok_or_else(|| tw(W::NotAWorkObject).to_owned())?,
            );
            names.push(
                self.station
                    .targets()
                    .iter()
                    .find(|t| t.id == *id)
                    .map_or_else(String::new, |t| t.name.clone()),
            );
        }
        let base = self
            .station
            .world_pose(robot.base)
            .unwrap_or(Pose::IDENTITY);
        let map = spin_map(&robot.model, base, robot.tframe(), &poses, robot.joints, o);
        Ok(SpinPlan {
            path: p.name.clone(),
            points: ids.into_iter().map(SpinPoint::Station).collect(),
            names,
            map,
            options: *o,
        })
    }

    /// The spin map of the opened backup's routine `routine`, with the
    /// tool its moves use, from the robot's posture now.
    ///
    /// # Errors
    /// A sentence for no backup, no such routine, a routine without
    /// targets, a target whose work object cannot be placed, or an
    /// unknown tool.
    pub fn spin_plan_backup(&self, routine: usize, o: &SpinOptions) -> Result<SpinPlan, String> {
        use crate::i18n::{WorkText as W, tw};
        let cell = self
            .cell
            .as_ref()
            .ok_or_else(|| tw(W::NoBackup).to_owned())?;
        let r = cell
            .build
            .routines
            .get(routine)
            .ok_or_else(|| tw(W::PickAPath).to_owned())?;
        let targets = cell.routine_targets(routine);
        if targets.is_empty() {
            return Err(tw(W::PathEmpty).to_owned());
        }
        let tool_name = cell
            .build
            .moves
            .get(r.moves.clone())
            .and_then(|ms| ms.iter().find(|m| m.target.is_some()))
            .map_or_else(|| "tool0".to_owned(), |m| m.tool.clone());
        let (_, tframe) = self
            .backup_tool(&tool_name)
            .ok_or_else(|| crate::paths::fill(tw(W::UnknownTool), &[&tool_name]))?;
        let mut poses = Vec::with_capacity(targets.len());
        let mut names = Vec::with_capacity(targets.len());
        for t in &targets {
            let target = cell
                .build
                .targets
                .get(*t)
                .ok_or_else(|| tw(W::PathEmpty).to_owned())?;
            poses.push(
                target
                    .world
                    .ok_or_else(|| tw(W::NotAWorkObject).to_owned())?,
            );
            names.push(target.name.clone());
        }
        let seed = self.robot.as_ref().map_or([0.0; 6], |r| r.joints);
        let map = spin_map(cell.robot(), cell.base, tframe, &poses, seed, o);
        Ok(SpinPlan {
            path: r.name.clone(),
            points: targets.into_iter().map(SpinPoint::Cell).collect(),
            names,
            map,
            options: *o,
        })
    }

    /// Turn the plan's targets to the profile's spins (spin index per
    /// point) as one undo step; a backup's targets get the configuration
    /// of the chosen solution too. Returns how many targets changed.
    ///
    /// # Errors
    /// A sentence when the plan no longer fits the station or backup, or
    /// the backup refuses the edit.
    pub fn apply_spins(&mut self, plan: &SpinPlan, profile: &[usize]) -> Result<usize, String> {
        use crate::i18n::{WorkText as W, tw};
        use crate::journal::Step;
        let mut station_steps = Vec::new();
        let mut cell_edits = Vec::new();
        for (i, point) in plan.points.iter().enumerate() {
            let Some(&j) = profile.get(i) else { continue };
            let spin = plan.map.spins_deg.get(j).copied().unwrap_or(0.0);
            let cell = plan.map.cells.get(i).and_then(|r| r.get(j));
            match *point {
                SpinPoint::Station(id) => {
                    if spin.abs() < 1e-9 {
                        continue;
                    }
                    let world = self
                        .station
                        .target_world_pose(id)
                        .ok_or_else(|| tw(W::StepGoneText).to_owned())?;
                    let frame = self
                        .station
                        .targets()
                        .iter()
                        .find(|t| t.id == id)
                        .and_then(|t| t.frame)
                        .and_then(|f| self.station.world_pose(f))
                        .unwrap_or(Pose::IDENTITY);
                    let local = frame.inverse().compose(spun(world, spin));
                    let before = self
                        .station
                        .set_target_pose(id, local)
                        .ok_or_else(|| tw(W::StepGoneText).to_owned())?;
                    station_steps.push(Step::TargetPose { id, pose: before });
                }
                SpinPoint::Cell(t) => {
                    let Some(c) = self.cell.as_ref() else {
                        return Err(tw(W::NoBackup).to_owned());
                    };
                    let world = c
                        .build
                        .targets
                        .get(t)
                        .and_then(|x| x.world)
                        .ok_or_else(|| tw(W::StepGoneText).to_owned())?;
                    let conf = cell
                        .and_then(|x| x.joints)
                        .and_then(|j| ik::conf_data(c.robot(), &j));
                    cell_edits.push((t, spun(world, spin), conf));
                }
            }
        }
        let label = crate::paths::fill(tw(W::JournalOptimize), &[&plan.path]);
        if !station_steps.is_empty() {
            let n = station_steps.len();
            self.journal.record(Step::Batch(station_steps), label, None);
            return Ok(n);
        }
        if cell_edits.is_empty() {
            return Ok(0);
        }
        self.edit_backup(|cell| cell.set_targets_world_conf(&cell_edits, &label))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glam::DVec3;

    /// A straight line of points in front of the robot, tool pointing
    /// down, written with a spin that puts axis 6 near its limit.
    fn line(spin_deg: f64) -> Vec<Pose> {
        (0..8)
            .map(|k| {
                #[allow(clippy::cast_precision_loss)]
                let y = -200.0 + 50.0 * k as f64;
                spun(
                    Pose {
                        translation: DVec3::new(1400.0, y, 600.0),
                        rotation: DQuat::from_rotation_x(std::f64::consts::PI),
                    },
                    spin_deg,
                )
            })
            .collect()
    }

    #[test]
    fn spun_keeps_the_point_and_the_tool_axis() {
        let p = line(0.0)[0];
        let q = spun(p, 73.0);
        assert_eq!(q.translation, p.translation);
        assert!((q.rotation * DVec3::Z - p.rotation * DVec3::Z).length() < 1e-12);
        assert!((q.rotation * DVec3::X).angle_between(p.rotation * DVec3::X) > 1.2);
    }

    #[test]
    fn the_map_rates_every_spin_and_the_profile_is_smooth_and_clear() {
        let model = RobotModel::irb4600_40_255();
        let o = SpinOptions::default();
        let points = line(0.0);
        let map = spin_map(
            &model,
            Pose::IDENTITY,
            Pose::IDENTITY,
            &points,
            [0.0; 6],
            &o,
        );
        assert_eq!(map.spins_deg.len(), 72);
        assert_eq!(map.cells.len(), points.len());
        assert!(map.cells.iter().all(|r| r.len() == 72));
        assert_eq!(map.hopeless_points(), 0);
        // Pointing straight down at this height puts the wrist near A5 = 0
        // for none of the spins, but some spins are better than others.
        let profile = best_profile(&map, &o, &vec![None; points.len()]).unwrap();
        let v = verdict(&map, &profile, &o);
        assert_eq!(v.unreachable, 0);
        assert_eq!(v.flips, 0);
        // Smooth: neighbouring points change spin by at most a few steps.
        for w in profile.windows(2) {
            let d = (map.spins_deg[w[0]] - map.spins_deg[w[1]]).abs();
            assert!(d <= 3.0 * o.step_deg, "{d}");
        }
        // Every chosen cell is no worse than the written spin's cell.
        let zero = map.spin_index(0.0);
        for (i, &j) in profile.iter().enumerate() {
            let chosen = cell_cost(&map.cells[i][j], &o).unwrap();
            if let Some(written) = cell_cost(&map.cells[i][zero], &o) {
                assert!(chosen <= written + 4.0, "point {i}");
            }
        }
    }

    #[test]
    fn a_station_path_is_turned_as_planned_and_still_runs() {
        use crate::state::AppState;
        let mut state = AppState::demo();
        let o = SpinOptions::default();
        let plan = state.spin_plan_station(0, &o).unwrap();
        assert_eq!(
            plan.names,
            ["Target_10", "Target_20", "Target_30", "Target_40"]
        );
        // Pin every point 30° off: a visible change, still reachable.
        let thirty = plan.map.spin_index(30.0);
        let profile = vec![thirty; plan.points.len()];
        let before: Vec<Pose> = plan
            .points
            .iter()
            .map(|p| match p {
                SpinPoint::Station(id) => state.station.target_world_pose(*id).unwrap(),
                SpinPoint::Cell(_) => unreachable!(),
            })
            .collect();
        assert_eq!(state.apply_spins(&plan, &profile).unwrap(), 4);
        for (p, b) in plan.points.iter().zip(&before) {
            let SpinPoint::Station(id) = p else { continue };
            let now = state.station.target_world_pose(*id).unwrap();
            assert!((now.translation - b.translation).length() < 1e-9);
            assert!((now.rotation * DVec3::Z - b.rotation * DVec3::Z).length() < 1e-9);
            assert!((now.rotation.angle_between(b.rotation).to_degrees() - 30.0).abs() < 1e-6);
        }
        let robot = state.robot.as_ref().unwrap();
        let sim = crate::program::simulate(&state.station, robot, &state.program).unwrap();
        assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
        // One undo step.
        assert!(state.undo().is_ok());
        let SpinPoint::Station(first) = plan.points[0] else {
            panic!()
        };
        let back = state.station.target_world_pose(first).unwrap();
        assert!(back.rotation.angle_between(before[0].rotation) < 1e-9);
    }

    #[test]
    fn a_backup_routine_gets_its_turns_and_configurations_in_one_edit() {
        use crate::imported::{RunSettings, write_sample_backup};
        use crate::state::AppState;
        let root = std::env::temp_dir().join(format!(
            "openstation-optimize-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let backup = root.join("cell");
        write_sample_backup(&backup).unwrap();
        let mut state = AppState::default();
        state.import_backup(&backup).unwrap();
        let cell = state.cell.as_ref().unwrap();
        let seam = cell.build.routine_by_name("Seam_1").unwrap();
        let o = SpinOptions::default();
        let plan = state.spin_plan_backup(seam, &o).unwrap();
        assert_eq!(
            plan.names,
            ["pStart", "pEdge", "pArcMid", "pArcEnd", "pBack"]
        );
        let profile = best_profile(&plan.map, &o, &vec![None; plan.points.len()]).unwrap();
        let v = verdict(&plan.map, &profile, &o);
        assert_eq!((v.unreachable, v.flips), (0, 0));
        // Force a turn so something is written, then check it.
        let pinned = vec![plan.map.spin_index(45.0); plan.points.len()];
        let n = state.apply_spins(&plan, &pinned).unwrap();
        assert_eq!(n, 5);
        let cell = state.cell.as_ref().unwrap();
        assert!(cell.build.is_clean(), "{:#?}", cell.build.diagnostics);
        assert_eq!(cell.undo_depth(), 1);
        // Each target's written configuration is the planned solution's.
        for (i, p) in plan.points.iter().enumerate() {
            let SpinPoint::Cell(t) = p else { continue };
            let joints = plan.map.cells[i][pinned[i]].joints.unwrap();
            let c = ik::conf_data(cell.robot(), &joints).unwrap();
            let want = [c.cf1, c.cf4, c.cf6, c.cfx].map(f64::from);
            assert_eq!(cell.build.targets[*t].robconf, want, "{}", plan.names[i]);
        }
        let cell = state.cell.as_mut().unwrap();
        let report = cell.simulate(&RunSettings::default()).unwrap();
        assert!(report.error.is_none(), "{:?}", report.error);
        assert!(state.undo().is_ok());
        assert!(!state.cell.as_ref().unwrap().is_changed());
        let _ = std::fs::remove_dir_all(&root);
    }
    #[test]
    fn pins_are_honoured_and_unreachable_points_are_said() {
        let model = RobotModel::irb4600_40_255();
        let o = SpinOptions::default();
        let points = line(0.0);
        let map = spin_map(
            &model,
            Pose::IDENTITY,
            Pose::IDENTITY,
            &points,
            [0.0; 6],
            &o,
        );
        let mut pins = vec![None; points.len()];
        let ninety = map.spin_index(90.0);
        pins[3] = Some(ninety);
        let profile = best_profile(&map, &o, &pins).unwrap();
        assert_eq!(profile[3], ninety);
        // A point far out of reach: no profile.
        let mut far = points.clone();
        far[2].translation = DVec3::new(9000.0, 0.0, 0.0);
        let map = spin_map(&model, Pose::IDENTITY, Pose::IDENTITY, &far, [0.0; 6], &o);
        assert_eq!(map.hopeless_points(), 1);
        assert!(best_profile(&map, &o, &vec![None; far.len()]).is_none());
    }
}
