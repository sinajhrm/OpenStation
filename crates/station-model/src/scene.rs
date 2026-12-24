//! The station scene graph: objects with kinds, poses, parent links, mesh
//! references and display properties; targets; global display overrides.
//!
//! Poses are `f64` (positions in millimetres, orientations as unit
//! quaternions) — the precision robot targets need — while meshes stay `f32`
//! in their local frame.

use crate::mesh::{Aabb, CircleFeature, Mesh};
use glam::{DAffine3, DQuat, DVec3, Vec3};
use std::collections::BTreeMap;
use std::sync::Arc;

/// A rigid placement: rotation then translation, in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// Position in millimetres.
    pub translation: DVec3,
    /// Orientation (unit quaternion).
    pub rotation: DQuat,
}

impl Pose {
    /// The identity pose.
    pub const IDENTITY: Self = Self {
        translation: DVec3::ZERO,
        rotation: DQuat::IDENTITY,
    };

    /// A pure translation.
    #[must_use]
    pub fn from_translation(translation: DVec3) -> Self {
        Self {
            translation,
            rotation: DQuat::IDENTITY,
        }
    }

    /// As an affine transform.
    #[must_use]
    pub fn to_affine(self) -> DAffine3 {
        DAffine3::from_rotation_translation(self.rotation, self.translation)
    }

    /// `self ∘ child`: the child's pose expressed in this pose's parent frame.
    #[must_use]
    pub fn compose(self, child: Self) -> Self {
        Self {
            translation: self.translation + self.rotation * child.translation,
            rotation: (self.rotation * child.rotation).normalize(),
        }
    }

    /// The inverse pose.
    #[must_use]
    pub fn inverse(self) -> Self {
        let rotation = self.rotation.inverse();
        Self {
            translation: -(rotation * self.translation),
            rotation,
        }
    }

    /// Transform a point from this pose's frame into its parent frame.
    #[must_use]
    pub fn transform_point(self, p: DVec3) -> DVec3 {
        self.translation + self.rotation * p
    }
}

impl Default for Pose {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// How an object's geometry is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DisplayMode {
    /// Lit, filled triangles.
    Shaded,
    /// Lit, filled triangles plus mesh edges.
    ShadedEdges,
    /// Mesh edges only.
    Wireframe,
    /// Vertices only.
    Points,
    /// The object's bounding box only.
    BoundingBox,
}

impl DisplayMode {
    /// Every mode, in UI order.
    pub const ALL: [Self; 5] = [
        Self::Shaded,
        Self::ShadedEdges,
        Self::Wireframe,
        Self::Points,
        Self::BoundingBox,
    ];
}

/// Linear RGBA colour, each channel in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba(pub [f32; 4]);

impl Rgba {
    /// A neutral grey for imported geometry.
    pub const DEFAULT_PART: Self = Self([0.7, 0.72, 0.75, 1.0]);
}

/// Per-object display properties.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayProps {
    /// How to draw the object (unless a global override is active).
    pub mode: DisplayMode,
    /// Whether the object is drawn at all.
    pub visible: bool,
    /// Opacity in `0.0..=1.0` (1 = opaque). Clamped on write.
    opacity: f32,
    /// Base colour.
    pub color: Rgba,
}

impl DisplayProps {
    /// Opacity in `0.0..=1.0`.
    #[must_use]
    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// Set opacity, clamped to `0.0..=1.0`; NaN becomes fully opaque.
    pub fn set_opacity(&mut self, opacity: f32) {
        self.opacity = if opacity.is_nan() {
            1.0
        } else {
            opacity.clamp(0.0, 1.0)
        };
    }
}

impl Default for DisplayProps {
    fn default() -> Self {
        Self {
            mode: DisplayMode::Shaded,
            visible: true,
            opacity: 1.0,
            color: Rgba::DEFAULT_PART,
        }
    }
}

/// What an object is. Kinds drive defaults, icons and later behaviour
/// (robots get kinematics in M3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectKind {
    /// A robot base (the object the kinematics is anchored to).
    Robot,
    /// A moving link of a robot. Its local pose is driven by the robot's
    /// joint values (M3), never posed directly by the user.
    RobotLink,
    /// A tool mounted on a robot flange.
    Tool,
    /// A work-object frame (drawn with visible axes).
    WorkObject,
    /// A fixture.
    Fixture,
    /// An obstacle (for collision checks later).
    Obstacle,
    /// Any other imported part.
    Part,
}

/// Index of a mesh in [`Station::meshes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MeshId(pub usize);

/// Stable identifier of a station object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectId(pub u64);

/// Stable identifier of a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TargetId(pub u64);

/// One object in the station.
#[derive(Debug, Clone, PartialEq)]
pub struct StationObject {
    /// Stable id.
    pub id: ObjectId,
    /// User-visible name.
    pub name: String,
    /// What the object is.
    pub kind: ObjectKind,
    /// Pose relative to the parent (or the world, without a parent).
    pub local_pose: Pose,
    /// Parent object, if attached.
    pub parent: Option<ObjectId>,
    /// Geometry, if any (work objects may have none).
    pub mesh: Option<MeshId>,
    /// Display properties.
    pub display: DisplayProps,
}

/// A programmed target: a pose, optionally relative to a work object.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// Stable id.
    pub id: TargetId,
    /// User-visible name.
    pub name: String,
    /// Pose relative to `frame` (or the world, without one).
    pub pose: Pose,
    /// Work object the pose is expressed in.
    pub frame: Option<ObjectId>,
}

/// Why a scene edit was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SceneError {
    /// No object has this id.
    UnknownObject(ObjectId),
    /// No mesh has this id.
    UnknownMesh(MeshId),
    /// The reparenting would make an object its own ancestor.
    ParentCycle(ObjectId),
    /// The object cannot be removed: objects hang below it or targets are
    /// expressed in it.
    InUse {
        /// The object.
        id: ObjectId,
        /// Objects attached below it.
        children: usize,
        /// Targets expressed in it.
        targets: usize,
    },
    /// An object or target with this id is already in the station.
    DuplicateId(u64),
}

impl std::fmt::Display for SceneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownObject(id) => write!(f, "no object with id {}", id.0),
            Self::UnknownMesh(id) => write!(f, "no mesh with id {}", id.0),
            Self::ParentCycle(id) => {
                write!(f, "object {} cannot be attached below itself", id.0)
            }
            Self::InUse {
                children, targets, ..
            } => write!(
                f,
                "{children} object(s) are attached to it and {targets} target(s) are \
                 expressed in it"
            ),
            Self::DuplicateId(id) => write!(f, "id {id} is already in the station"),
        }
    }
}

impl std::error::Error for SceneError {}

/// The whole station.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Station {
    /// Shared, never changed after they are added: a clone of the station
    /// (undo snapshots, trial copies, background edits) copies pointers,
    /// not vertices, and every copy shares each mesh's caches.
    meshes: Vec<Arc<Mesh>>,
    /// Exact circles of meshes that came from CAD, by mesh index.
    circles: BTreeMap<usize, Vec<CircleFeature>>,
    objects: Vec<StationObject>,
    targets: Vec<Target>,
    /// When set, every object draws in this mode instead of its own.
    pub global_mode: Option<DisplayMode>,
    next_id: u64,
}

impl Station {
    /// An empty station.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Store a mesh and return its id.
    pub fn add_mesh(&mut self, mesh: Mesh) -> MeshId {
        self.meshes.push(Arc::new(mesh));
        MeshId(self.meshes.len() - 1)
    }

    /// Store a mesh together with its exact CAD circles (mesh frame).
    pub fn add_mesh_with_circles(&mut self, mesh: Mesh, circles: Vec<CircleFeature>) -> MeshId {
        let id = self.add_mesh(mesh);
        if !circles.is_empty() {
            self.circles.insert(id.0, circles);
        }
        id
    }

    /// A stored mesh.
    #[must_use]
    pub fn mesh(&self, id: MeshId) -> Option<&Mesh> {
        self.meshes.get(id.0).map(AsRef::as_ref)
    }

    /// A stored mesh as a shared handle, for holders that outlive a
    /// borrow of the station (a background thread, the renderer, a
    /// collision scene). The handle shares the mesh's caches.
    #[must_use]
    pub fn mesh_arc(&self, id: MeshId) -> Option<Arc<Mesh>> {
        self.meshes.get(id.0).map(Arc::clone)
    }

    /// The exact circles of a mesh (mesh frame); empty for meshes that did
    /// not come from exact CAD.
    #[must_use]
    pub fn circles(&self, id: MeshId) -> &[CircleFeature] {
        self.circles.get(&id.0).map_or(&[], Vec::as_slice)
    }

    /// The exact circles of every visible object, in world coordinates,
    /// each with the object it belongs to. Hidden objects are left out, so
    /// hiding a part takes it out of anything checked against its holes.
    #[must_use]
    pub fn world_circles(&self) -> Vec<(ObjectId, CircleFeature)> {
        let mut out = Vec::new();
        for obj in &self.objects {
            let Some(mesh) = obj.mesh else { continue };
            let circles = self.circles(mesh);
            if circles.is_empty() || !obj.display.visible {
                continue;
            }
            let Some(world) = self.world_pose(obj.id) else {
                continue;
            };
            out.extend(circles.iter().map(|c| {
                (
                    obj.id,
                    CircleFeature {
                        centre: world.transform_point(c.centre),
                        axis: world.rotation * c.axis,
                        radius: c.radius,
                        sweep: c.sweep,
                    },
                )
            }));
        }
        out
    }

    fn fresh_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Add an object at the world level.
    ///
    /// # Errors
    /// [`SceneError::UnknownMesh`] if `mesh` names no stored mesh.
    pub fn add_object(
        &mut self,
        name: impl Into<String>,
        kind: ObjectKind,
        local_pose: Pose,
        mesh: Option<MeshId>,
    ) -> Result<ObjectId, SceneError> {
        if let Some(m) = mesh
            && self.meshes.get(m.0).is_none()
        {
            return Err(SceneError::UnknownMesh(m));
        }
        let id = ObjectId(self.fresh_id());
        self.objects.push(StationObject {
            id,
            name: name.into(),
            kind,
            local_pose,
            parent: None,
            mesh,
            display: DisplayProps::default(),
        });
        Ok(id)
    }

    /// All objects, in insertion order.
    #[must_use]
    pub fn objects(&self) -> &[StationObject] {
        &self.objects
    }

    /// One object.
    #[must_use]
    pub fn object(&self, id: ObjectId) -> Option<&StationObject> {
        self.objects.iter().find(|o| o.id == id)
    }

    /// One object, mutably.
    pub fn object_mut(&mut self, id: ObjectId) -> Option<&mut StationObject> {
        self.objects.iter_mut().find(|o| o.id == id)
    }

    /// Take an object out of the station, returning its position in the
    /// object list and the object itself (for [`Station::insert_object`]
    /// to put it back exactly).
    ///
    /// # Errors
    /// [`SceneError::UnknownObject`] for an unknown id;
    /// [`SceneError::InUse`] when other objects are attached below it or
    /// targets are expressed in it.
    pub fn remove_object(&mut self, id: ObjectId) -> Result<(usize, StationObject), SceneError> {
        let index = self
            .objects
            .iter()
            .position(|o| o.id == id)
            .ok_or(SceneError::UnknownObject(id))?;
        let children = self.objects.iter().filter(|o| o.parent == Some(id)).count();
        let targets = self.targets.iter().filter(|t| t.frame == Some(id)).count();
        if children + targets > 0 {
            return Err(SceneError::InUse {
                id,
                children,
                targets,
            });
        }
        Ok((index, self.objects.remove(index)))
    }

    /// Put a removed object back at its old position in the list (clamped
    /// to the end). Its id stays its own: ids are never reused.
    ///
    /// # Errors
    /// [`SceneError::UnknownMesh`] or [`SceneError::UnknownObject`] when
    /// its mesh or parent is gone; [`SceneError::DuplicateId`] when an
    /// object with its id is already there.
    pub fn insert_object(&mut self, index: usize, object: StationObject) -> Result<(), SceneError> {
        if self.object(object.id).is_some() {
            return Err(SceneError::DuplicateId(object.id.0));
        }
        if let Some(m) = object.mesh
            && self.meshes.get(m.0).is_none()
        {
            return Err(SceneError::UnknownMesh(m));
        }
        if let Some(p) = object.parent
            && self.object(p).is_none()
        {
            return Err(SceneError::UnknownObject(p));
        }
        self.next_id = self.next_id.max(object.id.0);
        let at = index.min(self.objects.len());
        self.objects.insert(at, object);
        Ok(())
    }

    /// Give an object another stored mesh (a scaled copy, say). Returns
    /// the mesh it had.
    ///
    /// # Errors
    /// [`SceneError`] for an unknown object or mesh.
    pub fn set_object_mesh(
        &mut self,
        id: ObjectId,
        mesh: Option<MeshId>,
    ) -> Result<Option<MeshId>, SceneError> {
        if let Some(m) = mesh
            && self.meshes.get(m.0).is_none()
        {
            return Err(SceneError::UnknownMesh(m));
        }
        let obj = self.object_mut(id).ok_or(SceneError::UnknownObject(id))?;
        Ok(std::mem::replace(&mut obj.mesh, mesh))
    }

    /// Take a target out of the station, returning its position in the
    /// target list and the target (for [`Station::insert_target`]).
    pub fn remove_target(&mut self, id: TargetId) -> Option<(usize, Target)> {
        let index = self.targets.iter().position(|t| t.id == id)?;
        Some((index, self.targets.remove(index)))
    }

    /// Put a removed target back at its old position (clamped to the end).
    ///
    /// # Errors
    /// [`SceneError::UnknownObject`] when its work object is gone;
    /// [`SceneError::DuplicateId`] when a target with its id is there.
    pub fn insert_target(&mut self, index: usize, target: Target) -> Result<(), SceneError> {
        if self.targets.iter().any(|t| t.id == target.id) {
            return Err(SceneError::DuplicateId(target.id.0));
        }
        if let Some(f) = target.frame
            && self.object(f).is_none()
        {
            return Err(SceneError::UnknownObject(f));
        }
        self.next_id = self.next_id.max(target.id.0);
        let at = index.min(self.targets.len());
        self.targets.insert(at, target);
        Ok(())
    }

    /// Attach `child` below `parent` (or detach with `None`), keeping its
    /// **world** pose unchanged.
    ///
    /// # Errors
    /// [`SceneError`] for unknown ids or when `parent` is `child` or one of
    /// its descendants.
    pub fn set_parent(
        &mut self,
        child: ObjectId,
        parent: Option<ObjectId>,
    ) -> Result<(), SceneError> {
        let world = self
            .world_pose(child)
            .ok_or(SceneError::UnknownObject(child))?;
        let parent_world = match parent {
            Some(p) => {
                let pw = self.world_pose(p).ok_or(SceneError::UnknownObject(p))?;
                // Walk up from the new parent: meeting `child` means a cycle.
                let mut cursor = Some(p);
                let mut steps = 0usize;
                while let Some(c) = cursor {
                    if c == child || steps > self.objects.len() {
                        return Err(SceneError::ParentCycle(child));
                    }
                    cursor = self.object(c).and_then(|o| o.parent);
                    steps += 1;
                }
                pw
            }
            None => Pose::IDENTITY,
        };
        let obj = self
            .object_mut(child)
            .ok_or(SceneError::UnknownObject(child))?;
        obj.parent = parent;
        obj.local_pose = parent_world.inverse().compose(world);
        Ok(())
    }

    /// An object's pose in the world frame (parent chain composed). `None`
    /// for an unknown id or a corrupted (cyclic) chain.
    #[must_use]
    pub fn world_pose(&self, id: ObjectId) -> Option<Pose> {
        let mut pose = self.object(id)?.local_pose;
        let mut cursor = self.object(id)?.parent;
        let mut steps = 0usize;
        while let Some(p) = cursor {
            steps += 1;
            if steps > self.objects.len() {
                return None;
            }
            let parent = self.object(p)?;
            pose = parent.local_pose.compose(pose);
            cursor = parent.parent;
        }
        Some(pose)
    }

    /// The mode an object is actually drawn in: the global override when
    /// set, else the object's own.
    #[must_use]
    pub fn effective_mode(&self, id: ObjectId) -> Option<DisplayMode> {
        let own = self.object(id)?.display.mode;
        Some(self.global_mode.unwrap_or(own))
    }

    /// World-space bounding box of an object's geometry.
    #[must_use]
    pub fn world_bounds(&self, id: ObjectId) -> Option<Aabb> {
        let obj = self.object(id)?;
        let mesh = self.mesh(obj.mesh?)?;
        let local = mesh.bounds()?;
        let pose = self.world_pose(id)?.to_affine();
        Aabb::from_points(
            local
                .corners()
                .iter()
                .map(|c| pose.transform_point3(c.as_dvec3()).as_vec3()),
        )
    }

    /// Bounding box of every visible object's geometry.
    #[must_use]
    pub fn visible_bounds(&self) -> Option<Aabb> {
        self.objects
            .iter()
            .filter(|o| o.display.visible)
            .filter_map(|o| self.world_bounds(o.id))
            .reduce(Aabb::union)
    }

    /// Add a target.
    pub fn add_target(
        &mut self,
        name: impl Into<String>,
        pose: Pose,
        frame: Option<ObjectId>,
    ) -> TargetId {
        let id = TargetId(self.fresh_id());
        self.targets.push(Target {
            id,
            name: name.into(),
            pose,
            frame,
        });
        id
    }

    /// All targets, in insertion order.
    #[must_use]
    pub fn targets(&self) -> &[Target] {
        &self.targets
    }

    /// Move a target to a world pose, re-expressed in its work object's
    /// frame (it stays parented). False for an unknown target or a frame
    /// that cannot be placed.
    pub fn set_target_world_pose(&mut self, id: TargetId, world: Pose) -> bool {
        let Some(frame) = self.targets.iter().find(|t| t.id == id).map(|t| t.frame) else {
            return false;
        };
        let local = match frame {
            Some(f) => match self.world_pose(f) {
                Some(fw) => fw.inverse().compose(world),
                None => return false,
            },
            None => world,
        };
        match self.targets.iter_mut().find(|t| t.id == id) {
            Some(t) => {
                t.pose = local;
                true
            }
            None => false,
        }
    }

    /// Set a target's pose in its own work object (or the world, without
    /// one). Returns the pose it had; `None` for an unknown target.
    pub fn set_target_pose(&mut self, id: TargetId, pose: Pose) -> Option<Pose> {
        let t = self.targets.iter_mut().find(|t| t.id == id)?;
        Some(std::mem::replace(&mut t.pose, pose))
    }

    /// Put a target in another work object (or the world) with this pose
    /// in it. Returns the work object and pose it had; `None` for an
    /// unknown target or a work object that is not in the station.
    pub fn set_target_frame(
        &mut self,
        id: TargetId,
        frame: Option<ObjectId>,
        pose: Pose,
    ) -> Option<(Option<ObjectId>, Pose)> {
        if let Some(f) = frame
            && self.object(f).is_none()
        {
            return None;
        }
        let t = self.targets.iter_mut().find(|t| t.id == id)?;
        let before = (t.frame, t.pose);
        t.frame = frame;
        t.pose = pose;
        Some(before)
    }

    /// Rename a target. Returns the name it had; `None` for an unknown
    /// target.
    pub fn rename_target(&mut self, id: TargetId, name: &str) -> Option<String> {
        let t = self.targets.iter_mut().find(|t| t.id == id)?;
        Some(std::mem::replace(&mut t.name, name.to_owned()))
    }

    /// A target's pose in the world frame.
    #[must_use]
    pub fn target_world_pose(&self, id: TargetId) -> Option<Pose> {
        let t = self.targets.iter().find(|t| t.id == id)?;
        match t.frame {
            Some(frame) => Some(self.world_pose(frame)?.compose(t.pose)),
            None => Some(t.pose),
        }
    }
}

/// Convenience: a `Vec3` from an `f64` vector (lossy by design).
#[must_use]
pub fn to_f32(v: DVec3) -> Vec3 {
    v.as_vec3()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn close(a: DVec3, b: DVec3) -> bool {
        (a - b).length() < 1e-9
    }

    #[test]
    fn station_clones_share_meshes_and_their_caches() {
        let mut s = Station::new();
        let id = s.add_mesh(Mesh::cuboid(glam::Vec3::ZERO, glam::Vec3::splat(20.0)));
        let tree = s.mesh(id).unwrap().bvh();
        let copy = s.clone();
        let (a, b) = (s.mesh_arc(id).unwrap(), copy.mesh_arc(id).unwrap());
        // One mesh behind both stations, not a copy of its vertices.
        assert!(Arc::ptr_eq(&a, &b));
        assert!(Arc::ptr_eq(
            copy.mesh(id).unwrap().bvh_if_built().unwrap(),
            &tree
        ));
        assert_eq!(copy, s);
        // `mesh` and `mesh_arc` name the same mesh; a missing id is None.
        assert!(std::ptr::eq(s.mesh(id).unwrap(), Arc::as_ptr(&a)));
        assert!(s.mesh_arc(MeshId(7)).is_none());
        // The handle outlives the station.
        drop(s);
        assert_eq!(a.triangle_count(), 12);
    }

    #[test]
    fn world_circles_follow_the_object_and_skip_hidden_ones() {
        let mut s = Station::new();
        let hole = CircleFeature {
            centre: DVec3::new(10.0, 0.0, 5.0),
            axis: DVec3::Z,
            radius: 4.0,
            sweep: std::f64::consts::TAU,
        };
        let mesh = s.add_mesh_with_circles(
            Mesh::cuboid(glam::Vec3::ZERO, glam::Vec3::splat(20.0)),
            vec![hole],
        );
        let pose = Pose {
            translation: DVec3::new(1000.0, 0.0, 0.0),
            rotation: glam::DQuat::from_rotation_x(std::f64::consts::FRAC_PI_2),
        };
        let part = s
            .add_object("part", ObjectKind::Part, pose, Some(mesh))
            .unwrap();
        let plain = s.add_mesh(Mesh::cuboid(glam::Vec3::ZERO, glam::Vec3::ONE));
        s.add_object("box", ObjectKind::Part, Pose::IDENTITY, Some(plain))
            .unwrap();
        let all = s.world_circles();
        assert_eq!(all.len(), 1);
        let (id, c) = all[0];
        assert_eq!(id, part);
        // +90° about X: (10, 0, 5) → (10, −5, 0); the axis Z → −Y.
        assert!(
            close(c.centre, DVec3::new(1010.0, -5.0, 0.0)),
            "{}",
            c.centre
        );
        assert!(close(c.axis, DVec3::NEG_Y), "{}", c.axis);
        assert_eq!((c.radius, c.sweep), (hole.radius, hole.sweep));
        s.object_mut(part).unwrap().display.visible = false;
        assert!(s.world_circles().is_empty());
    }

    #[test]
    fn objects_and_targets_come_out_and_go_back_where_they_were() {
        let mut s = Station::new();
        let mesh = s.add_mesh(Mesh::cuboid(glam::Vec3::ZERO, glam::Vec3::ONE));
        let a = s
            .add_object("a", ObjectKind::Part, Pose::IDENTITY, Some(mesh))
            .unwrap();
        let wobj = s
            .add_object("wobj", ObjectKind::WorkObject, Pose::IDENTITY, None)
            .unwrap();
        let c = s
            .add_object("c", ObjectKind::Part, Pose::IDENTITY, None)
            .unwrap();
        let t = s.add_target("t", Pose::IDENTITY, Some(wobj));
        // A work object with a target in it stays.
        assert!(matches!(
            s.remove_object(wobj),
            Err(SceneError::InUse { targets: 1, .. })
        ));
        let (ti, target) = s.remove_target(t).unwrap();
        let (oi, obj) = s.remove_object(wobj).unwrap();
        assert_eq!((ti, oi), (0, 1));
        // The target cannot come back before its work object.
        assert!(s.insert_target(ti, target.clone()).is_err());
        s.insert_object(oi, obj).unwrap();
        s.insert_target(ti, target).unwrap();
        let names: Vec<&str> = s.objects().iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, ["a", "wobj", "c"]);
        assert_eq!(s.targets()[0].id, t);
        // Not twice; ids are never reused.
        let again = s.object(c).unwrap().clone();
        assert_eq!(s.insert_object(0, again), Err(SceneError::DuplicateId(c.0)));
        let fresh = s
            .add_object("d", ObjectKind::Part, Pose::IDENTITY, None)
            .unwrap();
        assert!(fresh.0 > t.0 && fresh != a);
        // Another mesh for an object, and back.
        let big = s.add_mesh(Mesh::cuboid(glam::Vec3::ZERO, glam::Vec3::splat(2.0)));
        assert_eq!(s.set_object_mesh(a, Some(big)), Ok(Some(mesh)));
        assert_eq!(s.object(a).unwrap().mesh, Some(big));
        assert!(s.set_object_mesh(a, Some(MeshId(99))).is_err());
    }

    #[test]
    fn pose_compose_and_inverse_round_trip() {
        let a = Pose {
            translation: DVec3::new(100.0, 0.0, 50.0),
            rotation: DQuat::from_rotation_z(std::f64::consts::FRAC_PI_2),
        };
        let p = DVec3::new(10.0, 0.0, 0.0);
        // +90° about Z sends +X to +Y.
        assert!(close(a.transform_point(p), DVec3::new(100.0, 10.0, 50.0)));
        let back = a.inverse().compose(a);
        assert!(close(back.translation, DVec3::ZERO));
        assert!(back.rotation.angle_between(DQuat::IDENTITY) < 1e-9);
    }

    #[test]
    fn world_pose_composes_parent_chain() {
        let mut s = Station::new();
        let table = s
            .add_object(
                "table",
                ObjectKind::Fixture,
                Pose::from_translation(DVec3::new(1000.0, 0.0, 0.0)),
                None,
            )
            .unwrap();
        let wobj = s
            .add_object(
                "wobj1",
                ObjectKind::WorkObject,
                Pose::from_translation(DVec3::new(0.0, 0.0, 700.0)),
                None,
            )
            .unwrap();
        s.set_parent(wobj, Some(table)).unwrap();
        // World pose preserved by reparenting; local re-expressed.
        assert!(close(
            s.world_pose(wobj).unwrap().translation,
            DVec3::new(0.0, 0.0, 700.0)
        ));
        assert!(close(
            s.object(wobj).unwrap().local_pose.translation,
            DVec3::new(-1000.0, 0.0, 700.0)
        ));
        // Moving the parent moves the child.
        s.object_mut(table).unwrap().local_pose.translation.x = 2000.0;
        assert!(close(
            s.world_pose(wobj).unwrap().translation,
            DVec3::new(1000.0, 0.0, 700.0)
        ));
    }

    #[test]
    fn reparenting_into_a_cycle_is_refused() {
        let mut s = Station::new();
        let a = s
            .add_object("a", ObjectKind::Part, Pose::IDENTITY, None)
            .unwrap();
        let b = s
            .add_object("b", ObjectKind::Part, Pose::IDENTITY, None)
            .unwrap();
        s.set_parent(b, Some(a)).unwrap();
        assert_eq!(s.set_parent(a, Some(b)), Err(SceneError::ParentCycle(a)));
        assert_eq!(s.set_parent(a, Some(a)), Err(SceneError::ParentCycle(a)));
        assert_eq!(s.object(a).unwrap().parent, None);
    }

    #[test]
    fn global_mode_overrides_per_object_mode() {
        let mut s = Station::new();
        let a = s
            .add_object("a", ObjectKind::Part, Pose::IDENTITY, None)
            .unwrap();
        s.object_mut(a).unwrap().display.mode = DisplayMode::Points;
        assert_eq!(s.effective_mode(a), Some(DisplayMode::Points));
        s.global_mode = Some(DisplayMode::Wireframe);
        assert_eq!(s.effective_mode(a), Some(DisplayMode::Wireframe));
        s.global_mode = None;
        assert_eq!(s.effective_mode(a), Some(DisplayMode::Points));
    }

    #[test]
    fn opacity_is_clamped() {
        let mut d = DisplayProps::default();
        d.set_opacity(1.7);
        assert_eq!(d.opacity(), 1.0);
        d.set_opacity(-0.2);
        assert_eq!(d.opacity(), 0.0);
        d.set_opacity(f32::NAN);
        assert_eq!(d.opacity(), 1.0);
    }

    #[test]
    fn world_bounds_follow_pose_and_visibility() {
        let mut s = Station::new();
        let m = s.add_mesh(Mesh::cuboid(Vec3::ZERO, Vec3::splat(10.0)));
        let a = s
            .add_object(
                "box",
                ObjectKind::Part,
                Pose::from_translation(DVec3::new(100.0, 0.0, 0.0)),
                Some(m),
            )
            .unwrap();
        let b = s.world_bounds(a).unwrap();
        assert_eq!(b.min, Vec3::new(100.0, 0.0, 0.0));
        assert_eq!(b.max, Vec3::new(110.0, 10.0, 10.0));
        s.object_mut(a).unwrap().display.visible = false;
        assert!(s.visible_bounds().is_none());
        assert_eq!(
            s.add_object("bad", ObjectKind::Part, Pose::IDENTITY, Some(MeshId(9))),
            Err(SceneError::UnknownMesh(MeshId(9)))
        );
    }

    #[test]
    fn targets_resolve_through_their_work_object() {
        let mut s = Station::new();
        let w = s
            .add_object(
                "wobj",
                ObjectKind::WorkObject,
                Pose::from_translation(DVec3::new(500.0, 0.0, 0.0)),
                None,
            )
            .unwrap();
        let t = s.add_target(
            "p10",
            Pose::from_translation(DVec3::new(0.0, 20.0, 0.0)),
            Some(w),
        );
        assert!(close(
            s.target_world_pose(t).unwrap().translation,
            DVec3::new(500.0, 20.0, 0.0)
        ));

        // Moving it in world terms keeps it in its work object: moving the
        // work object afterwards carries it along.
        let goal = Pose {
            translation: DVec3::new(520.0, 30.0, 5.0),
            rotation: DQuat::from_rotation_z(0.5),
        };
        assert!(s.set_target_world_pose(t, goal));
        let now = s.target_world_pose(t).unwrap();
        assert!(close(now.translation, goal.translation));
        // (angle_between is an acos: about 1e-8 rad of resolution near 0.)
        assert!(now.rotation.angle_between(goal.rotation) < 1e-7);
        assert!(close(
            s.targets()[0].pose.translation,
            DVec3::new(20.0, 30.0, 5.0)
        ));
        if let Some(o) = s.object_mut(w) {
            o.local_pose = Pose::from_translation(DVec3::new(600.0, 0.0, 0.0));
        }
        assert!(close(
            s.target_world_pose(t).unwrap().translation,
            DVec3::new(620.0, 30.0, 5.0)
        ));
        assert!(!s.set_target_world_pose(TargetId(999_999), goal));
    }
}
