//! What a change does, before it is made: a command is run on a copy of
//! the station ([`crate::state::AppState::scratch`]) and the copy is
//! compared with the station — targets, parts and work objects that move,
//! turn, appear or go; paths whose moves change; backup modules whose text
//! changes; parts displayed differently (hidden, another mode, opacity or
//! colour). The rows are what the user reads on the change card (and what
//! an AI client gets back); the new poses are drawn see-through.

use crate::state::AppState;
use glam::DVec3;
use station_model::scene::{DisplayMode, DisplayProps, ObjectKind, Pose, Rgba};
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
    /// How every object is displayed (the robot's links too), by name and
    /// id: names need not be unique, and every object is compared with
    /// itself.
    display: BTreeMap<(String, u64), Shown>,
    /// The collision settings: the pairs turned on or off over the
    /// defaults, and the clearance's bits.
    collision: (
        Vec<(kine::collide::BodyKey, kine::collide::BodyKey, bool)>,
        u64,
    ),
    /// The simulated I/O as the station file writes it (signals, timed
    /// inputs and reactions, start values, and a backup's automatic answer
    /// to the program's waits); `None` when nothing is set up.
    io: Option<crate::jsonio::Json>,
    /// The RobotWare the station's program is checked for.
    robotware: String,
    /// The station paths `main` calls, in order.
    main: Vec<String>,
    /// Each station path's calls and inline instructions, with where they
    /// stand among its moves.
    steps: BTreeMap<String, Vec<String>>,
    /// The configurations pinned to station targets (`[cf1, cf4, cf6,
    /// cfx]`), by target name: `reach.check apply=true` writes them and the
    /// station file keeps them. A backup's are in its module text.
    confs: BTreeMap<String, [i32; 4]>,
    /// Which text the station runs (`program.runs`).
    runs: crate::program::RunsFrom,
}

/// How an object is displayed, in a form that compares and hashes exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Shown {
    mode: DisplayMode,
    visible: bool,
    /// The opacity's bits.
    opacity: u32,
    /// The linear colour's bits (red, green, blue).
    color: [u32; 3],
}

impl Shown {
    fn of(d: &DisplayProps) -> Self {
        let Rgba([r, g, b, _]) = d.color;
        Self {
            mode: d.mode,
            visible: d.visible,
            opacity: d.opacity().to_bits(),
            color: [r.to_bits(), g.to_bits(), b.to_bits()],
        }
    }

    /// What is different from `before`, in a few words each.
    fn changes_from(&self, before: &Self) -> Vec<String> {
        let mut out = Vec::new();
        if self.visible != before.visible {
            out.push(if self.visible { "shown" } else { "hidden" }.to_owned());
        }
        if self.mode != before.mode {
            out.push(format!(
                "drawn {} (was {})",
                crate::archive::mode_name(self.mode),
                crate::archive::mode_name(before.mode)
            ));
        }
        if self.opacity != before.opacity {
            out.push(format!(
                "opacity {:.2} (was {:.2})",
                f32::from_bits(self.opacity),
                f32::from_bits(before.opacity)
            ));
        }
        if self.color != before.color {
            let hex = |c: [u32; 3]| crate::render::plan::hex_from_linear(c.map(f32::from_bits));
            out.push(format!(
                "colour #{} (was #{})",
                hex(self.color),
                hex(before.color)
            ));
        }
        out
    }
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
            collision: (
                s.collision.overrides.clone(),
                s.collision.clearance_mm.to_bits(),
            ),
            io: crate::io::to_json(s),
            robotware: s.program.robotware.clone(),
            runs: s.program.runs,
            ..Self::default()
        };
        for o in s.station.objects() {
            out.display
                .insert((o.name.clone(), o.id.0), Shown::of(&o.display));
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
                if let Some(c) = s.program.confs.get(&t.id) {
                    out.confs
                        .insert(t.name.clone(), [c.cf1, c.cf4, c.cf6, c.cfx]);
                }
            }
            for (i, p) in s.program.paths.iter().enumerate() {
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
                if s.program.in_main(i) {
                    out.main.push(p.name.clone());
                }
                let steps = p
                    .calls
                    .iter()
                    .map(|c| format!("call {} at {}", c.path, c.at))
                    .chain(
                        p.instructions
                            .iter()
                            .map(|i| format!("{} at {}", i.text, i.at)),
                    )
                    .collect();
                out.steps.insert(p.name.clone(), steps);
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
        self.display.hash(&mut h);
        self.collision.hash(&mut h);
        // Its numbers written in full (`{:?}` of an `f64` reads back as the
        // same value).
        format!("{:?}", self.io).hash(&mut h);
        self.robotware.hash(&mut h);
        self.main.hash(&mut h);
        self.steps.hash(&mut h);
        self.confs.hash(&mut h);
        self.runs.hash(&mut h);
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
        display_rows(&mut c, &self.display, &after.display);
        if self.collision.0 != after.collision.0 {
            c.rows.push(format!(
                "the collision matrix changes ({} pairs set by you, now {})",
                self.collision.0.len(),
                after.collision.0.len()
            ));
        }
        if self.collision.1 != after.collision.1 {
            c.rows.push(format!(
                "the collision clearance changes ({} mm, now {} mm)",
                f64::from_bits(self.collision.1),
                f64::from_bits(after.collision.1)
            ));
        }
        io_rows(&mut c, self.io.as_ref(), after.io.as_ref());
        if self.robotware != after.robotware {
            c.rows.push(format!(
                "the RobotWare the program is checked for changes ({}, now {})",
                self.robotware, after.robotware
            ));
        }
        if self.runs != after.runs {
            let what = |r: crate::program::RunsFrom| match r {
                crate::program::RunsFrom::Code => "its RAPID code as written",
                crate::program::RunsFrom::Paths => "the code its paths generate",
            };
            c.rows.push(format!(
                "the station runs {} (was {})",
                what(after.runs),
                what(self.runs)
            ));
        }
        if self.main != after.main {
            let list = |m: &[String]| {
                if m.is_empty() {
                    "nothing".to_owned()
                } else {
                    m.join(", ")
                }
            };
            c.rows.push(format!(
                "main calls {} (was {})",
                list(&after.main),
                list(&self.main)
            ));
        }
        for (name, steps) in &after.steps {
            if self.steps.get(name).is_some_and(|old| old != steps) {
                c.rows
                    .push(format!("path {name}: its calls or instructions change"));
            }
        }
        let conf = |c: Option<&[i32; 4]>| {
            c.map_or("none pinned".to_owned(), |c| {
                format!("[{}, {}, {}, {}]", c[0], c[1], c[2], c[3])
            })
        };
        let named: std::collections::BTreeSet<&String> =
            self.confs.keys().chain(after.confs.keys()).collect();
        for name in named {
            let (was, now) = (self.confs.get(name), after.confs.get(name));
            // A target that appears or goes is told by its pose.
            let both = self.targets.contains_key(name) && after.targets.contains_key(name);
            if was != now && both {
                c.rows.push(format!(
                    "target {name}: configuration {} (was {})",
                    conf(now),
                    conf(was)
                ));
            }
        }
        c
    }
}

/// How the simulated I/O changes: signals added, deleted or changed, the
/// timed inputs and reactions, the start values, the automatic answer.
fn io_rows(
    c: &mut Changes,
    before: Option<&crate::jsonio::Json>,
    after: Option<&crate::jsonio::Json>,
) {
    use crate::jsonio::Json;
    if before == after {
        return;
    }
    let part = |j: Option<&Json>, key: &str| j.and_then(|j| j.get(key)).cloned();
    let signals = |j: Option<&Json>| -> Vec<(String, Json)> {
        part(j, "signals")
            .and_then(|s| s.arr().map(<[Json]>::to_vec))
            .unwrap_or_default()
            .into_iter()
            .map(|s| {
                (
                    s.get("name").and_then(Json::str).unwrap_or("?").to_owned(),
                    s,
                )
            })
            .collect()
    };
    let rows_before = c.rows.len();
    let (was, now) = (signals(before), signals(after));
    for (name, s) in &now {
        match was.iter().find(|(n, _)| n == name) {
            None => c.rows.push(format!("new signal {name}")),
            Some((_, old)) if old != s => c.rows.push(format!("signal {name} changes")),
            Some(_) => {}
        }
    }
    for (name, _) in &was {
        if !now.iter().any(|(n, _)| n == name) {
            c.rows.push(format!("signal {name} deleted"));
        }
    }
    let count = |j: Option<&Json>| part(j, "rules").and_then(|r| r.arr().map(<[Json]>::len));
    if part(before, "rules") != part(after, "rules") {
        c.rows.push(format!(
            "the timed inputs and reactions change ({} rules, now {})",
            count(before).unwrap_or(0),
            count(after).unwrap_or(0)
        ));
    }
    if part(before, "initial") != part(after, "initial") {
        c.rows.push("the signals' start values change".to_owned());
    }
    let answer = |j: Option<&Json>| match part(j, "answer") {
        Some(Json::Num(s)) => format!("{s} s"),
        Some(Json::Str(s)) => s,
        _ => "the default".to_owned(),
    };
    if part(before, "answer") != part(after, "answer") {
        c.rows.push(format!(
            "the automatic answer to the program's waits changes ({}, now {})",
            answer(before),
            answer(after)
        ));
    }
    if c.rows.len() == rows_before {
        c.rows.push("the simulated I/O changes".to_owned());
    }
}

/// How objects are displayed differently, grouped by the same change (a
/// part hidden, drawn in another mode, another opacity or colour). Objects
/// that appear or go are told by their poses, not here. Every object is
/// compared with itself (name and id), so of two with one name each is
/// seen.
fn display_rows(
    c: &mut Changes,
    before: &BTreeMap<(String, u64), Shown>,
    after: &BTreeMap<(String, u64), Shown>,
) {
    let mut groups: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for (key, now) in after {
        if let Some(was) = before.get(key) {
            let what = now.changes_from(was);
            if !what.is_empty() {
                groups.entry(what.join(", ")).or_default().push(&key.0);
            }
        }
    }
    for (what, names) in groups.iter().take(MAX_ROWS) {
        match names.as_slice() {
            [one] => c.rows.push(format!("{one}: {what}")),
            many => {
                let shown = if many.len() > 8 {
                    format!("{} …", many[..8].join(", "))
                } else {
                    many.join(", ")
                };
                c.rows.push(format!("{} parts {what}: {shown}", many.len()));
            }
        }
    }
    if groups.len() > MAX_ROWS {
        c.rows.push(format!(
            "… {} more display changes",
            groups.len() - MAX_ROWS
        ));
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
        let mut copy = app.trial_copy();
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

    #[test]
    fn display_changes_on_a_copy_are_seen() {
        // A change to how a part is displayed is a change like any other:
        // an AI client's `display.set` in Plan or Ask mode must show on
        // the change card, not run as if nothing changed.
        let app = crate::hook::AppAutomation::new(AppState::demo());
        let before = Snapshot::take(&app.state);
        let mut copy = app.trial_copy();
        let on_copy = |copy: &mut crate::hook::AppAutomation, line: &str| {
            let mut ctx = Ctx {
                app: copy,
                settings: None,
            };
            run(&mut ctx, &Call::parse(line).unwrap()).unwrap();
        };
        for line in [
            "display.set objects=Plate,Table mode=wireframe opacity=0.5",
            "object.hide objects=IRB4600_link3",
        ] {
            on_copy(&mut copy, line);
        }
        let after = Snapshot::take(&copy.state);
        let c = before.diff(&after);
        assert_eq!(
            c.rows,
            [
                "2 parts drawn wireframe (was shaded), opacity 0.50 (was 1.00): Plate, Table",
                "IRB4600_link3: hidden",
            ]
        );
        assert!(c.poses.is_empty(), "nothing moves");
        assert_ne!(before.fingerprint(), after.fingerprint());
        // A colour, read back as it is typed.
        on_copy(&mut copy, "display.set objects=Plate color=ff8800");
        let recoloured = Snapshot::take(&copy.state);
        let rows = after.diff(&recoloured).rows;
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(
            rows[0].starts_with("Plate: colour #ff8800 (was #"),
            "{rows:?}"
        );
        // The global mode is a setting of the view: not a change of the
        // station.
        on_copy(&mut copy, "display.global mode=points");
        assert!(recoloured.diff(&Snapshot::take(&copy.state)).is_empty());
        // The station itself was not touched.
        assert_eq!(before, Snapshot::take(&app.state));
    }

    #[test]
    fn a_display_change_to_one_of_two_parts_with_one_name_is_seen() {
        // Names need not be unique (an imported part is named after its
        // file). Whichever of the two changes, the change is seen: a change
        // the snapshot misses would run unasked.
        let mut state = AppState::demo();
        let first = state.object_by_name("Plate").unwrap();
        let second = state
            .station
            .add_object("Plate", ObjectKind::Part, Pose::IDENTITY, None)
            .unwrap();
        for hidden in [first, second] {
            let mut app = crate::hook::AppAutomation::new(state.scratch());
            app.state.selected = Some(hidden);
            let before = Snapshot::take(&app.state);
            let mut copy = app.trial_copy();
            let mut ctx = Ctx {
                app: &mut copy,
                settings: None,
            };
            run(&mut ctx, &Call::parse("object.hide objects=@sel").unwrap()).unwrap();
            let after = Snapshot::take(&copy.state);
            assert_eq!(before.diff(&after).rows, ["Plate: hidden"], "{hidden:?}");
            assert_ne!(before.fingerprint(), after.fingerprint(), "{hidden:?}");
        }
        // Both at once: one row for the two.
        let app = crate::hook::AppAutomation::new(state.scratch());
        let before = Snapshot::take(&app.state);
        let mut copy = app.trial_copy();
        let mut ctx = Ctx {
            app: &mut copy,
            settings: None,
        };
        run(&mut ctx, &Call::parse("object.hide objects=Plate").unwrap()).unwrap();
        assert_eq!(
            before.diff(&Snapshot::take(&copy.state)).rows,
            ["2 parts hidden: Plate, Plate"]
        );
    }
}
