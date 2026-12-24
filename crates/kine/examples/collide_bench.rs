//! Times the collision check on a synthetic scene and prints the figures
//! the budgets of `docs/plan/m3-collision.md` are judged by.
//!
//! ```text
//! cargo run --release -p kine --example collide_bench
//! ```
//!
//! The scene reads no file. The robot is the IRB 4600-40/2.55 with its
//! generated link shells (`station_model::robots::shell_pieces`) and a
//! tool shaped like the default one (a disc, a body and a tip on the
//! flange's Z axis, TCP at 300 mm). The parts are ten plates of 20 x 20
//! cells, each cell with a through hole: closed meshes of 19 520
//! triangles, 195 200 in all. The run is 300 s of smooth joint motion
//! sampled every 20 ms (15 001 samples).
//!
//! Two scenes are timed. In "close work" each plate lies 15 mm under a
//! place the tool's tip passes, so the robot works close to the plates
//! and runs into them again and again (the arm sweeps through where they
//! lie): the heavy case, far more contact than a real program has. In
//! "out of reach" the same plates lie 3 m lower, where nothing comes
//! near them: the cost of going through the samples and of the robot's
//! own pairs. A real run lies between the two.
//!
//! What it prints: the number of cores, the time to build the triangle
//! trees and the scenes, the time of one pose check, and the time of the
//! whole run checked on one thread and on all cores (chunks on std
//! threads, merged with `merge_chunks`), with the number of events, of
//! approximate events and of times conservative advancement gave up.
//!
//! The times are those of the computer it runs on. Run it with
//! `--release`: a debug build is many times slower.
#![allow(clippy::print_stdout)]

use std::f64::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use glam::{DQuat, DVec3, Mat4, Vec3};
use kine::collide::{
    BodyKey, Chunk, CollisionScene, ConvexPolytope, MovingBody, OffReason, Sample, StaticBody,
    SweepOptions, SweepReport, TriMesh, chunk_ranges, merge_chunks,
};
use kine::fk;
use kine::model::RobotModel;
use station_model::mesh::Mesh;
use station_model::robots;
use station_model::scene::Pose;

/// Cells along each side of a plate.
const CELLS: u32 = 20;
/// Side of one cell (mm).
const CELL: f32 = 30.0;
/// Radius of the hole in each cell (mm).
const HOLE_R: f32 = 9.0;
/// Plate thickness (mm).
const THICK: f32 = 20.0;
/// Plates in the scene.
const PLATES: u32 = 10;
/// The run: seconds, and seconds between samples.
const RUN_S: f64 = 300.0;
const SAMPLE_DT: f64 = 0.02;

/// A square plate of `CELLS` x `CELLS` cells, each with an eight-sided
/// through hole, centred on the origin with its top face at z = 0. The
/// cells share their corner and edge-midpoint vertices, so the mesh is
/// closed: every edge is used by exactly two triangles.
#[allow(clippy::cast_precision_loss)]
fn plate() -> Option<Mesh> {
    let n = CELLS;
    let lattice = 2 * n + 1;
    let half = CELL * 0.5;
    let origin = -(n as f32) * half;
    let mut positions: Vec<Vec3> = Vec::new();
    // Two layers (top, bottom) of lattice points at half-cell spacing.
    for z in [0.0, -THICK] {
        for a in 0..lattice {
            for b in 0..lattice {
                positions.push(Vec3::new(
                    origin + a as f32 * half,
                    origin + b as f32 * half,
                    z,
                ));
            }
        }
    }
    let lat = |layer: u32, a: u32, b: u32| layer * lattice * lattice + a * lattice + b;
    // A cell's outline, counter-clockwise from its low corner: corner,
    // edge midpoint, corner, ... as lattice steps from (2i, 2j).
    const RING: [(u32, u32); 8] = [
        (0, 0),
        (1, 0),
        (2, 0),
        (2, 1),
        (2, 2),
        (1, 2),
        (0, 2),
        (0, 1),
    ];
    let mut triangles: Vec<[u32; 3]> = Vec::new();
    for i in 0..n {
        for j in 0..n {
            let centre = Vec3::new(
                origin + (2 * i + 1) as f32 * half,
                origin + (2 * j + 1) as f32 * half,
                0.0,
            );
            // The hole's corners, one towards each outline point.
            let hole_base = u32::try_from(positions.len()).ok()?;
            for z in [0.0, -THICK] {
                for (da, db) in RING {
                    let dir = Vec3::new(da as f32 - 1.0, db as f32 - 1.0, 0.0).normalize();
                    positions.push(centre + dir * HOLE_R + Vec3::new(0.0, 0.0, z));
                }
            }
            for m in 0..8_u32 {
                let m1 = (m + 1) % 8;
                let outer = |layer: u32, k: u32| {
                    let (da, db) = RING[k as usize];
                    lat(layer, 2 * i + da, 2 * j + db)
                };
                let hole = |layer: u32, k: u32| hole_base + layer * 8 + k;
                // Top and bottom faces: the ring between outline and hole.
                for layer in 0..2 {
                    triangles.push([outer(layer, m), outer(layer, m1), hole(layer, m1)]);
                    triangles.push([outer(layer, m), hole(layer, m1), hole(layer, m)]);
                }
                // The wall of the hole.
                triangles.push([hole(0, m), hole(0, m1), hole(1, m1)]);
                triangles.push([hole(0, m), hole(1, m1), hole(1, m)]);
            }
        }
    }
    // The plate's four sides.
    let last = lattice - 1;
    for k in 0..last {
        for (a0, b0, a1, b1) in [
            (k, 0, k + 1, 0),
            (k, last, k + 1, last),
            (0, k, 0, k + 1),
            (last, k, last, k + 1),
        ] {
            triangles.push([lat(0, a0, b0), lat(0, a1, b1), lat(1, a1, b1)]);
            triangles.push([lat(0, a0, b0), lat(1, a1, b1), lat(1, a0, b0)]);
        }
    }
    Mesh::new(positions, triangles).ok()
}

/// The joints at time `t`: six slow sine waves of different periods.
fn joints_at(t: f64) -> [f64; 6] {
    let wave = |period: f64, phase: f64| (TAU * t / period + phase).sin();
    [
        0.9 * wave(37.0, 0.0),
        0.35 + 0.25 * wave(23.0, 1.0),
        0.20 + 0.25 * wave(17.0, 2.0),
        0.5 * wave(11.0, 0.5),
        0.6 + 0.4 * wave(13.0, 1.5),
        1.0 * wave(7.0, 2.5),
    ]
}

/// The robot's bodies: the base and the six links from the generated
/// shell pieces, and the tool (a disc, a body and a tip along the
/// flange's +Z, as the default tool is drawn).
fn robot_bodies(model: &RobotModel) -> Vec<MovingBody> {
    let shells = robots::shell_pieces(&robots::IRB4600_40_255);
    let mut bodies: Vec<MovingBody> = (0_u8..)
        .zip(shells.iter())
        .map(|(k, pieces)| {
            MovingBody::link(
                k,
                pieces
                    .iter()
                    .filter_map(ConvexPolytope::from_mesh)
                    .collect(),
            )
        })
        .collect();
    let z = |h: f32| Vec3::new(0.0, 0.0, h);
    let tool: Vec<ConvexPolytope> = [
        Mesh::capped_cylinder(z(0.0), z(15.0), 55.0, 55.0, 28),
        Mesh::capped_cylinder(z(15.0), z(243.0), 24.0, 20.0, 24),
        Mesh::capped_cylinder(z(243.0), z(300.0), 20.0, 3.0, 24),
    ]
    .iter()
    .filter_map(ConvexPolytope::from_mesh)
    .collect();
    bodies.push(MovingBody::tool(model, &tool));
    bodies
}

/// Where the tool's tip (300 mm out from the flange) is at `q`.
fn tip_at(model: &RobotModel, q: &[f64; 6]) -> DVec3 {
    fk::flange_pose(model, q).transform_point(DVec3::new(0.0, 0.0, 300.0))
}

fn ms(from: Instant) -> f64 {
    from.elapsed().as_secs_f64() * 1e3
}

/// Checks the run in `chunks` ranges on `threads` std threads and merges
/// the chunks in order. `None` when a thread failed.
fn sweep_on_threads(
    scene: &CollisionScene,
    traj: &[Sample],
    opts: &SweepOptions,
    threads: usize,
    chunks: usize,
) -> Option<SweepReport> {
    let ranges = chunk_ranges(traj.len(), chunks);
    let next = AtomicUsize::new(0);
    let per_thread: Vec<Vec<(usize, Chunk)>> = thread::scope(|scope| {
        let workers: Vec<_> = (0..threads.max(1))
            .map(|_| {
                scope.spawn(|| {
                    let mut mine = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(range) = ranges.get(i) else {
                            break mine;
                        };
                        mine.push((i, scene.sweep_range(traj, range.clone(), opts, None)));
                    }
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().ok())
            .collect::<Option<Vec<_>>>()
    })?;
    let mut done: Vec<(usize, Chunk)> = per_thread.into_iter().flatten().collect();
    done.sort_by_key(|(i, _)| *i);
    let ordered = done.into_iter().map(|(_, chunk)| chunk).collect();
    Some(merge_chunks(ordered, opts.max_events))
}

fn describe(report: &SweepReport) -> String {
    let contacts = report.events.iter().filter(|e| e.contact).count();
    let approximate = report.events.iter().filter(|e| e.approximate).count();
    format!(
        "{} events ({} contacts, {} near misses), {} approximate events, advancement gave up {} times, {} pair-intervals tested in {} intervals{}",
        report.events.len(),
        contacts,
        report.events.len() - contacts,
        approximate,
        report.ca_fallbacks,
        report.pairs_tested,
        report.intervals,
        if report.truncated { ", truncated" } else { "" },
    )
}

/// Times one scene: a pose check, and the run on one thread and on all
/// cores. `false` when a thread failed.
#[allow(clippy::cast_precision_loss)]
fn time_scene(name: &str, scene: &CollisionScene, traj: &[Sample], cores: usize) -> bool {
    println!("{name}:");
    let poses: Vec<[f64; 6]> = traj.iter().step_by(15).map(|s| s.joints).collect();
    let start = Instant::now();
    let pose_hits: usize = poses.iter().map(|q| scene.check_pose(q, 0.0).len()).sum();
    let per_pose = ms(start) / poses.len() as f64;
    println!(
        "  check_pose: {per_pose:.4} ms per pose over {} poses of the run ({pose_hits} pairs in contact in all)",
        poses.len(),
    );
    let chunks = cores * 4;
    for clearance in [0.0, 5.0] {
        let opts = SweepOptions {
            clearance_mm: clearance,
            ..SweepOptions::default()
        };
        let start = Instant::now();
        let single = scene.sweep(traj, &opts, None);
        let single_ms = ms(start);
        let start = Instant::now();
        let Some(merged) = sweep_on_threads(scene, traj, &opts, cores, chunks) else {
            println!("collide_bench: a worker thread failed");
            return false;
        };
        let merged_ms = ms(start);
        println!(
            "  run, clearance {clearance} mm: {single_ms:.1} ms on one thread; {merged_ms:.1} ms on {cores} threads in {chunks} chunks (same report: {})",
            merged == single
        );
        println!("    {}", describe(&single));
        if let Some(first) = single.events.first() {
            println!(
                "    first event: {:?} - {:?} at {:.4} s{}",
                first.a,
                first.b,
                first.t_enter,
                if first.contact { "" } else { " (near miss)" },
            );
        }
    }
    true
}

fn main() {
    let cores = thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    println!(
        "collide_bench: {} build, {cores} cores",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "optimized"
        }
    );
    let model = RobotModel::irb4600_40_255();

    // The run.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let traj: Vec<Sample> = (0..=(RUN_S / SAMPLE_DT).round() as u32)
        .map(|i| {
            let t = f64::from(i) * SAMPLE_DT;
            Sample {
                t,
                joints: joints_at(t),
            }
        })
        .collect();

    // The plates: one tree per plate, built here and timed.
    let Some(plate_mesh) = plate() else {
        println!("collide_bench: the plate could not be built");
        return;
    };
    let triangles_each = plate_mesh.triangle_count();
    let mut plates: Vec<Arc<TriMesh>> = Vec::new();
    let mut whole = Mesh::default();
    let (mut tree_ms, mut wrap_ms) = (0.0, 0.0);
    for k in 0..PLATES {
        // `plate_mesh` never builds its tree, so each clone builds its own.
        let mesh = Arc::new(plate_mesh.clone());
        if mesh.bvh_if_built().is_some() {
            println!("collide_bench: the plate's tree was built before it was timed");
            return;
        }
        let start = Instant::now();
        let _tree = mesh.bvh();
        tree_ms += ms(start);
        let start = Instant::now();
        let Some(tri_mesh) = TriMesh::new(Arc::clone(&mesh)) else {
            println!("collide_bench: a plate without triangles");
            return;
        };
        wrap_ms += ms(start);
        if !tri_mesh.is_closed() {
            println!("collide_bench: the plate is not closed");
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        let shift = Mat4::from_translation(Vec3::new(1000.0 * k as f32, 0.0, 0.0));
        if whole.append_transformed(&mesh, shift).is_err() {
            println!("collide_bench: the plates could not be merged");
            return;
        }
        plates.push(Arc::new(tri_mesh));
    }
    let start = Instant::now();
    let whole_nodes = whole.bvh().node_count();
    let whole_ms = ms(start);
    println!(
        "parts: {PLATES} plates of {triangles_each} triangles = {} triangles",
        triangles_each * PLATES as usize,
    );
    println!(
        "triangle trees: {tree_ms:.1} ms for the {PLATES} plates one by one; {whole_ms:.1} ms for one mesh of {} triangles ({whole_nodes} nodes)",
        whole.triangle_count(),
    );
    println!("closed test: {wrap_ms:.1} ms for the {PLATES} plates");

    // Each plate lies flat, turned about Z, `drop` mm under the place the
    // tool's tip is at 15 s, 45 s, 75 s, ...
    let scene_with = |drop: f64| {
        let statics: Vec<StaticBody> = (0_u32..)
            .zip(&plates)
            .map(|(k, mesh)| {
                let under = tip_at(&model, &joints_at(15.0 + 30.0 * f64::from(k)));
                StaticBody {
                    key: BodyKey::Object(u64::from(k) + 1),
                    mesh: Arc::clone(mesh),
                    world: Pose {
                        translation: under - DVec3::new(0.0, 0.0, drop),
                        rotation: DQuat::from_rotation_z(0.3 * f64::from(k)),
                    },
                }
            })
            .collect();
        let start = Instant::now();
        let scene = CollisionScene::new(&model, Pose::IDENTITY, robot_bodies(&model), statics);
        (scene, ms(start))
    };
    let (close, close_ms) = scene_with(15.0);
    let (far, far_ms) = scene_with(3000.0);
    let pieces: usize = close.moving().iter().map(|b| b.pieces.len()).sum();
    let vertices: usize = close
        .moving()
        .iter()
        .flat_map(|b| &b.pieces)
        .map(|p| p.vertices().len())
        .sum();
    println!(
        "robot: {} moving bodies in {pieces} convex pieces ({vertices} vertices); {} pairs off by default ({} of them touching at the zero pose)",
        close.moving().len(),
        close.matrix.off_pairs().count(),
        close
            .matrix
            .off_pairs()
            .filter(|(_, _, why)| *why == OffReason::TouchAtHome)
            .count(),
    );
    println!(
        "scene build (shell pieces, lever table, default matrix): {close_ms:.1} ms and {far_ms:.1} ms"
    );
    println!("run: {} samples, {RUN_S} s every {SAMPLE_DT} s", traj.len());
    if !time_scene(
        "close work (plates 15 mm under the tool's path)",
        &close,
        &traj,
        cores,
    ) || !time_scene(
        "out of reach (plates 3 m under the tool's path)",
        &far,
        &traj,
        cores,
    ) {
        return;
    }
    println!(
        "GJK queries that hit the iteration cap: {}",
        kine::collide::gjk::iteration_cap_hits()
    );
}
