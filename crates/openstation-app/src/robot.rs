//! Robot instances in the station: approximate link geometry, and link
//! poses driven by `kine` forward kinematics.
//!
//! The link meshes are **visual approximations** — cylinders, frustums
//! and boxes proportioned after the dimension drawing (3HAC032885-001
//! rev AK p. 16: base 676×511, axis heights 495 / 1590 / 1765, wrist
//! center at 1445, flange face at 1580), not CAD. The kinematics
//! underneath (joint axes, limits, speeds) is the verified `kine` model;
//! only the cosmetic shells are approximate, which
//! `docs/milestones/m2-3d-station.md` allows when marked.

use glam::{Mat4, Vec3};
use kine::fk;
use kine::ik::{self, IkSolution};
use kine::model::RobotModel;
use station_model::mesh::Mesh;
use station_model::scene::{ObjectId, ObjectKind, Pose, Rgba, SceneError, Station};

/// ABB-style arm orange (cosmetic only).
const ARM_ORANGE: Rgba = Rgba([0.86, 0.36, 0.08, 1.0]);
/// Dark graphite for base and wrist (cosmetic only).
const GRAPHITE: Rgba = Rgba([0.24, 0.25, 0.28, 1.0]);

/// Tool grey (cosmetic only).
const TOOL_GREY: Rgba = Rgba([0.55, 0.58, 0.62, 1.0]);

/// A tool on the robot's flange: RAPID `tooldata` held by the robot
/// (3HAC050917-001 §3.86 layout: `robhold`, `tframe`, `tload`; the same
/// layout the toolchain decodes from backups).
#[derive(Debug, Clone, PartialEq)]
pub struct ToolDef {
    /// The data name (`tTorch`).
    pub name: String,
    /// The TCP and its orientation in the flange frame (mm).
    pub tframe: Pose,
    /// The tool's mass, kg.
    pub mass_kg: f64,
    /// Its centre of gravity in the flange frame, mm.
    pub cog: glam::DVec3,
}

impl Default for ToolDef {
    /// A straight torch: TCP 300 mm out along the flange's Z, 3 kg.
    fn default() -> Self {
        Self {
            name: "tTool".to_owned(),
            tframe: Pose::from_translation(glam::DVec3::new(0.0, 0.0, 300.0)),
            mass_kg: 3.0,
            cog: glam::DVec3::new(0.0, 0.0, 120.0),
        }
    }
}

impl ToolDef {
    /// Why this tool cannot be used, if it cannot: the name is not a RAPID
    /// identifier (kernel §2.3) or is `tool0`, the mass is not positive
    /// (OpenStation's rule), or a number is not finite.
    #[must_use]
    pub fn problem(&self) -> Option<String> {
        let name = self.name.trim();
        let ident = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && name.chars().count() <= 32;
        if !ident || name.eq_ignore_ascii_case("tool0") {
            return Some(format!(
                "'{name}' cannot name a tool: a letter, then letters, digits or _, at most 32, \
                 and not tool0"
            ));
        }
        if !(self.mass_kg.is_finite() && self.mass_kg > 0.0) {
            return Some("a tool needs a mass above 0 kg".to_owned());
        }
        let q = self.tframe.rotation;
        if !self.tframe.translation.is_finite()
            || !q.is_finite()
            || q.length_squared() < 1e-12
            || !self.cog.is_finite()
        {
            return Some("a tool's TCP and centre of gravity must be numbers".to_owned());
        }
        None
    }

    /// The RAPID declaration: `PERS tooldata name := [TRUE, [[x, y, z],
    /// [q1, q2, q3, q4]], [mass, [cx, cy, cz], [1, 0, 0, 0], 0, 0, 0]];`.
    #[must_use]
    pub fn rapid_decl(&self) -> String {
        let q = self.tframe.rotation.normalize();
        let n = |v: f64| crate::program::fmt_num(v);
        let t = self.tframe.translation;
        format!(
            "PERS tooldata {} := [TRUE, [[{}, {}, {}], [{}, {}, {}, {}]], [{}, [{}, {}, {}], [1, 0, 0, 0], 0, 0, 0]];",
            self.name.trim(),
            n(t.x),
            n(t.y),
            n(t.z),
            n(q.w),
            n(q.x),
            n(q.y),
            n(q.z),
            n(self.mass_kg),
            n(self.cog.x),
            n(self.cog.y),
            n(self.cog.z)
        )
    }

    /// A simple shape for the 3D view, in the flange frame: a mounting
    /// disc, a body out to near the TCP and a tapered tip on it, plus a
    /// small block marking the TCP's X direction. Cosmetic only.
    #[must_use]
    pub fn mesh(&self) -> Mesh {
        let tcp = self.tframe.translation.as_vec3();
        let len = tcp.length();
        let mut parts = vec![Mesh::capped_cylinder(
            Vec3::ZERO,
            Vec3::new(0.0, 0.0, 15.0),
            55.0,
            55.0,
            28,
        )];
        if len > 30.0 {
            let start = Vec3::new(0.0, 0.0, 15.0);
            let neck = start + (tcp - start) * 0.8;
            parts.push(Mesh::capped_cylinder(start, neck, 24.0, 20.0, 24));
            parts.push(Mesh::capped_cylinder(neck, tcp, 20.0, 3.0, 24));
        }
        merge(parts)
    }
}

/// A robot placed in the station: the `kine` model, its scene objects and
/// the current joint values.
#[derive(Clone)]
pub struct RobotInstance {
    /// The verified kinematic model.
    pub model: RobotModel,
    /// The base object (kind [`ObjectKind::Robot`]); posing it moves the
    /// whole robot.
    pub base: ObjectId,
    /// The six link objects, children of `base`, poses driven by FK.
    pub links: [ObjectId; 6],
    /// Current joint values (rad), axes 1–6.
    pub joints: [f64; 6],
    /// The tool on the flange; `None`: the flange itself (`tool0`).
    pub tool: Option<ToolDef>,
    /// The tool's 3D shape (kind [`ObjectKind::Tool`], a child of link 6).
    pub tool_object: Option<ObjectId>,
}

/// Why a robot move was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MoveError {
    /// The robot's base object vanished from the station.
    NoBase,
    /// The pose is geometrically out of reach.
    OutOfReach,
    /// Reachable, but no solution within the joint limits.
    OutsideLimits,
    /// The pose was not a finite rigid transform.
    InvalidPose,
}

impl std::fmt::Display for MoveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoBase => write!(f, "robot base is missing from the station"),
            Self::OutOfReach => write!(f, "out of reach"),
            Self::OutsideLimits => write!(f, "no configuration within joint limits"),
            Self::InvalidPose => write!(f, "pose is not a finite rigid transform"),
        }
    }
}

impl std::error::Error for MoveError {}

/// Merge shell parts into one mesh.
fn merge(parts: Vec<Mesh>) -> Mesh {
    let mut iter = parts.into_iter();
    let Some(mut mesh) = iter.next() else {
        return Mesh::cuboid(Vec3::ZERO, Vec3::ONE);
    };
    for part in iter {
        // A handful of shell parts cannot overflow u32 indices or produce
        // non-finite vertices; the error branch is unreachable.
        let _ = mesh.append_transformed(&part, Mat4::IDENTITY);
    }
    mesh
}

/// The seven visual shells (base + links 1–6), modeled at the zero pose in
/// robot-base coordinates, so [`fk::link_transforms`] poses them directly.
/// Anchor dimensions follow the p. 16 drawing (base 676×511, axis heights
/// 495 / 1590 / 1765, wrist at 1445, flange face at 1580); radii and
/// everything else are approximate shell.
#[allow(clippy::too_many_lines)]
fn link_shells() -> [Mesh; 7] {
    let b = |x0: f32, y0: f32, z0: f32, x1: f32, y1: f32, z1: f32| {
        Mesh::cuboid(Vec3::new(x0, y0, z0), Vec3::new(x1, y1, z1))
    };
    let cyl = |p0: [f32; 3], p1: [f32; 3], r: f32| {
        Mesh::capped_cylinder(Vec3::from(p0), Vec3::from(p1), r, r, 28)
    };
    let taper = |p0: [f32; 3], r0: f32, p1: [f32; 3], r1: f32| {
        Mesh::capped_cylinder(Vec3::from(p0), Vec3::from(p1), r0, r1, 28)
    };
    [
        // Base: foot casting + pedestal up to the axis-1 joint.
        merge(vec![
            b(-338.0, -255.5, 0.0, 338.0, 255.5, 120.0),
            taper([0.0, 0.0, 110.0], 240.0, [0.0, 0.0, 390.0], 195.0),
        ]),
        // Link 1 (turns about Z): turret + the axis-2 housing at
        // (175, 0, 495), bridged by a carrier block.
        merge(vec![
            cyl([0.0, 0.0, 385.0], [0.0, 0.0, 560.0], 185.0),
            cyl([175.0, -190.0, 495.0], [175.0, 190.0, 495.0], 140.0),
            b(-40.0, -165.0, 400.0, 300.0, 165.0, 585.0),
        ]),
        // Link 2 (swings about Y at z = 495): its own axis-2 hub, the
        // tapered lower arm, and the axis-3 hub.
        merge(vec![
            cyl([175.0, -155.0, 495.0], [175.0, 155.0, 495.0], 105.0),
            taper([175.0, 0.0, 495.0], 115.0, [175.0, 0.0, 1590.0], 90.0),
            cyl([175.0, -135.0, 1590.0], [175.0, 135.0, 1590.0], 95.0),
        ]),
        // Link 3 (about Y at z = 1590): elbow housing + riser to the
        // axis-4 line and the first piece of the tube.
        merge(vec![
            cyl([175.0, -150.0, 1590.0], [175.0, 150.0, 1590.0], 110.0),
            taper([175.0, 0.0, 1590.0], 100.0, [430.0, 0.0, 1765.0], 82.0),
            cyl([300.0, 0.0, 1765.0], [460.0, 0.0, 1765.0], 86.0),
        ]),
        // Link 4 (rolls about X): upper-arm tube + the wrist yoke fork.
        merge(vec![
            taper([430.0, 0.0, 1765.0], 84.0, [1350.0, 0.0, 1765.0], 66.0),
            b(1300.0, -98.0, 1705.0, 1452.0, -58.0, 1825.0),
            b(1300.0, 58.0, 1705.0, 1452.0, 98.0, 1825.0),
        ]),
        // Link 5 (bends about Y at the wrist (1445, 0, 1765)): tilting
        // drum between the fork arms + stub toward the flange.
        merge(vec![
            cyl([1445.0, -56.0, 1765.0], [1445.0, 56.0, 1765.0], 80.0),
            cyl([1445.0, 0.0, 1765.0], [1552.0, 0.0, 1765.0], 58.0),
        ]),
        // Link 6 (turns about X): hub + flange disc, face at x = 1580.
        merge(vec![
            cyl([1552.0, 0.0, 1765.0], [1566.0, 0.0, 1765.0], 45.0),
            cyl([1566.0, 0.0, 1765.0], [1580.0, 0.0, 1765.0], 62.5),
        ]),
    ]
}

/// Spawn an IRB 4600-40/2.55 at `base_pose`: one base object plus six link
/// children, ready to jog.
///
/// # Errors
/// [`SceneError`] if an object could not be added (practically unreachable:
/// all meshes are added first).
pub fn spawn_irb4600(station: &mut Station, base_pose: Pose) -> Result<RobotInstance, SceneError> {
    let model = RobotModel::irb4600_40_255();
    let mut shells = link_shells().into_iter();
    // `link_shells` always yields 7 meshes; the fallback is unreachable.
    let mut next_mesh = |st: &mut Station| {
        let mesh = shells
            .next()
            .unwrap_or_else(|| Mesh::cuboid(Vec3::ZERO, Vec3::ONE));
        st.add_mesh(mesh)
    };
    let base_mesh = next_mesh(station);
    let base = station.add_object("IRB4600", ObjectKind::Robot, base_pose, Some(base_mesh))?;
    if let Some(obj) = station.object_mut(base) {
        obj.display.color = GRAPHITE;
    }
    let mut links = [base; 6];
    for (i, link) in links.iter_mut().enumerate() {
        let mesh = next_mesh(station);
        let id = station.add_object(
            format!("IRB4600_link{}", i + 1),
            ObjectKind::RobotLink,
            Pose::IDENTITY,
            Some(mesh),
        )?;
        station.set_parent(id, Some(base))?;
        if let Some(obj) = station.object_mut(id) {
            obj.display.color = if i >= 4 { GRAPHITE } else { ARM_ORANGE };
        }
        *link = id;
    }
    let instance = RobotInstance {
        model,
        base,
        links,
        joints: [0.0; 6],
        tool: None,
        tool_object: None,
    };
    instance.sync_links(station);
    Ok(instance)
}

impl RobotInstance {
    /// Write the FK link transforms into the link objects' local poses.
    pub fn sync_links(&self, station: &mut Station) {
        let t = fk::link_transforms(&self.model, &self.joints);
        for (id, pose) in self.links.iter().zip(t[1..].iter()) {
            if let Some(obj) = station.object_mut(*id) {
                obj.local_pose = *pose;
            }
        }
    }

    /// Set one joint (rad), clamped to its limit; non-finite values are
    /// ignored.
    pub fn set_joint(&mut self, station: &mut Station, axis: usize, value: f64) {
        if axis >= 6 || !value.is_finite() {
            return;
        }
        let lim = &self.model.limits[axis];
        self.joints[axis] = value.clamp(lim.min, lim.max);
        self.sync_links(station);
    }

    /// Set all joints (rad), each clamped to its limit; non-finite values
    /// keep the previous angle.
    pub fn set_joints(&mut self, station: &mut Station, joints: [f64; 6]) {
        for (i, v) in joints.into_iter().enumerate() {
            if v.is_finite() {
                let lim = &self.model.limits[i];
                self.joints[i] = v.clamp(lim.min, lim.max);
            }
        }
        self.sync_links(station);
    }

    /// Mount a tool (or none: `tool0`), with its shape on the flange. The
    /// old tool's shape goes.
    ///
    /// # Errors
    /// The tool's problem ([`ToolDef::problem`]); nothing changes then.
    pub fn set_tool(&mut self, station: &mut Station, tool: Option<ToolDef>) -> Result<(), String> {
        if let Some(why) = tool.as_ref().and_then(ToolDef::problem) {
            return Err(why);
        }
        if let Some(old) = self.tool_object.take() {
            let _ = station.remove_object(old);
        }
        if let Some(t) = &tool {
            let mesh = station.add_mesh(t.mesh());
            // Link 6 is posed as its zero-pose geometry moved by FK, so a
            // child placed at the flange's zero pose follows the flange.
            let at = fk::flange_pose(&self.model, &[0.0; 6]);
            let id = station
                .add_object(t.name.trim(), ObjectKind::Tool, at, Some(mesh))
                .map_err(|e| format!("{e:?}"))?;
            station
                .set_parent(id, Some(self.links[5]))
                .map_err(|e| format!("{e:?}"))?;
            if let Some(obj) = station.object_mut(id) {
                obj.display.color = TOOL_GREY;
            }
            self.tool_object = Some(id);
        }
        self.tool = tool.map(|mut t| {
            t.name = t.name.trim().to_owned();
            t
        });
        Ok(())
    }

    /// The TCP in the flange frame (identity for `tool0`).
    #[must_use]
    pub fn tframe(&self) -> Pose {
        self.tool.as_ref().map_or(Pose::IDENTITY, |t| t.tframe)
    }

    /// The tool's RAPID name (`tool0` without one).
    #[must_use]
    pub fn tool_name(&self) -> &str {
        self.tool.as_ref().map_or("tool0", |t| t.name.as_str())
    }

    /// The TCP in world coordinates: the flange with the tool.
    #[must_use]
    pub fn tcp_world(&self, station: &Station) -> Option<Pose> {
        Some(self.flange_world(station)?.compose(self.tframe()))
    }

    /// The flange pose that puts the TCP on `target` (world): position and
    /// orientation.
    #[must_use]
    pub fn flange_for_target(&self, target: Pose) -> Pose {
        flange_pose_for_target(target).compose(self.tframe().inverse())
    }

    /// The flange pose in world coordinates.
    #[must_use]
    pub fn flange_world(&self, station: &Station) -> Option<Pose> {
        let base = station.world_pose(self.base)?;
        Some(base.compose(fk::flange_pose(&self.model, &self.joints)))
    }

    /// Move the flange to a world pose: nearest in-limit IK solution seeded
    /// with the current joints. On success the joints and link poses are
    /// updated and the solution (with its `confdata`) returned.
    ///
    /// # Errors
    /// [`MoveError`] naming what failed; the robot does not move then.
    pub fn move_to_flange_world(
        &mut self,
        station: &mut Station,
        flange_world: &Pose,
    ) -> Result<IkSolution, MoveError> {
        let base = station.world_pose(self.base).ok_or(MoveError::NoBase)?;
        let local = base.inverse().compose(*flange_world);
        match ik::nearest_to_seed(&self.model, &local, &self.joints) {
            Err(_) => Err(MoveError::InvalidPose),
            Ok(Some(sol)) => {
                self.joints = sol.joints;
                self.sync_links(station);
                Ok(sol)
            }
            Ok(None) => match ik::solve_flange(&self.model, &local) {
                Ok(report) if report.reachable => Err(MoveError::OutsideLimits),
                Ok(_) => Err(MoveError::OutOfReach),
                Err(_) => Err(MoveError::InvalidPose),
            },
        }
    }
}

/// The flange pose that puts the (tool-less) flange onto a target: the
/// target's pose itself. A target is the frame the tool's TCP must take,
/// as a RAPID robtarget is (3HAC050917-001 §3.50: `rot` is the tool
/// frame's orientation): the robot matches its position and its
/// orientation — X with X, Y with Y, Z with Z (Z into the surface for a
/// target placed on one).
#[must_use]
pub fn flange_pose_for_target(target_world: Pose) -> Pose {
    target_world
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use glam::{DQuat, DVec3};

    #[test]
    fn spawn_builds_base_and_six_links() {
        let mut s = Station::new();
        let robot = spawn_irb4600(&mut s, Pose::IDENTITY).unwrap();
        assert_eq!(s.objects().len(), 7);
        for link in robot.links {
            let obj = s.object(link).unwrap();
            assert_eq!(obj.kind, ObjectKind::RobotLink);
            assert_eq!(obj.parent, Some(robot.base));
        }
        // At the zero pose every link transform is the identity.
        for link in robot.links {
            let pose = s.object(link).unwrap().local_pose;
            assert!(pose.translation.length() < 1e-9);
        }
        let f = robot.flange_world(&s).unwrap();
        assert!((f.translation - DVec3::new(1580.0, 0.0, 1765.0)).length() < 1e-9);
    }

    #[test]
    fn jogging_axis_one_swings_the_links() {
        let mut s = Station::new();
        let mut robot = spawn_irb4600(&mut s, Pose::IDENTITY).unwrap();
        robot.set_joint(&mut s, 0, f64::to_radians(90.0));
        let f = robot.flange_world(&s).unwrap();
        assert!((f.translation - DVec3::new(0.0, 1580.0, 1765.0)).length() < 1e-9);
        // The upper-arm link object rotated with it.
        let link4 = s.world_pose(robot.links[3]).unwrap();
        let moved = link4.transform_point(DVec3::new(1000.0, 0.0, 1765.0));
        assert!((moved - DVec3::new(0.0, 1000.0, 1765.0)).length() < 1e-9);
    }

    #[test]
    fn joint_clamping_and_bad_values() {
        let mut s = Station::new();
        let mut robot = spawn_irb4600(&mut s, Pose::IDENTITY).unwrap();
        robot.set_joint(&mut s, 2, f64::to_radians(200.0));
        assert!((robot.joints[2] - f64::to_radians(75.0)).abs() < 1e-12);
        robot.set_joint(&mut s, 2, f64::NAN);
        assert!((robot.joints[2] - f64::to_radians(75.0)).abs() < 1e-12);
        robot.set_joint(&mut s, 9, 1.0); // out-of-range axis: ignored
    }

    #[test]
    fn base_pose_carries_the_whole_robot() {
        let mut s = Station::new();
        let mut robot = spawn_irb4600(
            &mut s,
            Pose {
                translation: DVec3::new(500.0, -200.0, 0.0),
                rotation: DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2),
            },
        )
        .unwrap();
        let f = robot.flange_world(&s).unwrap();
        // Base +90° about Z sends (1580, 0, …) to (0, 1580, …), then the
        // base translation shifts it.
        assert!((f.translation - DVec3::new(500.0, 1380.0, 1765.0)).length() < 1e-9);
        // Moving to a world pose accounts for the base pose.
        let target = Pose {
            translation: DVec3::new(500.0, 1000.0, 900.0),
            rotation: f.rotation,
        };
        let sol = robot.move_to_flange_world(&mut s, &target).unwrap();
        assert!(robot.model.within_limits(&sol.joints));
        let now = robot.flange_world(&s).unwrap();
        assert!((now.translation - target.translation).length() < 0.01);
    }

    #[test]
    fn unreachable_move_leaves_joints_unchanged() {
        let mut s = Station::new();
        let mut robot = spawn_irb4600(&mut s, Pose::IDENTITY).unwrap();
        let before = robot.joints;
        let err = robot
            .move_to_flange_world(
                &mut s,
                &Pose::from_translation(DVec3::new(9000.0, 0.0, 0.0)),
            )
            .unwrap_err();
        assert_eq!(err, MoveError::OutOfReach);
        assert_eq!(robot.joints, before);
    }

    #[test]
    fn the_tool_follows_the_flange_and_its_tcp_lands_on_the_target() {
        let mut station = Station::new();
        let mut robot = spawn_irb4600(&mut station, Pose::IDENTITY).unwrap();
        let tool = ToolDef {
            name: "tTorch".to_owned(),
            tframe: Pose {
                translation: DVec3::new(0.0, 40.0, 300.0),
                rotation: DQuat::from_rotation_x(0.3),
            },
            ..ToolDef::default()
        };
        robot.set_tool(&mut station, Some(tool.clone())).unwrap();
        let shape = robot.tool_object.unwrap();
        // The shape sits on the flange at any posture.
        robot.set_joints(&mut station, [0.4, 0.2, -0.3, 1.0, 0.7, -0.5]);
        let flange = robot.flange_world(&station).unwrap();
        let at = station.world_pose(shape).unwrap();
        assert!((at.translation - flange.translation).length() < 1e-6);
        assert!(at.rotation.angle_between(flange.rotation) < 1e-6);
        // The TCP goes onto a target with the target's whole pose.
        let target = Pose {
            translation: DVec3::new(1500.0, 200.0, 600.0),
            rotation: DQuat::from_rotation_z(0.5) * DQuat::from_rotation_x(std::f64::consts::PI),
        };
        let f = robot.flange_for_target(target);
        robot.move_to_flange_world(&mut station, &f).unwrap();
        let tcp = robot.tcp_world(&station).unwrap();
        assert!((tcp.translation - target.translation).length() < 1e-6);
        assert!(tcp.rotation.angle_between(target.rotation) < 1e-6);
        assert_eq!(robot.tool_name(), "tTorch");
        // RAPID declaration, the layout the toolchain reads.
        let decl = tool.rapid_decl();
        assert!(decl.starts_with("PERS tooldata tTorch := [TRUE, [[0, 40, 300], ["));
        assert!(
            decl.ends_with("[3, [0, 0, 120], [1, 0, 0, 0], 0, 0, 0]];"),
            "{decl}"
        );
        // Back to tool0: the shape goes; a bad tool is refused.
        robot.set_tool(&mut station, None).unwrap();
        assert!(station.object(shape).is_none());
        assert_eq!(robot.tool_name(), "tool0");
        let bad = ToolDef {
            mass_kg: 0.0,
            ..ToolDef::default()
        };
        assert!(robot.set_tool(&mut station, Some(bad)).is_err());
        assert!(robot.tool.is_none());
    }

    #[test]
    fn the_flange_takes_the_targets_whole_pose() {
        // A target on a top face, tool Z down into it, X turned 30°.
        let t = Pose {
            translation: DVec3::new(100.0, 50.0, 730.0),
            rotation: DQuat::from_rotation_z(0.5) * DQuat::from_rotation_x(std::f64::consts::PI),
        };
        let f = flange_pose_for_target(t);
        assert!((f.translation - t.translation).length() < 1e-12);
        assert_eq!(f, t);
        assert!((f.rotation * DVec3::Z - DVec3::NEG_Z).length() < 1e-12);
    }
}
