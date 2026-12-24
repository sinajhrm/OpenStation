//! The reach and configuration check that runs with every simulation of
//! the station program, and the configurations the generated RAPID
//! writes.
//!
//! The program is walked the way the robot moves: `main`'s paths in order
//! (or one path), each path's moves and calls in order. A joint move goes
//! to the configuration nearest the robot's axes — the previous target's
//! arm configuration when this target can be reached in it, else the arm
//! configuration of an earlier target, else whatever is nearest; a linear
//! or circular move is followed in small steps (5 mm, 2°) from where the
//! robot is, the way the controller keeps the configuration on a linear
//! move. Each move gets a verdict:
//!
//! - reached as planned;
//! - reached only in an earlier target's configuration, or in another arm
//!   configuration (a large reorientation on a joint move);
//! - not followable as programmed, with the configuration to give the
//!   target where the linear stretch starts (every configuration there
//!   is tried for the whole stretch), or the configuration to write into
//!   a target a linear move reaches differently;
//! - out of reach in every configuration, with the nearest tool turn about
//!   its axis that reaches it.
//!
//! The configurations [`written_confs`] returns are what
//! `program::generate_source` writes into the robtargets: the arrival of
//! this same walk from the home position, or the configuration the user
//! pinned on a target (`Program::confs`, set by applying a suggestion).

use crate::i18n::{WorkText as W, tw};
use crate::paths::fill;
use crate::program::{MAIN_ROUTINE, MoveKind, Program, StepRef};
use crate::robot::RobotInstance;
use crate::state::AppState;
use kine::ik::{self, ConfData, ConfMatch};
use kine::{fk, path};
use station_model::scene::{Pose, Station, TargetId};
use std::collections::HashMap;

/// Longest step along a followed move (mm) …
const STEP_MM: f64 = 5.0;
/// … and largest turn of the tool per step (°).
const STEP_DEG: f64 = 2.0;
/// Most steps one move is followed in.
const MAX_STEPS: f64 = 2000.0;
/// A step that turns an arm axis (1–3) more than this jumped to another
/// configuration instead of moving (°).
const ARM_JUMP_DEG: f64 = 10.0;
/// … or a wrist axis (4–6) more than this (°).
const WRIST_JUMP_DEG: f64 = 30.0;
/// Tool turns tried for a target out of reach: multiples of this (°) …
const SPIN_STEP_DEG: f64 = 15.0;
/// … up to this many each way.
const SPIN_TRIES: u32 = 12;
/// Deepest nesting of calls followed.
const MAX_DEPTH: usize = 16;

/// What the check says about one move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Reached as planned.
    Ok,
    /// Reached only in the configuration of an earlier target (the
    /// previous target's does not reach it).
    EarlierConf,
    /// A joint move reaches it in another arm configuration than the
    /// previous target's: the robot turns over on the way.
    ConfChange,
    /// Not followable (or not reachable) as programmed: a configuration is
    /// suggested.
    Suggest,
    /// No configuration reaches it.
    Unreachable,
}

/// A configuration to give a target.
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    /// The target.
    pub target: TargetId,
    /// Its name.
    pub target_name: String,
    /// The configuration.
    pub conf: ConfData,
    /// Other configurations that work too.
    pub others: Vec<ConfData>,
}

/// One move of the walk.
#[derive(Debug, Clone, PartialEq)]
pub struct ReachRow {
    /// The path it belongs to.
    pub path: String,
    /// Its number among the path's moves (1-based).
    pub step: usize,
    /// How it moves.
    pub kind: MoveKind,
    /// Its target.
    pub target: TargetId,
    /// The target's name.
    pub target_name: String,
    /// What the check says.
    pub verdict: Verdict,
    /// The configuration the robot arrives in, when it does.
    pub conf: Option<ConfData>,
    /// The configuration to give a target, when one helps.
    pub suggestion: Option<Suggestion>,
    /// A turn of the tool about its axis that reaches the target (°).
    pub spin_deg: Option<f64>,
    /// What happened, in a sentence.
    pub note: String,
}

/// The check of a program (or one path).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReachReport {
    /// What was walked: `main` or a path's name.
    pub entry: String,
    /// Every move, in the order the robot runs them.
    pub rows: Vec<ReachRow>,
}

impl ReachReport {
    /// How many moves got this verdict.
    #[must_use]
    pub fn count(&self, v: Verdict) -> usize {
        self.rows.iter().filter(|r| r.verdict == v).count()
    }

    /// No move needs a change: none to suggest, none out of reach.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.count(Verdict::Suggest) == 0 && self.count(Verdict::Unreachable) == 0
    }

    /// The suggested configurations, one per target (the first wins).
    #[must_use]
    pub fn suggestions(&self) -> Vec<Suggestion> {
        let mut out: Vec<Suggestion> = Vec::new();
        for s in self.rows.iter().filter_map(|r| r.suggestion.as_ref()) {
            if !out.iter().any(|o| o.target == s.target) {
                out.push(s.clone());
            }
        }
        out
    }

    /// One line for the status bar and the panel's header.
    #[must_use]
    pub fn summary(&self) -> String {
        fill(
            tw(W::ReachSummary),
            &[
                &self.rows.len(),
                &(self.count(Verdict::Ok) + self.count(Verdict::ConfChange)),
                &self.count(Verdict::EarlierConf),
                &self.count(Verdict::Suggest),
                &self.count(Verdict::Unreachable),
            ],
        )
    }
}

/// `[cf1, cf4, cf6, cfx]`, as RAPID writes it.
#[must_use]
pub fn conf_text(c: ConfData) -> String {
    format!("[{}, {}, {}, {}]", c.cf1, c.cf4, c.cf6, c.cfx)
}

/// Why a followed move stopped, and where (0–1 along it).
enum Break {
    OutOfReach(f64),
    Jump(f64),
    /// The configuration selector changes on the way: with ConfL\On the
    /// controller refuses such a move (6-axis robots: 3HAC050917-001 rev AC
    /// §3.20, p. 1651).
    Cfx(f64),
}

/// Whether the controller's configuration supervision (ConfL\On, on by
/// default) lets a linear or circular move go from `start` to a target
/// written with `want`: for a 6-axis serial robot axes 1, 4 and 6 must
/// not turn more than 180° and cfx must not change. VERIFIED:
/// 3HAC050917-001 rev AC §1.55 ConfL (pp. 160–161) and §3.20 confdata
/// (p. 1651). The programmed position's axes are the solution with the
/// written configuration nearest `start` (A31's reading of `close`).
// ASSUMPTION: A39 - the programmed position's axes are the solution with
// the written confdata nearest the move's start (docs/decisions.md).
fn confl_allows(
    model: &kine::model::RobotModel,
    flange: &Pose,
    start: &[f64; 6],
    want: ConfData,
) -> bool {
    if ik::conf_data(model, start).is_some_and(|c| c.cfx != want.cfx) {
        return false;
    }
    match ik::solve_with_conf(model, flange, start, want) {
        Ok(Some((sol, ConfMatch::Exact))) => [0usize, 3, 5]
            .iter()
            .all(|&k| (sol.joints[k] - start[k]).abs() <= std::f64::consts::PI + 1e-9),
        _ => false,
    }
}

/// The moves in the order the robot runs them: (routine, move index). A
/// routine is a path by its index, or a `main` as written
/// ([`MAIN_ROUTINE`]): its own moves and its calls, in its order.
fn sequence(program: &Program, entry: Option<usize>) -> Vec<(usize, usize)> {
    fn expand(program: &Program, routine: usize, depth: usize, out: &mut Vec<(usize, usize)>) {
        let Some(p) = program.routine(routine) else {
            return;
        };
        if depth > MAX_DEPTH {
            return;
        }
        for step in p.order() {
            match step {
                StepRef::Move(k) => out.push((routine, k)),
                StepRef::Call(c) => {
                    if let Some(callee) = p.calls.get(c).and_then(|c| program.path_index(&c.path)) {
                        expand(program, callee, depth + 1, out);
                    }
                }
                StepRef::Instr(_) => {}
            }
        }
    }
    let mut out = Vec::new();
    match entry {
        Some(i) => expand(program, i, 0, &mut out),
        None if program.explicit_main().is_some() => expand(program, MAIN_ROUTINE, 0, &mut out),
        None => {
            for i in program.main_calls() {
                expand(program, i, 0, &mut out);
            }
        }
    }
    out
}

/// The station and robot the walk works in.
struct Ctx<'a> {
    station: &'a Station,
    robot: &'a RobotInstance,
    program: &'a Program,
    base: Pose,
}

/// A linear stretch: the target of the joint move that starts it, the
/// axes before that move, and the moves after it.
struct Stretch {
    start: TargetId,
    before: [f64; 6],
    moves: Vec<(TargetId, MoveKind)>,
}

impl Ctx<'_> {
    fn name(&self, id: TargetId) -> String {
        self.station
            .targets()
            .iter()
            .find(|t| t.id == id)
            .map_or_else(|| "?".to_owned(), |t| t.name.clone())
    }

    /// The flange pose (robot base frame) that puts the TCP on `tcp`.
    fn flange(&self, tcp: Pose) -> Pose {
        self.base
            .inverse()
            .compose(self.robot.flange_for_target(tcp))
    }

    /// The TCP (world) at these axes.
    fn tcp(&self, joints: &[f64; 6]) -> Pose {
        self.base
            .compose(fk::flange_pose(&self.robot.model, joints))
            .compose(self.robot.tframe())
    }

    /// The pinned configuration of a target.
    fn pin(&self, id: TargetId) -> Option<ConfData> {
        self.program.confs.get(&id).copied()
    }

    /// The axes at the end of a line (or, with `via`, an arc) from where
    /// the robot is to `to`, followed in small steps.
    fn follow(&self, start: &[f64; 6], via: Option<Pose>, to: Pose) -> Result<[f64; 6], Break> {
        let from = self.tcp(start);
        let seg = via
            .and_then(|v| path::Segment::arc(&from, &v, &to, 1.0, 1.0, 0.0).ok())
            .map_or_else(
                || path::Segment::line(&from, &to, 1.0, 1.0, 0.0),
                |(s, _)| s,
            );
        let length = seg.geometry.length();
        let turn = from.rotation.angle_between(to.rotation).to_degrees();
        let steps = ((length / STEP_MM).max(turn / STEP_DEG))
            .ceil()
            .clamp(4.0, MAX_STEPS);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to a small positive count"
        )]
        let n = steps as usize;
        let start_cfx = ik::conf_data(&self.robot.model, start).map(|c| c.cfx);
        let mut joints = *start;
        for i in 1..=n {
            #[allow(clippy::cast_precision_loss, reason = "small step counts")]
            let u = i as f64 / n as f64;
            let tcp = Pose {
                translation: seg.geometry.point(u),
                rotation: seg.q_at(u),
            };
            let Ok(Some(sol)) = ik::nearest_to_seed(&self.robot.model, &self.flange(tcp), &joints)
            else {
                return Err(Break::OutOfReach(u));
            };
            let jump = sol
                .joints
                .iter()
                .zip(&joints)
                .enumerate()
                .any(|(k, (a, b))| {
                    let limit = if k < 3 { ARM_JUMP_DEG } else { WRIST_JUMP_DEG };
                    (a - b).abs().to_degrees() > limit
                });
            if jump {
                return Err(Break::Jump(u));
            }
            if start_cfx.is_some_and(|c| c != sol.conf.cfx) {
                return Err(Break::Cfx(u));
            }
            joints = sol.joints;
        }
        Ok(joints)
    }

    /// The smallest turn of the tool about its axis that reaches `tcp`.
    fn spin_that_reaches(&self, tcp: Pose, seed: &[f64; 6]) -> Option<f64> {
        for k in 1..=SPIN_TRIES {
            for sign in [1.0, -1.0] {
                let deg = sign * f64::from(k) * SPIN_STEP_DEG;
                let turned = crate::optimize::spun(tcp, deg);
                if matches!(
                    ik::nearest_to_seed(&self.robot.model, &self.flange(turned), seed),
                    Ok(Some(_))
                ) {
                    return Some(deg);
                }
            }
        }
        None
    }

    /// Every configuration at a stretch's start from which all its moves
    /// can be followed, nearest to the axes before it first.
    fn stretch_confs(&self, s: &Stretch) -> Vec<(ConfData, f64)> {
        let Some(start) = self.station.target_world_pose(s.start) else {
            return Vec::new();
        };
        let Ok(all) =
            ik::solve_flange_seeded(&self.robot.model, &self.flange(start), Some(&s.before))
        else {
            return Vec::new();
        };
        let mut out: Vec<(ConfData, f64)> = Vec::new();
        for sol in &all.solutions {
            // The same arm configuration as near the axes before as can be.
            let Ok(Some((sol, _))) =
                ik::solve_with_conf(&self.robot.model, &self.flange(start), &s.before, sol.conf)
            else {
                continue;
            };
            let mut joints = sol.joints;
            let mut ok = true;
            for (t, kind) in &s.moves {
                let Some(to) = self.station.target_world_pose(*t) else {
                    ok = false;
                    break;
                };
                let via = match kind {
                    MoveKind::Circular { via } => self.station.target_world_pose(*via),
                    _ => None,
                };
                match self.follow(&joints, via, to) {
                    Ok(j) => joints = j,
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && !out.iter().any(|(c, _)| *c == sol.conf) {
                let cost: f64 = sol
                    .joints
                    .iter()
                    .zip(&s.before)
                    .map(|(a, b)| (a - b).powi(2))
                    .sum();
                out.push((sol.conf, cost));
            }
        }
        out.sort_by(|a, b| a.1.total_cmp(&b.1));
        out
    }

    /// A joint move's solution: the pinned configuration; else the
    /// previous target's arm configuration, else an earlier target's,
    /// else the nearest. With the verdict that choice earns.
    fn joint_solution(
        &self,
        target: TargetId,
        flange: &Pose,
        joints: &[f64; 6],
        history: &[(TargetId, ConfData)],
        written: Option<&HashMap<TargetId, ConfData>>,
    ) -> Option<(ik::IkSolution, Verdict, String)> {
        let model = &self.robot.model;
        let want = self
            .pin(target)
            .or_else(|| written.and_then(|w| w.get(&target).copied()));
        if let Some(want) = want {
            return match ik::solve_with_conf(model, flange, joints, want).ok()? {
                Some((sol, ConfMatch::Exact)) => {
                    let verdict = match history.last() {
                        Some((_, prev)) if prev.cfx != sol.conf.cfx => Verdict::ConfChange,
                        _ => Verdict::Ok,
                    };
                    Some((sol, verdict, String::new()))
                }
                Some((sol, _)) => Some((
                    sol,
                    Verdict::Suggest,
                    fill(tw(W::ReachPinnedOff), &[&conf_text(want)]),
                )),
                None => None,
            };
        }
        let arm = |c: ConfData| {
            ik::solve_with_conf(model, flange, joints, c)
                .ok()
                .flatten()
                .filter(|(s, _)| s.conf.cfx == c.cfx)
                .map(|(s, _)| s)
        };
        if let Some((_, prev)) = history.last() {
            if let Some(sol) = arm(*prev) {
                return Some((sol, Verdict::Ok, String::new()));
            }
            for (t, c) in history.iter().rev().skip(1) {
                if c.cfx == prev.cfx {
                    continue;
                }
                if let Some(sol) = arm(*c) {
                    return Some((
                        sol,
                        Verdict::EarlierConf,
                        fill(tw(W::ReachEarlierConf), &[&self.name(*t), &conf_text(*c)]),
                    ));
                }
            }
        }
        let sol = ik::nearest_to_seed(model, flange, joints).ok()??;
        let verdict = match history.last() {
            Some((_, prev)) if prev.cfx != sol.conf.cfx => Verdict::ConfChange,
            _ => Verdict::Ok,
        };
        Some((sol, verdict, String::new()))
    }

    /// Walk the moves from `start`. With `written` (the configurations
    /// the program writes) joint moves go to those, as the controller
    /// does; without, the walk chooses them.
    fn walk(
        &self,
        seq: &[(usize, usize)],
        start: [f64; 6],
        written: Option<&HashMap<TargetId, ConfData>>,
    ) -> (Vec<ReachRow>, HashMap<TargetId, ConfData>) {
        let mut rows = Vec::with_capacity(seq.len());
        let mut arrivals: HashMap<TargetId, ConfData> = HashMap::new();
        let mut history: Vec<(TargetId, ConfData)> = Vec::new();
        let mut joints = start;
        let mut stretch: Option<Stretch> = None;
        for &(p, k) in seq {
            let Some(path) = self.program.routine(p) else {
                continue;
            };
            let Some(row) = path.rows.get(k) else {
                continue;
            };
            let mut out = ReachRow {
                path: path.name.clone(),
                step: k + 1,
                kind: row.kind,
                target: row.target,
                target_name: self.name(row.target),
                verdict: Verdict::Ok,
                conf: None,
                suggestion: None,
                spin_deg: None,
                note: String::new(),
            };
            let Some(to) = self.station.target_world_pose(row.target) else {
                out.verdict = Verdict::Unreachable;
                out.note = tw(W::ReachTargetGone).to_owned();
                rows.push(out);
                continue;
            };
            let flange = self.flange(to);
            match row.kind {
                MoveKind::Joint => {
                    let before = joints;
                    match self.joint_solution(row.target, &flange, &joints, &history, written) {
                        Some((sol, verdict, note)) => {
                            out.verdict = verdict;
                            out.conf = Some(sol.conf);
                            out.note = note;
                            if verdict == Verdict::Suggest {
                                // The pinned one does not reach: the
                                // nearest does.
                                out.suggestion = Some(Suggestion {
                                    target: row.target,
                                    target_name: out.target_name.clone(),
                                    conf: sol.conf,
                                    others: Vec::new(),
                                });
                            } else if verdict == Verdict::ConfChange
                                && let Some((_, prev)) = history.last()
                            {
                                out.note = fill(
                                    tw(W::ReachConfChange),
                                    &[&conf_text(*prev), &conf_text(sol.conf)],
                                );
                            }
                            joints = sol.joints;
                            arrivals.entry(row.target).or_insert(sol.conf);
                            history.push((row.target, sol.conf));
                            stretch = Some(Stretch {
                                start: row.target,
                                before,
                                moves: Vec::new(),
                            });
                        }
                        None => {
                            out.verdict = Verdict::Unreachable;
                            out.spin_deg = self.spin_that_reaches(to, &joints);
                            out.note = match out.spin_deg {
                                Some(d) => fill(tw(W::ReachSpin), &[&format!("{d:+.0}")]),
                                None => tw(W::ReachNowhere).to_owned(),
                            };
                        }
                    }
                }
                MoveKind::Linear | MoveKind::Circular { .. } => {
                    let via = match row.kind {
                        MoveKind::Circular { via } => self.station.target_world_pose(via),
                        _ => None,
                    };
                    if let Some(s) = stretch.as_mut() {
                        s.moves.push((row.target, row.kind));
                    }
                    let start_axes = joints;
                    match self.follow(&joints, via, to) {
                        Ok(j) => {
                            let conf = ik::conf_data(&self.robot.model, &j);
                            out.conf = conf;
                            joints = j;
                            if let Some(c) = conf {
                                // The controller checks a linear move's
                                // arrival against the written configuration.
                                let wrote = self
                                    .pin(row.target)
                                    .or_else(|| written.and_then(|w| w.get(&row.target).copied()));
                                if let Some(w) = wrote
                                    && !confl_allows(&self.robot.model, &flange, &start_axes, w)
                                {
                                    out.verdict = Verdict::Suggest;
                                    out.note = fill(
                                        tw(W::ReachArrivesOther),
                                        &[&conf_text(c), &conf_text(w)],
                                    );
                                    out.suggestion = Some(Suggestion {
                                        target: row.target,
                                        target_name: out.target_name.clone(),
                                        conf: c,
                                        others: Vec::new(),
                                    });
                                }
                                arrivals.entry(row.target).or_insert(c);
                                history.push((row.target, c));
                            }
                        }
                        Err(why) => {
                            let (u, what) = match why {
                                Break::OutOfReach(u) => (u, tw(W::ReachLeaves)),
                                Break::Jump(u) => (u, tw(W::ReachJumps)),
                                Break::Cfx(u) => (u, tw(W::ReachCfx)),
                            };
                            let pct = format!("{:.0}", u * 100.0);
                            // Another configuration where the stretch starts.
                            let options = stretch
                                .as_ref()
                                .map(|s| self.stretch_confs(s))
                                .unwrap_or_default();
                            match (stretch.as_ref(), options.first()) {
                                (Some(s), Some((conf, _))) => {
                                    out.verdict = Verdict::Suggest;
                                    let start = self.name(s.start);
                                    out.note = fill(
                                        tw(W::ReachSuggestStart),
                                        &[&what, &pct, &start, &conf_text(*conf)],
                                    );
                                    out.suggestion = Some(Suggestion {
                                        target: s.start,
                                        target_name: start,
                                        conf: *conf,
                                        others: options.iter().skip(1).map(|(c, _)| *c).collect(),
                                    });
                                }
                                _ => {
                                    out.verdict = Verdict::Unreachable;
                                    out.spin_deg = self.spin_that_reaches(to, &joints);
                                    out.note = match (stretch.is_some(), out.spin_deg) {
                                        (_, Some(d))
                                            if ik::nearest_to_seed(
                                                &self.robot.model,
                                                &flange,
                                                &joints,
                                            )
                                            .ok()
                                            .flatten()
                                            .is_none() =>
                                        {
                                            fill(
                                                tw(W::ReachBreaksSpin),
                                                &[&what, &pct, &format!("{d:+.0}")],
                                            )
                                        }
                                        (true, _) => fill(tw(W::ReachBreaksNoConf), &[&what, &pct]),
                                        (false, _) => {
                                            fill(tw(W::ReachBreaksAddJoint), &[&what, &pct])
                                        }
                                    };
                                }
                            }
                            // Go on from the target as if reached, so the
                            // rest of the program is still checked.
                            if let Ok(Some(sol)) =
                                ik::nearest_to_seed(&self.robot.model, &flange, &joints)
                            {
                                joints = sol.joints;
                                out.conf = Some(sol.conf);
                                arrivals.entry(row.target).or_insert(sol.conf);
                                history.push((row.target, sol.conf));
                            }
                        }
                    }
                }
            }
            rows.push(out);
        }
        (rows, arrivals)
    }
}

fn ctx<'a>(station: &'a Station, robot: &'a RobotInstance, program: &'a Program) -> Ctx<'a> {
    Ctx {
        station,
        robot,
        program,
        base: station.world_pose(robot.base).unwrap_or(Pose::IDENTITY),
    }
}

/// The configuration each target is written with: the one pinned on it,
/// else the one the robot arrives in when the program is walked from the
/// home position (`main`'s paths first, then the paths `main` does not
/// call). Targets the walk does not reach are left out.
#[must_use]
pub fn written_confs(
    station: &Station,
    robot: &RobotInstance,
    program: &Program,
) -> HashMap<TargetId, ConfData> {
    let c = ctx(station, robot, program);
    let mut seq = sequence(program, None);
    for i in 0..program.paths.len() {
        if !program.in_main(i) {
            seq.extend(sequence(program, Some(i)));
        }
    }
    let (_, mut confs) = c.walk(&seq, [0.0; 6], None);
    for (t, conf) in &program.confs {
        confs.insert(*t, *conf);
    }
    confs
}

/// Check `main` (or one path) the way the simulation runs it: from the
/// robot's axes now, joint moves to the configurations the program writes.
///
/// # Errors
/// A sentence when the station has no robot.
pub fn check_station(state: &AppState, entry: Option<usize>) -> Result<ReachReport, String> {
    let robot = state
        .robot
        .as_ref()
        .ok_or_else(|| tw(W::NoRobotToTeach).to_owned())?;
    let written = written_confs(&state.station, robot, &state.program);
    let c = ctx(&state.station, robot, &state.program);
    let seq = sequence(&state.program, entry);
    let (rows, _) = c.walk(&seq, robot.joints, Some(&written));
    Ok(ReachReport {
        entry: entry
            .and_then(|i| state.program.paths.get(i))
            .map_or_else(|| "main".to_owned(), |p| p.name.clone()),
        rows,
    })
}

impl AppState {
    /// The robot's axes standing at a station target in a configuration
    /// (the solution with that configuration nearest the current axes), for
    /// the preview robot. `None`: no robot, no target, or the model cannot
    /// stand there that way.
    #[must_use]
    pub fn station_conf_joints(&self, target: TargetId, conf: ConfData) -> Option<[f64; 6]> {
        let robot = self.robot.as_ref()?;
        let base = self.station.world_pose(robot.base)?;
        let tcp = self.station.target_world_pose(target)?;
        let flange = base.inverse().compose(robot.flange_for_target(tcp));
        match ik::solve_with_conf(&robot.model, &flange, &robot.joints, conf).ok()? {
            Some((sol, ConfMatch::Exact)) => Some(sol.joints),
            _ => None,
        }
    }

    /// Give targets the suggested configurations (pinned: the program
    /// writes them, the simulation goes to them). One undo step. Returns
    /// how many targets changed.
    pub fn apply_conf_suggestions(&mut self, list: &[Suggestion]) -> usize {
        let before = self.program.clone();
        let mut n = 0;
        for s in list {
            if self.station.target_world_pose(s.target).is_none() {
                continue;
            }
            if self.program.confs.insert(s.target, s.conf) != Some(s.conf) {
                n += 1;
            }
        }
        if n > 0 {
            let names: Vec<&str> = list.iter().map(|s| s.target_name.as_str()).collect();
            self.record_program(before, fill(tw(W::JournalConfs), &[&names.join(", ")]));
        }
        n
    }

    /// Let a target's configuration be chosen by the walk again.
    pub fn unpin_conf(&mut self, target: TargetId) -> bool {
        let before = self.program.clone();
        if self.program.confs.remove(&target).is_none() {
            return false;
        }
        self.record_program(before, tw(W::JournalUnpin).to_owned());
        true
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::program::{self, ProgramPath, ProgramRow};
    use glam::{DQuat, DVec3};

    fn row(target: TargetId, kind: MoveKind) -> ProgramRow {
        ProgramRow::new(target, kind, "v200", "fine")
    }

    #[test]
    fn the_demo_program_is_reached_as_planned_and_written_so() {
        let state = AppState::demo();
        let report = check_station(&state, None).unwrap();
        assert_eq!(report.rows.len(), 3);
        assert!(report.is_clean(), "{report:#?}");
        // The configurations written are the ones the robot arrives in.
        let robot = state.robot.as_ref().unwrap();
        let written = written_confs(&state.station, robot, &state.program);
        for r in &report.rows {
            assert_eq!(written.get(&r.target).copied(), r.conf, "{}", r.target_name);
        }
        let src = program::generate_source(&state.station, Some(robot), &state.program).unwrap();
        let t20 = written[&state.target_by_name("Target_20").unwrap()];
        assert!(
            src.contains(&format!(
                "CONST robtarget Target_20 := [[250, 150, 0], [0, 1, 0, 0], [{}, {}, {}, {}],",
                t20.cf1, t20.cf4, t20.cf6, t20.cfx
            )),
            "{src}"
        );
    }

    #[test]
    fn a_target_out_of_reach_is_named_with_a_tool_turn_or_none() {
        let mut state = AppState::demo();
        // Far behind and above the robot: nothing reaches it.
        let far = state.station.add_target(
            "Far_away",
            Pose::from_translation(DVec3::new(-6000.0, 0.0, 6000.0)),
            None,
        );
        state.program.paths[0].rows.push(row(far, MoveKind::Joint));
        let report = check_station(&state, None).unwrap();
        let last = report.rows.last().unwrap();
        assert_eq!(last.verdict, Verdict::Unreachable);
        assert_eq!(last.spin_deg, None);
        assert!(!report.is_clean());
        assert!(
            report.summary().contains("1 out of reach"),
            "{}",
            report.summary()
        );
    }

    #[test]
    fn a_pinned_configuration_is_written_and_a_wrong_one_is_corrected() {
        let mut state = AppState::demo();
        let t10 = state.target_by_name("Target_10").unwrap();
        let robot = state.robot.as_ref().unwrap();
        let reached = written_confs(&state.station, robot, &state.program)[&t10];
        // A configuration no solution has at Target_10 (arm turned back).
        let wrong = ConfData {
            cfx: (reached.cfx + 4) % 8,
            ..reached
        };
        state.program.confs.insert(t10, wrong);
        let report = check_station(&state, None).unwrap();
        let first = &report.rows[0];
        if first.verdict == Verdict::Suggest {
            let s = first.suggestion.clone().unwrap();
            assert_eq!(s.target, t10);
            assert_eq!(state.apply_conf_suggestions(&[s]), 1);
            assert!(check_station(&state, None).unwrap().rows[0].verdict != Verdict::Suggest);
            // One undo step puts the pin back.
            state.undo().unwrap();
            assert_eq!(state.program.confs.get(&t10), Some(&wrong));
        } else {
            // The model can stand there in it after all: then it is used.
            assert_eq!(first.conf, Some(wrong));
        }
        // Pinned confs are what the RAPID says.
        state.program.confs.insert(t10, reached);
        let robot = state.robot.as_ref().unwrap();
        let src = program::generate_source(&state.station, Some(robot), &state.program).unwrap();
        assert!(src.contains(&format!(
            "[{}, {}, {}, {}]",
            reached.cf1, reached.cf4, reached.cf6, reached.cfx
        )));
    }

    #[test]
    fn a_linear_move_that_cannot_be_followed_gets_a_start_configuration_or_a_reason() {
        let mut state = AppState::demo();
        // A MoveJ to a point in front of the robot, then a MoveL through
        // the axis-1 line (behind the base) — the arm must turn over.
        let tool_down = DQuat::from_rotation_x(std::f64::consts::PI);
        let a = state.station.add_target(
            "Front",
            Pose {
                translation: DVec3::new(1200.0, 0.0, 1200.0),
                rotation: tool_down,
            },
            None,
        );
        let b = state.station.add_target(
            "Behind",
            Pose {
                translation: DVec3::new(-1200.0, 0.0, 1200.0),
                rotation: tool_down,
            },
            None,
        );
        let mut p = ProgramPath::new("Over");
        p.rows = vec![row(a, MoveKind::Joint), row(b, MoveKind::Linear)];
        state.program.paths = vec![p];
        let report = check_station(&state, None).unwrap();
        assert_eq!(report.rows.len(), 2);
        let moved = &report.rows[1];
        assert_ne!(moved.verdict, Verdict::Ok, "{moved:#?}");
        assert!(!moved.note.is_empty());
        if let Some(s) = &moved.suggestion {
            // The suggestion is for where the stretch starts, and applying
            // it makes the move followable.
            assert_eq!(s.target, a);
            state.apply_conf_suggestions(std::slice::from_ref(s));
            let again = check_station(&state, None).unwrap();
            assert_eq!(again.rows[1].verdict, Verdict::Ok, "{again:#?}");
        }
    }

    #[test]
    fn a_line_past_the_axis_1_limit_gets_the_other_arm_configuration_suggested() {
        let mut state = AppState::demo();
        // Two points behind the robot, at ±170° about axis 1, joined by a
        // MoveL. Facing them (axis 1 at 170°), the line needs axis 1 past
        // its 180° limit; bent back over itself (axis 1 near 0°) the robot
        // follows it.
        let tool_down = DQuat::from_rotation_x(std::f64::consts::PI);
        let at = |deg: f64| {
            let r = deg.to_radians();
            Pose {
                translation: DVec3::new(1000.0 * r.cos(), 1000.0 * r.sin(), 1600.0),
                rotation: tool_down,
            }
        };
        let s = state.station.add_target("Behind_left", at(170.0), None);
        let e = state.station.add_target("Behind_right", at(-170.0), None);
        let mut p = ProgramPath::new("Behind");
        p.rows = vec![row(s, MoveKind::Joint), row(e, MoveKind::Linear)];
        state.program.paths = vec![p];
        // Start facing them: give Behind_left the configuration with axis 1
        // at about 170°.
        let robot = state.robot.as_ref().unwrap();
        let flange = robot.flange_for_target(at(170.0));
        let facing = ik::solve_flange(&robot.model, &flange)
            .unwrap()
            .solutions
            .into_iter()
            .find(|s| s.joints[0] > 2.5)
            .expect("the robot can face the point");
        state.program.confs.insert(s, facing.conf);
        let report = check_station(&state, None).unwrap();
        let line = &report.rows[1];
        assert_eq!(line.verdict, Verdict::Suggest, "{report:#?}");
        let suggestion = line.suggestion.clone().unwrap();
        assert_eq!(suggestion.target, s);
        assert_ne!(suggestion.conf.cfx, facing.conf.cfx, "{suggestion:?}");
        assert!(line.note.contains("Behind_left"), "{}", line.note);
        // Applied, the line is followed, and the program runs it.
        assert_eq!(
            state.apply_conf_suggestions(std::slice::from_ref(&suggestion)),
            1
        );
        let again = check_station(&state, None).unwrap();
        assert!(again.is_clean(), "{again:#?}");
        let robot = state.robot.as_ref().unwrap();
        let src = program::generate_source(&state.station, Some(robot), &state.program).unwrap();
        let c = suggestion.conf;
        assert!(
            src.contains(&format!("[{}, {}, {}, {}]", c.cf1, c.cf4, c.cf6, c.cfx)),
            "{src}"
        );
        let sim = program::simulate(&state.station, robot, &state.program).unwrap();
        assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
    }

    #[test]
    fn a_main_as_written_is_walked_in_its_own_order() {
        use crate::program::{MainDef, PathStep};
        let mut state = AppState::demo();
        let [t10, t20, t30, t40] = ["Target_10", "Target_20", "Target_30", "Target_40"]
            .map(|name| state.target_by_name(name).unwrap());
        // A second path, and a third nothing calls.
        let mut second = ProgramPath::new("Second");
        second.rows = vec![row(t20, MoveKind::Joint)];
        let mut third = ProgramPath::new("Third");
        third.rows = vec![row(t40, MoveKind::Joint)];
        state.program.paths.extend([second, third]);
        let walked = |state: &AppState| -> Vec<(String, usize)> {
            check_station(state, None)
                .unwrap()
                .rows
                .into_iter()
                .map(|r| (r.path, r.step))
                .collect()
        };
        let steps = |list: &[(&str, usize)]| -> Vec<(String, usize)> {
            list.iter().map(|(p, k)| ((*p).to_owned(), *k)).collect()
        };
        // A generated main: the paths marked for it, in program order.
        state.program.paths[2].in_main = false;
        assert_eq!(
            walked(&state),
            steps(&[
                ("Path_10", 1),
                ("Path_10", 2),
                ("Path_10", 3),
                ("Second", 1)
            ])
        );
        // A main as written: its own move, then what it calls where it
        // calls it (a path twice, the first path last), whatever the marks
        // say; statements between them move nothing.
        let mut main = ProgramPath::main();
        main.set_steps(vec![
            PathStep::Instr("Set doStart;".to_owned()),
            PathStep::Move(row(t10, MoveKind::Joint)),
            PathStep::Call("second".to_owned()),
            PathStep::Instr("WaitTime 0.2;".to_owned()),
            PathStep::Call("Path_10".to_owned()),
            PathStep::Call("Second".to_owned()),
        ]);
        state.program.main = MainDef::Explicit(Box::new(main));
        assert_eq!(
            walked(&state),
            steps(&[
                ("main", 1),
                ("Second", 1),
                ("Path_10", 1),
                ("Path_10", 2),
                ("Path_10", 3),
                ("Second", 1),
            ])
        );
        // The configurations written are this walk's, followed by the path
        // main does not call: every target a move goes to has one (a circle
        // point is passed, not arrived at), and the program is written and
        // runs.
        let robot = state.robot.as_ref().unwrap();
        let written = written_confs(&state.station, robot, &state.program);
        for id in [t10, t20, t40] {
            assert!(written.contains_key(&id), "{id:?}");
        }
        assert!(!written.contains_key(&t30));
        let report = check_station(&state, None).unwrap();
        assert!(report.is_clean(), "{report:#?}");
        let sim = program::simulate(&state.station, robot, &state.program).unwrap();
        assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
        // One path alone is walked as before.
        let one = check_station(&state, Some(2)).unwrap();
        assert_eq!((one.entry.as_str(), one.rows.len()), ("Third", 1));
        // Without a main nothing is walked from it.
        state.program.main = MainDef::Absent;
        assert!(walked(&state).is_empty());
    }
}
