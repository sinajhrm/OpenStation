//! The application's implementation of the test-automation facade
//! (`automation-api`), exposed from M0 onward per `docs/architecture.md`.
//!
//! The hook owns the real [`AppState`] — the same state the UI draws and
//! mutates — so whatever the E2E harness asserts holds for the actual
//! application, and the suite runs headless (no window, no GPU).
//!
//! Wired so far: entity selection and listing, world poses, jogging
//! (M2/M3), and — the M4/M5 slice — `build_program` (generate + parse +
//! check + lower the station's program) and `simulate` (run it on the
//! virtual controller, drive the robot to the end state, keep the report
//! for the log/signal probes). A folder or `.tar` passed to
//! `load_station` opens a controller backup as an imported cell
//! ([`crate::imported`]): its work objects and targets become entities,
//! `SetEntityPose` on a target patches its declaration, and `simulate`
//! runs any runnable procedure of the cell. Everything a later milestone delivers
//! answers with a precise `Unsupported` error naming that milestone;
//! nothing is faked.

use crate::program::{self, Simulation};
use crate::state::AppState;
use automation_api::{
    AutomationError, AutomationHook, BuildReport, EntityId, Pose, Probe, ProbeValue, Result,
    SignalValue, SimulationReport, SimulationRequest, StationOp,
};
use glam::{DQuat, DVec3};
use std::path::Path;

/// Facade over the application state for scripted E2E driving.
#[derive(Default)]
pub struct AppAutomation {
    /// The domain state. The UI layer borrows it each frame; the E2E
    /// harness drives it through the trait.
    pub state: AppState,
    /// The last simulation (UI "Simulate" or the hook's `simulate`); the
    /// probes for logs and signals read it.
    pub last_sim: Option<Simulation>,
    /// What was copied last (`copy`, Ctrl+C): it outlives the station or
    /// backup it came from, so it pastes into the next one.
    pub clip: Option<crate::clipboard::Clip>,
    /// The process templates `plate.program` can name (the window's
    /// library; the built-in examples always).
    pub templates: Vec<crate::process::ProcessTemplate>,
    /// Changes tried on a copy (`preview`), waiting for `apply`.
    pub previews: Vec<crate::agent::Preview>,
}

impl AppAutomation {
    /// Wrap existing state (the UI constructs the demo station first).
    #[must_use]
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            last_sim: None,
            clip: None,
            templates: Vec::new(),
            previews: Vec::new(),
        }
    }
}

fn unsupported(feature: &str, milestone: &str) -> AutomationError {
    AutomationError::Unsupported {
        feature: format!("{feature} (lands in {milestone})"),
    }
}

fn unknown(id: &EntityId) -> AutomationError {
    AutomationError::UnknownEntity { id: id.clone() }
}

/// A virtual-controller signal value as the automation API speaks it:
/// exact 0/1 are digital, anything else analog.
fn signal_out(v: f64) -> SignalValue {
    if v == 0.0 {
        SignalValue::Digital(false)
    } else if v == 1.0 {
        SignalValue::Digital(true)
    } else {
        SignalValue::Analog(v)
    }
}

/// station-model pose → automation pose (mm + unit quaternion w,x,y,z).
fn pose_out(pose: station_model::scene::Pose) -> Pose {
    Pose {
        translation_mm: pose.translation.to_array(),
        rotation_wxyz: [
            pose.rotation.w,
            pose.rotation.x,
            pose.rotation.y,
            pose.rotation.z,
        ],
    }
}

/// automation pose → station-model pose. Fails on a non-finite or
/// zero-length quaternion instead of normalizing garbage silently.
fn pose_in(pose: &Pose) -> std::result::Result<station_model::scene::Pose, String> {
    let [w, x, y, z] = pose.rotation_wxyz;
    let t = pose.translation_mm;
    if !t.iter().all(|v| v.is_finite()) {
        return Err("the translation has a NaN or infinite component".to_owned());
    }
    let q = DQuat::from_xyzw(x, y, z, w);
    if !q.is_finite() || q.length_squared() < 1e-12 {
        return Err("the rotation quaternion is not normalizable".to_owned());
    }
    Ok(station_model::scene::Pose {
        translation: DVec3::from_array(t),
        rotation: q.normalize(),
    })
}

/// A virtual-controller run as the automation API reports it.
fn report_out(
    robot_name: String,
    report: &virtual_controller::exec::RunReport,
) -> SimulationReport {
    SimulationReport {
        final_joints: vec![(
            EntityId(robot_name),
            automation_api::JointValues(
                report.final_joints.iter().map(|j| j.to_degrees()).collect(),
            ),
        )],
        io_trace: report
            .io_trace
            .iter()
            .map(|e| (e.t, e.name.clone(), signal_out(e.value)))
            .collect(),
        cycle_time_s: report.cycle_time_s,
        log: report.log.clone(),
    }
}

impl AppAutomation {
    /// Run a procedure of the imported cell (any runnable one, not only
    /// `main`), from the robot's current joints.
    fn simulate_cell(&mut self, request: &SimulationRequest) -> Result<SimulationReport> {
        let Some(cell) = self.state.cell.as_mut() else {
            return Err(AutomationError::InvalidState {
                reason: "no controller backup is open".to_owned(),
            });
        };
        let (robot_name, start_joints) = match &self.state.robot {
            Some(robot) => (
                self.state
                    .station
                    .object(robot.base)
                    .map_or_else(|| "robot".to_owned(), |o| o.name.clone()),
                robot.joints,
            ),
            None => ("robot".to_owned(), [0.0; 6]),
        };
        let settings = crate::imported::RunSettings {
            entry: request.entry.clone(),
            start_joints,
            speed_override: 1.0,
            warm_start: false,
        };
        let job = cell
            .job(&settings)
            .map_err(|e| AutomationError::InvalidState {
                reason: format!("simulation could not start: {e}"),
            })?;
        let started = std::time::Instant::now();
        let (report, insights) = job.run();
        cell.record_run(insights);
        let out = report_out(robot_name, &report);
        let outcome = report.error.clone();
        if let Some(robot) = &mut self.state.robot {
            robot.set_joints(&mut self.state.station, report.final_joints);
        }
        self.last_sim = Some(Simulation {
            source: cell.build.image.source.clone(),
            diagnostics: Vec::new(),
            report,
        });
        if let Some(err) = outcome {
            return Err(AutomationError::InvalidState {
                reason: format!("the program failed: {}", err.message),
            });
        }
        if started.elapsed().as_secs_f64() > request.timeout_s {
            return Err(AutomationError::InvalidState {
                reason: format!(
                    "simulation exceeded the {:.1} s wall-clock budget",
                    request.timeout_s
                ),
            });
        }
        Ok(out)
    }

    /// World pose of an imported cell's target or work object by name.
    fn cell_pose(&self, id: &EntityId) -> Option<Result<station_model::scene::Pose>> {
        let cell = self.state.cell.as_ref()?;
        if let Some(t) = cell.build.target_by_name(&id.0) {
            let pose = cell.build.targets.get(t).and_then(|t| t.world);
            return Some(pose.ok_or_else(|| AutomationError::InvalidState {
                reason: format!("target '{id}' is in a work object that cannot be placed"),
            }));
        }
        let frame = cell
            .build
            .frames
            .iter()
            .find(|f| f.name.eq_ignore_ascii_case(&id.0))?;
        Some(Ok(frame.world))
    }

    fn resolve(&self, id: &EntityId) -> Result<station_model::scene::ObjectId> {
        match self.state.object_by_name(&id.0) {
            Ok(obj) => Ok(obj),
            Err(0) => Err(unknown(id)),
            Err(n) => Err(AutomationError::InvalidState {
                reason: format!(
                    "{n} objects are named '{id}' — rename them until names are unique \
                     before driving by name"
                ),
            }),
        }
    }
}

impl AutomationHook for AppAutomation {
    fn load_station(&mut self, path: &Path) -> Result<()> {
        // A folder or `.tar` is a controller backup: open it as a cell.
        if crate::state::is_backup_path(path) {
            self.state
                .import_backup(path)
                .map_err(|e| AutomationError::StationLoad {
                    path: path.to_path_buf(),
                    reason: e.to_string(),
                })?;
            self.last_sim = None;
            return Ok(());
        }
        let mut state =
            crate::archive::load_file(path).map_err(|e| AutomationError::StationLoad {
                path: path.to_path_buf(),
                reason: e.to_string(),
            })?;
        state.station_path = Some(path.to_path_buf());
        self.state = state;
        self.last_sim = None;
        Ok(())
    }

    fn perform(&mut self, op: StationOp) -> Result<()> {
        match op {
            StationOp::Select { id } => {
                let obj = self.resolve(&id)?;
                self.state.selected = Some(obj);
                Ok(())
            }
            StationOp::SetEntityPose { id, pose } => {
                // A target of an imported cell (no station object by that
                // name): the edit is a patch of its declaration.
                if self.state.object_by_name(&id.0) == Err(0)
                    && let Some(cell) = &mut self.state.cell
                    && let Some(target) = cell.build.target_by_name(&id.0)
                {
                    let world = pose_in(&pose).map_err(|reason| AutomationError::InvalidState {
                        reason: format!("cannot set the pose of '{id}': {reason}"),
                    })?;
                    return cell.set_target_world(target, world).map_err(|e| {
                        AutomationError::InvalidState {
                            reason: format!("cannot move target '{id}': {e}"),
                        }
                    });
                }
                // A station target (no object by that name): it stays in its
                // work object.
                if self.state.object_by_name(&id.0) == Err(0)
                    && let Some(target) = self.state.target_by_name(&id.0)
                {
                    let world = pose_in(&pose).map_err(|reason| AutomationError::InvalidState {
                        reason: format!("cannot set the pose of '{id}': {reason}"),
                    })?;
                    if self.state.set_station_target_world(target, world) {
                        return Ok(());
                    }
                    return Err(AutomationError::InvalidState {
                        reason: format!("target '{id}' references a missing frame"),
                    });
                }
                let obj = self.resolve(&id)?;
                if self.state.station.object(obj).map(|o| o.kind)
                    == Some(station_model::scene::ObjectKind::RobotLink)
                {
                    return Err(AutomationError::InvalidState {
                        reason: format!(
                            "'{id}' is a robot link; its pose is driven by the joint \
                             values — use SetJointValues on the robot instead"
                        ),
                    });
                }
                let world = pose_in(&pose).map_err(|reason| AutomationError::InvalidState {
                    reason: format!("cannot set the pose of '{id}': {reason}"),
                })?;
                // The op speaks world coordinates; re-express as a local pose
                // under the object's parent.
                let parent_world = self
                    .state
                    .station
                    .object(obj)
                    .and_then(|o| o.parent)
                    .and_then(|p| self.state.station.world_pose(p))
                    .unwrap_or(station_model::scene::Pose::IDENTITY);
                // As one undo step, like a drag in the view.
                self.state
                    .set_object_pose(obj, parent_world.inverse().compose(world));
                Ok(())
            }
            StationOp::SetJointValues { id, joints } => {
                let obj = self.resolve(&id)?;
                let Some(robot) = &mut self.state.robot else {
                    return Err(AutomationError::InvalidState {
                        reason: "the station has no robot".to_owned(),
                    });
                };
                if robot.base != obj {
                    return Err(AutomationError::InvalidState {
                        reason: format!("'{id}' is not a mechanism; jog the robot base object"),
                    });
                }
                if joints.0.len() != 6 {
                    return Err(AutomationError::InvalidState {
                        reason: format!("'{id}' has 6 joints, got {} values", joints.0.len()),
                    });
                }
                let mut values = [0.0; 6];
                for (i, deg) in joints.0.iter().enumerate() {
                    let rad = deg.to_radians();
                    if !rad.is_finite() || !robot.model.limits[i].contains(rad) {
                        return Err(AutomationError::InvalidState {
                            reason: format!(
                                "axis {} value {deg}° is outside its working range",
                                i + 1
                            ),
                        });
                    }
                    values[i] = rad;
                }
                robot.set_joints(&mut self.state.station, values);
                Ok(())
            }
            StationOp::SetSignal { .. } => Err(unsupported("signal forcing", "M4")),
            _ => Err(unsupported("this station operation", "a later milestone")),
        }
    }

    fn build_program(&mut self) -> Result<BuildReport> {
        if let Some(cell) = &self.state.cell {
            // The cell rebuilds on every edit; report its current build,
            // located in the cell's own files.
            return Ok(BuildReport {
                success: cell.build.is_clean(),
                diagnostics: cell
                    .build
                    .diagnostics
                    .iter()
                    .map(|d| format!("{}: {}: {}", d.severity, cell.describe_at(d.at), d.message))
                    .collect(),
            });
        }
        let built = program::build(
            &self.state.station,
            self.state.robot.as_ref(),
            &self.state.program,
        )
        .map_err(|e| AutomationError::InvalidState {
            reason: e.to_string(),
        })?;
        Ok(BuildReport {
            success: built.is_clean(),
            diagnostics: built
                .diagnostics
                .iter()
                .map(|d| format!("{}: {}", d.severity, d.message))
                .collect(),
        })
    }

    fn simulate(&mut self, request: &SimulationRequest) -> Result<SimulationReport> {
        if self.state.cell.is_some() {
            return self.simulate_cell(request);
        }
        if !request.entry.eq_ignore_ascii_case("main") {
            return Err(AutomationError::InvalidState {
                reason: format!(
                    "unknown entry '{}' — the station program's entry is 'main'",
                    request.entry
                ),
            });
        }
        let Some(robot) = self.state.robot.as_ref() else {
            return Err(AutomationError::InvalidState {
                reason: "the station has no robot to simulate with".to_owned(),
            });
        };
        let started = std::time::Instant::now();
        let sim =
            program::simulate(&self.state.station, robot, &self.state.program).map_err(|e| {
                AutomationError::InvalidState {
                    reason: format!("simulation could not start: {e}"),
                }
            })?;
        let report = &sim.report;
        let outcome = report.error.clone();
        let robot_name = self
            .state
            .station
            .object(robot.base)
            .map_or_else(|| "robot".to_owned(), |o| o.name.clone());
        let out = report_out(robot_name, report);
        // Drive the station robot to the end state, as a real run would.
        if let Some(robot) = &mut self.state.robot {
            robot.set_joints(&mut self.state.station, report.final_joints);
        }
        self.last_sim = Some(sim);
        if let Some(err) = outcome {
            return Err(AutomationError::InvalidState {
                reason: format!("the program failed: {}", err.message),
            });
        }
        if started.elapsed().as_secs_f64() > request.timeout_s {
            return Err(AutomationError::InvalidState {
                reason: format!(
                    "simulation exceeded the {:.1} s wall-clock budget",
                    request.timeout_s
                ),
            });
        }
        Ok(out)
    }

    fn probe(&self, probe: &Probe) -> Result<ProbeValue> {
        match probe {
            Probe::EntityList => {
                let mut names: Vec<EntityId> = self
                    .state
                    .station
                    .objects()
                    .iter()
                    .map(|o| EntityId(o.name.clone()))
                    .collect();
                names.extend(
                    self.state
                        .station
                        .targets()
                        .iter()
                        .map(|t| EntityId(t.name.clone())),
                );
                // An imported cell's work objects, then its targets.
                if let Some(cell) = &self.state.cell {
                    names.extend(cell.build.frames.iter().map(|f| EntityId(f.name.clone())));
                    names.extend(cell.build.targets.iter().map(|t| EntityId(t.name.clone())));
                }
                Ok(ProbeValue::Entities(names))
            }
            Probe::EntityPose(id) => {
                // Objects first; a target with the name answers otherwise.
                if let Ok(obj) = self.resolve(id) {
                    let pose = self.state.station.world_pose(obj).ok_or_else(|| {
                        AutomationError::InvalidState {
                            reason: format!("'{id}' has no resolvable world pose"),
                        }
                    })?;
                    return Ok(ProbeValue::Pose(pose_out(pose)));
                }
                if let Some(t) = self.state.target_by_name(&id.0) {
                    let pose = self.state.station.target_world_pose(t).ok_or_else(|| {
                        AutomationError::InvalidState {
                            reason: format!("target '{id}' references a missing frame"),
                        }
                    })?;
                    return Ok(ProbeValue::Pose(pose_out(pose)));
                }
                match self.cell_pose(id) {
                    Some(pose) => Ok(ProbeValue::Pose(pose_out(pose?))),
                    None => Err(unknown(id)),
                }
            }
            Probe::JointState(id) => {
                let obj = self.resolve(id)?;
                let Some(robot) = &self.state.robot else {
                    return Err(AutomationError::InvalidState {
                        reason: "the station has no robot".to_owned(),
                    });
                };
                if robot.base != obj {
                    return Err(AutomationError::InvalidState {
                        reason: format!("'{id}' is not a mechanism"),
                    });
                }
                Ok(ProbeValue::Joints(automation_api::JointValues(
                    robot.joints.iter().map(|j| j.to_degrees()).collect(),
                )))
            }
            Probe::Signal(name) => {
                let Some(sim) = &self.last_sim else {
                    return Err(AutomationError::InvalidState {
                        reason: "no simulation has run yet — call simulate first".to_owned(),
                    });
                };
                let last = sim
                    .report
                    .io_trace
                    .iter()
                    .rev()
                    .find(|e| e.name.eq_ignore_ascii_case(name));
                match last {
                    Some(e) => Ok(ProbeValue::Signal(signal_out(e.value))),
                    None => Err(AutomationError::InvalidState {
                        reason: format!("the last run never drove a signal named '{name}'"),
                    }),
                }
            }
            Probe::ExecutionLog => {
                let Some(sim) = &self.last_sim else {
                    return Err(AutomationError::InvalidState {
                        reason: "no simulation has run yet — call simulate first".to_owned(),
                    });
                };
                Ok(ProbeValue::Log(sim.report.log.clone()))
            }
            _ => Err(unsupported("this probe", "a later milestone")),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn every_refusal_is_actionable() {
        let mut app = AppAutomation::default();
        let err = app
            .load_station(Path::new("does-not-exist.ostation"))
            .unwrap_err();
        assert!(err.to_string().contains("does-not-exist"), "got: {err}");
        // An empty default station: the program has no rows, no robot.
        let err = app.build_program().unwrap_err();
        assert!(err.to_string().contains("no moves"), "got: {err}");
        let err = app
            .simulate(&SimulationRequest {
                entry: "main".to_owned(),
                timeout_s: 1.0,
            })
            .unwrap_err();
        assert!(err.to_string().contains("no robot"), "got: {err}");
        // Probes that need a run say so.
        let err = app.probe(&Probe::ExecutionLog).unwrap_err();
        assert!(err.to_string().contains("simulate first"), "got: {err}");
    }

    #[test]
    fn hook_is_usable_as_trait_object() {
        let hook: Box<dyn AutomationHook> = Box::<AppAutomation>::default();
        drop(hook);
    }

    #[test]
    fn select_and_pose_probe_drive_the_real_state() {
        let mut app = AppAutomation::new(AppState::demo());
        app.perform(StationOp::Select {
            id: EntityId("Plate".to_owned()),
        })
        .unwrap();
        assert!(app.state.selected.is_some());

        let err = app
            .perform(StationOp::Select {
                id: EntityId("nope".to_owned()),
            })
            .unwrap_err();
        assert!(err.to_string().contains("nope"), "got: {err}");

        // Target poses resolve through their work object.
        let got = app
            .probe(&Probe::EntityPose(EntityId("Target_10".to_owned())))
            .unwrap();
        match got {
            ProbeValue::Pose(p) => {
                assert_eq!(p.translation_mm, [1500.0, -50.0, 730.0]);
                // The tool points straight down into the plate: the
                // robtarget orientation [0, 1, 0, 0].
                let [w, x, y, z] = p.rotation_wxyz;
                assert!(
                    w.abs() < 1e-12 && (x - 1.0).abs() < 1e-12,
                    "{:?}",
                    p.rotation_wxyz
                );
                assert!(y.abs() < 1e-12 && z.abs() < 1e-12);
            }
            other => panic!("expected a pose, got {other:?}"),
        }
    }

    #[test]
    fn set_entity_pose_round_trips_through_the_probe() {
        let mut app = AppAutomation::new(AppState::demo());
        let id = EntityId("Plate".to_owned());
        let want = Pose {
            translation_mm: [10.0, 20.0, 30.0],
            // 90° about Z: w = cos(45°), z = sin(45°).
            rotation_wxyz: [
                std::f64::consts::FRAC_1_SQRT_2,
                0.0,
                0.0,
                std::f64::consts::FRAC_1_SQRT_2,
            ],
        };
        app.perform(StationOp::SetEntityPose {
            id: id.clone(),
            pose: want,
        })
        .unwrap();
        let got = app.probe(&Probe::EntityPose(id.clone())).unwrap();
        match got {
            ProbeValue::Pose(p) => {
                for (a, b) in p.translation_mm.iter().zip(want.translation_mm) {
                    assert!((a - b).abs() < 1e-9);
                }
                for (a, b) in p.rotation_wxyz.iter().zip(want.rotation_wxyz) {
                    assert!((a - b).abs() < 1e-9);
                }
            }
            other => panic!("expected a pose, got {other:?}"),
        }

        // A garbage quaternion is refused with an actionable message.
        let err = app
            .perform(StationOp::SetEntityPose {
                id,
                pose: Pose {
                    translation_mm: [0.0; 3],
                    rotation_wxyz: [0.0; 4],
                },
            })
            .unwrap_err();
        assert!(err.to_string().contains("quaternion"), "got: {err}");
    }

    #[test]
    fn a_station_target_moves_through_the_hook_and_keeps_its_work_object() {
        let mut app = AppAutomation::new(AppState::demo());
        let id = EntityId("Target_20".to_owned());
        let ProbeValue::Pose(mut pose) = app.probe(&Probe::EntityPose(id.clone())).unwrap() else {
            panic!("EntityPose answered with the wrong variant");
        };
        let t = app.state.target_by_name("Target_20").unwrap();
        let frame = app
            .state
            .station
            .targets()
            .iter()
            .find(|x| x.id == t)
            .unwrap()
            .frame;
        pose.translation_mm[2] += 7.5;
        app.perform(StationOp::SetEntityPose {
            id: id.clone(),
            pose,
        })
        .unwrap();
        let ProbeValue::Pose(back) = app.probe(&Probe::EntityPose(id)).unwrap() else {
            panic!("EntityPose answered with the wrong variant");
        };
        for (a, b) in back.translation_mm.iter().zip(pose.translation_mm) {
            assert!((a - b).abs() < 1e-9);
        }
        let after = app.state.station.targets().iter().find(|x| x.id == t);
        assert_eq!(after.unwrap().frame, frame, "still in its work object");
        // The generated program follows the target.
        assert!(app.build_program().unwrap().success);
    }

    #[test]
    fn entity_list_covers_objects_and_targets() {
        let app = AppAutomation::new(AppState::demo());
        let ProbeValue::Entities(list) = app.probe(&Probe::EntityList).unwrap() else {
            panic!("expected an entity list");
        };
        let names: Vec<&str> = list.iter().map(|e| e.0.as_str()).collect();
        assert_eq!(
            names,
            [
                "Table",
                "Plate",
                "wobj_plate",
                "IRB4600",
                "IRB4600_link1",
                "IRB4600_link2",
                "IRB4600_link3",
                "IRB4600_link4",
                "IRB4600_link5",
                "IRB4600_link6",
                "Target_10",
                "Target_20",
                "Target_30",
                "Target_40",
            ]
        );
    }

    #[test]
    fn build_and_simulate_run_the_demo_program_through_the_hook() {
        let mut app = AppAutomation::new(AppState::demo());
        let built = app.build_program().unwrap();
        assert!(built.success, "diagnostics: {:?}", built.diagnostics);
        assert!(built.diagnostics.is_empty(), "{:?}", built.diagnostics);

        let report = app
            .simulate(&SimulationRequest {
                entry: "main".to_owned(),
                timeout_s: 30.0,
            })
            .unwrap();
        assert!(report.cycle_time_s > 0.0);
        assert_eq!(report.final_joints.len(), 1);
        assert_eq!(report.final_joints[0].0, EntityId("IRB4600".to_owned()));
        assert_eq!(report.final_joints[0].1.0.len(), 6);
        assert!(report.io_trace.is_empty());
        assert!(report.log.iter().any(|l| l.contains("MoveL Target_20")));
        assert!(report.log.iter().any(|l| l.contains("MoveC Target_40")));

        // The station robot was driven to the end state.
        match app
            .probe(&Probe::JointState(EntityId("IRB4600".to_owned())))
            .unwrap()
        {
            ProbeValue::Joints(j) => {
                for (got, want) in j.0.iter().zip(&report.final_joints[0].1.0) {
                    assert!((got - want).abs() < 1e-9);
                }
            }
            other => panic!("expected joints, got {other:?}"),
        }

        // The log probe replays the run's log; the signal probe is honest
        // about a signal the program never drove.
        match app.probe(&Probe::ExecutionLog).unwrap() {
            ProbeValue::Log(log) => assert_eq!(log, report.log),
            other => panic!("expected a log, got {other:?}"),
        }
        let err = app.probe(&Probe::Signal("do_weld".to_owned())).unwrap_err();
        assert!(err.to_string().contains("never drove"), "got: {err}");

        // A wrong entry name is refused with the real entry named.
        let err = app
            .simulate(&SimulationRequest {
                entry: "startup".to_owned(),
                timeout_s: 30.0,
            })
            .unwrap_err();
        assert!(err.to_string().contains("'main'"), "got: {err}");
    }

    #[test]
    fn load_station_through_the_hook_restores_the_simulation() {
        let dir =
            std::env::temp_dir().join(format!("openstation-hook-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("demo.ostation");
        crate::archive::save_file(&AppState::demo(), &path).unwrap();

        let mut app = AppAutomation::default();
        app.load_station(&path).unwrap();
        assert_eq!(app.state.station.targets().len(), 4);
        let report = app
            .simulate(&SimulationRequest {
                entry: "main".to_owned(),
                timeout_s: 30.0,
            })
            .unwrap();

        // Deterministic: the loaded station runs the identical program.
        let direct = AppState::demo();
        let robot = direct.robot.as_ref().unwrap();
        let sim = crate::program::simulate(&direct.station, robot, &direct.program).unwrap();
        assert_eq!(report.log, sim.report.log);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn jog_round_trips_through_the_hook() {
        let mut app = AppAutomation::new(AppState::demo());
        let robot = EntityId("IRB4600".to_owned());
        let want = vec![10.0, 20.0, -30.0, 40.0, 50.0, 60.0];
        app.perform(StationOp::SetJointValues {
            id: robot.clone(),
            joints: automation_api::JointValues(want.clone()),
        })
        .unwrap();
        match app.probe(&Probe::JointState(robot.clone())).unwrap() {
            ProbeValue::Joints(j) => {
                assert_eq!(j.0.len(), 6);
                for (a, b) in j.0.iter().zip(want.iter()) {
                    assert!((a - b).abs() < 1e-9, "{:?}", j.0);
                }
            }
            other => panic!("expected joints, got {other:?}"),
        }

        // Out-of-range and wrong-arity jogs are refused with the axis named.
        let err = app
            .perform(StationOp::SetJointValues {
                id: robot.clone(),
                joints: automation_api::JointValues(vec![0.0, 0.0, 80.0, 0.0, 0.0, 0.0]),
            })
            .unwrap_err();
        assert!(err.to_string().contains("axis 3"), "got: {err}");
        let err = app
            .perform(StationOp::SetJointValues {
                id: robot.clone(),
                joints: automation_api::JointValues(vec![0.0; 4]),
            })
            .unwrap_err();
        assert!(err.to_string().contains("6 joints"), "got: {err}");

        // A link's pose is FK-driven: direct posing is refused.
        let err = app
            .perform(StationOp::SetEntityPose {
                id: EntityId("IRB4600_link2".to_owned()),
                pose: Pose {
                    translation_mm: [0.0; 3],
                    rotation_wxyz: [1.0, 0.0, 0.0, 0.0],
                },
            })
            .unwrap_err();
        assert!(err.to_string().contains("robot link"), "got: {err}");

        // A non-mechanism cannot be jogged.
        let err = app
            .perform(StationOp::SetJointValues {
                id: EntityId("Table".to_owned()),
                joints: automation_api::JointValues(vec![0.0; 6]),
            })
            .unwrap_err();
        assert!(err.to_string().contains("not a mechanism"), "got: {err}");
    }
}
