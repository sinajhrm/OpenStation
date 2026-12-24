//! M3 acceptance at the core level: the scripted interference scene
//! reports the expected collision pairs and their contact times.
//!
//! The acceptance line is "Scripted interference scene reports the
//! expected collision pair and contact time"
//! (`docs/milestones/m3-kinematics.md`). The scene
//! (`docs/plan/m3-collision.md`, "Scripted interference scene"): the
//! IRB 4600-40/2.55 with one box per link and a box tool, turning about
//! axis 1 at 0.5 rad/s for two seconds into a wall 200 mm thick whose
//! near face is the plane y = 1000.
//!
//! Only the public interface of [`kine::collide`] is used. The expected
//! times come from this file's own oracle, which shares nothing with the
//! code under test: a turn about Z keeps every corner's radius `r` and
//! adds the turn to its angle `phi`, so a corner reaches the height `y`
//! after a turn of `asin(y / r) - phi`. A box first meets the wall's near
//! face with the first of its corners to reach y = 1000, and is out of
//! the wall when the last of its corners has passed y = 1200. Angles go
//! through `atan2`. The oracle checks the conditions it rests on (see
//! [`Oracle::of`]), so it cannot go wrong silently.
//!
//! Run: `cargo test -p kine --test collide_scene`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::f64::consts::FRAC_PI_2;
use std::sync::Arc;

use glam::{DVec3, Vec3};
use kine::collide::{
    BodyKey, Chunk, CollisionScene, ConvexPolytope, Event, MovingBody, Sample, StaticBody,
    SweepOptions, SweepReport, TriMesh, chunk_ranges, merge_chunks,
};
use kine::model::RobotModel;
use station_model::mesh::Mesh;
use station_model::scene::Pose;

/// Axis 1 turns at this rate (rad/s), from 0.
const RATE: f64 = 0.5;
/// The run lasts this long (s): axis 1 ends at 1 rad.
const T_END: f64 = 2.0;
/// The wall: x 0..3000, y 1000..1200, z 0..2500.
const WALL_MIN: [f32; 3] = [0.0, 1000.0, 0.0];
const WALL_MAX: [f32; 3] = [3000.0, 1200.0, 2500.0];
const WALL: BodyKey = BodyKey::Object(1);

/// The eight corners of a box.
fn corners(min: [f64; 3], max: [f64; 3]) -> Vec<DVec3> {
    (0..8)
        .map(|i| {
            DVec3::new(
                if i & 1 == 0 { min[0] } else { max[0] },
                if i & 2 == 0 { min[1] } else { max[1] },
                if i & 4 == 0 { min[2] } else { max[2] },
            )
        })
        .collect()
}

fn boxed(min: [f64; 3], max: [f64; 3]) -> ConvexPolytope {
    ConvexPolytope::new(corners(min, max)).unwrap()
}

/// The scene's link boxes at the zero pose, robot-base coordinates:
/// links 1 to 6.
const LINK_BOXES: [([f64; 3], [f64; 3]); 6] = [
    ([-200.0, -200.0, 380.0], [300.0, 200.0, 600.0]),
    ([70.0, -150.0, 400.0], [280.0, 150.0, 1700.0]),
    ([70.0, -120.0, 1480.0], [460.0, 120.0, 1860.0]),
    ([430.0, -100.0, 1680.0], [1460.0, 100.0, 1850.0]),
    ([1380.0, -60.0, 1700.0], [1555.0, 60.0, 1830.0]),
    ([1552.0, -63.0, 1702.0], [1580.0, 63.0, 1828.0]),
];
/// The tool box as it must come out in robot-base coordinates.
const TOOL_BOX: ([f64; 3], [f64; 3]) = ([1580.0, -20.0, 1745.0], [1880.0, 20.0, 1785.0]);

/// The seven bodies: links 1 to 6, and the tool given in the flange
/// frame (x and y -20..20, z 0..300).
fn bodies(model: &RobotModel) -> Vec<MovingBody> {
    let mut out: Vec<MovingBody> = (1_u8..)
        .zip(LINK_BOXES)
        .map(|(k, (min, max))| MovingBody::link(k, vec![boxed(min, max)]))
        .collect();
    out.push(MovingBody::tool(
        model,
        &[boxed([-20.0, -20.0, 0.0], [20.0, 20.0, 300.0])],
    ));
    out
}

fn part(mesh: Mesh) -> StaticBody {
    StaticBody {
        key: WALL,
        mesh: Arc::new(TriMesh::new(Arc::new(mesh)).unwrap()),
        world: Pose::IDENTITY,
    }
}

fn wall_mesh() -> Mesh {
    Mesh::cuboid(Vec3::from_array(WALL_MIN), Vec3::from_array(WALL_MAX))
}

fn scene_with(wall: StaticBody) -> CollisionScene {
    let model = RobotModel::irb4600_40_255();
    CollisionScene::new(&model, Pose::IDENTITY, bodies(&model), vec![wall])
}

fn scene() -> CollisionScene {
    scene_with(part(wall_mesh()))
}

/// The run: axis 1 at `RATE`, the others 0, `samples` samples from 0 to
/// `T_END`.
fn run(samples: u32) -> Vec<Sample> {
    (0..samples)
        .map(|i| {
            let t = T_END * f64::from(i) / f64::from(samples - 1);
            Sample {
                t,
                joints: [RATE * t, 0.0, 0.0, 0.0, 0.0, 0.0],
            }
        })
        .collect()
}

/// What the oracle says of one body.
#[derive(Debug, Clone, Copy)]
struct Oracle {
    key: BodyKey,
    /// The turn (rad) at which the body first meets the near face, and
    /// the x of the corner that meets it. `None`: it never gets there.
    enter: Option<(f64, f64)>,
    /// The turn at which the body is wholly past the far face. `None`:
    /// a corner never gets that far.
    exit: Option<f64>,
}

impl Oracle {
    /// The oracle of the box `(min, max)` turning about Z from angle 0.
    ///
    /// It rests on these conditions, each asserted here:
    /// - the box starts on the near side of the wall;
    /// - while a corner that can reach a face is on its way there it
    ///   climbs, so its first arrival is the one computed: its angle
    ///   stays between -90 and 90 degrees up to the end of the run;
    /// - the corner arrives inside the face's x and z ranges.
    fn of(key: BodyKey, (min, max): ([f64; 3], [f64; 3])) -> Self {
        let (near, far) = (f64::from(WALL_MIN[1]), f64::from(WALL_MAX[1]));
        let (x_range, z_range) = (
            f64::from(WALL_MIN[0])..f64::from(WALL_MAX[0]),
            f64::from(WALL_MIN[2])..f64::from(WALL_MAX[2]),
        );
        let last_turn = RATE * T_END;
        // The turn after which `c` is at the height `level`, with the x
        // it has there; `None` when its radius is too small.
        let reach = |c: DVec3, level: f64| -> Option<(f64, f64)> {
            let r2 = c.x * c.x + c.y * c.y;
            if r2 < level * level {
                return None;
            }
            let x_there = (r2 - level * level).sqrt();
            let phi = c.y.atan2(c.x);
            let turn = level.atan2(x_there) - phi;
            assert!(
                c.y < near,
                "{key:?}: corner {c} starts beyond the near face"
            );
            assert!(
                phi > -FRAC_PI_2 && phi + turn.min(last_turn) < FRAC_PI_2,
                "{key:?}: corner {c} does not climb all the way"
            );
            assert!(
                turn >= 0.0,
                "{key:?}: corner {c} reaches {level} before the start"
            );
            assert!(
                x_range.contains(&x_there) && z_range.contains(&c.z),
                "{key:?}: corner {c} arrives outside the wall's face"
            );
            Some((turn, x_there))
        };
        let all = corners(min, max);
        let enter = all
            .iter()
            .filter_map(|c| reach(*c, near))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let exit = all
            .iter()
            .map(|c| reach(*c, far).map(|(turn, _)| turn))
            .try_fold(f64::NEG_INFINITY, |acc, turn| {
                turn.map(|turn| acc.max(turn))
            });
        Self { key, enter, exit }
    }

    fn t_enter(&self) -> Option<f64> {
        self.enter.map(|(turn, _)| turn / RATE)
    }

    fn t_exit(&self) -> Option<f64> {
        self.exit.map(|turn| turn / RATE)
    }
}

/// The oracle of every body, links first.
fn oracles() -> Vec<Oracle> {
    let mut out: Vec<Oracle> = (1_u8..)
        .zip(LINK_BOXES)
        .map(|(k, b)| Oracle::of(BodyKey::Link(k), b))
        .collect();
    out.push(Oracle::of(BodyKey::Tool, TOOL_BOX));
    out
}

/// The bodies the oracle sees reach the wall during the run, by time.
fn expected() -> Vec<Oracle> {
    let mut hits: Vec<Oracle> = oracles()
        .into_iter()
        .filter(|o| o.t_enter().is_some_and(|t| t <= T_END))
        .collect();
    hits.sort_by(|a, b| a.t_enter().unwrap().total_cmp(&b.t_enter().unwrap()));
    hits
}

/// Checks a report against the oracle: exactly the expected pairs in
/// time order, each entered never late (and at most 1e-4 s early), each
/// exit within 2e-4 s or still open as the oracle says.
fn assert_matches_oracle(report: &SweepReport, expected: &[Oracle], what: &str) {
    let pairs: Vec<(BodyKey, BodyKey)> = report.events.iter().map(|e| (e.a, e.b)).collect();
    let want: Vec<(BodyKey, BodyKey)> = expected.iter().map(|o| (o.key, WALL)).collect();
    assert_eq!(pairs, want, "{what}: the pairs, in time order");
    for (e, o) in report.events.iter().zip(expected) {
        let t_star = o.t_enter().unwrap();
        assert!(
            e.t_enter <= t_star + 1e-9,
            "{what}: {:?} is late: reported {}, oracle {t_star}",
            o.key,
            e.t_enter
        );
        assert!(
            e.t_enter >= t_star - 1e-4,
            "{what}: {:?} is early: reported {}, oracle {t_star}",
            o.key,
            e.t_enter
        );
        assert!(e.contact, "{what}: {:?} is a contact", o.key);
        assert_eq!(e.t_contact, Some(e.t_enter), "{what}: {:?}", o.key);
        assert!(
            !e.approximate,
            "{what}: {:?} must not be approximate",
            o.key
        );
        assert!(
            !e.starts_in_contact,
            "{what}: {:?} does not start in contact",
            o.key
        );
        match o.t_exit().filter(|t| *t <= T_END) {
            Some(t_out) => {
                let exit = e
                    .t_exit
                    .unwrap_or_else(|| panic!("{what}: {:?} leaves at {t_out}", o.key));
                assert!(
                    (exit - t_out).abs() <= 2e-4,
                    "{what}: {:?} exit: reported {exit}, oracle {t_out}",
                    o.key
                );
            }
            None => assert_eq!(
                e.t_exit, None,
                "{what}: {:?} is still in the wall at the end",
                o.key
            ),
        }
    }
    assert_eq!(report.ca_fallbacks, 0, "{what}: advancement never gave up");
    assert_eq!(report.invalid_intervals, 0, "{what}");
    assert!(!report.truncated && !report.stopped, "{what}");
}

fn event_of(report: &SweepReport, key: BodyKey) -> Event {
    *report
        .events
        .iter()
        .find(|e| e.a == key)
        .unwrap_or_else(|| panic!("no event of {key:?}"))
}

#[test]
fn the_scene_is_the_one_the_brief_describes() {
    // The tool box, given in the flange frame, comes out where the table
    // says, and the oracle's values are the ones worked out by hand in
    // the brief (computed here, compared with the brief's digits).
    let model = RobotModel::irb4600_40_255();
    let all = bodies(&model);
    assert_eq!(all.len(), 7);
    let tool = all.last().unwrap();
    assert_eq!((tool.key, tool.link), (BodyKey::Tool, 6));
    let bb = tool.pieces[0].aabb();
    assert!(
        (bb.min - DVec3::from_array(TOOL_BOX.0)).length() < 1e-9
            && (bb.max - DVec3::from_array(TOOL_BOX.1)).length() < 1e-9,
        "the tool box in base coordinates: {bb:?}"
    );
    let scene = scene();
    // The default matrix keeps the neighbours' overlaps out; nothing else
    // touches at the zero pose.
    assert_eq!(scene.check_pose(&[0.0; 6], 0.0), Vec::new());
    assert_eq!(scene.matrix, scene.default_matrix());

    let by_key = |key: BodyKey| *oracles().iter().find(|o| o.key == key).unwrap();
    let close = |got: f64, want: f64| (got - want).abs() < 5e-7;
    let tool = by_key(BodyKey::Tool);
    assert!(close(tool.enter.unwrap().0, 0.550_186_860_5), "{tool:?}");
    assert!(close(tool.t_enter().unwrap(), 1.100_373_7), "{tool:?}");
    assert!(close(tool.exit.unwrap(), 0.875_098_440_7), "{tool:?}");
    assert!((tool.enter.unwrap().1 - 1592.1055).abs() < 1e-4, "{tool:?}");
    let link6 = by_key(BodyKey::Link(6));
    assert!(close(link6.enter.unwrap().0, 0.644_806_647_3), "{link6:?}");
    assert!(close(link6.exit.unwrap(), 0.923_433_123_8), "{link6:?}");
    let link5 = by_key(BodyKey::Link(5));
    assert!(close(link5.enter.unwrap().0, 0.659_332_006_1), "{link5:?}");
    assert!(close(link5.exit.unwrap(), 1.096_112_493_1), "{link5:?}");
    let link4 = by_key(BodyKey::Link(4));
    assert!(close(link4.enter.unwrap().0, 0.683_928_289_9), "{link4:?}");
    assert_eq!(link4.exit, None);
    for k in 1..=3 {
        assert!(by_key(BodyKey::Link(k)).enter.is_none(), "link {k}");
    }
    let order: Vec<BodyKey> = expected().iter().map(|o| o.key).collect();
    assert_eq!(
        order,
        [
            BodyKey::Tool,
            BodyKey::Link(6),
            BodyKey::Link(5),
            BodyKey::Link(4)
        ]
    );
}

#[test]
fn scripted_interference_scene_reports_every_pair_at_analytic_times() {
    let scene = scene();
    let traj = run(101);
    assert!((traj[1].t - 0.02).abs() < 1e-12 && traj[100].t == T_END);
    let report = scene.sweep(&traj, &SweepOptions::default(), None);
    let expected = expected();
    assert_eq!(expected.len(), 4);
    assert_matches_oracle(&report, &expected, "101 samples");
    assert_eq!(report.intervals, 100);

    // The tool's contact: on the wall's near face, where the oracle's
    // corner arrives.
    let tool = event_of(&report, BodyKey::Tool);
    let x_star = expected[0].enter.unwrap().1;
    assert!(
        (tool.point.y - 1000.0).abs() <= 0.02,
        "the tool's contact point {} is not on y = 1000",
        tool.point
    );
    assert!(
        (tool.point.x - x_star).abs() <= 0.5,
        "the tool's contact point {} is not at x = {x_star}",
        tool.point
    );
    assert!(tool.min_distance <= 0.01);

    // The tool leaves the wall inside the run; so does link 6, and with
    // exactly one event: its box is wholly inside the wall for a while
    // (it touches no face there), which must not read as leaving.
    assert!(tool.t_exit.is_some());
    let link6: Vec<&Event> = report
        .events
        .iter()
        .filter(|e| e.a == BodyKey::Link(6))
        .collect();
    assert_eq!(link6.len(), 1);
    let (t_in, t_out) = (link6[0].t_enter, link6[0].t_exit.unwrap());
    assert!(
        t_in < 1.482 && t_out > 1.642,
        "link 6 is in the wall from {t_in} to {t_out}: the stretch must span its time inside"
    );
    assert_eq!(event_of(&report, BodyKey::Link(5)).t_exit, None);
    assert_eq!(event_of(&report, BodyKey::Link(4)).t_exit, None);
}

#[test]
fn one_interval_trajectory_still_finds_the_contact() {
    // Only the first and the last sample: the contact times must not
    // depend on where samples fall.
    let scene = scene();
    let traj = run(2);
    assert_eq!((traj[0].t, traj[1].t), (0.0, T_END));
    let report = scene.sweep(&traj, &SweepOptions::default(), None);
    assert_matches_oracle(&report, &expected(), "two samples");
    assert_eq!(report.intervals, 1);
    // Within the tolerances the two runs agree on every time.
    let fine = scene.sweep(&run(101), &SweepOptions::default(), None);
    for (a, b) in report.events.iter().zip(&fine.events) {
        assert!((a.t_enter - b.t_enter).abs() <= 1e-4, "{a:?} against {b:?}");
        match (a.t_exit, b.t_exit) {
            (Some(x), Some(y)) => assert!((x - y).abs() <= 2e-4, "{a:?} against {b:?}"),
            (None, None) => {}
            _ => panic!("{a:?} against {b:?}"),
        }
    }
}

#[test]
fn pair_turned_off_reports_the_next_pairs() {
    let mut scene = scene();
    scene.matrix.set(BodyKey::Tool, WALL, false);
    let expected: Vec<Oracle> = expected()
        .into_iter()
        .filter(|o| o.key != BodyKey::Tool)
        .collect();
    assert_eq!(
        expected.iter().map(|o| o.key).collect::<Vec<_>>(),
        [BodyKey::Link(6), BodyKey::Link(5), BodyKey::Link(4)]
    );
    let report = scene.sweep(&run(101), &SweepOptions::default(), None);
    assert_matches_oracle(&report, &expected, "tool against wall off");
    // On again (in the other order of the two bodies): four events.
    scene.matrix.set(WALL, BodyKey::Tool, true);
    let report = scene.sweep(&run(101), &SweepOptions::default(), None);
    assert_eq!(report.events.len(), 4);
}

#[test]
fn piece_inside_closed_mesh_is_in_contact() {
    // At 0.78 rad link 6's box is wholly inside the wall, more than
    // 40 mm from both faces (worked out here from its corners).
    let turn = 0.78_f64;
    let (min, max) = LINK_BOXES[5];
    let ys: Vec<f64> = corners(min, max)
        .iter()
        .map(|c| c.x * turn.sin() + c.y * turn.cos())
        .collect();
    let (lowest, highest) = (
        ys.iter().copied().fold(f64::INFINITY, f64::min),
        ys.iter().copied().fold(f64::NEG_INFINITY, f64::max),
    );
    assert!(
        lowest > 1040.0 && highest < 1160.0,
        "link 6 spans y {lowest} to {highest}"
    );
    let q = [turn, 0.0, 0.0, 0.0, 0.0, 0.0];
    let pairs = |scene: &CollisionScene| -> Vec<(BodyKey, BodyKey)> {
        scene
            .check_pose(&q, 0.0)
            .iter()
            .map(|h| (h.a, h.b))
            .collect()
    };

    // The closed wall: link 6 is reported, with distance 0, although it
    // touches no triangle. The tool, link 5 and link 4 cross faces there.
    let closed = scene();
    assert!(closed.statics()[0].mesh.is_closed());
    assert_eq!(
        pairs(&closed),
        [
            (BodyKey::Link(4), WALL),
            (BodyKey::Link(5), WALL),
            (BodyKey::Link(6), WALL),
            (BodyKey::Tool, WALL)
        ]
    );
    let hit = closed
        .check_pose(&q, 0.0)
        .into_iter()
        .find(|h| h.a == BodyKey::Link(6))
        .unwrap();
    assert_eq!(hit.distance, 0.0);
    assert!(
        hit.point.y > 1040.0 && hit.point.y < 1160.0,
        "the reported point {} is a point of link 6, inside the wall",
        hit.point
    );

    // The same wall with one end face (x = 0) taken out is not closed:
    // it has no inside, and link 6 is not reported.
    let whole = wall_mesh();
    let positions = whole.positions().to_vec();
    let kept: Vec<[u32; 3]> = whole
        .triangles()
        .iter()
        .copied()
        .filter(|tri| tri.iter().any(|&i| positions[i as usize].x != WALL_MIN[0]))
        .collect();
    assert_eq!(kept.len(), whole.triangle_count() - 2);
    let open = scene_with(part(Mesh::new(positions, kept).unwrap()));
    assert!(!open.statics()[0].mesh.is_closed());
    assert_eq!(
        pairs(&open),
        [
            (BodyKey::Link(4), WALL),
            (BodyKey::Link(5), WALL),
            (BodyKey::Tool, WALL)
        ]
    );
}

#[test]
fn wall_out_of_reach_reports_nothing() {
    let far = Mesh::cuboid(
        Vec3::new(0.0, 2000.0, 0.0),
        Vec3::new(3000.0, 2200.0, 2500.0),
    );
    let scene = scene_with(part(far));
    for samples in [101, 2] {
        let report = scene.sweep(&run(samples), &SweepOptions::default(), None);
        assert_eq!(report.events, Vec::new(), "{samples} samples");
        assert_eq!(report.ca_fallbacks, 0);
    }
    // Nor at the pose nearest that wall, even with 20 mm of clearance
    // asked for (the tool's corner is about 407 mm short of y = 2000).
    assert_eq!(
        scene.check_pose(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0], 20.0),
        Vec::new()
    );
}

#[test]
fn chunked_sweep_equals_single_sweep() {
    let scene = scene();
    let traj = run(101);
    for clearance in [0.0, 8.0] {
        let opts = SweepOptions {
            clearance_mm: clearance,
            ..SweepOptions::default()
        };
        let single = merge_chunks(
            vec![scene.sweep_range(&traj, 0..traj.len(), &opts, None)],
            opts.max_events,
        );
        assert_eq!(single, scene.sweep(&traj, &opts, None));
        assert_eq!(single.events.len(), 4);
        for chunks in [7, 2, 13, 100] {
            let ranges = chunk_ranges(traj.len(), chunks);
            assert_eq!(ranges.len(), chunks);
            let parts: Vec<Chunk> = ranges
                .into_iter()
                .map(|range| scene.sweep_range(&traj, range, &opts, None))
                .collect();
            // The run does cross chunk ends in contact.
            assert!(parts.iter().any(|c| !c.open_at_end.is_empty()));
            let merged = merge_chunks(parts, opts.max_events);
            assert_eq!(
                merged, single,
                "{chunks} chunks, clearance {clearance}: the merged report differs"
            );
        }
    }
}
