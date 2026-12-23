//! What a change does, before it is made: a command is run on a copy of
//! the station ([`crate::state::AppState::scratch`]) and the copy is
//! compared with the station — targets, parts and work objects that move,
//! turn, appear or go; paths whose moves change; backup modules whose text
//! changes. The rows are what the user reads on the change card (and what
//! an AI client gets back); the new poses are drawn see-through.

use crate::state::AppState;
use glam::DVec3;
use station_model::scene::{ObjectKind, Pose};
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};

/// Positions closer than this are the same (mm).
const SAME_MM: f64 = 1e-6;
/// Turns smaller than this are none (rad).
const SAME_RAD: f64 = 1e-7;
/// Most rows of one kind listed one by one.
const MAX_ROWS: usize = 24;

/// The station as far as a change is concerned.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    targets: BTreeMap<String, Pose>,
    objects: BTreeMap<String, Pose>,
    frames: BTreeMap<String, Pose>,
    paths: BTreeMap<String, Vec<String>>,
    modules: BTreeMap<String, (usize, u64)>,
    joints: [f64; 6],
}

fn hash_text(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

impl Snapshot {
    /// The station (or opened backup) now.
    #[must_use]
    pub fn take(s: &AppState) -> Self {
        let mut out = Self {
            joints: s.robot.as_ref().map_or([0.0; 6], |r| r.joints),
            ..Self::default()
        };
        for o in s.station.objects() {
            if matches!(
                o.kind,
                ObjectKind::Part
                    | ObjectKind::Fixture
                    | ObjectKind::Obstacle
                    | ObjectKind::WorkObject
            ) && let Some(p) = s.station.world_pose(o.id)
            {
                out.objects.insert(o.name.clone(), p);
            }
        }
        if let Some(cell) = &s.cell {
            for t in &cell.build.targets {
                out.targets
                    .insert(t.name.clone(), t.world.unwrap_or(Pose::IDENTITY));
            }
            for f in &cell.build.frames {
                out.frames.insert(f.name.clone(), f.world);
            }
            for r in &cell.build.routines {
                let moves = cell
                    .build
                    .moves
                    .get(r.moves.clone())
                    .unwrap_or(&[])
                    .iter()
                    .map(|m| format!("{:?} {} {} {}", m.kind, m.target_label, m.speed, m.zone))
                    .collect();
                out.paths.insert(r.name.clone(), moves);
            }
            for m in &cell.modules {
                out.modules.insert(
                    m.file_name.clone(),
                    (m.text.lines().count(), hash_text(&m.text)),
                );
            }
        } else {
            for t in s.station.targets() {
                if let Some(p) = s.station.target_world_pose(t.id) {
                    out.targets.insert(t.name.clone(), p);
                }
            }
            for p in &s.program.paths {
                let moves = p
                    .rows
                    .iter()
                    .map(|r| {
                        let t = s
                            .station
                            .targets()
                            .iter()
                            .find(|x| x.id == r.target)
                            .map_or("?", |t| t.name.as_str());
                        format!("{:?} {t} {} {}", r.kind, r.speed, r.zone)
                    })
                    .collect();
                out.paths.insert(p.name.clone(), moves);
            }
            if let Some(code) = &s.rapid {
                out.modules.insert(
                    "RAPID".to_owned(),
                    (code.text.lines().count(), hash_text(&code.text)),
                );
            }
        }
        out
    }

    /// A number that is the same exactly when the snapshots are (a preview
    /// is applied only to the station it was made on).
    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let pose = |h: &mut std::collections::hash_map::DefaultHasher, p: &Pose| {
            for v in [
                p.translation.x,
                p.translation.y,
                p.translation.z,
                p.rotation.x,
                p.rotation.y,
                p.rotation.z,
                p.rotation.w,
            ] {
                v.to_bits().hash(h);
            }
        };
        for (k, p) in self.targets.iter().chain(&self.objects).chain(&self.frames) {
            k.hash(&mut h);
            pose(&mut h, p);
        }
        self.paths.hash(&mut h);
        self.modules.hash(&mut h);
        for j in self.joints {
            j.to_bits().hash(&mut h);
        }
        h.finish()
    }

    /// What changed from this snapshot to `after`.
    #[must_use]
    pub fn diff(&self, after: &Self) -> Changes {
        let mut c = Changes::default();
        poses(&mut c, "target", &self.targets, &after.targets);
        poses(&mut c, "part or work object", &self.objects, &after.objects);
        poses(&mut c, "work object", &self.frames, &after.frames);
        for (name, moves) in &after.paths {
            match self.paths.get(name) {
                None => c
                    .rows
                    .push(format!("new path {name} ({} moves)", moves.len())),
                Some(old) if old != moves => {
                    let first = old
                        .iter()
                        .zip(moves)
                        .position(|(a, b)| a != b)
                        .unwrap_or(old.len().min(moves.len()));
                    c.rows.push(format!(
                        "path {name}: {} moves, now {}, changed from move {}",
                        old.len(),
                        moves.len(),
                        first + 1
                    ));
                }
                Some(_) => {}
            }
        }
        for name in self.paths.keys().filter(|k| !after.paths.contains_key(*k)) {
            c.rows.push(format!("path {name} deleted"));
        }
        for (name, (lines, h)) in &after.modules {
            match self.modules.get(name) {
                None => c.rows.push(format!("new module {name} ({lines} lines)")),
                Some((old_lines, oh)) if oh != h => c.rows.push(format!(
                    "module {name} changes ({old_lines} lines, now {lines})"
                )),
                Some(_) => {}
            }
        }
        if self
            .joints
            .iter()
            .zip(after.joints)
            .any(|(a, b)| (a - b).abs() > SAME_RAD)
        {
            c.rows.push("the robot moves".to_owned());
        }
        c
    }
}

/// What a change does.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Changes {
    /// One line each.
    pub rows: Vec<String>,
    /// Where moved or new things end up (drawn see-through).
    pub poses: Vec<Pose>,
}

impl Changes {
    /// Nothing changes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// One sentence: the first rows.
    #[must_use]
    pub fn summary(&self) -> String {
        match self.rows.len() {
            0 => "nothing changes".to_owned(),
            1..=3 => self.rows.join("; "),
            n => format!("{}; … and {} more", self.rows[..3].join("; "), n - 3),
        }
    }
}

fn p3(v: DVec3) -> String {
    format!("({:.1}, {:.1}, {:.1})", v.x, v.y, v.z)
}

/// An offset in tenths of a millimetre and a turn in tenths of a degree.
type Offset = (i64, i64, i64, i64);

/// Moves of named poses, grouped by the same offset and turn.
fn poses(
    c: &mut Changes,
    what: &str,
    before: &BTreeMap<String, Pose>,
    after: &BTreeMap<String, Pose>,
) {
    // (offset rounded to 0.1 mm, turn rounded to 0.1°) → names
    let mut groups: BTreeMap<Offset, Vec<(&str, Pose)>> = BTreeMap::new();
    let mut new = Vec::new();
    for (name, p) in after {
        match before.get(name) {
            None => new.push((name.as_str(), *p)),
            Some(old) => {
                let d = p.translation - old.translation;
                let turn = old.rotation.angle_between(p.rotation);
                if d.length() > SAME_MM || turn > SAME_RAD {
                    let key = (
                        (d.x * 10.0).round() as i64,
                        (d.y * 10.0).round() as i64,
                        (d.z * 10.0).round() as i64,
                        (turn.to_degrees() * 10.0).round() as i64,
                    );
                    groups.entry(key).or_default().push((name.as_str(), *p));
                }
            }
        }
    }
    for (name, p) in new.iter().take(MAX_ROWS) {
        c.rows
            .push(format!("new {what} {name} at {}", p3(p.translation)));
        c.poses.push(*p);
    }
    if new.len() > MAX_ROWS {
        c.rows.push(format!("… {} more new", new.len() - MAX_ROWS));
    }
    for ((dx, dy, dz, deg), items) in &groups {
        let d = DVec3::new(*dx as f64, *dy as f64, *dz as f64) / 10.0;
        let how = match (d.length() > 0.05, *deg != 0) {
            (true, true) => format!("move by {} mm and turn {:.1}°", p3(d), *deg as f64 / 10.0),
            (true, false) => format!("move by {} mm", p3(d)),
            (false, true) => format!("turn {:.1}°", *deg as f64 / 10.0),
            (false, false) => "move slightly".to_owned(),
        };
        let names: Vec<&str> = items.iter().map(|(n, _)| *n).collect();
        if items.len() == 1 {
            c.rows.push(format!(
                "{what} {} {how}, to {}",
                names[0],
                p3(items[0].1.translation)
            ));
        } else {
            let shown = if names.len() > 8 {
                format!("{} …", names[..8].join(", "))
            } else {
                names.join(", ")
            };
            c.rows
                .push(format!("{} {what}s {how}: {shown}", items.len()));
        }
        c.poses.extend(items.iter().map(|(_, p)| *p));
    }
    for name in before.keys().filter(|k| !after.contains_key(*k)) {
        c.rows.push(format!("{what} {name} deleted"));
    }
}

/// A change tried on a copy, waiting for `apply` (when the client cannot
/// ask the user itself and there is no window to ask in).
#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    /// `p1`, `p2` …
    pub id: String,
    /// The command.
    pub call: crate::api::Call,
    /// The station it was tried on ([`Snapshot::fingerprint`]).
    pub fingerprint: u64,
    /// What it does.
    pub rows: Vec<String>,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::api::{Call, Ctx, run};

    #[test]
    fn a_move_on_a_copy_is_seen_and_the_station_stays() {
        let app = crate::hook::AppAutomation::new(AppState::demo());
        let before = Snapshot::take(&app.state);
        let mut copy = crate::hook::AppAutomation::new(app.state.scratch());
        let mut ctx = Ctx {
            app: &mut copy,
            settings: None,
        };
        run(
            &mut ctx,
            &Call::parse("move paths=Path_10 d=0,0,50").unwrap(),
        )
        .unwrap();
        let after = Snapshot::take(&copy.state);
        let c = before.diff(&after);
        assert_eq!(c.rows.len(), 1, "{:?}", c.rows);
        assert!(
            c.rows[0].contains("targets move by (0.0, 0.0, 50.0) mm"),
            "{:?}",
            c.rows
        );
        // Path_10's four targets (one is its circle's middle point).
        assert_eq!(c.poses.len(), 4);
        assert_ne!(before.fingerprint(), after.fingerprint());
        assert_eq!(
            before.fingerprint(),
            Snapshot::take(&app.state).fingerprint()
        );
        assert!(before.diff(&before).is_empty());
    }
}
