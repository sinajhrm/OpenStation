//! The live collision highlight: the robot where it stands, checked
//! against itself and the station each time its joints change (a jog, a
//! drag, a frame of playback), on a worker thread and on a scene that is
//! kept between checks.
//!
//! A frame only compares a few numbers ([`LiveCheck::poll`]): whether the
//! joints changed and whether the station may have changed (its undo
//! history's generation, its identity, its object count, the robot and the
//! tool). Building the scene (every visible part's triangles and their
//! closedness) happens only when the station changed, and like every check
//! it runs on the worker, never on the window's thread. One check is in
//! flight at a time; joints that change meanwhile are checked when it ends.
//!
//! The highlight shows contacts only (no clearance) with the station's
//! collision matrix and the default tip clearance, and writes nothing to
//! the event log. For the full story: docs/decisions.md, package M3-b4b.

use super::{BodyName, CollisionOptions, PairHitNamed, Prepared, name_of};
use crate::state::AppState;
use kine::collide::{BodyKey, CollisionScene};
use station_model::mesh::Mesh;
use station_model::scene::MeshId;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::Duration;

/// What a kept scene was built from, as far as a frame can tell without
/// walking anything: an edit, undo or redo moves the generation on; a
/// station put in place of another has another first mesh (the check keeps
/// the old one alive, so its address cannot come back); the object count,
/// the robot's base and the tool's object catch the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key {
    generation: u64,
    anchor: usize,
    objects: usize,
    robot: Option<u64>,
    tool: Option<u64>,
    has_tool: bool,
    /// A backup is open: without a mounted tool it decides whether the
    /// stub is a body ([`super::tool_body`]).
    backup: bool,
}

impl Key {
    fn of(state: &AppState) -> Self {
        let robot = state.robot.as_ref();
        Self {
            generation: state.journal.generation(),
            anchor: state
                .station
                .mesh_arc(MeshId(0))
                .map_or(0, |m| Arc::as_ptr(&m).addr()),
            objects: state.station.objects().len(),
            robot: robot.map(|r| r.base.0),
            tool: robot.and_then(|r| r.tool_object).map(|t| t.0),
            has_tool: robot.is_some_and(|r| r.tool.is_some()),
            backup: state.cell.is_some(),
        }
    }
}

/// A scene built for the highlight, with its bodies' names.
struct Built {
    scene: CollisionScene,
    names: BTreeMap<BodyKey, BodyName>,
}

/// Work for the worker.
enum Job {
    /// Check these joints on a kept scene.
    Check { scene: Arc<Built>, joints: [f64; 6] },
    /// Build the scene from what the station holds, then check.
    Build {
        prepared: Box<Prepared>,
        joints: [f64; 6],
    },
}

/// What the worker found.
struct Answer {
    /// The scene it built (`None` when it checked on a kept one).
    built: Option<Arc<Built>>,
    hits: Vec<PairHitNamed>,
}

fn work(job: Job) -> Answer {
    let (built, joints, fresh) = match job {
        Job::Check { scene, joints } => (scene, joints, false),
        Job::Build { prepared, joints } => {
            let prepared = *prepared;
            let scene = prepared.scene();
            let built = Built {
                scene,
                names: prepared.names,
            };
            (Arc::new(built), joints, true)
        }
    };
    let hits = built
        .scene
        .check_pose(&joints, 0.0)
        .into_iter()
        .map(|hit| {
            let (a, a_id) = name_of(&built.names, hit.a);
            let (b, b_id) = name_of(&built.names, hit.b);
            PairHitNamed {
                a,
                b,
                a_key: hit.a,
                b_key: hit.b,
                a_id,
                b_id,
                distance: hit.distance,
                point: hit.point,
            }
        })
        .collect();
    Answer {
        built: fresh.then_some(built),
        hits,
    }
}

/// The worker thread's ends: it ends when [`LiveCheck`] is dropped.
struct Worker {
    jobs: Sender<Job>,
    answers: Receiver<Answer>,
}

impl Worker {
    fn start() -> Option<Self> {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (outbox, answers) = mpsc::channel::<Answer>();
        std::thread::Builder::new()
            .name("collision-live".to_owned())
            .spawn(move || {
                while let Ok(job) = inbox.recv() {
                    if outbox.send(work(job)).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self { jobs, answers })
    }
}

fn same(a: &[f64; 6], b: &[f64; 6]) -> bool {
    a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

/// The live highlight's state: the kept scene, the check in flight and the
/// pairs in contact found last.
#[derive(Default)]
pub struct LiveCheck {
    worker: Option<Worker>,
    /// The kept scene and what it was built from; `None` inside: that
    /// station has nothing to check (no robot, no robot base).
    scene: Option<(Key, Option<Arc<Built>>)>,
    /// The station's first mesh when the scene was built (see [`Key`]).
    anchor: Option<Arc<Mesh>>,
    /// The check in flight: what it is for.
    asked: Option<(Key, [f64; 6])>,
    /// What [`Self::hits`] are for.
    checked: Option<(Key, [f64; 6])>,
    hits: Vec<PairHitNamed>,
    builds: u64,
}

impl std::fmt::Debug for LiveCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveCheck")
            .field("busy", &self.asked.is_some())
            .field("hits", &self.hits)
            .field("builds", &self.builds)
            .finish_non_exhaustive()
    }
}

impl LiveCheck {
    /// Nothing checked yet; the worker starts with the first check.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The pairs in contact at the joints checked last (contacts only).
    #[must_use]
    pub fn hits(&self) -> &[PairHitNamed] {
        &self.hits
    }

    /// How many times a scene was built (the station changed, or the
    /// highlight was switched on).
    #[must_use]
    pub fn scene_builds(&self) -> u64 {
        self.builds
    }

    /// A check is in flight.
    #[must_use]
    pub fn busy(&self) -> bool {
        self.asked.is_some()
    }

    /// Once per frame: take what the worker found, and ask for a check when
    /// the robot's joints or the station changed since the last one (when
    /// none is in flight). With `on` false, forget the pairs and the scene.
    /// Returns true when the pairs in contact changed (the view repaints).
    pub fn poll(&mut self, state: &AppState, on: bool) -> bool {
        let mut changed = self.collect();
        if !on {
            changed |= !self.hits.is_empty();
            self.hits.clear();
            self.checked = None;
            if self.asked.is_none() {
                self.scene = None;
                self.anchor = None;
            }
            return changed;
        }
        if self.asked.is_some() {
            return changed;
        }
        let Some(robot) = state.robot.as_ref() else {
            changed |= !self.hits.is_empty();
            self.hits.clear();
            self.checked = None;
            return changed;
        };
        let key = Key::of(state);
        let joints = robot.joints;
        if self
            .checked
            .as_ref()
            .is_some_and(|(k, j)| *k == key && same(j, &joints))
        {
            return changed;
        }
        let job = match &self.scene {
            Some((k, Some(built))) if *k == key => Job::Check {
                scene: Arc::clone(built),
                joints,
            },
            Some((k, None)) if *k == key => {
                // Nothing to check in this station until it changes.
                self.checked = Some((key, joints));
                return changed;
            }
            _ => match Prepared::gather(state, &CollisionOptions::default()) {
                Ok(prepared) => {
                    self.anchor = state.station.mesh_arc(MeshId(0));
                    Job::Build {
                        prepared: Box::new(prepared),
                        joints,
                    }
                }
                Err(_) => {
                    self.scene = Some((key, None));
                    self.checked = Some((key, joints));
                    changed |= !self.hits.is_empty();
                    self.hits.clear();
                    return changed;
                }
            },
        };
        self.send(job, key, joints);
        changed
    }

    /// Wait for the check in flight, at most `timeout` (tests, verification
    /// runs). True when none is in flight any more.
    pub fn wait(&mut self, timeout: Duration) -> bool {
        if self.asked.is_none() {
            return true;
        }
        let Some(worker) = &self.worker else {
            self.asked = None;
            return true;
        };
        match worker.answers.recv_timeout(timeout) {
            Ok(answer) => {
                self.apply(answer);
                true
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => {
                self.worker = None;
                self.asked = None;
                true
            }
        }
    }

    fn send(&mut self, job: Job, key: Key, joints: [f64; 6]) {
        if self.worker.is_none() {
            // Without a thread there is no live highlight; the next change
            // tries again.
            self.worker = Worker::start();
        }
        let Some(worker) = &self.worker else {
            return;
        };
        if worker.jobs.send(job).is_err() {
            self.worker = None;
            return;
        }
        self.asked = Some((key, joints));
    }

    /// Take a finished check, without waiting. True when there was one.
    fn collect(&mut self) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        match worker.answers.try_recv() {
            Ok(answer) => {
                self.apply(answer);
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.worker = None;
                self.asked = None;
                false
            }
        }
    }

    fn apply(&mut self, answer: Answer) {
        let Some((key, joints)) = self.asked.take() else {
            return;
        };
        if let Some(built) = answer.built {
            self.scene = Some((key, Some(built)));
            self.builds += 1;
        }
        self.checked = Some((key, joints));
        self.hits = answer.hits;
    }
}
