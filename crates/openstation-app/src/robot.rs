//! Robot instances in the station: approximate link geometry, and link
//! poses driven by `kine` forward kinematics.
//!
//! Every robot of the catalog (`station_model::robots`) can stand in a
//! station. The link meshes are **visual approximations** generated from
//! the robot's description (`station_model::robots::shells`: cylinders,
//! frustums and boxes proportioned after the product specification's
//! dimension drawing), not CAD. The kinematics underneath (joint axes,
//! limits, speeds) is the verified `kine` model built from the same
//! description; only the cosmetic shells are approximate, which
//! `docs/milestones/m2-3d-station.md` allows when marked.

use glam::{Mat4, Vec3};
use kine::fk;
use kine::ik::{self, IkSolution};
use kine::model::RobotModel;
use station_model::mesh::Mesh;
use station_model::robots::{self, RobotDescription};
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

    /// The tool's shape as convex pieces for the collision check, in the
    /// flange frame: the disc, body and tip of [`Self::mesh`] (the same
    /// sizes and segment counts), each its own piece, cut so that nothing
    /// lies further out than `tip_clearance_mm` short of the TCP. Walking
    /// back from the TCP: the tip ends that much short of it (its end
    /// radius in proportion); a longer clearance drops the tip and cuts the
    /// body, then the disc. A clearance at least as long as the TCP is far
    /// from the flange leaves no pieces: the tool is not checked. Negative
    /// or non-finite clearances count as 0.
    #[must_use]
    pub fn pieces(&self, tip_clearance_mm: f64) -> Vec<Mesh> {
        let tip = if tip_clearance_mm.is_finite() {
            tip_clearance_mm.max(0.0)
        } else {
            0.0
        };
        let len = self.tframe.translation.length();
        if !len.is_finite() || len - tip <= 0.0 {
            return Vec::new();
        }
        // The same points as `mesh`, in f32, so an uncut piece is exactly
        // the drawn one.
        let tcp = self.tframe.translation.as_vec3();
        // (from, to, radius at from, radius at to, segments), flange first:
        // the mounting disc.
        let mut chain: Vec<(Vec3, Vec3, f32, f32, u32)> =
            vec![(Vec3::ZERO, Vec3::new(0.0, 0.0, 15.0), 55.0, 55.0, 28)];
        #[allow(
            clippy::cast_possible_truncation,
            reason = "a clearance in mm, far inside f32"
        )]
        let mut cut = tip as f32;
        if tcp.length() > 30.0 {
            let start = Vec3::new(0.0, 0.0, 15.0);
            let neck = start + (tcp - start) * 0.8;
            chain.push((start, neck, 24.0, 20.0, 24));
            chain.push((neck, tcp, 20.0, 3.0, 24));
        } else {
            // Only the disc: what lies above `len - tip` along the flange's
            // Z goes.
            #[allow(clippy::cast_possible_truncation, reason = "mm, far inside f32")]
            let keep = (len - tip) as f32;
            cut = (15.0 - keep).max(0.0);
        }
        // Cut from the far end back towards the flange.
        let mut out = Vec::with_capacity(chain.len());
        for &(p0, p1, r0, r1, segments) in chain.iter().rev() {
            let length = (p1 - p0).length();
            if cut <= 0.0 {
                out.push(Mesh::capped_cylinder(p0, p1, r0, r1, segments));
                continue;
            }
            if cut < length {
                let kept = (length - cut) / length;
                // A sliver shorter than this is dropped: `capped_cylinder`
                // would make a zero-length axis 1 mm long.
                if length - cut >= 1e-3 {
                    let end = p0 + (p1 - p0) * kept;
                    out.push(Mesh::capped_cylinder(
                        p0,
                        end,
                        r0,
                        r0 + (r1 - r0) * kept,
                        segments,
                    ));
                }
                cut = 0.0;
            } else {
                cut -= length;
            }
        }
        out.reverse();
        out
    }
}

/// A robot placed in the station: the `kine` model, its scene objects and
/// the current joint values.
#[derive(Clone)]
pub struct RobotInstance {
    /// Which robot of the catalog this is (its id is what a station file
    /// saves).
    pub description: &'static RobotDescription,
    /// The verified kinematic model, built from [`Self::description`].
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

/// Spawn the robot `desc` at `base_pose`: one base object named
/// `desc.object_name` plus six link children `<object_name>_link1` to
/// `_link6`, drawn with the description's approximate shells
/// ([`robots::shells`]), at the zero pose, ready to jog.
///
/// # Errors
/// [`SceneError`] if an object could not be added (practically unreachable:
/// all meshes are added first).
pub fn spawn_robot(
    station: &mut Station,
    desc: &'static RobotDescription,
    base_pose: Pose,
) -> Result<RobotInstance, SceneError> {
    let model = RobotModel::from_description(desc);
    let mut shells = robots::shells(desc).into_iter();
    // `shells` always yields 7 meshes; the fallback is unreachable.
    let mut next_mesh = |st: &mut Station| {
        let mesh = shells
            .next()
            .unwrap_or_else(|| Mesh::cuboid(Vec3::ZERO, Vec3::ONE));
        st.add_mesh(mesh)
    };
    let base_mesh = next_mesh(station);
    let base = station.add_object(
        desc.object_name,
        ObjectKind::Robot,
        base_pose,
        Some(base_mesh),
    )?;
    if let Some(obj) = station.object_mut(base) {
        obj.display.color = GRAPHITE;
    }
    let mut links = [base; 6];
    for (i, link) in links.iter_mut().enumerate() {
        let mesh = next_mesh(station);
        let id = station.add_object(
            format!("{}_link{}", desc.object_name, i + 1),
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
        description: desc,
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

/// Spawn an IRB 4600-40/2.55 at `base_pose` ([`spawn_robot`] with the
/// catalog's default robot).
///
/// # Errors
/// As [`spawn_robot`].
pub fn spawn_irb4600(station: &mut Station, base_pose: Pose) -> Result<RobotInstance, SceneError> {
    spawn_robot(station, &robots::IRB4600_40_255, base_pose)
}

impl RobotInstance {
    /// The description's home position (rad), axes 1 to 6.
    #[must_use]
    pub fn home(&self) -> [f64; 6] {
        self.description.home_deg.map(f64::to_radians)
    }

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
    fn spawn_every_catalog_model() {
        for desc in robots::catalog() {
            let mut s = Station::new();
            let mut robot = spawn_robot(&mut s, desc, Pose::IDENTITY).unwrap();
            assert_eq!(robot.description.id, desc.id);
            assert_eq!(robot.model, RobotModel::from_description(desc));
            // Seven objects: the base and its six links, named after the
            // description.
            assert_eq!(s.objects().len(), 7, "{}", desc.id);
            let base = s.object(robot.base).unwrap();
            assert_eq!(base.name, desc.object_name);
            assert_eq!(base.kind, ObjectKind::Robot);
            for (i, link) in robot.links.iter().enumerate() {
                let obj = s.object(*link).unwrap();
                assert_eq!(obj.name, format!("{}_link{}", desc.object_name, i + 1));
                assert_eq!(obj.kind, ObjectKind::RobotLink);
                assert_eq!(obj.parent, Some(robot.base));
            }
            // The flange at the zero pose is the model's.
            let f = robot.flange_world(&s).unwrap();
            assert!(
                (f.translation - robot.model.flange_zero.translation).length() < 1e-9,
                "{}: {:?}",
                desc.id,
                f.translation
            );
            // The shells are the description's: the base shell's bounds
            // are those of the generated base shell.
            let mesh = s.mesh(base.mesh.unwrap()).unwrap();
            assert_eq!(
                mesh.bounds(),
                robots::shells(desc)[0].bounds(),
                "{}",
                desc.id
            );
            // Joints clamp to this model's own ranges.
            robot.set_joints(&mut s, [10.0; 6]);
            for (i, axis) in desc.axes.iter().enumerate() {
                assert!(
                    (robot.joints[i] - axis.max_deg.to_radians()).abs() < 1e-12,
                    "{} axis {}",
                    desc.id,
                    i + 1
                );
            }
            robot.set_joints(&mut s, [-10.0; 6]);
            for (i, axis) in desc.axes.iter().enumerate() {
                assert!(
                    (robot.joints[i] - axis.min_deg.to_radians()).abs() < 1e-12,
                    "{} axis {}",
                    desc.id,
                    i + 1
                );
            }
            assert_eq!(robot.home(), desc.home_deg.map(f64::to_radians));
        }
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
