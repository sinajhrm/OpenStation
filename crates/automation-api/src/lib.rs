//! Application-automation facade — the test hook required by M0.
//!
//! # Contract
//!
//! The application shell (the UI crate, once ADR-001 is approved) implements
//! [`AutomationHook`]; the E2E harness drives the *real* application through
//! it: load a station, perform scripted station operations, build programs,
//! run simulations, and read state back for assertions
//! (`docs/testing.md`, `docs/architecture.md` "Test-automation hook").
//!
//! Design rules:
//!
//! - **Headless-capable.** Nothing in this crate may depend on a window, a
//!   GPU, or any rendering type. Assertions are over *domain* state (poses,
//!   signals, logs, files) — never over pixels.
//! - **Dependency direction.** This crate depends on nothing else in the
//!   workspace. The UI crate implements the trait by delegating to the domain
//!   crates; domain crates never depend on this crate.
//! - **Explicit units.** Field names carry units (`_mm`, `_deg`, `_s`) so a
//!   scenario can never misread a number.
//!
//! The vocabulary of operations and probes deliberately starts small and is
//! `#[non_exhaustive]`: each milestone extends it with the operations its E2E
//! scenarios need (M2: station/3D ops; M4: simulation; M5: visual
//! programming; M6: transfer; M7: backup).
//!
//! # Stability
//!
//! v0, designed in M0 ahead of its first real consumer (M2's E2E suite).
//! Until M2 locks it, surface changes go through `docs/decisions.md`.
//! M2 added, without changing anything that existed (ADR-002 addendum):
//! display operations and probes ([`DisplayChange`], [`DisplayReport`]),
//! the snap mode ([`SnapStyle`]) and placing a target where a ray meets a
//! surface ([`StationOp::PlaceTargetOnRay`]).
//! Traceability: [`SimulationReport`] mirrors the north-star assertions
//! (`docs/north-star.md`): final joint state, ordered I/O trace, cycle time,
//! deterministic execution log.

use std::fmt;
use std::path::{Path, PathBuf};

/// Identifies an entity in the loaded station (robot, tool, work object,
/// fixture, signal, …). Stable across a session; assigned by the station
/// model.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntityId(pub String);

impl fmt::Display for EntityId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A rigid-body pose: translation in millimetres, rotation as a unit
/// quaternion in scalar-first (w, x, y, z) order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// Translation (x, y, z) in millimetres.
    pub translation_mm: [f64; 3],
    /// Rotation as a unit quaternion (w, x, y, z).
    pub rotation_wxyz: [f64; 4],
}

/// A mechanism's joint values in joint order; degrees for revolute joints,
/// millimetres for prismatic joints (which of the two each joint is, the
/// mechanism definition says).
#[derive(Debug, Clone, PartialEq)]
pub struct JointValues(pub Vec<f64>);

/// A digital or analog signal value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SignalValue {
    /// Digital signal state.
    Digital(bool),
    /// Analog signal level.
    Analog(f64),
}

/// How an object's geometry is displayed (the station's display modes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DisplayStyle {
    /// Filled, lit surfaces.
    Shaded,
    /// Filled surfaces with their edges drawn over them.
    ShadedEdges,
    /// Edges only.
    Wireframe,
    /// Vertices only.
    Points,
    /// The bounding box in place of the geometry.
    BoundingBox,
}

/// One change to how an object is displayed.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum DisplayChange {
    /// Its own display mode (a global mode, when one is set, still decides
    /// what is drawn).
    Mode(DisplayStyle),
    /// Shown (`true`) or hidden.
    Visible(bool),
    /// Opacity, 0 (invisible) to 1 (solid).
    Opacity(f64),
    /// Colour as linear (not gamma-encoded) red, green, blue, each 0 to 1.
    ColorRgbLinear([f64; 3]),
}

/// Where on the picked geometry a placed target lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SnapStyle {
    /// The nearest corner of the face under the hit.
    Vertex,
    /// The midpoint of the nearest edge of the face under the hit.
    EdgeMidpoint,
    /// The centre of the face under the hit.
    FaceOrigin,
    /// The exact centre of the nearest circular edge (exact CAD parts).
    CircleCentre,
    /// The hit point itself.
    Free,
}

/// What is drawn for an object: the draw decision the renderer follows, as
/// domain data. Never pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DrawnAs {
    /// Nothing is drawn: the object is hidden.
    pub hidden: bool,
    /// Filled surfaces are drawn.
    pub fill: bool,
    /// Edges are drawn.
    pub edges: bool,
    /// Vertices are drawn as points.
    pub points: bool,
    /// The bounding box is drawn in place of the geometry.
    pub bounding_box: bool,
    /// The geometry is drawn see-through (blended).
    pub transparent: bool,
}

/// An object's display state — the answer to [`Probe::Display`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayReport {
    /// The object's own display mode.
    pub own_mode: DisplayStyle,
    /// The mode it is drawn in: the global mode when one is set, else its
    /// own.
    pub effective_mode: DisplayStyle,
    /// Shown (`true`) or hidden.
    pub visible: bool,
    /// Opacity, 0 (invisible) to 1 (solid).
    pub opacity: f64,
    /// Colour as linear red, green, blue, each 0 to 1.
    pub color_rgb_linear: [f64; 3],
    /// What is drawn for it now.
    pub drawn: DrawnAs,
}

/// A scripted operation performed on the loaded station — the "user action"
/// side of an E2E scenario's `WHEN`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum StationOp {
    /// Move an entity to an absolute pose in world coordinates.
    SetEntityPose {
        /// Entity to move.
        id: EntityId,
        /// New world pose.
        pose: Pose,
    },
    /// Jog a mechanism to the given joint values.
    SetJointValues {
        /// Mechanism to jog.
        id: EntityId,
        /// Target joint values.
        joints: JointValues,
    },
    /// Force a signal to a value (simulated I/O only).
    SetSignal {
        /// Signal name as defined in the station.
        name: String,
        /// Value to force.
        value: SignalValue,
    },
    /// Select an entity, as a user click would.
    Select {
        /// Entity to select.
        id: EntityId,
    },
    /// Change how one object is displayed (one undo step in the
    /// application).
    SetDisplay {
        /// The object.
        id: EntityId,
        /// What changes.
        change: DisplayChange,
    },
    /// Draw every object in one display mode, whatever its own; `None`
    /// goes back to each object's own mode.
    SetGlobalDisplay {
        /// The mode for every object, or `None`.
        mode: Option<DisplayStyle>,
    },
    /// Choose where a placed target lands on the geometry under it.
    SetSnapMode {
        /// The snap mode.
        mode: SnapStyle,
    },
    /// Cast a ray and place a target where the current snap mode puts it
    /// on the first visible surface the ray meets, as a click with the
    /// target-placing tool does.
    PlaceTargetOnRay {
        /// The new target's name; `None` takes the next free default name.
        name: Option<String>,
        /// Ray origin in world coordinates, millimetres.
        origin_mm: [f64; 3],
        /// Ray direction in world coordinates; it need not be unit length.
        direction: [f64; 3],
    },
}

/// A read-only query over application state — the "assertion" side of an E2E
/// scenario's `THEN`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Probe {
    /// Current world pose of an entity.
    EntityPose(EntityId),
    /// Current joint values of a mechanism.
    JointState(EntityId),
    /// Current value of a signal.
    Signal(String),
    /// The execution log accumulated so far (deterministic ordering).
    ExecutionLog,
    /// Names of all entities currently in the station.
    EntityList,
    /// How an object is displayed and what is drawn for it.
    Display(EntityId),
    /// The global display mode, if one is set.
    GlobalDisplay,
}

/// The answer to a [`Probe`]; variants correspond one-to-one.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ProbeValue {
    /// Answer to [`Probe::EntityPose`].
    Pose(Pose),
    /// Answer to [`Probe::JointState`].
    Joints(JointValues),
    /// Answer to [`Probe::Signal`].
    Signal(SignalValue),
    /// Answer to [`Probe::ExecutionLog`]: one entry per line, in order.
    Log(Vec<String>),
    /// Answer to [`Probe::EntityList`].
    Entities(Vec<EntityId>),
    /// Answer to [`Probe::Display`].
    Display(DisplayReport),
    /// Answer to [`Probe::GlobalDisplay`]: `None` when every object is
    /// drawn in its own mode.
    GlobalDisplay(Option<DisplayStyle>),
}

/// How a simulation run should be executed.
#[derive(Debug, Clone, PartialEq)]
pub struct SimulationRequest {
    /// Task / entry point to run (RAPID task name once M4 lands).
    pub entry: String,
    /// Hard wall-clock cap; a run exceeding it fails the scenario.
    pub timeout_s: f64,
}

/// What a finished simulation run reports — mirrors the north-star
/// assertions (`docs/north-star.md`).
#[derive(Debug, Clone, PartialEq)]
pub struct SimulationReport {
    /// Final joint values of every mechanism, keyed by entity id.
    pub final_joints: Vec<(EntityId, JointValues)>,
    /// Ordered I/O trace: (virtual time in seconds, signal name, value).
    pub io_trace: Vec<(f64, String, SignalValue)>,
    /// Total cycle time in virtual seconds.
    pub cycle_time_s: f64,
    /// Complete execution log, deterministic across runs.
    pub log: Vec<String>,
}

/// Outcome of building the loaded station's program sources.
#[derive(Debug, Clone, PartialEq)]
pub struct BuildReport {
    /// True when the program compiled to IR with no errors.
    pub success: bool,
    /// Human-readable diagnostics (empty on a clean build).
    pub diagnostics: Vec<String>,
}

/// Errors surfaced through the automation facade.
///
/// Messages must meet the actionability bar in `docs/conventions.md`.
#[derive(Debug)]
#[non_exhaustive]
pub enum AutomationError {
    /// A station file could not be loaded.
    StationLoad {
        /// File that failed to load.
        path: PathBuf,
        /// What went wrong and what to do about it.
        reason: String,
    },
    /// The requested entity does not exist in the loaded station.
    UnknownEntity {
        /// The id that resolved to nothing.
        id: EntityId,
    },
    /// The operation is not valid in the current application state.
    InvalidState {
        /// Why, and which state would be valid.
        reason: String,
    },
    /// The program build failed; see the diagnostics.
    BuildFailed {
        /// Compiler diagnostics, one per entry.
        diagnostics: Vec<String>,
    },
    /// The capability is not implemented at the current milestone.
    Unsupported {
        /// Which capability, and the milestone that delivers it.
        feature: String,
    },
}

impl fmt::Display for AutomationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::StationLoad { path, reason } => {
                write!(
                    f,
                    "station '{}' could not be loaded: {reason}",
                    path.display()
                )
            }
            Self::UnknownEntity { id } => {
                write!(f, "entity '{id}' does not exist in the loaded station")
            }
            Self::InvalidState { reason } => {
                write!(f, "operation not valid in the current state: {reason}")
            }
            Self::BuildFailed { diagnostics } => {
                write!(
                    f,
                    "program build failed with {} diagnostic(s)",
                    diagnostics.len()
                )
            }
            Self::Unsupported { feature } => {
                write!(f, "not supported yet: {feature}")
            }
        }
    }
}

impl std::error::Error for AutomationError {}

/// Result alias for all facade calls.
pub type Result<T> = std::result::Result<T, AutomationError>;

/// The application-automation facade.
///
/// Implemented by the application shell; driven by the E2E harness. Every
/// user-facing feature must be reachable through this trait well enough for
/// its E2E scenario to run headless on CI (`docs/testing.md`).
pub trait AutomationHook {
    /// Load a station archive from disk, replacing any loaded station.
    fn load_station(&mut self, path: &Path) -> Result<()>;

    /// Perform one scripted station operation.
    fn perform(&mut self, op: StationOp) -> Result<()>;

    /// Build the loaded station's program sources into executable form (IR).
    fn build_program(&mut self) -> Result<BuildReport>;

    /// Run a simulation to completion (or timeout) and report the results.
    fn simulate(&mut self, request: &SimulationRequest) -> Result<SimulationReport>;

    /// Read application state for an assertion.
    fn probe(&self, probe: &Probe) -> Result<ProbeValue>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A minimal in-memory implementation proving the trait is implementable
    /// and object-safe with zero domain dependencies.
    #[derive(Default)]
    struct FakeApp {
        station_loaded: bool,
        signals: Vec<(String, SignalValue)>,
    }

    impl AutomationHook for FakeApp {
        fn load_station(&mut self, path: &Path) -> Result<()> {
            if path.as_os_str().is_empty() {
                return Err(AutomationError::StationLoad {
                    path: path.to_path_buf(),
                    reason: "empty path — pass a .station archive".to_owned(),
                });
            }
            self.station_loaded = true;
            Ok(())
        }

        fn perform(&mut self, op: StationOp) -> Result<()> {
            if !self.station_loaded {
                return Err(AutomationError::InvalidState {
                    reason: "no station loaded — call load_station first".to_owned(),
                });
            }
            if let StationOp::SetSignal { name, value } = op {
                self.signals.push((name, value));
            }
            Ok(())
        }

        fn build_program(&mut self) -> Result<BuildReport> {
            Err(AutomationError::Unsupported {
                feature: "program build (lands in M1/M4)".to_owned(),
            })
        }

        fn simulate(&mut self, _request: &SimulationRequest) -> Result<SimulationReport> {
            Err(AutomationError::Unsupported {
                feature: "simulation (lands in M4)".to_owned(),
            })
        }

        fn probe(&self, probe: &Probe) -> Result<ProbeValue> {
            match probe {
                Probe::Signal(name) => self
                    .signals
                    .iter()
                    .rev()
                    .find(|(n, _)| n == name)
                    .map(|(_, v)| ProbeValue::Signal(*v))
                    .ok_or_else(|| AutomationError::InvalidState {
                        reason: format!("signal '{name}' was never set"),
                    }),
                _ => Err(AutomationError::Unsupported {
                    feature: "probe kind (lands with its milestone)".to_owned(),
                }),
            }
        }
    }

    #[test]
    fn trait_is_object_safe() {
        let app: Box<dyn AutomationHook> = Box::new(FakeApp::default());
        drop(app);
    }

    #[test]
    fn scripted_flow_load_set_probe() {
        let mut app = FakeApp::default();
        app.load_station(Path::new("sample.station")).unwrap();
        app.perform(StationOp::SetSignal {
            name: "diGripperClosed".to_owned(),
            value: SignalValue::Digital(true),
        })
        .unwrap();
        let got = app
            .probe(&Probe::Signal("diGripperClosed".to_owned()))
            .unwrap();
        assert_eq!(got, ProbeValue::Signal(SignalValue::Digital(true)));
    }

    #[test]
    fn op_before_load_is_actionable_error() {
        let mut app = FakeApp::default();
        let err = app
            .perform(StationOp::Select {
                id: EntityId("robot1".to_owned()),
            })
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("load_station"), "unhelpful message: {msg}");
    }

    #[test]
    fn an_older_hook_answers_the_m2_vocabulary_without_a_change() {
        // The M2 additions are new variants of non-exhaustive enums: a hook
        // written before them (FakeApp is untouched) still compiles, and
        // says so for a probe it does not know.
        let mut app = FakeApp::default();
        app.load_station(Path::new("sample.station")).unwrap();
        let plate = EntityId("Plate".to_owned());
        for op in [
            StationOp::SetDisplay {
                id: plate.clone(),
                change: DisplayChange::Mode(DisplayStyle::Wireframe),
            },
            StationOp::SetGlobalDisplay { mode: None },
            StationOp::SetSnapMode {
                mode: SnapStyle::EdgeMidpoint,
            },
            StationOp::PlaceTargetOnRay {
                name: Some("p1".to_owned()),
                origin_mm: [0.0, 0.0, 1000.0],
                direction: [0.0, 0.0, -1.0],
            },
        ] {
            // Plain data: an operation can be kept, copied and compared.
            assert_eq!(op.clone(), op);
            app.perform(op).unwrap();
        }
        for probe in [Probe::Display(plate), Probe::GlobalDisplay] {
            let err = app.probe(&probe).unwrap_err();
            assert!(
                matches!(err, AutomationError::Unsupported { .. }),
                "{probe:?}: {err}"
            );
        }
        // The answers are plain data too.
        let drawn = DrawnAs {
            hidden: false,
            fill: true,
            edges: false,
            points: false,
            bounding_box: false,
            transparent: true,
        };
        let report = DisplayReport {
            own_mode: DisplayStyle::Shaded,
            effective_mode: DisplayStyle::Points,
            visible: true,
            opacity: 0.5,
            color_rgb_linear: [0.25, 0.5, 0.75],
            drawn,
        };
        assert_eq!(ProbeValue::Display(report), ProbeValue::Display(report));
        assert_ne!(
            ProbeValue::GlobalDisplay(Some(DisplayStyle::Points)),
            ProbeValue::GlobalDisplay(None)
        );
    }

    #[test]
    fn error_display_names_the_path() {
        let err = AutomationError::StationLoad {
            path: PathBuf::from("broken.station"),
            reason: "schema version 99 is newer than this build".to_owned(),
        };
        assert!(err.to_string().contains("broken.station"));
    }
}
