//! Building a station by hand: a new station for a chosen robot, basic
//! shapes and work objects, and moving parts by amounts, by alignment with
//! another part, and point to point (with an optional face-to-face mate).
//! Every change is one undo step.

use crate::i18n::{WorkText as W, tw};
use crate::journal::Step;
use crate::paths::fill;
use crate::program::ProgramPath;
use crate::robot;
use crate::state::AppState;
use glam::{DQuat, DVec3};
use station_model::mesh::Mesh;
use station_model::robots::{self, RobotDescription};
use station_model::scene::{ObjectId, ObjectKind, Pose, Rgba};
use station_model::shapes::ShapeSpec;
use std::collections::HashMap;
use std::sync::{Arc, Weak};

/// What File ▸ Export geometry wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GeometryExport {
    /// Parts written.
    pub parts: usize,
    /// Triangles written.
    pub triangles: usize,
}

/// One object's vertices placed in world, as low and high corners, with
/// what they were worked out from.
#[derive(Debug)]
struct VertexBounds {
    /// The mesh (by identity; a weak handle, so a mesh the station no
    /// longer holds is freed, and its address cannot be taken by another
    /// mesh while this entry remembers it).
    mesh: Weak<Mesh>,
    /// The world pose's seven numbers (translation x, y, z; rotation x,
    /// y, z, w), bit for bit.
    pose: [u64; 7],
    lo: DVec3,
    hi: DVec3,
}

/// What [`AppState::exact_world_bounds`] remembers: per object, its
/// vertices' world bounds for one mesh and one world pose. A result cache
/// per object, not a second copy of any mesh. One entry per object, so a
/// panel that asks for every part each frame hits after the first frame.
/// An entry is used only when the object's mesh is the same mesh (not
/// merely the same index: an undo can give an index to another mesh) and
/// its world pose is the same to the last bit; otherwise it is worked out
/// again and replaced. Entries of deleted objects stay until their id is
/// used again (they hold no mesh). A copy of the state ([`AppState::scratch`])
/// starts empty.
#[derive(Debug, Default)]
pub struct ExactBoundsCache {
    entries: HashMap<ObjectId, VertexBounds>,
    /// Times the vertices were walked (a miss).
    misses: u64,
}

impl ExactBoundsCache {
    /// The world bounds of `mesh`'s vertices placed at `world`, for object
    /// `id`: remembered, or worked out and remembered. Both corners are
    /// infinite (low +inf, high -inf) for a mesh without vertices.
    fn vertex_bounds(&mut self, id: ObjectId, mesh: &Arc<Mesh>, world: Pose) -> (DVec3, DVec3) {
        let t = world.translation;
        let r = world.rotation;
        let pose = [t.x, t.y, t.z, r.x, r.y, r.z, r.w].map(f64::to_bits);
        if let Some(e) = self.entries.get(&id)
            && e.pose == pose
            && std::ptr::eq(e.mesh.as_ptr(), Arc::as_ptr(mesh))
        {
            return (e.lo, e.hi);
        }
        self.misses += 1;
        let mut lo = DVec3::splat(f64::INFINITY);
        let mut hi = DVec3::splat(f64::NEG_INFINITY);
        for p in mesh.positions() {
            let w = world.transform_point(p.as_dvec3());
            lo = lo.min(w);
            hi = hi.max(w);
        }
        self.entries.insert(
            id,
            VertexBounds {
                mesh: Arc::downgrade(mesh),
                pose,
                lo,
                hi,
            },
        );
        (lo, hi)
    }

    /// How many times the vertices were walked so far.
    #[must_use]
    pub fn misses(&self) -> u64 {
        self.misses
    }
}

impl AppState {
    /// Write parts as a mesh file for other programs: binary STL, or OBJ
    /// when `path` ends in `.obj`. `ids` empty: every visible part,
    /// fixture and obstacle (not the robot). World coordinates, mm.
    ///
    /// # Errors
    /// A sentence when there is nothing with geometry to write or the file
    /// cannot be written.
    pub fn export_geometry(
        &self,
        ids: &[ObjectId],
        path: &std::path::Path,
    ) -> Result<GeometryExport, String> {
        use station_model::export::{Placed, obj_text, stl_bytes, triangle_total};
        let wanted = |o: &station_model::scene::StationObject| {
            if ids.is_empty() {
                o.display.visible
                    && matches!(
                        o.kind,
                        ObjectKind::Part | ObjectKind::Fixture | ObjectKind::Obstacle
                    )
            } else {
                ids.contains(&o.id)
            }
        };
        let parts: Vec<Placed<'_>> = self
            .station
            .objects()
            .iter()
            .filter(|o| wanted(o))
            .filter_map(|o| {
                Some(Placed {
                    name: o.name.as_str(),
                    mesh: self.station.mesh(o.mesh?)?,
                    pose: self.station.world_pose(o.id)?,
                })
            })
            .collect();
        if parts.is_empty() {
            return Err(tw(W::ExportGeometryNothing).to_owned());
        }
        let obj = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("obj"));
        let bytes = if obj {
            obj_text(&parts).into_bytes()
        } else {
            stl_bytes(&parts)
        };
        std::fs::write(path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(GeometryExport {
            parts: parts.len(),
            triangles: triangle_total(&parts),
        })
    }
}

/// The robots the New station dialog and `station.new` offer: the
/// catalog (`station_model::robots`), only models whose kinematics and
/// limits this build carries from the manufacturer's product
/// specifications (docs/references.md). No other model is listed until its
/// data is verified.
#[must_use]
pub fn robot_choices() -> &'static [RobotDescription] {
    robots::catalog()
}

/// How a robot is named in the windows: maker and designation, for
/// example `ABB IRB 1200-7/0.7`.
#[must_use]
pub fn robot_name(desc: &RobotDescription) -> String {
    format!("{} {}", desc.maker, desc.name)
}

/// A robot as the New station dialog lists it: its name, payload and
/// reach, for example `ABB IRB 1200-7/0.7 (7 kg, 0.7 m)`.
#[must_use]
pub fn robot_label(desc: &RobotDescription) -> String {
    format!(
        "{} ({} kg, {} m)",
        robot_name(desc),
        desc.payload_kg,
        desc.reach_m
    )
}

/// What File ▸ New station asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct NewStation {
    /// The station's name.
    pub name: String,
    /// The robot, from the catalog ([`robot_choices`]).
    pub robot: &'static RobotDescription,
    /// The RobotWare release programs are checked against.
    pub robotware: String,
    /// Where the robot's base stands (world, mm).
    pub base: DVec3,
    /// Add a table in front of the robot to put parts on.
    pub table: bool,
    /// The tool on the flange (`None`: the flange itself, `tool0`).
    pub tool: Option<crate::robot::ToolDef>,
}

impl Default for NewStation {
    fn default() -> Self {
        Self {
            name: "Station_1".to_owned(),
            robot: &robots::IRB4600_40_255,
            robotware: "6.10.01".to_owned(),
            base: DVec3::ZERO,
            // An empty station: parts are made or imported next.
            table: false,
            tool: Some(crate::robot::ToolDef::default()),
        }
    }
}

/// Where New station's optional table goes for a robot: a box standing on
/// the floor in front of the robot (+X).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TableLayout {
    /// The centre of the table's top, relative to the robot base (mm).
    pub centre_top: DVec3,
    /// The top's size along X and Y (mm).
    pub size_xy: (f64, f64),
}

/// The table New station places in front of `desc`, sized and placed so
/// the robot reaches its top with the default tool pointing down.
///
/// The IRB 4600 family keeps the demo station's table: 1.6 m in front,
/// 800 × 600 mm, top 720 mm up. The IRB 1200 family's table is smaller
/// and closer: centre 400 mm in front, 300 × 400 mm, top 250 mm up (its
/// front edge at x = 250 clears the base, which ends 105 mm in front of
/// axis 1, and its top is below the 399.1 mm shoulder).
// ASSUMPTION: the table layout per family is OpenStation's choice, not ABB
// data (docs/decisions.md); `new_station_table_is_reachable_for_every_model`
// proves the robot reaches it.
#[must_use]
pub fn table_layout(desc: &RobotDescription) -> TableLayout {
    if desc.family == robots::IRB1200_7_07.family {
        TableLayout {
            centre_top: DVec3::new(400.0, 0.0, 250.0),
            size_xy: (300.0, 400.0),
        }
    } else {
        TableLayout {
            centre_top: DVec3::new(1600.0, 0.0, 720.0),
            size_xy: (800.0, 600.0),
        }
    }
}

/// How one world axis lines up in [`AppState::align_object`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisAlign {
    /// Leave it.
    Keep,
    /// The part's low side on the reference's low side.
    Min,
    /// Centre on centre.
    Centre,
    /// High side on high side.
    Max,
    /// The part's low side on the reference's high side (on top of it,
    /// for Z).
    After,
    /// The part's high side on the reference's low side (under it, for
    /// Z).
    Before,
}

impl AxisAlign {
    /// Every choice.
    pub const ALL: [Self; 6] = [
        Self::Keep,
        Self::Min,
        Self::Centre,
        Self::Max,
        Self::After,
        Self::Before,
    ];
}

/// About which point a rotation turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pivot {
    /// The object's own origin.
    Origin,
    /// The centre of its bounding box.
    Centre,
}

impl AppState {
    /// A new station for `spec`: the robot at its base, an optional table,
    /// and one empty path ready to program. The undo history starts empty.
    ///
    /// # Errors
    /// A sentence when the RobotWare release is not understood, the name
    /// is empty or the base is not finite.
    pub fn new_station(spec: &NewStation) -> Result<Self, String> {
        let name = spec.name.trim();
        if name.is_empty() {
            return Err(tw(W::StationNeedsName).to_owned());
        }
        // Kept as the manuals write releases, as `set_robotware` keeps it.
        let robotware = rapid_core::target::Target::parse(spec.robotware.trim())
            .map_err(|_| fill(tw(W::BadRobotWare), &[&spec.robotware.trim()]))?
            .version()
            .to_string();
        if !spec.base.is_finite() {
            return Err(tw(W::BadNumber).to_owned());
        }
        let mut state = Self::default();
        state.station_name = Some(name.to_owned());
        state.program.robotware = robotware;
        let base = Pose::from_translation(spec.base);
        let mut robot =
            robot::spawn_robot(&mut state.station, spec.robot, base).map_err(|e| e.to_string())?;
        robot.set_tool(&mut state.station, spec.tool.clone())?;
        state.robot = Some(robot);
        if spec.table {
            let layout = table_layout(spec.robot);
            let (sx, sy) = layout.size_xy;
            let top = layout.centre_top.z;
            let mesh = state.station.add_mesh(Mesh::cuboid(
                DVec3::new(-sx / 2.0, -sy / 2.0, -top).as_vec3(),
                DVec3::new(sx / 2.0, sy / 2.0, 0.0).as_vec3(),
            ));
            let id = state
                .station
                .add_object(
                    "Table",
                    ObjectKind::Fixture,
                    Pose::from_translation(spec.base + layout.centre_top),
                    Some(mesh),
                )
                .map_err(|e| e.to_string())?;
            if let Some(obj) = state.station.object_mut(id) {
                obj.display.color = Rgba([0.45, 0.48, 0.52, 1.0]);
            }
        }
        state.program.paths.push(ProgramPath::new("Path_10"));
        Ok(state)
    }

    /// A name no object uses yet: `base_1`, `base_2`, …
    #[must_use]
    pub fn unique_object_name(&self, base: &str) -> String {
        (1u32..)
            .map(|k| format!("{base}_{k}"))
            .find(|n| !self.name_in_use(n) && self.program.path_index(n).is_none())
            .unwrap_or_else(|| base.to_owned())
    }

    /// Add a basic shape as a new object at `pose` (one undo step). A box
    /// has its low corner at the pose, a cylinder or cone its base centre,
    /// a sphere its centre. Returns the object and its name.
    ///
    /// # Errors
    /// A sentence when a size is not a positive number.
    pub fn add_shape(
        &mut self,
        spec: &ShapeSpec,
        kind: ObjectKind,
        pose: Pose,
    ) -> Result<(ObjectId, String), String> {
        let shape = spec.build().map_err(|e| e.to_string())?;
        if !(pose.translation.is_finite() && pose.rotation.is_finite()) {
            return Err(tw(W::BadNumber).to_owned());
        }
        let name = self.unique_object_name(spec.base_name());
        let mesh = self
            .station
            .add_mesh_with_circles(shape.mesh, shape.circles);
        let id = self
            .station
            .add_object(name.clone(), kind, pose, Some(mesh))
            .map_err(|e| e.to_string())?;
        if let Some(obj) = self.station.object_mut(id) {
            obj.display.color = match kind {
                ObjectKind::Fixture => Rgba([0.45, 0.48, 0.52, 1.0]),
                ObjectKind::Obstacle => Rgba([0.75, 0.35, 0.3, 1.0]),
                _ => Rgba([0.62, 0.66, 0.72, 1.0]),
            };
        }
        self.journal.record(
            Step::RemoveObject(id),
            fill(tw(W::JournalAddShape), &[&name]),
            None,
        );
        Ok((id, name))
    }

    /// Add a work object (a frame targets can be programmed in) at `pose`
    /// (one undo step).
    ///
    /// # Errors
    /// A sentence when the pose is not finite.
    pub fn add_work_object(&mut self, pose: Pose) -> Result<(ObjectId, String), String> {
        if !(pose.translation.is_finite() && pose.rotation.is_finite()) {
            return Err(tw(W::BadNumber).to_owned());
        }
        let name = self.unique_object_name("Wobj");
        let id = self
            .station
            .add_object(name.clone(), ObjectKind::WorkObject, pose, None)
            .map_err(|e| e.to_string())?;
        self.journal.record(
            Step::RemoveObject(id),
            fill(tw(W::JournalAddShape), &[&name]),
            None,
        );
        Ok((id, name))
    }

    /// Put an object at a world pose (one undo step), whatever it hangs
    /// on. `false` when it cannot be placed.
    pub fn set_object_world(&mut self, id: ObjectId, world: Pose) -> bool {
        let Some(obj) = self.station.object(id) else {
            return false;
        };
        let local = match obj.parent.and_then(|p| self.station.world_pose(p)) {
            Some(parent) => parent.inverse().compose(world),
            None => world,
        };
        self.set_object_pose(id, local)
    }

    /// Move an object by `delta` mm, along the world axes or (`local`) its
    /// own. `false` when it cannot be placed.
    pub fn move_object_by(&mut self, id: ObjectId, delta: DVec3, local: bool) -> bool {
        let Some(world) = self.station.world_pose(id) else {
            return false;
        };
        let d = if local { world.rotation * delta } else { delta };
        if !d.is_finite() {
            return false;
        }
        self.set_object_world(
            id,
            Pose {
                translation: world.translation + d,
                rotation: world.rotation,
            },
        )
    }

    /// Turn an object by `degrees` about `axis` (world, or its own with
    /// `local`) through its origin or its bounding-box centre.
    pub fn rotate_object_by(
        &mut self,
        id: ObjectId,
        axis: DVec3,
        degrees: f64,
        local: bool,
        pivot: Pivot,
    ) -> bool {
        let Some(world) = self.station.world_pose(id) else {
            return false;
        };
        let axis = if local { world.rotation * axis } else { axis };
        let Some(axis) = axis.try_normalize() else {
            return false;
        };
        if !degrees.is_finite() {
            return false;
        }
        let turn = DQuat::from_axis_angle(axis, degrees.to_radians());
        let at = match pivot {
            Pivot::Origin => world.translation,
            Pivot::Centre => self
                .exact_world_bounds(id)
                .map_or(world.translation, |(lo, hi)| (lo + hi) * 0.5),
        };
        self.set_object_world(
            id,
            Pose {
                translation: at + turn * (world.translation - at),
                rotation: (turn * world.rotation).normalize(),
            },
        )
    }

    /// An object's world bounding box (low, high corners), tight and in
    /// double precision: its mesh vertices placed in world, widened to the
    /// true extent of its full CAD circles (a faceted round falls short of
    /// the real one by up to the chord sag). None without geometry.
    ///
    /// The vertex part, which walks every vertex, is remembered per object
    /// for the mesh and the world pose it was worked out with
    /// ([`ExactBoundsCache`]), so asking again every frame (the Geometry
    /// panel, the Align and Move windows) costs nothing until the object
    /// moves. The answer is the same as working it out again.
    #[must_use]
    pub fn exact_world_bounds(&self, id: ObjectId) -> Option<(DVec3, DVec3)> {
        let world = self.station.world_pose(id)?;
        let mesh_id = self.station.object(id)?.mesh?;
        let mesh = self.station.mesh_arc(mesh_id)?;
        let (mut lo, mut hi) = self
            .exact_bounds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .vertex_bounds(id, &mesh, world);
        for c in self.station.circles(mesh_id) {
            if c.sweep < std::f64::consts::TAU - 1e-6 {
                continue;
            }
            let centre = world.transform_point(c.centre);
            let axis = world.rotation * c.axis;
            // A circle's half-extent along a world axis e is r·√(1 − (a·e)²).
            let half = (DVec3::ONE - axis * axis).max(DVec3::ZERO).map(f64::sqrt) * c.radius;
            lo = lo.min(centre - half);
            hi = hi.max(centre + half);
        }
        (lo.is_finite() && hi.is_finite()).then_some((lo, hi))
    }

    /// Line an object up with another along the world axes, by their
    /// exact bounding boxes ([AppState::exact_world_bounds]): per axis keep, low/centre/high sides together, or
    /// one after the other (on top of it, for Z). Returns the move made.
    ///
    /// # Errors
    /// A sentence when either has no geometry or the object cannot be
    /// placed.
    pub fn align_object(
        &mut self,
        id: ObjectId,
        reference: ObjectId,
        axes: [AxisAlign; 3],
    ) -> Result<DVec3, String> {
        let (Some((amin, amax)), Some((bmin, bmax))) = (
            self.exact_world_bounds(id),
            self.exact_world_bounds(reference),
        ) else {
            return Err(tw(W::AlignNeedsGeometry).to_owned());
        };
        let mut delta = DVec3::ZERO;
        for (i, how) in axes.iter().enumerate() {
            let ac = (amin[i] + amax[i]) * 0.5;
            let bc = (bmin[i] + bmax[i]) * 0.5;
            delta[i] = match how {
                AxisAlign::Keep => 0.0,
                AxisAlign::Min => bmin[i] - amin[i],
                AxisAlign::Centre => bc - ac,
                AxisAlign::Max => bmax[i] - amax[i],
                AxisAlign::After => bmax[i] - amin[i],
                AxisAlign::Before => bmin[i] - amax[i],
            };
        }
        if delta.length() < 1e-9 {
            return Ok(DVec3::ZERO);
        }
        if self.move_object_by(id, delta, false) {
            Ok(delta)
        } else {
            Err(tw(W::CannotPlace).to_owned())
        }
    }

    /// Move an object so that its point `from` lands on `to` (world). With
    /// face normals given, it first turns so that its face (normal `from`)
    /// lies against the other face (normal `to`), facing it. One undo
    /// step.
    ///
    /// # Errors
    /// A sentence when the object cannot be placed or a number is not
    /// finite.
    pub fn place_by_points(
        &mut self,
        id: ObjectId,
        from: DVec3,
        to: DVec3,
        mate: Option<(DVec3, DVec3)>,
    ) -> Result<(), String> {
        let Some(world) = self.station.world_pose(id) else {
            return Err(tw(W::CannotPlace).to_owned());
        };
        if !(from.is_finite() && to.is_finite()) {
            return Err(tw(W::BadNumber).to_owned());
        }
        let turn = match mate {
            Some((n_from, n_to)) => {
                let (Some(a), Some(b)) = (n_from.try_normalize(), n_to.try_normalize()) else {
                    return Err(tw(W::BadNumber).to_owned());
                };
                // The shortest turn taking the face's normal onto the
                // opposite of the other face's; a half turn about any axis
                // square to it when they already point the same way.
                let want = -b;
                if a.dot(want) < -1.0 + 1e-12 {
                    DQuat::from_axis_angle(a.any_orthonormal_vector(), std::f64::consts::PI)
                } else {
                    DQuat::from_rotation_arc(a, want)
                }
            }
            None => DQuat::IDENTITY,
        };
        // Turn about `from`, then carry `from` onto `to`.
        let turned = Pose {
            translation: from + turn * (world.translation - from),
            rotation: (turn * world.rotation).normalize(),
        };
        let moved = Pose {
            translation: turned.translation + (to - from),
            rotation: turned.rotation,
        };
        if self.set_object_world(id, moved) {
            Ok(())
        } else {
            Err(tw(W::CannotPlace).to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::program::{self, MoveKind};

    fn close(a: DVec3, b: DVec3) -> bool {
        a.distance(b) < 1e-6
    }

    #[test]
    fn a_new_station_has_the_robot_a_table_and_an_empty_path() {
        // By default: empty, the robot with a tool on its flange.
        let empty = AppState::new_station(&NewStation::default()).unwrap();
        assert!(empty.object_by_name("Table").is_err());
        let r = empty.robot.as_ref().unwrap();
        assert_eq!(r.tool_name(), "tTool");
        assert!(r.tool_object.is_some());
        let spec = NewStation {
            name: "Cell A".to_owned(),
            base: DVec3::new(0.0, 500.0, 0.0),
            table: true,
            ..NewStation::default()
        };
        let state = AppState::new_station(&spec).unwrap();
        assert_eq!(state.station_name.as_deref(), Some("Cell A"));
        let robot = state.robot.as_ref().unwrap();
        let base = state.station.world_pose(robot.base).unwrap();
        assert!(close(base.translation, DVec3::new(0.0, 500.0, 0.0)));
        let table = state.object_by_name("Table").unwrap();
        let b = state.station.world_bounds(table).unwrap();
        assert!((f64::from(b.max.z) - 720.0).abs() < 1e-6);
        assert_eq!(state.program.paths.len(), 1);
        assert!(state.program.paths[0].rows.is_empty());
        assert_eq!(state.journal.undo_len(), 0);
        // Refusals name the problem.
        let bad = NewStation {
            robotware: "nine".to_owned(),
            ..NewStation::default()
        };
        assert!(
            AppState::new_station(&bad)
                .err()
                .is_some_and(|e| e.contains("nine"))
        );
        let unnamed = NewStation {
            name: "  ".to_owned(),
            ..NewStation::default()
        };
        assert!(AppState::new_station(&unnamed).is_err());
    }

    #[test]
    fn robot_choices_are_the_catalog() {
        let ids: Vec<&str> = robot_choices().iter().map(|d| d.id).collect();
        let catalog: Vec<&str> = robots::catalog().iter().map(|d| d.id).collect();
        assert_eq!(ids, catalog);
        assert_eq!(ids.len(), 6);
        assert!(ids.contains(&"irb1200-7-0.7") && ids.contains(&"irb4600-40-2.55"));
        // The default is the robot stations had before the catalog.
        assert_eq!(NewStation::default().robot.id, robots::DEFAULT_ID);
        assert_eq!(
            robot_label(&robots::IRB1200_7_07),
            "ABB IRB 1200-7/0.7 (7 kg, 0.7 m)"
        );
    }

    #[test]
    fn irb4600_table_is_unchanged() {
        for desc in robots::catalog().iter().filter(|d| d.family == "IRB 4600") {
            let layout = table_layout(desc);
            assert_eq!(
                layout.centre_top,
                DVec3::new(1600.0, 0.0, 720.0),
                "{}",
                desc.id
            );
            assert_eq!(layout.size_xy, (800.0, 600.0), "{}", desc.id);
        }
        // The default station's table: x 1200..2000, y -300..300, z 0..720.
        let state = AppState::new_station(&NewStation {
            table: true,
            ..NewStation::default()
        })
        .unwrap();
        let table = state.object_by_name("Table").unwrap();
        let b = state.station.world_bounds(table).unwrap();
        assert_eq!(b.min, glam::Vec3::new(1200.0, -300.0, 0.0));
        assert_eq!(b.max, glam::Vec3::new(2000.0, 300.0, 720.0));
    }

    #[test]
    fn new_station_table_is_reachable_for_every_model() {
        use std::f64::consts::PI;
        for desc in robots::catalog() {
            let mut state = AppState::new_station(&NewStation {
                robot: desc,
                table: true,
                ..NewStation::default()
            })
            .unwrap();
            assert_eq!(state.robot.as_ref().unwrap().description.id, desc.id);
            let table = state.object_by_name("Table").unwrap();
            let b = state.station.world_bounds(table).unwrap();
            let top = f64::from(b.max.z);
            let (x0, x1) = (f64::from(b.min.x), f64::from(b.max.x));
            let (y0, y1) = (f64::from(b.min.y), f64::from(b.max.y));
            let centre = DVec3::new((x0 + x1) / 2.0, (y0 + y1) / 2.0, top);
            let mut points = vec![centre];
            if desc.family == "IRB 1200" {
                points.extend([
                    DVec3::new(x0, y0, top),
                    DVec3::new(x0, y1, top),
                    DVec3::new(x1, y0, top),
                    DVec3::new(x1, y1, top),
                ]);
            }
            for p in points {
                // The default tool, Z pointing down into the table.
                let target = Pose {
                    translation: p,
                    rotation: DQuat::from_rotation_x(PI),
                };
                let robot = state.robot.as_mut().unwrap();
                let flange = robot.flange_for_target(target);
                let reached = robot.move_to_flange_world(&mut state.station, &flange);
                assert!(reached.is_ok(), "{} at {p:?}: {reached:?}", desc.id);
                let tcp = state.robot.as_ref().unwrap().tcp_world(&state.station);
                assert!(
                    (tcp.unwrap().translation - p).length() < 1e-6,
                    "{} at {p:?}",
                    desc.id
                );
            }
        }
    }

    #[test]
    fn shapes_are_added_moved_turned_and_undone() {
        let mut state = AppState::new_station(&NewStation::default()).unwrap();
        let (id, name) = state
            .add_shape(
                &ShapeSpec::Box {
                    size: DVec3::new(200.0, 100.0, 50.0),
                },
                ObjectKind::Part,
                Pose::from_translation(DVec3::new(1400.0, 0.0, 720.0)),
            )
            .unwrap();
        assert_eq!(name, "Box_1");
        assert!(state.move_object_by(id, DVec3::new(10.0, 0.0, 0.0), false));
        let at = state.station.world_pose(id).unwrap().translation;
        assert!(close(at, DVec3::new(1410.0, 0.0, 720.0)));
        // A quarter turn about Z through the box's centre keeps the centre.
        let c0 = state.station.world_bounds(id).unwrap().center().as_dvec3();
        assert!(state.rotate_object_by(id, DVec3::Z, 90.0, false, Pivot::Centre));
        let b = state.station.world_bounds(id).unwrap();
        assert!(close(b.center().as_dvec3(), c0));
        assert!((f64::from(b.size().x) - 100.0).abs() < 1e-3);
        // Three steps back: turn, move, the shape itself.
        state.undo().unwrap();
        state.undo().unwrap();
        state.undo().unwrap();
        assert!(state.station.object(id).is_none());
        let bad = ShapeSpec::Cylinder {
            radius: -1.0,
            height: 10.0,
        };
        assert!(
            state
                .add_shape(&bad, ObjectKind::Part, Pose::IDENTITY)
                .is_err()
        );
    }

    #[test]
    fn align_puts_a_part_centred_on_top_of_another() {
        let mut state = AppState::new_station(&NewStation {
            table: true,
            ..NewStation::default()
        })
        .unwrap();
        let table = state.object_by_name("Table").unwrap();
        let (cyl, _) = state
            .add_shape(
                &ShapeSpec::Cylinder {
                    radius: 40.0,
                    height: 120.0,
                },
                ObjectKind::Part,
                Pose::from_translation(DVec3::new(300.0, 900.0, 0.0)),
            )
            .unwrap();
        let moved = state
            .align_object(
                cyl,
                table,
                [AxisAlign::Centre, AxisAlign::Centre, AxisAlign::After],
            )
            .unwrap();
        assert!(moved.length() > 0.0);
        // The true round (not its facets) is centred: the axis stands on
        // the table's centre, the base on its top.
        let at = state.station.world_pose(cyl).unwrap().translation;
        assert!(
            (at - DVec3::new(1600.0, 0.0, 720.0)).length() < 1e-9,
            "{at}"
        );
        let (lo, hi) = state.exact_world_bounds(cyl).unwrap();
        assert!(
            (lo - DVec3::new(1560.0, -40.0, 720.0)).length() < 1e-9,
            "{lo}"
        );
        assert!(
            (hi - DVec3::new(1640.0, 40.0, 840.0)).length() < 1e-9,
            "{hi}"
        );
        // A work object has no geometry to align with.
        let (w, _) = state.add_work_object(Pose::IDENTITY).unwrap();
        assert!(state.align_object(cyl, w, [AxisAlign::Min; 3]).is_err());
    }

    /// The exact bounds worked out from scratch, as before the cache:
    /// every vertex placed in world, widened by the full circles.
    fn exact_bounds_uncached(state: &AppState, id: ObjectId) -> Option<(DVec3, DVec3)> {
        let world = state.station.world_pose(id)?;
        let mesh_id = state.station.object(id)?.mesh?;
        let mesh = state.station.mesh(mesh_id)?;
        let mut lo = DVec3::splat(f64::INFINITY);
        let mut hi = DVec3::splat(f64::NEG_INFINITY);
        for p in mesh.positions() {
            let w = world.transform_point(p.as_dvec3());
            lo = lo.min(w);
            hi = hi.max(w);
        }
        for c in state.station.circles(mesh_id) {
            if c.sweep < std::f64::consts::TAU - 1e-6 {
                continue;
            }
            let centre = world.transform_point(c.centre);
            let axis = world.rotation * c.axis;
            let half = (DVec3::ONE - axis * axis).max(DVec3::ZERO).map(f64::sqrt) * c.radius;
            lo = lo.min(centre - half);
            hi = hi.max(centre + half);
        }
        (lo.is_finite() && hi.is_finite()).then_some((lo, hi))
    }

    fn misses(state: &AppState) -> u64 {
        state.exact_bounds.lock().unwrap().misses()
    }

    #[test]
    fn exact_bounds_cache_hits_and_misses_on_pose_change() {
        let mut state = AppState::new_station(&NewStation {
            table: true,
            ..NewStation::default()
        })
        .unwrap();
        // Twenty parts, some round (exact circles widen their bounds).
        let mut parts = Vec::new();
        for i in 0..20_u32 {
            let spec = if i % 2 == 0 {
                ShapeSpec::Cylinder {
                    radius: 10.0 + f64::from(i),
                    height: 50.0,
                }
            } else {
                ShapeSpec::Box {
                    size: DVec3::new(30.0, 20.0 + f64::from(i), 10.0),
                }
            };
            let at = Pose::from_translation(DVec3::new(100.0 * f64::from(i), -400.0, 0.0));
            parts.push(state.add_shape(&spec, ObjectKind::Part, at).unwrap().0);
        }
        // The first round of questions walks each part's vertices once …
        let before = misses(&state);
        for &id in &parts {
            assert_eq!(
                state.exact_world_bounds(id),
                exact_bounds_uncached(&state, id)
            );
        }
        assert_eq!(misses(&state), before + 20);
        // … asking again (every frame of a panel) walks none, and the
        // answers are the same to the bit.
        for _ in 0..3 {
            for &id in &parts {
                assert_eq!(
                    state.exact_world_bounds(id),
                    exact_bounds_uncached(&state, id)
                );
            }
        }
        assert_eq!(misses(&state), before + 20);
        // A part moved: only it is worked out again, at its new place.
        let moved = parts[3];
        let (was, _) = state.exact_world_bounds(moved).unwrap();
        assert!(state.move_object_by(moved, DVec3::new(0.0, 0.0, 25.0), false));
        let now = state.exact_world_bounds(moved).unwrap();
        assert_eq!(misses(&state), before + 21);
        assert_eq!(Some(now), exact_bounds_uncached(&state, moved));
        assert!((now.0.z - was.z - 25.0).abs() < 1e-9, "{was} {now:?}");
        assert_eq!(state.exact_world_bounds(moved), Some(now));
        assert_eq!(misses(&state), before + 21);
        // A turn (same place, another rotation) misses too.
        let turned = parts[4];
        assert!(state.rotate_object_by(turned, DVec3::Z, 30.0, false, Pivot::Origin));
        assert_eq!(
            state.exact_world_bounds(turned),
            exact_bounds_uncached(&state, turned)
        );
        assert_eq!(misses(&state), before + 22);
        // A copy of the state starts with nothing remembered.
        let copy = state.scratch();
        assert_eq!(misses(&copy), 0);
        assert_eq!(
            copy.exact_world_bounds(turned),
            state.exact_world_bounds(turned)
        );
        assert_eq!(misses(&copy), 1);
    }

    #[test]
    fn exact_bounds_cache_tells_meshes_apart_not_indices() {
        // A station put in place of another (in the same state) numbers its
        // objects and meshes from the start again: the same object id, mesh
        // index and pose can then name other geometry. Its bounds must be
        // the new mesh's, not the remembered ones.
        let mut state = AppState::default();
        let at = Pose::from_translation(DVec3::new(500.0, 0.0, 0.0));
        let cube = |edge: f64| ShapeSpec::Box {
            size: DVec3::splat(edge),
        };
        let (id, _) = state.add_shape(&cube(10.0), ObjectKind::Part, at).unwrap();
        let first_mesh = state.station.object(id).unwrap().mesh.unwrap();
        let first = state.exact_world_bounds(id).unwrap();
        assert!((first.1.x - first.0.x - 10.0).abs() < 1e-9, "{first:?}");
        state.station = station_model::scene::Station::new();
        let (again, _) = state.add_shape(&cube(30.0), ObjectKind::Part, at).unwrap();
        // The same id, mesh index and pose …
        assert_eq!(again, id);
        assert_eq!(state.station.object(id).unwrap().mesh, Some(first_mesh));
        assert_eq!(state.station.world_pose(id), Some(at));
        // … and yet the 30 mm cube's own bounds.
        let second = state.exact_world_bounds(id).unwrap();
        assert_eq!(Some(second), exact_bounds_uncached(&state, id));
        assert!((second.1.x - second.0.x - 30.0).abs() < 1e-9, "{second:?}");
        // Scaling gives the part another mesh at the same pose: worked out
        // again too.
        state.scale_object(id, DVec3::splat(2.0)).unwrap();
        let third = state.exact_world_bounds(id).unwrap();
        assert_eq!(Some(third), exact_bounds_uncached(&state, id));
        assert!((third.1.x - third.0.x - 60.0).abs() < 1e-9, "{third:?}");
    }

    #[test]
    fn a_face_mates_onto_another_face_point_to_point() {
        let mut state = AppState::new_station(&NewStation::default()).unwrap();
        let (id, _) = state
            .add_shape(
                &ShapeSpec::Box {
                    size: DVec3::new(100.0, 100.0, 20.0),
                },
                ObjectKind::Part,
                Pose::IDENTITY,
            )
            .unwrap();
        // Its side face (normal −X, corner (0,0,0)) onto the table top
        // (normal +Z) at (1500, 0, 720): the side then lies on the table.
        state
            .place_by_points(
                id,
                DVec3::ZERO,
                DVec3::new(1500.0, 0.0, 720.0),
                Some((DVec3::NEG_X, DVec3::Z)),
            )
            .unwrap();
        let b = state.station.world_bounds(id).unwrap();
        assert!((f64::from(b.min.z) - 720.0).abs() < 1e-3, "{b:?}");
        assert!((f64::from(b.size().z) - 100.0).abs() < 1e-3, "{b:?}");
        let world = state.station.world_pose(id).unwrap();
        assert!(close(world.rotation * DVec3::NEG_X, DVec3::NEG_Z));
        // Without a mate: a plain move, corner onto corner.
        state
            .place_by_points(
                id,
                DVec3::new(1500.0, 0.0, 720.0),
                DVec3::new(1500.0, 0.0, 800.0),
                None,
            )
            .unwrap();
        let b2 = state.station.world_bounds(id).unwrap();
        assert!((f64::from(b2.min.z) - 800.0).abs() < 1e-3);
    }

    #[test]
    fn a_new_station_is_programmed_from_scratch_and_runs() {
        let mut state = AppState::new_station(&NewStation::default()).unwrap();
        let (wobj, _) = state
            .add_work_object(Pose::from_translation(DVec3::new(1400.0, -200.0, 720.0)))
            .unwrap();
        // Teach two points by jogging.
        state.set_robot_joint(1, 0.3);
        state.set_robot_joint(2, 0.2);
        state.set_robot_joint(4, 0.8);
        state.teach_target(0, MoveKind::Joint, Some(wobj)).unwrap();
        state.set_robot_joint(0, 0.2);
        state.teach_target(0, MoveKind::Linear, Some(wobj)).unwrap();
        let robot = state.robot.as_ref().unwrap();
        let sim = program::simulate(&state.station, robot, &state.program).unwrap();
        assert!(sim.report.error.is_none(), "{:?}", sim.report.error);
        assert!(sim.source.contains("PROC Path_10()"));
        assert!(sim.source.contains(&format!("\\WObj:={}", "Wobj_1")));
    }
}
